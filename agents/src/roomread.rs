//! What a bot's chat of a room has said, read out of its journal. The adapter says of a number that its turn has ended at the first `result` behind its message,
//! and that is not always the end of the matter. Claude Code runs the helpers of an agent (`Agent`) in the background: the turn that started them ends at once — "I
//! have started two" —, and the engine goes on by itself when they report, in a turn for each of them or for several, until the last one brings the answer (the
//! order of the events, seen on a live server). So a **word** is all that the agent said to one message: the last message of each turn he took for it, the last of
//! which is the answer. A turn the engine begins by itself is for the word whose turn has started what is over now; one for something from before what is read here
//! is a word of its own, behind no message.
//!
//! Only the journal is read here, event by event: no clock, no store, no network. Whether a word is believed is for roomrun.rs to say, which knows the record of the chat and the time.
use crate::flowchat::{helper, last_text, own, seq, word};
use crate::roomtext::quiet;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

/// The events of a turn that are kept: its last message is among the last of them.
const KEPT: usize = 1000;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Word { /// the message it answers, by its number in the journal; None — none, or one from before what was read
    pub of: Option<i64>, /// its last `result`; 0 — none of its turns has ended
    pub to: i64, /// the last message of each of its turns that ended well, oldest first, and where its `result` stands
    pub said: Vec<(i64, String)>, /// how its last turn ended, when not well
    pub bad: Option<Bad>, /// he had helpers at work for it; one of them was stopped, and he has said nothing since: nobody will say the rest
    pub helped: bool, pub halted: bool, /// the adapter has asked him to write down what he remembers, before a compaction: what he says to that he says to nobody (channels.rs `told_result`)
    pub aside: bool, /// a usage limit has cut a turn of it off, and nobody has gone on with that yet — whatever he has said to it meanwhile
    pub cut: bool, /// it is heard in the turn of that one, which runs, or was cut off by a limit together with it and one line has gone on for both: what he says to that is his answer to this one too
    pub with: Option<usize>, /// it was begun by an event of the system, not by a message: by one of this worker, "" — by another one (the wake of a wait, a word of the host)
    pub event: Option<String>, /// the workers he has given work to in it: what they bring comes later, by an event of theirs; … and he has set a wait in it: what wakes him comes later, too
    pub gave: Vec<String>, pub waits: bool }
#[derive(Debug, Clone, PartialEq)]
pub enum Bad { /// in the engine's words
    Error(String), Stopped, /// the process went while a helper was at work, or while its report was being heard: nobody will say the rest
    Cut }
impl Word {
    /// The answer: the last message that says something — a report the agent had nothing to add to takes nothing back —, else the quiet mark, if that is what he said.
    pub fn text(&self) -> &str { self.last().map(|i| self.said[i].1.as_str()).unwrap_or("") }
    /// … where the `result` of that turn stands: behind it there may be empty ones.
    pub fn at(&self) -> Option<i64> { self.last().map(|i| self.said[i].0) }
    /// … and what he said on the way to it, turn by turn, and where.
    pub fn before(&self) -> &[(i64, String)] { &self.said[..self.last().unwrap_or(0)] }
    fn last(&self) -> Option<usize> { self.said.iter().rposition(|(_, t)| !t.trim().is_empty() && !quiet(t)).or_else(|| self.said.iter().rposition(|(_, t)| quiet(t))) }
}

/// What belongs together (`Reader::matter`), by the place of the words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Matter { pub mine: Vec<bool>, pub out: Vec<String>, pub gave: Vec<String>, pub waits: bool }
#[derive(Debug, Default)]
pub struct Reader {
    /// Claude Code says when a turn begins (`init`), and begins some by itself; Codex gives the last message in the `result`, and what stands before it may be a helper's
    claude: bool, codex: bool,
    /// every word begun, in the order of the messages; the one whose turn runs, the last one a turn of which has ended
    pub words: Vec<Word>,
    runs: Option<usize>, ended: Option<usize>,
    /// the lines the engine has and has begun no turn for: each has a turn of its own behind the one that runs, unless it was heard in that one
    line: VecDeque<Line>,
    turn: Vec<Value>,
    /// the line the turn that runs was begun for — `after_all`: one that was heard in the turn before —; the tasks it has started; when the last turn ended (ms)
    by: Option<i64>, after_all: Option<Option<Heard>>, began: Vec<String>, ended_at: Option<i64>,
    /// the calls by which he gives work to a worker, that have not come back yet; the workers the turn that runs has given some to
    calls: HashSet<String>, gave: Vec<String>, waits: bool,
    /// the reports that have come within the turn that runs; how many empty turns the engine may write behind the last one: one for each of those, one for the report it was begun for (the log of a live server has them for helpers; of a command nothing says that there is none)
    within: usize, empties: usize,
    /// what is not known yet (`Doubt`), in the order the engine has it
    chain: Vec<Doubt>,
    /// whose turn has started each task; the helpers at work; the tasks nobody hears of: a helper's own, those the turn itself waits for
    tasks: HashMap<String, usize>, open: HashSet<String>, mute: HashSet<String>, /// the helpers and the commands left running
    left: HashSet<String>,
    /// whose word each line is that the adapter went on with after a limit, by the number of the line: cut off once more, it is named by that. And by the number it names itself, when that stands before what is read
    again: HashMap<i64, usize>,
    /// the tasks that are over and have had no turn yet; those the turn that runs was begun for
    over: Vec<(String, Option<usize>)>, cause: Vec<(String, Option<usize>)>,
    /// (the reading began in the middle of a turn: a task it has not seen begin is of that one)
    middle: bool,
    /// the turn that runs was begun by the engine for nothing that is known here: a message whose line stands in it is what it was begun for (the adapter writes the line once the engine has the message, and the
    /// engine may be quicker with its first words. Into a turn an agent of a room takes by himself no message is written: agentd botroom.rs `holds_back`)
    bare: bool,
    /// a process has just begun: the `init` it says then is no turn's
    fresh: bool,
    /// nothing read so far says whether a turn runs: the reading may have begun in the middle of one, whoever's it is
    lead: bool,
    /// the messages whose turn went with the process, or had not begun: nobody will answer them
    pub lost: Vec<i64>, /// the words the last process to go has cut off: in a turn, before it, with a helper of theirs at work; and those whose commands it has taken along — nobody hears of these
    pub cut: Vec<usize>, pub dropped: Vec<usize>,
    /// the engine has compressed the chat, or goes on without it or with a retelling: what it was told once it may have no more (agentd journal.rs `HAS`). Or it is about to: the adapter's word that the chat is nearly full stands before that, and the
    /// engine compresses it as it takes the next message
    pub forgot: bool,
    /// the last `result` but for the empty ones the engine writes behind a turn: those are counted to one of the words that turn was the answer to, and the other one ends here
    pub spoke: i64,
    /// the last event read; every `result`; where the owner's messages of the host's inbox stand, by the permanent ids of their numbers — one given again where it was given last (chatword.rs) —, and his answers to the bot's questions: `ask:<item>:<question>`
    pub end: i64, pub ends: Vec<i64>, pub keys: HashMap<String, i64>,
}
/// What a turn has brought.
#[derive(Debug, Clone)]
struct Got { to: i64, text: String, bad: Option<Bad>, limit: bool, tasks: Vec<String>, helped: bool, gave: Vec<String>, waits: bool }
/// What the engine was given while a turn ran, or right behind its end: word `w`, by the line with the number `at`. Claude Code hears it with the next request of that turn, which it makes when a tool has come back (`heard`; what the turn has brought is its answer too: `had`), or begins a turn of its own for it once that one is over (agentd
/// botlimit.rs `stands_for`: seen on the CLI itself).
#[derive(Debug, Clone)]
struct Line { w: usize, at: i64, heard: bool, had: Option<Heard> }
/// The word before it was heard in the turn of another one, and what that turn has brought.
type Heard = Box<(Word, Got)>;
/// The adapter takes the first `result` behind a message for the end of its turn, and gives the next one — and that may have been the end of a turn the engine had begun by itself, or an empty one: from there on it is a message ahead of the engine. A message that was heard in the turn it was written into has none of its own, and the next turn is of
/// the next message; should there be one turn more than there are messages, right behind the others, it had one after all, and every one of them was of the message before. `was` — the word before all that, `had` — what the turn it was heard in has brought, `got` — its own.
#[derive(Debug, Clone)]
struct Doubt { w: usize, was: Word, had: Option<Got>, got: Option<Got> }
/// The engine goes on with what it has within some 20 ms, or not at all; and so does the adapter with its queue. (By the time the events have.)
const NEAR_MS: i64 = 30_000;
impl Reader {
    /// `from` — the message whose turn runs where the reading begins, when it begins in the middle of one.
    pub fn new(engine: &str, from: Option<i64>) -> Reader {
        let mut r = Reader { claude: matches!(engine, "" | "claude"), codex: engine == "codex", middle: from.is_some(), lead: from.is_none(), ..Default::default() };
        if from.is_some() { r.words.push(Word { of: from, ..Default::default() }); (r.runs, r.by) = (Some(0), from); }
        r
    }
    fn begin(&mut self, w: usize) { self.runs = Some(w); self.turn.clear(); self.began.clear(); self.gave.clear(); self.waits = false; (self.by, self.after_all) = (None, None); (self.words[w].halted, self.fresh, self.bare) = (false, false, false); }
    /// … for line `at`, which is of word `w`.
    fn begin_for(&mut self, w: usize, at: i64) { self.begin(w); self.by = Some(at); self.words[w].with = None; if !self.chain.is_empty() { self.doubts(w); } }
    fn doubts(&mut self, w: usize) { self.chain.push(Doubt { w, was: self.words[w].clone(), had: None, got: None }); }
    fn near(&self, e: &Value) -> bool { match (self.ended_at, e.get("ts").and_then(Value::as_i64)) { (Some(a), Some(b)) => b - a < NEAR_MS, _ => true } }
    /// The engine has line `at`, of word `w`: its turn begins, or stands behind the one that runs.
    fn takes(&mut self, w: usize, at: i64, e: &Value) {
        if self.runs.is_some() { return if self.frees() { self.has(w, at) } else { self.line.push_back(Line { w, at, heard: false, had: None }) } }
        self.settled(e);
        if self.line.is_empty() { self.begin_for(w, at); } else { self.line.push_back(Line { w, at, heard: false, had: None }); }
    }
    /// The turn that runs passed for one of a message the turn before had heard, for want of another: whether it is free for the line that has come within it.
    fn frees(&mut self) -> bool {
        let (Some(x), Some(h)) = (self.runs, self.after_all.take()) else { return false };
        if self.chain.last().is_some_and(|d| d.w == x && d.got.is_none()) { self.chain.pop(); }
        self.heard(x, h);
        true
    }
    /// … it is of line `at` of word `w`.
    fn has(&mut self, w: usize, at: i64) {
        for id in &self.began { self.tasks.insert(id.clone(), w); }
        (self.runs, self.by) = (Some(w), Some(at));
        self.doubts(w);
    }
    /// Word `w` was heard in the turn that has ended, and has none of its own, as far as one knows.
    fn heard(&mut self, w: usize, h: Option<Heard>) {
        self.doubts(w);
        let Some((was, got)) = h.map(|h| *h) else { return };
        self.words[w] = was.clone();
        self.brings(w, &got);
        if let Some(d) = self.chain.last_mut() { (d.was, d.had) = (was, Some(got)); }
    }
    /// The engine is at rest between two turns, at event `e`.
    fn settled(&mut self, e: &Value) { if !self.near(e) { self.line.clear(); self.chain.clear(); } self.had(); }
    fn had(&mut self) { let (heard, rest): (Vec<Line>, Vec<Line>) = self.line.drain(..).partition(|l| l.heard); self.line = rest.into(); for l in heard { self.heard(l.w, l.had); } }
    fn own_word(&mut self) -> usize { self.words.push(Word::default()); self.words.len() - 1 }
    /// The word made last is none after all: it goes, and whatever has named it meanwhile. (A journal is the workspace's word: it may say anything.)
    fn unmake(&mut self) {
        self.words.pop();
        let n = self.words.len();
        for l in [&mut self.cut, &mut self.dropped] { l.retain(|w| *w < n); }
        self.again.retain(|_, w| *w < n); self.tasks.retain(|_, w| *w < n); self.line.retain(|l| l.w < n); self.chain.retain(|d| d.w < n);
        for w in &mut self.words { w.with = w.with.filter(|w| *w < n); }
        for o in self.over.iter_mut().chain(&mut self.cause) { o.1 = o.1.filter(|w| *w < n); }
        (self.runs, self.ended) = (self.runs.filter(|w| *w < n), self.ended.filter(|w| *w < n));
    }
    /// The engine begins a turn: for a message that waits behind the turn before, or for what is over — of the word that has started that, the newest one of several. For something nobody has seen here (it
    /// was over before the reading began, and lay in line): a word of its own.
    fn next(&mut self, e: &Value) {
        if !self.near(e) { self.line.clear(); self.chain.clear(); }
        // (a turn right behind the one it was heard in, and nobody else to have it: its own after all)
        let alone = !self.line.is_empty() && self.over.is_empty() && self.line.iter().all(|l| l.heard);
        if !alone { self.had(); }
        if let Some(l) = self.line.pop_front() {
            if let Some(h) = &l.had { self.words[l.w] = h.0.clone(); }
            self.begin_for(l.w, l.at);
            if alone { self.after_all = Some(l.had); }
            return
        }
        self.cause = std::mem::take(&mut self.over);
        let w = match self.cause.iter().filter_map(|c| c.1).max() { Some(w) => w, None => self.own_word() };
        self.begin(w);
        self.bare = self.cause.is_empty() && self.words[w] == Word::default();
    }
    pub fn push(&mut self, e: Value) {
        self.end = self.end.max(seq(&e) as i64);
        self.forgot |= matches!(word(&e, "subtype"), "compact_boundary" | "recap_sent" | "thread_restarted") || nearly_full(&e);
        if matches!(word(&e, "kind"), "init" | "result" | "exit" | "spawn") || word(&e, "kind") == "user" && own(&e) { self.lead = false; }
        match word(&e, "kind") {
            // (what the adapter goes on with after a limit is the same message still. Which one that is the line does not say: it names the last message that stood in the journal when the turn was cut (agentd botlimit.rs `turn_ended`), and the turn
            // may have been one the engine had begun by itself, for a helper of a message before that. The word that was cut is known here; where none is, it is by the number)
            "user" if own(&e) && goes_on(&e) => {
                let (n, at) = (word(&e, "qid").split(':').nth(1).and_then(|q| q.parse::<i64>().ok()).unwrap_or(0), seq(&e) as i64);
                // (what the turn before has heard is known by now, and that it was cut with it)
                let free = !self.bare && self.frees();
                if self.runs.is_none() { self.settled(&e); }
                let named = self.words.iter().position(|w| w.of == Some(n)).or_else(|| self.again.get(&n).copied());
                let cut: Vec<usize> = (0..self.words.len()).filter(|i| self.words[*i].cut).collect();
                let of = named.filter(|w| cut.is_empty() || cut.contains(w)).or(cut.last().copied());
                // (one line goes on for all that was cut)
                for i in cut { (self.words[i].cut, self.words[i].with) = (false, of.filter(|w| *w != i)); }
                // (the turn was begun for this line, and has made a word for it already: that one goes — unless it is the very word the line names)
                let w = if std::mem::take(&mut self.bare) {
                    let was = self.words.len() - 1;
                    let w = of.filter(|w| *w < was).unwrap_or(was);
                    if w != was { for id in std::mem::take(&mut self.began) { self.tasks.insert(id, w); } self.unmake(); }
                    (self.runs, self.by) = (Some(w), Some(at));
                    if !self.chain.is_empty() { self.doubts(w); }
                    w
                } else {
                    let w = match of { Some(w) => w, None => self.own_word() };
                    if free { self.has(w, at); } else { self.takes(w, at, &e); }
                    w
                };
                self.words[w].with = None;
                self.again.extend([(n, w), (at, w)]);
            }
            "user" if own(&e) => {
                if word(&e, "qid").starts_with("in:") { self.keys.insert(word(&e, "qid").to_string(), seq(&e) as i64); }
                if let (Some(n), Some(a)) = (e.pointer("/item_answer/n").and_then(Value::as_u64), e.pointer("/item_answer/ask").and_then(Value::as_u64)) { self.keys.insert(format!("ask:{n}:{a}"), seq(&e) as i64); }
                let at = seq(&e) as i64;
                let said = Word { of: Some(at), aside: nearly_full(&e), event: e.get("bot_event").filter(|b| b.is_object()).map(|b| word(b, "worker").to_string()), ..Default::default() };
                if std::mem::take(&mut self.bare) { *self.words.last_mut().unwrap() = said; self.by = Some(at); if !self.chain.is_empty() { self.doubts(self.words.len() - 1); } return }
                self.words.push(said);
                self.takes(self.words.len() - 1, at, &e);
            }
            "init" if self.claude && !self.fresh && self.runs.is_none() => self.next(&e),
            "assistant" | "tool_result" if own(&e) => {
                // (what comes behind the end of a turn of Codex is a helper's: it marks nothing of theirs)
                // (a turn that ran when the reading began was not begun for what has reported since)
                if self.runs.is_none() { if !self.claude { return } if std::mem::take(&mut self.lead) { let w = self.own_word(); self.begin(w); } else { self.next(&e) } }
                self.calls.extend(gives(&e));
                if word(&e, "kind") == "tool_result" { let (given, waits) = given(&e, &mut self.calls); self.gave.extend(given); self.waits |= waits; for l in &mut self.line { l.heard = true; if Some(l.w) != self.runs { self.words[l.w].with = self.runs; } } }
                if self.turn.len() >= 2 * KEPT { self.turn.drain(..KEPT); }
                self.turn.push(e);
            }
            "result" => self.result(&e),
            // (the adapter's own word that a limit has cut the turn that has just ended)
            "system" if e.pointer("/data/waits_for").is_some_and(|w| w == "limit") || e.pointer("/data/continues").is_some_and(Value::is_string) => if let Some(w) = self.ended.filter(|w| matches!(self.words[*w].bad, Some(Bad::Error(_)))) { self.words[w].cut = true; },
            "task" => self.task(&e),
            "exit" | "spawn" => self.gone(),
            "system" if word(&e, "subtype") == "agentd_restart" => self.gone(),
            _ => {}
        }
    }
    fn result(&mut self, e: &Value) {
        let (to, whole, bad, stopped) = (seq(e) as i64, word(e, "text"), e.get("is_error") == Some(&Value::Bool(true)), e.get("stopped") == Some(&Value::Bool(true)));
        self.ends.push(to);
        let turn = std::mem::take(&mut self.turn);
        // (the owner waited for the result and the bot gave the quiet mark: the adapter has put what came of it in the `result` — agentd botasked.rs, and that is what was said)
        let instead = e.get("unsaid") == Some(&Value::Bool(true));
        let text = if (self.codex || instead) && !whole.trim().is_empty() { whole.to_string() } else { last_text(&turn).unwrap_or_else(|| whole.to_string()) };
        let (runs, by, bare, after_all) = (self.runs.take(), self.by.take(), std::mem::take(&mut self.bare), self.after_all.take());
        self.ended_at = e.get("ts").and_then(Value::as_i64);
        // an empty turn behind the one that has ended: the engine writes one for every report it has heard in it, and none of them is a word. (A message may have come in between: its turn has not begun — though the adapter takes this for the end of it, and gives the next one)
        if self.claude && turn.is_empty() && text.trim().is_empty() && !bad && !stopped {
            match (runs, by) {
                (Some(w), Some(at)) if self.words[w] != Word::default() => {
                    // (none is to come for a report any more: it may be the turn of the message itself, which says nothing)
                    let own = self.empties == 0;
                    if self.chain.last().is_some_and(|d| d.w == w && d.got.is_none()) { self.chain.pop(); }
                    let (heard, had) = (own || after_all.is_some(), after_all.flatten());
                    if let Some(h) = &had { self.brings(w, &h.1); }
                    self.line.push_front(Line { w, at, heard, had });
                }
                _ => { if runs.is_some_and(|w| w + 1 == self.words.len() && self.words[w] == Word::default()) { self.unmake(); } let mut c = std::mem::take(&mut self.cause); c.append(&mut self.over); self.over = c; }
            }
            self.empties = self.empties.saturating_sub(1);
            if let Some(w) = self.ended { self.words[w].to = to; }
            return
        }
        self.spoke = to;
        let i = match runs { Some(w) => w, None => self.own_word() };
        let bad = if stopped { Some(Bad::Stopped) } else if bad { Some(Bad::Error(if whole.trim().is_empty() { text.clone() } else { whole.to_string() })) } else { None };
        let limit = matches!(&bad, Some(Bad::Error(w)) if crate::steprun::transient(w) == Some("limit"));
        let got = Got { to, text, bad, limit, tasks: std::mem::take(&mut self.began), helped: self.words[i].helped, gave: std::mem::take(&mut self.gave), waits: std::mem::take(&mut self.waits) };
        self.empties = std::mem::take(&mut self.within) + !self.cause.is_empty() as usize;
        self.cause.clear();
        // (what was heard in it has its answer too — but for what it has left at work)
        for k in 0..self.line.len() {
            if !self.line[k].heard || self.line[k].had.is_some() { continue }
            let (w, got) = (self.line[k].w, Got { tasks: vec![], helped: false, gave: vec![], waits: false, ..got.clone() });
            let was = Word { with: None, ..self.words[w].clone() };
            self.brings(w, &got);
            self.line[k].had = Some(Box::new((was, got)));
        }
        // (one turn more than there are messages: `Doubt`)
        if bare && !self.chain.is_empty() && self.chain.iter().filter(|d| d.got.is_some()).count() < self.chain.len() {
            self.unmake();
            let mut chain = std::mem::take(&mut self.chain);
            let all: Vec<Got> = chain.iter_mut().filter_map(|d| d.got.take()).chain([got]).collect();
            for d in &chain { self.words[d.w] = d.was.clone(); }
            let from = chain.len() - all.len();
            for d in &chain[..from] { if let Some(g) = &d.had { self.brings(d.w, g); } }
            for (d, g) in chain[from..].iter_mut().zip(all) { self.brings(d.w, &g); d.got = Some(g); self.ended = Some(d.w); }
            self.chain = chain;
            return
        }
        if let Some(d) = self.chain.last_mut().filter(|d| d.w == i && d.got.is_none()) { d.got = Some(got.clone()); }
        self.brings(i, &got);
        self.ended = Some(i);
    }
    /// A turn of word `i` has ended with that.
    fn brings(&mut self, i: usize, g: &Got) {
        for id in &g.tasks { self.tasks.insert(id.clone(), i); }
        let w = &mut self.words[i];
        w.helped |= g.helped;
        (w.to, w.halted, w.with) = (g.to, false, None);
        w.bad = g.bad.clone();
        w.cut |= g.limit;
        if w.bad.is_none() { w.said.push((g.to, g.text.clone())); }
        for id in &g.gave { if !w.gave.contains(id) { w.gave.push(id.clone()); } }
        w.waits |= g.waits;
    }
    fn task(&mut self, e: &Value) {
        let (id, status, sub) = (word(e, "task_id"), word(e, "status"), word(e, "subtype"));
        // (a helper's own, and one the turn itself waits for — a command that takes some seconds is a task too —, begin no turn when they end)
        if sub == "task_started" && (e.get("owned_by_subagent") == Some(&Value::Bool(true)) || e.get("is_backgrounded") == Some(&Value::Bool(false))) { self.mute.insert(id.to_string()); }
        if self.mute.contains(id) { return }
        if sub == "task_started" {
            if let Some(w) = self.runs.or(self.ended) { self.tasks.insert(id.to_string(), w); self.words[w].helped |= helper(e); }
            if self.runs.is_some() { self.began.push(id.to_string()); }
            if helper(e) { self.open.insert(id.to_string()); }
            self.left.insert(id.to_string());
            return
        }
        let stopped = matches!(status, "stopped" | "killed" | "cancelled");
        if sub != "task_notification" && !stopped && !matches!(status, "completed" | "failed" | "error") { return }
        self.open.remove(id);
        self.left.remove(id);
        // (its first end is the one that counts: a stop that comes to one that has just reported is told as well)
        if self.over.iter().chain(&self.cause).any(|o| o.0 == id) { return }
        let of = self.tasks.get(id).copied().or(if self.middle { Some(0) } else { None });
        // (one that was stopped does not wake the agent)
        if stopped { if let Some(w) = of { self.words[w].halted |= self.words[w].helped; } return }
        if self.runs.is_some() { self.within += 1; }
        self.over.push((id.to_string(), of));
    }
    /// The process is gone, or the adapter with it. A helper that was at work, a report that was being heard: the last word on it was none.
    pub fn gone(&mut self) {
        let heard = |c: &(String, Option<usize>)| c.1.filter(|w| self.words[*w].helped);
        let mut cut: Vec<usize> = self.open.iter().filter_map(|id| self.tasks.get(id).copied()).chain(self.over.iter().filter_map(heard)).collect();
        // (it goes once, and the next one begins: both are told of here)
        let went: Vec<usize> = cut.iter().copied().chain(self.runs).chain(self.line.iter().filter(|l| l.had.is_none()).map(|l| l.w)).collect();
        if !went.is_empty() { self.cut = went; }
        self.dropped.extend(self.left.iter().filter(|id| !self.open.contains(*id)).filter_map(|id| self.tasks.get(id).copied()));
        if let Some(w) = self.runs.take() { let gave = std::mem::take(&mut self.gave); self.words[w].gave.extend(gave); self.words[w].waits |= std::mem::take(&mut self.waits); if self.words[w].to > 0 { cut.push(w); } else if let Some(m) = self.words[w].of { self.lost.push(m); } }
        for w in cut { if self.words[w].to > 0 { self.words[w].bad = Some(Bad::Cut); } }
        // (what was to go on after a limit is cut still)
        for Line { w, .. } in std::mem::take(&mut self.line).into_iter().filter(|l| l.had.is_none()) { if self.words[w].to > 0 { self.words[w].cut = true; } else if let Some(m) = self.words[w].of { self.lost.push(m); } }
        self.turn.clear(); self.open.clear(); self.left.clear(); self.mute.clear(); self.over.clear(); self.cause.clear(); self.began.clear(); self.chain.clear(); self.calls.clear(); self.gave.clear();
        (self.by, self.after_all, self.ended_at, self.within, self.empties) = (None, None, None, 0, 0);
        (self.fresh, self.bare) = (true, false);
    }
    /// The word that answers message `m`, once a turn of it has ended.
    pub fn of(&self, m: i64) -> Option<usize> { self.words.iter().position(|w| w.of == Some(m) && w.to > 0) }
    /// The agent is at work on word `w` — in a turn, or through helpers; on any.
    pub fn works_on(&self, w: usize) -> bool { self.running_on(w) || self.open.iter().any(|id| self.tasks.get(id).copied().or(if self.middle { Some(0) } else { None }) == Some(w)) }
    pub fn works(&self) -> bool { self.runs.is_some() || !self.open.is_empty() }
    pub fn running(&self) -> bool { self.runs.is_some() }
    /// The turn that runs is of word `w`; the helpers at work for it.
    pub fn running_on(&self, w: usize) -> bool { self.runs.is_some() && (self.runs == Some(w) || self.words[w].with == self.runs) }
    pub fn helpers_of(&self, w: usize) -> Vec<String> { self.open.iter().filter(|id| self.tasks.get(*id) == Some(&w)).cloned().collect() }
    /// A turn may begin in a moment for word `w`: something he had left at work for it is over, or the adapter has gone on with it after a limit. For any: or a message was written into the turn that has ended.
    pub fn soon_on(&self, w: usize) -> bool { self.over.iter().any(|o| o.1 == Some(w)) || self.words[w].to > 0 && self.line.iter().any(|l| l.w == w && l.had.is_none()) }
    /// Whether what stands here for word `w` may be another one's: that is known as soon as the engine is at rest (`Doubt`).
    pub fn unsure(&self, w: usize) -> bool { self.chain.iter().any(|d| d.w == w) || self.line.iter().any(|l| l.w == w && l.had.is_some()) }
    /// From which event on what stands here may be another word's (`Doubt`): that is known as soon as the engine is at rest. None — nothing of it.
    pub fn doubt(&self) -> Option<i64> { self.chain.iter().flat_map(|d| d.had.iter().chain(&d.got)).map(|g| g.to).chain(self.line.iter().filter_map(|l| l.had.as_ref().map(|h| h.1.to))).min() }
    /// Whether `f` is so of a word to which belongs what the turn has brought that ended at event `at` — its place here, how many texts it had before that —, whatever may turn out yet (`Doubt`). None — it hangs on that: of the words that may have it — of a chain each one the turns behind it may be shifted to — it is so of some, and not of others.
    pub fn holds(&self, at: i64, f: impl Fn(usize, usize) -> bool) -> Option<bool> {
        let there = |g: &Option<Got>| g.as_ref().is_some_and(|g| g.to == at);
        let heard = |l: &Line| l.had.as_ref().is_some_and(|h| h.1.to == at);
        // (one that has a turn of its own by now, whichever that is, has not had the one it was heard in)
        let had = |d: &Doubt| d.got.is_none() && there(&d.had);
        let open = |i: usize| self.chain.iter().any(|d| d.w == i && (there(&d.got) || had(d))) || self.line.iter().any(|l| l.w == i && heard(l));
        let sure = |(i, w): (usize, &Word)| !open(i) && w.said.iter().position(|s| s.0 == at).or((w.to == at).then_some(w.said.len())).is_some_and(|k| f(i, k));
        if self.words.iter().enumerate().any(sure) { return Some(true) }
        let (of, short) = (|d: &Doubt| f(d.w, d.was.said.len()), self.chain.iter().filter(|d| d.got.is_none()).count());
        let mut may = self.chain.iter().any(|d| had(d) && of(d)) || self.line.iter().any(|l| heard(l) && l.had.as_ref().is_some_and(|h| f(l.w, h.0.said.len())));
        if let Some(k) = self.chain.iter().position(|d| there(&d.got)) {
            let l = &self.chain[k.saturating_sub(short)..=k];
            if l.iter().all(of) { return Some(true) }
            may |= l.iter().any(of);
        }
        (!may).then_some(false)
    }
    /// Something more may come for word `w` though nobody is waited for: a command he has left running for it — a server, the tests — is at work, or has just come to its end; or a limit has cut a turn of it off, and he goes on when that is over.
    pub fn leaves(&self, w: usize) -> bool { self.words[w].cut || self.soon_on(w) || self.left.iter().any(|id| self.tasks.get(id) == Some(&w)) }
    pub fn soon(&self) -> bool { !self.over.is_empty() || !self.line.is_empty() }
    /// Whether the turn of message `m` runs, or is to come behind the one that runs.
    pub fn owes(&self, m: i64) -> bool { let at = |w: usize| self.words[w].of == Some(m) && self.words[w].to == 0; self.runs.is_some_and(at) || self.runs.is_some() && (self.line.iter().any(|l| at(l.w)) || self.chain.iter().any(|d| d.got.is_none() && at(d.w))) }
    /// The turn of word `w` runs, or is to come: its message waits behind the turn that runs, or that has just ended.
    pub fn waits(&self, w: usize) -> bool { self.runs == Some(w) || self.line.iter().any(|l| l.w == w) || self.chain.iter().any(|d| d.got.is_none() && d.w == w) }
    /// The words that are one matter with those of messages `of`: their own; those the events of the workers have begun whom he has given work to in it — and that work may be given on —; those the wake of a wait he has set in it has. And the workers of it who have not
    /// reported since they were given something, all of its workers, whether a wait of it is the last one he has set. `alone` — nobody but the matter has a word in this chat: an event of a worker whose beginning nothing here tells of is of it, too.
    pub fn matter(&self, of: &[i64], alone: bool) -> Matter {
        let (mut m, mut wait, mut on) = (Matter { mine: vec![false; self.words.len()], ..Default::default() }, None, false);
        let known = |id: &str| self.words.iter().any(|w| w.gave.iter().any(|g| g == id));
        for (i, w) in self.words.iter().enumerate() {
            let own = w.of.is_some_and(|n| of.contains(&n));
            on |= own;
            let is = own || match w.event.as_deref() { None => false, Some("") => wait == Some(true), Some(id) => m.gave.iter().any(|g| g == id) || alone && on && !known(id) };
            m.mine[i] = is;
            if let Some(id) = &w.event { if is { m.out.retain(|x| x != id); } if id.is_empty() { wait = None; } }
            if is { for id in &w.gave { if !m.gave.contains(id) { m.gave.push(id.clone()); } if !m.out.contains(id) { m.out.push(id.clone()); } } }
            if w.waits { wait = Some(is); }
        }
        m.waits = wait == Some(true);
        m
    }
    /// The record says that no helper is at work: the end of one may never have been told (agentd session.rs, `background_tasks_changed`), and it wakes nobody.
    pub fn alone(&mut self) { self.open.clear(); }
}
/// Whether the record of a chat says that its agent is at work, or asks somebody: in a turn, or through helpers, whose turn has ended.
pub fn busy(r: &Value) -> bool { matches!(word(r, "status"), "starting" | "working" | "waiting") || r["pending"].as_i64().unwrap_or(0) > 0 || helpers(r) }
/// … or is held by a limit, or by another wait of the adapter's, and goes on by himself when that is over. (Its clock looks for that every quarter of a minute: until then what he goes on with lies in the queue.)
pub fn held(r: &Value) -> bool { r["limit_until"].is_i64() || r["waits_for"].is_string() || r["queued"].as_array().is_some_and(|q| q.iter().any(goes_on)) }
/// The adapter asks him to write down what he remembers, for the engine is to compress the chat soon.
fn nearly_full(e: &Value) -> bool { e.pointer("/bot_event/type").is_some_and(|t| t == "context_near_full") }
/// What the adapter goes on with after a limit: the same message still (agentd botlimit.rs `continuation`).
fn goes_on(e: &Value) -> bool { ["limit:", "retry:"].iter().any(|k| word(e, "qid").starts_with(k)) }
/// The calls in event `e` by which a bot gives work to a worker, or sets a wait (agentd bots.rs, botwaits.rs): the tools of his own server — on an engine other than Claude Code the command that stands for them —, by their ids.
fn gives(e: &Value) -> Vec<String> {
    const TOOLS: [&str; 3] = ["start_worker", "message_worker", "wait"];
    let is = |b: &Value| { let (name, said) = (word(b, "name"), b["input"].to_string()); TOOLS.iter().any(|t| name == format!("mcp__bot__{t}") || said.contains(&format!(" bot {t}"))) };
    e["content"].as_array().into_iter().flatten().filter(|b| word(b, "type") == "tool_use" && is(b)).map(|b| word(b, "id").to_string()).filter(|id| !id.is_empty()).collect()
}
/// … and the workers the answers to such calls in event `e` name, `{"worker": "<id>", …}`; whether one says that a wait stands, `{"wait": <number>, …}`.
fn given(e: &Value, calls: &mut HashSet<String>) -> (Vec<String>, bool) {
    let (mut out, mut waits) = (Vec::new(), false);
    for b in e["content"].as_array().into_iter().flatten().filter(|b| word(b, "type") == "tool_result" && calls.remove(word(b, "tool_use_id"))) {
        let text = match &b["content"] { Value::String(t) => t.clone(), l => l.as_array().into_iter().flatten().map(|x| word(x, "text")).collect::<String>() };
        let of = |k: &str| text.find(&format!("\"{k}\"")).and_then(|i| text[i + k.len() + 2..].trim_start().strip_prefix(':')).map(str::trim_start);
        if of("wait").is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit())) { waits = true; continue }
        out.extend(of("worker").and_then(|t| t.strip_prefix('"')?.split_once('"')).map(|x| x.0.to_string()).filter(|id| crate::ids::plain_id(id)));
    }
    (out, waits)
}
/// … through helpers.
pub fn helpers(r: &Value) -> bool { r.get("alive") != Some(&Value::Bool(false)) && r["tasks"].as_array().is_some_and(|t| t.iter().any(|t| helper(t) && t.get("owned_by_subagent") != Some(&Value::Bool(true)))) }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A journal in short, one event a word: `u` — a message, `m` — the event before a compaction, `i` — `init`, `a:text` — the agent says it, `t` — he calls a tool, `r` — the turn ends (`r!text` — in an error, `rs` — stopped, `q:text` — with the quiet mark the adapter did not take), `h1` — helper 1
    /// begins, `H1` — it reports, `k1` — it is stopped, `c1` — a command is left running, `f1` — one the turn waits for, `C1` — it is over, `s` — a process begins, `x` — it is gone, `l1` — the adapter goes on
    /// after a limit with what message 1 was given.
    fn read(engine: &str, from: Option<i64>, journal: &str) -> Reader {
        let mut r = Reader::new(engine, from);
        for (i, w) in journal.split_whitespace().enumerate() {
            let (kind, rest) = w.split_at(1);
            let task = |sub: &str, status: &str, id: String, of: &str| json!({ "kind": "task", "subtype": sub, "task_id": id, "status": status, "task_type": of });
            let mut e = match kind {
                "u" => json!({ "kind": "user", "content": "x" }), "m" => json!({ "kind": "user", "content": "x", "bot_event": { "type": "context_near_full" } }), "l" => json!({ "kind": "user", "content": "go on", "qid": format!("limit:{rest}") }), "i" => json!({ "kind": "init" }), "s" => json!({ "kind": "spawn" }), "x" => json!({ "kind": "exit" }),
                "a" => json!({ "kind": "assistant", "content": [{ "type": "text", "text": rest.trim_start_matches(':') }] }),
                "t" => json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t", "name": "Read" }] }),
                "q" => json!({ "kind": "result", "text": rest.trim_start_matches(':'), "unsaid": true }), "r" => match rest { "" => json!({ "kind": "result", "text": "" }), "s" => json!({ "kind": "result", "text": "half", "stopped": true }), t => json!({ "kind": "result", "text": t.trim_start_matches('!'), "is_error": t.starts_with('!') }) },
                "h" => task("task_started", "running", format!("h{rest}"), "local_agent"), "H" => task("task_notification", "completed", format!("h{rest}"), ""), "k" => task("task_updated", "killed", format!("h{rest}"), ""),
                "f" => { let mut t = task("task_started", "running", format!("c{rest}"), "local_bash"); t["is_backgrounded"] = json!(false); t }
                "c" => task("task_started", "running", format!("c{rest}"), "local_bash"), "C" => task("task_notification", "completed", format!("c{rest}"), ""),
                _ => panic!("{w}"),
            };
            e["seq"] = json!(i as i64 + 1);
            // (a tool that is called comes back)
            if kind == "t" && rest.is_empty() { r.push(e.clone()); e["kind"] = json!("tool_result"); }
            // (the engine tells an end twice)
            if kind == "H" || kind == "C" { let mut twice = e.clone(); (twice["subtype"], twice["seq"]) = (json!("task_updated"), json!(i as i64)); r.push(twice); }
            r.push(e);
        }
        r
    }
    /// What came of it: whose words, up to where, the answer, what he said on the way; whether he is at work on it (`…`), or will be in a moment (`soon`).
    fn show(r: &Reader) -> String {
        let end = |i: usize| format!("{}{}", if r.works_on(i) { " …" } else { "" }, if r.soon_on(i) { " soon" } else { "" });
        let w = |(i, w): (usize, &Word)| { let whose = w.of.map(|n| n.to_string()).unwrap_or("-".into()); if w.to == 0 { return format!("{whose}{}", end(i)) } format!("{whose}→{} {}{}{}{}", w.to, w.text(), if w.before().is_empty() { String::new() } else { format!(" ({})", w.before().iter().map(|b| b.1.as_str()).collect::<Vec<_>>().join(",")) }, match &w.bad { None => String::new(), Some(Bad::Error(t)) => format!(" !{t}"), Some(Bad::Stopped) => " stopped".into(), Some(Bad::Cut) => " cut".into() }, if w.halted { " halted".to_string() } else if w.aside { " aside".into() } else { w.with.map(|x| format!(" with {}", r.words[x].of.unwrap_or(0))).unwrap_or_default() }) + &end(i) };
        r.words.iter().enumerate().map(w).collect::<Vec<_>>().join(" | ")
    }

    /// Whose a text is, asked while that is in doubt: what is so whichever way it turns out is known at once, what hangs on it is not. The messages are 1, 10, 13 and 18; what the turn of the second has said may be the answer to the third as well, and that of the fourth the third's.
    #[test]
    fn what_holds_whatever_may_turn_out() {
        let holds = |r: &Reader, at: i64, of: &[i64]| r.holds(at, |i, _| r.words[i].of.is_some_and(|m| of.contains(&m)));
        let began = "u i h1 a:started r H1 i a:one r u i r u i t a:first r";
        let r = read("", None, began);
        assert_eq!([holds(&r, 17, &[10]), holds(&r, 17, &[13]), holds(&r, 17, &[1]), holds(&r, 9, &[1]), holds(&r, 9, &[10])], [Some(true), None, Some(false), Some(true), Some(false)]);
        let r = read("", None, &format!("{began} u i t a:second r"));
        assert_eq!([holds(&r, 22, &[18]), holds(&r, 22, &[13]), holds(&r, 22, &[13, 18]), holds(&r, 22, &[1, 10]), holds(&r, 17, &[13])], [None, None, Some(true), Some(false), None]);
        // (one turn more says it)
        let r = read("", None, &format!("{began} u i t a:second r i a:third r"));
        assert_eq!([holds(&r, 17, &[10]), holds(&r, 17, &[13]), holds(&r, 22, &[13]), holds(&r, 22, &[18]), holds(&r, 25, &[18])], [Some(true), Some(false), Some(true), Some(false), Some(true)]);
        // (a turn that broke belongs to its message, though nothing was said in it; and how many texts were there before)
        let r = read("", None, "u i a:one r u i r!no");
        assert_eq!((holds(&r, 7, &[5]), r.holds(4, |_, k| k == 0), r.holds(4, |_, k| k > 0)), (Some(true), Some(true), Some(false)));
    }

    /// A message and its answer; the engine goes on by itself; a message written into a turn; what the end of a process takes with it.
    #[test]
    fn what_an_agent_says_to_a_message_is_one_word() {
        for (what, journal, want) in [
            ("a turn", "u i a:look t a:yes r", "1→6 yes"),
            ("a turn that runs", "u i a:look", "1 …"),
            ("the quiet mark where the owner waits", "u i a:NO_REPLY q:docs_ready", "1→4 docs_ready"),
            ("… and where he does not", "u i a:NO_REPLY r", "1→4 NO_REPLY"),
            ("two messages, one after another", "u i a:one r u i a:two r", "1→4 one | 5→8 two"),
            // a live server, three of them together: a turn for the first report, the others heard in it, an empty turn for each, the real next one, an empty one
            // behind it
            ("helpers", "u i h1 h2 h3 a:started r H1 i H2 H3 a:one_of_three r i r i r i r i a:all_three r i r", "1→24 all_three (started,one_of_three)"),
            ("… at work", "u i h1 h2 a:started r H1 i a:one r", "1→10 one (started) …"),
            ("… between the end of a turn and the empty ones behind it", "u i h1 h2 a:started r H1 i H2 a:one r", "1→11 one (started) soon"),
            ("… and behind them", "u i h1 h2 a:started r H1 i H2 a:one r i r i r", "1→15 one (started) soon"),
            ("… a report nobody has heard yet", "u i h1 a:started r H1", "1→5 started soon"),
            ("… he adds nothing to the last one", "u i h1 a:the_answer r H1 i a:NO_REPLY r", "1→9 the_answer"),
            ("… the turn for it falls", "u i h1 a:started r H1 i r!529", "1→8 started !529"),
            ("… stopped with them", "u i h1 a:started r k1", "1→5 started halted"),
            ("… stopped when it has reported", "u i h1 a:started r H1 k1", "1→5 started soon"),
            ("… he stops one himself", "u i h1 k1 a:without_it r", "1→6 without_it"),
            ("… those of another matter are stopped", "u i c1 a:it_runs r C1 i a:done r u i h2 a:started r k2", "1→9 done (it_runs) | 10→14 started halted"),
            ("… and in the turn for them", "u i h1 a:started r H1 i rs", "1→8 started stopped"),
            ("the process goes while one is at work", "u i h1 a:started r x", "1→5 started cut"),
            ("… while its report is heard", "u i h1 a:started r H1 i a:half s", "1→5 started cut"),
            ("… when all is said", "u i h1 H1 a:all r i r i a:done r i r x", "1→13 done (all)"),
            ("a command left running, and its end much later", "u i c1 a:it_runs r C1 i a:it_is_done r", "1→9 it_is_done (it_runs)"),
            ("… the process goes when it is over", "u i c1 a:it_runs r C1 x", "1→5 it_runs"),
            ("… its end alone", "C1 i a:it_is_done r", "-→4 it_is_done"),
            // what was left at work for one message is over while another one is answered: each keeps its answer
            ("a command of before", "u i c1 a:it_runs r u i C1 a:hello r i a:it_is_done r", "1→13 it_is_done (it_runs) | 6→10 hello"),
            ("… from before what is read", "u i C1 a:hello r i a:it_is_done r", "1→5 hello | -→8 it_is_done"),
            ("… and over before it", "u i r i a:hello r i a:it_is_done r i r", "1→6 hello | -→11 it_is_done"),
            ("… while helpers of his are at work", "u i C1 h1 a:started r i a:it_is_done r H1 i a:all r", "1→13 all (started) | -→9 it_is_done"),
            ("… and he has not begun yet", "u i C1 a:hello r", "1→5 hello"),
            ("a message written into a turn that the engine has begun by itself", "u i c1 a:it_runs r C1 i u a:done r i a:hello r", "1→10 done (it_runs) | 8→13 hello"),
            ("… behind which it takes up reports first", "u i h1 a:started r H1 i u H1 a:one r i r i a:hello r", "1→13 one (started) | 8→16 hello"),
            // (the engine takes a message before the reports that lie in line)
            ("… with more reports in line", "u i h1 h2 a:started r H1 i u H2 a:one r i r i a:two r i r i a:hello r", "1→22 hello (started,one) | 9→19 two"),
            ("… right behind the end of a turn, before the empty ones", "u i h1 H1 a:all r u i r i a:hello r", "1→9 all soon | 7→12 hello"),
            ("… taken in at once", "u i u a:both r", "1→5 both | 3"),
            ("… and the next message", "u i u t a:both r u i a:next r", "1→6 both | 3→6 both | 7→10 next"),
            // (seen on the adapter itself, roomrig/real/in_order.rs: it takes the empty turn for the end of the first of them)
            ("two messages behind a report", "u i h1 a:started r H1 i a:one r u i r u i a:first r i a:second r", "1→12 one (started) | 10→16 first | 13→19 second"),
            ("… three", "u i h1 a:started r H1 i a:one r u i r u i a:first r u i a:second r i a:third r", "1→12 one (started) | 10→16 first | 13→20 second | 17→23 third"),
            ("… the second is heard in the turn of the first", "u i h1 a:started r H1 i a:one r u i r u i t a:both r u i a:third r", "1→12 one (started) | 10→17 both | 13→17 both | 18→21 third"),
            ("… is heard there, and has a turn all the same", "u i h1 a:started r H1 i a:one r u i r u i t a:first r u i t a:second r i a:third r", "1→12 one (started) | 10→17 first | 13→22 second | 18→25 third"),
            ("a message heard in the turn for a report, the next one behind the empty turn", "u i h1 a:started r H1 i u t a:both r i r u i a:next r", "1→13 both (started) | 8→11 both | 14→17 next"),
            ("a message written into the turn for a report, the next one right behind it", "u i h1 a:started r H1 i u a:one r u i r i a:first r i a:second r", "1→13 one (started) | 8→16 first | 11→19 second"),
            ("the limit cuts the turn for a report: what goes on names the last message there", "u i h1 a:started r u i a:hello r H1 i r!quota l6 i a:all r", "1→16 all (started) | 6→9 hello"),
            ("… and the message before it: one line goes on for both", "u i h1 a:started r u i r!quota H1 i r!quota l6 i a:all r", "1→11 started !quota with 6 | 6→15 all"),
            ("… and a message that was heard in the turn it has cut", "u i h1 a:started r H1 i u t a:half r!quota i l8 a:both r", "1→11 started !quota with 8 | 8→15 both"),
            ("… is settled by that, and no other cut is of it", "u i h1 a:started r H1 i u t a:half r!quota l8 i a:both r u i a:half r!quota l16 i a:next r", "1→11 started !quota with 8 | 8→15 both | 16→23 next"),
            ("… whose other helper reports before he goes on", "u i h1 h2 a:started r H1 i r!quota H2 i a:one r l1 i a:all r", "1→17 all (started,one)"),
            ("what goes on after a limit is written into the turn for a report", "u i h1 a:started r u i r!quota H1 i l6 a:one r i r i a:hello r", "1→15 one (started) | 6→18 hello"),
            ("… is given at the end of that turn", "u i h1 a:started r u i r!quota H1 i a:one r l6 i r i a:hello r", "1→15 one (started) | 6→18 hello"),
            // (the reading begins in the middle of a turn that hears a report: the one the engine begins for that takes no message of the owner's for its own)
            ("… read from the middle of the turn before", "H1 a:own r i r i u a:reported r i r i a:hello r", "-→5 own | -→11 reported | 7→14 hello"),
            ("the engine is quicker than the line of the message", "i u a:one r i a:tw u t a:two r", "2→4 one | 7→10 two"),
            ("… and has begun for a report", "u i h1 a:started r H1 i u a:one r i r i a:hello r", "1→12 one (started) | 8→15 hello"),
            ("… behind a limit", "u i h1 a:started r H1 i r!limit i a:al l1 t a:all r", "1→14 all (started)"),
            ("… of a message from before what is read", "i l77 a:half r!limit u i a:other r i l77 a:all r", "-→12 all | 5→8 other"),
            ("… by its number, whoever has spoken meanwhile", "u i a:half r!limit u i a:other r l1 i a:all r", "1→12 all | 5→8 other"),
            ("… cut off once more", "u i a:half r!limit l1 i a:more r!limit u i a:other r i a:al l5 t a:all r", "1→18 all | 9→12 other"),
            ("a limit in the middle", "u i h1 a:started r H1 i r!limit l1 i a:all r", "1→12 all (started)"),
            ("given again after a restart", "u i a:half s i u i a:whole r", "1 | 6→9 whole"),
            ("the memory is written before a compaction", "u i h1 a:started r m i a:two_notes r H1 i a:all r", "1→13 all (started) | 6→9 two_notes aside"),
            ("nothing said at all", "u i r", "1"),
            // (an empty turn that is no report's is the message's own: `/compact`, a word a hook has stopped)
            ("… and the next message", "u i r u i a:next r", "1 | 4→7 next"),
            ("… behind a report, whose empty turn comes first", "u i h1 a:started r H1 i a:one r u i r i r u i a:next r", "1→14 one (started) | 10 | 15→18 next"),
            ("… but done", "u i t r", "1→4 "),
        ] { assert_eq!(show(&read("claude", None, journal)), want, "{what}"); }
        assert_eq!(show(&read("claude", Some(77), "a:the_rest r H1 i a:and_more r")), "77→6 and_more (the_rest)", "read from the middle of a turn");
        assert_eq!(["u i h1 a:x r", "u i c1 a:x r", "u i f1 C1 a:x r"].map(|j| { let r = read("claude", None, j); (r.words[0].helped, r.soon()) }), [(true, false), (false, false), (false, false)]);
        assert_eq!([read("claude", None, "u i a:half s i u i a:whole r").lost, read("claude", None, "u i u a:one r s").lost, read("claude", None, "u i u a:one r i a:half s").lost, read("claude", None, "u i a:one r s").lost], [vec![1], vec![3], vec![3], vec![]]);
        assert_eq!([read("claude", None, "u i a:x").owes(1), read("claude", None, "u i u").owes(3), read("claude", None, "u i u a:x r").owes(3), read("claude", None, "u i a:x r").owes(1)], [true, true, false, false]);
    }
    /// Other engines begin nothing by themselves: an `init` is their start alone, what comes behind the end of Codex is a helper's, and Codex gives its last message in the `result`.
    #[test]
    fn an_engine_that_does_not_go_on_by_itself() {
        assert_eq!(show(&read("codex", None, "s i u a:a_helpers t rmine a:late t")), "3→6 mine");
        assert_eq!(show(&read("omp", None, "s i u a:look t a:yes rlook_yes u a:more r u r")), "3→7 yes | 8→10 more | 11→12 ");
    }
    /// The workers of a bot: whom he has given work to in a word, and whose event another word was begun by.
    #[test]
    fn the_workers_of_a_bot_are_known_by_the_calls_that_name_them() {
        let use_of = |id: &str, name: &str, input: Value| json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] });
        let back = |id: &str, content: Value| json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": content }] });
        let mut r = Reader::new("claude", None);
        for (i, e) in [json!({ "kind": "user", "content": "x", "qid": "in:1" }), json!({ "kind": "init" }), use_of("a", "mcp__bot__start_worker", json!({ "title": "tests" })), back("a", json!([{ "type": "text", "text": "{\"engine\": \"claude\", \"worker\": \"5e560001-0000\"}" }])),
            use_of("b", "mcp__bot__list_workers", json!({})), back("b", json!("{\"workers\":[{\"worker\":\"another\"}]}")), use_of("c", "Bash", json!({ "command": "/opt/cloudos-agentd bot message_worker --worker 5e560002 --text go" })), back("c", json!("{\"worker\":\"5e560002-0000\",\"status\":\"working\"}")),
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "given" }] }), json!({ "kind": "result", "text": "" }), json!({ "kind": "user", "content": "x", "bot_event": { "type": "worker_done", "worker": "5e560001-0000" } }), json!({ "kind": "init" }), json!({ "kind": "assistant", "content": [{ "type": "text", "text": "done" }] }), json!({ "kind": "result", "text": "" }),
            json!({ "kind": "user", "content": "x", "bot_event": { "type": "wait_over" } }), json!({ "kind": "init" }), use_of("d", "mcp__bot__start_worker", json!({})), back("d", json!("{\"worker\":\"5e560003-0000\"}")), json!({ "kind": "exit" })].into_iter().enumerate() { let mut e = e; e["seq"] = json!(i as i64 + 1); r.push(e); }
        let m = r.matter(&[1], false); assert_eq!((m.mine, m.out, m.gave.len(), m.waits), (vec![true, true, false], vec!["5e560002-0000".to_string()], 2, false), "nobody has set a wait in it");
        assert_eq!(r.words.iter().map(|w| (w.event.as_deref(), w.gave.iter().map(String::as_str).collect::<Vec<_>>(), w.text())).collect::<Vec<_>>(), [(None, vec!["5e560001-0000", "5e560002-0000"], "given"), (Some("5e560001-0000"), vec![], "done"), (Some(""), vec!["5e560003-0000"], "")]);
    }
    /// Any journal at all — it is the workspace's word —: the reader never falls over one, and says something of each word. `JOURNALS` — how many (20 000).
    #[test]
    fn whatever_a_journal_says_it_is_read() {
        assert_eq!(show(&read("claude", None, "l77 r l77 r u i a:yes r")), "5→8 yes");
        for seed in 1..=std::env::var("JOURNALS").ok().and_then(|n| n.parse().ok()).unwrap_or(20_000u64) {
            let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut die = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
            let engine = ["claude", "codex", "omp"][die(3) as usize];
            let from = (die(4) == 0).then_some(3);
            let words: Vec<String> = (0..3 + die(14)).map(|_| match die(16) { 0 | 1 => "u".into(), 2 => format!("l{}", 1 + die(12)), 3 | 4 => "i".into(), 5 | 6 => "a:x".into(), 7 => "r".into(), 8 => "ryes".into(), 9 => "r!no".into(), 10 => "rs".into(), 11 => format!("h{}", die(3)), 12 => format!("H{}", die(3)), 13 => format!("k{}", die(3)), 14 => format!("c{}", die(3)), _ => ["s", "x", "m", "t"][die(4) as usize].into() }).collect();
            let all = words.join(" ");
            let run = std::panic::catch_unwind(|| { let mut r = read(engine, from, &all); let _ = (show(&r), r.owes(1), r.of(1), r.soon(), r.works()); r.alone(); r.gone(); show(&r) });
            assert!(run.is_ok(), "{engine} {from:?}: {all}");
        }
    }
    /// What the record says of the agent: helpers at work are his work, a command left running is not, nor is anything without a process.
    #[test]
    fn a_record_says_whether_he_is_at_work() {
        let r = |status: &str, tasks: Value, alive: bool| json!({ "status": status, "tasks": tasks, "alive": alive });
        let (agent, bash) = (json!([{ "task_type": "local_agent" }]), json!([{ "task_type": "local_bash" }]));
        assert_eq!([busy(&r("working", json!([]), true)), busy(&r("idle", agent.clone(), true)), busy(&r("idle", bash, true)), busy(&r("exited", agent, false)), busy(&json!({ "status": "idle", "pending": 1 }))], [true, true, false, false, true]);
    }
}
