//! A conversation the bot opens: "move this to a separate chat" — the bot asks the host by a request of its outbox (botrequests.rs, kind `OPEN`), and the service
//! opens the conversation the way it opens one for the owner (bots.rs `open_locked`): under the bot's lock, on the bot's engine, model and sign-in, with an entry
//! in its record and its settings file.
//!
//! **What the bot names** (agentd's tool `open_conversation`): a title (one line within `THREAD_TITLE_MAX`; none — "<the bot's name> · N", as the owner's), a note
//! — what to do in the new conversation (needed, within `NOTE_MAX`, the texts' way) — and an item that is to move into it (a number; the adapter moves it, agentd
//! botrequests.rs). The engine, the model, the sign-in, the working directory and the owner are not the bot's to name. Every byte of it is the workspace's word:
//! cleaned here, the item a number, the conversation it was asked from an open one of the bot by the service's records (botrequests.rs `decide`), the new
//! conversation's id one of a plain shape (`ids::session_id`).
//!
//! **The limits** (`limits`), looked at when the request is decided and again under the bot's lock when it is done — two requests at once, and one with the owner's
//! open, do not pass them: open next to the common chat at most `THREADS_MAX` (bots.rs, the owner's too); of them opened by the bot at most `BOT_OPEN_MAX` — two
//! places stay the owner's; opens by the bot's request at most `BOT_DAY` a day of a bot and `WORKSPACE_DAY` of a workspace (the ledger's rows done: refusals are
//! not counted). Each refuses `limit` by its word. One count (`used`) decides them and shows them in the ledger of the bot, each of them (botrequests.rs
//! `limits_of`; `threads` too). The owner's switch "open chats" (bots.rs `RequestsAllowed.threads`) off — `off`. An adapter that does not know the first turn of
//! such a conversation (`bot_opened` of its health) — `adapter`, nothing opened; the core that does not make the session — `failed`.
//!
//! **Not twice.** The open is long — the core makes a session —: it goes in a task of its own (botrequests.rs `opening`), and no read
//! of the other bots' requests waits for it. A request the ledger has is never done again; a restart of the service in the middle of
//! an open finds the request decided and not done: the bot's record has a conversation of it (`request` of the entry) — its outcome
//! is `done` with that conversation (`resolve`); none — the outcome says `unsure`, and no second conversation is opened (a session the
//! core made without an entry stays an ordinary conversation of the workspace). Settings not written into the workspace: the outcome
//! and the first turn wait until they are (bots.rs `settings_behind`).
//!
//! **The first turn** is an event of the system, not the owner's word: a record of the host's inbox of its own kind (`OPENED`, botinbox.rs `first_turn`) — the
//! adapter tells the bot, in the fence of the events, that it opened this conversation itself from that one, with its note as data. Its fate is the entry's
//! (`first`, `first_why`), never "not delivered": the holds of a run of the bot's job hold it — the bot's pause, "Stop everything", its day budget, the spending
//! stop, a workspace that does not run or whose adapter is silent, the settings on their way —, and it waits and is tried again after the pause of a job's term
//! (botjobs.rs `pause`, kept as is), until `EXPIRE_MS` (the term's, as is) after the open: `expired`. The conversation is open meanwhile: the owner sees it and why
//! it is silent. The owner's message to it does not wait behind its first turn (botinbox.rs: the owner's records go past the events). The owner closes it before
//! its first turn — the record goes with no trace (`moved`: the entry is gone).
use crate::botjobs::No;
use crate::botrequests::Row;
use crate::bots::{Bot, Thread, THREADS_MAX, THREAD_TITLE_MAX};
use crate::App;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// The kind of the request (botrequests.rs `KINDS`), and of the record of the host's inbox that carries the first turn.
pub const OPEN: &str = "thread_open";
pub const OPENED: &str = "opened";
/// Of the conversations open next to the common chat (`THREADS_MAX`), the bot opened at most so many: two stay the owner's.
pub const BOT_OPEN_MAX: usize = 6;
/// The opens by the bot's request a day of a bot, of a workspace.
pub const BOT_DAY: i64 = 4;
pub const WORKSPACE_DAY: i64 = 12;
/// The note — what to do in the new conversation — at most (characters).
pub const NOTE_MAX: usize = 2000;
/// The first turn that has not gone for so long after the open is over (the term of a job's: botjobs.rs).
pub const EXPIRE_MS: i64 = crate::botjobs::EXPIRE_MS;
const DAY_MS: i64 = 86_400_000;
const SAFE_MAX: i64 = 9_007_199_254_740_991;

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// The first turns being offered now, by conversation: the tick and the end of an open do not offer one twice. The places the opens by
/// the bots' requests under way hold, by bot (`Place`). When the first turns that wait are tried again, by conversation (`hold`): kept
/// here, not in the bot's record — a try that changes nothing of the entry neither writes the record nor tells the apps; after a restart
/// the first tick tries each again.
#[derive(Default)]
pub struct Opening { offering: Mutex<HashSet<String>>, places: Mutex<std::collections::HashMap<String, usize>>, next: Mutex<std::collections::HashMap<String, i64>> }
fn key(b: &Bot, t: &Thread) -> String { format!("{}/{}", b.id, t.session) }
struct Offering<'a>(&'a App, String);
impl Drop for Offering<'_> { fn drop(&mut self) { self.0.bots.threads.offering.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1); } }

/// A place among the conversations of a bot that an open by its request holds while the core makes its session with no lock of the bot
/// held (`open`): it counts in the limits as a conversation the bot opened (`limits`; the owner's route — bots.rs `thread_open`), so
/// that two requests at once, and one with the owner's open, do not pass them; it goes however the open ends.
struct Place<'a>(&'a App, String);
impl<'a> Place<'a> {
    fn take(app: &'a App, bot: &str) -> Self { *app.bots.threads.places.lock().unwrap_or_else(|p| p.into_inner()).entry(bot.to_string()).or_default() += 1; Place(app, bot.to_string()) }
}
impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut g = self.0.bots.threads.places.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = g.get_mut(&self.1) { *n = n.saturating_sub(1); if *n == 0 { g.remove(&self.1); } }
    }
}
/// The places the opens by the requests of bot `bot` under way hold now.
pub(crate) fn places(app: &App, bot: &str) -> usize { app.bots.threads.places.lock().unwrap_or_else(|p| p.into_inner()).get(bot).copied().unwrap_or(0) }

/// The request as the ledger knows it, on the entry of the conversation it opened (`Thread::request`).
fn key_of(row: &Row) -> String { format!("{}:{}:{}", row.epoch, row.n, row.asked_at.unwrap_or(crate::botrequests::AT_NONE)) }

/// The request to open a conversation, as the host takes it (botrequests.rs `decide`, after the owner's switch): the title one line
/// within `THREAD_TITLE_MAX` (none — the name of the owner's way), the note within `NOTE_MAX` — needed —, both cleaned as the texts of
/// the items and the jobs; the item a number; over a limit — `too_long`, not cut. The limits are looked at once (`limits`), before
/// anything is done; again under the bot's lock (`open`). The data the ledger keeps.
pub(crate) fn decide(app: &App, bot: &Bot, data: &Value, now: i64) -> Result<Value, No> {
    let title = match data.get("title") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) => Some(crate::botitems::line(t, THREAD_TITLE_MAX + 1)).filter(|t| !t.is_empty()),
        Some(_) => return Err(No("invalid", None)),
    };
    let note = data.get("note").and_then(|t| t.as_str()).map(|t| crate::botitems::text(t, NOTE_MAX + 1)).filter(|t| !t.is_empty()).ok_or(No("invalid", None))?;
    if note.chars().count() > NOTE_MAX || title.as_ref().is_some_and(|t| t.chars().count() > THREAD_TITLE_MAX) { return Err(No("too_long", None)) }
    let item = match data.get("item") { None | Some(Value::Null) => None, Some(v) => Some(v.as_i64().filter(|n| (1..=SAFE_MAX).contains(n)).ok_or(No("invalid", None))?) };
    limits(app, bot, false, now)?;
    Ok(json!({ "title": title, "note": note, "item": item }))
}

/// The limits of an open by the bot's request at `now`, by its record and the ledger: open next to the common chat (`threads`), opened
/// by the bot (`bot_threads`), opens a day of the bot (`bot_day`) and of its workspace (`workspace_day`). `own` — the request's own row
/// is in the ledger and counts (under the bot's lock, `open`); else it is not yet (`decide`).
fn limits(app: &App, b: &Bot, own: bool, now: i64) -> Result<(), No> {
    let u = used(app, b, now);
    if u.threads >= THREADS_MAX { return Err(No("limit", Some("threads"))) }
    if u.bot_open >= BOT_OPEN_MAX { return Err(No("limit", Some("bot_threads"))) }
    // (a ledger that does not count is over)
    let over = |n: Option<i64>, max: i64| { let n = n.unwrap_or(i64::MAX); if own { n > max } else { n >= max } };
    if over(u.bot_day, BOT_DAY) { return Err(No("limit", Some("bot_day"))) }
    if over(u.workspace_day, WORKSPACE_DAY) { return Err(No("limit", Some("workspace_day"))) }
    Ok(())
}

/// What the limits of an open by the bot's request count at `now` (`limits`; the ledger shows the same, botrequests.rs `limits_of`): the
/// conversations open next to the common chat, and those of them the bot opened — each with the places the opens of its requests under way
/// hold (`Place`) —; the opens by the requests done within a day of the bot and of its workspace (the ledger's rows done: refusals are not
/// counted; None — the count failed).
pub(crate) struct Used { pub threads: usize, pub bot_open: usize, pub bot_day: Option<i64>, pub workspace_day: Option<i64> }
pub(crate) fn used(app: &App, b: &Bot, now: i64) -> Used {
    let held = places(app, &b.id);
    let since = now - DAY_MS;
    let count = |by: &str, key: &str| app.store.req_count(&format!("{by} = ?1 AND kind = '{OPEN}' AND state = 'done' AND decided_at > ?2"), &[&key, &since]).ok();
    Used { threads: b.threads.iter().filter(|t| t.is_opened()).count() + held, bot_open: b.threads.iter().filter(|t| t.bots()).count() + held, bot_day: count("bot", &b.id), workspace_day: count("workspace", &b.workspace) }
}

/// What came of an open the bot asked for: the host's word for its outcome (`{thread, title}`) and whether the settings that name the
/// conversation are written in the workspace — not yet: the outcome and the first turn wait for them.
pub(crate) struct Done { pub host: Value, pub written: bool }

/// The open request `row` of bot `id` asked for (botrequests.rs `opening`). Under the bot's lock: the owner's switch is on, the
/// conversation that asked is still the bot's, the limits hold with the request counted — and a place is taken (`Place`). With no lock
/// held ("Pause" and "Stop everything" of the bot do not wait for the workspace): the workspace runs and its agentd knows several
/// conversations of a bot (`bot_threads`) and the first turn of one the bot opened (`bot_opened`) — else `adapter`, nothing opened —,
/// the home is made sure of and the core makes the session (bots.rs `lay_home`, `open_session`). Under the lock again: the entry — who
/// opened it, from where, the item, the request, its first turn `pending` — and the settings (bots.rs `open_record`). The bot removed
/// meanwhile: refused `failed`, and the session stays an ordinary conversation of the workspace, as one an open cut by a restart
/// leaves; the switch turned off meanwhile: the conversation is entered, its first turn waits (`first`).
pub(crate) async fn open(app: &App, id: &str, row: &Row) -> Result<Done, No> {
    let lock = app.bots.of(id);
    let one = lock.lock().await;
    let b = crate::bots::one(app, id).map_err(|_| No("invalid", None))?;
    // (the owner's switch as it is now: turned off while the request waited for the lock — refused as when it is decided)
    if !b.requests_allowed.kind(OPEN) { return Err(No("off", None)) }
    if !crate::botinbox::names_of(&b, &row.chat) { return Err(No("invalid", None)) }
    limits(app, &b, true, now_ms())?;
    let place = Place::take(app, id);
    drop(one);
    let failed = |e: String| { tracing::info!("bot “{}” ({}): the chat of request {} was not opened — {e}", b.name, b.id, row.n); No("failed", None) };
    let health = crate::bots::reachable(app, &b.workspace).await.map_err(|crate::ApiError(_, e)| failed(e.into()))?;
    if !crate::bots::knows_threads(&health) || health.get("bot_opened").and_then(|v| v.as_u64()).unwrap_or(0) < 1 { return Err(No("adapter", None)) }
    let title = row.data.get("title").and_then(|t| t.as_str()).map(str::to_string);
    crate::bots::lay_home(app, &b, None).await.map_err(|crate::ApiError(_, e)| failed(e.into()))?;
    let new = crate::bots::open_session(app, &b, title, false).await.map_err(|crate::ApiError(_, e)| failed(e.into()))?;
    let _one = lock.lock().await;
    let b = crate::bots::one(app, id).map_err(|_| failed("the bot was deleted while the chat was being created: it stays an ordinary chat of the workspace".into()))?;
    let (from, item, request) = (row.chat.clone(), row.data.get("item").and_then(|i| i.as_i64()), key_of(row));
    let entry = move |t: Thread| Thread { by: Some("bot".into()), from: Some(from), item, request: Some(request), first: Some("pending".into()), ..t };
    let o = crate::bots::open_record(app, &b, new, entry).await.map_err(|crate::ApiError(_, e)| failed(e.into()))?;
    // (the entry is in the record: it counts there from now on)
    drop(place);
    Ok(Done { host: json!({ "thread": o.thread.session, "title": o.thread.title }), written: o.written.is_ok() })
}

/// A request to open decided and not done by this process (a restart in the middle of it; its settings not written then): the
/// conversation the bot's record has of it — the host's word, and whether its settings are written now. None — none was opened: the
/// outcome says the host is not sure, and none is opened again. The settings file is written here, before the outcome: a restart
/// between the record and the file leaves no mark that the file is behind, and the file would not name the conversation — the bot's
/// lock busy, or the file not written: not now, the next read tries again.
pub(crate) async fn resolve(app: &App, b: &Bot, row: &Row) -> Option<Done> {
    let k = key_of(row);
    let t = b.threads.iter().find(|t| t.request.as_deref() == Some(k.as_str()))?;
    Some(Done { host: json!({ "thread": t.session, "title": t.title }), written: crate::bots::write_now(app, &b.id).await })
}

/// Whether a record of the first turn of conversation `chat` of bot `bot` is on its way in the host's inbox.
fn on_its_way(app: &App, bot: &str, chat: &str) -> bool {
    app.store.inbox_count(&format!("bot = ?1 AND chat = ?2 AND kind = '{OPENED}' AND state IN ('waiting', 'delivering', 'queued')"), &[&bot, &chat]).map(|(n, _)| n > 0).unwrap_or(true)
}

/// The first turn of conversation `chat` of bot `id`, offered now (`first`) — by the bot's record as it is.
pub(crate) async fn first_of(app: &Arc<App>, id: &str, chat: &str) {
    let Ok(b) = crate::bots::one(app, id) else { return };
    let Some(t) = b.threads.iter().find(|t| t.session == chat && t.bots()).cloned() else { return };
    first(app, &b, &t, now_ms()).await;
}

/// The first turn of conversation `t` the bot `b` opened, offered at `now` when it is `pending` or `waiting`, and no record of it is on
/// its way: past its days — `expired`; the workspace not running, the settings not written yet — it waits (`hold`); else a record of
/// the host's inbox (botinbox.rs `first_turn`) — what becomes of it is the entry's (`moved`), what holds it in the host makes it wait.
async fn first(app: &Arc<App>, b: &Bot, t: &Thread, now: i64) {
    if !matches!(t.first.as_deref(), Some("pending" | "waiting")) { return }
    let k = key(b, t);
    if !app.bots.threads.offering.lock().unwrap_or_else(|p| p.into_inner()).insert(k.clone()) { return }
    let _one = Offering(app, k);
    // the entry as it is now, not as the caller read it: the tick reads the records once, and a first turn another way took meanwhile is
    // not offered again
    let Ok(fresh) = crate::bots::one(app, &b.id) else { return };
    let Some(now_t) = fresh.threads.iter().find(|x| x.session == t.session && x.bots()).cloned() else { return };
    if !matches!(now_t.first.as_deref(), Some("pending" | "waiting")) { return }
    let (b, t) = (&fresh, &now_t);
    if on_its_way(app, &b.id, &t.session) { return }
    if now - t.created_at.saturating_mul(1000) >= EXPIRE_MS { return set(app, b, t, "expired", t.first_why.as_deref().or(Some("workspace"))) }
    // the owner's switch "open chats" off holds the first turn of one open too — the bot starts nothing by itself —, as the switch of the
    // jobs holds their runs: it goes by itself once the switch is on, or expires
    if !b.requests_allowed.kind(OPEN) { return hold(app, b, t, "off", now) }
    if !app.hub.running().contains(&b.workspace) { return hold(app, b, t, "workspace", now) }
    if crate::bots::settings_behind(app, b) { return hold(app, b, t, "settings", now) }
    let Some(row) = request_of(app, b, t) else { return set(app, b, t, "failed", Some("lost")) };
    // (the outcome of the open not given yet — its settings not written, or a restart cut it —: the first turn goes after it, once a
    // file names the conversation)
    if row.acted_at.is_none() { return hold(app, b, t, "settings", now) }
    let Some(opened) = body(app, b, t, &row) else { return set(app, b, t, "failed", Some("lost")) };
    if let crate::botinbox::Launch::Not(why, _) = crate::botinbox::first_turn(app, b, &t.session, opened).await { hold(app, b, t, &why, now) }
}

/// What the adapter is told of the first turn of conversation `t` of bot `b` (agentd botinbox.rs): the conversation it was opened
/// from and its title (none — the common chat), its own title, the note, the item and the request — the note from the ledger (the
/// request is kept there longer than the first turn waits). None — the request has no note.
fn body(app: &App, b: &Bot, t: &Thread, row: &Row) -> Option<Value> {
    let note = row.data.get("note").and_then(|x| x.as_str())?.to_string();
    let from = t.from.clone().unwrap_or_default();
    Some(json!({ "from": from, "from_title": crate::botinbox::chat_title(app, b, &from), "title": t.title, "note": note, "item": t.item, "request": { "n": row.n, "epoch": row.epoch } }))
}

/// The request conversation `t` of bot `b` was opened by, as the ledger keeps it (`Thread::request`); None — the ledger has none such.
fn request_of(app: &App, b: &Bot, t: &Thread) -> Option<Row> {
    let mut k = t.request.as_deref()?.splitn(3, ':');
    let (epoch, n, at) = (k.next()?.to_string(), k.next()?.parse::<i64>().ok()?, k.next()?.parse::<i64>().ok()?);
    app.store.req_rows("bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&b.id, &epoch, &n, &at]).ok()?.into_iter().next()
}

/// The first turn of conversation `t` of bot `b` waits (`why`), tried again after the pause of a job's term (botjobs.rs `pause`) — the
/// time of it kept in memory (`Opening`); past its days — `expired`.
fn hold(app: &App, b: &Bot, t: &Thread, why: &str, now: i64) {
    let opened = t.created_at.saturating_mul(1000);
    if now - opened >= EXPIRE_MS { return set(app, b, t, "expired", Some(why)) }
    app.bots.threads.next.lock().unwrap_or_else(|p| p.into_inner()).insert(key(b, t), now + crate::botjobs::pause(opened, now));
    set(app, b, t, "waiting", Some(why));
}

/// The entry of conversation `t` of bot `b` says its first turn is `first` (`why`) — written only when the entry as it is now says
/// otherwise: a try that changes neither the state nor its word writes nothing and tells the apps nothing.
fn set(app: &App, b: &Bot, t: &Thread, first: &str, why: Option<&str>) {
    if first != "waiting" { app.bots.threads.next.lock().unwrap_or_else(|p| p.into_inner()).remove(&key(b, t)); }
    let same = |x: &Thread| x.first.as_deref() == Some(first) && x.first_why.as_deref() == why;
    if crate::bots::one(app, &b.id).is_ok_and(|now| now.threads.iter().find(|x| x.session == t.session).is_none_or(same)) { return }
    crate::bots::thread_change(app, &b.id, &t.session, |x| { x.first = Some(first.into()); x.first_why = why.map(str::to_string); });
}

/// The word the entry says of a record of the first turn that waits in the host's inbox, by why it waits there: the bot's settings on
/// their way, a new sign-in of the bot (the owner's doings), the workspace, the spending stop — the entry waits with it; anything
/// else (a try to repeat) — none: the record is on its way (`pending`).
fn waits_for(why: Option<&str>) -> Option<&'static str> {
    match why { Some("settings") => Some("settings"), Some("account") => Some("account"), Some("stopped" | "starting" | "silent") => Some("workspace"), Some("budget") => Some("spending"), _ => None }
}

/// What became of the record of a first turn (botinbox.rs `save`), at `now`: on its way — `pending`; in the queue of its conversation —
/// `queued`; its engine has it — `delivered`; closed: it may have reached the bot (`unknown`) or the owner took it out of the queue
/// (`removed`, `dismissed`) — `failed`, not again; by anything else — a hold of the adapter's (the bot's pause, "Stop everything", its
/// day budget, the spending stop, an adapter that does not know it), the tries spent, its day over — it waits (`hold`). A conversation
/// the owner closed meanwhile has no entry: nothing is said, and nothing is "not delivered".
pub(crate) fn moved(app: &App, e: &crate::botinbox::Entry, now: i64) {
    let Ok(b) = crate::bots::one(app, &e.bot) else { return };
    let Some(t) = b.threads.iter().find(|t| t.session == e.chat && t.bots()) else { return };
    if matches!(t.first.as_deref(), Some("delivered" | "expired" | "failed")) { return }
    match e.state.as_str() {
        // (a try under way: what it comes to is said when it is saved)
        "delivering" => {}
        "waiting" => match waits_for(e.why.as_deref()) { Some(w) => set(app, &b, t, "waiting", Some(w)), None => set(app, &b, t, "pending", None) },
        "queued" => set(app, &b, t, "queued", None),
        "delivered" => set(app, &b, t, "delivered", None),
        _ => match e.why.as_deref() {
            Some(w @ ("unknown" | "removed" | "dismissed")) => set(app, &b, t, "failed", Some(w)),
            w => hold(app, &b, t, w.unwrap_or("lost"), now),
        },
    }
}

/// The tick of the jobs (botjobs.rs `tick`, every 15 s) at `now`: the first turns that wait and are due (`Opening`), and those
/// `pending` with no record on their way (the service went down before it made one), are offered again (`first`); past their days —
/// `expired`.
pub async fn tick(app: &Arc<App>, now: i64) {
    let all = crate::bots::all(app);
    // (the times of the tries of entries that wait no more, or are gone, go)
    let live: HashSet<String> = all.iter().flat_map(|b| b.threads.iter().filter(|t| t.first.as_deref() == Some("waiting")).map(move |t| key(b, t))).collect();
    app.bots.threads.next.lock().unwrap_or_else(|p| p.into_inner()).retain(|k, _| live.contains(k));
    for b in all {
        for t in b.threads.iter().filter(|t| t.bots()) {
            let at = || app.bots.threads.next.lock().unwrap_or_else(|p| p.into_inner()).get(&key(&b, t)).copied();
            let due = match t.first.as_deref() { Some("waiting") => at().is_none_or(|at| at <= now), Some("pending") => !on_its_way(app, &b.id, &t.session), _ => false };
            if due { first(app, &b, t, now).await; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botrequests::AT_NONE;
    use axum::extract::{Path, Query, State};
    use axum::http::StatusCode;
    use axum::Json;
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    const WS: &str = "orbit-api";
    const PILOT: &str = "a1b2c3d4e5f6";
    const OWL: &str = "b1b2c3d4e5f6";
    const CHAT: &str = "c0000000-0000-4000-8000-a1b2c3d4e5f6";
    const OWL_CHAT: &str = "c0000000-0000-4000-8000-b1b2c3d4e5f6";
    const EPOCH: &str = "k3x9";
    const AT: i64 = 1_795_000_000_000;
    const FILES: &str = "/home/coder/.cloudos/bots";

    /// A fake core: the project and its adapter's health (`old` — an adapter that does not know the first turn of a conversation the
    /// bot opened), the files of the workspace (`settings_fail` — the settings of the bots are not written once a session was made), the
    /// sessions it makes, the read of the bots' requests (`read`) and their outcomes, the route of the inbox (`replies`, `queued` when
    /// none; `{"http": code}` — the adapter fails so). `gated` — a session is made only when `gate` lets it (`posting` — the sessions asked
    /// for): a workspace slow to make one.
    #[derive(Default)]
    struct Core { gated: AtomicBool, gate: tokio::sync::Notify, posting: AtomicUsize, held: Mutex<Option<String>>, hold: tokio::sync::Notify, silent: AtomicBool, reads: AtomicUsize, old: AtomicBool, made: AtomicUsize, created: Mutex<Vec<Value>>, files: Mutex<HashMap<String, String>>, settings_fail: AtomicBool, read: Mutex<Value>, outcomes: Mutex<Vec<(String, Value)>>, inbox: Mutex<Vec<Value>>, replies: Mutex<VecDeque<Value>> }
    impl Core {
        fn outcomes(&self) -> Vec<(String, Value)> { self.outcomes.lock().unwrap().clone() }
        fn inbox(&self) -> Vec<Value> { self.inbox.lock().unwrap().clone() }
        fn made(&self) -> usize { self.made.load(Ordering::SeqCst) }
        fn settings(&self, bot: &str) -> Value { self.files.lock().unwrap().get(&format!("{FILES}/{bot}.json")).map(|t| serde_json::from_str(t).unwrap()).unwrap_or(Value::Null) }
    }
    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        type S = State<Arc<Core>>;
        type Q = Query<HashMap<String, String>>;
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|Path(p): Path<String>| async move { Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": "running" } })) }))
            .route("/api/agents/budgets/state", axum::routing::get(|| async { Json(json!([])) }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move {
                // (`silent` — the adapter does not answer)
                if c.silent.load(Ordering::SeqCst) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) }
                (StatusCode::OK, Json(json!({ "bot_threads": true, "bot_inbox": 1, "bot_jobs": 1, "bot_pause": 2, "bot_opened": if c.old.load(Ordering::SeqCst) { 0 } else { 1 } }))) }))
            .route("/api/projects/{p}/bots/{id}/stop", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/fs/file", axum::routing::get(|State(c): S, Query(q): Q| async move { match c.files.lock().unwrap().get(&q["path"]) { Some(t) => (StatusCode::OK, t.clone()), None => (StatusCode::NOT_FOUND, String::new()) } })
                .put(|State(c): S, Query(q): Q, body: String| async move {
                    if c.settings_fail.load(Ordering::SeqCst) && q["path"].starts_with(FILES) && c.made.load(Ordering::SeqCst) > 0 { return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the workspace's disk does not answer" }))) }
                    c.files.lock().unwrap().insert(q["path"].clone(), body);
                    (StatusCode::OK, Json(json!({}))) }))
            .route("/api/projects/{p}/sessions", axum::routing::get(|State(c): S| async move { Json(json!((1..=c.made.load(Ordering::SeqCst)).map(|n| json!({ "id": format!("5e55{n:04}-0000-4000-8000-000000000000"), "status": "idle" })).collect::<Vec<_>>())) })
                .post(|State(c): S, Json(b): Json<Value>| async move {
                c.posting.fetch_add(1, Ordering::SeqCst);
                if c.gated.load(Ordering::SeqCst) { c.gate.notified().await; }
                // a session takes a moment to start: two opens at once overlap here
                tokio::time::sleep(Duration::from_millis(40)).await;
                let n = c.made.fetch_add(1, Ordering::SeqCst) + 1;
                c.created.lock().unwrap().push(b.clone());
                Json(json!({ "id": format!("5e55{n:04}-0000-4000-8000-000000000000"), "title": b["title"], "status": "starting", "alive": true, "bot": b["bot"] })) }))
            .route("/api/projects/{p}/bots/requests", axum::routing::get(|State(c): S| async move { c.reads.fetch_add(1, Ordering::SeqCst); Json(c.read.lock().unwrap().clone()) }))
            .route("/api/projects/{p}/bots/{id}/requests/{n}/outcome", axum::routing::post(|State(c): S, Path((_, id, n)): Path<(String, String, String)>, Json(b): Json<Value>| async move {
                c.outcomes.lock().unwrap().push((format!("{id}/{n}"), b.clone()));
                Json(json!({ "n": n, "epoch": b["epoch"], "state": b["state"] })) }))
            .route("/api/projects/{p}/bots/{id}/inbox", axum::routing::post(|State(c): S, Json(b): Json<Value>| async move {
                // (`held` — a delivery to this conversation answers only when `hold` lets it)
                let held = c.held.lock().unwrap().as_deref() == b["chat"].as_str();
                c.inbox.lock().unwrap().push(b);
                if held { c.hold.notified().await; }
                let r = c.replies.lock().unwrap().pop_front().unwrap_or(json!({ "state": "queued" }));
                (r["http"].as_u64().and_then(|h| StatusCode::from_u16(h as u16).ok()).unwrap_or(StatusCode::OK), Json(r)) }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([{ "id": PILOT, "workspace": WS, "name": "Pilot", "slug": "pilot", "chat_session": CHAT, "model": "claude-fable-5-2" }, { "id": OWL, "workspace": WS, "name": "Owl", "slug": "owl", "chat_session": OWL_CHAT }])).unwrap();
        running(&app, true);
        (app, core, dir)
    }
    fn running(app: &App, on: bool) { app.hub.set_projects(vec![json!({ "name": WS, "status": if on { "running" } else { "stopped" }, "hub": true, "sessions": [], "ptys": [] })]); }
    fn req(n: i64, chat: &str, data: Value) -> Value { json!({ "n": n, "epoch": EPOCH, "kind": OPEN, "chat": chat, "data": data, "at": AT }) }
    fn read_of(bot: &str, rs: Vec<Value>) -> Value { json!({ "v": 1, "at": AT, "bots": [{ "bot": bot, "requests": rs }] }) }
    fn snap(v: u64) -> String { json!({ "kind": "snapshot", "sessions": [], "ptys": [], "requests_v": v }).to_string() }
    async fn eventually(what: &str, ok: impl Fn() -> bool) { for _ in 0..300 { if ok() { return } tokio::time::sleep(Duration::from_millis(10)).await; } panic!("not in 3 s: {what}"); }
    /// No offer of a first turn is under way: the entry says what became of one a moment before its mark (`Offering`) goes, and a tick
    /// passes by a conversation that is being offered.
    async fn offered(app: &App) { eventually("the offer over", || app.bots.threads.offering.lock().unwrap().is_empty()).await; }
    fn bot(app: &App, id: &str) -> Bot { crate::bots::one(app, id).unwrap() }
    fn row(app: &App, bot: &str, n: i64) -> Option<Row> { app.store.req_rows("bot = ?1 AND n = ?2", &[&bot, &n]).unwrap().into_iter().next() }
    /// The bot's record with `threads` (the owner's, `owners`, and its own, `bots`) open next to its chat.
    fn with_threads(app: &App, id: &str, owners: usize, bots: usize) {
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        let t: Vec<Value> = (0..owners + bots).map(|i| { let mut t = json!({ "session": format!("7e57{i:04}-0000-4000-8000-{id}"), "kind": "chat", "created_at": AT / 1000 }); if i >= owners { t["by"] = json!("bot"); t["first"] = json!("delivered"); } t }).collect();
        for b in all.as_array_mut().unwrap() { if b["id"] == id { b["threads"] = json!(t); } }
        app.store.put_kv("bots", &all).unwrap();
    }
    /// A row of the ledger: a request to open of bot `bot`, decided `ago` ms before `now`, `state`.
    fn ledger(app: &App, bot: &str, n: i64, state: &str, at: i64) {
        let r = Row { bot: bot.into(), epoch: EPOCH.into(), n, workspace: WS.into(), kind: OPEN.into(), chat: CHAT.into(), data: json!({ "note": "x" }), state: state.into(), reason: None, limit: None, asked_at: Some(at), decided_at: at, acted_at: Some(at), answered_at: Some(at), answer: Some("taken".into()), interrupted: false };
        assert!(app.store.req_insert(&r).unwrap());
    }
    /// When the first turn of conversation `chat` of the pilot is tried again (`Opening`).
    fn next_at(app: &App, chat: &str) -> i64 { app.bots.threads.next.lock().unwrap()[&format!("{PILOT}/{chat}")] }
    fn first_is(app: &App, chat: &str) -> (Option<String>, Option<String>) { bot(app, PILOT).threads.iter().find(|t| t.session == chat).map(|t| (t.first.clone(), t.first_why.clone())).unwrap_or_default() }
    fn decided(app: &App, id: &str, data: Value) -> Result<Value, No> { decide(app, &bot(app, id), &data, chrono::Utc::now().timestamp_millis()) }

    /// "Move this to a separate chat": the bot's request opens a conversation under it the way the owner's route does — on the bot's
    /// engine and model, tagged the bot's, its title "<the bot's name> · N" when it names none, written into the record and the
    /// settings — and its entry says the bot opened it, from where, the item, the request. The outcome `done` carries the new
    /// conversation; the first turn goes after it, an event of the system (`opened`) in the host's inbox with the note, and its fate is
    /// the entry's. The apps are told by the event of the bots' records. The ledger shows what was asked and what was opened.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bot_opens_a_conversation_and_its_first_turn_follows_the_outcome() {
        let (app, core, dir) = rig().await;
        let mut frames = app.hub.frames();
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "Go through the logs of the build\nand find where it fails", "item": 3 }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        let t = bot(&app, PILOT).threads[0].clone();
        assert_eq!((t.by.as_deref(), t.from.as_deref(), t.item, t.request.as_deref(), t.title.as_deref()), (Some("bot"), Some(CHAT), Some(3), Some("k3x9:7:1795000000000"), Some("Pilot · 2")));
        assert_eq!(core.outcomes()[0], (format!("{PILOT}/7"), json!({ "epoch": EPOCH, "state": "done", "data": { "thread": t.session, "title": "Pilot · 2" } })));
        let made = core.created.lock().unwrap()[0].clone();
        assert_eq!((made["bot"].clone(), made["model"].clone(), made["agent"].clone(), made["title"].clone()), (json!({ "id": PILOT, "kind": "chat" }), json!("claude-fable-5-2"), json!("claude"), json!("Pilot · 2")));
        assert!(core.settings(PILOT)["threads"].as_array().unwrap().iter().any(|x| x["session"] == t.session.as_str() && x["by"] == "bot"), "the settings name it");
        eventually("the first turn", || core.inbox().len() == 1).await;
        let f = core.inbox()[0].clone();
        assert_eq!((f["kind"].clone(), f["chat"].clone(), f["opened"]["note"].clone(), f["opened"]["item"].clone(), f["opened"]["from"].clone(), f["opened"]["title"].clone(), f["opened"]["request"].clone()),
            (json!(OPENED), json!(t.session), json!("Go through the logs of the build\nand find where it fails"), json!(3), json!(CHAT), json!("Pilot · 2"), json!({ "n": 7, "epoch": EPOCH })));
        eventually("queued", || first_is(&app, &t.session).0.as_deref() == Some("queued")).await;
        let mut kinds = Vec::new();
        while let Ok(v) = frames.try_recv() { kinds.push(v["kind"].as_str().unwrap_or("").to_string()); }
        assert!(kinds.iter().any(|k| k == "bots") && !kinds.iter().any(|k| k == "bot_inbox"), "{kinds:?}");
        let l = crate::botrequests::list(State(app.clone()), Path(PILOT.into())).await.unwrap().0;
        assert_eq!((l["requests"][0]["kind"].clone(), l["requests"][0]["note"].clone(), l["requests"][0]["item"].clone(), l["requests"][0]["host"]["thread"].clone()), (json!(OPEN), json!("Go through the logs of the build\nand find where it fails"), json!(3), json!(t.session)));
        // the owner's list of the inbox does not show the first turn
        let mine = crate::botinbox::list(State(app.clone()), Path(PILOT.into()), Query(crate::botinbox::ListQ { chat: None, all: Some("1".into()) })).await.unwrap().0;
        assert_eq!(mine["entries"], json!([]));
        // a title the bot names is the conversation's
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(8, CHAT, json!({ "note": "Report", "title": "  Report on the release  " }))]);
        crate::hub::take_in(&app, WS, &snap(2), &mut None);
        eventually("the second outcome", || core.outcomes().len() == 2).await;
        assert_eq!(bot(&app, PILOT).threads[1].title.as_deref(), Some("Report on the release"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The apps hear of an open the bot asked for: the frame `bot_request` of its decision (done, nothing opened yet: no `acted_at`, no word
    /// of the host) and of its end — opened (`acted_at`, the conversation) or refused there (an adapter of before) —, the end as the ledger
    /// gives it. The outcomes given back again say nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_apps_hear_of_an_open_decided_and_of_its_end() {
        use crate::botrequests::tests::{but_answer, heard, listed};
        let (app, core, dir) = rig().await;
        let mut frames = app.hub.frames();
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "Go through the logs", "title": "Going through the logs" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        let h = heard(&mut frames);
        let t = bot(&app, PILOT).threads[0].clone();
        assert_eq!(h.len(), 2, "{h:?}");
        let (d, o) = (&h[0]["request"], &h[1]["request"]);
        assert_eq!((h[0]["bot"].clone(), d["state"].clone(), d["acted_at"].clone(), d.get("host").cloned(), d["title"].clone()), (json!(PILOT), json!("done"), Value::Null, None, json!("Going through the logs")), "decided, not opened yet");
        assert_eq!((o["state"].clone(), o["acted_at"].is_i64(), o["host"].clone()), (json!("done"), true, json!({ "thread": t.session, "title": "Going through the logs" })), "opened");
        assert_eq!(but_answer(o), but_answer(&listed(&app, PILOT, 7).await));
        // an adapter of before: decided, then refused there
        core.old.store(true, Ordering::SeqCst);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(8, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(2), &mut None);
        eventually("the refusal", || core.outcomes().len() == 2).await;
        let h = heard(&mut frames);
        assert_eq!(h.iter().map(|f| (f["request"]["request"].clone(), f["request"]["state"].clone(), f["request"]["reason"].clone())).collect::<Vec<_>>(), [(json!(8), json!("done"), Value::Null), (json!(8), json!("refused"), json!("adapter"))]);
        assert_eq!(but_answer(&h[1]["request"]), but_answer(&listed(&app, PILOT, 8).await));
        // both listed again: their outcomes go back again, nothing is heard
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "Go through the logs", "title": "Going through the logs" })), req(8, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(3), &mut None);
        eventually("the outcomes again", || core.outcomes().len() == 4).await;
        assert!(heard(&mut frames).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The settings that name the new conversation not written yet: its open is heard over with no `acted_at` (opened, the outcome waits), a
    /// read meanwhile says nothing; once they are written and the outcome goes, it is heard once more, with `acted_at`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_apps_hear_once_more_when_an_open_waiting_for_its_settings_is_done() {
        use crate::botrequests::tests::{but_answer, heard, listed};
        let (app, core, dir) = rig().await;
        let mut frames = app.hub.frames();
        core.settings_fail.store(true, Ordering::SeqCst);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("opened, the settings not written", || row(&app, PILOT, 7).is_some_and(|r| r.data.get("host").is_some())).await;
        let reads = core.reads.load(Ordering::SeqCst);
        crate::botrequests::on_running(&app, &[WS.to_string()]);
        eventually("the read again, over", || core.reads.load(Ordering::SeqCst) > reads && !crate::botrequests::reading(&app, WS)).await;
        let h = heard(&mut frames);
        assert_eq!(h.iter().map(|f| (f["request"]["acted_at"].is_null(), f["request"].get("host").is_some())).collect::<Vec<_>>(), [(true, false), (true, true)], "decided; opened, its outcome waiting");
        core.settings_fail.store(false, Ordering::SeqCst);
        assert!(crate::bots::refresh_stale(&app, &HashSet::from([WS.to_string()])).await >= 1);
        crate::botrequests::on_running(&app, &[WS.to_string()]);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        let h = heard(&mut frames);
        assert_eq!((h.len(), h[0]["request"]["acted_at"].is_i64()), (1, true), "{h:?}");
        assert_eq!(but_answer(&h[0]["request"]), but_answer(&listed(&app, PILOT, 7).await));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Eight conversations open next to the common chat at most, the owner's counted too: the request is refused `limit`/`threads`.
    #[tokio::test]
    async fn eight_open_conversations_refuse_by_the_word_threads() {
        let (app, _core, dir) = rig().await;
        with_threads(&app, PILOT, 6, 2);
        assert_eq!(decided(&app, PILOT, json!({ "note": "x" })).err(), Some(No("limit", Some("threads"))));
        with_threads(&app, PILOT, 6, 1);
        assert!(decided(&app, PILOT, json!({ "note": "x" })).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Of them the bot opened six at most: the seventh is refused `limit`/`bot_threads` — and two places stay the owner's, whose route
    /// opens there as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn six_opened_by_the_bot_leave_two_places_to_the_owner() {
        let (app, core, dir) = rig().await;
        with_threads(&app, PILOT, 0, 6);
        assert_eq!(decided(&app, PILOT, json!({ "note": "x" })).err(), Some(No("limit", Some("bot_threads"))));
        let (code, _) = crate::bots::thread_open(State(app.clone()), Path(PILOT.into()), None).await.unwrap();
        assert_eq!((code, bot(&app, PILOT).threads.len(), core.made()), (StatusCode::CREATED, 7, 1));
        with_threads(&app, PILOT, 2, 5);
        assert!(decided(&app, PILOT, json!({ "note": "x" })).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Four opens by the bot's request a day of a bot and twelve of a workspace: refusals are not counted, nor opens older than a day.
    #[tokio::test]
    async fn the_opens_of_a_day_of_a_bot_and_of_a_workspace() {
        let (app, _core, dir) = rig().await;
        let now = chrono::Utc::now().timestamp_millis();
        for n in 1..=3 { ledger(&app, PILOT, n, "done", now - 3_600_000); }
        ledger(&app, PILOT, 4, "refused", now - 60_000);
        ledger(&app, PILOT, 5, "done", now - DAY_MS - 60_000);
        assert!(decided(&app, PILOT, json!({ "note": "x" })).is_ok(), "three of a day, a refusal and one of yesterday");
        ledger(&app, PILOT, 6, "done", now - 60_000);
        assert_eq!(decided(&app, PILOT, json!({ "note": "x" })).err(), Some(No("limit", Some("bot_day"))));
        // the workspace: twelve of its bots
        for n in 1..=12 { ledger(&app, OWL, 100 + n, "done", now - 60_000); }
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all.as_array_mut().unwrap().push(json!({ "id": "c1b2c3d4e5f6", "workspace": WS, "name": "Lynx", "slug": "lynx", "chat_session": "c0000000-0000-4000-8000-c1b2c3d4e5f6" }));
        app.store.put_kv("bots", &all).unwrap();
        assert_eq!(decided(&app, "c1b2c3d4e5f6", json!({ "note": "x" })).err(), Some(No("limit", Some("workspace_day"))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The ledger shows the limits of the opens with what is used of them, by the count that decides (`used`): the conversations the bot
    /// opened and the place an open under way holds, its opens done within a day (not a refusal, not one of yesterday), its workspace's; at
    /// each limit the request is refused by its word while the ledger says it is reached.
    #[tokio::test]
    async fn the_ledger_shows_the_limits_of_the_opens_as_they_decide() {
        async fn shown(app: &Arc<App>, id: &str) -> Value { crate::botrequests::list(State(app.clone()), Path(id.into())).await.unwrap().0["limits"]["thread_open"].clone() }
        let lim = |max: i64, used: i64| json!({ "max": max, "used": used });
        let (app, _core, dir) = rig().await;
        let now = chrono::Utc::now().timestamp_millis();
        let lynx = "c1b2c3d4e5f6";
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all.as_array_mut().unwrap().push(json!({ "id": lynx, "workspace": WS, "name": "Lynx", "slug": "lynx", "chat_session": "c0000000-0000-4000-8000-c1b2c3d4e5f6" }));
        app.store.put_kv("bots", &all).unwrap();
        with_threads(&app, PILOT, 1, 5);
        for n in 1..=3 { ledger(&app, PILOT, n, "done", now - 3_600_000); }
        ledger(&app, PILOT, 4, "refused", now - 60_000);
        ledger(&app, PILOT, 5, "done", now - DAY_MS - 60_000);
        for n in 1..=8 { ledger(&app, OWL, 100 + n, "done", now - 60_000); }
        assert_eq!(shown(&app, PILOT).await, json!({ "threads": lim(8, 6), "bot_open": lim(6, 5), "bot_day": lim(4, 3), "workspace_day": lim(12, 11) }));
        assert!(decided(&app, PILOT, json!({ "note": "x" })).is_ok(), "within each");
        // an open under way holds a place
        let place = Place::take(&app, PILOT);
        assert_eq!(shown(&app, PILOT).await["bot_open"], lim(6, 6));
        assert_eq!(decided(&app, PILOT, json!({ "note": "x" })).err(), Some(No("limit", Some("bot_threads"))));
        drop(place);
        // the fourth of the bot's day, the twelfth of the workspace's
        ledger(&app, PILOT, 6, "done", now - 60_000);
        assert_eq!((shown(&app, PILOT).await["bot_day"].clone(), shown(&app, lynx).await), (lim(4, 4), json!({ "threads": lim(8, 0), "bot_open": lim(6, 0), "bot_day": lim(4, 0), "workspace_day": lim(12, 12) })));
        assert_eq!((decided(&app, PILOT, json!({ "note": "x" })).err(), decided(&app, lynx, json!({ "note": "x" })).err()), (Some(No("limit", Some("bot_day"))), Some(No("limit", Some("workspace_day")))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The limit of all the conversations open next to the common chat, the owner's too (`threads`, 8), is in the ledger as it refuses: three
    /// of the owner's and five the bot opened — `threads {8, 8}`, while `bot_open {6, 5}` has a place left, and the request is refused
    /// `limit`/`threads`; one of the owner's closed — `threads {8, 7}`, and it passes. An open under way holds a place in it as in
    /// `bot_open`.
    #[tokio::test]
    async fn the_ledger_shows_the_limit_of_all_the_conversations_open_as_it_refuses() {
        async fn shown(app: &Arc<App>) -> Value { crate::botrequests::list(State(app.clone()), Path(PILOT.into())).await.unwrap().0["limits"]["thread_open"].clone() }
        let lim = |max: i64, used: i64| json!({ "max": max, "used": used });
        let (app, _core, dir) = rig().await;
        with_threads(&app, PILOT, 3, 5);
        let t = shown(&app).await;
        assert_eq!((t["threads"].clone(), t["bot_open"].clone()), (lim(8, 8), lim(6, 5)), "{t}");
        assert_eq!(decided(&app, PILOT, json!({ "note": "x" })).err(), Some(No("limit", Some("threads"))));
        with_threads(&app, PILOT, 2, 5);
        assert_eq!(shown(&app).await["threads"], lim(8, 7));
        assert!(decided(&app, PILOT, json!({ "note": "x" })).is_ok(), "a place again");
        let place = Place::take(&app, PILOT);
        assert_eq!(shown(&app).await["threads"], lim(8, 8));
        assert_eq!(decided(&app, PILOT, json!({ "note": "x" })).err(), Some(No("limit", Some("threads"))));
        drop(place);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the bot names is checked: a note is needed, within 2000; a title of one line within 80; an item a number.
    #[tokio::test]
    async fn the_note_the_title_and_the_item_are_checked() {
        let (app, _core, dir) = rig().await;
        let d = decided(&app, PILOT, json!({ "note": " Make\u{200b} an overview\n\npoint by point ", "title": "Overview\nof the release", "item": 4 })).unwrap();
        assert_eq!(d, json!({ "title": "Overview of the release", "note": "Make an overview\n\npoint by point", "item": 4 }));
        for (data, why) in [(json!({}), "invalid"), (json!({ "note": "  " }), "invalid"), (json!({ "note": "x", "item": "3" }), "invalid"), (json!({ "note": "x", "item": 0 }), "invalid"), (json!({ "note": "x", "title": 5 }), "invalid"),
            (json!({ "note": "ü".repeat(NOTE_MAX + 1) }), "too_long"), (json!({ "note": "x", "title": "ü".repeat(81) }), "too_long")] {
            assert_eq!(decided(&app, PILOT, data.clone()).err(), Some(No(why, None)), "{data}");
        }
        assert!(decided(&app, PILOT, json!({ "note": "ü".repeat(NOTE_MAX), "title": "ü".repeat(80) })).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's switch "open chats" off: the request is refused `off`, nothing is opened. An adapter that does not know the
    /// first turn of such a conversation: refused `adapter`, nothing is opened either.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_switch_off_and_an_adapter_of_before_open_nothing() {
        let (app, core, dir) = rig().await;
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "threads": false });
        app.store.put_kv("bots", &all).unwrap();
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the refusal", || core.outcomes().len() == 1).await;
        assert_eq!(core.outcomes()[0].1, json!({ "epoch": EPOCH, "state": "refused", "reason": "off" }));
        all[0]["requests_allowed"] = json!({ "threads": true });
        app.store.put_kv("bots", &all).unwrap();
        core.old.store(true, Ordering::SeqCst);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(8, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(2), &mut None);
        eventually("the refusal of the adapter", || core.outcomes().len() == 2).await;
        assert_eq!(core.outcomes()[1].1, json!({ "epoch": EPOCH, "state": "refused", "reason": "adapter" }));
        assert_eq!((core.made(), bot(&app, PILOT).threads.len(), row(&app, PILOT, 8).unwrap().state), (0, 0, "refused".to_string()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two requests at once (one read) and a request with the owner's open at once keep the limits: they are counted again under the
    /// bot's lock. Five opened by the bot — of two requests one opens, the other is refused `bot_threads`; seven open — of the request and
    /// the owner's open one gets the eighth place.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_requests_at_once_and_one_with_the_owner_keep_the_limits() {
        let (app, core, dir) = rig().await;
        with_threads(&app, PILOT, 0, 5);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "a" })), req(8, CHAT, json!({ "note": "b" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("two outcomes", || core.outcomes().len() == 2).await;
        let mut said: Vec<Value> = core.outcomes().into_iter().map(|(_, v)| json!([v["state"], v["limit"]])).collect();
        said.sort_by_key(|v| v.to_string());
        assert_eq!((said, core.made(), bot(&app, PILOT).threads.len()), (vec![json!(["done", null]), json!(["refused", "bot_threads"])], 1, 6));
        // (the first turn of the one opened has settled: nothing writes the record behind the test's back)
        eventually("its first turn queued", || first_is(&app, "5e550001-0000-4000-8000-000000000000").0.as_deref() == Some("queued")).await;
        // seven open: the request and the owner's open at once
        with_threads(&app, PILOT, 7, 0);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(9, CHAT, json!({ "note": "c" }))]);
        let (a, owner) = (app.clone(), app.clone());
        let route = tokio::spawn(async move { crate::bots::thread_open(State(owner), Path(PILOT.into()), None).await.map(|(c, _)| c) });
        crate::hub::take_in(&a, WS, &snap(2), &mut None);
        eventually("the third outcome", || core.outcomes().len() == 3).await;
        let owners = route.await.unwrap();
        let done = core.outcomes()[2].1["state"] == "done";
        assert!(done != owners.is_ok(), "one of the two: request {} / owner {:?}", core.outcomes()[2].1, owners.as_ref().map_err(|e| e.1.clone()));
        if !done { assert_eq!(core.outcomes()[2].1["limit"], "threads", "{:?}", core.outcomes()); }
        assert_eq!(bot(&app, PILOT).threads.len(), THREADS_MAX);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A restart of the service in the middle of an open (the request decided, not done; nothing of it in this process): an entry of the
    /// request in the bot's record — the outcome `done` with that conversation, its first turn offered; none — `unsure`; never a second
    /// session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_in_the_middle_of_an_open_opens_no_second_conversation() {
        let (app, core, dir) = rig().await;
        let now = chrono::Utc::now().timestamp_millis();
        for n in [7, 8] {
            let r = Row { bot: PILOT.into(), epoch: EPOCH.into(), n, workspace: WS.into(), kind: OPEN.into(), chat: CHAT.into(), data: json!({ "title": null, "note": "Go through the logs", "item": null }), state: "done".into(), reason: None, limit: None, asked_at: Some(AT), decided_at: now, acted_at: None, answered_at: None, answer: None, interrupted: false };
            assert!(app.store.req_insert(&r).unwrap());
        }
        let sid = "5e559999-0000-4000-8000-000000000000";
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["threads"] = json!([{ "session": sid, "kind": "chat", "created_at": now / 1000, "title": "Pilot · 2", "by": "bot", "from": CHAT, "request": format!("{EPOCH}:7:{AT}"), "first": "pending" }]);
        app.store.put_kv("bots", &all).unwrap();
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "Go through the logs" })), req(8, CHAT, json!({ "note": "Go through the logs" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("two outcomes", || core.outcomes().len() == 2).await;
        let by: HashMap<String, Value> = core.outcomes().into_iter().collect();
        assert_eq!(by[&format!("{PILOT}/7")], json!({ "epoch": EPOCH, "state": "done", "data": { "thread": sid, "title": "Pilot · 2" } }));
        assert_eq!(by[&format!("{PILOT}/8")], json!({ "epoch": EPOCH, "state": "done", "unsure": true }));
        eventually("the first turn of the one opened", || core.inbox().len() == 1).await;
        assert_eq!((core.made(), bot(&app, PILOT).threads.len(), core.inbox()[0]["chat"].clone()), (0, 1, json!(sid)));
        assert!(row(&app, PILOT, 7).unwrap().acted_at.is_some() && row(&app, PILOT, 8).unwrap().interrupted);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The settings that name the new conversation were not written into the workspace: the outcome and the first turn wait — the
    /// conversation is open, its entry says why it is silent —; once they are written, the outcome goes and the first turn after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_outcome_and_the_first_turn_wait_for_the_settings() {
        let (app, core, dir) = rig().await;
        core.settings_fail.store(true, Ordering::SeqCst);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("opened, the settings not written", || row(&app, PILOT, 7).is_some_and(|r| r.data.get("host").is_some())).await;
        let t = bot(&app, PILOT).threads[0].clone();
        eventually("its entry says why", || first_is(&app, &t.session) == (Some("waiting".into()), Some("settings".into()))).await;
        // the base look reads the workspace again: still not written — nothing goes (the read done and over: what it could give has gone
        // — no wait on the clock)
        let reads = core.reads.load(Ordering::SeqCst);
        crate::botrequests::on_running(&app, &[WS.to_string()]);
        eventually("the read again, over", || core.reads.load(Ordering::SeqCst) > reads && !crate::botrequests::reading(&app, WS)).await;
        assert_eq!((core.outcomes().len(), core.inbox().len(), row(&app, PILOT, 7).unwrap().acted_at), (0, 0, None));
        // written by the hub's look: the outcome goes, and the first turn after it
        core.settings_fail.store(false, Ordering::SeqCst);
        assert!(crate::bots::refresh_stale(&app, &HashSet::from([WS.to_string()])).await >= 1);
        crate::botrequests::on_running(&app, &[WS.to_string()]);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        eventually("the first turn", || core.inbox().len() == 1).await;
        assert_eq!((core.outcomes()[0].1["data"]["thread"].clone(), core.made()), (json!(t.session), 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The first turn the adapter does not take while the bot may not start by itself — its pause, "Stop everything", its day budget,
    /// the spending stop — waits and is tried again after the pause; a workspace that does not run holds it too, with no record; it is
    /// taken once nothing holds it, and one that never is expires seven days after the open. The time is given.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_first_turn_waits_out_each_hold_and_expires_in_seven_days() {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the first try", || core.inbox().len() == 1).await;
        let t = bot(&app, PILOT).threads[0].clone();
        eventually("waits: paused", || first_is(&app, &t.session) == (Some("waiting".into()), Some("paused".into()))).await;
        offered(&app).await;
        let opened = t.created_at * 1000;
        let mut tries = 1;
        for why in ["stop_all", "budget", "spending"] {
            let at = next_at(&app, &t.session);
            tick(&app, at - 1).await;
            assert_eq!(core.inbox().len(), tries, "not before its time");
            core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": why }));
            tick(&app, at).await;
            tries += 1;
            assert_eq!((core.inbox().len(), first_is(&app, &t.session)), (tries, (Some("waiting".into()), Some(why.into()))));
        }
        assert_eq!(app.store.inbox_count("kind = 'opened'", &[]).unwrap().0, 0, "a declined try leaves no record");
        // the workspace stopped: no record, it waits
        running(&app, false);
        tick(&app, next_at(&app, &t.session)).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session)), (tries, (Some("waiting".into()), Some("workspace".into()))));
        // seven days after the open, it is over
        tick(&app, opened + EXPIRE_MS).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session)), (tries, (Some("expired".into()), Some("workspace".into()))));
        // … and one that nothing holds is taken
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["threads"][0]["first"] = json!("waiting");
        all[0]["threads"][0]["created_at"] = json!(chrono::Utc::now().timestamp());
        app.store.put_kv("bots", &all).unwrap();
        running(&app, true);
        tick(&app, chrono::Utc::now().timestamp_millis() + 600_000).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session).0.as_deref()), (tries + 1, Some("queued")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's message to the new conversation does not wait behind its first turn (the owner's words do not stand behind the
    /// events); and the owner who closes the conversation before its first turn leaves no trace of it — no card "not delivered".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_message_goes_past_the_first_turn_and_a_close_leaves_no_trace() {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "http": 500, "error": "agentd: 500" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the first try", || core.inbox().len() == 1).await;
        let t = bot(&app, PILOT).threads[0].clone();
        eventually("it waits in the inbox", || app.store.inbox_count("kind = 'opened' AND state = 'waiting'", &[]).unwrap().0 == 1).await;
        let said = crate::botinbox::send(State(app.clone()), Path(PILOT.into()), Json(json!({ "request_id": "r-1", "chat": t.session, "content": "Hello" }))).await.unwrap().0;
        assert_eq!((said["state"].clone(), core.inbox().last().unwrap()["kind"].clone()), (json!("queued"), json!("message")));
        // the owner closes the conversation by the owner's route before the first turn goes
        let _ = crate::bots::thread_close(State(app.clone()), Path((PILOT.into(), t.session.clone()))).await.unwrap();
        assert!(bot(&app, PILOT).threads.is_empty());
        crate::botinbox::pass(&app, chrono::Utc::now().timestamp_millis() + 60_000).await;
        let e = app.store.inbox_rows("kind = 'opened'", &[]).unwrap();
        assert_eq!((e.len(), e[0].state.as_str(), e[0].why.as_deref()), (1, "removed", Some("closed")));
        assert!(crate::botinbox::undelivered(&app, &[json!({ "name": WS, "status": "running" })]).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The entry of a conversation the owner opens is the one of before: none of the fields of one the bot opened.
    #[test]
    fn the_owners_entry_is_as_it_was() {
        let t = Thread::owners("5e550001-0000-4000-8000-000000000000".into(), Some("Pilot · 2".into()));
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v.as_object().unwrap().keys().cloned().collect::<Vec<_>>(), ["created_at", "kind", "session", "title"]);
        let before: Thread = serde_json::from_value(json!({ "session": "s1" })).unwrap();
        assert!(!before.bots() && before.first.is_none() && before.kind == "chat");
        let _ = AT_NONE;
    }

    /// A restart between the record and the settings: the request decided and not done, the entry of its conversation in the record,
    /// and no file names it — nor says a mark that the file is behind.
    fn cut_open(app: &App, sid: &str) {
        let now = chrono::Utc::now().timestamp_millis();
        let r = Row { bot: PILOT.into(), epoch: EPOCH.into(), n: 7, workspace: WS.into(), kind: OPEN.into(), chat: CHAT.into(), data: json!({ "title": null, "note": "Go through the logs", "item": null }), state: "done".into(), reason: None, limit: None, asked_at: Some(AT), decided_at: now, acted_at: None, answered_at: None, answer: None, interrupted: false };
        assert!(app.store.req_insert(&r).unwrap());
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["threads"] = json!([{ "session": sid, "kind": "chat", "created_at": now / 1000, "title": "Pilot · 2", "by": "bot", "from": CHAT, "request": format!("{EPOCH}:7:{AT}"), "first": "pending" }]);
        app.store.put_kv("bots", &all).unwrap();
    }

    ///  The service went down after the record took the new conversation and before its settings file was written: after the restart
    /// the outcome `done` does not go while no settings file names the conversation.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_between_the_record_and_the_settings_gives_no_outcome_before_they_name_it() {
        let (app, core, dir) = rig().await;
        let sid = "5e559999-0000-4000-8000-000000000000";
        cut_open(&app, sid);
        assert!(core.settings(PILOT).is_null() && !crate::bots::settings_behind(&app, &bot(&app, PILOT)));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "Go through the logs" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        let named = core.settings(PILOT)["threads"].as_array().is_some_and(|a| a.iter().any(|x| x["session"] == sid));
        assert!(named, "the outcome {} went (first turns sent: {}), and no settings file names {sid}: {}", core.outcomes()[0].1, core.inbox().len(), core.settings(PILOT));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// … and its first turn: the tick does not offer it before the outcome of the open has gone — the entry says it waits for the
    /// settings —; the read writes the file and gives the outcome, and the first turn goes after it, once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_first_turn_of_an_open_cut_by_a_restart_waits_for_its_outcome() {
        let (app, core, dir) = rig().await;
        let sid = "5e559999-0000-4000-8000-000000000000";
        cut_open(&app, sid);
        tick(&app, chrono::Utc::now().timestamp_millis()).await;
        assert_eq!((core.inbox().len(), first_is(&app, sid)), (0, (Some("waiting".into()), Some("settings".into()))));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "Go through the logs" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the first turn", || core.inbox().len() == 1).await;
        assert_eq!((core.outcomes().len(), core.inbox()[0]["chat"].clone()), (1, json!(sid)));
        assert!(core.settings(PILOT)["threads"].as_array().is_some_and(|a| a.iter().any(|x| x["session"] == sid)));
        let _ = std::fs::remove_dir_all(dir);
    }

    ///  The id of the new session is the workspace's word (the core passes on what agentd's `/v1/sessions` says, checking its
    /// shape alone): one the bot has already — here its common chat — is not taken for a new conversation of the bot's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_id_the_bot_has_already_is_not_taken_for_a_new_conversation() {
        let (app, core, dir) = rig().await;
        // the fake core gives back 5e550001-… for the first session it makes: let that be the bot's common chat
        let common = "5e550001-0000-4000-8000-000000000000";
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["chat_session"] = json!(common);
        app.store.put_kv("bots", &all).unwrap();
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, common, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        let b = bot(&app, PILOT);
        assert!(!b.threads.iter().any(|t| t.session == common), "the common chat is listed as a conversation the bot opened: outcome {}, threads {:?}", core.outcomes()[0].1, b.threads.iter().map(|t| (t.session.clone(), t.by.clone())).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A session id a bot of the workspace has already — the bot's common chat, a conversation of it, the chat of another bot — opens
    /// nothing: the request is refused `failed`, and the records stay as they were; the owner's route says it in words.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_id_a_bot_of_the_workspace_has_already_opens_nothing() {
        let (app, core, dir) = rig().await;
        // the fake core gives 5e55000N-… to the N-th session it makes
        let id = |n: usize| format!("5e55{n:04}-0000-4000-8000-000000000000");
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["chat_session"] = json!(id(1));
        all[0]["threads"] = json!([{ "session": id(2), "kind": "chat", "created_at": AT / 1000 }]);
        all[1]["chat_session"] = json!(id(3));
        app.store.put_kv("bots", &all).unwrap();
        let records = || app.store.get_kv("bots").unwrap().unwrap();
        let before = records();
        for n in 1..=3 {
            *core.read.lock().unwrap() = read_of(PILOT, vec![req(6 + n as i64, &id(1), json!({ "note": "x" }))]);
            crate::hub::take_in(&app, WS, &snap(n as u64), &mut None);
            eventually("the outcome", || core.outcomes().len() == n).await;
            assert_eq!((core.outcomes()[n - 1].1.clone(), core.made()), (json!({ "epoch": EPOCH, "state": "refused", "reason": "failed" }), n), "the {n}-th");
            assert_eq!(records(), before, "the {n}-th: the records stay");
        }
        // the owner's route: the session it makes is the bot's conversation already
        let mut all = records();
        all[0]["threads"].as_array_mut().unwrap().push(json!({ "session": id(4), "kind": "chat", "created_at": AT / 1000 }));
        app.store.put_kv("bots", &all).unwrap();
        let e = crate::bots::thread_open(State(app.clone()), Path(PILOT.into()), None).await.err().unwrap();
        assert!(e.0 == StatusCode::BAD_GATEWAY && e.1.now().contains("already have"), "{} {}", e.0, e.1);
        assert_eq!((records(), core.made()), (all, 4));
        let _ = std::fs::remove_dir_all(dir);
    }

    ///  The owner turns "open chats" off while a request decided under it waits for the bot's lock (the owner's own save of
    /// the form holds it): the open is refused `off`, nothing opened.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_switch_turned_off_while_the_open_waits_for_the_lock() {
        let (app, core, dir) = rig().await;
        let lock = app.bots.of(PILOT);
        let guard = lock.lock().await;
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("decided", || row(&app, PILOT, 7).is_some()).await;
        // the owner's save of the form (under the bot's lock): the switch off
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "threads": false });
        app.store.put_kv("bots", &all).unwrap();
        drop(guard);
        eventually("the outcome", || core.outcomes().len() == 1).await;
        assert_eq!((core.outcomes()[0].1["state"].clone(), core.outcomes()[0].1["reason"].clone(), core.made()), (json!("refused"), json!("off"), 0), "opened with the switch off: {:?}", core.outcomes());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's switch off holds the first turn of a conversation the bot opened: offered by the tick, it waits (`off`) and nothing
    /// goes to the adapter; one that waits in the host's inbox (its settings on their way) is taken away, its entry waits `off`; the
    /// switch on again — it goes by itself at its next try, once. The conversation stays open meanwhile.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_switch_off_holds_the_first_turn_and_on_again_lets_it_go() {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("waits: paused", || bot(&app, PILOT).threads.first().is_some_and(|t| t.first_why.as_deref() == Some("paused"))).await;
        offered(&app).await;
        let t = bot(&app, PILOT).threads[0].clone();
        let switch = |on: bool| { let mut all = app.store.get_kv("bots").unwrap().unwrap(); all[0]["requests_allowed"] = json!({ "threads": on }); app.store.put_kv("bots", &all).unwrap(); };
        let hour = |h: i64| chrono::Utc::now().timestamp_millis() + h * 3_600_000;
        switch(false);
        tick(&app, hour(1)).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session)), (1, (Some("waiting".into()), Some("off".into()))));
        // … one waiting in the host's inbox for the settings: taken away when it is tried with the switch off
        crate::bots::stale_mark(&app, &bot(&app, PILOT));
        switch(true);
        crate::botinbox::first_turn(&app, &bot(&app, PILOT), &t.session, json!({ "from": CHAT, "note": "x" })).await;
        assert_eq!(app.store.inbox_count("kind = 'opened' AND state = 'waiting'", &[]).unwrap().0, 1);
        switch(false);
        crate::botinbox::pass(&app, hour(2)).await;
        assert_eq!((app.store.inbox_count("kind = 'opened'", &[]).unwrap().0, core.inbox().len(), first_is(&app, &t.session)), (0, 1, (Some("waiting".into()), Some("off".into()))));
        assert!(bot(&app, PILOT).threads.iter().any(|x| x.session == t.session), "the conversation stays open");
        // on again, the settings written: it goes by itself at its next try, once
        assert!(crate::bots::refresh_stale(&app, &HashSet::from([WS.to_string()])).await >= 1);
        switch(true);
        tick(&app, hour(3)).await;
        tick(&app, hour(4)).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session).0.as_deref()), (2, Some("queued")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The open by the bot's request holds no lock of the bot while the core makes its session — how long that takes is the workspace's:
    /// "Pause" and "Stop everything" of the bot go meanwhile. The switch turned off meanwhile: the conversation is entered, its first turn
    /// waits `off`. The bot removed meanwhile: refused `failed`, nothing entered — the session stays an ordinary one of the workspace. The
    /// places held go however the open ends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_bots_lock_is_free_while_the_core_makes_the_session() {
        let (app, core, dir) = rig().await;
        core.gated.store(true, Ordering::SeqCst);
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the session asked for", || core.posting.load(Ordering::SeqCst) == 1).await;
        assert!(app.bots.of(PILOT).try_lock().is_ok(), "the bot's lock is held while the core makes the session");
        assert_eq!(places(&app, PILOT), 1);
        let paused = crate::botpause::pause(State(app.clone()), Path(PILOT.into()), Json(json!({ "paused": true }))).await;
        let stopped = crate::botpause::stop(State(app.clone()), Path(PILOT.into())).await;
        assert!(paused.is_ok() && stopped.is_ok(), "the pause and the stop went");
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "threads": false });
        app.store.put_kv("bots", &all).unwrap();
        core.gate.notify_one();
        eventually("the outcome", || core.outcomes().len() == 1).await;
        assert_eq!(core.outcomes()[0].1["state"], "done");
        let t = bot(&app, PILOT).threads[0].clone();
        eventually("its first turn waits", || first_is(&app, &t.session) == (Some("waiting".into()), Some("off".into()))).await;
        assert_eq!((core.inbox().len(), places(&app, PILOT)), (0, 0));
        // the bot removed while the core makes the session
        *core.read.lock().unwrap() = read_of(OWL, vec![req(9, OWL_CHAT, json!({ "note": "y" }))]);
        crate::hub::take_in(&app, WS, &snap(2), &mut None);
        eventually("the second session asked for", || core.posting.load(Ordering::SeqCst) == 2).await;
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all.as_array_mut().unwrap().retain(|b| b["id"] != OWL);
        app.store.put_kv("bots", &all).unwrap();
        core.gate.notify_one();
        eventually("the second outcome", || core.outcomes().len() == 2).await;
        assert_eq!((core.outcomes()[1].1.clone(), core.made(), places(&app, OWL)), (json!({ "epoch": EPOCH, "state": "refused", "reason": "failed" }), 2, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    ///  Four bots of one workspace ask at once, the workspace has ten opens of the day: exactly two open (`workspace_day` 12), whatever
    /// the lock of each bot.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn four_bots_of_a_workspace_at_once_open_no_more_than_its_day() {
        let (app, core, dir) = rig().await;
        let now = chrono::Utc::now().timestamp_millis();
        for n in 1..=10 { ledger(&app, OWL, 100 + n, "done", now - 60_000); }
        let more = [("c1b2c3d4e5f6", "Lynx"), ("d1b2c3d4e5f6", "Wren")];
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        for (id, name) in more { all.as_array_mut().unwrap().push(json!({ "id": id, "workspace": WS, "name": name, "slug": name.to_lowercase(), "chat_session": format!("c0000000-0000-4000-8000-{id}") })); }
        app.store.put_kv("bots", &all).unwrap();
        let asks: Vec<Value> = [(PILOT, CHAT.to_string()), (OWL, OWL_CHAT.to_string()), (more[0].0, format!("c0000000-0000-4000-8000-{}", more[0].0)), (more[1].0, format!("c0000000-0000-4000-8000-{}", more[1].0))]
            .iter().map(|(b, c)| json!({ "bot": b, "requests": [req(7, c, json!({ "note": "x" }))] })).collect();
        *core.read.lock().unwrap() = json!({ "v": 1, "at": AT, "bots": asks });
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("four outcomes", || core.outcomes().len() == 4).await;
        let mut said: Vec<String> = core.outcomes().iter().map(|(k, v)| format!("{k} {} {}", v["state"], v["limit"])).collect();
        said.sort();
        let done = core.outcomes().iter().filter(|(_, v)| v["state"] == "done").count();
        assert_eq!((done, core.made()), (2, 2), "{said:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    ///  An entry read while its first turn was on its way (`pending`), offered after the first turn was taken, does not send it again:
    /// `first` goes by the entry as it is, not as the caller read it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_entry_read_before_its_first_turn_was_taken_does_not_offer_it_again() {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "state": "taken" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the first turn", || core.inbox().len() == 1).await;
        let t = bot(&app, PILOT).threads[0].clone();
        eventually("taken", || first_is(&app, &t.session).0.as_deref() == Some("delivered")).await;
        // (the first offer over: its mark gone — else the mark, not the entry, keeps the second offer out)
        offered(&app).await;
        // the tick's look at the records, taken while the first turn was on its way
        let mut seen = bot(&app, PILOT);
        seen.threads[0].first = Some("pending".into());
        let stale = seen.threads[0].clone();
        first(&app, &seen, &stale, chrono::Utc::now().timestamp_millis()).await;
        assert_eq!(core.inbox().len(), 1, "a second first turn went to the adapter: {:?}", core.inbox().iter().map(|x| x["n"].clone()).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The race inside the tick: it reads the records once and goes through two conversations whose first turns are due; while it waits
    /// for the delivery of the first one's, the second one's is taken another way (the end of an open, `first_of`). When the tick gets to
    /// the second, it does not send its first turn again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_tick_does_not_send_a_first_turn_taken_while_it_was_busy_with_another() {
        let (app, core, dir) = rig().await;
        let now = chrono::Utc::now().timestamp_millis();
        let (a, b) = ("5e55aaaa-0000-4000-8000-000000000000", "5e55bbbb-0000-4000-8000-000000000000");
        for n in [7, 8] { ledger(&app, PILOT, n, "done", AT); }
        let entry = |s: &str, n: i64| json!({ "session": s, "kind": "chat", "created_at": now / 1000, "by": "bot", "from": CHAT, "request": format!("{EPOCH}:{n}:{AT}"), "first": "pending" });
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["threads"] = json!([entry(a, 7), entry(b, 8)]);
        app.store.put_kv("bots", &all).unwrap();
        *core.held.lock().unwrap() = Some(a.into());
        core.replies.lock().unwrap().push_back(json!({ "state": "taken" }));
        let ticking = { let app = app.clone(); tokio::spawn(async move { tick(&app, now).await }) };
        eventually("the tick delivers the first one's", || core.inbox().len() == 1).await;
        // meanwhile the second one's goes another way, and its engine takes it
        first_of(&app, PILOT, b).await;
        assert_eq!((core.inbox().len(), first_is(&app, b).0.as_deref()), (2, Some("delivered")));
        core.hold.notify_one();
        ticking.await.unwrap();
        let to_b = core.inbox().iter().filter(|x| x["chat"] == b).count();
        assert_eq!((to_b, core.inbox().len(), first_is(&app, a).0.as_deref()), (1, 2, Some("queued")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A first turn tried again under the same hold changes nothing of the bot's record: ten tries — the record is not written once (a
    /// field it does not know stays in the store), and the apps hear no `bots`; a try that changes the word — one event.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tries_under_the_same_hold_neither_write_the_record_nor_tell_the_apps() {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("waits: paused", || bot(&app, PILOT).threads.first().is_some_and(|t| t.first_why.as_deref() == Some("paused"))).await;
        offered(&app).await;
        let t = bot(&app, PILOT).threads[0].clone();
        // (a field the record does not know: a write of the list drops it)
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["probe"] = json!(1);
        app.store.put_kv("bots", &all).unwrap();
        let mut frames = app.hub.frames();
        let mut told = move || { let mut n = 0; loop { match frames.try_recv() { Ok(v) => if v["kind"] == "bots" { n += 1 }, Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}, Err(_) => return n } } };
        for i in 1..=10 {
            core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" }));
            tick(&app, next_at(&app, &t.session)).await;
            assert_eq!(core.inbox().len(), 1 + i, "the {i}-th try");
        }
        assert_eq!((app.store.get_kv("bots").unwrap().unwrap(), told()), (all, 0));
        core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "budget" }));
        tick(&app, next_at(&app, &t.session)).await;
        assert_eq!((first_is(&app, &t.session), told()), ((Some("waiting".into()), Some("budget".into())), 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The first turn whose record waits in the host's inbox — for the bot's settings on their way (or a new sign-in of the bot) — is
    /// not `pending` with no word: its entry says `waiting` and why; the settings written, it goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_first_turn_that_waits_in_the_inbox_says_why() {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("waits: paused", || bot(&app, PILOT).threads.first().is_some_and(|t| t.first_why.as_deref() == Some("paused"))).await;
        let t = bot(&app, PILOT).threads[0].clone();
        crate::bots::stale_mark(&app, &bot(&app, PILOT));
        crate::botinbox::first_turn(&app, &bot(&app, PILOT), &t.session, json!({ "from": CHAT, "note": "x" })).await;
        assert_eq!((app.store.inbox_count("kind = 'opened' AND state = 'waiting'", &[]).unwrap().0, first_is(&app, &t.session)), (1, (Some("waiting".into()), Some("settings".into()))));
        assert!(crate::bots::refresh_stale(&app, &HashSet::from([WS.to_string()])).await >= 1);
        crate::botinbox::pass(&app, chrono::Utc::now().timestamp_millis() + 120_000).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session).0.as_deref()), (2, Some("queued")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The first turn of a conversation the bot opened, its workspace's adapter not answering: it waits, no record left, its entry says
    /// `workspace`; the adapter answers again — it goes at its next try, once. `long` — the workspace has run for long: the adapter is
    /// `silent`; else it has just started: `starting`.
    async fn the_adapter_holds_the_first_turn(long: bool) {
        let (app, core, dir) = rig().await;
        core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" }));
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("waits: paused", || bot(&app, PILOT).threads.first().is_some_and(|t| t.first_why.as_deref() == Some("paused"))).await;
        offered(&app).await;
        let t = bot(&app, PILOT).threads[0].clone();
        if long { app.bots.inbox.since.lock().unwrap().insert(WS.into(), chrono::Utc::now().timestamp_millis() - 3_600_000); }
        core.silent.store(true, Ordering::SeqCst);
        tick(&app, next_at(&app, &t.session)).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session), app.store.inbox_count("kind = 'opened'", &[]).unwrap().0), (1, (Some("waiting".into()), Some("workspace".into())), 0));
        core.silent.store(false, Ordering::SeqCst);
        let later = next_at(&app, &t.session);
        tick(&app, later).await;
        tick(&app, later + 3_600_000).await;
        assert_eq!((core.inbox().len(), first_is(&app, &t.session).0.as_deref()), (2, Some("queued")));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_workspace_that_is_starting_holds_the_first_turn() { the_adapter_holds_the_first_turn(false).await }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_silent_adapter_holds_the_first_turn() { the_adapter_holds_the_first_turn(true).await }

    /// How the owner hears of the end of the first turn of a conversation the bot opened: as of the end of any turn of the bot's by an
    /// event — the push "<its title>: answer ready" with the start of the answer (push.rs, by the hub's snapshot), nothing for a quiet
    /// turn, "<its title>: error" for one that failed; the line of the channels goes to the bindings of the conversation itself (a new one
    /// has none), of its workspace and of all conversations — a binding of the bot's common chat does not hear it, as it does not hear a
    /// conversation the owner opened next to the chat.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_end_of_the_first_turn_is_told_as_the_end_of_any_turn_of_the_bot() {
        let (app, core, dir) = rig().await;
        *core.read.lock().unwrap() = read_of(PILOT, vec![req(7, CHAT, json!({ "note": "x" }))]);
        crate::hub::take_in(&app, WS, &snap(1), &mut None);
        eventually("the first turn", || core.inbox().len() == 1).await;
        let t = bot(&app, PILOT).threads[0].clone();
        let frame = |st: &str, loud: u64, quiet: bool, last: &str| { let mut s = json!({ "id": t.session, "status": st, "title": t.title, "last_text": last, "loud_ends": loud }); if quiet { s["quiet"] = json!(true); } vec![json!({ "name": WS, "sessions": [s] })] };
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let told = || app.push.sent.lock().unwrap().iter().map(|p| format!("{} {} — {}", p["kind"].as_str().unwrap_or(""), p["title"].as_str().unwrap_or(""), p["body"].as_str().unwrap_or(""))).collect::<Vec<_>>();
        for (st, loud, quiet, last) in [("working", 0, false, ""), ("idle", 1, false, "The logs are gone through"), ("working", 1, false, ""), ("idle", 1, true, "NO_REPLY"), ("working", 1, false, ""), ("error", 1, false, "the agent failed")] {
            crate::push::on_snapshot(&app, &frame(st, loud, quiet, last), &today, &inbox).await;
        }
        assert_eq!(told(), vec!["done Pilot · 2: the answer is ready — The logs are gone through".to_string(), "error Pilot · 2: error — the agent failed".to_string()]);
        let all: Vec<crate::channels::Binding> = serde_json::from_value(json!([{ "id": "b1", "channel": "tg_chat", "scope": "session", "project": WS, "session": CHAT }, { "id": "b2", "channel": "tg_ws", "scope": "workspace", "project": WS }])).unwrap();
        assert_eq!(crate::channels::turn_channels(&all, WS, &t.session), HashSet::from(["tg_ws".to_string()]));
        assert_eq!(crate::channels::turn_channels(&all, WS, CHAT), HashSet::from(["tg_chat".to_string(), "tg_ws".to_string()]));
        let _ = std::fs::remove_dir_all(dir);
    }
}
