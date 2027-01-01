//! The core's spending limits for the turns a bot starts by itself (the adapter is given what is left of them by the host and
//! checks against it).
//!
//! **The hole.** The core holds its day limits of spending (cloudd budgets.rs: the last 24 hours, "stop" or "warn", a
//! workspace's own and the total) at the owner's own word: a prompt, a queued message, an edit, "allow and retry"; the host's
//! inbox asks it before it delivers (agents botinbox.rs). What a bot starts by itself went past it: its workers' events, the
//! wakes of its waits, the continuations after the limit of an account, the event before a compaction, the workers it starts
//! and writes to, its messages to other conversations — the core learned of their spending afterwards, from its ledger.
//!
//! **The verdict.** The service asks the core every 30 s for the running workspaces with bots, and when its verdict changes —
//! a stop put or lifted — writes it into the settings file of every bot of the workspace: `host_limit: {stop, reason, at}`
//! (agents botspend.rs; `reason` — the workspace's own limit or the platform's, nothing of what is left); a stopped workspace
//! gets it once it runs again. This adapter
//! holds by it (`hold`: the reason `HostLimit` of botlimit.rs `held`): what the bot starts by itself waits in its queues — its
//! workers' events, the wakes, the event before a compaction, another bot's messages, the continuations after a limit (they
//! stay due) —, and so do its workers' queues; a turn under way ends as it would. The owner's word goes (`passes`): the core
//! held it at its prompt, the inbox before its delivery. A new worker, a message to a worker, a message to another
//! conversation, a sleep — refused in words (`refused`, `sleep_refused`), as the day budget refuses them. The stop lifted (the
//! verdict written without it), what waited moves, as at the lifting of the owner's pause (botpause.rs `release`). A verdict
//! a day old holds nothing (`VERDICT_TTL_MS`): the core's day slides, and a service that wrote a stop may not live to lift it
//! — one that lives writes a stop that stands again before that.
//!
//! **Trust**. The verdict is the host's word: the service writes it, and nothing the adapter says reaches the core. The
//! workspace can write the settings file too — a stop it forges holds itself; one it takes off lets it spend on its own
//! accounts again, which the core still counts, and the owner's own word stays the core's to hold.
//!
//! The feed and the diary say a stop, the other limit it holds by later, and its end once a change: what was said is kept by
//! memory, and for a restart of the adapter by the marker `host-limit.json` in the bot's home (`{v: 1, bot, at, reason?}`).
use crate::botlimit::{Hold, Reason};
use crate::botmem::{self, Whence};
use crate::bots::{self, Settings};
use crate::session::{fmt_ts, marks_of, now_ms, Manager, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What `/health` says of this adapter (main.rs `health`): 1 — `host_limit` of the settings holds what its bots start by
/// themselves.
pub const BOT_HOST_LIMIT: u32 = 1;
/// How long a verdict holds after its moment without being written again (ms): the core's day is the last 24 hours.
pub const VERDICT_TTL_MS: u64 = 86_400_000;
/// The limits a verdict names (`reason`): the workspace's own day limit, the platform's (the total of all the workspaces), none
/// of them. A service of before named the platform's `total`.
pub const REASONS: [&str; 3] = ["workspace", "platform", "none"];
/// A number the host may count with: a moment.
const NUMBER_MAX: u64 = (1 << 53) - 1;
const FILE: &str = "host-limit.json";
const FILE_MAX: u64 = 4096;
const NOTE_HEAD: &str = "<<<agentverse note (from the system, not from the owner)";
/// What a bot held by a stop is told it may not do meanwhile.
const HELD_WORDS: &str = "you start no turn by yourself while it holds — your workers' events, your wakes and the continuations after a limit wait in your queues —, no worker starts, and no message goes to a worker or to another conversation";
/// … and when it lets go.
const LETS_GO: &str = "It lets go by itself as the spending of the last 24 hours slides back under it, or when the owner raises it";

// ---- the verdict, as the settings have it ----

/// The service's verdict on the spending of the bot's workspace (`host_limit` of its settings): `stop` — the core stops the
/// new turns of the workspace; `reason` — the limit it is about (`REASONS`; None — a word this adapter does not know); `at` —
/// when the service had it from the core (ms).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Verdict { pub stop: bool, pub reason: Option<&'static str>, pub at: u64 }

/// `host_limit` of a settings file (bots.rs `parse`): None — none, `null`, or one that does not read — `stop` not a yes or a
/// no, `at` not a moment the host counts with. Not the closed way of `paused`: the verdict holds the workspace for its own
/// good, and whatever writes the file can take the field off as well. A file of a service of before: its `total` is the
/// platform's limit, its `left` is passed over.
pub(crate) fn of_settings(v: &Value) -> Option<Verdict> {
    let o = v.as_object()?;
    let stop = o.get("stop")?.as_bool()?;
    let at = o.get("at")?.as_u64().filter(|a| *a <= NUMBER_MAX)?;
    let reason = o.get("reason").and_then(|r| r.as_str()).map(|r| if r == "total" { "platform" } else { r }).and_then(|r| REASONS.iter().find(|x| **x == r).copied());
    Some(Verdict { stop, reason, at })
}

/// Whether verdict `v` holds at `now` (ms): a stop, no older than `VERDICT_TTL_MS`.
pub(crate) fn stops(v: &Verdict, now: u64) -> bool { v.stop && now < v.at.saturating_add(VERDICT_TTL_MS) }

// ---- memory ----

/// What memory knows of a bot's verdict: the verdict its settings had at the last look (None — none), whether it held the bot
/// then (`held`), and whether the feed and the diary have said its stop (`told`; None — not looked at since the adapter's
/// start: the marker says).
#[derive(Clone, Default)]
struct Known { verdict: Option<Verdict>, held: bool, told: Option<bool> }

/// The verdicts by the user's home and the bot: read from the settings once a bot (`of_bot`), then kept by the writes of the
/// settings (`settings_written`) and the clock (`tick`).
static KNOWN: Mutex<Option<HashMap<(PathBuf, String), Known>>> = Mutex::new(None);

/// One look at a bot's verdict at a time, with the write of its marker.
static WRITE: Mutex<()> = Mutex::new(());

fn known(uh: &Path, bot: &str) -> Option<Known> { KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(uh.to_path_buf(), bot.to_string()))).cloned() }

/// The verdict bot `bot` of the user's home `uh` is held by, as memory has it — read from its settings the first time.
pub(crate) fn of_bot(uh: &Path, bot: &str) -> Option<Verdict> {
    if let Some(k) = known(uh, bot) { return k.verdict }
    let l = bots::load(uh, bot);
    let read = if l.problem.is_some() { None } else { l.settings.host_limit };
    let held = read.as_ref().is_some_and(|v| stops(v, now_ms()));
    // (a look of its own meanwhile — a write of the settings, the clock — is newer than this read)
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry((uh.to_path_buf(), bot.to_string())).or_insert(Known { verdict: read, held, told: None }).verdict.clone()
}

/// The stop bot `bot` is held by at `now`: None — none, or one a day old.
fn stop_of(uh: &Path, bot: &str, now: u64) -> Option<Verdict> { of_bot(uh, bot).filter(|v| stops(v, now)) }

/// Whether the core's stop holds bot `bot` of the user's home `uh` now, as memory has it (botitems.rs `list_route`: nothing wakes
/// it at a time one can name).
pub(crate) fn holds_bot(uh: &Path, bot: &str) -> bool { stop_of(uh, bot, now_ms()).is_some() }

/// The limit a stop is about, in the owner's words, for a line of the feed: " (the daily limit of this workspace)", or nothing.
fn of_words(reason: Option<&str>) -> &'static str { match reason { Some("platform") => t!(" (the platform's daily spending limit)"), Some("workspace") => t!(" (the daily limit of this workspace)"), _ => "" } }

/// The stop that holds bot `bot` now, as memory has it, in the words of its line of the feed (`of_words`) — for the line of
/// the owner's pause lifted under it (botpause.rs `refresh`). None — no stop.
pub(crate) fn held_words(uh: &Path, bot: &str) -> Option<&'static str> { stop_of(uh, bot, now_ms()).map(|v| of_words(v.reason)) }

/// The hold of the core's stop on bot's conversation or worker `s` (botlimit.rs `held`, `queue_hold`): what it lets through is
/// `passes`'s. None — none, or no bot's.
pub(crate) fn hold(s: &Session) -> Option<Hold> {
    let (uh, bot) = crate::botpause::key_of(s)?;
    stop_of(&uh, &bot, now_ms()).map(|_| Hold { reason: Reason::HostLimit, until: None, stop: None })
}

/// Whether a message of a queue (its marks, the permanent id it goes under) goes past the core's stop: the owner's own word —
/// a message, an answer to the bot's question, a message of the host's inbox, the scheduled one too (the inbox asked the core
/// before it delivered it) —, not an event of the bot's (`bot_event`: a worker's, a wake, the event before a compaction, the
/// system's word to go on after a limit), not another bot's message (`from_bot`), not the request a limit cut once more
/// (`retry:…`, `limit:…`: a continuation is a turn the platform starts by itself).
pub(crate) fn passes(marks: &Value, qid: Option<&str>) -> bool {
    !crate::botroom::event(marks) && marks.get("from_bot").is_none() && !qid.is_some_and(|q| q.starts_with("retry:") || q.starts_with("limit:"))
}

/// The owner's word to conversation `s` (session.rs `prompt_as`) while the stop holds it and a continuation after a limit waits in
/// its queue: the word does not overtake it (what the owner wrote after a cut waits behind the request it cut) — it waits in the
/// queue behind it, and they go in their order once the stop lets go (botlimit.rs `reach`). The answer — `{queued, waits_for:
/// "host_limit"}`. None — not so: it goes as it would.
pub(crate) fn behind_continuation(s: &Arc<Session>, content: &Value, extra: &Value) -> Option<Value> {
    hold(s)?;
    if !passes(&marks_of(extra), extra.get("qid").and_then(|q| q.as_str())) || !s.queue_keyed().iter().any(|(_, q, _)| q.as_deref().is_some_and(crate::botlimit::continuation)) { return None }
    let content = match content { Value::String(t) => json!([{ "type": "text", "text": t }]), c => c.clone() };
    let item = s.queue_push_as(content, extra.clone());
    Some(json!({ "queued": item, "waits_for": "host_limit" }))
}

// ---- what the bot is told ----

fn stamp(ms: u64) -> String { fmt_ts(bots::local_shift(ms)) }

fn cap(t: &str) -> String { let mut c = t.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }

/// The stop, for the bot.
fn words(v: &Verdict) -> String {
    let of = match v.reason { Some("platform") => " — the owner's limit for the whole platform —", Some("workspace") => " of this workspace", _ => "" };
    format!("the platform's daily spending limit{of} is used up (the host said so at {})", stamp(v.at))
}

/// A tool of the bot's that starts what the stop holds — a worker, a message to one, a message to another conversation (bots.rs
/// `start_worker`, `message_worker`, botconv.rs `may_send`): refused in words for the model while the stop of its settings holds
/// (read anew with the call), `what` — what does not go.
pub(crate) fn refused(set: &Settings, what: &str) -> Result<(), String> {
    match set.host_limit.as_ref().filter(|v| stops(v, now_ms())) {
        Some(v) => Err(refusal(v, what)),
        None => Ok(()),
    }
}

fn refusal(v: &Verdict, what: &str) -> String { format!("{}: {what} while it holds. {LETS_GO}: do not try again meanwhile, and do not poll — tell the owner what you would do it for.", cap(&words(v))) }

/// `start_worker` (bots.rs) looks at the stop again under the lock of the starts, after the copy for the worker was laid out (it
/// may take minutes) and the lock was waited for — by memory, as it looks at the owner's pause (botpause.rs `start_stopped`): a
/// stop that came meanwhile refuses the start, in the words of `refused`.
pub(crate) fn start_held(uh: &Path, set: &Settings) -> Result<(), String> {
    match stop_of(uh, &set.id, now_ms()) { Some(v) => Err(refusal(&v, "no new worker starts")), None => Ok(()) }
}

/// Worker `w`, just started by `start_worker` (bots.rs), its task `task` not handed yet — and the stop has come meanwhile: it
/// stops, and its task waits in its queue, due (botlimit.rs `queued`) — it goes on with it by itself once the stop lets go, at
/// the next tick of the clock, as after the owner's "Pause" (botpause.rs `started_paused`). What the bot is told. None — no
/// stop: the task goes.
pub(crate) fn started_held(w: &Session, task: &Value, extra: &Value, uh: &Path, set: &Settings) -> Option<String> {
    let v = stop_of(uh, &set.id, now_ms())?;
    w.queue_push_as(task.clone(), extra.clone());
    let _ = w.stop();
    Some(format!("{} while worker {} was starting: it is stopped, and its task waits in its queue — it goes on with it by itself once the limit lets go. {LETS_GO}: do not start another worker for it, and do not poll.", cap(&words(&v)), w.id().chars().take(8).collect::<String>()))
}

/// The bot's sleep (botsleep.rs) is a call of a model at the bot's expense: not while the stop holds it — in the owner's words.
/// None — it may go.
pub(crate) fn sleep_refused(set: &Settings) -> Option<String> {
    set.host_limit.as_ref().filter(|v| stops(v, now_ms())).map(|_| t!("the platform's spending limit is used up — the bot's sleep does not start while it holds").to_string())
}

/// The note of the owner's word that goes to a conversation of a bot the stop holds (botitems.rs `note_of`): in the words of the
/// owner's platform. None — not a bot's chat, no stop, or not the owner's word.
pub(crate) fn note_line(s: &Session, extra: &Value) -> Option<String> {
    if !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat()) { return None }
    if !passes(&marks_of(extra), extra.get("qid").and_then(|q| q.as_str())) { return None }
    let (uh, bot) = crate::botpause::key_of(s)?;
    let v = stop_of(&uh, &bot, now_ms())?;
    Some(format!("{NOTE_HEAD}\n{}: {HELD_WORDS}. {LETS_GO}. This turn is the owner's word: answer it within that.\n>>>", words(&v)))
}

/// A line of the text of a wake that goes into the queue of a conversation the stop holds (botwaits.rs `wake_text`): it goes to
/// the engine only once the stop lets go — it says so then. None — no stop.
pub(crate) fn wake_line(s: &Session) -> Option<String> {
    let (uh, bot) = crate::botpause::key_of(s)?;
    stop_of(&uh, &bot, now_ms())?;
    Some("the platform's daily spending limit held it when it was due: the wake waited in your queue until the limit let go.\n".into())
}

/// The verdict for the bot's panel (botmem.rs `context_of`, `now.host_limit`): as its settings have it, and whether it holds the
/// bot now (`holds`: a stop no older than a day). Null — none.
pub(crate) fn panel(uh: &Path, bot: &str, now: u64) -> Value {
    match of_bot(uh, bot) { Some(v) => { let mut x = json!(v); x["holds"] = json!(stops(&v, now)); x } None => Value::Null }
}

// ---- the stop put and lifted: the settings written, the clock ----

/// The marker of a stop said: `{v: 1, bot, at, reason?}` — the moment of the verdict whose stop the feed and the diary said, and
/// the limit they said it by (none in a marker of before: not known).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Marker { v: u32, bot: String, #[serde(default)] at: u64, #[serde(default, skip_serializing_if = "Option::is_none")] reason: Option<String> }

/// The marker in `home` of the stop of bot `bot` said: one that does not read, or is another bot's (a bot made again under the
/// name of one deleted finds the home it had), says nothing.
fn marker_of(home: &Path, bot: &str) -> Option<Marker> {
    botmem::read_regular(&home.join(FILE), FILE_MAX).ok().flatten().and_then(|t| serde_json::from_str::<Marker>(&t).ok()).filter(|m| m.v == 1 && m.bot == bot)
}


/// The settings file of bot `bot` has been written through the files route (bots.rs `file_written`): the service's word on the
/// verdict is looked at anew and kept first (`learn`), before the owner's pause looks at the same write and moves what it lets go;
/// and then what that write puts, ends and moves, once the owner's pause has looked at it too (bots.rs `file_written`): one write
/// that lifts the pause and brings a stop lets nothing go past the stop, and one that lifts the stop and puts a pause moves nothing
/// past the pause — no module moves a queue before every memory that reads the file has read it.
pub(crate) fn settings_written(uh: &Path, seen: Option<Seen>) {
    let mgr = crate::botpause::manager_of(uh);
    follow(mgr.as_ref(), uh, seen, &bots::in_terminal);
}

/// One tick of the clock (bots.rs `tick`, after the owner's pauses): the verdict of every bot of the workspace as its settings
/// have it now — a stop a day old lets go here, and one written another way than through the files route (a restart of the
/// adapter between the two) is seen here.
pub(crate) async fn tick(mgr: &Arc<Manager>, tui_open: &bots::TuiCheck, _now: u64) {
    let mut seen: Vec<(PathBuf, String)> = Vec::new();
    for s in mgr.all() { if let Some(k) = crate::botpause::key_of(&s) { if !seen.contains(&k) { seen.push(k); } } }
    for (uh, bot) in seen { refresh(Some(mgr), &uh, &bot, &**tui_open); }
}

/// The verdict of bot `bot` looked at anew (`learn`), and what follows (`follow`).
fn refresh(mgr: Option<&Arc<Manager>>, uh: &Path, bot: &str, tui_open: &dyn Fn(&str) -> bool) { follow(mgr, uh, learn(uh, bot), tui_open) }

/// What a look at a bot's verdict found and kept (`learn`), for what follows it (`follow`): the settings it was read from, the
/// bot's home, the verdict; whether its stop is put now and not said yet (`put`), holds by another limit than the one said
/// (`was`: that one), was said and holds no more (`ended`), and whether what waited moves (`moves`).
pub(crate) struct Seen { set: Settings, home: PathBuf, v: Option<Verdict>, put: bool, was: Option<String>, ended: bool, moves: bool }

/// The verdict of bot `bot` looked at anew, from its settings, and kept — memory and the marker; nothing is said and nothing
/// moves here (`follow`). A stop that holds now and was not said is put; one said that holds by another limit now has changed ;
/// one that was said and holds no more — lifted, or a day old — has ended, and what waited moves; so it does when memory held the
/// bot by one that was never said. The marker follows what is said, for a restart (one that does not write is a warning: memory
/// says what was said). None — a bot without readable settings: memory keeps what it had.
pub(crate) fn learn(uh: &Path, bot: &str) -> Option<Seen> {
    let l = bots::load(uh, bot);
    if l.problem.is_some() { return None }
    let set = l.settings;
    let home = set.home.as_deref().and_then(|h| bots::checked_home(uh, h).ok())?;
    let now = now_ms();
    let v = set.host_limit.clone();
    let holds = v.as_ref().is_some_and(|v| stops(v, now));
    let (put, was, ended, moves) = {
        let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let before = known(uh, bot);
        let marker = marker_of(&home, bot);
        let told = before.as_ref().and_then(|k| k.told).unwrap_or(marker.is_some());
        let held = before.as_ref().is_some_and(|k| k.held);
        // the limit the stop was said by: memory's since this adapter looked, the marker's before that (none in one of before)
        let said: Option<String> = match before.as_ref().filter(|k| k.told == Some(true)) { Some(k) => k.verdict.as_ref().and_then(|v| v.reason).map(str::to_string), None => marker.as_ref().and_then(|m| m.reason.clone()) };
        let now_by = v.as_ref().and_then(|v| v.reason).map(str::to_string);
        let was = said.filter(|s| holds && told && Some(s) != now_by.as_ref());
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert((uh.to_path_buf(), bot.to_string()), Known { verdict: v.clone(), held: holds, told: Some(holds) });
        let path = home.join(FILE);
        if holds && (!told || was.is_some() || marker.as_ref().is_some_and(|m| m.reason.is_none() && now_by.is_some())) {
            let m = Marker { v: 1, bot: bot.to_string(), at: v.as_ref().map(|v| v.at).unwrap_or(0), reason: now_by };
            if let Err(e) = serde_json::to_vec(&m).map_err(|e| e.to_string()).and_then(|b| crate::session::write_synced(&path, &b).map_err(|e| e.to_string())) { tracing::warn!("bot {bot}: {FILE} was not written: {e}"); }
        }
        if !holds && told { if let Err(e) = std::fs::remove_file(&path) { if e.kind() != std::io::ErrorKind::NotFound { tracing::warn!("bot {bot}: {FILE} was not removed: {e}"); } } }
        (holds && !told, was, !holds && told, !holds && (told || held))
    };
    Some(Seen { set, home, v, put, was, ended, moves })
}

/// What a look found, followed: a stop put — the feed and the diary say it, once; ended — they say that, and what waited moves
/// (`release`), as it does when memory held the bot by a stop never said.
fn follow(mgr: Option<&Arc<Manager>>, uh: &Path, seen: Option<Seen>, tui_open: &dyn Fn(&str) -> bool) {
    let Some(Seen { set, home, v, put, was, ended, moves }) = seen else { return };
    if put || ended || was.is_some() { crate::hub::touch(); }
    let Some(mgr) = mgr else { return };
    if let (true, Some(v)) = (put, &v) {
        let of = of_words(v.reason);
        say(mgr, &set, json!({ "message": t!("The platform's spending limit is used up{of}: the bot starts no turn by itself — the workers' events, wakes, continuations and other bots' messages wait in the queue, no new worker starts, no message goes to a worker or to another chat. A turn already going on is finished. The limit lets go by itself when the spending of the last 24 hours drops below it — or raise it in “Models”."), "host_limit": true, "reason": v.reason, "at": v.at }));
        diary(uh, &home, &set, "host_limit", json!({ "reason": v.reason, "at": v.at }), "the platform's daily spending limit is used up: the bot starts no turn by itself until it lets go");
    }
    // the stop said holds by another limit now: said once, as a stop put is
    if let (Some(was), Some(v)) = (&was, &v) {
        let what = match v.reason { Some("platform") => t!("the platform's daily spending limit"), Some("workspace") => t!("the daily limit of this workspace"), _ => t!("another limit") };
        say(mgr, &set, json!({ "message": t!("The platform's spending limit now holds by {what}: the bot still starts no turn by itself. The limit lets go by itself when the spending of the last 24 hours drops below it — or raise it in “Models”."), "host_limit": true, "reason": v.reason, "at": v.at, "reason_was": was }));
        diary(uh, &home, &set, "host_limit", json!({ "reason": v.reason, "at": v.at, "reason_was": was }), "the stop of the platform's spending limit holds by another limit now: the bot still starts no turn by itself");
    }
    if ended {
        // a day old and not written again: the service that wrote it may be gone — the bot goes on by what the core counts
        let stale = v.as_ref().is_some_and(|v| v.stop);
        let message = if stale { t!("The stop of the platform's spending limit is more than a day old, and the service did not confirm it: the bot starts turns by itself again — what waited in the queue goes.") } else { t!("The platform's spending limit holds no more: the bot starts turns by itself again — what waited in the queue goes.") };
        say(mgr, &set, json!({ "message": message, "host_limit": false, "stale": stale }));
        diary(uh, &home, &set, "host_limit_over", json!({ "stale": stale }), if stale { "the stop of the platform's spending limit is a day old and was not confirmed: the bot starts turns by itself again" } else { "the platform's spending limit lets the bot go: what waited in the queues goes on" });
    }
    if moves { crate::botpause::release(mgr, uh, &set, tui_open); }
}

/// A line of the feed, in the bot's common chat.
fn say(mgr: &Manager, set: &Settings, data: Value) {
    if let Some(s) = set.chat.as_deref().and_then(|c| mgr.get(c)) { s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": data })); }
}

/// A line of the bot's diary (`kind`: `host_limit`, `host_limit_over`), off the async thread.
fn diary(uh: &Path, home: &Path, set: &Settings, kind: &'static str, data: Value, text: &str) {
    let (uh, home, opts, id, text, now) = (uh.to_path_buf(), home.to_path_buf(), set.memory.clone(), set.id.clone(), text.to_string(), now_ms());
    botmem::offload(move || { if let Err(e) = botmem::diary(&uh, &home, &opts, Whence::System, Some(kind), None, data, &text, now) { tracing::debug!("bot {id}: the diary line was not written: {e}"); } });
}

/// The memory of the verdicts of a home forgotten, as a restart of the adapter forgets it (tests).
#[cfg(test)]
pub(crate) fn forget(uh: &Path) { if let Some(m) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.retain(|k, _| k.0 != uh); } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botitems::Look;
    use crate::botlimit::held;
    use crate::botmem::tests::{settings, tmp};
    use crate::bots::Ctx;
    use crate::session::{CreateOpts, Status};

    const ID: &str = "a1b2c3d4e5f6";
    /// the bot's common chat (the settings of `botmem::tests::settings` name it) and a conversation opened next to it; two
    /// workers the chat started (ids no other test uses: the signals are kept by the worker's id for the whole process); the
    /// owner's own conversation
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const SECOND: &str = "c0000000-0000-4000-8000-0000000000c2";
    const W1: &str = "5e000000-0000-4000-8000-0000000000e1";
    const W2: &str = "5e000000-0000-4000-8000-0000000000e2";
    const OWN: &str = "5e000000-0000-4000-8000-0000000000f1";
    const OWL: &str = "ffffffffffff";
    /// The line of the feed a stop of the workspace's own limit puts, and the one of its end.
    const PUT: &str = "The platform's spending limit is used up (the daily limit of this workspace): the bot starts no turn by itself — the workers' events, wakes, continuations and other bots' messages wait in the queue, no new worker starts, no message goes to a worker or to another chat. A turn already going on is finished. The limit lets go by itself when the spending of the last 24 hours drops below it — or raise it in “Models”.";
    const OVER: &str = "The platform's spending limit holds no more: the bot starts turns by itself again — what waited in the queue goes.";

    fn opened(ids: &[&str]) -> Value { ids.iter().map(|id| json!({ "session": id, "kind": "chat", "created_at": 1_790_000_100u64 })).collect() }
    fn base() -> Value { json!({ "threads": opened(&[SECOND]), "max_threads": 4, "mode": "full", "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude"], "access": { "conversations": "all", "write": true } }) }
    /// A workspace of one bot on the disk, nothing running: its chat, a conversation opened next to it, two of its workers, and
    /// a conversation of the owner's own.
    fn workspace(root: &Path) -> Arc<Manager> {
        let sessions = root.join(".cloudos/agentd/sessions");
        let cwd = root.join("orbit");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        let chat = json!({ "id": ID, "kind": "chat" });
        let worker = |task: &str| json!({ "id": ID, "kind": "worker", "by": CHAT, "task": task, "entry": "chat" });
        for (id, bot) in [(CHAT, chat.clone()), (SECOND, chat), (W1, worker("docs")), (W2, worker("tests")), (OWN, Value::Null)] {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": cwd, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot, "account": "claude-1a2b" }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        settings(root, base());
        opened_anew(root)
    }
    /// The workspace opened on the disk — what a restart of agentd does: what this process keeps in memory of the verdicts, the
    /// pauses and the gate of the home is forgotten.
    fn opened_anew(root: &Path) -> Arc<Manager> {
        forget(root);
        crate::botpause::forget(root);
        bots::forget_turns(root, ID);
        let mgr = Arc::new(Manager::open(root.join(".cloudos/agentd/sessions")).unwrap());
        mgr.set_user_home(root);
        crate::botpause::register(&mgr);
        mgr
    }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap() }
    fn none() -> bots::TuiCheck { Arc::new(|_: &str| false) }
    fn ctx(root: &Path, mgr: &Arc<Manager>) -> Ctx { Ctx { mgr: mgr.clone(), home: root.to_path_buf(), tui_open: none() } }
    fn eventually(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("not in 30 s: {what}"); }
    fn pause() { std::thread::sleep(std::time::Duration::from_millis(200)); }
    fn journal(s: &Session) -> Vec<Value> { std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect() }
    /// What the engine of `s` was handed, by its first words, in order.
    fn sent(s: &Session) -> Vec<String> { journal(s).into_iter().filter(|e| e["kind"] == "user").map(|e| e["content"][0]["text"].as_str().unwrap_or("").to_string()).collect() }
    fn notes(s: &Session) -> Vec<Value> { journal(s).into_iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"].clone()).collect() }
    fn said(s: &Session, put: bool) -> usize { notes(s).iter().filter(|n| n["host_limit"] == put).count() }
    fn record(s: &Session) -> Value { serde_json::to_value(s.info()).unwrap() }
    fn qids(s: &Session) -> Vec<String> { s.info().queued.iter().map(|i| i["qid"].as_str().unwrap_or("owner").split(':').next().unwrap().to_string()).collect() }
    fn text(t: &str) -> Value { json!([{ "type": "text", "text": t }]) }
    fn home(root: &Path) -> PathBuf { root.join(".agentverse/bots/pilot") }
    fn marker(root: &Path) -> Value { std::fs::read_to_string(home(root).join(FILE)).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    fn chain(s: &Session) -> Value { std::fs::read_to_string(s.dir().join("limit-chain.json")).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    fn diary_kinds(root: &Path) -> Vec<String> { crate::botmem::day_recs(&home(root), &bots::local_date(now_ms())).into_iter().filter_map(|r| r.kind).collect() }
    /// The conversation runs on a stand-in for its engine (`cat`), at rest. The resume names its directory: the process of the
    /// tests may have no home of its own (fs.rs `resolve_paths`).
    fn up(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, root: &Path, id: &str) -> Arc<Session> {
        let s = mgr.get(id).unwrap();
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(id.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() })).unwrap();
        assert!(s.alive());
        s
    }
    fn down(rt: &tokio::runtime::Runtime, all: &[&Arc<Session>]) { for s in all { rt.block_on(async { let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await, "the stand-in did not go"); }); } }
    fn end_turn(rt: &tokio::runtime::Runtime, s: &Arc<Session>) { rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 }))); }
    /// The record of conversation `id` once the end of its process is written in it (`own_run: false`).
    fn settled(root: &Path, id: &str) {
        let path = root.join(".cloudos/agentd/sessions").join(id).join("meta.json");
        eventually("the record says its process ended", || std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|m| m["own_run"] == false));
    }
    fn worker_done(worker: &str, by: &str) -> bots::Signal { bots::Signal { worker: worker.into(), by: by.into(), title: "docs".into(), what: bots::What::Done, text: "ready".into(), key: format!("ev:{worker}:{}", uuid::Uuid::new_v4()) } }
    fn wake_of(wait: u64) -> Value { json!({ "bot_event": { "type": crate::botwaits::WAKE_EVENT, "wait": wait, "reason": "time" } }) }
    /// The service's verdicts: a stop of the workspace's own limit at `at`, and its end.
    fn stop(at: u64) -> Value { json!({ "stop": true, "reason": "workspace", "at": at }) }
    fn lifted(at: u64) -> Value { json!({ "stop": false, "reason": "workspace", "at": at }) }
    /// The service writes the bot's settings through the files route (`file_written`), with fields of the test's own over
    /// `base()`.
    fn written(rt: &tokio::runtime::Runtime, root: &Path, more: Value) {
        let mut v = base();
        for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); }
        settings(root, v);
        let path = bots::settings_path(root, ID);
        rt.block_on(async { bots::file_written(&path) });
    }
    /// The limit of the account cuts the turn of `s`, as Claude Code says it.
    fn cut(rt: &tokio::runtime::Runtime, s: &Arc<Session>, resets: u64) {
        rt.block_on(s.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets } })));
        rt.block_on(s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
    }

    /// The core's stop: the verdict the service writes holds what the bot starts by itself — a worker's event, the wake of a
    /// wait, the event before a compaction, another bot's message, the request a limit cut once more: each waits in the queue,
    /// spends no try and starts no process —, while the owner's word goes past it — a message the owner scheduled (the inbox
    /// asked the core before it delivered it), the inbox's message, a prompt, the answer to the bot's question — with a note in
    /// the platform's words. The record and the panel say `host_limit`; the feed and the diary say it once; the marker in the
    /// home keeps that it was said.
    #[test]
    fn the_cores_stop_holds_the_bots_own_and_lets_the_owners_word_through() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        assert_eq!(held(&chat), Some(Hold { reason: Reason::HostLimit, until: None, stop: None }));
        assert_eq!((record(&chat)["waits_for"].as_str(), crate::botlimit::thread_state(&chat, "idle"), crate::botlimit::thread_waits_for(&chat)), (Some("host_limit"), "waiting_host_limit", json!("host_limit")));
        assert_eq!(marker(&root), json!({ "v": 1, "bot": ID, "at": at, "reason": "workspace" }), "what was said, for a restart");
        // the panel: the verdict, and its conversations — neither waiting for a slot nor held by a budget
        let cx = crate::botmem::context(&c, ID).unwrap();
        let n = &cx["now"];
        assert_eq!((n["host_limit"].clone(), n["threads_host_limit"].as_u64(), n["threads_waiting"].as_u64(), n["threads_held"].as_u64()), (json!({ "stop": true, "reason": "workspace", "at": at, "holds": true }), Some(2), Some(0), Some(0)), "{n}");
        assert!(cx["threads"].as_array().unwrap().iter().all(|t| t["state"] == "waiting_host_limit" && t["waits_for"] == "host_limit"), "{}", cx["threads"]);
        // said once: the same verdict written again, the clock — nothing more
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        let put: Vec<Value> = notes(&chat).into_iter().filter(|n| n["host_limit"] == true).collect();
        assert_eq!(put.len(), 1, "said once");
        assert_eq!((put[0]["message"].as_str(), put[0]["reason"].as_str(), put[0]["at"].as_u64()), (Some(PUT), Some("workspace"), Some(at)));
        eventually("the diary says so", || diary_kinds(&root).contains(&"host_limit".to_string()));
        assert_eq!(diary_kinds(&root).iter().filter(|k| *k == "host_limit").count(), 1);
        // what is the bot's own waits — none of it reaches the engine
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        chat.queue_push_keyed(text("wake"), wake_of(1), "wait:e0:1");
        chat.queue_push_as(text("before the compaction"), json!({ "bot_event": { "type": bots::FLUSH_EVENT, "pct": 80 } }));
        chat.queue_push_as(text("Message from the bot \"Owl\":\n\nhi"), json!({ "from_bot": { "id": OWL, "name": "Owl" } }));
        chat.queue_push_keyed(text("put the report together"), json!({}), "retry:7");
        rt.block_on(async { chat.drain_queue() });
        pause();
        assert_eq!(sent(&chat), Vec::<String>::new(), "nothing of the bot's own went");
        assert_eq!(qids(&chat), ["ev", "wait", "owner", "owner", "retry"]);
        assert!(chat.info().queued.iter().all(|i| i.get("tries").is_none()), "no try spent");
        assert!(crate::botlimit::stuck(&chat) && !crate::botlimit::queue_moves(&chat));
        assert_eq!(chain(&chat)["due"], json!(true), "what was queued under the stop is due when it lets go (botlimit.rs)");
        assert_eq!(crate::botlimit::wait_held(&chat), Some("host_limit"), "a wake that waits in the queue says why");
        // (the request a limit cut is the owner's word of before: a later word of the owner's does not overtake it; here it is
        // taken out of the queue, as the owner's "×" takes it)
        let retry = chat.info().queued.iter().find(|i| i["qid"] == "retry:7").unwrap()["id"].as_str().unwrap().to_string();
        assert!(chat.queue_remove(&retry));
        // the owner's word goes past it all: a message the owner scheduled — the inbox asked the core before it delivered it —,
        // with the note that says the stop
        rt.block_on(async { crate::botinbox::deliver_route(&c, ID, &json!({ "n": 5, "chat": CHAT, "content": text("put off"), "kind": "scheduled" }), now_ms()) }).unwrap();
        eventually("the owner's scheduled message goes", || sent(&chat).len() == 1);
        let user = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap();
        assert_eq!((user["content"][0]["text"].as_str(), user["qid"].as_str()), (Some("put off"), Some("in:5")));
        let note = user["note"].as_str().unwrap_or("");
        assert!(note.contains(&format!("{NOTE_HEAD}\nthe platform's daily spending limit of this workspace is used up (the host said so at {}): you start no turn by yourself while it holds — your workers' events, your wakes and the continuations after a limit wait in your queues —, no worker starts, and no message goes to a worker or to another conversation. It lets go by itself as the spending of the last 24 hours slides back under it, or when the owner raises it. This turn is the owner's word: answer it within that.\n>>>", stamp(at))), "{note}");
        end_turn(&rt, &chat);
        // … the inbox's message, a prompt, and the owner's answer to the bot's question
        rt.block_on(async { crate::botinbox::deliver_route(&c, ID, &json!({ "n": 6, "chat": CHAT, "content": text("what about the report?") }), now_ms()) }).unwrap();
        eventually("the inbox's message goes", || sent(&chat).len() == 2);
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
        pause();
        assert_eq!(sent(&chat).len(), 4, "and after each turn nothing of the bot's own goes");
        assert_eq!(qids(&chat), ["ev", "wait", "owner", "owner"]);
        // a conversation of the bot without a process is not started for what the stop holds: not by an event, not by the clock
        let second = mgr.get(SECOND).unwrap();
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        assert!(bots::to_raise(&mgr, &none(), now_ms()).iter().all(|s| s.id() != SECOND && s.id() != CHAT));
        pause();
        assert!(!second.alive() && second.starts() == 0, "not started");
        assert_eq!((record(&second)["waits_for"].as_str(), crate::botlimit::thread_state(&second, "stopped")), (Some("host_limit"), "waiting_host_limit"));
        // the owner's own conversation: nothing of it is held
        assert_eq!(held(&mgr.get(OWN).unwrap()), None);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the bot's tools would start while the stop holds — a new worker, a message to a worker, a message to another
    /// conversation — is refused in words for the model, and nothing is started or queued; a worker at work ends its turn. The
    /// sleep is not started, by the schedule or by the owner's word. Lifted, they go again.
    #[test]
    fn what_the_tools_would_start_is_refused_in_words() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let w2 = up(&rt, &mgr, &root, W2);
        rt.block_on(w2.prompt_as(text("Task from the bot \"Pilot\": tests"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        assert_eq!(w2.status(), Status::Working);
        let at = now_ms();
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let before = bots::bot_workers(&mgr, ID).len();
        let words = format!("The platform's daily spending limit of this workspace is used up (the host said so at {}): ", stamp(at));
        let tail = " while it holds. It lets go by itself as the spending of the last 24 hours slides back under it, or when the owner raises it: do not try again meanwhile, and do not poll — tell the owner what you would do it for.";
        let no = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "docs", "task": "write the docs" }))).unwrap_err();
        assert_eq!(no, format!("{words}no new worker starts{tail}"));
        assert_eq!(bots::bot_workers(&mgr, ID).len(), before, "nothing started");
        let no = rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W2, "text": "and the integration ones as well" }))).unwrap_err();
        assert_eq!(no, format!("{words}no message goes to a worker{tail}"));
        let no = rt.block_on(bots::call(&c, CHAT, "message_conversation", &json!({ "conversation": OWN, "text": "how are things?" }))).unwrap_err();
        assert_eq!(no, format!("{words}no message goes to another conversation{tail}"));
        assert_eq!((w2.queue_len(), mgr.get(OWN).unwrap().queue_len()), (0, 0), "nothing queued");
        // the worker at work ends its turn as it would (with nothing left to do it is stopped then, as always: bots.rs
        // `turn_ended`)
        end_turn(&rt, &w2);
        assert!(sent(&w2).len() == 1 && !matches!(w2.status(), Status::Working | Status::Waiting), "{:?}", w2.status());
        // the sleep: not by the schedule (agentd's status says so to the service), nor by the owner's word
        assert_eq!(crate::botsleep::status(&c, ID, now_ms()).unwrap()["budget_left"], false);
        let dream: crate::botsleep::Dreamer = Arc::new(|_| Box::pin(async { Err::<crate::botsleep::Answer, String>("the model is not called".into()) }));
        let no = rt.block_on(crate::botsleep::run_with(&c, ID, &json!({ "reason": "owner" }), now_ms(), dream)).unwrap_err();
        assert_eq!(no.1, "the platform's spending limit is used up — the bot's sleep does not start while it holds");
        // lifted: they go
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        let m = rt.block_on(bots::call(&c, CHAT, "message_worker", &json!({ "worker": W2, "text": "and the integration ones as well" }))).unwrap();
        assert_eq!(m["worker"].as_str(), Some(W2), "{m}");
        eventually("the message reaches the worker", || sent(&w2).len() == 2);
        assert_eq!(crate::botsleep::status(&c, ID, now_ms()).unwrap()["budget_left"], true);
        down(&rt, &[&w2, &chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The stop lifted (the verdict written without it): what waited moves at once — the chat at rest hands its queue over,
    /// a conversation without a process is started for its event — in its order; a worker whose queue the stop held goes on at
    /// the next tick of the clock (what was queued in a hold is due: botlimit.rs); the marker goes; the feed and the diary say
    /// so. A wake queued under the stop says the limit held it.
    #[test]
    fn lifting_the_stop_moves_what_waited() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        let second = mgr.get(SECOND).unwrap();
        second.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        // a wait of the chat whose time comes under the stop: its wake goes into the queue and waits there, and says so
        let set = bots::load(&root, ID).settings;
        let look = |now| Look { mgr: &mgr, uh: &root, set: &set, now };
        crate::botwaits::set_wait(&look(now_ms()), CHAT, &json!({ "minutes": 1 })).unwrap();
        rt.block_on(crate::botwaits::tick(&mgr, &none(), now_ms() + 2 * 60_000));
        assert_eq!(qids(&chat), ["ev", "wait"]);
        let wake = chat.info().queued[1]["content"][0]["text"].as_str().unwrap().to_string();
        assert!(wake.contains("the platform's daily spending limit held it when it was due: the wake waited in your queue until the limit let go.\n"), "{wake}");
        // a worker at rest with the bot's message in its queue, queued under the stop: it waits, due when the stop lets go
        let w1 = up(&rt, &mgr, &root, W1);
        w1.queue_push_as(text("Message from the bot \"Pilot\":\n\nadd a section about the installation"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }));
        rt.block_on(async { w1.drain_queue() });
        assert_eq!(chain(&w1)["due"], json!(true));
        // the clock under the stop moves nothing
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        pause();
        assert!(sent(&chat).is_empty() && !second.alive() && sent(&w1).is_empty(), "nothing moves while the stop holds");
        // lifted: the chat at rest hands over, the second conversation is started for its event
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        assert_eq!(held(&chat), None);
        eventually("the chat's event goes", || sent(&chat).len() == 1);
        assert!(sent(&chat)[0].contains("worker"), "{:?}", sent(&chat));
        eventually("the second conversation is started for its event", || second.alive() && sent(&second).len() == 1);
        assert_eq!(marker(&root), Value::Null, "the marker goes");
        assert_eq!((said(&chat, false), notes(&chat).into_iter().find(|n| n["host_limit"] == false).unwrap()["message"].as_str().map(str::to_string)), (1, Some(OVER.to_string())));
        eventually("the diary says so", || diary_kinds(&root).contains(&"host_limit_over".to_string()));
        // in its order: the wake after the event's turn
        end_turn(&rt, &chat);
        eventually("the wake goes", || sent(&chat).len() == 2);
        assert!(sent(&chat)[1].contains("event: wait_over"), "{:?}", sent(&chat));
        // the worker: at the next tick, as at the reset of a limit
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the worker takes the bot's message", || sent(&w1).len() == 1);
        assert!(sent(&w1)[0].starts_with("Message from the bot \"Pilot\""), "{:?}", sent(&w1));
        // the clock after: nothing said again
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert_eq!((said(&chat, true), said(&chat, false)), (1, 1));
        down(&rt, &[&chat, &second, &w1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A stop the service has not written again for a day holds nothing (the core's day slides, and the service may be gone):
    /// the clock sees it, the feed and the diary say why it lets go, and what waited moves — once.
    #[test]
    fn a_stop_a_day_old_holds_nothing() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        pause();
        assert!(sent(&chat).is_empty());
        // a day on, nothing written since: here the file says it — its moment a day back — and memory has not looked yet
        let mut v = base();
        v["host_limit"] = stop(at - VERDICT_TTL_MS);
        settings(&root, v);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert_eq!(held(&chat), None);
        eventually("the event goes", || sent(&chat).len() == 1);
        let over = notes(&chat).into_iter().find(|n| n["host_limit"] == false).unwrap();
        assert_eq!((over["stale"].as_bool(), over["message"].as_str()), (Some(true), Some("The stop of the platform's spending limit is more than a day old, and the service did not confirm it: the bot starts turns by itself again — what waited in the queue goes.")));
        assert_eq!(marker(&root), Value::Null);
        eventually("the diary says why", || crate::botmem::day_recs(&home(&root), &bots::local_date(now_ms())).iter().any(|r| r.kind.as_deref() == Some("host_limit_over") && r.text.contains("a day old")));
        // the next ticks say nothing more
        end_turn(&rt, &chat);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert_eq!((said(&chat, true), said(&chat, false)), (1, 1));
        // the edge of the day: held a moment before it, not at it
        let v = Verdict { stop: true, reason: None, at: 1_000 };
        assert!(stops(&v, 1_000 + VERDICT_TTL_MS - 1) && !stops(&v, 1_000 + VERDICT_TTL_MS) && !stops(&Verdict { stop: false, ..v.clone() }, 1_000));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The stop outlives a restart of the adapter: the settings have it, and after the restart nothing of the bot's starts a
    /// turn — and the feed does not say it again (the marker says it was said). Lifted while the adapter was down (the settings
    /// written without it), the first tick of the clock says so and moves what waited.
    #[test]
    fn the_stop_outlives_a_restart_of_the_adapter_and_is_said_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        down(&rt, &[&chat]);
        settled(&root, CHAT);
        // the restart: nothing in memory
        let mgr = opened_anew(&root);
        let chat = mgr.get(CHAT).unwrap();
        assert_eq!(held(&chat).map(|h| h.reason), Some(Reason::HostLimit), "read from the settings");
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        pause();
        assert!(!chat.alive() && sent(&chat).is_empty(), "nothing started");
        assert_eq!(qids(&chat), ["ev", "ev"]);
        assert_eq!(said(&chat, true), 1, "not said again after the restart");
        // lifted while the adapter was down
        let mut v = base();
        v["host_limit"] = lifted(now_ms());
        settings(&root, v);
        let mgr = opened_anew(&root);
        let chat = mgr.get(CHAT).unwrap();
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        assert_eq!(held(&chat), None);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the chat is started for what waited", || chat.alive() && sent(&chat).len() == 1);
        assert_eq!((marker(&root), said(&chat, false)), (Value::Null, 1));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation that stood in the line for a slot when the stop came, nothing of whose queue would go with a slot now,
    /// leaves the line: its record says the stop, not the slot. Lifted, it goes once the chat's turn has given the slot back.
    #[test]
    fn a_conversation_in_the_line_says_the_stop_that_holds_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        written(&rt, &root, json!({ "max_threads": 1 }));
        let chat = up(&rt, &mgr, &root, CHAT);
        let second = up(&rt, &mgr, &root, SECOND);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        assert_eq!(record(&second)["waits_for"].as_str(), Some("slot"), "in the line: the one slot is the chat's");
        written(&rt, &root, json!({ "max_threads": 1, "host_limit": stop(now_ms()) }));
        assert_eq!((record(&second)["waits_for"].as_str(), crate::botlimit::stuck(&second), second.bot_waits()), (Some("host_limit"), true, false), "out of the line, held by the stop");
        // lifted: it goes once the chat's turn has given the slot back
        written(&rt, &root, json!({ "max_threads": 1, "host_limit": lifted(now_ms()) }));
        end_turn(&rt, &chat);
        eventually("its event goes", || sent(&second).len() == 1);
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The stop with the owner's pause and with the limit of an account: the pause's word while both hold — lifted, the stop
    /// holds what the pause held; the limit cuts a turn of the owner's word — the record says the stop, and when the limit lets
    /// go; at the reset the continuation waits for the stop, due; the stop lifted, the request the limit cut goes again, then
    /// what waited.
    #[test]
    fn the_stop_with_the_owners_pause_and_the_limit_of_the_account() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, json!({ "paused": { "by": "owner", "at": at }, "host_limit": stop(at) }));
        assert_eq!((held(&chat).map(|h| h.reason), record(&chat)["waits_for"].as_str()), (Some(Reason::Paused), Some("pause")));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        assert_eq!((held(&chat).map(|h| h.reason), record(&chat)["waits_for"].as_str()), (Some(Reason::HostLimit), Some("host_limit")));
        pause();
        assert!(sent(&chat).is_empty(), "the pause lifted, the stop holds what it held");
        // the owner's word goes; the limit of its account cuts its turn
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(sent(&chat), ["put the report together"]);
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &chat, resets);
        let r = record(&chat);
        assert_eq!((r["waits_for"].as_str(), r["limit_until"].as_u64()), (Some("host_limit"), Some(resets * 1000)), "{r}");
        assert_eq!(qids(&chat), ["retry", "ev"]);
        // the reset: the clock takes the mark off — and the continuation waits for the stop, due
        rt.block_on(crate::botlimit::tick(&mgr, &none(), resets * 1000 + 1));
        pause();
        assert!(chat.meta.lock().unwrap().limit_hit.is_none());
        assert_eq!((sent(&chat).len(), qids(&chat), chain(&chat)["due"].clone()), (1, vec!["retry".to_string(), "ev".to_string()], json!(true)));
        // the stop lifted: the request the limit cut goes again, then the event
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        eventually("the request goes again", || sent(&chat).len() == 2);
        assert_eq!(sent(&chat)[1], "put the report together");
        end_turn(&rt, &chat);
        eventually("the event", || sent(&chat).len() == 3);
        assert!(sent(&chat)[2].contains("worker"), "{:?}", sent(&chat));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The first write of the settings after the adapter's start, bringing a stop put while the workspace stood, holds from its
    /// first moment: the bot's own moves waited for the settings, the clock had read them without a verdict, and the write ends
    /// that wait — the stop is kept before the pause's module lets what waited go: the worker's event waits for the stop, which
    /// the feed says once.
    #[test]
    fn the_first_write_after_the_start_holds_by_the_stop_it_brings() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        crate::botpause::starting(&root, now_ms());
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert_eq!(of_bot(&root, ID), None, "the clock read the settings as they were: no verdict");
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        pause();
        assert_eq!((sent(&chat).len(), record(&chat)["waits_for"].as_str()), (0, Some("settings")));
        // the service's first write after the subscription: the stop that came while the workspace stood
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        pause();
        assert!(sent(&chat).is_empty(), "the event waits for the stop: {:?}", sent(&chat));
        assert_eq!((record(&chat)["waits_for"].as_str(), held(&chat).map(|h| h.reason), said(&chat, true)), (Some("host_limit"), Some(Reason::HostLimit), 1));
        // lifted: it goes
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        eventually("the event goes once the stop is lifted", || sent(&chat).len() == 1);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and so does one write that lifts the owner's pause and brings a stop (R1b: the pause lifted and the stop put while the
    /// workspace stood, both written at the subscription; or a verdict's write that did not go, made good by the next): what the
    /// pause held waits for the stop.
    #[test]
    fn a_write_that_lifts_the_pause_and_brings_a_stop_holds_by_the_stop() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, json!({ "paused": { "by": "owner", "at": now_ms() } }));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        pause();
        assert_eq!((sent(&chat).len(), record(&chat)["waits_for"].as_str()), (0, Some("pause")));
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        pause();
        assert!(sent(&chat).is_empty(), "the event waits for the stop: {:?}", sent(&chat));
        assert_eq!((record(&chat)["waits_for"].as_str(), held(&chat).map(|h| h.reason)), (Some("host_limit"), Some(Reason::HostLimit)));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and its mirror (R1c): one write puts the owner's pause and lifts the stop (the owner paused the bot while the stop held,
    /// and the look that lifts it waited for the bot's lock the pause route held — the pause route's write carries both). The
    /// lifting of the stop moves nothing past the new pause: both memories are read before either moves anything.
    #[test]
    fn a_write_that_puts_a_pause_and_lifts_the_stop_holds_by_the_pause() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        pause();
        assert!(sent(&chat).is_empty());
        written(&rt, &root, json!({ "paused": { "by": "owner", "at": now_ms() }, "host_limit": lifted(now_ms()) }));
        pause();
        assert!(sent(&chat).is_empty(), "the new pause holds the event: {:?}", sent(&chat));
        assert_eq!(held(&chat).map(|h| h.reason), Some(Reason::Paused));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker the bot starts across the stop does not run: its start looked at the stop before it came and waits for the lock of
    /// the starts (held here, as a checkout of a copy or another start holds it); the stop comes; the start, let go, looks at it
    /// again under that lock — refused in the words of the stop: no worker, no task anywhere.
    #[test]
    fn a_worker_started_across_the_stop_does_not_run() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let before = bots::bot_workers(&mgr, ID).len();
        let starts = bots::START.get_or_init(|| tokio::sync::Mutex::new(()));
        let held_up = rt.block_on(starts.lock());
        let call = { let c = c.clone(); rt.spawn(async move { bots::call(&c, CHAT, "start_worker", &json!({ "title": "deploy", "task": "roll the release out to prod" })).await }) };
        // the start has looked at the stop (there is none yet) and waits for the lock of the starts
        std::thread::sleep(std::time::Duration::from_millis(500));
        let at = now_ms();
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        drop(held_up);
        let no = rt.block_on(call).unwrap().unwrap_err();
        assert_eq!(no, format!("The platform's daily spending limit of this workspace is used up (the host said so at {}): no new worker starts while it holds. It lets go by itself as the spending of the last 24 hours slides back under it, or when the owner raises it: do not try again meanwhile, and do not poll — tell the owner what you would do it for.", stamp(at)));
        assert_eq!(bots::bot_workers(&mgr, ID).len(), before, "no worker");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and a worker the stop finds started, its task not handed yet: it stops, and its task waits in its queue as the bot's word,
    /// due — the bot hears so in the words of the stop; once the stop lets go, the clock starts it and the task goes. The start of
    /// its process takes its time here (the stand-in's), and the stop comes meanwhile.
    #[test]
    fn a_worker_the_stop_finds_before_its_task_stops_with_the_task_in_its_queue() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        mgr.set_stand_in(Some(("cat >/dev/null", 600)));
        let before = bots::bot_workers(&mgr, ID).len();
        let records = || std::fs::read_dir(root.join(".cloudos/agentd/sessions")).unwrap().count();
        let had = records();
        let call = { let c = c.clone(); rt.spawn(async move { bots::call(&c, CHAT, "start_worker", &json!({ "title": "deploy", "task": "roll the release out to prod" })).await }) };
        // the start has looked at the stop under the lock of the starts (there is none yet): its record is there, its process is
        // starting
        eventually("the worker's process is starting", || records() > had);
        let at = now_ms();
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        let no = rt.block_on(call).unwrap().unwrap_err();
        let w = bots::bot_workers(&mgr, ID).into_iter().find(|w| w.id() != W1 && w.id() != W2).unwrap_or_else(|| panic!("no worker: {no}"));
        assert_eq!(bots::bot_workers(&mgr, ID).len(), before + 1);
        assert_eq!(no, format!("The platform's daily spending limit of this workspace is used up (the host said so at {}) while worker {} was starting: it is stopped, and its task waits in its queue — it goes on with it by itself once the limit lets go. It lets go by itself as the spending of the last 24 hours slides back under it, or when the owner raises it: do not start another worker for it, and do not poll.", stamp(at), &w.id()[..8]));
        assert!(rt.block_on(w.wait_exit(std::time::Duration::from_secs(7))), "stopped");
        assert_eq!((w.queue_len(), w.info().queued[0]["from_bot"]["id"].as_str(), sent(&w).len(), chain(&w)["due"].clone()), (1, Some(ID), 0, json!(true)), "the task waits, as the bot's word, due");
        // the stop lets go: at the next tick the worker goes on with its task
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the task goes", || w.alive() && sent(&w).len() == 1);
        assert!(sent(&w)[0].starts_with("Task from the bot \"Pilot\""), "{:?}", sent(&w));
        down(&rt, &[&w, &chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The limit of the account cuts a turn while the stop holds: the feed promises no time — the continuation waits for the stop
    /// too —, and at the reset nothing goes on.
    #[test]
    fn a_cut_under_the_stop_promises_no_time() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &chat, resets);
        let line = notes(&chat).into_iter().find(|n| n["waits_for"] == "limit").unwrap();
        assert_eq!((line["message"].as_str(), line["held"].as_str(), line["until"].as_u64()), (Some("The usage limit of the sign-in is used up (five_hour): I will go on once the spending limit lets go — I will repeat the request that was cut off. What comes until then waits in the queue."), Some("host_limit"), Some(resets * 1000)), "{line}");
        assert_eq!(record(&chat)["waits_for"].as_str(), Some("host_limit"));
        // the reset: nothing goes on
        rt.block_on(crate::botlimit::tick(&mgr, &none(), resets * 1000 + 1));
        rt.block_on(async { crate::bots::look_at_queues(&mgr.all()) });
        pause();
        assert_eq!(sent(&chat).len(), 1, "nothing went on at the reset");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner lifts the pause while the stop holds: the feed and the diary say the stop still holds, in the words of its line —
    /// not that the bot goes on (the executor's "Noticed" 3) —, and nothing goes.
    #[test]
    fn the_pause_lifted_under_the_stop_says_the_stop_holds() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, json!({ "paused": { "by": "owner", "at": at }, "host_limit": stop(at) }));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        written(&rt, &root, json!({ "host_limit": stop(at) }));
        let lifted = notes(&chat).into_iter().find(|n| n["paused"] == false).unwrap();
        assert_eq!(lifted["message"].as_str(), Some("The pause is lifted, but the platform's spending limit (the daily limit of this workspace) holds: the bot starts no turn by itself until it lets go."));
        // the note says which pause was lifted, and what still holds the bot
        assert_eq!((lifted["by"].as_str(), lifted["held"].as_str()), (Some("owner"), Some("host_limit")));
        eventually("the diary says so", || crate::botmem::day_recs(&home(&root), &bots::local_date(now_ms())).iter().any(|r| r.kind.as_deref() == Some("unpaused") && r.text.contains("the platform's spending limit still holds the bot")));
        pause();
        assert!(sent(&chat).is_empty(), "nothing goes: the stop holds it");
        assert_eq!(held(&chat).map(|h| h.reason), Some(Reason::HostLimit));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Under the stop the owner's word does not overtake a continuation after a limit that stands before it in the queue: the
    /// owner's next word waited behind the request the limit cut; the stop comes, the limit resets — neither goes, the owner's
    /// words keep their order; a word the owner writes now waits behind them too (`{queued, waits_for: "host_limit"}`). The stop
    /// lifted, they go in their order.
    #[test]
    fn under_the_stop_the_owners_word_does_not_overtake_the_cut_one() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &chat, resets);
        let q = rt.block_on(chat.prompt_as(text("and add the charts"), Value::Null)).unwrap();
        assert_eq!(q["waits_for"].as_str(), Some("limit"), "{q}");
        assert_eq!(qids(&chat), ["retry", "owner"]);
        // the stop; then the reset of the limit: nothing goes
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        rt.block_on(crate::botlimit::tick(&mgr, &none(), resets * 1000 + 1));
        rt.block_on(async { crate::bots::look_at_queues(&mgr.all()) });
        pause();
        assert_eq!((sent(&chat), qids(&chat)), (vec!["put the report together".to_string()], vec!["retry".to_string(), "owner".to_string()]));
        assert!(crate::botlimit::stuck(&chat) && !crate::botlimit::queue_moves(&chat));
        // the owner's word now waits behind them
        let q = rt.block_on(chat.prompt_as(text("and the table"), Value::Null)).unwrap();
        assert_eq!(q["waits_for"].as_str(), Some("host_limit"), "{q}");
        assert_eq!(qids(&chat), ["retry", "owner", "owner"]);
        // lifted: in their order
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        eventually("the cut request goes again", || sent(&chat).len() == 2);
        end_turn(&rt, &chat);
        eventually("then the owner's next word", || sent(&chat).len() == 3);
        end_turn(&rt, &chat);
        eventually("then the last", || sent(&chat).len() == 4);
        assert_eq!(sent(&chat), ["put the report together", "put the report together", "and add the charts", "and the table"]);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The bot hears no time that will not be kept while the stop holds: a worker its account's limit cuts under the stop goes on
    /// once both let go — `continues_at` none, the words and the diary say so, and that a message to it is refused meanwhile; the
    /// list of the items names no time of a wake (`next_wake_at`). The stop lifted, the time is the reset's again.
    #[test]
    fn a_worker_at_its_limit_under_the_stop_goes_on_at_no_time() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        // a wait of the chat: its wake is the time the list names, without the stop
        let set = bots::load(&root, ID).settings;
        let wake = crate::botwaits::set_wait(&Look { mgr: &mgr, uh: &root, set: &set, now: now_ms() }, CHAT, &json!({ "minutes": 30 })).unwrap()["until"].as_u64().unwrap();
        assert_eq!(crate::botitems::list_route(&c, ID).unwrap()["next_wake_at"].as_u64(), Some(wake));
        let w1 = up(&rt, &mgr, &root, W1);
        rt.block_on(w1.prompt_as(text("Task from the bot \"Pilot\": docs"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
        written(&rt, &root, json!({ "host_limit": stop(now_ms()) }));
        let heard = bots::sent_of(W1).len();
        let resets = now_ms() / 1000 + 2 * 3600;
        cut(&rt, &w1, resets);
        eventually("the bot hears of the limit", || bots::sent_of(W1).iter().skip(heard).any(|s| matches!(s.what, bots::What::Limit(_))));
        let sig = bots::sent_of(W1).into_iter().skip(heard).find(|s| matches!(s.what, bots::What::Limit(_))).unwrap();
        let bots::What::Limit(l) = &sig.what else { unreachable!() };
        assert_eq!((l.continues_at, l.spend), (None, true));
        let said = bots::event_text(&sig);
        assert!(said.contains("what comes next: the platform's daily spending limit holds your workers too: the worker goes on with what the limit cut once its limit has reset and the spending limit lets go (a move to a free account of the owner's pool repeats no request meanwhile); you hear of that turn when it ends. A message to it is refused meanwhile."), "{said}");
        let (_, kind, line, data) = bots::event_line(&sig.what, "", 0.0, 0.0);
        assert!(kind == "worker_limit" && line.ends_with("; goes on when the spending limit lets go"), "{line}");
        assert_eq!((data["continues_at"].clone(), data["held"].as_str()), (Value::Null, Some("host_limit")));
        let r = rt.block_on(bots::call(&c, CHAT, "read_worker", &json!({ "worker": W1 }))).unwrap();
        assert_eq!((r["limit"]["continues_at"].clone(), r["limit"]["held"].as_str()), (Value::Null, Some("host_limit")), "{r}");
        assert_eq!(crate::botitems::list_route(&c, ID).unwrap()["next_wake_at"], Value::Null);
        // lifted: the times are named again — the wake's, the sooner
        written(&rt, &root, json!({ "host_limit": lifted(now_ms()) }));
        assert!(wake < resets * 1000);
        assert_eq!(crate::botitems::list_route(&c, ID).unwrap()["next_wake_at"].as_u64(), Some(wake));
        let r = rt.block_on(bots::call(&c, CHAT, "read_worker", &json!({ "worker": W1 }))).unwrap();
        assert_eq!((r["limit"]["continues_at"].as_u64(), r["limit"].get("held")), (Some(resets * 1000), None), "{r}");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A stop of the platform's limit (the total of all the workspaces): the feed says "the platform’s daily spending limit", the
    /// bot hears of the owner's limit for the whole platform, the panel names it — nothing of what is left anywhere; a file of a
    /// service of before (`total`, `left`) reads the same.
    #[test]
    fn a_stop_of_the_platforms_limit_is_said_so() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, json!({ "host_limit": { "stop": true, "reason": "total", "left": 0.0, "at": at } }));
        let put = notes(&chat).into_iter().find(|n| n["host_limit"] == true).unwrap();
        assert_eq!((put["message"].as_str().map(|m| m.starts_with("The platform's spending limit is used up (the platform's daily spending limit): the bot starts no turn by itself")), put["reason"].as_str()), (Some(true), Some("platform")), "{put}");
        let no = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "docs", "task": "write the docs" }))).unwrap_err();
        assert!(no.starts_with(&format!("The platform's daily spending limit — the owner's limit for the whole platform — is used up (the host said so at {})", stamp(at))), "{no}");
        assert_eq!(crate::botmem::context(&c, ID).unwrap()["now"]["host_limit"], json!({ "stop": true, "reason": "platform", "at": at, "holds": true }));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A stop that holds by another limit now — the owner raised the workspace's own, and the platform's holds: the feed and the
    /// diary say "now holds by …" once, the panel and the bot's words follow, the marker keeps it; after a restart of the adapter
    /// it is not said again; one that changed while the adapter was down is said by its first look.
    #[test]
    fn a_stop_that_holds_by_another_limit_now_says_so_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        let (at1, at2) = (now_ms(), now_ms() + 1);
        let platform = |at: u64| json!({ "stop": true, "reason": "platform", "at": at });
        written(&rt, &root, json!({ "host_limit": stop(at1) }));
        written(&rt, &root, json!({ "host_limit": platform(at2) }));
        let changes = || notes(&chat).into_iter().filter(|n| n.get("reason_was").is_some()).collect::<Vec<Value>>();
        let ch = changes();
        assert_eq!(ch.len(), 1);
        assert_eq!((ch[0]["message"].as_str(), ch[0]["reason"].as_str(), ch[0]["reason_was"].as_str(), ch[0]["host_limit"].as_bool()), (Some("The platform's spending limit now holds by the platform's daily spending limit: the bot still starts no turn by itself. The limit lets go by itself when the spending of the last 24 hours drops below it — or raise it in “Models”."), Some("platform"), Some("workspace"), Some(true)));
        eventually("the diary says so", || crate::botmem::day_recs(&home(&root), &bots::local_date(now_ms())).iter().filter(|r| r.kind.as_deref() == Some("host_limit")).count() == 2);
        assert_eq!((marker(&root)["reason"].as_str(), crate::botmem::context(&c, ID).unwrap()["now"]["host_limit"]["reason"].as_str()), (Some("platform"), Some("platform")));
        let no = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "docs", "task": "write the docs" }))).unwrap_err();
        assert!(no.contains("the owner's limit for the whole platform"), "{no}");
        // the same stop again, the clock: nothing more
        written(&rt, &root, json!({ "host_limit": platform(at2) }));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert_eq!((changes().len(), said(&chat, true)), (1, 2));
        // a restart: not said again
        down(&rt, &[&chat]);
        settled(&root, CHAT);
        let mgr = opened_anew(&root);
        let chat = mgr.get(CHAT).unwrap();
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        assert_eq!(changes().len(), 1, "not said again after the restart");
        // changed back while the adapter was down: its first look says it
        let mut v = base();
        v["host_limit"] = stop(at2 + 1);
        settings(&root, v);
        let mgr = opened_anew(&root);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        let ch = changes();
        assert_eq!((ch.len(), ch.last().unwrap()["reason"].as_str(), ch.last().unwrap()["reason_was"].as_str()), (2, Some("workspace"), Some("platform")));
        assert_eq!(said(&chat, false), 0, "still held");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The lines of the diary the stop leaves are the platform's bookkeeping of the bot: the sleep does not take them (the
    /// rollback N1 of `NOISE` was not caught).
    #[test]
    fn the_sleep_does_not_take_the_lines_of_the_stop() {
        let root = tmp();
        let _mgr = workspace(&root);
        let set = bots::load(&root, ID).settings;
        let h = set.home.clone().unwrap();
        let now = now_ms();
        for kind in ["host_limit", "host_limit_over"] { botmem::diary(&root, &h, &set.memory, Whence::System, Some(kind), None, json!({}), "the platform's daily spending limit is used up: the bot starts no turn by itself until it lets go", now).unwrap(); }
        botmem::diary(&root, &h, &set.memory, Whence::Owner, None, None, Value::Null, "the owner said", now + 1).unwrap();
        let lines = crate::botsleep::input_lines(&bots::checked_home(&root, &h).unwrap(), 0);
        assert_eq!(lines.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["the owner said"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's word to a bot both the owner's pause and the stop hold: its note says both (botitems.rs `note_of`).
    #[test]
    fn the_owners_word_under_the_pause_and_the_stop_hears_of_both() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let at = now_ms();
        written(&rt, &root, json!({ "paused": { "by": "owner", "at": at }, "host_limit": stop(at) }));
        rt.block_on(chat.prompt_as(text("how are things?"), Value::Null)).unwrap();
        let note = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap()["note"].as_str().unwrap_or("").to_string();
        assert!(note.contains("the owner paused you") && note.contains(&format!("the platform's daily spending limit of this workspace is used up (the host said so at {})", stamp(at))), "{note}");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `host_limit` of the settings as the adapter reads it — leniently: what does not read is no verdict; a reason it does not
    /// know is none of its words; a file without it (a service of before) has none. A marker of another bot says nothing was
    /// said. The health says the adapter holds by it.
    #[tokio::test]
    async fn the_field_of_the_settings_and_the_health() {
        let v = |x: Value| of_settings(&x);
        assert_eq!(v(Value::Null), None);
        assert_eq!(v(json!({ "stop": true, "reason": "platform", "at": 7 })), Some(Verdict { stop: true, reason: Some("platform"), at: 7 }));
        assert_eq!(v(json!({ "stop": false, "at": 7, "later": { "x": 1 } })), Some(Verdict { stop: false, reason: None, at: 7 }));
        assert_eq!(v(json!({ "stop": true, "reason": "TOTAL", "left": -1, "at": 7 })), Some(Verdict { stop: true, reason: None, at: 7 }));
        assert_eq!(v(json!({ "stop": true, "reason": "none", "at": 7 })), Some(Verdict { stop: true, reason: Some("none"), at: 7 }));
        // a file of a service of before: its `total` is the platform's, its `left` passed over
        assert_eq!(v(json!({ "stop": true, "reason": "total", "left": 0.5, "at": 7 })), Some(Verdict { stop: true, reason: Some("platform"), at: 7 }));
        for odd in [json!(true), json!("stop"), json!([]), json!({ "stop": "yes", "at": 7 }), json!({ "stop": true }), json!({ "stop": true, "at": -1 }), json!({ "stop": true, "at": 1u64 << 53 }), json!({ "at": 7 })] { assert_eq!(v(odd.clone()), None, "{odd}"); }
        let root = tmp();
        let mgr = workspace(&root);
        assert_eq!(bots::load(&root, ID).settings.host_limit, None, "a file of before has none");
        settings(&root, json!({ "host_limit": stop(5) }));
        assert_eq!(bots::load(&root, ID).settings.host_limit, Some(Verdict { stop: true, reason: Some("workspace"), at: 5 }));
        // a marker of another bot (a bot made again under the name of one deleted): nothing was said of this one's stop
        std::fs::write(home(&root).join(FILE), json!({ "v": 1, "bot": OWL, "at": 1 }).to_string()).unwrap();
        assert!(marker_of(&home(&root), ID).is_none() && marker_of(&home(&root), "{").is_none());
        let st = Arc::new(crate::AppState { ptys: Default::default(), sessions: mgr.clone(), token: None, started: std::time::Instant::now(), engines_cache: Default::default(), engines_flight: Default::default(), browser: Default::default(), mcp_bridges: crate::mcpbridge::hub() });
        let axum::Json(health) = crate::health(axum::extract::State(st), axum::http::HeaderMap::new()).await;
        assert_eq!(health["bot_host_limit"].as_u64(), Some(1));
        let _ = std::fs::remove_dir_all(&root);
    }
}
