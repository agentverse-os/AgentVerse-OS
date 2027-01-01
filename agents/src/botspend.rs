//! The core's verdict on the spending of a workspace, for the turns its bots start by themselves.
//!
//! The core holds its day limits of spending (cloudd budgets.rs: the last 24 hours, "stop" or "warn", a workspace's own and the
//! total) at the owner's word alone; what a bot starts by itself — its workers' events, the wakes, the continuations, the workers
//! it starts — reaches the core's ledger afterwards and goes past its "stop". The workspace never comes to the host, so the host
//! takes the verdict there: every base look of the hub (30 s) the service asks the core for its limits (`GET
//! /agents/budgets/state`, one call for all) for the running workspaces with bots, and when a workspace's verdict changes — a stop
//! put or lifted (with a margin: `LIFT_SHARE`), or held by another limit — keeps it (kv `bots_host_limit`). The settings file of
//! every bot there that does not carry the verdict kept is written anew (`write`, under the bot's lock, no change of the record):
//! it carries `host_limit: {stop, reason, at}` (`for_file`: the limit only as `workspace` or `platform`, nothing of what is left —
//! the whole verdict is the owner's app's, in the records of the bots: `for_app`). bots.rs `write_settings` lays it in at every
//! write of the file, and this service keeps in memory what it laid there (`written`): after a start of the service that is not
//! known, and the first look writes every file; a write that did not go is written by the next look. A verdict that has not changed
//! writes nothing more; a core that does not answer changes none; "warn" stops nothing. A stop that stands is written again every
//! `REFRESH_MS`, its moment fresh: the adapter holds by a verdict no older than a day (agentd botspend.rs), so a service that is
//! gone does not hold the bots for good. A stopped workspace's verdict is seen by the same one request of the base look — the
//! records of its bots say it fresh to the app (`for_app`) —, and neither kept nor written: once it runs, the hub's subscription to
//! its adapter takes the verdict first (`on_subscribed`), before the files behind their records are written and the adapter hears
//! they are fresh.
use crate::bots::{self, Bot};
use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// kv: the verdict the settings files of each workspace carry, or are to carry once it runs: workspace → `Verdict`.
const KEY: &str = "bots_host_limit";
/// A stop that stands is written again this often (ms), its moment fresh: the adapter holds by a verdict no older than a day.
pub const REFRESH_MS: i64 = 6 * 3_600_000;
/// The share of its day a limit is to have free before the stop it put is lifted (the core does not do so): the stop is put as
/// the core blocks (`blocked`) and lifted once at least this much of `per_day` is free under the limit that held it, so it
/// does not come and go with every turn at the edge of a sliding day. Between the two the core takes the owner's word, and the
/// bot's own moves wait.
pub const LIFT_SHARE: f64 = 0.10;

/// The core's verdict on a workspace (`host_limit` of its bots' settings): `stop` — a "stop" limit of the workspace or the
/// total is used up, and the core lets no new turn of the workspace through; `reason` — the limit it is about: `workspace` (its
/// own), `total`, `none` (no "stop" limit applies); `left` — what is left under that limit ($, 0 with a stop; none without
/// one); `at` — when the service had it from the core (ms).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Verdict { pub stop: bool, pub reason: String, #[serde(default, skip_serializing_if = "Option::is_none")] pub left: Option<f64>, pub at: i64 }

/// The verdict for workspace `ws` at `now` (ms) from the core's limits (`list`, `budgets/state`: `{scope, per_day, action,
/// spent, blocked}`): the "stop" limits of the workspace and the total — a used-up one (`blocked`, the very check the core turns
/// a prompt away by) is a stop, the workspace's own named before the total; none used up, the stop kept (`was`) stands while the
/// limit that put it has less than `LIFT_SHARE` of its day free — removed, made "warn", or raised so that the share is free, it
/// lets go at once —; without one, the limit nearest to its stop and what is left under it. "Warn" and another workspace's
/// limits count for nothing. None — the answer is no list.
pub fn verdict_of(list: &Value, ws: &str, now: i64, was: Option<&Verdict>) -> Option<Verdict> {
    let mut stops: Vec<(&'static str, f64, bool, f64)> = list.as_array()?.iter().filter_map(|b| {
        let reason = match b.get("scope").and_then(|s| s.as_str())? { s if s == ws => "workspace", "total" => "total", _ => return None };
        if b.get("action").and_then(|a| a.as_str()) != Some("stop") { return None }
        let per_day = b.get("per_day").and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x > 0.0)?;
        let spent = b.get("spent").and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or(0.0);
        Some((reason, ((per_day - spent).max(0.0) * 10_000.0).round() / 10_000.0, b.get("blocked").and_then(|x| x.as_bool()) == Some(true), per_day))
    }).collect();
    // the workspace's own first: the owner set it for this one
    stops.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.total_cmp(&b.1)).then((a.0 != "workspace").cmp(&(b.0 != "workspace"))));
    let standing = was.filter(|w| w.stop).and_then(|w| stops.iter().find(|s| s.0 == w.reason && s.1 < LIFT_SHARE * s.3));
    Some(match (stops.first(), standing) {
        (Some((reason, _, true, _)), _) => Verdict { stop: true, reason: reason.to_string(), left: Some(0.0), at: now },
        (_, Some((reason, left, _, _))) => Verdict { stop: true, reason: reason.to_string(), left: Some(*left), at: now },
        (Some((reason, left, false, _)), None) => Verdict { stop: false, reason: reason.to_string(), left: Some(*left), at: now },
        (None, None) => Verdict { stop: false, reason: "none".into(), left: None, at: now },
    })
}

/// Whether verdict `now` is to be written over `was`, what the files of the workspace carry: a stop put or lifted; a stop that
/// stands by another limit now (the owner raised the workspace's, and the platform's holds — the files say which); a stop that
/// stands, written `REFRESH_MS` ago or more. Never anything else — what is left changes with every turn, and the adapter holds
/// by the stop alone. No verdict before: only a stop (a file without the field holds nothing).
pub fn changed(was: Option<&Verdict>, now: &Verdict) -> bool {
    match was { None => now.stop, Some(w) => w.stop != now.stop || (now.stop && (w.reason != now.reason || now.at - w.at >= REFRESH_MS)) }
}

fn kept(app: &App) -> Map<String, Value> { app.store.kv_or_default(KEY) }

/// The verdict kept for workspace `ws`: what the settings files of its bots are to carry. None — none yet.
pub(crate) fn of(app: &App, ws: &str) -> Option<Value> { kept(app).get(ws).cloned() }

/// The verdict as the settings files of workspace `ws` carry it (bots.rs `write_settings` lays it into every one it writes, and
/// keeps what it laid: `written`): `{stop, reason, at}` — the limit named only as the workspace's own (`workspace`), the
/// platform's (`platform`: the total of all the workspaces), or none; nothing of what is left (the workspace learns no more of
/// the owner's spending elsewhere than that the platform's limit holds it). None — none: the file carries no `host_limit`.
pub(crate) fn for_file(app: &App, ws: &str) -> Option<Value> {
    let v = serde_json::from_value::<Verdict>(of(app, ws)?).ok()?;
    Some(serde_json::json!({ "stop": v.stop, "reason": if v.reason == "total" { "platform" } else { v.reason.as_str() }, "at": v.at }))
}

/// The verdict on workspace `ws` for the owner's app (bots.rs `list`: `host_limit` of each bot's record) — the latest the
/// service had from the core (`seen`; what is left as of its `at`), else the one kept; whole: the limit named as the core names
/// it (`workspace`, `total`, `none`), and what is left under it. None — none known.
pub(crate) fn for_app(app: &App, ws: &str) -> Option<Value> {
    let seen = app.bots.spend.seen.lock().unwrap_or_else(|p| p.into_inner()).get(ws).cloned();
    seen.and_then(|v| serde_json::to_value(v).ok()).or_else(|| of(app, ws))
}

/// What this service keeps of the verdicts in its memory (`app.bots.spend`): what the settings file of each bot carries since
/// this service last wrote it (`written`: bot → its `host_limit`, None — none) — a bot not there is not written since the
/// service started, and what its file carries is not known —; the verdict of each workspace as the core gave it last (`seen`,
/// for the app); one look at the core's limits and the verdicts kept at a time (`look`: not the writes of the files after it —
/// a subscription waits for no other workspace's writes); one base look at a time (`base`: the next skips its turn while one
/// is under way, its writes too).
#[derive(Default)]
pub struct Spend { written: std::sync::Mutex<HashMap<String, Option<Value>>>, seen: std::sync::Mutex<HashMap<String, Verdict>>, look: tokio::sync::Mutex<()>, base: tokio::sync::Mutex<()> }

/// The settings file of bot `id` has been written with `host_limit` (bots.rs `write_settings`): what it carries now. Kept after
/// the write, for that file alone, as the price table is (`prices_note`): what is kept never runs ahead of the file.
pub(crate) fn written(app: &App, id: &str, host_limit: Option<Value>) { app.bots.spend.written.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string(), host_limit); }

/// Bot `id` is gone (bots.rs `delete`): nothing is kept of its file.
pub(crate) fn gone(app: &App, id: &str) { app.bots.spend.written.lock().unwrap_or_else(|p| p.into_inner()).remove(id); }

/// Whether the settings file of bot `b` does not carry the verdict kept for its workspace — or nobody knows what it carries:
/// not written since this service started (a look cut between the kept verdict and the files, a file a service of before wrote
/// without the field).
pub(crate) fn behind(app: &App, b: &Bot) -> bool { app.bots.spend.written.lock().unwrap_or_else(|p| p.into_inner()).get(&b.id) != Some(&for_file(app, &b.workspace)) }

/// One change of the kept verdicts at a time.
static KEEP: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn keep(app: &App, ws: &str, v: &Verdict) -> anyhow::Result<()> {
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = kept(app);
    all.insert(ws.to_string(), serde_json::to_value(v)?);
    app.store.put_kv(KEY, &Value::Object(all))
}

/// One look at the verdicts of workspaces `wss` (running ones) at `now` (ms): the core's limits asked once — a core that does not
/// answer, or answers no list, changes nothing —; the verdict of each workspace with bots that changed (`changed`) is kept — one
/// such look at a time (`Spend::look`), its writes outside it. A verdict that cannot be kept is not written either: the next
/// look tries again. Then the files: every bot of these workspaces
/// whose settings file does not carry the verdict kept for its workspace, or of which this service does not know what it carries
/// (`behind`: the first look after the service's start writes every one, with a stop or without), is written anew with it
/// (`write`). The workspaces whose verdict changed.
pub async fn look_at(app: &App, wss: &[String], now: i64) -> Vec<String> { look_all(app, wss, &[], now).await }

/// `look_at` of the running workspaces `wss`, and of the stopped ones `idle` besides, by the same one request to the core: the
/// verdict of a stopped one is seen for the app (`for_app`: the records of its bots say it fresh), and neither kept nor written
/// into its files — its subscription takes it once it runs (`on_subscribed`). The apps hear of a stop of a stopped workspace put
/// or lifted, or held by another limit.
async fn look_all(app: &App, wss: &[String], idle: &[String], now: i64) -> Vec<String> {
    let all: Vec<Bot> = bots::all(app);
    let wss: Vec<&String> = wss.iter().filter(|w| all.iter().any(|b| &b.workspace == *w)).collect();
    let idle: Vec<&String> = idle.iter().filter(|w| !wss.contains(w) && all.iter().any(|b| &b.workspace == *w)).collect();
    if wss.is_empty() && idle.is_empty() { return Vec::new() }
    let (mut out, mut told) = (Vec::new(), false);
    let one = app.bots.spend.look.lock().await;
    match app.core_get("/agents/budgets/state").await {
        Err(e) => tracing::info!("the core's spending limits were not read — the verdict for the bots stays as it is: {e:#}"),
        Ok(list) => {
            for ws in &wss {
                let was = of(app, ws).and_then(|x| serde_json::from_value::<Verdict>(x).ok());
                let Some(v) = verdict_of(&list, ws, now, was.as_ref()) else { tracing::info!("the core's spending limits came not as a list — the verdict for the bots stays as it is"); break };
                app.bots.spend.seen.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string(), v.clone());
                if !changed(was.as_ref(), &v) { continue }
                if let Err(e) = keep(app, ws, &v) { tracing::warn!("the core's verdict on the spending of {ws} was not saved — the next look tries again: {e:#}"); continue }
                tracing::info!("{ws}: the core's spending limit — {} ({}), the bots' settings files are being written anew", if v.stop { "stop" } else { "no stop" }, v.reason);
                out.push(ws.to_string());
            }
            for ws in &idle {
                // (the margin of the lift as for a running one: by what the app was told last, or what is kept)
                let was = app.bots.spend.seen.lock().unwrap_or_else(|p| p.into_inner()).get(*ws).cloned().or_else(|| of(app, ws).and_then(|x| serde_json::from_value::<Verdict>(x).ok()));
                let Some(v) = verdict_of(&list, ws, now, was.as_ref()) else { break };
                told |= was.as_ref().is_none_or(|w| w.stop != v.stop || (v.stop && w.reason != v.reason));
                app.bots.spend.seen.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string(), v);
            }
        }
    }
    drop(one);
    // (the apps hear of a verdict kept anew, and of one of a stopped workspace that changed: the records of the bots carry it —
    // bots.rs `list`)
    if !out.is_empty() || told { app.hub.bots_changed(); }
    for ws in wss {
        let ours: Vec<&Bot> = all.iter().filter(|b| &b.workspace == ws && behind(app, b)).collect();
        // (a workspace stopped since the hub's look is not written: its subscription writes its files once it runs)
        if ours.is_empty() || !bots::runs(app, ws).await { continue }
        for b in ours { write(app, &b.id).await; }
    }
    out
}

/// The settings file of bot `id` written anew with the verdict kept for its workspace, under the bot's lock, while it is behind
/// it (`behind`, looked at again under the lock: an edit or the look at the stale files may have written it meanwhile) — from
/// its record as it is, no change of the record (bots.rs `write_again`: a file that was behind its record is made good, and its
/// chat told what changed). One that does not write is not marked behind its record: the next look writes it, by what this
/// service knows the file carries. Whether it was written.
async fn write(app: &App, id: &str) -> bool {
    let lock = app.bots.of(id);
    let _one = lock.lock().await;
    let Ok(b) = bots::one(app, id) else { return false };
    if !behind(app, &b) { return false }
    match bots::write_again(app, &b).await {
        Ok(()) => true,
        Err(crate::ApiError(_, e)) => { tracing::info!("bot {}: the settings with the core's verdict were not written — the next look writes them: {e}", b.id); false }
    }
}

/// The hub's base look found these workspaces running (hub.rs, every 30 s): a look at their verdicts in the background — and at
/// the verdicts of the stopped workspaces with bots, by the same one request (`look_all`) —, skipped while the base look before
/// it is under way, its writes too. Nothing when there is no bot.
pub fn on_running(app: &Arc<App>, running: &[String]) {
    let all = bots::all(app);
    if all.is_empty() { return }
    let mut idle: Vec<String> = all.iter().map(|b| b.workspace.clone()).filter(|w| !running.contains(w)).collect();
    idle.sort();
    idle.dedup();
    let (app, running) = (app.clone(), running.to_vec());
    tokio::spawn(async move {
        let Ok(_one) = app.bots.spend.base.try_lock() else { return };
        look_all(&app, &running, &idle, chrono::Utc::now().timestamp_millis()).await;
    });
}

/// The hub has subscribed to the adapter of workspace `ws` (bots.rs `on_subscribed`): it has just started, or the service has —
/// its verdict now, its own files written with it, before the files behind their records are written and the adapter hears they
/// are fresh: a stop put or lifted while it was stopped holds from the first second. It waits for no write of another
/// workspace's files: only for a look at the core under way.
pub async fn on_subscribed(app: &App, ws: &str) {
    look_at(app, &[ws.to_string()], chrono::Utc::now().timestamp_millis()).await;
}

/// What this service keeps in memory of the files and of the core's verdicts, forgotten — as a restart of the service forgets it
/// (tests).
#[cfg(test)]
pub(crate) fn forget(app: &App) { app.bots.spend.written.lock().unwrap_or_else(|p| p.into_inner()).clear(); app.bots.spend.seen.lock().unwrap_or_else(|p| p.into_inner()).clear(); }

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, Query, State};
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::Json;
    use serde_json::json;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    const WS: &str = "orbit-api";
    const OTHER: &str = "ledger";
    const PILOT: &str = "a1b2c3d4e5f6";
    const OWL: &str = "b1b2c3d4e5f6";
    const HAWK: &str = "c1b2c3d4e5f6";
    fn file(id: &str) -> String { format!("/home/coder/.cloudos/bots/{id}.json") }

    /// A core with two workspaces and their adapters, as the tests tell them to be.
    #[derive(Default)]
    struct Core {
        stopped: AtomicBool,
        /// the core's limits (`budgets/state`); None — it does not answer
        limits: Mutex<Option<Value>>,
        /// the adapter's health
        health: Mutex<Value>,
        /// a write of a file fails; a write of these files fails; a write in these workspaces hangs (its adapter does not answer)
        broken: AtomicBool,
        refused: Mutex<HashSet<String>>,
        hung: Mutex<HashSet<String>>,
        files: Mutex<HashMap<String, String>>,
        calls: Mutex<Vec<String>>,
    }
    impl Core {
        fn settings(&self, id: &str) -> Option<Value> { self.files.lock().unwrap().get(&file(id)).map(|t| serde_json::from_str(t).unwrap()) }
        fn writes(&self) -> Vec<String> { self.calls.lock().unwrap().iter().filter(|c| c.starts_with("PUT fs")).cloned().collect() }
        fn limits(&self, v: Option<Value>) { *self.limits.lock().unwrap() = v; }
    }
    fn stop_of(ws: &str, spent: f64) -> Value { json!([{ "scope": ws, "per_day": 5.0, "action": "stop", "spent": spent, "pct": spent * 20.0, "blocked": spent >= 5.0 }]) }

    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        *core.health.lock().unwrap() = json!({ "version": "0.1.0", "bot_threads": true, "bot_items": 3, "bot_inbox": 1, "bot_pause": 2, "bot_host_limit": 1 });
        core.limits(Some(json!([])));
        type S = State<Arc<Core>>;
        type Q = Query<HashMap<String, String>>;
        let router = axum::Router::new()
            .route("/api/agents/budgets/state", axum::routing::get(|State(c): S| async move { c.calls.lock().unwrap().push("GET budgets".into()); match c.limits.lock().unwrap().clone() { Some(v) => Json(v).into_response(), None => (StatusCode::BAD_GATEWAY, Json(json!({ "error": "the storage is not available" }))).into_response() } }))
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": if c.stopped.load(Ordering::Relaxed) { "stopped" } else { "running" } } })) }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move { Json(c.health.lock().unwrap().clone()) }))
            .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/fs/file", axum::routing::put(|State(c): S, Path(p): Path<String>, Query(q): Q, body: String| async move {
                if c.broken.load(Ordering::Relaxed) || c.refused.lock().unwrap().contains(&q["path"]) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))).into_response() }
                if c.hung.lock().unwrap().contains(&p) { c.calls.lock().unwrap().push(format!("PUT fs {p} (hangs)")); tokio::time::sleep(std::time::Duration::from_secs(600)).await; }
                c.calls.lock().unwrap().push(format!("PUT fs {p} {}", q["path"]));
                c.files.lock().unwrap().insert(q["path"].clone(), body); Json(json!({})).into_response() }))
            .route("/api/projects/{p}/sessions/{s}/{what}", axum::routing::post(|State(c): S, Path((p, s, what)): Path<(String, String, String)>| async move {
                c.calls.lock().unwrap().push(format!("POST {p} sessions/{s}/{what}")); Json(json!({})) }))
            .route("/api/projects/{p}/bots/{*op}", axum::routing::any(|State(c): S, method: axum::http::Method, Path((p, op)): Path<(String, String)>| async move {
                c.calls.lock().unwrap().push(format!("{method} {p} bots/{op}")); Json(json!({ "fresh": true, "waited": false })) }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([
            { "id": PILOT, "workspace": WS, "name": "Pilot", "slug": "pilot", "avatar": "face:pilot:blue", "threads": [] },
            { "id": OWL, "workspace": WS, "name": "Owl", "slug": "owl", "avatar": "face:pilot:blue", "threads": [] },
            { "id": HAWK, "workspace": OTHER, "name": "Hawk", "slug": "hawk", "avatar": "face:pilot:blue", "threads": [] }])).unwrap();
        (app, core, dir)
    }
    fn running() -> Vec<String> { vec![WS.to_string(), OTHER.to_string()] }

    /// The verdict of the core's limits for a workspace: a used-up "stop" of its own or of the total is a stop — its own named
    /// first —; without one, the "stop" limit nearest to its stop and what is left under it; "warn" and another workspace's
    /// limits count for nothing; a first verdict is written only with a stop, then at a change of the stop and every
    /// `REFRESH_MS` while one stands.
    #[test]
    fn the_verdict_of_the_cores_limits() {
        let l = |list: Value| verdict_of(&list, WS, 7, None).unwrap();
        let lim = |scope: &str, per_day: f64, action: &str, spent: f64| json!({ "scope": scope, "per_day": per_day, "action": action, "spent": spent, "blocked": action == "stop" && spent >= per_day });
        assert_eq!(l(json!([])), Verdict { stop: false, reason: "none".into(), left: None, at: 7 });
        assert_eq!(l(json!([lim(WS, 5.0, "stop", 5.5)])), Verdict { stop: true, reason: "workspace".into(), left: Some(0.0), at: 7 });
        assert_eq!(l(json!([lim("total", 20.0, "stop", 21.0)])), Verdict { stop: true, reason: "total".into(), left: Some(0.0), at: 7 });
        assert_eq!(l(json!([lim("total", 20.0, "stop", 21.0), lim(WS, 5.0, "stop", 6.0)])).reason, "workspace", "its own first");
        assert_eq!(l(json!([lim("total", 20.0, "stop", 21.0), lim(WS, 5.0, "stop", 1.0)])), Verdict { stop: true, reason: "total".into(), left: Some(0.0), at: 7 }, "a used-up one before a nearer one");
        assert_eq!(l(json!([lim(WS, 5.0, "warn", 9.0)])), Verdict { stop: false, reason: "none".into(), left: None, at: 7 }, "“warn” stops nothing");
        assert_eq!(l(json!([lim(OTHER, 1.0, "stop", 9.0)])).stop, false, "another workspace's limit");
        assert_eq!(l(json!([lim(WS, 5.0, "stop", 1.25), lim("total", 20.0, "stop", 18.0)])), Verdict { stop: false, reason: "total".into(), left: Some(2.0), at: 7 }, "the nearest to its stop");
        assert_eq!(l(json!([lim(WS, 5.0, "stop", 1.25), lim(WS, 0.0, "stop", 0.0)])), Verdict { stop: false, reason: "workspace".into(), left: Some(3.75), at: 7 }, "a limit of nothing is off");
        assert_eq!(verdict_of(&json!({ "error": "x" }), WS, 7, None), None);
        // the margin of the lift: the stop kept stands while its limit has less than `LIFT_SHARE` of its day free
        let kept = Verdict { stop: true, reason: "workspace".into(), left: Some(0.0), at: 1 };
        let w = |list: Value| verdict_of(&list, WS, 7, Some(&kept)).unwrap();
        assert_eq!(w(json!([lim(WS, 5.0, "stop", 4.85)])), Verdict { stop: true, reason: "workspace".into(), left: Some(0.15), at: 7 }, "3 % free: it stands");
        assert_eq!(w(json!([lim(WS, 5.0, "stop", 4.4)])), Verdict { stop: false, reason: "workspace".into(), left: Some(0.6), at: 7 }, "12 % free: lifted");
        assert!(!w(json!([lim(WS, 10.0, "stop", 4.85)])).stop && !w(json!([lim(WS, 5.0, "warn", 4.85)])).stop && !w(json!([])).stop, "raised, made “warn”, removed: lifted at once");
        assert!(!w(json!([lim("total", 20.0, "stop", 19.5)])).stop, "another limit with little room holds nothing");
        assert!(!verdict_of(&json!([lim(WS, 5.0, "stop", 4.85)]), WS, 7, None).unwrap().stop, "no stop kept: as the core blocks");
        let (stop, none) = (|at: i64| Verdict { stop: true, reason: "workspace".into(), left: Some(0.0), at }, |at: i64| Verdict { stop: false, reason: "workspace".into(), left: Some(1.0), at });
        assert!(!changed(None, &none(1)) && changed(None, &stop(1)));
        assert!(!changed(Some(&stop(1)), &stop(1 + REFRESH_MS - 1)) && changed(Some(&stop(1)), &stop(1 + REFRESH_MS)));
        assert!(changed(Some(&stop(1)), &none(2)) && changed(Some(&none(1)), &stop(2)));
        assert!(changed(Some(&stop(1)), &Verdict { reason: "total".into(), ..stop(2) }), "a stop by another limit now");
        assert!(!changed(Some(&none(1)), &Verdict { reason: "total".into(), left: Some(0.5), ..none(1 + 10 * REFRESH_MS) }), "what is left changes nothing");
    }

    /// A verdict that changes is written into the settings of every bot of its workspace — and of no other —, under the bot's
    /// lock, with the rest of the record; one that does not change writes nothing; a core that does not answer changes nothing;
    /// lifted — written again; a stop that stands — written again with its moment fresh after `REFRESH_MS`. The first look after
    /// the service's start writes every file of the running workspaces once: what they carry is not known.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_verdict_that_changes_is_written_into_every_bots_settings() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        // the first look: no limit — nothing kept, and every file written once, with no verdict in it; the next writes nothing
        assert!(look_at(&app, &running(), t).await.is_empty());
        assert_eq!((core.writes().len(), of(&app, WS)), (3, None));
        assert!(core.settings(PILOT).unwrap().get("host_limit").is_none());
        let n = core.writes().len();
        assert!(look_at(&app, &running(), t + 1).await.is_empty());
        assert_eq!(core.writes().len(), n);
        // the workspace's "stop" used up: both bots of it written, the other workspace's not
        core.limits(Some(stop_of(WS, 5.2)));
        assert_eq!(look_at(&app, &running(), t + 1).await, [WS]);
        // (the file: the stop, the limit it is about and when — nothing of what is left; the kept verdict is whole)
        let want = json!({ "stop": true, "reason": "workspace", "at": t + 1 });
        assert_eq!((core.settings(PILOT).unwrap()["host_limit"].clone(), core.settings(OWL).unwrap()["host_limit"].clone(), core.settings(HAWK).unwrap().get("host_limit").cloned()), (want.clone(), want.clone(), None));
        assert_eq!(core.writes().len(), n + 2);
        assert_eq!(core.settings(PILOT).unwrap()["name"].as_str(), Some("Pilot"), "the whole file, as an edit writes it");
        let kept = json!({ "stop": true, "reason": "workspace", "left": 0.0, "at": t + 1 });
        assert_eq!(of(&app, WS), Some(kept.clone()));
        // the same stop, a look later: nothing written
        let n = core.writes().len();
        assert!(look_at(&app, &running(), t + 30_000).await.is_empty());
        assert_eq!(core.writes().len(), n);
        // the core does not answer: nothing changes
        core.limits(None);
        assert!(look_at(&app, &running(), t + 60_000).await.is_empty());
        assert_eq!((core.writes().len(), of(&app, WS)), (n, Some(kept.clone())));
        // an edit of the bot meanwhile writes the verdict with the rest
        let edited = bots::update(State(app.clone()), Path(PILOT.to_string()), Json(json!({ "role": "reviewer" }))).await.unwrap();
        assert_eq!(edited.0.role, "reviewer");
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"], want);
        // the stop stands: written again with a fresh moment, `REFRESH_MS` on
        core.limits(Some(stop_of(WS, 5.2)));
        assert_eq!(look_at(&app, &running(), t + 1 + REFRESH_MS).await, [WS]);
        assert_eq!(core.settings(OWL).unwrap()["host_limit"]["at"].as_i64(), Some(t + 1 + REFRESH_MS));
        // lifted: written again, `stop: false`, what is left
        core.limits(Some(stop_of(WS, 1.0)));
        assert_eq!(look_at(&app, &running(), t + 2 * REFRESH_MS).await, [WS]);
        let lifted = json!({ "stop": false, "reason": "workspace", "at": t + 2 * REFRESH_MS });
        assert_eq!((core.settings(PILOT).unwrap()["host_limit"].clone(), core.settings(OWL).unwrap()["host_limit"].clone()), (lifted.clone(), lifted));
        assert_eq!(of(&app, WS).unwrap()["left"].as_f64(), Some(4.0));
        // "warn" used up: no stop — nothing written (it was none before)
        let n = core.writes().len();
        core.limits(Some(json!([{ "scope": WS, "per_day": 1.0, "action": "warn", "spent": 3.0, "blocked": false }])));
        assert!(look_at(&app, &running(), t + 3 * REFRESH_MS).await.is_empty());
        assert_eq!(core.writes().len(), n);
        // the total "stop": every workspace with bots
        core.limits(Some(json!([{ "scope": "total", "per_day": 20.0, "action": "stop", "spent": 20.0, "blocked": true }])));
        assert_eq!(look_at(&app, &running(), t + 4 * REFRESH_MS).await, [WS, OTHER]);
        assert_eq!((core.settings(HAWK).unwrap()["host_limit"]["reason"].as_str(), of(&app, OTHER).unwrap()["reason"].as_str()), (Some("platform"), Some("total")), "the platform's, in the file");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace: its bots' files are not written — the verdict is kept, and the files that do not carry it are written
    /// once it runs (nothing is marked behind its record for it). The hub's subscription to its adapter takes the verdict first —
    /// one that changed while it was stopped is written before the adapter hears the settings are fresh. A write that does not go
    /// is written by the next look. An adapter of before (no `bot_host_limit`) gets the field all the same: it reads past it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_workspace_gets_the_verdict_once_it_runs() {
        let (app, core, dir) = rig().await;
        let t = chrono::Utc::now().timestamp_millis();
        let marked = |id: &str| bots::settings_behind(&app, &bots::one(&app, id).unwrap());
        let behind_of = |id: &str| behind(&app, &bots::one(&app, id).unwrap());
        core.stopped.store(true, Ordering::Relaxed);
        core.limits(Some(stop_of(WS, 6.0)));
        assert_eq!(look_at(&app, &running(), t).await, [WS]);
        assert!(core.writes().is_empty(), "a stopped workspace is not written");
        assert!(behind_of(PILOT) && behind_of(OWL) && !marked(PILOT) && !marked(OWL), "behind the verdict, not behind their records");
        // it runs: the next look writes the files, with the verdict
        core.stopped.store(false, Ordering::Relaxed);
        assert!(look_at(&app, &running(), t + 30_000).await.is_empty());
        assert_eq!(core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        assert!(!behind_of(PILOT) && !behind_of(OWL));
        // stopped again; the limit lets go meanwhile — nobody looks at a stopped workspace; it runs, and the subscription takes
        // the verdict before the word "fresh"
        core.stopped.store(true, Ordering::Relaxed);
        core.limits(Some(stop_of(WS, 0.5)));
        core.stopped.store(false, Ordering::Relaxed);
        let n = core.calls.lock().unwrap().len();
        assert!(bots::on_subscribed(&app, WS).await);
        let calls: Vec<String> = core.calls.lock().unwrap()[n..].to_vec();
        let wrote = calls.iter().position(|c| c == &format!("PUT fs {WS} {}", file(PILOT))).unwrap();
        let fresh = calls.iter().position(|c| c == &format!("POST {WS} bots/fresh")).unwrap();
        assert!(calls[0] == "GET budgets" && wrote < fresh, "the verdict, then the word: {calls:?}");
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"], json!({ "stop": false, "reason": "workspace", "at": of(&app, WS).unwrap()["at"] }));
        // a write that does not go: not marked behind its record — the next look writes it
        core.broken.store(true, Ordering::Relaxed);
        core.limits(Some(stop_of(WS, 9.0)));
        assert_eq!(look_at(&app, &[WS.to_string()], t + 60_000).await, [WS]);
        assert!(behind_of(PILOT) && !marked(PILOT));
        // … nor does the adapter hear the settings are fresh while a file does not carry the verdict
        let n = core.calls.lock().unwrap().len();
        assert!(!bots::on_subscribed(&app, WS).await, "no word “fresh” while a file is behind the verdict");
        assert!(!core.calls.lock().unwrap()[n..].iter().any(|c| c.ends_with("bots/fresh")));
        core.broken.store(false, Ordering::Relaxed);
        assert!(look_at(&app, &[WS.to_string()], t + 90_000).await.is_empty());
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        // an adapter of before: the field goes into its files all the same (it reads past it), and no word "fresh"
        *core.health.lock().unwrap() = json!({ "version": "0.1.0", "bot_items": 3, "bot_pause": 1 });
        core.limits(Some(stop_of(WS, 1.0)));
        assert!(!bots::on_subscribed(&app, WS).await);
        assert_eq!(core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool(), Some(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The verdict of a stopped workspace is fresh in the records of its bots: the base look asks the core once for all — the running
    /// workspaces and the stopped ones with bots —; the stopped one's verdict is seen for the app (`for_app`), its files are not
    /// written and nothing is kept for them; the apps hear of a stop put or lifted there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_verdict_of_a_stopped_workspace_is_fresh_for_the_app() {
        let (app, core, dir) = rig().await;
        let t = chrono::Utc::now().timestamp_millis();
        let mut rx = app.hub.frames();
        let bots_frames = |rx: &mut tokio::sync::broadcast::Receiver<Value>| { let mut n = 0; while let Ok(f) = rx.try_recv() { if f["kind"] == "bots" { n += 1; } } n };
        // OTHER runs, WS is stopped: one request for both
        core.limits(Some(stop_of(WS, 6.0)));
        assert!(look_all(&app, &[OTHER.to_string()], &[WS.to_string()], t).await.is_empty());
        assert_eq!(core.calls.lock().unwrap().iter().filter(|c| *c == "GET budgets").count(), 1);
        assert_eq!((for_app(&app, WS).unwrap()["stop"].as_bool(), for_app(&app, WS).unwrap()["at"].as_i64(), of(&app, WS)), (Some(true), Some(t), None), "seen for the app, nothing kept");
        assert!(!core.writes().iter().any(|w| w.contains(&format!("PUT fs {WS} "))), "its files are not written");
        assert_eq!(bots_frames(&mut rx), 1, "the apps hear of it");
        // the next look: the same stop — fresh, nothing said; lifted — said
        assert!(look_all(&app, &[OTHER.to_string()], &[WS.to_string()], t + 30_000).await.is_empty());
        assert_eq!((for_app(&app, WS).unwrap()["at"].as_i64(), bots_frames(&mut rx)), (Some(t + 30_000), 0));
        core.limits(Some(stop_of(WS, 0.1)));
        look_all(&app, &[OTHER.to_string()], &[WS.to_string()], t + 60_000).await;
        assert_eq!((for_app(&app, WS).unwrap()["stop"].as_bool(), bots_frames(&mut rx)), (Some(false), 1));
        // the base look: the stopped workspaces with bots are asked of too
        core.stopped.store(true, Ordering::Relaxed);
        core.limits(Some(stop_of(WS, 7.0)));
        on_running(&app, &[OTHER.to_string()]);
        for _ in 0..200 { if for_app(&app, WS).is_some_and(|v| v["stop"] == true) { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        assert_eq!(for_app(&app, WS).unwrap()["stop"].as_bool(), Some(true));
        assert_eq!(of(&app, WS), None, "still nothing kept for its files");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The workspace learns of the spending only that its own limit or the platform's holds it: the file carries `{stop, reason,
    /// at}` — `platform` for the total of all the workspaces, nothing of what is left —, and the whole verdict is the owner's app's,
    /// in the records of the bots (`GET /bots`: `host_limit` with what is left as of the core's latest answer). A workspace no
    /// verdict is known of: none in its records.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_file_names_the_limit_and_the_app_has_the_whole_verdict() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        let records = || async { bots::list(State(app.clone())).await.unwrap().0["bots"].as_array().unwrap().iter().map(|b| (b["id"].as_str().unwrap().to_string(), b.get("host_limit").cloned())).collect::<HashMap<String, Option<Value>>>() };
        assert!(records().await.values().all(|h| h.is_none()), "nothing known yet");
        core.limits(Some(json!([{ "scope": "total", "per_day": 20.0, "action": "stop", "spent": 20.5, "blocked": true }, { "scope": WS, "per_day": 5.0, "action": "stop", "spent": 1.0, "blocked": false }])));
        assert_eq!(look_at(&app, &[WS.to_string()], t).await, [WS]);
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"], json!({ "stop": true, "reason": "platform", "at": t }));
        let r = records().await;
        assert_eq!((r[PILOT].clone(), r[OWL].clone(), r[HAWK].clone()), (Some(json!({ "stop": true, "reason": "total", "left": 0.0, "at": t })), Some(json!({ "stop": true, "reason": "total", "left": 0.0, "at": t })), None));
        // the latest answer of the core for the app, whatever the files carry: the platform's lets go, the workspace's own is nearest
        core.limits(Some(json!([{ "scope": WS, "per_day": 5.0, "action": "stop", "spent": 1.5, "blocked": false }])));
        assert_eq!(look_at(&app, &[WS.to_string()], t + 30_000).await, [WS]);
        assert_eq!(records().await[PILOT], Some(json!({ "stop": false, "reason": "workspace", "left": 3.5, "at": t + 30_000 })));
        core.limits(Some(json!([{ "scope": WS, "per_day": 5.0, "action": "stop", "spent": 2.0, "blocked": false }])));
        assert!(look_at(&app, &[WS.to_string()], t + 60_000).await.is_empty(), "no change of the verdict");
        assert_eq!(records().await[PILOT], Some(json!({ "stop": false, "reason": "workspace", "left": 3.0, "at": t + 60_000 })));
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"], json!({ "stop": false, "reason": "workspace", "at": t + 30_000 }), "the file carries no more of it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stop that stands by another limit now — the owner raised the workspace's own, and the platform's holds — is a change:
    /// the files say which; the same stop by the same limit writes nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_by_another_limit_is_written_again() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        core.limits(Some(json!([{ "scope": WS, "per_day": 5.0, "action": "stop", "spent": 5.5, "blocked": true }, { "scope": "total", "per_day": 20.0, "action": "stop", "spent": 20.5, "blocked": true }])));
        assert_eq!(look_at(&app, &[WS.to_string()], t).await, [WS]);
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["reason"].as_str(), Some("workspace"), "its own first");
        let n = core.writes().len();
        core.limits(Some(json!([{ "scope": WS, "per_day": 50.0, "action": "stop", "spent": 5.5, "blocked": false }, { "scope": "total", "per_day": 20.0, "action": "stop", "spent": 20.5, "blocked": true }])));
        assert_eq!(look_at(&app, &[WS.to_string()], t + 30_000).await, [WS]);
        assert_eq!((core.writes().len(), core.settings(OWL).unwrap()["host_limit"].clone()), (n + 2, json!({ "stop": true, "reason": "platform", "at": t + 30_000 })));
        assert!(look_at(&app, &[WS.to_string()], t + 60_000).await.is_empty());
        assert_eq!(core.writes().len(), n + 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stop lets go with a margin: the day slides and the core takes the owner's word again (`blocked` gone) with 3 % of the limit
    /// free — the bot's own moves still wait, nothing is written; with 12 % free the stop is lifted. Put again, and the limit raised
    /// so that its share is free: lifted at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_lets_go_with_a_margin() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        let lim = |spent: f64, per_day: f64| Some(json!([{ "scope": WS, "per_day": per_day, "action": "stop", "spent": spent, "blocked": spent >= per_day }]));
        core.limits(lim(5.2, 5.0));
        assert_eq!(look_at(&app, &[WS.to_string()], t).await, [WS]);
        let n = core.writes().len();
        core.limits(lim(4.85, 5.0));
        assert!(look_at(&app, &[WS.to_string()], t + 30_000).await.is_empty(), "3 % free: the stop stands");
        assert_eq!((core.writes().len(), core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool()), (n, Some(true)));
        core.limits(lim(4.4, 5.0));
        assert_eq!(look_at(&app, &[WS.to_string()], t + 60_000).await, [WS], "12 % free: lifted");
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), Some(false));
        core.limits(lim(5.0, 5.0));
        assert_eq!(look_at(&app, &[WS.to_string()], t + 90_000).await, [WS]);
        core.limits(lim(5.0, 10.0));
        assert_eq!(look_at(&app, &[WS.to_string()], t + 120_000).await, [WS], "raised: lifted at once");
        assert_eq!(core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool(), Some(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The subscription of a workspace waits for no other workspace's writes: the base look writes a stop into another workspace
    /// whose adapter does not answer — its write hangs —, and a workspace that has just started takes its verdict, writes its own
    /// files and says the settings are fresh meanwhile.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_subscription_waits_for_no_other_workspaces_writes() {
        let (app, core, dir) = rig().await;
        core.hung.lock().unwrap().insert(OTHER.to_string());
        core.limits(Some(json!([{ "scope": "total", "per_day": 20.0, "action": "stop", "spent": 20.5, "blocked": true }])));
        let base = { let app = app.clone(); tokio::spawn(async move { look_at(&app, &[OTHER.to_string()], chrono::Utc::now().timestamp_millis()).await }) };
        let hangs = || core.calls.lock().unwrap().iter().any(|c| c == &format!("PUT fs {OTHER} (hangs)"));
        for _ in 0..400 { if hangs() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        assert!(hangs(), "the base look is at its write in the other workspace");
        let subscribed = tokio::time::timeout(std::time::Duration::from_secs(5), bots::on_subscribed(&app, WS)).await.expect("the subscription does not wait for the other workspace's writes");
        assert!(subscribed, "the adapter hears the settings are fresh");
        assert_eq!((core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool()), (Some(true), Some(true)));
        base.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A verdict's write of a file behind its record — the bot edited while its workspace was stopped — is that record's write too:
    /// the mark goes and the chat hears what changed, as at the look at the stale files (the write of a verdict is no empty change
    /// of the list of the bots, and loses nothing of what an ordinary write does).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_verdicts_write_of_a_file_behind_its_record_tells_the_chat() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        let chat = "c0000000-0000-4000-8000-0000000000c1";
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["chat_session"] = json!(chat);
        app.store.put_kv("bots", &all).unwrap();
        // the record the workspace had: another model
        let mut was = all[0].clone();
        was["model"] = json!("claude-opus-4-1");
        app.store.put_kv("bots_stale", &json!([{ "id": PILOT, "was": was }])).unwrap();
        assert!(bots::settings_behind(&app, &bots::one(&app, PILOT).unwrap()));
        core.limits(Some(stop_of(WS, 5.2)));
        assert_eq!(look_at(&app, &[WS.to_string()], t).await, [WS]);
        assert!(!bots::settings_behind(&app, &bots::one(&app, PILOT).unwrap()), "the mark goes");
        assert!(core.calls.lock().unwrap().contains(&format!("POST {WS} sessions/{chat}/model")), "the chat hears of its model: {:?}", core.calls.lock().unwrap());
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A verdict kept and not written — a look cut between the two (a restart of the service, a store that refused): the next
    /// look writes it, though the verdict has not changed — what each file carries is known —; and nothing more after that.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_verdict_kept_and_not_written_is_written_by_the_next_look() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        assert!(look_at(&app, &running(), t).await.is_empty());
        let n = core.writes().len();
        core.limits(Some(stop_of(WS, 5.2)));
        keep(&app, WS, &verdict_of(&stop_of(WS, 5.2), WS, t + 30_000, None).unwrap()).unwrap();
        assert!(look_at(&app, &running(), t + 60_000).await.is_empty(), "the same stop: no change of the verdict");
        assert_eq!(core.writes()[n..], [format!("PUT fs {WS} {}", file(PILOT)), format!("PUT fs {WS} {}", file(OWL))], "both files of the workspace, and no other");
        assert_eq!((core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool()), (Some(true), Some(true)));
        let n = core.writes().len();
        for i in 3..=5 { assert!(look_at(&app, &running(), t + i * 30_000).await.is_empty()); }
        assert_eq!(core.writes().len(), n, "nothing more");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// … and the lift the same way (S1b): kept and not written, the files still say the stop — the next look writes the lift.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lift_kept_and_not_written_is_written_by_the_next_look() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        core.limits(Some(stop_of(WS, 5.2)));
        assert_eq!(look_at(&app, &running(), t).await, [WS]);
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        core.limits(Some(stop_of(WS, 1.0)));
        keep(&app, WS, &verdict_of(&stop_of(WS, 1.0), WS, t + 60_000, None).unwrap()).unwrap();
        assert!(look_at(&app, &running(), t + 90_000).await.is_empty(), "the same lift: no change of the verdict");
        assert_eq!((core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool()), (Some(false), Some(false)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// After a start of the service what the files carry is not known: the first look writes every file of the running workspaces
    /// once — a file a service of before wrote without the field gets the stop again; one with a stop of before gets the lift the
    /// service kept (the executor's "Noticed" 1).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn after_a_start_of_the_service_every_file_gets_the_verdict_once() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        core.limits(Some(stop_of(WS, 5.2)));
        assert_eq!(look_at(&app, &running(), t).await, [WS]);
        // a service of before wrote Owl's file without the field; then this one starts again
        let mut f = core.settings(OWL).unwrap();
        f.as_object_mut().unwrap().remove("host_limit");
        core.files.lock().unwrap().insert(file(OWL), f.to_string());
        forget(&app);
        let n = core.writes().len();
        assert!(look_at(&app, &running(), t + 30_000).await.is_empty());
        assert_eq!(core.writes().len(), n + 3, "every file of the running workspaces, once");
        assert_eq!(core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        let n = core.writes().len();
        assert!(look_at(&app, &running(), t + 60_000).await.is_empty());
        assert_eq!(core.writes().len(), n);
        // the other way: the lift kept, the files with the stop of before — the service starts again
        core.limits(Some(stop_of(WS, 1.0)));
        keep(&app, WS, &verdict_of(&stop_of(WS, 1.0), WS, t + 90_000, None).unwrap()).unwrap();
        forget(&app);
        assert!(look_at(&app, &running(), t + 120_000).await.is_empty());
        assert_eq!((core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool()), (Some(false), Some(false)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A verdict that cannot be kept (the store refuses) is not written into the files either: the next look keeps it and writes
    /// it (the executor's word, without a test).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_verdict_not_kept_is_not_written() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        assert!(look_at(&app, &running(), t).await.is_empty());
        let n = core.writes().len();
        core.limits(Some(stop_of(WS, 5.2)));
        app.store.read_only(true);
        assert!(look_at(&app, &running(), t + 30_000).await.is_empty());
        assert_eq!((core.writes().len(), of(&app, WS)), (n, None));
        assert!(core.settings(PILOT).unwrap().get("host_limit").is_none());
        app.store.read_only(false);
        assert_eq!(look_at(&app, &running(), t + 60_000).await, [WS]);
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One file that does not write: the next look writes it, and no other; it is not marked behind its record.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_not_written_is_written_by_the_next_look_and_no_other() {
        let (app, core, dir) = rig().await;
        let t = 1_797_000_000_000i64;
        assert!(look_at(&app, &running(), t).await.is_empty());
        core.refused.lock().unwrap().insert(file(PILOT));
        core.limits(Some(stop_of(WS, 5.2)));
        assert_eq!(look_at(&app, &running(), t + 30_000).await, [WS]);
        assert_eq!((core.settings(PILOT).unwrap().get("host_limit").cloned(), core.settings(OWL).unwrap()["host_limit"]["stop"].as_bool()), (None, Some(true)));
        assert!(!bots::settings_behind(&app, &bots::one(&app, PILOT).unwrap()), "not marked behind its record");
        core.refused.lock().unwrap().clear();
        let n = core.writes().len();
        assert!(look_at(&app, &running(), t + 60_000).await.is_empty());
        assert_eq!(core.writes()[n..], [format!("PUT fs {WS} {}", file(PILOT))]);
        assert_eq!(core.settings(PILOT).unwrap()["host_limit"]["stop"].as_bool(), Some(true));
        let _ = std::fs::remove_dir_all(dir);
    }
}
