//! What the service saw of the adapter of each workspace: the levels its `/health` says of the bots — `bot_pause` (the owner's pause),
//! `bot_inbox` (the host's inbox), `bot_host_limit` (the core's spending stop), `bot_account` (a new sign-in for the open conversations),
//! `bot_progress` and `bot_copies` (the workers' progress in the hub's frames and the bot's copies), `bot_requests` (the bots' requests to
//! the host), `bot_jobs` (the runs of the bots' jobs), `bot_inbox_ends` (how the turn of a run ended) and `bot_reports` (the bot's tool of a
//! report), `bot_opened` (the first turn of a conversation the bot opened), and `engine_switch` (a chat, a bot's or any other, goes on with
//! another engine) —, as the service read them last, and when. They are read wherever the service asks the adapter's health (bots.rs `ready`,
//! botitems.rs `read`), and each time the hub subscribes to a workspace (hub.rs `subscribe_loop`). A stopped workspace keeps the last seen, a
//! restart of the service too (the store's `bot_adapters`): the app says before a start that a pause will not hold there with an adapter of
//! before. The workspace's word: a level is a small number — a level not said, or not a number, is 0. `at` is when the service saw the
//! adapter last: the store has it within the hour (`AT_EVERY_MS`), and a workspace the core no longer has is forgotten (`only`).
use crate::App;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;

/// The levels kept, by the names of the adapter's health (agentd main.rs `health`).
pub const LEVELS: [&str; 13] = ["bot_pause", "bot_inbox", "bot_host_limit", "bot_account", "bot_progress", "bot_copies", "bot_requests", "bot_jobs", "bot_inbox_ends", "bot_reports", "bot_opened", "engine_switch", "bot_rooms"];
/// A level is at most this (agentd's are 1 and 2).
const LEVEL_MAX: u64 = 1000;
/// At most so many workspaces are kept: past it the one seen longest ago goes.
const KEPT_MAX: usize = 256;
const KV: &str = "bot_adapters";

/// When nothing else changed, the moment a workspace's adapter was seen is written into the store at most so often (ms): after a
/// restart of the service `at` is the last look within it.
const AT_EVERY_MS: i64 = 3_600_000;

/// The service's memory of them, read from the store once; and when this service last wrote each workspace's into the store.
#[derive(Default)]
pub struct Adapters { seen: Mutex<Option<HashMap<String, Value>>>, written: Mutex<HashMap<String, i64>> }

/// The levels of `health`: each of `LEVELS`, a number up to `LEVEL_MAX` or 0.
fn levels_of(health: &Value) -> Map<String, Value> {
    LEVELS.iter().map(|k| (k.to_string(), json!(health.get(*k).and_then(|v| v.as_u64()).filter(|n| *n <= LEVEL_MAX).unwrap_or(0)))).collect()
}

/// What the store keeps: workspace → `{<levels>, at}`; anything of another shape is none.
fn load(app: &App) -> HashMap<String, Value> {
    let all: Map<String, Value> = app.store.kv_or_default(KV);
    all.into_iter().filter(|(ws, v)| crate::bots::valid_workspace(ws) && v.is_object()).map(|(ws, v)| { let at = v.get("at").and_then(|a| a.as_i64()).unwrap_or(0); let mut l = levels_of(&v); l.insert("at".into(), json!(at)); (ws, Value::Object(l)) }).collect()
}

/// The adapter of workspace `ws` answered its health `health` at `now` (ms): its levels kept — into the store when they changed,
/// and when the moment the store has of it is `AT_EVERY_MS` old.
pub(crate) fn seen(app: &App, ws: &str, health: &Value, now: i64) {
    if !crate::bots::valid_workspace(ws) { return }
    let mut levels = levels_of(health);
    let mut g = app.bots.adapters.seen.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(|| load(app));
    let changed = m.get(ws).and_then(|v| v.as_object()).is_none_or(|v| LEVELS.iter().any(|k| v.get(*k) != levels.get(*k)));
    // (when the store had it last: this service's write — or, at its first look since the start, the moment the store has)
    let stored = m.get(ws).and_then(|v| v.get("at")).and_then(|a| a.as_i64()).unwrap_or(0);
    let mut written = app.bots.adapters.written.lock().unwrap_or_else(|p| p.into_inner());
    let due = changed || now.saturating_sub(*written.entry(ws.to_string()).or_insert(stored)) >= AT_EVERY_MS;
    levels.insert("at".into(), json!(now));
    m.insert(ws.to_string(), Value::Object(levels));
    if m.len() > KEPT_MAX {
        let oldest = m.iter().min_by_key(|(_, v)| v.get("at").and_then(|a| a.as_i64()).unwrap_or(0)).map(|(k, _)| k.clone());
        if let Some(k) = oldest { m.remove(&k); written.remove(&k); }
    }
    if due {
        match app.store.put_kv(KV, &json!(m)) { Ok(()) => { written.insert(ws.to_string(), now); } Err(e) => tracing::warn!("the levels of the workspaces' agents were not saved: {e:#}") }
    }
}

/// The workspaces the core has now (api.rs `collect`, from its list of projects): the adapters of the others are forgotten — a
/// workspace removed, and one of the same name made anew, does not show the levels of the one before.
pub(crate) fn only(app: &App, names: &[&str]) {
    let mut g = app.bots.adapters.seen.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(|| load(app));
    let before = m.len();
    m.retain(|ws, _| names.contains(&ws.as_str()));
    if m.len() == before { return }
    app.bots.adapters.written.lock().unwrap_or_else(|p| p.into_inner()).retain(|ws, _| names.contains(&ws.as_str()));
    if let Err(e) = app.store.put_kv(KV, &json!(m)) { tracing::warn!("the levels of the workspaces' agents were not saved: {e:#}"); }
}

/// The adapter of workspace `ws` as the service saw it last (`adapter` of its project in `/workspaces` and in the hub's base
/// snapshot): `{bot_pause, bot_inbox, bot_host_limit, bot_account, bot_progress, bot_copies, bot_requests, at}` — `at`, when (ms). Null —
/// never seen.
pub(crate) fn of(app: &App, ws: &str) -> Value {
    let mut g = app.bots.adapters.seen.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(|| load(app)).get(ws).cloned().unwrap_or(Value::Null)
}

/// The hub has subscribed to workspace `ws` (hub.rs `subscribe_loop`): its adapter's health is read now, and its levels kept
/// (`seen`, through bots.rs `ready`) — an adapter the workspace's update brought is known from its first minute.
pub(crate) async fn look(app: &App, ws: &str) { let _ = crate::bots::reachable(app, ws).await; }

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::Json;
    use std::sync::Arc;

    /// The levels of a workspace's adapter as the service read them last: every one of them, 0 for what the health does not say
    /// or says in no small number; read on through the health the service asks for itself; in the project's record of
    /// `/workspaces`, and over a restart of the service; a stopped workspace keeps the last seen.
    #[tokio::test]
    async fn the_level_of_an_adapter_is_kept_as_last_seen() {
        let health = Arc::new(Mutex::new(json!({ "version": "0.1.0", "bot_threads": true, "bot_pause": 1, "bot_inbox": 1 })));
        let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (h, r, r2) = (health.clone(), running.clone(), running.clone());
        let status = |r: &std::sync::atomic::AtomicBool| if r.load(std::sync::atomic::Ordering::SeqCst) { "running" } else { "stopped" };
        let router = axum::Router::new()
            .route("/api/projects", axum::routing::get(move || { let r = r.clone(); async move { Json(json!([{ "name": "ws", "workspace": { "status": status(&r) } }, { "name": "other", "workspace": { "status": "stopped" } }])) } }))
            .route("/api/projects/{p}", axum::routing::get(move |axum::extract::Path(p): axum::extract::Path<String>| { let r = r2.clone(); async move { Json(json!({ "name": p, "workspace": { "status": if p == "ws" { status(&r) } else { "stopped" } } })) } }))
            .route("/api/projects/{p}/agentd", axum::routing::get(move |State(h): State<Arc<Mutex<Value>>>| async move { Json(h.lock().unwrap().clone()) }).with_state(h))
            .route("/api/projects/{p}/sessions", axum::routing::get(|| async { Json(json!([])) }))
            .route("/api/projects/{p}/ptys", axum::routing::get(|| async { Json(json!([])) }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        assert_eq!(of(&app, "ws"), Value::Null, "never seen");
        look(&app, "ws").await;
        let v = of(&app, "ws");
        assert_eq!((v["bot_pause"].clone(), v["bot_inbox"].clone(), v["bot_host_limit"].clone(), v["bot_account"].clone(), v["bot_progress"].clone(), v["bot_copies"].clone()), (json!(1), json!(1), json!(0), json!(0), json!(0), json!(0)));
        assert!(v["at"].as_i64().unwrap() > 1_700_000_000_000);
        // the workspace is updated: the new adapter's levels, read where the service asks the health for itself
        *health.lock().unwrap() = json!({ "bot_pause": 2, "bot_inbox": 1, "bot_host_limit": 1, "bot_account": 1, "bot_progress": 1, "bot_copies": 1, "bot_requests": 1, "bot_jobs": 1, "bot_opened": 1, "engine_switch": 1, "bot_items": 3 });
        crate::bots::reachable(&app, "ws").await.unwrap();
        let levels = |v: &Value| LEVELS.map(|k| v[k].as_u64().unwrap());
        assert_eq!(levels(&of(&app, "ws")), [2, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 0]);
        // in the record of the project, and the workspace stopped: the last seen; another never seen — null
        running.store(false, std::sync::atomic::Ordering::SeqCst);
        let c = crate::api::collect(&app).await.unwrap();
        let p = |n: &str| c.projects.iter().find(|p| p["name"] == n).unwrap().clone();
        assert_eq!((levels(&p("ws")["adapter"]), p("other")["adapter"].clone()), ([2, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 0], Value::Null));
        // a hostile health: no small number is no level
        *health.lock().unwrap() = json!({ "bot_pause": "2", "bot_inbox": -1, "bot_host_limit": 1e300, "bot_account": 1_000_001, "bot_progress": [1], "bot_copies": { "x": 1 }, "bot_requests": "1", "bot_jobs": 1.5 });
        running.store(true, std::sync::atomic::Ordering::SeqCst);
        look(&app, "ws").await;
        assert_eq!(levels(&of(&app, "ws")), [0; 13]);
        // over a restart of the service: from the store
        *health.lock().unwrap() = json!({ "bot_pause": 2, "bot_inbox": 1 });
        look(&app, "ws").await;
        *app.bots.adapters.seen.lock().unwrap() = None;
        assert_eq!(levels(&of(&app, "ws")), [2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `at` is when the service saw the adapter last, after a restart of the service too: the moment is written into the store
    /// with the levels the same at most once an hour — a restart says the last look within the hour; a workspace the core no
    /// longer has is forgotten.
    #[tokio::test]
    async fn at_is_the_last_look_and_a_workspace_gone_is_forgotten() {
        const T: i64 = 1_795_000_000_000;
        let router = axum::Router::new().route("/api/projects", axum::routing::get(|| async { Json(json!([{ "name": "ws", "workspace": { "status": "stopped" } }])) }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        let restart = |app: &App| { *app.bots.adapters.seen.lock().unwrap() = None; app.bots.adapters.written.lock().unwrap().clear(); };
        let health = json!({ "bot_pause": 2, "bot_inbox": 1 });
        seen(&app, "ws", &health, T);
        seen(&app, "ws", &health, T + 600_000);
        assert_eq!(of(&app, "ws")["at"], json!(T + 600_000), "in memory: the last look");
        restart(&app);
        assert_eq!(of(&app, "ws")["at"], json!(T), "ten minutes on: not written yet");
        seen(&app, "ws", &health, T + 3_000_000);
        seen(&app, "ws", &health, T + AT_EVERY_MS);
        restart(&app);
        assert_eq!(of(&app, "ws")["at"], json!(T + AT_EVERY_MS), "an hour after the store's: written");
        // the levels change: written at once
        seen(&app, "ws", &json!({ "bot_pause": 2, "bot_inbox": 1, "bot_progress": 1 }), T + AT_EVERY_MS + 1_000);
        restart(&app);
        assert_eq!((of(&app, "ws")["at"].clone(), of(&app, "ws")["bot_progress"].clone()), (json!(T + AT_EVERY_MS + 1_000), json!(1)));
        // a workspace the core no longer has: forgotten, over a restart too
        seen(&app, "gone", &health, T);
        assert!(of(&app, "gone").is_object());
        crate::api::collect(&app).await.unwrap();
        assert!(of(&app, "gone").is_null() && of(&app, "ws").is_object());
        restart(&app);
        assert!(of(&app, "gone").is_null() && of(&app, "ws").is_object());
        let _ = std::fs::remove_dir_all(dir);
    }
}
