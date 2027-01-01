//! Service calls of a cheap model through a workspace (core → agentd `llm/quick`): reflection of the agent memory after
//! a run and a draft name with a brief from the owner's description. Both are one turn without tools, through the gate
//! or the workspace account.
use crate::{App, ApiError};
use anyhow::{anyhow, Result};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub async fn quick(app: &App, project: &str, prompt: &str, timeout_secs: u64) -> Result<String> {
    let r = app.core_post(&format!("/projects/{project}/llm/quick"), &json!({ "prompt": prompt, "timeout_secs": timeout_secs })).await?;
    r.get("text").and_then(|t| t.as_str()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).ok_or_else(|| anyhow!(said!("the model's answer is empty")))
}

/// Reflection: rewrite the agent memory by the run result — long-term facts with dates, no duplicates, within the budget.
/// A model error leaves the memory as is (the regular append is already done in routines::watch).
pub async fn reflect(app: Arc<App>, agent: crate::routines::AgentDef, run_label: String, summary: String) {
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let memory = if agent.memory.trim().is_empty() { "(empty)".to_string() } else { agent.memory.clone() };
    let prompt = format!("You keep the memory of the agent teammate “{}”. Its brief: {}\n\nThe current memory (lines of “date: fact”):\n{memory}\n\nThe result of the last run “{run_label}” ({date}):\n{}\n\nRewrite the whole memory: keep the facts that matter in the long run (decisions, constraints, pitfalls, agreements, the state of the project), add the new ones from the result, drop what is outdated or repeated, merge what is alike. Keep the language the memory and the result are written in. Format: every line is “YYYY-MM-DD: fact”, {} characters in all at most. No headings, explanations, empty lines or markdown — only the lines of the memory.",
        agent.name.trim(), agent.brief.trim(), summary.trim(), agent.memory_budget);
    let text = match quick(&app, &agent.workspace, &prompt, 120).await { Ok(t) => t, Err(e) => { tracing::warn!("reflection of “{}”: {e:#}", agent.name); return; } };
    // the model may wrap the list in ``` or add a heading — take only the memory lines
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with('#')).collect();
    let dated = lines.iter().filter(|l| l.len() > 11 && l.as_bytes()[4] == b'-' && l.as_bytes()[7] == b'-' && l[..4].chars().all(|c| c.is_ascii_digit())).count();
    if lines.is_empty() || dated * 2 < lines.len() { tracing::warn!("reflection of “{}”: the answer does not look like a memory (lines: {}, with a date: {})", agent.name, lines.len(), dated); return; }
    let kept: Vec<&str> = lines.iter().copied().filter(|l| l.len() > 11 && l.as_bytes()[4] == b'-' && l.as_bytes()[7] == b'-' && l[..4].chars().all(|c| c.is_ascii_digit())).collect();
    let next = crate::routines::trim_memory(&kept.join("\n"), agent.memory_budget);
    if let Err(e) = crate::routines::agent_set_memory(&app, &agent.id, &next) { tracing::warn!("reflection of “{}”: {e:#}", agent.name); return; }
    tracing::info!("reflection of “{}”: the memory is rewritten, lines: {}, characters: {}", agent.name, lines.len(), next.chars().count());
}

#[derive(Deserialize)]
pub struct DraftBody { #[serde(default)] pub description: String, #[serde(default)] pub workspace: Option<String> }

/// Agent draft from a description: {name, brief}. Computes in the given workspace or the first
/// running one.
pub async fn draft(State(app): State<Arc<App>>, Json(b): Json<DraftBody>) -> Result<Json<Value>, ApiError> {
    let desc = b.description.trim();
    if desc.is_empty() { return Err(anyhow!(said!("describe the teammate you need")).into()); }
    // the form's workspace, when it names one: the draft is made there and nowhere else; a name that is not a
    // workspace's is refused, not replaced by another workspace
    let ws = match b.workspace.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) if crate::bots::valid_workspace(w) => w.to_string(),
        Some(w) => return Err(ApiError(axum::http::StatusCode::BAD_REQUEST, said!("invalid workspace name: {:?}", w.chars().take(60).collect::<String>()).into())),
        None => running_workspace(&app).await?,
    };
    let prompt = format!("The owner has described the agent teammate they need: “{}”.\n\nThink of a short name (two or three words) and a brief of four to six sentences in the second person, both in the language of the description: what the agent owns, what context matters, which standards of quality and checks apply, when to stop and ask the owner (publishing, money, deleting, schema changes). Answer with exactly one JSON object, no explanations and no markdown: {{\"name\": \"…\", \"brief\": \"…\"}}", desc.chars().take(2000).collect::<String>());
    let text = quick(&app, &ws, &prompt, 90).await?;
    let (a, z) = (text.find('{'), text.rfind('}'));
    let v: Value = match (a, z) { (Some(a), Some(z)) if z > a => serde_json::from_str(&text[a..=z]).map_err(|e| anyhow!(said!("the model's answer is not JSON: {e}")))?, _ => return Err(anyhow!(said!("the model's answer is not JSON")).into()) };
    let name = v.get("name").and_then(|n| n.as_str()).unwrap_or("").trim().to_string();
    let brief = v.get("brief").and_then(|n| n.as_str()).unwrap_or("").trim().to_string();
    if name.is_empty() || brief.is_empty() { return Err(anyhow!(said!("the model did not return a name and a brief")).into()); }
    Ok(Json(json!({ "name": name, "brief": brief, "workspace": ws })))
}

async fn running_workspace(app: &App) -> Result<String> {
    let projects = app.core_get("/projects").await?;
    projects.as_array().into_iter().flatten()
        .filter(|p| p.pointer("/workspace/status").and_then(|s| s.as_str()) == Some("running") && p.pointer("/spec/hidden").and_then(|h| h.as_bool()) != Some(true))
        .filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(str::to_string)).next()
        .ok_or_else(|| anyhow!(said!("no workspace is running to call the model in — set the agent's workspace")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The draft of an agent is made in the workspace of its form; a name that is not a workspace's is refused before
    /// anything is asked; without a workspace — the first running one, as before.
    #[tokio::test]
    async fn the_draft_is_made_in_the_forms_workspace() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        let answer = json!({ "text": "{\"name\": \"Tester\", \"brief\": \"You run the tests.\"}" });
        for ws in ["alpha", "beta"] { rec.answer(&format!("POST /api/projects/{ws}/llm/quick"), answer.clone()); }
        rec.answer("GET /api/projects", json!([{ "name": "alpha", "workspace": { "status": "running" } }, { "name": "beta", "workspace": { "status": "running" } }]));
        let body = |ws: Option<&str>| Json(DraftBody { description: "runs the tests".into(), workspace: ws.map(str::to_string) });
        let got = draft(State(app.clone()), body(Some("beta"))).await.unwrap().0;
        assert_eq!(got["workspace"], "beta");
        assert_eq!(rec.seen(), ["POST /api/projects/beta/llm/quick"]);
        for bad in ["../alpha", "Beta", "a/b", "x?y"] {
            assert_eq!(draft(State(app.clone()), body(Some(bad))).await.unwrap_err().0, axum::http::StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(rec.seen().len(), 1, "nothing asked for a name that is not a workspace's");
        assert_eq!(draft(State(app.clone()), body(None)).await.unwrap().0["workspace"], "alpha");
        let _ = std::fs::remove_dir_all(dir);
    }
}
