//! The jobs of the bots: "every morning at 9 do…", "remind me on 20 January". A job lives with the service on the host, next to the routines: a bot sets one for
//! itself by a request (botrequests.rs: kinds `job_set` and `job_cancel`), the owner sets one for the bot in the app (`create`). A job is due by a schedule of the
//! owner's clock (cron of five fields, `cloudos_shared::cron` — the code of the routines) or by a term (`at`); the host launches it when it is due.
//!
//! **The tables** (store.rs): `bot_jobs` — the number, the workspace and the bot, who set it (`made_by`: `bot` | `owner`), its
//! conversation (`chat`; none — the bot's common chat, taken at the moment of a launch), its name (`NAME_MAX`) and text
//! (`TEXT_MAX`) — cleaned as the texts of the items are (botitems.rs): the owner reads them —, its schedule or its term, the
//! switch, when it was set and changed, its last run and what came of it, the minute of its schedule handled last (each job its
//! own), whether its conversation was gone and it moved to the common chat (`moved`: its next launch says so), when a job of a
//! term that waits is tried again (`retry_at`), and whether a job of a term is over (`done`). `bot_job_runs` — a run: its job, the
//! minute or the term it was for (`due`), when, how (`schedule` | `at` | `now`), what came of it (`status`: `pending` — on its way
//! in the host's inbox; `queued` — in the queue of its conversation; `delivered` — its engine has it; `skipped`; `waiting` — a job
//! of a term the host tries again; `failed`; `expired`) and its class (`kind`), the record of the inbox it went by. Runs are kept
//! as the runs of the routines are: 90 days, and the last 300 whatever their age. A bot deleted (bots.rs `delete`) or a
//! workspace the core no longer knows takes its jobs and their runs with it.
//!
//! **The scheduler** (`tick`, by the tick of the routines, every 15 s): a schedule by its own handled minute, by the rule of the routines (routines.rs `due_in`) —
//! after the service was down the newest missed minute is taken: within half the period (2 minutes to 2 hours) it is launched late, past it the run is `skipped`
//! `missed` ("the service was down at the time"). A term is launched with the first tick at or after it — late after a stop of the service: a reminder is worth a
//! day late too. At most `TICK_MAX` launches a tick; the rest are the next tick's. A launch (`go`) is refused — its job's rule decides then (`not_taken`) — when
//! the owner has turned off "set jobs for itself" (a job the bot set: `off`), the run before it has not been delivered yet (`overlap`; "Run now" goes past it), the
//! bot has had `DAY_RUNS` runs within a day (`day_limit`), the workspace of a job the bot set does not run (`workspace`: a job of the bot wakes no workspace), or
//! the adapter does not take it — the bot's pause, "Stop everything", its day budget, the core's spending stop (botinbox.rs `DECLINED`), an adapter that does not
//! know the runs of the jobs (`adapter`). The rule: a job of a schedule skips the run, with a record — the same skip within `SAME_SKIP_MS` makes no new one, as
//! with the routines —, and the owner hears of the first skip by the day budget or the spending stop by a push and a line to the channels of the bot's chat, then
//! at most once a day of a bot; a job of a term waits, tried again no sooner than `RETRY_MS`, and is over (`expired`) `EXPIRE_MS` after its term.
//!
//! **A launch** is a record of the host's inbox (botinbox.rs `launch`), written at the moment of the delivery — nothing of the owner's waits behind a run of a job
//! — and offered to the adapter at once. A job the bot set goes as an event of the system (kind `job`): its adapter tells the bot in a fence that this is its job,
//! its name, schedule and text, and that a turn with nothing for the owner may end quietly; the budget of the conversation and the spending stop hold it as every
//! event of the bot. A job the owner set is the owner's word: a scheduled message (`scheduled`), with the number of its run in its record — it wakes a stopped
//! workspace as one. Neither is ever "not delivered": what became of its record goes to its run (`moved`). A job whose conversation is gone moves to the common
//! chat. The copy of a bot's jobs lies in its home (`COPY`), written by the route of its settings file at every change and launch (`copy_later`): the bot reads its
//! list there, with no request.
//!
//! **A schedule of a room** is a job of this table too — `room` its room, `bot` empty when the owner has set it —: roomjobs.rs says when it runs and what becomes
//! of a run. What a bot asks for in a room at the owner's own word is one (`asked`), the copy in his home and the owner's list of his jobs have it, the limits
//! count it.
//!
//! **The owner's routes** (for the app): the list of a bot's jobs (`list`), a job of the owner's for the bot (`create`), a change of any (`update`), its removal
//! (`remove`), "Run now" (`run_now`), the history of a job's runs (`runs`).
use crate::bots::Bot;
use crate::{ApiError, App};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{NaiveDateTime, TimeZone, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// The kinds of the bots' requests of the jobs (botrequests.rs `KINDS`): set or change a job of the bot's own, cancel one.
pub const SET: &str = "job_set";
pub const CANCEL: &str = "job_cancel";
/// A job's name and text, at most (characters).
pub const NAME_MAX: usize = 80;
pub const TEXT_MAX: usize = 2000;
/// The jobs a bot may have set itself, of a bot and of a workspace; of a bot at all (the owner's too) — a bound of the host's.
pub const BOT_JOBS: i64 = 10;
pub const WORKSPACE_JOBS: i64 = 30;
pub const JOBS_MAX: i64 = 50;
/// The jobs a bot may be made with (a template's), at most.
pub const NEW_JOBS: usize = 5;
/// A schedule fires no oftener than this (minutes); a term is no further than so many days; the jobs a bot set itself run at most
/// so many times a day of the bot (the owner's are not counted).
pub const GAP_MIN: u32 = 15;
pub const FAR_DAYS: i64 = 366;
pub const DAY_RUNS: i64 = 48;
const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
/// A job of a term not launched within this after its term is over (`expired`); one that waits is tried again after a pause that
/// grows with its wait (`pause`): within these bounds.
pub const EXPIRE_MS: i64 = 7 * DAY_MS;
const RETRY_MS: i64 = MINUTE_MS;
const RETRY_MAX_MS: i64 = 5 * MINUTE_MS;
/// The same skip of a job within this makes no new record (the routines' `SKIP_TOLD_SECS`).
pub(crate) const SAME_SKIP_MS: i64 = 20 * 3_600_000;
/// Runs older than this are forgotten, the last `RUNS_KEEP` whatever their age (the routines' runs).
const RUNS_KEEP_MS: i64 = 90 * DAY_MS;
const RUNS_KEEP: i64 = 300;
/// At most so many launches a tick.
const TICK_MAX: usize = 32;
/// The copy of the bot's jobs in its home.
pub const COPY: &str = "jobs.json";
/// A workspace the hub does not know is asked of the core at most so often: one the core does not know takes its jobs.
const GONE_EVERY_MS: i64 = 600_000;
const SAFE_MAX: i64 = 9_007_199_254_740_991;
/// A job of a term that is over (`done`: it fired, or expired) stays in the lists so long after its last run, the last so many of a
/// bot at most; it takes no room of the limits.
const DONE_KEEP_MS: i64 = 7 * DAY_MS;
const DONE_KEEP: i64 = 20;
/// The runs of a job still on their way.
const OPEN: &str = "status IN ('pending', 'queued')";
/// What a run the owner took out of its conversation's queue (or removed by "Remove") says; one that waited for a time the job no
/// longer has.
const REMOVED: crate::i18n::Text = text!("the owner took the run out of the chat's queue");
/// The classes of a run not taken that are no failure of the job: the owner's holds — the bot's pause, "Stop everything", the switch "set jobs for
/// itself", the day budget and the spending stop (told by their own rule), a stopped workspace —, the overlap, a run the owner took out, a time
/// the owner changed; the owner's own doings a run of the bot's job waited for too long — a new sign-in or engine of the bot, its settings on
/// their way (botinbox.rs `RUN_HELD_MS`). Any other skip, a run that failed or expired, is one (`fault`) — but a run whose conversation the owner
/// closed (`moved`).
const HOLDS: [&str; 12] = ["paused", "stop_all", "off", "budget", "spending", "workspace", "overlap", "removed", "changed", "account", "engine", "settings"];
const CHANGED: crate::i18n::Text = text!("the job's time was changed — the run of the old time is not needed");

fn now_ms() -> i64 { Utc::now().timestamp_millis() }
/// The pause before the next try of a job of term `at` that waits, at `now`: an eighth of how long the term has waited, `RETRY_MS`
/// to `RETRY_MAX_MS`.
pub(crate) fn pause(at: i64, now: i64) -> i64 { (now.saturating_sub(at) / 8).clamp(RETRY_MS, RETRY_MAX_MS) }
fn utc(ms: i64) -> chrono::DateTime<Utc> { Utc.timestamp_millis_opt(ms).single().unwrap_or_else(Utc::now) }

/// A job (the table `bot_jobs`). Times in ms; `minute` — a minute since the epoch.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Job {
    pub id: i64, pub workspace: String, pub bot: String, pub made_by: String, pub chat: Option<String>, pub name: String, pub text: String,
    pub cron: Option<String>, pub at: Option<i64>, pub enabled: bool, pub created_at: i64, pub updated_at: i64,
    pub last_run: Option<i64>, pub last_status: Option<String>, pub last_kind: Option<String>, pub last_at: Option<i64>,
    pub minute: Option<i64>, pub moved: bool, pub retry_at: Option<i64>, pub done: bool,
    /// how the turn of its last run ended, when, the start of its last message (`JobRun::turn`)
    pub last_turn: Option<String>, pub last_turn_at: Option<i64>, pub last_said: Option<String>,
    /// where the result of its runs goes: `chat` — the conversation, as every turn's end; `channels` — a line to the channels of the
    /// bot's common chat as well (`channel_line`); `none` — told to nobody (`RESULT_TO`)
    pub result_to: String,
    /// a schedule of a room (roomjobs.rs): which one — empty: a job of the bot's main chat or of another one of his —, whom it asks there (`lead`, `all`, a JSON list of ids), the press of the owner that made it
    pub room: String, pub asks: String, pub rid: Option<String>,
}

/// Where the result of a job's runs may go (`Job::result_to`).
pub const RESULT_TO: [&str; 3] = ["chat", "channels", "none"];

/// A run of a job (the table `bot_job_runs`): `told` — the owner was told of it (a skip by the day budget or the spending stop); how the
/// turn it began ended, as its adapter says it (`turn` — `answered`, `quiet`, `error`, `stopped`, `unknown`; none — not yet, or an adapter
/// that does not say it), when (`turn_at`), the start of its last message (`said`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobRun { pub id: i64, pub job: i64, pub bot: String, pub workspace: String, pub due: Option<i64>, pub at: i64, pub how: String, pub status: String, pub kind: Option<String>, pub reason: Option<String>, pub inbox: Option<i64>, pub updated_at: i64, pub told: bool,
    pub turn: Option<String>, pub turn_at: Option<i64>, pub said: Option<String>,
    /// of a job whose result goes to the channels: what became of its line (`channel_line`) — `sent`, `quiet`, or why it did not go
    pub line: Option<String>, /// of a schedule of a room: the request of that room it has become (the routes of a bot's jobs do not show it)
    #[serde(skip)]
    pub request: Option<i64> }

/// What the service keeps in memory of the jobs.
#[derive(Default)]
pub struct Jobs {
    /// the jobs a launch is under way for: one at a time a job
    launching: Mutex<HashSet<i64>>,
    /// the minute of each job's schedule handled by this process: a store that refuses a write fires nothing twice
    minutes: Mutex<HashMap<i64, i64>>,
    /// the bots whose copy of the jobs in their home is behind (`copy_later`), and whether the bots with jobs were marked so
    /// after the start; by bot, what its copy written last was (`write_copy`: but for its clock)
    behind: Mutex<HashSet<String>>,
    written: Mutex<HashMap<String, u64>>,
    marked: std::sync::atomic::AtomicBool,
    /// a tick is under way (`start_tick`): the next one waits for it
    ticking: std::sync::atomic::AtomicBool,
    /// when the runs were pruned last; by workspace the hub does not know, when the core was asked of it
    pruned: Mutex<i64>,
    gone: Mutex<HashMap<String, i64>>,
    /// the schedules of the rooms (roomjobs.rs): why the run of a job that is due waits, and for which minute; what each bot's copy says of his rooms — all of it, his own jobs there —, as they were looked at last
    pub(crate) waited: Mutex<HashMap<i64, (i64, &'static str)>>,
    pub(crate) copies: Mutex<HashMap<String, (String, String)>>,
    /// tests: what the owner was told (bot, words)
    #[cfg(test)]
    pub(crate) told: Mutex<Vec<(String, String)>>,
}

/// A job in `Jobs::launching` for the time of one launch.
struct Launching<'a>(&'a App, i64);
impl Drop for Launching<'_> { fn drop(&mut self) { self.0.bots.jobs.launching.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1); } }
fn launching(app: &App, id: i64) -> Option<Launching<'_>> { app.bots.jobs.launching.lock().unwrap_or_else(|p| p.into_inner()).insert(id).then(|| Launching(app, id)) }

// ---- the owner's clock ----

/// The moment `ms` on the owner's clock (routines.rs `owner_tz`): `YYYY-MM-DD HH:MM`.
pub(crate) fn local(tz: Option<chrono_tz::Tz>, ms: i64) -> String { crate::routines::wall(tz, utc(ms)).format("%Y-%m-%d %H:%M").to_string() }
/// `YYYY-MM-DD HH:MM` of the owner's clock as a moment (ms); a time the clock skips (a change of the clocks) — the hour after it.
pub(crate) fn from_local(tz: Option<chrono_tz::Tz>, s: &str) -> Option<i64> {
    let t = NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M").ok()?;
    let back = |t: NaiveDateTime| match tz { Some(z) => z.from_local_datetime(&t).earliest().map(|d| d.timestamp_millis()), None => chrono::Local.from_local_datetime(&t).earliest().map(|d| d.timestamp_millis()) };
    back(t).or_else(|| back(t + chrono::Duration::hours(1)))
}
fn zone(tz: Option<chrono_tz::Tz>) -> Value { tz.map(|z| json!(z.name())).unwrap_or(Value::Null) }

/// When job `j` is next due after `now` (ms): its schedule's next minute (within the 60 days `Cron::next_after` looks), its term
/// — or the time a job of a term that waits is tried again; None — off, over, or no minute within reach.
pub(crate) fn next_of(j: &Job, tz: Option<chrono_tz::Tz>, now: i64) -> Option<i64> {
    if !j.enabled || j.done { return None }
    match (&j.cron, j.at) {
        (Some(c), _) => crate::routines::Cron::parse(c)?.next_after(tz, utc(now)).map(|t| t.timestamp_millis()),
        (None, Some(at)) => Some(at.max(j.retry_at.unwrap_or(0))),
        _ => None,
    }
}

// ---- the store ----

fn jobs(app: &App, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<Job> { app.store.jobs(cond, p).unwrap_or_else(|e| { tracing::warn!("bots' jobs: {e:#}"); Vec::new() }) }
fn job(app: &App, id: i64) -> Option<Job> { jobs(app, "id = ?1", &[&id]).into_iter().next() }
fn run_of(app: &App, id: i64) -> Option<JobRun> { app.store.job_runs("id = ?1", &[&id]).ok().and_then(|v| v.into_iter().next()) }
fn count(app: &App, table: &str, cond: &str, p: &[&dyn rusqlite::ToSql]) -> i64 { app.store.jobs_count(table, cond, p).unwrap_or(i64::MAX) }
fn put_run(app: &App, r: &JobRun) { if let Err(e) = app.store.run_put(r) { tracing::warn!("run of job {}: not saved: {e:#}", r.job); } }
/// The job's last run `r`, as it is now, into the job's record — and, given `term` (whether it is over, when it is tried again), the
/// state of the term the run was for. These fields alone: a change of the job's text, time or switch by the owner or the bot
/// meanwhile stays; a run older than the job's last one says nothing of it, and a term the job no longer has is not touched.
fn last(app: &App, r: &JobRun, term: Option<(bool, Option<i64>)>) {
    // (how the turn of the last run ended is that run's: a new last run has none yet — `ended`)
    let mut res = app.store.jobs_exec("UPDATE bot_jobs SET last_turn = CASE WHEN last_run IS ?2 THEN last_turn END, last_turn_at = CASE WHEN last_run IS ?2 THEN last_turn_at END, last_said = CASE WHEN last_run IS ?2 THEN last_said END, last_run = ?2, last_status = ?3, last_kind = ?4, last_at = ?5 WHERE id = ?1 AND (last_run IS NULL OR last_run <= ?2)", &[&r.job, &r.id, &r.status, &r.kind, &r.at]);
    if let Some((over, retry)) = term.filter(|_| res.is_ok()) { res = app.store.jobs_exec("UPDATE bot_jobs SET done = ?2, retry_at = ?3 WHERE id = ?1 AND cron IS NULL AND at IS ?4", &[&r.job, &over, &retry, &r.due]); }
    if let Err(e) = res { tracing::warn!("job {}: the run was not recorded: {e:#}", r.job); }
}

/// Job `id` goes, with its runs — and the apps are told (`bot_jobs`).
fn drop_job(app: &App, id: i64) {
    let was = job(app, id);
    let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE job = ?1", &[&id]);
    let _ = app.store.jobs_exec("DELETE FROM bot_jobs WHERE id = ?1", &[&id]);
    if let Some(j) = was { app.hub.bot_jobs_changed(&j.bot); rooms_changed(app, [j.room]); }
}
/// The pages of these rooms read their schedule again (empty — a job of no room).
fn rooms_changed(app: &App, rooms: impl IntoIterator<Item = String>) { for r in rooms.into_iter().filter(|r| !r.is_empty()).collect::<HashSet<_>>() { crate::roomrun::changed(app, &r); } }

/// A bot is deleted (bots.rs `delete`): its jobs and their runs go.
pub fn forget(app: &App, bot: &str) {
    // (those he has set in rooms with the others; the owner's schedules there stay, and ask the lead)
    let rooms = jobs(app, "bot = ?1 AND room != ''", &[&bot]).into_iter().map(|j| j.room).collect::<Vec<_>>();
    let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE bot = ?1", &[&bot]);
    let _ = app.store.jobs_exec("DELETE FROM bot_jobs WHERE bot = ?1", &[&bot]);
    rooms_changed(app, rooms);
    app.bots.jobs.behind.lock().unwrap_or_else(|p| p.into_inner()).remove(bot);
    app.bots.jobs.written.lock().unwrap_or_else(|p| p.into_inner()).remove(bot);
}

// ---- what is asked: the bot's request, the owner's body ----

/// A refusal of what was asked: its word (the bot's tool and the ledger of the requests know it), the limit, and the owner's words.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct No(pub &'static str, pub Option<&'static str>);
impl No {
    /// The words of a refusal for the owner's routes.
    fn words(&self) -> String {
        match (self.0, self.1) {
            ("too_long", _) => t!("a job's name is one line of up to {NAME_MAX} characters, its text — up to {TEXT_MAX} characters"),
            ("bad_schedule", Some("never")) => t!("the schedule never fires: none of the months it names has that day").into(),
            ("bad_schedule", _) => t!("a schedule is a cron of five fields: minute, hour, day of the month, month, day of the week").into(),
            ("too_often", _) => t!("a job's schedule fires at most once every {GAP_MIN} minutes"),
            ("bad_time", _) => t!("the due time is a date and time “YYYY-MM-DD HH:MM” by your clock, or a number of minutes from now").into(),
            ("past", _) => t!("the due time has already passed").into(),
            ("too_far", _) => t!("the due time is {FAR_DAYS} days ahead at most"),
            ("limit", Some("bot_jobs")) => t!("the bot already has {BOT_JOBS} active jobs it set itself"),
            ("limit", Some("workspace_jobs")) => t!("the workspace's bots already have {WORKSPACE_JOBS} active jobs they set themselves"),
            ("limit", Some("room_jobs")) => t!("the room already has {} scheduled messages", crate::roomjobs::JOBS_MAX),
            ("limit", _) => t!("the bot already has {JOBS_MAX} active jobs"),
            ("no_job", _) => t!("no such job").into(),
            ("not_yours", _) => t!("this is the owner's job — the bot does not change it").into(),
            ("chat", _) => t!("the chat is not open with the bot").into(),
            ("no_main_chat", _) => t!("the bot has no main chat yet: a job from a room runs in it").into(),
            ("no_channel", Some("room")) => t!("this is a room's job: its answer comes to the room and does not go to the channels").into(),
            ("no_channel", _) => t!("the bot's main chat has no channel — bind a channel to the bot's chat or choose “to the chat” or “nowhere”").into(),
            _ => t!("a job is a name, a text and a schedule (cron) or a due time").into(),
        }
    }
}

/// A schedule as it is kept — five fields, one blank between them —, or why it cannot be one: it does not read, fires oftener than every `GAP_MIN` minutes, or never.
pub(crate) fn schedule_of(s: &str) -> Result<String, No> {
    let c = Some(s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| s.len() <= 120).ok_or(No("bad_schedule", None))?;
    let parsed = cloudos_shared::cron::Cron::parse(&c).ok_or(No("bad_schedule", None))?;
    if parsed.min_gap().is_some_and(|g| g < GAP_MIN) { return Err(No("too_often", None)) }
    // (one that never fires — no month it names has that day — is refused by a word of its own)
    if !parsed.fires_ever() { return Err(No("bad_schedule", Some("never"))) }
    Ok(c)
}
/// A term (ms; None — what was written is no time), or why it cannot be one at `now`.
pub(crate) fn term_of(t: Option<i64>, now: i64) -> Result<i64, No> { match t { None => Err(No("bad_time", None)), Some(t) if t <= now => Err(No("past", None)), Some(t) if t > now + FAR_DAYS * DAY_MS => Err(No("too_far", None)), Some(t) => Ok(t) } }

/// What a request or a body asks of a job, checked and cleaned: the fields it gives (`job_set`: `{job?, name?, text?, schedule? |
/// at?, chat?}` — `at` a moment, `chat` null for the common chat; a field it does not give stays as the job has it). `at` — when the bot
/// asked (ms), by which it is known whose word brought the turn it asked in (roomjobs.rs `asked_in`).
fn asked(app: &App, bot: &Bot, data: &Value, here: Option<(&str, i64)>, owner: bool, now: i64) -> Result<Value, No> {
    let (here, when) = (here.map(|h| h.0), here.map(|h| h.1).unwrap_or(now));
    let tz = crate::routines::owner_tz(app);
    let id = match data.get("job") { None | Some(Value::Null) => None, Some(v) => Some(v.as_i64().filter(|n| (1..=SAFE_MAX).contains(n)).ok_or(No("invalid", None))?) };
    let old = match id { Some(n) => Some(of_bot(app, bot, n, owner)?), None => None };
    let text_of = |k: &str, max: usize, many: bool| -> Result<Option<String>, No> {
        match data.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => { let t = if many { crate::botitems::text(s, max + 1) } else { crate::botitems::line(s, max + 1) }; if t.chars().count() > max { Err(No("too_long", None)) } else { Ok(Some(t).filter(|t| !t.is_empty())) } }
            Some(_) => Err(No("invalid", None)),
        }
    };
    let (name, text) = (text_of("name", NAME_MAX, false)?, text_of("text", TEXT_MAX, true)?);
    let given: Vec<&str> = ["schedule", "at", "minutes"].into_iter().filter(|k| data.get(*k).is_some_and(|v| !v.is_null())).collect();
    if given.len() > 1 { return Err(No("invalid", None)) }
    let (cron, at): (Option<String>, Option<i64>) = match given.first().copied() {
        Some("schedule") => (Some(schedule_of(data["schedule"].as_str().ok_or(No("bad_schedule", None))?)?), None),
        Some("at") => (None, Some(term_of(match &data["at"] { Value::String(s) => from_local(tz, s), Value::Number(n) if owner => n.as_i64().filter(|t| (0..=SAFE_MAX).contains(t)), _ => None }, now)?)),
        Some(_) => {
            let m = data["minutes"].as_i64().filter(|m| *m >= 1).ok_or(No("bad_time", None))?;
            (None, Some(term_of(Some(now.saturating_add(m.min(FAR_DAYS * 1440 + 1).saturating_mul(MINUTE_MS))), now)?))
        }
        None => (None, None),
    };
    // where it runs: the bot's `where` (`here` — the conversation that asked, the default of a new job; `common`), the owner's
    // `chat` (a conversation of the bot; null — the common chat)
    let common = |c: &str| bot.chat_session.as_deref() == Some(c);
    let in_room = |c: &str| bot.threads.iter().any(|t| t.session == c && t.is_room());
    let of_room = old.as_ref().is_some_and(|o| !o.room.is_empty());
    // (asked for in a room by the owner's own message: it runs there — roomjobs.rs)
    let room = here.filter(|c| !owner && in_room(c)).and_then(|c| crate::roomjobs::asked_in(app, c, when));
    let mut into: Option<(String, i64)> = None;
    let place: Option<Value> = if owner {
        // (a schedule of a room stays there, whatever conversation is named)
        match data.get("chat") { _ if of_room => None, None => None, Some(Value::Null) => Some(Value::Null), Some(Value::String(c)) if crate::botinbox::names_of(bot, c) && !in_room(c) => Some(if common(c) { Value::Null } else { json!(c) }), Some(_) => return Err(No("chat", None)) }
    } else {
        match data.get("where").and_then(|w| w.as_str()) {
            Some(w) if !matches!(w, "here" | "common") => return Err(No("invalid", None)),
            None if old.is_some() => None,
            // (it stands in this very room already, whoever has asked)
            Some("here") if of_room && here.is_some_and(|c| bot.threads.iter().any(|t| t.session == c && t.room.as_deref() == old.as_ref().map(|o| o.room.as_str()))) => None,
            None | Some("here") if room.is_some() => { into = room.clone(); Some(Value::Null) }
            // (set in a room out of anybody else's word: it runs in the common chat, and one without that chat would fail each time)
            _ if here.is_some_and(in_room) && bot.chat_session.is_none() => return Err(No("no_main_chat", None)),
            None | Some("here") => Some(here.filter(|c| !common(c) && !in_room(c)).map(|c| json!(c)).unwrap_or(Value::Null)),
            Some(_) => Some(Value::Null),
        }
    };
    let in_a_room = into.is_some() || of_room && place.is_none();
    // where the result of its runs goes: to the channels only where the owner bound one to the bot's common chat
    let result_to = match data.get("result_to") { None | Some(Value::Null) => None, Some(Value::String(r)) if RESULT_TO.contains(&r.as_str()) => Some(r.clone()), Some(_) => return Err(No("invalid", None)) };
    // (… and of a job the bot sets or changes so while the owner has turned "notify" off: none of its lines would go — refused in words,
    // as `notify_owner` is; one set before the switch went off stays, its line `off`)
    if !owner && result_to.as_deref() == Some("channels") && !bot.requests_allowed.notify { return Err(No("notify_off", None)) }
    // (a room writes to no channel)
    if in_a_room && result_to.as_deref() == Some("channels") { return Err(No("no_channel", owner.then_some("room"))) }
    if result_to.as_deref() == Some("channels") && bot.chat_session.as_deref().is_none_or(|c| crate::channels::bot_bindings(&crate::channels::bindings(app), &bot.workspace, c).is_empty() && crate::msgfirst::there(app, &bot.workspace, c).is_empty()) { return Err(No("no_channel", None)) }
    match &old {
        None if text.is_none() || (cron.is_none() && at.is_none()) => return Err(No("invalid", None)),
        Some(_) if name.is_none() && text.is_none() && cron.is_none() && at.is_none() && place.is_none() && data.get("enabled").is_none() && result_to.is_none() => return Err(No("invalid", None)),
        _ => {}
    }
    // the limits count the jobs that still run (`done = 0`): a term that has fired takes no room — one a change sets anew takes it
    // again
    if old.as_ref().is_none_or(|o| o.done && (cron.is_some() || at.is_some())) {
        if owner { if count(app, "bot_jobs", "bot = ?1 AND done = 0", &[&bot.id]) >= JOBS_MAX { return Err(No("limit", None)) } }
        else {
            if count(app, "bot_jobs", "bot = ?1 AND made_by = 'bot' AND done = 0", &[&bot.id]) >= BOT_JOBS { return Err(No("limit", Some("bot_jobs"))) }
            if count(app, "bot_jobs", "workspace = ?1 AND made_by = 'bot' AND done = 0", &[&bot.workspace]) >= WORKSPACE_JOBS { return Err(No("limit", Some("workspace_jobs"))) }
        }
        if into.is_none() && in_a_room && old.as_ref().is_some_and(|o| crate::roomjobs::full(app, &o.room)) { return Err(No("limit", Some("room_jobs"))) }
    }
    if into.as_ref().is_some_and(|r| crate::roomjobs::full(app, &r.0)) { return Err(No("limit", Some("room_jobs"))) }
    let mut out = json!({ "job": id });
    if let Some(n) = name { out["name"] = json!(n); }
    if let Some(t) = text { out["text"] = json!(t); }
    if let Some(c) = cron { out["schedule"] = json!(c); }
    if let Some(a) = at { out["at"] = json!(a); }
    if !owner && here.is_some_and(in_room) { out["in_room"] = json!(true); }
    // (… into a room, with the request he was asked in; out of one)
    if let Some((r, q)) = into { out["room"] = json!(r); out["request"] = json!(q); } else { if of_room && place.is_some() { out["room"] = json!(""); } if let Some(p) = place { out["chat"] = p; } }
    if let Some(r) = result_to { out["result_to"] = json!(r); }
    if owner {
        if let Some(e) = data.get("enabled") { out["enabled"] = json!(e.as_bool().ok_or(No("invalid", None))?); }
        // (nothing fires for the past: a term that went by while the job was off is no term any more)
        if let Some(o) = old.as_ref().filter(|o| out["enabled"] == true && !o.enabled && !o.done && o.cron.is_none() && out.get("at").is_none() && out.get("schedule").is_none()) { term_of(o.at, now)?; }
    }
    Ok(out)
}

/// Job `id` of bot `bot`: none — `no_job`; one the bot asks for that the owner set — `not_yours` (the bot sees it and changes it not: his schedules of
/// the bot's rooms too).
fn of_bot(app: &App, bot: &Bot, id: i64, owner: bool) -> Result<Job, No> {
    let j = job(app, id).filter(|j| j.bot == bot.id || !owner && of_his_rooms(app, &bot.id, j)).ok_or(No("no_job", None))?;
    if !owner && j.made_by != "bot" { return Err(No("not_yours", None)) }
    Ok(j)
}

/// Whether `j` is the owner's schedule of a room bot `bot` is in.
fn of_his_rooms(app: &App, bot: &str, j: &Job) -> bool { !j.room.is_empty() && j.made_by == "owner" && count(app, "room_members", "room = ?1 AND bot = ?2 AND left_at IS NULL", &[&j.room, &bot]) == 1 }

/// The host's decision on a request of the jobs of bot `bot` (botrequests.rs `decide`: the kind, the conversation `chat` and the
/// owner's switch are checked there): what the ledger keeps of it, or the refusal by its word. `job_cancel {job}` — a job the bot
/// set; `job_set` — `asked`, `at` (ms) being when the bot asked.
pub(crate) fn decide(app: &App, bot: &Bot, kind: &str, (chat, at): (&str, i64), data: &Value, now: i64) -> Result<Value, No> {
    if kind == CANCEL {
        let id = data.get("job").and_then(|j| j.as_i64()).filter(|n| (1..=SAFE_MAX).contains(n)).ok_or(No("invalid", None))?;
        let j = of_bot(app, bot, id, false)?;
        return Ok(json!({ "job": j.id, "name": j.name }))
    }
    asked(app, bot, data, Some((chat, at)), false, now)
}

/// What a request of the jobs decided done does (botrequests.rs `act`): `job_cancel` — the job goes, with its runs; `job_set` — the
/// job is set or changed (`set`). What the host says back with the outcome: the job's number; of one set, when it first runs and
/// what the owner's clock says now — `YYYY-MM-DD HH:MM` — and its zone; whether it is on.
pub(crate) fn act(app: &Arc<App>, bot: &Bot, kind: &str, data: &Value, now: i64) -> Value {
    let out = if kind == CANCEL {
        let id = data["job"].as_i64().unwrap_or(0);
        // (his still: the owner may have made it his own word since this was decided)
        if job(app, id).is_some_and(|j| j.bot == bot.id && j.made_by == "bot") { drop_job(app, id); }
        json!({ "job": id })
    } else {
        // (set in a room, and not for it: the bot promises the result there, and it comes in his main chat — he is to know)
        match set(app, bot, "bot", data, now) { Some(j) => { let mut v = said(app, &j, now); if data["in_room"] == true && j.chat.is_none() && j.room.is_empty() { v["main_chat"] = json!(true); } v } None => json!({ "job": data["job"], "gone": true }) }
    };
    copy_later(app, &bot.id);
    out
}

/// A job set or changed by what was asked (`asked`): a new one of `made_by`, or the one it names — None, that one is gone. A
/// changed schedule or term starts anew from now: its minute handled is this one, a job of a term is not over.
fn set(app: &App, bot: &Bot, made_by: &str, data: &Value, now: i64) -> Option<Job> {
    // (one of a room that has changed between the look and the write — by a press of the owner, a run — is looked at again)
    for _ in 0..20 { match kept(app, bot, made_by, data, now) { Ok(j) => return Some(j), Err(crate::roomjobs::Unkept::Moved) => {} Err(_) => return None } }
    None
}
fn kept(app: &App, bot: &Bot, made_by: &str, data: &Value, now: i64) -> Result<Job, crate::roomjobs::Unkept> {
    use crate::roomjobs::Unkept::Gone;
    let minute = now.div_euclid(MINUTE_MS);
    let mut j = match data["job"].as_i64() {
        Some(id) => job(app, id).filter(|j| j.bot == bot.id).ok_or(Gone)?,
        None => Job { id: 0, workspace: bot.workspace.clone(), bot: bot.id.clone(), made_by: made_by.into(), chat: None, name: String::new(), text: String::new(), cron: None, at: None, enabled: true, created_at: now, updated_at: now,
            // (a new one, and one that comes on again or gets another time, counts from this minute)
            last_run: None, last_status: None, last_kind: None, last_at: None, minute: Some(minute), moved: false, retry_at: None, done: false, last_turn: None, last_turn_at: None, last_said: None, result_to: "chat".into(), room: String::new(), asks: "lead".into(), rid: None },
    };
    let was = j.clone();
    if let Some(n) = data["name"].as_str() { j.name = n.into(); }
    if let Some(t) = data["text"].as_str() { j.text = t.into(); }
    if j.name.is_empty() { j.name = crate::botitems::line(j.text.lines().next().unwrap_or(""), NAME_MAX); }
    if data.get("schedule").is_some() || data.get("at").is_some() {
        j.cron = data["schedule"].as_str().map(str::to_string);
        j.at = data["at"].as_i64();
        (j.minute, j.done, j.retry_at) = (Some(minute), false, None);
        // a run that waits for the term the job had is over: skipped `changed` — no run stays waiting for a time the job no longer
        // has
        if j.id != 0 && app.store.jobs_exec("UPDATE bot_job_runs SET status = 'skipped', kind = 'changed', reason = ?2, updated_at = ?3 WHERE job = ?1 AND status = 'waiting'", &[&j.id, &CHANGED.now(), &now]).unwrap_or(0) > 0 && j.last_status.as_deref() == Some("waiting") {
            (j.last_status, j.last_kind) = (Some("skipped".into()), Some("changed".into()));
        }
    }
    if let Some(c) = data.get("chat") { j.chat = c.as_str().map(str::to_string); j.moved = false; }
    if let Some(r) = data["result_to"].as_str() { j.result_to = r.into(); }
    if let Some(e) = data["enabled"].as_bool() { if e && !j.enabled { j.minute = Some(minute); } j.enabled = e; }
    j.updated_at = now;
    // … into a room, where he alone is asked, out of one
    if let Some(r) = data["room"].as_str() {
        (j.room, j.asks) = (r.into(), if r.is_empty() { "lead".into() } else { json!([bot.id]).to_string() });
        if !r.is_empty() { (j.chat, j.moved) = (None, false); if j.result_to == "channels" { j.result_to = "chat".into(); } }
    }
    if !was.room.is_empty() || !j.room.is_empty() {
        // (what a bot has set there, and when, the feed says, whatever he says himself)
        let new = was.id == 0 || was.room != j.room || (&was.cron, was.at) != (&j.cron, j.at);
        crate::roomjobs::put(app, &was, &mut j, (made_by == "bot" && new).then(|| data["request"].as_i64().unwrap_or(0)), now)?;
        app.hub.bot_jobs_changed(&j.bot);
        return Ok(j)
    }
    if j.id == 0 { j.id = app.store.job_insert(&j).map_err(|_| Gone)?; } else if !app.store.job_put(&j).map_err(|_| Gone)? { return Err(Gone) }
    app.hub.bot_jobs_changed(&j.bot);
    Ok(j)
}

/// What the host says of job `j` set (`act`): its number, when it first runs and the owner's clock now.
fn said(app: &App, j: &Job, now: i64) -> Value {
    let tz = crate::routines::owner_tz(app);
    json!({ "job": j.id, "next": next_of(j, tz, now).map(|t| local(tz, t)), "now": local(tz, now), "zone": zone(tz), "enabled": j.enabled })
}

// ---- what the owner and the bot see of the jobs ----

/// A job as the app reads it: its fields, its schedule in words (routines.rs `describe`, `schedule_form`), its term and its next
/// run on the owner's clock too, its last run.
fn public(app: &App, j: &Job, tz: Option<chrono_tz::Tz>, now: i64) -> Value {
    // (one he has set in a room — `room`, `room_name` — stands while he is not in it)
    let (room, held) = if j.room.is_empty() { Default::default() } else { crate::roomjobs::place_of(app, j) };
    let next = next_of(j, tz, now).filter(|_| !held);
    let mut v = json!({ "job": j.id, "workspace": j.workspace, "bot": j.bot, "made_by": j.made_by, "chat": j.chat, "name": j.name, "text": j.text, "enabled": j.enabled, "created_at": j.created_at, "updated_at": j.updated_at, "next": next, "next_local": next.map(|t| local(tz, t)), "done": j.done, "result_to": j.result_to, "room": j.room, "room_name": room });
    if let Some(c) = &j.cron { v["schedule"] = json!(c); v["schedule_words"] = json!(crate::routines::describe(c)); v["schedule_form"] = crate::routines::schedule_form(c); }
    if let Some(a) = j.at { v["at"] = json!(a); v["at_local"] = json!(local(tz, a)); }
    if j.moved { v["moved"] = json!(true); }
    if !j.room.is_empty() {
        // (how a run of a room ended its request says: roomjobs.rs)
        if let Some((r, (status, kind, turn))) = crate::roomjobs::last_run(app, j.id) { v["last"] = json!({ "run": r.id, "status": status, "kind": kind, "at": r.at }); if let Some(t) = turn { v["last"]["turn"] = json!(t); } }
    } else if let Some(r) = j.last_run {
        v["last"] = json!({ "run": r, "status": j.last_status, "kind": j.last_kind, "at": j.last_at });
        // (… and how its turn ended, once its adapter said it)
        if let Some(t) = &j.last_turn { v["last"]["turn"] = json!(t); v["last"]["turn_at"] = json!(j.last_turn_at); if let Some(s) = &j.last_said { v["last"]["said"] = json!(s); } }
    }
    v
}

/// How many more jobs bot `b` may set itself: within its own and its workspace's limits, of the jobs that still run.
fn left(app: &App, b: &Bot) -> i64 {
    let own = count(app, "bot_jobs", "bot = ?1 AND made_by = 'bot' AND done = 0", &[&b.id]);
    let ws = count(app, "bot_jobs", "workspace = ?1 AND made_by = 'bot' AND done = 0", &[&b.workspace]);
    (BOT_JOBS - own).min(WORKSPACE_JOBS - ws).max(0)
}

/// The limits, as the app and the copy say them.
fn limits() -> Value { json!({ "bot_jobs": BOT_JOBS, "workspace_jobs": WORKSPACE_JOBS, "jobs": JOBS_MAX, "gap_min": GAP_MIN, "far_days": FAR_DAYS, "day_runs": DAY_RUNS, "name_max": NAME_MAX, "text_max": TEXT_MAX }) }

/// What the bot's record in the list says of its jobs (bots.rs `list`): how many, and when the next one runs (ms).
pub fn summary(app: &App, b: &Bot) -> Value {
    let all = jobs(app, "bot = ?1", &[&b.id]);
    let tz = crate::routines::owner_tz(app);
    let now = now_ms();
    let stands = |j: &Job| !j.room.is_empty() && crate::roomjobs::place_of(app, j).1;
    json!({ "count": all.len(), "next": all.iter().filter(|j| !stands(j)).filter_map(|j| next_of(j, tz, now)).min() })
}

/// The copy of bot `b`'s jobs as its home has it (`COPY`): its jobs with their number, name, text (cut to `COPY_TEXT_MAX`, `cut`),
/// schedule or term (the owner's clock), where they run, the next run, the last outcome, who set each, whether it is on; the owner's clock now and its zone;
/// how many more the bot may set itself, whether the owner lets it. With them the owner's schedules of the rooms he is in (`where` `room`, `room` its name): as many as the file has room for.
fn copy_of(app: &App, b: &Bot, now: i64) -> Value {
    let tz = crate::routines::owner_tz(app);
    let one = |j: &Job| {
        let (room, held) = if j.room.is_empty() { Default::default() } else { crate::roomjobs::place_of(app, j) };
        // (a text is cut here to `COPY_TEXT_MAX` — the run brings it whole —: the copy stays within what the adapter reads of it)
        let text: String = j.text.chars().take(cloudos_shared::jobs::COPY_TEXT_MAX).collect();
        let cut = text.len() < j.text.len();
        let mut v = json!({ "job": j.id, "name": j.name, "text": text, "made_by": j.made_by, "enabled": j.enabled, "where": if j.chat.is_some() { "here" } else { "common" }, "chat": j.chat, "result_to": j.result_to });
        if cut { v["cut"] = json!(true); }
        if let Some(c) = &j.cron { v["schedule"] = json!(c); }
        if let Some(a) = j.at { v["at"] = json!(local(tz, a)); if j.done { v["done"] = json!(true); } }
        // (a term that waits has no next run here: its tries change nothing the bot reads — its last run says it waits)
        if let Some(n) = next_of(j, tz, now).filter(|_| !held && (j.cron.is_some() || j.at.is_some_and(|a| a > now))) { v["next"] = json!(local(tz, n)); }
        if !j.room.is_empty() {
            (v["where"], v["room"]) = (json!("room"), json!(room));
            if held { v["stands"] = json!("you are not in that room"); }
            if let Some((r, (status, kind, turn))) = crate::roomjobs::last_run(app, j.id) { v["last"] = json!({ "status": status, "kind": kind, "at": local(tz, r.at) }); if let Some(t) = turn { v["last"]["turn"] = json!(t); } }
        } else if let Some(s) = &j.last_status { v["last"] = json!({ "status": s, "kind": j.last_kind, "at": j.last_at.map(|t| local(tz, t)) }); if let Some(t) = &j.last_turn { v["last"]["turn"] = json!(t); } }
        v
    };
    let mut list: Vec<Value> = jobs(app, "bot = ?1 ORDER BY id", &[&b.id]).iter().map(one).collect();
    let size = |v: &Value| serde_json::to_vec_pretty(v).map(|v| v.len() + 200).unwrap_or(0) as u64;
    let mut had: u64 = list.iter().map(size).sum::<u64>() + 2_000;
    for j in jobs(app, "made_by = 'owner' AND room IN (SELECT room FROM room_members WHERE bot = ?1 AND left_at IS NULL) ORDER BY id", &[&b.id]) { let v = one(&j); had += size(&v); if had > cloudos_shared::jobs::COPY_MAX { break } list.push(v); }
    json!({ "v": 1, "now": local(tz, now), "zone": zone(tz), "allowed": b.requests_allowed.jobs, "left": left(app, b), "limits": limits(), "jobs": list })
}

/// The copy of bot `bot`'s jobs is behind (a change, a launch): written now where its workspace runs, else when it does
/// (`on_running`).
pub(crate) fn copy_later(app: &Arc<App>, bot: &str) {
    // (one that was deleted meanwhile has no home to write into)
    let Ok(b) = crate::bots::one(app, bot) else { return };
    app.bots.jobs.behind.lock().unwrap_or_else(|p| p.into_inner()).insert(bot.to_string());
    if !app.hub.running().contains(&b.workspace) { return }
    let app = app.clone();
    tokio::spawn(async move { write_copy(&app, &b).await; });
}

/// The copy of bot `b`'s jobs written into its home, by the route of its settings file (bots.rs `write_home_file`): whether it went.
async fn write_copy(app: &App, b: &Bot) -> bool {
    app.bots.jobs.behind.lock().unwrap_or_else(|p| p.into_inner()).remove(&b.id);
    let copy = copy_of(app, b, now_ms());
    // written only when it changed but for the clock it was written by: a term that waits writes nothing a try (a start of the
    // service writes it once more)
    let key = { use std::hash::{Hash, Hasher}; let mut c = copy.clone(); c["now"] = Value::Null; let mut h = std::collections::hash_map::DefaultHasher::new(); c.to_string().hash(&mut h); h.finish() };
    if app.bots.jobs.written.lock().unwrap_or_else(|p| p.into_inner()).insert(b.id.clone(), key) == Some(key) { return true }
    let body = serde_json::to_vec_pretty(&copy).unwrap_or_default();
    match crate::bots::write_home_file(app, b, COPY, body).await {
        Ok(()) => true,
        Err(ApiError(_, e)) => {
            app.bots.jobs.written.lock().unwrap_or_else(|p| p.into_inner()).remove(&b.id);
            app.bots.jobs.behind.lock().unwrap_or_else(|p| p.into_inner()).insert(b.id.clone());
            tracing::info!("bot “{}”: the list of its jobs was not written to its home: {e}", b.name);
            false
        }
    }
}

/// The hub's base look found these workspaces running (hub.rs, every 30 s): the copies behind of their bots are written — after
/// the start of the service, every bot's that has a job.
pub fn on_running(app: &Arc<App>, running: &[String]) {
    if !app.bots.jobs.marked.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let with: Vec<String> = jobs(app, "bot != ''", &[]).into_iter().map(|j| j.bot).collect();
        app.bots.jobs.behind.lock().unwrap_or_else(|p| p.into_inner()).extend(with);
    }
    let behind: HashSet<String> = app.bots.jobs.behind.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if behind.is_empty() { return }
    let due: Vec<Bot> = crate::bots::all(app).into_iter().filter(|b| behind.contains(&b.id) && running.contains(&b.workspace)).collect();
    for b in due { let app = app.clone(); tokio::spawn(async move { write_copy(&app, &b).await; }); }
}

// ---- the scheduler ----

/// What a tick finds of a job.
#[derive(Debug, PartialEq)]
enum Due { No, Fire(i64), Missed(i64), Term(i64), Expired }

/// Whether job `j` is due at `now` (ms). A schedule by the minute it handled last — this one marked handled first, in memory and in
/// the store (`mark`) — by the routines' rule (routines.rs `due_in`: the newest minute missed, caught up within half the period);
/// a term at or after it, when it is not waiting for its next try, and no later than `EXPIRE_MS` after it.
fn due(app: &App, j: &Job, tz: Option<chrono_tz::Tz>, now: i64) -> Due {
    if let Some(c) = &j.cron {
        let minute = now.div_euclid(MINUTE_MS);
        let mem = app.bots.jobs.minutes.lock().unwrap_or_else(|p| p.into_inner()).get(&j.id).copied();
        let last = mem.max(j.minute);
        if last.is_some_and(|l| l >= minute) { return Due::No }
        app.bots.jobs.minutes.lock().unwrap_or_else(|p| p.into_inner()).insert(j.id, minute);
        let _ = app.store.jobs_exec("UPDATE bot_jobs SET minute = ?2 WHERE id = ?1 AND (minute IS NULL OR minute < ?2)", &[&j.id, &minute]);
        let Some(c) = crate::routines::Cron::parse(c) else { return Due::No };
        return match crate::routines::due_in(&c, tz, last.map(|l| l + 1).unwrap_or(minute), utc(now)) { Some((m, Some(_))) => Due::Fire(m * MINUTE_MS), Some((m, None)) => Due::Missed(m * MINUTE_MS), None => Due::No }
    }
    match j.at {
        Some(at) if now >= at && j.retry_at.is_none_or(|r| now >= r) => if now - at >= EXPIRE_MS { Due::Expired } else { Due::Term(at) },
        _ => Due::No,
    }
}

/// The tick of the routines (routines.rs `start`, every 15 s) starts one of the jobs at `now` in a task of its own, unless the one
/// before is still under way: the launches wait for the adapters (up to the inbox's wait each), and no routine waits for them.
pub fn start_tick(app: &Arc<App>, now: i64) {
    if app.bots.jobs.ticking.swap(true, std::sync::atomic::Ordering::SeqCst) { return }
    let app = app.clone();
    tokio::spawn(async move {
        struct Done(Arc<App>);
        impl Drop for Done { fn drop(&mut self) { self.0.bots.jobs.ticking.store(false, std::sync::atomic::Ordering::SeqCst); } }
        let done = Done(app);
        tick(&done.0, now).await;
    });
}

/// One tick at `now` (`start_tick`): the runs pruned once an hour, the jobs of the workspaces the core no longer
/// knows gone; each job on and not over that is due is launched (`go`) — `TICK_MAX` at most, the rest the next tick's —, one
/// missed for good is skipped `missed`, one of a term past its days is `expired`.
pub async fn tick(app: &Arc<App>, now: i64) {
    housekeeping(app, now).await;
    // (the first turns of the conversations the bots opened that wait: botthreads.rs)
    crate::botthreads::tick(app, now).await;
    // (those of the rooms go by rules of their own: roomjobs.rs)
    crate::roomjobs::fire(app, now).await;
    let all = jobs(app, "enabled = 1 AND done = 0 AND room = '' ORDER BY id", &[]);
    if all.is_empty() { return }
    let tz = crate::routines::owner_tz(app);
    let bots: HashMap<String, Bot> = crate::bots::all(app).into_iter().map(|b| (b.id.clone(), b)).collect();
    let mut launched = 0;
    for j in all {
        let Some(b) = bots.get(&j.bot) else { continue };
        // (a schedule's minute is marked at the look: what is left past the bound is caught up by the next tick, late)
        if launched >= TICK_MAX && j.cron.is_some() { continue }
        match due(app, &j, tz, now) {
            Due::No => {}
            Due::Missed(m) => { let r = new_run(app, &j, Some(m), "schedule", now); not_taken(app, b, &j, r, "missed", &t!("the service was not running at the set time ({})", local(tz, m)), now); copy_later(app, &b.id); }
            Due::Expired => { let r = j.last_run.and_then(|id| run_of(app, id)).filter(|r| r.status == "waiting").unwrap_or_else(|| new_run(app, &j, j.at, "at", now)); not_taken(app, b, &j, r, "expired", t!("the job did not fire within 7 days of its due time"), now); copy_later(app, &b.id); }
            Due::Fire(m) | Due::Term(m) if launched < TICK_MAX => {
                launched += 1;
                let how = if j.cron.is_some() { "schedule" } else { "at" };
                let _ = go(app, b, &j, how, Some(m), now).await;
            }
            _ => {}
        }
    }
}

/// The runs past their keeping go (once an hour); the jobs of a workspace the core says it does not know (404) go, asked once in
/// `GONE_EVERY_MS` a workspace the hub's list does not name.
async fn housekeeping(app: &Arc<App>, now: i64) {
    let prune = { let mut p = app.bots.jobs.pruned.lock().unwrap_or_else(|p| p.into_inner()); let due = now - *p >= 3_600_000; if due { *p = now; } due };
    if prune { let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE at < ?1 AND status NOT IN ('pending', 'queued', 'waiting') AND id NOT IN (SELECT id FROM bot_job_runs ORDER BY at DESC LIMIT ?2)", &[&(now - RUNS_KEEP_MS), &RUNS_KEEP]); }
    // the jobs of a term that are over go with their runs `DONE_KEEP_MS` after their last run, or past the last `DONE_KEEP` of their
    // bot
    let over = jobs(app, "done = 1 AND (COALESCE(last_at, updated_at) < ?1 OR id NOT IN (SELECT id FROM bot_jobs b2 WHERE b2.bot = bot_jobs.bot AND b2.room = bot_jobs.room AND b2.done = 1 ORDER BY COALESCE(b2.last_at, b2.updated_at) DESC, b2.id DESC LIMIT ?2))", &[&(now - DONE_KEEP_MS), &DONE_KEEP]);
    for j in &over { drop_job(app, j.id); }
    for bot in over.into_iter().map(|j| j.bot).collect::<HashSet<_>>() { copy_later(app, &bot); }
    let spaces: HashSet<String> = jobs(app, "1 = 1", &[]).into_iter().map(|j| j.workspace).collect();
    for ws in spaces {
        if app.hub.known(&ws) { continue }
        let due = { let mut g = app.bots.jobs.gone.lock().unwrap_or_else(|p| p.into_inner()); let due = g.get(&ws).is_none_or(|at| now - at >= GONE_EVERY_MS); if due { g.insert(ws.clone(), now); } due };
        if !due || !crate::bots::valid_workspace(&ws) || !matches!(app.core_get(&format!("/projects/{ws}")).await, Err(err) if crate::i18n::en(&err).starts_with("core 404")) { continue }
        tracing::info!("the workspace {ws} is gone — its bots' jobs are removed");
        let rooms = jobs(app, "workspace = ?1 AND room != ''", &[&ws]).into_iter().map(|j| j.room).collect::<Vec<_>>();
        let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE workspace = ?1", &[&ws]);
        let _ = app.store.jobs_exec("DELETE FROM bot_jobs WHERE workspace = ?1", &[&ws]);
        rooms_changed(app, rooms);
    }
}

/// A new run of job `j` for `due`, `how`, at `now`: on its way (`pending`) until its launch says otherwise.
fn new_run(app: &App, j: &Job, due: Option<i64>, how: &str, now: i64) -> JobRun {
    let mut r = JobRun { id: 0, job: j.id, bot: j.bot.clone(), workspace: j.workspace.clone(), due, at: now, how: how.into(), status: "pending".into(), kind: None, reason: None, inbox: None, updated_at: now, told: false, turn: None, turn_at: None, said: None, line: None, request: None };
    r.id = app.store.run_insert(&r).unwrap_or(0);
    r
}

/// The runs within a day of what bot `bot` has set itself, in its chats and in its rooms together (`posted`: roomjobs.rs).
pub(crate) fn day_runs(c: &rusqlite::Connection, bot: &str, now: i64) -> anyhow::Result<i64> { Ok(c.query_row("SELECT COUNT(*) FROM bot_job_runs WHERE bot = ?1 AND at > ?2 AND status IN ('pending', 'queued', 'delivered', 'posted') AND job IN (SELECT id FROM bot_jobs WHERE bot = ?1 AND made_by = 'bot')", rusqlite::params![bot, now - DAY_MS], |r| r.get(0))?) }

/// Whether a run of job `id` is still on its way — its record of the inbox open (a run whose record is gone, or closed without its
/// word reaching the run, is closed now: it holds nothing back).
fn open_run(app: &App, id: i64, now: i64) -> bool {
    let mut open = false;
    for mut r in app.store.job_runs(&format!("job = ?1 AND {OPEN}"), &[&id]).unwrap_or_default() {
        let state = r.inbox.and_then(|n| app.store.inbox_rows("n = ?1", &[&n]).ok()).and_then(|v| v.into_iter().next()).map(|e| e.state);
        if matches!(state.as_deref(), Some("waiting" | "delivering" | "queued")) { open = true; continue }
        if r.inbox.is_none() && now - r.at < MINUTE_MS { open = true; continue }
        r.status = if state.as_deref() == Some("delivered") { "delivered".into() } else { "failed".into() };
        if r.status == "failed" { (r.kind, r.reason) = (Some("lost".into()), Some(t!("the record of the run in the host's inbox got lost").into())); }
        r.updated_at = now;
        put_run(app, &r);
    }
    open
}

/// Job `j` of bot `b` launched (`how`: `schedule`, `at`, `now`; `due` — its minute or its term) at `now`: the run, or why not — a
/// refusal before anything went has no run (`not_taken` decides by the job's rule: the caller of a tick, the owner's words for "Run
/// now"), one after it has its run closed by the rule. "Run now" goes past the overlap; of a job whose term has come and waits it runs
/// the term.
async fn go(app: &Arc<App>, b: &Bot, j: &Job, how: &str, due: Option<i64>, now: i64) -> Result<JobRun, (String, String)> {
    let Some(_one) = launching(app, j.id) else { return Err(("busy".into(), said!("a run of this job is under way already").into())) };
    // the job and its bot as they are now, not as the tick read them at its start: one gone, one switched off — but for "Run now"
    // —, one whose term is done has no launch and no run
    let (Some(j), Ok(b)) = (job(app, j.id), crate::bots::one(app, &b.id)) else { return Err(("no_job".into(), No("no_job", None).words())) };
    // ("Run now" of a term already done is a run on trial, and the job stays done — the refusal `done` was a dead end to the owner)
    if j.done && how != "now" { return Err(("done".into(), said!("the job has already run at its due time — set a new due time for another run").into())) }
    if !j.enabled && how != "now" { return Err(("disabled".into(), said!("the job is off").into())) }
    // "Run now" of a job whose term has come and waits runs the term: the run is the term's — the one that waits goes on —, and it
    // closes it; of one whose term is ahead, or done, it is a run on trial, and the term stays as it is
    let asked = how == "now";
    let (how, due) = if asked && !j.done && j.cron.is_none() && j.at.is_some_and(|at| at <= now) { ("at", j.at) } else { (how, due) };
    let tz = crate::routines::owner_tz(app);
    // a waiting run of a job of a term goes on; else a new one
    let reuse = || j.last_run.and_then(|id| run_of(app, id)).filter(|r| r.status == "waiting" && how == "at");
    let refuse = |kind: &str, words: String| -> Result<JobRun, (String, String)> {
        if how != "now" { let r = reuse().unwrap_or_else(|| new_run(app, &j, due, how, now)); not_taken(app, &b, &j, r, kind, &words, now); copy_later(app, &b.id); }
        Err((kind.to_string(), words))
    };
    if j.made_by == "bot" && !b.requests_allowed.jobs { return refuse("off", said!("the owner has turned off “Set jobs for itself” for the bot — the jobs the bot set itself do not run").into()) }
    if !asked && open_run(app, j.id, now) { return refuse("overlap", said!("the job's previous run is not delivered yet").into()) }
    // the day limit holds the jobs the bot set itself — against a bot that sets itself too much; the owner's keep the owner's own limits,
    // the bot's budget and the spending stop
    if j.made_by == "bot" && app.store.read(|c| day_runs(c, &b.id, now)).unwrap_or(i64::MAX) >= DAY_RUNS {
        return refuse("day_limit", said!("the jobs the bot set itself already have {DAY_RUNS} runs in a day").into())
    }
    // its conversation is gone: the job moves to the common chat — these two fields alone, while it still names that one —, and its
    // next launch says so
    let gone = j.chat.as_deref().is_some_and(|c| !crate::botinbox::names_of(&b, c));
    if gone { let _ = app.store.jobs_exec("UPDATE bot_jobs SET chat = NULL, moved = 1 WHERE id = ?1 AND chat = ?2", &[&j.id, &j.chat]); }
    let moved = j.moved || gone;
    let Some(chat) = j.chat.clone().filter(|_| !gone).or_else(|| b.chat_session.clone()) else { return refuse("no_chat", said!("the bot has no main chat yet").into()) };
    if j.made_by == "bot" && !app.hub.running().contains(&b.workspace) { return refuse("workspace", said!("the workspace {} is not running — the bot's jobs do not wake it", b.workspace).into()) }
    let r = reuse().unwrap_or_else(|| new_run(app, &j, due, how, now));
    let mine = j.made_by == "bot";
    let what = mine.then(|| { let mut v = json!({ "id": j.id, "run": r.id, "name": j.name, "text": j.text, "made_at": local(tz, j.created_at), "zone": zone(tz) }); if let Some(c) = &j.cron { v["schedule"] = json!(c); } if let Some(a) = j.at { v["at"] = json!(local(tz, a)); } if moved { v["moved"] = json!(true); } v });
    match crate::botinbox::launch(app, &b, &chat, r.id, what, &j.text, &j.name, j.result_to == "none").await {
        crate::botinbox::Launch::Not(kind, words) => {
            let r = run_of(app, r.id).unwrap_or(r);
            if how == "now" { let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE id = ?1", &[&r.id]); } else { not_taken(app, &b, &j, r, &kind, &words, now); }
            copy_later(app, &b.id);
            Err((kind, words))
        }
        crate::botinbox::Launch::Went(e) => {
            let mut r = run_of(app, r.id).unwrap_or(r);
            // (a record made waiting — the owner's job for a stopped workspace — has said nothing to its run yet)
            if r.inbox.is_none() { r.inbox = Some(e.n); put_run(app, &r); }
            // (taken back by the adapter's word: its rule has closed the run — `moved`)
            if e.state == "removed" { copy_later(app, &b.id); return Err((e.why.unwrap_or_default(), e.error.unwrap_or_default())) }
            // (the move is said once: by this launch)
            if moved { let _ = app.store.jobs_exec("UPDATE bot_jobs SET moved = 0 WHERE id = ?1", &[&j.id]); }
            last(app, &r, (how == "at").then_some((true, None)));
            copy_later(app, &b.id);
            app.hub.bot_jobs_changed(&b.id);
            Ok(r)
        }
    }
}

/// The run `r` of job `j` of bot `b` was not taken (`kind`, the owner's words) at `now` — by the job's rule: "Run now" leaves no
/// run; a job of a term waits — one run for its waiting, its next try in `RETRY_MS`, `expired` `EXPIRE_MS` after its term —; a
/// schedule skips it, with a record — the same skip of the job within `SAME_SKIP_MS` makes no new one —, and the first skip by
/// the day budget or the spending stop is told the owner (`tell`), then at most once a day of a bot.
fn not_taken(app: &Arc<App>, b: &Bot, j: &Job, mut r: JobRun, kind: &str, words: &str, now: i64) {
    let j = job(app, j.id).unwrap_or_else(|| j.clone());
    if r.how == "now" { let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE id = ?1", &[&r.id]); return }
    // (what the history shows of the run before: a term that waits and is not taken again changes nothing the apps are told of)
    let before = (r.status.clone(), r.kind.clone());
    (r.kind, r.reason, r.updated_at) = (Some(kind.to_string()), Some(words.to_string()), now);
    if r.how == "at" {
        let over = kind == "expired" || r.due.or(j.at).is_some_and(|at| now - at >= EXPIRE_MS);
        r.status = if over { "expired".into() } else { "waiting".into() };
        if over { r.kind = Some("expired".into()); }
        put_run(app, &r);
        if (r.status.clone(), r.kind.clone()) != before { app.hub.bot_jobs_changed(&b.id); }
        last(app, &r, Some(if over { (true, None) } else { (false, Some(now + pause(r.due.or(j.at).unwrap_or(now), now))) }));
        // (a term that waits is tried again: no failure yet; one over is)
        if over { fault(app, b, &j, words, None, now); }
        return
    }
    let prev = app.store.job_runs("job = ?1 AND id != ?2 ORDER BY at DESC, id DESC LIMIT 1", &[&j.id, &r.id]).ok().and_then(|v| v.into_iter().next());
    if prev.as_ref().is_some_and(|p| p.status == "skipped" && p.kind.as_deref() == Some(kind) && now - p.at < SAME_SKIP_MS) {
        let _ = app.store.jobs_exec("DELETE FROM bot_job_runs WHERE id = ?1", &[&r.id]);
        return
    }
    r.status = "skipped".into();
    if matches!(kind, "budget" | "spending") && count(app, "bot_job_runs", "bot = ?1 AND told = 1 AND at > ?2", &[&b.id, &(now - DAY_MS)]) == 0 {
        r.told = true;
        tell(app, b, &j, words);
    }
    put_run(app, &r);
    last(app, &r, None);
    app.hub.bot_jobs_changed(&b.id);
    if !HOLDS.contains(&kind) { fault(app, b, &j, words, None, now); }
}

/// Job `j` of bot `b` failed at `now`: a run not delivered by a cause that is no hold of the owner's (`HOLDS`), or one whose turn ended in
/// an error — `why`, in the owner's words. The owner hears of it as of a skip by the day budget (`tell_line`): a push by the switch of the
/// errors and a line to the channels of the bot's conversation of the job, with the job's name and the cause, not its text — the first
/// failure at once; while the job goes on failing, at most once a day of the job (`fail_told_at`, in the store: a restart of the service
/// keeps it). A run that went well clears it (`went_well`). `body` — what the turn said of its failure (the engine's error): not in the
/// line, which is the service's words — it goes to the channels by the level of each binding, and in no push .
fn fault(app: &Arc<App>, b: &Bot, j: &Job, why: &str, body: Option<&str>, now: i64) {
    let due = app.store.jobs_exec("UPDATE bot_jobs SET fail_told_at = ?2 WHERE id = ?1 AND (fail_told_at IS NULL OR fail_told_at <= ?3)", &[&j.id, &now, &(now - DAY_MS)]).unwrap_or(0) > 0;
    if due { tell_line(app, b, j, &t!("the job “{}” failed: {why}", crate::botitems::line(&j.name, 60)), body, true); }
}

/// A run of job `job` went well — its turn ended with an answer or quietly, or it was delivered to an adapter that does not say how its
/// turn ends: the job fails no more, and its next failure is told at once.
fn went_well(app: &App, job: i64) { let _ = app.store.jobs_exec("UPDATE bot_jobs SET fail_told_at = NULL WHERE id = ?1 AND fail_told_at IS NOT NULL", &[&job]); }
/// Run `run` was delivered to an adapter that does not say how a turn ends (botinbox.rs: `taken` with nothing of its turn, or the way
/// of before): it went well, as far as anyone knows.
pub(crate) fn delivered_blind(app: &App, run: i64) { if let Some(r) = run_of(app, run) { went_well(app, r.job); } }

/// The owner hears of a run of job `j` skipped by the day budget or the spending stop: a push by the switch of the errors and a
/// line to the channels of the bot's conversation of the job.
fn tell(app: &Arc<App>, b: &Bot, j: &Job, words: &str) { tell_line(app, b, j, &t!("the job “{}” was skipped: {words}", crate::botitems::line(&j.name, 60)), None, false) }

/// The owner hears `text` of job `j` of bot `b` (`tell`, `fault`): a push by the switch of the errors and a line to the channels of the
/// bot's conversation of the job; `body` (`fault`) — to the channels alone, by the level of each binding; `failed` — a failure of the job
/// (`fault`), not a skip: the push's title says which.
fn tell_line(app: &Arc<App>, b: &Bot, j: &Job, text: &str, body: Option<&str>, failed: bool) {
    let (text, body) = (text.to_string(), body.map(str::to_string));
    #[cfg(test)]
    app.bots.jobs.told.lock().unwrap().push((b.id.clone(), text.clone()));
    let chat = j.chat.clone().or_else(|| b.chat_session.clone()).unwrap_or_default();
    crate::msgfirst::job(app, b, &chat, j.id, &text, body.as_deref());
    let (app, b, tag) = (app.clone(), b.clone(), format!("job-{}", j.id));
    tokio::spawn(async move {
        crate::channels::bot_job(&app, &b.workspace, &chat, &b.name, &text, body.as_deref()).await;
        crate::push::bot_job(&app, &b, &chat, &tag, &text, failed).await;
    });
}

/// What became of the record of the host's inbox of a run of a job (botinbox.rs `save`), at `now`: on its way — `pending`; in the
/// queue of its conversation — `queued`; its engine has it — `delivered` (a job of a term is over then); closed — by a word of the
/// adapter that holds the run (the bot's pause, "Stop everything", its day budget, the spending stop, an adapter of before) the
/// job's rule (`not_taken`); by any other (a refusal, the conversation closed, the tries spent, it may have reached the bot) —
/// `failed` with its word, and a job of a term tries again unless the run may have reached the bot.
pub(crate) fn moved(app: &Arc<App>, e: &crate::botinbox::Entry, now: i64) {
    let Some(mut r) = e.run.and_then(|id| run_of(app, id)) else { return };
    let status = match e.state.as_str() { "waiting" | "delivering" => "pending", "queued" => "queued", "delivered" => "delivered", _ => "closed" };
    if !matches!(r.status.as_str(), "pending" | "queued" | "waiting") { return }
    let fresh = r.inbox != Some(e.n);
    r.inbox = Some(e.n);
    let Some(j) = job(app, r.job) else { put_run(app, &r); return };
    if status != "closed" {
        if r.status == status { if fresh { put_run(app, &r); } return }
        (r.status, r.updated_at) = (status.into(), now);
        put_run(app, &r);
        last(app, &r, (status == "delivered" && r.how == "at").then_some((true, None)));
        app.hub.bot_jobs_changed(&r.bot);
        return
    }
    let why = e.why.clone().unwrap_or_else(|| "lost".into());
    let words = e.error.clone().unwrap_or_else(|| t!("the run was not delivered").into());
    put_run(app, &r);
    // taken out of its conversation's queue by the owner (the adapter's `removed`) or removed by the owner's "Remove" (`dismissed`):
    // the owner's decision — the run is skipped, and nothing tries it again: a job of a term is over, a schedule goes on by its
    // minutes
    if matches!(e.why.as_deref(), Some("removed" | "dismissed")) {
        (r.status, r.kind, r.reason, r.updated_at) = ("skipped".into(), Some("removed".into()), Some(REMOVED.into()), now);
        put_run(app, &r);
        last(app, &r, (r.how == "at").then_some((true, None)));
        app.hub.bot_jobs_changed(&r.bot);
        return
    }
    // (… and a run of the bot's job the owner's own doings held too long — a new sign-in of the bot, its settings on their way: botinbox.rs
    // `RUN_HELD_MS` — is skipped by the job's rule, with no failure)
    if crate::botinbox::declined(&why) || matches!(why.as_str(), "account" | "engine" | "settings") {
        if let Ok(b) = crate::bots::one(app, &r.bot) { not_taken(app, &b, &j, r, &why, &words, now); }
        return
    }
    // the owner closed the run's conversation while its record was on its way (`closed`): no failure, nothing told — the job goes on in
    // the bot's common chat by the rule of a job whose conversation is gone (`go`), a job of a term tries its term again there
    if why == "closed" {
        (r.status, r.kind, r.reason, r.updated_at) = ("skipped".into(), Some("closed".into()), Some(words.clone()), now);
        put_run(app, &r);
        let term = r.due.or(j.at);
        last(app, &r, (r.how == "at" && term.is_some_and(|at| now - at < EXPIRE_MS)).then(|| (false, Some(now + pause(term.unwrap_or(now), now)))));
        app.hub.bot_jobs_changed(&r.bot);
        return
    }
    (r.status, r.kind, r.reason, r.updated_at) = ("failed".into(), Some(why.clone()), Some(words.clone()), now);
    put_run(app, &r);
    let term = r.due.or(j.at);
    last(app, &r, (r.how == "at" && why != "unknown" && term.is_some_and(|at| now - at < EXPIRE_MS)).then(|| (false, Some(now + pause(term.unwrap_or(now), now)))));
    app.hub.bot_jobs_changed(&r.bot);
    if let Ok(b) = crate::bots::one(app, &r.bot) { fault(app, &b, &j, &words, None, now); }
}

/// How the turn of run `run` ended, as its adapter said it (botinbox.rs: the word of its record — `taken` with `turn`; or `unknown`, a
/// week of nothing), at `now`: the run keeps it — the word, when, the start of its last message, cleaned there —, once; and so does
/// its job, while the run is its last.
pub(crate) fn ended(app: &Arc<App>, run: i64, t: &crate::botinbox::Turn, now: i64) {
    let Some(r) = run_of(app, run).filter(|r| r.turn.is_none()) else { return };
    let at = t.at.unwrap_or(now);
    if let Err(e) = app.store.jobs_exec("UPDATE bot_job_runs SET turn = ?2, turn_at = ?3, said = ?4, updated_at = ?5 WHERE id = ?1", &[&r.id, &t.how, &at, &t.said, &now]) { tracing::warn!("run of job {}: how its turn ended was not recorded: {e:#}", r.job); return }
    let _ = app.store.jobs_exec("UPDATE bot_jobs SET last_turn = ?3, last_turn_at = ?4, last_said = ?5 WHERE id = ?1 AND last_run = ?2", &[&r.job, &r.id, &t.how, &at, &t.said]);
    copy_later(app, &r.bot);
    app.hub.bot_jobs_changed(&r.bot);
    // a turn that ended with an answer or quietly went well; one in an error is a failure of the job (`fault`) — stopped, or not known,
    // neither
    match t.how.as_str() {
        "answered" | "quiet" => went_well(app, r.job),
        // (the line says what happened in the service's words; what the engine said of it goes to the channels by their level — the run's
        // history keeps it)
        "error" => if let (Some(j), Ok(b)) = (job(app, r.job), crate::bots::one(app, &r.bot)) {
            fault(app, &b, &j, t!("the run's turn ended in an error"), t.said.as_deref(), now);
        },
        _ => {}
    }
    // … and the result of a job that goes to the channels: an answer — its line (`channel_line`, a task of its own: it goes out by the
    // channels' queue); a quiet turn — nothing, and the run says so
    if let Some(j) = job(app, r.job).filter(|j| j.result_to == "channels") {
        match t.how.as_str() {
            "answered" => if let Ok(b) = crate::bots::one(app, &r.bot) {
                let (app, said, r) = (app.clone(), t.said.clone().unwrap_or_default(), r.clone());
                tokio::spawn(async move { let line = channel_line(&app, &b, &j, &r, &said, now).await; let _ = app.store.jobs_exec("UPDATE bot_job_runs SET line = ?2, line_at = CASE WHEN ?2 = 'sent' THEN COALESCE(line_at, ?3) END WHERE id = ?1", &[&r.id, &line, &now]); app.hub.bot_jobs_changed(&r.bot); });
            },
            "quiet" => { let _ = app.store.jobs_exec("UPDATE bot_job_runs SET line = 'quiet' WHERE id = ?1", &[&r.id]); }
            _ => {}
        }
    }
}

/// The line of the result of run `r` of job `j` of bot `b` whose result goes to the channels: its turn ended with an answer — "job
/// 'name': the answer is ready" goes to the channels the owner bound to the bot's common chat, the way the line of "notify" goes
/// (channels.rs `bot_result`), and `said`, the start of the answer, with it by the level of each binding — none at "the fact only"; a
/// channel the end of this turn went to already by a binding of the run's own conversation gets no second one. Of a job the bot set each
/// line is a notification of the bot's: the switch "notify" and its limits hold it (botrequests.rs `notify_over`, which counts these
/// lines too) — its place among them taken in one write with the mark that it goes (`take_line`); the owner's jobs have none of them.
/// What became of it: `sent`, or why not — `off`, `unbound` (no channel bound to the common chat now), `same` (every one of them has had
/// the end of this turn), `bot_day`, `workspace_day` (a line that would go and has no place, a line that does not go takes none).
async fn channel_line(app: &Arc<App>, b: &Bot, j: &Job, r: &JobRun, said: &str, now: i64) -> &'static str {
    let mine = j.made_by == "bot";
    if mine && !b.requests_allowed.notify { return "off" }
    let Some(common) = b.chat_session.clone() else { return "unbound" };
    let all = crate::channels::bindings(app);
    let bound = crate::channels::bot_bindings(&all, &b.workspace, &common);
    // (the whole of it stands in his topic of a messenger, where he writes first: msgfirst.rs)
    let there = crate::msgfirst::there(app, &b.workspace, &common);
    if bound.iter().all(|x| there.contains(&x.channel)) && !there.is_empty() { return "sent" }
    if bound.is_empty() { return "unbound" }
    // (the conversation the run went to: its record's)
    let chat = r.inbox.and_then(|n| app.store.inbox_rows("n = ?1", &[&n]).ok()).and_then(|v| v.into_iter().next()).map(|e| e.chat).or_else(|| j.chat.clone()).unwrap_or_else(|| common.clone());
    let mut skip = crate::channels::turn_channels(&all, &b.workspace, &chat);
    skip.extend(there);
    if bound.iter().all(|x| skip.contains(&x.channel)) { return "same" }
    if mine && !take_line(app, b, r.id, now) { return crate::botrequests::notify_over(app, &b.workspace, &b.id, now).unwrap_or("bot_day") }
    let line = t!("the job “{}”: the answer is ready", crate::botitems::line(&j.name, 60));
    if crate::channels::bot_result(app, &b.workspace, &common, &b.name, &line, said, &skip).await == 0 { return "same" }
    "sent"
}

/// The place of the line of run `run` of a job bot `b` set among the bot's notifications, taken at `now`: the run is marked as its line goes
/// (`line` `sent`, `line_at`) in the very write that counts the bot's and its workspace's notifications done within a day and the lines that
/// went — of two results at once only one takes the last place. False — no place.
fn take_line(app: &App, b: &Bot, run: i64, now: i64) -> bool {
    use crate::botrequests::{NOTIFY_BOT_DAY, NOTIFY_WORKSPACE_DAY};
    let mine = "job IN (SELECT id FROM bot_jobs WHERE made_by = 'bot')";
    let n = |col: &str, key: &str| format!("(SELECT COUNT(*) FROM bot_requests WHERE {col} = {key} AND kind = 'notify' AND state = 'done' AND decided_at > ?5) + (SELECT COUNT(*) FROM bot_job_runs WHERE {col} = {key} AND line = 'sent' AND COALESCE(line_at, at) > ?5 AND {mine})");
    let sql = format!("UPDATE bot_job_runs SET line = 'sent', line_at = ?2 WHERE id = ?1 AND {} < {NOTIFY_BOT_DAY} AND {} < {NOTIFY_WORKSPACE_DAY}", n("bot", "?3"), n("workspace", "?4"));
    app.store.jobs_exec(&sql, &[&run, &now, &b.id, &b.workspace, &(now - DAY_MS)]).unwrap_or(0) > 0
}

/// The lines of the results of the jobs bots set that went to the channels since `since`: of bot `key` (`by` — `bot`) or of the bots of
/// workspace `key` (`workspace`), by the moment each went (`line_at`; one of before — by its run's start). Each is a notification of the
/// bot's (botrequests.rs `notify_used`: the limits count them, and the ledger shows them). None — the count failed: the limits refuse
/// then (`notify_over`), and the ledger shows none (`limits_of`).
pub(crate) fn lines_counted(app: &App, by: &str, key: &str, since: i64) -> Option<i64> {
    let col = if by == "bot" { "bot" } else { "workspace" };
    app.store.jobs_count("bot_job_runs", &format!("{col} = ?1 AND line = 'sent' AND COALESCE(line_at, at) > ?2 AND job IN (SELECT id FROM bot_jobs WHERE made_by = 'bot')"), &[&key, &since]).ok().map(|n| n.max(0))
}

// ---- the owner's routes ----

type R = Result<Json<Value>, Bad>;
/// A refusal of these routes: an `ApiError` with its kind beside the words (`{error, kind}`) — the form knows the field it stands at by it, in
/// whichever language the words are.
#[derive(Debug)]
pub struct Bad(pub StatusCode, pub crate::i18n::Said, pub &'static str);
impl From<ApiError> for Bad { fn from(ApiError(c, m): ApiError) -> Self { Bad(c, m, "") } }
impl From<anyhow::Error> for Bad { fn from(e: anyhow::Error) -> Self { ApiError::from(e).into() } }
impl From<Bad> for ApiError { fn from(Bad(c, m, _): Bad) -> Self { ApiError(c, m) } }
impl From<Bad> for crate::botinbox::Said { fn from(Bad(c, m, _): Bad) -> Self { ApiError(c, m).into() } }
impl axum::response::IntoResponse for Bad {
    fn into_response(self) -> axum::response::Response { let mut v = crate::i18n::body(&self.1); if !self.2.is_empty() { v["kind"] = json!(self.2); } (self.0, Json(v)).into_response() }
}
fn refused(n: No) -> Bad { Bad(if n.0 == "no_job" { StatusCode::NOT_FOUND } else { StatusCode::BAD_REQUEST }, crate::i18n::Said::of(|| n.words()), if n.1 == Some("never") { "never" } else { n.0 }) }

/// `GET /agents/api/bots/{id}/jobs`: the bot's jobs (`public`), the oldest first; the owner's clock now (`now` ms, `now_local`,
/// `zone`), the limits (`limits`), how many more the bot may set itself (`left`), whether the owner lets it (`allowed`).
pub async fn list(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let b = crate::bots::one(&app, &id)?;
    let (tz, now) = (crate::routines::owner_tz(&app), now_ms());
    let all: Vec<Value> = jobs(&app, "bot = ?1 ORDER BY id", &[&b.id]).iter().map(|j| public(&app, j, tz, now)).collect();
    Ok(Json(json!({ "jobs": all, "now": now, "now_local": local(tz, now), "zone": zone(tz), "limits": limits(), "left": left(&app, &b), "allowed": b.requests_allowed.jobs })))
}

/// The jobs a new bot is made with, checked before the bot is made (`bots::create`): a list, each as the route below takes it. `bot` — its
/// record, not saved yet.
pub(crate) fn new_ones(app: &App, bot: &Bot, list: Option<&Value>) -> Result<Vec<Value>, ApiError> {
    let bad = |m: crate::i18n::Said| ApiError(StatusCode::BAD_REQUEST, m);
    let list = match list { None | Some(Value::Null) => return Ok(Vec::new()), Some(Value::Array(a)) if a.len() <= NEW_JOBS => a, Some(_) => return Err(bad(said!("the new bot's jobs must be a list of {NEW_JOBS} at most"))) };
    let now = now_ms();
    list.iter().map(|j| {
        let mut j = j.clone();
        // (it has no job yet to change, and no conversation but the main chat it will get)
        if let Some(o) = j.as_object_mut() { o.remove("job"); o.remove("chat"); } else { return Err(refused(No("invalid", None)).into()) }
        asked(app, bot, &j, None, true, now).map_err(|n| refused(n).into())
    }).collect()
}
/// … and saved once the bot is there: all of them, or none.
pub(crate) fn add_new(app: &Arc<App>, bot: &Bot, jobs: &[Value]) -> Result<(), ApiError> {
    let mut made = Vec::new();
    for j in jobs {
        match set(app, bot, "owner", j, now_ms()) {
            Some(one) => made.push(one.id),
            None => { for id in made { drop_job(app, id); } return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("the job was not saved — the bot was not created").into())) }
        }
    }
    if !jobs.is_empty() { copy_later(app, &bot.id); }
    Ok(())
}

/// `POST /agents/api/bots/{id}/jobs {name?, text, schedule | at | minutes, chat?, enabled?}`: the owner's job for the bot — its text
/// the owner's word. `schedule` — cron of the owner's clock (no oftener than every `GAP_MIN` minutes); `at` — `YYYY-MM-DD HH:MM` of
/// the owner's clock or a moment (ms); `minutes` — from now; `chat` — a conversation of the bot (none, null — its common chat). The
/// job (`public`); a refusal — 400 in words, and its kind.
pub async fn create(State(app): State<Arc<App>>, Path(id): Path<String>, Json(mut body): Json<Value>) -> R {
    let b = crate::bots::one(&app, &id)?;
    let now = now_ms();
    if let Some(o) = body.as_object_mut() { o.remove("job"); }
    let data = asked(&app, &b, &body, None, true, now).map_err(refused)?;
    let j = set(&app, &b, "owner", &data, now).ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("the job was not saved").into()))?;
    copy_later(&app, &b.id);
    Ok(Json(public(&app, &j, crate::routines::owner_tz(&app), now)))
}

/// `PUT /agents/api/bots/{id}/jobs/{job}` — what the body names of `create`'s fields, and `enabled`: any job of the bot, the bot's own
/// too (it stays the bot's: its runs come as events of the system). The job (`public`).
pub async fn update(State(app): State<Arc<App>>, Path((id, n)): Path<(String, i64)>, Json(mut body): Json<Value>) -> R {
    let b = crate::bots::one(&app, &id)?;
    let now = now_ms();
    if !body.is_object() { return Err(refused(No("invalid", None))) }
    body["job"] = json!(n);
    let data = asked(&app, &b, &body, None, true, now).map_err(refused)?;
    let j = set(&app, &b, "owner", &data, now).ok_or_else(|| refused(No("no_job", None)))?;
    copy_later(&app, &b.id);
    Ok(Json(public(&app, &j, crate::routines::owner_tz(&app), now)))
}

/// `DELETE /agents/api/bots/{id}/jobs/{job}`: the job goes, with its runs (a run on its way goes on).
pub async fn remove(State(app): State<Arc<App>>, Path((id, n)): Path<(String, i64)>) -> Result<StatusCode, ApiError> {
    let b = crate::bots::one(&app, &id)?;
    of_bot(&app, &b, n, true).map_err(refused)?;
    drop_job(&app, n);
    copy_later(&app, &b.id);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /agents/api/bots/{id}/jobs/{job}/run`: "Run now" — past the overlap; any other refusal in words (409, `{error, kind}`),
/// with no run. The run.
pub async fn run_now(State(app): State<Arc<App>>, Path((id, n)): Path<(String, i64)>) -> Result<Json<Value>, crate::botinbox::Said> {
    let b = crate::bots::one(&app, &id)?;
    let j = of_bot(&app, &b, n, true).map_err(refused)?;
    if !j.room.is_empty() {
        let refused = |w: &str| crate::botinbox::Said(StatusCode::CONFLICT, json!({ "error": crate::roomjobs::is(&app, w, &j.bot), "kind": if matches!(w, "busy" | "stands" | "money") { format!("room_{w}") } else { w.into() } }));
        if let Some(w) = crate::roomjobs::by_hand(&app, &j, &uuid::Uuid::new_v4().simple().to_string(), now_ms()).await? { return Err(refused(w)) }
        return Ok(Json(crate::roomjobs::last_run(&app, j.id).map(|(r, l)| run_shown(r, l)).unwrap_or(Value::Null)))
    }
    match go(&app, &b, &j, "now", None, now_ms()).await {
        Ok(r) => Ok(Json(json!(run_of(&app, r.id).unwrap_or(r)))),
        Err((kind, words)) => Err(crate::botinbox::Said(StatusCode::CONFLICT, json!({ "error": words, "kind": kind }))),
    }
}

/// `GET /agents/api/bots/{id}/jobs/{job}/runs`: the job's runs, the newest first (the last 100).
pub async fn runs(State(app): State<Arc<App>>, Path((id, n)): Path<(String, i64)>) -> R {
    let b = crate::bots::one(&app, &id)?;
    let j = of_bot(&app, &b, n, true).map_err(refused)?;
    if !j.room.is_empty() {
        let all = app.store.read(|c| crate::store::runs_in(c, &format!("job = ?1 AND {} ORDER BY id DESC LIMIT 100", crate::roomjobs::SHOWN), &[&n])?.into_iter().map(|r| { let l = crate::roomjobs::last_for_bots(c, &r)?; Ok(run_shown(r, l)) }).collect::<anyhow::Result<Vec<_>>>())?;
        return Ok(Json(json!({ "runs": all })))
    }
    Ok(Json(json!({ "runs": app.store.job_runs("job = ?1 ORDER BY at DESC, id DESC LIMIT 100", &[&n])? })))
}

/// A run of a job the bot has set in a room, in the words this list has for how a run ended (roomjobs.rs `last_for_bots`).
fn run_shown(mut r: JobRun, (status, kind, turn): (&'static str, Option<String>, Option<&'static str>)) -> Value {
    if status == "waiting" { r.reason = Some(crate::roomjobs::was("stands").into()); }
    (r.status, r.kind, r.turn) = (status.into(), kind, turn.map(str::to_string));
    json!(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Query;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};

    const WS: &str = "orbit-api";
    const PILOT: &str = "a1b2c3d4e5f6";
    const OWL: &str = "b1b2c3d4e5f6";
    const CHAT: &str = "c0000000-0000-4000-8000-a1b2c3d4e5f6";
    const THREAD: &str = "c0000000-0000-4000-8000-0000000000a1";
    const OWL_CHAT: &str = "c0000000-0000-4000-8000-b1b2c3d4e5f6";

    /// A fake core: the project and the adapter's health (`old` — an adapter that knows no runs of the jobs), the route of the
    /// inbox (what was posted; `replies` — its answers, `queued` when none), the files written into the workspace.
    #[derive(Default)]
    struct Core { posts: Mutex<Vec<Value>>, replies: Mutex<VecDeque<Value>>, files: Mutex<Vec<(String, Value)>>, old: AtomicBool, silent: AtomicBool,
        /// the route of the inbox holds its answer while this is on (a slow adapter); the core's answer of a project by its name (`gone`:
        /// a code), and the projects it was asked of
        hold: AtomicBool, gone: Mutex<HashMap<String, u16>>, asked: Mutex<Vec<String>>,
        /// the adapter's word of the numbers it knows (`GET …/inbox?n=`), by number
        states: Mutex<HashMap<i64, Value>> }
    impl Core {
        fn posts(&self) -> Vec<Value> { self.posts.lock().unwrap().clone() }
        fn copies(&self) -> Vec<Value> { self.files.lock().unwrap().iter().filter(|(p, _)| p.ends_with("/jobs.json")).map(|(_, v)| v.clone()).collect() }
    }
    /// The decision on what a bot asks for this very moment.
    fn decide(app: &App, bot: &Bot, kind: &str, chat: &str, data: &Value, now: i64) -> Result<Value, No> { super::decide(app, bot, kind, (chat, now), data, now) }
    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        type S = State<Arc<Core>>;
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                c.asked.lock().unwrap().push(p.clone());
                let code = c.gone.lock().unwrap().get(&p).copied();
                match code { Some(code) => (StatusCode::from_u16(code).unwrap_or(StatusCode::NOT_FOUND), Json(json!({ "error": "no such project" }))), None => (StatusCode::OK, Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": "running" } }))) }
            }))
            .route("/api/agents/budgets/state", axum::routing::get(|| async { Json(json!([])) }))
            .route("/api/agents/notify", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move { if c.silent.load(Ordering::SeqCst) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) } (StatusCode::OK, Json(json!({ "bot_inbox": 1, "bot_jobs": if c.old.load(Ordering::SeqCst) { 0 } else { 1 } }))) }))
            .route("/api/projects/{p}/bots/{id}/inbox", axum::routing::post(|State(c): S, Json(b): Json<Value>| async move {
                c.posts.lock().unwrap().push(b);
                while c.hold.load(Ordering::SeqCst) { tokio::time::sleep(std::time::Duration::from_millis(5)).await; }
                // (a reply `{"http": code}` — the adapter's failure of that code)
                let r = c.replies.lock().unwrap().pop_front().unwrap_or(json!({ "state": "queued" }));
                (r["http"].as_u64().and_then(|h| StatusCode::from_u16(h as u16).ok()).unwrap_or(StatusCode::OK), Json(r))
            }).get(|State(c): S, Query(q): Query<HashMap<String, String>>| async move {
                let asked: Vec<i64> = q.get("n").map(|l| l.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
                let st = c.states.lock().unwrap();
                Json(json!({ "states": asked.iter().filter_map(|n| st.get(n).cloned()).collect::<Vec<_>>(), "v": 1 }))
            }))
            .route("/api/projects/{p}/fs/file", axum::routing::put(|State(c): S, Query(q): Query<HashMap<String, String>>, body: String| async move { c.files.lock().unwrap().push((q.get("path").cloned().unwrap_or_default(), serde_json::from_str(&body).unwrap_or(Value::Null))); StatusCode::NO_CONTENT }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("settings", &json!({ "timezone": "Asia/Dubai" })).unwrap();
        app.store.put_kv("bots", &json!([
            { "id": PILOT, "workspace": WS, "name": "Pilot", "slug": "pilot", "chat_session": CHAT, "threads": [{ "session": THREAD, "kind": "chat", "created_at": 1 }] },
            { "id": OWL, "workspace": WS, "name": "Owl", "slug": "owl", "chat_session": OWL_CHAT }])).unwrap();
        running(&app, true);
        (app, core, dir)
    }
    fn running(app: &App, on: bool) { app.hub.set_projects(vec![json!({ "name": WS, "status": if on { "running" } else { "stopped" }, "hub": true, "sessions": [], "ptys": [] })]); }
    fn bot(app: &App, id: &str) -> Bot { crate::bots::one(app, id).unwrap() }
    /// A job put straight into the store (any schedule: the limits are the requests' and the routes').
    fn mk(app: &App, bot: &str, made_by: &str, cron: Option<&str>, at: Option<i64>, chat: Option<&str>, now: i64) -> Job {
        let mut j = Job { id: 0, workspace: WS.into(), bot: bot.into(), made_by: made_by.into(), chat: chat.map(str::to_string), name: "Morning digest".into(), text: "Gather what has changed overnight".into(), cron: cron.map(str::to_string), at, enabled: true, created_at: now, updated_at: now,
            last_run: None, last_status: None, last_kind: None, last_at: None, minute: Some(now.div_euclid(MINUTE_MS) - 1), moved: false, retry_at: None, done: false, last_turn: None, last_turn_at: None, last_said: None, result_to: "chat".into(), room: String::new(), asks: "lead".into(), rid: None };
        j.id = app.store.job_insert(&j).unwrap();
        j
    }
    fn runs_of(app: &App, job: i64) -> Vec<JobRun> { app.store.job_runs("job = ?1 ORDER BY id", &[&job]).unwrap() }
    fn ms(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 { Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp_millis() }
    async fn eventually(what: &str, ok: impl Fn() -> bool) { for _ in 0..300 { if ok() { return } tokio::time::sleep(std::time::Duration::from_millis(10)).await; } panic!("not in 3 s: {what}"); }

    /// A bot sets a job by a schedule or by a term as the owner said it, on the owner's clock (Asia/Dubai, UTC+4): the host turns
    /// it into moments and says when it first runs and what the owner's clock says now. A term in minutes is from now.
    #[tokio::test]
    async fn a_bot_sets_a_job_on_the_owners_clock_and_hears_when_it_first_runs() {
        let (app, _core, dir) = rig().await;
        let b = bot(&app, PILOT);
        let now = ms(2026, 12, 17, 12, 0);
        let d = decide(&app, &b, SET, THREAD, &json!({ "name": "Digest", "text": "Gather the news", "schedule": "0  9 * * *" }), now).unwrap();
        assert_eq!(d, json!({ "job": null, "name": "Digest", "text": "Gather the news", "schedule": "0 9 * * *", "chat": THREAD }));
        let said = act(&app, &b, SET, &d, now);
        assert_eq!((said["next"].clone(), said["now"].clone(), said["zone"].clone(), said["enabled"].clone()), (json!("2026-12-18 09:00"), json!("2026-12-17 16:00"), json!("Asia/Dubai"), json!(true)));
        // a date and time of the owner's clock, in the common chat
        let d = decide(&app, &b, SET, THREAD, &json!({ "text": "Remind me to renew the domain", "at": "2027-01-20 09:00", "where": "common" }), now).unwrap();
        assert_eq!((d["at"].as_i64(), d["chat"].clone()), (Some(ms(2027, 1, 20, 5, 0)), Value::Null));
        let said = act(&app, &b, SET, &d, now);
        let j = job(&app, said["job"].as_i64().unwrap()).unwrap();
        assert_eq!((said["next"].clone(), j.name.as_str(), j.chat.clone(), j.made_by.as_str()), (json!("2027-01-20 09:00"), "Remind me to renew the domain", None, "bot"));
        // … in the common chat when it asks from there; in minutes from now
        let d = decide(&app, &b, SET, CHAT, &json!({ "text": "x", "minutes": 90 }), now).unwrap();
        assert_eq!((d["at"].as_i64(), d["chat"].clone()), (Some(now + 90 * MINUTE_MS), Value::Null));
        // a time the clock of the zone skips is the hour after it (Berlin, the spring change)
        assert_eq!(from_local(Some("Europe/Berlin".parse().unwrap()), "2027-03-28 02:30"), Some(ms(2027, 3, 28, 1, 30)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every limit of a request of the jobs refuses it by its word: 10 jobs a bot set itself, 30 of a workspace; a schedule
    /// oftener than every 15 minutes; a term past or further than 366 days; a text over 2,000; what is no schedule, no time, or
    /// not enough.
    #[tokio::test]
    async fn the_limits_of_the_jobs_refuse_by_their_words() {
        let (app, _core, dir) = rig().await;
        let b = bot(&app, PILOT);
        let now = now_ms();
        let why = |d: Value| decide(&app, &b, SET, CHAT, &d, now).err();
        let n = |w: &'static str| Some(No(w, None));
        assert_eq!(why(json!({ "text": "x", "schedule": "*/10 * * * *" })), n("too_often"), "the limit of the frequency");
        assert_eq!(why(json!({ "text": "x", "schedule": "55,5 9,10 * * *" })), n("too_often"), "across the turn of an hour");
        assert_eq!(why(json!({ "text": "x", "schedule": "*/15 * * * *" })), None);
        assert_eq!(why(json!({ "text": "x", "schedule": "61 * * * *" })), n("bad_schedule"));
        assert_eq!(why(json!({ "text": "x", "at": "2020-01-01 09:00" })), n("past"));
        assert_eq!(why(json!({ "text": "x", "at": local(crate::routines::owner_tz(&app), now + 367 * DAY_MS) })), n("too_far"));
        assert_eq!(why(json!({ "text": "x", "at": "20 January" })), n("bad_time"));
        assert_eq!(why(json!({ "text": "x", "minutes": 0 })), n("bad_time"));
        assert_eq!(why(json!({ "text": "x", "minutes": 367 * 1440 })), n("too_far"));
        assert_eq!(why(json!({ "text": "ü".repeat(TEXT_MAX + 1), "minutes": 5 })), n("too_long"));
        assert_eq!(why(json!({ "name": "ü".repeat(NAME_MAX + 1), "text": "x", "minutes": 5 })), n("too_long"));
        assert_eq!(why(json!({ "text": "ü".repeat(TEXT_MAX), "minutes": 5 })), None);
        for d in [json!({ "text": "x" }), json!({ "minutes": 5 }), json!({ "text": "x", "minutes": 5, "schedule": "0 9 * * *" }), json!({ "text": " \u{200B} ", "minutes": 5 }), json!({ "text": "x", "minutes": 5, "where": "there" })] { assert_eq!(why(d.clone()), n("invalid"), "{d}"); }
        // ten of the bot's own: the eleventh refused; the owner's do not count
        for _ in 0..10 { act(&app, &b, SET, &decide(&app, &b, SET, CHAT, &json!({ "text": "x", "minutes": 5 }), now).unwrap(), now); }
        mk(&app, PILOT, "owner", Some("0 9 * * *"), None, None, now);
        assert_eq!(why(json!({ "text": "x", "minutes": 5 })), Some(No("limit", Some("bot_jobs"))));
        // thirty of the workspace's bots
        let owl = bot(&app, OWL);
        for k in 0..20 { if k < 10 { act(&app, &owl, SET, &json!({ "job": null, "text": "x", "at": now + DAY_MS }), now); } else { mk(&app, OWL, "bot", None, Some(now + DAY_MS), None, now); } }
        let third: Bot = serde_json::from_value(json!({ "id": "c1b2c3d4e5f6", "workspace": WS, "name": "Lynx", "chat_session": OWL_CHAT })).unwrap();
        assert_eq!(decide(&app, &third, SET, OWL_CHAT, &json!({ "text": "x", "minutes": 5 }), now).err(), Some(No("limit", Some("workspace_jobs"))));
        assert_eq!(left(&app, &b), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot changes and cancels only the jobs it set: the owner's job it sees and does not change (`not_yours`), another bot's or
    /// one that is not there is no job of its (`no_job`). A change keeps what it does not name; a new time starts anew.
    #[tokio::test]
    async fn a_bot_changes_and_cancels_its_own_jobs_and_not_the_owners() {
        let (app, _core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let own = mk(&app, PILOT, "bot", Some("0 9 * * *"), None, Some(THREAD), now - DAY_MS);
        let owners = mk(&app, PILOT, "owner", Some("0 10 * * *"), None, None, now);
        let owls = mk(&app, OWL, "bot", Some("0 10 * * *"), None, None, now);
        assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "job": owners.id, "text": "y" }), now).err(), Some(No("not_yours", None)));
        assert_eq!(decide(&app, &b, CANCEL, CHAT, &json!({ "job": owners.id }), now).err(), Some(No("not_yours", None)));
        assert_eq!(decide(&app, &b, CANCEL, CHAT, &json!({ "job": owls.id }), now).err(), Some(No("no_job", None)));
        assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "job": 999 }), now).err(), Some(No("no_job", None)));
        assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "job": own.id }), now).err(), Some(No("invalid", None)), "nothing to change");
        let d = decide(&app, &b, SET, CHAT, &json!({ "job": own.id, "schedule": "30 8 * * 1-5" }), now).unwrap();
        act(&app, &b, SET, &d, now);
        let j = job(&app, own.id).unwrap();
        assert_eq!((j.cron.as_deref(), j.text.as_str(), j.chat.as_deref(), j.minute), (Some("30 8 * * 1-5"), "Gather what has changed overnight", Some(THREAD), Some(now.div_euclid(MINUTE_MS))));
        act(&app, &b, CANCEL, &decide(&app, &b, CANCEL, CHAT, &json!({ "job": own.id }), now).unwrap(), now);
        assert!(job(&app, own.id).is_none() && job(&app, owners.id).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's switch "set jobs for itself" off: a request to set or change a job is refused `off` — to cancel one the bot may
    /// still —, and a job the bot set runs not (skipped `off`); the owner's own job runs.
    #[tokio::test]
    async fn the_owners_switch_off_refuses_the_bots_jobs_and_runs_them_not() {
        let (app, core, dir) = rig().await;
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["requests_allowed"] = json!({ "notify": true, "jobs": false });
        app.store.put_kv("bots", &all).unwrap();
        let (b, now) = (bot(&app, PILOT), now_ms());
        let (own, owners) = (mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now), mk(&app, PILOT, "owner", Some("0 9 * * *"), None, None, now));
        assert!(!b.requests_allowed.kind(SET) && b.requests_allowed.kind(CANCEL));
        assert_eq!(go(&app, &b, &own, "schedule", Some(now), now).await.unwrap_err().0, "off");
        assert_eq!((runs_of(&app, own.id)[0].status.as_str(), runs_of(&app, own.id)[0].kind.as_deref()), ("skipped", Some("off")));
        assert_eq!(go(&app, &b, &owners, "schedule", Some(now), now).await.unwrap().status, "queued");
        assert_eq!(core.posts().len(), 1, "only the owner's job went");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The scheduler: a schedule is due by its own minute — at the minute (on the owner's clock), not twice; after a stop of the
    /// service the newest minute missed is caught up within half the period, past it the run is skipped `missed`; a term is
    /// launched with the first tick after it, a day late too, not before its next try, and is over 7 days after it.
    #[tokio::test]
    async fn the_scheduler_fires_catches_up_and_tells_what_was_missed() {
        let (app, _core, dir) = rig().await;
        let tz = crate::routines::owner_tz(&app);
        let at9 = ms(2026, 12, 18, 5, 0);
        let mut j = mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, at9 - 3600_000);
        let mut other = mk(&app, PILOT, "bot", Some("*/30 * * * *"), None, None, at9 - 3600_000);
        (j.minute, other.minute) = (Some(at9 / MINUTE_MS - 1), Some(at9 / MINUTE_MS - 40));
        assert_eq!(due(&app, &j, tz, at9 + 5_000), Due::Fire(at9));
        assert_eq!(due(&app, &job(&app, j.id).unwrap(), tz, at9 + 30_000), Due::No, "the same minute once");
        assert_eq!(job(&app, j.id).unwrap().minute, Some(at9 / MINUTE_MS), "kept in the store");
        // each job by its own minute: the half-hourly one has not looked since 40 minutes before
        assert_eq!(due(&app, &other, tz, at9 + 5_000), Due::Fire(at9));
        // the service was down from 08:50 to 09:40: the daily one is caught up, the half-hourly one is 10 minutes late — its turn
        let late = |minute: i64, now: i64, cron: &str| { let mut x = mk(&app, PILOT, "bot", Some(cron), None, None, now); x.minute = Some(minute); app.store.job_put(&x).unwrap(); due(&app, &x, tz, now) };
        assert_eq!(late(at9 / MINUTE_MS - 10, at9 + 40 * MINUTE_MS, "0 9 * * *"), Due::Fire(at9));
        assert_eq!(late(at9 / MINUTE_MS - 10, at9 + 3 * 3600_000, "0 9 * * *"), Due::Missed(at9), "past two hours");
        assert_eq!(late(at9 / MINUTE_MS - 10, at9 + 20 * MINUTE_MS, "0,30 * * * *"), Due::Missed(at9), "past half its period");
        // a term: with the first tick after it — a day late too —, not before its next try, over 7 days after it
        let mut t = mk(&app, PILOT, "bot", None, Some(at9), None, at9 - DAY_MS);
        assert_eq!((due(&app, &t, tz, at9 - 1), due(&app, &t, tz, at9 + DAY_MS)), (Due::No, Due::Term(at9)));
        t.retry_at = Some(at9 + DAY_MS + MINUTE_MS);
        assert_eq!((due(&app, &t, tz, at9 + DAY_MS), due(&app, &t, tz, at9 + DAY_MS + MINUTE_MS)), (Due::No, Due::Term(at9)));
        assert_eq!(due(&app, &t, tz, at9 + EXPIRE_MS), Due::Expired);
        // a missed run is told once within 20 hours
        let b = bot(&app, PILOT);
        for k in 0..2 { let r = new_run(&app, &j, Some(at9), "schedule", at9 + k); not_taken(&app, &b, &j, r, "missed", "the service was not running", at9 + k); }
        assert_eq!(runs_of(&app, j.id).iter().map(|r| (r.status.as_str(), r.kind.as_deref())).collect::<Vec<_>>(), [("skipped", Some("missed"))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A run of a job the bot set goes as a record of the inbox of its own kind (`job`, the event the adapter tells from the
    /// job's fields), counted apart from the owner's 50, never "not delivered": a record that does not go is closed and its run
    /// says why. The run before it not delivered yet holds the next back (`overlap`, one record within 20 hours); "Run now"
    /// goes past it. The tick launches what is due; the copy of the jobs is laid in the bot's home.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_run_of_a_bots_job_is_an_event_of_its_own_count_and_no_card() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let j = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(THREAD), now);
        tick(&app, now).await;
        assert_eq!(core.posts().len(), 1, "launched by the tick");
        let p = &core.posts()[0];
        assert_eq!((p["kind"].as_str(), p["chat"].as_str(), p["job"]["id"].as_i64(), p["job"]["name"].as_str(), p["job"]["text"].as_str(), p["job"]["schedule"].as_str(), p["content"].is_null()), (Some("job"), Some(THREAD), Some(j.id), Some("Morning digest"), Some("Gather what has changed overnight"), Some("* * * * *"), true));
        let r = runs_of(&app, j.id).remove(0);
        let e = app.store.inbox_rows("n = ?1", &[&r.inbox.unwrap()]).unwrap().remove(0);
        assert_eq!((r.status.as_str(), e.kind.as_str(), e.run, e.state.as_str(), job(&app, j.id).unwrap().last_status.as_deref()), ("queued", "job", Some(r.id), "queued", Some("queued")));
        // not in the owner's list, not in the owner's count
        let Json(l) = crate::botinbox::list(State(app.clone()), Path(PILOT.to_string()), Query(serde_json::from_value(json!({})).unwrap())).await.unwrap();
        assert_eq!((l["entries"].as_array().unwrap().len(), l["counts"]["queued"].clone()), (0, json!(0)));
        // fifty runs on their way take no room of the owner's 50: a message of the owner's is still recorded
        for _ in 0..50 { app.store.inbox_exec("INSERT INTO bot_inbox (workspace, bot, chat, kind, body, state, next_at, created_at, updated_at, run) VALUES (?1, ?2, ?3, 'job', 'null', 'queued', 0, 0, 0, ?4)", &[&WS, &PILOT, &THREAD, &r.id]).unwrap(); }
        let m = crate::scheduled::Scheduled { id: "sm1".into(), project: WS.into(), session: CHAT.into(), content: "Hello".into(), at: 0, status: "pending".into(), created_at: 0, sent_at: None, error: None, note: None, inbox: None };
        assert!(matches!(crate::botinbox::scheduled(&app, &m), Some(Ok(_))), "{:?}", crate::botinbox::scheduled(&app, &m));
        app.store.inbox_exec("DELETE FROM bot_inbox WHERE body = 'null' AND kind = 'job' AND state = 'queued' AND next_at = 0", &[]).unwrap();
        // the run before not delivered: the next is skipped `overlap`, once within 20 hours; "Run now" goes past it
        assert_eq!(go(&app, &b, &j, "schedule", Some(now), now).await.unwrap_err().0, "overlap");
        assert_eq!(go(&app, &b, &j, "schedule", Some(now), now + 1).await.unwrap_err().0, "overlap");
        assert_eq!(runs_of(&app, j.id).iter().filter(|r| r.kind.as_deref() == Some("overlap")).count(), 1);
        let now_run = go(&app, &b, &j, "now", None, now).await.unwrap();
        assert_eq!((now_run.how.as_str(), core.posts().len()), ("now", 2));
        // the adapter says it may have reached the bot: no card, no push — the run says so
        let mut e = app.store.inbox_rows("n = ?1", &[&r.inbox.unwrap()]).unwrap().remove(0);
        e.state = "failed".into(); e.why = Some("unknown".into()); e.error = Some("may have reached it".into());
        crate::botinbox::save_for_tests(&app, &mut e, "queued");
        assert_eq!((crate::botinbox::undelivered(&app, &[]).len(), e.state.as_str()), (0, "removed"));
        assert_eq!((run_of(&app, r.id).unwrap().status.as_str(), run_of(&app, r.id).unwrap().kind.as_deref()), ("failed", Some("unknown")));
        // the copy of the bot's jobs in its home
        eventually("the copy", || !core.copies().is_empty()).await;
        let c = core.copies().pop().unwrap();
        assert_eq!((c["zone"].clone(), c["jobs"][0]["job"].as_i64(), c["jobs"][0]["where"].clone(), c["left"].clone(), c["allowed"].clone()), (json!("Asia/Dubai"), Some(j.id), json!("here"), json!(9), json!(true)));
        assert!(core.files.lock().unwrap().iter().any(|(p, _)| p == "/home/coder/.agentverse/bots/pilot/jobs.json"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the adapter does not take: a schedule skips the run with its word — the first skip by the day budget or the spending
    /// stop is told the owner, the next within a day of the bot is not; a term waits, tried again in a minute, and is over 7
    /// days after it. An adapter of before (no `bot_jobs`): `adapter`; the owner's job goes to it all the same, as the owner's word.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_adapters_refusals_skip_a_schedule_and_hold_a_term() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let (j, k) = (mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now), mk(&app, PILOT, "bot", Some("0 10 * * *"), None, None, now));
        for (job, why) in [(&j, "budget"), (&k, "spending")] {
            core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": why }));
            assert_eq!(go(&app, &b, job, "schedule", Some(now), now).await.unwrap_err().0, why);
            let r = runs_of(&app, job.id).remove(0);
            assert_eq!((r.status.as_str(), r.kind.as_deref()), ("skipped", Some(why)));
        }
        assert_eq!(app.bots.jobs.told.lock().unwrap().len(), 1, "told once a day of the bot");
        assert!(app.bots.jobs.told.lock().unwrap()[0].1.contains("the bot's daily budget is used up"));
        // (its push is titled a skip)
        eventually("pushed", || app.push.sent.lock().unwrap().iter().any(|p| p["kind"] == "bot_job")).await;
        assert_eq!(app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "bot_job").map(|p| p["title"].clone()).collect::<Vec<_>>(), [json!("Bot “Pilot”: a job was skipped")]);
        // a term: waits — one run for its waiting —, tried again in a minute, over 7 days after it
        let t = mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
        for why in ["paused", "stop_all"] {
            core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": why }));
            let t = job(&app, t.id).unwrap();
            assert_eq!(go(&app, &b, &t, "at", t.at, now).await.unwrap_err().0, why);
        }
        let (t2, rs) = (job(&app, t.id).unwrap(), runs_of(&app, t.id));
        assert_eq!((rs.len(), rs[0].status.as_str(), rs[0].kind.as_deref(), t2.done, t2.retry_at.is_some_and(|r| r > now)), (1, "waiting", Some("stop_all"), false, true));
        tick(&app, t2.at.unwrap() + EXPIRE_MS).await;
        let (t3, rs) = (job(&app, t.id).unwrap(), runs_of(&app, t.id));
        assert_eq!((rs.len(), rs[0].status.as_str(), t3.done), (1, "expired", true));
        // an adapter of before
        core.old.store(true, Ordering::SeqCst);
        let n = mk(&app, PILOT, "bot", Some("0 11 * * *"), None, None, now);
        assert_eq!(go(&app, &b, &n, "schedule", Some(now), now).await.unwrap_err().0, "adapter");
        let owners = mk(&app, PILOT, "owner", Some("0 11 * * *"), None, None, now);
        assert_eq!(go(&app, &b, &owners, "schedule", Some(now), now).await.unwrap().status, "queued");
        let p = core.posts().pop().unwrap();
        assert_eq!((p["kind"].as_str(), p["content"][0]["text"].as_str(), p.get("job")), (Some("scheduled"), Some("Gather what has changed overnight"), None), "the owner's job is the owner's word");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace: a job the bot set wakes it not — a schedule is skipped `workspace` (once within 20 hours), a term waits
    /// —, and nothing is recorded in the inbox; the owner's job is recorded and waits for the workspace, as a scheduled message.
    /// A job whose conversation is gone moves to the common chat, and its next run says so. `DAY_RUNS` runs within a day: the next
    /// is skipped `day_limit`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_workspace_a_conversation_gone_and_the_day_limit() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        running(&app, false);
        let (j, t, owners) = (mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now), mk(&app, PILOT, "bot", None, Some(now - 1), None, now), mk(&app, PILOT, "owner", Some("0 9 * * *"), None, None, now));
        for k in 0..2 { assert_eq!(go(&app, &b, &j, "schedule", Some(now), now + k).await.unwrap_err().0, "workspace"); }
        assert_eq!(runs_of(&app, j.id).len(), 1);
        assert_eq!(go(&app, &b, &t, "at", t.at, now).await.unwrap_err().0, "workspace");
        assert_eq!(runs_of(&app, t.id)[0].status, "waiting");
        let r = go(&app, &b, &owners, "schedule", Some(now), now).await.unwrap();
        let e = app.store.inbox_rows("run IS NOT NULL", &[]).unwrap();
        assert_eq!((e.len(), e[0].kind.as_str(), e[0].state.as_str(), r.status.as_str(), core.posts().len()), (1, "scheduled", "waiting", "pending", 0));
        running(&app, true);
        // an adapter that does not answer, past the minutes of its start: the same — nothing recorded, the schedule skipped
        core.silent.store(true, Ordering::SeqCst);
        app.bots.inbox.since.lock().unwrap().insert(WS.to_string(), 0);
        let quiet = mk(&app, PILOT, "bot", Some("0 14 * * *"), None, Some(THREAD), now);
        assert_eq!(go(&app, &b, &quiet, "schedule", Some(now), now).await.unwrap_err().0, "workspace");
        assert_eq!((app.store.inbox_rows("run IS NOT NULL", &[]).unwrap().len(), runs_of(&app, quiet.id)[0].status.as_str()), (1, "skipped"));
        core.silent.store(false, Ordering::SeqCst);
        // (the owner's record of the common chat out of the way: what comes after it in its conversation waits behind it)
        app.store.inbox_exec("DELETE FROM bot_inbox WHERE run IS NOT NULL", &[]).unwrap();
        // its conversation is gone
        let gone = mk(&app, PILOT, "bot", Some("0 12 * * *"), None, Some("c0000000-0000-4000-8000-00000000dead"), now);
        go(&app, &b, &gone, "schedule", Some(now), now).await.unwrap();
        let p = core.posts().pop().unwrap();
        assert_eq!((p["chat"].as_str(), p["job"]["moved"].as_bool()), (Some(CHAT), Some(true)));
        let after = job(&app, gone.id).unwrap();
        assert_eq!((after.chat, after.moved), (None, false), "in the common chat; said once");
        // the day limit of the runs
        for _ in 0..DAY_RUNS { let mut r = new_run(&app, &gone, None, "schedule", now); r.status = "delivered".into(); put_run(&app, &r); }
        let fresh = mk(&app, PILOT, "bot", Some("0 13 * * *"), None, None, now);
        assert_eq!(go(&app, &b, &fresh, "schedule", Some(now), now).await.unwrap_err().0, "day_limit");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The copy of a bot's jobs stays within what the adapter reads of it (turned): a text is cut there to 500 characters (`cut`), and
    /// the run brings it whole — 60 jobs that run (50 of the owner's, 10 of the bot's) and 20 that have fired, with names and texts at
    /// their limits in a script of four bytes a character, are within it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_copy_of_the_list_stays_within_what_the_adapter_reads() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        for (who, n, done) in [("owner", JOBS_MAX, false), ("bot", BOT_JOBS, false), ("owner", DONE_KEEP, true)] {
            for _ in 0..n {
                let mut j = mk(&app, PILOT, who, (!done).then_some("0 9 * * *"), done.then_some(now - DAY_MS), Some(THREAD), now);
                (j.name, j.text, j.done, j.last_status, j.last_kind, j.last_at) = ("😀".repeat(NAME_MAX), "😀".repeat(TEXT_MAX), done, Some("delivered".into()), Some("workspace".into()), Some(now));
                app.store.job_put(&j).unwrap();
            }
        }
        let c = copy_of(&app, &b, now);
        let size = serde_json::to_vec_pretty(&c).unwrap().len();
        assert!(size < cloudos_shared::jobs::COPY_MAX as usize, "{size} bytes");
        assert_eq!((c["jobs"].as_array().unwrap().len(), c["jobs"][0]["text"].as_str().unwrap().chars().count(), c["jobs"][0]["cut"].clone()), (80, 500, json!(true)));
        // the run brings the text whole; a short one is whole in the copy, with no mark
        let own = jobs(&app, "bot = ?1 AND made_by = 'bot'", &[&PILOT]).remove(0);
        go(&app, &b, &own, "schedule", Some(now), now).await.unwrap();
        assert_eq!(core.posts()[0]["job"]["text"].as_str().unwrap().chars().count(), TEXT_MAX);
        let short = mk(&app, OWL, "owner", Some("0 9 * * *"), None, None, now);
        let c = copy_of(&app, &bot(&app, OWL), now);
        assert_eq!((c["jobs"][0]["job"].as_i64(), c["jobs"][0]["text"].as_str(), c["jobs"][0].get("cut")), (Some(short.id), Some("Gather what has changed overnight"), None));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A schedule that never fires is refused `bad_schedule` with a word of its own (`never`) — the bot's and the owner's (turned);
    /// the 29th of February and the 31st of any month are taken.
    #[tokio::test]
    async fn a_schedule_that_never_fires_is_refused() {
        let (app, _core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        for s in ["0 9 31 2 *", "0 9 30 2 *", "0 9 31 4,6 *"] { assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "text": "x", "schedule": s }), now).err(), Some(No("bad_schedule", Some("never"))), "{s}"); }
        for s in ["0 9 29 2 *", "0 9 31 * *"] { assert!(decide(&app, &b, SET, CHAT, &json!({ "text": "x", "schedule": s }), now).is_ok(), "{s}"); }
        let bad = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "x", "schedule": "0 9 31 2 *" }))).await.unwrap_err();
        assert_eq!((bad.0, bad.1.now().contains("never fires")), (StatusCode::BAD_REQUEST, true));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The night the clocks go back (Europe/Berlin: the clock shows 02:30 at 00:30 and again at 01:30 UTC) a daily job of 02:30 fires
    /// once, and the second 02:30 is not promised (routines.rs `repeated`). The night they go forward (no 02:00–02:59) a schedule of
    /// 02:30 fires not — its next run, as the bot hears it, is the day after —, while a term of 02:30 that night is the hour after it
    /// (records what the code does, as before).
    #[tokio::test]
    async fn a_daily_job_the_nights_the_clocks_change() {
        let (app, _core, dir) = rig().await;
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap();
        let tz = crate::routines::owner_tz(&app);
        let (first, second) = (ms(2027, 10, 31, 0, 30), ms(2027, 10, 31, 1, 30));
        assert_eq!((local(tz, first), local(tz, second)), ("2027-10-31 02:30".to_string(), "2027-10-31 02:30".to_string()), "the same wall minute twice");
        let j = mk(&app, PILOT, "bot", Some("30 2 * * *"), None, None, first);
        assert_eq!(next_of(&j, tz, first - DAY_MS).map(|t| local(tz, t)), Some("2027-10-31 02:30".to_string()), "what the bot heard the day before");
        assert_eq!(next_of(&j, tz, first).map(|t| local(tz, t)), Some("2027-11-01 02:30".to_string()), "the second 02:30 is not promised");
        assert_eq!(due(&app, &j, tz, first + 5_000), Due::Fire(first));
        assert_eq!(due(&app, &job(&app, j.id).unwrap(), tz, second + 5_000), Due::No, "a daily job fires once a day");
        // the clocks go forward (records what the code does)
        let k = mk(&app, PILOT, "bot", Some("30 2 * * *"), None, None, ms(2027, 3, 27, 12, 0));
        assert_eq!(next_of(&k, tz, ms(2027, 3, 27, 12, 0)).map(|t| local(tz, t)), Some("2027-03-29 02:30".to_string()), "the 28th is skipped");
        assert_eq!(from_local(tz, "2027-03-28 02:30").map(|t| local(tz, t)), Some("2027-03-28 03:30".to_string()), "a term is moved an hour");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A job that is switched on again counts from this minute: the nine o'clock that went by while it was off is neither run late nor told as missed; a term that went
    /// by is refused — it needs a new one —, and one that is to come comes on. One that was on all the time keeps its minute: a run it has missed is caught up as ever.
    #[tokio::test]
    async fn a_job_that_comes_on_again_counts_from_now() {
        let (app, core, dir) = rig().await;
        let now = now_ms();
        let minute = |id: i64| job(&app, id).unwrap().minute;
        let j = mk(&app, PILOT, "owner", Some("* * * * *"), None, None, now - 7 * DAY_MS);
        let set = |id: i64, b: Value| update(State(app.clone()), Path((PILOT.to_string(), id)), Json(b));
        let was = minute(j.id);
        let _ = set(j.id, json!({ "enabled": true, "text": "x" })).await.unwrap();
        assert_eq!(minute(j.id), was);
        for on in [false, true] { let _ = set(j.id, json!({ "enabled": on })).await.unwrap(); }
        assert!((now / MINUTE_MS..=now / MINUTE_MS + 1).contains(&minute(j.id).unwrap()));
        tick(&app, minute(j.id).unwrap() * MINUTE_MS + 1_000).await;
        assert_eq!((runs_of(&app, j.id).len(), core.posts().len()), (0, 0));
        let (past, ahead) = (mk(&app, PILOT, "bot", None, Some(now - 1_000), None, now), mk(&app, PILOT, "bot", None, Some(now + DAY_MS), None, now));
        app.store.jobs_exec("UPDATE bot_jobs SET enabled = 0", &[]).unwrap();
        assert_eq!(set(past.id, json!({ "enabled": true })).await.unwrap_err().1, "the due time has already passed");
        assert!(set(past.id, json!({ "enabled": true, "at": now + DAY_MS })).await.is_ok() && set(ahead.id, json!({ "enabled": true })).await.is_ok() && job(&app, past.id).unwrap().enabled);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The tick of the jobs goes one at a time (`start_tick`): while one waits for a slow adapter, the next does not start — a job due
    /// meanwhile is the tick's after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_tick_of_the_jobs_at_a_time() {
        let (app, core, dir) = rig().await;
        let now = now_ms();
        mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
        core.hold.store(true, Ordering::SeqCst);
        start_tick(&app, now);
        eventually("the first launch at the adapter", || core.posts().len() == 1).await;
        mk(&app, OWL, "bot", None, Some(now - 1000), None, now);
        start_tick(&app, now);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(core.posts().len(), 1, "the next tick waits for the one under way");
        core.hold.store(false, Ordering::SeqCst);
        eventually("the first tick over", || !app.bots.jobs.ticking.load(Ordering::SeqCst)).await;
        start_tick(&app, now);
        eventually("the job due meanwhile, by the tick after", || core.posts().len() == 2).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// After a start of the service the copy of the jobs of every bot that has one is written where its workspace runs, once; a
    /// stopped workspace's when it runs (`on_running`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_copies_are_written_after_a_start_of_the_service() {
        let (app, core, dir) = rig().await;
        mk(&app, PILOT, "owner", Some("0 9 * * *"), None, None, now_ms());
        on_running(&app, &[]);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(core.copies().is_empty(), "its workspace does not run");
        on_running(&app, &[WS.to_string()]);
        eventually("the copy after the start", || core.copies().len() == 1).await;
        on_running(&app, &[WS.to_string()]);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!((core.copies().len(), core.copies()[0]["jobs"].as_array().unwrap().len()), (1, 1), "once");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The jobs of a workspace the core no longer knows go, with their runs — by the core's 404 alone: a 5xx leaves them; a workspace of
    /// the hub's list is never asked; one is asked at most once in 10 minutes (`housekeeping`: it removes the owner's jobs). No answer
    /// at all (the core's 20 s) is not played here: it is the branch of the 5xx.
    #[tokio::test]
    async fn the_jobs_of_a_workspace_the_core_knows_not_go() {
        let (app, core, dir) = rig().await;
        let now = now_ms();
        let at = |ws: &str| { let j = mk(&app, PILOT, "owner", Some("0 0 31 2 *"), None, None, now); app.store.jobs_exec("UPDATE bot_jobs SET workspace = ?2 WHERE id = ?1", &[&j.id, &ws]).unwrap(); new_run(&app, &job(&app, j.id).unwrap(), None, "schedule", now); j.id };
        let (gone, down, failing, ours) = (at("gone-ws"), at("down-ws"), at("failing-ws"), at(WS));
        core.gone.lock().unwrap().extend([("gone-ws".to_string(), 404), ("down-ws".to_string(), 500), ("failing-ws".to_string(), 503), (WS.to_string(), 404)]);
        tick(&app, now).await;
        assert!(job(&app, gone).is_none() && runs_of(&app, gone).is_empty(), "the core's 404: gone, with its runs");
        assert!(job(&app, down).is_some() && job(&app, failing).is_some() && !runs_of(&app, down).is_empty(), "a 5xx: kept");
        let asked = |ws: &str| core.asked.lock().unwrap().iter().filter(|p| p.as_str() == ws).count();
        assert_eq!((job(&app, ours).is_some(), asked(WS), asked("down-ws")), (true, 0, 1), "the hub's own is never asked");
        tick(&app, now + 5 * MINUTE_MS).await;
        assert_eq!(asked("down-ws"), 1, "not again within 10 minutes");
        tick(&app, now + 11 * MINUTE_MS).await;
        assert_eq!(asked("down-ws"), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The day limit of the runs holds the jobs the bot set itself: the owner's runs do not count against it, and the owner's job runs
    /// past 48 runs of the bot's within a day, while the bot's is skipped `day_limit`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_day_limit_holds_the_bots_own_jobs() {
        let (app, _core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let (own, owners) = (mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now), mk(&app, PILOT, "owner", Some("0 10 * * *"), None, None, now));
        let delivered = |j: &Job| for _ in 0..DAY_RUNS { let mut r = new_run(&app, j, None, "schedule", now); r.status = "delivered".into(); put_run(&app, &r); };
        delivered(&owners);
        assert!(go(&app, &b, &own, "schedule", Some(now), now).await.is_ok(), "48 runs of the owner's: the bot's job runs");
        delivered(&own);
        assert!(go(&app, &b, &owners, "schedule", Some(now), now).await.is_ok(), "48 runs of the bot's: the owner's job runs");
        let fresh = mk(&app, PILOT, "bot", Some("0 11 * * *"), None, None, now);
        assert_eq!(go(&app, &b, &fresh, "schedule", Some(now), now).await.unwrap_err().0, "day_limit");
        assert_eq!((runs_of(&app, fresh.id)[0].status.as_str(), runs_of(&app, fresh.id)[0].kind.as_deref()), ("skipped", Some("day_limit")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A run of a job in conversation `chat` whose record waits for its next try: the adapter failed its first (a 5xx).
    async fn a_run_that_waits(app: &Arc<App>, core: &Core, chat: &str, now: i64) -> crate::botinbox::Entry {
        let j = mk(app, PILOT, "bot", Some("0 9 * * *"), None, Some(chat), now);
        core.replies.lock().unwrap().push_back(json!({ "http": 500 }));
        let r = go(app, &bot(app, PILOT), &j, "schedule", Some(now), now).await.unwrap();
        let e = app.store.inbox_rows("n = ?1", &[&r.inbox.unwrap()]).unwrap().remove(0);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.next_at > now_ms()), ("waiting", Some("retry"), true));
        e
    }

    /// The owner's message does not wait behind a run of a job: a run whose record waits for its next try holds back nothing of the
    /// owner's in its conversation — the owner's message goes at once, within its request —, while a run waits behind the owner's
    /// record that is open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_message_goes_past_a_run_that_waits() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        a_run_that_waits(&app, &core, THREAD, now).await;
        let Json(v) = crate::botinbox::send(State(app.clone()), Path(PILOT.into()), Json(json!({ "chat": THREAD, "content": "Hello", "request_id": "r1" }))).await.unwrap();
        assert_eq!((v["state"].as_str(), core.posts().len()), (Some("queued"), 2), "the owner's message went at once: {v}");
        // the owner's record open: a run of the conversation waits behind it
        core.replies.lock().unwrap().push_back(json!({ "http": 500 }));
        let Json(o) = crate::botinbox::send(State(app.clone()), Path(PILOT.into()), Json(json!({ "chat": CHAT, "content": "More", "request_id": "r2" }))).await.unwrap();
        assert_eq!(o["state"].as_str(), Some("waiting"));
        let common = mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now);
        let r = go(&app, &b, &common, "schedule", Some(now), now).await.unwrap();
        let e = app.store.inbox_rows("n = ?1", &[&r.inbox.unwrap()]).unwrap().remove(0);
        assert_eq!((e.state.as_str(), e.why.as_deref(), core.posts().len()), ("waiting", Some("behind"), 3));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// … nor does the pump hold the owner's record behind a run that waits: a scheduled message of the owner's to the conversation goes
    /// past it, and the run waits for its try.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_pump_takes_the_owners_record_past_a_run_that_waits() {
        let (app, core, dir) = rig().await;
        let e = a_run_that_waits(&app, &core, THREAD, now_ms()).await;
        let m = crate::scheduled::Scheduled { id: "sm1".into(), project: WS.into(), session: THREAD.into(), content: "Remind me of the domain".into(), at: 0, status: "pending".into(), created_at: 0, sent_at: None, error: None, note: None, inbox: None };
        let Some(Ok(n)) = crate::botinbox::scheduled(&app, &m) else { panic!("not recorded") };
        crate::botinbox::pass(&app, now_ms()).await;
        let s = app.store.inbox_rows("n = ?1", &[&n]).unwrap().remove(0);
        assert_eq!((s.state.as_str(), core.posts().len(), app.store.inbox_rows("n = ?1", &[&e.n]).unwrap()[0].state.as_str()), ("queued", 2, "waiting"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record of a run recorded anew under a new number (store.rs `inbox_renumber`: the adapter knows its number with another message —
    /// a base put back from its copy) stays the run's: its `run` is kept, the run is told the new number, and it is no record of the
    /// owner's.
    #[tokio::test]
    async fn a_run_recorded_anew_stays_the_runs() {
        let (app, _core, dir) = rig().await;
        let now = now_ms();
        let j = mk(&app, PILOT, "bot", Some("0 9 * * *"), None, Some(THREAD), now);
        let mut r = new_run(&app, &j, Some(now), "schedule", now);
        let e = crate::botinbox::Entry { n: 0, workspace: WS.into(), bot: PILOT.into(), chat: THREAD.into(), kind: "job".into(), body: json!({ "job": { "id": j.id, "run": r.id, "name": "x", "text": "y" } }), request_id: None, state: "waiting".into(), tries: 0, next_at: now, why: None, error: None, legacy: false,
            created_at: now, updated_at: now, done_at: None, retry_of: None, scheduled: None, size: 10, heard_at: None, preview: json!({ "text": "x", "job": 1 }), common: false, run: Some(r.id), ends: false };
        r.inbox = app.store.inbox_insert(&e).unwrap();
        put_run(&app, &r);
        let pairs = app.store.inbox_renumber(r.inbox.unwrap(), now).unwrap();
        let new = app.store.inbox_rows("n = ?1", &[&pairs[0].1]).unwrap().remove(0);
        let Json(l) = crate::botinbox::list(State(app.clone()), Path(PILOT.to_string()), Query(serde_json::from_value(json!({})).unwrap())).await.unwrap();
        assert_eq!((new.kind.as_str(), new.run, l["entries"].as_array().unwrap().len(), run_of(&app, r.id).unwrap().inbox), ("job", Some(r.id), 0, Some(new.n)), "the run's record anew keeps its run and is no record of the owner's");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A term that waits while the bot is on pause is quiet (turned): ten tries — no record of the inbox left of any (the adapter's
    /// refusal by a word of its holds goes as the host's holds go), no word to the apps, one run that waits, the copy in the bot's
    /// home written once; the pause between the tries grows with the wait — an eighth of it, a minute to five.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_term_that_waits_is_quiet() {
        let (app, core, dir) = rig().await;
        let now = now_ms();
        let t = mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
        let mut frames = app.hub.frames();
        for _ in 0..10 { core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" })); }
        // (an adapter's refusal sets the next try by the clock of the record's change — real time: the ticks are 6 minutes apart)
        for k in 0..10 { tick(&app, now + k * 6 * MINUTE_MS).await; }
        let rs = runs_of(&app, t.id);
        assert_eq!((core.posts().len(), app.store.inbox_rows("run IS NOT NULL", &[]).unwrap().len(), rs.len(), rs[0].status.as_str()), (10, 0, 1, "waiting"));
        let mut told = 0;
        while let Ok(v) = frames.try_recv() { if v["kind"] == "bot_inbox" { told += 1; } }
        assert_eq!(told, 0, "no word to the apps");
        eventually("the copy", || !core.copies().is_empty()).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!((core.copies().len(), core.copies()[0]["jobs"][0]["last"]["status"].clone()), (1, json!("waiting")), "the copy written once");
        // the pause grows with the wait
        assert_eq!([0, 8, 16, 40, 24 * 60].map(|m| pause(0, m * MINUTE_MS) / MINUTE_MS), [1, 1, 2, 5, 5]);
        let w = mk(&app, PILOT, "bot", None, Some(now - 16 * MINUTE_MS), None, now);
        not_taken(&app, &bot(&app, PILOT), &w, new_run(&app, &w, w.at, "at", now), "paused", "the bot is paused", now);
        assert_eq!(job(&app, w.id).unwrap().retry_at, Some(now + 2 * MINUTE_MS));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A launch goes by the job as it is now, not as the tick read it at its start (turned): one the owner switched off meanwhile
    /// does not go — but for "Run now" —, nor one gone, nor a term done meanwhile, and none of them has a run; one whose
    /// conversation is gone goes with the text the owner gave it meanwhile, and the move to the common chat keeps it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_launch_goes_by_the_job_as_it_is_now() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let read = mk(&app, PILOT, "owner", Some("0 9 * * *"), None, None, now);
        let _ = update(State(app.clone()), Path((PILOT.into(), read.id)), Json(json!({ "enabled": false }))).await.unwrap();
        assert_eq!(go(&app, &b, &read, "schedule", Some(now), now).await.unwrap_err().0, "disabled");
        let gone = mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now);
        drop_job(&app, gone.id);
        assert_eq!(go(&app, &b, &gone, "schedule", Some(now), now).await.unwrap_err().0, "no_job");
        let t = mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
        app.store.jobs_exec("UPDATE bot_jobs SET done = 1 WHERE id = ?1", &[&t.id]).unwrap();
        assert_eq!(go(&app, &b, &t, "at", t.at, now).await.unwrap_err().0, "done");
        assert_eq!((core.posts().len(), runs_of(&app, read.id).len() + runs_of(&app, t.id).len()), (0, 0), "nothing went, no run");
        assert_eq!(go(&app, &b, &read, "now", None, now).await.unwrap().how, "now", "“Run now” of one switched off goes");
        // the owner changes the text of a job whose conversation is gone after the tick read it
        let away = mk(&app, PILOT, "owner", Some("0 9 * * *"), None, Some("c0000000-0000-4000-8000-00000000dead"), now);
        let _ = update(State(app.clone()), Path((PILOT.into(), away.id)), Json(json!({ "text": "the new text" }))).await.unwrap();
        go(&app, &b, &away, "schedule", Some(now), now).await.unwrap();
        let (p, after) = (core.posts().pop().unwrap(), job(&app, away.id).unwrap());
        assert_eq!((p["chat"].as_str(), p["content"][0]["text"].as_str()), (Some(CHAT), Some("the new text")));
        assert_eq!((after.text.as_str(), after.chat, after.moved, after.last_status.as_deref()), ("the new text", None, false, Some("queued")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Run now" of a job whose term has come and waits runs the term (turned): the run that waited goes, the term is over, and the
    /// reminder comes once; of one whose term is ahead it is a run on trial, and the term stays. A new time of a job that waits — the
    /// bot's or the owner's — closes the run that waited (`skipped`, `changed`): no run waits for a time the job no longer has.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_now_of_a_term_that_waits_runs_the_term() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let paused = |t: &Job| { core.replies.lock().unwrap().push_back(json!({ "state": "declined", "why": "paused" })); let (app, b, t) = (app.clone(), b.clone(), t.clone()); async move { go(&app, &b, &t, "at", t.at, now).await.unwrap_err().0 } };
        let t = mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
        assert_eq!(paused(&t).await, "paused");
        let r = go(&app, &b, &t, "now", None, now + 1000).await.unwrap();
        let mut e = app.store.inbox_rows("n = ?1", &[&r.inbox.unwrap()]).unwrap().remove(0);
        e.state = "delivered".into();
        crate::botinbox::save_for_tests(&app, &mut e, "queued");
        tick(&app, now + 2 * MINUTE_MS).await;
        assert_eq!(core.posts().len(), 2, "the reminder reached the adapter once past the pause");
        assert_eq!(runs_of(&app, t.id).iter().map(|r| (r.how.as_str(), r.status.as_str())).collect::<Vec<_>>(), [("at", "delivered")]);
        // … and of a term done: a run on trial, the job stays done (the refusal `done` was a dead end to the owner)
        let trial = go(&app, &b, &t, "now", None, now).await.unwrap();
        let t2 = job(&app, t.id).unwrap();
        assert_eq!((trial.how.as_str(), t2.done, runs_of(&app, t.id).len(), core.posts().len()), ("now", true, 2, 3));
        // a term ahead: a run on trial, and the term stays
        let ahead = mk(&app, PILOT, "bot", None, Some(now + DAY_MS), None, now);
        let r = go(&app, &b, &ahead, "now", None, now).await.unwrap();
        let a2 = job(&app, ahead.id).unwrap();
        assert_eq!((r.how.as_str(), a2.done, a2.at, next_of(&a2, None, now)), ("now", false, Some(now + DAY_MS), Some(now + DAY_MS)));
        // a new time of a job that waits, by the bot and by the owner
        for by_owner in [false, true] {
            let w = mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
            assert_eq!(paused(&w).await, "paused");
            if by_owner { let _ = update(State(app.clone()), Path((PILOT.into(), w.id)), Json(json!({ "minutes": 30 }))).await.unwrap(); }
            else { act(&app, &b, SET, &decide(&app, &b, SET, CHAT, &json!({ "job": w.id, "minutes": 30 }), now).unwrap(), now); }
            let (w2, rs) = (job(&app, w.id).unwrap(), runs_of(&app, w.id));
            assert_eq!((rs.len(), rs[0].status.as_str(), rs[0].kind.as_deref(), w2.done, w2.retry_at, w2.last_kind.as_deref()), (1, "skipped", Some("changed"), false, None, Some("changed")), "by the owner: {by_owner}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The limits count the jobs that still run: ten reminders that have fired take no room — `left` is 10 and the eleventh is set
    /// (turned) —, nor do the fired ones of three bots hold a fourth one back; a change that sets a fired one anew counts it
    /// again. A job that has fired stays in the lists 7 days after its last run, the last 20 of a bot at most, and goes with its
    /// runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_jobs_that_have_fired_take_no_room_and_go_in_a_week() {
        let (app, _core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        for _ in 0..BOT_JOBS { let d = decide(&app, &b, SET, CHAT, &json!({ "text": "remind me", "minutes": 1 }), now).unwrap(); act(&app, &b, SET, &d, now); }
        let later = now + 2 * MINUTE_MS;
        let fired = jobs(&app, "bot = ?1", &[&PILOT]);
        for j in &fired { go(&app, &b, j, "at", j.at, later).await.unwrap(); }
        assert!(jobs(&app, "bot = ?1", &[&PILOT]).iter().all(|j| j.done), "all ten fired");
        assert_eq!((left(&app, &b), copy_of(&app, &b, later)["left"].clone()), (BOT_JOBS, json!(BOT_JOBS)));
        let d = decide(&app, &b, SET, CHAT, &json!({ "text": "one more", "minutes": 5 }), later).expect("the eleventh is set");
        let eleventh = act(&app, &b, SET, &d, later)["job"].as_i64().unwrap();
        // the fired reminders of two more bots: a fourth bot of the workspace may set one
        for who in [OWL, "c1b2c3d4e5f6"] { for _ in 0..10 { let mut j = mk(&app, who, "bot", None, Some(now + MINUTE_MS), None, now); j.done = true; app.store.job_put(&j).unwrap(); } }
        let fourth: Bot = serde_json::from_value(json!({ "id": "d1b2c3d4e5f6", "workspace": WS, "name": "Lynx", "chat_session": "c0000000-0000-4000-8000-d1b2c3d4e5f6" })).unwrap();
        assert!(decide(&app, &fourth, SET, "c0000000-0000-4000-8000-d1b2c3d4e5f6", &json!({ "text": "x", "minutes": 5 }), later).is_ok());
        // ten that run: a change that sets a fired one anew is refused, one of its text only is not
        for _ in 0..9 { mk(&app, PILOT, "bot", Some("0 9 1 1 *"), None, None, later); }
        assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "job": fired[0].id, "minutes": 5 }), later).err(), Some(No("limit", Some("bot_jobs"))));
        assert!(decide(&app, &b, SET, CHAT, &json!({ "job": fired[0].id, "text": "y" }), later).is_ok());
        // a week and a day later: the fired ones are gone, with their runs
        let week = later + 8 * DAY_MS;
        tick(&app, week).await;
        let mine = jobs(&app, "bot = ?1", &[&PILOT]);
        assert_eq!((mine.len(), mine.iter().any(|j| j.id == eleventh), fired.iter().all(|f| runs_of(&app, f.id).is_empty())), (10, true, true), "the nine schedules and the eleventh");
        assert!(jobs(&app, "bot = ?1", &[&OWL]).is_empty());
        // 25 fired of a bot within the week: its last 20 stay
        for k in 0..25 { let mut j = mk(&app, OWL, "bot", None, Some(now), None, now); (j.done, j.last_at) = (true, Some(week + k)); app.store.job_put(&j).unwrap(); }
        tick(&app, week + 2 * 3_600_000).await;
        let owl: Vec<i64> = jobs(&app, "bot = ?1 ORDER BY last_at", &[&OWL]).iter().filter_map(|j| j.last_at).collect();
        assert_eq!(owl, (5..25).map(|k| week + k).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner takes the run of a reminder out of the conversation's queue (the adapter's word `removed`) or removes its record
    /// ("Remove": `dismissed`): the owner's decision — the run is skipped `removed`, the reminder is over and is not offered again
    /// ; a schedule goes on by its minutes, one run removed. The owner's job the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_run_the_owner_took_out_of_the_queue_comes_not_back() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let take_out = |n: i64| { let mut e = app.store.inbox_rows("n = ?1", &[&n]).unwrap().remove(0); (e.state, e.why) = ("removed".into(), Some("removed".into())); crate::botinbox::save_for_tests(&app, &mut e, "queued"); };
        let t = mk(&app, PILOT, "bot", None, Some(now - 1000), None, now);
        let r = go(&app, &b, &t, "at", t.at, now).await.unwrap();
        take_out(r.inbox.unwrap());
        let after = job(&app, t.id).unwrap();
        tick(&app, now + 2 * MINUTE_MS).await;
        let run = run_of(&app, r.id).unwrap();
        assert_eq!((core.posts().len(), after.retry_at.is_some(), after.done), (1, false, true), "taken out by the owner: not offered again");
        assert_eq!((run.status.as_str(), run.kind.as_deref(), run.reason.as_deref()), ("skipped", Some("removed"), Some(REMOVED.now())));
        // a schedule: one run removed, the job goes on
        let s = mk(&app, PILOT, "bot", Some("0 9 * * *"), None, None, now);
        let r = go(&app, &b, &s, "schedule", Some(now), now).await.unwrap();
        take_out(r.inbox.unwrap());
        let (s2, run) = (job(&app, s.id).unwrap(), run_of(&app, r.id).unwrap());
        assert_eq!((s2.enabled, s2.done, s2.last_kind.as_deref(), run.status.as_str(), run.kind.as_deref()), (true, false, Some("removed"), "skipped", Some("removed")));
        // the owner's job of a term for a stopped workspace: its record waits, and the owner removes it ("Remove")
        running(&app, false);
        let o = mk(&app, PILOT, "owner", None, Some(now - 1000), None, now);
        let r = go(&app, &b, &o, "at", o.at, now).await.unwrap();
        let Json(v) = crate::botinbox::act(State(app.clone()), Path((PILOT.into(), r.inbox.unwrap().to_string(), "dismiss".into()))).await.unwrap();
        let (o2, run) = (job(&app, o.id).unwrap(), run_of(&app, r.id).unwrap());
        assert_eq!((v["why"].as_str(), o2.done, o2.retry_at, run.status.as_str(), run.kind.as_deref()), (Some("dismissed"), true, None, "skipped", Some("removed")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's routes: a job of the owner's for the bot (its refusals in words), the list with the owner's clock, the limits and
    /// what is left, a change of any job, "Run now", the runs, the removal; the bot's record says how many and the next. A deleted
    /// bot takes its jobs and their runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_routes_and_a_deleted_bot() {
        let (app, core, dir) = rig().await;
        let bad = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "x", "schedule": "*/5 * * * *" }))).await.unwrap_err();
        assert_eq!((bad.0, bad.1.now().contains("15 minutes")), (StatusCode::BAD_REQUEST, true));
        let Json(j) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "name": "Report", "text": "Send the report", "schedule": "0 9 * * 1-5", "chat": THREAD }))).await.unwrap();
        assert_eq!((j["made_by"].clone(), j["chat"].clone(), j["schedule_words"].clone(), j["next_local"].as_str().map(|n| n.ends_with("09:00"))), (json!("owner"), json!(THREAD), json!("Mon–Fri at 09:00"), Some(true)));
        let id = j["job"].as_i64().unwrap();
        let Json(l) = list(State(app.clone()), Path(PILOT.into())).await.unwrap();
        assert_eq!((l["jobs"].as_array().unwrap().len(), l["zone"].clone(), l["left"].clone(), l["limits"]["day_runs"].clone(), l["allowed"].clone()), (1, json!("Asia/Dubai"), json!(10), json!(DAY_RUNS), json!(true)));
        let Json(off) = update(State(app.clone()), Path((PILOT.into(), id)), Json(json!({ "enabled": false }))).await.unwrap();
        assert_eq!((off["enabled"].clone(), off["next"].clone()), (json!(false), Value::Null));
        let Json(r) = run_now(State(app.clone()), Path((PILOT.into(), id))).await.unwrap();
        assert_eq!((r["how"].clone(), r["status"].clone(), core.posts().pop().unwrap()["kind"].clone()), (json!("now"), json!("queued"), json!("scheduled")));
        let Json(rs) = runs(State(app.clone()), Path((PILOT.into(), id))).await.unwrap();
        assert_eq!(rs["runs"].as_array().unwrap().len(), 1);
        let Json(bots) = crate::bots::list(State(app.clone())).await.unwrap();
        assert_eq!(bots["bots"][0]["jobs"]["count"], json!(1));
        assert_eq!(remove(State(app.clone()), Path((PILOT.into(), id))).await.unwrap(), StatusCode::NO_CONTENT);
        assert!(job(&app, id).is_none() && runs_of(&app, id).is_empty());
        // a deleted bot
        let k = mk(&app, OWL, "bot", Some("0 9 * * *"), None, None, now_ms());
        new_run(&app, &k, None, "schedule", now_ms());
        forget(&app, OWL);
        assert!(jobs(&app, "bot = ?1", &[&OWL]).is_empty() && runs_of(&app, k.id).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The adapter's word of the number of a run.
    fn says(core: &Core, n: i64, word: Value) { let mut w = word; w["n"] = json!(n); core.states.lock().unwrap().insert(n, w); }
    /// A pass of the pump of the inbox after the adapter's counter of the frame moved: it asks the adapter what became of what it holds.
    async fn look_at(app: &Arc<App>, now: i64) { crate::botinbox::frame(app, WS, Some(now as u64)); crate::botinbox::pass(app, now).await; }

    /// How the turn of a run ended: the record its engine has is asked on while the adapter says the turn runs; its word goes to the run
    /// — the word, when, the start of the last message, cleaned as the texts of the items — and to its job (the list, the history of the
    /// runs; the copy in the bot's home — the word without the text). An adapter that says nothing of it: the run stays delivered, as
    /// before. A week of nothing: `unknown`, and nothing is asked. Only a run waits: the owner's message goes as it went. The overlap of
    /// the runs does not wait for the end of the turn.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn how_the_turn_of_a_run_ended_reaches_the_run_and_its_job() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let j = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(THREAD), now);
        tick(&app, now).await;
        let r = runs_of(&app, j.id).remove(0);
        let n = r.inbox.unwrap();
        let rec = |n: i64| app.store.inbox_rows("n = ?1", &[&n]).unwrap().remove(0);
        // its engine has it, its turn runs: delivered, and asked on
        says(&core, n, json!({ "state": "taken", "turn": "running" }));
        look_at(&app, now).await;
        assert_eq!((rec(n).state.as_str(), rec(n).ends, run_of(&app, r.id).unwrap().status.as_str(), run_of(&app, r.id).unwrap().turn), ("delivered", true, "delivered", None));
        // the overlap: a run delivered holds the next one no more, whatever its turn
        let second = go(&app, &b, &j, "schedule", Some(now + 60_000), now + 60_000).await.expect("the next run goes");
        let n2 = second.inbox.unwrap();
        says(&core, n2, json!({ "state": "queued" }));
        // the turn ended with an answer
        says(&core, n, json!({ "state": "taken", "turn": "answered", "turn_at": now + 5000, "text": "The digest\u{200b} is ready:\nthree \u{7}news items" }));
        look_at(&app, now + 10_000).await;
        let done = run_of(&app, r.id).unwrap();
        assert_eq!((rec(n).ends, done.turn.as_deref(), done.turn_at, done.said.as_deref()), (false, Some("answered"), Some(now + 5000), Some("The digest is ready: three news items")));
        let Json(rs) = runs(State(app.clone()), Path((PILOT.into(), j.id))).await.unwrap();
        let first = rs["runs"].as_array().unwrap().iter().find(|x| x["id"] == r.id).unwrap().clone();
        assert_eq!((first["turn"].clone(), first["said"].clone()), (json!("answered"), json!("The digest is ready: three news items")));
        // … the job's last run is the one after it: it says nothing of a turn not its own
        let Json(l) = list(State(app.clone()), Path(PILOT.into())).await.unwrap();
        assert_eq!(l["jobs"][0]["last"].get("turn"), None, "{}", l["jobs"][0]);
        // the last run's turn ends quietly: the job says so, the copy in the bot's home — the word alone
        says(&core, n2, json!({ "state": "taken", "turn": "quiet", "turn_at": now + 70_000, "text": "NO_REPLY" }));
        look_at(&app, now + 80_000).await;
        let Json(l) = list(State(app.clone()), Path(PILOT.into())).await.unwrap();
        assert_eq!((l["jobs"][0]["last"]["turn"].clone(), l["jobs"][0]["last"]["turn_at"].clone(), l["jobs"][0]["last"].get("said")), (json!("quiet"), json!(now + 70_000), None), "a quiet turn has no text");
        eventually("the copy says it", || core.copies().last().is_some_and(|c| c["jobs"][0]["last"]["turn"] == "quiet")).await;
        assert!(core.copies().last().unwrap()["jobs"][0]["last"].get("said").is_none());
        // an adapter of before says `taken` and nothing more: delivered, as before — nothing waits
        let old = mk(&app, PILOT, "owner", Some("* * * * *"), None, Some(THREAD), now);
        let r3 = go(&app, &b, &old, "now", None, now).await.unwrap();
        says(&core, r3.inbox.unwrap(), json!({ "state": "taken" }));
        look_at(&app, now + 90_000).await;
        let r3 = run_of(&app, r3.id).unwrap();
        assert_eq!((rec(r3.inbox.unwrap()).ends, r3.status.as_str(), r3.turn), (false, "delivered", None));
        // only a run waits: the owner's message the adapter has taken is delivered, whatever the adapter says of its turn
        let Json(m) = crate::botinbox::send(State(app.clone()), Path(PILOT.into()), Json(json!({ "request_id": "rq-1", "chat": CHAT, "content": "Hello" }))).await.unwrap();
        let mn = m["n"].as_i64().unwrap();
        says(&core, mn, json!({ "state": "taken", "turn": "running" }));
        look_at(&app, now + 95_000).await;
        assert_eq!((rec(mn).state.as_str(), rec(mn).ends), ("delivered", false));
        // a week while the adapter says the turn runs: `unknown`, and nothing waits any more
        let r4 = go(&app, &b, &old, "now", None, now).await.unwrap();
        says(&core, r4.inbox.unwrap(), json!({ "state": "taken", "turn": "running" }));
        look_at(&app, now + 100_000).await;
        assert!(rec(r4.inbox.unwrap()).ends);
        look_at(&app, now + 100_000 + 7 * DAY_MS - 1000).await;
        assert_eq!((rec(r4.inbox.unwrap()).ends, run_of(&app, r4.id).unwrap().turn), (true, None), "not before the week");
        look_at(&app, now + 100_000 + 7 * DAY_MS + 1).await;
        let r4 = run_of(&app, r4.id).unwrap();
        assert_eq!((rec(r4.inbox.unwrap()).ends, r4.turn.as_deref()), (false, Some("unknown")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A failure of a job is told the owner — the way a skip by the day budget is: a push by the switch of the errors and a line to the
    /// channels of the bot's conversation of the job, with the job's name and the cause in words, not its text. The first at once — its
    /// turn ended in an error, or the run was not delivered (an adapter of before); while the job goes on failing, at most once a day of
    /// the job; a run that went well clears it — the next failure is told at once. The count is in the store: a restart of the service
    /// tells nothing again within the day. The owner's holds are no failure: a stopped workspace, the overlap.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owner_hears_of_a_failure_of_a_job_at_once_and_then_once_a_day() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let j = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(THREAD), now);
        let told = |app: &App| app.bots.jobs.told.lock().unwrap().iter().filter(|(_, t)| t.contains("failed")).map(|(_, t)| t.clone()).collect::<Vec<_>>();
        // a run not delivered — an adapter of before: told at once
        core.old.store(true, Ordering::SeqCst);
        assert_eq!(go(&app, &b, &j, "schedule", Some(now), now).await.unwrap_err().0, "adapter");
        core.old.store(false, Ordering::SeqCst);
        assert_eq!(told(&app).len(), 1);
        assert!(told(&app)[0].starts_with("the job “Morning digest” failed: the workspace does not know the bots' jobs") && !told(&app)[0].contains("Assemble"), "the name and the cause, not the text: {:?}", told(&app));
        // the owner's holds are none: a stopped workspace
        running(&app, false);
        assert_eq!(go(&app, &b, &j, "schedule", Some(now + 60_000), now + 60_000).await.unwrap_err().0, "workspace");
        running(&app, true);
        // a run whose turn ends in an error (at `at`) — the job's failure
        let failing = |app: Arc<App>, at: i64, how: &'static str| { let (core, j) = (core.clone(), j.clone()); async move {
            let b = bot(&app, PILOT);
            let r = go(&app, &b, &j, "schedule", Some(at), at).await.unwrap();
            says(&core, r.inbox.unwrap(), json!({ "state": "taken", "turn": how, "turn_at": at, "text": "API Error: 529 overloaded" }));
            look_at(&app, at + 1000).await;
            assert_eq!(run_of(&app, r.id).unwrap().turn.as_deref(), Some(how));
        } };
        // within the day: not told
        failing(app.clone(), now + 120_000, "error").await;
        assert_eq!(told(&app).len(), 1, "once a day of the job");
        // … nor after a restart of the service: the count is in the store
        let h = 3_600_000;
        let again = crate::ids::tests::reopen(&app);
        running(&again, true);
        failing(again.clone(), now + 21 * h, "error").await;
        assert_eq!((told(&again).len(), told(&app).len()), (0, 1), "the restart keeps the count");
        // more than a day after it was told: told again, the cause in words
        failing(app.clone(), now + 25 * h, "error").await;
        assert_eq!(told(&app).len(), 2);
        assert_eq!(told(&app)[1], "the job “Morning digest” failed: the run's turn ended in an error", "the line in the service's words: the engine's goes to the channels by their level");
        // a run that went well clears it: the next failure is told at once
        failing(app.clone(), now + 25 * h + 60_000, "answered").await;
        failing(app.clone(), now + 25 * h + 120_000, "error").await;
        assert_eq!(told(&app).len(), 3, "after a run that went well — at once");
        // each push of them is titled a failure, not a skip
        eventually("pushed", || app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "bot_job").count() == 3).await;
        let titles: Vec<Value> = app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "bot_job").map(|p| p["title"].clone()).collect();
        assert_eq!(titles, vec![json!("Bot “Pilot”: a job failed"); 3]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Channels and their bindings for a test: `(channel, conversation)` — a binding of that conversation to that channel, "the fact
    /// only".
    fn bind(app: &App, pairs: &[(&str, &str)]) { bind_as(app, &pairs.iter().map(|(c, s)| (*c, *s, "fact")).collect::<Vec<_>>()) }
    /// … `(channel, conversation, level)`: the level of the binding — `fact`, `brief`, `full`.
    fn bind_as(app: &App, all: &[(&str, &str, &str)]) {
        let mut ids: Vec<&str> = all.iter().map(|(c, _, _)| *c).collect();
        ids.dedup();
        app.store.put_kv("notify.channels", &json!(ids.iter().map(|c| json!({ "id": c, "kind": "webhook", "name": c })).collect::<Vec<_>>())).unwrap();
        let all: Vec<crate::channels::Binding> = all.iter().enumerate().map(|(k, (c, s, l))| serde_json::from_value(json!({ "id": format!("nb_{k}"), "channel": c, "scope": "session", "project": WS, "session": s, "content": l })).unwrap()).collect();
        crate::channels::save_bindings(app, &all).unwrap();
    }
    fn waits(app: &App, ch: &str) -> Vec<String> { app.store.outbox_pending(ch).unwrap().into_iter().map(|j| j.msg.line).collect() }
    /// What waits for channel `ch`: each line, and the text that goes with it.
    fn got(app: &App, ch: &str) -> Vec<(String, Option<String>)> { app.store.outbox_pending(ch).unwrap().into_iter().map(|j| (j.msg.line, j.msg.body)).collect() }

    /// "Result goes", chosen by the owner in the routes and by the bot in its request: "to the channels" needs a channel bound to the bot's
    /// common chat — none, refused in words. A run of "nowhere" tells the adapter so. A run of "to the channels" whose turn ended with an
    /// answer: a line "the job's name: the answer is ready" to the channels of the common chat, the answer by the level of each binding (here
    /// "the fact only": none) — but for one the end of that turn went to by a binding of the run's own conversation; a quiet turn — none; a
    /// run in the common chat itself — none (its end went there); the channels unbound since — none. The run says what became of it. A job
    /// the bot set: each line is a notification of the bot's — the switch "notify", the limit of 10 a day, which the lines and the
    /// notifications share; the owner's jobs have no such limit.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn where_the_result_of_a_job_goes() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        // no channel bound to the common chat: "to the channels" refused in words — the owner's route, the bot's
        // request
        let bad = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "x", "schedule": "0 9 * * *", "result_to": "channels" }))).await.unwrap_err();
        assert!(bad.1.now().contains("has no channel"), "{}", bad.1);
        assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "text": "x", "minutes": 5, "result_to": "channels" }), now).err(), Some(No("no_channel", None)));
        assert_eq!(decide(&app, &b, SET, CHAT, &json!({ "text": "x", "minutes": 5, "result_to": "mail" }), now).err(), Some(No("invalid", None)));
        // "nowhere": the delivery tells the adapter; "to the chat" (the default) says nothing new
        let Json(none) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "Assemble", "schedule": "0 9 * * *", "chat": THREAD, "result_to": "none" }))).await.unwrap();
        assert_eq!(none["result_to"], "none");
        let Json(r0) = run_now(State(app.clone()), Path((PILOT.into(), none["job"].as_i64().unwrap()))).await.unwrap();
        assert_eq!(core.posts().last().unwrap()["result_to"], "none");
        says(&core, r0["inbox"].as_i64().unwrap(), json!({ "state": "taken" }));
        let Json(plain) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "Assemble", "schedule": "0 10 * * *", "chat": THREAD }))).await.unwrap();
        assert_eq!(plain["result_to"], "chat");
        let Json(r1) = run_now(State(app.clone()), Path((PILOT.into(), plain["job"].as_i64().unwrap()))).await.unwrap();
        assert!(core.posts().last().unwrap().get("result_to").is_none());
        says(&core, r1["inbox"].as_i64().unwrap(), json!({ "state": "taken" }));
        // channels: A bound to the common chat; B to the common chat and to the thread
        bind(&app, &[("ch_a", CHAT), ("ch_b", CHAT), ("ch_b", THREAD)]);
        let Json(chan) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "name": "Digest", "text": "Assemble", "schedule": "0 11 * * *", "chat": THREAD, "result_to": "channels" }))).await.unwrap();
        let chan = chan["job"].as_i64().unwrap();
        let t = std::cell::Cell::new(now + 1000);
        // one run of job `id`, its turn ending `how`: what became of its line
        let ran = |app: Arc<App>, id: i64, how: &'static str| { let (core, t0) = (core.clone(), t.get()); t.set(t0 + 60_000); async move {
            let Json(r) = run_now(State(app.clone()), Path((PILOT.into(), id))).await.unwrap();
            says(&core, r["inbox"].as_i64().unwrap(), json!({ "state": "taken", "turn": how, "text": "The digest is ready: three news items" }));
            look_at(&app, t0).await;
            let id = r["id"].as_i64().unwrap();
            if how == "answered" { eventually("the line", || run_of(&app, id).unwrap().line.is_some()).await; }
            run_of(&app, id).unwrap().line
        } };
        assert_eq!(ran(app.clone(), chan, "answered").await.as_deref(), Some("sent"));
        assert_eq!((got(&app, "ch_a"), waits(&app, "ch_b").len()), (vec![(" — the job “Digest”: the answer is ready".to_string(), None)], 0), "B had the end of the turn by the thread's binding: no second line; “the fact only”: no text");
        // a quiet turn: nothing
        assert_eq!(ran(app.clone(), chan, "quiet").await.as_deref(), Some("quiet"));
        assert_eq!(waits(&app, "ch_a").len(), 1);
        // a run in the common chat: its end went to both by the common chat's own bindings
        let Json(here) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "Assemble", "schedule": "0 12 * * *", "result_to": "channels" }))).await.unwrap();
        assert_eq!(ran(app.clone(), here["job"].as_i64().unwrap(), "answered").await.as_deref(), Some("same"));
        assert_eq!((waits(&app, "ch_a").len(), waits(&app, "ch_b").len()), (1, 0));
        // unbound since
        bind(&app, &[("ch_b", THREAD)]);
        assert_eq!(ran(app.clone(), chan, "answered").await.as_deref(), Some("unbound"));
        // a job the bot set: a notification of the bot's — the switch, and the limit the lines share with the
        // notifications
        bind(&app, &[("ch_a", CHAT)]);
        let mine = act(&app, &b, SET, &decide(&app, &b, SET, THREAD, &json!({ "name": "Mine", "text": "Assemble", "schedule": "0 13 * * *", "result_to": "channels" }), now).unwrap(), now)["job"].as_i64().unwrap();
        let switch = |on: bool| { let mut all = app.store.get_kv("bots").unwrap().unwrap(); all[0]["requests_allowed"] = json!({ "notify": on, "jobs": true }); app.store.put_kv("bots", &all).unwrap(); };
        switch(false);
        assert_eq!(ran(app.clone(), mine, "answered").await.as_deref(), Some("off"));
        // … the bot setting or changing a job to the channels while the switch is off is refused in words; the owner's job is not held
        // by the bot's switch
        let off = bot(&app, PILOT);
        assert_eq!(decide(&app, &off, SET, THREAD, &json!({ "name": "More", "text": "Assemble", "schedule": "0 14 * * *", "result_to": "channels" }), now).err(), Some(No("notify_off", None)));
        assert_eq!(decide(&app, &off, SET, THREAD, &json!({ "job": mine, "result_to": "channels" }), now).err(), Some(No("notify_off", None)));
        assert!(decide(&app, &off, SET, THREAD, &json!({ "job": mine, "result_to": "chat" }), now).is_ok(), "into the conversation — taken");
        switch(true);
        assert_eq!(ran(app.clone(), mine, "answered").await.as_deref(), Some("sent"));
        for _ in 0..9 { app.store.jobs_exec("INSERT INTO bot_job_runs (job, bot, workspace, at, how, status, updated_at, line) VALUES (?1, ?2, ?3, ?4, 'now', 'delivered', ?4, 'sent')", &[&mine, &PILOT, &WS, &now]).unwrap(); }
        assert_eq!(crate::botrequests::notify_over(&app, WS, PILOT, now_ms()), Some("bot_day"), "ten lines: a notification of the bot is over its limit too");
        assert_eq!(ran(app.clone(), mine, "answered").await.as_deref(), Some("bot_day"));
        // … the owner's job has no such limit
        bind(&app, &[("ch_a", CHAT)]);
        assert_eq!(ran(app.clone(), chan, "answered").await.as_deref(), Some("sent"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner chooses at each binding how much goes to the channel — "the fact only", "briefly", "whole". The line of the result of a job
    /// "to the channels" says the answer is ready, without it; the answer goes with it by the level — none at "the fact only", plain and cut
    /// at "briefly", whole at "whole". So with a failure of a job whose turn ended in an error: the line in the service's words, the
    /// engine's error by the level; its push carries no error at all. The run's history keeps the text.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_line_of_a_result_and_of_a_failure_go_by_the_level_of_each_binding() {
        let (app, core, dir) = rig().await;
        let now = now_ms();
        let levels = |chat: &'static str| [("ch_fact", chat, "fact"), ("ch_brief", chat, "brief"), ("ch_full", chat, "full")];
        let three = |app: &App| (got(app, "ch_fact"), got(app, "ch_brief"), got(app, "ch_full"));
        bind_as(&app, &levels(CHAT));
        let Json(j) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "name": "Digest", "text": "Assemble", "schedule": "0 11 * * *", "chat": THREAD, "result_to": "channels" }))).await.unwrap();
        let id = j["job"].as_i64().unwrap();
        let ran = |app: Arc<App>, how: &'static str, text: &'static str, at: i64| { let core = core.clone(); async move {
            let Json(r) = run_now(State(app.clone()), Path((PILOT.into(), id))).await.unwrap();
            says(&core, r["inbox"].as_i64().unwrap(), json!({ "state": "taken", "turn": how, "text": text }));
            look_at(&app, at).await;
            run_of(&app, r["id"].as_i64().unwrap()).unwrap()
        } };
        // the answer: the line to the channels of the common chat, its text by the level
        let answer = "Digest: **three** news items";
        let r = ran(app.clone(), "answered", answer, now + 1000).await;
        // (each channel has its line: they are queued one after another)
        let each = |app: &App, n: usize| ["ch_fact", "ch_brief", "ch_full"].iter().all(|c| got(app, c).len() == n);
        eventually("the line", || run_of(&app, r.id).unwrap().line.is_some() && each(&app, 1)).await;
        let line = " — the job “Digest”: the answer is ready".to_string();
        assert_eq!(three(&app), (vec![(line.clone(), None)], vec![(line.clone(), Some("Digest: three news items".into()))], vec![(line.clone(), Some(answer.into()))]));
        assert_eq!(run_of(&app, r.id).unwrap().said.as_deref(), Some(answer), "the history keeps the text");
        // a failure — its turn ended in an error: to the channels of the job's conversation, the error by the level
        bind_as(&app, &levels(THREAD));
        let error = "API Error: 529 **overloaded**";
        ran(app.clone(), "error", error, now + 61_000).await;
        eventually("told", || each(&app, 2)).await;
        let fail = " — the job “Digest” failed: the run's turn ended in an error".to_string();
        let (f, b, u) = three(&app);
        assert_eq!((f[1].clone(), b[1].clone(), u[1].clone()), ((fail.clone(), None), (fail.clone(), Some("API Error: 529 overloaded".into())), (fail.clone(), Some(error.into()))));
        // … and its push has no error of the engine
        eventually("pushed", || app.push.sent.lock().unwrap().iter().any(|p| p["kind"] == "bot_job")).await;
        let pushed: Vec<Value> = app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "bot_job").cloned().collect();
        assert!(pushed.len() == 1 && pushed[0]["body"] == "the job “Digest” failed: the run's turn ended in an error", "{pushed:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the owner does is no failure of a job — a new sign-in of the bot (`account`), its settings on their way to the workspace
    /// (`settings`), the run's conversation closed while its record was on its way (`closed`): nothing is told, the count of the failures
    /// stays. A run of the bot's job held by the first two waits in the inbox and goes when the hold is over; held for ten minutes, it is
    /// skipped by its job's rule, in words of a run — never "the message goes on the new sign-in". A closed one is skipped, and its job
    /// goes on (in the common chat).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_own_doings_are_no_failure_of_a_job() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let rec = |n: i64| app.store.inbox_rows("n = ?1", &[&n]).unwrap().remove(0);
        // a new sign-in of the bot: the run waits in the inbox, and goes when the switch is done
        let signing = |thread: &str| json!({ PILOT: { "n": 1, "from": "claude-1a2b", "to": "claude-9z9z", "at": 1, "waits": null, "conversations": [{ "id": CHAT, "state": "now", "asked": true }, { "id": THREAD, "state": thread, "asked": true }] } });
        app.store.put_kv("bots_account", &signing("again")).unwrap();
        let j1 = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(THREAD), now);
        let r1 = go(&app, &b, &j1, "schedule", Some(now), now).await.unwrap();
        let n1 = r1.inbox.unwrap();
        assert_eq!((rec(n1).state.as_str(), rec(n1).why.as_deref(), run_of(&app, r1.id).unwrap().status.as_str()), ("waiting", Some("account"), "pending"));
        app.store.put_kv("bots_account", &signing("now")).unwrap();
        look_at(&app, now + 20_000).await;
        assert_eq!(run_of(&app, r1.id).unwrap().status.as_str(), "queued", "the switch done: it goes");
        says(&core, n1, json!({ "state": "taken", "turn": "answered", "text": "ok" }));
        look_at(&app, now + 30_000).await;
        // its settings on their way to the workspace: the run waits — ten minutes at most, then its job's rule skips it
        app.store.put_kv("bots_stale", &json!([{ "id": PILOT }])).unwrap();
        let j2 = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(THREAD), now);
        let r2 = go(&app, &b, &j2, "schedule", Some(now), now).await.unwrap();
        let n2 = r2.inbox.unwrap();
        assert_eq!((rec(n2).state.as_str(), rec(n2).why.as_deref()), ("waiting", Some("settings")));
        look_at(&app, now + 9 * MINUTE_MS).await;
        assert_eq!(run_of(&app, r2.id).unwrap().status.as_str(), "pending", "not before ten minutes");
        look_at(&app, now + 11 * MINUTE_MS).await;
        let r2 = run_of(&app, r2.id).unwrap();
        assert_eq!((r2.status.as_str(), r2.kind.as_deref(), r2.reason.as_deref()), ("skipped", Some("settings"), Some("the bot's settings did not get into the workspace for 10 minutes — the job's run was skipped")));
        app.store.put_kv("bots_stale", &json!([])).unwrap();
        // … the bot's new engine for its main chat the same
        app.store.put_kv("bots_account", &json!({ format!("{PILOT}:engine"): { "n": 3, "from": "", "to": "", "at": 3, "conversations": [{ "id": CHAT, "state": "ask" }], "engine": { "to": { "agent": "codex" } } } })).unwrap();
        let j4 = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(CHAT), now);
        let r4 = go(&app, &b, &j4, "schedule", Some(now), now).await.unwrap();
        assert_eq!((rec(r4.inbox.unwrap()).state.as_str(), rec(r4.inbox.unwrap()).why.as_deref()), ("waiting", Some("engine")));
        for n in 1..=5 { app.store.put_kv("bots_account", &json!({ format!("{PILOT}:engine"): { "n": 3 + n, "from": "", "to": "", "at": 3, "conversations": [{ "id": CHAT, "state": "ask" }], "engine": { "to": { "agent": "codex" } } } })).unwrap(); look_at(&app, now + 2 * n * MINUTE_MS + 30_000).await; }
        let r4 = run_of(&app, r4.id).unwrap();
        assert_eq!((r4.status.as_str(), r4.kind.as_deref(), r4.reason.as_deref()), ("skipped", Some("engine"), Some("the bot's engine was changing for more than 10 minutes — the job's run was skipped")));
        app.store.put_kv("bots_account", &json!({})).unwrap();
        // the run's conversation closed by the owner while its record was on its way
        let j3 = mk(&app, PILOT, "bot", Some("* * * * *"), None, Some(THREAD), now);
        let r3 = go(&app, &b, &j3, "schedule", Some(now), now).await.unwrap();
        says(&core, r3.inbox.unwrap(), json!({ "state": "dropped", "why": "closed" }));
        look_at(&app, now + 12 * MINUTE_MS).await;
        let r3 = run_of(&app, r3.id).unwrap();
        assert_eq!((r3.status.as_str(), r3.kind.as_deref()), ("skipped", Some("closed")));
        // none of the three is a failure: nothing told, the count stays
        assert_eq!((app.bots.jobs.told.lock().unwrap().len(), count(&app, "bot_jobs", "fail_told_at IS NOT NULL", &[])), (0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A line of the result of a job the bot set is a notification of the bot's, and its limit holds exactly — two results of one pass with
    /// one place left: one line goes, the other's run says the limit. A line counts by the moment it went, not by its run's start: one of a
    /// run begun two days ago that went an hour ago is within the day.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_results_of_one_pass_take_the_last_place_once() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        bind(&app, &[("ch_a", CHAT)]);
        let set = |name: &str| act(&app, &b, SET, &decide(&app, &b, SET, THREAD, &json!({ "name": name, "text": "Assemble", "schedule": "0 13 * * *", "result_to": "channels" }), now).unwrap(), now)["job"].as_i64().unwrap();
        let (j1, j2) = (set("First"), set("Second"));
        // eight lines that went a minute ago, and one of a run begun two days ago that went an hour ago
        let line = |at: i64, went: i64| app.store.jobs_exec("INSERT INTO bot_job_runs (job, bot, workspace, at, how, status, updated_at, line, line_at) VALUES (?1, ?2, ?3, ?4, 'now', 'delivered', ?4, 'sent', ?5)", &[&j1, &PILOT, &WS, &at, &went]).unwrap();
        for _ in 0..8 { line(now - 60_000, now - 60_000); }
        line(now - 2 * DAY_MS, now - 3_600_000);
        assert_eq!(lines_counted(&app, "bot", PILOT, now - DAY_MS), Some(9), "by the moment a line went, not by its run's start");
        // two results in one pass, one place left
        let mut runs = Vec::new();
        for j in [j1, j2] { let Json(r) = run_now(State(app.clone()), Path((PILOT.into(), j))).await.unwrap(); runs.push((r["id"].as_i64().unwrap(), r["inbox"].as_i64().unwrap())); }
        for (_, n) in &runs { says(&core, *n, json!({ "state": "taken", "turn": "answered", "text": "The digest is ready" })); }
        look_at(&app, now + 1000).await;
        let words = |app: &App| { let mut w: Vec<String> = runs.iter().filter_map(|(id, _)| run_of(app, *id).unwrap().line).collect(); w.sort(); w };
        eventually("one line, the other at the limit", || words(&app) == ["bot_day", "sent"] && waits(&app, "ch_a").len() == 1).await;
        assert_eq!(lines_counted(&app, "bot", PILOT, now - DAY_MS), Some(10));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The apps hear that the jobs of a bot or their runs changed (the hub's `bot_jobs`, next to `bot_items`): a job set by the bot, set
    /// and changed by the owner, a launch, its run moved on, its turn's end, a job cancelled by the bot and removed by the owner — each an
    /// event of its bot. A term that waits and tries again with nothing new is quiet.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_apps_hear_of_each_change_of_the_jobs_and_not_of_a_term_that_waits() {
        let (app, core, dir) = rig().await;
        let (b, now) = (bot(&app, PILOT), now_ms());
        let mut frames = app.hub.frames();
        let heard = |frames: &mut tokio::sync::broadcast::Receiver<Value>| { let mut n = 0; while let Ok(v) = frames.try_recv() { if v["kind"] == "bot_jobs" && v["bot"] == PILOT { n += 1; } } n };
        let mine = act(&app, &b, SET, &decide(&app, &b, SET, THREAD, &json!({ "text": "Assemble", "schedule": "0 9 * * *" }), now).unwrap(), now)["job"].as_i64().unwrap();
        assert_eq!(heard(&mut frames), 1, "set by the bot");
        let Json(o) = create(State(app.clone()), Path(PILOT.into()), Json(json!({ "text": "Report", "schedule": "0 10 * * *" }))).await.unwrap();
        assert_eq!(heard(&mut frames), 1, "set by the owner");
        let _ = update(State(app.clone()), Path((PILOT.into(), o["job"].as_i64().unwrap())), Json(json!({ "enabled": false }))).await.unwrap();
        assert_eq!(heard(&mut frames), 1, "changed by the owner");
        // a launch, its run moved on, its turn's end
        let r = go(&app, &b, &job(&app, mine).unwrap(), "now", None, now).await.unwrap();
        assert!(heard(&mut frames) >= 1, "launched");
        says(&core, r.inbox.unwrap(), json!({ "state": "taken", "turn": "running" }));
        look_at(&app, now + 1000).await;
        assert_eq!(heard(&mut frames), 1, "delivered");
        says(&core, r.inbox.unwrap(), json!({ "state": "taken", "turn": "answered", "text": "ready" }));
        look_at(&app, now + 2000).await;
        assert_eq!(heard(&mut frames), 1, "its turn ended");
        // cancelled by the bot, removed by the owner
        act(&app, &b, CANCEL, &json!({ "job": mine }), now);
        assert_eq!(heard(&mut frames), 1, "cancelled");
        remove(State(app.clone()), Path((PILOT.into(), o["job"].as_i64().unwrap()))).await.unwrap();
        assert_eq!(heard(&mut frames), 1, "removed");
        // a term of the bot's whose workspace does not run: it waits — said once —, and its tries again say nothing
        running(&app, false);
        let t = mk(&app, PILOT, "bot", None, Some(now - MINUTE_MS), None, now - 2 * MINUTE_MS);
        tick(&app, now).await;
        assert_eq!((heard(&mut frames), runs_of(&app, t.id).iter().map(|r| r.status.clone()).collect::<Vec<_>>()), (1, vec!["waiting".to_string()]), "it waits");
        for k in 1..=5 { tick(&app, now + k * 6 * MINUTE_MS).await; }
        assert_eq!((heard(&mut frames), runs_of(&app, t.id).len()), (0, 1), "tried again, nothing new: no event");
        let _ = std::fs::remove_dir_all(dir);
    }
}
