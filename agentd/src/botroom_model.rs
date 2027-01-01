//! A bot's place in a room, driven at random against the adapter. Claude Code as far as its turns go: a turn for what it is given, one after another; a
//! turn it begins by itself for a subagent that has ended; requests to the owner; the limit of its account; a process that dies. The host as it gives
//! turns: one at a time or behind another, ■ again until nothing runs, a number taken back again until it is over. And the adapter that starts anew. What
//! must hold: a number has one end, the one of its own turn, with the words that turn ended with; after ■ nothing is given to the engine and nothing runs
//! there until the host gives the next number; at rest every number is told.
use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Seek};

struct Rng(u64);
impl Rng {
    fn n(&mut self, m: u64) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 % m }
    fn p(&mut self, pct: u64) -> bool { self.n(100) < pct }
}

/// What happens in a run.
#[derive(Clone, Copy, Debug)]
struct Ways { agents: bool, limits: bool, stops: bool, offs: bool, dies: bool, restarts: bool }
impl Ways { fn of(n: u64) -> Self { let b = |i: u64| n >> i & 1 == 1; Self { agents: b(0), limits: b(1), stops: b(2), offs: b(3), dies: b(4), restarts: b(5) } } }

/// A turn of Claude Code: the messages it is of (none — it has begun it by itself), what it said last.
struct Turn { of: Vec<String>, said: String }
/// `woken` — how many subagents have ended whose report lies in line, `heard` — how many reports the turn that runs has heard: behind it comes an empty turn
/// for each.
#[derive(Default)]
struct Cli { turn: Option<Turn>, inbox: VecDeque<String>, agents: Vec<String>, woken: u64, heard: u64, asks: Option<String>, out: Said, limited: bool, ids: u64, got: usize }

/// What Claude Code has said and the adapter has not read yet. It lags as the steps go, but not for longer than `LAG`: past the moment the adapter waits for
/// a turn Claude Code may begin by itself (`MOMENT_MS`), what is said is no news of this model's but of a machine that stands (`stood`: the run says nothing then).
#[derive(Default)]
struct Said(VecDeque<(Instant, Value)>);
const LAG: Duration = Duration::from_millis(MOMENT_MS / 4);
const STOOD: Duration = Duration::from_millis(MOMENT_MS * 3 / 5);
impl Said {
    fn push_back(&mut self, v: Value) { self.0.push_back((Instant::now(), v)); }
    fn pop_front(&mut self) -> Option<(Instant, Value)> { self.0.pop_front() }
    fn is_empty(&self) -> bool { self.0.is_empty() }
    fn late(&self) -> bool { self.0.front().is_some_and(|x| x.0.elapsed() > LAG) }
}

/// What came of a number as its engine and the host know it: `said` — the words its turn ended with; `cut_off` — a stop, a dead process, an adapter that
/// went: another end than an answer may be told.
#[derive(Default, Debug)]
struct Fate { said: Option<String>, begun: u32, failed: bool, cut_off: bool, restarted: bool }

struct Run { began: Instant, r: Rig, s: Arc<Session>, e: Cli, d: Rng, w: Ways, log: Vec<String>, bad: Vec<String>, at: u64, n: u64, fates: BTreeMap<u64, Fate>, last: Option<u64>, resets: u64, now: u64, halting: Option<tokio::task::JoinHandle<bool>>, offs: Vec<(u64, tokio::task::JoinHandle<Value>)>, quiet: bool, stood: bool }

fn number_in(text: &str) -> Option<u64> { text.strip_prefix("errand ")?.split_whitespace().next()?.parse().ok() }

impl Run {
    fn new(seed: u64) -> Run {
        let r = Rig::new();
        let s = r.mgr.get(ROOM).unwrap();
        let mut m = Run { began: Instant::now(), s, e: Cli::default(), d: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1), w: Ways::of(seed), log: Vec::new(), bad: Vec::new(), at: 0, n: 0, fates: BTreeMap::new(), last: None, resets: 0, now: 0, halting: None, offs: Vec::new(), quiet: false, stood: false, r };
        m.log.push(format!("{:?}", m.w));
        m.up();
        m
    }
    fn say(&mut self, l: impl Into<String>) { self.log.push(format!("{:>6} {}", self.began.elapsed().as_millis(), l.into())); }
    fn wrong(&mut self, what: String) { self.log.push(format!("  !! {what}")); self.bad.push(what); }
    fn wire(&self) -> PathBuf { self.r.root.join("wire") }
    /// The conversation's process, whoever starts it: what it is given it writes down.
    fn up(&mut self) {
        self.s = self.r.mgr.get(ROOM).unwrap();
        let cmd = format!("exec cat >> '{}'", self.wire().display());
        self.s.set_stand_in(Some((&cmd, 0)));
        self.r.up.lock().unwrap().push(self.s.clone());
        if !self.s.alive() { let _ = self.r.rt.block_on(self.r.mgr.create(CreateOpts { resume: Some(ROOM.into()), ..Default::default() })); }
    }
    /// Its process is another one: nothing of what the one before had goes on, nor comes of it what it was given and has not read (`given` — how much it was
    /// given in all).
    fn fresh(&mut self, given: usize) { self.e = Cli { ids: self.e.ids, got: given, limited: self.e.limited, ..Default::default() }; }
    /// What the adapter has written meanwhile, until it writes nothing and has nothing on its way.
    fn settle(&mut self) {
        let mut still = 0;
        for n in 1..=4_000 {
            // (the clock looks again at what nobody has: a slot that came back after the last look, a process that has gone since)
            if n % 500 == 0 { self.clock(); }
            // (no process has made the file yet)
            let new = std::fs::File::open(self.wire()).map_or_else(|_| String::new(), |mut f| { f.seek(std::io::SeekFrom::Start(self.at)).unwrap(); let mut t = String::new(); f.read_to_string(&mut t).unwrap(); t });
            let whole = new.rfind('\n').map_or(0, |i| i + 1);
            self.at += whole as u64;
            for l in new[..whole].lines() { still = 0; self.takes(serde_json::from_str(l).unwrap()); }
            // (what waits for a turn Claude Code may begin goes when none is coming; one that is says so in what the adapter has not read yet. What waits for a
            // process has it started)
            let free = self.s.pending().is_empty() && !crate::botlimit::stuck(&self.s) && (!self.s.alive() || self.s.status() == Status::Idle && !in_its_own_turn(&self.s) && (self.e.out.is_empty() || !self.s.task_unheard()));
            let going = self.s.in_flight() > 0 || self.s.queue_len() > 0 && free;
            still = if going { 0 } else { still + 1 };
            // (what is on its way through the pipe is read, too)
            if still >= 3 && (!self.s.alive() || given(&self.s).len() <= self.e.got) { return }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.wrong(format!("the adapter does not come to rest: {}", self.r.how()));
    }
    /// Claude Code reads a line of its input.
    fn takes(&mut self, v: Value) {
        let what = v["request"]["subtype"].as_str().unwrap_or("").to_string();
        if v["type"] == "user" {
            let t = v["message"]["content"][0]["text"].as_str().unwrap_or("").to_string();
            self.say(format!("  → {}", t.lines().nth(1).unwrap_or(&t)));
            self.e.got += 1;
            if self.quiet { self.wrong(format!("after ■ it is given “{}”", t.lines().nth(1).unwrap_or(&t))); }
            self.e.inbox.push_back(t);
            return self.begins()
        }
        if v["type"] != "control_request" { return }
        if what != "get_context_usage" { self.say(format!("  → {what} {}", v["request"]["task_id"].as_str().unwrap_or(""))); }
        self.e.out.push_back(json!({ "type": "control_response", "response": { "subtype": "success", "request_id": v["request_id"], "response": {} } }));
        match what.as_str() {
            "interrupt" => if self.e.turn.is_some() { if let Some(q) = self.e.asks.take() { self.e.out.push_back(json!({ "type": "control_cancel_request", "request_id": q })); } self.ends(result("")); },
            "stop_task" => { let id = v["request"]["task_id"].as_str().unwrap().to_string(); if self.e.agents.contains(&id) { self.e.agents.retain(|a| *a != id); if self.e.turn.is_none() { if let Some(q) = self.e.asks.take() { self.e.out.push_back(json!({ "type": "control_cancel_request", "request_id": q })); } } self.e.out.push_back(killed(&id)); } }
            _ => {}
        }
    }
    /// The next turn, when none runs: for a subagent that has ended, for what it was given. (That a subagent has ended is read at once, `step`: a number
    /// written before that is known, and after Claude Code has begun its turn for it, cannot be told from one that began it.)
    fn begins(&mut self) {
        if self.e.turn.is_some() { return }
        let of: Vec<String> = if self.e.woken > 0 { (self.e.woken, self.e.heard) = (0, 1); vec![] } else { match self.e.inbox.pop_front() { Some(t) => vec![t], None => return } };
        for n in of.iter().filter_map(|t| number_in(t)) { self.fates.entry(n).or_default().begun += 1; }
        self.e.out.push_back(sys("init", json!({ "session_id": "e2e00000-0000-4000-8000-000000000001" })));
        self.e.turn = Some(Turn { of, said: String::new() });
        if self.e.limited { self.cut(); }
    }
    /// The numbers of the turn that runs: of the message it began with; the system's word to go on is of the turn the limit cut.
    fn numbers(&self) -> Vec<u64> { let t = self.e.turn.as_ref().map(|t| t.of.clone()).unwrap_or_default(); t.iter().filter_map(|t| number_in(t).or_else(|| if t.contains("event: limit_over") { self.last } else { None })).collect() }
    /// … is over, with `end` for its `result`.
    fn ends(&mut self, end: Value) {
        let words = end["result"].as_str().unwrap_or("").to_string();
        let failed = end["is_error"] == true;
        for n in self.numbers() { let f = self.fates.get_mut(&n).unwrap(); if failed { f.failed = true; } else { f.said = Some(words.clone()); } if self.last == Some(n) { self.last = None; } }
        self.e.turn = None;
        self.e.out.push_back(end);
        self.over();
    }
    /// What Claude Code writes behind the end of a turn, all at once: an empty turn for every report it has heard there, then the next one.
    fn over(&mut self) {
        for _ in 0..std::mem::take(&mut self.e.heard) { self.e.out.push_back(sys("init", json!({ "session_id": "e2e00000-0000-4000-8000-000000000001" }))); self.e.out.push_back(result("")); }
        self.begins();
    }
    fn cut(&mut self) {
        // (a turn of its own that is cut too leaves the word to go on with the number that waits for it)
        if let Some(n) = self.numbers().first() { self.last = Some(*n); }
        self.e.out.push_back(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": self.resets } }));
        self.e.out.push_back(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 }));
        self.e.turn = None;
        // (what else it was given is refused the same way)
        self.over();
    }
    fn speaks(&mut self) {
        self.e.ids += 1;
        let t = format!("word {}", self.e.ids);
        self.e.out.push_back(says(&t));
        if let Some(x) = &mut self.e.turn { x.said = t; }
    }
    fn deliver(&mut self) {
        let Some((at, v)) = self.e.out.pop_front() else { return };
        self.stood |= at.elapsed() > STOOD;
        if v["type"] != "control_response" { self.say(format!("  ← {} {} {}", v["type"].as_str().unwrap_or(""), v["subtype"].as_str().unwrap_or(""), v["result"].as_str().or(v["message"]["content"][0]["text"].as_str()).or(v["task_id"].as_str()).unwrap_or(""))); }
        if self.s.alive() { self.r.hears(&self.s, v); }
    }
    fn give(&mut self) {
        // (the host gives nothing while ■ is not carried out)
        if self.halting.is_some() { return }
        self.n += 1;
        self.quiet = false;
        let n = self.n;
        self.fates.insert(n, Fate::default());
        let by = if self.d.p(50) { "owner" } else { SOVA };
        self.say(format!("gives {n}, {by}"));
        if let Err(e) = self.r.give(&turn(n, by, &format!("errand {n}"))) { self.wrong(format!("{n} is refused: {} {}", e.0, e.1)); }
    }
    fn halts(&mut self) {
        if self.halting.is_some() { return }
        self.say("■");
        for f in self.fates.values_mut() { f.cut_off = true; }
        let (mgr, s) = (self.r.mgr.clone(), self.s.clone());
        self.halting = Some(self.r.rt.spawn(async move { loop { if stop(&mgr, &s).await { return true } } }));
    }
    fn halted(&mut self) {
        if !self.halting.as_ref().is_some_and(|h| h.is_finished()) { return }
        let h = self.halting.take().unwrap();
        if self.r.rt.block_on(h).is_err() { return }
        self.say("■ is carried out");
        self.settle();
        self.quiet = true;
        if self.e.turn.is_some() || !self.e.agents.is_empty() || self.e.woken > 0 { self.wrong(format!("something runs after ■: a turn {}, subagents {:?}, woken {}", self.e.turn.is_some(), self.e.agents, self.e.woken)); }
        if self.s.alive() && self.s.status() != Status::Idle { self.wrong(format!("after ■ it is {:?}", self.s.status())); }
        if self.s.queue_len() > 0 { self.wrong("something waits after ■".into()); }
    }
    fn takes_back(&mut self) {
        if self.n == 0 { return }
        let n = 1 + self.d.n(self.n);
        self.say(format!("takes {n} back"));
        self.fates.get_mut(&n).unwrap().cut_off = true;
        let c = self.r.c.clone();
        self.offs.push((n, self.r.rt.spawn(async move { loop { let v = take_back(&c, ID, &json!({ "n": n, "chat": ROOM, "kind": "room", "off": true })).await.unwrap()["states"][0].clone(); if v["turn"] != "running" && v["state"] != "queued" { return v } } })));
    }
    fn dies(&mut self) {
        self.say("-- its process dies");
        for f in self.fates.values_mut() { f.cut_off = true; }
        // (what it was at: told as over, or waiting for the next one — which may be there at once, for what waits in the queue)
        let had: Vec<u64> = self.e.turn.iter().flat_map(|t| &t.of).chain(&self.e.inbox).filter_map(|t| number_in(t)).collect();
        let starts = self.s.starts();
        self.s.kill_now();
        let over = |n: &u64| self.r.state(*n)["turn"] != "running" || self.s.cut_holds(&botinbox::key_of(*n)) || self.s.queue_id_of(&botinbox::key_of(*n)).is_some();
        let settled = || (!self.s.alive() || self.s.starts() > starts) && self.s.in_flight() == 0 && had.iter().all(over);
        if !(0..600).any(|_| settled() || { std::thread::sleep(Duration::from_millis(10)); false }) { let how = self.r.how(); self.wrong(format!("a dead process has numbers still, {had:?}: {how}")); }
        // (what was on its way to it then may be written down behind its end)
        let j = journal(&self.s);
        let gone = j.iter().rposition(|e| e["kind"] == "exit").unwrap_or(0);
        let next = j[gone..].iter().position(|e| e["kind"] == "spawn").map_or(j.len(), |i| gone + i);
        self.fresh(j[..next].iter().filter(|e| e["kind"] == "user").count());
    }
    /// The adapter goes, and starts anew: what it had in memory is gone, and so is its engine's process.
    fn starts_anew(&mut self) {
        if self.halting.is_some() || !self.offs.is_empty() { return }
        self.say("-- the adapter starts anew");
        for f in self.fates.values_mut() { f.restarted = true; f.cut_off = true; }
        // (it went in a moment: the process of before says nothing any more)
        self.settle();
        self.r.anew();
        self.s = self.r.mgr.get(ROOM).unwrap();
        self.fresh(given(&self.s).len());
        self.up();
    }
    fn resets(&mut self) {
        self.say("the limit resets");
        self.e.limited = false;
        if self.resets > 0 { let now = self.later(self.resets * 1000 + 1); self.r.tick(now); }
    }
    /// The time of a tick of the clock, `at` or after it: past every pause between two starts since the last one.
    fn later(&mut self, at: u64) -> u64 { self.now = at.max(self.now + 700_000); self.now }
    /// The clock looks at what waits.
    fn clock(&mut self) { let now = self.later(now_ms()); self.r.rt.block_on(async { bots::look_at_queues(&self.r.mgr.all()); bots::raise_queued(&self.r.mgr, &none(), now).await; }); }
    fn step(&mut self) {
        while self.e.out.late() { self.deliver(); }
        match self.d.n(22) {
            0..=2 => self.give(),
            3 if self.w.stops => self.halts(),
            4 if self.w.offs => self.takes_back(),
            5 if self.e.turn.is_some() && self.e.asks.is_none() => self.speaks(),
            7 | 8 if self.e.turn.is_some() && self.e.asks.is_none() => { if self.e.turn.as_ref().unwrap().said.is_empty() { self.speaks(); } let t = self.e.turn.as_ref().unwrap().said.clone(); self.ends(result(&t)); }
            9 if self.e.turn.is_some() && self.e.asks.is_none() && self.d.p(30) => self.ends(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "API Error: 500", "num_turns": 1, "total_cost_usd": 0.0 })),
            // (a subagent speaks, whoever's turn it is)
            6 if self.w.agents && !self.e.agents.is_empty() => { let mut v = says("a word of the helper"); v["parent_tool_use_id"] = json!("toolu_1"); self.e.out.push_back(v); }
            10 if self.w.agents && self.e.turn.is_some() => { self.e.ids += 1; let a = format!("a{}", self.e.ids); self.e.out.push_back(subagent(&a)); self.e.agents.push(a); }
            11 if self.w.agents && !self.e.agents.is_empty() && self.e.out.is_empty() => { let a = self.e.agents.remove(0); self.e.out.push_back(sys("task_updated", json!({ "task_id": a, "patch": { "status": "completed" } }))); if self.e.turn.is_none() && self.e.asks.is_some() { let q = self.e.asks.take().unwrap(); self.e.out.push_back(json!({ "type": "control_cancel_request", "request_id": q })); } if self.e.turn.is_some() && self.d.p(50) { self.e.heard += 1; } else { self.e.woken += 1; } self.begins(); while !self.e.out.is_empty() { self.deliver(); } }
            12 if self.w.agents && self.e.asks.is_none() && (self.e.turn.is_some() || !self.e.agents.is_empty()) => { self.e.ids += 1; let q = format!("q{}", self.e.ids); self.e.out.push_back(json!({ "type": "control_request", "request_id": q, "request": { "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": { "questions": [{ "question": "Which one?" }] } } })); self.e.asks = Some(q); }
            13 => for p in self.s.pending() { self.say("the owner answers"); let _ = self.r.rt.block_on(self.s.answer(&p.request_id, "deny", None, Some("no".into()), None, false, None, None)); if self.e.asks.as_deref() == Some(p.request_id.as_str()) { self.e.asks = None; } },
            14 if self.w.limits && !self.e.limited => { self.resets = now_ms() / 1000 + 3600; self.e.limited = true; self.say("the account is out of its limit"); if self.e.turn.is_some() && self.e.asks.is_none() { self.cut(); } }
            15 if self.e.limited && self.e.out.is_empty() => self.resets(),
            16 if self.w.dies && self.d.p(20) && self.halting.is_none() => self.dies(),
            17 if self.w.restarts && self.d.p(25) => self.starts_anew(),
            18 => self.clock(),
            _ => self.deliver(),
        }
        self.settle();
        self.halted();
    }
    /// Everything on its way comes, the limit resets, every turn ends: what each number is left with.
    fn rest(&mut self) {
        self.say("-- to rest");
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(60) {
            self.settle();
            self.halted();
            while !self.e.out.is_empty() { self.deliver(); self.settle(); }
            if self.e.limited { self.resets(); self.settle(); }
            for p in self.s.pending() { let _ = self.r.rt.block_on(self.s.answer(&p.request_id, "deny", None, Some("no".into()), None, false, None, None)); self.e.asks = None; self.settle(); }
            if self.e.turn.is_some() { if self.e.turn.as_ref().unwrap().said.is_empty() { self.speaks(); } let t = self.e.turn.as_ref().unwrap().said.clone(); self.ends(result(&t)); }
            else if let Some(a) = self.e.agents.pop() { self.e.out.push_back(sys("task_updated", json!({ "task_id": a, "patch": { "status": "completed" } }))); self.e.woken += 1; self.begins(); while !self.e.out.is_empty() { self.deliver(); } }
            else if self.e.out.is_empty() && self.halting.is_none() && self.offs.iter().all(|(_, h)| h.is_finished()) { self.clock(); self.settle(); if self.e.turn.is_none() && self.e.out.is_empty() && self.s.queue_len() == 0 && self.s.in_flight() == 0 { break } }
        }
        for (n, h) in std::mem::take(&mut self.offs) { if !h.is_finished() { self.wrong(format!("{n} is not taken back")); h.abort(); continue } let _ = self.r.rt.block_on(h); }
        if self.halting.is_some() { self.wrong("■ is not carried out".into()); }
        // (what came of the last one is written down a moment after it is over)
        for _ in 0..600 { if (1..=self.n).all(|n| { let st = self.r.state(n); st["turn"] != "running" && st["state"] != "queued" }) { break } std::thread::sleep(Duration::from_millis(10)); }
        if self.s.alive() && self.s.status() != Status::Idle || self.s.queue_len() > 0 || self.s.in_flight() > 0 { self.wrong(format!("at rest it is {:?}, {} wait", self.s.status(), self.s.queue_len())); }
        for n in 1..=self.n {
            let (st, f) = (self.r.state(n), &self.fates[&n]);
            let what = format!("{n}: {st}, its engine: {f:?}");
            let how = st["turn"].as_str().unwrap_or(st["state"].as_str().unwrap_or("nobody knows it"));
            let ok = match how {
                // (the words of its own turn, and of no other)
                "answered" => f.said.is_some() && st["result"].is_u64() && Some(words_at(&self.s, &st["result"])) == f.said && st["user"].as_u64() < st["result"].as_u64(),
                "error" => f.failed || f.cut_off,
                "stopped" => f.cut_off,
                "dropped" => f.cut_off && st["why"] == "removed",
                "unknown" => f.restarted,
                _ => false,
            };
            if !ok || !f.cut_off && f.said.is_some() && how != "answered" { self.wrong(what); }
        }
    }
}

/// What went wrong in the run, and its log. One the machine stood in is run again.
fn run(seed: u64) -> (Vec<String>, Vec<String>) {
    for n in 1.. {
        let mut m = Run::new(seed);
        for _ in 0..60 { m.step(); }
        m.rest();
        if m.bad.is_empty() || !m.stood || n == 5 { return (std::mem::take(&mut m.bad), std::mem::take(&mut m.log)) }
    }
    unreachable!()
}

/// Runs of every kind (`Ways`), the same ones each time — but for the moments at which things meet: the log of the first that ends badly is printed.
/// `ROOM_RUNS` — how many, from `ROOM_FROM`; `ROOM_RUN` — one of them, with its log.
#[test]
fn a_place_in_a_room_at_random() {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(one) = env("ROOM_RUN") { let (bad, log) = run(one); println!("{}", log.join("\n")); assert!(bad.is_empty(), "{bad:?}"); return }
    let (from, many) = (env("ROOM_FROM").unwrap_or(0), env("ROOM_RUNS").unwrap_or(64));
    let next = std::sync::atomic::AtomicU64::new(from);
    let bad: Mutex<Vec<(u64, Ways, Vec<String>, Vec<String>)>> = Mutex::default();
    std::thread::scope(|t| for _ in 0..12 { t.spawn(|| loop {
        let seed = next.fetch_add(1, Ordering::Relaxed);
        if seed >= from + many { break }
        let (b, log) = run(seed);
        if !b.is_empty() { bad.lock().unwrap().push((seed, Ways::of(seed), b, log)); }
    }); });
    let mut bad = bad.into_inner().unwrap();
    bad.sort_by_key(|b| b.0);
    for b in bad.iter().take(3) { println!("-- run {}\n{}\n", b.0, b.3.join("\n")); }
    assert!(bad.is_empty(), "{} runs ended badly: {:#?}", bad.len(), bad.iter().take(6).map(|b| (b.0, b.1, &b.2)).collect::<Vec<_>>());
}
