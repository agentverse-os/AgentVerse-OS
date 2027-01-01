//! A bot's conversation and its worker at the usage limit of their account (no account is free — the conversation is paused until
//! the limit resets and goes on by itself): what waits in the queue does not burn on the spent account, and the work goes on by
//! itself when the limit resets.
//!
//! **The pause.** A turn of a bot's conversation (its common chat or another one) or of its worker that ends in an error
//! while its record carries a limit mark in force (`limit_hit`: `at`, `window`, `resets_at`, `source` — set by every engine
//! before the end of the turn, session.rs) is cut by the limit (`turn_end`). The conversation pauses until the reset the
//! mark names — without one, or with one at or before the mark's moment, for as long as the core blocks such an account
//! (`PAUSE_SECS`; Antigravity and the gate `PAUSE_SHORT_SECS`, cloudd failover.rs), within `PAUSE_MAX_SECS` (`pause_until`).
//! Its queue holds (`held`), the
//! continuation at its head under a permanent id: the request the limit cut once more (`retry:<seq>`, session.rs
//! `queue_retry`) when the engine said nothing after it, else the system's word to go on (`limit:<seq>`,
//! `CONTINUE_EVENT`). What comes meanwhile — the workers' events, the wakes, the owner's answers and messages — waits
//! behind it: it spends no try of the queue and no engine takes it. The feed says once when it goes on. A worker is
//! stopped at its limit, as before (bots.rs `turn_ended`), and counts as at work until it goes on (`paused`).
//!
//! **The reset.** The clock (`tick`) takes the marks whose pause is over off the records, and moves what waited for a hold
//! (`Chain::due`): a conversation as a wake moves it (bots.rs `kick`: through the gate of the slots, started when it has no
//! process), a worker started again as the owner's settings let it start now, not past the bot's day budget (it waits for
//! the midnight then). What waited stays due until it goes: a start that does not come off is tried again after a pause;
//! one that cannot — a worker narrowed out, past its task budget, its copy gone — is told to the bot. The bot's
//! `stop_worker` and the owner's stop call a worker's continuation off (`cancel`). Cut again, it pauses again — at most
//! `CHAIN_MAX` continuations in a row; the next cut ends the chain: the conversation stands, the feed and the diary say so,
//! and only the owner's word (or another account) moves it — what the limit cut waits at the head and goes after that word.
//! The core may move a conversation to a free account of its pool sooner (failover.rs): its reassignment takes the mark
//! off and repeats the request the limit cut — the one the pause put at the head, under the same id: once.
//!
//! **One account.** While a mark is in force on an account, every bot's conversation and worker of the workspace on that account and
//! engine holds too — for an hour from the mark at the most, not for a window of one model, and no longer once a turn there has gone
//! well (`account_until`): none of them burns a turn on it meanwhile. A conversation through the gate (no account of its own) holds
//! for its own mark alone. Other conversations are never held.
//!
//! **One hold.** `held` says what holds a bot's conversation now and until when — the owner's pause (botpause.rs), the core's
//! spending stop (botspend.rs), the limit, the budget of the conversation (botwaits.rs), the day budget (a wake of a wait put
//! off until midnight). The gate of the slots, the rule of rest, the clock, the record, the panel and the copy of the items
//! ask it, each through its word here: `stuck`, `queue_moves`, `holds`, `next_of`, `thread_state`, `thread_waits_for`,
//! `wait_held`.
//!
//! On the disk: the mark in the record (`meta.json`), the count of the chain next to it in `limit-chain.json` — `{v: 1, n,
//! stopped?, due?, cut?, off?, day?, paused?}`, made anew under a name of its own and renamed into place (`write_new`), read only as
//! a plain file (a worker knows its directory). An adapter of before reads neither: a conversation of it at the limit goes
//! as it went.
use crate::bots::{self, one_line, TuiCheck};
use crate::journal::Kind;
use crate::session::{epoch_of_rfc3339, fmt_ts, limit_hit_expired, marks_of, now_ms, CreateOpts, Manager, Meta, Session, Status};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// At most so many continuations of a cut in a row: the next cut ends the chain.
pub const CHAIN_MAX: u64 = 5;
/// The pause of a mark that names no reset (s): as long as the core blocks such an account (cloudd failover.rs
/// `DEFAULT_BLOCK_SECS`).
pub const PAUSE_SECS: u64 = 3600;
/// … of an Antigravity conversation and of one through the gate (failover.rs `AGY_DEFAULT_BLOCK_SECS`).
pub const PAUSE_SHORT_SECS: u64 = 1800;
/// The longest pause (s), from the moment of the mark: the longest block the core sets (failover.rs `MAX_BLOCK_SECS`) — a
/// week's window, and a day more.
pub const PAUSE_MAX_SECS: u64 = 8 * 86_400;
/// The kind of the system's word to go on (`bot_event.type`).
pub const CONTINUE_EVENT: &str = "limit_over";
/// The permanent id of a continuation that is the system's word: `limit:<seq of the request the limit cut>`.
const CONTINUE_KEY: &str = "limit";
const CHAIN_FILE: &str = "limit-chain.json";
/// How far back `stands_for` looks for one cut at the most, in lines of the journal: it reads the ends of the last turns.
const STANDS_FOR_LINES: usize = 4_000;
const CHAIN_FILE_MAX: u64 = 4096;
const EVENT_HEAD: &str = "<<<agentverse event (from the system, not from the owner)";
/// The system's word to go on, and why the same models: a model told of a limit takes it for one model's quota and changes
/// the model, or stops.
const GO_ON: &str = "your turn was cut by the usage limit of your account; it has reset — go on where you left off, with the same models as before (for subagents too).";
/// The same word where the owner took the chat to another engine instead (`engine_moved`; `from`, `to` — their names): no limit has reset,
/// and the models of before are not there.
fn go_on_there(from: &str, to: &str) -> String { format!("your turn was cut by the usage limit of your account on {from}, and the owner has moved this conversation to {to} — go on here where it was cut, with this engine's own models (for subagents too).") }
/// The bot's rules: one line.
pub const RULE: &str = "- When an account's usage limit cuts a turn, yours or a worker's, the platform goes on by itself once the limit resets: do not repeat the request, and do not poll.\n";
/// What a worker at the end of its chain tells the bot that writes to it.
const STOOD: &str = "The worker stands at its account's usage limit: it went on by itself 5 times, and the limit still holds. Nothing starts it again by itself, and it takes no message now: tell the owner — it goes on when the owner writes to it or gives it another account.";
/// What the bot's `stop_worker` says of a worker whose continuation after the limit it called off (`cancel`).
pub(crate) const CALLED_OFF: &str = "It does not go on by itself after its account's usage limit any more, and it is not at work: the request the limit cut waits at the head of its queue. A message to it (message_worker) starts it again — at once, or at the reset while the limit still holds —, and that request goes first.";
/// … and of one the core may still move to a free account of its pool (bots.rs `moving`).
pub(crate) const CALLED_OFF_MOVING: &str = " The platform may still move it to a free account of the owner's pool within about a minute and a half of the limit: that starts it there with that request, and you hear of that turn when it ends.";

// ---- the hold ----

/// Why the queue of a bot's conversation does not go now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// the budget of the conversation is spent: the bot's events wait for the owner's word (botwaits.rs)
    Budget,
    /// the day budget is spent: the wake of a wait is put off until the local midnight (botwaits.rs `wake`) — nothing of
    /// the queue waits for it
    DayBudget,
    /// … and a worker's continuation after the limit is put off until the local midnight (`Chain::day`, `go_on_worker`;
    /// `until`): what waits in its queue waits for it, and its record says so
    DayHeld,
    /// the usage limit of its account: everything waits until its reset (`until`); at the end of a chain (no `until`) the
    /// owner's word goes
    Limit,
    /// the owner has paused the bot (botpause.rs): everything of the bot's own waits, the owner's word goes
    Paused,
    /// the adapter has just started, and the bot's settings file may be behind its record — a pause put while the workspace
    /// was stopped (botpause.rs `waits_fresh`): what the pause would hold waits until the service has written the settings or
    /// said they are fresh, two minutes at most (`until`); the owner's word goes
    Settings,
    /// a day limit of the core's spending stops the new turns of the workspace (botspend.rs: the service's verdict in the
    /// settings): what the bot starts by itself waits, the owner's word goes — the core held it already
    HostLimit,
}

impl Reason {
    /// The word of the record and the panel (`waits_for`): none for the day budget of a conversation — its wake has a time of
    /// its own there (`wait_until`); a worker's is `day_budget`, its time `wait_until` too.
    pub(crate) fn word(self) -> Option<&'static str> { match self { Self::Budget => Some("budget"), Self::DayBudget => None, Self::DayHeld => Some("day_budget"), Self::Limit => Some("limit"), Self::Paused => Some("pause"), Self::Settings => Some("settings"), Self::HostLimit => Some("host_limit") } }
}

/// What holds a conversation, and until when (ms): None — until a word of the owner's (the budget; the end of a chain).
/// `stop` — the moment of "Stop everything" whose pause holds it (botpause.rs): the owner's word queued at or before it
/// waits too.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hold { pub reason: Reason, pub until: Option<u64>, pub stop: Option<u64> }

/// What holds bot's conversation or worker `s` now, by what memory knows — read on every look of the record and the gate: the
/// limit of its account (`limit_of`), first; then, a worker's own, the day budget while it puts its continuation off
/// (`day_held`); a conversation's own, the budget of the conversation while it holds its queue (botwaits.rs `stuck`) and the
/// day budget while it puts a wake of it off (botwaits.rs `day_held`). None — nothing, or no bot's: any other conversation
/// goes as it always went.
pub(crate) fn held(s: &Session) -> Option<Hold> {
    let chat = match s.meta.lock().unwrap().bot.as_ref() { Some(b) if b.is_chat() => true, Some(b) if b.is_worker() => false, _ => return None };
    // the owner's pause first: nothing of the bot's own goes while it holds, whatever else would (botpause.rs); then the core's
    // spending stop (botspend.rs) — before the wait for the settings after the adapter's start, which it comes with
    let pause = crate::botpause::hold(s);
    if let Some(h) = pause.clone().filter(|h| h.reason == Reason::Paused) { return Some(h) }
    if let Some(h) = crate::botspend::hold(s) { return Some(h) }
    if let Some(h) = pause { return Some(h) }
    if let Some(h) = limit_of(s, now_ms()) { return Some(h) }
    if !chat { return day_held(s).map(|at| Hold { reason: Reason::DayHeld, until: Some(at), stop: None }) }
    if crate::botwaits::stuck(s) { return Some(Hold { reason: Reason::Budget, until: None, stop: None }) }
    crate::botwaits::day_held(s).map(|at| Hold { reason: Reason::DayBudget, until: Some(at), stop: None })
}

/// Whether a message of the queue (its marks, the permanent id it goes under, the moment of its word — session.rs `word_at`)
/// goes past hold `h`: nothing goes past a pause; at the end of a chain the owner's word does — not the request the limit cut
/// once more (`retry:…`), which the end of the chain leaves at the head for after the owner's word (it would go to the spent
/// account and end there again, and again); past the budget of the conversation the owner's and the event before a compaction
/// (botwaits.rs `free`); the day budget holds nothing of the queue; past the owner's pause the owner's word — not one queued
/// before "Stop everything" (botpause.rs).
fn passes(h: &Hold, marks: &Value, qid: Option<&str>, at: Option<u64>) -> bool {
    match (h.reason, h.until) {
        (Reason::Limit, Some(_)) => false,
        (Reason::Limit, None) => !crate::botroom::event(marks) && marks.get("from_bot").is_none() && !qid.is_some_and(|q| q.starts_with("retry:")),
        (Reason::Budget, _) => crate::botwaits::free(marks),
        (Reason::DayBudget | Reason::DayHeld, _) => true,
        (Reason::Paused, _) => crate::botpause::passes(marks, qid, at, h.stop),
        (Reason::Settings, _) => crate::botpause::passes(marks, qid, at, None),
        (Reason::HostLimit, _) => crate::botspend::passes(marks, qid),
    }
}

/// The hold of the queue of `s` at `now` (ms): the limit's (`limit_of`), the owner's pause (botpause.rs) and the core's spending
/// stop (botspend.rs), the strictest of them — a pause of the limit lets nothing through; the owner's pause lets the owner's
/// word alone through, and no continuation, nor a message the owner scheduled; the core's stop lets the owner's word through,
/// the scheduled one too, and no continuation — as the end of a chain does.
fn queue_hold(s: &Session, now: u64) -> Option<Hold> {
    let limit = limit_of(s, now);
    if limit.as_ref().is_some_and(|h| h.until.is_some()) { return limit }
    crate::botpause::hold(s).or_else(|| crate::botspend::hold(s)).or(limit)
}

/// Whether something of the queue of `s` goes past hold `h` (`passes`), within its reach (`reach`).
fn any_passes(s: &Session, h: &Hold) -> bool {
    let q = s.queue_keyed();
    let end = reach(h, q.iter().map(|(_, q, _)| q.as_deref()));
    q[..end].iter().any(|(m, q, at)| passes(h, m, q.as_deref(), *at))
}

/// How far into a queue (the permanent ids of its messages, in order) hold `h` lets anything go: under the core's spending stop
/// not to the first continuation after a limit — the owner's word does not overtake the request the limit cut before it (it
/// waits behind it), and everything from it on waits for the stop (botspend.rs); under any other hold, the whole queue.
fn reach<'a>(h: &Hold, qids: impl ExactSizeIterator<Item = Option<&'a str>>) -> usize {
    let n = qids.len();
    if h.reason != Reason::HostLimit { return n }
    qids.into_iter().position(|q| q.is_some_and(continuation)).unwrap_or(n)
}

/// A continuation after the limit: the request it cut once more (`retry:`), or the system's word to go on (`limit:`).
pub(crate) fn continuation(qid: &str) -> bool { qid.starts_with("retry:") || qid.strip_prefix(CONTINUE_KEY).is_some_and(|r| r.starts_with(':')) }

/// The gate of the slots (bots.rs `look`, from memory): nothing of the queue of `s` may go now — it asks for no slot and
/// stands in no line.
pub(crate) fn stuck(s: &Session) -> bool {
    match queue_hold(s, now_ms()) { Some(h) => !any_passes(s, &h), None => crate::botwaits::stuck(s) }
}

/// The rule of rest and the clock (bots.rs `at_rest`, `to_raise`, `asleep_at_start`; `kick`, `raise_for`), looked at anew:
/// something of the queue of `s` may go now. The budget's own look first, as it was (its marks, its note).
pub(crate) fn queue_moves(s: &Session) -> bool {
    let moves = crate::botwaits::queue_moves(s);
    let moves = match queue_hold(s, now_ms()) { Some(h) => moves && any_passes(s, &h), None => moves };
    moves && !left_by_its_bot(s)
}

/// A chat the bot has no more (bots.rs `former`) that was to change its engine, or was in the middle of it: what waited in its queue when the owner
/// began the bot's chat anew, or closed this one, takes it to that engine and begins turns there by itself no more — not after a restart of the
/// adapter either (enginemove.rs `moves`, `unfinished`) —, till the owner writes in it again (`WRITTEN_TO`).
fn left_by_its_bot(s: &Session) -> bool {
    if s.meta.lock().unwrap().engine.is_none() || WRITTEN_TO.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|w| w.contains(s.dir())) { return false }
    bots::former(s)
}

/// Such chats the owner has written to (`queued`), by their directories: his word goes, and what waits with it. In memory.
static WRITTEN_TO: Mutex<Option<std::collections::HashSet<PathBuf>>> = Mutex::new(None);

/// Whether a message with `marks` — another bot's (botconv.rs `message`) — would only wait in the queue of `s`: nothing of what
/// waits there may go now, and a hold keeps the message too — the owner's pause of its bot, the limit of its account, the
/// budget of the conversation. Its process is not started for it then.
pub(crate) fn keeps(s: &Session, marks: &Value) -> bool {
    if queue_moves(s) { return false }
    (crate::botwaits::over(s) && !crate::botwaits::free(marks)) || queue_hold(s, now_ms()).is_some_and(|h| !passes(&h, marks, None, None))
}

/// An event for conversation `s` (bots.rs `deliver`), looked at anew: nothing of its queue may go now — it is not started.
pub(crate) fn holds(s: &Session) -> bool {
    let budget = crate::botwaits::held(s);
    budget || queue_hold(s, now_ms()).is_some_and(|h| !any_passes(s, &h))
}

/// The hold of `s` for the hand-over (session.rs `drain_now`) — the limit's and the owner's pause (`queue_hold`) —, taken
/// before the locks of the queue.
pub(crate) fn limit_hold(s: &Session) -> Option<Hold> { queue_hold(s, now_ms()) }

/// Whether a usage limit holds what waits in the queue of `s`, a bot's conversation or not, and until when (ms), where that is known (voicecall/live.rs).
pub(crate) fn queue_waits(s: &Session) -> Option<Option<u64>> { if let Some(u) = queue_until(s) { return Some(Some(u)) } limit_hold(s).filter(|h| h.reason == Reason::Limit).map(|h| h.until) }

/// The place in queue `q` of the message to hand over next (session.rs `drain_now`): the first that goes past the limit's
/// hold, when there is one, and past the budget when it is spent (`over`, botwaits.rs `next_of`). None — nothing goes.
pub(crate) fn next_of(q: &[Value], over: bool, limit: Option<&Hold>) -> Option<usize> {
    let Some(h) = limit else { return crate::botwaits::next_of(q, over) };
    let end = reach(h, q.iter().map(|i| i.get("qid").and_then(|x| x.as_str())));
    let at = q[..end].iter().position(|i| { let m = marks_of(i); passes(h, &m, i.get("qid").and_then(|x| x.as_str()), crate::session::word_at(i)) && (!over || crate::botwaits::free(&m)) })?;
    // the owner's word past the owner's pause takes the messages the owner scheduled that wait before it along, in their order
    // (botpause.rs `along`)
    if matches!(h.reason, Reason::Paused | Reason::Settings) { if let Some(j) = q[..at].iter().position(|i| crate::botpause::along(i, h.stop) && (!over || crate::botwaits::free(&marks_of(i)))) { return Some(j) } }
    Some(at)
}

/// The rule of rest stops the process of `s` at once (bots.rs `to_sleep`): a wait, or a pause of the limit, further than
/// the window of `window` s. A window of 0 stops nothing.
pub(crate) fn sleeps_through(s: &Session, now: u64, window: u64) -> bool {
    crate::botwaits::sleeps_through(s, now, window) || (window > 0 && limit_of(s, now).and_then(|h| h.until).is_some_and(|at| at.saturating_sub(now) > window * 1000))
}

/// `state` of a conversation in the bot's context (botmem.rs `threads_view`): at rest or stopped — `waiting_limit` (the
/// limit of its account holds it), `waiting_budget` (the budget of the conversation holds the bot's events), `waiting_wake`
/// (a wait will wake it: botwaits.rs), or as it was.
pub(crate) fn thread_state(s: &Session, state: &'static str) -> &'static str {
    if !matches!(state, "idle" | "stopped") { return state }
    match held(s).map(|h| h.reason) {
        Some(Reason::Paused) => "paused",
        Some(Reason::Settings) => "waiting_settings",
        Some(Reason::HostLimit) => "waiting_host_limit",
        Some(Reason::Limit) => "waiting_limit",
        Some(Reason::Budget) => "waiting_budget",
        _ if crate::botwaits::until_in(s).is_some() => "waiting_wake",
        _ => state,
    }
}

/// `waits_for` of a conversation in the bot's context besides a slot: `limit`, `budget`.
pub(crate) fn thread_waits_for(s: &Session) -> Value { held(s).and_then(|h| h.reason.word()).map(|w| json!(w)).unwrap_or(Value::Null) }

/// When the limit's hold of `s` ends — it goes on then (ms): the record's `limit_until`, the panel's.
pub(crate) fn until_of(s: &Session) -> Option<u64> { limit_of(s, now_ms()).and_then(|h| h.until) }

/// `wait.held` of an item whose wake waits in the queue of conversation `s` (botitems.rs `titled`): `limit` while the
/// limit holds that queue, `pause` while the owner's pause does.
pub(crate) fn wait_held(s: &Session) -> Option<&'static str> { queue_hold(s, now_ms()).and_then(|h| h.reason.word()) }

// ---- the limit ----

/// The account a mark of a conversation holds for others: its own, named — not the gate's way (none, the project's route).
fn shared_account(m: &Meta) -> Option<String> { m.account.clone().filter(|a| !a.trim().is_empty()) }

/// A conversation through the gate: no account of its own, no environment of one.
fn through_gate(m: &Meta) -> bool { shared_account(m).is_none() && m.env.is_empty() }

/// A bot's conversation or worker (`BotTag`): what the pause is for.
fn of_a_bot(m: &Meta) -> bool { m.bot.as_ref().is_some_and(|b| b.is_chat() || b.is_worker()) }

/// When the pause of mark `hit` of record `m` ends (ms): at the reset it names, when that is after its moment; else its
/// moment and the pause of an unknown reset — `PAUSE_SHORT_SECS` for Antigravity and a conversation through the gate,
/// `PAUSE_SECS` for the rest —; within `PAUSE_MAX_SECS` of its moment. None — a mark without its moment.
fn pause_until(hit: &Value, m: &Meta) -> Option<u64> {
    let at = hit.get("at").and_then(|a| a.as_u64())?;
    let resets = match hit.get("resets_at") { Some(Value::String(s)) => epoch_of_rfc3339(s), Some(Value::Number(n)) => n.as_u64().map(|t| if t > 10_000_000_000 { t / 1000 } else { t }), _ => None };
    let unknown = if crate::engines::is_agy(&m.agent) || through_gate(m) { PAUSE_SHORT_SECS } else { PAUSE_SECS };
    let unknown = if of_a_bot(m) { unknown } else { unknown << tries_of(hit) };
    let end = resets.filter(|r| *r > at).unwrap_or(at.saturating_add(unknown));
    Some(end.min(at.saturating_add(PAUSE_MAX_SECS)).saturating_mul(1000))
}

/// The pause of the mark of record `m`, while it runs at `now` (ms): a bot's by its pause alone — a reset named at or before
/// the mark's moment (clocks apart, a window of before) gives the pause of an unknown one (`pause_until`) —; any other
/// conversation's while its window runs too, as the core and its record read it (session.rs `limit_hit_expired`).
fn own_pause(m: &Meta, now: u64) -> Option<u64> {
    let hit = m.limit_hit.as_ref()?;
    if !of_a_bot(m) && limit_hit_expired(hit, now / 1000) { return None }
    pause_until(hit, m).filter(|u| *u > now)
}

/// Whether the mark of a bot's record `m` holds nothing any more at `now` (ms) — its pause is over, or its window: a new
/// limit is a mark of its own then (session.rs `set_limit_hit`), and the clock takes it off (`tick`). Any other
/// conversation's mark: never — it goes as it always went.
pub(crate) fn mark_over(m: &Meta, now: u64) -> bool { of_a_bot(m) && m.limit_hit.is_some() && own_pause(m, now).is_none() }

/// Whether a new limit takes the place of the mark there is on record `m` (session.rs `set_limit_hit`): that one holds nothing any more — its
/// pause is over, or the owner has let the queue of his chat go in spite of it (`let_go`).
pub(crate) fn gives_way(m: &Meta, now: u64) -> bool { mark_over(m, now) || !of_a_bot(m) && (let_go_by(m) || own_pause(m, now).is_none()) }

/// What a new mark `v` has of the one it takes the place of on record `m` (session.rs `set_limit_hit`), when it names no reset itself. One that is not over (`let_go`) and
/// names its reset gives it that: Claude Code tells its window when what it knows of the limit changes, so a process refused once more says so by the words of the turn
/// alone — a guess of an hour in the place of a reset that is known would send the next message to the spent account, and one more every hour. Those words name an hour too
/// (`reset_in_words`): it is taken where none is known, or where it is another than the one that is — another window has come into force. One whose reset was a guess, over a moment ago:
/// the guess was wrong, and the next is twice as long (`tries`, of a chat that is no bot's: a bot counts its continuations, `CHAIN_MAX`).
pub(crate) fn follows(m: &Meta, v: &mut Value, now: u64) {
    let named = |h: &Value| h.get("resets_at").and_then(|r| r.as_str()).and_then(crate::session::epoch_of_rfc3339);
    if named(v).is_some() { return }
    let was = m.limit_hit.as_ref();
    let known = was.filter(|_| own_pause(m, now).is_some()).and_then(named);
    let said = v.get("text").and_then(|t| t.as_str()).and_then(|t| reset_in_words(t, now / 1000));
    match (was, known, said) {
        // (the words are of the minute, the mark is of the second)
        (Some(was), Some(k), said) if said.is_none_or(|t| k.abs_diff(t) <= 120) => for k in ["resets_at", "window"] { if v.get(k).is_none_or(Value::is_null) { if let Some(x) = was.get(k).filter(|x| !x.is_null()) { v[k] = x.clone(); } } },
        (_, _, Some(t)) => v["resets_at"] = json!(crate::session::rfc3339(t)),
        (Some(was), _, _) if !of_a_bot(m) && named(was).is_none() && pause_until(was, m).is_some_and(|u| now.saturating_sub(u) < WRONG_MS) => v["tries"] = json!(tries_of(was) + 1),
        _ => {}
    }
}
/// When a limit is over by Claude Code's own sentence — "… · resets 4:41am (UTC)", "… · resets Jan 4, 2027, 3am (UTC)" (2.1.358) —, s: the end of that minute. Its
/// `rate_limit_event` says it to the second, and does not always come: not with a second refusal, nor always with the first one after a change of the model. None —
/// no such words, an hour of a zone the adapter has no table of, one that is not ahead or is further than a window goes.
pub(crate) fn reset_in_words(text: &str, now: u64) -> Option<u64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (at, zone) = text.split_once("resets ")?.1.split_once(" (")?;
    if !["UTC)", "Etc/UTC)", "GMT)"].iter().any(|z| zone.starts_with(z)) { return None }
    let mut words: Vec<&str> = at.split([' ', ',']).filter(|w| !w.is_empty() && *w != "at").collect();
    let hour = words.pop()?;
    let (clock, noon) = hour.strip_suffix("am").map(|h| (h, 0)).or_else(|| hour.strip_suffix("pm").map(|h| (h, 12)))?;
    let (h, m) = clock.split_once(':').unwrap_or((clock, "0"));
    let (h, m) = (h.parse::<u64>().ok().filter(|h| (1..=12).contains(h))? % 12 + noon, m.parse::<u64>().ok().filter(|m| *m < 60)?);
    let end = |day: &str| crate::session::epoch_of_rfc3339(&format!("{day}T{h:02}:{m:02}:00Z")).map(|t| t + 60);
    let today = crate::session::rfc3339(now);
    // (one that has passed a moment ago is this one, and no longer ahead; before that it is the next day's, the next year's)
    let passed = |t: u64| t + 900 < now;
    let until = match words[..] {
        [] => end(&today[..10]).map(|t| if passed(t) { t + 86_400 } else { t })?,
        [month, day, ref year @ ..] if year.len() < 2 => {
            let (month, day) = (MONTHS.iter().position(|m| *m == month)? + 1, day.parse::<u32>().ok()?);
            let of = |y: u32| end(&format!("{y:04}-{month:02}-{day:02}"));
            match year { [y] => of(y.parse().ok()?)?, _ => { let y = today[..4].parse().ok()?; of(y).filter(|t| !passed(*t)).or_else(|| of(y + 1))? } }
        }
        _ => return None,
    };
    (until > now && until <= now + PAUSE_MAX_SECS).then_some(until)
}
/// A guess counts as wrong when the account refuses within so long of its end (ms): the queue goes at the next tick of the clock, and a refusal takes the gate its retries.
const WRONG_MS: u64 = 900_000;
/// The guesses at the reset before mark `hit` that were wrong, as far as they make the next one longer.
fn tries_of(hit: &Value) -> u64 { hit.get("tries").and_then(|t| t.as_u64()).unwrap_or(0).min(4) }

/// Whether the mark of bot's record `m` is in force at `now` (ms): bots.rs `limit_now`.
pub(crate) fn in_force(m: &Meta, hit: &Value, now: u64) -> bool { !stale(m, hit, now) }

/// Whether mark `hit` of record `m` is over at `now` (ms) — its record takes it off (session.rs `info_as`): a bot's once its
/// pause is (`own_pause`), any other's once its window is, as it always was.
pub(crate) fn stale(m: &Meta, hit: &Value, now: u64) -> bool { if of_a_bot(m) { pause_until(hit, m).is_none_or(|u| u <= now) } else { limit_hit_expired(hit, now / 1000) } }

/// The limit's hold of a bot's conversation or worker `s` at `now` (ms) — none while the owner's choice of another engine waits on its
/// record: the limit is of the engine the chat is leaving, and what waits for its end goes to the new one (bots.rs `engine_choice`).
/// Nothing of the hold is taken off for it — the mark, the chain, what is due (`queued`) —: the choice dropped, it holds as it did.
fn limit_of(s: &Session, now: u64) -> Option<Hold> { if bots::engine_waits(&s.meta.lock().unwrap()) { None } else { limit_there(s, now) } }

// ---- the queue of a chat that is no bot's ----

/// Until when (ms) the queue of a chat that is no bot's waits for the usage limit that cut its turn: the next message would go to the same
/// spent account and end there, and so would every one behind it. As long as a bot's conversation pauses for such a mark (`own_pause`), and
/// for its own mark alone: another chat's holds it not. What the limit cut is not asked for again by itself — only the core's move to another
/// account of the pool repeats it, before the queue (session.rs `queue_retry`). None — nothing holds the queue: no such mark, the owner has
/// let it go, he takes the chat to another engine (the queue goes there), or it is a bot's (`held`).
pub(crate) fn queue_until(s: &Session) -> Option<u64> {
    let m = s.meta.lock().unwrap();
    if of_a_bot(&m) || let_go_by(&m) || bots::engine_waits(&m) || of_another_model(&m) { None } else { own_pause(&m, now_ms()) }
}

/// Whether the queue of a chat that is no bot's was to go by itself at the end of its usage limit, by the record an adapter that went has left: it is brought back for that however long it
/// has been quiet (session.rs `was_live`) — while the limit holds, and for a day after: a workspace that stood still for weeks does not wake up with a message of then.
pub(crate) fn was_to_go(s: &Session) -> bool {
    let m = s.meta.lock().unwrap();
    s.queue_len() > 0 && !of_a_bot(&m) && !let_go_by(&m) && m.limit_hit.as_ref().and_then(|h| pause_until(h, &m)).is_some_and(|u| u.saturating_add(86_400_000) > now_ms())
}

/// The mark of record `m` is of the window of one model (`seven_day_opus`), and the chat is on another: the owner has given it one — "switch to another model to
/// continue" is what Claude Code says —, or its helper alone had hit it. A chat that names no model may be on that one. The window of Fable alone does not name it:
/// it is the one whose sentence ends with that advice ("You've hit your Fable limit …", 2.1.358); and a mark made of the sentence has no window. Where a turn of
/// the chat's own was refused, the model it was on then (`on`) says more than any name: a queue is not let go into a limit because the window is called after
/// another.
fn of_another_model(m: &Meta) -> bool {
    let family = |s: &str| ["opus", "sonnet", "haiku", "fable"].into_iter().find(|x| s.to_ascii_lowercase().contains(x));
    let (Some(on), Some(hit)) = (family(m.model.as_deref().unwrap_or("")), m.limit_hit.as_ref()) else { return false };
    let of_mark = |k: &str| hit.get(k).and_then(|w| w.as_str()).unwrap_or("");
    let of = match of_mark("window") { "seven_day_overage_included" => Some("fable"), "" => cloudos_shared::text::limit_window(of_mark("text")).as_deref().and_then(family), window => family(window) };
    of.is_some_and(|of| family(of_mark("on")).unwrap_or(of) != on)
}

/// The message of the queue a turn of a chat that is no bot's began with, when the spent account has refused it before the agent said a word (session.rs `record_result`;
/// `had` — what of the queue the engine was given): it goes again, first, once the limit is over. The clock tries a limit whose reset nobody names every half hour or
/// hour, and the owner lets the queue go to see: either would cost a message otherwise. It says which request of the journal it is (`refused`), and the core, which repeats
/// that one when it moves the chat, finds it here (session.rs `queue_retry`): it goes once. It is the owner's message as it was: he may change it, or take it out. None —
/// the turn was no such one: the agent had begun its work, or the owner had written into it.
pub(crate) fn refused(s: &Session, mut had: Vec<Value>) -> Option<Value> {
    if had.len() != 1 || queue_until(s).is_none() { return None }
    let mut item = had.remove(0);
    let last = s.or_nothing(s.journal_read(|j| j.last_user(), |l| l.first()))?;
    let seq = crate::session::seq_of(&last)?;
    if last.get("qid").and_then(|q| q.as_str()) != crate::session::qid_of(&item) { return None }
    // (the refusal Claude Code writes as a line of its own is `local`: no word of the agent's)
    let said = s.or_nothing(s.journal_read(|j| j.after(seq, 50), |l| l.values()));
    if said.iter().any(|e| matches!(e.get("kind").and_then(|k| k.as_str()), Some("assistant" | "tool_result")) && e.get("local") != Some(&json!(true))) { return None }
    item["id"] = json!(uuid::Uuid::new_v4().to_string());
    item["refused"] = json!(seq);
    // (one the core has repeated already, on an account that is spent too)
    if item.get("qid").and_then(|q| q.as_str()).is_some_and(|q| q.starts_with("retry:")) { item["qid"] = json!(format!("retry:{seq}")); }
    if let Some(o) = item.as_object_mut() { o.remove("tries"); }
    Some(item)
}

/// Whether the mark of `s` is of a try the clock has made at the end of a guess (`follows`).
pub(crate) fn guessed_wrong(s: &Session) -> bool { s.meta.lock().unwrap().limit_hit.as_ref().is_some_and(|h| tries_of(h) > 0) }

/// The mark whose hold of the queue the owner has lifted (`let_go`) says so itself: it goes with the mark, and a new one holds anew.
fn let_go_by(m: &Meta) -> bool { m.limit_hit.as_ref().is_some_and(|h| h.get("let_go") == Some(&json!(true))) }

/// The owner lets the queue of his chat go though the limit is not over by the mark ("Continue", session.rs `queue_resume`). Whether it
/// was held.
pub(crate) fn let_go(s: &Session) -> bool {
    if queue_until(s).is_none() { return false }
    { let mut m = s.meta.lock().unwrap(); match m.limit_hit.as_mut() { Some(h) if h.is_object() => h["let_go"] = json!(true), _ => return false } }
    s.queue_limited.store(false, std::sync::atomic::Ordering::SeqCst);
    s.save_meta();
    crate::hub::touch();
    true
}

/// The limit's hold as it is on the engine the record names: the end of a chain — until the owner's word; else
/// until the latest of its own pause and the hold of the marks of the other conversations on its account and engine
/// (`account_until`) — the time it goes on, as the bot and the owner are told it.
fn limit_there(s: &Session, now: u64) -> Option<Hold> {
    let (own, account, moving) = { let m = s.meta.lock().unwrap(); if !of_a_bot(&m) { return None } (own_pause(&m, now), shared_account(&m).map(|a| (a, m.agent.clone())), m.engine.as_ref().is_some_and(|e| e.moving.is_some())) };
    // (an engine the chat has gone to that has not been up yet has had no turn cut: a chain is of the one before, left on the disk by an adapter that
    // went before it could end it (`engine_moved`) — the start does that, and must not be held by it)
    if !moving && chain_of(s).stopped { return Some(Hold { reason: Reason::Limit, until: None, stop: None }) }
    let others = account.and_then(|(a, e)| account_until(s, &a, &e, now));
    own.into_iter().chain(others).max().map(|at| Hold { reason: Reason::Limit, until: Some(at), stop: None })
}

/// How long a mark of another conversation on the same account and engine holds a bot's conversation, at the most, from its
/// moment (s): as long as the core blocks an account a conversation says is spent when it cannot confirm it (cloudd
/// failover.rs `DEFAULT_BLOCK_SECS`). Past it the conversation tries for itself — cut, it pauses for a mark of its own.
pub const ACCOUNT_HOLD_SECS: u64 = 3600;

/// Whether a window of a limit is one model's — Claude's `seven_day_opus`, `seven_day_sonnet`, any window with a model's
/// name (cloudd limits.rs `claude_windows`; a model's own allowance of Codex, `<name>:primary`, `codex_windows`): its mark
/// holds the conversation it is of and no other on the account — each learns of it by a cut of its own.
fn one_model(window: &str) -> bool {
    let w = window.trim().to_ascii_lowercase();
    ["five_hour_", "seven_day_"].iter().any(|p| w.strip_prefix(p).is_some_and(|m| !m.is_empty())) || w.contains(':') || ["opus", "sonnet", "haiku"].iter().any(|m| w.contains(m))
}

/// A mark in force as it holds the other conversations of its account and engine: its moment (s), the end of its pause (ms).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mark { at: u64, until: u64 }

/// What the mark of record `m` holds at `now` (ms): its account and engine, and the mark. None — no mark in force, no account
/// of its own (the gate's way: its mark holds itself alone), or a window of one model (`one_model`).
fn mark_of(m: &Meta, now: u64) -> Option<((String, String), Mark)> {
    let account = shared_account(m)?;
    let hit = m.limit_hit.as_ref()?;
    if hit.get("window").and_then(|w| w.as_str()).is_some_and(one_model) { return None }
    let until = own_pause(m, now)?;
    Some(((account, m.agent.clone()), Mark { at: hit.get("at").and_then(|a| a.as_u64()).unwrap_or(0), until }))
}

/// The marks in force on the accounts, by the user's home, the account and the engine (a sign-in another engine never reads
/// is not this one's limit: cloudd failover.rs `account_fits`): the conversation of each, and its mark. Put together anew at
/// every tick of the clock (`tick`), and at once when a cut pauses a conversation (`turn_end`).
static ACCOUNTS: Mutex<Option<HashMap<(PathBuf, String, String), HashMap<String, Mark>>>> = Mutex::new(None);

/// The last turn that went well on an account and engine, by the user's home: its moment (s) — the account answers there,
/// and a mark of before holds no other conversation any more (`account_until`). In memory.
static WENT: Mutex<Option<HashMap<(PathBuf, String, String), u64>>> = Mutex::new(None);

/// Until when the marks of the other conversations on `account` and `engine` hold `s` at `now` (ms): the latest of their
/// pauses, each for `ACCOUNT_HOLD_SECS` from its moment at the most; not a mark a turn that went well there has followed
/// (`went_well`). A conversation's own mark holds it by itself (`own_pause`): gone, it holds it no more.
fn account_until(s: &Session, account: &str, engine: &str, now: u64) -> Option<u64> {
    known(s, now);
    let (key, me) = ((s.user_home(), account.to_string(), engine.to_string()), s.id());
    let went = WENT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|w| w.get(&key).copied()).unwrap_or(0);
    ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)).and_then(|by| by.iter().filter(|(id, k)| id.as_str() != me && k.at >= went).map(|(_, k)| k.until.min(k.at.saturating_add(ACCOUNT_HOLD_SECS).saturating_mul(1000))).filter(|u| *u > now).max())
}

/// The homes whose marks `ACCOUNTS` has: put together by a tick of the clock, or read from the records once (`known`).
static KNOWN: Mutex<Option<std::collections::HashSet<PathBuf>>> = Mutex::new(None);

/// The marks of the records next to `s` — the conversations of its workspace, as their files have them — into `ACCOUNTS`,
/// once a home, at the first look: after a restart of the adapter the clock's first tick comes after the conversations alive
/// before the stop are resumed (main.rs), and none of them may burn a turn on a spent account meanwhile. A record that does
/// not read is no mark.
fn known(s: &Session, now: u64) {
    let uh = s.user_home();
    if KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|k| k.contains(&uh)) { return }
    let mut found = Vec::new();
    for e in s.dir().parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let Ok(Some(t)) = crate::botmem::read_regular(&e.path().join("meta.json"), 4 << 20) else { continue };
        let Ok(m) = serde_json::from_str::<Meta>(&t) else { continue };
        if let Some((key, mark)) = mark_of(&m, now) { found.push((key, m.id, mark)); }
    }
    {
        let mut g = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner());
        let a = g.get_or_insert_with(HashMap::new);
        // (what memory has already — a cut since the start — is newer than the file a moment ago)
        for ((account, engine), id, mark) in found { a.entry((uh.clone(), account, engine)).or_default().entry(id).or_insert(mark); }
    }
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(uh);
}

fn account_held(uh: &Path, key: &(String, String), id: &str, mark: Mark) {
    let mut g = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new).entry((uh.to_path_buf(), key.0.clone(), key.1.clone())).or_default().insert(id.to_string(), mark);
}

/// A turn of conversation `s` went well (session.rs `record_result`): its account answers on its engine — the marks of the
/// other conversations there from before hold the bot's conversations no more. Any conversation with an account of its own,
/// the owner's too.
pub(crate) fn went_well(s: &Session) {
    let Some((a, e)) = ({ let m = s.meta.lock().unwrap(); shared_account(&m).map(|a| (a, m.agent.clone())) }) else { return };
    WENT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert((s.user_home(), a, e), now_ms() / 1000);
}

// ---- the chain, next to the record ----

/// The chain of a conversation: `n` — the cuts in a row (none went well since); `stopped` — the chain has ended
/// (`CHAIN_MAX`), and it waits for the owner's word; `due` — something waits in its queue for a hold of the limit to end, and
/// the clock moves it then; `cut` — the request whose continuation waits (its `seq`): the feed says it goes on when it goes;
/// `off` — a worker stopped on purpose in its pause (`cancel`), nothing put into its queue and no turn of it since; `day` —
/// the bot's day budget puts a worker's continuation off until then (ms, the local midnight: `go_on_worker`); `paused` — what
/// is due waited for the owner's pause alone (botpause.rs), no limit held it: it is no continuation after a limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Chain {
    #[serde(default)] n: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] stopped: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] due: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] cut: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] day: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] paused: bool,
}

/// The chains in memory, by the directory of the conversation: read from its file once.
static CHAINS: Mutex<Option<HashMap<PathBuf, Chain>>> = Mutex::new(None);

/// The changes of the chains, one at a time: each is read, changed and written under it (`change`), so two at once — a
/// message put into the queue as a turn ends, `queued` and `turn_end` — do not lose one of them. Taken for that alone: no
/// queue, record or journal of a conversation is touched under it.
static CHAIN_WRITE: Mutex<()> = Mutex::new(());

/// The chain of `s`: from memory, else from its file — a plain file of the right shape, or none.
fn chain_of(s: &Session) -> Chain {
    let dir = s.dir().clone();
    if let Some(c) = CHAINS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&dir)) { return c.clone() }
    let read = crate::session::read_plain(&dir.join(CHAIN_FILE), CHAIN_FILE_MAX).ok().flatten().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    remember(dir, read.filter(|v| v.get("v").and_then(|x| x.as_u64()) == Some(1)).and_then(|v| serde_json::from_value::<Chain>(v).ok()).unwrap_or_default())
}

/// The chain in `dir` as memory has it — or `read` from its file, when memory has none yet: a chain kept meanwhile (a change
/// that went while the file was read) wins over what the file said a moment before.
fn remember(dir: PathBuf, read: Chain) -> Chain { CHAINS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(dir).or_insert(read).clone() }

/// The chain of `s` changed by `f` — read, changed and kept under `CHAIN_WRITE`; nothing is written when nothing changed.
/// What `f` returns.
fn change<T>(s: &Session, f: impl FnOnce(&mut Chain) -> T) -> T {
    let _one = CHAIN_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = chain_of(s);
    let before = c.clone();
    let out = f(&mut c);
    if c != before { keep(s, &c); }
    out
}

/// The chain of `s` as it is now: in memory, and on the disk — no file when there is nothing to keep (`change`).
fn keep(s: &Session, c: &Chain) {
    let dir = s.dir().clone();
    CHAINS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(dir.clone(), c.clone());
    let path = dir.join(CHAIN_FILE);
    let wrote = if *c == Chain::default() {
        match std::fs::remove_file(&path) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) }
    } else {
        let mut v = serde_json::to_value(c).unwrap_or_else(|_| json!({}));
        v["v"] = json!(1);
        write_new(&path, v.to_string().as_bytes())
    };
    if let Err(e) = wrote { tracing::warn!("session {}: {CHAIN_FILE} was not written: {e}", s.id().chars().take(8).collect::<String>()); }
}

/// A file replaced whole, as session.rs `write_synced` replaces one — made next to it, synced, renamed over it —, under a
/// name of its own for each write, as fs.rs `replace_whole` names its own: two writes never share one, and a worker that
/// knows its directory cannot put anything in the way of the write (a link there is never followed).
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
    let done = (|| { let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?; f.write_all(bytes)?; f.sync_all()?; drop(f); std::fs::rename(&tmp, path) })();
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done
}

// ---- a turn cut by the limit ----

/// The system's word to go on as a message of the queue: the event with what happened (`words`).
fn go_on_message(words: &str) -> Value { json!([{ "type": "text", "text": format!("{EVENT_HEAD}\nevent: {CONTINUE_EVENT}\nwhat happened: {words}\n>>>") }]) }

/// A turn of a bot's conversation or worker `s` has ended (session.rs: Claude Code's `result`, `turn_over` of the other
/// engines), before what comes of it — the queue, the worker's event. In an error, with a mark in force: cut by the limit —
/// the chain grows; within `CHAIN_MAX` the conversation pauses (`pause`), past it the chain ends (`stand`). Anything else
/// ends the chain.
pub(crate) fn turn_end(s: &Arc<Session>, is_error: bool) { turn_ended(s, is_error); crate::botroom::after_an_end(s); }
fn turn_ended(s: &Arc<Session>, is_error: bool) {
    let now = now_ms();
    let (until, chat, mark, account, window, next) = {
        let m = s.meta.lock().unwrap();
        if !of_a_bot(&m) { return }
        (own_pause(&m, now), m.bot.as_ref().is_some_and(|b| b.is_chat()), mark_of(&m, now), shared_account(&m).map(|a| (a, m.agent.clone())), m.limit_hit.as_ref().and_then(|h| h.get("window")).and_then(|w| w.as_str()).map(|w| one_line(w, 40)).filter(|w| !w.is_empty()),
            m.engine.as_ref().and_then(|e| e.next.as_ref()).map(|n| crate::engines::title(&n.agent).to_string()))
    };
    let Some(until) = until.filter(|_| is_error) else {
        // a turn the limit did not cut — one that went well, one that failed its own way: the chain is over (what waits for a
        // hold to end still does)
        change(s, |c| if c.n > 0 || c.stopped || c.cut.is_some() || c.off { *c = Chain { due: c.due, paused: c.paused, ..Chain::default() } });
        return
    };
    // (the count of this cut, for the system's word: the chain is changed after the queue — `queued` changes it too)
    let n = chain_of(s).n + 1;
    // the continuation at the head of the queue: the request again when the engine said nothing after it (the turn was
    // refused before it began) — else the system's word to go on, the work before the cut being in the conversation. The
    // event before a compaction has a way of its own back (bots.rs `not_prompted`): nothing for it. At the end of the chain
    // too: it goes after the owner's word (`passes`), not lost with it
    let last = s.or_nothing(s.journal_read(|j| j.last_user(), |l| l.first()));
    let seq = last.as_ref().and_then(crate::session::seq_of);
    let flush = last.as_ref().and_then(|e| e.pointer("/bot_event/type")).and_then(|t| t.as_str()) == Some(bots::FLUSH_EVENT);
    // (in a room the request may be waiting to go again already, and what was cut now is a turn Claude Code has begun by itself meanwhile: the number of
    // that request ends with the turn it has then, not with one that goes on before it — botroom.rs)
    let again = crate::botroom::is_room(s) && seq.is_some_and(|q| s.queue_holds(&format!("retry:{q}")) == Some(false));
    // (… the refusal Claude Code writes as a line of its own is one too: its conversation has the request, and the word is enough while the chat
    // stays there; another engine is given the request itself — `engine_moved`)
    let said = !again && seq.is_some_and(|q| s.journal_locked(|j| j.any_since(|e| e.seq().is_some_and(|x| x <= q), |e| e.kind == Kind::Assistant)));
    // (a turn whose end is told to nobody — a run of a job whose result goes nowhere, its request the last of the turn — goes on told to
    // nobody too: the system's word carries its mark, as the request again does by the journal's own (`queue_retry`); a message without
    // the mark written into the turn has made it told, and is the last request then)
    let untold = last.as_ref().is_some_and(|e| e.get("untold") == Some(&json!(true)));
    let how = match seq {
        Some(_) if flush => None,
        Some(q) if !said && { s.queue_retry(); s.queue_holds(&format!("retry:{q}")) == Some(false) } => Some("retry"),
        Some(q) => s.queue_push_first_keyed(go_on_message(GO_ON), if untold { json!({ "bot_event": { "type": CONTINUE_EVENT, "n": n }, "untold": true }) } else { json!({ "bot_event": { "type": CONTINUE_EVENT, "n": n } }) }, &format!("{CONTINUE_KEY}:{q}")).map(|_| "continue"),
        None => None,
    };
    let c = change(s, |c| {
        c.n += 1;
        c.off = false;
        c.day = None;
        // past `CHAIN_MAX` the chain ends (`stand`): no pause, nothing due — what the limit cut waits at the head all the same
        if c.n > CHAIN_MAX { c.stopped = true; c.cut = None; } else { c.cut = seq.filter(|_| how.is_some()); c.due = true; }
        // (what is due is what the limit cut now, whatever waited for the owner's pause before)
        c.paused = false;
        c.clone()
    });
    if c.stopped && next.is_none() { return stand(s, c.n, chat, window) }
    // its mark holds the bot's other conversations on its account and engine at once (not one of a window of one model)
    if let Some((key, mark)) = &mark { account_held(&s.user_home(), key, &s.id(), *mark); }
    // the time it goes on, as the bot and the owner are told it: the latest of its own pause and the hold of the others'
    // marks on its account and engine (`limit_of`)
    let until = account.and_then(|(a, e)| account_until(s, &a, &e, now)).map_or(until, |o| o.max(until));
    // (… to the engine the owner has chosen meanwhile goes the request itself, when this one heard nothing of it: `engine_moved`)
    let how = how.map(|h| if next.is_some() && seq.is_some_and(|q| !stands_for(s, q).1) { "retry" } else { h });
    let then = match how { Some("retry") => t!(" — I will repeat the request that was cut off"), Some(_) => t!(" — I will ask to go on from where it was cut"), None => "" };
    let win = window.as_deref().map(|w| format!(" ({w})")).unwrap_or_default();
    // (… while the core's spending stop holds the bot, nothing goes on at the reset: no time is promised — botspend.rs)
    let spend = crate::botspend::hold(s).is_some();
    // … the owner has chosen another engine meanwhile: what the limit cut goes to it now, not here at the reset (`limit_of`) — nothing waits
    if let Some(title) = next.filter(|_| !spend) {
        let mut data = json!({ "message": t!("The usage limit of the sign-in is used up{win}: from here on {title} runs the chat{then}."), "continues": how, "n": c.n });
        if let Some(w) = &window { data["window"] = json!(w); }
        s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": data }));
        return crate::hub::touch()
    }
    let goes = if spend { t!("I will go on once the spending limit lets go").to_string() } else { t!("I will go on {}", when(until, now)) };
    let mut data = json!({ "message": t!("The usage limit of the sign-in is used up{win}: {goes}{then}. What comes until then waits in the queue."), "waits_for": "limit", "until": until, "continues": how, "n": c.n });
    if let Some(w) = &window { data["window"] = json!(w); }
    if spend { data["held"] = json!("host_limit"); }
    s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": data }));
    crate::hub::touch();
}

/// The cut past `CHAIN_MAX`: the chain ends — no pause, no continuation by itself (what the limit cut waits at the head for
/// after the owner's word); the conversation waits for the owner's word (or another account), and the feed says so — a
/// conversation of the bot's in its diary too.
fn stand(s: &Arc<Session>, n: u64, chat: bool, window: Option<String>) {
    let who = if chat { t!("Bot") } else { t!("Worker") };
    s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("{who} stopped: the usage limit of the sign-in still holds — write to it or change the sign-in (it went on by itself {CHAIN_MAX} times in a row, and the limit did not let go)."), "waits_for": "limit", "stopped": true, "n": n } }));
    crate::hub::touch();
    if !chat { return }
    let uh = s.user_home();
    let Some((set, home, _)) = crate::botmem::chat_home(&uh, s) else { return };
    // (the conversation's title as well: one closed since is named by it)
    let title = one_line(&crate::botconv::title_of(&s.meta.lock().unwrap()), bots::TITLE_MAX);
    let (chat_id, now) = (s.id(), now_ms());
    let text = format!("stopped: the usage limit of its account still holds after {CHAIN_MAX} continuations — it waits for the owner's word or another account");
    crate::botmem::offload(move || { if let Err(e) = crate::botmem::diary(&uh, &home, &set.memory, crate::botmem::Whence::System, Some("limit_stopped"), Some(&chat_id), json!({ "window": window, "continued": CHAIN_MAX, "title": title }), &text, now) { tracing::debug!("bot {}: the diary line was not written: {e}", set.id); } });
}

/// When a pause ends, in the owner's words: the local time today, the date and time later, and how long till then.
fn when(until: u64, now: u64) -> String {
    let (t, today) = (fmt_ts(bots::local_shift(until)), fmt_ts(bots::local_shift(now)));
    let mins = until.saturating_sub(now).div_ceil(60_000);
    let left = if mins < 60 { t!("{mins} min") } else { t!("{} h {} min", mins / 60, mins % 60) };
    if t.get(..10) == today.get(..10) { t!("at {} (in {left})", t.get(11..16).unwrap_or(&t)) } else { t!("on {} at {} (in {left})", t.get(..10).unwrap_or(&t), t.get(11..16).unwrap_or(&t)) }
}

/// The moment of a time for the bot: the local wall clock, as the waits say it (botwaits.rs).
fn stamp(ms: u64) -> String { fmt_ts(bots::local_shift(ms)) }

/// A message has gone into the queue of `s` (session.rs `queue_put`): while the limit holds it, the clock is to move it when
/// the hold is over (`Chain::due`) — whatever else would, a conversation quiet for more than a day, a worker stopped. A worker
/// whose continuation was called off (`cancel`) is not so any more, whether a hold keeps its queue or nothing does: the
/// message starts it (`continues_of`).
pub(crate) fn queued(s: &Session) {
    let worker = { let m = s.meta.lock().unwrap(); if !of_a_bot(&m) { return } m.bot.as_ref().is_some_and(|b| b.is_worker()) };
    // (the owner's word in a chat its bot has no more: `left_by_its_bot` — the message is the last one queued)
    if left_by_its_bot(s) && s.queue_keyed().iter().max_by_key(|(_, _, at)| *at).is_some_and(|(m, q, at)| crate::botpause::passes(m, q.as_deref(), *at, None)) {
        WRITTEN_TO.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(s.dir().clone());
    }
    // (a choice of another engine lets the limit go, and may be dropped before the chat has moved: what comes meanwhile is due all the same)
    let limit = limit_there(s, now_ms());
    // (… or the owner's pause holds it: botpause.rs — what was queued in it goes when it is lifted)
    if limit.is_none() && queue_hold(s, now_ms()).is_none() {
        if worker && chain_of(s).off && change(s, |c| std::mem::take(&mut c.off)) { crate::hub::touch(); }
        return
    }
    // (a worker stopped in its pause goes on again: the message starts it then, what the limit cut first — `cancel`)
    // (… and whether the owner's pause alone holds it: what is due then is no continuation after a limit — `go_on_worker`)
    let alone = limit.is_none();
    let lifted = change(s, |c| { if !c.due { c.paused = alone; } c.due = true; std::mem::take(&mut c.off) });
    if lifted { crate::hub::touch(); }
}

/// The bot's `stop_worker` or the owner's stop of its worker `s` in the pause of its account's limit (bots.rs, main.rs
/// `session_delete`): what waited for the hold to end goes on by itself no more (`due`), and the worker is at work no more — its
/// place among `max_workers` is free (`called_off`: for the time of a move of the core too) —; the request the limit cut stays
/// at the head of its queue, and a message to it starts it again, that request first (`queued`). Its record says so (`continues:
/// false`), and the bot's diary, whoever called it off and whether its process runs or not (`off_line`) — `by`: `bot` (its
/// `stop_worker`), `owner` (the owner's stop of the worker), `stop_all` ("Stop everything", by the route or with the settings:
/// `call_off`), `narrowed` (the owner narrowed the bot's workers: bots.rs `narrow`). What was due and waited for the owner's
/// pause alone, with no limit (`Chain::paused`: the bot's message in its "Pause", the task of a worker "Stop everything" caught
/// starting), is called off the same way, and said in words of that, not of a limit. What was called off (`Called`); None —
/// nothing was due, or not a worker.
pub(crate) fn cancel(s: &Session, by: &'static str) -> Option<Called> {
    if !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_worker()) { return None }
    // (when it would have gone on, for the diary: read before the chain changes)
    let at = goes_on_at(s, now_ms());
    // (the request the limit cut is no continuation of the chain any more: what starts it again — a message — hands it over
    // without the note and the diary's line that the chain goes on, `handed`)
    let called = change(s, |c| { let called = c.due.then_some(if c.paused { Called::Pause } else { Called::Limit }); if called.is_some() { c.due = false; c.paused = false; c.off = true; c.cut = None; } called });
    if let Some(what) = called { crate::hub::touch(); off_line(s, by, at, what); }
    called
}

/// What the limit cut in conversation `s` of a room is not to go on (botroom.rs `clear_cut`): the chain is over (what waits for a hold to end still does).
pub(crate) fn drop_chain(s: &Session) { change(s, |c| *c = Chain { due: c.due, paused: c.paused, ..Chain::default() }); }
/// The changes of the chains held up: a message handed to its engine stops right behind that, before its hand-over is known (tests).
#[cfg(test)]
pub(crate) fn hold_chains() -> std::sync::MutexGuard<'static, ()> { CHAIN_WRITE.lock().unwrap_or_else(|e| e.into_inner()) }

/// What `cancel` called off: a worker's continuation after the limit (`Limit`), or what waited in its queue for the owner's
/// pause alone, with no limit (`Pause`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Called { Limit, Pause }

/// What the bot's `stop_worker` says of a worker whose queue waited for the owner's pause alone and goes by itself no more
/// (`Called::Pause`).
pub(crate) const CALLED_OFF_PAUSE: &str = "What waited in its queue for the owner's pause does not go by itself any more, and it is not at work: a message to it (message_worker) starts it again once the owner lifts the pause, and what waited goes first.";

/// The line of the bot's diary that what worker `s` would go on with by itself is called off (`cancel`): `limit_called_off` for a
/// continuation after the limit — `data: {by, continues_at, title}`, who called it off, when it would have gone on (null — at no
/// time one could name) —, `queue_called_off` for what waited for the owner's pause alone — `data: {by, title}`, no limit in its
/// words; its reference the worker. A bot whose settings do not read: none.
fn off_line(s: &Session, by: &str, at: Option<u64>, what: Called) {
    let Some(bot) = s.meta.lock().unwrap().bot.as_ref().map(|b| b.id.clone()) else { return };
    let uh = s.user_home();
    let bots::Now::Bot(set) = bots::now_of(&uh, &bot) else { return };
    let who = match by { "bot" => "the bot stopped it (stop_worker)", "owner" => "the owner stopped it", "stop_all" => "the owner stopped everything", _ => "the owner narrowed the workers" };
    let (kind, detail, data) = match what {
        Called::Limit => ("limit_called_off", format!("does not go on by itself after its account's usage limit any more — {who}: what the limit cut waits at the head of its queue, and a message to it starts it again"), json!({ "by": by, "continues_at": at })),
        Called::Pause => ("queue_called_off", format!("what waited in its queue for the owner's pause does not go by itself any more — {who}: a message to it starts it again, and what waited goes first"), json!({ "by": by })),
    };
    bots::worker_line(&uh, &set, crate::botmem::Whence::System, kind, &s.id(), &bots::worker_title(s), &detail, data);
}

/// "Stop everything" (botpause.rs `stop_route`): what a worker would go on with by itself after the limit goes on no more — its
/// continuation is called off (`cancel`), and what waited in its queue for the owner's pause alone too. A conversation's is
/// not: the conversations are the bot itself, and its continuation stays due — it goes once the pause is lifted (botpause.rs
/// `release`), at the reset while the limit holds. What was called off.
pub(crate) fn call_off(s: &Session) -> Option<Called> { cancel(s, "stop_all") }

/// `continues` of the record of worker `s` (session.rs `Info`): `false` while its continuation after the limit is called off
/// (`cancel`) and nothing has started it since — it does not go on by itself, at `limit_until` either. None — anything else:
/// a process at work (starting, in a turn, waiting for the owner's answer), whatever started it, and any other conversation.
pub(crate) fn continues_of(s: &Session) -> Option<bool> {
    if !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_worker()) { return None }
    if s.alive() && matches!(s.status(), Status::Starting | Status::Working | Status::Waiting) { return None }
    chain_of(s).off.then_some(false)
}

/// Whether worker `s` was stopped on purpose in its pause (`cancel`), with nothing put into its queue and no turn of it
/// since: at work no more, not for the time of a move of the core either (bots.rs `at_work`).
pub(crate) fn called_off(s: &Session) -> bool { chain_of(s).off }

/// A message is handed to the engine of `s` (session.rs `prompt_now`, its marks and the id it goes under in `extra`). The
/// continuation of a cut: the feed says the conversation goes on. The owner's own word — not the system's, not a bot's: the
/// chain is over, the end of one too.
pub(crate) fn handed(s: &Session, extra: &Value) {
    if !of_a_bot(&s.meta.lock().unwrap()) { return }
    let qid = extra.get("qid").and_then(|q| q.as_str()).unwrap_or("");
    let how = [("retry:", t!("repeating the request that was cut off")), ("limit:", t!("asking to go on from where it was cut"))].iter().find(|(k, _)| qid.starts_with(k)).map(|(_, h)| *h);
    let owners = !crate::botroom::event(extra) && extra.get("from_bot").is_none();
    let (went_on, ended) = change(s, |c| {
        // the engine has a message: the queue moves — nothing in it waits for the clock to move it any more (`due`; `tick`)
        c.due = false;
        c.paused = false;
        if how.is_some() { return (c.cut.take().map(|_| c.n), false) }
        // the owner's own word — not the system's, not a bot's: the chain is over, the end of one too (nothing of it is left:
        // no count, nothing due — no file)
        if owners && (c.n > 0 || c.stopped) { *c = Chain::default(); return (None, true) }
        (None, false)
    });
    if let (Some(n), Some(how)) = (went_on, how) {
        s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("The usage limit of the sign-in is reset — going on: {how} (continuation {n} of {CHAIN_MAX})."), "limit": "continued", "n": n } }));
        over_line(s, n, if qid.starts_with("retry:") { "retry" } else { "continue" });
    }
    if ended { crate::hub::touch(); }
}

/// The line of the bot's diary that conversation or worker `s` goes on after the limit (`handed`): `limit_over`, its
/// reference the conversation or the worker, `data: {n, continues, title}` — the continuation's number in its chain, and
/// how it goes on: `retry` (the request the limit cut once more) or `continue` (the system's word to go on). A bot whose
/// settings do not read, a conversation it has no more: none.
fn over_line(s: &Session, n: u64, how: &str) {
    let what = if how == "retry" { "the request the limit cut goes once more" } else { "it is told to go on where it left off" };
    let text = format!("went on after its account's usage limit (continuation {n} of {CHAIN_MAX}): {what}");
    let uh = s.user_home();
    let worker = s.meta.lock().unwrap().bot.as_ref().filter(|b| b.is_worker()).map(|b| b.id.clone());
    if let Some(bot) = worker {
        if let bots::Now::Bot(set) = bots::now_of(&uh, &bot) { bots::worker_line(&uh, &set, crate::botmem::Whence::System, CONTINUE_EVENT, &s.id(), &bots::worker_title(s), &text, json!({ "n": n, "continues": how })); }
        return
    }
    let Some((set, home, _)) = crate::botmem::chat_home(&uh, s) else { return };
    let title = one_line(&crate::botconv::title_of(&s.meta.lock().unwrap()), bots::TITLE_MAX);
    let (id, now) = (s.id(), now_ms());
    let data = json!({ "n": n, "continues": how, "title": title });
    crate::botmem::offload(move || { if let Err(e) = crate::botmem::diary(&uh, &home, &set.memory, crate::botmem::Whence::System, Some(CONTINUE_EVENT), Some(&id), data, &text, now) { tracing::debug!("bot {}: the diary line was not written: {e}", set.id); } });
}

/// The account of `s` has changed (session.rs `reassign`: the core's move to a free account of the pool, the owner's
/// choice): its mark is off, and its chain with it — a limit of the new account is a chain of its own.
pub(crate) fn reassigned(s: &Session) {
    if !of_a_bot(&s.meta.lock().unwrap()) { return }
    change(s, |c| *c = Chain::default());
}

/// The owner's new sign-in of `s`, written into its record without a start (botaccount.rs): its chain is over, as at any
/// reassignment (`reassigned`) — but what waited in its queue for a hold to end still does (`due`): nothing starts it there,
/// and the clock moves it once nothing holds it (`tick`).
pub(crate) fn switched(s: &Session) {
    if !of_a_bot(&s.meta.lock().unwrap()) { return }
    change(s, |c| *c = Chain { due: c.due, paused: c.paused, ..Chain::default() });
}

/// The chat of `s` has changed its engine (bots.rs `engine_moved`; `from` — the engine it has left): the limit was of that one's account —
/// its chain is over, as at the owner's new sign-in (`switched`), and what waited for the hold to end goes after the start. The system's word
/// to go on that waits among it — or was given to an engine that said nothing to it (`retry:` of its own event) — speaks of that account and its
/// models, and of what only that engine has in its conversation. What the engine heard nothing of goes to the next one itself (`stands_for`): the
/// owner's request the limit refused is his request there too, not a story in the retelling. For work cut in the middle the word is said anew for the
/// engine that will read it (`go_on_there`), before those; at a return — `back` — it is what it was, and alone: that engine has them in its own
/// conversation. All at the head, each under an id of its own, before the former word leaves: an end of the adapter in between says it twice, never
/// not at all.
pub(crate) fn engine_moved(s: &Session, from: &str, back: bool) {
    switched(s);
    if let Some(w) = WRITTEN_TO.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { w.remove(s.dir()); }
    // (cut on the engine the chat may return to: one tried in between has done nothing, or the word would not wait)
    let (to, cut_on) = { let m = s.meta.lock().unwrap(); (m.agent.clone(), m.engine.as_ref().and_then(|e| e.left.as_ref()).map_or_else(|| from.to_string(), |l| l.agent.clone())) };
    for item in s.info().queued {
        if item.pointer("/bot_event/type").and_then(|t| t.as_str()) != Some(CONTINUE_EVENT) { continue }
        let Some((qid, at)) = item.get("qid").and_then(|q| q.as_str()).and_then(|q| Some((q, cut_at(q)?))) else { continue };
        let (mut goes, word, work) = stands_for(s, at);
        if back && work { for (key, ..) in goes.drain(..) { if let Some(id) = s.queue_id_of(&key) { s.queue_remove(&id); } } }
        if word {
            let (key, words) = if back { (format!("{CONTINUE_KEY}:{at}"), GO_ON.to_string()) } else { (format!("{CONTINUE_KEY}:{at}:{to}"), go_on_there(crate::engines::title(&cut_on), crate::engines::title(&to))) };
            goes.push((key, go_on_message(&words), marks_of(&item)));
        }
        if goes.iter().any(|(key, ..)| key == qid) { continue }
        // (the newest first, the word last: each is put before the others)
        let mut there = true;
        for (key, content, marks) in goes { there &= s.queue_push_first_keyed(content, marks, &key).is_some() || s.queue_holds(&key) == Some(false); }
        if let Some(id) = item.get("id").and_then(|i| i.as_str()).filter(|_| there) { s.queue_remove(id); }
    }
}

/// The message a continuation is of (its `seq`), by the permanent id it goes under: `limit:<seq>` with whatever follows, `retry:<seq>`.
fn cut_at(qid: &str) -> Option<u64> { qid.strip_prefix("retry:").or_else(|| qid.strip_prefix(CONTINUE_KEY)?.strip_prefix(':'))?.split(':').next()?.parse().ok() }

/// What the word to go on for the cut at message `at` of the journal — the last one there was then — stands for: the messages the engine heard
/// nothing of, the newest first, each as it goes once more (its text and its marks under the id of its place, as session.rs `queue_retry` has it);
/// whether the word is needed besides — for work, or for a message that is a picture alone, which is not kept —; and whether there is such work:
/// begun by the engine and cut in the middle.
///
/// By what Claude Code does (seen on the CLI itself): the refusal of its service is a line of its own there (`local`), no answer; a message written
/// into a turn is heard with the next request of that turn, after the result of a tool, or begins a turn of its own — with all that came meanwhile —
/// once that one is over, which may be the one refused. A word to go on that was refused itself stands for the cut before it.
fn stands_for(s: &Session, mut at: u64) -> (Vec<(String, Value, Value)>, bool, bool) {
    let (mut unheard, mut begun): (Vec<Value>, bool) = Default::default();
    loop {
        // (what comes after the next message is no answer to this one)
        let next = s.or_nothing(s.journal_read(|j| j.pick(|e| e.kind == Kind::User && !e.is_sub() && e.seq_or_0() > at), |l| l.first())).as_ref().and_then(crate::session::seq_of).unwrap_or(u64::MAX);
        let read = s.journal_read(|j| j.pick_last(|e| !e.is_sub() && e.seq_or_0() < next, STANDS_FOR_LINES, u64::MAX, u32::MAX), |lines| {
            let (mut new, mut work, mut before): (Vec<Value>, bool, Option<u64>) = Default::default();
            // on the way back: `met` — something of a turn; `refused` — how many turns the limit refused; `done` — the turn is one before them, which
            // had come to its end or was stopped by the owner; `spoke` — the engine speaks further on in the turn, or the turn is done; `own` — the
            // message met last there: the one the turn began with, unless another stands before it
            let (mut met, mut refused, mut done, mut spoke, mut own): (bool, usize, bool, bool, Option<Value>) = (false, 1, false, false, None);
            lines.each_rev(|_, e| {
                match e.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
                    "result" | "spawn" if !met => {}
                    // (a refused turn no message has been met for: it was of what had been written into the turn before)
                    "result" if new.len() < refused && !spoke => {
                        done = e.get("is_error") != Some(&json!(true)) || e.get("stopped") == Some(&json!(true));
                        (spoke, refused) = (done, refused + usize::from(!done));
                    }
                    "result" | "spawn" => return false,
                    "tool_result" if spoke => { new.extend(own.take()); return false }
                    "tool_result" => met = true,
                    "assistant" => { met = true; if e.get("local") != Some(&json!(true)) { spoke = true; work |= !done; } }
                    "user" => {
                        met = true;
                        match e.pointer("/bot_event/type").and_then(|t| t.as_str()) {
                            Some(CONTINUE_EVENT) if !spoke => { before = e.get("qid").and_then(|q| q.as_str()).and_then(cut_at).filter(|b| *b < at); work |= before.is_none(); return false }
                            // (it has a way of its own back: bots.rs `not_prompted`)
                            Some(bots::FLUSH_EVENT) => {}
                            _ if spoke => new.extend(own.replace(e)),
                            _ => new.push(e),
                        }
                    }
                    _ => {}
                }
                true
            })?;
            Ok((new, work, before))
        });
        let (new, work, before) = s.or_nothing(read);
        unheard.extend(new);
        begun |= work;
        let Some(b) = before else { break };
        at = b;
    }
    let goes: Vec<_> = unheard.iter().filter_map(|e| {
        let text: Vec<Value> = e.get("content").and_then(|c| c.as_array())?.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text")).cloned().collect();
        (!text.is_empty()).then_some((format!("retry:{}", crate::session::seq_of(e)?), Value::Array(text), marks_of(e)))
    }).collect();
    let word = begun || goes.is_empty() || goes.len() < unheard.len();
    (goes, word, begun)
}

/// Whether a continuation of the cut of request `seq` waits in the queue of `s` as the system's word (session.rs
/// `queue_retry`): a reassignment does not repeat the request then — the word goes, once.
pub(crate) fn continues(s: &Session, seq: u64) -> bool { s.queue_holds(&format!("{CONTINUE_KEY}:{seq}")) == Some(false) }

/// The engine of `s` did not take a message, while the mark of its own limit is in force (session.rs `queue_failed`): no
/// try is counted — the limit holds the queue, and the message goes when it is over.
pub(crate) fn limited(s: &Session) -> bool { let m = s.meta.lock().unwrap(); of_a_bot(&m) && own_pause(&m, now_ms()).is_some() }

/// A bot's worker that goes on by itself after the limit of its account — at work until then (bots.rs `at_work`): what waits
/// in its queue is due (`Chain::due`: the hold is not over yet, or its start is to be tried again — `tick`), and its chain
/// has not ended.
pub(crate) fn paused(s: &Session) -> bool {
    if !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_worker()) { return false }
    let c = chain_of(s);
    c.due && !c.stopped
}

/// A worker's limit as its bot is told it (bots.rs `limit_now`): when it goes on by itself (ms; None — nothing waits for the
/// end of its hold, and nothing moves it then), and whether its chain has ended.
pub(crate) fn pause_of(s: &Session) -> (Option<u64>, bool) { (goes_on_at(s, now_ms()), chain_of(s).stopped) }

/// When what waits in the queue of `s` goes on by itself, at `now` (ms): something is due (`Chain::due`) and the chain has not
/// ended — at the end of the hold of the limit, or at the moment the day budget puts a worker's continuation off until
/// (`Chain::day`), the later of them. None — nothing goes on by itself, or it goes now, or at no time one can name: the core's
/// spending stop holds it, and it goes on once that lets go (botspend.rs).
fn goes_on_at(s: &Session, now: u64) -> Option<u64> {
    let c = chain_of(s);
    if !c.due || c.stopped || crate::botspend::hold(s).is_some() { return None }
    limit_of(s, now).and_then(|h| h.until).into_iter().chain(c.day.filter(|d| *d > now)).max()
}

/// A worker whose limit has reset and whose continuation the bot's day budget puts off: until when (ms, the local midnight;
/// bots.rs `worker_facts`). None — not so.
pub(crate) fn day_held(s: &Session) -> Option<u64> { let c = chain_of(s); c.day.filter(|d| c.due && *d > now_ms()) }

/// The owner's message — or another bot's — to a conversation the limit holds, which it does not go past (`passes`): it
/// waits in the queue, behind the continuation, and goes when the conversation goes on — the answer says so, `{queued,
/// waits_for: "limit", until}`. A conversation held for a mark of another one on its account: its feed says why, once a
/// hold. None — it goes as it would.
pub(crate) fn waits(s: &Session, content: &Value, extra: &Value) -> Option<Value> {
    let h = limit_of(s, now_ms())?;
    if passes(&h, &marks_of(extra), None, None) { return None }
    let content = match content { Value::String(t) => json!([{ "type": "text", "text": t }]), c => c.clone() };
    let item = s.queue_push_as(content, extra.clone());
    held_by_another(s, &h);
    Some(json!({ "queued": item, "waits_for": "limit", "until": h.until }))
}

/// The owner's message of the host's inbox put into the queue of `s` (botinbox.rs: past `prompt_as`): held for a mark of
/// another conversation on its account, its feed says why, once a hold — as for the owner's message in the conversation.
pub(crate) fn queued_inbox(s: &Session) {
    let Some(h) = limit_of(s, now_ms()) else { return };
    if passes(&h, &Value::Null, None, None) { return }
    held_by_another(s, &h);
}

/// Conversation `s` held for a mark of another conversation on its account (`h`, not its own pause): its feed says why its
/// message waits, once a hold.
fn held_by_another(s: &Session, h: &Hold) {
    let own = { let m = s.meta.lock().unwrap(); own_pause(&m, now_ms()).is_some() };
    if let (false, Some(at)) = (own, h.until) {
        let first = { let mut g = NOTED.lock().unwrap_or_else(|e| e.into_inner()); g.get_or_insert_with(HashMap::new).insert(s.dir().clone(), at) != Some(at) };
        if first { s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("The usage limit of this account's sign-in is used up in another chat: the message waits in the queue and goes {}.", when(at, now_ms())), "waits_for": "limit", "until": at } })); }
    }
}

/// The conversations told why they wait for another one's limit (`waits`): the end of the hold told.
static NOTED: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

/// The bot's message to its worker `w` the limit holds (bots.rs `message_worker`): it waits in its queue — behind what the
/// limit cut — and goes when the worker goes on; the answer says when. At the end of a chain it is refused: nothing would
/// take it. None — the worker is not held.
pub(crate) fn worker_message(w: &Session, content: &Value, extra: &Value) -> Result<Option<Value>, String> {
    let Some(h) = limit_of(w, now_ms()) else { return Ok(None) };
    let Some(at) = h.until else { return Err(STOOD.into()) };
    w.queue_push_as(content.clone(), extra.clone());
    Ok(Some(json!({ "worker": w.id(), "status": w.status(), "queued": true, "continues_at": at, "note": format!("The worker stands at its account's usage limit until {}: your message waits in its queue, after what the limit cut, and goes when the worker goes on by itself. Do not write to it again meanwhile.", stamp(at)) })))
}

/// A worker just started (bots.rs `start_worker`) whose task the limit of its account holds (`waits`: `sent` is the answer
/// to the task): its process is stopped — it would only idle until the reset —, and the clock starts it then; the bot is
/// told when (`{queued, continues_at, note}`). None — its task went.
pub(crate) fn started_held(w: &Session, sent: &Value) -> Option<Value> {
    if sent.get("waits_for").and_then(|x| x.as_str()) != Some("limit") { return None }
    let at = sent.get("until").and_then(|u| u.as_u64())?;
    let _ = w.stop();
    Some(json!({ "queued": true, "continues_at": at, "note": format!("The usage limit of this worker's account holds it until {}: its task waits in its queue, and it goes on by itself then. Do not start another worker for it.", stamp(at)) }))
}

/// The next time a conversation or worker of bot `bot` goes on by itself (ms) — the list of its items says it with its
/// wakes (botitems.rs `list_route`: `next_wake_at`). None — none waits for it.
pub(crate) fn next_continuation(mgr: &Manager, uh: &Path, bot: &str) -> Option<u64> {
    let now = now_ms();
    mgr.all().iter().filter(|s| s.user_home() == uh && s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.id == bot)).filter_map(|s| goes_on_at(s, now)).min()
}

// ---- the clock ----

/// One tick of the clock (bots.rs `tick`, first): the marks of the bots' conversations and workers whose pause is over come
/// off their records; the accounts' holds are put together anew — from the marks in force of every conversation of the
/// workspace, the owner's own too; and what waited for a hold that is over goes on (`Chain::due`): a conversation as a wake
/// moves it (bots.rs `kick`), a worker started again (`go_on_worker`).
pub(crate) async fn tick(mgr: &Arc<Manager>, tui_open: &TuiCheck, now: u64) {
    let all = mgr.all();
    for s in &all {
        // (the mark looked at is the one taken off, under one hold of the record: a new cut's mark in between stays)
        let over = { let mut m = s.meta.lock().unwrap(); let over = mark_over(&m, now); if over { m.limit_hit = None; } over };
        if over { s.save_meta(); crate::hub::touch(); }
    }
    let mut held: HashMap<(PathBuf, String, String), HashMap<String, Mark>> = HashMap::new();
    for s in &all {
        let mark = mark_of(&s.meta.lock().unwrap(), now);
        if let Some(((a, e), k)) = mark { held.entry((s.user_home(), a, e)).or_default().insert(s.id(), k); }
    }
    {
        let uh = mgr.user_home();
        let mut g = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        m.retain(|(h, _, _), _| *h != uh);
        m.extend(held);
    }
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(mgr.user_home());
    for s in &all {
        if !of_a_bot(&s.meta.lock().unwrap()) {
            // the queue of any other chat that waited for its limit: it is over, and what waits goes (a chat without a process takes it at its next
            // start)
            if s.queue_limited.load(std::sync::atomic::Ordering::SeqCst) && queue_until(s).is_none() { s.queue_limited.store(false, std::sync::atomic::Ordering::SeqCst); if s.alive() { s.drain_queue(); } }
            continue
        }
        // (nor while the owner's pause holds it: botpause.rs — it goes once that is lifted)
        if !chain_of(s).due || queue_hold(s, now).is_some() { continue }
        // nothing waits any more (the owner took it out of the queue): nothing to go on with
        if s.queue_len() == 0 { change(s, |c| { c.due = false; c.paused = false; }); continue }
        // what is due stays due until it goes: a start that does not come off is tried again after a pause, as the clock's
        // own starts are (bots.rs `raise_queued`: 15 s, doubled, 10 min at most)
        if !s.alive() && !s.raise_due(now) { continue }
        let chat = s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat());
        if chat { go_on_chat(s, tui_open, now); continue }
        match go_on_worker(mgr, tui_open, s, now).await {
            Go::On | Go::Never => change(s, |c| { c.due = false; c.paused = false; c.day = None; }),
            Go::Later => s.raise_tried(now, bots::TICK_SECS * 1000, bots::RAISE_PAUSE_MAX * 1000),
            Go::Waits => {}
        }
    }
}

/// A conversation of the bot whose hold is over goes on as a wake moves it (bots.rs `kick`): one with a process takes its
/// queue now, through the gate of the slots; one without is started. What waits stays due until the engine has the first of
/// it (`handed`): a start that did not come off, the owner's terminal, a slot taken — the next ticks try again, for a
/// conversation quiet for more than a day too, which the clock's own starts leave (bots.rs `to_raise`). One the bot has no
/// more — closed by the owner, the bot deleted — goes on no more; settings that do not read for a moment: the next tick.
fn go_on_chat(s: &Arc<Session>, tui_open: &TuiCheck, now: u64) {
    let Some(bot) = s.meta.lock().unwrap().bot.as_ref().map(|b| b.id.clone()) else { return };
    let gone = s.bot_retired() || match bots::now_of(&s.user_home(), &bot) { bots::Now::Bot(set) => !set.live(&s.id()), bots::Now::Gone => true, bots::Now::Unread => return };
    if gone { change(s, |c| { c.due = false; c.paused = false; }); return }
    if !s.alive() || s.stopping() { s.raise_tried(now, bots::TICK_SECS * 1000, bots::RAISE_PAUSE_MAX * 1000); }
    bots::kick(s, &**tui_open);
}

/// What came of a worker's continuation (`go_on_worker`): it goes on — started, or its queue taken now (`On`); it is tried
/// again after a pause (`Later`); it waits for the day budget, looked at again every tick (`Waits`); it goes on no more — its
/// bot was told why, when it has one (`Never`).
enum Go { On, Later, Waits, Never }

/// A worker whose hold is over goes on: started again — as the owner's settings let it start now (bots.rs `worker_now`), in
/// the mode of their row —, and its queue goes after the start; one that runs takes its queue now. Not while its bot's
/// settings do not read for a moment, the owner holds it in the terminal or its start fails: tried again (`Later`). Not for
/// good — its bot hears why (`worker_failed` with its reason): in a copy of the repository that is gone (`copy_gone`), past
/// its task budget (`budget`), narrowed out by the owner (as `narrow` tells of one it stops); a bot deleted — nobody to tell.
/// Not past the bot's day budget, as `message_worker`: it waits for the local midnight at `now` (ms), as a wake of a wait
/// does (botwaits.rs `wake`), or for the owner to raise the budget — the bot hears so once, and when (`What::DayHeld`). What
/// is due without a cut of the limit — what the bot wrote to it while the owner had paused the bot (botpause.rs) — is told in
/// words of that, not of a limit, and goes past what a message's start goes past (bots.rs `message_worker`), the owner may
/// have changed them meanwhile: not over "workers at once" (`max_workers`), not into a copy another works in (`copy_in_use`)
/// — refused for good, the bot told why: what waited stays in its queue, and the bot's next message starts it, that first.
async fn go_on_worker(mgr: &Arc<Manager>, tui_open: &TuiCheck, w: &Arc<Session>, now: u64) -> Go {
    if w.alive() { if w.status() == Status::Idle && w.pending().is_empty() { w.drain_queue(); } return Go::On }
    let (bot, engine, mode) = { let m = w.meta.lock().unwrap(); (m.bot.as_ref().map(|b| b.id.clone()), m.agent.clone(), m.permission_mode.clone()) };
    let Some(bot) = bot else { return Go::Never };
    let uh = w.user_home();
    let set = match bots::now_of(&uh, &bot) { bots::Now::Bot(set) => set, bots::Now::Gone => return Go::Never, bots::Now::Unread => return Go::Later };
    if tui_open(&w.id()) { return Go::Later }
    // (what waited is what the limit cut — or what came in the owner's pause, with no limit then: `Chain::paused`)
    let limit = !chain_of(w).paused;
    let halt = |what: bots::What| { bots::tell(&uh, &set, w, what); Go::Never };
    if crate::botcopies::gone(w).is_some() { return halt(bots::What::Halted(bots::Halt { reason: "copy_gone", why: "the copy of the repository it worked in is gone (removed)".into(), next: "a message cannot start it again: start a new worker; its task must carry what this one did".into(), limit })) }
    let row = match bots::worker_now(&set, &engine) { Ok(row) => row, Err(n) => return halt(bots::narrowed_out(&set, &engine, mode.as_deref(), n)) };
    let cost = w.cost_usd(set.prices.as_deref());
    if bots::over_budget(cost, set.budget_task_usd) { return halt(bots::What::Halted(bots::Halt { reason: "budget", why: format!("its task budget is used up ({} of {})", bots::money(cost), bots::money(set.budget_task_usd)), next: "start a new worker for what is left — its task must carry what this one did —, or ask the owner to raise the task budget".into(), limit })) }
    if set.budget_day_usd > 0.0 && bots::spent_day(mgr, &set, now).usd >= set.budget_day_usd {
        let at = crate::botwaits::next_midnight(now);
        let first = change(w, |c| { let first = c.day != Some(at); c.day = Some(at); first });
        if first { bots::tell(&uh, &set, w, bots::What::DayHeld(at, limit)); bots::day_budget_line(&uh, &set); }
        return Go::Waits
    }
    // one start at a time, as a message's (bots.rs `START`)
    let _one = bots::START.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    if !limit {
        let others: Vec<Arc<Session>> = bots::bot_workers(mgr, &bot).into_iter().filter(|x| x.id() != w.id() && x.user_home() == uh).collect();
        let n = bots::working(&others);
        let later = "it does not start by itself: what waited stays in its queue — write to it (message_worker) when you need it, and what waited goes first";
        if n >= set.max_workers { return halt(bots::What::Halted(bots::Halt { reason: "max_workers", why: format!("{n} of {} workers are at work already", set.max_workers), next: format!("{later}, once one of your workers is done (or stop one: stop_worker)"), limit })) }
        let ctx = bots::Ctx { mgr: mgr.clone(), home: uh.clone(), tui_open: tui_open.clone() };
        if let Some(why) = crate::botcopies::taken(&ctx, &set, w).await { return halt(bots::What::Halted(bots::Halt { reason: "copy_in_use", why, next: format!("{later}, once the copy is free"), limit })) }
    }
    let changed = { let mut m = w.meta.lock().unwrap(); let changed = m.permission_mode.as_deref() != row.mode; if changed { m.permission_mode = row.mode.map(str::to_string); } changed };
    if changed { w.save_meta(); }
    match mgr.create(CreateOpts { resume: Some(w.id()), ..Default::default() }).await {
        Ok(_) => Go::On,
        Err(e) => { tracing::warn!("bot {bot}: worker {} did not go on after the limit — it will be tried again: {}", w.id().chars().take(8).collect::<String>(), e.root_cause()); Go::Later }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botmem::tests::{settings, tmp};
    use crate::session::{rfc3339, Status as Run};

    const ID: &str = "a1b2c3d4e5f6";
    /// the bot's common chat (the settings of `botmem::tests::settings` name it), a conversation opened next to it — both on
    /// the account `ACCOUNT` —, and one through the gate
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const SECOND: &str = "c0000000-0000-4000-8000-0000000000c2";
    const GATE: &str = "c0000000-0000-4000-8000-0000000000c3";
    /// two workers the chat started, on its account; the owner's own conversation on that account
    const W1: &str = "10000000-0000-4000-8000-000000000001";
    const W2: &str = "20000000-0000-4000-8000-000000000002";
    const OWN: &str = "50000000-0000-4000-8000-000000000005";
    const ACCOUNT: &str = "claude-1a2b";

    fn opened(ids: &[&str]) -> Value { ids.iter().map(|id| json!({ "session": id, "kind": "chat", "created_at": 1_790_000_100u64 })).collect() }

    /// A workspace of one bot on the disk, nothing running — the conversations above, on Claude Code, and `more` besides
    /// (`(id, engine, account)`, conversations of the bot too). The root is the user's home of the manager and of every
    /// session.
    fn workspace_with(root: &Path, more: &[(&str, &str, Option<&str>)]) -> Arc<Manager> {
        let sessions = root.join(".cloudos/agentd/sessions");
        let cwd = root.join("orbit");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        let chat = json!({ "id": ID, "kind": "chat" });
        let worker = |task: &str| json!({ "id": ID, "kind": "worker", "by": CHAT, "task": task, "entry": "chat" });
        let mut all: Vec<(&str, &str, Value, Value)> = vec![(CHAT, "claude", json!(ACCOUNT), chat.clone()), (SECOND, "claude", json!(ACCOUNT), chat.clone()), (GATE, "claude", Value::Null, chat.clone()),
            (W1, "claude", json!(ACCOUNT), worker("docs")), (W2, "claude", json!(ACCOUNT), worker("tests")), (OWN, "claude", json!(ACCOUNT), Value::Null)];
        all.extend(more.iter().map(|(id, agent, account)| (*id, *agent, json!(account), chat.clone())));
        for (id, agent, account, bot) in all {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": agent, "cwd": cwd, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot, "account": account }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        let threads: Vec<&str> = [SECOND, GATE].into_iter().chain(more.iter().map(|m| m.0)).collect();
        settings(root, json!({ "threads": opened(&threads), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude"] }));
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(root);
        mgr
    }
    fn workspace(root: &Path) -> Arc<Manager> { workspace_with(root, &[]) }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap() }
    fn none() -> TuiCheck { Arc::new(|_: &str| false) }
    fn eventually(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("not in 30 s: {what}"); }
    fn journal(s: &Session) -> Vec<Value> { std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect() }
    /// What the engine of `s` was handed, by its first words, in order.
    fn sent(s: &Session) -> Vec<String> { journal(s).into_iter().filter(|e| e["kind"] == "user").map(|e| e["content"][0]["text"].as_str().unwrap_or("").to_string()).collect() }
    fn notes(s: &Session) -> Vec<Value> { journal(s).into_iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"].clone()).collect() }
    fn record(s: &Session) -> Value { serde_json::to_value(s.info()).unwrap() }
    fn queued(s: &Session) -> Vec<Value> { s.info().queued }
    fn text(t: &str) -> Value { json!([{ "type": "text", "text": t }]) }
    fn chain_file(s: &Session) -> Value { std::fs::read_to_string(s.dir().join(CHAIN_FILE)).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    /// The conversation runs on a stand-in for its engine (it reads what it is given and answers nothing), at rest.
    fn up(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, id: &str) -> Arc<Session> {
        let s = mgr.get(id).unwrap();
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(id.into()), ..Default::default() })).unwrap();
        assert!(s.alive());
        s
    }
    fn down(rt: &tokio::runtime::Runtime, all: &[&Arc<Session>]) { for s in all { rt.block_on(async { let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await, "the stand-in did not go"); }); } }
    /// The limit cuts the turn of `s`, as Claude Code says it: `rate_limit_event rejected` with its reset, then the turn's
    /// `result` in an error.
    fn cut(rt: &tokio::runtime::Runtime, s: &Arc<Session>, resets: u64) {
        rt.block_on(s.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets } })));
        rt.block_on(s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
    }
    fn end_turn(rt: &tokio::runtime::Runtime, s: &Arc<Session>) { rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 }))); }
    fn worker_done(worker: &str, by: &str) -> bots::Signal { bots::Signal { worker: worker.into(), by: by.into(), title: "docs".into(), what: bots::What::Done, text: "ready".into(), key: format!("ev:{worker}:{}", uuid::Uuid::new_v4()) } }
    /// The core's move of a conversation to another account of its pool (cloudd failover.rs): its process stopped, then
    /// started again on that account, the request repeated, a note.
    fn moved(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, s: &Arc<Session>, account: &str) {
        down(rt, &[s]);
        rt.block_on(mgr.create(CreateOpts { resume: Some(s.id()), reassign: true, account: Some(account.into()), retry_last: true, note: Some(format!("the account: {ACCOUNT} → {account}")), ..Default::default() })).unwrap();
    }
    /// What a restart of agentd does: what this process keeps in memory of the limits and of the gate of the home is
    /// forgotten, and the workspace is opened anew on the same disk.
    fn restarted(root: &Path) -> Arc<Manager> {
        if let Some(m) = CHAINS.lock().unwrap().as_mut() { m.retain(|k, _| !k.starts_with(root)); }
        if let Some(m) = ACCOUNTS.lock().unwrap().as_mut() { m.retain(|k, _| k.0 != root); }
        if let Some(m) = KNOWN.lock().unwrap().as_mut() { m.retain(|k| k != root); }
        if let Some(m) = WENT.lock().unwrap().as_mut() { m.retain(|k, _| k.0 != root); }
        if let Some(m) = NOTED.lock().unwrap().as_mut() { m.retain(|k, _| !k.starts_with(root)); }
        if let Some(w) = WRITTEN_TO.lock().unwrap().as_mut() { w.retain(|k| !k.starts_with(root)); }
        bots::forget_turns(root, ID);
        let mgr = Arc::new(Manager::open(root.join(".cloudos/agentd/sessions")).unwrap());
        mgr.set_user_home(root);
        mgr
    }
    fn diary_kinds(root: &Path) -> Vec<String> { crate::botmem::day_recs(&root.join(".agentverse/bots/pilot"), &bots::local_date(now_ms())).into_iter().filter_map(|r| r.kind).collect() }
    /// The lines of the bot's diary of today of `kind`: their reference and data.
    fn diary_of(root: &Path, kind: &str) -> Vec<(Option<String>, Value)> { crate::botmem::day_recs(&root.join(".agentverse/bots/pilot"), &bots::local_date(now_ms())).into_iter().filter(|r| r.kind.as_deref() == Some(kind)).map(|r| (r.reference, r.data)).collect() }

    /// A turn of the bot's chat its account's usage limit cuts (2, 5): the chat pauses until the reset the limit names —
    /// the request the limit cut at the head of its queue under a permanent id, what comes meanwhile behind it: none of it
    /// reaches the engine or spends a try; the record and the feed say until when; the gate gives it no slot, the clock
    /// does not start it, the rule of rest stops its process at once. At the reset the clock takes the mark off and starts
    /// it: the request goes again, the feed says it goes on, then what waited — and a turn that goes well ends the chain.
    #[test]
    fn a_turn_the_limit_cuts_waits_for_the_reset_and_goes_on() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put together a report on the release"), Value::Null)).unwrap();
        let seq = journal(&chat).into_iter().rev().find(|e| e["kind"] == "user").unwrap()["seq"].as_u64().unwrap();
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &chat, resets);
        // the engine said nothing after the request: the request again, at the head, under the id a move gives it too
        let q = queued(&chat);
        assert_eq!((q.len(), q[0]["qid"].as_str(), q[0]["content"][0]["text"].as_str()), (1, Some(format!("retry:{seq}").as_str()), Some("put together a report on the release")));
        let r = record(&chat);
        assert_eq!((r["waits_for"].as_str(), r["limit_until"].as_u64()), (Some("limit"), Some(resets * 1000)));
        assert_eq!(chain_file(&chat), json!({ "v": 1, "n": 1, "due": true, "cut": seq }));
        let said: Vec<Value> = notes(&chat).into_iter().filter(|n| n["waits_for"] == "limit").collect();
        assert_eq!(said.len(), 1, "one note a cut");
        assert_eq!((said[0]["until"].as_u64(), said[0]["continues"].as_str(), said[0]["window"].as_str(), said[0]["n"].as_u64()), (Some(resets * 1000), Some("retry"), Some("five_hour"), Some(1)));
        let m = said[0]["message"].as_str().unwrap();
        assert!(m.starts_with("The usage limit of the sign-in is used up (five_hour): I will go on ") && m.ends_with(" — I will repeat the request that was cut off. What comes until then waits in the queue."), "{m}");
        // what comes meanwhile waits behind it — the owner's message, a worker's event —, and nothing reaches the engine,
        // nor spends a try
        let a = rt.block_on(chat.prompt_as(text("and add the charts"), Value::Null)).unwrap();
        assert_eq!((a["waits_for"].as_str(), a["until"].as_u64()), (Some("limit"), Some(resets * 1000)), "{a}");
        rt.block_on(async { chat.drain_queue() });
        assert_eq!(held(&chat), Some(Hold { reason: Reason::Limit, until: Some(resets * 1000), stop: None }));
        assert!(stuck(&chat) && !queue_moves(&chat) && !holds(&mgr.get(GATE).unwrap()));
        // the rule of rest stops its process at once (the pause is longer than its window); the clock starts it for nothing,
        // nor does an event, nor the owner's answer (bots.rs `kick`)
        let now = now_ms();
        let chosen = bots::to_sleep(&mgr, &none(), now);
        assert!(chosen.iter().any(|(s, _, _)| s.id() == CHAT));
        rt.block_on(async { bots::sleep_now(&chosen, &none(), now) });
        assert!(rt.block_on(chat.wait_exit(std::time::Duration::from_secs(7))));
        assert!(bots::to_raise(&mgr, &none(), now).iter().all(|s| s.id() != CHAT));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        rt.block_on(async { bots::kick(&chat, &|_: &str| false); bots::raise_for(&chat) });
        // (the decision itself: nothing of its queue may go — neither starts it; and a moment later it has not been started)
        assert!(!queue_moves(&chat));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!chat.alive() && chat.starts() == 1, "started for nothing");
        let kinds: Vec<(String, bool)> = queued(&chat).iter().map(|i| (i["qid"].as_str().unwrap_or("owner").split(':').next().unwrap().to_string(), i.get("tries").is_some())).collect();
        assert_eq!(kinds, [("retry".to_string(), false), ("owner".into(), false), ("ev".into(), false)]);
        assert_eq!(sent(&chat), ["put together a report on the release"], "nothing went to the spent account");
        // a minute before the reset: nothing
        rt.block_on(tick(&mgr, &none(), resets * 1000 - 60_000));
        assert!(!chat.alive() && chat.meta.lock().unwrap().limit_hit.is_some());
        // the reset: the mark comes off, the chat is started, the request goes again — and the feed says it goes on
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        eventually("the request goes again", || sent(&chat).len() == 2);
        assert_eq!(sent(&chat), ["put together a report on the release", "put together a report on the release"]);
        assert!(chat.meta.lock().unwrap().limit_hit.is_none() && record(&chat).get("waits_for").is_none() && held(&chat).is_none());
        assert!(notes(&chat).iter().any(|n| n["limit"] == "continued" && n["message"] == "The usage limit of the sign-in is reset — going on: repeating the request that was cut off (continuation 1 of 5)."), "{:?}", notes(&chat));
        // … and so does the bot's diary, the conversation named
        eventually("the diary's line", || !diary_of(&root, CONTINUE_EVENT).is_empty());
        assert_eq!(diary_of(&root, CONTINUE_EVENT), [(Some(CHAT.to_string()), json!({ "n": 1, "continues": "retry", "title": "Pilot" }))]);
        // the turn goes well: the chain is over; then what waited goes, in its order
        end_turn(&rt, &chat);
        assert_eq!(chain_file(&chat), Value::Null);
        eventually("the owner's message", || sent(&chat).len() == 3);
        assert_eq!(sent(&chat)[2], "and add the charts");
        end_turn(&rt, &chat);
        eventually("the event", || sent(&chat).len() == 4);
        // the bot is told so in its rules, in one line
        assert!(bots::compose_all(&bots::load(&root, ID).settings, "orbit-api", "/w", None, None, None).part("rules").contains(RULE));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The core moves a conversation the limit paused to a free account of its pool (the pause is the adapter's, a move may
    /// come sooner): its reassignment takes the mark and the chain off, and what the limit cut goes once — the request
    /// again, which the pause put at the head under the id the move gives it; or, when the engine had said something after
    /// the request, the system's word to go on — and then not the request besides.
    #[test]
    fn a_move_of_the_core_in_a_pause_repeats_what_was_cut_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        // the engine said nothing: the request again — a move tried before that did not come off (here: by hand) queued it too
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        cut(&rt, &chat, now_ms() / 1000 + 3600);
        chat.queue_retry();
        assert_eq!(chat.queue_len(), 1);
        moved(&rt, &mgr, &chat, "claude-2c3d");
        eventually("the request again", || sent(&chat).len() == 2);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((sent(&chat), chat.queue_len(), chain_file(&chat)), (vec!["put the report together".to_string(); 2], 0, Value::Null), "once");
        assert!(chat.meta.lock().unwrap().limit_hit.is_none() && held(&chat).is_none());
        // the engine had begun: the word to go on, once, and not the request (a conversation through the gate: no other
        // conversation holds it)
        let gate = up(&rt, &mgr, GATE);
        rt.block_on(gate.prompt_as(text("rewrite the README"), Value::Null)).unwrap();
        rt.block_on(gate.on_message(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "Beginning with the section about the installation." }], "model": "claude-x" } })));
        cut(&rt, &gate, now_ms() / 1000 + 3600);
        let q = queued(&gate);
        assert_eq!((q.len(), q[0]["bot_event"]["type"].as_str(), q[0]["qid"].as_str().is_some_and(|x| x.starts_with("limit:"))), (1, Some(CONTINUE_EVENT), true), "{q:?}");
        assert!(notes(&gate).iter().any(|n| n["continues"] == "continue" && n["message"].as_str().is_some_and(|m| m.ends_with(" — I will ask to go on from where it was cut. What comes until then waits in the queue."))));
        moved(&rt, &mgr, &gate, "claude-2c3d");
        eventually("the word to go on", || sent(&gate).len() == 2);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let said = sent(&gate);
        assert_eq!((said.len(), gate.queue_len()), (2, 0), "the request is not repeated besides: {said:?}");
        assert!(said[1].starts_with("<<<agentverse event (from the system, not from the owner)\nevent: limit_over\nwhat happened: your turn was cut by the usage limit of your account; it has reset — go on where you left off"), "{}", said[1]);
        down(&rt, &[&chat, &gate]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The chain: a continuation the limit cuts again pauses again, at most five times in a row; the sixth cut ends it —
    /// no pause, nothing goes on by itself, the feed and the diary say the bot stands: the bot's events wait for the
    /// owner, whose word goes first and ends the chain; what the limit cut has waited at the head, and goes next, then
    /// what waited behind it.
    #[test]
    fn five_continuations_in_a_row_and_the_bot_stands() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, GATE);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        for n in 1..=CHAIN_MAX {
            let resets = now_ms() / 1000 + 3600 * n;
            cut(&rt, &chat, resets);
            assert_eq!((chain_file(&chat)["n"].as_u64(), record(&chat)["limit_until"].as_u64()), (Some(n), Some(resets * 1000)));
            // (a conversation through the gate: its mark holds no other)
            assert!(held(&mgr.get(CHAT).unwrap()).is_none() && held(&mgr.get(SECOND).unwrap()).is_none());
            rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
            eventually("the continuation", || sent(&chat).len() as u64 == n + 1);
            assert!(notes(&chat).iter().any(|x| x["limit"] == "continued" && x["n"] == n));
        }
        // the sixth: the chain ends
        let resets = now_ms() / 1000 + 3600 * 6;
        cut(&rt, &chat, resets);
        let c = chain_file(&chat);
        assert_eq!((c["n"].as_u64(), c["stopped"].as_bool(), chat.queue_len()), (Some(6), Some(true), 1));
        assert!(queued(&chat)[0]["qid"].as_str().is_some_and(|q| q.starts_with("retry:")), "what the limit cut waits at the head: {:?}", queued(&chat));
        let r = record(&chat);
        assert_eq!((r["waits_for"].as_str(), r.get("limit_until")), (Some("limit"), None));
        assert!(notes(&chat).iter().any(|x| x["stopped"] == true && x["message"] == "Bot stopped: the usage limit of the sign-in still holds — write to it or change the sign-in (it went on by itself 5 times in a row, and the limit did not let go)."), "{:?}", notes(&chat));
        eventually("the diary's line", || diary_kinds(&root).iter().any(|k| k == "limit_stopped"));
        // … which names the conversation: one closed since is named by it; and a line for each continuation that went
        assert_eq!(diary_of(&root, "limit_stopped"), [(Some(GATE.to_string()), json!({ "window": "five_hour", "continued": CHAIN_MAX, "title": "Pilot" }))]);
        let mut went: Vec<(String, u64)> = diary_of(&root, CONTINUE_EVENT).iter().map(|(r, d)| (r.clone().unwrap_or_default(), d["n"].as_u64().unwrap_or(0))).collect();
        went.sort_by_key(|(_, n)| *n);
        assert_eq!(went, (1..=CHAIN_MAX).map(|n| (GATE.to_string(), n)).collect::<Vec<_>>());
        // past the reset nothing goes on by itself: the bot's events wait for the owner
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, GATE)));
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 30_000));
        assert!(stuck(&chat) && !queue_moves(&chat) && held(&chat) == Some(Hold { reason: Reason::Limit, until: None, stop: None }), "the request the limit cut does not go past it: it is no new word of the owner's");
        assert_eq!((sent(&chat).len(), chat.queue_len()), (6, 2));
        // the owner's word goes past them, and ends the chain
        rt.block_on(chat.prompt_as(text("try once more"), Value::Null)).unwrap();
        eventually("the owner's word", || sent(&chat).last().is_some_and(|t| t == "try once more"));
        // (nothing of the chain is left — no count, nothing due —: no file; the event queued at the end of the chain had set
        // `due`, and the hand-over takes it off)
        assert_eq!(chain_file(&chat), Value::Null);
        assert!(held(&chat).is_none());
        // its turn over: what the limit cut goes next, then the event
        end_turn(&rt, &chat);
        eventually("what the limit cut", || sent(&chat).len() == 8);
        assert_eq!(sent(&chat)[7], "put the report together");
        end_turn(&rt, &chat);
        eventually("the event", || sent(&chat).len() == 9 && chat.queue_len() == 0);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A restart of the adapter in the middle of a pause loses neither the pause nor the count: the mark is in the record,
    /// the count next to it, the continuation in the file of the queue. After it the record says until when, the other
    /// conversations on the account hold again from the clock's first tick, nothing goes before the reset — and at the
    /// reset the request goes once.
    #[test]
    fn a_restart_of_the_adapter_in_a_pause_keeps_the_pause_and_the_count() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let seq = journal(&chat).into_iter().rev().find(|e| e["kind"] == "user").unwrap()["seq"].as_u64().unwrap();
        let resets = now_ms() / 1000 + 3600;
        cut(&rt, &chat, resets);
        down(&rt, &[&chat]);
        drop((chat, mgr));
        let mgr = restarted(&root);
        let chat = mgr.get(CHAT).unwrap();
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        let r = record(&chat);
        assert_eq!((r["waits_for"].as_str(), r["limit_until"].as_u64(), chat.queue_len()), (Some("limit"), Some(resets * 1000), 1));
        assert_eq!(chain_file(&chat), json!({ "v": 1, "n": 1, "due": true, "cut": seq }));
        // the adapter's start: the clock's first tick, before the reset — nothing starts; the account holds its other
        // conversations again
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert!(!chat.alive() && sent(&chat).len() == 1);
        assert_eq!(held(&mgr.get(SECOND).unwrap()), Some(Hold { reason: Reason::Limit, until: Some(resets * 1000), stop: None }));
        // the reset: once
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        eventually("the request again", || sent(&chat).len() == 2);
        // (handed: nothing is due any more — the next tick moves nothing)
        assert!(chain_file(&chat).get("due").is_none(), "{}", chain_file(&chat));
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 15_001));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(sent(&chat).len(), 2);
        assert!(notes(&chat).iter().any(|n| n["limit"] == "continued" && n["n"] == 1));
        assert!(held(&mgr.get(SECOND).unwrap()).is_none());
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One account, many conversations (4.4): while the limit's mark of one of them is in force, the bot's other
    /// conversations and its workers on that account hold too, until its reset — none burns a turn on it; a worker's event
    /// and the owner's message wait, the feed says why once a hold, a message of the bot to its worker waits in the worker's
    /// queue and does not start it. A conversation through the gate holds for its own marks alone, and the owner's own
    /// conversation is never held — but a mark of it holds the bot's on its account. At the reset what waited goes.
    #[test]
    fn the_conversations_of_one_account_hold_together() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let (chat, second, gate, own) = (up(&rt, &mgr, CHAT), up(&rt, &mgr, SECOND), up(&rt, &mgr, GATE), up(&rt, &mgr, OWN));
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 3600;
        cut(&rt, &chat, resets);
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, SECOND)));
        let a = rt.block_on(second.prompt_as(text("and here?"), Value::Null)).unwrap();
        let b = rt.block_on(second.prompt_as(text("hey"), Value::Null)).unwrap();
        assert_eq!((a["waits_for"].as_str(), a["until"].as_u64(), b["waits_for"].as_str()), (Some("limit"), Some(resets * 1000), Some("limit")));
        assert_eq!((sent(&second).len(), second.queue_len()), (0, 3), "nothing burnt on the spent account");
        let why: Vec<Value> = notes(&second).into_iter().filter(|n| n["waits_for"] == "limit").collect();
        assert!(why.len() == 1 && why[0]["message"].as_str().unwrap().starts_with("The usage limit of this account's sign-in is used up in another chat: the message waits in the queue and goes "), "{why:?}");
        assert_eq!((record(&second)["waits_for"].as_str(), record(&second)["limit_until"].as_u64()), (Some("limit"), Some(resets * 1000)));
        // its worker: a message of the bot waits in its queue, and it is not started
        let w = mgr.get(W1).unwrap();
        w.set_stand_in(Some(("cat >/dev/null", 0)));
        let m = rt.block_on(bots::call(&ctx, CHAT, "message_worker", &json!({ "worker": W1, "text": "check the links" }))).unwrap();
        assert_eq!((m["queued"].clone(), m["continues_at"].as_u64(), w.alive(), w.queue_len()), (json!(true), Some(resets * 1000), false, 1), "{m}");
        // a worker the bot starts meanwhile on the chat's account: its task waits, its process does not idle till the reset
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let st = rt.block_on(bots::call(&ctx, CHAT, "start_worker", &json!({ "title": "links", "task": "check the links in docs" }))).unwrap();
        let nw = mgr.get(st["worker"].as_str().unwrap()).unwrap();
        assert_eq!((st["queued"].clone(), st["continues_at"].as_u64()), (json!(true), Some(resets * 1000)), "{st}");
        assert!(st["note"].as_str().unwrap().starts_with("The usage limit of this worker's account holds it until "));
        assert!(rt.block_on(nw.wait_exit(std::time::Duration::from_secs(7))) && sent(&nw).is_empty() && nw.queue_len() == 1);
        // the conversation through the gate and the owner's own go as ever
        rt.block_on(gate.prompt_as(text("through the gate"), Value::Null)).unwrap();
        rt.block_on(own.prompt_as(text("my chat"), Value::Null)).unwrap();
        assert_eq!((sent(&gate), sent(&own)), (vec!["through the gate".to_string()], vec!["my chat".to_string()]));
        assert!(held(&own).is_none() && record(&own).get("waits_for").is_none() && held(&gate).is_none());
        // the reset: what waited goes — the second conversation, the worker started again
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        eventually("the second conversation goes on", || !sent(&second).is_empty());
        eventually("the worker goes on", || w.alive() && !sent(&w).is_empty());
        assert_eq!(sent(&w), ["Message from the bot \"Pilot\":\n\ncheck the links"]);
        eventually("the new worker goes on", || nw.alive() && sent(&nw).len() == 1);
        assert!(sent(&nw)[0].starts_with("Task from the bot \"Pilot\":\n\ncheck the links in docs"));
        assert!(held(&second).is_none());
        // a mark of the owner's own conversation holds the bot's on its account too, from the next tick — not the one through
        // the gate, not its own
        own.set_limit_hit(json!({ "window": "seven_day", "resets_at": rfc3339(now_ms() / 1000 + 1800), "source": "manual" }));
        rt.block_on(tick(&mgr, &none(), now_ms()));
        assert!(held(&second).is_some_and(|h| h.reason == Reason::Limit && h.until.is_some()) && held(&gate).is_none() && held(&own).is_none());
        down(&rt, &[&chat, &second, &gate, &own, &w, &nw]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every engine's mark pauses a conversation of the bot (3.5): Codex's windows (its `rateLimits` and the error of the
    /// turn), Antigravity's quota with the reset it names and without one, Claude Code's error text with no event — each
    /// until the reset it names; with none, for as long as the core blocks such an account: an hour, half an hour for
    /// Antigravity and a conversation through the gate.
    #[test]
    fn the_marks_of_every_engine_pause_until_their_reset() {
        const CODEX: &str = "c0000000-0000-4000-8000-0000000000d1";
        const AGY: &str = "c0000000-0000-4000-8000-0000000000d2";
        const AGY2: &str = "c0000000-0000-4000-8000-0000000000d3";
        let rt = rt();
        let root = tmp();
        let mgr = workspace_with(&root, &[(CODEX, "codex", Some("codex-9f8e")), (AGY, "antigravity", None), (AGY2, "antigravity", Some("antigravity-7a6b"))]);
        let until = |id: &str| record(&mgr.get(id).unwrap())["limit_until"].as_u64();
        let at = |id: &str| mgr.get(id).unwrap().meta.lock().unwrap().limit_hit.as_ref().unwrap()["at"].as_u64().unwrap();
        let resets = now_ms() / 1000 + 4 * 3600;
        rt.block_on(async {
            // Codex: the spent window says when it resets; the turn fails on the limit
            let s = mgr.get(CODEX).unwrap();
            s.set_status(Run::Working);
            s.codex_on_message(json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": { "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": resets } } } })).await;
            s.codex_on_message(json!({ "method": "turn/started", "params": { "turn": { "id": "tu-1" } } })).await;
            s.codex_on_message(json!({ "method": "turn/completed", "params": { "turn": { "id": "tu-1", "error": { "message": "You've hit your usage limit. Try again later." } } } })).await;
            // Antigravity: Google's quota with its reset; and one without — through the gate
            for (id, error) in [(AGY2, "Error 429, Message: You have exhausted your capacity on this model. Your quota will reset after 1h43m56s., Status: RESOURCE_EXHAUSTED"), (AGY, "Error 429, Status: RESOURCE_EXHAUSTED")] {
                let s = mgr.get(id).unwrap();
                s.set_status(Run::Starting);
                s.agy_on_message(json!({ "event": "init", "conversation_id": "cv-1", "init": { "tools": [], "model": "gemini-3" } })).await;
                s.agy.lock().unwrap().in_turn = true;
                s.agy_on_message(json!({ "event": "result", "result": { "status": "ERROR", "error": error } })).await;
            }
        });
        assert_eq!((record(&mgr.get(CODEX).unwrap())["waits_for"].as_str(), until(CODEX)), (Some("limit"), Some(resets * 1000)), "Codex: its window");
        assert_eq!(until(AGY2), Some((at(AGY2) + 6236) * 1000), "Antigravity: the reset Google names");
        assert_eq!(until(AGY), Some((at(AGY) + PAUSE_SHORT_SECS) * 1000), "Antigravity without a reset: half an hour");
        for id in [CODEX, AGY, AGY2] { assert_eq!(chain_file(&mgr.get(id).unwrap())["n"].as_u64(), Some(1), "{id}"); }
        // Claude Code's error text, no event before it: on its account an hour, through the gate half an hour
        for (id, pause) in [(CHAT, PAUSE_SECS), (GATE, PAUSE_SHORT_SECS)] {
            let s = mgr.get(id).unwrap();
            s.set_status(Run::Idle);
            rt.block_on(s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
            assert_eq!(until(id), Some((at(id) + pause) * 1000), "{id}");
        }
        // a turn that fails its own way under no mark is no cut: nothing is held, no chain
        let s = mgr.get(SECOND).unwrap();
        s.set_status(Run::Idle);
        rt.block_on(s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "API Error: 500 Internal server error", "num_turns": 1, "total_cost_usd": 0.0 })));
        assert!(chain_file(&s).is_null());
        // a mark whose pause is over holds nothing: a new limit is a mark of its own (the first mark no longer wins)
        let c = mgr.get(CHAT).unwrap();
        c.meta.lock().unwrap().limit_hit.as_mut().unwrap()["at"] = json!(now_ms() / 1000 - PAUSE_SECS - 1);
        assert!(mark_over(&c.meta.lock().unwrap(), now_ms()) && held(&c).is_none());
        c.set_status(Run::Working);
        cut(&rt, &c, resets);
        assert_eq!((until(CHAT), c.meta.lock().unwrap().limit_hit.as_ref().unwrap()["window"].as_str(), chain_file(&c)["n"].as_u64()), (Some(resets * 1000), Some("five_hour"), Some(2)));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker at its account's limit: the bot hears it goes on by itself, and when; the worker is stopped with what the
    /// limit cut at the head of its queue and counts as at work until then; a message of the bot waits in its queue. At the
    /// reset the clock starts it again — as the owner's settings let a worker start now — and the request goes, then the
    /// message. One the owner narrowed out meanwhile is not started; at the end of its chain a message to it is refused.
    #[test]
    fn a_worker_at_its_limit_goes_on_by_itself() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let from = json!({ "from_bot": { "id": ID, "name": "Pilot" } });
        let w = up(&rt, &mgr, W1);
        rt.block_on(w.prompt_as(text("Task from the bot \"Pilot\": docs"), from.clone())).unwrap();
        let resets = now_ms() / 1000 + 3 * 3600;
        cut(&rt, &w, resets);
        assert!(rt.block_on(w.wait_exit(std::time::Duration::from_secs(7))), "stopped at its limit (3A)");
        let l = bots::sent_of(W1).into_iter().find_map(|s| match s.what { bots::What::Limit(l) => Some(l), _ => None }).expect("worker_limit");
        assert_eq!((l.continues_at, l.stood), (Some(resets * 1000), false));
        assert!(bots::event_text(&bots::sent_of(W1).into_iter().find(|s| matches!(s.what, bots::What::Limit(_))).unwrap()).contains(&format!("Otherwise the worker goes on by itself at {} (local time)", stamp(resets * 1000))));
        assert_eq!((queued(&w).len(), queued(&w)[0]["qid"].as_str().map(|q| q.starts_with("retry:")), bots::working(std::slice::from_ref(&w))), (1, Some(true), 1), "at work until it goes on");
        let r = rt.block_on(bots::call(&ctx, CHAT, "read_worker", &json!({ "worker": W1 }))).unwrap();
        assert_eq!(r["limit"]["continues_at"].as_u64(), Some(resets * 1000));
        let m = rt.block_on(bots::call(&ctx, CHAT, "message_worker", &json!({ "worker": W1, "text": "and check the links" }))).unwrap();
        assert_eq!((m["queued"].clone(), m["continues_at"].as_u64(), w.alive(), w.queue_len()), (json!(true), Some(resets * 1000), false, 2), "{m}");
        // … at work past the time of a move of the core too (90 s), until its reset
        let at = w.meta.lock().unwrap().limit_hit.as_ref().unwrap()["at"].as_u64().unwrap();
        w.meta.lock().unwrap().limit_hit.as_mut().unwrap()["at"] = json!(at - bots::LIMIT_MOVE_SECS);
        assert_eq!(bots::working(std::slice::from_ref(&w)), 1, "at work past the time of a move");
        // the owner resumes it in the app meanwhile: its process starts, and its queue waits all the same (session.rs `drain_now`)
        rt.block_on(mgr.create(CreateOpts { resume: Some(W1.into()), ..Default::default() })).unwrap();
        assert!(stuck(&w), "the decision: nothing of its queue goes past the hold");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!((w.alive(), sent(&w).len(), w.queue_len()), (true, 1, 2));
        down(&rt, &[&w]);
        // the reset: started again, the request first, then the message
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        eventually("the request again", || w.alive() && sent(&w).len() == 2);
        assert_eq!(sent(&w)[1], "Task from the bot \"Pilot\": docs");
        assert!(notes(&w).iter().any(|n| n["limit"] == "continued"));
        end_turn(&rt, &w);
        eventually("the bot's message", || sent(&w).len() == 3);
        assert_eq!(sent(&w)[2], "Message from the bot \"Pilot\":\n\nand check the links");
        // a worker the owner narrowed out while it stood is not started at the reset: its bot was told of the narrowing
        let w2 = up(&rt, &mgr, W2);
        rt.block_on(w2.prompt_as(text("Task from the bot \"Pilot\": tests"), from.clone())).unwrap();
        let resets = now_ms() / 1000 + 4 * 3600;
        cut(&rt, &w2, resets);
        assert!(rt.block_on(w2.wait_exit(std::time::Duration::from_secs(7))));
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["codex"] }));
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        // (the clock awaits a start: none was tried — and the bot hears why)
        assert!(!w2.alive() && w2.starts() == 1 && sent(&w2).len() == 1 && w2.queue_len() == 1);
        assert!(bots::sent_of(W2).iter().any(|s| matches!(s.what, bots::What::Narrowed(_))));
        // at the end of its chain a message to it is refused: nothing would take it
        change(&w2, |c| c.stopped = true);
        assert_eq!(worker_message(&w2, &text("more"), &from).unwrap_err(), STOOD);
        assert_eq!(pause_of(&w2), (None, true));
        down(&rt, &[&w]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation the limit holds asks for no slot of its bot (bots.rs `look`: `stuck`): while another conversation of the
    /// bot is in a turn with the one slot there is, it stands in no line, and its record says it waits for the limit, not
    /// for a slot.
    #[test]
    fn a_conversation_the_limit_holds_stands_in_no_line_for_a_slot() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 1, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0 }));
        let (chat, gate) = (up(&rt, &mgr, CHAT), up(&rt, &mgr, GATE));
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        cut(&rt, &chat, now_ms() / 1000 + 3600);
        rt.block_on(gate.prompt_as(text("through the gate"), Value::Null)).unwrap();
        assert_eq!(gate.status(), Run::Working, "the one slot is the other conversation's");
        rt.block_on(async { chat.drain_queue() });
        let (slots, line) = bots::turns_of(&root, ID);
        assert!(!line.iter().chain(slots.iter()).any(|id| id == CHAT), "{slots:?} {line:?}");
        assert_eq!(record(&chat)["waits_for"].as_str(), Some("limit"));
        assert!(!notes(&chat).iter().any(|n| n["waits_for"] == "slot"));
        down(&rt, &[&chat, &gate]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the app reads of a bot the limit holds: its list of items says when it goes on by itself (`next_wake_at`), an
    /// item whose wake waits in a queue the limit holds says why (`wait.held: "limit"`), and its panel says the
    /// conversation waits for the limit and until when (`threads[]`). The record of a conversation of the bot that is not
    /// held keeps the shape it had, and so does every other conversation's.
    #[test]
    fn the_app_reads_when_the_bot_goes_on() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let chat = up(&rt, &mgr, CHAT);
        let set = bots::load(&root, ID).settings;
        crate::botitems::tool(&crate::botitems::Call { look: crate::botitems::Look { mgr: &mgr, uh: &root, set: &set, now: now_ms() }, chat: CHAT }, "add_item", &json!({ "title": "Report", "done_means": "the report is in docs/" })).unwrap();
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &chat, resets);
        // the next wake of the bot: when it goes on by itself
        assert_eq!(crate::botitems::list_route(&ctx, ID).unwrap()["next_wake_at"].as_u64(), Some(resets * 1000));
        crate::botwaits::set_wait(&crate::botitems::Look { mgr: &mgr, uh: &root, set: &set, now: now_ms() }, CHAT, &json!({ "minutes": 1, "item": 1 })).unwrap();
        // the wait's time comes in the pause: its wake waits in the queue, behind the continuation, and the item says why
        rt.block_on(crate::botwaits::tick(&mgr, &none(), now_ms() + 120_000));
        let list = crate::botitems::list_route(&ctx, ID).unwrap();
        let wait = list["items"][0]["wait"].clone();
        assert_eq!((wait["queued"].clone(), wait["held"].clone()), (json!(true), json!("limit")), "{wait}");
        assert_eq!(sent(&chat).len(), 1, "the wake reached no engine");
        assert_eq!(next_continuation(&mgr, &root, ID), Some(resets * 1000));
        // … and the next wake of the bot is still when it goes on: not the time of the wait, whose wake waits in the queue
        assert!(crate::botwaits::until_of(&root, CHAT).is_some_and(|w| w < resets * 1000));
        assert_eq!(list["next_wake_at"].as_u64(), Some(resets * 1000));
        // the panel
        let c = crate::botmem::context(&ctx, ID).unwrap();
        let t = c["threads"].as_array().unwrap().iter().find(|t| t["session"] == CHAT).unwrap().clone();
        assert_eq!((t["state"].as_str(), t["waits_for"].as_str(), t["limit_until"].as_u64()), (Some("waiting_limit"), Some("limit"), Some(resets * 1000)));
        // (the conversations the limit holds — the chat, and the one next to it on its account — wait neither for a slot nor
        // for the owner's word: an app of before says nothing of them, rather than "waits for your word")
        let n = &c["now"];
        assert_eq!((n["threads_waiting"].as_u64(), n["threads_held"].as_u64(), n["threads_limit"].as_u64()), (Some(0), Some(0), Some(2)), "{n}");
        // a record not held: no new fields; an ordinary conversation never has them
        let gate = record(&mgr.get(GATE).unwrap());
        let own = record(&mgr.get(OWN).unwrap());
        assert!(gate.get("waits_for").is_none() && gate.get("limit_until").is_none() && own.get("waits_for").is_none() && own.get("limit_until").is_none());
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }


    /// Workers of the bot of their own (ids no other test uses: the signals and the limits told are kept by the worker's id
    /// for the whole process of the tests).
    const RW1: &str = "4a000000-0000-4000-8000-0000000000a1";
    const RW2: &str = "4a000000-0000-4000-8000-0000000000a2";
    const RW3: &str = "4a000000-0000-4000-8000-0000000000a3";
    const RW4: &str = "4a000000-0000-4000-8000-0000000000a4";
    const RW5: &str = "4a000000-0000-4000-8000-0000000000a5";
    const RW6: &str = "4a000000-0000-4000-8000-0000000000a6";
    const RW7: &str = "4a000000-0000-4000-8000-0000000000a7";
    const RW8: &str = "4a000000-0000-4000-8000-0000000000a8";
    const RW9: &str = "4a000000-0000-4000-8000-0000000000a9";

    /// `workspace`, and the workers `workers` (`(id, engine, account)`) of the bot besides, started by its chat — the workspace
    /// opened anew on the disk.
    fn with_workers(root: &Path, workers: &[(&str, &str, Option<&str>)]) -> Arc<Manager> {
        drop(workspace(root));
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, agent, account) in workers {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": agent, "cwd": root.join("orbit"), "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": { "id": ID, "kind": "worker", "by": CHAT, "task": "review", "entry": "chat" }, "account": account }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        restarted(root)
    }
    fn from_bot() -> Value { json!({ "from_bot": { "id": ID, "name": "Pilot" } }) }
    /// A worker of the bot on the stand-in, its task handed over and its turn cut by the limit of its account that resets at
    /// `resets` (s): stopped at its limit, at work until it goes on.
    fn paused_worker(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, id: &str, resets: u64) -> Arc<Session> {
        let w = up(rt, mgr, id);
        rt.block_on(w.prompt_as(text("Task from the bot \"Pilot\": docs"), from_bot())).unwrap();
        cut(rt, &w, resets);
        assert!(rt.block_on(w.wait_exit(std::time::Duration::from_secs(7))), "stopped at its limit (3A)");
        assert_eq!(bots::working(std::slice::from_ref(&w)), 1, "paused: at work");
        w
    }

    /// The bot stops its worker in the pause of its account's limit: the worker goes on by itself no more and is at work no
    /// more at once — the answer says so, `continues_at: null` —, so another worker takes its place among `max_workers: 1`,
    /// on another engine as the event advises; at the reset the clock does not start it, the request the limit cut waiting
    /// at the head of its queue; a message to it starts it again, that request first.
    #[test]
    fn a_worker_the_bot_stops_in_its_pause_goes_on_no_more() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RW1, "claude", Some(ACCOUNT))]);
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude", "codex"], "max_workers": 1 }));
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let resets = now_ms() / 1000 + 3 * 3600;
        let w = paused_worker(&rt, &mgr, RW1, resets);
        // the bot stops it — from its conversation through the gate, which the limit of the account does not hold
        let stop = rt.block_on(bots::call(&ctx, GATE, "stop_worker", &json!({ "worker": RW1 }))).unwrap();
        assert_eq!((stop["worker"].as_str(), stop.get("continues_at")), (Some(RW1), Some(&Value::Null)), "{stop}");
        assert_eq!(stop["note"].as_str(), Some(format!("{CALLED_OFF}{CALLED_OFF_MOVING}").as_str()), "a Claude Code worker, within the time of a move of the core");
        assert_eq!(bots::working(std::slice::from_ref(&w)), 0, "at work no more — for the time of a move of the core too");
        assert_eq!(chain_file(&w)["off"], json!(true));
        assert!(chain_file(&w).get("due").is_none() && pause_of(&w) == (None, false) && next_continuation(&mgr, &root, ID).is_none());
        // its place is free: a worker on another engine is started (its task does not reach the stand-in, which is no Codex)
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let other = rt.block_on(bots::call(&ctx, GATE, "start_worker", &json!({ "title": "docs again", "task": "write the docs", "engine": "codex" }))).unwrap_err();
        let cx = bots::bot_workers(&mgr, ID).into_iter().find(|s| s.meta.lock().unwrap().agent == "codex").expect("a worker on Codex");
        assert_eq!(other, format!("worker {} is started, but the task did not go: the Codex thread has not been created yet", &cx.id()[..8]), "not refused: “1 of 1 workers are at work already”");
        // the reset: the worker the bot stopped is not started (the clock awaits a start: none was tried), and what the
        // limit cut waits at the head of its queue
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        assert!(!w.alive() && w.starts() == 1 && sent(&w).len() == 1, "not started at the reset");
        assert!(queued(&w)[0]["qid"].as_str().is_some_and(|q| q.starts_with("retry:")));
        // the other one stops; a message starts the stopped worker again, the request the limit cut first
        rt.block_on(bots::call(&ctx, GATE, "stop_worker", &json!({ "worker": cx.id() }))).unwrap();
        rt.block_on(bots::call(&ctx, GATE, "message_worker", &json!({ "worker": RW1, "text": "and check the links" }))).unwrap();
        eventually("the request the limit cut", || w.alive() && sent(&w).len() == 2);
        assert_eq!(sent(&w)[1], "Task from the bot \"Pilot\": docs");
        end_turn(&rt, &w);
        eventually("then the message", || sent(&w).len() == 3);
        assert_eq!(sent(&w)[2], "Message from the bot \"Pilot\":\n\nand check the links");
        down(&rt, &[&w]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker's continuation that does not come off at the reset is tried again: its bot's settings that do not read for a
    /// moment (the service rewrites them), the owner's terminal — what waits stays due, the worker at work meanwhile, and the
    /// next ticks try after a pause that grows as the clock's own starts do (15 s, doubled).
    #[test]
    fn a_continuation_that_does_not_come_off_at_the_reset_is_tried_again() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RW2, "claude", Some(ACCOUNT)), (RW5, "claude", Some("claude-5e6f"))]);
        let resets = now_ms() / 1000 + 3600;
        let (w, t) = (paused_worker(&rt, &mgr, RW2, resets), paused_worker(&rt, &mgr, RW5, resets));
        let at = resets * 1000 + 1;
        // the reset comes while the settings file does not read: nothing is started (the clock awaits a start: none was
        // tried), and what waits stays due
        let path = bots::settings_path(&root, ID);
        let good = std::fs::read(&path).unwrap();
        std::fs::write(&path, b"{").unwrap();
        rt.block_on(tick(&mgr, &none(), at));
        assert!(!w.alive() && !t.alive() && w.starts() == 1 && t.starts() == 1, "not started");
        for s in [&w, &t] { assert_eq!((chain_file(s)["due"].clone(), bots::working(std::slice::from_ref(s))), (json!(true), 1), "{}: due, at work", s.id()); }
        assert_eq!((w.raise_after(), t.raise_after()), ((at + 15_000, 30_000), (at + 15_000, 30_000)), "tried again in 15 s, then 30");
        std::fs::write(&path, &good).unwrap();
        // within the pause: nothing; past it: the one goes on — the other the owner holds in the terminal now: it waits longer
        let terminal: TuiCheck = Arc::new(|id: &str| id == RW5);
        rt.block_on(tick(&mgr, &terminal, at + 10_000));
        assert!(!w.alive() && w.starts() == 1);
        rt.block_on(tick(&mgr, &terminal, at + 15_000));
        eventually("the one goes on", || w.alive() && sent(&w).len() == 2);
        assert_eq!(sent(&w)[1], "Task from the bot \"Pilot\": docs");
        assert!(chain_file(&w).get("due").is_none() && !t.alive() && t.starts() == 1, "{}", chain_file(&w));
        assert_eq!((t.raise_after(), chain_file(&t)["due"].clone()), ((at + 45_000, 60_000), json!(true)));
        // the terminal closed: the other goes on at its next try
        rt.block_on(tick(&mgr, &none(), at + 45_000));
        eventually("the other goes on", || t.alive() && sent(&t).len() == 2);
        assert!(chain_file(&t).get("due").is_none());
        down(&rt, &[&w, &t]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and a conversation of the bot's: its continuation stays due until the engine has it — a start that does not come off
    /// (here: the owner holds it in the terminal) is tried again by the next ticks, for a conversation quiet for more than a
    /// day too, which the clock's own starts leave (bots.rs `to_raise`).
    #[test]
    fn a_conversation_quiet_for_days_goes_on_once_it_can() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 3 * 86_400;
        cut(&rt, &chat, resets);
        down(&rt, &[&chat]);
        let at = resets * 1000 + 1;
        let terminal: TuiCheck = Arc::new(|id: &str| id == CHAT);
        rt.block_on(tick(&mgr, &terminal, at));
        assert!(!chat.alive() && chat.starts() == 1 && chain_file(&chat)["due"] == json!(true), "{}", chain_file(&chat));
        assert_eq!(chat.raise_after(), (at + 15_000, 30_000), "tried: again in 15 s");
        assert!(bots::to_raise(&mgr, &none(), at + 15_000).is_empty(), "quiet for days: the clock's own starts leave it");
        rt.block_on(tick(&mgr, &none(), at + 15_000));
        eventually("the request again", || sent(&chat).len() == 2);
        eventually("handed: nothing due any more", || chain_file(&chat).get("due").is_none());
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker's continuation that cannot come off goes on no more, and its bot hears why: the copy of the repository it
    /// worked in is gone (`worker_failed`, `reason: "copy_gone"`), its task budget is used up (`"budget"`), the owner
    /// narrowed it out (`"narrowed"`, as `narrow` tells of one it stops); of a bot deleted nobody is told. None is started,
    /// nor tried again, nor at work.
    #[test]
    fn a_continuation_that_cannot_come_off_is_told_and_not_tried_again() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RW6, "claude", Some("claude-6a")), (RW7, "claude", Some("claude-7a")), (RW8, "claude", Some("claude-8a")), (RW9, "claude", Some("claude-9a"))]);
        // the first works in a copy of the repository the owner removes meanwhile
        mgr.get(RW6).unwrap().meta.lock().unwrap().cwd = root.join("orbit/.worktrees/docs").to_string_lossy().into_owned();
        let now = now_ms() / 1000;
        let (w6, w8, w9) = (paused_worker(&rt, &mgr, RW6, now + 3600), paused_worker(&rt, &mgr, RW8, now + 7200), paused_worker(&rt, &mgr, RW9, now + 3 * 3600));
        // the second has spent $0.50 when the limit cuts it (no task budget then)
        let w7 = up(&rt, &mgr, RW7);
        rt.block_on(w7.prompt_as(text("Task from the bot \"Pilot\": docs"), from_bot())).unwrap();
        rt.block_on(w7.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": now + 3600 } })));
        rt.block_on(w7.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.5 })));
        assert!(rt.block_on(w7.wait_exit(std::time::Duration::from_secs(7))) && bots::working(std::slice::from_ref(&w7)) == 1);
        let halted = |id: &str| bots::sent_of(id).into_iter().filter_map(|s| match s.what { bots::What::Halted(_) | bots::What::Narrowed(_) => Some(s.what), _ => None }).collect::<Vec<_>>();
        let reason = |w: &bots::What| bots::event_line(w, "", 0.0, 0.0);
        // the owner gives the task a budget of $0.10; the reset of the first two
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0.1, "worker_engines": ["claude"] }));
        rt.block_on(tick(&mgr, &none(), (now + 3600) * 1000 + 1));
        let (h6, h7) = (halted(RW6), halted(RW7));
        assert_eq!((h6.len(), h7.len()), (1, 1), "{h6:?} {h7:?}");
        let (l6, l7) = (reason(&h6[0]), reason(&h7[0]));
        assert_eq!((l6.1, l6.3["reason"].as_str(), l7.1, l7.3["reason"].as_str()), ("worker_failed", Some("copy_gone"), "worker_failed", Some("budget")));
        assert!(l7.2.contains("its task budget is used up ($0.50 of $0.10)"), "{}", l7.2);
        let text6 = bots::event_text(&bots::sent_of(RW6).into_iter().find(|s| matches!(s.what, bots::What::Halted(_))).unwrap());
        assert!(text6.contains("what happened: does not go on after the usage limit of its account: the copy of the repository it worked in is gone (removed)\nwhat comes next: a message cannot start it again: start a new worker"), "{text6}");
        // the owner gives the bot Codex alone: the third, at its reset, is narrowed out
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["codex"] }));
        rt.block_on(tick(&mgr, &none(), (now + 7200) * 1000 + 1));
        let h8 = halted(RW8);
        assert!(matches!(&h8[..], [bots::What::Narrowed(n)] if n.next == "it does not start again and gets no messages: start a new worker on codex instead (start_worker), or tell the owner"), "{h8:?}");
        // the bot is deleted: the fourth, at its reset, goes on no more, and nobody is told
        std::fs::remove_file(bots::settings_path(&root, ID)).unwrap();
        rt.block_on(tick(&mgr, &none(), (now + 3 * 3600) * 1000 + 1));
        assert!(halted(RW9).is_empty());
        // none started (the clock awaits a start: none was tried), none due, none at work — and nothing more later
        rt.block_on(tick(&mgr, &none(), (now + 4 * 3600) * 1000));
        for w in [&w6, &w7, &w8, &w9] {
            assert!(!w.alive() && w.starts() == 1 && chain_file(w).get("due").is_none() && bots::working(std::slice::from_ref(w)) == 0, "{}: {}", w.id(), chain_file(w));
        }
        assert_eq!((halted(RW6).len(), halted(RW7).len(), halted(RW8).len()), (1, 1, 1), "told once");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The marks of other conversations on the account: a window of one model — Claude's weekly Opus limit on the owner's own
    /// conversation — holds no other conversation; a window of the whole account holds the bot's conversations and workers on
    /// the same account and engine for an hour from its moment at the most, and no longer once a turn of a conversation there
    /// has gone well after it; the time a conversation names is the latest of its own pause and that hold.
    #[test]
    fn the_marks_of_others_hold_for_an_hour_at_most_and_not_for_one_model() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let (own, w1) = (mgr.get(OWN).unwrap(), mgr.get(W1).unwrap());
        let (chat, second) = (up(&rt, &mgr, CHAT), up(&rt, &mgr, SECOND));
        let now = now_ms() / 1000;
        // the weekly limit of Opus on the owner's conversation, five days: nobody else is held
        own.set_limit_hit(json!({ "window": "seven_day_opus", "resets_at": rfc3339(now + 5 * 86_400), "source": "rate_limit_event" }));
        rt.block_on(tick(&mgr, &none(), now_ms()));
        assert!(held(&second).is_none() && held(&w1).is_none(), "a window of one model");
        rt.block_on(second.prompt_as(text("check the build"), Value::Null)).unwrap();
        assert_eq!(sent(&second), ["check the build"]);
        // the weekly window of the whole account, its mark ten minutes old: the others hold for the rest of its hour
        { own.meta.lock().unwrap().limit_hit = None; }
        own.set_limit_hit(json!({ "window": "seven_day", "resets_at": rfc3339(now + 5 * 86_400), "source": "rate_limit_event" }));
        own.meta.lock().unwrap().limit_hit.as_mut().unwrap()["at"] = json!(now - 600);
        rt.block_on(tick(&mgr, &none(), now_ms()));
        let hour = (now - 600 + ACCOUNT_HOLD_SECS) * 1000;
        assert_eq!((held(&w1), limit_of(&w1, hour + 1)), (Some(Hold { reason: Reason::Limit, until: Some(hour), stop: None }), None), "an hour from its moment, not five days");
        let a = rt.block_on(second.prompt_as(text("and the tests"), Value::Null)).unwrap();
        assert_eq!((a["waits_for"].as_str(), a["until"].as_u64()), (Some("limit"), Some(hour)), "{a}");
        // the second conversation is cut itself, its own reset sooner: the time it names is the latest
        let resets = now + 1200;
        cut(&rt, &second, resets);
        assert_eq!((record(&second)["limit_until"].as_u64(), until_of(&second)), (Some(hour), Some(hour)));
        assert!(notes(&second).iter().any(|n| n["waits_for"] == "limit" && n["until"] == json!(hour) && n.get("continues").is_some()), "{:?}", notes(&second));
        // a turn of another conversation on the account and engine goes well after the marks (the second's a minute old
        // too): they hold nobody else any more — the second waits for its own reset alone
        second.meta.lock().unwrap().limit_hit.as_mut().unwrap()["at"] = json!(now - 60);
        rt.block_on(tick(&mgr, &none(), now_ms()));
        assert!(held(&w1).is_some());
        end_turn(&rt, &chat);
        assert!(held(&w1).is_none(), "let go");
        assert_eq!(until_of(&second), Some(resets * 1000));
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An Antigravity conversation whose record names a Claude sign-in (the project's default, given by an older version, or
    /// the owner's choice — agy never reads it, cloudd failover.rs `account_fits`) pauses on Google's quota: the bot's Claude
    /// conversations and workers on that sign-in are not held; another Antigravity conversation of the bot whose record names
    /// it is, for an hour at the most.
    #[test]
    fn a_google_quota_holds_no_claude_conversation_on_the_sign_in_its_record_names() {
        const AGY: &str = "c0000000-0000-4000-8000-0000000000e1";
        const AGY_B: &str = "c0000000-0000-4000-8000-0000000000e2";
        let rt = rt();
        let root = tmp();
        let mgr = workspace_with(&root, &[(AGY, "antigravity", Some(ACCOUNT)), (AGY_B, "antigravity", Some(ACCOUNT))]);
        let a = mgr.get(AGY).unwrap();
        rt.block_on(async {
            a.set_status(Run::Starting);
            a.agy_on_message(json!({ "event": "init", "conversation_id": "cv-1", "init": { "tools": [], "model": "gemini-3" } })).await;
            a.agy.lock().unwrap().in_turn = true;
            a.agy_on_message(json!({ "event": "result", "result": { "status": "ERROR", "error": "Error 429, Message: You have exhausted your capacity on this model. Your quota will reset after 1h43m56s., Status: RESOURCE_EXHAUSTED" } })).await;
        });
        let at = a.meta.lock().unwrap().limit_hit.as_ref().unwrap()["at"].as_u64().unwrap();
        assert_eq!(record(&a)["limit_until"].as_u64(), Some((at + 6236) * 1000), "it pauses until the reset Google names");
        let check = || {
            assert!(held(&mgr.get(SECOND).unwrap()).is_none() && held(&mgr.get(W1).unwrap()).is_none(), "no Claude conversation on that sign-in");
            assert_eq!(held(&mgr.get(AGY_B).unwrap()), Some(Hold { reason: Reason::Limit, until: Some((at + ACCOUNT_HOLD_SECS) * 1000), stop: None }), "another Antigravity conversation: an hour at the most");
        };
        check();
        rt.block_on(tick(&mgr, &none(), now_ms()));
        check();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker's continuation and the bot's day budget: the day spent by the reset, the continuation waits for the local
    /// midnight, as a wake of a wait does — the bot hears so once, and when; the worker is at work meanwhile, and what the bot
    /// reads of it says when it goes on (`continues_at`) —; at midnight it goes on.
    #[test]
    fn the_day_budget_puts_a_continuation_off_until_midnight() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RW3, "claude", Some(ACCOUNT))]);
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 1.0, "budget_task_usd": 0, "worker_engines": ["claude"] }));
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        // its reset before the local midnight, a minute aside: the next tick of the test (30 s after it) is in the same day — the
        // day the budget was spent; a test begun in the last two minutes of the day waits for the new one (it failed in the last
        // hour before the local midnight)
        let mut midnight = crate::botwaits::next_midnight(now_ms());
        if midnight - now_ms() < 120_000 { std::thread::sleep(std::time::Duration::from_millis(midnight - now_ms() + 1_000)); midnight = crate::botwaits::next_midnight(now_ms()); }
        let resets = (now_ms() / 1000 + 3600).min(midnight / 1000 - 60);
        let w = paused_worker(&rt, &mgr, RW3, resets);
        // meanwhile the bot's day is spent: a turn of its conversation through the gate costs $2 of the day's $1
        let gate = up(&rt, &mgr, GATE);
        rt.block_on(gate.prompt_as(text("through the gate"), Value::Null)).unwrap();
        rt.block_on(gate.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 2.0 })));
        let no = rt.block_on(bots::call(&ctx, GATE, "message_worker", &json!({ "worker": RW3, "text": "more" }))).unwrap_err();
        assert!(no.contains("the day budget is used up"), "{no}");
        // the reset: not started (the clock awaits a start: none was tried) — the bot hears it goes on at midnight
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        assert!(!w.alive() && w.starts() == 1 && sent(&w).len() == 1, "not started past the day budget");
        let put_off = || bots::sent_of(RW3).into_iter().filter(|s| matches!(s.what, bots::What::DayHeld(..))).collect::<Vec<_>>();
        let told = put_off();
        assert_eq!(told.iter().map(|s| s.what.clone()).collect::<Vec<_>>(), [bots::What::DayHeld(midnight, true)]);
        let said = bots::event_text(&told[0]);
        assert!(said.contains(&format!("what happened: its account's usage limit has reset, but your day budget is used up\nwhat comes next: the worker goes on by itself at {} (local time), when the new day begins", stamp(midnight))), "{said}");
        let (_, kind, _, data) = bots::event_line(&told[0].what, "", 0.0, 0.0);
        assert_eq!((kind, data["continues_at"].as_u64(), data["day_budget"].as_bool()), ("worker_limit", Some(midnight), Some(true)));
        // meanwhile: at work, and what the bot reads says when it goes on — and so does its record: the day budget, the
        // midnight, no limit
        assert_eq!((bots::working(std::slice::from_ref(&w)), pause_of(&w), next_continuation(&mgr, &root, ID)), (1, (Some(midnight), false), Some(midnight)));
        let r = record(&w);
        assert_eq!((r["waits_for"].as_str(), r["wait_until"].as_u64(), r.get("limit_until")), (Some("day_budget"), Some(midnight), None), "{r}");
        assert_eq!(held(&w), Some(Hold { reason: Reason::DayHeld, until: Some(midnight), stop: None }));
        let r = rt.block_on(bots::call(&ctx, GATE, "read_worker", &json!({ "worker": RW3 }))).unwrap();
        assert_eq!(r["limit"], json!({ "continues_at": midnight, "day_budget": true }), "{r}");
        // the next ticks: told once, not started
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 30_001));
        assert!(!w.alive() && w.starts() == 1 && put_off().len() == 1);
        // midnight: a day of its own — it goes on, what the limit cut first
        rt.block_on(tick(&mgr, &none(), midnight + 1));
        eventually("it goes on at midnight", || w.alive() && sent(&w).len() == 2);
        assert_eq!(sent(&w)[1], "Task from the bot \"Pilot\": docs");
        assert!(chain_file(&w).get("due").is_none() && chain_file(&w).get("day").is_none(), "{}", chain_file(&w));
        let r = record(&w);
        assert!(r.get("waits_for").is_none() && r.get("wait_until").is_none(), "{r}");
        down(&rt, &[&w, &gate]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A turn of a bot's chat the limit cut is no failure in its record (`failed`), whatever words its engine ended it with: it goes on
    /// after the pause. One that broke off its own way is.
    #[test]
    fn a_turn_the_limit_cut_is_no_failure_in_the_record() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        let broke = |chat: &Arc<Session>| { rt.block_on(chat.on_message(json!({ "type": "result", "subtype": "success", "is_error": true, "result": "API Error: 500 made up", "num_turns": 1, "total_cost_usd": 0.0 }))); let r = record(chat); (r["loud_ends"].as_u64(), r.get("failed").cloned(), r.get("limit_until").is_some(), r["answers"]["n"].as_u64()) };
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(broke(&chat), (Some(1), Some(json!("API Error: 500 made up")), false, Some(1)));
        rt.block_on(chat.prompt_as(text("once more"), Value::Null)).unwrap();
        rt.block_on(chat.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": now_ms() / 1000 + 3600 } })));
        // (… and none of the answers he is to read)
        assert_eq!(broke(&chat), (Some(2), None, true, Some(1)));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A reset the engine names at or before the moment of its mark (clocks apart, a window of before) is the pause of an
    /// unknown reset — an hour from the mark —: the conversation is held, its record keeps the mark till then, and a turn that
    /// ends in an error with no words of the limit (Claude Code's `error_during_execution` may carry no `result`) is a cut —
    /// what waits does not go to the spent account; at the end of the hour it goes on.
    #[test]
    fn a_reset_named_in_the_past_is_the_pause_of_an_unknown_one() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        chat.queue_push(text("and the charts"));
        rt.block_on(chat.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": now_ms() / 1000 - 60 } })));
        let at = chat.meta.lock().unwrap().limit_hit.as_ref().expect("the mark")["at"].as_u64().unwrap();
        let until = (at + PAUSE_SECS) * 1000;
        assert_eq!(held(&chat), Some(Hold { reason: Reason::Limit, until: Some(until), stop: None }));
        let _ = record(&chat);
        assert!(chat.meta.lock().unwrap().limit_hit.is_some(), "a look at the record keeps the mark till the end of its pause");
        rt.block_on(chat.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "num_turns": 1, "total_cost_usd": 0.0 })));
        // a cut: the request again at the head, the message queued before behind it, nothing handed over
        let qids: Vec<String> = queued(&chat).iter().map(|i| i["qid"].as_str().unwrap_or("owner").split(':').next().unwrap().to_string()).collect();
        assert_eq!((sent(&chat), qids, chain_file(&chat)["n"].as_u64()), (vec!["put the report together".to_string()], vec!["retry".to_string(), "owner".into()], Some(1)));
        assert_eq!(record(&chat)["limit_until"].as_u64(), Some(until));
        // the hour over: the request again, then what waited
        rt.block_on(tick(&mgr, &none(), until + 1));
        eventually("the request again", || sent(&chat).len() == 2);
        end_turn(&rt, &chat);
        eventually("then the message", || sent(&chat).len() == 3);
        assert_eq!(sent(&chat), ["put the report together", "put the report together", "and the charts"]);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// After a restart of the adapter the marks on an account hold from the first look, not from the clock's first tick:
    /// the clock starts after the conversations alive before the stop are resumed (main.rs), and another conversation of
    /// the bot on that account burns no turn meanwhile — a message to it waits.
    #[test]
    fn after_a_restart_the_account_holds_before_the_first_tick() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 3600;
        cut(&rt, &chat, resets);
        down(&rt, &[&chat]);
        drop((chat, mgr));
        let mgr = restarted(&root);
        let second = up(&rt, &mgr, SECOND);
        assert_eq!(held(&second), Some(Hold { reason: Reason::Limit, until: Some(resets * 1000), stop: None }), "before any tick");
        let a = rt.block_on(second.prompt_as(text("and here?"), Value::Null)).unwrap();
        assert_eq!((a["waits_for"].as_str(), a["until"].as_u64(), sent(&second).len()), (Some("limit"), Some(resets * 1000), 0), "{a}");
        down(&rt, &[&second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner narrows the bot's workers while one stands paused at its limit: it is at work, so the bot hears of it as of
    /// one stopped where it runs (`worker_failed`, `reason: "narrowed"`), and it goes on by itself no more
    /// — at the reset nothing starts it, and nothing more is said.
    #[test]
    fn a_paused_worker_the_owner_narrows_out_is_told_of() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RW4, "claude", Some(ACCOUNT))]);
        let resets = now_ms() / 1000 + 3600;
        let w = paused_worker(&rt, &mgr, RW4, resets);
        let told = |kind: &str| bots::sent_of(RW4).iter().filter(|s| match (&s.what, kind) { (bots::What::Limit(_), "worker_limit") | (bots::What::Narrowed(_) | bots::What::Failed | bots::What::Refused | bots::What::Halted(_), "worker_failed") | (bots::What::Done, "worker_done") => true, _ => false }).count();
        assert_eq!(told("worker_limit"), 1, "told it goes on by itself");
        // the owner gives the bot Codex alone for its workers: the settings' write narrows them
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["codex"] }));
        assert_eq!(bots::narrow(&mgr, &root, ID, now_ms()), [RW4], "no process to stop: its continuation");
        let n = bots::sent_of(RW4).into_iter().find_map(|s| match s.what { bots::What::Narrowed(n) => Some(n), _ => None }).expect("worker_failed, reason narrowed");
        assert_eq!((told("worker_failed"), n.next.as_str()), (1, "it does not start again and gets no messages: start a new worker on codex instead (start_worker), or tell the owner"));
        assert!(notes(&w).iter().any(|x| x["message"].as_str().is_some_and(|m| m.starts_with("the worker will not go on by itself after the limit: the owner changed the bot's settings — "))), "{:?}", notes(&w));
        assert_eq!((bots::working(std::slice::from_ref(&w)), chain_file(&w).get("due").cloned(), w.meta.lock().unwrap().limit_hit.is_none()), (0, None, true), "at work no more; no mark for the core to move by");
        // the diary says its continuation was called off by the narrowing (the path of `narrow` itself)
        eventually("the line of the continuation called off", || !diary_of(&root, "limit_called_off").is_empty());
        assert_eq!(diary_of(&root, "limit_called_off").into_iter().map(|(r, d)| (r, d["by"].clone())).collect::<Vec<_>>(), [(Some(RW4.to_string()), json!("narrowed"))]);
        // the reset: nothing starts it (the clock awaits a start: none was tried), and nothing more is said
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        assert!(!w.alive() && w.starts() == 1);
        assert_eq!((told("worker_limit"), told("worker_failed"), told("worker_done")), (1, 1, 0));
        assert!(bots::narrow(&mgr, &root, ID, now_ms()).is_empty(), "told once");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The writes of a chain: a change is read, made and written under the one lock of the changes (`change`), so two at once
    /// lose neither; a chain kept while its file was read wins over what the file said (`remember`); and the file is made
    /// under a name of its own for each write — something a worker put in the way of the one name of before (it knows its
    /// directory) stops no write, and nothing is left behind.
    #[test]
    fn a_chain_is_changed_one_change_at_a_time_and_nothing_stops_its_write() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        // in the way of the temporary file of before: a directory
        std::fs::create_dir(chat.dir().join("limit-chain.json.tmp")).unwrap();
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        cut(&rt, &chat, now_ms() / 1000 + 3600);
        assert_eq!((chain_file(&chat)["n"].as_u64(), chain_file(&chat)["due"].as_bool()), (Some(1), Some(true)), "written");
        let left: Vec<String> = std::fs::read_dir(chat.dir()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("limit-chain") && n != "limit-chain.json").collect();
        assert_eq!(left, ["limit-chain.json.tmp"], "nothing of its own left behind");
        // a change holds the lock of the changes from its read to its write
        let held_then = change(&chat, |_| CHAIN_WRITE.try_lock().is_err());
        assert!(held_then);
        // a file read a moment before a change kept meanwhile does not put the old chain back
        let old = Chain { n: 7, ..Chain::default() };
        assert_eq!(remember(chat.dir().clone(), old).n, 1, "memory's chain");
        assert_eq!(chain_of(&chat).n, 1);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The record of a worker tells "goes on by itself at the reset" from "its continuation is called off": one the bot's
    /// `stop_worker`, "Stop everything", the owner's stop or narrowing called off says `continues: false` beside its
    /// `limit_until` — the limit still holds what waits in its queue —, and the bot's diary has a line of it for each worker,
    /// whatever called it off and whether its process ran or not: `limit_called_off`, its reference the worker, `data: {by,
    /// continues_at, title}`. Nothing due — nothing called off, no line; a message that starts it again takes the word off; a
    /// conversation of the bot is no worker — nothing of it.
    #[test]
    fn a_continuation_called_off_is_said_in_the_record_and_the_diary() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RW1, "claude", Some(ACCOUNT)), (RW2, "claude", Some(ACCOUNT)), (RW3, "claude", Some(ACCOUNT))]);
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let resets = now_ms() / 1000 + 3 * 3600;
        let ws: Vec<Arc<Session>> = [RW1, RW2, RW3].iter().map(|id| paused_worker(&rt, &mgr, id, resets)).collect();
        let r = record(&ws[0]);
        assert_eq!((r["waits_for"].as_str(), r["limit_until"].as_u64(), r.get("continues")), (Some("limit"), Some(resets * 1000), None), "goes on by itself: no word of it");
        // the bot stops the first one, "Stop everything" the second, the owner the third — none has a process (stopped at its
        // limit)
        assert!(ws.iter().all(|w| !w.alive()));
        rt.block_on(bots::call(&ctx, GATE, "stop_worker", &json!({ "worker": RW1 }))).unwrap();
        assert!(call_off(&ws[1]) == Some(Called::Limit) && cancel(&ws[2], "owner") == Some(Called::Limit));
        for w in &ws {
            let r = record(w);
            assert_eq!((r["waits_for"].as_str(), r["limit_until"].as_u64(), r["continues"].clone()), (Some("limit"), Some(resets * 1000), json!(false)), "{r}");
            assert_eq!(serde_json::to_value(w.list_info()).unwrap()["continues"], json!(false), "in the list form too");
        }
        eventually("a line for each", || diary_of(&root, "limit_called_off").len() == 3);
        let mut lines = diary_of(&root, "limit_called_off");
        lines.sort_by_key(|(r, _)| r.clone());
        assert_eq!(lines, [RW1, RW2, RW3].iter().zip(["bot", "stop_all", "owner"]).map(|(id, by)| (Some(id.to_string()), json!({ "by": by, "continues_at": resets * 1000, "title": "review" }))).collect::<Vec<_>>());
        // called off once: nothing is due any more — not again, and no line
        assert!(cancel(&ws[0], "owner").is_none() && call_off(&ws[1]).is_none());
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(diary_of(&root, "limit_called_off").len(), 3);
        // a conversation of the bot: nothing (its continuation stays due — it is the bot)
        let chat = up(&rt, &mgr, CHAT);
        assert!(call_off(&chat).is_none() && record(&chat).get("continues").is_none());
        // the owner writes to the first one: it goes on with that (at the reset, behind what the limit cut), and the word goes
        let a = rt.block_on(ws[0].prompt_as(text("go on"), Value::Null)).unwrap();
        assert_eq!(a["waits_for"].as_str(), Some("limit"), "{a}");
        let r = record(&ws[0]);
        assert_eq!((r.get("continues"), r["limit_until"].as_u64()), (None, Some(resets * 1000)), "{r}");
        let all: Vec<&Arc<Session>> = std::iter::once(&chat).chain(ws.iter().filter(|w| w.alive())).collect();
        down(&rt, &all);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Workers no other test uses.
    const RX1: &str = "4e480000-0000-4000-8000-000000000041";
    const RX2: &str = "4e480000-0000-4000-8000-000000000042";
    const RX3: &str = "4e480000-0000-4000-8000-000000000043";

    /// What waited in a worker's queue for the owner's pause alone — the bot's message in its "Pause", no limit at all — is called
    /// off in words of that: "Stop everything" counts it apart from the continuations after the limit (`waited`), the bot's
    /// `stop_worker` says it in words of the pause; the diary's line is `queue_called_off`, no limit in its words; the record says
    /// `continues: false` — it does not go on by itself — with no limit beside it.
    #[test]
    fn what_waited_for_the_pause_alone_is_called_off_as_what_it_is() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RX2, "claude", Some(ACCOUNT)), (RX3, "claude", Some(ACCOUNT))]);
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude"], "max_workers": 2, "paused": { "by": "owner", "at": now_ms() } }));
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let (w, v) = (mgr.get(RX2).unwrap(), mgr.get(RX3).unwrap());
        for id in [RX2, RX3] {
            let r = rt.block_on(bots::call(&ctx, GATE, "message_worker", &json!({ "worker": id, "text": "look at the logs" }))).unwrap();
            assert_eq!(r["paused"], json!(true), "{r}");
        }
        assert!(w.meta.lock().unwrap().limit_hit.is_none(), "no limit at all");
        // the bot stops one of them: what waited goes by itself no more — in words of the pause
        let stop = rt.block_on(bots::call(&ctx, GATE, "stop_worker", &json!({ "worker": RX3 }))).unwrap();
        assert_eq!((stop.get("continues_at"), stop["note"].as_str()), (Some(&Value::Null), Some(CALLED_OFF_PAUSE)), "{stop}");
        // "Stop everything": no continuation after a limit — one worker whose queue waited for the pause
        let stopped = rt.block_on(crate::botpause::stop_route(&ctx, ID, now_ms())).ok().expect("“Stop everything”");
        assert_eq!((stopped["continuations"].clone(), stopped["waited"].clone()), (json!(0), json!(1)), "{stopped}");
        eventually("the diary's lines", || diary_of(&root, "queue_called_off").len() == 2 && !diary_of(&root, "stopped_all").is_empty());
        let mut lines: Vec<crate::botmem::Rec> = crate::botmem::day_recs(&root.join(".agentverse/bots/pilot"), &bots::local_date(now_ms())).into_iter().filter(|r| r.kind.as_deref() == Some("queue_called_off")).collect();
        lines.sort_by_key(|r| r.reference.clone());
        assert_eq!(lines.iter().map(|r| (r.reference.clone(), r.data.clone())).collect::<Vec<_>>(), [(Some(RX2.to_string()), json!({ "by": "stop_all", "title": "review" })), (Some(RX3.to_string()), json!({ "by": "bot", "title": "review" }))]);
        assert!(lines.iter().all(|l| l.text.contains("what waited in its queue for the owner's pause does not go by itself") && !l.text.contains("limit")), "{:?}", lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>());
        assert!(diary_of(&root, "limit_called_off").is_empty());
        assert_eq!((diary_of(&root, "stopped_all")[0].1["continuations"].clone(), diary_of(&root, "stopped_all")[0].1["waited"].clone()), (json!(0), json!(1)));
        for s in [&w, &v] {
            let rec = record(s);
            assert_eq!((rec["continues"].clone(), rec.get("limit_until"), rec["waits_for"].as_str()), (json!(false), None, Some("pause")), "{rec}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker the bot stopped in the pause of its limit, written to by the bot past the reset: the message takes `continues:
    /// false` off at once — nothing holds the worker's queue, and it goes on with that message —, and the record of a worker at
    /// work says nothing of it, whatever started it; the request the limit cut goes first as the request it is — no note that the
    /// chain goes on, and no `limit_over` in the diary: the chain did not go on by itself.
    #[test]
    fn a_worker_called_off_and_written_to_past_the_reset_goes_on_as_any() {
        let rt = rt();
        let root = tmp();
        let mgr = with_workers(&root, &[(RX1, "claude", Some(ACCOUNT))]);
        settings(&root, json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude"], "max_workers": 2 }));
        let ctx = bots::Ctx { mgr: mgr.clone(), home: root.clone(), tui_open: none() };
        let resets = now_ms() / 1000 + 3 * 3600;
        let w = paused_worker(&rt, &mgr, RX1, resets);
        rt.block_on(bots::call(&ctx, GATE, "stop_worker", &json!({ "worker": RX1 }))).unwrap();
        assert_eq!(record(&w)["continues"], json!(false));
        eventually("the diary's line", || !diary_of(&root, "limit_called_off").is_empty());
        // the reset: the mark comes off, nothing holds the worker's queue — and it does not go on by itself
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        let r = record(&w);
        assert!(r.get("limit_until").is_none() && r.get("waits_for").is_none() && r["continues"] == json!(false), "{r}");
        // the bot writes to it: the word goes with the message, and it starts — the request the limit cut first
        rt.block_on(bots::call(&ctx, GATE, "message_worker", &json!({ "worker": RX1, "text": "and check the links" }))).unwrap();
        assert!(!called_off(&w) && record(&w).get("continues").is_none(), "{}", record(&w));
        eventually("the request the limit cut goes", || w.alive() && sent(&w).len() == 2);
        assert_eq!((w.status(), record(&w).get("continues").cloned()), (Run::Working, None));
        // no word that the chain goes on: in the feed and in the diary
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!notes(&w).iter().any(|n| n["limit"] == "continued"), "{:?}", notes(&w));
        let kinds: Vec<String> = diary_kinds(&root).into_iter().filter(|k| k == "limit_called_off" || k == CONTINUE_EVENT).collect();
        assert_eq!(kinds, ["limit_called_off"]);
        end_turn(&rt, &w);
        eventually("then the message", || sent(&w).len() == 3);
        // whatever started it, a worker at work does not say it does not go on: the word called off a moment and the process
        // in a turn — none; at rest — the word
        change(&w, |c| c.off = true);
        w.set_status(Run::Working);
        assert!(record(&w).get("continues").is_none(), "{}", record(&w));
        w.set_status(Run::Idle);
        assert_eq!(record(&w)["continues"], json!(false));
        down(&rt, &[&w]);
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- a chat the limit holds goes to another engine ----

    use crate::botmem::tests::{choose, moved_back, moved_to};

    /// All that says how the limit holds conversation `s` at `now`: its chain, its queue, its mark; what its record, the gate, the clock and the
    /// panel are told of it.
    fn hold_of(mgr: &Manager, s: &Session, now: u64) -> Value {
        let (r, mark) = (record(s), { let m = s.meta.lock().unwrap(); json!(m.limit_hit) });
        json!({ "chain": chain_file(s), "queue": queued(s), "mark": mark, "waits_for": r["waits_for"], "until": r["limit_until"], "held": format!("{:?}", held(s)), "stuck": stuck(s), "holds": holds(s), "moves": queue_moves(s),
            "goes_on": goes_on_at(s, now), "raised": bots::to_raise(mgr, &none(), now).iter().any(|x| x.id() == s.id()) })
    }
    fn undo(s: &Session) { s.engines_with(|e| e.next = None); }
    /// The settings of the workspace written again with `more` over them, as the service writes them.
    fn written(rt: &tokio::runtime::Runtime, root: &Path, more: &Value) {
        let mut v = json!({ "threads": opened(&[SECOND, GATE]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude"] });
        for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); }
        settings(root, v);
        rt.block_on(async { bots::file_written(&bots::settings_path(root, ID)) });
    }

    /// The main case of a change of the engine: the owner chooses another one for a chat the limit of its account holds. The limit is of the
    /// engine being left, so while the choice waits it holds nothing — what it cut may move the chat, the record promises no reset, the gate
    /// and the clock take the chat for one that may go, the owner's message is not told to wait — and nothing of it is taken off: the choice
    /// dropped, the chat is held as it was, to the letter. The end of a chain the same way, and the hold of another conversation's mark on the
    /// account. What comes meanwhile is due as in any hold: a choice dropped leaves nothing in the queue that nobody would move.
    #[test]
    fn a_choice_of_another_engine_lets_the_limit_go_and_takes_nothing_of_it() {
        let (rt, root) = (rt(), tmp());
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &chat, resets);
        down(&rt, &[&chat]);
        let (second, now) = (mgr.get(SECOND).unwrap(), now_ms());
        let cut_off = hold_of(&mgr, &chat, now);
        assert_eq!((cut_off["until"].as_u64(), cut_off["goes_on"].as_u64(), cut_off["moves"].as_bool(), cut_off["raised"].as_bool()), (Some(resets * 1000), Some(resets * 1000), Some(false), Some(false)));
        choose(&chat, "codex");
        let free = hold_of(&mgr, &chat, now);
        for (k, v) in [("held", json!("None")), ("stuck", json!(false)), ("holds", json!(false)), ("moves", json!(true)), ("raised", json!(true)), ("waits_for", Value::Null), ("until", Value::Null), ("goes_on", Value::Null)] { assert_eq!(free[k], v, "{k}"); }
        for k in ["chain", "queue", "mark"] { assert_eq!(free[k], cut_off[k], "{k}: nothing of it is taken off"); }
        assert!(waits(&chat, &text("and the charts"), &Value::Null).is_none(), "the message is what moves the chat, not one more that waits for the reset");
        undo(&chat);
        assert_eq!(hold_of(&mgr, &chat, now), cut_off);
        // the end of a chain, which waits for the owner's word
        change(&chat, |c| *c = Chain { n: CHAIN_MAX + 1, stopped: true, ..Chain::default() });
        let stood = hold_of(&mgr, &chat, now);
        assert_eq!((stood["waits_for"].as_str(), stood["until"].clone(), stood["moves"].as_bool()), (Some("limit"), Value::Null, Some(false)));
        choose(&chat, "codex");
        assert_eq!((hold_of(&mgr, &chat, now)["moves"].as_bool(), held(&chat)), (Some(true), None), "the choice is the owner's word");
        undo(&chat);
        assert_eq!(hold_of(&mgr, &chat, now), stood);
        // the conversation next to it, held for that mark: an event comes while its choice waits, and the choice is dropped
        let until = record(&second)["limit_until"].as_u64().unwrap();
        choose(&second, "codex");
        assert!(held(&second).is_none());
        second.queue_push_keyed(text("event"), json!({ "bot_event": { "type": "worker_done", "worker": W1, "title": "docs" } }), "ev:165:1").unwrap();
        undo(&second);
        let v = hold_of(&mgr, &second, now);
        assert_eq!((v["until"].as_u64(), v["chain"]["due"].as_bool(), v["moves"].as_bool()), (Some(until), Some(true), Some(false)));
        second.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(tick(&mgr, &none(), resets * 1000 + 1));
        eventually("the event goes once the hold is over", || sent(&second).len() == 1);
        down(&rt, &[&second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and the chat goes at once: the choice starts one asleep in its pause for what waits in its queue (bots.rs `engine_choice`; the start is
    /// what changes its engine). What else holds it holds it as it did, over the clock's ticks too — the owner's pause, the core's stop of the
    /// spending, the budget of the conversation —, and it goes once that lets go; a chat with nothing in its queue is not started for a choice.
    #[test]
    fn a_choice_starts_a_chat_the_limit_holds_and_none_that_is_held_besides() {
        let rt = rt();
        let at = now_ms();
        for (why, more) in [("", json!({})), ("pause", json!({ "paused": { "by": "owner", "at": at } })), ("host_limit", json!({ "host_limit": { "stop": true, "reason": "workspace", "at": at } })), ("budget", json!({ "budget_thread_usd": 0.5 }))] {
            let root = tmp();
            let mgr = workspace(&root);
            crate::botpause::register(&mgr);
            // the turn an event began, cut; the conversation has spent past the budget of the last case
            let chat = up(&rt, &mgr, GATE);
            chat.emit(json!({ "kind": "result", "num_turns": 1, "cost_usd": 0.6 }));
            rt.block_on(chat.prompt_as(text("event"), json!({ "bot_event": { "type": "worker_done", "worker": W1, "title": "docs" } }))).unwrap();
            cut(&rt, &chat, at / 1000 + 2 * 3600);
            down(&rt, &[&chat]);
            written(&rt, &root, &more);
            let quiet = |what: &str| { std::thread::sleep(std::time::Duration::from_millis(200)); assert_eq!((chat.starts(), chat.queue_len(), chat.alive()), (1, 1, false), "{why}: {what}"); };
            choose(&chat, "codex");
            rt.block_on(async { bots::engine_choice(&chat) });
            if !why.is_empty() {
                quiet("held as before");
                assert_eq!(record(&chat)["waits_for"].as_str(), Some(why));
                rt.block_on(bots::tick(&mgr, &none(), now_ms()));
                quiet("the clock");
                written(&rt, &root, &json!({}));
                // (a minute on: the clock tries again after a pause)
                rt.block_on(bots::tick(&mgr, &none(), now_ms() + 60_000));
            }
            eventually(&format!("{why}: it is started"), || chat.starts() == 2);
            let second = mgr.get(SECOND).unwrap();
            second.set_stand_in(Some(("cat >/dev/null", 0)));
            choose(&second, "codex");
            rt.block_on(async { bots::engine_choice(&second) });
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(second.starts(), 0, "an empty queue moves nothing");
            down(&rt, &[&chat]);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// The limit cuts a turn while the owner's choice waits for its end: what was cut goes to the engine chosen, and at once — the feed says that,
    /// and promises no reset it would wait for. The mark, the count and the queue are what they are at any cut: the choice dropped, the chat
    /// waits as it would have. The cut that would end the chain says no "the bot stands": the owner has given a word. Under the core's
    /// stop of the spending nothing goes, to no engine: that is said as always.
    #[test]
    fn a_turn_cut_while_a_choice_waits_is_told_with_the_engine_that_goes_on() {
        let (rt, root) = (rt(), tmp());
        let mgr = workspace(&root);
        crate::botpause::register(&mgr);
        let chat = mgr.get(GATE).unwrap();
        let resets = now_ms() / 1000 + 2 * 3600;
        // the end of a turn as `turn_end` sees it, without a process: nothing takes the queue here
        let cut_turn = |answered: bool| {
            let seq = chat.emit(json!({ "kind": "user", "content": text("put the report together") }))["seq"].as_u64().unwrap();
            if answered { chat.emit(json!({ "kind": "assistant", "message": { "content": [{ "type": "text", "text": "Beginning." }] } })); }
            chat.meta.lock().unwrap().limit_hit = Some(json!({ "window": "five_hour", "at": now_ms() / 1000, "resets_at": resets }));
            turn_end(&chat, true);
            seq
        };
        choose(&chat, "codex");
        let seq = cut_turn(false);
        assert_eq!(notes(&chat), [json!({ "message": "The usage limit of the sign-in is used up (five_hour): from here on Codex runs the chat — I will repeat the request that was cut off.", "continues": "retry", "n": 1, "window": "five_hour" })]);
        assert_eq!((chain_file(&chat), queued(&chat)[0]["qid"].clone()), (json!({ "v": 1, "n": 1, "due": true, "cut": seq }), json!(format!("retry:{seq}"))));
        assert!(held(&chat).is_none() && queue_moves(&chat));
        undo(&chat);
        assert_eq!((held(&chat), queue_moves(&chat)), (Some(Hold { reason: Reason::Limit, until: Some(resets * 1000), stop: None }), false), "the choice dropped: it waits for the reset");
        // the sixth in a row
        choose(&chat, "codex");
        change(&chat, |c| c.n = CHAIN_MAX);
        cut_turn(true);
        assert_eq!(notes(&chat).last().cloned().unwrap(), json!({ "message": "The usage limit of the sign-in is used up (five_hour): from here on Codex runs the chat — I will ask to go on from where it was cut.", "continues": "continue", "n": 6, "window": "five_hour" }));
        assert!(!diary_kinds(&root).iter().any(|k| k == "limit_stopped") && queue_moves(&chat));
        undo(&chat);
        assert_eq!(held(&chat), Some(Hold { reason: Reason::Limit, until: None, stop: None }), "dropped: the chain has ended, and the record says it waits for a word");
        // the core's stop
        change(&chat, |c| *c = Chain::default());
        choose(&chat, "codex");
        written(&rt, &root, &json!({ "host_limit": { "stop": true, "reason": "workspace", "at": now_ms() } }));
        cut_turn(true);
        let n = notes(&chat).last().cloned().unwrap();
        assert_eq!((n["held"].as_str(), n["message"].as_str().map(|m| m.contains("I will go on once the spending limit lets go"))), (Some("host_limit"), Some(true)), "{n}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The chat has changed its engine (`engine_moved`): the mark and the chain were the former one's, what waits in the queue is due and goes
    /// after the start. The system's word to go on is said anew for the engine that will read it — no limit has reset there, and the models of
    /// before are not its —: at the head, once, with its marks, of the engine the turn was cut on whatever was tried between; told again, or
    /// caught halfway by an end of the adapter, still once. The request itself goes as it is. At a return the word is what it was.
    #[test]
    fn a_change_of_the_engine_ends_the_chain_and_says_the_word_to_go_on_anew() {
        let (_rt, root) = (rt(), tmp());
        let mgr = workspace(&root);
        let chat = mgr.get(GATE).unwrap();
        let seq = chat.emit(json!({ "kind": "user", "content": text("a report on schedule"), "untold": true }))["seq"].as_u64().unwrap();
        chat.emit(json!({ "kind": "assistant", "message": { "content": [{ "type": "text", "text": "Beginning." }] } }));
        chat.meta.lock().unwrap().limit_hit = Some(json!({ "at": now_ms() / 1000, "resets_at": now_ms() / 1000 + 3600 }));
        change(&chat, |c| c.n = 2);
        turn_end(&chat, true);
        chat.queue_push_as(text("and the charts"), Value::Null);
        chat.queue_push_keyed(text("put the report together"), Value::Null, "retry:77");
        let qids = || queued(&chat).iter().map(|i| i["qid"].as_str().unwrap_or("owner").to_string()).collect::<Vec<_>>();
        let words = || queued(&chat)[0]["content"][0]["text"].as_str().unwrap().to_string();
        let marks = || marks_of(&queued(&chat)[0]);
        let (word, marked, plain) = (words(), marks(), format!("limit:{seq}"));
        assert_eq!((qids(), marked.clone()), (vec![plain.clone(), "owner".into(), "retry:77".into()], json!({ "bot_event": { "type": "limit_over", "n": 3 }, "untold": true })));
        let said_for = |to: &str| format!("{EVENT_HEAD}\nevent: limit_over\nwhat happened: your turn was cut by the usage limit of your account on Claude Code, and the owner has moved this conversation to {to} — go on here where it was cut, with this engine's own models (for subagents too).\n>>>");
        moved_to(&chat, "codex", None);
        assert_eq!((words(), qids(), marks()), (said_for("Codex"), vec![format!("{plain}:codex"), "owner".into(), "retry:77".into()], marked.clone()));
        assert_eq!((chain_file(&chat), held(&chat), record(&chat).get("limit_hit").is_some_and(|h| !h.is_null())), (json!({ "v": 1, "n": 0, "due": true }), None, false));
        // told again, a mark on the record still; and the adapter gone between the new word and the end of the former one
        chat.meta.lock().unwrap().limit_hit = Some(json!({ "at": now_ms() / 1000 }));
        bots::engine_moved(&chat, "claude", false);
        assert!(serde_json::from_slice::<Value>(&std::fs::read(chat.dir().join("meta.json")).unwrap()).unwrap().get("limit_hit").is_none_or(|h| h.is_null()), "off, on the disk too");
        assert_eq!((words(), qids()), (said_for("Codex"), vec![format!("{plain}:codex"), "owner".into(), "retry:77".into()]));
        chat.queue_push_first_keyed(go_on_message(GO_ON), marked.clone(), &plain).unwrap();
        engine_moved(&chat, "claude", false);
        assert_eq!((words(), qids()), (said_for("Codex"), vec![format!("{plain}:codex"), "owner".into(), "retry:77".into()]));
        // on to pi: the turn was cut on Claude Code all the same
        moved_to(&chat, "pi", None);
        assert_eq!((words(), qids()), (said_for("pi"), vec![format!("{plain}:pi"), "owner".into(), "retry:77".into()]));
        moved_back(&chat);
        assert_eq!((words(), qids(), marks()), (word, vec![plain, "owner".into(), "retry:77".into()], marked));
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- … and what the limit cut goes with it ----

    /// A chat of the bot on Claude Code, no process, and what its CLI says there line by line — as the CLI itself was seen to say it. `owner` (`B` —
    /// the second message of a scene, written into the turn that runs), `event`, `run` (of a job told to nobody), `picture` — a message; `says`,
    /// `calls`, `came` — the engine's words, a call of a tool, what came of it; `over`, `stopped`, `failed` — the end of a turn; `refused` — its
    /// service refuses at the usage limit: a line of the CLI's own, the turn ends in an error; `reset` — the limit is over, and what waits first is
    /// handed to the engine.
    fn told_by_the_cli(rt: &tokio::runtime::Runtime, chat: &Arc<Session>, scene: &str) {
        let line = |v: Value| rt.block_on(chat.on_message(v));
        let end = |v: Value| { let mut r = json!({ "type": "result", "subtype": "success", "num_turns": 1, "total_cost_usd": 0.0, "is_error": false, "result": "ok" }); for (k, x) in v.as_object().unwrap() { r[k] = x.clone(); } line(r) };
        chat.set_status(Run::Idle);
        for step in scene.split_whitespace() {
            let said = |t: &str, marks: Value| { let mut e = json!({ "kind": "user", "content": text(t) }); for (k, x) in marks.as_object().unwrap() { e[k] = x.clone(); } chat.emit(e); };
            match step {
                "owner" => said("delete the old branches", json!({})),
                "B" => said("and the tags too", json!({})),
                "event" => said("the worker has finished", json!({ "bot_event": { "type": "worker_done", "worker": W1, "title": "docs" } })),
                "run" => said("check the disk", json!({ "bot_event": { "type": "job_run" }, "untold": true })),
                "picture" => { chat.emit(json!({ "kind": "user", "content": [{ "type": "image", "media_type": "image/png", "bytes": 9 }] })); }
                "says" => line(json!({ "type": "assistant", "message": { "model": "claude-x", "content": [{ "type": "text", "text": "Looking." }] } })),
                "calls" => line(json!({ "type": "assistant", "message": { "model": "claude-x", "content": [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "git branch" } }] } })),
                "came" => line(json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "main" }] } })),
                "over" => end(json!({})),
                "stopped" => end(json!({ "subtype": "interrupted", "is_error": true, "result": "" })),
                "failed" => {
                    line(json!({ "type": "assistant", "message": { "model": "<synthetic>", "content": [{ "type": "text", "text": "API Error: 500" }] } }));
                    end(json!({ "is_error": true, "result": "API Error: 500 Internal server error" }));
                }
                "refused" => {
                    line(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": now_ms() / 1000 + 3600 } }));
                    line(json!({ "type": "assistant", "message": { "model": "<synthetic>", "content": [{ "type": "text", "text": "You've hit your limit" }] }, "error": "rate_limit" }));
                    end(json!({ "is_error": true, "result": "You've hit your limit" }));
                }
                "reset" => {
                    chat.meta.lock().unwrap().limit_hit = None;
                    let first = queued(chat).remove(0);
                    let mut e = json!({ "kind": "user", "content": first["content"], "qid": first["qid"] });
                    for (k, x) in marks_of(&first).as_object().into_iter().flatten() { e[k] = x.clone(); }
                    assert!(chat.queue_remove(first["id"].as_str().unwrap()));
                    chat.emit(e);
                }
                other => panic!("{other}"),
            }
        }
        chat.set_status(Run::Exited);
    }
    /// What waits in the queue of `s`, in order: the word to go on as `word`, any other message by its words.
    fn waiting(s: &Session) -> Vec<String> { queued(s).iter().map(|i| if i.pointer("/bot_event/type") == Some(&json!(CONTINUE_EVENT)) { "word".to_string() } else { i["content"][0]["text"].as_str().unwrap().to_string() }).collect() }

    /// A message the engine at its limit heard nothing of goes to the next one itself, as whoever wrote it wrote it — the refusal Claude Code writes
    /// as a line of its own is no answer —: one, two written at once, one written into a turn that had begun its work or had done it, after any
    /// number of refusals in a row. The word to go on goes, and first, only for work cut in the middle — and for what the journal has no words of.
    /// Nothing the engine has done is asked for again.
    #[test]
    fn what_the_limit_refused_goes_to_the_next_engine_as_it_was_written() {
        let rt = rt();
        let (a, b) = ("delete the old branches", "and the tags too");
        for (scene, goes) in [
            ("owner refused", vec![a]),
            ("owner refused reset refused reset refused", vec![a]),
            ("owner says over owner refused", vec![a]),
            // (one that failed its own way before is not of this cut)
            ("event failed owner refused", vec![a]),
            ("event refused", vec!["the worker has finished"]),
            ("run refused", vec!["check the disk"]),
            ("owner says refused", vec!["word"]),
            ("owner calls came refused", vec!["word"]),
            ("owner says refused reset refused", vec!["word"]),
            ("owner refused reset says refused", vec!["word"]),
            // two messages at once: each has a turn of its own
            ("owner B refused refused", vec![a, b]),
            ("owner B refused refused reset refused", vec![a, b]),
            ("owner B refused refused refused", vec![a, b]),
            ("owner B says refused refused", vec!["word", b]),
            // written into a turn: it goes with the next request, after the result of a tool — the one refused; or that heard it
            ("owner calls B came refused", vec!["word", b]),
            ("owner B calls came refused", vec!["word", b]),
            ("owner calls came B says came refused", vec!["word", b]),
            ("owner calls B came says refused", vec!["word"]),
            // … or has its own turn after that one: the turn before was done, or stopped by the owner; or cut as well
            ("owner B says over refused", vec![b]),
            ("owner says B stopped refused", vec![b]),
            ("owner B stopped refused", vec![b]),
            ("owner says B refused refused", vec!["word", b]),
            // … and one more was written while that turn was on its way to be refused
            ("event owner says over B refused refused", vec![a, b]),
            // a turn the engine began by itself is refused, and nobody has asked anything: what was done, or stopped, is not asked for again
            ("owner says over refused", vec!["word"]),
            ("owner stopped refused", vec!["word"]),
            // a picture is not kept: there is nothing to send again
            ("picture refused", vec!["word"]),
        ] {
            let root = tmp();
            let mgr = workspace(&root);
            let chat = mgr.get(GATE).unwrap();
            told_by_the_cli(&rt, &chat, scene);
            assert_eq!((waiting(&chat).len(), chat.queue_len()), (1, 1), "{scene}: one word at the head while the chat stays: {:?}", waiting(&chat));
            assert_eq!(waiting(&chat)[0], "word", "{scene}");
            chat.queue_push_as(text("what is new?"), Value::Null);
            moved_to(&chat, "codex", None);
            assert_eq!(waiting(&chat), [goes.clone(), vec!["what is new?"]].concat(), "{scene}");
            // each with its marks, under the id of its place in the journal; told again, nothing changes; and the way back
            let all = journal(&chat);
            for i in queued(&chat).iter().filter(|i| i["qid"].as_str().is_some_and(|q| q.starts_with("retry:"))) {
                let of = all.iter().find(|e| i["qid"] == format!("retry:{}", e["seq"])).unwrap();
                assert_eq!((&i["content"], marks_of(i)), (&of["content"], marks_of(of)), "{scene}");
            }
            let was = queued(&chat);
            bots::engine_moved(&chat, "claude", false);
            assert_eq!(queued(&chat), was, "{scene}");
            // (back at Claude Code, whose own conversation has what was written into the turn it began: the word alone, as if the chat had stayed)
            moved_back(&chat);
            let there = if goes[0] == "word" { vec!["word"] } else { goes };
            assert_eq!(waiting(&chat), [there, vec!["what is new?"]].concat(), "{scene}, back");
            assert!(queued(&chat).iter().all(|i| !i["content"][0]["text"].as_str().unwrap().contains("moved this conversation")), "{scene}: no engine has moved at a return");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// … and the engine that gets it has the owner's own request: a turn of the owner's, with no word of the system's in it — also when Claude Code
    /// was only tried in between, and the chat goes back to the engine it had, far from its limit, or on to a third.
    #[test]
    fn a_request_the_limit_refused_is_the_owners_on_the_next_engine() {
        const ON_PI: &str = "c0000000-0000-4000-8000-0000000000d5";
        let rt = rt();
        for (from, first, then) in [(GATE, None, "pi"), (ON_PI, Some("claude"), "pi"), (ON_PI, Some("claude"), "omp")] {
            let root = tmp();
            let mgr = workspace_with(&root, &[(ON_PI, "pi", None)]);
            let chat = mgr.get(from).unwrap();
            if let Some(tried) = first { moved_to(&chat, tried, None); }
            told_by_the_cli(&rt, &chat, "owner refused");
            assert_eq!(waiting(&chat), ["word"]);
            if first == Some("claude") && then == "pi" { moved_back(&chat); chat.engines_with(|e| e.former("claude", "c-1")); } else { moved_to(&chat, then, None); }
            up(&rt, &mgr, from);
            eventually("the request goes", || sent(&chat).len() == 2);
            let e = journal(&chat).into_iter().rfind(|e| e["kind"] == "user").unwrap();
            assert_eq!((e["content"].clone(), marks_of(&e), chat.meta.lock().unwrap().agent.as_str()), (text("delete the old branches"), Value::Null, then));
            assert!(chat.bot_owner_turn() && chat.queue_len() == 0, "{from} → {then}: the owner's turn");
            down(&rt, &[&chat]);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// The word to go on refused itself by the engine it was reworded for waits as a request does (`retry:`), and is the word all the same: the next
    /// engine is told in words of its own — at a return, that of the engine the turn was cut on; further on, where it was cut and where the chat is.
    #[test]
    fn a_word_to_go_on_that_was_refused_is_said_anew_for_the_next_engine() {
        let rt = rt();
        for back in [true, false] {
            let root = tmp();
            let mgr = workspace(&root);
            let chat = mgr.get(GATE).unwrap();
            told_by_the_cli(&rt, &chat, "owner says refused");
            moved_to(&chat, "codex", None);
            // Codex takes it and is at its limit too: it says nothing, its turn ends in an error
            let first = queued(&chat).remove(0);
            chat.emit(json!({ "kind": "user", "content": first["content"], "qid": first["qid"], "bot_event": first["bot_event"] }));
            assert!(chat.queue_remove(first["id"].as_str().unwrap()));
            chat.meta.lock().unwrap().limit_hit = Some(json!({ "at": now_ms() / 1000 }));
            chat.emit(json!({ "kind": "result", "is_error": true, "text": "You've hit your usage limit" }));
            turn_end(&chat, true);
            assert!(queued(&chat)[0]["qid"].as_str().unwrap().starts_with("retry:") && queued(&chat)[0]["content"][0]["text"].as_str().unwrap().contains("to Codex"));
            if back { moved_back(&chat); } else { moved_to(&chat, "pi", None); }
            let q = queued(&chat);
            let words = q[0]["content"][0]["text"].as_str().unwrap();
            assert_eq!((q.len(), q[0]["bot_event"]["type"].as_str()), (1, Some(CONTINUE_EVENT)), "{q:?}");
            if back { assert!(words.contains(GO_ON), "{words}"); } else { assert!(words.contains(&go_on_there("Claude Code", "pi")), "{words}"); }
            // (its id is one the engine has had once already: it cannot be said under it again, and is not lost for that)
            chat.queue_keep_taken(&json!({ "qid": q[0]["qid"].as_str().unwrap().split(':').take(2).chain(["omp"]).collect::<Vec<_>>().join(":") }));
            moved_to(&chat, "omp", None);
            assert_eq!(queued(&chat), q, "{back}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// The owner's choice waits while the limit refuses his request: the feed says what will go to the engine chosen — the request itself, not a word
    /// to go on.
    #[test]
    fn a_request_refused_while_a_choice_waits_is_told_as_repeated_there() {
        let rt = rt();
        for (scene, how, then) in [("owner refused", "retry", "I will repeat the request that was cut off"), ("owner says refused", "continue", "I will ask to go on from where it was cut")] {
            let root = tmp();
            let mgr = workspace(&root);
            let chat = mgr.get(GATE).unwrap();
            choose(&chat, "codex");
            told_by_the_cli(&rt, &chat, scene);
            let n = notes(&chat).into_iter().rfind(|n| n.get("continues").is_some()).unwrap();
            assert_eq!((n["message"].clone(), n["continues"].as_str()), (json!(format!("The usage limit of the sign-in is used up (five_hour): from here on Codex runs the chat — {then}.")), Some(how)));
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// The adapter has gone after the record of a change of engine was written and before the hook ran: the end of a chain that lies beside the
    /// record is of the engine left. It holds nothing on the new one — the start that does the rest of the change is not held by it —, as it does on
    /// its own.
    #[test]
    fn the_end_of_a_chain_of_the_engine_left_does_not_hold_the_start_of_the_next() {
        let (_rt, root) = (rt(), tmp());
        let mgr = workspace(&root);
        let chat = mgr.get(GATE).unwrap();
        change(&chat, |c| *c = Chain { n: CHAIN_MAX + 1, stopped: true, ..Chain::default() });
        chat.queue_push_keyed(text("event"), json!({ "bot_event": { "type": "worker_done", "worker": W1, "title": "docs" } }), "ev:165:2").unwrap();
        assert_eq!((held(&chat).map(|h| h.reason), queue_moves(&chat), crate::enginemove::unfinished(&chat)), (Some(Reason::Limit), false, false));
        // one write: the new side of the record, and that the change has just been made
        chat.meta.lock().unwrap().agent = "codex".into();
        let after = chat.last_seq();
        chat.engines_with(|e| { e.owed = Some(crate::enginemove::Owed { why: "engine".into(), ..Default::default() }); e.moving = Some(crate::enginemove::Moving { after, ..Default::default() }); });
        drop(chat);
        drop(mgr);
        let mgr = restarted(&root);
        let chat = mgr.get(GATE).unwrap();
        assert_eq!((held(&chat), queue_moves(&chat), record(&chat).get("waits_for"), crate::enginemove::unfinished(&chat)), (None, true, None, true));
        assert!(bots::to_raise(&mgr, &none(), now_ms()).iter().any(|s| s.id() == GATE));
        // the rest of the change done, and the engine up: a chain is its own again
        bots::engine_moved(&chat, "claude", false);
        chat.engines_with(|e| e.moving = None);
        assert_eq!((chain_file(&chat), held(&chat)), (json!({ "v": 1, "n": 0, "due": true }), None));
        change(&chat, |c| *c = Chain { n: CHAIN_MAX + 1, stopped: true, ..Chain::default() });
        assert_eq!(held(&chat).map(|h| h.reason), Some(Reason::Limit));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A chat the bot has no more — the owner has closed it, or deleted the bot — with a choice of another engine and messages waiting for it: it is
    /// not started for them, not by the clock and not after a restart of the adapter, and with its process running none of them is handed over; the
    /// end of the limit changes nothing. The owner's next word in it goes to the engine chosen, and what waited with it. Settings that cannot be read
    /// for a moment make no former chat.
    #[test]
    fn a_former_chat_with_a_choice_goes_on_at_the_owners_word_alone() {
        let rt = rt();
        for (what, up_first) in [("closed", false), ("closed", true), ("deleted", false)] {
            let root = tmp();
            let mgr = workspace(&root);
            let mut chat = mgr.get(GATE).unwrap();
            let resets = now_ms() / 1000 + 3600;
            told_by_the_cli(&rt, &chat, "owner says refused");
            chat.queue_push_keyed(text("event"), json!({ "bot_event": { "type": "worker_done", "worker": W1, "title": "docs" } }), "ev:165:3").unwrap();
            // (the owner's word of before too: it was for the chat that was the bot's)
            chat.queue_push_as(text("and the charts"), Value::Null);
            choose(&chat, "pi");
            assert!(queue_moves(&chat) && crate::enginemove::unfinished(&chat), "the bot's own: it goes");
            std::fs::write(bots::settings_path(&root, ID), "{").unwrap();
            assert!(!bots::former(&chat));
            chat.set_bot_retired(true);
            assert!(!queue_moves(&chat), "its bot is being deleted");
            chat.set_bot_retired(false);
            written(&rt, &root, &json!({ "threads": opened(&[SECOND]) }));
            if what == "deleted" { std::fs::remove_file(bots::settings_path(&root, ID)).unwrap(); }
            assert!(bots::former(&chat) && !queue_moves(&chat) && !crate::enginemove::unfinished(&chat), "{what}");
            // (… caught in the middle of the change, the new engine not up yet: the same)
            let (was, mark) = { let mut m = chat.meta.lock().unwrap(); (m.engine.clone(), m.limit_hit.take()) };
            chat.engines_with(|e| { e.next = None; e.moving = Some(Default::default()); });
            assert!(!queue_moves(&chat) && !crate::enginemove::unfinished(&chat), "{what}");
            chat.meta.lock().unwrap().limit_hit = mark;
            chat.engines_with(|e| *e = *was.unwrap());
            // (a message of another bot that comes to it is no word of the owner's)
            chat.queue_push_as(text("how are things?"), json!({ "from_bot": { "id": "b1b2c3d4e5f6", "name": "Owl" } }));
            assert!(!queue_moves(&chat), "{what}");
            if up_first { up(&rt, &mgr, GATE); }
            let mut mgr = mgr;
            for again in [false, true] {
                if again && !up_first { drop(chat); mgr = restarted(&root); chat = mgr.get(GATE).unwrap(); chat.set_stand_in(Some(("cat >/dev/null", 0))); assert_eq!(rt.block_on(mgr.resume_live()), 0, "{what}"); }
                for at in [now_ms(), resets * 1000 + 60_000] { rt.block_on(bots::tick(&mgr, &none(), at)); }
                std::thread::sleep(std::time::Duration::from_millis(200));
                assert_eq!((chat.alive(), sent(&chat).len(), chat.queue_len(), chat.meta.lock().unwrap().agent.as_str()), (up_first, 1, 4, "claude"), "{what}");
            }
            chat.set_stand_in(Some(("cat >/dev/null", 0)));
            rt.block_on(chat.prompt_as(text("what was here?"), Value::Null)).unwrap();
            // (a bot without settings counts as a dispatcher, which runs on Claude Code alone: the choice is refused, and the message goes there)
            eventually("the owner's word moves it", || chat.meta.lock().unwrap().agent == if what == "deleted" { "claude" } else { "pi" } && sent(&chat).len() == 2);
            down(&rt, &[&chat]);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    // ---- the queue of a chat that is no bot's ----

    /// The reset the mark of `s` names has come: the mark is a minute old, its window over this moment.
    fn came(s: &Session) { let now = now_ms() / 1000; let mut m = s.meta.lock().unwrap(); let h = m.limit_hit.as_mut().unwrap(); h["at"] = json!(now - 60); h["resets_at"] = json!(rfc3339(now)); }
    /// What the engine of `s` was given does not change for a while, whoever looks at the queue.
    fn still(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, s: &Arc<Session>, given: &[&str], waits: usize) {
        rt.block_on(async { s.drain_queue() });
        rt.block_on(tick(mgr, &none(), now_ms()));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!((sent(s).iter().map(String::as_str).collect::<Vec<_>>(), s.queue_len()), (given.to_vec(), waits));
    }

    /// A turn of the owner's own chat the usage limit of its account cuts: what waits in the queue is not handed to the spent account —
    /// whoever looks at the queue, a restart of the adapter too —, the record says until when, and nothing else of a bot's pause is there: no
    /// continuation, no word of the hold. At the reset it goes by itself, a message a turn. A chat with nothing queued says nothing.
    #[test]
    fn the_queue_of_the_owners_chat_waits_for_the_limit() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let own = up(&rt, &mgr, OWN);
        rt.block_on(own.prompt_as(text("assemble the release"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 3600;
        for t in ["then check the links", "and describe it"] { own.queue_push(text(t)); }
        assert!(record(&own).get("queue_until").is_none(), "its own turn runs");
        cut(&rt, &own, resets);
        still(&rt, &mgr, &own, &["assemble the release"], 2);
        let r = record(&own);
        assert_eq!((r["queue_until"].as_u64(), r.get("waits_for"), r.get("limit_until"), r["queued"].as_array().unwrap().len()), (Some(resets * 1000), None, None, 2), "{r}");
        // a restart of the adapter: it is held as it was, from the record alone
        down(&rt, &[&own]);
        drop((own, mgr));
        let mgr = restarted(&root);
        let own = up(&rt, &mgr, OWN);
        still(&rt, &mgr, &own, &["assemble the release"], 2);
        assert_eq!(record(&own)["queue_until"].as_u64(), Some(resets * 1000));
        // the reset: the clock moves it, one message a turn
        came(&own);
        rt.block_on(tick(&mgr, &none(), now_ms()));
        eventually("the first of the queue goes", || sent(&own).len() == 2);
        assert_eq!((sent(&own)[1].as_str(), own.queue_len()), ("then check the links", 1));
        end_turn(&rt, &own);
        eventually("… and the next one after its turn", || sent(&own).len() == 3);
        let r = record(&own);
        assert!(r.get("queue_until").is_none() && r.get("limit_hit").is_none(), "{r}");
        down(&rt, &[&own]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's word past the limit: "Continue" sends the first of the queue at once — cut again, the rest waits for the new mark, a limit
    /// of its own —; a message he sends by hand goes at once and first, and an answer to it lets the queue go; "Clear" leaves nothing to wait.
    /// The choice of another engine takes the queue along: the limit is not that one's.
    #[test]
    fn the_owners_word_moves_a_queue_that_waits_for_the_limit() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let own = up(&rt, &mgr, OWN);
        rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
        for t in ["two", "three", "four"] { own.queue_push(text(t)); }
        let resets = now_ms() / 1000 + 3600;
        cut(&rt, &own, resets);
        still(&rt, &mgr, &own, &["one"], 3);
        let mark = |s: &Session| s.meta.lock().unwrap().limit_hit.clone().unwrap();
        own.meta.lock().unwrap().limit_hit.as_mut().unwrap()["at"] = json!(now_ms() / 1000 - 600);
        // "Continue": let go, and said on the disk too; there is nothing to let go a second time
        assert!(rt.block_on(async { own.queue_resume() }));
        eventually("the first of the queue goes", || sent(&own).len() == 2);
        assert!(record(&own).get("queue_until").is_none() && !own.queue_resume());
        // … into the same limit: the mark is this turn's, and holds what is left — the message refused with it, which goes first when the limit is over
        cut(&rt, &own, resets + 60);
        still(&rt, &mgr, &own, &["one", "two"], 3);
        assert_eq!((record(&own)["queue_until"].as_u64(), mark(&own).get("let_go"), mark(&own)["at"].as_u64().unwrap() + 5 > now_ms() / 1000), (Some((resets + 60) * 1000), None, true), "{}", mark(&own));
        // by hand: at once, before what waits; the answer to it says the account answers
        rt.block_on(own.prompt_as(text("and right now?"), Value::Null)).unwrap();
        assert_eq!((sent(&own).last().unwrap().as_str(), own.queue_len()), ("and right now?", 3));
        end_turn(&rt, &own);
        eventually("… and the queue after its turn", || sent(&own).last().unwrap() == "two");
        // (one the agent had begun to work on is not given again: only the core's move does that)
        rt.block_on(own.on_message(json!({ "type": "assistant", "message": { "role": "assistant", "model": "claude-opus-5-5", "content": [{ "type": "text", "text": "Looking." }] } })));
        cut(&rt, &own, resets);
        still(&rt, &mgr, &own, &["one", "two", "and right now?", "two"], 2);
        assert_eq!((own.queue_clear().unwrap(), record(&own).get("queue_until")), (2, None));
        // another engine chosen: nothing of this one's limit holds what waits for it
        own.queue_push(text("five"));
        assert!(queue_until(&own).is_some());
        own.engines_with(|e| e.next = Some(Default::default()));
        assert!(queue_until(&own).is_none() && record(&own).get("queue_until").is_none());
        down(&rt, &[&own]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Another account: the core's move repeats the request the limit cut — not the last of what waited, which would be the last request of the
    /// journal had it been handed over —, and the queue follows it; a move by the owner's hand sends the queue. Where the mark names no
    /// reset the queue waits as long as the core blocks such an account, half an hour through the gate, not the week the mark stays;
    /// and every engine's queue waits, not Claude Code's alone.
    #[test]
    fn the_queue_goes_to_the_account_the_chat_is_moved_to() {
        for by_core in [true, false] {
            let rt = rt();
            let root = tmp();
            let mgr = workspace(&root);
            let own = up(&rt, &mgr, OWN);
            rt.block_on(own.prompt_as(text("assemble the release"), Value::Null)).unwrap();
            own.queue_push(text("then check the links"));
            cut(&rt, &own, now_ms() / 1000 + 3600);
            still(&rt, &mgr, &own, &["assemble the release"], 1);
            if by_core { moved(&rt, &mgr, &own, "claude-3c4d"); } else {
                down(&rt, &[&own]);
                rt.block_on(mgr.create(CreateOpts { resume: Some(own.id()), reassign: true, account: Some("claude-3c4d".into()), ..Default::default() })).unwrap();
            }
            let want: &[&str] = if by_core { &["assemble the release", "assemble the release", "then check the links"] } else { &["assemble the release", "then check the links"] };
            for n in 2..=want.len() { eventually("it goes on there", || sent(&own).len() == n); end_turn(&rt, &own); }
            assert_eq!((sent(&own), own.queue_len()), (want.iter().map(|t| t.to_string()).collect::<Vec<_>>(), 0), "by the core: {by_core}");
            down(&rt, &[&own]);
            let _ = std::fs::remove_dir_all(&root);
        }
        let now = now_ms() / 1000;
        for (agent, account, hit, held_for) in [("claude", Some("claude-1a2b"), json!({ "at": now }), Some(3600)), ("claude", None, json!({ "at": now }), Some(1800)), ("codex", Some("codex-9f8e"), json!({ "at": now, "resets_at": rfc3339(now + 7200) }), Some(7200)),
            ("antigravity", Some("antigravity-7a6b"), json!({ "at": now }), Some(1800)), ("pi", None, json!({ "at": now - 1799 }), Some(1)), ("claude", Some("claude-1a2b"), json!({ "at": now - 3600 }), None), ("claude", Some("claude-1a2b"), json!({ "at": now - 60, "resets_at": rfc3339(now - 1) }), None)] {
            let root = tmp();
            let mgr = workspace(&root);
            let own = mgr.get(OWN).unwrap();
            { let mut m = own.meta.lock().unwrap(); m.agent = agent.into(); m.account = account.map(str::to_string); m.limit_hit = Some(hit.clone()); }
            assert_eq!(queue_until(&own).map(|u| u / 1000 - now), held_for, "{agent} {account:?} {hit}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// Codex says its limit by the error of the turn, after the window's own report: its chat's queue waits as Claude Code's does.
    #[test]
    fn the_queue_of_a_codex_chat_waits_too() {
        const CODEX: &str = "50000000-0000-4000-8000-000000000006";
        let rt = rt();
        let root = tmp();
        let d = root.join(".cloudos/agentd/sessions").join(CODEX);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("meta.json"), json!({ "id": CODEX, "agent": "codex", "cwd": root, "title": "Its own", "created_at": 1_790_000_000u64, "provider_session_id": "th-1", "account": "codex-9f8e" }).to_string()).unwrap();
        std::fs::write(d.join("events.jsonl"), "").unwrap();
        let mgr = workspace(&root);
        let s = mgr.get(CODEX).unwrap();
        let resets = now_ms() / 1000 + 4 * 3600;
        let _engine = rt.block_on(s.fake_input());
        rt.block_on(async {
            s.set_status(Run::Working);
            s.codex_on_message(json!({ "method": "turn/started", "params": { "turn": { "id": "tu-1" } } })).await;
            s.queue_push(text("later on"));
            s.codex_on_message(json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": { "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": resets } } } })).await;
            s.codex_on_message(json!({ "method": "turn/completed", "params": { "turn": { "id": "tu-1", "error": { "message": "You've hit your usage limit. Try again later." } } } })).await;
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((s.status(), s.queue_len(), sent(&s).len(), record(&s)["queue_until"].as_u64()), (Run::Idle, 1, 0, Some(resets * 1000)));
        let _ = std::fs::remove_dir_all(&root);
    }


    /// The refusal as Claude Code gives it once the limit is known to it: `rate_limit_event` comes when what it knows of the limit changes ("Rate limit event emitted
    /// when rate limit info changes"), so a process refused a second time says so by the turn alone — a line of its own, then the `result` with the same words.
    fn cut_again(rt: &tokio::runtime::Runtime, s: &Arc<Session>, says: &str) {
        rt.block_on(s.on_message(json!({ "type": "assistant", "error": "rate_limit", "message": { "role": "assistant", "model": "<synthetic>", "content": [{ "type": "text", "text": says }] } })));
        rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": true, "api_error_status": 429, "result": says, "num_turns": 1, "total_cost_usd": 0.0 })));
    }
    /// Its sentences: of a five-hour window, of a week, of usage credits, as 2.1.358 says them (heard from the CLI itself, before a stand-in of the API that refuses with the headers of
    /// a limit), and the one of before. The first is nobody's: words of a CLI to come, whose status says it
    const SAYS: [&str; 5] = ["Your plan is used up, come back later", "You've hit your 5-hour limit · resets WHEN", "You've hit your weekly limit · resets WHEN", "You're out of usage credits · resets WHEN", "You've hit your limit · resets 3pm (Europe/Moscow)"];

    /// A moment as those sentences have it: "Jan 4, 2027, 3:02am (UTC)"
    fn in_words(t: u64) -> String {
        let s = rfc3339(t); let n = |a: usize, b: usize| s[a..b].parse::<usize>().unwrap();
        let (h, m) = (n(11, 13), n(14, 16));
        format!("{} {}, {}, {}{}{} (UTC)", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][n(5, 7) - 1], n(8, 10), n(0, 4), if h % 12 == 0 { 12 } else { h % 12 }, if m == 0 { String::new() } else { format!(":{m:02}") }, if h < 12 { "am" } else { "pm" })
    }

    /// The hour in a sentence, every way 2.1.358 was heard to write it: the same day, the next, another year — to the end of its minute, for the limit is over somewhere in it. Not one
    /// that has passed (a guess waits longer, and does not try at every tick), of a zone the adapter has no table of, or further than any window goes.
    #[test]
    fn the_reset_a_sentence_names() {
        let now = epoch_of_rfc3339("2026-12-31T03:06:20Z").unwrap();
        for (t, want) in [("5am (UTC)", Some("2026-12-31T05:01:00Z")), ("8:06am (UTC)", Some("2026-12-31T08:07:00Z")), ("11:06pm (UTC)", Some("2026-12-31T23:07:00Z")), ("12:30pm (UTC)", Some("2026-12-31T12:31:00Z")),
            ("3:06am (Etc/UTC)", Some("2026-12-31T03:07:00Z")), ("2:06am (UTC)", Some("2027-01-01T02:07:00Z")), ("12am (UTC)", Some("2027-01-01T00:01:00Z")), ("Jan 4, 2027, 3:02am (UTC). Switch to another model to continue.", Some("2027-01-04T03:03:00Z")),
            ("Jan 4, 2027, 3am (UTC)", Some("2027-01-04T03:01:00Z")), ("Jan 3, 4:41am (UTC)", Some("2027-01-03T04:42:00Z")), ("Jan 3 at 5pm (UTC)", Some("2027-01-03T17:01:00Z")),
            ("3:05am (UTC)", None), ("8am (Europe/Moscow)", None), ("Mar 1, 2027, 3am (UTC)", None), ("Dec 30, 2026, 3am (UTC)", None), ("25am (UTC)", None), ("5:77am (UTC)", None), ("0am (UTC)", None), ("Foo 3, 2027, 5am (UTC)", None), ("Jan 1, 2, 2027, 5am (UTC)", None), ("soon (UTC)", None), ("", None)] {
            assert_eq!(reset_in_words(&format!("You've hit your 5-hour limit · resets {t}"), now).map(rfc3339).as_deref(), want, "{t}");
        }
        assert_eq!(reset_in_words("You've hit your limit", now), None);
        assert_eq!(reset_in_words(&format!("resets {}", in_words(now + 3600)), now).map(rfc3339).as_deref(), Some("2026-12-31T04:07:00Z"));
    }

    /// "Continue" into a limit that still holds: the process has told its reset already and does not tell it again. What is left of the queue waits for that reset, not
    /// for a guess of an hour — at the end of which the next message would go to the spent account, and one more every hour after it.
    #[test]
    fn a_limit_told_by_the_turn_alone_keeps_the_reset_that_is_known() {
        let rt = rt();
        let mut got = vec![];
        for says in SAYS {
            let root = tmp();
            let mgr = workspace(&root);
            let own = up(&rt, &mgr, OWN);
            rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
            for t in ["two", "three"] { own.queue_push(text(t)); }
            let resets = now_ms() / 1000 + 4 * 3600;
            cut(&rt, &own, resets);
            assert_eq!(record(&own)["queue_until"].as_u64(), Some(resets * 1000));
            assert!(rt.block_on(async { own.queue_resume() }));
            eventually("the first of the queue goes", || sent(&own).len() == 2);
            cut_again(&rt, &own, &says.replace("WHEN", &in_words(resets)));
            got.push((says, record(&own)["queue_until"].as_u64() == Some(resets * 1000), own.queue_len()));
            // … and once more, by the words of another window that holds longer: its hour, to the end of the minute
            assert!(rt.block_on(async { own.queue_resume() }));
            eventually("the same message goes", || sent(&own).len() == 3);
            let week = resets + 3 * 86_400;
            cut_again(&rt, &own, &format!("You've hit your weekly limit · resets {}", in_words(week)));
            assert_eq!((record(&own)["queue_until"].as_u64(), own.queue_len()), (Some((week / 60 * 60 + 60) * 1000), 2), "{says}");
            down(&rt, &[&own]);
            let _ = std::fs::remove_dir_all(&root);
        }
        assert_eq!(got, SAYS.map(|s| (s, true, 2)), "the reset it knows holds what is left, and the message it refused is first there");
    }

    /// The owner looks at his usage in the chat that waits: a command Claude Code answers by itself (`num_turns` 0) is no word of the account's, and what waits is not sent
    /// to it.
    #[test]
    fn a_command_the_cli_answers_by_itself_does_not_end_the_wait_for_the_limit() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let own = up(&rt, &mgr, OWN);
        rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
        own.queue_push(text("two"));
        let resets = now_ms() / 1000 + 4 * 3600;
        cut(&rt, &own, resets);
        rt.block_on(own.prompt_as(text("/cost"), Value::Null)).unwrap();
        rt.block_on(own.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "You are currently using your subscription", "num_turns": 0, "total_cost_usd": 0.0 })));
        still(&rt, &mgr, &own, &["one", "/cost"], 1);
        assert_eq!(record(&own)["queue_until"].as_u64(), Some(resets * 1000));
        down(&rt, &[&own]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A night at a limit whose reset nobody names — the gate's "cooling down", which comes with no `rate_limit_event` —: every half hour the clock tries the first of
    /// the queue. The try the account refuses takes nothing of the owner's with it: when the account answers again, every message is there and goes in its order.
    #[test]
    fn a_guess_at_the_reset_burns_no_message_of_the_queue() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let own = up(&rt, &mgr, OWN);
        own.meta.lock().unwrap().account = None;
        let refused = |s: &Arc<Session>| {
            const SAYS: &str = "API Error: Request rejected (429) · All credentials for model claude-fable-5-2 are cooling down via provider claude";
            rt.block_on(s.on_message(json!({ "type": "assistant", "message": { "role": "assistant", "model": "<synthetic>", "content": [{ "type": "text", "text": SAYS }] } })));
            rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": true, "result": SAYS, "num_turns": 1, "total_cost_usd": 0.0 })));
        };
        let picture = json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo=" } });
        rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
        own.queue_push(json!([picture, { "type": "text", "text": "two" }]));
        for t in ["three", "four"] { own.queue_push(text(t)); }
        refused(&own);
        let words = |s: &Session| queued(s).iter().map(|i| i["content"].as_array().unwrap().iter().rfind(|b| b["type"] == "text").unwrap()["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // each guess was wrong: the next one is twice as long, so a night is a few tries, and not one every half hour
        for (n, held_for) in [1u64, 2, 4, 8].into_iter().enumerate() {
            let mark = own.meta.lock().unwrap().limit_hit.clone().unwrap();
            assert_eq!(queue_until(&own).map(|u| u / 1000 - mark["at"].as_u64().unwrap()), Some(held_for * PAUSE_SHORT_SECS), "guess {}: {mark}", n + 1);
            own.meta.lock().unwrap().limit_hit.as_mut().unwrap()["at"] = json!(now_ms() / 1000 - held_for * PAUSE_SHORT_SECS);
            let (before, ends) = (sent(&own).len(), record(&own)["loud_ends"].clone());
            rt.block_on(tick(&mgr, &none(), now_ms()));
            eventually("the clock tries the first of the queue", || own.status() == Run::Working && sent(&own).len() == before + 1);
            refused(&own);
            // (he was told of the limit when it began: no push, no line to the channels for each try)
            assert_eq!((record(&own)["loud_ends"].clone(), journal(&own).iter().rfind(|e| e["kind"] == "result").unwrap()["untold"].clone()), (ends, json!(true)));
            assert_eq!(record(&own)["answers"]["n"], 1, "the limit itself, once");
            assert_eq!((words(&own), queued(&own)[0]["content"][0].clone()), (["two", "three", "four"].map(str::to_string).to_vec(), picture.clone()), "guess {}", n + 1);
        }
        // the core moves the chat: the request the account has refused goes once — it is at the head already —, and what waited follows
        let given = |s: &Session| journal(s).iter().filter(|e| e["kind"] == "user").map(|e| e["content"].as_array().unwrap().iter().rfind(|b| b["type"] == "text").unwrap()["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let from = given(&own).len();
        moved(&rt, &mgr, &own, "claude-3c4d");
        for n in 1..=3 { eventually("in its order", || given(&own).len() == from + n && own.status() == Run::Working); end_turn(&rt, &own); }
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((given(&own)[from..].to_vec(), own.queue_len()), (["two", "three", "four"].map(str::to_string).to_vec(), 0));
        down(&rt, &[&own]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The limit of one model ("Switch to another model … to continue"): a chat the owner has given another one waits for it no more — nor does a chat whose helper
    /// alone has hit it, when a turn of its own ends in another error.
    #[test]
    fn a_limit_of_one_model_holds_no_queue_of_another() {
        let rt = rt();
        // (Fable's window has no model in its name, and its sentence has. And the sentence may be all there is: now and then a process whose model was changed a moment before gives no
        // event with its first refusal either, 3 rounds of 87 with 2.1.358 — the hour is in the words then, and the queue does not wait for a guess)
        for (window, model, says) in [("seven_day_opus", "claude-opus-5-5", "You've hit your Opus limit · resets WHEN"), ("seven_day_overage_included", "claude-fable-5-2[1m]", "You've hit your Fable limit · resets WHEN. Switch to another model to continue."),
            ("", "claude-fable-5-2", "You've hit your Fable limit · resets WHEN. Switch to another model to continue."),
            // (one the account has refused in the name of a model the chat is not on, as far as is known here: its own all the same, or its queue would burn)
            ("seven_day_overage_included", "claude-opus-5-5", "You've hit your Fable limit · resets WHEN. Switch to another model to continue.")] {
            let root = tmp();
            let mgr = workspace(&root);
            let own = up(&rt, &mgr, OWN);
            own.meta.lock().unwrap().model = Some(model.into());
            rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
            own.queue_push(text("two"));
            let resets = (now_ms() / 1000 + 4 * 86_400) / 60 * 60;
            if !window.is_empty() { rt.block_on(own.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": window, "resetsAt": resets + 60 } }))); }
            cut_again(&rt, &own, &says.replace("WHEN", &in_words(resets)));
            let resets = resets + 60;
            assert_eq!(record(&own)["queue_until"].as_u64(), Some(resets * 1000), "its own model's");
            own.meta.lock().unwrap().model = Some("claude-sonnet-5".into());
            assert!(record(&own).get("queue_until").is_none(), "{window}: {}", record(&own));
            rt.block_on(tick(&mgr, &none(), now_ms()));
            eventually("it goes with the model he chose", || sent(&own).len() == 2);
            down(&rt, &[&own]);
            let _ = std::fs::remove_dir_all(&root);
        }
        // its helper has hit the limit of its own model, and the turn of the chat fell for another reason
        let root = tmp();
        let mgr = workspace(&root);
        let own = up(&rt, &mgr, OWN);
        own.meta.lock().unwrap().model = Some("claude-opus-5-5".into());
        rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
        own.queue_push(text("two"));
        rt.block_on(own.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "seven_day_sonnet", "resetsAt": now_ms() / 1000 + 86_400 } })));
        rt.block_on(own.on_message(json!({ "type": "result", "subtype": "success", "is_error": true, "result": "API Error: 500 Internal server error", "num_turns": 3, "total_cost_usd": 0.0 })));
        eventually("the limit is none of the chat's", || sent(&own).len() == 2);
        down(&rt, &[&own]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A turn that goes on although the window is spent (the usage credits of the plan are on: `rejected`, and the overage allowed): the line over the queue does not say
    /// that it waits for the reset — it goes when this turn ends.
    #[test]
    fn a_turn_that_goes_on_past_the_window_holds_no_queue() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let own = up(&rt, &mgr, OWN);
        rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
        own.queue_push(text("two"));
        rt.block_on(own.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": now_ms() / 1000 + 3600, "overageStatus": "allowed", "isUsingOverage": true } })));
        assert_eq!((own.status(), record(&own).get("queue_until")), (Run::Working, None));
        end_turn(&rt, &own);
        eventually("the queue goes", || sent(&own).len() == 2);
        down(&rt, &[&own]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A week's limit outlasts the day the adapter brings a quiet chat back within: the queue is to go by itself at the reset, whatever restarts of the adapter — a release —
    /// come before it; so when the reset has come while nobody ran. Not weeks after it.
    #[test]
    fn a_queue_that_waits_for_days_is_brought_back_with_its_chat() {
        for (reset_in, back) in [(3 * 86_400i64, true), (-2 * 3_600, true), (-9 * 86_400, false)] {
            let rt = rt();
            let root = tmp();
            let mgr = workspace(&root);
            let own = up(&rt, &mgr, OWN);
            rt.block_on(own.prompt_as(text("one"), Value::Null)).unwrap();
            own.queue_push(text("two"));
            cut(&rt, &own, now_ms() / 1000 + 3 * 86_400);
            // the adapter goes down without a word of the process it takes along, and starts long after the chat was heard of last
            let (dir, long) = (own.dir().clone(), 30 * 3_600 + (-reset_in).max(0) as u64);
            let journal = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
            down(&rt, &[&own]);
            drop((own, mgr));
            std::fs::write(dir.join("events.jsonl"), journal.lines().map(|l| { let mut e: Value = serde_json::from_str(l).unwrap(); e["ts"] = json!(e["ts"].as_u64().unwrap() - long * 1000); format!("{e}\n") }).collect::<String>()).unwrap();
            let mut m: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
            m["limit_hit"]["at"] = json!(m["limit_hit"]["at"].as_u64().unwrap() - long);
            m["limit_hit"]["resets_at"] = json!(rfc3339((now_ms() as i64 / 1000 + reset_in) as u64));
            std::fs::write(dir.join("meta.json"), m.to_string()).unwrap();
            let mgr = restarted(&root);
            for s in mgr.all() { s.set_stand_in(Some(("cat >/dev/null", 0))); }
            // (somebody asks for the records before the chats are brought back)
            let _ = mgr.list();
            assert_eq!(rt.block_on(mgr.resume_live()), usize::from(back), "{reset_in}");
            let own = mgr.get(OWN).unwrap();
            if reset_in > 0 {
                still(&rt, &mgr, &own, &["one"], 1);
                assert!(record(&own)["queue_until"].is_u64());
                came(&own);
                rt.block_on(tick(&mgr, &none(), now_ms()));
            }
            if back { eventually("it goes at the reset", || sent(&own).len() == 2); down(&rt, &[&own]); } else { assert_eq!((own.alive(), own.queue_len()), (false, 1)); }
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// Many lives of the owner's chat at its limit: he queues, writes by hand, looks at his usage, lets the queue go; turns go well, are refused — with the reset named or
    /// not —, cut in the middle, fall for another reason; hours pass, the adapter starts anew. Whatever comes, no message of the queue is lost or taken twice by an engine that worked on it, they go in
    /// their order, and none waits where nothing holds it.
    #[test]
    fn no_life_of_a_chat_at_its_limit_loses_a_message() {
        struct Rnd(u64);
        impl Rnd { fn n(&mut self, n: u64) -> u64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (self.0 >> 33) % n } }
        let rt = rt();
        // (LIVES — more of them, by hand)
        for seed in 0..std::env::var("LIVES").ok().and_then(|n| n.parse().ok()).unwrap_or(12u64) {
            let mut r = Rnd(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
            let root = tmp();
            let mut mgr = workspace(&root);
            let mut own = up(&rt, &mgr, OWN);
            if seed % 3 == 0 { own.meta.lock().unwrap().account = None; own.save_meta(); }
            let (mut queued_all, mut worked, mut log): (Vec<String>, Vec<String>, Vec<String>) = Default::default();
            let settle = |s: &Arc<Session>| eventually("nothing is on its way", || s.in_flight() == 0);
            let waits = |s: &Session| queued(s).iter().map(|i| i["content"][0]["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
            let says = |s: &Arc<Session>, model: &str, t: &str| rt.block_on(s.on_message(json!({ "type": "assistant", "message": { "role": "assistant", "model": model, "content": [{ "type": "text", "text": t }] } })));
            let over = |s: &Arc<Session>, err: bool, t: &str, turns: u64| rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": err, "result": t, "num_turns": turns, "total_cost_usd": 0.0 })));
            // so many seconds pass: the marks are that much older
            let pass = |s: &Session, secs: u64| { let mut m = s.meta.lock().unwrap(); if let Some(h) = m.limit_hit.as_mut() { h["at"] = json!(h["at"].as_u64().unwrap().saturating_sub(secs)); if let Some(t) = h["resets_at"].as_str().and_then(epoch_of_rfc3339) { h["resets_at"] = json!(rfc3339(t.saturating_sub(secs))); } } };
            let steps = 45;
            for step in 0..steps + 80 {
                // at the end everything is let go: the limits are over, every turn goes well
                let calm = step >= steps;
                let last = sent(&own).last().cloned().unwrap_or_default();
                if own.status() == Run::Working {
                    match if calm { 0 } else { r.n(8) } {
                        0..=2 => { log.push(format!("{last}: well")); says(&own, "claude-opus-5-5", "Done."); over(&own, false, "Done.", 1); worked.push(last); }
                        3 => { let t = now_ms() / 1000 + [600, 4 * 3600, 3 * 86_400][r.n(3) as usize]; log.push(format!("{last}: refused until +{} s", t - now_ms() / 1000)); rt.block_on(own.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": t } }))); cut_again(&rt, &own, &SAYS[r.n(5) as usize].replace("WHEN", &in_words(t))); if !last.starts_with('q') { worked.push(last); } }
                        4 | 5 => { log.push(format!("{last}: refused")); cut_again(&rt, &own, &SAYS[r.n(5) as usize].replace("WHEN", &in_words(now_ms() / 1000 + [600, 4 * 3600, 3 * 86_400][r.n(3) as usize]))); if !last.starts_with('q') { worked.push(last); } }
                        6 => { log.push(format!("{last}: cut in the middle")); says(&own, "claude-opus-5-5", "Looking."); cut_again(&rt, &own, &SAYS[r.n(5) as usize].replace("WHEN", &in_words(now_ms() / 1000 + 4 * 3600))); worked.push(last); }
                        _ => { log.push(format!("{last}: fell")); over(&own, true, "API Error: 500 Internal server error", 1); worked.push(last); }
                    }
                } else if calm {
                    pass(&own, 9 * 86_400);
                } else {
                    match r.n(9) {
                        0 | 1 => { let t = format!("q{}", queued_all.len() + 1); log.push(format!("queues {t}")); queued_all.push(t.clone()); own.queue_push(text(&t)); rt.block_on(async { own.drain_queue() }); }
                        2 => { let t = format!("h{step}"); log.push(format!("writes {t}")); rt.block_on(own.prompt_as(text(&t), Value::Null)).unwrap(); }
                        3 => { log.push("/cost".into()); rt.block_on(own.prompt_as(text("/cost"), Value::Null)).unwrap(); over(&own, false, "You are using your subscription", 0); }
                        4 => { log.push("“Continue”".into()); rt.block_on(async { own.queue_resume() }); }
                        5 | 6 => { let secs = [300, 1900, 3700, 20_000][r.n(4) as usize]; log.push(format!("{secs} s pass")); pass(&own, secs); }
                        _ => {
                            log.push("the adapter starts anew".into());
                            settle(&own);
                            let dir = own.dir().clone();
                            let kept: Vec<(PathBuf, Vec<u8>)> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| (f.path(), std::fs::read(f.path()).unwrap())).collect();
                            down(&rt, &[&own]);
                            // (nobody of the one before writes into its files any more)
                            assert!(rt.block_on(own.hands_free()));
                            for (p, b) in kept { std::fs::write(p, b).unwrap(); }
                            drop((own, mgr));
                            mgr = restarted(&root);
                            for s in mgr.all() { s.set_stand_in(Some(("cat >/dev/null", 0))); }
                            assert_eq!(rt.block_on(mgr.resume_live()), 1, "{seed}: {log:#?}");
                            own = mgr.get(OWN).unwrap();
                            eventually("it is back", || own.status() != Run::Starting);
                        }
                    }
                }
                settle(&own);
                rt.block_on(tick(&mgr, &none(), now_ms()));
                rt.block_on(async { bots::look_at_queues(&mgr.all()) });
                settle(&own);
                if own.status() == Run::Idle && !waits(&own).is_empty() { assert!(queue_until(&own).is_some_and(|u| u > now_ms()), "{seed}: {:?} wait for nothing: {log:#?}", waits(&own)); }
                // what an engine has worked on, what it has now, what waits: every message once, in its order
                let now: Vec<String> = worked.iter().filter(|t| t.starts_with('q')).cloned().chain((own.status() == Run::Working).then(|| sent(&own).last().unwrap().clone()).filter(|t| t.starts_with('q'))).chain(waits(&own)).collect();
                assert_eq!(now, queued_all, "{seed}: {log:#?}");
                if calm && queue_until(&own).is_none() && waits(&own).is_empty() && own.status() == Run::Idle { break }
            }
            assert_eq!((waits(&own).len(), own.status()), (0, Run::Idle), "{seed}: {log:#?}");
            down(&rt, &[&own]);
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}
