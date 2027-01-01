//! The routes of the workflows. Here a body is read by hand and refused in JSON, the rows of flows.rs become what the page reads, and the words of the
//! owner go to the engine (flowrun.rs), which decides. Nothing here changes a run by itself.
use crate::botinbox::Said;
use crate::flowrun::{self, Began, Held, How};
use crate::flows::{self, Around, Flow, Row, Run};
use crate::flowtext::{self, About};
use crate::{App, routines};
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use cloudos_shared::flow::{self, Graph, Kind, Problem};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type R = Result<Json<Value>, Said>;
type Body = Result<Json<Value>, JsonRejection>;
/// The names in the path of a request. One that does not read names nothing that is there — said in JSON as every refusal, not in the plain text of axum.
pub struct At<T>(pub T);
impl<S: Send + Sync, T: serde::de::DeserializeOwned + Send> FromRequestParts<S> for At<T> {
    type Rejection = Said;
    async fn from_request_parts(p: &mut axum::http::request::Parts, s: &S) -> Result<Self, Said> { Path::<T>::from_request_parts(p, s).await.map(|Path(x)| At(x)).map_err(|_| gone()) }
}

/// The longest body of a route that takes a scheme: a million characters of Russian are two megabytes, and JSON may escape them.
pub const BODY_MAX: usize = 4 << 20;
const PREVIEW: usize = 300;
const CARD: usize = 600;
const USD_MAX: f64 = 100_000.0;

fn now() -> i64 { chrono::Utc::now().timestamp() }

// ---------- refusals ----------

fn no(code: StatusCode, why: &str, words: impl Into<crate::i18n::Said>, more: Value) -> Said {
    let mut v = crate::i18n::body(&words.into()); v["why"] = json!(why);
    if let Some(m) = more.as_object() { for (k, x) in m { v[k.as_str()] = x.clone(); } }
    Said(code, v)
}
fn bad(field: &str, step: Option<&str>) -> Said { no(StatusCode::BAD_REQUEST, "body", said!("The server did not take this change. Reload the page and try again"), match step { Some(s) => json!({ "field": field, "step": s }), None => json!({ "field": field }) }) }
/// (the phrases of a check are too many, or one of them is too long: `max` tells which)
fn long(field: &str, step: Option<&str>, max: usize) -> Said { let mut m = json!({ "field": field, "max": max }); if let Some(s) = step { m["step"] = json!(s); } no(StatusCode::BAD_REQUEST, "too_long", if (field, max) == ("words", flow::WORDS_MAX) { said!("Too many: {max} phrases at most") } else { said!("Too long: {max} characters at most") }, m) }
fn gone() -> Said { no(StatusCode::NOT_FOUND, "gone", said!("This workflow or run is gone. Go back to the list"), json!({})) }
fn store(e: anyhow::Error) -> Said { tracing::warn!("workflow: {e:#}"); no(StatusCode::INTERNAL_SERVER_ERROR, "store", said!("The server could not write the change. Try again; if it does not help, check the disk space"), json!({})) }
fn unread(e: anyhow::Error) -> Said { tracing::warn!("workflow: {e:#}"); no(StatusCode::INTERNAL_SERVER_ERROR, "unread", said!("The server could not read the workflow. Try again in a minute"), json!({})) }
fn body_of(b: Body) -> Result<Value, Said> { match b { Ok(Json(v)) if v.is_object() => Ok(v), _ => Err(bad("body", None)) } }

// ---------- what the page reads ----------

fn usd(x: f64) -> f64 { (x * 10_000.0).round() / 10_000.0 }
fn step_ref(g: &Graph, i: usize) -> Value { let s = &g.steps[i]; json!({ "id": s.id, "name": s.name, "kind": flows::kind_word(&s.kind) }) }
/// (with the step's name and kind: the list has no scheme to find them in)
fn problem(g: &Graph, p: &Problem) -> Value { let s = p.step.map(|i| &g.steps[i]); json!({ "step": s.map(|s| s.id.as_str()).unwrap_or(""), "name": s.map(|s| s.name.as_str()).unwrap_or(""), "kind": s.map(|s| flows::kind_word(&s.kind)).unwrap_or(""), "code": p.code, "holds": p.holds.word() }) }
fn problem_of_all(code: &str) -> Value { json!({ "step": "", "name": "", "kind": "", "code": code, "holds": "start" }) }

/// A run at the moment `at`. `ws` — its workspace; `g` — the scheme it ran with; a skipped one has none, and keeps the step its reason is about itself. (Not under the lock of the store: `flowrun::worked` asks the hub.)
fn run_json(app: &App, ws: &str, r: &Run, g: Option<&Graph>, rows: &[Row], at: i64) -> Value {
    let (state, by) = match (r.state.as_str(), g) {
        ("open" | "failed", Some(g)) => { let (s, i) = flowrun::state_of(g, rows); (flows::state_word(s), i) }
        ("open", None) => ("failed", None),
        (s, _) => (s, None),
    };
    let about = if matches!(state, "skipped" | "stopped") && !r.step.is_empty() { Some(json!({ "id": r.step, "name": r.step_name, "kind": r.step_kind })) } else { by.zip(g).map(|(i, g)| step_ref(g, i)) };
    let row = by.and_then(|i| rows.iter().rfind(|x| Some(x.step.as_str()) == g.map(|g| g.steps[i].id.as_str())));
    let (why, error) = match row { Some(x) => (x.why.clone(), x.error.clone()), None => (r.why.clone(), String::new()) };
    json!({ "n": r.n, "rev": r.rev, "how": r.how, "what": serde_json::from_str::<Value>(&r.what).unwrap_or(Value::Null), "state": state, "why": why, "error": error, "step": about, "open": r.state == "open",
        "started_at": r.started_at, "since": row.map(|x| x.since).or(r.ended_at).unwrap_or(r.started_at), "worked_s": rows.iter().map(|x| flowrun::worked(app, ws, &r.flow, r.n, x, at)).sum::<i64>(),
        "cost_usd": usd(rows.iter().map(|x| x.cost_usd).sum()), "approx": rows.iter().any(|x| x.approx), "unpriced": rows.iter().any(|x| x.unpriced) })
}
/// The text of a step "Send" is its answer once it has gone: the row has it before that, for whoever asks the queue.
fn not_gone(g: &Graph, r: &Row) -> bool { r.state != "done" && matches!(g.at(&r.step).map(|i| &g.steps[i].kind), Some(Kind::Send { .. })) }
/// The steps the run has come to, by the newest try of each, in the order of the scheme, at the moment `at`. `tops` — the beginnings of the answers.
fn steps_json(app: &App, h: &Held, tops: &HashMap<(String, i64), String>, at: i64) -> Vec<Value> {
    h.g.steps.iter().filter_map(|s| h.rows.iter().rfind(|r| r.step == s.id).filter(|r| r.state != "returned")).map(|r| step_json(app, h, r, tops, at)).collect()
}
/// A step in the round of its try `r`: what it did and cost there. `old` — its circle is in a later round by now, in which its turn has not come yet.
fn step_json(app: &App, h: &Held, r: &Row, tops: &HashMap<(String, i64), String>, at: i64) -> Value {
    let day = routines::day_start(routines::owner_tz(app), chrono::Utc::now());
    let all = || h.rows.iter().filter(|x| x.step == r.step && x.lap == r.lap);
    let (open, kind) = (h.run.state == "open", h.g.at(&r.step).map(|i| &h.g.steps[i].kind));
    let money = (r.why == "money" && open).then(|| flowrun::money_of(app, h, day)).flatten();
    let rounds = (r.state == "waiting" && r.why == flowrun::ROUNDS && open).then(|| flowrun::closes(&h.g, r)).flatten().map(|k| rounds_json(&flowrun::ring(&h.run, &h.g, &h.rows, k)));
    let laps = h.rows.iter().filter(|x| x.step == r.step && x.state != "returned").map(|x| x.lap.as_str()).collect::<std::collections::HashSet<_>>().len();
    json!({ "id": r.step, "state": r.state, "why": r.why, "error": r.error, "attempt": flowrun::try_of(&h.rows, r), "since": r.since, "next_at": r.next_at, "worked_s": flowrun::worked(app, &h.f.workspace, &h.f.id, h.run.n, r, at),
        "cost_usd": usd(all().map(|x| x.cost_usd).sum()), "approx": all().any(|x| x.approx), "unpriced": all().any(|x| x.unpriced), "exit": if matches!(kind, Some(Kind::Condition { .. })) { r.exit.as_str() } else { "" },
        "chat": r.chat, "preview": tops.get(&(r.step.clone(), r.attempt)).filter(|_| !not_gone(&h.g, r)).cloned().unwrap_or_default(), "can": if open { flowrun::can(h, r) } else { vec![] }, "money": money.map(money_json),
        "round": r.round, "lap": r.lap, "old": !h.is_now(r), "laps": laps, "rounds": rounds })
}
/// The rounds that are used up: how many there were, of how many; what holds them (`rounds` — the number of the circle, `steps` — the steps all circles of the run may take together, so many by now); how many one press adds.
fn rounds_json(r: &flowrun::Ring) -> Value { let steps = match r.used { Some(flow::Used::Steps(n)) => n, _ => 0 }; json!({ "round": r.round, "max": r.max, "of": if steps > 0 { "steps" } else { "rounds" }, "steps": steps, "add": r.add }) }
/// The circles of a run: where each of them stands. `over` — its last round is behind it.
fn circles_json(h: &Held) -> Vec<Value> {
    (0..h.g.circles.len()).map(|k| { let (c, r) = (&h.g.circles[k], flowrun::ring(&h.run, &h.g, &h.rows, k)); json!({ "from": h.g.steps[c.from].id, "to": h.g.steps[c.to].id, "exit": c.exit.word(), "round": r.round, "max": r.max, "waits": r.waits && h.run.state == "open", "over": r.over }) }).collect()
}
fn money_json(m: flow::Money) -> Value { json!({ "of": if m.day { "day" } else { "run" }, "spent_usd": usd(m.spent), "limit_usd": usd(m.limit), "add_usd": usd(m.add) }) }

/// A run as the store has it: its workflow, its tries, the beginnings of their answers.
type Whole = (Flow, Run, Vec<Row>, HashMap<(String, i64), String>);
fn whole_run(app: &App, id: &str, n: i64) -> Result<Whole, Said> {
    app.store.read(|c| {
        let (Some(f), Some(run)) = (flows::flow_of(c, id)?, flows::run_of(c, id, n)?) else { return Ok(None) };
        let mut st = c.prepare("SELECT step, attempt, substr(answer, 1, ?3) FROM flow_steps WHERE flow = ?1 AND run = ?2 AND answer != ''")?;
        let tops = st.query_map(params![id, n, PREVIEW as i64], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?.collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(Some((f, run, flows::rows_of(c, id, n)?, tops)))
    }).map_err(unread)?.ok_or_else(gone)
}
/// A run with its scheme and its steps (`RunOpen`).
fn run_open(app: &App, id: &str, n: i64) -> Result<Value, Said> {
    let (f, run, rows, tops) = whole_run(app, id, n)?;
    let of_run = serde_json::from_str::<Value>(&run.graph).ok();
    let g = flows::read_graph(&run.graph).ok();
    let at = now(); let about = run_json(app, &f.workspace, &run, g.as_ref(), &rows, at);
    let (steps, circles) = match g { Some(g) => { let h = Held { f, run, g, rows }; (steps_json(app, &h, &tops, at), circles_json(&h)) } None => (vec![], vec![]) };
    Ok(json!({ "run": about, "graph": of_run, "steps": steps, "circles": circles }))
}

/// All that stands in the way of a workflow now. `g` — its scheme; None — it does not read.
fn in_the_way(app: &App, f: &Flow, g: Option<&Graph>, a: &Around) -> Vec<Value> {
    match g {
        Some(g) => flows::problems_of(app, f, g, a).iter().map(|p| problem(g, p)).collect(),
        None => (app.hub.loaded() && !app.hub.known(&f.workspace)).then_some("workspace_gone").into_iter().chain(["unreadable"]).map(problem_of_all).collect(),
    }
}
/// A workflow as the list has it (`FlowRow`), and with its scheme (`Flow`).
fn flow_json(app: &App, f: &Flow, a: &Around, whole: bool) -> Value {
    let g = flows::read_graph(&f.graph).ok();
    let (how, cron) = match g.as_ref().map(|g| &g.steps[g.start()].kind) { Some(Kind::Start { how, cron, .. }) => (how.as_str(), cron.as_str()), _ => ("manual", "") };
    let by_clock = how == "schedule";
    let next = if f.enabled && by_clock { routines::Cron::parse(cron).and_then(|c| c.next_after(routines::owner_tz(app), chrono::Utc::now())).map(|t| t.timestamp()) } else { None };
    let (last, runs) = app.store.read(|c| {
        let (open, newest): (Option<i64>, i64) = c.query_row("SELECT (SELECT n FROM flow_runs WHERE flow = ?1 AND state = 'open'), COALESCE((SELECT MAX(n) FROM flow_runs WHERE flow = ?1), 0)", params![f.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let Some(r) = flows::run_of(c, &f.id, open.unwrap_or(newest))? else { return Ok((None, 0)) };
        let rows = flows::rows_of(c, &f.id, r.n)?;
        Ok((Some((r, rows)), newest))
    }).unwrap_or((None, 0));
    let last = last.map(|(r, rows)| run_json(app, &f.workspace, &r, flows::read_graph(&r.graph).ok().as_ref(), &rows, now()));
    // (by hand nothing starts by itself, whatever a record says whose scheme does not read)
    let mut v = json!({ "id": f.id, "workspace": f.workspace, "dir": f.dir, "name": f.name, "rev": f.rev, "start": start_json(f, how, cron), "hook": if f.token.is_empty() { Value::Null } else { json!({ "token": f.token, "signed": f.signed }) },
        "enabled": f.enabled && how != "manual", "next_at": next, "limit_run_usd": f.limit_run_usd, "limit_day_usd": f.limit_day_usd, "problems": in_the_way(app, f, g.as_ref(), a), "runs": runs, "last": last, "updated_at": f.updated_at });
    if whole { v["graph"] = if g.is_some() { serde_json::from_str(&f.graph).unwrap_or(Value::Null) } else { Value::Null }; }
    v
}
/// How a workflow starts; of a start by an event or an address, what was seen of its events (`heard`): when it last started something, by what; the last event, and why it has started nothing yet; what keeps the looks from seeing anything.
fn start_json(f: &Flow, how: &str, cron: &str) -> Value {
    let w: Value = serde_json::from_str(&f.watch).unwrap_or(Value::Null);
    let s = crate::flowstart::signal_of(&f.signal);
    let heard = matches!(how, "event" | "webhook").then(|| json!({ "started_at": s.began.map(|b| b.0), "run": s.began.map(|b| b.1).unwrap_or(0), "by": s.by, "at": s.at, "what": s.what, "why": s.why, "next_at": s.next_at, "look": if f.enabled { s.look.as_str() } else { "" } }));
    json!({ "how": how, "cron": cron, "on": w["on"].as_str().unwrap_or(""), "gap": w["gap"].as_i64().unwrap_or(0), "heard": heard })
}
fn flow_by(app: &App, id: &str) -> Result<Flow, Said> { app.store.read(|c| flows::flow_of(c, id)).map_err(unread)?.ok_or_else(gone) }
async fn whole(app: &App, f: &Flow) -> Value { let a = flows::around(app, &f.workspace, false).await; flow_json(app, f, &a, true) }

// ---------- the workflows ----------

pub async fn list(State(app): State<Arc<App>>) -> R {
    let all = app.store.read(flows::all_flows).map_err(unread)?;
    let mut places: Vec<&str> = all.iter().map(|f| f.workspace.as_str()).collect(); places.sort_unstable(); places.dedup();
    // (each asked at most once a minute and for two seconds: together no longer than one)
    let around: HashMap<&str, Around> = futures_util::future::join_all(places.into_iter().map(|w| { let app = &app; async move { (w, flows::around(app, w, false).await) } })).await.into_iter().collect();
    let none = Around::default();
    let (tz, at) = (routines::owner_tz(&app), chrono::Utc::now());
    let rights: serde_json::Map<String, Value> = flow::RIGHTS.iter().map(|(e, ask, auto)| (e.to_string(), json!({ "ask": ask.1.word(), "auto": auto.1.word() }))).collect();
    Ok(Json(json!({ "flows": all.iter().map(|f| flow_json(&app, f, around.get(f.workspace.as_str()).unwrap_or(&none), false)).collect::<Vec<_>>(), "rights": rights, "now": at.timestamp(),
        "timezone": tz.map(|z| z.name().to_string()), "utc_offsets": routines::zone_offsets(tz, at) })))
}
pub async fn get(State(app): State<Arc<App>>, At(id): At<String>) -> R { let f = flow_by(&app, &id)?; Ok(Json(whole(&app, &f).await)) }

/// The fields of a body that are there, checked; into `f`, whose `graph` is what the store has.
fn take_fields(b: &Value, f: &mut Flow) -> Result<(), Said> {
    // (one that is there has its type: null does not stand for a field that is left out)
    let text = |k: &str, max: usize| -> Result<Option<String>, Said> { match b.get(k) { None => Ok(None), Some(Value::String(s)) if s.chars().nth(max).is_some() => Err(long(k, None, max)), Some(Value::String(s)) => Ok(Some(s.clone())), Some(_) => Err(bad(k, None)) } };
    if let Some(name) = text("name", flow::NAME_MAX)? { let name = name.split_whitespace().collect::<Vec<_>>().join(" "); if name.is_empty() { return Err(bad("name", None)) } f.name = name; }
    if let Some(dir) = text("dir", flow::DIR_MAX)? { f.dir = routines::clean_place(&dir).map_err(|_| bad("dir", None))?; }
    for (k, to) in [("limit_run_usd", &mut f.limit_run_usd), ("limit_day_usd", &mut f.limit_day_usd)] {
        // (0 is no limit: a sum that would be rounded to it is refused, not taken for that)
        if let Some(v) = b.get(k) { *to = v.as_f64().filter(|x| (0.0..=USD_MAX).contains(x) && (*x == 0.0 || usd(*x) > 0.0)).map(usd).ok_or_else(|| bad(k, None))?; }
    }
    if let Some(e) = b.get("enabled") { f.enabled = e.as_bool().ok_or_else(|| bad("enabled", None))?; }
    if let Some(g) = b.get("graph") {
        let t = g.to_string();
        if t.chars().nth(flows::GRAPH_MAX).is_some() { return Err(long("graph", None, flows::GRAPH_MAX)) }
        let read = flows::graph_of(g).map_err(|e| { tracing::info!("workflow {}: the scheme was not accepted: {e}", f.id); no(StatusCode::BAD_REQUEST, "graph", said!("The server did not take this change. Reload the page and try again"), json!({})) })?;
        if let Some((i, field, max)) = flow::too_long(&read) { return Err(long(field, Some(&read.steps[i].id), max)) }
        // (no page draws more rounds than that: only the copy of a run has them)
        if read.circles.iter().any(|c| c.max > flow::ROUNDS_MAX) { return Err(no(StatusCode::BAD_REQUEST, "graph", said!("The server did not take this change. Reload the page and try again"), json!({}))) }
        f.graph = t;
    }
    Ok(())
}
/// `cron` and `enabled` follow the scheme: the loop reads the schedules without it, and by hand nothing starts by itself.
fn follow(f: &mut Flow) {
    if let Ok(g) = flows::read_graph(&f.graph) {
        let Kind::Start { how, cron, watch } = &g.steps[g.start()].kind else { return };
        f.enabled &= how != "manual";
        f.cron = if how == "schedule" { cron.trim().to_string() } else { String::new() };
        f.watch = if how == "event" { crate::flowstart::watch_json(watch) } else { String::new() };
        if how == "webhook" && f.token.is_empty() { f.token = crate::flowstart::new_token(); }
    }
}

pub async fn create(State(app): State<Arc<App>>, b: Body) -> R {
    let b = body_of(b)?;
    let at = now();
    let mut f = Flow { id: format!("fl_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]), rev: 1, updated_at: at, ..Default::default() };
    f.workspace = b.get("workspace").and_then(|w| w.as_str()).filter(|w| crate::bots::valid_workspace(w)).ok_or_else(|| bad("workspace", None))?.to_string();
    for k in ["dir", "graph"] { if b.get(k).is_none() { return Err(bad(k, None)) } }
    take_fields(&b, &mut f)?;
    if f.name.is_empty() { return Err(bad("name", None)) }
    f.enabled = false;
    follow(&mut f);
    if !flows::insert_flow(&app, &f).map_err(store)? { return Err(no(StatusCode::CONFLICT, "many", said!("There are {} workflows already. Delete one you do not need", flows::FLOWS_MAX), json!({}))) }
    app.hub.flow_changed(&f.id, f.rev, None);
    Ok(Json(whole(&app, &f).await))
}
pub async fn save(State(app): State<Arc<App>>, At(id): At<String>, b: Body) -> R {
    let b = body_of(b)?;
    let rev = b.get("rev").and_then(|r| r.as_i64()).ok_or_else(|| bad("rev", None))?;
    let was = flow_by(&app, &id)?;
    let other = |f: Flow| { let app = app.clone(); async move { no(StatusCode::CONFLICT, "rev", said!("The scheme was changed on another device"), json!({ "flow": whole(&app, &f).await })) } };
    if was.rev != rev { return Err(other(was).await) }
    if b.get("graph").is_some() && flows::read_graph(&was.graph).is_err() { return Err(no(StatusCode::CONFLICT, "unreadable", flowtext::problem("unreadable", &About::default()), json!({}))) }
    let mut f = was.clone();
    take_fields(&b, &mut f)?;
    let at = now();
    follow(&mut f);
    if !f.same_as(&was) {
        (f.rev, f.updated_at) = (rev + 1, at);
        // a minute that has passed before the schedule was switched on or changed never starts a run
        let from = (f.enabled && (!was.enabled || was.cron != f.cron)).then(|| at.div_euclid(60));
        // (… nor an event of before; the folder of the project is where some of them are looked for)
        let anew = !f.watch.is_empty() && (f.enabled != was.enabled || f.watch != was.watch || f.dir != was.dir);
        if anew { let mut s = crate::flowstart::signal_of(&was.signal); (s.kept, s.at, s.next_at, s.what) = (None, None, None, Value::Null); s.why.clear(); s.look.clear(); f.signal = json!(s).to_string(); }
        // (saved by another device meanwhile: its scheme goes back with the refusal)
        if !flows::update_flow(&app, &f, rev, from, anew).map_err(store)? { return Err(other(flow_by(&app, &id)?).await) }
        app.hub.flow_changed(&id, f.rev, None);
        // (a run that waits for money, a schedule switched on)
        flowrun::wake(&app);
    }
    let a = flows::around(&app, &f.workspace, false).await;
    Ok(Json(flow_json(&app, &f, &a, false)))
}
pub async fn delete(State(app): State<Arc<App>>, At(id): At<String>) -> Result<StatusCode, Said> {
    let signed = flow_by(&app, &id).is_ok_and(|f| f.signed);
    if !flowrun::remove(&app, &id).map_err(store)? { return Err(gone()) }
    if signed { routines::drop_key(&app, &id).await; }
    Ok(StatusCode::NO_CONTENT)
}

// ---------- the web address ----------

/// A new address in place of the one there was: whoever has the old one starts nothing by it any more. (The first one is made with the start: `follow`.)
pub async fn hook_make(State(app): State<Arc<App>>, At(id): At<String>) -> R { hooked(&app, &id, "token = ?2", &crate::flowstart::new_token()).await }
/// A new signing key: shown this once, kept at the core. From now on the address takes a body only with its signature.
pub async fn hook_key(State(app): State<Arc<App>>, At(id): At<String>) -> R {
    flow_by(&app, &id)?;
    let key = routines::new_key(&app, &id).await.map_err(|crate::ApiError(code, w)| no(code, "key", w, json!({})))?;
    let f = hooked(&app, &id, "signed = ?2", &1).await?.0;
    Ok(Json(json!({ "flow": f, "signing_key": key })))
}
pub async fn hook_unsign(State(app): State<Arc<App>>, At(id): At<String>) -> R { let f = hooked(&app, &id, "signed = ?2", &0).await?; routines::drop_key(&app, &id).await; Ok(f) }
async fn hooked(app: &Arc<App>, id: &str, set: &str, to: &(dyn rusqlite::ToSql + Sync)) -> R {
    if app.store.tx(|c| Ok(c.execute(&format!("UPDATE flows SET {set}, rev = rev + 1 WHERE id = ?1"), &[&id as &dyn rusqlite::ToSql, &to])?)).map_err(store)? == 0 { return Err(gone()) }
    let f = flow_by(app, id)?;
    app.hub.flow_changed(id, f.rev, None);
    Ok(Json(whole(app, &f).await))
}

// ---------- the runs ----------

pub async fn start(State(app): State<Arc<App>>, At(id): At<String>, b: Body) -> R {
    let b = body_of(b)?;
    let key = b.get("key").and_then(|k| k.as_str()).filter(|k| (8..=64).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))).ok_or_else(|| bad("key", None))?;
    let f = flow_by(&app, &id)?;
    if !app.hub.loaded() { return Err(no(StatusCode::SERVICE_UNAVAILABLE, "not_ready", said!("The server has just started. Try again in a minute"), json!({}))) }
    let held = flows::in_the_way(&app, &id, false).await;
    match flowrun::start(&app, &id, How::Hand(key), held.as_ref().map(|h| (h.0.as_str(), h.1.as_str())), now()).map_err(store)? {
        Began::Run(n) => run_open(&app, &id, n).map(Json),
        Began::Open(n, true) => Err(no(StatusCode::CONFLICT, "waiting", said!("Run {n} is waiting for you. Answer it or stop it"), json!({ "n": n }))),
        Began::Open(n, false) => Err(no(StatusCode::CONFLICT, "running", said!("Run {n} is not finished yet. Wait for it or stop it"), json!({ "n": n }))),
        Began::Held(code, step) => Err(held_by(&app, &f, &code, &step).await),
        Began::Skipped(_) | Began::Nothing | Began::Queued(_) | Began::Full => Err(gone()),
    }
}
/// The owner's press refused by what stands in the way: `problems` with all of them, the stopped workspace, the day's money.
async fn held_by(app: &App, f: &Flow, code: &str, step: &str) -> Said {
    if code == "workspace_stopped" { return stopped(f) }
    if code == "spending" { return no(StatusCode::PAYMENT_REQUIRED, "spending", said!("The daily spending limit is used up. Raise it in Models or wait"), json!({})) }
    let a = flows::around(app, &f.workspace, false).await;
    problems(f, code, step, in_the_way(app, f, flows::read_graph(&f.graph).ok().as_ref(), &a))
}
fn problems(f: &Flow, code: &str, step: &str, list: Vec<Value>) -> Said {
    let g = flows::read_graph(&f.graph).ok();
    let at = g.as_ref().and_then(|g| g.at(step).map(|i| &g.steps[i]));
    let words = flowtext::problem(code, &About { workspace: &f.workspace, step: at.map(flows::name_of).unwrap_or(""), ..Default::default() });
    no(StatusCode::CONFLICT, "problems", said!("It cannot start: {}", small(&words)), json!({ "problems": list }))
}
fn small(s: &str) -> String { let mut c = s.chars(); c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default() }
fn stopped(f: &Flow) -> Said { no(StatusCode::CONFLICT, "workspace_stopped", said!("The workspace {} is stopped. Start it and try again", f.workspace), json!({})) }

pub async fn runs(State(app): State<Arc<App>>, At(id): At<String>, Query(q): Query<HashMap<String, String>>) -> R {
    let f = flow_by(&app, &id)?;
    let limit = q.get("limit").and_then(|l| l.parse::<i64>().ok()).unwrap_or(100).clamp(1, 100);
    let list = app.store.read(|c| flows::runs_of(c, "flow = ?1 ORDER BY n DESC LIMIT ?2", &[&id, &limit])?.into_iter().map(|r| { let rows = flows::rows_of(c, &id, r.n)?; Ok((r, rows)) }).collect::<anyhow::Result<Vec<_>>>()).map_err(unread)?;
    Ok(Json(json!({ "runs": list.iter().map(|(r, rows)| run_json(&app, &f.workspace, r, flows::read_graph(&r.graph).ok().as_ref(), rows, now())).collect::<Vec<_>>() })))
}
fn nth(n: &str) -> Result<i64, Said> { n.parse().map_err(|_| gone()) }
pub async fn run(State(app): State<Arc<App>>, At((id, n)): At<(String, String)>) -> R { run_open(&app, &id, nth(&n)?).map(Json) }
pub async fn stop(State(app): State<Arc<App>>, At((id, n)): At<(String, String)>) -> R { let n = nth(&n)?; flowrun::stop(&app, &id, n, now()).map_err(store)?; run_open(&app, &id, n).map(Json) }

/// The long texts of a step's last try, and what it did in the rounds before, the newest first; `?round=1` (`2.1` in a circle inside another) — of the last try of that round.
pub async fn step(State(app): State<Arc<App>>, At((id, n, step)): At<(String, String, String)>, Query(q): Query<HashMap<String, String>>) -> R {
    let n = nth(&n)?;
    let (f, run, rows, tops) = whole_run(&app, &id, n)?;
    let Ok(g) = flows::read_graph(&run.graph) else { return Err(gone()) };
    let h = Held { f, run, g, rows };
    let mut mine: Vec<&Row> = Vec::new();
    for r in h.rows.iter().rev().filter(|r| r.step == step && r.state != "returned") { if !mine.iter().any(|x| x.lap == r.lap) { mine.push(r); } }
    let r = match q.get("round") { None => mine.first(), Some(lap) => mine.iter().find(|r| r.lap == *lap) }.copied().ok_or_else(gone)?;
    let at = now();
    let row = step_json(&app, &h, r, &tops, at);
    let before: Vec<Value> = mine.iter().filter(|x| x.attempt < r.attempt).map(|x| step_json(&app, &h, x, &tops, at)).collect();
    let (came, remark, answer) = app.store.read(|c| {
        let (g, rows) = (&h.g, &h.rows);
        let Some(i) = g.at(&step) else { return Ok(None) };
        let came = came(c, &id, n, g, rows, i, r)?;
        let agent = matches!(g.steps[i].kind, Kind::Agent { .. });
        let shares = if agent { flow::shares(&came.iter().map(|x| x.1.chars().count()).collect::<Vec<_>>(), flow::INPUT_MAX) } else { vec![usize::MAX; came.len()] };
        let came: Vec<Value> = came.into_iter().zip(shares).map(|((w, t), max)| { let n = t.chars().count(); json!({ "from": step_ref(g, w), "text": if n > max { t.chars().take(max).collect() } else { t }, "cut": n.saturating_sub(max) }) }).collect();
        let answer = if not_gone(g, r) { json!({ "text": "", "cut": 0 }) } else { json!({ "text": flows::answer_of(c, &id, n, &step, r.attempt)?, "cut": r.cut }) };
        Ok(Some((came, r.remark.clone(), answer)))
    }).map_err(unread)?.ok_or_else(gone)?;
    Ok(Json(json!({ "step": row, "received": came, "remark": remark, "answer": answer, "before": before })))
}
/// The texts that came into a step: what its try took, or — it has not begun — what stands before it now; each by the step that wrote it.
fn came(c: &rusqlite::Connection, id: &str, n: i64, g: &Graph, rows: &[Row], i: usize, r: &Row) -> anyhow::Result<Vec<(usize, String)>> {
    let mut input: Vec<(String, i64)> = serde_json::from_str(&r.input).unwrap_or_default();
    if input.is_empty() { input = flowrun::input_of(g, rows, i); }
    let mut out = Vec::new();
    for (s, a) in input { if let Some(w) = g.at(&s) { let t = flows::answer_of(c, id, n, &s, a)?; if !t.is_empty() || rows.iter().any(|r| r.step == s && r.attempt == a && flowrun::reason(r) == flowrun::QUIET) { out.push((w, t)); } } }
    Ok(out)
}

pub async fn answer(State(app): State<Arc<App>>, At((id, n, step)): At<(String, String, String)>, b: Body) -> R {
    let (b, n) = (body_of(b)?, nth(&n)?);
    let what = b.get("do").and_then(|d| d.as_str()).filter(|d| ["allow", "return", "yes", "no", "again", "retry", "take", "more", "rounds", "go"].contains(d)).ok_or_else(|| bad("do", None))?;
    let since = b.get("since").and_then(|s| s.as_i64()).ok_or_else(|| bad("since", None))?;
    let text = b.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
    if text.chars().nth(flow::TEXT_MAX).is_some() { return Err(long("text", None, flow::TEXT_MAX)) }
    if what == "return" && text.is_empty() { return Err(bad("text", None)) }
    let sum = b.get("usd").and_then(|u| u.as_f64()).map(usd).unwrap_or(0.0);
    if what == "more" && !(sum > 0.0 && sum <= USD_MAX) { return Err(bad("usd", None)) }
    let f = flow_by(&app, &id)?;
    let late = || match run_open(&app, &id, n) { Ok(v) => no(StatusCode::CONFLICT, "late", said!("Already decided on another device, or the run is over. This is what there is now"), v), Err(e) => e };
    if what == "take" {
        return match flowrun::take(&app, &id, n, &step, since, now()).await {
            Ok(()) => run_open(&app, &id, n).map(Json),
            Err("late") => Err(late()),
            Err("workspace_stopped") => Err(stopped(&f)),
            Err("busy") => Err(no(StatusCode::CONFLICT, "busy", said!("The agent is still answering in the chat. Wait for the end and try again"), json!({}))),
            Err("nothing") => Err(no(StatusCode::CONFLICT, "nothing", said!("There is no answer of the agent in the chat. Come to an agreement with it first"), json!({}))),
            Err("unread") => Err(no(StatusCode::BAD_GATEWAY, "unread", said!("The journal of this chat cannot be read. Open the chat or retry the step"), json!({}))),
            Err("lost") => Err(no(StatusCode::CONFLICT, "lost", flowtext::fell("lost", &About::default()), json!({}))),
            Err(_) => Err(no(StatusCode::BAD_GATEWAY, "workspace_away", said!("The workspace {} does not answer. Try again in a minute", f.workspace), json!({}))),
        };
    }
    // "Retry" takes the step as it is in the scheme now, when it is sound there; one that is gone from it goes on by the copy of the run
    let mut settings: Option<Value> = None;
    if what == "retry" {
        let v: Value = serde_json::from_str(&f.graph).unwrap_or(Value::Null);
        settings = v.get("steps").and_then(|s| s.as_array()).and_then(|l| l.iter().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(step.as_str()))).cloned();
        let Some(run) = app.store.read(|c| flows::run_of(c, &id, n)).map_err(unread)? else { return Err(gone()) };
        let mut copy: Value = serde_json::from_str(&run.graph).unwrap_or(Value::Null);
        if let Some(s) = &settings { flows::put_step(&mut copy, s); }
        if let Ok(g) = flows::graph_of(&copy) {
            let a = flows::around(&app, &f.workspace, true).await;
            // (what has started the run is in its steps' hands: one that would not have started by itself with the rights it has now does not get it by the owner's press either)
            let strange = !matches!(run.how.as_str(), "manual" | "schedule");
            let held: Vec<Problem> = flows::problems_of(&app, &f, &g, &a).into_iter().filter(|p| (p.holds == flow::Holds::Start || strange && p.code == "unchecked") && p.step.map(|i| g.steps[i].id.as_str()) == Some(step.as_str())).collect();
            if let Some(p) = held.first() { return Err(problems(&Flow { graph: copy.to_string(), ..f.clone() }, p.code, &step, held.iter().map(|p| problem(&g, p)).collect())) }
        }
    }
    if !flowrun::answer(&app, &id, n, &step, what, since, text, sum, settings.as_ref(), now()).map_err(store)? { return Err(late()) }
    run_open(&app, &id, n).map(Json)
}

// ---------- "Inbox" ----------

/// The group `flows`: the steps that wait for the owner's word and the failed ones, of open runs; the longest waiting first.
pub fn cards(app: &App) -> Vec<Value> {
    let day = routines::day_start(routines::owner_tz(app), chrono::Utc::now());
    let mut out: Vec<Value> = Vec::new();
    for (id, n) in flowrun::open_runs(app) {
        let Some(h) = flowrun::load(app, &id, n) else { continue };
        for (i, r) in h.current() {
            // (a request for a permission, a question of a bot's stand here by themselves: api.rs `inbox_from`)
            let waits = r.state == "waiting" && !matches!(r.why.as_str(), "permission" | "question");
            if !waits && r.state != "failed" || !h.is_now(&r) { continue }
            let used_up = r.why == flowrun::ROUNDS;
            let question = match &h.g.steps[i].kind { Kind::Ask { question } | Kind::Condition { question, .. } if !used_up => question.as_str(), _ => "" };
            // the text he decides on: what came in, or the answer of the agent that was asked — whatever came of the question
            // (whether to go round once more he decides by what the last step has said)
            let own = used_up && h.g.steps[i].kind.speaks();
            let text = if own { app.store.read(|c| flows::answer_of(c, &id, n, &r.step, r.attempt)).unwrap_or_default() } else if waits && r.why != "money" { app.store.read(|c| came(c, &id, n, &h.g, &h.rows, i, &r)).unwrap_or_default().into_iter().map(|x| x.1).collect::<Vec<_>>().join("\n\n") } else { String::new() };
            let rounds = if used_up { flowrun::closes(&h.g, &r).map(|k| rounds_json(&flowrun::ring(&h.run, &h.g, &h.rows, k))) } else { None };
            out.push(json!({ "key": format!("{id}:{n}:{}:{}", r.step, r.since), "project": h.f.workspace, "flow": id, "name": h.f.name, "run": n, "step": step_ref(&h.g, i), "state": r.state, "why": r.why, "error": r.error,
                "question": question, "preview": text.chars().take(CARD).collect::<String>(), "whole": text.chars().nth(CARD).is_none(), "since": r.since, "can": flowrun::can(&h, &r),
                "money": (r.why == "money").then(|| flowrun::money_of(app, &h, day)).flatten().map(money_json), "rounds": rounds }));
        }
    }
    out.sort_by_key(|c| c["since"].as_i64().unwrap_or(0));
    out
}
