//! The app-server as its source has it — one turn of a thread at a time, a message steered into it or beginning the next, a turn whose end is
//! told after the next has begun, answers and notifications in one stream but in either order, helpers under threads of their own —, driven at
//! random against the adapter: messages typed and queued, "Stop", requests decided, the process that dies, the page that leaves; and as it was
//! before, up to 0.147. What must hold is looked at on the way and at rest.
use super::{chat, tag, Bench};
use crate::session::Status;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

struct Rng(u64);
impl Rng {
    fn n(&mut self, m: u64) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 % m }
    fn p(&mut self, pct: u64) -> bool { self.n(100) < pct }
}

/// What happens in a run.
#[derive(Clone, Copy, Debug)]
struct Ways { helpers: bool, stops: bool, dies: bool, leaves: bool, helper_asks: bool, old: bool }
impl Ways { fn of(n: u64) -> Self { let b = |i: u64| n >> i & 1 == 1; Self { helpers: b(0), stops: b(1), dies: b(2), leaves: b(3), helper_asks: b(4), old: b(5) } } }

#[derive(Default)]
struct Engine {
    out: VecDeque<Value>, inbox: VecDeque<Value>, answer: Option<Value>,
    running: Option<String>, must_speak: bool, waits: Option<u64>, finishing: Vec<String>, helper: Option<String>, helper_waits: Option<u64>,
    turns: u64, helpers: u64, words: u64, asks: u64,
    /// The last words of every turn of the chat, and the turns whose end is told, in order; the sums of the threads.
    said: BTreeMap<String, String>, ended: Vec<String>, totals: BTreeMap<String, u64>,
}
const OWN: &str = "th-1";
fn note(method: &str, thread: &str, mut p: Value) -> Value { p["threadId"] = json!(thread); json!({ "method": method, "params": p }) }
fn turn(what: &str, thread: &str, id: &str, status: &str) -> Value { note(&format!("turn/{what}"), thread, json!({ "turn": { "id": id, "status": status } })) }

/// `last` — the chat's last turn that has begun, until its end is told: the chat is at work. (The ones before it only finish.)
struct Run { b: Bench, e: Engine, r: Rng, w: Ways, log: Vec<String>, bad: Vec<String>, tasks: Vec<tokio::task::JoinHandle<()>>, last: Option<String>, typed: u64, spent: u64 }
impl Run {
    fn say(&mut self, l: impl Into<String>) { self.log.push(l.into()); }
    fn wrong(&mut self, what: String) { self.log.push(format!("  !! {what}")); self.bad.push(what); }
    /// What the adapter has written meanwhile.
    async fn settle(&mut self) { while let Ok(Ok(Some(l))) = tokio::time::timeout(Duration::from_millis(4), self.b.lines.next_line()).await { let v: Value = serde_json::from_str(&l).unwrap(); self.log.push(format!("  → {} {}", v["method"].as_str().unwrap_or("(answer)"), v["params"]["turnId"].as_str().or(v["params"]["input"][0]["text"].as_str()).unwrap_or(""))); self.e.inbox.push_back(v); } }
    fn flush(&mut self) { if let Some(a) = self.e.answer.take() { self.e.out.push_back(a); } }
    /// The engine does one request; those of a thread go one after another, each answered before the next.
    fn process(&mut self) {
        let Some(q) = self.e.inbox.pop_front() else { return };
        self.flush();
        let ok = |r: Value| json!({ "id": q["id"], "result": r });
        match q["method"].as_str() {
            Some("turn/start") => {
                // (taken into the turn that runs; before, the answer gave the id of the submission, which no turn has)
                if let Some(t) = &self.e.running { let t = if self.w.old { format!("su-{}", q["id"]) } else { t.clone() }; self.e.must_speak = true; self.e.answer = Some(ok(json!({ "turn": { "id": t } }))); return }
                self.e.turns += 1;
                let t = format!("tu-{}", self.e.turns);
                self.e.running = Some(t.clone()); self.e.must_speak = false; self.e.said.insert(t.clone(), String::new());
                let a = ok(json!({ "turn": { "id": t } }));
                if self.r.p(50) { self.e.out.push_back(a); } else { self.e.answer = Some(a); }
                self.e.out.push_back(turn("started", OWN, &t, "inProgress"));
            }
            Some("turn/interrupt") => {
                let id = q["params"]["turnId"].as_str().unwrap_or("").to_string();
                if self.e.running.as_deref() == Some(&id) {
                    self.e.running = None;
                    let gone = self.e.waits.take().map(|k| note("serverRequest/resolved", OWN, json!({ "requestId": k })));
                    let when = self.r.n(3);
                    self.e.out.push_back(ok(json!({})));
                    if when == 0 { self.e.out.extend(gone.clone()); }
                    self.e.out.push_back(turn("completed", OWN, &id, "interrupted"));
                    if when == 1 { self.e.out.extend(gone); }
                    self.e.ended.push(id);
                } else {
                    if let (Some(t), false) = (self.e.running.clone(), self.e.ended.contains(&id) || self.e.finishing.contains(&id)) { self.wrong(format!("“Stop” is for {id} while {t} runs")); }
                    self.e.out.push_back(json!({ "id": q["id"], "error": { "code": -32600, "message": "no active turn to interrupt" } }));
                }
            }
            None => { let k = q["id"].as_u64(); if self.e.waits == k { self.e.waits = None; } if self.e.helper_waits == k { self.e.helper_waits = None; } }
            Some(_) => self.e.out.push_back(ok(json!({}))),
        }
    }
    /// (An answer and an end are out in a moment, the words of a turn take a request to the model.)
    fn before_the_model(&mut self) { self.flush(); while !self.e.finishing.is_empty() { self.told(); } }
    fn speaks(&mut self, thread: &str) {
        self.before_the_model();
        self.e.words += 1;
        let w = format!("w{}", self.e.words);
        let t = self.e.totals.entry(thread.to_string()).or_insert(0); *t += 1000;
        let of = |n: u64| json!({ "inputTokens": n, "cachedInputTokens": 0, "outputTokens": 0 });
        self.e.out.push_back(note("thread/tokenUsage/updated", thread, json!({ "tokenUsage": { "total": of(*t), "last": of(1000) } })));
        if thread == OWN { if let Some(t) = &self.e.running { self.e.said.insert(t.clone(), w.clone()); } self.e.must_speak = false; }
        self.e.out.push_back(note("item/completed", thread, json!({ "item": { "id": format!("m-{w}"), "type": "agentMessage", "phase": "final_answer", "text": w } })));
    }
    /// The turn is over; `late` — its end is told later, the next may begin before that.
    fn finishes(&mut self, late: bool) {
        self.before_the_model();
        let Some(t) = self.e.running.take() else { return };
        self.e.finishing.push(t);
        if !late { self.told(); }
    }
    fn told(&mut self) { if !self.e.finishing.is_empty() { let t = self.e.finishing.remove(0); self.e.out.push_back(turn("completed", OWN, &t, "completed")); self.e.ended.push(t); } }
    fn asks(&mut self, thread: &str) -> u64 { self.e.asks += 1; let k = 9000 + self.e.asks; let turn = if thread == OWN { self.e.running.clone().unwrap_or_default() } else { format!("tu-{thread}") }; self.e.out.push_back(json!({ "id": k, "method": "item/commandExecution/requestApproval", "params": { "threadId": thread, "turnId": turn, "command": "make" } })); k }
    async fn deliver(&mut self) {
        let Some(v) = self.e.out.pop_front() else { return };
        self.say(format!("  ← {} {}", v["method"].as_str().unwrap_or("answer"), v["params"]["turn"]["id"].as_str().or(v["result"]["turn"]["id"].as_str()).or(v["params"]["item"]["text"].as_str()).unwrap_or("")));
        let (m, id, own) = (v["method"].as_str().unwrap_or("").to_string(), v["params"]["turn"]["id"].as_str().unwrap_or("").to_string(), v["params"]["threadId"] == OWN);
        if own && m == "thread/tokenUsage/updated" { self.spent += 1000; }
        // (only the turn of a bot says what it has spent)
        let end = m == "turn/completed";
        let ends = self.b.s.turn_ends();
        if end { self.b.s.meta.lock().unwrap().bot = tag("chat"); }
        self.b.s.codex_on_message(v).await;
        if end { self.b.s.meta.lock().unwrap().bot = None; if self.b.s.status() == Status::Idle { self.b.s.drain_queue(); } }
        // (whoever waits for an answer reads it before the next line comes, or after)
        if m.is_empty() && self.r.p(50) { self.settle().await; }
        if own && m == "turn/started" { self.last = Some(id); } else if own && end { self.last.take_if(|l| *l == id); if self.b.s.turn_ends() != ends + 1 { self.wrong(format!("the end of {id} is counted {} times", self.b.s.turn_ends() - ends)); } }
        if let Some(l) = self.last.clone().filter(|_| self.b.s.status() == Status::Idle) { self.wrong(format!("at rest while {l} goes on")); }
    }
    /// The process dies: nothing of what it had to say comes; a new one goes on with the thread.
    async fn dies(&mut self) {
        self.say("-- the process dies");
        let _ = self.b.s.stop();
        self.b.s.wait_exit(Duration::from_secs(5)).await;
        let was = std::mem::take(&mut self.e);
        let lost: Vec<&str> = was.out.iter().filter(|v| v["method"] == "turn/completed").filter_map(|v| v["params"]["turn"]["id"].as_str()).collect();
        let ended = was.ended.iter().filter(|t| !lost.contains(&t.as_str())).cloned().collect();
        self.e = Engine { totals: was.totals, turns: was.turns, helpers: was.helpers, words: was.words, asks: was.asks, said: was.said, ended, ..Default::default() };
        self.last = None;
        self.b.again().await;
    }
    fn page(&mut self, f: impl std::future::Future<Output = ()> + Send + 'static) { self.tasks.push(tokio::spawn(f)); }
    async fn step(&mut self) {
        let s = self.b.s.clone();
        let free = self.e.running.is_some() && self.e.waits.is_none();
        match self.r.n(20) {
            0 | 1 => { let t = format!("p{}", self.typed); self.typed += 1; self.say(format!("types {t}")); self.page(async move { let _ = s.prompt(json!(t)).await; }); }
            2 => { let t = format!("q{}", self.typed); self.typed += 1; self.say(format!("queues {t}")); s.queue_push(json!(t)); if s.status() == Status::Idle { s.drain_queue(); } }
            3 if self.w.stops && matches!(s.status(), Status::Working | Status::Waiting) => { self.say("stops"); self.page(async move { let _ = s.interrupt().await; }); }
            4 => for p in s.pending() { self.say("allows"); let s = s.clone(); self.page(async move { let _ = s.answer(&p.request_id, "allow", None, None, None, false, None, None).await; }); },
            5..=7 => self.process(),
            8 => self.flush(),
            9 | 10 if free => self.speaks(OWN),
            11 if free && !self.e.must_speak => { let late = self.r.p(50); self.finishes(late); }
            12 => self.told(),
            13 if self.w.helpers && free && self.e.helper.is_none() => { self.e.helpers += 1; let h = format!("he-{}", self.e.helpers); self.e.out.push_back(turn("started", "th-h", &h, "inProgress")); self.e.helper = Some(h); }
            14 if self.e.helper.is_some() && self.e.helper_waits.is_none() => if self.r.p(50) { self.speaks("th-h"); } else if let Some(h) = self.e.helper.take() { self.e.out.push_back(turn("completed", "th-h", &h, "completed")); },
            15 if free && self.r.p(30) => { let k = self.asks(OWN); self.e.waits = Some(k); }
            16 if self.w.dies && self.r.p(15) => self.dies().await,
            17 if self.w.leaves => { self.tasks.retain(|t| !t.is_finished()); if !self.tasks.is_empty() { let i = self.r.n(self.tasks.len() as u64) as usize; self.say("a page leaves"); self.tasks[i].abort(); } }
            18 if self.w.helper_asks && self.e.helper.is_some() && self.e.helper_waits.is_none() => { let k = self.asks("th-h"); self.e.helper_waits = Some(k); }
            _ => self.deliver().await,
        }
        self.settle().await;
    }
    /// Everything on its way comes, everything asked is decided — the helpers last: what the chat is left with.
    async fn rest(&mut self) {
        self.say("-- to rest");
        let s = self.b.s.clone();
        for _ in 0..60 {
            self.settle().await;
            while !self.e.inbox.is_empty() { self.process(); }
            self.flush();
            if self.e.running.is_some() && self.e.waits.is_none() { if self.e.must_speak { self.speaks(OWN); } self.finishes(false); }
            while !self.e.finishing.is_empty() { self.told(); }
            while !self.e.out.is_empty() { self.deliver().await; }
            for p in s.pending() { let _ = s.answer(&p.request_id, "allow", None, None, None, false, None, None).await; }
            self.settle().await;
            if self.e.inbox.is_empty() && self.e.out.is_empty() && self.e.running.is_none() && self.tasks.iter().all(|t| t.is_finished()) && s.in_flight() == 0 { break }
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
        self.settle().await;
        if s.status() != Status::Idle { self.wrong(format!("at rest it is {:?}", s.status())); }
        if s.queue_len() > 0 && !s.queue_paused() { self.wrong(format!("{} left in the queue", s.queue_len())); }
        if s.codex.lock().unwrap().turn_id.is_some() { self.wrong("a turn is left open".into()); }
        let results: Vec<Value> = s.events_since(0, 100_000).into_iter().filter(|e| e["kind"] == "result").collect();
        let texts: Vec<&str> = results.iter().map(|e| e["text"].as_str().unwrap_or("")).collect();
        let want: Vec<&str> = self.e.ended.iter().map(|t| self.e.said[t].as_str()).collect();
        let words = (texts != want).then(|| format!("the answers are {texts:?}, not {want:?}"));
        let told = results.iter().map(|e| e["usage_turn"]["input_tokens"].as_u64().unwrap_or(0)).sum::<u64>() + s.codex.lock().unwrap().turn_spent.input;
        if let Some(w) = words { self.wrong(w); }
        if told < self.spent || told > self.spent && !self.w.helpers { self.wrong(format!("tokens told: {told}, spent: {}", self.spent)); }
    }
}

async fn run(seed: u64) -> (Vec<String>, Vec<String>) {
    let mut m = Run { b: chat().await, e: Engine::default(), r: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1), w: Ways::of(seed), log: Vec::new(), bad: Vec::new(), tasks: Vec::new(), last: None, typed: 0, spent: 0 };
    m.say(format!("{:?}", m.w));
    for _ in 0..45 { m.step().await; }
    m.rest().await;
    (m.bad, m.log)
}

/// Runs of every kind (`Ways`), the same ones each time. `CODEX_RUNS` — how many, `CODEX_RUN` — one of them, with its log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chats_at_random() {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(one) = env("CODEX_RUN") { let (bad, log) = run(one).await; println!("{}", log.join("\n")); assert!(bad.is_empty(), "{bad:?}"); return }
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(24));
    let runs: Vec<_> = (1..=env("CODEX_RUNS").unwrap_or(96)).map(|seed| { let gate = gate.clone(); tokio::spawn(async move { let _one = gate.acquire().await.unwrap(); (seed, run(seed).await.0) }) }).collect();
    let mut bad = Vec::new();
    for r in runs { let (seed, b) = r.await.unwrap(); if !b.is_empty() { bad.push((seed, Ways::of(seed), b)); } }
    assert!(bad.is_empty(), "{} runs ended badly, the first: {:#?}", bad.len(), &bad[..bad.len().min(6)]);
}
