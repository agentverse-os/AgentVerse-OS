//! The bots' requests to the host (the workspace does not come to the host, the host comes to it): what a bot asks — its adapter keeps it in the bot's home (agentd
//! botrequests.rs) — read, checked, decided, done and answered by the service. The first kind: `notify` — the bot calls its owner (agentd's tool `notify_owner`).
//!
//! **The read.** The snapshot frame of a workspace carries its adapter's counter `requests_v` (agentd botrequests.rs `version`),
//! which moves when a request without an outcome is written. When it moves (`frame`), the service reads the unanswered requests
//! of every bot of the workspace at once — `GET /projects/{ws}/bots/requests` of the core, agentd's `GET /v1/bots/requests` —,
//! one read at a time a workspace, no sooner than `READ_GAP` after the last and than the workspace's pause. The pause guards
//! against a counter that moves for nothing now: a read that brings no request done, sooner than two pauses after the one
//! before, doubles it up to `PAUSE_MAX`; one after a quiet time sets it back, as a read with a request done does (the rule of
//! the copy of the items, botitems.rs, with its calm). A read that says `more` is followed at once `MORE_MAX` times in a row at
//! most, then by the base look. An adapter of before has no counter: nothing is read. A core that does not pass the route (a
//! core of before) is not asked again for `UNPASSED_FOR`, of any workspace, and while it does not the bots are given no tool of
//! a request (`core_said`): their settings files carry no `requests`, the features do not name `bot_requests`. A read that
//! fails is tried again by the hub's base look (`on_running`), as a request whose outcome did not go back is.
//!
//! **Every byte of the read is the workspace's** (whoever holds root there writes the answer). A request is taken only of a bot the service's records have in this
//! workspace — the workspace speaks of its own bots alone —, by its number and epoch of their shapes; it is decided by the rest: a kind of `KINDS` (another —
//! refused `unknown_kind`: an adapter newer than the service gets an honest answer), a conversation of the bot's own, a text of one line without control or
//! invisible characters within `TEXT_MAX`, data within `DATA_MAX` (else refused `invalid`). The bot is the workspace's word too: a request "of bot A" may come from
//! any process of the workspace — so the limits hold of the bot and of the workspace (`over_limit`): notifications `NOTIFY_BOT_DAY` a day of a bot and
//! `NOTIFY_WORKSPACE_DAY` of a workspace, requests of any kind `ALL_WORKSPACE_HOUR` an hour of a workspace — over one, refused `limit` with the limit's word. A
//! read looks at a bot once, at `PER_BOT_MAX` of its requests; the ledger takes `ROWS_WORKSPACE_HOUR` rows of a workspace an hour at most — a request past them is
//! refused `limit` (`workspace_hour`) with no row: a refusal does nothing, and there is nothing to remember of it.
//!
//! **The ledger** (table `bot_requests`): (bot, epoch, number, the time it was asked) — a number given again with another time
//! is another request (`Key`) — → workspace, kind, conversation, data, the decision (`state` done
//! | refused, `reason`, `lim`) and when the request was asked, decided, done, answered. The order: the decision is written →
//! it is done (`acted_at`) → the outcome goes back to the adapter (`answered_at`). A request the ledger has is never done
//! again: it is given its outcome of before, however often the adapter lists it. A restart of the service in the middle of an
//! action: the next read finds the decision without `acted_at` and no action of this process under way (`acting`) — it is not
//! done again, it is marked `interrupted`, and its outcome goes back as decided, with `unsure: true`. The worst case: the service
//! went down between the decision and the push — the owner gets no notification, and the bot is told the host is not sure of it
//! (and says what it wanted in the conversation); never a second one.
//!
//! **The outcome** goes back by agentd's route `POST /projects/{ws}/bots/{id}/requests/{n}/outcome {epoch, state, reason?,
//! limit?}`. A workspace stopped before it went: the outcome waits for its start — the hub's base look (`on_running`) reads the
//! workspace again, the request is still unanswered there, and the ledger gives it its outcome. The adapter says it has no such
//! request (agentd `NO_REQUEST`; or the bot is not there): the record is closed, and nothing is asked again; so is one a whole
//! read no longer lists (its day is over there, its conversation closed), and one whose outcome has not gone back for
//! `OWED_MS` (`sweep`: its adapter drops a request after a day). A refusal leaves the ledger after `REFUSED_KEEP_MS`, a
//! request done after `KEEP_MS`.
//!
//! **Notify.** A push — whose bot, its text, the conversation that called (`url`); its title says it is the bot's word, not the platform's — by the owner's switch
//! `bot_notify` (push.rs), past the pushes' budget of the project (its own limits hold it, and a summary would lose its words); and a line to the channels bound to
//! the conversation that called (channels.rs `bot_notify`). Both go in a task of their own: the action is done when they are on their way, and a slow push service
//! holds neither the outcome nor the requests of the other bots. The end of the turn of a conversation that called its owner less than `CALLED_QUIET` before is
//! told no more by the way the call went — the push "answer ready" after a call pushed, the line of the channels after a call that went to them (`calling`,
//! `called_lately`): one notification for one "done"; a call that went to the app alone quiets neither. Where it goes is looked at when it is decided (`routed`):
//! an app connected to the hub (it hears the call by the frame `bot_request`, hub.rs `apps`), a device subscribed with the switch on, a channel of the conversation
//! its line goes to now (switched on; "only when I am away" — while the owner is away, the core asked) — the ledger keeps which (`via`: `app`, `push`, `channel`,
//! in its data). Nobody to notify — none of them —: refused `no_route` before anything is done (not counted in the limits of a day). The owner's switch of the kind
//! in the bot's record (`requests_allowed`, bots.rs) is looked at with every request: off — refused `off`, whatever wrote it.
//!
//! **Open a conversation** (`thread_open`): decided here by its switch, its data and its limits (botthreads.rs `decide`), and done in a task of its own
//! (`opening`): the core makes a session, and no read waits for it. Its outcome `done` carries the new conversation (`data: {thread, title}`) and goes back once
//! the settings that name it are written; a restart in the middle of it finds the conversation by the bot's record (botthreads.rs `resolve`) or says `unsure` —
//! never a second one.
//!
//! The app reads the ledger of a bot: `GET /agents/api/bots/{id}/requests` (`list`) — and with it the limits of the bot's requests and what is used of each
//! (`limits_of`), counted by the very functions that decide (`notify_used`, botthreads.rs `used`, `hour_used`); a count that fails shows no limits.
//!
//! **The apps hear of it**. Each time a row of the ledger comes in or changes what the owner sees of it — decided (done, or refused by any word), done (`acted_at`,
//! what the host says back), its open of a conversation over (opened, or refused in `opening`), marked `interrupted` — the hub's frame `bot_request` carries the
//! row as the app reads the ledger (`told`, `Row::public`): the app hears of a call and of every outcome without reading the journals of the conversations. A
//! request done at once (`notify`, the jobs) is one frame: it is decided and done in one step. An outcome given to the workspace again, the workspace's answer
//! alone (`answered_at`, `answer`), a refusal with no row (the ledger full for the hour) say nothing. The features name `bot_request_events` only with
//! `bot_requests` (api.rs). What an app missed — its socket to the hub away, or a snapshot marked `lagged` in place of the frames it fell behind on (hub.rs
//! `client`) — it reads back from the time of the last frame it heard: `GET /agents/api/bots/requests?since=<ms>` (`changed`).
use crate::bots::Bot;
use crate::{ApiError, App};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// The kinds of request the host knows (the switch of each: bots.rs `RequestsAllowed`): to notify the owner; to set or change a
/// job of the bot's own, to cancel one (botjobs.rs); to open a conversation (botthreads.rs).
pub const KINDS: [&str; 4] = ["notify", crate::botjobs::SET, crate::botjobs::CANCEL, crate::botthreads::OPEN];
/// A notification is one line of at most so many characters (agentd's `NOTIFY_MAX`).
pub const TEXT_MAX: usize = 300;
/// The limits: notifications of a bot and of a workspace in a day; requests of any kind of a workspace in an hour.
pub const NOTIFY_BOT_DAY: i64 = 10;
pub const NOTIFY_WORKSPACE_DAY: i64 = 30;
pub const ALL_WORKSPACE_HOUR: i64 = 60;
const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// Of one read at most so many bots are looked at, of a bot so many requests (agentd gives 64 and 10); the answer within so much.
const BOTS_MAX: usize = 64;
const PER_BOT_MAX: usize = 10;
const ANSWER_MAX: usize = 512 * 1024;
/// The data of a request, written out, is at most this (agentd's `DATA_MAX`): a job's text of 2000 characters of any script.
const DATA_MAX: usize = 16 * 1024;
/// The largest integer a client's JSON keeps exactly (2^53 − 1).
const SAFE_MAX: i64 = 9_007_199_254_740_991;
/// The ledger keeps an answered request so long (ms), a refusal so long; a row whose outcome has not gone back is closed
/// (`gone`) after so long — its adapter drops the request after a day (agentd `EXPIRE_MS`); the app is shown the last
/// `LIST_MAX` of a bot.
const KEEP_MS: i64 = 30 * DAY_MS;
const REFUSED_KEEP_MS: i64 = 2 * DAY_MS;
const OWED_MS: i64 = 2 * DAY_MS;
const LIST_MAX: usize = 50;
/// The rows changed since a moment (`changed`) the app is given at most.
const SINCE_MAX: usize = 200;
/// The ledger takes at most so many rows of a workspace in an hour (twice its requests' limit): a request past them is
/// refused `limit` (`workspace_hour`) with no row.
pub const ROWS_WORKSPACE_HOUR: i64 = 2 * ALL_WORKSPACE_HOUR;
/// The ledger is swept (`sweep`) by the base look of the hub, no oftener than this.
const SWEEP_EVERY: Duration = Duration::from_secs(600);
/// A workspace's requests are read no sooner than this after its last read began, and no sooner than its pause: a read that
/// brings no request done sooner than two pauses after the one before doubles it, up to `PAUSE_MAX`; one after a quiet time,
/// or one with a request done, sets it back.
#[cfg(not(test))]
const READ_GAP: Duration = Duration::from_secs(2);
#[cfg(test)]
const READ_GAP: Duration = Duration::from_millis(100);
const PAUSE_MAX: Duration = Duration::from_secs(300);
/// A read that says `more` is followed at once so many times in a row at most (counting the first): the rest waits for the
/// base look of the hub.
const MORE_MAX: u32 = 3;
/// A conversation that called its owner so long before its turn ended: the end of that turn is told no more (`called_lately`).
const CALLED_QUIET: Duration = Duration::from_secs(60);
/// A core that does not pass the route (a core of before): the workspace is not read for so long.
const UNPASSED_FOR: Duration = Duration::from_secs(600);
/// agentd's words for a request it does not have (its botrequests.rs `NO_REQUEST`).
const NO_REQUEST: crate::i18n::Text = text!("no such request");

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// A request as the ledger keeps it (`answer`: how the adapter took the outcome — `taken`, or `gone`: it has no such request).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub bot: String, pub epoch: String, pub n: i64, pub workspace: String, pub kind: String, pub chat: String, pub data: Value,
    pub state: String, pub reason: Option<String>, pub limit: Option<String>,
    pub asked_at: Option<i64>, pub decided_at: i64, pub acted_at: Option<i64>, pub answered_at: Option<i64>, pub answer: Option<String>, pub interrupted: bool,
}

impl Row {
    /// What the app is shown of it: the fields of agentd's tool answer and event (`request`, `kind`, `state`, `reason`, `limit`,
    /// `epoch`), what was asked, and its times; of a call done, where it went (`via`). The hub's frame `bot_request` carries it the same
    /// (`told`).
    fn public(&self) -> Value {
        let mut v = json!({ "request": self.n, "epoch": self.epoch, "kind": self.kind, "chat": self.chat, "text": self.data.get("text").cloned().unwrap_or(Value::Null), "state": self.state,
            "asked_at": self.asked_at, "decided_at": self.decided_at, "acted_at": self.acted_at, "answered_at": self.answered_at, "answer": self.answer });
        if let Some(r) = &self.reason { v["reason"] = json!(r); }
        if let Some(l) = &self.limit { v["limit"] = json!(l); }
        if self.interrupted { v["interrupted"] = json!(true); }
        // a request of the jobs: the job it names, its name, and what the host said back (botjobs.rs `act`); a request to open a
        // conversation: its title, note and item, and the conversation opened (`host`: `{thread, title}`, botthreads.rs)
        // … a call done: where it went when it was decided (`routed`)
        for k in ["job", "name", "host", "title", "note", "item", "via"] { if let Some(x) = self.data.get(k).filter(|x| !x.is_null()) { v[k] = x.clone(); } }
        v
    }
}

/// A request by (bot, epoch, number, the time it was asked as the workspace gives it — `AT_NONE` without one): a number the ledger has
/// with another time is another request (a workspace back from a copy of before gives numbers of before again) — decided by the same
/// limits, and done.
type Key = (String, String, i64, i64);
/// The time of a request the workspace gives none of (or none of its shape), as the ledger keys it.
pub const AT_NONE: i64 = -1;

/// What the service knows of the reads of each workspace — the counter its last frame said, the counter its last read that went
/// was under, whether a read goes now, when the last began, the pause, until when the core is not asked — and the requests an
/// action of this process is under way for.
#[derive(Default)]
pub struct Requests {
    per: Mutex<HashMap<String, Ws>>,
    acting: Mutex<HashSet<Key>>,
    /// when the ledger was swept last (`sweep`)
    swept: Mutex<Option<Instant>>,
    /// the core does not pass the route of the requests (`core_said`): it is not asked again until then
    unpassed: Mutex<Option<Instant>>,
    /// the conversations that called their owner (workspace, conversation): when a call went by the way of each end of a turn — the
    /// push, the line of the channels (`End`) —, until that end has kept quiet for it (`calling`, `called_lately`)
    called: Mutex<HashMap<(String, String), [Option<Instant>; 2]>>,
    /// tests: the notifications done (bot, number, text)
    #[cfg(test)]
    sent: Mutex<Vec<(String, i64, String)>>,
}
/// `more` — the last read said there is more, and was not followed (`MORE_MAX`): the base look reads the workspace again.
#[derive(Default)]
struct Ws { seen: u64, read: u64, busy: bool, last: Option<Instant>, pause: Duration, more: bool }

/// A snapshot frame of workspace `ws` was taken in (hub.rs `take_in`): `requests_v` — its adapter's counter of the requests; one
/// that moved has the workspace's requests read (`pump`, one at a time a workspace). None — an adapter of before.
pub fn frame(app: &Arc<App>, ws: &str, requests_v: Option<u64>) {
    let Some(v) = requests_v else { return };
    if !crate::bots::valid_workspace(ws) { return }
    {
        let mut g = app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner());
        let w = g.entry(ws.to_string()).or_default();
        if w.seen == v { return }
        w.seen = v;
        if w.busy || unpassed_now(app) { return }
        w.busy = true;
    }
    let (app, ws) = (app.clone(), ws.to_string());
    tokio::spawn(async move { pump(&app, &ws).await; });
}

/// The hub's base look found these workspaces running (hub.rs, every 30 s): one whose last read did not go, or whose ledger has
/// an outcome that has not gone back (the workspace stopped before it went), is read again — the requests still unanswered there
/// get their outcomes from the ledger.
pub fn on_running(app: &Arc<App>, running: &[String]) {
    let now = Instant::now();
    // (the ledger's sweep first, now and then: a row closed by it is owed nothing)
    let sweep_due = { let mut s = app.bots.requests.swept.lock().unwrap_or_else(|p| p.into_inner()); let due = s.is_none_or(|t| now >= t + SWEEP_EVERY); if due { *s = Some(now); } due };
    if sweep_due { sweep(app, now_ms()); }
    let owed: HashSet<String> = app.store.req_owed().unwrap_or_default().into_iter().collect();
    let due: Vec<String> = {
        let mut g = app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner());
        running.iter().filter(|ws| {
            let behind = g.get(ws.as_str()).is_some_and(|w| w.seen != w.read || w.more);
            if !behind && !owed.contains(ws.as_str()) { return false }
            let w = g.entry(ws.to_string()).or_default();
            if w.busy || unpassed_now(app) { return false }
            w.busy = true;
            true
        }).cloned().collect()
    };
    for ws in due { let app = app.clone(); tokio::spawn(async move { pump(&app, &ws).await; }); }
}

/// The reads of workspace `ws`, one after another, each no sooner than `READ_GAP` (and the pause) after the one before, while its
/// counter moves meanwhile or a read says there is more — `MORE_MAX` reads in a row at most for that. A read that fails ends it
/// (the base look tries again); a core that does not pass the route: no workspace is read for `UNPASSED_FOR` (`core_said`).
async fn pump(app: &Arc<App>, ws: &str) {
    let mut reads = 0u32;
    loop {
        let gap = app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner()).get(ws).map(|w| w.pause.max(READ_GAP)).unwrap_or(READ_GAP);
        let after = app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner()).get(ws).and_then(|w| w.last.map(|t| t + gap));
        if let Some(t) = after { tokio::time::sleep_until(t).await; }
        // (`soon` — this read comes sooner than two pauses after the one before: the counter moves now)
        let (want, soon) = {
            let mut g = app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner());
            let Some(w) = g.get_mut(ws) else { return };
            let now = Instant::now();
            let soon = w.last.is_some_and(|t| now < t + gap * 2);
            w.last = Some(now);
            (w.seen, soon)
        };
        reads += 1;
        let (went, unpassed, acted, more) = match crate::botitems::ask(app, reqwest::Method::GET, &format!("/projects/{ws}/bots/requests"), None, ANSWER_MAX).await {
            Ok(v) => { let (acted, more) = take(app, ws, &v).await; (true, false, acted, more) }
            Err((_, why)) if crate::botitems::core_knows_not(&why) => (false, true, 0, false),
            Err((_, why)) => { tracing::info!("the requests of the bots of {ws} were not read: {why}"); (false, false, 0, false) }
        };
        if went || unpassed { core_said(app, went); }
        let mut g = app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner());
        let Some(w) = g.get_mut(ws) else { return };
        // (a read that brings a request done, or comes after a quiet time, sets the pause back; one that brings none — refusals
        // alone included — sooner than two pauses after the one before doubles it)
        if went { w.read = want; w.more = more; w.pause = if acted > 0 || !soon { Duration::ZERO } else { (w.pause * 2).max(READ_GAP).min(PAUSE_MAX) }; }
        if went && (w.seen != want || (more && reads < MORE_MAX)) { continue }
        w.busy = false;
        return;
    }
}

/// The core's word on the route of the requests, from a read (`pump`): `passes` — the read went; else the core does not pass
/// the route (a core of before) — it is not asked again for `UNPASSED_FOR`, and meanwhile the bots' settings files carry no
/// `requests` (bots.rs `settings_file_with`: the bot has no tool of a request) and the features do not name `bot_requests`
/// (api.rs). A change is said once in the log; the hub's look writes the files anew by it (bots.rs `prices_hash`: the form of
/// the file).
pub(crate) fn core_said(app: &App, passes: bool) {
    let mut g = app.bots.requests.unpassed.lock().unwrap_or_else(|p| p.into_inner());
    match (passes, g.is_some()) {
        (true, true) => { *g = None; tracing::info!("the platform's core lets the bots' requests through: the files of the bots' settings will be rewritten with them"); }
        (true, false) => {}
        (false, was) => { *g = Some(Instant::now() + UNPASSED_FOR); if !was { tracing::warn!("the platform's core does not let the bots' requests through (route …/bots/requests): the bots will have no tool “notify the owner” — update the platform"); } }
    }
}
/// Whether a read of workspace `ws` is under way (`pump`) — for the tests of other modules: once it is over, what it could give has gone.
#[cfg(test)]
pub(crate) fn reading(app: &App, ws: &str) -> bool { app.bots.requests.per.lock().unwrap_or_else(|p| p.into_inner()).get(ws).is_some_and(|w| w.busy) }
/// Whether the core passes the route of the requests, as far as the service knows (a core not asked yet does).
pub(crate) fn core_passes(app: &App) -> bool { app.bots.requests.unpassed.lock().unwrap_or_else(|p| p.into_inner()).is_none() }
/// The core is not to be asked now (`core_said`).
fn unpassed_now(app: &App) -> bool { app.bots.requests.unpassed.lock().unwrap_or_else(|p| p.into_inner()).is_some_and(|t| Instant::now() < t) }

/// A read of workspace `ws` (`{v, at, bots: [{bot, requests: [{n, epoch, kind, chat, data, at}]}], more?}`): each request of a
/// bot of this workspace by the service's records, by its number and epoch, handled (`handle`) — a bot once (one named again is
/// passed over), `PER_BOT_MAX` of its requests. After a whole read (no `more`), a record of the workspace whose outcome has not
/// gone back and which the read no longer lists is closed (`gone`). How many requests new to the ledger were done, and whether
/// there is more.
async fn take(app: &Arc<App>, ws: &str, v: &Value) -> (usize, bool) {
    let ours: HashMap<String, Bot> = crate::bots::all(app).into_iter().filter(|b| b.workspace == ws).map(|b| (b.id.clone(), b)).collect();
    let more = v.get("more").and_then(|m| m.as_bool()) == Some(true);
    let (mut acted, mut listed, mut named) = (0usize, HashSet::new(), HashSet::new());
    for b in v.get("bots").and_then(|b| b.as_array()).map(|a| a.as_slice()).unwrap_or(&[]).iter().take(BOTS_MAX) {
        let Some(bot) = b.get("bot").and_then(|i| i.as_str()).and_then(|i| ours.get(i)) else { continue };
        if !named.insert(bot.id.clone()) { continue }
        for r in b.get("requests").and_then(|r| r.as_array()).map(|a| a.as_slice()).unwrap_or(&[]).iter().take(PER_BOT_MAX) {
            let Some((epoch, n, at)) = number_of(r) else { continue };
            let key = (bot.id.clone(), epoch, n, at);
            listed.insert(key.clone());
            if handle(app, ws, bot, r, key).await { acted += 1; }
        }
    }
    if !more {
        let now = now_ms();
        for row in app.store.req_rows("workspace = ?1 AND answered_at IS NULL", &[&ws]).unwrap_or_default() {
            let k = (row.bot.clone(), row.epoch.clone(), row.n, row.asked_at.unwrap_or(AT_NONE));
            if listed.contains(&k) || app.bots.requests.acting.lock().unwrap_or_else(|p| p.into_inner()).contains(&k) { continue }
            let _ = app.store.req_exec("UPDATE bot_requests SET answered_at = ?5, answer = 'gone' WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4 AND answered_at IS NULL", &[&k.0, &k.1, &k.2, &k.3, &now]);
        }
    }
    (acted, more)
}

/// The number and the epoch of a request as the workspace gives them: a number from 1 to 2^53 − 1, an epoch of Latin letters
/// and digits; else it is not taken at all — there is nothing to answer it by. With them, the time it was asked (`at`, ms; 0 to
/// 2^53 − 1, else `AT_NONE`): the ledger knows a request by all four (`Key`).
fn number_of(r: &Value) -> Option<(String, i64, i64)> {
    let n = r.get("n")?.as_i64().filter(|n| (1..=SAFE_MAX).contains(n))?;
    let e = r.get("epoch")?.as_str().filter(|e| (1..=64).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()))?;
    Some((e.to_string(), n, asked_at_of(r).unwrap_or(AT_NONE)))
}
/// The time a request was asked, as the workspace gives it: ms, from 0 to 2^53 − 1.
fn asked_at_of(r: &Value) -> Option<i64> { r.get("at").and_then(|a| a.as_i64()).filter(|a| (0..=SAFE_MAX).contains(a)) }

/// A short word of the platform's own: lowercase letters and `_`.
fn word(w: &str) -> bool { (1..=24).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') }

/// One request of a read: new to the ledger — decided (`decide`), the decision written, done, and its outcome given back; one
/// the ledger has — not done again, its outcome of before given back (one decided by a process that went down before it was
/// done: `interrupted`, not done either). The ledger full for the hour (`ROWS_WORKSPACE_HOUR`): refused `limit` with no row.
/// Whether it was new and done.
async fn handle(app: &Arc<App>, ws: &str, bot: &Bot, r: &Value, key: Key) -> bool {
    let acting = |k: &Key| app.bots.requests.acting.lock().unwrap_or_else(|p| p.into_inner()).contains(k);
    if acting(&key) { return false }
    let found = app.store.req_rows("bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3]).map(|v| v.into_iter().next());
    let (row, fresh) = match found {
        Ok(Some(mut row)) => {
            if row.state == "done" && row.acted_at.is_none() && !row.interrupted {
                // an open of a conversation this process did not finish (botthreads.rs `resolve`): the conversation the bot's record has
                // of it is its outcome, once the settings that name it are written — till then it waits; none — not opened, nor again
                if row.kind == crate::botthreads::OPEN { if let Some(d) = crate::botthreads::resolve(app, bot, &row).await {
                    if !d.written { return false }
                    let thread = d.host["thread"].as_str().unwrap_or("").to_string();
                    row.data["host"] = d.host;
                    let at = now_ms();
                    if app.store.req_exec("UPDATE bot_requests SET acted_at = ?5, data = ?6 WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3, &at, &row.data.to_string()]).is_ok() { row.acted_at = Some(at); }
                    told(app, &key);
                    deliver(app, &row).await;
                    crate::botthreads::first_of(app, &bot.id, &thread).await;
                    return false
                } }
                row.interrupted = true;
                let _ = app.store.req_exec("UPDATE bot_requests SET interrupted = 1 WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3]);
                told(app, &key);
                tracing::warn!("request {} of bot {}: the decision is recorded, but its doing was cut off by a restart — it is not done a second time", key.2, key.0);
            }
            (row, false)
        }
        Ok(None) => {
            let now = now_ms();
            if hour_used(app, ws, now).unwrap_or(i64::MAX) >= ROWS_WORKSPACE_HOUR {
                let mut row = decide(app, ws, bot, r, &key, now, None);
                (row.state, row.reason, row.limit, row.acted_at) = ("refused".into(), Some("limit".into()), Some("workspace_hour".into()), Some(now));
                deliver(app, &row).await;
                return false
            }
            // (a call whose line to the channels hangs on the owner's presence: the core's word on it, asked now — `routed`)
            let absent = if r.get("kind").and_then(|k| k.as_str()) == Some("notify") && crate::channels::bot_line_asks_away(app, ws, r.get("chat").and_then(|c| c.as_str()).unwrap_or("")) { Some(crate::channels::away(app).await) } else { None };
            let mut row = decide(app, ws, bot, r, &key, now, absent);
            app.bots.requests.acting.lock().unwrap_or_else(|p| p.into_inner()).insert(key.clone());
            let kept = app.store.req_insert(&row);
            // an open of a conversation is long — the core makes a session —: a task of its own does it and gives its outcome back
            // (`opening`), the request in `acting` till then; the reads of the other bots' requests and their outcomes do not wait
            if matches!(kept, Ok(true)) && row.state == "done" && row.kind == crate::botthreads::OPEN { told(app, &key); opening(app.clone(), bot.clone(), row, key); return true }
            if matches!(kept, Ok(true)) && row.state == "done" {
                // (what the host says back of what it did goes into the ledger with it: the same outcome given again says it again)
                if let Some(host) = act(app, bot, &row) { row.data["host"] = host; }
                let at = now_ms();
                if app.store.req_exec("UPDATE bot_requests SET acted_at = ?5, data = ?6 WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3, &at, &row.data.to_string()]).is_ok() { row.acted_at = Some(at); }
            }
            app.bots.requests.acting.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
            match kept {
                // (decided — and a request done at once, done: one frame of it)
                Ok(true) => { told(app, &key); let done = row.state == "done"; (row, done) }
                Ok(false) => return false,
                Err(e) => { tracing::warn!("request {} of bot {}: the decision was not recorded — it is not carried out: {e:#}", key.2, key.0); return false }
            }
        }
        Err(e) => { tracing::warn!("the ledger of the bots' requests does not read: {e:#}"); return false }
    };
    deliver(app, &row).await;
    fresh
}

/// The open of a conversation request `row` of bot `bot` asked for (botthreads.rs `open`, under the bot's lock), in a task of its own —
/// the request stays in `acting` until it is done. Refused there (a limit reached meanwhile, an adapter that does not know the first
/// turn, the core that made no session): the ledger says so — a refusal takes no place in the limits —, and the outcome goes back.
/// Opened: what the host says of it goes into the ledger; the outcome goes back once the settings that name the conversation are
/// written (else a later read gives it: `handle`), and its first turn is offered (botthreads.rs `first_of`: it waits for them too).
fn opening(app: Arc<App>, bot: Bot, mut row: Row, key: Key) {
    tokio::spawn(async move {
        let opened = crate::botthreads::open(&app, &bot.id, &row).await;
        let now = now_ms();
        let (tell, thread) = match opened {
            Err(crate::botjobs::No(reason, limit)) => {
                (row.state, row.reason, row.limit, row.acted_at) = ("refused".into(), Some(reason.to_string()), limit.map(str::to_string), Some(now));
                let _ = app.store.req_exec("UPDATE bot_requests SET state = 'refused', reason = ?5, lim = ?6, acted_at = ?7 WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3, &row.reason, &row.limit, &now]);
                (true, None)
            }
            Ok(d) => {
                let thread = d.host["thread"].as_str().map(str::to_string);
                row.data["host"] = d.host;
                if d.written { row.acted_at = Some(now); }
                let _ = app.store.req_exec("UPDATE bot_requests SET acted_at = ?5, data = ?6 WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3, &row.acted_at, &row.data.to_string()]);
                (d.written, thread)
            }
        };
        app.bots.requests.acting.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
        told(&app, &key);
        if tell { deliver(&app, &row).await; }
        if let Some(t) = thread { crate::botthreads::first_of(&app, &bot.id, &t).await; }
    });
}

/// The row of request `key` came into the ledger or changed what the owner sees of it (`handle`, `opening`): the apps get it as the
/// ledger has it now — read again, as `list` gives it (`Row::public`) — in the hub's frame `bot_request`. A row the ledger does not
/// have (it was not written) says nothing.
fn told(app: &App, key: &Key) {
    match app.store.req_rows("bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&key.0, &key.1, &key.2, &key.3]) {
        Ok(rows) => { if let Some(row) = rows.first() { app.hub.bot_request_changed(&row.bot, row.public()); } }
        Err(e) => tracing::info!("request {} of bot {}: its ledger row was not read again — the apps did not hear of it: {e:#}", key.2, key.0),
    }
}

/// The ledger's sweep (the hub's base look, `on_running`, no oftener than `SWEEP_EVERY`) at `now`: a row whose outcome has not
/// gone back for `OWED_MS` is closed (`gone`) — its adapter dropped the request after a day; a refusal leaves after
/// `REFUSED_KEEP_MS`, a request done after `KEEP_MS`, once its outcome has gone back.
fn sweep(app: &App, now: i64) {
    let _ = app.store.req_exec("UPDATE bot_requests SET answered_at = ?1, answer = 'gone' WHERE answered_at IS NULL AND decided_at < ?2", &[&now, &(now - OWED_MS)]);
    let _ = app.store.req_exec("DELETE FROM bot_requests WHERE answered_at IS NOT NULL AND ((state = 'refused' AND decided_at < ?1) OR decided_at < ?2)", &[&(now - REFUSED_KEEP_MS), &(now - KEEP_MS)]);
}

/// The host's decision on a request of bot `bot` (of workspace `ws`) at `now`: refused — `unknown_kind`, `invalid`, `off` (the
/// owner's switch of the kind in the bot's record), `no_route` (nobody to notify: `routed`), `limit` (`over_limit`) —, or done
/// (nothing done yet: `acted_at` none; a call — where it goes, `via`). `absent` — whether the owner is away, as the core said it just
/// before, when the line of a call to the channels hangs on it (channels.rs `bot_line_asks_away`); None — not asked.
fn decide(app: &App, ws: &str, bot: &Bot, r: &Value, (id, epoch, n, _): &Key, now: i64, absent: Option<bool>) -> Row {
    let kind = r.get("kind").and_then(|k| k.as_str()).filter(|k| word(k)).unwrap_or("").to_string();
    let chat = r.get("chat").and_then(|c| c.as_str()).filter(|c| crate::ids::plain_id(c) && (bot.chat_session.as_deref() == Some(*c) || bot.threads.iter().any(|t| t.session == *c))).unwrap_or("").to_string();
    let data = r.get("data").cloned().unwrap_or(Value::Null);
    let text = data.get("text").and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, TEXT_MAX)).filter(|t| !t.is_empty());
    let asked_at = asked_at_of(r);
    let mut row = Row { bot: id.clone(), epoch: epoch.clone(), n: *n, workspace: ws.to_string(), kind: kind.clone(), chat: chat.clone(), data: json!({}), state: "refused".into(), reason: None, limit: None, asked_at, decided_at: now, acted_at: Some(now), answered_at: None, answer: None, interrupted: false };
    let refused = |mut row: Row, reason: &str, limit: Option<&str>| { row.reason = Some(reason.to_string()); row.limit = limit.map(str::to_string); row };
    if !KINDS.contains(&kind.as_str()) { return refused(row, "unknown_kind", None) }
    // a request to open a conversation (botthreads.rs): the owner's switch, its data cleaned, the limits — looked at again under the
    // bot's lock when it is done; the ledger keeps what was asked (a refusal: its title and item)
    if kind == crate::botthreads::OPEN {
        if chat.is_empty() || !data.is_object() || data.to_string().len() > DATA_MAX { return refused(row, "invalid", None) }
        row.data = json!({ "title": data.get("title").and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, crate::bots::THREAD_TITLE_MAX)), "item": data.get("item").and_then(|j| j.as_i64()) });
        if !bot.requests_allowed.kind(&kind) { return refused(row, "off", None) }
        match crate::botthreads::decide(app, bot, &data, now) { Ok(d) => row.data = d, Err(crate::botjobs::No(reason, limit)) => return refused(row, reason, limit) }
        if let Some(limit) = over_limit(app, ws, id, &kind, now) { return refused(row, "limit", Some(limit)) }
        row.state = "done".into();
        row.acted_at = None;
        return row
    }
    // a request of the jobs (botjobs.rs): the owner's switch — to cancel one of its own the bot may always —, then the job's own
    // rules and limits; the ledger keeps what was asked, cleaned (a refusal: its job and name)
    if kind != "notify" {
        if chat.is_empty() || !data.is_object() || data.to_string().len() > DATA_MAX { return refused(row, "invalid", None) }
        row.data = json!({ "job": data.get("job").and_then(|j| j.as_i64()), "name": data.get("name").and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, crate::botjobs::NAME_MAX)) });
        if !bot.requests_allowed.kind(&kind) { return refused(row, "off", None) }
        match crate::botjobs::decide(app, bot, &kind, (&chat, asked_at.unwrap_or(now)), &data, now) { Ok(d) => row.data = d, Err(crate::botjobs::No(reason, limit)) => return refused(row, reason, limit) }
        if let Some(limit) = over_limit(app, ws, id, &kind, now) { return refused(row, "limit", Some(limit)) }
        row.state = "done".into();
        row.acted_at = None;
        return row
    }
    let Some(text) = text.filter(|_| !chat.is_empty() && data.is_object() && data.to_string().len() <= DATA_MAX) else { return refused(row, "invalid", None) };
    row.data = json!({ "text": text });
    if !bot.requests_allowed.kind(&kind) { return refused(row, "off", None) }
    let via = routed(app, ws, &chat, absent);
    if via.is_empty() { return refused(row, "no_route", None) }
    if let Some(limit) = over_limit(app, ws, id, &kind, now) { return refused(row, "limit", Some(limit)) }
    row.data["via"] = json!(via);
    row.state = "done".into();
    row.acted_at = None;
    row
}

/// The limit a request of kind `kind` of bot `bot` of workspace `ws` is over at `now`, by the ledger — the bot's and the
/// workspace's notifications done within a day, the workspace's requests of any kind within an hour —, by its word; None —
/// none. A ledger that does not count is over all of them.
fn over_limit(app: &App, ws: &str, bot: &str, kind: &str, now: i64) -> Option<&'static str> {
    if kind == "notify" { if let Some(l) = notify_over(app, ws, bot, now) { return Some(l) } }
    if hour_used(app, ws, now).unwrap_or(i64::MAX) >= ALL_WORKSPACE_HOUR { return Some("workspace_hour") }
    None
}

/// The requests of workspace `ws` the ledger has of the hour before `now`, of any kind, refusals too — as the limit of the hour counts them
/// (`over_limit`), the rows of the hour (`handle`) and the ledger shows them (`limits_of`); None — the count failed.
fn hour_used(app: &App, ws: &str, now: i64) -> Option<i64> { app.store.req_count("workspace = ?1 AND decided_at > ?2", &[&ws, &(now - HOUR_MS)]).ok() }

/// The limit of the notifications of bot `bot` of workspace `ws` at `now`, by its word (`bot_day`, `workspace_day`), None — within them
/// (`notify_used`). A ledger that does not count is over.
pub(crate) fn notify_over(app: &App, ws: &str, bot: &str, now: i64) -> Option<&'static str> {
    let (of_bot, of_workspace) = notify_used(app, ws, bot, now);
    if of_bot.unwrap_or(i64::MAX) >= NOTIFY_BOT_DAY { return Some("bot_day") }
    if of_workspace.unwrap_or(i64::MAX) >= NOTIFY_WORKSPACE_DAY { return Some("workspace_day") }
    None
}

/// The notifications of bot `bot` and of its workspace `ws` within the day before `now` — done by the ledger, and the lines of the results
/// of the jobs the bots set that went to the channels (botjobs.rs `channel_line`: each is a notification) —, as their limits count them
/// (`notify_over`) and the ledger shows them (`limits_of`): the bot's, the workspace's; None in place of a count that failed.
pub(crate) fn notify_used(app: &App, ws: &str, bot: &str, now: i64) -> (Option<i64>, Option<i64>) {
    let since = now - DAY_MS;
    let used = |by: &str, key: &str| -> Option<i64> {
        let done = app.store.req_count(&format!("{by} = ?1 AND kind = 'notify' AND state = 'done' AND decided_at > ?2"), &[&key, &since]).ok()?;
        Some(done.saturating_add(crate::botjobs::lines_counted(app, by, key, since)?))
    };
    (used("bot", bot), used("workspace", ws))
}

/// The limits of the requests of bot `b` with what is used of each at `now`, counted by the very functions that decide (`notify_used`,
/// botthreads.rs `used`, `hour_used`) in the same sliding windows — the day, the hour before `now` —: a number the ledger shows and a
/// refusal `limit` do not disagree. `thread_open.threads` — the conversations open next to the common chat, the owner's too (`THREADS_MAX`:
/// the first limit an open is refused by), `thread_open.bot_open` — those of them the bot opened; both with the places the opens of its
/// requests under way hold. None — a count failed: no limits rather than noughts. The limits of the jobs stay in the list of the jobs
/// (botjobs.rs `left`, `limits`).
fn limits_of(app: &App, b: &Bot, now: i64) -> Option<Value> {
    use crate::botthreads::{BOT_DAY, BOT_OPEN_MAX, WORKSPACE_DAY};
    use crate::bots::THREADS_MAX;
    let lim = |max: i64, used: i64| json!({ "max": max, "used": used });
    let (bot_day, workspace_day) = notify_used(app, &b.workspace, &b.id, now);
    let t = crate::botthreads::used(app, b, now);
    Some(json!({
        "notify": { "bot_day": lim(NOTIFY_BOT_DAY, bot_day?), "workspace_day": lim(NOTIFY_WORKSPACE_DAY, workspace_day?) },
        "thread_open": { "threads": lim(THREADS_MAX as i64, t.threads as i64), "bot_open": lim(BOT_OPEN_MAX as i64, t.bot_open as i64), "bot_day": lim(BOT_DAY, t.bot_day?), "workspace_day": lim(WORKSPACE_DAY, t.workspace_day?) },
        "workspace_hour": lim(ALL_WORKSPACE_HOUR, hour_used(app, &b.workspace, now)?),
    }))
}

/// Where a notification of conversation `chat` of workspace `ws` goes now, each way by its word: `app` — an app is connected to the hub
/// (hub.rs `apps`, its own count) and hears the call by the frame `bot_request`; `push` — a device subscribed to the pushes with the
/// owner's switch `bot_notify` on; `channel` — the line of the call goes to a channel now, by the rule it is sent by (channels.rs
/// `bot_line_goes`, `fan_out`): a channel bound to the conversation and switched on, a binding "only when I am away" only while the
/// owner is away (`absent`) — a channel switched off is no way. None — nobody to notify (`no_route`).
fn routed(app: &App, ws: &str, chat: &str, absent: Option<bool>) -> Vec<&'static str> {
    let mut via = Vec::new();
    if app.hub.apps() > 0 { via.push("app"); }
    if crate::push::prefs(&app.store).bot_notify && !crate::push::subs(&app.store).is_empty() { via.push("push"); }
    if crate::channels::bot_line_goes(app, ws, chat, absent) { via.push("channel"); }
    via
}

/// Who tells the owner of the end of a turn: the push "answer ready" (push.rs), the line of the channels
/// (channels.rs).
#[derive(Clone, Copy)]
pub(crate) enum End { Push = 0, Line = 1 }

/// Conversation `chat` of workspace `ws` calls its owner now (`act`), by the ways `via` (`routed`): the end of its turn is told no more by
/// a way the call went — the push "answer ready" after a call pushed (`push`), the line of the channels after one that went to them
/// (`channel`) (`called_lately`). A call that went to the app alone quiets neither: the phone and the channels got nothing of it.
pub(crate) fn calling(app: &App, ws: &str, chat: &str, via: &[&str]) {
    let ways = [(End::Push, "push"), (End::Line, "channel")];
    if !ways.iter().any(|(_, w)| via.contains(w)) { return }
    let now = Instant::now();
    let mut g = app.bots.requests.called.lock().unwrap_or_else(|p| p.into_inner());
    let ends = g.entry((ws.to_string(), chat.to_string())).or_default();
    for (end, w) in ways { if via.contains(&w) { ends[end as usize] = Some(now); } }
}

/// Whether the end of the turn of conversation `chat` of workspace `ws` that has just come is told by `end` no more: the
/// conversation called its owner by that way less than `CALLED_QUIET` before (`calling`), and `end` has not kept quiet for that call
/// yet — one end of a turn for one call.
pub(crate) fn called_lately(app: &App, ws: &str, chat: &str, end: End) -> bool {
    let mut g = app.bots.requests.called.lock().unwrap_or_else(|p| p.into_inner());
    g.retain(|_, ends| { for e in ends.iter_mut() { if e.is_some_and(|at| at.elapsed() >= CALLED_QUIET) { *e = None; } } ends.iter().any(Option::is_some) });
    g.get_mut(&(ws.to_string(), chat.to_string())).and_then(|ends| ends[end as usize].take()).is_some()
}

/// What a request decided done does: `notify` — a line to the channels bound to the conversation that called, and a push, in a
/// task of their own: the action is done when they are on their way (a slow push service holds nothing of the reads). The end
/// of the turn that called is told no more by the ways the call went (`calling`, by its `via`). A request of the jobs: the job set, changed or cancelled (botjobs.rs
/// `act`) — and what the host says back of it, with the outcome.
fn act(app: &Arc<App>, bot: &Bot, row: &Row) -> Option<Value> {
    if row.kind != "notify" { return Some(crate::botjobs::act(app, bot, &row.kind, &row.data, now_ms())) }
    let text = row.data.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
    #[cfg(test)]
    app.bots.requests.sent.lock().unwrap().push((row.bot.clone(), row.n, text.clone()));
    let via: Vec<&str> = row.data.get("via").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|w| w.as_str()).collect()).unwrap_or_default();
    calling(app, &row.workspace, &row.chat, &via);
    crate::msgfirst::calls(app, bot, &row.chat, &format!("{}:{}:{}", row.bot, row.epoch, row.n), &text);
    let (app, bot, ws, chat, tag) = (app.clone(), bot.clone(), row.workspace.clone(), row.chat.clone(), format!("notify-{}-{}-{}", row.bot, row.epoch, row.n));
    tokio::spawn(async move {
        crate::channels::bot_notify(&app, &ws, &chat, &bot.name, &text).await;
        crate::push::bot_notify(&app, &bot, &ws, &chat, &tag, &text).await;
    });
    None
}

/// The outcome of a request goes back to its adapter — with `unsure: true` when the request was decided and the process went down
/// before it was done (`interrupted`): the owner may have got nothing. Taken — the record says so; the adapter has no such request (its
/// `NO_REQUEST`, or the bot is not there) — closed (`gone`), nothing is asked again; anything else — it waits for the next read.
async fn deliver(app: &App, row: &Row) {
    let mut body = json!({ "epoch": row.epoch, "state": row.state });
    if let Some(r) = &row.reason { body["reason"] = json!(r); }
    if let Some(l) = &row.limit { body["limit"] = json!(l); }
    // (decided, and the process went down before it was done: the host is not sure the owner got it)
    if row.interrupted { body["unsure"] = json!(true); }
    // … and what the host says of what it did (a job: its number, its first run and the owner's clock now — botjobs.rs)
    if let Some(h) = row.data.get("host") { body["data"] = h.clone(); }
    let path = format!("/projects/{}/bots/{}/requests/{}/outcome", row.workspace, row.bot, row.n);
    let answer = match crate::botitems::ask(app, reqwest::Method::POST, &path, Some(&body), 64 * 1024).await {
        Ok(_) => "taken",
        Err((409, why)) if NO_REQUEST.words.after(crate::botitems::adapters_words(why.now()), NO_REQUEST.key).is_some() => "gone",
        Err((404, why)) if why.en().starts_with("agentd: 404") => "gone",
        Err((_, why)) => { tracing::info!("request {} of bot {}: its outcome has not gone back to {} yet: {why}", row.n, row.bot, row.workspace); return }
    };
    let _ = app.store.req_exec("UPDATE bot_requests SET answered_at = ?5, answer = ?6 WHERE bot = ?1 AND epoch = ?2 AND n = ?3 AND asked_at = ?4", &[&row.bot, &row.epoch, &row.n, &row.asked_at.unwrap_or(AT_NONE), &now_ms(), &answer]);
}

/// `GET /agents/api/bots/{id}/requests`: the bot's last `LIST_MAX` requests in the ledger, the newest first (`Row::public`), and the
/// limits of its requests with what is used of them now (`limits`) — none when a count failed.
pub async fn list(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let b = crate::bots::one(&app, &id)?;
    let rows = app.store.req_rows(&format!("bot = ?1 ORDER BY decided_at DESC, n DESC LIMIT {LIST_MAX}"), &[&b.id])?;
    let mut out = json!({ "requests": rows.iter().map(Row::public).collect::<Vec<_>>() });
    if let Some(l) = limits_of(&app, &b, now_ms()) { out["limits"] = l; }
    Ok(Json(out))
}

/// `GET /agents/api/bots/requests?since=<ms>`: the rows of the ledger of all the owner's bots — of every workspace — that changed what
/// the owner sees since `since` (the service's time, ms): decided or done at `since` or later. The newest change first, `SINCE_MAX` at
/// most, each as the hub's frame `bot_request` carries it — `{bot, request}`, `request` as `list` gives it (`Row::public`) —; `now` — the
/// service's time of the answer. The app asks it once its socket to the hub is back and after a snapshot marked `lagged` (hub.rs
/// `client`), from the time of the last frame `bot_request` it heard (the later of the row's `decided_at` and `acted_at`): a call, an
/// outcome it missed meanwhile come so. A row of a bot the service has no record of is not given. No `since`, or not a time (an integer
/// from 0 to 2^53 − 1) — 400. The features say it with `bot_request_events` (api.rs).
pub async fn changed(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    let since = q.get("since").and_then(|s| s.parse::<i64>().ok()).filter(|s| (0..=SAFE_MAX).contains(s)).ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, said!("since must be the service's time in ms: an integer from 0").into()))?;
    let now = now_ms();
    let bots: Vec<String> = crate::bots::all(&app).into_iter().map(|b| b.id).collect();
    if bots.is_empty() { return Ok(Json(json!({ "requests": [], "now": now }))) }
    let marks = (2..bots.len() + 2).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ");
    let mut p: Vec<&dyn rusqlite::ToSql> = vec![&since];
    p.extend(bots.iter().map(|b| b as &dyn rusqlite::ToSql));
    let rows = app.store.req_rows(&format!("(decided_at >= ?1 OR acted_at >= ?1) AND bot IN ({marks}) ORDER BY max(decided_at, coalesce(acted_at, decided_at)) DESC, decided_at DESC, n DESC LIMIT {SINCE_MAX}"), &p)?;
    Ok(Json(json!({ "requests": rows.iter().map(|r| json!({ "bot": r.bot, "request": r.public() })).collect::<Vec<_>>(), "now": now })))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    const WS: &str = "orbit-api";
    const PILOT: &str = "a1b2c3d4e5f6";
    const OWL: &str = "b1b2c3d4e5f6";
    const LYNX: &str = "c1b2c3d4e5f6";
    const FOX: &str = "d1b2c3d4e5f6";
    const OTHER: &str = "e1b2c3d4e5f6";
    const EPOCH: &str = "k3x9";
    fn chat(bot: &str) -> String { format!("c0000000-0000-4000-8000-{}", &bot[..12]) }

    /// A fake core: the read of a workspace's requests answers `answer` (or refuses the route while `refuse`), the outcomes are
    /// kept and answered by `replies` (200 when it is empty); the owner is away while `away` (its presence, channels.rs `away`). One
    /// device is subscribed to the pushes, at a fake push service (`pushes`: what it got): a notification has somebody to go to.
    struct Rig { app: Arc<App>, dir: std::path::PathBuf, answer: Arc<Mutex<Value>>, refuse: Arc<std::sync::atomic::AtomicBool>, reads: Arc<Mutex<Vec<String>>>, posted: Arc<Mutex<Vec<(String, Value)>>>, replies: Arc<Mutex<VecDeque<(u16, Value)>>>, pushes: Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>>, away: Arc<std::sync::atomic::AtomicBool> }
    impl Rig {
        fn posted(&self) -> Vec<(String, Value)> { self.posted.lock().unwrap().clone() }
        fn reads(&self) -> usize { self.reads.lock().unwrap().len() }
    }
    async fn rig() -> Rig {
        use axum::extract::Path as P;
        let (answer, refuse, reads, posted, replies): (Arc<Mutex<Value>>, Arc<std::sync::atomic::AtomicBool>, Arc<Mutex<Vec<String>>>, Arc<Mutex<Vec<(String, Value)>>>, Arc<Mutex<VecDeque<(u16, Value)>>>) = Default::default();
        let (a, no, r, p, re) = (answer.clone(), refuse.clone(), reads.clone(), posted.clone(), replies.clone());
        let away = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let aw = away.clone();
        let router = axum::Router::new()
            .route("/api/agents", axum::routing::get(move || { let aw = aw.clone(); async move { Json(json!({ "away": aw.load(std::sync::atomic::Ordering::SeqCst) })) } }))
            .route("/api/projects/{p}/bots/requests", axum::routing::get(move |P(ws): P<String>| { let (a, no, r) = (a.clone(), no.clone(), r.clone()); async move {
                r.lock().unwrap().push(ws);
                if no.load(std::sync::atomic::Ordering::SeqCst) { return (axum::http::StatusCode::NOT_FOUND, Json(json!({ "error": "bot: not found — requests" }))) }
                (axum::http::StatusCode::OK, Json(a.lock().unwrap().clone()))
            } }))
            .route("/api/projects/{p}/bots/{id}/requests/{n}/outcome", axum::routing::post(move |P((_, id, n)): P<(String, String, String)>, Json(body): Json<Value>| { let (p, re) = (p.clone(), re.clone()); async move {
                p.lock().unwrap().push((format!("{id}/{n}"), body.clone()));
                match re.lock().unwrap().pop_front() { Some((code, v)) => (axum::http::StatusCode::from_u16(code).unwrap(), Json(v)), None => (axum::http::StatusCode::OK, Json(json!({ "n": n, "epoch": body["epoch"], "state": body["state"] }))) }
            } }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        let pushes: Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>> = Default::default();
        let base = crate::push::tests::mock_push(pushes.clone()).await;
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        let bot = |id: &str, ws: &str, name: &str| json!({ "id": id, "workspace": ws, "name": name, "slug": name.to_lowercase(), "chat_session": chat(id) });
        app.store.put_kv("bots", &json!([bot(PILOT, WS, "Pilot"), bot(OWL, WS, "Owl"), bot(LYNX, WS, "Lynx"), bot(FOX, WS, "Fox"), bot(OTHER, "other-ws", "Other")])).unwrap();
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "sessions": [], "ptys": [] }), json!({ "name": "other-ws", "status": "running", "sessions": [], "ptys": [] })]);
        Rig { app, dir, answer, refuse, reads, posted, replies, pushes, away }
    }
    fn req(n: i64, chat: &str, text: &str) -> Value { json!({ "n": n, "epoch": EPOCH, "kind": "notify", "chat": chat, "data": { "text": text }, "at": 1_795_000_000_000i64 }) }
    fn read_of(bots: &[(&str, Vec<Value>)]) -> Value { json!({ "v": 1, "at": 1_795_000_000_000i64, "bots": bots.iter().map(|(b, r)| json!({ "bot": b, "requests": r })).collect::<Vec<_>>() }) }
    fn snap(v: u64) -> String { json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": 3, "requests_v": v }).to_string() }
    fn sent(app: &App) -> Vec<(String, i64, String)> { app.bots.requests.sent.lock().unwrap().clone() }
    fn rows(app: &App, bot: &str) -> Vec<Row> { app.store.req_rows("bot = ?1 ORDER BY n, asked_at", &[&bot]).unwrap() }
    /// A restart of the service: what it keeps in memory of the reads and of the actions under way is gone.
    fn restarted(app: &App) { app.bots.requests.per.lock().unwrap().clear(); app.bots.requests.acting.lock().unwrap().clear(); }
    async fn eventually(what: &str, ok: impl Fn() -> bool) { for _ in 0..300 { if ok() { return } tokio::time::sleep(Duration::from_millis(10)).await; } panic!("not in 3 s: {what}"); }
    fn decided(app: &App, bot: &str, r: &Value, now: i64) -> Row { let b = crate::bots::one(app, bot).unwrap(); let (e, n, at) = number_of(r).unwrap(); decide(app, &b.workspace, &b, r, &(bot.to_string(), e, n, at), now, None) }
    /// A channel `id` of the owner's (a webhook), switched on or off: a call's line goes only to one switched on (channels.rs `fan_out`).
    fn a_channel(app: &App, id: &str, enabled: bool) {
        let mut all: Vec<Value> = app.store.get_kv("notify.channels").unwrap().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        all.retain(|c| c["id"] != id);
        all.push(serde_json::to_value(crate::channels::Channel { id: id.into(), kind: "webhook".into(), name: "webhook".into(), enabled, ..Default::default() }).unwrap());
        app.store.put_kv("notify.channels", &json!(all)).unwrap();
    }
    /// The hub's frames `bot_request` the apps got since the last look.
    pub(crate) fn heard(frames: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<Value> { let mut out = Vec::new(); while let Ok(v) = frames.try_recv() { if v["kind"] == "bot_request" { out.push(v); } } out }
    /// A row of the ledger as the app reads it, but for the workspace's answer (`answered_at`, `answer`): a frame does not wait for it, and
    /// the answer alone is not heard of.
    pub(crate) fn but_answer(v: &Value) -> Value { let mut v = v.clone(); if let Some(o) = v.as_object_mut() { o.remove("answered_at"); o.remove("answer"); } v }
    /// The row of request `n` of bot `bot` as the app reads the ledger (`list`); Null — none.
    pub(crate) async fn listed(app: &Arc<App>, bot: &str, n: i64) -> Value { let Json(l) = list(State(app.clone()), Path(bot.to_string())).await.unwrap(); l["requests"].as_array().unwrap().iter().find(|x| x["request"] == n).cloned().unwrap_or(Value::Null) }

    /// A request read is decided, written, done once and answered: the notification goes, its outcome goes back to the adapter,
    /// and the ledger says so. Read again — the adapter lists it once more (its outcome lost on the way), after a restart of the
    /// service too —: not done again, its outcome of before given back. Decided by a process that went down before it was done:
    /// not done again either, marked `interrupted`, its outcome given back as decided. The app reads the ledger.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_is_done_once_and_its_outcome_goes_back() {
        let r = rig().await;
        *r.answer.lock().unwrap() = read_of(&[(PILOT, vec![req(7, &chat(PILOT), "Done: the report is put together")])]);
        crate::hub::take_in(&r.app, WS, &snap(1), &mut None);
        eventually("the outcome", || r.posted().len() == 1).await;
        assert_eq!(r.posted()[0], (format!("{PILOT}/7"), json!({ "epoch": EPOCH, "state": "done" })));
        assert_eq!(sent(&r.app), [(PILOT.to_string(), 7, "Done: the report is put together".to_string())]);
        eventually("answered", || rows(&r.app, PILOT)[0].answered_at.is_some()).await;
        let row = rows(&r.app, PILOT).remove(0);
        assert!(row.acted_at.is_some() && row.answer.as_deref() == Some("taken") && !row.interrupted, "{row:?}");
        // listed again: its outcome of before, nothing done
        crate::hub::take_in(&r.app, WS, &snap(2), &mut None);
        eventually("the outcome again", || r.posted().len() == 2).await;
        // … after a restart of the service too
        restarted(&r.app);
        crate::hub::take_in(&r.app, WS, &snap(2), &mut None);
        eventually("the outcome after a restart", || r.posted().len() == 3).await;
        assert!(r.posted().iter().all(|p| *p == r.posted()[0]) && sent(&r.app).len() == 1, "{:?}", r.posted());
        // decided, and the process went down before it was done
        let mut cut = decided(&r.app, PILOT, &req(8, &chat(PILOT), "More"), now_ms());
        assert_eq!((cut.state.as_str(), cut.acted_at), ("done", None));
        cut.data = json!({ "text": "More" });
        r.app.store.req_insert(&cut).unwrap();
        restarted(&r.app);
        *r.answer.lock().unwrap() = read_of(&[(PILOT, vec![req(8, &chat(PILOT), "More")])]);
        crate::hub::take_in(&r.app, WS, &snap(3), &mut None);
        eventually("the outcome of the cut one", || r.posted().len() == 4).await;
        assert_eq!((r.posted()[3].clone(), sent(&r.app).len()), ((format!("{PILOT}/8"), json!({ "epoch": EPOCH, "state": "done", "unsure": true })), 1), "the host is not sure it was done");
        eventually("answered", || rows(&r.app, PILOT)[1].answered_at.is_some()).await;
        assert!(rows(&r.app, PILOT)[1].interrupted);
        // the app's view of the ledger
        let Json(l) = list(State(r.app.clone()), Path(PILOT.to_string())).await.unwrap();
        assert_eq!(l["requests"].as_array().unwrap().iter().map(|x| (x["request"].clone(), x["state"].clone(), x["text"].clone(), x.get("interrupted").cloned())).collect::<Vec<_>>(),
            [(json!(8), json!("done"), json!("More"), Some(json!(true))), (json!(7), json!("done"), json!("Done: the report is put together"), None)]);
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The limits hold of the bot and of the workspace: a bot's 11th notification within a day is refused (`bot_day`); the
    /// workspace's 31st of its bots together (`workspace_day`), though that bot has its own left; the 61st request of any kind of
    /// a workspace within an hour (`workspace_hour`). What was a day (an hour) ago is not counted.
    #[tokio::test]
    async fn the_limits_hold_of_the_bot_and_of_the_workspace() {
        let r = rig().await;
        let now = now_ms();
        let put = |row: Row| assert!(r.app.store.req_insert(&row).unwrap());
        // a notification decided now, kept as decided at `when`
        let at = |bot: &str, n: i64, when: i64| { let mut row = decided(&r.app, bot, &req(n, &chat(bot), "x"), now); assert_eq!(row.state, "done", "{bot} {n}"); row.decided_at = when; put(row); };
        // ten of Pilot a day ago: not counted
        for n in 1..=10 { at(PILOT, n, now - DAY_MS - 1); }
        for n in 11..=20 { at(PILOT, n, now - 2 * HOUR_MS); }
        let row = decided(&r.app, PILOT, &req(21, &chat(PILOT), "x"), now);
        assert_eq!((row.state.as_str(), row.reason.as_deref(), row.limit.as_deref()), ("refused", Some("limit"), Some("bot_day")));
        for (bot, base) in [(OWL, 100), (LYNX, 200)] { for n in base..base + 10 { at(bot, n, now - 2 * HOUR_MS); } }
        let row = decided(&r.app, FOX, &req(1, &chat(FOX), "x"), now);
        assert_eq!((row.state.as_str(), row.reason.as_deref(), row.limit.as_deref()), ("refused", Some("limit"), Some("workspace_day")));
        // the hour of another workspace: 60 requests of any kind
        let other = |n: i64, kind: &str| { let mut q = req(n, &chat(OTHER), "x"); q["kind"] = json!(kind); decided(&r.app, OTHER, &q, now) };
        for n in 1..=59 { put(other(n, "remind_me")); }
        let row = other(60, "notify");
        assert_eq!(row.state, "done");
        put(row);
        let row = other(61, "notify");
        assert_eq!((row.state.as_str(), row.reason.as_deref(), row.limit.as_deref()), ("refused", Some("limit"), Some("workspace_hour")));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A read speaks of the bots of its workspace alone: a request "of" a bot the service has in another workspace, of a bot it does
    /// not know, or without a number and an epoch of their shapes is not taken — no record, no outcome, nothing done.
    #[tokio::test]
    async fn a_request_of_a_bot_of_another_workspace_is_not_taken() {
        let r = rig().await;
        let mut bad = req(3, &chat(PILOT), "x");
        bad["epoch"] = json!("../x");
        let read = read_of(&[(OTHER, vec![req(1, &chat(OTHER), "foreign")]), ("f1b2c3d4e5f6", vec![req(2, &chat(PILOT), "Nobody")]), (PILOT, vec![bad, json!({ "n": -1, "epoch": EPOCH }), json!({ "n": 1u64 << 53, "epoch": EPOCH }), json!("x")])]);
        assert_eq!(take(&r.app, WS, &read).await, (0, false));
        assert_eq!((rows(&r.app, OTHER).len(), rows(&r.app, PILOT).len(), r.posted().len(), sent(&r.app).len()), (0, 0, 0, 0));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// Every word of a request is checked: an unknown kind (an adapter newer than the service) is refused `unknown_kind`; a
    /// conversation that is not the bot's, no text, data that is not an object or is too large — `invalid`; the text comes one
    /// line without control or invisible characters, cut at 300. The owner's switch off: `off`, whatever wrote the request.
    #[tokio::test]
    async fn what_is_read_is_checked_and_the_owners_switch_off_refuses() {
        let r = rig().await;
        let now = now_ms();
        let why = |q: Value| { let row = decided(&r.app, PILOT, &q, now); (row.state, row.reason) };
        let mut q = req(1, &chat(PILOT), "x");
        q["kind"] = json!("open_conversation");
        assert_eq!(why(q.clone()), ("refused".into(), Some("unknown_kind".into())));
        q["kind"] = json!("NOTIFY!");
        assert_eq!(why(q), ("refused".into(), Some("unknown_kind".into())));
        for q in [req(1, &chat(OWL), "x"), req(1, "../x", "x"), req(1, &chat(PILOT), " \u{200B}\n "), json!({ "n": 1, "epoch": EPOCH, "kind": "notify", "chat": chat(PILOT), "data": "x" }), json!({ "n": 1, "epoch": EPOCH, "kind": "notify", "chat": chat(PILOT), "data": { "text": "x", "pad": "y".repeat(DATA_MAX) } })] {
            assert_eq!(why(q.clone()), ("refused".into(), Some("invalid".into())), "{q}");
        }
        let row = decided(&r.app, PILOT, &req(1, &chat(PILOT), &format!("Ready\u{202e}\n\u{7}{}", "ü".repeat(400))), now);
        let text = row.data["text"].as_str().unwrap();
        assert!(row.state == "done" && text.starts_with("Ready ü") && text.chars().count() == TEXT_MAX && !text.chars().any(|c| c.is_control() || c == '\u{202E}'), "{text}");
        // the owner's switch off
        let mut all = r.app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "notify": false });
        r.app.store.put_kv("bots", &all).unwrap();
        assert_eq!(why(req(2, &chat(PILOT), "x")), ("refused".into(), Some("off".into())));
        // … through a read: refused, nothing done, the outcome goes back
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![req(3, &chat(PILOT), "x")])])).await, (0, false));
        assert_eq!((r.posted(), sent(&r.app).len()), (vec![(format!("{PILOT}/3"), json!({ "epoch": EPOCH, "state": "refused", "reason": "off" }))], 0));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A workspace stopped before the outcome went: it waits — the record says nothing went back — and goes when the hub's base
    /// look finds the workspace running. The adapter says it has no such request: the record is closed, and nothing is asked
    /// again; so is one a whole read no longer lists.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_outcome_waits_for_the_workspace_and_a_request_gone_is_closed() {
        let r = rig().await;
        r.replies.lock().unwrap().push_back((502, json!({ "error": "agentd does not answer" })));
        *r.answer.lock().unwrap() = read_of(&[(PILOT, vec![req(7, &chat(PILOT), "Ready")])]);
        crate::hub::take_in(&r.app, WS, &snap(1), &mut None);
        eventually("the first try", || r.posted().len() == 1).await;
        tokio::time::sleep(READ_GAP).await;
        assert_eq!((rows(&r.app, PILOT)[0].answered_at, sent(&r.app).len()), (None, 1));
        crate::hub::take_in(&r.app, WS, &snap(1), &mut None);
        on_running(&r.app, &["other-ws".to_string()]);
        tokio::time::sleep(READ_GAP * 2).await;
        assert_eq!(r.posted().len(), 1, "no move, another workspace: nothing");
        on_running(&r.app, &[WS.to_string()]);
        eventually("the outcome at the base look", || rows(&r.app, PILOT)[0].answered_at.is_some()).await;
        assert_eq!((r.posted().len(), sent(&r.app).len(), rows(&r.app, PILOT)[0].answer.as_deref()), (2, 1, Some("taken")));
        // the adapter has no such request: closed
        r.replies.lock().unwrap().push_back((409, json!({ "error": "agentd: 409 — no such request: no. 8 — nothing was changed" })));
        *r.answer.lock().unwrap() = read_of(&[(PILOT, vec![req(8, &chat(PILOT), "More")])]);
        crate::hub::take_in(&r.app, WS, &snap(2), &mut None);
        eventually("closed", || rows(&r.app, PILOT).get(1).is_some_and(|x| x.answered_at.is_some())).await;
        assert_eq!(rows(&r.app, PILOT)[1].answer.as_deref(), Some("gone"));
        // a record a whole read no longer lists: closed
        r.replies.lock().unwrap().push_back((502, json!({ "error": "agentd does not answer" })));
        *r.answer.lock().unwrap() = read_of(&[(PILOT, vec![req(9, &chat(PILOT), "And more")])]);
        crate::hub::take_in(&r.app, WS, &snap(3), &mut None);
        eventually("tried", || r.posted().len() == 4).await;
        *r.answer.lock().unwrap() = read_of(&[]);
        crate::hub::take_in(&r.app, WS, &snap(4), &mut None);
        eventually("closed when no longer listed", || rows(&r.app, PILOT).get(2).is_some_and(|x| x.answer.as_deref() == Some("gone"))).await;
        let reads = r.reads();
        on_running(&r.app, &[WS.to_string()]);
        tokio::time::sleep(READ_GAP * 3).await;
        assert_eq!(r.reads(), reads, "nothing owed: nothing read");
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// An adapter of before says no counter: nothing is read. A core of before does not pass the route: it is asked once, and not
    /// again and again as the counter moves; the service knows it (`core_passes`). Its time over, the base look asks again: the
    /// core passes it now, and the service knows that too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adapter_and_a_core_of_before() {
        let r = rig().await;
        crate::hub::take_in(&r.app, WS, &json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": 3 }).to_string(), &mut None);
        tokio::time::sleep(READ_GAP * 2).await;
        assert_eq!(r.reads(), 0);
        r.refuse.store(true, std::sync::atomic::Ordering::SeqCst);
        crate::hub::take_in(&r.app, WS, &snap(1), &mut None);
        eventually("one read", || r.reads() == 1).await;
        for v in 2..6 { crate::hub::take_in(&r.app, WS, &snap(v), &mut None); tokio::time::sleep(READ_GAP).await; }
        on_running(&r.app, &[WS.to_string()]);
        tokio::time::sleep(READ_GAP * 2).await;
        assert_eq!((r.reads(), core_passes(&r.app)), (1, false));
        r.refuse.store(false, std::sync::atomic::Ordering::SeqCst);
        *r.app.bots.requests.unpassed.lock().unwrap() = Some(Instant::now());
        on_running(&r.app, &[WS.to_string()]);
        eventually("asked again", || r.reads() == 2).await;
        eventually("it passes", || core_passes(&r.app)).await;
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A workspace cannot make the host keep or do more than the limits allow: a bot named again in one read is passed over,
    /// ten requests of a bot are taken; the ledger takes `ROWS_WORKSPACE_HOUR` rows of a workspace in an hour — a request past
    /// them is refused `limit` (`workspace_hour`) with no row; a read that says `more` in every answer is followed `MORE_MAX`
    /// times a frame at most, then by the base look.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_ledger_and_the_reads_stay_within_the_limits_whatever_the_workspace_writes() {
        let r = rig().await;
        // each of the four bots of the workspace named 16 times with ten requests each: 64 names, as the reads allow
        let flood = |epoch: &str| {
            let bots: Vec<Value> = (0..64i64).map(|b| { let bot = [PILOT, OWL, LYNX, FOX][(b % 4) as usize]; json!({ "bot": bot, "requests": (0..10i64).map(|i| json!({ "n": 1 + b * 10 + i, "epoch": epoch, "kind": "zzz", "chat": chat(bot), "data": { "text": "x" }, "at": 1_795_000_000_000i64 })).collect::<Vec<_>>() }) }).collect();
            json!({ "v": 1, "at": 1_795_000_000_000i64, "bots": bots })
        };
        let all = || r.app.store.req_count("workspace = ?1", &[&WS]).unwrap();
        assert_eq!(take(&r.app, WS, &flood("e1")).await, (0, false));
        assert_eq!((all(), r.posted().len()), (40, 40), "each bot once, ten requests of it");
        for e in ["e2", "e3", "e4"] { take(&r.app, WS, &flood(e)).await; }
        assert_eq!((all(), r.posted().len()), (ROWS_WORKSPACE_HOUR, 160));
        assert!(r.posted()[120..].iter().all(|(_, b)| *b == json!({ "epoch": "e4", "state": "refused", "reason": "limit", "limit": "workspace_hour" })), "{:?}", &r.posted()[120..]);
        // `more` in every answer: one frame, three reads; the rest is the base look's
        *r.answer.lock().unwrap() = json!({ "v": 1, "at": 1, "more": true, "bots": [{ "bot": PILOT, "requests": [req(1, &chat(PILOT), "x")] }] });
        crate::hub::take_in(&r.app, WS, &snap(1), &mut None);
        eventually("three reads", || r.reads() == MORE_MAX as usize).await;
        tokio::time::sleep(READ_GAP * 10).await;
        assert_eq!(r.reads(), MORE_MAX as usize);
        on_running(&r.app, &[WS.to_string()]);
        eventually("the base look reads on", || r.reads() > MORE_MAX as usize).await;
        assert_eq!(all(), ROWS_WORKSPACE_HOUR);
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The pause of the reads guards against a counter that moves for nothing now: six empty reads one after another grow it,
    /// and the next request waits it out; six empty reads with quiet times between them (an adapter started once a day: one
    /// empty read a start) leave it as it was, and the next request is read at once. A request done sets it back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_pause_of_the_reads_grows_while_the_counter_moves_for_nothing_and_not_after_a_quiet_time() {
        let pause = |r: &Rig| r.app.bots.requests.per.lock().unwrap().get(WS).map(|w| w.pause).unwrap_or_default();
        let over = |r: &Rig| !r.app.bots.requests.per.lock().unwrap()[WS].busy;
        for quiet in [true, false] {
            let r = rig().await;
            *r.answer.lock().unwrap() = read_of(&[]);
            for v in 1..=6u64 {
                crate::hub::take_in(&r.app, WS, &snap(v), &mut None);
                eventually("an empty read", || r.reads() == v as usize).await;
                if quiet { tokio::time::sleep(READ_GAP * 3).await; }
            }
            eventually("the pump is over", || over(&r)).await;
            let grown = pause(&r);
            *r.answer.lock().unwrap() = read_of(&[(PILOT, vec![req(7, &chat(PILOT), "Ready")])]);
            let t0 = std::time::Instant::now();
            crate::hub::take_in(&r.app, WS, &snap(7), &mut None);
            eventually("the outcome", || r.posted().len() == 1).await;
            let held = t0.elapsed();
            eventually("the pump is over", || over(&r)).await;
            if quiet { assert!(grown.is_zero() && held < Duration::from_secs(1), "{grown:?} {held:?}"); } else { assert!(grown >= READ_GAP * 4 && held + READ_GAP >= grown, "{grown:?} {held:?}"); }
            assert_eq!((sent(&r.app).len(), pause(&r)), (1, Duration::ZERO), "a request done sets it back");
            let _ = std::fs::remove_dir_all(&r.dir);
        }
    }

    /// A number given again — a workspace back from a copy of before, its store's epoch the same and its counters older — with
    /// another time is another request: decided by the same limits and done, the ledger has both. The same request again (its
    /// time the same) gets its outcome of before, nothing done.
    #[tokio::test]
    async fn a_number_given_again_with_another_time_is_another_request() {
        let r = rig().await;
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![req(7, &chat(PILOT), "Done: the report is put together")])])).await, (1, false));
        let mut again = req(7, &chat(PILOT), "Stuck: I need you to take a look");
        again["at"] = json!(1_795_000_900_000i64);
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![again.clone()])])).await, (1, false));
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![again])])).await, (0, false));
        assert_eq!(sent(&r.app).into_iter().map(|s| s.2).collect::<Vec<_>>(), ["Done: the report is put together", "Stuck: I need you to take a look"]);
        assert_eq!(rows(&r.app, PILOT).into_iter().map(|x| (x.n, x.asked_at, x.data["text"].clone(), x.answer)).collect::<Vec<_>>(),
            [(7, Some(1_795_000_000_000), json!("Done: the report is put together"), Some("taken".to_string())), (7, Some(1_795_000_900_000), json!("Stuck: I need you to take a look"), Some("taken".to_string()))]);
        assert_eq!(r.posted().len(), 3);
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// Nobody to notify — no device subscribed with the owner's switch on, no channel bound to the conversation —: refused
    /// `no_route` before anything is done, with a row in the ledger, not counted in the limits of a day. A device, or a
    /// channel bound to the conversation, is enough.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_notification_with_nobody_to_get_it_is_refused_no_route() {
        let r = rig().await;
        let now = now_ms();
        let why = |bot: &str, n: i64| { let row = decided(&r.app, bot, &req(n, &chat(bot), "x"), now); (row.state, row.reason) };
        assert_eq!(why(PILOT, 1), ("done".into(), None), "a device is subscribed");
        let sub = crate::push::subs(&r.app.store)[0].endpoint.clone();
        crate::push::remove(&r.app.store, &sub).unwrap();
        assert_eq!(why(PILOT, 1), ("refused".into(), Some("no_route".into())));
        // eleven of them: a row each, and the bot's limit of a day is not touched
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, (1..=10).map(|n| req(n, &chat(PILOT), "x")).collect())])).await, (0, false));
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![req(11, &chat(PILOT), "x")])])).await, (0, false));
        assert!(r.posted().len() == 11 && r.posted().iter().all(|(_, b)| *b == json!({ "epoch": EPOCH, "state": "refused", "reason": "no_route" })) && rows(&r.app, PILOT).len() == 11 && sent(&r.app).is_empty(), "{:?}", r.posted());
        // a channel bound to the conversation (switched on): done
        a_channel(&r.app, "ch_tg", true);
        crate::channels::rig::bound(&r.app, crate::channels::Binding { channel: "ch_tg".into(), scope: "session".into(), project: WS.into(), session: chat(PILOT), ..Default::default() });
        assert_eq!((why(PILOT, 12), why(OWL, 1)), (("done".into(), None), ("refused".into(), Some("no_route".into()))), "the channel of Pilot's chat, not of Owl's");
        // a device again, with the owner's switch of the bots' calls off: nobody
        crate::push::upsert(&r.app.store, crate::push::tests::fake_sub(&sub)).unwrap();
        assert_eq!(why(OWL, 1), ("done".into(), None));
        r.app.store.put_kv("push.prefs", &json!({ "bot_notify": false })).unwrap();
        assert_eq!(why(OWL, 1), ("refused".into(), Some("no_route".into())));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The apps hear of each request decided: the hub's frame `bot_request` of its bot carries its row as the ledger gives it — done (one
    /// frame: decided and done in one step, with `acted_at`), refused by each word (`unknown_kind`, `invalid`, `off`, `no_route`, `limit`).
    /// The workspace's answer says nothing (one frame a request), nor does an outcome given to the workspace again; a request decided and cut
    /// by a restart is heard once more, marked `interrupted`; a refusal with no row (the ledger full for the hour) is not heard.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_apps_hear_of_each_request_decided_and_not_of_an_outcome_given_again() {
        let r = rig().await;
        let mut frames = r.app.hub.frames();
        let said = |h: &[Value]| h.iter().map(|f| (f["bot"].as_str().unwrap_or("").to_string(), f["request"]["request"].as_i64().unwrap_or(0), f["request"]["state"].as_str().unwrap_or("").to_string(), f["request"]["reason"].as_str().map(str::to_string), f["request"]["limit"].as_str().map(str::to_string))).collect::<Vec<_>>();
        let w = |s: &str| Some(s.to_string());
        // done; refused: a kind the host does not know, a conversation that is not the bot's
        let mut odd = req(2, &chat(PILOT), "x");
        odd["kind"] = json!("zzz");
        let read = read_of(&[(PILOT, vec![req(1, &chat(PILOT), "Ready"), odd, req(3, &chat(OWL), "a foreign chat")])]);
        take(&r.app, WS, &read).await;
        let h = heard(&mut frames);
        assert_eq!(said(&h), [(PILOT.into(), 1, "done".into(), None, None), (PILOT.into(), 2, "refused".into(), w("unknown_kind"), None), (PILOT.into(), 3, "refused".into(), w("invalid"), None)]);
        assert!(h[0]["request"]["acted_at"].is_i64() && h[0]["request"]["text"] == "Ready", "{}", h[0]);
        for f in &h { assert_eq!(but_answer(&f["request"]), but_answer(&listed(&r.app, PILOT, f["request"]["request"].as_i64().unwrap()).await), "the row as the ledger gives it"); }
        assert!(rows(&r.app, PILOT).iter().all(|x| x.answered_at.is_some()), "answered — and not heard of");
        // given again: the outcomes go, nothing is heard
        take(&r.app, WS, &read).await;
        assert_eq!((r.posted().len(), heard(&mut frames).len()), (6, 0));
        // the owner's switch off
        let mut all = r.app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "notify": false });
        r.app.store.put_kv("bots", &all).unwrap();
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(4, &chat(PILOT), "x")])])).await;
        // the limit of the bot's day: ten notifications of Lynx done
        let now = now_ms();
        for n in 1..=10 { let mut row = decided(&r.app, LYNX, &req(n, &chat(LYNX), "x"), now); row.decided_at = now - HOUR_MS; assert!(r.app.store.req_insert(&row).unwrap()); }
        take(&r.app, WS, &read_of(&[(LYNX, vec![req(11, &chat(LYNX), "x")])])).await;
        // nobody to notify
        let sub = crate::push::subs(&r.app.store)[0].endpoint.clone();
        crate::push::remove(&r.app.store, &sub).unwrap();
        take(&r.app, WS, &read_of(&[(OWL, vec![req(1, &chat(OWL), "x")])])).await;
        let h = heard(&mut frames);
        assert_eq!(said(&h), [(PILOT.into(), 4, "refused".into(), w("off"), None), (LYNX.into(), 11, "refused".into(), w("limit"), w("bot_day")), (OWL.into(), 1, "refused".into(), w("no_route"), None)]);
        for f in &h { assert_eq!(but_answer(&f["request"]), but_answer(&listed(&r.app, f["bot"].as_str().unwrap(), f["request"]["request"].as_i64().unwrap()).await)); }
        // decided, and the process went down before it was done: heard once more, `interrupted`; read again — nothing
        crate::push::upsert(&r.app.store, crate::push::tests::fake_sub(&sub)).unwrap();
        let mut cut = decided(&r.app, FOX, &req(8, &chat(FOX), "More"), now_ms());
        assert_eq!((cut.state.as_str(), cut.acted_at), ("done", None));
        cut.data = json!({ "text": "More" });
        r.app.store.req_insert(&cut).unwrap();
        restarted(&r.app);
        let again = read_of(&[(FOX, vec![req(8, &chat(FOX), "More")])]);
        take(&r.app, WS, &again).await;
        let h = heard(&mut frames);
        assert_eq!((said(&h), h[0]["request"]["interrupted"].clone()), (vec![(FOX.into(), 8, "done".into(), None, None)], json!(true)));
        take(&r.app, WS, &again).await;
        assert!(heard(&mut frames).is_empty() && sent(&r.app).len() == 1, "interrupted once, done never");
        // the ledger of another workspace full for the hour: a refusal with no row is not heard
        for n in 1..=ROWS_WORKSPACE_HOUR { let mut q = req(n, &chat(OTHER), "x"); q["kind"] = json!("zzz"); assert!(r.app.store.req_insert(&decided(&r.app, OTHER, &q, now_ms())).unwrap()); }
        let posted = r.posted().len();
        take(&r.app, "other-ws", &read_of(&[(OTHER, vec![req(500, &chat(OTHER), "x")])])).await;
        assert_eq!((r.posted().len(), r.posted().last().unwrap().1["limit"].clone(), heard(&mut frames).len()), (posted + 1, json!("workspace_hour"), 0));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The frame goes before the outcome goes back (the frame does not wait for the workspace's answer — an agent slow or not there holds no
    /// call): a request read for the first time is heard with no answer of the workspace in its row (`answered_at` null), while the ledger
    /// has it once the read is over (with the frame put after `deliver` every other test passes).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_frame_goes_before_the_outcome_goes_back() {
        let r = rig().await;
        let mut frames = r.app.hub.frames();
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(1, &chat(PILOT), "Ready")])])).await;
        let h = heard(&mut frames);
        assert_eq!(h.len(), 1, "{h:?}");
        assert!(h[0]["request"]["answered_at"].is_null(), "the frame waited for the workspace's answer: {}", h[0]);
        assert!(listed(&r.app, PILOT, 1).await["answered_at"].is_i64(), "the outcome went back");
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A call goes to an app connected to the hub too: no device subscribed, no channel bound, an app connected — done, `via: ["app"]`
    /// in the ledger and in the frame the app hears, the outcome to the workspace as before; the app gone — nobody: `no_route`; a
    /// device, a channel and an app — all three, in that order; a device alone — `push`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_goes_to_an_app_connected_to_the_hub_and_the_ledger_says_where() {
        let r = rig().await;
        let sub = crate::push::subs(&r.app.store)[0].endpoint.clone();
        crate::push::remove(&r.app.store, &sub).unwrap();
        let mut frames = r.app.hub.frames();
        assert_eq!(decided(&r.app, PILOT, &req(1, &chat(PILOT), "x"), now_ms()).reason.as_deref(), Some("no_route"), "the frames heard inside the service are no app");
        let addr = crate::hub::tests::served(&r.app).await;
        let app_ws = crate::hub::tests::an_app(addr).await;
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![req(1, &chat(PILOT), "Ready")])])).await, (1, false));
        let l = listed(&r.app, PILOT, 1).await;
        assert_eq!((l["state"].clone(), l["via"].clone(), heard(&mut frames)[0]["request"]["via"].clone()), (json!("done"), json!(["app"]), json!(["app"])));
        assert_eq!((r.posted()[0].1.clone(), sent(&r.app).len()), (json!({ "epoch": EPOCH, "state": "done" }), 1), "done; the outcome to the workspace as before");
        // the app gone: nobody
        drop(app_ws);
        eventually("the app gone", || r.app.hub.apps() == 0).await;
        assert_eq!(decided(&r.app, PILOT, &req(2, &chat(PILOT), "x"), now_ms()).reason.as_deref(), Some("no_route"));
        // a device alone; a device, a channel and an app
        crate::push::upsert(&r.app.store, crate::push::tests::fake_sub(&sub)).unwrap();
        assert_eq!(decided(&r.app, PILOT, &req(2, &chat(PILOT), "x"), now_ms()).data["via"], json!(["push"]));
        a_channel(&r.app, "ch_tg", true);
        crate::channels::rig::bound(&r.app, crate::channels::Binding { channel: "ch_tg".into(), scope: "session".into(), project: WS.into(), session: chat(PILOT), ..Default::default() });
        let _again = crate::hub::tests::an_app(addr).await;
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(3, &chat(PILOT), "More")])])).await;
        assert_eq!(listed(&r.app, PILOT, 3).await["via"], json!(["app", "push", "channel"]));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A call quiets the end of the turn only by the way it went: the owner switched the pushes of the bots' calls off (`bot_notify: false`)
    /// and kept "answer ready" (`done`); a device is subscribed, no channel is bound. No app — the call is `no_route`, nothing is quieted.
    /// An app connected — the call goes to it alone (`via: ["app"]`), no push of it: the push "answer ready" of that conversation's end goes
    /// all the same, and so does its line of the channels. The switch on — the call is pushed too: the push of the end is quieted, once, the
    /// line is not; a call that went to a channel quiets the line and not the push.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_quiets_the_end_of_the_turn_only_by_the_way_it_went() {
        let r = rig().await;
        r.app.store.put_kv("push.prefs", &json!({ "bot_notify": false, "done": true })).unwrap();
        assert!(!crate::push::prefs(&r.app.store).bot_notify && crate::push::prefs(&r.app.store).done && !crate::push::subs(&r.app.store).is_empty());
        // no app: nobody — `no_route`, nothing is quieted
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(1, &chat(PILOT), "Ready")])])).await;
        assert_eq!(listed(&r.app, PILOT, 1).await["reason"], json!("no_route"));
        assert!(!called_lately(&r.app, WS, &chat(PILOT), End::Push), "no call: “the answer is ready” goes");
        // an app connected: done, to the app alone — and the end of the turn is told by push and to the channels all the same
        let addr = crate::hub::tests::served(&r.app).await;
        let _app_ws = crate::hub::tests::an_app(addr).await;
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(2, &chat(PILOT), "Ready")])])).await;
        let l = listed(&r.app, PILOT, 2).await;
        assert_eq!((l["state"].clone(), l["via"].clone()), (json!("done"), json!(["app"])));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(r.app.push.sent.lock().unwrap().iter().all(|p| p["kind"] != "bot_notify"), "no push of the call: its switch is off");
        assert!(!called_lately(&r.app, WS, &chat(PILOT), End::Push), "the push “the answer is ready” goes: the phone got nothing of the call");
        assert!(!called_lately(&r.app, WS, &chat(PILOT), End::Line), "… and the line of the channels");
        // the switch on: the call is pushed too — the push of the end is quieted, once; the line is not
        r.app.store.put_kv("push.prefs", &json!({ "bot_notify": true, "done": true })).unwrap();
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(3, &chat(PILOT), "More")])])).await;
        assert_eq!(listed(&r.app, PILOT, 3).await["via"], json!(["app", "push"]));
        assert_eq!([End::Push, End::Line, End::Push].map(|e| called_lately(&r.app, WS, &chat(PILOT), e)), [true, false, false]);
        // a call that went to a channel: the line is quieted, the push is not
        calling(&r.app, WS, &chat(OWL), &["app", "channel"]);
        assert_eq!([End::Push, End::Line, End::Line].map(|e| called_lately(&r.app, WS, &chat(OWL), e)), [false, true, false]);
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A call is said to go to a channel only when its line goes there now, by the rule the line is sent by (channels.rs `fan_out`): no
    /// device, no app; the only channel bound to the conversation switched off — no way left, `no_route`; switched on — `channel`. A
    /// binding "only when I am away", through a read (the core asked of the owner's presence): the owner here — `no_route`; away —
    /// `channel`. A binding that goes whatever the owner does beside it — `channel` with the owner here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_is_said_to_go_to_a_channel_only_when_its_line_goes_there() {
        let r = rig().await;
        let sub = crate::push::subs(&r.app.store)[0].endpoint.clone();
        crate::push::remove(&r.app.store, &sub).unwrap();
        a_channel(&r.app, "ch_off", false);
        let b = crate::channels::rig::bound(&r.app, crate::channels::Binding { channel: "ch_off".into(), scope: "session".into(), project: WS.into(), session: chat(PILOT), ..Default::default() });
        let d = decided(&r.app, PILOT, &req(1, &chat(PILOT), "x"), now_ms());
        assert_eq!((d.state.as_str(), d.reason.as_deref(), d.data.get("via").cloned()), ("refused", Some("no_route"), None), "the only channel is off");
        a_channel(&r.app, "ch_off", true);
        assert_eq!(decided(&r.app, PILOT, &req(1, &chat(PILOT), "x"), now_ms()).data["via"], json!(["channel"]), "switched on");
        // "only when I am away": the owner here — no line; away — the line goes
        let mut all = crate::channels::bindings(&r.app);
        for x in all.iter_mut() { if x.id == b.id { x.away_only = true; } }
        crate::channels::save_bindings(&r.app, &all).unwrap();
        r.away.store(false, std::sync::atomic::Ordering::SeqCst);
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(2, &chat(PILOT), "x")])])).await;
        assert_eq!(listed(&r.app, PILOT, 2).await["reason"], json!("no_route"), "the owner is here");
        r.away.store(true, std::sync::atomic::Ordering::SeqCst);
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(3, &chat(PILOT), "x")])])).await;
        let l = listed(&r.app, PILOT, 3).await;
        assert_eq!((l["state"].clone(), l["via"].clone()), (json!("done"), json!(["channel"])), "the owner is away");
        // … and a binding that goes whatever the owner does beside it: the owner here, the line goes
        r.away.store(false, std::sync::atomic::Ordering::SeqCst);
        a_channel(&r.app, "ch_on", true);
        crate::channels::rig::bound(&r.app, crate::channels::Binding { channel: "ch_on".into(), scope: "session".into(), project: WS.into(), session: chat(PILOT), ..Default::default() });
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(4, &chat(PILOT), "x")])])).await;
        assert_eq!(listed(&r.app, PILOT, 4).await["via"], json!(["channel"]));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// What an app missed it reads back: `GET /bots/requests?since=<ms>` gives the rows of all the owner's bots, of every workspace, decided
    /// or done at `since` or later — a row decided before it and done after it too; one neither not —, the newest change first, `SINCE_MAX`
    /// at most, each as the frame `bot_request` carries it (`{bot, request}`) and `list` gives it; a row of a bot the service has no record
    /// of never. No `since`, or one that is no time — 400.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_an_app_missed_it_reads_back_since_a_time() {
        async fn back(app: &Arc<App>, q: &[(&str, &str)]) -> Result<Value, StatusCode> {
            changed(State(app.clone()), Query(q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())).await.map(|Json(v)| v).map_err(|e| e.0)
        }
        let of = |v: &Value, bot: &str| -> Vec<i64> { v["requests"].as_array().unwrap().iter().filter(|e| e["bot"] == bot).map(|e| e["request"]["request"].as_i64().unwrap()).collect() };
        let r = rig().await;
        let mut frames = r.app.hub.frames();
        // calls of two bots of the workspace and of a bot of another, heard as frames
        let t0 = now_ms();
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(1, &chat(PILOT), "Ready")]), (OWL, vec![req(1, &chat(OWL), "Stuck")])])).await;
        take(&r.app, "other-ws", &read_of(&[(OTHER, vec![req(1, &chat(OTHER), "There")])])).await;
        let h = heard(&mut frames);
        assert_eq!(h.len(), 3, "{h:?}");
        let got = back(&r.app, &[("since", &t0.to_string())]).await.unwrap();
        assert!(got["now"].as_i64().is_some_and(|n| n >= t0), "{got}");
        for f in &h {
            let (bot, n) = (f["bot"].as_str().unwrap(), f["request"]["request"].as_i64().unwrap());
            let e = got["requests"].as_array().unwrap().iter().find(|e| e["bot"] == bot && e["request"]["request"] == n).unwrap_or_else(|| panic!("{bot} {n}: {got}"));
            assert_eq!(e.as_object().unwrap().len(), 2, "{{bot, request}}: {e}");
            assert_eq!((but_answer(&e["request"]), e["request"].clone()), (but_answer(&f["request"]), listed(&r.app, bot, n).await), "as the frame carries it, as the ledger gives it");
        }
        // the edges of `since`, by rows of Lynx an hour before: decided at it; decided before it and done after it; decided before it and
        // not done; decided and done before it
        let t = t0 - HOUR_MS;
        let put = |n: i64, at: i64, acted: Option<i64>| { let mut row = decided(&r.app, LYNX, &req(n, &chat(LYNX), "x"), t); (row.decided_at, row.acted_at) = (at, acted); assert!(r.app.store.req_insert(&row).unwrap()); };
        put(1, t, Some(t));
        put(2, t - 1000, Some(t + 5));
        put(3, t - 1000, None);
        put(4, t - 2000, Some(t - 1500));
        for (s, want) in [(t - 1000, vec![2, 1, 3]), (t, vec![2, 1]), (t + 1, vec![2]), (t + 5, vec![2]), (t + 6, vec![])] {
            assert_eq!(of(&back(&r.app, &[("since", &s.to_string())]).await.unwrap(), LYNX), want, "since {s}");
        }
        // a row of a bot the service has no record of: never; every bot of the owner: yes
        let mut stray = decided(&r.app, PILOT, &req(9, &chat(PILOT), "x"), t0);
        stray.bot = "f1b2c3d4e5f6".into();
        (stray.decided_at, stray.acted_at) = (t0 + 1, Some(t0 + 1));
        assert!(r.app.store.req_insert(&stray).unwrap());
        let got = back(&r.app, &[("since", &t0.to_string())]).await.unwrap();
        assert!(of(&got, "f1b2c3d4e5f6").is_empty() && [PILOT, OWL, OTHER].into_iter().all(|b| of(&got, b) == [1]), "{got}");
        // two hundred at most, the newest change first: 210 rows of Fox a minute after the calls
        for i in 0..210 { let mut q = req(100 + i, &chat(FOX), "x"); q["kind"] = json!("zzz"); let mut row = decided(&r.app, FOX, &q, t0); (row.decided_at, row.acted_at) = (t0 + 60_000 + i, Some(t0 + 60_000 + i)); assert!(r.app.store.req_insert(&row).unwrap()); }
        let got = back(&r.app, &[("since", &t.to_string())]).await.unwrap();
        let rows = got["requests"].as_array().unwrap();
        let when = |e: &Value| e["request"]["decided_at"].as_i64().unwrap().max(e["request"]["acted_at"].as_i64().unwrap_or(i64::MIN));
        assert_eq!((rows.len(), of(&got, FOX).len(), of(&got, FOX).first().copied()), (SINCE_MAX, SINCE_MAX, Some(309)));
        assert!(rows.windows(2).all(|w| when(&w[0]) >= when(&w[1])), "the newest change first");
        // no `since`, or no time
        for q in [vec![], vec![("since", "")], vec![("since", "abc")], vec![("since", "-1")], vec![("since", "1.5")], vec![("since", "9007199254740992")]] {
            assert_eq!(back(&r.app, &q).await.err(), Some(StatusCode::BAD_REQUEST), "{q:?}");
        }
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The ledger shows the limits with what is used of them, counted as the decisions count them: ten notifications of the bot within a day
    /// — `used: 10` (one of yesterday not counted), and the eleventh is refused `bot_day`; a line of a job the bot set that went to a channel
    /// counts as a notification of the bot and of the workspace; the requests of the workspace within the hour, refusals too — at 60 the next
    /// is refused `workspace_hour`. A count that fails: no `limits` at all, not noughts — and the decision refuses; the requests are listed
    /// as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_ledger_shows_the_limits_as_the_decisions_count_them() {
        async fn of(app: &Arc<App>, bot: &str) -> Value { list(State(app.clone()), Path(bot.to_string())).await.unwrap().0 }
        let r = rig().await;
        let lim = |max: i64, used: i64| json!({ "max": max, "used": used });
        assert_eq!(of(&r.app, PILOT).await["limits"], json!({ "notify": { "bot_day": lim(10, 0), "workspace_day": lim(30, 0) }, "thread_open": { "threads": lim(8, 0), "bot_open": lim(6, 0), "bot_day": lim(4, 0), "workspace_day": lim(12, 0) }, "workspace_hour": lim(60, 0) }));
        // one of yesterday, ten of today
        let mut old = decided(&r.app, PILOT, &req(99, &chat(PILOT), "x"), now_ms());
        old.decided_at -= DAY_MS + 60_000;
        assert!(r.app.store.req_insert(&old).unwrap());
        take(&r.app, WS, &read_of(&[(PILOT, (1..=10).map(|n| req(n, &chat(PILOT), "x")).collect())])).await;
        let l = of(&r.app, PILOT).await;
        assert_eq!((l["limits"]["notify"].clone(), l["limits"]["workspace_hour"].clone()), (json!({ "bot_day": lim(10, 10), "workspace_day": lim(30, 10) }), lim(60, 10)));
        take(&r.app, WS, &read_of(&[(PILOT, vec![req(11, &chat(PILOT), "x")])])).await;
        let l = of(&r.app, PILOT).await;
        assert_eq!((l["requests"][0]["limit"].clone(), l["limits"]["notify"]["bot_day"].clone(), l["limits"]["workspace_hour"].clone()), (json!("bot_day"), lim(10, 10), lim(60, 11)), "a refusal is no notification, and a request of the hour");
        // a job Owl set: its line that went to a channel is a notification of Owl and of the workspace
        let set = json!({ "n": 1, "epoch": EPOCH, "kind": "job_set", "chat": chat(OWL), "data": { "text": "Assemble", "schedule": "0 9 * * *" }, "at": 1_795_000_000_000i64 });
        assert_eq!(take(&r.app, WS, &read_of(&[(OWL, vec![set])])).await, (1, false));
        let job = listed(&r.app, OWL, 1).await["host"]["job"].as_i64().unwrap();
        let now = now_ms();
        r.app.store.jobs_exec("INSERT INTO bot_job_runs (job, bot, workspace, at, how, status, updated_at, line, line_at) VALUES (?1, ?2, ?3, ?4, 'now', 'delivered', ?4, 'sent', ?4)", &[&job, &OWL, &WS, &now]).unwrap();
        let l = of(&r.app, OWL).await;
        assert_eq!((l["limits"]["notify"].clone(), notify_used(&r.app, WS, OWL, now_ms())), (json!({ "bot_day": lim(10, 1), "workspace_day": lim(30, 11) }), (Some(1), Some(11))));
        // the hour: 60 requests of the workspace, refusals among them — the next is refused
        for n in 100..148 { let mut q = req(n, &chat(LYNX), "x"); q["kind"] = json!("zzz"); assert!(r.app.store.req_insert(&decided(&r.app, LYNX, &q, now_ms())).unwrap()); }
        assert_eq!(of(&r.app, FOX).await["limits"]["workspace_hour"], lim(60, 60));
        let row = decided(&r.app, FOX, &req(1, &chat(FOX), "x"), now_ms());
        assert_eq!((row.reason.as_deref(), row.limit.as_deref()), (Some("limit"), Some("workspace_hour")));
        // a count that fails: no limits — and the decision refuses, as before
        r.app.store.jobs_exec("ALTER TABLE bot_job_runs RENAME TO bot_job_runs_gone", &[]).unwrap();
        let l = of(&r.app, PILOT).await;
        assert!(l.get("limits").is_none() && l["requests"].as_array().unwrap().len() == 12, "{l}");
        assert_eq!(decided(&r.app, OTHER, &req(1, &chat(OTHER), "x"), now_ms()).limit.as_deref(), Some("bot_day"));
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The push service is slow: the action is done when the push is on its way — the outcome goes back at once, and so do the
    /// outcomes of the other bots of the read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_push_service_holds_neither_the_outcome_nor_the_other_bots() {
        let r = rig().await;
        let slow = axum::Router::new().route("/slow", axum::routing::post(|| async { tokio::time::sleep(Duration::from_secs(5)).await; axum::http::StatusCode::CREATED }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, slow).await.unwrap(); });
        crate::push::upsert(&r.app.store, crate::push::tests::fake_sub(&format!("http://{addr}/slow"))).unwrap();
        let t0 = std::time::Instant::now();
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![req(1, &chat(PILOT), "Ready")]), (OWL, vec![req(1, &chat(OWL), "Stuck")])])).await, (2, false));
        let took = t0.elapsed();
        assert!(took < Duration::from_secs(2) && r.posted().len() == 2 && rows(&r.app, PILOT)[0].acted_at.is_some() && rows(&r.app, OWL)[0].acted_at.is_some(), "{took:?}");
        // … and the pushes go all the same: the fast service has both
        eventually("the pushes", || r.pushes.lock().unwrap().len() == 2).await;
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// The ledger's sweep: a row whose outcome has not gone back for two days is closed (`gone`), one younger waits; a refusal
    /// leaves after two days, a request done after thirty. The base look asks which workspaces are owed an outcome by the index,
    /// and reads them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_ledger_is_swept_and_the_base_look_reads_what_is_owed() {
        let r = rig().await;
        let now = now_ms();
        let put = |n: i64, state: &str, ago: i64, answered: bool| {
            let mut row = decided(&r.app, PILOT, &req(n, &chat(PILOT), "x"), now);
            row.state = state.into();
            row.decided_at = now - ago;
            if answered { row.answered_at = Some(now - ago); row.answer = Some("taken".into()); }
            assert!(r.app.store.req_insert(&row).unwrap());
        };
        put(1, "refused", 2 * DAY_MS + 1000, true);
        put(2, "refused", 2 * DAY_MS - 60_000, true);
        put(3, "done", 2 * DAY_MS + 1000, true);
        put(4, "done", KEEP_MS + 1000, true);
        put(5, "done", 2 * DAY_MS + 1000, false);
        put(6, "done", DAY_MS, false);
        assert_eq!(r.app.store.req_owed().unwrap(), [WS.to_string()]);
        sweep(&r.app, now);
        let left: Vec<(i64, Option<String>)> = rows(&r.app, PILOT).into_iter().map(|x| (x.n, x.answer)).collect();
        assert_eq!(left, [(2, Some("taken".into())), (3, Some("taken".into())), (5, Some("gone".into())), (6, None)]);
        // the base look: the one still owed has its workspace read
        *r.answer.lock().unwrap() = read_of(&[]);
        on_running(&r.app, &[WS.to_string(), "other-ws".to_string()]);
        eventually("read", || r.reads() == 1).await;
        assert_eq!(r.reads.lock().unwrap().clone(), [WS.to_string()]);
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    /// A request of the jobs: decided by the job's rules, done — the job set — and its outcome goes back with what the host says of
    /// it (`data`: the job's number, its first run, the owner's clock now); the ledger shows it. The owner's switch off: a new job
    /// is refused `off`, a cancel of one of the bot's own goes all the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_of_the_jobs_goes_back_with_what_the_host_set() {
        let r = rig().await;
        let job = |n: i64, kind: &str, data: Value| json!({ "n": n, "epoch": EPOCH, "kind": kind, "chat": chat(PILOT), "data": data, "at": 1_795_000_000_000i64 });
        assert_eq!(take(&r.app, WS, &read_of(&[(PILOT, vec![job(1, "job_set", json!({ "name": "Digest", "text": "Gather the news", "schedule": "0 9 * * *" }))])])).await, (1, false));
        let body = r.posted()[0].1.clone();
        assert_eq!((body["state"].clone(), body["data"]["job"].is_i64(), body["data"]["next"].as_str().map(|n| n.ends_with("09:00")), body["data"]["now"].is_string()), (json!("done"), true, Some(true), true), "{body}");
        let id = body["data"]["job"].as_i64().unwrap();
        let Json(l) = list(State(r.app.clone()), Path(PILOT.to_string())).await.unwrap();
        assert_eq!((l["requests"][0]["kind"].clone(), l["requests"][0]["name"].clone(), l["requests"][0]["host"]["job"].clone()), (json!("job_set"), json!("Digest"), json!(id)));
        let mut all = r.app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "notify": true, "jobs": false });
        r.app.store.put_kv("bots", &all).unwrap();
        take(&r.app, WS, &read_of(&[(PILOT, vec![job(2, "job_set", json!({ "text": "x", "minutes": 5 })), job(3, "job_cancel", json!({ "job": id }))])])).await;
        assert_eq!((r.posted()[1].1["reason"].clone(), r.posted()[2].1["state"].clone(), r.posted()[2].1["data"]["job"].clone()), (json!("off"), json!("done"), json!(id)));
        let _ = std::fs::remove_dir_all(&r.dir);
    }
}
