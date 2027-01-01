//! The schedule of a room: what is posted into it by the clock, whom it asks, when it is skipped, how a quiet run is folded.
//!
//! A schedule is a job of the table `bot_jobs` that has a room: the owner's (`made_by` `owner`, no bot), or one a bot has set there at his word (`made_by` `bot`). A **run** is a line of the feed and an ordinary request behind it: the owner's
//! schedule speaks in his name (kind `owner` with `data.job`), a bot's as that bot's own job (kind `job`: a page he has read could plant tomorrow's order, and a bot's text is never the owner's word).
//!
//! **Once, or not at all.** The minute, the line, the request, its turns and the row of the history are one change (`go`), and the line's `rid` — `job:<job>:<minute of the epoch>` — is there once. While something is in the way nothing is
//! written: the minute stays as it was, and the next tick (15 s) looks at the same one until its time is over — half the period, two minutes to two hours; seven days of one that fires once —; then the minute is handled with a skip that says
//! why. Why it waited is kept in memory alone: after a restart in that time the history says that the server was down. What goes once waits for days: from the second hour on the owner is told what it waits for (`held_up`), by the rule of the skips.
//!
//! **Silence.** Whom the run has asked may have nothing to say (`of_turn`): nobody has — its line turns grey, and the next quiet run of the same job goes into it (`settle`).
use crate::botinbox::Said as No;
use crate::botjobs::{self, local, Job, JobRun};
use crate::bots::{self, Bot};
use crate::roomapi::{self, bad, body_of, lost, no, nobody, not_ready, store, usd, Body, R};
use crate::roomrules::{self as rules, State as St, OWNER};
use crate::roomrun::{self, End, Handed};
use crate::rooms::{self, Line, Req, Room, Row};
use crate::App;
use anyhow::Result;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono_tz::Tz;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

/// The part is there: the health names it, its routes answer, the clock posts, and what a bot asks for in a room at the owner's word is the room's. (False: everything of a room's schedule is as if it had never been — no route, no run, a bot's
/// job goes to his main chat —, and what the table has of it sleeps.)
pub const READY: bool = true;
/// The schedules of a room, the owner's and the bots' together: those that are switched off count, those that are over do not.
pub const JOBS_MAX: i64 = 10;
const RUNS: i64 = 50;
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// So long behind the last line of a request of his own the owner reads, or writes the next one.
const HIS_MS: i64 = 120_000;
/// No schedule waits longer than this; what goes once has waited so long: he is told.
const LONG_MS: i64 = 2 * HOUR_MS;
/// One push a day of the runs a room has skipped (a tick comes a few seconds sooner than the one of yesterday), and of a schedule that fails (its turn ends sooner or later).
const TOLD_MS: i64 = DAY_MS - 15 * MINUTE_MS;
const FAILS_MS: i64 = DAY_MS - HOUR_MS;

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }

// ---- what the work of the rooms asks ----

/// A run a bot answers now: line `n` of the feed; `bot` — a job of his own, else the owner's schedule, whose text goes behind the fence and not from here. `when` — the five fields of the schedule, or the moment of one that fires once; `set_at`,
/// `now` and that moment are the owner's clock, `2026-12-31 18:00` (botjobs.rs `local`), whose zone is `zone` (empty — nobody has set one). The words and the marks round all this are roomtext.rs `jobs::due`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Due { pub n: i64, pub bot: bool, pub id: i64, pub name: String, pub text: String, pub when: String, pub set_at: String, pub zone: String, pub now: String }
#[derive(Debug, Default)]
pub struct Run { pub due: Vec<Due>, pub hush: bool }
/// The runs among the lines turn `t` answers (`mine`: the owner's messages and the jobs), and whether he may keep silent: whom the run has asked, the lead too, with the word that comes back to him as well — not one who answers a message of
/// the owner's hand now, nor one a colleague has called: somebody waits for his words.
pub fn of_turn(c: &Connection, q: &Req, t: &Row, mine: &[Line], tz: Option<Tz>, now: i64) -> Result<Run> {
    let zone = tz.map(|z| z.name().to_string()).unwrap_or_default();
    let due = mine.iter().filter(|l| l.data["job"].is_object()).map(|l| {
        let (j, s) = (&l.data["job"], |k: &str| l.data["job"][k].as_str().unwrap_or("").to_string());
        let when = Some(s("cron")).filter(|c| !c.is_empty()).unwrap_or_else(|| local(tz, j["due"].as_i64().unwrap_or(0) * 1000));
        Due { n: l.n, bot: l.kind == "job", id: j["id"].as_i64().unwrap_or(0), name: s("name"), text: l.text.clone(), when, set_at: local(tz, l.data["set"].as_i64().unwrap_or(l.at)), zone: zone.clone(), now: local(tz, now) }
    }).collect();
    let his = mine.iter().any(|l| l.data["job"].is_null());
    let hush = q.job.is_some() && !his && line_of(c, q.id)?.is_some_and(|l| l.asked.contains(&t.bot)) && {
        // (q has him given this turn already: what he was asked since his last one here is his to answer)
        let seen = q.q.turns.iter().filter(|x| x.bot == t.bot && x.id != t.id).filter_map(|x| x.upto).max().unwrap_or(0);
        let upto = q.q.turns.iter().find(|x| x.id == t.id).and_then(|x| x.upto).unwrap_or(i64::MAX);
        !q.q.asks.iter().any(|a| a.to == t.bot && a.row > seen && a.row <= upto)
    };
    Ok(Run { due, hush })
}
/// The adapter has declined the first turn of a run (his budget of the day is known to it alone), or it was taken back (`let_go`: the row of the run has the word): the run is skipped with that word, its line is hidden, nobody is told of its end.
pub fn declined(c: &Connection, r: &Room, q: &mut Req, t: &Row, end: &End, now: i64) -> Result<bool> {
    let Some(job) = q.job.filter(|_| q.q.turns.len() == 1) else { return Ok(false) };
    // (what he has handed in is in the feed, or comes there with this end: that is an answer, whatever has held him since)
    if crate::roomfiles::any(c, t.id)? || came(c, q.id)?.is_some_and(|x| x.answered) { return Ok(false) }
    let run = botjobs_runs(c, "job = ?1 AND request = ?2", &[&job, &q.id])?.pop();
    let why = match end.how.as_str() {
        "paused" | "stop_all" => "paused", "budget" => "budget", "spending" => "spending",
        // (he has answered after all: that is an answer)
        "answered" => return Ok(false),
        _ => match run.as_ref().and_then(|x| x.kind.as_deref()).filter(|_| t.stop.as_deref() == Some(rooms::HALT_WAY)) { Some("paused") => "paused", Some(_) => YOU, None => return Ok(false) },
    };
    c.execute("UPDATE room_feed SET hid = 1 WHERE request = ?1 AND rid LIKE 'job:%'", [q.id])?;
    q.told = 2;
    let (Some(run), Some(j)) = (run, job_in(c, job)?) else { return Ok(true) };
    // (of one that fires once the time is not over by that: it is tried again in an hour, under the same number. Unless it had gone before: this was a press by hand)
    let went = |at: i64| -> Result<bool> { Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM room_feed WHERE room = ?1 AND rid = ?2 AND request != ?3)", params![r.id, format!("job:{job}:{}", at.div_euclid(MINUTE_MS)), q.id], |x| x.get(0))?) };
    let again = match j.at.filter(|at| j.cron.is_none() && j.done && now - at < botjobs::EXPIRE_MS) { Some(at) if !went(at)? => Some(at), _ => None };
    if let Some(at) = again {
        c.execute("UPDATE bot_jobs SET done = 0, retry_at = ?2 WHERE id = ?1", params![job, now + HOUR_MS.min(at + botjobs::EXPIRE_MS - now)])?;
        c.execute("UPDATE room_feed SET rid = rid || ':' || n WHERE request = ?1 AND rid LIKE 'job:%'", [q.id])?;
    }
    c.execute("DELETE FROM bot_job_runs WHERE id = ?1", [run.id])?;
    c.execute(&format!("UPDATE bot_jobs SET last_run = (SELECT MAX(id) FROM bot_job_runs WHERE job = ?1 AND {SHOWN}) WHERE id = ?1"), [job])?;
    skipped(c, &r.id, &j, run.due.unwrap_or(run.at), &run.how, why, 0, now)?;
    Ok(true)
}
/// Request `q` is over and not told — the newest of its room, or a run before it. True — nothing is told now: nobody had anything to say, and the run is folded (`q.told` is 2 then, and saved), or one who is late may still say something.
pub fn settle(c: &Connection, r: &Room, q: &mut Req, now: i64) -> Result<bool> {
    let Some(job) = q.job.filter(|_| q.q.state == St::Over) else { return Ok(false) };
    let Some(x) = came(c, q.id)? else { return Ok(false) };
    if x.in_time { return Ok(false) }
    if x.going { return Ok(true) }
    // (a late answer was told when it came: roomrun.rs `tell_late`)
    if !x.answered {
        if !x.silent() { return Ok(false) }
        fold(c, r, q.id)?;
    }
    c.execute("UPDATE bot_jobs SET fail_told_at = NULL WHERE id = ?1", [job])?;
    q.told = 2;
    rooms::save(c, q, now)?;
    Ok(true)
}
/// Nobody had anything to say in run `request`: its line is grey, and the notes that say so of each bot are hidden. Between it and another quiet run of the same job stand grey and hidden lines alone — the two are one: the first line's number
/// grows, the other is hidden, and remembers where it went (`into`). (A run may end behind a later one: somebody was late.)
fn fold(c: &Connection, r: &Room, request: i64) -> Result<()> {
    let Some(l) = line_of(c, request)? else { return Ok(()) };
    let (id, due) = (l.data["job"]["id"].as_i64(), l.data["job"]["due"].as_i64().unwrap_or(l.at / 1000));
    c.execute("UPDATE room_feed SET hid = 1 WHERE request = ?1 AND kind = 'note' AND json_extract(data, '$.code') IN ('quiet', 'waits')", [request])?;
    c.execute("UPDATE room_feed SET data = json_set(data, '$.quiet', json(?3)) WHERE room = ?1 AND n = ?2", params![r.id, l.n, json!({ "times": 1, "last": due }).to_string()])?;
    let beside = |cond: &str| -> Result<Option<Line>> { Ok(rooms::lines(c, &format!("room = ?1 AND n {cond} LIMIT 40"), &[&r.id, &l.n])?.into_iter().take_while(|x| x.data["quiet"].is_object()).find(|x| x.data["job"]["id"].as_i64() == id)) };
    let q = |x: &Line, k: &str| x.data["quiet"][k].as_i64().unwrap_or(0);
    let (before, after) = (beside("< ?2 ORDER BY n DESC")?, beside("> ?2 ORDER BY n")?);
    let first = before.as_ref().map_or(l.n, |x| x.n);
    let (times, last) = before.iter().chain(&after).fold((1, due), |(t, d), x| (t + q(x, "times"), d.max(q(x, "last"))));
    for n in [l.n].into_iter().chain(after.map(|x| x.n)).filter(|n| *n != first) { c.execute("UPDATE room_feed SET hid = 1, data = json_set(data, '$.into', ?3) WHERE room = ?1 AND (n = ?2 OR json_extract(data, '$.into') = ?2)", params![r.id, n, first])?; }
    c.execute("UPDATE room_feed SET data = json_set(data, '$.quiet.times', ?3, '$.quiet.last', ?4) WHERE room = ?1 AND n = ?2", params![r.id, first, times, last])?;
    Ok(())
}
/// Whether the end of request `q` is told: a schedule that fails again and again is told once a day, until a run of it goes well; a job whose bot was asked to tell nobody of its end (`result_to` `none`) never. One that stands, or can only
/// wait, says so as any.
pub fn loud(app: &App, q: &Req, answered: bool, now: i64) -> bool {
    let Some(job) = q.job.filter(|_| q.q.state == St::Over) else { return true };
    let Some(j) = app.store.jobs("id = ?1", &[&job]).ok().and_then(|mut v| v.pop()) else { return true };
    let first = if answered { let _ = app.store.jobs_exec("UPDATE bot_jobs SET fail_told_at = NULL WHERE id = ?1", &[&job]); true } else { app.store.jobs_exec("UPDATE bot_jobs SET fail_told_at = ?2 WHERE id = ?1 AND (fail_told_at IS NULL OR fail_told_at <= ?3 OR fail_told_at > ?2)", &[&job, &now, &(now - FAILS_MS)]).unwrap_or(1) > 0 };
    first && j.result_to != "none"
}
/// Request `request` is a run whose end is told to nobody, a late word of it neither: the bot who has set the job was asked so (`result_to` `none`), and the owner has not written in it.
pub(crate) fn for_nobody(app: &App, request: i64) -> bool { app.store.read(|c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM room_requests q JOIN bot_jobs j ON j.id = q.job WHERE q.id = ?1 AND j.result_to = 'none')", [request], |r| r.get(0))?)).unwrap_or(false) }
/// Turn `t` is about to be given in chat `chat`, which has `works` at work (roomrun.rs `at_work`): whose each of them is — of the turn before it there, or of an earlier one, as that has it (`Row::owes`).
pub(crate) fn owes(c: &Connection, t: &Row, chat: &str, works: &[String]) -> Result<Value> {
    let Some(was) = rooms::rows(c, "room = ?1 AND bot = ?2 AND chat = ?3 AND given_at IS NOT NULL AND id != ?4 ORDER BY id DESC LIMIT 1", &[&t.room, &t.bot, &chat, &t.id])?.pop() else { return Ok(json!({})) };
    Ok(Value::Object(works.iter().map(|w| (w.clone(), was.owes.get(w).cloned().unwrap_or(json!(was.id)))).collect()))
}
/// Whose a word of a bot is, or a file he hands in, that comes out of no turn of the room (`turns` — those he was given till then, the oldest first; `works` — what his chat has at work now): of the last one — but a run of a schedule comes between the owner's
/// question and what he has promised for it, every hour, and has promised nothing. So behind a run it is of what was at work before that and is not any more: of the owner's own question first, for that he waits for.
pub(crate) fn whose<'a>(c: &Connection, turns: &[&'a Row], works: &[String]) -> Result<Option<&'a Row>> {
    let Some(last) = turns.last() else { return Ok(None) };
    let run = |t: &Row| -> Result<bool> { Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM room_requests WHERE id = ?1 AND job IS NOT NULL)", [t.request], |r| r.get(0))?) };
    if !run(last)? { return Ok(Some(last)) }
    let mut of: Option<(bool, &'a Row)> = None;
    for n in last.owes.as_object().into_iter().flatten().filter(|(w, _)| !works.contains(w)).filter_map(|(_, t)| t.as_i64()) {
        if let Some(t) = turns.iter().find(|t| t.id == n) { let x = (!run(t)?, *t); if of.is_none_or(|y| (y.0, y.1.id) < (x.0, x.1.id)) { of = Some(x); } }
    }
    Ok(Some(of.map_or(last, |x| x.1)))
}
/// `live.jobs` and `jobs` of a row.
pub fn live(c: &Connection, r: &Room, tz: Option<Tz>, now: i64) -> Result<Value> {
    let (all, here) = (jobs(c, "room = ?1 AND done = 0 ORDER BY id", &[&r.id])?, r.bots());
    let on: Vec<&Job> = all.iter().filter(|j| j.enabled).collect();
    // (one that goes once and waits is due already: the row says what is to come)
    let next = on.iter().filter(|j| !held(j, &here)).filter_map(|j| next(j, tz, now)).filter(|t| *t > now).min();
    Ok(json!({ "on": on.len(), "next": next.map(|t| t / 1000), "held": on.iter().filter(|j| held(j, &here)).count(), "asleep": all.iter().filter(|j| own(j)).map(|j| j.id).collect::<Vec<_>>() }))
}
pub fn on(c: &Connection, room: &str) -> Result<i64> { Ok(c.query_row("SELECT COUNT(*) FROM bot_jobs WHERE room = ?1 AND enabled = 1 AND done = 0", [room], |r| r.get(0))?) }
/// The room is deleted: its schedule goes, with the history — none of it to a bot's main chat.
pub fn forget_room(c: &Connection, room: &str) -> Result<()> {
    c.execute("DELETE FROM bot_job_runs WHERE job IN (SELECT id FROM bot_jobs WHERE room = ?1)", [room])?;
    c.execute("DELETE FROM bot_jobs WHERE room = ?1", [room])?;
    Ok(())
}

// ---- the words for the bots ----

/// `BY_CLOCK` behind "Owner" and `news(&Said, &Line) -> String`, a line `job`, among the news; `due(&Said) -> String` before "To ask another bot…"; `HUSH` in place
/// of "Always answer this in words…", `BY_IT` before it where `due` says nothing; `opens(first, by_clock) -> &str` before each of the owner's words behind the
/// fence. They say something new once there is a run: a line with `data.job`, a line `job`, `Said::due`, `Said::hush`.
pub use crate::roomtext::jobs::{due, news, opens, BY_CLOCK, BY_IT, HUSH};

// ---- what the store has of them ----

fn jobs(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Job>> { crate::store::jobs_in(c, cond, p) }
fn job_in(c: &Connection, id: i64) -> Result<Option<Job>> { Ok(jobs(c, "id = ?1", &[&id])?.pop()) }
fn botjobs_runs(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<JobRun>> { crate::store::runs_in(c, cond, p) }
/// The rows of `bot_job_runs` that are runs: one of status `waits` is the mark of what the owner was told of a message that waits still (`held_up`).
pub(crate) const SHOWN: &str = "status != 'waits'";
/// A bot who waits for the owner's word to him: the budget of his chat is used up, or the limit of his sign-in has stopped him for good.
pub(crate) const YOU: &str = "you";
/// A bot's own still: it wakes no stopped workspace, and stands while he is not in the room.
fn own(j: &Job) -> bool { j.made_by == "bot" }
fn held(j: &Job, here: &[String]) -> bool { own(j) && !here.contains(&j.bot) }
/// When job `j` fires next after `now` (ms), if it is switched on and not over: within a year and two months — one walk of a schedule looks two months ahead. Kept until it is past: the walk looks at every minute, and a page asks at every frame.
fn next(j: &Job, tz: Option<Tz>, now: i64) -> Option<i64> {
    static KNOWN: Mutex<BTreeMap<(String, &'static str), (i64, Option<i64>)>> = Mutex::new(BTreeMap::new());
    let Some(cron) = j.cron.as_ref().filter(|_| j.enabled && !j.done) else { return botjobs::next_of(j, tz, now) };
    let key = (cron.clone(), tz.map(|z| z.name()).unwrap_or(""));
    if let Some((from, next)) = lock(&KNOWN).get(&key) { if *from <= now && next.map_or(now < from + HOUR_MS, |n| now < n) { return *next } }
    let next = (0..7).find_map(|k| botjobs::next_of(j, tz, now + k * 60 * DAY_MS));
    let mut k = lock(&KNOWN);
    if k.len() > 1_000 { k.clear(); }
    k.insert(key, (now, next));
    next
}
/// The line a run is, a hidden one too: of a run every request has one, and its first.
fn line_of(c: &Connection, request: i64) -> Result<Option<Line>> {
    let at: Option<(String, i64)> = c.prepare_cached("SELECT room, n FROM room_feed WHERE request = ?1 AND rid LIKE 'job:%' ORDER BY n LIMIT 1")?.query_row([request], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(match at { Some((room, n)) => rooms::line_at(c, &room, n)?, None => None })
}
/// What has come of a request so far: whether one of its turns is not over, who has said what — `in_time`: not late —, what it cost; `folded` — nobody had anything to say, and its line is grey.
#[derive(Debug, Default)]
struct Came { state: String, why: String, newest: bool, cost: f64, unpriced: bool, going: bool, answered: bool, in_time: bool, failed: bool, stopped: bool, quiet: bool, folded: bool, out: bool }
impl Came {
    /// It has come to its end, and nobody had anything to say, nor fell, nor was stopped.
    fn silent(&self) -> bool { self.state == "over" && self.quiet && !(self.answered || self.failed || self.stopped) }
    /// … in a word of `RoomRun.status`. (One the room stood on, and another request has come since: nobody can go on with it any more. Whom it had cut off has not kept silent: with no answer it has failed.)
    fn word(&self) -> &'static str {
        match self.state.as_str() {
            "open" => "going",
            "stopped" if self.why == rules::BY_OWNER => "stopped",
            "limit" | "stopped" if self.newest => "stands",
            _ if self.going => "going",
            _ if self.answered => "answered",
            // (whatever became of what he had left at work: a ■ that came later is of that)
            _ if self.folded => "quiet",
            _ if self.failed => "failed",
            // (… or the owner has taken out of the room whom it still waited for: that was his own hand too)
            _ if self.stopped || self.out => "stopped",
            "over" if self.quiet => "quiet",
            _ => "failed",
        }
    }
}
fn came(c: &Connection, request: i64) -> Result<Option<Came>> {
    let of = |what: &str| format!("EXISTS (SELECT 1 FROM room_feed f WHERE f.request = q.id AND {what})");
    let note = |code: &str| of(&format!("f.kind = 'note' AND json_extract(f.data, '$.code') = '{code}'"));
    let sql = format!("SELECT q.state, q.why, q.id = (SELECT MAX(x.id) FROM room_requests x WHERE x.room = q.room), q.cost, q.unpriced, EXISTS (SELECT 1 FROM room_turns t WHERE t.request = q.id AND t.state != 'done'), {}, {}, {}, {}, {}, {}, {} FROM room_requests q WHERE q.id = ?1",
        of("f.kind = 'answer'"), of("f.kind = 'answer' AND json_extract(f.data, '$.late') IS NOT 1"), note("no_answer"), note("stopped"), note("quiet"), of("f.rid LIKE 'job:%' AND (json_extract(f.data, '$.quiet') IS NOT NULL OR json_extract(f.data, '$.into') IS NOT NULL)"), note("out"));
    Ok(c.prepare_cached(&sql)?.query_row([request], |r| Ok(Came { state: r.get(0)?, why: r.get(1)?, newest: r.get(2)?, cost: r.get(3)?, unpriced: r.get(4)?, going: r.get(5)?, answered: r.get(6)?, in_time: r.get(7)?, failed: r.get(8)?, stopped: r.get(9)?, quiet: r.get(10)?, folded: r.get(11)?, out: r.get(12)? })).optional()?)
}
/// A run as the page reads it (`RoomRun`): how it ended and what it cost are the request's, and are not copied.
fn run_json(c: &Connection, r: &JobRun) -> Result<Value> {
    let v = |status: &str, why: &str, cost: f64, unpriced: bool, line: i64| json!({ "at": r.at / 1000, "due": r.due.unwrap_or(r.at) / 1000, "how": r.how, "status": status, "why": why, "cost_usd": usd(cost), "unpriced": unpriced, "line": line });
    let Some(q) = r.request.filter(|_| r.status == "posted") else {
        // (it went in a chat of the bot's: before the job came into the room, or under the service of before)
        let how = match (r.status.as_str(), r.turn.as_deref()) { ("skipped" | "expired", _) => "skipped", ("failed", _) | (_, Some("error")) => "failed", (_, Some("quiet")) => "quiet", (_, Some("stopped")) => "stopped", ("pending" | "queued" | "waiting", _) => "going", _ => "answered" };
        return Ok(v(how, if how == "skipped" { r.kind.as_deref().unwrap_or("") } else { "" }, 0.0, false, 0))
    };
    let Some(x) = came(c, q)? else { return Ok(v("failed", "", 0.0, false, 0)) };
    // (of one that was folded and has an answer since — a worker of his is done —: to that. The grey line says that there was nothing)
    let late: Option<i64> = if x.folded && x.answered { c.query_row("SELECT MIN(n) FROM room_feed WHERE request = ?1 AND kind = 'answer'", [q], |r| r.get(0))? } else { None };
    let line = match late { Some(n) => n, None => line_of(c, q)?.map(|l| l.data["into"].as_i64().unwrap_or(l.n)).unwrap_or(0) };
    Ok(v(x.word(), "", x.cost, x.unpriced, line))
}
/// The last run of a job, by what the job itself says of it: it is asked for at every tick, and ninety days of quarters are thousands of them.
fn last_of(c: &Connection, job: i64) -> Result<Option<JobRun>> { Ok(botjobs_runs(c, "id = (SELECT last_run FROM bot_jobs WHERE id = ?1)", &[&job])?.pop()) }
/// A job as the page reads it (`RoomJob`). `waits` — the run that is due and has not gone yet: for when, and what is in its way, as the clock saw it last (nothing is known in the first seconds of the service).
fn job_json(app: &App, c: &Connection, r: &Room, j: &Job, tz: Option<Tz>, now: i64) -> Result<Value> {
    let held = held(j, &r.bots());
    let run = last_of(c, j.id)?;
    let way = match j.at.filter(|at| j.cron.is_none() && *at <= now && j.retry_at.is_some_and(|t| t > now)) {
        // (the adapter has declined it: it is tried again in an hour)
        Some(at) => run.as_ref().and_then(|x| Some((at, x.kind.clone()?))),
        None => lock(&app.bots.jobs.waited).get(&j.id).filter(|(due, _)| match j.cron { Some(_) => j.minute.is_none_or(|m| m < due.div_euclid(MINUTE_MS)), None => j.at == Some(*due) }).map(|(due, w)| (*due, w.to_string())),
    };
    let waits = way.filter(|_| j.enabled && !j.done && !held).map(|(due, w)| json!({ "due": due / 1000, "why": w }));
    let last = match run { Some(x) => run_json(c, &x)?, None => Value::Null };
    let asks = match j.asks.as_str() { "lead" | "all" => json!(j.asks), list => serde_json::from_str(list).unwrap_or(json!("lead")) };
    let at = j.at.filter(|_| j.cron.is_none());
    Ok(json!({ "id": j.id, "made_by": j.made_by, "bot": j.bot, "name": j.name, "text": j.text, "asks": asks, "schedule": j.cron.clone().unwrap_or_default(), "at": at.map(|a| a / 1000), "at_local": at.map(|a| local(tz, a)).unwrap_or_default(), "enabled": j.enabled, "done": j.done,
        "held": if held { "out" } else { "" }, "next": next(j, tz, now).filter(|_| !held).map(|t| t / 1000), "waits": waits, "last": last }))
}

// ---- the clock ----

/// What a look asks outside the store, once a tick: none of it can be asked within a change.
pub(crate) struct Round { now: i64, tz: Option<Tz>, today: String, bots: Vec<Bot>, places: HashMap<String, Place>, stop: HashMap<String, bool> }
/// A workspace: it runs; a message of the owner may wake it; the core knows it no more; when it was seen stopped last.
#[derive(Clone, Copy)]
struct Place { runs: bool, wakes: bool, gone: bool, stopped: i64 }
impl Round {
    /// None — the list of the bots does not read now: of nobody is it known whether he is paused.
    fn of(app: &App, now: i64) -> Option<Round> {
        Some(Round { now, tz: crate::routines::owner_tz(app), today: roomrun::day(app, now), bots: bots::listed(app).ok()?, places: HashMap::new(), stop: HashMap::new() })
    }
    fn place(&mut self, app: &App, ws: &str) -> Place {
        let now = self.now;
        *self.places.entry(ws.to_string()).or_insert_with(|| Place { runs: app.hub.running().contains(ws), wakes: crate::botwake::public_of(app, ws, now)["on"] == true, gone: app.hub.loaded() && !app.hub.known(ws), stopped: crate::botwake::stop_of(app, ws).unwrap_or(0) })
    }
    /// The owner's day limit of spending is used up: the core is asked, once a tick, and of a run that could go alone.
    async fn stop(&mut self, app: &App, ws: &str) -> bool {
        if let Some(x) = self.stop.get(ws) { return *x }
        let x = crate::botitems::day_limit(app, ws).await.is_some();
        self.stop.insert(ws.to_string(), x);
        x
    }
}
/// A run that is due: the minute or the moment it is for (ms), whether its time is over; what is in its way — a word of the format —, or whom it asks, and whether
/// that is everybody.
struct Look { due: i64, over: bool, way: Option<&'static str>, room: Room, to: Vec<String>, all: bool }

/// The minute, or the moment, job `j` is due for at `now`, and whether its time to wait is over. `back` — when the bot who has set it came back to the room: nothing fires for the time he was away.
fn due_of(j: &Job, back: i64, tz: Option<Tz>, now: i64) -> Option<(i64, bool)> {
    let Some(cron) = &j.cron else { return j.at.filter(|at| now >= (*at).max(j.retry_at.unwrap_or(0))).map(|at| (at, now - at >= botjobs::EXPIRE_MS)) };
    let minute = now.div_euclid(MINUTE_MS);
    let last = j.minute.unwrap_or(minute - 1).max(back.div_euclid(MINUTE_MS));
    if last >= minute { return None }
    crate::routines::due_in(&crate::routines::Cron::parse(cron)?, tz, last + 1, chrono::DateTime::from_timestamp_millis(now)?).map(|(m, late)| (m * MINUTE_MS, late.is_none()))
}
/// Whom the owner's schedule asks, and whether that is everybody: the lead, all of them with the lead first, or those named who are here — nobody of them is: the
/// lead. "Everyone answers" changes nothing here.
fn whom(r: &Room, asks: &str) -> (Vec<String>, bool) {
    let here = r.bots();
    let lead = || Some(rules::to_whom(&here, &r.lead, false, &[], false).0).filter(|l| !l.is_empty()).unwrap_or_else(|| here.iter().take(1).cloned().collect());
    if asks == "all" { return rules::to_whom(&here, &r.lead, false, &[], true) }
    let named: Vec<String> = serde_json::from_str(asks).unwrap_or_default();
    let to = if named.is_empty() { vec![] } else { rules::to_whom(&here, &r.lead, false, &named, false).0 };
    (if to.is_empty() { lead() } else { to }, false)
}
/// What of the room itself is in the way of a run. A request that is open; one that stands until the owner decides — but not a run nobody but the schedule has
/// spoken in, which stands on yesterday's money or on the workspace: the new one takes its place, or after one night's restart "every day" would wait for a press;
/// with a message of his own that it had taken over (`his`) it is his matter —; the money of the day; the owner, who reads or writes. Not his ■: that was about
/// that matter.
fn room_way(c: &Connection, r: &Room, d: &Round, hand: bool) -> Result<Option<&'static str>> {
    let (q, money) = (rooms::newest(c, &r.id)?, roomrun::spent(r, &d.today));
    Ok(match &q {
        Some(q) if q.q.state == St::Open => Some("busy"),
        Some(q) if matches!(q.q.state, St::Limit | St::Stopped) && q.q.why != rules::BY_OWNER && !(q.job.is_some() && matches!(q.q.why, rules::DAY | rules::WORKSPACE) && !his(c, q)?) => Some(if q.q.why == rules::DAY && money { "money" } else { "stands" }),
        _ if money => Some("money"),
        Some(q) if !hand && q.job.is_none() => {
            let last: Option<i64> = c.query_row("SELECT at FROM room_feed WHERE room = ?1 AND hid = 0 ORDER BY n DESC LIMIT 1", [&r.id], |x| x.get(0)).optional()?;
            last.filter(|at| (0..HIS_MS).contains(&(d.now - at))).map(|_| "busy")
        }
        _ => None,
    })
}
/// Among what request `q` has left stands a message of the owner's own hand: it had waited for its bot, and the run has taken it over.
fn his(c: &Connection, q: &Req) -> Result<bool> {
    for l in q.q.left.iter().filter(|l| l.by == OWNER && l.row > 0) { if rooms::line_at(c, &q.room, l.row)?.is_some_and(|x| x.kind == "owner" && x.data["job"].is_null()) { return Ok(true) } }
    Ok(false)
}
/// Job `j` looked at, `hand` — by a press of the owner, which has no time to be over. None — it is not due, or there is nobody and nothing to post it to.
fn look(c: &Connection, d: &Round, j: &Job, hand: bool) -> Result<Option<Look>> {
    let (Some(room), Some(p)) = (rooms::room(c, &j.room)?, d.places.get(&j.workspace)) else { return Ok(None) };
    let (here, bot) = (room.bots(), |id: &str| d.bots.iter().find(|b| b.id == id));
    let out = held(j, &here);
    if p.gone || here.is_empty() || out && !hand { return Ok(None) }
    let back = if own(j) { c.query_row("SELECT joined_at FROM room_members WHERE room = ?1 AND bot = ?2", params![room.id, j.bot], |r| r.get(0)).optional()?.unwrap_or(0) } else { 0 };
    // (the one time of what a bot has set came while he was out of the room: his jobs go from the minute he is back, and this one has none any more)
    let missed = j.at.filter(|at| !hand && j.cron.is_none() && *at < back);
    let Some((due, over)) = (if hand { Some((d.now, false)) } else { missed.map(|at| (at, true)).or_else(|| due_of(j, back, d.tz, d.now)) }) else { return Ok(None) };
    let (mut to, all) = if own(j) { (vec![j.bot.clone()], false) } else { whom(&room, &j.asks) };
    let way = 'way: {
        if out || missed.is_some() { break 'way Some("out") }
        if own(j) && bot(&j.bot).is_some_and(|b| !b.requests_allowed.jobs) { break 'way Some("off") }
        to.retain(|b| !bot(b).is_some_and(|b| b.paused));
        if to.is_empty() { break 'way Some("paused") }
        if own(j) && botjobs::day_runs(c, &j.bot, d.now)? >= botjobs::DAY_RUNS { break 'way Some("day_limit") }
        if let Some(w) = room_way(c, &room, d, hand)? { break 'way Some(w) }
        // (a turn of before that is not over, or a ■ his chat has not carried out: the run goes to the others. In a workspace that does not run neither ends before it starts, and nobody is at work there: the run is to start it, and his turn
        // goes behind the end of that one — roomrun.rs `lay`)
        let at_work = rooms::rows(c, "room = ?1 AND given_at IS NOT NULL AND state != 'done'", &[&room.id])?;
        to.retain(|b| !p.runs || !at_work.iter().any(|t| t.bot == *b) && !room.member(b).is_some_and(|m| m.stop_at.is_some()));
        if to.is_empty() { break 'way Some("busy") }
        (!p.runs && (own(j) || !p.wakes)).then_some("workspace")
    };
    Ok(Some(Look { due, over, way, room, to, all }))
}
/// The minute of job `j` is handled — one that fires once is over — with run `run`.
fn handled(c: &Connection, j: &Job, over: bool, run: i64, status: &str, kind: Option<&str>, now: i64) -> Result<()> {
    c.execute("UPDATE bot_jobs SET minute = MAX(COALESCE(minute, 0), ?2), done = CASE WHEN cron IS NULL AND ?3 THEN 1 ELSE done END, retry_at = NULL, last_run = ?4, last_status = ?5, last_kind = ?6, last_at = ?7 WHERE id = ?1", params![j.id, now.div_euclid(MINUTE_MS), over, run, status, kind, now])?;
    Ok(())
}
/// A run of job `j` that goes, written: its line, a request of its own, a turn for each it asks, the row of the history, the minute. `how` — `schedule`, `at`, `now`.
fn post(c: &Connection, j: &Job, g: &Look, how: &str, rid: String, now: i64) -> Result<Handed> {
    let mut q = rooms::begin(c, &g.room.id, now)?;
    q.job = Some(j.id);
    let run = json!({ "id": j.id, "name": j.name, "due": g.due / 1000, "cron": j.cron.clone().unwrap_or_default() });
    // (`set` — when the bot has set it: the job itself may be gone by the time he reads that)
    let (kind, bot, data) = if own(j) { ("job", j.bot.clone(), json!({ "job": run, "set": j.created_at })) } else { ("owner", String::new(), json!({ "files": [], "all": g.all, "named": !matches!(j.asks.as_str(), "lead" | "all"), "job": run })) };
    let n = rooms::add(c, &g.room.id, &Line { kind: kind.into(), bot, request: q.id, rid: Some(rid), asked: g.to.clone(), text: j.text.clone(), data, at: now, ..Default::default() })?;
    if own(j) { q.q.wake(n, &j.bot); } else { q.q.say(n, &g.to, g.all); }
    let mut h = Handed::default();
    for b in &g.to { roomrun::take_over(c, &mut q, b, false, &mut h, now)?; }
    // (a run of this very job he was never given — a limit held him, and the others went on —: this one says the same, and he does it once)
    for t in q.q.turns.iter_mut() {
        let mut old = Vec::new();
        for m in t.msgs.iter().filter(|m| **m != n) { if rooms::line_at(c, &g.room.id, *m)?.is_some_and(|l| l.data["job"]["id"] == j.id) { old.push(*m); } }
        t.msgs.retain(|m| !old.contains(m));
    }
    rooms::save(c, &mut q, now)?;
    let run = crate::store::add_run(c, &run_of(j, g.due, now, how, "posted", None, Some(q.id)))?;
    handled(c, j, how != "now" || j.at.is_some_and(|at| at <= now), run, "posted", None, now)?;
    Ok(h)
}
fn run_of(j: &Job, due: i64, now: i64, how: &str, status: &str, why: Option<&str>, request: Option<i64>) -> JobRun {
    JobRun { id: 0, job: j.id, bot: j.bot.clone(), workspace: j.workspace.clone(), due: Some(due), at: now, how: how.into(), status: status.into(), kind: why.map(str::to_string), reason: why.map(|w| was(w).to_string()), inbox: None, updated_at: now, told: false, turn: None, turn_at: None, said: None, line: None, request }
}
/// Whether the owner is to hear now of a run that does not go, for `why`: of the workspace once while it stands (`stopped` — since when); of anything else that
/// waits for him, and of one that will not go any more, once a day of the room, whichever of its schedules and whatever the word. (A mark a little ahead was made
/// before the clock was set back; one further off by a clock that was wrong.)
fn owed(c: &Connection, room: &str, why: &str, stopped: i64, now: i64) -> Result<bool> {
    let heard = |cond: &str, since: i64| -> Result<bool> { Ok(c.query_row(&format!("SELECT EXISTS (SELECT 1 FROM bot_jobs j JOIN bot_job_runs r ON r.job = j.id AND r.at > ?2 WHERE j.room = ?1 AND r.status IN ('skipped', 'waits') AND r.told != 0 AND {cond} AND r.updated_at > ?3 AND r.updated_at <= ?4)"), params![room, since - 2 * DAY_MS, since, now + DAY_MS], |r| r.get(0))?) };
    Ok(match why { "workspace" => !heard("r.kind = 'workspace'", stopped)?, "stands" | "money" | "spending" | "budget" | YOU | "missed" | "expired" => !heard("r.kind != 'workspace'", now - TOLD_MS)?, _ => false })
}
/// What goes once has waited for two hours, as long as any schedule may: the owner hears what is in its way, and it goes on waiting. Nothing was skipped: the mark of it is a row no history shows (`SHOWN`), one of a job.
fn held_up(c: &Connection, j: &Job, due: i64, why: &str, stopped: i64, now: i64) -> Result<bool> {
    if !owed(c, &j.room, why, stopped, now)? { return Ok(false) }
    let had: Option<i64> = c.query_row("SELECT id FROM bot_job_runs WHERE job = ?1 AND status = 'waits' ORDER BY id DESC LIMIT 1", [j.id], |r| r.get(0)).optional()?;
    let row = match had { Some(n) => n, None => crate::store::add_run(c, &run_of(j, due, now, "at", "waits", Some(why), None))? };
    c.execute("UPDATE bot_job_runs SET told = 2, kind = ?2, at = ?3, updated_at = ?3 WHERE id = ?1", params![row, why, now])?;
    Ok(true)
}
/// The run of job `j` for `due` did not go: a row of the history, but for the same word again within 20 hours. What the owner is to hear of it (`owed`) is so from now on — `told` 2 —, and goes behind the change: `tell`.
#[allow(clippy::too_many_arguments)]
fn skipped(c: &Connection, room: &str, j: &Job, due: i64, how: &str, why: &str, stopped: i64, now: i64) -> Result<bool> {
    let prev = last_of(c, j.id)?.filter(|p| p.status == "skipped" && p.kind.as_deref() == Some(why) && (0..botjobs::SAME_SKIP_MS).contains(&(now - p.at)));
    let tell = owed(c, room, why, stopped, now)?;
    let new = prev.is_none();
    let run = match prev { Some(p) => p.id, None => crate::store::add_run(c, &run_of(j, due, now, how, "skipped", Some(why), None))? };
    c.execute("UPDATE bot_jobs SET last_run = ?2, last_status = 'skipped', last_kind = ?3, last_at = ?4 WHERE id = ?1", params![j.id, run, why, now])?;
    if tell { c.execute("UPDATE bot_job_runs SET told = 2, updated_at = ?2 WHERE id = ?1", params![run, now])?; }
    Ok(new || tell)
}

/// What a look at one job has come to.
enum Went { Nothing, /// something is in the way
    Way(&'static str), /// it went: the workspace of its room, what else moves with it
    Posted(String, Handed) }
/// Job `id` looked at once more and posted, in one change: whatever became of it since the look — another tick, a press, the owner's message — is seen here. `key` — of a press by hand.
fn go(app: &App, d: &Round, id: i64, key: Option<&str>) -> Result<Went> {
    app.store.tx(|c| {
        let Some(j) = job_in(c, id)?.filter(|j| key.is_some() || j.enabled && !j.done) else { return Ok(Went::Nothing) };
        let Some(g) = look(c, d, &j, key.is_some())?.filter(|g| !g.over) else { return Ok(Went::Nothing) };
        let rid = match key { Some(k) => format!("job:{id}:now:{k}"), None => format!("job:{id}:{}", g.due.div_euclid(MINUTE_MS)) };
        // (asked with a query of its own: a hidden line is one too)
        if c.query_row("SELECT EXISTS (SELECT 1 FROM room_feed WHERE room = ?1 AND rid = ?2)", params![j.room, rid], |r| r.get::<_, bool>(0))? {
            if key.is_none() { c.execute("UPDATE bot_jobs SET minute = MAX(COALESCE(minute, 0), ?2), done = CASE WHEN cron IS NULL THEN 1 ELSE done END WHERE id = ?1", params![id, d.now.div_euclid(MINUTE_MS)])?; }
            return Ok(Went::Nothing)
        }
        if let Some(w) = g.way { return Ok(Went::Way(w)) }
        let how = if key.is_some() { "now" } else if j.cron.is_some() { "schedule" } else { "at" };
        Ok(Went::Posted(j.workspace.clone(), post(c, &j, &g, how, rid, d.now)?))
    })
}
/// … and what comes behind the change, as behind the owner's message (roomrun.rs `say`): a death before it is mended by the next pass.
fn behind(app: &Arc<App>, room: &str, ws: &str, h: Handed, now: i64) {
    h.go(app, now);
    roomrun::changed(app, room);
    crate::hub::refresh_derived(app.clone());
    roomrun::pass(app, ws, now);
}
/// A run that can only wait for the owner's word to one bot — his pause that came behind the delivery, the budget of his chat, the end of what he goes on with by himself after a limit — would hold its room for good, and everybody's schedule there with
/// it: the clock speaks no such word. After a minute of that its turns are taken back by their numbers, as one that makes way for the owner's message (roomrun.rs `halts`); a first turn is skipped then with the word kept here (`declined`), and
/// what others have said in the run stands.
fn let_go(app: &Arc<App>, now: i64) {
    let done = app.store.tx(|c| {
        let mut moved = Vec::new();
        for q in rooms::requests(c, "state = 'open' AND job IS NOT NULL", &[])? {
            let going = rooms::rows(c, "request = ?1 AND state IN ('line', 'sent')", &[&q.id])?;
            let his = |t: &Row| t.given_at.is_some() && t.stop.is_none() && t.caller != OWNER && t.waits_since.is_some_and(|s| now - s >= MINUTE_MS) && matches!(t.waits_for.as_deref(), Some("pause" | "budget" | "stood"));
            if going.is_empty() || !going.iter().all(his) { continue }
            for t in &going { c.execute("UPDATE room_turns SET stop = ?2, moved_at = ?3 WHERE id = ?1", params![t.id, rooms::HALT_WAY, now])?; }
            c.execute("UPDATE bot_job_runs SET kind = ?2 WHERE request = ?1", params![q.id, if going.iter().all(|t| t.waits_for.as_deref() == Some("pause")) { "paused" } else { YOU }])?;
            if let Some(r) = rooms::room(c, &q.room)? { moved.push((r.workspace, r.id)); }
        }
        Ok(moved)
    });
    match done { Ok(l) => for (ws, room) in l { roomrun::changed(app, &room); roomrun::wake(app, &ws); }, Err(e) => tracing::warn!("schedule of the rooms: the run that waits for the owner alone was not taken off: {e:#}") }
}
/// One tick of the schedules of the rooms at `now` (botjobs.rs `tick`, every 15 s): what is due is posted, what is in the way waits, what has waited its time is skipped. Two at once post a minute once.
pub async fn fire(app: &Arc<App>, now: i64) {
    if !READY { return }
    let_go(app, now);
    tell(app, now);
    copies(app);
    let all = app.store.jobs("room != '' AND enabled = 1 AND done = 0 ORDER BY id", &[]).unwrap_or_else(|e| { tracing::warn!("the schedule of the rooms cannot be read: {e:#}"); vec![] });
    lock(&app.bots.jobs.waited).retain(|id, _| all.iter().any(|j| j.id == *id));
    // (right after the start nothing is known of any workspace yet)
    if all.is_empty() || !app.hub.loaded() { return }
    let Some(mut d) = Round::of(app, now) else { return };
    let (minute, mut looked, mut moved) = (now.div_euclid(MINUTE_MS), Vec::new(), false);
    for j in &all {
        let at = |m: i64| { let _ = app.store.jobs_exec("UPDATE bot_jobs SET minute = ?2 WHERE id = ?1", &[&j.id, &m]); };
        // (one more than a day ahead was written by a clock that was wrong: nothing would go until that day)
        if j.minute.is_some_and(|m| m > minute + 1_440) { at(minute); continue }
        let stopped = d.place(app, &j.workspace).stopped;
        let g = match app.store.read(|c| look(c, &d, j, false)) { Ok(g) => g, Err(e) => { tracing::warn!("schedule of room {}: {e:#}", j.room); continue } };
        let Some(g) = g else { if j.cron.is_some() && j.minute.is_none_or(|m| m < minute) { looked.push(j.id); } continue };
        if g.over { moved |= pass_by(app, &d, j.id, stopped); continue }
        let way = match g.way {
            Some(w) => Some(w),
            None if d.stop(app, &j.workspace).await => Some("spending"),
            None => match go(app, &d, j.id, None) {
                Ok(Went::Posted(ws, h)) => { moved = true; lock(&app.bots.jobs.waited).remove(&j.id); behind(app, &j.room, &ws, h, now); None }
                Ok(Went::Way(w)) => Some(w),
                Ok(Went::Nothing) => None,
                Err(e) => { tracing::warn!("schedule of room {}: the run was not written: {e:#}", j.room); None }
            },
        };
        let Some(w) = way else { continue };
        // (the page of the schedule says that it waits, and what for)
        if lock(&app.bots.jobs.waited).insert(j.id, (g.due, w)) != Some((g.due, w)) { roomrun::changed(app, &j.room); }
        if j.cron.is_none() && now - g.due >= LONG_MS { match app.store.tx(|c| held_up(c, j, g.due, w, stopped, now)) { Ok(t) => moved |= t, Err(e) => tracing::warn!("schedule of room {}: {e:#}", j.room) } }
    }
    // (what was not due is looked at: a change of the owner's zone, a bot who is back, a long stop count from here. A minute a change has set meanwhile stays)
    if !looked.is_empty() { let ids = looked.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(","); let _ = app.store.jobs_exec(&format!("UPDATE bot_jobs SET minute = ?1 WHERE id IN ({ids}) AND (minute IS NULL OR minute < ?1)"), &[&minute]); }
    if moved { tell(app, now); copies(app); }
}
/// The time of job `id`'s run is over: the minute is handled, and the history says why it waited — nobody knows: the server was down. Of one that goes once: that it has not gone in its seven days, or that its bot was out of the room.
fn pass_by(app: &Arc<App>, d: &Round, id: i64, stopped: i64) -> bool {
    let done = app.store.tx(|c| {
        let Some(j) = job_in(c, id)?.filter(|j| j.enabled && !j.done) else { return Ok(None) };
        let Some(g) = look(c, d, &j, false)?.filter(|g| g.over) else { return Ok(None) };
        let waited = lock(&app.bots.jobs.waited).get(&id).filter(|w| w.0 == g.due).map(|w| w.1);
        let (how, why) = if j.cron.is_some() { ("schedule", waited.unwrap_or("missed")) } else { ("at", if g.way == Some("out") { "out" } else { "expired" }) };
        c.execute("UPDATE bot_jobs SET minute = MAX(COALESCE(minute, 0), ?2), done = CASE WHEN cron IS NULL THEN 1 ELSE done END, retry_at = NULL WHERE id = ?1", params![id, d.now.div_euclid(MINUTE_MS)])?;
        Ok(Some((j.room.clone(), skipped(c, &j.room, &j, g.due, how, why, stopped, d.now)?)))
    });
    match done { Ok(Some((room, true))) => { roomrun::changed(app, &room); true } Ok(_) => false, Err(e) => { tracing::warn!("schedule: the skip of job {id} was not written: {e:#}"); false } }
}
/// The skips the owner is to hear of, and what waits for days, once each. Kept as told before they go: two ticks side by side say it once.
fn tell(app: &Arc<App>, now: i64) {
    let sql = "SELECT r.id, COALESCE(r.kind, ''), r.status = 'waits', j.name, j.room FROM bot_jobs j JOIN bot_job_runs r ON r.job = j.id AND r.at > ?1 WHERE j.room != '' AND r.told = 2 ORDER BY r.id";
    let owed = app.store.read(|c| Ok(c.prepare_cached(sql)?.query_map([now - 3 * DAY_MS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<Vec<(i64, String, bool, String, String)>>>()?)).unwrap_or_default();
    for (id, why, waits, name, room) in owed {
        if app.store.jobs_exec("UPDATE bot_job_runs SET told = 1 WHERE id = ?1 AND told = 2", &[&id]).unwrap_or(0) == 0 { continue }
        if let Ok(Some(r)) = app.store.read(|c| rooms::room(c, &room)) { crate::push::room_skipped(app, &r, &name, &why, waits); }
    }
}

// ---- "Run now" ----

/// Job `id` of a room run by hand, `key` — of the press: None — it runs, or did so by this very press; a word of the format — what is in the way, and nothing is
/// written. (What the budget of a bot's day holds the adapter alone knows: such a run is taken back, and stands in the history.)
pub(crate) async fn by_hand(app: &Arc<App>, j: &Job, key: &str, now: i64) -> Result<Option<&'static str>, No> {
    let rid = format!("job:{}:now:{key}", j.id);
    let there = |app: &App| app.store.read(|c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM room_feed WHERE room = ?1 AND rid = ?2)", params![j.room, rid], |r| r.get::<_, bool>(0))?)).map_err(store);
    if there(app)? { return Ok(None) }
    let r = roomapi::one(app, &j.room)?;
    lost(app, &r.workspace)?;
    if r.bots().is_empty() { return Err(nobody()) }
    let mut d = Round::of(app, now).ok_or_else(|| store(anyhow::anyhow!("the list of the bots cannot be read")))?;
    d.place(app, &j.workspace);
    if let Some(w) = app.store.read(|c| look(c, &d, j, true)).map_err(store)?.and_then(|g| g.way) { return Ok(Some(w)) }
    if d.stop(app, &j.workspace).await { return Ok(Some("spending")) }
    match go(app, &d, j.id, Some(key)).map_err(store)? {
        Went::Posted(ws, h) => { behind(app, &j.room, &ws, h, now); copies(app); Ok(None) }
        Went::Way(w) => Ok(Some(w)),
        // (the same press twice at once; or the job has gone in between)
        Went::Nothing => if there(app)? { Ok(None) } else { Err(gone_job()) },
    }
}
/// Why a run did not go, in the history …
pub(crate) fn was(why: &str) -> &'static str {
    match why {
        "busy" => t!("the room was busy"), "stands" => t!("the room was waiting for you"), "money" => t!("the money for the day was used up"), "workspace" => t!("the workspace is stopped"), "paused" => t!("the bot is paused"), "spending" => t!("the daily spending limit"),
        "off" => t!("the bot may not set itself jobs"), "budget" => t!("the bot's daily limit"), "day_limit" => t!("48 runs in a day"), "missed" => t!("the server was off"), "out" => t!("the bot was not in the room"), YOU => t!("the bot was waiting for a message from you"), _ => t!("it did not go within 7 days"),
    }
}
/// … and in answer to "Run now".
pub(crate) fn is(app: &App, why: &str, bot: &str) -> String {
    match why {
        "busy" => t!("The room is busy: the bots are still answering").into(), "stands" => t!("The room is waiting for you: press “Continue” or write your own").into(), "money" => t!("The room's money for today is used up").into(), "workspace" => t!("The workspace is stopped").into(),
        "paused" => t!("The bot is paused").into(), "spending" => t!("The daily spending limit is used up").into(), "off" => t!("The bot may not set itself jobs").into(), "budget" => t!("The bot's daily limit is used up").into(), "day_limit" => t!("The bot has had 48 runs in a day already").into(),
        _ => t!("{} is not in the room", bots::one(app, bot).map(|b| b.name).unwrap_or_else(|_| t!("Bot").into())),
    }
}

// ---- what a bot sets ----

/// The room whose owner has asked for it by a message of his own hand, and the request of that: chat `chat` is a bot's place there, and what the bot asks for at `at` (ms) comes out of a turn that answers such a message. None — a colleague has
/// asked him, a run, or nobody: the chat goes on behind its turns too, with a worker's report, and a stranger's page may stand in that. Nor out of a turn the owner has cut off by taking him out of the room: nothing of that comes into it.
pub(crate) fn asked_in(app: &App, chat: &str, at: i64) -> Option<(String, i64)> {
    if !READY { return None }
    app.store.read(|c| {
        let t = rooms::rows(c, "chat = ?1 AND given_at IS NOT NULL AND given_at <= ?2 ORDER BY given_at DESC, id DESC LIMIT 1", &[&chat, &at])?.pop();
        let Some(t) = t.filter(|t| t.caller == OWNER && t.done_at.is_none_or(|d| d >= at) && !crate::roomedit::left(t)) else { return Ok(None) };
        for n in &t.msgs { if rooms::line_at(c, &t.room, *n)?.is_some_and(|l| l.kind == "owner" && l.data["job"].is_null()) { return Ok(Some((t.room, t.request))) } }
        Ok(None)
    }).ok().flatten()
}
/// The room of a job as a bot's list and the owner's list of his jobs name it; whether the job stands there (`held`).
pub(crate) fn place_of(app: &App, j: &Job) -> (String, bool) { app.store.read(|c| rooms::room(c, &j.room)).ok().flatten().map(|r| { let h = held(j, &r.bots()); (r.name, h) }).unwrap_or_default() }
/// The limit of the room a new schedule, one that comes into it, one that was over would break.
pub(crate) fn full(app: &App, room: &str) -> bool { app.store.jobs_count("bot_jobs", "room = ?1 AND done = 0", &[&room]).unwrap_or(i64::MAX) >= JOBS_MAX }
/// How the last run of a room's job went, as a bot's list shows it: what an older page has words for — how its turn ended —, and why it did not go in the service's own.
pub(crate) fn last_for_bots(c: &Connection, r: &JobRun) -> Result<(&'static str, Option<String>, Option<&'static str>)> {
    let v = run_json(c, r)?;
    Ok(match v["status"].as_str().unwrap_or("") {
        "skipped" => ("skipped", r.kind.clone().map(|w| if matches!(w.as_str(), "busy" | "stands" | "money") { format!("room_{w}") } else { w }), None),
        "answered" => ("delivered", None, Some("answered")), "quiet" => ("delivered", None, Some("quiet")), "failed" => ("delivered", None, Some("error")), "stopped" => ("delivered", None, Some("stopped")),
        "stands" => ("waiting", Some("room_stands".into()), None),
        _ => ("delivered", None, None),
    })
}
pub(crate) fn last_run(app: &App, job: i64) -> Option<(JobRun, (&'static str, Option<String>, Option<&'static str>))> { app.store.read(|c| Ok(match last_of(c, job)? { Some(r) => { let l = last_for_bots(c, &r)?; Some((r, l)) } None => None })).ok().flatten() }
/// Why a job was not kept (`put`): it has changed since it was read — the owner's switch, his word over its text, a run of it —, and is to be read again; it is gone, its room is, or the store does not write.
#[derive(Debug, PartialEq)]
pub(crate) enum Unkept { Moved, Gone }
/// Job `j` of a room — a new one has no number yet —, or one that leaves it (`room` empty), kept as it is now in one change with the line that says what the bot has set (`say`: the request he was asked in). `was` — as it was read: nothing that
/// has come of it since is written over.
pub(crate) fn put(app: &App, was: &Job, j: &mut Job, say: Option<i64>, now: i64) -> Result<(), Unkept> {
    let (from, name) = (j.id, bots::one(app, &j.bot).map(|b| b.name).unwrap_or_default());
    let done = app.store.tx(|c| {
        let room = rooms::room(c, &j.room)?;
        if !j.room.is_empty() && room.is_none() { return Ok(Err(Unkept::Gone)) }
        if j.id != 0 { match job_in(c, j.id)? { None => return Ok(Err(Unkept::Gone)), Some(x) if x != *was => return Ok(Err(Unkept::Moved)), _ => {} } }
        if j.id == 0 { j.id = crate::store::add_job(c, j)?; }
        else { c.execute("UPDATE bot_jobs SET chat = ?2, name = ?3, text = ?4, cron = ?5, at = ?6, enabled = ?7, updated_at = ?8, minute = ?9, moved = ?10, retry_at = ?11, done = ?12, result_to = ?13, room = ?14, asks = ?15 WHERE id = ?1", params![j.id, j.chat, j.name, j.text, j.cron, j.at, j.enabled, j.updated_at, j.minute, j.moved, j.retry_at, j.done, j.result_to, j.room, j.asks])?; }
        // (one who is out of the room says nothing in it: the list has his job, which stands)
        if let Some(request) = say.filter(|_| room.is_some_and(|r| r.bots().contains(&j.bot))) {
            // (a request the owner has stopped meanwhile, or the talk he has begun anew since, goes nowhere any more: the line is not of it, or its sum would come down under that — roomedit.rs `goes`)
            let ended: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM room_requests WHERE id = ?1 AND state = 'stopped' AND why = ?2)", params![request, rules::BY_OWNER], |r| r.get(0))?;
            rooms::note(c, &j.room, if ended { 0 } else { request }, &j.bot, "job", json!({ "words": t!("{name} puts into the schedule: “{}”", j.name), "job": { "id": j.id, "name": j.name, "cron": j.cron.clone().unwrap_or_default(), "at": j.at.filter(|_| j.cron.is_none()).map(|a| a / 1000) } }), now)?;
        }
        Ok(Ok(()))
    });
    match done {
        Ok(Ok(())) => { for r in [&was.room, &j.room] { if !r.is_empty() { roomrun::changed(app, r); } } Ok(()) }
        Ok(Err(e)) => { j.id = from; Err(e) }
        Err(e) => { tracing::warn!("schedule of room {}: the job was not written: {e:#}", j.room); j.id = from; Err(Unkept::Gone) }
    }
}

/// The bots read the schedules of their rooms and their own jobs there in a file of their home (botjobs.rs `COPY`): whoever's has moved — a change, a run, how it ended, a room renamed, a bot who came or went, a room that is gone — has it written
/// anew, and the owner's list of his jobs is read again. Looked at with every tick and behind every change.
pub(crate) fn copies(app: &Arc<App>) {
    let now: Result<HashMap<String, (String, String)>> = app.store.read(|c| {
        let mut out: HashMap<String, (String, String)> = HashMap::new();
        for j in jobs(c, "room != '' ORDER BY id", &[])? {
            let Some(r) = rooms::room(c, &j.room)? else { continue };
            let ended = match last_of(c, j.id)? { Some(x) => format!("{} {}", x.id, last_for_bots(c, &x).map(|l| format!("{l:?}"))?), None => String::new() };
            let is = format!("{} {} {} {} {} {} {ended};", j.id, r.name, j.updated_at, j.enabled, j.done, held(&j, &r.bots()));
            if own(&j) { let e = out.entry(j.bot.clone()).or_default(); e.0.push_str(&is); e.1.push_str(&is); } else { for b in r.bots() { out.entry(b).or_default().0.push_str(&is); } }
        }
        Ok(out)
    });
    let Ok(now) = now else { return };
    let was = std::mem::replace(&mut *lock(&app.bots.jobs.copies), now.clone());
    for b in was.keys().chain(now.keys().filter(|b| !was.contains_key(*b))) {
        let (w, n) = (was.get(b), now.get(b));
        if w == n { continue }
        botjobs::copy_later(app, b);
        if w.map(|x| x.1.as_str()).unwrap_or("") != n.map(|x| x.1.as_str()).unwrap_or("") { app.hub.bot_jobs_changed(b); }
    }
}

// ---- the routes ----

type At = Path<(String, i64)>;
/// Room `id`, for every route of the schedule.
fn here(app: &App, id: &str) -> Result<Room, No> { if READY { roomapi::one(app, id) } else { Err(not_ready()) } }
fn gone_job() -> No { no(StatusCode::NOT_FOUND, "gone_job", said!("This job is gone"), json!({})) }
/// What is written cannot be a schedule: where, and why.
fn cannot(field: &str, kind: &str) -> No {
    let (words, max) = match kind {
        "empty" => (t!("Write what to ask"), 0), "too_long" => (t!("Too long: 2,000 characters at most"), botjobs::TEXT_MAX as i64), "nobody" => (t!("Choose who answers"), 0),
        "bad_schedule" => (t!("The schedule cannot be read: it takes a minute, an hour, a day of the month, a month and a day of the week"), 0), "never" => (t!("None of these months has that day: the message would never go"), 0),
        "too_often" => (t!("At most once every 15 minutes"), botjobs::GAP_MIN as i64), "past" => (t!("That time has passed already"), 0), "too_far" => (t!("No further than 366 days ahead"), botjobs::FAR_DAYS), _ => (t!("Give a date and a time"), 0),
    };
    no(StatusCode::BAD_REQUEST, "job", words, json!({ "field": field, "kind": kind, "max": max }))
}
fn too_many() -> No { no(StatusCode::CONFLICT, "jobs", said!("The room already has {JOBS_MAX} scheduled messages"), json!({ "max": JOBS_MAX })) }
fn refused(field: &str, w: botjobs::No) -> No { cannot(field, if w.1 == Some("never") { "never" } else { w.0 }) }
/// The words of a schedule as they are kept, the first line of them that says something — its name.
fn cleaned(t: &str) -> String { crate::botitems::text(t, botjobs::TEXT_MAX + 1) }
fn name_of(t: &str) -> String {
    let l = crate::botitems::line(t.lines().find(|l| !l.trim().is_empty()).unwrap_or(""), botjobs::NAME_MAX + 1);
    if l.chars().count() > botjobs::NAME_MAX { format!("{}…", l.chars().take(botjobs::NAME_MAX - 1).collect::<String>().trim_end()) } else { l }
}

/// What the owner has written for a schedule: a field he does not name is None. The time is read where it is kept: one that stands as it was is not judged again.
#[derive(Default)]
struct Want { text: Option<String>, asks: Option<String>, cron: Option<String>, at: Option<String>, enabled: Option<bool> }
fn want(app: &App, r: &Room, b: &Value) -> Result<Want, No> {
    let word = |k: &str| match &b[k] { Value::Null => Ok(None), Value::String(s) => Ok(Some(s.clone())), _ => Err(bad(k)) };
    let text = match word("text")?.map(|t| cleaned(&t)) {
        // (names and nothing behind them, as with a message)
        Some(t) if t.is_empty() || crate::roomtext::bare(&t, &crate::roomtext::who(app, r).map_err(store)?) => return Err(cannot("text", "empty")),
        Some(t) if t.chars().count() > botjobs::TEXT_MAX => return Err(cannot("text", "too_long")),
        t => t,
    };
    let asks = match &b["asks"] {
        Value::Null => None,
        Value::String(s) if matches!(s.as_str(), "lead" | "all") => Some(s.clone()),
        Value::Array(a) if a.len() <= rooms::BOTS_MAX => {
            let mut ids: Vec<&str> = Vec::new();
            for x in a { let x = x.as_str().filter(|x| bots::valid_id(x)).ok_or_else(|| bad("asks"))?; if r.member(x).is_some() && !ids.contains(&x) { ids.push(x); } }
            if !r.bots().iter().any(|b| ids.contains(&b.as_str())) { return Err(cannot("asks", "nobody")) }
            Some(json!(ids).to_string())
        }
        _ => return Err(bad("asks")),
    };
    let (cron, at) = (word("schedule")?, word("at")?);
    if cron.is_some() && at.is_some() { return Err(bad("schedule")) }
    let enabled = match &b["enabled"] { Value::Null => None, Value::Bool(x) => Some(*x), _ => return Err(bad("enabled")) };
    Ok(Want { text, asks, cron: cron.map(|c| c.split_whitespace().collect::<Vec<_>>().join(" ")), at: at.map(|a| a.trim().to_string()), enabled })
}
fn of_room(c: &Connection, room: &str, n: i64) -> Result<Option<Job>> { Ok(jobs(c, "id = ?1 AND room = ?2", &[&n, &room])?.pop()) }
fn shown(app: &App, r: &Room, n: i64, tz: Option<Tz>, now: i64) -> R { app.store.read(|c| Ok(match of_room(c, &r.id, n)? { Some(j) => Some(job_json(app, c, r, &j, tz, now)?), None => None })).map_err(store)?.map(Json).ok_or_else(gone_job) }
/// Whoever shows the schedule of room `id` reads it again: the page, the bots.
fn told(app: &Arc<App>, id: &str) { roomrun::changed(app, id); copies(app); }

/// `GET /rooms/{id}/jobs`: the schedule, the oldest first; the clock it runs by.
pub async fn list(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let (r, tz, now) = (here(&app, &id)?, crate::routines::owner_tz(&app), now_ms());
    let all = app.store.read(|c| jobs(c, "room = ?1 ORDER BY id", &[&id])?.iter().map(|j| job_json(&app, c, &r, j, tz, now)).collect::<Result<Vec<_>>>()).map_err(store)?;
    Ok(Json(json!({ "jobs": all, "now": now / 1000, "zone": tz.map(|z| z.name()).unwrap_or(""), "zone_set": tz.is_some(), "offsets": crate::routines::zone_offsets(tz, chrono::DateTime::from_timestamp_millis(now).unwrap_or_default()),
        "limits": { "jobs": JOBS_MAX, "gap_min": botjobs::GAP_MIN, "far_days": botjobs::FAR_DAYS, "text": botjobs::TEXT_MAX } })))
}
/// `POST /rooms/{id}/jobs {rid, text, asks, schedule | at}`: a new one of the owner's; the same `rid` again is the same one.
pub async fn create(State(app): State<Arc<App>>, Path(id): Path<String>, b: Body) -> R {
    let b = body_of(b)?;
    let (r, tz, now) = (here(&app, &id)?, crate::routines::owner_tz(&app), now_ms());
    let rid = b["rid"].as_str().filter(|r| crate::ids::plain_id(r)).ok_or_else(|| bad("rid"))?.to_string();
    let by_rid = |c: &Connection| -> Result<Option<Job>> { Ok(jobs(c, "room = ?1 AND rid = ?2", &[&id, &rid])?.pop()) };
    // (made already, its answer was lost on the way: nothing is asked of it again)
    if let Some(j) = app.store.read(by_rid).map_err(store)? { return shown(&app, &r, j.id, tz, now) }
    lost(&app, &r.workspace)?;
    if r.bots().is_empty() { return Err(nobody()) }
    let w = want(&app, &r, &b)?;
    let (text, asks) = (w.text.ok_or_else(|| cannot("text", "empty"))?, w.asks.ok_or_else(|| bad("asks"))?);
    let (cron, at) = match (&w.cron, &w.at) {
        (Some(c), _) => (Some(botjobs::schedule_of(c).map_err(|e| refused("schedule", e))?), None),
        (_, Some(a)) => (None, Some(botjobs::term_of(botjobs::from_local(tz, a), now).map_err(|e| refused("at", e))?)),
        _ => return Err(cannot("schedule", "bad_schedule")),
    };
    let j = Job { id: 0, workspace: r.workspace.clone(), bot: String::new(), made_by: "owner".into(), chat: None, name: name_of(&text), text, cron, at, enabled: true, created_at: now, updated_at: now, last_run: None, last_status: None, last_kind: None, last_at: None,
        minute: Some(now.div_euclid(MINUTE_MS)), moved: false, retry_at: None, done: false, last_turn: None, last_turn_at: None, last_said: None, result_to: "chat".into(), room: id.clone(), asks, rid: Some(rid.clone()) };
    let n = app.store.tx(|c| {
        if rooms::room(c, &id)?.is_none() { return Ok(Err(roomapi::gone())) }
        if let Some(was) = by_rid(c)? { return Ok(Ok(was.id)) }
        if many(c, &id)? { return Ok(Err(too_many())) }
        Ok(Ok(crate::store::add_job(c, &j)?))
    }).map_err(store)??;
    told(&app, &id);
    shown(&app, &r, n, tz, now)
}
fn many(c: &Connection, room: &str) -> Result<bool> { Ok(c.query_row("SELECT COUNT(*) FROM bot_jobs WHERE room = ?1 AND done = 0", [room], |r| r.get::<_, i64>(0))? >= JOBS_MAX) }
/// `PUT /rooms/{id}/jobs/{n} {text?, asks?, schedule? | at?, enabled?}`: what it names; a new time, and a switch from off to on, count from this minute. `{mine:
/// true, text, schedule | at}` — "Let it wake": what a bot has set is the owner's word from now on, if it says still what the form shows.
pub async fn change(State(app): State<Arc<App>>, Path((id, n)): At, b: Body) -> R {
    let b = body_of(b)?;
    let (r, tz, now) = (here(&app, &id)?, crate::routines::owner_tz(&app), now_ms());
    let mine = match &b["mine"] { Value::Null | Value::Bool(false) => false, Value::Bool(true) => true, _ => return Err(bad("mine")) };
    if mine {
        let word = |k: &str| b[k].as_str().map(str::to_string);
        let (text, cron, at) = (word("text").ok_or_else(|| bad("text"))?, word("schedule"), word("at"));
        if cron.is_some() == at.is_some() { return Err(bad("schedule")) }
        let took = app.store.tx(|c| {
            let Some(j) = of_room(c, &id, n)? else { return Ok(Err(gone_job())) };
            // (the minute as the owner reads it: a time that the clock shows twice is one)
            let same = cleaned(&text) == j.text && match (&j.cron, j.at) { (Some(c), _) => cron.as_ref().is_some_and(|x| x.split_whitespace().eq(c.split_whitespace())), (None, Some(a)) => at.as_ref().is_some_and(|x| x.trim() == local(tz, a)), _ => false };
            if !same { return Ok(Err(no(StatusCode::CONFLICT, "job", said!("The bot has changed this job. Read the new text and decide again"), json!({ "job": job_json(&app, c, &r, &j, tz, now)? })))) }
            if own(&j) {
                // (his number goes with it: with it left there, deleting that bot would delete what is the owner's now. Its end is told as of any of the owner's, whatever the bot was asked. It keeps the name the owner knows it by, in the list and in
                // the feed, until he writes another text)
                c.execute("UPDATE bot_jobs SET made_by = 'owner', bot = '', chat = NULL, result_to = 'chat', updated_at = ?2 WHERE id = ?1", params![n, now])?;
                c.execute("UPDATE bot_job_runs SET bot = '' WHERE job = ?1", [n])?;
            }
            Ok(Ok(own(&j)))
        }).map_err(store)??;
        if took { told(&app, &id); }
        return shown(&app, &r, n, tz, now)
    }
    let w = want(&app, &r, &b)?;
    let moved = app.store.tx(|c| {
        let Some(was) = of_room(c, &id, n)? else { return Ok(Err(gone_job())) };
        let mut j = was.clone();
        if w.asks.is_some() && own(&j) { return Ok(Err(bad("asks"))) }
        if let Some(a) = &w.asks { j.asks = a.clone(); }
        if let Some(t) = &w.text { if *t != j.text { j.text = t.clone(); if !own(&j) { j.name = name_of(t); } } }
        // (the form gives back the time it was given: that is no new one)
        let timed = match (&w.cron, &w.at) {
            (Some(x), _) if j.cron.as_ref() != Some(x) => { match botjobs::schedule_of(x) { Ok(x) => (j.cron, j.at) = (Some(x), None), Err(e) => return Ok(Err(refused("schedule", e))) } true }
            (_, Some(x)) if j.cron.is_some() || j.at.is_none_or(|a| local(tz, a) != *x) => { match botjobs::term_of(botjobs::from_local(tz, x), now) { Ok(a) => (j.cron, j.at) = (None, Some(a)), Err(e) => return Ok(Err(refused("at", e))) } true }
            _ => false,
        };
        if timed {
            if was.done && many(c, &id)? { return Ok(Err(too_many())) }
            (j.minute, j.done, j.retry_at) = (Some(now.div_euclid(MINUTE_MS)), false, None);
        }
        if let Some(on) = w.enabled {
            if on && !was.enabled {
                if j.cron.is_none() && j.at.is_some_and(|a| a <= now) { return Ok(Err(cannot("at", "past"))) }
                j.minute = Some(now.div_euclid(MINUTE_MS));
            }
            j.enabled = on;
        }
        if j == was { return Ok(Ok(false)) }
        c.execute("UPDATE bot_jobs SET name = ?2, text = ?3, cron = ?4, at = ?5, enabled = ?6, minute = ?7, retry_at = ?8, done = ?9, asks = ?10, updated_at = ?11 WHERE id = ?1", params![n, j.name, j.text, j.cron, j.at, j.enabled, j.minute, j.retry_at, j.done, j.asks, now])?;
        Ok(Ok(true))
    }).map_err(store)??;
    if moved { told(&app, &id); }
    shown(&app, &r, n, tz, now)
}
/// `DELETE /rooms/{id}/jobs/{n}`: it goes, with its history; a run under way goes on.
pub async fn remove(State(app): State<Arc<App>>, Path((id, n)): At) -> Result<StatusCode, No> {
    here(&app, &id)?;
    app.store.tx(|c| {
        if of_room(c, &id, n)?.is_none() { return Ok(Err(gone_job())) }
        c.execute("DELETE FROM bot_job_runs WHERE job = ?1", [n])?;
        c.execute("DELETE FROM bot_jobs WHERE id = ?1", [n])?;
        Ok(Ok(()))
    }).map_err(store)??;
    told(&app, &id);
    Ok(StatusCode::NO_CONTENT)
}
/// `POST /rooms/{id}/jobs/{n}/run {key}`: "Run now"; the same `key` again is the same run.
pub async fn run(State(app): State<Arc<App>>, Path((id, n)): At, b: Body) -> R {
    let b = body_of(b)?;
    let (r, tz, now) = (here(&app, &id)?, crate::routines::owner_tz(&app), now_ms());
    let key = b["key"].as_str().filter(|k| crate::ids::plain_id(k)).ok_or_else(|| bad("key"))?;
    let j = app.store.read(|c| of_room(c, &id, n)).map_err(store)?.ok_or_else(gone_job)?;
    if let Some(w) = by_hand(&app, &j, key, now).await? { return Err(no(StatusCode::CONFLICT, "not_now", is(&app, w, &j.bot), json!({ "reason": w, "bot": if w == "out" { j.bot.as_str() } else { "" } }))) }
    shown(&app, &r, n, tz, now)
}
/// `GET /rooms/{id}/jobs/{n}/runs`: its history, the newest first.
pub async fn runs(State(app): State<Arc<App>>, Path((id, n)): At) -> R {
    here(&app, &id)?;
    let all = app.store.read(|c| {
        if of_room(c, &id, n)?.is_none() { return Ok(None) }
        botjobs_runs(c, &format!("job = ?1 AND {SHOWN} ORDER BY id DESC LIMIT ?2"), &[&n, &RUNS])?.iter().map(|r| run_json(c, r)).collect::<Result<Vec<_>>>().map(Some)
    }).map_err(store)?.ok_or_else(gone_job)?;
    Ok(Json(json!({ "runs": all })))
}
