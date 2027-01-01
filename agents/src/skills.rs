//! Service skills catalog. A skill is a repeatable procedure: when to apply it, the steps, what to check. Stored in kv
//! `skills`; the agent gets its skills in the task (routines::compose), for Claude they are also materialized in the
//! workspace's `~/.claude/skills/<name>/SKILL.md` (available as /name and in interactive sessions). Agents themselves
//! propose skills with "NAVYK: name: text" (skill) lines in the run result — such skills are marked with source
//! `agent:<id>`; an owner's skill (`user`) is never overwritten by an agent. The starter set is placed on the first
//! access to an empty catalog.
use crate::{App, ApiError};
use anyhow::{anyhow, bail, Result};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

const BODY_MAX: usize = 12_000;
const DESC_MAX: usize = 160;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Skill {
    #[serde(default)] pub name: String,
    #[serde(default)] pub description: String,
    #[serde(default)] pub body: String,
    /// user | agent:<id>
    #[serde(default = "s_user")] pub source: String,
    #[serde(default)] pub created_at: i64,
    #[serde(default)] pub updated_at: i64,
}
fn s_user() -> String { "user".into() }
fn now() -> i64 { chrono::Utc::now().timestamp() }

/// Skill name: lower-case Latin letters, digits, hyphen; 1–40 characters, not starting
/// with a hyphen.
pub fn valid_name(s: &str) -> bool {
    let n = s.len();
    (1..=40).contains(&n) && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn starters() -> Vec<Skill> {
    let t = now();
    let mk = |name: &str, description: &str, body: &str| Skill { name: name.into(), description: description.into(), body: body.into(), source: "user".into(), created_at: t, updated_at: t };
    vec![
        mk("save-tokens", t!("save context and money: do not re-read, do not retell"), "Always apply. Do not re-read files you have already seen in this run; read large files in pieces, only the lines you need; do not put whole files or long logs into the answer, only the lines that matter; do not run wide searches over the whole repository when you know where to look. Keep the final result short, without retelling the process."),
        mk("lean-code", t!("the smallest code change, with nothing “while at it”"), "Apply to every change of code. Change only what the task needs: no new abstractions, dependencies, renames or reformatting “while at it”. Keep the style and the language of the file. After the change run the checks there are (tests, linter, build) and name them in the result. If the change needs a decision of the owner (data schema, public API, money, deletion) — stop and ask."),
        mk("report", t!("the result of a run in three points"), "Apply at the end of every run. The result: 1) what was done (files, commands, outcome of the checks), 2) what could not be done and why, 3) what the owner should check or decide. One or two paragraphs, without retelling the process and without questions you can answer yourself. Facts for future runs go on separate lines: “MEMORY: …”."),
    ]
}

pub fn load(app: &App) -> Result<Vec<Skill>> {
    // (a catalog that does not read is an error, not an empty one: any save would write over it)
    match app.store.read_kv("skills")? {
        Some(v) => Ok(v),
        None => { let s = starters(); save(app, &s)?; Ok(s) }
    }
}
pub fn save(app: &App, v: &[Skill]) -> Result<()> { app.store.put_kv("skills", &serde_json::to_value(v)?) }

/// Agent skills in the order of its list; ones missing from the catalog
/// are skipped.
pub fn for_agent(app: &App, agent: &crate::routines::AgentDef) -> Vec<Skill> {
    let all = load(app).unwrap_or_default();
    agent.skills.iter().filter_map(|n| all.iter().find(|s| &s.name == n).cloned()).collect()
}

/// What became of a skill an agent proposed.
#[derive(Debug, PartialEq)]
pub enum Proposed { /** a new skill of this agent */ New, /** its own earlier proposal, rewritten */ Updated, /** the owner has a skill of that name: it is used as it is */ Owners, /** another agent's proposal holds the name: nothing changes */ Taken }

/// A skill proposed by an agent with a "NAVYK: name: text" line: a new one — into the catalog with source `agent:<id>`;
/// its own previous one — updated; an owner's skill (`user`) and another agent's proposal are left alone. Until the owner
/// accepts it (`accept`), such a skill lives only in the tasks of the agent that proposed it.
pub fn upsert_from_agent(app: &App, agent_id: &str, name: &str, text: &str) -> Result<Proposed> {
    if !valid_name(name) { bail!(said!("invalid skill name: {name}")); }
    let mut all = load(app)?;
    let src = format!("agent:{agent_id}");
    let (description, body) = split_desc(text);
    let outcome = match all.iter_mut().find(|s| s.name == name) {
        Some(s) if s.source == "user" => return Ok(Proposed::Owners),
        Some(s) if s.source != src => return Ok(Proposed::Taken),
        Some(s) => { s.description = description; s.body = body; s.updated_at = now(); Proposed::Updated }
        None => { all.push(Skill { name: name.into(), description, body, source: src, created_at: now(), updated_at: now() }); Proposed::New }
    };
    save(app, &all)?;
    Ok(outcome)
}

/// The first sentence (up to a period or 160 characters) is the
/// description, the whole text is the body.
fn split_desc(text: &str) -> (String, String) {
    let t = text.trim();
    let first = t.split_once(['.', '\n']).map(|(a, _)| a).unwrap_or(t).trim();
    let desc: String = first.chars().take(DESC_MAX).collect();
    let body: String = t.chars().take(BODY_MAX).collect();
    (desc, body)
}

/// SKILL.md content (Claude Code frontmatter + body).
pub fn skill_md(s: &Skill) -> String {
    let desc = s.description.replace('\n', " ").replace('"', "'");
    format!("---\nname: {}\ndescription: \"{}\"\n---\n\n{}\n", s.name, desc, s.body.trim())
}

/// Lay out the agent's skills as files in the workspace's `~/.claude/skills/<name>/SKILL.md` (through the core → agentd fs). Errors
/// only into the log.
pub async fn materialize(app: &App, project: &str, skills: &[Skill]) {
    for s in skills {
        let dir = format!(".claude/skills/{}", s.name);
        if let Err(e) = app.core_post(&format!("/projects/{project}/fs/mkdir"), &json!({ "path": dir })).await { tracing::debug!("skill {}: mkdir {dir}: {e:#}", s.name); }
        let req = match app.core_request(reqwest::Method::PUT, &format!("/projects/{project}/fs/file?path={dir}/SKILL.md")) { Ok(r) => r, Err(e) => { tracing::warn!("skill {} in {project}: {e:#}", s.name); continue } };
        match app.core_send(req.header("content-type", "text/markdown").body(skill_md(s))).await {
            Ok(r) if r.status().is_success() => {}
            Ok(r) => tracing::warn!("skill {} in {project}: {}", s.name, r.status()),
            Err(e) => tracing::warn!("skill {} in {project}: {e}", s.name),
        }
    }
}

// ---------- HTTP ----------

type R = Result<Json<Value>, ApiError>;

pub async fn list(State(app): State<Arc<App>>) -> R {
    // (the agents only lend their names here)
    let agents = crate::routines::agents_with(&app).unwrap_or_default();
    let out: Vec<Value> = load(&app)?.iter().map(|s| {
        let mut v = serde_json::to_value(s).unwrap_or(json!({}));
        v["agents"] = json!(agents.iter().filter(|a| a.skills.iter().any(|n| n == &s.name)).map(|a| a.name.clone()).collect::<Vec<_>>());
        v
    }).collect();
    Ok(Json(json!({ "skills": out })))
}

fn check(s: &mut Skill) -> Result<()> {
    s.name = s.name.trim().to_lowercase();
    if !valid_name(&s.name) { bail!(said!("a skill's name must be lower-case Latin letters, digits and hyphens, up to 40 characters")); }
    s.description = s.description.trim().chars().take(DESC_MAX).collect();
    s.body = s.body.trim().chars().take(BODY_MAX).collect();
    if s.body.is_empty() { bail!(said!("the skill has no text")); }
    if s.description.is_empty() { s.description = split_desc(&s.body).0; }
    Ok(())
}

pub async fn create(State(app): State<Arc<App>>, Json(mut s): Json<Skill>) -> R {
    check(&mut s)?;
    let mut all = load(&app)?;
    if all.iter().any(|x| x.name == s.name) { return Err(ApiError(StatusCode::CONFLICT, said!("skill “{}” already exists", s.name).into())); }
    s.source = "user".into(); s.created_at = now(); s.updated_at = now();
    all.push(s.clone()); save(&app, &all)?;
    Ok(Json(serde_json::to_value(s)?))
}

pub async fn update(State(app): State<Arc<App>>, Path(name): Path<String>, Json(patch): Json<Value>) -> R {
    let mut all = load(&app)?;
    let s = all.iter_mut().find(|s| s.name == name).ok_or_else(|| anyhow!(said!("skill not found: {name}")))?;
    let mut v = serde_json::to_value(&*s)?;
    for (k, val) in patch.as_object().cloned().unwrap_or_default() { if matches!(k.as_str(), "description" | "body") { v[k] = val; } }
    let mut next: Skill = serde_json::from_value(v)?;
    check(&mut next)?;
    next.source = "user".into(); next.updated_at = now();
    *s = next.clone(); save(&app, &all)?;
    Ok(Json(serde_json::to_value(next)?))
}

/// The owner accepts a skill an agent proposed: it becomes the owner's own (`user`) — from then on it is also placed in
/// the workspace's ~/.claude/skills with the agent's runs, where the owner's conversations see it, and no agent can
/// rewrite it.
pub async fn accept(State(app): State<Arc<App>>, Path(name): Path<String>) -> R {
    let mut all = load(&app)?;
    let s = all.iter_mut().find(|s| s.name == name).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, said!("skill not found: {name}").into()))?;
    s.source = "user".into(); s.updated_at = now();
    let out = serde_json::to_value(&*s)?;
    save(&app, &all)?;
    Ok(Json(out))
}

pub async fn delete(State(app): State<Arc<App>>, Path(name): Path<String>) -> Result<StatusCode, ApiError> {
    let mut all = load(&app)?;
    // it leaves the agents' lists too: both are read before the first of them is saved
    crate::routines::agents_with(&app)?;
    let before = all.len();
    all.retain(|s| s.name != name);
    if all.len() == before { return Err(anyhow!(said!("skill not found: {name}")).into()); }
    save(&app, &all)?;
    crate::routines::agents_drop_skill(&app, &name)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_md() {
        assert!(valid_name("lean-code") && valid_name("a1") && !valid_name("Lean") && !valid_name("-x") && !valid_name("") && !valid_name(&"a".repeat(41)));
        let (d, b) = split_desc("npm test first. Then repair.");
        assert_eq!(d, "npm test first"); assert_eq!(b, "npm test first. Then repair.");
        let md = skill_md(&Skill { name: "x".into(), description: "a \"b\"".into(), body: "body".into(), ..Default::default() });
        assert!(md.starts_with("---\nname: x\ndescription: \"a 'b'\"\n---\n") && md.ends_with("body\n"));
        assert_eq!(starters().len(), 3);
    }

    /// Laying out a skill goes to the core with the install key; a project named to leave its place reaches nothing.
    #[tokio::test]
    async fn skills_are_laid_out_through_the_core_with_the_key() {
        let (app, log, dir) = crate::ids::tests::app_over_keyed(crate::ids::tests::any_core()).await;
        let s = Skill { name: "lean-code".into(), description: "d".into(), body: "b".into(), ..Default::default() };
        materialize(&app, "ws", std::slice::from_ref(&s)).await;
        assert_eq!(log.paths(), ["POST /api/projects/ws/fs/mkdir", "PUT /api/projects/ws/fs/file"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        materialize(&app, "../internal/secrets", &[s]).await;
        assert_eq!(log.seen().len(), 2, "{:?}", log.paths());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[derive(serde::Deserialize)]
pub struct MaterializeIn { pub project: String, #[serde(default)] pub names: Vec<String> }
/// Lay out the chosen catalog skills into the workspace's `~/.claude/skills` (skills in an interactive Claude
/// conversation).
pub async fn materialize_api(State(app): State<Arc<App>>, Json(b): Json<MaterializeIn>) -> Result<Json<serde_json::Value>, ApiError> {
    if b.project.trim().is_empty() { return Err(ApiError(StatusCode::BAD_REQUEST, said!("project is needed").into())) }
    let all = load(&app)?;
    let chosen: Vec<Skill> = all.into_iter().filter(|s| b.names.contains(&s.name)).collect();
    materialize(&app, &b.project, &chosen).await;
    Ok(Json(json!({ "ok": true, "count": chosen.len() })))
}
