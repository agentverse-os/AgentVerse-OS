//! The starts of a workflow that nobody presses: an event — a commit, a file that has come into a folder, a chat that has finished its work, a trouble of the
//! server, the feed of the core — and a web address.
//!
//! **A look** is taken once a minute at what lies in the workspace (git, a folder), at every pass at what this service knows itself. What stands there at the first look is no event; `flows.marks` keeps it, and what is there besides at a later one has come. Many at
//! once are one start, with the last of them and the number of the others; not oftener than the owner allows (`gap`); while a run goes on the last one is kept (`Signal::kept`), and starts when that run is over.
//!
//! **A workflow does not wake itself.** What lies in a workspace says nothing of who has made it, so whatever has come while a run of this workflow was at work — or a run of another one that this one had started, however far behind (`flow_runs.after`) — starts nothing of
//! it: the look begins anew from what is there. What has come while nobody of it worked — the run waits for the owner, say — is somebody else's. Who works is said by the rows of the steps, and by the chats themselves: a chat may work though its step stands — the adapter goes on with it by itself when a limit is over, the
//! core's pool has it late —, and a worker of a bot may though he waits for the owner. A web request may come from such a chat as well: whoever was at work when it came stands behind the run it starts.
//!
//! What an event brings is somebody else's text: it goes to the first steps as data in a fence, and a step without checks does not run on it (flow.rs `unchecked`). The row of the start keeps it in the owner's words (flowtext.rs `event`), the run what it was (`flow_runs.what`);
//! a model is told in words of its own (`started`).
//!
//! **A web request waits in line** while a run goes on, ten of them at most; the oldest one begins when the run before it is over.
use crate::flowchat::{self, End, Off, On};
use crate::flowrun::{self, Began, How};
use crate::{flows, flowtext};
use crate::{App, ApiError};
use anyhow::Result;
use axum::http::StatusCode;
use axum::Json;
use cloudos_shared::flow::{self, Watch};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// So often a look is taken at what lies in the workspace (s).
const LOOK_SECS: i64 = 60;
/// What a step has made may be seen some moments before its end is written down.
const EARLY_SECS: i64 = 10;
/// So many names go with a start by files; so many files of a folder are known at most.
const NAMES: usize = 20;
const FILES: usize = 5_000;
/// Commits read back to the one that was seen last.
const COMMITS: usize = 100;
/// So many chats that are there no more are remembered.
const CHATS: usize = 2_000;
/// An event of the core's feed older than that is passed by: the service was down.
const OLD_SECS: i64 = 2 * 3600;
/// A task a chat has left at work is over: so long its engine is given to begin its turn for that (flowrun.rs `SOON_SECS`).
const SOON_SECS: i64 = 90;
/// Steps that have ended so long before the last look at the chats may still be what has ended there.
const BACK_SECS: i64 = 3600;
/// So long the hub may be behind with the first word of a chat that has begun.
const LATE_SECS: i64 = 60;
/// A look takes so long at most (every request of it has a term).
const AHEAD_SECS: i64 = 600;
/// So many web requests wait in line for the run before them.
pub const LINE: i64 = 10;

/// What the card of the start says of its events, and what it has kept (`flows.signal`).
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Signal {
    /// when it last started something, which run, by what
    pub began: Option<(i64, i64)>, pub by: Value,
    /// the last event that was seen, when, and why it has started nothing (yet): `running`, `waiting` — the run before it goes on, or waits for the owner —, `often`, `own`, `skipped`; of a web request also `full`; `next_at` — when it may
    pub at: Option<i64>, pub what: Value, pub why: String, pub next_at: Option<i64>,
    /// why nothing can be seen now: `stopped` — the workspace does not run —, `no_repo`, `no_branch`, `no_dir`, `too_many`
    pub look: String,
    pub kept: Option<Kept>,
}
/// An event that is to start the workflow as soon as it may. `said` — somebody's words that go with it; `after` — the workflows whose runs stand behind it.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Kept { pub key: String, pub what: Value, pub said: String, pub after: Vec<String> }
pub fn signal_of(text: &str) -> Signal { serde_json::from_str(text).unwrap_or_default() }

/// What has come since the last look, in the order it came.
struct Found { key: String, what: Value, said: String, after: Vec<String>, own: bool }
type Looked = Result<(Value, Vec<Found>), &'static str>;
/// The folder is there, or may be, and does not read.
const UNREAD: &str = "unread";

fn word<'a>(what: &'a Value, k: &str) -> &'a str { what[k].as_str().unwrap_or("") }
pub fn names(what: &Value) -> Vec<&str> { what["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).collect() }
/// Somebody's own words in what the row of the start keeps of an event: a chat's last answer stands behind the first empty line, a web request is nothing else.
fn said<'a>(what: &Value, kept: &'a str) -> &'a str { match word(what, "on") { "" => kept, "chat" => kept.split_once("\n\n").map(|x| x.1).unwrap_or(""), _ => "" } }
/// What a run was started with, as a model is told of it (flowtext.rs). `kept` — what the row of the start keeps.
pub fn words(what: &Value, kept: &str) -> String { flowtext::started(what, said(what, kept)) }
/// … and nothing but what came: a condition that looks for words must not find ours.
pub fn bare(what: &Value, kept: &str) -> String { match word(what, "on") { "" => kept.to_string(), "chat" => format!("{}\n{}", word(what, "title"), said(what, kept)), _ => ["commit", "branch", "author", "subject", "folder", "title", "line", "kind", "message"].iter().map(|k| word(what, k)).chain(names(what)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n") } }
fn hash(parts: impl IntoIterator<Item = String>) -> String { let mut h = 0xcbf2_9ce4_8422_2325u64; for p in parts { for b in p.bytes().chain([0]) { h ^= b as u64; h = h.wrapping_mul(0x0100_0000_01b3); } } format!("{h:016x}") }

// ---------- who has made it ----------

/// The workflows a run of which was at work between `since` and `till` — in workspace `ws`, or anywhere —, with those that stand behind these runs: what has come meanwhile may be theirs. (Nobody works while a step waits for the owner, or for a limit to be over.)
fn stirred(app: &App, ws: Option<&str>, since: i64, till: i64) -> HashSet<String> { stirred_in(app, ws, since, till, i64::MAX) }
/// … `ended` — an end behind that moment is none of now: it was written by a clock that was ahead.
fn stirred_in(app: &App, ws: Option<&str>, since: i64, till: i64, ended: i64) -> HashSet<String> {
    let rows: Vec<(String, String)> = app.store.read(|c| {
        let mut st = c.prepare("SELECT DISTINCT r.flow, r.after FROM flow_runs r JOIN flows f ON f.id = r.flow JOIN flow_steps s ON s.flow = r.flow AND s.run = r.n
            WHERE (?1 IS NULL OR f.workspace = ?1) AND s.stage > 0 AND s.begun_at <= ?3
              AND (s.state = 'working' OR s.state = 'waiting' AND s.why = 'permission' OR s.state = 'paused' AND s.why IN ('workspace_stopped', 'workspace_away') OR s.since >= ?2 AND s.since <= ?4)")?;
        let v = st.query_map(params![ws, since - EARLY_SECS, till, ended], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }).unwrap_or_default();
    with_causes(rows)
}
/// … by what the hub has of the chats of workspace `ws` since `since`: those of the steps, the bots' for a workflow, the workers those have started.
fn working(app: &App, ws: &str, since: i64, ended: i64) -> Vec<(String, String)> {
    let all = app.hub.chats_of(ws);
    let of = |s: &Value, k: &str| s[k].as_i64().unwrap_or(0);
    let busy = |s: &Value| flowchat::busy(s) || crate::roomrun::goes_on(s);
    let moved: Vec<&Value> = all.iter().filter(|s| busy(s) || (since - EARLY_SECS..=ended).contains(&of(s, "updated_at"))).collect();
    if moved.is_empty() { return vec![] }
    let bots = crate::bots::listed(app).unwrap_or_default();
    let for_flow = |chat: &str| bots.iter().flat_map(|b| &b.threads).find(|t| t.session == chat).and_then(|t| t.flow.clone());
    app.store.read(|c| {
        let after = |flow: &str, n: Option<i64>| -> String { c.query_row("SELECT after FROM flow_runs WHERE flow = ?1 AND (?2 IS NULL OR n = ?2) ORDER BY n DESC LIMIT 1", params![flow, n], |r| r.get(0)).unwrap_or_default() };
        // (in a chat that is not the workflow's alone — his main one — by the time: a worker that was started while a step was with the bot)
        let mut in_main = c.prepare("SELECT DISTINCT s.flow, r.after FROM flow_steps s JOIN flow_runs r ON r.flow = s.flow AND r.n = s.run JOIN flows f ON f.id = s.flow WHERE f.workspace = ?1 AND s.chat = ?2 AND s.stage = 2 AND s.begun_at <= ?3 + ?4 AND (s.state IN ('working', 'waiting', 'paused') OR s.since >= ?3 - ?4)")?;
        // (a bot's chat, a worker's, may move long after the step is over: its process is put to sleep. That is no work)
        let open = |chat: &str| c.query_row("SELECT EXISTS (SELECT 1 FROM flow_steps s JOIN flows f ON f.id = s.flow WHERE f.workspace = ?1 AND s.chat = ?2 AND s.state IN ('working', 'waiting', 'paused'))", params![ws, chat], |r| r.get::<_, bool>(0)).unwrap_or(true);
        let mut out = Vec::new();
        for s in moved {
            if let Some(f) = s.pointer("/flow/flow").and_then(Value::as_str) { out.push((f.to_string(), after(f, s.pointer("/flow/run").and_then(Value::as_i64)))); continue }
            let worker = s.pointer("/bot/kind") == Some(&json!("worker"));
            let Some(chat) = (if worker { s.pointer("/bot/by") } else { s.get("id") }).and_then(Value::as_str) else { continue };
            if !busy(s) && !open(chat) { continue }
            if let Some(f) = for_flow(chat) { let a = after(&f, None); out.push((f, a)); } else if worker { out.extend(in_main.query_map(params![ws, chat, of(s, "created_at"), EARLY_SECS], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?); }
        }
        Ok(out)
    }).unwrap_or_default()
}
/// Who may have made what is found in the workspace of `f` and was not there at `since`: whether a run of this workflow, whose others. Asked when it is found, not before: a look takes its time, and a run may begin meanwhile. (Whoever works now is not asked since when: the clock may have been set back, and he has begun tomorrow. Whoever has ended
/// tomorrow has done so before the first look behind that, and none of the later ones.)
fn makers(app: &App, f: &Watched, since: i64, now: i64) -> (bool, Vec<String>) {
    let ended = if f.seen_at > now { i64::MAX } else { now + AHEAD_SECS };
    let mut all = stirred_in(app, Some(&f.ws), since, i64::MAX, ended);
    all.extend(with_causes(working(app, &f.ws, since, ended)));
    if all.contains(&f.id) { return (true, vec![]) }
    let mut v: Vec<String> = all.into_iter().collect(); v.sort();
    (false, v)
}
fn with_causes(rows: Vec<(String, String)>) -> HashSet<String> { rows.into_iter().flat_map(|(f, after)| std::iter::once(f).chain(serde_json::from_str::<Vec<String>>(&after).unwrap_or_default())).collect() }

// ---------- the looks ----------

/// A workflow whose start is an event, as a look reads it. `signal` and `marks` are the loop's own.
struct Watched { id: String, ws: String, dir: String, watch: Watch, /// … as the row has it
    is: String, marks: String, signal: String, seen_at: i64, rev: i64 }
fn watch_of(v: &Value) -> Watch { let s = |k: &str| v[k].as_str().unwrap_or("").to_string(); Watch { on: s("on"), event: s("event"), contains: s("contains"), branch: s("branch"), folder: s("folder"), names: s("names"), chat: s("chat"), gap: v["gap"].as_i64().unwrap_or(flow::GAP_FIRST) } }
/// What the loop reads of a start by an event (`flows.watch`).
pub fn watch_json(w: &Watch) -> String { json!({ "on": w.on, "event": w.event, "contains": w.contains, "branch": w.branch, "folder": w.folder, "names": w.names, "chat": w.chat, "gap": w.gap }).to_string() }

/// One look at all workflows that wait for an event at `now` (s): the workspaces side by side.
pub async fn look(app: &Arc<App>, now: i64) {
    if !app.hub.loaded() { return }
    let all: Vec<Watched> = app.store.read(|c| {
        let mut st = c.prepare("SELECT id, workspace, dir, watch, marks, signal, seen_at, rev FROM flows WHERE enabled = 1 AND watch != ''")?;
        let v = st.query_map([], |r| Ok(Watched { id: r.get(0)?, ws: r.get(1)?, dir: r.get(2)?, watch: watch_of(&serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default()), is: r.get(3)?, marks: r.get(4)?, signal: r.get(5)?, seen_at: r.get(6)?, rev: r.get(7)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }).unwrap_or_default();
    let mut by: HashMap<String, Vec<Watched>> = HashMap::new();
    for f in all { by.entry(f.ws.clone()).or_default().push(f); }
    futures_util::future::join_all(by.into_values().map(|l| async move {
        // (a workspace that does not answer is asked once, not for every workflow it has)
        let mut mute = false;
        for f in l { let lies = matches!(f.watch.on.as_str(), "commit" | "file"); if !(mute && lies) { mute |= !one(app, f, now).await && lies; } }
    })).await;
}
/// … at one of them. False — nobody has answered.
async fn one(app: &Arc<App>, f: Watched, now: i64) -> bool {
    let mut s = signal_of(&f.signal);
    let there = app.hub.running().contains(&f.ws) && app.hub.listening(&f.ws);
    let (lies, on) = (matches!(f.watch.on.as_str(), "commit" | "file"), f.watch.on.as_str());
    // (the clock was set back: the next look is not waited for until it has caught up)
    let due = !lies || now - f.seen_at >= LOOK_SECS || f.seen_at > now;
    if matches!(on, "commit" | "file" | "chat") && !there {
        // (it does not run, or its adapter says nothing: nothing is seen, and nothing is missed)
        if flowchat::stands(app, &f.ws) { s.look = "stopped".into(); }
        if s != signal_of(&f.signal) && !write(app, &f, None, &s, now, false) { return true }
    } else if due {
        let first = f.marks.is_empty();
        let marks: Value = serde_json::from_str(&f.marks).unwrap_or(Value::Null);
        // (since the last look that has seen something: `at` — when others that have not came in between)
        let since = marks["at"].as_i64().unwrap_or(f.seen_at).min(now - LOOK_SECS);
        let looked = match on {
            "commit" => commits(app, &f, &marks, since, now).await,
            "file" => files(app, &f, &marks, since, now).await,
            "chat" => chats(app, &f, &marks, now).await,
            "trouble" => Ok(troubles(app, &marks)),
            "feed" => feed(app, &f, &marks, now).await,
            _ => return true,
        };
        match looked {
            // (nobody has answered: nothing is known, and the next look compares with what was seen before)
            Err("") => return false,
            Err(why) => {
                // (what is refused for another reason than that nothing is there says nothing of what lies there)
                s.look = if why == UNREAD { "no_dir" } else { why }.into();
                // (a folder that is not there yet has nothing in it: whatever it comes with is new)
                let marks = if first && why == "no_dir" { json!({ "known": [], "fresh": {} }) } else if first { Value::Null } else { let mut m = marks; if m["at"].is_null() { m["at"] = json!(f.seen_at); } m };
                if !write(app, &f, Some(&marks).filter(|m| !m.is_null()), &s, now, true) { return true }
            }
            Ok((seen, found)) => {
                s.look.clear();
                if !first { heard(&mut s, found, now); }
                if !write(app, &f, Some(&seen), &s, now, true) { return true }
            }
        }
    }
    go(app, &f.id, now).await;
    true
}
/// What has come is taken in: what this workflow may have made itself is passed by; of the rest the last one is kept, with the number of the others.
fn heard(s: &mut Signal, found: Vec<Found>, now: i64) {
    for x in found {
        // (the card goes on to say of the one that is kept)
        if x.own { if s.kept.is_none() { (s.at, s.what, s.why, s.next_at) = (Some(now), x.what, "own".into(), None); } continue }
        (s.at, s.next_at) = (Some(now), None); s.why.clear();
        let before = s.kept.take();
        let mut what = x.what;
        if let Some(b) = &before {
            // (how many it stands for by now: files are told by their names, the last ones first)
            let n = |w: &Value| w["more"].as_i64().unwrap_or(0) + w["names"].as_array().map_or(1, |n| n.len() as i64);
            if what["on"] == "file" { let mut names: Vec<Value> = what["names"].as_array().cloned().unwrap_or_default(); let all = n(&what) + n(&b.what); for x in b.what["names"].as_array().into_iter().flatten() { if names.len() < NAMES && !names.contains(x) { names.push(x.clone()); } } what["more"] = json!((all - names.len() as i64).max(0)); what["names"] = json!(names); } else { what["more"] = json!(n(&what) - 1 + n(&b.what)); }
        }
        s.what = what.clone();
        let mut after = x.after; for a in before.into_iter().flat_map(|b| b.after) { if !after.contains(&a) { after.push(a); } }
        s.kept = Some(Kept { key: x.key, what, said: x.said, after });
    }
}
/// What was seen and what is kept, written if nobody has changed the start meanwhile; `looked` — something was seen, and the next look counts from here. False — somebody has.
fn write(app: &App, f: &Watched, marks: Option<&Value>, s: &Signal, now: i64, looked: bool) -> bool {
    let marks = marks.map(|m| m.to_string()).filter(|m| *m != f.marks);
    let news = *s != signal_of(&f.signal);
    // (what this service knows itself is looked at in every pass: a look that has found nothing is written once a minute)
    if marks.is_none() && !news && (0..LOOK_SECS).contains(&(now - f.seen_at)) { return true }
    let signal = if news { json!(s).to_string() } else { f.signal.clone() };
    let n = app.store.tx(|c| Ok(c.execute("UPDATE flows SET marks = COALESCE(?2, marks), signal = ?3, seen_at = CASE WHEN ?8 THEN ?4 ELSE seen_at END WHERE id = ?1 AND enabled = 1 AND watch = ?5 AND signal = ?6 AND marks = ?7", params![f.id, marks, signal, now, f.is, f.signal, f.marks, looked])?)).unwrap_or(0);
    if n > 0 && news { app.hub.flow_changed(&f.id, f.rev, None); }
    n > 0
}
/// The event that is kept starts the workflow, if it may.
async fn go(app: &Arc<App>, id: &str, now: i64) {
    let Ok(Some(f)) = app.store.read(|c| flows::flow_of(c, id)) else { return };
    let s = signal_of(&f.signal);
    let Some(k) = s.kept.clone().filter(|_| f.enabled && !f.watch.is_empty()) else { return };
    let gap = watch_of(&serde_json::from_str(&f.watch).unwrap_or_default()).gap * 60;
    let say = |why: &str, next: Option<i64>| {
        let mut t = s.clone(); (t.why, t.next_at) = (why.into(), next);
        if t == s { return }
        if app.store.tx(|c| Ok(c.execute("UPDATE flows SET signal = ?2 WHERE id = ?1 AND signal = ?3", params![id, json!(t).to_string(), f.signal])?)).unwrap_or(0) > 0 { app.hub.flow_changed(id, f.rev, None); }
    };
    // (looked at first: a run may go on for hours, and nobody is asked for anything meanwhile)
    match app.store.read(|c| flowrun::open_of(c, id)) { Ok((_, None)) => {} Ok((_, Some((_, waits)))) => return say(if waits { "waiting" } else { "running" }, None), Err(_) => return }
    if let Some(t) = s.began.map(|b| b.0 + gap).filter(|t| *t > now && *t <= now + gap) { return say("often", Some(t)) }
    let held = flows::in_the_way(app, id, true).await;
    match flowrun::start(app, id, How::Event { key: &k.key, what: &k.what, text: &flowtext::event(&k.what, &k.said), after: &k.after }, held.as_ref().map(|h| (h.0.as_str(), h.1.as_str())), now) {
        Ok(Began::Open(_, waits)) => say(if waits { "waiting" } else { "running" }, None),
        Ok(_) => {}
        Err(e) => tracing::warn!("workflow {id}: start by an event: {e:#}"),
    }
}

/// A new commit on the branch: the one that was named, or the one that is checked out (by what the page of Git reads: the branches, and the log of the one that is checked out — of another one the author is not known).
async fn commits(app: &App, f: &Watched, m: &Value, since: i64, now: i64) -> Looked {
    let cwd = crate::search::encode(&format!("{}/{}", crate::steprun::HOME, f.dir).trim_end_matches('/').to_string());
    let v = app.core_get(&format!("/projects/{}/git/branches?cwd={cwd}", f.ws)).await.map_err(|e| match flowchat::off(&e) { Off::No(_) | Off::Gone => "no_repo", _ => "" })?;
    let name = if f.watch.branch.trim().is_empty() { v["head"].as_str().unwrap_or("") } else { f.watch.branch.trim() };
    // (in the middle of a rebase, or on a commit by itself, git names no branch but says so in words, "(no branch, rebasing main)": what was seen of the branch stays)
    let Some(b) = v["branches"].as_array().ok_or("")?.iter().find(|b| b["name"] == name && !name.is_empty() && !name.contains(' ')) else { return Err("no_branch") };
    let (tip, ts) = (b["short"].as_str().unwrap_or(""), b["ts"].as_i64().unwrap_or(0));
    let seen = json!({ "branch": name, "tip": tip, "ts": ts });
    let same = |a: &str, b: &str| !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a));
    // (another branch was checked out: it is looked at from what is there. The short number of one and the same commit grows by a letter when the repository has grown)
    if m["branch"] != name || same(m["tip"].as_str().unwrap_or(""), tip) { return Ok((seen, vec![])) }
    let log = if b["current"] == true { app.core_get(&format!("/projects/{}/git/log?cwd={cwd}&n={COMMITS}", f.ws)).await.map_err(|_| "")? } else { Value::Null };
    let log: Vec<&Value> = log["entries"].as_array().into_iter().flatten().collect();
    let was = m["tip"].as_str().unwrap_or("");
    // (a branch that was put back to an older commit has nothing new; one whose history was written anew has, when it is no older)
    let n = match log.iter().position(|e| same(e["hash"].as_str().unwrap_or(""), was)) { Some(k) => k, None if ts >= m["ts"].as_i64().unwrap_or(0) => if log.len() >= COMMITS { COMMITS } else { 1 }, None => 0 };
    if n == 0 { return Ok((seen, vec![])) }
    let top = log.first().filter(|e| same(e["hash"].as_str().unwrap_or(""), tip));
    let (own, after) = makers(app, f, since, now);
    let what = json!({ "on": "commit", "branch": crate::botitems::line(name, 200), "commit": tip, "author": crate::botitems::line(top.and_then(|e| e["author"].as_str()).unwrap_or(""), 120), "subject": crate::botitems::line(b["subject"].as_str().unwrap_or(""), 300), "more": n - 1 });
    Ok((seen, vec![Found { key: format!("e:commit:{}", hash([name.to_string(), tip.to_string()])), what, said: String::new(), after, own }]))
}

/// New files in the folder: names that were not there, of files that have not changed between two looks.
async fn files(app: &App, f: &Watched, m: &Value, since: i64, now: i64) -> Looked {
    let folder = if f.watch.folder.trim().is_empty() { f.dir.as_str() } else { f.watch.folder.trim() };
    let v = app.core_get(&format!("/projects/{}/fs?path={}", f.ws, crate::search::encode(&format!("{}/{folder}", crate::steprun::HOME).trim_end_matches('/').to_string()))).await.map_err(|e| match flowchat::off(&e) { Off::Gone => "no_dir", Off::No(_) => UNREAD, _ => "" })?;
    let (own, after) = makers(app, f, since, now);
    let now: BTreeMap<String, String> = v["entries"].as_array().ok_or("")?.iter().filter(|e| e["kind"] == "file").filter_map(|e| Some((e["name"].as_str()?.to_string(), format!("{}:{}", e["size"], e["mtime"])))).filter(|(n, _)| flow::named(&f.watch.names, n)).collect();
    if now.len() > FILES { return Err("too_many") }
    if m.is_null() { return Ok((json!({ "known": now.keys().collect::<Vec<_>>(), "fresh": {} }), vec![])) }
    // (with each that has come: how it was then, and who was at work when it was seen first — it is whole a look later, and somebody else may be at work by then)
    type Fresh = BTreeMap<String, (String, Vec<String>)>;
    let known: HashSet<&str> = m["known"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).collect();
    let mut fresh: Fresh = serde_json::from_value(m["fresh"].clone()).unwrap_or_default();
    let (mut had, mut new, mut whole, mut mine, mut behind) = (Vec::new(), Fresh::new(), Vec::new(), Vec::new(), Vec::new());
    for (n, is) in now {
        if known.contains(n.as_str()) { had.push(n); continue }
        match fresh.remove(&n) {
            Some((was, by)) if was == is => { behind.extend(by); whole.push((n.clone(), is)); had.push(n); }
            Some((_, mut by)) => { by.extend(after.iter().cloned()); by.sort(); by.dedup(); new.insert(n, (is, by)); }
            // (what has come while a run of this workflow was at work may be its own)
            None if own => { mine.push(n.clone()); had.push(n); }
            None => { new.insert(n, (is, after.clone())); }
        }
    }
    behind.sort(); behind.dedup();
    // (the last one first)
    whole.sort_by_key(|(n, is)| (std::cmp::Reverse(is.split_once(':').and_then(|x| x.1.parse::<i64>().ok()).unwrap_or(0)), n.clone()));
    let found = |names: Vec<String>, key: String, own: bool, after: Vec<String>| Found { key, what: json!({ "on": "file", "folder": folder, "names": names.iter().take(NAMES).map(|n| crate::botitems::line(n, 200)).collect::<Vec<_>>(), "more": names.len().saturating_sub(NAMES) }), said: String::new(), after, own };
    let mut out = Vec::new();
    if !mine.is_empty() { out.push(found(mine, String::new(), true, vec![])); }
    if !whole.is_empty() { let key = format!("e:file:{}", hash(whole.iter().map(|(n, is)| format!("{n}|{is}")))); out.push(found(whole.into_iter().map(|w| w.0).collect(), key, false, behind)); }
    Ok((json!({ "known": had, "fresh": new }), out))
}

/// Whether a chat is one the owner has a start wait for: not a workflow's, not a bot's place in a room, no worker of a bot.
fn counts(s: &Value, apart: &HashSet<String>) -> bool { s.get("flow").is_none() && s.get("room").is_none() && s["origin"] != "room" && s.pointer("/bot/kind") != Some(&json!("worker")) && s["id"].as_str().is_some_and(|id| !apart.contains(id)) }
/// A chat has finished its work: a turn more has ended there than at the last look, well, and its agent is at rest. One the owner has stopped, or that fell, has not.
async fn chats(app: &App, f: &Watched, m: &Value, now: i64) -> Looked {
    // (the chats of bots for workflows look like any chat of theirs)
    let bots = crate::bots::listed(app).map_err(|_| "")?;
    let apart: HashSet<String> = bots.iter().flat_map(|b| &b.threads).filter(|t| t.flow.is_some() || t.is_room()).map(|t| t.session.clone()).collect();
    // (one that is not in the list now is remembered: a list may come short once — a base look of the hub that got no answer —, and is whole again a moment later)
    let there: HashSet<String> = app.hub.chats_of(&f.ws).iter().filter_map(|s| s["id"].as_str().map(str::to_string)).collect();
    let mut seen: BTreeMap<String, i64> = m.as_object().into_iter().flatten().filter(|(id, _)| !there.contains(*id)).take(CHATS).filter_map(|(id, n)| Some((id.clone(), n.as_i64()?))).collect();
    let mut found: Vec<(i64, Found)> = Vec::new();
    for s in app.hub.chats_of(&f.ws).iter().filter(|s| counts(s, &apart) && (f.watch.chat.is_empty() || s["id"] == f.watch.chat.as_str())) {
        let (id, turns, moved) = (s["id"].as_str().unwrap_or(""), s.pointer("/usage/turns").and_then(Value::as_i64).unwrap_or(0), s["updated_at"].as_i64().unwrap_or(0));
        if m.is_null() { seen.insert(id.into(), turns); continue }
        // (one that was not there before has begun since; one that is at work is looked at once it rests)
        let was = m[id].as_i64().unwrap_or(0);
        let rests = !crate::roomread::busy(s) && !crate::roomread::held(s) && s["queued"].as_array().is_none_or(|q| q.is_empty());
        seen.insert(id.into(), if rests { turns } else { was.min(turns) });
        if !rests || turns <= was { continue }
        let read = match flowchat::look(app, &f.ws, id, &json!({})).await { Ok(l) => match flowchat::end_of(app, &f.ws, id, 0, &l).await { Ok(r) => Ok((l, r)), Err(e) => Err(e) }, Err(e) => Err(e) };
        let (l, read) = match read {
            Ok(x) => x,
            // (it does not answer now: this one is asked again)
            Err(Off::Away | Off::Core(_) | Off::Stopped) => { seen.insert(id.into(), was); continue }
            Err(_) => continue,
        };
        let still = now - moved;
        if !flowchat::at_rest(&l) || read.on == On::Now || read.on == On::Soon && still < SOON_SECS || still < read.calm { seen.insert(id.into(), was); continue }
        let End::Turn { end, stopped: false, .. } = read.end else { continue };
        if end.errored || crate::roomtext::quiet(&end.text) { continue }
        // (one that was not in the list at the last look, and comes with turns of before: moved here from another workspace, a fork, a chat of a step or of a bot's that is an ordinary one from now on — or the list had come short. Nothing has ended there now)
        if m.get(id).is_none() && (read.copied || end.at.is_some_and(|t| t.div_euclid(1000) < f.seen_at - LATE_SECS)) { continue }
        // (a turn a step has asked a bot for; a chat a bot of the workflow has opened while he worked for it, or has written into)
        let asked = match flowrun::flowbot::asked_by(app, &f.ws, id, l.last_seq as i64, f.seen_at.min(now) - BACK_SECS).await {
            Ok(l) => l,
            // (whose it was does not read now: this one is asked again)
            Err(_) => { seen.insert(id.into(), was); continue }
        };
        let mut whose = with_causes(asked);
        if let Some(t) = read.by_bot { let at = if t > 0 { t.div_euclid(1000) } else { moved }; whose.extend(stirred(app, Some(&f.ws), at, at)); }
        if let Some(b) = s.pointer("/bot/id").and_then(Value::as_str) { let made = s["created_at"].as_i64().unwrap_or(0); if bots.iter().any(|x| x.id == b && x.threads.iter().any(|t| t.session == id && t.bots())) { whose.extend(stirred(app, Some(&f.ws), made, made)); } }
        let own = whose.contains(&f.id);
        let title = ["label", "title"].iter().find_map(|k| s[*k].as_str().filter(|t| !t.trim().is_empty())).unwrap_or("");
        let mut after: Vec<String> = whose.into_iter().collect(); after.sort();
        found.push((moved, Found { key: format!("e:chat:{id}:{turns}"), what: json!({ "on": "chat", "chat": id, "title": crate::botitems::line(title, 120), "more": 0 }), said: end.text.trim().chars().take(flows::ANSWER_MAX).collect(), after: if own { vec![] } else { after }, own }));
    }
    found.sort_by_key(|x| x.0);
    Ok((json!(seen), found.into_iter().map(|x| x.1).collect()))
}
/// A trouble of the server the owner is told of (troubles.rs): one that was not there at the last look. (No run makes one: a backup, the pool, an update of the server. One that goes and comes again has the key it had, and starts nothing a second time.)
fn troubles(app: &App, m: &Value) -> (Value, Vec<Found>) {
    let all = crate::troubles::standing(app);
    let had: Vec<&str> = m.as_array().into_iter().flatten().filter_map(|k| k.as_str()).collect();
    let found = all.iter().filter(|t| !had.contains(&t.0.as_str())).map(|(k, title, line)| Found { key: format!("e:trouble:{k}"), what: json!({ "on": "trouble", "title": title, "line": line, "more": 0 }), said: String::new(), after: vec![], own: false }).collect();
    (json!(all.into_iter().map(|t| t.0).collect::<Vec<_>>()), if m.is_null() { vec![] } else { found })
}
/// An event of the core's feed of the kind and with the words the owner has chosen, as the routines take them (routines.rs `events_tick`). What a chat does is none: the runs would start one another.
async fn feed(app: &App, f: &Watched, m: &Value, now: i64) -> Looked {
    let v = app.core_get("/events").await.map_err(|_| "")?;
    let s = |e: &Value, k: &str| e[k].as_str().unwrap_or("").to_string();
    let mut all: Vec<&Value> = v.as_array().ok_or("")?.iter().collect();
    all.sort_by_key(|e| s(e, "at"));
    // (an event the core has written while its clock was ahead: what comes till then would not be heard)
    let ahead = |t: &str| chrono::DateTime::parse_from_rfc3339(t).is_ok_and(|t| t.timestamp() > now + LATE_SECS);
    all.retain(|e| !ahead(&s(e, "at")));
    let had = m["at"].as_str().unwrap_or("").to_string();
    let newest = all.last().map(|e| s(e, "at")).filter(|a| *a > had).unwrap_or(had.clone());
    if m.is_null() { return Ok((json!({ "at": newest }), vec![])) }
    let (kind, part) = (f.watch.event.trim().to_string(), f.watch.contains.trim().to_lowercase());
    let found = all.into_iter().filter(|e| s(e, "at") > had && s(e, "kind") != "agent" && (kind.is_empty() || s(e, "kind") == kind) && (part.is_empty() || s(e, "subject").to_lowercase().contains(&part) || s(e, "message").to_lowercase().contains(&part))).filter_map(|e| {
        let at = chrono::DateTime::parse_from_rfc3339(&s(e, "at")).map(|t| t.timestamp()).unwrap_or(now);
        if now - at > OLD_SECS { return None }
        // (whoever was at work then may have done it)
        let whose = stirred(app, None, at, at);
        let own = whose.contains(&f.id);
        let mut after: Vec<String> = whose.into_iter().collect(); after.sort();
        Some(Found { key: format!("e:feed:{}", hash([s(e, "at"), s(e, "kind"), s(e, "subject"), s(e, "message")])), what: json!({ "on": "feed", "kind": s(e, "kind"), "subject": crate::botitems::line(&s(e, "subject"), 200), "message": crate::botitems::line(&s(e, "message"), 2_000), "more": 0 }), said: String::new(), after: if own { vec![] } else { after }, own })
    }).collect();
    Ok((json!({ "at": newest }), found))
}

// ---------- the web address ----------

/// Whether `token` is the address of a workflow — compared with each in constant time.
pub fn token_known(app: &App, token: &str) -> bool { tokens(app).iter().fold(false, |known, (_, t)| known | crate::loopback::same_key(t, token)) && !token.is_empty() }
fn tokens(app: &App) -> Vec<(String, String)> { app.store.read(|c| { let mut st = c.prepare("SELECT id, token FROM flows WHERE token != ''")?; let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default() }
/// A request to the address of a workflow: its body is data for the first steps. While a run goes on it waits in line, ten at most.
pub async fn hook(app: &Arc<App>, token: &str, headers: &axum::http::HeaderMap, body: &[u8], now: i64) -> Result<(StatusCode, Json<Value>), ApiError> {
    let no = |code: StatusCode, w: crate::i18n::Said| ApiError(code, w);
    let Some(id) = tokens(app).into_iter().find(|(_, t)| crate::loopback::same_key(t, token)).map(|x| x.0) else { return Err(no(StatusCode::NOT_FOUND, said!("webhook not found"))) };
    let f = app.store.read(|c| flows::flow_of(c, &id)).map_err(ApiError::from)?.ok_or_else(|| no(StatusCode::NOT_FOUND, said!("webhook not found")))?;
    if !matches!(flows::read_graph(&f.graph).map(|g| g.steps[g.start()].kind.clone()), Ok(flow::Kind::Start { how, .. }) if how == "webhook") { return Err(no(StatusCode::CONFLICT, said!("The workflow does not start by an address"))) }
    if !f.enabled { return Err(no(StatusCode::CONFLICT, said!("The workflow is off"))) }
    // (who saw the address but has not the key starts nothing)
    if f.signed { crate::routines::signed_body(app, &id, headers, body).await?; }
    if !app.hub.loaded() { return Err(no(StatusCode::SERVICE_UNAVAILABLE, said!("The server has just started. Try again in a minute"))) }
    let text = String::from_utf8_lossy(body).to_string();
    let text: String = serde_json::from_str::<Value>(&text).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or(text).chars().take(flows::ANSWER_MAX).collect();
    // (the agent of another workflow may have called it: that one stands behind the run it starts)
    let mut after: Vec<String> = stirred(app, None, now, now).into_iter().filter(|x| *x != id).collect(); after.sort();
    let held = flows::in_the_way(app, &id, true).await;
    let out = flowrun::start(app, &id, How::Hook { key: &uuid::Uuid::new_v4().simple().to_string(), text: &text, after: &after }, held.as_ref().map(|h| (h.0.as_str(), h.1.as_str())), now).map_err(ApiError::from)?;
    let said = |code: StatusCode, v: Value| Ok((code, Json(v)));
    match out {
        Began::Run(n) => said(StatusCode::ACCEPTED, json!({ "run": n, "state": "working" })),
        Began::Queued(n) => said(StatusCode::ACCEPTED, json!({ "run": n, "state": "queued" })),
        Began::Full => said(StatusCode::CONFLICT, json!({ "error": t!("{LINE} runs are waiting already. Try again later"), "why": "full" })),
        // (a delivery that has started nothing is not accepted: the sender is told, and may come again)
        Began::Skipped(n) => { let why = app.store.read(|c| flows::run_of(c, &id, n)).ok().flatten().unwrap_or_default(); said(StatusCode::CONFLICT, json!({ "error": crate::flowtext::skipped(&why.why, &crate::flowtext::About { workspace: &f.workspace, step: flows::called(&why.step_name, &why.step_kind), ..Default::default() }), "why": why.why, "run": n })) }
        _ => Err(no(StatusCode::CONFLICT, said!("The workflow is off"))),
    }
}
/// The address of a workflow whose start is one: `rt_` and 32 hex digits, as the routines have them.
pub fn new_token() -> String { format!("rt_{}", uuid::Uuid::new_v4().simple()) }
/// The oldest request in line begins, wherever no run goes on any more.
pub async fn promote(app: &Arc<App>, now: i64) {
    let due: Vec<String> = app.store.read(|c| { let mut st = c.prepare("SELECT DISTINCT flow FROM flow_runs WHERE state = 'queued'")?; let v = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default();
    for f in due { if let Err(e) = flowrun::promote(app, &f, now).await { tracing::warn!("workflow {f}: the queue of runs: {e:#}"); } }
}
