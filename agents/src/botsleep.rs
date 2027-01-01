//! When a bot sleeps: the service decides — it knows the owner's time zone and which workspaces run —, agentd does it
//! (`POST /v1/bots/{id}/sleep`, through the core). Three ways in:
//! - the night: once a day per bot, after `sleep_hour` of the owner's day;
//! - a pause: the bot's chat at rest, the memory filled to `sleep_idle_pct`, lines waiting in the diary — at most once in
//!   six hours;
//! - the owner's "Sort out now" (`POST /agents/api/bots/{id}/sleep`).
//!
//! Only in a workspace that runs (a stopped one is never started for it), not while the bot's chat works, not with the
//! day budget used up or a result waiting for the owner — agentd's status says which. With `notify_channel` the result's
//! line goes to the notification channels bound to the bot's chat, if any.
use crate::bots::{self, Bot};
use crate::App;
use chrono::{DateTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const KEY: &str = "bots_sleep";
const EVERY: Duration = Duration::from_secs(300);
/// Bots asked at once, and how long one may take (agentd's own call takes up to 330 s): one slow workspace holds up
/// nobody else's night.
pub const PARALLEL: usize = 3;
pub const CALL_LIMIT: Duration = Duration::from_secs(360);
/// A sleep in a pause comes at most this often.
pub const IDLE_GAP_SECS: i64 = 6 * 3600;

/// What the service remembers of a bot's sleeps: the owner's day of the last night's sleep, the last one in a pause.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen { #[serde(default)] pub night: String, #[serde(default)] pub idle_at: i64 }

fn seen_all(app: &App) -> HashMap<String, Seen> { app.store.kv_or_default(KEY) }
fn seen_of(app: &App, id: &str) -> Seen { seen_all(app).remove(id).unwrap_or_default() }
static SEEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn seen_put(app: &App, id: &str, s: Seen) {
    let _one = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = seen_all(app);
    all.insert(id.to_string(), s);
    if let Ok(v) = serde_json::to_value(&all) { if let Err(e) = app.store.put_kv(KEY, &v) { tracing::warn!("the bots' sleep: the mark was not saved: {e:#}"); } }
}

/// The owner's day and hour at `now`.
fn owner_day(tz: Option<chrono_tz::Tz>, now: DateTime<Utc>) -> (String, u32) { let w = crate::routines::wall(tz, now); (w.date().format("%Y-%m-%d").to_string(), w.hour()) }

/// Whether a bot's sleep is due now, and why: `night` | `idle`. `status` is agentd's (`GET /v1/bots/{id}/sleep`). A bot on the
/// owner's pause (botpause.rs) does not sleep by the schedule — a call of the model at the bot's expense, a change of its
/// memory with `sleep_apply: "auto"`: the owner's "Sort out now" (`sleep_now`) is its own word, and goes.
pub fn due(b: &Bot, status: &Value, seen: &Seen, tz: Option<chrono_tz::Tz>, now: DateTime<Utc>) -> Option<&'static str> {
    let m = &b.memory;
    if !m.sleep || !m.diary || b.paused { return None }
    let flag = |k: &str| status.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    if flag("chat_busy") || !status.get("budget_left").and_then(|v| v.as_bool()).unwrap_or(true) || flag("pending") { return None }
    match m.sleep_when.as_str() {
        "idle" => {
            let fill = status.get("fill_pct").and_then(|v| v.as_u64()).unwrap_or(0);
            let waiting = status.get("lines_waiting").and_then(|v| v.as_u64()).unwrap_or(0);
            (fill >= m.sleep_idle_pct as u64 && waiting > 0 && now.timestamp() - seen.idle_at >= IDLE_GAP_SECS).then_some("idle")
        }
        _ => { let (day, hour) = owner_day(tz, now); (hour >= m.sleep_hour && seen.night != day).then_some("night") }
    }
}

/// When the next night's sleep comes (unix ms, as every time of the answers): today after `sleep_hour` if it has not slept today, otherwise
/// tomorrow; None — not a night sleeper, or the sleep is off.
pub fn next_at(b: &Bot, seen: &Seen, tz: Option<chrono_tz::Tz>, now: DateTime<Utc>) -> Option<i64> {
    let m = &b.memory;
    if !m.sleep || !m.diary || m.sleep_when != "night" { return None }
    let wall = crate::routines::wall(tz, now);
    let today = wall.date();
    let day = if seen.night == today.format("%Y-%m-%d").to_string() { today.succ_opt()? } else { today };
    let at = day.and_hms_opt(m.sleep_hour, 0, 0)?;
    let utc = match tz { Some(z) => z.from_local_datetime(&at).earliest()?.with_timezone(&Utc), None => chrono::Local.from_local_datetime(&at).earliest()?.with_timezone(&Utc) };
    Some(utc.timestamp_millis().max(now.timestamp_millis()))
}

/// One look at every bot: the sleeps that are due, started — a few bots at a time, each within its own time. What was
/// started and how it went, for the log and the tests.
pub async fn tick(app: &App, now: DateTime<Utc>) -> Vec<Value> { tick_with(app, now, CALL_LIMIT).await }

pub async fn tick_with(app: &App, now: DateTime<Utc>, limit: Duration) -> Vec<Value> {
    let tz = crate::routines::owner_tz(app);
    let gate = Arc::new(tokio::sync::Semaphore::new(PARALLEL));
    let looks = bots::all(app).into_iter().filter(|b| b.memory.sleep && b.memory.diary).map(|b| {
        let gate = gate.clone();
        async move {
            let _turn = gate.acquire().await.ok()?;
            match tokio::time::timeout(limit, one(app, &b, tz, now)).await {
                Ok(v) => v,
                Err(_) => { tracing::warn!("bot “{}” ({}): the sleep did not fit into {} s", b.name, b.id, limit.as_secs()); Some(json!({ "bot": b.id, "timeout": true })) }
            }
        }
    });
    futures_util::future::join_all(looks).await.into_iter().flatten().collect()
}

/// One bot: whether its sleep is due, and if so, the sleep.
async fn one(app: &App, b: &Bot, tz: Option<chrono_tz::Tz>, now: DateTime<Utc>) -> Option<Value> {
    // a workspace that does not run is never started for a sleep
    if !bots::runs(app, &b.workspace).await { return None }
    let status = bots::agentd_call(app, b, reqwest::Method::GET, "sleep", None).await.ok()?;
    let seen = seen_of(app, &b.id);
    let why = due(b, &status, &seen, tz, now)?;
    match bots::agentd_call(app, b, reqwest::Method::POST, "sleep", Some(&json!({ "reason": why }))).await {
        Ok(r) => {
            let mut s = seen_of(app, &b.id);
            if why == "night" { s.night = owner_day(tz, now).0; } else { s.idle_at = now.timestamp(); }
            seen_put(app, &b.id, s);
            let sent = notify(app, b, &r).await;
            tracing::info!("bot “{}” ({}): sleep ({why}) — {}", b.name, b.id, r.get("result").and_then(|x| x.as_str()).unwrap_or("?"));
            Some(json!({ "bot": b.id, "why": why, "result": r.get("result"), "channels": sent }))
        }
        // refused (the chat started working, the budget ran out meanwhile): the next look tries again
        Err(crate::ApiError(code, e)) => { tracing::info!("bot “{}” ({}): sleep ({why}) put off: {code} {e}", b.name, b.id); Some(json!({ "bot": b.id, "why": why, "refused": e.now() })) }
    }
}

/// The result's line to the channels bound to the bot's chat, when the bot says so: how many it went to.
async fn notify(app: &App, b: &Bot, r: &Value) -> usize {
    let (Some(line), Some(chat)) = (r.get("line").and_then(|l| l.as_str()), b.chat_session.as_deref()) else { return 0 };
    if !b.memory.notify_channel { return 0 }
    crate::channels::bot_event(app, &b.workspace, chat, &b.name, line).await
}

/// `POST /agents/api/bots/{id}/sleep`: "Sort out now" — whatever the schedule says; the answer is agentd's result.
pub async fn sleep_now(axum::extract::State(app): axum::extract::State<Arc<App>>, axum::extract::Path(id): axum::extract::Path<String>) -> Result<axum::Json<Value>, crate::ApiError> {
    let b = bots::one(&app, &id)?;
    let r = bots::agentd_call(&app, &b, reqwest::Method::POST, "sleep", Some(&json!({ "reason": "owner" }))).await?;
    notify(&app, &b, &r).await;
    Ok(axum::Json(r))
}

/// `POST /agents/api/bots/{id}/sleep/{accept|reject}`: the owner's decision on a result that waits.
pub async fn sleep_decide(axum::extract::State(app): axum::extract::State<Arc<App>>, axum::extract::Path((id, action)): axum::extract::Path<(String, String)>) -> Result<axum::Json<Value>, crate::ApiError> {
    if !matches!(action.as_str(), "accept" | "reject") { return Err(crate::ApiError(axum::http::StatusCode::NOT_FOUND, said!("the action must be accept or reject").into())) }
    let b = bots::one(&app, &id)?;
    Ok(axum::Json(bots::agentd_call(&app, &b, reqwest::Method::POST, &format!("sleep/{action}"), None).await?))
}

/// `next_at` of a bot's context, the service's to fill.
pub fn fill_next_at(app: &App, b: &Bot, ctx: &mut Value, now: DateTime<Utc>) {
    if let Some(s) = ctx.get_mut("sleep").filter(|s| s.is_object()) { s["next_at"] = json!(next_at(b, &seen_of(app, &b.id), crate::routines::owner_tz(app), now)); }
}

pub fn start(app: Arc<App>) {
    tokio::spawn(async move {
        let mut t = tokio::time::interval(EVERY);
        // a look that took long is not made up for by a burst of looks
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // with the same look, and before it — a sleep may take minutes —, the copies of the bots' items are read again
        // (botitems.rs `look`): what a lost frame did not tell is not behind for longer than this
        loop { t.tick().await; crate::botitems::look(&app); let _ = tick(&app, Utc::now()).await; }
    });
}
