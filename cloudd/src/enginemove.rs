//! A chat changes its engine in place — the core's part. The owner's choice of another engine for a chat that goes on comes here (`POST
//! /api/projects/{p}/sessions/{id}/engine`, from the app for an ordinary chat and a bot's side chat, from the "Agents" service for a bot's
//! main chat); the core finds the sign-in of that engine as for a new chat of it and hands the choice to the adapter, which keeps it on the
//! chat's record until the chat's next message moves it (agentd enginemove.rs). `DELETE` of the path takes the choice back.
//!
//! Unlike `…/account` nothing is stopped or started from here: a stop, a wait and a start by the core could delete a chat whose process ends
//! between them (failover.rs), and what holds the move — a turn, a request, a background task — is the adapter's to know. A path of its own
//! too: an adapter of before would read a word added to `create {resume, reassign}` as nothing and write the new engine's environment into a
//! record of the old one.
use crate::agentd::AgentdClient;
use crate::failover::{account_fits, NEXT_WAIT_SECS};
use crate::service::Service;
use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// The refusal of a chat whose adapter cannot change its engine yet (`caps.engine_switch` of its record): nothing was asked of it.
const NOT_YET: crate::i18n::Text = text!("the workspace's agent cannot change the engine of a chat yet: update it in “Settings” — nothing was changed");
/// … and of "don’t wait" for a choice of engine the chat does not keep, or keeps no more.
const NOT_WAITING: crate::i18n::Text = text!("the chat no longer waits for the change to this engine: the change was cancelled or another one was chosen — nothing was changed");
/// What the adapter says came of a choice: `same` — the chat is on that engine and nothing waits (a choice that waited is taken back);
/// `now` — nobody has spoken in the chat, it is on the new engine already; `message` — it goes with the chat's next message.
const SWITCHED: [&str; 3] = ["same", "now", "message"];
/// A word of the adapter's answer is at most this long.
const WORD_MAX: usize = 120;

/// The owner's choice: the engine, and what it runs with there (none — the engine's own default). `account` — an account of the core, `""` —
/// the project's gate, none (or `pool`) — found as for a new chat of that engine; `wait_tasks: false` — the chat's background tasks are not
/// waited for (with nothing but the engine beside it — of the choice that waits, which stays as it is); `scope: "chat"` — a bot's side chat
/// alone, not the bot.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct EngineBody {
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub pool: bool,
    #[serde(default)]
    pub wait_tasks: Option<bool>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// Whether the adapter that keeps this record (`GET /v1/sessions/{id}`) changes a chat's engine: `caps.engine_switch` — yes, or a level.
fn can_switch(rec: &Value) -> bool {
    match rec.pointer("/caps/engine_switch") { Some(Value::Bool(yes)) => *yes, Some(level) => level.as_u64().is_some_and(|n| n >= 1), None => false }
}

/// Of an object of the adapter's answer the fields named, each a word, a number, a yes or no, or nothing (the answer is the
/// workspace's word and goes to a browser) — never the environment of a sign-in, whatever it holds.
fn plain_fields(v: Option<&Value>, keys: &[&str]) -> Option<serde_json::Map<String, Value>> {
    let o = v?.as_object()?;
    Some(keys.iter().filter_map(|k| {
        let x = o.get(*k)?;
        let plain = match x { Value::String(s) => s.chars().count() <= WORD_MAX && !s.chars().any(char::is_control), Value::Array(_) | Value::Object(_) => false, _ => true };
        plain.then(|| (k.to_string(), x.clone()))
    }).collect())
}

/// The adapter's answer to a choice as it goes on: `{switched, engine_next?, mode?: {from, to}, back?}`; one with no word of a switch is no
/// answer.
fn answer_of(v: &Value) -> Result<Value> {
    let Some(word) = v.get("switched").and_then(|w| w.as_str()).filter(|w| SWITCHED.contains(w)) else { bail!(said!("agentd does not answer: its answer says nothing of the change of engine")) };
    let mut out = json!({ "switched": word });
    let mode = |m: Option<&Value>| plain_fields(m, &["from", "to"]).filter(|m| !m.is_empty()).map(Value::Object);
    if let Some(mut next) = plain_fields(v.get("engine_next"), &["agent", "model", "effort", "tier", "account", "back", "at", "waits", "tasks"]) {
        if let Some(m) = mode(v.pointer("/engine_next/mode")) { next.insert("mode".into(), m); }
        out["engine_next"] = Value::Object(next);
    }
    if let Some(m) = mode(v.get("mode")) { out["mode"] = m; }
    if v.get("back") == Some(&Value::Bool(true)) { out["back"] = json!(true); }
    Ok(out)
}

/// What the adapter gets of choice `b`, its sign-in `found` (`Service::engine_sign_in`).
fn choice_of(b: &EngineBody, found: &Value) -> Value {
    let word = |s: &Option<String>| s.as_deref().filter(|s| !s.trim().is_empty()).map(|s| json!(s));
    // (`""` — the gate the owner chose — stays `""`: none is "never chosen", and the chat's next start would find it a subscription)
    let mut out = json!({ "agent": b.agent, "account": found.get("account"), "env": found.get("env"), "unset": found.get("unset") });
    for (k, v) in [("model", word(&b.model)), ("context_window", b.context_window.map(|n| json!(n))), ("effort", word(&b.effort)), ("tier", word(&b.tier)), ("permission_mode", word(&b.permission_mode)), ("wait_tasks", b.wait_tasks.map(|w| json!(w))), ("scope", word(&b.scope))] {
        if let Some(v) = v { out[k] = v; }
    }
    out
}

/// A chat of an installation: its state directory, the project, the chat.
type ChatKey = (std::path::PathBuf, String, String);
/// The turn of chat `id` of `project` for a request about its engine: one at a time, in the order they came. While the sign-in of a choice is
/// being laid out, the way back from it would pass it by — nothing to take back yet —, and the choice would land after it.
fn turn_of(state_dir: &std::path::Path, project: &str, id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: LazyLock<Mutex<HashMap<ChatKey, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
    let mut all = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, t| Arc::strong_count(t) > 1);
    all.entry((state_dir.to_path_buf(), project.to_string(), id.to_string())).or_default().clone()
}

impl Service {
    /// The record of chat `id` through `c`, when its adapter can change its engine; the refusal otherwise.
    async fn switchable(&self, c: &AgentdClient, id: &str) -> Result<Value> {
        let rec = c.get(&format!("/v1/sessions/{id}")).await?;
        if !can_switch(&rec) { bail!(NOT_YET) }
        Ok(rec)
    }

    /// The owner's choice of engine for chat `id` (`EngineBody`), handed to its adapter; what came of it (`answer_of`), with the core's own
    /// word of a sign-in that stands in for another (`note`: `resolve_session_account`). The adapter's refusal comes back in its words, a 409.
    /// In a task of its own, which the answer waits for: the caller leaving does not cut it half-way. No spending check: a choice asks the
    /// model for nothing by itself. It may start a turn — a chat with messages in its queue goes at once —, and those messages passed the
    /// check when they were sent; a queue whose pause is lifted has none either.
    pub async fn session_engine(&self, project: &str, id: &str, b: EngineBody) -> Result<Value> {
        if !crate::agentd::plain_id(id) { bail!(said!("chat: identifier value not allowed")) }
        if b.agent.trim().is_empty() { bail!(said!("the chat's engine: value not allowed")) }
        let turn = turn_of(&self.cfg.state_dir, project, id).lock_owned().await;
        let c = self.agentd_client(project).await?;
        let (me, project, id) = (self.clone(), project.to_string(), id.to_string());
        tokio::spawn(async move { let _turn = turn; me.session_engine_through(&c, &project, &id, b).await }).await.map_err(|e| anyhow!(said!("changing the chat's engine: {e}")))?
    }

    /// `session_engine` through the adapter's client `c`.
    async fn session_engine_through(&self, c: &AgentdClient, project: &str, id: &str, b: EngineBody) -> Result<Value> {
        let rec = self.switchable(c, id).await?;
        let path = format!("/v1/sessions/{id}/engine");
        // "don’t wait" of the choice that waits: the adapter sets that alone, and only when nothing else is named — with a sign-in beside it the body would be a new
        // choice, on an account of the core's finding and with none of the model, the effort and the mode the owner chose. So it would be with no such choice there —
        // taken back on another device while this screen still showed it, or the chat is there already and another one waits by now —, and it is refused
        if b.wait_tasks.is_some() && b == (EngineBody { agent: b.agent.clone(), wait_tasks: b.wait_tasks, ..EngineBody::default() }) {
            if rec.pointer("/info/engine_next/agent").and_then(|a| a.as_str()) != Some(b.agent.as_str()) { bail!(NOT_WAITING) }
            return answer_of(&c.post_slow(&path, &json!({ "agent": b.agent, "wait_tasks": b.wait_tasks }), NEXT_WAIT_SECS).await?)
        }
        // the chat's own engine: a choice that waited is taken back, and nothing else of the request is read — so no sign-in is looked for,
        // and one gone from the core does not keep the owner on the choice …
        if rec.pointer("/info/agent").and_then(|a| a.as_str()) == Some(b.agent.as_str()) {
            let said = answer_of(&c.post_slow(&path, &json!({ "agent": b.agent }), NEXT_WAIT_SECS).await?)?;
            // … unless the chat went to another engine since its record was read: then it is a choice as any
            if said["switched"] == "same" || said["back"] == true { return Ok(said) }
        }
        let left = if b.account.is_none() { self.left_sign_in(project, &rec, &b).await } else { None };
        let b = EngineBody { account: b.account.clone().or(left), ..b };
        let found = self.engine_sign_in(project, &b).await?;
        let mut said = answer_of(&c.post_slow(&path, &choice_of(&b, &found), NEXT_WAIT_SECS).await?)?;
        // (why it is not the sign-in the owner would expect: a blocked one swapped for a free one of the pool, every one of the engine's
        // blocked — a new chat has it in its feed)
        if let Some(note) = found.get("note").filter(|n| n.is_string() && said["switched"] != "same") { said["note"] = note.clone(); }
        Ok(said)
    }

    /// The sign-in a chat goes back to with an engine it has left without a turn on the new one (`engine_left` of its record), when choice `b`
    /// names none: the one it was on there — the gate as well — while the core has it and no limit blocks it. The record is the workspace's
    /// word, so only an account this project was given: naming another there would have it handed over. None — found as for a new chat.
    async fn left_sign_in(&self, project: &str, rec: &Value, b: &EngineBody) -> Option<String> {
        let left = rec.pointer("/info/engine_left").filter(|l| l.get("agent").and_then(|a| a.as_str()) == Some(b.agent.as_str()) && !b.pool)?;
        let on = left.get("account").and_then(|a| a.as_str()).unwrap_or("");
        let stands = on.is_empty() || (self.account(on).is_ok_and(|a| account_fits(&b.agent, &a.provider)) && self.account_blocked_until(on).is_none() && self.account_handed_to(on).await.iter().any(|p| p == project));
        stands.then(|| on.to_string())
    }

    /// The sign-in the chat runs on with the engine of choice `b`: `{account, env, unset}`, as for a new chat of that engine
    /// (`resolve_session_account`). An account named must be one that engine reads: the default and its pool are judged there.
    async fn engine_sign_in(&self, project: &str, b: &EngineBody) -> Result<Value> {
        let mut body = json!({ "agent": b.agent, "env": {}, "unset": [] });
        if let Some(named) = b.account.as_deref().filter(|_| !b.pool) {
            if !named.is_empty() {
                let a = self.account(named)?;
                if !account_fits(&b.agent, &a.provider) { bail!(said!("account “{}” does not fit the engine “{}”: choose an account of this engine or the project gate — nothing was changed", a.label, b.agent)) }
            }
            body["account"] = json!(named);
        }
        self.resolve_session_account(project, &mut body).await?;
        Ok(body)
    }

    /// The choice of engine that waits in chat `id` taken back: `{dropped}` — whether there was one.
    pub async fn session_engine_drop(&self, project: &str, id: &str) -> Result<Value> {
        if !crate::agentd::plain_id(id) { bail!(said!("chat: identifier value not allowed")) }
        let _turn = turn_of(&self.cfg.state_dir, project, id).lock_owned().await;
        let c = self.agentd_client(project).await?;
        self.switchable(&c, id).await?;
        let v = c.delete_slow(&format!("/v1/sessions/{id}/engine"), NEXT_WAIT_SECS).await?;
        Ok(json!({ "dropped": v.get("dropped") == Some(&Value::Bool(true)) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{Account, AccountCreate, AccountPatch};
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::Json;

    const CHAT: &str = "c7dbb11a-ada7-4835-a694-d8bdb0634f82";

    /// An adapter that has one chat: its record's `info` and `caps`, what it answers a choice with (else `{switched: "message"}`), and every
    /// request it got: the method and the path, the body.
    #[derive(Default)]
    struct Adapter { info: Mutex<Value>, caps: Mutex<Value>, answers: Mutex<Vec<(u16, Value)>>, slow_ms: std::sync::atomic::AtomicU64, seen: Mutex<Vec<(String, Value)>> }
    impl Adapter {
        fn on(agent: &str) -> Arc<Self> { let a = Self::default(); *a.info.lock().unwrap() = json!({ "id": CHAT, "agent": agent, "alive": true }); *a.caps.lock().unwrap() = json!({ "engine_switch": true }); Arc::new(a) }
        fn answer(&self, code: u16, v: Value) { self.answers.lock().unwrap().push((code, v)); }
        /// what it was asked since, the reads of the record left out
        fn asked(&self) -> Vec<(String, Value)> { std::mem::take(&mut *self.seen.lock().unwrap()).into_iter().filter(|(p, _)| !p.starts_with("GET ")).collect() }
        fn choices(&self) -> Vec<Value> { self.asked().into_iter().map(|(p, b)| { assert_eq!(p, format!("POST /v1/sessions/{CHAT}/engine"), "nothing else is asked: no stop, no start"); b }).collect() }
    }
    async fn serve(a: &Arc<Adapter>) -> String {
        async fn any(State(a): State<Arc<Adapter>>, req: axum::extract::Request) -> axum::response::Response {
            let what = format!("{} {}", req.method(), req.uri().path());
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
            a.seen.lock().unwrap().push((what.clone(), serde_json::from_slice(&body).unwrap_or(Value::Null)));
            if what == format!("GET /v1/sessions/{CHAT}") {
                tokio::time::sleep(std::time::Duration::from_millis(a.slow_ms.load(std::sync::atomic::Ordering::Relaxed))).await;
                return Json(json!({ "info": *a.info.lock().unwrap(), "pending": [], "caps": *a.caps.lock().unwrap() })).into_response()
            }
            if what.starts_with("GET ") { return (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response() }
            if what == format!("DELETE /v1/sessions/{CHAT}/engine") { return Json(json!({ "dropped": true })).into_response() }
            let mut answers = a.answers.lock().unwrap();
            let (code, v) = if answers.is_empty() { (200, json!({ "switched": "message" })) } else { answers.remove(0) };
            (StatusCode::from_u16(code).unwrap(), Json(v)).into_response()
        }
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let app = axum::Router::new().fallback(any).with_state(a.clone());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        addr.to_string()
    }
    /// A core with the project `alpha` whose workspace runs, and the owner's server `srv` answered by adapter `a` — reached by its record;
    /// `alpha` is reached through the client given.
    async fn core(d: &std::path::Path, a: &Arc<Adapter>) -> (Service, AgentdClient) {
        let addr = serve(a).await;
        let fake = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        fake.lock().unwrap().running.push("ws-admin-alpha".into());
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, fake).await);
        crate::tests::add_project(&s, "alpha", 1);
        s.store.put_host(&serde_json::from_value(json!({ "name": "srv", "addr": "127.0.0.1", "port": addr.rsplit_once(':').unwrap().1.parse::<u16>().unwrap(), "status": "online", "created_at": "t" })).unwrap()).unwrap();
        s.store.put_secret(&crate::hosts::secret_scope("srv"), crate::agentd::TOKEN_KEY, "t").unwrap();
        (s, AgentdClient::with_addr(&addr, "t".into()))
    }
    /// An account of the core that asks nobody outside for its usage: a key (a sign-in of Codex — a file).
    fn account(s: &Service, provider: &str, label: &str, pool: bool) -> Account {
        let codex = provider == "codex";
        let a = s.account_create(AccountCreate { provider: provider.into(), kind: if codex { "subscription" } else { "api_key" }.into(), label: label.into(),
            env: if codex { HashMap::new() } else { HashMap::from([("INVENTED_KEY".to_string(), format!("k-{label}"))]) }, files: if codex { HashMap::from([("auth.json".to_string(), "{}".to_string())]) } else { HashMap::new() } }).unwrap();
        s.account_update(&a.id, AccountPatch { label: None, pool: Some(pool) }).unwrap()
    }
    fn choice(v: Value) -> EngineBody { serde_json::from_value(v).unwrap() }
    fn status(e: anyhow::Error) -> (u16, String) { let said = format!("{e:#}"); (crate::api::ApiError::from(e).into_response().status().as_u16(), said) }
    fn hour() -> u64 { crate::failover::now_secs() + 3600 }

    /// The choice goes to the chat's adapter whole — the engine, what it runs with, the sign-in found for it — in one request, and nothing of
    /// the chat is stopped or started; a spending limit used up does not stop it (nothing is spent before a message). What the adapter says
    /// comes back: its word, the choice as it waits — not the environment of a sign-in, nor a text that is no word.
    #[tokio::test]
    async fn a_choice_goes_to_the_adapter_and_nothing_is_stopped() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, _) = core(d.path(), &a).await;
        s.put_budgets(&[crate::budgets::Budget { scope: "srv".into(), per_day: 1.0, action: "stop".into() }]).unwrap();
        s.store.insert_usage(&crate::model::UsageRow { project: "srv".into(), session: "s1".into(), seq: 1, ts: crate::agents::now_ms() - 60_000, agent: "claude".into(), model: None, input: 1, output: 1, cache_read: 0, cache_create: 0, cost_usd: 2.0, duration_ms: None, num_turns: Some(1), source: "agentd".into() }).unwrap();
        let next = json!({ "agent": "codex", "model": "gpt-6.2-sol", "effort": "high", "tier": null, "account": "", "mode": { "from": "default", "to": "untrusted" }, "back": false, "at": 1_797_000_000_000u64, "waits": "turn", "tasks": 0 });
        let mut leaky = next.clone(); leaky["env"] = json!({ "OPENAI_API_KEY": "sk-1" }); leaky["unset"] = json!(["X"]);
        a.answer(200, json!({ "switched": "message", "engine_next": leaky, "mode": { "from": "default", "to": "untrusted" }, "env": { "K": "sk-1" }, "note": "x" }));
        let said = s.session_engine("srv", CHAT, choice(json!({ "agent": "codex", "model": "gpt-6.2-sol", "effort": "high", "context_window": 1_000_000, "tier": "", "permission_mode": "default", "account": "", "wait_tasks": false, "scope": "chat" }))).await.unwrap();
        assert_eq!(said, json!({ "switched": "message", "engine_next": next, "mode": { "from": "default", "to": "untrusted" } }));
        assert_eq!(a.choices(), [json!({ "agent": "codex", "model": "gpt-6.2-sol", "effort": "high", "context_window": 1_000_000, "permission_mode": "default", "account": "", "env": {}, "unset": [], "wait_tasks": false, "scope": "chat" })], "the gate the owner chose stays “”");
        // … a long word, a field that is an object: left out; an answer with no word of a switch is no answer
        a.answer(200, json!({ "switched": "now", "back": true, "engine_next": { "agent": "codex", "model": "m".repeat(121), "account": { "x": 1 }, "effort": "a\nb" } }));
        assert_eq!(s.session_engine("srv", CHAT, choice(json!({ "agent": "codex" }))).await.unwrap(), json!({ "switched": "now", "back": true, "engine_next": { "agent": "codex" } }));
        for no_word in [json!({ "ok": true }), json!({ "switched": "soon" }), json!("page")] { a.answer(200, no_word); assert_eq!(status(s.session_engine("srv", CHAT, choice(json!({ "agent": "codex" }))).await.unwrap_err()).0, 502); }
        // the choice taken back
        a.asked();
        assert_eq!(s.session_engine_drop("srv", CHAT).await.unwrap(), json!({ "dropped": true }));
        assert_eq!(a.asked(), [(format!("DELETE /v1/sessions/{CHAT}/engine"), Value::Null)]);
    }

    /// An adapter that cannot change an engine (its record's `caps` do not say so) is told in the owner's words, and nothing is asked of it;
    /// the refusal of one that can comes back as a 409 in its words; what is no id of a chat, or no engine, is asked of nobody.
    #[tokio::test]
    async fn an_adapter_of_before_and_a_refusal_are_said_and_change_nothing() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, _) = core(d.path(), &a).await;
        for caps in [json!({}), Value::Null, json!({ "engine_switch": false }), json!({ "engine_switch": 0 }), json!({ "engine_switch": "1" })] {
            *a.caps.lock().unwrap() = caps.clone();
            assert_eq!(status(s.session_engine("srv", CHAT, choice(json!({ "agent": "codex" }))).await.unwrap_err()), (409, NOT_YET.to_string()), "{caps}");
            assert_eq!(status(s.session_engine_drop("srv", CHAT).await.unwrap_err()).0, 409, "{caps}");
        }
        assert!(a.asked().is_empty());
        *a.caps.lock().unwrap() = json!({ "engine_switch": 1 });
        a.answer(409, json!({ "error": "Codex is missing from this workspace — nothing was changed" }));
        assert_eq!(status(s.session_engine("srv", CHAT, choice(json!({ "agent": "codex" }))).await.unwrap_err()), (409, "agentd: 409 — Codex is missing from this workspace — nothing was changed".to_string()));
        a.asked();
        for (id, agent) in [("../x", "codex"), ("c1?x=1", "codex"), (CHAT, ""), (CHAT, "  ")] { assert_eq!(status(s.session_engine("srv", id, choice(json!({ "agent": agent }))).await.unwrap_err()).0, 400, "{id} {agent}"); }
        assert_eq!(status(s.session_engine_drop("srv", "a/b").await.unwrap_err()).0, 400);
        assert!(a.asked().is_empty());
    }

    /// The chat's own engine named: the choice that waits is taken back, and no sign-in is looked for — one gone from the core, or another
    /// engine's, does not keep the owner on the choice. A chat that went to another engine since its record was read (two choices at once in
    /// an empty one) gets the choice whole.
    #[tokio::test]
    async fn the_engine_the_chat_is_on_only_takes_the_choice_back() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, c) = core(d.path(), &a).await;
        a.answer(200, json!({ "switched": "same" }));
        assert_eq!(s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "claude", "model": "claude-haiku-5-5", "account": "claude-0000dead" }))).await.unwrap(), json!({ "switched": "same" }));
        assert_eq!(a.choices(), [json!({ "agent": "claude" })]);
        // it had just gone to Codex: back to Claude Code by its own record …
        a.answer(200, json!({ "switched": "message", "back": true }));
        assert_eq!(s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "claude" }))).await.unwrap(), json!({ "switched": "message", "back": true }));
        assert_eq!(a.choices().len(), 1);
        // … or as a new choice, with its sign-in
        let mine = account(&s, "claude", "one", false);
        a.answer(200, json!({ "switched": "now" })); a.answer(200, json!({ "switched": "now" }));
        s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "claude", "account": mine.id }))).await.unwrap();
        let asked = a.choices();
        assert_eq!((asked.len(), asked[1]["account"].as_str(), asked[1]["env"]["INVENTED_KEY"].as_str()), (2, Some(mine.id.as_str()), Some("k-one")), "{asked:?}");
    }

    /// Back to the engine the chat has left without a turn on the new one, no sign-in named: the one it was on there, not the project's default
    /// — the gate too —, unless a limit blocks it or the core has it no more; one named is taken as named. What it was on is the workspace's
    /// word: an account this project was never given is not taken by it, and stays where it is.
    #[tokio::test]
    async fn a_return_is_on_the_sign_in_the_chat_was_on() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("codex");
        let (s, c) = core(d.path(), &a).await;
        let (one, two, foreign) = (account(&s, "claude", "one", false), account(&s, "claude", "two", false), account(&s, "claude", "foreign", true));
        s.set_project_account("alpha", Some(&two.id)).unwrap();
        for x in [&one, &two] { s.account_session_env("alpha", &x.id).await.unwrap(); }
        let went = |left: Value, b: Value| { let (s, c, a) = (s.clone(), c.clone(), a.clone()); async move {
            *a.info.lock().unwrap() = json!({ "id": CHAT, "agent": "codex", "alive": true, "engine_left": left });
            s.session_engine_through(&c, "alpha", CHAT, choice(b)).await.unwrap();
            a.choices().remove(0)["account"].clone()
        } };
        assert_eq!(went(json!({ "agent": "claude", "account": one.id }), json!({ "agent": "claude" })).await, json!(one.id));
        assert_eq!(went(json!({ "agent": "claude", "account": null }), json!({ "agent": "claude" })).await, json!(""), "it was on the gate: not the default");
        assert_eq!(went(json!({ "agent": "claude", "account": one.id }), json!({ "agent": "claude", "account": two.id })).await, json!(two.id));
        // another engine was left, the pool is asked for, nothing was left: as for a new chat
        for (left, b) in [(json!({ "agent": "pi", "account": one.id }), json!({ "agent": "claude" })), (json!({ "agent": "claude", "account": one.id }), json!({ "agent": "claude", "pool": true })), (Value::Null, json!({ "agent": "claude" }))] { assert_eq!(went(left.clone(), b).await, json!(two.id), "{left}"); }
        // never given to this project, though the core has it and no limit blocks it: nor is it now
        assert_eq!(went(json!({ "agent": "claude", "account": foreign.id }), json!({ "agent": "claude" })).await, json!(two.id));
        assert!(s.account_handed_to(&foreign.id).await.is_empty());
        // out of its limit, or gone from the core
        s.block_account(&one.id, hour());
        for id in [one.id.as_str(), "claude-0000dead"] { assert_eq!(went(json!({ "agent": "claude", "account": id }), json!({ "agent": "claude" })).await, json!(two.id), "{id}"); }
    }

    /// The caller gone in the middle: the choice reaches the adapter all the same.
    #[tokio::test]
    async fn a_caller_that_leaves_does_not_cut_the_choice() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, _) = core(d.path(), &a).await;
        a.slow_ms.store(300, std::sync::atomic::Ordering::Relaxed);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), s.session_engine("srv", CHAT, choice(json!({ "agent": "codex" })))).await.is_err());
        assert!(a.asked().is_empty());
        for _ in 0..40 { if a.seen.lock().unwrap().iter().any(|(p, _)| p.starts_with("POST ")) { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
        assert_eq!(a.choices().len(), 1);
    }

    /// The sign-in of the new engine: an account named must be one it reads — refused before the adapter is asked; the gate stays the gate;
    /// none named (the pool of a bot) — as a new chat of that engine: the project's default that carries it, a blocked one swapped for a free
    /// one of its pool, and for a default of another engine the engine's own.
    #[tokio::test]
    async fn the_sign_in_of_the_new_engine_is_found_as_for_a_new_chat() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, c) = core(d.path(), &a).await;
        let (one, two, gpt) = (account(&s, "claude", "one", true), account(&s, "claude", "two", true), account(&s, "codex", "gpt", false));
        let went = |b: Value| { let (s, c, a) = (s.clone(), c.clone(), a.clone()); async move { s.session_engine_through(&c, "alpha", CHAT, choice(b)).await.unwrap(); a.choices().remove(0) } };
        // another engine's account: refused, nothing asked
        let e = s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "codex", "account": one.id }))).await.unwrap_err();
        assert_eq!(status(e), (409, "account “one” does not fit the engine “codex”: choose an account of this engine or the project gate — nothing was changed".to_string()));
        assert!(a.asked().is_empty());
        // named, the gate
        let v = went(json!({ "agent": "codex", "account": gpt.id })).await;
        assert_eq!((v["account"].as_str(), v["env"]["CODEX_HOME"].as_str(), v["unset"][0].as_str()), (Some(gpt.id.as_str()), Some(format!("/home/coder/.cloudos/accounts/{}", gpt.id).as_str()), Some("OPENAI_BASE_URL")));
        assert_eq!(went(json!({ "agent": "codex", "account": "" })).await, json!({ "agent": "codex", "account": "", "env": {}, "unset": [] }), "the gate chosen stays chosen");
        // none named, a default of another engine: Codex gets its own subscription, pi nothing — the gate, and no account's name on it
        s.set_project_account("alpha", Some(&one.id)).unwrap();
        for b in [json!({ "agent": "codex" }), json!({ "agent": "codex", "pool": true, "account": one.id })] { assert_eq!(went(b).await["account"].as_str(), Some(gpt.id.as_str())); }
        for engine in ["pi", "omp"] { assert_eq!(went(json!({ "agent": engine })).await, json!({ "agent": engine, "account": null, "env": {}, "unset": [] })); }
        // … a default that carries the engine: it, and a blocked one swapped for a free one of its pool — an account named is not
        *a.info.lock().unwrap() = json!({ "id": CHAT, "agent": "codex", "alive": false });
        assert_eq!(went(json!({ "agent": "claude", "pool": true })).await["account"].as_str(), Some(one.id.as_str()));
        s.block_account(&one.id, hour());
        let v = went(json!({ "agent": "claude", "pool": true })).await;
        assert_eq!((v["account"].as_str(), v["env"]["INVENTED_KEY"].as_str()), (Some(two.id.as_str()), Some("k-two")));
        assert_eq!(went(json!({ "agent": "claude", "account": one.id })).await["account"].as_str(), Some(one.id.as_str()));
    }

    /// "Don’t wait" — the engine of the choice that waits and `wait_tasks` alone — goes to the adapter as it is: no sign-in is looked for, and none
    /// is handed over, so nothing of the owner's choice is another's. With no choice of that engine there — a stale screen — it is refused, and
    /// nothing is asked: it would make one, on the gate and with no model. With anything else named it is a choice as any.
    #[tokio::test]
    async fn not_to_wait_changes_nothing_else_of_the_choice() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, c) = core(d.path(), &a).await;
        let gpt = account(&s, "codex", "gpt", false);
        // the owner's choice through the gate waits for the chat's tasks
        *a.info.lock().unwrap() = json!({ "id": CHAT, "agent": "claude", "alive": true, "engine_next": { "agent": "codex", "model": "kimi-k3", "effort": "high", "account": "", "at": 1, "waits": "tasks", "tasks": 2 } });
        for wait in [false, true] {
            assert_eq!(s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "codex", "wait_tasks": wait }))).await.unwrap(), json!({ "switched": "message" }));
            assert_eq!(a.choices(), [json!({ "agent": "codex", "wait_tasks": wait })]);
        }
        for next in [Value::Null, json!({ "agent": "pi", "at": 2 })] {
            *a.info.lock().unwrap() = json!({ "id": CHAT, "agent": "claude", "alive": true, "engine_next": next });
            let e = s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "codex", "wait_tasks": false }))).await.unwrap_err();
            assert_eq!(status(e), (409, "the chat no longer waits for the change to this engine: the change was cancelled or another one was chosen — nothing was changed".to_string()), "{next}");
            assert!(a.asked().is_empty(), "{next}");
        }
        assert!(s.account_handed_to(&gpt.id).await.is_empty());
        for more in [json!({ "agent": "codex", "wait_tasks": false, "account": "" }), json!({ "agent": "codex", "wait_tasks": false, "model": "gpt-6.2-sol", "account": "" }), json!({ "agent": "codex", "wait_tasks": false, "scope": "chat", "account": "" })] {
            s.session_engine_through(&c, "alpha", CHAT, choice(more.clone())).await.unwrap();
            assert_eq!(a.choices()[0]["env"], json!({}), "{more}");
        }
    }

    /// The core's own word of a sign-in that stands in for the one the owner would expect — a new chat has it in its feed — comes with the
    /// answer: a blocked default swapped for a free one of the pool, every sign-in of the engine blocked. None otherwise, and never the
    /// adapter's in its place; nor when the choice changed nothing.
    #[tokio::test]
    async fn what_stands_in_for_a_sign_in_is_said_in_the_answer() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("codex");
        let (s, c) = core(d.path(), &a).await;
        let (one, _two, gpt) = (account(&s, "claude", "one", true), account(&s, "claude", "two", true), account(&s, "codex", "gpt", false));
        s.set_project_account("alpha", Some(&one.id)).unwrap();
        let said = |agent: &'static str| { let (s, c, a) = (s.clone(), c.clone(), a.clone()); async move { a.answer(200, json!({ "switched": "message", "note": "x" })); s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": agent }))).await.unwrap() } };
        assert_eq!(said("claude").await, json!({ "switched": "message" }));
        s.block_account(&one.id, hour()); s.block_account(&gpt.id, hour());
        let v = said("claude").await;
        assert!(v["note"].as_str().is_some_and(|n| n.starts_with("account: one → two, the limit is used up")), "{v}");
        *a.info.lock().unwrap() = json!({ "id": CHAT, "agent": "claude", "alive": true });
        let v = said("codex").await;
        assert!(v["note"].as_str().is_some_and(|n| n.starts_with("the ChatGPT accounts hit their limit, resets in") && n.ends_with("— the chat goes through the project gate")), "{v}");
        a.answer(200, json!({ "switched": "same" }));
        assert_eq!(s.session_engine_through(&c, "alpha", CHAT, choice(json!({ "agent": "codex" }))).await.unwrap(), json!({ "switched": "same" }));
    }

    /// Two requests about one chat's engine go one after another: the owner takes the choice back while its sign-in is still being laid out in
    /// the workspace, and the way back comes after the choice — it would have found nothing to take back, and the choice would have landed
    /// after it. Another chat does not wait.
    #[tokio::test]
    async fn a_way_back_waits_for_the_choice_before_it() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let addr = serve(&a).await;
        let fake = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        { let mut i = fake.lock().unwrap(); i.running.push("ws-admin-alpha".into()); i.push_delay_ms = 600; }
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), fake).await);
        crate::tests::add_project(&s, "alpha", 1);
        s.agents.adapters.lock().unwrap().insert("alpha".into(), addr);
        account(&s, "codex", "gpt", false);
        let first = tokio::spawn({ let s = s.clone(); async move { s.session_engine("alpha", CHAT, choice(json!({ "agent": "codex" }))).await } });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(a.asked().is_empty(), "the sign-in is on its way");
        let began = std::time::Instant::now();
        assert_eq!(status(s.session_engine_drop("alpha", "another").await.unwrap_err()).0, 404);
        assert!(began.elapsed() < std::time::Duration::from_millis(300), "another chat waited {:?}", began.elapsed());
        s.session_engine_drop("alpha", CHAT).await.unwrap();
        assert_eq!(first.await.unwrap().unwrap()["switched"], "message");
        assert_eq!(a.asked().into_iter().map(|(p, _)| p.split(' ').next().unwrap().to_string()).collect::<Vec<_>>(), ["POST", "DELETE"]);
    }

    /// A ChatGPT sign-in the core itself holds blocked by its limit is no account for a Codex chat that names none — every turn there would be
    /// refused until the reset: the newest free one, else the gate, with a note. One of the pool with a free one beside it is swapped for
    /// that one, with the note of a swap, as before; one named is taken as named.
    #[tokio::test]
    async fn a_chatgpt_sign_in_out_of_its_limit_is_passed_over() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = core(d.path(), &Adapter::on("claude")).await;
        let claude = account(&s, "claude", "one", false);
        s.set_project_account("alpha", Some(&claude.id)).unwrap();
        let made = |more: Value| { let s = s.clone(); async move { let mut b = json!({ "agent": "codex", "title": "x" }); for (k, v) in more.as_object().unwrap() { b[k] = v.clone(); } s.resolve_session_account("alpha", &mut b).await.unwrap(); (b["account"].as_str().map(str::to_string), b["note"].as_str().map(str::to_string)) } };
        // (one after another: the ids are random, the moments are what "newest" goes by)
        let older = account(&s, "codex", "older", false);
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let newest = account(&s, "codex", "newest", false);
        assert_eq!(made(json!({})).await, (Some(newest.id.clone()), None));
        s.block_account(&newest.id, hour());
        assert_eq!(made(json!({})).await, (Some(older.id.clone()), None));
        assert_eq!(made(json!({ "account": newest.id })).await.0, Some(newest.id.clone()), "named: the owner's word");
        // … in the pool, the two of them: the swap of the pool and its note
        for x in [&older, &newest] { s.account_update(&x.id, AccountPatch { label: None, pool: Some(true) }).unwrap(); }
        let (id, note) = made(json!({})).await;
        assert!(id.as_deref() == Some(older.id.as_str()) && note.as_deref().is_some_and(|n| n.starts_with("account: newest → older, the limit is used up")), "{id:?} {note:?}");
        // every one blocked, in the pool or not: the gate, and why
        s.block_account(&older.id, hour());
        for pool in [true, false] {
            for x in [&older, &newest] { s.account_update(&x.id, AccountPatch { label: None, pool: Some(pool) }).unwrap(); }
            let (id, note) = made(json!({})).await;
            assert!(id.is_none() && note.as_deref().is_some_and(|n| n.starts_with("the ChatGPT accounts hit their limit, resets in") && n.ends_with("— the chat goes through the project gate")), "{pool}: {id:?} {note:?}");
        }
    }

    /// A project's default that is another engine's sign-in gives a new chat nothing, whatever the engine (before, Codex, pi and Oh My Pi
    /// went through the gate under its name, its CLAUDE_CONFIG_DIR in their environment); the gate and other proxies carry every one.
    #[tokio::test]
    async fn a_default_of_another_engine_is_no_ones_account() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = core(d.path(), &Adapter::on("claude")).await;
        let (claude, gate) = (account(&s, "claude", "one", false), account(&s, "gate", "proxy", false));
        let made = |agent: Value| { let s = s.clone(); async move { let mut b = json!({ "title": "x" }); if !agent.is_null() { b["agent"] = agent; } s.resolve_session_account("alpha", &mut b).await.unwrap(); b } };
        s.set_project_account("alpha", Some(&claude.id)).unwrap();
        for engine in ["codex", "pi", "omp", "antigravity", "dsh"] { assert_eq!(made(json!(engine)).await, json!({ "title": "x", "agent": engine }), "{engine}"); }
        for engine in [json!("claude"), Value::Null] { assert_eq!(made(engine).await["account"].as_str(), Some(claude.id.as_str())); }
        let gpt = account(&s, "codex", "gpt", false);
        assert_eq!(made(json!("codex")).await["account"].as_str(), Some(gpt.id.as_str()), "a subscription of its own is found, as with no default");
        s.set_project_account("alpha", Some(&gpt.id)).unwrap();
        assert_eq!(made(Value::Null).await, json!({ "title": "x" }), "nor does a ChatGPT sign-in go to Claude Code");
        s.set_project_account("alpha", Some(&gate.id)).unwrap();
        for engine in ["claude", "codex", "pi"] { assert_eq!(made(json!(engine)).await["account"].as_str(), Some(gate.id.as_str()), "{engine}"); }
    }

    /// A chat brought back goes on where its record says: the project's default, blocked by its limit, and its pool stand in only for a chat
    /// that runs on that default. One on another engine, on an account of its own, on the gate chosen by hand, one on its way to another
    /// engine, one never given an account gets nothing; nor does an account gone from the core stop a chat.
    #[tokio::test]
    async fn a_resume_leaves_a_chat_where_its_record_says() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = core(d.path(), &Adapter::on("claude")).await;
        let (one, two, gpt) = (account(&s, "claude", "one", true), account(&s, "claude", "two", true), account(&s, "codex", "gpt", false));
        let back = |rec: Value| { let s = s.clone(); async move { let mut b = json!({ "resume": CHAT }); s.resolve_account_of("alpha", &mut b, Some(&rec)).await.unwrap(); b } };
        let bare = json!({ "resume": CHAT });
        // no default: a Codex chat never given an account finds the subscription, as before; one on the gate the owner chose does not
        let v = back(json!({ "agent": "codex" })).await;
        assert_eq!((v["account"].as_str(), v["reassign"].as_bool()), (Some(gpt.id.as_str()), Some(true)));
        assert_eq!(back(json!({ "agent": "codex", "account": "" })).await, bare);
        assert_eq!(back(json!({ "agent": "codex", "account": gpt.id })).await, bare);
        s.set_project_account("alpha", Some(&one.id)).unwrap();
        // on the default, free: it, its sign-in laid out anew — nothing is moved
        let v = back(json!({ "agent": "claude", "account": one.id })).await;
        assert_eq!((v["account"].as_str(), v.get("reassign")), (Some(one.id.as_str()), None));
        // … out of its limit: the next of its pool — for a chat that runs on it, and for no other
        s.block_account(&one.id, hour());
        let v = back(json!({ "agent": "claude", "account": one.id })).await;
        assert_eq!((v["account"].as_str(), v["reassign"].as_bool()), (Some(two.id.as_str()), Some(true)));
        for (what, rec) in [("a Codex chat on its own sign-in", json!({ "agent": "codex", "account": gpt.id })), ("a Codex chat on the gate", json!({ "agent": "codex", "account": "" })), ("a Claude chat on the gate", json!({ "agent": "claude", "account": "" })),
            ("on another account", json!({ "agent": "claude", "account": two.id })), ("never given one", json!({ "agent": "claude" })), ("Codex, never given one", json!({ "agent": "codex", "account": null })),
            ("Codex under the default's name (a record of before)", json!({ "agent": "codex", "account": one.id })),
            ("on its way to another engine", json!({ "agent": "claude", "account": one.id, "engine_next": { "agent": "codex", "at": 1 } }))] { assert_eq!(back(rec).await, bare, "{what}"); }
        // the default gone from the core, its name still kept: the chat goes on by its record
        s.store.put_kv("accounts.default.alpha", &json!("claude-0000dead")).unwrap();
        assert_eq!(back(json!({ "agent": "claude", "account": "claude-0000dead" })).await, bare);
        assert!(s.resolve_session_account("alpha", &mut json!({ "agent": "claude" })).await.is_err(), "a new chat is told of it, as before");
    }

    /// The record is read before anything is decided: an adapter that does not say leaves the chat where it is — no stand-in on a guess —;
    /// the engine's own conversation from the disk, no record of ours, begins as a new chat; a resume with its account named reads nothing.
    #[tokio::test]
    async fn a_resume_reads_the_record_first() {
        let d = tempfile::tempdir().unwrap();
        let a = Adapter::on("claude");
        let (s, _) = core(d.path(), &a).await;
        let (one, two) = (account(&s, "claude", "one", true), account(&s, "claude", "two", true));
        s.set_project_account("alpha", Some(&one.id)).unwrap();
        s.block_account(&one.id, hour());
        // (the workspace of `alpha` has no address here: its adapter does not say)
        let mut b = json!({ "resume": CHAT });
        s.resolve_session_account("alpha", &mut b).await.unwrap();
        assert_eq!(b, json!({ "resume": CHAT }));
        let mut b = json!({ "resume": "the-engines-own" });
        s.resolve_account_of("alpha", &mut b, None).await.unwrap();
        assert_eq!((b["account"].as_str(), b["reassign"].as_bool()), (Some(two.id.as_str()), Some(true)), "no record: as a new chat");
        assert_eq!(s.resumed_record("srv", CHAT).await.unwrap().unwrap()["agent"], "claude");
        assert_eq!(s.resumed_record("srv", "the-engines-own").await.unwrap(), None);
    }
}
