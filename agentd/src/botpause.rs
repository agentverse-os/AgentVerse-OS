//! A bot's "Pause" and "Stop everything", and the owner's end of a wait.
//!
//! **The pause** is the host's ("Cut off" puts it too): the service keeps it in the bot's record and writes it into the bot's settings file — `paused: {by, at}`,
//! `by` — `owner` (the owner's "Pause") or `stop_all` ("Stop everything") —, and this adapter holds the bot by it (`hold`: the reason `Paused` of botlimit.rs
//! `held`). The bot starts no turn by itself: its workers' events, the wakes of its waits, the event before a compaction, the continuations after the limit (they
//! stay due), another bot's messages and the messages the owner scheduled (the host's inbox marks them: the item's `inbox.kind`, session.rs `marks_of`) wait in its
//! queues; the owner's own word goes — a message (a prompt, the inbox's `message`) and an answer to the bot's question (`passes`) —, and its note tells the bot it
//! is paused (`note_line`). No new worker starts (`start_refused`); one at work ends its turn, and then its queue waits too — a bot's message to it is queued
//! (`worker_message`). The pause lifted, what waited moves: a conversation of the bot is moved as a wake moves it (bots.rs `kick`), and what the hold of
//! botlimit.rs keeps due goes as at the reset of a limit (botlimit.rs `tick`). A wake queued meanwhile says the bot was paused when it was due (`wake_line`). The
//! adapter never lifts a pause itself.
//!
//! **The marker** — `pause.json` in the bot's home, `{v: 1, bot, by, at, stop?}` — is the adapter's own record of the pause it holds the bot by: so that it knows,
//! after a restart too, that a pause has been lifted and what waited is to move (`refresh`); and the stop of "Stop everything" (`stop: true`), put before anything
//! else and in force whatever the settings say until the service has written them since — it writes the pause into them right after the stop, under the bot's lock,
//! so a write of the settings through the files route is the service's word on the pause (`settings_written`). Written whole and renamed into place; read only as a
//! plain file within `FILE_MAX`: one that does not read is moved aside, and holds nothing.
//!
//! **"Stop everything"** (`stop_route`, through the core's `bots_op`): the pause first, in memory and on the disk — from that moment no message the pause holds is
//! taken out of a queue of the bot (session.rs `drain_now` looks at the pause again under the lock it takes the message under, `lets_go`), and its pause holds the
//! owner's word queued before it too (`passes`: by the moment of the word, session.rs `word_at`) —; then a worker's continuation after the limit is called off
//! (`cancel`; a conversation's stays due: the conversations are the bot itself, and go on once the pause is lifted), the workers stop, the turns of the bot's
//! conversations are interrupted, and every message that was on its way to an engine is waited for — the turn it began is interrupted too. The queues stay. The
//! feed and the diary say so.
//!
//! **The owner's end of a wait** (`end_route`; the "×" of a wake in a queue too, session.rs `queue_remove` → `wake_dropped`): the wait is over with the reason
//! `owner` (botwaits.rs `end_by`), its wake leaves the queue, and its id stays among the ones the queue has taken — the clock does not queue it again —; the bot
//! reads it on its item (`wait_over`) and in the note of its next turn (botitems.rs `note_text`).
use crate::botitems::Look;
use crate::botlimit::Called;
use crate::botmem::{self, Refusal, Whence};
use crate::bots::{self, Ctx, Settings};
use crate::session::{fmt_ts, marks_of, now_ms, Manager, Session, Status};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What `/health` says of this adapter's pause (main.rs `health`): 1 — the field `paused` of the settings held, "Stop
/// everything" (`POST /v1/bots/{id}/stop`) and the owner's end of a wait (`POST /v1/bots/{id}/waits/{wait}/end`); 2 — and
/// after its start it holds what its bots start by themselves until their settings are fresh (`waits_fresh`), which the
/// service says by `POST /v1/bots/fresh`. The service pauses a bot only where it is said, and says "fresh" only from 2.
pub const BOT_PAUSE: u32 = 2;
/// How long after its start (ms) the adapter holds what its bots start by themselves — what a pause would hold — until the
/// service has written their settings or said they are fresh: a pause put while the workspace was stopped reaches the
/// settings once the service sees the workspace run (agents bots.rs `on_subscribed`). Past it, the files are as they are —
/// a service of before says nothing of it.
pub const FRESH_WAIT_MS: u64 = 120_000;
/// Who put a pause: the owner's "Pause", "Stop everything".
pub const BY: [&str; 2] = ["owner", "stop_all"];
const FILE: &str = "pause.json";
const FILE_MAX: u64 = 4096;
/// A number the host may count with: an id of a wait, a moment.
const NUMBER_MAX: u64 = (1 << 53) - 1;
/// How long "Stop everything" waits for a turn's interrupt to be confirmed, and for a worker's process to go (ms): the
/// core waits for the adapter 10 s, and they are waited for side by side.
pub const INTERRUPT_WAIT_MS: u64 = 3000;
/// … and at most this long for the messages that were on their way to an engine when the pause was put (ms).
pub const SETTLE_MS: u64 = 2000;
const NOTE_HEAD: &str = "<<<agentverse note (from the system, not from the owner)";
/// The feed's line of the lifting of the pause "Stop everything" put: the conversations go on, the workers it stopped
/// stand.
const LIFTED_STOP: crate::i18n::Text = text!("The pause is lifted: the bot starts turns by itself again — what waited in the queues of its chats goes. The workers that “Stop everything” stopped stay stopped: the bot learns of it now, and its message starts them again — what waited in their queues goes first.");
/// What a bot told it is paused is told of what it may not do now.
const PAUSED_WORDS: &str = "you start no turn by yourself — your workers' events, your wakes and other bots' messages wait in your queues until the owner lifts the pause, and no new worker starts meanwhile";

// ---- the pause, as the settings and the marker have it ----

/// A pause: who put it (`BY`) and when (ms; 0 — not said).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Paused { pub by: String, #[serde(default)] pub at: u64 }

/// `paused` of a settings file (bots.rs `parse`): none, `null` or `false` — no pause; an object — its `by` (a word of `BY`,
/// the owner's otherwise) and `at` (a number the host may count with, 0 otherwise); `true` and anything else the service never
/// writes — the owner's pause: read the closed way, as `threads` and `access` are, a field there that does not read holds
/// rather than lets the bot go.
pub(crate) fn of_settings(v: &Value) -> Option<Paused> {
    match v {
        Value::Null | Value::Bool(false) => None,
        Value::Object(o) => Some(Paused {
            by: o.get("by").and_then(|b| b.as_str()).filter(|b| BY.contains(b)).unwrap_or("owner").to_string(),
            at: o.get("at").and_then(|a| a.as_u64()).filter(|a| *a <= NUMBER_MAX).unwrap_or(0),
        }),
        _ => Some(Paused { by: "owner".into(), at: 0 }),
    }
}

/// The marker of the pause the adapter holds bot `bot` by (`pause.json` in its home). `stop` — the stop of "Stop
/// everything", in force by itself until the service writes the bot's settings since.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Marker { v: u32, bot: String, by: String, #[serde(default)] at: u64, #[serde(default, skip_serializing_if = "std::ops::Not::not")] stop: bool }

/// The marker of bot `bot` in `home`: None — there is none; the error — one is there and does not read (not a plain file, not
/// JSON, of another shape or version), or is another bot's (a bot made again under the name of one deleted finds the home it
/// had: its pause is not this one's).
fn read_marker(home: &Path, bot: &str) -> Result<Option<Marker>, String> {
    let Some(t) = botmem::read_regular(&home.join(FILE), FILE_MAX)? else { return Ok(None) };
    let m: Marker = serde_json::from_str(&t).map_err(|e| format!("{FILE} is not JSON of the right shape: {e}"))?;
    if m.v != 1 || !BY.contains(&m.by.as_str()) || m.at > NUMBER_MAX { return Err(format!("{FILE} is of another version or shape")) }
    if m.bot != bot { return Err(format!("{FILE} is another bot's")) }
    Ok(Some(m))
}

/// The marker written whole (`WRITE` held): next to its place, synced, renamed over it — a link there is never followed.
fn write_marker(home: &Path, m: &Marker) -> Result<(), String> {
    let body = serde_json::to_vec(m).map_err(|e| e.to_string())?;
    crate::session::write_synced(&home.join(FILE), &body).map_err(|e| format!("{FILE} was not written: {e}"))
}

/// The memory of the pauses, by the user's home and the bot. Read from the files once a bot (`of_bot`); then kept by the writes
/// of the settings (`settings_written`), the clock (`tick`) and the stop (`stop_route`).
static KNOWN: Mutex<Option<HashMap<(PathBuf, String), Known>>> = Mutex::new(None);

/// What memory knows of a bot's pause: what it is held by now (`held`; None — nothing), and whether the feed and the diary
/// have said that pause (`told`; None — not looked at by `refresh` since the adapter's start: its marker says whether one was
/// said before). Put and lifted are told by it — not by the marker, which is for a restart alone and may not write.
#[derive(Clone, Default)]
struct Known { held: Option<Paused>, told: Option<bool> }

/// One look at the files of a pause at a time, with its writes: a refresh, the stop's marker.
static WRITE: Mutex<()> = Mutex::new(());

/// The managers of the workspaces whose clocks tick, by the user's home: a write of the settings (`settings_written`) has a
/// path alone.
static MANAGERS: Mutex<Option<HashMap<PathBuf, std::sync::Weak<Manager>>>> = Mutex::new(None);

pub(crate) fn manager_of(uh: &Path) -> Option<Arc<Manager>> {
    MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(uh)).and_then(|w| w.upgrade()).or_else(bots::adapter_mgr)
}
pub(crate) fn register(mgr: &Arc<Manager>) { MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(mgr.user_home(), Arc::downgrade(mgr)); }

/// What memory knows of bot `bot` now: held by `p`, and — `told` — whether that is said.
fn keep(uh: &Path, bot: &str, p: Option<Paused>, told: Option<bool>) {
    let mut g = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let k = g.get_or_insert_with(HashMap::new).entry((uh.to_path_buf(), bot.to_string())).or_default();
    k.held = p;
    if told.is_some() { k.told = told; }
}
fn known(uh: &Path, bot: &str) -> Known { KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(uh.to_path_buf(), bot.to_string()))).cloned().unwrap_or_default() }

/// The pause of bot `bot` as its files have it now: its settings', else the stop of its marker. None — none; no settings (a
/// bot that is gone, or whose file is broken: nothing of it runs) — none either. Nothing is written.
fn read_now(uh: &Path, bot: &str) -> Option<Paused> {
    let l = bots::load(uh, bot);
    if l.problem.is_some() { return None }
    if l.settings.paused.is_some() { return l.settings.paused }
    let home = l.settings.home.as_deref().and_then(|h| bots::checked_home(uh, h).ok())?;
    read_marker(&home, bot).ok().flatten().filter(|m| m.stop).map(|m| Paused { by: m.by, at: m.at })
}

/// The pause bot `bot` of the user's home `uh` is held by now: from memory, read from its files the first time.
pub(crate) fn of_bot(uh: &Path, bot: &str) -> Option<Paused> {
    let key = (uh.to_path_buf(), bot.to_string());
    if let Some(k) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)) { return k.held.clone() }
    let read = read_now(uh, bot);
    // (a look of its own meanwhile — a write of the settings, the stop — is newer than this read)
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(key).or_insert(Known { held: read, told: None }).held.clone()
}

/// The bot whose conversation or worker `s` is (the user's home and the bot's id): what the pause is looked up by. None —
/// no bot's.
pub(crate) fn key_of(s: &Session) -> Option<(PathBuf, String)> {
    let bot = s.meta.lock().unwrap().bot.as_ref().filter(|b| b.is_chat() || b.is_worker()).map(|b| b.id.clone())?;
    Some((s.user_home(), bot))
}

/// The pause the bot of conversation or worker `s` is held by now. None — none, or no bot's.
pub(crate) fn paused_of(s: &Session) -> Option<Paused> { let (uh, bot) = key_of(s)?; of_bot(&uh, &bot) }

/// The hold of the owner's pause on `s` (botlimit.rs `held`): what it lets through is `passes`'s — and the pause of
/// "Stop everything" holds the owner's word queued at or before it too (`stop`). Without a pause, after the adapter's
/// start: the hold of the settings that may be behind (`waits_fresh`, `Reason::Settings`), which lets the same through.
pub(crate) fn hold(s: &Session) -> Option<crate::botlimit::Hold> {
    let (uh, bot) = key_of(s)?;
    if let Some(p) = of_bot(&uh, &bot) { return Some(crate::botlimit::Hold { reason: crate::botlimit::Reason::Paused, until: None, stop: stop_of(&p) }) }
    waits_fresh(&uh, &bot).map(|until| crate::botlimit::Hold { reason: crate::botlimit::Reason::Settings, until: Some(until), stop: None })
}

// ---- after the adapter's start: the settings fresh ----

/// The adapter's start, by the user's home (`starting`, main.rs): until when what its bots start by themselves waits for
/// their settings, and the bots whose settings the service has written since (`settings_written`). None for a home — no
/// start to wait after: the service's word (`fresh_route`) or the time (`tick`) has come —, or no start was said (the tests).
static STARTING: Mutex<Option<HashMap<PathBuf, Starting>>> = Mutex::new(None);
struct Starting { until: u64, fresh: std::collections::HashSet<String> }

/// The adapter starts (main.rs, before anything of the bots moves) at `now`: a pause put while the workspace was stopped is in
/// the settings files only once the service writes them, and until then — `FRESH_WAIT_MS` at most — what the bots start by
/// themselves waits (`hold`).
pub fn starting(uh: &Path, now: u64) { STARTING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(uh.to_path_buf(), Starting { until: now.saturating_add(FRESH_WAIT_MS), fresh: Default::default() }); }

/// Until when bot `bot` waits for its settings after the adapter's start (ms): neither the service's write of them nor its
/// word that they are fresh has come, nor the time. None — it does not wait.
fn waits_fresh(uh: &Path, bot: &str) -> Option<u64> {
    let g = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.as_ref()?.get(uh)?;
    (now_ms() < s.until && !s.fresh.contains(bot)).then_some(s.until)
}

/// The bot of chat `s` still waits for its settings after the adapter's start: they may name another engine than the choice on the chat's record — the owner
/// has taken it back while the workspace was stopped (enginemove.rs `moves`).
pub(crate) fn settings_behind(s: &Session) -> bool {
    let bot = s.meta.lock().unwrap().bot.as_ref().filter(|b| b.is_chat()).map(|b| b.id.clone());
    bot.is_some_and(|b| waits_fresh(&s.user_home(), &b).is_some())
}

/// The settings of bot `bot` are fresh (the service has written them): whether it waited for them.
fn fresh(uh: &Path, bot: &str) -> bool {
    let waited = waits_fresh(uh, bot).is_some();
    if let Some(s) = STARTING.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.get_mut(uh)) { s.fresh.insert(bot.to_string()); }
    waited
}

/// The wait after the start is over for every bot of the home: the service has said the settings are fresh, or the time has
/// come at `now` (`expired`) — what waited for it moves (`release`), unless a pause holds the bot. Whether there was a wait.
fn all_fresh(mgr: &Arc<Manager>, uh: &Path, tui_open: &dyn Fn(&str) -> bool, expired: Option<u64>) -> bool {
    let gone = {
        let mut g = STARTING.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = g.as_mut() else { return false };
        if expired.is_some_and(|now| m.get(uh).is_some_and(|s| now < s.until)) { return false }
        m.remove(uh)
    };
    let Some(was) = gone else { return false };
    let mut bots_of: Vec<String> = Vec::new();
    for s in mgr.all() { if let Some((h, b)) = key_of(&s) { if h == uh && !was.fresh.contains(&b) && !bots_of.contains(&b) { bots_of.push(b); } } }
    for b in bots_of {
        if of_bot(uh, &b).is_some() { continue }
        let l = bots::load(uh, &b);
        if l.problem.is_none() { release(mgr, uh, &l.settings, tui_open); }
    }
    true
}

/// `POST /v1/bots/fresh` (agents bots.rs `on_subscribed`, through the core's `bots_op`): the service has written the settings
/// files of the workspace that were behind — every bot's is as its record is: what waited for them after the start moves. The
/// answer — `{fresh: true, waited}`: whether anything waited for them.
pub(crate) fn fresh_route(ctx: &Ctx) -> Value {
    let waited = all_fresh(&ctx.mgr, &ctx.home, &*ctx.tui_open, None);
    if waited { tracing::info!("the settings of the workspace's bots are fresh — the bots start turns by themselves again"); crate::hub::touch(); }
    json!({ "fresh": true, "waited": waited })
}

/// The moment of "Stop everything" a pause is (None — the owner's "Pause", or a stop whose moment is not
/// said).
fn stop_of(p: &Paused) -> Option<u64> { (p.by == "stop_all" && p.at > 0).then_some(p.at) }

/// Whether a message of a queue (its marks, the permanent id it goes under, the moment of its word — session.rs `word_at`)
/// goes past the owner's pause: the owner's own word
/// — a message, an answer to the bot's question (`item_answer`) —, not an event of the bot's (`bot_event`: a worker's, a wake, the
/// event before a compaction, the system's word to go on after the limit), not another bot's message (`from_bot`), not a message the
/// owner scheduled (`inbox: "scheduled"` of session.rs `marks_of`), not the request a limit cut once more (`retry:…`, `limit:…`: a
/// continuation goes by itself, and waits). The pause of "Stop everything" at `stop` holds the owner's word queued at or before it
/// too — what the owner wrote before the stop waits in the queue until the pause is lifted, as the queues do; what the owner writes
/// after it goes.
pub(crate) fn passes(marks: &Value, qid: Option<&str>, at: Option<u64>, stop: Option<u64>) -> bool {
    // (`event`: every event of the bot's but the owner's word in a room — botroom.rs)
    !crate::botroom::event(marks) && marks.get("from_bot").is_none() && marks.get("inbox").is_none() && !qid.is_some_and(continuation)
        && !matches!((at, stop), (Some(t), Some(s)) if t <= s)
}

/// A continuation after the limit (botlimit.rs): the request it cut once more, or the system's word to go on.
fn continuation(qid: &str) -> bool { qid.starts_with("retry:") || qid.starts_with("limit:") }

/// Whether `item`, taken out of the queue of a conversation of the bot `key` names (`key_of`), may go to its engine — looked
/// at under the lock it is taken under (session.rs `drain_now`), by memory alone: the pause "Stop everything" puts before it
/// looks at what is on its way holds what it holds from that moment on. A bot whose pause memory does not know yet is not
/// held here (the look before the lock read it).
pub(crate) fn lets_go(key: &Option<(PathBuf, String)>, q: &[Value], at: usize) -> bool {
    let Some(k) = key else { return true };
    let Some(p) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(k)).and_then(|k| k.held.clone()) else { return true };
    let stop = stop_of(&p);
    let goes = |i: &Value| passes(&marks_of(i), i.get("qid").and_then(|q| q.as_str()), crate::session::word_at(i), stop);
    // (… or the owner's scheduled message that goes along with the owner's word behind it: `along`)
    goes(&q[at]) || (along(&q[at], stop) && q[at + 1..].iter().any(goes))
}

/// Whether queued `item` goes along with the owner's word that goes past the owner's pause behind it in the same queue
/// (botlimit.rs `next_of`, `lets_go`): a message the owner scheduled (`inbox: "scheduled"`) — the owner's word too, and the bot
/// reads the owner's words in the order the owner wrote them: first what was scheduled, then the later word. Not one the pause
/// of "Stop everything" at `stop` holds for its moment (`passes`): what was queued before the stop waits as the queues do.
pub(crate) fn along(item: &Value, stop: Option<u64>) -> bool { along_of(&marks_of(item), crate::session::word_at(item), stop) }
fn along_of(marks: &Value, at: Option<u64>, stop: Option<u64>) -> bool {
    marks.get("inbox").and_then(|k| k.as_str()) == Some("scheduled") && !matches!((at, stop), (Some(t), Some(s)) if t <= s)
}

/// The owner's message to a conversation of the paused bot whose queue holds a message the owner scheduled that goes along
/// with it (`along`, session.rs `prompt_as`): it does not go past it — it is put behind it, and the queue drains: first the
/// scheduled one, then this one. None — not so: it goes as it would.
pub(crate) fn behind_scheduled(s: &Arc<Session>, content: &Value, extra: &Value) -> Option<Value> {
    let p = paused_of(s)?;
    if !passes(&marks_of(extra), extra.get("qid").and_then(|q| q.as_str()), None, None) { return None }
    let stop = stop_of(&p);
    if !s.queue_keyed().iter().any(|(m, _, at)| along_of(m, *at, stop)) { return None }
    let content = match content { Value::String(t) => json!([{ "type": "text", "text": t }]), c => c.clone() };
    let item = s.queue_push_as(content, extra.clone());
    if s.status() == Status::Idle && s.pending().is_empty() { s.drain_queue(); }
    Some(json!({ "queued": item }))
}

// ---- what the bot is told ----

fn stamp(ms: u64) -> String { fmt_ts(bots::local_shift(ms)) }

/// How a pause came, for the bot.
fn how(p: &Paused) -> String {
    let at = if p.at > 0 { format!(" at {}", stamp(p.at)) } else { String::new() };
    if p.by == "stop_all" { format!("the owner stopped everything{at} — your turns were interrupted and your workers stopped — and paused you") } else { format!("the owner paused you{at}") }
}

/// The note of the owner's word that goes to a paused bot's conversation (botitems.rs `note_of`): in the words of the owner's
/// platform, not as a decision of the bot's. None — not a bot's conversation, not paused, or not the owner's word.
pub(crate) fn note_line(s: &Session, extra: &Value) -> Option<String> {
    if !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat()) { return None }
    let p = paused_of(s)?;
    // a message the owner scheduled that came in the pause, going along with the owner's later word behind it (`along`)
    if marks_of(extra).get("inbox").and_then(|k| k.as_str()) == Some("scheduled") { return Some(format!("{NOTE_HEAD}\n{}: {PAUSED_WORDS}. This message the owner scheduled came while you were paused: it goes now, before a later word of the owner's that waits behind it — read it as written before that one.\n>>>", how(&p))) }
    if !passes(&marks_of(extra), extra.get("qid").and_then(|q| q.as_str()), None, None) { return None }
    // (the stop holds the owner's messages queued before it too: what the owner asks now may lean on them)
    let before = if stop_of(&p).is_some() { "; the owner's messages queued before the stop wait there too" } else { "" };
    Some(format!("{NOTE_HEAD}\n{}: {PAUSED_WORDS}{before}. This turn is the owner's word: answer it.\n>>>", how(&p)))
}

/// A line of the text of a wake that goes into the queue of a paused bot's conversation (botwaits.rs `wake_text`): it goes
/// to the engine only when the pause is lifted — it says so then. None — not paused.
pub(crate) fn wake_line(s: &Session) -> Option<String> {
    let p = paused_of(s)?;
    Some(format!("{} when it was due: the wake waited in your queue until the owner lifted the pause.\n", how(&p)))
}

/// `start_worker` of a paused bot (bots.rs): refused, in words for the model.
pub(crate) fn start_refused(uh: &Path, set: &Settings) -> Result<(), String> {
    match of_bot(uh, &set.id) {
        Some(p) => Err(format!("{}: no new worker starts until the owner lifts the pause. Tell the owner what you would start it for: the owner lifts the pause, or does it.", cap(&how(&p)))),
        None => Ok(()),
    }
}

fn cap(t: &str) -> String { let mut c = t.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }

/// … looked at again under the lock of the starts (bots.rs `start_worker`), after the copy for the worker was laid out (it
/// may take minutes): the owner paused the bot meanwhile — refused, in words of that.
pub(crate) fn start_stopped(uh: &Path, set: &Settings) -> Result<(), String> {
    match of_bot(uh, &set.id) {
        Some(p) => Err(format!("{} while the worker was being started: it did not start. No new worker starts until the owner lifts the pause; tell the owner what you would start it for.", cap(&how(&p)))),
        None => Ok(()),
    }
}

/// Worker `w`, just started by `start_worker` (bots.rs), its task `task` not handed yet — and the owner has paused the bot
/// meanwhile: it stops, and its task waits in its queue — after the owner's "Pause" it goes on with it once the pause is
/// lifted (what is queued in a hold is due: botlimit.rs `queued`); after "Stop everything" nothing starts it by itself, and
/// a message to it starts it again, the task first. What the bot is told. None — not paused: the task goes.
pub(crate) fn started_paused(w: &Session, task: &Value, extra: &Value, uh: &Path, set: &Settings) -> Option<String> {
    let p = of_bot(uh, &set.id)?;
    w.queue_push_as(task.clone(), extra.clone());
    let _ = w.stop();
    let after = if stop_of(&p).is_some() { crate::botlimit::call_off(w); "nothing starts it by itself: once the owner lifts the pause, a message to it (message_worker) starts it again, the task first" } else { "it goes on with it by itself once the owner lifts the pause" };
    Some(format!("{} while worker {} was starting: it is stopped, and its task waits in its queue — {after}. Do not start another worker for it.", cap(&how(&p)), w.id().chars().take(8).collect::<String>()))
}

/// The bot's message to its worker `w` while the bot is paused (bots.rs `message_worker`): it waits in the worker's queue,
/// and nothing starts it — the worker takes it when the pause is lifted (botlimit.rs: what is queued in a hold is due then).
/// None — not paused.
pub(crate) fn worker_message(w: &Session, content: &Value, extra: &Value) -> Option<Value> {
    let p = paused_of(w)?;
    w.queue_push_as(content.clone(), extra.clone());
    Some(json!({ "worker": w.id(), "status": w.status(), "queued": true, "paused": true, "note": format!("{}: your message waits in the worker's queue and goes when the owner lifts the pause. Do not write to it again meanwhile.", cap(&how(&p))) }))
}

// ---- the pause put and lifted: the settings written, the clock ----

/// The settings file of bot `bot` has been written through the files route (bots.rs `file_written`): the service's word on
/// the pause — a stop of "Stop everything" the marker kept is over, the settings say what holds now (`refresh`).
pub(crate) fn settings_written(uh: &Path, bot: &str) {
    // (… and its settings are fresh after the adapter's start: what waited for them moves, unless they say a pause)
    let waited = fresh(uh, bot);
    let mgr = manager_of(uh);
    refresh(mgr.as_ref(), uh, bot, true, &bots::in_terminal, waited);
}

/// One tick of the clock (bots.rs `tick`, first): the pause of every bot of the workspace as its files have it now — one
/// put or lifted another way than by the service's write (a restart of the adapter between the two) is seen here.
pub(crate) async fn tick(mgr: &Arc<Manager>, tui_open: &bots::TuiCheck, now: u64) {
    register(mgr);
    // the wait for the settings after the start is over at its time (`FRESH_WAIT_MS`): the files are as they are
    if all_fresh(mgr, &mgr.user_home(), &**tui_open, Some(now)) { tracing::info!("the service did not say within {} s of the start that the settings of the bots are fresh — the bots start turns by themselves by the files there are", FRESH_WAIT_MS / 1000); crate::hub::touch(); }
    let mut seen: Vec<(PathBuf, String)> = Vec::new();
    for s in mgr.all() { if let Some(k) = key_of(&s) { if !seen.contains(&k) { seen.push(k); } } }
    for (uh, bot) in seen { refresh(Some(mgr), &uh, &bot, false, &**tui_open, false); }
}

/// The pause of bot `bot` looked at anew, and kept: from its settings — `written`: just written by the service, whose word ends
/// a stop the marker kept —, else the stop of its marker. Put now — no pause said yet (memory; after a start of the adapter,
/// the marker): the feed and the diary say so, once; lifted now — memory held the bot, or a pause was said —: they say so, and
/// what waited moves (`release`). The marker follows for a restart; that it does not write is a warning, nothing is said again
/// for it. A bot without readable settings is held by nothing, and nothing of it moves. `waited` — the bot's own moves waited
/// for these settings after the adapter's start (`fresh`): they move now, unless the settings say a pause. "Stop everything"
/// that comes with the settings and not by the adapter's route — the pause held before it was none of it — is "Stop
/// everything": what the route does at this moment is done here (`stop_late`), and the feed says so, once.
fn refresh(mgr: Option<&Arc<Manager>>, uh: &Path, bot: &str, written: bool, tui_open: &dyn Fn(&str) -> bool, waited: bool) {
    let l = bots::load(uh, bot);
    // (settings that do not read for a moment change nothing: memory keeps what it had — a bot that has none any more runs
    // nothing whatever it says)
    if l.problem.is_some() { return }
    let set = l.settings;
    let Some(home) = set.home.as_deref().and_then(|h| bots::checked_home(uh, h).ok()) else { return };
    let (now, put, lifted, told, was_by, stop_new) = {
        let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let (marker, bad) = match read_marker(&home, bot) {
            Ok(m) => (m, false),
            // one that does not read is no stop — but the bot may have been held by it: what waited moves (and nothing is said:
            // nothing is known of a pause)
            Err(why) => {
                let aside = std::fs::rename(home.join(FILE), home.join(format!("{FILE}.bad"))).is_ok();
                tracing::warn!("bot {bot}: {FILE} was not read ({why}){}", if aside { " — put aside as pause.json.bad" } else { "" });
                (Some(Marker { v: 1, bot: bot.to_string(), by: "owner".into(), at: 0, stop: false }), true)
            }
        };
        // the service's write ends the stop: what holds now is what the settings say
        let stop = marker.as_ref().is_some_and(|m| m.stop) && !written;
        let now = set.paused.clone().or_else(|| marker.as_ref().filter(|_| stop).map(|m| Paused { by: m.by.clone(), at: m.at }));
        // put and lifted by memory: what it held, and whether a pause was said — since the adapter's start by memory, before it
        // by the marker (one that does not read says nothing of a pause, but what it may have held moves)
        let before = known(uh, bot);
        let told = before.told.unwrap_or(marker.is_some());
        let (put, lifted) = (now.is_some() && !told, now.is_none() && (told || before.held.is_some()));
        let was_by = before.held.as_ref().map(|p| p.by.clone()).or_else(|| marker.as_ref().map(|m| m.by.clone())).unwrap_or_else(|| "owner".into());
        // "Stop everything" the route has not done here: the pause held before — memory's once this has looked since the
        // adapter's start, the marker's before that (a look of memory alone, `of_bot`, may have read these very settings) — was
        // none of it
        let before_stop = if before.told.is_some() { before.held.as_ref().is_some_and(|p| p.by == "stop_all") } else { marker.as_ref().is_some_and(|m| m.by == "stop_all") };
        let stop_new = now.as_ref().is_some_and(|p| p.by == "stop_all") && !before_stop;
        keep(uh, bot, now.clone(), Some(now.is_some()));
        // the marker, for a restart: what holds now (a write that does not go is a warning — memory says what was said)
        match (&now, &marker) {
            (Some(p), m) => {
                let want = Marker { v: 1, bot: bot.to_string(), by: p.by.clone(), at: p.at, stop };
                if m.as_ref() != Some(&want) || bad { if let Err(e) = write_marker(&home, &want) { tracing::warn!("bot {bot}: {e}"); } }
            }
            (None, Some(_)) => { if let Err(e) = std::fs::remove_file(home.join(FILE)) { if e.kind() != std::io::ErrorKind::NotFound { tracing::warn!("bot {bot}: {FILE} was not removed: {e}"); } } }
            (None, None) => {}
        }
        (now, put, lifted, told && !bad, was_by, stop_new)
    };
    if put || lifted || stop_new { crate::hub::touch(); }
    let Some(mgr) = mgr else { return };
    if stop_new {
        let (c, q, w, t) = stop_late(mgr, &set, bot, tui_open);
        // (what waited for the owner's pause alone is no continuation after a limit: counted apart)
        let parts = [(t, t!("turn is being interrupted|turns are being interrupted")), (w, t!("worker stopped|workers stopped")), (c, t!("continuation after the limit called off|continuations after the limit called off")), (q, t!("worker will not go on by itself once the pause is lifted|workers will not go on by themselves once the pause is lifted"))];
        let what: Vec<String> = parts.iter().filter(|(n, _)| *n > 0).map(|(n, forms)| format!("{n} {}", crate::i18n::form(*n as u64, forms))).collect();
        let did = if what.is_empty() { t!("nothing was running").to_string() } else { what.join(", ") };
        say(mgr, &set, None, json!({ "message": t!("The owner stopped everything, and the workspace learned of it only now: {did}. The bot is paused — it starts no new turn by itself, and no new worker starts; your new message and your answer to the bot's question go through. What waits in the queues — your messages put there before the stop as well — stays there until the pause is lifted."), "paused": true, "by": "stop_all", "late": true, "interrupted": 0, "unconfirmed": t, "workers": w, "continuations": c, "waited": q }));
        diary(uh, &home, &set, "stopped_all", json!({ "interrupted": 0, "unconfirmed": t, "workers": w, "continuations": c, "waited": q, "late": true }), &format!("the owner stopped everything, and the workspace learned of it only now — {t} turn(s) being interrupted, {w} worker(s) stopped, {c} continuation(s) after the limit called off, {q} worker(s) whose queue waited for the pause go on by itself no more — and paused the bot"));
    } else if let (true, Some(p)) = (put, &now) {
        // (a stop says so itself, with what it stopped: `stop_route`)
        let by = if p.by == "stop_all" { t!("The owner stopped everything and paused the bot") } else { t!("The bot is paused") };
        // (the stop holds the owner's messages queued before it too, `passes`)
        let (yours, mine) = if stop_of(p).is_some() { (t!(", and so do your messages put there before the stop"), t!("your new message")) } else { ("", t!("your message")) };
        say(mgr, &set, None, json!({ "message": t!("{by}: it starts no new turn by itself — the workers' events, wakes, scheduled messages and other bots' messages wait in the queue{yours}; {mine} and your answer to the bot's question go through. No new worker starts until the pause is lifted."), "paused": true, "by": p.by }));
        let who = if p.by == "stop_all" { "the owner stopped everything and paused the bot" } else { "the owner paused the bot" };
        diary(uh, &home, &set, "paused", json!({ "by": p.by }), &format!("{who}: it starts no turn by itself until the owner lifts the pause"));
    }
    if lifted && told {
        // (a worker "Stop everything" stopped is not started by the lifting: the bot hears of it, and its message starts it — bots.rs
        // `exited`) (… and the core's spending stop may still hold the bot: nothing of its own goes then — botspend.rs)
        let spend = crate::botspend::held_words(uh, bot);
        let message = match (spend, was_by == "stop_all") {
            (Some(of), true) => t!("The pause is lifted, but the platform's spending limit{of} holds: the bot starts no turn by itself until it lets go. The workers that “Stop everything” stopped stay stopped: once the limit lets go, the bot learns of it, and its message starts them again — what waited in their queues goes first."),
            (Some(of), false) => t!("The pause is lifted, but the platform's spending limit{of} holds: the bot starts no turn by itself until it lets go."),
            (None, true) => LIFTED_STOP.to_string(),
            (None, false) => t!("The pause is lifted: the bot starts turns by itself again — what waited in the queue goes.").to_string(),
        };
        // (which pause it was, and what still holds the bot)
        let mut data = json!({ "message": message, "paused": false, "by": was_by });
        if spend.is_some() { data["held"] = json!("host_limit"); }
        say(mgr, &set, None, data);
        diary(uh, &home, &set, "unpaused", Value::Null, if spend.is_some() { "the owner lifted the pause, but the platform's spending limit still holds the bot: it starts no turn by itself until that lets go" } else { "the owner lifted the pause: what waited in the queues goes on" });
    }
    if lifted || (waited && now.is_none()) { release(mgr, uh, &set, tui_open); }
}

/// "Stop everything" that came with the settings (`refresh`: the workspace stood when the owner pressed it, or the service's
/// route did not reach the adapter): what the route does at this moment, done here — the workers' continuations after the limit
/// called off, the workers that run stopped as the route stops them (`stop_worker`: their bot hears it was the owner's stop), the
/// turns of the bot's conversations that run interrupted (their interrupt sent, not waited for); what the owner holds in the
/// terminal is not touched. The continuations after the limit called off, the workers whose queue waited for the owner's pause
/// alone and goes by itself no more (botlimit.rs `Called`), the workers stopped, the turns whose interrupt went.
fn stop_late(mgr: &Arc<Manager>, set: &Settings, bot: &str, tui_open: &dyn Fn(&str) -> bool) -> (usize, usize, usize, usize) {
    let now = now_ms();
    let convs: Vec<Arc<Session>> = set.conversations().into_iter().filter_map(|(c, _, _)| mgr.get(c)).filter(|s| !s.bot_retired()).collect();
    let workers = bots::bot_workers(mgr, bot);
    let mut called: Vec<Called> = convs.iter().chain(workers.iter()).filter_map(|s| crate::botlimit::call_off(s)).collect();
    let mut stopped = 0;
    for w in &workers {
        if !w.alive() || tui_open(&w.id()) { continue }
        called.extend(stop_worker(w, now));
        stopped += 1;
    }
    let (continuations, waited) = counted(&called);
    let turns: Vec<Arc<Session>> = convs.into_iter().filter(|s| busy(s.status()) && !tui_open(&s.id())).collect();
    let n = turns.len();
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        for s in turns { rt.spawn(async move { let _ = tokio::time::timeout(std::time::Duration::from_millis(INTERRUPT_WAIT_MS), s.interrupt()).await; }); }
    }
    tracing::info!("bot {bot}: “Stop everything” came with the settings — continuations after the limit called off: {continuations}, those waiting for the pause called off: {waited}, workers stopped: {stopped}, interrupts of turns sent: {n}");
    (continuations, waited, stopped, n)
}

/// What "Stop everything" called off, counted: the continuations after the limit, and the workers whose queue waited for the
/// owner's pause alone.
fn counted(called: &[Called]) -> (usize, usize) { let c = called.iter().filter(|x| **x == Called::Limit).count(); (c, called.len() - c) }

/// What waited for the pause moves, once it is lifted (and once the core's spending stop lets go: botspend.rs): a living
/// conversation of the bot with something in its queue — a continuation after the limit alone too: the conversations are the bot
/// itself, and the bot works again — moves as a wake moves it (bots.rs `kick`: through the gate of the slots; without a process —
/// started, a conversation quiet for days too); what the limit of its account still holds goes at its reset (botlimit.rs `tick`).
/// A worker's queue goes as at the reset of a limit (what was queued in the pause is due), or when it takes its next message —
/// one "Stop everything" stopped, only then.
pub(crate) fn release(mgr: &Arc<Manager>, uh: &Path, set: &Settings, tui_open: &dyn Fn(&str) -> bool) {
    for s in mgr.all() {
        let ours = s.user_home() == uh && s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat() && b.id == set.id);
        if !ours || !set.live(&s.id()) || s.queue_len() == 0 { continue }
        bots::kick(&s, tui_open);
    }
}

/// A line of the feed — in the bot's common chat, and in `also` besides.
fn say(mgr: &Manager, set: &Settings, also: Option<&[String]>, data: Value) {
    let mut to: Vec<String> = set.chat.iter().cloned().collect();
    for id in also.unwrap_or_default() { if !to.contains(id) { to.push(id.clone()); } }
    for id in to { if let Some(s) = mgr.get(&id) { s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": data.clone() })); } }
}

/// A line of the bot's diary (`kind`: `paused`, `unpaused`, `stopped_all`), off the async thread.
fn diary(uh: &Path, home: &Path, set: &Settings, kind: &'static str, data: Value, text: &str) {
    let (uh, home, opts, id, text, now) = (uh.to_path_buf(), home.to_path_buf(), set.memory.clone(), set.id.clone(), text.to_string(), now_ms());
    botmem::offload(move || { if let Err(e) = botmem::diary(&uh, &home, &opts, Whence::System, Some(kind), None, data, &text, now) { tracing::debug!("bot {id}: the diary line was not written: {e}"); } });
}

// ---- "Stop everything" ----

fn busy(st: Status) -> bool { matches!(st, Status::Working | Status::Waiting) }

/// The workers "Stop everything" has stopped and whose process has not ended yet, by their directories: their end is the
/// owner's stop (`stopped_by_owner`), not the bot's `stop_worker` nor the rule of rest — all three stop a process on purpose.
static STOPPED: Mutex<Option<std::collections::HashSet<PathBuf>>> = Mutex::new(None);

/// Worker `w` stopped by "Stop everything": what it was to go on with after the limit goes on no more (botlimit.rs
/// `call_off`), one whose engine cannot bring its conversation back is marked as one that lost it, as `stop_worker` does, and
/// its end is told to its bot as the owner's stop (bots.rs `exited`). What was called off (botlimit.rs `Called`).
fn stop_worker(w: &Session, now: u64) -> Option<Called> {
    let off = crate::botlimit::call_off(w);
    if !bots::resumes_whole(w) { bots::mark_lost(w, now); }
    STOPPED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(w.dir().clone());
    let _ = w.stop();
    off
}

/// The process of `s` has ended (bots.rs `exited`): whether "Stop everything" stopped it — said once.
pub(crate) fn stopped_by_owner(s: &Session) -> bool { STOPPED.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_some_and(|m| m.remove(s.dir())) }

/// `POST /v1/bots/{id}/stop`: "Stop everything". The pause first — in memory, then its marker with the stop (`stop: true`) on the disk: from here on nothing the
/// pause holds is taken out of a queue of the bot (`lets_go`) —; the workers' continuations after the limit called off (`cancel`: botlimit.rs `call_off` — a
/// conversation's stays due); every worker of the bot stopped where it runs (its continuation and its queue kept; one whose engine cannot bring its conversation
/// back is marked as one that lost it, as `stop_worker` does) and the turn of every conversation of the bot interrupted — side by side, each waited for
/// `INTERRUPT_WAIT_MS` at most —; then the messages that were on their way to an engine when the pause came are waited for (`SETTLE_MS` at most), and the turn one
/// of them began is interrupted too. A conversation or worker the owner holds in the terminal is not touched. The queues stay. The feed of the common chat and of
/// every conversation interrupted, and the diary, say so. Called again — the same again. The answer: `{paused: {by, at}, interrupted, asked, unsent, terminal,
/// workers, continuations, waited, queued}` — the conversations whose turn was interrupted (its engine confirmed it), the ones whose interrupt went and was not
/// confirmed within its wait, the ones whose engine refused it to the end of the tail (`unsent`: tried again every round — Codex at the start of a turn has no turn
/// to interrupt until the turn has its id), the ones in the terminal, the workers stopped, how many continuations after the limit were called off, how many workers
/// whose queue waited for the owner's pause alone go by themselves no more (`waited`: no continuation after a limit), how many messages wait in the bot's queues.
/// The feed and the diary count as interrupted the confirmed ones alone.
pub(crate) async fn stop_route(ctx: &Ctx, id: &str, now: u64) -> Result<Value, Refusal> {
    let (set, home) = { let (h, i) = (ctx.home.clone(), id.to_string()); botmem::blocking(move || botmem::bot_of(&h, &i)).await? };
    register(&ctx.mgr);
    let p = Paused { by: "stop_all".into(), at: now };
    // the pause, before anything else: memory first — what takes a message out of a queue reads it there —, then the disk
    {
        let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        // (said: the stop says it itself, with what it stopped)
        keep(&ctx.home, id, Some(p.clone()), Some(true));
        if let Err(e) = write_marker(&home, &Marker { v: 1, bot: id.to_string(), by: p.by.clone(), at: now, stop: true }) { tracing::warn!("bot {id}: {e} — the pause is held in memory until the settings are written"); }
    }
    crate::hub::touch();
    let tui = ctx.tui_open.clone();
    let convs: Vec<Arc<Session>> = set.conversations().into_iter().filter_map(|(c, _, _)| ctx.mgr.get(c)).filter(|s| !s.bot_retired()).collect();
    let workers = bots::bot_workers(&ctx.mgr, id);
    // what goes on by itself after the limit goes on no more, nor what waited for the owner's pause alone (counted apart)
    let mut called: Vec<Called> = convs.iter().chain(workers.iter()).filter_map(|s| crate::botlimit::call_off(s)).collect();
    // the workers stop (their stop is said once and waited for below, side by side with the interrupts)
    let mut stopped: Vec<String> = Vec::new();
    let mut terminal: Vec<String> = Vec::new();
    for w in &workers {
        if !w.alive() { continue }
        if tui(&w.id()) { terminal.push(w.id()); continue }
        stop_worker(w, now);
        stopped.push(w.id());
    }
    let wait = std::time::Duration::from_millis(INTERRUPT_WAIT_MS);
    let gone = futures_util::future::join_all(workers.iter().filter(|w| stopped.contains(&w.id())).map(|w| { let w = w.clone(); async move { w.wait_exit(wait).await } }));
    // the turns: interrupted where they run — and the turn a message on its way when the pause came begins, too
    // (`asked` — the interrupt went and was not confirmed within the wait; `refused` — it did not go, its engine refused it now:
    // tried again at the next round — Codex at the start of a turn, before the turn has its id, has no turn to interrupt yet)
    let (mut interrupted, mut asked, mut refused): (Vec<String>, Vec<String>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
    let interrupts = async {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(SETTLE_MS);
        loop {
            let now_busy: Vec<Arc<Session>> = convs.iter().filter(|s| busy(s.status()) && !interrupted.contains(&s.id()) && !asked.contains(&s.id()) && !terminal.contains(&s.id())).cloned().collect();
            let in_tui: Vec<String> = now_busy.iter().filter(|s| tui(&s.id())).map(|s| s.id()).collect();
            terminal.extend(in_tui.iter().cloned());
            let done = futures_util::future::join_all(now_busy.iter().filter(|s| !in_tui.contains(&s.id())).map(|s| { let s = s.clone(); async move { let r = match tokio::time::timeout(wait, s.interrupt()).await { Ok(Ok(_)) => Some(true), Err(_) => Some(false), Ok(Err(_)) => None }; (s.id(), r) } })).await;
            for (sid, r) in done {
                match r { Some(true) => interrupted.push(sid.clone()), Some(false) => asked.push(sid.clone()), None => { if !refused.contains(&sid) { refused.push(sid) } continue } }
                refused.retain(|x| *x != sid);
            }
            // nothing on its way any more: a message that was is handed over by now (its turn begun, the look above sees it
            // on the next round) or back in its queue
            let flying = convs.iter().any(|s| s.in_flight() > 0);
            let left = convs.iter().any(|s| busy(s.status()) && !interrupted.contains(&s.id()) && !asked.contains(&s.id()) && !terminal.contains(&s.id()));
            if (!flying && !left) || std::time::Instant::now() >= until { break }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    };
    let (_, _) = tokio::join!(gone, interrupts);
    // a worker that started meanwhile — its start had looked at the pause before it came (bots.rs `start_worker` looks again
    // under the lock of the starts, and once more before the task: a start past both is this one) —, or that something else
    // started: it stops too, as the ones above
    let now_workers = bots::bot_workers(&ctx.mgr, id);
    let mut late: Vec<Arc<Session>> = Vec::new();
    let running: Vec<Arc<Session>> = now_workers.iter().filter(|w| w.alive() && !stopped.contains(&w.id()) && !terminal.contains(&w.id())).cloned().collect();
    for w in &running {
        if tui(&w.id()) { terminal.push(w.id()); continue }
        called.extend(stop_worker(w, now));
        stopped.push(w.id());
        late.push(w.clone());
    }
    let (continuations, waited) = counted(&called);
    futures_util::future::join_all(late.iter().map(|w| { let w = w.clone(); async move { w.wait_exit(wait).await } })).await;
    let queued: usize = convs.iter().chain(now_workers.iter()).map(|s| s.queue_len()).sum();
    // not sent: refused at its last try, and its turn runs on
    let unsent: Vec<String> = refused.iter().filter(|id| convs.iter().any(|s| s.id() == **id && busy(s.status()))).cloned().collect();
    let told: Vec<String> = interrupted.iter().chain(asked.iter()).chain(unsent.iter()).cloned().collect();
    // (interrupted are the confirmed ones alone)
    let unconfirmed = asked.len() + unsent.len();
    let parts = [(interrupted.len(), t!("turn interrupted|turns interrupted")), (unconfirmed, t!("interrupt of a turn not confirmed|interrupts of turns not confirmed")), (stopped.len(), t!("worker stopped|workers stopped"))];
    let what: Vec<String> = parts.iter().filter(|(n, _)| *n > 0).map(|(n, forms)| format!("{n} {}", crate::i18n::form(*n as u64, forms))).collect();
    let did = if what.is_empty() { t!("nothing was running").to_string() } else { what.join(", ") };
    say(&ctx.mgr, &set, Some(&told), json!({ "message": t!("The owner stopped everything: {did}. The bot is paused — it starts no new turn by itself, and no new worker starts; your new message and your answer to the bot's question go through. What waits in the queues — your messages put there before the stop as well — stays there until the pause is lifted."), "paused": true, "by": "stop_all", "interrupted": interrupted.len(), "unconfirmed": unconfirmed, "workers": stopped.len() }));
    let more = if unconfirmed > 0 { format!(" (and {unconfirmed} whose interrupt is not confirmed)") } else { String::new() };
    diary(&ctx.home, &home, &set, "stopped_all", json!({ "interrupted": interrupted.len(), "unconfirmed": unconfirmed, "workers": stopped.len(), "continuations": continuations, "waited": waited }), &format!("the owner stopped everything — {} turn(s) interrupted{more}, {} worker(s) stopped — and paused the bot", interrupted.len(), stopped.len()));
    crate::hub::touch();
    tracing::info!("bot {id}: “Stop everything” — turns interrupted: {} (not confirmed: {unconfirmed}), workers stopped: {}, continuations after the limit called off: {continuations}, those waiting for the pause called off: {waited}", interrupted.len(), stopped.len());
    Ok(json!({ "paused": p, "interrupted": interrupted, "asked": asked, "unsent": unsent, "terminal": terminal, "workers": stopped, "continuations": continuations, "waited": waited, "queued": queued }))
}

// ---- the owner's end of a wait ----

/// The id of a wait in an address: one to sixteen digits, not zero, a number the host may count with.
fn wait_id(w: &str) -> Result<u64, Refusal> {
    Some(w).filter(|w| (1..=16).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit())).and_then(|w| w.parse::<u64>().ok()).filter(|n| (1..=NUMBER_MAX).contains(n)).ok_or_else(|| Refusal(404, said!("wait not found: the number has 1 to 16 digits").into()))
}

/// `POST /v1/bots/{id}/waits/{wait}/end {epoch?}`: the owner ends wait `wait` of the bot — `epoch`, the store's its item
/// was read of (the copy of the items has it), when given: only the wait whose wake goes under that epoch. The wait is over
/// with the reason `owner` (botwaits.rs `end_by`: out of its file, its item back at work or still waiting for the owner's
/// answer, the event `wait_over {reason: "owner"}` by the owner, a line of the feed); its wake leaves the queue of its
/// conversation when it waits there (`removed`) — not one already on its way to the engine or had by it (`handed`) —, and
/// its permanent id stays among the ones the queue has taken: the clock does not queue it again. A wait that is not there
/// (over already, never was): `ended: false`. The answer — `{wait, ended, item?, chat?, wake?}`, `wake` — `removed` |
/// `handed` | `none`.
pub(crate) fn end_route(ctx: &Ctx, id: &str, wait: &str, body: &Value, now: u64) -> Result<Value, Refusal> {
    let n = wait_id(wait)?;
    let epoch = match body.get("epoch") {
        None | Some(Value::Null) => None,
        Some(e) => Some(e.as_str().filter(|e| (1..=64).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or_else(|| botmem::bad(said!("epoch must be the epoch of the store: Latin letters and digits, up to 64 characters")))?.to_string()),
    };
    let (set, _) = botmem::bot_of(&ctx.home, id)?;
    let qid = epoch.map(|e| format!("wait:{e}:{n}"));
    let look = Look { mgr: &ctx.mgr, uh: &ctx.home, set: &set, now };
    let ended = crate::botwaits::end_by(&look, n, qid.as_deref(), "owner", "owner", None).map_err(|e| Refusal(500, said!("the bot's waits were not read: {e}").into()))?;
    let Some(w) = ended else { return Ok(json!({ "wait": n, "ended": false })) };
    let key = w.qid();
    let wake = match ctx.mgr.get(&w.chat) {
        None => "none",
        Some(s) => {
            // where its wake is, and then its id among the taken ones — before the look at the queue: the clock that read the wait
            // before it was over queues no wake under it from here on (session.rs `queue_put`), and one it queued before is in
            // the queue for the look below
            let before = s.queue_holds(&key);
            s.queue_keep_taken(&json!({ "qid": key }));
            match s.queue_id_of(&key) {
                // waiting in the queue: out of it
                Some(qid) if s.queue_remove(&qid) => "removed",
                // on its way to the engine, or had by it
                _ if before.is_some() => "handed",
                _ => "none",
            }
        }
    };
    crate::hub::touch();
    let mut v = json!({ "wait": n, "ended": true, "chat": w.chat, "wake": wake });
    if let Some(i) = w.item { v["item"] = json!(i); }
    Ok(v)
}

/// The owner has taken the wake of a wait out of the queue of conversation `s` (session.rs `queue_remove`, the "×" of the
/// queue — the queue keeps its id among the taken ones): the wait is over, as the owner ends one (`end_route`) — off the
/// async thread, with no lock of the conversation held. One that is no living conversation of the bot: its wait goes where
/// its item goes, or is over with it (botwaits.rs `settle`).
pub(crate) fn wake_dropped(s: &Session, item: &Value) {
    let Some(id) = item.pointer("/bot_event/wait").and_then(|x| x.as_u64()) else { return };
    let qid = item.get("qid").and_then(|q| q.as_str()).map(str::to_string);
    let uh = s.user_home();
    let Some((set, _, _)) = botmem::chat_home(&uh, s) else { return };
    botmem::offload(move || {
        let Some(mgr) = manager_of(&uh) else { return };
        if let Err(e) = crate::botwaits::end_by(&Look { mgr: &mgr, uh: &uh, set: &set, now: now_ms() }, id, qid.as_deref(), "owner", "owner", None) { tracing::warn!("wait {id}: not ended by the owner: {e}"); }
        crate::hub::touch();
    });
}

// ---- the routes ----

mod routes {
    use super::*;
    use axum::extract::{Path as P, State};
    use axum::Json;
    type St = State<Ctx>;
    type R = Result<Json<Value>, Refusal>;

    pub async fn stop(State(c): St, P(id): P<String>) -> R { stop_route(&c, &id, now_ms()).await.map(Json) }
    pub async fn fresh(State(c): St) -> R { botmem::blocking(move || Ok(fresh_route(&c))).await.map(Json) }
    pub async fn end(State(c): St, P((id, wait)): P<(String, String)>, b: axum::body::Bytes) -> R { let v = botmem::body_of(&b)?; botmem::blocking(move || end_route(&c, &id, &wait, &v, now_ms())).await.map(Json) }
}

/// The routes of the pause, under the same token as every route of agentd (the caller adds the layer).
pub fn router<S: Clone + Send + Sync + 'static>(ctx: Ctx) -> axum::Router<S> {
    use axum::routing::post;
    axum::Router::new().route("/v1/bots/{id}/stop", post(routes::stop)).route("/v1/bots/{id}/waits/{wait}/end", post(routes::end)).route("/v1/bots/fresh", post(routes::fresh)).with_state(ctx)
}

/// The memory of the pauses of a home forgotten, as a restart of the adapter forgets it (tests).
#[cfg(test)]
pub(crate) fn forget(uh: &Path) {
    if let Some(m) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.retain(|k, _| k.0 != uh); }
    if let Some(m) = STARTING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.remove(uh); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botlimit::{held, Hold, Reason};
    use crate::botmem::tests::{settings, tmp};
    use crate::session::CreateOpts;

    const ID: &str = "a1b2c3d4e5f6";
    /// the bot's common chat (the settings of `botmem::tests::settings` name it) and a conversation opened next to it; two
    /// workers the chat started (ids no other test uses: the signals are kept by the worker's id for the whole process)
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const SECOND: &str = "c0000000-0000-4000-8000-0000000000c2";
    const W1: &str = "4d000000-0000-4000-8000-0000000000d1";
    const W2: &str = "4d000000-0000-4000-8000-0000000000d2";
    const OWL: &str = "ffffffffffff";
    /// An engine's stand-in that answers the interrupt of a turn as Claude Code does — the control request answered, the turn
    /// over in an error — and reads anything else without a word.
    const ANSWERS: &str = r#"while IFS= read -r l; do case "$l" in *'"subtype":"interrupt"'*) id=$(printf '%s\n' "$l" | sed 's/.*"request_id":"\([^"]*\)".*/\1/'); printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s"}}\n{"type":"result","subtype":"error_during_execution","is_error":true,"result":"","num_turns":1,"total_cost_usd":0}\n' "$id";; esac; done"#;

    fn opened(ids: &[&str]) -> Value { ids.iter().map(|id| json!({ "session": id, "kind": "chat", "created_at": 1_790_000_100u64 })).collect() }
    fn base() -> Value { json!({ "threads": opened(&[SECOND]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude"] }) }
    /// A workspace of one bot on the disk, nothing running: its chat, a conversation opened next to it, two of its workers.
    fn workspace(root: &Path) -> Arc<Manager> {
        let sessions = root.join(".cloudos/agentd/sessions");
        let cwd = root.join("orbit");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        let chat = json!({ "id": ID, "kind": "chat" });
        let worker = |task: &str| json!({ "id": ID, "kind": "worker", "by": CHAT, "task": task, "entry": "chat" });
        for (id, bot) in [(CHAT, chat.clone()), (SECOND, chat), (W1, worker("docs")), (W2, worker("tests"))] {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": cwd, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot, "account": "claude-1a2b" }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        settings(root, base());
        opened_anew(root)
    }
    /// The workspace opened on the disk — what a restart of agentd does: what this process keeps in memory of the pauses, the
    /// limits and the gate of the home is forgotten.
    fn opened_anew(root: &Path) -> Arc<Manager> {
        forget(root);
        bots::forget_turns(root, ID);
        let mgr = Arc::new(Manager::open(root.join(".cloudos/agentd/sessions")).unwrap());
        mgr.set_user_home(root);
        register(&mgr);
        mgr
    }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap() }
    fn none() -> bots::TuiCheck { Arc::new(|_: &str| false) }
    fn ctx(root: &Path, mgr: &Arc<Manager>) -> Ctx { Ctx { mgr: mgr.clone(), home: root.to_path_buf(), tui_open: none() } }
    fn eventually(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("not in 30 s: {what}"); }
    fn journal(s: &Session) -> Vec<Value> { std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect() }
    /// What the engine of `s` was handed, by its first words, in order.
    fn sent(s: &Session) -> Vec<String> { journal(s).into_iter().filter(|e| e["kind"] == "user").map(|e| e["content"][0]["text"].as_str().unwrap_or("").to_string()).collect() }
    fn notes(s: &Session) -> Vec<Value> { journal(s).into_iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"].clone()).collect() }
    fn record(s: &Session) -> Value { serde_json::to_value(s.info()).unwrap() }
    fn qids(s: &Session) -> Vec<String> { s.info().queued.iter().map(|i| i["qid"].as_str().unwrap_or("owner").split(':').next().unwrap().to_string()).collect() }
    fn text(t: &str) -> Value { json!([{ "type": "text", "text": t }]) }
    fn home(root: &Path) -> PathBuf { root.join(".agentverse/bots/pilot") }
    fn marker(root: &Path) -> Value { std::fs::read_to_string(home(root).join(FILE)).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    fn chain(s: &Session) -> Value { std::fs::read_to_string(s.dir().join("limit-chain.json")).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    fn diary_kinds(root: &Path) -> Vec<String> { crate::botmem::day_recs(&home(root), &bots::local_date(now_ms())).into_iter().filter_map(|r| r.kind).collect() }
    /// The conversation runs on a stand-in for its engine (`cmd`), at rest. The resume names its directory: the process of the
    /// tests may have no home of its own (fs.rs `resolve_paths`).
    fn up_with(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, root: &Path, id: &str, cmd: &str) -> Arc<Session> {
        let s = mgr.get(id).unwrap();
        s.set_stand_in(Some((cmd, 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(id.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() })).unwrap();
        assert!(s.alive());
        s
    }
    fn up(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, root: &Path, id: &str) -> Arc<Session> { up_with(rt, mgr, root, id, "cat >/dev/null") }
    fn down(rt: &tokio::runtime::Runtime, all: &[&Arc<Session>]) { for s in all { rt.block_on(async { let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await, "the stand-in did not go"); }); } }
    fn end_turn(rt: &tokio::runtime::Runtime, s: &Arc<Session>) { rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 }))); }
    /// The record of conversation `id` once the end of its process is written in it (`own_run: false`): the process ended
    /// (`down`) goes on writing it a moment after its status says so — a manager opened anew is to read the last of it.
    fn settled(root: &Path, id: &str) {
        let path = root.join(".cloudos/agentd/sessions").join(id).join("meta.json");
        eventually("the record says its process ended", || std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|m| m["own_run"] == false));
    }
    fn worker_done(worker: &str, by: &str) -> bots::Signal { bots::Signal { worker: worker.into(), by: by.into(), title: "docs".into(), what: bots::What::Done, text: "ready".into(), key: format!("ev:{worker}:{}", uuid::Uuid::new_v4()) } }
    /// The service writes the bot's settings through the files route (`file_written`): `paused` — `{by, at}` or none.
    fn written(rt: &tokio::runtime::Runtime, root: &Path, paused: Option<Value>) {
        let mut v = base();
        if let Some(p) = paused { v["paused"] = p; }
        settings(root, v);
        let path = bots::settings_path(root, ID);
        rt.block_on(async { bots::file_written(&path) });
    }
    /// The waits of the bot as their file has them (botwaits.rs), and the ids of the waits in it.
    fn waits_file(root: &Path) -> Value { std::fs::read_to_string(home(root).join("items/waits.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null) }
    fn waits_ids(root: &Path) -> Option<Vec<u64>> { waits_file(root)["waits"].as_array().map(|a| a.iter().filter_map(|w| w["id"].as_u64()).collect()) }
    fn wake_of(wait: u64) -> Value { json!({ "bot_event": { "type": crate::botwaits::WAKE_EVENT, "wait": wait, "reason": "time" } }) }
    /// The line of "Stop everything" that stopped one turn and one worker.
    const STOP_LINE_1_1: &str = "The owner stopped everything: 1 turn interrupted, 1 worker stopped. The bot is paused — it starts no new turn by itself, and no new worker starts; your new message and your answer to the bot's question go through. What waits in the queues — your messages put there before the stop as well — stays there until the pause is lifted.";

    /// The owner's "Pause": the settings the service writes say `paused`, and the bot starts nothing by itself — a worker's
    /// event, the wake of a wait, the event before a compaction, another bot's message, a message the owner scheduled (the
    /// host's inbox marks it), the request a limit cut once more: each waits in the queue, spends no try and starts no
    /// process —, while the owner's word goes past them: the inbox's message, a prompt, the answer to the bot's question —
    /// and its note tells the bot it is paused, in the platform's words. The record and the panel say `pause`; the marker
    /// in the home keeps it; the feed and the diary say it once.
    #[test]
    fn a_paused_bot_holds_its_own_and_lets_the_owners_word_through() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, Some(json!({ "by": "owner", "at": at })));
        assert_eq!(held(&chat), Some(Hold { reason: Reason::Paused, until: None, stop: None }));
        assert_eq!((record(&chat)["waits_for"].as_str(), crate::botlimit::thread_state(&chat, "idle"), crate::botlimit::thread_waits_for(&chat)), (Some("pause"), "paused", json!("pause")));
        assert_eq!(marker(&root), json!({ "v": 1, "bot": ID, "by": "owner", "at": at }), "the adapter's own record of the pause it holds");
        // the panel: the pause, its conversations — neither waiting for a slot nor held by a budget
        let cx = crate::botmem::context(&c, ID).unwrap();
        let n = &cx["now"];
        assert_eq!((n["paused"].clone(), n["threads_paused"].as_u64(), n["threads_waiting"].as_u64(), n["threads_held"].as_u64()), (json!({ "by": "owner", "at": at }), Some(2), Some(0), Some(0)), "{n}");
        assert!(cx["threads"].as_array().unwrap().iter().all(|t| t["state"] == "paused" && t["waits_for"] == "pause"), "{}", cx["threads"]);
        let said: Vec<Value> = notes(&chat).into_iter().filter(|n| n["paused"] == true).collect();
        assert_eq!(said.len(), 1, "said once");
        assert_eq!(said[0]["message"].as_str(), Some("The bot is paused: it starts no new turn by itself — the workers' events, wakes, scheduled messages and other bots' messages wait in the queue; your message and your answer to the bot's question go through. No new worker starts until the pause is lifted."));
        eventually("the diary says so", || diary_kinds(&root).contains(&"paused".to_string()));
        // what is the bot's own waits — none of it reaches the engine
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        chat.queue_push_keyed(text("wake"), wake_of(1), "wait:e0:1");
        chat.queue_push_as(text("before the compaction"), json!({ "bot_event": { "type": bots::FLUSH_EVENT, "pct": 80 } }));
        chat.queue_push_as(text("Message from the bot \"Owl\":\n\nhi"), json!({ "from_bot": { "id": OWL, "name": "Owl" } }));
        chat.queue_push_keyed(text("put the report together"), json!({}), "retry:7");
        rt.block_on(async { crate::botinbox::deliver_route(&c, ID, &json!({ "n": 5, "chat": CHAT, "content": text("put off"), "kind": "scheduled" }), now_ms()) }).unwrap();
        rt.block_on(async { chat.drain_queue() });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat), Vec::<String>::new(), "nothing of the bot's own went");
        assert_eq!(qids(&chat), ["ev", "wait", "owner", "owner", "retry", "in"]);
        assert!(chat.info().queued.iter().all(|i| i.get("tries").is_none()), "no try spent");
        assert_eq!(chat.info().queued[5]["inbox"]["kind"].as_str(), Some("scheduled"), "the inbox marks a scheduled message");
        assert_eq!(crate::session::queue_summary(&chat.info().queued)[5]["inbox"].as_str(), Some("scheduled"), "the list of the queue says so in short");
        assert_eq!(crate::session::marks_of(&chat.info().queued[5]), json!({ "inbox": "scheduled" }), "and so do the marks the pause looks at");
        assert!(crate::botlimit::stuck(&chat) && !crate::botlimit::queue_moves(&chat));
        assert_eq!(chain(&chat)["due"], json!(true), "what was queued in the pause is due when it is lifted (botlimit.rs)");
        // the owner's word goes past it all: the inbox's message, with the note that says the bot is paused — and the message the
        // owner scheduled before it goes along, first
        rt.block_on(async { crate::botinbox::deliver_route(&c, ID, &json!({ "n": 6, "chat": CHAT, "content": text("what about the report?") }), now_ms()) }).unwrap();
        eventually("the owner's scheduled message goes along", || sent(&chat).len() == 1);
        let user = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap();
        assert_eq!((user["content"][0]["text"].as_str(), user["qid"].as_str()), (Some("put off"), Some("in:5")));
        end_turn(&rt, &chat);
        eventually("the owner's message goes", || sent(&chat).len() == 2);
        let user = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap();
        assert_eq!((user["content"][0]["text"].as_str(), user["qid"].as_str()), (Some("what about the report?"), Some("in:6")));
        let note = user["note"].as_str().unwrap_or("");
        assert!(note.contains(&format!("the owner paused you at {}: you start no turn by yourself — your workers' events, your wakes and other bots' messages wait in your queues until the owner lifts the pause, and no new worker starts meanwhile. This turn is the owner's word: answer it.", stamp(at))), "{note}");
        // … a prompt, and the owner's answer to the bot's question
        end_turn(&rt, &chat);
        rt.block_on(chat.prompt_as(text("and add the charts"), Value::Null)).unwrap();
        assert_eq!(sent(&chat).last().map(String::as_str), Some("and add the charts"));
        end_turn(&rt, &chat);
        let set = bots::load(&root, ID).settings;
        let asked = crate::botitems::tool(&crate::botitems::Call { look: Look { mgr: &mgr, uh: &root, set: &set, now: now_ms() }, chat: CHAT }, "ask_owner", &json!({ "question": "Which region?", "options": ["EU", "US"] })).unwrap();
        let (n, ask) = (asked["item"].as_u64().unwrap(), asked["ask"].as_u64().unwrap());
        rt.block_on(async { crate::botitems::answer_route(&c, ID, &n.to_string(), &json!({ "ask": ask, "option": 0, "request_id": "app:1" }), now_ms()) }).unwrap();
        eventually("the owner's answer goes", || sent(&chat).len() == 4);
        assert!(journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap().get("item_answer").is_some(), "the answer, marked as one");
        end_turn(&rt, &chat);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 4, "and after each turn nothing of the bot's own goes");
        assert_eq!(qids(&chat), ["ev", "wait", "owner", "owner", "retry"]);
        // a conversation of the bot without a process is not started for what the pause holds: not by an event, not by the clock
        let second = mgr.get(SECOND).unwrap();
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        assert!(bots::to_raise(&mgr, &none(), now_ms()).iter().all(|s| s.id() != SECOND && s.id() != CHAT));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!second.alive() && second.starts() == 0, "not started");
        assert_eq!((record(&second)["waits_for"].as_str(), crate::botlimit::thread_state(&second, "stopped")), (Some("pause"), "paused"));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner lifts the pause: what waited moves at once — a conversation at rest hands its queue over, one without a
    /// process is started for it — in its order; a worker the bot wrote to in the pause goes on at the next tick of the clock
    /// (what was queued in a hold is due: botlimit.rs); the marker goes; the feed and the diary say so. A wake queued in the
    /// pause says the bot was paused when it was due.
    #[test]
    fn lifting_the_pause_moves_what_waited() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, Some(json!({ "by": "owner", "at": at })));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        let second = mgr.get(SECOND).unwrap();
        second.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        // a wait of the chat whose time comes in the pause: its wake goes into the queue and waits there, and says so
        let set = bots::load(&root, ID).settings;
        let look = |now| Look { mgr: &mgr, uh: &root, set: &set, now };
        crate::botwaits::set_wait(&look(now_ms()), CHAT, &json!({ "minutes": 1 })).unwrap();
        rt.block_on(crate::botwaits::tick(&mgr, &none(), now_ms() + 2 * 60_000));
        assert_eq!(qids(&chat), ["ev", "wait"]);
        let wake = chat.info().queued[1]["content"][0]["text"].as_str().unwrap().to_string();
        assert!(wake.contains(&format!("the owner paused you at {} when it was due: the wake waited in your queue until the owner lifted the pause.\n", stamp(at))), "{wake}");
        // the bot writes to its worker in the owner's turn: queued, the worker not started, due when the pause is lifted
        let w1 = mgr.get(W1).unwrap();
        w1.set_stand_in(Some(("cat >/dev/null", 0)));
        let m = rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W1, "text": "add a section about the installation" }))).unwrap();
        assert_eq!((m["queued"].as_bool(), m["paused"].as_bool(), w1.alive()), (Some(true), Some(true), false), "{m}");
        assert!(m["note"].as_str().unwrap().starts_with("The owner paused you at "), "{m}");
        assert_eq!(chain(&w1)["due"], json!(true));
        // the clock in the pause moves nothing
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(sent(&chat).is_empty() && !second.alive() && !w1.alive(), "nothing moves while the pause holds");
        assert_eq!(marker(&root)["by"].as_str(), Some("owner"));
        // the pause lifted: the chat at rest hands over, the second conversation is started for its event
        written(&rt, &root, None);
        assert_eq!(held(&chat), None);
        eventually("the chat's event goes", || sent(&chat).len() == 1);
        assert!(sent(&chat)[0].contains("worker"), "{:?}", sent(&chat));
        eventually("the second conversation is started for its event", || second.alive() && sent(&second).len() == 1);
        assert_eq!(marker(&root), Value::Null, "the marker goes");
        assert!(notes(&chat).iter().any(|n| n["paused"] == false && n["message"] == "The pause is lifted: the bot starts turns by itself again — what waited in the queue goes."), "{:?}", notes(&chat));
        eventually("the diary says so", || diary_kinds(&root).contains(&"unpaused".to_string()));
        // in its order: the wake after the event's turn
        end_turn(&rt, &chat);
        eventually("the wake goes", || sent(&chat).len() == 2);
        assert!(sent(&chat)[1].contains("event: wait_over"), "{:?}", sent(&chat));
        // the worker: at the next tick, as at the reset of a limit
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the worker goes on with the bot's message", || w1.alive() && sent(&w1).len() == 1);
        assert!(sent(&w1)[0].starts_with("Message from the bot \"Pilot\""), "{:?}", sent(&w1));
        down(&rt, &[&chat, &second, &w1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The pause outlives a restart of the adapter: its settings and its marker are on the disk — after the restart nothing
    /// of the bot's starts a turn. Lifted while the adapter was down (the settings written without it), the first tick of
    /// the clock sees the marker and nothing that holds: what waited moves, and the marker goes.
    #[test]
    fn the_pause_outlives_a_restart_of_the_adapter() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        down(&rt, &[&chat]);
        settled(&root, CHAT);
        // the restart: nothing in memory
        let mgr = opened_anew(&root);
        let chat = mgr.get(CHAT).unwrap();
        assert_eq!(held(&chat).map(|h| h.reason), Some(Reason::Paused), "read from the settings");
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!chat.alive() && sent(&chat).is_empty(), "nothing started");
        assert_eq!(qids(&chat), ["ev", "ev"]);
        // lifted while the adapter was down: the settings say nothing of a pause, the marker says there was one
        settings(&root, base());
        let mgr = opened_anew(&root);
        let chat = mgr.get(CHAT).unwrap();
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        assert_eq!(held(&chat), None);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the chat is started for what waited", || chat.alive() && sent(&chat).len() == 1);
        assert_eq!(marker(&root), Value::Null);
        assert!(notes(&chat).iter().any(|n| n["paused"] == false));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A paused bot: `start_worker` is refused in words — nothing is started —, and its message to a worker at work waits
    /// in the worker's queue: the worker ends its turn, and then its queue waits too.
    #[test]
    fn a_paused_bot_starts_no_worker_and_its_message_waits() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let _chat = up(&rt, &mgr, &root, CHAT);
        let w2 = up(&rt, &mgr, &root, W2);
        rt.block_on(w2.prompt_as(text("Task from the bot \"Pilot\": tests"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        assert_eq!(w2.status(), Status::Working);
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let before = bots::bot_workers(&mgr, ID).len();
        let no = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "docs", "task": "write the docs" }))).unwrap_err();
        assert!(no.starts_with("The owner paused you at ") && no.ends_with(": no new worker starts until the owner lifts the pause. Tell the owner what you would start it for: the owner lifts the pause, or does it."), "{no}");
        assert_eq!(bots::bot_workers(&mgr, ID).len(), before, "nothing started");
        // a message to the worker at work: in its queue; its turn ends, and the message waits
        let m = rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W2, "text": "and the integration ones as well" }))).unwrap();
        assert_eq!((m["queued"].as_bool(), m["paused"].as_bool()), (Some(true), Some(true)), "{m}");
        end_turn(&rt, &w2);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((sent(&w2).len(), w2.queue_len()), (1, 1), "the turn was its own; the message waits");
        // the owner's own word to the worker goes
        rt.block_on(w2.prompt_as(text("the owner: stop, the unit tests first"), Value::Null)).unwrap();
        eventually("the owner's word reaches the worker", || sent(&w2).len() == 2);
        down(&rt, &[&w2, &_chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The settings the service writes, through the files route, with fields of the test's own over `base()`.
    fn written_with(rt: &tokio::runtime::Runtime, root: &Path, more: Value) {
        let mut v = base();
        for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); }
        settings(root, v);
        let path = bots::settings_path(root, ID);
        rt.block_on(async { bots::file_written(&path) });
    }
    /// Both workers work in one copy of the repository of the bot's (botcopies.rs): its record in the bot's home, their records
    /// there; the workspace opened anew.
    fn in_one_copy(root: &Path) -> Arc<Manager> {
        let path = root.join("orbit/.worktrees/w-docs");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(home(root).join(crate::botcopies::RECORD), json!({ "v": 1, "copies": [{ "name": "w-docs", "path": path, "repo": root.join("orbit"), "branch": "bot/pilot/w-docs", "base": "0123456789abcdef", "title": "docs", "bot": ID, "created_at": 1 }] }).to_string()).unwrap();
        for w in [W1, W2] {
            let m = root.join(".cloudos/agentd/sessions").join(w).join("meta.json");
            let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&m).unwrap()).unwrap();
            v["cwd"] = json!(path);
            std::fs::write(&m, v.to_string()).unwrap();
        }
        opened_anew(root)
    }
    /// The bot's day spent: a turn of its chat costs $2 (the owner's word: it goes in the pause too).
    fn spend_the_day(rt: &tokio::runtime::Runtime, chat: &Arc<Session>) {
        rt.block_on(chat.prompt_as(text("work it out"), Value::Null)).unwrap();
        rt.block_on(chat.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 2.0 })));
    }

    /// The bot's message to its worker in the pause goes past what a message without the pause goes past, and is refused in
    /// the same words: the owner's "workers at once" at work, the copy another worker works in, the day budget used up.
    /// Only past them it waits in the queue.
    #[test]
    fn a_message_to_a_worker_in_the_pause_is_refused_as_without_it() {
        let rt = rt();
        let root = tmp();
        workspace(&root);
        let mgr = in_one_copy(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let w1 = up(&rt, &mgr, &root, W1);
        rt.block_on(w1.prompt_as(text("Task from the bot \"Pilot\": docs"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        assert_eq!(w1.status(), Status::Working);
        let write = |t: &str| rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W2, "text": t })));
        // "workers at once": 1, and one at work — without the pause, then in it
        written_with(&rt, &root, json!({ "max_workers": 1 }));
        let without = write("and the integration tests").unwrap_err();
        assert!(without.starts_with("1 of 1 workers are at work already"), "{without}");
        written_with(&rt, &root, json!({ "max_workers": 1, "paused": { "by": "owner", "at": now_ms() } }));
        assert_eq!(write("and the integration tests").unwrap_err(), without, "the same words in the pause");
        // the copy: the other worker works in it
        written_with(&rt, &root, json!({ "paused": { "by": "owner", "at": now_ms() } }));
        let no = write("and the integration tests").unwrap_err();
        assert_eq!(no, format!("Your copy w-docs, where this worker works, is in use by your worker {}, which works in it now: wait for it, or write to it instead — one worker at a time in a copy.", &W1[..8]));
        // the day budget used up
        written_with(&rt, &root, json!({ "budget_day_usd": 1.0, "paused": { "by": "owner", "at": now_ms() } }));
        spend_the_day(&rt, &chat);
        let no = write("and the integration tests").unwrap_err();
        assert!(no.starts_with("the day budget is used up: $2.00 of $1.00 spent since midnight"), "{no}");
        // nothing of it waits anywhere
        assert_eq!((mgr.get(W2).unwrap().queue_len(), mgr.get(W2).unwrap().alive()), (0, false));
        down(&rt, &[&w1, &chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the pause held for a worker goes on, once it is lifted, past what a message's start goes past: the owner lowered
    /// "workers at once" meanwhile — it is not started, and the bot hears why in words of the pause; the day budget used up
    /// meanwhile puts it off until midnight — in words of the budget, not of a limit that never was.
    #[test]
    fn what_the_pause_held_for_a_worker_goes_on_within_the_limits_and_says_so() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let w2 = mgr.get(W2).unwrap();
        w2.set_stand_in(Some(("cat >/dev/null", 0)));
        // (what the bots hear is kept for the whole process: this test's part of it)
        let heard = bots::sent_of(W2).len();
        let paused = |more: Value| { let mut v = json!({ "paused": { "by": "owner", "at": now_ms() } }); for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); } v };
        // in the pause: the message to W2 waits, W1 is at work (the owner's word to it goes)
        written_with(&rt, &root, paused(json!({ "max_workers": 2 })));
        let m = rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W2, "text": "finish the tests" }))).unwrap();
        assert_eq!((m["queued"].as_bool(), m["paused"].as_bool(), chain(&w2)["due"].as_bool(), chain(&w2)["paused"].as_bool()), (Some(true), Some(true), Some(true), Some(true)), "{m}");
        let w1 = up(&rt, &mgr, &root, W1);
        rt.block_on(w1.prompt_as(text("the owner: finish the documentation"), Value::Null)).unwrap();
        // the owner lowers "workers at once", then lifts the pause
        written_with(&rt, &root, paused(json!({ "max_workers": 1 })));
        written_with(&rt, &root, json!({ "max_workers": 1 }));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        let told: Vec<bots::Signal> = bots::sent_of(W2).into_iter().skip(heard).filter(|s| matches!(s.what, bots::What::Halted(_))).collect();
        assert_eq!(told.iter().map(|s| match &s.what { bots::What::Halted(h) => (h.reason, h.limit), _ => unreachable!() }).collect::<Vec<_>>(), [("max_workers", false)]);
        let said = bots::event_text(&told[0]);
        assert!(said.contains("what happened: does not go on with what waited in its queue while the owner had paused you: 1 of 1 workers are at work already\nwhat comes next: it does not start by itself") && !said.contains("usage limit"), "{said}");
        assert_eq!((w2.alive(), w2.queue_len(), chain(&w2).get("due").cloned()), (false, 1, None), "not started, the message waits, nothing due");
        // the day budget: what waited for the pause is put off until midnight, in words of the budget
        end_turn(&rt, &w1);
        eventually("the worker done stops", || !w1.alive());
        written_with(&rt, &root, paused(json!({ "max_workers": 2, "budget_day_usd": 1.0 })));
        rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W2, "text": "and the linter too" }))).unwrap();
        spend_the_day(&rt, &chat);
        written_with(&rt, &root, json!({ "max_workers": 2, "budget_day_usd": 1.0 }));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        let midnight = crate::botwaits::next_midnight(now_ms());
        let put_off: Vec<bots::Signal> = bots::sent_of(W2).into_iter().skip(heard).filter(|s| matches!(s.what, bots::What::DayHeld(..))).collect();
        assert_eq!(put_off.iter().map(|s| s.what.clone()).collect::<Vec<_>>(), [bots::What::DayHeld(midnight, false)]);
        let said = bots::event_text(&put_off[0]);
        assert!(said.contains("what happened: the owner has lifted the pause, but your day budget is used up: what you wrote to it meanwhile waits in its queue\nwhat comes next: the worker goes on by itself at ") && said.contains("with what waits in its queue") && !said.contains("usage limit"), "{said}");
        assert!(!w2.alive());
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A pause put while the workspace was stopped holds from the first second of its start: after the adapter's start what the
    /// bot starts by itself — what a pause would hold — waits for its settings: the service's write of them through the files
    /// route, or its word that the workspace's settings are fresh (`POST /v1/bots/fresh`); two minutes at most, then the files
    /// are as they are. The owner's word goes meanwhile, and the record says `settings`. Here the settings say no pause: what
    /// waited moves once they are known.
    #[test]
    fn after_the_start_the_bots_own_moves_wait_for_its_settings() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let app = router::<()>(ctx(&root, &mgr));
        let chat = up(&rt, &mgr, &root, CHAT);
        let fresh = || rt.block_on(crate::botmem::tests::ask(&app, "POST", "/v1/bots/fresh", None));
        // the start: a worker's event waits; the owner's word goes
        starting(&root, now_ms());
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(sent(&chat).is_empty(), "the event waits for the settings");
        assert_eq!((record(&chat)["waits_for"].as_str(), crate::botlimit::thread_state(&chat, "idle")), (Some("settings"), "waiting_settings"));
        rt.block_on(chat.prompt_as(text("how are things?"), Value::Null)).unwrap();
        eventually("the owner's word goes", || sent(&chat).len() == 1);
        end_turn(&rt, &chat);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 1, "and the event still waits");
        // the service writes the bot's settings: it goes
        written(&rt, &root, None);
        eventually("the event goes once the settings are written", || sent(&chat).len() == 2);
        end_turn(&rt, &chat);
        // started again: the service's word that the settings are fresh
        starting(&root, now_ms());
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 2);
        assert_eq!(fresh(), (200, json!({ "fresh": true, "waited": true })));
        eventually("the event goes once the settings are said fresh", || sent(&chat).len() == 3);
        end_turn(&rt, &chat);
        // started again, and nothing is said: two minutes on, the clock lets it go
        starting(&root, now_ms());
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 3, "within the two minutes it waits");
        rt.block_on(bots::tick(&mgr, &none(), now_ms() + FRESH_WAIT_MS + 1));
        eventually("the event goes two minutes after the start", || sent(&chat).len() == 4);
        assert_eq!(fresh(), (200, json!({ "fresh": true, "waited": false })), "nothing waits any more");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and settings written after the start that say a pause go on holding by it: the wait for them is over, the pause is not.
    #[test]
    fn settings_written_after_the_start_with_a_pause_hold_by_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        starting(&root, now_ms());
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!((sent(&chat).len(), record(&chat)["waits_for"].as_str()), (0, Some("pause")));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker the bot starts in the moment of "Stop everything" does not run: its start looked at the pause before the stop
    /// came and waits for the lock of the starts (held here, as a checkout of a copy or another start holds it); the stop
    /// answers; the start, let go, looks at the pause again under that lock — refused in words: no worker, no task anywhere.
    #[test]
    fn a_worker_started_in_the_moment_of_stop_all_does_not_run() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let app = router::<()>(c.clone());
        let chat = up(&rt, &mgr, &root, CHAT);
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let before = bots::bot_workers(&mgr, ID).len();
        let starts = bots::START.get_or_init(|| tokio::sync::Mutex::new(()));
        let held_up = rt.block_on(starts.lock());
        let call = { let c = c.clone(); rt.spawn(async move { bots::call(&c, CHAT, "start_worker", &json!({ "title": "deploy", "task": "roll the release out to prod" })).await }) };
        // the start has looked at the pause (there is none yet) and waits for the lock of the starts
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None));
        assert_eq!((code, v["workers"].clone()), (200, json!([])), "{v}");
        drop(held_up);
        let no = rt.block_on(call).unwrap().unwrap_err();
        assert!(no.starts_with("The owner stopped everything at ") && no.ends_with(" while the worker was being started: it did not start. No new worker starts until the owner lifts the pause; tell the owner what you would start it for."), "{no}");
        assert_eq!(bots::bot_workers(&mgr, ID).len(), before, "no worker");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and a worker that starts after "Stop everything" took its list of the workers — here one raised while the stop waits for
    /// a turn that does not answer its interrupt — is stopped too, after the tail.
    #[test]
    fn stop_all_stops_a_worker_that_started_meanwhile() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let app = router::<()>(ctx(&root, &mgr));
        // (its engine never answers the interrupt: the stop waits for it)
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(chat.status(), Status::Working);
        let w2 = mgr.get(W2).unwrap();
        w2.set_stand_in(Some(("cat >/dev/null", 0)));
        let stop = { let app = app.clone(); rt.spawn(async move { crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None).await }) };
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert!(!w2.alive());
        rt.block_on(mgr.create(CreateOpts { resume: Some(W2.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() })).unwrap();
        let (code, v) = rt.block_on(stop).unwrap();
        assert_eq!((code, v["workers"].clone(), v["asked"].clone()), (200, json!([W2]), json!([CHAT])), "{v}");
        assert!(!w2.alive(), "stopped");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker "Stop everything" stopped in its turn stands, after the pause is lifted too, and its bot hears of it: the bot's
    /// message queued behind that turn before the stop waits in its queue; the bot hears `worker_failed` with the reason
    /// `stopped_by_owner` — the event waits in its chat's queue for the pause and comes once it is lifted; the lifting moves the
    /// conversations and says the workers stand; the bot's message starts the worker again, what waited first.
    #[test]
    fn a_worker_stop_all_stopped_stands_and_its_bot_hears_of_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let app = router::<()>(c.clone());
        let chat = up(&rt, &mgr, &root, CHAT);
        let w1 = up(&rt, &mgr, &root, W1);
        let heard = bots::sent_of(W1).len();
        rt.block_on(w1.prompt_as(text("Task from the bot \"Pilot\": docs"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        assert_eq!(w1.status(), Status::Working);
        // the bot writes to its worker at work, before any pause: queued behind its turn
        let m = rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W1, "text": "and the section about the installation" }))).unwrap();
        assert_eq!((m["queued"].as_bool(), m.get("paused")), (Some(true), None), "{m}");
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None));
        assert_eq!((code, v["workers"].clone()), (200, json!([W1])), "{v}");
        assert!(!w1.alive() && w1.queue_len() == 1);
        // the bot hears of it: `worker_failed`, the owner's stop; delivered, the event waits in the chat's queue for the pause
        eventually("the stop is told", || bots::sent_of(W1).iter().skip(heard).any(|s| s.what == bots::What::Stopped));
        let sig = bots::sent_of(W1).into_iter().skip(heard).find(|s| s.what == bots::What::Stopped).unwrap();
        let said = bots::event_text(&sig);
        assert!(said.contains("what happened: was stopped by the owner: the owner stopped everything (“Stop everything”) and paused you\nwhat comes next: it does not start again by itself"), "{said}");
        rt.block_on(bots::deliver(&mgr, &none(), sig));
        assert_eq!(chat.info().queued.iter().map(|i| i["bot_event"]["reason"].as_str().map(str::to_string)).collect::<Vec<_>>(), [Some("stopped_by_owner".to_string())]);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(sent(&chat).is_empty(), "it waits for the pause");
        // the pause lifted: the chat's event goes, the worker stands with the bot's message, and the feed says so
        written(&rt, &root, None);
        eventually("the event goes", || sent(&chat).len() == 1);
        assert!(notes(&chat).iter().any(|n| n["paused"] == false && n["message"] == LIFTED_STOP.now()), "{:?}", notes(&chat));
        for _ in 0..3 { rt.block_on(bots::tick(&mgr, &none(), now_ms())); }
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!((w1.alive(), w1.queue_len(), sent(&w1).len()), (false, 1, 1), "the worker stands, its message waits");
        // the bot writes to it: it starts again, and what waited goes first
        end_turn(&rt, &chat);
        rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W1, "text": "and the FAQ" }))).unwrap();
        eventually("the worker goes on with what waited", || w1.alive() && sent(&w1).len() == 2);
        assert_eq!(sent(&w1)[1], "Message from the bot \"Pilot\":\n\nand the section about the installation");
        down(&rt, &[&chat, &w1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker the owner paused the bot under while it was starting — past the look under the lock of the starts, before its
    /// task went — stops, and its task waits in its queue, as the bot's word (`from_bot`): after "Pause" it goes on when the
    /// pause is lifted, after "Stop everything" a message starts it. The moment itself is not to be caught from outside:
    /// `started_paused` is called here as `start_worker` calls it. A task that goes is the bot's word too.
    #[test]
    fn a_worker_paused_before_its_task_stops_with_the_task_in_its_queue() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let _chat = up(&rt, &mgr, &root, CHAT);
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        // no pause: the task goes, marked as the bot's
        let started = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "docs", "task": "write the documentation" }))).unwrap();
        let w = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        eventually("the task goes", || sent(&w).len() == 1);
        assert_eq!(journal(&w).into_iter().find(|e| e["kind"] == "user").unwrap()["from_bot"]["id"], ID, "the task is the bot's word");
        let set = bots::load(&root, ID).settings;
        let task = text("Task from the bot \"Pilot\": tests");
        for (p, goes) in [(json!({ "by": "owner", "at": now_ms() }), true), (json!({ "by": "stop_all", "at": now_ms() }), false)] {
            let w2 = up(&rt, &mgr, &root, W2);
            written(&rt, &root, Some(p));
            let no = rt.block_on(async { crate::botpause::started_paused(&w2, &task, &bots::from_bot(&set), &root, &set) }).expect("paused");
            assert!(no.contains(&format!("while worker {} was starting: it is stopped, and its task waits in its queue — ", &W2[..8])), "{no}");
            assert!(rt.block_on(w2.wait_exit(std::time::Duration::from_secs(7))), "stopped");
            assert_eq!((w2.queue_len(), w2.info().queued[0]["from_bot"]["id"].as_str(), sent(&w2).len()), (1, Some(ID), 0), "the task waits, as the bot's word");
            assert_eq!(crate::botlimit::paused(&w2), goes, "after “Pause” it goes on by itself, after “Stop everything” not: {no}");
            written(&rt, &root, None);
            assert!(w2.queue_remove(w2.info().queued[0]["id"].as_str().unwrap()));
        }
        down(&rt, &[&w, &_chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// "Stop everything", through the adapter's route: the pause first — the marker with the stop on the disk, in force while
    /// the settings say nothing of it yet —; the turn of the chat interrupted (the engine answers the interrupt, and the turn
    /// ends); the worker at work stopped, the worker paused at its limit called off (it goes on by itself no more, at work no
    /// more), the continuation of a conversation cut by the limit still due (the conversations are the bot itself: it goes
    /// once the pause is lifted); every queue kept. An event that comes after starts no turn. The feed and the diary say what
    /// was stopped. The service's write of the settings with the pause ends the stop of the marker — the pause holds by the
    /// settings —, and one without it lifts it.
    #[test]
    fn stop_all_puts_the_pause_first_and_stops_what_runs_keeping_the_queues() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let app = router::<()>(c.clone());
        let chat = up_with(&rt, &mgr, &root, CHAT, ANSWERS);
        rt.block_on(chat.prompt_as(text("put together a report on the release"), Value::Null)).unwrap();
        assert_eq!(chat.status(), Status::Working);
        // the second conversation, cut by the limit of its account: its continuation is due at the reset
        let second = up(&rt, &mgr, &root, SECOND);
        rt.block_on(second.prompt_as(text("check the build"), Value::Null)).unwrap();
        // (a window of one model: the cut holds no other conversation on the account — botlimit.rs `one_model`)
        let resets = now_ms() / 1000 + 3600;
        rt.block_on(second.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": resets } })));
        rt.block_on(second.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
        assert_eq!(chain(&second)["due"], json!(true));
        // a worker at work, and one stopped at its limit with its continuation due
        let w1 = up(&rt, &mgr, &root, W1);
        rt.block_on(w1.prompt_as(text("Task from the bot \"Pilot\": docs"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        assert_eq!(w1.status(), Status::Working);
        let w2 = up(&rt, &mgr, &root, W2);
        rt.block_on(w2.prompt_as(text("Task from the bot \"Pilot\": tests"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        rt.block_on(w2.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": resets } })));
        rt.block_on(w2.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
        assert!(rt.block_on(w2.wait_exit(std::time::Duration::from_secs(7))), "stopped at its limit (3A)");
        assert_eq!((chain(&w2)["due"].clone(), bots::working(std::slice::from_ref(&w2))), (json!(true), 1));
        let queued_before = (chat.queue_len(), second.queue_len(), w2.queue_len());
        // "Stop everything"
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None));
        assert_eq!(code, 200, "{v}");
        assert_eq!((v["paused"]["by"].as_str(), v["interrupted"].clone(), v["asked"].clone(), v["workers"].clone(), v["continuations"].as_u64(), v["waited"].as_u64()), (Some("stop_all"), json!([CHAT]), json!([]), json!([W1]), Some(1), Some(0)), "{v}");
        assert_eq!(v["queued"].as_u64(), Some((queued_before.0 + queued_before.1 + queued_before.2) as u64));
        // the pause: in force by the marker alone — the settings say nothing of it yet
        assert_eq!((marker(&root)["by"].as_str(), marker(&root)["stop"].as_bool()), (Some("stop_all"), Some(true)));
        assert!(bots::load(&root, ID).settings.paused.is_none());
        assert_eq!(held(&chat).map(|h| h.reason), Some(Reason::Paused));
        // the turn was interrupted, and is over; the workers stand; the continuations are called off; the queues are whole
        assert!(journal(&chat).iter().any(|e| e["kind"] == "interrupt"));
        eventually("the chat's turn is over", || chat.status() == Status::Idle);
        assert!(!w1.alive() && !w2.alive());
        assert_eq!((chain(&w2)["off"].clone(), chain(&w2).get("due").cloned(), bots::working(std::slice::from_ref(&w2))), (json!(true), None, 0), "called off: at work no more");
        assert_eq!(chain(&second)["due"], json!(true), "the conversation's continuation stays due: {}", chain(&second));
        assert_eq!((chat.queue_len(), second.queue_len(), w2.queue_len()), queued_before);
        assert!(w2.info().queued[0]["qid"].as_str().is_some_and(|q| q.starts_with("retry:")), "what the limit cut waits at the head");
        // the feed and the diary
        let stop = notes(&chat).into_iter().find(|n| n["by"] == "stop_all").expect("the stop's line");
        assert_eq!(stop["message"].as_str(), Some(STOP_LINE_1_1));
        eventually("the diary says so", || diary_kinds(&root).contains(&"stopped_all".to_string()));
        // … and of the worker whose continuation the route called off (the path of the route itself)
        eventually("the line of the continuation called off", || diary_kinds(&root).contains(&"limit_called_off".to_string()));
        let off: Vec<(Option<String>, Value)> = crate::botmem::day_recs(&root.join(".agentverse/bots/pilot"), &bots::local_date(now_ms())).into_iter().filter(|r| r.kind.as_deref() == Some("limit_called_off")).map(|r| (r.reference, r.data["by"].clone())).collect();
        assert_eq!(off, [(Some(W2.to_string()), json!("stop_all"))]);
        // an event now starts no turn
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 1, "only the request of before");
        // the service writes the pause into the settings: the stop of the marker is over, the pause holds by the settings
        written(&rt, &root, Some(json!({ "by": "stop_all", "at": v["paused"]["at"] })));
        assert_eq!((marker(&root)["stop"].as_bool(), held(&chat).map(|h| h.reason)), (None, Some(Reason::Paused)));
        assert_eq!(notes(&chat).iter().filter(|n| n["paused"] == true).count(), 1, "the stop said it already");
        // … and lifts it: the event goes
        written(&rt, &root, None);
        eventually("the event goes", || sent(&chat).len() == 2);
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// "Stop everything" holds the owner's word queued before it too: the owner queued the next step while the bot worked — the
    /// app's queue (main.rs `session_queue`), no marks —, pressed the stop, and the interrupted turn's end hands nothing over:
    /// the message waits in the queue, no turn begins. A message of the host's inbox whose record was written before the stop
    /// waits too, whenever it is delivered; one of a service of before (no time of its record) is the word of when it is
    /// queued. What the owner writes after the stop goes, and its note says the earlier ones wait. The pause lifted, what
    /// waited goes, in its order.
    #[test]
    fn stop_all_holds_the_owners_word_queued_before_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let app = router::<()>(c.clone());
        let chat = up_with(&rt, &mgr, &root, CHAT, ANSWERS);
        rt.block_on(chat.prompt_as(text("put together a report on the release"), Value::Null)).unwrap();
        assert_eq!(chat.status(), Status::Working);
        // the owner queues the next step while the bot works
        chat.queue_push(text("and then roll the release out to prod"));
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None));
        assert_eq!((code, v["interrupted"].clone()), (200, json!([CHAT])), "{v}");
        let at = v["paused"]["at"].as_u64().unwrap();
        eventually("the interrupted turn is over", || chat.status() == Status::Idle);
        std::thread::sleep(std::time::Duration::from_millis(300));
        // what the owner queued before the stop waits: no turn begins
        assert_eq!((sent(&chat), chat.queue_len(), chat.status()), (vec!["put together a report on the release".to_string()], 1, Status::Idle));
        assert!(crate::botlimit::stuck(&chat) && !crate::botlimit::queue_moves(&chat));
        // the owner's word after the stop goes past it; its note says what waits
        rt.block_on(chat.prompt_as(text("stop, roll nothing out"), Value::Null)).unwrap();
        eventually("the owner's new word goes", || sent(&chat).len() == 2);
        assert_eq!(sent(&chat)[1], "stop, roll nothing out");
        let note = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap()["note"].as_str().unwrap_or("").to_string();
        assert!(note.contains("and paused you: you start no turn by yourself") && note.contains("the owner's messages queued before the stop wait there too. This turn is the owner's word: answer it."), "{note}");
        end_turn(&rt, &chat);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((sent(&chat).len(), chat.queue_len()), (2, 1), "after that turn the earlier one still waits");
        // the host's inbox: the record written before the stop waits; one of a service of before goes
        let deliver = |n: u64, t: &str, at: Option<u64>| { let mut b = json!({ "n": n, "chat": CHAT, "content": text(t) }); if let Some(a) = at { b["at"] = json!(a); } rt.block_on(async { crate::botinbox::deliver_route(&c, ID, &b, now_ms()) }).unwrap() };
        assert_eq!(deliver(7, "and update the changelog", Some(at - 1000))["state"], "queued");
        assert_eq!(chat.info().queued[1]["inbox"]["at"].as_u64(), Some(at - 1000), "the item knows when its record was written");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 2, "written before the stop: it waits");
        deliver(8, "what about the tests?", None);
        eventually("one of a service of before goes", || sent(&chat).len() == 3);
        assert_eq!(sent(&chat)[2], "what about the tests?");
        end_turn(&rt, &chat);
        assert_eq!(qids(&chat), ["owner", "in"]);
        // the pause lifted: what waited goes, in its order
        written(&rt, &root, None);
        eventually("the owner's queued message goes", || sent(&chat).len() == 4);
        assert_eq!(sent(&chat)[3], "and then roll the release out to prod");
        end_turn(&rt, &chat);
        eventually("then the inbox's", || sent(&chat).len() == 5);
        assert_eq!(sent(&chat)[4], "and update the changelog");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The continuation of a conversation "Stop everything" found due stays due — the conversations are the bot itself —, and
    /// goes once the pause is lifted, by the lifting itself, not at some tick after it; a conversation without a process, quiet
    /// for more than a day (the clock raises none such), whose queue holds that continuation alone, is started for it too.
    #[test]
    fn a_conversations_continuation_goes_once_the_stop_is_lifted() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let app = router::<()>(ctx(&root, &mgr));
        let chat = up(&rt, &mgr, &root, CHAT);
        let second = mgr.get(SECOND).unwrap();
        second.set_stand_in(Some(("cat >/dev/null", 0)));
        assert!(now_ms().saturating_sub(second.active_ms()) > 86_400_000, "quiet for more than a day: the clock raises it not");
        // the request a limit cut at the head of its queue, as the cut puts it (botlimit.rs `turn_end`); queued in a pause — due
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        second.queue_push_first_keyed(text("check the build"), json!({}), "retry:7");
        assert_eq!(chain(&second)["due"], json!(true));
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None));
        assert_eq!((code, v["continuations"].as_u64()), (200, Some(0)), "{v}");
        assert_eq!(chain(&second)["due"], json!(true), "the conversation's continuation stays due");
        // lifted: it goes by the lifting itself — the conversation started for it
        written(&rt, &root, None);
        eventually("the continuation goes once the pause is lifted", || second.alive() && sent(&second) == ["check the build"]);
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A settings write that does not say the pause after the stop is the service's word too (the owner lifted it before the
    /// pause reached the settings): the stop's marker holds no more.
    #[test]
    fn a_stop_ends_with_the_next_write_of_the_settings() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let app = router::<()>(ctx(&root, &mgr));
        let chat = mgr.get(CHAT).unwrap();
        let (code, _) = rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None));
        assert_eq!(code, 200);
        assert!(held(&chat).is_some());
        // a tick in between does not end it: only the service's write does
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert!(held(&chat).is_some() && marker(&root)["stop"] == true);
        written(&rt, &root, None);
        assert!(held(&chat).is_none() && marker(&root).is_null());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The race of "Stop everything": a message chosen to go just before the pause came — the look before the lock of the
    /// queue saw no pause — and taken under the lock after it: it does not reach the engine. The lock of what is on its way
    /// is held here between the two, as the scheduler may hold that thread.
    #[test]
    fn a_message_chosen_before_the_pause_and_taken_after_it_does_not_go() {
        let rt = Arc::new(rt());
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        chat.queue_push_keyed(text("worker event"), json!({ "bot_event": { "type": "worker_done", "worker": W1 } }), "ev:w1:1");
        let held_up = chat.flight_guard();
        let (rt2, chat2) = (rt.clone(), chat.clone());
        let drain = std::thread::spawn(move || rt2.block_on(async { chat2.drain_queue() }));
        // the drain has looked (no pause) and waits for the lock
        std::thread::sleep(std::time::Duration::from_millis(300));
        written(&rt, &root, Some(json!({ "by": "stop_all", "at": now_ms() })));
        drop(held_up);
        drain.join().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(sent(&chat).is_empty(), "the event did not go: {:?}", sent(&chat));
        assert_eq!((chat.queue_len(), chat.in_flight()), (1, 0));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and so does the owner's word queued before "Stop everything" (one rule in `passes` and in `lets_go`): chosen to go with no
    /// pause in sight, taken after the stop — it stays in the queue.
    #[test]
    fn an_owners_message_chosen_before_the_stop_and_taken_after_it_does_not_go() {
        let rt = Arc::new(rt());
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        chat.queue_push(text("roll the release out"));
        let held_up = chat.flight_guard();
        let (rt2, chat2) = (rt.clone(), chat.clone());
        let drain = std::thread::spawn(move || rt2.block_on(async { chat2.drain_queue() }));
        std::thread::sleep(std::time::Duration::from_millis(300));
        written(&rt, &root, Some(json!({ "by": "stop_all", "at": now_ms() })));
        drop(held_up);
        drain.join().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(sent(&chat).is_empty(), "the owner's word of before the stop did not go: {:?}", sent(&chat));
        assert_eq!((chat.queue_len(), chat.in_flight()), (1, 0));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner ends a wait: through the adapter's route — the wait is over with the reason `owner`, by the owner, its wake
    /// out of the queue and its id among the taken ones, so the clock does not queue it again; the bot reads it on its item and
    /// in the note of its next turn. The "×" of a wake in a queue does the same (the clock put the wake back within 15 s). A
    /// wait that is not there: `ended: false`; the shapes of the route.
    #[test]
    fn the_owner_ends_a_wait_and_the_clock_queues_its_wake_no_more() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let app = router::<()>(c.clone());
        let chat = up(&rt, &mgr, &root, CHAT);
        // the chat in a turn: a wake waits in its queue
        rt.block_on(chat.prompt_as(text("wait for the build"), Value::Null)).unwrap();
        let set = bots::load(&root, ID).settings;
        let look = |now| Look { mgr: &mgr, uh: &root, set: &set, now };
        let call = |name: &str, args: Value| crate::botitems::tool(&crate::botitems::Call { look: look(now_ms()), chat: CHAT }, name, &args);
        let n = call("add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let w = crate::botwaits::set_wait(&look(now_ms()), CHAT, &json!({ "minutes": 1, "item": n })).unwrap()["wait"].as_u64().unwrap();
        // the next turn: its note tells the item and its wait (what the next note is compared with)
        end_turn(&rt, &chat);
        rt.block_on(chat.prompt_as(text("how is the build?"), Value::Null)).unwrap();
        assert!(journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap()["note"].as_str().is_some_and(|n| n.contains("#1 waiting")));
        let t = now_ms();
        rt.block_on(crate::botwaits::tick(&mgr, &none(), t + 2 * 60_000));
        assert_eq!(qids(&chat), ["wait"]);
        let key = chat.info().queued[0]["qid"].as_str().unwrap().to_string();
        let wake_id = chat.info().queued[0]["id"].clone();
        let epoch = key.split(':').nth(1).unwrap().to_string();
        // the route: shapes and refusals
        let end = |wait: &str, body: Value| rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/waits/{wait}/end"), Some(body)));
        assert_eq!(end("0", json!({})).0, 404);
        assert_eq!(end("12345678901234567", json!({})).0, 404);
        assert_eq!(end("x1", json!({})).0, 404);
        assert_eq!(end(&w.to_string(), json!({ "epoch": "../x" })).0, 400);
        assert_eq!(rt.block_on(crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/ffffffffffff/waits/{w}/end"), Some(json!({})))).0, 404);
        assert_eq!(end(&(w + 100).to_string(), json!({})), (200, json!({ "wait": w + 100, "ended": false })));
        assert_eq!(end(&w.to_string(), json!({ "epoch": "beef" })), (200, json!({ "wait": w, "ended": false })), "another store's");
        // ended
        let (code, v) = end(&w.to_string(), json!({ "epoch": epoch }));
        assert_eq!((code, v.clone()), (200, json!({ "wait": w, "ended": true, "chat": CHAT, "wake": "removed", "item": n })));
        assert!(chat.queue_len() == 0 && chat.queue_holds(&key) == Some(true), "out of the queue, its id among the taken ones");
        // … and the journal of its conversation says it left the queue, unsent: a view of the conversation open anywhere drops it
        // from its queue by it, whoever pressed "×" where (the answer carries no queue)
        let gone: Vec<Value> = journal(&chat).into_iter().filter(|e| e["kind"] == "unqueued" && e["id"] == wake_id).collect();
        assert_eq!((gone.len(), gone.first().and_then(|e| e.get("sent")).cloned()), (1, None), "{gone:?}");
        let store: Value = serde_json::from_str(&std::fs::read_to_string(home(&root).join("items/items.json")).unwrap()).unwrap();
        let item = store["items"].as_array().unwrap().iter().find(|i| i["n"] == n).unwrap().clone();
        assert_eq!((item["status"].as_str(), item["wait"].clone(), item["last"]["kind"].as_str(), item["last"]["by"].as_str()), (Some("working"), Value::Null, Some("wait_over"), Some("owner")));
        let ev: Value = std::fs::read_to_string(home(&root).join("items/events.jsonl")).unwrap().lines().last().map(|l| serde_json::from_str(l).unwrap()).unwrap();
        assert_eq!((ev["kind"].as_str(), ev["by"].as_str(), ev["data"]["reason"].as_str()), (Some("wait_over"), Some("owner"), Some("owner")));
        // the clock: no wake again
        rt.block_on(crate::botwaits::tick(&mgr, &none(), t + 3 * 60_000));
        assert_eq!(chat.queue_len(), 0, "the clock does not queue it again");
        // the bot reads it in the note of its next turn
        let note = crate::botitems::note_for(Some(&mgr), &root, &chat, now_ms()).map(|n| n.text).unwrap_or_default();
        assert!(note.contains(&format!("the owner ended your wait on #{n} \"Ship the fix\": nothing wakes it any more")), "{note}");
        // the "×" of a wake in the queue: a wait without an item
        let w2 = crate::botwaits::set_wait(&look(now_ms()), CHAT, &json!({ "minutes": 1 })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(crate::botwaits::tick(&mgr, &none(), t + 4 * 60_000));
        let wake = chat.info().queued.into_iter().find(|i| i["bot_event"]["wait"] == w2).expect("its wake in the queue");
        assert!(chat.queue_remove(wake["id"].as_str().unwrap()));
        eventually("its wait is over", || waits_ids(&root).is_some_and(|ids| !ids.contains(&w2)));
        rt.block_on(crate::botwaits::tick(&mgr, &none(), t + 5 * 60_000));
        assert_eq!(chat.queue_len(), 0, "the clock does not put it back");
        assert!(journal(&chat).iter().any(|e| e["subtype"] == "bot_item" && e["data"]["op"] == "wait_over" && e["data"]["reason"] == "owner" && e["data"]["by"] == "owner"), "the feed says the owner ended it");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// "Stop everything" that comes with the settings — the workspace stood when the owner pressed it — is "Stop everything" (item
    /// 13): once the workspace runs and the service writes the settings, the adapter does what the route does — a worker's
    /// continuation after the limit, due, is called off: after "Lift the pause" it does not go on, at the reset neither —; the
    /// feed and the diary say so once, not again for the same write, nor after a restart of the adapter. The note of the lifting
    /// says it was the stop's pause.
    #[test]
    fn stop_all_that_comes_with_the_settings_does_what_the_route_does() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        // a worker its account's limit cut: stopped at its limit, its continuation due
        let w2 = up(&rt, &mgr, &root, W2);
        rt.block_on(w2.prompt_as(text("Task from the bot \"Pilot\": tests"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        let resets = now_ms() / 1000 + 3600;
        rt.block_on(w2.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": resets } })));
        rt.block_on(w2.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
        assert!(rt.block_on(w2.wait_exit(std::time::Duration::from_secs(7))), "stopped at its limit");
        assert_eq!(chain(&w2)["due"], json!(true));
        settled(&root, W2);
        // the workspace stood, and the owner pressed "Stop everything" meanwhile; it runs: the adapter starts, its clock ticks,
        // and the service writes the settings with the pause
        let mgr = opened_anew(&root);
        starting(&root, now_ms());
        let chat = mgr.get(CHAT).unwrap();
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        let at = now_ms();
        written(&rt, &root, Some(json!({ "by": "stop_all", "at": at })));
        assert_eq!((chain(&w2).get("due").cloned(), chain(&w2)["off"].clone()), (None, json!(true)), "the continuation is called off: {}", chain(&w2));
        let lines = || notes(&chat).into_iter().filter(|n| n["paused"] == true && n["by"] == "stop_all").collect::<Vec<Value>>();
        assert_eq!(lines().len(), 1);
        assert_eq!((lines()[0]["message"].as_str(), lines()[0]["late"].as_bool(), lines()[0]["continuations"].as_u64()), (Some("The owner stopped everything, and the workspace learned of it only now: 1 continuation after the limit called off. The bot is paused — it starts no new turn by itself, and no new worker starts; your new message and your answer to the bot's question go through. What waits in the queues — your messages put there before the stop as well — stays there until the pause is lifted."), Some(true), Some(1)));
        eventually("the diary says so", || diary_kinds(&root).contains(&"stopped_all".to_string()));
        // the same write again; a restart of the adapter, its clock, the write once more: nothing again
        written(&rt, &root, Some(json!({ "by": "stop_all", "at": at })));
        let mgr = opened_anew(&root);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        written(&rt, &root, Some(json!({ "by": "stop_all", "at": at })));
        assert_eq!(lines().len(), 1, "said once");
        // "Lift the pause": the worker does not go on, at the reset neither
        written(&rt, &root, None);
        let lifted = notes(&chat).into_iter().find(|n| n["paused"] == false).unwrap();
        assert_eq!((lifted["by"].as_str(), lifted["message"].as_str(), lifted.get("held")), (Some("stop_all"), Some(LIFTED_STOP.now()), None));
        let w2 = mgr.get(W2).unwrap();
        w2.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(crate::botlimit::tick(&mgr, &none(), resets * 1000 + 1));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!w2.alive() && sent(&w2).len() == 1, "it does not go on by itself");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The lines of the diary the pause and "Stop everything" leave are the platform's bookkeeping of the bot: the sleep does
    /// not take them (`NOISE` of the sleep).
    #[test]
    fn the_sleep_does_not_take_the_lines_of_the_pause() {
        let root = tmp();
        let _mgr = workspace(&root);
        let set = bots::load(&root, ID).settings;
        let h = set.home.clone().unwrap();
        let now = now_ms();
        for kind in ["paused", "unpaused", "stopped_all"] { botmem::diary(&root, &h, &set.memory, Whence::System, Some(kind), None, json!({}), "the owner paused the bot: it starts no turn by itself", now).unwrap(); }
        botmem::diary(&root, &h, &set.memory, Whence::Owner, None, None, Value::Null, "the owner said", now + 1).unwrap();
        let lines = crate::botsleep::input_lines(&bots::checked_home(&root, &h).unwrap(), 0);
        assert_eq!(lines.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["the owner said"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// "Stop everything" and Codex at the start of a turn: its `turn/start` has not answered, the turn has no id, and its
    /// interrupt is refused — nothing sent. It is tried again every round of the tail: once the turn has its id, the interrupt
    /// goes and its engine confirms it — interrupted; one whose turn never gets an id is told as not sent (`unsent`), not as
    /// interrupted, and the feed counts it so.
    #[test]
    fn stop_all_tries_a_codex_turn_without_its_id_again() {
        let rt = rt();
        let root = tmp();
        workspace(&root);
        for id in [CHAT, SECOND] {
            let m = root.join(".cloudos/agentd/sessions").join(id).join("meta.json");
            let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&m).unwrap()).unwrap();
            v["agent"] = json!("codex");
            std::fs::write(&m, v.to_string()).unwrap();
        }
        let mgr = opened_anew(&root);
        let app = router::<()>(ctx(&root, &mgr));
        // an engine that answers the interrupt of a turn (its answer by the request's id) and says nothing else
        const CODEX_ANSWERS: &str = r#"while IFS= read -r l; do case "$l" in *'"turn/interrupt"'*) id=$(printf '%s\n' "$l" | sed 's/.*"id":\([0-9]*\).*/\1/'); printf '{"id":%s,"result":{}}\n' "$id";; esac; done"#;
        let chat = up(&rt, &mgr, &root, CHAT);
        let second = up_with(&rt, &mgr, &root, SECOND, CODEX_ANSWERS);
        // both at the start of a turn: its `turn/start` sent, not answered — no id
        for s in [&chat, &second] { s.set_codex_ids(Some("th-1"), None); let s = s.clone(); rt.spawn(async move { let _ = s.prompt_as(text("put the report together"), Value::Null).await; }); }
        eventually("both in a turn", || chat.status() == Status::Working && second.status() == Status::Working);
        let stop = { let app = app.clone(); rt.spawn(async move { crate::botmem::tests::ask(&app, "POST", &format!("/v1/bots/{ID}/stop"), None).await }) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        // the second's turn has its id meanwhile
        second.set_codex_ids(Some("th-1"), Some("turn-1"));
        let (code, v) = rt.block_on(stop).unwrap();
        assert_eq!((code, v["interrupted"].clone(), v["asked"].clone(), v["unsent"].clone()), (200, json!([SECOND]), json!([]), json!([CHAT])), "{v}");
        let line = notes(&chat).into_iter().find(|n| n["by"] == "stop_all").expect("the stop's line");
        assert!(line["message"].as_str().unwrap().starts_with("The owner stopped everything: 1 turn interrupted, 1 interrupt of a turn not confirmed. "), "{line}");
        assert_eq!((line["interrupted"].as_u64(), line["unconfirmed"].as_u64()), (Some(1), Some(1)));
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's word past the pause takes the messages the owner scheduled that wait before it in the queue along — first, in
    /// the order the owner wrote them: the bot reads "delete the feature branch", then "do not delete the branch", and the note
    /// of the first says it came in the pause; the bot's own still waits. The owner's message by a prompt goes behind such a one
    /// the same way.
    #[test]
    fn the_owners_word_in_the_pause_takes_the_scheduled_one_before_it_along() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        let deliver = |n: u64, t: &str, kind: &str| rt.block_on(async { crate::botinbox::deliver_route(&c, ID, &json!({ "n": n, "chat": CHAT, "content": text(t), "kind": kind }), now_ms()) }).unwrap();
        deliver(5, "delete the branch feature", "scheduled");
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(sent(&chat).is_empty(), "the scheduled one waits for the pause, as the event does");
        deliver(6, "do not delete the branch", "message");
        eventually("the scheduled one goes first", || sent(&chat).len() == 1);
        let note = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap()["note"].as_str().unwrap_or("").to_string();
        assert!(note.contains("This message the owner scheduled came while you were paused: it goes now, before a later word of the owner's that waits behind it"), "{note}");
        end_turn(&rt, &chat);
        eventually("then the owner's word", || sent(&chat).len() == 2);
        assert_eq!(sent(&chat), ["delete the branch feature", "do not delete the branch"]);
        end_turn(&rt, &chat);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((sent(&chat).len(), qids(&chat)), (2, vec!["ev".to_string()]), "the event still waits");
        // the owner's prompt: behind the scheduled one the same way
        deliver(7, "on Friday — the release", "scheduled");
        let v = rt.block_on(chat.prompt_as(text("and today — the tests"), Value::Null)).unwrap();
        assert!(v.get("queued").is_some(), "{v}");
        eventually("the scheduled one first", || sent(&chat).len() == 3);
        end_turn(&rt, &chat);
        eventually("then the prompt", || sent(&chat).len() == 4);
        assert_eq!(sent(&chat)[2..], ["on Friday — the release", "and today — the tests"]);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A marker that cannot be written (here a directory stands where its write goes, `pause.json.tmp`; so with a full disk, or a
    /// home the adapter may not write) changes nothing of what is said and done: the pause is said once — the feed, the diary —,
    /// not at every tick; its lifting is said, and what waited moves. Memory says what was put and lifted; the marker is for a
    /// restart alone.
    #[test]
    fn a_marker_that_does_not_write_says_the_pause_once_and_its_lifting() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        std::fs::create_dir_all(home(&root).join("pause.json.tmp/x")).unwrap();
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        for _ in 0..3 { rt.block_on(bots::tick(&mgr, &none(), now_ms())); }
        assert_eq!((notes(&chat).iter().filter(|n| n["paused"] == true).count(), marker(&root)), (1, Value::Null), "said once, though no marker is written");
        eventually("the diary has it", || diary_kinds(&root).iter().any(|k| k == "paused"));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(diary_kinds(&root).iter().filter(|k| k.as_str() == "paused").count(), 1, "once in the diary");
        assert!(!chat.alive() && sent(&chat).is_empty(), "held");
        // lifted: said, and what waited moves — though there is no marker
        written(&rt, &root, None);
        assert_eq!(notes(&chat).iter().filter(|n| n["paused"] == false).count(), 1, "“The pause is lifted”");
        eventually("the conversation is started for its event", || chat.alive() && sent(&chat).len() == 1);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation that stood in the line for a slot when the pause came, nothing of whose queue would go with a slot now,
    /// leaves the line: its record says the pause.
    #[test]
    fn a_conversation_in_the_line_says_the_pause_that_holds_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        written_with(&rt, &root, json!({ "max_threads": 1 }));
        let chat = up(&rt, &mgr, &root, CHAT);
        let second = up(&rt, &mgr, &root, SECOND);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        assert_eq!(record(&second)["waits_for"].as_str(), Some("slot"), "in the line: the one slot is the chat's");
        written_with(&rt, &root, json!({ "max_threads": 1, "paused": { "by": "owner", "at": now_ms() } }));
        assert_eq!((record(&second)["waits_for"].as_str(), crate::botlimit::stuck(&second), second.bot_waits()), (Some("pause"), true, false), "out of the line, held by the pause");
        // lifted: it goes once the chat's turn has given the slot back
        written_with(&rt, &root, json!({ "max_threads": 1 }));
        end_turn(&rt, &chat);
        eventually("its event goes", || sent(&second).len() == 1);
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation the usage limit of its account holds says the pause when the owner pauses the bot, and the time its limit
    /// lets go: the owner's message waits for that reset (test R6b).
    #[test]
    fn a_paused_conversation_at_its_limit_says_when_the_limit_lets_go() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 3600;
        rt.block_on(chat.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "seven_day_opus", "resetsAt": resets } })));
        rt.block_on(chat.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
        assert_eq!((record(&chat)["waits_for"].as_str(), record(&chat)["limit_until"].as_u64()), (Some("limit"), Some(resets * 1000)));
        written(&rt, &root, Some(json!({ "by": "owner", "at": now_ms() })));
        let r = record(&chat);
        assert_eq!((r["waits_for"].as_str(), r["limit_until"].as_u64()), (Some("pause"), Some(resets * 1000)), "{r}");
        let v = rt.block_on(chat.prompt_as(text("and what about the tests?"), Value::Null)).unwrap();
        assert_eq!((v["waits_for"].as_str(), v["until"].as_u64()), (Some("limit"), Some(resets * 1000)), "{v}");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's end of a wait without an item — the "×" of its wake in the queue — is told to the bot in the note of its next
    /// turn, as one on an item is: the note says which wait and that nothing wakes the bot for it any more; once, not again in
    /// the note after it.
    #[test]
    fn the_owners_end_of_a_wait_without_an_item_is_told_to_the_bot() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let set = bots::load(&root, ID).settings;
        let look = |now| Look { mgr: &mgr, uh: &root, set: &set, now };
        rt.block_on(chat.prompt_as(text("wait for the deploy and check"), Value::Null)).unwrap();
        let w = crate::botwaits::set_wait(&look(now_ms()), CHAT, &json!({ "minutes": 1, "note": "check the deploy" })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(crate::botwaits::tick(&mgr, &none(), now_ms() + 2 * 60_000));
        let wake = chat.info().queued.into_iter().find(|i| i["bot_event"]["wait"] == w).expect("its wake in the queue");
        assert!(chat.queue_remove(wake["id"].as_str().unwrap()));
        eventually("its wait is over, ended by the owner", || waits_ids(&root).is_some_and(|ids| !ids.contains(&w)) && waits_file(&root)["ended"].as_array().is_some_and(|e| e.iter().any(|x| x["id"] == w)));
        end_turn(&rt, &chat);
        rt.block_on(chat.prompt_as(text("how is the deploy?"), Value::Null)).unwrap();
        let note = |k: usize| journal(&chat).into_iter().filter(|e| e["kind"] == "user").nth(k).unwrap()["note"].as_str().unwrap_or("").to_string();
        assert!(note(1).contains(&format!("the owner ended your wait {w} (\"check the deploy\"): nothing wakes you for it any more")), "{}", note(1));
        // told once
        end_turn(&rt, &chat);
        rt.block_on(chat.prompt_as(text("and now?"), Value::Null)).unwrap();
        assert!(!note(2).contains("ended your wait"), "{}", note(2));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The settings file's `paused` as the adapter reads it: none, `null`, `false` — no pause; an object — its `by` and `at`;
    /// what is there and does not read — the owner's pause (the closed way). The marker that does not read is moved aside and
    /// holds nothing. The health says the pause.
    #[tokio::test]
    async fn the_field_of_the_settings_and_the_marker_as_they_read() {
        assert_eq!(of_settings(&Value::Null), None);
        assert_eq!(of_settings(&json!(false)), None);
        assert_eq!(of_settings(&json!({ "by": "stop_all", "at": 7 })), Some(Paused { by: "stop_all".into(), at: 7 }));
        assert_eq!(of_settings(&json!({ "by": "bot", "at": -1 })), Some(Paused { by: "owner".into(), at: 0 }));
        for odd in [json!(true), json!("yes"), json!(1), json!([])] { assert_eq!(of_settings(&odd), Some(Paused { by: "owner".into(), at: 0 }), "{odd}"); }
        let root = tmp();
        let mgr = workspace(&root);
        std::fs::write(home(&root).join(FILE), "{").unwrap();
        assert_eq!(read_now(&root, ID), None, "a marker that does not read holds nothing");
        tokio::task::spawn_blocking({ let (mgr, root) = (mgr.clone(), root.clone()); move || refresh(Some(&mgr), &root, ID, false, &|_: &str| false, false) }).await.unwrap();
        assert!(home(&root).join("pause.json.bad").is_file() && !home(&root).join(FILE).exists(), "moved aside");
        // … and another bot's (a bot made again under the name of one deleted finds its home): no stop of this one's, nothing said
        std::fs::write(home(&root).join(FILE), json!({ "v": 1, "bot": "ffffffffffff", "by": "stop_all", "at": 1, "stop": true }).to_string()).unwrap();
        assert_eq!(read_now(&root, ID), None);
        tokio::task::spawn_blocking({ let (mgr, root) = (mgr.clone(), root.clone()); move || refresh(Some(&mgr), &root, ID, false, &|_: &str| false, false) }).await.unwrap();
        assert!(!home(&root).join(FILE).exists() && notes(&mgr.get(CHAT).unwrap()).is_empty(), "moved aside, and no word of a pause lifted");
        let st = Arc::new(crate::AppState { ptys: Default::default(), sessions: mgr.clone(), token: None, started: std::time::Instant::now(), engines_cache: Default::default(), engines_flight: Default::default(), browser: Default::default(), mcp_bridges: crate::mcpbridge::hub() });
        let axum::Json(health) = crate::health(axum::extract::State(st), axum::http::HeaderMap::new()).await;
        assert_eq!(health["bot_pause"].as_u64(), Some(2));
        let _ = std::fs::remove_dir_all(&root);
    }
}
