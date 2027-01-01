//! Scheduled messages: "send in 15 min / 1 h / tomorrow" — the service holds the timer (the `scheduled` table), the
//! scheduler tick every 15 s. When due, the message goes to the session through the core: a stopped one is resumed, a
//! busy one — through the agentd queue (goes out after the turn). Anything missed while the service was down goes out
//! at the first tick.
use crate::{App, ApiError};
use anyhow::Result;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Scheduled {
    pub id: String,
    pub project: String,
    pub session: String,
    pub content: String,
    /// unix seconds
    pub at: i64,
    /// pending | sending | sent | failed
    pub status: String,
    pub created_at: i64,
    pub sent_at: Option<i64>,
    /// how it went: "sent" / "queued (session busy)" / "session resumed, sent"
    #[serde(default)]
    pub note: Option<String>,
    pub error: Option<String>,
    /// the record of the host's inbox a message to a bot's conversation became when it was due (botinbox.rs): what became of it
    /// is that record's
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<i64>,
}

fn now() -> i64 { chrono::Utc::now().timestamp() }

#[derive(Deserialize)]
pub struct ListQ { pub project: Option<String>, pub session: Option<String>, // / `all=1|true` — including sent and failed ones (like the core's `?all=1`)
    #[serde(default)] pub all: Option<String> }

pub async fn list(State(app): State<Arc<App>>, Query(q): Query<ListQ>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "scheduled": app.store.scheduled(q.project.as_deref(), q.session.as_deref(), !matches!(q.all.as_deref(), Some("1") | Some("true")))?, "now": now() })))
}

#[derive(Deserialize)]
pub struct NewScheduled { pub project: String, pub session: String, pub content: String, pub at: i64 }

pub async fn create(State(app): State<Arc<App>>, Json(b): Json<NewScheduled>) -> Result<Json<Value>, ApiError> {
    if b.content.trim().is_empty() { return Err(ApiError(StatusCode::BAD_REQUEST, said!("the message is empty").into())); }
    if b.at < now() - 60 { return Err(ApiError(StatusCode::BAD_REQUEST, said!("that time has passed already").into())); }
    if b.at > now() + 366 * 86400 { return Err(ApiError(StatusCode::BAD_REQUEST, said!("no further than a year ahead").into())); }
    if b.content.chars().count() > 100_000 { return Err(ApiError(StatusCode::BAD_REQUEST, said!("the message is longer than 100,000 characters").into())); }
    // both names come from a workspace's snapshot and go into the addresses of the core when the time comes
    if !crate::ids::plain_id(&b.project) || !crate::ids::plain_id(&b.session) { return Err(ApiError(StatusCode::BAD_REQUEST, said!("invalid workspace or chat name").into())); }
    let m = Scheduled { id: format!("sm_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]), project: b.project, session: b.session, content: b.content, at: b.at, status: "pending".into(), created_at: now(), sent_at: None, note: None, error: None, inbox: None };
    app.store.put_scheduled(&m)?;
    Ok(Json(serde_json::to_value(m)?))
}

pub async fn delete(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    if app.store.delete_scheduled(&id)? { Ok(StatusCode::NO_CONTENT) } else { Err(ApiError(StatusCode::NOT_FOUND, said!("no such message").into())) }
}

/// One tick: take the due ones and send them. A live busy session → the agentd queue; a free one → prompt; a stopped
/// one → resume, then prompt. One to a bot's conversation becomes a record of the host's inbox (botinbox.rs): delivered
/// when the workspace takes it, with a number, and "not delivered" when it does not.
pub async fn dispatch(app: &Arc<App>) {
    let due = match app.store.claim_due_scheduled(now()) { Ok(d) => d, Err(e) => { tracing::warn!("scheduled messages: {e:#}"); return } };
    for mut m in due {
        if let Some(r) = crate::botinbox::scheduled(app, &m) {
            match r { Ok(n) => { m.status = "sent".into(); m.sent_at = Some(now()); m.note = Some(t!("in the host's inbox: no. {n}")); m.inbox = Some(n); m.error = None; } Err(e) => { m.status = "failed".into(); m.error = Some(e.into()); } }
            let _ = app.store.put_scheduled(&m);
            continue
        }
        let res = send(app, &m).await;
        match res {
            Ok(how) => { m.status = "sent".into(); m.sent_at = Some(now()); m.note = Some(how); m.error = None; tracing::info!("scheduled message {} → {}/{}: {}", m.id, m.project, &m.session[..8.min(m.session.len())], m.note.as_deref().unwrap_or("")); }
            Err(e) => { m.status = "failed".into(); m.error = Some(format!("{e:#}")); tracing::warn!("scheduled message {}: {e:#}", m.id); }
        }
        let _ = app.store.put_scheduled(&m);
    }
}

async fn send(app: &Arc<App>, m: &Scheduled) -> Result<String> {
    // a message kept from before the names were checked at the door
    if !crate::ids::plain_id(&m.project) || !crate::ids::plain_id(&m.session) { anyhow::bail!(said!("invalid workspace or chat name")); }
    deliver(app, &m.project, &m.session, &json!(m.content)).await
}

/// `content` to conversation `session` of `project` the way a scheduled message goes (and the host's inbox sends one the way of before,
/// botinbox.rs): a live busy conversation — the agentd queue; a free one — prompt; a stopped one — resume, then prompt. One the owner has
/// chosen another engine for (`engine_next`) is not resumed: that would start the engine it is leaving — the message itself takes the chat to
/// the new one. How it went, in words.
pub(crate) async fn deliver(app: &App, project: &str, session: &str, content: &serde_json::Value) -> Result<String> {
    let info = app.core_get(&format!("/projects/{project}/sessions/{session}")).await?;
    let alive = info.pointer("/info/alive").and_then(|v| v.as_bool()).unwrap_or(false);
    let status = info.pointer("/info/status").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if alive && status != "idle" {
        app.core_post(&format!("/projects/{project}/sessions/{session}/queue"), &json!({ "content": content })).await?;
        return Ok(t!("queued (the chat is busy)").into());
    }
    let resumed = !alive && !info.pointer("/info/engine_next").is_some_and(|n| !n.is_null());
    if resumed {
        app.core_post(&format!("/projects/{project}/sessions"), &json!({ "resume": session })).await?;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
    app.core_post(&format!("/projects/{project}/sessions/{session}/prompt"), &json!({ "content": content })).await?;
    Ok(if resumed { t!("the chat was resumed, sent").into() } else { t!("sent").into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message that comes due for a stopped chat: the chat is brought back first — but one the owner has chosen another engine for: that
    /// start would be the engine's it is leaving, and the message itself takes it to the new one.
    #[tokio::test(start_paused = true)]
    async fn a_chat_leaving_its_engine_is_not_brought_back_for_a_message() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        for (id, next, alive, went) in [("s1", json!(null), false, "the chat was resumed, sent"), ("s2", json!({ "agent": "codex", "at": 1 }), false, "sent"), ("s3", json!({ "agent": "codex", "at": 1 }), true, "sent")] {
            rec.answer(&format!("GET /api/projects/ws/sessions/{id}"), json!({ "info": { "id": id, "alive": alive, "status": if alive { "idle" } else { "exited" }, "engine_next": next } }));
            assert_eq!(deliver(&app, "ws", id, &json!("x")).await.unwrap(), went, "{id}");
        }
        assert_eq!(rec.seen().into_iter().filter(|h| h.starts_with("POST ")).collect::<Vec<_>>(), ["POST /api/projects/ws/sessions", "POST /api/projects/ws/sessions/s1/prompt", "POST /api/projects/ws/sessions/s2/prompt", "POST /api/projects/ws/sessions/s3/prompt"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The names of a scheduled message come from a workspace's snapshot: one that is not plain is refused at the door,
    /// and one kept from before is never sent.
    #[tokio::test]
    async fn names_that_are_not_plain_are_not_scheduled_or_sent() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        let at = now() + 600;
        for (project, session) in [("ws", "../../victim?"), ("../victim", "s1"), ("ws", "")] {
            let e = create(State(app.clone()), Json(NewScheduled { project: project.into(), session: session.into(), content: "x".into(), at })).await.unwrap_err();
            assert_eq!(e.0, StatusCode::BAD_REQUEST, "{project} {session}");
        }
        // `%41bc` would pass the core's own path check (it is `Abc` decoded); it is still not a plain id
        for session in ["../../victim?", "%41bc"] {
            let old = Scheduled { id: "sm_1".into(), project: "ws".into(), session: session.into(), content: "x".into(), at, status: "pending".into(), created_at: now(), sent_at: None, note: None, error: None, inbox: None };
            assert_eq!(send(&app, &old).await.unwrap_err().to_string(), "invalid workspace or chat name");
        }
        assert!(rec.seen().is_empty(), "{:?}", rec.seen());
        assert!(create(State(app.clone()), Json(NewScheduled { project: "ws".into(), session: "5e550001".into(), content: "x".into(), at })).await.is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
