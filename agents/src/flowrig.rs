//! A core made up for the tests of the workflows, and the tests over it. Every chat has a state, a journal, a queue and a bill of its own; it answers in the words
//! and the numbers of the real core and adapter (cloudd api.rs `respond`, agentd session.rs), and is no kinder than they are: an adapter that goes writes nothing
//! of it and comes back late, or never; an engine may not start, or never say so; a sub-agent's report comes in a turn the record does not show at first; a message
//! written into a turn that runs is in the journal at once and gets a turn of its own; a stop is asked for, and carried out later. A request can be lost, answered
//! by nobody or by half, refused by the core itself, or be the last one the service ever makes.
use crate::App;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// The same core under the whole service, for a browser.
pub(crate) mod live;
/// The circles, by scenes.
pub(crate) mod round;
/// A bot as a step.
pub(crate) mod bot;
/// The starts nobody presses: an event, a web address.
pub(crate) mod start;
/// What was there before the rounds, the bots as steps and the starts by an event.
pub(crate) mod before;

#[derive(Default)]
pub(crate) struct Chat { pub body: Value, pub status: String, pub alive: bool, pub turns: u64, pub cost: f64, pub pending: Vec<Value>, pub events: Vec<Value>, pub prompts: Vec<String>, pub queued: Vec<Value>, pub tasks: Vec<Value>, pub made: i64, /// when something was written in its journal last
    pub moved: i64, pub limit: bool, pub tui: bool, /// the owner's "Stop" holds the queue
    pub held: bool, /// … and so does the usage limit that has cut its turn, until then (s; agentd botlimit.rs `queue_until`)
    pub resets: i64, /// a turn the engine has begun by itself, and the record does not show yet
    pub itself: bool, /// a stop came while it had no process: an adapter that comes to it later does not know of it
    pub early: bool, /// the reports this turn has heard; one of them came while it was at work, and lies in line for a turn of its own
    pub heard: usize, pub lying: bool, /// its turn has ended, and what the engine writes behind that is on its way
    pub due: bool, /// what was written into the turn that runs: the journal has it, and each begins a turn of its own behind this one
    pub handed: Vec<String>, /// a stop was sent: so many looks until the process is gone
    pub dying: usize, /// how many messages the adapter has given up
    pub dropped: usize }
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fault { /// the service dies before the core does it, after it
    KillBefore, KillAfter, /// the core says nobody answered: not done, done
    DeafBefore, DeafAfter, /// the core has an error of its own before it asks anybody: not done
    Sick, /// done, and the answer breaks off on its way: it comes as nothing, and as a good one
    Torn }
const FAULTS: [Fault; 6] = [Fault::KillBefore, Fault::KillAfter, Fault::DeafBefore, Fault::DeafAfter, Fault::Sick, Fault::Torn];
/// Whether request `k` meets fault `i` of the six in the scenes of the rounds, the bots and the starts: by itself one, another at the next request — the older
/// tests that run beside them go by the clock —; with PLAY every one.
fn meets(k: usize, i: usize) -> bool { (k + i) % 6 == 0 || std::env::var("PLAY").is_ok() }
#[derive(Default)]
pub(crate) struct Core {
    pub chats: Mutex<BTreeMap<String, Chat>>, pub down: AtomicBool, pub budgets: Mutex<Value>, pub hits: Mutex<Vec<String>>, pub fault: Mutex<Option<(usize, Fault)>>, pub killed: tokio::sync::Notify, pub clock: AtomicI64, pub count: AtomicUsize,
    /// a new chat takes its first message into the queue until `up`
    pub slow: AtomicBool,
    /// the workspace answers nothing: 502 for everything of it
    pub mute: AtomicBool,
    /// the engine does not start: its shell is gone at once, and what was said to it lies in the queue
    pub broken: AtomicBool,
    /// every answer about the workspace takes so long, ms
    pub hangs: AtomicUsize,
    /// the engines of the workspace and the accounts, as the core lists them; null — it has no such route
    pub engines: Mutex<Value>, pub accounts: Mutex<Value>,
    /// what happens in the world while the k-th request is on its way back
    pub meanwhile: Mutex<Option<(usize, Box<dyn FnOnce() + Send>)>>,
    /// the journals do not read
    pub unread: AtomicBool,
    /// a request about them waits so long, ms
    pub slow_lists: AtomicUsize,
    /// what the engine writes behind the end of a turn comes only at `catches_up`: a look may fall in between
    pub late: AtomicBool,
    /// Incus does not answer the core: every request about the workspace gets the core's own 500
    pub sick: AtomicBool,
    /// the engine refuses its start as Codex does without a sign-in: the record says `error`, the journal why, and no `exit` is ever written
    pub refuses: AtomicBool,
    /// a process that is stopped goes after so many looks at its chat (SIGTERM, and SIGKILL five seconds later: the answer comes before that)
    pub lingers: AtomicUsize,
    /// the next message of a queue is given up: the engine has refused it three times
    pub drops: AtomicBool,
    /// the journals have always another full page
    pub endless: AtomicBool,
    /// how many chats were made while the process of another one, asked to go, was still there
    pub beside: AtomicUsize,
    /// a list of the chats has come torn: a chat nobody has heard of was not found in it
    pub unlisted: AtomicBool,
    pub ground: Mutex<Ground>,
    /// the core's store of secrets, by scope and name
    pub secrets: Mutex<HashMap<String, String>>,
}
/// What lies in the workspace, and the feed of the core.
#[derive(Default)]
pub(crate) struct Ground { /// the folder of the repository, from the home; the branch that is checked out there; the branches with their commits, the oldest first: number, author, subject, moment
    pub repo: Option<String>, pub head: String, pub branches: BTreeMap<String, Vec<(String, String, String, i64)>>, /// the folders, from the home, with the size and the moment of their files
    pub folders: BTreeMap<String, BTreeMap<String, (i64, i64)>>, /// the folders do not read: the adapter's refusal
    pub no_list: Option<(u16, String)>, pub feed: Vec<Value>, made: usize, /// so many letters of a commit's number git shows, when it is more than seven
    pub short: usize }
impl Ground {
    /// A commit on a branch; its short number.
    pub fn commit(&mut self, branch: &str, author: &str, subject: &str, at: i64) -> String { self.made += 1; let id = format!("{:07x}{}", 0xa1b0000 + self.made, "0".repeat(33)); let short = id[..7].to_string(); self.branches.entry(branch.into()).or_default().push((id, author.into(), subject.into(), at)); short }
    pub fn file(&mut self, folder: &str, name: &str, size: i64, at: i64) { self.folders.entry(folder.into()).or_default().insert(name.into(), (size, at)); }
    pub fn event(&mut self, at: i64, kind: &str, subject: &str, message: &str) { self.feed.push(json!({ "at": chrono::DateTime::from_timestamp(at, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "kind": kind, "subject": subject, "message": message })); }
    /// (agentd fs.rs `git_branches`, `git_log`)
    fn git(&self, op: &str, cwd: &str, n: usize) -> Reply {
        if self.repo.as_deref() != Some(cwd) { return no(400, "agentd: 400 — git branch: fatal: not a git repository (or any of the parent directories): .git") }
        if op == "log" { return (StatusCode::OK, Json(json!({ "entries": self.branches.get(&self.head).into_iter().flatten().rev().take(n.clamp(1, 200)).map(|c| json!({ "hash": c.0, "short": c.0[..7], "author": c.1, "ts": c.3, "subject": c.2 })).collect::<Vec<_>>() }))) }
        let all: Vec<Value> = self.branches.iter().filter_map(|(b, l)| { let c = l.last()?; Some(json!({ "name": b, "upstream": null, "current": *b == self.head, "short": c.0[..self.short.max(7)], "ts": c.3, "subject": c.2 })) }).collect();
        (StatusCode::OK, Json(json!({ "head": if all.iter().any(|b| b["current"] == true) { self.head.as_str() } else { "" }, "branches": all, "remotes": ["origin"] })))
    }
    /// (agentd fs.rs `list`)
    fn list(&self, path: &str) -> Reply {
        if let Some((code, why)) = &self.no_list { return no(*code, why) }
        let Some(l) = self.folders.get(path) else { return no(404, "agentd: 404 — not found") };
        let e = |n: &str, kind: &str, size: i64, at: i64| json!({ "name": n, "kind": kind, "link": false, "size": size, "mtime": at, "mode": 420 });
        (StatusCode::OK, Json(json!({ "path": path, "home": "/home/coder", "entries": std::iter::once(e("old.csv", "dir", 0, 1)).chain(l.iter().map(|(n, f)| e(n, "file", f.0, f.1))).collect::<Vec<_>>() })))
    }
}
/// A path of the workspace from the home, as the adapter reads it.
fn from_home(p: &str) -> String { p.strip_prefix(crate::steprun::HOME).unwrap_or(p).trim_matches('/').to_string() }
impl Chat { /// Its process is gone, and with it all that was at work in it.
    fn quiet(&mut self) { (self.itself, self.heard, self.lying, self.due, self.dying) = (false, 0, false, false, 0); self.pending.clear(); self.tasks.clear(); self.handed.clear(); }
    fn is(&self, engine: &str) -> bool { self.body["agent"] == engine } }
impl Core {
    pub fn with<T>(&self, id: &str, f: impl FnOnce(&mut Chat) -> T) -> T { f(self.chats.lock().unwrap().get_mut(id).expect("no such chat")) }
    pub fn ids(&self, st: &str) -> Vec<String> { self.chats.lock().unwrap().iter().filter(|(_, c)| c.status == st).map(|(i, _)| i.clone()).collect() }
    pub fn event(&self, id: &str, mut e: Value) -> u64 { self.with(id, |c| { let n = c.events.len() as u64 + 1; e["seq"] = json!(n); e["ts"] = json!(self.clock.load(Ordering::Relaxed) * 1000); c.events.push(e); c.moved = self.clock.load(Ordering::Relaxed); n }) }
    fn exit(&self, id: &str, code: Value) { self.event(id, json!({ "kind": "exit", "code": code })); self.with(id, |c| { c.alive = false; c.status = "exited".into(); c.quiet(); }); }
    /// The process of the chat is started (`resume` or a new one): the engine comes up at once, or when `up` says so — or not at all.
    fn start(&self, id: &str) {
        self.event(id, json!({ "kind": "spawn", "cmd": ["claude"] }));
        self.with(id, |c| { c.alive = true; c.early = false; c.status = "starting".into(); });
        if self.broken.load(Ordering::Relaxed) { return }
        if !self.slow.load(Ordering::Relaxed) { self.up(id); }
    }
    /// The process ends by itself: the adapter writes it down, what lies in the queue stays there.
    pub fn gone(&self, id: &str) { self.exit(id, json!(1)); }
    /// The processes that were asked to go are gone.
    pub fn die(&self) { let all: Vec<String> = self.chats.lock().unwrap().iter().filter(|(_, c)| c.alive && c.dying > 0).map(|(i, _)| i.clone()).collect(); for id in all { self.exit(&id, Value::Null); } }
    /// A turn begins: the engine says so at once (`init`; Codex writes one for its thread alone); the record shows it — by itself only from its first whole answer on.
    fn begins(&self, id: &str, shown: bool) { if !self.with(id, |c| c.is("codex")) { self.event(id, json!({ "kind": "init", "session_id": id })); } self.with(id, |c| if shown { c.status = "working".into() } else { c.itself = true }); }
    /// What somebody has written in the chat (agentd session.rs `prompt_now`): into a turn that runs — in the journal at once, and a turn of its own begins behind that one; while the engine starts it lies in the queue
    /// (Antigravity takes nothing before its result either).
    fn written(&self, id: &str, text: &str, qid: &str) -> Value {
        let content = json!([{ "type": "text", "text": text }]); let (idle, later) = self.with(id, |c| { c.prompts.push(text.into()); (c.status == "idle" && !c.itself && !c.due, c.status == "starting" || c.status != "idle" && c.is("antigravity")) });
        if later { let q = json!({ "id": qid, "content": content }); self.with(id, |c| c.queued.push(q.clone())); return json!({ "queued": q }) }
        let seq = self.event(id, json!({ "kind": "user", "content": content })); self.with(id, |c| { c.held = false; c.handed.push(text.into()); }); if idle { self.drain(id); }
        json!({ "kind": "user", "seq": seq })
    }
    /// A command of the CLI's, `/cost` or `/compact`: its card, and a `result` that is no end of a turn.
    fn card(&self, id: &str, command: &str) {
        self.event(id, json!({ "kind": "init", "session_id": id })); let says = if command == "/cost" { "Total cost: $0.25" } else { "" };
        if !says.is_empty() { self.event(id, json!({ "kind": "assistant", "local": true, "model": "<synthetic>", "content": [{ "type": "text", "text": says }] })); }
        self.event(id, json!({ "kind": "result", "is_error": false, "subtype": "success", "num_turns": 0, "text": says }));
    }
    /// The adapter gives the first message of the queue up, and says so.
    fn gives_up(&self, id: &str) { let q = self.with(id, |c| { c.dropped += 1; c.queued.remove(0) }); self.event(id, json!({ "kind": "unqueued", "id": q["id"] })); self.event(id, json!({ "kind": "system", "subtype": "agent_note", "data": { "message": "the message did not reach the engine and was taken off the queue: the engine did not take it 3 times in a row (the last time — turn/start: busy)", "id": q["id"], "text": q["content"][0]["text"] } })); }
    /// The owner edits the last message of the run in its chat: the journal is cut there, and what he sends keeps our last line (agentd session.rs `edit`).
    pub fn edits(&self, id: &str, text: &str) {
        if self.with(id, |c| c.alive) { self.exit(id, Value::Null); } let mark = self.with(id, |c| { let k = c.events.iter().rposition(|e| e["kind"] == "user" && e["content"].to_string().contains("(run ")).expect("no message of the run"); let t = c.events[k]["content"][0]["text"].as_str().unwrap().lines().next_back().unwrap().to_string(); c.events.truncate(k); t });
        let n = self.with(id, |c| c.events.len()); self.event(id, json!({ "kind": "history_truncated", "at": n })); self.start(id); if self.with(id, |c| c.alive) { self.written(id, &format!("{text}\n{mark}"), "e1"); }
    }
    /// The answer of an agent on Codex that has a helper at work: its turn is over, and what the helper does comes behind it without a word whose it is.
    pub fn leaves(&self, id: &str, text: &str) { self.answer(id, text); let call = format!("he-{}", self.with(id, |c| c.events.len())); self.event(id, json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": call, "name": "Bash", "input": { "command": "make release" } }] })); }
    pub fn helper_done(&self, id: &str, says: &str) { let call = self.with(id, |c| c.events.iter().rev().find_map(|e| e["content"][0]["id"].as_str().filter(|i| i.starts_with("he-")).map(str::to_string)).expect("no helper")); self.event(id, json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": call, "content": "ok" }] })); self.event(id, json!({ "kind": "assistant", "content": [{ "type": "text", "text": says }] })); }
    /// The turn ends, and `n` sub-agents go on.
    pub fn helps(&self, id: &str, n: usize) {
        for k in 0..n { let t = json!({ "task_id": format!("h{k}"), "task_type": "local_agent", "status": "running" }); let mut e = t.clone(); (e["kind"], e["subtype"]) = (json!("task"), json!("task_started")); self.event(id, e); self.with(id, |c| c.tasks.push(t)); }
        self.event(id, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "I have started them." }] }));
        self.event(id, json!({ "kind": "result", "is_error": false, "subtype": "success", "text": "I have started them." }));
        self.with(id, |c| { c.status = "idle".into(); c.turns += 1; c.cost += 0.25; });
        self.behind(id);
    }
    /// One of them has done its part: the engine begins a turn for it by itself, and the record does not show it yet (`speaks`); while a turn runs, the report lies in line.
    pub fn reports(&self, id: &str) {
        let t = self.with(id, |c| c.tasks.remove(0)); self.event(id, json!({ "kind": "task", "subtype": "task_notification", "task_id": t["task_id"], "status": "completed" }));
        if self.with(id, |c| { c.heard += 1; let at_work = c.status == "working" || c.itself || c.due; c.lying |= at_work; !at_work }) { self.begins(id, false); }
    }
    /// What the engine writes behind the end of a turn, as a live server has shown it (`what_an_agent_leaves_behind…`): an empty turn for every report that one has
    /// heard, then the next real one, if some lie in line.
    fn behind(&self, id: &str) {
        if self.late.load(Ordering::Relaxed) { self.with(id, |c| c.due = c.heard > 0 || !c.handed.is_empty()); if self.with(id, |c| c.due) { return } }
        let (heard, lying) = self.with(id, |c| { c.due = false; (std::mem::take(&mut c.heard), std::mem::take(&mut c.lying)) });
        for _ in 0..heard { self.event(id, json!({ "kind": "init" })); self.event(id, json!({ "kind": "result", "is_error": false, "subtype": "success", "text": "" })); }
        if lying { self.with(id, |c| c.heard = 1); self.begins(id, false); } else { self.drain(id); }
    }
    pub fn catches_up(&self) { self.late.store(false, Ordering::Relaxed); let due: Vec<String> = self.chats.lock().unwrap().iter().filter(|(_, c)| c.due).map(|(i, _)| i.clone()).collect(); for id in due { self.behind(&id); } }
    pub fn speaks(&self, id: &str) { self.event(id, json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t2", "name": "Bash", "input": {} }] })); self.with(id, |c| { c.status = "working".into(); c.itself = false; }); }
    /// The core's account pool: stop, start on another account, the last message once more.
    pub fn pool(&self, id: &str) {
        if self.with(id, |c| c.alive) { self.exit(id, Value::Null); }
        let last = self.with(id, |c| { c.limit = false; c.resets = 0; c.events.iter().rfind(|e| e["kind"] == "user").cloned() });
        self.event(id, json!({ "kind": "spawn", "cmd": ["claude"] })); self.with(id, |c| c.alive = true);
        if let Some(u) = last { self.event(id, json!({ "kind": "user", "content": u["content"], "qid": format!("retry:{}", u["seq"]) })); self.begins(id, true); } else { self.with(id, |c| c.status = "idle".into()); self.drain(id); }
    }
    /// The owner takes the chat into the terminal; lets it go.
    pub fn terminal(&self, id: &str, on: bool) { if on && self.with(id, |c| c.alive) { self.exit(id, Value::Null); } self.with(id, |c| c.tui = on); }
    pub fn answer(&self, id: &str, text: &str) {
        // (with reports in line it is not its last word)
        let text = &if self.with(id, |c| c.lying) { format!("I wait for the others. {text}") } else { text.to_string() };
        self.event(id, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "I look at it." }] }));
        self.event(id, json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": {} }] }));
        self.event(id, json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "ok" }] }));
        self.event(id, json!({ "kind": "assistant", "content": [{ "type": "text", "text": text }] }));
        // (some engines paste into it all that was said on the way; Codex gives the last message of its own thread)
        let whole = if self.with(id, |c| c.is("codex")) { text.to_string() } else { format!("I look at it.{text}") };
        self.event(id, json!({ "kind": "result", "is_error": false, "subtype": "success", "num_turns": 1, "text": whole }));
        self.with(id, |c| { c.status = "idle".into(); c.turns += 1; c.cost += 0.25; c.limit = false; c.resets = 0; });
        self.behind(id);
    }
    /// The adapter's clock comes round: the queues whose limit is over go.
    pub fn tick(&self) { let all: Vec<String> = self.chats.lock().unwrap().keys().cloned().collect(); for id in all { if self.with(&id, |c| c.alive && c.resets > 0 && c.resets <= self.clock.load(Ordering::Relaxed)) { self.with(&id, |c| c.resets = 0); self.drain(&id); } } }
    pub fn fail(&self, id: &str, text: &str) { self.event(id, json!({ "kind": "result", "is_error": true, "subtype": "error_during_execution", "text": text })); self.with(id, |c| { c.status = "idle".into(); c.turns += 1; }); self.behind(id); }
    /// The owner's "Stop": the helpers are stopped with the turn (agentd session.rs `interrupt`) and wake nobody, what lies in the queue waits for his word from then
    /// on. A report that had come before it is taken up in a turn of its own (what the engine does with it nobody has seen: this is the harder of the two).
    pub fn stopped(&self, id: &str) {
        self.event(id, json!({ "kind": "result", "is_error": false, "subtype": "success", "text": "half", "stopped": true }));
        let helpers = self.with(id, |c| { c.status = "idle".into(); c.turns += 1; c.held = !c.queued.is_empty(); std::mem::take(&mut c.tasks) });
        for t in helpers { self.event(id, json!({ "kind": "task", "subtype": "task_updated", "task_id": t["task_id"], "status": "killed" })); }
        self.behind(id);
    }
    pub fn ask(&self, id: &str) { self.with(id, |c| { c.status = "waiting".into(); c.pending = vec![json!({ "request_id": "rq1", "tool_name": "Bash", "input": {} })]; }) }
    /// The adapter goes, and every process with it: nothing of it is written anywhere. The chats that had one, for `back`.
    pub fn away(&self) -> Vec<String> { let mut all = self.chats.lock().unwrap(); all.iter_mut().filter(|(_, c)| c.alive).map(|(id, c)| { c.alive = false; c.status = "exited".into(); c.quiet(); id.clone() }).collect() }
    /// It has come to this chat: a line of the restart, and the process is there again. What was in the queue goes on, the turn that was cut does not.
    pub fn back(&self, id: &str) { if self.chats.lock().unwrap().get(id).is_none_or(|c| c.alive || c.tui) { return } self.event(id, json!({ "kind": "system", "subtype": "agentd_restart" })); self.start(id); }
    /// … both at once.
    pub fn restart(&self) { for id in self.away() { self.back(&id); } }
    pub fn up(&self, id: &str) {
        let starts = self.with(id, |c| c.status == "starting");
        if self.broken.load(Ordering::Relaxed) { if starts { self.exit(id, json!(127)); } return }
        if self.refuses.load(Ordering::Relaxed) { if starts { self.event(id, json!({ "kind": "error", "message": "thread/start: no sign-in" })); self.with(id, |c| { c.alive = false; c.status = "error".into(); c.quiet(); }); } return }
        if starts { if self.with(id, |c| c.is("codex")) { self.event(id, json!({ "kind": "init", "session_id": id, "provider": "codex" })); } self.with(id, |c| c.status = "idle".into()); } self.drain(id);
    }
    /// The engine is at rest: what was written into its last turn comes first, then the queue.
    fn drain(&self, id: &str) {
        loop {
            if !self.with(id, |c| c.status == "idle" && !c.itself && !c.due) { return }
            if let Some(t) = self.with(id, |c| (!c.handed.is_empty()).then(|| c.handed.remove(0))) { if t.starts_with('/') { self.card(id, &t); continue } return self.begins(id, true) }
            if self.with(id, |c| c.held || c.resets > self.clock.load(Ordering::Relaxed) || c.queued.is_empty()) { return }
            if self.drops.swap(false, Ordering::Relaxed) { self.gives_up(id); continue }
            let q = self.with(id, |c| c.queued.remove(0)); self.event(id, json!({ "kind": "user", "content": q["content"], "qid": q["id"] })); self.with(id, |c| c.handed.push(text_in(&q)));
        }
    }
}
fn text_in(e: &Value) -> String { e["content"][0]["text"].as_str().unwrap_or("").to_string() }
type S = State<Arc<Core>>;
type Reply = (StatusCode, Json<Value>);
fn no(code: u16, why: &str) -> Reply { (StatusCode::from_u16(code).unwrap(), Json(json!({ "error": why }))) }
fn no_chat() -> Reply { no(404, "agentd: 404 — not found") }
/// (cloudd service.rs `agentd_client`: Incus is asked for the workspace before every request to it)
fn sick() -> Reply { no(500, "incus GET /1.0/instances?recursion=2: client error (Connect): connection refused") }
fn down(c: &Core) -> Option<Reply> { if c.sick.load(Ordering::Relaxed) { return Some(sick()) } if c.mute.load(Ordering::Relaxed) { return Some(no(502, "agentd does not answer: connection")) } c.down.load(Ordering::Relaxed).then(|| no(500, "workspace ws is not running")) }
fn info(id: &str, s: &Chat, now: i64) -> Value { let mut v = json!({ "id": id, "title": s.body["title"], "origin": s.body["origin"], "created_at": s.made, "updated_at": s.moved.max(s.made), "status": s.status, "alive": s.alive, "usage": { "turns": s.turns, "cost_usd": s.cost }, "last_seq": s.events.len(), "background": s.tasks.len(), "tasks": s.tasks, "queued": s.queued, "queue_paused": s.held, "tui": s.tui.then_some("pty-1"), "agent": s.body["agent"], "limit_hit": if s.limit { json!({ "at": 1 }) } else { Value::Null } }); if s.alive && !s.queued.is_empty() && s.resets > now { v["queue_until"] = json!(s.resets * 1000); } v }

async fn listed(c: &Core, what: &Mutex<Value>, name: &str) -> Reply {
    let v = what.lock().unwrap().clone();
    tokio::time::sleep(std::time::Duration::from_millis(c.slow_lists.load(Ordering::Relaxed) as u64)).await;
    if v.is_null() { no(404, "no such path") } else { (StatusCode::OK, Json(json!({ name: v }))) }
}
fn router(core: Arc<Core>) -> Router {
    Router::new()
        .route("/api/agents/budgets/state", get(|State(c): S| async move { tokio::time::sleep(std::time::Duration::from_millis(c.slow_lists.load(Ordering::Relaxed) as u64)).await; let b = c.budgets.lock().unwrap().clone(); Json(if b.is_null() { json!([]) } else { b }) }))
        .route("/api/accounts", get(|State(c): S| async move { listed(&c, &c.accounts, "accounts").await }))
        .route("/api/projects", get(|| async { Json(json!([{ "name": "ws", "workspace": { "status": "running" } }])) }))
        .route("/api/projects/{p}/ptys", get(|| async { Json(json!([])) }))
        .route("/api/projects/{p}/git/{op}", get(|State(c): S, Path((_, op)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>| async move { let of = |k: &str| q.get(k).cloned().unwrap_or_default(); down(&c).unwrap_or_else(|| c.ground.lock().unwrap().git(&op, &from_home(&of("cwd")), of("n").parse().unwrap_or(50))) }))
        .route("/api/projects/{p}/fs", get(|State(c): S, Query(q): Query<HashMap<String, String>>| async move { down(&c).unwrap_or_else(|| c.ground.lock().unwrap().list(&from_home(q.get("path").map(String::as_str).unwrap_or("")))) }))
        .route("/api/internal/secrets/{scope}/{key}", get(|State(c): S, Path((s, k)): Path<(String, String)>| async move { match c.secrets.lock().unwrap().get(&format!("{s}/{k}")) { Some(v) => (StatusCode::OK, Json(json!({ "value": v }))), None => no(404, "no") } })
            .put(|State(c): S, Path((s, k)): Path<(String, String)>, Json(b): Json<Value>| async move { c.secrets.lock().unwrap().insert(format!("{s}/{k}"), b["value"].as_str().unwrap().into()); (StatusCode::OK, Json(json!({}))) }))
        .route("/api/internal/secrets/{scope}", axum::routing::delete(|State(c): S, Path(s): Path<String>| async move { c.secrets.lock().unwrap().retain(|k, _| !k.starts_with(&format!("{s}/"))); (StatusCode::OK, Json(json!({}))) }))
        .route("/api/events", get(|State(c): S| async move { Json(c.ground.lock().unwrap().feed.iter().rev().take(100).cloned().collect::<Vec<_>>()) }))
        .route("/api/projects/{p}/engines", get(|State(c): S| async move { listed(&c, &c.engines, "engines").await }))
        .route("/api/projects/{p}/agentd", get(|State(c): S| async move { tokio::time::sleep(std::time::Duration::from_millis(c.slow_lists.load(Ordering::Relaxed) as u64)).await; down(&c).unwrap_or((StatusCode::OK, Json(json!({})))) }))
        .route("/api/projects/{p}/sessions", post(|State(c): S, Json(b): Json<Value>| async move {
            if let Some(r) = down(&c) { return r }
            if let Some(id) = b["resume"].as_str() { let Some((alive, codex)) = c.chats.lock().unwrap().get_mut(id).map(|s| { s.tui = false; (s.alive, s.is("codex")) }) else { return no_chat() }; if alive && codex { return no(500, "agentd: 500 — the chat is already running") } if !alive { c.start(id); } return (StatusCode::OK, Json(json!({ "id": id }))) }
            // (an account the core does not know any more)
            if b["account"] == "gone" { return no(404, "account gone not found") }
            if b["account"] == "unfit" { return no(500, "account unfit is a DeepSeek key: it fits only chats of DeepSeek Harness") }
            if c.chats.lock().unwrap().values().any(|s| s.alive && s.dying > 0) { c.beside.fetch_add(1, Ordering::Relaxed); }
            let id = { let mut all = c.chats.lock().unwrap(); let id = format!("chat-{:04}", all.len() + 1); all.insert(id.clone(), Chat { body: b, made: c.clock.load(Ordering::Relaxed), ..Default::default() }); id };
            c.start(&id);
            (StatusCode::OK, Json(json!({ "id": id })))
        }).get(|State(c): S| async move { if let Some(r) = down(&c) { return r } (StatusCode::OK, Json(Value::Array(c.chats.lock().unwrap().iter().map(|(i, s)| info(i, s, c.clock.load(Ordering::Relaxed))).collect()))) }))
        .route("/api/projects/{p}/sessions/{id}", get(|State(c): S, Path((_, id)): Path<(String, String)>| async move {
            if let Some(r) = down(&c) { return r }
            if c.chats.lock().unwrap().get_mut(&id).is_some_and(|s| { let last = s.dying == 1; s.dying = s.dying.saturating_sub(1); last && s.alive }) { c.exit(&id, Value::Null); }
            let all = c.chats.lock().unwrap(); let Some(s) = all.get(&id) else { return no_chat() };
            let mut i = info(&id, s, c.clock.load(Ordering::Relaxed)); if c.endless.load(Ordering::Relaxed) { i["last_seq"] = json!(1_u64 << 40); }
            (StatusCode::OK, Json(json!({ "info": i, "pending": s.pending, "caps": {} })))
        }).delete(|State(c): S, Path((_, id)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>| async move {
            if let Some(r) = down(&c) { return r }
            let Some((alive, tui)) = c.chats.lock().unwrap().get(&id).map(|s| (s.alive, s.tui)) else { return no_chat() };
            if alive { match c.lingers.load(Ordering::Relaxed) { 0 => c.exit(&id, Value::Null), n => c.with(&id, |s| s.dying = n) } return (StatusCode::ACCEPTED, Json(json!({}))) }
            // (the owner's terminal is closed by it)
            if tui { c.with(&id, |s| s.tui = false); return (StatusCode::ACCEPTED, Json(json!({}))) }
            if !q.contains_key("stop") { c.chats.lock().unwrap().remove(&id); return (StatusCode::NO_CONTENT, Json(json!({}))) }
            c.with(&id, |s| s.early = true);
            (StatusCode::ACCEPTED, Json(json!({})))
        }))
        .route("/api/projects/{p}/sessions/{id}/prompt", post(|State(c): S, Path((_, id)): Path<(String, String)>, Json(b): Json<Value>| async move {
            if let Some(r) = down(&c) { return r }
            if c.budgets.lock().unwrap().as_array().is_some_and(|b| b.iter().any(|b| b["blocked"] == json!(true))) { return no(402, "the daily limit of $5.00 in total is used up ($5.10 in 24 h): new turns are stopped") }
            let Some(alive) = c.chats.lock().unwrap().get(&id).map(|s| s.alive) else { return no_chat() };
            if !alive { return no(500, "agentd: 500 — the chat is not running — resume it") }
            (StatusCode::OK, Json(c.written(&id, b["content"].as_str().unwrap_or(""), &format!("q{}", c.count.load(Ordering::Relaxed)))))
        }))
        .route("/api/projects/{p}/sessions/{id}/events", get(|State(c): S, Path((_, id)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>| async move {
            if let Some(r) = down(&c) { return r }
            if c.unread.load(Ordering::Relaxed) { return no(502, "agentd: the answer is over the limit of 16 MiB") }
            let since: usize = q.get("since").and_then(|s| s.parse().ok()).unwrap_or(0);
            let limit: usize = q.get("limit").and_then(|s| s.parse().ok()).unwrap_or(500);
            if c.endless.load(Ordering::Relaxed) { return (StatusCode::OK, Json(Value::Array((1..=limit).map(|k| json!({ "kind": "usage", "seq": since + k })).collect()))) }
            let all = c.chats.lock().unwrap(); let Some(s) = all.get(&id) else { return no_chat() };
            (StatusCode::OK, Json(json!(s.events.iter().skip(since).take(limit).collect::<Vec<_>>())))
        }))
        .layer(axum::middleware::from_fn_with_state(core.clone(), |State(c): S, req: axum::extract::Request, next: axum::middleware::Next| async move {
            let n = c.count.fetch_add(1, Ordering::SeqCst) + 1;
            c.hits.lock().unwrap().push(format!("{} {}", req.method(), req.uri()));
            let fault = { let mut f = c.fault.lock().unwrap(); match *f { Some((k, w)) if k == n => { *f = None; Some(w) } _ => None } };
            let deaf = || axum::response::IntoResponse::into_response(no(502, "agentd does not answer: timeout"));
            // (a workspace of this name takes its time)
            if req.uri().path().contains("/projects/slow/") { tokio::time::sleep(std::time::Duration::from_millis(c.hangs.load(Ordering::Relaxed) as u64)).await; }
            match fault {
                None => { let r = next.run(req).await; let then = { let mut m = c.meanwhile.lock().unwrap(); if m.as_ref().is_some_and(|m| m.0 == n) { m.take() } else { None } }; if let Some((_, then)) = then { then(); } r }
                Some(Fault::KillBefore) => { c.killed.notify_one(); std::future::pending().await }
                Some(Fault::KillAfter) => { let _ = next.run(req).await; c.killed.notify_one(); std::future::pending().await }
                Some(Fault::DeafBefore) => deaf(),
                Some(Fault::DeafAfter) => { let _ = next.run(req).await; deaf() }
                Some(Fault::Sick) => axum::response::IntoResponse::into_response(sick()),
                // (cloudd agentd.rs `json_answer`: a body that breaks off reads as empty; a list then has nothing in it, and a chat that is made has no id)
                Some(Fault::Torn) => { let (list, made) = (req.uri().path().ends_with("/sessions"), req.method() == axum::http::Method::POST); let r = next.run(req).await; c.unlisted.fetch_or(list && !made, Ordering::Relaxed); if !r.status().is_success() { r } else { axum::response::IntoResponse::into_response(if list && made { no(502, "the adapter returned a bad id") } else { (StatusCode::OK, Json(if list { json!([]) } else { Value::Null })) }) } }
            }
        }))
        .with_state(core)
}
pub(crate) fn seen_by_hub(app: &App, status: &str) { app.hub.set_projects(vec![json!({ "name": "ws", "status": status, "sessions": [], "ptys": [] })]); }
pub(crate) async fn world() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
    let core = Arc::new(Core::default());
    let (app, dir) = crate::ids::tests::app_over(router(core.clone())).await;
    seen_by_hub(&app, "running");
    (app, core, dir)
}

pub(crate) mod tests {
    use super::*;
    use crate::flowrun::{self, Began, How};
    use crate::flows::{self, Row};

    pub(super) const T: i64 = 1_798_423_200;
    pub(super) fn put_flow(app: &App, graph: &Value, limits: (f64, f64)) { flows::insert_flow(app, &flows::Flow { id: "fl_1".into(), workspace: "ws".into(), name: "Nightly tests".into(), rev: 1, graph: graph.to_string(), limit_run_usd: limits.0, limit_day_usd: limits.1, updated_at: T, ..Default::default() }).unwrap(); }
    fn put_flow_id(app: &App, id: &str, graph: &Value) { assert!(flows::insert_flow(app, &flows::Flow { id: id.into(), workspace: "ws".into(), name: id.into(), rev: 1, graph: graph.to_string(), ..Default::default() }).unwrap()); }
    pub(super) fn agent(id: &str, task: &str) -> Value { json!({ "id": id, "kind": "agent", "engine": "claude", "mode": "auto", "name": id, "task": task }) }
    pub(super) fn graph(steps: Vec<Value>, arrows: &[(&str, &str, &str)]) -> Value { json!({ "v": 1, "placed": false, "steps": steps, "arrows": arrows.iter().map(|(a, b, e)| json!({ "from": a, "to": b, "exit": e })).collect::<Vec<_>>() }) }
    pub(super) fn rows(app: &App) -> Vec<Row> { app.store.read(|c| flows::rows_of(c, "fl_1", 1)).unwrap() }
    pub(super) fn cur(app: &App, step: &str) -> Option<Row> { rows(app).into_iter().rfind(|r| r.step == step) }
    fn st(app: &App) -> Vec<String> { let mut v: Vec<Row> = vec![]; for r in rows(app) { v.retain(|x: &Row| x.step != r.step); v.push(r); } v.sort_by(|a, b| a.step.cmp(&b.step)); v.iter().filter(|r| r.state != "returned").map(|r| format!("{}:{}{}{}#{}", r.step, r.state, if r.why.is_empty() { String::new() } else { format!("/{}", r.why) }, if r.exit.is_empty() { String::new() } else { format!("={}", r.exit) }, r.attempt)).collect() }
    pub(super) fn run_state(app: &App) -> String { app.store.read(|c| flows::run_of(c, "fl_1", 1)).unwrap().unwrap().state }
    fn night() -> Value { graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Run the tests."), json!({ "id": "s3", "kind": "condition", "question": "Did all pass?" }), json!({ "id": "s4", "kind": "send", "to": "channel", "channel": "ch_test", "text": "ok", "with_answer": false }), agent("s5", "Repair."), json!({ "id": "s6", "kind": "ask", "question": "Commit?" }), agent("s7", "Commit.")],
        &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s4", "yes"), ("s3", "s5", "no"), ("s5", "s6", ""), ("s6", "s7", "")]) }

    /// The format, line by line.
    #[tokio::test]
    async fn the_run_of_the_wire_goes_as_it_is_written() {
        let (app, core, dir) = world().await;
        crate::channels::queue_for_tests(&app);
        put_flow(&app, &night(), (0.0, 0.0));
        assert_eq!(flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(), Began::Run(1));
        assert_eq!(flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(), Began::Run(1), "the same key — the same run");
        assert_eq!(flowrun::start(&app, "fl_1", How::Hand("2"), None, T).unwrap(), Began::Open(1, false));
        assert_eq!(st(&app), ["s1:done#1", "s2:queued#1"]);
        flowrun::advance(&app, "fl_1", 1, T).await;
        let c1 = cur(&app, "s2").unwrap().chat;
        assert_eq!((st(&app), core.with(&c1, |c| (c.prompts.clone(), c.body["silent"].clone(), c.body["permission_mode"].clone()))), (vec!["s1:done#1".to_string(), "s2:working#1".into()], (vec![cur(&app, "s2").map(|_| core.with(&c1, |c| c.prompts[0].clone())).unwrap()], json!(true), json!("auto"))));
        core.ask(&c1); flowrun::advance(&app, "fl_1", 1, T + 10).await;
        assert_eq!(st(&app)[1], "s2:waiting/permission#1");
        core.with(&c1, |c| { c.status = "working".into(); c.pending.clear(); }); flowrun::advance(&app, "fl_1", 1, T + 100).await;
        assert_eq!((st(&app)[1].as_str(), cur(&app, "s2").unwrap().worked_s), ("s2:working#1", 10), "the wait for the owner does not count");
        core.answer(&c1, "2 failed: a, b.\n\nANSWER: no"); flowrun::advance(&app, "fl_1", 1, T + 110).await;
        assert_eq!(st(&app), ["s1:done#1", "s2:done=no#1", "s3:done=no#1", "s4:skipped#1", "s5:working#1"]);
        assert!(core.with(&c1, |c| !c.alive));
        let c5 = cur(&app, "s5").unwrap().chat;
        assert!(core.with(&c5, |c| c.prompts[0].starts_with("Repair.") && c.prompts[0].contains("2 failed: a, b.") && !c.prompts[0].contains("ANSWER: no")));
        core.fail(&c5, "API Error: 429 rate limit"); core.with(&c5, |c| c.limit = true);
        flowrun::advance(&app, "fl_1", 1, T + 120).await; assert_eq!(st(&app)[4], "s5:working#1", "the pool is given time");
        flowrun::advance(&app, "fl_1", 1, T + 215).await; assert_eq!(st(&app)[4], "s5:paused/limit#1");
        flowrun::advance(&app, "fl_1", 1, T + 400).await; assert_eq!(st(&app)[4], "s5:paused/limit#1");
        flowrun::advance(&app, "fl_1", 1, T + 215 + 300).await; assert_eq!(st(&app)[4], "s5:working#2");
        assert!(core.with(&c5, |c| c.prompts[1].starts_with("Your last turn broke off: the usage limit") && c.prompts[1].ends_with("(run 1, step s5, try 2)")), "in the same chat");
        core.answer(&c5, "Repaired both."); flowrun::advance(&app, "fl_1", 1, T + 600).await;
        assert_eq!(&st(&app)[4..], ["s5:done#2", "s6:waiting/ask#1"]);
        let since = cur(&app, "s6").unwrap().since;
        assert!(!flowrun::answer(&app, "fl_1", 1, "s6", "allow", since + 1, "", 0.0, None, T + 610).unwrap(), "another question");
        assert!(flowrun::answer(&app, "fl_1", 1, "s6", "return", since, "Leave the field.", 0.0, None, T + 620).unwrap());
        assert!(!flowrun::answer(&app, "fl_1", 1, "s6", "return", since, "Leave the field.", 0.0, None, T + 620).unwrap(), "two presses are one answer");
        assert_eq!(&st(&app)[4..], ["s5:queued#3"]);
        flowrun::advance(&app, "fl_1", 1, T + 621).await;
        assert_eq!(&st(&app)[4..], ["s5:working#3"]); assert!(core.with(&c5, |c| c.prompts[2].contains("\n\nLeave the field.\n\n") && c.prompts[2].ends_with("(run 1, step s5, try 3)")));
        core.answer(&c5, "Left it."); flowrun::advance(&app, "fl_1", 1, T + 700).await;
        assert_eq!(&st(&app)[4..], ["s5:done#3", "s6:waiting/ask#2"]);
        let since = cur(&app, "s6").unwrap().since;
        assert!(flowrun::answer(&app, "fl_1", 1, "s6", "allow", since, "", 0.0, None, T + 710).unwrap());
        flowrun::advance(&app, "fl_1", 1, T + 710).await;
        let c7 = cur(&app, "s7").unwrap().chat;
        assert!(core.with(&c7, |c| c.prompts[0].contains("Left it.")));
        core.answer(&c7, "I could not.\nSTEP FAILED: nothing to commit"); flowrun::advance(&app, "fl_1", 1, T + 720).await;
        let r = cur(&app, "s7").unwrap();
        assert_eq!((r.state.as_str(), r.why.as_str(), r.error.as_str()), ("failed", "said", "nothing to commit"));
        assert!(flowrun::answer(&app, "fl_1", 1, "s7", "retry", r.since, "", 0.0, None, T + 730).unwrap());
        flowrun::advance(&app, "fl_1", 1, T + 730).await; assert_eq!(st(&app)[6], "s7:queued#2", "the old chat is owed a stop: the owner may have gone on in it");
        flowrun::stops(&app, T).await; flowrun::advance(&app, "fl_1", 1, T + 731).await;
        let again = cur(&app, "s7").unwrap();
        assert!(again.chat != c7 && again.attempt == 2);
        core.answer(&again.chat, "Committed."); flowrun::advance(&app, "fl_1", 1, T + 800).await;
        assert_eq!((run_state(&app).as_str(), cur(&app, "s7").unwrap().state.as_str()), ("done", "done"));
        assert!(core.chats.lock().unwrap().values().all(|c| !c.alive));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The whole of a run with one thing gone wrong at request `k`: what came of it.
    async fn play(fault: Option<(usize, Fault)>, slow: bool) -> (String, Vec<String>, Vec<String>, usize, usize) {
        let (mut app, core, dir) = world().await;
        core.slow.store(slow, Ordering::Relaxed);
        crate::channels::queue_for_tests(&app);
        let g = graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Run the tests."), json!({ "id": "s3", "kind": "condition", "question": "All passed?" }), agent("s5", "Repair."), json!({ "id": "s6", "kind": "send", "to": "channel", "channel": "ch_test" }), agent("s7", "Commit.")],
            &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s5", "no"), ("s5", "s6", ""), ("s5", "s7", "")]);
        put_flow(&app, &g, (0.0, 0.0));
        core.clock.store(T, Ordering::Relaxed);
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        *core.fault.lock().unwrap() = fault;
        let mut now = T;
        for _ in 0..200 {
            if run_state(&app) != "open" { break }
            let a = app.clone();
            let dead = tokio::select! { _ = flowrun::advance(&a, "fl_1", 1, now) => false, _ = core.killed.notified() => true };
            if dead { app = crate::ids::tests::reopen(&app); seen_by_hub(&app, "running"); }
            for id in core.ids("starting") { core.up(&id); }
            for id in core.ids("working") {
                let last = core.with(&id, |c| c.prompts.last().cloned().unwrap_or_default());
                let said = if last.starts_with("Run") { "2 failed.\nANSWER: no" } else if last.starts_with("Repair") { "Repaired." } else { "Committed." };
                core.answer(&id, said);
            }
            for j in app.store.outbox_pending("ch_test").unwrap() { let mut j = j; j.status = "sent".into(); app.store.outbox_put(&j).unwrap(); }
            now += 10; core.clock.store(now, Ordering::Relaxed);
        }
        let prompts: Vec<String> = core.chats.lock().unwrap().values().flat_map(|c| c.prompts.iter().map(|p| p.split('.').next().unwrap_or("").to_string())).collect();
        let alive = core.chats.lock().unwrap().values().filter(|c| c.alive).count();
        let jobs = app.store.outbox_log("ch_test", 50).unwrap().len();
        let out = (run_state(&app), st(&app), prompts, alive, jobs);
        let n = core.count.load(Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(dir);
        assert!(n > 0);
        out
    }

    /// The service dies, or the core says nobody answered, at every request of a run in turn — before the core has done it and after —, or the core has an error of its own, or its answer is torn:
    /// every task is given once, every message sent once, no process is left, the run comes to the same end.
    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_is_done_twice_whatever_request_is_the_last() {
        for slow in [false, true] {
            let clean = play(None, slow).await;
            assert_eq!((clean.0.as_str(), clean.2.clone(), clean.3, clean.4), ("done", vec!["Run the tests".to_string(), "Repair".into(), "Commit".into()], 0, 1), "{:?}", clean.1);
            let mut bad = Vec::new();
            // (few at once: the older tests that run beside this one go by the clock)
            let (mut set, sem) = (tokio::task::JoinSet::new(), Arc::new(tokio::sync::Semaphore::new(12)));
            for k in 1..=40 { for f in FAULTS { let sem = sem.clone(); set.spawn(async move { let _p = sem.acquire().await; (k, f, play(Some((k, f)), slow).await) }); } }
            while let Some(r) = set.join_next().await { let (k, f, out) = r.unwrap(); if out != clean { bad.push(format!("{k} {f:?}: {out:?}")); } }
            bad.sort();
            assert!(bad.is_empty(), "slow {slow}:\n{}", bad.join("\n"));
        }
    }

    static MOST: AtomicUsize = AtomicUsize::new(0);
    /// The lives in which two agents had their turn at one time: one at work or in line, and another in line.
    static WIDE: AtomicUsize = AtomicUsize::new(0);
    /// … in which a circle went back; in which the owner was asked at one, or the run was stopped or went on at it; the deepest round of all.
    static ROUND: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
    static EDGES: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());
    pub(super) struct Rnd(pub u64);
    impl Rnd { pub fn n(&mut self, n: usize) -> usize { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((self.0 >> 33) as usize) % n } }

    /// Run 1 as the routes and "Inbox" give it at any moment, held against the rules of the format, worked out here once more from the answers alone.
    pub(super) async fn as_the_page_sees_it(app: &Arc<App>) -> Result<(), String> {
        let (_, v) = call(app, "GET", "flows/fl_1/runs/1", None).await; let (run, steps) = (&v["run"], v["steps"].as_array().unwrap());
        let w = |x: &Value, k: &str| x[k].as_str().unwrap_or("?").to_string(); let all: Vec<&Value> = v["graph"]["steps"].as_array().unwrap().iter().collect();
        let place = |id: &Value| all.iter().position(|s| s["id"] == *id).unwrap(); let kind = |s: &Value| w(all[place(&s["id"])], "kind"); if !steps.windows(2).all(|p| place(&p[0]["id"]) < place(&p[1]["id"])) || w(&steps[0], "state") != "done" { return Err(format!("the steps are not in the order of the scheme: {v}")) }
        for s in steps {
            let (k, st, why, open) = (kind(s), w(s, "state"), w(s, "why"), run["open"] == true); let (bot, chat) = (k == "bot", matches!(k.as_str(), "agent" | "condition" | "bot"));
            // (a record of an older round takes no answer, and goes on no more)
            if s["old"] == true { if !matches!(st.as_str(), "done" | "skipped" | "failed" | "stopped") || s["can"] != json!([]) || s["lap"] == "" { return Err(format!("{k} {s} is an old round and is not")) } continue }
            let known = match (st.as_str(), why.as_str()) { ("waiting", "question") => chat, ("waiting", "bot_gone" | "bot_old") => k == "condition", ("paused", "bot_paused" | "bot_money" | "bot_limit" | "bot_busy" | "bot_slot") => bot || k == "condition", ("done", "quiet") | ("failed", "bot_gone" | "bot_old") => bot, ("paused", "network" | "cut") if bot => s["next_at"].is_i64(), ("paused", "workspace_stopped" | "workspace_away" | "spending") if bot => s["next_at"].is_null(), ("failed", "said" | "error" | "network" | "limit" | "cut" | "time" | "silent" | "lost" | "not_given" | "not_started" | "workspace_gone") | ("stopped", "owner") if bot => true, ("queued", "") => chat || k == "send", ("working", "") => chat || k == "send", ("waiting", "ask") => k == "ask", ("waiting", "unclear" | "lost" | "terminal" | "workspace_gone" | "workspace_stopped" | "workspace_away" | "spending" | "cut" | "time" | "died" | "engine_down" | "not_given") => k == "condition", ("waiting", "rounds") => k != "send" && k != "start", ("done", "rounds") => k != "send" && k != "start", ("done", "led") => k == "condition", ("waiting", "money" | "permission") => chat, ("paused", "network" | "limit" | "cut") => k == "agent" && s["next_at"].is_i64(), ("paused", "workspace_stopped" | "workspace_away" | "spending") => k == "agent" && s["next_at"].is_null(),
                ("done", "") => true, ("done", "owner") => chat, ("failed", "said" | "error" | "network" | "limit" | "cut" | "time" | "unfinished" | "silent" | "died" | "engine_down" | "not_given" | "lost" | "not_started" | "workspace_gone") => k == "agent", ("failed", "not_sent" | "channel_gone" | "channel_off" | "no_device") => k == "send", ("stopped", "owner") => k == "agent", ("stopped", "") => !open, ("skipped", "") => true, _ => false };
            let can: Vec<&str> = s["can"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
            let may: &[&str] = match (st.as_str(), why.as_str()) { ("waiting", "ask") => &["allow", "return"], ("waiting", "money") => &["more"], ("waiting", "rounds") => &["rounds", "go"], ("waiting", "permission" | "question") => &[], ("waiting", "lost" | "workspace_gone") => &["yes", "no"], ("waiting", _) => &["yes", "no", "again"], ("paused", "network" | "limit" | "cut") => &["retry"], ("failed", "workspace_gone") => &[], ("failed", "lost" | "not_started" | "bot_gone" | "bot_old") => &["retry"], ("failed" | "stopped", _) if k == "agent" || bot => &["retry", "take"], ("failed", _) => &["retry"], _ => &[] };
            // (what waits for the owner always has an answer)
            let must = match (st.as_str(), why.as_str()) { ("waiting", "ask") => "allow", ("waiting", "money") => "more", ("waiting", "rounds") => "rounds", ("waiting", "permission" | "question") => "", ("waiting", _) => "yes", ("paused", "network" | "limit" | "cut") => "retry", _ => "" };
            let odd = !known || !can.iter().all(|c| may.contains(c)) || !open && !can.is_empty() || open && !must.is_empty() && !can.contains(&must) || (k == "condition" && (st == "done" || why == "rounds" || st == "stopped" && w(s, "exit") != "")) != matches!(w(s, "exit").as_str(), "yes" | "no") || !s["money"].is_null() && why != "money" || s["rounds"].is_null() != (why != "rounds" || st != "waiting" || !open) || !chat && s["chat"] != "" || st != "paused" && !s["next_at"].is_null();
            // (a chat that is deleted is none; and what this service knows itself it says by its code alone, never in words of its own, which the page could not say in the owner's language)
            let odd = odd || why == "lost" && s["chat"] != "" || s["error"] != "" && !matches!(why.as_str(), "error" | "said" | "unclear" | "network" | "limit" | "not_started" | "not_sent" | "spending" | "bot_money");
            if odd { return Err(format!("{k} {s} is not in the format")) }
        }
        // the state of the run and the step that decides it
        let steps = &steps.iter().filter(|s| s["old"] != true).cloned().collect::<Vec<_>>(); let of = |st: &[&str]| -> Vec<&Value> { steps.iter().filter(|s| st.contains(&w(s, "state").as_str())).collect() };
        let since = |s: &&&Value| s["since"].as_i64().unwrap();
        let (st, by) = if let Some(s) = of(&["waiting"]).iter().min_by_key(since) { ("waiting", Some(*s)) } else if !of(&["working", "queued"]).is_empty() { ("working", of(&["working"]).iter().min_by_key(since).copied()) } else if let Some(s) = of(&["paused"]).iter().min_by_key(|s| s["next_at"].as_i64().unwrap_or(i64::MAX)) { ("paused", Some(*s)) } else if let Some(s) = of(&["failed", "stopped"]).iter().min_by_key(since) { ("failed", Some(*s)) } else { ("done", None) };
        let (is, open) = (w(run, "state"), run["open"] == true);
        if is != "stopped" && is != st || open && is == "done" || !open && !matches!(is.as_str(), "done" | "stopped" | "failed") { return Err(format!("the run says {is}, its steps {st}: {v}")) }
        // (two of one moment: either may be named)
        if let (Some(s), false) = (by, is == "stopped") { let named = steps.iter().find(|x| x["id"] == run["step"]["id"]).ok_or_else(|| format!("no step decides: {v}"))?; if named["state"] != s["state"] && !(st == "failed" && ["failed", "stopped"].contains(&w(named, "state").as_str())) || st != "paused" && named["since"] != s["since"] || (&run["why"], &run["error"], &run["since"]) != (&named["why"], &named["error"], &named["since"]) { return Err(format!("{} decides, not {}: {v}", s["id"], run["step"])) } }
        if by.is_none() && matches!(is.as_str(), "done" | "stopped") && run["why"] != "rounds" && !(run["step"].is_null() && run["why"] == "" && run["error"] == "") { return Err(format!("a run that is over names a step: {v}")) }
        // "Inbox": what waits for his word, and what fell, of a run that is open
        let mut want: Vec<String> = if open { steps.iter().filter(|s| s["state"] == "waiting" && s["why"] != "permission" && s["why"] != "question" || s["state"] == "failed").map(|s| format!("fl_1:1:{}:{}", s["id"].as_str().unwrap(), s["since"])).collect() } else { vec![] };
        let cards = crate::flowapi::cards(app); let mut have: Vec<String> = cards.iter().map(|c| c["key"].as_str().unwrap().to_string()).collect(); let sorted = cards.windows(2).all(|p| p[0]["since"].as_i64() <= p[1]["since"].as_i64()); want.sort(); have.sort();
        if want != have || !sorted { return Err(format!("the cards are {have:?}, not {want:?}")) }
        Ok(())
    }
    /// The end of a chat's journal, for the words of a life that went wrong.
    /// Every step ran once in every round it had: another try of it there has its reason in the one before — it fell, was taken back, or the way of a condition was taken for its answer —; no circle had more rounds than it may, and all together
    /// took no more steps than they may. The deepest round, whether a circle went back.
    pub(super) fn rounds_are_sound(app: &App) -> Result<(u32, bool), String> {
        let run = app.store.read(|c| flows::run_of(c, "fl_1", 1)).unwrap().unwrap(); let g = flows::read_graph(&run.graph)?; let all = rows(app);
        let (mut deep, mut steps) = (1, HashSet::new());
        for (i, r) in all.iter().enumerate() {
            let k = g.at(&r.step).unwrap(); let rings: Vec<usize> = g.rings(k).collect(); let lap: Vec<u32> = r.lap.split('.').filter_map(|n| n.parse().ok()).collect();
            if lap.len() != rings.len() || rings.iter().zip(&lap).any(|(k, n)| *n < 1 || *n > g.circles[*k].max) || r.round != lap.last().copied().unwrap_or(1) as i64 { return Err(format!("{} {} is in no round of its own: {lap:?} of {rings:?}", r.step, r.attempt)) }
            deep = deep.max(lap.iter().copied().max().unwrap_or(1));
            if g.steps[k].kind.speaks() && r.state != "skipped" { steps.insert((&r.step, &r.lap)); }
            let Some(was) = all[..i].iter().rfind(|x| x.step == r.step && x.lap == r.lap) else { continue };
            if !(matches!(was.state.as_str(), "failed" | "stopped" | "returned") || was.state == "done" && !r.remark.is_empty() || matches!(was.state.as_str(), "done" | "skipped") && [&r.why, &r.was].contains(&&"led".to_string())) { return Err(format!("{} runs twice in round {}: {} {} and then {} {}", r.step, r.lap, was.attempt, was.state, r.attempt, r.state)) }
        }
        let most = cloudos_shared::flow::RUN_STEPS_MAX + run.more_steps as usize;
        if !g.circles.is_empty() && steps.len() > most { return Err(format!("{} steps of agents, not {most}", steps.len())) }
        Ok((deep, deep > 1))
    }
    /// Who answers in chat `id` now, and in which round: " [s3@2.1]", by the last line of what it was given last — nothing, when that was the owner's.
    fn signed(core: &Core, id: &str) -> String { core.with(id, |c| c.events.iter().rfind(|e| e["kind"] == "user").and_then(|e| who_and_when(text_in(e).lines().next_back()?))).map(|(s, lap)| format!(" [{s}@{lap}]")).unwrap_or_default() }
    fn who_and_when(line: &str) -> Option<(String, String)> { let (s, rest) = line.strip_prefix("(run 1, step ")?.split_once(", ")?; Some((s.to_string(), rest.strip_prefix("round ").and_then(|r| r.split_once(',')).map(|r| r.0.to_string()).unwrap_or_default())) }
    /// The answers in message `p` are of the round it is for: of every circle that has both the step and the one who has answered, the same — or the one before, which the arrow back has brought to the first step of the circle: to it, or through it, when it says nothing itself. (Its own answers of before are told apart: `Anew`.)
    fn of_this_round(app: &App, p: &str) -> Result<(), String> {
        let Some((step, lap)) = who_and_when(p.lines().next_back().unwrap_or("")) else { return Ok(()) };
        let run = app.store.read(|c| flows::run_of(c, "fl_1", 1)).unwrap().unwrap(); let g = flows::read_graph(&run.graph)?; let Some(i) = g.at(&step) else { return Ok(()) };
        let laps = |k: usize, lap: &str| -> Vec<(usize, i64)> { g.rings(k).zip(lap.split('.').filter_map(|n| n.parse().ok())).collect() }; let here = laps(i, &lap); let mut seen: HashMap<String, String> = HashMap::new();
        for t in p.match_indices(" [s").filter_map(|(k, _)| p[k + 2..].split_once(']')).filter_map(|(t, _)| t.split_once('@')) {
            let Some(w) = g.at(t.0).filter(|w| *w != i) else { continue }; if seen.insert(t.0.into(), t.1.into()).is_some_and(|x| x != t.1) { return Err(format!("{step}@{lap} was told two answers of {}: {} and {}", t.0, seen[t.0], t.1)) }
            for (k, n) in laps(w, t.1) { let Some((_, m)) = here.iter().find(|h| h.0 == k) else { continue }; if n == *m { continue } if n + 1 == *m && (g.circles[k].to == i || !g.steps[g.circles[k].to].kind.speaks()) { break } return Err(format!("{step}@{lap} was told what {} has said in round {}", t.0, t.1)) }
        }
        Ok(())
    }
    fn tail(core: &Core, id: &str) -> String { core.chats.lock().unwrap().get(id).map(|c| format!("{} {} queue {} handed {}: {}", c.status, c.alive, c.queued.len(), c.handed.len(), c.events.iter().rev().take(24).rev().map(|e| format!("{}{}{}", e["kind"].as_str().unwrap_or(""), e["subtype"].as_str().map(|s| format!("/{s}")).unwrap_or_default(), if e["kind"] == "user" { format!(" “{}”", text_in(e).lines().next_back().unwrap_or("")) } else { String::new() })).collect::<Vec<_>>().join(", "))).unwrap_or_default() }
    async fn life(seed: u64) -> Result<String, String> {
        let mut r = Rnd(seed);
        let (mut app, core, dir) = world().await;
        crate::channels::queue_for_tests(&app);
        core.slow.store(r.n(2) == 0, Ordering::Relaxed);
        // a scheme that may start: every step is behind an earlier one, and what works on a text has an agent before it
        let n = 3 + r.n(6);
        let mut steps = vec![json!({ "id": "s0", "kind": "start" })];
        let mut arrows: Vec<(String, String, &str)> = vec![];
        let mut fed = vec![false];
        // (two of three have two agents side by side, on the same arrows: both may be ready at once, and only one works in the folder)
        let twin = if r.n(3) > 0 { 2 + r.n(n - 2) } else { 0 };
        for i in 1..n {
            let id = format!("s{i}");
            let worker = |r: &mut Rnd| { let mut a = agent(&id, &format!("task {i}.")); if r.n(5) == 0 { a["engine"] = json!("codex"); } a };
            if i == twin { let same: Vec<_> = arrows.iter().filter(|a| a.1 == format!("s{}", i - 1)).map(|a| (a.0.clone(), id.clone(), a.2)).collect(); arrows.extend(same); fed.push(fed[i - 1]); steps.push(worker(&mut r)); continue }
            let from: Vec<usize> = (0..i).filter(|f| steps[*f]["kind"] != "send").collect();
            let mut froms: Vec<usize> = vec![from[r.n(from.len())]];
            if r.n(3) == 0 { let f = from[r.n(from.len())]; if !froms.contains(&f) { froms.push(f); } }
            let is_fed = froms.iter().any(|f| fed[*f] || steps[*f]["kind"] == "agent"); fed.push(is_fed);
            let kind = match if i + 1 == twin { 6 } else { r.n(6) } { 0 => json!({ "id": id, "kind": "ask" }), 1 if is_fed => json!({ "id": id, "kind": "send", "to": "channel", "channel": "ch_test" }), 2 if froms.len() == 1 && steps[froms[0]]["kind"] == "agent" && !arrows.iter().any(|(a, b, _)| *a == format!("s{}", froms[0]) && steps[b[1..].parse::<usize>().unwrap()]["kind"] == "condition") => json!({ "id": id, "kind": "condition", "question": format!("q{i}?") }), 3 if is_fed => json!({ "id": id, "kind": "condition", "by": "words", "words": ["ok"] }), _ => worker(&mut r) };
            for f in froms { let e = if steps[f]["kind"] == "condition" { ["yes", "no"][r.n(2)] } else { "" }; arrows.push((format!("s{f}"), id.clone(), e)); }
            steps.push(kind);
        }
        let mut g = json!({ "v": 1, "placed": false, "steps": steps, "arrows": arrows.iter().map(|(a, b, e)| json!({ "from": a, "to": b, "exit": e })).collect::<Vec<_>>() });
        // (every other one goes round, some in more than one circle: an arrow back wherever one may stand)
        for _ in 0..if r.n(3) == 0 { 0 } else { 24 } {
            let (from, to) = (1 + r.n(n - 1), 1 + r.n(n - 1)); let mut more = g.clone(); let exit = if steps[from]["kind"] == "condition" { ["yes", "no"][r.n(2)] } else { "" };
            round::back(&mut more, &format!("s{from}"), &format!("s{to}"), exit, 2 + r.n(3) as u32, ["ask", "ask", "stop", "go"][r.n(4)]);
            if flows::graph_of(&more).is_ok_and(|g| flows::unsound(&g, false).is_none()) { g = more; }
        }
        let limits = if r.n(4) == 0 { (0.5, 0.0) } else { (0.0, 0.0) };
        put_flow(&app, &g, limits);
        core.clock.store(T, Ordering::Relaxed);
        if flowrun::start(&app, "fl_1", How::Hand("1"), None, T).map_err(|e| format!("{e:#}"))? != Began::Run(1) { return Err(format!("seed {seed}: it did not start")) }
        let mut now = T;
        let mut last: HashMap<String, (String, i64, i64)> = HashMap::new();
        let mut log: Vec<String> = vec![];
        let mut was_is: HashMap<String, String> = HashMap::new();
        let (mut stopped, mut hub_is) = (false, "running");
        // the chats the adapter has not come back to; those whose process ended by itself; those the owner has written in; since when one stands at a limit; how long a step works without a process
        let (mut coming, mut died, mut his, mut at_limit, mut bare): (Vec<String>, HashSet<String>, HashSet<String>, HashMap<String, i64>, HashMap<String, u32>) = Default::default();
        let (mut back, mut pooled, mut went): (HashSet<String>, HashMap<String, usize>, usize) = Default::default();
        // those whose process went with the adapter, or was cut by his edit; those on Codex whose helper is at work; those whose engine hangs at its start; those he has edited a message in
        let (mut cut, mut helped, mut hangs, mut edited): (HashSet<String>, HashSet<String>, HashSet<String>, HashSet<String>) = Default::default();
        // (of these, the ones that were at work before the step was told anything in that chat: the owner's own, between two rounds)
        let mut apart: HashSet<String> = HashSet::new();
        // (the tries whose answer he has taken himself: his word, whatever became of the step since)
        let mut his_word: HashSet<(String, i64)> = HashSet::new();
        let (calm, mut both, mut went_back) = (400, false, false);
        // (how many messages of each chat were looked at: `of_this_round`)
        let mut read: HashMap<String, usize> = HashMap::new();
        for round in 0..3000 {
            if run_state(&app) != "open" { break }
            let wild = round < calm;
            if wild && r.n(12) == 0 { *core.fault.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + 1 + r.n(6), FAULTS[r.n(6)])); }
            core.lingers.store(if wild { r.n(4) } else { 0 }, Ordering::Relaxed);
            let a = app.clone();
            let halt = wild && r.n(150) == 0;
            let asked = core.count.load(Ordering::Relaxed);
            let wait = r.n(9) as u64 * 400;
            // (a press may come in the middle of a pass: whoever of the two writes second finds the step as the first has left it)
            let press = if wild && !halt && r.n(5) == 0 { flowrun::load(&app, "fl_1", 1).and_then(|h| { let all: Vec<(String, i64, &str)> = h.current().into_iter().flat_map(|(_, x)| { let c = flowrun::can(&h, &x); c.into_iter().map(move |c| (x.step.clone(), x.since, c)).collect::<Vec<_>>() }).collect(); (!all.is_empty()).then(|| all[r.n(all.len())].clone()) }) } else { None };
            if let Some((s, _, what)) = &press { log.push(format!("{round}: the owner presses {what} at {s} in the middle of the pass")); }
            let dead = tokio::select! { _ = async { flowrun::stops(&a, now).await; if halt { let (b, c) = (a.clone(), a.clone()); tokio::join!(async move { flowrun::advance(&b, "fl_1", 1, now).await }, async move { tokio::time::sleep(std::time::Duration::from_micros(wait)).await; flowrun::stop(&c, "fl_1", 1, now).unwrap(); }); } else if let Some((s, since, what)) = &press { let (b, c) = (a.clone(), a.clone()); tokio::join!(async move { flowrun::advance(&b, "fl_1", 1, now).await }, async move { tokio::time::sleep(std::time::Duration::from_micros(wait)).await; if *what == "take" { let _ = flowrun::take(&c, "fl_1", 1, s, *since, now).await; } else { flowrun::answer(&c, "fl_1", 1, s, what, *since, "not so", 100.0, None, now).unwrap(); } }); } else { flowrun::advance(&a, "fl_1", 1, now).await } flowrun::stops(&a, now).await } => false, _ = core.killed.notified() => true };
            if halt { log.push(format!("{round}: the owner stops the run")); stopped = true; }
            if dead { log.push(format!("{round}: the service died")); app = crate::ids::tests::reopen(&app); bare.clear(); }
            // a pass asks the core a few things, not a storm
            let asked = core.count.load(Ordering::Relaxed) - asked;
            MOST.fetch_max(asked, Ordering::Relaxed);
            if asked > 40 { return Err(format!("seed {seed} round {round}: {asked} requests in one pass: {:?}\n{}", core.hits.lock().unwrap().iter().rev().take(8).collect::<Vec<_>>(), log.join("\n"))) }
            // one agent at a time; the owner's own turns beside them are his. One the pool has brought back beside them is stopped within some looks, and so is one with our message
            // in its queue that the adapter comes back to when its step was given up already: later than six looks, after its stop was paid, or when the owner had it in the terminal meanwhile. (A workspace that does not answer stops nobody. And what the
            // adapter holds in a queue for a usage limit is nobody's work: another one may have the turn meanwhile — `a_try_whose_message_the_limit_holds_is_no_work`)
            let shut = || [&core.down, &core.mute, &core.sick].iter().any(|b| b.load(Ordering::Relaxed)); if shut() { for p in pooled.values_mut() { *p = round; } }
            let ours = |v: &Value| v["content"].to_string().contains("(run 1, step ");
            let work: Vec<String> = core.chats.lock().unwrap().iter().filter(|(id, c)| c.alive && !his.contains(*id) && pooled.get(*id).is_none_or(|p| round > p + 5) && (!c.held && c.resets <= now && c.queued.iter().any(ours) || (matches!(c.status.as_str(), "working" | "waiting") || c.itself || !c.tasks.is_empty()) && c.events.iter().rfind(|e| e["kind"] == "user").is_some_and(ours))).map(|(id, _)| id.clone()).collect();
            if work.len() > 1 && !stopped { return Err(format!("seed {seed} round {round}: {work:?} at once: {:?}\n{}", st(&app), log.join("\n"))) }
            // the page sees nothing the format does not know
            if let Err(e) = as_the_page_sees_it(&app).await { return Err(format!("seed {seed} round {round}: {e}\n{}", log.join("\n"))) }
            // … and of every question and every fall the owner has been told (nobody takes notifications here: that counts as told)
            if r.n(4) == 0 { flowrun::notices(&app, now).await; if let Some(h) = flowrun::load(&app, "fl_1", 1) { if let Some((_, x)) = h.current().into_iter().find(|(_, x)| (x.state == "waiting" && x.why != "permission" || x.state == "failed") && x.told_at.is_none()) { return Err(format!("seed {seed} round {round}: nobody was told of {} {}/{}\n{}", x.step, x.state, x.why, log.join("\n"))) } } }
            both |= (1..n).filter(|i| steps[*i]["kind"] == "agent" && cur(&app, &format!("s{i}")).is_some_and(|x| matches!(x.state.as_str(), "queued" | "working"))).count() > 1;
            // a moment is never given twice
            let (deep, again) = rounds_are_sound(&app).map_err(|e| format!("seed {seed} round {round}: {e}\n{}", log.join("\n")))?; went_back |= again; ROUND[2].fetch_max(deep as usize, Ordering::Relaxed);
            for x in rows(&app).into_iter().fold(HashMap::new(), |mut m: HashMap<String, Row>, x| { m.insert(x.step.clone(), x); m }).into_values() {
                let was = last.insert(x.step.clone(), (format!("{}{}{}", x.state, x.why, x.attempt), x.since, x.attempt));
                let kind = steps[x.step[1..].parse::<usize>().unwrap()]["kind"].as_str().unwrap().to_string();
                let now_is = format!("{}{}{}", x.state, if x.why.is_empty() { "" } else { "/" }, x.why);
                let before = was_is.insert(x.step.clone(), now_is.clone()).unwrap_or("-".into());
                if before != now_is || was.as_ref().is_some_and(|w| w.2 != x.attempt) { *EDGES.lock().unwrap().entry(format!("{kind}: {before} -> {now_is}{}", if was.as_ref().is_some_and(|w| w.2 != x.attempt) { " (new try)" } else { "" })).or_default() += 1; }
                if was.as_ref().is_none_or(|w| w.0 != format!("{}{}{}", x.state, x.why, x.attempt)) {
                    log.push(format!("{round}: {} {} -> {}{}{} {} {}", x.step, was.as_ref().map(|w| w.0.as_str()).unwrap_or("-"), x.state, x.why, x.attempt, x.chat, x.error));
                    // (what he has taken for an answer himself is his word, also when its circle has come to its end by it)
                    if x.why == "owner" || x.why == "rounds" && was.as_ref().is_some_and(|w| w.0.starts_with("failed") || w.0.starts_with("stopped")) { his_word.insert((x.step.clone(), x.attempt)); }
                    let taken = his_word.contains(&(x.step.clone(), x.attempt));
                    if was.is_some_and(|(_, s, _)| x.since <= s) { return Err(format!("seed {seed}: since of {} went back to {}", x.step, x.since)) }
                    // … a step does not fall for a process that has not ended, and what was said before the helpers' reports is no answer
                    if x.why == "died" && !died.contains(&x.chat) { return Err(format!("seed {seed} round {round}: {} fell, and nothing had died\n{}\n{}", x.step, log.join("\n"), tail(&core, &x.chat))) }
                    if kind == "agent" && (!taken && ["I have started", "I wait for the others"].iter().any(|w| answer_is(&app, &x.step, x.attempt).contains(w)) || ["Total cost", "Helper:"].iter().any(|w| answer_is(&app, &x.step, x.attempt).contains(w))) { return Err(format!("seed {seed} round {round}: {} took no answer for one\n{}\n{}", x.step, log.join("\n"), tail(&core, &x.chat))) }
                    // … nor does it claim a restart that never was, nor end while a helper of its agent is at work
                    if x.why == "cut" && !cut.contains(&x.chat) { return Err(format!("seed {seed} round {round}: {} claims a restart\n{}\n{}", x.step, log.join("\n"), tail(&core, &x.chat))) }
                    if x.state == "done" && !taken && helped.contains(&x.chat) && !apart.contains(&x.chat) { return Err(format!("seed {seed} round {round}: {} has cut a helper off\n{}\n{}", x.step, log.join("\n"), tail(&core, &x.chat))) }
                }
                // … nor says "running" for long when its chat has no process
                let lone = x.state == "working" && x.stage == 2 && core.chats.lock().unwrap().get(&x.chat).is_some_and(|c| !c.alive) && !shut();
                let k = bare.entry(x.step.clone()).or_default(); *k = if lone { *k + 1 } else { 0 };
                if *k > 14 { return Err(format!("seed {seed} round {round}: {} works without a process\n{}", x.step, log.join("\n"))) }
            }
            // the world
            let ids = |core: &Core, f: &dyn Fn(&Chat) -> bool| -> Vec<String> { core.chats.lock().unwrap().iter().filter(|(k, c)| k.starts_with("chat-") && f(c)).map(|(k, _)| k.clone()).collect() };
            let up = !core.down.load(Ordering::Relaxed);
            // what a step was told is of the round it runs in
            for (id, c) in core.chats.lock().unwrap().iter() { let from = *read.get(id).unwrap_or(&0); for p in &c.prompts[from.min(c.prompts.len())..] { if let Err(e) = of_this_round(&app, p) { return Err(format!("seed {seed} round {round}: {id}: {e}\n{}\n--\n{p}", log.join("\n"))) } } read.insert(id.clone(), c.prompts.len()); }
            // (what the engine had still to write behind a turn comes after one look at it, no later: it takes the engine some milliseconds; and what was asked to go has gone by then)
            core.die(); core.catches_up(); core.late.store(wild && r.n(2) == 0, Ordering::Relaxed);
            if wild {
                match r.n(66) {
                    0 => { log.push(format!("{round}: the adapter was restarted")); for id in core.away() { core.back(&id); cut.insert(id.clone()); back.insert(id); } }
                    1 if up => { log.push(format!("{round}: the workspace stopped")); coming = core.away(); cut.extend(coming.iter().cloned()); went = round; core.down.store(true, Ordering::Relaxed); if r.n(2) == 0 { hub_is = "stopped"; } }
                    2 => { let l = ids(&core, &|_| true); if !l.is_empty() { let id = l[r.n(l.len())].clone(); log.push(format!("{round}: {id} was deleted")); core.chats.lock().unwrap().remove(&id); core.chats.lock().unwrap().insert(format!("gone-{round}"), Chat::default()); } }
                    3 => { *core.budgets.lock().unwrap() = json!([{ "scope": "total", "blocked": true, "spent": 5.1, "per_day": 5.0 }]); }
                    4 => { log.push(format!("{round}: the workspace does not answer")); core.mute.store(true, Ordering::Relaxed); }
                    14 => { log.push(format!("{round}: the core has errors of its own")); core.sick.store(true, Ordering::Relaxed); }
                    15 => { log.push(format!("{round}: the engine refuses its start")); core.refuses.store(true, Ordering::Relaxed); }
                    16 | 17 => { log.push(format!("{round}: the next message of a queue is given up")); core.drops.store(true, Ordering::Relaxed); }
                    18 if up => { let l = ids(&core, &|c| !c.tui && c.events.iter().any(|e| e["kind"] == "user" && e["content"].to_string().contains("(run "))); if !l.is_empty() { let id = l[r.n(l.len())].clone(); log.push(format!("{round}: the owner edits a message in {id}")); for s in [&mut his, &mut died, &mut cut, &mut edited] { s.insert(id.clone()); } helped.remove(&id); core.edits(&id, "Another way."); } }
                    5 if up => { log.push(format!("{round}: the adapter went")); let all = core.away(); cut.extend(all.iter().cloned()); coming.extend(all); went = round; }
                    6 | 7 => { let l = ids(&core, &|c| c.alive); if !l.is_empty() { let id = l[r.n(l.len())].clone(); log.push(format!("{round}: the process of {id} ended")); died.insert(id.clone()); core.gone(&id); } }
                    8 => { log.push(format!("{round}: the engine is broken")); core.broken.store(true, Ordering::Relaxed); }
                    9 | 10 if up => { let l = ids(&core, &|c| !c.prompts.is_empty() && !c.tui); if !l.is_empty() { let id = l[r.n(l.len())].clone(); let says = ["How is it going?", "/cost", "/compact"][r.n(3)]; if core.with(&id, |c| c.status != "working") { his.insert(id.clone()); } log.push(format!("{round}: the owner writes in {id}: {says}")); if !core.with(&id, |c| c.alive) { core.start(&id); } if core.with(&id, |c| c.alive) { core.written(&id, says, &format!("o{round}")); } } }
                    11 if up => { let l = ids(&core, &|c| !c.tui); if !l.is_empty() { let id = l[r.n(l.len())].clone(); log.push(format!("{round}: the owner takes {id} into the terminal")); died.insert(id.clone()); core.terminal(&id, true); } }
                    12 | 13 => hub_is = if hub_is == "running" { "unknown: silent" } else { hub_is },
                    _ => {}
                }
                // the adapter's clock: what a limit held goes when that is over
                if up { core.tick(); }
                // the core's pool, some minutes after a limit; in every other life also after the step has given its turn away
                if up { for id in ids(&core, &|c| c.limit) { let at = *at_limit.entry(id.clone()).or_insert(now); if now - at > if seed % 2 == 0 { 380 } else { 3000 } { core.with(&id, |c| c.limit = false); at_limit.remove(&id); } else if r.n(4) == 0 && !core.with(&id, |c| c.tui) { log.push(format!("{round}: the pool takes {id} over")); at_limit.remove(&id); core.pool(&id); pooled.insert(id.clone(), round); back.insert(id); } } }
            }
            if !up && (!wild || r.n(5) == 0) { log.push(format!("{round}: the workspace is back")); core.down.store(false, Ordering::Relaxed); hub_is = "running"; if r.n(3) == 0 { log.push(format!("{round}: … after days")); coming.clear(); now += 3 * 86_400; } }
            if up && !coming.is_empty() && (!wild || r.n(2) == 0) { let id = coming.remove(0); log.push(format!("{round}: the adapter comes back to {id}")); if round >= went + 6 || core.chats.lock().unwrap().get(&id).is_some_and(|c| c.early) || !rows(&app).iter().any(|x| x.chat == id && matches!(x.state.as_str(), "working" | "waiting")) { pooled.insert(id.clone(), round); } core.back(&id); back.insert(id); }
            for (is, n) in [(&core.mute, 12), (&core.sick, 12), (&core.broken, 4), (&core.refuses, 4), (&core.drops, 9)] { if is.load(Ordering::Relaxed) && (!wild || r.n(n) == 0) { is.store(false, Ordering::Relaxed); } }
            if hub_is.starts_with('u') && (!wild || r.n(4) == 0) { hub_is = "running"; }
            if !core.budgets.lock().unwrap().is_null() && (!wild || r.n(5) == 0) { *core.budgets.lock().unwrap() = Value::Null; }
            for id in ids(&core, &|c| c.tui) { if !wild || r.n(6) == 0 { core.terminal(&id, false); } }
            if !core.down.load(Ordering::Relaxed) {
                for id in core.ids("starting") { if wild && (hangs.contains(&id) || r.n(40) == 0) { hangs.insert(id); } else if !wild || r.n(2) == 0 { if core.broken.load(Ordering::Relaxed) || core.refuses.load(Ordering::Relaxed) { died.insert(id.clone()); } core.up(&id); } }
                helped.retain(|id| core.chats.lock().unwrap().get(id).is_some_and(|c| c.alive && !c.events.iter().rev().take_while(|e| !e["content"].to_string().contains("\"he-")).any(|e| e["kind"] == "spawn"))); for id in helped.clone() { if !wild || r.n(3) == 0 { core.helper_done(&id, "Helper: done."); helped.remove(&id); } }
                for id in core.ids("waiting") { if !wild || r.n(3) == 0 { core.with(&id, |c| { c.status = "working".into(); c.pending.clear(); }); } }
                // (what goes on by itself: a helper's report, the first answer of the turn that follows it)
                for id in ids(&core, &|c| c.alive && c.status == "idle" && c.itself) { if !wild || r.n(3) == 0 { core.speaks(&id); } }
                for id in ids(&core, &|c| c.alive && matches!(c.status.as_str(), "idle" | "working") && !c.itself && !c.tasks.is_empty()) { if !wild || r.n(3) == 0 { core.reports(&id); } }
                for id in core.ids("working") {
                    // (one on Codex leaves its helper at work, and nobody says so)
                    if wild && core.with(&id, |c| c.is("codex")) && !helped.contains(&id) && r.n(5) == 0 { core.leaves(&id, "ok, a helper does the rest.\n\nANSWER: yes"); if core.with(&id, |c| c.status == "idle") { if rows(&app).iter().any(|x| x.chat == id && matches!(x.state.as_str(), "working" | "waiting" | "paused")) { apart.remove(&id); } else { apart.insert(id.clone()); } helped.insert(id); } continue }
                    match if wild { r.n(16) } else { 4 } {
                        0 => core.ask(&id), 1 => core.fail(&id, "API Error: 529 overloaded"), 2 => { core.fail(&id, "API Error: 429 usage limit"); let holds = [0, 900, 8000][r.n(3)]; core.with(&id, |c| { c.limit = true; c.resets = now + holds; }) }, 3 => core.fail(&id, "invalid request 400"),
                        4 => core.answer(&id, &format!("ok, done.{}\n\nANSWER: yes", signed(&core, &id))), 5 => core.answer(&id, &format!("bad.{}\nANSWER: no", signed(&core, &id))), 6 => core.answer(&id, &format!("fine{}", signed(&core, &id))), 7 => core.answer(&id, "x\nSTEP FAILED: because"), 8 => core.stopped(&id), 9 => core.answer(&id, ""), 10 | 11 => { let k = 1 + r.n(2); if core.with(&id, |c| c.tasks.is_empty() && c.queued.is_empty() && !c.is("codex")) { core.helps(&id, k); } } _ => {}
                    }
                }
            }
            for mut j in app.store.outbox_pending("ch_test").unwrap() { j.status = if wild && r.n(6) == 0 { j.error = Some("403".into()); "failed".into() } else { "sent".into() }; app.store.outbox_put(&j).unwrap(); }
            hub_sees(&app, &core, hub_is);
            // the owner
            if !wild || r.n(4) == 0 {
                let h = flowrun::load(&app, "fl_1", 1);
                if let Some(h) = h {
                    let cur: Vec<Row> = h.rows.iter().fold(HashMap::new(), |mut m: HashMap<String, Row>, x| { m.insert(x.step.clone(), x.clone()); m }).into_values().collect();
                    let mut open: Vec<(Row, Vec<&str>)> = cur.into_iter().map(|x| { let c = flowrun::can(&h, &x); (x, c) }).filter(|(_, c)| !c.is_empty()).collect();
                    open.sort_by(|a, b| a.0.step.cmp(&b.0.step));
                    if !open.is_empty() {
                        let (x, c) = &open[r.n(open.len())];
                        let what = if wild { c[r.n(c.len())] } else { c[0] };
                        // (somebody must end it: no more rounds for ever — on, where a way leads on, or it is enough)
                        let what = if !wild && what == "rounds" { c.last().copied().unwrap() } else { what };
                        if !wild && what == "rounds" { log.push(format!("{round}: the owner has had enough of rounds")); stopped = true; flowrun::stop(&app, "fl_1", 1, now).unwrap(); continue }
                        if what == "take" {
                            let a = app.clone();
                            let took = tokio::select! { t = flowrun::take(&a, "fl_1", 1, &x.step, x.since, now) => t, _ = core.killed.notified() => { app = crate::ids::tests::reopen(&app); hub_sees(&app, &core, hub_is); Err("workspace_away") } };
                            match took { Ok(()) => log.push(format!("{round}: the owner takes the answer of {}", x.step)), Err(w) => if !matches!(w, "nothing" | "busy" | "workspace_away" | "workspace_stopped" | "lost") { return Err(format!("seed {seed}: take: {w}")) } }
                        } else {
                            let ok = flowrun::answer(&app, "fl_1", 1, &x.step, what, x.since, "not so", 100.0, None, now).map_err(|e| format!("{e:#}"))?;
                            if !ok { return Err(format!("seed {seed}: {what} of {} was in `can` and refused", x.step)) }
                            if flowrun::answer(&app, "fl_1", 1, &x.step, what, x.since, "not so", 100.0, None, now).map_err(|e| format!("{e:#}"))? { return Err(format!("seed {seed}: the second press of {what} was taken")) }
                            log.push(format!("{round}: the owner: {what} {}", x.step));
                        }
                    }
                }
            }
            now += [10, 10, 10, 70, 400, 2000][r.n(6)]; core.clock.store(now, Ordering::Relaxed);
        }
        let end = run_state(&app); WIDE.fetch_add(both as usize, Ordering::Relaxed); ROUND[0].fetch_add(went_back as usize, Ordering::Relaxed); ROUND[1].fetch_add((rows(&app).iter().any(|r| r.why == "rounds") || app.store.read(|c| flows::run_of(c, "fl_1", 1)).unwrap().unwrap().why == "rounds") as usize, Ordering::Relaxed);
        rounds_are_sound(&app).map_err(|e| format!("seed {seed}: {e}\n{}", log.join("\n")))?;
        // every chat that is still there has as many messages of ours as tries were given in it
        let all = rows(&app);
        // (a try given up while nobody could say whether its message had come may have one more)
        let odd: Vec<String> = core.chats.lock().unwrap().iter().filter_map(|(id, c)| { let of = |stage| all.iter().filter(|x| x.stage == stage && x.chat == *id).count(); let (given, ours) = (of(2), c.prompts.iter().filter(|p| p.contains("(run 1, step ") && !p.starts_with("Another way.")).count()); (!(given..=given + of(1) + c.dropped).contains(&ours)).then(|| format!("{id}: {given} tries, {ours} messages")) }).collect();
        // … and no chat was paid more than its bill says, whatever became of the messages (the owner's own turns may be missing in the sum)
        let dear: Vec<String> = core.chats.lock().unwrap().iter().filter_map(|(id, c)| { let paid: f64 = all.iter().filter(|x| x.chat == *id).map(|x| x.cost_usd).sum(); (paid > c.cost + 1e-6).then(|| format!("{id}: {paid} of {}", c.cost)) }).collect();
        // … and nobody was told to go on with a task he had never been given
        let bare: Vec<String> = core.chats.lock().unwrap().iter().filter(|(id, _)| !edited.contains(*id) && !his.contains(*id)).filter_map(|(id, c)| { let first = c.events.iter().find(|e| e["kind"] == "user" && e["content"].to_string().contains("(run 1, step "))?; (!first["content"].to_string().contains("task ")).then(|| format!("{id}: {first}")) }).collect();
        // (the workspace is back: what is owed to its chats is done then, and what an engine does by itself is seen)
        for is in [&core.down, &core.mute, &core.sick, &core.broken, &core.refuses] { is.store(false, Ordering::Relaxed); } *core.fault.lock().unwrap() = None; core.lingers.store(0, Ordering::Relaxed); core.die(); core.catches_up();
        for _ in 0..2 { for id in core.ids("starting") { core.up(&id); } let own: Vec<String> = core.chats.lock().unwrap().iter().filter(|(_, c)| c.alive && c.itself).map(|(i, _)| i.clone()).collect(); for id in own { core.speaks(&id); } hub_sees(&app, &core, "running"); flowrun::stops(&app, now + 60).await; }
        // (a chat whose id was lost before the owner stopped the run is not looked for, and one is not found in a list that is torn: it has no task and does nothing. Nor does one the adapter brings back after its stop
        // was paid — there was no process to stop then —, or the pool, for a turn that was over before anybody saw it. And one brought back to the owner's own words is his)
        let idle = |c: &Chat| c.status == "idle" && (c.held || c.queued.is_empty()) && c.tasks.is_empty() && !c.itself || c.events.iter().rfind(|e| e["kind"] == "user").is_some_and(|e| !e["content"].to_string().contains("(run 1, step "));
        let alive = core.chats.lock().unwrap().iter().filter(|(id, c)| c.alive && !his.contains(*id) && !((stopped || core.unlisted.load(Ordering::Relaxed)) && c.prompts.is_empty()) && !(back.contains(*id) && idle(c))).count();
        let _ = std::fs::remove_dir_all(dir);
        if end == "open" { return Err(format!("seed {seed}: never ended: {:?}\n{}", st(&app), log[log.len().saturating_sub(12)..].join("\n"))) }
        if !odd.is_empty() || !dear.is_empty() || !bare.is_empty() { return Err(format!("seed {seed}: {odd:?} {dear:?} {bare:?}: {:?}\n{}\n{}", st(&app), log.join("\n"), odd.iter().chain(&dear).chain(&bare).map(|o| tail(&core, o.split(':').next().unwrap_or(""))).collect::<Vec<_>>().join("\n"))) }
        if alive > 0 { return Err(format!("seed {seed}: {alive} processes left: {:?}\n{}", st(&app), log.join("\n"))) }
        Ok(end)
    }

    /// Any scheme, any end of its turns, the owner at the buttons, the adapter, the workspace, the service and single requests failing.
    #[tokio::test(flavor = "multi_thread")]
    async fn any_life_of_a_run_comes_to_an_end() {
        let from: u64 = std::env::var("SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
        let count: u64 = std::env::var("LIVES").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
        // (by themselves few, and few at once: the older tests that run beside them go by the clock. One that goes round takes some seconds by itself, and ten times that on a machine that builds something else)
        let (sem, long) = (Arc::new(tokio::sync::Semaphore::new(if count > 60 { 48 } else { 4 })), if count > 60 { 600 } else { 300 });
        let mut set = tokio::task::JoinSet::new();
        for k in from..from + count { let sem = sem.clone(); set.spawn(async move { let _p = sem.acquire().await; match tokio::time::timeout(std::time::Duration::from_secs(long), life(k)).await { Ok(r) => r, Err(_) => Err(format!("seed {k}: hangs")) } }); }
        let mut bad = Vec::new();
        while let Some(r) = set.join_next().await { if let Err(e) = r.unwrap() { bad.push(e); } }
        bad.sort();
        if std::env::var("EDGES").is_ok_and(|e| !e.is_empty()) { for (e, n) in EDGES.lock().unwrap().iter() { println!("EDGE {n:>6}  {e}"); } println!("EDGE most requests in a pass: {}", MOST.load(Ordering::Relaxed)); println!("EDGE two agents ready at once: in {} lives of {count}", WIDE.load(Ordering::Relaxed)); println!("EDGE lives that went round: {}, whose rounds were used up: {}, the deepest round: {}", ROUND[0].load(Ordering::Relaxed), ROUND[1].load(Ordering::Relaxed), ROUND[2].load(Ordering::Relaxed)); }
        assert!(bad.is_empty(), "{} of {count}\n{}", bad.len(), bad.iter().take(6).cloned().collect::<Vec<_>>().join("\n\n"));
    }

    /// The host's table of rights is the adapter's own of its workers.
    #[test]
    fn the_table_of_rights_is_the_adapters() {
        let src = include_str!("../../agentd/src/bots.rs");
        let table = &src[src.find("pub const WORKER_MODES").unwrap()..]; let table = &table[..table.find("\n];").unwrap()];
        let re = regex::Regex::new(r#"WorkerMode \{ engine: "(\w+)", choice: "(\w+)", mode: (?:None|Some\("(\w+)"\)), checks: Checks::(\w+)"#).unwrap();
        let theirs: Vec<(String, String, Option<String>, String)> = re.captures_iter(table).map(|c| (c[1].to_string(), c[2].replace("default", "ask"), c.get(3).map(|m| m.as_str().to_string()), c[4].to_string())).collect();
        let mut ours: Vec<(String, String, Option<String>, String)> = cloudos_shared::flow::RIGHTS.iter().flat_map(|(e, ask, auto)| [("ask", ask), ("auto", auto)].map(|(m, r)| (e.to_string(), m.to_string(), r.0.map(str::to_string), format!("{:?}", r.1)))).collect();
        let mut theirs2 = theirs.clone(); theirs2.sort(); ours.sort();
        assert_eq!((theirs.len(), theirs2), (12, ours));
    }

    fn runs(app: &App) -> Vec<String> { app.store.read(|c| flows::runs_of(c, "flow = 'fl_1' ORDER BY n", &[])).unwrap().into_iter().map(|r| format!("{} {}{} {}", r.n, r.state, if r.why.is_empty() { String::new() } else { format!("/{}", r.why) }, r.started_at - T)).collect() }
    /// Every minute once, a skip told once, nothing of a minute that passed before the switch.
    #[tokio::test]
    async fn a_schedule_starts_once_a_minute_and_skips_in_one_row() {
        let (app, core, dir) = world().await;
        let day = 86_400;
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap();
        // T is 03:00 in Berlin
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start", "how": "schedule", "cron": "0 3 * * *" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0));
        app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1, cron = '0 3 * * *', minute = ?1", rusqlite::params![T / 60])?; Ok(()) }).unwrap();
        flowrun::schedule(&app, T + 5).await; assert!(runs(&app).is_empty(), "switched on in this very minute");
        // two who saw the minute due at once
        app.store.tx(|c| { c.execute("INSERT INTO flows (id, workspace, name, enabled, cron, minute, updated_at, graph) SELECT 'fl_2', workspace, name, 1, cron, 1, 1, graph FROM flows", [])?; Ok(()) }).unwrap();
        let at = || flowrun::start(&app, "fl_2", How::Minute { fired: 7, looked: 7, missed: false }, None, T).unwrap(); assert_eq!((at(), at()), (Began::Run(1), Began::Nothing)); assert!(flowrun::remove(&app, "fl_2").unwrap());
        flowrun::schedule(&app, T + day).await; flowrun::schedule(&app, T + day + 20).await; flowrun::schedule(&app, T + day + 70).await;
        assert_eq!(runs(&app), [format!("1 open {day}")]);
        for d in 2..4 { flowrun::schedule(&app, T + d * day + 3).await; }
        assert_eq!(runs(&app), [format!("1 open {day}"), format!("2 skipped/running {}", 3 * day + 3)], "the same skip moves");
        flowrun::stop(&app, "fl_1", 1, T + 3 * day + 10).unwrap();
        seen_by_hub(&app, "stopped"); flowrun::schedule(&app, T + 4 * day).await;
        seen_by_hub(&app, "running"); flowrun::schedule(&app, T + 5 * day + 3 * 3600).await;
        assert_eq!(runs(&app)[2..], [format!("3 skipped/workspace_stopped {}", 4 * day), format!("4 skipped/missed {}", 5 * day + 3 * 3600)]);
        flowrun::schedule(&app, T + 6 * day + 3600).await;
        assert_eq!(runs(&app)[4], format!("5 open {}", 6 * day + 3600), "an hour late is caught up");
        drop(core); let _ = std::fs::remove_dir_all(dir);
    }

    /// A step's chat ends without a word on the phone, in the channels and in "Inbox", asks for a permission as any; a routine's run and
    /// the owner's chat beside it are told as they were.
    #[tokio::test]
    async fn a_steps_chat_is_silent_and_the_others_speak_as_before() {
        let (app, _core, dir) = world().await;
        let ch = crate::channels::queue_for_tests(&app);
        app.store.put_run(&crate::routines::Run { id: "r1".into(), routine: Some("rt".into()), agent: "ag".into(), agent_name: "a".into(), project: "ws".into(), session: Some("routine".into()), trigger: "schedule".into(), status: "running".into(), ..Default::default() }).unwrap();
        app.hub.flow_chat("ws", "step", Some(json!({ "flow": "fl_1", "run": 1, "step": "s2" })));
        let frame = |st: &str, n: u64| { let list: Vec<Value> = ["step", "own", "routine", "liar"].iter().map(|id| { let id = *id; let mut v = json!({ "id": id, "title": id, "status": st, "alive": true, "last_text": "ready", "last_seq": n, "loud_ends": if st == "working" { n } else { n + 1 }, "pending": 1 }); if id == "liar" { v["flow"] = json!({ "flow": "x" }); } v }).collect(); json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string() };
        let mut last = None;
        for (st, n) in [("working", 1), ("idle", 1), ("working", 3), ("error", 3)] {
            crate::hub::take_in(&app, "ws", &frame(st, n), &mut last);
            // (what the hub does at every change, hub.rs `derive_once`, but the task that tells the channels is waited for)
            let now = app.hub.snapshot()["projects"].as_array().unwrap().clone(); let inbox = crate::api::inbox_from(&app, &now, &json!({})).await;
            crate::channels::rig::snapshot(&app, &now, &inbox).await; crate::push::on_snapshot(&app, &now, &json!({}), &inbox).await;
        }
        let rec = |id: &str| app.hub.snapshot()["projects"][0]["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["flow"].clone();
        assert_eq!((rec("step")["step"].clone(), rec("own"), rec("liar")), (json!("s2"), Value::Null, Value::Null), "the mark is the service's own");
        let pushed: Vec<String> = app.push.sent.lock().unwrap().iter().map(|p| p["title"].as_str().unwrap_or("").to_string()).collect();
        assert_eq!(pushed.iter().filter(|t| t.starts_with("step")).count(), 0, "{pushed:?}");
        for who in ["own", "routine", "liar"] { assert!(pushed.iter().filter(|t| t.starts_with(who)).count() > 0, "{who}: {pushed:?}"); }
        let lines: Vec<String> = app.store.outbox_pending(&ch).unwrap().into_iter().flat_map(|j| std::iter::once(j.msg.title).chain(j.msg.notes)).collect();
        assert!(lines.iter().any(|l| l.contains("own")) && !lines.iter().any(|l| l.contains("step") || l.contains("routine")), "{lines:?}");
        let inbox = crate::api::inbox_from(&app, app.hub.snapshot()["projects"].as_array().unwrap(), &json!({})).await;
        let ids = |k: &str| inbox[k].as_array().unwrap().iter().map(|x| x["session"]["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(ids("failed"), ["own", "routine", "liar"]);
        crate::hub::take_in(&app, "ws", &frame("waiting", 4), &mut last);
        let inbox = crate::api::inbox_from(&app, app.hub.snapshot()["projects"].as_array().unwrap(), &json!({})).await;
        assert_eq!(inbox["waiting"].as_array().unwrap().len(), 4, "a request for a permission is everybody's");
        // … and that of a step lives for three days at the push service: a run may stand at it while the phone is off
        let seen: Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>> = Default::default(); let base = crate::push::tests::mock_push(seen.clone()).await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap(); app.push.sent.lock().unwrap().clear();
        let ask = |id: &str, mark: Value| { let mut s = json!({ "id": id, "title": id }); if !mark.is_null() { s["flow"] = mark; } json!({ "project": "ws", "session": s, "pending": [{ "request_id": format!("rq-{id}"), "tool_name": "Bash", "input": { "command": "make" } }] }) };
        crate::push::on_snapshot(&app, app.hub.snapshot()["projects"].as_array().unwrap(), &json!({}), &json!({ "waiting": [ask("step", json!({ "flow": "fl_1" })), ask("own", Value::Null)] })).await; let life = seen.lock().unwrap().iter().map(|s| s.1["ttl"].clone()).collect::<Vec<_>>(); assert_eq!((life, app.push.sent.lock().unwrap().iter().map(|p| p.get("keep").cloned()).collect::<Vec<_>>()), (vec!["259200".to_string(), "21600".into()], vec![Some(json!(true)), None]));
        let _ = std::fs::remove_dir_all(dir);
    }

    async fn one(limits: (f64, f64)) -> (Arc<App>, Arc<Core>, std::path::PathBuf, String) {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s2", "s3", "")]), limits);
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); flowrun::advance(&app, "fl_1", 1, T).await;
        let chat = cur(&app, "s2").unwrap().chat;
        (app, core, dir, chat)
    }
    async fn go(app: &Arc<App>, at: i64) -> String { flowrun::advance(app, "fl_1", 1, T + at).await; let r = cur(app, "s2").unwrap(); format!("{}{}#{}", r.state, if r.why.is_empty() { String::new() } else { format!("/{}", r.why) }, r.attempt) }
    async fn owner_says(core: &Arc<Core>, app: &App, chat: &str, text: &str) { if !core.with(chat, |c| c.alive) { crate::flowchat::resume(app, "ws", chat).await.unwrap(); } crate::flowchat::say(app, "ws", chat, text).await.unwrap(); }

    #[tokio::test]
    async fn the_owner_and_the_pool_in_the_chat_of_a_step() {
        // the owner writes while the agent works: the answer is the one the chat comes to rest with
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        owner_says(&core, &app, &c, "and the docs").await;
        core.answer(&c, "first"); assert_eq!(go(&app, 10).await, "working#1", "another turn runs");
        core.answer(&c, "both"); go(&app, 20).await; assert_eq!(go(&app, 22).await, "done#1");
        assert!(core.with(&cur(&app, "s3").unwrap().chat, |x| x.prompts[0].contains("both") && !x.prompts[0].contains("first")));
        let _ = std::fs::remove_dir_all(dir);
        // the step failed, the owner brings it to an end by hand and takes the answer
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.fail(&c, "invalid request 400"); assert_eq!(go(&app, 10).await, "failed/error#1");
        let since = cur(&app, "s2").unwrap().since;
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 11).await, Err("nothing"));
        owner_says(&core, &app, &c, "try so").await;
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 12).await, Err("busy"));
        // (nor while a sub-agent of it is at work, or its report is being answered)
        core.helps(&c, 1); assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 13).await, Err("busy"));
        core.reports(&c); assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 14).await, Err("busy")); core.speaks(&c);
        core.answer(&c, "by hand"); assert_eq!(go(&app, 20).await, "failed/error#1", "a failed step is not judged again by itself");
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 21).await, Ok(()));
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 21).await, Err("late"));
        assert_eq!(go(&app, 22).await, "done/owner#1");
        assert!(core.with(&cur(&app, "s3").unwrap().chat, |x| x.prompts[0].contains("by hand")));
        let _ = std::fs::remove_dir_all(dir);
        // the pool takes the chat over: within the looks, and later, while the step stands
        for late in [false, true] {
            let (app, core, dir, c) = one((0.0, 0.0)).await;
            core.fail(&c, "429 usage limit"); assert_eq!(go(&app, 10).await, "working#1");
            if late { assert_eq!(go(&app, 101).await, "paused/limit#1"); }
            core.pool(&c);
            if late { assert_eq!((go(&app, 200).await.as_str(), go(&app, 402).await.as_str()), ("paused/limit#1", "working#1"), "the same try goes on"); } else { assert_eq!(go(&app, 60).await, "working#1"); }
            core.answer(&c, "done after all"); assert_eq!(go(&app, 500).await, "done#1");
            let _ = std::fs::remove_dir_all(dir);
        }
        // the run is over: what the owner asks in the chat of its step is his, nothing stops it; a turn of ours the pool has brought back is stopped
        for his in [true, false] {
            let (app, core, dir, c) = one((0.0, 0.0)).await;
            assert!(flowrun::stop(&app, "fl_1", 1, T + 5).unwrap()); flowrun::stops(&app, T + 6).await; assert!(core.ids("working").is_empty());
            if his { owner_says(&core, &app, &c, "why so?").await; } else { core.pool(&c); } assert_eq!(core.ids("working"), [c.clone()]);
            hub_sees(&app, &core, "running"); flowrun::stops(&app, T + 40).await; assert_eq!(core.with(&c, |x| x.alive), his);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    /// A limit that holds for three hours. The next try is given to the same chat, whose engine is still coming up, so its message goes into the queue — and there the
    /// adapter holds it till the reset (agentd botlimit.rs `queue_until`). Nobody works meanwhile, and the step says so: it stands at the limit until then, its two
    /// hours do not run out in that wait, an agent of another way may have the turn; when the limit is over the same try goes on by itself, its message given once.
    #[tokio::test]
    async fn a_try_whose_message_the_limit_holds_is_no_work() {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s1", "s3", "")]), (0.0, 0.0));
        let at = |s: i64| core.clock.store(T + s, Ordering::Relaxed);
        at(0); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await;
        let c = cur(&app, "s2").unwrap().chat;
        const RESET: i64 = 3 * 3600;
        core.fail(&c, "429 usage limit"); core.with(&c, |c| { c.limit = true; c.resets = T + RESET; });
        pass(&app, 10).await; assert_eq!(pass(&app, 101).await[1], "s2:paused/limit#1");
        core.slow.store(true, Ordering::Relaxed);
        at(402); assert_eq!(pass(&app, 402).await[1], "s2:working#2"); core.up(&c);
        assert_eq!(core.with(&c, |c| (c.status.clone(), c.queued.len())), ("idle".to_string(), 1), "the adapter holds the message");
        core.slow.store(false, Ordering::Relaxed);
        at(412); assert_eq!(pass(&app, 412).await[1], "s2:paused/limit#2", "nobody works");
        let r = cur(&app, "s2").unwrap(); assert!(r.next_at.is_some_and(|n| (T + RESET..T + RESET + 120).contains(&n)), "until the reset: {:?}", r.next_at.map(|n| n - T));
        // the other way goes on once the pool is not waited for any more, and is done long before
        at(800); assert_eq!(pass(&app, 800).await[1..], ["s2:paused/limit#2", "s3:working#1"]); core.answer(&cur(&app, "s3").unwrap().chat, "ok");
        at(810); pass(&app, 810).await; at(820); assert_eq!(pass(&app, 820).await[2], "s3:done#1");
        for s in (900..RESET).step_by(300) { at(s); assert_eq!(pass(&app, s).await[1], "s2:paused/limit#2", "{s}"); }
        at(RESET + 15); core.tick(); assert_eq!(core.with(&c, |c| (c.status.clone(), c.queued.len())), ("working".to_string(), 0));
        at(RESET + 130); assert_eq!(pass(&app, RESET + 130).await[1], "s2:working#2"); core.answer(&c, "done");
        for s in [140, 150] { at(RESET + s); pass(&app, RESET + s).await; }
        assert_eq!((st(&app)[1].as_str(), core.with(&c, |c| c.prompts.len())), ("s2:done#2", 2));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test]
    async fn what_runs_in_the_background_and_two_hours() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, "served"); core.with(&c, |x| x.tasks = vec![json!({ "task_type": "local_bash" })]);
        assert_eq!((go(&app, 10).await.as_str(), go(&app, 300).await.as_str(), go(&app, 311).await.as_str()), ("working#1", "working#1", "done#1"), "a command left running holds the step five minutes");
        let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, "wait for my helpers"); core.with(&c, |x| x.tasks = vec![json!({ "task_type": "local_bash", "workflow_name": "review" }), json!({ "task_type": "local_bash", "workflow_name": null })]);
        assert_eq!((go(&app, 600).await.as_str(), go(&app, 950).await.as_str()), ("working#1", "working#1")); core.with(&c, |x| x.tasks = vec![json!({ "task_type": "local_agent" })]);
        let mut at = 950; let mut st = String::new();
        while at < 9000 { at += 60; st = go(&app, at).await; if st != "working#1" { break } }
        assert_eq!((st.as_str(), at), ("failed/time#1", 8030), "two hours of work: the ten minutes nobody looked at count as one"); assert!(core.with(&c, |x| !x.alive));
        let _ = std::fs::remove_dir_all(dir);
        // a service that stood still for a day has not worked for a day
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        assert_eq!(go(&app, 86_400).await, "working#1"); assert_eq!(cur(&app, "s2").unwrap().worked_s, 60);
        core.answer(&c, "ok"); assert_eq!(go(&app, 86_410).await, "done#1");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The clock of a step that works goes on between two looks of the loop, in every answer that has it: a second device shows what the first one shows, not what the last look wrote. It adds no more than a look may, nothing while the owner
    /// is waited for or the workspace is away, and takes nothing back; and nothing is written for it.
    #[tokio::test]
    async fn the_clock_of_a_step_goes_on_between_two_looks() {
        // (the routes go by the clock on the wall. `is` — so many seconds by the row, and between 40 and 59 more: the last look was forty seconds ago, and a busy machine has time to ask)
        let t = chrono::Utc::now().timestamp(); let clocks = |app: &Arc<App>| { let app = app.clone(); async move {
            let (_, o) = call(&app, "GET", "flows/fl_1/runs/1", None).await; let mut all = vec![o["run"]["worked_s"].clone(), o["steps"][1]["worked_s"].clone()]; for (path, at) in [("flows/fl_1/runs/1/steps/s2", "/step"), ("flows/fl_1/runs", "/runs/0"), ("flows/fl_1", "/last"), ("flows", "/flows/0/last")] { all.push(call(&app, "GET", path, None).await.1.pointer(at).unwrap()["worked_s"].clone()); }
            all.iter().map(|x| x.as_i64().unwrap()).collect::<Vec<_>>() } }; let is = |all: Vec<i64>, row: i64, more: bool| assert!(all.len() == 6 && all.iter().all(|x| if more { (row + 40..row + 60).contains(x) } else { *x == row }), "{all:?}, not {row}{}", if more { " and forty seconds" } else { "" });
        let world = |from: i64| async move { let (app, core, dir) = world().await; put_flow(&app, &graph(vec![start_step(), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, from).unwrap(); flowrun::advance(&app, "fl_1", 1, from).await; let c = cur(&app, "s2").unwrap().chat; (app, core, dir, c) };
        let (app, core, dir, c) = world(t - 5000).await; is(clocks(&app).await, 60, false); assert_eq!(cur(&app, "s2").unwrap().worked_s, 0, "nothing is written, and a service that stood still has not worked");
        flowrun::advance(&app, "fl_1", 1, t - 40).await; is(clocks(&app).await, 60, true); assert_eq!(cur(&app, "s2").unwrap().worked_s, 60);
        // away: by the hub's word, or since a look brought nothing; and back again
        seen_by_hub(&app, "stopped"); is(clocks(&app).await, 60, false); seen_by_hub(&app, "unknown: silent"); is(clocks(&app).await, 60, true); seen_by_hub(&app, "running");
        core.mute.store(true, Ordering::Relaxed); flowrun::advance(&app, "fl_1", 1, t).await; assert_eq!(st(&app)[1], "s2:working#1"); is(clocks(&app).await, 60, false); core.mute.store(false, Ordering::Relaxed);
        // its end is seen, and not written before its process is known to be stopped: the clock does not go back
        core.answer(&c, "Done."); fault_in(&core, 3, Fault::DeafBefore); flowrun::advance(&app, "fl_1", 1, t).await; assert!(core.fault.lock().unwrap().is_none()); assert_eq!((st(&app)[1].as_str(), cur(&app, "s2").unwrap().worked_s), ("s2:working#1", 60)); is(clocks(&app).await, 100, false);
        flowrun::advance(&app, "fl_1", 1, t).await; assert_eq!((st(&app)[1].as_str(), cur(&app, "s2").unwrap().worked_s), ("s2:done#1", 100)); is(clocks(&app).await, 100, false); let _ = std::fs::remove_dir_all(dir);
        // it asks for a permission: his time is no work
        let (app, core, dir, c) = world(t - 100).await; core.ask(&c); flowrun::advance(&app, "fl_1", 1, t - 40).await; assert_eq!(st(&app)[1], "s2:waiting/permission#1"); is(clocks(&app).await, 60, false); let _ = std::fs::remove_dir_all(dir);
        // it stood before it began, and begins now: until it has its task it does not work
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x")], &[("s1", "s2", "")], |_| ()).await; seen_by_hub(&app, "stopped"); pass(&app, 0).await; seen_by_hub(&app, "running"); let seen = Arc::new(Mutex::new(None));
        { let (a, seen) = (app.clone(), seen.clone()); *core.meanwhile.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + 3, Box::new(move || { let r = cur(&a, "s2").unwrap(); *seen.lock().unwrap() = Some((r.state.clone(), r.stage, flowrun::worked(&a, "ws", "fl_1", 1, &r, T + 95))); }))); }
        assert_eq!(pass(&app, 70).await[1], "s2:working#1"); assert_eq!(seen.lock().unwrap().take(), Some(("working".to_string(), 1, 0)), "{:?}", core.hits.lock().unwrap()); assert_eq!(flowrun::worked(&app, "ws", "fl_1", 1, &cur(&app, "s2").unwrap(), T + 95), 25); let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test]
    async fn money_holds_the_next_step_and_a_deleted_workflow_leaves_nothing_at_work() {
        let (app, core, dir, c) = one((0.2, 0.0)).await;
        core.answer(&c, "0.25 spent"); go(&app, 10).await;
        assert_eq!(st(&app)[2], "s3:waiting/money#1");
        let since = cur(&app, "s3").unwrap().since;
        assert!(flowrun::answer(&app, "fl_1", 1, "s3", "more", since, "", 0.01, None, T + 20).unwrap()); go(&app, 21).await;
        assert_eq!(st(&app)[2], "s3:waiting/money#1", "not enough: it asks again");
        assert!(cur(&app, "s3").unwrap().since > since);
        app.store.tx(|c| { c.execute("UPDATE flows SET limit_run_usd = 0", [])?; Ok(()) }).unwrap(); go(&app, 30).await;
        assert_eq!(st(&app)[2], "s3:working#1", "the limit is taken away in “⋯”");
        assert!(flowrun::remove(&app, "fl_1").unwrap() && !flowrun::remove(&app, "fl_1").unwrap());
        flowrun::advance(&app, "fl_1", 1, T + 41).await; flowrun::stops(&app, T).await;
        assert!(core.chats.lock().unwrap().values().all(|c| !c.alive));
        assert_eq!(app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM flow_chats", [], |r| r.get::<_, i64>(0))?)).unwrap(), 2);
        let h = 3600;
        assert_eq!([(None, 0), (Some(0), h), (Some(0), 12 * h), (Some(12 * h), 35 * h), (Some(12 * h), 36 * h), (Some(36 * h), 60 * h)].map(|(t, n)| flowrun::tell_again(0, t, n)), [true, false, true, false, true, true]);
        let _ = std::fs::remove_dir_all(dir);
    }
    // ---- what the page and the phone get ----

    /// Every value of a JSON by its place and kind; null and an empty list say nothing of theirs.
    fn shape(v: &Value, at: &str, out: &mut BTreeMap<String, String>) {
        let kind = match v { Value::Null => return, Value::Bool(_) => "bool", Value::Number(_) => "number", Value::String(_) => "string", Value::Array(a) => { for x in a { shape(x, &format!("{at}[]"), out); } "list" } Value::Object(o) => { for (k, x) in o { out.entry(format!("{at}.{k}")).or_default(); shape(x, &format!("{at}.{k}"), out); } "object" } };
        out.insert(at.to_string(), kind.to_string());
    }
    fn wire(name: &str) -> Vec<Value> {
        let text = include_str!("flowrig_wire.md");
        let (graph, circle) = (block(text, "Graph")[0].clone(), block(text, "CircleGraph")[0].clone());
        block(text, name).iter().map(|b| serde_json::from_str(&b.replace("GRAPH", &graph).replace("CIRCLE", &circle)).unwrap()).collect()
    }
    fn block(text: &str, name: &str) -> Vec<String> { text.split("```json ").skip(1).filter_map(|b| b.strip_prefix(name)?.strip_prefix('\n').map(|b| b.split("```").next().unwrap().to_string())).collect() }
    /// Our answer says all the format says and nothing else, each value of its kind.
    #[track_caller]
    pub(super) fn like(ours: &Value, name: &str) { like_all(ours, &wire(name), name) }
    #[track_caller]
    fn like_all(ours: &Value, examples: &[Value], name: &str) {
        let (mut a, mut b) = (BTreeMap::new(), BTreeMap::new());
        shape(ours, "", &mut a); for w in examples { shape(w, "", &mut b); }
        // (a place only one side has: a list that is empty there, or null)
        for (k, v) in &a { match b.get(k) { None => { let up = |k: &str| { let i = k.rfind(['.', '[']).unwrap_or(0); k[..i].to_string() }; let mut u = up(k); while !u.is_empty() && !b.contains_key(&u) { u = up(&u); } assert!(u != up(k) || matches!(b.get(&u).map(String::as_str), Some("" | "list")), "{name}: {k} is not in the format"); } Some(w) => assert!(v == w || v.is_empty() || w.is_empty(), "{name}: {k} is {v}, not {w}") } }
        for k in b.keys() { let parent = k[..k.rfind(['.', '[']).unwrap_or(0)].to_string(); assert!(a.contains_key(k) || !a.contains_key(&parent) || a.get(&parent).is_some_and(|p| p.is_empty() || p == "list"), "{name}: {k} is missing"); }
    }
    pub(super) type Ask = (StatusCode, Value);
    pub(super) async fn call(app: &Arc<App>, method: &str, path: &str, body: Option<Value>) -> Ask {
        use axum::response::IntoResponse; use crate::flowapi::At;
        let p = |i: usize| path.split('/').nth(i).unwrap_or("").to_string();
        let (s, b) = (State(app.clone()), Ok(Json(body.unwrap_or(json!({})))));
        let r = match (method, path.split('/').count()) {
            ("GET", 1) => crate::flowapi::list(s).await.into_response(), ("POST", 1) => crate::flowapi::create(s, b).await.into_response(),
            ("GET", 2) => crate::flowapi::get(s, At(p(1))).await.into_response(), ("PUT", 2) => crate::flowapi::save(s, At(p(1)), b).await.into_response(), ("DELETE", 2) => crate::flowapi::delete(s, At(p(1))).await.into_response(),
            ("POST", 3) if p(2) == "hook" => crate::flowapi::hook_make(s, At(p(1))).await.into_response(), ("POST", 4) => crate::flowapi::hook_key(s, At(p(1))).await.into_response(), ("DELETE", 4) => crate::flowapi::hook_unsign(s, At(p(1))).await.into_response(),
            ("POST", 3) => crate::flowapi::start(s, At(p(1)), b).await.into_response(), ("GET", 3) => crate::flowapi::runs(s, At(p(1)), Query(HashMap::new())).await.into_response(),
            ("GET", 4) => crate::flowapi::run(s, At((p(1), p(3)))).await.into_response(), ("POST", 5) => crate::flowapi::stop(s, At((p(1), p(3)))).await.into_response(),
            ("GET", 6) => { let (id, lap) = p(5).split_once("?round=").map(|(i, l)| (i.to_string(), Some(l.to_string()))).unwrap_or((p(5), None)); crate::flowapi::step(s, At((p(1), p(3), id)), Query(lap.into_iter().map(|l| ("round".to_string(), l)).collect())).await.into_response() } _ => crate::flowapi::answer(s, At((p(1), p(3), p(5))), b).await.into_response(),
        };
        let code = r.status();
        (code, crate::i18n::bare(serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 24).await.unwrap()).unwrap_or(Value::Null)))
    }
    /// A workflow made, saved, started and answered over the routes: every answer has the shape of the format.
    #[tokio::test]
    async fn the_answers_have_the_shapes_of_the_wire() {
        let (app, core, dir) = world().await;
        let ch = crate::channels::queue_for_tests(&app);
        let mut scheme = wire("Graph")[0].clone(); scheme["steps"][3]["channel"] = json!(ch); scheme["steps"][4]["account"] = json!("");
        let (c, f) = call(&app, "POST", "flows", Some(json!({ "name": " Nightly\n tests ", "workspace": "ws", "dir": "/apps/api/", "graph": scheme, "enabled": true }))).await;
        assert_eq!((c, &f["rev"], &f["enabled"], &f["name"], &f["dir"], &f["graph"]), (StatusCode::OK, &json!(1), &json!(false), &json!("Nightly tests"), &json!("apps/api"), &scheme));
        like(&f, "Flow");
        let id = f["id"].as_str().unwrap().to_string(); let at = |tail: &str| format!("flows/{id}{tail}");
        let mut frames = app.hub.frames();
        let (_, r) = call(&app, "PUT", &at(""), Some(json!({ "rev": 1, "enabled": true, "limit_run_usd": 5 }))).await;
        assert_eq!((&r["rev"], &r["enabled"], r["next_at"].is_i64(), r.get("graph")), (&json!(2), &json!(true), true, None)); like(&r, "FlowRow");
        like(&frames.recv().await.unwrap(), "FlowFrame");
        let (_, r) = call(&app, "PUT", &at(""), Some(json!({ "rev": 2, "enabled": true, "graph": scheme }))).await;
        assert_eq!((&r["rev"], frames.try_recv().is_err()), (&json!(2), true), "nothing changed: no revision, no frame");
        let (c, r) = call(&app, "PUT", &at(""), Some(json!({ "rev": 1, "name": "x" }))).await;
        assert_eq!((c, &r["why"], &r["flow"]["rev"]), (StatusCode::CONFLICT, &json!("rev"), &json!(2))); like(&r["flow"], "Flow");
        // a run up to its question
        let (c, r) = call(&app, "POST", &at("/start"), Some(json!({ "key": "0b9f3c52-6d1e" }))).await;
        assert_eq!((c, &r["run"]["state"], &r["run"]["step"]["id"]), (StatusCode::OK, &json!("working"), &json!("s2")));
        assert_eq!(call(&app, "POST", &at("/start"), Some(json!({ "key": "0b9f3c52-6d1e" }))).await.1["run"]["n"], json!(1));
        let (c, r) = call(&app, "POST", &at("/start"), Some(json!({ "key": "another-press" }))).await; assert_eq!((c, &r["why"], &r["n"]), (StatusCode::CONFLICT, &json!("running"), &json!(1)));
        let t = chrono::Utc::now().timestamp();
        let go = |n: i64| { let (app, id) = (app.clone(), id.clone()); async move { flowrun::advance(&app, &id, 1, t + n).await } };
        while frames.try_recv().is_ok() {}
        go(1).await; let news = std::iter::from_fn(|| frames.try_recv().ok()).filter(|f| f["kind"] == "flow" && f["run"] == json!(1)).count(); assert_eq!(news, 2, "it works; and its chat is there");
        core.answer(&core.ids("working")[0], "212 passed, 2 failed.\n\nANSWER: no"); go(11).await; core.answer(&core.ids("working")[0], "Repaired both."); go(21).await; go(42).await;
        let (_, r) = call(&app, "GET", &at("/runs/1"), None).await; like(&r, "RunOpen");
        assert_eq!((&r["run"]["state"], &r["run"]["why"], r["run"]["cost_usd"].as_f64(), &r["steps"][5]["can"], &r["steps"][1]["preview"]), (&json!("waiting"), &json!("ask"), Some(0.5), &json!(["allow", "return"]), &json!("212 passed, 2 failed.")));
        like(&call(&app, "GET", &at("/runs"), None).await.1, "RunsList"); like(&call(&app, "GET", "flows", None).await.1, "FlowsList");
        let (_, s) = call(&app, "GET", &at("/runs/1/steps/s6"), None).await; like(&s, "StepOpen");
        assert_eq!((&s["received"][0]["from"]["id"], &s["received"][0]["text"]), (&json!("s5"), &json!("Repaired both.")));
        let cards = crate::flowapi::cards(&app); like(&cards[0], "FlowCard"); assert_eq!((cards.len(), &cards[0]["whole"]), (1, &json!(true)));
        // … and so have the two routes the pages read them by: the records of the steps' chats carry the mark, whatever the workspace says of it
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let base = format!("http://{}/agents/api", l.local_addr().unwrap()); { let r = crate::routes(app.clone()); tokio::spawn(async move { axum::serve(l, r).await.unwrap(); }); }
        let read = |path: &str| { let r = app.http.get(format!("{base}{path}")); async move { r.send().await.unwrap().json::<Value>().await.unwrap() } };
        let inbox = read("/inbox").await; assert_eq!(inbox["flows"].as_array().map(|l| l.len()), Some(1)); like(&inbox["flows"][0], "FlowCard"); assert_eq!(inbox["failed"].as_array().unwrap().len() + inbox["done"].as_array().unwrap().len(), 0, "a step's chat is in no other group");
        let all = read("/workspaces").await; let chats = all["projects"][0]["sessions"].as_array().unwrap().clone(); assert_eq!((chats.len(), chats.iter().filter(|s| s["flow"]["flow"] == json!(id)).count()), (2, 2), "{all}"); like(&chats[0]["flow"], "ChatMark");
        // the answer, and the same press again
        let since = r["run"]["since"].clone();
        let (c, a) = call(&app, "POST", &at("/runs/1/steps/s6/answer"), Some(json!({ "do": "allow", "since": since }))).await; assert_eq!((c, &a["run"]["step"]["id"]), (StatusCode::OK, &json!("s7")));
        let (c, a) = call(&app, "POST", &at("/runs/1/steps/s6/answer"), Some(json!({ "do": "allow", "since": since }))).await; assert_eq!((c, &a["why"], &a["run"]["n"]), (StatusCode::CONFLICT, &json!("late"), &json!(1)));
        let (_, a) = call(&app, "POST", &at("/runs/1/stop"), None).await; assert_eq!((&a["run"]["state"], &a["run"]["open"], &a["steps"][6]["state"]), (&json!("stopped"), &json!(false), &json!("stopped")));
        assert_eq!((call(&app, "DELETE", &at(""), None).await.0, call(&app, "DELETE", &at(""), None).await), (StatusCode::NO_CONTENT, (StatusCode::NOT_FOUND, json!({ "error": "This workflow or run is gone. Go back to the list", "why": "gone" }))));
        // what the page sends in the examples is taken, and each refusal has the fields of its own
        let (new, save, says, no) = (wire("NewFlow"), wire("SaveFlow"), wire("Answer"), wire("Refusal"));
        let (c, f) = call(&app, "POST", "flows", Some(new[0].clone())).await; assert_eq!((c, &f["problems"][0]["code"], &f["problems"][1]["code"]), (StatusCode::OK, &json!("workspace_gone"), &json!("task"))); assert_eq!(f["graph"], new[0]["graph"]); let mut f = f; f["graph"] = scheme.clone(); like(&f, "Flow");
        let id = f["id"].as_str().unwrap().to_string(); let at = |tail: &str| format!("flows/{id}{tail}"); let mut b = save[0].clone(); b["rev"] = json!(1); let (c, r) = call(&app, "PUT", &at(""), Some(b)).await;
        assert_eq!((c, &r["enabled"], &r["limit_run_usd"], &r["start"]["how"]), (StatusCode::OK, &json!(true), &json!(5.0), &json!("schedule")));
        for b in &says { assert_eq!(call(&app, "POST", &at("/runs/14/steps/s6/answer"), Some(b.clone())).await.1["why"], "gone", "it reads, and there is no such run"); }
        let mut long = no[0].clone(); let text = "é".repeat(20_001); long["graph"] = scheme.clone(); long["graph"]["steps"][4]["task"] = json!(text); let (_, r) = call(&app, "PUT", &at(""), Some(json!({ "rev": 2, "graph": long["graph"] }))).await; assert_eq!(r, no[0], "word for word");
        let (_, r) = call(&app, "POST", &at("/start"), Some(json!({ "key": "0b9f3c52-6d1e" }))).await; like_all(&r, &no[1..2], "Refusal: problems");
        app.store.tx(|c| { c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at, graph) VALUES (?1, 14, 'schedule', 'm:1', 1, 'open', 1, ?2)", rusqlite::params![id, graph(vec![json!({ "id": "s1", "kind": "start" }), json!({ "id": "s2", "kind": "ask" })], &[("s1", "s2", "")]).to_string()])?;
            for (s, st, why) in [("s1", "done", ""), ("s2", "waiting", "ask")] { c.execute("INSERT INTO flow_steps (flow, run, step, attempt, state, why, since, begun_at) VALUES (?1, 14, ?2, 1, ?3, ?4, 1, 1)", rusqlite::params![id, s, st, why])?; } c.execute("UPDATE flows SET workspace = 'ws', graph = ?1 WHERE id = ?2", rusqlite::params![graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]).to_string(), id])?; Ok(()) }).unwrap();
        let (_, r) = call(&app, "POST", &at("/start"), Some(json!({ "key": "0b9f3c52-6d1e" }))).await; assert_eq!(r, no[2], "word for word");
        app.hub.flow_chat("ws", "c1", Some(json!({ "flow": id, "run": 14, "step": "s2" }))); let mut last = None; crate::hub::take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": [{ "id": "c1", "title": "t", "status": "idle" }], "ptys": [] }).to_string(), &mut last); like(&app.hub.snapshot()["projects"][0]["sessions"][0]["flow"], "ChatMark");
        // a path that does not read is refused in JSON as well
        for path in ["/flows/%FF", "/flows/%FF/runs", "/flows/fl_1/runs/%FF", "/flows/fl_1/runs/1/steps/%FF"] { let r = app.http.get(format!("{base}{path}")).send().await.unwrap(); assert_eq!((r.status().as_u16(), r.json::<Value>().await.unwrap()["why"].clone()), (404, json!("gone")), "{path}"); }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What is refused, by which word and what beside it; a refusal changes nothing.
    #[tokio::test]
    async fn a_body_is_refused_in_words() {
        let (app, _core, dir) = world().await;
        let one = |task: &str| graph(vec![json!({ "id": "s1", "kind": "start" }), json!({ "id": "s2", "kind": "agent", "engine": "claude", "task": task })], &[("s1", "s2", "")]);
        let new = |g: Value, more: Value| { let mut b = json!({ "name": "x", "workspace": "ws", "dir": "", "graph": g }); for (k, v) in more.as_object().unwrap() { b[k.as_str()] = v.clone(); } b };
        let said = |r: &Ask| (r.0.as_u16(), r.1["why"].as_str().unwrap_or("").to_string(), r.1["field"].as_str().unwrap_or("").to_string(), r.1["step"].as_str().unwrap_or("").to_string());
        let mut bad = one("a"); bad["v"] = json!(3);
        // (what may not be left out: `dir` of a body, the kind of a step, the end an arrow leaves by)
        let without = |at: &str| { let mut g = one("a"); g.pointer_mut(&at[..at.rfind('/').unwrap()]).unwrap().as_object_mut().unwrap().remove(&at[at.rfind('/').unwrap() + 1..]); g };
        for (b, want) in [
            (json!([]), (400, "body", "body", "")), (json!({ "name": "x", "workspace": "ws", "dir": "" }), (400, "body", "graph", "")), (json!({ "name": "x", "workspace": "ws", "graph": one("a") }), (400, "body", "dir", "")),
            (new(without("/steps/1/kind"), json!({})), (400, "graph", "", "")), (new(without("/arrows/0/exit"), json!({})), (400, "graph", "", "")), (new(one("a"), json!({ "name": null })), (400, "body", "name", "")), (new(one("a"), json!({ "limit_day_usd": null })), (400, "body", "limit_day_usd", "")),
            (new(one("a"), json!({ "limit_run_usd": 0.00001 })), (400, "body", "limit_run_usd", "")), (new(one("a"), json!({ "limit_run_usd": 100_000.1 })), (400, "body", "limit_run_usd", "")),
            (new(one("a"), json!({ "workspace": "../x" })), (400, "body", "workspace", "")), (new(one("a"), json!({ "name": " " })), (400, "body", "name", "")),
            (new(one("a"), json!({ "dir": "../x" })), (400, "body", "dir", "")), (new(one("a"), json!({ "limit_run_usd": -1 })), (400, "body", "limit_run_usd", "")), (new(bad, json!({})), (400, "graph", "", "")), (new(one(&"é".repeat(20_001)), json!({})), (400, "too_long", "task", "s2")), (new(one("a"), json!({ "name": "é".repeat(81) })), (400, "too_long", "name", "")),
        ] { let r = call(&app, "POST", "flows", Some(b)).await; assert_eq!(said(&r), (want.0, want.1.into(), want.2.into(), want.3.into()), "{}", r.1); assert!(r.1["error"].as_str().is_some_and(|e| !e.is_empty())); }
        // the phrases of a check: too many of them is not one that is too long
        let checks = |words: Vec<String>| graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), json!({ "id": "s3", "kind": "condition", "by": "words", "words": words })], &[("s1", "s2", ""), ("s2", "s3", "")]);
        for (words, max, says) in [(vec!["ok".to_string(); 21], 20, "Too many: 20 phrases at most"), (vec!["é".repeat(201)], 200, "Too long: 200 characters at most")] { let r = call(&app, "POST", "flows", Some(new(checks(words), json!({})))).await; assert_eq!((said(&r), &r.1["max"], &r.1["error"]), ((400, "too_long".into(), "words".into(), "s3".into()), &json!(max), &json!(says))); }
        // a step of a kind this service does not know may have exits of its own: they are kept as they came — when they are words an arrow can have
        for (exit, want) in [("", 200), ("yes", 200), ("no", 200), ("again", 400)] { let mut g = one("a"); g["steps"].as_array_mut().unwrap().extend([json!({ "id": "s3", "kind": "loop", "rounds": 3 }), agent("s4", "y")]); g["arrows"].as_array_mut().unwrap().extend([json!({ "from": "s2", "to": "s3", "exit": "" }), json!({ "from": "s3", "to": "s4", "exit": exit })]);
            let (c, f) = call(&app, "POST", "flows", Some(new(g.clone(), json!({})))).await; assert_eq!(c.as_u16(), want, "{exit}: {f}"); if want == 200 { assert_eq!(f["graph"], g); assert_eq!(call(&app, "DELETE", &format!("flows/{}", f["id"].as_str().unwrap()), None).await.0, StatusCode::NO_CONTENT); } else { assert_eq!(f["why"], "graph"); } }
        let (_, f) = call(&app, "POST", "flows", Some(new(one(""), json!({})))).await; let id = f["id"].as_str().unwrap().to_string();
        assert_eq!(f["problems"], json!([{ "step": "s2", "name": "", "kind": "agent", "code": "task", "holds": "start" }]));
        // money goes to four places, and a word the format has no limit for is a problem, not a refusal
        let mut odd = one("a"); odd["steps"][1]["engine"] = json!("x".repeat(40)); let (c, r) = call(&app, "PUT", &format!("flows/{id}"), Some(json!({ "rev": 1, "limit_run_usd": 5.123456, "graph": odd }))).await; assert_eq!((c, &r["limit_run_usd"], &r["problems"][0]["code"]), (StatusCode::OK, &json!(5.1235), &json!("engine")));
        for (k, v) in [("dir", Value::Null), ("limit_run_usd", Value::Null), ("enabled", Value::Null)] { let mut b = json!({ "rev": 2 }); b[k] = v; assert_eq!(said(&call(&app, "PUT", &format!("flows/{id}"), Some(b)).await), (400, "body".into(), k.into(), String::new())); }
        call(&app, "PUT", &format!("flows/{id}"), Some(json!({ "rev": 2, "graph": one("") }))).await;
        let (c, r) = call(&app, "POST", &format!("flows/{id}/start"), Some(json!({ "key": "12345678" }))).await;
        assert_eq!((c, &r["why"], &r["error"], &r["problems"]), (StatusCode::CONFLICT, &json!("problems"), &json!("It cannot start: the step “Agent” has no task. Write what to do"), &f["problems"]));
        seen_by_hub(&app, "stopped"); assert_eq!(call(&app, "POST", &format!("flows/{id}/start"), Some(json!({ "key": "12345678" }))).await.1["why"], json!("workspace_stopped"));
        assert_eq!(call(&app, "GET", &format!("flows/{id}/runs/x"), None).await.1["why"], json!("gone"));
        for n in 1..100 { assert!(flows::insert_flow(&app, &flows::Flow { id: format!("fl_{n}"), workspace: "ws".into(), name: "x".into(), graph: "{}".into(), ..Default::default() }).unwrap()); }
        assert_eq!(said(&call(&app, "POST", "flows", Some(new(one("a"), json!({})))).await).1, "many");
        // a record that does not read is in the list, is not written over and can be deleted
        let (_, f) = call(&app, "GET", "flows/fl_7", None).await; assert_eq!((&f["graph"], &f["problems"][0]["code"]), (&Value::Null, &json!("unreadable")));
        // (its workspace deleted besides: both are said; and nothing of it starts by itself)
        app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1, workspace = 'away' WHERE id = 'fl_7'", [])?; Ok(()) }).unwrap(); let (_, f) = call(&app, "GET", "flows/fl_7", None).await;
        assert_eq!((f["problems"].as_array().unwrap().iter().map(|p| p["code"].as_str().unwrap()).collect::<Vec<_>>(), &f["enabled"], &f["start"]["how"]), (vec!["workspace_gone", "unreadable"], &json!(false), &json!("manual")));
        let (c, r) = call(&app, "POST", "flows/fl_7/start", Some(json!({ "key": "12345678" }))).await; assert_eq!((c, r["problems"].as_array().unwrap().len(), r["error"].as_str().unwrap().starts_with("It cannot start: the workspace away is gone")), (StatusCode::CONFLICT, 2, true), "{r}");
        assert_eq!(call(&app, "PUT", "flows/fl_7", Some(json!({ "rev": 0, "graph": one("a") }))).await.1["why"], json!("unreadable"));
        assert_eq!(call(&app, "DELETE", "flows/fl_7", None).await.0, StatusCode::NO_CONTENT);
        // … also when it is no text at all, or a word stands for a number, in the workflow or in the copy of a run: the others are there as ever, and it can be deleted
        for (k, harm) in ["UPDATE flows SET graph = CAST(x'ff' AS TEXT) WHERE id = 'fl_8'", "UPDATE flows SET updated_at = 'x' WHERE id = 'fl_8'", "UPDATE flow_runs SET graph = CAST(x'ff' AS TEXT) WHERE flow = 'fl_8'"].iter().enumerate() {
            app.store.tx(|c| { c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at) VALUES ('fl_8', 1, 'manual', 'p', 1, 'open', 1)", [])?; c.execute(harm, [])?; Ok(()) }).unwrap(); let (c, all) = call(&app, "GET", "flows", None).await; assert_eq!((c, all["flows"].as_array().map(|l| l.len())), (StatusCode::OK, Some(99 - k)), "{harm}");
            let (c, f) = call(&app, "GET", "flows/fl_8", None).await; assert_eq!((c, f["problems"].as_array().unwrap().iter().any(|p| p["code"] == "unreadable")), (StatusCode::OK, true)); if k == 2 { let (c, r) = call(&app, "GET", "flows/fl_8/runs", None).await; assert_eq!((c.as_u16(), &r["why"]), (500, &json!("unread"))); }
            assert_eq!((call(&app, "DELETE", "flows/fl_8", None).await.0, call(&app, "GET", "flows/fl_8", None).await.0), (StatusCode::NO_CONTENT, StatusCode::NOT_FOUND), "{harm}"); if k < 2 { assert!(flows::insert_flow(&app, &flows::Flow { id: "fl_8".into(), workspace: "ws".into(), name: "x".into(), graph: "{}".into(), ..Default::default() }).unwrap()); app.store.tx(|c| { c.execute("DELETE FROM flows WHERE id = ?1", [format!("fl_{}", 9 + k)])?; Ok(()) }).unwrap(); }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Retry" takes the step as the scheme has it now, and is refused with the words of what is wrong with it; the faults of other steps are not its affair.
    #[tokio::test]
    async fn a_repeated_step_is_the_present_one_and_is_judged() {
        let (app, core, dir) = world().await;
        let two = |a: &str, b: &str| graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", a), agent("s3", b)], &[("s1", "s2", ""), ("s2", "s3", "")]);
        let id = call(&app, "POST", "flows", Some(json!({ "name": "x", "workspace": "ws", "dir": "", "graph": two("One.", "Two.") }))).await.1["id"].as_str().unwrap().to_string();
        call(&app, "POST", &format!("flows/{id}/start"), Some(json!({ "key": "12345678" }))).await;
        let t = chrono::Utc::now().timestamp(); flowrun::advance(&app, &id, 1, t).await; core.answer(&core.ids("working")[0], "STEP FAILED: no"); flowrun::advance(&app, &id, 1, t + 10).await;
        let retry = || async { let since = call(&app, "GET", &format!("flows/{id}/runs/1"), None).await.1["steps"][1]["since"].clone(); call(&app, "POST", &format!("flows/{id}/runs/1/steps/s2/answer"), Some(json!({ "do": "retry", "since": since }))).await };
        call(&app, "PUT", &format!("flows/{id}"), Some(json!({ "rev": 1, "graph": two(" ", "Two.") }))).await;
        let r = retry().await; assert_eq!((r.0, &r.1["why"], &r.1["problems"][0]["code"], &r.1["error"]), (StatusCode::CONFLICT, &json!("problems"), &json!("task"), &json!("It cannot start: the step “s2” has no task. Write what to do")));
        call(&app, "PUT", &format!("flows/{id}"), Some(json!({ "rev": 2, "graph": two("Another.", "") }))).await;
        assert_eq!(retry().await.0, StatusCode::OK); flowrun::stops(&app, T).await; flowrun::advance(&app, &id, 1, t + 20).await;
        assert!(core.with(&core.ids("working")[0], |c| c.prompts[0].starts_with("Another.")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner is told once of a question, again after twelve hours and then daily; once of a step that fell and of a start that was skipped; a notice no device
    /// took is tried again after ten minutes; with the switch off nobody is told, and it counts as told.
    #[tokio::test]
    async fn what_the_owner_is_told_and_how_often() {
        let (app, core, dir) = world().await;
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap();
        let seen: Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>> = Default::default();
        let base = crate::push::tests::mock_push(seen.clone()).await;
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/500"))).unwrap();
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), json!({ "id": "s2", "kind": "ask", "question": "Commit?" }), agent("s3", "x")], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0));
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        let sent = |app: &App| app.push.sent.lock().unwrap().iter().map(|p| format!("{}: {} | {}", p["kind"].as_str().unwrap(), p["title"].as_str().unwrap(), p["body"].as_str().unwrap())).collect::<Vec<_>>();
        let h = 3600;
        for (at, n) in [(0, 1), (30, 1), (600, 2)] { flowrun::notices(&app, T + at).await; assert_eq!(sent(&app).len(), n, "no device took it, {at} s"); }
        let sub = crate::push::subs(&app.store)[0].endpoint.clone(); crate::push::remove(&app.store, &sub).unwrap(); crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        for (at, n) in [(1200, 3), (h, 3), (12 * h, 4), (13 * h, 4), (35 * h, 4), (36 * h, 5)] { flowrun::notices(&app, T + at).await; assert_eq!(sent(&app).len(), n, "{at} s"); }
        assert_eq!((&sent(&app)[0], &sent(&app)[4]), (&"flow_ask: Nightly tests: waiting for you | Commit?".to_string(), &"flow_ask: Nightly tests: waiting for you since 28.12 03:00 | Commit?".to_string()));
        like(&app.push.sent.lock().unwrap()[0].clone(), "Push");
        let since = cur(&app, "s2").unwrap().since; assert!(flowrun::answer(&app, "fl_1", 1, "s2", "allow", since, "", 0.0, None, T + 37 * h).unwrap());
        flowrun::advance(&app, "fl_1", 1, T + 37 * h).await; core.answer(&core.ids("working")[0], "no\nSTEP FAILED: no key"); flowrun::advance(&app, "fl_1", 1, T + 37 * h + 10).await;
        for _ in 0..2 { flowrun::notices(&app, T + 38 * h).await; }
        flowrun::start(&app, "fl_1", How::Minute { fired: 1, looked: 1, missed: false }, Some(("workspace_stopped", "")), T + 39 * h).unwrap();
        app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1", [])?; Ok(()) }).unwrap();
        for m in 2..4 { flowrun::start(&app, "fl_1", How::Minute { fired: m, looked: m, missed: false }, Some(("workspace_stopped", "")), T + 39 * h + m).unwrap(); flowrun::notices(&app, T + 39 * h + m).await; }
        assert_eq!(sent(&app)[5..], ["flow: Nightly tests: the step “s3” failed | The agent did not manage it: no key".to_string(), "flow: Nightly tests: the run was skipped | The workspace ws was stopped. Start it".into()]);
        let mut p = crate::push::prefs(&app.store); p.error = false; app.store.put_kv("push.prefs", &serde_json::to_value(&p).unwrap()).unwrap();
        flowrun::start(&app, "fl_1", How::Minute { fired: 5, looked: 5, missed: true }, None, T + 40 * h).unwrap(); flowrun::notices(&app, T + 40 * h).await;
        assert_eq!((sent(&app).len(), app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM flow_runs WHERE state = 'skipped' AND told_at IS NULL", [], |r| r.get::<_, i64>(0))?)).unwrap()), (7, 0));
        // (a schedule quicker than its runs meets every other of them: that is said once a day)
        p.error = true; app.store.put_kv("push.prefs", &serde_json::to_value(&p).unwrap()).unwrap(); app.store.tx(|c| { c.execute("DELETE FROM flow_runs", [])?; c.execute("DELETE FROM flow_steps", [])?; Ok(()) }).unwrap(); let n = sent(&app).len(); let mut minute = 10;
        for (at, more) in [(50, 1), (51, 1), (60, 1), (73, 1), (75, 2), (76, 2)] { flowrun::start(&app, "fl_1", How::Hand(&format!("r{at}")), None, T + at * h).unwrap(); app.store.tx(|c| { c.execute("UPDATE flow_runs SET state = 'done' WHERE state = 'open'", [])?; Ok(()) }).unwrap(); minute += 1; let b = flowrun::start(&app, "fl_1", How::Minute { fired: minute, looked: minute, missed: false }, Some(("running", "")), T + at * h + 60).unwrap(); assert!(matches!(b, Began::Skipped(_)), "{b:?}"); flowrun::notices(&app, T + at * h + 70).await; assert_eq!(sent(&app).len() - n, more, "{at} h"); }
        let _ = std::fs::remove_dir_all(dir);
        // a request for a permission is its chat's to tell, and the workflow reminds of it: a run stands at it at night, and the phone was off
        let (app, core, dir, c) = one((0.0, 0.0)).await; app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap(); crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap(); core.ask(&c); go(&app, 10).await;
        for (at, n) in [(20, 0), (11 * h, 0), (12 * h + 10, 1), (13 * h, 1), (35 * h, 1), (37 * h, 2)] { flowrun::notices(&app, T + at).await; assert_eq!(sent(&app).len(), n, "{at} s"); }
        assert_eq!(sent(&app)[0], "flow_ask: Nightly tests: waiting for you since 03:00 | “s2”: the agent asks for permission. Answer in its chat or in Inbox");
        let _ = std::fs::remove_dir_all(dir);
        // a step that asks twice in one try is told twice, and its fall besides
        let (app, core, dir, c) = one((0.2, 0.0)).await;
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        core.answer(&c, "0.25 spent"); go(&app, 10).await; flowrun::notices(&app, T + 11).await;
        for usd in [0.01, 5.0] { let since = cur(&app, "s3").unwrap().since; assert!(flowrun::answer(&app, "fl_1", 1, "s3", "more", since, "", usd, None, T + 20).unwrap()); go(&app, 21).await; flowrun::notices(&app, T + 22).await; }
        core.fail(&cur(&app, "s3").unwrap().chat, "invalid request 400"); go(&app, 30).await; flowrun::notices(&app, T + 31).await;
        assert_eq!((cur(&app, "s3").unwrap().attempt, sent(&app)), (1, vec!["flow_ask: Nightly tests: waiting for you | Spent 0.25 $ of 0.20 $. Add 0.20 $ or stop the run".into(), "flow_ask: Nightly tests: waiting for you | Spent 0.25 $ of 0.21 $. Add 0.20 $ or stop the run".into(), "flow: Nightly tests: the step “s3” failed | The engine reported an error: invalid request 400".to_string()]));
        let _ = std::fs::remove_dir_all(dir);
        // what this service knows itself it says in his words, by the code: of an agent, and of a condition whose question came to nothing
        let (app, core, dir) = started(vec![start_step(), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": "All well?" })], &[("s1", "s2", ""), ("s2", "s3", "")], |_| ()).await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        pass(&app, 0).await; core.gone(&cur(&app, "s2").unwrap().chat); for k in 1..3 { pass(&app, 10 * k).await; } flowrun::notices(&app, T + 21).await; assert!(press(&app, "s2", "retry", "", None, 30)); pass(&app, 31).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Hm."); pass(&app, 40).await; flowrun::notices(&app, T + 41).await;
        for how in ["dies", "is deleted"] { assert!(press(&app, "s3", "again", "", None, 50)); pass(&app, 51).await; if how == "dies" { core.gone(&c); } else { core.chats.lock().unwrap().remove(&c); } for k in 6..9 { pass(&app, 10 * k).await; } flowrun::notices(&app, T + 91).await; }
        assert_eq!(sent(&app), ["flow: Nightly tests: the step “s2” failed | The agent's process ended before it answered. Open the chat or retry the step", "flow_ask: Nightly tests: waiting for you | “Condition”: the agent answered neither “yes” nor “no”. Choose yourself or ask again", "flow_ask: Nightly tests: waiting for you | “Condition” could not be decided: the agent's process ended before it answered. Choose yourself or ask again", "flow_ask: Nightly tests: waiting for you | “Condition” could not be decided: the agent's chat is deleted. Choose yourself"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A step that fell is told although the next run has taken the place of its own before anybody was: no device took it at first, or the service stopped in between. Once; not after the owner has
    /// ended the run himself, and not of the run that goes on in its place.
    #[tokio::test]
    async fn a_fall_is_told_although_the_next_run_has_begun() {
        let base = crate::push::tests::mock_push(Default::default()).await;
        let sent = |app: &App| app.push.sent.lock().unwrap().iter().map(|p| format!("{} {} {}", p["kind"].as_str().unwrap(), p["run"], p["tag"].as_str().unwrap())).collect::<Vec<_>>();
        for how in ["the next one", "the owner"] {
            let (app, core, dir, c) = one((0.0, 0.0)).await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/500"))).unwrap();
            core.fail(&c, "invalid request 400"); go(&app, 10).await; flowrun::notices(&app, T + 11).await; assert_eq!(sent(&app).len(), 1, "no device took it");
            if how == "the owner" { assert!(flowrun::stop(&app, "fl_1", 1, T + 20).unwrap()); } else { assert_eq!(flowrun::start(&app, "fl_1", How::Hand("2"), None, T + 20).unwrap(), Began::Run(2)); }
            flowrun::notices(&app, T + 700).await; assert_eq!(sent(&app).len(), if how == "the owner" { 1 } else { 2 }, "{how}: … nor then");
            let sub = crate::push::subs(&app.store)[0].endpoint.clone(); crate::push::remove(&app.store, &sub).unwrap(); crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
            let app = crate::ids::tests::reopen(&app); seen_by_hub(&app, "running"); for k in 0..3 { flowrun::notices(&app, T + 730 + 700 * k).await; }
            assert_eq!(sent(&app), if how == "the owner" { vec![] } else { vec!["flow 1 flow-fl_1-1-s2".to_string()] }, "{how}"); let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Chats over their age go with their journals and their marks; never one of an open run, one the owner is in, or one of a workspace that is away.
    #[tokio::test]
    async fn old_chats_go_and_the_answers_stay() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, "said"); go(&app, 10).await; let c2 = cur(&app, "s3").unwrap().chat; let old = T + 31 * 86_400;
        flowrun::sweep(&app, old).await; assert_eq!(core.chats.lock().unwrap().len(), 2, "an open run keeps its chats");
        core.answer(&c2, "both"); flowrun::advance(&app, "fl_1", 1, T + 20).await; assert_eq!(run_state(&app), "done");
        flowrun::sweep(&app, T + 29 * 86_400).await; seen_by_hub(&app, "stopped"); flowrun::sweep(&app, old).await; assert_eq!(core.chats.lock().unwrap().len(), 2);
        // (more old ones of a project that stands than one portion takes: they are not in the way of the others)
        app.store.tx(|c| { for k in 0..250 { c.execute("INSERT INTO flow_chats (workspace, chat, flow, run, step, made_at) VALUES ('away', 'a' || ?1, 'fl_0', 1, 's2', 1)", rusqlite::params![k])?; } Ok(()) }).unwrap();
        app.hub.set_projects([("ws", "stopped"), ("away", "stopped")].map(|(n, s)| json!({ "name": n, "status": s, "sessions": [], "ptys": [] })).to_vec()); let seen_with_away = |app: &App, status: &str| app.hub.set_projects([("ws", status), ("away", "stopped")].map(|(n, s)| json!({ "name": n, "status": s, "sessions": [], "ptys": [] })).to_vec());
        seen_with_away(&app, "running"); crate::flowchat::resume(&app, "ws", &c2).await.unwrap(); flowrun::sweep(&app, old).await;
        assert_eq!((core.chats.lock().unwrap().keys().cloned().collect::<Vec<_>>(), cur(&app, "s2").unwrap().chat, cur(&app, "s3").unwrap().chat), (vec![c2.clone()], String::new(), c2.clone()));
        assert!(core.with(&c2, |c| c.alive), "its process is not stopped either");
        core.terminal(&c2, true); flowrun::sweep(&app, old).await; assert!(core.with(&c2, |c| c.tui), "nor is his terminal closed");
        core.terminal(&c2, false); flowrun::sweep(&app, old).await; assert!(core.chats.lock().unwrap().is_empty() && cur(&app, "s3").unwrap().chat.is_empty());
        assert_eq!(app.store.read(|x| flows::answer_of(x, "fl_1", 1, "s2", 1)).unwrap(), "said");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// … unless the owner has written in one: it stays with its step, however often the clean-up comes, and is not read again. What the run has said there itself — the task, a try, a remark, a question —,
    /// and what the core's pool has repeated of it, are not his words, whatever their number.
    #[tokio::test]
    async fn the_clean_up_keeps_what_the_owner_has_written_in() {
        let old = T + 31 * 86_400; let left = |core: &Core| core.chats.lock().unwrap().keys().cloned().collect::<Vec<_>>();
        let known = |app: &App| app.store.read(|c| { let mut st = c.prepare("SELECT chat || ' ' || kept FROM flow_chats ORDER BY chat")?; let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?; Ok(v) }).unwrap();
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), json!({ "id": "s3", "kind": "condition", "question": "Well?" }), json!({ "id": "s4", "kind": "ask" })], &[("s1", "s2", ""), ("s2", "s3", ""), ("s2", "s4", "")]), (0.0, 0.0));
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat;
        core.fail(&c, "429 usage limit"); pass(&app, 10).await; core.pool(&c); core.fail(&c, "API Error: 503"); assert_eq!(pass(&app, 20).await[1], "s2:paused/network#1"); pass(&app, 321).await; core.answer(&c, "Fine."); pass(&app, 330).await;
        assert!(press(&app, "s3", "again", "", None, 340)); pass(&app, 341).await; core.answer(&c, "ANSWER: yes"); pass(&app, 350).await; assert!(press(&app, "s4", "return", "Shorter.", None, 360)); pass(&app, 361).await; core.answer(&c, "Ok.\nANSWER: yes"); pass(&app, 370).await;
        assert!(press(&app, "s4", "allow", "", None, 380)); assert_eq!((run_state(&app).as_str(), core.with(&c, |x| x.events.iter().filter(|e| e["kind"] == "user").count())), ("done", 5));
        flowrun::sweep(&app, old).await; assert!(left(&core).is_empty() && cur(&app, "s2").unwrap().chat.is_empty() && known(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
        for how in ["asks", "asks late", "sends it again", "in the queue"] {
            let (app, core, dir, c) = one((0.0, 0.0)).await;
            core.answer(&c, "said"); go(&app, 10).await; let c2 = cur(&app, "s3").unwrap().chat; core.answer(&c2, "both"); flowrun::advance(&app, "fl_1", 1, T + 20).await; assert_eq!(run_state(&app), "done");
            // (a journal is read page by page, to its end)
            if how == "asks late" { for _ in 0..1200 { core.event(&c, json!({ "kind": "usage" })); } }
            if how == "in the queue" { core.with(&c, |x| x.queued.push(json!({ "id": "o1", "content": [{ "type": "text", "text": "And the docs?" }] }))); } else { let t = if how == "sends it again" { said(&core, &c, 0) } else { "Why so?".into() }; owner_says(&core, &app, &c, &t).await; core.answer(&c, "Because."); core.gone(&c); }
            // while its journal does not read nobody knows whose words are in it
            hub_sees(&app, &core, "running"); core.unread.store(true, Ordering::Relaxed); flowrun::sweep(&app, old).await; assert_eq!(left(&core).len(), 2, "{how}"); core.unread.store(false, Ordering::Relaxed);
            flowrun::sweep(&app, old).await; assert_eq!((left(&core), cur(&app, "s2").unwrap().chat, cur(&app, "s3").unwrap().chat, known(&app)), (vec![c.clone()], c.clone(), String::new(), vec![format!("{c} 1")]), "{how}");
            hub_sees(&app, &core, "running"); let asked = core.count.load(Ordering::Relaxed); flowrun::sweep(&app, old + 3600).await; assert_eq!((left(&core).len(), core.count.load(Ordering::Relaxed) - asked), (1, 0), "{how}: it is not read again");
            // … until he deletes it himself, or its workspace goes
            if how == "asks" { core.chats.lock().unwrap().clear(); hub_sees(&app, &core, "running"); } else { app.hub.set_projects(vec![]); }
            flowrun::sweep(&app, old + 7200).await; assert!(known(&app).is_empty() && cur(&app, "s2").unwrap().chat.is_empty(), "{how}");
            let _ = std::fs::remove_dir_all(dir);
        }
        // those that stay do not take the places of those that may go
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "said"); go(&app, 10).await; let c2 = cur(&app, "s3").unwrap().chat; core.answer(&c2, "both"); flowrun::advance(&app, "fl_1", 1, T + 20).await; let n = 210;
        app.store.tx(|t| { t.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at) VALUES ('fl_0', 1, 'manual', 'p', 1, 'done', 1)", [])?; for k in 0..n { t.execute("INSERT INTO flow_chats (workspace, chat, flow, run, step, made_at) VALUES ('ws', 'o' || ?1, 'fl_0', 1, 's2', 1)", rusqlite::params![k as i64])?; } Ok(()) }).unwrap();
        for k in 0..n { core.chats.lock().unwrap().insert(format!("o{k}"), Chat { events: vec![json!({ "kind": "user", "seq": 1, "content": "mine" })], ..Default::default() }); }
        // (and one that does not answer is not asked for all of its chats)
        core.mute.store(true, Ordering::Relaxed); let asked = core.count.load(Ordering::Relaxed); flowrun::sweep(&app, old).await; assert_eq!((left(&core).len(), core.count.load(Ordering::Relaxed) - asked), (n + 2, 1)); core.mute.store(false, Ordering::Relaxed);
        flowrun::sweep(&app, old).await; assert_eq!((left(&core).len(), known(&app).len()), (n, n)); assert!(!left(&core).contains(&c));
        let _ = std::fs::remove_dir_all(dir);
        // a chat whose run is gone is reached from nowhere: the next clean-up takes it away, whatever its age; one with his words goes into the lists as any other, whether it was known for them or not
        for before in [false, true] {
            let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "said"); go(&app, 10).await; let c2 = cur(&app, "s3").unwrap().chat; core.answer(&c2, "both"); flowrun::advance(&app, "fl_1", 1, T + 20).await; owner_says(&core, &app, &c, "Why so?").await; core.answer(&c, "Because."); core.gone(&c); hub_sees(&app, &core, "running");
            if before { flowrun::sweep(&app, old).await; assert_eq!(known(&app), [format!("{c} 1")]); } let marked = |app: &App| app.hub.snapshot()["projects"][0]["sessions"].as_array().unwrap().iter().filter(|s| s.get("flow").is_some()).count(); let was = marked(&app);
            flowrun::sweep(&app, T + 60).await; assert_eq!(left(&core).len(), 2 - before as usize, "its run is there"); assert!(flowrun::remove(&app, "fl_1").unwrap()); flowrun::sweep(&app, T + 120).await;
            assert_eq!((left(&core), known(&app).len(), was > 0, marked(&app) == was - 1, app.hub.of_a_run("ws", &c)), (vec![c.clone()], 0, true, true, false), "{before}"); let _ = std::fs::remove_dir_all(dir); // (the hub has the other one until the next frame)
        }
    }
    /// No more than fifty hidden chats lie in a workspace, however young: every frame carries them, and a bot asks for the newest hundred.
    #[tokio::test]
    async fn a_busy_workflow_does_not_fill_a_workspace_with_chats() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; app.store.tx(|t| { t.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at) VALUES ('fl_0', 1, 'manual', 'p', 1, 'done', 1)", [])?; for k in 0..70 { t.execute("INSERT INTO flow_chats (workspace, chat, flow, run, step, made_at) VALUES ('ws', 'o' || ?1, 'fl_0', 1, 's2', ?2)", rusqlite::params![k, T - 1000 + k])?; } Ok(()) }).unwrap();
        for k in 0..70 { core.chats.lock().unwrap().insert(format!("o{k}"), Chat::default()); } flowrun::sweep(&app, T + 60).await; let left: Vec<String> = core.chats.lock().unwrap().keys().cloned().collect(); assert_eq!((left.len(), left.contains(&c), left.contains(&"o69".to_string()), left.contains(&"o20".to_string())), (50, true, true, false)); let _ = std::fs::remove_dir_all(dir);
    }
    /// The owner goes on by hand in the chat of a step, as its fall has told him to, and puts the phone away: the end of his own turn is told as that of any chat, on the phone and in the channels. The turns of the run stay
    /// silent, those before it and those after — but a channel he has bound to this very chat hears of them too.
    #[tokio::test]
    async fn the_owners_own_turn_in_the_chat_of_a_step_is_told() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; let base = crate::push::tests::mock_push(Default::default()).await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap(); let ch = crate::channels::queue_for_tests(&app);
        // (what the hub does at every frame)
        let frame = || { let (app, core) = (app.clone(), core.clone()); async move { hub_sees(&app, &core, "running"); let now = app.hub.snapshot()["projects"].as_array().unwrap().clone(); let inbox = crate::api::inbox_from(&app, &now, &json!({})).await; crate::channels::rig::snapshot(&app, &now, &inbox).await; crate::push::on_snapshot(&app, &now, &json!({}), &inbox).await; } };
        let told = || (app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "done").count(), app.store.outbox_pending(&ch).unwrap().into_iter().map(|j| 1 + j.msg.notes.len()).sum::<usize>());
        frame().await; core.fail(&c, "invalid request 400"); frame().await; go(&app, 10).await; frame().await; assert_eq!(told(), (0, 0), "its fall is the workflow's to tell");
        owner_says(&core, &app, &c, "Finish it, please.").await; frame().await; flowrun::stops(&app, T + 60).await; frame().await; core.answer(&c, "Finished."); frame().await; assert_eq!(told(), (1, 1));
        // … and the next turn there is the run's again
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", cur(&app, "s2").unwrap().since, T + 70).await, Ok(())); pass(&app, 71).await; let c3 = cur(&app, "s3").unwrap().chat; frame().await; core.answer(&c3, "Two."); frame().await; assert_eq!(told(), (1, 1));
        let mut b = crate::channels::bindings(&app); let mut own = b[0].clone(); (own.id, own.scope, own.project, own.session) = ("nb_own".into(), "session".into(), "ws".into(), c3.clone()); b.push(own); crate::channels::save_bindings(&app, &b).unwrap(); core.begins(&c3, true); frame().await; core.answer(&c3, "Three."); frame().await; assert_eq!(told(), (1, 2));
        let _ = std::fs::remove_dir_all(dir);
        // … and so it is in a step that waits for its next try, which then goes on in that very chat, and is the run's
        let (app, core, dir, c) = one((0.0, 0.0)).await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap(); let told = || app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "done").count();
        let frame = || { let (app, core) = (app.clone(), core.clone()); async move { hub_sees(&app, &core, "running"); let now = app.hub.snapshot()["projects"].as_array().unwrap().clone(); crate::push::on_snapshot(&app, &now, &json!({}), &json!({})).await; } };
        core.fail(&c, "API Error: 503"); go(&app, 10).await; frame().await; owner_says(&core, &app, &c, "How far are you?").await; frame().await; flowrun::stops(&app, T + 60).await; core.answer(&c, "Half."); frame().await; assert_eq!(told(), 1);
        assert_eq!(go(&app, 320).await, "working#2"); frame().await; core.answer(&c, "All of it."); frame().await; assert_eq!(told(), 1); let _ = std::fs::remove_dir_all(dir);
    }
    /// The watch of long turns leaves a step to its workflow, which stops it after two hours itself: no card in "Inbox", and so nothing on the phone. A turn the owner has begun in that chat is his, and is watched as one of any other chat.
    #[tokio::test]
    async fn a_long_turn_of_a_step_is_its_workflows_to_tell() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; let base = crate::push::tests::mock_push(Default::default()).await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        core.chats.lock().unwrap().insert("own".into(), Chat { body: json!({ "title": "own" }), alive: true, status: "working".into(), ..Default::default() }); let now = crate::watch::now_secs();
        // (what the hub does at every frame; every chat has been silent for so many seconds, and "long" is two hours)
        let frame = |silent: u64| { hub_sees(&app, &core, "running"); let mut all = app.hub.snapshot()["projects"].as_array().unwrap().clone(); all[0]["long_turn_secs"] = json!(7200); for s in all[0]["sessions"].as_array_mut().unwrap() { s["updated_at"] = json!(now - silent); } app.hub.set_projects(all.clone());
            let app = app.clone(); async move { let inbox = crate::api::inbox_from(&app, &all, &json!({})).await; crate::push::on_snapshot(&app, &all, &json!({}), &inbox).await; inbox["long"].as_array().unwrap().iter().map(|x| x["session"]["id"].as_str().unwrap().to_string()).collect::<Vec<_>>() } };
        let told = || app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "long").map(|p| p["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert!(frame(60).await.is_empty()); assert_eq!((frame(8000).await, told()), (vec!["own".to_string()], vec!["own".to_string()]));
        core.with("own", |c| c.status = "idle".into()); core.fail(&c, "invalid request 400"); go(&app, 10).await; owner_says(&core, &app, &c, "Finish it, please.").await; frame(60).await; flowrun::stops(&app, T + 60).await;
        assert_eq!((frame(8000).await, told()), (vec![c.clone()], vec!["own".to_string(), c]));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The loop itself: a press is carried out at once, a chat that came to rest is seen by the frame of its workspace, not ten seconds later; a service that
    /// begins with a run open goes on with it, and its hub knows the chats of the steps before the first frame.
    #[tokio::test]
    async fn the_loop_goes_on_by_itself() {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0));
        async fn until(what: &str, secs: u64, is: impl Fn() -> bool) { for _ in 0..secs * 20 { if is() { return } tokio::time::sleep(std::time::Duration::from_millis(50)).await; } panic!("not in {secs} s: {what}"); }
        let frame = |st: &str| { let list: Vec<Value> = core.chats.lock().unwrap().keys().map(|id| json!({ "id": id, "title": "t", "status": st, "alive": true, "last_seq": core_len(&core, id) })).collect(); json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string() };
        fn core_len(core: &Core, id: &str) -> usize { core.chats.try_lock().map(|c| c[id].events.len()).unwrap_or(0) }
        flowrun::serve(&app);
        flowrun::start(&app, "fl_1", How::Hand("12345678"), None, T).unwrap();
        until("the first chat", 4, || core.ids("working").len() == 1).await;
        let c = core.ids("working")[0].clone(); let mut last = None;
        crate::hub::take_in(&app, "ws", &frame("working"), &mut last);
        // (at rest: nobody has asked the core for longer than the second the loop leaves between two looks. The next one comes in ten seconds now, or when it is woken)
        let still = std::cell::Cell::new((0, std::time::Instant::now()));
        until("the loop at rest", 9, || { let n = core.count.load(Ordering::Relaxed); if still.get().0 != n { still.set((n, std::time::Instant::now())); } still.get().1.elapsed().as_millis() > 1300 }).await;
        core.answer(&c, "ok"); crate::hub::take_in(&app, "ws", &frame("idle"), &mut last);
        until("the next step", 4, || cur(&app, "s3").is_some_and(|r| r.state == "working" && !r.chat.is_empty())).await;
        // the service is started anew
        let app = crate::ids::tests::reopen(&app);
        flowrun::serve(&app); seen_by_hub(&app, "running");
        let mut last = None; crate::hub::take_in(&app, "ws", &frame("idle"), &mut last);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"][0]["flow"]["step"], json!("s2"));
        until("the third look", 4, || core.ids("working").len() == 1).await; core.answer(&core.ids("working")[0], "ok");
        until("the end", 14, || run_state(&app) == "done").await;
        let _ = std::fs::remove_dir_all(dir);
    }
    // ---- every state, and what may happen in it ----

    pub(super) fn said(core: &Core, chat: &str, n: usize) -> String { core.with(chat, |c| c.prompts.get(n).cloned().unwrap_or_default()) }
    pub(super) async fn pass(app: &Arc<App>, at: i64) -> Vec<String> { flowrun::stops(app, T + at).await; flowrun::advance(app, "fl_1", 1, T + at).await; flowrun::stops(app, T + at).await; st(app) }
    pub(super) fn press(app: &App, step: &str, what: &str, text: &str, settings: Option<&Value>, at: i64) -> bool { let since = cur(app, step).unwrap().since; flowrun::answer(app, "fl_1", 1, step, what, since, text, 0.0, settings, T + at).unwrap() }

    /// What a try begins with: anew by the owner — a new chat, the step as it is now, a word of the try before; by itself after a cut or a fall — the same chat and why;
    /// sent back — the same chat and the remark, or, when that chat is deleted, a new one with the task, the answer and the remark.
    #[tokio::test]
    async fn a_try_is_told_what_it_has_to_know() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, "half\nSTEP FAILED: no key"); pass(&app, 10).await;
        assert!(press(&app, "s2", "retry", "", Some(&json!({ "id": "s2", "kind": "agent", "engine": "codex", "mode": "auto", "account": "gate", "name": "New", "task": "Do it so." })), 20));
        pass(&app, 21).await; let c2 = cur(&app, "s2").unwrap().chat;
        assert_eq!((c2 != c, core.with(&c2, |x| (x.body["agent"].clone(), x.body["permission_mode"].clone(), x.body["account"].clone(), x.body["title"].clone()))), (true, (json!("codex"), json!("bypassPermissions"), json!(""), json!("Nightly tests · New"))));
        assert!(said(&core, &c2, 0).starts_with("Do it so.\n\nAn earlier try of this step in this folder did not come to its end") && said(&core, &c2, 0).ends_with("(run 1, step s2, try 2)"));
        for (n, (words, why, begins)) in [("restart", "cut", "Your last turn was cut off by a restart"), ("API Error: 503", "network", "Your last turn broke off: the provider"), ("429 usage limit", "limit", "Your last turn broke off: the usage limit")].into_iter().enumerate() {
            let at = 1000 + 4000 * n as i64;
            if words == "restart" { core.restart() } else { core.fail(&c2, words) }
            for k in 0..12 { pass(&app, at + 10 * k).await; }
            let r = cur(&app, "s2").unwrap(); assert_eq!((r.state.as_str(), r.why.as_str(), r.next_at.unwrap() - T - at > 0), ("paused", why, true));
            pass(&app, at + 3000).await;
            assert_eq!((cur(&app, "s2").unwrap().chat, cur(&app, "s2").unwrap().tries), (c2.clone(), n as i64 + 1)); assert!(said(&core, &c2, n + 1).starts_with(begins), "{}", said(&core, &c2, n + 1));
        }
        // the fourth fall is the last
        core.fail(&c2, "API Error: 503"); let end = pass(&app, 13_100).await; assert_eq!(end[1], "s2:failed/network#5");
        assert_eq!(cur(&app, "s2").unwrap().error, "API Error: 503");
        let _ = std::fs::remove_dir_all(dir);

        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Write it."), json!({ "id": "s3", "kind": "ask" })], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0));
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await;
        let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "The first."); pass(&app, 10).await;
        assert!(press(&app, "s3", "return", "Shorter.", None, 20)); pass(&app, 21).await; assert!(said(&core, &c, 1).starts_with("The owner has read your answer and sends it back with this remark:\n\nShorter.\n\n"));
        core.answer(&c, "The second."); pass(&app, 30).await; core.chats.lock().unwrap().remove(&c); core.chats.lock().unwrap().insert("other".into(), Chat::default());
        assert!(press(&app, "s3", "return", "Longer.", None, 40)); pass(&app, 41).await;
        let r = cur(&app, "s2").unwrap(); let t = said(&core, &r.chat, 0);
        assert!(r.chat != c && t.starts_with("Write it.\n\nAn earlier try of this step gave the answer below") && t.contains("  The second.\n>>>\nThe owner's remark:\nLonger.\n") && !t.contains("The first."), "{t}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A condition neither fails nor stands: whatever goes wrong with its question, it waits for the owner with the cause, and the chat of the agent is stopped.
    #[tokio::test]
    async fn a_condition_waits_whatever_goes_wrong() {
        async fn asked(answer: &str) -> (Arc<App>, Arc<Core>, std::path::PathBuf, String) {
            let (app, core, dir) = world().await;
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": "All well?" }), agent("s4", "Repair.")], &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s4", "no")]), (0.0, 0.0));
            flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await;
            let c = cur(&app, "s2").unwrap().chat; core.answer(&c, answer); pass(&app, 10).await;
            (app, core, dir, c)
        }
        for answer in ["Looks fine.", "Hm.\nANSWER: maybe"] {
            let (app, core, dir, c) = asked(answer).await;
            assert_eq!((st(&app)[2].as_str(), app.store.read(|x| flows::answer_of(x, "fl_1", 1, "s2", 1)).unwrap()), ("s3:waiting/unclear#1", answer.split('\n').next().unwrap().to_string()));
            assert!(press(&app, "s3", "again", "", None, 20)); assert_eq!(pass(&app, 21).await[2], "s3:working#2");
            assert!(core.with(&c, |x| x.alive) && said(&core, &c, 1).contains("\n\nAll well?\n\nThe last line of your message must be ANSWER: yes or ANSWER: no"));
            core.answer(&c, "ANSWER: No."); assert_eq!(pass(&app, 30).await[2..], ["s3:done=no#2", "s4:working#1"]);
            assert_eq!((cur(&app, "s2").unwrap().cost_usd, cur(&app, "s3").unwrap().cost_usd), (0.25, 0.25), "each its own part of the chat's bill");
            let _ = std::fs::remove_dir_all(dir);
        }
        // … what goes wrong with the second question, and what the owner reads of it
        for (what, why, words) in [("deleted", "lost", ""), ("stopped", "workspace_stopped", ""), ("restart", "cut", ""), ("dies", "died", ""), ("terminal", "terminal", ""), ("gone", "workspace_gone", ""), ("silent", "workspace_away", ""), ("fails", "unclear", "API Error: 503"), ("spent", "spending", "the daily limit of $5.00 in total is used up ($5.10 in 24 h): new turns are stopped"), ("owner", "unclear", "")] {
            let (app, core, dir, c) = asked("Looks fine.").await;
            assert!(press(&app, "s3", "again", "", None, 20));
            if what == "spent" { *core.budgets.lock().unwrap() = json!([{ "scope": "other", "blocked": true }]); } else { pass(&app, 21).await; }
            match what { "deleted" => { core.chats.lock().unwrap().remove(&c); } "stopped" => { core.restart(); core.down.store(true, Ordering::Relaxed); } "restart" => core.restart(), "dies" => core.gone(&c), "terminal" => core.terminal(&c, true), "gone" => { core.mute.store(true, Ordering::Relaxed); app.hub.set_projects(vec![]); } "silent" => core.mute.store(true, Ordering::Relaxed), "fails" => core.fail(&c, "API Error: 503"), "owner" => core.stopped(&c), _ => {} }
            for k in 3..9 { pass(&app, 10 * k).await; }
            let r = cur(&app, "s3").unwrap(); assert_eq!((r.state.as_str(), r.why.as_str(), r.error.as_str()), ("waiting", why, words), "{what}");
            let card = crate::flowapi::cards(&app).remove(0); assert_eq!((card["why"].as_str(), card["preview"].as_str(), card["whole"].as_bool()), (Some(why), Some("Looks fine."), Some(true)), "{what}: he chooses with the answer before his eyes");
            // (there is nobody to ask again in a chat that is deleted, nor in a workspace that is gone; and a chat that is deleted is nobody's)
            let there = what != "deleted"; assert_eq!((flowrun::can(&flowrun::load(&app, "fl_1", 1).unwrap(), &r).contains(&"again"), r.chat == c, cur(&app, "s2").unwrap().chat == c), (there && what != "gone", there, there), "{what}"); core.mute.store(false, Ordering::Relaxed); if what == "gone" { seen_by_hub(&app, "running"); }
            core.down.store(false, Ordering::Relaxed); flowrun::stops(&app, T).await; assert!(core.chats.lock().unwrap().values().all(|x| !x.alive), "{what}");
            assert!(press(&app, "s3", "no", "", None, 100)); *core.budgets.lock().unwrap() = Value::Null; assert_eq!(pass(&app, 101).await[2..], ["s3:done/owner=no#2", "s4:working#1"], "{what}");
            let _ = std::fs::remove_dir_all(dir);
        }
        // … and the step behind it does not begin beside a chat whose process may still be at work
        let (app, core, dir, c) = asked("Looks fine.").await;
        assert!(press(&app, "s3", "again", "", None, 20)); pass(&app, 21).await; core.mute.store(true, Ordering::Relaxed); for k in 3..10 { pass(&app, 10 * k).await; }
        assert!(st(&app)[2] == "s3:waiting/workspace_away#2" && press(&app, "s3", "no", "", None, 100)); core.mute.store(false, Ordering::Relaxed);
        flowrun::advance(&app, "fl_1", 1, T + 101).await; assert_eq!((st(&app)[3].as_str(), core.with(&c, |x| x.alive)), ("s4:queued#1", true));
        flowrun::stops(&app, T).await; flowrun::advance(&app, "fl_1", 1, T + 102).await; assert_eq!((st(&app)[3].as_str(), core.with(&c, |x| x.alive)), ("s4:working#1", false));
        let _ = std::fs::remove_dir_all(dir);
        // … and one that works on it for two hours
        let (app, core, dir, c) = asked("Looks fine.").await;
        assert!(press(&app, "s3", "again", "", None, 20)); for k in 0..=125 { pass(&app, 21 + 60 * k).await; }
        let r = cur(&app, "s3").unwrap(); assert_eq!((r.state.as_str(), r.why.as_str(), r.error.as_str(), core.with(&c, |x| x.alive)), ("waiting", "time", "", false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A condition and a question about one answer: while the condition asks, the answer is not taken back; taken back, both ask about the new one; what was
    /// decided stays decided.
    #[tokio::test]
    async fn two_questions_about_one_answer() {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": "Well?" }), json!({ "id": "s4", "kind": "ask", "question": "Go on?" })], &[("s1", "s2", ""), ("s2", "s3", ""), ("s2", "s4", "")]), (0.0, 0.0));
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Hm."); pass(&app, 10).await;
        let can = |s: &str| flowrun::can(&flowrun::load(&app, "fl_1", 1).unwrap(), &cur(&app, s).unwrap());
        assert_eq!((can("s3"), can("s4")), (vec!["yes", "no", "again"], vec!["allow", "return"]));
        assert!(press(&app, "s3", "again", "", None, 20)); assert_eq!(can("s4"), ["allow"]); pass(&app, 21).await; assert_eq!(can("s4"), ["allow"]);
        core.answer(&c, "Hm."); pass(&app, 30).await; assert_eq!((can("s3"), can("s4")), (vec!["yes", "no", "again"], vec!["allow", "return"]));
        assert!(press(&app, "s4", "return", "Look again.", None, 40)); assert_eq!(st(&app)[1..], ["s2:queued#2"], "both are taken back");
        pass(&app, 41).await; core.answer(&c, "Good.\nANSWER: yes"); assert_eq!(pass(&app, 50).await[1..], ["s2:done=yes#2", "s3:done=yes#3", "s4:waiting/ask#2"]);
        assert!(press(&app, "s4", "return", "Once more.", None, 60)); pass(&app, 61).await; core.answer(&c, "Bad.\nANSWER: no"); assert_eq!(pass(&app, 70).await[1..], ["s2:done=no#3", "s3:done=yes#3", "s4:waiting/ask#3"]);
        let _ = std::fs::remove_dir_all(dir);
        // (a question that came to nothing is taken back with the answer it was about, like one that got no clear word)
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": "Well?" }), json!({ "id": "s4", "kind": "ask", "question": "Go on?" })], &[("s1", "s2", ""), ("s2", "s3", ""), ("s2", "s4", "")]), (0.0, 0.0));
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Hm."); pass(&app, 10).await; assert!(press(&app, "s3", "again", "", None, 20)); pass(&app, 21).await; core.gone(&c); pass(&app, 30).await;
        assert_eq!(pass(&app, 40).await[2..], ["s3:waiting/died#2", "s4:waiting/ask#1"]); assert!(press(&app, "s4", "return", "Look again.", None, 50)); assert_eq!(st(&app)[1..], ["s2:queued#2"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The workspace stops, does not answer, is deleted; the core has no money for the day: the step stands with the reason and goes on by itself in its own chat, or
    /// fails when there is nothing to come back.
    #[tokio::test]
    async fn a_step_stands_while_its_workspace_is_away() {
        // before it began
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        seen_by_hub(&app, "stopped"); assert_eq!(pass(&app, 1).await[1], "s2:paused/workspace_stopped#1");
        seen_by_hub(&app, "running"); assert_eq!(pass(&app, 70).await[1], "s2:working#1");
        // in the middle of the turn, first unseen by the hub: the core says it
        core.restart(); core.down.store(true, Ordering::Relaxed); assert_eq!(pass(&app, 80).await[1], "s2:paused/workspace_stopped#1");
        let asked = core.count.load(Ordering::Relaxed); for k in 0..6 { pass(&app, 90 + 10 * k).await; } assert!(core.count.load(Ordering::Relaxed) - asked <= 1, "once a minute");
        core.down.store(false, Ordering::Relaxed); pass(&app, 200).await; for k in 0..3 { pass(&app, 210 + 10 * k).await; }
        assert_eq!(st(&app)[1], "s2:paused/cut#1"); pass(&app, 600).await; assert_eq!(st(&app)[1], "s2:working#2");
        // it does not answer: six looks, then it stands; it answers again, the turn has gone on meanwhile
        core.mute.store(true, Ordering::Relaxed); let mut seen = vec![]; for k in 1..=6 { seen.push(pass(&app, 600 + 10 * k).await[1].clone()); }
        assert_eq!(seen[4..], ["s2:working#2", "s2:paused/workspace_away#2"]); core.mute.store(false, Ordering::Relaxed);
        core.answer(&cur(&app, "s2").unwrap().chat, "done meanwhile"); assert_eq!(pass(&app, 760).await[1], "s2:done#2"); assert_eq!(run_state(&app), "done");
        let _ = std::fs::remove_dir_all(dir);
        // the day's money of the core: before the message, at the message
        for late in [false, true] {
            let (app, core, dir) = world().await;
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
            *core.budgets.lock().unwrap() = json!([{ "scope": if late { "ws-other" } else { "total" }, "blocked": true, "spent": 5.1, "per_day": 5.0 }]);
            pass(&app, 1).await; let r = cur(&app, "s2").unwrap(); assert_eq!((r.state.as_str(), r.why.as_str(), r.error.starts_with(if late { "the daily limit" } else { "$5.10 / $5.00" })), ("paused", "spending", true));
            *core.budgets.lock().unwrap() = Value::Null; pass(&app, 70).await; let chats = core.chats.lock().unwrap().len(); assert_eq!((st(&app)[1].as_str(), chats, core.with(&cur(&app, "s2").unwrap().chat, |c| c.prompts.len())), ("s2:working#1", 1, 1));
            let _ = std::fs::remove_dir_all(dir);
        }
        // it answers again and the agent has worked on: the other way of the run waits for its turn
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s1", "s3", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await;
        core.mute.store(true, Ordering::Relaxed); for k in 1..=7 { pass(&app, 10 * k).await; } assert_eq!(st(&app)[1..], ["s2:paused/workspace_away#1", "s3:queued#1"]);
        core.mute.store(false, Ordering::Relaxed); assert_eq!(pass(&app, 75).await[1..], ["s2:paused/workspace_away#1", "s3:queued#1"]); assert_eq!(pass(&app, 130).await[1..], ["s2:working#1", "s3:queued#1"]); assert_eq!(core.ids("working").len(), 1);
        core.answer(&core.ids("working")[0], "ok"); assert_eq!(pass(&app, 140).await[1..], ["s2:done#1", "s3:working#1"]);
        let _ = std::fs::remove_dir_all(dir);
        // it was started and does not come up: it does not stand any more, it does not answer
        let (app, core, dir, _) = one((0.0, 0.0)).await; core.away(); core.down.store(true, Ordering::Relaxed); seen_by_hub(&app, "stopped"); assert_eq!(pass(&app, 10).await[1], "s2:paused/workspace_stopped#1");
        seen_by_hub(&app, "running"); core.down.store(false, Ordering::Relaxed); core.mute.store(true, Ordering::Relaxed); let mut seen = vec![]; for k in 0..4 { seen.push(pass(&app, 80 + 70 * k).await[1].clone()); } assert_eq!(seen[..], ["s2:paused/workspace_stopped#1", "s2:paused/workspace_away#1", "s2:paused/workspace_away#1", "s2:paused/workspace_away#1"]);
        core.mute.store(false, Ordering::Relaxed); assert_eq!(pass(&app, 400).await[1], "s2:working#1"); let _ = std::fs::remove_dir_all(dir);
        // the workspace is deleted
        let (app, core, dir, _) = one((0.0, 0.0)).await;
        core.mute.store(true, Ordering::Relaxed); app.hub.set_projects(vec![]); pass(&app, 10).await; seen_by_hub(&app, "running"); core.mute.store(false, Ordering::Relaxed); assert_eq!(pass(&app, 20).await[1], "s2:working#1", "a list that came short once is no end");
        core.mute.store(true, Ordering::Relaxed); app.hub.set_projects(vec![]); let mut seen = vec![]; for k in 3..9 { seen.push(pass(&app, 10 * k).await[1].clone()); } assert_eq!(seen[4..], ["s2:working#1", "s2:failed/workspace_gone#1"]); assert!(flowrun::can(&flowrun::load(&app, "fl_1", 1).unwrap(), &cur(&app, "s2").unwrap()).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The chat of a step under the owner's hand: stopped by him, deleted, asking for a permission through a restart; a chat that cannot be made.
    #[tokio::test]
    async fn the_owner_stops_or_deletes_the_chat_of_a_step() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.stopped(&c); assert_eq!(pass(&app, 10).await[1], "s2:stopped/owner#1"); assert_eq!(run_state(&app), "open");
        assert_eq!(flowrun::can(&flowrun::load(&app, "fl_1", 1).unwrap(), &cur(&app, "s2").unwrap()), ["retry", "take"]);
        let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.chats.lock().unwrap().remove(&c); core.chats.lock().unwrap().insert("other".into(), Chat::default()); assert_eq!(pass(&app, 10).await[1], "s2:failed/lost#1");
        let o = call(&app, "GET", "flows/fl_1/runs/1", None).await.1; assert_eq!((&o["steps"][1]["chat"], &o["steps"][1]["can"]), (&json!(""), &json!(["retry"])), "there is no chat to open");
        assert!(press(&app, "s2", "retry", "", None, 20)); assert_eq!(pass(&app, 21).await[1], "s2:working#2");
        let c = cur(&app, "s2").unwrap().chat; core.ask(&c); assert_eq!(pass(&app, 30).await[1], "s2:waiting/permission#2");
        // a journal that does not read: six looks, and the step says so; one bad look is nothing
        let (a2, c2, d2, id) = one((0.0, 0.0)).await; c2.unread.store(true, Ordering::Relaxed); c2.answer(&id, "ok"); assert_eq!(pass(&a2, 10).await[1], "s2:working#1");
        c2.unread.store(false, Ordering::Relaxed); assert_eq!(pass(&a2, 20).await[1], "s2:done#1"); c2.unread.store(true, Ordering::Relaxed); c2.answer(&c2.ids("working")[0], "ok"); let mut seen = vec![]; for k in 3..9 { seen.push(pass(&a2, 10 * k).await[2].clone()); }
        let r = cur(&a2, "s3").unwrap(); assert_eq!((&seen[4..], r.error.as_str(), c2.chats.lock().unwrap().values().all(|c| !c.alive)), (&["s3:working#1".to_string(), "s3:failed/error#1".into()][..], "the answer is over the limit of 16 MiB", true)); let _ = std::fs::remove_dir_all(d2);
        core.restart(); let first = pass(&app, 40).await; assert_eq!((first[1].as_str(), pass(&app, 50).await[1].as_str()), ("s2:working#2", "s2:paused/cut#2"), "a request dies with its turn");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A step turned by a save does not undo what the loop has done: the minute it has handled starts nothing twice, an edit does not touch the run.
    #[tokio::test]
    async fn a_save_and_the_loop_leave_each_others_work_alone() {
        let (app, _core, dir) = world().await;
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap();
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start", "how": "schedule", "cron": "0 3 * * *" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0));
        app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1, cron = '0 3 * * *', minute = ?1", rusqlite::params![T / 60 - 60])?; Ok(()) }).unwrap();
        let had = app.store.read(|c| flows::flow_of(c, "fl_1")).unwrap().unwrap();
        flowrun::schedule(&app, T + 5).await; assert_eq!(runs(&app), ["1 open 5"]);
        let mut edited = had.clone(); edited.name = "Other".into(); edited.graph = had.graph.replace("\"task\":\"x\"", "\"task\":\"y\""); assert_ne!(edited.graph, had.graph);
        assert!(flows::update_flow(&app, &edited, 1, None, false).unwrap() && !flows::update_flow(&app, &edited, 1, None, false).unwrap(), "a revision is saved over once");
        flowrun::schedule(&app, T + 15).await; assert_eq!(runs(&app), ["1 open 5"]);
        assert!(app.store.read(|c| flows::run_of(c, "fl_1", 1)).unwrap().unwrap().graph.contains("\"x\""), "the run goes by its own copy");
        flowrun::stop(&app, "fl_1", 1, T + 16).unwrap();
        // switched off and on again within the minute: nothing starts
        assert!(flows::update_flow(&app, &edited, 2, Some(T / 60), false).unwrap()); flowrun::schedule(&app, T + 30).await; assert_eq!(runs(&app), ["1 stopped 5"]);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A try whose hour comes while the workspace is away is made when it is back, in its chat; a message given just before the service stopped is known again although
    /// the workflow has another name by then; a process that fell after the answer does not take the answer away.
    #[tokio::test]
    async fn a_try_is_not_lost_with_the_workspace_nor_made_twice_with_a_new_name() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.fail(&c, "API Error: 503"); assert_eq!(pass(&app, 10).await[1], "s2:paused/network#1");
        core.down.store(true, Ordering::Relaxed); seen_by_hub(&app, "stopped"); assert_eq!(pass(&app, 320).await[1], "s2:paused/workspace_stopped#2");
        core.down.store(false, Ordering::Relaxed); seen_by_hub(&app, "running"); assert_eq!(pass(&app, 400).await[1], "s2:working#2");
        assert!(cur(&app, "s2").unwrap().chat == c && said(&core, &c, 1).starts_with("Your last turn broke off"));
        core.answer(&c, "whole"); core.with(&c, |x| { x.alive = false; x.status = "error".into(); }); assert_eq!(pass(&app, 410).await[1], "s2:done#2");
        assert_eq!(app.store.read(|x| flows::answer_of(x, "fl_1", 1, "s2", 2)).unwrap(), "whole");
        let _ = std::fs::remove_dir_all(dir);

        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); core.clock.store(T, Ordering::Relaxed);
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        *core.fault.lock().unwrap() = Some((3, Fault::KillAfter)); let a = app.clone();
        tokio::select! { _ = flowrun::advance(&a, "fl_1", 1, T) => panic!("the service was to stop"), _ = core.killed.notified() => {} }
        assert_eq!(core.with("chat-0001", |c| c.prompts.len()), 1);
        let app = crate::ids::tests::reopen(&app); seen_by_hub(&app, "running"); app.store.tx(|c| { c.execute("UPDATE flows SET name = 'Another', rev = 2", [])?; Ok(()) }).unwrap();
        pass(&app, 10).await; assert_eq!((core.with("chat-0001", |c| c.prompts.len()), cur(&app, "s2").unwrap().stage), (1, 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat that is being made while the owner stops the run is stopped when it comes; two steps of one name do not take each other's chat.
    #[tokio::test]
    async fn a_chat_that_comes_late_and_a_name_twice() {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        let a = app.clone(); *core.meanwhile.lock().unwrap() = Some((2, Box::new(move || { assert!(flowrun::stop(&a, "fl_1", 1, T).unwrap()); })));
        flowrun::advance(&app, "fl_1", 1, T).await; assert_eq!((run_state(&app).as_str(), core.ids("idle").len()), ("stopped", 1));
        flowrun::stops(&app, T).await; assert!(core.with("chat-0001", |c| !c.alive && c.prompts.is_empty()));
        let _ = std::fs::remove_dir_all(dir);

        let (app, core, dir) = world().await; core.clock.store(T, Ordering::Relaxed);
        let (mut a, mut b) = (agent("s2", "One."), agent("s3", "Two.")); (a["name"], b["name"]) = (json!(""), json!(""));
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), a, b], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); flowrun::advance(&app, "fl_1", 1, T).await;
        core.answer("chat-0001", "ok"); fault_in(&core, 6, Fault::DeafBefore);
        flowrun::advance(&app, "fl_1", 1, T).await; assert_eq!((st(&app)[2].as_str(), cur(&app, "s3").unwrap().chat, core.fault.lock().unwrap().is_none()), ("s3:working#1", String::new(), true));
        flowrun::advance(&app, "fl_1", 1, T + 1).await; assert_eq!(cur(&app, "s3").unwrap().chat, "chat-0002"); assert!(said(&core, "chat-0002", 0).starts_with("Two."));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two workflows of one name in one workspace, their steps of one name too, begin in the same minute, and the core gives no answer to either: two chats nobody has heard of. Each finds one of its own engine, and
    /// never both the same.
    #[tokio::test]
    async fn two_workflows_of_one_name_do_not_share_a_chat() {
        for engines in [["claude", "claude"], ["claude", "codex"], ["codex", "claude"]] {
            let (app, core, dir) = world().await; core.clock.store(T, Ordering::Relaxed);
            let of = |id: &str| { let rows = app.store.read(|c| flows::rows_of(c, id, 1)).unwrap(); rows.into_iter().rfind(|r| r.step == "s2").unwrap() };
            for (id, engine) in ["fl_1", "fl_2"].into_iter().zip(engines) {
                let mut a = agent("s2", &format!("The task of {id}.")); a["engine"] = json!(engine); a["name"] = json!("Look"); let g = graph(vec![json!({ "id": "s1", "kind": "start" }), a], &[("s1", "s2", "")]);
                assert!(flows::insert_flow(&app, &flows::Flow { id: id.into(), workspace: "ws".into(), name: "Night".into(), rev: 1, graph: g.to_string(), ..Default::default() }).unwrap());
                flowrun::start(&app, id, How::Hand("1"), None, T).unwrap(); *core.fault.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + 2, Fault::DeafAfter)); flowrun::advance(&app, id, 1, T).await; assert_eq!((of(id).chat.as_str(), of(id).state.as_str()), ("", "working"));
            }
            assert_eq!(core.chats.lock().unwrap().len(), 2); for k in 1..4 { let (a, b) = (app.clone(), app.clone()); tokio::join!(async move { flowrun::advance(&a, "fl_1", 1, T + 10 * k).await }, async move { flowrun::advance(&b, "fl_2", 1, T + 10 * k).await }); }
            let mut met = vec![]; for (id, engine) in ["fl_1", "fl_2"].into_iter().zip(engines) { let c = of(id).chat; assert!(!c.is_empty(), "{id}"); core.with(&c, |x| assert_eq!((x.prompts.len(), x.prompts[0].starts_with(&format!("The task of {id}.")), x.body["agent"].as_str()), (1, true, Some(engine)), "{id} {engines:?}")); met.push(c); }
            assert!(met[0] != met[1] && core.chats.lock().unwrap().len() == 2, "{engines:?}"); let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Two that random lives found. A message that came although nobody said so, and the workspace away right after it: back again, that step goes on, and the
    /// other way of the run waits. And a chat brought back for a message the day's money then refused has a process: a run stopped while its step stands in line
    /// again leaves none.
    #[tokio::test]
    async fn a_try_keeps_its_turn_and_leaves_no_process() {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s1", "s3", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        pass(&app, 0).await; core.fail("chat-0001", "invalid request 400"); *core.fault.lock().unwrap() = Some((10, Fault::DeafAfter)); pass(&app, 10).await;
        assert_eq!((core.ids("working"), cur(&app, "s3").unwrap().stage), (vec!["chat-0002".to_string()], 1));
        core.down.store(true, Ordering::Relaxed); assert_eq!(pass(&app, 20).await[1..], ["s2:failed/error#1", "s3:paused/workspace_stopped#1"]); assert!(press(&app, "s2", "retry", "", None, 25));
        core.down.store(false, Ordering::Relaxed); assert_eq!(pass(&app, 90).await[1..], ["s2:queued#2", "s3:working#1"]); assert_eq!(core.chats.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir);

        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.fail(&c, "API Error: 503"); pass(&app, 10).await; *core.meanwhile.lock().unwrap() = { let core2 = core.clone(); Some((core.count.load(Ordering::Relaxed) + 6, Box::new(move || *core2.budgets.lock().unwrap() = json!([{ "scope": "other", "blocked": true }])))) };
        assert_eq!(pass(&app, 320).await[1], "s2:paused/spending#2"); assert!(core.with(&c, |x| x.alive && x.prompts.len() == 1));
        *core.budgets.lock().unwrap() = json!([{ "scope": "total", "blocked": true }]); seen_by_hub(&app, "running"); app.store.tx(|t| { t.execute("UPDATE flow_steps SET state = 'queued', why = '', since = since + 1 WHERE state = 'paused'", [])?; Ok(()) }).unwrap();
        assert!(flowrun::stop(&app, "fl_1", 1, T + 330).unwrap()); flowrun::stops(&app, T).await; assert!(core.with(&c, |x| !x.alive));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The money of a day is counted over every run of it, also when there are more than are kept; the runs over their number go when they are two days old.
    #[tokio::test]
    async fn a_day_is_counted_whole_and_old_runs_go() {
        let (app, _core, dir) = world().await;
        app.store.put_kv("settings", &json!({ "timezone": "UTC" })).unwrap(); // T is 02:00
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 10.0));
        app.store.tx(|c| { for n in 1..=300_i64 { let at = if n <= 100 { T - 5 * 86_400 } else if n <= 150 { T - 3 * 3600 } else { T - 60 };
            c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at, ended_at, graph) VALUES ('fl_1', ?1, 'schedule', 'm:' || ?1, 1, 'done', ?2, ?2, '{}')", rusqlite::params![n, at])?;
            c.execute("INSERT INTO flow_steps (flow, run, step, attempt, state, since, begun_at, cost_usd) VALUES ('fl_1', ?1, 's2', 1, 'done', ?2, ?2, 0.05)", rusqlite::params![n, at])?; } Ok(()) }).unwrap();
        // 150 runs of today have spent 7.50, the 50 of yesterday evening do not count
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); flowrun::advance(&app, "fl_1", 301, T).await;
        let at = |n: i64| app.store.read(|c| Ok(flows::rows_of(c, "fl_1", n)?.last().map(|r| format!("{}/{}", r.state, r.why)))).unwrap();
        assert_eq!((at(301).as_deref(), at(100), at(101).as_deref()), (Some("working/"), None, Some("done/")));
        app.store.tx(|c| { c.execute("UPDATE flow_steps SET cost_usd = 2.6 WHERE run = 299", [])?; Ok(()) }).unwrap();
        flowrun::stop(&app, "fl_1", 301, T + 5).unwrap(); flowrun::stops(&app, T).await; flowrun::start(&app, "fl_1", How::Hand("2"), None, T + 10).unwrap(); flowrun::advance(&app, "fl_1", 302, T + 10).await;
        assert_eq!(at(302).as_deref(), Some("waiting/money"));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// "Send": what goes out, where to, once; and what is said when it did not go.
    #[tokio::test]
    async fn a_send_goes_once_or_says_why() {
        async fn sending(step: Value) -> (Arc<App>, std::path::PathBuf) {
            let (app, core, dir) = world().await;
            let mut s = step; (s["id"], s["kind"]) = (json!("s4"), json!("send"));
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y"), s], &[("s1", "s2", ""), ("s1", "s3", ""), ("s2", "s4", ""), ("s3", "s4", "")]), (0.0, 0.0));
            crate::channels::queue_for_tests(&app);
            flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
            for (n, said) in ["One.", "Two: ghp_abcdefghijklmnopqrstuvwxyz0123456789."].iter().enumerate() { pass(&app, 10 * n as i64).await; core.answer(&core.ids("working")[0], said); }
            (app, dir)
        }
        let text = |app: &App| app.store.read(|c| flows::answer_of(c, "fl_1", 1, "s4", 1)).unwrap();
        // (what the page reads: "What was sent" — nothing, until it has gone)
        let shown = |app: &Arc<App>| { let app = app.clone(); async move { let r = call(&app, "GET", "flows/fl_1/runs/1/steps/s4", None).await.1; (r["answer"]["text"].as_str().unwrap().to_string(), r["step"]["preview"].as_str().unwrap().to_string()) } };
        // to a channel: the answers under the names of their steps, below the words of the step or without them
        for (s, want) in [(json!({ "to": "channel", "channel": "ch_test" }), "**s2**\n\nOne.\n\n**s3**\n\nTwo: "), (json!({ "to": "channel", "channel": "ch_test", "text": " Morning! " }), "Morning!\n\n**s2**\n\nOne."), (json!({ "to": "channel", "channel": "ch_test", "text": "Only this", "with_answer": false }), "Only this")] {
            let (app, dir) = sending(s).await;
            assert_eq!(pass(&app, 30).await[3], "s4:working#1"); assert!(text(&app).starts_with(want), "{}", text(&app)); assert_eq!(shown(&app).await, Default::default(), "it lies in the queue");
            let jobs = app.store.outbox_pending("ch_test").unwrap(); let j = &jobs[0];
            assert_eq!((jobs.len(), j.id.as_str(), j.msg.title.as_str(), format!("{:?}", j.msg.body).contains("ghp_abcdef")), (1, "fl_1-1-s4-1", "Nightly tests", false));
            let mut j = j.clone(); (j.status, j.error) = ("failed".into(), Some("403".into())); app.store.outbox_put(&j).unwrap(); assert_eq!(pass(&app, 40).await[3], "s4:failed/not_sent#1"); assert_eq!(cur(&app, "s4").unwrap().error, "403"); assert_eq!(shown(&app).await, Default::default(), "it did not go");
            assert!(press(&app, "s4", "retry", "", None, 50)); pass(&app, 51).await; let mut j = app.store.outbox_job("fl_1-1-s4-2").unwrap().unwrap(); j.status = "sent".into(); app.store.outbox_put(&j).unwrap();
            assert_eq!(pass(&app, 60).await[3], "s4:done#2"); assert_eq!(run_state(&app), "done"); let (whole, top) = shown(&app).await; assert!(whole.starts_with(want) && top.starts_with(want), "{whole} | {top}");
            let _ = std::fs::remove_dir_all(dir);
        }
        let (app, dir) = sending(json!({ "to": "channel", "channel": "ch_other" })).await; assert_eq!(pass(&app, 30).await[3], "s4:failed/channel_gone#1"); let _ = std::fs::remove_dir_all(dir);
        // to the phone: nobody takes notifications; a device that is out of reach for a minute; one that takes it, also over an open app and with the switches off
        let (app, dir) = sending(json!({ "to": "phone", "text": "Ready", "with_answer": false })).await; assert_eq!(pass(&app, 30).await[3], "s4:failed/no_device#1"); let _ = std::fs::remove_dir_all(dir);
        let base = crate::push::tests::mock_push(Default::default()).await;
        let (app, dir) = sending(json!({ "to": "phone", "text": "Ready ghp_abcdefghijklmnopqrstuvwxyz0123456789", "with_answer": false })).await;
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/500"))).unwrap();
        let mut seen = vec![]; for k in 0..6 { seen.push(pass(&app, 30 + 10 * k).await[3].clone()); } assert_eq!(seen[4..], ["s4:working#1", "s4:failed/not_sent#1"]);
        let sub = crate::push::subs(&app.store)[0].endpoint.clone(); crate::push::remove(&app.store, &sub).unwrap(); crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        let mut p = crate::push::prefs(&app.store); (p.permission, p.error) = (false, false); app.store.put_kv("push.prefs", &serde_json::to_value(&p).unwrap()).unwrap();
        assert!(press(&app, "s4", "retry", "", None, 100)); assert_eq!(pass(&app, 101).await[3], "s4:done#2");
        let last = app.push.sent.lock().unwrap().last().cloned().unwrap(); assert_eq!((&last["kind"], &last["title"], last["body"].as_str().unwrap().starts_with("Ready "), last["body"].as_str().unwrap().contains("ghp_abcdef"), &last["force"], last.get("project")), (&json!("flow_send"), &json!("Nightly tests"), true, false, &json!(true), None));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The world around a scheme: engines, sign-ins, channels, devices and prices as they are now; what is not known is no problem, and a core that does not answer
    /// holds a list up for two seconds, once a minute.
    #[tokio::test]
    async fn what_is_not_known_is_no_problem() {
        let (app, core, dir) = world().await;
        let (mut a, mut b) = (agent("s2", "x"), agent("s3", "y"));
        (a["account"], b["engine"], b["account"], b["model"]) = (json!("anthropic-0a1b"), json!("codex"), json!("anthropic-0a1b"), json!("nobody"));
        let g = graph(vec![json!({ "id": "s1", "kind": "start" }), a, b, json!({ "id": "s4", "kind": "send" }), json!({ "id": "s5", "kind": "send", "to": "channel", "channel": "ch_test" })], &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s4", ""), ("s3", "s5", "")]);
        put_flow(&app, &g, (0.0, 0.0)); put_flow_id(&app, "fl_2", &g);
        let problems = |r: &Ask| r.1["flows"][0]["problems"].as_array().unwrap().iter().map(|p| format!("{} {}", p["step"].as_str().unwrap(), p["code"].as_str().unwrap())).collect::<Vec<_>>();
        let forget = || app.runs.flows.around.lock().unwrap().clear();
        core.slow_lists.store(5000, Ordering::Relaxed); let t = std::time::Instant::now();
        assert_eq!(problems(&call(&app, "GET", "flows", None).await), ["s4 no_device", "s5 channel_gone"]); let first = t.elapsed();
        let t = std::time::Instant::now(); call(&app, "GET", "flows", None).await;
        assert!(first.as_millis() < 3900 && t.elapsed().as_millis() < 1900, "both lists at once, two seconds, and not again: {first:?} {:?}", t.elapsed());
        // (nor does a press wait for the core's word on the day's money, or on a workspace Coder is silent about: a second or two, and the run begins)
        app.store.tx(|c| { c.execute("UPDATE flows SET graph = ?1 WHERE id = 'fl_2'", [graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]).to_string()])?; Ok(()) }).unwrap();
        seen_by_hub(&app, "unknown: silent"); let t = std::time::Instant::now(); assert_eq!(flows::in_the_way(&app, "fl_2", false).await, None); assert!(t.elapsed().as_millis() < 6500, "two seconds each: {:?}", t.elapsed()); seen_by_hub(&app, "running");
        core.slow_lists.store(0, Ordering::Relaxed); forget();
        *core.engines.lock().unwrap() = json!([{ "id": "claude", "installed": true }, { "id": "codex", "installed": false }]); *core.accounts.lock().unwrap() = json!([{ "id": "anthropic-0a1b", "provider": "anthropic", "needs_login": { "reason": "revoked", "at": "t", "message": "m" } }]);
        crate::channels::queue_for_tests(&app); app.store.tx(|c| { c.execute("UPDATE flows SET limit_run_usd = 1", [])?; Ok(()) }).unwrap();
        assert_eq!(problems(&call(&app, "GET", "flows", None).await), ["s2 login", "s3 engine_missing", "s3 account", "s3 price", "s4 no_device"]);
        assert_eq!(flows::in_the_way(&app, "fl_1", false).await, Some(("engine_missing".to_string(), "s3".to_string())));
        *core.engines.lock().unwrap() = Value::Null; forget(); *core.accounts.lock().unwrap() = json!([]);
        assert_eq!(problems(&call(&app, "GET", "flows", None).await), ["s2 account", "s3 account", "s3 price", "s4 no_device"]);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// What could not be asked is not remembered as asked. A service that has just begun knows no workspace yet, in one that stands there is nobody to ask, and in one that has just started nobody may answer at first: as
    /// soon as there is an answer an engine that is not installed is said, and a start refused — not a minute later. What was asked is not asked again within the minute.
    #[tokio::test]
    async fn an_engine_that_is_missing_is_said_as_soon_as_it_can_be_asked_for() {
        let (app, core, dir) = world().await; put_flow(&app, &graph(vec![start_step(), codex("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); let list = json!([{ "id": "claude", "installed": true }, { "id": "codex", "installed": false }]); *core.engines.lock().unwrap() = list.clone();
        // (`hears` — the hub hears its adapter; else it runs by Coder's word alone)
        let runs = |hears: bool| app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "hub": hears, "sessions": [], "ptys": [] })]);
        // what the page reads, twice, and how often the core was asked for the engines by then
        let said = || async { let mut all = vec![]; for _ in 0..2 { let (_, f) = call(&app, "GET", "flows/fl_1", None).await; all.push(f["problems"].as_array().unwrap().iter().map(|p| p["code"].as_str().unwrap().to_string()).collect::<Vec<_>>().join(" ")); } assert_eq!(all[0], all[1]); (all.remove(0), core.hits.lock().unwrap().iter().filter(|h| h.ends_with("/engines")).count()) };
        app.hub.set_unloaded(); assert_eq!(said().await, (String::new(), 0), "the service has just begun"); seen_by_hub(&app, "stopped"); assert_eq!(said().await, (String::new(), 0), "the workspace stands");
        runs(false); assert_eq!(said().await, ("engine_missing".into(), 1)); assert_eq!(flows::in_the_way(&app, "fl_1", false).await, Some(("engine_missing".to_string(), "s2".to_string()))); runs(true); assert_eq!(said().await, ("engine_missing".into(), 1), "it was answered");
        // nobody answers yet; then the hub hears the adapter, and it is asked once more — not at every breath of its socket
        app.runs.flows.around.lock().unwrap().clear(); *core.engines.lock().unwrap() = Value::Null; runs(false); assert_eq!(said().await, (String::new(), 2)); *core.engines.lock().unwrap() = list; assert_eq!(said().await, (String::new(), 2));
        for _ in 0..2 { runs(true); assert_eq!(said().await, ("engine_missing".into(), 3)); runs(false); assert_eq!(said().await, ("engine_missing".into(), 3)); }
        let _ = std::fs::remove_dir_all(dir);
    }
    // ---- an adapter, a core and an engine as they are, not as one would like them ----

    /// The hub's word of the workspace, and its records of the chats with the marks of their steps, as the frames of the adapter bring them.
    pub(super) fn hub_sees(app: &App, core: &Core, status: &str) {
        let marks: HashMap<String, Value> = app.store.read(|c| { let mut st = c.prepare("SELECT chat, flow, run, step FROM flow_chats")?; let v = st.query_map([], |r| Ok((r.get::<_, String>(0)?, json!({ "flow": r.get::<_, String>(1)?, "run": r.get::<_, i64>(2)?, "step": r.get::<_, String>(3)? }))))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap();
        let list: Vec<Value> = core.chats.lock().unwrap().iter().map(|(id, s)| { let mut v = info(id, s, core.clock.load(Ordering::Relaxed)); if let Some(b) = s.body.get("bot") { v["bot"] = b.clone(); } if let Some(m) = marks.get(id) { v["flow"] = m.clone(); } v }).collect();
        app.hub.set_projects(vec![json!({ "name": "ws", "status": status, "hub": true, "sessions": list, "ptys": [] })]);
    }
    async fn two_ways(limits: (f64, f64)) -> (Arc<App>, Arc<Core>, std::path::PathBuf, String) {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s1", "s3", "")]), limits);
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await;
        let chat = cur(&app, "s2").unwrap().chat;
        (app, core, dir, chat)
    }
    fn answer_is(app: &App, step: &str, attempt: i64) -> String { app.store.read(|c| flows::answer_of(c, "fl_1", 1, step, attempt)).unwrap() }

    /// "I have started them" is no answer: the sub-agents are waited for, and the turn the engine begins by itself for the report of the last one, which the record
    /// shows only from its first whole answer on.
    #[tokio::test]
    async fn a_turn_the_engine_begins_by_itself_is_waited_for() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.helps(&c, 2); assert_eq!((go(&app, 10).await.as_str(), go(&app, 100).await.as_str()), ("working#1", "working#1"));
        core.reports(&c); core.speaks(&c); core.answer(&c, "One is in."); assert_eq!(go(&app, 110).await, "working#1", "the other is at work");
        core.reports(&c); for at in [120, 220, 400] { assert_eq!((go(&app, at).await.as_str(), core.with(&c, |x| (x.status.clone(), x.tasks.len()))), ("working#1", ("idle".to_string(), 0)), "it thinks, and the record says idle"); }
        core.speaks(&c); assert_eq!(go(&app, 410).await, "working#1"); core.answer(&c, "Both are fine."); assert_eq!((go(&app, 420).await.as_str(), go(&app, 422).await.as_str()), ("working#1", "done#1"), "a second look finds the journal as it was");
        assert!(answer_is(&app, "s2", 1) == "Both are fine." && !said(&core, &cur(&app, "s3").unwrap().chat, 0).contains("I have started"));
        let _ = std::fs::remove_dir_all(dir);
        // a command it left running ends within the five minutes, and nothing follows: the answer is taken a little later. (The minutes of the next one are its own)
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        let command = || { core.event(&c, json!({ "kind": "task", "subtype": "task_started", "task_id": "b1", "task_type": "local_bash" })); core.with(&c, |x| x.tasks = vec![json!({ "task_id": "b1", "task_type": "local_bash" })]); };
        command(); core.answer(&c, "Served."); assert_eq!(go(&app, 10).await, "working#1");
        core.with(&c, |x| x.tasks.clear()); core.event(&c, json!({ "kind": "task", "subtype": "task_notification", "task_id": "b1", "status": "completed" })); assert_eq!((go(&app, 100).await.as_str(), go(&app, 195).await.as_str()), ("working#1", "done#1"));
        assert_eq!(answer_is(&app, "s2", 1), "Served.");
        let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, "Served."); core.with(&c, |x| x.tasks = vec![json!({ "task_type": "local_bash" })]); go(&app, 10).await; go(&app, 250).await;
        core.speaks(&c); go(&app, 260).await; core.answer(&c, "Served anew."); core.with(&c, |x| x.tasks = vec![json!({ "task_type": "local_bash" })]);
        assert_eq!((go(&app, 270).await.as_str(), go(&app, 500).await.as_str(), go(&app, 571).await.as_str()), ("working#1", "working#1", "done#1"));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// Steps that leave work behind, event by event as Claude Code 2.1.357 wrote them on a live server (from the message on), a look at every place of them. A turn
    /// that ends while reports lie in line is followed within 20 ms by an empty turn for every report it has heard, and by the next real one; in between the record
    /// says "at rest", without tasks. The last answer has such an empty turn behind it too. `+h0` a sub-agent began, `+b0` a command, `~` and `-` it is over, `as`
    /// something the agent did, `sub` something of a sub-agent's, `:idle` the record from here on.
    const TOGETHER: &str = "sys as as as +h0 +h1 tr tr sys say=Both_are_started,_I_am_waiting. end :idle sub :working sub sub ~h0 -h0 init sys as as as say=The_first_has_answered_“birch”._Waiting_for_the_second. end :idle init nil sub ~h1 -h1 init sys say=birch,_anchor :working end :idle init nil";
    const THREE: &str = "sys as as as as +h0 +h1 +h2 tr tr tr sys say=Started_three,_waiting. end :idle sub :working sub sub ~h0 -h0 init sys sub sub sub ~h1 -h1 sub sub sub ~h2 -h2 as say=One_has_answered:_“birch”._Waiting_for_the_others. end :idle init nil init nil init nil init sys as :working say=birch,_anchor,_boat end :idle init nil";
    /// … and the run of an hour before (helpers168.log), in which it answered twice before its last word.
    const TWICE: &str = "sys as as as +h0 +h1 +h2 tr tr tr sys say=Started_three,_waiting. end :idle sub :working sub ~h0 -h0 init sys sub ~h1 -h1 sub ~h2 -h2 say=Of_three_one_has_answered:_“anchor”. end :idle init nil init sys as :working say=Two_of_three_have_answered._Waiting_for_one. end :idle init nil init sys as :working say=birch,_anchor,_boat end :idle init nil";
    const COMMAND: &str = "sys as as +b0 tr sys say=The_command_is_started,_waiting. end :idle ~b0 -b0 init sys as :working say=anchor end :idle";
    fn replay(core: &Core, id: &str, log: &[&str]) {
        for w in log {
            let (task, text) = (w.get(1..).unwrap_or(""), |t: &str| json!([{ "type": "text", "text": t }]));
            let of = |sub: &str, st: &str| { let mut e = json!({ "kind": "task", "subtype": sub, "task_id": task, "status": st }); if sub == "task_started" { e["task_type"] = json!(if task.starts_with('h') { "local_agent" } else { "local_bash" }); } core.event(id, e.clone()); e };
            match *w {
                "sys" => { core.event(id, json!({ "kind": "system", "subtype": "status" })); } "init" => { core.event(id, json!({ "kind": "init" })); } "tr" => { core.event(id, json!({ "kind": "tool_result", "parent_tool_use_id": null, "content": [] })); }
                "as" => { core.event(id, json!({ "kind": "assistant", "parent_tool_use_id": null, "content": [{ "type": "tool_use", "id": "t", "name": "Agent", "input": {} }] })); } "sub" => { core.event(id, json!({ "kind": "assistant", "parent_tool_use_id": "t", "content": text("I am a helper.") })); }
                "end" => { let said = core.with(id, |c| super::text_in(c.events.last().unwrap())); core.event(id, json!({ "kind": "result", "subtype": "success", "is_error": false, "text": said })); core.with(id, |c| { c.turns += 1; c.cost += 0.25; }); } "nil" => { core.event(id, json!({ "kind": "result", "subtype": "success", "is_error": false, "text": "" })); }
                w if w.starts_with("say=") => { core.event(id, json!({ "kind": "assistant", "parent_tool_use_id": null, "content": text(&w[4..].replace('_', " ")) })); }
                w if w.starts_with(':') => { core.event(id, json!({ "kind": "status", "status": task })); core.with(id, |c| c.status = task.into()); }
                w if w.starts_with('+') => { let e = of("task_started", "running"); core.with(id, |c| c.tasks.push(e)); } w if w.starts_with('~') => { of("task_updated", "completed"); } w if w.starts_with('-') => { of("task_notification", "completed"); core.with(id, |c| c.tasks.retain(|t| t["task_id"] != task)); }
                w => panic!("{w}"),
            }
        }
    }
    #[tokio::test]
    async fn what_an_agent_leaves_behind_is_waited_for_at_every_moment() {
        for (log, last) in [(TOGETHER, "birch, anchor"), (THREE, "birch, anchor, boat"), (TWICE, "birch, anchor, boat"), (COMMAND, "anchor")] {
            let log: Vec<&str> = log.split(' ').collect();
            // one step whose looks fall between two turns every time
            let (app, core, dir, c) = one((0.0, 0.0)).await; let (mut done, mut at) = (0, 10);
            for (k, _) in log.iter().enumerate().filter(|(k, w)| **w == ":idle" && log[k - 1] == "end") { replay(&core, &c, &log[done..=k]); assert_eq!((go(&app, at).await.as_str(), core.with(&c, |x| x.alive)), ("working#1", true), "{at} s: {}", log[k - 2]); (done, at) = (k + 1, at + 4); }
            replay(&core, &c, &log[done..]); go(&app, at).await; assert_eq!((go(&app, at + 2).await.as_str(), answer_is(&app, "s2", 1).as_str()), ("done#1", last)); let _ = std::fs::remove_dir_all(dir);
            // (a look at a record that says "at work" is no question)
            let rests = |cut: usize| log[..cut].iter().rfind(|w| w.starts_with(':')).is_some_and(|w| *w == ":idle") && log[..cut].iter().filter(|w| w.starts_with("+h")).count() == log[..cut].iter().filter(|w| w.starts_with("-h")).count();
            for cut in (1..=log.len()).filter(|c| rests(*c)) {
                let (app, core, dir, c) = one((0.0, 0.0)).await; let at = || format!("a look after {cut} of {} ({})", log.len(), log[..cut].last().unwrap());
                // (the rest of it comes before the next look: what the engine writes between two turns takes it no second)
                replay(&core, &c, &log[..cut]); assert_eq!((go(&app, 10).await.as_str(), core.with(&c, |x| x.alive)), ("working#1", true), "{}", at());
                replay(&core, &c, &log[cut..]); assert_eq!((go(&app, 11).await.as_str(), core.with(&c, |x| x.alive)), ("working#1", true), "{}, and one a second later", at());
                assert_eq!((go(&app, 14).await.as_str(), answer_is(&app, "s2", 1).as_str()), ("done#1", last), "{}, and all of it", at());
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        // a long journal: what was at work has left its tail since, and is remembered
        let (app, core, dir, c) = one((0.0, 0.0)).await; replay(&core, &c, &["sys", "as", "+h0", "tr", "say=Waiting.", "end", ":idle"]); assert_eq!(go(&app, 10).await, "working#1");
        replay(&core, &c, &["~h0", "-h0", "init", "as", ":working"]); replay(&core, &c, &vec!["sys"; 1000]); replay(&core, &c, &["say=Answered.", "end", ":idle"]); assert_eq!((go(&app, 20).await.as_str(), go(&app, 22).await.as_str()), ("working#1", "done#1")); let _ = std::fs::remove_dir_all(dir);
        // a step that left nothing at work is not kept waiting
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "Fine."); assert_eq!(go(&app, 10).await, "done#1"); let _ = std::fs::remove_dir_all(dir);
    }
    /// … and when the process goes in the middle of that, what was said before is no answer either; an answer nothing followed is one, whatever became of its process.
    #[tokio::test]
    async fn helpers_cut_off_are_no_answer() {
        for reported in [false, true] {
            let (app, core, dir, c) = one((0.0, 0.0)).await;
            core.helps(&c, 1); go(&app, 10).await; if reported { core.reports(&c); go(&app, 20).await; }
            core.restart(); assert_eq!((go(&app, 30).await.as_str(), go(&app, 40).await.as_str()), ("working#1", "paused/cut#1")); assert!(cur(&app, "s2").unwrap().unpriced);
            assert_eq!(go(&app, 400).await, "working#2"); assert!(said(&core, &c, 1).starts_with("Your last turn was cut off"));
            let _ = std::fs::remove_dir_all(dir);
            let (app, core, dir, c) = one((0.0, 0.0)).await;
            core.helps(&c, 1); go(&app, 10).await; if reported { core.reports(&c); }
            core.gone(&c); go(&app, 30).await; assert_eq!((go(&app, 40).await.as_str(), cur(&app, "s2").unwrap().error.as_str()), ("failed/died#1", ""));
            let _ = std::fs::remove_dir_all(dir);
        }
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, "All of it."); core.gone(&c); assert_eq!(go(&app, 10).await, "done#1");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// An engine that is not there, or breaks at its start, is told within two looks: the message in the queue goes to nobody. Nor does one the owner's "Stop" holds.
    #[tokio::test]
    async fn an_engine_that_does_not_start_is_said_at_once() {
        let (app, core, dir) = world().await; core.broken.store(true, Ordering::Relaxed);
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); go(&app, 0).await;
        let c = cur(&app, "s2").unwrap().chat; assert_eq!((go(&app, 10).await.as_str(), core.with(&c, |x| x.queued.len())), ("working#1", 1)); core.up(&c);
        assert_eq!((go(&app, 20).await.as_str(), go(&app, 30).await.as_str(), cur(&app, "s2").unwrap().error.as_str()), ("working#1", "failed/engine_down#1", ""));
        let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.with(&c, |x| x.queued.push(json!({ "id": "o1", "content": [{ "type": "text", "text": "and the docs" }] }))); core.stopped(&c); assert_eq!((go(&app, 10).await.as_str(), core.with(&c, |x| x.queued.len())), ("stopped/owner#1", 1));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A refusal of the core is no silence: an account that is gone fells the step with the core's words, it does not circle as a workspace that does not answer.
    #[tokio::test]
    async fn an_account_that_is_gone_is_said_at_once() {
        let (app, core, dir) = world().await;
        let mut a = agent("s2", "x"); a["account"] = json!("gone");
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), a], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        assert_eq!((go(&app, 0).await.as_str(), cur(&app, "s2").unwrap().error.as_str()), ("failed/not_started#1", "account gone not found")); assert!(core.chats.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A workspace stopped on Friday in the middle of a turn and started on Monday: its adapter brings that chat back no more, and the step goes on all the same, in its chat.
    #[tokio::test]
    async fn a_weekend_without_the_workspace() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.away(); core.down.store(true, Ordering::Relaxed); seen_by_hub(&app, "stopped"); assert_eq!(go(&app, 10).await, "paused/workspace_stopped#1");
        let monday = 3 * 86_400; core.down.store(false, Ordering::Relaxed); seen_by_hub(&app, "running"); let mut seen = vec![]; for k in 0..7 { seen.push(go(&app, monday + 10 * k).await); }
        assert_eq!((&seen[0], &seen[5], &seen[6]), (&"working#1".to_string(), &"paused/cut#1".into(), &"paused/cut#1".into()), "{seen:?}");
        assert_eq!((go(&app, monday + 400).await.as_str(), core.with(&c, |x| (x.alive, x.prompts.len()))), ("working#2", (true, 2)));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// An adapter that was started anew comes back to its chats one after another, and writes nothing of its going: a chat without a process in between has not failed.
    #[tokio::test]
    async fn an_adapter_that_comes_back_slowly_fells_nothing() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.away(); for k in 1..5 { assert_eq!(go(&app, 10 * k).await, "working#1"); } core.back(&c); go(&app, 60).await; assert_eq!(go(&app, 70).await, "paused/cut#1");
        let _ = std::fs::remove_dir_all(dir);
        // the message was still in the queue: it is worked on when the chat is back
        let (app, core, dir) = world().await; core.slow.store(true, Ordering::Relaxed);
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); go(&app, 0).await;
        let c = cur(&app, "s2").unwrap().chat; core.away(); for k in 1..5 { assert_eq!(go(&app, 10 * k).await, "working#1"); } core.back(&c); core.up(&c); core.answer(&c, "ok");
        assert_eq!((go(&app, 60).await.as_str(), core.with(&c, |x| x.prompts.len())), ("done#1", 1));
        let _ = std::fs::remove_dir_all(dir);
        // a question given up meanwhile, its stop paid when there was no process to stop: worked on after all, it is stopped, and does not go on beside the next step
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), json!({ "id": "s3", "kind": "condition", "question": "All well?" })], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0));
        flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Fine."); pass(&app, 10).await;
        core.slow.store(true, Ordering::Relaxed); assert!(press(&app, "s3", "again", "", None, 20)); pass(&app, 30).await; assert_eq!(core.with(&c, |x| x.queued.len()), 1);
        core.away(); core.down.store(true, Ordering::Relaxed); assert_eq!(pass(&app, 40).await[2], "s3:waiting/workspace_stopped#2"); core.down.store(false, Ordering::Relaxed); pass(&app, 50).await;
        core.back(&c); core.up(&c); hub_sees(&app, &core, "running"); assert_eq!(core.ids("working"), [c.clone()]);
        pass(&app, 70).await; assert!(core.ids("working").is_empty()); assert_eq!(st(&app)[2], "s3:waiting/workspace_stopped#2");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// One agent at a time in the folder: a repeated step does not begin beside its old chat, which the owner has gone on in; nor the other way of a run while the pool may
    /// bring a chat back, or while the owner writes in one; nor a new run beside the last one.
    #[tokio::test]
    async fn no_agent_begins_beside_another() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.fail(&c, "invalid request 400"); go(&app, 10).await; owner_says(&core, &app, &c, "go on").await; assert!(press(&app, "s2", "retry", "", None, 20));
        assert_eq!((go(&app, 21).await.as_str(), core.ids("working")), ("queued#2", vec![c.clone()])); flowrun::stops(&app, T).await; assert_eq!(go(&app, 22).await, "working#2"); assert_eq!(core.ids("working"), [cur(&app, "s2").unwrap().chat]);
        let _ = std::fs::remove_dir_all(dir);
        // the pool comes two minutes after the step was closed for the limit
        let (app, core, dir, c) = two_ways((0.0, 0.0)).await;
        core.fail(&c, "429 usage limit"); core.with(&c, |x| x.limit = true); pass(&app, 10).await; assert_eq!(pass(&app, 101).await[1..], ["s2:paused/limit#1", "s3:queued#1"]); core.pool(&c);
        for at in [220, 300, 390] { assert_eq!(pass(&app, at).await[1..], ["s2:paused/limit#1", "s3:queued#1"]); } assert_eq!(pass(&app, 402).await[1..], ["s2:working#1", "s3:queued#1"]);
        core.answer(&c, "Done after all."); assert_eq!(pass(&app, 410).await[1..], ["s2:done#1", "s3:working#1"]);
        let _ = std::fs::remove_dir_all(dir);
        // … and nobody says so when the term comes, a look or the journal lost on its way: whose the chat is by now is asked again, the turn is not given away
        // (the two before them are asked by `stops`: whose turn runs in it)
        for lost in [3, 4] {
            let (app, core, dir, c) = two_ways((0.0, 0.0)).await;
            core.fail(&c, "429 usage limit"); core.with(&c, |x| x.limit = true); pass(&app, 10).await; pass(&app, 101).await; core.pool(&c); hub_sees(&app, &core, "running"); *core.fault.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + lost, Fault::DeafBefore));
            assert_eq!(pass(&app, 402).await[1..], ["s2:paused/limit#1", "s3:queued#1"], "{lost}"); assert!(core.fault.lock().unwrap().is_none()); assert_eq!(pass(&app, 412).await[1..], ["s2:working#1", "s3:queued#1"], "{lost}"); let _ = std::fs::remove_dir_all(dir);
        }
        // (a journal that never reads does not hold the step for ever: its next try says what is the matter)
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.fail(&c, "API Error: 503"); pass(&app, 10).await; core.unread.store(true, Ordering::Relaxed); let mut seen = vec![]; for k in 0..7 { seen.push(pass(&app, 320 + 10 * k).await[1].clone()); }
        assert_eq!((seen[4].as_str(), seen[6].as_str(), cur(&app, "s2").unwrap().error.as_str()), ("s2:paused/network#1", "s2:failed/not_started#2", "the answer is over the limit of 16 MiB")); let _ = std::fs::remove_dir_all(dir);
        // two that stood without the day's money when the workspace went: neither had the turn, so back again they stand in line, one behind the other (a life of 4000 found them at work together)
        let (app, core, dir, c) = two_ways((0.0, 0.0)).await; core.fail(&c, "API Error: 503"); pass(&app, 10).await; core.fail(&cur(&app, "s3").unwrap().chat, "API Error: 503"); assert_eq!(pass(&app, 20).await[1..], ["s2:paused/network#1", "s3:paused/network#1"]);
        *core.budgets.lock().unwrap() = json!([{ "scope": "other", "blocked": true }]); assert_eq!(pass(&app, 330).await[1..], ["s2:paused/spending#2", "s3:paused/spending#2"]);
        core.away(); core.down.store(true, Ordering::Relaxed); seen_by_hub(&app, "stopped"); assert_eq!(pass(&app, 340).await[1..], ["s2:paused/workspace_stopped#2", "s3:paused/workspace_stopped#2"]);
        *core.budgets.lock().unwrap() = Value::Null; core.down.store(false, Ordering::Relaxed); seen_by_hub(&app, "running"); assert_eq!(pass(&app, 410).await[1..], ["s2:working#2", "s3:queued#2"]); assert_eq!(core.ids("working"), [c.clone()]);
        core.answer(&c, "Done."); assert_eq!(pass(&app, 420).await[1..], ["s2:done#2", "s3:working#2"]); let _ = std::fs::remove_dir_all(dir);
        // it does not come: the other way has its turn after five minutes
        let (app, core, dir, c) = two_ways((0.0, 0.0)).await;
        core.fail(&c, "429 usage limit"); pass(&app, 10).await; pass(&app, 101).await; assert_eq!(pass(&app, 402).await[1..], ["s2:working#2", "s3:queued#1"]); core.fail(&c, "429 usage limit"); pass(&app, 410).await; pass(&app, 501).await;
        assert_eq!((pass(&app, 790).await[2].as_str(), pass(&app, 802).await[2].as_str()), ("s3:queued#1", "s3:working#1"));
        let _ = std::fs::remove_dir_all(dir);
        // the owner writes into the chat of the step that fell: the other way waits until it is at rest
        let (app, core, dir, c) = two_ways((0.0, 0.0)).await;
        core.fail(&c, "invalid request 400"); owner_says(&core, &app, &c, "why?").await; hub_sees(&app, &core, "running"); core.with(&c, |x| x.status = "idle".into()); core.event(&c, json!({ "kind": "result", "is_error": true, "text": "400" }));
        assert_eq!(pass(&app, 10).await[1..], ["s2:failed/error#1", "s3:queued#1"]);
        // …and until the sub-agents his next question has started are back
        owner_says(&core, &app, &c, "Look again.").await; core.helps(&c, 1); hub_sees(&app, &core, "running"); assert_eq!(pass(&app, 20).await[2], "s3:queued#1");
        // …and has answered him, in a turn begun by itself that its record does not show before the first whole answer (a life of 4000: the pool's)
        core.reports(&c); hub_sees(&app, &core, "running"); assert_eq!(pass(&app, 30).await[2], "s3:queued#1"); fault_in(&core, 1, Fault::Sick); assert_eq!(pass(&app, 31).await[2], "s3:queued#1", "the core's own error says nothing of him"); assert!(core.fault.lock().unwrap().is_none()); core.speaks(&c); core.answer(&c, "That is why."); hub_sees(&app, &core, "running");
        // (a chat whose journal does not read holds nobody)
        core.unread.store(true, Ordering::Relaxed); assert_eq!(pass(&app, 40).await[2], "s3:working#1");
        let _ = std::fs::remove_dir_all(dir);
        // a run stopped and another begun in one breath
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        assert!(flowrun::stop(&app, "fl_1", 1, T + 5).unwrap()); flowrun::start(&app, "fl_1", How::Hand("2"), None, T + 5).unwrap(); flowrun::advance(&app, "fl_1", 2, T + 5).await; assert_eq!(core.ids("working"), [c.clone()]);
        flowrun::stops(&app, T).await; flowrun::advance(&app, "fl_1", 2, T + 6).await; assert!(core.ids("working").len() == 1 && core.ids("working")[0] != c);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A chat that goes back to work by itself when its step has given the turn away and the other way of the run has it: two do not work in one folder (a life of 8000). It is stopped, its step stands until its
    /// term and goes on behind the other one. The owner's own turn there is his.
    #[tokio::test]
    async fn a_chat_that_comes_back_beside_another_is_stopped() {
        // the pool, later than the five minutes: seen by the hub, or by nobody yet when the term comes
        for early in [true, false] {
            let (app, core, dir, c) = two_ways((0.0, 0.0)).await;
            for (at, falls) in [(10, true), (101, false), (402, false), (410, true), (501, false), (802, false)] { if falls { core.fail(&c, "429 usage limit"); } pass(&app, at).await; }
            assert_eq!(st(&app)[1..], ["s2:paused/limit#2", "s3:working#1"]); let other = cur(&app, "s3").unwrap().chat;
            hub_sees(&app, &core, "running"); core.pool(&c); assert_eq!(core.ids("working").len(), 2);
            if early { hub_sees(&app, &core, "running"); assert_eq!(pass(&app, 812).await[1..], ["s2:paused/limit#2", "s3:working#1"]); assert_eq!(core.ids("working"), [other.clone()]); }
            else { assert_eq!(pass(&app, 1402).await[1..], ["s2:paused/limit#2", "s3:working#1"], "one works at a time"); hub_sees(&app, &core, "running"); }
            assert_eq!(pass(&app, 1412).await[1..], ["s2:queued#3", "s3:working#1"]); assert_eq!(core.ids("working"), [other.clone()]);
            core.answer(&other, "Done."); hub_sees(&app, &core, "running"); assert_eq!(pass(&app, 1420).await[1..], ["s2:working#3", "s3:done#1"]); assert_eq!((core.ids("working"), core.with(&c, |x| x.prompts.len())), (vec![c.clone()], 3));
            let _ = std::fs::remove_dir_all(dir);
        }
        // (nobody else has the turn: it works on, and is the same try when the term comes)
        let (app, core, dir, c) = one((0.0, 0.0)).await; for (at, falls) in [(10, true), (101, false), (402, false), (410, true), (501, false), (802, false)] { if falls { core.fail(&c, "429 usage limit"); } pass(&app, at).await; }
        core.pool(&c); hub_sees(&app, &core, "running"); assert_eq!((pass(&app, 812).await[1].as_str(), pass(&app, 1402).await[1].as_str(), core.ids("working")), ("s2:paused/limit#2", "s2:working#2", vec![c])); let _ = std::fs::remove_dir_all(dir);
        // the adapter, with the message still in the queue of a chat it had not come to for six looks; and in line behind the other one, after its term
        for at in [80, 400] {
            let (app, core, dir) = world().await; core.slow.store(true, Ordering::Relaxed);
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s1", "s3", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
            pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.away(); for k in 1..7 { pass(&app, 10 * k).await; }
            assert_eq!(st(&app)[1..], ["s2:paused/cut#1", "s3:working#1"]); let other = cur(&app, "s3").unwrap().chat; core.up(&other); if at > 380 { assert_eq!(pass(&app, 390).await[1], "s2:queued#2"); }
            let was = st(&app); core.back(&c); core.up(&c); assert_eq!(core.ids("working").len(), 2); hub_sees(&app, &core, "running"); assert_eq!(pass(&app, at).await, was); assert_eq!(core.ids("working"), [other]);
            let _ = std::fs::remove_dir_all(dir);
        }
        let (app, core, dir, c) = two_ways((0.0, 0.0)).await; core.fail(&c, "API Error: 503"); assert_eq!(pass(&app, 10).await[1..], ["s2:paused/network#1", "s3:working#1"]);
        owner_says(&core, &app, &c, "why?").await; hub_sees(&app, &core, "running"); pass(&app, 40).await; assert_eq!(core.ids("working").len(), 2, "he is answered");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A stop that cannot be paid does not hold the step behind it for ever and without a word: it says what is the matter with the workspace.
    #[tokio::test]
    async fn a_stop_owed_to_a_workspace_that_is_away_holds_nothing() {
        for (what, want) in [("silent", "s4:paused/workspace_away#1"), ("stopped", "s4:paused/workspace_stopped#1"), ("deleted", "s4:failed/workspace_gone#1")] {
            let (app, core, dir) = world().await;
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": "All well?" }), agent("s4", "Repair.")], &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s4", "no")]), (0.0, 0.0));
            flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; core.answer(&cur(&app, "s2").unwrap().chat, "Fine."); pass(&app, 10).await; assert!(press(&app, "s3", "again", "", None, 20)); pass(&app, 21).await;
            core.mute.store(true, Ordering::Relaxed); for k in 3..10 { pass(&app, 10 * k).await; } assert_eq!(st(&app)[2], "s3:waiting/workspace_away#2");
            if what == "deleted" { app.hub.set_projects(vec![]) } else if what == "stopped" { seen_by_hub(&app, "stopped") } assert!(press(&app, "s3", "no", "", None, 200)); for k in 0..6 { pass(&app, 210 + 10 * k).await; } assert_eq!(st(&app)[3], want);
            core.mute.store(false, Ordering::Relaxed); if what == "silent" { pass(&app, 330).await; assert_eq!(pass(&app, 331).await[3], "s4:working#1"); }
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    /// While Coder is silent the hub's word for a workspace is `unknown: …`: that is no "stopped". The core is asked, and only it says that.
    #[tokio::test]
    async fn a_silent_coder_skips_nothing() {
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start", "how": "schedule", "cron": "0 3 * * *" }), agent("s2", "x"), agent("s3", "y")], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0));
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap(); app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1, cron = '0 3 * * *', minute = ?1", rusqlite::params![T / 60 - 60])?; Ok(()) }).unwrap();
        seen_by_hub(&app, "unknown: coder does not answer"); flowrun::schedule(&app, T + 5).await; assert_eq!(runs(&app), ["1 open 5"]);
        assert_eq!(pass(&app, 10).await[1], "s2:working#1"); core.answer(&cur(&app, "s2").unwrap().chat, "ok"); assert_eq!(pass(&app, 20).await[2], "s3:working#1");
        core.away(); core.down.store(true, Ordering::Relaxed); assert_eq!(pass(&app, 30).await[2], "s3:paused/workspace_stopped#1"); assert!(flowrun::stop(&app, "fl_1", 1, T + 40).unwrap());
        assert_eq!(flows::in_the_way(&app, "fl_1", true).await, Some(("workspace_stopped".to_string(), String::new()))); core.down.store(false, Ordering::Relaxed); core.mute.store(true, Ordering::Relaxed); assert_eq!(flows::in_the_way(&app, "fl_1", true).await, None, "one that does not answer is no reason");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The stops owed go to the workspaces side by side: one that hangs holds up its own alone.
    #[tokio::test]
    async fn a_hanging_workspace_holds_nobody_elses_stops() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        app.store.tx(|t| { for k in 0..6 { t.execute("INSERT INTO flow_chats (workspace, chat, flow, run, step, made_at, stop) VALUES ('slow', 'x' || ?1, 'fl_9', 1, 's2', 1, 1)", rusqlite::params![k])?; } Ok(()) }).unwrap();
        app.hub.set_projects(["slow", "ws"].map(|n| json!({ "name": n, "status": "running", "sessions": [], "ptys": [] })).to_vec()); core.hangs.store(400, Ordering::Relaxed); assert!(flowrun::stop(&app, "fl_1", 1, T + 5).unwrap());
        // (told by what the other was asked meanwhile, not by the clock: one after another, all its six stops would come first)
        let a = app.clone(); let all = tokio::spawn(async move { flowrun::stops(&a, T).await }); let slow = || core.hits.lock().unwrap().iter().filter(|h| h.contains("/projects/slow/")).count();
        while core.with(&c, |x| x.alive) { assert!(slow() < 6, "it waits for the other"); tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        all.await.unwrap(); assert_eq!(app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM flow_chats WHERE stop = 1", [], |r| r.get::<_, i64>(0))?)).unwrap(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// What a turn without an end has cost nobody knows: the step says so, and does not show nothing.
    #[tokio::test]
    async fn a_turn_without_an_end_is_not_free() {
        let price = |app: &App| cur(app, "s2").map(|r| (r.cost_usd, r.unpriced)).unwrap();
        let (app, core, dir, _) = one((0.0, 0.0)).await; core.restart(); go(&app, 10).await; assert_eq!((go(&app, 20).await.as_str(), price(&app)), ("paused/cut#1", (0.0, true))); let _ = std::fs::remove_dir_all(dir);
        let (app, _core, dir, _) = one((0.0, 0.0)).await; go(&app, 10).await; assert!(flowrun::stop(&app, "fl_1", 1, T + 20).unwrap()); assert_eq!(price(&app), (0.0, true)); let _ = std::fs::remove_dir_all(dir);
        let (app, _core, dir, _) = one((0.0, 0.0)).await; let mut at = 0; while go(&app, at).await == "working#1" { at += 60; } assert_eq!((cur(&app, "s2").unwrap().why.as_str(), price(&app)), ("time", (0.0, true))); let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "ok"); go(&app, 10).await; assert_eq!(price(&app), (0.25, false)); let _ = std::fs::remove_dir_all(dir);
        // … nor when the chat is deleted under it, the owner takes it into the terminal, its workspace goes, or stands while the run is stopped; one whose turn had ended is told what it cost
        for how in ["deleted", "terminal", "workspace gone", "stopped with it"] {
            let (app, core, dir, c) = one((0.0, 0.0)).await; go(&app, 10).await;
            match how { "deleted" => { core.chats.lock().unwrap().remove(&c); core.chats.lock().unwrap().insert("other".into(), Chat::default()); } "terminal" => core.terminal(&c, true), "workspace gone" => app.hub.set_projects(vec![]), _ => { core.away(); core.down.store(true, Ordering::Relaxed); } }
            core.mute.store(how == "workspace gone", Ordering::Relaxed); for k in 2..9 { go(&app, 10 * k).await; } if how == "stopped with it" { assert_eq!(go(&app, 100).await, "paused/workspace_stopped#1"); assert!(flowrun::stop(&app, "fl_1", 1, T + 110).unwrap()); }
            assert_eq!((price(&app), ["failed", "stopped"].contains(&cur(&app, "s2").unwrap().state.as_str())), ((0.0, true), true), "{how}"); let _ = std::fs::remove_dir_all(dir);
        }
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.fail(&c, "API Error: 503"); core.with(&c, |x| x.cost = 0.1); go(&app, 10).await; app.hub.set_projects(vec![]); for k in 2..9 { go(&app, 10 * k).await; } assert_eq!((cur(&app, "s2").unwrap().why.as_str(), price(&app)), ("workspace_gone", (0.1, false))); let _ = std::fs::remove_dir_all(dir);
    }
    /// A chat has one bill for all its tries, and each try is counted once — also when the service died with the message of a later one on its way, and found it there afterwards.
    #[tokio::test]
    async fn a_chat_that_goes_on_is_paid_once() {
        for dies in [false, true] {
            let (app, core, dir) = world().await; core.clock.store(T, Ordering::Relaxed);
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), json!({ "id": "s3", "kind": "condition", "question": "Well?" }), json!({ "id": "s4", "kind": "ask" })], &[("s1", "s2", ""), ("s2", "s3", ""), ("s2", "s4", "")]), (0.0, 0.0));
            flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Hm."); pass(&app, 10).await;
            // the same chat twice more: the question once again, then the remark
            let mut app = app; for (step, what, text, said) in [("s3", "again", "", "ANSWER: yes"), ("s4", "return", "Shorter.", "Ok.\nANSWER: yes")] {
                let at = T + if what == "again" { 20 } else { 60 }; assert!(press(&app, step, what, text, None, at - T));
                if dies { let n = core.with(&c, |x| x.prompts.len()); *core.fault.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + 5, Fault::KillAfter)); let a = app.clone(); tokio::select! { _ = flowrun::advance(&a, "fl_1", 1, at + 1) => panic!("the service was to stop"), _ = core.killed.notified() => {} } assert_eq!(core.with(&c, |x| x.prompts.len()), n + 1, "{:?}", core.hits.lock().unwrap().iter().rev().take(6).collect::<Vec<_>>()); app = crate::ids::tests::reopen(&app); seen_by_hub(&app, "running"); }
                pass(&app, at + 2 - T).await; core.answer(&c, said); pass(&app, at + 12 - T).await;
            }
            let all = rows(&app); assert_eq!((all.iter().filter(|r| r.chat == c && r.stage == 2).map(|r| (r.step.as_str(), r.cost_usd)).collect::<Vec<_>>(), core.with(&c, |x| (x.cost, x.prompts.len()))), (vec![("s2", 0.25), ("s2", 0.25), ("s3", 0.25)], (0.75, 3)), "{dies}");
            let _ = std::fs::remove_dir_all(dir);
        }
        // … also when a try never came to say its message there: the owner took the chat into the terminal before, and its last answer for the step's afterwards (a life of 4000 found it)
        let (app, core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "x"), json!({ "id": "s3", "kind": "ask" })], &[("s1", "s2", ""), ("s2", "s3", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Hm."); pass(&app, 10).await;
        core.terminal(&c, true); assert!(press(&app, "s3", "return", "Shorter.", None, 20)); assert_eq!(pass(&app, 21).await[1], "s2:stopped/owner#2"); core.terminal(&c, false);
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", cur(&app, "s2").unwrap().since, T + 30).await, Ok(())); assert_eq!(rows(&app).iter().filter(|r| r.step == "s2").map(|r| r.cost_usd).collect::<Vec<_>>(), [0.25, 0.0]);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A disk that takes no more writes makes no storm: one push of a message and of a notice in ten minutes, not one at every look.
    #[tokio::test]
    async fn a_full_disk_makes_no_storm() {
        let base = crate::push::tests::mock_push(Default::default()).await;
        let (app, _core, dir) = world().await; crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/201"))).unwrap();
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), json!({ "id": "s2", "kind": "send", "to": "phone", "text": "Ready", "with_answer": false }), json!({ "id": "s3", "kind": "ask" })], &[("s1", "s2", ""), ("s1", "s3", "")]), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap();
        // (its row says already that the push is asked for)
        app.store.tx(|c| { c.execute("UPDATE flow_steps SET state = 'working', stage = 1 WHERE step = 's2'", [])?; Ok(()) }).unwrap(); crate::push::flow(&app, json!({ "kind": "first", "title": "", "body": "" })).await; app.store.read_only(true);
        for k in 0..30 { pass(&app, 10 * k).await; flowrun::notices(&app, T + 10 * k).await; } let n = |kind: &str| app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == kind).count(); assert_eq!((n("flow_send"), n("flow_ask")), (1, 1));
        app.store.read_only(false); assert_eq!((pass(&app, 610).await[1].as_str(), n("flow_send")), ("s2:done#1", 2), "at least once");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The owner takes a step's chat into the terminal: the step is his, and nothing of ours closes the terminal — not its end, not a repeated try, not the answer taken, not
    /// the clean-up.
    #[tokio::test]
    async fn a_step_in_the_terminal_is_the_owners() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.terminal(&c, true); assert_eq!(pass(&app, 10).await[1], "s2:stopped/owner#1"); let since = cur(&app, "s2").unwrap().since; assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 11).await, Err("busy"));
        hub_sees(&app, &core, "running"); assert!(press(&app, "s2", "retry", "", None, 20)); assert_eq!(pass(&app, 21).await[1], "s2:working#2"); assert!(core.with(&c, |x| x.tui));
        assert!(flowrun::stop(&app, "fl_1", 1, T + 30).unwrap()); flowrun::stops(&app, T).await; hub_sees(&app, &core, "running"); flowrun::sweep(&app, T + 40 * 86_400).await; assert_eq!(core.chats.lock().unwrap().keys().cloned().collect::<Vec<_>>(), [c.clone()], "the other is gone");
        let _ = std::fs::remove_dir_all(dir);
        // the next try of a step was to go on in it
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.fail(&c, "API Error: 503"); go(&app, 10).await; core.terminal(&c, true); assert_eq!(go(&app, 320).await, "stopped/owner#2"); assert!(core.with(&c, |x| x.tui && x.prompts.len() == 1));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The owner asks something in the chat of a step that stands: the answer to him is not the answer of the step, and its next try is made after it, in the same chat.
    #[tokio::test]
    async fn the_owners_question_in_a_paused_step_is_not_its_answer() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.fail(&c, "API Error: 503"); assert_eq!(go(&app, 10).await, "paused/network#1"); owner_says(&core, &app, &c, "How far are you?").await; assert_eq!(go(&app, 320).await, "paused/network#1", "his turn is waited for");
        core.answer(&c, "About half."); assert_eq!(go(&app, 330).await, "working#2"); assert!(said(&core, &c, 2).starts_with("Your last turn broke off")); core.answer(&c, "All of it."); assert_eq!((go(&app, 340).await.as_str(), answer_is(&app, "s2", 2).as_str()), ("done#2", "All of it."));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// An edit saved while the caller asked the world: what the run would go by is judged once more where it is written.
    #[tokio::test]
    async fn an_edit_in_the_middle_of_a_start_is_judged() {
        let (app, _core, dir) = world().await;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", " ")], &[("s1", "s2", "")]), (0.0, 0.0));
        assert_eq!(flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(), Began::Held("task".into(), "s2".into())); assert!(runs(&app).is_empty());
        app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1", [])?; Ok(()) }).unwrap(); assert_eq!(flowrun::start(&app, "fl_1", How::Minute { fired: 7, looked: 7, missed: false }, None, T).unwrap(), Began::Skipped(1)); assert_eq!(runs(&app), ["1 skipped/task 0"]);
        // the row says which step it was about, as it was called then, also when an edit has taken it away since; the same reason again — as it is called now
        let about = || async { call(&app, "GET", "flows/fl_1/runs", None).await.1["runs"][0]["step"].clone() }; let save = |g: Value| app.store.tx(|c| { c.execute("UPDATE flows SET graph = ?1", [g.to_string()])?; Ok(()) }).unwrap();
        assert_eq!(about().await, json!({ "id": "s2", "name": "s2", "kind": "agent" })); let mut other = agent("s2", " "); other["name"] = json!("Repair"); save(graph(vec![json!({ "id": "s1", "kind": "start" }), other], &[("s1", "s2", "")]));
        assert_eq!(flowrun::start(&app, "fl_1", How::Minute { fired: 8, looked: 8, missed: false }, None, T + 60).unwrap(), Began::Skipped(1)); save(graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s9", "x")], &[("s1", "s9", "")])); assert_eq!(about().await, json!({ "id": "s2", "name": "Repair", "kind": "agent" }));
        assert_eq!(call(&app, "GET", "flows/fl_1", None).await.1["last"]["step"]["name"], json!("Repair")); assert_eq!(call(&app, "GET", "flows/fl_1/runs/1", None).await.1["graph"], Value::Null);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// A start closes the run that stands failed, and both are said: a page that shows the old one takes its buttons away.
    #[tokio::test]
    async fn a_start_says_which_run_it_has_closed() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.fail(&c, "invalid request 400"); assert_eq!(go(&app, 10).await, "failed/error#1"); let mut frames = app.hub.frames();
        assert_eq!(flowrun::start(&app, "fl_1", How::Hand("2"), None, T + 20).unwrap(), Began::Run(2));
        assert_eq!(std::iter::from_fn(|| frames.try_recv().ok()).filter(|f| f["kind"] == "flow").map(|f| f["run"].as_i64()).collect::<Vec<_>>(), [Some(1), Some(2)]);
        let (_, r) = call(&app, "GET", "flows/fl_1/runs/1", None).await; assert_eq!((&r["run"]["state"], &r["run"]["open"], &r["steps"][1]["can"]), (&json!("failed"), &json!(false), &json!([])));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// "Take the answer" judges the message it takes, not the one that fell: whether it answers the question, without our own last line copied under it; and what the
    /// turn that was cut has cost stays unknown.
    #[tokio::test]
    async fn what_is_taken_is_judged_anew() {
        for (last, exit, next) in [("I think so.\n(run 1, step s2, try 1)", "", "s3:waiting/unclear#1"), ("I think so.\nANSWER: unknown", "", "s3:waiting/unclear#1"), ("I think so.\n\nANSWER: no", "no", "s3:done=no#1"), ("ANSWER: no", "no", "s3:done=no#1")] {
            let (app, core, dir) = world().await;
            put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start" }), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": "All well?" }), agent("s4", "Repair.")], &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s4", "yes")]), (0.0, 0.0));
            flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat;
            // the engine broke the answer off, and yet it ends as one that says yes
            core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Half of it.\nANSWER: yes" }] })); core.event(&c, json!({ "kind": "result", "is_error": false, "subtype": "error_max_tokens", "text": "" })); core.with(&c, |x| { x.status = "idle".into(); x.turns += 1; x.cost += 0.25; });
            assert_eq!(pass(&app, 10).await[1], "s2:failed/unfinished=yes#1"); owner_says(&core, &app, &c, "And the rest?").await; core.answer(&c, last);
            assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", cur(&app, "s2").unwrap().since, T + 20).await, Ok(()));
            assert_eq!((answer_is(&app, "s2", 1).as_str(), cur(&app, "s2").unwrap().exit.as_str(), st(&app)[2].as_str()), (if last.starts_with('I') { "I think so." } else { "" }, exit, next), "{last}");
            let _ = std::fs::remove_dir_all(dir);
        }
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.gone(&c); go(&app, 10).await; assert_eq!((go(&app, 20).await.as_str(), cur(&app, "s2").unwrap().unpriced), ("failed/died#1", true));
        owner_says(&core, &app, &c, "Go on.").await; core.answer(&c, "Done."); let since = cur(&app, "s2").unwrap().since;
        // (a service that has only just begun knows no workspace yet: it does not say that one stands)
        let again = crate::ids::tests::reopen(&app); assert_eq!(flowrun::take(&again, "fl_1", 1, "s2", since, T + 30).await, Err("workspace_away")); drop(again);
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", since, T + 30).await, Ok(())); let r = cur(&app, "s2").unwrap(); assert_eq!((r.cost_usd, r.unpriced), (0.25, true), "the turn that was cut is not in the sum");
        let _ = std::fs::remove_dir_all(dir);
    }
    /// So much of an answer is kept, and how much was left out is said.
    #[tokio::test]
    async fn a_very_long_answer_is_cut_and_says_so() {
        let (app, core, dir, c) = one((0.0, 0.0)).await;
        core.answer(&c, &"é".repeat(flows::ANSWER_MAX + 7)); assert_eq!(go(&app, 10).await, "done#1");
        let (_, r) = call(&app, "GET", "flows/fl_1/runs/1/steps/s2", None).await; assert_eq!((r["answer"]["text"].as_str().unwrap().chars().count(), &r["answer"]["cut"]), (flows::ANSWER_MAX, &json!(7)));
        let _ = std::fs::remove_dir_all(dir);
    }
    // ---- the core and the adapter are no kinder than this ----

    async fn started(steps: Vec<Value>, arrows: &[(&str, &str, &str)], set: impl FnOnce(&Core)) -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let (app, core, dir) = world().await; core.clock.store(T, Ordering::Relaxed); set(&core); crate::channels::queue_for_tests(&app);
        put_flow(&app, &graph(steps, arrows), (0.0, 0.0)); flowrun::start(&app, "fl_1", How::Hand("1"), None, T).unwrap(); (app, core, dir)
    }
    fn codex(id: &str, task: &str) -> Value { let mut a = agent(id, task); a["engine"] = json!("codex"); a }
    pub(super) fn start_step() -> Value { json!({ "id": "s1", "kind": "start" }) }
    fn fault_in(core: &Core, k: usize, f: Fault) { *core.fault.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + k, f)); }
    fn owed(app: &App) -> i64 { app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM flow_chats WHERE stop = 1", [], |r| r.get(0))?)).unwrap() }

    /// The core answers with an error of its own before it has asked the workspace: Incus is being started anew, say, for a minute. That is no refusal: a step that begins is begun when the core is back, one at work
    /// goes on, its agent is not stopped, and nobody reads the words of Incus. A stop that was not carried out is owed still, and the next agent waits for it.
    #[tokio::test]
    async fn the_cores_own_error_fells_nothing() {
        // (looks a second apart, as a loop makes that other chats wake: six of them are no minute)
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x")], &[("s1", "s2", "")], |c| c.sick.store(true, Ordering::Relaxed)).await;
        for k in 0..9 { assert_eq!(pass(&app, k).await[1], "s2:working#1", "{k}"); } for k in 1..=6 { pass(&app, 10 * k).await; } assert_eq!((st(&app)[1].as_str(), cur(&app, "s2").unwrap().error.as_str()), ("s2:paused/workspace_away#1", ""));
        core.sick.store(false, Ordering::Relaxed); assert_eq!(pass(&app, 130).await[1], "s2:working#1"); let c = cur(&app, "s2").unwrap().chat;
        core.sick.store(true, Ordering::Relaxed); for k in 0..9 { assert_eq!(pass(&app, 140 + k).await[1], "s2:working#1", "{k}"); } for k in 0..7 { pass(&app, 150 + 10 * k).await; } assert_eq!(st(&app)[1], "s2:paused/workspace_away#1");
        core.sick.store(false, Ordering::Relaxed); flowrun::stops(&app, T + 280).await; assert!(core.with(&c, |x| x.alive && x.status == "working" && x.prompts.len() == 1)); core.answer(&c, "Done."); pass(&app, 290).await; assert_eq!((pass(&app, 300).await[1].as_str(), core.chats.lock().unwrap().len()), ("s2:done#1", 1));
        let _ = std::fs::remove_dir_all(dir);
        // a refusal for good may have the same number: the workspace answers, and the words are said
        let mut a = agent("s2", "x"); a["account"] = json!("unfit"); let (app, _core, dir) = started(vec![start_step(), a], &[("s1", "s2", "")], |_| ()).await; for k in 0..6 { pass(&app, 10 * k).await; }
        assert_eq!((st(&app)[1].as_str(), cur(&app, "s2").unwrap().error.as_str()), ("s2:failed/not_started#1", "account unfit is a DeepSeek key: it fits only chats of DeepSeek Harness")); let _ = std::fs::remove_dir_all(dir);
        // "Stop", and the stop itself meets it; and the end of a step
        let (app, core, dir, c) = one((0.0, 0.0)).await; assert!(flowrun::stop(&app, "fl_1", 1, T + 5).unwrap()); fault_in(&core, 1, Fault::Sick); flowrun::stops(&app, T + 5).await; assert!(core.fault.lock().unwrap().is_none()); assert_eq!((owed(&app), core.with(&c, |x| x.alive)), (1, true));
        assert_eq!(flowrun::start(&app, "fl_1", How::Hand("2"), None, T + 6).unwrap(), Began::Run(2)); flowrun::advance(&app, "fl_1", 2, T + 6).await; assert_eq!(core.ids("working"), [c.clone()]); flowrun::stops(&app, T + 7).await; flowrun::advance(&app, "fl_1", 2, T + 7).await; assert!(core.ids("working").len() == 1 && core.with(&c, |x| !x.alive)); let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "Done."); fault_in(&core, 3, Fault::Sick); assert_eq!((go(&app, 10).await.as_str(), core.with(&c, |x| x.alive)), ("working#1", true), "no end without its stop"); assert_eq!((go(&app, 20).await.as_str(), core.with(&c, |x| x.alive)), ("done#1", false)); let _ = std::fs::remove_dir_all(dir);
    }
    /// Codex without a sign-in refuses its start: an error, a record in `error`, and no `exit` ever. It is told at once and in its own words, not as a restart that never was, for an hour.
    #[tokio::test]
    async fn an_engine_that_refuses_its_start_is_said_in_its_words() {
        let (app, core, dir) = started(vec![start_step(), codex("s2", "x"), json!({ "id": "s3", "kind": "condition", "question": "Well?" })], &[("s1", "s2", ""), ("s2", "s3", "")], |c| c.slow.store(true, Ordering::Relaxed)).await;
        pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.refuses.store(true, Ordering::Relaxed); core.up(&c); assert!(core.with(&c, |x| x.status == "error" && !x.alive && x.queued.len() == 1));
        assert_eq!((go(&app, 10).await.as_str(), go(&app, 20).await.as_str(), cur(&app, "s2").unwrap().error.as_str()), ("working#1", "failed/error#1", "thread/start: no sign-in"));
        // (refused before our message came, at every try to bring it back: six starts, however often the loop is woken, not one a second for a minute)
        { let (app, core, dir, c) = one((0.0, 0.0)).await; core.fail(&c, "API Error: 503"); go(&app, 10).await; core.refuses.store(true, Ordering::Relaxed); let n = |core: &Core| core.with(&c, |x| x.events.iter().filter(|e| e["kind"] == "spawn").count()); let had = n(&core); let mut at = 320; while go(&app, at).await == "working#2" { at += 1; } assert_eq!((go(&app, at).await.as_str(), cur(&app, "s2").unwrap().error.as_str(), n(&core) - had), ("failed/engine_down#2", "", 6)); let _ = std::fs::remove_dir_all(dir); }
        // (the pool was quicker than we: a chat on Codex that runs by now is refused as running, and takes the message)
        { let (app, core, dir) = started(vec![start_step(), codex("s2", "x")], &[("s1", "s2", "")], |_| ()).await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.fail(&c, "API Error: 503"); pass(&app, 10).await; { let (core2, c) = (core.clone(), c.clone()); *core.meanwhile.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + 5, Box::new(move || core2.start(&c)))); } pass(&app, 320).await; assert!(core.meanwhile.lock().unwrap().is_none()); assert_eq!((st(&app)[1].as_str(), core.with(&c, |x| x.prompts.len())), ("s2:working#2", 2), "{:?}", core.hits.lock().unwrap().iter().rev().take(8).collect::<Vec<_>>()); let _ = std::fs::remove_dir_all(dir); }
        // … and so it is when a condition asks once more
        core.refuses.store(false, Ordering::Relaxed); assert!(press(&app, "s2", "retry", "", None, 30)); pass(&app, 31).await; let c = cur(&app, "s2").unwrap().chat; core.up(&c); core.answer(&c, "Hm."); for k in 4..8 { pass(&app, 10 * k).await; } assert_eq!(st(&app)[2], "s3:waiting/unclear#1");
        assert!(press(&app, "s3", "again", "", None, 80)); pass(&app, 81).await; core.refuses.store(true, Ordering::Relaxed); core.up(&c); pass(&app, 90).await; pass(&app, 100).await; assert_eq!((st(&app)[2].as_str(), cur(&app, "s3").unwrap().error.as_str()), ("s3:waiting/unclear#2", "thread/start: no sign-in"));
        let _ = std::fs::remove_dir_all(dir);
    }
    /// An agent on Codex ends its turn while its helper works on: the record says idle and knows of no task, and what the helper does stands behind the end without a word whose it is. It is waited for, as a command of
    /// its own is; the answer is the agent's own last message, not the helper's words before it or behind it. A command that was at work before the end may be one the agent has left running: five minutes.
    #[tokio::test]
    async fn a_helper_of_codex_is_waited_for() {
        let two = || started(vec![start_step(), codex("s2", "Build it."), agent("s3", "Ship it.")], &[("s1", "s2", ""), ("s2", "s3", "")], |_| ());
        let (app, core, dir) = two().await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Helper: I begin." }] })); core.leaves(&c, "My part is done, a helper builds the release.");
        for at in [10, 20, 60, 400, 700, 1900] { assert_eq!((go(&app, at).await.as_str(), core.with(&c, |x| x.alive)), ("working#1", true), "{at}"); }
        core.helper_done(&c, "Helper: it is built."); assert_eq!([go(&app, 1910).await, go(&app, 1920).await, go(&app, 1931).await], ["working#1", "working#1", "done#1"].map(String::from), "the journal has stood still for a while");
        assert_eq!(answer_is(&app, "s2", 1), "My part is done, a helper builds the release."); assert!(said(&core, &cur(&app, "s3").unwrap().chat, 0).contains("a helper builds the release.") && !core.with(&c, |x| x.alive)); let _ = std::fs::remove_dir_all(dir);
        // one that thinks and says nothing for some seconds
        let (app, core, dir) = two().await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; for t in ["Helper: I could not open it.", "Mine is done."] { core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "text", "text": t }] })); } core.event(&c, json!({ "kind": "result", "is_error": false, "num_turns": 1, "text": "Mine is done." })); core.with(&c, |x| x.status = "idle".into());
        assert_eq!(go(&app, 10).await, "working#1"); core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Helper: I look." }] })); assert_eq!((go(&app, 31).await.as_str(), go(&app, 52).await.as_str(), answer_is(&app, "s2", 1).as_str()), ("working#1", "done#1", "Mine is done.")); let _ = std::fs::remove_dir_all(dir);
        // a command from before the end
        let (app, core, dir) = two().await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "srv", "name": "Bash", "input": {} }] })); core.answer(&c, "It is served."); assert_eq!((go(&app, 10).await.as_str(), go(&app, 300).await.as_str(), go(&app, 311).await.as_str()), ("working#1", "working#1", "done#1")); let _ = std::fs::remove_dir_all(dir);
        // "Take the answer" takes the agent's own words too; and it is told to wait for whom it gives a part of its
        // work
        let (app, core, dir) = two().await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; assert!(said(&core, &c, 0).contains("wait until every one of them is done")); core.fail(&c, "invalid request 400"); go(&app, 10).await; owner_says(&core, &app, &c, "Go on.").await; core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Helper: no key." }] })); core.answer(&c, "All of it."); core.event(&c, json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Helper: bye." }] }));
        assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", cur(&app, "s2").unwrap().since, T + 40).await, Ok(())); assert_eq!(answer_is(&app, "s2", 1), "All of it."); pass(&app, 50).await; assert!(!said(&core, &cur(&app, "s3").unwrap().chat, 0).contains("wait until every one")); let _ = std::fs::remove_dir_all(dir);
    }
    /// The adapter gives a message up that its engine has refused three times, or the owner takes it out of the queue: the agent has never heard of its task. It is not
    /// told to go on with it, nor is a restart claimed: the step falls with the adapter's words, and "Retry" gives the whole task.
    #[tokio::test]
    async fn a_task_that_never_came_is_not_gone_on_with() {
        for how in ["given up", "taken out"] {
            let (app, core, dir) = started(vec![start_step(), codex("s2", "Do it.")], &[("s1", "s2", "")], |c| c.slow.store(true, Ordering::Relaxed)).await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat;
            if how == "given up" { core.drops.store(true, Ordering::Relaxed); } else { core.with(&c, |x| x.queued.clear()); } core.up(&c); assert!(core.with(&c, |x| x.alive && x.status == "idle" && !x.events.iter().any(|e| e["kind"] == "user")));
            for k in 1..4 { pass(&app, 10 * k).await; } let r = cur(&app, "s2").unwrap(); assert_eq!((st(&app)[1].as_str(), r.unpriced, r.error.as_str()), if how == "given up" { ("s2:failed/error#1", false, "the message did not reach the engine and was taken off the queue: the engine did not take it 3 times in a row (the last time — turn/start: busy)") } else { ("s2:failed/not_given#1", false, "") });
            assert!(press(&app, "s2", "retry", "", None, 50)); pass(&app, 51).await; let next = cur(&app, "s2").unwrap().chat; assert!(next != c && said(&core, &next, 0).starts_with("Do it.\n") && !said(&core, &next, 0).contains("An earlier try")); let _ = std::fs::remove_dir_all(dir);
        }
    }
    /// An answer that breaks off on its way comes as a good one with nothing in it. It is not taken for a chat without a journal or without a bill: no message is given twice, no chat with the owner's words is removed, none is paid twice.
    #[tokio::test]
    async fn an_answer_cut_short_is_no_empty_one() {
        // (its task was given, nobody said so, and the look at the journal is torn)
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x")], &[("s1", "s2", "")], |_| ()).await; { let c2 = core.clone(); *core.meanwhile.lock().unwrap() = Some((4, Box::new(move || { fault_in(&c2, 1, Fault::Torn); }))); } fault_in(&core, 3, Fault::DeafAfter); pass(&app, 0).await; let c = "chat-0001";
        for k in 1..4 { pass(&app, 10 * k).await; } assert!(core.fault.lock().unwrap().is_none() && core.meanwhile.lock().unwrap().is_none(), "{:?}", core.hits.lock().unwrap()); assert_eq!((core.with(c, |x| x.prompts.len()), cur(&app, "s2").unwrap().stage), (1, 2)); let _ = std::fs::remove_dir_all(dir);
        // the clean-up
        for lost in 1..=2 { let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "said"); go(&app, 10).await; let c2 = cur(&app, "s3").unwrap().chat; core.answer(&c2, "both"); flowrun::advance(&app, "fl_1", 1, T + 20).await; owner_says(&core, &app, &c, "Why so?").await; core.answer(&c, "Because."); core.gone(&c);
            fault_in(&core, lost, Fault::Torn); flowrun::sweep(&app, T + 31 * 86_400).await; assert!(core.chats.lock().unwrap().contains_key(&c), "{lost}: it cannot be brought back"); let _ = std::fs::remove_dir_all(dir); }
        // what the chat had cost before a remark
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x"), json!({ "id": "s3", "kind": "ask" })], &[("s1", "s2", ""), ("s2", "s3", "")], |_| ()).await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "One."); core.with(&c, |x| x.cost = 4.0); pass(&app, 10).await; assert!(press(&app, "s3", "return", "Shorter.", None, 20)); fault_in(&core, 2, Fault::Torn);
        pass(&app, 21).await; pass(&app, 31).await; core.answer(&c, "Two."); pass(&app, 40).await; assert_eq!((rows(&app).iter().map(|r| r.cost_usd).sum::<f64>(), core.with(&c, |x| x.prompts.len())), (4.25, 2)); let _ = std::fs::remove_dir_all(dir);
    }
    /// An engine that hangs at its start is `starting` for good, and our message lies in its queue: that is no work of an agent's. After ten minutes it is stopped and said.
    #[tokio::test]
    async fn an_engine_that_never_comes_up_does_not_work() {
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x"), json!({ "id": "s3", "kind": "condition", "question": "Well?" })], &[("s1", "s2", ""), ("s2", "s3", "")], |c| c.slow.store(true, Ordering::Relaxed)).await; let mut at = 0; while pass(&app, at).await[1] == "s2:working#1" { at += 30; }
        let r = cur(&app, "s2").unwrap(); assert_eq!((st(&app)[1].as_str(), at, r.error.as_str(), core.with(&r.chat, |x| x.alive)), ("s2:failed/engine_down#1", 630, "", false));
        // … one that is only slow is waited for; a condition waits for the owner with the same words
        assert!(press(&app, "s2", "retry", "", None, 700)); for k in 0..9 { pass(&app, 710 + 60 * k).await; } let c = cur(&app, "s2").unwrap().chat; core.up(&c); core.answer(&c, "Hm."); assert_eq!(pass(&app, 1300).await[1..], ["s2:done#2", "s3:waiting/unclear#1"]);
        assert!(press(&app, "s3", "again", "", None, 1310)); let mut at = 1320; while pass(&app, at).await[2] == "s3:working#2" { at += 30; } assert_eq!((st(&app)[2].as_str(), at, cur(&app, "s3").unwrap().error.as_str()), ("s3:waiting/engine_down#2", 1950, "")); let _ = std::fs::remove_dir_all(dir);
    }
    /// The owner types a command of the CLI in the chat of a step at work: its card and its `result` come behind the agent's turn and are nobody's answer. The answer, the fall, the helpers are those of the turn before it.
    #[tokio::test]
    async fn a_command_of_the_owners_is_no_answer() {
        for command in ["/cost", "/compact"] {
            let (app, core, dir, c) = one((0.0, 0.0)).await; owner_says(&core, &app, &c, command).await; core.answer(&c, "The whole answer of the step."); assert_eq!(core.with(&c, |x| x.events.last().unwrap()["num_turns"].clone()), json!(0)); go(&app, 10).await; assert_eq!((go(&app, 12).await.as_str(), answer_is(&app, "s2", 1).as_str()), ("done#1", "The whole answer of the step."), "{command}"); let _ = std::fs::remove_dir_all(dir);
            let (app, core, dir, c) = one((0.0, 0.0)).await; core.fail(&c, "invalid request 400"); owner_says(&core, &app, &c, command).await; assert_eq!((go(&app, 10).await.as_str(), cur(&app, "s2").unwrap().error.as_str()), ("failed/error#1", "invalid request 400")); assert_eq!(flowrun::take(&app, "fl_1", 1, "s2", cur(&app, "s2").unwrap().since, T + 11).await, Err("nothing"), "{command}"); let _ = std::fs::remove_dir_all(dir);
            // … while helpers are at work, and between the report of one and the turn it begins
            let (app, core, dir, c) = one((0.0, 0.0)).await; core.helps(&c, 1); owner_says(&core, &app, &c, command).await; assert_eq!(go(&app, 10).await, "working#1"); core.gone(&c); assert_eq!((go(&app, 20).await.as_str(), go(&app, 30).await.as_str()), ("working#1", "failed/died#1"), "“I have started them” is no answer: {command}"); let _ = std::fs::remove_dir_all(dir);
            let (app, core, dir, c) = one((0.0, 0.0)).await; core.helps(&c, 1); let t = core.with(&c, |x| x.tasks.remove(0)); core.event(&c, json!({ "kind": "task", "subtype": "task_notification", "task_id": t["task_id"], "status": "completed" })); owner_says(&core, &app, &c, command).await; assert_eq!((go(&app, 10).await.as_str(), go(&app, 60).await.as_str()), ("working#1", "working#1"), "{command}"); core.speaks(&c); core.answer(&c, "All in."); go(&app, 70).await; assert_eq!((go(&app, 72).await.as_str(), answer_is(&app, "s2", 1).as_str()), ("done#1", "All in.")); let _ = std::fs::remove_dir_all(dir);
        }
    }
    /// A workspace that hangs with chats at work, or whose adapter has another page of a journal for ever, holds up nobody else: the stop owed in another one is paid meanwhile, the clean-up comes to its end.
    #[tokio::test]
    async fn one_bad_workspace_holds_nobody_up() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; let chats: Vec<Value> = (0..5).map(|k| json!({ "id": format!("x{k}"), "status": "working", "alive": true, "flow": { "flow": "fl_9", "run": 1, "step": "s2" } })).collect();
        app.store.tx(|t| { for k in 0..5 { t.execute("INSERT INTO flow_chats (workspace, chat, flow, run, step, made_at) VALUES ('slow', 'x' || ?1, 'fl_9', 1, 's2', 1)", rusqlite::params![k])?; } Ok(()) }).unwrap();
        app.hub.set_projects(vec![json!({ "name": "slow", "status": "running", "sessions": chats, "ptys": [] }), json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]); core.hangs.store(400, Ordering::Relaxed); assert!(flowrun::stop(&app, "fl_1", 1, T + 5).unwrap());
        let a = app.clone(); let all = tokio::spawn(async move { flowrun::stops(&a, T + 100).await }); let slow = || core.hits.lock().unwrap().iter().filter(|h| h.contains("/projects/slow/")).count();
        while core.with(&c, |x| x.alive) { assert!(slow() < 2 && !all.is_finished(), "it waits for the other"); tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        all.await.unwrap(); core.hangs.store(0, Ordering::Relaxed); core.mute.store(true, Ordering::Relaxed); let asked = core.count.load(Ordering::Relaxed); flowrun::stops(&app, T + 200).await; assert_eq!(core.count.load(Ordering::Relaxed) - asked, 1, "one that does not answer is not asked for its other chats"); let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "said"); go(&app, 10).await; let c2 = cur(&app, "s3").unwrap().chat; core.answer(&c2, "both"); flowrun::advance(&app, "fl_1", 1, T + 20).await; assert_eq!(run_state(&app), "done"); core.endless.store(true, Ordering::Relaxed);
        tokio::time::timeout(std::time::Duration::from_secs(20), flowrun::sweep(&app, T + 31 * 86_400)).await.expect("it does not end"); assert_eq!(core.chats.lock().unwrap().len(), 2, "whose words are in it nobody knows"); let _ = std::fs::remove_dir_all(dir);
    }
    /// The pool has brought a chat back whose question was given up, and while `stops` asks whose last word it is the owner asks once more: that try is not stopped for the one before.
    #[tokio::test]
    async fn a_stop_for_an_old_turn_does_not_meet_a_new_one() {
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x"), json!({ "id": "s3", "kind": "condition", "question": "Well?" })], &[("s1", "s2", ""), ("s2", "s3", "")], |_| ()).await; pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; core.answer(&c, "Hm."); pass(&app, 10).await;
        assert!(press(&app, "s3", "again", "", None, 20)); pass(&app, 21).await; core.fail(&c, "429 usage limit"); pass(&app, 30).await; pass(&app, 121).await; assert_eq!(st(&app)[2], "s3:waiting/unclear#2"); core.pool(&c); hub_sees(&app, &core, "running");
        { let a = app.clone(); *core.meanwhile.lock().unwrap() = Some((core.count.load(Ordering::Relaxed) + 2, Box::new(move || { let since = cur(&a, "s3").unwrap().since; assert!(flowrun::answer(&a, "fl_1", 1, "s3", "again", since, "", 0.0, None, T + 200).unwrap()); }))); }
        flowrun::stops(&app, T + 200).await; assert!(core.meanwhile.lock().unwrap().is_none()); assert_eq!((owed(&app), core.with(&c, |x| x.alive)), (0, true)); let _ = std::fs::remove_dir_all(dir);
    }
    /// A stop is answered at once and carried out later: SIGTERM, five seconds, SIGKILL. No agent begins beside a process that is on its way out — neither the next step nor the next run.
    #[tokio::test]
    async fn a_stop_is_done_when_the_process_is_gone() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.lingers.store(4, Ordering::Relaxed); core.answer(&c, "One."); assert_eq!((pass(&app, 10).await[1..].to_vec(), core.with(&c, |x| x.alive), core.beside.load(Ordering::Relaxed)), (vec!["s2:done#1".to_string(), "s3:working#1".into()], false, 0));
        let c3 = cur(&app, "s3").unwrap().chat; assert!(flowrun::stop(&app, "fl_1", 1, T + 20).unwrap()); flowrun::start(&app, "fl_1", How::Hand("2"), None, T + 20).unwrap(); flowrun::stops(&app, T + 20).await; flowrun::advance(&app, "fl_1", 2, T + 21).await; assert_eq!((core.with(&c3, |x| x.alive), core.beside.load(Ordering::Relaxed), core.ids("working").len()), (false, 0, 1)); let _ = std::fs::remove_dir_all(dir);
    }
    /// On its way from the queue to the engine a message is in neither the record nor the journal, while the record says "at work". Nobody said that it had come, so it is looked for — again, and not given a second time.
    #[tokio::test]
    async fn a_message_on_its_way_to_the_engine_is_not_given_again() {
        let (app, core, dir) = started(vec![start_step(), codex("s2", "x")], &[("s1", "s2", "")], |c| c.slow.store(true, Ordering::Relaxed)).await; fault_in(&core, 3, Fault::DeafAfter); pass(&app, 0).await; let c = cur(&app, "s2").unwrap().chat; assert_eq!((cur(&app, "s2").unwrap().stage, core.with(&c, |x| x.queued.len())), (1, 1));
        let q = core.with(&c, |x| { x.status = "working".into(); x.queued.remove(0) }); for k in 1..4 { pass(&app, 10 * k).await; assert_eq!((core.with(&c, |x| x.prompts.len()), cur(&app, "s2").unwrap().stage), (1, 1)); }
        core.event(&c, json!({ "kind": "user", "content": q["content"], "qid": q["id"] })); pass(&app, 40).await; assert_eq!((core.with(&c, |x| x.prompts.len()), cur(&app, "s2").unwrap().stage), (1, 2)); let _ = std::fs::remove_dir_all(dir);
    }
    /// Why a step fell is said as it was: an engine that did not start, though the service died with the first message on its way; the two hours, or the cut, though the answer to our own stop was lost; and a journal that is too long is no
    /// workspace that is silent.
    #[tokio::test]
    async fn the_reason_told_is_the_true_one() {
        let (app, core, dir) = started(vec![start_step(), agent("s2", "x")], &[("s1", "s2", "")], |c| { c.slow.store(true, Ordering::Relaxed); }).await; fault_in(&core, 3, Fault::KillAfter); let a = app.clone(); tokio::select! { _ = flowrun::advance(&a, "fl_1", 1, T) => panic!("the service was to stop"), _ = core.killed.notified() => {} } core.broken.store(true, Ordering::Relaxed); let c = cur(&app, "s2").unwrap().chat; core.up(&c);
        let app = crate::ids::tests::reopen(&app); seen_by_hub(&app, "running"); for k in 1..8 { pass(&app, 10 * k).await; core.up(&c); } assert_eq!((st(&app)[1].as_str(), cur(&app, "s2").unwrap().error.as_str()), ("s2:failed/engine_down#1", "")); let _ = std::fs::remove_dir_all(dir);
        let (app, core, dir, _) = one((0.0, 0.0)).await; let mut at = 0; while cur(&app, "s2").unwrap().worked_s < 7140 { at += 60; go(&app, at).await; } fault_in(&core, 2, Fault::DeafAfter); let mut seen = vec![]; for after in [60, 65, 76] { seen.push(go(&app, at + after).await); } assert!(core.fault.lock().unwrap().is_none()); assert_eq!(seen[1..], ["failed/time#1", "failed/time#1"]); let _ = std::fs::remove_dir_all(dir);
        // (a turn that broke and nobody has named the reason: no words of ours stand in for the engine's)
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.event(&c, json!({ "kind": "result", "is_error": true, "subtype": "", "text": "" })); core.with(&c, |x| { x.status = "idle".into(); x.turns += 1; }); assert_eq!((go(&app, 10).await.as_str(), cur(&app, "s2").unwrap().error.as_str()), ("failed/error#1", "")); let _ = std::fs::remove_dir_all(dir);
        // (the adapter went without a word, or the process ended by itself, and the owner has brought the chat back)
        for (by_itself, want) in [(false, "paused/cut#1"), (true, "failed/died#1")] {
            let (app, core, dir, c) = one((0.0, 0.0)).await; if by_itself { core.gone(&c); } else { core.away(); } crate::flowchat::resume(&app, "ws", &c).await.unwrap(); go(&app, 10).await; go(&app, 20).await; fault_in(&core, 4, Fault::DeafAfter); assert_eq!(go(&app, 30).await, "working#1"); assert!(core.fault.lock().unwrap().is_none() && core.with(&c, |x| !x.alive));
            let mut seen = vec![]; for k in 4..10 { seen.push(go(&app, 10 * k).await); } assert_eq!(seen.last().unwrap(), want, "{seen:?}"); let _ = std::fs::remove_dir_all(dir);
        }
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.fail(&c, "invalid request 400"); go(&app, 10).await; owner_says(&core, &app, &c, "Go on.").await; core.answer(&c, "Done."); core.unread.store(true, Ordering::Relaxed); let since = cur(&app, "s2").unwrap().since;
        let (code, r) = call(&app, "POST", "flows/fl_1/runs/1/steps/s2/answer", Some(json!({ "do": "take", "since": since }))).await; assert_eq!((code.as_u16(), &r["why"], &r["error"]), (502, &json!("unread"), &json!("The journal of this chat cannot be read. Open the chat or retry the step"))); let _ = std::fs::remove_dir_all(dir);
    }
    /// A clock that is set back does not hold an end up until it has caught up; one that was ahead for a moment does not leave the schedule waiting for that day.
    #[tokio::test]
    async fn a_clock_that_jumps_holds_nothing_up() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.helps(&c, 1); go(&app, 4000).await; core.reports(&c); core.speaks(&c); core.answer(&c, "All in."); assert_eq!((go(&app, 4010).await.as_str(), go(&app, 410).await.as_str(), go(&app, 420).await.as_str()), ("working#1", "working#1", "done#1")); let _ = std::fs::remove_dir_all(dir);
        let (app, _core, dir) = world().await; app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap(); let day = 86_400;
        put_flow(&app, &graph(vec![json!({ "id": "s1", "kind": "start", "how": "schedule", "cron": "0 3 * * *" }), agent("s2", "x")], &[("s1", "s2", "")]), (0.0, 0.0)); app.store.tx(|c| { c.execute("UPDATE flows SET enabled = 1, cron = '0 3 * * *', minute = ?1", rusqlite::params![T / 60 + 365 * 1440])?; Ok(()) }).unwrap();
        flowrun::schedule(&app, T + 3600).await; assert!(runs(&app).is_empty(), "nothing is made up for"); flowrun::schedule(&app, T + day + 5).await; assert_eq!(runs(&app), [format!("1 open {}", day + 5)]); let _ = std::fs::remove_dir_all(dir);
    }
    /// An agent that answers the question behind it and says nothing else gives a message nothing to carry: the question goes out with its answer, not an empty notice.
    #[tokio::test]
    async fn a_message_is_never_empty() {
        for (says, exit, want) in [("ANSWER: yes", "yes", "All well? — yes"), ("ANSWER: no", "no", "All well? — no"), ("Fine.\nANSWER: yes", "yes", "Fine.")] {
            let (app, core, dir) = started(vec![start_step(), agent("s2", "Look."), json!({ "id": "s3", "kind": "condition", "question": " All well? " }), json!({ "id": "s4", "kind": "send", "to": "channel", "channel": "ch_test" })], &[("s1", "s2", ""), ("s2", "s3", ""), ("s3", "s4", exit)], |_| ()).await;
            pass(&app, 0).await; core.answer(&core.ids("working")[0], says); pass(&app, 10).await; assert_eq!((answer_is(&app, "s4", 1).as_str(), app.store.outbox_pending("ch_test").unwrap().len()), (want, 1)); let _ = std::fs::remove_dir_all(dir);
        }
    }
    /// What the owner writes while the agent works is in the journal at once, and its turn begins some milliseconds behind the end of ours: a look in between does not end the step and cut him off.
    #[tokio::test]
    async fn the_owners_word_in_a_running_turn_is_answered() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; owner_says(&core, &app, &c, "And do the docs as well.").await; core.late.store(true, Ordering::Relaxed); core.answer(&c, "The code is done."); assert!(core.with(&c, |x| x.status == "idle" && x.queued.is_empty() && x.due));
        assert_eq!((go(&app, 10).await.as_str(), core.with(&c, |x| x.alive)), ("working#1", true)); core.catches_up(); assert_eq!(go(&app, 20).await, "working#1"); core.answer(&c, "Both are done."); go(&app, 30).await; assert_eq!((go(&app, 40).await.as_str(), answer_is(&app, "s2", 1).as_str()), ("done#1", "Both are done.")); let _ = std::fs::remove_dir_all(dir);
    }
    /// The owner changes the wording of the task in the chat of a step that is over and sends it: our last line is still in it, and yet the message is his. His turn is not stopped, and the clean-up keeps the chat.
    #[tokio::test]
    async fn an_edited_message_is_the_owners() {
        let (app, core, dir, c) = one((0.0, 0.0)).await; core.answer(&c, "One."); pass(&app, 10).await; core.answer(&cur(&app, "s3").unwrap().chat, "Two."); pass(&app, 20).await; assert_eq!(run_state(&app), "done"); core.edits(&c, "Do it in another way."); hub_sees(&app, &core, "running");
        for k in 1..4 { flowrun::stops(&app, T + 100 * k).await; assert_eq!(core.ids("working"), [c.clone()], "{k}"); } core.answer(&c, "Done so."); core.gone(&c); hub_sees(&app, &core, "running"); flowrun::sweep(&app, T + 40 * 86_400).await; assert_eq!(core.chats.lock().unwrap().keys().cloned().collect::<Vec<_>>(), [c.clone()]);
        // (one of ours behind it is ours again; and while the engine starts for his next edit that one lies in the queue, and the last one in the journal is not it)
        owner_says(&core, &app, &c, "x\n(run 1, step s2, try 9)").await; assert_eq!(crate::flowchat::last_is_ours(&app, "ws", &c, 1).await, Ok(true)); core.answer(&c, "y"); owner_says(&core, &app, &c, "z\n(run 1, step s2, try 10)").await; core.answer(&c, "z");
        core.slow.store(true, Ordering::Relaxed); core.edits(&c, "Or so."); hub_sees(&app, &core, "running"); flowrun::stops(&app, T + 41 * 86_400).await; assert!(core.with(&c, |x| x.alive)); core.up(&c); assert_eq!(crate::flowchat::last_is_ours(&app, "ws", &c, 1).await, Ok(false));
        let _ = std::fs::remove_dir_all(dir);
        // in a step that stands: the numbers of the journal begin anew where it was cut, and yet the next try, of which nobody has heard, is not given twice (a life of seven thousand)
        let (app, core, dir, c) = one((0.0, 0.0)).await; for _ in 0..40 { core.event(&c, json!({ "kind": "usage" })); } core.fail(&c, "API Error: 503"); assert_eq!(go(&app, 10).await, "paused/network#1"); core.edits(&c, "Another way."); core.answer(&c, "Half."); assert!((core.with(&c, |x| x.events.len()) as i64) < cur(&app, "s2").unwrap().anchor);
        fault_in(&core, 6, Fault::DeafAfter); assert_eq!(go(&app, 320).await, "working#2"); assert!(core.fault.lock().unwrap().is_none()); go(&app, 330).await; assert_eq!((cur(&app, "s2").unwrap().stage, core.with(&c, |x| x.prompts.iter().filter(|p| p.ends_with("(run 1, step s2, try 2)")).count())), (2, 1)); core.answer(&c, "Whole."); go(&app, 340).await; assert_eq!((go(&app, 350).await.as_str(), answer_is(&app, "s2", 2).as_str()), ("done#2", "Whole."));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A full store: a hundred workflows with a hundred runs each, all steps used, long answers. (Printed, not judged: a machine is not another.)
    #[tokio::test]
    #[ignore]
    async fn how_long_a_full_store_takes() {
        let (app, core, dir) = world().await;
        let _ = &core;
        let steps: Vec<Value> = std::iter::once(json!({ "id": "s0", "kind": "start" })).chain((1..12).map(|i| agent(&format!("s{i}"), &"task ".repeat(200)))).collect();
        let arrows: Vec<Value> = (1..12).map(|i| json!({ "from": format!("s{}", i - 1), "to": format!("s{i}"), "exit": "" })).collect();
        let g = json!({ "v": 1, "steps": steps, "arrows": arrows }).to_string(); let long = "answer ".repeat(1500);
        app.store.tx(|c| { for f in 0..100 { let id = format!("fl_{f:02}");
            c.execute("INSERT INTO flows (id, workspace, name, updated_at, graph) VALUES (?1, 'ws', ?1, 1, ?2)", rusqlite::params![id, g])?;
            for n in 1..=100_i64 { c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at, ended_at, graph) VALUES (?1, ?2, 'manual', 'p:' || ?2, 1, ?3, 1, 2, ?4)", rusqlite::params![id, n, if n == 100 && f % 10 == 0 { "open" } else { "done" }, g])?;
                for s in 0..12 { c.execute("INSERT INTO flow_steps (flow, run, step, attempt, state, since, begun_at, answer) VALUES (?1, ?2, 's' || ?3, 1, ?4, 1, 1, ?5)", rusqlite::params![id, n, s, if n == 100 && s == 11 { "waiting" } else { "done" }, long])?; } } } Ok(()) }).unwrap();
        async fn took<T>(what: &str, f: impl std::future::Future<Output = T>) { let t = std::time::Instant::now(); f.await; println!("TOOK {what}: {:?}", t.elapsed()); }
        for _ in 0..2 {
            took("the list", call(&app, "GET", "flows", None)).await; took("one workflow", call(&app, "GET", "flows/fl_10", None)).await; took("its runs", call(&app, "GET", "flows/fl_10/runs", None)).await; took("one run", call(&app, "GET", "flows/fl_10/runs/100", None)).await;
            took("the cards", async { crate::flowapi::cards(&app) }).await; took("the notices", flowrun::notices(&app, T)).await; took("the schedules", flowrun::schedule(&app, T)).await; took("a pass of a run", flowrun::advance(&app, "fl_10", 100, T)).await; took("the stops", flowrun::stops(&app, T)).await;
        }
        println!("TOOK the file: {} MB", std::fs::metadata(dir.join("agents.db")).map(|m| m.len() / 1_000_000).unwrap_or(0));
        let _ = std::fs::remove_dir_all(dir);
    }
}
