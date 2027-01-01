//! The host wakes a stopped workspace for the owner's word ("wake on a message", a switch of each workspace, on by default). What wakes it
//! is a record of the host's inbox alone (botinbox.rs) — the owner's message to a bot's conversation, the answer to a bot's question, a
//! message the owner scheduled: the owner's word, recorded by the host. Nothing of the workspace's own wakes it: not the bot's terms — its
//! waits, the continuation after a limit, `next_wake_at` wait for the workspace to be started —, and not a scheduled message of a bot on
//! pause either (the adapter would hold it: botpause.rs); the owner's message and answer to a bot on pause do wake it, the pause lets them
//! through — but for those recorded at or before "Stop everything" of the bot: the adapter holds the owner's word written before the stop
//! until the pause is lifted (`Pause`).
//!
//! **The owner's will.** The service stops no workspace of a bot (only its own `scratch`): a stop the service sees is the
//! owner's. A record made before the last stop seen does not wake the workspace — it goes with the first start, the owner's
//! or one for a newer record. A stop is seen when a look — a base snapshot of the hub (`on_snapshot`), or this module's own
//! look at a workspace it wakes — first finds it stopping, or stopped (or being deleted), where the look before it found it
//! anything but a stop — up (`running`, `starting`, `pending`), or `failed`: a build of a stop that went is somebody's will,
//! and the service orders none —, or at the first look the service ever has of it (whether it was stopped before, nothing
//! says: what waited then waits on); a second sight of a stop moves nothing. Its time is the time the core's answer to that
//! look came (the end of a base snapshot's `collect`): a stop cannot come out earlier than a record made before it. A build
//! that failed (`failed`) is no stop: nobody willed it, and the next wake may start the workspace. What the latest look saw
//! is kept (kv `workspace_wake`): a restart of the service is no stop, and a look begun before the latest one kept is older
//! news.
//! A word that is no state of a workspace (the core's `unknown: …` when Coder did not answer, `none`) is no news.
//!
//! **A wake**: one at a time per workspace, and none while it is coming up (whoever starts it); at most `PER_DAY` in 24 h; none while the
//! host itself is short of memory, as the core's watch tells it (cloudd pressure.rs) — a running workspace the watch finds `stalled` (`GET
//! /system/pressure/state`: ok / tight / stalled) below its own limit (one at its own limit stalls for itself), and less than
//! `HOST_LOW_SHARE` of the host's memory free (`GET /monitor`); none while the core's daily spending limit stops the workspace's turns
//! (botitems.rs `day_limit`: the inbox would hold what it wakes for, `budget`); for the owner's word at once (the record wakes the pass).
//! The switch off — the records wait as before. A limit that holds a wake costs a record nothing but its day. Right before the start a fresh
//! look: one coming up is not started again. The start goes without an update of a template that is behind (`?template=keep`: a core of
//! before updates it, as at the owner's start). Then the workspace is looked at every `POLL` — not only every 30 s of the hub's base
//! snapshot —, and once it is up the hub takes a base snapshot at its next beat (`base_wanted`). The inbox delivers when the hub sees it
//! running, its adapter answers and the bots' settings are written there (botinbox.rs: its first ten minutes cost no try, `starting`). A
//! start the core refuses, a build that fails, a workspace not running within `WAKE_WAIT` (a look decides) — a try of each record it was
//! woken for (botinbox.rs `unstarted`: the pauses and the five tries, "not delivered" `start`). A core the service does not reach costs a
//! record nothing but its day: the wake waits for it (`wake_core`); a start it does not answer within `START_WAIT` is decided by the next
//! look. The owner stops it meanwhile — no try: a stop seen, and what waited wakes it no more.
//!
//! **Why a record waits** — its `why` (and its words, `error`) while its workspace does not run: `waking` — the workspace is being started
//! (for it, or by the owner); `wake_day`, `wake_memory`, `wake_budget`, `wake_core` — a limit holds the wake (the core not reached counts);
//! `wake_off` — the switch is off; `wake_paused` — a scheduled message of a bot on pause, or a record made before "Stop everything" of its
//! bot; `stopped` — recorded before the last stop seen (its words say the stop came after it only where a look begun after it still found
//! the workspace up — otherwise, that the service had not seen it stopped yet: `stop_after`), or the workspace cannot be started now. The
//! workspace's own — `wake` of its project in the hub's snapshot, the frame `workspace_wake`, `GET /agents/api/workspaces/{ws}/wake`
//! (`public_of`).
use crate::botinbox::{self, Entry};
use crate::bots::{self, Bot};
use crate::{ApiError, App};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// What the service keeps of the wakes of the workspaces (kv): by workspace, `Ws`.
const KEY: &str = "workspace_wake";
/// At most so many wakes of one workspace in 24 h: the next one waits for the first to leave the day.
pub const PER_DAY: usize = 12;
const DAY_MS: i64 = botinbox::DAY_MS;
/// A woken workspace runs within this, or its wake did not go: the app waits as long for the owner's start
/// (state.svelte.ts), and the core lays the adapter and `env.sh` out only in an instance that runs within as long (cloudd
/// service.rs `push_env_when_running`, 90 × 2 s) — past it nothing comes up there by itself.
pub const WAKE_WAIT: i64 = 180_000;
/// The core's answer to the start is waited for at most so long: it makes the build and answers, the rest is Coder's.
const START_WAIT: Duration = Duration::from_secs(60);
/// A workspace the host wakes is looked at so often (`GET /projects/{ws}`) while its wake is under way.
const POLL: i64 = 5_000;
/// A look waits at most so long for the core.
const LOOK_WAIT: Duration = Duration::from_secs(10);
/// The host's memory as the core's watch says it is read at most so often; a word older than `MEMORY_KNOWN` is not taken
/// for what it is now (a record made in between: `recorded`).
const MEMORY_EVERY: i64 = 5_000;
const MEMORY_KNOWN: i64 = 30_000;
/// A workspace that uses this share of its own memory limit or more stands at its limit (cloudd pressure.rs
/// `AT_LIMIT_SHARE`): its stall is its own, and the core's watch acts there — it holds no wake of another workspace.
const AT_OWN_LIMIT: f64 = 0.90;
/// The host itself is short of memory when less than this share of it is free while a workspace stalls below its own limit
/// (cloudd pressure.rs `HOST_LOW_SHARE`). The free memory — the core's monitor: `host.mem_total` − `host.mem_used`, which is
/// the host's `MemAvailable` (sysinfo), the figure the watch compares.
const HOST_LOW_SHARE: f64 = 0.10;
/// The beat of the passes, and how long a pass waits for the work of its workspaces (one that is slow holds no other).
const TICK: Duration = Duration::from_secs(5);
const PASS_WAIT: Duration = Duration::from_secs(5);
/// The words (`why`) this module gives a record of the inbox — and `stopped` of botinbox.rs.
pub const WORDS: [&str; 7] = ["waking", "wake_off", "wake_paused", "wake_day", "wake_memory", "wake_budget", "wake_core"];
/// The words of a record that waits that a word of this module may take the place of: the holds of a workspace that ran
/// (`settings`, `budget`, `starting`, `behind` of botinbox.rs — it does not run now) and `retry` once it is due; not `ask`:
/// a try cut off asks the adapter by the number before anything goes (botinbox.rs).
const OVER: [&str; 6] = ["stopped", "settings", "budget", "starting", "behind", "retry"];
/// The words of the core of what a workspace is (cloudd coder.rs `simple_status`): anything else is no news.
const STATES: [&str; 8] = ["running", "starting", "pending", "stopping", "stopped", "failed", "deleting", "deleted"];

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }
/// Up: running, or coming up.
fn up(status: &str) -> bool { matches!(status, "running" | "starting" | "pending") }
/// The words of a stop: under way, or done (a workspace being deleted, or deleted, counts).
fn down(status: &str) -> bool { matches!(status, "stopping" | "stopped" | "deleting" | "deleted") }
/// A workspace seen not to run, and not on its way up: stopped, or its last build failed. No other word says so — "unknown" of a core that does not reach Coder among them.
pub(crate) fn off(status: &str) -> bool { down(status) || startable(status) }
/// The last stop of workspace `ws` seen (ms): what the owner wrote before it wakes nothing (`after_stop`).
pub(crate) fn stop_of(app: &App, ws: &str) -> Option<i64> { of(app, ws)?.stopped_at }
/// What a wake may start: a workspace stopped, or one whose last build failed.
fn startable(status: &str) -> bool { matches!(status, "stopped" | "failed") }
/// Whether `w` is a word of this module.
pub(crate) fn is_word(w: &str) -> bool { WORDS.contains(&w) }

/// What the service keeps of the wakes of one workspace.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Ws {
    /// The switch "wake on a message" is off (on by default)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub off: bool,
    /// The core's word of the workspace as the latest look saw it (`STATES`); None — never seen
    #[serde(default, skip_serializing_if = "Option::is_none")] pub status: Option<String>,
    /// The last stop seen (ms): a record made before it wakes nothing
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stopped_at: Option<i64>,
    /// That stop came after this (ms): the look before the one that saw it began then and found the workspace anything but
    /// stopped. None — the stop is the first look the service has had at it, or the look before is not known (the service
    /// restarted in between): whether a record made before it was made before the stop itself, nothing says
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stop_after: Option<i64>,
    /// The host's starts the core took, of the last 24 h (ms)
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub wakes: Vec<i64>,
    /// The wake under way
    #[serde(default, skip_serializing_if = "Option::is_none")] pub going: Option<Going>,
    /// How the last one ended
    #[serde(default, skip_serializing_if = "Option::is_none")] pub last: Option<Last>,
}

/// A wake under way: when the core was asked to start the workspace (ms) and when it took it (None — not yet, or not known
/// after a restart in the middle), and the records it is for — their numbers. `silent` — the core did not answer the start
/// within `START_WAIT`: it may have taken it, and the next look decides.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Going {
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub took: Option<i64>,
    #[serde(default)] pub records: Vec<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub silent: bool,
}

/// How a wake ended (ms): `ready` — the workspace runs (`late`: it came up after the wake's time ran out — a look saw it
/// running later); `owner` — the owner stopped it meanwhile; `failed` — it did not go (`error`: why).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Last {
    pub at: i64,
    pub how: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub late: bool,
    /// The wake ended because its time ran out (`WAKE_WAIT`), and no look has seen the workspace down since: seen running, it
    /// came up late. The service's own — not shown to the apps (`public_of`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub out_of_time: bool,
}

/// What came of a wake: `OutOfTime` — it failed because its time ran out.
#[derive(Debug, Clone, PartialEq)]
enum End { Ready, Owner, Failed(String), OutOfTime(String) }
impl End {
    fn last(&self, at: i64) -> Last {
        match self {
            End::Ready => Last { at, how: "ready".into(), ..Default::default() },
            End::Owner => Last { at, how: "owner".into(), ..Default::default() },
            End::Failed(w) => Last { at, how: "failed".into(), error: Some(w.clone()), ..Default::default() },
            End::OutOfTime(w) => Last { at, how: "failed".into(), error: Some(w.clone()), out_of_time: true, ..Default::default() },
        }
    }
}

/// What the service holds in memory of the wakes.
#[derive(Default)]
pub struct Wake {
    /// The workspaces as kept (kv), read once
    all: Mutex<Option<HashMap<String, Ws>>>,
    /// The record does not read: the state lives in `all` alone and nothing is written over it (`with`)
    blind: AtomicBool,
    /// By workspace: when the look it was last seen by began (ms) — a look begun before is older news
    seen_at: Mutex<HashMap<String, i64>>,
    /// By workspace: a limit that holds a wake wanted there (`wake_day` with the time it frees, `wake_memory`)
    held: Mutex<HashMap<String, (&'static str, Option<i64>)>>,
    /// The host's memory as last read: when, and a workspace that stalls (None — calm)
    memory: Mutex<Option<(i64, Option<String>)>>,
    /// By workspace: when it was last looked at
    polled: Mutex<HashMap<String, i64>>,
    /// The workspaces whose work a pass has under way
    busy: Mutex<HashSet<String>>,
    /// The hub takes a base snapshot at its next beat (`base_wanted`)
    base: AtomicBool,
    /// A pass at once: a record made, a look that saw something new, the switch moved
    wake: tokio::sync::Notify,
    /// Tests: a shorter wait of a pass for the work of its workspaces, and of a start for the core's answer
    #[cfg(test)]
    wait: Mutex<Option<Duration>>,
    #[cfg(test)]
    start_wait: Mutex<Option<Duration>>,
}

/// The kept state of every workspace, changed by `f` — written back when it changed. The owner's switches are in the record: one
/// that does not read is not written over — a workspace he told not to wake would be woken by the next message for good —, the state
/// lives in memory meanwhile, and the record is taken up again as soon as it reads.
fn with<R>(app: &App, f: impl FnOnce(&mut HashMap<String, Ws>) -> R) -> R {
    let mut all = lock(&app.bots.wake.all);
    if all.is_none() || app.bots.wake.blind.load(Ordering::Relaxed) {
        let kept = app.store.read_kv(KEY);
        app.bots.wake.blind.store(kept.is_err(), Ordering::Relaxed);
        if let Ok(k) = kept { *all = Some(k.unwrap_or_default()); }
    }
    let m = all.get_or_insert_with(HashMap::new);
    let was = m.clone();
    let out = f(m);
    if *m != was && !app.bots.wake.blind.load(Ordering::Relaxed) {
        if let Err(e) = serde_json::to_value(&*m).map_err(anyhow::Error::from).and_then(|v| app.store.put_kv(KEY, &v)) { tracing::warn!("waking of workspaces: the state was not saved: {e:#}"); }
    }
    out
}
fn of(app: &App, ws: &str) -> Option<Ws> { with(app, |m| m.get(ws).cloned()) }

/// What a look at a workspace brought: something the apps are to be told (`news`: a stop seen, a wake that ran out of its time
/// seen up after all, a start the core did not answer seen taken — `took`); the end of the host's wake under way there, with
/// the records it was for.
#[derive(Default)]
struct Seen { news: bool, took: bool, end: Option<(End, Vec<i64>)> }

/// A look at workspace `ws` that began at `began` and whose answer came at `answered` found it `status` (the core's word):
/// kept, unless it is no state of a workspace or older news than the latest kept (the looks are ordered by their start).
/// With no wake of the host's under way, a stop seen — its first sighting: a word of a stop (`stopping`, `stopped`, being
/// deleted) where it was anything but a stop before — up, or `failed` (the owner stopped one whose build failed: the service
/// orders no stop) — or at the first look; a second sight of it, `stopped` after `stopping`, move nothing. `failed` itself is
/// no stop: a build that failed is nobody's will, and the next wake may start it. The time of a stop is `answered`, not
/// `began`: a base snapshot's `collect` asks the core about every project for seconds, and a stop cannot come out earlier
/// than a record made before it. Of a wake under way: running ends it (`ready`), and stopping — the owner stops it; a look
/// begun after the core took the start that finds it down — stopped: the owner's stop; down otherwise: its build did not
/// go. A look begun before that tells nothing of the wake: the build may not be there yet. A start the core did not answer
/// in time (`silent`): a look begun after it was asked that finds the workspace up — the core took it (counted for the day);
/// down — it did not, and the wake did not go. The last wake ran out of its time and no look has seen the workspace down
/// since: running — it came up late (`last`: `ready`, `late`).
fn observe(app: &App, ws: &str, status: &str, began: i64, answered: i64) -> Seen {
    if !STATES.contains(&status) { return Seen::default() }
    with(app, |m| {
        // (when the look before this one began: it saw what is kept — i64::MIN, none in this run of the service)
        let before = {
            let mut seen = lock(&app.bots.wake.seen_at);
            let at = seen.entry(ws.to_string()).or_insert(i64::MIN);
            if began < *at { return Seen::default() }
            std::mem::replace(at, began)
        };
        let s = m.entry(ws.to_string()).or_default();
        let is_up = up(status);
        let mut took = false;
        if let Some(g) = s.going.as_mut().filter(|g| g.silent && began >= g.at && is_up) {
            g.silent = false;
            g.took = Some(began);
            s.wakes.retain(|t| began - t < DAY_MS);
            s.wakes.push(began);
            took = true;
        }
        let end = match &s.going {
            Some(_) if status == "running" => Some(End::Ready),
            Some(_) if status == "stopping" => Some(End::Owner),
            Some(g) if g.silent && !is_up && began >= g.at => Some(End::Failed(t!("the core did not answer the start within {} s, and the workspace is not starting (Coder: “{status}”)", START_WAIT.as_secs()))),
            Some(g) if !is_up && g.took.is_some_and(|t| began >= t) => Some(if status == "stopped" { End::Owner } else { End::Failed(t!("Coder's build ended in the state “{status}”")) }),
            _ => None,
        };
        let stop = match &end { Some(e) => *e == End::Owner, None => s.going.is_none() && down(status) && !s.status.as_deref().is_some_and(down) };
        if stop { s.stopped_at = Some(answered); s.stop_after = (before != i64::MIN && s.status.is_some()).then_some(before); }
        let mut news = stop || took;
        if let Some(l) = s.last.as_mut().filter(|l| l.out_of_time && s.going.is_none()) {
            if status == "running" { *l = Last { at: answered, how: "ready".into(), late: true, ..Default::default() }; news = true; } else if !is_up { l.out_of_time = false; }
        }
        s.status = Some(status.to_string());
        let end = end.and_then(|e| { let g = s.going.take()?; s.last = Some(e.last(answered)); Some((e, g.records)) });
        Seen { news, took, end }
    })
}
/// … for the tests of other modules (roomrig.rs).
#[cfg(test)]
pub(crate) fn seen_for_tests(app: &App, ws: &str, status: &str, at: i64) { observe(app, ws, status, at, at); }

/// A wake that ended (`observe`, the end of its time, a start the core refused): a try of each record it was for when it did
/// not go (botinbox.rs `unstarted`); the hub takes a base snapshot when it runs; the apps are told.
fn ended(app: &Arc<App>, ws: &str, end: End, records: Vec<i64>, now: i64) {
    match &end {
        // (the hub takes a base snapshot at its next beat — unless it is its own that saw it)
        End::Ready => { tracing::info!("waking: {ws} is up"); if !app.hub.running().contains(ws) { app.bots.wake.base.store(true, Ordering::Relaxed); } }
        End::Owner => tracing::info!("waking: the owner stopped {ws} while it was starting — it is not woken for the same records again"),
        End::Failed(w) | End::OutOfTime(w) => {
            tracing::warn!("waking: {ws} did not start: {w}");
            let words = t!("the workspace {ws} did not start: {w}");
            for n in records { botinbox::unstarted(app, n, &words, now); }
        }
    }
    changed(app, ws, now);
    app.bots.wake.wake.notify_one();
}
/// The wake under way in `ws` ends with `end` (not by a look).
fn finish(app: &Arc<App>, ws: &str, end: End, now: i64) {
    let records = with(app, |m| { let s = m.get_mut(ws)?; let g = s.going.take()?; s.last = Some(end.last(now)); Some(g.records) });
    if let Some(r) = records { ended(app, ws, end, r, now); }
}

/// The hub's base snapshot (hub.rs, every 30 s and whenever the memory state of a workspace changes), its look begun at
/// `began`, the core's answer in at `answered` (the end of its `collect`): what each workspace is now — a stop seen, a wake
/// that ended. A workspace no longer named (its project deleted) takes what is kept of it along. Then the `wake` of every
/// project in the hub's snapshot is the one of now (`collect` read it before it asked the core, and a wake begun meanwhile
/// would show `idle` until its next change): the hub sends the snapshot to the apps next.
pub fn on_snapshot(app: &Arc<App>, projects: &[Value], began: i64, answered: i64) {
    let mut names = HashSet::new();
    for p in projects {
        let Some(ws) = p.get("name").and_then(|n| n.as_str()).filter(|n| bots::valid_workspace(n)) else { continue };
        names.insert(ws.to_string());
        let seen = observe(app, ws, p.get("status").and_then(|s| s.as_str()).unwrap_or(""), began, answered);
        if let Some((e, r)) = seen.end { ended(app, ws, e, r, answered); } else if seen.news { changed(app, ws, answered); }
    }
    with(app, |m| m.retain(|w, _| names.contains(w)));
    app.hub.wakes(|ws| public_of(app, ws, answered));
    app.bots.wake.wake.notify_one();
}

/// Whether the hub is to take a base snapshot at its next beat (hub.rs): a workspace the host woke is up, and the inbox waits
/// for the hub to see it running.
pub fn base_wanted(app: &App) -> bool { app.bots.wake.base.swap(false, Ordering::Relaxed) }

/// What the host's wake of workspace `ws` is now, as the apps read it: `on` — the switch; `state` — `waking` (`since`: when
/// the core was asked, `records`: how many it is for) | `held` (`held`: `day`, with `until` — when one of the day's wakes
/// leaves it; `memory`; `budget` — the core's spending limit stops the turns; `core` — the core is not reached) | `idle`; `today` of `per_day`; `stopped_at` — the last stop seen (what was recorded before it wakes
/// nothing); `last` — how the last wake ended (`at`, `how`, `error`, `late`).
pub fn public_of(app: &App, ws: &str, now: i64) -> Value {
    let s = of(app, ws).unwrap_or_default();
    let mut v = json!({ "on": !s.off, "state": "idle", "today": s.wakes.iter().filter(|t| now - **t < DAY_MS).count(), "per_day": PER_DAY });
    if let Some(g) = &s.going { v["state"] = json!("waking"); v["since"] = json!(g.at); v["records"] = json!(g.records.len()); }
    else if let Some((h, until)) = lock(&app.bots.wake.held).get(ws).cloned() {
        v["state"] = json!("held"); v["held"] = json!(h.trim_start_matches("wake_"));
        if let Some(u) = until { v["until"] = json!(u); }
    }
    if let Some(t) = s.stopped_at { v["stopped_at"] = json!(t); }
    if let Some(l) = &s.last {
        v["last"] = json!({ "at": l.at, "how": l.how });
        if let Some(e) = &l.error { v["last"]["error"] = json!(e); }
        if l.late { v["last"]["late"] = json!(true); }
    }
    v
}
/// The apps are told what the host's wake of `ws` is now: its project in the hub's snapshot and the frame `workspace_wake`.
fn changed(app: &App, ws: &str, now: i64) { app.hub.wake_changed(ws, public_of(app, ws, now)); }
/// A limit holds a wake of `ws` (`why`, the time it frees) or not: the apps are told when that changed.
fn hold(app: &App, ws: &str, h: Option<(&'static str, Option<i64>)>, now: i64) {
    let moved = { let mut held = lock(&app.bots.wake.held); let was = held.get(ws).cloned(); match h { Some(h) => { held.insert(ws.to_string(), h); } None => { held.remove(ws); } } was != h };
    if moved { changed(app, ws, now); }
}

// ---- the words of the records ----

/// Whether record `e` was made after the last stop of its workspace seen (`s`): only such a record wakes it.
fn after_stop(s: &Ws, e: &Entry) -> bool { s.stopped_at.is_none_or(|t| e.created_at > t) }
/// A bot's pause as the wakes read its record: on, and the moment of "Stop everything" (`paused_by: "stop_all"`,
/// `paused_at`) — the adapter holds the owner's word recorded at or before it until the pause is lifted (agentd botpause.rs
/// `passes`: the time of a record of the inbox is its `created_at`, which the delivery carries as `at`).
#[derive(Clone, Copy, Debug, Default)]
struct Pause { on: bool, stop: Option<i64> }
impl Pause {
    fn of(b: &Bot) -> Pause { Pause { on: b.paused, stop: if b.paused && b.paused_by.as_deref() == Some("stop_all") { b.paused_at } else { None } } }
    /// Record `e` was made at or before "Stop everything" of its bot.
    fn before_stop(&self, e: &Entry) -> bool { self.stop.is_some_and(|t| e.created_at <= t) }
}
/// The bots on pause, by id (`Pause`).
type Paused = HashMap<String, Pause>;
fn pause_in(paused: &Paused, e: &Entry) -> Pause { paused.get(&e.bot).copied().unwrap_or_default() }
/// Whether record `e` wants its workspace woken: made after the last stop seen, not a scheduled message of a bot on pause, and not
/// made before "Stop everything" of its bot. A run of a job the bot set (`job`, botjobs.rs) wakes nothing: the jobs of the bot do
/// not wake its workspace (the host does not record one for a workspace that does not run, and this holds if one is).
fn wants(s: &Ws, e: &Entry, p: Pause) -> bool { e.kind != "job" && e.kind != crate::botinbox::OPENED && e.kind != crate::botinbox::FLOW && (e.kind != crate::botinbox::ROOM || e.preview["by"] == crate::roomrules::OWNER) && after_stop(s, e) && !(e.kind == "scheduled" && p.on) && !p.before_stop(e) }
/// The day's wakes of `s` at `now` are all spent: the time one of them leaves the day.
fn day_full(s: &Ws, now: i64) -> Option<i64> {
    let today: Vec<i64> = s.wakes.iter().copied().filter(|t| now - t < DAY_MS).collect();
    (today.len() >= PER_DAY).then(|| today.iter().min().copied().unwrap_or(now) + DAY_MS)
}
/// The words of a limit that holds a wake of `ws`.
fn day_words(ws: &str) -> String { t!("the workspace {ws} was woken {PER_DAY} times in a day already — the next waking comes when a day has passed since the first of them") }
fn memory_words(ws: &str, who: &str) -> String { t!("the server is short of memory (the workspace {who} is stalling) — the waking of {ws} has to wait") }
/// `limit` — the core's words of the spending limit that stops the turns (botitems.rs `day_limit`).
fn budget_words(ws: &str, limit: &str) -> String { t!("{limit} — the waking of {ws} has to wait") }
fn core_words(ws: &str) -> String { t!("the core does not answer — the waking of {ws} has to wait") }

/// Why record `e` of workspace `ws` that does not run waits (its `why` and words), as the host's wake of it stands (`s`; a
/// limit that holds it — `held`): the workspace comes up — `waking`, whatever the record; recorded before the last stop —
/// `stopped`; a scheduled message of a bot on pause, a record made before "Stop everything" of its bot — `wake_paused`;
/// the switch off — `wake_off`; a workspace that cannot be started — `stopped`; a limit — its word; otherwise it is woken
/// — `waking`.
fn word_of(ws: &str, s: &Ws, e: &Entry, p: Pause, held: &Option<(&'static str, String)>) -> (&'static str, String) {
    let status = s.status.as_deref().unwrap_or("");
    if s.going.is_some() || up(status) { return ("waking", t!("the workspace {ws} is starting — the record goes once it is ready")) }
    // the stop came after the record only where a look begun after the record still found the workspace up: otherwise the
    // words claim no order the service did not see
    if !after_stop(s, e) && s.stop_after.is_some_and(|t| e.created_at < t) { return ("stopped", t!("the workspace {ws} was stopped after this record — the host does not wake it for it: the record goes once the workspace is started")) }
    if !after_stop(s, e) { return ("stopped", t!("recorded before the service saw the workspace {ws} stopped — the host does not wake it for this record: it goes once the workspace is started")) }
    if e.kind == "scheduled" && p.on { return ("wake_paused", t!("the bot is paused — its scheduled message does not wake the workspace {ws}: it goes once the workspace is started")) }
    if p.before_stop(e) { return ("wake_paused", t!("“Stop everything” was pressed for the bot after this record — the workspace {ws} is not woken for it: the record goes once the workspace is started")) }
    if s.off { return ("wake_off", t!("“Wake on a message” is off for the workspace {ws} — the record goes once it is started")) }
    if !startable(status) && status != "stopping" { return ("stopped", t!("the workspace {ws} cannot be started now (Coder: “{status}”) — the record goes once it works")) }
    if let Some((w, said)) = held { return (w, said.clone()) }
    ("waking", t!("the workspace {ws} is starting — the record goes once it is ready"))
}

/// The records `recs` (waiting, due) of workspace `ws` that does not run get their words (`word_of`) where they changed —
/// only over the words this module may take the place of, and only while they still wait (a pass of the pump may have one
/// by now); the apps are told. What changed is the table's to say, not `recs`': a wake may give its records words twice
/// (`waking` before the start, then why it waits).
fn words(app: &App, ws: &str, s: &Ws, recs: &[Entry], paused: &Paused, held: &Option<(&'static str, String)>, now: i64) {
    let mut told = HashSet::new();
    for e in recs {
        let (why, said) = word_of(ws, s, e, pause_in(paused, e), held);
        if put_word(app, e.n, why, &said, now) { told.insert(e.bot.clone()); }
    }
    for b in told { app.hub.bot_inbox_changed(&b); }
}
/// Record `n`'s word, when it still waits, is due, its word is one a word of this module may take the place of and it says
/// something else now. Whether it changed.
fn put_word(app: &App, n: i64, why: &str, said: &str, now: i64) -> bool {
    let over = OVER.iter().chain(WORDS.iter()).map(|w| format!("'{w}'")).collect::<Vec<_>>().join(", ");
    app.store.inbox_exec(&format!("UPDATE bot_inbox SET why = ?2, error = ?3, updated_at = ?4 WHERE n = ?1 AND state = 'waiting' AND next_at <= ?4 AND (why IS NULL OR why IN ({over})) AND (why IS NOT ?2 OR error IS NOT ?3)"), &[&n, &why, &said, &now]).unwrap_or(0) > 0
}

/// A record made for a workspace that does not run (botinbox.rs `record`): its word now — whether the host wakes the
/// workspace for it (`waking`; a limit, as last known: `wake_day`, `wake_memory`, `wake_core`) or not (`stopped`, `wake_off`,
/// `wake_paused`) —, so that the route's answer says so, and a pass at once: for the owner's word, at once. A workspace the
/// service has not seen yet (the first look after its start has not come): the record as it is, `stopped`.
pub(crate) fn recorded(app: &Arc<App>, mut e: Entry, b: &Bot, now: i64) -> Entry {
    app.bots.wake.wake.notify_one();
    let Some(s) = of(app, &e.workspace).filter(|s| s.status.is_some()) else { return e };
    if e.state != "waiting" { return e }
    let free = s.going.is_none() && !s.status.as_deref().is_some_and(up) && !s.off && wants(&s, &e, Pause::of(b));
    let held = if !free { None } else if day_full(&s, now).is_some() { Some(("wake_day", day_words(&e.workspace))) } else {
        lock(&app.bots.wake.memory).clone().filter(|(at, _)| now - at < MEMORY_KNOWN).and_then(|(_, who)| who).map(|who| ("wake_memory", memory_words(&e.workspace, &who)))
            .or_else(|| lock(&app.bots.wake.held).get(&e.workspace).filter(|(h, _)| *h == "wake_core").map(|_| ("wake_core", core_words(&e.workspace))))
    };
    let (why, said) = word_of(&e.workspace, &s, &e, Pause::of(b), &held);
    if put_word(app, e.n, why, &said, now.max(e.next_at)) { e.why = Some(why.into()); e.error = Some(said); app.hub.bot_inbox_changed(&e.bot); }
    e
}

// ---- the pass ----

/// The background (main.rs): a pass every `TICK`, or at once when a record is made, a look saw something new, the switch moved.
pub fn start(app: Arc<App>) {
    tokio::spawn(async move {
        loop {
            let _ = tokio::time::timeout(TICK, app.bots.wake.wake.notified()).await;
            pass(&app, now_ms()).await;
        }
    });
}

/// A workspace whose work a pass has under way (`Wake::busy`): it leaves the set however that work ends.
struct Busy(Arc<App>, String);
impl Drop for Busy { fn drop(&mut self) { lock(&self.0.bots.wake.busy).remove(&self.1); } }
fn take(app: &Arc<App>, ws: &str) -> Option<Busy> {
    let mut busy = lock(&app.bots.wake.busy);
    if !busy.insert(ws.to_string()) { return None }
    Some(Busy(app.clone(), ws.to_string()))
}

/// One pass at `now`. The wakes under way: done once the hub sees the workspace running; looked at every `POLL` (at once
/// after a start the core did not answer), and past `WAKE_WAIT` once more — running, the wake is `ready`, otherwise out of
/// its time (a core that does not answer gives no verdict). The records that wait in a workspace the hub does not see
/// running — one the service has seen —, workspace by workspace: their words, and a wake when one of them wants it and
/// nothing holds it (`wake_up`). The work of each workspace — a look, a start — goes side by side; the pass waits for it a
/// short while.
pub(crate) async fn pass(app: &Arc<App>, now: i64) {
    let running = app.hub.running();
    let mut work = Vec::new();
    let going: Vec<(String, Going)> = with(app, |m| m.iter().filter_map(|(w, s)| Some((w.clone(), s.going.clone()?))).collect());
    for (ws, g) in going {
        if lock(&app.bots.wake.busy).contains(&ws) { continue }
        if running.contains(&ws) {
            if let Some((e, r)) = observe(app, &ws, "running", now, now).end { ended(app, &ws, e, r, now); }
            continue
        }
        // its time is out: a look decides — not what was seen last (a restart of the service longer than the wake, a look that
        // has not come yet); a start the core did not answer in time: the next pass looks, and decides
        let late = now - g.at >= WAKE_WAIT;
        let due = late || g.silent || lock(&app.bots.wake.polled).get(&ws).is_none_or(|t| now - t >= POLL || *t > now);
        if !due { continue }
        let Some(busy) = take(app, &ws) else { continue };
        let app = app.clone();
        work.push(tokio::spawn(async move {
            let ws = busy.1.clone();
            match look(&app, &ws, now).await {
                // the project gone — the wake did not go
                Looked::Gone => finish(&app, &ws, End::Failed(t!("the core does not know it any more").into()), now),
                // the core does not answer: no verdict — the next pass looks again (an unreachable core costs no try)
                Looked::Silent => {}
                // (running: the look has ended it, `ready`)
                _ if late => {
                    let st = of(&app, &ws).and_then(|s| s.status).unwrap_or_default();
                    finish(&app, &ws, End::OutOfTime(t!("it did not come up within {} min (Coder: “{st}”)", WAKE_WAIT / 60_000)), now);
                }
                _ => {}
            }
            drop(busy);
        }));
    }
    let waiting = app.store.inbox_rows("state = 'waiting' AND next_at <= ?1 ORDER BY n", &[&now]).unwrap_or_default();
    let mut by_ws: HashMap<String, Vec<Entry>> = HashMap::new();
    for e in waiting { if !running.contains(&e.workspace) { by_ws.entry(e.workspace.clone()).or_default().push(e); } }
    // a limit held a wake where nothing wants one any more
    let gone: Vec<String> = lock(&app.bots.wake.held).keys().filter(|w| !by_ws.contains_key(*w)).cloned().collect();
    for w in gone { hold(app, &w, None, now); }
    let paused: Paused = bots::all(app).into_iter().filter(|b| b.paused).map(|b| (b.id.clone(), Pause::of(&b))).collect();
    for (ws, recs) in by_ws {
        if lock(&app.bots.wake.busy).contains(&ws) { continue }
        let Some(s) = of(app, &ws).filter(|s| s.status.is_some()) else { continue };
        let wanting: Vec<i64> = recs.iter().filter(|e| wants(&s, e, pause_in(&paused, e))).map(|e| e.n).collect();
        let status = s.status.clone().unwrap_or_default();
        if s.going.is_some() || up(&status) || wanting.is_empty() || s.off || !startable(&status) {
            // what joins a wake under way is a record it is for, too — not while the switch is off: the wake goes on, but it is
            // not for what is recorded then, and its failure costs that no try
            if s.going.is_some() && !s.off { with(app, |m| if let Some(g) = m.get_mut(&ws).and_then(|s| s.going.as_mut()) { for n in &wanting { if !g.records.contains(n) { g.records.push(*n); } } }); }
            hold(app, &ws, None, now);
            words(app, &ws, &s, &recs, &paused, &None, now);
            continue
        }
        if let Some(until) = day_full(&s, now) {
            hold(app, &ws, Some(("wake_day", Some(until))), now);
            words(app, &ws, &s, &recs, &paused, &Some(("wake_day", day_words(&ws))), now);
            continue
        }
        let Some(busy) = take(app, &ws) else { continue };
        let (app, paused) = (app.clone(), paused.clone());
        work.push(tokio::spawn(async move { wake_up(&app, &busy.1, recs, &paused, now).await; drop(busy); }));
    }
    #[cfg(test)]
    let wait = lock(&app.bots.wake.wait).unwrap_or(PASS_WAIT);
    #[cfg(not(test))]
    let wait = PASS_WAIT;
    let _ = tokio::time::timeout(wait, futures_util::future::join_all(work)).await;
}

/// Whether the host's memory holds a wake now — the host itself is short of it, as the core's watch tells (cloudd
/// pressure.rs): a running workspace the watch finds `stalled` (its top level) below its own limit, and less than
/// `HOST_LOW_SHARE` of the host's memory free (`host_short`) —, the name of the one that stalls. One at its own limit
/// (`AT_OWN_LIMIT`, by its memory in the hub's base snapshot) stalls for itself; one the snapshot has no memory of counts. A
/// workspace that stalls in a subtree of its own (a container with a smaller limit inside it) while the host has memory holds
/// nothing (one workspace does not stop the wakes of the others). A core that does not say — its watch, its monitor — holds
/// nothing either: the watch guards the host's memory itself, and a hold without end is worse. Read at most every
/// `MEMORY_EVERY`.
async fn stalled(app: &App, now: i64) -> Option<String> {
    if let Some((at, who)) = lock(&app.bots.wake.memory).clone() { if (0..MEMORY_EVERY).contains(&(now - at)) { return who } }
    let own = |name: &str| app.hub.memory_of(name).is_some_and(|m| { let (used, limit) = (m["used"].as_f64().unwrap_or(0.0), m["limit"].as_f64().unwrap_or(0.0)); limit > 0.0 && used >= limit * AT_OWN_LIMIT });
    let who = match tokio::time::timeout(LOOK_WAIT, app.core_get("/system/pressure/state")).await {
        Ok(Ok(v)) => v.as_object().and_then(|o| o.iter().find(|(k, x)| x.get("state").and_then(|s| s.as_str()) == Some("stalled") && !own(k)).map(|(k, _)| k.chars().take(48).collect::<String>())),
        _ => None,
    };
    let who = match who { Some(w) if host_short(app).await => Some(w), _ => None };
    *lock(&app.bots.wake.memory) = Some((now, who.clone()));
    who
}

/// Whether less than `HOST_LOW_SHARE` of the host's memory is free, as the core's monitor says (`GET /monitor`: `host`); a
/// monitor that does not answer, or has measured nothing yet (`mem_total` 0) — no.
async fn host_short(app: &App) -> bool {
    let Ok(Ok(v)) = tokio::time::timeout(LOOK_WAIT, app.core_get("/monitor")).await else { return false };
    let (used, total) = (v.pointer("/host/mem_used").and_then(|x| x.as_f64()).unwrap_or(0.0), v.pointer("/host/mem_total").and_then(|x| x.as_f64()).unwrap_or(0.0));
    total > 0.0 && total - used < total * HOST_LOW_SHARE
}

/// The wake of stopped workspace `ws` for its records that want it (`recs` — its records that wait, for their words too): not while the host's memory is short
/// (`wake_memory`), nor while the core's daily spending limit stops the workspace's turns (`wake_budget`: the inbox would hold the records there, and the workspace
/// would run for nothing). Then a fresh look at it: the hub's base snapshot may be 30 s old, and a workspace coming up — whoever started it — is not started again
/// (its records wait for it, `waking`); a stop it shows is seen, and what was recorded before it wants nothing. Kept before the core is asked — a restart in the
/// middle knows of it —, the records `waking`; then the start without an update of the template (`?template=keep`). The core took it: counted for the day, what it
/// says of the workspace is a look, and the hub takes a base snapshot at its next beat (the apps see it start). A build under way already (Coder's 409 "already
/// active", which a core of before passes on as its 500): no wake of the host's and no try — the next pass looks. A core the service does not reach ("the core does
/// not answer" — at the look or at the start): the wake does not begin, no try — it waits for the core (`wake_core`). No answer to the start in `START_WAIT`: no
/// failure — the core may have taken it (`silent`), and the next look decides (`observe`). Refused otherwise: the wake did not go — a try of its records.
async fn wake_up(app: &Arc<App>, ws: &str, recs: Vec<Entry>, paused: &Paused, now: i64) {
    if let Some(who) = stalled(app, now).await {
        hold(app, ws, Some(("wake_memory", None)), now);
        if let Some(s) = of(app, ws) { words(app, ws, &s, &recs, paused, &Some(("wake_memory", memory_words(ws, &who))), now); }
        return
    }
    if let Some(limit) = crate::botitems::day_limit(app, ws).await {
        hold(app, ws, Some(("wake_budget", None)), now);
        if let Some(s) = of(app, ws) { words(app, ws, &s, &recs, paused, &Some(("wake_budget", budget_words(ws, &limit.words))), now); }
        return
    }
    match look(app, ws, now).await {
        Looked::Gone => return,
        Looked::Silent => {
            hold(app, ws, Some(("wake_core", None)), now);
            if let Some(s) = of(app, ws) { words(app, ws, &s, &recs, paused, &Some(("wake_core", core_words(ws))), now); }
            return
        }
        Looked::Saw(st) if STATES.contains(&st.as_str()) && !startable(&st) => {
            hold(app, ws, None, now);
            if let Some(s) = of(app, ws) { words(app, ws, &s, &recs, paused, &None, now); }
            return
        }
        _ => {}
    }
    let started = with(app, |m| {
        let s = m.entry(ws.to_string()).or_default();
        if s.going.is_some() || !s.status.as_deref().is_some_and(startable) || s.off { return None }
        let wanting: Vec<i64> = recs.iter().filter(|e| wants(s, e, pause_in(paused, e))).map(|e| e.n).collect();
        if wanting.is_empty() { return None }
        s.going = Some(Going { at: now, records: wanting, ..Default::default() });
        Some(s.clone())
    });
    let Some(s) = started else { return };
    let wanting = s.going.as_ref().map(|g| g.records.clone()).unwrap_or_default();
    tracing::info!("waking: starting {ws} for the inbox records {wanting:?}");
    lock(&app.bots.wake.polled).insert(ws.to_string(), now);
    hold(app, ws, None, now);
    words(app, ws, &s, &recs, paused, &None, now);
    changed(app, ws, now);
    #[cfg(test)]
    let wait = lock(&app.bots.wake.start_wait).unwrap_or(START_WAIT);
    #[cfg(not(test))]
    let wait = START_WAIT;
    match tokio::time::timeout(wait, app.core_post(&format!("/projects/{ws}/workspace/start?template=keep"), &json!({}))).await {
        Ok(Ok(v)) => {
            let took = now.max(now_ms());
            with(app, |m| if let Some(s) = m.get_mut(ws) { if let Some(g) = s.going.as_mut() { g.took = Some(took); } s.wakes.retain(|t| took - t < DAY_MS); s.wakes.push(took); });
            // (only up: a word of before the build would be older news than the start)
            if let Some(st) = v.pointer("/workspace/status").and_then(|s| s.as_str()).filter(|s| up(s)) {
                if let Some((e, r)) = observe(app, ws, st, took, took).end { ended(app, ws, e, r, now); }
            }
            app.bots.wake.base.store(true, Ordering::Relaxed);
            changed(app, ws, now);
        }
        Ok(Err(e)) => {
            let said = crate::chanfmt::mask_secrets(&format!("{e:#}")).chars().take(300).collect::<String>();
            if crate::i18n::en(&e).starts_with("the core does not answer") {
                tracing::info!("waking: the core does not answer — {ws} has to wait, no tries of the records are spent: {said}");
                with(app, |m| if let Some(s) = m.get_mut(ws) { s.going = None; });
                hold(app, ws, Some(("wake_core", None)), now);
                if let Some(s) = of(app, ws) { words(app, ws, &s, &recs, paused, &Some(("wake_core", core_words(ws))), now); }
                changed(app, ws, now);
            } else if said.contains("HTTP 409") || said.contains("already active") {
                tracing::info!("waking: a build of {ws} is under way already — no start by the host, the records wait for it: {said}");
                with(app, |m| if let Some(s) = m.get_mut(ws) { s.going = None; });
                lock(&app.bots.wake.polled).remove(ws);
                changed(app, ws, now);
            } else {
                finish(app, ws, End::Failed(t!("the core did not start it: {said}")), now);
            }
        }
        Err(_) => {
            tracing::info!("waking: the core did not answer the start of {ws} within {} s — the next look decides", START_WAIT.as_secs());
            with(app, |m| if let Some(g) = m.get_mut(ws).and_then(|s| s.going.as_mut()) { g.silent = true; });
            lock(&app.bots.wake.polled).remove(ws);
            changed(app, ws, now);
        }
    }
}

/// What a look at a workspace came to.
enum Looked {
    /// the core's word of it (one of `STATES` — or not: `unknown: …` when Coder did not answer it)
    Saw(String),
    /// the core knows the project no more (404)
    Gone,
    /// the core did not answer (it is not reached, or says nothing in `LOOK_WAIT`)
    Silent,
    /// the core answered with a refusal of its own
    Refused,
}

/// A look at workspace `ws` (`GET /projects/{ws}`), begun at `now`: what the core says of it is a look of its own (`observe`)
/// — a stop seen; the end of the wake under way there (running: the hub takes a base snapshot at its next beat, `ended`); a
/// start the core did not answer seen taken (the hub takes a base snapshot too: the apps see it start).
async fn look(app: &Arc<App>, ws: &str, now: i64) -> Looked {
    lock(&app.bots.wake.polled).insert(ws.to_string(), now);
    match tokio::time::timeout(LOOK_WAIT, app.core_get(&format!("/projects/{ws}"))).await {
        Ok(Ok(v)) => {
            let st = v.pointer("/workspace/status").and_then(|s| s.as_str()).unwrap_or("").to_string();
            let seen = observe(app, ws, &st, now, now.max(now_ms()));
            if seen.took { app.bots.wake.base.store(true, Ordering::Relaxed); }
            if let Some((e, r)) = seen.end { ended(app, ws, e, r, now); } else if seen.news { changed(app, ws, now); }
            Looked::Saw(st)
        }
        Ok(Err(e)) => {
            let said = crate::i18n::en(&e);
            if said.starts_with("core 404") { Looked::Gone } else if said.starts_with("the core does not answer") { Looked::Silent } else { Looked::Refused }
        }
        Err(_) => Looked::Silent,
    }
}

// ---- the switch ----

/// The project `ws` is: the hub's base snapshot names it, or the core knows it.
async fn known(app: &App, ws: &str) -> Result<(), ApiError> {
    let missing = || ApiError(StatusCode::NOT_FOUND, said!("workspace not found").into());
    if !bots::valid_workspace(ws) { return Err(missing()) }
    if app.hub.known(ws) { return Ok(()) }
    match app.core_get(&format!("/projects/{ws}")).await {
        Ok(_) => Ok(()),
        Err(e) if crate::i18n::en(&e).starts_with("core 404") => Err(missing()),
        Err(e) => Err(ApiError(StatusCode::BAD_GATEWAY, crate::i18n::said(&e))),
    }
}

/// `GET /agents/api/workspaces/{ws}/wake` — the switch "wake on a message" of workspace `ws` and what the host's wake of
/// it is now: `{workspace, wake}` (`public_of`).
pub async fn get_route(State(app): State<Arc<App>>, Path(ws): Path<String>) -> Result<Json<Value>, ApiError> {
    known(&app, &ws).await?;
    Ok(Json(json!({ "workspace": ws, "wake": public_of(&app, &ws, now_ms()) })))
}

/// The body of `PUT …/wake`. `on` that is not there is Null: the route refuses it in its own words (400), not axum's
/// extractor (422 in English).
#[derive(Deserialize)]
pub struct Switch { #[serde(default)] pub on: Value }

/// `PUT /agents/api/workspaces/{ws}/wake {on}` — the switch: on (the default) — a record of the host's inbox made after the
/// owner's last stop of the stopped workspace wakes it; off — the records wait for the owner's start, as before. A wake
/// under way goes on. The answer — as `GET`; the apps are told.
pub async fn put_route(State(app): State<Arc<App>>, Path(ws): Path<String>, Json(b): Json<Switch>) -> Result<Json<Value>, ApiError> {
    let on = b.on.as_bool().ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, said!("on must be true or false").into()))?;
    known(&app, &ws).await?;
    with(&app, |m| m.entry(ws.clone()).or_default().off = !on);
    let now = now_ms();
    changed(&app, &ws, now);
    app.bots.wake.wake.notify_one();
    Ok(Json(json!({ "workspace": ws, "wake": public_of(&app, &ws, now) })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::RawQuery;
    use axum::response::IntoResponse;
    use std::collections::VecDeque;

    const BOT: &str = "a1b2c3d4e5f6";
    const OTHER: &str = "b1b2c3d4e5f6";
    const FAR: &str = "c1b2c3d4e5f6";
    const WS: &str = "orbit-api";
    const WS2: &str = "ws-two";
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const CHAT2: &str = "c0000000-0000-4000-8000-0000000000c2";
    const CHAT3: &str = "c0000000-0000-4000-8000-0000000000c3";

    /// A core with workspaces and their adapters, as the tests tell them to be.
    #[derive(Default)]
    struct Core {
        /// by workspace: the core's word of it; none — the core does not know it (404)
        status: Mutex<HashMap<String, String>>,
        /// what the starts answer, in turn; none left — 200, and the workspace is `starting`
        starts: Mutex<VecDeque<(u16, Value)>>,
        /// by workspace: its start takes so long (ms)
        slow: Mutex<HashMap<String, u64>>,
        /// `GET /system/pressure/state`
        pressure: Mutex<Value>,
        /// `GET /monitor`; none — 404
        monitor: Mutex<Option<Value>>,
        /// `GET /agents/budgets/state`; none — 404 (the service takes it for no limit)
        budgets: Mutex<Option<Value>>,
        /// the adapters do not answer
        down: AtomicBool,
        /// the calls: "METHOD /path[?query]"
        calls: Mutex<Vec<String>>,
        /// the deliveries of the inbox: the workspace and the body
        delivered: Mutex<Vec<(String, Value)>>,
        /// the files written in the workspaces, by path
        files: Mutex<HashMap<String, String>>,
        /// the core's door: shut, the service does not reach it
        door: Door,
    }
    /// A core the service does not reach ("the core does not answer"): a door in front of it — shut, every connection to it is
    /// closed at once, and those it had are cut.
    #[derive(Default)]
    struct Door { shut: AtomicBool, open: Mutex<Vec<tokio::task::AbortHandle>> }
    impl Door {
        fn shut(&self) { self.shut.store(true, Ordering::Relaxed); for h in self.open.lock().unwrap().drain(..) { h.abort(); } }
        fn open(&self) { self.shut.store(false, Ordering::Relaxed); }
    }
    impl Core {
        fn set(&self, ws: &str, status: &str) { self.status.lock().unwrap().insert(ws.into(), status.into()); }
        fn starts(&self, ws: &str) -> Vec<String> { let p = format!("POST /projects/{ws}/workspace/start"); self.calls.lock().unwrap().iter().filter(|c| c.starts_with(&p)).cloned().collect() }
        fn looks(&self, ws: &str) -> usize { let p = format!("GET /projects/{ws}"); self.calls.lock().unwrap().iter().filter(|c| **c == p).count() }
        fn refuse(&self) { self.starts.lock().unwrap().push_back((500, json!({ "error": "coder POST /api/v2/workspaces/0b0b/builds: HTTP 500: provisioner busy" }))); }
        /// The host's monitor says this share of its 16 GB is free.
        fn host_free(&self, share: f64) { *self.monitor.lock().unwrap() = Some(json!({ "host": { "mem_used": (16e9 * (1.0 - share)) as u64, "mem_total": 16_000_000_000u64 } })); }
    }
    fn view(c: &Core, p: &str) -> Option<Value> { c.status.lock().unwrap().get(p).map(|st| json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": st } })) }
    fn bot(id: &str, ws: &str, chat: &str) -> Value { json!({ "id": id, "workspace": ws, "name": format!("B{}", &id[..2]), "slug": format!("b{}", &id[..2]), "avatar": "face:pilot:blue", "chat_session": chat, "threads": [] }) }

    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        *core.pressure.lock().unwrap() = json!({});
        core.host_free(0.75);
        type S = State<Arc<Core>>;
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                c.calls.lock().unwrap().push(format!("GET /projects/{p}"));
                match view(&c, &p) { Some(v) => Json(v).into_response(), None => (StatusCode::NOT_FOUND, Json(json!({ "error": "project not found" }))).into_response() } }))
            // as a core of before takes it: its handler reads the name alone — no query, no body
            .route("/api/projects/{p}/workspace/start", axum::routing::post(|State(c): S, Path(p): Path<String>, RawQuery(q): RawQuery| async move {
                c.calls.lock().unwrap().push(format!("POST /projects/{p}/workspace/start{}", q.map(|q| format!("?{q}")).unwrap_or_default()));
                let slow = c.slow.lock().unwrap().get(&p).copied();
                if let Some(ms) = slow { tokio::time::sleep(Duration::from_millis(ms)).await; }
                let next = c.starts.lock().unwrap().pop_front();
                match next {
                    // the core goes away in the middle of the start: the connection is cut, no answer
                    Some((0, _)) => { c.door.shut(); tokio::time::sleep(Duration::from_millis(200)).await; StatusCode::BAD_GATEWAY.into_response() }
                    Some((code, v)) => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response(),
                    None => { c.set(&p, "starting"); Json(view(&c, &p)).into_response() }
                } }))
            .route("/api/system/pressure/state", axum::routing::get(|State(c): S| async move { Json(c.pressure.lock().unwrap().clone()) }))
            .route("/api/monitor", axum::routing::get(|State(c): S| async move { match c.monitor.lock().unwrap().clone() { Some(v) => Json(v).into_response(), None => StatusCode::NOT_FOUND.into_response() } }))
            .route("/api/agents/budgets/state", axum::routing::get(|State(c): S| async move { match c.budgets.lock().unwrap().clone() { Some(v) => Json(v).into_response(), None => StatusCode::NOT_FOUND.into_response() } }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move {
                if c.down.load(Ordering::Relaxed) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))).into_response() }
                Json(json!({ "version": "0.1.0", "bot_threads": true, "bot_items": 3, "bot_inbox": 1, "bot_pause": 2 })).into_response() }))
            // the bots' routes of the adapters: a delivery of the inbox is kept; "the settings are fresh" (`fresh`) is a call
            // alone
            .route("/api/projects/{p}/bots/{*op}", axum::routing::post(|State(c): S, Path((p, op)): Path<(String, String)>, Json(b): Json<Value>| async move {
                c.calls.lock().unwrap().push(format!("POST /projects/{p}/bots/{op}"));
                if op != "fresh" { c.delivered.lock().unwrap().push((p, b)); }
                Json(json!({ "state": "queued" })) }))
            .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/fs/file", axum::routing::put(|State(c): S, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>, body: String| async move {
                c.calls.lock().unwrap().push(format!("PUT fs {}", q["path"]));
                c.files.lock().unwrap().insert(q["path"].clone(), body);
                Json(json!({})) }))
            .with_state(core.clone());
        // the core, and its door in front of it
        let inner = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = inner.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(inner, router).await.unwrap(); });
        let outer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = outer.local_addr().unwrap();
        let c = core.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut from, _)) = outer.accept().await else { continue };
                if c.door.shut.load(Ordering::Relaxed) { drop(from); continue }
                let h = tokio::spawn(async move { if let Ok(mut s) = tokio::net::TcpStream::connect(to).await { let _ = tokio::io::copy_bidirectional(&mut from, &mut s).await; } });
                let mut open = c.door.open.lock().unwrap();
                open.retain(|h| !h.is_finished());
                open.push(h.abort_handle());
            }
        });
        let (app, dir) = crate::ids::tests::app_at(format!("http://{addr}"));
        app.store.put_kv("bots", &json!([bot(BOT, WS, CHAT), bot(OTHER, WS, CHAT2), bot(FAR, WS2, CHAT3)])).unwrap();
        (app, core, dir)
    }

    /// The hub's base snapshot, begun at `at`: the workspaces as `list` says (a running one with its subscription's
    /// snapshot, `hub: true`), taken in.
    fn snap(app: &Arc<App>, list: &[(&str, &str)], at: i64) {
        let projects: Vec<Value> = list.iter().map(|(ws, st)| json!({ "name": ws, "status": st, "sessions": [], "ptys": [], "hub": *st == "running" })).collect();
        app.hub.set_projects(projects.clone());
        on_snapshot(app, &projects, at, at);
    }
    /// A record of bot `bot` to `chat` of kind `kind`, made at `at` as `record` (botinbox.rs) makes it: waiting — `stopped`
    /// and its word asked (`recorded`) where the hub does not see the workspace running.
    fn put(app: &Arc<App>, bot: &str, chat: &str, kind: &str, at: i64) -> i64 {
        let b = bots::one(app, bot).unwrap();
        let running = app.hub.running().contains(&b.workspace);
        let e = Entry { n: 0, workspace: b.workspace.clone(), bot: bot.into(), chat: chat.into(), kind: kind.into(), body: json!({ "content": [{ "type": "text", "text": "x" }] }), request_id: Some(format!("t-{}", uuid::Uuid::new_v4().simple())), state: "waiting".into(), tries: 0, next_at: at, why: (!running).then(|| "stopped".to_string()), error: None, legacy: false,
            created_at: at, updated_at: at, done_at: None, retry_of: None, scheduled: None, size: 10, heard_at: None, preview: json!({ "text": "x" }), common: true, run: None, ends: false };
        let n = app.store.inbox_insert(&e).unwrap().unwrap();
        if running { n } else { recorded(app, rec(app, n), &b, at).n }
    }
    fn rec(app: &App, n: i64) -> Entry { app.store.inbox_rows("n = ?1", &[&n]).unwrap().remove(0) }
    fn state(app: &App, n: i64) -> (String, Option<String>, i64) { let e = rec(app, n); (e.state, e.why, e.tries) }
    fn words_of(app: &App, n: i64) -> String { rec(app, n).error.unwrap_or_default() }
    async fn send(app: &Arc<App>, bot: &str, chat: &str, text: &str, rid: &str) -> Value { botinbox::send(State(app.clone()), Path(bot.to_string()), Json(json!({ "chat": chat, "content": text, "request_id": rid }))).await.map(|Json(v)| v).unwrap() }
    async fn read(app: &Arc<App>, ws: &str) -> Result<Value, ApiError> { get_route(State(app.clone()), Path(ws.to_string())).await.map(|Json(v)| v) }
    async fn switch(app: &Arc<App>, ws: &str, on: Value) -> Result<Value, ApiError> { put_route(State(app.clone()), Path(ws.to_string()), Json(Switch { on })).await.map(|Json(v)| v) }
    fn going(app: &App, ws: &str) -> Option<Going> { of(app, ws).and_then(|s| s.going) }
    /// The service restarted: what it held in memory is gone; what it kept is read anew.
    fn restart(app: &App) { *lock(&app.bots.wake.all) = None; lock(&app.bots.wake.seen_at).clear(); lock(&app.bots.wake.polled).clear(); lock(&app.bots.wake.held).clear(); *lock(&app.bots.wake.memory) = None; }
    fn frames(rx: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<Value> { let mut out = Vec::new(); while let Ok(v) = rx.try_recv() { if v["kind"] == "workspace_wake" { out.push(v); } } out }

    /// A stopped workspace is started for the owner's word and takes it once it is ready: the answer of the route says the host wakes it (`waking`);
    /// one start, at the pass the record woke, after a fresh look at it and without an update of the template (`?template=keep` — a core of before
    /// reads no query: its start is the same call); the apps are told (`workspace_wake`, `wake` of its project) and the hub takes a base snapshot;
    /// it comes up — looked at every 5 s, not started again; it runs
    /// — the wake is over and the hub takes a base snapshot; once the hub sees it running the inbox delivers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_workspace_is_started_for_the_owners_word_and_takes_it_when_ready() {
        let (app, core, dir) = rig().await;
        let mut rx = app.hub.frames();
        let t0 = now_ms();
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t0 - 60_000);
        let v = send(&app, BOT, CHAT, "wake up and look at the logs", "r-1").await;
        let n = v["n"].as_i64().unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str(), v["error"].as_str()), (Some("waiting"), Some("waking"), Some("the workspace orbit-api is starting — the record goes once it is ready")));
        assert!(core.starts(WS).is_empty(), "the route starts nothing itself");
        let t = t0.max(now_ms()) + 1_000;
        pass(&app, t).await;
        assert_eq!(core.starts(WS), [format!("POST /projects/{WS}/workspace/start?template=keep")]);
        let calls = core.calls.lock().unwrap().clone();
        let (looked, started) = (calls.iter().position(|c| *c == format!("GET /projects/{WS}")), calls.iter().position(|c| c.starts_with("POST")));
        assert!(looked.is_some() && looked < started, "a fresh look first: {calls:?}");
        let w = public_of(&app, WS, t);
        assert_eq!((w["on"].as_bool(), w["state"].as_str(), w["since"].as_i64(), w["records"].as_u64(), w["today"].as_u64(), w["per_day"].as_u64()), (Some(true), Some("waking"), Some(t), Some(1), Some(1), Some(12)));
        assert_eq!(app.hub.snapshot()["projects"][0]["wake"]["state"], "waking", "the project in the hub's snapshot");
        assert!(frames(&mut rx).iter().any(|f| f["workspace"] == WS && f["wake"]["state"] == "waking"));
        assert!(base_wanted(&app), "the hub takes a base snapshot at its next beat: the apps see it start");
        assert!(!base_wanted(&app));
        // it comes up: looked at every 5 s, and not started again
        pass(&app, t + 2_000).await;
        assert_eq!(core.looks(WS), 1);
        pass(&app, t + 5_000).await;
        assert_eq!((core.looks(WS), core.starts(WS).len()), (2, 1));
        assert_eq!(state(&app, n), ("waiting".into(), Some("waking".into()), 0));
        assert!(!base_wanted(&app), "coming up asks no base snapshot: the one after the start showed it");
        // it runs: the wake is over, and the hub takes a base snapshot — the record waits for the hub to see it
        core.set(WS, "running");
        pass(&app, t + 10_000).await;
        let w = public_of(&app, WS, t + 10_000);
        assert_eq!((w["state"].as_str(), w["last"]["how"].as_str()), (Some("idle"), Some("ready")));
        assert!(base_wanted(&app));
        assert!(frames(&mut rx).iter().any(|f| f["wake"]["last"]["how"] == "ready"));
        // a base snapshot begun before that look, which still says stopped: older news — no stop of the owner's
        on_snapshot(&app, &[json!({ "name": WS, "status": "stopped" })], t + 9_000, t + 9_000);
        assert_eq!((of(&app, WS).unwrap().status.as_deref(), public_of(&app, WS, t + 10_000)["stopped_at"].as_i64()), (Some("running"), Some(t0 - 60_000)));
        pass(&app, t + 12_000).await;
        assert_eq!(core.starts(WS).len(), 1, "up: no start");
        snap(&app, &[(WS, "running")], t + 13_000);
        botinbox::pass(&app, t + 14_000).await;
        assert_eq!(rec(&app, n).state, "queued");
        assert_eq!(core.delivered.lock().unwrap().iter().map(|(w, b)| (w.clone(), b["n"].as_i64())).collect::<Vec<_>>(), [(WS.to_string(), Some(n))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record of the wakes that does not read is not written over — the owner's switches are in it, and the first look of the hub would put
    /// an empty one in its place: the state lives in memory meanwhile, and the record is taken up again as soon as it reads.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreadable_record_of_the_wakes_is_not_written_over() {
        let (app, _core, dir) = rig().await;
        let t = now_ms();
        snap(&app, &[(WS, "stopped"), (WS2, "running")], t - 60_000);
        switch(&app, WS2, json!(false)).await.unwrap();
        let good = app.store.kv_text(KEY).unwrap();
        assert!(good.contains("\"off\":true"), "{good}");
        for text in ["{\"orbit-api\": {\"off\"", "[1]"] {
            app.store.put_text(KEY, text);
            restart(&app);
            snap(&app, &[(WS, "running"), (WS2, "running")], now_ms());
            snap(&app, &[(WS, "stopped"), (WS2, "running")], now_ms() + 1_000);
            assert_eq!(app.store.kv_text(KEY).as_deref(), Some(text));
            assert!(of(&app, WS).unwrap().stopped_at.is_some(), "the state goes on in memory");
        }
        app.store.put_text(KEY, &good);
        assert!(of(&app, WS2).unwrap().off, "taken up again without a restart");
        snap(&app, &[(WS, "running"), (WS2, "running")], now_ms() + 2_000);
        let kept: HashMap<String, Ws> = serde_json::from_str(&app.store.kv_text(KEY).unwrap()).unwrap();
        assert!(kept[WS2].off && kept[WS].status.as_deref() == Some("running"), "and written from then on: {kept:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The switch "wake on a message" of a workspace, the service's: on by default; off — the record waits as before,
    /// saying why, and nothing starts; on again — what waits, recorded after the owner's stop, wakes it. Kept across a
    /// restart. The routes read and move it; a body without a true or false `on`, a workspace the core does not know or a
    /// name that is none — refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_switch_off_keeps_a_stopped_workspace_stopped() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        assert_eq!(read(&app, WS).await.unwrap()["wake"]["on"], true);
        let v = switch(&app, WS, json!(false)).await.unwrap();
        assert_eq!((v["workspace"].as_str(), v["wake"]["on"].as_bool()), (Some(WS), Some(false)));
        assert_eq!(app.hub.snapshot()["projects"][0]["wake"]["on"], false);
        assert_eq!(switch(&app, WS, json!("off")).await.unwrap_err().0, StatusCode::BAD_REQUEST);
        for ws in ["nope", "../etc", "Orbit"] { assert_eq!(read(&app, ws).await.unwrap_err().0, StatusCode::NOT_FOUND, "{ws}"); assert_eq!(switch(&app, ws, json!(true)).await.unwrap_err().0, StatusCode::NOT_FOUND, "{ws}"); }
        let n = put(&app, BOT, CHAT, "message", t);
        assert_eq!((state(&app, n).1.as_deref(), words_of(&app, n).as_str()), (Some("wake_off"), "“Wake on a message” is off for the workspace orbit-api — the record goes once it is started"));
        pass(&app, t + 1_000).await;
        assert!(core.starts(WS).is_empty());
        // kept across a restart
        restart(&app);
        assert_eq!(read(&app, WS).await.unwrap()["wake"]["on"], false);
        pass(&app, t + 2_000).await;
        assert!(core.starts(WS).is_empty());
        // on again: the record wakes it
        switch(&app, WS, json!(true)).await.unwrap();
        pass(&app, t + 3_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        assert_eq!(state(&app, n).1.as_deref(), Some("waking"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's will: what was recorded before the last stop the service saw — the owner's: the service stops no bot's
    /// workspace — does not wake the workspace and says so; what is recorded after does, and only it is what the wake is for
    /// (the earlier ones go along). A workspace seen for the first time stopped counts as stopped then. Once the workspace
    /// runs and the first record of a conversation does not go, the one behind it says so (`behind`) over the word of the
    /// wake.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_waited_before_the_owners_stop_wakes_nothing() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], t);
        let a = put(&app, BOT, CHAT, "message", t + 1_000);
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 2_000);
        assert_eq!(public_of(&app, WS, t + 2_000)["stopped_at"].as_i64(), Some(t + 2_000));
        pass(&app, t + 3_000).await;
        assert!(core.starts(WS).is_empty(), "recorded before the owner's stop");
        // (made after the last look that found it running: whether before the stop itself, nothing says — the words claim no order)
        assert_eq!((state(&app, a).1.as_deref(), words_of(&app, a).as_str()), (Some("stopped"), "recorded before the service saw the workspace orbit-api stopped — the host does not wake it for this record: it goes once the workspace is started"));
        let b = put(&app, BOT, CHAT, "message", t + 4_000);
        assert_eq!(state(&app, b).1.as_deref(), Some("waking"));
        pass(&app, t + 5_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        assert_eq!(going(&app, WS).unwrap().records, [b], "the wake is for what came after the stop");
        assert_eq!(state(&app, a).1.as_deref(), Some("waking"), "it goes along");
        // (a pass without a look: the wake's records are looked at — a does not join it)
        pass(&app, t + 7_000).await;
        assert_eq!(going(&app, WS).unwrap().records, [b], "and does not join");
        // the wake does not go: a try of b, not of a
        pass(&app, t + 5_000 + WAKE_WAIT).await;
        assert_eq!((state(&app, a).2, state(&app, b).2), (0, 1));
        // seen for the first time stopped: stopped then
        let c = put(&app, FAR, CHAT3, "message", t + 6_000);
        assert_eq!(state(&app, c).1.as_deref(), Some("stopped"), "not seen yet: as 4B has it");
        core.set(WS2, "stopped");
        snap(&app, &[(WS, "starting"), (WS2, "stopped")], t + 7_000);
        pass(&app, t + 8_000).await;
        assert!(core.starts(WS2).is_empty(), "recorded before the first look");
        let d = put(&app, FAR, CHAT3, "message", t + 9_000);
        assert_eq!(state(&app, d).1.as_deref(), Some("waking"));
        pass(&app, t + 10_000).await;
        assert_eq!(core.starts(WS2).len(), 1);
        // it runs, its adapter does not answer yet: the first is starting, the one behind it says so
        core.down.store(true, Ordering::Relaxed);
        core.set(WS2, "running");
        snap(&app, &[(WS, "starting"), (WS2, "running")], t + 11_000);
        botinbox::pass(&app, t + 12_000).await;
        assert_eq!((state(&app, c).1.as_deref(), state(&app, d).1.as_deref()), (Some("starting"), Some("behind")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One start at a time per workspace: records of two bots of one workspace, two passes at once — one start, for both;
    /// the passes while it comes up start nothing more. A workspace the snapshot says is coming up — the owner started it —
    /// is not started by the host: what is recorded waits for it (`waking`), and goes once it runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_start_at_a_time_and_none_while_it_comes_up() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let a = put(&app, BOT, CHAT, "message", t);
        let b = put(&app, OTHER, CHAT2, "message", t);
        tokio::join!(pass(&app, t + 1_000), pass(&app, t + 1_000));
        assert_eq!(core.starts(WS).len(), 1);
        let mut records = going(&app, WS).unwrap().records;
        records.sort();
        assert_eq!(records, [a, b]);
        pass(&app, t + 2_000).await;
        pass(&app, t + 6_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        // it runs; the owner stops it, then starts it himself: what comes meanwhile waits for his start
        core.set(WS, "running");
        pass(&app, t + 11_000).await;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 20_000);
        core.set(WS, "starting");
        snap(&app, &[(WS, "starting")], t + 25_000);
        let c = put(&app, BOT, CHAT, "message", t + 26_000);
        assert_eq!(state(&app, c).1.as_deref(), Some("waking"));
        pass(&app, t + 27_000).await;
        pass(&app, t + 60_000).await;
        assert_eq!(core.starts(WS).len(), 1, "the snapshot says it comes up: no start of the host's");
        assert_eq!(public_of(&app, WS, t + 60_000)["state"], "idle");
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], t + 61_000);
        botinbox::pass(&app, t + 62_000).await;
        assert_eq!([state(&app, a).0, state(&app, b).0, state(&app, c).0], ["queued", "queued", "queued"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// At most twelve wakes of a workspace in 24 h: the thirteenth waits — the record says so, at once and at the pass
    /// (`wake_day`), and so does the workspace (`held`, `day`, until the first leaves the day); a day after the first, one
    /// more.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn twelve_wakes_a_day_and_no_more() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        for k in 0..12 {
            let at = t + k * 60_000;
            let n = put(&app, BOT, CHAT, "message", at);
            pass(&app, at + 1_000).await;
            assert_eq!(core.starts(WS).len(), k as usize + 1);
            assert!(base_wanted(&app));
            core.set(WS, "running");
            snap(&app, &[(WS, "running")], at + 2_000);
            assert!(!base_wanted(&app), "the hub's own snapshot saw it run: no other");
            assert_eq!(public_of(&app, WS, at + 2_000)["last"]["how"], "ready");
            app.store.inbox_exec("UPDATE bot_inbox SET state = 'delivered' WHERE n = ?1", &[&n]).unwrap();
            core.set(WS, "stopped");
            snap(&app, &[(WS, "stopped")], at + 3_000);
        }
        let first = of(&app, WS).unwrap().wakes[0];
        let at = t + 12 * 60_000;
        let n = put(&app, BOT, CHAT, "message", at);
        assert_eq!(state(&app, n).1.as_deref(), Some("wake_day"), "the answer says so already");
        pass(&app, at + 1_000).await;
        assert_eq!(core.starts(WS).len(), 12);
        assert_eq!((state(&app, n), words_of(&app, n)), (("waiting".into(), Some("wake_day".into()), 0), "the workspace orbit-api was woken 12 times in a day already — the next waking comes when a day has passed since the first of them".into()));
        let w = public_of(&app, WS, at + 1_000);
        assert_eq!((w["state"].as_str(), w["held"].as_str(), w["until"].as_i64(), w["today"].as_u64()), (Some("held"), Some("day"), Some(first + DAY_MS), Some(12)));
        pass(&app, first + DAY_MS - 1).await;
        assert_eq!(core.starts(WS).len(), 12);
        pass(&app, first + DAY_MS).await;
        assert_eq!(core.starts(WS).len(), 13, "a day after the first: one more");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Not while the host's memory is short: a running workspace the core's watch finds `stalled` below its own limit, and
    /// less than 10 % of the host's memory free, hold the wake — the record says so (`wake_memory`, with its name), so does
    /// the workspace (`held`, `memory`), and a record made meanwhile at once; the memory is read at most every 5 s. `tight`
    /// holds nothing, nor does a workspace stalled at its own limit (its stall is its own) — the wake goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn not_while_the_hosts_memory_is_short() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.host_free(0.05);
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        *core.pressure.lock().unwrap() = json!({ "ws-calm": { "state": "tight", "action": "kill", "last_at": null }, "ws-busy": { "state": "stalled", "action": "kill", "last_at": null } });
        let n = put(&app, BOT, CHAT, "message", t);
        pass(&app, t + 1_000).await;
        assert!(core.starts(WS).is_empty());
        assert_eq!((state(&app, n).1.as_deref(), words_of(&app, n).as_str()), (Some("wake_memory"), "the server is short of memory (the workspace ws-busy is stalling) — the waking of orbit-api has to wait"));
        assert_eq!((public_of(&app, WS, t + 1_000)["state"].as_str(), public_of(&app, WS, t + 1_000)["held"].as_str()), (Some("held"), Some("memory")));
        let m = put(&app, OTHER, CHAT2, "message", t + 2_000);
        assert_eq!(state(&app, m).1.as_deref(), Some("wake_memory"), "a record made meanwhile says so at once");
        *core.pressure.lock().unwrap() = json!({ "ws-calm": { "state": "tight", "action": "kill", "last_at": null }, "ws-own": { "state": "stalled", "action": "kill", "last_at": null } });
        app.hub.set_projects(vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] }), json!({ "name": "ws-own", "status": "running", "sessions": [], "ptys": [], "memory": { "used": 3_900_000_000u64, "limit": 4_000_000_000u64, "state": "stalled" } })]);
        pass(&app, t + 3_000).await;
        assert!(core.starts(WS).is_empty(), "read at most every 5 s");
        pass(&app, t + 6_000).await;
        assert_eq!(core.starts(WS).len(), 1, "tight holds nothing, nor a stall at its own limit");
        assert_eq!((state(&app, n).1.as_deref(), state(&app, m).1.as_deref(), public_of(&app, WS, t + 6_000)["state"].as_str()), (Some("waking"), Some("waking"), Some("waking")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A wake that does not go is a try of the records it was for: the core refuses the start; the workspace does not run 3
    /// minutes after it; its build fails — each a try after the pauses of the inbox, and the fifth "not delivered" `start`
    /// with the words of why. A build that failed is no stop of the owner's: the next wake goes. The day counts only the
    /// starts the core took.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wake_that_does_not_go_is_a_try() {
        let (app, core, dir) = rig().await;
        // (a pass waits for the work of its workspaces until it is done: under load the requests to the core before a start may take
        // longer than `PASS_WAIT`, and the record looked at as soon as the pass is back would be the one of before)
        *lock(&app.bots.wake.wait) = Some(Duration::from_secs(60));
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let n = put(&app, BOT, CHAT, "message", t);
        // refused
        core.refuse();
        pass(&app, t + 1_000).await;
        let e = rec(&app, n);
        assert_eq!((core.starts(WS).len(), e.state.as_str(), e.why.as_deref(), e.tries, e.next_at), (1, "waiting", Some("retry"), 1, t + 6_000));
        assert!(e.error.as_deref().is_some_and(|w| w.starts_with("the workspace orbit-api did not start: the core did not start it: core 500") && w.contains("provisioner busy")), "{:?}", e.error);
        let w = public_of(&app, WS, t + 1_000);
        assert_eq!((w["last"]["how"].as_str(), w["today"].as_u64(), w["state"].as_str()), (Some("failed"), Some(0), Some("idle")));
        pass(&app, t + 3_000).await;
        assert_eq!(core.starts(WS).len(), 1, "not before its time");
        // not running 3 minutes after
        pass(&app, t + 6_000).await;
        assert_eq!(core.starts(WS).len(), 2);
        pass(&app, t + 6_000 + WAKE_WAIT - 1).await;
        assert_eq!(state(&app, n).2, 1);
        pass(&app, t + 6_000 + WAKE_WAIT).await;
        let e = rec(&app, n);
        assert_eq!((e.why.as_deref(), e.tries, e.next_at, e.error.as_deref()), (Some("retry"), 2, t + 36_000 + WAKE_WAIT, Some("the workspace orbit-api did not start: it did not come up within 3 min (Coder: “starting”)")));
        // Coder's build failed later: no stop of the owner's — the next wake goes, and its build fails
        core.set(WS, "failed");
        snap(&app, &[(WS, "failed")], t + 7_000 + WAKE_WAIT);
        let l = t + 36_000 + WAKE_WAIT;
        pass(&app, l).await;
        assert_eq!(core.starts(WS).len(), 3);
        core.set(WS, "failed");
        pass(&app, l + 5_000).await;
        let e = rec(&app, n);
        assert_eq!((e.tries, e.next_at, e.error.as_deref()), (3, l + 125_000, Some("the workspace orbit-api did not start: Coder's build ended in the state “failed”")));
        // refused twice more: "not delivered"
        core.refuse();
        pass(&app, l + 125_000).await;
        assert_eq!(state(&app, n), ("waiting".into(), Some("retry".into()), 4));
        core.refuse();
        pass(&app, l + 725_000).await;
        let e = rec(&app, n);
        assert_eq!((core.starts(WS).len(), e.state.as_str(), e.why.as_deref(), e.tries), (5, "failed", Some("start"), 5));
        assert!(e.error.as_deref().is_some_and(|w| w.starts_with("the workspace orbit-api did not start")), "{:?}", e.error);
        assert_eq!(public_of(&app, WS, l + 725_000)["today"].as_u64(), Some(2), "only what the core took");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner stops the workspace while the host wakes it: no try — his stop is seen, and the records of that wake wake
    /// it no more; a snapshot begun before the core took the start is older news and ends nothing. Stopped after it ran
    /// and before the record went — the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_stop_in_the_middle_of_a_wake_is_his_will() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let n = put(&app, BOT, CHAT, "message", t);
        // (the core's answer to the start says nothing of the workspace: what is known of it is the look before)
        core.starts.lock().unwrap().push_back((200, json!({ "name": WS, "kind": "workspace" })));
        pass(&app, t + 1_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        core.set(WS, "starting");
        // a snapshot begun before the core took the start: no news of the wake
        on_snapshot(&app, &[json!({ "name": WS, "status": "stopped" })], t + 500, t + 500);
        assert!(going(&app, WS).is_some());
        // the owner stops it (the words of its records follow at the next pass — at once: the end wakes it)
        core.set(WS, "stopping");
        pass(&app, t + 6_000).await;
        assert!(going(&app, WS).is_none());
        let w = public_of(&app, WS, t + 6_000);
        assert_eq!((w["last"]["how"].as_str(), w["stopped_at"].as_i64()), (Some("owner"), Some(t + 6_000)));
        pass(&app, t + 6_100).await;
        assert_eq!(state(&app, n), ("waiting".into(), Some("stopped".into()), 0));
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 30_000);
        pass(&app, t + 60_000).await;
        assert_eq!((core.starts(WS).len(), state(&app, n).2), (1, 0));
        // a record after it wakes it; it runs, and the owner stops it before the record went
        let m = put(&app, BOT, CHAT2, "message", t + 61_000);
        pass(&app, t + 62_000).await;
        assert_eq!(core.starts(WS).len(), 2);
        core.set(WS, "running");
        pass(&app, t + 67_000).await;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 70_000);
        pass(&app, t + 71_000).await;
        assert_eq!(core.starts(WS).len(), 2);
        assert_eq!((state(&app, m), state(&app, n).2), (("waiting".into(), Some("stopped".into()), 0), 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A restart of the service in the middle of a wake: what it kept knows the wake — no second start, the workspace is
    /// looked at, the wake ends when it runs. One whose start the core may not have taken — the restart came in the middle of
    /// the call —: its looks that find the workspace stopped tell nothing, and at its time it is a try.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_in_the_middle_of_a_wake_keeps_it() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        put(&app, BOT, CHAT, "message", t);
        pass(&app, t + 1_000).await;
        restart(&app);
        pass(&app, t + 2_000).await;
        assert_eq!((core.starts(WS).len(), core.looks(WS)), (1, 2));
        core.set(WS, "running");
        pass(&app, t + 7_000).await;
        assert_eq!(public_of(&app, WS, t + 7_000)["last"]["how"], "ready");
        // the restart in the middle of the start: kept before the core was asked
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 10_000);
        let m = put(&app, BOT, CHAT, "message", t + 11_000);
        with(&app, |all| all.get_mut(WS).unwrap().going = Some(Going { at: t + 12_000, took: None, records: vec![m], silent: false }));
        restart(&app);
        pass(&app, t + 13_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        assert!(going(&app, WS).is_some(), "a look that finds it stopped tells nothing of a start the core may not have taken");
        assert_eq!(state(&app, m).2, 0);
        pass(&app, t + 12_000 + WAKE_WAIT).await;
        assert_eq!(state(&app, m), ("waiting".into(), Some("retry".into()), 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot on pause: its scheduled message does not wake the workspace (`wake_paused`); the owner's message to it does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_scheduled_message_of_a_bot_on_pause_wakes_nothing() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["paused"] = json!(true);
        app.store.put_kv("bots", &all).unwrap();
        let s = put(&app, BOT, CHAT, "scheduled", t);
        assert_eq!((state(&app, s).1.as_deref(), words_of(&app, s).as_str()), (Some("wake_paused"), "the bot is paused — its scheduled message does not wake the workspace orbit-api: it goes once the workspace is started"));
        pass(&app, t + 1_000).await;
        assert!(core.starts(WS).is_empty());
        let m = put(&app, BOT, CHAT, "message", t + 2_000);
        assert_eq!(state(&app, m).1.as_deref(), Some("waking"));
        pass(&app, t + 3_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        assert_eq!(going(&app, WS).unwrap().records, [m]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One workspace does not hold up the wake of another: a start the core takes its time over holds neither the pass nor the
    /// start of another workspace, and the passes after leave it be until it is over.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_slow_start_holds_no_other() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        core.set(WS2, "stopped");
        snap(&app, &[(WS, "stopped"), (WS2, "stopped")], t - 60_000);
        *lock(&app.bots.wake.wait) = Some(Duration::from_millis(300));
        core.slow.lock().unwrap().insert(WS.into(), 2_000);
        put(&app, BOT, CHAT, "message", t);
        put(&app, FAR, CHAT3, "message", t);
        let t0 = std::time::Instant::now();
        pass(&app, t + 1_000).await;
        assert!(t0.elapsed() < Duration::from_millis(1_500), "the pass waited for the slow one: {:?}", t0.elapsed());
        assert_eq!((core.starts(WS).len(), core.starts(WS2).len()), (1, 1));
        assert!(going(&app, WS2).and_then(|g| g.took).is_some(), "the other went");
        pass(&app, t + 2_000).await;
        assert_eq!(core.starts(WS).len(), 1, "a pass leaves the workspace whose work is under way be");
        for _ in 0..400 { if going(&app, WS).and_then(|g| g.took).is_some() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert!(going(&app, WS).and_then(|g| g.took).is_some(), "its start went on");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner started the workspace himself a moment ago (Desktop → the core: the build is under way; the hub's base
    /// snapshot, every 30 s, has not seen it yet) and writes to a bot: a fresh look right before the start sees it coming up
    /// — no second start, no try, no words of a failure; the record waits for it (`waking`) and goes once the hub sees it
    /// run. A core of before that answers a start with Coder's 409 "already active" (a build the look did not see yet): no
    /// try either — the next pass looks, and starts nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_workspace_coming_up_is_not_started_again() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        // the owner presses "Start": the core says `starting`, the hub has not looked yet
        core.set(WS, "starting");
        let n = put(&app, BOT, CHAT, "message", t);
        assert_eq!(state(&app, n).1.as_deref(), Some("waking"));
        pass(&app, t + 1_000).await;
        assert_eq!((core.looks(WS), core.starts(WS).len()), (1, 0), "a fresh look, and no start");
        let e = rec(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("waiting", Some("waking"), 0, Some("the workspace orbit-api is starting — the record goes once it is ready")));
        let w = public_of(&app, WS, t + 1_000);
        assert_eq!((w["state"].as_str(), w.get("last")), (Some("idle"), None), "no wake of the host's: {w}");
        // the next pass: it comes up — nothing is asked of the core
        pass(&app, t + 6_000).await;
        assert_eq!((core.looks(WS), core.starts(WS).len()), (1, 0));
        // it runs, and the hub sees it: the record goes at once — no pause of a try to wait for
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], t + 20_000);
        botinbox::pass(&app, t + 21_000).await;
        assert_eq!(rec(&app, n).state, "queued");
        // the owner stops it; a record after that; a core of before answers the start with Coder's 409 — a build the look did
        // not see yet
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 30_000);
        let m = put(&app, BOT, CHAT, "message", t + 31_000);
        core.starts.lock().unwrap().push_back((500, json!({ "error": "coder POST /api/v2/workspaces/0b0b0b0b-0000-4000-8000-00000000000a/builds: HTTP 409 Conflict: {\"message\":\"A workspace build is already active.\"}" })));
        pass(&app, t + 32_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        let e = rec(&app, m);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries), ("waiting", Some("waking"), 0), "{:?}", e.error);
        let w = public_of(&app, WS, t + 32_000);
        assert_eq!((w["state"].as_str(), w.get("last")), (Some("idle"), None), "no failure: {w}");
        // the next pass looks: the build is there — no start
        core.set(WS, "starting");
        pass(&app, t + 37_000).await;
        assert_eq!((core.starts(WS).len(), state(&app, m)), (1, ("waiting".into(), Some("waking".into()), 0)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One running workspace that stalls below its own memory limit — a container of its own with a smaller limit inside it
    /// (`docker -m`), or on purpose — while the host has memory holds no wake of another: the core's watch calls the host
    /// short only when less than 10 % of its memory is free as well (pressure.rs `HOST_LOW_SHARE`), and so do the wakes. A
    /// monitor that does not answer holds nothing either (the host short — `not_while_the_hosts_memory_is_short`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_workspace_stalling_while_the_host_has_memory_holds_no_wake() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        core.set(WS2, "stopped");
        *core.pressure.lock().unwrap() = json!({ "ws-docker": { "state": "stalled", "action": "kill", "last_at": null } });
        let list = [json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] }), json!({ "name": WS2, "status": "stopped", "sessions": [], "ptys": [] }), json!({ "name": "ws-docker", "status": "running", "sessions": [], "ptys": [], "memory": { "used": 1_000_000_000u64, "limit": 8_000_000_000u64, "state": "stalled" } })];
        app.hub.set_projects(list.to_vec());
        on_snapshot(&app, &list, t - 60_000, t - 60_000);
        // the host has three quarters of its memory free: the stall is ws-docker's own
        let n = put(&app, BOT, CHAT, "message", t);
        assert_eq!(state(&app, n).1.as_deref(), Some("waking"));
        pass(&app, t + 1_000).await;
        assert_eq!((core.starts(WS).len(), state(&app, n).1.as_deref()), (1, Some("waking")), "the wake goes");
        // a monitor that does not answer: nothing holds
        *core.monitor.lock().unwrap() = None;
        let m = put(&app, FAR, CHAT3, "message", t + 6_000);
        pass(&app, t + 7_000).await;
        assert_eq!((core.starts(WS2).len(), state(&app, m).1.as_deref()), (1, Some("waking")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A scheduled message falls due for a bot of a stopped workspace while the core's daily spending limit stops the turns:
    /// the owner's own message is 402 at the door; the scheduled one is recorded (it is not lost) and wakes nothing — it
    /// waits, saying why (`wake_budget`, in the core's words), and so does the workspace (`held`: `budget`); no try is spent.
    /// The limit lets go — the next pass wakes it, and the record goes once it runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_spending_stop_holds_a_wake() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        *core.budgets.lock().unwrap() = Some(json!([{ "scope": "total", "blocked": true, "spent": 21.0, "per_day": 20.0 }]));
        // the owner's own message is refused at the door …
        let refused = botinbox::send(State(app.clone()), Path(BOT.to_string()), Json(json!({ "chat": CHAT, "content": "x", "request_id": "r-1" }))).await.err().map(|e| e.0);
        assert_eq!(refused, Some(StatusCode::PAYMENT_REQUIRED));
        // … the scheduled one is recorded, and wakes nothing
        let m = crate::scheduled::Scheduled { id: "sm_000000000001".into(), project: WS.into(), session: CHAT.into(), content: "the report for the day".into(), at: 0, status: "pending".into(), created_at: 0, sent_at: None, note: None, error: None, inbox: None };
        let n = botinbox::scheduled(&app, &m).unwrap().unwrap();
        let at = now_ms().max(t) + 1_000;
        pass(&app, at).await;
        assert!(core.starts(WS).is_empty(), "nothing is woken under the stop");
        let e = rec(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("waiting", Some("wake_budget"), 0, Some("the daily spending limit (in total) is used up: $21.00 of $20.00 in 24 h — the waking of orbit-api has to wait")));
        let w = public_of(&app, WS, at);
        assert_eq!((w["state"].as_str(), w["held"].as_str()), (Some("held"), Some("budget")));
        // the limit lets go: the next pass wakes it, and the record goes once it runs
        *core.budgets.lock().unwrap() = None;
        pass(&app, at + 5_000).await;
        assert_eq!(core.starts(WS), [format!("POST /projects/{WS}/workspace/start?template=keep")]);
        assert_eq!((state(&app, n).1.as_deref(), public_of(&app, WS, at + 5_000)["state"].as_str()), (Some("waking"), Some("waking")));
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], at + 10_000);
        botinbox::pass(&app, at + 11_000).await;
        assert_eq!(rec(&app, n).state, "queued");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A wake whose build failed leaves the workspace `failed`; the owner stops it then (Coder's own page: the Desktop offers no
    /// "Stop" for a failed one), and the base snapshot does not catch `stopping`: `failed` → `stopped` is a stop all the same —
    /// the service orders none —, and the record made before it does not wake the workspace again at its next try: it says so
    /// and waits for the owner's start. A record made after the stop wakes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_stop_of_a_failed_workspace_is_seen() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let n = put(&app, BOT, CHAT, "message", t);
        pass(&app, t + 1_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        core.set(WS, "failed");
        pass(&app, t + 6_000).await;
        assert_eq!(state(&app, n), ("waiting".into(), Some("retry".into()), 1));
        let due = rec(&app, n).next_at;
        // the owner stops it — after the record was made
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 8_000);
        assert_eq!(public_of(&app, WS, t + 8_000)["stopped_at"].as_i64(), Some(t + 8_000), "a stop seen");
        pass(&app, due).await;
        assert_eq!(core.starts(WS).len(), 1, "the record made before the owner's stop wakes nothing");
        assert_eq!(state(&app, n), ("waiting".into(), Some("stopped".into()), 1));
        // a record after the stop wakes it
        let m = put(&app, BOT, CHAT, "message", t + 20_000);
        pass(&app, t + 21_000).await;
        assert_eq!((core.starts(WS).len(), going(&app, WS).map(|g| g.records)), (2, Some(vec![m])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stop build longer than the hub's beat is seen `stopping` twice: the stop is its first sighting — a second sight
    /// of `stopping`, and `stopped` after it, do not move it. A record the owner made after he pressed "Stop" (while it
    /// was stopping), told at once that the host wakes it, wakes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_sight_of_a_stop_does_not_move_it() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], t);
        core.set(WS, "stopping");
        snap(&app, &[(WS, "stopping")], t + 30_000);
        assert_eq!(public_of(&app, WS, t + 30_000)["stopped_at"].as_i64(), Some(t + 30_000));
        let n = put(&app, BOT, CHAT, "message", t + 40_000);
        assert_eq!(state(&app, n).1.as_deref(), Some("waking"), "made after the stop: the answer says the host wakes it");
        snap(&app, &[(WS, "stopping")], t + 60_000);
        assert_eq!(public_of(&app, WS, t + 60_000)["stopped_at"].as_i64(), Some(t + 30_000), "a second sight moves nothing");
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 90_000);
        assert_eq!(public_of(&app, WS, t + 90_000)["stopped_at"].as_i64(), Some(t + 30_000), "nor does `stopped` after it");
        pass(&app, t + 91_000).await;
        assert_eq!((core.starts(WS).len(), going(&app, WS).map(|g| g.records)), (1, Some(vec![n])), "the owner's word after his stop wakes it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stop is dated by the core's answer to the look that saw it, not by the time the look began: a base snapshot's
    /// `collect` asks the core about every project first — seconds —, and a record made meanwhile, before the owner's
    /// stop (its delivery did not go: the adapter does not answer yet), is one made before the stop: it wakes nothing.
    /// The looks are still ordered by their start.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_is_dated_by_the_answer_of_the_look_that_saw_it() {
        let (app, core, dir) = rig().await;
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], now_ms() - 60_000);
        // a base snapshot begins …
        let began = now_ms();
        tokio::time::sleep(Duration::from_millis(5)).await;
        // … the owner writes; the adapter does not answer yet: the record waits
        core.down.store(true, Ordering::Relaxed);
        let v = send(&app, BOT, CHAT, "that is all for today", "r-1").await;
        let n = v["n"].as_i64().unwrap();
        assert_eq!((v["state"].as_str(), v["why"].as_str()), (Some("waiting"), Some("starting")));
        // … then he stops it, and the snapshot (begun before the record) answers that it is stopping
        tokio::time::sleep(Duration::from_millis(5)).await;
        core.set(WS, "stopping");
        let seen = [json!({ "name": WS, "status": "stopping", "sessions": [], "ptys": [] })];
        app.hub.set_projects(seen.to_vec());
        let answered = now_ms();
        on_snapshot(&app, &seen, began, answered);
        assert!(rec(&app, n).created_at < answered);
        assert_eq!(public_of(&app, WS, answered)["stopped_at"].as_i64(), Some(answered), "the time of the core's answer");
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], began + 30_000);
        pass(&app, rec(&app, n).next_at.max(began + 31_000)).await;
        assert!(core.starts(WS).is_empty(), "the record made before the owner's stop wakes nothing");
        // (made after the look before that one began: the words claim no order)
        assert_eq!((state(&app, n).1.as_deref(), words_of(&app, n).as_str()), (Some("stopped"), "recorded before the service saw the workspace orbit-api stopped — the host does not wake it for this record: it goes once the workspace is started"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub's loop takes a base snapshot's projects as `collect` made them — their `wake` read before it asked the core —,
    /// and then hears `on_snapshot`: the `wake` of each project in the snapshot the apps get is the one of now — a wake begun
    /// while the snapshot was being made is `waking` there, not `idle` until its next change.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_snapshot_says_the_wake_of_now() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        // a base snapshot begins: `collect` reads the project's wake now
        let collected = vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [], "wake": public_of(&app, WS, t) })];
        // meanwhile a record wakes it
        put(&app, BOT, CHAT, "message", t + 100);
        pass(&app, t + 200).await;
        assert_eq!(app.hub.snapshot()["projects"][0]["wake"]["state"], "waking");
        // the hub's loop: the merged list, then on_snapshot, then the snapshot to the apps
        app.hub.set_projects(collected.clone());
        on_snapshot(&app, &collected, t, t + 300);
        assert!(going(&app, WS).is_some());
        assert_eq!(app.hub.snapshot()["projects"][0]["wake"]["state"], "waking", "the snapshot the apps get says the wake of now");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The end of a wake's time is decided by a fresh look: the service back after a restart longer than the wake's 3 minutes,
    /// its first pass before any base snapshot — a look: the workspace runs, the wake is `ready`, no try. A workspace Coder
    /// brings up later than that: a try at the end of its time (`last`: `failed`); once a base snapshot sees it running,
    /// `last` says it came up — `ready`, `late` —, and the record goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_end_of_a_wakes_time_is_decided_by_a_look() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let n = put(&app, BOT, CHAT, "message", t);
        pass(&app, t + 1_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        // the service stops; the workspace comes up meanwhile; the service is back 4 minutes later, its hub's list empty yet
        core.set(WS, "running");
        restart(&app);
        app.hub.set_projects(vec![]);
        let looks = core.looks(WS);
        let back = t + 1_000 + WAKE_WAIT + 60_000;
        pass(&app, back).await;
        assert_eq!(core.looks(WS), looks + 1, "a look before the verdict");
        assert_eq!(state(&app, n), ("waiting".into(), Some("waking".into()), 0), "no try");
        let w = public_of(&app, WS, back);
        assert_eq!((w["state"].as_str(), w["last"]["how"].as_str(), w["last"].get("late")), (Some("idle"), Some("ready"), None));
        // the owner stops it; a record; a wake that Coder brings up in more than 3 minutes
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], back + 10_000);
        let m = put(&app, BOT, CHAT, "message", back + 11_000);
        pass(&app, back + 12_000).await;
        assert_eq!(core.starts(WS).len(), 2);
        let out = back + 12_000 + WAKE_WAIT;
        pass(&app, out).await;
        let e = rec(&app, m);
        assert_eq!((e.why.as_deref(), e.tries, e.error.as_deref()), (Some("retry"), 1, Some("the workspace orbit-api did not start: it did not come up within 3 min (Coder: “starting”)")));
        let w = public_of(&app, WS, out);
        assert_eq!((w["last"]["how"].as_str(), w["last"].get("late")), (Some("failed"), None));
        // it comes up in the fourth minute: the base snapshot sees it run — `last` says so, and the record goes
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], out + 30_000);
        let w = public_of(&app, WS, out + 30_000);
        assert_eq!((w["last"]["how"].as_str(), w["last"]["late"].as_bool(), w["last"]["at"].as_i64(), w["last"].get("error")), (Some("ready"), Some(true), Some(out + 30_000), None), "{w}");
        assert!(w["last"].get("out_of_time").is_none(), "what the service keeps for itself is not shown: {w}");
        botinbox::pass(&app, e.next_at.max(out + 31_000)).await;
        assert_eq!(rec(&app, m).state, "queued");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The words of a record made before the last stop seen say only what the service knows: one made while the workspace had
    /// long been stopped, before the service's first look at it (a record of an older service at the update, one of the first
    /// seconds after the service's start); one made between the last look that found it running and the look that saw the
    /// stop; one before a stop the service restarted in front of — all told the service had not seen it stopped yet. One made
    /// before the last look that still found it running — that the workspace was stopped after it. None of them wakes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_words_of_a_record_before_a_stop_say_what_is_known() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        let unseen = "recorded before the service saw the workspace orbit-api stopped — the host does not wake it for this record: it goes once the workspace is started";
        let after = "the workspace orbit-api was stopped after this record — the host does not wake it for it: the record goes once the workspace is started";
        // long stopped, not seen yet: the record as the inbox has it; the first look is the stop
        core.set(WS, "stopped");
        let n = put(&app, BOT, CHAT, "message", t);
        snap(&app, &[(WS, "stopped")], t + 5_000);
        pass(&app, t + 6_000).await;
        assert_eq!((state(&app, n).1.as_deref(), words_of(&app, n).as_str()), (Some("stopped"), unseen));
        app.store.inbox_exec("UPDATE bot_inbox SET state = 'delivered' WHERE n = ?1", &[&n]).unwrap();
        // the owner starts it: a record, a look that finds it running, a record; he stops it, and the next look sees that
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], t + 60_000);
        let a = put(&app, BOT, CHAT, "message", t + 61_000);
        snap(&app, &[(WS, "running")], t + 90_000);
        let b = put(&app, OTHER, CHAT2, "message", t + 95_000);
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 120_000);
        pass(&app, t + 121_000).await;
        assert_eq!((words_of(&app, a).as_str(), words_of(&app, b).as_str()), (after, unseen));
        // a stop the service restarted in front of: the look before it is not known
        for e in [a, b] { app.store.inbox_exec("UPDATE bot_inbox SET state = 'delivered' WHERE n = ?1", &[&e]).unwrap(); }
        core.set(WS, "running");
        snap(&app, &[(WS, "running")], t + 150_000);
        let c = put(&app, BOT, CHAT, "message", t + 151_000);
        snap(&app, &[(WS, "running")], t + 180_000);
        restart(&app);
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 210_000);
        assert_eq!(public_of(&app, WS, t + 210_000)["stopped_at"].as_i64(), Some(t + 210_000), "a stop all the same");
        pass(&app, t + 211_000).await;
        assert_eq!(words_of(&app, c), unseen);
        assert!(core.starts(WS).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A core the service does not reach costs a wake no try: the look before the start finds no core — the wake waits for it
    /// (`wake_core`, `wake.held: "core"`), the records spend nothing but their day, and a record made meanwhile says so at
    /// once; a core that goes away in the middle of the start — the same, and the start is not counted for the day. The core
    /// back — the wake goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreachable_core_holds_the_wake_and_costs_no_try() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        let held = "the core does not answer — the waking of orbit-api has to wait";
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        core.door.shut();
        let n = put(&app, BOT, CHAT, "message", t);
        for k in 1..=4 { pass(&app, t + k * 6_000).await; }
        assert!(core.starts(WS).is_empty());
        let e = rec(&app, n);
        assert_eq!((e.state.as_str(), e.why.as_deref(), e.tries, e.error.as_deref()), ("waiting", Some("wake_core"), 0, Some(held)));
        let w = public_of(&app, WS, t + 24_000);
        assert_eq!((w["state"].as_str(), w["held"].as_str(), w.get("last")), (Some("held"), Some("core"), None));
        let m = put(&app, OTHER, CHAT2, "message", t + 25_000);
        assert_eq!((state(&app, m).1.as_deref(), words_of(&app, m).as_str()), (Some("wake_core"), held), "a record made meanwhile says so at once");
        // the core back; it goes away in the middle of the start: no try, not counted — the wake waits for it
        core.door.open();
        core.starts.lock().unwrap().push_back((0, Value::Null));
        pass(&app, t + 30_000).await;
        assert_eq!(core.starts(WS).len(), 1);
        assert_eq!((state(&app, n), state(&app, m).2), (("waiting".into(), Some("wake_core".into()), 0), 0));
        let w = public_of(&app, WS, t + 30_000);
        assert_eq!((w["state"].as_str(), w["held"].as_str(), w["today"].as_u64(), w.get("last")), (Some("held"), Some("core"), Some(0), None));
        // back again: woken
        core.door.open();
        pass(&app, t + 36_000).await;
        assert_eq!((core.starts(WS).len(), state(&app, n).1.as_deref(), public_of(&app, WS, t + 36_000)["state"].as_str()), (2, Some("waking"), Some("waking")));
        // the core gone at the end of the wake's time: no verdict and no try — the next look that comes decides
        core.door.shut();
        pass(&app, t + 36_000 + WAKE_WAIT).await;
        assert_eq!((state(&app, n).2, going(&app, WS).is_some()), (0, true));
        core.door.open();
        core.set(WS, "running");
        pass(&app, t + 41_000 + WAKE_WAIT).await;
        assert_eq!((state(&app, n).2, public_of(&app, WS, t + 41_000 + WAKE_WAIT)["last"]["how"].as_str()), (0, Some("ready")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A start the core does not answer within its 60 s (here 300 ms) is no failure: the next look decides. It finds the
    /// workspace coming up — the core took the start: counted for the day, the hub takes a base snapshot, the wake goes on and
    /// ends `ready`, no try. It finds it stopped — the start did not take: a try, in words, and nothing counted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_start_the_core_does_not_answer_is_decided_by_the_next_look() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        *lock(&app.bots.wake.start_wait) = Some(Duration::from_millis(300));
        core.slow.lock().unwrap().insert(WS.into(), 1_500);
        // (its answer, when it comes, says nothing of the workspace: what the core does with it is the test's)
        core.starts.lock().unwrap().push_back((200, json!({ "name": WS })));
        let n = put(&app, BOT, CHAT, "message", t);
        pass(&app, t + 1_000).await;
        let g = going(&app, WS).unwrap();
        assert_eq!((g.silent, g.took, state(&app, n).2, public_of(&app, WS, t + 1_000)["today"].as_u64()), (true, None, 0, Some(0)), "no failure");
        assert!(!base_wanted(&app));
        // the core took it: the next pass looks at once — coming up
        core.set(WS, "starting");
        pass(&app, t + 2_000).await;
        let g = going(&app, WS).unwrap();
        assert_eq!((g.silent, g.took, public_of(&app, WS, t + 2_000)["today"].as_u64()), (false, Some(t + 2_000), Some(1)), "counted for the day");
        assert!(base_wanted(&app), "the apps see it start");
        core.set(WS, "running");
        pass(&app, t + 7_000).await;
        assert_eq!((public_of(&app, WS, t + 7_000)["last"]["how"].as_str(), state(&app, n).2), (Some("ready"), 0));
        // the owner stops it; a record; the core does not answer its start, and the next look finds it stopped: a try
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t + 20_000);
        let m = put(&app, BOT, CHAT, "message", t + 21_000);
        core.starts.lock().unwrap().push_back((200, json!({ "name": WS })));
        pass(&app, t + 22_000).await;
        assert!(going(&app, WS).is_some_and(|g| g.silent));
        pass(&app, t + 23_000).await;
        let e = rec(&app, m);
        assert_eq!((e.why.as_deref(), e.tries, e.error.as_deref()), (Some("retry"), 1, Some("the workspace orbit-api did not start: the core did not answer the start within 60 s, and the workspace is not starting (Coder: “stopped”)")));
        assert_eq!(public_of(&app, WS, t + 23_000)["today"].as_u64(), Some(1), "not counted");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `PUT …/wake` without `on` is refused by the route in its own words — 400 "on — true or false" —, not by axum's
    /// extractor of the body (422 in English); so are `on` of another kind and Null. Through the service's own routes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_switch_without_on_is_the_routes_400() {
        let (app, core, dir) = rig().await;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], now_ms() - 60_000);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = crate::routes(app.clone());
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        let c = reqwest::Client::new();
        let url = format!("http://{addr}/agents/api/workspaces/{WS}/wake");
        for body in [json!({}), json!({ "on": "off" }), json!({ "on": null }), json!({ "off": true })] {
            let resp = c.put(&url).json(&body).send().await.unwrap();
            let code = resp.status().as_u16();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            assert_eq!((code, v["error"].as_str()), (400, Some("on must be true or false")), "{body}");
        }
        let resp = c.put(&url).json(&json!({ "on": false })).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(resp.json::<Value>().await.unwrap()["wake"]["on"], false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot on "Stop everything" (the adapter holds the owner's word recorded before the stop until the pause is lifted): a
    /// record of its inbox made at or before the stop wakes nothing — it waited for a limit (here the switch), the limit lets
    /// go, and it says why it waits (`wake_paused`, words of "Stop everything"); the owner's message after the stop wakes the
    /// workspace, and the wake is for it alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_was_recorded_before_stop_all_wakes_nothing() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        // the owner's message waits for the switch; then he presses "Stop everything"
        switch(&app, WS, json!(false)).await.unwrap();
        let n = put(&app, BOT, CHAT, "message", t);
        assert_eq!(state(&app, n).1.as_deref(), Some("wake_off"));
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["paused"] = json!(true);
        all[0]["paused_at"] = json!(t + 1_000);
        all[0]["paused_by"] = json!("stop_all");
        app.store.put_kv("bots", &all).unwrap();
        // the switch on again: the record made before the stop wakes nothing, and says so
        switch(&app, WS, json!(true)).await.unwrap();
        pass(&app, t + 2_000).await;
        assert!(core.starts(WS).is_empty());
        assert_eq!((state(&app, n).1.as_deref(), words_of(&app, n).as_str()), (Some("wake_paused"), "“Stop everything” was pressed for the bot after this record — the workspace orbit-api is not woken for it: the record goes once the workspace is started"));
        // the owner's message after the stop: the pause lets it through, and it wakes the workspace — the wake is for it
        let m = put(&app, BOT, CHAT, "message", t + 3_000);
        assert_eq!(state(&app, m).1.as_deref(), Some("waking"));
        pass(&app, t + 4_000).await;
        assert_eq!((core.starts(WS).len(), going(&app, WS).map(|g| g.records)), (1, Some(vec![m])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A workspace the host woke gets the bots' settings that are behind, and its adapter hears they are fresh, once the hub
    /// subscribes to it (`bots::on_subscribed`) — and only then the inbox delivers there: a pause put while the workspace
    /// was stopped is in the settings file first; the delivery carries the record's own time (`at`), not the wake's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_woken_workspace_gets_its_settings_and_hears_they_are_fresh() {
        let (app, core, dir) = rig().await;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], now_ms() - 60_000);
        // "Pause" while it is stopped: the settings file is behind
        let v = crate::botpause::pause(State(app.clone()), Path(BOT.to_string()), Json(json!({ "paused": true }))).await.map(|Json(v)| v).unwrap();
        assert_eq!(v["settings"].as_str(), Some("behind"));
        // the owner writes: the host wakes it; it runs, and the hub sees it
        let n = send(&app, BOT, CHAT, "wake up", "r-1").await["n"].as_i64().unwrap();
        let t = now_ms() + 1_000;
        pass(&app, t).await;
        assert_eq!(core.starts(WS).len(), 1);
        core.set(WS, "running");
        pass(&app, t + 5_000).await;
        assert_eq!(public_of(&app, WS, t + 5_000)["last"]["how"], "ready");
        snap(&app, &[(WS, "running")], t + 6_000);
        // the file behind holds the delivery
        botinbox::pass(&app, t + 7_000).await;
        assert!(core.delivered.lock().unwrap().is_empty(), "nothing goes before the settings");
        assert_eq!(rec(&app, n).why.as_deref(), Some("settings"));
        // the hub subscribes: the settings are written, then the adapter hears they are fresh
        assert!(bots::on_subscribed(&app, WS).await, "the adapter hears the settings are fresh");
        let file = format!("/home/coder/.cloudos/bots/{BOT}.json");
        let calls = core.calls.lock().unwrap().clone();
        let (wrote, fresh) = (calls.iter().position(|c| *c == format!("PUT fs {file}")), calls.iter().position(|c| *c == format!("POST /projects/{WS}/bots/fresh")));
        assert!(wrote.is_some() && wrote < fresh, "the settings first, then the word: {calls:?}");
        let settings: Value = serde_json::from_str(&core.files.lock().unwrap()[&file]).unwrap();
        assert_eq!(settings["paused"]["by"].as_str(), Some("owner"), "the pause is in the file");
        assert!(!bots::settings_behind(&app, &bots::one(&app, BOT).unwrap()));
        // the record goes now, after the word, with its own time
        botinbox::pass(&app, t + 70_000).await;
        let e = rec(&app, n);
        assert_eq!(e.state, "queued");
        let delivered = core.delivered.lock().unwrap().clone();
        assert_eq!(delivered.iter().map(|(w, b)| (w.clone(), b["n"].as_i64(), b["at"].as_i64())).collect::<Vec<_>>(), [(WS.to_string(), Some(n), Some(e.created_at))]);
        let calls = core.calls.lock().unwrap().clone();
        assert!(calls.iter().position(|c| *c == format!("POST /projects/{WS}/bots/{BOT}/inbox")) > fresh, "{calls:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// … and the core's verdict on its spending with them (the subscription takes the verdict first, botspend.rs
    /// `on_subscribed`): a stop the service kept while the workspace ran, and the core lifted while it stood, is lifted in the
    /// settings of both its bots before the adapter hears they are fresh; the record goes after that.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_woken_workspace_gets_the_cores_verdict_before_the_word_fresh() {
        let (app, core, dir) = rig().await;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], now_ms() - 60_000);
        app.store.put_kv("bots_host_limit", &json!({ WS: { "stop": true, "reason": "workspace", "left": 0.0, "at": now_ms() - 3_600_000 } })).unwrap();
        *core.budgets.lock().unwrap() = Some(json!([]));
        let n = send(&app, BOT, CHAT, "wake up", "r-1").await["n"].as_i64().unwrap();
        let t = now_ms() + 1_000;
        pass(&app, t).await;
        assert_eq!(core.starts(WS).len(), 1);
        core.set(WS, "running");
        pass(&app, t + 5_000).await;
        snap(&app, &[(WS, "running")], t + 6_000);
        assert!(bots::on_subscribed(&app, WS).await, "the adapter hears the settings are fresh");
        let calls = core.calls.lock().unwrap().clone();
        let fresh = calls.iter().position(|c| *c == format!("POST /projects/{WS}/bots/fresh")).expect("the word");
        for id in [BOT, OTHER] {
            let file = format!("/home/coder/.cloudos/bots/{id}.json");
            assert!(calls.iter().position(|c| *c == format!("PUT fs {file}")).is_some_and(|w| w < fresh), "the verdict, then the word: {calls:?}");
            let settings: Value = serde_json::from_str(&core.files.lock().unwrap()[&file]).unwrap();
            assert_eq!(settings["host_limit"]["stop"].as_bool(), Some(false), "the lift is in the file: {settings}");
        }
        botinbox::pass(&app, t + 70_000).await;
        assert_eq!(rec(&app, n).state, "queued");
        let calls = core.calls.lock().unwrap().clone();
        assert!(calls.iter().position(|c| *c == format!("POST /projects/{WS}/bots/{BOT}/inbox")) > Some(fresh), "{calls:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The switch turned off while a wake is under way (it goes on): what is recorded meanwhile goes with it, but does not join
    /// it — the wake is not for it, and its failure costs it no try.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_is_recorded_while_the_switch_is_off_loses_no_try() {
        let (app, core, dir) = rig().await;
        let t = now_ms() + 1_000;
        core.set(WS, "stopped");
        snap(&app, &[(WS, "stopped")], t - 60_000);
        let n = put(&app, BOT, CHAT, "message", t);
        pass(&app, t + 1_000).await;
        assert_eq!(going(&app, WS).unwrap().records, [n]);
        switch(&app, WS, json!(false)).await.unwrap();
        let m = put(&app, OTHER, CHAT2, "message", t + 2_000);
        assert_eq!(state(&app, m).1.as_deref(), Some("waking"), "the workspace comes up: it goes with it");
        pass(&app, t + 3_000).await;
        assert_eq!(going(&app, WS).unwrap().records, [n], "and does not join");
        // the wake does not go: a try of n, not of m
        core.set(WS, "failed");
        pass(&app, t + 6_000).await;
        assert_eq!((state(&app, n).2, state(&app, m).2), (1, 0));
        // the switch on again: the next wake is for both
        switch(&app, WS, json!(true)).await.unwrap();
        pass(&app, t + 11_000).await;
        assert_eq!(core.starts(WS).len(), 2);
        let mut records = going(&app, WS).unwrap().records;
        records.sort();
        assert_eq!(records, [n, m]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
