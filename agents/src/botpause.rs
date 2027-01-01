//! A bot's "Pause", "Stop everything" and the owner's end of a wait, the service's side.
//!
//! **The pause is the host's** ("Cut off" puts it too): the bot's record keeps it — `paused`, `paused_at` (ms), `paused_by`:
//! `owner` | `stop_all` —, set by its routes here and never by the form (`CHANGEABLE`), and its settings file carries it
//! (`paused: {by, at}`, bots.rs `settings_body`) — written now while the workspace runs, and once it runs otherwise, as an
//! edit's (`save_and_write`). The adapter holds the bot by it (agentd botpause.rs): the bot starts no turn by itself, and the
//! owner's word goes. Only an adapter that says `bot_pause` in its health holds it: the routes here call nothing else —
//! refused in words, "update the workspace" (`why: "adapter"`), as the items are. A stopped workspace cannot be asked: the
//! pause is kept and written when it runs, and the answer says the file is behind.
//!
//! **"Stop everything"** — the adapter's route through the core's `bots_op` (`why: "core"` — a core of before): the pause
//! first in the adapter, the turns interrupted, the workers stopped, the continuations after the limit called off; then the
//! record and the settings say the pause (`stop_all`). One adapter that did not answer: the pause is kept all the same, and
//! the answer says what the adapter said — nothing (`stopped: null`) and why.
//!
//! **The owner's end of a wait** — the adapter's route as well: the wait is over with the reason `owner`, its wake leaves the
//! queue and the clock does not queue it again; the copy of the items follows the adapter's counter.
//!
//! What the adapter answers is the workspace's word: only its known fields go to the app, each checked.
use crate::bots::{self, Bot};
use crate::{App, ApiError};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::sync::Arc;

/// The adapter's `bot_pause` (its health) from which it holds the pause, "Stop everything" and the owner's end of a
/// wait (agentd botpause.rs `BOT_PAUSE`).
pub const PAUSE_FROM: u64 = 1;
/// … and from which it holds what its bots start by themselves after its start until the service says their settings are
/// fresh (bots.rs `on_subscribed`).
pub const FRESH_FROM: u64 = 2;
/// An answer of the adapter is read up to this.
const BODY_MAX: usize = 64 * 1024;
/// At most so many ids of each list of what "Stop everything" stopped are passed on (a bot has far fewer conversations
/// and workers).
const IDS_MAX: usize = 64;
const SAFE_MAX: u64 = 9_007_199_254_740_991;
const NO_CORE: crate::i18n::Text = text!("the platform's core does not let this request through to the workspace yet — update the platform and try again");

/// A refusal of these routes, with its word for the app: `why` — `adapter` (the workspace's adapter knows no pause), `core`
/// (the core does not pass the route on).
#[derive(Debug)]
pub struct No(pub StatusCode, pub crate::i18n::Said, pub Option<&'static str>);
impl IntoResponse for No {
    fn into_response(self) -> Response {
        let mut v = crate::i18n::body(&self.1);
        if let Some(w) = self.2 { v["why"] = json!(w); }
        (self.0, Json(v)).into_response()
    }
}
impl From<ApiError> for No { fn from(e: ApiError) -> Self { No(e.0, e.1, None) } }

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

fn no_adapter(ws: &str) -> No { No(StatusCode::CONFLICT, said!("the agent of the workspace {ws} cannot pause a bot yet — update the workspace and try again").into(), Some("adapter")) }
fn no_core() -> No { No(StatusCode::CONFLICT, NO_CORE.into(), Some("core")) }

/// Where the bot's workspace is for a pause: running, its adapter answering and holding pauses (`true`); stopped — nothing is
/// asked of it, the pause waits for it in the settings (`false`). Refused: its adapter knows no pause (409, `why: "adapter"`),
/// it does not answer, the workspace is gone (409, in the words of every route of a bot).
async fn ready(app: &App, b: &Bot) -> Result<bool, No> {
    match bots::reachable(app, &b.workspace).await {
        Ok(health) if health.get("bot_pause").and_then(|v| v.as_u64()).unwrap_or(0) >= PAUSE_FROM => Ok(true),
        Ok(_) => Err(no_adapter(&b.workspace)),
        Err(ApiError(_, m)) if m == bots::STOPPED => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The pause of record `r` put by `by` at `now` — the owner's "Pause" on a bot paused already keeps the pause it has;
/// "Stop everything" is the owner's latest word and puts its own —, or taken off (`by` None). Whether it changed.
fn set(r: &mut Bot, by: Option<&str>, now: i64) -> bool {
    match by {
        Some("owner") if r.paused => false,
        Some(by) => { r.paused = true; r.paused_at = Some(now); r.paused_by = Some(by.to_string()); true }
        None => { let was = r.paused || r.paused_at.is_some() || r.paused_by.is_some(); r.paused = false; r.paused_at = None; r.paused_by = None; was }
    }
}

fn settings_word(written: bool) -> &'static str { if written { "written" } else { "behind" } }

/// `POST /agents/api/bots/{id}/pause {paused: true | false}` — the owner's "Pause" and its lifting: the record says it
/// (`paused`, `paused_at`, `paused_by: "owner"`; a bot paused already keeps the pause it has), and the bot's settings file
/// carries it — written now while the workspace runs, or once it runs (`settings: "behind"`). The workspace must run with
/// an adapter that holds pauses, or be stopped. Lifting writes the file whatever the record said: a pause of "Stop
/// everything" the adapter still keeps from before ends by it. Under the bot's lock. The answer — `{bot, changed, settings:
/// "written" | "behind"}`.
pub async fn pause(State(app): State<Arc<App>>, Path(id): Path<String>, Json(body): Json<Value>) -> Result<Json<Value>, No> {
    let paused = body.get("paused").and_then(|p| p.as_bool()).ok_or_else(|| No(StatusCode::BAD_REQUEST, said!("paused must be true or false").into(), None))?;
    let b = bots::one(&app, &id)?;
    let lock = app.bots.of(&b.id);
    let _one = lock.lock().await;
    ready(&app, &b).await?;
    let mut changed = false;
    let (bot, written) = bots::save_and_write(&app, &b.id, |r| { changed = set(r, paused.then_some("owner"), now_ms()); changed }).await?;
    tracing::info!("bot “{}” ({}): {}", bot.name, bot.id, match (paused, changed) { (true, true) => "the owner set the pause", (true, false) => "the pause is on already", (false, true) => "the owner lifted the pause", (false, false) => "there was no pause" });
    Ok(Json(json!({ "bot": bot, "changed": changed, "settings": settings_word(written) })))
}

/// A list of ids the adapter answered, as it is passed on: plain ids, at most `IDS_MAX`; anything else — empty.
fn ids(v: Option<&Value>) -> Value { json!(v.and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| crate::ids::plain_id(x)).take(IDS_MAX).collect::<Vec<_>>()).unwrap_or_default()) }
/// A count the adapter answered: a number the app may count with, or 0.
fn count(v: Option<&Value>) -> u64 { v.and_then(|n| n.as_u64()).filter(|n| *n <= SAFE_MAX).unwrap_or(0) }

/// What "Stop everything" stopped, as the adapter said it (agentd botpause.rs `stop_route`), checked. `waited` — the workers whose
/// queue waited for the owner's pause alone and goes by itself no more, counted apart from the continuations after the limit; an
/// adapter of before says none: 0.
fn stopped_of(v: &Value) -> Value {
    json!({ "interrupted": ids(v.get("interrupted")), "asked": ids(v.get("asked")), "unsent": ids(v.get("unsent")), "terminal": ids(v.get("terminal")), "workers": ids(v.get("workers")), "continuations": count(v.get("continuations")), "waited": count(v.get("waited")), "queued": count(v.get("queued")) })
}

/// `POST /agents/api/bots/{id}/stop` — "Stop everything". A running workspace: its adapter must hold pauses (409, `why:
/// "adapter"`), and the core must pass the route on (409, `why: "core"`); the adapter puts the pause first, interrupts the
/// turns of the bot's conversations, stops its workers and calls the continuations after the limit off — the queues stay.
/// Then the record (`paused_by: "stop_all"`, `paused_at` now) and the settings file say the pause — also when the adapter did
/// not answer (`stopped: null`, `error` — why: what it did is not known). A stopped workspace: nothing runs there, the pause
/// waits in the settings (`stopped: null`, `settings: "behind"`). Under the bot's lock: no write of the settings comes
/// between the adapter's stop and the one that says the pause. The answer — `{bot, stopped: {interrupted, asked, unsent,
/// terminal, workers, continuations, waited, queued} | null, error?, settings}`.
pub async fn stop(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<Json<Value>, No> {
    let b = bots::one(&app, &id)?;
    let lock = app.bots.of(&b.id);
    let _one = lock.lock().await;
    let mut error = None;
    let stopped = if ready(&app, &b).await? {
        match crate::botitems::ask(&app, reqwest::Method::POST, &format!("/projects/{}/bots/{}/stop", b.workspace, b.id), Some(&json!({})), BODY_MAX).await {
            Ok(v) => stopped_of(&v),
            Err((_, why)) if crate::botitems::core_knows_not(&why) => return Err(no_core()),
            Err((code, why)) => { error = Some(t!("the bot is paused, but the workspace did not say what was stopped: {}", if code == 0 { why.clone() } else { crate::botitems::adapters_words(why.now()).to_string().into() })); Value::Null }
        }
    } else { Value::Null };
    let (bot, written) = bots::save_and_write(&app, &b.id, |r| set(r, Some("stop_all"), now_ms())).await?;
    tracing::info!("bot “{}” ({}): “Stop everything” — {}", bot.name, bot.id, if stopped.is_null() { error.clone().unwrap_or_else(|| "the workspace is stopped".into()) } else { stopped.to_string() });
    let mut out = json!({ "bot": bot, "stopped": stopped, "settings": settings_word(written) });
    if let Some(e) = error { out["error"] = json!(e); }
    Ok(Json(out))
}

/// `POST /agents/api/bots/{id}/waits/{wait}/end {epoch?}` — the owner ends a wait of the bot: the "×" of a wait on an item,
/// of a wake in a queue. `wait` — its id (`wait.id` of the item, `bot_event.wait` of the wake); `epoch` — the store's (the
/// copy has it): only that store's wait. The workspace must run, with an adapter that holds pauses; a core of before — 409,
/// `why: "core"`. The adapter's answer — `{wait, ended, chat?, item?, wake?}`: `ended: false` — there is no such wait (over
/// already); `wake` — `removed` (it waited in the queue and is out of it), `handed` (its engine has it or is taking it),
/// `none` (not woken yet). The copy of the items follows by the adapter's counter (`bot_items` frame).
pub async fn end_wait(State(app): State<Arc<App>>, Path((id, wait)): Path<(String, String)>, body: Option<Json<Value>>) -> Result<Json<Value>, No> {
    let n = Some(wait.as_str()).filter(|w| (1..=16).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit())).and_then(|w| w.parse::<u64>().ok()).filter(|n| (1..=SAFE_MAX).contains(n))
        .ok_or_else(|| No(StatusCode::NOT_FOUND, said!("wait not found: the number has 1 to 16 digits").into(), None))?;
    let body = body.map(|Json(v)| v).unwrap_or(Value::Null);
    let mut sent = json!({});
    match body.get("epoch") {
        None | Some(Value::Null) => {}
        Some(e) => { let e = e.as_str().filter(|e| (1..=64).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or_else(|| No(StatusCode::BAD_REQUEST, said!("epoch must be the epoch of the store: Latin letters and digits, up to 64 characters").into(), None))?; sent["epoch"] = json!(e); }
    }
    let b = bots::one(&app, &id)?;
    let health = bots::reachable(&app, &b.workspace).await?;
    if health.get("bot_pause").and_then(|v| v.as_u64()).unwrap_or(0) < PAUSE_FROM { return Err(no_adapter(&b.workspace)) }
    let v = match crate::botitems::ask(&app, reqwest::Method::POST, &format!("/projects/{}/bots/{}/waits/{n}/end", b.workspace, b.id), Some(&sent), BODY_MAX).await {
        Ok(v) => v,
        Err((_, why)) if crate::botitems::core_knows_not(&why) => return Err(no_core()),
        Err((code @ (400 | 404 | 409), why)) => return Err(No(StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY), crate::botitems::adapters_words(why.now()).to_string().into(), None)),
        Err((_, why)) => return Err(No(StatusCode::BAD_GATEWAY, said!("the workspace did not answer as it should: {why}").into(), None)),
    };
    let mut out = json!({ "wait": n, "ended": v.get("ended").and_then(|e| e.as_bool()).unwrap_or(false) });
    if let Some(c) = v.get("chat").and_then(|c| c.as_str()).filter(|c| crate::ids::plain_id(c)) { out["chat"] = json!(c); }
    if let Some(i) = v.get("item").and_then(|i| i.as_u64()).filter(|i| (1..=SAFE_MAX).contains(i)) { out["item"] = json!(i); }
    if let Some(w) = v.get("wake").and_then(|w| w.as_str()).filter(|w| matches!(*w, "removed" | "handed" | "none")) { out["wake"] = json!(w); }
    tracing::info!("bot “{}” ({}): the owner ended the wait {n} — {}", b.name, b.id, if out["ended"] == true { "done" } else { "it was gone already" });
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Query;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    const BOT: &str = "a1b2c3d4e5f6";
    const WS: &str = "orbit-api";
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const FILE: &str = "/home/coder/.cloudos/bots/a1b2c3d4e5f6.json";

    /// A core with one workspace and its adapter, as the tests tell it to be.
    #[derive(Default)]
    struct Core {
        stopped: AtomicBool,
        /// the adapter's health; None — it does not answer
        health: Mutex<Option<Value>>,
        /// a core of before: no route of a bot passes
        old_core: AtomicBool,
        /// what the adapter's routes answer: "Stop everything", the end of a wait (none — `{"ok": true}`)
        stop: Mutex<Option<(u16, Value)>>,
        end: Mutex<Option<(u16, Value)>>,
        /// the files of the workspace
        files: Mutex<HashMap<String, String>>,
        /// the calls: method and path (after /api), the body
        calls: Mutex<Vec<(String, Value)>>,
    }
    impl Core {
        fn level(&self, pause: Option<u64>) { let mut h = json!({ "version": "0.1.0", "bot_threads": true, "bot_items": 3, "bot_inbox": 1 }); if let Some(p) = pause { h["bot_pause"] = json!(p); } *self.health.lock().unwrap() = Some(h); }
        fn ops(&self) -> Vec<String> { self.calls.lock().unwrap().iter().map(|(o, _)| o.clone()).collect() }
        fn settings(&self) -> Option<Value> { self.files.lock().unwrap().get(FILE).map(|t| serde_json::from_str(t).unwrap()) }
    }

    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        core.level(Some(1));
        type S = State<Arc<Core>>;
        type Q = Query<HashMap<String, String>>;
        let answer = |a: Option<(u16, Value)>| match a { Some((code, v)) => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response(), None => Json(json!({ "ok": true })).into_response() };
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                (StatusCode::OK, Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": if c.stopped.load(Ordering::Relaxed) { "stopped" } else { "running" } } }))) }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move { match c.health.lock().unwrap().clone() { Some(h) => Json(h).into_response(), None => (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))).into_response() } }))
            .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/fs/file", axum::routing::put(|State(c): S, Query(q): Q, body: String| async move {
                c.calls.lock().unwrap().push((format!("PUT fs {}", q["path"]), Value::Null));
                c.files.lock().unwrap().insert(q["path"].clone(), body); Json(json!({})) }))
            .route("/api/projects/{p}/sessions/{id}/{what}", axum::routing::post(|| async { Json(json!({ "ok": true })) }))
            .route("/api/projects/{p}/bots/{*op}", axum::routing::any(move |State(c): S, method: axum::http::Method, Path((_, op)): Path<(String, String)>, body: String| async move {
                c.calls.lock().unwrap().push((format!("{method} bots/{op}"), serde_json::from_str(&body).unwrap_or(Value::Null)));
                if c.old_core.load(Ordering::Relaxed) { return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("bot: not found — {op}") }))).into_response() }
                let rest = op.split_once('/').map(|(_, r)| r).unwrap_or("");
                if rest == "stop" { return answer(c.stop.lock().unwrap().clone()) }
                if rest.starts_with("waits/") { return answer(c.end.lock().unwrap().clone()) }
                answer(None) }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([{ "id": BOT, "workspace": WS, "name": "Pilot", "slug": "pilot", "avatar": "face:pilot:blue", "chat_session": CHAT, "threads": [] }])).unwrap();
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "sessions": [], "ptys": [] })]);
        (app, core, dir)
    }
    fn record(app: &App) -> Bot { bots::one(app, BOT).unwrap() }
    fn refused<T: std::fmt::Debug>(r: Result<T, No>) -> (u16, String, Option<&'static str>) { match r { Ok(v) => panic!("expected a refusal, got {v:?}"), Err(No(c, m, w)) => (c.as_u16(), m.into(), w) } }
    async fn paused(app: &Arc<App>, on: bool) -> Result<Value, No> { pause(State(app.clone()), Path(BOT.to_string()), Json(json!({ "paused": on }))).await.map(|Json(v)| v) }
    async fn stopped(app: &Arc<App>) -> Result<Value, No> { stop(State(app.clone()), Path(BOT.to_string())).await.map(|Json(v)| v) }
    async fn ended(app: &Arc<App>, wait: &str, body: Value) -> Result<Value, No> { end_wait(State(app.clone()), Path((BOT.to_string(), wait.to_string())), Some(Json(body))).await.map(|Json(v)| v) }

    /// The owner's "Pause": the record keeps it — `paused`, `paused_at`, `paused_by: "owner"` — and the settings file carries
    /// it at once, while the workspace runs with an adapter that holds pauses; pressed again it keeps the pause it has;
    /// lifted, the fields go from both. An adapter of before is refused in words (`why: "adapter"`), one that does not answer
    /// too — and nothing changes. The form neither creates a paused bot nor pauses one. The service says it can (`features`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_pause_is_kept_in_the_record_and_written_into_the_settings() {
        let (app, core, dir) = rig().await;
        let before = now_ms();
        let v = paused(&app, true).await.unwrap();
        let at = v["bot"]["paused_at"].as_i64().unwrap();
        assert!(at >= before && at <= now_ms(), "ms: {at}");
        assert_eq!((v["bot"]["paused"].as_bool(), v["bot"]["paused_by"].as_str(), v["changed"].as_bool(), v["settings"].as_str()), (Some(true), Some("owner"), Some(true), Some("written")));
        assert_eq!(core.settings().unwrap()["paused"], json!({ "by": "owner", "at": at }));
        assert!(record(&app).paused);
        // pressed again: the pause it has
        let again = paused(&app, true).await.unwrap();
        assert_eq!((again["changed"].as_bool(), again["bot"]["paused_at"].as_i64()), (Some(false), Some(at)));
        // lifted: the fields go, the file says nothing of a pause
        let off = paused(&app, false).await.unwrap();
        assert_eq!((off["changed"].as_bool(), off["bot"].get("paused"), off["bot"].get("paused_at"), off["bot"].get("paused_by")), (Some(true), None, None, None), "{off}");
        assert_eq!(core.settings().unwrap().get("paused"), None);
        // an adapter of before, one that does not answer: refused, nothing changes
        let writes = core.ops().len();
        core.level(None);
        assert_eq!(refused(paused(&app, true).await), (409, format!("the agent of the workspace {WS} cannot pause a bot yet — update the workspace and try again"), Some("adapter")));
        *core.health.lock().unwrap() = None;
        let (code, words, why) = refused(paused(&app, true).await);
        assert!(code == 409 && words.starts_with("the workspace is running, but its agentd does not answer") && why.is_none(), "{words}");
        assert!(!record(&app).paused && core.ops().len() == writes, "nothing changed: {:?}", core.ops());
        // the body, a bot that is not there
        core.level(Some(1));
        assert_eq!(refused(pause(State(app.clone()), Path(BOT.to_string()), Json(json!({ "paused": "yes" }))).await).0, 400);
        assert_eq!(refused(pause(State(app.clone()), Path("ffffffffffff".to_string()), Json(json!({ "paused": true }))).await).0, 404);
        // the form: a field of the pause is not the form's
        let r = bots::update(State(app.clone()), Path(BOT.to_string()), Json(json!({ "paused": true, "paused_by": "owner", "role": "reviewer" }))).await.unwrap();
        assert!(!r.0.paused && r.0.paused_by.is_none() && r.0.role == "reviewer");
        assert_eq!(core.settings().unwrap().get("paused"), None);
        assert!(crate::api::FEATURES.contains(&"bot_pause"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace: nothing is asked of it, the pause is kept and its settings file marked behind; once the workspace
    /// runs, the hub's look writes it with the pause — before the host's inbox delivers anything there (bots.rs
    /// `settings_behind`). A pause put on another way meanwhile (the stop) is the latest word, and lifting it there works the
    /// same way.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_workspace_gets_the_pause_when_it_runs() {
        let (app, core, dir) = rig().await;
        core.stopped.store(true, Ordering::Relaxed);
        let v = paused(&app, true).await.unwrap();
        assert_eq!((v["bot"]["paused"].as_bool(), v["settings"].as_str()), (Some(true), Some("behind")));
        assert!(core.settings().is_none() && bots::settings_behind(&app, &bots::one(&app, BOT).ok().unwrap()), "behind, not written");
        let s = stopped(&app).await.unwrap();
        assert_eq!((s["stopped"].clone(), s["bot"]["paused_by"].as_str(), s["settings"].as_str()), (Value::Null, Some("stop_all"), Some("behind")));
        assert!(!core.ops().iter().any(|o| o.starts_with("POST bots/")), "the adapter of a stopped workspace is asked nothing");
        core.stopped.store(false, Ordering::Relaxed);
        let running: HashSet<String> = [WS.to_string()].into_iter().collect();
        assert_eq!(bots::refresh_stale(&app, &running).await, 1);
        assert_eq!(core.settings().unwrap()["paused"]["by"].as_str(), Some("stop_all"));
        assert!(!bots::settings_behind(&app, &bots::one(&app, BOT).ok().unwrap()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot on the owner's pause does not sleep by the schedule — neither at night nor in a pause of its work; the
    /// owner's "Sort out now" does not ask the schedule.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_paused_bot_does_not_sleep_by_the_schedule() {
        use crate::botsleep::{due, Seen};
        let (app, _core, dir) = rig().await;
        let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
        let dubai: chrono_tz::Tz = "Asia/Dubai".parse().unwrap();
        let quiet = json!({ "chat_busy": false, "budget_left": true, "pending": false, "fill_pct": 90, "lines_waiting": 3 });
        let mut night = record(&app);
        let mut idle = record(&app);
        idle.memory.sleep_when = "idle".into();
        idle.memory.sleep_idle_pct = 70;
        let t = at("2026-11-29T23:30:00Z");
        assert_eq!((due(&night, &quiet, &Seen::default(), Some(dubai), t), due(&idle, &quiet, &Seen::default(), Some(dubai), t)), (Some("night"), Some("idle")));
        for b in [&mut night, &mut idle] { set(b, Some("owner"), 1); }
        assert_eq!((due(&night, &quiet, &Seen::default(), Some(dubai), t), due(&idle, &quiet, &Seen::default(), Some(dubai), t)), (None, None), "paused: no sleep by the schedule");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub has subscribed to the adapter of a workspace: the settings files there that are behind their records — a pause
    /// put while it was stopped — are written at once, not at the next base look, and only then the adapter hears the settings
    /// of the workspace are fresh; with nothing behind, it hears so at once. An adapter of before (`bot_pause` 1 — it does not
    /// hold after its start) hears nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_subscription_writes_what_is_behind_and_says_the_settings_are_fresh() {
        let (app, core, dir) = rig().await;
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(paused(&app, true).await.unwrap()["settings"].as_str(), Some("behind"));
        core.stopped.store(false, Ordering::Relaxed);
        core.level(Some(2));
        assert!(bots::on_subscribed(&app, WS).await);
        let ops = core.ops();
        let (wrote, said) = (ops.iter().position(|o| o == &format!("PUT fs {FILE}")).unwrap(), ops.iter().position(|o| o == "POST bots/fresh").unwrap());
        assert!(wrote < said, "the settings first, then the word: {ops:?}");
        assert_eq!(core.settings().unwrap()["paused"]["by"].as_str(), Some("owner"));
        assert!(!bots::settings_behind(&app, &record(&app)));
        // nothing behind: the word at once, nothing written
        let n = core.ops().len();
        assert!(bots::on_subscribed(&app, WS).await);
        assert_eq!(core.ops()[n..], ["POST bots/fresh".to_string()]);
        // an adapter of before: nothing said
        core.level(Some(1));
        let n = core.ops().len();
        assert!(!bots::on_subscribed(&app, WS).await);
        assert!(core.ops()[n..].is_empty(), "{:?}", &core.ops()[n..]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Stop everything": the adapter's route is called first, and what it says it stopped goes on to the app — its known
    /// fields alone, checked —; then the record (`paused_by: "stop_all"`) and the settings say the pause. A core of before
    /// (`why: "core"`), an adapter of before (`why: "adapter"`): refused, nothing called, nothing changed. An adapter that
    /// does not answer: the pause is kept all the same, the answer says what is not known.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_all_calls_the_adapter_first_and_keeps_the_pause() {
        let (app, core, dir) = rig().await;
        *core.stop.lock().unwrap() = Some((200, json!({ "paused": { "by": "stop_all", "at": 1 }, "interrupted": [CHAT, "../x", 7], "asked": [], "unsent": ["c0000000-0000-4000-8000-0000000000c2", "<x>"], "terminal": [], "workers": ["10000000-0000-4000-8000-000000000001"], "continuations": 2, "waited": 2, "queued": 3, "evil": "<b>x</b>" })));
        let v = stopped(&app).await.unwrap();
        assert_eq!(v["stopped"], json!({ "interrupted": [CHAT], "asked": [], "unsent": ["c0000000-0000-4000-8000-0000000000c2"], "terminal": [], "workers": ["10000000-0000-4000-8000-000000000001"], "continuations": 2, "waited": 2, "queued": 3 }));
        // (`waited` is passed on as a count the app may count with; an adapter of before says none, and what is no such count is
        // none: 0)
        assert_eq!((stopped_of(&json!({}))["waited"].clone(), stopped_of(&json!({ "waited": "many" }))["waited"].clone(), stopped_of(&json!({ "waited": 9_007_199_254_740_993u64 }))["waited"].clone(), stopped_of(&json!({ "waited": 3 }))["waited"].clone()), (json!(0), json!(0), json!(0), json!(3)));
        assert_eq!((v["bot"]["paused"].as_bool(), v["bot"]["paused_by"].as_str(), v["settings"].as_str(), v.get("error")), (Some(true), Some("stop_all"), Some("written"), None));
        let ops = core.ops();
        let (called, wrote) = (ops.iter().position(|o| o == &format!("POST bots/{BOT}/stop")).unwrap(), ops.iter().position(|o| o == &format!("PUT fs {FILE}")).unwrap());
        assert!(called < wrote, "the adapter's stop first, then the settings: {ops:?}");
        assert_eq!(core.settings().unwrap()["paused"]["by"].as_str(), Some("stop_all"));
        // a pause of the owner's before it: "Stop everything" is the latest word
        paused(&app, false).await.unwrap();
        paused(&app, true).await.unwrap();
        assert_eq!(stopped(&app).await.unwrap()["bot"]["paused_by"].as_str(), Some("stop_all"));
        // a core of before, an adapter of before: refused, nothing changed
        paused(&app, false).await.unwrap();
        core.old_core.store(true, Ordering::Relaxed);
        assert_eq!(refused(stopped(&app).await), (409, NO_CORE.to_string(), Some("core")));
        assert!(!record(&app).paused);
        core.old_core.store(false, Ordering::Relaxed);
        core.level(None);
        let calls = core.ops().len();
        assert_eq!(refused(stopped(&app).await).2, Some("adapter"));
        assert!(!record(&app).paused && core.ops().len() == calls);
        // the adapter fails: the pause is kept, and the answer says what is not known
        core.level(Some(1));
        *core.stop.lock().unwrap() = Some((500, json!({ "error": "agentd: 500 — something broke" })));
        let v = stopped(&app).await.unwrap();
        assert_eq!((v["stopped"].clone(), v["bot"]["paused"].as_bool()), (Value::Null, Some(true)));
        assert!(v["error"].as_str().unwrap().starts_with("the bot is paused, but the workspace did not say what was stopped: "), "{v}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner ends a wait: the adapter's route through the core with the store's epoch; its answer, its known fields alone.
    /// The shapes, a stopped workspace, an adapter or a core of before, the adapter's refusal by its words.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owner_ends_a_wait_through_the_core() {
        let (app, core, dir) = rig().await;
        *core.end.lock().unwrap() = Some((200, json!({ "wait": 12, "ended": true, "chat": CHAT, "item": 3, "wake": "removed", "more": "x" })));
        assert_eq!(ended(&app, "12", json!({ "epoch": "e0f1" })).await.unwrap(), json!({ "wait": 12, "ended": true, "chat": CHAT, "item": 3, "wake": "removed" }));
        assert_eq!(core.calls.lock().unwrap().last().cloned(), Some((format!("POST bots/{BOT}/waits/12/end"), json!({ "epoch": "e0f1" }))));
        *core.end.lock().unwrap() = Some((200, json!({ "wait": 13, "ended": false })));
        assert_eq!(ended(&app, "13", json!({})).await.unwrap(), json!({ "wait": 13, "ended": false }));
        for bad in ["0", "x", "12345678901234567", "1.5"] { assert_eq!(refused(ended(&app, bad, json!({})).await).0, 404, "{bad}"); }
        assert_eq!(refused(ended(&app, "12", json!({ "epoch": "../x" })).await).0, 400);
        *core.end.lock().unwrap() = Some((404, json!({ "error": "agentd: 404 — bot ffff not found in this workspace" })));
        assert_eq!(refused(ended(&app, "12", json!({})).await).0, 404);
        *core.health.lock().unwrap() = None;
        assert!(refused(ended(&app, "12", json!({})).await).1.starts_with("the workspace is running, but its agentd does not answer"));
        core.level(None);
        assert_eq!(refused(ended(&app, "12", json!({})).await).2, Some("adapter"));
        core.level(Some(0));
        assert_eq!(refused(ended(&app, "12", json!({})).await).2, Some("adapter"));
        core.level(Some(1));
        core.old_core.store(true, Ordering::Relaxed);
        assert_eq!(refused(ended(&app, "12", json!({})).await), (409, NO_CORE.to_string(), Some("core")));
        core.old_core.store(false, Ordering::Relaxed);
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(ended(&app, "12", json!({})).await), (409, bots::STOPPED.to_string(), None));
        let _ = std::fs::remove_dir_all(dir);
    }
}
