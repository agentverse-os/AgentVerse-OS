//! A wait that holds no turn, and the budget of a conversation without the owner's word.
//!
//! **The wait.** The bot says what will wake it — a time, the events of workers it names, or both — with its tool `wait`,
//! and ends its turn: the conversation is at rest, and its process may be stopped (the rule of rest, bots.rs `to_sleep`:
//! a wait whose time is further than the bot's window of rest stops it at once). What ends a wait:
//! - its time — a wake: the system's event `wait_over` into the conversation's queue, under a permanent id;
//! - an event of a worker it names, queued in its conversation (bots.rs `deliver`) — no wake of its own: the event is it;
//! - none of the workers it names at work for a minute — their event was lost (a restart of agentd): a wake;
//! - the end of a turn of a conversation of the workspace it names — one the bot sees, at work when the wait was set; the clock finds it by the count of
//!   the turns' ends of that conversation (`Session::turn_ends`), or after a restart of agentd by its state — a wake that says which conversation and how
//!   the turn ended (`Over`), not what was said there; the conversation gone, or no longer shown to the bot — a wake that says so;
//! - a new wait of the conversation (one wait a conversation), the close of its item, the end of its conversation (the
//!   owner closed it) for a wait without an item, the deletion of the bot — no wake.
//! A wait on an item is the item's, as the item is the bot's (botitems.rs `rehome`): when its conversation is no living one
//! of the bot any more, the wait moves with its item to the conversation the item moves to (`Moved`) and wakes that one —
//! in its time; at once when every worker it named reports to the conversation it was set in (`moved`: their events do not
//! come where it is now). The day budget used up at the moment of a wake holds it until the local midnight (`held:
//! "day_budget"`).
//!
//! In the bot's home: `items/waits.json` — `{v: 1, seq, waits: [{id, chat, item?, created_at, due_at, workers, note,
//! held?, retry_at?, held_at?, held_reason?, epoch, moved?}]}`, replaced whole at every change, under `botmem::LOCK` with the store of the items. The id of
//! a wait is never given twice, whatever became of either file: it is taken from the store's counter of its events
//! (`eseq`, items.json — raised by `events.jsonl` when the store is born anew), past the file's own `seq` and every id it
//! holds, and both counters keep it; a wait on an item has the id of its event `wait_set`. Its wake goes into the queue
//! under `wait:<epoch>:<id>` — the epoch of the store when the wait was set: a store born anew does not make an id of
//! before look new to the ring of the ids the queue has taken (session.rs `queue_push_keyed`). A wake is owed until the
//! engine of a living conversation of the bot has it: the wait leaves its file at the hand-over (`taken`), or when the
//! queue says its engine has had it (agentd went in between; a wake given up counts so) — the clock looks at a wait whose
//! wake is due and not in the queue, and queues it again under the same id. A wake in the queue of a conversation that is
//! no living one of the bot any more goes to no engine there (bots.rs `astray`): it leaves that queue, and its wait goes
//! where its item is. A file that is there and does not read is never written over: the tool refuses in words.
//!
//! The item of a wait waits (`waiting`) and carries the wait (`wait: {id, since, until, workers, note?, held?}`) — unless
//! a question to the owner is open on it: an open question says `needs_owner`, a wait does not take it off, nor does a
//! question take off the wait. The owner's answer brings an item that still waits back to `waiting`, the end of a wait
//! one whose question is open stays `needs_owner` (botitems.rs `answer_route`, `end_on_item`).
//!
//! The adapter's clock goes by what it keeps in memory of the waits (`INDEX`), read from the files once and kept with
//! every write: a tick with nothing due reads nothing (bots.rs `tick`). The record of a conversation with a wait says
//! when it is woken (`wait_until`, session.rs `Info`), the list of the items when the bot is woken next (`next_wake_at`).
//!
//! **The budget of a conversation** (`budget_thread_usd` of the settings; 0 or none — no limit): what a conversation of
//! the bot spends without the owner's word — its turns since the owner's last message to it (an answer to a question, by
//! an option too, is one), but the turn that message began or came into. Counted from the journal of the conversation
//! (`spent_of`): read back to the owner's last message once, then the lines that come — it is what was, after a restart
//! of agentd too. A turn its engine named no price for is counted by its estimate, as the day budget counts it. Reached,
//! the bot's events — the workers', the wakes, another bot's messages — wait in the queue, and the owner's message goes
//! past them (`next_of`); the record says `waits_for: "budget"`, the feed says so once, with the sum, and so does a line
//! of the diary (`budget_reached {scope: "thread"}`, within the day's share of the lines of the items). The owner's next
//! message to the conversation is its word: the count starts again.
use crate::botitems::{self, Done, Look, Status, Store};
use crate::botmem::{self, Whence};
use crate::bots::{self, defuse, one_line, Ctx, Settings, TuiCheck};
use crate::journal::Kind;
use crate::session::{fmt_ts, marks_of, now_ms, Manager, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// `minutes` of a wait: at most a week — what comes later is a task of the host.
pub const MINUTES_MAX: u64 = 10_080;
/// A wait for workers alone ends after so many minutes at the latest: nothing waits without a time.
pub const WORKERS_MINUTES: u64 = 1_440;
/// None of the workers a wait names at work so long (s): their event was lost — the wait is over.
pub const IDLE_SECS: u64 = 60;
/// What a wait is for: one line.
pub const NOTE_MAX: usize = 200;
/// At most so many workers a wait names.
pub const WORKERS_MAX: usize = 16;
/// A wake so much past its time (s) says so: the workspace, or agentd, stood meanwhile.
pub const LATE_SECS: u64 = 300;
/// The kind of the system's event of a wake (`bot_event.type`).
pub const WAKE_EVENT: &str = "wait_over";
/// At most so many conversations of the workspace a wait names.
pub const CONVERSATIONS_MAX: usize = 4;
const WAITS: &str = "waits.json";
const WAITS_MAX: u64 = 1024 * 1024;
/// At most so many waits of a bot are read from its file (the newest): a wait is on an open item (at most
/// `botitems::OPEN_MAX` of them) or is the own wait of a living conversation without an item (the chat and the threads the
/// adapter reads, `bots::THREADS_READ_MAX`).
pub const WAITS_KEPT: usize = botitems::OPEN_MAX + 1 + bots::THREADS_READ_MAX;
/// At most so many wakes of one bot go into queues at one tick; the others go at the next ticks.
pub const WAKES_TICK: usize = 4;
/// The numbers of the file are at most this (what the host takes as a number, and far past any time or count).
const NUMBER_MAX: u64 = 1 << 53;
/// The journal of a conversation is read back so far, at most, for the count of its turns without the owner's word.
const COUNT_SCAN: usize = 4000;
const EVENT_HEAD: &str = "<<<agentverse event (from the system, not from the owner)";
/// What the bot is told once it has set a wait.
const WAITED: &str = "The wait is set: end your turn now. You are woken by a message of the system (event wait_over) when its time is up, or by the event of a worker you named. The owner's messages and other events come meanwhile as always, and the wait stays until it ends. Do not wait with a sleep command, and do not poll.";
const NOTHING: &str = "Nothing to wait for: give minutes (1 to 10080) — when to wake you —, workers — the ids of the workers this conversation started that are at work, or [\"mine\"] for all of them —, conversations — the conversations of the workspace you see that are not a bot's, whose turn's end you wait for —, or more than one of these.";
/// What the bot is told once it has set a wait for conversations.
const WAITED_FOR_CONVERSATIONS: &str = " The end of a turn of a conversation you named wakes you too, with how it ended — not with what was said there: read it then (read_conversation).";

// ---- the file ----

/// A wait as its file keeps it. `due_at` — its time; `retry_at` with `held` — the wake the day budget held waits until
/// then, and `held_at`, `held_reason` say when it was due and why; `epoch` — the store's when the wait was set (its
/// wake's permanent id); `moved` — it moved with its item from the conversation it was set in; what a later adapter keeps
/// is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Wait {
    pub id: u64,
    pub chat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub item: Option<u64>,
    #[serde(default)] pub created_at: u64,
    #[serde(default)] pub due_at: u64,
    #[serde(default)] pub workers: Vec<String>,
    #[serde(default)] pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub held: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub retry_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub held_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub held_reason: Option<String>,
    #[serde(default)] pub epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub moved: Option<Moved>,
    /// The conversations of the workspace whose turn's end it waits for: their ids — each one the bot saw, at work when the
    /// wait was set
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub conversations: Vec<String>,
    /// The end the clock found of a turn of one of them (`turn_over`): kept with the wait, so that a wake the day budget holds
    /// says it all the same
    #[serde(default, skip_serializing_if = "Option::is_none")] pub over: Option<Over>,
    /// The owner waits for what comes of it: it was set in a turn that answers him (botasked.rs)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub asked: bool,
    #[serde(flatten)] pub more: Map<String, Value>,
}

/// The end of a turn of a conversation a wait named: which conversation; how — `done` (it ended well), `error`, `interrupted`
/// (cut short: stopped, its process gone), `gone` (the conversation is there no more, or no longer shown to the bot) —; when
/// the clock found it (ms).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Over {
    pub conversation: String,
    pub how: String,
    #[serde(default)] pub at: u64,
}

/// Where a wait on an item came from, once the item has moved to another conversation of the bot (botitems.rs `rehome`:
/// the owner closed the one it was set in or started the chat anew) — the wait belongs to the
/// item, as the item belongs to the bot: `from` — the conversation it was set in; `at` — when it moved last; `left` — the
/// workers it named that report to that conversation, whose events do not come where it is now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Moved {
    pub from: String,
    #[serde(default)] pub at: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub left: Vec<String>,
}

impl Wait {
    /// Nothing it waited for can come where it is now: it named workers, and every one of them reports to the conversation
    /// it was set in — it wakes at once where it is (`moved`).
    fn stranded(&self) -> bool { self.workers.is_empty() && self.moved.as_ref().is_some_and(|m| !m.left.is_empty()) }
    /// When it wakes: its time — or, while the day budget holds it, the end of that day; one stranded by its move, then.
    fn wake_at(&self) -> u64 {
        if let (Some(_), Some(r)) = (&self.held, self.retry_at) { return r }
        if self.stranded() { return self.due_at.min(self.moved.as_ref().map(|m| m.at).unwrap_or(self.due_at)) }
        self.due_at
    }
    /// The permanent id its wake is queued under.
    pub(crate) fn qid(&self) -> String { format!("wait:{}:{}", if self.epoch.is_empty() { "0" } else { self.epoch.as_str() }, self.id) }
    /// The wait as its item carries it (`Item::wait`); a wake held carries when it goes (`retry_at`: the note of the items
    /// says it — the host's copy has no such field and leaves it out).
    fn mirror(&self) -> Value {
        let mut v = json!({ "id": self.id, "since": self.created_at, "until": self.due_at, "workers": self.workers });
        if !self.conversations.is_empty() { v["conversations"] = json!(self.conversations); }
        if !self.note.is_empty() { v["note"] = json!(self.note); }
        if let Some(h) = &self.held { v["held"] = json!(h); if let Some(r) = self.retry_at { v["retry_at"] = json!(r); } }
        v
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct File {
    #[serde(default = "one")] v: u32,
    #[serde(default)] seq: u64,
    #[serde(default)] waits: Vec<Wait>,
    /// The waits the owner has ended (botpause.rs): what the note of a conversation's next turn tells its bot
    /// (botitems.rs `note_text`) — the newest `ENDED_KEPT`, none older than a week (`MINUTES_MAX`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")] ended: Vec<Ended>,
    #[serde(flatten)] more: Map<String, Value>,
}
fn one() -> u32 { 1 }
impl Default for File { fn default() -> Self { Self { v: 1, seq: 0, waits: Vec::new(), ended: Vec::new(), more: Map::new() } } }

/// A wait the owner has ended: its id, the conversation it was of, when it was ended (ms), its item, what it was for and
/// when it was due.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ended {
    pub id: u64,
    pub chat: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub item: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")] pub note: String,
    #[serde(default)] pub due_at: u64,
}

/// At most so many waits the owner ended are kept for the notes of the conversations.
const ENDED_KEPT: usize = 16;

/// The waits the owner ended in conversation `chat` (`LOCK` held, `home` checked): what its next note tells. A file that does
/// not read tells nothing.
pub(crate) fn ended_by_owner(home: &Path, chat: &str) -> Vec<Ended> { read(home).map(|f| f.ended.into_iter().filter(|e| e.chat == chat).collect()).unwrap_or_default() }

/// The waits of a bot as the disk has them (`LOCK` held, `home` checked); no `items/` — none. A file that does not read is
/// an error, and nothing is written over it.
fn read(home: &Path) -> Result<File, String> {
    let d = home.join("items");
    match std::fs::symlink_metadata(&d) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err("items/ in the bot's home is not a directory — the bot does not touch it".into()),
        Err(_) => return Ok(File::default()),
    }
    let f = match botmem::read_regular(&d.join(WAITS), WAITS_MAX)? {
        Some(t) => serde_json::from_str::<File>(&t).map_err(|e| format!("items/waits.json does not read ({e}): it is left as it is, and the waits are unavailable until the owner has repaired the file or moved it aside"))?,
        None => File::default(),
    };
    if f.v != 1 { return Err(format!("items/waits.json is of version {}, and this adapter keeps version 1: it is left as it is, and the waits are unavailable here", f.v)) }
    let past = |x: u64| x > NUMBER_MAX;
    if past(f.seq) || f.waits.iter().any(|w| past(w.id) || past(w.created_at) || past(w.due_at) || w.retry_at.is_some_and(past) || w.held_at.is_some_and(past) || w.moved.as_ref().is_some_and(|m| past(m.at))) {
        return Err("items/waits.json holds a number past 2^53: it is left as it is, and the waits are unavailable until the owner has repaired the file or moved it aside".into())
    }
    Ok(bounded(f))
}

/// The waits of a file as they are kept (the file is the bot's own: its shell may write it): one a conversation — its own,
/// and one for each conversation whose items moved to it (`Moved::from`) —, one an id, the newest of them; at most
/// `WAITS_KEPT`, the newest; none further than a week (`MINUTES_MAX`) from when it was set. In the order they were set.
fn bounded(mut f: File) -> File {
    for w in &mut f.waits { w.due_at = w.due_at.min(w.created_at.saturating_add(MINUTES_MAX * 60_000)); }
    f.waits.sort_by(|a, b| (b.created_at, b.id).cmp(&(a.created_at, a.id)));
    let (mut places, mut ids) = (HashSet::new(), HashSet::new());
    f.waits.retain(|w| ids.insert(w.id) && places.insert((w.chat.clone(), w.moved.as_ref().map(|m| m.from.clone()))));
    f.waits.truncate(WAITS_KEPT);
    f.waits.reverse();
    f
}

fn write(home: &Path, f: &File) -> Result<(), String> {
    let d = home.join("items");
    if std::fs::symlink_metadata(&d).is_err() { std::fs::create_dir(&d).map_err(|e| format!("items/ cannot be created: {}", e.kind()))?; }
    bots::write_whole(&d.join(WAITS), &serde_json::to_string(f).map_err(|e| format!("items/waits.json cannot be written: {e}"))?)
}

// ---- what the clock goes by: the waits in memory ----

/// A wait as the clock keeps it: `qid` — the permanent id of its wake.
#[derive(Debug, Clone)]
struct Brief { id: u64, chat: String, wake_at: u64, workers: Vec<String>, held: bool, qid: String, conversations: Vec<String>, over: bool }

fn brief(w: &Wait) -> Brief { Brief { id: w.id, chat: w.chat.clone(), wake_at: w.wake_at(), workers: w.workers.clone(), held: w.held.is_some(), qid: w.qid(), conversations: w.conversations.clone(), over: w.over.is_some() } }

/// The waits of the bots of one user's home, by bot: `loaded` — every bot's file has been read (`known`); `written` —
/// the bots whose waits this process has written since (what memory has of them is newer than any read of before).
#[derive(Default)]
struct Home { loaded: bool, bots: HashMap<String, Vec<Brief>>, written: HashSet<String> }
static INDEX: Mutex<Option<HashMap<PathBuf, Home>>> = Mutex::new(None);
/// A wait for workers none of which is at work: since when (ms), by the user's home, the bot and the wait — the ids of
/// the waits are each bot's own (its store's counter), and two bots of a workspace have waits of the same id.
static IDLE: Mutex<Option<HashMap<(PathBuf, String, u64), u64>>> = Mutex::new(None);
/// The count of the turns' ends of a conversation a wait names (`Session::turn_ends`) when this process first knew of it — as
/// the wait was set, or at the first look after agentd started again —, by the user's home, the bot, the wait and the
/// conversation: one past it is the end the wait is for.
static ENDS: Mutex<Option<HashMap<(PathBuf, String, u64, String), u64>>> = Mutex::new(None);

/// The waits of bot `bot` as its file now has them, into memory (called with the file written, `LOCK` held).
fn indexed(uh: &Path, bot: &str, waits: &[Wait]) {
    let mut g = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    let h = g.get_or_insert_with(HashMap::new).entry(uh.to_path_buf()).or_default();
    h.written.insert(bot.to_string());
    if waits.is_empty() { h.bots.remove(bot); } else { h.bots.insert(bot.to_string(), waits.iter().map(brief).collect()); }
}

/// The waits of every bot of the user's home `uh`, read once — each bot's file under `LOCK` —; then memory keeps them. A
/// bot whose waits were written meanwhile keeps what the write left.
fn known(uh: &Path) {
    if INDEX.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|h| h.get(uh)).is_some_and(|h| h.loaded) { return }
    let mut found: HashMap<String, Vec<Brief>> = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(uh.join(".cloudos/bots")) {
        for f in rd.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".json").filter(|i| bots::valid_id(i)) else { continue };
            let l = bots::load(uh, id);
            let Some(h) = l.settings.home.clone().filter(|_| l.problem.is_none()) else { continue };
            let got = { let _one = botmem::LOCK.lock().unwrap_or_else(|e| e.into_inner()); bots::checked_home(uh, &h).and_then(|home| read(&home)) };
            match got {
                Ok(file) if !file.waits.is_empty() => { found.insert(id.to_string(), file.waits.iter().map(brief).collect()); }
                Ok(_) => {}
                Err(e) => tracing::warn!("bot {id}: the waits were not read: {e}"),
            }
        }
    }
    let mut g = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    let h = g.get_or_insert_with(HashMap::new).entry(uh.to_path_buf()).or_default();
    for (bot, ws) in found { if !h.written.contains(&bot) { h.bots.insert(bot, ws); } }
    h.loaded = true;
}

/// The waits of conversation `chat` as memory has them, each with its bot: its own, and the ones that came with their
/// items from a conversation closed (`Moved`).
fn waits_of_chat(uh: &Path, chat: &str) -> Vec<(String, Brief)> {
    let g = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().and_then(|h| h.get(uh)).map(|h| h.bots.iter().flat_map(|(bot, ws)| ws.iter().filter(|w| w.chat == chat).map(|w| (bot.clone(), w.clone()))).collect()).unwrap_or_default()
}

/// When conversation `chat` is woken next (ms) — its earliest wait's time, or the end of the day its wake waits out —, as
/// memory has it, whatever its queue holds (the tests look at memory with it; the record goes by `until_in`). None — no
/// wait, or the waits of its home are not read yet (the clock reads them at its first tick).
#[cfg(test)]
pub(crate) fn until_of(uh: &Path, chat: &str) -> Option<u64> { waits_of_chat(uh, chat).into_iter().map(|(_, w)| w.wake_at).min() }

/// `until_of` for conversation `s`, by the waits whose wakes are not in its queue: the record of the conversation
/// (session.rs `Info::wait_until`), the panel and the rule of rest. A wake that waits in the queue, or that its engine has
/// had, is no wait for a wake any more: the queue says it.
pub(crate) fn until_in(s: &Session) -> Option<u64> {
    waits_of_chat(&s.user_home(), &s.id()).into_iter().filter(|(_, b)| s.queue_holds(&b.qid).is_none()).map(|(_, b)| b.wake_at).min()
}

/// The managers of the workspaces whose clocks tick, by the user's home (`tick`): the end of a wait at the hand-over of
/// its wake (`taken`) has the conversation alone.
static MANAGERS: Mutex<Option<HashMap<PathBuf, std::sync::Weak<Manager>>>> = Mutex::new(None);
fn manager_of(uh: &Path) -> Option<Arc<Manager>> {
    MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(uh)).and_then(|w| w.upgrade()).or_else(bots::adapter_mgr)
}

/// The memory forgets the waits of a bot (its settings are gone: it wakes nothing any more).
fn forget_bot(uh: &Path, bot: &str) {
    if let Some(h) = INDEX.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|h| h.get_mut(uh)) { h.bots.remove(bot); }
}

fn forget_idle(uh: &Path, bot: &str, id: u64) {
    if let Some(m) = IDLE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.remove(&(uh.to_path_buf(), bot.to_string(), id)); }
    if let Some(m) = ENDS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.retain(|k, _| !(k.0 == uh && k.1 == bot && k.2 == id)); }
}

// ---- the item of a wait ----

/// Wait `w` ends on its item `n` (the store under the lock): the item waits no more — back to work, or still waiting for
/// the owner while a question is open on it —, an event `wait_over` and a line of the feed say why (and whose event it
/// was, `worker`). A closed item, and one that carries another wait, are left as they are.
#[allow(clippy::too_many_arguments)]
fn end_on_item(s: &mut Store, done: &mut Done, n: u64, w: &Wait, reason: &str, by: &str, chat: Option<&str>, now: u64, worker: Option<&str>) { end_item(s, done, n, w.id, w.created_at, reason, by, chat, now, worker) }
#[allow(clippy::too_many_arguments)]
fn end_item(s: &mut Store, done: &mut Done, n: u64, id: u64, since: u64, reason: &str, by: &str, chat: Option<&str>, now: u64, worker: Option<&str>) {
    let Some(i) = s.item_mut(n) else { return };
    // (only the item that carries this wait: one that carries another, or none, is not this wait's)
    if !i.status.open() || i.wait.get("id").and_then(|x| x.as_u64()) != Some(id) { return }
    let from = i.status;
    i.wait = Value::Null;
    if i.status == Status::Waiting { i.status = Status::Working; }
    let to = i.status;
    let mut data = json!({ "wait": id, "reason": reason, "waited_ms": now.saturating_sub(since), "from": from, "to": to });
    if let Some(x) = worker { data["worker"] = json!(x); }
    botitems::record(s, done, n, by, chat, "wait_over", data, "", now);
}

/// Every look at a bot's items (botitems.rs `with`, the store under the lock, `home` checked): an open item that carries a
/// wait its file does not have — the owner moved a file that did not read aside, the bot's shell wrote it over, agentd
/// went between the write of the file and the store's — waits for nothing: its wait is over (`lost`), and the item is
/// back at work (or still waits for the owner, with a question open). Nothing is read when no open item carries a wait;
/// a file that does not read tells nothing, and changes nothing.
pub(crate) fn reconcile(look: &Look, s: &mut Store, done: &mut Done, home: &Path) {
    let carried = s.waits_carried();
    if carried.is_empty() { return }
    let Ok(file) = read(home) else { return };
    for (n, id, since) in carried {
        if file.waits.iter().any(|w| w.id == id && w.item == Some(n)) { continue }
        end_item(s, done, n, id, since, "lost", "system", None, look.now, None);
    }
}

/// A line of the feed of a wait without an item (one on an item has its item's: `botitems::record`). Like every line of
/// the items it names the store's epoch.
fn tell(mgr: &Manager, chat: &str, data: Value) { if let Some(s) = mgr.get(chat) { s.emit(json!({ "kind": "system", "subtype": "bot_item", "data": data })); } }
fn set_line(w: &Wait, minutes: u64) -> Value {
    let mut d = json!({ "op": "wait_set", "by": "bot", "wait": w.id, "until": w.due_at, "minutes": minutes, "workers": w.workers, "epoch": w.epoch });
    if !w.conversations.is_empty() { d["conversations"] = json!(w.conversations); }
    if !w.note.is_empty() { d["text"] = json!(w.note); }
    d
}
fn over_line(w: &Wait, reason: &str, by: &str, now: u64, epoch: &str) -> Value { json!({ "op": "wait_over", "by": by, "wait": w.id, "reason": reason, "waited_ms": now.saturating_sub(w.created_at), "epoch": epoch }) }

// ---- the tool ----

fn minutes_of(v: &Value) -> Result<u64, String> {
    let n = match v { Value::Number(n) => n.as_u64(), Value::String(t) => t.trim().parse::<u64>().ok(), _ => None };
    n.filter(|m| (1..=MINUTES_MAX).contains(m)).ok_or_else(|| format!("minutes is a whole number from 1 to {MINUTES_MAX} (a week): for a time later than a week set a job by the clock with schedule_job (at: a date and time), or, where you have no such tool, ask the owner to keep it"))
}

fn item_of(v: &Value) -> Result<u64, String> {
    let n = match v { Value::Number(n) => n.as_u64(), Value::String(t) => t.trim().trim_start_matches('#').parse::<u64>().ok(), _ => None };
    n.filter(|n| (1..=botitems::N_MAX).contains(n)).ok_or_else(|| "item: the number of the item (see list_items)".to_string())
}

/// `workers` of the tool: a list of texts — or one text, which a command line gives as a JSON list or as one entry.
fn workers_arg(args: &Value) -> Result<Vec<String>, String> {
    let list: Vec<Value> = match args.get("workers") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(t)) => match serde_json::from_str::<Value>(t) { Ok(Value::Array(a)) => a, _ => vec![Value::String(t.clone())] },
        Some(_) => return Err("workers: a list of your workers' ids (or their first 8 characters), or [\"mine\"]".into()),
    };
    if list.len() > WORKERS_MAX { return Err(format!("{} workers are named; a wait names at most {WORKERS_MAX}", list.len())) }
    list.iter().map(|w| w.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| "workers: a list of your workers' ids (or their first 8 characters), or [\"mine\"]".to_string())).collect()
}

/// `note`: one line, without the characters that hide or turn it, secrets closed; over its limit it is refused.
fn note_arg(args: &Value) -> Result<String, String> {
    match args.get("note") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(t)) => {
            let t = one_line(&crate::botscreen::strip_invisible(&t.chars().take(NOTE_MAX * 4 + 64).collect::<String>()), usize::MAX);
            let n = t.chars().count();
            if n > NOTE_MAX { return Err(format!("note is {n} characters; the limit is {NOTE_MAX}: say in a line what you wait for")) }
            Ok(botmem::mask(&t))
        }
        Some(_) => Err("note is a text".into()),
    }
}

/// The conversation that started worker `w`: its events go there (bots.rs `deliver`), and to no other.
fn started_by(w: &Session) -> Option<String> { w.meta.lock().unwrap().bot.as_ref().and_then(|b| b.by.clone()) }

/// The workers a wait names, as they are now — `(at work, not at work)`, each `(id, title)`: `mine` — every worker this
/// conversation started that is at work. A worker that is not the bot's is refused in the words of `find_worker`; one
/// another conversation started is refused too — its events never come here — in words that say where to wait.
#[allow(clippy::type_complexity)]
fn workers_now(look: &Look, chat: &str, named: &[String]) -> Result<(Vec<(String, String)>, Vec<(String, String)>), String> {
    let (mgr, bot) = (look.mgr, look.set.id.as_str());
    let (mut busy, mut idle): (Vec<(String, String)>, Vec<(String, String)>) = (Vec::new(), Vec::new());
    for key in named {
        let found: Vec<Arc<Session>> = if key == "mine" {
            bots::bot_workers(mgr, bot).into_iter().filter(|w| started_by(w).as_deref() == Some(chat) && bots::working(std::slice::from_ref(w)) > 0).collect()
        } else {
            let w = bots::find_worker(mgr, bot, key)?;
            let by = started_by(&w);
            if by.as_deref() != Some(chat) {
                let who = format!("Worker \"{}\" ({})", defuse(&one_line(&crate::botscreen::strip_invisible(&bots::worker_title(&w)), 80)).replace('"', "'"), w.id().chars().take(8).collect::<String>());
                return Err(match by.filter(|b| look.set.live(b)) {
                    Some(b) => format!("{who} was started by your conversation {}: its events go to the conversation that started it — wait there, or wait for a time (minutes).", place(mgr, &b)),
                    None => format!("{who} was started by a conversation of yours that is closed: its events come to no conversation now — read it (read_worker), or wait for a time (minutes)."),
                })
            }
            vec![w]
        };
        for w in found {
            let one = (w.id(), one_line(&crate::botscreen::strip_invisible(&bots::worker_title(&w)), 80));
            if busy.iter().chain(idle.iter()).any(|(id, _)| *id == one.0) { continue }
            if bots::working(std::slice::from_ref(&w)) > 0 { busy.push(one) } else { idle.push(one) }
        }
    }
    Ok((busy, idle))
}

/// `conversations` of the tool: a list of texts — or one text, as `workers_arg` takes it —, at most
/// `CONVERSATIONS_MAX`.
fn conversations_arg(args: &Value) -> Result<Vec<String>, String> {
    let bad = || "conversations: a list of conversations of the workspace you see, each by its id or its first 8 characters (see list_conversations)".to_string();
    let list: Vec<Value> = match args.get("conversations") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(t)) => match serde_json::from_str::<Value>(t) { Ok(Value::Array(a)) => a, _ => vec![Value::String(t.clone())] },
        Some(_) => return Err(bad()),
    };
    if list.len() > CONVERSATIONS_MAX { return Err(format!("{} conversations are named; a wait names at most {CONVERSATIONS_MAX}", list.len())) }
    list.iter().map(|c| c.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(bad)).collect()
}

/// Whether conversation `s` is in a turn now, as the bot is told its state (botconv.rs `state`): working, or waiting for the
/// owner's decision in it.
fn at_work(s: &Session) -> bool { matches!(crate::botconv::state(s, false), "working" | "waiting") }

/// The conversations a wait names, as they are now — `(at work, with the count of their turns' ends now; not at work)`, each
/// `(id, place)`: only the ones the bot sees (botconv.rs `visible`: one it does not see is refused in the words of one that is
/// not there); a worker of the bot is refused — its events come to the conversation that started it. A conversation of any bot is
/// refused too — another of its own, another bot's conversation or worker: only a bot has `wait`, so with the conversations that
/// have none no two can wake each other round after round without the owner, as no message goes between the bot's own
/// conversations (botconv.rs).
#[allow(clippy::type_complexity)]
fn conversations_now(look: &Look, chat: &str, named: &[String]) -> Result<(Vec<(String, String, u64)>, Vec<(String, String)>), String> {
    let (mut busy, mut idle): (Vec<(String, String, u64)>, Vec<(String, String)>) = (Vec::new(), Vec::new());
    for key in named {
        let (s, p) = crate::botconv::visible(look.mgr, look.set, chat, key)?;
        if p == crate::botconv::Place::Worker { return Err(format!("Conversation {} is your worker: wait for it with workers, or read it (read_worker).", place(look.mgr, &s.id()))) }
        if matches!(p, crate::botconv::Place::OwnChat | crate::botconv::Place::FormerChat) { return Err(format!("Conversation {} is another conversation of yours: it is not one to wait for — it tells the owner itself when it ends its turn, and what it learns is in the memory you share; read it (read_conversation) when you need it.", place(look.mgr, &s.id()))) }
        let other = s.meta.lock().unwrap().bot.as_ref().map(|b| b.is_worker());
        if let Some(worker) = other { return Err(format!("Conversation {} is another bot's {}: it is not one to wait for — that bot tells the owner itself; read it (read_conversation) when you need it.", place(look.mgr, &s.id()), if worker { "worker" } else { "conversation" })) }
        let id = s.id();
        if busy.iter().any(|(x, ..)| *x == id) || idle.iter().any(|(x, _)| *x == id) { continue }
        // (the count first: a turn that ends between the two is an end the wait is for)
        let ends = s.turn_ends();
        if at_work(&s) { busy.push((id.clone(), place(look.mgr, &id), ends)) } else { idle.push((id.clone(), place(look.mgr, &id))) }
    }
    Ok((busy, idle))
}

fn named_list(ws: &[(String, String)]) -> String { ws.iter().map(|(id, t)| format!("\"{}\" ({})", defuse(t).replace('"', "'"), id.chars().take(8).collect::<String>())).collect::<Vec<_>>().join(", ") }

/// Local `YYYY-MM-DD HH:MM` of a moment.
fn stamp(ms: u64) -> String { fmt_ts(bots::local_shift(ms)) }

/// A conversation as the bot is told it: its title and the first characters of its id.
fn place(mgr: &Manager, chat: &str) -> String {
    let id8: String = chat.chars().take(8).collect();
    match mgr.get(chat) { Some(s) => format!("\"{}\" {id8}", defuse(&one_line(&botmem::mask(&crate::botconv::title_of(&s.meta.lock().unwrap())), 80)).replace('"', "'")), None => id8 }
}

/// `wait(minutes?, workers?, item?, note?)` of the bot's conversation `chat` — bots.rs `call` has made sure it is a living
/// one of the bot. The file work goes off the async thread.
pub(crate) async fn call(ctx: &Ctx, chat: &Arc<Session>, set: &Settings, args: &Value) -> Result<Value, String> {
    let stops = crate::botroom::stops(chat);
    let (mgr, uh, set, s, args) = (ctx.mgr.clone(), ctx.home.clone(), set.clone(), chat.clone(), args.clone());
    let out = tokio::task::spawn_blocking(move || {
        let out = set_wait(&Look { mgr: &mgr, uh: &uh, set: &set, now: now_ms() }, &s.id(), &args)?;
        // (■ of the chat's room has come meanwhile, and may have ended its waits before this one was there: botroom.rs)
        crate::botroom::goes_on(&s, stops).inspect_err(|_| end_all(&mgr, &s, &set.id))?;
        Ok::<Value, String>(out)
    }).await.map_err(|_| "the wait tool failed".to_string())??;
    crate::hub::touch();
    Ok(out)
}

/// The wait itself (`call`): the arguments checked, the workers looked at, and under the lock of the bots' homes the wait
/// before of the conversation ended (`replaced`), the new one written — on its item too —, and memory told.
pub(crate) fn set_wait(look: &Look, chat: &str, args: &Value) -> Result<Value, String> {
    let minutes = match args.get("minutes") { None | Some(Value::Null) => None, Some(v) => Some(minutes_of(v)?) };
    let named = workers_arg(args)?;
    let item = match args.get("item") { None | Some(Value::Null) => None, Some(v) => Some(item_of(v)?) };
    let note = note_arg(args)?;
    let convs = conversations_arg(args)?;
    if minutes.is_none() && named.is_empty() && convs.is_empty() { return Err(NOTHING.into()) }
    let (busy, idle) = workers_now(look, chat, &named)?;
    // the conversations of the workspace whose turn's end it waits for
    let (in_turn, at_rest) = conversations_now(look, chat, &convs)?;
    // none of the workers named at work and none of the conversations named in a turn — nothing to wait for, and no wait is set; one
    // side with something — the wait is for it, and the answer says what of the other is not at work (`not_at_work`,
    // `conversations_not_in_a_turn`)
    let (no_workers, no_convs) = (!named.is_empty() && busy.is_empty(), !convs.is_empty() && in_turn.is_empty());
    if (no_workers || no_convs) && (no_workers || named.is_empty()) && (no_convs || convs.is_empty()) {
        let workers_why = if idle.is_empty() { "None of the workers this conversation started is at work now: there is nobody to wait for. Read your workers (list_workers, read_worker), or wait for a time (minutes).".to_string() }
            else { format!("None of the workers you named is at work now — {}: their results are in, read them now (read_worker) instead of waiting.", named_list(&idle)) };
        let convs_why = format!("None of the conversations you named is in a turn now — {}: there is no end of a turn to wait for. Read them now (read_conversation) instead of waiting.", at_rest.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>().join(", "));
        return Err(match (no_workers, no_convs) { (true, true) => format!("{workers_why} {convs_why}"), (true, false) => workers_why, _ => convs_why })
    }
    let m = minutes.unwrap_or(WORKERS_MINUTES);
    let (now, due) = (look.now, look.now + m * 60_000);
    let workers: Vec<String> = busy.iter().map(|(id, _)| id.clone()).collect();
    let mut lines: Vec<Value> = Vec::new();
    let (out, plain) = botitems::with(look, |e| e, |s, done, home| {
        let mut file = read(home)?;
        if let Some(n) = item {
            let it = s.item(n).ok_or_else(|| format!("There is no item {n}: see list_items (an item closed long ago is dropped)"))?;
            if !it.status.open() && it.closed_by.as_deref() == Some("owner") { return Err(format!("The owner closed item {n} ({}): it is not yours to wait on. If the work is still needed, ask the owner.", it.status.key())) }
            if !it.status.open() { return Err(format!("Item {n} is closed ({}): reopen it first — update_item(item, status=\"working\") — or wait without item.", it.status.key())) }
            if it.chat != chat { return Err(format!("Item {n} belongs to another conversation of yours ({}): only that conversation waits on it. Wait without item.", place(look.mgr, &it.chat))) }
        }
        // the id: never one given before — past the store's counter of its events and the file's own, and every id in it
        let base = s.eseq.max(file.seq).max(file.waits.iter().map(|w| w.id).max().unwrap_or(0));
        s.eseq = base;
        // one wait a conversation: the one before ends here (a wait that came with its item from a conversation closed stays:
        // it is the item's)
        let old = file.waits.iter().position(|w| w.chat == chat && w.moved.is_none()).map(|k| file.waits.remove(k));
        if let Some(o) = &old {
            match o.item {
                Some(k) if Some(k) != item => end_on_item(s, done, k, o, "replaced", "bot", Some(chat), now, None),
                Some(_) => {}
                None => { let epoch = s.born(); lines.push(over_line(o, "replaced", "bot", now, &epoch)) }
            }
            forget_idle(look.uh, &look.set.id, o.id);
        }
        let epoch = s.born();
        let id = match item {
            Some(n) => {
                let from = s.item(n).map(|i| i.status).unwrap_or(Status::Working);
                // an open question keeps the item waiting for the owner: the wait is on it all the same
                if let Some(i) = s.item_mut(n) { if i.status != Status::NeedsOwner { i.status = Status::Waiting; } }
                let mut data = json!({ "wait": s.eseq + 1, "until": due, "minutes": m, "workers": workers, "from": from });
                if !note.is_empty() { data["note"] = json!(note); }
                if let Some(o) = &old { data["replaced"] = json!(o.id); }
                botitems::record(s, done, n, "bot", Some(chat), "wait_set", data, &note, now)
            }
            // no item: the store keeps the id given all the same (written without an event)
            None => { s.eseq += 1; done.quiet = true; s.eseq }
        };
        let w = Wait { id, chat: chat.to_string(), item, created_at: now, due_at: due, workers: workers.clone(), note: note.clone(), held: None, retry_at: None, held_at: None, held_reason: None, epoch, moved: None, conversations: in_turn.iter().map(|(c, ..)| c.clone()).collect(), over: None, asked: old.as_ref().is_some_and(|o| o.asked) || look.mgr.get(chat).is_some_and(|s| crate::botasked::asks(&s)), more: Map::new() };
        if let Some(n) = item { if let Some(i) = s.item_mut(n) { i.wait = w.mirror(); } } else { lines.push(set_line(&w, m)); }
        file.seq = file.seq.max(id);
        file.waits.push(w);
        write(home, &file)?;
        indexed(look.uh, &look.set.id, &file.waits);
        // (the ends of the turns of its conversations are counted from when they were found in a turn)
        { let mut g = ENDS.lock().unwrap_or_else(|e| e.into_inner()); let m = g.get_or_insert_with(HashMap::new); for (c, _, ends) in &in_turn { m.insert((look.uh.to_path_buf(), look.set.id.clone(), id, c.clone()), *ends); } }
        let mut out = json!({ "wait": id, "until": due, "until_local": stamp(due), "minutes": m, "workers": busy.iter().map(|(w, t)| json!({ "worker": w, "title": t })).collect::<Vec<_>>(), "note": if in_turn.is_empty() { WAITED.to_string() } else { format!("{WAITED}{WAITED_FOR_CONVERSATIONS}") } });
        if !in_turn.is_empty() { out["conversations"] = json!(in_turn.iter().map(|(c, p, _)| json!({ "conversation": c, "title": p })).collect::<Vec<_>>()); }
        if minutes.is_none() { out["limit"] = json!(if in_turn.is_empty() { format!("with workers alone the wait lasts at most {WORKERS_MINUTES} minutes (a day): you are woken then if no event of theirs came") } else { format!("without minutes the wait lasts at most {WORKERS_MINUTES} minutes (a day): you are woken then if no turn you waited for has ended") }); }
        if !idle.is_empty() { out["not_at_work"] = json!(format!("{} — not at work now: read them (read_worker)", named_list(&idle))); }
        else if !named.is_empty() && busy.is_empty() { out["not_at_work"] = json!("none of the workers this conversation started is at work now: read them (list_workers, read_worker)"); }
        if !at_rest.is_empty() { out["conversations_not_in_a_turn"] = json!(format!("{} — not in a turn now: read them (read_conversation)", at_rest.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>().join(", "))); }
        if let Some(n) = item { out["item"] = json!(n); out["status"] = json!(s.item(n).map(|i| i.status)); }
        if let Some(o) = &old { out["replaced"] = json!(o.id); }
        Ok((out, item.is_none() || old.as_ref().is_some_and(|o| o.item.is_none())))
    })?;
    for d in lines { tell(look.mgr, chat, d); }
    // a wait without an item changes no item: the host learns of it by the counter all the same (`next_wake_at`)
    if plain { botitems::changed(); }
    Ok(out)
}

// ---- the end of a wait ----

/// Wait `id` of the bot is over — an event of a worker it names came (`worker`), the engine of its conversation has its
/// wake (`taken`) —: out of the file and out of memory, its item waits no more. `qid` — only the wait whose wake has this
/// permanent id (a store born anew numbers its waits anew). The wait, when it was there.
fn end(look: &Look, id: u64, qid: Option<&str>, reason: &str, worker: Option<&str>) -> Result<Option<Wait>, String> { end_by(look, id, qid, reason, "system", worker) }

/// `end`, by whom it is ended: the system (`end`), the owner (`reason: "owner"`, botpause.rs).
pub(crate) fn end_by(look: &Look, id: u64, qid: Option<&str>, reason: &str, by: &str, worker: Option<&str>) -> Result<Option<Wait>, String> {
    let mut line = None;
    let ended = botitems::with(look, |e| e, |s, done, home| {
        let mut file = read(home)?;
        let Some(k) = file.waits.iter().position(|w| w.id == id && qid.is_none_or(|q| w.qid() == q)) else { return Ok(None) };
        let w = file.waits.remove(k);
        // the owner's end is told in the note of the conversation's next turn, with an item or without (botitems.rs `note_text`)
        if by == "owner" {
            file.ended.push(Ended { id: w.id, chat: w.chat.clone(), at: look.now, item: w.item, note: w.note.clone(), due_at: w.due_at });
            let week = look.now.saturating_sub(MINUTES_MAX * 60_000);
            file.ended.retain(|e| e.at >= week);
            let over = file.ended.len().saturating_sub(ENDED_KEPT);
            file.ended.drain(..over);
        }
        match w.item {
            Some(n) => end_on_item(s, done, n, &w, reason, by, None, look.now, worker),
            None => { let mut d = over_line(&w, reason, by, look.now, s.epoch().unwrap_or(&w.epoch)); if let Some(x) = worker { d["worker"] = json!(x); } line = Some(d); }
        }
        write(home, &file)?;
        indexed(look.uh, &look.set.id, &file.waits);
        Ok(Some(w))
    })?;
    if let Some(w) = &ended {
        forget_idle(look.uh, &look.set.id, w.id);
        if let Some(d) = line { tell(look.mgr, &w.chat, d); botitems::changed(); }
    }
    Ok(ended)
}

/// Every wait of conversation `s` of bot `bot` is over by the owner's word (botroom.rs `stop`), as botpause.rs `end_route` ends one: the id of its wake is
/// among the taken ones first, and the clock that has found it due this moment queues none. Off the async thread, with no lock of the conversation held.
pub(crate) fn end_all(mgr: &Arc<Manager>, s: &Session, bot: &str) {
    let (uh, chat) = (s.user_home(), s.id());
    let waits = waits_of_chat(&uh, &chat);
    if waits.is_empty() { return }
    let l = bots::load(&uh, bot);
    if l.problem.is_some() { return }
    for (_, w) in waits {
        s.queue_keep_taken(&json!({ "qid": w.qid }));
        if let Err(e) = end_by(&Look { mgr, uh: &uh, set: &l.settings, now: now_ms() }, w.id, None, "owner", "owner", None) { tracing::warn!("bot {bot}: wait {} was not ended: {e}", w.id); }
    }
}

/// An event of worker `worker` is in the queue of bot conversation `chat` (bots.rs `deliver`, after it is queued): the wait
/// of the conversation that names the worker is over — the event wakes it, no wake of its own goes. Nothing is read
/// when the conversation has no such wait.
pub(crate) async fn heard(mgr: &Arc<Manager>, chat: &Arc<Session>, worker: &str) {
    let (uh, id) = (chat.user_home(), chat.id());
    let Some((bot, b)) = waits_of_chat(&uh, &id).into_iter().find(|(_, b)| b.workers.iter().any(|w| w == worker)) else { return };
    let (mgr, worker) = (mgr.clone(), worker.to_string());
    let _ = tokio::task::spawn_blocking(move || {
        let l = bots::load(&uh, &bot);
        if l.problem.is_some() { return }
        if let Err(e) = end(&Look { mgr: &mgr, uh: &uh, set: &l.settings, now: now_ms() }, b.id, None, "worker", Some(&worker)) { tracing::warn!("bot {bot}: a wait was not ended: {e}"); }
    }).await;
    crate::hub::touch();
}

/// The workers of `named` whose events come to conversation `to` — the ones it started (bots.rs `deliver` gives a worker's
/// event to the conversation that started it, and to none other) — and the others.
fn reporting(mgr: &Manager, to: &str, named: &[String]) -> (Vec<String>, Vec<String>) {
    named.iter().cloned().partition(|w| mgr.get(w).is_some_and(|s| s.meta.lock().unwrap().bot.as_ref().and_then(|b| b.by.as_deref()) == Some(to)))
}

/// Wait `w` follows its item to conversation `to`: it wakes that one from now on, and the workers it named that report to
/// another conversation leave it (`Moved::left`).
fn follow(w: &mut Wait, to: &str, mgr: &Manager, now: u64) {
    let (stay, left) = reporting(mgr, to, &w.workers);
    let from = w.moved.as_ref().map(|m| m.from.clone()).unwrap_or_else(|| w.chat.clone());
    let mut m = w.moved.take().unwrap_or(Moved { from, at: now, left: Vec::new() });
    m.at = now;
    for x in left { if !m.left.contains(&x) { m.left.push(x); } }
    w.chat = to.to_string();
    w.workers = stay;
    w.moved = Some(m);
}

/// The waits of the bot as its settings and its items are now (the store under the lock, after its look has moved the
/// items whose conversation is gone, botitems.rs `rehome`): a wait on an item follows its item to the conversation it has
/// moved to (`follow`) — the work is the bot's, not one conversation's —, and stays where it is while its item has no
/// living conversation; a wait whose item is closed (or gone with a store born anew) is over (`item_closed`); a wait
/// without an item whose conversation is no living one of the bot is over with it (`conversation_closed`, a line of that
/// conversation's feed). Nothing of it wakes anything. The file is written first, and the store only when the file went —
/// an error otherwise, and nothing of it is done; memory is told. Whether anything changed.
fn settle(look: &Look, s: &mut Store, done: &mut Done, home: &Path, file: &mut File) -> Result<bool, String> {
    let (mut kept, mut ended, mut moved) = (Vec::new(), Vec::new(), Vec::new());
    for w in &file.waits {
        let mut w = w.clone();
        match w.item.map(|n| s.item(n).filter(|i| i.status.open()).map(|i| i.chat.clone())) {
            Some(None) => ended.push((w, "item_closed")),
            Some(Some(at)) if at != w.chat && look.set.live(&at) => { follow(&mut w, &at, look.mgr, look.now); moved.push(w.clone()); kept.push(w); }
            None if !look.set.live(&w.chat) => ended.push((w, "conversation_closed")),
            _ => kept.push(w),
        }
    }
    if ended.is_empty() && moved.is_empty() { return Ok(false) }
    let out = File { v: file.v, seq: file.seq, waits: kept, ended: file.ended.clone(), more: file.more.clone() };
    write(home, &out)?;
    *file = out;
    for (w, reason) in &ended {
        match w.item {
            Some(n) => end_on_item(s, done, n, w, reason, "system", None, look.now, None),
            None => {
                let epoch = s.epoch().unwrap_or(&w.epoch).to_string();
                botitems::feed_line(done, &w.chat, over_line(w, reason, "system", look.now, &epoch));
                // (the host reads `next_wake_at` again by the counter)
                done.quiet = true;
                botitems::changed();
            }
        }
        forget_idle(look.uh, &look.set.id, w.id);
    }
    // the item carries the wait as it is now: where its workers are
    for w in &moved { if let Some(i) = w.item.and_then(|n| s.item_mut(n)) { if i.wait.get("id").and_then(|x| x.as_u64()) == Some(w.id) { i.wait = w.mirror(); done.quiet = true; } } }
    indexed(look.uh, &look.set.id, &file.waits);
    Ok(true)
}

/// The waits of the bot as its settings and its items are now (`settle`), from the list of the items (the store under the
/// lock, `home` checked). When the bot is woken next (ms), its waits' earliest — the list gives it (`next_wake_at`) —: not a
/// wait whose wake waits in the queue of its conversation already, or that its engine has had, as the record's `wait_until`
/// says it (`until_in`) — when that goes the hold of the queue says (botlimit.rs `next_continuation`). A file that cannot
/// be written changes nothing: what would end or move stays as it is, the store too.
pub(crate) fn next_wake(look: &Look, s: &mut Store, done: &mut Done, home: &Path) -> Option<u64> {
    let mut file = read(home).ok()?;
    if let Err(e) = settle(look, s, done, home, &mut file) { tracing::warn!("bot {}: the waits were not checked against the records: {e}", look.set.id); }
    indexed(look.uh, &look.set.id, &file.waits);
    file.waits.iter().filter(|w| look.mgr.get(&w.chat).is_none_or(|c| c.queue_holds(&w.qid()).is_none())).map(Wait::wake_at).min()
}

/// The settings file of bot `bot` has been written (bots.rs `file_written`): its waits of a conversation it no longer
/// names follow their items, or are over (`settle`). Nothing is read for a bot without a wait.
pub(crate) fn settings_written(uh: &Path, bot: &str) {
    if !INDEX.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|h| h.get(uh)).is_some_and(|h| h.bots.contains_key(bot)) { return }
    let Some(mgr) = manager_of(uh) else { return };
    let (uh, bot) = (uh.to_path_buf(), bot.to_string());
    botmem::offload(move || {
        let l = bots::load(&uh, &bot);
        if l.problem.is_some() { return }
        let look = Look { mgr: &mgr, uh: &uh, set: &l.settings, now: now_ms() };
        let _ = botitems::with(&look, |e| e, |s, done, home| Ok::<_, String>(next_wake(&look, s, done, home)));
        crate::hub::touch();
    });
}

/// The bot is being deleted (bots.rs `retire`): its waits are over, none of them wakes anything.
pub(crate) fn retired(mgr: &Manager, uh: &Path, set: &Settings) {
    let now = now_ms();
    let mut lines = Vec::new();
    let r = botitems::with(&Look { mgr, uh, set, now }, |e| e, |s, done, home| {
        let mut file = read(home)?;
        if file.waits.is_empty() { return Ok(()) }
        for w in std::mem::take(&mut file.waits) {
            match w.item { Some(n) => end_on_item(s, done, n, &w, "bot_deleted", "system", None, now, None), None => lines.push((w.chat.clone(), over_line(&w, "bot_deleted", "system", now, s.epoch().unwrap_or(&w.epoch)))) }
            forget_idle(uh, &set.id, w.id);
        }
        write(home, &file)
    });
    if let Err(e) = r { tracing::warn!("bot {}: the waits were not ended: {e}", set.id); }
    forget_bot(uh, &set.id);
    for (chat, d) in lines { tell(mgr, &chat, d); }
    crate::hub::touch();
}

// ---- the wake ----

/// The local midnight after `now`, by the workspace's time zone (`midnight_after`).
pub(crate) fn next_midnight(now: u64) -> u64 { midnight_after((now / 1000) as i64, &bots::local_offset).max(0) as u64 * 1000 }

/// The first moment (s) of the local day after the day of `now` (s), by `off` — the offset from UTC (s) at a moment: the
/// midnight takes the offset of its own moment, not of the noon around it, so the days the clocks change on are 23 or 25
/// hours long; a midnight the clocks skip is the first moment of the next day.
fn midnight_after(now: i64, off: &dyn Fn(i64) -> i64) -> i64 {
    let day = |t: i64| (t + off(t)).div_euclid(86_400);
    let today = day(now);
    let target = (today + 1) * 86_400;
    let first = |t: i64| day(t) > today && day(t - 1) <= today;
    let mut t = target - off(now);
    for _ in 0..3 { if first(t) { return t } let next = target - off(t); if next == t { break } t = next; }
    // the clocks change at midnight itself: the first second of the next day, between now and two days on
    let (mut lo, mut hi) = (now, now + 2 * 86_400);
    while hi - lo > 1 { let mid = lo + (hi - lo) / 2; if day(mid) > today { hi = mid } else { lo = mid } }
    hi
}

/// A span of time in words.
fn span(ms: u64) -> String {
    let m = ms / 60_000;
    let plural = |n: u64, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    match m {
        0 => "less than a minute".into(),
        1..=59 => plural(m, "minute"),
        60..=1439 => if m % 60 == 0 { plural(m / 60, "hour") } else { format!("{} {}", plural(m / 60, "hour"), plural(m % 60, "minute")) },
        _ => if (m % 1440) / 60 == 0 { plural(m / 1440, "day") } else { format!("{} {}", plural(m / 1440, "day"), plural((m % 1440) / 60, "hour")) },
    }
}

/// The text of a wake, in the fence of the system's event: what is over and why, when it was set and its time — not how
/// long it waited: the wake may have waited in the queue for a slot, a turn or the owner's word —, said when its time was
/// up long ago (the workspace stood) or the day budget held it, where it was set when it moved here with its item, the
/// workers and the item, what to do.
fn wake_text(w: &Wait, reason: &str, mgr: &Manager, item: Option<&(u64, String, Status)>, unread: bool, over: Option<&Over>, quiet: bool, now: u64) -> String {
    let what = match (reason, over) {
        ("workers", _) => "none of the workers you waited for has been at work for a minute, and no event of theirs came: it may have been lost".to_string(),
        ("moved", _) => "it moved here with its item, and the workers you waited for report to that conversation: their events do not come here".to_string(),
        // (which conversation and how its turn ended — not what was said there: the bot reads it itself)
        ("conversation", Some(o)) if o.how == "gone" => format!("conversation {} you waited for is there no more: closed, deleted, or no longer shown to you", o.conversation.chars().take(8).collect::<String>()),
        ("conversation", Some(o)) => format!("the turn of conversation {} you waited for is over: {} — read it (read_conversation)", place(mgr, &o.conversation), match o.how.as_str() { "done" => "it ended well", "error" => "it ended with an error", _ => "it was cut short (stopped, or its process ended)" }),
        _ => "its time is up".to_string(),
    };
    let set_in = w.moved.as_ref().map(|m| format!(" in your former conversation {}", place(mgr, &m.from))).unwrap_or_default();
    let mut t = format!("{EVENT_HEAD}\nevent: {WAKE_EVENT}\nwhat happened: the wait you set at {}{set_in}, until {}, is over — {what}.\n", stamp(w.created_at), stamp(w.due_at));
    if w.moved.is_some() && reason != "moved" { t.push_str("that conversation is no longer yours (the owner closed it, started the chat anew or changed your engine), and the wait moved here with its item.\n"); }
    if let Some(at) = w.held_at { t.push_str(&format!("it was over at {}, and the day budget was used up then: the wake waited {}.\n", stamp(at), if w.retry_at.is_some_and(|r| now < r) { "until the owner raised or lifted the day budget" } else { "for the next day" })); }
    else if now.saturating_sub(w.due_at) > LATE_SECS * 1000 && reason == "time" { t.push_str(&format!("its time was up at {}, {} ago: the workspace was stopped meanwhile, and nothing could wake you then.\n", stamp(w.due_at), span(now - w.due_at))); }
    // the owner has paused the bot: the wake goes to the engine once the pause is lifted, and says why it comes late (botpause.rs)
    if let Some(line) = mgr.get(&w.chat).and_then(|s| crate::botpause::wake_line(&s)) { t.push_str(&line); }
    // … and so does the core's spending stop (botspend.rs)
    if let Some(line) = mgr.get(&w.chat).and_then(|s| crate::botspend::wake_line(&s)) { t.push_str(&line); }
    let workers: Vec<&String> = if reason == "moved" { w.moved.as_ref().map(|m| m.left.iter().collect()).unwrap_or_default() } else { w.workers.iter().collect() };
    if !workers.is_empty() {
        t.push_str("workers:\n");
        for id in workers {
            let id8: String = id.chars().take(8).collect();
            match mgr.get(id) {
                Some(s) => t.push_str(&format!("- \"{}\" ({id8}): {}\n", defuse(&one_line(&bots::worker_title(&s), 80)).replace('"', "'"), if bots::working(std::slice::from_ref(&s)) > 0 { "still at work" } else { "not at work: read what it did (read_worker)" })),
                None => t.push_str(&format!("- {id8}: gone from the workspace\n")),
            }
        }
    }
    if let Some((n, title, st)) = item { t.push_str(&format!("item: #{n} {} — {}\n", defuse(&one_line(title, 80)), if *st == Status::NeedsOwner { "it still waits for the owner's answer to your question" } else { "it is working again" })); }
    if let (true, Some(n)) = (unread, w.item) { t.push_str(&format!("item: #{n} — your items do not read now (items/items.json; the owner is told): nothing of it can be known or changed until the file is repaired\n")); }
    if !w.note.is_empty() { t.push_str(&format!("what you waited for, as you noted it: {}\n", defuse(&w.note))); }
    t.push_str("what to do now: see what came of what you waited for — read_worker for a worker, show_item for the item — and go on: the next step, another wait (wait), a question to the owner (ask_owner), or close the item. This event may come twice after a restart of agentd: check before you act on it again. ");
    // (the service that knows the quiet mark tells the owner nothing of a turn that ends with it; not when the owner waits for it — botasked.rs)
    if quiet && w.asked { t.push_str(crate::botasked::WAKE_LINE); t.push_str("\n>>>"); return t }
    t.push_str(if quiet { "When there is nothing the owner needs to hear, make NO_REPLY the whole of your last message.\n>>>" } else { "When nothing is left to do, answer with one short line.\n>>>" });
    t
}

/// The wait the clock found due, as the files have it now (`due`): the wait, its item while it is open, and whether the
/// store of the items did not read (`unread`: its item is not known now).
struct Due { w: Wait, item: Option<(u64, String, Status)>, unread: bool }

/// The wait the clock found due, as its file has it now — the waits of the bot settled with its store first (`settle`: it
/// may have moved with its item, or be over) —, and its item while it is open. A store of the items that does not read
/// stops no wake: the wait is read from its file alone (one on an item wakes as it is, its item unknown now). None — it
/// is over, or gone from the file: memory is told.
fn due(look: &Look, id: u64) -> Result<Option<Due>, String> {
    let gone = |file: &File| { indexed(look.uh, &look.set.id, &file.waits); Ok(None) };
    let settled = botitems::with(look, |e| e, |s, done, home| {
        let mut file = read(home)?;
        settle(look, s, done, home, &mut file)?;
        let Some(w) = file.waits.iter().find(|w| w.id == id).cloned() else { return gone(&file) };
        // a wake leaves an item that waited at work, one whose question is open waiting for the owner
        let item = w.item.and_then(|n| s.item(n)).filter(|i| i.status.open()).map(|i| (i.n, i.title.clone(), if i.status == Status::NeedsOwner { Status::NeedsOwner } else { Status::Working }));
        Ok(Some(Due { w, item, unread: false }))
    });
    let Err(why) = settled else { return settled };
    // the store does not read (or is not written): the file alone — one that does not read itself wakes nothing
    let _one = botmem::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = bots::checked_home(look.uh, look.set.home.as_deref().ok_or("the bot has no home")?)?;
    let file = read(&home)?;
    let Some(w) = file.waits.iter().find(|w| w.id == id).cloned() else { return gone(&file) };
    tracing::debug!("bot {}: wait {id} wakes without the bot's records: {why}", look.set.id);
    Ok(Some(Due { unread: w.item.is_some(), w, item: None }))
}

/// The day budget holds the wake of wait `id` (`reason`: what ended it) until `until`: the wait says so — when it was
/// over, and why —, and its item too. Whether anything changed.
fn hold(look: &Look, id: u64, until: u64, reason: &str, over: Option<&Over>) -> Result<bool, String> {
    botitems::with(look, |e| e, |s, done, home| {
        let mut file = read(home)?;
        let Some(w) = file.waits.iter_mut().find(|w| w.id == id) else { return Ok(false) };
        if w.held.is_some() && w.retry_at == Some(until) { return Ok(false) }
        w.held = Some("day_budget".into());
        w.retry_at = Some(until);
        if w.held_at.is_none() { w.held_at = Some(look.now); w.held_reason = Some(reason.to_string()); }
        // (the end of a turn it was over by: its wake says it when it goes)
        if w.over.is_none() { w.over = over.cloned(); }
        let w = w.clone();
        if let Some(i) = w.item.and_then(|n| s.item_mut(n)) { if i.wait.get("id").and_then(|x| x.as_u64()) == Some(w.id) { i.wait = w.mirror(); done.quiet = true; } }
        write(home, &file)?;
        indexed(look.uh, &look.set.id, &file.waits);
        Ok(true)
    })
}

/// The wake of wait `id`, held by the day budget, is in the queue now: held no more — the wait and its item say so (when
/// it was over and why stays: its wake says it).
fn unhold(look: &Look, id: u64) -> Result<(), String> {
    botitems::with(look, |e| e, |s, done, home| {
        let mut file = read(home)?;
        let Some(w) = file.waits.iter_mut().find(|w| w.id == id && w.held.is_some()) else { return Ok(()) };
        w.held = None;
        w.retry_at = None;
        let w = w.clone();
        if let Some(i) = w.item.and_then(|n| s.item_mut(n)) { if i.wait.get("id").and_then(|x| x.as_u64()) == Some(w.id) { i.wait = w.mirror(); done.quiet = true; } }
        write(home, &file)?;
        indexed(look.uh, &look.set.id, &file.waits);
        Ok(())
    })
}

/// A wait the clock found due (`reason`: `time`, `workers`) wakes its conversation. Its wake waits in the queue already:
/// nothing — the hand-over ends the wait (`taken`); its engine has had it: the wait is over now (agentd went between the
/// hand-over and the end). Otherwise the wait as its file has it, settled with the store (`due`): one whose conversation
/// is no living one of the bot (its item has nowhere to go) waits on; past the day budget it is held until midnight; else
/// its wake goes into the queue of its conversation under its permanent id — the wait stays in its file until the engine
/// of a living conversation of the bot has the wake —, and the conversation moves as for a worker's event — through the
/// gate of the bot's slots, started when it has no process (bots.rs `kick`) — unless the budget of the conversation holds
/// the bot's events.
async fn wake(mgr: &Arc<Manager>, tui_open: &TuiCheck, uh: &Path, bot: &str, b: &Brief, reason: &'static str, over: Option<Over>, now: u64) {
    if mgr.get(&b.chat).and_then(|s| s.queue_holds(&b.qid)) == Some(false) { return }
    let l = bots::load(uh, bot);
    // a bot without its settings wakes nothing: memory forgets its waits (the file stays in its home)
    // (settings that do not read for a moment — the owner edits the file — forget nothing: the next tick tries again)
    if l.problem.is_some() { if std::fs::symlink_metadata(bots::settings_path(uh, bot)).is_err() { forget_bot(uh, bot); } return }
    let set = l.settings;
    let id = b.id;
    // its engine has had its wake: over, as it woke
    let paid = |qid: String, why: &'static str| { let (mgr, uh, set) = (mgr.clone(), uh.to_path_buf(), set.clone()); async move { blocking(&mgr, &uh, &set, now, move |look| { if let Err(e) = end(look, id, Some(&qid), why, None) { tracing::warn!("wait {id}: not ended after the wake: {e}"); } }).await; } };
    if mgr.get(&b.chat).and_then(|s| s.queue_holds(&b.qid)) == Some(true) { paid(b.qid.clone(), reason).await; return }
    let Some(Ok(Some(Due { w, item, unread }))) = blocking(mgr, uh, &set, now, move |look| due(look, id)).await else { return };
    // where it is now — it may have moved with its item: a conversation that is no living one of the bot (no common chat to
    // move its item to) wakes nothing, and the wait stays until there is one
    let Some(chat) = mgr.get(&w.chat).filter(|_| set.live(&w.chat)) else { return };
    // what woke it: one stranded by its move, then; a wake the day budget held goes for what it was held for
    let reason: &'static str = if w.stranded() { "moved" } else { match w.held_reason.as_deref() { Some("workers") => "workers", Some("moved") => "moved", Some("conversation") => "conversation", Some(_) => "time", None => reason } };
    match chat.queue_holds(&w.qid()) { Some(false) => return, Some(true) => { paid(w.qid(), reason).await; return } None => {} }
    // the end of a turn it is over by: the one its file kept (a wake the day budget held) first; how it ended read now; a
    // conversation the bot does not see any more is told as gone — nothing of it, not its title
    let over: Option<Over> = if reason == "conversation" { w.over.clone().or(over).map(|mut o| {
        if o.how.is_empty() { o.how = mgr.get(&o.conversation).map(|s| how_ended(&s, w.created_at)).unwrap_or("gone").into(); }
        if o.how != "gone" && crate::botconv::visible(mgr, &set, &w.chat, &o.conversation).is_err() { o.how = "gone".into(); }
        o
    }) } else { None };
    // none of its workers at work: their event may have been lost — unless it came (as the wait was being set, before the
    // clock knew of it; or `heard` could not end it): then it is over by that event, as an event ends it
    if reason == "workers" { if let Some(x) = came(&chat, &w) { blocking(mgr, uh, &set, now, move |look| { if let Err(e) = end(look, id, None, "worker", Some(&x)) { tracing::warn!("wait {id}: not ended by the worker's event: {e}"); } }).await; return } }
    if set.budget_day_usd > 0.0 && bots::spent_day(mgr, &set, now).usd >= set.budget_day_usd {
        let until = next_midnight(now);
        let (uh2, set2) = (uh.to_path_buf(), set.clone());
        let kept = over.clone();
        blocking(mgr, uh, &set, now, move |look| { if matches!(hold(look, id, until, reason, kept.as_ref()), Ok(true)) { botitems::changed(); bots::day_budget_line(&uh2, &set2); } }).await;
        return
    }
    let mut ev = json!({ "type": WAKE_EVENT, "wait": w.id, "reason": reason });
    if let Some(n) = w.item { ev["item"] = json!(n); }
    if let Some(o) = &over { ev["conversation"] = json!(o.conversation); ev["ended"] = json!(o.how); }
    // (… what the owner is told of it if the bot says nothing: what it waited for, as it noted it, or the item it waited on — botasked.rs)
    if w.asked { ev["asked"] = json!(Some(w.note.clone()).filter(|n| !n.is_empty()).or_else(|| item.as_ref().map(|(_, title, _)| one_line(title, 80))).unwrap_or_else(|| t!("the wait is over").into())); }
    // into the queue; the wait leaves its file when the engine of a living conversation of the bot has the wake (`taken`) —
    // agentd going before that wakes it once more, and the queue does not take its id twice
    let Some(_) = chat.queue_push_keyed(json!([{ "type": "text", "text": wake_text(&w, reason, mgr, item.as_ref(), unread, over.as_ref(), set.quiet_mark, now) }]), json!({ "bot_event": ev }), &w.qid()) else { return };
    // its item says the wake waits in the queue: the host reads the items again
    if w.item.is_some() { botitems::changed(); }
    // its item is not known now: the owner is told, once — with the wake
    if let (true, Some(n)) = (unread, w.item) { chat.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("The wait on no. {n} has woken the chat, but the bot's records cannot be read (items/items.json): the bot will learn of no. {n} when the file is fixed or moved aside") } })); }
    if w.held.is_some() { blocking(mgr, uh, &set, now, move |look| { if let Err(e) = unhold(look, id) { tracing::warn!("wait {id}: the hold was not taken off: {e}"); } }).await; }
    crate::hub::touch();
    if !held(&chat) { bots::kick(&chat, &**tui_open); }
}

/// The worker named by wait `w` whose event came into conversation `s` after the wait was set — it waits in its queue, or
/// its engine has had it (the journal's last messages).
fn came(s: &Session, w: &Wait) -> Option<String> {
    let of = |v: &Value| -> Option<String> { let x = v.pointer("/bot_event/worker")?.as_str()?; (w.workers.iter().any(|k| k == x) && v.get("ts").and_then(|t| t.as_u64()).unwrap_or(0) >= w.created_at).then(|| x.to_string()) };
    if let Some(x) = s.info().queued.iter().find_map(of) { return Some(x) }
    s.or_nothing(s.journal_read(|j| j.pick_last(|e| e.kind == Kind::User && !e.is_sub(), 200, 4 << 20, 1 << 20), |l| l.values())).iter().rev().find_map(of)
}

/// A look at the bot's items and waits off the async thread, at `now`.
async fn blocking<T: Send + 'static>(mgr: &Arc<Manager>, uh: &Path, set: &Settings, now: u64, f: impl FnOnce(&Look) -> T + Send + 'static) -> Option<T> {
    let (mgr, uh, set) = (mgr.clone(), uh.to_path_buf(), set.clone());
    tokio::task::spawn_blocking(move || f(&Look { mgr: &mgr, uh: &uh, set: &set, now })).await.ok()
}

/// Whether a message of a queue is the wake of a wait (`bot_event.type` `wait_over`).
pub(crate) fn is_wake(item: &Value) -> bool { item.pointer("/bot_event/type").and_then(|t| t.as_str()) == Some(WAKE_EVENT) }

/// Whether the wake of wait `id` waits in the queue of conversation `s` — for a slot, for the end of a turn, for the
/// owner's word —: the item of the wait says so meanwhile (botitems.rs `titled`).
pub(crate) fn wake_queued(s: &Session, id: u64) -> bool { s.queue_marks().iter().any(|m| is_wake(m) && m.pointer("/bot_event/wait").and_then(|x| x.as_u64()) == Some(id)) }

/// The engine of conversation `s` has a message of its queue (session.rs `drain_now`): when it is the wake of a wait, the
/// wait is over now (`end`, by what woke it) — out of its file, its item back to work. Off the async thread, with no lock
/// of the conversation held. Only a living conversation of the bot ends it: one that stopped being the bot's in the very
/// moment of the hand-over has had a wake the conversation of its item is owed all the same (the wait moves there with
/// the item, and wakes it). With no manager of the workspace known yet, the clock ends it — the queue keeps the wake's id
/// among the ones taken (`wake`).
pub(crate) fn taken(s: &Arc<Session>, item: &Value) {
    if !is_wake(item) { return }
    let Some(qid) = item.get("qid").and_then(|q| q.as_str()).filter(|q| q.starts_with("wait:")).map(str::to_string) else { return };
    let Some(id) = qid.rsplit(':').next().and_then(|x| x.parse::<u64>().ok()) else { return };
    let reason = match item.pointer("/bot_event/reason").and_then(|r| r.as_str()) { Some("workers") => "workers", Some("moved") => "moved", Some("conversation") => "conversation", _ => "time" };
    let s = s.clone();
    botmem::offload(move || {
        let uh = s.user_home();
        let Some((set, _, _)) = botmem::chat_home(&uh, &s) else { return };
        let Some(mgr) = manager_of(&uh) else { return };
        if let Err(e) = end(&Look { mgr: &mgr, uh: &uh, set: &set, now: now_ms() }, id, Some(&qid), reason, None) { tracing::warn!("wait {id}: not ended after the wake was handed over: {e}"); }
        crate::hub::touch();
    });
}

/// The wake of a wait that waited in the queue of a conversation which is no living one of the bot any more — the owner
/// closed it or started the chat anew — has left that queue (session.rs `drain_now`, bots.rs
/// `answers_out`): its feed says where the wait goes. The wait stays in its file: on an item it moves with the item and
/// wakes the conversation the item is in now; without one it is over with its conversation (`settle`, at the next look
/// of the clock or of the list).
pub(crate) fn astray(s: &Session, item: &Value) {
    // its item's wake waits in no queue any more
    if item.pointer("/bot_event/item").is_some() { botitems::changed(); }
    let what = match item.pointer("/bot_event/item").and_then(|n| n.as_u64()) {
        Some(n) => t!("the wait moves together with no. {n} to the chat where it is now, and will wake it there"),
        None => t!("the wait ended together with the chat").to_string(),
    };
    s.emit(crate::session::dropped_note(item, t!("The wake of a wait was taken off the queue: the bot no longer has this chat open — {what}")));
}

/// The bots of the user's home `uh` whose day budget no longer holds the wakes it held (the owner raised it, or lifted
/// it): their held waits go now, not at midnight. Nothing is read for a bot without a wait held.
fn released(mgr: &Manager, uh: &Path, now: u64) -> HashSet<String> {
    let held: Vec<String> = { let g = INDEX.lock().unwrap_or_else(|e| e.into_inner()); g.as_ref().and_then(|h| h.get(uh)).map(|h| h.bots.iter().filter(|(_, ws)| ws.iter().any(|w| w.held && w.wake_at > now)).map(|(bot, _)| bot.clone()).collect()).unwrap_or_default() };
    held.into_iter().filter(|bot| { let l = bots::load(uh, bot); l.problem.is_none() && (l.settings.budget_day_usd <= 0.0 || bots::spent_day(mgr, &l.settings, now).usd < l.settings.budget_day_usd) }).collect()
}

/// The waits that are due now, by the memory of the clock: the time is up; none of the workers named is at work since a
/// minute (each tick looks at them: a wait held by the day budget waits for its day — or until the budget lets it go,
/// `released`).
#[allow(clippy::type_complexity)]
fn due_now(mgr: &Manager, uh: &Path, now: u64, released: &HashSet<String>) -> Vec<(String, Brief, &'static str, Option<Over>)> {
    let all: Vec<(String, Brief)> = { let g = INDEX.lock().unwrap_or_else(|e| e.into_inner()); g.as_ref().and_then(|h| h.get(uh)).map(|h| h.bots.iter().flat_map(|(bot, ws)| ws.iter().map(|w| (bot.clone(), w.clone()))).collect()).unwrap_or_default() };
    let mut out = Vec::new();
    for (bot, b) in all {
        if b.held { if b.wake_at <= now || released.contains(&bot) { out.push((bot, b, "time", None)); } continue }
        // the end of a turn of a conversation it names — one found before and not woken yet too
        if b.over { out.push((bot, b, "conversation", None)); continue }
        if let Some(o) = turn_over(mgr, uh, &bot, &b) { out.push((bot, b, "conversation", Some(o))); continue }
        if b.wake_at <= now { out.push((bot, b, "time", None)); continue }
        if b.workers.is_empty() { continue }
        let busy = b.workers.iter().any(|w| mgr.get(w).is_some_and(|s| bots::working(std::slice::from_ref(&s)) > 0));
        let mut g = IDLE.lock().unwrap_or_else(|e| e.into_inner());
        let idle = g.get_or_insert_with(HashMap::new);
        let key = (uh.to_path_buf(), bot.clone(), b.id);
        if busy { idle.remove(&key); continue }
        let since = *idle.entry(key).or_insert(now);
        if now.saturating_sub(since) >= IDLE_SECS * 1000 { out.push((bot, b, "workers", None)); }
    }
    // the earliest first: what one tick does not wake, the next does (`WAKES_TICK`)
    out.sort_by_key(|(_, b, ..)| b.wake_at);
    out
}

/// The end of a turn of a conversation wait `b` of bot `bot` names, if one has ended: the count of the turns' ends of that
/// conversation past the one this process knew (`ENDS`: as the wait was set); one this process did not know of (agentd started
/// again since) is waited for from now while it is in a turn, and has ended the turn the wait was set in when it is not; one gone
/// from the workspace — `gone`. How it ended is read by the wake that goes (`how_ended`, `how` empty till then): nothing is read
/// at a tick while a wake waits in the queue.
fn turn_over(mgr: &Manager, uh: &Path, bot: &str, b: &Brief) -> Option<Over> {
    for c in &b.conversations {
        let Some(s) = mgr.get(c) else { return Some(Over { conversation: c.clone(), how: "gone".into(), at: now_ms() }) };
        let ends = s.turn_ends();
        {
            let mut g = ENDS.lock().unwrap_or_else(|e| e.into_inner());
            let m = g.get_or_insert_with(HashMap::new);
            let key = (uh.to_path_buf(), bot.to_string(), b.id, c.clone());
            match m.get(&key) {
                Some(&known) if ends > known => {}
                Some(_) => continue,
                None if at_work(&s) => { m.insert(key, ends); continue }
                None => {}
            }
        }
        return Some(Over { conversation: c.clone(), how: String::new(), at: now_ms() })
    }
    None
}

/// How the turn of conversation `s` a wait set at `since` (ms) waited for ended, by the last `result` of its journal since
/// then: well (`done`); an interruption its engine named — cut short (`interrupted`); else an `error`. None since — the turn
/// ended without one: in `error` when the conversation is, else cut short (stopped, its process gone).
fn how_ended(s: &Session, since: u64) -> &'static str {
    let last = s.or_nothing(s.journal_read(|j| j.pick_last(|e| e.kind == Kind::Result && !e.is_sub(), 1, 4 << 20, 1 << 20), |l| l.values()));
    match last.last().filter(|r| r.get("ts").and_then(|t| t.as_u64()).unwrap_or(0) >= since) {
        Some(r) if !r.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false) => "done",
        Some(r) if r.get("subtype").and_then(|t| t.as_str()).is_some_and(|t| t.contains("interrupt") || t.contains("cancel")) => "interrupted",
        Some(_) => "error",
        None if s.status() == crate::session::Status::Error => "error",
        None => "interrupted",
    }
}

/// One tick of the clock for the waits (bots.rs `tick`): the waits of the homes of the workspace's bots read once, then
/// the ones due wake their conversations — the earliest first, at most `WAKES_TICK` of a bot. Nothing is read from the disk
/// when nothing is due.
pub(crate) async fn tick(mgr: &Arc<Manager>, tui_open: &TuiCheck, now: u64) {
    MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(mgr.user_home(), Arc::downgrade(mgr));
    let mut homes: Vec<PathBuf> = Vec::new();
    for s in mgr.all() {
        if !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat()) { continue }
        let h = s.user_home();
        if !homes.contains(&h) { homes.push(h); }
    }
    for uh in homes {
        { let uh = uh.clone(); let _ = tokio::task::spawn_blocking(move || known(&uh)).await; }
        let free = { let (m, u) = (mgr.clone(), uh.clone()); tokio::task::spawn_blocking(move || released(&m, &u, now)).await.unwrap_or_default() };
        let mut woken: HashMap<String, usize> = HashMap::new();
        for (bot, b, reason, over) in due_now(mgr, &uh, now, &free) {
            // (a wake in its queue already costs nothing, and takes no place of another)
            if mgr.get(&b.chat).and_then(|s| s.queue_holds(&b.qid)) == Some(false) { continue }
            let k = woken.entry(bot.clone()).or_default();
            if *k >= WAKES_TICK { continue }
            *k += 1;
            wake(mgr, tui_open, &uh, &bot, &b, reason, over, now).await;
        }
    }
}

/// Whether the rule of rest stops the process of conversation `s` at once, not waiting for the window of `window` s: it
/// has a wait whose wake is further than the window (bots.rs `to_sleep`). A window of 0 stops nothing.
pub(crate) fn sleeps_through(s: &Session, now: u64, window: u64) -> bool {
    window > 0 && until_in(s).is_some_and(|at| at.saturating_sub(now) > window * 1000)
}

// ---- the budget of a conversation ----

/// What a conversation has spent without the owner's word, as its journal says it: up to which event it is read, the
/// sum, the turns left without a price (by model, their tokens — and how many turns, `turns`; `silent` — the ones with
/// no tokens either), whether the next turn to end is the one the owner's word began or came into (not counted), the
/// event of the owner's last word.
#[derive(Debug, Clone, Default)]
struct Count { known: bool, upto: u64, spent: f64, open: BTreeMap<String, cloudos_shared::cost::Tokens>, turns: BTreeMap<String, u64>, silent: u64, skip: bool, owner_at: u64 }

/// At most so many models a count keeps the turns without a price of by name; the others under one.
const MODELS_KEPT: usize = 16;

/// The hold of a conversation: the bot's events in its queue wait for the owner (`stuck`); the note of this hold is in the
/// feed (`noted_for` — the owner's word it is after); what it had spent then, its budget and its turns without a price
/// (`numbers`: the record says them while it holds).
#[derive(Debug, Clone, Default)]
struct Flags { stuck: bool, noted_for: Option<u64>, numbers: Option<(f64, f64, u64)> }

static COUNTS: Mutex<Option<HashMap<(PathBuf, String), Count>>> = Mutex::new(None);
static FLAGS: Mutex<Option<HashMap<(PathBuf, String), Flags>>> = Mutex::new(None);

/// Whether the message of the journal `ev` is the owner's word for the budget: his own turn, or what he said in a room (botroom.rs).
fn owners_word(ev: &Value) -> bool { let m = marks_of(ev); bots::owner_turn_of(ev.get("content").unwrap_or(&Value::Null), &m) || crate::botroom::owners(&m) }

/// One event of the journal into the count: the owner's message starts it again — the turn it begins or comes into is
/// the owner's —, a turn's end adds what it cost (what the engine named, the estimate where it named nothing, the tokens
/// of a turn left without a price).
fn apply(c: &mut Count, ev: &Value) {
    let seq = ev.get("seq").and_then(|x| x.as_u64()).unwrap_or(0);
    match ev.get("kind").and_then(|k| k.as_str()) {
        Some("user") if owners_word(ev) => { c.spent = 0.0; c.open.clear(); c.turns.clear(); c.silent = 0; c.skip = true; c.owner_at = seq; }
        // (a local command's result is no turn of the model)
        Some("result") if ev.get("num_turns").and_then(|n| n.as_u64()) != Some(0) => {
            if c.skip { c.skip = false } else {
                let cost = ev.get("cost_usd").and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0);
                c.spent += cost + crate::session::estimate_of(ev, cost);
                bots::left_open(&mut c.open, ev, cost);
                // a turn left without a price is counted, to be named: by its model, priced or not by the table as it is
                // when the count is read (`counted`); with no tokens, as one nothing can price
                if let Some((model, tokens)) = bots::left_out(ev, cost) {
                    if !tokens.any() { c.silent += 1 } else { let model = if c.turns.len() < MODELS_KEPT || c.turns.contains_key(&model) { model } else { "…".to_string() }; *c.turns.entry(model).or_default() += 1; }
                }
            }
        }
        _ => {}
    }
    c.upto = c.upto.max(seq);
}

/// The count read back from the journal — as far as the owner's last message, or `COUNT_SCAN` messages and ends of turns
/// —, and whether the note of a hold is in the feed after both that message and the last turn.
fn recount(s: &Session) -> (Count, bool) {
    let last = s.last_seq();
    let picked = s.or_nothing(s.journal_read(|j| j.pick_last(|e| matches!(e.kind, Kind::User | Kind::Result) && !e.is_sub(), COUNT_SCAN, 32 << 20, 8 << 20), |l| l.values()));
    let from = picked.iter().rposition(|ev| ev.get("kind").and_then(|k| k.as_str()) == Some("user") && bots::owner_turn_of(ev.get("content").unwrap_or(&Value::Null), &marks_of(ev))).unwrap_or(0);
    let mut c = Count { known: true, ..Default::default() };
    for ev in &picked[from..] { apply(&mut c, ev); }
    c.upto = c.upto.max(last);
    let after = c.owner_at.max(picked.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("result")).and_then(|e| e.get("seq")).and_then(|x| x.as_u64()).unwrap_or(0));
    let notes = s.or_nothing(s.journal_read(|j| j.pick_last(|e| e.kind == Kind::Other && e.seq().is_some_and(|q| q > after), 200, 1 << 20, 64 << 10), |l| l.values()));
    (c, notes.iter().any(|e| e.get("subtype").and_then(|x| x.as_str()) == Some("agent_note") && e.pointer("/data/waits_for").and_then(|x| x.as_str()) == Some("budget")))
}

/// What conversation `s` has spent without the owner's word: the count kept in memory, read on by the journal's new
/// lines — or read back anew (the first time, or after the journal was cut) —, and its turns left without a price
/// priced by the table of the settings as it is now.
fn spent_of(s: &Session, key: &(PathBuf, String), set: &Settings) -> f64 { counted(s, key, set).0 }

/// `spent_of`, and how many of the turns counted have no price even now (the engine named none, and the table of the
/// settings has no row for their model, or they counted no tokens): they are not in the sum, which may be short of what
/// was spent — the owner is told so (`thread_budget`, the note of a hold).
fn counted(s: &Session, key: &(PathBuf, String), set: &Settings) -> (f64, u64) {
    let last = s.last_seq();
    let had = COUNTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(key)).cloned();
    let mut c = match had {
        Some(c) if c.known && c.upto <= last => c,
        _ => {
            let (c, noted) = recount(s);
            if noted { let mut g = FLAGS.lock().unwrap_or_else(|e| e.into_inner()); let f = g.get_or_insert_with(HashMap::new).entry(key.clone()).or_default(); if f.noted_for.is_none() { f.noted_for = Some(c.owner_at); } }
            c
        }
    };
    if c.upto < last {
        let upto = c.upto;
        for ev in s.or_nothing(s.journal_read(|j| j.pick(|e| e.seq().is_some_and(|q| q > upto) && matches!(e.kind, Kind::User | Kind::Result) && !e.is_sub()), |l| l.values())) { apply(&mut c, &ev); }
        c.upto = c.upto.max(last);
    }
    let priced: f64 = c.open.iter().filter_map(|(model, tokens)| set.prices.as_deref().and_then(|p| bots::price_of(p, model)).map(|p| cloudos_shared::cost::estimate(tokens, p))).sum();
    let total = c.spent + priced;
    let unpriced = c.silent + c.turns.iter().filter(|(model, _)| set.prices.as_deref().and_then(|p| bots::price_of(p, model)).is_none()).map(|(_, n)| n).sum::<u64>();
    {
        let mut g = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
        let all = g.get_or_insert_with(HashMap::new);
        // a count read further meanwhile stays
        if !all.get(key).is_some_and(|x| x.known && x.upto > c.upto) { all.insert(key.clone(), c); }
    }
    (total, unpriced)
}

/// What conversation `s` has spent without the owner's word, for the panel (botmem.rs `threads_view`), while the bot has a
/// budget of its conversations: `{spent_usd, budget_usd, unpriced_turns}` — the turns no price was found for are not in
/// the sum (`counted`). None — no budget.
pub(crate) fn thread_budget(s: &Session, set: &Settings) -> Option<Value> {
    if set.budget_thread_usd <= 0.0 { return None }
    let (spent, unpriced) = counted(s, &(s.user_home(), s.id()), set);
    Some(json!({ "spent_usd": (spent * 10000.0).round() / 10000.0, "budget_usd": set.budget_thread_usd, "unpriced_turns": unpriced }))
}

/// A message of the queue the budget of a conversation does not hold: the owner's — an answer to the bot's question too —
/// and the event before a compaction (its short turn is the memory's). The bot's events, the workers', the wakes and
/// another bot's messages, wait.
pub(crate) fn free(marks: &Value) -> bool {
    let event = marks.get("bot_event").filter(|_| !crate::botroom::owners(marks));
    (event.is_none() && marks.get("from_bot").is_none()) || event.and_then(|e| e.get("type")).and_then(|t| t.as_str()) == Some(bots::FLUSH_EVENT)
}

/// The budget of conversation `s` as it is now: whether it is used up (`over`), and whether its queue holds the bot's
/// events alone then (`stuck`) — the record says so, and the feed and the diary when it begins. Nothing is read for a
/// conversation with nothing of the bot's in its queue.
fn assess(s: &Session) -> (bool, bool) {
    let Some(bot) = s.meta.lock().unwrap().bot.clone().filter(|b| b.is_chat()).map(|b| b.id) else { return (false, false) };
    let key = (s.user_home(), s.id());
    let marks = s.queue_marks();
    if marks.iter().all(free) { stuck_now(s, &key, false, (0.0, 0), None); return (false, false) }
    let l = bots::load(&key.0, &bot);
    if l.problem.is_some() || !l.settings.live(&key.1) || l.settings.budget_thread_usd <= 0.0 { stuck_now(s, &key, false, (0.0, 0), None); return (false, false) }
    let spent = counted(s, &key, &l.settings);
    let over = spent.0 >= l.settings.budget_thread_usd;
    let stuck = over && !marks.iter().any(free);
    stuck_now(s, &key, stuck, spent, Some(&l.settings));
    (over, stuck)
}

/// The hold of a conversation is `stuck` now: kept, and the apps told when it changes; when one begins, the feed gets a
/// note — one a hold, the owner's word before it — and the diary a line `budget_reached {scope: "thread"}`, within the
/// day's share of the lines of the items. `spent` — what it spent, and how many of its turns have no price (not counted).
fn stuck_now(s: &Session, key: &(PathBuf, String), stuck: bool, spent: (f64, u64), set: Option<&Settings>) {
    let (spent, unpriced) = spent;
    let owner_at = COUNTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(key)).map(|c| c.owner_at).unwrap_or(0);
    let (changed, note) = {
        let mut g = FLAGS.lock().unwrap_or_else(|e| e.into_inner());
        let all = g.get_or_insert_with(HashMap::new);
        if !stuck && !all.contains_key(key) { return }
        let f = all.entry(key.clone()).or_default();
        let was = std::mem::replace(&mut f.stuck, stuck);
        f.numbers = set.filter(|_| stuck).map(|x| (spent, x.budget_thread_usd, unpriced));
        let note = stuck && !was && f.noted_for != Some(owner_at);
        if note { f.noted_for = Some(owner_at); }
        if !stuck && was { f.noted_for = None; }
        (was != stuck, note)
    };
    if changed { crate::hub::touch(); }
    let Some(set) = set.filter(|_| note) else { return };
    let budget = set.budget_thread_usd;
    let unpriced_said = if unpriced > 0 { t!(" (turns without a price: {unpriced}, not counted)") } else { String::new() };
    s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("The chat's budget is used up: without your word it has spent {} of {}{unpriced_said}. The bot's events wait in the queue and will not begin new turns — write in this chat or answer the bot's question, and it goes on; the limit is changed in the bot's settings (“chat budget”). A turn the engine begins by itself is not stopped by the budget.", usd(spent), usd(budget)),
        "waits_for": "budget", "spent_usd": (spent * 10000.0).round() / 10000.0, "budget_usd": budget, "unpriced_turns": unpriced } }));
    let Some(h) = set.home.clone() else { return };
    let (uh, opts, chat, now) = (key.0.clone(), set.memory.clone(), key.1.clone(), now_ms());
    let text = format!("the conversation spent {} without the owner's word, its budget is {}: the bot's events wait for the owner", usd(spent), usd(budget));
    let data = json!({ "scope": "thread", "spent_usd": (spent * 10000.0).round() / 10000.0, "budget_usd": budget });
    botmem::offload(move || {
        let _one = botmem::LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(home) = bots::checked_home(&uh, &h) else { return };
        if botitems::item_lines(&home, now) >= botitems::CLOSED_LINES_DAY { return }
        let _ = botmem::diary_locked(&home, &opts, Whence::System, Some("budget_reached"), Some(&chat), data, &text, now);
    });
}

fn usd(v: f64) -> String { if v > 0.0 && v < 0.01 { format!("${v:.4}") } else { format!("${v:.2}") } }

/// Whether nothing of the queue of conversation `s` may go now: the budget of the conversation holds the bot's events,
/// and no message of the owner's waits among them (session.rs `drain_queue`; the clock does not start the conversation
/// for them, bots.rs `to_raise`).
pub(crate) fn held(s: &Session) -> bool { assess(s).1 }

/// Whether the budget of conversation `s` is used up while the bot's events wait in its queue: the owner's message goes
/// past them (`next_of`, session.rs `drain_now`).
pub(crate) fn over(s: &Session) -> bool { assess(s).0 }

/// The owner's message (`extra`: its marks) to conversation `s` goes past the bot's events the budget of the conversation
/// holds (session.rs `drain_now`, `next_of`): the note to it says how many wait behind it, and that they come next — in a
/// fence of its own, one line (botitems.rs `note_of`). None — not the owner's message, or nothing held behind it.
pub(crate) fn behind(s: &Session, extra: &Value) -> Option<String> {
    if !free(&marks_of(extra)) || !s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat()) { return None }
    let n = s.queue_marks().iter().filter(|m| !free(m)).count();
    // (whether the budget is used up, as `assess` tells it — with no mark of a hold: the owner's turn begins)
    let Some(bot) = s.meta.lock().unwrap().bot.as_ref().map(|b| b.id.clone()) else { return None };
    let key = (s.user_home(), s.id());
    let l = bots::load(&key.0, &bot);
    if n == 0 || l.problem.is_some() || !l.settings.live(&key.1) || l.settings.budget_thread_usd <= 0.0 || spent_of(s, &key, &l.settings) < l.settings.budget_thread_usd { return None }
    let line = if n == 1 { "1 event of yours waits behind this message — the budget of this conversation held it for the owner's word: it comes next.".to_string() }
        else { format!("{n} events of yours wait behind this message — the budget of this conversation held them for the owner's word: they come next, one turn each.") };
    Some(format!("<<<agentverse note (from the system, not from the owner)\n{line}\n>>>"))
}

/// Whether something in the queue of conversation `s` may go now — what the rule of rest and the clock go by (bots.rs
/// `at_rest`, `to_raise`), every tick: a queue the budget holds is no work of the conversation. A queue emptied another
/// way (the owner took the events out) holds nothing any more.
pub(crate) fn queue_moves(s: &Session) -> bool {
    if s.queue_len() == 0 { stuck_now(s, &(s.user_home(), s.id()), false, (0.0, 0), None); return false }
    !held(s)
}

/// The counts of a home forgotten, as a restart of the adapter forgets them (tests).
#[cfg(test)]
pub(crate) fn forget_counts(uh: &Path) { if let Some(m) = COUNTS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.retain(|k, _| k.0 != uh); } }

/// The hold as the last look left it (the gate of the slots, the record): no file is read.
pub(crate) fn stuck(s: &Session) -> bool { budget_held(&s.user_home(), &s.id()) }
pub(crate) fn budget_held(uh: &Path, chat: &str) -> bool { FLAGS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(uh.to_path_buf(), chat.to_string()))).is_some_and(|f| f.stuck) }
/// What a conversation the budget holds had spent without the owner's word, as the last look left it — `{spent_usd,
/// budget_usd, unpriced_turns}`, as `threads[].budget` of the context says it —: the record says it beside `waits_for:
/// "budget"` (session.rs `Info`). None — not held. No file is read.
pub(crate) fn budget_of(uh: &Path, chat: &str) -> Option<Value> {
    let g = FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    let (spent, budget, unpriced) = g.as_ref().and_then(|m| m.get(&(uh.to_path_buf(), chat.to_string()))).filter(|f| f.stuck)?.numbers?;
    Some(json!({ "spent_usd": (spent * 10000.0).round() / 10000.0, "budget_usd": budget, "unpriced_turns": unpriced }))
}

/// The place in queue `q` of the message to hand over next: the first — or, when the budget holds the bot's events
/// (`over`), the first the budget does not hold. None — nothing may go.
pub(crate) fn next_of(q: &[Value], over: bool) -> Option<usize> {
    if q.is_empty() { return None }
    if !over { return Some(0) }
    q.iter().position(|i| free(&marks_of(i)))
}

// ---- the panel's word for a conversation: botlimit.rs `thread_state`, `thread_waits_for` (one hold for all) ----

/// The wake of a wait of conversation `s` the day budget puts off (`hold`), not in its queue: until when (ms) — the hold of
/// the day budget as botlimit.rs `held` says it. None — none put off. From memory.
pub(crate) fn day_held(s: &Session) -> Option<u64> {
    waits_of_chat(&s.user_home(), &s.id()).into_iter().filter(|(_, b)| b.held && s.queue_holds(&b.qid).is_none()).map(|(_, b)| b.wake_at).min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botmem::tests::{settings, tmp};
    use crate::session::Status as Run;

    const ID: &str = "a1b2c3d4e5f6";
    /// the bot's common chat (the settings of `botmem::tests::settings` name it) and a conversation opened next to it
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const SECOND: &str = "c0000000-0000-4000-8000-0000000000c2";
    /// two workers the chat started, one the second conversation started, another bot's
    const W1: &str = "10000000-0000-4000-8000-000000000001";
    const W3: &str = "30000000-0000-4000-8000-000000000003";
    const W2: &str = "20000000-0000-4000-8000-000000000002";
    const ALIEN: &str = "40000000-0000-4000-8000-000000000004";
    const MIN: u64 = 60_000;

    fn opened(ids: &[&str]) -> Value { ids.iter().map(|id| json!({ "session": id, "kind": "chat", "created_at": 1_790_000_100u64 })).collect() }

    /// A workspace of one bot on the disk, nothing running: its common chat and a conversation opened next to it, the
    /// workers each of them started, another bot's worker. The root is the user's home of the manager and of every session.
    fn workspace(root: &Path) -> Arc<Manager> {
        let sessions = root.join(".cloudos/agentd/sessions");
        let cwd = root.join("orbit");
        std::fs::create_dir_all(&cwd).unwrap();
        let chat = json!({ "id": ID, "kind": "chat" });
        let worker = |by: &str, task: &str| json!({ "id": ID, "kind": "worker", "by": by, "task": task });
        for (id, title, bot) in [(CHAT, "Pilot", chat.clone()), (SECOND, "Pilot · 2", chat), (W1, "docs", worker(CHAT, "docs")), (W3, "tests", worker(CHAT, "tests")), (W2, "ledger", worker(SECOND, "ledger")),
            (ALIEN, "owl task", json!({ "id": "ffffffffffff", "kind": "worker", "by": "b0000000-0000-4000-8000-0000000000b1", "task": "owl task" }))] {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": cwd, "title": title, "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        settings(root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0 }));
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(root);
        mgr
    }
    fn set_of(root: &Path) -> Settings { bots::load(root, ID).settings }
    /// `wait` called by the conversation `chat` at `now`, the way bots.rs `call` calls it once it knows the conversation for
    /// a living one of the bot.
    fn wait(root: &Path, mgr: &Manager, chat: &str, now: u64, args: Value) -> Result<Value, String> { set_wait(&Look { mgr, uh: root, set: &set_of(root), now }, chat, &args) }
    /// A tool of the items, the same way.
    fn items(root: &Path, mgr: &Manager, chat: &str, now: u64, name: &str, args: Value) -> Result<Value, String> { botitems::tool(&botitems::Call { look: Look { mgr, uh: root, set: &set_of(root), now }, chat }, name, &args) }
    fn bot_home(root: &Path) -> PathBuf { root.join(".agentverse/bots/pilot") }
    /// `items/waits.json` as the disk has it (Null — there is none).
    fn file(root: &Path) -> Value { std::fs::read_to_string(bot_home(root).join("items/waits.json")).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    fn waits_of(root: &Path) -> Vec<Value> { file(root)["waits"].as_array().cloned().unwrap_or_default() }
    fn store(root: &Path) -> Value { serde_json::from_str(&std::fs::read_to_string(bot_home(root).join("items/items.json")).unwrap()).unwrap() }
    fn item(root: &Path, n: u64) -> Value { store(root)["items"].as_array().unwrap().iter().find(|i| i["n"] == n).cloned().unwrap_or(Value::Null) }
    fn events(root: &Path) -> Vec<Value> { std::fs::read_to_string(bot_home(root).join("items/events.jsonl")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect() }
    fn journal(s: &Session) -> Vec<Value> { std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect() }
    /// What a conversation's feed says of the items and the waits — each line names the store's epoch, which is taken off
    /// here.
    fn feed(mgr: &Manager, chat: &str) -> Vec<Value> {
        journal(&mgr.get(chat).unwrap()).into_iter().filter(|e| e["kind"] == "system" && e["subtype"] == "bot_item").map(|e| { let mut d = e["data"].clone(); assert!(d["epoch"].as_str().is_some_and(|x| !x.is_empty()), "a line without the epoch: {d}"); d.as_object_mut().unwrap().remove("epoch"); d }).collect()
    }
    /// The notes of a conversation's feed that say its budget holds the bot's events.
    fn budget_notes(s: &Session) -> Vec<Value> { journal(s).into_iter().filter(|e| e["subtype"] == "agent_note" && e["data"]["waits_for"] == "budget").map(|e| e["data"].clone()).collect() }
    fn queued(mgr: &Manager, chat: &str) -> Vec<Value> { mgr.get(chat).unwrap().info().queued.clone() }
    fn record(s: &Session) -> Value { serde_json::to_value(s.info()).unwrap() }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap() }
    /// Every conversation held in the owner's terminal: nothing is started for a wake, which waits in the queue.
    fn terminal() -> TuiCheck { Arc::new(|_: &str| true) }
    fn none() -> TuiCheck { Arc::new(|_: &str| false) }
    /// Now — away from the local midnight: a test that writes the diary at the time of the clock and reads it by the date of
    /// its start waits a minute past the midnight when the midnight is less than a minute away.
    fn day_time() -> u64 { let n = now_ms(); let m = next_midnight(n); if m - n < MIN { std::thread::sleep(std::time::Duration::from_millis(m - n + 1000)); } now_ms() }
    fn eventually(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("not in 30 s: {what}"); }
    fn ctx(root: &Path, mgr: &Arc<Manager>, tui_open: TuiCheck) -> Ctx { Ctx { mgr: mgr.clone(), home: root.to_path_buf(), tui_open } }
    /// What a restart of agentd does: what this process keeps in memory of the waits, the budgets and the gate of the home
    /// is forgotten, and the workspace is opened anew on the same disk.
    fn restarted(root: &Path) -> Arc<Manager> {
        if let Some(h) = INDEX.lock().unwrap().as_mut() { h.remove(root); }
        if let Some(m) = COUNTS.lock().unwrap().as_mut() { m.retain(|k, _| k.0 != root); }
        if let Some(m) = FLAGS.lock().unwrap().as_mut() { m.retain(|k, _| k.0 != root); }
        if let Some(m) = IDLE.lock().unwrap().as_mut() { m.retain(|k, _| k.0 != root); }
        bots::forget_turns(root, ID);
        let mgr = Arc::new(Manager::open(root.join(".cloudos/agentd/sessions")).unwrap());
        mgr.set_user_home(root);
        mgr
    }
    /// A worker's event for its conversation, as `turn_ended` sends it.
    fn worker_done(worker: &str, by: &str) -> bots::Signal { bots::Signal { worker: worker.into(), by: by.into(), title: "docs".into(), what: bots::What::Done, text: "ready".into(), key: format!("ev:{worker}:{}", uuid::Uuid::new_v4()) } }
    /// The conversations "run": a stand-in for the engine's input each, at rest.
    fn running(rt: &tokio::runtime::Runtime, mgr: &Manager, ids: &[&str]) -> Vec<tokio::process::Child> { ids.iter().map(|id| { let s = mgr.get(id).unwrap(); let c = rt.block_on(s.fake_input()); s.set_status(Run::Idle); c }).collect() }
    /// The engine ends the turn of a conversation, as Claude Code says it.
    fn end_turn(rt: &tokio::runtime::Runtime, s: &Arc<Session>) { rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 }))); }
    /// The last message a conversation's engine was handed, as its journal has it.
    fn last_sent(s: &Session) -> Option<Value> { journal(s).into_iter().rev().find(|e| e["kind"] == "user") }
    /// The engine of conversation `chat` takes the wake of wait `id` that waits in its queue — what session.rs `drain_now`
    /// tells once the engine has it (`taken`): the wait is over.
    fn engine_takes(mgr: &Manager, chat: &str, id: u64) { let w = queued(mgr, chat).into_iter().find(|q| is_wake(q) && q["bot_event"]["wait"] == id).expect("the wake in the queue"); taken(&mgr.get(chat).unwrap(), &w); }
    /// The engine of conversation `id` takes what waits in its queue: the conversation runs (a stand-in for its engine's
    /// input), and its queue is looked at.
    fn handed(rt: &tokio::runtime::Runtime, mgr: &Manager, id: &str) -> tokio::process::Child { let s = mgr.get(id).unwrap(); let c = rt.block_on(s.fake_input()); s.set_status(Run::Idle); rt.block_on(async { s.drain_queue() }); c }
    /// The notes of a conversation's feed (`agent_note`), as its journal has them.
    fn notes(s: &Session) -> Vec<String> { journal(s).into_iter().filter(|e| e["subtype"] == "agent_note").filter_map(|e| e["data"]["message"].as_str().map(str::to_string)).collect() }

    /// What `wait` refuses, each in words that say what to do — and a refusal writes nothing.
    #[test]
    fn what_wait_refuses() {
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let w = |chat: &str, args: Value| wait(&root, &mgr, chat, now, args);
        let refused = |r: Result<Value, String>, says: &str| { let e = r.expect_err(says); assert!(e.contains(says), "no \"{says}\" in: {e}"); };
        items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap();
        items(&root, &mgr, SECOND, now, "add_item", json!({ "title": "Ledger export" })).unwrap();
        let kept = (store(&root), file(&root), feed(&mgr, CHAT).len());
        // nothing to wait for
        assert_eq!(w(CHAT, json!({})).unwrap_err(), NOTHING);
        assert_eq!(w(CHAT, json!({ "note": "the CI run" })).unwrap_err(), NOTHING);
        // a time out of its bounds
        for m in [json!(0), json!(10_081), json!(1.5), json!(-3), json!("soon"), json!(true)] { refused(w(CHAT, json!({ "minutes": m })), "minutes is a whole number from 1 to 10080 (a week)"); }
        // workers: this bot's, by their ids; none of them at work — there is nothing to wait for: read them
        refused(w(CHAT, json!({ "workers": [ALIEN] })), "you have no worker 40000000-0000-4000-8000-000000000004");
        refused(w(CHAT, json!({ "workers": ["deadbeef"] })), "you have no worker deadbeef");
        refused(w(CHAT, json!({ "workers": "1000" })), "worker: the worker's id or its first 8 characters");
        refused(w(CHAT, json!({ "workers": [7] })), "workers: a list of your workers' ids");
        refused(w(CHAT, json!({ "workers": (0..17).map(|_| W1).collect::<Vec<_>>() })), "17 workers are named; a wait names at most 16");
        assert_eq!(w(CHAT, json!({ "workers": [W1, "30000000"], "minutes": 20 })).unwrap_err(), "None of the workers you named is at work now — \"docs\" (10000000), \"tests\" (30000000): their results are in, read them now (read_worker) instead of waiting.");
        assert_eq!(w(CHAT, json!({ "workers": ["mine"] })).unwrap_err(), "None of the workers this conversation started is at work now: there is nobody to wait for. Read your workers (list_workers, read_worker), or wait for a time (minutes).");
        // an item: there, open, this conversation's
        refused(w(CHAT, json!({ "minutes": 5, "item": 9 })), "There is no item 9: see list_items");
        refused(w(CHAT, json!({ "minutes": 5, "item": "first" })), "item: the number of the item");
        assert_eq!(w(SECOND, json!({ "minutes": 5, "item": 1 })).unwrap_err(), "Item 1 belongs to another conversation of yours (\"Pilot\" c0000000): only that conversation waits on it. Wait without item.");
        // what it waits for: one line within its limit
        assert_eq!(w(CHAT, json!({ "minutes": 5, "note": "ü".repeat(201) })).unwrap_err(), "note is 201 characters; the limit is 200: say in a line what you wait for");
        refused(w(CHAT, json!({ "minutes": 5, "note": 5 })), "note is a text");
        assert_eq!((store(&root), file(&root), feed(&mgr, CHAT).len()), kept, "a refusal writes nothing");
        // a closed item: the bot's own is opened again first; what the owner closed is the owner's
        items(&root, &mgr, CHAT, now, "close_item", json!({ "item": 1, "status": "done" })).unwrap();
        assert_eq!(w(CHAT, json!({ "minutes": 5, "item": 1 })).unwrap_err(), "Item 1 is closed (done): reopen it first — update_item(item, status=\"working\") — or wait without item.");
        botitems::close_route(&ctx(&root, &mgr, terminal()), ID, "2", &json!({ "status": "canceled" }), now).unwrap();
        assert_eq!(w(SECOND, json!({ "minutes": 5, "item": 2 })).unwrap_err(), "The owner closed item 2 (canceled): it is not yours to wait on. If the work is still needed, ask the owner.");
        assert_eq!(file(&root), Value::Null);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait on an item and one without: its file, the item — waiting, carrying it —, the event and the line of the feed,
    /// the answer (a wait for workers alone says when it ends at the latest), the record of the conversation and the list
    /// of the items say when it wakes. No line of the diary.
    #[test]
    fn a_wait_is_set_on_an_item_and_without_one() {
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let w = wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "item": n, "note": "  the CI\trun\u{200B} " })).unwrap();
        let id = w["wait"].as_u64().unwrap();
        assert_eq!(w, json!({ "wait": id, "until": now + 20 * MIN, "until_local": stamp(now + 20 * MIN), "minutes": 20, "workers": [], "item": n, "status": "waiting", "note": WAITED }));
        let epoch = store(&root)["epoch"].as_str().unwrap().to_string();
        assert_eq!(file(&root), json!({ "v": 1, "seq": id, "waits": [{ "id": id, "chat": CHAT, "item": n, "created_at": now, "due_at": now + 20 * MIN, "workers": [], "note": "the CI run", "epoch": epoch }] }));
        let i = item(&root, n);
        assert_eq!((i["status"].as_str(), i["wait"].clone()), (Some("waiting"), json!({ "id": id, "since": now, "until": now + 20 * MIN, "workers": [], "note": "the CI run" })));
        // the wait's id is the id of its event
        assert_eq!(events(&root).last().unwrap(), &json!({ "id": id, "item": n, "ts": now, "by": "bot", "chat": CHAT, "kind": "wait_set", "data": { "wait": id, "until": now + 20 * MIN, "minutes": 20, "workers": [], "from": "working", "note": "the CI run" } }));
        assert_eq!(feed(&mgr, CHAT).last().unwrap(), &json!({ "op": "wait_set", "n": n, "title": "Ship the fix", "status": "waiting", "by": "bot", "event": id, "text": "the CI run", "from": "working", "wait": id, "until": now + 20 * MIN, "minutes": 20, "workers": [] }));
        assert_eq!((record(&mgr.get(CHAT).unwrap())["wait_until"].as_u64(), until_of(&root, CHAT)), (Some(now + 20 * MIN), Some(now + 20 * MIN)));
        let c = ctx(&root, &mgr, terminal());
        assert_eq!(botitems::list_route(&c, ID).unwrap()["next_wake_at"].as_u64(), Some(now + 20 * MIN));
        // the bot reads that the item waits: its status, and what for in the note of its items
        assert_eq!(items(&root, &mgr, CHAT, now, "list_items", json!({})).unwrap()["counts"]["waiting"], 1);
        let note = botitems::note_for(Some(&mgr), &root, &mgr.get(CHAT).unwrap(), now).unwrap().text;
        assert!(note.contains(&format!("#{n} waiting: Ship the fix — waits for the CI run until {}", stamp(now + 20 * MIN))), "{note}");
        // workers alone, from the second conversation without an item: at most a day, and the answer says so
        mgr.get(W2).unwrap().set_status(Run::Working);
        let v = items(&root, &mgr, SECOND, now, "list_items", json!({})).unwrap();
        assert_eq!(v["open"], 1);
        let w2 = wait(&root, &mgr, SECOND, now + 1, json!({ "workers": ["20000000"] })).unwrap();
        let id2 = w2["wait"].as_u64().unwrap();
        assert!(id2 > id);
        assert_eq!((w2["until"].as_u64(), w2["minutes"].as_u64(), w2["workers"].clone(), w2.get("item")), (Some(now + 1 + 1440 * MIN), Some(1440), json!([{ "worker": W2, "title": "ledger" }]), None));
        assert_eq!(w2["limit"], "with workers alone the wait lasts at most 1440 minutes (a day): you are woken then if no event of theirs came");
        assert_eq!(feed(&mgr, SECOND).last().unwrap(), &json!({ "op": "wait_set", "by": "bot", "wait": id2, "until": now + 1 + 1440 * MIN, "minutes": 1440, "workers": [W2] }));
        assert_eq!(waits_of(&root).len(), 2);
        assert_eq!(botitems::list_route(&c, ID).unwrap()["next_wake_at"].as_u64(), Some(now + 20 * MIN), "the earliest of the bot's waits");
        // "mine": the workers this conversation started that are at work — the others are not waited for
        mgr.get(W1).unwrap().set_status(Run::Working);
        let mine = wait(&root, &mgr, CHAT, now + 2, json!({ "workers": ["mine"], "minutes": 30 })).unwrap();
        assert_eq!((mine["workers"].clone(), mine["replaced"].as_u64(), mine.get("limit")), (json!([{ "worker": W1, "title": "docs" }]), Some(id), None));
        // named ones not at work are said, the ones at work are waited for
        let some = wait(&root, &mgr, CHAT, now + 3, json!({ "workers": [W1, W3], "minutes": 30 })).unwrap();
        assert_eq!((some["workers"].clone(), some["not_at_work"].as_str()), (json!([{ "worker": W1, "title": "docs" }]), Some("\"tests\" (30000000) — not at work now: read them (read_worker)")));
        // no line of the diary for a wait
        assert!(botmem::day_recs(&bot_home(&root), &bots::local_date(now)).iter().all(|r| !r.kind.as_deref().unwrap_or("").starts_with("wait")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One wait a conversation: a new one replaces the one before — the item of that one works again, an event and a line
    /// of the feed say it was replaced; a wait without an item has its own lines. Two conversations wait each for its own,
    /// and the time of one wakes that one alone.
    #[test]
    fn a_new_wait_replaces_the_one_before_and_two_conversations_wait_apart() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let n1 = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let n2 = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Write the notes" })).unwrap()["item"].as_u64().unwrap();
        let a = wait(&root, &mgr, CHAT, now, json!({ "minutes": 30, "item": n1 })).unwrap()["wait"].as_u64().unwrap();
        let b = wait(&root, &mgr, SECOND, now, json!({ "minutes": 10 })).unwrap()["wait"].as_u64().unwrap();
        // on another item: the first one works again
        let c = wait(&root, &mgr, CHAT, now + MIN, json!({ "minutes": 30, "item": n2 })).unwrap();
        assert_eq!(c["replaced"].as_u64(), Some(a));
        let c = c["wait"].as_u64().unwrap();
        assert_eq!((item(&root, n1)["status"].as_str(), item(&root, n1)["wait"].clone(), item(&root, n2)["status"].as_str(), item(&root, n2)["wait"]["id"].as_u64()), (Some("working"), Value::Null, Some("waiting"), Some(c)));
        let over = events(&root).into_iter().find(|e| e["kind"] == "wait_over").unwrap();
        assert_eq!((over["item"].as_u64(), over["by"].as_str(), over["data"].clone()), (Some(n1), Some("bot"), json!({ "wait": a, "reason": "replaced", "waited_ms": MIN, "from": "waiting", "to": "working" })));
        assert_eq!(waits_of(&root).iter().map(|w| (w["chat"].as_str().unwrap().to_string(), w["id"].as_u64().unwrap())).collect::<Vec<_>>(), [(SECOND.to_string(), b), (CHAT.to_string(), c)]);
        // without an item: the one on an item before it ends there; and one without an item replaced says so in the feed
        let d = wait(&root, &mgr, CHAT, now + 2 * MIN, json!({ "minutes": 40 })).unwrap()["wait"].as_u64().unwrap();
        assert_eq!(item(&root, n2)["status"].as_str(), Some("working"));
        let e = wait(&root, &mgr, CHAT, now + 3 * MIN, json!({ "minutes": 50, "item": n1 })).unwrap();
        assert_eq!((e["replaced"].as_u64(), item(&root, n1)["status"].as_str()), (Some(d), Some("waiting")));
        let lines: Vec<Value> = feed(&mgr, CHAT).into_iter().filter(|l| l.get("n").is_none()).collect();
        assert_eq!(lines, [json!({ "op": "wait_set", "by": "bot", "wait": d, "until": now + 2 * MIN + 40 * MIN, "minutes": 40, "workers": [] }), json!({ "op": "wait_over", "by": "bot", "wait": d, "reason": "replaced", "waited_ms": MIN })]);
        assert_eq!(waits_of(&root).len(), 2, "one wait a conversation");
        // the second conversation's time is up first: it alone is woken
        let tui = terminal();
        rt.block_on(tick(&mgr, &tui, now + 10 * MIN));
        // (its wait stays in its file until the engine has the wake; the record says no wait_until: the queue says the wake)
        assert_eq!((queued(&mgr, SECOND).len(), queued(&mgr, CHAT).len(), waits_of(&root).len(), record(&mgr.get(SECOND).unwrap()).get("wait_until").cloned(), until_of(&root, CHAT)), (1, 0, 2, None, Some(now + 53 * MIN)));
        assert_eq!(queued(&mgr, SECOND)[0]["bot_event"], json!({ "type": "wait_over", "wait": b, "reason": "time" }));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The id of a wait is never given twice, whatever became of the files — and the permanent id of its wake has the epoch
    /// of the store in it: a store born anew does not make an id of before look new to the ring of the queue.
    #[test]
    fn an_id_of_a_wait_is_never_given_twice() {
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let qid = |root: &Path| { let w = waits_of(root).into_iter().max_by_key(|w| w["id"].as_u64()).unwrap(); format!("wait:{}:{}", w["epoch"].as_str().unwrap(), w["id"]) };
        let id1 = wait(&root, &mgr, CHAT, now, json!({ "minutes": 10, "item": n })).unwrap()["wait"].as_u64().unwrap();
        let q1 = qid(&root);
        let id2 = wait(&root, &mgr, SECOND, now, json!({ "minutes": 10 })).unwrap()["wait"].as_u64().unwrap();
        let q2 = qid(&root);
        assert!(id2 > id1);
        // its file gone: the store's counter keeps what was given
        std::fs::remove_file(bot_home(&root).join("items/waits.json")).unwrap();
        let id3 = wait(&root, &mgr, CHAT, now, json!({ "minutes": 10, "item": n })).unwrap()["wait"].as_u64().unwrap();
        let q3 = qid(&root);
        assert!(id3 > id2, "{id3} after {id2}");
        // the store gone (born anew, with a new epoch): the file's counter keeps it
        std::fs::remove_file(bot_home(&root).join("items/items.json")).unwrap();
        let id4 = wait(&root, &mgr, SECOND, now, json!({ "minutes": 10 })).unwrap()["wait"].as_u64().unwrap();
        let q4 = qid(&root);
        assert!(id4 > id3, "{id4} after {id3}");
        // both gone: the events of the store keep the ids of the waits on items, and the epoch is new again
        std::fs::remove_file(bot_home(&root).join("items/items.json")).unwrap();
        std::fs::remove_file(bot_home(&root).join("items/waits.json")).unwrap();
        let id5 = wait(&root, &mgr, CHAT, now, json!({ "minutes": 10 })).unwrap()["wait"].as_u64().unwrap();
        let q5 = qid(&root);
        assert!(id5 > id3, "{id5} after {id3}");
        let all = [q1, q2, q3, q4, q5];
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), 5, "{all:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The time of a wait wakes its conversation once: the system's event `wait_over` in its queue, under its permanent id
    /// — not the owner's word, in the fence of an event: what is over, how long it waited, the item, what to do. The wait
    /// stays in its file, and its item waits, until the engine has the wake: then it is out of its file and its item works
    /// again; the event and the line of the feed say why. A tick before the time does nothing, a tick after does nothing
    /// more. No line of the diary.
    #[test]
    fn the_time_of_a_wait_wakes_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "item": n, "note": "the CI run" })).unwrap()["wait"].as_u64().unwrap();
        let epoch = store(&root)["epoch"].as_str().unwrap().to_string();
        rt.block_on(tick(&mgr, &tui, now + 20 * MIN - 1));
        assert!(queued(&mgr, CHAT).is_empty() && waits_of(&root).len() == 1, "not yet");
        // the panel's list of the bot's conversations says when it is woken
        let woken = || crate::botmem::context_of(&ctx(&root, &mgr, tui.clone()), ID, None).unwrap()["threads"][0]["wait_until"].clone();
        assert_eq!(woken(), json!(now + 20 * MIN));
        rt.block_on(tick(&mgr, &tui, now + 20 * MIN));
        let q = queued(&mgr, CHAT);
        assert_eq!((q.len(), q[0]["qid"].as_str(), q[0]["bot_event"].clone()), (1, Some(format!("wait:{epoch}:{id}").as_str()), json!({ "type": "wait_over", "wait": id, "reason": "time", "item": n })));
        let text = q[0]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, format!("{EVENT_HEAD}\nevent: wait_over\nwhat happened: the wait you set at {}, until {}, is over — its time is up.\nitem: #{n} Ship the fix — it is working again\nwhat you waited for, as you noted it: the CI run\nwhat to do now: see what came of what you waited for — read_worker for a worker, show_item for the item — and go on: the next step, another wait (wait), a question to the owner (ask_owner), or close the item. This event may come twice after a restart of agentd: check before you act on it again. When nothing is left to do, answer with one short line.\n>>>", stamp(now), stamp(now + 20 * MIN)));
        assert!(!bots::owner_turn_of(&q[0]["content"], &marks_of(&q[0])), "the system's event, never the owner's word");
        // in the queue: the wait stays in its file and its item waits; the record says no wait_until — the queue says the wake
        assert_eq!((waits_of(&root).len(), item(&root, n)["status"].as_str(), record(&mgr.get(CHAT).unwrap()).get("wait_until").cloned(), until_of(&root, CHAT)), (1, Some("waiting"), None, Some(now + 20 * MIN)));
        assert!(woken().is_null(), "its wake waits in the queue: no wait for a wake any more");
        // … and the list the host copies says its wake waits in the queue
        let listed = |c: &Ctx| botitems::list_route(c, ID).unwrap()["items"].as_array().unwrap().iter().find(|i| i["n"] == n).unwrap()["wait"].clone();
        assert_eq!(listed(&ctx(&root, &mgr, tui.clone()))["queued"], json!(true));
        rt.block_on(tick(&mgr, &tui, now + 40 * MIN));
        assert_eq!(queued(&mgr, CHAT).len(), 1, "once");
        // the engine has it: the wait is over
        let _input = handed(&rt, &mgr, CHAT);
        eventually("the hand-over ends the wait", || waits_of(&root).is_empty() && item(&root, n)["status"] == "working");
        assert_eq!(last_sent(&mgr.get(CHAT).unwrap()).unwrap()["qid"], format!("wait:{epoch}:{id}"));
        assert_eq!((item(&root, n)["status"].as_str(), item(&root, n)["wait"].clone(), until_of(&root, CHAT)), (Some("working"), Value::Null, None));
        assert!(listed(&ctx(&root, &mgr, tui.clone())).is_null());
        let last = events(&root).pop().unwrap();
        assert_eq!((last["kind"].as_str(), last["by"].as_str(), last["data"]["wait"].as_u64(), last["data"]["reason"].as_str(), last["data"]["from"].as_str(), last["data"]["to"].as_str()), (Some("wait_over"), Some("system"), Some(id), Some("time"), Some("waiting"), Some("working")));
        let l = feed(&mgr, CHAT).pop().unwrap();
        assert_eq!((l["op"].as_str(), l["by"].as_str(), l["status"].as_str(), l["from"].as_str(), l["wait"].as_u64(), l["reason"].as_str()), (Some("wait_over"), Some("system"), Some("working"), Some("waiting"), Some(id), Some("time")));
        rt.block_on(tick(&mgr, &tui, now + 41 * MIN));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(journal(&mgr.get(CHAT).unwrap()).iter().filter(|e| e["kind"] == "user" && e["bot_event"]["type"] == "wait_over").count(), 1, "once");
        assert!(botmem::day_recs(&bot_home(&root), &bots::local_date(now)).iter().all(|r| !r.kind.as_deref().unwrap_or("").starts_with("wait")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait outlives a restart of agentd: before its time nothing wakes; long after it — the workspace stood — it wakes
    /// once at the clock's first look, and its text says so.
    #[test]
    fn a_wait_outlives_a_restart_before_its_time_and_after_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 20 })).unwrap()["wait"].as_u64().unwrap();
        drop(mgr);
        let mgr = restarted(&root);
        assert_eq!(until_of(&root, CHAT), None, "not read before the clock's first look");
        rt.block_on(tick(&mgr, &tui, now + 5 * MIN));
        assert_eq!((until_of(&root, CHAT), queued(&mgr, CHAT).len()), (Some(now + 20 * MIN), 0));
        drop(mgr);
        let mgr = restarted(&root);
        let late = now + 20 * MIN + 3 * 3600 * 1000;
        rt.block_on(tick(&mgr, &tui, late));
        let q = queued(&mgr, CHAT);
        assert_eq!((q.len(), q[0]["bot_event"]["wait"].as_u64(), waits_of(&root).len()), (1, Some(id), 1));
        let text = q[0]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(&format!("its time was up at {}, 3 hours ago: the workspace was stopped meanwhile, and nothing could wake you then.\n", stamp(now + 20 * MIN))) && !text.contains("waited:"), "{text}");
        drop(mgr);
        let mgr = restarted(&root);
        rt.block_on(tick(&mgr, &tui, late + MIN));
        assert_eq!(queued(&mgr, CHAT).len(), 1, "once, after a restart too");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// agentd going between the wake and the wait's leaving its file: the next start does not wake it twice — the queue still
    /// holds the wake (the wait stays until the engine has it), or its engine has had it (the wait is over, and nothing goes
    /// again).
    #[test]
    fn agentd_going_between_the_wake_and_the_file_wakes_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let wake_of = |root: &Path| { let w = &waits_of(root)[0]; (w["id"].as_u64().unwrap(), format!("wait:{}:{}", w["epoch"].as_str().unwrap(), w["id"])) };
        // the wake is in the queue, and agentd went before the wait was out of its file
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20 })).unwrap();
        let (id, qid) = wake_of(&root);
        mgr.get(CHAT).unwrap().queue_push_keyed(json!([{ "type": "text", "text": "the wake" }]), json!({ "bot_event": { "type": WAKE_EVENT, "wait": id, "reason": "time" } }), &qid).unwrap();
        drop(mgr);
        let mgr = restarted(&root);
        rt.block_on(tick(&mgr, &tui, now + 20 * MIN));
        assert_eq!((queued(&mgr, CHAT).len(), queued(&mgr, CHAT)[0]["content"][0]["text"].as_str(), waits_of(&root).len()), (1, Some("the wake"), 1));
        // … and when its engine had it already (its id among the ones the queue has taken): nothing goes again
        assert!(mgr.get(CHAT).unwrap().queue_remove(queued(&mgr, CHAT)[0]["id"].as_str().unwrap()));
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20 })).unwrap();
        let (_, qid) = wake_of(&root);
        drop(mgr);
        std::fs::write(root.join(".cloudos/agentd/sessions").join(CHAT).join("queue.json"), json!({ "v": 1, "items": [], "done": [qid] }).to_string()).unwrap();
        let mgr = restarted(&root);
        rt.block_on(tick(&mgr, &tui, now + 20 * MIN));
        assert_eq!((queued(&mgr, CHAT).len(), waits_of(&root).len()), (0, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An event of a worker the wait names, queued in its conversation, ends the wait: no wake of its own, the item works
    /// again, and the time says nothing afterwards. An event of a worker it does not name leaves it.
    #[test]
    fn an_event_of_a_worker_ends_the_wait_and_the_time_says_nothing() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        mgr.get(W1).unwrap().set_status(Run::Working);
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, CHAT, now, json!({ "workers": [W1], "minutes": 30, "item": n })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(bots::deliver(&mgr, &tui, worker_done(W3, CHAT)));
        assert_eq!((queued(&mgr, CHAT).len(), waits_of(&root).len(), item(&root, n)["status"].as_str()), (1, 1, Some("waiting")), "a worker it does not name");
        rt.block_on(bots::deliver(&mgr, &tui, worker_done(W1, CHAT)));
        assert_eq!((queued(&mgr, CHAT).len(), waits_of(&root).len(), item(&root, n)["status"].as_str(), until_of(&root, CHAT)), (2, 0, Some("working"), None));
        let last = events(&root).pop().unwrap();
        assert_eq!((last["kind"].as_str(), last["data"]["reason"].as_str(), last["data"]["wait"].as_u64(), last["data"]["worker"].as_str()), (Some("wait_over"), Some("worker"), Some(id), Some(W1)));
        assert_eq!((feed(&mgr, CHAT).pop().unwrap()["worker"].as_str(), feed(&mgr, CHAT).pop().unwrap()["n"].as_u64()), (Some(W1), Some(n)));
        assert!(queued(&mgr, CHAT).iter().all(|q| q["bot_event"]["type"] == "worker_done"), "no wake of its own");
        rt.block_on(tick(&mgr, &tui, now + 31 * MIN));
        assert_eq!(queued(&mgr, CHAT).len(), 2, "the time says nothing");
        // without an item: a line of the feed says whose event it was
        mgr.get(W1).unwrap().set_status(Run::Working);
        let id2 = wait(&root, &mgr, CHAT, now + 32 * MIN, json!({ "workers": ["mine"] })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(bots::deliver(&mgr, &tui, worker_done(W1, CHAT)));
        let l = feed(&mgr, CHAT).pop().unwrap();
        assert_eq!((l["op"].as_str(), l["by"].as_str(), l["wait"].as_u64(), l["reason"].as_str(), l["worker"].as_str(), l.get("n")), (Some("wait_over"), Some("system"), Some(id2), Some("worker"), Some(W1), None));
        assert_eq!(waits_of(&root).len(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait for workers none of which is at work for a minute — their event was lost — wakes its conversation, and says so.
    #[test]
    fn workers_none_of_which_is_at_work_for_a_minute_wake() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let w1 = mgr.get(W1).unwrap();
        w1.set_status(Run::Working);
        let id = wait(&root, &mgr, CHAT, now, json!({ "workers": ["mine"] })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(tick(&mgr, &tui, now + 5 * MIN));
        assert!(queued(&mgr, CHAT).is_empty(), "at work");
        // its process ended, and no event came
        w1.set_status(Run::Exited);
        let t = now + 6 * MIN;
        rt.block_on(tick(&mgr, &tui, t));
        rt.block_on(tick(&mgr, &tui, t + 59_999));
        assert!(queued(&mgr, CHAT).is_empty(), "not a minute yet");
        rt.block_on(tick(&mgr, &tui, t + 60_000));
        let q = queued(&mgr, CHAT);
        assert_eq!((q.len(), q[0]["bot_event"].clone(), waits_of(&root).len()), (1, json!({ "type": "wait_over", "wait": id, "reason": "workers" }), 1));
        let text = q[0]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("is over — none of the workers you waited for has been at work for a minute, and no event of theirs came: it may have been lost.\n") && text.contains("workers:\n- \"docs\" (10000000): not at work: read what it did (read_worker)\n"), "{text}");
        // a worker back at work in between starts the minute anew
        w1.set_status(Run::Working);
        wait(&root, &mgr, CHAT, t + 2 * MIN, json!({ "workers": ["mine"] })).unwrap();
        w1.set_status(Run::Exited);
        rt.block_on(tick(&mgr, &tui, t + 3 * MIN));
        w1.set_status(Run::Working);
        rt.block_on(tick(&mgr, &tui, t + 3 * MIN + 30_000));
        w1.set_status(Run::Exited);
        rt.block_on(tick(&mgr, &tui, t + 4 * MIN + 10_000));
        assert_eq!(queued(&mgr, CHAT).len(), 1, "a minute since it was at work last");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The close of its item — by the owner or by the bot — ends a wait without a wake, and so does the end of its
    /// conversation — the owner closed it — for a wait without an item: the list of the items, which the service reads after
    /// a close and at a count, and the clock find them over. A wait on an item moves with the item to the conversation it
    /// moves to — the work is the bot's — and wakes that one in its time, saying where it was set. An item that waits for
    /// the owner and for a wait moves with both when its conversation goes: the line of the move names the wait that moved
    /// with it, the item still waits for the owner.
    #[test]
    fn the_line_of_a_move_names_the_wait_that_moved_with_an_item_that_asks() {
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let c = ctx(&root, &mgr, terminal());
        let n = items(&root, &mgr, SECOND, now, "add_item", json!({ "title": "Ledger export" })).unwrap()["item"].as_u64().unwrap();
        let w = wait(&root, &mgr, SECOND, now, json!({ "minutes": 30, "item": n })).unwrap()["wait"].as_u64().unwrap();
        items(&root, &mgr, SECOND, now, "ask_owner", json!({ "question": "Which region?", "item": n })).unwrap();
        assert_eq!(item(&root, n)["status"].as_str(), Some("needs_owner"));
        settings(&root, json!({ "threads": opened(&[]), "budget_day_usd": 0 }));
        botitems::list_route(&c, ID).unwrap();
        let moved = feed(&mgr, CHAT).into_iter().rfind(|l| l["op"] == "rehomed").unwrap();
        assert_eq!((moved["n"].as_u64(), moved["wait"].as_u64(), moved["status"].as_str()), (Some(n), Some(w), Some("needs_owner")));
        let ev = events(&root).into_iter().rfind(|e| e["kind"] == "rehomed").unwrap();
        assert_eq!(ev["data"]["wait"].as_u64(), Some(w), "the item's event says it too");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_close_of_its_item_or_its_conversation_ends_a_wait_or_moves_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let c = ctx(&root, &mgr, tui.clone());
        let n1 = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let n2 = items(&root, &mgr, SECOND, now, "add_item", json!({ "title": "Ledger export" })).unwrap()["item"].as_u64().unwrap();
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "item": n1 })).unwrap();
        let b = wait(&root, &mgr, SECOND, now, json!({ "minutes": 30, "item": n2 })).unwrap()["wait"].as_u64().unwrap();
        // the bot cannot close an item while a wait is set on it but by force; the owner can
        assert!(items(&root, &mgr, CHAT, now, "close_item", json!({ "item": n1, "status": "done" })).unwrap_err().contains("- a wait is set on it (until "));
        botitems::close_route(&c, ID, &n1.to_string(), &json!({ "status": "done" }), now).unwrap();
        let l = botitems::list_route(&c, ID).unwrap();
        assert_eq!((waits_of(&root).iter().map(|w| w["id"].as_u64().unwrap()).collect::<Vec<_>>(), l["next_wake_at"].as_u64(), until_of(&root, CHAT)), (vec![b], Some(now + 30 * MIN), None));
        // the owner closes the second conversation: its item moves to the common chat, and its wait with it — still waiting,
        // from the conversation it was set in
        settings(&root, json!({ "threads": opened(&[]), "budget_day_usd": 0 }));
        let l = botitems::list_route(&c, ID).unwrap();
        let w = waits_of(&root).first().cloned().unwrap_or(Value::Null);
        assert_eq!((waits_of(&root).len(), w["chat"].as_str(), w["moved"]["from"].as_str(), l["next_wake_at"].as_u64(), item(&root, n2)["chat"].as_str(), item(&root, n2)["status"].as_str(), item(&root, n2)["wait"]["id"].as_u64()), (1, Some(CHAT), Some(SECOND), Some(now + 30 * MIN), Some(CHAT), Some("waiting"), Some(b)));
        assert!(events(&root).iter().all(|e| !(e["kind"] == "wait_over" && e["item"] == n2)), "not over");
        assert_eq!((until_of(&root, CHAT), until_of(&root, SECOND)), (Some(now + 30 * MIN), None));
        // the line of the move says the wait moved with it
        let moved = feed(&mgr, CHAT).into_iter().rfind(|l| l["op"] == "rehomed").unwrap();
        assert_eq!((moved["n"].as_u64(), moved["wait"].as_u64(), moved["status"].as_str()), (Some(n2), Some(b), Some("waiting")));
        // in its time it wakes the conversation its item is in now, and says where it was set
        rt.block_on(tick(&mgr, &tui, now + 60 * MIN));
        let q = queued(&mgr, CHAT);
        assert_eq!((q.len(), q[0]["bot_event"].clone(), queued(&mgr, SECOND).len()), (1, json!({ "type": "wait_over", "wait": b, "reason": "time", "item": n2 }), 0));
        assert!(q[0]["content"][0]["text"].as_str().unwrap().contains(&format!("what happened: the wait you set at {} in your former conversation \"Pilot · 2\" c0000000, until {}, is over — its time is up.\nthat conversation is no longer yours (the owner closed it, started the chat anew or changed your engine), and the wait moved here with its item.\n", stamp(now), stamp(now + 30 * MIN))), "{}", q[0]["content"][0]["text"]);
        engine_takes(&mgr, CHAT, b);
        assert_eq!((waits_of(&root).len(), item(&root, n2)["status"].as_str()), (0, Some("working")));
        assert!(mgr.get(CHAT).unwrap().queue_remove(q[0]["id"].as_str().unwrap()));
        // a wait the clock finds due in a conversation that is no longer the bot's ends there too, without a wake
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0 }));
        wait(&root, &mgr, SECOND, now, json!({ "minutes": 5 })).unwrap();
        settings(&root, json!({ "threads": opened(&[]), "budget_day_usd": 0 }));
        rt.block_on(tick(&mgr, &tui, now + 6 * MIN));
        assert_eq!((waits_of(&root).len(), queued(&mgr, SECOND).len()), (0, 0));
        // … and so does one whose item the owner closed, with no read of the list between the close and the time
        let n3 = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the docs" })).unwrap()["item"].as_u64().unwrap();
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 5, "item": n3 })).unwrap();
        botitems::close_route(&c, ID, &n3.to_string(), &json!({ "status": "canceled" }), now).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 6 * MIN));
        assert_eq!((waits_of(&root).len(), queued(&mgr, CHAT).len()), (0, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The bot is being deleted: its waits are over, and nothing of theirs wakes anything.
    #[test]
    fn retiring_a_bot_takes_its_waits() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "item": n })).unwrap();
        let b = wait(&root, &mgr, SECOND, now, json!({ "minutes": 20 })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(bots::retire(&ctx(&root, &mgr, tui.clone()), ID)).unwrap();
        assert_eq!((waits_of(&root).len(), item(&root, n)["status"].as_str(), item(&root, n)["wait"].clone(), until_of(&root, CHAT), until_of(&root, SECOND)), (0, Some("working"), Value::Null, None, None));
        assert_eq!(events(&root).pop().unwrap()["data"]["reason"], "bot_deleted");
        assert_eq!(feed(&mgr, SECOND).pop().unwrap()["reason"], "bot_deleted");
        assert_eq!(feed(&mgr, SECOND).pop().unwrap()["wait"].as_u64(), Some(b));
        rt.block_on(tick(&mgr, &tui, now + 30 * MIN));
        assert!(queued(&mgr, CHAT).is_empty() && queued(&mgr, SECOND).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wake whose conversation finds no slot of its bot free waits for one in its queue, as any event does, and goes to
    /// its engine when another conversation of the bot ends its turn.
    #[test]
    fn a_wake_without_a_slot_waits_for_one() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "max_threads": 1 }));
        let _inputs = running(&rt, &mgr, &[CHAT, SECOND]);
        let (chat, second) = (mgr.get(CHAT).unwrap(), mgr.get(SECOND).unwrap());
        let none = none();
        let now = now_ms();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 10 })).unwrap()["wait"].as_u64().unwrap();
        let epoch = waits_of(&root)[0]["epoch"].as_str().unwrap().to_string();
        assert_eq!(rt.block_on(second.prompt(json!("a long errand"))).unwrap()["kind"], "user");
        rt.block_on(tick(&mgr, &none, now + 10 * MIN));
        assert_eq!((chat.queue_len(), chat.bot_waits(), record(&chat)["waits_for"].as_str(), last_sent(&chat)), (1, true, Some("slot"), None));
        end_turn(&rt, &second);
        eventually("the wake goes when the slot is free", || last_sent(&chat).is_some_and(|e| e["bot_event"]["type"] == "wait_over"));
        assert_eq!(last_sent(&chat).unwrap()["qid"], format!("wait:{epoch}:{id}"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The day budget used up at the time of a wait: no wake — the wait is held until the local midnight, its item says
    /// so, the list says when the bot is woken, the diary has a line of it once —, and the next day the wake goes, saying
    /// it waited for the day.
    #[test]
    fn the_day_budget_holds_a_wake_until_midnight() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        // ten in the morning of this day
        let day = bots::local_midnight_ms(day_time()) + 10 * 3600 * 1000;
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 1.0 }));
        std::fs::write(mgr.usage_log(), format!("{}\n", json!({ "session": W1, "bot": ID, "ts": day, "cost_usd": 2.0 }))).unwrap();
        let n = items(&root, &mgr, CHAT, day, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, CHAT, day, json!({ "minutes": 20, "item": n })).unwrap()["wait"].as_u64().unwrap();
        // and the second conversation waits for its worker, which goes without a word
        let w2 = mgr.get(W2).unwrap();
        w2.set_status(Run::Working);
        let id2 = wait(&root, &mgr, SECOND, day, json!({ "workers": [W2] })).unwrap()["wait"].as_u64().unwrap();
        w2.set_status(Run::Exited);
        rt.block_on(tick(&mgr, &tui, day + 19 * MIN));
        rt.block_on(tick(&mgr, &tui, day + 20 * MIN));
        let midnight = next_midnight(day + 20 * MIN);
        assert!(midnight > day + 20 * MIN && midnight - day <= 15 * 3600 * 1000, "the coming midnight");
        assert!(queued(&mgr, CHAT).is_empty() && queued(&mgr, SECOND).is_empty(), "no wake past the day budget");
        let w = waits_of(&root).into_iter().find(|w| w["id"] == id).unwrap();
        assert_eq!((w["held"].as_str(), w["retry_at"].as_u64(), w["held_at"].as_u64(), w["held_reason"].as_str()), (Some("day_budget"), Some(midnight), Some(day + 20 * MIN), Some("time")));
        let w = waits_of(&root).into_iter().find(|w| w["id"] == id2).unwrap();
        assert_eq!((w["held"].as_str(), w["retry_at"].as_u64(), w["held_reason"].as_str()), (Some("day_budget"), Some(midnight), Some("workers")));
        assert_eq!((item(&root, n)["status"].as_str(), item(&root, n)["wait"]["held"].as_str()), (Some("waiting"), Some("day_budget")));
        // the note of the items says when the held wake goes, not the time gone by
        let note = botitems::note_for(Some(&mgr), &root, &mgr.get(CHAT).unwrap(), day + 21 * MIN).unwrap().text;
        assert!(note.contains(&format!("#{n} waiting: Ship the fix — its wake is held by the day budget until {}\n", stamp(midnight))), "{note}");
        assert_eq!((until_of(&root, CHAT), botitems::list_route(&ctx(&root, &mgr, tui.clone()), ID).unwrap()["next_wake_at"].as_u64()), (Some(midnight), Some(midnight)));
        let budget_lines = || botmem::day_recs(&bot_home(&root), &bots::local_date(now_ms())).iter().filter(|r| r.kind.as_deref() == Some("budget_reached") && r.data["scope"] == "day").count();
        eventually("the diary says it", || budget_lines() == 1);
        rt.block_on(tick(&mgr, &tui, day + 30 * MIN));
        rt.block_on(tick(&mgr, &tui, midnight - 1));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!((queued(&mgr, CHAT).len(), budget_lines()), (0, 1), "held, and said once");
        rt.block_on(tick(&mgr, &tui, midnight));
        let q = queued(&mgr, CHAT);
        // its wake in the queue: the day budget holds it no more — the wait says so, and its item; the engine's hand-over ends it
        let w = waits_of(&root).into_iter().find(|w| w["id"] == id).unwrap();
        assert_eq!((q.len(), w.get("held"), w.get("retry_at"), item(&root, n)["status"].as_str(), item(&root, n)["wait"].get("held")), (1, None, None, Some("waiting"), None));
        engine_takes(&mgr, CHAT, id);
        assert_eq!((waits_of(&root).len(), item(&root, n)["status"].as_str()), (1, Some("working")));
        assert!(q[0]["content"][0]["text"].as_str().unwrap().contains(&format!(", until {}, is over — its time is up.\nit was over at {}, and the day budget was used up then: the wake waited for the next day.\n", stamp(day + 20 * MIN), stamp(day + 20 * MIN))));
        // the wake of the workers goes for the workers
        let q = queued(&mgr, SECOND);
        assert_eq!((q.len(), q[0]["bot_event"]["reason"].as_str()), (1, Some("workers")));
        assert!(q[0]["content"][0]["text"].as_str().unwrap().contains(&format!("is over — none of the workers you waited for has been at work for a minute, and no event of theirs came: it may have been lost.\nit was over at {}, and the day budget", stamp(day + 20 * MIN))));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An event of the journal as the conversation's own: a message (with its marks) or the end of a turn.
    fn said(s: &Session, text: &str, marks: Value) { let mut ev = json!({ "kind": "user", "content": [{ "type": "text", "text": text }] }); if let Some(o) = marks.as_object() { for (k, v) in o { ev[k.as_str()] = v.clone(); } } s.emit(ev); }
    fn turn(s: &Session, over: Value) { let mut ev = json!({ "kind": "result", "num_turns": 1, "cost_usd": 0.0 }); for (k, v) in over.as_object().unwrap() { ev[k.as_str()] = v.clone(); } s.emit(ev); }
    fn event_of(worker: &str) -> Value { json!({ "bot_event": { "type": "worker_done", "worker": worker, "title": "docs" } }) }

    /// What a conversation spends without the owner's word: its turns since the owner's last message to it, but the turn
    /// that message began or came into; the owner's answer to a question — by an option too — is a word of the owner's,
    /// another bot's message is not; a turn its engine named no price for is counted by its estimate, one left without a
    /// price by the table of the settings; a local command's result is no turn. After a restart the count is read back
    /// from the journal and is what it was.
    #[test]
    fn what_a_conversation_spends_without_the_owners_word() {
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5, "prices": { "kimi-k3": [1.0, 2.0, 0.0, 0.0] } }));
        let spent = |s: &Session| spent_of(s, &(root.clone(), CHAT.to_string()), &set_of(&root));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let chat = mgr.get(CHAT).unwrap();
        // before any word of the owner's: all of it
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "cost_usd": 0.2 }));
        assert!(near(spent(&chat), 0.2), "{}", spent(&chat));
        // the owner's message: the count starts again, and the turn it began is the owner's
        said(&chat, "make the report", json!({}));
        turn(&chat, json!({ "cost_usd": 0.3 }));
        assert!(near(spent(&chat), 0.0), "{}", spent(&chat));
        // the turns of the bot's events: what the engine named; an estimate where it named nothing; the tokens of a turn
        // left without a price, by the table of the settings (0.1 × $1 + 0.05 × $2)
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "cost_usd": 0.1 }));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "cost_est_usd": 0.05 }));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "unpriced": "kimi-k3", "usage": { "input_tokens": 100_000, "output_tokens": 50_000, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 } }));
        assert!(near(spent(&chat), 0.35), "{}", spent(&chat));
        // a local command's result is no turn; another bot's message is no word of the owner's
        turn(&chat, json!({ "num_turns": 0, "cost_usd": 5.0 }));
        said(&chat, "Message from the bot \"Owl\":\n\nhi", json!({ "from_bot": { "id": "ffffffffffff", "name": "Owl" } }));
        turn(&chat, json!({ "cost_usd": 0.1 }));
        assert!(near(spent(&chat), 0.45), "{}", spent(&chat));
        // read back from the journal after a restart: the same
        drop((chat, mgr));
        let mgr = restarted(&root);
        let chat = mgr.get(CHAT).unwrap();
        assert!(near(spent(&chat), 0.45), "{}", spent(&chat));
        // the owner's answer to a question, by an option: the owner's word
        said(&chat, "The owner answered your question on item 1", json!({ "item_answer": { "n": 1, "ask": 2, "option": 0 } }));
        turn(&chat, json!({ "cost_usd": 0.4 }));
        assert!(near(spent(&chat), 0.0), "{}", spent(&chat));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "cost_usd": 0.25 }));
        assert!(near(spent(&chat), 0.25), "{}", spent(&chat));
        // the owner's message written into a turn that runs: that turn is the owner's
        said(&chat, "event", event_of(W1));
        said(&chat, "and here is another thing", json!({}));
        turn(&chat, json!({ "cost_usd": 0.3 }));
        assert!(near(spent(&chat), 0.0), "{}", spent(&chat));
        // a journal cut (an edit): read back anew
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "cost_usd": 0.2 }));
        COUNTS.lock().unwrap().as_mut().unwrap().get_mut(&(root.clone(), CHAT.to_string())).unwrap().upto = u64::MAX;
        assert!(near(spent(&chat), 0.2), "{}", spent(&chat));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Past its budget the bot's events wait in the queue of the conversation: the record says `waits_for: "budget"`, the
    /// panel `waiting_budget`, the feed says it once — the sum, what to do —, and the diary has a line of it; the gate gives
    /// the conversation no slot, the clock does not start it, the rule of rest takes it for at rest. The owner's message
    /// goes past the events, and its word starts the count again: then they go. After a restart the note is not said
    /// again. A budget of 0, or none, holds nothing.
    #[test]
    fn past_its_budget_the_bots_events_wait_for_the_owners_word() {
        let _ = day_time();
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5 }));
        let none = none();
        let chat = mgr.get(CHAT).unwrap();
        let _input = running(&rt, &mgr, &[CHAT]);
        said(&chat, "make the report", json!({}));
        turn(&chat, json!({ "cost_usd": 0.3 }));
        said(&chat, "event", event_of(W3));
        turn(&chat, json!({ "cost_usd": 0.6 }));
        rt.block_on(bots::deliver(&mgr, &none, worker_done(W1, CHAT)));
        assert_eq!((chat.queue_len(), last_sent(&chat).unwrap()["bot_event"]["worker"].as_str(), record(&chat)["waits_for"].as_str()), (1, Some(W3), Some("budget")), "the worker's event waits");
        let notes = budget_notes(&chat);
        assert_eq!(notes, [json!({ "message": "The chat's budget is used up: without your word it has spent $0.60 of $0.50. The bot's events wait in the queue and will not begin new turns — write in this chat or answer the bot's question, and it goes on; the limit is changed in the bot's settings (“chat budget”). A turn the engine begins by itself is not stopped by the budget.", "waits_for": "budget", "spent_usd": 0.6, "budget_usd": 0.5, "unpriced_turns": 0 })]);
        let lines = || botmem::day_recs(&bot_home(&root), &bots::local_date(now_ms())).into_iter().filter(|r| r.kind.as_deref() == Some("budget_reached")).collect::<Vec<_>>();
        eventually("the diary has a line of it", || lines().len() == 1);
        let l = &lines()[0];
        assert_eq!((l.reference.as_deref(), l.data.clone(), l.text.as_str()), (Some(CHAT), json!({ "scope": "thread", "spent_usd": 0.6, "budget_usd": 0.5 }), "the conversation spent $0.60 without the owner's word, its budget is $0.50: the bot's events wait for the owner"));
        // looked at again — by the clock, the gate, the rule of rest —: nothing goes, nothing more is said
        rt.block_on(async { chat.drain_queue() });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!((chat.queue_len(), budget_notes(&chat).len(), lines().len(), chat.bot_waits(), bots::turns_of(&root, ID)), (1, 1, 1, false, (vec![], vec![])));
        assert!(!queue_moves(&chat) && held(&chat) && over(&chat));
        let c = crate::botmem::context_of(&ctx(&root, &mgr, none.clone()), ID, None).unwrap();
        assert_eq!((c["threads"][0]["state"].as_str(), c["threads"][0]["waits_for"].as_str()), (Some("waiting_budget"), Some("budget")));
        // the record says what it spent beside why it waits; the panel counts the conversations the budget holds apart from
        // the ones that wait for a slot
        assert_eq!(record(&chat)["budget"], json!({ "spent_usd": 0.6, "budget_usd": 0.5, "unpriced_turns": 0 }));
        assert_eq!((c["now"]["threads_held"].as_u64(), c["now"]["threads_waiting"].as_u64()), (Some(1), Some(1)));
        // after a restart: held still, and not said again
        drop(c);
        let mgr2 = restarted(&root);
        let chat2 = mgr2.get(CHAT).unwrap();
        assert_eq!((chat2.queue_len(), held(&chat2), budget_notes(&chat2).len()), (1, true, 1));
        drop((chat2, mgr2));
        // the owner writes: the message goes past the event, and starts the count again; after its turn the event goes
        chat.queue_push(json!([{ "type": "text", "text": "and here is another thing" }]));
        assert!(!held(&chat) && over(&chat), "the owner's message may go, the event may not");
        rt.block_on(async { chat.drain_queue() });
        eventually("the owner's message goes first", || last_sent(&chat).is_some_and(|e| e["content"][0]["text"] == "and here is another thing"));
        assert_eq!((chat.queue_len(), record(&chat).get("waits_for"), record(&chat).get("budget")), (1, None, None));
        end_turn(&rt, &chat);
        eventually("then the event", || last_sent(&chat).is_some_and(|e| e["bot_event"]["worker"] == W1));
        // a budget of 0, and none: nothing holds
        end_turn(&rt, &chat);
        said(&chat, "event", event_of(W3));
        turn(&chat, json!({ "cost_usd": 9.0 }));
        chat.queue_push_keyed(json!([{ "type": "text", "text": "event" }]), event_of(W1), "ev:late");
        assert!(held(&chat));
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0 }));
        assert!(!held(&chat) && !over(&chat) && record(&chat).get("waits_for").is_none());
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0 }));
        assert!(!held(&chat) && !over(&chat));
        // the owner takes the held event out of the queue: the record waits for nothing at the next look of the clock
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5 }));
        assert!(held(&chat) && record(&chat)["waits_for"] == "budget");
        assert!(chat.queue_remove(chat.info().queued[0]["id"].as_str().unwrap()));
        assert!(!queue_moves(&chat) && record(&chat).get("waits_for").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The rule of rest stops the process of a conversation whose wait is further than the window at once — when it is at
    /// rest by the rule —, and its wake starts it again; one whose wait is within the window lives to its time; a window of
    /// 0 stops nothing, after a wait either; an engine on ACP that did not say it loads a session is not stopped. The record
    /// says when it is woken, the panel that it waits.
    #[test]
    fn a_wait_past_the_window_of_rest_stops_the_process_at_once_and_its_wake_starts_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let _inputs = running(&rt, &mgr, &[CHAT, SECOND]);
        let (chat, second) = (mgr.get(CHAT).unwrap(), mgr.get(SECOND).unwrap());
        // the other one is in a turn of its own: only the chat is looked at
        second.set_status(Run::Working);
        let none = none();
        assert_eq!(rt.block_on(chat.prompt(json!("errand"))).unwrap()["kind"], "user");
        end_turn(&rt, &chat);
        let now = now_ms();
        let panel = || crate::botmem::context_of(&ctx(&root, &mgr, none.clone()), ID, None).unwrap()["threads"][0]["state"].as_str().unwrap().to_string();
        assert_eq!(panel(), "idle");
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20 })).unwrap();
        assert!(bots::rest(&mgr, &none, now + MIN).is_empty(), "within the window of 30 minutes: it lives to its time");
        assert_eq!((record(&chat)["wait_until"].as_u64(), panel()), (Some(now + 20 * MIN), "waiting_wake".to_string()));
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 60 })).unwrap();
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "idle_stop_secs": 0 }));
        assert!(bots::rest(&mgr, &none, now + MIN).is_empty(), "a window of 0: never, after a wait either");
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0 }));
        chat.meta.lock().unwrap().agent = "pi".into();
        assert!(bots::rest(&mgr, &none, now + MIN).is_empty(), "pi without loadSession");
        chat.meta.lock().unwrap().agent = "claude".into();
        assert_eq!(bots::rest(&mgr, &none, now + MIN), [CHAT], "past the window: at once");
        rt.block_on(async { chat.set_status(Run::Exited) });
        assert_eq!((chat.asleep(), panel()), (true, "waiting_wake".to_string()));
        // the wake starts it, and goes to its engine
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(tick(&mgr, &none, now + 60 * MIN));
        eventually("the wake reaches the engine", || last_sent(&chat).is_some_and(|e| e["bot_event"]["type"] == "wait_over"));
        assert!(chat.alive() && !chat.asleep());
        rt.block_on(async { let _ = chat.stop(); assert!(chat.wait_exit(std::time::Duration::from_secs(7)).await, "the stand-in did not go"); });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's message during a wait goes at once, as always, and the wait stays; so does an event of a worker the
    /// wait does not name.
    #[test]
    fn the_owners_message_during_a_wait_goes_at_once_and_the_wait_stays() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let _input = running(&rt, &mgr, &[CHAT]);
        let chat = mgr.get(CHAT).unwrap();
        let none = none();
        let now = now_ms();
        mgr.get(W1).unwrap().set_status(Run::Working);
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "workers": [W1] })).unwrap();
        assert_eq!(rt.block_on(chat.prompt(json!("how is it going there?"))).unwrap()["kind"], "user");
        assert_eq!((waits_of(&root).len(), until_of(&root, CHAT)), (1, Some(now + 20 * MIN)));
        end_turn(&rt, &chat);
        rt.block_on(bots::deliver(&mgr, &none, worker_done(W3, CHAT)));
        eventually("the event of a worker it does not name goes", || last_sent(&chat).is_some_and(|e| e["bot_event"]["worker"] == W3));
        assert_eq!(waits_of(&root).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The rules tell the bot to promise only what wakes it and to end its turn after a wait; the tool is the bot's on
    /// every engine — an MCP tool its policy lets through, a command of the shell whose numbers and lists are read from a
    /// command line —, and the adapter says it keeps waits (`bot_items: 3`).
    #[test]
    fn the_rules_and_the_tool_speak_of_the_wait() {
        let set = bots::load(Path::new("/nonexistent"), ID).settings;
        let rules = bots::compose_all(&set, "orbit-api", "/w", None, None, None).part("rules");
        assert!(rules.contains("- Promise a later update only if something will wake you: a worker's event, or mcp__bot__wait(minutes, workers, conversations, item, note) — its time, an event of the workers this conversation started that you name, or the end of a turn of a conversation of the workspace you name that is not a bot's (the owner's own, another agent's). After wait, end your turn; the owner's messages come meanwhile as always. Never wait with a sleep command or poll in a loop. Each wake rereads the whole conversation: wait rarely and long.\n"), "{rules}");
        let tools = bots::tool_list();
        let t = tools.as_array().unwrap().iter().find(|t| t["name"] == "wait").unwrap();
        assert_eq!((t["inputSchema"]["required"].clone(), t["inputSchema"]["properties"]["minutes"]["maximum"].as_u64(), t["inputSchema"]["properties"]["workers"]["type"].as_str(), t["inputSchema"]["properties"]["note"]["maxLength"].as_u64()), (json!([]), Some(10_080), Some("array"), Some(200)));
        assert_eq!(t["inputSchema"]["properties"]["conversations"]["maxItems"].as_u64(), Some(CONVERSATIONS_MAX as u64));
        assert!(bots::BOT_TOOLS.contains(&"wait") && !t["description"].as_str().unwrap().chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c)));
        assert_eq!(bots::policy(bots::Mode::Dispatcher, "mcp__bot__wait", &json!({}), Path::new("/w"), None, Path::new("/home/coder")), Some(bots::Decision::Allow));
        let a = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        assert_eq!(bots::cli_parse(&a(&["wait", "--minutes", "20", "--workers", "mine", "--item", "3", "--note", "the CI run"])).unwrap(), bots::CliAsk::Call("wait".into(), json!({ "minutes": 20, "workers": ["mine"], "item": 3, "note": "the CI run" })));
        assert_eq!(bots::cli_parse(&a(&["wait", "--workers", W1, "--workers", "30000000"])).unwrap(), bots::CliAsk::Call("wait".into(), json!({ "workers": [W1, "30000000"] })));
        assert!(bots::cli_help("cloudos-agentd").contains("  wait [--conversations <text> …] [--item <integer>] [--minutes <integer>] [--note <text>] [--workers <text> …]\n"));
        assert_eq!(botitems::BOT_ITEMS, 3);
    }

    /// The status of an item is what it waits for: an open question — `needs_owner`; else a wait — `waiting`; else at work.
    /// A question does not take the wait off, nor a wait the question: the owner's answer brings an item that still waits
    /// back to `waiting`, and the end of a wait leaves an item whose question is open waiting for the owner.
    #[test]
    fn an_item_with_a_question_and_a_wait_waits_for_the_owner_first() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        let c = ctx(&root, &mgr, tui.clone());
        let status = |n: u64| item(&root, n)["status"].as_str().unwrap().to_string();
        let n = items(&root, &mgr, CHAT, now, "ask_owner", json!({ "question": "EU or US?", "options": ["EU", "US"] })).unwrap()["item"].as_u64().unwrap();
        let ask = item(&root, n)["ask"]["id"].as_u64().unwrap();
        // a wait on an item that waits for the owner: the question says needs_owner, the wait is on it all the same
        let w = wait(&root, &mgr, CHAT, now, json!({ "minutes": 30, "item": n })).unwrap();
        assert_eq!((w["status"].as_str(), status(n), item(&root, n)["wait"]["id"].as_u64(), item(&root, n)["ask"]["id"].as_u64()), (Some("needs_owner"), "needs_owner".to_string(), w["wait"].as_u64(), Some(ask)));
        assert_eq!(events(&root).pop().unwrap()["data"]["from"], "needs_owner");
        // the owner answers while the wait is set: back to waiting, not to work
        let a = botitems::answer_route(&c, ID, &n.to_string(), &json!({ "ask": ask, "option": 0, "request_id": "r-1" }), now + MIN).unwrap();
        assert_eq!((a["item"]["status"].as_str(), a["item"]["ask"].clone(), status(n), item(&root, n)["wait"]["id"].as_u64()), (Some("waiting"), Value::Null, "waiting".to_string(), w["wait"].as_u64()));
        assert_eq!(events(&root).pop().unwrap()["data"]["to"], "waiting");
        // a question on the waiting item: needs_owner, the wait stays; the wait's time: the question keeps it needs_owner
        let ask2 = items(&root, &mgr, CHAT, now + 2 * MIN, "ask_owner", json!({ "item": n, "question": "And the zone?" })).unwrap()["ask"].as_u64().unwrap();
        assert_eq!((status(n), item(&root, n)["wait"]["id"].as_u64()), ("needs_owner".to_string(), w["wait"].as_u64()));
        rt.block_on(tick(&mgr, &tui, now + 30 * MIN));
        engine_takes(&mgr, CHAT, w["wait"].as_u64().unwrap());
        assert_eq!((status(n), item(&root, n)["wait"].clone(), item(&root, n)["ask"]["id"].as_u64()), ("needs_owner".to_string(), Value::Null, Some(ask2)));
        assert_eq!(events(&root).pop().unwrap()["data"]["to"], "needs_owner");
        let wake = queued(&mgr, CHAT).into_iter().find(|q| q["bot_event"]["type"] == "wait_over").unwrap();
        assert!(wake["content"][0]["text"].as_str().unwrap().contains(&format!("item: #{n} EU or US? — it still waits for the owner's answer to your question\n")));
        // answered with no wait left: at work
        let a = botitems::answer_route(&c, ID, &n.to_string(), &json!({ "ask": ask2, "text": "Frankfurt", "request_id": "r-2" }), now + 31 * MIN).unwrap();
        assert_eq!((a["item"]["status"].as_str(), status(n)), (Some("working"), "working".to_string()));
        // a wait alone: waiting, and at work when it ends
        let m = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let wm = wait(&root, &mgr, CHAT, now + 32 * MIN, json!({ "minutes": 5, "item": m })).unwrap()["wait"].as_u64().unwrap();
        assert_eq!(status(m), "waiting");
        rt.block_on(tick(&mgr, &tui, now + 37 * MIN));
        engine_takes(&mgr, CHAT, wm);
        assert_eq!(status(m), "working");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation whose budget holds the bot's events asks the gate of the slots for nothing — it stands in no line, and
    /// its feed says nothing of a slot —; the rule of rest takes it for at rest and stops its process; the clock does not
    /// start it again for its queue, nor does a worker's event. The owner's message starts it, and goes first.
    #[test]
    fn a_conversation_its_budget_holds_is_at_rest() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5, "max_threads": 1, "idle_stop_secs": 1 }));
        let _inputs = running(&rt, &mgr, &[CHAT, SECOND]);
        let (chat, second) = (mgr.get(CHAT).unwrap(), mgr.get(SECOND).unwrap());
        let none = none();
        let slot_notes = |s: &Session| journal(s).into_iter().filter(|e| e["subtype"] == "agent_note" && e["data"]["waits_for"] == "slot").count();
        said(&chat, "event", event_of(W3));
        turn(&chat, json!({ "cost_usd": 0.6 }));
        end_turn(&rt, &chat);
        // the second conversation is in a turn: the bot's one slot is its
        assert_eq!(rt.block_on(second.prompt(json!("a long errand"))).unwrap()["kind"], "user");
        rt.block_on(bots::deliver(&mgr, &none, worker_done(W1, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!((chat.queue_len(), chat.bot_waits(), slot_notes(&chat), bots::turns_of(&root, ID).1, record(&chat)["waits_for"].as_str()), (1, false, 0, Vec::<String>::new(), Some("budget")));
        // the rule of rest: its window has passed
        assert_eq!(bots::rest(&mgr, &none, now_ms() + 2000), [CHAT]);
        rt.block_on(async { chat.set_status(Run::Exited) });
        assert!(chat.asleep());
        // neither the clock nor a worker's event starts it for what the budget holds
        assert!(bots::to_raise(&mgr, &none, now_ms()).is_empty());
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(bots::deliver(&mgr, &none, worker_done(W1, CHAT)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!((chat.alive(), chat.queue_len()), (false, 2));
        // the owner writes: the conversation is started, and the owner's message goes past the events
        end_turn(&rt, &second);
        let r = rt.block_on(chat.prompt(json!("continue"))).unwrap();
        assert!(r.get("queued").is_some(), "{r}");
        eventually("the owner's message goes first", || last_sent(&chat).is_some_and(|e| e["content"][0]["text"] == "continue"));
        assert_eq!(chat.queue_len(), 2);
        rt.block_on(async { let _ = chat.stop(); assert!(chat.wait_exit(std::time::Duration::from_secs(7)).await, "the stand-in did not go"); });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The lines of the budget of a conversation share the day's twenty lines of the items with the closes and the answers:
    /// a line of a hold counts among them, and past them the diary gets no line of a hold.
    #[test]
    fn the_lines_of_the_budget_share_the_items_lines_of_a_day() {
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5 }));
        let now = day_time();
        let close = |k: u64| { let n = items(&root, &mgr, CHAT, now + k, "add_item", json!({ "title": format!("closed {k}") })).unwrap()["item"].as_u64().unwrap(); items(&root, &mgr, CHAT, now + k, "close_item", json!({ "item": n, "status": "done" })).unwrap(); };
        for k in 0..19 { close(k); }
        let count = |kind: &str| botmem::day_recs(&bot_home(&root), &bots::local_date(now)).iter().filter(|r| r.kind.as_deref() == Some(kind)).count();
        let hold = |s: &Session| { said(s, "event", event_of(W3)); turn(s, json!({ "cost_usd": 0.6 })); s.queue_push_keyed(json!([{ "type": "text", "text": "event" }]), event_of(W1), &format!("ev:{}", uuid::Uuid::new_v4())); assert!(held(s)); };
        hold(&mgr.get(CHAT).unwrap());
        assert_eq!((count("item_closed"), count("budget_reached")), (19, 1), "the twentieth line");
        close(19);
        hold(&mgr.get(SECOND).unwrap());
        assert_eq!((count("item_closed"), count("budget_reached"), budget_notes(&mgr.get(SECOND).unwrap()).len()), (19, 1, 1), "past the share: no line, the feed says it all the same");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The wake goes into the queue while the chat is in a turn, and the owner starts the common chat anew before that turn
    /// ends: the turn ends, and the wake goes to no engine of the former chat — it leaves the queue, and the feed says
    /// where the wait goes —; the wait stays in its file until the engine of a living conversation has its wake: it moves
    /// with its item to the new chat, which the clock wakes once — the text says where it was set —, and the hand-over ends
    /// it.
    #[test]
    fn a_wake_queued_before_a_fresh_chat_goes_to_the_new_chat() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let _inputs = running(&rt, &mgr, &[CHAT, SECOND]);
        let (chat, second) = (mgr.get(CHAT).unwrap(), mgr.get(SECOND).unwrap());
        let none = none();
        let now = now_ms();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 10, "item": n, "note": "the CI run" })).unwrap()["wait"].as_u64().unwrap();
        let qid = format!("wait:{}:{id}", waits_of(&root)[0]["epoch"].as_str().unwrap());
        // the chat is in a turn (the owner's) when the time is up: the wake waits in its queue, the wait in its file
        chat.set_status(Run::Working);
        rt.block_on(tick(&mgr, &none, now + 10 * MIN));
        assert_eq!((chat.queue_len(), waits_of(&root).len(), item(&root, n)["status"].as_str()), (1, 1, Some("waiting")));
        // the owner starts the common chat anew (SECOND stands for the new chat)
        settings(&root, json!({ "chat": SECOND, "threads": opened(&[]), "budget_day_usd": 0 }));
        end_turn(&rt, &chat);
        eventually("the wake leaves the queue of the former chat", || chat.queue_len() == 0);
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(last_sent(&chat).map(|e| e.get("bot_event").is_none()).unwrap_or(true), "the engine of the former chat never has it");
        assert!(notes(&chat).contains(&format!("The wake of a wait was taken off the queue: the bot no longer has this chat open — the wait moves together with no. {n} to the chat where it is now, and will wake it there")), "{:?}", notes(&chat));
        assert_eq!(waits_of(&root).len(), 1, "still owed");
        // the clock: the item moves to the new chat, the wait with it, and its wake goes to the new chat's engine — once
        rt.block_on(tick(&mgr, &none, now + 11 * MIN));
        eventually("the wake reaches the new chat's engine", || last_sent(&second).is_some_and(|e| e["bot_event"]["type"] == "wait_over"));
        let sent = last_sent(&second).unwrap();
        assert_eq!((sent["qid"].as_str(), sent["bot_event"]["item"].as_u64()), (Some(qid.as_str()), Some(n)));
        assert!(sent["content"][0]["text"].as_str().unwrap().contains(&format!("in your former conversation \"Pilot\" c0000000, until {}, is over — its time is up.\n", stamp(now + 10 * MIN))), "{sent}");
        eventually("the hand-over ends the wait", || waits_of(&root).is_empty() && item(&root, n)["status"] == "working");
        assert_eq!((item(&root, n)["chat"].as_str(), item(&root, n)["status"].as_str(), item(&root, n)["wait"].clone()), (Some(SECOND), Some("working"), Value::Null));
        // … once: another tick and a read of the list put nothing in again
        end_turn(&rt, &second);
        rt.block_on(tick(&mgr, &none, now + 12 * MIN));
        botitems::list_route(&ctx(&root, &mgr, none.clone()), ID).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let wakes = |s: &Session| journal(s).into_iter().filter(|e| e["kind"] == "user" && e["bot_event"]["type"] == "wait_over").count();
        assert_eq!((second.queue_len(), chat.queue_len(), wakes(&second), wakes(&chat)), (0, 0, 1, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wake that waits for a slot in the queue of a conversation the owner then closes leaves that queue as the gate frees
    /// the conversation — the workers' events leave it there, a wake goes where its wait goes —, and the feed says so; the
    /// wait moves with its item to the common chat, whose queue the wake joins, and goes after the chat's turn.
    #[test]
    fn a_wake_waiting_in_a_closed_conversation_goes_where_its_item_is() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "max_threads": 1 }));
        let _inputs = running(&rt, &mgr, &[CHAT, SECOND]);
        let (chat, second) = (mgr.get(CHAT).unwrap(), mgr.get(SECOND).unwrap());
        let none = none();
        let now = now_ms();
        let n = items(&root, &mgr, SECOND, now, "add_item", json!({ "title": "Ledger export" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, SECOND, now, json!({ "minutes": 10, "item": n })).unwrap()["wait"].as_u64().unwrap();
        // the chat is in a turn and holds the bot's one slot: the wake waits for a slot
        assert_eq!(rt.block_on(chat.prompt(json!("a long errand"))).unwrap()["kind"], "user");
        rt.block_on(tick(&mgr, &none, now + 10 * MIN));
        assert_eq!((second.queue_len(), second.bot_waits()), (1, true));
        // the owner closes the second conversation, and the gate looks (as at a read of the settings): it frees it
        settings(&root, json!({ "threads": opened(&[]), "budget_day_usd": 0, "max_threads": 1 }));
        rt.block_on(async { bots::settings_read(&root, &set_of(&root)) });
        assert_eq!(second.queue_len(), 0, "the wake leaves the queue as the gate frees the conversation");
        assert!(notes(&second).contains(&format!("The wake of a wait was taken off the queue: the bot no longer has this chat open — the wait moves together with no. {n} to the chat where it is now, and will wake it there")), "{:?}", notes(&second));
        // the clock: the item and its wait move to the common chat, and the wake waits there for the chat's turn to end
        rt.block_on(tick(&mgr, &none, now + 11 * MIN));
        eventually("the wake waits in the queue of the common chat", || chat.queue_len() == 1);
        assert_eq!((waits_of(&root)[0]["chat"].as_str(), item(&root, n)["chat"].as_str()), (Some(CHAT), Some(CHAT)));
        end_turn(&rt, &chat);
        eventually("the wake goes to the common chat", || last_sent(&chat).is_some_and(|e| e["bot_event"]["wait"] == id));
        eventually("its wait is over", || waits_of(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wake given up — agentd went in the middle of its turn again and again (its engine had it each time) — is kept among
    /// the ids its queue has taken: the clock does not queue it again, and its wait is over.
    #[test]
    fn a_wake_given_up_is_not_queued_again_and_its_wait_is_over() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let now = now_ms();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 20 })).unwrap()["wait"].as_u64().unwrap();
        let qid = format!("wait:{}:{id}", waits_of(&root)[0]["epoch"].as_str().unwrap());
        drop(mgr);
        // the queue's file: the wake handed over twice already; the journal: its engine has it, and its turn never ended
        let dir = root.join(".cloudos/agentd/sessions").join(CHAT);
        let wake = json!({ "id": "q-1", "ts": now, "content": [{ "type": "text", "text": "the wake" }], "qid": qid, "bot_event": { "type": WAKE_EVENT, "wait": id, "reason": "time" }, "tries": 2, "handed": true });
        std::fs::write(dir.join("queue.json"), json!({ "v": 1, "items": [wake], "done": [] }).to_string()).unwrap();
        std::fs::write(dir.join("events.jsonl"), format!("{}\n", json!({ "seq": 1, "ts": now, "kind": "user", "content": [{ "type": "text", "text": "the wake" }], "qid": qid, "bot_event": { "type": WAKE_EVENT, "wait": id, "reason": "time" } }))).unwrap();
        let mgr = restarted(&root);
        assert_eq!(mgr.get(CHAT).unwrap().queue_len(), 0, "given up at the load");
        rt.block_on(tick(&mgr, &tui, now + 21 * MIN));
        assert_eq!((queued(&mgr, CHAT).len(), waits_of(&root).len()), (0, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An item whose wait is no longer in `waits.json` — the owner moved a file that did not read aside, as the tool's
    /// refusal tells; the bot's shell wrote it over; agentd went between the write of the file and the store's — waits for
    /// nothing: the next look at the items (the list, the clock, a tool of the bot's) ends its wait (`lost`), and it is back
    /// at work. While its wait is there, a change of its status by hand is refused in words that say what to do instead .
    #[test]
    fn an_item_whose_wait_left_the_file_waits_no_more() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let now = now_ms();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "item": n, "note": "the CI run" })).unwrap()["wait"].as_u64().unwrap();
        let refused = items(&root, &mgr, CHAT, now, "update_item", json!({ "item": n, "status": "working" })).unwrap_err();
        assert_eq!(refused, format!("Item {n} waits for what its wait names (show_item): it goes back to work when the wait ends — an event of a worker it names, or its time —, not by hand. To go on now, set a new wait on it — wait(minutes=1, item={n}) —; to drop the work, close it (close_item with force=true and a note)."));
        // the file moved aside: the list ends the wait the item carries
        std::fs::rename(bot_home(&root).join("items/waits.json"), bot_home(&root).join("items/waits.json.aside")).unwrap();
        botitems::list_route(&ctx(&root, &mgr, tui.clone()), ID).unwrap();
        assert_eq!((item(&root, n)["status"].as_str(), item(&root, n)["wait"].clone()), (Some("working"), Value::Null));
        let last = events(&root).pop().unwrap();
        assert_eq!((last["kind"].as_str(), last["by"].as_str(), last["data"]["wait"].as_u64(), last["data"]["reason"].as_str(), last["data"]["from"].as_str(), last["data"]["to"].as_str()), (Some("wait_over"), Some("system"), Some(id), Some("lost"), Some("waiting"), Some("working")));
        assert_eq!(feed(&mgr, CHAT).pop().unwrap()["reason"], "lost");
        let note = botitems::note_for(Some(&mgr), &root, &mgr.get(CHAT).unwrap(), now + MIN).unwrap().text;
        assert!(!note.contains("waits for the CI run") && note.contains(&format!("#{n} working: Ship the fix")), "{note}");
        rt.block_on(tick(&mgr, &tui, now + 21 * MIN));
        assert_eq!(queued(&mgr, CHAT).len(), 0, "nothing to wake");
        // agentd went between the two writes of an end: the file without the wait, the store with it — the next look at the
        // items, a tool of the bot's here, ends it all the same, and the change it asks for goes
        let n2 = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the docs" })).unwrap()["item"].as_u64().unwrap();
        wait(&root, &mgr, CHAT, now + 22 * MIN, json!({ "minutes": 20, "item": n2 })).unwrap();
        let seq = file(&root)["seq"].clone();
        std::fs::write(bot_home(&root).join("items/waits.json"), json!({ "v": 1, "seq": seq, "waits": [] }).to_string()).unwrap();
        items(&root, &mgr, CHAT, now + 23 * MIN, "update_item", json!({ "item": n2, "status": "planned" })).unwrap();
        assert_eq!((item(&root, n2)["status"].as_str(), item(&root, n2)["wait"].clone()), (Some("planned"), Value::Null));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `waits.json` is the bot's own file (its shell writes the home): what is read from it is bounded (R5a, R5b) — one
    /// wait a conversation (the newest), at most `WAITS_KEPT` of a bot, no time further than a week from when a wait was
    /// set, no number past 2^53 (then the file does not read, and the tool says so in words) —, and at most `WAKES_TICK`
    /// wakes of a bot go at one tick.
    #[test]
    fn a_waits_file_of_the_bots_making_is_read_within_bounds() {
        let rt = rt();
        let tui = terminal();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let path = bot_home(&root).join("items/waits.json");
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 5 })).unwrap();
        let epoch = waits_of(&root)[0]["epoch"].clone();
        let one = |id: u64, chat: &str, created: u64, due: u64| json!({ "id": id, "chat": chat, "created_at": created, "due_at": due, "workers": [], "note": "", "epoch": epoch });
        // 240 waits of one conversation, due now: one wake, of the newest
        std::fs::write(&path, json!({ "v": 1, "seq": 340, "waits": (1..=240u64).map(|k| one(100 + k, CHAT, now + k, now)).collect::<Vec<_>>() }).to_string()).unwrap();
        drop(mgr);
        let mgr = restarted(&root);
        let t0 = std::time::Instant::now();
        rt.block_on(tick(&mgr, &tui, now + 1000));
        eprintln!("240 waits of one conversation in the file: one tick took {:?}", t0.elapsed());
        let q = queued(&mgr, CHAT);
        assert_eq!((q.len(), q[0]["bot_event"]["wait"].as_u64()), (1, Some(340)));
        // more than a bot keeps: the newest WAITS_KEPT, one a conversation (here: each from a conversation of its own)
        let moved = |id: u64| { let mut w = one(id, CHAT, now + id, now + 10 * MIN); w["moved"] = json!({ "from": format!("f0000000-0000-4000-8000-{id:012}"), "at": now }); w };
        std::fs::write(&path, json!({ "v": 1, "seq": 900, "waits": (500..600u64).map(moved).collect::<Vec<_>>() }).to_string()).unwrap();
        let ids: Vec<u64> = { botitems::list_route(&ctx(&root, &mgr, tui.clone()), ID).unwrap(); waits_of(&root).iter().map(|w| w["id"].as_u64().unwrap()).collect() };
        let kept: Vec<u64> = (600 - WAITS_KEPT as u64..600).collect();
        assert_eq!((ids.len(), until_of(&root, CHAT)), (100, Some(now + 10 * MIN)), "what is read is kept in memory; the file itself is written at its next change");
        assert_eq!({ let mut m: Vec<u64> = INDEX.lock().unwrap().as_ref().unwrap()[&root].bots[ID].iter().map(|b| b.id).collect(); m.sort(); m }, kept);
        // at most WAKES_TICK of them go at one tick, the earliest first; the next tick, as many more
        drop(mgr);
        let mgr = restarted(&root);
        let moved_wakes = |mgr: &Manager| queued(mgr, CHAT).iter().filter(|q| q["bot_event"]["wait"].as_u64().is_some_and(|w| w >= 500)).count();
        rt.block_on(tick(&mgr, &tui, now + 11 * MIN));
        assert_eq!(moved_wakes(&mgr), WAKES_TICK);
        rt.block_on(tick(&mgr, &tui, now + 11 * MIN + 15_000));
        assert_eq!(moved_wakes(&mgr), 2 * WAKES_TICK);
        // a time further than a week from when it was set is a week
        std::fs::write(&path, json!({ "v": 1, "seq": 900, "waits": [one(900, SECOND, now, now + 30 * 1440 * MIN)] }).to_string()).unwrap();
        assert_eq!(botitems::list_route(&ctx(&root, &mgr, tui.clone()), ID).unwrap()["next_wake_at"].as_u64(), Some(now + MINUTES_MAX * MIN));
        // a wait whose item does not carry it (agentd went between the write of the file and the store's, at its setting):
        // its end says nothing on the item
        let k = items(&root, &mgr, SECOND, now, "add_item", json!({ "title": "Ledger export" })).unwrap()["item"].as_u64().unwrap();
        let mut w = one(950, SECOND, now, now + MIN);
        w["item"] = json!(k);
        std::fs::write(&path, json!({ "v": 1, "seq": 950, "waits": [w] }).to_string()).unwrap();
        botitems::list_route(&ctx(&root, &mgr, tui.clone()), ID).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 2 * MIN));
        engine_takes(&mgr, SECOND, 950);
        assert_eq!((waits_of(&root).len(), item(&root, k)["status"].as_str(), events(&root).iter().filter(|e| e["kind"] == "wait_over" && e["item"] == k).count()), (0, Some("working"), 0));
        // a number past 2^53: the file does not read — the tool says so, nothing is written over it, and no panic
        let big = json!({ "v": 1, "seq": u64::MAX, "waits": [] }).to_string();
        std::fs::write(&path, &big).unwrap();
        assert_eq!(wait(&root, &mgr, CHAT, now, json!({ "minutes": 5 })).unwrap_err(), "items/waits.json holds a number past 2^53: it is left as it is, and the waits are unavailable until the owner has repaired the file or moved it aside");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), big);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `waits.json` that reads and cannot be written (the bot's shell left a directory where its next text is written)
    /// changes nothing — again and again: what a read of the list would end or move stays as it is, no event, no line of
    /// the feed, and the store is not written for it (R5c).
    #[test]
    fn a_waits_file_that_cannot_be_written_changes_nothing() {
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr, terminal());
        let now = now_ms();
        mgr.get(W1).unwrap().set_status(Run::Working);
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the docs" })).unwrap()["item"].as_u64().unwrap();
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 30, "item": n, "workers": [W1] })).unwrap();
        wait(&root, &mgr, SECOND, now, json!({ "minutes": 30 })).unwrap();
        std::fs::create_dir(bot_home(&root).join("items/waits.tmp")).unwrap();
        let file_now = || std::fs::read_to_string(bot_home(&root).join("items/waits.json")).unwrap();
        let before = file_now();
        // the owner starts the common chat anew in the second's place: the chat's wait would move with its item (its worker
        // leaving it, the item's copy of the wait with it)
        settings(&root, json!({ "chat": SECOND, "threads": opened(&[]), "budget_day_usd": 0 }));
        for _ in 0..3 { botitems::list_route(&c, ID).unwrap(); }
        assert_eq!((item(&root, n)["chat"].as_str(), item(&root, n)["wait"]["workers"].clone(), file_now()), (Some(SECOND), json!([W1]), before.clone()));
        // the owner goes back to the chat and closes the second conversation: its wait without an item would end
        settings(&root, json!({ "chat": CHAT, "threads": opened(&[]), "budget_day_usd": 0 }));
        for _ in 0..3 { botitems::list_route(&c, ID).unwrap(); }
        let overs = events(&root).into_iter().filter(|e| e["kind"] == "wait_over").count();
        let lines = feed(&mgr, CHAT).into_iter().chain(feed(&mgr, SECOND)).filter(|l| l["op"] == "wait_over").count();
        assert_eq!((overs, lines, waits_of(&root).len(), file_now()), (0, 0, 2, before));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait names only the workers whose events come to its conversation — the ones it started (bots.rs `deliver` gives a
    /// worker's event to the conversation that started it, and to no other): a worker of another conversation is refused in
    /// words that say where to wait, one of a conversation closed too. And the wake "none of them at work for a minute"
    /// says that their event may have been lost only when none came: an event that came as the wait was being set ends the
    /// wait as an event does.
    #[test]
    fn a_wait_names_only_the_workers_whose_events_come_to_its_conversation() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let now = now_ms();
        mgr.get(W2).unwrap().set_status(Run::Working);
        mgr.get(W1).unwrap().set_status(Run::Working);
        let other = "Worker \"ledger\" (20000000) was started by your conversation \"Pilot · 2\" c0000000: its events go to the conversation that started it — wait there, or wait for a time (minutes).";
        assert_eq!(wait(&root, &mgr, CHAT, now, json!({ "workers": [W2], "minutes": 120, "note": "the ledger export" })).unwrap_err(), other);
        assert_eq!(wait(&root, &mgr, CHAT, now, json!({ "workers": [W1, "20000000"] })).unwrap_err(), other, "with one of its own too");
        assert_eq!(file(&root), Value::Null, "a refusal writes nothing");
        // the conversation that started it is closed: its events come nowhere
        settings(&root, json!({ "threads": opened(&[]), "budget_day_usd": 0 }));
        assert_eq!(wait(&root, &mgr, CHAT, now, json!({ "workers": [W2] })).unwrap_err(), "Worker \"ledger\" (20000000) was started by a conversation of yours that is closed: its events come to no conversation now — read it (read_worker), or wait for a time (minutes).");
        // its own worker: taken; its event came as the wait was being set (in the queue before the clock knew of the wait),
        // and the worker is not at work — a minute later the wait is over by that event, and no wake says it was lost
        let id = wait(&root, &mgr, CHAT, now, json!({ "workers": [W1] })).unwrap()["wait"].as_u64().unwrap();
        let chat = mgr.get(CHAT).unwrap();
        chat.queue_push_keyed(json!([{ "type": "text", "text": "done" }]), json!({ "bot_event": { "type": "worker_done", "worker": W1, "title": "docs" } }), "ev:w1-done").unwrap();
        mgr.get(W1).unwrap().set_status(Run::Idle);
        rt.block_on(tick(&mgr, &tui, now + MIN));
        rt.block_on(tick(&mgr, &tui, now + 2 * MIN + 1));
        assert!(queued(&mgr, CHAT).iter().all(|q| !is_wake(q)), "no wake: the event came");
        let l = feed(&mgr, CHAT).pop().unwrap();
        assert_eq!((waits_of(&root).len(), l["op"].as_str(), l["wait"].as_u64(), l["reason"].as_str(), l["worker"].as_str()), (0, Some("wait_over"), Some(id), Some("worker"), Some(W1)));
        // none came: then the wake says it may have been lost
        mgr.get(W3).unwrap().set_status(Run::Working);
        wait(&root, &mgr, CHAT, now + 3 * MIN, json!({ "workers": [W3] })).unwrap();
        mgr.get(W3).unwrap().set_status(Run::Exited);
        rt.block_on(tick(&mgr, &tui, now + 4 * MIN));
        rt.block_on(tick(&mgr, &tui, now + 5 * MIN + 1));
        let wake = queued(&mgr, CHAT).into_iter().find(|q| is_wake(q)).expect("a wake");
        assert!(wake["content"][0]["text"].as_str().unwrap().contains("no event of theirs came: it may have been lost"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The minute "none of the workers at work" is each wait's own, of each bot: two bots of one workspace have waits of the
    /// same id (each from its own store), and one's worker at work does not start the other's minute anew — the other is
    /// woken when its worker has been away for a minute.
    #[test]
    fn two_bots_with_a_wait_of_one_id_have_each_its_own_minute() {
        const ID2: &str = "b1b2c3d4e5f6";
        const CB: &str = "c0000000-0000-4000-8000-0000000000cb";
        const WB: &str = "50000000-0000-4000-8000-000000000005";
        let rt = rt();
        let root = tmp();
        drop(workspace(&root));
        // a second bot in the same user's home: its chat and a worker its chat started
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, title, bot) in [(CB, "Owl", json!({ "id": ID2, "kind": "chat" })), (WB, "owl task", json!({ "id": ID2, "kind": "worker", "by": CB, "task": "owl task" }))] {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": root.join("orbit"), "title": title, "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        std::fs::write(bots::settings_path(&root, ID2), json!({ "id": ID2, "name": "Owl", "slug": "owl", "home": root.join(".agentverse/bots/owl"), "workspace": "orbit-api", "chat": CB, "mode": "dispatcher", "max_workers": 2, "budget_task_usd": 1.0, "budget_day_usd": 0, "worker": { "permission_mode": "auto" }, "memory": {} }).to_string()).unwrap();
        let mgr = restarted(&root);
        let tui = terminal();
        let now = now_ms();
        let (w1, wb) = (mgr.get(W1).unwrap(), mgr.get(WB).unwrap());
        w1.set_status(Run::Working);
        wb.set_status(Run::Working);
        let a = wait(&root, &mgr, CHAT, now, json!({ "workers": [W1] })).unwrap()["wait"].as_u64().unwrap();
        let b = set_wait(&Look { mgr: &mgr, uh: &root, set: &bots::load(&root, ID2).settings, now }, CB, &json!({ "workers": [WB] })).unwrap()["wait"].as_u64().unwrap();
        assert_eq!(a, b, "each bot's first wait: id 1 of its own store");
        // bot B's worker goes without a word (its event lost); bot A's is still at work
        wb.set_status(Run::Exited);
        for k in 0..=12u64 { rt.block_on(tick(&mgr, &tui, now + MIN + k * 15_000)); }
        let q = queued(&mgr, CB);
        assert_eq!((q.len(), q.first().map(|x| x["bot_event"]["reason"].clone())), (1, Some(json!("workers"))), "B is woken by its own minute");
        assert!(queued(&mgr, CHAT).is_empty(), "A's worker is at work: A waits on");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A store of the items that does not read stops no wake: a wait without an item wakes as always — its file is all it
    /// needs —, one on an item too, its text saying the items do not read now, and the feed says so once; repaired, the
    /// hand-over ends the wait on its item.
    #[test]
    fn a_store_that_does_not_read_stops_no_wake() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let now = now_ms();
        let n = items(&root, &mgr, CHAT, now, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 5, "item": n })).unwrap()["wait"].as_u64().unwrap();
        wait(&root, &mgr, SECOND, now, json!({ "minutes": 5, "note": "the deploy" })).unwrap();
        let good = std::fs::read_to_string(bot_home(&root).join("items/items.json")).unwrap();
        std::fs::write(bot_home(&root).join("items/items.json"), "{ not json").unwrap();
        for k in 0..3u64 { rt.block_on(tick(&mgr, &tui, now + 6 * MIN + k * 15_000)); }
        let (qc, qs) = (queued(&mgr, CHAT), queued(&mgr, SECOND));
        assert_eq!((qc.len(), qs.len()), (1, 1));
        assert!(qs[0]["content"][0]["text"].as_str().unwrap().contains("what you waited for, as you noted it: the deploy\n"));
        assert!(qc[0]["content"][0]["text"].as_str().unwrap().contains(&format!("item: #{n} — your items do not read now (items/items.json; the owner is told): nothing of it can be known or changed until the file is repaired\n")), "{}", qc[0]["content"][0]["text"]);
        let said = notes(&mgr.get(CHAT).unwrap());
        assert_eq!(said, [format!("The wait on no. {n} has woken the chat, but the bot's records cannot be read (items/items.json): the bot will learn of no. {n} when the file is fixed or moved aside")], "said once");
        // repaired: the engine's hand-over ends the wait on its item
        std::fs::write(bot_home(&root).join("items/items.json"), good).unwrap();
        engine_takes(&mgr, CHAT, id);
        assert_eq!((item(&root, n)["status"].as_str(), item(&root, n)["wait"].clone()), (Some("working"), Value::Null));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Settings that do not read at the moment of a wake (the owner edits the file by hand) make the clock forget nothing —
    /// only settings that are gone do (the bot deleted) —: repaired, the wait wakes (R4b).
    #[test]
    fn settings_that_do_not_read_for_a_moment_forget_no_wait() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let now = now_ms();
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 5 })).unwrap();
        let good = std::fs::read_to_string(bots::settings_path(&root, ID)).unwrap();
        std::fs::write(bots::settings_path(&root, ID), "{ half a file").unwrap();
        rt.block_on(tick(&mgr, &tui, now + 5 * MIN));
        assert_eq!((queued(&mgr, CHAT).len(), until_of(&root, CHAT)), (0, Some(now + 5 * MIN)), "nothing woken, nothing forgotten");
        std::fs::write(bots::settings_path(&root, ID), good).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 5 * MIN + 15_000));
        assert_eq!(queued(&mgr, CHAT).len(), 1, "woken once the settings read again");
        // gone: the bot wakes nothing any more, and memory forgets its waits
        wait(&root, &mgr, SECOND, now, json!({ "minutes": 10 })).unwrap();
        std::fs::remove_file(bots::settings_path(&root, ID)).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 11 * MIN));
        assert_eq!((queued(&mgr, SECOND).len(), until_of(&root, SECOND)), (0, None));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait gone from its file (the bot's shell took it out) leaves the clock's memory at its time: the record says no
    /// wait_until any more, and nothing is tried again (R4c).
    #[test]
    fn a_wait_gone_from_its_file_leaves_memory_at_its_time() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let now = now_ms();
        let id = wait(&root, &mgr, CHAT, now, json!({ "minutes": 5 })).unwrap()["wait"].as_u64().unwrap();
        std::fs::write(bot_home(&root).join("items/waits.json"), json!({ "v": 1, "seq": id, "waits": [] }).to_string()).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 5 * MIN));
        assert_eq!((until_of(&root, CHAT), record(&mgr.get(CHAT).unwrap()).get("wait_until").cloned(), queued(&mgr, CHAT).len()), (None, None, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The midnight a held wake waits for takes the offset of its own moment: in Berlin, on the Saturdays before the clocks
    /// go forward (March) and back (October), it is the true midnight — not an hour early or late —, and the next day is 23
    /// or 25 hours long; a midnight the clocks skip is the first moment of the next day. By an offset given, not by the time
    /// zone of the process.
    #[test]
    fn the_midnight_of_a_held_wake_on_the_days_the_clocks_change() {
        // Europe/Berlin in 2027: CEST from 2027-03-28 01:00 UTC to 2027-10-31 01:00 UTC
        let (spring_switch, autumn_switch) = (1_806_195_600i64, 1_824_944_400i64);
        let berlin = |t: i64| if (spring_switch..autumn_switch).contains(&t) { 7200 } else { 3600 };
        // Saturday 2027-03-27 12:00 CET: midnight is 2027-03-27 23:00 UTC, and the Sunday is 23 hours long
        let (spring, spring_midnight) = (1_806_145_200i64, 1_806_188_400i64);
        assert_eq!(midnight_after(spring, &berlin), spring_midnight);
        assert_eq!(midnight_after(spring_midnight, &berlin), spring_midnight + 23 * 3600);
        assert_eq!(midnight_after(spring_midnight - 1, &berlin), spring_midnight, "a second before it");
        // Saturday 2027-10-30 12:00 CEST: midnight is 2027-10-30 22:00 UTC, and the Sunday is 25 hours long
        let (autumn, autumn_midnight) = (1_824_890_400i64, 1_824_933_600i64);
        assert_eq!(midnight_after(autumn, &berlin), autumn_midnight);
        assert_eq!(midnight_after(autumn_midnight, &berlin), autumn_midnight + 25 * 3600);
        // a day like any other: 24 hours on
        assert_eq!(midnight_after(1_800_014_400, &berlin), 1_800_054_000, "2027-01-15 12:00 UTC: midnight at 23:00 UTC");
        // the clocks go forward at midnight itself (00:00 is skipped): the first moment of the next day
        let skip = 1_800_057_600i64; // 2027-01-16 00:00 UTC
        let at_midnight = |t: i64| if t >= skip { 3600 } else { 0 };
        assert_eq!(midnight_after(skip - 3600, &at_midnight), skip);
        // the workspace's own zone: the next midnight is ahead, within a day and an hour
        let now = now_ms();
        assert!(next_midnight(now) > now && next_midnight(now) - now <= 25 * 3600 * 1000);
    }

    /// A wake the day budget held goes as soon as the budget holds it no more — the owner lifted it, or raised it past what
    /// the bot has spent —, not at midnight, and says so.
    #[test]
    fn a_held_wake_goes_once_the_owner_lifts_the_day_budget() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let tui = terminal();
        let day = bots::local_midnight_ms(now_ms()) + 10 * 3600 * 1000;
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 1.0 }));
        std::fs::write(mgr.usage_log(), format!("{}\n", json!({ "session": W1, "bot": ID, "ts": day, "cost_usd": 2.0 }))).unwrap();
        let n = items(&root, &mgr, CHAT, day, "add_item", json!({ "title": "Ship the fix" })).unwrap()["item"].as_u64().unwrap();
        wait(&root, &mgr, CHAT, day, json!({ "minutes": 20, "item": n })).unwrap();
        wait(&root, &mgr, SECOND, day, json!({ "minutes": 20 })).unwrap();
        rt.block_on(tick(&mgr, &tui, day + 20 * MIN));
        assert_eq!((item(&root, n)["wait"]["held"].as_str(), queued(&mgr, CHAT).len(), queued(&mgr, SECOND).len()), (Some("day_budget"), 0, 0));
        rt.block_on(tick(&mgr, &tui, day + 20 * MIN + 15_000));
        assert_eq!(queued(&mgr, CHAT).len(), 0, "held while the budget holds");
        // raised past what the bot has spent: both go at the next tick
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 5.0 }));
        rt.block_on(tick(&mgr, &tui, day + 21 * MIN));
        let q = queued(&mgr, CHAT);
        assert_eq!((q.len(), queued(&mgr, SECOND).len(), item(&root, n)["wait"].get("held")), (1, 1, None));
        assert!(q[0]["content"][0]["text"].as_str().unwrap().contains(&format!("it was over at {}, and the day budget was used up then: the wake waited until the owner raised or lifted the day budget.\n", stamp(day + 20 * MIN))), "{}", q[0]["content"][0]["text"]);
        // lifted (0): the same
        let m = items(&root, &mgr, CHAT, day, "add_item", json!({ "title": "Ship the docs" })).unwrap()["item"].as_u64().unwrap();
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 1.0 }));
        let id = wait(&root, &mgr, CHAT, day + 22 * MIN, json!({ "minutes": 5, "item": m })).unwrap()["wait"].as_u64().unwrap();
        rt.block_on(tick(&mgr, &tui, day + 27 * MIN));
        assert_eq!(item(&root, m)["wait"]["held"].as_str(), Some("day_budget"));
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0 }));
        rt.block_on(tick(&mgr, &tui, day + 27 * MIN + 15_000));
        assert!(queued(&mgr, CHAT).iter().any(|q| q["bot_event"]["wait"] == id), "lifted: it goes");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's message that goes past the bot's events the budget of the conversation holds carries, in its note, how
    /// many wait behind it and that they come next; the events themselves carry no such line.
    #[test]
    fn the_owners_message_past_the_held_events_says_how_many_wait_behind_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5 }));
        let none = none();
        let chat = mgr.get(CHAT).unwrap();
        let _input = running(&rt, &mgr, &[CHAT]);
        said(&chat, "make the report", json!({}));
        turn(&chat, json!({ "cost_usd": 0.3 }));
        said(&chat, "event", event_of(W3));
        turn(&chat, json!({ "cost_usd": 0.6 }));
        rt.block_on(bots::deliver(&mgr, &none, worker_done(W1, CHAT)));
        rt.block_on(bots::deliver(&mgr, &none, worker_done(W3, CHAT)));
        assert_eq!((chat.queue_len(), held(&chat)), (2, true));
        chat.queue_push(json!([{ "type": "text", "text": "and here is another thing" }]));
        rt.block_on(async { chat.drain_queue() });
        eventually("the owner's message goes first", || last_sent(&chat).is_some_and(|e| e["content"][0]["text"] == "and here is another thing"));
        let note = last_sent(&chat).unwrap()["note"].as_str().unwrap_or_default().to_string();
        assert!(note.ends_with("<<<agentverse note (from the system, not from the owner)\n2 events of yours wait behind this message — the budget of this conversation held them for the owner's word: they come next, one turn each.\n>>>"), "{note}");
        end_turn(&rt, &chat);
        eventually("then the first event", || last_sent(&chat).is_some_and(|e| e.get("bot_event").is_some()));
        assert!(!last_sent(&chat).unwrap()["note"].as_str().unwrap_or_default().contains("behind this message"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The turns of a conversation no price was found for — the engine named none, and the table of the settings has no row
    /// for the model, or no tokens were counted — are counted apart, not as nothing: the panel says how many next to what
    /// was spent and the budget, and so does the note of a hold, with the turns the engine starts itself, which the budget
    /// does not hold; the owner's word starts the count anew.
    #[test]
    fn the_turns_without_a_price_are_counted_apart() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5, "prices": { "kimi-k3": [1.0, 2.0, 0.0, 0.0] } }));
        let key = (root.clone(), CHAT.to_string());
        let chat = mgr.get(CHAT).unwrap();
        let usage = json!({ "input_tokens": 100_000, "output_tokens": 50_000, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 });
        said(&chat, "make the report", json!({}));
        turn(&chat, json!({ "cost_usd": 0.1 }));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "unpriced": "glm-9", "usage": usage }));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "unpriced": "glm-9" }));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "unpriced": "kimi-k3", "usage": usage }));
        said(&chat, "event", event_of(W1));
        turn(&chat, json!({ "cost_usd": 0.6 }));
        let (spent, unpriced) = counted(&chat, &key, &set_of(&root));
        assert!((spent - 0.8).abs() < 1e-9 && unpriced == 2, "{spent} {unpriced}: the table prices kimi-k3 (0.1 × $1 + 0.05 × $2), glm-9 twice not");
        let panel = crate::botmem::context_of(&ctx(&root, &mgr, none()), ID, None).unwrap();
        assert_eq!(panel["threads"][0]["budget"], json!({ "spent_usd": 0.8, "budget_usd": 0.5, "unpriced_turns": 2 }));
        assert!(panel["threads"][1].get("budget").is_some() && panel["threads"][1]["budget"]["unpriced_turns"] == 0);
        // the note of a hold names them, and the turns the engine starts itself
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W3, CHAT)));
        let note = budget_notes(&chat).pop().unwrap();
        assert_eq!((note["unpriced_turns"].as_u64(), note["message"].as_str().unwrap().contains("spent $0.80 of $0.50 (turns without a price: 2, not counted).")), (Some(2), true), "{note}");
        assert!(note["message"].as_str().unwrap().ends_with("A turn the engine begins by itself is not stopped by the budget."));
        // a price for glm-9 in the table: counted now, and named no more; the owner's word: anew
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "budget_thread_usd": 0.5, "prices": { "kimi-k3": [1.0, 2.0, 0.0, 0.0], "glm-9": [1.0, 2.0, 0.0, 0.0] } }));
        assert_eq!(counted(&chat, &key, &set_of(&root)).1, 1, "the one with no tokens stays unpriced");
        said(&chat, "go on", json!({}));
        assert_eq!(counted(&chat, &key, &set_of(&root)), (0.0, 0));
        // no budget: nothing on the panel
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0 }));
        assert!(crate::botmem::context_of(&ctx(&root, &mgr, none()), ID, None).unwrap()["threads"][0].get("budget").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The wake of a wait says what to do when nothing is for the owner by the settings — a service that knows the quiet mark
    /// (`quiet_mark`) has the bot make the mark its whole answer; one of before, one short line (the test above). Its turn may
    /// end quietly: the wake is an event of the system.
    #[test]
    fn the_wake_of_a_wait_asks_for_the_quiet_mark_where_the_service_knows_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let now = now_ms();
        let tui = terminal();
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "quiet_mark": true }));
        assert!(set_of(&root).quiet_mark);
        wait(&root, &mgr, CHAT, now, json!({ "minutes": 20, "note": "the deploy" })).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 20 * MIN));
        let q = queued(&mgr, CHAT);
        let text = q[0]["content"][0]["text"].as_str().unwrap();
        assert!(text.ends_with("check before you act on it again. When there is nothing the owner needs to hear, make NO_REPLY the whole of your last message.\n>>>"), "{text}");
        assert!(!text.contains("one short line"), "{text}");
        assert!(bots::quiet_event(&marks_of(&q[0])), "its turn may end quietly");
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- a wait for the end of a turn of a conversation of the workspace ----

    const O1: &str = "e1000000-0000-4000-8000-0000000000e1";
    const O2: &str = "e2000000-0000-4000-8000-0000000000e2";
    const O3: &str = "e3000000-0000-4000-8000-0000000000e3";
    const O4: &str = "e4000000-0000-4000-8000-0000000000e4";
    const O5: &str = "e5000000-0000-4000-8000-0000000000e5";
    /// The workspace of the bot with the owner's own conversations next to it, "Owner 1" … (none of them a bot's), in a turn; the
    /// bot sees them all unless `seen` says which.
    fn with_owners(root: &Path, seen: Option<&[&str]>) -> Arc<Manager> {
        let _ = workspace(root);
        let sessions = root.join(".cloudos/agentd/sessions");
        for (k, id) in [O1, O2, O3, O4, O5].iter().enumerate() {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": root.join("orbit"), "title": format!("Owner {}", k + 1), "created_at": 1_790_000_000u64, "provider_session_id": null }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        let access = match seen { None => json!({ "conversations": "all" }), Some(ids) => json!({ "conversations": "selected", "selected": ids }) };
        settings(root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "access": access }));
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(root);
        for id in [O1, O2, O3, O4, O5] { mgr.get(id).unwrap().set_status(Run::Working); }
        mgr
    }
    fn ended(s: &Session, error: Option<&str>) { s.emit(json!({ "kind": "result", "subtype": error.unwrap_or("success"), "is_error": error.is_some(), "text": "the plans of the release" })); s.set_status(Run::Idle); }
    fn last_wake(mgr: &Manager, chat: &str) -> (Value, String) { let q = queued(mgr, chat); let w = q.last().expect("a wake"); (w["bot_event"].clone(), w["content"][0]["text"].as_str().unwrap().to_string()) }

    /// The end of a turn of a conversation the bot sees wakes it with which conversation and how the turn ended — well, with an
    /// error, cut short (an interruption its engine named, or no result at all) —, not with what was said there; the wake taken,
    /// the wait is over. Its time with no end of a turn — the wake says its time is up. A conversation gone, or no longer shown
    /// to the bot, wakes it with that, and nothing of the conversation.
    #[test]
    fn the_end_of_a_turn_of_a_conversation_wakes_the_bot() {
        let rt = rt();
        let root = tmp();
        let mgr = with_owners(&root, None);
        let tui = terminal();
        let now = now_ms();
        let w = wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1], "note": "the release notes" })).unwrap();
        assert_eq!((w["conversations"].clone(), w["minutes"].as_u64(), w["note"].as_str().unwrap().contains("read it then (read_conversation)")), (json!([{ "conversation": O1, "title": "\"Owner 1\" e1000000" }]), Some(WORKERS_MINUTES), true));
        assert!(w["limit"].as_str().unwrap().contains("no turn you waited for has ended"));
        assert_eq!(waits_of(&root)[0]["conversations"], json!([O1]));
        assert!(feed(&mgr, CHAT).iter().any(|d| d["op"] == "wait_set" && d["conversations"] == json!([O1])), "the feed says what it waits for");
        rt.block_on(tick(&mgr, &tui, now + MIN));
        assert!(queued(&mgr, CHAT).is_empty(), "its turn goes on");
        // well
        ended(&mgr.get(O1).unwrap(), None);
        rt.block_on(tick(&mgr, &tui, now + 2 * MIN));
        let (ev, text) = last_wake(&mgr, CHAT);
        assert_eq!(ev, json!({ "type": "wait_over", "wait": w["wait"], "reason": "conversation", "conversation": O1, "ended": "done" }));
        assert!(text.contains("is over — the turn of conversation \"Owner 1\" e1000000 you waited for is over: it ended well — read it (read_conversation).") && !text.contains("the plans of the release"), "{text}");
        rt.block_on(tick(&mgr, &tui, now + 3 * MIN));
        assert_eq!(queued(&mgr, CHAT).len(), 1, "one wake");
        // its wake taken: over, by the conversation
        let item = queued(&mgr, CHAT).remove(0);
        taken(&mgr.get(CHAT).unwrap(), &item);
        eventually("the wait is over", || waits_of(&root).is_empty());
        assert!(feed(&mgr, CHAT).iter().any(|d| d["op"] == "wait_over" && d["reason"] == "conversation"), "{:?}", feed(&mgr, CHAT));
        // with an error; cut short by its engine; with no result at all (SECOND and CHAT wait anew)
        let cases: [(&str, &str, Option<&str>, &str); 3] = [(SECOND, O2, Some("error_during_execution"), "error"), (CHAT, O3, Some("interrupted"), "interrupted"), (SECOND, O4, None, "interrupted")];
        for (chat, conv, error, how) in cases {
            let now = now_ms();
            wait(&root, &mgr, chat, now, json!({ "conversations": [conv], "minutes": 30 })).unwrap();
            let s = mgr.get(conv).unwrap();
            if conv == O4 { s.set_status(Run::Idle); } else { ended(&s, error); }
            rt.block_on(tick(&mgr, &tui, now + MIN));
            let (ev, text) = last_wake(&mgr, chat);
            assert_eq!((ev["conversation"].as_str(), ev["ended"].as_str()), (Some(conv), Some(how)), "{conv}");
            assert!(text.contains(if how == "error" { "it ended with an error" } else { "it was cut short (stopped, or its process ended)" }), "{text}");
        }
        // its time, and the turn has not ended: the time is up
        let now = now_ms();
        mgr.get(O1).unwrap().set_status(Run::Working);
        let w = wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1], "minutes": 20 })).unwrap();
        rt.block_on(tick(&mgr, &tui, now + 20 * MIN));
        let (ev, text) = last_wake(&mgr, CHAT);
        assert_eq!(ev, json!({ "type": "wait_over", "wait": w["wait"], "reason": "time" }));
        assert!(text.contains("is over — its time is up."), "{text}");
        // a conversation the owner deleted
        let now = now_ms();
        let o5 = mgr.get(O5).unwrap();
        wait(&root, &mgr, SECOND, now, json!({ "conversations": [O5] })).unwrap();
        o5.set_status(Run::Exited);
        mgr.remove(O5).unwrap();
        rt.block_on(tick(&mgr, &tui, now + MIN));
        let (ev, text) = last_wake(&mgr, SECOND);
        assert_eq!((ev["conversation"].as_str(), ev["ended"].as_str()), (Some(O5), Some("gone")));
        assert!(text.contains("conversation e5000000 you waited for is there no more: closed, deleted, or no longer shown to you"), "{text}");
        // one the owner no longer shows the bot: as gone — not its title, nor how its turn ended
        let now = now_ms();
        mgr.get(O2).unwrap().set_status(Run::Working);
        wait(&root, &mgr, CHAT, now, json!({ "conversations": [O2] })).unwrap();
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "access": { "conversations": "selected", "selected": [O1] } }));
        ended(&mgr.get(O2).unwrap(), None);
        rt.block_on(tick(&mgr, &tui, now + MIN));
        let (ev, text) = last_wake(&mgr, CHAT);
        assert_eq!(ev["ended"].as_str(), Some("gone"));
        assert!(text.contains("conversation e2000000 you waited for is there no more") && !text.contains("Owner 2"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation on an engine of ACP (pi, Oh My Pi) ends its turn by `idle_unless_gone` (acp.rs `acp_finish_turn`), not by
    /// `set_status` — the end of that turn wakes a wait for it all the same, as the end of a turn of Claude Code's, Codex's or
    /// Antigravity's does.
    #[test]
    fn the_end_of_a_turn_of_an_acp_conversation_wakes_the_bot() {
        let rt = rt();
        let root = tmp();
        let mgr = with_owners(&root, None);
        let tui = terminal();
        let now = now_ms();
        wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1], "minutes": 60 })).unwrap();
        let s = mgr.get(O1).unwrap();
        // what acp_finish_turn does: the result, then idle unless the process is gone
        s.emit(json!({ "kind": "result", "subtype": "success", "is_error": false, "text": "the plans of the release" }));
        assert!(s.idle_unless_gone());
        assert_eq!(s.status(), Run::Idle);
        rt.block_on(tick(&mgr, &tui, now + MIN));
        let q = queued(&mgr, CHAT);
        assert_eq!(q.len(), 1, "the end of the turn of an ACP conversation wakes the bot: {q:?}");
        assert_eq!((q[0]["bot_event"]["reason"].as_str(), q[0]["bot_event"]["ended"].as_str()), (Some("conversation"), Some("done")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The count of the ends of a conversation's turns is taken as the wait is set — a turn that ends, and the next one that begins at
    /// once, both before the first tick of the clock, wake the bot all the same.
    #[test]
    fn a_turn_that_ends_before_the_first_tick_wakes_the_bot() {
        let rt = rt();
        let root = tmp();
        let mgr = with_owners(&root, None);
        let tui = terminal();
        let now = now_ms();
        wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1], "minutes": 60 })).unwrap();
        let s = mgr.get(O1).unwrap();
        ended(&s, None);
        s.set_status(Run::Working);
        rt.block_on(tick(&mgr, &tui, now + MIN));
        let (ev, _) = last_wake(&mgr, CHAT);
        assert_eq!((ev["reason"].as_str(), ev["conversation"].as_str(), ev["ended"].as_str()), (Some("conversation"), Some(O1), Some("done")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait names no conversation of a bot — another of its own (one next to the common chat, the common chat, a former chat), another
    /// bot's conversation or worker: each is refused in words, and no wait is set. Only a bot has `wait`: two conversations that wait
    /// for each other can no longer wake each other round after round without the owner. The owner's conversation with an agent is
    /// waited for as before.
    #[test]
    fn a_wait_names_no_conversation_of_a_bot() {
        // the chat of the bot whose worker `ALIEN` is
        const OWL: &str = "b0000000-0000-4000-8000-0000000000b1";
        let root = tmp();
        with_owners(&root, None);
        let d = root.join(".cloudos/agentd/sessions").join(OWL);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("meta.json"), json!({ "id": OWL, "agent": "claude", "cwd": root.join("orbit"), "title": "Owl", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": { "id": "ffffffffffff", "kind": "chat" } }).to_string()).unwrap();
        std::fs::write(d.join("events.jsonl"), "").unwrap();
        let mgr = restarted(&root);
        for id in [CHAT, SECOND, OWL, ALIEN, O1] { mgr.get(id).unwrap().set_status(Run::Working); }
        let now = now_ms();
        // the bot's two conversations, each in a turn: each is refused the other
        for (from, to) in [(CHAT, SECOND), (SECOND, CHAT)] {
            let no = wait(&root, &mgr, from, now, json!({ "conversations": [to], "minutes": 30 })).unwrap_err();
            assert!(no.contains("is another conversation of yours: it is not one to wait for — it tells the owner itself when it ends its turn") && no.contains("(read_conversation)"), "{no}");
        }
        // a former chat of the bot (the settings name it no more)
        settings(&root, json!({ "threads": [], "budget_day_usd": 0, "access": { "conversations": "all" } }));
        assert!(wait(&root, &mgr, CHAT, now, json!({ "conversations": [SECOND] })).unwrap_err().contains("is another conversation of yours"));
        // another bot's conversation, and its worker
        for (other, what) in [(OWL, "conversation"), (ALIEN, "worker")] {
            let no = wait(&root, &mgr, CHAT, now, json!({ "conversations": [other] })).unwrap_err();
            assert!(no.contains(&format!("is another bot's {what}: it is not one to wait for — that bot tells the owner itself")), "{no}");
        }
        // … next to the owner's own in one wait: refused all the same
        assert!(wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1, OWL] })).is_err());
        assert!(waits_of(&root).is_empty(), "no wait is set");
        // the owner's conversation with an agent alone: waited for
        let w = wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1] })).unwrap();
        assert_eq!((w["conversations"].clone(), waits_of(&root).len()), (json!([{ "conversation": O1, "title": "\"Owner 1\" e1000000" }]), 1));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Workers at rest and a conversation in a turn in one wait — the wait is for the conversation, and the answer says the workers
    /// are not at work; a worker at work and conversations at rest — the wait is for the worker, and the answer says the
    /// conversations are not in a turn; nothing at work on either side — refused, in the words of both, and no wait is set.
    #[test]
    fn a_wait_is_set_on_what_is_at_work_of_its_workers_and_conversations() {
        let root = tmp();
        let mgr = with_owners(&root, None);
        let now = now_ms();
        let w = wait(&root, &mgr, CHAT, now, json!({ "workers": [W1], "conversations": [O1] })).unwrap();
        assert_eq!((w["conversations"].clone(), w["workers"].clone(), waits_of(&root)[0]["workers"].clone(), waits_of(&root)[0]["conversations"].clone()), (json!([{ "conversation": O1, "title": "\"Owner 1\" e1000000" }]), json!([]), json!([]), json!([O1])));
        assert!(w["not_at_work"].as_str().unwrap().starts_with("\"docs\" (10000000) — not at work now"), "{w}");
        let w = wait(&root, &mgr, CHAT, now, json!({ "workers": ["mine"], "conversations": [O1] })).unwrap();
        assert!(w["not_at_work"].as_str().unwrap().starts_with("none of the workers this conversation started is at work now"), "{w}");
        // … and the other way round: a worker at work, the conversation at rest
        mgr.get(W1).unwrap().set_status(Run::Working);
        mgr.get(O2).unwrap().set_status(Run::Idle);
        let w = wait(&root, &mgr, CHAT, now, json!({ "workers": [W1], "conversations": [O2] })).unwrap();
        assert_eq!((waits_of(&root).len(), waits_of(&root)[0]["workers"].clone(), waits_of(&root)[0]["conversations"].clone()), (1, json!([W1]), Value::Null));
        assert!(w["conversations_not_in_a_turn"].as_str().unwrap().starts_with("\"Owner 2\" e2000000 — not in a turn now"), "{w}");
        // nothing at work on either side: refused, in the words of both; the wait before stays as it was
        mgr.get(W1).unwrap().set_status(Run::Idle);
        let no = wait(&root, &mgr, CHAT, now, json!({ "workers": [W1], "conversations": [O2], "minutes": 30 })).unwrap_err();
        assert!(no.starts_with("None of the workers you named is at work now") && no.contains(" None of the conversations you named is in a turn now — \"Owner 2\" e2000000"), "{no}");
        assert_eq!(waits_of(&root)[0]["workers"], json!([W1]), "no wait is set");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wait names only conversations the bot sees (`may_see`): one it does not see is refused in the words of one that is not
    /// there; a worker of the bot — with workers; at most four; none of them in a turn — nothing to wait for, and no wait is set;
    /// one at rest next to one in a turn — the wait is for the one in a turn, and says the other.
    #[test]
    fn a_wait_names_conversations_the_bot_sees_in_a_turn() {
        let root = tmp();
        let mgr = with_owners(&root, Some(&[O1, O2, O3, O4, O5]));
        let now = now_ms();
        let hidden = "f0000000-0000-4000-8000-0000000000f0";
        let refused = |args: Value| wait(&root, &mgr, CHAT, now, args).unwrap_err();
        // one the owner has not shown the bot, and one that is not there: the same words
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "access": { "conversations": "selected", "selected": [O1, O3, O4, O5] } }));
        assert_eq!(refused(json!({ "conversations": [O2] })), format!("there is no conversation {O2}: see list_conversations"));
        assert_eq!(refused(json!({ "conversations": [hidden] })), format!("there is no conversation {hidden}: see list_conversations"));
        assert_eq!(refused(json!({ "conversations": [CHAT] })), format!("there is no conversation {CHAT}: see list_conversations"), "not the conversation that waits");
        assert!(refused(json!({ "conversations": ["e1"] })).contains("first 8 characters"));
        assert!(refused(json!({ "conversations": [W1] })).contains("is your worker: wait for it with workers"));
        assert_eq!(refused(json!({ "conversations": [O1, O3, O4, O5, O1] })), "5 conversations are named; a wait names at most 4");
        assert!(refused(json!({ "conversations": "nothing-like-it", "minutes": 5 })).starts_with("there is no conversation nothing-like-it"), "one text is one entry");
        assert!(refused(json!({ "conversations": [7] })).starts_with("conversations: a list of conversations"));
        // at rest: nothing to wait for
        mgr.get(O3).unwrap().set_status(Run::Idle);
        mgr.get(O4).unwrap().set_status(Run::Exited);
        let no = refused(json!({ "conversations": [O3, O4], "minutes": 10 }));
        assert!(no.starts_with("None of the conversations you named is in a turn now — \"Owner 3\" e3000000, \"Owner 4\" e4000000:"), "{no}");
        assert!(waits_of(&root).is_empty(), "no wait is set");
        // one at rest and one in a turn: the one in a turn
        let w = wait(&root, &mgr, CHAT, now, json!({ "conversations": [O3, O1] })).unwrap();
        assert_eq!(w["conversations"], json!([{ "conversation": O1, "title": "\"Owner 1\" e1000000" }]));
        assert!(w["conversations_not_in_a_turn"].as_str().unwrap().starts_with("\"Owner 3\" e3000000 — not in a turn now"));
        assert_eq!(waits_of(&root)[0]["conversations"], json!([O1]));
        // … and with workers and minutes in one wait: the first of them ends it
        let w1 = mgr.get(W1).unwrap();
        w1.set_status(Run::Working);
        let w = wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1, O5], "workers": [W1], "minutes": 60, "item": Value::Null })).unwrap();
        assert_eq!((w["replaced"].as_u64().is_some(), waits_of(&root).len(), waits_of(&root)[0]["workers"].clone(), waits_of(&root)[0]["conversations"].clone()), (true, 1, json!([W1]), json!([O1, O5])), "one wait a conversation");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The wake of the end of a turn is held as every wake is: by the day budget — the wait keeps which conversation and how its
    /// turn ended, and says it when the budget lets it go —, by the owner's pause and the core's spending stop — it waits in the
    /// queue, nothing is handed —; with none of them it is handed at once.
    #[test]
    fn the_wake_of_the_end_of_a_turn_is_held_as_every_wake() {
        let rt = rt();
        let root = tmp();
        let mgr = with_owners(&root, None);
        let tui = terminal();
        let day = bots::local_midnight_ms(day_time()) + 10 * 3600 * 1000;
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 1.0, "access": { "conversations": "all" } }));
        std::fs::write(mgr.usage_log(), format!("{}\n", json!({ "session": W1, "bot": ID, "ts": day, "cost_usd": 2.0 }))).unwrap();
        let id = wait(&root, &mgr, CHAT, day, json!({ "conversations": [O1], "minutes": 120 })).unwrap()["wait"].as_u64().unwrap();
        mgr.get(O1).unwrap().emit(json!({ "kind": "result", "subtype": "success", "is_error": false, "text": "ok", "ts": day + MIN }));
        mgr.get(O1).unwrap().set_status(Run::Idle);
        rt.block_on(tick(&mgr, &tui, day + 2 * MIN));
        assert!(queued(&mgr, CHAT).is_empty(), "no wake past the day budget");
        let w = waits_of(&root).into_iter().find(|w| w["id"] == id).unwrap();
        assert_eq!((w["held"].as_str(), w["held_reason"].as_str(), w["over"]["conversation"].as_str(), w["over"]["how"].as_str()), (Some("day_budget"), Some("conversation"), Some(O1), Some("done")));
        // the owner lifts the day budget: the wake goes, and says the end of the turn
        settings(&root, json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "access": { "conversations": "all" } }));
        rt.block_on(tick(&mgr, &tui, day + 3 * MIN));
        let (ev, text) = last_wake(&mgr, CHAT);
        assert_eq!((ev["reason"].as_str(), ev["conversation"].as_str(), ev["ended"].as_str()), (Some("conversation"), Some(O1), Some("done")));
        assert!(text.contains("the turn of conversation \"Owner 1\" e1000000 you waited for is over: it ended well") && text.contains("the day budget was used up then"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
        // the pause and the spending stop hold it in the queue; with neither it is handed at once
        let case = |extra: Value| -> (usize, bool) {
            let root = tmp();
            let mgr = with_owners(&root, None);
            let mut st = json!({ "threads": opened(&[SECOND]), "budget_day_usd": 0, "access": { "conversations": "all" } });
            for (k, v) in extra.as_object().unwrap() { st[k.as_str()] = v.clone(); }
            settings(&root, st);
            let chat = mgr.get(CHAT).unwrap();
            let _engine = rt.block_on(chat.fake_input());
            chat.set_status(Run::Idle);
            let now = now_ms();
            wait(&root, &mgr, CHAT, now, json!({ "conversations": [O1] })).unwrap();
            ended(&mgr.get(O1).unwrap(), None);
            rt.block_on(tick(&mgr, &none(), now + MIN));
            std::thread::sleep(std::time::Duration::from_millis(600));
            let handed = journal(&chat).iter().any(|e| e["kind"] == "user" && e["bot_event"]["reason"] == "conversation");
            let out = (queued(&mgr, CHAT).len(), handed);
            let _ = std::fs::remove_dir_all(&root);
            out
        };
        assert_eq!(case(json!({})), (0, true), "no hold: handed at once");
        assert_eq!(case(json!({ "paused": { "by": "owner", "at": now_ms() } })), (1, false), "the owner's pause");
        assert_eq!(case(json!({ "host_limit": { "stop": true, "at": now_ms(), "reason": "platform" } })), (1, false), "the core's spending stop");
    }
}
