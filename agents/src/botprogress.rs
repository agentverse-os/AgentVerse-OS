//! Where a bot's workers stand, as a workspace says it: agentd reads it from its workers' journals and gives it with the bot's context
//! (`GET /agents/api/bots/{id}/context`, its `workers_progress`; agentd's botprogress.rs). The host checks it as it checks every word of
//! a workspace: at most `WORKERS_MAX` workers, each by its plain id and once; every text one line within its limit, with no control or
//! invisible character; every number a safe integer, every moment one or null; a plan of at most `STEPS_MAX` steps, each with a text and
//! one of three states, its counts that agree with it — with the steps shown too: as many done at the least as are shown done, as many
//! left as are shown not done —, or no plan. The marks (each only when it is so): `plan_partial` — the plan's counts are of a part of it;
//! `plan_unread` — no plan was read, which is not none given; `turn_cut` — a turn the journal has open whose process is gone;
//! `turn_from_tail` — the turn was open where agentd's read of the journal's tail began, its counts of the tail alone. What is not what
//! it says is left out: a field, the plan, a worker. A context whose `workers_progress` is not a list goes on without it (as from an
//! adapter of before, which says nothing of it).
//!
//! **The light way**: the snapshot frame of a workspace carries its adapter's counter `progress_v` (agentd botprogress.rs `version`),
//! which grows with every event a worker's progress takes. When it moves (`frame`), the service reads where the workers of every bot of
//! the workspace stand — `GET /projects/{ws}/bots/progress` of the core, agentd's `GET /v1/bots/progress` —, one read at a time a
//! workspace and at most once in `EVERY` (`pump`), checks it as the context's (`check`), and tells the apps of each bot of the workspace
//! whose progress changed: the frame `{kind: "bot_progress", bot, workers_progress, at}` of the hub — instead of their reading the whole
//! context while a worker works. An adapter of before has no counter: nothing is read, the app reads the context as it did. With no app
//! connected to the hub nothing is read: the first one to connect has the progress of every workspace whose counter moved meanwhile read
//! once (`on_client`); a read that fails is tried once more `EVERY` later, so the last move of a turn is told; a core that does not pass
//! the route (a core of before) is said in the record of the workspace — `progress: false` —, and the apps read the context as they did.

use crate::App;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// At most so many workers (agentd gives eight).
const WORKERS_MAX: usize = 8;
/// A plan: at most so many steps, each so long (agentd's 120 and the ellipsis of a cut one).
const STEPS_MAX: usize = 12;
const STEP_MAX: usize = 121;
/// The worker's last line: so long (agentd's 200 and the ellipsis).
const LINE_MAX: usize = 201;
/// The largest integer a client's JSON keeps exactly (2^53 − 1).
const SAFE_MAX: u64 = 9_007_199_254_740_991;
/// The states of a step.
const STATES: [&str; 3] = ["pending", "in_progress", "completed"];

/// `workers_progress` of a bot's context as agentd gave it, checked in place.
pub(crate) fn check(context: &mut Value) {
    let Some(o) = context.as_object_mut() else { return };
    let Some(raw) = o.remove("workers_progress") else { return };
    let Some(list) = raw.as_array() else { return };
    // one worker once: an app keys its rows by it
    let mut seen = HashSet::new();
    let kept: Vec<Value> = list.iter().take(WORKERS_MAX * 4).filter_map(one).filter(|v| seen.insert(v["worker"].as_str().unwrap_or_default().to_string())).take(WORKERS_MAX).collect();
    o.insert("workers_progress".into(), Value::Array(kept));
}

fn safe(v: Option<&Value>) -> Option<u64> { v.and_then(|x| x.as_u64()).filter(|n| *n <= SAFE_MAX) }

// ---- the light way ----

/// A workspace's progress is read at most once in this, while its counter moves: the apps read the whole context every 6 s
/// before.
#[cfg(not(test))]
const EVERY: Duration = Duration::from_secs(3);
#[cfg(test)]
const EVERY: Duration = Duration::from_millis(300);
/// A core that does not pass the route (a core of before, the adapter new): the workspace's counter is not followed for so long.
const UNPASSED_FOR: Duration = Duration::from_secs(600);
/// At most so many bots of one answer are looked at.
const BOTS_MAX: usize = 64;
/// The answer is read within this.
const ANSWER_MAX: usize = 4 * 1024 * 1024;

/// What the service knows of the progress of each workspace: the counter its last frame said, the counter its last read that
/// went was under, whether a read goes now, when the last began, until when the core is not asked and whether it refused the
/// route (`unpassed`); and what each bot's apps were told last.
#[derive(Default)]
pub struct Following { per: Mutex<HashMap<String, Ws>> }
#[derive(Default)]
struct Ws { seen: u64, read: u64, busy: bool, last: Option<Instant>, off_until: Option<Instant>, unpassed: bool, told: HashMap<String, Value> }

/// Whether an app is connected to the hub (hub.rs `client`): the progress is read only for one.
fn watched(app: &App) -> bool { app.hub.clients() > 0 }

/// A snapshot frame of workspace `ws` was taken in (hub.rs `take_in`, whatever its lists): `progress_v` — its adapter's counter of
/// the workers' progress; one that moved has it read (`pump`, one at a time a workspace) while an app is connected to the hub —
/// with none, the move is kept for the first one to connect (`on_client`). None — an adapter of before.
pub fn frame(app: &Arc<App>, ws: &str, progress_v: Option<u64>) {
    let Some(v) = progress_v else { return };
    {
        let mut g = app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner());
        let w = g.entry(ws.to_string()).or_default();
        if w.seen == v || w.off_until.is_some_and(|t| Instant::now() < t) { return }
        w.seen = v;
        if w.busy || !watched(app) { return }
        w.busy = true;
    }
    let (app, ws) = (app.clone(), ws.to_string());
    tokio::spawn(async move { pump(&app, &ws).await; });
}

/// An app has connected to the hub (hub.rs `client`): the progress of every workspace whose counter moved since its last read —
/// while no app was there to be told — is read now, once.
pub fn on_client(app: &Arc<App>) {
    let due: Vec<String> = {
        let mut g = app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        g.iter_mut().filter(|(_, w)| w.seen != w.read && !w.busy && w.off_until.is_none_or(|t| now >= t)).map(|(ws, w)| { w.busy = true; ws.clone() }).collect()
    };
    for ws in due { let app = app.clone(); tokio::spawn(async move { pump(&app, &ws).await; }); }
}

/// The reads of the progress of workspace `ws`, one after another, each at least `EVERY` after the one before, while its counter
/// moves meanwhile and an app is connected to the hub; each told (`tell`). A read that fails is tried once more (the last move of a
/// turn is told), then it is no word: the next move reads again. A core that does not pass the route: the workspace is not followed
/// for `UNPASSED_FOR`, and its record says so (`progress: false`, `followed`) until a read goes.
async fn pump(app: &Arc<App>, ws: &str) {
    let mut again = false;
    loop {
        let after = app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner()).get(ws).and_then(|w| w.last).map(|t| t + EVERY);
        if let Some(t) = after { tokio::time::sleep_until(t).await; }
        let want = {
            let mut g = app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner());
            let Some(w) = g.get_mut(ws) else { return };
            w.last = Some(Instant::now());
            w.seen
        };
        let (went, unpassed) = match crate::botitems::ask(app, reqwest::Method::GET, &format!("/projects/{ws}/bots/progress"), None, ANSWER_MAX).await {
            Ok(v) => { tell(app, ws, &v); (true, false) }
            Err((_, why)) if crate::botitems::core_knows_not(&why) => (false, true),
            Err(_) => (false, false),
        };
        let flipped = {
            let mut g = app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner());
            let Some(w) = g.get_mut(ws) else { return };
            if went { w.read = want; }
            if unpassed { w.off_until = Some(Instant::now() + UNPASSED_FOR); }
            let flipped = (went || unpassed) && w.unpassed != unpassed;
            if went || unpassed { w.unpassed = unpassed; }
            // a read that failed is tried once more, `EVERY` later: nothing else would read the last move of a turn
            let retry = !went && !unpassed && !again;
            again = retry;
            if (w.seen == want && !retry) || w.off_until.is_some_and(|t| Instant::now() < t) || !watched(app) { w.busy = false; drop(g); if flipped { app.hub.set_field(ws, "progress", followed(app, ws)); } return }
            flipped
        };
        if flipped { app.hub.set_field(ws, "progress", followed(app, ws)); }
    }
}

/// Whether the service follows the progress of workspace `ws` (`progress` of its record in `/workspaces` and the hub's
/// snapshot): `false` — the core does not pass the route of the progress (a core of before): no `bot_progress` frame comes, and
/// the apps read the context as they did; null — nothing against it.
pub(crate) fn followed(app: &App, ws: &str) -> Value {
    if app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner()).get(ws).is_some_and(|w| w.unpassed) { json!(false) } else { Value::Null }
}

/// The progress of the bots of workspace `ws` as its adapter gave it (`{v, at, bots: [{bot, workers_progress}]}`): each a bot of
/// this workspace by the service's records — the workspace speaks of its own bots alone —, checked (`check`), and told to the
/// apps when it is not what they were told last.
fn tell(app: &App, ws: &str, v: &Value) {
    let at = safe(v.get("at"));
    let ours: HashSet<String> = crate::bots::all(app).into_iter().filter(|b| b.workspace == ws).map(|b| b.id).collect();
    for b in v.get("bots").and_then(|b| b.as_array()).map(|a| a.as_slice()).unwrap_or(&[]).iter().take(BOTS_MAX) {
        let Some(id) = b.get("bot").and_then(|i| i.as_str()).filter(|i| ours.contains(*i)) else { continue };
        let mut c = json!({ "workers_progress": b.get("workers_progress").cloned().unwrap_or(Value::Null) });
        check(&mut c);
        let list = c.get("workers_progress").cloned().unwrap_or(json!([]));
        let changed = {
            let mut g = app.bots.progress.per.lock().unwrap_or_else(|p| p.into_inner());
            let Some(w) = g.get_mut(ws) else { return };
            w.told.insert(id.to_string(), list.clone()).as_ref() != Some(&list)
        };
        if changed { app.hub.bot_progress_changed(id, list, at); }
    }
}

/// One worker: its plain id, or it is left out; the rest as it is checked.
fn one(raw: &Value) -> Option<Value> {
    let o = raw.as_object()?;
    let worker = o.get("worker")?.as_str().filter(|w| crate::ids::plain_id(w))?;
    let mut v = Map::new();
    v.insert("worker".into(), json!(worker));
    v.insert("last_line".into(), json!(o.get("last_line").and_then(|l| l.as_str()).map(|l| crate::botitems::line(l, LINE_MAX)).filter(|l| !l.is_empty())));
    for k in ["calls_turn", "calls_total"] { v.insert(k.into(), json!(safe(o.get(k)).unwrap_or(0))); }
    for k in ["calls_since", "turn_at", "turn_end", "heard_at"] { v.insert(k.into(), json!(safe(o.get(k)))); }
    let open = o.get("turn_open").and_then(|b| b.as_bool()).unwrap_or(false);
    v.insert("turn_open".into(), json!(open));
    let marked = |k: &str| o.get(k).and_then(|b| b.as_bool()) == Some(true);
    if marked("turn_cut") && !open { v.insert("turn_cut".into(), json!(true)); }
    if marked("turn_from_tail") && !v["turn_at"].is_null() { v.insert("turn_from_tail".into(), json!(true)); }
    match plan_of(o) {
        Some(plan) => { v.extend(plan); if marked("plan_partial") { v.insert("plan_partial".into(), json!(true)); } }
        None => if marked("plan_unread") && o.get("plan").is_none() { v.insert("plan_unread".into(), json!(true)); },
    }
    Some(Value::Object(v))
}

/// The plan of a worker: its steps (each a text of one line and one of the three states) and its counts — where the steps
/// shown begin, how many are done of how many, which agree with the steps shown. Anything else is no plan.
fn plan_of(o: &Map<String, Value>) -> Option<Map<String, Value>> {
    let given = o.get("plan")?.as_array()?;
    if given.is_empty() || given.len() > STEPS_MAX { return None }
    let mut steps = Vec::new();
    for s in given {
        let step = s.get("step")?.as_str().map(|t| crate::botitems::line(t, STEP_MAX)).filter(|t| !t.is_empty())?;
        let status = s.get("status")?.as_str().filter(|x| STATES.contains(x))?;
        steps.push(json!({ "step": step, "status": status }));
    }
    let (from, done, total) = (safe(o.get("plan_from"))?, safe(o.get("plan_done"))?, safe(o.get("plan_total"))?);
    let shown_done = steps.iter().filter(|s| s["status"] == "completed").count() as u64;
    if done > total || from.checked_add(steps.len() as u64)? > total || done < shown_done || total - done < steps.len() as u64 - shown_done { return None }
    let mut out = Map::new();
    out.insert("plan".into(), Value::Array(steps));
    out.insert("plan_from".into(), json!(from));
    out.insert("plan_done".into(), json!(done));
    out.insert("plan_total".into(), json!(total));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What agentd gives is kept as it is; what a hostile workspace sends is cut to the bounds or left out — a field, the
    /// plan, a worker — and never takes the context with it.
    #[test]
    fn where_the_workers_stand_comes_to_the_owner_checked() {
        let good = json!({ "worker": "3d000002-0000-4000-8000-000000000002", "last_line": "Rows so far: 120", "calls_turn": 1, "calls_total": 7, "calls_since": null, "turn_at": 1_795_000_000_000u64, "turn_open": true, "turn_end": null, "heard_at": 1_795_000_060_000u64,
            "plan": [{ "step": "Read the ledger", "status": "completed" }, { "step": "Export the rows", "status": "in_progress" }], "plan_from": 0, "plan_done": 1, "plan_total": 2 });
        let none = json!({ "worker": "3d000004-0000-4000-8000-000000000004", "last_line": null, "calls_turn": 0, "calls_total": 0, "calls_since": 1_795_000_000_000u64, "turn_at": null, "turn_open": false, "turn_end": null, "heard_at": null });
        // (a turn open where the read of the journal's tail began: said so)
        let tail = json!({ "worker": "3d000005-0000-4000-8000-000000000005", "last_line": null, "calls_turn": 9, "calls_total": 9, "calls_since": 1_795_000_000_000u64, "turn_at": 1_795_000_000_000u64, "turn_open": false, "turn_end": 1_795_000_060_000u64, "heard_at": 1_795_000_060_000u64, "turn_from_tail": true });
        let mut c = json!({ "bot": { "id": "a1b2c3d4e5f6" }, "workers_progress": [good, none, tail] });
        check(&mut c);
        assert_eq!(c, json!({ "bot": { "id": "a1b2c3d4e5f6" }, "workers_progress": [good, none, tail] }), "as agentd gives it");
        // a hostile one
        let long = format!("{}\u{202E}\nsecond\u{0007}", "š".repeat(5_000));
        let mut many: Vec<Value> = vec![
            json!({ "worker": "../../etc", "calls_turn": 1 }),
            json!({ "calls_turn": 1 }),
            json!("nothing"),
            json!({ "worker": "3d000002-0000-4000-8000-000000000002", "last_line": long, "calls_turn": -1, "calls_total": 1e300, "calls_since": "yesterday", "turn_at": 9_007_199_254_740_992u64, "turn_open": "yes", "heard_at": 5, "evil": { "x": 1 },
                "plan": [{ "step": long, "status": "in_progress" }, { "step": "b", "status": "done" }], "plan_from": 0, "plan_done": 0, "plan_total": 2 }),
            json!({ "worker": "w1", "plan": [{ "step": "a", "status": "pending" }], "plan_from": 5, "plan_done": 0, "plan_total": 5 }),
            json!({ "worker": "w2", "plan": [{ "step": "a", "status": "pending" }], "plan_from": 0, "plan_done": 3, "plan_total": 2 }),
            json!({ "worker": "w3", "plan": (0..13).map(|_| json!({ "step": "a", "status": "pending" })).collect::<Vec<_>>(), "plan_from": 0, "plan_done": 0, "plan_total": 13 }),
            json!({ "worker": "w4", "plan": [{ "step": "   ", "status": "pending" }], "plan_from": 0, "plan_done": 0, "plan_total": 1 }),
            json!({ "worker": "w5", "plan": [{ "step": long, "status": "pending" }], "plan_from": u64::MAX, "plan_done": 0, "plan_total": u64::MAX }),
        ];
        many.extend((0..40).map(|i| json!({ "worker": format!("x{i}") })));
        let mut c = json!({ "workers_progress": many });
        check(&mut c);
        let got = c["workers_progress"].as_array().unwrap();
        assert_eq!(got.len(), WORKERS_MAX, "at most eight");
        assert_eq!(got.iter().map(|g| g["worker"].as_str().unwrap()).collect::<Vec<_>>(), ["3d000002-0000-4000-8000-000000000002", "w1", "w2", "w3", "w4", "w5", "x0", "x1"], "no worker without a plain id");
        let g = &got[0];
        let line = g["last_line"].as_str().unwrap();
        assert!(line.chars().count() == LINE_MAX && !line.chars().any(|c| c.is_control() || c == '\u{202E}'), "{line}");
        assert_eq!((g["calls_turn"].clone(), g["calls_total"].clone(), g["calls_since"].clone(), g["turn_at"].clone(), g["turn_open"].clone(), g["heard_at"].clone(), g.get("evil"), g.get("plan")), (json!(0), json!(0), Value::Null, Value::Null, json!(false), json!(5), None, None), "a step in no state of the three: no plan");
        for (i, why) in [(1, "it begins past its end"), (2, "more done than there are"), (3, "thirteen steps"), (4, "a step without a text"), (5, "past 2^53")] { assert!(got[i].get("plan").is_none() && got[i].get("plan_total").is_none(), "{why}"); }
        // a cut step keeps its plan
        let mut c = json!({ "workers_progress": [{ "worker": "w6", "plan": [{ "step": long, "status": "pending" }], "plan_from": 0, "plan_done": 0, "plan_total": 1 }] });
        check(&mut c);
        assert_eq!(c["workers_progress"][0]["plan"][0]["step"].as_str().unwrap().chars().count(), STEP_MAX);
        // not a list: the context goes on without it; no field: as it came
        let mut c = json!({ "bot": {}, "workers_progress": { "w": 1 } });
        check(&mut c);
        assert_eq!(c, json!({ "bot": {} }));
        let mut c = json!({ "bot": {} });
        check(&mut c);
        assert_eq!(c, json!({ "bot": {} }));
    }

    /// One worker once, and counts that agree with the steps shown: the same worker named again is left out (an app keys its
    /// rows by it); a plan whose counts say fewer done than its steps show done, or fewer left than they show not done, is no
    /// plan. The marks agentd gives go on as they came, each only when it is so and where it means something: `plan_partial`
    /// with a plan, `plan_unread` with none, `turn_cut` with no turn open.
    #[test]
    fn one_worker_once_and_counts_that_agree_with_the_steps_shown() {
        const W2: &str = "3d000002-0000-4000-8000-000000000002";
        const W3: &str = "3d000003-0000-4000-8000-000000000003";
        let mut c = json!({ "workers_progress": std::iter::repeat_n(json!({ "worker": W2, "calls_turn": 1 }), 8).chain([json!({ "worker": W3 })]).collect::<Vec<_>>() });
        check(&mut c);
        assert_eq!(c["workers_progress"].as_array().unwrap().iter().map(|g| g["worker"].as_str().unwrap()).collect::<Vec<_>>(), [W2, W3], "once");
        let steps = |done: usize, open: usize| (0..done).map(|i| json!({ "step": format!("done {i}"), "status": "completed" })).chain((0..open).map(|i| json!({ "step": format!("open {i}"), "status": "pending" }))).collect::<Vec<_>>();
        let mut c = json!({ "workers_progress": [
            { "worker": "w1", "plan": steps(12, 0), "plan_from": 0, "plan_done": 0, "plan_total": 12 },
            { "worker": "w2", "plan": steps(1, 3), "plan_from": 0, "plan_done": 3, "plan_total": 4 },
            { "worker": "w3", "plan": steps(1, 3), "plan_from": 2, "plan_done": 3, "plan_total": 6 },
            { "worker": "w4", "plan": steps(1, 1), "plan_from": 0, "plan_done": 1, "plan_total": 2, "plan_partial": true, "plan_unread": true, "turn_open": false, "turn_cut": true },
            { "worker": "w5", "plan_unread": true, "plan_partial": true, "turn_open": true, "turn_cut": true },
            { "worker": "w6", "plan": steps(13, 0), "plan_from": 0, "plan_done": 13, "plan_total": 13, "plan_unread": true },
            { "worker": "w7", "plan_unread": "yes", "turn_cut": 1, "plan_partial": true }
        ] });
        check(&mut c);
        let g = c["workers_progress"].as_array().unwrap();
        assert!(g[0].get("plan").is_none() && g[0].get("plan_done").is_none(), "twelve shown done, “0 of 12”: no plan");
        assert!(g[1].get("plan").is_none(), "three shown not done, “3 of 4”: no plan");
        assert_eq!((g[2]["plan_from"].clone(), g[2]["plan_done"].clone(), g[2]["plan_total"].clone()), (json!(2), json!(3), json!(6)), "they agree");
        let marks = |g: &Value| ["plan_partial", "plan_unread", "turn_cut"].map(|k| g.get(k).cloned());
        assert_eq!(marks(&g[3]), [Some(json!(true)), None, Some(json!(true))]);
        assert_eq!(marks(&g[4]), [None, Some(json!(true)), None]);
        assert_eq!((g[5].get("plan"), marks(&g[5])), (None, [None, None, None]), "a plan left out is no plan unread");
        assert_eq!(marks(&g[6]), [None, None, None]);
        // the turn counted from the tail: without a turn, or not `true` — no mark
        let mut c = json!({ "workers_progress": [{ "worker": "w8", "turn_from_tail": true }, { "worker": "w9", "turn_at": 5, "turn_from_tail": "yes" }, { "worker": "w10", "turn_at": 5, "turn_from_tail": true }] });
        check(&mut c);
        assert_eq!(c["workers_progress"].as_array().unwrap().iter().map(|g| g.get("turn_from_tail").cloned()).collect::<Vec<_>>(), [None, None, Some(json!(true))]);
    }

    /// The light way: a snapshot frame of a workspace whose `progress_v` moved has the progress of its bots read, and the apps get
    /// a `bot_progress` frame for each bot of the workspace whose progress changed — checked as in the context; a bot of another
    /// workspace the answer names is not told. The same counter reads nothing; moves meanwhile — one read `EVERY` after the last,
    /// and no frame for what did not change; an adapter of before (no counter) — nothing at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_move_of_the_counter_tells_the_apps_where_the_workers_stand() {
        use axum::Json;
        const PILOT: &str = "a1b2c3d4e5f6";
        const OTHER: &str = "b1b2c3d4e5f6";
        // the reads the workspace took, when
        let reads: Arc<Mutex<Vec<Instant>>> = Arc::default();
        let answer = Arc::new(Mutex::new(Value::Null));
        let (r, a) = (reads.clone(), answer.clone());
        let router = axum::Router::new().route("/api/projects/{p}/bots/progress", axum::routing::get(move || { let (r, a) = (r.clone(), a.clone()); async move { r.lock().unwrap().push(Instant::now()); Json(a.lock().unwrap().clone()) } }));
        let n = || reads.lock().unwrap().len();
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([{ "id": PILOT, "workspace": "orbit-api", "name": "Pilot" }, { "id": OTHER, "workspace": "other-ws", "name": "Other" }])).unwrap();
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "sessions": [], "ptys": [] })]);
        let mut rx = app.hub.frames();
        let good = |line: &str| json!({ "worker": "3d000002-0000-4000-8000-000000000002", "last_line": line, "calls_turn": 1, "calls_total": 7, "calls_since": null, "turn_at": 1_795_000_000_000u64, "turn_open": true, "turn_end": null, "heard_at": 1_795_000_060_000u64 });
        *answer.lock().unwrap() = json!({ "v": 1, "at": 1_795_000_061_000u64, "bots": [{ "bot": PILOT, "workers_progress": [good("Rows so far: 120"), { "worker": "../../x", "calls_turn": 1 }] }, { "bot": OTHER, "workers_progress": [good("not yours")] }] });
        let snap = |v: Option<u64>| { let mut f = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": 3 }); if let Some(v) = v { f["progress_v"] = json!(v); } f.to_string() };
        let told = |rx: &mut tokio::sync::broadcast::Receiver<Value>| { let mut out = Vec::new(); while let Ok(f) = rx.try_recv() { if f["kind"] == "bot_progress" { out.push(f); } } out };
        let mut last = None;
        crate::hub::take_in(&app, "orbit-api", &snap(Some(1)), &mut last);
        let mut got = Vec::new();
        for _ in 0..200 { got.extend(told(&mut rx)); if !got.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!(got, [json!({ "kind": "bot_progress", "bot": PILOT, "workers_progress": [good("Rows so far: 120")], "at": 1_795_000_061_000u64 })], "the bot of this workspace, checked");
        assert_eq!(n(), 1);
        // the same counter — a frame of other lists too: nothing read
        crate::hub::take_in(&app, "orbit-api", &snap(Some(1)).replace("\"idle\"", "\"working\""), &mut last);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(n(), 1);
        // two moves at once: one read, `EVERY` after the last (the first one's own way there aside); nothing changed — no frame
        crate::hub::take_in(&app, "orbit-api", &snap(Some(2)), &mut None);
        crate::hub::take_in(&app, "orbit-api", &snap(Some(3)), &mut None);
        tokio::time::sleep(EVERY * 3).await;
        assert_eq!((n(), told(&mut rx)), (2, vec![]));
        let t = reads.lock().unwrap().clone();
        assert!(t[1] - t[0] >= EVERY - Duration::from_millis(50), "{:?}", t[1] - t[0]);
        // a change: told
        answer.lock().unwrap()["bots"][0]["workers_progress"] = json!([good("Rows so far: 240")]);
        crate::hub::take_in(&app, "orbit-api", &snap(Some(4)), &mut None);
        let mut got = Vec::new();
        for _ in 0..200 { got.extend(told(&mut rx)); if !got.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!(got.iter().map(|f| f["workers_progress"][0]["last_line"].clone()).collect::<Vec<_>>(), [json!("Rows so far: 240")]);
        // an adapter of before: no counter, nothing read
        let before = n();
        crate::hub::take_in(&app, "orbit-api", &snap(None), &mut None);
        tokio::time::sleep(EVERY * 2).await;
        assert_eq!(n(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A workspace whose counter moves, as `a_move_of_the_counter_tells_the_apps_where_the_workers_stand` has it: the bots, the
    /// reads of each workspace the core took (the answer of `answer`, or the core's refusal while `refuse`), the frame of a counter.
    async fn rig(answer: Arc<Mutex<Value>>, refuse: Arc<std::sync::atomic::AtomicBool>, fail: Arc<std::sync::atomic::AtomicUsize>) -> (Arc<App>, std::path::PathBuf, Arc<Mutex<Vec<String>>>) {
        use axum::Json;
        let reads: Arc<Mutex<Vec<String>>> = Arc::default();
        let r = reads.clone();
        let router = axum::Router::new().route("/api/projects/{p}/bots/progress", axum::routing::get(move |axum::extract::Path(p): axum::extract::Path<String>| { let (r, a, no, f) = (r.clone(), answer.clone(), refuse.clone(), fail.clone()); async move {
            r.lock().unwrap().push(p);
            if no.load(std::sync::atomic::Ordering::SeqCst) { return (axum::http::StatusCode::NOT_FOUND, Json(json!({ "error": "bot: not found — progress" }))) }
            let n = f.load(std::sync::atomic::Ordering::SeqCst);
            if n > 0 && f.compare_exchange(n, n - 1, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_ok() { return (axum::http::StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) }
            (axum::http::StatusCode::OK, Json(a.lock().unwrap().clone()))
        } }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot" }, { "id": "b1b2c3d4e5f6", "workspace": "other-ws", "name": "Other" }])).unwrap();
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "sessions": [], "ptys": [] }), json!({ "name": "other-ws", "status": "running", "sessions": [], "ptys": [] })]);
        (app, dir, reads)
    }
    fn snap(v: u64) -> String { json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": 3, "progress_v": v }).to_string() }
    fn told(rx: &mut tokio::sync::broadcast::Receiver<Value>, kind: &str) -> Vec<Value> { let mut out = Vec::new(); while let Ok(f) = rx.try_recv() { if f["kind"] == kind { out.push(f); } } out }
    fn worker(line: &str) -> Value { json!({ "worker": "3d000002-0000-4000-8000-000000000002", "last_line": line, "calls_turn": 1, "calls_total": 7, "calls_since": null, "turn_at": 1_795_000_000_000u64, "turn_open": true, "turn_end": null, "heard_at": 1_795_000_060_000u64 }) }

    /// With no app connected to the hub nothing is read: a move of the counter is kept for the first app to connect, which has the
    /// progress of each workspace whose counter moved since its last read read once, and told — and nothing of one whose counter
    /// did not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_progress_is_read_for_the_apps_alone() {
        let answer = Arc::new(Mutex::new(json!({ "v": 1, "at": 1_795_000_061_000u64, "bots": [{ "bot": "a1b2c3d4e5f6", "workers_progress": [worker("Rows so far: 120")] }, { "bot": "b1b2c3d4e5f6", "workers_progress": [worker("other")] }] })));
        let (app, dir, reads) = rig(answer, Arc::default(), Arc::default()).await;
        // an app is there: a move of the other workspace's counter is read
        let rx = app.hub.frames();
        crate::hub::take_in(&app, "other-ws", &snap(1), &mut None);
        for _ in 0..200 { if reads.lock().unwrap().len() == 1 { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        tokio::time::sleep(EVERY).await;
        // no app any more: a move of this workspace's counter reads nothing
        drop(rx);
        assert_eq!(app.hub.clients(), 0);
        crate::hub::take_in(&app, "orbit-api", &snap(1), &mut None);
        crate::hub::take_in(&app, "other-ws", &snap(1), &mut None);
        tokio::time::sleep(EVERY * 2).await;
        assert_eq!(*reads.lock().unwrap(), ["other-ws"]);
        // the first app connects: this workspace read once, and told; the other's counter did not move since its read
        let mut rx = app.hub.frames();
        on_client(&app);
        let mut got = Vec::new();
        for _ in 0..200 { got.extend(told(&mut rx, "bot_progress")); if !got.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        tokio::time::sleep(EVERY * 2).await;
        assert_eq!((reads.lock().unwrap().clone(), got.iter().map(|f| f["bot"].clone()).collect::<Vec<_>>()), (vec!["other-ws".to_string(), "orbit-api".to_string()], vec![json!("a1b2c3d4e5f6")]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A core that does not pass the route of the progress (a core of before, the adapter and the service new) is said in the
    /// record of the workspace — `progress: false`, in the hub's snapshot at once, the apps given it anew —: no frames will come,
    /// and they read the context as they did. A read that goes, once the core passes it, takes the word off. A read that fails is
    /// tried once more, `EVERY` later: the last move is told.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_core_that_does_not_pass_the_route_is_said_in_the_record() {
        let answer = Arc::new(Mutex::new(json!({ "v": 1, "at": 1_795_000_061_000u64, "bots": [{ "bot": "a1b2c3d4e5f6", "workers_progress": [worker("Rows so far: 120")] }] })));
        let (refuse, fail) = (Arc::new(std::sync::atomic::AtomicBool::new(true)), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let (app, dir, reads) = rig(answer.clone(), refuse.clone(), fail.clone()).await;
        let mut rx = app.hub.frames();
        assert_eq!(followed(&app, "orbit-api"), Value::Null, "nothing against it yet");
        crate::hub::take_in(&app, "orbit-api", &snap(1), &mut None);
        for _ in 0..200 { if followed(&app, "orbit-api") == json!(false) { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!((followed(&app, "orbit-api"), app.hub.snapshot()["projects"][0]["progress"].clone()), (json!(false), json!(false)));
        assert!(told(&mut rx, "workspaces").iter().any(|f| f["projects"][0]["progress"] == json!(false)), "the apps have it anew");
        // not asked again meanwhile
        crate::hub::take_in(&app, "orbit-api", &snap(2), &mut None);
        tokio::time::sleep(EVERY * 2).await;
        assert_eq!(reads.lock().unwrap().len(), 1);
        // the core is updated (and its pause over): a move reads, the word goes
        refuse.store(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(w) = app.bots.progress.per.lock().unwrap().get_mut("orbit-api") { w.off_until = None; }
        crate::hub::take_in(&app, "orbit-api", &snap(3), &mut None);
        for _ in 0..200 { if followed(&app, "orbit-api").is_null() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!((followed(&app, "orbit-api"), app.hub.snapshot()["projects"][0]["progress"].clone()), (Value::Null, Value::Null));
        // a read that fails (the core's 502 here) is tried once more, `EVERY` later — and told
        tokio::time::sleep(EVERY).await;
        let _ = told(&mut rx, "bot_progress");
        let n = reads.lock().unwrap().len();
        *answer.lock().unwrap() = json!({ "v": 1, "at": 1_795_000_062_000u64, "bots": [{ "bot": "a1b2c3d4e5f6", "workers_progress": [worker("Rows so far: 240")] }] });
        fail.store(1, std::sync::atomic::Ordering::SeqCst);
        crate::hub::take_in(&app, "orbit-api", &snap(4), &mut None);
        let mut got = Vec::new();
        for _ in 0..300 { got.extend(told(&mut rx, "bot_progress")); if !got.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!((reads.lock().unwrap().len() - n, got.iter().map(|f| f["workers_progress"][0]["last_line"].clone()).collect::<Vec<_>>()), (2, vec![json!("Rows so far: 240")]));
        let _ = std::fs::remove_dir_all(dir);
    }
}
