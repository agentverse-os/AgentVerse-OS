//! The rooms over a core and an adapter in miniature (tests of roomrun.rs): a workspace that starts and stops, chats with journals, the ledger of the inbox,
//! engines that answer when the test says so. Whatever the service does goes through its real modules — the inbox, the wakes, the hub, the bots' records.
//!
//! The adapter answers in the words and the numbers of the real one (cloudd api.rs, agentd session.rs, botinbox.rs, botroom.rs), and is no kinder than it is: a
//! number is over for it with the first `result` behind its message, whatever the agent has left at work; a helper's report begins a turn the record does not show
//! at first, or lies in line behind the one that runs (`behind`: the log of a live server); a message waits until such a turn is over (or is written into it, and
//! gets one of its own behind it: `into`); the engine may be quicker than the line of what it was given; an adapter that goes writes nothing of that, and a line
//! when it is back. A request may be the last one the service ever makes, be answered by nobody or by half, or refused by the core itself (`Fault`). What is said
//! here of the adapter real.rs holds against its own program.
mod all;
mod both;
mod change;
mod chats;
mod files;
mod harm;
mod jobs;
mod live;
mod marks;
mod real;
mod small;
use crate::bots::Bot;
use crate::roomrules::{State, OWNER};
use crate::rooms::{self, Line, Member, Room, Row};
use crate::roomrun::{self, Message, Wrong};
use crate::App;
use axum::extract::{Path, Query, State as Of};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

pub const WS: &str = "orbit-api";
pub const P: &str = "a1b2c3d4e5f6";
pub const S: &str = "b1b2c3d4e5f6";
pub const L: &str = "c1b2c3d4e5f6";
pub const ROOM: &str = "rm_0123456789ab";

/// All that an agent has said to one message, or to nobody (`n` — the number it came under): turn by turn; whether it was stopped, whether the rest of it went with its process.
/// `blurred` — the engine took it and another one in an order nobody can read out of the journal.
#[derive(Default, Clone, Debug)]
pub struct Matter { pub n: Option<i64>, pub said: Vec<String>, pub over: bool, pub blurred: bool, /// … by somebody's stop, in the middle of its turn
    pub stopped: bool }
/// A chat of the workspace: its record, its journal, what waits in its queue. `turn` — the number whose end the adapter waits for; `dead` — its engine does not start, whatever waits; `hangs` — it starts, and
/// never comes up: the adapter waits for its first word for ever.
#[derive(Default, Clone)]
pub struct Chat { pub made: Value, pub status: String, pub journal: Vec<Value>, pub queue: Vec<(i64, Value)>, pub turn: Option<i64>, pub cost: f64, pub asleep: bool, pub extra: Value, pub at: usize, pub dead: bool, pub hangs: bool,
    /// its engine is in a turn, and for which matter; one it has begun by itself the record does not show at first
    pub runs: Option<usize>, pub itself: bool, /// the matters written into the turn that runs, and the last one that was spoken to
    pub line: VecDeque<usize>, pub last: Option<usize>, /// … those whose message the turn that runs has heard in the middle (`Core::hears`): what it says is their answer too
    pub joined: Vec<usize>,
    /// the helpers and the commands at work, and which matter has started each; the reports this turn has heard; those that came while it was at work lie in line for a turn of their own: of which matters
    pub tasks: Vec<Value>, pub of: HashMap<String, usize>, /// where the message of each matter stands
    pub asked: HashMap<usize, i64>, pub heard: usize, pub lying: Vec<usize>, /// its turn has ended, and what the engine writes behind that is on its way
    pub due: bool, /// the limit of its sign-in has cut a turn off, of which matter and number: the adapter goes on with it when that is over, a look of its clock later (`waits` — that look is to come)
    pub off: Option<(usize, Option<i64>)>, pub waits: bool, /// … under which name: the adapter names it by the last message that stood in the journal then, whosever turn was cut (agentd botlimit.rs `turn_ended`; roomrig/real/in_order.rs)
    pub named: i64, /// its process went with the adapter, and nobody has written that down yet
    pub cut: bool, /// how far its journal went when the hub was told last, and when that was (s): the record's last activity
    pub shown: i64, pub touched: usize,
    /// the events of the adapter's own that wait for the end of a turn (`brings`)
    pub back: Vec<Value>,
    /// everything its socket has said, the journal and what is typed between (`Core::types`)
    pub wire: Vec<Value>, /// what time it was when the hub was told last (s): its events have it
    pub clock: usize }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault { /// the service dies before the core does it, after it
    KillBefore, KillAfter, /// nobody answers: not done, done
    DeafBefore, DeafAfter, /// the core has an error of its own before it asks anybody
    Sick, /// done, and the answer breaks off on its way: it comes as nothing, and as a good one
    Torn, /// nobody answers until the test says so (`go`)
    Hold }
pub const FAULTS: [Fault; 6] = [Fault::KillBefore, Fault::KillAfter, Fault::DeafBefore, Fault::DeafAfter, Fault::Sick, Fault::Torn];
#[derive(Default)]
pub struct Core {
    /// the bots have main chats here, into which the owner writes (msgrig.rs)
    pub mains: AtomicBool,
    pub stopped: AtomicBool, pub away: AtomicBool, pub old: AtomicBool,
    /// the next so many deliveries reach the adapter and their answers do not come back
    pub lost: AtomicUsize,
    /// the next so many settings files are not written
    pub no_file: AtomicUsize,
    pub made: AtomicUsize, pub chats: Mutex<BTreeMap<String, Chat>>, pub files: Mutex<HashMap<String, String>>,
    /// number → `{state, why?, turn?, user?, result?}`, and the body it was delivered with
    pub ledger: Mutex<BTreeMap<i64, Value>>, pub bodies: Mutex<BTreeMap<i64, Value>>,
    pub calls: Mutex<Vec<String>>, pub v: AtomicUsize,
    /// the next so many stops of a chat leave something of it running; the core does not reach Coder; the workspace was deleted
    pub deaf: AtomicUsize, pub unknown: AtomicBool, pub lost_ws: AtomicBool,
    /// the test's clock, s
    pub clock: AtomicUsize,
    /// what the engine writes behind the end of a turn comes only at `catches_up`: a look may fall in between
    pub late: AtomicBool,
    /// what lies in line is taken before the message that waits there (the engine takes the message first)
    pub turned: AtomicBool,
    /// a message is written into a turn the engine makes by itself: the adapter keeps it back until that one is over (agentd botroom.rs `holds_back`)
    pub into: AtomicBool,
    /// the adapter gives a main chat its next message at the very end of a turn, before the engine writes the empty ones behind it, and takes each of those for the end of what it has given: the next one goes at once (roomrig/real/in_order.rs)
    pub quick: AtomicBool,
    /// a turn a bot has brought himself is not taken, for this word: his pause, his day budget (agentd botinbox.rs `declined`)
    pub declines: Mutex<Option<String>>,
    /// all that was said, by whom; which matter was heard in the turn of which (`hears`)
    pub matters: Mutex<Vec<Matter>>, pub both: Mutex<Vec<(usize, usize)>>,
    /// the k-th request goes wrong; how many there were, what they were; the service is dead
    pub fault: Mutex<Option<(usize, Fault)>>, /// … or the next one that has these words in its method and address
    pub on: Mutex<Option<(String, Fault)>>, /// from the first of these requests to the last of them nobody answers
    pub deaf_for: Mutex<Option<(usize, usize)>>, pub count: AtomicUsize, pub hits: Mutex<Vec<String>>, pub killed: tokio::sync::Notify, pub go: tokio::sync::Notify,
    /// the chats that cannot be made, with the refusal; the journals that do not read, with it
    pub no_chat: Mutex<Option<(u16, String)>>, pub no_journal: Mutex<Option<(u16, String)>>,
    /// the most turns of numbers at once
    pub most: AtomicUsize,
    /// the owner's day limit of spending is used up
    pub spent: AtomicBool,
    /// the disk of the workspace, as far as the files of the rooms and the boxes of the reports go: what lies where, its directories, what was written there, path by path; how many bytes more it takes (None — as many as come)
    pub disk: Mutex<BTreeMap<String, Vec<u8>>>, /// … when each file was written, by the clock of the test (s); those that are links to something else
    pub times: Mutex<BTreeMap<String, i64>>, pub links: Mutex<std::collections::BTreeSet<String>>, pub dirs: Mutex<std::collections::BTreeSet<String>>, pub wrote: Mutex<Vec<String>>, pub space: Mutex<Option<usize>>, /// nothing there can be deleted: it is another user's
    pub stuck: AtomicBool, /// the loop of the boxes (channels.rs `start`) goes with the work of the rooms (`run`): bots hand files in
    pub boxes: AtomicBool,
}
/// The path of a file of the rooms, of a box of the reports, of the work the bots do in home, as the adapter takes it (agentd fs.rs `resolve`); None — another one: the settings of the bots, which stand in `Core::files`.
fn on_disk(path: &str) -> Option<String> { let p = path.replacen("~/", "/home/coder/", 1); (p.contains("/agentverse-files") || p.contains("/.cloudos/outbox") || p == "/home/coder" || p.strip_prefix("/home/coder/").is_some_and(|r| !r.starts_with('.'))).then_some(p) }
/// A directory and those it lies in.
fn above(path: &str) -> Vec<String> { path.match_indices('/').map(|(i, _)| i).skip(1).chain([path.len()]).map(|i| path[..i].to_string()).collect() }
impl Chat {
    fn put(&mut self, mut e: Value) -> i64 { let n = self.seq() + 1; e["seq"] = json!(n); if e.get("ts").is_none() && self.clock > 0 { e["ts"] = json!(self.clock * 1000); } self.wire.push(e.clone()); self.journal.push(e); n }
    /// The adapter has come back to this chat: a line, and a process anew — before anything else is written there (agentd session.rs `resume_live`).
    fn comes_back(&mut self) { if std::mem::take(&mut self.cut) { self.put(json!({ "kind": "system", "subtype": "agentd_restart" })); self.put(json!({ "kind": "spawn" })); } }
    /// A bot's place in a room. (Any other one is his main chat, a worker of his: the owner's own messages come into it, and the adapter does less for it — msgrig.rs.)
    fn of_a_room(&self) -> bool { self.made["origin"] == "room" }
    fn seq(&self) -> i64 { self.journal.last().and_then(|e| e["seq"].as_i64()).unwrap_or(0) }
    /// A turn begins: the engine says so at once; the record shows it — of one it begins by itself only from its first whole answer on.
    fn begins(&mut self, matter: usize, shown: bool) { self.put(json!({ "kind": "init" })); self.runs = Some(matter); self.itself = !shown; if shown { self.status = "working".into(); } }
}
impl Core {
    fn matter(&self, n: Option<i64>) -> usize { let mut m = self.matters.lock().unwrap(); m.push(Matter { n, ..Default::default() }); m.len() - 1 }
    /// What the engine writes behind the end of a turn: an empty turn for every report that one has heard; then the next real one, for the message written into it, or for what lies in line.
    fn behind(&self, c: &mut Chat) {
        for _ in 0..std::mem::take(&mut c.heard) { c.put(json!({ "kind": "init" })); c.put(json!({ "kind": "result", "text": "" })); }
        let turned = self.turned.load(SeqCst) && !c.lying.is_empty() && !c.line.is_empty();
        if turned { let mut m = self.matters.lock().unwrap(); for k in c.lying.iter().chain(&c.line) { m[*k].blurred = true; } }
        if let Some(m) = if turned { None } else { c.line.pop_front() } { c.begins(m, false); } else if let Some(m) = std::mem::take(&mut c.lying).into_iter().max() { c.heard = 1; c.begins(m, false); }
    }
    /// He leaves something at work in his turn.
    fn starts(&self, c: &mut Chat, kind: &str) {
        if c.runs.is_none() { self.its_own(c); }
        let id = format!("{}{}", if kind == "local_agent" { "h" } else { "c" }, c.seq());
        let t = json!({ "task_id": id, "task_type": kind, "status": "running", "started_at": 1_000 });
        let mut e = t.clone(); (e["kind"], e["subtype"]) = (json!("task"), json!("task_started")); c.put(e);
        c.tasks.push(t); c.of.insert(id, c.runs.unwrap());
    }
    /// The adapter gives the engine the next message of the queue.
    pub fn begin(&self, chat: &str) {
        let mut all = self.chats.lock().unwrap();
        let Some(c) = all.get_mut(chat) else { return };
        c.comes_back();
        if c.dead && !c.queue.is_empty() { c.status = "exited".into(); return }
        // (the limit is over: at the next look of its clock the adapter goes on with what it had cut, and what waits in the queue comes behind that)
        // (… written into a turn the engine has begun by itself, in a chat of the owner's: it waits behind that one)
        let within = !c.of_a_room() && (c.runs.is_some() || c.due) && c.status == "idle";
        if let Some((m, n)) = c.off.filter(|_| c.runs.is_none() && !c.due || within) {
            if c.extra["limit_until"].as_i64().is_some_and(|u| u > self.clock.load(SeqCst) as i64 * 1000) { return }
            let qid = format!("limit:{}", c.named);
            if !std::mem::take(&mut c.waits) { (c.extra, c.waits) = (json!({ "queued": [{ "id": "q1", "qid": qid }] }), true); self.v.fetch_add(1, SeqCst); return }
            (c.off, c.extra, c.turn, c.waits) = (None, json!({}), n, false);
            // (the engine may be quicker than the line)
            let line = json!({ "kind": "user", "content": [{ "type": "text", "text": "go on" }], "qid": qid });
            if within { c.put(line); c.line.push_back(m); c.status = "working".into(); } else if m % 2 == 0 { c.put(line); c.begins(m, true); } else { c.begins(m, true); c.put(line); }
            self.v.fetch_add(1, SeqCst);
            return
        }
        if c.hangs && !c.queue.is_empty() { if c.status != "starting" { c.put(json!({ "kind": "spawn" })); c.status = "starting".into(); } return }
        if !self.into.load(SeqCst) && c.of_a_room() && (c.runs.is_some() || c.due) { return }
        if c.turn.is_some() || matches!(c.status.as_str(), "waiting" | "working") || c.queue.is_empty() || c.extra["limit_until"].as_i64().is_some_and(|u| u > self.clock.load(SeqCst) as i64 * 1000) { return }
        // (what holds its queue: whoever lets it go clears `extra` — and the owner's word goes past his pause, the budget, the end of a chain)
        let owners = self.bodies.lock().unwrap().get(&c.queue[0].0).is_some_and(|b| b["by"] == OWNER || b["kind"] != "room");
        match c.extra["waits_for"].as_str() { None => {} Some("budget" | "pause" | "limit") if owners => c.extra = json!({}), _ => return }
        let (n, content) = c.queue.remove(0);
        let body = self.bodies.lock().unwrap().get(&n).cloned().unwrap_or(Value::Null);
        // (the owner's own message, his answer to a question of the bot's — under a number of the adapter's own, here one below nought —, a turn of a room)
        let seq = c.put(match body["kind"].as_str() { Some("room") => json!({ "kind": "user", "content": content, "qid": format!("in:{n}"), "bot_event": { "type": "room", "by": body["by"] } }), Some("answer") => json!({ "kind": "user", "content": content, "qid": format!("ans:e1:{}", -n), "item_answer": body["item_answer"] }), _ => json!({ "kind": "user", "ts": self.clock.load(SeqCst) * 1000, "content": content, "qid": format!("in:{n}") }) });
        let m = self.matter(Some(n));
        c.asked.insert(m, seq);
        c.turn = Some(n); c.asleep = false;
        // (into a turn the engine has begun by itself, which the record does not show: it waits behind that one)
        if c.runs.is_some() || c.due { c.line.push_back(m); c.status = "working".into(); } else { c.begins(m, true); }
        if n > 0 { let mut e = json!({ "n": n, "state": "taken", "turn": "running" }); if body["kind"] == "room" { e["user"] = json!(seq); } self.ledger.lock().unwrap().insert(n, e); }
        self.v.fetch_add(1, SeqCst);
        let now = all.values().filter(|c| c.turn.is_some() && c.status == "working").count();
        self.most.fetch_max(now, SeqCst);
    }
    /// The engine of `chat` ends its turn with `text` (`how` — `answered`, `error`, `stopped`). One that is in none has begun one: a worker came back, a wait ended.
    pub fn end(&self, chat: &str, how: &str, text: &str) {
        let quick;
        { let mut all = self.chats.lock().unwrap(); let c = all.get_mut(chat).unwrap(); if c.runs.is_none() { self.its_own(c); }
          let (n, m) = (c.turn.take(), c.runs.take().unwrap());
          // (a tool that comes back lets it hear what was written into the turn meanwhile: what waits for a turn of its own has met none — `hears`)
          if c.line.is_empty() {
              c.put(json!({ "kind": "assistant", "content": [{ "type": "text", "text": "I look around." }, { "type": "tool_use", "id": "t", "name": "Read", "input": {} }] }));
              c.put(json!({ "kind": "tool_result", "content": [] }));
          }
          if !text.is_empty() { c.put(json!({ "kind": "assistant", "content": [{ "type": "text", "text": text }] })); }
          // (the owner's stop takes the helpers with it)
          if how == "stopped" && c.of_a_room() { self.halt(c); }
          // (Codex gives his last message alone, Claude Code all that the turn has said)
          let s = c.put(json!({ "kind": "result", "text": if how == "error" || c.made["agent"] == "codex" { text.to_string() } else { format!("I look around.\n\n{text}") }, "is_error": how == "error", "stopped": how == "stopped" }));
          { let mut all = self.matters.lock().unwrap(); for m in std::mem::take(&mut c.joined).into_iter().chain([m]) { if how == "answered" { all[m].said.push(text.into()); } else { all[m].over = true; all[m].stopped |= how == "stopped"; } } }
          c.status = "idle".into(); c.itself = false; c.cost += 0.05; c.last = Some(m);
          if let Some(n) = n.filter(|n| *n > 0) { let mut l = self.ledger.lock().unwrap(); let e = l.get_mut(&n).unwrap(); e["turn"] = json!(if how == "answered" && crate::roomtext::quiet(text) { "quiet" } else { how }); e["turn_at"] = json!(self.v.load(SeqCst) + 1); if c.of_a_room() { e["result"] = json!(s); } e["text"] = json!(text.chars().take(300).collect::<String>()); }
          quick = self.quick.load(SeqCst) && !c.of_a_room();
          if self.late.load(SeqCst) || quick { c.due = true; } else { self.behind(c); } }
        self.v.fetch_add(1, SeqCst);
        if quick { self.goes_on(chat); }
        self.begin(chat);
    }
    /// The adapter is quicker than the engine (`quick`).
    fn goes_on(&self, chat: &str) {
        let heard = std::mem::take(&mut self.chats.lock().unwrap().get_mut(chat).unwrap().heard);
        for _ in 0..heard {
            self.begin(chat);
            let mut all = self.chats.lock().unwrap();
            let c = all.get_mut(chat).unwrap();
            c.put(json!({ "kind": "init" })); c.put(json!({ "kind": "result", "text": "" }));
            c.status = "idle".into();
            if let Some(n) = c.turn.take().filter(|n| *n > 0) { let mut l = self.ledger.lock().unwrap(); let e = l.get_mut(&n).unwrap(); (e["turn"], e["turn_at"]) = (json!("answered"), json!(self.v.load(SeqCst) + 1)); }
        }
        self.begin(chat);
        let mut all = self.chats.lock().unwrap();
        let c = all.get_mut(chat).unwrap();
        c.due = false;
        // (what it has been given meanwhile it takes first)
        let status = c.status.clone();
        self.behind(c);
        if c.runs.is_some() && status == "working" { (c.status, c.itself) = (status, false); }
    }
    /// His turn falls before he has said a word in it.
    pub fn falls(&self, chat: &str, words: &str) {
        self.set(chat, |c| { let (n, m) = (c.turn.take(), c.runs.take().unwrap()); c.put(json!({ "kind": "result", "text": words, "is_error": true })); self.matters.lock().unwrap()[m].over = true; (c.status, c.itself, c.last) = ("idle".into(), false, Some(m)); if let Some(n) = n.filter(|n| *n > 0) { let mut l = self.ledger.lock().unwrap(); let e = l.get_mut(&n).unwrap(); (e["turn"], e["turn_at"], e["text"]) = (json!("error"), json!(self.v.load(SeqCst) + 1), json!(words)); } });
        self.begin(chat);
    }
    /// The limit of the sign-in cuts his turn off, until `until` (ms). A number is not over by that: the adapter goes on with it.
    pub fn limits(&self, chat: &str, until: i64) {
        let (n, joined) = { let all = self.chats.lock().unwrap(); (all[chat].turn, all[chat].joined.clone()) };
        let was = n.and_then(|n| self.ledger.lock().unwrap().get(&n).cloned());
        // (what waits in the queue waits behind it)
        self.set(chat, |c| { c.turn = None; c.extra = json!({ "limit_until": i64::MAX }); });
        self.end(chat, "error", "You've hit your limit");
        self.set(chat, |c| {
            let (m, mut all) = (c.last.unwrap(), self.matters.lock().unwrap());
            // (cut before, and once more now in a turn the engine had begun by itself: one continuation goes on for both, and the number of the first one is over with it — agentd session.rs `cut_ending`)
            let was = c.off.filter(|w| w.0 != m);
            if let Some((k, _)) = was { all[k].over = true; }
            all[m].over = false;
            for k in &joined { all[*k].over = false; }
            c.joined = joined;
            (c.off, c.waits, c.extra) = (Some((m, n.or(was.and_then(|w| w.1)))), false, json!({ "waits_for": "limit", "limit_until": until }));
            // (an engine that has cut two of them goes on under the first name while that one waits)
            if was.is_none() { c.named = c.journal.iter().rev().find(|e| e["kind"] == "user").and_then(|e| e["seq"].as_i64()).unwrap_or(0); }
        });
        if let (Some(n), Some(was)) = (n, was) { self.ledger.lock().unwrap().insert(n, was); }
    }
    /// What the limit had cut goes on no more: its number, if it had one, is over.
    fn called_off(&self, c: &mut Chat) { if let Some((m, n)) = c.off.take() { self.matters.lock().unwrap()[m].over = true; if let Some(n) = n.filter(|n| *n > 0) { let mut l = self.ledger.lock().unwrap(); let e = l.get_mut(&n).unwrap(); (e["turn"], e["turn_at"]) = (json!("stopped"), json!(self.v.load(SeqCst) + 1)); } } }
    pub fn catches_up(&self) { self.late.store(false, SeqCst); for c in self.chats.lock().unwrap().values_mut() { if std::mem::take(&mut c.due) { self.behind(c); } } self.v.fetch_add(1, SeqCst); }
    /// The turn ends with `text`, and `n` helpers of his go on in the background.
    pub fn helps(&self, chat: &str, n: usize, text: &str) {
        self.set(chat, |c| for _ in 0..n { self.starts(c, "local_agent"); });
        self.end(chat, "answered", text);
    }
    /// … and a command he has left running.
    pub fn leaves(&self, chat: &str, text: &str) {
        self.set(chat, |c| self.starts(c, "local_bash"));
        self.end(chat, "answered", text);
    }
    /// A helper has done its part, or a command is over: the engine begins a turn for it by itself — of the matter that has started it —, and the record does not show it yet; while a turn runs, the report
    /// lies in line.
    pub fn reports(&self, chat: &str) {
        { let mut all = self.chats.lock().unwrap(); let c = all.get_mut(chat).unwrap(); if c.tasks.is_empty() { return }
          let t = c.tasks.remove(0); let agent = t["task_type"] == "local_agent";
          for (sub, status) in [("task_updated", "completed"), ("task_notification", "completed")] { c.put(json!({ "kind": "task", "subtype": sub, "task_id": t["task_id"], "status": status })); }
          if agent { c.heard += 1; }
          let m = c.of[t["task_id"].as_str().unwrap()];
          if c.runs.is_some() || c.due { c.lying.push(m); } else { c.begins(m, false); } }
        self.v.fetch_add(1, SeqCst);
    }
    /// The engine hears what was written into the turn that runs with the next request it makes there: when a tool has come back (agentd botlimit.rs `stands_for`). None of that has a turn of its own then.
    pub fn hears(&self, chat: &str) {
        self.set(chat, |c| {
            if c.runs.is_none() || c.line.is_empty() { return }
            c.put(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t3", "name": "Read", "input": {} }] }));
            c.put(json!({ "kind": "tool_result", "content": [] }));
            self.joins(c);
            (c.itself, c.status) = (false, "working".into());
        });
    }
    /// … whatever stands in line is heard in the turn that runs, and has none of its own.
    fn joins(&self, c: &mut Chat) {
        let Some(runs) = c.runs else { return };
        let all: Vec<usize> = c.line.drain(..).collect();
        if all.is_empty() { return }
        self.both.lock().unwrap().extend(all.iter().chain(&c.joined).map(|k| (*k, runs)));
        c.joined.extend(all);
    }
    /// Its turn is seen from its first whole answer on.
    pub fn speaks(&self, chat: &str) { self.set(chat, |c| if c.runs.is_some() && c.itself { c.put(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t2", "name": "Bash", "input": {} }] })); c.itself = false; c.status = "working".into(); }); }
    /// Everything he has left at work is stopped with him, and wakes nobody.
    fn halt(&self, c: &mut Chat) { for t in c.tasks.extract_if(.., |t| t["task_type"] == "local_agent").collect::<Vec<_>>() { c.put(json!({ "kind": "task", "subtype": "task_updated", "task_id": t["task_id"], "status": "killed" })); self.matters.lock().unwrap()[c.of[t["task_id"].as_str().unwrap()]].over = true; } }
    pub fn set(&self, chat: &str, f: impl FnOnce(&mut Chat)) { f(self.chats.lock().unwrap().get_mut(chat).unwrap()); self.v.fetch_add(1, SeqCst); }
    /// The chat begins a turn of its own: a worker came back, a wait ended (the adapter gives it a message for that).
    pub fn alone(&self, chat: &str) { self.set(chat, |c| self.its_own(c)); }
    fn its_own(&self, c: &mut Chat) { self.told(c, "worker_done") }
    /// The adapter gives it such an event, and it begins a turn for that: `ev` — what stands in its message.
    pub fn event(&self, chat: &str, ev: Value) { self.set(chat, |c| { c.comes_back(); let m = self.matter(None); let seq = c.put(json!({ "kind": "user", "content": [{ "type": "text", "text": ev["text"].as_str().unwrap_or("x") }], "bot_event": ev })); c.asked.insert(m, seq); c.begins(m, true); }); }
    /// The adapter gives it a message of its own.
    fn told(&self, c: &mut Chat, event: &str) { c.comes_back(); let m = self.matter(None); let seq = c.put(json!({ "kind": "user", "content": [{ "type": "text", "text": "x" }], "bot_event": { "type": event } })); c.asked.insert(m, seq); c.begins(m, true); }
    /// Bot `b` starts a worker from `chat`; its id.
    pub fn worker(&self, b: &str, chat: &str) -> String {
        let id = format!("5e56{:04}-0000-4000-8000-000000000000", self.made.fetch_add(1, SeqCst) + 1);
        self.chats.lock().unwrap().insert(id.clone(), Chat { made: json!({ "title": "the build", "bot": { "id": b, "kind": "worker", "by": chat } }), status: "working".into(), extra: json!({}), at: self.clock.load(SeqCst), ..Default::default() });
        self.v.fetch_add(1, SeqCst);
        id
    }
    /// He gives work to a worker in the turn that runs: the call and its answer stand in his journal (agentd bots.rs `start_worker`); the worker's id.
    pub fn gives(&self, b: &str, chat: &str) -> String {
        let id = self.worker(b, chat);
        self.set(chat, |c| self.calls(c, "start_worker", &json!({ "engine": "claude", "status": "working", "title": "the build", "worker": id }))); id
    }
    /// … or more of it to one he has.
    pub fn gives_more(&self, chat: &str, worker: &str) { self.set(chat, |c| self.calls(c, "message_worker", &json!({ "queued": false, "status": "working", "worker": worker }))); self.set(worker, |c| c.status = "working".into()); }
    /// He sets a wait, and is woken at `until` (ms).
    pub fn waits(&self, chat: &str, until: i64) { self.set(chat, |c| { self.calls(c, "wait", &json!({ "minutes": 30, "until": until, "wait": 7, "workers": [] })); c.extra["wait_until"] = json!(until); }); }
    fn calls(&self, c: &mut Chat, tool: &str, out: &Value) {
        let id = format!("tu-{}", c.seq());
        c.put(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": format!("mcp__bot__{tool}"), "input": {} }] }));
        c.put(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": [{ "type": "text", "text": out.to_string() }] }] }));
    }
    /// A worker's turn is over: its event goes to the chat that has started it (agentd bots.rs `deliver`), and begins a turn there — or lies in the queue while one runs. (`brings` gives it to him then.)
    pub fn comes_back(&self, worker: &str) {
        self.set(worker, |c| { c.status = "idle".into(); c.cost += 0.2; }); let chat = self.chats.lock().unwrap()[worker].made["bot"]["by"].as_str().unwrap().to_string();
        let event = json!({ "kind": "user", "qid": format!("ev:{worker}:9:{}", self.clock.load(SeqCst) * 1000), "content": [{ "type": "text", "text": "<<<agentverse event" }], "bot_event": { "type": "worker_done", "worker": worker, "title": "the build" } });
        self.set(&chat, |c| c.back.push(event)); self.brings(&chat);
    }
    /// The wait is over: he is woken.
    pub fn wakes_him(&self, chat: &str) { self.set(chat, |c| { if let Some(o) = c.extra.as_object_mut() { o.remove("wait_until"); } c.back.push(json!({ "kind": "user", "qid": "wait:1:7", "content": [{ "type": "text", "text": "<<<agentverse event" }], "bot_event": { "type": "wait_over", "wait": 7 } })); }); self.brings(chat); }
    /// What has come for him while he was in a turn begins the next one.
    pub fn brings(&self, chat: &str) { if self.chats.lock().unwrap().get(chat).is_none_or(|c| c.back.is_empty()) { return } self.set(chat, |c| if c.runs.is_none() && c.turn.is_none() && !c.due && c.status == "idle" && !c.back.is_empty() { let e = c.back.remove(0); let m = self.matter(None); let seq = c.put(e); c.asked.insert(m, seq); c.begins(m, true); }); }
    /// The number `n` is taken back (agentd botroom.rs `take_back`): out of the queue, or its turn alone stopped, with the helpers it has.
    fn off(&self, chat: &str, n: i64) {
        let runs = { let mut all = self.chats.lock().unwrap(); let Some(c) = all.get_mut(chat) else { return }; let k = c.queue.len(); c.queue.retain(|q| q.0 != n); if c.queue.len() < k { self.ledger.lock().unwrap().insert(n, json!({ "n": n, "state": "dropped", "why": "removed" })); } if c.off.is_some_and(|o| o.1 == Some(n)) { self.called_off(c); } c.turn == Some(n) };
        if runs { self.end(chat, "stopped", ""); }
        self.v.fetch_add(1, SeqCst);
    }
    /// ■ (agentd botroom.rs `stop`): the queue, the turn, the helpers, the workers. Whether nothing of it runs any more.
    fn stop(&self, chat: &str) -> bool {
        if self.deaf.load(SeqCst) > 0 { self.deaf.fetch_sub(1, SeqCst); return false }
        let runs = { let mut all = self.chats.lock().unwrap(); for w in all.values_mut().filter(|w| w.made["bot"]["by"] == chat) { w.status = "exited".into(); }
            let x = all.get_mut(chat).unwrap();
            self.called_off(x);
            // (what holds him holds him still — the limit of his sign-in, his pause, the budget of the chat —: nothing goes on by itself behind it any more. The slot he waited for he needs no more)
            if !(x.extra["limit_until"].is_i64() || matches!(x.extra["waits_for"].as_str(), Some("budget" | "pause"))) { x.extra = json!({}); } else if let Some(o) = x.extra.as_object_mut() { o.remove("pending"); }
            for (n, _) in std::mem::take(&mut x.queue) { self.ledger.lock().unwrap().insert(n, json!({ "n": n, "state": "dropped", "why": "removed" })); }
            // (an engine that is on its way up has no turn to interrupt: it may speak yet)
            if x.status == "starting" { return false }
            if x.runs.is_none() { self.halt(x); } x.runs.is_some() || x.status == "waiting" };
        if runs { self.end(chat, "stopped", ""); }
        self.v.fetch_add(1, SeqCst);
        // (a report that had come before it is taken up in a turn of its own: the next asking finds that one)
        self.chats.lock().unwrap().get(chat).is_none_or(|c| c.runs.is_none() && !c.due)
    }
    /// ■ in any other chat (agentd session.rs `interrupt`): the turn that runs, and nothing else — the helpers go on, the queue does.
    fn interrupts(&self, chat: &str) {
        let runs = self.chats.lock().unwrap().get(chat).is_some_and(|c| c.runs.is_some() || c.status == "waiting");
        if runs { self.set(chat, |c| { c.extra = json!({}); }); self.end(chat, "stopped", ""); }
    }
    /// One of the helpers, or a command he has left running, is stopped: nobody hears of it.
    pub fn stops_task(&self, chat: &str, id: &str) {
        self.set(chat, |c| { let Some(k) = c.tasks.iter().position(|t| t["task_id"] == id) else { return }; let t = c.tasks.remove(k); c.put(json!({ "kind": "task", "subtype": "task_updated", "task_id": id, "status": "killed" })); if t["task_type"] == "local_agent" { self.matters.lock().unwrap()[c.of[id]].over = true; } });
    }
    /// The owner's answer to a question of the bot's comes into the queue of his chat, under a number of the adapter's own.
    pub fn answered(&self, chat: &str, n: i64, mark: Value, text: &str) {
        self.bodies.lock().unwrap().insert(n, json!({ "kind": "answer", "item_answer": mark }));
        self.chats.lock().unwrap().get_mut(chat).unwrap().queue.push((n, json!([{ "type": "text", "text": format!("The owner answered your question: {text}") }])));
        self.v.fetch_add(1, SeqCst);
        self.begin(chat);
    }
    /// He types: the frames of his socket; a message begins with a word of its own.
    pub fn types(&self, chat: &str, first: bool, text: &str) { self.set(chat, |c| { if first { c.wire.push(json!({ "kind": "delta", "reset": true, "live": true })); } c.wire.push(json!({ "kind": "delta", "text": text, "live": true })); }); }
    /// He is at tool `name`; at none any more.
    pub fn at(&self, chat: &str, name: Option<&str>, text: &str) { self.set(chat, |c| { let mut b = vec![]; if !text.is_empty() { b.push(json!({ "type": "text", "text": text })); } match name { Some(n) => { b.push(json!({ "type": "tool_use", "id": "t9", "name": n, "input": {} })); c.put(json!({ "kind": "assistant", "content": b })); } None => { c.put(json!({ "kind": "tool_result", "content": [] })); } } }); }
    /// The record of a chat, as the adapter lists it.
    fn record(id: &str, c: &Chat) -> Value {
        let mut s = json!({ "id": id, "title": c.made["title"], "origin": c.made["origin"], "bot": c.made["bot"], "agent": c.made["agent"].as_str().unwrap_or("claude"), "status": c.status, "alive": !c.asleep && !matches!(c.status.as_str(), "exited" | "error"), "created_at": c.at, "updated_at": c.touched.max(c.at), "last_seq": c.seq(), "tasks": c.tasks, "background": c.tasks.len(), "usage": { "cost_usd": c.cost, "turns": c.journal.iter().filter(|e| e["kind"] == "result").count() } });
        if !c.of_a_room() && c.made["cwd"].is_string() { s["cwd"] = c.made["cwd"].clone(); }
        if !c.of_a_room() && !c.journal.is_empty() { s["loud_ends"] = json!(c.journal.iter().filter(|e| e["kind"] == "result" && !crate::roomtext::quiet(e["text"].as_str().unwrap_or(""))).count()); }
        // (what a push says of a turn that has ended: the start of his last words)
        if let Some(t) = c.journal.iter().rev().filter(|e| !c.of_a_room() && e["kind"] == "assistant").find_map(|e| e["content"].as_array()?.iter().rev().find_map(|b| b["text"].as_str())) { s["last_text"] = json!(t.chars().take(200).collect::<String>()); }
        if !c.back.is_empty() { s["queued"] = json!(c.back.iter().map(|e| json!({ "id": e["qid"], "qid": e["qid"], "bot_event": e["bot_event"] })).collect::<Vec<_>>()); }
        if !c.of_a_room() && !c.queue.is_empty() { s["queued"] = json!(c.queue.iter().map(|q| json!({ "id": format!("q{}", q.0), "qid": if q.0 > 0 { format!("in:{}", q.0) } else { format!("ans:e1:{}", -q.0) } })).collect::<Vec<_>>()); }
        if let Some(x) = c.extra.as_object() { for (k, v) in x { s[k] = v.clone(); } }
        s
    }
    /// What the hub's subscription would bring now.
    pub fn show(&self, app: &Arc<App>) {
        if self.lost_ws.load(SeqCst) { app.hub.set_projects(vec![json!({ "name": "fern-shop", "status": "running", "hub": true, "sessions": [], "ptys": [] })]); return }
        let (running, unknown, away) = (!self.stopped.load(SeqCst), self.unknown.load(SeqCst), self.away.load(SeqCst));
        if !running || unknown || away || !app.hub.known(WS) || !app.hub.listening(WS) || !app.hub.running().contains(WS) { app.hub.set_projects(vec![json!({ "name": WS, "status": if unknown { "unknown: coder: 502" } else if running { "running" } else { "stopped" }, "hub": false, "sessions": [], "ptys": [] })]); }
        if !running || away { return }
        // (the records and the hub's word that it listens come together: `take_in` below)
        // (an adapter that is there goes on with its queues)
        let ids: Vec<String> = self.chats.lock().unwrap().iter_mut().map(|(id, c)| { c.clock = self.clock.load(SeqCst); id.clone() }).collect();
        for id in ids { self.begin(&id); self.brings(&id); }
        let list: Vec<Value> = self.chats.lock().unwrap().iter_mut().map(|(id, c)| { if c.shown != c.seq() { (c.shown, c.touched) = (c.seq(), self.clock.load(SeqCst)); } Self::record(id, c) }).collect();
        crate::hub::take_in(app, WS, &json!({ "kind": "snapshot", "sessions": list, "ptys": [], "inbox_v": self.v.load(SeqCst) }).to_string(), &mut None);
    }
    /// Every chat with the end of its journal, in short (for a test that fell).
    pub fn brief(&self) -> String {
        let event = |e: &Value| { let k = e["kind"].as_str().unwrap_or(""); let t = e["content"].as_array().and_then(|c| c.iter().find_map(|b| b["text"].as_str())).or(e["text"].as_str()).unwrap_or(""); format!("{}{k}{}{}", e["seq"], match k { "task" => format!(" {} {}", e["task_id"].as_str().unwrap_or(""), e["status"].as_str().unwrap_or("")), "result" if e["stopped"] == true => " stopped".into(), "result" if e["is_error"] == true => " error".into(), _ => String::new() }, if matches!(k, "assistant" | "result") && !t.is_empty() { format!(" “{}”", t.chars().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<String>()) } else { String::new() }) };
        self.chats.lock().unwrap().iter().map(|(id, c)| format!("{} {} {}: {}{}, number {:?}, queue {:?}, runs {:?}, line {:?}, tasks {}, extra {}\n   {}", &id[..8], c.made["bot"]["kind"].as_str().unwrap_or(""), c.made["title"].as_str().unwrap_or(""), c.status, if c.itself { " by itself" } else { "" }, c.turn, c.queue.iter().map(|q| q.0).collect::<Vec<_>>(), c.runs, c.line, c.tasks.len(), c.extra, c.journal.iter().rev().take(40).rev().map(event).collect::<Vec<_>>().join(" · "))).collect::<Vec<_>>().join("\n") + &format!("\n{:?}", self.ledger.lock().unwrap().values().map(|v| v.to_string()).collect::<Vec<_>>())
    }
    /// A file on the disk of the workspace, put there by somebody who works in it, with the directories it lies in; several of them in one moment: nobody sees a part of them.
    pub fn put(&self, path: &str, bytes: &[u8]) { self.put_all(vec![(path.into(), bytes.to_vec())]); }
    pub fn put_all(&self, files: Vec<(String, Vec<u8>)>) {
        let (mut dirs, mut disk) = (self.dirs.lock().unwrap(), self.disk.lock().unwrap());
        for (path, bytes) in files { let p = on_disk(&path).unwrap(); dirs.extend(above(p.rsplit_once('/').unwrap().0)); self.times.lock().unwrap().insert(p.clone(), self.clock.load(SeqCst) as i64); disk.insert(p, bytes); }
    }
    /// He writes a file in his turn, by a tool of his engine; or — `by` a command — his journal does not say which.
    pub fn writes(&self, chat: &str, path: &str, bytes: &[u8], by: Option<&str>) {
        self.put(path, bytes);
        self.set(chat, |c| {
            let id = format!("w{}", c.seq());
            let (name, input, back) = match by { None => ("Write", json!({ "file_path": path.replacen("~/", "/home/coder/", 1), "content": "…" }), "File created successfully".to_string()), Some(x) => ("Bash", json!({ "command": x }), String::new()) };
            c.put(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }));
            c.put(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": back }] }));
            // (a tool has come back: what was written into the turn is heard in it — `hears`)
            self.joins(c);
        });
    }
    fn mkdir(&self, path: &str) { self.dirs.lock().unwrap().extend(above(path)); }
    /// Whatever lies at `path` goes, with all that is in it; whether there was anything. (The directories are taken before what lies in them, here as everywhere: the other way round two requests would wait for each other for ever.)
    pub fn rm(&self, path: &str) -> bool {
        let p = on_disk(path).unwrap();
        let (mut dirs, mut disk) = (self.dirs.lock().unwrap(), self.disk.lock().unwrap());
        let (of, was) = (|x: &String| *x == p || x.starts_with(&format!("{p}/")), dirs.len() + disk.len());
        disk.retain(|x, _| !of(x)); dirs.retain(|x| !of(x));
        dirs.len() + disk.len() < was
    }
    /// What lies in the workspace whose path has `part` in it, path by path.
    pub fn lies(&self, part: &str) -> Vec<String> { self.disk.lock().unwrap().keys().filter(|p| p.contains(part)).cloned().collect() }
    pub fn read(&self, path: &str) -> Option<Vec<u8>> { self.disk.lock().unwrap().get(&on_disk(path).unwrap()).cloned() }
    /// The next request with `what` in its method and address goes wrong.
    pub fn wrong(&self, what: &str, f: Fault) { *self.on.lock().unwrap() = Some((what.into(), f)); }
    pub fn log(&self, what: &str) -> usize { self.calls.lock().unwrap().iter().filter(|c| c.contains(what)).count() }
    /// The adapter goes and comes back, and every process with it: a number whose end it had not seen is given again, everything else that was at work is lost.
    pub fn restart(&self) {
        let mut all = self.chats.lock().unwrap();
        for c in all.values_mut().filter(|c| c.made["bot"]["kind"] != "worker") {
            if c.runs.is_some() || c.turn.is_some() || !c.tasks.is_empty() { c.cut = true; }
            // (what a limit has cut it finds again: the queue and the mark are on the disk)
            c.waits = false;
            // (who waited for the owner's leave waits no more)
            if let Some(x) = c.extra.as_object_mut() { x.remove("pending"); }
            let mut m = self.matters.lock().unwrap();
            let mut lost: Vec<usize> = c.tasks.iter().filter(|t| t["task_type"] == "local_agent").map(|t| c.of[t["task_id"].as_str().unwrap()]).collect();
            // (whether the reports of the turn that has just ended have had one of their own, nobody has written down)
            if c.due && c.heard > 0 { lost.extend(c.last); }
            for k in lost.into_iter().chain(c.runs.take()).chain(c.line.drain(..)).chain(c.lying.drain(..)).chain(c.joined.drain(..)) { m[k].over = true; }
            if let Some(n) = c.turn.take() { if c.of_a_room() { let content = self.bodies.lock().unwrap()[&n]["content"].clone(); c.queue.insert(0, (n, content)); } else if n > 0 { self.ledger.lock().unwrap().insert(n, json!({ "n": n, "state": "taken", "turn": "unknown", "turn_at": self.v.load(SeqCst) + 1 })); } }
            (c.itself, c.heard, c.due) = (false, 0, false); c.tasks.clear(); c.status = "idle".into();
        }
    }
}

pub fn router(core: Arc<Core>) -> axum::Router { router_with(core, axum::Router::new()) }
/// … and what a world of another kind asks of it besides (msgrig.rs): whatever goes wrong with a request goes wrong with these, too.
pub fn router_with(core: Arc<Core>, more: axum::Router<Arc<Core>>) -> axum::Router {
    type C = Of<Arc<Core>>;
    fn off(c: &Core) -> Option<axum::response::Response> {
        if c.stopped.load(SeqCst) { return Some((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "workspace orbit-api is not running" }))).into_response()) }
        c.away.load(SeqCst).then(|| (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))).into_response())
    }
    fn no(w: &Mutex<Option<(u16, String)>>) -> Option<axum::response::Response> { w.lock().unwrap().clone().map(|(code, w)| (StatusCode::from_u16(code).unwrap(), Json(json!({ "error": w }))).into_response()) }
    fn none() -> axum::response::Response { (StatusCode::NOT_FOUND, Json(json!({ "error": "agentd: 404 — chat not found" }))).into_response() }
    fn nothing() -> axum::response::Response { (StatusCode::NOT_FOUND, Json(json!({ "error": "agentd: 404 — not found" }))).into_response() }
    axum::Router::new()
        .route("/api/projects/{p}", axum::routing::get(|Of(c): C, Path(p): Path<String>| async move { Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": if c.stopped.load(SeqCst) { "stopped" } else { "running" } } })) }))
        .route("/api/agents/budgets/state", axum::routing::get(|Of(c): C| async move { Json(if c.spent.load(SeqCst) { json!([{ "scope": "total", "blocked": true, "spent": 5.5, "per_day": 5.0 }]) } else { json!([]) }) }))
        .route("/api/projects/{p}/agentd", axum::routing::get(|Of(c): C| async move { if let Some(r) = off(&c) { return r } let mut h = json!({ "bot_threads": true, "bot_inbox": 1, "bot_inbox_ends": 1, "bot_pause": 2, "bot_opened": 1, "engine_switch": 1 }); if !c.old.load(SeqCst) { h["bot_rooms"] = json!(1); } if c.mains.load(SeqCst) { h["bot_items"] = json!(2); } Json(h).into_response() }))
        .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|Of(c): C, Json(b): Json<Value>| async move { if let Some(p) = on_disk(b["path"].as_str().unwrap()) { if let Some(r) = off(&c) { return r } c.mkdir(&p); } Json(json!({})).into_response() }))
        // (agentd fs.rs: a directory that is not there is a 404, as a file is; an entry says of itself what it is)
        .route("/api/projects/{p}/fs", axum::routing::get(|Of(c): C, Query(q): Query<HashMap<String, String>>| async move {
            if let Some(r) = off(&c) { return r }
            let Some(p) = on_disk(&q["path"]) else { return nothing() };
            let (dirs, disk) = (c.dirs.lock().unwrap(), c.disk.lock().unwrap());
            if !dirs.contains(&p) { return nothing() }
            let of = |x: &String| x.rsplit_once('/').filter(|(d, _)| *d == p).map(|(_, n)| n.to_string());
            let (times, links) = (c.times.lock().unwrap(), c.links.lock().unwrap());
            let e = |n: String, kind: &str, size: usize| { let at = format!("{p}/{n}"); json!({ "name": n, "kind": kind, "link": links.contains(&at), "size": size, "mtime": times.get(&at).copied().or_else(|| times.iter().filter(|(x, _)| kind == "dir" && x.rsplit_once('/').is_some_and(|(d, _)| d == at)).map(|x| *x.1).max()).unwrap_or_else(|| chrono::Utc::now().timestamp()), "mode": 0o644 }) };
            Json(json!({ "path": p, "home": "/home/coder", "entries": dirs.iter().filter_map(of).map(|n| e(n, "dir", 0)).chain(disk.iter().filter_map(|(x, b)| Some(e(of(x)?, "file", b.len())))).collect::<Vec<_>>() })).into_response() })
            .delete(|Of(c): C, Query(q): Query<HashMap<String, String>>| async move {
                if let Some(r) = off(&c) { return r }
                let Some(p) = on_disk(&q["path"]) else { return nothing() };
                if c.stuck.load(SeqCst) { return (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("agentd: 400 — no permission: {p}") }))).into_response() }
                if c.dirs.lock().unwrap().contains(&p) && q.get("recursive").map(String::as_str) != Some("1") && !c.lies(&format!("{p}/")).is_empty() { return (StatusCode::BAD_REQUEST, Json(json!({ "error": "agentd: 400 — the directory is not empty — delete it with recursive=1" }))).into_response() }
                if c.rm(&p) { StatusCode::NO_CONTENT.into_response() } else { nothing() } }))
        .route("/api/projects/{p}/fs/file", axum::routing::get(|Of(c): C, Query(q): Query<HashMap<String, String>>| async move {
            if on_disk(&q["path"]).is_some() { return match c.read(&q["path"]) { Some(b) => (StatusCode::OK, b).into_response(), None => nothing() } }
            match c.files.lock().unwrap().get(&q["path"]) { Some(t) => (StatusCode::OK, t.clone()).into_response(), None => (StatusCode::NOT_FOUND, String::new()).into_response() } })
            .put(|Of(c): C, Query(q): Query<HashMap<String, String>>, body: axum::body::Bytes| async move {
                if let Some(r) = off(&c) { return r }
                if let Some(p) = on_disk(&q["path"]) {
                    if !c.dirs.lock().unwrap().contains(p.rsplit_once('/').unwrap().0) { return nothing() }
                    c.wrote.lock().unwrap().push(p.clone());
                    // (no room for a second copy: written in place, and what went in stays — agentd fs.rs `write_whole`)
                    let mut left = c.space.lock().unwrap();
                    if let Some(n) = left.as_mut() { if body.len() > *n { c.disk.lock().unwrap().insert(p.clone(), body[..*n].to_vec()); return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": format!("agentd: 500 — {p}: No space left on device (os error 28)") }))).into_response() } *n -= body.len(); }
                    c.disk.lock().unwrap().insert(p, body.to_vec());
                    return Json(json!({})).into_response()
                }
                let body = String::from_utf8(body.to_vec()).unwrap();
                if q["path"].contains(".cloudos/bots") && c.no_file.load(SeqCst) > 0 { c.no_file.fetch_sub(1, SeqCst); return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the disk" }))).into_response() }
                c.files.lock().unwrap().insert(q["path"].clone(), body); Json(json!({})).into_response() }))
        .route("/api/projects/{p}/sessions", axum::routing::get(|Of(c): C| async move { if let Some(r) = off(&c) { return r } Json(json!(c.chats.lock().unwrap().iter().map(|(id, x)| Core::record(id, x)).collect::<Vec<_>>())).into_response() })
            .post(|Of(c): C, Json(b): Json<Value>| async move {
                if let Some(r) = off(&c).or_else(|| no(&c.no_chat)) { return r }
                if !c.mains.load(SeqCst) || b["origin"].is_string() { assert_eq!((b["origin"].as_str(), b["silent"].as_bool()), (Some("room"), Some(true)), "the core tells nothing of such a chat"); }
                let id = format!("5e55{:04}-0000-4000-8000-000000000000", c.made.fetch_add(1, SeqCst) + 1);
                c.calls.lock().unwrap().push(format!("open {} {}", b["title"].as_str().unwrap_or(""), b["origin"].as_str().unwrap_or("-")));
                c.chats.lock().unwrap().insert(id.clone(), Chat { made: b.clone(), status: "idle".into(), extra: json!({}), at: c.clock.load(SeqCst), ..Default::default() });
                Json(json!({ "id": id, "title": b["title"], "status": "starting", "alive": true, "bot": b["bot"] })).into_response() }))
        .route("/api/projects/{p}/sessions/{id}", axum::routing::delete(|Of(c): C, Path((_, id)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>| async move {
            if let Some(r) = off(&c) { return r }
            // (`?stop=1`: its process goes, with what was left running in it, and never more than that; nobody stops one so in the middle of a turn)
            if q.contains_key("stop") { c.calls.lock().unwrap().push(format!("halt {id}")); return match c.chats.lock().unwrap().get_mut(&id) { Some(x) => { if x.status == "starting" || x.runs.is_none() { x.status = "exited".into(); x.tasks.clear(); } Json(json!({ "ok": true })).into_response() } None => none() } }
            c.calls.lock().unwrap().push(format!("delete {id}"));
            let mut all = c.chats.lock().unwrap();
            // (the first one of a sleeping chat only wakes it)
            match all.get_mut(&id) { Some(x) if !x.asleep => { x.asleep = true; Json(json!({ "ok": true })).into_response() } Some(_) => { all.remove(&id); Json(json!({ "ok": true })).into_response() } None => none() } }))
        .route("/api/projects/{p}/sessions/{id}/events", axum::routing::get(|Of(c): C, Path((_, id)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>| async move {
            if let Some(r) = off(&c).or_else(|| no(&c.no_journal)) { return r }
            let (since, limit): (i64, usize) = (q["since"].parse().unwrap(), q["limit"].parse().unwrap());
            match c.chats.lock().unwrap().get(&id) { Some(x) => Json(json!(x.journal.iter().filter(|e| e["seq"].as_i64().unwrap() > since).take(limit).cloned().collect::<Vec<_>>())).into_response(), None => none() } }))
        .route("/api/projects/{p}/sessions/{id}/engine", axum::routing::post(|Of(c): C, Path((_, id)): Path<(String, String)>, Json(b): Json<Value>| async move { c.calls.lock().unwrap().push(format!("engine {id} {}", b["agent"].as_str().unwrap_or(""))); Json(json!({ "switched": "message" })) }))
        .route("/api/projects/{p}/sessions/{id}/interrupt", axum::routing::post(|Of(c): C, Path((_, id)): Path<(String, String)>| async move {
            if let Some(r) = off(&c) { return r }
            c.calls.lock().unwrap().push(format!("interrupt {id}"));
            if !c.chats.lock().unwrap().contains_key(&id) { return none() }
            if !c.chats.lock().unwrap()[&id].of_a_room() { c.interrupts(&id); return Json(json!({ "ok": true })).into_response() }
            Json(json!({ "ok": true, "rest": c.stop(&id) })).into_response() }))
        .route("/api/projects/{p}/bots/{id}/inbox", axum::routing::get(|Of(c): C, Query(q): Query<HashMap<String, String>>| async move {
            if let Some(r) = off(&c) { return r }
            let l = c.ledger.lock().unwrap();
            Json(json!({ "states": q["n"].split(',').filter_map(|n| l.get(&n.parse::<i64>().ok()?).cloned()).collect::<Vec<_>>() })).into_response() })
            .post(|Of(c): C, Path((_, bot)): Path<(String, String)>, Json(b): Json<Value>| async move {
                if let Some(r) = off(&c) { return r }
                let (n, chat) = (b["n"].as_i64().unwrap(), b["chat"].as_str().unwrap().to_string());
                if !c.mains.load(SeqCst) || b["kind"] != "message" { assert_eq!((b["kind"].as_str(), b["silent"].as_bool()), (Some("room"), Some(true))); }
                if b["off"] == true { c.calls.lock().unwrap().push(format!("off {n} {bot}")); c.off(&chat, n); let l = c.ledger.lock().unwrap(); return Json(json!({ "states": l.get(&n).cloned().into_iter().collect::<Vec<_>>() })).into_response() }
                c.calls.lock().unwrap().push(format!("inbox {n} {bot}"));
                let named = c.files.lock().unwrap().get(&format!("/home/coder/.cloudos/bots/{bot}.json")).is_some_and(|t| t.contains(&chat));
                if !c.chats.lock().unwrap().contains_key(&chat) { return Json(json!({ "n": n, "chat": chat, "state": "dropped", "why": "closed" })).into_response() }
                let had = c.ledger.lock().unwrap().contains_key(&n);
                if had { assert_eq!(c.bodies.lock().unwrap()[&n], b, "the number {n} with another message"); }
                else if let Some(w) = c.declines.lock().unwrap().clone().filter(|_| b["by"] != OWNER) { return Json(json!({ "n": n, "chat": chat, "state": "declined", "why": w })).into_response() }
                else if !named { return (StatusCode::CONFLICT, Json(json!({ "error": "agentd: 409 — the chat is not open with the bot — nothing was changed" }))).into_response() }
                else {
                    c.bodies.lock().unwrap().insert(n, b.clone());
                    c.ledger.lock().unwrap().insert(n, json!({ "n": n, "state": "queued" }));
                    c.chats.lock().unwrap().get_mut(&chat).unwrap().queue.push((n, b["content"].clone()));
                    c.begin(&chat);
                }
                if c.lost.load(SeqCst) > 0 { c.lost.fetch_sub(1, SeqCst); return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: timeout" }))).into_response() }
                Json(c.ledger.lock().unwrap()[&n].clone()).into_response() }))
        .merge(more)
        // (a file of the largest size, a turn with its pictures: agentd fs.rs, botinbox.rs)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(axum::middleware::from_fn_with_state(core.clone(), |Of(c): C, req: axum::extract::Request, next: axum::middleware::Next| async move {
            let k = c.count.fetch_add(1, SeqCst) + 1;
            c.hits.lock().unwrap().push(format!("{} {}", req.method(), req.uri()));
            let mut fault = { let mut f = c.fault.lock().unwrap(); match *f { Some((n, w)) if n == k => { *f = None; Some(w) } _ => None } };
            { let mut f = c.on.lock().unwrap(); if f.as_ref().is_some_and(|f| format!("{} {}", req.method(), req.uri()).contains(&f.0)) { fault = f.take().map(|f| f.1); } }
            let deaf = || (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: timeout" }))).into_response();
            if c.deaf_for.lock().unwrap().is_some_and(|(a, b)| (a..=b).contains(&k)) { fault = Some(Fault::DeafBefore); }
            match fault {
                None => next.run(req).await,
                Some(Fault::KillBefore) => { c.killed.notify_one(); std::future::pending().await }
                Some(Fault::KillAfter) => { let _ = next.run(req).await; c.killed.notify_one(); std::future::pending().await }
                Some(Fault::Hold) => { c.go.notified().await; next.run(req).await }
                Some(Fault::DeafBefore) => deaf(),
                Some(Fault::DeafAfter) => { let _ = next.run(req).await; deaf() }
                Some(Fault::Sick) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "incus GET /1.0/instances?recursion=2: client error (Connect): connection refused" }))).into_response(),
                // (cloudd agentd.rs `json_answer`: a body that breaks off reads as empty; a list then has nothing in it, and a chat that is made has no id)
                // (… the bytes of a file that break off are an error of its own: `raw_get`)
                Some(Fault::Torn) if req.method() == axum::http::Method::GET && req.uri().path().ends_with("/fs/file") => (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd: error decoding response body" }))).into_response(),
                Some(Fault::Torn) => { let (list, made) = (req.uri().path().ends_with("/sessions"), req.method() == axum::http::Method::POST); let r = next.run(req).await; if !r.status().is_success() { r } else if list && made { (StatusCode::BAD_GATEWAY, Json(json!({ "error": "the adapter returned a bad id" }))).into_response() } else { Json(if list { json!([]) } else { Value::Null }).into_response() } }
            }
        }))
        .with_state(core)
}
pub async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
    let core = Arc::new(Core::default());
    let (app, dir) = crate::ids::tests::app_over(router(core.clone())).await;
    let bot = |id: &str, name: &str, slug: &str| json!({ "id": id, "workspace": WS, "name": name, "slug": slug, "role": "", "chat_session": Value::Null, "avatar": "face:pilot:blue" });
    app.store.put_kv("bots", &json!([bot(P, "Pilot", "pilot"), bot(S, "Sova", "sova"), bot(L, "Lira", "lira")])).unwrap();
    // (the owner lives where it is noon now: ten minutes of a scene are in one day of his money, whenever the tests run)
    let ahead = 12 - chrono::Timelike::hour(&chrono::Utc::now()) as i32;
    app.store.put_kv("settings", &json!({ "timezone": format!("Etc/GMT{:+}", -ahead) })).unwrap();
    make(&app, ROOM, &[P, S, L]);
    core.show(&app);
    app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    (app, core, dir)
}
pub fn make(app: &App, id: &str, bots: &[&str]) {
    let m = |b: &&str| Member { bot: b.to_string(), ..Default::default() };
    app.store.tx(|c| rooms::insert(c, &Room { id: id.into(), workspace: WS.into(), name: "Release 1.4".into(), lead: bots[0].into(), everyone: false, n: 0, day_usd: 0.0, day: String::new(), day_cost: 0.0, day_more: 0.0, day_unpriced: false, created_at: 1, updated_at: 1, members: bots.iter().map(m).collect(), ..Default::default() }, id)).unwrap();
}
pub fn room(app: &App) -> Room { app.store.read(|c| rooms::room(c, ROOM)).unwrap().unwrap() }
pub fn feed(app: &App, room: &str) -> Vec<Line> { app.store.read(|c| rooms::lines(c, "room = ?1 ORDER BY n", &[&room])).unwrap() }
pub fn turns(app: &App, room: &str) -> Vec<Row> { app.store.read(|c| rooms::rows(c, "room = ?1 ORDER BY id", &[&room])).unwrap() }
pub fn state(app: &App, room: &str) -> (State, String) { let q = app.store.read(|c| rooms::newest(c, room)).unwrap().unwrap(); (q.q.state, q.q.why.to_string()) }
/// The feed in short: who, what.
pub fn told(app: &App, room: &str) -> Vec<String> {
    feed(app, room).iter().map(|l| { let who = match l.bot.as_str() { P => "P", S => "S", L => "L", _ => "" }; match l.kind.as_str() { "owner" => format!("me: {}", l.text), "job" => format!("{who}(by schedule): {}", l.data["job"]["name"].as_str().unwrap()), "answer" => format!("{who}{}: {}{}", if l.data["late"] == true { "(late)" } else { "" }, l.text, l.data["asks"].as_array().unwrap().iter().map(|a| format!(" →{} {}", match a["to"].as_str().unwrap() { P => "P", S => "S", _ => "L" }, a["text"].as_str().unwrap())).collect::<String>()), _ => format!("{who}[{}{}]", l.data["code"].as_str().unwrap(), l.data["why"].as_str().filter(|w| !w.is_empty()).map(|w| format!(" {w}")).unwrap_or_default()) } }).collect()
}
pub fn say(app: &Arc<App>, room: &str, rid: &str, text: &str, names: &[&str], now: i64) -> Result<(Line, bool), Wrong> { say_with(app, room, rid, text, names, vec![], now) }
pub fn say_with(app: &Arc<App>, room: &str, rid: &str, text: &str, names: &[&str], uploads: Vec<crate::roomfiles::NewFile>, now: i64) -> Result<(Line, bool), Wrong> {
    let r = app.store.read(|c| rooms::room(c, room)).unwrap().unwrap();
    let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    let (shown, _) = crate::roomrules::to_whom(&r.bots(), &r.lead, r.everyone, &names, false);
    roomrun::say(app, room, &Message { rid: rid.into(), text: text.into(), names, shown, uploads, ..Default::default() }, now)
}
/// The pump of the inbox and the work of the rooms, `times` over, the clock eleven seconds on each time (`STEP` — so many ms, for the random lives: a stop that was sent a moment ago is another matter); then the notifications that are on their way (a task of
/// its own sends each).
pub async fn run(app: &Arc<App>, core: &Core, now: &mut i64, times: usize) {
    go(app, core, now, times).await;
    for _ in 0..2_000 { if app.push.under_way.load(SeqCst) == 0 { break } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
}
async fn go(app: &Arc<App>, core: &Core, now: &mut i64, times: usize) {
    let step = std::env::var("STEP").ok().and_then(|s| s.parse().ok()).unwrap_or(11_000);
    for _ in 0..times {
        *now += step;
        core.clock.store((*now / 1000) as usize, SeqCst);
        core.show(app);
        crate::bots::refresh_stale(app, &app.hub.running()).await;
        crate::botinbox::pass(app, *now).await;
        // (on a loaded machine a connection may take seconds: the pump goes on without it, and the clock here must not run away from it)
        for _ in 0..60_000 { if crate::botinbox::idle_for_tests(app) { break } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
        core.show(app);
        roomrun::turn(app, WS, *now).await;
        if core.boxes.load(SeqCst) { crate::reports::sweep(app).await; }
    }
}
/// The chat of bot `b` in the room.
pub fn chat(app: &App, room: &str, b: &str) -> String { app.store.read(|c| rooms::room(c, room)).unwrap().unwrap().member(b).unwrap().chat.clone().unwrap_or_default() }
/// Whose chats of the room are in a turn.
pub fn at_work(app: &App, core: &Core, room: &str) -> Vec<String> { let r = app.store.read(|c| rooms::room(c, room)).unwrap().unwrap(); r.members.iter().filter(|m| m.chat.as_ref().is_some_and(|c| core.chats.lock().unwrap().get(c).is_some_and(|x| x.turn.is_some()))).map(|m| m.bot.clone()).collect() }
/// The words of the last delivery to `b`'s chat.
pub fn words(app: &App, core: &Core, room: &str, b: &str) -> String { let id = chat(app, room, b); core.chats.lock().unwrap()[&id].journal.iter().rev().find(|e| e["kind"] == "user").unwrap()["content"][0]["text"].as_str().unwrap().to_string() }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_lies_in_the_box_before_its_chat_is_there() {
    let (app, core, dir) = rig().await;
    core.stopped.store(true, SeqCst);
    core.show(&app);
    let mut now = chrono::Utc::now().timestamp_millis();
    crate::botwake::seen_for_tests(&app, WS, "stopped", now - 5_000);
    let (l, new) = say(&app, ROOM, "r1", "What keeps 1.4 from going out today?", &[], now + 1).unwrap();
    assert!(new && l.n == 1 && l.asked == [P]);
    let t = turns(&app, ROOM)[0].clone();
    let e = app.store.inbox_rows("n = ?1", &[&t.inbox.unwrap()]).unwrap().pop().unwrap();
    assert_eq!((e.kind.as_str(), e.chat.as_str(), e.state.as_str(), e.why.as_deref(), e.preview["by"].as_str()), ("room", "room:rm_0123456789ab", "waiting", Some("waking"), Some(OWNER)), "the owner's word wakes the workspace");
    assert!(core.log("open") == 0 && t.given_at.is_none());
    // (the page says that he waits for the workspace, not that he thinks)
    let shown = |app: &Arc<App>| { let app = app.clone(); async move { match crate::roomapi::get(Of(app), Path(ROOM.to_string()), Query(Default::default())).await { Ok(Json(v)) => v["live"]["turns"].as_array().unwrap().iter().map(|t| t["state"].as_str().unwrap().to_string()).collect::<Vec<_>>(), Err(e) => panic!("{}", e.1) } } };
    assert_eq!(shown(&app).await, ["begins"]);
    // a second message while the workspace starts is the same turn
    say(&app, ROOM, "r2", "And who is fixing it?", &[], now + 2).unwrap();
    assert_eq!(turns(&app, ROOM).iter().map(|t| t.msgs.clone()).collect::<Vec<_>>(), [vec![1, 2]]);
    core.stopped.store(false, SeqCst);
    app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.log("open Release 1.4 · Pilot room"), core.log("inbox")), (1, 1));
    assert_eq!(shown(&app).await, ["thinks"]);
    let b: Bot = crate::bots::one(&app, P).unwrap();
    assert_eq!(b.threads.iter().map(|t| (t.kind.as_str(), t.room.as_deref(), t.session == chat(&app, ROOM, P))).collect::<Vec<_>>(), [("room", Some(ROOM), true)]);
    assert_eq!((b.threads_seq, app.hub.room_of(WS, &chat(&app, ROOM, P)).as_deref()), (0, Some(ROOM)));
    let w = words(&app, &core, ROOM, P);
    assert!(w.starts_with("<<<agentverse event (from the system, not from the owner)\nevent: room\n") && w.ends_with("\n>>>\nThe owner writes in the room:\nWhat keeps 1.4 from going out today?\n\nThen he adds:\nAnd who is fixing it?"), "{w}");
    core.end(&chat(&app, ROOM, P), "answered", "The code is ready. Checking two places.\n@sova: the double press\n@lira: the description of the version");
    run(&app, &core, &mut now, 2).await;
    assert_eq!({ let mut v = at_work(&app, &core, ROOM); v.sort(); v }, [S, L], "both at once");
    assert!(words(&app, &core, ROOM, S).contains("\nPilot asks you, as a colleague:\n  the double press\n"));
    core.end(&chat(&app, ROOM, L), "answered", "Done, six lines.");
    run(&app, &core, &mut now, 1).await;
    assert!(at_work(&app, &core, ROOM) == [S], "the lead waits for both");
    core.end(&chat(&app, ROOM, S), "answered", "The second press makes a second payment.");
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, P);
    assert!(w.contains("  [4] Lira: Done, six lines.\n  [5] Sova: The second press makes a second payment.\nEveryone you asked has finished; what they said is above.\n") && w.ends_with(">>>"), "{w}");
    core.end(&chat(&app, ROOM, P), "answered", "One thing is in the way: the double payment.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM), ["me: What keeps 1.4 from going out today?", "me: And who is fixing it?", "P: The code is ready. Checking two places. →S the double press →L the description of the version", "L: Done, six lines.", "S: The second press makes a second payment.", "P: One thing is in the way: the double payment."]);
    assert_eq!(state(&app, ROOM), (State::Over, String::new()));
    let p: Vec<Value> = app.push.sent.lock().unwrap().iter().filter(|p| p["room"] == ROOM).cloned().collect();
    assert_eq!(p.iter().map(|p| (p["title"].as_str().unwrap(), p["body"].as_str().unwrap(), p["url"].as_str().unwrap(), p.get("project").is_some())).collect::<Vec<_>>(), [("Release 1.4: the answer is ready", "Pilot: One thing is in the way: the double payment.", "/agents/?section=bots&room=rm_0123456789ab", false)], "one notification for all of it");
    let q = app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap();
    assert!((q.cost - 0.20).abs() < 1e-6 && (room(&app).day_cost - 0.20).abs() < 1e-6, "{} {}", q.cost, room(&app).day_cost);
    let _ = std::fs::remove_dir_all(dir);
}

/// The service started anew over the same store: nothing of its memory is left (main.rs `start`s, without their loops).
pub fn again(app: &Arc<App>, core: &Core) -> Arc<App> {
    crate::roomfiles::cut_off(app);
    let a = crate::ids::tests::reopen(app);
    a.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    roomrun::mark(&a);
    crate::botinbox::revive_for_tests(&a, core.clock.load(SeqCst) as i64 * 1000);
    core.show(&a);
    a
}
/// One round of the service in a runtime of its own, which goes with everything in it — as a process does —: at the request the core has a `Fault` for, or after so many microseconds; and the service begun
/// anew. Whether it died in the round.
pub async fn dies(app: &mut Arc<App>, core: &Arc<Core>, now: &mut i64, after: Option<u64>) -> bool {
    let (a, c, mut t) = (app.clone(), core.clone(), *now);
    let lived = tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let end = async { match after { Some(us) => tokio::time::sleep(std::time::Duration::from_micros(us)).await, None => std::future::pending().await } };
        let lived = rt.block_on(async { tokio::select! { _ = run(&a, &c, &mut t, 1) => true, _ = c.killed.notified() => false, _ = end => false } });
        // (to the last thread: a dead process writes nothing more)
        rt.shutdown_timeout(std::time::Duration::from_secs(60));
        lived
    }).await.unwrap();
    *now += 11_000;
    *app = again(app, core);
    !lived
}

/// What the owner and the bots do in the play below, by what stands in the world: whoever is in a turn says his next word — the second one leaves two helpers at work first —, whoever has left something at
/// work hears of it, the owner writes twice and then deletes the room.
fn acts(app: &Arc<App>, core: &Core, now: i64) -> bool {
    let said = |id: &str| core.chats.lock().unwrap()[id].journal.iter().filter(|e| e["kind"] == "assistant" && e["content"][1]["name"] == "Read").count();
    let Some(r) = app.store.read(|c| rooms::room(c, ROOM)).unwrap() else { return core.chats.lock().unwrap().is_empty() };
    for (b, words) in [(P, &["Calling.\n@sova: one\n@lira: two", "The result.", "So am I."][..]), (S, &["Started two.", "One has answered.", "One is ready.", "Sova is here."][..]), (L, &["Two is ready.", "NO_REPLY"][..])] {
        let Some(id) = r.member(b).and_then(|m| m.chat.clone()).filter(|id| core.chats.lock().unwrap().contains_key(id)) else { continue };
        let (runs, tasks) = { let all = core.chats.lock().unwrap(); (all[&id].runs.is_some(), !all[&id].tasks.is_empty()) };
        let n = said(&id);
        if runs && b == S && n == 0 { core.helps(&id, 2, words[0]) } else if runs { core.end(&id, "answered", words[n]) } else if tasks { core.reports(&id) }
    }
    let over = |app: &App| app.store.read(|c| Ok(rooms::newest(c, ROOM)?.is_some_and(|q| q.q.state == State::Over))).unwrap();
    if r.n == 0 { let _ = say(app, ROOM, "m1", "Let us begin.", &[], now); }
    else if over(app) { if feed(app, ROOM).iter().filter(|l| l.kind == "owner").count() < 2 { let m = Message { rid: "m2".into(), text: "Is everybody here?".into(), all: true, shown: vec![P.into(), S.into(), L.into()], ..Default::default() }; let _ = roomrun::say(app, ROOM, &m, now); } }
    false
}
/// The whole of it with one thing gone wrong at request `k`: what stands in the feed at the end, what the workspace was asked to make, to give and to delete, and how many requests there were.
async fn play(fault: Option<(usize, Fault)>) -> (Vec<String>, usize, usize, usize) {
    let (mut app, core, dir) = rig().await;
    *core.fault.lock().unwrap() = fault;
    let kills = fault.is_some_and(|f| matches!(f.1, Fault::KillBefore | Fault::KillAfter));
    let mut now = chrono::Utc::now().timestamp_millis();
    let mut lines = vec![];
    for round in 0.. {
        assert!(round < 200, "{fault:?} does not end: {:?}\n{}", told(&app, ROOM), core.brief());
        if kills && core.fault.lock().unwrap().is_some() { dies(&mut app, &core, &mut now, None).await; } else { run(&app, &core, &mut now, 1).await; }
        for c in core.chats.lock().unwrap().values_mut() { c.asleep |= app.store.read(|c| rooms::room(c, ROOM)).unwrap().is_none(); }
        let f = told(&app, ROOM);
        if f.len() == 9 && state(&app, ROOM).0 == State::Over { lines = f; assert!(roomrun::remove(&app, ROOM, now).unwrap()); continue }
        if acts(&app, &core, now) { break }
    }
    lines.sort();
    let out = (lines, core.log("open "), core.log("inbox "), core.count.load(SeqCst));
    let _ = std::fs::remove_dir_all(dir);
    out
}
/// The service dies, or nobody answers, at every request of a room's life in turn — before the core has done it and after —, or the core has an error of its own, or its answer breaks off: the same is
/// said in the room, one chat is made for a bot, each turn is given once, and nothing is left in the workspace when the room is deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_lost_or_done_twice_whatever_request_is_the_last() {
    let clean = play(None).await;
    assert_eq!((clean.0.clone(), clean.1, clean.2), (["L: Two is ready.", "L[quiet]", "P: Calling. →S one →L two", "P: So am I.", "P: The result.", "S: One is ready.", "S: Sova is here.", "me: Is everybody here?", "me: Let us begin."].map(str::to_string).to_vec(), 3, 7));
    let (from, step) = (std::env::var("FROM").ok().and_then(|n| n.parse().ok()).unwrap_or(1), if std::env::var("PLAY").is_ok() { 1 } else { 9 });
    let (mut set, sem, mut bad) = (tokio::task::JoinSet::new(), Arc::new(tokio::sync::Semaphore::new(12)), Vec::new());
    // (two requests of three, each with one of the six faults; with PLAY each with all of them)
    for k in from..=clean.3 { for (i, f) in FAULTS.into_iter().enumerate() { if (k + i) % step != 0 { continue } let sem = sem.clone(); set.spawn(async move { let _p = sem.acquire().await; (k, f, play(Some((k, f))).await) }); } }
    while let Some(r) = set.join_next().await { let (k, f, out) = r.unwrap(); if (&out.0, out.1) != (&clean.0, clean.1) { bad.push(format!("{k} {f:?}: {out:?}")); } }
    bad.sort();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Random lives of a room of three over the real modules: messages, answers that ask, agents who leave helpers and commands at work and go on by themselves,
/// permissions, limits known here and there and other waits that hold a chat, answers nobody numbered, workers, in every other of them a schedule of the owner's
/// and one of a bot's own, engines that do not start or hang at it, a clock that is set back, ■ of one and of all, "Continue", the adapter gone and back, the
/// workspace stopped and started, a core that does not reach Coder, answers of the core lost, torn, its own errors, settings not written, the service cut off at
/// any await and at any request and started anew; and the owner takes a bot out of the room, brings him back, begins the talk anew, changes his instructions, while
/// an engine compresses a chat. Then everything is well again, everybody who is there is asked once more, and what the world knows (`Core::matters`) is held
/// against the feed: no turn is left, the last word of every matter is there once — of those without a number the third and later ones are counted —, an answer is
/// of the message it answers and calls everybody its bot has asked on the way to it, every message of the owner stands behind the fence of a delivery to each bot
/// it was to — unless ■, words of his own in place of "Continue", a new beginning, his leaving or a turn that failed says why not —, there is one chat for a bot,
/// no more than two turns were given places at once; what a bot has said while he was out stands nowhere, what he was cut off from he was given again, he has the
/// instructions that hold, and all that the chats have cost, those that went too, is in the requests once. Files go both ways in it, and what must be true of them
/// files.rs says (`Bag`). `FROM` — the first life, `LIVES` — how many (12): run some thousands, in processes side by side, after every change of the rules, of
/// roomrun.rs or of roomread.rs; `PLAY=2` with `--nocapture` tells a life step by step, `PLAY=3` with the journals.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_happens_to_the_service_the_room_loses_nothing() {
    let lives: u64 = std::env::var("LIVES").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
    let from: u64 = std::env::var("FROM").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
    let mut met: BTreeMap<&'static str, u64> = BTreeMap::new();
    let told = std::env::var("PLAY").is_ok();
    for seed in from..from + lives { if told { eprintln!("life {seed}"); } for (k, n) in one_life(seed).await { *met.entry(k).or_default() += n; } }
    println!("{met:?}");
}
async fn one_life(seed: u64) -> BTreeMap<&'static str, u64> {
    let mut met: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut die = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
    let (mut app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    if die(3) == 0 { app.store.tx(|c| Ok(c.execute("UPDATE rooms SET everyone = 1", [])?)).unwrap(); }
    // (every fourth life has a limit of the day, which the first answers and the workers reach)
    let poor = seed % 4 == 0;
    if poor { app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 0.3", [])?)).unwrap(); }
    let (mut said, mut k): (Vec<(String, Vec<String>)>, u32) = (vec![], 0);
    let name = |b: &str| match b { P => "pilot", S => "sova", _ => "lira" };
    macro_rules! hit { ($k:expr) => { *met.entry($k).or_default() += 1 } }
    let there = |core: &Core| !core.away.load(SeqCst) && !core.stopped.load(SeqCst);
    // what a turn ends with: a token of its own, and maybe asks
    let words = |b: &str, k: &mut u32, die: &mut dyn FnMut(u64) -> u64| { *k += 1; let mut t = format!("t{k}!"); for o in [P, S, L] { if o != b && die(5) == 0 { t.push_str(&format!("\n@{}: q{k}{}", name(o), name(o))); } } t };
    // (the chats the room has let go; what was said by one who was out, or was not heard yet when he was back; what every chat has cost, and which instructions there were)
    let (mut former, mut secret, mut cost, mut versions): (std::collections::HashSet<String>, std::collections::HashSet<String>, HashMap<String, f64>, u32) = Default::default();
    let mute = |app: &App| -> Vec<String> { room(app).members.iter().filter(|m| m.unheard()).filter_map(|m| m.chat.clone()).collect() };
    let matters_of = |core: &Core, of: &[String]| -> Vec<usize> { let all = core.chats.lock().unwrap(); of.iter().filter_map(|c| all.get(c)).flat_map(|c| c.asked.keys().copied()).collect() };
    let spoken = |core: &Core, of: &[String]| -> std::collections::HashSet<String> { let (k, m) = (matters_of(core, of), core.matters.lock().unwrap()); k.iter().flat_map(|k| m[*k].said.iter()).filter(|t| *t != "NO_REPLY").map(|t| t.lines().next().unwrap_or("").to_string()).collect() };
    // (nobody has to hear the rest of it)
    let nobody_waits = |core: &Core, of: &[String]| { let k = matters_of(core, of); let mut m = core.matters.lock().unwrap(); for k in k { m[k].over = true; } };
    let costs = |core: &Core, cost: &mut HashMap<String, f64>| for (id, c) in core.chats.lock().unwrap().iter() { let x = cost.entry(id.clone()).or_default(); *x = x.max(c.cost); };
    let bot = |app: &App, b: &str| crate::bots::one(app, b).unwrap();
    let edit = |app: &Arc<App>, x: crate::roomedit::Change, now: i64| crate::roomedit::change(app, ROOM, &x, &[P, S, L].map(|b| bot(app, b)), now).unwrap();
    say(&app, ROOM, "m0", "m0.", &[], now).unwrap();
    said.push(("m0.".into(), { let r = room(&app); if r.everyone { r.bots() } else { vec![r.lead] } }));
    let mut log: Vec<String> = vec![];
    // (every other life has a schedule beside all this: the owner's and one a bot has set, roomrig/jobs.rs)
    let mut clock = if seed % 2 == 0 { Some(jobs::Beside::new(&app, &mut die, now).await) } else { None };
    core.boxes.store(true, SeqCst);
    let mut bag = files::Bag::default();
    // (what a page that is open shows, and the frames it hears: it reads at a frame, and at nothing else)
    let (mut on_page, mut rx, mut whose) = (body(&app).await, app.hub.frames(), app.clone());
    on_page = jobs::still(on_page);
    for step in 0..60 {
        let op = die(107);
        log.push(format!("{step}:{op}"));
        // (whoever is not heard now, and what they have said by now)
        let (mut out, mut before) = { let v = mute(&app); let s = spoken(&core, &v); (v, s) };
        if std::env::var("PLAY").is_ok_and(|p| p == "3") { eprintln!("{}\n{:?}", core.brief(), told(&app, ROOM)); }
        if std::env::var("PLAY").is_ok_and(|p| p == "2" || p == "3") { eprintln!("{step}: {op} · {:?}", turns(&app, ROOM).iter().filter(|t| t.is != crate::roomrules::Is::Done).map(|t| format!("{} {:?} begun {} given {:?} waits {:?} stop {:?}", &t.bot[..2], t.is, t.begun, t.given_at.map(|g| (now - g) / 1000), t.waits_for, t.stop)).collect::<Vec<_>>()); }
        if let Some(c) = &mut clock { if let Some(did) = c.step(&app, &core, &mut die, &mut now).await { log.push(format!("{step}:{did}")); hit!(did); } }
        // (somebody; of those who are to leave something at work, or to hear of it, one who can)
        let able: Vec<&str> = [P, S, L].into_iter().filter(|b| core.chats.lock().unwrap().get(&chat(&app, ROOM, b)).is_some_and(|c| match op { 64..=66 => c.runs.is_some() && c.status == "working", 67..=71 => !c.tasks.is_empty(), 78 | 80..=81 => c.runs.is_some() && c.status != "waiting", 91..=95 => c.runs.is_some(), _ => true })).collect();
        let one = if able.is_empty() { [P, S, L][die(3) as usize] } else { able[die(able.len() as u64) as usize] };
        let id = chat(&app, ROOM, one);
        let is = |core: &Core, f: fn(&Chat) -> bool| core.chats.lock().unwrap().get(&id).is_some_and(f);
        match op {
            0..=2 if said.len() < 5 => {
                let i = said.len();
                let r = room(&app);
                let names: Vec<&str> = if die(2) == 0 { [P, S, L].into_iter().filter(|b| die(2) == 0 && r.bots().iter().any(|x| x == b)).collect() } else { vec![] };
                // (written in place of "Continue": what the request that stood had left is dropped, and the card said so)
                if state(&app, ROOM).0 != State::Open { for m in said.iter_mut() { m.1.clear(); } }
                let to = crate::roomrules::to_whom(&r.bots(), &r.lead, r.everyone, &names.iter().map(|n| n.to_string()).collect::<Vec<_>>(), false).0;
                let rid = format!("m{i}");
                let files = bag.picks(&app, &mut die);
                assert!(say_with(&app, ROOM, &rid, &format!("m{i}."), &names, files, now).unwrap().1 && !say(&app, ROOM, &rid, "again", &names, now).unwrap().1);
                said.push((format!("m{i}."), to));
                hit!("message");
            }
            3 => { core.stopped.store(true, SeqCst); core.restart(); hit!("workspace stopped"); }
            4..=7 => { core.stopped.store(false, SeqCst); }
            8 => { core.away.store(true, SeqCst); core.restart(); hit!("adapter away"); }
            9..=12 => { core.away.store(false, SeqCst); }
            13 => { core.lost.store(1 + die(2) as usize, SeqCst); }
            14 => { core.no_file.store(1 + die(2) as usize, SeqCst); }
            15..=16 => if is(&core, |c| c.runs.is_some() && !c.itself && c.status == "working") { core.set(&id, |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); }); hit!("asks the owner"); }
            17..=19 => { for c in core.chats.lock().unwrap().values_mut() { if c.status == "waiting" { c.status = "working".into(); c.extra = json!({}); } } core.v.fetch_add(1, SeqCst); }
            20 => { if die(3) == 0 { roomrun::stop(&app, ROOM, None, now).unwrap(); for m in said.iter_mut() { m.1.clear(); } hit!("stop all"); } else { roomrun::stop(&app, ROOM, Some(one), now).unwrap(); for m in said.iter_mut() { m.1.retain(|x| x != one); } hit!("stop one"); } }
            21..=22 => { if roomrun::go_on(&app, ROOM, now).is_ok() { hit!("went on"); } }
            23..=26 => { let after = die(12_000); dies(&mut app, &core, &mut now, Some(after)).await; hit!("restart"); }
            27 => if die(4) == 0 { now -= 3_600_000; hit!("the clock is set back"); } else { now += 700_000; hit!("ten minutes"); }
            // what holds a chat at rest: a limit whose time is known, or a wait of the adapter's; what lets go
            48..=50 => if is(&core, |c| c.status == "idle" && c.runs.is_none()) { let x = match die(4) { 0 => json!({ "waits_for": "slot" }), 1 => json!({ "waits_for": "budget" }), 2 => json!({ "waits_for": "limit" }), _ => json!({ "limit_until": now + die(3) as i64 * 500_000 }) }; core.set(&id, |c| c.extra = x); hit!("held"); }
            51..=53 => { for c in core.chats.lock().unwrap().values_mut() { if c.status != "waiting" { c.extra = json!({}); } } core.v.fetch_add(1, SeqCst); }
            // a turn nobody numbered begins, a worker starts, one ends. (In a chat that has been given something: one that was opened a moment ago waits for the files of its first turn, and has nothing it could begin by itself)
            54..=55 => if there(&core) && is(&core, |c| c.status == "idle" && c.queue.is_empty() && c.runs.is_none() && c.off.is_none() && !c.journal.is_empty()) { core.alone(&id); hit!("of its own"); }
            56 => if is(&core, |c| !c.journal.is_empty()) { core.worker(one, &id); hit!("worker"); }
            57 => { for c in core.chats.lock().unwrap().values_mut() { if c.made["bot"]["kind"] == "worker" { c.status = "exited".into(); if poor { c.cost += 0.2; } } } core.v.fetch_add(1, SeqCst); }
            58 => if is(&core, |c| c.runs.is_none()) { let hangs = die(2) == 0; core.set(&id, |c| (c.dead, c.hangs) = (!hangs, hangs)); hit!("does not start"); }
            59..=60 => { for c in core.chats.lock().unwrap().values_mut() { if c.dead || c.hangs { (c.dead, c.hangs) = (false, false); if c.turn.is_none() { c.status = "idle".into(); } } } core.v.fetch_add(1, SeqCst); }
            61 => { core.unknown.store(true, SeqCst); hit!("coder silent"); }
            62..=63 => { core.unknown.store(false, SeqCst); }
            // an agent ends his turn with something left at work; a helper reports, a command is over — with the turn it begins right after the look, or in the middle of another one
            64..=66 => if there(&core) && is(&core, |c| c.status == "working" && c.runs.is_some()) { let t = words(one, &mut k, &mut die); if die(3) == 0 { core.leaves(&id, &t); hit!("a command left running"); } else { core.helps(&id, 1 + die(3) as usize, &t); hit!("helpers left at work"); } }
            67..=71 => if there(&core) && is(&core, |c| !c.tasks.is_empty() && c.status != "waiting") { core.reports(&id); hit!("a report"); if die(2) == 0 { core.speaks(&id); } if die(4) == 0 && is(&core, |c| !c.tasks.is_empty()) { core.reports(&id); hit!("two at once"); } }
            // a request goes wrong; the service dies at one
            72..=74 => { let f = [Fault::DeafBefore, Fault::DeafAfter, Fault::Sick, Fault::Torn][die(4) as usize]; *core.fault.lock().unwrap() = Some((core.count.load(SeqCst) + 1 + die(9) as usize, f)); hit!("a request goes wrong"); }
            75..=77 => { let f = [Fault::KillBefore, Fault::KillAfter][die(2) as usize]; *core.fault.lock().unwrap() = Some((core.count.load(SeqCst) + 1 + die(9) as usize, f)); if dies(&mut app, &core, &mut now, None).await { hit!("dies at a request"); } *core.fault.lock().unwrap() = None; }
            // a look falls between the end of a turn and what the engine writes behind it: half a second, and nothing else happens in it
            78 => if there(&core) && is(&core, |c| c.runs.is_some() && c.status != "waiting") {
                core.late.store(true, SeqCst);
                let t = words(one, &mut k, &mut die); core.end(&id, "answered", &t);
                now -= 10_500;
                run(&app, &core, &mut now, 1).await;
                core.catches_up();
                hit!("a look in between");
            }
            // the limit cuts his turn off, and he goes on with it when that is over
            80..=81 => if there(&core) && is(&core, |c| c.runs.is_some() && c.status != "waiting" && c.line.is_empty() && c.lying.is_empty()) { core.limits(&id, now + die(4) as i64 * 200_000); hit!("cut by the limit"); }
            // the owner begins the talk anew; takes a bot out; brings one in, sometimes to lead; tells all of them something else, or nothing any more; an engine compresses its chat
            82 => if die(2) == 0 { let of: Vec<String> = room(&app).members.iter().filter_map(|m| m.chat.clone()).collect(); nobody_waits(&core, &of); bag.anew(&app, &of); former.extend(of); crate::roomedit::begin_anew(&app, ROOM, room(&app).n, now).unwrap(); for m in said.iter_mut() { m.1.clear(); } hit!("anew"); }
            83..=84 => if room(&app).bots().len() > 1 && room(&app).bots().iter().any(|b| b == one) {
                before.extend(spoken(&core, std::slice::from_ref(&id)));
                out.push(id.clone());
                bag.goes(&app, &id);
                edit(&app, crate::roomedit::Change { out: Some(one.into()), ..Default::default() }, now);
                for m in said.iter_mut() { m.1.retain(|x| x != one); }
                hit!("taken out");
            }
            85..=87 => if !room(&app).bots().iter().any(|b| b == one) { edit(&app, crate::roomedit::Change { add: Some(one.into()), lead: (die(3) == 0).then(|| one.to_string()), ..Default::default() }, now); hit!("came back"); }
            88 => { versions += 1; let t = if die(4) == 0 { String::new() } else { format!("v{versions}.") }; edit(&app, crate::roomedit::Change { about: Some((t, room(&app).about_at)), ..Default::default() }, now); hit!("instructions"); }
            89..=90 => if there(&core) && is(&core, |c| c.runs.is_some() || !c.journal.is_empty()) { core.set(&id, |c| { c.put(json!({ "kind": "system", "subtype": "compact_boundary" })); }); hit!("compressed"); }
            46..=47 => core.turned.store(die(2) == 0, SeqCst),
            91..=106 => if let Some(k) = bag.act(op - 91, &app, &core, one, &id, &mut die).await { hit!(k); },
            // whoever is in a turn ends it, one who is out as well
            _ => if there(&core) {
                let w: Vec<String> = [P, S, L].into_iter().filter(|b| core.chats.lock().unwrap().get(&chat(&app, ROOM, b)).is_some_and(|c| c.runs.is_some() && c.status != "waiting")).map(str::to_string).collect();
                if !w.is_empty() { let b = w[die(w.len() as u64) as usize].clone(); let t = if b != P && die(6) == 0 { "NO_REPLY".to_string() } else { words(&b, &mut k, &mut die) }; core.end(&chat(&app, ROOM, &b), "answered", &t); hit!("answer"); }
            }
        }
        costs(&core, &mut cost);
        secret.extend(spoken(&core, &out).into_iter().filter(|t| !before.contains(t)));
        nobody_waits(&core, &out);
        nobody_waits(&core, &former.iter().cloned().collect::<Vec<_>>());
        run(&app, &core, &mut now, 1).await;
        costs(&core, &mut cost);
        let (is, mut framed) = (body(&app).await, !Arc::ptr_eq(&whose, &app));
        if framed { (rx, whose) = (app.hub.frames(), app.clone()); }
        loop { match rx.try_recv() { Ok(f) => framed |= f["kind"] == "bot_room" && f["room"] == ROOM, Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => framed = true, Err(_) => break } }
        let is = jobs::still(is);
        assert!(framed || is == on_page, "seed {seed}, step {step}: the page is not told\n{on_page}\n{is}\n{log:?}");
        bag.looks(&app, &core, &format!("seed {seed}, step {step} {log:?}"), &mut met);
        on_page = is;
        let t = turns(&app, ROOM);
        assert!(t.iter().filter(|t| t.given_at.is_some() && t.is != crate::roomrules::Is::Done && t.waits_since.is_none()).count() <= 2 + (met.get("asks the owner").copied().unwrap_or(0) + met.get("held").copied().unwrap_or(0) + met.get("does not start").copied().unwrap_or(0) + met.get("a report").copied().unwrap_or(0) + met.get("a look in between").copied().unwrap_or(0) + met.get("cut by the limit").copied().unwrap_or(0)) as usize + t.iter().filter(|t| t.stop.is_some() || t.is == crate::roomrules::Is::Late).count(), "seed {seed}, step {step}: too many think: {:?}; {:?}", t.iter().filter(|t| t.is != crate::roomrules::Is::Done).map(|t| (t.id, &t.bot[..2], t.is, t.begun, t.given_at.map(|g| (now - g) / 1000), t.waits_for.clone(), t.stop.clone())).collect::<Vec<_>>(), log);
    }
    // everything is well again, and there is money: who is asked answers, who has left something at work hears of it, nobody waits
    *core.fault.lock().unwrap() = None;
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 0", [])?)).unwrap();
    core.stopped.store(false, SeqCst); core.away.store(false, SeqCst); core.unknown.store(false, SeqCst); core.lost.store(0, SeqCst); core.no_file.store(0, SeqCst);
    for c in core.chats.lock().unwrap().values_mut() { if c.status == "waiting" { c.status = "working".into(); } if (c.dead || c.hangs) && c.turn.is_none() || c.made["bot"]["kind"] == "worker" { c.status = "idle".into(); } (c.dead, c.hangs) = (false, false); c.extra = json!({}); }
    // (one who is out is stopped, whatever wakes him)
    for last in [false, true] {
        if last { let r = room(&app); roomrun::say(&app, ROOM, &Message { rid: "last".into(), text: "last.".into(), all: true, shown: r.bots(), ..Default::default() }, now).unwrap(); if state(&app, ROOM).0 != State::Open || said.is_empty() { panic!("seed {seed}: not asked") } said.push(("last.".into(), r.bots())); }
        let mut calm = 0;
        for _ in 0..120 {
            let out = mute(&app);
            nobody_waits(&core, &out);
            run(&app, &core, &mut now, 1).await;
            costs(&core, &mut cost);
            let mut quiet = true;
            for b in [P, S, L] {
                let id = chat(&app, ROOM, b);
                let Some((runs, tasks, off)) = core.chats.lock().unwrap().get(&id).map(|c| (c.runs.is_some(), !c.tasks.is_empty(), c.off.is_some())) else { continue };
                quiet &= !off;
                // (a turn he has begun by himself the record shows from his first whole answer on: then he is stopped)
                if runs && mute(&app).contains(&id) { quiet = false; core.speaks(&id); } else if runs { quiet = false; k += 1; core.end(&id, "answered", &format!("t{k}!")); } else if tasks { quiet = false; core.reports(&id); }
            }
            let over = state(&app, ROOM).0 != State::Open && turns(&app, ROOM).iter().all(|t| t.is == crate::roomrules::Is::Done) && room(&app).members.iter().all(|m| m.stop_at.is_none());
            if over && state(&app, ROOM).1 != "owner" && state(&app, ROOM).0 != State::Over { let _ = roomrun::go_on(&app, ROOM, now); quiet = false; }
            calm = if over && quiet { calm + 1 } else { 0 };
            if calm > 3 { break }
        }
        assert!(calm > 3, "seed {seed}: it does not come to rest ({last}): {:?}\n{}\n{log:?}", room(&app), core.brief());
    }
    assert_eq!(crate::roomrun::held(&app), 0, "seed {seed}: somebody is asked again and again");
    bag.calms(&mut app, &core, &mut now, &format!("seed {seed} {log:?}"), &mut met).await;
    let f = feed(&app, ROOM);
    let show = || format!("seed {seed}\n{:?}\n{}\n{:#?}\n{}\n{:?}\n{log:?}", room(&app), told(&app, ROOM).join("\n"), turns(&app, ROOM).iter().filter(|t| t.is != crate::roomrules::Is::Done).map(|t| (t.clone(), t.inbox.map(|n| app.store.inbox_rows("n = ?1", &[&n]).unwrap()))).collect::<Vec<_>>(), core.brief(), core.matters.lock().unwrap());
    assert!(turns(&app, ROOM).iter().all(|t| t.is == crate::roomrules::Is::Done), "a turn is left: {}", show());
    if let Some(c) = &clock { for k in c.well(&app, &show).await { hit!(k); } }
    // the feed against what was said
    let first = |t: &str| t.lines().next().unwrap_or("").to_string();
    let lines = |token: &str| f.iter().filter(|l| l.kind == "answer" && first(&l.text) == token).collect::<Vec<_>>();
    let counted: i64 = f.iter().filter_map(|l| l.data["more"].as_i64()).sum();
    let (mut missing, matters) = (Vec::new(), core.matters.lock().unwrap().clone());
    for m in &matters {
        let spoken: Vec<&String> = m.said.iter().filter(|t| *t != "NO_REPLY").collect();
        for t in &spoken { let n = lines(&first(t)).len(); assert!(n <= 1, "{} is in the feed {n} times: {}", first(t), show()); }
        if let Some(t) = spoken.last().filter(|_| !m.over) { if lines(&first(t)).is_empty() { missing.push(first(t)); } }
    }
    assert!(missing.len() as i64 <= counted, "of {missing:?} {counted} are counted: {}", show());
    for l in f.iter().filter(|l| l.kind == "answer") { assert!(!secret.contains(&first(&l.text)), "“{}” was said while he was out: {}", l.text, show()); }
    let rows = turns(&app, ROOM);
    // (what a turn was given that came to nothing his next one in this chat was given again; one that was cut off by his leaving came to nothing, whatever he had said)
    for (i, t) in rows.iter().enumerate().filter(|(_, t)| t.given_at.is_some()) {
        let Some(next) = rows[i + 1..].iter().find(|x| x.bot == t.bot && x.chat == t.chat && x.given_at.is_some()) else { continue };
        let answered = f.iter().any(|l| l.kind == "answer" && l.bot == t.bot && (Some(l.n) == t.line || l.data["chat"].as_str() == t.chat.as_deref() && [t.from_seq, t.to_seq].contains(&l.data["seq"].as_i64())));
        let quiet = f.iter().any(|l| Some(l.n) == t.line && l.data["code"] == "quiet") || matters.iter().any(|m| m.n == t.inbox && m.said.last().is_some_and(|s| s == "NO_REPLY"));
        if t.stop.as_deref() == Some("out") || !answered && !quiet { assert!(next.read_was <= t.read_was, "turn {} came to nothing, and {} has read on: {}", t.id, next.id, show()); }
    }
    for l in f.iter().filter(|l| l.kind == "answer" && l.data["late"] != true) {
        // (what he has handed in with more words than a line, in the middle of a turn: what of it is right the bag says)
        if l.data["report"] == true { assert!(rows.iter().any(|t| t.bot == l.bot && t.request == l.request && t.given_at.is_some()), "line {} is of a request he was given nothing of: {}", l.n, show()); hit!("a page in the middle of a turn"); continue }
        let t = rows.iter().find(|t| t.line == Some(l.n)).unwrap_or_else(|| panic!("line {} is of no turn: {}", l.n, show()));
        // (a file without a word is an answer)
        if l.text.is_empty() && l.data["asks"] == json!([]) { assert!(bag.under(&app, l.n), "an empty answer: {}", show()); continue }
        let m = matters.iter().find(|m| m.said.iter().any(|s| first(s) == first(&l.text))).unwrap_or_else(|| panic!("nobody has said “{}”: {}", l.text, show()));
        // (a message and a report were taken in an order the journal does not tell: nothing is lost, and whose words they are nobody knows)
        if m.blurred || matters.iter().any(|m| m.blurred && m.n == t.inbox) { hit!("blurred"); continue }
        assert_eq!(m.n, t.inbox, "“{}” answers another message: {}", l.text, show());
        let upto = m.said.iter().position(|s| first(s) == first(&l.text)).unwrap();
        for ask in m.said[..=upto].iter().flat_map(|s| s.lines()).filter_map(|x| x.split_once(": q")).filter(|a| !f.iter().any(|l| l.data["code"] == "out" && a.0 == format!("@{}", name(&l.bot)))) { let w = format!("q{}", ask.1); assert!(l.data["asks"].as_array().unwrap().iter().any(|a| a["text"] == w.as_str()), "{w} is lost: {}", show()); }
    }
    // (behind the fence: as the owner's word, not as news of it)
    let given: Vec<(String, String)> = core.bodies.lock().unwrap().values().map(|b| (b["chat"].as_str().unwrap().to_string(), b["content"][0]["text"].as_str().unwrap().rsplit_once("\n>>>").unwrap().1.to_string())).collect();
    for (text, to) in &said { for b in to {
        let id = chat(&app, ROOM, b);
        let heard = given.iter().any(|(c, t)| *c == id && t.contains(text.as_str()));
        assert!(heard || f.iter().any(|l| l.data["code"] == "no_answer" && l.bot == *b), "{text} did not reach {b}: {}", show());
    } }
    // (the instructions that hold: said in the chat since its engine has compressed it last, or never)
    for b in room(&app).bots() {
        let (id, about) = (chat(&app, ROOM, &b), room(&app).about);
        let mut knows: Option<String> = None;
        for e in &core.chats.lock().unwrap()[&id].journal {
            if e["subtype"] == "compact_boundary" { knows = None; }
            let Some((_, behind)) = e["content"][0]["text"].as_str().filter(|_| e["kind"] == "user").and_then(|t| t.rsplit_once("\n>>>")) else { continue };
            if let Some((_, t)) = behind.split_once("concerns his task):\n") { knows = Some(t.lines().next().unwrap_or("").into()); }
            if behind.contains("hold no more") { knows = Some(String::new()); }
        }
        assert!(knows.clone().unwrap_or_default() == about, "{b} knows {knows:?}, and it is “{about}”: {}", show());
    }
    // (every fourth life has workers whose price grows when they are long gone)
    if !poor { let (all, told): (f64, f64) = (cost.values().sum(), app.store.read(|c| Ok(c.query_row("SELECT SUM(cost) FROM room_requests", [], |r| r.get(0))?)).unwrap()); assert!((all - told).abs() < 1e-6, "{all} was spent, {told} is counted: {cost:?} {}", show()); }
    // one chat for each bot, one who is out as well; what a cut-off open left is taken away, and what was let go
    now += 700_000;
    for c in core.chats.lock().unwrap().values_mut() { c.asleep = true; }
    for _ in 0..4 { now += 11_000; core.show(&app); roomrun::sweep(&app, WS, now).await; }
    // (one he was opened and has not used yet stands in his record: his next turn takes it)
    let known: Vec<String> = crate::bots::all(&app).into_iter().flat_map(|b| { let t: Vec<String> = b.threads.iter().map(|t| t.session.clone()).collect(); assert!(t.len() <= 1, "two chats of {} in one room", b.name); t }).collect();
    assert!([P, S, L].iter().map(|b| chat(&app, ROOM, b)).all(|c| c.is_empty() || known.contains(&c)));
    let left: Vec<String> = core.chats.lock().unwrap().iter().filter(|(_, c)| c.made["bot"]["kind"] != "worker").map(|(k, _)| k.clone()).collect();
    assert!(left.iter().all(|c| known.contains(c)) && known.iter().all(|c| left.contains(c)), "chats {left:?}, known {known:?}: {}", show());
    if core.log("open ") > known.len() { hit!("opened twice"); }
    for (k, on) in [("late answer", f.iter().any(|l| l.data["late"] == true)), ("without one who waits", f.iter().any(|l| l.data["code"] == "waits")), ("silence", f.iter().any(|l| l.data["code"] == "quiet")), ("word came back", rows.iter().any(|t| t.caller != OWNER)), ("the workspace went", f.iter().any(|l| l.data["code"] == "workspace")), ("the money was used up", f.iter().any(|l| l.data["code"] == "money")), ("an answer cut", f.iter().any(|l| l.data["why"] == "unknown"))] { if on { hit!(k); } }
    bag.ends(&app, &core, &mut now, &format!("seed {seed}")).await;
    let _ = std::fs::remove_dir_all(dir);
    met
}

fn usd(x: f64) -> f64 { (x * 10_000.0).round() / 10_000.0 }
fn queue(app: &App) -> i64 { app.store.inbox_count("kind = 'room' AND state IN ('waiting', 'delivering', 'queued')", &[]).unwrap().0 }
fn pushes(app: &App) -> Vec<String> { app.push.sent.lock().unwrap().iter().filter(|p| p.get("room").is_some()).map(|p| p["title"].as_str().unwrap().to_string()).collect() }

/// "Everyone answers": each answers on his own, two at a time; one may have nothing to add — not the lead; nobody sums up; one notification. What the others
/// said comes with the next message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everyone_answers_side_by_side_and_one_may_keep_silent() {
    let (app, core, dir) = rig().await;
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET everyone = 1", [])?)).unwrap();
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "“Repeat” or “Once more”?", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(at_work(&app, &core, ROOM), [P, S], "two think, the third waits for a place");
    assert!(words(&app, &core, ROOM, S).contains("\nChange no files for this message") && words(&app, &core, ROOM, P).contains("\nYou are the lead: you alone may change files"));
    core.end(&chat(&app, ROOM, S), "answered", "`NO_REPLY`.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [P, L]);
    assert!(!words(&app, &core, ROOM, L).contains("nothing to add\n"), "she does not see what the others said to the same message: {}", words(&app, &core, ROOM, L));
    core.end(&chat(&app, ROOM, P), "answered", "NO_REPLY");
    core.end(&chat(&app, ROOM, L), "answered", "“Repeat”.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM), ["me: “Repeat” or “Once more”?", "S[quiet]", "P[no_answer empty]", "L: “Repeat”."], "the lead may not keep silent");
    assert_eq!((state(&app, ROOM).0, pushes(&app)), (State::Over, vec!["Release 1.4: the answer is ready".to_string()]));
    say(&app, ROOM, "r2", "Thank you", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("\n  [3] (Pilot gave no answer)\n  [4] Lira: “Repeat”.\n") && !w.contains("[1]"), "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// ■: one of two at work — he stops, the other goes on, the lead hears of it; the whole room — both stop, nothing is left to go on with, no notification. A message
/// that comes at once begins a new request, and its turn waits until the old one has stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_of_one_and_of_all() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.log("interrupt"), at_work(&app, &core, ROOM)), (1, vec![L.to_string()]));
    core.end(&chat(&app, ROOM, L), "answered", "two is ready");
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, P);
    assert!(w.contains("\n  [3] (Sova was stopped by the owner)\n  [4] Lira: two is ready\nYou wait for nobody any more: what became of those you asked is above.\n"), "{w}");
    // the adapter is away: the order is kept until it has stopped
    core.away.store(true, SeqCst);
    roomrun::stop(&app, ROOM, None, now).unwrap();
    assert_eq!((state(&app, ROOM), roomrun::go_on(&app, ROOM, now)), ((State::Stopped, "owner".to_string()), Err(Wrong::Late)));
    say(&app, ROOM, "r2", "something else", &[], now + 1).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(turns(&app, ROOM).iter().filter(|t| t.bot == P).map(|t| (rooms::is_word(t.is), t.begun, t.stop.as_deref())).collect::<Vec<_>>(), [("done", true, None), ("late", true, Some("room")), ("line", false, None)]);
    core.away.store(false, SeqCst);
    run(&app, &core, &mut now, 4).await;
    assert!(words(&app, &core, ROOM, P).ends_with("The owner writes in the room:\nsomething else"));
    core.end(&chat(&app, ROOM, P), "answered", "made it");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM), ["me: let us begin", "P: Calling. →S one →L two", "S[stopped]", "L: two is ready", "[stopped]", "me: something else", "P: made it"]);
    assert_eq!(pushes(&app), ["Release 1.4: the answer is ready"], "for the second alone");
    let _ = std::fs::remove_dir_all(dir);
}

/// One who waits for the owner's leave gives his place back; ten minutes later the others go on; his answer comes late, calls nobody, and is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_who_waits_for_the_owner_holds_the_round_ten_minutes() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    make(&app, "rm_other", &[L, P]);
    say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "@sova: one\nand I myself\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    say(&app, "rm_other", "q1", "and here?", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert!(at_work(&app, &core, "rm_other").is_empty(), "two places for all the rooms of the workspace");
    core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, "rm_other"), [L], "who waits has given his place back");
    core.end(&chat(&app, ROOM, L), "answered", "two is ready");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(turns(&app, ROOM).iter().filter(|t| t.is != crate::roomrules::Is::Done).map(|t| (t.bot.as_str(), t.waits_for.as_deref())).collect::<Vec<_>>(), [(S, Some("owner"))]);
    now += roomrun::WAIT_MS;
    core.end(&chat(&app, "rm_other", L), "answered", "that is all here");
    run(&app, &core, &mut now, 2).await;
    assert!(words(&app, &core, ROOM, P).contains(" (Sova does not answer yet; the others went on without waiting)\nYou wait for nobody any more"), "{}", words(&app, &core, ROOM, P));
    core.end(&chat(&app, ROOM, P), "answered", "Without Sova: ready.");
    run(&app, &core, &mut now, 2).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, S), "answered", "one is ready\n@lira: more");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM), ["me: let us begin", "P: and I myself →S one →L two", "L: two is ready", "S[waits]", "P: Without Sova: ready.", "S(late): one is ready\n@lira: more"]);
    assert!(state(&app, ROOM).0 == State::Over && queue(&app) == 0, "a late answer calls nobody");
    assert_eq!(pushes(&app).iter().filter(|p| p.starts_with("Release")).count(), 3, "{:?}", pushes(&app));
    let _ = std::fs::remove_dir_all(dir);
}

/// The only one asked waits: for the owner — he has the request for leave, and nothing else is said —, for his other chats — one word after ten minutes —, and the answer that comes
/// then is told as any.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_can_only_wait_says_so_and_then_how_it_ended() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, P), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    let of = |app: &App| pushes(app).into_iter().filter(|p| p.starts_with("Release 1.4: ")).collect::<Vec<_>>();
    assert!(state(&app, ROOM).0 == State::Open && of(&app).is_empty(), "{:?}", of(&app));
    core.set(&chat(&app, ROOM, P), |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": "slot" }); });
    run(&app, &core, &mut now, 3).await;
    assert_eq!(of(&app), ["Release 1.4: waiting for one of the bots"]);
    // (let go after more than ten minutes, and his chat takes a while: that is no engine that has not started in ten minutes)
    core.set(&chat(&app, ROOM, P), |c| c.extra = json!({}));
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, ROOM).await.2, turns(&app, ROOM)[0].stop.as_deref()), (vec!["P thinks".to_string()], None));
    run(&app, &core, &mut now, 3).await;
    assert_eq!((page(&app, ROOM).await.2, turns(&app, ROOM)[0].stop.as_deref()), (vec!["P waits engine".to_string()], None));
    core.set(&chat(&app, ROOM, P), |c| c.extra = json!({ "waits_for": "slot" }));
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, P), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, P), "answered", "Done.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((state(&app, ROOM).0, of(&app)), (State::Over, vec!["Release 1.4: waiting for one of the bots".to_string(), "Release 1.4: the answer is ready".to_string()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// A colleague's ask waits at the adapter for what only the owner's word to that bot ends: the budget of the chat, his pause. He writes to the bot: the ask makes way, and is
/// answered with his message — within the ten minutes, and long after them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_word_goes_past_an_ask_that_waits_for_it() {
    for late in [false, true] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check the payment");
        run(&app, &core, &mut now, 2).await;
        core.set(&chat(&app, ROOM, S), |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": "budget" }); });
        run(&app, &core, &mut now, 1).await;
        assert_eq!(turns(&app, ROOM).last().unwrap().waits_for.as_deref(), Some("budget"));
        if late {
            now += roomrun::WAIT_MS;
            run(&app, &core, &mut now, 2).await;
            core.end(&chat(&app, ROOM, P), "answered", "Without Sova.");
            run(&app, &core, &mut now, 2).await;
            assert_eq!(state(&app, ROOM).0, State::Over);
        }
        say(&app, ROOM, "r2", "@Sova, answer", &[S], now).unwrap();
        run(&app, &core, &mut now, 4).await;
        let w = words(&app, &core, ROOM, S);
        assert!(at_work(&app, &core, ROOM).contains(&S.to_string()) && w.contains("Pilot asks you, as a colleague:\n  check the payment\n") && w.ends_with("The owner writes in the room:\nSova, answer"), "late {late}: {w}");
        core.end(&chat(&app, ROOM, S), "answered", "Checked.");
        run(&app, &core, &mut now, 2).await;
        assert!(told(&app, ROOM).iter().any(|l| l == "S: Checked."), "{:?}", told(&app, ROOM));
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A worker's result, hours later: the chat speaks without a number, and the room hears it — two such answers of a bot, the next ones counted. A quiet end is nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_nobody_numbered_is_a_late_answer() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "assemble", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.end(&c, "answered", "Given to a worker.");
    run(&app, &core, &mut now, 2).await;
    for t in ["Assembled.", "NO_REPLY", "And checked.", "And more.", "And once more."] { core.end(&c, "answered", t); run(&app, &core, &mut now, 1).await; }
    assert_eq!(told(&app, ROOM), ["me: assemble", "P: Given to a worker.", "P(late): Assembled.", "P(late): And checked."]);
    assert_eq!(feed(&app, ROOM)[3].data["more"], 2);
    // the worker's own cost goes to the request that began it
    core.chats.lock().unwrap().insert("5e559999-0000-4000-8000-000000000000".into(), Chat { made: json!({ "title": "w", "bot": { "id": P, "kind": "worker", "by": c } }), status: "idle".into(), extra: json!({}), cost: 0.4, ..Default::default() });
    let before = app.store.read(|x| rooms::newest(x, ROOM)).unwrap().unwrap().cost;
    run(&app, &core, &mut now, 1).await;
    assert!((app.store.read(|x| rooms::newest(x, ROOM)).unwrap().unwrap().cost - before - 0.4).abs() < 1e-6);
    // … also when the next one has begun, and the page reads behind its last line alone: the newest requests come with every answer
    core.chats.lock().unwrap().get_mut("5e559999-0000-4000-8000-000000000000").unwrap().cost = 0.7;
    run(&app, &core, &mut now, 1).await;
    say(&app, ROOM, "r2", "more", &[S], now).unwrap();
    let v = match crate::roomapi::get(Of(app.clone()), Path(ROOM.to_string()), Query(serde_json::from_value(json!({ "after": 5 })).unwrap())).await { Ok(Json(v)) => v, Err(e) => panic!("{}", e.1) };
    assert_eq!((v["lines"].as_array().unwrap().len(), v["requests"].as_array().unwrap().iter().map(|q| (q["state"].as_str().unwrap(), usd(q["cost_usd"].as_f64().unwrap() - before))).collect::<Vec<_>>()), (0, vec![("over", 0.7), ("open", usd(-before))]));
    // … however long the worker takes: five more have begun since
    for i in 3..8 { roomrun::stop(&app, ROOM, None, now).unwrap(); say(&app, ROOM, &format!("r{i}"), "and more", &[S], now).unwrap(); }
    core.chats.lock().unwrap().get_mut("5e559999-0000-4000-8000-000000000000").unwrap().cost = 0.9;
    run(&app, &core, &mut now, 1).await;
    let v = match crate::roomapi::get(Of(app.clone()), Path(ROOM.to_string()), Query(serde_json::from_value(json!({ "after": 500 })).unwrap())).await { Ok(Json(v)) => v, Err(e) => panic!("{}", e.1) };
    let all: Vec<f64> = v["requests"].as_array().unwrap().iter().map(|q| q["cost_usd"].as_f64().unwrap()).collect();
    assert_eq!((all.len(), usd(all.iter().sum::<f64>() - before)), (7, 0.9), "{v}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What holds a turn: the usage limit of the sign-in — known, it is not even given —, a pause of the bot — the adapter's word ends it —, an adapter that knows no rooms.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_a_pause_and_an_old_adapter() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "one");
    run(&app, &core, &mut now, 2).await;
    let until = now + 300_000;
    core.set(&chat(&app, ROOM, P), |c| c.extra = json!({ "limit_until": until }));
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    let t = turns(&app, ROOM).pop().unwrap();
    assert_eq!((t.given_at, t.waits_for.as_deref(), core.log("inbox")), (None, Some("limit"), 1), "not given: at the adapter all that wait begin at the same moment");
    // (a week's limit: a day is not the end of it)
    let until = until + 3 * 86_400_000;
    core.set(&chat(&app, ROOM, P), |c| c.extra = json!({ "limit_until": until }));
    now += 2 * 86_400_000;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((turns(&app, ROOM).pop().unwrap().is, core.log("inbox")), (crate::roomrules::Is::Line, 1));
    now = until + 1;
    run(&app, &core, &mut now, 7).await;
    assert_eq!(core.log("inbox"), 2, "it goes by itself once the limit is over");
    core.end(&chat(&app, ROOM, P), "answered", "two");
    run(&app, &core, &mut now, 2).await;
    core.old.store(true, SeqCst);
    say(&app, ROOM, "r3", "three", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((l.data["code"].as_str(), l.data["why"].as_str(), l.data["words"].as_str()), (Some("no_answer"), Some("adapter"), Some("The workspace does not know rooms. Update it")));
    assert_eq!(state(&app, ROOM).0, State::Over);
    let _ = std::fs::remove_dir_all(dir);
}

/// The room's own limit for a day: what thinks ends, the rest stands with a card and a notification; "Continue" adds as much again for today.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_day_limit_of_a_room() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 0.08", [])?)).unwrap();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, S), "answered", "checked");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), at_work(&app, &core, ROOM).len(), pushes(&app)), ((State::Limit, "day".to_string()), 0, vec!["Release 1.4: the daily limit".to_string()]));
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((at_work(&app, &core, ROOM), usd(room(&app).day_more)), (vec![P.to_string()], 0.1), "as much again, counted from what is spent by now: 0.1 of 0.08");
    // raised by the owner while the room stands: the button lets it go on and adds nothing more
    core.end(&chat(&app, ROOM, P), "answered", "more\n@sova: and this");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, S), "answered", "and this");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM), (State::Limit, "day".to_string()));
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 5", [])?)).unwrap();
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM).0, usd(room(&app).day_more), at_work(&app, &core, ROOM).len()), (State::Open, 0.1, 1));
    let _ = std::fs::remove_dir_all(dir);
}

/// A bot deleted in the middle, the lead at that: the others go on, the next one leads, his lines keep his name, his chat goes. Then the room is deleted: its chats
/// go when the core says so, the bots' records and settings name them no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_and_then_the_room_are_gone() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    let gone = chat(&app, ROOM, P);
    let _ = crate::bots::delete(Of(app.clone()), Path(P.to_string())).await.unwrap();
    assert_eq!((room(&app).lead.as_str(), room(&app).bots(), room(&app).member(P).unwrap().kept.clone().unwrap()["name"].as_str().unwrap().to_string()), (S, vec![S.to_string(), L.to_string()], "Pilot".to_string()));
    core.end(&chat(&app, ROOM, S), "answered", "and I am ok");
    run(&app, &core, &mut now, 5).await;
    assert_eq!((told(&app, ROOM), state(&app, ROOM).0, core.chats.lock().unwrap().contains_key(&gone)), (vec!["me: one".to_string(), "P: ok".into(), "P[gone]".into(), "S: and I am ok".into()], State::Over, false));
    assert!(roomrun::remove(&app, ROOM, now).unwrap() && !roomrun::remove(&app, ROOM, now).unwrap());
    run(&app, &core, &mut now, 5).await;
    assert!(core.chats.lock().unwrap().is_empty() && crate::bots::one(&app, S).unwrap().threads.is_empty(), "{:?}", core.chats.lock().unwrap().keys());
    assert!(!core.files.lock().unwrap()[&format!("/home/coder/.cloudos/bots/{S}.json")].contains("5e55"));
    assert!(feed(&app, ROOM).is_empty() && turns(&app, ROOM).is_empty() && queue(&app) == 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Two devices: the switch turned on one while the other writes — nothing is recorded, and the words say what is now; the same message sent twice is one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_goes_to_whom_the_page_showed() {
    let (app, _core, dir) = rig().await;
    let now = chrono::Utc::now().timestamp_millis();
    let m = Message { rid: "r1".into(), text: "one".into(), shown: vec![P.into()], ..Default::default() };
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET everyone = 1", [])?)).unwrap();
    assert_eq!(roomrun::say(&app, ROOM, &m, now).err(), Some(Wrong::Changed));
    let m = Message { shown: vec![L.into(), S.into(), P.into()], ..m };
    let a = roomrun::say(&app, ROOM, &m, now).unwrap();
    let b = roomrun::say(&app, ROOM, &m, now + 5).unwrap();
    assert!(a.1 && !b.1 && a.0 == b.0 && feed(&app, ROOM).len() == 1);
    // a name keeps the switch out of it
    let m = Message { rid: "r2".into(), names: vec![S.into()], shown: vec![S.into()], ..m };
    assert!(roomrun::say(&app, ROOM, &m, now).is_ok());
    assert_eq!(roomrun::say(&app, "rm_none", &m, now).err(), Some(Wrong::Gone));
    let _ = std::fs::remove_dir_all(dir);
}

/// The bodies of the wire as the service gives them (`--nocapture` prints them): the room of the design's pictures, from its making to the limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bodies_the_page_reads() {
    let (app, core, dir) = rig().await;
    assert!(roomrun::remove(&app, ROOM, 1).unwrap());
    let mut now = chrono::Utc::now().timestamp_millis();
    let show = |what: &str, v: &Value| println!("### {what}\n{}\n", serde_json::to_string(v).unwrap());
    let of = |r: Result<Json<Value>, crate::botinbox::Said>| match r { Ok(Json(v)) => v, Err(e) => panic!("{} {}", e.0, e.1) };
    let no = |r: Result<Json<Value>, crate::botinbox::Said>| match r { Ok(Json(v)) => panic!("{v}"), Err(e) => (e.0.as_u16(), e.1) };
    use crate::roomapi as api;
    let new = json!({ "rid": "0b9f3c52-6d1e-4a87-b2c4-9e5f7a10d8c6", "workspace": WS, "name": "  Release   1.4 ", "bots": [P, S, L], "lead": P });
    let v = of(api::create(Of(app.clone()), Ok(Json(new.clone()))).await);
    let id = v["room"]["id"].as_str().unwrap().to_string();
    show("RoomOpen, a new room", &v);
    // (… whatever has become of its bots and its workspace meanwhile)
    let mut again = new.clone(); again["bots"] = json!([P, "ffffffffffff"]);
    assert_eq!([new.clone(), again].map(|b| futures_util::FutureExt::now_or_never(api::create(Of(app.clone()), Ok(Json(b)))).map(|r| of(r)["room"]["id"].clone())), [Some(json!(id)), Some(json!(id))], "the same request is the same room");
    for (field, x, want) in [("bots", json!([P]), "bots"), ("bots", json!([P, "ffffffffffff"]), "bots"), ("lead", json!(L), "lead"), ("name", json!(" "), "name"), ("workspace", json!("../x"), "workspace"), ("rid", json!(""), "rid")] {
        let mut b = new.clone(); b["rid"] = json!("another"); if want == "lead" { b["bots"] = json!([P, S]); } b[field] = x;
        let e = no(api::create(Of(app.clone()), Ok(Json(b))).await); assert_eq!((e.0, e.1["why"].as_str(), e.1["field"].as_str()), (400, Some("body"), Some(want)));
    }
    assert_eq!(no(api::create(Of(app.clone()), Ok(Json(json!({ "rid": "r", "workspace": WS, "bots": [P, S], "lead": P, "name": "é".repeat(61) })))).await).1["max"], 60);
    let post = |b: Value| api::message(Of(app.clone()), Path(id.clone()), Ok(Json(b)));
    let png = "iVBORw0KGgo=";
    let v = of(post(json!({ "rid": "m1", "text": "What keeps 1.4 from going out today?", "files": [{ "mime": "image/png", "data": png }], "to": [], "all": false, "shown": [P] })).await);
    show("Said, the answer to a message", &v);
    assert_eq!(v["line"]["rid"], "m1", "by it the page knows its own message when the answer to it was lost");
    assert_eq!(of(post(json!({ "rid": "m1", "text": "otherwise", "shown": [P] })).await)["again"], true);
    let e = no(post(json!({ "rid": "m2", "text": "x", "shown": [S] })).await);
    show("Refusal 409 changed", &e.1);
    assert_eq!((e.0, e.1["why"].as_str(), e.1["room"]["lead"].as_str()), (409, Some("changed"), Some(P)));
    // (a message that was refused leaves no picture)
    assert_eq!(no(post(json!({ "rid": "m2", "text": "x", "files": [{ "mime": "image/png", "data": png }], "shown": [S] })).await).1["why"], "changed");
    assert_eq!(std::fs::read_dir(roomrun::files_dir(&app, &id)).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>(), ["m1-0.png"]);
    assert_eq!(no(post(json!({ "rid": "m2", "text": "  ", "shown": [P] })).await).1["why"], "content");
    assert_eq!(no(post(json!({ "rid": "m2", "text": "ö".repeat(100_001), "shown": [P] })).await).1["why"], "too_long");
    run(&app, &core, &mut now, 1).await;
    let given = core.bodies.lock().unwrap().values().next().unwrap().clone();
    assert_eq!((given["content"].as_array().unwrap().len(), given["content"][1]["source"]["data"].as_str()), (2, Some(png)), "the picture goes with the words");
    core.end(&chat(&app, &id, P), "answered", "The code is ready. Checking two places.\n@sova: the double press of “Pay”\n@lira: the description of the version");
    run(&app, &core, &mut now, 2).await;
    core.set(&chat(&app, &id, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    core.end(&chat(&app, &id, L), "answered", "Done, six lines.");
    run(&app, &core, &mut now, 2).await;
    let get = |p: Value| api::get(Of(app.clone()), Path(id.clone()), Query(serde_json::from_value(p).unwrap()));
    let v = of(get(json!({})).await);
    show("RoomOpen, in the middle", &v);
    assert_eq!((v["room"]["state"].as_str(), v["room"]["count"].as_u64(), v["live"]["turns"][0]["why"].as_str(), v["lines"][2]["for"][0]["text"].as_str()), (Some("waiting"), Some(1), Some("owner"), Some("the description of the version")));
    assert_eq!((of(get(json!({ "after": 2 })).await)["lines"].as_array().unwrap().len(), of(get(json!({ "before": 3, "limit": 1 })).await)["lines"][0]["n"].as_i64()), (1, Some(2)));
    show("RoomsList", &of(api::list(Of(app.clone())).await));
    let v = of(api::save(Of(app.clone()), Path(id.clone()), Ok(Json(json!({ "everyone": true, "day_usd": 5 })))).await);
    show("RoomRow, after a change", &v);
    assert!(v["everyone"] == true && no(api::save(Of(app.clone()), Path(id.clone()), Ok(Json(json!({ "lead": "ffffffffffff" })))).await).1["field"] == "lead");
    let v = of(api::stop(Of(app.clone()), Path(id.clone()), Ok(Json(json!({ "bot": S })))).await);
    show("RoomLive, ■ of one", &v);
    assert_eq!(v["live"]["turns"][0]["state"], "stopping");
    run(&app, &core, &mut now, 3).await;
    // round and round, to the limit
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET everyone = 0, day_usd = 0", [])?)).unwrap();
    for _ in 0..20 { let w = at_work(&app, &core, &id); if w.is_empty() { break } for b in w { let t = if b == P { "@sova: check once more" } else { "An empty basket goes through with a zero.\n@pilot: close the empty basket" }; core.end(&chat(&app, &id, &b), "answered", t); } run(&app, &core, &mut now, 2).await; }
    let v = of(get(json!({ "limit": 3 })).await);
    show("RoomOpen, at the limit", &v);
    let i = crate::api::inbox_from(&app, &app.hub.snapshot()["projects"].as_array().unwrap().clone(), &json!({})).await;
    show("RoomCard", &i["rooms"][0]);
    assert_eq!((i["rooms"].as_array().unwrap().len(), i["rooms"][0]["why"].as_str(), i["rooms"][0]["can"].clone()), (1, Some("asks"), json!(["continue"])));
    assert_eq!((v["live"]["can"].clone(), v["live"]["request"]["hands"].as_u64(), v["room"]["state"].as_str()), (json!(["continue"]), Some(8), Some("waiting")));
    let q = v["live"]["request"]["id"].as_i64().unwrap();
    assert_eq!(no(api::go_on(Of(app.clone()), Path(id.clone()), Ok(Json(json!({ "request": q + 1 })))).await).1["why"], "late");
    let v = of(api::go_on(Of(app.clone()), Path(id.clone()), Ok(Json(json!({ "request": q })))).await);
    assert_eq!((v["live"]["request"]["hands"].as_u64(), v["live"]["can"].clone(), api::cards(&app).len()), (Some(0), json!([]), 0));
    let f = api::file(Of(app.clone()), Path((id.clone(), "m1-0.png".into()))).await.unwrap_or_else(|_| panic!("the picture"));
    assert_eq!(f.headers()["content-type"], "image/png");
    assert!(api::file(Of(app.clone()), Path((id.clone(), "../agents.db".into()))).await.is_err());
    files::bodies(&app, &id, &show).await;
    // the workspace was deleted: the room is read, nobody can be asked, no other one is made there; a message written before is still the same one
    app.hub.set_projects(vec![json!({ "name": "fern-shop", "status": "running", "hub": true, "sessions": [], "ptys": [] })]);
    assert_eq!(of(get(json!({})).await)["room"]["problem"], "workspace_gone");
    assert_eq!((no(post(json!({ "rid": "m9", "text": "x", "shown": [P] })).await).1["why"].clone(), of(post(json!({ "rid": "m1", "text": "x", "shown": [P] })).await)["again"].clone()), (json!("workspace_gone"), json!(true)));
    assert_eq!(no(api::create(Of(app.clone()), Ok(Json(json!({ "rid": "r7", "workspace": WS, "bots": [P, S], "lead": P, "name": "x" })))).await).1["why"], "workspace_gone");
    assert_eq!(api::delete(Of(app.clone()), Path(id.clone())).await.unwrap_or_else(|_| panic!("delete")), StatusCode::NO_CONTENT);
    assert_eq!(no(get(json!({})).await).1["why"], "gone");
    let waits = |app: &App| app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM room_gone", [], |r| r.get::<_, i64>(0))?)).unwrap();
    assert_eq!(waits(&app), 3);
    for t in [now, now + 200_000] { roomrun::turn(&app, WS, t).await; }
    assert_eq!(waits(&app), 0, "its chats went with it");
    let mut frames = Vec::new();
    let mut rx = app.hub.frames();
    app.hub.room_changed("rm_0123456789ab", Some(17));
    while let Ok(f) = rx.try_recv() { frames.push(f); }
    show("RoomFrame", &frames[0]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A room that was never changed, with no schedule and no files: every field the page knows of it is there and says so — of the room, of its row in the list and in
/// the answer to a change, of its bots, of each kind of line, of what goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_new_is_there_and_empty() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let png = json!([{ "mime": "image/png", "data": "iVBORw0KGgo=" }]);
    let Ok(Json(v)) = crate::roomapi::message(Of(app.clone()), Path(ROOM.into()), Ok(Json(json!({ "rid": "r1", "text": "one", "files": png, "all": true, "shown": [P, S, L] })))).await else { panic!("the message") };
    let picture = json!({ "file": "r1-0.png", "name": "", "mime": "image/png", "size": 0, "shown": true, "gone": false });
    assert_eq!((&v["line"]["files"], &v["line"]["job"], &v["line"]["quiet"]), (&json!([picture]), &Value::Null, &Value::Null));
    for _ in 0..8 { run(&app, &core, &mut now, 1).await; for b in at_work(&app, &core, ROOM) { core.end(&chat(&app, ROOM, &b), "answered", if b == L { "NO_REPLY" } else { "Done." }); } }
    core.set(&chat(&app, ROOM, P), |c| c.extra = json!({ "cwd": "/home/coder/app" }));
    core.show(&app);
    let v = body(&app).await;
    let has = |v: &Value, want: Value| for (k, x) in want.as_object().unwrap() { assert_eq!(v.get(k), Some(x), "{k} of {v}"); };
    has(&v, json!({ "about": "", "about_at": 0, "anew": 0 }));
    has(&v["room"], json!({ "jobs": 0 }));
    has(&v["live"], json!({ "jobs": { "on": 0, "next": null, "held": 0, "asleep": [] }, "quiet": [], "hid": [] }));
    let lines = v["lines"].as_array().unwrap();
    assert_eq!(lines.iter().map(|l| l["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["owner", "answer", "answer", "note"]);
    has(&lines[0], json!({ "files": [picture], "job": null, "quiet": null }));
    has(&lines[1], json!({ "files": [] }));
    has(&lines[3], json!({ "files": [], "code": "quiet", "lead": "", "off": false, "job": null }));
    assert_eq!(v["members"].as_array().unwrap().iter().map(|m| (m["here"].as_bool(), m["gone"].as_bool(), m["dir"].as_str())).collect::<Vec<_>>(), [(Some(true), Some(false), Some("/home/coder/app")), (Some(true), Some(false), Some("")), (Some(true), Some(false), Some(""))]);
    // … one who was deleted, and the answer to a change
    let b = crate::bots::one(&app, L).unwrap();
    app.store.put_kv("bots", &json!(app.store.get_kv("bots").unwrap().unwrap().as_array().unwrap().iter().filter(|b| b["id"] != L).collect::<Vec<_>>())).unwrap();
    roomrun::bot_gone(&app, &b, now);
    let v = body(&app).await;
    has(&v["members"][2], json!({ "name": "Lira", "avatar": "face:pilot:blue", "chat": "", "here": false, "gone": true, "dir": "" }));
    let Ok(Json(v)) = crate::roomapi::save(Of(app.clone()), Path(ROOM.into()), Ok(Json(json!({ "everyone": true })))).await else { panic!("the change") };
    has(&v, json!({ "id": ROOM, "everyone": true, "jobs": 0, "about": "", "about_at": 0, "anew": 0 }));
    let _ = std::fs::remove_dir_all(dir);
}

/// What the rooms do for the changes, the schedule and the files alike. A line that is folded away is in no page, in no news of a bot, and named beside the feed,
/// as a grey one is; what a bot has set for himself is shown without his text; a file stands under its line. The owner's word makes a request of a schedule his
/// own. A bot who was told with his turn that he may keep silent has not failed, the lead neither; one who was not told has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_part_need_not_do_itself() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let job = |app: &App| app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().job;
    let put = |app: &App, sql: &str| app.store.tx(|c| Ok(c.execute(sql, [])?)).unwrap();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    put(&app, "UPDATE room_requests SET job = 12");
    assert_eq!(job(&app), Some(12));
    run(&app, &core, &mut now, 1).await;
    assert_eq!(job(&app), Some(12), "a pass leaves it be");
    say(&app, ROOM, "r2", "and more", &[S], now).unwrap();
    assert_eq!(job(&app), None);
    // the lead was told that he may keep silent, Sova, whose turn is given after that, was not
    put(&app, "UPDATE room_turns SET hush = 1");
    for b in [P, S] { run(&app, &core, &mut now, 1).await; core.end(&chat(&app, ROOM, b), "answered", "NO_REPLY"); }
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM), state(&app, ROOM).0), (["me: one", "me: and more", "P[quiet]", "S[no_answer empty]"].map(str::to_string).to_vec(), State::Over));
    // two runs of what Sova has set, the second folded into the first
    let run_of = |due: i64| json!({ "id": 13, "name": "A check of the queue of payouts", "due": due, "cron": "15 * * * *" });
    app.store.tx(|c| {
        for (due, data) in [(1, json!({ "job": run_of(1), "quiet": { "times": 2, "last": 2 } })), (2, json!({ "job": run_of(2) }))] { rooms::add(c, ROOM, &Line { kind: "job".into(), bot: S.into(), rid: Some(format!("job:13:{due}")), asked: vec![S.into()], text: "Look at the queue".into(), data, at: now, ..Default::default() })?; }
        c.execute("UPDATE room_feed SET hid = 1 WHERE n = 6", [])?;
        c.execute("INSERT INTO room_files (file, room, n, bot, name, mime, size, at) VALUES ('f0c1d2e3a4b5968778695a4b3c2d1e0f', ?1, 5, ?2, 'payouts.csv', 'text/csv', 18432, 1), ('c3n8b5v2m7k4j1h6', ?1, 5, ?2, 'screen.png', 'image/png', 9, 1)", [ROOM, S])?;
        Ok(c.execute("UPDATE room_files SET gone = 1 WHERE mime = 'text/csv'", [])?)
    }).unwrap();
    let v = body(&app).await;
    assert_eq!((v["lines"].as_array().unwrap().len(), &v["live"]["quiet"], &v["live"]["hid"]), (5, &json!([{ "n": 5, "times": 2, "last": 2 }]), &json!([6])));
    assert_eq!(v["lines"][4], json!({ "n": 5, "kind": "job", "at": now / 1000, "request": 0, "bot": S, "text": "", "job": run_of(1), "quiet": { "times": 2, "last": 2 },
        "files": [{ "file": "f0c1d2e3a4b5968778695a4b3c2d1e0f", "name": "payouts.csv", "mime": "text/csv", "size": 18432, "shown": false, "gone": true }, { "file": "c3n8b5v2m7k4j1h6", "name": "screen.png", "mime": "image/png", "size": 9, "shown": true, "gone": false }] }));
    assert_eq!(v["room"]["last"], json!({ "n": 5, "kind": "job", "bot": S, "code": "", "text": "", "at": now / 1000 }));
    assert_eq!(app.store.read(|c| rooms::line_at(c, ROOM, 6)).unwrap().map(|l| l.text), Some("Look at the queue".to_string()));
    put(&app, "DELETE FROM room_files");
    say(&app, ROOM, "r3", "Lira?", &[L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, L);
    assert!(w.contains("  [5] Sova (the bot's own job is due): Look at the queue\n") && !w.contains("[6]"), "{w}");
    // "Continue" is his word too
    core.end(&chat(&app, ROOM, L), "answered", "here");
    run(&app, &core, &mut now, 2).await;
    put(&app, &format!("UPDATE room_requests SET state = 'limit', why = 'asks', job = 12, held = '[{{\"row\":7,\"by\":\"owner\",\"to\":\"{L}\"}}]' WHERE id = (SELECT MAX(id) FROM room_requests)"));
    roomrun::go_on(&app, ROOM, now).unwrap();
    assert_eq!((job(&app), state(&app, ROOM).0), (None, State::Open));
    let _ = std::fs::remove_dir_all(dir);
}

/// The chats of a room say nothing of themselves: no "answer ready", no "error", no line to the channels, no group of "Inbox"; what asks the owner is told as any,
/// and leads to the room. A mark the workspace puts on a record of its own is taken away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_chat_says_nothing_and_asks_as_any() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let (c, own) = (chat(&app, ROOM, P), "5e550099-0000-4000-8000-000000000000");
    core.chats.lock().unwrap().insert(own.into(), Chat { made: json!({ "title": "its own" }), status: "working".into(), extra: json!({ "room": "rm_faked0000000", "last_text": "ready" }), ..Default::default() });
    core.set(&c, |x| x.extra = json!({ "last_text": "ready" }));
    let look = || { core.show(&app); let p = app.hub.snapshot()["projects"].as_array().unwrap().clone(); let s = p[0]["sessions"].as_array().unwrap().clone(); (p, s) };
    let (p, s) = look();
    let of = |s: &[Value], id: &str| s.iter().find(|x| x["id"] == id).unwrap()["room"].clone();
    assert_eq!((of(&s, &c), of(&s, own)), (json!(ROOM), Value::Null));
    let none = json!({ "waiting": [], "asks": [] });
    crate::push::on_snapshot(&app, &p, &json!({}), &none).await;
    for id in [c.as_str(), own] { core.set(id, |x| x.status = "idle".into()); }
    let (p, _) = look();
    crate::push::on_snapshot(&app, &p, &json!({}), &none).await;
    for id in [c.as_str(), own] { core.set(id, |x| x.status = "error".into()); }
    let (p, s) = look();
    let room = s.iter().find(|x| x["id"] == c.as_str()).unwrap().clone();
    let asks = json!({ "waiting": [{ "project": WS, "session": room, "pending": [{ "request_id": "q1", "tool_name": "Bash", "input": { "command": "cargo test" } }] }], "asks": [] });
    crate::push::on_snapshot(&app, &p, &json!({}), &asks).await;
    let sent: Vec<(String, String)> = app.push.sent.lock().unwrap().iter().map(|p| (p["kind"].as_str().unwrap().to_string(), p["url"].as_str().unwrap().to_string())).collect();
    assert_eq!(sent, [("done".to_string(), format!("/agents/?open={WS}/{own}")), ("permission".into(), format!("/agents/?section=bots&room={ROOM}")), ("error".into(), format!("/agents/?open={WS}/{own}"))]);
    let i = crate::api::inbox_from(&app, &p, &json!({})).await;
    assert_eq!(i["failed"].as_array().unwrap().iter().map(|x| x["session"]["id"].as_str().unwrap()).collect::<Vec<_>>(), [own]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The workspace stopped in the middle, for longer than a restart takes: the room stands and says so. "Continue" wakes the workspace — also while the turn cut
/// off there has not been stopped yet —, and the one who was cut goes on once, not twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_on_wakes_a_workspace_that_stopped_in_the_middle() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [S]);
    core.stopped.store(true, SeqCst); core.restart();
    crate::botwake::seen_for_tests(&app, WS, "stopped", chrono::Utc::now().timestamp_millis() - 1_000);
    run(&app, &core, &mut now, 1).await;
    assert_eq!(state(&app, ROOM).0, State::Open, "a restart is shorter");
    run(&app, &core, &mut now, 12).await;
    assert_eq!((state(&app, ROOM), pushes(&app), core.log("inbox")), ((State::Stopped, "workspace".into()), vec!["Release 1.4: the room has stopped".to_string()], 2));
    roomrun::go_on(&app, ROOM, now).unwrap();
    let e = app.store.inbox_rows("kind = 'room' AND state = 'waiting'", &[]).unwrap();
    assert_eq!(e.iter().map(|e| (e.bot.as_str(), e.why.as_deref(), e.preview["by"].as_str())).collect::<Vec<_>>(), [(S, Some("waking"), Some(OWNER))], "the press wakes it");
    core.stopped.store(false, SeqCst);
    app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    run(&app, &core, &mut now, 6).await;
    assert_eq!((core.log("interrupt"), core.log("off "), at_work(&app, &core, ROOM)), (0, 1, vec![S.to_string()]), "what was cut there is taken back first, and that alone");
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("The owner pressed \"Continue\"") && w.contains("  [2] Pilot: ok\n") && w.contains("\nPilot asks you, as a colleague:\n  check\n"), "what the cut turn was given he is given again: {w}");
    core.end(&chat(&app, ROOM, S), "answered", "checked");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "ready");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM), ["me: one", "P: ok →S check", "[workspace]", "S: checked", "P: ready"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A bot's chat deleted in the workspace behind the room's back: this turn says so, the next one opens a new chat and reads the last lines again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_deleted_there_is_opened_anew() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    let was = chat(&app, ROOM, P);
    core.chats.lock().unwrap().remove(&was);
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).last().unwrap(), "P[no_answer closed]");
    say(&app, ROOM, "r3", "three", &[], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert!(chat(&app, ROOM, P) != was && core.log("open") == 2);
    assert!(words(&app, &core, ROOM, P).contains("  [1] Owner: one\n"), "{}", words(&app, &core, ROOM, P));
    let _ = std::fs::remove_dir_all(dir);
}

/// A service from before the rooms ran for a while: it kept a bot's hidden chat and forgot whose room it is. The chat is found again, also when the bot's record names it no more; one that is
/// gone is opened anew, and told the room from the beginning, his own answers too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_of_before_ran_in_between() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "Done.");
    run(&app, &core, &mut now, 2).await;
    let was = chat(&app, ROOM, P);
    // it keeps the chat in the bot's record and drops whose room it is
    let mut all = app.store.get_kv("bots").unwrap().unwrap();
    let t = &mut all[0]["threads"][0];
    assert_eq!((t["session"].as_str(), t["kind"].as_str(), t["room"].as_str()), (Some(was.as_str()), Some("room"), Some(ROOM)));
    t.as_object_mut().unwrap().remove("room");
    app.store.put_kv("bots", &all).unwrap();
    roomrun::mark(&app);
    assert_eq!(app.store.get_kv("bots").unwrap().unwrap()[0]["threads"][0]["room"], ROOM);
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((chat(&app, ROOM, P), core.log("open "), words(&app, &core, ROOM, P).ends_with("The owner writes in the room:\ntwo")), (was, 1, true));
    // the thread itself is gone from the record, and the chat is there: it is his place still
    core.end(&chat(&app, ROOM, P), "answered", "And this.");
    run(&app, &core, &mut now, 2).await;
    let without = |app: &App| { let mut all = app.store.get_kv("bots").unwrap().unwrap(); all[0]["threads"] = json!([]); app.store.put_kv("bots", &all).unwrap(); };
    without(&app);
    let was = chat(&app, ROOM, P);
    say(&app, ROOM, "r3", "three", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.log("open "), chat(&app, ROOM, P) == was, words(&app, &core, ROOM, P).contains("[1]")), (1, true, false));
    // … and the chat is gone too: a new one, which is told the room from the beginning
    core.end(&was, "answered", "And that.");
    run(&app, &core, &mut now, 2).await;
    without(&app);
    core.chats.lock().unwrap().remove(&was);
    say(&app, ROOM, "r4", "four", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(core.log("open "), 2);
    let t = words(&app, &core, ROOM, P);
    assert!(t.contains("[1] Owner: one\n  [2] Pilot (you): Done.\n  [3] Owner: two\n  [4] Pilot (you): And this.\n"), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The bot's place in a room is no chat the owner writes to, nor one a job runs in; it takes the bot's new engine with its next turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_place_in_a_room_hears_the_room_alone_and_follows_its_bot() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    let c = chat(&app, ROOM, P);
    let e = crate::botinbox::send(Of(app.clone()), Path(P.into()), Json(json!({ "chat": c, "content": "past the room", "request_id": "x1" }))).await.err().unwrap();
    assert_eq!((e.0.as_u16(), e.1["error"].as_str()), (409, Some("this is the bot's place in a room: write in the room")));
    let mut all = app.store.get_kv("bots").unwrap().unwrap();
    all[0]["agent"] = json!("codex");
    app.store.put_kv("bots", &all).unwrap();
    // (nobody answers the first time: it is asked once more before the turn goes)
    core.wrong("/engine", Fault::DeafBefore);
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let calls = core.calls.lock().unwrap().clone();
    let at = |w: &str| calls.iter().rposition(|x| x.starts_with(w)).unwrap();
    assert!(calls.contains(&format!("engine {c} codex")) && at("engine") < at("inbox"), "{calls:?}");
    assert!(words(&app, &core, ROOM, P).contains("wait until every one of them is done"), "nobody calls him again on this engine");
    // a new sign-in of the bot takes it along, and no number the owner reads counts a chat he does not see
    let was = crate::bots::one(&app, P).unwrap();
    let mut next = was.clone(); next.account = "codex-1a2b3c4d".into();
    crate::botaccount::order(&app, &was, &next, false);
    assert!(crate::botaccount::for_app(&app, P).is_none());
    // a message to several bots stands in the chat of each: the search shows the room once, under its name; one of a room that is gone, never
    let hit = |chat: &str, room: Value, ts: i64| json!({ "id": chat, "title": "Release 1.4 · Pilot", "room": room, "ts": ts });
    let mut hits = vec![hit("a", json!(ROOM), 9), hit("b", Value::Null, 8), hit("c", json!(ROOM), 7), hit("d", json!("gone"), 6)];
    crate::search::rooms_once(&app, &mut hits);
    assert_eq!(hits.iter().map(|h| (h["id"].as_str().unwrap(), h["title"].as_str().unwrap())).collect::<Vec<_>>(), [("a", "Release 1.4"), ("b", "Release 1.4 · Pilot")]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The answer to a page that opens the room, but for its clock.
async fn body(app: &Arc<App>) -> Value { match crate::roomapi::get(Of(app.clone()), Path(ROOM.to_string()), Query(Default::default())).await { Ok(Json(mut v)) => { v["now"] = Value::Null; v } Err(e) => panic!("{}", e.1) } }
/// What the page shows of a room: its state and number in the list, and the line of each bot who has something going — whose, where, why.
async fn page(app: &Arc<App>, room: &str) -> (String, u64, Vec<String>) {
    let v = match crate::roomapi::get(Of(app.clone()), Path(room.to_string()), Query(Default::default())).await { Ok(Json(v)) => v, Err(e) => panic!("{}", e.1) };
    let who = |t: &Value| format!("{} {} {}", match t["bot"].as_str().unwrap() { P => "P", S => "S", _ => "L" }, t["state"].as_str().unwrap(), t["why"].as_str().unwrap()).trim_end().to_string();
    (v["room"]["state"].as_str().unwrap().to_string(), v["room"]["count"].as_u64().unwrap(), v["live"]["turns"].as_array().unwrap().iter().map(who).collect())
}
fn status(core: &Core, chat: &str) -> String { core.chats.lock().unwrap().get(chat).map(|c| c.status.clone()).unwrap_or_else(|| "gone".into()) }

/// Work that has no number — a worker the bot has given the matter to, a turn his chat has begun by itself — stands on the page with its ■, and ■ stops it: of him, of the whole
/// room; again while something still runs there, and he is given nothing before that. One press is one line. A room that is deleted takes it along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_reaches_what_has_no_number() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "assemble", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    let w = core.worker(P, &c);
    core.end(&c, "answered", "Given to a worker.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM).0, page(&app, ROOM).await), (State::Over, ("working".to_string(), 1, vec!["P apart".to_string()])));
    core.set(&w, |x| { x.status = "waiting".into(); x.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 1).await;
    assert_eq!(page(&app, ROOM).await.2, ["P apart owner"]);
    // the first stop leaves something running; a message written at once waits for the second
    core.deaf.store(1, SeqCst);
    roomrun::stop(&app, ROOM, Some(P), now).unwrap();
    assert_eq!(page(&app, ROOM).await.2, ["P stopping"]);
    say(&app, ROOM, "r2", "go on", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert!(core.log("interrupt") == 1 && core.log("inbox") == 1 && status(&core, &w) == "waiting");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((core.log("interrupt"), status(&core, &w).as_str(), at_work(&app, &core, ROOM)), (2, "exited", vec![P.to_string()]));
    core.end(&c, "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM), page(&app, ROOM).await), (vec!["me: assemble".to_string(), "P: Given to a worker.".into(), "P[stopped]".into(), "me: go on".into(), "P: ok".into()], ("quiet".to_string(), 0, vec![])));
    // a turn of its own; the whole room; nothing going: no line at all
    core.alone(&c);
    run(&app, &core, &mut now, 1).await;
    assert_eq!(page(&app, ROOM).await.2, ["P thinks"]);
    roomrun::stop(&app, ROOM, None, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    roomrun::stop(&app, ROOM, None, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).len(), told(&app, ROOM).pop().unwrap(), page(&app, ROOM).await.1), (6, "[stopped]".to_string(), 0));
    // the room is deleted while a worker is at work: he is stopped before the chat goes
    let w = core.worker(P, &c);
    run(&app, &core, &mut now, 1).await;
    assert!(roomrun::remove(&app, ROOM, now).unwrap());
    // (an answer that breaks off does not say that he has)
    core.deaf.store(1, SeqCst);
    core.wrong("/interrupt", Fault::Torn);
    run(&app, &core, &mut now, 1).await;
    assert_eq!((status(&core, &w).as_str(), status(&core, &c).as_str()), ("working", "idle"));
    run(&app, &core, &mut now, 5).await;
    assert_eq!((status(&core, &w).as_str(), status(&core, &c).as_str()), ("exited", "gone"));
    let _ = std::fs::remove_dir_all(dir);
}

/// ■ of one who has a turn and another one behind it: both are over, one line says so, and he who had asked gets the word back. What the owner has stopped is not
/// asked again when he writes to that bot later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_press_is_one_line() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    say(&app, ROOM, "r2", "and more", &[S], now).unwrap();
    assert_eq!(page(&app, ROOM).await, ("working".to_string(), 2, vec!["P thinks".to_string(), "S thinks".into()]), "one line for a bot");
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: and this");
    crate::botinbox::look_now(&app, WS);
    run(&app, &core, &mut now, 1).await;
    // (asked before the press, not given yet: stopped with the rest)
    assert!(told(&app, ROOM).pop().unwrap() == "P: ok →S and this" && core.log("inbox") == 2);
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert!(at_work(&app, &core, ROOM) == [P] && words(&app, &core, ROOM, P).contains("(Sova was stopped by the owner)"));
    core.end(&chat(&app, ROOM, P), "answered", "more\n@sova: check the payment");
    run(&app, &core, &mut now, 3).await;
    // (asked after the press: she answers, that alone)
    let w = words(&app, &core, ROOM, S);
    assert!(at_work(&app, &core, ROOM) == [S] && w.contains("Pilot asks you, as a colleague:\n  check the payment\n") && w.contains("    asks Sova: and this\n"), "{w}");
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert!(at_work(&app, &core, ROOM) == [P] && words(&app, &core, ROOM, P).contains("(Sova was stopped by the owner)\nYou wait for nobody any more"), "{}", words(&app, &core, ROOM, P));
    core.end(&chat(&app, ROOM, P), "answered", "all right");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r3", "how are things?", &[S], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, S);
    assert!(!w.contains("asks you, as a colleague") && w.contains("    asks Sova: check the payment\n") && w.ends_with(">>>\nThe owner writes in the room:\nhow are things?"), "{w}");
    assert_eq!(told(&app, ROOM).iter().filter(|l| *l == "S[stopped]").count(), 2, "{:?}", told(&app, ROOM));
    // the same with nothing in line behind her: she thinks, and what a colleague asked meanwhile waits for the end of the round
    core.end(&chat(&app, ROOM, S), "answered", "fine");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r4", "both", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "yes\n@sova: have a look");
    crate::botinbox::look_now(&app, WS);
    run(&app, &core, &mut now, 1).await;
    assert!(told(&app, ROOM).pop().unwrap() == "P: yes →S have a look" && turns(&app, ROOM).iter().filter(|t| t.is != crate::roomrules::Is::Done).count() == 1);
    let given = core.log("inbox");
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert!(at_work(&app, &core, ROOM) == [P] && core.log("inbox") == given + 1 && words(&app, &core, ROOM, P).contains("(Sova was stopped by the owner)"), "{:?}", told(&app, ROOM));
    let _ = std::fs::remove_dir_all(dir);
}

/// A worker comes back and the chat begins a turn of its own; the owner's next message waits behind it. Its word comes into the feed before the answer to his, told as a late one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_without_a_number_is_not_lost_behind_one_that_has() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "assemble", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.end(&c, "answered", "Given to a worker.");
    run(&app, &core, &mut now, 2).await;
    core.alone(&c);
    say(&app, ROOM, "r2", "and meanwhile tell me what time it is", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert!(core.log("inbox") == 2 && at_work(&app, &core, ROOM).is_empty(), "behind the turn that has no number");
    core.end(&c, "answered", "ASSEMBLED: build 1.4 lies in dist");
    // both end between two looks; and what stands before his message breaks off on its way, once
    core.end(&c, "answered", "Noon.");
    core.wrong("/events", Fault::Torn);
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM), ["me: assemble", "P: Given to a worker.", "me: and meanwhile tell me what time it is", "P(late): ASSEMBLED: build 1.4 lies in dist", "P: Noon."]);
    assert_eq!(pushes(&app), ["Release 1.4: the answer is ready", "Release 1.4: Pilot answers", "Release 1.4: the answer is ready"]);
    assert_eq!(feed(&app, ROOM)[3].request, feed(&app, ROOM)[1].request, "of the request that began it");
    let _ = std::fs::remove_dir_all(dir);
}

/// What the journal and the record do not tell each other. A helper whose end the engine never told: the record has none at work, and the answer is what was said. A turn for a report that the engine has
/// begun and the record does not show for minutes is no engine that does not start; cut off by the limit of the sign-in it waits as any. An adapter that never came back to a chat whose helpers it took along.
/// Somebody else has the word by now: his answer does not wait for the end of that. A turn longer than a look reads, and a helper who does more than that: read by the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_record_and_the_journal_are_read_together() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let mut k = 0;
    let c = { say(&app, ROOM, "r", "one", &[], now).unwrap(); run(&app, &core, &mut now, 1).await; chat(&app, ROOM, P) };
    macro_rules! next { () => {{ k += 1; say(&app, ROOM, &format!("r{k}"), "more", &[], now).unwrap(); run(&app, &core, &mut now, 2).await; assert_eq!(at_work(&app, &core, ROOM), [P]); }} }
    core.helps(&c, 1, "Without him.");
    run(&app, &core, &mut now, 2).await;
    core.set(&c, |c| c.tasks.clear());
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Without him.");
    macro_rules! look { ($ms:expr) => {{ now += $ms - 11_000; run(&app, &core, &mut now, 1).await; }} }
    let ended = |c: &mut Chat| { let t = c.tasks.remove(0); for s in ["task_updated", "task_notification"] { c.put(json!({ "kind": "task", "subtype": s, "task_id": t["task_id"], "status": "completed" })); } };
    // (the record is a moment ahead of the journal: nobody is at work by it, and the report is on its way)
    next!();
    core.helps(&c, 1, "Waiting for word.");
    run(&app, &core, &mut now, 2).await;
    let t = core.chats.lock().unwrap()[&c].tasks.clone();
    core.set(&c, |c| c.tasks.clear());
    look!(500);
    look!(500);
    assert_eq!(told(&app, ROOM).pop().unwrap(), "me: more");
    core.set(&c, |c| c.tasks = t);
    core.reports(&c);
    core.end(&c, "answered", "Word has come.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Word has come.");
    // (the report is there, and the engine takes some seconds to begin)
    next!();
    core.helps(&c, 1, "Waiting some more.");
    core.set(&c, ended);
    for _ in 0..3 { look!(4_000); }
    assert_eq!(told(&app, ROOM).pop().unwrap(), "me: more");
    core.set(&c, |c| { let m = c.last.unwrap(); c.begins(m, false); });
    core.end(&c, "answered", "Began and finished.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Began and finished.");
    next!();
    core.helps(&c, 1, "Waiting.");
    core.reports(&c);
    run(&app, &core, &mut now, 1).await;
    now += 60_000;
    run(&app, &core, &mut now, 1).await;
    assert_eq!(page(&app, ROOM).await.2, ["P thinks"]);
    core.end(&c, "error", "429 limit reached");
    let until = now + 200_000;
    core.set(&c, |c| c.extra = json!({ "waits_for": "limit", "limit_until": until }));
    run(&app, &core, &mut now, 3).await;
    assert_eq!((page(&app, ROOM).await.2, told(&app, ROOM).pop().unwrap()), (vec!["P waits limit".to_string()], "me: more".to_string()));
    // (an hour of that is not read again and again, nor is the adapter asked more often than at its beat)
    let asked = |core: &Core, what: &str| core.hits.lock().unwrap().iter().filter(|h| h.contains(what)).count();
    let was = (asked(&core, "/events?"), asked(&core, "inbox?n="));
    for _ in 0..20 { look!(1_000); }
    let is = (asked(&core, "/events?") - was.0, asked(&core, "inbox?n=") - was.1);
    assert!(is.0 <= 1 && (1..=3).contains(&is.1), "{is:?}");
    // (a service that has just begun, and has not heard the workspace yet: it knows of no limit, and ends nothing)
    {
        let a = crate::ids::tests::reopen(&app);
        a.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
        roomrun::mark(&a);
        a.hub.set_projects(vec![json!({ "name": WS, "status": "running", "hub": false, "sessions": [], "ptys": [] })]);
        let asked = core.count.load(SeqCst);
        for k in 1..4 { crate::botinbox::pass(&a, now + k * 20_000).await; }
        assert!(core.count.load(SeqCst) > asked && told(&app, ROOM).pop().unwrap() == "me: more", "{:?}", told(&app, ROOM));
    }
    now = until;
    core.set(&c, |c| { let m = c.last.unwrap(); c.extra = json!({}); c.put(json!({ "kind": "user", "content": [{ "type": "text", "text": "go on" }], "qid": format!("limit:{}", c.asked[&m]) })); c.begins(m, true); });
    core.end(&c, "answered", "Waited it out.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Waited it out.");
    next!();
    core.helps(&c, 1, "Waiting.");
    run(&app, &core, &mut now, 2).await;
    core.set(&c, |c| { c.tasks.clear(); c.status = "exited".into(); });
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P[no_answer unknown]");
    core.set(&c, |c| c.status = "idle".into());
    // a worker comes back while his helper is at work: each matter has its word, and the answer waits for its own helper alone
    next!();
    core.helps(&c, 1, "So it is for now.");
    core.alone(&c);
    core.leaves(&c, "The worker has assembled it.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), page(&app, ROOM).await.2), ("me: more".to_string(), vec!["P thinks".to_string()]));
    core.reports(&c);
    core.end(&c, "answered", "Now that is all.");
    core.reports(&c);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).iter().rev().take(2).rev().cloned().collect::<Vec<_>>(), page(&app, ROOM).await.2.len()), (vec!["P(late): The worker has assembled it.".to_string(), "P: Now that is all.".into()], 0));
    core.end(&c, "answered", "NO_REPLY");
    run(&app, &core, &mut now, 3).await;
    // thousands of events before the answer, and behind it
    next!();
    core.set(&c, |c| for _ in 0..21_000 { c.put(json!({ "kind": "tool_result", "content": [] })); });
    core.end(&c, "answered", "Worked for long.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Worked for long.");
    next!();
    core.helps(&c, 1, "Started.");
    core.set(&c, |c| for _ in 0..12_000 { c.put(json!({ "kind": "tool_result", "content": [], "parent_tool_use_id": "t" })); });
    core.reports(&c);
    core.end(&c, "answered", "He worked for long too.");
    run(&app, &core, &mut now, 4).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), ("P: He worked for long too.".to_string(), State::Over));
    // the rooms are looked at when a chat of theirs moves, not whenever somebody else in the workspace does something
    crate::roomrun::woken(&app);
    core.chats.lock().unwrap().insert("5e550099-0000-4000-8000-000000000000".into(), Chat { made: json!({ "title": "its own" }), status: "working".into(), extra: json!({}), ..Default::default() });
    core.show(&app);
    assert!(crate::roomrun::woken(&app).is_empty());
    let w = core.worker(P, &c);
    core.show(&app);
    assert_eq!(crate::roomrun::woken(&app), [WS]);
    core.set(&w, |w| w.status = "idle".into());
    core.show(&app);
    assert_eq!(crate::roomrun::woken(&app), [WS]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The usage limit of the sign-in cuts a turn off in the middle — that of a message, that for a report of his helper, after what he had said already: the page says until when, the feed says nothing, and he is asked no
/// more often than at the adapter's beat; when it is over he goes on, a look of the adapter's clock later — the record says nothing of the limit then, and what he goes on with lies in the queue —, and his answer is one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_in_the_middle_of_a_turn() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    for (k, helper) in [false, true, false, true].into_iter().enumerate() {
        say(&app, ROOM, &format!("r{k}"), "well", &[], now).unwrap();
        run(&app, &core, &mut now, 2).await;
        let c = chat(&app, ROOM, P);
        if helper { core.helps(&c, 1, "Started one."); core.reports(&c); }
        run(&app, &core, &mut now, 1).await;
        let until = now + 300_000;
        core.limits(&c, until);
        run(&app, &core, &mut now, 3).await;
        assert_eq!((page(&app, ROOM).await.2, told(&app, ROOM).pop().unwrap()), (vec!["P waits limit".to_string()], "me: well".to_string()));
        now = until;
        for _ in 0..2 { now -= 10_500; run(&app, &core, &mut now, 1).await; assert_eq!(told(&app, ROOM).pop().unwrap(), "me: well", "{k}: the adapter's clock has not looked yet"); }
        assert_eq!(at_work(&app, &core, ROOM).len() + core.chats.lock().unwrap()[&c].runs.is_some() as usize, if helper { 1 } else { 2 });
        core.end(&c, "answered", &format!("Waited it out {k}."));
        run(&app, &core, &mut now, 3).await;
        assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), (format!("P: Waited it out {k}."), State::Over));
    }
    assert_eq!(told(&app, ROOM).len(), 8, "{:?}", told(&app, ROOM));
    let _ = std::fs::remove_dir_all(dir);
}

/// Two bots whose engine does not start hold neither the places of the workspace nor the room: another room goes on after half a minute, the page says why, and in ten minutes the feed does. So does
/// a bot whose settings the workspace does not take. Nobody has answered: the notification does not say that they have.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_does_not_start_holds_nobody() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    make(&app, "rm_other", &[L, P]);
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    for b in [P, S] { core.end(&chat(&app, ROOM, b), "answered", "ok"); }
    run(&app, &core, &mut now, 2).await;
    for b in [P, S] { core.set(&chat(&app, ROOM, b), |c| { c.dead = true; c.extra = json!({ "failed": "the project's folder is not there" }); }); }
    say(&app, ROOM, "r2", "two", &[P, S], now).unwrap();
    say(&app, "rm_other", "q1", "and here?", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert!(page(&app, ROOM).await.2 == ["P thinks", "S thinks"] && at_work(&app, &core, "rm_other").is_empty(), "on their way");
    now += 30_000;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, ROOM).await.2, at_work(&app, &core, "rm_other")), (vec!["P waits engine".to_string(), "S waits engine".into()], vec![L.to_string()]));
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 3).await;
    let l = feed(&app, ROOM);
    assert_eq!(l[l.len() - 2..].iter().map(|l| (l.data["code"].as_str().unwrap(), l.data["why"].as_str().unwrap(), l.data["words"].as_str().unwrap())).collect::<Vec<_>>(), [("no_answer", "engine", "the project's folder is not there"); 2]);
    assert_eq!((state(&app, ROOM).0, core.log("off "), core.log("interrupt")), (State::Over, 2, 0));
    let p = app.push.sent.lock().unwrap().iter().rfind(|p| p["room"] == ROOM).cloned().unwrap();
    assert!(p["title"] == "Release 1.4: the bots have finished without an answer" && p["body"].as_str().unwrap().ends_with(": no answer. the project's folder is not there"), "{p}");
    // the owner writes once more to one who does not start: the first turn ends with its note, the second is tried, and answers when the engine is there again
    say(&app, ROOM, "r3", "three", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    now += 40_000;
    run(&app, &core, &mut now, 1).await;
    say(&app, ROOM, "r4", "four", &[P], now).unwrap();
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 3).await;
    core.set(&chat(&app, ROOM, P), |c| { c.dead = false; c.status = "idle".into(); });
    run(&app, &core, &mut now, 2).await;
    assert!(at_work(&app, &core, ROOM) == [P] && words(&app, &core, ROOM, P).ends_with("four"), "{:?} {:?}", turns(&app, ROOM).last(), told(&app, ROOM));
    assert_eq!(feed(&app, ROOM).iter().filter(|l| l.data["why"] == "engine").count(), 3);
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM).0, State::Over);
    // the settings of a bot are not written: he waits, and gives his place back
    core.no_file.store(1000, SeqCst);
    make(&app, "rm_third", &[S, P, L]);
    say(&app, "rm_third", "t1", "and here", &[S], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(page(&app, "rm_third").await.2, ["S waits settings"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// An engine that starts and never comes up is at work for two minutes; then it gives its place back, ten more and the feed says why, and its process is stopped — nothing else would ever end that —: the next turn
/// starts it anew. ■ gets through to one the same way, and until then the bot is given nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_that_hangs_at_its_start() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    make(&app, "rm_other", &[L, P]);
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    for b in [P, S] { core.end(&chat(&app, ROOM, b), "answered", "ok"); }
    run(&app, &core, &mut now, 2).await;
    for b in [P, S] { core.set(&chat(&app, ROOM, b), |c| c.hangs = true); }
    say(&app, ROOM, "r2", "two", &[P, S], now).unwrap();
    say(&app, "rm_other", "q1", "and here?", &[], now).unwrap();
    run(&app, &core, &mut now, 6).await;
    assert!(page(&app, ROOM).await.2 == ["P thinks", "S thinks"] && at_work(&app, &core, "rm_other").is_empty(), "it may take its time: {:?}", page(&app, ROOM).await);
    now += 60_000;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, ROOM).await.2, at_work(&app, &core, "rm_other")), (vec!["P waits engine".to_string(), "S waits engine".into()], vec![L.to_string()]));
    core.end(&chat(&app, "rm_other", L), "answered", "ok");
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 3).await;
    assert_eq!((feed(&app, ROOM).iter().filter(|l| l.data["why"] == "engine").count(), core.log("halt "), [P, S].map(|b| status(&core, &chat(&app, ROOM, b)))), (2, 2, ["exited", "exited"].map(str::to_string)));
    assert_eq!((state(&app, ROOM).0, page(&app, ROOM).await.1), (State::Over, 0));
    core.set(&chat(&app, ROOM, P), |c| c.hangs = false);
    say(&app, ROOM, "r3", "three", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!((at_work(&app, &core, ROOM), status(&core, &chat(&app, ROOM, S))), (vec![P.to_string()], "starting".to_string()));
    // ■ of one that hangs: what waited for it is off, and nothing says that it is at rest
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), page(&app, ROOM).await.2), ("S[stopped]".to_string(), vec!["P thinks".to_string(), "S stopping".into()]));
    say(&app, ROOM, "r4", "four", &[S], now).unwrap();
    core.set(&chat(&app, ROOM, S), |c| c.hangs = false);
    let given = core.log("inbox ");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.log("inbox "), core.log("halt ")), (given, 2));
    now += 120_000;
    run(&app, &core, &mut now, 3).await;
    assert_eq!((core.log("halt "), at_work(&app, &core, ROOM)), (3, vec![P.to_string(), S.to_string()]));
    for b in [P, S] { core.end(&chat(&app, ROOM, b), "answered", "ok"); }
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM).0, crate::roomrun::held(&app)), (State::Over, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// The clock of the host is set an hour back in the middle of everything: nothing waits until it has caught up — an answer behind helpers that was to stand still for a moment, a stop nobody has heard, a number whose
/// end was asked for in vain, a turn that is tried again, the ten minutes of one who waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_that_is_set_back_holds_nobody() {
    const HOUR: i64 = 3_600_000;
    let (mut app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let [p, s] = [P, S].map(|b| chat(&app, ROOM, b));
    core.helps(&p, 1, "Waiting.");
    core.reports(&p);
    run(&app, &core, &mut now, 2).await;
    core.end(&p, "answered", "Done.");
    now -= 10_500;
    run(&app, &core, &mut now, 1).await;
    core.wrong("/interrupt", Fault::DeafBefore);
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    now -= 10_500;
    run(&app, &core, &mut now, 1).await;
    assert_eq!((told(&app, ROOM), status(&core, &s).as_str()), (vec!["me: one".to_string()], "working"));
    now -= HOUR;
    run(&app, &core, &mut now, 4).await;
    assert_eq!((told(&app, ROOM)[1..].iter().cloned().collect::<std::collections::BTreeSet<_>>(), state(&app, ROOM).0), (["P: Done.", "S[stopped]"].map(str::to_string).into(), State::Over));
    // asked in vain, and tried in vain: both once more within a beat
    say(&app, ROOM, "r2", "two", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&p, "answered", "And this.");
    core.wrong("inbox?n=", Fault::DeafBefore);
    run(&app, &core, &mut now, 1).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "me: two");
    now -= HOUR;
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: And this.");
    core.no_file.store(1, SeqCst);
    say(&app, ROOM, "r3", "three", &[L, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(page(&app, ROOM).await.2, ["S thinks", "L waits settings"]);
    // (… while the service was down)
    now -= HOUR;
    app = again(&app, &core);
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [S, L]);
    // the ten minutes begin anew at the most
    core.set(&chat(&app, ROOM, L), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 1).await;
    core.end(&s, "answered", "ok\n@pilot: have a look");
    run(&app, &core, &mut now, 1).await;
    now -= HOUR;
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), at_work(&app, &core, ROOM)), ("L[waits]".to_string(), vec![P.to_string(), L.to_string()]));
    // … nor does an engine that does not start, a journal that does not read, a workspace that stopped
    core.end(&p, "answered", "ok");
    core.set(&chat(&app, ROOM, L), |c| c.extra = json!({}));
    core.end(&chat(&app, ROOM, L), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    core.end(&s, "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM).0, State::Over);
    core.set(&s, |c| c.dead = true);
    say(&app, ROOM, "r4", "four", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&p, "answered", "Not to be read.");
    *core.no_journal.lock().unwrap() = Some((502, "agentd: the answer is over the limit of 16 MiB".into()));
    run(&app, &core, &mut now, 1).await;
    now -= HOUR;
    run(&app, &core, &mut now, 4).await;
    assert_eq!(page(&app, ROOM).await.2, ["P waits retry", "S waits engine"], "his engine did start");
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 1).await;
    assert!(told(&app, ROOM).contains(&"P: Not to be read.…".to_string()), "{:?}", told(&app, ROOM));
    *core.no_journal.lock().unwrap() = None;
    say(&app, ROOM, "r5", "five", &[P], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.stopped.store(true, SeqCst); core.restart();
    crate::botwake::seen_for_tests(&app, WS, "stopped", now + 1);
    run(&app, &core, &mut now, 1).await;
    now -= HOUR;
    run(&app, &core, &mut now, 12).await;
    assert_eq!(state(&app, ROOM), (State::Stopped, "workspace".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

/// A workspace that takes requests and answers none holds nobody else's rooms, and is not asked a second time while the first one hangs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_that_hangs_holds_nobody_else() {
    let (app, core, dir) = rig().await;
    let there = |name: &str| json!({ "name": name, "status": "running", "hub": true, "sessions": [], "ptys": [] });
    app.hub.set_projects(vec![there(WS), there("fern-shop")]);
    let c = |k: u8| format!("5e55009{k}-0000-4000-8000-000000000000");
    app.store.tx(|x| { rooms::gone(x, WS, &c(1), 1)?; rooms::gone(x, "fern-shop", &c(2), 1) }).unwrap();
    core.wrong(&c(1), Fault::KillBefore);
    crate::roomrun::beat(&app, vec![WS.into(), "fern-shop".into()]);
    let left = || app.store.read(|x| Ok(x.prepare("SELECT workspace FROM room_gone")?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap();
    // (… and the first is asked and hangs: the core of the rig holds one fault at a time, and the next one would take the place of one that nobody has met yet)
    assert!(crate::flowrig::live::until(10, || (left() == [WS] && core.on.lock().unwrap().is_none()).then_some(())).await.is_some(), "{:?}", left());
    let asked = |k: u8| core.hits.lock().unwrap().iter().filter(|h| h.contains(&c(k))).count();
    // (asked for while its work is under way: not twice at once, and once more behind it)
    app.store.tx(|x| rooms::gone(x, "fern-shop", &c(3), 1)).unwrap();
    core.wrong(&c(3), Fault::Hold);
    assert!(crate::flowrig::live::until(10, || { crate::roomrun::beat(&app, vec!["fern-shop".into()]); (asked(3) == 1).then_some(()) }).await.is_some());
    crate::roomrun::woken(&app);
    crate::roomrun::beat(&app, vec![WS.into(), "fern-shop".into()]);
    assert_eq!((asked(1), asked(3), crate::roomrun::woken(&app).len()), (1, 1, 0));
    core.go.notify_one();
    assert!(crate::flowrig::live::until(10, || (crate::roomrun::woken(&app) == ["fern-shop"]).then_some(())).await.is_some());
    assert_eq!(left(), [WS]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The owner's own word at the adapter that waits for nothing but the next one — written before "Stop everything", cut at the end of a chain of continuations —
/// makes way for it: his next message has both, and the worker his chat has at work goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_word_goes_past_his_own_that_waits() {
    for (hold, shown) in [("pause", "pause"), ("limit", "stood")] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        let c = chat(&app, ROOM, P);
        let w = core.worker(P, &c);
        core.set(&c, |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": hold }); });
        run(&app, &core, &mut now, 1).await;
        assert_eq!(page(&app, ROOM).await.2, [format!("P waits {shown}")]);
        now += roomrun::WAIT_MS;
        run(&app, &core, &mut now, 1).await;
        assert_eq!(pushes(&app), ["Release 1.4: Pilot is waiting for a message from you"], "his answer does not come by itself");
        say(&app, ROOM, "r2", "Pilot, continue", &[], now).unwrap();
        run(&app, &core, &mut now, 3).await;
        assert!(at_work(&app, &core, ROOM) == [P] && words(&app, &core, ROOM, P).ends_with(">>>\nThe owner writes in the room:\nlet us begin\n\nThen he adds:\nPilot, continue"), "{hold}: {}", words(&app, &core, ROOM, P));
        assert_eq!((core.log("off "), core.log("interrupt"), status(&core, &w).as_str()), (1, 0, "working"), "that number alone");
        core.end(&c, "answered", "Done.");
        run(&app, &core, &mut now, 2).await;
        assert_eq!(told(&app, ROOM), ["me: let us begin", "me: Pilot, continue", "P: Done."], "nobody has stopped anything");
        let _ = std::fs::remove_dir_all(dir);
    }
    // the turn is over for the adapter, and the engine goes on with what a helper has brought: the number alone is taken back, and what he has said is not lost
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.helps(&c, 1, "Started one, waiting.");
    core.reports(&c);
    core.set(&c, |c| c.extra = json!({ "waits_for": "limit" }));
    run(&app, &core, &mut now, 2).await;
    assert_eq!(page(&app, ROOM).await.2, ["P waits stood"]);
    say(&app, ROOM, "r2", "Pilot, continue", &[], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert_eq!((core.log("inbox "), at_work(&app, &core, ROOM).len()), (2, 0), "his word goes past, and waits for the end of what he does by himself");
    core.end(&c, "answered", "NO_REPLY");
    run(&app, &core, &mut now, 1).await;
    assert_eq!(at_work(&app, &core, ROOM), [P]);
    core.end(&c, "answered", "Done.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM), ["me: let us begin", "me: Pilot, continue", "P(late): Started one, waiting.", "P: Done."]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A turn that waits here for a limit, and the workspace is stopped. What the owner writes then joins that turn and wakes the workspace, also when the turn was a colleague's ask; what he
/// wrote before the stop wakes nothing, whenever its turn gets its place. A limit's wait has an end in a workspace that does not run, too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_that_joins_a_turn_held_here_wakes_the_workspace() {
    for owners in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, S), "answered", "ok");
        core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "limit_until": now + 40 * 3_600_000 }));
        core.end(&chat(&app, ROOM, P), "answered", if owners { "ok" } else { "ok\n@sova: check" });
        run(&app, &core, &mut now, 2).await;
        if owners { say(&app, ROOM, "r2", "Sova, two", &[S], now).unwrap(); }
        run(&app, &core, &mut now, 2).await;
        let held = || app.store.inbox_rows("kind = 'room' AND state = 'waiting'", &[]).unwrap();
        assert_eq!(held().iter().map(|e| (e.bot.clone(), e.why.clone().unwrap(), e.preview["by"].clone())).collect::<Vec<_>>(), [(S.to_string(), "limit".to_string(), json!(if owners { OWNER } else { P }))]);
        let v = match crate::roomapi::get(Of(app.clone()), Path(ROOM.to_string()), Query(Default::default())).await { Ok(Json(v)) => v, Err(e) => panic!("{}", e.1) };
        assert!(v["live"]["turns"][0]["why"] == "limit" && v["live"]["turns"][0]["until"].as_i64().unwrap() > now / 1000 + 39 * 3600, "until when is known before it goes: {}", v["live"]);
        core.stopped.store(true, SeqCst);
        core.show(&app);
        crate::botwake::seen_for_tests(&app, WS, "stopped", now + 1_000);
        run(&app, &core, &mut now, 1).await;
        assert!(held()[0].created_at < now - 1_000 && held()[0].why.as_deref() != Some("waking"), "what was written before the stop wakes nothing");
        now += 60_000;
        say(&app, ROOM, "r3", "Sova, are you here?", &[S], now).unwrap();
        let e = held().pop().unwrap();
        assert_eq!((e.why.as_deref(), e.preview["by"].as_str(), e.created_at), (Some("waking"), Some(OWNER), now), "owners {owners}");
        assert_eq!(turns(&app, ROOM).last().unwrap().msgs.len(), if owners { 2 } else { 1 });
        run(&app, &core, &mut now, 20).await;
        assert_eq!(state(&app, ROOM).0, State::Open, "a word that is to wake it holds the request open");
        // up again, the limit still on: it goes when that is over, once, with everything
        core.stopped.store(false, SeqCst);
        run(&app, &core, &mut now, 3).await;
        assert_eq!(held()[0].why.as_deref(), Some("limit"));
        core.stopped.store(true, SeqCst);
        core.show(&app);
        now += 9 * 86_400_000;
        run(&app, &core, &mut now, 2).await;
        assert_eq!((feed(&app, ROOM).iter().filter(|l| l.data["why"] == "expired").count(), held().len()), (1, 0));
        let _ = std::fs::remove_dir_all(dir);
    }
    // three are asked, two think, the third is in line; the owner stops the workspace: it is not woken for her
    let (app, core, dir) = rig().await;
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET everyone = 1", [])?)).unwrap();
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "to everybody", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.stopped.store(true, SeqCst); core.restart(); core.show(&app);
    crate::botwake::seen_for_tests(&app, WS, "stopped", now + 1);
    for _ in 0..13 {
        run(&app, &core, &mut now, 1).await;
        assert!(app.store.inbox_rows("kind = 'room' AND why = 'waking'", &[]).unwrap().is_empty(), "{:?}", app.store.inbox_rows("kind = 'room'", &[]).unwrap());
    }
    assert_eq!((state(&app, ROOM), pushes(&app)), ((State::Stopped, "workspace".to_string()), vec!["Release 1.4: the room has stopped".to_string()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// The owner writes again to one who waits for his leave: the round does not wait longer for that, one line says that the others go on, and she is given his second word once she is free —
/// told that it comes late.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_word_to_one_who_waits_holds_nobody_and_is_not_lost() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 1).await;
    now += 300_000;
    say(&app, ROOM, "r2", "and what about the double payment?", &[P, S], now).unwrap();
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "looking\n@lira: fix the text");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(page(&app, ROOM).await, ("waiting".to_string(), 1, vec!["S waits owner".to_string()]));
    now += 300_000;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((status(&core, &chat(&app, ROOM, L)).as_str(), told(&app, ROOM).pop().unwrap()), ("working", "S[waits]".to_string()), "ten minutes from when she began to wait");
    core.end(&chat(&app, ROOM, L), "answered", "fixed it");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM).0, page(&app, ROOM).await), (State::Over, ("waiting".to_string(), 1, vec!["S waits owner".to_string()])));
    // hours later he gives his leave
    now += 7_200_000;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, S), "answered", "one is ready");
    run(&app, &core, &mut now, 3).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("\nThis comes to you late: the others went on without you.") && !w.contains("fixed it") && w.ends_with(">>>\nThe owner writes in the room:\nand what about the double payment?"), "{w}");
    core.end(&chat(&app, ROOM, S), "answered", "the payment is clean\n@lira: more");
    run(&app, &core, &mut now, 2).await;
    let t = told(&app, ROOM);
    assert_eq!(t[t.len() - 3..], ["P: The result.".to_string(), "S(late): one is ready".into(), "S(late): the payment is clean\n@lira: more".into()]);
    assert_eq!((t.iter().filter(|l| *l == "S[waits]").count(), page(&app, ROOM).await.1), (1, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// One whose limit is known is not given her turn; the others go on after ten minutes. Asked again meanwhile, she has one turn for both asks when the limit is over; asked nothing more, she is given the old one
/// late, with what was said up to the line where the others went on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_held_here_goes_late_or_with_the_next_one() {
    for again in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        say(&app, ROOM, "r0", "one", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, S), "answered", "ok");
        run(&app, &core, &mut now, 2).await;
        core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "limit_until": now + 3 * 3_600_000 }));
        say(&app, ROOM, "r1", "check the payment", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: check the payment");
        run(&app, &core, &mut now, 2).await;
        now += roomrun::WAIT_MS;
        run(&app, &core, &mut now, 2).await;
        let n = feed(&app, ROOM).pop().unwrap();
        assert!(n.data["for"] == "limit" && n.data["until"].as_i64().unwrap() > now, "{:?}", n.data);
        core.end(&chat(&app, ROOM, P), "answered", if again { "Once more.\n@sova: and the basket" } else { "Without Sova." });
        run(&app, &core, &mut now, 2).await;
        core.end(&chat(&app, ROOM, P), "answered", "Without Sova.");
        now += 3 * 3_600_000;
        run(&app, &core, &mut now, 3).await;
        let w = words(&app, &core, ROOM, S);
        assert_eq!(core.calls.lock().unwrap().iter().filter(|c| c.starts_with("inbox") && c.ends_with(S)).count(), 2, "again {again}: one delivery beside the first");
        assert!(w.contains("Pilot asks you, as a colleague:\n  check the payment\n") && w.contains("  and the basket\n") == again && w.contains("This comes to you late") != again && !w.contains("Without Sova."), "again {again}: {w}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What a bot's chat costs is what its engine named and what was estimated where it named nothing, on any engine and across a change of it; turns with no price at all are said once. The day's limit counts the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_money_of_an_engine_that_names_no_price() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 5", [])?)).unwrap();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    let q = |app: &App| { let q = app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap(); (usd(q.cost), q.unpriced) };
    // (its tokens are the last request's alone: nothing is counted out of them)
    core.set(&c, |c| c.extra = json!({ "usage": { "cost_usd": 0.05, "cost_est_usd": 3.45, "input": 600_000, "output": 15_000, "turns": 2 } }));
    run(&app, &core, &mut now, 1).await;
    assert_eq!(q(&app), (3.5, false));
    core.set(&c, |c| c.extra["unpriced_turns"] = json!(1));
    run(&app, &core, &mut now, 1).await;
    assert_eq!(q(&app), (3.5, true));
    core.set(&c, |c| c.extra["usage"]["cost_est_usd"] = json!(7.45));
    core.end(&c, "answered", "go on\n@sova: check");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), q(&app).0, usd(room(&app).day_cost)), ((State::Limit, "day".to_string()), 7.5, 7.5));
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((usd(room(&app).day_more), state(&app, ROOM).0), (7.5, State::Open), "one press lets it go on");
    let _ = std::fs::remove_dir_all(dir);
}

/// The core does not reach Coder and calls every workspace "unknown": nothing stopped, the room waits. A workspace that was deleted asks nothing of the owner, and nobody goes on in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_nobody_sees_and_one_that_is_gone() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.unknown.store(true, SeqCst);
    run(&app, &core, &mut now, 30).await;
    assert_eq!((state(&app, ROOM).0, pushes(&app).len()), (State::Open, 0));
    core.unknown.store(false, SeqCst);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.log("off "), core.log("interrupt"), at_work(&app, &core, ROOM).len()), (0, 0, 2));
    core.lost_ws.store(true, SeqCst);
    run(&app, &core, &mut now, 14).await;
    assert!(turns(&app, ROOM).iter().all(|t| t.is == crate::roomrules::Is::Done) && queue(&app) == 0 && pushes(&app).is_empty() && crate::roomapi::cards(&app).is_empty());
    assert_eq!(page(&app, ROOM).await, ("quiet".to_string(), 0, vec![]));
    let q = app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().id;
    let e = match crate::roomapi::go_on(Of(app.clone()), Path(ROOM.to_string()), Ok(Json(json!({ "request": q })))).await { Err(e) => e.1, Ok(Json(v)) => panic!("{v}") };
    assert_eq!(e["why"], "workspace_gone");
    let _ = std::fs::remove_dir_all(dir);
    // … and while nobody sees it nobody's waiting is forgotten, and no place is given away: the ten minutes of one who waits for the owner run on
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "the three of you", &[P, S, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, L), "answered", "ok");
    run(&app, &core, &mut now, 1).await;
    now += 400_000;
    core.unknown.store(true, SeqCst);
    run(&app, &core, &mut now, 1).await;
    say(&app, ROOM, "r2", "and more", &[P], now).unwrap();
    run(&app, &core, &mut now, 18).await;
    let t = turns(&app, ROOM);
    assert!(t.iter().filter(|t| t.is != crate::roomrules::Is::Done).map(|t| (t.bot.as_str(), t.begun, t.waits_for.as_deref())).collect::<Vec<_>>() == [(P, true, None), (S, true, Some("owner")), (P, false, None)], "one is free, and not for him: {t:?}");
    core.unknown.store(false, SeqCst);
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "and this\n@lira: have a look");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((feed(&app, ROOM).pop().unwrap().data["for"].clone(), at_work(&app, &core, ROOM)), (json!("owner"), vec![S.to_string(), L.to_string()]), "{:?}", told(&app, ROOM));
    let _ = std::fs::remove_dir_all(dir);
    // … and one who has answered meanwhile is asked first how his turn ended: nothing is said of his engine, and his place is not given away
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "the three of you", &[P, S, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.unknown.store(true, SeqCst);
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, S), "answered", "ok");
    run(&app, &core, &mut now, 6).await;
    core.unknown.store(false, SeqCst);
    core.wrong(&format!("{S}/inbox?n="), Fault::DeafBefore);
    run(&app, &core, &mut now, 1).await;
    assert_eq!(page(&app, ROOM).await.2, ["P thinks", "S thinks", "L line"]);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), at_work(&app, &core, ROOM)), ("S: ok".to_string(), vec![P.to_string(), L.to_string()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// The workspace stops in the middle of the owner's own words: "Continue" gives them again as his words, with the line of the button. A late turn of before, for
/// which nobody waits, is not touched by the stop, and ends by itself afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_on_says_the_owners_words_again() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r0", "one", &[P, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, L), |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": "slot" }); });
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: two");
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, S), "answered", "two is ready");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "result");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r1", "Fix the double payment and roll it out", &[S], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!([S, L].map(|b| status(&core, &chat(&app, ROOM, b))), ["working", "idle"]);
    core.stopped.store(true, SeqCst); core.restart();
    crate::botwake::seen_for_tests(&app, WS, "stopped", now + 1);
    run(&app, &core, &mut now, 13).await;
    assert_eq!((state(&app, ROOM), page(&app, ROOM).await), ((State::Stopped, "workspace".to_string()), ("waiting".to_string(), 1, vec!["L thinks".to_string()])), "nothing is “being stopped” while it does not run");
    roomrun::go_on(&app, ROOM, now).unwrap();
    core.stopped.store(false, SeqCst);
    for c in core.chats.lock().unwrap().values_mut() { c.extra = json!({}); }
    run(&app, &core, &mut now, 6).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("\nThe owner pressed \"Continue\"") && w.ends_with(">>>\nThe owner writes in the room:\nFix the double payment and roll it out"), "{w}");
    assert_eq!(core.log("off "), 1, "hers alone");
    core.end(&chat(&app, ROOM, L), "answered", "one from me too");
    run(&app, &core, &mut now, 2).await;
    assert!(told(&app, ROOM).iter().any(|l| l == "L(late): one from me too") && !told(&app, ROOM).iter().any(|l| l.contains("[stopped]")), "{:?}", told(&app, ROOM));
    let _ = std::fs::remove_dir_all(dir);
}

/// The last word of a bot asks once more, with asks left: the room stands, and neither the card nor the notification speaks of a limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_last_word_that_asks_is_no_limit() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "fix it and check", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    // repair and check, twice; then his closing turn asks again
    for (b, t) in [(P, "fixing\n@sova: check"), (S, "not that\n@pilot: fix it"), (P, "more\n@sova: check"), (S, "not that\n@pilot: fix it"), (P, "that is all"), (S, "clean"), (P, "The result.\n@sova: and the last time")] { core.end(&chat(&app, ROOM, b), "answered", t); run(&app, &core, &mut now, 2).await; }
    let c = crate::roomapi::cards(&app).pop().unwrap();
    assert_eq!((state(&app, ROOM), c["why"].as_str(), c["hands"].as_u64(), c["left"][0]["text"].as_str()), ((State::Limit, "last".to_string()), Some("last"), Some(4), Some("and the last time")), "{:?}", told(&app, ROOM));
    let p = app.push.sent.lock().unwrap().iter().rfind(|p| p["room"] == ROOM).cloned().unwrap();
    assert_eq!((p["title"].as_str().unwrap(), p["body"].as_str().unwrap()), ("Release 1.4: a request is left after the summary", "Pilot → Sova. Press “Continue” or write your own"));
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [S]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The lead leaves two helpers at work and ends his turn, as Claude Code writes it on a live server: the room waits for his last word. What he says in between is
/// not shown, he keeps his place and thinks; a look between the end of a turn and the one the engine begins for the next report does not take the word before it
/// for the answer; whom he asked on the way he has asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helpers_left_at_work_hold_the_answer() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "check everything", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.helps(&c, 3, "Started three, waiting.\n@sova: look at the payment");
    assert_eq!(core.ledger.lock().unwrap().values().next().unwrap()["turn"], "answered", "for the adapter his turn is over");
    *core.no_journal.lock().unwrap() = Some((502, "agentd does not answer: timeout".into()));
    run(&app, &core, &mut now, 8).await;
    assert_eq!((told(&app, ROOM).len(), page(&app, ROOM).await.2), (1, vec!["P thinks".to_string()]), "whatever time they take: no “the engine does not start”");
    *core.no_journal.lock().unwrap() = None;
    let read = |core: &Core| core.hits.lock().unwrap().iter().filter(|h| h.contains("/events?")).count();
    let was = read(&core);
    run(&app, &core, &mut now, 12).await;
    assert_eq!((told(&app, ROOM).len(), page(&app, ROOM).await.2), (1, vec!["P thinks".to_string()]));
    assert!((1..=3).contains(&(read(&core) - was)), "hours of theirs are not read at every look: {}", read(&core) - was);
    // the first report; the record shows nothing of the turn for it yet
    core.reports(&c);
    run(&app, &core, &mut now, 1).await;
    core.speaks(&c);
    core.reports(&c);
    core.end(&c, "answered", "One has answered, waiting for the others.");
    // (the 20 ms: at rest by the record, no task, the last event is a `result`; the turn for the others is one `init`)
    { let all = core.chats.lock().unwrap(); let c = &all[&c]; assert!(c.status == "idle" && c.itself && c.journal.last().unwrap()["kind"] == "init"); }
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).len(), page(&app, ROOM).await.2), (1, vec!["P thinks".to_string()]));
    // (… and before it: nothing says that he goes on)
    core.reports(&c);
    core.late.store(true, SeqCst);
    core.end(&c, "answered", "Two are clean.");
    { let all = core.chats.lock().unwrap(); let c = &all[&c]; assert!(c.status == "idle" && c.tasks.is_empty() && c.runs.is_none() && c.journal.last().unwrap()["kind"] == "result"); }
    now -= 10_500;
    run(&app, &core, &mut now, 1).await;
    now -= 10_500;
    run(&app, &core, &mut now, 1).await;
    core.catches_up();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).len(), 1);
    core.end(&c, "answered", "All three: clean.\n@lira: write about it");
    // (he is believed after two seconds of calm, and the adapter is asked then, not at its next beat)
    for ms in [500, 3_000, 100] { now += ms - 11_000; run(&app, &core, &mut now, 1).await; }
    assert_eq!(told(&app, ROOM), ["me: check everything", "P: All three: clean. →S look at the payment →L write about it"]);
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((l.data["seq"].as_i64(), turns(&app, ROOM)[0].to_seq), (Some(1), Some(core.chats.lock().unwrap()[&c].seq())), "his message and the very last end are his");
    assert_eq!({ let mut v = at_work(&app, &core, ROOM); v.sort(); v }, [S, L]);
    for b in [S, L] { core.end(&chat(&app, ROOM, b), "answered", "ok"); }
    run(&app, &core, &mut now, 2).await;
    // nothing to add to a report: the answer is what he said before it
    core.helps(&c, 1, "The outcome: ready.");
    core.reports(&c);
    core.end(&c, "answered", "NO_REPLY");
    run(&app, &core, &mut now, 4).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), pushes(&app)), ("P: The outcome: ready.".to_string(), vec!["Release 1.4: the answer is ready".to_string()]), "one notification, and no late answer");
    let _ = std::fs::remove_dir_all(dir);
}

/// ■ while helpers are at work: they are stopped with him, "stopped by you" stands in the feed and not the half of an answer, nobody is called. A helper that goes
/// with its process leaves no answer either: whoever asked gets the word back, and the next turn is given the same lines.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn half_an_answer_is_none() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, S);
    core.helps(&c, 2, "Started two.\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    assert_eq!(page(&app, ROOM).await.2, ["S stopping"]);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM), state(&app, ROOM).0, core.chats.lock().unwrap()[&c].tasks.len()), (vec!["me: one".to_string(), "S[stopped]".into()], State::Over, 0));
    // the adapter goes while they are at work
    say(&app, ROOM, "r2", "check", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: payment");
    run(&app, &core, &mut now, 2).await;
    core.helps(&c, 1, "Started one.");
    run(&app, &core, &mut now, 2).await;
    core.restart();
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "S[no_answer unknown]");
    assert!(words(&app, &core, ROOM, P).contains("(Sova gave no answer)\nYou wait for nobody any more"));
    core.end(&chat(&app, ROOM, P), "answered", "Once more.\n@sova: payment");
    run(&app, &core, &mut now, 3).await;
    let w = words(&app, &core, ROOM, S);
    assert!(at_work(&app, &core, ROOM) == [S] && w.contains("] Pilot: Calling.\n") && w.contains("Pilot asks you, as a colleague:\n  payment\n"), "{w}");
    // a turn for a report that falls: the engine's words
    core.helps(&c, 1, "Started one.");
    core.reports(&c);
    core.end(&c, "error", "API Error: 529 overloaded");
    run(&app, &core, &mut now, 3).await;
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((l.data["why"].as_str(), l.data["words"].as_str()), (Some("provider"), Some("API Error: 529 overloaded")));
    // … cut off by the limit of the sign-in: she would go on when it is over. ■ ends it at once — the limit stands on her record as it did —, not at the next reading of what waits
    core.end(&chat(&app, ROOM, P), "answered", "And once more.\n@sova: payment");
    run(&app, &core, &mut now, 3).await;
    core.helps(&c, 1, "Started another one.");
    core.reports(&c);
    core.end(&c, "error", "429 limit reached");
    core.set(&c, |c| c.extra = json!({ "waits_for": "limit", "limit_until": now + 3 * 3_600_000 }));
    run(&app, &core, &mut now, 2).await;
    assert_eq!(page(&app, ROOM).await.2, ["S waits limit"]);
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    for _ in 0..2 { now -= 9_000; run(&app, &core, &mut now, 1).await; }
    assert_eq!((told(&app, ROOM).pop().unwrap(), core.chats.lock().unwrap()[&c].extra["waits_for"].clone()), ("S[stopped]".to_string(), json!("limit")));
    core.set(&c, |c| c.extra = json!({}));
    run(&app, &core, &mut now, 1).await;
    // what he had said to the end before the press is his answer, whatever else of his is stopped by it
    core.end(&chat(&app, ROOM, P), "answered", "Enough.");
    say(&app, ROOM, "r3", "assemble", &[S], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    core.leaves(&c, "The build is on.");
    core.reports(&c);
    core.end(&c, "answered", "Assembled.");
    core.alone(&c);
    core.helps(&c, 1, "Looking at the journal as well.");
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).iter().rev().take(2).rev().cloned().collect::<Vec<_>>(), ["S: Assembled.", "S(late): Looking at the journal as well."]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A command left running holds nobody: the answer is posted, and what he says when it is over comes late. A turn nobody numbered that leaves helpers at work is one late answer, not one for every report.
/// A message written into a turn the engine has begun by itself has an answer of its own, and that turn its own word — also when the process goes before the message is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_he_says_by_himself_is_one_late_answer() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "assemble", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.leaves(&c, "The build is on.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), ("P: The build is on.".to_string(), State::Over));
    core.reports(&c);
    core.end(&c, "answered", "Assembled.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM)[2..], ["P(late): Assembled."]);
    // (what he writes down for himself before a compaction is no word of his to the room)
    core.set(&c, |c| core.told(c, "context_near_full"));
    core.end(&c, "answered", "Wrote down two decisions.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).len(), room(&app).member(P).unwrap().seen_seq as i64), (3, core.chats.lock().unwrap()[&c].seq()));
    core.alone(&c);
    core.helps(&c, 2, "The worker is back, checking.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).len(), page(&app, ROOM).await.2), (3, vec!["P apart".to_string()]));
    // (both are done, the second one while the turn for the first ran: a look right behind the end of that turn)
    for _ in 0..2 { core.reports(&c); }
    macro_rules! between { ($text:expr) => {{ core.late.store(true, SeqCst); core.end(&c, "answered", $text); now -= 10_500; run(&app, &core, &mut now, 1).await; core.catches_up(); }} }
    between!("Half of it.");
    assert_eq!(told(&app, ROOM).len(), 3);
    core.end(&c, "answered", "Checked.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM)[3..], ["P(late): Checked."]);
    for gone in [false, true] {
        core.end(&c, "answered", "NO_REPLY");
        say(&app, ROOM, if gone { "r3" } else { "r2" }, "what time is it", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.leaves(&c, "Waiting for the tests.");
        run(&app, &core, &mut now, 3).await;
        core.reports(&c);
        // (as an adapter would that did not keep it back)
        core.into.store(true, SeqCst);
        say(&app, ROOM, if gone { "r5" } else { "r4" }, "and the minutes", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        assert!(core.chats.lock().unwrap()[&c].line.len() == 1, "written into it");
        between!("The tests are green.");
        assert_eq!((core.ledger.lock().unwrap().values().last().unwrap()["turn"].as_str(), told(&app, ROOM).pop().unwrap()), (Some("answered"), "me: and the minutes".to_string()), "the adapter takes that end for his");
        run(&app, &core, &mut now, 3).await;
        if gone { core.restart(); } else { core.end(&c, "answered", "Forty."); }
        run(&app, &core, &mut now, 3).await;
        let t = told(&app, ROOM);
        assert_eq!(t[t.len() - 2..], ["P(late): The tests are green.", if gone { "P[no_answer unknown]" } else { "P: Forty." }]);
        assert_eq!(crate::roomrun::held(&app), 0, "nobody is asked of what is over");
    }
    // a message comes while he goes on with what a helper of a matter of his own has brought: that matter is one word still
    core.end(&c, "answered", "NO_REPLY");
    core.alone(&c);
    core.helps(&c, 1, "The second worker is back, checking.");
    run(&app, &core, &mut now, 2).await;
    core.reports(&c);
    let had = told(&app, ROOM).len();
    say(&app, ROOM, "r5b", "what time is it", &[], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).len(), core.chats.lock().unwrap()[&c].line.len()), (had + 1, 1));
    core.end(&c, "answered", "And he is clean.");
    core.end(&c, "answered", "Noon.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM)[had..], ["me: what time is it", "P(late): And he is clean.", "P: Noon."]);
    // ■ before the engine has begun a turn for his message, and it never does: "stopped by you", not the word on something else
    say(&app, ROOM, "r6", "assemble more", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.leaves(&c, "Assembling.");
    run(&app, &core, &mut now, 3).await;
    core.reports(&c);
    say(&app, ROOM, "r7", "and how long to wait", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.late.store(true, SeqCst);
    core.end(&c, "answered", "Assembled again.");
    core.set(&c, |c| c.line.clear());
    core.catches_up();
    roomrun::stop(&app, ROOM, Some(P), now).unwrap();
    run(&app, &core, &mut now, 4).await;
    let t = told(&app, ROOM);
    assert_eq!(t[t.len() - 2..], ["P(late): Assembled again.", "P[stopped]"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Nothing is concluded from what could not be asked: an answer that broke off on its way — of the states, of the journal, of the health, of a stop —, a 404 of the core's own, a store that does not read, a
/// list of the bots that does not. A chat deleted before its answer was read says so; a journal that does not read for ten minutes gives the answer by its beginning, which the adapter keeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_could_not_be_asked_is_no_answer() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    core.wrong("/agentd", Fault::Torn);
    run(&app, &core, &mut now, 8).await;
    let c = chat(&app, ROOM, P);
    // (his record lies open again, its words gone with the word that they were taken: he is given nothing empty, the adapter is asked for the number)
    app.store.tx(|c| Ok(c.execute("UPDATE bot_inbox SET state = 'waiting', why = NULL, body = 'null', ends = 0, next_at = 0", [])?)).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!((core.log("inbox "), page(&app, ROOM).await.2), (1, vec!["P thinks".to_string()]));
    core.end(&c, "answered", "Just one.\n@sova: and you");
    core.wrong("inbox?n=", Fault::Torn);
    run(&app, &core, &mut now, 1).await;
    core.wrong("/events", Fault::Torn);
    run(&app, &core, &mut now, 1).await;
    assert_eq!(told(&app, ROOM).len(), 1);
    // (the names of the bots do not read: whom he asks would be lost)
    let bots = app.store.get_kv("bots").unwrap().unwrap();
    app.store.put_kv("bots", &json!("damaged")).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(told(&app, ROOM).len(), 1);
    // (… nor is anybody shown as deleted)
    assert_eq!(crate::roomapi::get(Of(app.clone()), Path(ROOM.to_string()), Query(Default::default())).await.err().map(|e| (e.0.as_u16(), e.1["why"].clone())), Some((500, json!("store"))));
    app.store.put_kv("bots", &bots).unwrap();
    // (nor do the records of the inbox: a turn whose record is not read is not one that has lost it)
    let tries = |v: &str| app.store.tx(|c| Ok(c.execute(&format!("UPDATE bot_inbox SET tries = {v}"), [])?)).unwrap();
    tries("'x'");
    roomrun::pass(&app, WS, now);
    tries("0");
    assert_eq!(told(&app, ROOM).len(), 1);
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Just one. →S and you");
    // a stop: only the word that nothing runs is one
    let s = chat(&app, ROOM, S);
    let w = core.worker(S, &s);
    core.end(&s, "answered", "Handed over to a worker.");
    run(&app, &core, &mut now, 2).await;
    core.end(&c, "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    for f in [Fault::Torn, Fault::Sick] {
        core.deaf.store(1, SeqCst);
        core.wrong("/interrupt", f);
        roomrun::stop(&app, ROOM, Some(S), now).unwrap();
        run(&app, &core, &mut now, 1).await;
        assert!(room(&app).member(S).unwrap().stop_at.is_some() && status(&core, &w) == "working", "{f:?}");
    }
    run(&app, &core, &mut now, 4).await;
    assert!(room(&app).member(S).unwrap().stop_at.is_none() && status(&core, &w) == "exited");
    // a late answer behind a torn page is read with the next one
    core.end(&c, "answered", "Later.");
    core.wrong("/events", Fault::Torn);
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P(late): Later.");
    // the journal does not read, for one reason and for another
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&c, "answered", "An answer that cannot be read.");
    for (code, w) in [(500, "incus GET /1.0/instances: client error (Connect)"), (502, "agentd: the answer is over the limit of 16 MiB")] {
        *core.no_journal.lock().unwrap() = Some((code, w.into()));
        run(&app, &core, &mut now, 2).await;
        now += roomrun::WAIT_MS;
        assert_eq!(told(&app, ROOM).len(), 8, "{w}: {:?}", told(&app, ROOM));
        run(&app, &core, &mut now, 1).await;
    }
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: An answer that cannot be read.…");
    *core.no_journal.lock().unwrap() = None;
    // (it reads, and the end of the turn is not in it)
    say(&app, ROOM, "r2b", "and more", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&c, "answered", "An answer that is not in the journal.");
    core.set(&c, |c| c.journal.clear());
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "me: and more");
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 1).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: An answer that is not in the journal.…");
    say(&app, ROOM, "r3", "three", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&c, "answered", "Nobody will read it.");
    core.chats.lock().unwrap().remove(&c);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), ("P[no_answer closed]".to_string(), State::Over));
    // the word that the message was taken is lost again and again, and he has long answered it: the workspace is silent, his engine does start
    say(&app, ROOM, "r4", "four", &[], now).unwrap();
    core.lost.store(3, SeqCst);
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "The fourth.");
    run(&app, &core, &mut now, 6).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), page(&app, ROOM).await.2), ("me: four".to_string(), vec!["P waits silent".to_string()]));
    now += 120_000;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), ("P: The fourth.".to_string(), State::Over));
    let _ = std::fs::remove_dir_all(dir);
}

/// One chat is made for a bot, whatever becomes of the answer: the one that was made and is in no record is found and taken. A refusal is told at once and in its own words; the core's own error is
/// tried three times, and a core or a workspace that does not answer is waited for — nobody's ten minutes run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_is_made_once_or_refused() {
    for f in [Fault::DeafAfter, Fault::Torn] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        core.wrong("POST /api/projects/orbit-api/sessions", f);
        say(&app, ROOM, "r1", "one", &[], now).unwrap();
        run(&app, &core, &mut now, 4).await;
        assert_eq!((core.log("open "), at_work(&app, &core, ROOM), core.chats.lock().unwrap().len()), (1, vec![P.to_string()], 1), "{f:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
    for (code, w, tries, says) in [(404, "account anthropic-1 not found", 2, "account anthropic-1 not found"), (500, "agentd: 500 — codex: No such file", 2, "codex: No such file"), (500, "incus exec: websocket: close 1006", 3, "The workspace does not answer"), (500, "account a1 is a DeepSeek key: it fits only chats of DeepSeek Harness", 3, "account a1 is a DeepSeek key: it fits only chats of DeepSeek Harness")] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        *core.no_chat.lock().unwrap() = Some((code, w.into()));
        say(&app, ROOM, "r1", "one", &[], now).unwrap();
        run(&app, &core, &mut now, 6).await;
        let l = feed(&app, ROOM).pop().unwrap();
        assert_eq!((l.data["code"].as_str(), l.data["why"].as_str(), l.data["words"].as_str(), state(&app, ROOM).0), (Some("no_answer"), Some("refused"), Some(says), State::Over));
        assert_eq!(core.hits.lock().unwrap().iter().filter(|h| h.starts_with("POST") && h.ends_with("/sessions")).count(), tries, "{w}");
        let _ = std::fs::remove_dir_all(dir);
    }
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    *core.no_chat.lock().unwrap() = Some((502, "agentd does not answer: timeout".into()));
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(page(&app, ROOM).await.2, ["P waits silent"]);
    now += 2 * roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    *core.no_chat.lock().unwrap() = None;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).len(), at_work(&app, &core, ROOM), pushes(&app).len()), (1, vec![P.to_string()], 0));
    // a chat nobody has come for in ten minutes goes; one a bot comes for in that moment is his, whoever looked first
    let left = |core: &Core, id: &str| core.chats.lock().unwrap().insert(id.into(), Chat { made: json!({ "title": "Release 1.4 · Lira", "origin": "room", "bot": { "id": L, "kind": "chat" } }), status: "idle".into(), extra: json!({}), ..Default::default() });
    left(&core, "5e550091-0000-4000-8000-000000000000");
    core.show(&app);
    assert!(app.hub.room_claim(WS, "5e550091-0000-4000-8000-000000000000", ROOM) && !app.hub.room_claim(WS, "5e550091-0000-4000-8000-000000000000", "gone"));
    left(&core, "5e550092-0000-4000-8000-000000000000");
    run(&app, &core, &mut now, 4).await;
    assert_eq!([status(&core, "5e550091-0000-4000-8000-000000000000"), status(&core, "5e550092-0000-4000-8000-000000000000")], ["idle", "gone"]);
    // … and one that stands in the record of its bot alone stays, also while no bot reads
    let mut all = app.store.get_kv("bots").unwrap().unwrap();
    all[2]["threads"] = json!([{ "session": "5e550093-0000-4000-8000-000000000000", "kind": "room", "room": "rm_fedcba987654" }]);
    app.store.put_kv("bots", &json!("damaged")).unwrap();
    left(&core, "5e550093-0000-4000-8000-000000000000");
    run(&app, &core, &mut now, 4).await;
    app.store.put_kv("bots", &all).unwrap();
    run(&app, &core, &mut now, 4).await;
    assert_eq!(status(&core, "5e550093-0000-4000-8000-000000000000"), "idle");
    let _ = std::fs::remove_dir_all(dir);
}

/// Six bots on one sign-in, all asked at once: two think, meet its limit and give their places back, the next two meet it too, and so on. When it is over the adapter lets all of them go at the same
/// moment: six think for a while, which nobody here can help. The room gives no place before fewer than two do, everybody answers once, the room says one thing to the phone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn six_bots_on_one_sign_in_go_on_at_once() {
    let (app, core, dir) = rig().await;
    let ids: Vec<String> = [P, S, L].into_iter().map(str::to_string).chain((0..3).map(|k| format!("d{k}b2c3d4e5f6"))).collect();
    let bots: Vec<Value> = ids.iter().enumerate().map(|(k, id)| json!({ "id": id, "workspace": WS, "name": format!("Bot {k}"), "slug": format!("bot{k}"), "role": "", "chat_session": Value::Null, "avatar": "face:pilot:blue" })).collect();
    app.store.put_kv("bots", &json!(bots)).unwrap();
    make(&app, "rm_six", &ids.iter().map(String::as_str).collect::<Vec<_>>());
    make(&app, "rm_seventh", &[L, P]);
    let mut now = chrono::Utc::now().timestamp_millis();
    let until = now + 3 * 3_600_000;
    let m = Message { rid: "r1".into(), text: "everybody here".into(), all: true, shown: ids.clone(), ..Default::default() };
    roomrun::say(&app, "rm_six", &m, now).unwrap();
    // (each meets the limit in his own turn: his chat says so only then)
    for _ in 0..3 {
        run(&app, &core, &mut now, 2).await;
        assert!(at_work(&app, &core, "rm_six").len() <= 6);
        for b in &ids { let id = chat(&app, "rm_six", b); if !id.is_empty() { core.set(&id, |c| if c.turn.is_some() && c.status == "working" { c.status = "idle".into(); c.extra = json!({ "waits_for": "limit", "limit_until": until }); }); } }
    }
    run(&app, &core, &mut now, 2).await;
    let all = page(&app, "rm_six").await;
    assert!(all.0 == "working" && all.2.len() == 6 && all.2.iter().all(|t| t.ends_with("waits limit")), "{all:?}");
    assert_eq!(core.log("inbox "), 6, "each was given it once");
    // the others cannot go on either: one word of it to the phone, with the time
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    assert_eq!(pushes(&app), ["Release 1.4: waiting for one of the bots"]);
    // the limit is over: the adapter lets everybody go
    now = until + 1;
    core.clock.store((now / 1000) as usize, SeqCst);
    for b in &ids { core.set(&chat(&app, "rm_six", b), |c| { c.status = "working".into(); c.extra = json!({}); }); }
    run(&app, &core, &mut now, 1).await;
    say(&app, "rm_seventh", "q1", "and here?", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, "rm_six").await.2.iter().filter(|t| t.ends_with("thinks")).count(), at_work(&app, &core, "rm_seventh").len(), page(&app, "rm_seventh").await.2), (6, 0, vec!["L line".to_string()]));
    for (k, b) in ids.iter().enumerate() {
        core.end(&chat(&app, "rm_six", b), "answered", &format!("answer {k}"));
        run(&app, &core, &mut now, 2).await;
        assert_eq!(at_work(&app, &core, "rm_seventh").len(), (k >= 4) as usize, "with {} at work", 5 - k);
    }
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, "rm_six").len(), state(&app, "rm_six").0, pushes(&app)), (7, State::Over, vec!["Release 1.4: waiting for one of the bots".to_string(), "Release 1.4: the answer is ready".into()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// The pictures of a turn: the newest first, as much as the adapter takes. One that does not fit is named by its number, the smaller ones behind it go; the turn goes in any case, and what the bot was not
/// shown he is not shown later either — the owner sends it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_too_large_for_a_turn() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let files = roomrun::files_dir(&app, ROOM);
    std::fs::create_dir_all(&files).unwrap();
    // (as the route keeps them: eight megabytes of base64 a message, six of the file)
    let picture = |name: &str, bytes: usize| { std::fs::write(files.join(name), vec![7u8; bytes]).unwrap(); json!({ "file": name, "mime": "image/png" }) };
    let send = |rid: &str, text: &str, files: Vec<Value>, now: i64| roomrun::say(&app, ROOM, &Message { rid: rid.into(), text: text.into(), files, shown: vec![P.into()], ..Default::default() }, now).unwrap();
    send("r1", "here is the screen", vec![picture("r1-0.png", 5_600_000)], now);
    send("r2", "and two more", vec![picture("r2-0.png", 200_000), picture("r2-1.png", 300_000)], now);
    run(&app, &core, &mut now, 1).await;
    let given = |core: &Core| core.bodies.lock().unwrap().values().last().unwrap()["content"].as_array().unwrap().clone();
    let g = given(&core);
    assert_eq!((g.len(), g[1..].iter().map(|b| b["source"]["data"].as_str().unwrap().len()).collect::<Vec<_>>()), (3, vec![266_668, 400_000]));
    assert!(g[0]["text"].as_str().unwrap().contains("\n1 of the owner's pictures did not fit and are not shown.\n") && serde_json::to_string(&g).unwrap().len() < crate::botinbox::CONTENT_MAX, "{}", g[0]["text"]);
    core.end(&chat(&app, ROOM, P), "answered", "I see two.");
    run(&app, &core, &mut now, 2).await;
    // alone it is too large all the same: he hears of it, and answers
    send("r3", "", vec![picture("r3-0.png", 5_600_000)], now);
    run(&app, &core, &mut now, 1).await;
    let g = given(&core);
    assert!(g.len() == 1 && g[0]["text"].as_str().unwrap().contains("\n1 of the owner's pictures did not fit"), "{g:?}");
    core.end(&chat(&app, ROOM, P), "answered", "I do not see it.");
    run(&app, &core, &mut now, 2).await;
    // … and one whose file is gone is no reason to hold the turn; twenty small ones: eighteen
    send("r4", "many", (0..19).map(|k| picture(&format!("r4-{k}.png"), 1_000)).collect(), now);
    std::fs::remove_file(files.join("r4-3.png")).unwrap();
    run(&app, &core, &mut now, 1).await;
    let g = given(&core);
    assert!(g.len() == 19 && g[0]["text"].as_str().unwrap().contains("\n1 of the owner's pictures"), "{} {}", g.len(), g[0]["text"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A room that answers every few seconds takes the slots of its workspace and no more: five notifications at once, then the summary of the workspace; a card that waits for the owner has slots of its own,
/// and a chat of another workspace is told as ever. What is folded names the workspace, a room's own word never does: a press would open a chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_room_has_the_push_budget_of_its_workspace() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    for k in 0..7 {
        say(&app, ROOM, &format!("r{k}"), "well", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", &format!("answer {k}"));
        run(&app, &core, &mut now, 2).await;
    }
    let sent = |app: &App| app.push.sent.lock().unwrap().clone();
    assert_eq!((pushes(&app).len(), sent(&app).len()), (5, 5), "seven answers within a moment of the clock");
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 0.01", [])?)).unwrap();
    say(&app, ROOM, "r7", "more", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(pushes(&app).last().unwrap(), "Release 1.4: the daily limit", "it waits for him: a slot of its own");
    let p = |kind: &str, ws: &str| json!({ "kind": kind, "title": "t", "project": ws, "id": "x" });
    let mut projects = app.hub.snapshot()["projects"].as_array().unwrap().clone();
    projects.push(json!({ "name": "fern-shop", "status": "running", "sessions": [] }));
    let go = crate::push::admitted_for_tests(&app, &projects, vec![p("done", WS), p("done", "fern-shop"), p("permission", WS)]);
    assert_eq!(go.iter().map(|p| (p["kind"].as_str().unwrap(), p["project"].as_str().unwrap())).collect::<Vec<_>>(), [("done", "fern-shop"), ("permission", WS)]);
    let f = crate::push::folded_for_tests(&app, WS).unwrap();
    assert_eq!((f["title"].as_str(), f["project"].as_str(), f["url"].as_str()), (Some("orbit-api: 3 more events"), Some(WS), Some("/agents/?section=inbox")));
    assert!(sent(&app).iter().filter(|p| p.get("room").is_some()).all(|p| p.get("project").is_none() && p.get("id").is_none()));
    let _ = std::fs::remove_dir_all(dir);
}
