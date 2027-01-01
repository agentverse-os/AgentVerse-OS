//! The run of a workflow: rows and one loop that looks at them. Nothing of a run lives in memory alone, so a restart is nothing special:
//! the next pass finds the rows as they stand and goes on. One writer at a time for a run (`advance`); the owner's words are written by the
//! routes (`answer`, `take`, `stop`), each in one transaction that first looks whether the step still stands as he saw it.
use crate::flowchat::{self, End, Look, Off, On, Taken};
use crate::flows::{self, Flow, Row, Run};
use crate::flowtext::{self, Anew, Came, Try};
use crate::steprun::{self, Verdict};
use crate::App;
use anyhow::{anyhow, Result};
use cloudos_shared::flow::{self, At, Do, Exit, Graph, Kind, Last, Text, Walk};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// A step that is a bot.
#[path = "flowbot.rs"]
pub mod flowbot;

/// Pauses before the tries of a step that fell for no fault of its task: three after the first.
const TRY_AFTER_MIN: [i64; 3] = [5, 15, 30];
/// The work of one try, without the waits for the owner.
const STEP_SECS: i64 = 2 * 3600;
/// A command the agent left running holds its answer this long.
const LEFT_SECS: i64 = 300;
/// A chat that met a limit is left to the core's account pool this long before its step is judged (routines.rs: nine looks); a step that stands at a limit since keeps
/// its turn this long, for the pool may still bring the chat back.
const POOL_SECS: i64 = 90;
const POOL_LATE_SECS: i64 = 300;
/// When a limit is over, the adapter sends what it has held at the next tick of its clock (15 s): the step is looked at so long after it.
const GOES_SECS: i64 = 30;
/// A task the agent left at work is over: so long the engine is given to begin its turn for that. It does within a moment, or not at all.
const SOON_SECS: i64 = 90;
/// An engine may take its time to start; one that has not come up by then hangs, and the adapter waits for its first word for ever.
const START_SECS: i64 = 600;
/// So many looks in a row without an answer (`count`), and the workspace is said not to answer.
const AWAY_LOOKS: u32 = 6;
/// A pause without a term is looked at this often.
const PAUSE_SECS: i64 = 60;
/// The runs kept of a workflow, and those of the last two days besides: the money of a day is counted over them.
const RUNS_KEEP: i64 = 100;
const RUNS_DAYS: i64 = 2;
/// So much work at most lies between two looks: a service that stood still for a day has not seen a day's work.
const LOOK_SECS: i64 = 60;
/// A look at everything, when nothing asks for one sooner.
const EVERY: std::time::Duration = std::time::Duration::from_secs(10);
/// A notice no device took is tried again after so long.
const TELL_AGAIN_SECS: i64 = 600;
/// The chats of the steps are kept so long, and no more than so many in a workspace: nobody sees them in a list, but every frame of the workspace carries their records to every open page, and a bot asks for the newest hundred.
const CHATS_DAYS: i64 = 30;
const CHATS_KEEP: i64 = 50;

#[derive(Default)]
pub struct State {
    /// something of a run has changed: the loop looks now, not in ten seconds
    wake: tokio::sync::Notify,
    /// what is at work now, by name; true — it was asked for once more meanwhile (`once`)
    busy: Mutex<HashMap<String, bool>>,
    seen: Mutex<HashMap<String, Seen>>,
    /// the notices no device took: when each is tried again
    later: Mutex<HashMap<String, i64>>,
    /// the moment of the last look
    clock: std::sync::atomic::AtomicI64,
    /// what the core told of the workspaces (flows.rs `around`)
    pub around: Mutex<HashMap<String, flows::Around>>,
    /// the words of bots that were said and are not believed yet (chatword.rs); the messages whose end does not read, and since when the workspace refuses it (flowbot.rs)
    still: crate::chatword::Stills,
    unread: Mutex<HashMap<i64, Option<i64>>>,
}
/// What is remembered of a try between two looks. A restart begins it anew: that costs some seconds, nothing else.
#[derive(Default)]
struct Seen { looked: Option<i64>, /// … and the work by then
    worked: i64, misses: (u32, i64), quiet: (u32, i64), limit: Option<(u64, i64)>, left: Option<i64>, soon: Option<i64>, starts: Option<i64>, unsure: bool, asked: Option<bool>, calm: i64, still: Option<(u64, i64)>, /// … of a bot's step: the workers he has given its work to, how far his chat was read for that, since when they are back and he has said nothing yet (flowbot.rs `whole`)
    hands: Vec<String>, read_at: i64, home: Option<i64> }
impl Seen { /// The work since the last look, if the step has worked since.
    fn since(&self, now: i64) -> i64 { self.looked.map_or(0, |t| (now - t).clamp(0, LOOK_SECS)) } }
/// One more look that brought nothing, and how many there were by now. They count when they lie ten seconds apart: a loop that other chats wake looks every second, and six seconds are no minute.
fn count(n: &mut (u32, i64), now: i64) -> u32 { if n.0 == 0 || now - n.1 >= 10 { *n = (n.0 + 1, now); } n.0 }
fn seen<T>(app: &App, k: &str, f: impl FnOnce(&mut Seen) -> T) -> T { f(app.runs.flows.seen.lock().unwrap_or_else(|p| p.into_inner()).entry(k.to_string()).or_default()) }
fn key_of(flow: &str, n: i64, r: &Row) -> String { format!("{flow}/{n}/{}/{}", r.step, r.attempt) }
fn key(h: &Held, r: &Row) -> String { key_of(&h.f.id, h.run.n, r) }
/// The work of a try up to `now`, for whoever shows it: what its row says, and while it works what a look would add at this moment (`drive`). The pages count on from there, and so two of them show one clock. Nothing is added while the
/// workspace is away — by the hub's word, or since a look that brought nothing —: nobody knows then whether the agent works. Nothing is written for it, and nobody asked. (`r` was read before: a look that has come since is remembered.)
pub fn worked(app: &App, ws: &str, flow: &str, n: i64, r: &Row, now: i64) -> i64 {
    if r.state != "working" || r.stage < 2 { return r.worked_s }
    let stands = flowchat::stands(app, ws);
    let all = app.runs.flows.seen.lock().unwrap_or_else(|p| p.into_inner());
    let Some(s) = all.get(&key_of(flow, n, r)) else { return r.worked_s };
    s.worked.max(r.worked_s) + if stands || s.misses.0 > 0 && s.looked.is_some_and(|t| s.misses.1 >= t) { 0 } else { s.since(now) }
}

// ---- one change of a run ----

/// A run while one change of it is made: all of it as the store has it, under the store's lock.
pub struct Open<'a> { c: &'a Connection, pub f: Flow, pub run: Run, pub g: Graph, pub rows: Vec<Row>, now: i64, changed: bool }

/// The newest try of step `i`, in whatever round it was.
fn newest<'a>(g: &Graph, rows: &'a [Row], i: usize) -> Option<&'a Row> { rows.iter().rfind(|r| r.step == g.steps[i].id) }
/// The rounds a step's row was in, of every circle it runs in, the biggest first (`Row::lap`).
fn laps(lap: &str) -> Vec<u32> { lap.split('.').filter_map(|n| n.parse().ok()).collect() }
/// The round every circle of a run is in now: that of its first step's newest try — 1, when that one was in another round of a circle around it.
fn rounds_of(g: &Graph, rows: &[Row]) -> Vec<u32> {
    let mut now = vec![1; g.circles.len()];
    for k in 0..g.circles.len() {
        let to = g.circles[k].to;
        let Some(lap) = newest(g, rows, to).map(|r| laps(&r.lap)) else { continue };
        let rings: Vec<usize> = g.rings(to).collect();
        let at = rings.iter().position(|x| *x == k).unwrap_or(0);
        if lap.len() == rings.len() && (0..at).all(|x| now[rings[x]] == lap[x]) { now[k] = lap[at]; }
    }
    now
}
/// The rounds step `i` is in now, as its next try has them.
fn lap_of(g: &Graph, now: &[u32], i: usize) -> String { g.rings(i).map(|k| now[k].to_string()).collect::<Vec<_>>().join(".") }
/// Where the steps stand, as the rules see them (flow.rs): by the newest try of each, if that was in the round it is in now.
fn walk_of(g: &Graph, rows: &[Row]) -> Walk {
    let round = rounds_of(g, rows);
    let now: Vec<Option<&Row>> = (0..g.steps.len()).map(|i| newest(g, rows, i).filter(|r| r.lap == lap_of(g, &round, i))).collect();
    let at = now.iter().zip(&g.steps).map(|(r, s)| match r.map(|r| (r.state.as_str(), r.exit.as_str())) {
        None | Some(("returned", _)) => At::No,
        Some(("done", e)) if matches!(s.kind, Kind::Condition { .. }) => At::Done(Exit::of(e).unwrap_or(Exit::Any)),
        Some(("done", _)) => At::Done(Exit::Any),
        Some(("skipped", _)) => At::Skipped,
        Some(("failed" | "stopped", _)) => At::Held,
        _ => At::Going,
    }).collect();
    let mut w = Walk { at, round, ..Walk::new(g) };
    w.out = g.circles.iter().map(|c| now[c.from].is_some_and(|r| (r.state.as_str(), r.why.as_str()) == ("done", ROUNDS) && (c.exit == Exit::Any || r.exit == c.exit.word()))).collect();
    w.given = (0..g.steps.len()).map(|i| now[i].is_some_and(|r| reason(r) == LED) || w.came_back(g, i)).collect();
    w
}
/// Whether a try is one of the round its step is in now: what stands in an older one is a record, and takes no answers.
fn is_now(g: &Graph, rows: &[Row], r: &Row) -> bool { g.at(&r.step).is_some_and(|i| r.lap == lap_of(g, &rounds_of(g, rows), i)) }
/// The tries that wrote these texts, each once, in the order of the scheme.
fn tries_of(g: &Graph, rows: &[Row], texts: Vec<Text>) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = Vec::new();
    for t in texts { let more = match t { Text::Of(w) => newest(g, rows, w).map(|r| vec![(r.step.clone(), r.attempt)]).unwrap_or_default(), Text::Given(w) => newest(g, rows, w).map(given_to).unwrap_or_default() }; for x in more { if !out.contains(&x) { out.push(x); } } }
    // (one step may come by two ways, once with its word of the round before, which an arrow back has brought to a step that passes it on: its last word is the one that counts)
    let last = |x: &(String, i64)| !out.iter().any(|y| y.0 == x.0 && y.1 > x.1);
    let mut out: Vec<(String, i64)> = out.iter().filter(|x| last(x)).cloned().collect();
    out.sort_by_key(|(s, a)| (g.at(s), *a));
    out
}
/// What a try was given, by step and try.
fn given_to(r: &Row) -> Vec<(String, i64)> { serde_json::from_str(&r.input).unwrap_or_default() }
/// The tries whose answers come into step `i` as the steps stand now. To the first step of a circle that is past its first round they were brought when the round began.
pub fn input_of(g: &Graph, rows: &[Row], i: usize) -> Vec<(String, i64)> {
    let w = walk_of(g, rows);
    if w.came_back(g, i) { let lap = lap_of(g, &w.round, i); return rows.iter().find(|r| r.step == g.steps[i].id && r.lap == lap).map(given_to).unwrap_or_default() }
    tries_of(g, rows, flow::writers(g, &w, i))
}
/// The state of a run and the step that decides it. (What became of a step in an older round decides nothing any more.)
pub fn state_of(g: &Graph, rows: &[Row]) -> (flow::State, Option<usize>) {
    let round = rounds_of(g, rows);
    let stands: Vec<flow::Stand> = (0..g.steps.len()).filter_map(|i| { let r = newest(g, rows, i).filter(|r| r.lap == lap_of(g, &round, i))?; Some((i, flows::state_of(&r.state)?, r.since, r.next_at)) }).collect();
    flow::run_state(g, &stands)
}
/// Why a step stands, or is done: the rounds of the circle it closes are used up (and the run goes on); the way of a condition that was taken for that, not by an answer.
pub const ROUNDS: &str = "rounds";
pub const LED: &str = "led";
/// A bot has answered that he has nothing to add: his answer is empty, and whoever comes next is told so.
pub const QUIET: &str = "quiet";
/// How a step came to its answer: what the question about the rounds has covered, too.
pub fn reason(r: &Row) -> &str { if r.why == ROUNDS { &r.was } else { &r.why } }
/// The row of the step that closes a circle, when the rounds of that are used up.
fn used_up(r: &Row) -> Row { Row { was: reason(r).into(), why: ROUNDS.into(), ..r.clone() } }
/// Where circle `k` stands in a run: its round, the most there may be; whether it waits there for the owner, whether it is over; what one more press adds. (`first` in the copy of the run: the number the scheme has, before any press.)
pub struct Ring { pub round: u32, pub max: u32, pub waits: bool, pub over: bool, pub add: u32, pub used: Option<flow::Used> }
pub fn ring(run: &Run, g: &Graph, rows: &[Row], k: usize) -> Ring {
    let (w, c) = (walk_of(g, rows), &g.circles[k]);
    let from = newest(g, rows, c.from).filter(|r| is_now(g, rows, r));
    let first = serde_json::from_str::<Value>(&run.graph).ok().and_then(|v| flows::arrow_in(&v, g, k)?.get("first")?.as_u64()).map_or(c.max, |n| n as u32);
    Ring { round: w.round[k], max: c.max, waits: from.is_some_and(|r| (r.state.as_str(), r.why.as_str()) == ("waiting", ROUNDS) && (c.exit == Exit::Any || r.exit == c.exit.word())), over: flow::over(g, &w, k), add: first, used: flow::used_up(g, &w, k, begun(g, rows), backs(g, rows), run.more_steps.max(0) as usize) }
}
/// What was used up of a circle, for the owner's words: so many rounds of so many, or so many steps of the whole run.
pub fn used(r: &Ring) -> flowtext::Rounds { match r.used { Some(flow::Used::Steps(n)) => flowtext::Rounds::Steps(n), _ => flowtext::Rounds::Of(r.round, r.max) } }
/// The circle whose rounds are used up at the try `r` of the step that closes it.
pub fn closes(g: &Graph, r: &Row) -> Option<usize> { let i = g.at(&r.step)?; g.circles.iter().position(|c| c.from == i && (c.exit == Exit::Any || r.exit == c.exit.word())) }
/// The steps of agents and of bots a run has begun, each once a round; the ways back it has taken.
fn begun(g: &Graph, rows: &[Row]) -> usize { rows.iter().filter(|r| r.state != "skipped" && g.at(&r.step).is_some_and(|i| g.steps[i].kind.speaks())).map(|r| (&r.step, &r.lap)).collect::<HashSet<_>>().len() }
fn backs(g: &Graph, rows: &[Row]) -> usize { rows.iter().filter(|r| g.at(&r.step).is_some_and(|i| g.rings(i).zip(laps(&r.lap)).any(|(k, n)| n > 1 && g.circles[k].to == i))).map(|r| (&r.step, &r.lap)).collect::<HashSet<_>>().len() }
/// Which try of its round it is: the owner counts them so, and the last line of its message does.
pub fn try_of(rows: &[Row], r: &Row) -> i64 { if r.lap.is_empty() { r.attempt } else { rows.iter().filter(|x| x.step == r.step && x.lap == r.lap && x.attempt <= r.attempt).count() as i64 } }

impl Open<'_> {
    pub fn cur(&self, step: &str) -> Option<&Row> { self.rows.iter().rfind(|r| r.step == step) }
    /// The newest try of the step, when it still stands as `was` says.
    fn same(&self, was: &Row) -> Option<Row> { self.cur(&was.step).filter(|r| (r.attempt, &r.state, r.since) == (was.attempt, &was.state, was.since)).cloned() }
    /// The row `was` becomes `to` — with a new state or a new reason also a new moment, and nothing told of it yet. False: it stood so no more.
    fn go(&mut self, was: &Row, mut to: Row, answer: Option<&str>) -> Result<bool> {
        let moves = to.state != was.state || to.why != was.why;
        if moves { to.since = self.now.max(was.since + 1); to.told_at = None; to.error = to.error.chars().take(500).collect(); }
        if let Some(a) = answer { to.cut = a.chars().count().saturating_sub(flows::ANSWER_MAX) as i64; }
        let answer: Option<String> = answer.map(|a| a.chars().take(flows::ANSWER_MAX).collect());
        let n = self.c.execute("UPDATE flow_steps SET state = ?5, why = ?6, error = ?7, since = ?8, next_at = ?9, told_at = ?10, chat = ?11, stage = ?12, anchor = ?13, worked_s = ?14, cost_usd = ?15, base_usd = ?16, approx = ?17, unpriced = ?18, exit = ?19, input = ?20, cut = ?21, ask = ?25, was = ?26, answer = COALESCE(?22, answer)
            WHERE flow = ?1 AND run = ?2 AND step = ?3 AND attempt = ?4 AND state = ?23 AND since = ?24",
            params![self.f.id, self.run.n, was.step, was.attempt, to.state, to.why, to.error, to.since, to.next_at, to.told_at, to.chat, to.stage, to.anchor, to.worked_s, to.cost_usd, to.base_usd, to.approx, to.unpriced, to.exit, to.input, to.cut, answer, was.state, was.since, to.ask, to.was])?;
        if n == 0 { return Ok(false) }
        self.changed |= moves;
        if let Some(r) = self.rows.iter_mut().find(|r| r.step == was.step && r.attempt == was.attempt) { *r = to; }
        Ok(true)
    }
    /// The next try of step `i`, in the round it is in now.
    fn add(&mut self, i: usize, state: &str, set: impl FnOnce(&mut Row)) -> Result<()> { let lap = lap_of(&self.g, &rounds_of(&self.g, &self.rows), i); self.add_in(i, lap, state, set) }
    fn add_in(&mut self, i: usize, lap: String, state: &str, set: impl FnOnce(&mut Row)) -> Result<()> {
        let id = self.g.steps[i].id.clone();
        let (last, since) = self.cur(&id).map(|r| (r.attempt, r.since + 1)).unwrap_or((0, 0));
        let mut r = Row { step: id, attempt: last + 1, state: state.into(), since: self.now.max(since), begun_at: self.now, input: "[]".into(), round: laps(&lap).pop().unwrap_or(1) as i64, lap, ..Default::default() };
        set(&mut r);
        self.c.execute("INSERT INTO flow_steps (flow, run, step, attempt, state, why, since, begun_at, tries, chat, anchor, exit, input, remark, round, lap) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            params![self.f.id, self.run.n, r.step, r.attempt, r.state, r.why, r.since, r.begun_at, r.tries, r.chat, r.anchor, r.exit, r.input, r.remark, r.round, r.lap])?;
        self.changed = true;
        self.rows.push(r);
        Ok(())
    }
    /// What follows from where the steps stand: an agent or a send is put in line, a question asked, a condition decided, what no way leads
    /// to is skipped, a circle goes back to its first step — until nothing follows. Then the run is over, unless a step of it goes on or stands failed.
    fn settle(&mut self) -> Result<()> {
        loop {
            let todo = flow::next(&self.g, &walk_of(&self.g, &self.rows));
            if todo.is_empty() { break }
            for d in todo {
                match d {
                    Do::Skip(i) => self.add(i, "skipped", |_| ())?,
                    Do::Begin(i) => { let lap = lap_of(&self.g, &rounds_of(&self.g, &self.rows), i); let input = input_of(&self.g, &self.rows, i); self.begin(i, lap, input, false)? }
                    Do::Back(k) => if self.back(k)? { return Ok(()) },
                }
            }
        }
        if !walk_of(&self.g, &self.rows).at.iter().any(|a| matches!(a, At::Going | At::Held)) { self.c.execute("UPDATE flow_runs SET state = 'done', ended_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![self.f.id, self.run.n, self.now])?; }
        Ok(())
    }
    /// What the start `i` has brought with it: the steps behind it get it.
    fn brings(&self, i: usize, text: &str) -> Result<()> { if !text.is_empty() { self.c.execute("UPDATE flow_steps SET answer = ?4 WHERE flow = ?1 AND run = ?2 AND step = ?3", params![self.f.id, self.run.n, self.g.steps[i].id, text])?; } Ok(()) }
    /// Step `i` begins, in the round `lap`: `input` — whose answers came to it; `back` — by an arrow back. (What came along the others to a step that is put in line is looked for when its turn comes.)
    fn begin(&mut self, i: usize, lap: String, input: Vec<(String, i64)>, back: bool) -> Result<()> {
        let ids = json!(input).to_string();
        match self.g.steps[i].kind.clone() {
            Kind::Ask { .. } => self.add_in(i, lap, "waiting", |r| { r.why = "ask".into(); r.input = ids; }),
            Kind::Condition { by, words, has, .. } if by == "words" => {
                let (start, what) = (&self.g.steps[self.g.start()].id, serde_json::from_str::<Value>(&self.run.what).unwrap_or_default());
                let texts = input.iter().map(|(s, a)| flows::answer_of(self.c, &self.f.id, self.run.n, s, *a).map(|t| if s == start { crate::flowstart::bare(&what, &t) } else { t })).collect::<Result<Vec<_>>>()?;
                let way = flow::way_of_words(&words, has, &texts.iter().map(String::as_str).collect::<Vec<_>>());
                self.add_in(i, lap, "done", |r| { r.exit = way.word().into(); r.input = ids; })
            }
            // the agent before it was asked at the end of its task: its row keeps what it said (`exit`)
            Kind::Condition { .. } => {
                let a = self.g.asked_by(i).and_then(|a| self.cur(&self.g.steps[a].id)).cloned().unwrap_or_default();
                let clear = matches!(a.exit.as_str(), "yes" | "no");
                self.add_in(i, lap, if clear { "done" } else { "waiting" }, |r| { if clear { r.exit = a.exit } else { r.why = "unclear".into(); } r.chat = a.chat; r.anchor = a.anchor; r.input = ids; })
            }
            // (in the next round of its circle an agent goes on in the chat it has: `words`)
            _ => { let had = self.rows.iter().rfind(|r| r.step == self.g.steps[i].id && !r.chat.is_empty()).map(|r| (r.chat.clone(), r.anchor)).unwrap_or_default(); self.add_in(i, lap, "queued", |r| { if back { r.input = ids; } (r.chat, r.anchor) = had; }) }
        }
    }
    /// The last step of circle `k` is done: the first one begins its next round — unless the rounds are used up, and what the scheme says is done: the owner is asked at that step, the run goes on, or it is stopped (true: it is over).
    fn back(&mut self, k: usize) -> Result<bool> {
        let (w, c) = (walk_of(&self.g, &self.rows), self.g.circles[k].clone());
        let at = ring(&self.run, &self.g, &self.rows, k);
        if at.used.is_none() {
            // (what is left of a text of its own is not sent to it again; the circles inside begin their count anew)
            let mut input = tries_of(&self.g, &self.rows, flow::brought(&self.g, &w, k));
            input.retain(|(s, _)| *s != self.g.steps[c.to].id);
            let mut now = w.round;
            now[k] += 1;
            for m in k + 1..now.len() { if self.g.circles[k].body[self.g.circles[m].to] { now[m] = 1; } }
            let lap = lap_of(&self.g, &now, c.to);
            self.begin(c.to, lap, input, true)?;
            return Ok(false)
        }
        let Some(r) = self.cur(&self.g.steps[c.from].id).cloned() else { return Ok(false) };
        match c.then.as_str() {
            "stop" => { close(self.c, &self.f, self.run.n, self.now, Some((ROUNDS, &self.g.steps[c.from])))?; return Ok(true) }
            "go" if self.g.way_out(k).is_some() => { self.leave(k)?; }
            _ => { let mut t = used_up(&r); t.state = "waiting".into(); self.go(&r, t, None)?; }
        }
        Ok(false)
    }
    /// The run goes on out of circle `k`, by the one way there is: the other end of the condition that has it. False — the step that closes the circle stands so no more.
    fn leave(&mut self, k: usize) -> Result<bool> {
        let Some(way) = self.g.way_out(k) else { return Ok(false) };
        let (w, c) = (walk_of(&self.g, &self.rows), self.g.circles[k].clone());
        // (what the condition had in this round it passes on; one that was not reached has what came to the end of it)
        let input = |o: &Self, i: usize| match newest(&o.g, &o.rows, i).filter(|r| is_now(&o.g, &o.rows, r) && r.state != "skipped") { Some(r) => r.input.clone(), None => json!(tries_of(&o.g, &o.rows, flow::brought(&o.g, &w, k))).to_string() };
        let had = if let flow::Way::Exit(i, _) = way { input(self, i) } else { String::new() };
        let Some(r) = self.cur(&self.g.steps[c.from].id).cloned() else { return Ok(false) };
        let mut t = used_up(&r); t.state = "done".into();
        if !self.go(&r, t, None)? { return Ok(false) }
        if let flow::Way::Exit(i, e) = way { self.add(i, "done", |r| { (r.why, r.exit, r.input) = (LED.into(), e.word().into(), had); })?; }
        Ok(true)
    }
    /// "N more": circle `k` may go on for as many rounds more as the scheme gives it, and the run may take as many steps as that
    /// needs.
    fn more_rounds(&mut self, k: usize) -> Result<()> {
        let (at, works) = (ring(&self.run, &self.g, &self.rows, k), flow::works(&self.g, k));
        let max = at.max.max(at.round + at.add);
        let mut v: Value = serde_json::from_str(&self.run.graph)?;
        flows::raise(&mut v, &self.g, k, max);
        self.g = flows::graph_of(&v).map_err(|e| anyhow!("{e}"))?;
        self.run.graph = v.to_string();
        let need = (begun(&self.g, &self.rows) + works * at.add as usize + self.g.steps.iter().filter(|s| s.kind.speaks()).count()).max(backs(&self.g, &self.rows) + at.add as usize + 1).saturating_sub(flow::RUN_STEPS_MAX);
        self.run.more_steps = self.run.more_steps.max(need as i64);
        self.c.execute("UPDATE flow_runs SET graph = ?3, more_steps = ?4 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![self.f.id, self.run.n, self.run.graph, self.run.more_steps])?;
        Ok(())
    }
    /// Why the run may not spend on now: what it and the workflow's day (the tries begun since `day`) have spent against the limits as they are.
    fn money(&self, day: i64) -> Result<Option<flow::Money>> { spent(self.c, &self.f, &self.run, &self.rows, day) }
    /// The process of the chat is to be stopped: written with the change, done by `stops`.
    fn owe(&self, chat: &str) -> Result<()> { if !chat.is_empty() { self.c.execute("UPDATE flow_chats SET stop = 1 WHERE workspace = ?1 AND chat = ?2", params![self.f.workspace, chat])?; } Ok(()) }
    /// The chat is there no more: its id goes from every row of the run, and with it what needs a chat — "Open the chat", the question asked once more in it.
    fn forget(&mut self, chat: &str) -> Result<()> {
        self.c.execute("UPDATE flow_steps SET chat = '' WHERE flow = ?1 AND run = ?2 AND chat = ?3", params![self.f.id, self.run.n, chat])?;
        for r in self.rows.iter_mut().filter(|r| r.chat == chat) { r.chat.clear(); }
        Ok(())
    }
    /// The run's copy of the scheme takes over the settings of one step; its arrows stay.
    fn take_over(&mut self, step: &Value) -> Result<()> {
        let mut g: Value = serde_json::from_str(&self.run.graph)?;
        flows::put_step(&mut g, step);
        self.g = flows::graph_of(&g).map_err(|e| anyhow!("{e}"))?;
        self.run.graph = g.to_string();
        self.c.execute("UPDATE flow_runs SET graph = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![self.f.id, self.run.n, self.run.graph])?;
        Ok(())
    }
}

fn spent(c: &Connection, f: &Flow, run: &Run, rows: &[Row], day: i64) -> Result<Option<flow::Money>> {
    let today: f64 = c.query_row("SELECT COALESCE(SUM(cost_usd), 0) FROM flow_steps WHERE flow = ?1 AND begun_at >= ?2", params![f.id, day], |r| r.get(0))?;
    Ok(flow::money(rows.iter().map(|r| r.cost_usd).sum(), today, f.limit_run_usd, f.limit_day_usd, run.more_usd))
}

/// One change of an open run: read, changed by `f`, settled and written in one transaction. None — no such run, or it is over. The apps are
/// told and the loop is woken after it.
pub fn change<T>(app: &App, flow: &str, n: i64, now: i64, f: impl FnOnce(&mut Open) -> Result<T>) -> Result<Option<T>> {
    let out = app.store.tx(|c| {
        let (Some(fl), Some(run)) = (flows::flow_of(c, flow)?, flows::run_of(c, flow, n)?.filter(|r| r.state == "open")) else { return Ok(None) };
        let g = flows::read_graph(&run.graph).map_err(|e| anyhow!("the scheme of the run does not read: {e}"))?;
        let mut o = Open { c, rows: flows::rows_of(c, flow, n)?, f: fl, run, g, now, changed: false };
        let out = f(&mut o)?;
        if o.changed { o.settle()?; }
        Ok(Some((out, o.changed.then_some(o.f.rev))))
    })?;
    let Some((out, moved)) = out else { return Ok(None) };
    if let Some(rev) = moved { told(app, flow, rev, Some(n)); }
    Ok(Some(out))
}
fn told(app: &App, flow: &str, rev: i64, run: Option<i64>) { app.hub.flow_changed(flow, rev, run); app.runs.flows.wake.notify_one(); }

// ---- a pass ----

/// A run as a pass reads it.
pub struct Held { pub f: Flow, pub run: Run, pub g: Graph, pub rows: Vec<Row> }
pub fn load(app: &App, flow: &str, n: i64) -> Option<Held> { load_as(app, flow, n, "open") }
fn load_as(app: &App, flow: &str, n: i64, state: &str) -> Option<Held> {
    app.store.read(|c| {
        let (Some(f), Some(run)) = (flows::flow_of(c, flow)?, flows::run_of(c, flow, n)?.filter(|r| r.state == state)) else { return Ok(None) };
        let g = flows::read_graph(&run.graph).map_err(|e| anyhow!("{e}"))?;
        Ok(Some(Held { rows: flows::rows_of(c, flow, n)?, f, run, g }))
    }).ok().flatten()
}
impl Held {
    /// The newest try of every step the run has come to, in the order the steps run.
    pub fn current(&self) -> Vec<(usize, Row)> { self.g.order().into_iter().filter_map(|i| self.rows.iter().rfind(|r| r.step == self.g.steps[i].id).map(|r| (i, r.clone()))).collect() }
    /// Whether a try stands in the round its step is in now.
    pub fn is_now(&self, r: &Row) -> bool { is_now(&self.g, &self.rows, r) }
    /// The newest try of every step in every round it was in: what is told of a step is told of that round.
    fn lasts(&self) -> Vec<(usize, Row)> { self.g.order().into_iter().flat_map(|i| self.rows.iter().filter(|r| r.step == self.g.steps[i].id && !self.rows.iter().any(|x| x.step == r.step && x.lap == r.lap && x.attempt > r.attempt)).map(|r| (i, r.clone())).collect::<Vec<_>>()).collect() }
    /// The last line of a message of the try `r`.
    fn mark(&self, r: &Row) -> String { flowtext::mark(self.run.n, &r.step, &r.lap, try_of(&self.rows, r)) }
    /// The title of a step's chat: a request for a permission says by it whose it is.
    fn title(&self, i: usize) -> String { format!("{} · {}", self.f.name, flows::name_of(&self.g.steps[i])) }
    /// … in every language: a step without a name has the word of its kind for one.
    fn titles(&self, i: usize) -> Vec<String> { crate::i18n::Lang::ALL.iter().map(|l| crate::i18n::with(*l, || self.title(i))).collect() }
    fn is_condition(&self, r: &Row) -> bool { self.g.at(&r.step).is_some_and(|i| matches!(self.g.steps[i].kind, Kind::Condition { .. })) }
    /// Whether a step works in a chat, and whether it holds the turn of the agents of the run: one works at a time.
    fn in_chat(&self, i: usize) -> bool { matches!(self.g.steps[i].kind, Kind::Agent { .. } | Kind::Bot { .. } | Kind::Condition { .. }) }
    fn holds_turn(&self, i: usize, r: &Row, now: i64) -> bool {
        self.in_chat(i) && match (r.state.as_str(), r.why.as_str()) {
            ("working", _) | ("waiting", "permission" | "money" | "question") => true,
            // the workspace is away, and with it the chat may come back to work by itself
            ("paused", "workspace_stopped" | "workspace_away") => r.stage > 0,
            // … or the core's account pool brings it back
            ("paused", "limit") => now < r.since + POOL_LATE_SECS,
            _ => false,
        }
    }
    /// Whether another chat than the one of `r` has the turn.
    fn elsewhere(&self, r: &Row, now: i64) -> bool { self.current().iter().any(|(i, x)| x.chat != r.chat && self.holds_turn(*i, x, now)) }
}
/// What a pass needs from outside the store: read before it, for nothing may be asked under the store's lock.
struct Round { now: i64, day: i64, prices: Value }

/// Everything of run `n` that can go on at `now` (unix s), one step after another. Never twice at once for a run (`pass`).
pub async fn advance(app: &Arc<App>, flow: &str, n: i64, now: i64) {
    let rd = Round { now, day: crate::routines::day_start(crate::routines::owner_tz(app), chrono::DateTime::from_timestamp(now, 0).unwrap_or_default()), prices: crate::api::settings_value(app).get("prices").cloned().unwrap_or(json!({})) };
    let (mut looked, mut fresh): (HashSet<String>, Option<String>) = Default::default();
    // (the clock was set back: what is remembered of a later moment would hold an end up until it has caught up)
    if app.runs.flows.clock.swap(now, std::sync::atomic::Ordering::Relaxed) > now + 60 { app.runs.flows.seen.lock().unwrap_or_else(|p| p.into_inner()).clear(); }
    if let Some(h) = load(app, flow, n) { out_of_turn(app, &h, now).await; }
    for _ in 0..200 {
        let Some(h) = load(app, flow, n) else { return };
        let mut moved = false;
        for (i, r) in h.current() {
            let k = key(&h, &r);
            let due = matches!((r.state.as_str(), r.why.as_str()), ("working" | "paused", _) | ("waiting", "permission" | "money" | "question"));
            let bot = h.bot_at(i).is_some();
            // (one look at a step in a pass — unless it stands otherwise than at the look)
            if !due || !looked.insert(format!("{k}/{}", r.since)) { continue }
            moved |= match (r.state.as_str(), r.why.as_str()) {
                ("paused", why) if bot && why.starts_with("bot_") && r.stage == 2 => flowbot::drive(app, &h, i, &r, &rd).await,
                ("paused", why) if bot && (why.starts_with("bot_") || r.next_at.is_some()) => flowbot::waits(app, &h, i, &r, &rd).await,
                ("paused", _) => go_on(app, &h, i, &r, &rd).await,
                ("waiting", "money") => step(app, &h, &r, now, |o, cur| if o.money(rd.day)?.is_some() { Ok(false) } else { let mut t = cur.clone(); (t.state, t.why) = ("queued".into(), String::new()); o.go(&cur, t, None) }),
                _ if matches!(h.g.steps[i].kind, Kind::Send { .. }) => send(app, &h, i, &r, now).await,
                _ if bot => flowbot::drive(app, &h, i, &r, &rd).await,
                _ => drive(app, &h, i, &r, fresh.as_ref() == Some(&k), &rd).await,
            };
        }
        if moved { continue }
        match begin(app, &h, &rd).await { Some(k) => fresh = Some(k), None => return }
    }
}

/// A change of one try, made only if it still stands as `r`. An error of the store changes nothing: the next pass finds the same.
fn step(app: &App, h: &Held, r: &Row, now: i64, f: impl FnOnce(&mut Open, Row) -> Result<bool>) -> bool {
    change(app, &h.f.id, h.run.n, now, |o| match o.same(r) { Some(cur) => f(o, cur), None => Ok(false) }).unwrap_or_else(|e| { tracing::warn!("workflow {}, run {}: {e:#}", h.f.id, h.run.n); None }).unwrap_or(false)
}
/// The try becomes this: a state, its reason — a code of the format, the same one for an agent and for a condition —, somebody else's words (never our own: the pages say the code in four languages), and what `set` puts into its numbers.
#[allow(clippy::too_many_arguments)]
fn to(app: &App, h: &Held, r: &Row, now: i64, state: &str, why: &str, error: &str, set: impl FnOnce(&mut Row)) -> bool {
    step(app, h, r, now, |o, cur| { let mut t = cur.clone(); (t.state, t.why, t.error) = (state.into(), why.into(), error.into()); set(&mut t); o.go(&cur, t, None) })
}
/// The try's own numbers, its state as it was: no news for the apps.
fn keep(app: &App, h: &Held, r: &Row, now: i64, set: impl FnOnce(&mut Row)) { step(app, h, r, now, |o, cur| { let mut t = cur.clone(); set(&mut t); o.go(&cur, t, None) }); }
/// Its message is given, and the end of its turn was not seen: what that turn has cost nobody will say, if the try ends now.
fn in_turn(r: &Row) -> bool { !r.chat.is_empty() && r.stage == 2 && matches!((r.state.as_str(), r.why.as_str()), ("working", _) | ("waiting", "permission") | ("paused", "workspace_stopped" | "workspace_away")) }
/// What the chat of a try has cost besides it, as its other tries were counted: the tries of a chat, a condition's too, have one bill.
fn paid(rows: &[Row], r: &Row) -> f64 { rows.iter().filter(|x| x.chat == r.chat && (&x.step, x.attempt) != (&r.step, r.attempt)).map(|x| x.cost_usd).sum() }
/// A try that is given up while its process may live: the stop is owed.
fn give_up(app: &App, h: &Held, r: &Row, now: i64, state: &str, why: &str, error: &str) -> bool {
    step(app, h, r, now, |o, cur| { o.owe(&cur.chat)?; let mut t = cur.clone(); (t.state, t.why, t.error) = (state.into(), why.into(), error.into()); t.unpriced |= in_turn(&cur); o.go(&cur, t, None) })
}

/// The owner has taken the chat into his terminal: the step is his now. Nothing is stopped, and no stop is owed: it would close the terminal.
fn his(app: &App, h: &Held, r: &Row, now: i64, set: impl FnOnce(&mut Row)) -> bool {
    let set = |t: &mut Row| { set(t); t.unpriced |= in_turn(r); };
    if h.is_condition(r) { to(app, h, r, now, "waiting", "terminal", "", set) } else { to(app, h, r, now, "stopped", "owner", "", set) }
}

/// A step that cannot go on for a reason outside it: an agent stands with the reason and goes on by itself; a condition waits for the owner.
fn hold(app: &App, h: &Held, r: &Row, now: i64, why: &str, words: &str) -> bool {
    seen(app, &key(h, r), |s| s.looked = Some(now));
    if h.is_condition(r) { return give_up(app, h, r, now, "waiting", why, words) }
    if why == "workspace_gone" { return to(app, h, r, now, "failed", why, "", |t| t.unpriced |= in_turn(r)) }
    // (a refusal for the day's money says that nothing was given to the chat: the step has no turn to keep, whatever holds it next)
    to(app, h, r, now, "paused", why, words, |t| { t.next_at = None; if why == "spending" { t.stage = 0; } })
}
/// A workspace the hub does not know: it was deleted — or a list came short once. After six looks it is gone, and the step with it.
fn unknown(app: &App, h: &Held, r: &Row, now: i64) -> bool { seen(app, &key(h, r), |s| count(&mut s.misses, now) >= AWAY_LOOKS) && hold(app, h, r, now, "workspace_gone", "") }
/// What a request that did not go means for the step. A look that brought nothing six times in a row, and the workspace is said not to answer.
async fn trouble(app: &App, h: &Held, r: &Row, why: Off, now: i64) -> bool {
    let (ws, k, cond) = (&h.f.workspace, key(h, r), h.is_condition(r));
    if !app.hub.known(ws) { return unknown(app, h, r, now) }
    if why == Off::Stopped || !flowchat::up(app, ws).await { return hold(app, h, r, now, "workspace_stopped", "") }
    let missed = |unsure: bool| seen(app, &k, |s| { s.unsure |= unsure; count(&mut s.misses, now) >= AWAY_LOOKS });
    // (a condition says by itself only what this service knows: what somebody else has said of its question is told in his words)
    let refused = |words: &str| if cond { give_up(app, h, r, now, "waiting", "unclear", words) } else { give_up(app, h, r, now, "failed", if r.stage < 2 { "not_started" } else { "error" }, words) };
    let over = if cond { "waiting" } else { "failed" };
    match why {
        Off::Spent(words) => hold(app, h, r, now, "spending", &words),
        Off::Gone => step(app, h, r, now, |o, cur| {
            o.forget(&cur.chat)?;
            let mut t = cur.clone(); (t.state, t.why, t.error) = (over.into(), "lost".into(), String::new());
            t.unpriced |= in_turn(&cur); t.chat.clear(); o.go(&cur, t, None)
        }),
        // (its process went between the look and the message: the next look brings it back. Each of them starts an engine, so these are counted one by one)
        Off::Asleep => seen(app, &k, |s| { s.misses.0 += 1; s.misses.0 >= AWAY_LOOKS }) && give_up(app, h, r, now, over, "engine_down", ""),
        // (of a chat that has its task: it does not read now, and may at the next look)
        Off::No(words) => (r.stage < 2 || missed(false)) && refused(&words),
        // whether it was done is not known: the next look finds out
        Off::Away | Off::Stopped => missed(true) && hold(app, h, r, now, "workspace_away", ""),
        // (an account that does not fit has the same number as an Incus that is busy: where the workspace answers, a chat that is not made for a minute is refused for good)
        Off::Core(words) => missed(true) && if r.stage < 2 && flowchat::answers(app, ws).await { refused(&words) } else { hold(app, h, r, now, "workspace_away", "") },
    }
}

/// Whether a chat of the workflow may be at work in the folder although no step keeps the turn: one that is still owed a stop (`stops`), or one of this run that no step
/// waits for — the owner writes in it, or the pool has brought it back. (One with a process that seems to be at rest is asked itself: `goes_on`.)
async fn beside(app: &App, h: &Held, r: &Row) -> bool {
    let ws = &h.f.workspace;
    if app.store.read(|c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM flow_chats WHERE flow = ?1 AND stop = 1)", params![h.f.id], |r| r.get::<_, bool>(0))?)).unwrap_or(true) { return true }
    if app.hub.flows_at_work().iter().any(|(w, chat, flow, n)| (w, flow, *n) == (ws, &h.f.id, h.run.n) && *chat != r.chat) { return true }
    let live: HashSet<&str> = h.rows.iter().map(|x| x.chat.as_str()).filter(|c| !c.is_empty() && *c != r.chat && app.hub.record_of(ws, c).is_some_and(|s| s.get("alive") == Some(&json!(true)))).collect();
    for chat in live { if flowchat::goes_on(app, ws, chat).await != Ok(false) { return true } }
    false
}
/// A chat that has gone back to work by itself although its step has given the turn away, and another one has it by now: the core's account pool came late, or the adapter did, with our message still in the
/// queue. Two agents do not work in one folder: its process is stopped, and its step goes on in it when its turn comes. One in which the owner writes is his.
async fn out_of_turn(app: &App, h: &Held, now: i64) {
    let (ws, work) = (&h.f.workspace, app.hub.flows_at_work());
    for (_, r) in h.current() {
        if !matches!(r.state.as_str(), "queued" | "paused") || !work.iter().any(|w| (&w.0, &w.1) == (ws, &r.chat)) || !h.elsewhere(&r, now) { continue }
        if flowchat::last_is_ours(app, ws, &r.chat, h.run.n).await == Ok(true) { let _ = flowchat::halt(app, ws, &r.chat).await; }
    }
}
/// The first step in line whose turn it is, begun — or held by what stands in its way. The key of a try that has never been begun before,
/// "" for one that has; None — nothing begins.
async fn begin(app: &Arc<App>, h: &Held, rd: &Round) -> Option<String> {
    let (cur, at) = (h.current(), walk_of(&h.g, &h.rows));
    let first = |agents: bool| cur.iter().find(|(i, r)| r.state == "queued" && flow::ready(&h.g, &at, *i) == Some(true) && (agents || !h.in_chat(*i))).cloned();
    let (mut i, mut r) = first(true)?;
    // one agent at a time in the folder; a step "Send" needs no turn
    if h.in_chat(i) && cur.iter().any(|(i, x)| h.holds_turn(*i, x, rd.now)) { (i, r) = first(false)?; }
    if h.in_chat(i) {
        let ws = &h.f.workspace;
        if !app.hub.known(ws) { return unknown(app, h, &r, rd.now).then(String::new) }
        if !flowchat::up(app, ws).await { return hold(app, h, &r, rd.now, "workspace_stopped", "").then(String::new) }
        // (in a workspace that does not answer that is never over: the step says so)
        if beside(app, h, &r).await { if flowchat::answers(app, ws).await { (i, r) = first(false)?; } else { return trouble(app, h, &r, Off::Away, rd.now).await.then(String::new) } }
        else if let Some(words) = flowchat::spent_out(app, ws).await { return hold(app, h, &r, rd.now, "spending", &words).then(String::new) }
        if h.bot_at(i).is_some() && flowbot::held(app, h, i, &r, rd.now).await { return Some(String::new()) }
    }
    step(app, h, &r, rd.now, |o, cur| {
        let mut t = cur.clone();
        if h.in_chat(i) && o.money(rd.day)?.is_some() { (t.state, t.why) = ("waiting".into(), "money".into()); return o.go(&cur, t, None) }
        (t.state, t.why, t.error, t.stage) = ("working".into(), String::new(), String::new(), t.stage.max(1));
        t.input = json!(input_of(&o.g, &o.rows, i)).to_string();
        o.go(&cur, t, None)
    }).then(|| if r.stage == 0 { key(h, &r) } else { String::new() })
}

/// The chat of a try is written down — with the try, or, when that is ours no more, to be stopped. One that was found may be another run's by now, which looked for its own in the same moment: nothing is
/// written then, and the next look finds another one, or makes it.
fn own(app: &App, h: &Held, r: &Row, chat: &str, now: i64) -> bool {
    let wrote = app.store.tx(|c| {
        if c.query_row("SELECT EXISTS (SELECT 1 FROM flow_chats WHERE workspace = ?1 AND chat = ?2 AND NOT (flow = ?3 AND run = ?4 AND step = ?5))", params![h.f.workspace, chat, h.f.id, h.run.n, r.step], |r| r.get::<_, bool>(0))? { return Ok(None) }
        let n = c.execute("UPDATE flow_steps SET chat = ?5 WHERE flow = ?1 AND run = ?2 AND step = ?3 AND attempt = ?4 AND state = 'working' AND since = ?6", params![h.f.id, h.run.n, r.step, r.attempt, chat, r.since])?;
        c.execute("INSERT INTO flow_chats (workspace, chat, flow, run, step, made_at, stop) VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT (workspace, chat) DO UPDATE SET stop = excluded.stop", params![h.f.workspace, chat, h.f.id, h.run.n, r.step, now, n == 0])?;
        Ok(Some(n > 0))
    });
    if matches!(wrote, Ok(None)) { return false }
    let ours = matches!(wrote, Ok(Some(true)));
    app.hub.flow_chat(&h.f.workspace, chat, Some(json!({ "flow": h.f.id, "run": h.run.n, "step": r.step })));
    // ("Open the chat": the pages read the id now)
    if ours { app.hub.flow_changed(&h.f.id, h.f.rev, Some(h.run.n)); }
    ours
}

/// A step that works in a chat, from wherever it stands: the chat made, the message given, the turn looked at and judged. True — it moved.
async fn drive(app: &Arc<App>, h: &Held, i: usize, r: &Row, fresh: bool, rd: &Round) -> bool {
    let (ws, now, k, cond) = (h.f.workspace.as_str(), rd.now, key(h, r), h.is_condition(r));
    let (mut r, mut new) = (r.clone(), false);
    if r.chat.is_empty() {
        let title = h.title(i);
        let mut chat = None;
        // begun before, or asked for without an answer: the chat may be there, its id never came
        if !fresh || seen(app, &k, |s| s.unsure) {
            let known = app.store.read(|c| { let mut st = c.prepare("SELECT chat FROM flow_chats WHERE workspace = ?1")?; let v = st.query_map(params![ws], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?; Ok(v) }).unwrap_or_default();
            let engine = match &h.g.steps[i].kind { Kind::Agent { engine, .. } => engine.as_str(), _ => "" };
            match flowchat::find(app, ws, &h.titles(i), engine, r.begun_at, &known).await { Ok(c) => chat = c, Err(why) => return trouble(app, h, &r, why, now).await }
        }
        let chat = match chat { Some(c) => c, None => match flowchat::open(app, ws, &body(app, h, i, &title)).await { Ok(c) => c, Err(why) => return trouble(app, h, &r, why, now).await } };
        if !own(app, h, &r, &chat, now) { return true }
        r.chat = chat; new = true;
    }
    if r.stage < 2 {
        let text = words(app, h, i, &r);
        let (mut anchor, mut base) = (r.anchor, 0.0);
        if !new {
            let l = match flowchat::look(app, ws, &r.chat, &rd.prices).await {
                Ok(l) => l,
                // the chat this try was to go on in is deleted: a new one, with everything it has to know (a condition has nobody to ask)
                Err(Off::Gone) if !cond => return step(app, h, &r, now, |o, cur| { let mut t = cur.clone(); (t.state, t.chat, t.anchor, t.stage) = ("queued".into(), String::new(), 0, 0); o.go(&cur, t, None) }),
                Err(why) => return trouble(app, h, &r, why, now).await,
            };
            if flowchat::in_terminal(&l) { return his(app, h, &r, now, |_| ()) }
            match flowchat::told(app, ws, &r.chat, r.anchor as u64, &l, &text).await {
                // (it had gone before anybody heard of it: what the chat had cost until then is what its other tries were counted for. In the queue of a chat without a process it moves for nobody: whether the engine starts is
                // seen when it is started)
                Ok(Some(seq)) => {
                    if !l.alive && seq == l.last_seq { if let Err(why) = flowchat::resume(app, ws, &r.chat).await { return trouble(app, h, &r, why, now).await } }
                    keep(app, h, &r, now, |t| { (t.stage, t.anchor, t.base_usd) = (2, seq as i64, paid(&h.rows, &r)); }); return false
                }
                // (neither here nor there while the chat is at work: it may be on its way from the queue to the engine — or the owner's own turn runs, and is waited for)
                Ok(None) if matches!(l.status.as_str(), "working" | "waiting") => return false,
                Ok(None) => {}
                Err(why) => return trouble(app, h, &r, why, now).await,
            }
            (anchor, base) = (l.last_seq as i64, flowchat::cost_of(&rd.prices, &l.info).usd);
            if !l.alive { if let Err(why) = flowchat::resume(app, ws, &r.chat).await { return trouble(app, h, &r, why, now).await } }
        }
        return match flowchat::say(app, ws, &r.chat, &text).await {
            Ok(seq) => { keep(app, h, &r, now, |t| { (t.stage, t.base_usd, t.anchor) = (2, base, seq.map(|s| s as i64).unwrap_or(anchor)); }); seen(app, &k, |s| *s = Seen { looked: Some(now), ..Default::default() }); app.hub.flow_his(ws, &r.chat, false); false }
            Err(why) => trouble(app, h, &r, why, now).await,
        };
    }

    // the look
    let l = match flowchat::look(app, ws, &r.chat, &rd.prices).await { Ok(l) => l, Err(why) => return trouble(app, h, &r, why, now).await };
    // (what lies between two looks was work when the step worked at the first of them — also when nothing came of that look, and nothing was written)
    let worked = seen(app, &k, |s| { s.worked = s.worked.max(r.worked_s) + if r.state == "waiting" { 0 } else { s.since(now) }; s.looked = Some(now); s.worked });
    let cost = flowchat::cost_of(&rd.prices, &l.info);
    let base = r.base_usd;
    let set = move |t: &mut Row| { (t.worked_s, t.cost_usd, t.approx, t.unpriced) = (worked, (cost.usd - base).max(0.0), cost.approx, cost.unpriced); };
    if flowchat::in_terminal(&l) { return his(app, h, &r, now, set) }
    // (the message of this try lies in the queue, and the adapter holds it for the limit the try before has met: nobody works. The step stands at the limit till that is over, and goes on in this very try — `go_on`)
    if let Some(until) = flowchat::held_till(&l, &h.mark(&r)).filter(|_| !cond) { return to(app, h, &r, now, "paused", "limit", "", |t| { set(t); t.next_at = Some(until.max(now) + GOES_SECS); }) }
    // (the misses are counted on while it is at rest: a journal that never reads would be asked for ever, its chat reading well each time)
    let well = || seen(app, &k, |s| (s.misses, s.quiet, s.left, s.soon) = Default::default());
    if l.alive && l.status == "waiting" { well(); return r.state != "waiting" && to(app, h, &r, now, "waiting", "permission", "", set) }
    if r.state == "waiting" { return to(app, h, &r, now, "working", "", "", set) }
    let halt = || flowchat::halt(app, ws, &r.chat);
    // (remembered from look to look: what it had at work once may have left the tail of a long journal since)
    if !l.info.get("tasks").and_then(|t| t.as_array()).is_none_or(|t| t.is_empty()) { seen(app, &k, |s| s.calm = s.calm.max(flowchat::CALM_SECS)); }
    // (its journal tells what the record does not: an engine that has begun another turn by itself)
    let read = if !flowchat::at_rest(&l) { None } else { match flowchat::end_of(app, ws, &r.chat, r.anchor as u64, &l).await { Ok(e) => Some(e).filter(|e| e.on != On::Now), Err(why) => return trouble(app, h, &r, why, now).await } };
    let long = worked >= STEP_SECS;
    // (stopped for its two hours, and nobody said that it was done)
    let Some(flowchat::Read { mut end, on, calm, left, .. }) = read.filter(|e| !long || !matches!(e.end, End::Nothing { .. })) else {
        well();
        keep(app, h, &r, now, set);
        let hangs = seen(app, &k, |s| { if l.status != "starting" { s.starts = None; return false } now - *s.starts.get_or_insert(now) >= START_SECS });
        if !long && !hangs { return false }
        if let Err(why) = halt().await { return trouble(app, h, &r, why, now).await }
        let set = |t: &mut Row| { set(t); t.unpriced |= long; };
        return to(app, h, &r, now, if cond { "waiting" } else { "failed" }, if long { "time" } else { "engine_down" }, "", set);
    };
    // the verdict: the journal, the time of the pool, the stop, the word — in this order; a stop that is not known to be done is no end yet (and the `exit` it may have left is not the agent's: what was so before it counts)
    let asked = seen(app, &k, |s| s.asked);
    if let (End::Nothing { gone, .. }, Some(was)) = (&mut end, asked) { *gone = was; }
    let v = end.verdict(&l);
    let good = matches!((&end, &v), (End::Turn { stopped: false, .. }, Some(Verdict::Done { .. })));
    // (this clock goes from the first look that finds the chat so, beside the others)
    let restless = good && now - seen(app, &k, |s| match s.still { Some((q, t)) if q == l.last_seq => t, _ => { s.still = Some((l.last_seq, now)); now } }) < seen(app, &k, |s| { s.calm = s.calm.max(calm); s.calm });
    let wait = restless | match &end {
        _ if on == On::Soon && now - seen(app, &k, |s| *s.soon.get_or_insert(now)) < SOON_SECS => true,
        // (without a process and without a word of its end the adapter has not come to this chat yet, or never will)
        End::Nothing { cut, gone, .. } => seen(app, &k, |s| count(&mut s.quiet, now)) < match (l.alive, cut, gone) { (true, true, _) | (false, _, true) => 2, (true, false, _) => 3, _ => AWAY_LOOKS },
        End::Turn { .. } if flowchat::left(&l) || good && left => now - seen(app, &k, |s| *s.left.get_or_insert(now)) < LEFT_SECS,
        End::Turn { end, stopped: false, .. } if matches!(v, Some(Verdict::Failed { kind: "limit", .. })) => now - seen(app, &k, |s| match s.limit { Some((seq, t)) if seq == end.seq => t, _ => { s.limit = Some((end.seq, now)); now } }) < POOL_SECS,
        _ => false,
    };
    if wait { keep(app, h, &r, now, set); return false }
    // its process lives, nothing was cut, and no turn has ended: the task may never have come. The adapter gives a message up that its engine has refused three times; the owner may have taken it out of the queue
    let mut lost = false;
    if let (End::Nothing { cut: false, gone, .. }, true) = (&mut end, l.alive || asked.is_some()) {
        match flowchat::told(app, ws, &r.chat, (r.anchor - 1).max(0) as u64, &l, &h.mark(&r)).await { Ok(t) => lost = t.is_none(), Err(why) => return trouble(app, h, &r, why, now).await }
        *gone |= lost;
    }
    if let Err(why) = halt().await { let gone = matches!(end, End::Nothing { gone: true, .. }); seen(app, &k, |s| s.asked = s.asked.or(l.alive.then_some(gone))); return trouble(app, h, &r, why, now).await }
    let j = judged(&end, v, &l, cond, h.g.question_for(i).is_some(), lost);
    // what counts for a later try comes after everything that is there now
    let last = match &end { End::Turn { end, .. } => end.seq.max(l.last_seq), End::Nothing { .. } => l.last_seq } as i64;
    // (what a turn without an end has cost nobody says; one that never began has cost nothing, and the next try is given the whole task)
    let set = |t: &mut Row| { set(t); (t.anchor, t.exit) = (last, j.exit.into()); if lost { t.stage = 1 } else { t.unpriced |= matches!(end, End::Nothing { .. }) } };
    if !j.again { return step(app, h, &r, now, |o, cur| { let mut t = cur.clone(); (t.state, t.why, t.error) = (j.state.into(), j.why.into(), j.error.clone()); set(&mut t); o.go(&cur, t, j.answer.as_deref()) }) }
    match TRY_AFTER_MIN.get(r.tries as usize) { Some(m) => to(app, h, &r, now, "paused", j.why, &j.error, |t| { set(t); t.next_at = Some(now + m * 60); }), None => to(app, h, &r, now, "failed", j.why, &j.error, set) }
}

/// What the end of a turn makes of the step. `again` — for no fault of its task: another try later, while there are some left.
#[derive(Debug, Default, PartialEq)]
struct Judged { state: &'static str, why: &'static str, error: String, answer: Option<String>, exit: &'static str, again: bool }
/// `cond` — it was a condition that asked; `asked` — the last line is to answer a question; `lost` — the message never came to the agent.
fn judged(end: &End, v: Option<Verdict>, l: &Look, cond: bool, asked: bool, lost: bool) -> Judged {
    let unclear = |e: String| Judged { state: "waiting", why: "unclear", error: e, ..Default::default() };
    let failed = |why, error: String| Judged { state: "failed", why, error, ..Default::default() };
    let (stopped, unfinished) = match end { End::Turn { stopped, unfinished, .. } => (*stopped, *unfinished), End::Nothing { .. } => (false, false) };
    let v = v.map(|v| match v { Verdict::Failed { kind, again, why } if why == steprun::NO_WORDS => Verdict::Failed { kind, again, why: String::new() }, v => v });
    let text = match (end, v) {
        _ if stopped => return if cond { unclear(String::new()) } else { Judged { state: "stopped", why: "owner", ..Default::default() } },
        // no turn ended: its process went by itself, or a restart cut it
        (End::Nothing { cut, gone, error }, _) => {
            let gone = *gone && !*cut;
            // (its message still in the queue: the engine never got as far as taking it)
            let waits = l.info.get("queued").and_then(|q| q.as_array()).is_some_and(|q| !q.is_empty());
            return match error {
                Some(words) if gone => if cond { unclear(words.clone()) } else { failed("error", words.clone()) },
                _ => Judged { state: if cond { "waiting" } else { "failed" }, why: if !gone { "cut" } else if lost { "not_given" } else if waits { "engine_down" } else { "died" }, again: !gone && !cond, ..Default::default() },
            };
        }
        (_, Some(Verdict::Failed { why, .. })) if cond => return unclear(why),
        (_, Some(Verdict::Failed { kind, again, why })) => return Judged { again, ..failed(match kind { "limit" => "limit", "provider" => "network", _ => "error" }, why) },
        (_, Some(Verdict::Done { text, .. })) => text,
        _ => String::new(),
    };
    if cond { return match flow::last_line(&text).1 { Last::Answer(e) => Judged { state: "done", exit: e.word(), ..Default::default() }, Last::Failed(w) => unclear(w), _ => unclear(String::new()) } }
    let (body, last, exit) = answer_in(&text, asked);
    let j = if unfinished { failed("unfinished", String::new()) } else if let Last::Failed(w) = last { failed("said", w) } else if body.is_empty() && exit.is_empty() { failed("silent", String::new()) } else { Judged { state: "done", ..Default::default() } };
    Judged { answer: Some(body), exit, ..j }
}

/// What is kept of an agent's last message, what its last line says, and which way it answers the question behind the step, `asked` — there is one. (An `ANSWER:` nobody asked for is a part of the
/// answer.)
fn answer_in(text: &str, asked: bool) -> (String, Last, &'static str) {
    let (body, last) = flow::last_line(text);
    let exit = match (&last, asked) { (Last::Answer(e), true) => e.word(), _ => "" };
    let body = if asked || !matches!(last, Last::Answer(_) | Last::Unclear) { body } else { text.trim().to_string() };
    (body, last, exit)
}

/// A paused step: its term has come, or its cause is gone.
async fn go_on(app: &Arc<App>, h: &Held, i: usize, r: &Row, rd: &Round) -> bool {
    let (ws, now, k) = (h.f.workspace.as_str(), rd.now, key(h, r));
    if !app.hub.known(ws) { return unknown(app, h, r, now) }
    let up = flowchat::up(app, ws).await;
    if r.next_at.is_none() {
        if !up { return r.why != "workspace_stopped" && hold(app, h, r, now, "workspace_stopped", "") }
        // (once a minute: the hub may still say what the core denies)
        if !seen(app, &k, |s| { let due = s.looked.is_none_or(|t| now - t >= PAUSE_SECS); if due { s.looked = Some(now); } due }) { return false }
        // (without money for the day nothing was said to its chat: it stands in line again. A try that lost its workspace in the middle never gave its turn away:
        // it goes on where it was, for its message may have come, and its chat may be at work)
        let (over, on) = if r.why == "spending" { (flowchat::spent_out(app, ws).await.is_none(), false) } else { (flowchat::answers(app, ws).await, r.stage > 0) };
        // (it runs by now and answers nobody: to say on that it stands, and is to be started, would lead the owner nowhere)
        if !over && r.why == "workspace_stopped" && seen(app, &k, |s| count(&mut s.misses, now) >= 2) { seen(app, &k, |s| s.misses = (0, 0)); return hold(app, h, r, now, "workspace_away", "") }
        if over { seen(app, &k, |s| s.misses = (0, 0)); }
        return over && to(app, h, r, now, if on { "working" } else { "queued" }, "", "", |_| ());
    }
    if r.next_at.is_some_and(|t| now < t) { return false }
    // the pool has taken the chat on: what the agent does there is this very try. The owner writes there: his turn is waited for, and is his own
    if up {
        let whose = match flowchat::look(app, ws, &r.chat, &rd.prices).await { Ok(l) => flowchat::taken_on(app, ws, &r.chat, r.anchor as u64, &h.mark(&r), &l).await, Err(why) => Err(why) };
        match whose {
            // (another step has the turn by now: `out_of_turn` stops this one)
            Ok(Taken::ByPool { works: true }) if h.elsewhere(r, now) => return false,
            Ok(Taken::ByPool { .. }) => return to(app, h, r, now, "working", "", "", |t| { t.next_at = None; }),
            Ok(Taken::ByOwner) => return false,
            // (one answer lost, and nobody knows whose it is by now: the next try in line would give the turn away while the pool's works on. After some looks it goes there and finds out what is the matter)
            Err(why) if !matches!(why, Off::Gone | Off::Stopped) && seen(app, &k, |s| count(&mut s.misses, now) < AWAY_LOOKS) => return false,
            _ => {}
        }
    }
    // the next try is put in line; what stands in its way now — the workspace, the money — is found out when its turn comes
    step(app, h, r, now, |o, cur| {
        let mut t = cur.clone(); (t.state, t.next_at) = ("failed".into(), None);
        Ok(o.go(&cur, t, None)? && { o.add(i, "queued", |n| { (n.chat, n.anchor, n.tries) = (cur.chat.clone(), cur.anchor, cur.tries + 1); })?; true })
    })
}

fn body(app: &App, h: &Held, i: usize, title: &str) -> Value {
    let Kind::Agent { engine, model, effort, account, mode, .. } = &h.g.steps[i].kind else { return Value::Null };
    let permission = flow::right(engine, mode).and_then(|r| r.0).unwrap_or("default");
    // empty in the step — the core's own choice; `gate` — the project's gate, which the core knows by an empty account
    let account = match account.as_str() { "" => None, crate::bots::GATE => Some(""), a => Some(a) };
    let mut b = steprun::body(app, &steprun::Start { engine, title, permission_mode: permission, place: &h.run.dir, model: Some(model), account, effort: Some(effort), allow: &[], deny: &[] });
    b["silent"] = json!(true);
    b
}
/// The words of a try. The same for the same row, whenever they are asked for: a message sent before a restart is found again by them.
fn words(app: &App, h: &Held, i: usize, r: &Row) -> String {
    let answer = |step: &str, attempt: i64| if h.rows.iter().any(|x| x.step == step && x.attempt == attempt && reason(x) == QUIET) { flowtext::NOTHING.to_string() } else { app.store.read(|c| flows::answer_of(c, &h.f.id, h.run.n, step, attempt)).unwrap_or_default() };
    const BOT: &str = "bot";
    let name = flows::name_of(&h.g.steps[i]);
    // (of the smallest circle around it: that is the one whose rounds it counts)
    let round = h.g.rings(i).last().map(|k| (r.round, h.g.circles[k].max as i64));
    let t = Try { flow: &h.f.name, step: name, run: h.run.n, id: &r.step, lap: &r.lap, attempt: try_of(&h.rows, r), question: h.g.question_for(i).map(|q| q.1) };
    let (task, engine) = match &h.g.steps[i].kind { Kind::Agent { task, engine, .. } => (task, engine.as_str()), Kind::Bot { task, .. } => (task, BOT), Kind::Condition { question, .. } => return flowtext::ask_again(&t, question), _ => return String::new() };
    // (the tries before this one, the newest first)
    let before: Vec<&Row> = h.rows.iter().rev().filter(|x| x.step == r.step && x.attempt < r.attempt).collect();
    let had = before.iter().find(|x| !r.chat.is_empty() && x.chat == r.chat && x.stage == 2);
    let came = |input: Vec<(String, i64)>| -> Vec<Came> { input.into_iter().map(|(s, a)| (answer(&s, a), h.g.at(&s) == Some(h.g.start()), s)).map(|(t, start, s)| Came { text: if start { crate::flowstart::words(&serde_json::from_str(&h.run.what).unwrap_or_default(), &t) } else { t }, start, step: h.g.at(&s).map(|i| flows::name_of(&h.g.steps[i]).to_string()).unwrap_or(s) }).filter(|c| !c.text.trim().is_empty()).collect() };
    // (a bot has others to talk to in his chat: he is given the whole of it every time)
    if let Some(had) = had.filter(|_| engine != BOT) {
        if had.lap == r.lap { return if r.remark.is_empty() { flowtext::go_on(&t, before.first().map(|x| x.why.as_str()).unwrap_or("")) } else { flowtext::sent_back(&t, &r.remark) } }
        // the next round of its circle, in the chat of the round before: what that chat was given once, and what it has said itself, is not sent to it again
        let known: HashSet<(String, i64)> = before.iter().filter(|x| x.chat == r.chat && x.stage == 2).flat_map(|x| given_to(x)).collect();
        return flowtext::round(&t, task, &came(given_to(r).into_iter().filter(|x| x.0 != r.step && !known.contains(x)).collect()), round.unwrap_or((r.round, r.round)))
    }
    // (in a new chat a later round has everything: what stands before a circle was given in the first round of it — of a circle inside another, in the first one it has had in this round of that)
    let (lap, rings) = (laps(&r.lap), h.g.rings(i).collect::<Vec<_>>());
    let first_of = |j: usize| h.rows.iter().rfind(|x| x.step == r.step && x.stage > 0 && { let l = laps(&x.lap); l.len() == lap.len() && l[..j] == lap[..j] && l[j..].iter().all(|n| *n == 1) });
    let mut input = given_to(r);
    let known: HashSet<(String, i64)> = before.iter().filter(|x| had.is_some() && x.chat == r.chat && x.stage == 2 && x.lap != r.lap).flat_map(|x| given_to(x)).collect();
    input.retain(|x| !known.contains(x) && !(had.is_some() && x.0 == r.step));
    if had.is_none() {
        for (j, k) in rings.iter().enumerate().filter(|(j, _)| lap.get(*j).is_some_and(|n| *n > 1)) { for x in first_of(j).map(given_to).unwrap_or_default() { if h.g.at(&x.0).is_some_and(|s| !h.g.circles[*k].body[s]) && !input.contains(&x) { input.push(x); } } }
        input.sort_by_key(|(s, a)| (h.g.at(s), *a));
    }
    let back = std::iter::once(r).chain(before.iter().copied()).filter(|x| x.lap == r.lap).find(|x| !x.remark.is_empty());
    let given_back = back.and_then(|b| before.iter().find(|x| x.attempt < b.attempt && x.state == "done")).map(|x| answer(&x.step, x.attempt)).unwrap_or_default();
    let last = before.iter().find(|x| x.lap != r.lap && x.state == "done").map(|x| answer(&x.step, x.attempt)).unwrap_or_default();
    let anew = match back { Some(b) => Anew::SentBack { answer: &given_back, remark: &b.remark }, None if before.iter().any(|x| x.lap == r.lap && x.stage == 2) => Anew::Fell, None if before.iter().any(|x| x.stage == 2) => Anew::Round { answer: &last, round: round.unwrap_or((r.round, r.round)) }, None => Anew::No };
    if engine == BOT { return flowtext::bot(&t, task, &came(input), anew, round, had.is_some()) }
    flowtext::task(&t, task, &came(input), anew, engine == "codex")
}

/// "Send": one job of the channels' queue under the number of the try, or one push under the tag of the step; done when it has gone.
async fn send(app: &Arc<App>, h: &Held, i: usize, r: &Row, now: i64) -> bool {
    let Kind::Send { to: whom, channel, text, with_answer } = &h.g.steps[i].kind else { return false };
    let job = format!("{}-{}-{}-{}", h.f.id, h.run.n, r.step, r.attempt);
    let fail = |why: &str, error: &str| to(app, h, r, now, "failed", why, error, |_| ());
    if r.stage < 2 {
        let input: Vec<(String, i64)> = serde_json::from_str(&r.input).unwrap_or_default();
        // (an agent may answer the question behind it and say nothing else: then the question goes out with its answer, not an empty message)
        let word = |s: &str, a: i64| if h.rows.iter().any(|x| x.step == s && x.attempt == a && reason(x) == QUIET) { Some(flowtext::NOTHING_HERE.to_string()) } else { None }.or_else(|| h.g.at(s).and_then(|i| h.g.question_for(i)).zip(h.rows.iter().find(|x| x.step == s && x.attempt == a)).map(|(q, x)| format!("{} — {}", q.1.trim(), if x.exit == "yes" { t!("yes") } else { t!("no") })));
        let came: Vec<(String, String)> = input.iter().filter_map(|(s, a)| app.store.read(|c| flows::answer_of(c, &h.f.id, h.run.n, s, *a)).ok().map(|t| (h.g.at(s).map(|i| flows::name_of(&h.g.steps[i]).to_string()).unwrap_or_default(), if t.trim().is_empty() { word(s, *a).unwrap_or_default() } else { t }))).filter(|c| !c.1.is_empty()).collect();
        let answers = if came.len() == 1 { came[0].1.clone() } else { came.iter().map(|(n, t)| format!("**{n}**\n\n{t}")).collect::<Vec<_>>().join("\n\n") };
        let out = match (text.trim(), *with_answer) { ("", _) => answers, (t, false) => t.to_string(), (t, true) => format!("{t}\n\n{answers}").trim().to_string() };
        let path = format!("/agents/?section=bots&flow={}&run={}&step={}", h.f.id, h.run.n, r.step);
        if whom == "phone" {
            // (one that went and could not be written down — a full disk — does not go at every look)
            let (k, later) = (key(h, r), || app.runs.flows.later.lock().unwrap_or_else(|p| p.into_inner()));
            if later().get(&k).is_some_and(|t| now < *t) { return false }
            let sent = crate::push::flow_send(app, &h.f.name, &out, &format!("flow-{}-{}-{}", h.f.id, h.run.n, r.step), json!({ "flow": h.f.id, "run": h.run.n, "step": r.step, "url": path })).await;
            let over = match sent {
                Ok(()) => step(app, h, r, now, |o, cur| { let mut t = cur.clone(); (t.state, t.stage) = ("done".into(), 2); o.go(&cur, t, Some(&out)) }),
                Err(None) => fail("no_device", ""),
                // (a moment without a network fells no run)
                Err(Some(_)) if seen(app, &k, |s| count(&mut s.misses, now) < AWAY_LOOKS) => return false,
                Err(Some(e)) => fail("not_sent", &e),
            };
            if !over { later().insert(k, now + TELL_AGAIN_SECS); }
            return over
        }
        let Ok(list) = crate::channels::channels_strict(app) else { return false };
        let Some(ch) = list.into_iter().find(|c| c.id == *channel) else { return fail("channel_gone", "") };
        if !ch.enabled { return fail("channel_off", "") }
        if let Err(e) = crate::channels::enqueue_once(app, &ch, crate::channels::flow_msg(app, &h.f.workspace, &h.f.name, &out, &path), &job).await { return fail("not_sent", &format!("{e:#}")) }
        step(app, h, r, now, |o, cur| { let mut t = cur.clone(); t.stage = 2; o.go(&cur, t, Some(&out)) });
    }
    match app.store.outbox_job(&job) {
        Ok(Some(j)) if j.status == "sent" => to(app, h, r, now, "done", "", "", |t| t.stage = 2),
        Ok(Some(j)) if j.status == "failed" => fail("not_sent", j.error.as_deref().unwrap_or("")),
        // (its row went with its channel)
        Ok(None) => fail("channel_gone", ""),
        _ => false,
    }
}

/// Whether a step of an open run works in a chat, or will go on in it (`how`) — or has ended with it some seconds ago: the hub may still have it at work.
fn step_in(how: &str) -> String { format!("EXISTS (SELECT 1 FROM flow_steps s JOIN flow_runs r ON r.flow = s.flow AND r.n = s.run WHERE s.flow = ?3 AND s.run = ?4 AND s.chat = ?2 AND (r.state = 'open' AND ({how}) OR s.since > ?5))") }
const WORKS: &str = "s.state = 'working' OR s.why = 'permission'";
const GOES_ON: &str = "s.state IN ('queued', 'working', 'paused') OR s.why IN ('permission', 'money')";
/// A chat of ours at work that no step waits for: the core's account pool has brought it back after its run was stopped, its step or its question given up — or the adapter has,
/// come to it after its stop was paid, with our message in its queue. It is owed a stop too. One in which the owner writes is his: the last message says whose it is, and the end of his turn is told as that of any chat.
async fn stray(app: &App, ws: &str, chat: &str, flow: &str, n: i64, now: i64) -> Result<(), Off> {
    let known = app.store.read(|c| Ok(c.query_row(&format!("SELECT {} OR EXISTS (SELECT 1 FROM flow_chats WHERE workspace = ?1 AND chat = ?2 AND stop = 1)", step_in(WORKS)), params![ws, chat, flow, n, now - 20], |r| r.get::<_, bool>(0))?)).unwrap_or(true);
    let ours = known || flowchat::last_is_ours(app, ws, chat, n).await?;
    app.hub.flow_his(ws, chat, !ours);
    // (looked at where it is written: the owner may have begun another try in it meanwhile)
    if ours && !known { let _ = app.store.tx(|c| { c.execute(&format!("UPDATE flow_chats SET stop = 1 WHERE workspace = ?1 AND chat = ?2 AND NOT {}", step_in(GOES_ON)), params![ws, chat, flow, n, now - 20])?; Ok(()) }); }
    Ok(())
}
/// The stops owed: chats of runs that are over, of questions given up, of tries the owner repeats; before them, the strays. The workspaces side by side, so that one that hangs holds nobody else's;
/// one that is away is waited for. A step behind them may begin then.
pub async fn stops(app: &Arc<App>, now: i64) {
    flowbot::halts(app, now).await;
    let list = |sql: &str, p: &[&dyn rusqlite::ToSql]| app.store.read(|c| { let mut st = c.prepare(sql)?; let v = st.query_map(p, |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?; Ok(v) }).unwrap_or_default();
    let mut by: HashMap<String, Vec<(String, String, i64)>> = list("SELECT DISTINCT workspace FROM flow_chats WHERE stop = 1", &[]).into_iter().map(|ws| (ws, vec![])).collect();
    for (ws, chat, flow, n) in app.hub.flows_at_work() { by.entry(ws).or_default().push((chat, flow, n)); }
    futures_util::future::join_all(by.into_iter().map(|(ws, work)| async move {
        if !flowchat::up(app, &ws).await { return }
        for (chat, flow, n) in work { if matches!(stray(app, &ws, &chat, &flow, n, now).await, Err(Off::Away | Off::Core(_) | Off::Stopped)) { return } }
        let due = list("SELECT chat FROM flow_chats WHERE stop = 1 AND workspace = ?1", &[&ws]);
        for chat in due {
            // (the owner has it in the terminal by now: nothing of ours runs in it, and a stop would close his terminal)
            let his = app.hub.record_of(&ws, &chat).is_some_and(|s| s.get("tui").is_some_and(Value::is_string));
            if !his && flowchat::halt(app, &ws, &chat).await.is_err() { return }
            if app.store.tx(|c| { c.execute("UPDATE flow_chats SET stop = 0 WHERE workspace = ?1 AND chat = ?2", params![ws, chat])?; Ok(()) }).is_ok() { wake(app); }
        }
    })).await;
}

// ---- starts ----

pub enum How<'a> { /// by the owner's press; the key the page made for it
    Hand(&'a str), /// by the schedule: the minute it fires, the minute of this look, whether it was missed for good
    Minute { fired: i64, looked: i64, missed: bool }, /// by an event that is kept (flowstart.rs): its key, what it was, its words, the workflows whose runs stand behind it
    Event { key: &'a str, what: &'a Value, text: &'a str, after: &'a [String] }, /// by a web request, with its body: it waits in line while a run goes on
    Hook { key: &'a str, text: &'a str, after: &'a [String] } }
#[derive(Debug, PartialEq)]
pub enum Began { Run(i64), /// it waits in line; there is no room in the line
    Queued(i64), Full, /// a start by itself that did not come about; the row that says so
    Skipped(i64), /// the owner's press refused: run `n` stands in its way, `waiting` or not
    Open(i64, bool), /// … a problem of the scheme or of the world around it: its code and its step
    Held(String, String), /// somebody else has handled this minute, or the workflow is gone
    Nothing }
/// A start of the workflow, in one transaction: the same press, the same minute never start twice, two runs are never open together.
/// `held` — what the caller found in its way by the scheme and the world at `now`: a code and the step it is about.
pub fn start(app: &App, flow: &str, how: How, held: Option<(&str, &str)>, now: i64) -> Result<Began> {
    let mut closed = None;
    let (out, rev) = app.store.tx(|c| {
        let Some(f) = flows::flow_of(c, flow)? else { return Ok((Began::Nothing, 0)) };
        let rev = f.rev;
        let by_itself = !matches!(how, How::Hand(_));
        let (what, text, after) = match &how { How::Event { what, text, after, .. } => (what.to_string(), *text, json!(after).to_string()), How::Hook { text, after, .. } => (String::new(), *text, json!(after).to_string()), _ => (String::new(), "", "[]".to_string()) };
        // (what is kept of the events goes when it has come to something)
        let signal = |c: &Connection, set: &dyn Fn(&mut crate::flowstart::Signal)| -> Result<()> { let mut s = crate::flowstart::signal_of(&f.signal); (s.kept, s.next_at) = (None, None); set(&mut s); c.execute("UPDATE flows SET signal = ?2 WHERE id = ?1", params![flow, json!(s).to_string()])?; Ok(()) };
        let asked = |c: &Connection, why: &str| signal(c, &|s| (s.at, s.why) = (Some(now), why.into()));
        let key = match how {
            How::Hand(k) => format!("p:{k}"),
            // (it is the one that is kept still, or a newer one has taken its place)
            How::Event { key, .. } => { if !f.enabled || f.watch.is_empty() || crate::flowstart::signal_of(&f.signal).kept.is_none_or(|k| k.key != key) { return Ok((Began::Nothing, 0)) } key.to_string() }
            How::Hook { key, .. } => { if !f.enabled { return Ok((Began::Nothing, 0)) } format!("h:{key}") }
            // the minute is handled by whoever moves it
            How::Minute { fired, looked, .. } => { if c.execute("UPDATE flows SET minute = ?2 WHERE id = ?1 AND enabled = 1 AND cron = ?3 AND (minute IS NULL OR minute < ?2)", params![flow, looked, f.cron])? == 0 { return Ok((Began::Nothing, 0)) } format!("m:{fired}") }
        };
        if let Some(r) = flows::runs_of(c, "flow = ?1 AND key = ?2", &[&flow, &key])?.into_iter().next() {
            if matches!(how, How::Event { .. }) { signal(c, &|_| ())?; }
            return Ok((if by_itself { Began::Nothing } else { Began::Run(r.n) }, 0))
        }
        let word = match how { How::Hand(_) => "manual", How::Minute { .. } => "schedule", How::Event { .. } => "event", How::Hook { .. } => "webhook" };
        let (open, busy) = open_of(c, flow)?;
        let last: i64 = c.query_row("SELECT COALESCE(MAX(n), 0) FROM flow_runs WHERE flow = ?1", params![flow], |r| r.get(0))?;
        let missed = matches!(how, How::Minute { missed: true, .. });
        // (the scheme once more by itself: an edit may have come while the caller asked the world)
        let now_is = if held.is_some() { None } else { match flows::read_graph(&f.graph) { Ok(g) => flows::unsound(&g, by_itself), Err(_) => Some(("unreadable".to_string(), String::new())) } };
        let held = held.or(now_is.as_ref().map(|h| (h.0.as_str(), h.1.as_str())));
        if let (None, How::Event { .. }, Some((n, waits))) = (held, &how, busy) { return Ok((Began::Open(n, waits), 0)) }
        if let (None, How::Hook { .. }) = (held, &how) {
            let line: i64 = c.query_row("SELECT COUNT(*) FROM flow_runs WHERE flow = ?1 AND state = 'queued'", params![flow], |r| r.get(0))?;
            if line >= crate::flowstart::LINE { asked(c, "full")?; return Ok((Began::Full, rev)) }
            if busy.is_some() || line > 0 {
                c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at, after) VALUES (?1,?2,?3,?4,?5,'queued',?6,?7)", params![flow, last + 1, word, key, rev, now, after])?;
                // (the step has its name when the run begins: `promote`)
                c.execute("INSERT INTO flow_steps (flow, run, step, attempt, state, since, begun_at, answer) VALUES (?1,?2,'start',1,'done',?3,?3,?4)", params![flow, last + 1, now, text])?;
                asked(c, if busy.is_some_and(|b| b.1) { "waiting" } else { "running" })?;
                return Ok((Began::Queued(last + 1), rev))
            }
        }
        let why = if missed { Some(("missed", "")) } else { held.or(busy.map(|b| (if b.1 { "waiting" } else { "running" }, ""))) };
        if let Some((why, step)) = why {
            if !by_itself { return Ok((match (held, busy) { (None, Some((n, waits))) => Began::Open(n, waits), _ => Began::Held(why.into(), step.into()) }, 0)) }
            // the same reason again: the newest row is that skip already, and moves to this moment — told once
            match how { How::Event { .. } => signal(c, &|s| s.why = "skipped".into())?, How::Hook { .. } => asked(c, "skipped")?, _ => {} }
            let g = flows::read_graph(&f.graph).ok(); let about = g.as_ref().and_then(|g| g.at(step).map(|i| &g.steps[i])); let (name, kind) = about.map(|s| (s.name.as_str(), flows::kind_word(&s.kind))).unwrap_or(("", ""));
            if c.execute("UPDATE flow_runs SET started_at = ?5, ended_at = ?5, key = ?6, step_name = ?7, step_kind = ?8 WHERE flow = ?1 AND n = ?2 AND state = 'skipped' AND why = ?3 AND step = ?4", params![flow, last, why, step, now, key, name, kind])? > 0 { return Ok((Began::Skipped(last), rev)) }
            // … and once a day when runs begin in between: a schedule quicker than its runs is no news every other time
            c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, why, step, started_at, ended_at, step_name, step_kind, told_at) VALUES (?1,?2,?3,?4,?5,'skipped',?6,?7,?8,?8,?9,?10,
                (SELECT MAX(told_at) FROM flow_runs WHERE flow = ?1 AND state = 'skipped' AND why = ?6 AND step = ?7 AND told_at > ?8 - 86400))", params![flow, last + 1, word, key, rev, why, step, now, name, kind])?;
            return Ok((Began::Skipped(last + 1), rev))
        }
        // a run that stands failed is closed by the one that takes its place
        if let Some(o) = open { c.execute("UPDATE flow_runs SET state = 'failed', ended_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![flow, o.n, now])?; closed = Some(o.n); }
        let g = flows::read_graph(&f.graph).map_err(|e| anyhow!("{e}"))?;
        let run = Run { flow: flow.into(), n: last + 1, how: word.into(), key, rev, state: "open".into(), started_at: now, dir: f.dir.clone(), graph: f.graph.clone(), what: what.clone(), ..Default::default() };
        c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at, dir, graph, what, after) VALUES (?1,?2,?3,?4,?5,'open',?6,?7,?8,?9,?10)", params![run.flow, run.n, run.how, run.key, run.rev, run.started_at, run.dir, run.graph, run.what, after])?;
        let by = match &how { How::Event { what, .. } => Some((*what).clone()), How::Hook { .. } => Some(Value::Null), _ => None };
        if let Some(by) = by { let n = run.n; signal(c, &|s| { (s.began, s.by, s.why) = (Some((now, n)), by.clone(), String::new()); })?; }
        let old = params![flow, run.n - RUNS_KEEP, now - RUNS_DAYS * 86_400];
        c.execute("DELETE FROM flow_steps WHERE flow = ?1 AND run IN (SELECT n FROM flow_runs WHERE flow = ?1 AND n <= ?2 AND started_at < ?3 AND state != 'queued')", old)?;
        c.execute("DELETE FROM flow_runs WHERE flow = ?1 AND n <= ?2 AND started_at < ?3 AND state != 'queued'", old)?;
        let s = g.start();
        let mut o = Open { c, f, run, g, rows: vec![], now, changed: true };
        o.add(s, "done", |_| ())?;
        o.brings(s, text)?;
        o.settle()?;
        Ok((Began::Run(last + 1), rev))
    })?;
    // (the card of the start says why nothing came of the request)
    if let (Began::Full, true) = (&out, rev > 0) { app.hub.flow_changed(flow, rev, None); }
    // (a page that shows the run closed by this one hears that it takes no answers any more)
    if let (Began::Run(n) | Began::Skipped(n) | Began::Queued(n), true) = (&out, rev > 0) { for n in closed.into_iter().chain([*n]) { told(app, flow, rev, Some(n)); } }
    Ok(out)
}
/// The open run of a workflow; and the one that stands in the way of another start, with whether it waits for the owner: one that has fallen does not. (A run whose copy of the scheme does not read goes nowhere: it stands failed.)
pub fn open_of(c: &Connection, flow: &str) -> Result<(Option<Run>, Option<(i64, bool)>)> {
    let Some(o) = flows::runs_of(c, "flow = ?1 AND state = 'open'", &[&flow])?.into_iter().next() else { return Ok((None, None)) };
    let stands = match flows::read_graph(&o.graph) { Ok(g) => state_of(&g, &flows::rows_of(c, flow, o.n)?).0, Err(_) => flow::State::Failed };
    let busy = (stands != flow::State::Failed).then_some((o.n, stands == flow::State::Waiting));
    Ok((Some(o), busy))
}
/// The oldest web request in line begins, unless a run goes on: the scheme is that of now, an edit counts for the next run. A problem that holds such a start skips all that wait, and the owner is told once; a workspace that stands skips nothing: the first step says so, and
/// nothing that was accepted is lost. Who has switched the workflow off, or starts it otherwise by now, wants none of them.
pub async fn promote(app: &Arc<App>, flow: &str, now: i64) -> Result<()> {
    if app.store.read(|c| open_of(c, flow))?.1.is_some() { return Ok(()) }
    let held = flows::in_the_way(app, flow, true).await.filter(|h| !matches!(h.0.as_str(), "workspace_stopped" | "spending"));
    let (moved, rev) = app.store.tx(|c| {
        let Some(f) = flows::flow_of(c, flow)? else { return Ok((vec![], 0)) };
        let ((open, busy), rev) = (open_of(c, flow)?, f.rev);
        let line: Vec<Run> = if busy.is_some() { vec![] } else { flows::runs_of(c, "flow = ?1 AND state = 'queued' ORDER BY n", &[&flow])? };
        let Some(mut run) = line.first().cloned() else { return Ok((vec![], 0)) };
        let all = || line.iter().map(|r| r.n).collect::<Vec<_>>();
        let g = flows::read_graph(&f.graph);
        if !f.enabled || g.as_ref().is_ok_and(|g| !matches!(&g.steps[g.start()].kind, Kind::Start { how, .. } if how == "webhook")) {
            c.execute("UPDATE flow_runs SET state = 'stopped', ended_at = ?2, told_at = ?2 WHERE flow = ?1 AND state = 'queued'", params![flow, now])?;
            return Ok((all(), rev))
        }
        if let Some((why, step)) = held.as_ref().map(|h| (h.0.as_str(), h.1.as_str())).or(g.is_err().then_some(("unreadable", ""))) {
            let about = g.as_ref().ok().and_then(|g| g.at(step).map(|i| &g.steps[i])).map(|s| (s.name.clone(), flows::kind_word(&s.kind).to_string())).unwrap_or_default();
            c.execute("DELETE FROM flow_steps WHERE flow = ?1 AND run IN (SELECT n FROM flow_runs WHERE flow = ?1 AND state = 'queued')", params![flow])?;
            c.execute("UPDATE flow_runs SET state = 'skipped', why = ?3, step = ?4, step_name = ?5, step_kind = ?6, started_at = ?7, ended_at = ?7, told_at = CASE WHEN n > ?2 THEN ?7 ELSE (SELECT MAX(told_at) FROM flow_runs WHERE flow = ?1 AND state = 'skipped' AND why = ?3 AND step = ?4 AND told_at > ?7 - 86400) END WHERE flow = ?1 AND state = 'queued'", params![flow, run.n, why, step, about.0, about.1, now])?;
            return Ok((all(), rev))
        }
        let g = g.map_err(|e| anyhow!("{e}"))?;
        let mut moved = vec![run.n];
        if let Some(o) = open { c.execute("UPDATE flow_runs SET state = 'failed', ended_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![flow, o.n, now])?; moved.push(o.n); }
        (run.state, run.rev, run.graph, run.dir, run.started_at) = ("open".into(), f.rev, f.graph.clone(), f.dir.clone(), now);
        c.execute("UPDATE flow_runs SET state = 'open', rev = ?3, graph = ?4, dir = ?5, started_at = ?6 WHERE flow = ?1 AND n = ?2 AND state = 'queued'", params![flow, run.n, run.rev, run.graph, run.dir, now])?;
        c.execute("UPDATE flow_steps SET step = ?3, since = ?4, begun_at = ?4 WHERE flow = ?1 AND run = ?2", params![flow, run.n, g.steps[g.start()].id, now])?;
        let mut s = crate::flowstart::signal_of(&f.signal); (s.began, s.by, s.kept, s.next_at) = (Some((now, run.n)), Value::Null, None, None); if line.len() == 1 { s.why.clear(); }
        c.execute("UPDATE flows SET signal = ?2 WHERE id = ?1", params![flow, json!(s).to_string()])?;
        let mut o = Open { c, rows: flows::rows_of(c, flow, run.n)?, f, run, g, now, changed: true };
        o.settle()?;
        Ok((moved, rev))
    })?;
    for n in moved { told(app, flow, rev, Some(n)); }
    Ok(())
}
/// One look at the schedules at `now` (s).
pub async fn schedule(app: &Arc<App>, now: i64) {
    if !app.hub.loaded() { return }
    let minute = now.div_euclid(60);
    // (one more than a day ahead was written by a clock that was wrong: nothing would start until that day)
    let on: Vec<(String, String, Option<i64>)> = app.store.read(|c| { let mut st = c.prepare("SELECT id, cron, minute FROM flows WHERE enabled = 1 AND cron != '' AND (minute IS NULL OR minute < ?1 OR minute > ?1 + 1440)")?; let v = st.query_map(params![minute], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default();
    let (tz, at) = (crate::routines::owner_tz(app), chrono::DateTime::from_timestamp(now, 0).unwrap_or_default());
    for (id, cron, last) in on {
        if last > Some(minute) { let _ = app.store.tx(|c| { c.execute("UPDATE flows SET minute = ?2 WHERE id = ?1 AND minute = ?3", params![id, minute, last])?; Ok(()) }); continue }
        let done = match crate::routines::Cron::parse(&cron).and_then(|c| crate::routines::due_in(&c, tz, last.map(|l| l + 1).unwrap_or(minute), at)) {
            None => app.store.tx(|c| { c.execute("UPDATE flows SET minute = ?2 WHERE id = ?1 AND enabled = 1 AND cron = ?3 AND (minute IS NULL OR minute < ?2)", params![id, minute, cron])?; Ok(()) }),
            Some((fired, kind)) => { let held = flows::in_the_way(app, &id, true).await; start(app, &id, How::Minute { fired, looked: minute, missed: kind.is_none() }, held.as_ref().map(|h| (h.0.as_str(), h.1.as_str())), now).map(drop) }
        };
        if let Err(e) = done { tracing::warn!("workflow {id}: schedule: {e:#}"); }
    }
}

// ---- the owner's words ----

/// The answers a step takes now.
pub fn can(h: &Held, r: &Row) -> Vec<&'static str> {
    let Some(i) = h.g.at(&r.step) else { return vec![] };
    let cur = |x: usize| h.rows.iter().rfind(|r| r.step == h.g.steps[x].id);
    // there is an agent before it, and no condition asks that agent about the same answer now: it would decide by an answer that is taken back
    let free = h.g.asked_by(i).is_some_and(|a| (0..h.g.steps.len()).all(|c| c == i || h.g.asked_by(c) != Some(a) || !matches!(h.g.steps[c].kind, Kind::Condition { .. }) || !cur(c).is_some_and(|r| r.state == "queued" || h.holds_turn(c, r, 0))));
    let there = h.g.asked_by(i).and_then(cur).is_some_and(|a| !a.chat.is_empty());
    let by_words = matches!(&h.g.steps[i].kind, Kind::Condition { by, .. } if by == "words");
    match (r.state.as_str(), r.why.as_str()) {
        ("waiting", "ask") => if free { vec!["allow", "return"] } else { vec!["allow"] },
        ("waiting", "money") => vec!["more"],
        // (the rounds of its circle are used up: as many again, or on by the one way that leads out)
        ("waiting", ROUNDS) => if closes(&h.g, r).is_some_and(|k| h.g.way_out(k).is_some()) { vec!["rounds", "go"] } else { vec!["rounds"] },
        // (a condition, whatever came of its question; in a workspace that is gone there is no chat to ask in)
        ("waiting", why) if !matches!(why, "permission" | "question") => if free && there && !by_words && why != "workspace_gone" { vec!["yes", "no", "again"] } else { vec!["yes", "no"] },
        ("paused", "network" | "limit" | "cut") => vec!["retry"],
        ("failed", "workspace_gone") => vec![],
        // (what stands before it may be at work again after "Send back…": then there is nothing to begin with
        // yet)
        ("failed" | "stopped", why) if h.is_now(r) && flow::ready(&h.g, &walk_of(&h.g, &h.rows), i) == Some(true) => {
            // (a bot's chat is one for all runs: what stands last in it, when his message was never given, is the word of another one)
            let none = matches!(why, "lost" | "not_started") || h.bot_at(i).is_some() && matches!(why, "bot_gone" | "bot_old" | "not_given");
            if h.g.steps[i].kind.speaks() && !r.chat.is_empty() && !none { vec!["retry", "take"] } else { vec!["retry"] }
        }
        _ => vec![],
    }
}
/// The owner's answer to a step he saw standing since `since`; false — it is late. `usd` for `more`, `text` for `return`; `settings` — the
/// step as the scheme has it now, for `retry`.
#[allow(clippy::too_many_arguments)]
pub fn answer(app: &App, flow: &str, n: i64, id: &str, what: &str, since: i64, text: &str, usd: f64, settings: Option<&Value>, now: i64) -> Result<bool> {
    Ok(change(app, flow, n, now, |o| {
        let Some(r) = o.cur(id).filter(|r| r.since == since).cloned() else { return Ok(false) };
        if !can(&Held { f: o.f.clone(), run: o.run.clone(), g: o.g.clone(), rows: o.rows.clone() }, &r).contains(&what) { return Ok(false) }
        let i = o.g.at(id).unwrap_or(0);
        let mut t = r.clone();
        match what {
            "allow" => { (t.state, t.why) = ("done".into(), String::new()); o.go(&r, t, None) }
            "yes" | "no" => { (t.state, t.why, t.exit) = ("done".into(), "owner".into(), what.into()); t.error.clear(); o.go(&r, t, None) }
            "more" => {
                o.c.execute("UPDATE flow_runs SET more_usd = more_usd + ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![o.f.id, o.run.n, usd])?;
                (t.state, t.why) = ("queued".into(), String::new()); o.go(&r, t, None)
            }
            "rounds" => {
                let Some(k) = closes(&o.g, &r) else { return Ok(false) };
                o.more_rounds(k)?;
                (t.state, t.why, t.was) = ("done".into(), r.was.clone(), String::new()); o.go(&r, t, None)
            }
            "go" => match closes(&o.g, &r) { Some(k) => o.leave(k), None => Ok(false) },
            "again" | "return" => {
                let a = o.g.asked_by(i).unwrap_or(i);
                let was = o.cur(&o.g.steps[a].id).cloned().unwrap_or_default();
                // the answer is taken back: whoever waits for the owner's word about it is asked anew with the next one
                let asked: Vec<Row> = if what == "again" { vec![r.clone()] } else { (0..o.g.steps.len()).filter(|c| o.g.asked_by(*c) == Some(a)).filter_map(|c| o.cur(&o.g.steps[c].id)).filter(|w| w.state == "waiting" && !matches!(w.why.as_str(), "money" | "permission")).cloned().collect() };
                for w in asked { let mut t = w.clone(); t.state = "returned".into(); if !o.go(&w, t, None)? { return Ok(false) } }
                if what == "return" { o.add(a, "queued", |x| { (x.chat, x.anchor, x.remark) = (was.chat, was.anchor, text.into()); })?; } else { o.add(i, "queued", |x| { (x.chat, x.anchor) = (was.chat, was.anchor.max(r.anchor)); })?; }
                Ok(true)
            }
            "retry" => {
                if r.state == "paused" { (t.state, t.next_at) = ("failed".into(), None); if !o.go(&r, t, None)? { return Ok(false) } }
                if let Some(s) = settings { o.take_over(s)?; }
                // (the owner may have gone on in the old chat, or the pool: the new one does not begin beside it)
                o.owe(&r.chat)?;
                o.add(i, "queued", |_| ())?;
                Ok(true)
            }
            _ => Ok(false),
        }
    })?.unwrap_or(false))
}
/// "Take the answer and go on": the chat's last message is the answer. The refusal: its `why`.
pub async fn take(app: &Arc<App>, flow: &str, n: i64, id: &str, since: i64, now: i64) -> Result<(), &'static str> {
    let Some(h) = load(app, flow, n) else { return Err("late") };
    let Some((i, r)) = h.current().into_iter().find(|(_, r)| r.step == id && r.since == since).filter(|(_, r)| can(&h, r).contains(&"take")) else { return Err("late") };
    let ws = &h.f.workspace;
    // (just begun, the hub knows no workspace: that is no word of this one)
    if !app.hub.loaded() { return Err("workspace_away") }
    if !flowchat::up(app, ws).await { return Err("workspace_stopped") }
    let off = |why: Off| match why { Off::Gone => "lost", Off::No(_) => "unread", _ => "workspace_away" };
    let prices = crate::api::settings_value(app).get("prices").cloned().unwrap_or(json!({}));
    let l = flowchat::look(app, ws, &r.chat, &prices).await.map_err(off)?;
    if flowchat::in_terminal(&l) || !flowchat::at_rest(&l) { return Err("busy") }
    // (what stood there when this round began — of a bot, whose chat is one for all runs: when he was given this step — was the answer of another one)
    let floor = if h.bot_at(i).is_some() { r.anchor } else { h.rows.iter().filter(|x| x.step == r.step && x.chat == r.chat && x.lap != r.lap).map(|x| x.anchor).max().unwrap_or(0) };
    let Some(said) = flowchat::last_message(app, ws, &r.chat, &l, floor.max(0) as u64).await.map_err(off)? else { return Err("busy") };
    let (body, _, exit) = answer_in(&said, h.g.question_for(i).is_some());
    if body.is_empty() && exit.is_empty() { return Err("nothing") }
    // (a bot goes on: nothing of his is stopped for that; and his word that he has nothing to add is none to pass on)
    let bot = h.bot_at(i).is_some();
    let (body, why) = if bot && crate::roomtext::quiet(&body) { (String::new(), QUIET) } else { (body, "owner") };
    if !bot { flowchat::halt(app, ws, &r.chat).await.map_err(off)?; }
    let cost = flowchat::cost_of(&prices, &l.info);
    step(app, &h, &r, now, |o, cur| {
        let mut t = cur.clone();
        // (the way is the one this message takes: the one that fell may have answered otherwise. A turn that was cut stays unknown in the sum)
        (t.state, t.why, t.anchor, t.exit) = ("done".into(), why.into(), l.last_seq as i64, exit.into()); t.error.clear();
        // (a try that never came to say its message has not looked at the bill)
        let base = if cur.stage < 2 { paid(&o.rows, &cur) } else { cur.base_usd };
        if !bot { (t.cost_usd, t.approx, t.unpriced) = ((cost.usd - base).max(cur.cost_usd), cur.approx || cost.approx, cur.unpriced || cost.unpriced); }
        o.go(&cur, t, Some(&body))
    }).then_some(()).ok_or("late")
}
/// "Stop", "Close the run": what goes on is stopped with the run, its chats are owed a stop. False — it was over already.
pub fn stop(app: &App, flow: &str, n: i64, now: i64) -> Result<bool> {
    let rev = app.store.tx(|c| { let Some(f) = flows::flow_of(c, flow)? else { return Ok(None) }; Ok(close(c, &f, n, now, None)?.then_some(f.rev)) })?;
    if let Some(rev) = rev { told(app, flow, rev, Some(n)); }
    Ok(rev.is_some())
}
/// … `why` — by itself: the reason, and the step it is about; the owner is to be told then. Without it he ends the run himself.
fn close(c: &Connection, f: &Flow, n: i64, now: i64, why: Option<(&str, &flow::Step)>) -> Result<bool> {
    let Some(run) = flows::run_of(c, &f.id, n)?.filter(|r| matches!(r.state.as_str(), "open" | "queued")) else { return Ok(false) };
    // (a request in line: it never begins)
    if run.state == "queued" { c.execute("UPDATE flow_runs SET state = 'stopped', ended_at = ?3, told_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'queued'", params![f.id, n, now])?; return Ok(true) }
    let failed = match flows::read_graph(&run.graph) { Ok(g) => state_of(&g, &flows::rows_of(c, &f.id, n)?).0 == flow::State::Failed, Err(_) => true };
    c.execute("UPDATE flow_chats SET stop = 1 WHERE workspace = ?3 AND chat IN (SELECT chat FROM flow_steps WHERE flow = ?1 AND run = ?2 AND chat != '' AND state IN ('queued', 'working', 'waiting', 'paused'))", params![f.id, n, f.workspace])?;
    if let Ok(g) = flows::read_graph(&run.graph) { for r in flows::rows_of(c, &f.id, n)? { flowbot::halt_in(c, f, &run, &g, &r, now)?; } }
    // (a turn cut in the middle has cost what nobody says: `in_turn`)
    c.execute("UPDATE flow_steps SET unpriced = 1 WHERE flow = ?1 AND run = ?2 AND chat != '' AND stage = 2 AND (state = 'working' OR state = 'waiting' AND why = 'permission' OR state = 'paused' AND why IN ('workspace_stopped', 'workspace_away'))", params![f.id, n])?;
    c.execute("UPDATE flow_steps SET state = 'stopped', why = '', error = '', next_at = NULL, since = MAX(?3, since + 1) WHERE flow = ?1 AND run = ?2 AND state IN ('queued', 'working', 'waiting', 'paused')", params![f.id, n, now])?;
    if let Some((why, s)) = why { c.execute("UPDATE flow_runs SET state = 'stopped', why = ?4, step = ?5, step_name = ?6, step_kind = ?7, ended_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![f.id, n, now, why, s.id, s.name, flows::kind_word(&s.kind)])?; return Ok(true) }
    // (the owner ends it himself: he knows what fell in it — `notices`)
    c.execute("UPDATE flow_runs SET state = ?4, ended_at = ?3, told_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'open'", params![f.id, n, now, if failed { "failed" } else { "stopped" }])?;
    Ok(true)
}
/// The workflow goes with its runs; an open one is stopped first. Its chats stay known until they are cleaned up: silent, hidden, stopped. False — it
/// was gone.
pub fn remove(app: &App, flow: &str) -> Result<bool> {
    // (by its id alone: a record that does not read can be deleted too)
    let gone = app.store.tx(|c| {
        if let Some(f) = flows::flow_of(c, flow)? { for run in flows::runs_of(c, "flow = ?1 AND state = 'open'", &[&flow]).unwrap_or_default() { if let Ok(g) = flows::read_graph(&run.graph) { for r in flows::rows_of(c, flow, run.n).unwrap_or_default() { flowbot::halt_in(c, &f, &run, &g, &r, chrono::Utc::now().timestamp())?; } } } }
        c.execute("UPDATE flow_chats SET stop = 1 WHERE flow = ?1 AND chat IN (SELECT chat FROM flow_steps WHERE flow = ?1 AND chat != '' AND state IN ('queued', 'working', 'waiting', 'paused'))", params![flow])?;
        for t in ["DELETE FROM flow_steps WHERE flow = ?1", "DELETE FROM flow_runs WHERE flow = ?1"] { c.execute(t, params![flow])?; }
        Ok(c.execute("DELETE FROM flows WHERE id = ?1", params![flow])? > 0)
    })?;
    if gone { told(app, flow, 0, None); }
    Ok(gone)
}
/// A moment on the owner's clock: the hour, with the day when it is not today.
fn clock(app: &App, at: i64, now: i64) -> String {
    let tz = crate::routines::owner_tz(app);
    let on = |t: i64| crate::routines::wall(tz, chrono::DateTime::from_timestamp(t, 0).unwrap_or_default());
    on(at).format(if on(at).date() == on(now).date() { "%H:%M" } else { "%d.%m %H:%M" }).to_string()
}
/// Whether the owner is to be told at `now` of a step that waits since `since`: at once, after twelve hours, then daily.
pub fn tell_again(since: i64, told: Option<i64>, now: i64) -> bool { match told { None => true, Some(t) if t < since + 43_200 => now >= since + 43_200, Some(t) => now - t >= 86_400 } }

// ---- the loop ----

/// The loop of the workflows, for as long as the service lives. Before it, at once: the marks of the chats, so that the first records the hub takes in are
/// marked already (main.rs calls this before `hub::start`).
pub fn serve(app: &Arc<App>) {
    let marks: Vec<(String, String, Value)> = app.store.read(|c| {
        let mut st = c.prepare("SELECT workspace, chat, flow, run, step FROM flow_chats")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, json!({ "flow": r.get::<_, String>(2)?, "run": r.get::<_, i64>(3)?, "step": r.get::<_, String>(4)? }))))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }).unwrap_or_default();
    for (ws, chat, mark) in marks { app.hub.flow_chat(&ws, &chat, Some(mark)); }
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            let woken = tokio::select! { _ = app.runs.flows.wake.notified() => true, _ = tokio::time::sleep(EVERY) => false };
            // (until the hub has the list of the workspaces nothing is known of any)
            if app.hub.loaded() { pass(&app, chrono::Utc::now().timestamp()); }
            if woken { crate::hub::refresh_derived(app.clone()); }
            // presses that come together are one look
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
}
/// The chat of a step came to rest, or asks for something: its run is looked at now (hub.rs).
pub fn wake(app: &App) { app.runs.flows.wake.notify_one(); }

/// One look at everything: a task for each open run, for the schedules, the stops owed, the notices; once an hour the clean-up.
fn pass(app: &Arc<App>, now: i64) {
    let open = open_runs(app);
    app.runs.flows.seen.lock().unwrap_or_else(|p| p.into_inner()).retain(|k, _| open.iter().any(|(f, n)| k.starts_with(&format!("{f}/{n}/"))));
    for (f, n) in open { let a = app.clone(); once(app, &format!("{f}/{n}"), async move { advance(&a, &f, n, now).await }); }
    let a = app.clone(); once(app, "schedule", async move { schedule(&a, now).await });
    let a = app.clone(); once(app, "events", async move { crate::flowstart::look(&a, now).await });
    let a = app.clone(); once(app, "line", async move { crate::flowstart::promote(&a, now).await });
    let a = app.clone(); once(app, "stops", async move { stops(&a, now).await });
    let a = app.clone(); once(app, "notices", async move { notices(&a, now).await });
    let a = app.clone(); if now % 3600 < 15 { once(app, "sweep", async move { sweep(&a, now).await }); }
}
pub fn open_runs(app: &App) -> Vec<(String, i64)> {
    app.store.read(|c| { let mut st = c.prepare("SELECT flow, n FROM flow_runs WHERE state = 'open'")?; let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default()
}
/// `work` in a task of its own, never two of one name at once: asked for meanwhile, it is looked at again as soon as this one is over.
fn once(app: &Arc<App>, name: &str, work: impl std::future::Future<Output = ()> + Send + 'static) {
    struct Free(Arc<App>, String);
    impl Drop for Free { fn drop(&mut self) { if self.0.runs.flows.busy.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1) == Some(true) { wake(&self.0); } } }
    {
        let mut busy = app.runs.flows.busy.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(again) = busy.get_mut(name) { *again = true; return }
        busy.insert(name.to_string(), false);
    }
    let free = Free(app.clone(), name.to_string());
    tokio::spawn(async move { let _free = free; work.await });
}

/// What the owner is to be told and was not: a step that waits for his word (at once, after twelve hours, then daily; a request for a permission is told by its chat as any, and only reminded of here), a step that
/// fell — also in a run that a newer one has closed since —, a start that was skipped. The moment is written when a device has taken it: a service that dies between the two tells it once more, under the same tag.
pub async fn notices(app: &Arc<App>, now: i64) {
    let link = |f: &str, n: i64, step: &str| format!("/agents/?section=bots&flow={f}&run={n}{}", if step.is_empty() { String::new() } else { format!("&step={step}") });
    let over: Vec<(String, i64)> = app.store.read(|c| { let mut st = c.prepare("SELECT flow, n FROM flow_runs WHERE state = 'failed' AND told_at IS NULL")?; let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default();
    for (flow, n, state) in open_runs(app).into_iter().map(|(f, n)| (f, n, "open")).chain(over.into_iter().map(|(f, n)| (f, n, "failed"))) {
        let (held, mut all) = (load_as(app, &flow, n, state), true);
        for (h, i, r) in held.iter().flat_map(|h| h.lasts().into_iter().map(move |(i, r)| (h, i, r))) {
            // (his question is told by the bot, as any of his: push.rs)
            let asks = matches!(r.why.as_str(), "permission" | "question");
            let waits = r.state == "waiting" && (!asks || now >= r.since + 43_200);
            if !(waits && tell_again(r.since, r.told_at, now) || r.state == "failed" && r.told_at.is_none()) { continue }
            // (behind the look at what there is to tell: it reads the settings, and runs may stand told for days)
            let day = crate::routines::day_start(crate::routines::owner_tz(app), chrono::DateTime::from_timestamp(now, 0).unwrap_or_default());
            let step = flows::name_of(&h.g.steps[i]);
            let about = flowtext::About { workspace: &h.f.workspace, step, error: &r.error, money: if r.why == "money" { money_of(app, &h, day) } else { None }, rounds: if r.why == ROUNDS { closes(&h.g, &r).map(|k| used(&ring(&h.run, &h.g, &h.rows, k))) } else { None } };
            let (kind, title, body) = if waits {
                let since = (asks || r.told_at.is_some()).then(|| clock(app, r.since, now));
                let body = match &h.g.steps[i].kind { Kind::Ask { question } if !question.trim().is_empty() => question.trim().to_string(), Kind::Ask { .. } => t!("Go on?").into(), _ => flowtext::waits(&r.why, &about) };
                ("flow_ask", match since { Some(t) => t!("{}: waiting for you since {t}", h.f.name), None => t!("{}: waiting for you", h.f.name) }, body)
            } else { ("flow", t!("{}: the step “{step}” failed", h.f.name), flowtext::fell(&r.why, &about)) };
            let push = json!({ "kind": kind, "title": title, "body": body, "tag": format!("flow-{flow}-{n}-{}", r.step), "renotify": true, "flow": flow, "run": n, "step": r.step, "url": link(&flow, n, &r.step) });
            all &= tell(app, &format!("{flow}/{n}/{}/{}", r.step, r.since), push, now, || app.store.tx(|c| { c.execute("UPDATE flow_steps SET told_at = ?6 WHERE flow = ?1 AND run = ?2 AND step = ?3 AND attempt = ?4 AND since = ?5", params![flow, n, r.step, r.attempt, r.since, now])?; Ok(()) })).await;
        }
        if state == "failed" && all { let _ = app.store.tx(|c| { c.execute("UPDATE flow_runs SET told_at = ?3 WHERE flow = ?1 AND n = ?2 AND state = 'failed'", params![flow, n, now])?; Ok(()) }); }
    }
    // … a run that was stopped by itself: the rounds of a circle were used up, and the scheme says so
    for r in app.store.read(|c| flows::runs_of(c, "state = 'stopped' AND why != '' AND told_at IS NULL", &[])).unwrap_or_default() {
        let Some(h) = load_as(app, &r.flow, r.n, "stopped") else { continue };
        let ring = h.g.circles.iter().position(|c| h.g.steps[c.from].id == r.step).map(|k| used(&ring(&h.run, &h.g, &h.rows, k)));
        let body = flowtext::ended(&r.why, &flowtext::About { workspace: &h.f.workspace, step: flows::called(&r.step_name, &r.step_kind), rounds: ring, ..Default::default() });
        let push = json!({ "kind": "flow", "title": t!("{}: the run was stopped", h.f.name), "body": body, "tag": format!("flow-{}-{}", r.flow, r.n), "renotify": true, "flow": r.flow, "run": r.n, "step": r.step, "url": link(&r.flow, r.n, &r.step) });
        tell(app, &format!("{}/{}/stopped", r.flow, r.n), push, now, || app.store.tx(|c| { c.execute("UPDATE flow_runs SET told_at = ?3 WHERE flow = ?1 AND n = ?2 AND told_at IS NULL", params![r.flow, r.n, now])?; Ok(()) })).await;
    }
    for r in app.store.read(|c| flows::runs_of(c, "state = 'skipped' AND told_at IS NULL", &[])).unwrap_or_default() {
        let Ok(Some(f)) = app.store.read(|c| flows::flow_of(c, &r.flow)) else { continue };
        let body = flowtext::skipped(&r.why, &flowtext::About { workspace: &f.workspace, step: flows::called(&r.step_name, &r.step_kind), ..Default::default() });
        let push = json!({ "kind": "flow", "title": t!("{}: the run was skipped", f.name), "body": body, "tag": format!("flow-{}", r.flow), "renotify": true, "flow": r.flow, "run": r.n, "step": r.step, "url": link(&r.flow, r.n, "") });
        tell(app, &format!("{}/{}", r.flow, r.n), push, now, || app.store.tx(|c| { c.execute("UPDATE flow_runs SET told_at = ?3 WHERE flow = ?1 AND n = ?2 AND told_at IS NULL", params![r.flow, r.n, now])?; Ok(()) })).await;
    }
}
/// One notice, and the note that it was taken. False — it was not, or not written down: it is tried again.
async fn tell(app: &App, key: &str, push: Value, now: i64, wrote: impl FnOnce() -> Result<()>) -> bool {
    let later = || app.runs.flows.later.lock().unwrap_or_else(|p| p.into_inner());
    if later().get(key).is_some_and(|t| now < *t) { return false }
    // (not taken, or taken and not written down — a full disk: in ten minutes, not at every look)
    later().insert(key.into(), now + TELL_AGAIN_SECS);
    if !crate::push::flow(app, push).await { return false }
    match wrote() { Ok(()) => { later().remove(key); true } Err(e) => { tracing::warn!("workflow: the mark of the notice {key}: {e:#}"); false } }
}
/// The sum a step asks for: what was spent, the limit with what was added, what one more of it comes to.
pub fn money_of(app: &App, h: &Held, day: i64) -> Option<flow::Money> { app.store.read(|c| spent(c, &h.f, &h.run, &h.rows, day)).ok().flatten() }

/// The chats of steps over their age or number go, with their journals, and those whose run is gone, for nothing leads to them any more: never one of an open run, one somebody uses now, or one the owner has written in,
/// and only while their workspace runs. The answers stay in the rows. One he has written in stays with its step; without a run it goes from the workflow, and is a chat like any other in the lists.
pub async fn sweep(app: &Arc<App>, now: i64) {
    let due: Vec<(String, String, bool, bool)> = app.store.read(|c| {
        let mut st = c.prepare("SELECT workspace, chat, kept, alone FROM (SELECT k.*, ROW_NUMBER() OVER (PARTITION BY k.workspace ORDER BY k.made_at DESC, k.chat) AS nr, r.n IS NULL AS alone, COALESCE(r.state, '') AS state
            FROM flow_chats k LEFT JOIN flow_runs r ON r.flow = k.flow AND r.n = k.run) WHERE (made_at < ?1 OR nr > ?2 OR alone) AND state != 'open' ORDER BY made_at")?;
        let v = st.query_map(params![now - CHATS_DAYS * 86_400, CHATS_KEEP], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }).unwrap_or_default();
    let (up, mut silent, mut gone) = (app.hub.running(), HashSet::new(), 0);
    for (ws, chat, kept, alone) in due {
        // (so many in an hour, and those that stay are not among them, or they would take every hour's portion)
        if gone == 200 { break }
        let mut his = kept && alone;
        if app.hub.known(&ws) && !his {
            // (one kept for the owner's words is looked at again only when the hub has it no more: he may have deleted it himself)
            if !up.contains(&ws) || silent.contains(&ws) || kept && (!app.hub.listening(&ws) || app.hub.record_of(&ws, &chat).is_some()) { continue }
            match flowchat::look(app, &ws, &chat, &json!({})).await {
                // (one with a process, or in the terminal: the owner is in it)
                Ok(l) if kept || l.alive || flowchat::in_terminal(&l) => continue,
                Ok(l) => match flowchat::written_in(app, &ws, &chat, &l).await {
                    Ok(false) => {}
                    Ok(true) if alone => his = true,
                    Ok(true) => { let _ = app.store.tx(|c| { c.execute("UPDATE flow_chats SET kept = 1 WHERE workspace = ?1 AND chat = ?2", params![ws, chat])?; Ok(()) }); continue }
                    // (a journal that does not read may have his words in it)
                    Err(_) => continue,
                },
                Err(Off::Gone) => {}
                Err(Off::No(_)) => continue,
                Err(_) => { silent.insert(ws); continue }
            }
            if !his && (flowchat::remove(app, &ws, &chat).await.is_err() || flowchat::look(app, &ws, &chat, &json!({})).await.err() != Some(Off::Gone)) { continue }
        }
        if his { app.hub.flow_chat(&ws, &chat, None); }
        gone += 1;
        let _ = app.store.tx(|c| {
            c.execute("UPDATE flow_steps SET chat = '' WHERE chat = ?2 AND (flow, run) IN (SELECT flow, run FROM flow_chats WHERE workspace = ?1 AND chat = ?2)", params![ws, chat])?;
            c.execute("DELETE FROM flow_chats WHERE workspace = ?1 AND chat = ?2", params![ws, chat])?;
            Ok(())
        });
    }
}
