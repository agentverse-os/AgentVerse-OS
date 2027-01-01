//! The host's inbox (what comes in is written down first, then delivered — the journal of the incoming and of its delivery is the service's). What the owner sends
//! a bot's conversation — a message from the app (`send`), the answer to the bot's question (botitems.rs `answer`), a message scheduled for later (scheduled.rs)
//! — is recorded here first, in the table `bot_inbox` (store.rs), under a number the service gives and never gives twice (it
//! starts at the moment the table was made, ms): the number of its delivery too. Then it is delivered, at once when the
//! workspace takes it, or when it does — a stopped workspace, an adapter that restarts lose nothing of it.
//!
//! A record: the workspace, the bot, the conversation, what it is (`message` | `answer` | `scheduled`), its body, the app's
//! `request_id` (the same request again is the same record), its state, the tries, the time of the next, the word of why it
//! waits or failed (`why`, `WAITS` and `FAILS`) and its words, times. The states:
//!
//! | state | what |
//! |---|---|
//! | `waiting` | waits for the workspace — to run, its adapter to answer, the bot's settings to be written in it, the core's spending limit to let it — or for its next try |
//! | `delivering` | a try is under way |
//! | `queued` | the adapter has it: it waits in the queue of its conversation, on the disk (agentd botinbox.rs) — for its turn, a slot, the end of the limit's
//! pause: the record of the conversation says why (`waits_for`); this waits without a term while the adapter says so, and a week of its silence makes it "not
//! delivered" (`SILENT_MS`) |
//! | `delivered` | its engine has it; an answer — the adapter took it (its debt and `ans:` are the adapter's); one of the way of before (`legacy`) — the prompt
//! went |
//! | `failed` | "not delivered": a card for the owner until removed or sent again |
//! | `removed` | closed: removed by the owner, sent again as a new record, taken out of the conversation's queue by the owner |
//!
//! **The delivery.** A message goes to the adapter's route of the inbox (`POST …/bots/{id}/inbox`, through the core's
//! `bots_op`), into the conversation's queue under `in:<n>` — an adapter that says `bot_inbox` in its health, behind a core
//! that lets the route through. An adapter of before, a core of before: the way of before of what came in, without a number
//! — a scheduled message the way scheduled ones went (scheduled.rs `deliver`), a message the way the app sent it (`as_the_app`: a stopped conversation resumed
//! first) —, and one try only: another might give it twice. An answer goes by the route of the answer of before, under its `request_id` (a second delivery of it is
//! the answer made: agentd botitems.rs `answer_route`). A workspace that was stopped is delivered to once the hub sees it running, its adapter answers and the
//! bot's settings are written there (bots.rs `settings_behind`): a pause set while it was stopped is in the file before what it holds goes. A record made after the
//! owner stopped the workspace wakes it (botwake.rs): `record` asks it the record's word.
//!
//! **One conversation, in order.** The records of one conversation — the bot and `chat`: messages, scheduled ones and
//! answers (an answer goes to its item's conversation; one whose conversation is not known goes in a line of its own) —
//! go in the order of their numbers: one is not tried while an earlier one of its conversation is open (`waiting`,
//! `delivering`) — it waits behind it (`behind`), and the pump goes along a conversation in that order and stops at the
//! first that did not go. A run of a job (botjobs.rs) holds back no record of the owner's: those go past a run that waits for its
//! try, and a run waits behind them. What the adapter has (`queued`) holds nothing up: its queue keeps the order. A record the owner's
//! own request tries is made claimed (`delivering`): the pump never takes that try, and a request cut off leaves it to
//! `revive`.
//!
//! **Tries and terms**. A try is a delivery that did not go — the adapter did not answer, the core failed, a refusal of no meaning — and a message the adapter
//! dropped after its engine refused it (`refused`), or lost; the pauses `RETRY_AFTER`; at the `TRIES`-th, or a day after the record (`DAY_MS`), it is "not
//! delivered" — a message one of whose tries may have reached the adapter (no answer, a 5xx) is asked of it by its number first: it has it — its word. Waiting for
//! a stopped workspace, for the bot's settings, for the core's spending limit, for the list of the bots to read again (`unreadable`) spends no try: only the day.
//! What the adapter has took waits for its word without a term — as long as it says something of it: a week of its silence (its workspace stopped, an adapter of
//! before put back) is "not delivered", it may have reached the bot. A refusal by meaning (the conversation is no longer the bot's, the question is not there) and
//! "may have reached the bot" are "not delivered" at once. A refusal by meaning to a try within the owner's own request leaves no record: the owner has the words
//! at once. The records of a workspace the core no longer knows are "not delivered" (`gone`).
//!
//! **What became of it** — the adapter's word, read when `inbox_v` of a workspace's frame moves (hub.rs `take_in` → `frame`) and every `LOOK_MS` while something of
//! it is `queued`: `taken`, `dropped` with its word. Only the numbers this service gave that bot, only the words of the list (a workspace that lies about "taken"
//! loses its own message; one that lies about "dropped" gets at most `TRIES` deliveries and one card). A message that came from a messenger (`from_messenger`) is
//! asked how its turn ended as well, as a run of a job and a turn of a room are: its answer goes back there (msgrun.rs). A try cut off — a restart of the service
//! in the middle of a delivery, a task that never came back — is asked of the adapter by its number first (`ask`): nothing calls a message "the adapter has it"
//! before the adapter says so.
use crate::bots::{self, Bot};
use crate::{ApiError, App};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Records that wait to be delivered — `waiting`, `delivering`, `queued` — of one bot, of one workspace, and the size of their
/// bodies in one workspace (the queue file of a conversation is 32 MiB at most, agentd session.rs): over them a new one is
/// refused in words.
pub const PER_BOT: i64 = 50;
pub const PER_WORKSPACE: i64 = 200;
pub const BYTES_PER_WORKSPACE: i64 = 32 * 1024 * 1024;
/// "Not delivered" of one bot kept at most, by number and by the bytes of its bodies (the record keeps its body for
/// "Retry"): past either the oldest go (`crowded`).
pub const FAILED_PER_BOT: i64 = 100;
pub const FAILED_BYTES_PER_BOT: i64 = 32 * 1024 * 1024;
/// What is closed — delivered, removed — is kept a week for the app and for a request sent again; the last so many of a bot
/// whatever their age.
const KEEP_MS: i64 = 7 * DAY_MS;
const KEEP_CLOSED: i64 = 50;
/// Tries of a delivery, and the pauses after the first four (s): as the channels' queue (channels.rs).
pub const TRIES: i64 = 5;
pub const RETRY_AFTER: [i64; 4] = [5, 30, 120, 600];
pub const DAY_MS: i64 = 86_400_000;
/// A record the workspace does not take now (its settings behind, the core's spending limit) is looked at again so soon.
const HOLD_MS: i64 = 60_000;
/// A workspace that went running so recently — or that the hub has no subscription to yet — is starting: an adapter that does
/// not answer then costs a record no try (`starting`), it is looked at again in `LOOK_MS`.
const START_MS: i64 = 10 * 60_000;
/// A try under way this long is one that went with a task cut off or a service stopped: it is looked at as after a restart.
const STALE_MS: i64 = 5 * 60_000;
/// The states of what the adapters hold are asked at least so often while something is `queued`.
const LOOK_MS: i64 = 10_000;
/// What the adapter has (`queued`) and has said nothing of for so long is "not delivered" (`unknown`: it may have reached the
/// bot); its word that it still has it is written at most so often (`HEARD_EVERY`).
const SILENT_MS: i64 = 7 * DAY_MS;
const HEARD_EVERY: i64 = 3_600_000;
/// A workspace the hub's list does not name is asked of the core at most so often: one it does not know any more takes its
/// records with it (`gone`).
const GONE_EVERY: i64 = 600_000;
/// The pump's beat.
const TICK: Duration = Duration::from_secs(2);
/// The work of a pass goes workspace by workspace side by side, at most so many at once; the pass waits for them at most so
/// long — a workspace whose adapter takes its time holds neither the pump nor the others (its work goes on, and the next
/// passes leave it be until it ends) —, and the calls of the route of the inbox wait at most so long (the core waits as long
/// for agentd).
const PUMP_AT_ONCE: usize = 4;
const PASS_WAIT: Duration = Duration::from_secs(5);
const INBOX_WAIT: Duration = Duration::from_secs(10);
/// The body of the route of a message: its content within `CONTENT_MAX`, and the rest.
pub const BODY_MAX: usize = CONTENT_MAX + 64 * 1024;
/// The adapter's answer of the states, read up to this; at most so many numbers asked at once.
const STATES_MAX: usize = 256 * 1024;
const ASK_MAX: usize = 200;
/// The message, as agentd's route takes it (its botinbox.rs): a text, or blocks of text and of pictures in base64.
pub const TEXT_MAX: usize = 100_000;
const BLOCKS_MAX: usize = 20;
pub const CONTENT_MAX: usize = 8 * 1024 * 1024;
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/// What a record shows of its words.
const PREVIEW_MAX: usize = 2000;
/// The title of a record's conversation (`chat_title`) and of its item (`item_title`), at most so many characters.
pub const CHAT_TITLE_MAX: usize = 120;
// `why` of a record. Of one that waits: `stopped` — the workspace does not run; `settings` — the bot's settings are not written
// there yet; `budget` — the core's spending limit stops its turns; `retry` — the try before did not go; `behind` — an earlier
// record of its conversation has not gone yet; `ask` — a try was cut off: the adapter is asked by the number before anything
// goes; `starting` — the workspace has just started (or the hub has no subscription to it yet), and its adapter does not answer
// yet; `unreadable` — the service's list of the bots does not read (store.rs `Unreadable`);
// of a workspace that does not run, the words of its wake (botwake.rs `WORDS`). Of one not delivered:
// `expired` — a day passed; `tries` — `TRIES` tries did not go; `refused` — the workspace refused it by what it is; `unknown`
// — it may have reached the bot; `closed` — its conversation is no longer the bot's; `legacy` — the one prompt of the way of
// before did not go; `gone` — the core knows its workspace no more; `start` — the host's wakes of its workspace did not go
// (botwake.rs). Of one closed: `removed` (taken out of the queue by the
// owner), `dismissed`, `retried`, `crowded`, `renumbered`.
/// The states agentd says of a number, and its words of a drop.
const SAID: [&str; 3] = ["queued", "taken", "dropped"];
const DROPS: [&str; 5] = ["refused", "unknown", "closed", "removed", "lost"];
const OPEN: &str = "state IN ('waiting', 'delivering', 'queued')";

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// A record of the inbox (the table `bot_inbox`). Times in ms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub n: i64,
    pub workspace: String,
    pub bot: String,
    pub chat: String,
    /// `message` | `answer` | `scheduled`
    pub kind: String,
    /// a message: `{content}`; an answer: `{item, sent, label?}` — `sent` as the route of the answer takes it. Read only to
    /// deliver it (`rows` leave it Null), and not kept once the record is closed
    pub body: Value,
    pub request_id: Option<String>,
    pub state: String,
    pub tries: i64,
    pub next_at: i64,
    pub why: Option<String>,
    pub error: Option<String>,
    /// delivered the way of before: one prompt, no number
    pub legacy: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub done_at: Option<i64>,
    /// the record this one sends again ("Retry")
    pub retry_of: Option<i64>,
    /// the scheduled message it was
    pub scheduled: Option<String>,
    /// the size of its body, bytes
    pub size: i64,
    /// when the adapter last said it has it (`queued`)
    pub heard_at: Option<i64>,
    /// what it shows of its words (`preview_of`), kept with it when it is made; Null — a record of before
    pub preview: Value,
    /// a message to the bot's common chat: "Retry" sends it to the common chat the bot has then
    pub common: bool,
    /// the run of a job it is (botjobs.rs): a launch of a job the bot set (`kind` `job`) or of one the owner set (`scheduled`). It
    /// has a count of its own (`room` counts it not), it is never "not delivered" — one that does not go is closed (`removed`, with
    /// its word) and the run says what came of it —, and the owner's list of the records does not show it
    #[serde(default)]
    pub run: Option<i64>,
    /// the record of a run its engine has (`delivered`) waits for the adapter's word of how its turn ended: asked as what the adapter
    /// holds is, until it says (`Turn`) — a week of nothing is `unknown` (`ENDS_MS`)
    #[serde(default)]
    pub ends: bool,
}

/// How the turn of a record's number ended, as the adapter says it beside `taken` (agentd botinbox.rs `TURNS`): the word — `running` until
/// it ended —, when (ms), the start of its last message, cleaned as the texts of the items are (the owner reads it).
#[derive(Debug, Clone, PartialEq)]
pub struct Turn { pub how: String, pub at: Option<i64>, pub said: Option<String>, /// the numbers of the journal of its message and of its `result` (the adapter's level `bot_rooms`)
    pub user: Option<i64>, pub result: Option<i64> }
/// The words of how a turn ended; `RUNNING` — not yet. A word of a newer adapter not known here is `unknown`.
pub const TURNS: [&str; 5] = ["answered", "quiet", "error", "stopped", "unknown"];
pub const RUNNING: &str = "running";
/// The start of a turn's last message a run keeps (characters).
pub const SAID_MAX: usize = 300;
/// A run whose engine has it and whose adapter says nothing of how its turn ended for so long is over: `unknown`.
const ENDS_MS: i64 = 7 * DAY_MS;

/// A refusal of a route with its words and what goes with them — `{error, …}`: the owner's answer recorded and not
/// delivered within the request while its workspace runs (503, with the item and the record).
pub struct Said(pub StatusCode, pub Value);
impl std::fmt::Debug for Said { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{} {}", self.0.as_u16(), self.1) } }
impl From<ApiError> for Said { fn from(ApiError(c, m): ApiError) -> Self { Said(c, crate::i18n::body(&m)) } }
impl From<Said> for ApiError { fn from(Said(c, v): Said) -> Self { ApiError(c, crate::i18n::heard(&v).unwrap_or_default()) } }
impl IntoResponse for Said { fn into_response(self) -> axum::response::Response { (self.0, Json(self.1)).into_response() } }

/// What the app of before is told of an answer recorded and not delivered within its request while the workspace runs (the
/// 503 of `answer`): it shows these words with "Retry", and the same request again gets the same record.
pub const RECORDED: crate::i18n::Text = text!("The answer is recorded and goes by itself once the agent answers — no need to send it again");

/// What the service keeps in memory of the inbox.
#[derive(Default)]
pub struct Inbox {
    /// By workspace: `inbox_v` of its last snapshot frame
    seen: Mutex<HashMap<String, Option<u64>>>,
    /// The workspaces whose states the pump asks at its next pass: their frames said something new
    wanted: Mutex<HashSet<String>>,
    /// By workspace: when its states were asked last
    looked: Mutex<HashMap<String, i64>>,
    /// When the closed records were pruned last
    pruned: Mutex<i64>,
    /// By workspace the hub's list does not name: when the core was asked whether it knows it
    gone: Mutex<HashMap<String, i64>>,
    /// By running workspace: since when the pump has seen it running (`starting`)
    pub(crate) since: Mutex<HashMap<String, i64>>,
    /// The workspaces whose work a pass has under way (`pass`)
    busy: Mutex<HashSet<String>>,
    /// Tests: a shorter wait of a pass for the work of its workspaces
    #[cfg(test)]
    pub(crate) wait: Mutex<Option<Duration>>,
    /// The pump is woken by a record made and by a frame that says something new — by frames at most once in `TICK`
    wake: tokio::sync::Notify,
    framed: Mutex<i64>,
}

// ---- the records ----

fn rows(app: &App, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<Entry> {
    app.store.inbox_rows(cond, p).unwrap_or_else(|e| { tracing::warn!("bots' inbox: {e:#}"); Vec::new() })
}
fn one(app: &App, n: i64) -> Option<Entry> { rows(app, "n = ?1", &[&n]).into_iter().next() }
fn by_rid(app: &App, bot: &str, rid: &str) -> Option<Entry> { rows(app, "bot = ?1 AND request_id = ?2", &[&bot, &rid]).into_iter().next() }
fn count(app: &App, cond: &str, p: &[&dyn rusqlite::ToSql]) -> (i64, i64) { app.store.inbox_count(cond, p).unwrap_or((0, 0)) }

/// The record as it is now, written; the apps are told — and "Inbox" is counted again when what it does not deliver changed. One
/// that has just become "not delivered" — from a state of a record under way, once a record (a card put back after a refused
/// "Retry" is no new one) — is told the owner by a push and to the channels (push.rs `undelivered`).
fn save(app: &Arc<App>, e: &mut Entry, was: &str, now: i64) {
    e.updated_at = now;
    // a run of a job is never "not delivered": no card, no push — its place is the history of its job (botjobs.rs); nor is the first turn
    // of a conversation the bot opened — its place is the conversation's entry (botthreads.rs)
    if event(e) && e.state == "failed" { e.state = "removed".into(); }
    if e.kind == OPENED {
        if e.state == "removed" && e.why.as_deref().is_some_and(|w| declined(w) || w == "off") { let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE n = ?1", &[&e.n]); }
        else if let Err(err) = app.store.inbox_put(e) { tracing::warn!("bots' inbox: record no. {} was not saved: {err:#}", e.n); }
        crate::botthreads::moved(app, e, now);
        return
    }
    if e.kind == ROOM || e.kind == FLOW {
        if let Err(err) = app.store.inbox_put(e) { tracing::warn!("bots' inbox: record no. {} was not saved: {err:#}", e.n); }
        if e.kind == ROOM { crate::roomrun::moved(app, e, now); } else { crate::flowrun::wake(app); }
        return
    }
    // … and one the adapter does not take by a word of its holds leaves no record, as the host's holds do (`launch`): its job decides,
    // and a term that waits is tried again later — no record a try, no word to the apps
    if e.run.is_some() && e.state == "removed" && e.why.as_deref().is_some_and(declined) {
        let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE n = ?1", &[&e.n]);
        crate::botjobs::moved(app, e, now);
        return
    }
    if let Err(err) = app.store.inbox_put(e) { tracing::warn!("bots' inbox: record no. {} was not saved: {err:#}", e.n); }
    // (the owner's list of the records shows no run of a job: the apps are told nothing of one)
    if e.run.is_none() { app.hub.bot_inbox_changed(&e.bot); }
    // (… nothing will come of a word of the messengers, a question of a bot's is answered: msgrun.rs)
    if via(e) || e.kind == "answer" { crate::msgrun::wake(app); }
    if was == "failed" || e.state == "failed" { crate::hub::refresh_derived(app.clone()); }
    if e.state == "failed" { crowd(app, &e.bot, now); }
    if e.state == "failed" && matches!(was, "waiting" | "delivering" | "queued") { crate::push::undelivered(app, e); }
    // … and what became of a run of a job goes to its run
    if e.run.is_some() { crate::botjobs::moved(app, e, now); }
}

/// `save`, for the tests of other modules (botjobs.rs).
#[cfg(test)]
pub(crate) fn save_for_tests(app: &Arc<App>, e: &mut Entry, was: &str) { save(app, e, was, now_ms()) }

/// "Not delivered" of bot `bot` past `FAILED_PER_BOT`, or past `FAILED_BYTES_PER_BOT` of bodies: the oldest go, and their
/// bodies with them.
fn crowd(app: &App, bot: &str, now: i64) {
    let _ = app.store.inbox_exec("UPDATE bot_inbox SET state = 'removed', why = 'crowded', done_at = ?2, updated_at = ?2, body = CASE WHEN preview IS NOT NULL THEN 'null' ELSE body END WHERE bot = ?1 AND state = 'failed' AND (n NOT IN (SELECT n FROM bot_inbox WHERE bot = ?1 AND state = 'failed' ORDER BY n DESC LIMIT ?3)
        OR n IN (SELECT n FROM (SELECT n, SUM(size) OVER (ORDER BY n DESC) AS total FROM bot_inbox WHERE bot = ?1 AND state = 'failed') WHERE total > ?4))", &[&bot, &now, &FAILED_PER_BOT, &FAILED_BYTES_PER_BOT]);
}

/// Whether `chat` is a conversation of bot `b` by its record: its common chat or one opened next to it — known whether its
/// workspace runs or not.
fn names(b: &Bot, chat: &str) -> bool { b.chat_session.as_deref() == Some(chat) || b.threads.iter().any(|t| t.session == chat) }

/// The kind of the record of the first turn of a conversation the bot opened (botthreads.rs).
pub(crate) const OPENED: &str = crate::botthreads::OPENED;
/// Whether record `e` is a word the owner has said in a messenger: msgrun.rs waits for how its turn ends.
fn via(e: &Entry) -> bool { e.preview.get("via").is_some() }
/// Whether record `e` is an event of the system, not the owner's record: a run of a job, the first turn of a conversation the bot
/// opened — never "not delivered", not in the owner's list and count, and the owner's records do not wait behind it.
fn event(e: &Entry) -> bool { e.run.is_some() || e.kind == OPENED || e.kind == ROOM || e.kind == FLOW }
/// The owner's records, as a condition of the table (`event` is not).
const OWNERS: &str = "run IS NULL AND kind NOT IN ('opened', 'room', 'flow')";
/// The kind of the record of a step of a workflow that is a bot (flowbot.rs): an event of the system as `OPENED` is — never "not delivered", no word of it in the
/// owner's list, and none of his waits behind it —; to the adapter it is a message as his own are. Asked how its turn ended, as a turn of a room is. It wakes no
/// workspace (botwake.rs): a workflow does not.
pub(crate) const FLOW: &str = "flow";
/// Whether the end of its turn is somebody's to read: a room's, a messenger's, a workflow's.
fn read_by_us(e: &Entry) -> bool { e.kind == ROOM || e.kind == FLOW || via(e) }
/// The kind of the record of a turn of a room (roomrun.rs): an event of the system as `OPENED` is — never "not delivered", no word of it in the owner's
/// list —, made before the bot has a chat for the room (`chat` — `room:<room>` until then), and asked how its turn ended, as a run is.
pub(crate) const ROOM: &str = "room";
pub(crate) fn names_of(b: &Bot, chat: &str) -> bool { names(b, chat) }

fn short(id: &str) -> String { id.chars().take(8).collect() }

/// The message as agentd's route of the inbox takes it (agentd botinbox.rs `content_of`, the same limits): a text — one
/// block of it; blocks of text and of pictures in base64 of the four kinds the app sends, each rebuilt of its known fields;
/// something to say. With its size.
pub fn content_of(v: Option<&Value>) -> Result<(Value, i64), String> {
    let blocks: Vec<Value> = match v {
        Some(Value::String(t)) => vec![json!({ "type": "text", "text": t })],
        Some(Value::Array(a)) if a.len() <= BLOCKS_MAX => a.clone(),
        Some(Value::Array(_)) => return Err(said!("a message has {BLOCKS_MAX} blocks at most").into()),
        _ => return Err(said!("content must be text or the blocks of a message").into()),
    };
    let (mut out, mut chars, mut said) = (Vec::new(), 0usize, false);
    for b in blocks {
        match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                let t = b.get("text").and_then(|t| t.as_str()).ok_or(t!("a text block has no text"))?;
                chars += t.chars().count();
                said |= !t.trim().is_empty();
                out.push(json!({ "type": "text", "text": t }));
            }
            Some("image") => {
                let s = b.get("source").ok_or(t!("an image block has no source"))?;
                let kind = s.get("media_type").and_then(|m| m.as_str()).filter(|m| IMAGE_TYPES.contains(m)).ok_or(t!("an image must be png, jpeg, gif or webp"))?;
                let data = s.get("data").and_then(|d| d.as_str()).filter(|d| s.get("type").and_then(|t| t.as_str()) == Some("base64") && !d.is_empty() && d.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))).ok_or(t!("an image must be base64"))?;
                said = true;
                out.push(json!({ "type": "image", "source": { "type": "base64", "media_type": kind, "data": data } }));
            }
            _ => return Err(said!("a message has only text and image blocks").into()),
        }
    }
    if chars > TEXT_MAX { return Err(said!("the message is longer than {TEXT_MAX} characters").into()) }
    if !said { return Err(said!("the message is empty").into()) }
    let all = Value::Array(out);
    let size = all.to_string().len();
    if size > CONTENT_MAX { return Err(said!("the message is over {} MiB", CONTENT_MAX / 1024 / 1024).into()) }
    Ok((all, size as i64))
}

/// What a record of `kind` with `body` shows of its words, kept with it when it is made (`preview`): the text of a message
/// (at most `PREVIEW_MAX`; `cut` — it was longer), how many pictures (`images`) and what files came with it (`files`: chatfiles.rs — his words stand here, not what is
/// written behind them for the model); of an answer, the option's label or the
/// owner's words, and its item, question and option. Its body — pictures are megabytes — is read only to deliver it.
pub(crate) fn preview_of(kind: &str, body: &Value) -> Value {
    let text: String = if kind == "answer" {
        body.get("label").and_then(|l| l.as_str()).or_else(|| body.pointer("/sent/text").and_then(|t| t.as_str())).unwrap_or("").to_string()
    } else {
        body["content"].as_array().map(|a| a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n")).unwrap_or_default()
    };
    let images = body["content"].as_array().map(|a| a.iter().filter(|b| b["type"] == "image").count()).unwrap_or(0);
    // (a turn of a room: whose word it is — botwake.rs reads it here, no body)
    if kind == ROOM { return json!({ "text": "", "by": body["by"] }) }
    // (a run of a job the bot set: its job's name and number)
    let (text, files) = if kind == "job" { (body.pointer("/job/name").and_then(|t| t.as_str()).unwrap_or("").to_string(), vec![]) } else if kind == "answer" { (text, vec![]) } else { crate::chatfiles::shown(&text) };
    let text = if body["via"].is_string() { crate::msgtext::shown(&text) } else { text };
    let mut v = json!({ "text": text.chars().take(PREVIEW_MAX).collect::<String>() });
    if body["via"].is_string() { v["via"] = body["via"].clone(); }
    if let Some(j) = body.pointer("/job/id") { v["job"] = j.clone(); }
    if text.chars().count() > PREVIEW_MAX { v["cut"] = json!(true); }
    if images > 0 { v["images"] = json!(images); }
    if !files.is_empty() { v["files"] = json!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>()); }
    if kind == "answer" {
        v["item"] = body["item"].clone();
        v["ask"] = body.pointer("/sent/ask").cloned().unwrap_or(Value::Null);
        if let Some(o) = body.pointer("/sent/option") { v["option"] = o.clone(); }
        // the title of its item: an answer whose conversation is not known is shown at its item's card
        if let Some(t) = body.get("item_title").and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, CHAT_TITLE_MAX)).filter(|t| !t.is_empty()) { v["item_title"] = json!(t); }
    }
    v
}

/// The title of conversation `chat` of bot `b`, as the records of the inbox name it (`chat_title`): the owner's name or the
/// title of its record in the hub's snapshot while its workspace runs, else the title the bot's record keeps of it
/// (`threads[].title`, given when it was opened) — one line of at most `CHAT_TITLE_MAX`, the workspace's words as text. None —
/// the bot's common chat (`common` is its word), or none known.
pub(crate) fn chat_title(app: &App, b: &Bot, chat: &str) -> Option<String> {
    if chat.is_empty() || b.chat_session.as_deref() == Some(chat) { return None }
    let live = app.hub.record_of(&b.workspace, chat).and_then(|r| ["label", "title"].iter().find_map(|k| r.get(*k).and_then(|t| t.as_str()).filter(|t| !t.trim().is_empty()).map(str::to_string)));
    let kept = b.threads.iter().find(|t| t.session == chat).and_then(|t| t.title.clone());
    live.or(kept).map(|t| crate::botitems::line(&t, CHAT_TITLE_MAX)).filter(|t| !t.is_empty())
}

/// Record `e` as the app reads it (`public`), its conversation named as bot `b` has it now (`chat_title`): the title kept with the
/// record when it was made is the name of before.
fn titled(app: &App, b: &Bot, e: &Entry) -> Value {
    let mut v = public(e);
    if let Some(t) = chat_title(app, b, &e.chat) { v["chat_title"] = json!(t); }
    v
}
/// What record `e` shows of its words: its preview — a record of before, without one, from its body.
fn preview(e: &Entry) -> Value { if e.preview.is_object() { e.preview.clone() } else { preview_of(&e.kind, &e.body) } }

/// A record as the app reads it: not its body (pictures are megabytes), its words.
pub fn public(e: &Entry) -> Value {
    let mut v = json!({ "n": e.n, "bot": e.bot, "workspace": e.workspace, "chat": e.chat, "kind": e.kind, "state": e.state, "tries": e.tries, "created_at": e.created_at, "updated_at": e.updated_at });
    if e.state == "waiting" { v["next_at"] = json!(e.next_at); }
    if let Some(w) = &e.why { v["why"] = json!(w); }
    if let Some(w) = &e.error { v["error"] = json!(w); }
    if e.legacy { v["legacy"] = json!(true); }
    if let Some(t) = e.done_at { v["done_at"] = json!(t); }
    if let Some(r) = e.retry_of { v["retry_of"] = json!(r); }
    if let Some(s) = &e.scheduled { v["scheduled"] = json!(s); }
    if let Some(r) = &e.request_id { v["request_id"] = json!(r); }
    if e.common { v["common"] = json!(true); }
    if let Value::Object(p) = preview(e) { for (k, x) in p { v[k.as_str()] = x; } }
    v
}

/// Whether an earlier record of the conversation of `e` (bot and chat) is open: `e` waits behind it — one of the owner's behind no run
/// of a job.
fn ahead(app: &App, e: &Entry) -> bool { count(app, &format!("bot = ?1 AND chat = ?2 AND n < ?3 AND state IN ('waiting', 'delivering'){}", if !event(e) { format!(" AND {OWNERS}") } else { String::new() }), &[&e.bot, &e.chat, &e.n]).0 > 0 }

/// Room for a new record of `size` bytes of bot `b`: within `PER_BOT`, `PER_WORKSPACE`, `BYTES_PER_WORKSPACE` — otherwise the
/// refusal in words (409).
fn room(app: &App, b: &Bot, size: i64) -> Result<(), ApiError> {
    let full = |m: String| Err(ApiError(StatusCode::CONFLICT, m.into()));
    // (the runs of the jobs have a count of their own: `launch`)
    if count(app, &format!("bot = ?1 AND {OWNERS} AND {OPEN}"), &[&b.id]).0 >= PER_BOT { return full(t!("the bot “{}” already has {PER_BOT} messages waiting for delivery — the new one was not recorded: wait until they go, or remove the extra ones", b.name)) }
    let (n, bytes) = count(app, &format!("workspace = ?1 AND {OWNERS} AND {OPEN}"), &[&b.workspace]);
    if n >= PER_WORKSPACE { return full(t!("the workspace {} already has {PER_WORKSPACE} messages to its bots waiting for delivery — the new one was not recorded", b.workspace)) }
    if bytes + size > BYTES_PER_WORKSPACE { return full(t!("the messages to the bots of the workspace {} waiting for delivery would take more than {} MiB — the new one was not recorded", b.workspace, BYTES_PER_WORKSPACE / 1024 / 1024)) }
    Ok(())
}

/// A new record of bot `b`, as the table has it then, and whether it is new: the bot's record of this request_id, when it
/// has one already (two requests with it at once — the second gets the first's, as it is). `claim` — the owner's request
/// tries it itself: made claimed (`delivering`) when the workspace runs, so that the pump never takes that try. Waiting
/// otherwise — for the workspace (`stopped`), for the pump —, and waiting whatever `claim` says when an earlier record of its
/// conversation is still open (`behind`, store.rs `inbox_insert`).
#[allow(clippy::too_many_arguments)]
fn record(app: &Arc<App>, b: &Bot, chat: &str, kind: &str, body: Value, rid: Option<String>, size: i64, retry_of: Option<i64>, scheduled: Option<String>, now: i64, claim: bool) -> Result<(Entry, bool), ApiError> { record_run(app, b, chat, kind, body, rid, size, retry_of, scheduled, now, claim, None) }

/// `record`, of run `run` of a job (botjobs.rs) when one is given.
#[allow(clippy::too_many_arguments)]
fn record_run(app: &Arc<App>, b: &Bot, chat: &str, kind: &str, body: Value, rid: Option<String>, size: i64, retry_of: Option<i64>, scheduled: Option<String>, now: i64, claim: bool, run: Option<i64>) -> Result<(Entry, bool), ApiError> {
    let running = app.hub.running().contains(&b.workspace);
    let mut preview = preview_of(kind, &body);
    // (the title of its conversation as it is now: kept with the record)
    if let Some(t) = chat_title(app, b, chat) { preview["chat_title"] = json!(t); }
    let e = Entry { n: 0, workspace: b.workspace.clone(), bot: b.id.clone(), chat: chat.to_string(), kind: kind.into(), body, request_id: rid, state: if claim && running { "delivering" } else { "waiting" }.into(), tries: 0, next_at: now, why: (!running).then(|| "stopped".to_string()), error: None, legacy: false,
        created_at: now, updated_at: now, done_at: None, retry_of, scheduled, size, heard_at: None, preview, common: kind != "answer" && b.chat_session.as_deref() == Some(chat), run, ends: false };
    let unsaved = |err: String| ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("the bot's inbox: the record was not saved: {err}").into());
    let Some(n) = app.store.inbox_insert(&e).map_err(|err| unsaved(format!("{err:#}")))? else {
        return e.request_id.as_deref().and_then(|rid| by_rid(app, &b.id, rid)).map(|e| (e, false)).ok_or_else(|| unsaved(t!("it was not read back").into()))
    };
    let e = one(app, n).ok_or_else(|| unsaved(t!("it was not read back").into()))?;
    // a workspace that does not run: whether the host wakes it for this record, and a pass of the wakes at once (botwake.rs)
    let e = if running { e } else { crate::botwake::recorded(app, e, b, now) };
    if !event(&e) { app.hub.bot_inbox_changed(&b.id); }
    app.bots.inbox.wake.notify_one();
    Ok((e, true))
}

// ---- one try ----

/// How a try of an answer has the bot's lock (one request of a bot to its workspace at a time): the caller holds it (the
/// owner's route), takes it, or — the pump — takes it only when it is free: a held one puts the record off (`Step::Busy`).
#[derive(Clone, Copy)]
enum Lock { Held, Take, Try }

/// What one try of a record came to.
enum Step {
    /// a message in the queue of its conversation; taken by its engine already — with how its turn ended, when the adapter says it
    Queued,
    Taken(Option<Turn>),
    /// an answer the adapter took: its answer for the app
    Took(Value),
    /// gone the way of before: one prompt, no number
    Legacy,
    /// refused by what it is: not again (the refusal for the owner's request, the word)
    Refused(ApiError, &'static str),
    /// it may have reached the bot: not again
    Unknown(String),
    /// the owner took it out of its conversation's queue
    Removed,
    /// the adapter knows its number with another message (a base of the service put back from its copy gave it again): it
    /// is recorded anew under a new number (`renumber`)
    Renumber,
    /// a try that did not go: again after its pause
    Failed(String),
    /// the adapter was not asked what became of a try cut off (`ask`): asked again after the pause, as a try
    Unasked(String),
    /// a delivery whose answer did not come (or came as the core's 5xx): it may have reached the adapter — again after the
    /// pause, as a try; at the end of the tries the adapter is asked by the number before it is "not delivered"
    Maybe(String),
    /// asked at the end of the tries, the adapter does not know the number: "not delivered" (`tries` or `expired`)
    Final,
    /// the bot's lock is held (its route at work): the pump puts the record off a beat, no try spent
    Busy,
    /// not now, and no try spent: the word (`WAITS`) and its words
    Held(&'static str, String),
    /// the host's wake of its stopped workspace did not go (botwake.rs): a try, and its last one is "not delivered" `start`
    Unstarted(String),
    /// a run of a job the bot set the adapter does not take, by its word (`DECLINED`: the bot's pause, "Stop everything", its day
    /// budget, the core's spending stop), or an adapter that does not know such runs (`adapter`): closed, no try — its job decides
    Declined(String),
}

/// The adapter's words of a run of a job it does not take (agentd botinbox.rs `deliver_route`), and what the owner reads of each.
pub const DECLINED: [(&str, crate::i18n::Text); 4] = [("paused", text!("the bot is paused")), ("stop_all", text!("“Stop everything” is on for the bot")), ("budget", text!("the bot's daily budget is used up")), ("spending", text!("the core has stopped the workspace's spending (the “stop” of the spending limit)"))];
/// Whether `why` closes a run of a job by a word of the adapter's holds (`DECLINED`) or by an adapter of before (`adapter`): its job
/// decides (botjobs.rs `not_taken`).
pub(crate) fn declined(why: &str) -> bool { why == "adapter" || DECLINED.iter().any(|(d, _)| *d == why) }
const NO_JOBS: crate::i18n::Text = text!("the workspace does not know the bots' jobs (its agentd is of an older version) — update it");

/// Whether workspace `ws` is starting at `now`: the hub has no subscription to it yet, or the pump first saw it running less
/// than `START_MS` ago (one it has not seen yet: from now).
fn starting(app: &App, ws: &str, now: i64) -> bool {
    if !app.hub.listening(ws) { return true }
    let since = *app.bots.inbox.since.lock().unwrap_or_else(|p| p.into_inner()).entry(ws.to_string()).or_insert(now);
    now - since < START_MS
}

/// The adapter of a workspace as a try finds it, once in a pass: its health; Err — not now: `true` — the workspace does not
/// run (no try spent), `false` — its adapter does not answer (a try).
type Ready = HashMap<String, Result<Value, (bool, crate::i18n::Said)>>;

async fn ready(app: &App, ws: &str, cache: &mut Ready) -> Result<Value, (bool, crate::i18n::Said)> {
    if let Some(r) = cache.get(ws) { return r.clone() }
    let r = match bots::reachable(app, ws).await {
        Ok(h) => Ok(h),
        Err(ApiError(_, m)) if m == bots::STOPPED => Err((true, m)),
        Err(ApiError(_, m)) => Err((false, m)),
    };
    cache.insert(ws.to_string(), r.clone());
    r
}

/// One try of record `e`, claimed (`delivering`). `locked` — the bot's lock is held already (the owner's answer, under its
/// route's lock); otherwise an answer takes it: one request of a bot to its workspace at a time.
async fn try_one(app: &Arc<App>, e: &mut Entry, cache: &mut Ready, lock: Lock, now: i64) -> Step {
    // (gone is a bot that is not in the list; a list that does not read says nothing of it, and the record waits for the repair)
    let b = match bots::one(app, &e.bot) { Ok(b) => b, Err(err) if err.0 == StatusCode::NOT_FOUND => return Step::Refused(err, "refused"), Err(ApiError(_, w)) => return Step::Held("unreadable", w.into()) };
    if !app.hub.running().contains(&e.workspace) { return Step::Held("stopped", bots::STOPPED.into()) }
    if e.kind != "answer" && e.kind != ROOM && !names(&b, &e.chat) { return Step::Refused(ApiError(StatusCode::CONFLICT, said!("the bot no longer has the chat {} open — the message was not delivered", short(&e.chat)).into()), "closed") }
    // the first turn of a conversation the bot opened, while it waits here: the owner's switch "open chats" off takes it away, and the
    // conversation's entry waits (botthreads.rs `first`)
    if e.kind == OPENED && !b.requests_allowed.kind(crate::botthreads::OPEN) { return Step::Declined("off".into()) }
    // (an edit that writes them now, under the bot's lock, is over in a moment: a beat, not the wait for the hub's look)
    if bots::settings_behind(app, &b) { return if !matches!(lock, Lock::Held) && bots::file_behind(app, &b) && app.bots.of(&b.id).try_lock().is_err() { Step::Busy } else { Step::Held("settings", t!("the bot's settings are not in the workspace yet").into()) } }
    // … nor to a conversation whose new sign-in — or the bot's new engine, for the main chat — is owed and not asked yet: the owner's
    // word it was ordered for goes on it — two minutes at most, then it goes, and the switch after its turn (botaccount.rs `holds`)
    if let Some((why, w)) = crate::botaccount::holds(app, &b, &e.chat, now) { return Step::Held(why, w) }
    // an adapter that does not answer: a try — unless its workspace is starting, which costs nothing but time
    // (a run of a job the bot set: an adapter that does not answer holds it as a stopped workspace does — nothing went, and its job
    // decides: botjobs.rs)
    let health = match ready(app, &e.workspace, cache).await { Ok(h) => h, Err((true, m)) => return Step::Held("stopped", m.into()), Err((false, m)) if starting(app, &e.workspace, now) => return Step::Held("starting", m.into()), Err((false, m)) if matches!(e.kind.as_str(), "job" | OPENED | ROOM) => return Step::Held("silent", m.into()), Err((false, m)) => return Step::Failed(m.into()) };
    // a try cut off: the adapter is asked by the number first — it may have the message; it does not know it — it goes now
    if e.why.as_deref() == Some("ask") && e.kind != "answer" {
        if health.get("bot_inbox").and_then(|v| v.as_u64()).unwrap_or(0) < 1 { return Step::Unknown(UNASKED.into()) }
        match asked(app, e).await {
            Ok(Some(step)) => return step,
            // asked at the end of its tries or of its day (`settle`): it does not know it — that is the end
            Ok(None) if e.tries >= TRIES || now_ms() - e.created_at >= DAY_MS => return Step::Final,
            Ok(None) => {}
            Err(m) => return Step::Unasked(m),
        }
    }
    // (the files that came with a word of a messenger lie there first)
    match crate::msgfiles::ready(app, e, now).await { crate::msgfiles::Ready::Goes => {} crate::msgfiles::Ready::Held(w) => return Step::Held("files", w), crate::msgfiles::Ready::Nothing(w) => return Step::Refused(ApiError(StatusCode::CONFLICT, w.into()), "refused") }
    // the route goes past the core's check of its spending limits (a prompt has it): the service asks it itself
    if let Some(m) = crate::botitems::day_limit(app, &e.workspace).await { return Step::Held("budget", m.words) }
    if e.kind == "answer" {
        let n = e.body["item"].as_u64().unwrap_or(0);
        let mutex = app.bots.of(&b.id);
        let _one = match lock { Lock::Held => None, Lock::Take => Some(mutex.lock().await), Lock::Try => match mutex.try_lock() { Ok(g) => Some(g), Err(_) => return Step::Busy } };
        return match crate::botitems::deliver_answer(app, &b, n, &e.body["sent"], &health).await {
            crate::botitems::Answered::Took(v) => Step::Took(v),
            crate::botitems::Answered::Refused(err) => Step::Refused(err, "refused"),
            crate::botitems::Answered::Lost(m) => Step::Failed(m),
        }
    }
    // a run of a job the bot set goes only to an adapter that knows it: never the way of before — it would come as the owner's word
    if e.kind == "job" && health.get("bot_jobs").and_then(|v| v.as_u64()).unwrap_or(0) < 1 { return Step::Declined("adapter".into()) }
    // … and so does the first turn of a conversation the bot opened
    if e.kind == OPENED && health.get("bot_opened").and_then(|v| v.as_u64()).unwrap_or(0) < 1 { return Step::Declined("adapter".into()) }
    if e.kind == ROOM {
        if health.get("bot_rooms").and_then(|v| v.as_u64()).unwrap_or(0) < 1 { return Step::Declined("adapter".into()) }
        // the limit of the sign-in is known: the turn waits here — at the adapter all that wait begin at the same moment
        if let Some(until) = crate::roomrun::limited(app, &b, &e.chat, now) { return Step::Held("limit", t!("the sign-in's limit until {}", crate::routines::owner_when(app, until / 1000))) }
        // the bot's chat for this room, opened now when there is none, and the words of the turn, written into the record and never changed again
        use crate::roomrun::No;
        match crate::roomrun::lay(app, &b, e, now).await {
            // (nobody has answered whether the chat goes over to the bot's engine: asked once more, and then it goes on the one it has)
            Ok(()) => if !crate::botaccount::room_follows(app, &b, &e.chat, &health).await && e.tries == 0 { return Step::Failed(t!("the core did not answer about the change of engine").into()) },
            Err(No::Over) => return Step::Removed,
            Err(No::Asked) => return match asked(app, e).await { Ok(Some(step)) => step, Ok(None) => Step::Removed, Err(m) => Step::Unasked(m) },
            Err(No::Held(why, w)) => return Step::Held(why, w),
            Err(No::Again(w)) => return Step::Failed(w),
            Err(No::Refused(w)) => return Step::Refused(ApiError(StatusCode::CONFLICT, w.into()), "refused"),
        }
    }
    // (without a number nobody would ever say how its turn has ended)
    if e.kind == FLOW && ["bot_inbox", "bot_inbox_ends"].iter().any(|k| health.get(*k).and_then(|v| v.as_u64()).unwrap_or(0) < 1) { return Step::Declined("adapter".into()) }
    if health.get("bot_inbox").and_then(|v| v.as_u64()).unwrap_or(0) < 1 { return legacy(app, e).await }
    // (`at` — when the record was written: the pause of "Stop everything" holds the owner's word written before it, whenever
    // it comes — agentd botpause.rs; an adapter of before reads no such field)
    let mut body = json!({ "n": e.n, "chat": e.chat, "content": e.body["content"], "kind": if e.kind == FLOW { "message" } else { &e.kind }, "at": e.created_at });
    if e.kind == "job" { body["job"] = e.body["job"].clone(); }
    if e.kind == OPENED { body["opened"] = e.body["opened"].clone(); }
    // (whose word the turn is; and to the core alone: the room says itself what came of it)
    if e.kind == ROOM { body["by"] = e.body["by"].clone(); body["at"] = e.body["at"].clone(); body["silent"] = json!(true); }
    // (a run whose result goes nowhere: the end of its turn is told to nobody — agentd botinbox.rs; an adapter of before reads no such field)
    if e.run.is_some() && e.body.get("result_to").and_then(|r| r.as_str()) == Some("none") { body["result_to"] = json!("none"); }
    match crate::botitems::ask_for(app, reqwest::Method::POST, &format!("/projects/{}/bots/{}/inbox", e.workspace, e.bot), Some(&body), 64 * 1024, INBOX_WAIT).await {
        Ok(v) => match (v.get("state").and_then(|s| s.as_str()), v.get("why").and_then(|w| w.as_str())) {
            (Some("queued"), _) => Step::Queued,
            (Some("taken"), _) => Step::Taken(turn_of(&v)),
            (Some("dropped"), Some("unknown")) => Step::Unknown(UNKNOWN.into()),
            (Some("dropped"), Some("closed")) => Step::Refused(ApiError(StatusCode::CONFLICT, CLOSED.into()), "closed"),
            (Some("dropped"), Some("removed")) => Step::Removed,
            // a run of a job the bot set, not taken — by a word of the list
            (Some("declined"), Some(w)) if matches!(e.kind.as_str(), "job" | OPENED | ROOM) => Step::Declined(DECLINED.iter().find(|(d, _)| *d == w).map(|(d, _)| d.to_string()).unwrap_or_else(|| "declined".into())),
            _ => Step::Maybe(t!("the workspace answered in an unexpected form").into()),
        },
        // a core of before does not let the route through: the request reached no adapter — the way of before
        Err((_, why)) if crate::botitems::core_knows_not(&why) => legacy(app, e).await,
        Err((409, why)) if crate::i18n::WORDS.told(crate::botitems::adapters_words(why.en()), "is taken by another message") => Step::Renumber,
        Err((400 | 409, why)) => Step::Refused(ApiError(StatusCode::CONFLICT, crate::botitems::adapters_words(why.now()).to_string().into()), "refused"),
        // no answer, or the adapter's (the core's) 5xx: the request may have reached it — a delivery of the number again is one
        Err((code, why)) if code == 0 || code >= 500 => Step::Maybe(crate::botitems::adapters_words(why.now()).to_string()),
        Err((_, why)) => Step::Failed(crate::botitems::adapters_words(why.now()).to_string()),
    }
}

const UNKNOWN: crate::i18n::Text = text!("the message may have reached the bot: the engine did not answer the request — check the bot's answer");
const UNASKED: crate::i18n::Text = text!("the sending was interrupted, and the workspace says nothing of message numbers (its agent has no host inbox) — the message may have reached the bot: check its answer");
const SILENT: crate::i18n::Text = text!("for 7 days the workspace has not said what became of the message — it may have reached the bot: check its answer");
/// "Remove" of what the adapter has in a workspace that does not run (`dismiss`).
const QUEUED_OUT: crate::i18n::Text = text!("the record was removed from the inbox; if the message is in the chat's queue, it goes once the workspace starts");

/// What the adapter says of the number of record `e` (`GET …/bots/{id}/inbox?n=`), as a step; None — it does not know it.
async fn asked(app: &App, e: &Entry) -> Result<Option<Step>, String> {
    let v = crate::botitems::ask_for(app, reqwest::Method::GET, &format!("/projects/{}/bots/{}/inbox?n={}", e.workspace, e.bot, e.n), None, STATES_MAX, INBOX_WAIT).await.map_err(|(_, why)| crate::botitems::adapters_words(why.now()).to_string())?;
    Ok(states_of(&v, &HashSet::from([e.n])).remove(&e.n).map(|(s, w, t)| word(&s, w.as_deref(), t)))
}

/// The adapter's answer of the states (agentd botinbox.rs `states_route`), as far as it may be taken: only the numbers
/// asked (`asked`), only the words of its lists — and of one `taken`, how its turn ended (`turn_of`).
fn states_of(v: &Value, asked: &HashSet<i64>) -> HashMap<i64, (String, Option<String>, Option<Turn>)> {
    v.get("states").and_then(|s| s.as_array()).map(|a| a.iter().take(ASK_MAX).filter_map(|s| {
        let n = s.get("n")?.as_i64().filter(|n| asked.contains(n))?;
        let state = s.get("state")?.as_str().filter(|x| SAID.contains(x))?.to_string();
        let why = s.get("why").and_then(|w| w.as_str()).filter(|w| DROPS.contains(w)).map(str::to_string);
        let turn = if state == "taken" { turn_of(s) } else { None };
        (state != "dropped" || why.is_some()).then_some((n, (state, why, turn)))
    }).collect()).unwrap_or_default()
}

/// How the turn of a number `taken` ended, by the adapter's word of it (`{turn, turn_at?, text?}`): None — it says nothing of it (an
/// adapter of before: the record is delivered, and nothing waits); a word not known — `unknown`; its moment within reason; the start
/// of its last message as the owner reads the texts of the items — one line, `SAID_MAX` (none of a quiet turn).
fn turn_of(s: &Value) -> Option<Turn> {
    let how = s.get("turn")?.as_str()?;
    let how = if how == RUNNING || TURNS.contains(&how) { how } else { "unknown" };
    let at = s.get("turn_at").and_then(|a| a.as_i64()).filter(|a| (0..=9_007_199_254_740_991).contains(a));
    let said = s.get("text").and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, SAID_MAX)).filter(|t| !t.is_empty() && !matches!(how, "quiet" | RUNNING));
    let seq = |k: &str| s.get(k).and_then(|a| a.as_i64()).filter(|a| (1..=9_007_199_254_740_991).contains(a));
    Some(Turn { how: how.to_string(), at, said, user: seq("user"), result: seq("result") })
}

/// The adapter's word of a number, as a step of its record: `queued` — it has it; `taken` — delivered (with how its turn ended,
/// when it says it); `dropped` — `refused` (its engine did not take it) or `lost`: a try, and it goes again; `unknown` — "not
/// delivered", it may have reached the bot; `closed` — "not delivered", the conversation is no longer the bot's; `removed` —
/// the owner took it out of the queue.
fn word(state: &str, why: Option<&str>, turn: Option<Turn>) -> Step {
    match (state, why) {
        ("queued", _) => Step::Queued,
        ("taken", _) => Step::Taken(turn),
        (_, Some("refused")) => Step::Failed(t!("the engine did not take the message 3 times in a row").into()),
        (_, Some("unknown")) => Step::Unknown(UNKNOWN.into()),
        (_, Some("closed")) => Step::Refused(ApiError(StatusCode::CONFLICT, CLOSED.into()), "closed"),
        (_, Some("removed")) => Step::Removed,
        _ => Step::Failed(t!("the message got lost in the workspace").into()),
    }
}
const CLOSED: crate::i18n::Text = text!("the bot no longer has the chat open — the message was not delivered");

/// The way of before (an adapter or a core without the inbox), no number: the way of before of what came in — a scheduled
/// message as scheduled ones went (scheduled.rs `deliver`: a stopped conversation resumed, a busy one's queue), a message as
/// the app sent it (`as_the_app`) —, one try only: another might give it twice. The record says so before it goes: a restart
/// of the service in the middle of it may not know.
async fn legacy(app: &Arc<App>, e: &mut Entry) -> Step {
    e.legacy = true;
    let was = e.state.clone();
    save(app, e, &was, now_ms());
    let content = e.body["content"].clone();
    let went = if e.kind == "scheduled" { crate::scheduled::deliver(app, &e.workspace, &e.chat, &content).await.map(|_| ()) } else { as_the_app(app, &e.workspace, &e.chat, &content).await };
    match went {
        Ok(()) => Step::Legacy,
        Err(err) => Step::Refused(ApiError(StatusCode::BAD_GATEWAY, said!("the message was not sent (the workspace has no host inbox — one try only): {}", crate::chanfmt::mask_secrets(&format!("{err:#}")).chars().take(300).collect::<String>()).into()), "legacy"),
    }
}

/// A message to conversation `chat` of workspace `ws` the way the app sent it before the inbox (Chat.svelte `send`): the
/// conversation asked; one with no process — not one asleep, which the adapter wakes itself — resumed and waited for (10 s
/// at most, as the app waits); then the prompt.
async fn as_the_app(app: &App, ws: &str, chat: &str, content: &Value) -> anyhow::Result<()> {
    let path = format!("/projects/{ws}/sessions/{chat}");
    let info = app.core_get(&path).await?;
    let alive = |v: &Value| v.pointer("/info/alive").and_then(|a| a.as_bool()) == Some(true);
    if !alive(&info) && info.pointer("/info/asleep").and_then(|a| a.as_bool()) != Some(true) {
        app.core_post(&format!("/projects/{ws}/sessions"), &json!({ "resume": chat })).await?;
        for _ in 0..20 { if app.core_get(&path).await.is_ok_and(|v| alive(&v)) { break } tokio::time::sleep(Duration::from_millis(500)).await; }
    }
    app.core_post(&format!("{path}/prompt"), &json!({ "content": content })).await?;
    Ok(())
}

/// How long a record that waits for `why` waits at most: a day — a turn of a room that waits for a known usage limit of the sign-in, a week and a day (the longest
/// limit is a week's; at the adapter such a wait has no term either).
fn term(e: &Entry, why: &str) -> i64 { if e.kind == ROOM && why == "limit" { 8 * DAY_MS } else { DAY_MS } }

/// Record `e` after its try (`step`), written. `sync` — the try was made within the owner's own request, which gets a refusal
/// by meaning as it is: the record goes then. The refusal, when it is one for the owner's request. A record that is open no
/// more wakes the pump: the next one of its conversation may go.
fn settle(app: &Arc<App>, e: &mut Entry, step: &Step, sync: bool, now: i64) -> Option<ApiError> {
    let refused = settled(app, e, step, sync, now);
    if refused.is_some() || !matches!(e.state.as_str(), "waiting" | "delivering") { app.bots.inbox.wake.notify_one(); }
    refused
}
fn settled(app: &Arc<App>, e: &mut Entry, step: &Step, sync: bool, now: i64) -> Option<ApiError> {
    let was = e.state.clone();
    let fail = |e: &mut Entry, why: &str, words: String| { e.state = "failed".into(); e.why = Some(why.into()); e.error = Some(words); e.done_at = Some(now); };
    match step {
        Step::Queued => { e.state = "queued".into(); e.why = None; e.error = None; e.heard_at = Some(now); }
        // (a run's record its engine has waits for how its turn ended while the adapter says it runs — one of before says nothing: the
        // run stays delivered, as it was)
        Step::Taken(t) => { e.state = "delivered".into(); e.why = None; e.error = None; e.done_at = Some(now); e.ends = read_by_us(e) || e.run.is_some() && t.as_ref().is_some_and(|t| t.how == RUNNING); if read_by_us(e) { app.bots.inbox.wanted.lock().unwrap_or_else(|p| p.into_inner()).insert(e.workspace.clone()); app.bots.inbox.wake.notify_one(); } }
        Step::Legacy | Step::Took(_) => { e.state = "delivered".into(); e.why = None; e.error = None; e.done_at = Some(now); }
        Step::Removed => { e.state = "removed".into(); e.why = Some("removed".into()); e.done_at = Some(now); }
        Step::Declined(w) => {
            e.state = "removed".into(); e.why = Some(w.clone()); e.done_at = Some(now);
            e.error = Some(if w == "adapter" && e.kind == ROOM { t!("The workspace does not know rooms. Update it").into() } else if w == "adapter" { NO_JOBS.to_string() } else { DECLINED.iter().find(|(d, _)| d == w).map(|(_, words)| words.to_string()).unwrap_or_else(|| t!("the workspace did not take the job's run").into()) });
        }
        // (taken care of before: `attempt`)
        Step::Renumber => { e.state = "waiting".into(); e.next_at = now; }
        Step::Busy => { e.state = "waiting".into(); e.next_at = now + TICK.as_millis() as i64; }
        Step::Unknown(w) => fail(e, "unknown", w.clone()),
        Step::Refused(err, why) => {
            if sync && e.tries == 0 { let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE n = ?1", &[&e.n]); app.hub.bot_inbox_changed(&e.bot); return Some(ApiError(err.0, err.1.clone())) }
            fail(e, why, err.1.clone().into());
        }
        // the end of the tries of a delivery that may have reached the adapter: it is asked by the number first (`ask`)
        Step::Maybe(w) if e.tries + 1 >= TRIES || now - e.created_at >= DAY_MS => {
            e.tries += 1;
            e.state = "waiting".into(); e.why = Some("ask".into()); e.error = Some(crate::chanfmt::mask_secrets(w).chars().take(300).collect()); e.next_at = now;
        }
        Step::Final => { let words = e.error.clone().unwrap_or_else(|| t!("the workspace did not take it within a day").into()); fail(e, if e.tries >= TRIES { "tries" } else { "expired" }, words) }
        Step::Failed(w) | Step::Unasked(w) | Step::Maybe(w) => {
            e.tries += 1;
            let words = crate::chanfmt::mask_secrets(w).chars().take(300).collect::<String>();
            if e.tries >= TRIES { fail(e, "tries", words) } else if now - e.created_at >= DAY_MS { fail(e, "expired", words) } else {
                // (the adapter not asked: it is asked again)
                e.state = "waiting".into(); e.why = Some(if matches!(step, Step::Unasked(_)) { "ask" } else { "retry" }.into()); e.error = Some(words); e.next_at = now + RETRY_AFTER[(e.tries - 1) as usize] * 1000;
            }
        }
        Step::Unstarted(w) => {
            e.tries += 1;
            let words = crate::chanfmt::mask_secrets(w).chars().take(300).collect::<String>();
            if e.tries >= TRIES { fail(e, "start", words) } else if now - e.created_at >= DAY_MS { fail(e, "expired", words) } else {
                // (a try cut off still asks the adapter first)
                e.state = "waiting".into(); if e.why.as_deref() != Some("ask") { e.why = Some("retry".into()); } e.error = Some(words); e.next_at = now + RETRY_AFTER[(e.tries - 1) as usize] * 1000;
            }
        }
        Step::Held(why, w) => {
            // (a run of the bot's job waits for the owner's own doings — a new sign-in of the bot, its settings on their way to the
            // workspace — `RUN_HELD_MS` at most: then its job's rule skips it, with no failure and in words of a run, not of a message that
            // goes on the new sign-in)
            if e.kind == "job" && matches!(*why, "account" | "engine" | "settings") && now - e.created_at >= RUN_HELD_MS { fail(e, *why, (match *why { "account" => RUN_HELD_ACCOUNT, "engine" => RUN_HELD_ENGINE, _ => RUN_HELD_SETTINGS }).into()) }
            else if now - e.created_at >= term(e, why) { fail(e, "expired", w.clone()) } else { e.state = "waiting".into(); e.why = Some((*why).into()); e.error = Some(w.clone()); e.next_at = now + match *why { "stopped" => 0, "starting" | "account" | "engine" | "busy" | "places" | "limit" | "files" => LOOK_MS, _ if e.kind == ROOM || e.kind == FLOW => LOOK_MS, _ => HOLD_MS }; }
        }
    }
    save(app, e, &was, now);
    // … and the turn of a run that has ended goes to the run; a run delivered to an adapter that says nothing of how turns end went well,
    // as far as anyone knows (botjobs.rs: the count of its job's failures)
    match (step, e.run) {
        (Step::Taken(Some(t)), Some(run)) if t.how != RUNNING => crate::botjobs::ended(app, run, t, now),
        (Step::Taken(None) | Step::Legacy, Some(run)) => crate::botjobs::delivered_blind(app, run),
        _ => {}
    }
    None
}

/// The record of a run its engine has (`delivered`, `ends`), at the adapter's word of its number (`look`): one that says how the turn
/// ended — the run keeps it, and nothing waits; one that says it runs — it waits on; anything else — the adapter knows the number no
/// more, or says another state of it — is `unknown`, and nothing waits.
fn turn_word(app: &Arc<App>, e: &mut Entry, said: Option<&(String, Option<String>, Option<Turn>)>, now: i64) {
    let t = match said {
        Some((s, _, Some(t))) if s == "taken" && t.how == RUNNING => return,
        Some((s, _, Some(t))) if s == "taken" => t.clone(),
        _ => Turn { how: "unknown".into(), at: Some(now), said: None, user: None, result: None },
    };
    end_wait(app, e, &t, now);
}

/// Record `e` waits for how its run's turn ended no more: its run keeps `t` (botjobs.rs `ended`).
fn end_wait(app: &Arc<App>, e: &mut Entry, t: &Turn, now: i64) {
    e.ends = false;
    save(app, e, "delivered", now);
    if let Some(run) = e.run { crate::botjobs::ended(app, run, t, now); }
}

/// Record `e`, made claimed by the owner's own request (`record` with `claim`: the pump does not take it), tried now: the
/// record after the try, the refusal for the request (`sync`: a refusal by meaning of its first try comes to the owner as it
/// is, and the record goes), and the adapter's answer to an answer.
async fn try_now(app: &Arc<App>, e: Entry, sync: bool, locked: bool) -> (Entry, Option<ApiError>, Option<Value>) { attempt(app, e, &mut Ready::new(), sync, if locked { Lock::Held } else { Lock::Take }, now_ms()).await }

/// One try of record `e`, claimed, at `now`, and what came of it written (`settle`): the record then, the refusal for the
/// owner's request (`sync`), the adapter's answer to an answer. A number the adapter knows with another message: the record
/// is recorded anew under a new number (`renumber`), and the new one is tried in its place within the owner's request — by
/// the pump at its next pass.
async fn attempt(app: &Arc<App>, mut e: Entry, cache: &mut Ready, sync: bool, lock: Lock, now: i64) -> (Entry, Option<ApiError>, Option<Value>) {
    for round in 0..2 {
        // (its body, read now: only a try reads it)
        if e.body.is_null() { e.body = app.store.inbox_body(e.n).ok().flatten().unwrap_or(Value::Null); }
        let step = try_one(app, &mut e, cache, lock, now).await;
        if let Step::Renumber = step {
            // each record anew is a try of the message that did not go (store.rs `inbox_renumber` counts it): at the last one it
            // is "not delivered", as any message whose tries are over — the workspace's word alone must not make the host write
            // the records of a conversation anew without end
            if e.tries + 1 >= TRIES { let step = Step::Failed(t!("the record's number is taken in the workspace by another message again and again").into()); let refused = settle(app, &mut e, &step, sync, now); return (e, refused, None) }
            match renumber(app, &e, now) {
                Some(new) if sync && round == 0 && app.store.inbox_claim(new.n, "waiting", "delivering", now).unwrap_or(false) => { e = new; e.state = "delivering".into(); continue }
                Some(new) => return (new, None, None),
                None => { let step = Step::Failed(t!("the record's number is taken in the workspace by another message, and it could not be recorded anew").into()); let refused = settle(app, &mut e, &step, sync, now); return (e, refused, None) }
            }
        }
        let took = if let Step::Took(v) = &step { Some(v.clone()) } else { None };
        let refused = settle(app, &mut e, &step, sync, now);
        return (e, refused, took)
    }
    (e, None, None)
}

/// Record `e`, whose number the adapter knows with another message — a base put back from its copy gave the number again
/// (store.rs) —, recorded anew under a new number, and with it every later record of its conversation that waits, in their
/// order (store.rs `inbox_renumber`): the message goes once, under a number nobody has, and the conversation keeps its order.
/// The new one of `e`, waiting for its try.
fn renumber(app: &Arc<App>, e: &Entry, now: i64) -> Option<Entry> {
    match app.store.inbox_renumber(e.n, now) {
        Ok(pairs) => {
            tracing::info!("bots' inbox: the number {} is taken in {} by another message — the chat's records are recorded anew: {pairs:?}", e.n, e.workspace);
            app.hub.bot_inbox_changed(&e.bot);
            app.bots.inbox.wake.notify_one();
            pairs.first().and_then(|(_, new)| one(app, *new))
        }
        Err(err) => { tracing::warn!("bots' inbox: record no. {} was not recorded anew: {err:#}", e.n); None }
    }
}

// ---- the routes ----

type R = Result<Json<Value>, ApiError>;

/// `POST /agents/api/bots/{id}/inbox {chat, content, request_id}`: the owner's message to conversation `chat` of the bot — its
/// common chat or one open next to it, by the bot's record (known whether its workspace runs or not). `content` — what a prompt
/// takes (a text, or blocks of text and pictures in base64), within its limits; `request_id` — the app's id of this message: the
/// same one again is the same record. The core's spending limit may not stop the workspace's turns (402). The record is made, and
/// tried at once when the workspace runs and no earlier record of the conversation is open (otherwise it waits behind that one:
/// `behind`). The answer — the record (`public`): `waiting` (with `why`), `queued`, `delivered`, `failed`. A refusal by meaning
/// of that first try (409) leaves no record. The refusal by the core's spending limit says so by a word too (`code:
/// "spending_stop"`, `reason`: botitems.rs `DayLimit`). A record this request did not make — its `request_id` was the bot's
/// already — says so: `again: true` (`again`).
pub async fn send(State(app): State<Arc<App>>, Path(id): Path<String>, Json(body): Json<Value>) -> Result<Json<Value>, Said> {
    let bad = |m: crate::i18n::Said| ApiError(StatusCode::BAD_REQUEST, m);
    let rid = body.get("request_id").and_then(|r| r.as_str()).filter(|r| crate::ids::plain_id(r)).ok_or_else(|| bad(said!("request_id must be the id of a request: Latin letters, digits, - _ . :, up to 120 characters")))?.to_string();
    let chat = body.get("chat").and_then(|c| c.as_str()).filter(|c| crate::ids::plain_id(c)).ok_or_else(|| bad(said!("chat must be the id of a chat")))?.to_string();
    let (content, size) = content_of(body.get("content")).map_err(|m| bad(m.into()))?;
    let b = bots::one(&app, &id)?;
    if !names(&b, &chat) { return Err(ApiError(StatusCode::CONFLICT, said!("the chat {} is not open with the bot “{}” — the message was not recorded", short(&chat), b.name).into()).into()) }
    // (a bot's place in a room hears the room alone: roomrun.rs)
    if b.threads.iter().any(|t| t.session == chat && t.is_room()) { return Err(ApiError(StatusCode::CONFLICT, said!("this is the bot's place in a room: write in the room").into()).into()) }
    // the same request again: the same record, as it is now — and said so
    if let Some(e) = by_rid(&app, &b.id, &rid) { return Ok(Json(again(&e))) }
    if let Some(m) = crate::botitems::day_limit(&app, &b.workspace).await { return Err(m.refusal()) }
    room(&app, &b, size)?;
    let (e, new) = record(&app, &b, &chat, "message", json!({ "content": content }), Some(rid), size, None, None, now_ms(), true)?;
    // (the same request twice at once: the second finds the record of the first)
    if !new { return Ok(Json(again(&e))) }
    // (… and what was said in the chat before it he has read: readmarks.rs)
    crate::readmarks::wrote(&app, &b.workspace, &chat, body.get("waited").and_then(|t| t.as_i64()));
    if e.state != "delivering" { return Ok(Json(public(&e))) }
    match try_now(&app, e, true, false).await {
        (_, Some(refused), _) => Err(refused.into()),
        (e, None, _) => Ok(Json(public(&e))),
    }
}

/// Record `e` as the answer to a message whose `request_id` the bot's inbox had already (`send`): the record as it is now, and
/// `again: true` — this request made no record. The app tells by it a repeat of a message whose answer was cut off (the record
/// was made: nothing is written twice) from a new message that came under the id of one before — which is not written at all .
fn again(e: &Entry) -> Value { let mut v = public(e); v["again"] = json!(true); v }

#[derive(Deserialize)]
pub struct ListQ { #[serde(default)] pub chat: Option<String>, #[serde(default)] pub all: Option<String> }

/// `GET /agents/api/bots/{id}/inbox[?chat=<id>][&all=1]`: the bot's records — those that wait and those not delivered, the
/// oldest first; with `all`, the closed ones kept too (the newest 200); `chat` — of that conversation alone — and the counts:
/// `{entries, counts: {waiting, queued, failed}}` ("queued N · not delivered M": `waiting` + `queued`, `failed`).
pub async fn list(State(app): State<Arc<App>>, Path(id): Path<String>, Query(q): Query<ListQ>) -> R {
    let b = bots::one(&app, &id)?;
    let all = matches!(q.all.as_deref(), Some("1" | "true"));
    // (the runs of the jobs are their jobs' history, not the owner's records: botjobs.rs; the first turns of the conversations the bot
    // opened — their entries': botthreads.rs)
    let mut entries = if all { rows(&app, &format!("bot = ?1 AND {OWNERS} ORDER BY n DESC LIMIT 200"), &[&b.id]) } else { rows(&app, &format!("bot = ?1 AND {OWNERS} AND state IN ('waiting', 'delivering', 'queued', 'failed') ORDER BY n"), &[&b.id]) };
    if let Some(c) = q.chat.as_deref() { entries.retain(|e| e.chat == c); }
    let n = |cond: &str| count(&app, &format!("bot = ?1 AND {OWNERS} AND {cond}"), &[&b.id]).0;
    Ok(Json(json!({ "entries": entries.iter().map(|e| titled(&app, &b, e)).collect::<Vec<_>>(), "counts": { "waiting": n("state IN ('waiting', 'delivering')"), "queued": n("state = 'queued'"), "failed": n("state = 'failed'") } })))
}

/// `POST /agents/api/bots/{id}/inbox/{n}/{retry | dismiss}` — on a card "not delivered". "Retry" (`retry`): a new record with a new
/// number and the same body (an answer — under its request_id: a delivery of it again is the answer made), tried at once — to the
/// conversation it went to, or, one to the bot's common chat started anew since (`common`), to the common chat the bot has now; the
/// card closes (`removed`, `retried`). The card is claimed first: a second press — a double click, another tab — is 409 "already
/// repeated" with the new record (`inbox`, once it is there), and a check that refuses (the conversation, the core's spending limit,
/// the limits, a refusal by meaning of the first try) leaves it as it was. "Remove" (`dismiss`): the record closes (`removed`,
/// `dismissed`) — one not delivered, one that waits and is not under way, and one the adapter has (`queued`) while its workspace does
/// not run (`error` says the message may go once it runs). The answer — the record that is now (the new one of a retry).
pub async fn act(State(app): State<Arc<App>>, Path((id, n, action)): Path<(String, String, String)>) -> Result<Json<Value>, Said> {
    let b = bots::one(&app, &id)?;
    let gone = || ApiError(StatusCode::NOT_FOUND, said!("no such inbox record").into());
    let n: i64 = n.parse().map_err(|_| gone())?;
    let Some(mut e) = one(&app, n).filter(|e| e.bot == b.id) else { return Err(gone().into()) };
    let now = now_ms();
    match action.as_str() {
        "dismiss" => {
            // what the adapter has of a workspace that does not run: out of the inbox, and the words say the message may still go
            let idle = e.state == "queued" && !app.hub.running().contains(&e.workspace);
            if !matches!(e.state.as_str(), "failed" | "waiting") && !idle { return Err(ApiError(StatusCode::CONFLICT, said!("the record is being delivered or is delivered already — a message in the chat's queue is removed in the chat itself").into()).into()) }
            let was = e.state.clone();
            if was != "failed" && !app.store.inbox_claim(n, &was, "removed", now).unwrap_or(false) { return Err(ApiError(StatusCode::CONFLICT, said!("the record is being delivered already").into()).into()) }
            e.state = "removed".into(); e.why = Some("dismissed".into()); e.done_at = Some(now);
            if idle { e.error = Some(QUEUED_OUT.into()); }
            save(&app, &mut e, &was, now);
            Ok(Json(public(&e)))
        }
        "retry" => {
            if e.state != "failed" || app.store.inbox_exec("UPDATE bot_inbox SET state = 'removed', why = 'retried', done_at = ?2, updated_at = ?2 WHERE n = ?1 AND state = 'failed'", &[&n, &now]).unwrap_or(0) == 0 { return Err(retried(&app, n)) }
            // the card back as it was, with the refusal
            let refuse = |app: &Arc<App>, e: &Entry, err: ApiError| -> Said { save(app, &mut e.clone(), "removed", now_ms()); err.into() };
            // the conversation it went to — or, one to the bot's common chat started anew since, the common chat it has now
            let chat = match b.chat_session.clone() { _ if e.kind == "answer" || names(&b, &e.chat) => e.chat.clone(), Some(now_common) if e.common => now_common, _ => return Err(refuse(&app, &e, ApiError(StatusCode::CONFLICT, said!("the bot no longer has the chat {} open — the message cannot be sent again", short(&e.chat)).into()))) };
            if let Some(m) = crate::botitems::day_limit(&app, &b.workspace).await { let _ = refuse(&app, &e, ApiError(StatusCode::PAYMENT_REQUIRED, m.words.clone().into())); return Err(m.refusal()) }
            if let Err(err) = room(&app, &b, e.size) { return Err(refuse(&app, &e, err)) }
            let body = if e.body.is_null() { app.store.inbox_body(n).ok().flatten().unwrap_or(Value::Null) } else { e.body.clone() };
            let new = match record(&app, &b, &chat, &e.kind, body, None, e.size, Some(e.n), e.scheduled.clone(), now, true) { Ok((new, _)) => new, Err(err) => return Err(refuse(&app, &e, err)) };
            let card = e.clone();
            e.state = "removed".into(); e.why = Some("retried".into()); e.done_at = Some(now);
            save(&app, &mut e, "failed", now);
            // (a word of the messengers: its answer goes where it was asked, after all)
            let anew = |to: &Entry| if via(&e) { crate::msgrun::again(&app, n, to) };
            if new.state != "delivering" { anew(&new); return Ok(Json(public(&new))) }
            let lock = app.bots.of(&b.id);
            let _one = if new.kind == "answer" { Some(lock.lock().await) } else { None };
            // a refusal by meaning of the first try is the owner's, as at a send: no record of it, and the card stays
            let (after, refused, _) = try_now(&app, new, true, true).await;
            if let Some(r) = refused { return Err(refuse(&app, &card, r)) }
            anew(&after);
            Ok(Json(public(&after)))
        }
        _ => Err(gone().into()),
    }
}

/// Why "Retry" of record `n` finds no card: it was sent again already — with the new record, once it is there —, or it is
/// no card at all.
fn retried(app: &App, n: i64) -> Said {
    match one(app, n) {
        Some(e) if e.state == "removed" && e.why.as_deref() == Some("retried") => match rows(app, "retry_of = ?1 ORDER BY n DESC LIMIT 1", &[&n]).into_iter().next() {
            Some(new) => Said(StatusCode::CONFLICT, json!({ "error": t!("already sent again: new record no. {}", new.n), "inbox": public(&new) })),
            None => Said(StatusCode::CONFLICT, json!({ "error": t!("already sent again — the new record is still being written") })),
        },
        _ => ApiError(StatusCode::CONFLICT, said!("only what was not delivered can be sent again").into()).into(),
    }
}

// ---- what comes from elsewhere ----

/// The host's wake of the stopped workspace of record `n` did not go (botwake.rs: the core refused the start, the build
/// failed, the workspace did not run in time): a try of the record, when it still waits — its pause and its tries as any
/// try's, the last one "not delivered" `start` (`words`: why).
pub(crate) fn unstarted(app: &Arc<App>, n: i64, words: &str, now: i64) {
    if !app.store.inbox_claim(n, "waiting", "delivering", now).unwrap_or(false) { return }
    let Some(mut e) = one(app, n) else { return };
    settle(app, &mut e, &Step::Unstarted(words.to_string()), false, now);
}

/// The owner's answer `sent` to the question of item `n` of bot `b` (botitems.rs `answer`, the bot's lock held): recorded —
/// the same request_id again is the same record —, tried now (when no earlier record of its conversation is open). Delivered
/// — the adapter's answer, as before; refused by meaning on this try — the refusal, as before (the record goes). Not
/// delivered now: the item as the copy has it, its question still on it (`answer_kept`: the copy is not ahead of the
/// adapter), and the record (`inbox`) — 200 with `waits_for: "chat"` when the workspace is stopped (the app of before says
/// "Answer recorded"), and 503 in words (`RECORDED`) when it runs: the app of before shows them with "Retry", and the same
/// request again is the same record — delivered by then, the answer of before. One answer to a question waits in the inbox
/// at a time: another one to it meanwhile is refused in words (409). One not delivered before (`failed`, `removed`): 409 in
/// words.
pub async fn answer(app: &Arc<App>, b: &Bot, n: u64, sent: Value) -> Result<Value, Said> {
    let rid = sent["request_id"].as_str().unwrap_or("").to_string();
    let ask = sent["ask"].as_u64().unwrap_or(0);
    let with = |mut v: Value, e: &Entry| { v["inbox"] = public(e); v };
    let e = match by_rid(app, &b.id, &rid) {
        Some(e) if e.state == "failed" => return Err(ApiError(StatusCode::CONFLICT, said!("this answer was not delivered: {}", e.error.as_deref().unwrap_or("")).into()).into()),
        Some(e) if e.state == "removed" => return Err(ApiError(StatusCode::CONFLICT, said!("this answer was removed from the inbox — answer again").into()).into()),
        // delivered before: the request goes as the app sent it now, as before, and the adapter says what the answer made is (its
        // request_id) — while the workspace runs
        Some(e) if e.state == "delivered" => {
            if app.hub.running().contains(&b.workspace) {
                let mut e2 = e.clone();
                e2.body = json!({ "item": n, "sent": sent });
                match try_one(app, &mut e2, &mut Ready::new(), Lock::Held, now_ms()).await {
                    Step::Took(v) => return Ok(with(v, &e)),
                    Step::Refused(err, _) => return Err(err.into()),
                    _ => {}
                }
            }
            let mut v = crate::botitems::answer_kept(app, b, n);
            v["changed"] = json!(false);
            return Ok(with(v, &e))
        }
        // the same answer again while its record waits untried — its workspace stopped when it was recorded, and runs now — with
        // nothing of its conversation ahead of it: tried within this request, as the first one is (a refusal by meaning is the
        // owner's 409); otherwise as it is
        Some(e) if e.state == "waiting" && e.tries == 0 && app.hub.running().contains(&e.workspace) && !ahead(app, &e) && app.store.inbox_claim(e.n, "waiting", "delivering", now_ms()).unwrap_or(false) => {
            let mut e = e;
            e.state = "delivering".into();
            let (e, refused, took) = try_now(app, e, true, true).await;
            if let Some(r) = refused { return Err(r.into()) }
            if let Some(v) = took { return Ok(with(v, &e)) }
            e
        }
        Some(e) => e,
        None => {
            // one answer to a question waits in the inbox at a time: another one would reach the adapter after it, to a question
            // answered
            if let Some(p) = rows(app, "bot = ?1 AND kind = 'answer' AND state IN ('waiting', 'delivering')", &[&b.id]).iter().map(preview).find(|p| p["item"].as_u64() == Some(n) && p["ask"].as_u64() == Some(ask)) {
                return Err(ApiError(StatusCode::CONFLICT, said!("the answer “{}” to this question is already recorded — it goes to the bot by itself; the second answer was not recorded", crate::botitems::line(p["text"].as_str().unwrap_or(""), 200)).into()).into())
            }
            // what the app shows of it: the item's conversation and the option's label, from the copy
            let it = crate::botitems::copied_item(app, &b.id, n);
            let mut body = json!({ "item": n, "sent": sent });
            if let Some(l) = sent["option"].as_u64().and_then(|k| it["ask"]["options"].get(k as usize)).and_then(|o| o["label"].as_str()) { body["label"] = json!(l); }
            // (and its item's title: an answer whose conversation is not known is shown at its item's card)
            if let Some(t) = it["title"].as_str() { body["item_title"] = json!(t); }
            let size = body.to_string().len() as i64;
            room(app, b, size)?;
            let (e, new) = record(app, b, it["chat"].as_str().unwrap_or(""), "answer", body, Some(rid.clone()), size, None, None, now_ms(), true)?;
            // (his answer is his word in the chat the question was asked in, wherever he has given it: what was said there before it he has read — readmarks.rs)
            if new { crate::readmarks::wrote(app, &b.workspace, &e.chat, None); }
            if !new || e.state != "delivering" { e } else {
                let (e, refused, took) = try_now(app, e, true, true).await;
                if let Some(r) = refused { return Err(r.into()) }
                if let Some(v) = took { return Ok(with(v, &e)) }
                e
            }
        }
    };
    if e.state == "failed" { return Err(ApiError(StatusCode::CONFLICT, said!("this answer was not delivered: {}", e.error.as_deref().unwrap_or("")).into()).into()) }
    // not delivered now: recorded, it goes by itself
    let kept = crate::botitems::answer_kept(app, b, n);
    if e.why.as_deref() == Some("stopped") || !app.hub.running().contains(&b.workspace) { return Ok(with(kept, &e)) }
    Err(Said(StatusCode::SERVICE_UNAVAILABLE, json!({ "error": RECORDED.now(), "en": RECORDED.key, "item": kept["item"], "inbox": public(&e) })))
}

/// What came of a launch of a run of a job offered to the workspace (`launch`): the record it went by, as it is after its first
/// try — the adapter has it (`queued`), its engine has it (`delivered`), it waits in the inbox (the owner's job: for its workspace,
/// which it wakes; any: behind an earlier record of its conversation, for its next try) or it was closed (`removed`, its word) —;
/// not taken: the word and the owner's words — a refusal by meaning, a word of the adapter (`DECLINED`, `adapter`), or what
/// holds a run of a job the bot set in the host (`stopped`, `starting`, `budget`: its record goes — a run of the bot's job never waits in
/// the inbox for its workspace), and `full`: the runs of the bot that are open reach `JOBS_OPEN`. A new sign-in or engine of the bot
/// (`account`, `engine`) and its settings on their way (`settings`) it waits for in the inbox, `RUN_HELD_MS` at most (`try_one`).
pub(crate) enum Launch { Went(Entry), Not(String, String) }
/// The runs of the jobs of a bot open in the inbox at once, at most: a count of their own, not of the owner's `PER_BOT`.
pub const JOBS_OPEN: i64 = 20;
/// How long a run of the bot's job waits in the inbox for the owner's own doings — a new sign-in of the bot (`account`), its settings on
/// their way to the workspace (`settings`) — before its job's rule skips it
pub const RUN_HELD_MS: i64 = 10 * 60_000;
/// The words of such a skip, as the run's history says them
const RUN_HELD_ACCOUNT: crate::i18n::Text = text!("the bot's sign-in was changing for more than 10 minutes — the job's run was skipped");
const RUN_HELD_ENGINE: crate::i18n::Text = text!("the bot's engine was changing for more than 10 minutes — the job's run was skipped");
const RUN_HELD_SETTINGS: crate::i18n::Text = text!("the bot's settings did not get into the workspace for 10 minutes — the job's run was skipped");

/// Run `run` of a job of bot `b`, offered to conversation `chat` now (botjobs.rs): a job the bot set — `job` (what the adapter
/// tells the bot of it: its number, name, text, …): kind `job`, an event of the system —, or one the owner set — `job` None, `text`
/// the owner's words: `scheduled`, the owner's word (it wakes a stopped workspace as a scheduled message does). The record is
/// written now — at the moment of the delivery, so that nothing of the owner's waits behind a run — and tried at once when the
/// workspace runs.
pub(crate) async fn launch(app: &Arc<App>, b: &Bot, chat: &str, run: i64, job: Option<Value>, text: &str, name: &str, nowhere: bool) -> Launch {
    let now = now_ms();
    if count(app, &format!("bot = ?1 AND run IS NOT NULL AND {OPEN}"), &[&b.id]).0 >= JOBS_OPEN { return Launch::Not("full".into(), t!("the bot already has {JOBS_OPEN} job runs on their way")) }
    let (kind, mut body, size) = match job {
        Some(j) => { let body = json!({ "job": j }); let size = body.to_string().len() as i64; ("job", body, size) }
        None => match content_of(Some(&json!(text))) { Ok((content, size)) => ("scheduled", json!({ "content": content }), size), Err(w) => return Launch::Not("refused".into(), w) },
    };
    // (its result goes nowhere: the adapter is told so with the delivery — `try_one`)
    if nowhere { body["result_to"] = json!("none"); }
    let mine = kind == "job";
    // (no request id: a run of a job of a term tried again is a new record of the same run)
    let (mut e, _) = match record_run(app, b, chat, kind, body, None, size, None, None, now, true, Some(run)) { Ok(x) => x, Err(ApiError(_, w)) => return Launch::Not("refused".into(), w.into()) };
    // (the owner's job: its name with its words, for the app)
    if !mine { let _ = app.store.inbox_exec("UPDATE bot_inbox SET preview = json_set(COALESCE(preview, '{}'), '$.job_name', ?2) WHERE n = ?1", &[&e.n, &name]); }
    if e.state == "delivering" {
        let (after, refused, _) = try_now(app, e, true, false).await;
        if let Some(ApiError(_, w)) = refused { return Launch::Not("refused".into(), w.into()) }
        e = after;
    }
    // a run of the bot's job does not wait in the inbox for what holds it in the host: it goes, and its job decides — a workspace
    // that does not run is `workspace` (the class of the routines), the core's spending stop `spending` (the adapter's word of it). The
    // owner's own doings — a new sign-in of the bot, its settings on their way — it waits for, as the owner's record does (`RUN_HELD_MS`)
    if mine && e.state == "waiting" && matches!(e.why.as_deref(), Some("stopped" | "starting" | "silent" | "budget")) {
        let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE n = ?1", &[&e.n]);
        let why = match e.why.as_deref() { Some("stopped" | "starting" | "silent") => "workspace", Some("budget") => "spending", w => w.unwrap_or("held") };
        return Launch::Not(why.to_string(), e.error.clone().unwrap_or_default())
    }
    Launch::Went(e)
}

/// Turn `turn` of a room, of bot `b` (roomrun.rs): its record, made as soon as the turn has a place and offered by the pump — once: the same turn again is the
/// same record (`rt:<turn>`). `chat` — the bot's chat for the room, or `room:<room>` while there is none; `by` — whose word it is: the owner's wakes a stopped
/// workspace. The number of the record.
/// `at` — how old its word is: a stopped workspace is woken by what was said after its stop alone.
pub(crate) fn room_turn(app: &Arc<App>, b: &Bot, chat: &str, turn: i64, by: &str, at: i64) -> Result<i64, ApiError> { record(app, b, chat, ROOM, json!({ "by": by }), Some(format!("rt:{turn}")), 0, None, None, at, false).map(|(e, _)| e.n) }
/// Record `n` of a turn that waits here is the owner's word now, written anew (roomrun.rs `renew`): offered at once, and, of a workspace that does not run, a reason to
/// wake it, as a new one is (`record_run`).
pub(crate) fn room_again(app: &Arc<App>, n: i64, now: i64) {
    let Some(e) = one(app, n) else { return };
    if !app.hub.running().contains(&e.workspace) { if let Ok(b) = bots::one(app, &e.bot) { crate::botwake::recorded(app, e, &b, now); } }
    app.bots.inbox.wake.notify_one();
}
/// What the adapter of `ws` holds is asked at the next beat (roomrun.rs: it was told to give a number back).
pub(crate) fn look_now(app: &App, ws: &str) { app.bots.inbox.wanted.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string()); app.bots.inbox.wake.notify_one(); }
/// The settings file of bot `bot` is written: what was held for it goes now, not when its minute is over (bots.rs `write_soon`).
pub(crate) fn written(app: &App, bot: &str) { if app.store.inbox_exec("UPDATE bot_inbox SET next_at = 0 WHERE bot = ?1 AND state = 'waiting' AND why = 'settings'", &[&bot]).unwrap_or(0) > 0 { app.bots.inbox.wake.notify_one(); } }
/// The clock was set back (roomrun.rs `set_back`): what every adapter holds is asked at the next pass, not when the clock has caught up with the last look.
pub(crate) fn look_anew(app: &App) { app.bots.inbox.looked.lock().unwrap_or_else(|p| p.into_inner()).clear(); app.bots.inbox.wake.notify_one(); }
/// The copying of files into workspace `ws` for turn `turn` is over (roomfiles.rs): the records of its rooms that were held for that go now, not at their next look. True: the try that has begun the copying is under way still, and its record will be held for it.
pub(crate) fn room_ready(app: &App, ws: &str, turn: i64) -> bool {
    if app.store.inbox_exec("UPDATE bot_inbox SET next_at = 0 WHERE workspace = ?1 AND kind = 'room' AND state = 'waiting' AND why = 'files'", &[&ws]).unwrap_or(0) > 0 { app.bots.inbox.wake.notify_one(); }
    count(app, "kind = 'room' AND request_id = ?1 AND state = 'delivering'", &[&format!("rt:{turn}")]).0 > 0
}
/// The record of a turn that is over before it went: it goes no more. One a try holds this moment finds it out itself (roomrun.rs `lay`).
pub(crate) fn room_off(app: &App, n: i64) { let now = now_ms(); let _ = app.store.inbox_exec("UPDATE bot_inbox SET state = 'removed', why = 'removed', body = 'null', done_at = ?2, updated_at = ?2 WHERE n = ?1 AND kind = 'room' AND state = 'waiting'", &[&n, &now]); }

/// The first turn of conversation `chat` the bot `b` opened (botthreads.rs), offered now: `opened` — what the adapter tells the bot of it
/// (the conversation it was opened from, the note, the item, the request). A record of kind `OPENED`, an event of the system as a run of
/// the bot's job is: tried at once; what holds it in the host — a workspace that does not run or is starting, a silent adapter, the core's
/// spending stop — takes it away again, and the conversation's entry says it waits (`Launch::Not`); the bot's settings on their way, a new
/// sign-in of the bot it waits for in the inbox. What becomes of it later is the entry's (`save` → botthreads.rs `moved`); it wakes no
/// stopped workspace (botwake.rs).
pub(crate) async fn first_turn(app: &Arc<App>, b: &Bot, chat: &str, opened: Value) -> Launch {
    let now = now_ms();
    let body = json!({ "opened": opened });
    let size = body.to_string().len() as i64;
    let (mut e, _) = match record_run(app, b, chat, OPENED, body, None, size, None, None, now, true, None) { Ok(x) => x, Err(ApiError(_, w)) => return Launch::Not("refused".into(), w.into()) };
    if e.state == "delivering" {
        let (after, refused, _) = try_now(app, e, true, false).await;
        if let Some(ApiError(_, w)) = refused { return Launch::Not("refused".into(), w.into()) }
        e = after;
    }
    if e.state == "waiting" && matches!(e.why.as_deref(), Some("stopped" | "starting" | "silent" | "budget")) {
        let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE n = ?1", &[&e.n]);
        let why = match e.why.as_deref() { Some("budget") => "spending", _ => "workspace" };
        return Launch::Not(why.to_string(), e.error.clone().unwrap_or_default())
    }
    Launch::Went(e)
}

/// A scheduled message that is due (scheduled.rs `dispatch`): one to a conversation of a bot, by the bots' records, becomes a
/// record of the inbox — its number, or why not (its words). None — not a bot's conversation: it goes as it went.
pub fn scheduled(app: &Arc<App>, m: &crate::scheduled::Scheduled) -> Option<Result<i64, crate::i18n::Said>> {
    let b = bots::all(app).into_iter().find(|b| b.workspace == m.project && names(b, &m.session))?;
    let rid = format!("sm:{}", m.id);
    if let Some(e) = by_rid(app, &b.id, &rid) { return Some(Ok(e.n)) }
    let (content, size) = match content_of(Some(&json!(m.content))) { Ok(c) => c, Err(e) => return Some(Err(e.into())) };
    if let Err(ApiError(_, w)) = room(app, &b, size) { return Some(Err(w)) }
    Some(record(app, &b, &m.session, "scheduled", json!({ "content": content }), Some(rid), size, None, Some(m.id.clone()), now_ms(), false).map(|(e, _)| e.n).map_err(|ApiError(_, w)| w))
}

/// What the owner has said to bot `b` in a messenger (msgrun.rs), to chat `chat`, its common one: a record as the app's own message makes one — recorded whatever
/// holds it, a limit of the core's too: it waits, and its topic says what for —, tried by the pump at once. `rid` — by the messenger's number of it: the same word
/// again is the same record. `at` — when it was said.
pub(crate) fn from_messenger(app: &Arc<App>, b: &Bot, chat: &str, text: &str, rid: &str, via: &str, at: i64) -> Result<Entry, ApiError> { from_messenger_with(app, b, chat, &json!(text), Value::Null, rid, via, at) }
/// … with files, or pictures among its blocks. `more` — what its body has besides (msgfiles.rs): the files that are to lie in the workspace before it goes, his words without them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn from_messenger_with(app: &Arc<App>, b: &Bot, chat: &str, content: &Value, more: Value, rid: &str, via: &str, at: i64) -> Result<Entry, ApiError> {
    if let Some(e) = by_rid(app, &b.id, rid) { return Ok(e) }
    let (content, size) = content_of(Some(content)).map_err(|w| ApiError(StatusCode::BAD_REQUEST, w.into()))?;
    room(app, b, size)?;
    let mut body = json!({ "content": content, "via": via });
    if let (Some(o), Value::Object(m)) = (body.as_object_mut(), more) { o.extend(m); }
    let e = record(app, b, chat, "message", body, Some(rid.to_string()), size, None, None, at, false).map(|(e, _)| e)?;
    // (… and what was said there by then he has read: not what has come since he said it — the service was away, or a file of his took its time)
    crate::readmarks::wrote(app, &b.workspace, chat, Some(now_ms() - at));
    Ok(e)
}
/// Record `e` has this body from now on, and shows the words and the files of it: a try of it is under way, and none has gone yet.
pub(crate) fn reword(c: &rusqlite::Connection, e: &mut Entry, body: &Value) -> anyhow::Result<()> {
    let fresh = preview_of(&e.kind, body);
    let mut p = e.preview.clone();
    if let Some(o) = p.as_object_mut() { for k in ["text", "cut", "files"] { match fresh.get(k) { Some(v) => { o.insert(k.into(), v.clone()); } None => { o.remove(k); } } } }
    let size = body["content"].to_string().len() as i64;
    c.execute("UPDATE bot_inbox SET body = ?2, preview = ?3, size = ?4 WHERE n = ?1", rusqlite::params![e.n, body.to_string(), p.to_string(), size])?;
    (e.preview, e.size) = (p, size);
    Ok(())
}
/// The copying of the files of record `n` is over: it goes now, not at its next look. False — the try that has begun it is under way still.
pub(crate) fn files_ready(app: &App, n: i64) -> bool {
    if app.store.inbox_exec("UPDATE bot_inbox SET next_at = 0 WHERE n = ?1 AND state = 'waiting' AND why = 'files'", &[&n]).unwrap_or(0) > 0 { app.bots.inbox.wake.notify_one(); }
    count(app, "n = ?1 AND state = 'delivering'", &[&n]).0 == 0
}
/// What a step of a workflow has for bot `b` (flowbot.rs), to his chat `chat`: recorded once by the name of the try (`rid`), and offered by the pump.
pub(crate) fn from_flow(app: &Arc<App>, b: &Bot, chat: &str, text: &str, rid: &str, at: i64) -> Result<Entry, ApiError> {
    if let Some(e) = by_rid(app, &b.id, rid) { return Ok(e) }
    let (content, size) = content_of(Some(&json!(text))).map_err(|w| ApiError(StatusCode::BAD_REQUEST, w.into()))?;
    record(app, b, chat, FLOW, json!({ "content": content }), Some(rid.to_string()), size, None, None, at, false).map(|(e, _)| e)
}
/// … as it stands now.
pub(crate) fn of_flow(app: &App, bot: &str, rid: &str) -> Option<Entry> { by_rid(app, bot, rid) }
/// Whether the owner's own words to chat `chat` of bot `bot` wait here, or in its queue: they go first.
pub(crate) fn owner_waits(app: &App, bot: &str, chat: &str) -> bool { count(app, &format!("bot = ?1 AND chat = ?2 AND {OWNERS} AND {OPEN}"), &[&bot, &chat]).0 > 0 }
/// … is taken back while it waits here ("Stop" in the messenger). False: a try of it is under way, or it has gone.
pub(crate) fn take_out(app: &Arc<App>, n: i64, now: i64) -> bool {
    if !app.store.inbox_claim(n, "waiting", "removed", now).unwrap_or(false) { return false }
    let Some(mut e) = one(app, n) else { return true };
    e.why = Some("dismissed".into()); e.done_at = Some(now);
    save(app, &mut e, "waiting", now);
    true
}

/// "Inbox"'s questions of the bots (api.rs `inbox_from`) but for those whose answer the owner gave and the inbox has not
/// delivered yet: the question is the owner's no more.
pub fn unanswered(app: &App, mut asks: Vec<Value>) -> Vec<Value> {
    if asks.is_empty() { return asks }
    let open: HashSet<(String, u64, u64)> = rows(app, &format!("kind = 'answer' AND {OPEN}"), &[]).into_iter().map(|e| { let p = preview(&e); (e.bot, p["item"].as_u64().unwrap_or(0), p["ask"].as_u64().unwrap_or(0)) }).collect();
    if open.is_empty() { return asks }
    asks.retain(|a| !open.contains(&(a["bot"].as_str().unwrap_or("").to_string(), a["n"].as_u64().unwrap_or(0), a["ask"]["id"].as_u64().unwrap_or(0))));
    asks
}

/// "Inbox"'s group "not delivered" (api.rs `inbox_from`): every record not delivered of a bot there is, the newest first — the
/// record (`public`), `key` (`inbox:<n>`), the bot's name and picture, whether its workspace runs (by the snapshot).
pub fn undelivered(app: &App, projects: &[Value]) -> Vec<Value> {
    let failed = rows(app, "state = 'failed' ORDER BY n DESC LIMIT 500", &[]);
    if failed.is_empty() { return Vec::new() }
    let bots: HashMap<String, Bot> = bots::all(app).into_iter().map(|b| (b.id.clone(), b)).collect();
    let running: HashSet<&str> = projects.iter().filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running")).filter_map(|p| p.get("name")?.as_str()).collect();
    failed.iter().filter_map(|e| {
        let b = bots.get(&e.bot)?;
        let mut v = titled(app, b, e);
        v["key"] = json!(format!("inbox:{}", e.n));
        v["name"] = json!(b.name);
        v["avatar"] = json!(b.avatar);
        v["running"] = json!(running.contains(e.workspace.as_str()));
        Some(v)
    }).collect()
}

/// A bot is deleted (bots.rs `delete`): its records go — "Inbox" is counted again when it had any not delivered.
pub fn forget(app: &Arc<App>, id: &str) {
    let failed = count(app, "bot = ?1 AND state = 'failed'", &[&id]).0;
    let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE bot = ?1", &[&id]);
    if failed > 0 { crate::hub::refresh_derived(app.clone()); }
}

/// A snapshot frame of workspace `ws` was taken in (hub.rs `take_in`): `inbox_v` — its adapter's counter of what became of the
/// messages of the inbox, None from an adapter of before. A count it did not say before: the pump asks the states there.
pub fn frame(app: &Arc<App>, ws: &str, inbox_v: Option<u64>) {
    let Some(v) = inbox_v else { return };
    {
        let mut seen = app.bots.inbox.seen.lock().unwrap_or_else(|p| p.into_inner());
        if seen.get(ws) == Some(&Some(v)) { return }
        seen.insert(ws.to_string(), Some(v));
    }
    app.bots.inbox.wanted.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string());
    // (a workspace may move its counter in every frame: a pass comes at most once a beat for frames — the next beat takes
    // what they asked for)
    if frame_wakes(app, now_ms()) { app.bots.inbox.wake.notify_one(); }
}

/// Whether a frame at `now` wakes the pump: not when one did less than `TICK` ago.
fn frame_wakes(app: &App, now: i64) -> bool {
    let mut at = app.bots.inbox.framed.lock().unwrap_or_else(|p| p.into_inner());
    if now - *at < TICK.as_millis() as i64 { return false }
    *at = now;
    true
}

// ---- the pump ----

/// The background of the inbox (main.rs): what was under way when the service stopped is looked at first; then a pass every
/// `TICK`, or at once when a record is made or a frame says something new.
pub fn start(app: Arc<App>) {
    revive(&app, now_ms(), true);
    tokio::spawn(async move {
        loop {
            let _ = tokio::time::timeout(TICK, app.bots.inbox.wake.notified()).await;
            pass(&app, now_ms()).await;
        }
    });
}

/// Records left `delivering` — all of them after a restart of the service (`all`), else those a try has held longer than
/// `STALE_MS` (its task cut off): one of the way of before may have gone — "not delivered", `unknown`; an answer is tried
/// again (its request_id: a second delivery is the answer made); a message waits, under its day, to be asked of the adapter
/// by its number before anything goes (`ask`, `try_one`): nothing has said the adapter has it.
#[cfg(test)]
pub(crate) fn revive_for_tests(app: &Arc<App>, now: i64) { revive(app, now, true); }
/// Whether no pass has work under way.
#[cfg(test)]
pub(crate) fn idle_for_tests(app: &App) -> bool { app.bots.inbox.busy.lock().unwrap().is_empty() }
fn revive(app: &Arc<App>, now: i64, all: bool) {
    let left = if all { rows(app, "state = 'delivering'", &[]) } else { rows(app, "state = 'delivering' AND updated_at <= ?1", &[&(now - STALE_MS)]) };
    for mut e in left {
        if e.legacy { e.state = "failed".into(); e.why = Some("unknown".into()); e.error = Some(t!("the sending was interrupted and may have reached the bot — check its answer").into()); e.done_at = Some(now); }
        else if e.kind == "answer" { e.state = "waiting".into(); e.next_at = now; }
        else { e.state = "waiting".into(); e.why = Some("ask".into()); e.next_at = now; }
        save(app, &mut e, "delivering", now);
    }
}

/// One pass of the pump at `now`: the terms; the states of what the adapters hold — of a workspace whose frame said
/// something new, and of each every `LOOK_MS`; the records due where the workspace runs, conversation by conversation in the
/// order of their numbers (`streams`); the closed ones past their keeping, once an hour.
pub(crate) async fn pass(app: &Arc<App>, now: i64) {
    revive(app, now, false);
    // a day after the record: what still waits for its first delivery is "not delivered" — a message one of whose tries may have
    // reached the adapter, in a workspace that runs, is asked of it by the number first (`ask`: the try decides)
    let running = app.hub.running();
    // since when each runs, as the pump sees it (`starting`)
    { let mut since = app.bots.inbox.since.lock().unwrap_or_else(|p| p.into_inner()); since.retain(|w, _| running.contains(w)); for w in &running { since.entry(w.clone()).or_insert(now); } }
    // (a turn of a room that waits for a known limit of the sign-in waits as long as the limit does, a week and a day at most — `term` —, whether its workspace runs or not)
    let over = rows(app, "state = 'waiting' AND created_at <= CASE WHEN kind = 'room' AND why = 'limit' THEN ?2 ELSE ?1 END", &[&(now - DAY_MS), &(now - 8 * DAY_MS)]);
    for mut e in over {
        let ask = e.kind != "answer" && !e.legacy && running.contains(&e.workspace) && (e.tries > 0 || e.why.as_deref() == Some("ask"));
        if ask && e.why.as_deref() == Some("ask") { continue }
        if ask { e.why = Some("ask".into()); e.next_at = now; } else {
            e.state = "failed".into(); e.why = Some("expired".into()); e.done_at = Some(now);
            if e.error.is_none() { e.error = Some(t!("the workspace did not take it within a day").into()); }
        }
        save(app, &mut e, "waiting", now);
    }
    let wanted: HashSet<String> = std::mem::take(&mut *app.bots.inbox.wanted.lock().unwrap_or_else(|p| p.into_inner()));
    // the work of each running workspace — the states of what its adapter has asked, its records due tried — side by side, at
    // most `PUMP_AT_ONCE` at once; one whose work is still under way from a pass before is left be (… and of the runs whose
    // engine has them and whose turn's end their adapter has not said yet)
    let held: HashSet<String> = rows(app, "(state = 'queued' OR ends = 1) AND legacy = 0 AND kind != 'answer'", &[]).into_iter().map(|e| e.workspace).collect();
    let open: HashSet<String> = rows(app, "state IN ('waiting', 'delivering')", &[]).into_iter().map(|e| e.workspace).collect();
    let mut work = Vec::new();
    for ws in held.union(&open).filter(|w| running.contains(*w)).cloned().collect::<Vec<_>>() {
        { let mut busy = app.bots.inbox.busy.lock().unwrap_or_else(|p| p.into_inner()); if busy.contains(&ws) || busy.len() >= PUMP_AT_ONCE { continue } busy.insert(ws.clone()); }
        let busy = Busy(app.clone(), ws.clone());
        let look_now = held.contains(&ws) && { let mut l = app.bots.inbox.looked.lock().unwrap_or_else(|p| p.into_inner()); let due = wanted.contains(&ws) || now - l.get(&ws).copied().unwrap_or(0) >= LOOK_MS; if due { l.insert(ws.clone(), now); } due };
        let app = app.clone();
        work.push(tokio::spawn(async move { if look_now { look(&app, &busy.1, now).await; } streams(&app, &busy.1, now).await; drop(busy); }));
    }
    #[cfg(test)]
    let wait = app.bots.inbox.wait.lock().unwrap().unwrap_or(PASS_WAIT);
    #[cfg(not(test))]
    let wait = PASS_WAIT;
    let _ = tokio::time::timeout(wait, futures_util::future::join_all(work)).await;
    // what the adapter has and has said nothing of for a week — its workspace stopped all that time, its route of the states
    // silent —: "not delivered", it may have reached the bot
    for mut e in rows(app, "state = 'queued' AND COALESCE(heard_at, updated_at) <= ?1", &[&(now - SILENT_MS)]) {
        e.state = "failed".into(); e.why = Some("unknown".into()); e.error = Some(SILENT.into()); e.done_at = Some(now);
        save(app, &mut e, "queued", now);
    }
    // a run whose engine has had it for a week and whose adapter has not said how its turn ended: `unknown`, and nothing is asked any more
    let unheard = rows(app, "ends = 1 AND COALESCE(done_at, updated_at) <= ?1", &[&(now - ENDS_MS)]);
    for mut e in unheard { if e.kind == ROOM { crate::roomrun::word_of_none(app, &e, now); } else if e.kind == FLOW { crate::flowrun::flowbot::word(app, &e, None, now).await; } else if via(&e) { crate::msgrun::word(app, &e, None, now).await; } else { end_wait(app, &mut e, &Turn { how: "unknown".into(), at: Some(now), said: None, user: None, result: None }, now); } }
    gone(app, now).await;
    let prune = { let mut p = app.bots.inbox.pruned.lock().unwrap_or_else(|p| p.into_inner()); let due = now - *p >= 3_600_000; if due { *p = now; } due };
    if prune { let _ = app.store.inbox_exec("DELETE FROM bot_inbox WHERE state IN ('delivered', 'removed') AND ends = 0 AND updated_at < ?1 AND n NOT IN (SELECT n FROM bot_inbox b2 WHERE b2.bot = bot_inbox.bot AND b2.state IN ('delivered', 'removed') ORDER BY n DESC LIMIT ?2)", &[&(now - KEEP_MS), &KEEP_CLOSED]); }
}

/// The records that wait in a workspace the hub's list does not name, which the core says it does not know (404: the project
/// was deleted) — asked once in `GONE_EVERY` a workspace: "not delivered", `gone`.
async fn gone(app: &Arc<App>, now: i64) {
    let open: HashSet<String> = rows(app, "state IN ('waiting', 'queued')", &[]).into_iter().map(|e| e.workspace).collect();
    for ws in open {
        if app.hub.known(&ws) { continue }
        let due = { let mut g = app.bots.inbox.gone.lock().unwrap_or_else(|p| p.into_inner()); let due = g.get(&ws).is_none_or(|at| now - at >= GONE_EVERY); if due { g.insert(ws.clone(), now); } due };
        if !due || !matches!(app.core_get(&format!("/projects/{ws}")).await, Err(err) if crate::i18n::en(&err).starts_with("core 404")) { continue }
        for mut e in rows(app, "workspace = ?1 AND state IN ('waiting', 'queued')", &[&ws]) {
            let was = e.state.clone();
            e.state = "failed".into(); e.why = Some("gone".into()); e.error = Some(t!("the workspace {ws} is gone — the message was not delivered")); e.done_at = Some(now);
            save(app, &mut e, &was, now);
        }
    }
}

/// A workspace whose work a pass has under way (`Inbox::busy`): it leaves the set however that work ends.
struct Busy(Arc<App>, String);
impl Drop for Busy { fn drop(&mut self) { self.0.bots.inbox.busy.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1); } }

/// The open records of running workspace `ws`, conversation by conversation (the bot and `chat`) in the order of their
/// numbers: a record is tried when it waits and its time has come and no earlier one of its conversation is open; the first
/// that does not go — under way, waiting for its time, tried and waiting again — stops its conversation, and those behind it
/// say so (`behind`). The bot's lock is not waited for (`Lock::Try`).
async fn streams(app: &Arc<App>, ws: &str, now: i64) {
    let mut cache = Ready::new();
    let mut lines: Vec<Vec<Entry>> = Vec::new();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    for e in rows(app, "workspace = ?1 AND state IN ('waiting', 'delivering') ORDER BY n", &[&ws]) {
        let i = *at.entry((e.bot.clone(), e.chat.clone())).or_insert_with(|| { lines.push(Vec::new()); lines.len() - 1 });
        lines[i].push(e);
    }
    for line in lines {
        // (what does not go stops what comes after it — a run of a job only the runs: the owner's records do not wait behind a run)
        let (mut ahead, mut run_ahead) = (false, false);
        for mut e in line {
            let run = event(&e);
            if ahead || (run && run_ahead) { behind(app, &mut e, now); continue }
            if e.state != "waiting" || e.next_at > now || !app.store.inbox_claim(e.n, "waiting", "delivering", now).unwrap_or(false) { if run { run_ahead = true } else { ahead = true } continue }
            e.state = "delivering".into();
            let n = e.n;
            let (e, _, _) = attempt(app, e, &mut cache, false, Lock::Try, now).await;
            // (recorded anew: the conversation's records are new ones, behind its new head — the next pass takes them)
            if e.n != n { break }
            if matches!(e.state.as_str(), "waiting" | "delivering") { if run { run_ahead = true } else { ahead = true } }
        }
    }
}

/// A record that waits behind an earlier one of its conversation, in a workspace that runs, says so — unless it has a word
/// of its own.
fn behind(app: &Arc<App>, e: &mut Entry, now: i64) {
    if e.state != "waiting" || !(matches!(e.why.as_deref(), None | Some("stopped")) || e.why.as_deref().is_some_and(crate::botwake::is_word)) { return }
    e.why = Some("behind".into());
    e.error = None;
    save(app, e, "waiting", now);
}

/// What became of the messages the adapter of workspace `ws` holds (`queued`): asked by bot, by the numbers, at most
/// `ASK_MAX` at once (agentd `GET …/bots/{id}/inbox?n=…`). Its word — only of the numbers asked, only of the words it knows
/// — moves each: `taken` — delivered; `dropped` — `refused` (its engine did not take it) or `lost`: a try, and it goes again;
/// `unknown` — "not delivered", it may have reached the bot; `closed` — "not delivered", the conversation is no longer the
/// bot's; `removed` — the owner took it out of the queue. A number the adapter does not know — it lost its ledger, or the
/// delivery under way when the service stopped did not reach it —: a try, and it goes again.
async fn look(app: &Arc<App>, ws: &str, now: i64) {
    let mut by_bot: HashMap<String, Vec<Entry>> = HashMap::new();
    let queued = rows(app, "workspace = ?1 AND (state = 'queued' OR ends = 1) AND legacy = 0 AND kind != 'answer' ORDER BY n", &[&ws]);
    for e in queued { by_bot.entry(e.bot.clone()).or_default().push(e); }
    // (the turns of the rooms, and those asked for in a messenger, told in the order they ended: the feed of a room, a topic has the answers in it — roomrun.rs; msgrun.rs)
    let mut rooms: Vec<(i64, Entry, Option<(String, Option<String>, Option<Turn>)>)> = Vec::new();
    for (bot, list) in by_bot {
        if !bots::valid_id(&bot) { continue }
        for chunk in list.chunks(ASK_MAX) {
            let q = chunk.iter().map(|e| e.n.to_string()).collect::<Vec<_>>().join(",");
            let Ok(v) = crate::botitems::ask_for(app, reqwest::Method::GET, &format!("/projects/{ws}/bots/{bot}/inbox?n={q}"), None, STATES_MAX, INBOX_WAIT).await else { continue };
            // (an answer that broke off on its way says of no number that the adapter knows it no more: the turns of the rooms are asked for again)
            let torn = !v["states"].is_array();
            let said = states_of(&v, &chunk.iter().map(|e| e.n).collect());
            let mut heard = Vec::new();
            for e in chunk {
                // (a run its engine has, waiting for how its turn ended)
                if torn && read_by_us(e) { continue }
                if e.ends && read_by_us(e) { let w = said.get(&e.n).cloned(); rooms.push((w.as_ref().and_then(|w| w.2.as_ref()?.at).unwrap_or(i64::MAX), e.clone(), w)); continue }
                if e.ends { let w = said.get(&e.n); let mut e = e.clone(); turn_word(app, &mut e, w, now); continue }
                let step = match said.get(&e.n) {
                    Some((s, w, t)) => word(s, w.as_deref(), t.clone()),
                    None => Step::Failed(t!("the workspace does not know this number").into()),
                };
                if let Step::Queued = step { heard.push(e.n.to_string()); continue }
                let mut e = e.clone();
                settle(app, &mut e, &step, false, now);
            }
            // it still has them: its word, written once an hour at most (`SILENT_MS`)
            if !heard.is_empty() { let _ = app.store.inbox_exec(&format!("UPDATE bot_inbox SET heard_at = ?1 WHERE n IN ({}) AND COALESCE(heard_at, 0) <= ?1 - ?2", heard.join(",")), &[&now, &HEARD_EVERY]); }
        }
    }
    rooms.sort_by_key(|r| (r.0, r.1.n));
    for (_, e, w) in rooms { if e.kind == ROOM { crate::roomrun::word(app, &e, w.as_ref(), now).await } else if e.kind == FLOW { crate::flowrun::flowbot::word(app, &e, w.as_ref(), now).await } else { crate::msgrun::word(app, &e, w.as_ref(), now).await } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::RawQuery;
    use axum::response::IntoResponse;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};

    const BOT: &str = "a1b2c3d4e5f6";
    const OTHER: &str = "b1b2c3d4e5f6";
    const WS: &str = "orbit-api";
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const THREAD: &str = "c0000000-0000-4000-8000-0000000000c2";
    const OWN: &str = "50000000-0000-4000-8000-000000000005";

    /// A core with one workspace and its adapter, as the tests tell it to be.
    #[derive(Default)]
    struct Core {
        stopped: AtomicBool,
        /// the project is gone: the core does not know it (404)
        gone: AtomicBool,
        /// the adapter's health; None — it does not answer
        health: Mutex<Option<Value>>,
        budgets: Mutex<Option<Value>>,
        /// a core of before: no route of a bot passes
        old_core: AtomicBool,
        /// what the adapter's route of the inbox answers to the deliveries, in turn; none left — `queued`
        inbox: Mutex<VecDeque<(u16, Value)>>,
        /// what it says of the states (the body), and of the owner's answer and the list of the items
        states: Mutex<Value>,
        answer: Mutex<Option<(u16, Value)>>,
        list: Mutex<Option<Value>>,
        /// what the core answers to a prompt (the way of before)
        prompt: Mutex<Option<(u16, Value)>>,
        /// by project: its adapter takes so long (ms) to answer a delivery
        slow: Mutex<HashMap<String, u64>>,
        /// the conversation has no process (until a resume), is in a turn
        dead: AtomicBool,
        busy: AtomicBool,
        /// the calls: method, path (after /api), query, body
        calls: Mutex<Vec<(String, String, Option<String>, Value)>>,
    }
    impl Core {
        fn ops(&self) -> Vec<String> { self.calls.lock().unwrap().iter().map(|(m, p, q, _)| format!("{m} {p}{}", q.as_ref().map(|q| format!("?{q}")).unwrap_or_default())).collect() }
        fn bodies(&self, path: &str) -> Vec<Value> { self.calls.lock().unwrap().iter().filter(|(_, p, _, _)| p == path).map(|(_, _, _, b)| b.clone()).collect() }
        fn delivered(&self) -> Vec<Value> { self.bodies(&format!("/projects/{WS}/bots/{BOT}/inbox")).into_iter().filter(|b| !b.is_null()).collect() }
        fn level(&self, items: u64, inbox: Option<u64>) { let mut h = json!({ "version": "0.1.0", "bot_threads": true, "bot_items": items }); if let Some(i) = inbox { h["bot_inbox"] = json!(i); } *self.health.lock().unwrap() = Some(h); }
    }

    fn bot(id: &str, name: &str) -> Value { json!({ "id": id, "workspace": WS, "name": name, "slug": name.to_lowercase(), "avatar": "face:pilot:blue", "chat_session": if id == BOT { json!(CHAT) } else { Value::Null }, "threads": if id == BOT { json!([{ "session": THREAD, "kind": "chat", "created_at": 1 }]) } else { json!([]) } }) }

    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        core.level(3, Some(1));
        type S = State<Arc<Core>>;
        let answer = |a: Option<(u16, Value)>| match a { Some((code, v)) => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response(), None => (StatusCode::NOT_FOUND, Json(json!({ "error": "agentd: 404" }))).into_response() };
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                c.calls.lock().unwrap().push(("GET".into(), format!("/projects/{p}"), None, Value::Null));
                if c.gone.load(Ordering::Relaxed) { return (StatusCode::NOT_FOUND, Json(json!({ "error": "project not found" }))) }
                (StatusCode::OK, Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": if c.stopped.load(Ordering::Relaxed) { "stopped" } else { "running" } } }))) }))
            .route("/api/agents/budgets/state", axum::routing::get(|State(c): S| async move { match c.budgets.lock().unwrap().clone() { Some(v) => Json(v).into_response(), None => StatusCode::NOT_FOUND.into_response() } }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move { match c.health.lock().unwrap().clone() { Some(h) => Json(h).into_response(), None => (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))).into_response() } }))
            .route("/api/projects/{p}/sessions/{id}/prompt", axum::routing::post(move |State(c): S, Path((_, id)): Path<(String, String)>, body: String| async move {
                c.calls.lock().unwrap().push(("POST".into(), format!("/projects/{WS}/sessions/{id}/prompt"), None, serde_json::from_str(&body).unwrap_or(Value::Null)));
                match c.prompt.lock().unwrap().clone() { Some((code, v)) => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response(), None => Json(json!({ "kind": "user" })).into_response() } }))
            .route("/api/projects/{p}/sessions", axum::routing::post(|State(c): S, body: String| async move { c.calls.lock().unwrap().push(("POST".into(), format!("/projects/{WS}/sessions"), None, serde_json::from_str(&body).unwrap_or(Value::Null))); c.dead.store(false, Ordering::Relaxed); Json(json!({ "ok": true })) }))
            .route("/api/projects/{p}/sessions/{id}", axum::routing::get(|State(c): S, Path((_, id)): Path<(String, String)>| async move { Json(json!({ "info": { "id": id, "alive": !c.dead.load(Ordering::Relaxed), "status": if c.busy.load(Ordering::Relaxed) { "working" } else { "idle" } } })) }))
            .route("/api/projects/{p}/sessions/{id}/queue", axum::routing::post(|State(c): S, Path((_, id)): Path<(String, String)>, body: String| async move { c.calls.lock().unwrap().push(("POST".into(), format!("/projects/{WS}/sessions/{id}/queue"), None, serde_json::from_str(&body).unwrap_or(Value::Null))); Json(json!({ "queued": true })) }))
            .route("/api/projects/{p}/bots/{*op}", axum::routing::any(move |State(c): S, method: axum::http::Method, Path((p, op)): Path<(String, String)>, RawQuery(q): RawQuery, body: String| async move {
                c.calls.lock().unwrap().push((method.to_string(), format!("/projects/{p}/bots/{op}"), q.clone(), serde_json::from_str(&body).unwrap_or(Value::Null)));
                let slow = c.slow.lock().unwrap().get(&p).copied();
                if let (Some(ms), "POST") = (slow, method.as_str()) { tokio::time::sleep(Duration::from_millis(ms)).await; }
                if c.old_core.load(Ordering::Relaxed) { return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("bot: not found — {op}") }))).into_response() }
                let rest = op.split_once('/').map(|(_, r)| r).unwrap_or("");
                match (method.as_str(), rest) {
                    ("POST", "inbox") => { let next = c.inbox.lock().unwrap().pop_front(); match next { Some((code, v)) => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response(), None => Json(json!({ "state": "queued" })).into_response() } }
                    ("GET", "inbox") => Json(c.states.lock().unwrap().clone()).into_response(),
                    ("GET", "items") => match c.list.lock().unwrap().clone() { Some(v) => Json(v).into_response(), None => answer(None) },
                    ("POST", r) if r.ends_with("/answer") => answer(c.answer.lock().unwrap().clone()),
                    _ => answer(None),
                } }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([bot(BOT, "Pilot"), bot(OTHER, "Owl")])).unwrap();
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "sessions": [], "ptys": [], "hub": true })]);
        *app.bots.items.gap.lock().unwrap() = Some(Duration::from_millis(50));
        long_running(&app);
        (app, core, dir)
    }
    /// The workspace runs, and its hub subscription has a snapshot (`hub: true`) — or it is stopped.
    fn stop(app: &App, core: &Core, yes: bool) { core.stopped.store(yes, Ordering::Relaxed); app.hub.set_projects(vec![json!({ "name": WS, "status": if yes { "stopped" } else { "running" }, "sessions": [], "ptys": [], "hub": !yes })]); }
    /// The workspace has run for long: an adapter that does not answer is a try, not a start (`starting`).
    fn long_running(app: &App) { app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0); }
    fn refused<T: std::fmt::Debug, E: Into<ApiError>>(r: Result<T, E>) -> (u16, String) { match r.map_err(Into::into) { Ok(v) => panic!("expected a refusal, got {v:?}"), Err(ApiError(c, m)) => (c.as_u16(), m.into()) } }
    async fn send_one(app: &Arc<App>, chat: &str, text: &str, rid: &str) -> Result<Value, ApiError> { send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": chat, "content": text, "request_id": rid }))).await.map(|Json(v)| v).map_err(ApiError::from) }
    fn record_of(app: &App, n: i64) -> Entry { one(app, n).unwrap() }
    /// A record of a message of bot `BOT` to `CHAT` as the table takes it, waiting, made at `at`.
    fn bare(rid: Option<&str>, at: i64) -> Entry { Entry { n: 0, workspace: WS.into(), bot: BOT.into(), chat: CHAT.into(), kind: "message".into(), body: json!({ "content": [] }), request_id: rid.map(str::to_string), state: "waiting".into(), tries: 0, next_at: 0, why: None, error: None, legacy: false, created_at: at, updated_at: at, done_at: None, retry_of: None, scheduled: None, size: 0, heard_at: None, preview: Value::Null, common: false, run: None, ends: false } }
    fn n_of(v: &Value) -> i64 { v["n"].as_i64().unwrap() }
    fn kinds(rx: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<String> { let mut out = Vec::new(); while let Ok(v) = rx.try_recv() { out.push(format!("{} {}", v["kind"].as_str().unwrap_or("?"), v["bot"].as_str().unwrap_or(""))); } out }
    async fn listed(app: &Arc<App>, all: bool) -> Value { list(State(app.clone()), Path(BOT.to_string()), Query(ListQ { chat: None, all: all.then(|| "1".to_string()) })).await.map(|Json(v)| v).unwrap() }

    /// The owner's message to a conversation whose new sign-in is owed and not answered yet: it waits for it — no try spent —, and
    /// goes once the switch is done; at most `HOLD_MS` from the first hold: then it goes, and the switch after its turn. A
    /// conversation switched, and one of another bot, are not held; nor while the adapter cannot switch (it waits for its update).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_waits_for_the_switch_its_conversation_owes() {
        let (app, core, dir) = rig().await;
        let order = |thread: &str, waits: Value| json!({ BOT: { "n": 1, "from": "claude-1a2b", "to": "claude-9z9z", "at": 1, "waits": waits, "conversations": [{ "id": CHAT, "state": "now", "asked": true }, { "id": THREAD, "state": thread, "asked": true }] } });
        // (what went to the adapter, by its words)
        let went = |core: &Core, text: &str| core.delivered().iter().filter(|b| b["content"][0]["text"] == text).count();
        app.store.put_kv("bots_account", &order("again", Value::Null)).unwrap();
        let t = now_ms();
        let v = send_one(&app, THREAD, "from the new sign-in — finish the report", "r-a1").await.unwrap();
        let n = n_of(&v);
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["tries"].as_i64()), (Some("waiting"), Some("account"), Some(0)), "{v}");
        assert_eq!(went(&core, "from the new sign-in — finish the report"), 0);
        // the chat switched: a message to it goes
        let v = send_one(&app, CHAT, "and you — the digest", "r-a2").await.unwrap();
        assert_eq!(v["state"].as_str(), Some("queued"));
        // the switch done: it goes
        app.store.put_kv("bots_account", &order("now", Value::Null)).unwrap();
        pass(&app, t + 20_000).await;
        assert_eq!((record_of(&app, n).state.as_str(), went(&core, "from the new sign-in — finish the report")), ("queued", 1));
        // a switch that does not come: two minutes at most from the first hold, then it goes
        app.store.put_kv("bots_account", &json!({ BOT: { "n": 2, "from": "claude-9z9z", "to": "claude-1a2b", "at": 2, "conversations": [{ "id": THREAD, "state": "ask" }] } })).unwrap();
        let t = now_ms();
        let v = send_one(&app, THREAD, "one more", "r-a3").await.unwrap();
        assert_eq!(v["why"].as_str(), Some("account"));
        pass(&app, t + crate::botaccount::HOLD_MS - 1_000).await;
        assert_eq!((record_of(&app, n_of(&v)).why.as_deref(), went(&core, "one more")), (Some("account"), 0), "held");
        pass(&app, t + crate::botaccount::HOLD_MS + 20_000).await;
        assert_eq!((record_of(&app, n_of(&v)).state.as_str(), went(&core, "one more")), ("queued", 1), "then it goes");
        // an adapter that cannot switch: nothing to wait for
        app.store.put_kv("bots_account", &order("ask", json!("adapter"))).unwrap();
        assert_eq!(send_one(&app, THREAD, "and more", "r-a4").await.unwrap()["state"].as_str(), Some("queued"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An edit of the bot writes its settings now, under its lock, and they are behind its record until they are there: a message of that moment
    /// is put off a beat, not until the hub's look — it goes once they are written. Behind with nobody writing them: as ever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_of_the_moment_of_an_edit_waits_a_beat() {
        let (app, core, dir) = rig().await;
        app.store.put_kv("bots_stale", &json!([{ "id": BOT }])).unwrap();
        let lock = app.bots.of(BOT);
        let writes = lock.lock().await;
        let t = now_ms();
        let v = send_one(&app, CHAT, "at that very moment", "r-b1").await.unwrap();
        let e = record_of(&app, n_of(&v));
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries), ("waiting", None, 0));
        assert!((t + 1_500..t + 10_000).contains(&e.next_at), "a beat: {}", e.next_at - t);
        app.store.put_kv("bots_stale", &json!([])).unwrap();
        drop(writes);
        pass(&app, e.next_at).await;
        assert_eq!((record_of(&app, e.n).state.as_str(), core.delivered().len()), ("queued", 1));
        // nobody writes them
        app.store.put_kv("bots_stale", &json!([{ "id": BOT }])).unwrap();
        let v = send_one(&app, CHAT, "later", "r-b2").await.unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str()), (Some("waiting"), Some("settings")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The bot's new engine for its main chat: the owner's message to it waits, by a word of its own, until the choice is asked of the
    /// workspace — one to the chat next to it does not —, and then goes, and takes the chat along.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_waits_until_the_new_engine_is_asked() {
        let (app, core, dir) = rig().await;
        let went = |core: &Core, text: &str| core.delivered().iter().filter(|b| b["content"][0]["text"] == text).count();
        let engine = |state: &str| json!({ format!("{BOT}:engine"): { "n": 3, "from": "", "to": "", "at": 3, "conversations": [{ "id": CHAT, "state": state }], "engine": { "from": { "agent": "claude" }, "to": { "agent": "codex" } } } });
        app.store.put_kv("bots_account", &engine("ask")).unwrap();
        let t = now_ms();
        let v = send_one(&app, CHAT, "on the new one already", "r-e1").await.unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["tries"].as_i64()), (Some("waiting"), Some("engine"), Some(0)), "{v}");
        assert!(v["error"].as_str().unwrap().contains("the chat's engine is still changing"), "{v}");
        assert_eq!(send_one(&app, THREAD, "and here — at once", "r-e2").await.unwrap()["state"].as_str(), Some("queued"));
        app.store.put_kv("bots_account", &engine("message")).unwrap();
        pass(&app, t + 11_000).await;
        assert_eq!((record_of(&app, n_of(&v)).state.as_str(), went(&core, "on the new one already")), ("queued", 1), "looked at again as soon as for a sign-in");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner writes to a bot, in the app or in a messenger: what its chat has said by then he has read (readmarks.rs). A message that has waited on his device for
    /// the network reads nothing that came meanwhile; the same request again reads nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn his_message_to_a_bot_reads_its_chat() {
        let (app, _core, dir) = rig().await;
        let new = || crate::readmarks::greeting(&app)["marks"][format!("c:{WS}/{CHAT}")]["new"].as_i64().unwrap_or(0);
        let answers = |n: i64| crate::readmarks::frame(&app, WS, &[json!({ "id": CHAT, "status": "idle", "last_seq": n * 10, "answers": { "n": n, "seq": n * 10, "at": now_ms() - 60_000 } })]);
        answers(1); answers(3);
        assert_eq!(new(), 2);
        let late = |waited: i64, rid: &str| send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": "yes", "request_id": rid, "waited": waited })));
        assert!(late(120_000, "r-1").await.is_ok());
        assert_eq!(new(), 2, "written two minutes ago, an answer came a minute ago");
        assert!(late(5_000, "r-1").await.is_ok());
        assert_eq!(new(), 2, "said already");
        assert!(late(5_000, "r-2").await.is_ok());
        assert_eq!(new(), 0);
        answers(4);
        assert_eq!(new(), 1);
        let b = crate::bots::one(&app, BOT).unwrap();
        from_messenger(&app, &b, CHAT, "yes", "tg:1", "telegram", now_ms()).unwrap();
        assert_eq!(new(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What he has said in a messenger is recorded later than he has said it — the service was away, his file took its time (msgrun.rs `given_as`: `at`) —: what the chat has said since he has not read by that, as with a message that waited on his device.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_word_of_some_time_ago_reads_nothing_that_came_since() {
        let (app, _core, dir) = rig().await;
        let new = || crate::readmarks::greeting(&app)["marks"][format!("c:{WS}/{CHAT}")]["new"].as_i64().unwrap_or(0);
        let answers = |n: i64| crate::readmarks::frame(&app, WS, &[json!({ "id": CHAT, "status": "idle", "last_seq": n * 10, "answers": { "n": n, "seq": n * 10, "at": now_ms() - 60_000 } })]);
        answers(1); answers(2);
        assert_eq!(new(), 1);
        let b = crate::bots::one(&app, BOT).unwrap();
        from_messenger_with(&app, &b, CHAT, &json!("here is the table"), json!({ "files": [], "told": "here is the table" }), "tg:1", "telegram", now_ms() - 180_000).unwrap();
        assert_eq!(new(), 1, "said three minutes ago, an answer came a minute ago");
        from_messenger(&app, &b, CHAT, "yes", "tg:2", "telegram", now_ms() - 5_000).unwrap();
        assert_eq!(new(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner answers a question of a bot — by a button in a messenger, by its card in "Inbox" —: he has written into the chat it was asked in, and what was said there by then he has read. The same answer again reads nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn his_answer_to_a_question_reads_its_chat() {
        let (app, core, dir) = rig().await;
        let new = || crate::readmarks::greeting(&app)["marks"][format!("c:{WS}/{CHAT}")]["new"].as_i64().unwrap_or(0);
        let answers = |n: i64| crate::readmarks::frame(&app, WS, &[json!({ "id": CHAT, "status": "idle", "last_seq": n * 10, "answers": { "n": n, "seq": n * 10, "at": now_ms() - 60_000 } })]);
        *core.list.lock().unwrap() = Some(json!({ "v": 5, "items": [asking()], "closed": [], "next_wake_at": null }));
        copied(&app).await;
        answers(1); answers(2);
        assert_eq!(new(), 1, "“EU or US?”");
        let mut done = asking();
        done["status"] = json!("working"); done["ask"] = Value::Null; done["version"] = json!(5);
        *core.answer.lock().unwrap() = Some((200, json!({ "item": done, "changed": true, "epoch": null })));
        answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "a-1" })).await.unwrap();
        assert_eq!(new(), 0);
        answers(3);
        let _ = answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "a-1" })).await;
        assert_eq!(new(), 1, "said already");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's message to a conversation of a bot whose workspace runs (8): recorded, and delivered at once — to the
    /// adapter's route of the inbox under its number, the message as a prompt takes it —; the adapter has it (`queued`), the
    /// apps hear of it. The same request again is the same record, and nothing more goes. When the frame's counter moves, the
    /// service asks the states: its engine has it — `delivered`. The list counts it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_is_recorded_first_and_goes_at_once_with_its_number() {
        let (app, core, dir) = rig().await;
        let mut rx = app.hub.frames();
        let v = send_one(&app, CHAT, "the digest of the day", "r-1").await.unwrap();
        let n = n_of(&v);
        assert!(n > 1_700_000_000_000, "the numbers start at the moment the table was made: {n}");
        assert_eq!((v["state"].as_str(), v["kind"].as_str(), v["chat"].as_str(), v["text"].as_str(), v["request_id"].as_str()), (Some("queued"), Some("message"), Some(CHAT), Some("the digest of the day"), Some("r-1")));
        assert_eq!(core.delivered(), [json!({ "n": n, "chat": CHAT, "content": [{ "type": "text", "text": "the digest of the day" }], "kind": "message", "at": v["created_at"] })], "with the time the record was written (step 4, part 4E)");
        assert!(kinds(&mut rx).contains(&format!("bot_inbox {BOT}")));
        assert!(v.get("again").is_none(), "made by this request: {v}");
        // the same request again: the same record, and nothing goes — said so (`again`), whatever the message says now
        for words in ["the digest of the day", "another message"] {
            let twice = send_one(&app, CHAT, words, "r-1").await.unwrap();
            assert_eq!((n_of(&twice), twice["again"].as_bool(), twice["text"].as_str()), (n, Some(true), Some("the digest of the day")), "{twice}");
        }
        assert_eq!(core.delivered().len(), 1);
        // the frame says something new: the states are asked — taken
        *core.states.lock().unwrap() = json!({ "states": [{ "n": n, "state": "taken" }], "v": 2 });
        frame(&app, WS, Some(2));
        pass(&app, now_ms()).await;
        assert!(core.ops().contains(&format!("GET /projects/{WS}/bots/{BOT}/inbox?n={n}")), "{:?}", core.ops());
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.done_at.is_some()), ("delivered", true));
        // the same count again asks nothing more
        let asked = core.ops().len();
        frame(&app, WS, Some(2));
        pass(&app, now_ms()).await;
        assert_eq!(core.ops().len(), asked);
        let l = listed(&app, false).await;
        assert_eq!((l["entries"].as_array().unwrap().len(), l["counts"].clone()), (0, json!({ "waiting": 0, "queued": 0, "failed": 0 })));
        assert_eq!(listed(&app, true).await["entries"][0]["n"].as_i64(), Some(n), "the closed ones are kept");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace: the message is recorded and waits — no try, nothing asked of it. Running, it waits for the
    /// bot's settings to be written there (a pause set while it was stopped is in them first) and for the core's spending
    /// limit: no try either. Its adapter that does not answer is a try — the next after its pause. Then it goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_workspace_keeps_it_until_it_runs_and_takes_it() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let v = send_one(&app, THREAD, "when you wake up — look at the logs", "r-2").await.unwrap();
        let n = n_of(&v);
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["tries"].as_i64()), (Some("waiting"), Some("stopped"), Some(0)));
        let t = now_ms();
        for k in 0..3 { pass(&app, t + k * 10_000).await; }
        assert!(core.ops().is_empty(), "a stopped workspace is never asked: {:?}", core.ops());
        // it runs, and the bot's settings are behind: no try
        stop(&app, &core, false);
        app.store.put_kv("bots_stale", &json!([{ "id": BOT }])).unwrap();
        pass(&app, t + 40_000).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries), ("waiting", Some("settings"), 0));
        assert!(core.delivered().is_empty());
        // written; the core's spending limit stops the workspace's turns: no try
        app.store.put_kv("bots_stale", &json!([])).unwrap();
        *core.budgets.lock().unwrap() = Some(json!([{ "scope": WS, "blocked": true, "spent": 12.5, "per_day": 10.0 }]));
        pass(&app, t + 200_000).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("waiting", Some("budget"), 0, Some("the daily spending limit (orbit-api) is used up: $12.50 of $10.00 in 24 h")));
        // the limit lets it; the adapter does not answer while the workspace is starting (it went running at t + 40 s): no try;
        // ten minutes after, a try — the next in 5 s
        *core.budgets.lock().unwrap() = None;
        *core.health.lock().unwrap() = None;
        pass(&app, t + 400_000).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.next_at), ("waiting", Some("starting"), 0, t + 410_000));
        pass(&app, t + 700_000).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.next_at), ("waiting", Some("retry"), 1, t + 705_000));
        pass(&app, t + 704_000).await;
        assert_eq!(record_of(&app, n).tries, 1, "not before its time");
        core.level(3, Some(1));
        pass(&app, t + 705_000).await;
        assert_eq!((record_of(&app, n).state.as_str(), core.delivered().len()), ("queued", 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The service's list of the bots does not read: a message that waits is not refused as one to a bot that is gone. It waits, no try spent,
    /// and goes once the list is put right. A bot that is not in a list that reads is gone: "not delivered" at once, as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_list_of_the_bots_that_does_not_read_refuses_nothing() {
        let (app, core, dir) = rig().await;
        let later = |text: &str, rid: &str| { let (app, core, text, rid) = (app.clone(), core.clone(), text.to_string(), rid.to_string()); async move { stop(&app, &core, true); let n = n_of(&send_one(&app, THREAD, &text, &rid).await.unwrap()); stop(&app, &core, false); n } };
        let n = later("look at the logs", "r-1").await;
        let good = app.store.kv_text("bots").unwrap();
        app.store.put_text("bots", "[{\"id\"");
        let t = now_ms();
        for k in 0..3 { pass(&app, t + k * 60_000).await; }
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("waiting", Some("unreadable"), 0, Some("the list of bots in the storage cannot be read — it is left as it is, the changes were not accepted (record bots)")));
        assert!(core.delivered().is_empty());
        app.store.put_text("bots", &good);
        pass(&app, t + 180_000).await;
        assert_eq!((record_of(&app, n).state.as_str(), core.delivered().len()), ("queued", 1));
        *core.states.lock().unwrap() = json!({ "states": [{ "n": n, "state": "taken" }] });
        let n = later("and more", "r-2").await;
        app.store.put_kv("bots", &json!([bot(OTHER, "Owl")])).unwrap();
        pass(&app, t + 240_000).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.error.as_deref()), ("failed", Some("refused"), Some("bot not found")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Tries and terms: a delivery that does not go is tried again after 5 s, 30 s, 2 min, 10 min; the fifth that does not go
    /// is "not delivered" (`tries`, with the last words). A record a day old that still waits is "not delivered" (`expired`)
    /// whatever its tries.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tries_after_their_pauses_and_a_day() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let n = n_of(&send_one(&app, CHAT, "one", "r-3").await.unwrap());
        stop(&app, &core, false);
        let t = now_ms();
        let mut at = t;
        for (k, pause) in [5i64, 30, 120, 600].iter().enumerate() {
            core.inbox.lock().unwrap().push_back((500, json!({ "error": "agentd: 500 — the bot's home: the task crashed" })));
            pass(&app, at).await;
            let e = record_of(&app, n);
            assert_eq!((e.state.as_str(), e.tries, e.next_at), ("waiting", k as i64 + 1, at + pause * 1000), "try {}", k + 1);
            at += pause * 1000;
        }
        core.inbox.lock().unwrap().push_back((500, json!({ "error": "agentd: 500 — the bot's home: the task crashed" })));
        pass(&app, at).await;
        // (a 5xx may have reached the adapter: it is asked by the number first — it does not know it)
        assert_eq!((record_of(&app, n).state.as_str(), record_of(&app, n).why.as_deref()), ("waiting", Some("ask")));
        pass(&app, at).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries), ("failed", Some("tries"), 5));
        assert!(e.error.as_deref().is_some_and(|w| w.contains("the task crashed")), "{:?}", e.error);
        assert_eq!(core.delivered().len(), 5);
        // a day: what waits is "not delivered" at the next pass
        stop(&app, &core, true);
        let m = n_of(&send_one(&app, CHAT, "two", "r-4").await.unwrap());
        app.store.inbox_exec("UPDATE bot_inbox SET created_at = ?1 WHERE n = ?2", &[&(t - DAY_MS), &m]).unwrap();
        pass(&app, t).await;
        let e = record_of(&app, m);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.error.as_deref()), ("failed", Some("expired"), Some("the workspace did not take it within a day")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Refusals by meaning: a conversation that is not the bot's by its record is refused at the door (409) and recorded
    /// nowhere; a refusal of the adapter to the try within the owner's request comes to the owner as it is, and leaves no
    /// record; to a later try — "not delivered" at once, no try more: refused, may have reached the bot, conversation closed
    /// (by the adapter's word, or by the bot's record before anything is asked).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refusals_by_meaning_end_it_at_once() {
        let (app, core, dir) = rig().await;
        assert_eq!(refused(send_one(&app, OWN, "x", "r-5").await), (409, "the chat 50000000 is not open with the bot “Pilot” — the message was not recorded".to_string()));
        for (body, says) in [(json!({ "chat": CHAT, "content": "x" }), "request_id must be the id of a request: Latin letters, digits, - _ . :, up to 120 characters"), (json!({ "chat": "../x", "content": "x", "request_id": "r" }), "chat must be the id of a chat"),
            (json!({ "chat": CHAT, "content": " ", "request_id": "r" }), "the message is empty"), (json!({ "chat": CHAT, "content": [{ "type": "tool_use" }], "request_id": "r" }), "a message has only text and image blocks")] {
            assert_eq!(refused(send(State(app.clone()), Path(BOT.to_string()), Json(body)).await), (400, says.to_string()));
        }
        assert_eq!(refused(send(State(app.clone()), Path("ffffffffffff".to_string()), Json(json!({ "chat": CHAT, "content": "x", "request_id": "r" }))).await).0, 404);
        // the adapter refuses the first try: the owner has its words, and there is no record
        core.inbox.lock().unwrap().push_back((409, json!({ "error": "agentd: 409 — the chat c0000000 is not open with the bot — nothing was changed" })));
        assert_eq!(refused(send_one(&app, CHAT, "x", "r-6").await), (409, "the chat c0000000 is not open with the bot — nothing was changed".to_string()));
        assert!(rows(&app, "1", &[]).is_empty() && core.delivered().len() == 1);
        // a later try: "not delivered" at once
        let later = |text: &str, rid: &str| { let app = app.clone(); let core = core.clone(); let (text, rid) = (text.to_string(), rid.to_string()); async move { stop(&app, &core, true); let n = n_of(&send_one(&app, CHAT, &text, &rid).await.unwrap()); stop(&app, &core, false); n } };
        let a = later("one", "r-7").await;
        core.inbox.lock().unwrap().push_back((409, json!({ "error": "agentd: 409 — the chat c0000000 is not open with the bot — nothing was changed" })));
        pass(&app, now_ms()).await;
        let e = record_of(&app, a);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("failed", Some("refused"), 0, Some("the chat c0000000 is not open with the bot — nothing was changed")));
        let b = later("two", "r-8").await;
        core.inbox.lock().unwrap().push_back((200, json!({ "n": b, "state": "dropped", "why": "unknown", "again": true })));
        pass(&app, now_ms()).await;
        assert_eq!((record_of(&app, b).state.as_str(), record_of(&app, b).why.as_deref()), ("failed", Some("unknown")));
        // the bot's record closes the conversation before the try: nothing is asked of the adapter
        let c = later("three", "r-9").await;
        let mut bots_now = app.store.get_kv("bots").unwrap().unwrap();
        bots_now[0]["threads"] = json!([]);
        bots_now[0]["chat_session"] = json!(THREAD);
        app.store.put_kv("bots", &bots_now).unwrap();
        let before = core.delivered().len();
        pass(&app, now_ms()).await;
        assert_eq!((record_of(&app, c).state.as_str(), record_of(&app, c).why.as_deref(), core.delivered().len()), ("failed", Some("closed"), before));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the adapter says of the numbers it holds moves them, and only that: `taken` — delivered; `dropped` `refused` or
    /// `lost` — a try, and it goes again under its number; `removed` — the owner took it out of the queue; `unknown`, `closed`
    /// — "not delivered"; a number it does not know — a try. A number not asked, a word it has not, a state of another shape
    /// are left out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_the_adapter_says_of_its_numbers_moves_them() {
        let (app, core, dir) = rig().await;
        let mut ns: Vec<i64> = Vec::new();
        for (t, r) in [("a", "s-1"), ("b", "s-2"), ("c", "s-3"), ("d", "s-4"), ("e", "s-5"), ("f", "s-6"), ("g", "s-7")] { ns.push(n_of(&send_one(&app, CHAT, t, r).await.unwrap())); }
        assert!(ns.iter().all(|n| record_of(&app, *n).state == "queued"));
        *core.states.lock().unwrap() = json!({ "states": [
            { "n": ns[0], "state": "taken" }, { "n": ns[1], "state": "dropped", "why": "refused" }, { "n": ns[2], "state": "dropped", "why": "lost" }, { "n": ns[3], "state": "dropped", "why": "removed" },
            { "n": ns[4], "state": "dropped", "why": "unknown" }, { "n": ns[5], "state": "queued" },
            // what was not asked, words it has not, a state of no shape
            { "n": 5, "state": "taken" }, { "n": ns[5], "state": "eaten" }, { "n": ns[5], "state": "dropped", "why": "whatever" }, { "n": "x" }] });
        let t = now_ms();
        frame(&app, WS, Some(10));
        pass(&app, t).await;
        let st = |k: usize| { let e = record_of(&app, ns[k]); (e.state, e.why, e.tries) };
        assert_eq!(st(0), ("delivered".into(), None, 0));
        assert_eq!(st(1), ("waiting".into(), Some("retry".into()), 1));
        assert_eq!(st(2), ("waiting".into(), Some("retry".into()), 1));
        assert_eq!(st(3), ("removed".into(), Some("removed".into()), 0));
        assert_eq!(st(4), ("failed".into(), Some("unknown".into()), 0));
        assert_eq!(st(5), ("queued".into(), None, 0), "its word is `queued`: what came after it of another shape is left out");
        assert_eq!(st(6), ("waiting".into(), Some("retry".into()), 1), "a number it does not know: a try");
        assert!(one(&app, 5).is_none());
        // they go again under their numbers after the pause
        let before = core.delivered().len();
        pass(&app, t + 5_000).await;
        let again: Vec<i64> = core.delivered()[before..].iter().map(|b| b["n"].as_i64().unwrap()).collect();
        assert_eq!(again, [ns[1], ns[2], ns[6]]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A restart of the service in the middle of a delivery (`revive`): a message waits to be asked of the adapter by its number
    /// (`ask`) — it knows it: its word; it does not: it goes, in that same try; an answer goes again (its request_id makes it the
    /// one made); one of the way of before may have gone — "not delivered", `unknown`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_in_the_middle_asks_the_adapter_first() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let known = n_of(&send_one(&app, CHAT, "one", "t-1").await.unwrap());
        let unknown = n_of(&send_one(&app, CHAT, "two", "t-2").await.unwrap());
        let old = n_of(&send_one(&app, CHAT, "three", "t-3").await.unwrap());
        for n in [known, unknown, old] { app.store.inbox_exec("UPDATE bot_inbox SET state = 'delivering' WHERE n = ?1", &[&n]).unwrap(); }
        app.store.inbox_exec("UPDATE bot_inbox SET legacy = 1 WHERE n = ?1", &[&old]).unwrap();
        stop(&app, &core, false);
        revive(&app, now_ms(), true);
        let st = |n: i64| { let e = record_of(&app, n); (e.state, e.why) };
        assert_eq!((st(known), st(unknown)), (("waiting".into(), Some("ask".into())), ("waiting".into(), Some("ask".into()))));
        assert_eq!(st(old), ("failed".into(), Some("unknown".into())));
        *core.states.lock().unwrap() = json!({ "states": [{ "n": known, "state": "taken" }] });
        pass(&app, now_ms()).await;
        assert_eq!((st(known), st(unknown), record_of(&app, unknown).tries), (("delivered".into(), None), ("queued".into(), None), 0));
        let asked_then = |n: i64| core.ops().iter().position(|o| o == &format!("GET /projects/{WS}/bots/{BOT}/inbox?n={n}"));
        let went = core.ops().iter().position(|o| o == &format!("POST /projects/{WS}/bots/{BOT}/inbox"));
        assert!(asked_then(known).is_some() && asked_then(unknown) < went && went.is_some(), "asked first: {:?}", core.ops());
        assert_eq!(core.delivered().iter().map(|d| d["n"].as_i64().unwrap()).collect::<Vec<_>>(), [unknown], "only what the adapter did not know went");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An adapter without the inbox (no `bot_inbox` in its health), a core without its route: the message goes the way of
    /// before — one prompt of the core, no number — and one try only: one that does not go is "not delivered" (`legacy`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_way_of_before_is_one_prompt_and_one_try() {
        let (app, core, dir) = rig().await;
        core.level(3, None);
        let v = send_one(&app, CHAT, "the old way", "u-1").await.unwrap();
        assert_eq!((v["state"].as_str(), v["legacy"].as_bool()), (Some("delivered"), Some(true)));
        assert_eq!(core.bodies(&format!("/projects/{WS}/sessions/{CHAT}/prompt")), [json!({ "content": [{ "type": "text", "text": "the old way" }] })]);
        assert!(core.delivered().is_empty());
        // a core of before: the route of the inbox does not pass — the prompt
        core.level(3, Some(1));
        core.old_core.store(true, Ordering::Relaxed);
        assert_eq!(send_one(&app, CHAT, "core old", "u-2").await.unwrap()["legacy"], true);
        assert_eq!(core.bodies(&format!("/projects/{WS}/sessions/{CHAT}/prompt")).len(), 2);
        // a prompt that does not go: "not delivered" at once, no second try
        core.old_core.store(false, Ordering::Relaxed);
        core.level(3, None);
        *core.prompt.lock().unwrap() = Some((502, json!({ "error": "agentd does not answer: timeout" })));
        stop(&app, &core, true);
        let n = n_of(&send_one(&app, CHAT, "will not arrive", "u-3").await.unwrap());
        stop(&app, &core, false);
        pass(&app, now_ms()).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.legacy), ("failed", Some("legacy"), true));
        pass(&app, now_ms() + 60_000).await;
        assert_eq!(core.bodies(&format!("/projects/{WS}/sessions/{CHAT}/prompt")).len(), 3, "one try");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An item of the bot's copy with an open question (`ask` 9, two options) in conversation `CHAT`.
    fn asking() -> Value {
        json!({ "n": 3, "title": "Pick the region", "about": "", "done_means": "", "status": "needs_owner", "chat": CHAT, "links": [], "wait": null, "version": 4, "created_at": 1, "updated_at": 2, "closed_at": null, "closed_by": null, "close_note": null, "last": null,
            "ask": { "id": 9, "at": 1, "question": "EU or US?", "options": [{ "label": "EU" }, { "label": "US" }] } })
    }
    async fn answer_one(app: &Arc<App>, body: Value) -> Result<Value, Said> { crate::botitems::answer(State(app.clone()), Path((BOT.to_string(), "3".to_string())), Json(body)).await.map(|Json(v)| v) }
    /// What a route said that is not a success: its status and its body.
    fn said<T: std::fmt::Debug>(r: Result<T, Said>) -> (u16, Value) { match r { Ok(v) => panic!("expected a refusal, got {v:?}"), Err(Said(c, v)) => (c.as_u16(), v) } }
    async fn copied(app: &Arc<App>) {
        crate::botitems::want(app, BOT);
        for _ in 0..300 { tokio::time::sleep(Duration::from_millis(10)).await; if crate::botitems::copied_item(app, BOT, 3)["ask"]["id"] == 9 { return } }
        panic!("the copy was not read");
    }

    /// The owner's answer to the bot's question goes through the inbox: the workspace runs — the route of the answer of
    /// before, as before (the copy takes the item), and the record says `delivered`. The workspace stopped — 200 all the
    /// same: the answer is recorded (`inbox`), the item as the copy has it — its question on it: the copy stays as the
    /// adapter has it — in the answer, the question out of "Inbox"; for the app of before `waits_for: "chat"` ("Answer
    /// recorded…"). Once it runs, the pump delivers it by that route, under its request_id. The same request again is the
    /// same record; a refusal by meaning at once comes as it is and leaves no record; an adapter that takes no answers —
    /// 409, what to update.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_answer_goes_through_the_inbox_and_waits_for_a_stopped_workspace() {
        let (app, core, dir) = rig().await;
        *core.list.lock().unwrap() = Some(json!({ "v": 5, "items": [asking()], "closed": [], "next_wake_at": null }));
        copied(&app).await;
        let mut done = asking();
        done["status"] = json!("working"); done["ask"] = Value::Null; done["version"] = json!(5);
        *core.answer.lock().unwrap() = Some((200, json!({ "item": done, "changed": true, "epoch": null })));
        let v = answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "a-1" })).await.unwrap();
        assert_eq!((v["item"]["status"].as_str(), v["changed"].as_bool(), v["inbox"]["state"].as_str(), v["inbox"]["kind"].as_str(), v["inbox"]["text"].as_str()), (Some("working"), Some(true), Some("delivered"), Some("answer"), Some("US")));
        // (the record names its item: an answer whose conversation is not known is shown at its card)
        assert_eq!(v["inbox"]["item_title"].as_str(), Some("Pick the region"));
        assert!(v.get("waits_for").is_none());
        assert_eq!(core.bodies(&format!("/projects/{WS}/bots/{BOT}/items/3/answer")), [json!({ "ask": 9, "option": 1, "request_id": "a-1" })]);
        // the workspace stopped: recorded, 200, the item as the answer leaves it
        *core.list.lock().unwrap() = Some(json!({ "v": 6, "items": [asking()], "closed": [], "next_wake_at": null }));
        crate::botitems::want(&app, BOT);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(crate::botitems::copied_item(&app, BOT, 3)["ask"]["id"], 9);
        stop(&app, &core, true);
        let v = answer_one(&app, json!({ "ask": 9, "text": "We take EU", "request_id": "a-2" })).await.unwrap();
        assert_eq!((v["item"]["status"].as_str(), v["item"]["ask"]["id"].as_u64(), v["waits_for"].as_str(), v["inbox"]["state"].as_str(), v["inbox"]["why"].as_str()), (Some("needs_owner"), Some(9), Some("chat"), Some("waiting"), Some("stopped")));
        assert_eq!(crate::botitems::copied_item(&app, BOT, 3)["ask"]["id"], 9, "the copy is not ahead of the adapter");
        let asks = vec![json!({ "bot": BOT, "n": 3, "ask": { "id": 9 } }), json!({ "bot": OTHER, "n": 3, "ask": { "id": 9 } })];
        assert_eq!(unanswered(&app, asks).len(), 1, "its question is out of “Inbox” while it waits");
        let n = v["inbox"]["n"].as_i64().unwrap();
        assert_eq!(answer_one(&app, json!({ "ask": 9, "text": "We take EU", "request_id": "a-2" })).await.unwrap()["inbox"]["n"].as_i64(), Some(n), "the same request: the same record");
        // it runs: the pump delivers it by the route of before, under its request_id
        stop(&app, &core, false);
        pass(&app, now_ms()).await;
        assert_eq!(record_of(&app, n).state, "delivered");
        assert_eq!(core.bodies(&format!("/projects/{WS}/bots/{BOT}/items/3/answer")).last().unwrap(), &json!({ "ask": 9, "text": "We take EU", "request_id": "a-2" }));
        // refused by meaning at once: the owner has the words, no record
        *core.answer.lock().unwrap() = Some((409, json!({ "error": "agentd: 409 — no. 3 no longer has this question — nothing was changed" })));
        assert_eq!(refused(answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "a-3" })).await), (409, "no. 3 no longer has this question — nothing was changed".to_string()));
        assert!(by_rid(&app, BOT, "a-3").is_none());
        // an adapter that takes no answers; the core's spending limit at the door
        core.level(1, None);
        assert_eq!(refused(answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "a-4" })).await), (409, "the agent of the workspace orbit-api cannot do this yet — update the workspace and try again".to_string()));
        core.level(3, Some(1));
        *core.budgets.lock().unwrap() = Some(json!([{ "scope": "total", "blocked": true, "spent": 30.0, "per_day": 25.0 }]));
        assert_eq!(refused(answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "a-5" })).await).0, 402);
        assert!(by_rid(&app, BOT, "a-5").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record names its conversation: one next to the common chat by its title
    /// — the one the bot's record keeps of it while its workspace stands, the owner's name of its record in the hub's snapshot while
    /// it runs —, in the record and in the card "not delivered"; the common chat by its word (`common`), with no title; a
    /// conversation the bot's record has no title of (opened before) — none. Text, one line, bounded.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_record_names_its_conversation() {
        let (app, core, dir) = rig().await;
        let mut pilot = bot(BOT, "Pilot");
        pilot["threads"][0]["title"] = json!(format!("Report on the release\n{}", "ß".repeat(300)));
        app.store.put_kv("bots", &json!([pilot, bot(OTHER, "Owl")])).unwrap();
        stop(&app, &core, true);
        let common = send_one(&app, CHAT, "to the common one", "t-1").await.unwrap();
        let next = send_one(&app, THREAD, "beside it", "t-2").await.unwrap();
        assert_eq!((common.get("chat_title"), common["common"].as_bool()), (None, Some(true)), "{common}");
        let title = next["chat_title"].as_str().unwrap().to_string();
        assert!(title.starts_with("Report on the release") && !title.contains('\n') && title.chars().count() == CHAT_TITLE_MAX, "{title}");
        for n in [n_of(&common), n_of(&next)] { app.store.inbox_exec("UPDATE bot_inbox SET state = 'failed', why = 'tries', error = 'agentd does not answer', done_at = 1 WHERE n = ?1", &[&n]).unwrap(); }
        let inbox = crate::api::inbox_from(&app, &[json!({ "name": WS, "status": "stopped" })], &json!({})).await;
        let cards = inbox["undelivered"].as_array().unwrap();
        assert_eq!(cards.iter().map(|c| (c["chat"].as_str().unwrap().to_string(), c.get("chat_title").and_then(|t| t.as_str()).map(str::to_string))).collect::<Vec<_>>(), [(THREAD.to_string(), Some(title.clone())), (CHAT.to_string(), None)]);
        // the workspace runs, and the owner has named the conversation anew: the name of its record now
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "hub": true, "sessions": [{ "id": THREAD, "title": "Pilot · 2", "label": "Release 2.0" }], "ptys": [] })]);
        let l = listed(&app, false).await;
        let named: Vec<Option<String>> = l["entries"].as_array().unwrap().iter().map(|e| e.get("chat_title").and_then(|t| t.as_str()).map(str::to_string)).collect();
        assert_eq!(named, [None, Some("Release 2.0".to_string())]);
        // a conversation the bot's record keeps no title of, its workspace stopped: none
        app.store.put_kv("bots", &json!([bot(BOT, "Pilot"), bot(OTHER, "Owl")])).unwrap();
        stop(&app, &core, true);
        let b = bots::one(&app, BOT).unwrap();
        assert_eq!(chat_title(&app, &b, THREAD), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record that becomes "not delivered" is told the owner: a push by the switch of the errors — which bot, which
    /// conversation, why, where it opens; nothing of what the message said — and a line to the channels bound to everything; once
    /// a record: a card put back after a refused "Retry", the passes after — nothing more. The switch off: the channels alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_record_not_delivered_is_told_the_owner_once() {
        let (app, core, dir) = rig().await;
        let mut pilot = bot(BOT, "Pilot");
        pilot["threads"][0]["title"] = json!("Report on the release");
        app.store.put_kv("bots", &json!([pilot, bot(OTHER, "Owl")])).unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let base = crate::push::tests::mock_push(seen.clone()).await;
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        let channel = crate::channels::queue_for_tests(&app);
        let lines = || app.store.outbox_pending(&channel).unwrap().into_iter().map(|j| (j.msg.title, j.msg.line)).collect::<Vec<_>>();
        let pushed = || seen.lock().unwrap().len();
        stop(&app, &core, true);
        let n = n_of(&send_one(&app, THREAD, "a secret text", "u-1").await.unwrap());
        // a day passes: "not delivered"
        app.store.inbox_exec("UPDATE bot_inbox SET created_at = created_at - ?2 WHERE n = ?1", &[&n, &(DAY_MS + 1)]).unwrap();
        pass(&app, now_ms()).await;
        assert_eq!(record_of(&app, n).state, "failed");
        for _ in 0..300 { if pushed() == 1 && lines().len() == 1 { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!((pushed(), lines()), (1, vec![("Pilot: not delivered".to_string(), " — The message to the chat “Report on the release” was not delivered: the workspace did not take it within a day — send it again or remove it in Inbox".to_string())]));
        let b = bots::one(&app, BOT).unwrap();
        assert!(!crate::push::undelivered_words_for_tests(&app, &b, &record_of(&app, n)).1.contains("secret"));
        // once a record: "Retry" refused (the core's spending limit) puts the card back; the next passes — nothing more
        stop(&app, &core, false);
        *core.budgets.lock().unwrap() = Some(json!([{ "scope": WS, "per_day": 1.0, "action": "stop", "spent": 2.0, "blocked": true }]));
        let act_on = |what: &str| { let app = app.clone(); let what = what.to_string(); async move { act(State(app), Path((BOT.to_string(), n.to_string(), what))).await.map(|Json(v)| v) } };
        assert_eq!(said(act_on("retry").await).0, 402);
        assert_eq!(record_of(&app, n).state, "failed", "the card back");
        pass(&app, now_ms()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!((pushed(), lines().len()), (1, 1));
        // the switch of the errors off: the channels alone; to the common chat — its word
        let mut p = crate::push::prefs(&app.store); p.error = false; app.store.put_kv("push.prefs", &serde_json::to_value(&p).unwrap()).unwrap();
        *core.budgets.lock().unwrap() = None;
        stop(&app, &core, true);
        let m = n_of(&send_one(&app, CHAT, "to the common one", "u-2").await.unwrap());
        app.store.inbox_exec("UPDATE bot_inbox SET created_at = created_at - ?2 WHERE n = ?1", &[&m, &(DAY_MS + 1)]).unwrap();
        pass(&app, now_ms()).await;
        for _ in 0..300 { if lines().len() == 2 { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!((pushed(), lines().len()), (1, 2));
        assert!(lines()[1].1.starts_with(" — The message to the main chat was not delivered"), "{:?}", lines());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Not delivered": only records of the inbox make a card — in "Inbox"'s group `undelivered`, with the bot, the words
    /// and why. "Retry" — a new record with a new number and the same body, tried at once; the card closes. "Remove" —
    /// closes it. Neither for what is under way or delivered. At most `FAILED_PER_BOT` of a bot: the oldest go. The counts
    /// of the bot: "queued N · not delivered M".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_card_not_delivered_is_sent_again_or_removed() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let a = n_of(&send_one(&app, CHAT, "the lost one", "c-1").await.unwrap());
        let b = n_of(&send_one(&app, THREAD, "second", "c-2").await.unwrap());
        let waits = n_of(&send_one(&app, CHAT, "waiting", "c-3").await.unwrap());
        for n in [a, b] { app.store.inbox_exec("UPDATE bot_inbox SET state = 'failed', why = 'tries', error = 'agentd does not answer', done_at = 1 WHERE n = ?1", &[&n]).unwrap(); }
        let l = listed(&app, false).await;
        assert_eq!(l["counts"], json!({ "waiting": 1, "queued": 0, "failed": 2 }));
        let projects = vec![json!({ "name": WS, "status": "stopped" })];
        let inbox = crate::api::inbox_from(&app, &projects, &json!({})).await;
        let cards = inbox["undelivered"].as_array().unwrap();
        assert_eq!(cards.iter().map(|c| c["n"].as_i64().unwrap()).collect::<Vec<_>>(), [b, a], "the newest first");
        assert_eq!((cards[1]["key"].as_str(), cards[1]["name"].as_str(), cards[1]["text"].as_str(), cards[1]["why"].as_str(), cards[1]["running"].as_bool()), (Some(format!("inbox:{a}").as_str()), Some("Pilot"), Some("the lost one"), Some("tries"), Some(false)));
        let act_on = |n: i64, what: &str| { let app = app.clone(); let what = what.to_string(); async move { act(State(app), Path((BOT.to_string(), n.to_string(), what))).await.map(|Json(v)| v) } };
        // "Retry": the workspace runs — a new number; it goes after what waits in its conversation (`waits`, recorded
        // before it), and the card closes
        stop(&app, &core, false);
        let again = act_on(a, "retry").await.unwrap();
        assert!(again["n"].as_i64().unwrap() > waits && again["retry_of"].as_i64() == Some(a) && again["state"] == "waiting" && again["why"] == "behind", "{again}");
        pass(&app, now_ms()).await;
        assert_eq!(record_of(&app, n_of(&again)).state, "queued");
        assert_eq!(core.delivered().iter().map(|d| d["content"][0]["text"].clone()).collect::<Vec<_>>(), [json!("waiting"), json!("the lost one")]);
        assert_eq!((record_of(&app, a).state.as_str(), record_of(&app, a).why.as_deref()), ("removed", Some("retried")));
        // "Remove"
        assert_eq!(act_on(b, "dismiss").await.unwrap()["why"], "dismissed");
        assert!(crate::api::inbox_from(&app, &projects, &json!({})).await["undelivered"].as_array().unwrap().is_empty());
        // not for what is under way or delivered, not twice
        assert_eq!(refused(act_on(again["n"].as_i64().unwrap(), "dismiss").await).0, 409);
        assert_eq!(refused(act_on(a, "retry").await), (409, format!("already sent again: new record no. {}", n_of(&again))));
        assert_eq!(refused(act_on(waits, "retry").await), (409, "only what was not delivered can be sent again".to_string()));
        assert_eq!(refused(act_on(999, "retry").await).0, 404);
        assert_eq!(refused(act_on(waits, "cancel").await).0, 404);
        // the cap of the cards of a bot
        for k in 0..(FAILED_PER_BOT + 3) { let n = app.store.inbox_insert(&bare(None, k)).unwrap().unwrap(); let mut e = record_of(&app, n); e.state = "failed".into(); save(&app, &mut e, "waiting", now_ms()); }
        assert_eq!(count(&app, "bot = ?1 AND state = 'failed'", &[&BOT]).0, FAILED_PER_BOT);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Retry" of one card is one new record: the card is claimed first — two presses at once (a double click, two tabs) make
    /// one record and one delivery, and the other press is told it is sent again already; a press after that names the new
    /// record. A check that refuses — the core's spending limit, a refusal by meaning of the first try — leaves the card as it
    /// was.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retry_of_one_card_is_one_record() {
        let (app, core, dir) = rig().await;
        let card = |app: &App, n: i64| { app.store.inbox_exec("UPDATE bot_inbox SET state = 'failed', why = 'tries', error = 'agentd does not answer', done_at = 1 WHERE n = ?1", &[&n]).unwrap(); };
        stop(&app, &core, true);
        let a = n_of(&send_one(&app, CHAT, "start the deploy", "d-1").await.unwrap());
        card(&app, a);
        stop(&app, &core, false);
        let press = |n: i64| { let app = app.clone(); async move { act(State(app), Path((BOT.to_string(), n.to_string(), "retry".to_string()))).await.map(|Json(v)| v) } };
        let (x, y) = tokio::join!(press(a), press(a));
        let (new, other) = match (x, y) { (Ok(v), Err(s)) | (Err(s), Ok(v)) => (v, s), (x, y) => panic!("one press makes the record: {x:?} {y:?}") };
        assert_eq!((new["retry_of"].as_i64(), new["state"].as_str()), (Some(a), Some("queued")));
        assert!(other.0 == StatusCode::CONFLICT && other.1["error"].as_str().unwrap().starts_with("already sent again"), "{other:?}");
        let words: Vec<Value> = core.delivered().iter().map(|d| d["content"].clone()).collect();
        assert_eq!(words, vec![json!([{ "type": "text", "text": "start the deploy" }])], "the bot gets it once");
        let (code, v) = said(press(a).await);
        assert_eq!((code, v["error"].as_str(), v["inbox"]["n"].as_i64()), (409, Some(format!("already sent again: new record no. {}", n_of(&new)).as_str()), Some(n_of(&new))));
        assert_eq!(rows(&app, "retry_of = ?1", &[&a]).len(), 1);
        // a check that refuses leaves the card: the core's spending limit; a refusal by meaning of the first try
        stop(&app, &core, true);
        let b = n_of(&send_one(&app, CHAT, "second", "d-2").await.unwrap());
        card(&app, b);
        stop(&app, &core, false);
        *core.budgets.lock().unwrap() = Some(json!([{ "scope": WS, "blocked": true, "spent": 12.5, "per_day": 10.0 }]));
        // (the refusal says so by its word, and which limit; a message sent, the same; any other refusal of the service, by its
        // status: `ApiError`)
        let (code, v) = said(press(b).await);
        assert_eq!((code, v["code"].as_str(), v["reason"].as_str()), (402, Some("spending_stop"), Some("workspace")), "{v}");
        let (code, v) = said(send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": "third", "request_id": "d-9" }))).await);
        assert_eq!((code, v["code"].as_str(), v["reason"].as_str(), v["error"].as_str()), (402, Some("spending_stop"), Some("workspace"), Some("the daily spending limit (orbit-api) is used up: $12.50 of $10.00 in 24 h")), "{v}");
        let body = |e: ApiError| async move { serde_json::from_slice::<Value>(&axum::body::to_bytes(e.into_response().into_body(), 1 << 16).await.unwrap()).unwrap() };
        assert_eq!(body(ApiError(StatusCode::PAYMENT_REQUIRED, "the limit".into())).await, json!({ "error": "the limit", "code": "spending_stop" }));
        assert_eq!(body(ApiError(StatusCode::CONFLICT, "taken".into())).await, json!({ "error": "taken" }));
        *core.budgets.lock().unwrap() = None;
        assert_eq!((record_of(&app, b).state.as_str(), record_of(&app, b).why.as_deref()), ("failed", Some("tries")));
        core.inbox.lock().unwrap().push_back((409, json!({ "error": "agentd: 409 — the chat c0000000 is not open with the bot — nothing was changed" })));
        assert_eq!(said(press(b).await), (409, json!({ "error": "the chat c0000000 is not open with the bot — nothing was changed" })));
        assert_eq!((record_of(&app, b).state.as_str(), rows(&app, "retry_of = ?1", &[&b]).len()), ("failed", 0), "the card stays, and no record of the refused try");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The limits of what waits: `PER_BOT` records of a bot, the bytes of a workspace — over them a new one is refused in words,
    /// and recorded nowhere.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_waits_is_bounded() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        for k in 0..PER_BOT { send_one(&app, CHAT, "one", &format!("l-{k}")).await.unwrap(); }
        assert_eq!(refused(send_one(&app, CHAT, "one too many", "l-x").await), (409, format!("the bot “Pilot” already has {PER_BOT} messages waiting for delivery — the new one was not recorded: wait until they go, or remove the extra ones")));
        app.store.inbox_exec("DELETE FROM bot_inbox", &[]).unwrap();
        let picture = |k: usize| json!([{ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "A".repeat(7 * 1024 * 1024 + k) } }]);
        for k in 0..4 { let _ = send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": picture(k), "request_id": format!("p-{k}") }))).await.unwrap(); }
        assert_eq!(refused(send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": picture(9), "request_id": "p-9" }))).await), (409, "the messages to the bots of the workspace orbit-api waiting for delivery would take more than 32 MiB — the new one was not recorded".to_string()));
        assert_eq!(refused(send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": [{ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "A".repeat(CONTENT_MAX) } }], "request_id": "p-10" }))).await), (400, "the message is over 8 MiB".to_string()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A scheduled message (scheduled.rs): one to a conversation of a bot becomes a record of the inbox when it is due — the
    /// scheduled message says so and names it, and it goes as any record (the workspace stopped: it waits); one to an ordinary
    /// conversation goes as before, by the core's prompt. A deleted bot's records go with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_scheduled_message_to_a_bots_conversation_becomes_a_record() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let at = chrono::Utc::now().timestamp() - 1;
        let msg = |id: &str, session: &str| crate::scheduled::Scheduled { id: id.into(), project: WS.into(), session: session.into(), content: "good morning".into(), at, status: "pending".into(), created_at: at - 60, sent_at: None, note: None, error: None, inbox: None };
        app.store.put_scheduled(&msg("sm_bot", THREAD)).unwrap();
        app.store.put_scheduled(&msg("sm_own", OWN)).unwrap();
        crate::scheduled::dispatch(&app).await;
        let all = app.store.scheduled(None, None, false).unwrap();
        let mine = all.iter().find(|m| m.id == "sm_bot").unwrap();
        let n = mine.inbox.unwrap();
        assert_eq!((mine.status.as_str(), mine.note.clone()), ("sent", Some(format!("in the host's inbox: no. {n}"))));
        let e = record_of(&app, n);
        assert_eq!((e.kind.as_str(), e.chat.as_str(), e.state.as_str(), e.scheduled.as_deref(), e.request_id.as_deref()), ("scheduled", THREAD, "waiting", Some("sm_bot"), Some("sm:sm_bot")));
        assert_eq!(app.store.scheduled(None, None, false).unwrap().iter().find(|m| m.id == "sm_own").unwrap().status, "sent", "an ordinary conversation: as before");
        assert!(core.ops().iter().any(|o| o == &format!("POST /projects/{WS}/sessions/{OWN}/prompt")) && core.delivered().is_empty());
        // it runs: delivered as any record — as a scheduled one
        stop(&app, &core, false);
        pass(&app, now_ms()).await;
        assert_eq!((record_of(&app, n).state.as_str(), core.delivered()[0]["kind"].as_str()), ("queued", Some("scheduled")));
        // the bot is deleted: its records go
        forget(&app, BOT);
        assert!(one(&app, n).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub takes in a frame that differs from the one before only in `inbox_v` — the adapter's counter of what became of
    /// the messages of the inbox —, and the pump asks the states of that workspace then; the same count again asks nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_frame_with_a_new_count_of_the_inbox_has_the_states_asked() {
        let (app, _core, dir) = rig().await;
        let frame_of = |inbox_v: u64| json!({ "kind": "snapshot", "sessions": [{ "id": CHAT, "status": "idle" }], "ptys": [], "engines_v": 3, "items_v": 7, "inbox_v": inbox_v }).to_string();
        let mut last = None;
        let wanted = |app: &App| app.bots.inbox.wanted.lock().unwrap().drain().collect::<Vec<_>>();
        crate::hub::take_in(&app, WS, &frame_of(1), &mut last);
        assert_eq!(wanted(&app), [WS.to_string()]);
        crate::hub::take_in(&app, WS, &frame_of(1), &mut last);
        assert!(wanted(&app).is_empty());
        crate::hub::take_in(&app, WS, &frame_of(2), &mut last);
        assert_eq!(wanted(&app), [WS.to_string()], "a frame new in this count alone is taken in");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An item of the copy with a question (`asking`), the copy read, and the adapter's answer to an answer that takes it.
    async fn asked_and_answered(app: &Arc<App>, core: &Core) {
        *core.list.lock().unwrap() = Some(json!({ "v": 5, "items": [asking()], "closed": [], "next_wake_at": null }));
        copied(app).await;
        let mut done = asking();
        done["status"] = json!("working"); done["ask"] = Value::Null; done["version"] = json!(5);
        *core.answer.lock().unwrap() = Some((200, json!({ "item": done, "changed": true, "epoch": null })));
    }

    /// The records of one conversation go in the order of their numbers. (a) The earlier one, written while the workspace was
    /// stopped, is held a minute for the bot's settings once it runs; the owner writes again meanwhile — the later one is not
    /// tried within the request: it waits behind the earlier one (`behind`), and the pump takes them in their order. (b) The
    /// earlier one's try did not go (the adapter did not answer for a moment) and waits for its pause; the later one, a second
    /// after, waits behind it. (c) An answer to the item of that conversation and a scheduled message take their places in its
    /// line; another conversation of the bot goes as it would.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_records_of_one_conversation_go_in_the_order_of_their_numbers() {
        let (app, core, dir) = rig().await;
        let texts = |core: &Core, from: usize| -> Vec<String> { core.delivered()[from..].iter().map(|d| d["content"][0]["text"].as_str().unwrap_or("").to_string()).collect() };
        // (a)
        stop(&app, &core, true);
        let a = n_of(&send_one(&app, CHAT, "delete the branch feature", "o-1").await.unwrap());
        stop(&app, &core, false);
        app.store.put_kv("bots_stale", &json!([{ "id": BOT }])).unwrap();
        let t = now_ms();
        pass(&app, t).await;
        assert_eq!((record_of(&app, a).state.as_str(), record_of(&app, a).why.as_deref()), ("waiting", Some("settings")));
        app.store.put_kv("bots_stale", &json!([])).unwrap();
        let b = send_one(&app, CHAT, "stop, do not delete the branch", "o-2").await.unwrap();
        assert_eq!((b["state"].as_str(), b["why"].as_str(), b["tries"].as_i64()), (Some("waiting"), Some("behind"), Some(0)), "not tried within the request");
        pass(&app, t + 30_000).await;
        assert!(core.delivered().is_empty(), "the earlier one is not due, and the later one waits behind it");
        pass(&app, t + 60_000).await;
        assert_eq!((record_of(&app, a).state.as_str(), record_of(&app, n_of(&b)).state.as_str()), ("queued", "queued"));
        assert_eq!(texts(&core, 0), ["delete the branch feature", "stop, do not delete the branch"], "in the order the owner wrote them");
        // (b) (the workspace has run for long: the adapter's silence is a try)
        long_running(&app);
        *core.health.lock().unwrap() = None;
        let c = send_one(&app, THREAD, "assemble the release", "o-3").await.unwrap();
        assert_eq!((c["state"].as_str(), c["why"].as_str(), c["tries"].as_i64()), (Some("waiting"), Some("retry"), Some(1)));
        core.level(3, Some(1));
        let d = send_one(&app, THREAD, "no, do not assemble the release yet", "o-4").await.unwrap();
        assert_eq!((d["state"].as_str(), d["why"].as_str()), (Some("waiting"), Some("behind")));
        pass(&app, now_ms() + 5_000).await;
        assert_eq!(texts(&core, 2), ["assemble the release", "no, do not assemble the release yet"]);
        // (c) (the engine has had what went before)
        app.store.inbox_exec("UPDATE bot_inbox SET state = 'delivered', done_at = 1", &[]).unwrap();
        asked_and_answered(&app, &core).await;
        stop(&app, &core, true);
        let m = n_of(&send_one(&app, CHAT, "this first", "o-5").await.unwrap());
        let ans = answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "o-6" })).await.unwrap();
        let at = chrono::Utc::now().timestamp() - 1;
        app.store.put_scheduled(&crate::scheduled::Scheduled { id: "sm_o7".into(), project: WS.into(), session: CHAT.into(), content: "then this".into(), at, status: "pending".into(), created_at: at - 60, sent_at: None, note: None, error: None, inbox: None }).unwrap();
        crate::scheduled::dispatch(&app).await;
        stop(&app, &core, false);
        assert_eq!(send_one(&app, THREAD, "and this is for another chat", "o-8").await.unwrap()["state"].as_str(), Some("queued"), "another conversation is not held by them");
        let from = core.ops().len();
        pass(&app, now_ms()).await;
        let posts: Vec<String> = core.ops()[from..].iter().filter(|o| o.starts_with("POST")).cloned().collect();
        assert_eq!(posts, [format!("POST /projects/{WS}/bots/{BOT}/inbox"), format!("POST /projects/{WS}/bots/{BOT}/items/3/answer"), format!("POST /projects/{WS}/bots/{BOT}/inbox")]);
        assert_eq!(texts(&core, 5), ["this first", "then this"]);
        assert_eq!((record_of(&app, m).state.as_str(), record_of(&app, n_of(&ans["inbox"])).state.as_str()), ("queued", "delivered"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The try within the owner's own request is the request's: the record it makes is claimed from the start (`delivering`),
    /// and no pass of the pump takes it — a refusal by meaning of that try is the owner's 409, always, and an answer whose
    /// route holds the bot's lock is the route's to deliver: the pump does not wait for the lock with it. With the pump's own
    /// loop running, every one of many requests gets its 409.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_pump_never_takes_the_try_of_the_owners_request() {
        let (app, core, dir) = rig().await;
        let b = bots::one(&app, BOT).unwrap();
        let refusal = || json!({ "error": "agentd: 409 — the chat c0000000 is not open with the bot — nothing was changed" });
        // the record the request makes is claimed: a pass between it and its try finds nothing to take
        let (content, size) = content_of(Some(&json!("x"))).unwrap();
        let (e, _) = record(&app, &b, CHAT, "message", json!({ "content": content }), Some("w-1".into()), size, None, None, now_ms(), true).unwrap();
        pass(&app, now_ms()).await;
        assert_eq!((core.delivered().len(), record_of(&app, e.n).state.as_str()), (0, "delivering"), "the pump did not take it");
        core.inbox.lock().unwrap().push_back((409, refusal()));
        let (_, refused_now, _) = try_now(&app, e.clone(), true, false).await;
        assert_eq!(refused_now.map(|r| r.0.as_u16()), Some(409));
        assert!(one(&app, e.n).is_none(), "no record");
        // the answer: the route holds the bot's lock; its record is claimed, and a pass has nothing of it to take — it does not
        // wait for the lock
        asked_and_answered(&app, &core).await;
        let lock = app.bots.of(BOT);
        let guard = lock.lock().await;
        let sent = json!({ "ask": 9, "option": 1, "request_id": "w-2" });
        let (e, _) = record(&app, &b, CHAT, "answer", json!({ "item": 3, "sent": sent, "label": "US" }), Some("w-2".into()), 64, None, None, now_ms(), true).unwrap();
        assert_eq!(e.state, "delivering");
        tokio::time::timeout(Duration::from_secs(5), pass(&app, now_ms())).await.expect("the pass waits for no lock: it has nothing to take");
        let (after, refused_now, took) = try_now(&app, e, true, true).await;
        drop(guard);
        assert!(refused_now.is_none() && took.is_some());
        assert_eq!((after.state.as_str(), core.bodies(&format!("/projects/{WS}/bots/{BOT}/items/3/answer")).len()), ("delivered", 1), "delivered once, by the request");
        // the pump's own loop running: each refusal by meaning of a first try is the owner's 409
        start(app.clone());
        for k in 0..60 {
            core.inbox.lock().unwrap().clear();
            core.inbox.lock().unwrap().push_back((409, refusal()));
            assert_eq!(refused(send_one(&app, CHAT, "x", &format!("race-{k}")).await).0, 409, "request {k}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(rows(&app, "kind = 'message'", &[]).is_empty(), "no card of them");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An answer recorded and not delivered within the owner's request while the workspace runs: 503 in words — the app of
    /// before shows them with "Retry" —, the item as the copy has it, its question on it, and the record; the copy is not
    /// touched. The same request again is the same record; once the pump has delivered it, the same request is the answer of
    /// before (200). A second answer to the question while the first waits in the inbox is refused in words and recorded
    /// nowhere.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_not_delivered_while_the_workspace_runs_is_a_503_with_the_item_as_it_is() {
        let (app, core, dir) = rig().await;
        asked_and_answered(&app, &core).await;
        *core.answer.lock().unwrap() = Some((502, json!({ "error": "agentd does not answer: error sending request: operation timed out" })));
        let (code, v) = said(answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "x-1" })).await);
        assert_eq!((code, v["error"].as_str(), v["item"]["ask"]["id"].as_u64(), v["item"]["status"].as_str(), v["inbox"]["state"].as_str(), v["inbox"]["why"].as_str()), (503, Some(RECORDED.now()), Some(9), Some("needs_owner"), Some("waiting"), Some("retry")));
        assert!(v.get("waits_for").is_none() && v.get("changed").is_none(), "{v}");
        assert_eq!(crate::botitems::copied_item(&app, BOT, 3)["ask"]["id"], 9, "the copy is not ahead of the adapter");
        let n = v["inbox"]["n"].as_i64().unwrap();
        // "Retry" of the app of before: the same request — the same record
        let (code, v) = said(answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "x-1" })).await);
        assert_eq!((code, v["inbox"]["n"].as_i64()), (503, Some(n)));
        // another answer to the same question meanwhile: refused in words, nothing recorded
        assert_eq!(refused(answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "x-2" })).await), (409, "the answer “US” to this question is already recorded — it goes to the bot by itself; the second answer was not recorded".to_string()));
        assert!(by_rid(&app, BOT, "x-2").is_none());
        // the pump delivers it; the same request again is the answer of before
        asked_and_answered(&app, &core).await;
        pass(&app, now_ms() + 5_000).await;
        assert_eq!(record_of(&app, n).state, "delivered");
        let v = answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "x-1" })).await.unwrap();
        assert_eq!((v["item"]["status"].as_str(), v["inbox"]["n"].as_i64(), v["inbox"]["state"].as_str()), (Some("working"), Some(n), Some("delivered")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A base of the service put back from its copy — a backup, a snapshot of the dataset rolled back — gives no number again
    /// : every start of the service raises the counter to the moment of the start, ahead of every number given before, the
    /// ones given after the copy among them.
    #[test]
    fn a_base_put_back_from_its_copy_gives_no_number_again() {
        let base = std::env::temp_dir().join(format!("agents-inbox-copy-{}", uuid::Uuid::new_v4()));
        let (live, copy) = (base.join("live"), base.join("copy"));
        std::fs::create_dir_all(&copy).unwrap();
        let s1 = crate::store::Store::open(&live).unwrap();
        let first = s1.inbox_insert(&bare(Some("r-1"), 1)).unwrap().unwrap();
        s1.inbox_exec(&format!("VACUUM INTO '{}'", copy.join("agents.db").display()), &[]).unwrap();
        // after the copy: a record the adapter has had (its ledger keeps the number 30 days)
        let second = s1.inbox_insert(&bare(Some("r-2"), 2)).unwrap().unwrap();
        assert_eq!(second, first + 1);
        drop(s1);
        // (later than all of that by the clock: under WSL it goes back by some seconds now and then)
        while now_ms() <= second { std::thread::sleep(Duration::from_millis(5)); }
        // the base put back from the copy, the service started on it
        let start = now_ms();
        let s2 = crate::store::Store::open(&copy).unwrap();
        let third = s2.inbox_insert(&bare(Some("r-3"), 3)).unwrap().unwrap();
        assert!(third > second && third > start, "a new number ahead of all given before: {first} {second} {third} (start {start})");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A workspace that calls every number taken — a hostile adapter: the answer is its word alone — does not make the host
    /// record the conversation anew without end: each record anew counts as a try of the message, and at `TRIES` the message
    /// is "not delivered" like any other whose tries are over. (A number really taken is recorded anew once and goes: the
    /// test below.)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_workspace_that_calls_every_number_taken_ends_in_not_delivered() {
        let (app, core, dir) = rig().await;
        let taken = |n: i64| (409, json!({ "error": format!("agentd: 409 — number {n} is taken by another message — nothing was changed") }));
        stop(&app, &core, true);
        let first = n_of(&send_one(&app, CHAT, "one thing", "t-1").await.unwrap());
        stop(&app, &core, false);
        let waiting = |app: &Arc<App>| rows(app, "state = 'waiting' ORDER BY n", &[]);
        let mut passes = 0;
        while let Some(head) = waiting(&app).first().map(|e| e.n) {
            passes += 1;
            assert!(passes <= 2 * TRIES, "the records are written anew without end: {:?}", rows(&app, "1 ORDER BY n", &[]).iter().map(|e| (e.n, e.state.clone(), e.tries)).collect::<Vec<_>>());
            core.inbox.lock().unwrap().push_back(taken(head));
            pass(&app, now_ms()).await;
        }
        let all = rows(&app, "1 ORDER BY n", &[]);
        let last = all.last().unwrap();
        assert_eq!((last.state.as_str(), last.why.as_deref(), last.tries, last.request_id.as_deref()), ("failed", Some("tries"), TRIES, Some("t-1")), "{:?}", all.iter().map(|e| (e.n, e.state.clone(), e.why.clone(), e.tries)).collect::<Vec<_>>());
        assert_eq!((all.len() as i64, all[0].n), (TRIES, first), "one record a try, and no more");
        assert!(all[..all.len() - 1].iter().all(|e| e.state == "removed" && e.why.as_deref() == Some("renumbered")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A number the adapter knows with another message (a base put back from a copy older than the one the counter was raised
    /// past, a ledger carried over: agentd botinbox.rs — 409 "the number is taken by another message"): the record is recorded
    /// anew under a new number, with the same request_id and body, and so is every later record of its conversation that waits, in
    /// their order; the old ones close (`removed`, `renumbered`). The message reaches the bot once. Within the owner's request the
    /// new one is tried in its place, and the answer is the new record.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_number_the_adapter_knows_with_another_message_is_recorded_anew() {
        let (app, core, dir) = rig().await;
        let taken = |n: i64| (409, json!({ "error": format!("agentd: 409 — number {n} is taken by another message — nothing was changed") }));
        stop(&app, &core, true);
        let a = n_of(&send_one(&app, CHAT, "first", "b-1").await.unwrap());
        let b = n_of(&send_one(&app, CHAT, "second", "b-2").await.unwrap());
        stop(&app, &core, false);
        core.inbox.lock().unwrap().push_back(taken(a));
        pass(&app, now_ms()).await;
        let (ea, eb) = (record_of(&app, a), record_of(&app, b));
        assert_eq!((ea.state.as_str(), ea.why.as_deref(), ea.request_id, eb.state.as_str(), eb.why.as_deref()), ("removed", Some("renumbered"), None, "removed", Some("renumbered")));
        let anew = rows(&app, "retry_of IN (?1, ?2) ORDER BY n", &[&a, &b]);
        assert_eq!(anew.iter().map(|e| (e.retry_of, e.request_id.clone(), e.state.clone(), e.created_at == ea.created_at)).collect::<Vec<_>>(), [(Some(a), Some("b-1".to_string()), "waiting".to_string(), true), (Some(b), Some("b-2".to_string()), "waiting".to_string(), false)]);
        assert!(anew[0].n > b, "new numbers");
        pass(&app, now_ms()).await;
        let went: Vec<(i64, Value)> = core.delivered().iter().map(|d| (d["n"].as_i64().unwrap(), d["content"][0]["text"].clone())).collect();
        assert_eq!(went, [(a, json!("first")), (anew[0].n, json!("first")), (anew[1].n, json!("second"))], "the first went nowhere: the adapter refused it; then in their order");
        assert_eq!((record_of(&app, anew[0].n).state.as_str(), record_of(&app, anew[1].n).state.as_str()), ("queued", "queued"));
        // the owner's request: recorded anew within it, and its answer is the new record
        let next = rows(&app, "1 ORDER BY n DESC LIMIT 1", &[])[0].n + 1;
        core.inbox.lock().unwrap().push_back(taken(next));
        let v = send_one(&app, CHAT, "third", "b-3").await.unwrap();
        assert_eq!((v["state"].as_str(), v["retry_of"].as_i64(), v["request_id"].as_str()), (Some("queued"), Some(next), Some("b-3")));
        assert_eq!(by_rid(&app, BOT, "b-3").map(|e| e.n), v["n"].as_i64());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A try cut off where nothing confirmed it: `revive` does not call the message "the adapter has it" — it waits (`ask`,
    /// under its day: a stopped workspace is never asked, and a day later it is "not delivered"), and once the workspace runs
    /// the adapter is asked by its number before it goes again: it has it — `queued`; it does not know it — it goes in that same
    /// try. What the adapter has and says nothing of for a week is "not delivered", it may have reached the bot — while its word
    /// that it still has it keeps it. "Remove" takes what the adapter has out of the inbox while the workspace does not run,
    /// with words. The records of a workspace the core no longer knows are "not delivered", `gone`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_nothing_confirmed_is_asked_of_the_adapter_and_has_a_term() {
        let (app, core, dir) = rig().await;
        let cut = |app: &App, n: i64| { app.store.inbox_exec("UPDATE bot_inbox SET state = 'delivering' WHERE n = ?1", &[&n]).unwrap(); };
        let st = |app: &App, n: i64| { let e = record_of(app, n); (e.state, e.why) };
        stop(&app, &core, true);
        let a = n_of(&send_one(&app, CHAT, "one", "q-1").await.unwrap());
        let b = n_of(&send_one(&app, THREAD, "two", "q-2").await.unwrap());
        for n in [a, b] { cut(&app, n); }
        revive(&app, now_ms(), true);
        assert_eq!((st(&app, a), st(&app, b)), (("waiting".into(), Some("ask".into())), ("waiting".into(), Some("ask".into()))));
        assert_eq!(listed(&app, false).await["counts"], json!({ "waiting": 2, "queued": 0, "failed": 0 }));
        assert_eq!(act(State(app.clone()), Path((BOT.to_string(), b.to_string(), "dismiss".to_string()))).await.map(|Json(v)| v).unwrap()["why"], "dismissed", "“Remove” it");
        pass(&app, now_ms() + DAY_MS).await;
        assert_eq!(st(&app, a), ("failed".into(), Some("expired".into())), "under its day");
        assert!(core.ops().is_empty(), "nothing asked of the stopped workspace: {:?}", core.ops());
        // it runs: asked first — the adapter has one (queued), does not know the other (it goes)
        let c = n_of(&send_one(&app, CHAT, "three", "q-3").await.unwrap());
        let d = n_of(&send_one(&app, THREAD, "four", "q-4").await.unwrap());
        for n in [c, d] { cut(&app, n); }
        revive(&app, now_ms(), true);
        stop(&app, &core, false);
        *core.states.lock().unwrap() = json!({ "states": [{ "n": c, "state": "queued" }] });
        let t = now_ms();
        pass(&app, t).await;
        assert_eq!((st(&app, c), st(&app, d)), (("queued".into(), None), ("queued".into(), None)));
        assert_eq!(core.delivered().iter().map(|x| x["n"].as_i64().unwrap()).collect::<Vec<_>>(), [d], "only what it did not know went");
        assert!(record_of(&app, c).heard_at.is_some_and(|h| h >= t));
        // its word that it still has them keeps them, a week and more
        *core.states.lock().unwrap() = json!({ "states": [{ "n": c, "state": "queued" }, { "n": d, "state": "queued" }] });
        pass(&app, t + 6 * DAY_MS).await;
        pass(&app, t + 8 * DAY_MS).await;
        assert_eq!((st(&app, c).0.as_str(), st(&app, d).0.as_str()), ("queued", "queued"));
        // a week of silence — the workspace stopped all that time —: "not delivered", it may have reached the bot
        stop(&app, &core, true);
        pass(&app, t + 14 * DAY_MS).await;
        assert_eq!(st(&app, c).0, "queued", "a week from its last word");
        pass(&app, t + 15 * DAY_MS + 1).await;
        for n in [c, d] {
            let e = record_of(&app, n);
            assert_eq!((e.state.as_str(), e.why.as_deref(), e.error.as_deref()), ("failed", Some("unknown"), Some(SILENT.now())));
        }
        // "Remove" of what the adapter has: while the workspace does not run, out of the inbox, with words; while it runs — in
        // the conversation itself
        let d = n_of(&send_one(&app, THREAD, "six", "q-6").await.unwrap());
        app.store.inbox_exec("UPDATE bot_inbox SET state = 'queued', why = NULL, heard_at = ?1 WHERE n = ?2", &[&now_ms(), &d]).unwrap();
        stop(&app, &core, false);
        assert_eq!(refused(act(State(app.clone()), Path((BOT.to_string(), d.to_string(), "dismiss".to_string()))).await).0, 409);
        stop(&app, &core, true);
        let v = act(State(app.clone()), Path((BOT.to_string(), d.to_string(), "dismiss".to_string()))).await.map(|Json(v)| v).unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["error"].as_str()), (Some("removed"), Some("dismissed"), Some(QUEUED_OUT.now())));
        // a workspace the core no longer knows: what waits there is "not delivered"
        let f = n_of(&send_one(&app, CHAT, "five", "q-5").await.unwrap());
        app.hub.set_projects(vec![]);
        core.gone.store(true, Ordering::Relaxed);
        pass(&app, now_ms()).await;
        let e = record_of(&app, f);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.error.as_deref()), ("failed", Some("gone"), Some("the workspace orbit-api is gone — the message was not delivered")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The end of the tries of a delivery that may have reached the adapter — its answer did not come back, or came as a 5xx —
    /// asks the adapter by the number first: it has it — its word (here `taken`: delivered, and no card to send it a second
    /// time); it does not know it — "not delivered" with the last words. So does a day: a record with such a try is asked
    /// before it expires.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_end_of_the_tries_asks_the_adapter_first() {
        let (app, core, dir) = rig().await;
        let timed_out = || (502, json!({ "error": "agentd does not answer: error sending request: operation timed out" }));
        let tries = |app: &Arc<App>, core: &Core| { let (app, core) = (app.clone(), core.inbox.lock().unwrap().len()); async move { let _ = core; let mut at = now_ms(); for pause in [5i64, 30, 120, 600] { at += pause * 1000; pass(&app, at).await; } at } };
        for _ in 0..5 { core.inbox.lock().unwrap().push_back(timed_out()); }
        let n = n_of(&send_one(&app, CHAT, "run the migration", "m-1").await.unwrap());
        let at = tries(&app, &core).await;
        let e = record_of(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries), ("waiting", Some("ask"), 5), "the fifth: asked before anything");
        *core.states.lock().unwrap() = json!({ "states": [{ "n": n, "state": "taken" }], "v": 3 });
        pass(&app, at).await;
        assert!(core.ops().contains(&format!("GET /projects/{WS}/bots/{BOT}/inbox?n={n}")));
        assert_eq!(record_of(&app, n).state, "delivered", "its engine has it: no card, nothing to send twice");
        assert_eq!(core.delivered().len(), 5);
        // it does not know it: "not delivered", with the last words
        for _ in 0..5 { core.inbox.lock().unwrap().push_back(timed_out()); }
        let m = n_of(&send_one(&app, CHAT, "and more", "m-2").await.unwrap());
        *core.states.lock().unwrap() = json!({ "states": [], "v": 4 });
        let at = tries(&app, &core).await;
        pass(&app, at).await;
        let e = record_of(&app, m);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("failed", Some("tries"), 5, Some("agentd does not answer: error sending request: operation timed out")));
        // a day: a record whose try may have reached the adapter is asked before it expires
        core.inbox.lock().unwrap().push_back(timed_out());
        let k = n_of(&send_one(&app, THREAD, "last", "m-3").await.unwrap());
        app.store.inbox_exec("UPDATE bot_inbox SET created_at = ?1 WHERE n = ?2", &[&(now_ms() - DAY_MS), &k]).unwrap();
        *core.states.lock().unwrap() = json!({ "states": [{ "n": k, "state": "queued" }], "v": 5 });
        pass(&app, now_ms()).await;
        assert_eq!(record_of(&app, k).state, "queued", "the adapter has it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same answer sent again (its request did not come back) to a record that waits untried — the workspace was stopped
    /// when it was recorded, and runs now — is tried within the request, as the first one is: a refusal by meaning is the
    /// owner's 409, and the record goes; delivered — the answer of before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_same_answer_again_to_a_record_that_waits_untried_is_tried_within_the_request() {
        let (app, core, dir) = rig().await;
        asked_and_answered(&app, &core).await;
        stop(&app, &core, true);
        assert_eq!(answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "k-1" })).await.unwrap()["inbox"]["why"], "stopped");
        stop(&app, &core, false);
        *core.answer.lock().unwrap() = Some((409, json!({ "error": "agentd: 409 — no. 3 no longer has this question — nothing was changed" })));
        assert_eq!(refused(answer_one(&app, json!({ "ask": 9, "option": 0, "request_id": "k-1" })).await), (409, "no. 3 no longer has this question — nothing was changed".to_string()));
        assert!(by_rid(&app, BOT, "k-1").is_none(), "no record, no card");
        // delivered within the request
        asked_and_answered(&app, &core).await;
        stop(&app, &core, true);
        answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "k-2" })).await.unwrap();
        stop(&app, &core, false);
        let v = answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "k-2" })).await.unwrap();
        assert_eq!((v["item"]["status"].as_str(), v["inbox"]["state"].as_str(), v.get("waits_for")), (Some("working"), Some("delivered"), None));
        assert_eq!(core.bodies(&format!("/projects/{WS}/bots/{BOT}/items/3/answer")).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The bodies of the records — pictures are megabytes — are read only to deliver them: a pass of the pump that asks the
    /// states of what the adapter has, the bot's list, "Inbox" and its questions read none of them — what a record shows is
    /// kept with it (`preview`). A closed record keeps no body; "not delivered" of a bot is bounded in bytes as in number —
    /// the oldest go. Frames wake the pump at most once a beat.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_bodies_are_read_only_to_deliver_them() {
        let (app, core, dir) = rig().await;
        let read = |app: &App| app.store.inbox_bodies.load(Ordering::Relaxed);
        stop(&app, &core, true);
        let picture = |k: usize| json!([{ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "A".repeat(256 * 1024 + k) } }, { "type": "text", "text": format!("screenshot {k}") }]);
        let mut ns = Vec::new();
        for k in 0..4 { let Json(v) = send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": picture(k), "request_id": format!("big-{k}") }))).await.unwrap(); ns.push(n_of(&v)); }
        app.store.inbox_exec("UPDATE bot_inbox SET state = 'queued', why = NULL", &[]).unwrap();
        stop(&app, &core, false);
        // the adapter says they wait in their queue (a pause of the limit, a conversation in the terminal)
        *core.states.lock().unwrap() = json!({ "states": ns.iter().map(|n| json!({ "n": n, "state": "queued" })).collect::<Vec<_>>(), "v": 1 });
        let before = read(&app);
        frame(&app, WS, Some(77));
        pass(&app, now_ms()).await;
        let l = listed(&app, false).await;
        let all = listed(&app, true).await;
        let inbox = crate::api::inbox_from(&app, &[json!({ "name": WS, "status": "running" })], &json!({})).await;
        let _ = unanswered(&app, vec![json!({ "bot": BOT, "n": 3, "ask": { "id": 9 } })]);
        assert_eq!(read(&app), before, "no body read");
        assert!(core.ops().iter().any(|o| o.starts_with(&format!("GET /projects/{WS}/bots/{BOT}/inbox?n="))), "the states were asked");
        assert_eq!((l["counts"]["queued"].as_i64(), l["entries"][0]["text"].as_str(), l["entries"][0]["images"].as_i64(), all["entries"].as_array().map(|a| a.len())), (Some(4), Some("screenshot 0"), Some(1), Some(4)));
        assert!(inbox["undelivered"].as_array().unwrap().is_empty());
        // closed, a record keeps no body; what it shows stays
        *core.states.lock().unwrap() = json!({ "states": ns.iter().enumerate().map(|(k, n)| json!({ "n": n, "state": if k == 0 { "taken" } else { "queued" } })).collect::<Vec<_>>(), "v": 2 });
        frame(&app, WS, Some(78));
        pass(&app, now_ms() + 11_000).await;
        assert_eq!(record_of(&app, ns[0]).state, "delivered");
        assert_eq!(app.store.inbox_body(ns[0]).unwrap(), None, "no body kept");
        assert_eq!(public(&record_of(&app, ns[0]))["text"], "screenshot 0");
        assert!(app.store.inbox_body(ns[1]).unwrap().is_some(), "what waits keeps its body");
        // "not delivered" of a bot, by bytes: the oldest go past 32 MiB
        let big = |at: i64| { let mut e = bare(None, at); e.size = 12 * 1024 * 1024; e.state = "failed".into(); e };
        let cards: Vec<i64> = (0..4).map(|k| app.store.inbox_insert(&big(k)).unwrap().unwrap()).collect();
        let mut last = record_of(&app, cards[3]);
        save(&app, &mut last, "failed", now_ms());
        let st: Vec<(String, Option<String>)> = cards.iter().map(|n| { let e = record_of(&app, *n); (e.state, e.why) }).collect();
        assert_eq!(st, [("removed".into(), Some("crowded".into())), ("removed".into(), Some("crowded".into())), ("failed".into(), None), ("failed".into(), None)]);
        // frames wake the pump at most once a beat
        let t = now_ms() + 60_000;
        assert_eq!((frame_wakes(&app, t), frame_wakes(&app, t + 1_000), frame_wakes(&app, t + TICK.as_millis() as i64)), (true, false, true));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same request_id twice at once — the app sends again after its connection broke while the first request still runs
    /// : one record, and both requests get it; one delivery.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_same_request_twice_at_once_is_one_record() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let (x, y) = tokio::join!(send_one(&app, CHAT, "one", "same-1"), send_one(&app, CHAT, "one", "same-1"));
        let (x, y) = (x.unwrap(), y.unwrap());
        assert_eq!((n_of(&x), x["state"].as_str()), (n_of(&y), Some("waiting")));
        assert_eq!(rows(&app, "1", &[]).len(), 1);
        stop(&app, &core, false);
        let (x, y) = tokio::join!(send_one(&app, THREAD, "two", "same-2"), send_one(&app, THREAD, "two", "same-2"));
        let (x, y) = (x.unwrap(), y.unwrap());
        assert_eq!(n_of(&x), n_of(&y));
        assert_eq!(core.delivered().iter().filter(|d| d["content"][0]["text"] == "two").count(), 1, "one delivery");
        // and the answer, the same way
        asked_and_answered(&app, &core).await;
        let (x, y) = tokio::join!(answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "same-3" })), answer_one(&app, json!({ "ask": 9, "option": 1, "request_id": "same-3" })));
        let n = |r: &Result<Value, Said>| match r { Ok(v) => v["inbox"]["n"].as_i64(), Err(Said(_, v)) => v["inbox"]["n"].as_i64() };
        assert!(n(&x).is_some() && n(&x) == n(&y), "{x:?} {y:?}");
        assert_eq!(rows(&app, "request_id = 'same-3'", &[]).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Readiness: an adapter that does not answer in the first ten minutes after its workspace went running, or while the hub has
    /// no subscription to it, is starting — the record waits (`starting`) and spends no try; after that it is a try. The bots'
    /// settings being written hold the bots of the workspace they are written in, not every bot of every workspace.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adapter_that_does_not_answer_yet_is_starting() {
        let (app, core, dir) = rig().await;
        stop(&app, &core, true);
        let t = now_ms();
        pass(&app, t).await;
        stop(&app, &core, false);
        pass(&app, t + 1_000).await;
        // it went running at t + 1 s: the adapter is not up yet
        *core.health.lock().unwrap() = None;
        let v = send_one(&app, CHAT, "good morning", "s-1").await.unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["tries"].as_i64()), (Some("waiting"), Some("starting"), Some(0)));
        let n = n_of(&v);
        pass(&app, t + 5 * 60_000).await;
        assert_eq!((record_of(&app, n).why.as_deref(), record_of(&app, n).tries), (Some("starting"), 0));
        pass(&app, t + 11 * 60_000).await;
        assert_eq!((record_of(&app, n).why.as_deref(), record_of(&app, n).tries), (Some("retry"), 1), "ten minutes after: a try");
        // the hub has no subscription to it (no snapshot taken in): starting, however long it has run
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "sessions": [], "ptys": [], "hub": false })]);
        pass(&app, t + 11 * 60_000 + 5_000).await;
        assert_eq!((record_of(&app, n).why.as_deref(), record_of(&app, n).tries), (Some("starting"), 1));
        // the settings written in another workspace hold nothing here; written here, they hold its bots
        stop(&app, &core, false);
        core.level(3, Some(1));
        *app.bots.refreshing_in.lock().unwrap() = HashSet::from(["other-ws".to_string()]);
        pass(&app, t + 12 * 60_000).await;
        assert_eq!(record_of(&app, n).state, "queued");
        *app.bots.refreshing_in.lock().unwrap() = HashSet::from([WS.to_string()]);
        let v = send_one(&app, CHAT, "more", "s-2").await.unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["tries"].as_i64()), (Some("waiting"), Some("settings"), Some(0)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The pump goes workspace by workspace side by side: one whose adapter takes its time holds neither the pass nor the
    /// others — the pass waits for it a short while only, its work goes on, and the passes after leave it be until it ends —;
    /// an answer whose bot's lock is held (its route at work) is put off a beat, no try spent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_slow_workspace_holds_no_other() {
        let (app, core, dir) = rig().await;
        const WS2: &str = "ws-two";
        const BOT2: &str = "c1b2c3d4e5f6";
        const CHAT2: &str = "c0000000-0000-4000-8000-0000000000c3";
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all.as_array_mut().unwrap().push(json!({ "id": BOT2, "workspace": WS2, "name": "Kite", "slug": "kite", "avatar": "face:pilot:blue", "chat_session": CHAT2, "threads": [] }));
        app.store.put_kv("bots", &all).unwrap();
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "sessions": [], "ptys": [], "hub": true }), json!({ "name": WS2, "status": "running", "sessions": [], "ptys": [], "hub": true })]);
        app.bots.inbox.since.lock().unwrap().insert(WS2.into(), 0);
        *app.bots.inbox.wait.lock().unwrap() = Some(Duration::from_millis(300));
        core.slow.lock().unwrap().insert(WS.into(), 2_000);
        let (content, size) = content_of(Some(&json!("slowly"))).unwrap();
        let (a, _) = record(&app, &bots::one(&app, BOT).unwrap(), CHAT, "message", json!({ "content": content }), Some("p-1".into()), size, None, None, now_ms(), false).unwrap();
        let (content, size) = content_of(Some(&json!("quickly"))).unwrap();
        let (b, _) = record(&app, &bots::one(&app, BOT2).unwrap(), CHAT2, "message", json!({ "content": content }), Some("p-2".into()), size, None, None, now_ms(), false).unwrap();
        let t0 = std::time::Instant::now();
        pass(&app, now_ms()).await;
        assert!(t0.elapsed() < Duration::from_millis(1_500), "the pass waited for the slow one: {:?}", t0.elapsed());
        assert_eq!((record_of(&app, a.n).state.as_str(), record_of(&app, b.n).state.as_str()), ("delivering", "queued"), "the other went");
        pass(&app, now_ms()).await;
        assert_eq!(core.delivered().len(), 1, "a pass leaves the workspace whose work is under way be");
        for _ in 0..400 { if record_of(&app, a.n).state == "queued" { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!(record_of(&app, a.n).state, "queued", "its work went on");
        // the bot's lock held (its route at work): the pump's answer is put off a beat, no try (its engine has had what went
        // before in its conversation)
        core.slow.lock().unwrap().clear();
        *core.states.lock().unwrap() = json!({ "states": [{ "n": a.n, "state": "taken" }] });
        asked_and_answered(&app, &core).await;
        let mutex = app.bots.of(BOT);
        let guard = mutex.lock().await;
        let sent = json!({ "ask": 9, "option": 1, "request_id": "p-3" });
        let (e, _) = record(&app, &bots::one(&app, BOT).unwrap(), CHAT, "answer", json!({ "item": 3, "sent": sent, "label": "US" }), Some("p-3".into()), 64, None, None, now_ms(), false).unwrap();
        let t = now_ms();
        tokio::time::timeout(Duration::from_secs(5), pass(&app, t)).await.expect("the pass does not wait for the bot's lock");
        let r = record_of(&app, e.n);
        assert_eq!((r.state.as_str(), r.tries, r.next_at), ("waiting", 0, t + TICK.as_millis() as i64));
        drop(guard);
        pass(&app, t + 2_000).await;
        assert_eq!(record_of(&app, e.n).state, "delivered");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The way of before of the inbox (an adapter without it) is the way of before of what came in: a scheduled message to a
    /// conversation without a process goes as scheduled ones went — resumed, then the prompt —, and to a busy one into its
    /// queue; a message goes as the app sent it — the conversation resumed and waited for, then the prompt. One try each:
    /// "delivered" (`legacy`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_way_of_before_is_the_way_its_entry_went_before() {
        let (app, core, dir) = rig().await;
        core.level(3, None);
        core.dead.store(true, Ordering::Relaxed);
        let posts = |core: &Core| -> Vec<String> { core.ops().into_iter().filter(|o| o.starts_with("POST")).collect() };
        let at = chrono::Utc::now().timestamp() - 1;
        let m = |id: &str| crate::scheduled::Scheduled { id: id.into(), project: WS.into(), session: CHAT.into(), content: "good morning".into(), at, status: "pending".into(), created_at: at - 60, sent_at: None, note: None, error: None, inbox: None };
        app.store.put_scheduled(&m("sm_old")).unwrap();
        crate::scheduled::dispatch(&app).await;
        pass(&app, now_ms()).await;
        let sm = app.store.scheduled(None, None, false).unwrap().into_iter().find(|m| m.id == "sm_old").unwrap();
        let e = record_of(&app, sm.inbox.unwrap());
        assert_eq!((e.state.as_str(), e.legacy), ("delivered", true));
        assert_eq!(posts(&core), [format!("POST /projects/{WS}/sessions"), format!("POST /projects/{WS}/sessions/{CHAT}/prompt")], "resumed, then the prompt");
        assert_eq!(core.bodies(&format!("/projects/{WS}/sessions")), [json!({ "resume": CHAT })]);
        // a busy conversation: into its queue
        core.busy.store(true, Ordering::Relaxed);
        app.store.put_scheduled(&m("sm_busy")).unwrap();
        crate::scheduled::dispatch(&app).await;
        pass(&app, now_ms()).await;
        assert_eq!(posts(&core).last().cloned(), Some(format!("POST /projects/{WS}/sessions/{CHAT}/queue")));
        core.busy.store(false, Ordering::Relaxed);
        // a message: as the app sent it — the conversation resumed and waited for, then the prompt
        core.dead.store(true, Ordering::Relaxed);
        let from = posts(&core).len();
        let v = send_one(&app, THREAD, "the old way", "w-1").await.unwrap();
        assert_eq!((v["state"].as_str(), v["legacy"].as_bool()), (Some("delivered"), Some(true)));
        assert_eq!(posts(&core)[from..], [format!("POST /projects/{WS}/sessions"), format!("POST /projects/{WS}/sessions/{THREAD}/prompt")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record remembers its message went to the bot's common chat ("Noticed" 5): "Retry" of it, the common chat started anew
    /// since, goes to the common chat the bot has now; one to a conversation opened next to it that is closed since is refused
    /// in words, and the card stays.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retry_of_a_message_to_the_common_chat_goes_to_the_common_chat_of_now() {
        let (app, core, dir) = rig().await;
        const ANEW: &str = "c0000000-0000-4000-8000-0000000000c7";
        stop(&app, &core, true);
        let a = send_one(&app, CHAT, "to the main chat", "k-1").await.unwrap();
        let b = n_of(&send_one(&app, THREAD, "to the chat beside it", "k-2").await.unwrap());
        assert_eq!((a["common"].as_bool(), record_of(&app, b).common), (Some(true), false));
        let a = n_of(&a);
        for n in [a, b] { app.store.inbox_exec("UPDATE bot_inbox SET state = 'failed', why = 'tries', done_at = 1 WHERE n = ?1", &[&n]).unwrap(); }
        // the common chat started anew, the conversation next to it closed
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["chat_session"] = json!(ANEW);
        all[0]["threads"] = json!([]);
        app.store.put_kv("bots", &all).unwrap();
        stop(&app, &core, false);
        let v = act(State(app.clone()), Path((BOT.to_string(), a.to_string(), "retry".to_string()))).await.map(|Json(v)| v).unwrap();
        assert_eq!((v["chat"].as_str(), v["state"].as_str(), v["retry_of"].as_i64()), (Some(ANEW), Some("queued"), Some(a)));
        assert_eq!(core.delivered().last().unwrap()["chat"], ANEW);
        assert_eq!(refused(act(State(app.clone()), Path((BOT.to_string(), b.to_string(), "retry".to_string()))).await), (409, "the bot no longer has the chat c0000000 open — the message cannot be sent again".to_string()));
        assert_eq!(record_of(&app, b).state, "failed", "the card stays");
        let _ = std::fs::remove_dir_all(dir);
    }
}
