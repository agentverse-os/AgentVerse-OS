//! The real service for a browser: its whole router behind the gate of the panel, its hub and its loops — all that main.rs starts —, over the made-up core of
//! flowrig.rs, on a port of 127.0.0.1, with the page as it is built (`ui/dist`, read from the disk in a build of the tests). Nothing of it is in the program: this
//! is test code, and the one test here that serves is not run by itself.
//!
//!     cargo test --manifest-path agents/Cargo.toml -- --ignored --exact --nocapture flowrig::live::a_service_for_a_browser
//!
//! prints `FLOW RIG http://127.0.0.1:<port>` and goes on until `POST /quit`, or until nobody has asked it anything for `FLOW_RIG_IDLE` seconds (900).
//! On that address:
//!
//!     POST /worlds {workspaces?, engines?, accounts?, channels?, settings?, device?}   → {id, page}: a core, a store and a service of its own; `page` — the address of the app
//!     POST /worlds/{id} [act, …]                                                       → what came of it; 400 {error} — it could not be done
//!     DELETE /worlds/{id}
//!
//! The acts are listed at `act`. The owner's part — every press, every answer — is not here: that is what the browser is for. What stands in the world:
//!
//! - a workspace has chats of its own, a process for each, and an event socket like the adapter's: the hub hears of a chat the way it does in life;
//! - the made-up agents do nothing until they are told; what they are told waits until the step has given them its task;
//! - the service can be taken down in the middle of anything and brought up on the same store and the same port: every task of it dies where it stands, as at `systemctl restart`;
//! - its clock can be moved ahead (`clock`): what waits five minutes, or for three in the night, is not waited for. Nothing else of the process sees that.
use super::{info, router, Core};
use crate::{flowrun, flows, App};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// The clock of a world. The service asks the system for the time in a dozen places; here the system's answer (`clock_gettime`) is taken by this process itself and moved for the threads of one
/// world's service — for every other thread of the tests it is what it always was.
pub(crate) mod clock {
    use std::cell::Cell;
    use std::ffi::{c_char, c_int, c_void};
    use std::sync::atomic::{AtomicI64, AtomicPtr, Ordering};
    thread_local! { static AHEAD: Cell<Option<&'static AtomicI64>> = const { Cell::new(None) }; }
    /// From now on this thread is so many seconds ahead.
    pub fn of_this_thread(ahead: &'static AtomicI64) { AHEAD.with(|a| a.set(Some(ahead))); }
    #[repr(C)]
    pub struct Moment { secs: i64, nanos: i64 }
    extern "C" { fn dlsym(from: *mut c_void, name: *const c_char) -> *mut c_void; }
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    #[no_mangle]
    extern "C" fn clock_gettime(which: c_int, at: *mut Moment) -> c_int {
        let mut real = REAL.load(Ordering::Relaxed);
        // (-1, RTLD_NEXT: the one behind this very program, the C library's)
        if real.is_null() { real = unsafe { dlsym(-1isize as *mut c_void, c"clock_gettime".as_ptr()) }; REAL.store(real, Ordering::Relaxed); }
        let real: extern "C" fn(c_int, *mut Moment) -> c_int = unsafe { std::mem::transmute(real) };
        let r = real(which, at);
        // (0, CLOCK_REALTIME: the clock on the wall; what measures a length of time goes on as it does)
        if r == 0 && which == 0 { if let Ok(Some(a)) = AHEAD.try_with(Cell::get) { unsafe { (*at).secs += a.load(Ordering::Relaxed) } } }
        r
    }
}
fn wall() -> i64 { chrono::Utc::now().timestamp() }

/// A workspace: its chats (flowrig.rs `Core`, on an address of their own), how it stands in Coder's word, and a bell for whoever listens to its events.
struct Place { core: Arc<Core>, base: String, status: Mutex<String>, bell: watch::Sender<u64>, /// the chats that had a process when it went: the adapter comes back to them
    away: Mutex<Vec<String>>, /// when each event of a journal was seen first, ms
    stamps: Mutex<HashMap<(String, u64), i64>> }
impl Place {
    fn ring(&self) { self.bell.send_modify(|n| *n += 1); }
    fn runs(&self) -> bool { *self.status.lock().unwrap() == "running" }
    fn there(&self) -> bool { *self.status.lock().unwrap() != "gone" }
    fn leaves(&self) { *self.status.lock().unwrap() = "stopped".into(); self.core.down.store(true, Ordering::Relaxed); self.away.lock().unwrap().extend(self.core.away()); self.ring(); }
    fn returns(&self) { *self.status.lock().unwrap() = "running".into(); self.core.down.store(false, Ordering::Relaxed); for id in std::mem::take(&mut *self.away.lock().unwrap()) { self.core.back(&id); } self.ring(); }
    /// The record of a chat as the adapter gives it (agentd session.rs `Info`): what flowrig.rs says of it, and the fields the page draws.
    fn record(&self, id: &str, at: i64) -> Option<Value> {
        let all = self.core.chats.lock().unwrap(); let c = all.get(id)?; let mut v = info(id, c, self.core.clock.load(std::sync::atomic::Ordering::Relaxed)); let b = &c.body; let agent = b["agent"].as_str().unwrap_or("claude").to_string();
        let model = b["model"].as_str().filter(|m| !m.is_empty()).map(str::to_string).or_else(|| (c.turns > 0).then(|| (if agent == "codex" { "gpt-6.2-sol" } else { "claude-opus-5-5" }).to_string()));
        let said = c.events.iter().rfind(|e| e["kind"] == "assistant" && e["content"][0]["type"] == "text").and_then(|e| e["content"][0]["text"].as_str()).unwrap_or("").chars().take(300).collect::<String>();
        // (Claude Code names its price; of the others the tokens are known. A turn that was refused at once has cost nothing: flowrig.rs pays for those that were answered)
        let (named, t) = (agent == "claude", (c.cost * 4.0).round() as u64); let usage = json!({ "input": 1200 * t, "output": 800 * t, "cache_read": 9000 * t, "cache_create": 500 * t, "cost_usd": if named { c.cost } else { 0.0 }, "turns": c.turns });
        for (k, x) in [("agent", json!(agent)), ("cwd", b.get("cwd").cloned().filter(|c| c.is_string()).unwrap_or(json!("/home/coder"))), ("model", json!(model)), ("permission_mode", b["permission_mode"].clone()), ("account", b["account"].clone()), ("effort", b["effort"].clone()), ("pending", json!(c.pending.len())), ("last_text", json!(said)), ("updated_at", json!(self.seen(id, c.events.last().and_then(|e| e["seq"].as_u64()).unwrap_or(0), at) / 1000)), ("usage", usage)] { v[k] = x; }
        Some(v)
    }
    fn records(&self, at: i64) -> Vec<Value> { let ids: Vec<String> = self.core.chats.lock().unwrap().keys().filter(|id| !id.starts_with("was-")).cloned().collect(); ids.iter().filter_map(|id| self.record(id, at)).collect() }
    /// The journal of a chat behind `since`, each event with its moment.
    fn journal(&self, id: &str, since: u64, at: i64) -> Option<Vec<Value>> {
        let ev = self.core.chats.lock().unwrap().get(id)?.events.iter().filter(|e| e["seq"].as_u64().unwrap_or(0) > since).cloned().collect::<Vec<_>>();
        Some(ev.into_iter().map(|mut e| { e["ts"] = json!(self.seen(id, e["seq"].as_u64().unwrap_or(0), at)); e }).collect())
    }
    /// The moment of an event, ms: when it was seen first.
    fn seen(&self, id: &str, n: u64, at: i64) -> i64 { *self.stamps.lock().unwrap().entry((id.to_string(), n)).or_insert(at * 1000) }
}

struct World { dir: std::path::PathBuf, front: String, port: AtomicUsize, ahead: &'static AtomicI64, places: BTreeMap<String, Arc<Place>>,
    /// the service while it is up: its threads; and the App of it, which can be asked after it went down, too
    runs: Mutex<Option<tokio::runtime::Runtime>>, app: Mutex<Arc<App>>,
    /// what the devices were told, by services that are down by now; what came to the channels, and the status their receiver answers with
    told: Mutex<Vec<Value>>, got: Mutex<Vec<Value>>, answers: AtomicUsize,
    /// what the core says of the whole installation: accounts, budgets, models; one more at a change of a workspace, so that the hub looks at once (its question of every five seconds)
    says: Mutex<Value>, moved: AtomicUsize, asked: Mutex<Vec<String>> }
type W = State<Arc<World>>;
type Out = (StatusCode, Json<Value>);
fn no(code: u16, why: impl Into<String>) -> Out { (StatusCode::from_u16(code).unwrap(), Json(json!({ "error": why.into() }))) }
fn ok(v: Value) -> Out { (StatusCode::OK, Json(v)) }
const KEY: &str = "7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de";

impl World {
    async fn new(b: &Value) -> Result<Arc<World>, String> {
        let or = |k: &str, d: Value| b.get(k).cloned().filter(|v| !v.is_null()).unwrap_or(d);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?; let front = format!("http://{}", l.local_addr().unwrap());
        let titles = [("claude", "Claude Code"), ("codex", "Codex"), ("pi", "pi"), ("antigravity", "Antigravity"), ("omp", "Oh My Pi"), ("dsh", "DeepSeek Harness")];
        let has = or("engines", json!(["claude", "codex", "pi"])); let has: Vec<&str> = has.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let engines: Vec<Value> = titles.iter().map(|(id, title)| json!({ "id": id, "title": title, "protocol": id, "icon": id, "bin": id, "npm": [], "installed": has.contains(id), "path": null, "version": null, "missing": [], "login_hint": "", "model_flag": "--model", "bot": null, "worker": null })).collect();
        let mut places = BTreeMap::new();
        for (name, status) in or("workspaces", json!({ "orbit-api": "running" })).as_object().ok_or("workspaces: {name: status}")? {
            let core = Arc::new(Core::default()); *core.engines.lock().unwrap() = json!(engines); let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
            let base = format!("http://{}", at.local_addr().unwrap()); { let r = router(core.clone()); tokio::spawn(async move { axum::serve(at, r).await }); }
            let p = Arc::new(Place { core, base, status: Mutex::new("running".into()), bell: watch::channel(0).0, away: Default::default(), stamps: Default::default() }); if status != "running" { p.leaves(); *p.status.lock().unwrap() = status.as_str().unwrap_or("stopped").into(); }
            places.insert(name.clone(), p);
        }
        let (app, dir) = crate::ids::tests::app_at(front.clone()); std::fs::write(dir.join("internal.token"), KEY).unwrap();
        // (the panel login as it stands by itself: off; the gate knows it from its file, this core has no word for it)
        std::fs::write(dir.join(crate::panelgate::MODE_FILE), "off 1").unwrap();
        app.store.put_kv("settings", &or("settings", json!({ "timezone": "Europe/Berlin" }))).unwrap();
        app.store.put_kv("notify.channels", &or("channels", json!([{ "id": "ch_1", "kind": "webhook", "name": "Command", "enabled": true, "internal": true, "host": "127.0.0.1" }]))).unwrap();
        if or("device", json!(true)) != false { crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{front}/push/201"))).unwrap(); }
        let accounts = or("accounts", json!([{ "id": "claude-9f8e7d6c", "provider": "claude", "kind": "subscription", "label": "Personal Claude", "created_at": "2026-09-01T00:00:00Z", "env_keys": [], "files": [".credentials.json"] }, { "id": "codex-1a2b3c4d", "provider": "codex", "kind": "subscription", "label": "Personal ChatGPT", "created_at": "2026-09-01T00:00:00Z", "env_keys": [], "files": ["auth.json"] }]));
        let model = |id: &str, name: &str, by: &str, family: &str| json!({ "id": id, "name": name, "provider": by, "provider_title": by, "kind": "chat", "family": family, "context": 400000 });
        let models = or("models", json!([model("claude-fable-5-2", "Fable 5.2", "claude", "Claude Fable 5.2"), model("claude-opus-5-5", "Opus 5.5", "claude", "Claude Opus 5.5"), model("gpt-6.2-sol", "gpt-6.2-sol", "codex", "GPT 6.2"), model("kimi-k3", "Kimi K3", "kimi", "Kimi 3")]));
        let w = Arc::new(World { dir, front, port: Default::default(), ahead: Box::leak(Box::default()), places, runs: Default::default(), app: Mutex::new(app), told: Default::default(), got: Default::default(), answers: AtomicUsize::new(200), says: Mutex::new(json!({ "accounts": accounts, "models": models, "budgets": [] })), moved: Default::default(), asked: Default::default() });
        { let r = core_of(w.clone()); tokio::spawn(async move { axum::serve(l, r).await }); }
        w.up().await?; Ok(w)
    }
    fn now(&self) -> i64 { wall() + self.ahead.load(Ordering::Relaxed) }
    fn app(&self) -> Arc<App> { self.app.lock().unwrap().clone() }
    fn place(&self, name: &str) -> Result<Arc<Place>, String> { self.places.get(name).cloned().ok_or(format!("no such workspace: {name}")) }

    /// The service begins, over the store as it is: what main.rs does, in threads of its own.
    async fn up(self: &Arc<Self>) -> Result<(), String> {
        let w = self.clone();
        tokio::task::spawn_blocking(move || {
            if w.runs.lock().unwrap().is_some() { return Err("the service is up".to_string()) }
            let app = crate::ids::tests::reopen(&w.app()); *app.channels.key_file.lock().unwrap() = w.dir.join("internal.token"); let ahead = w.ahead;
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().on_thread_start(move || clock::of_this_thread(ahead)).build().map_err(|e| e.to_string())?;
            let (a, port) = (app.clone(), w.port.load(Ordering::Relaxed) as u16);
            let port = rt.block_on(async move {
                let end = Instant::now() + Duration::from_secs(10);
                let l = loop { match tokio::net::TcpListener::bind(("127.0.0.1", port)).await { Ok(l) => break l, Err(e) if Instant::now() > end => return Err(format!("the port {port}: {e}")), Err(_) => tokio::time::sleep(Duration::from_millis(20)).await } };
                let port = l.local_addr().unwrap().port();
                crate::csp::start(&a); flowrun::serve(&a);
                crate::routines::start(a.clone()); crate::hub::start(a.clone()); crate::channels::start(a.clone()); crate::bots::start(a.clone()); crate::botsleep::start(a.clone()); crate::mcprelay::start(a.clone()); crate::botinbox::start(a.clone()); crate::botwake::start(a.clone());
                // (as the edge brings a browser to it: main.rs serves its socket so)
                let gate = Arc::new(crate::panelgate::Gate::new(&a.data)); let r = crate::panelgate::socket(crate::routes(a.clone()), &a, &gate); tokio::spawn(async move { axum::serve(l, r).await }); Ok(port)
            });
            w.port.store(port? as usize, Ordering::Relaxed); *w.app.lock().unwrap() = app; *w.runs.lock().unwrap() = Some(rt); Ok(())
        }).await.map_err(|e| e.to_string())?
    }
    /// It is gone where it stands: every task of it dies at its next breath, its sockets close, its memory goes. The store and the core stay.
    async fn down(self: &Arc<Self>) {
        let w = self.clone();
        let _ = tokio::task::spawn_blocking(move || { let rt = w.runs.lock().unwrap().take(); if let Some(rt) = rt { rt.shutdown_timeout(Duration::from_secs(5)); } let app = w.app(); let sent = std::mem::take(&mut *app.push.sent.lock().unwrap()); w.told.lock().unwrap().extend(sent); }).await;
    }

    /// The newest try of a step in the run of a workflow that goes, or in its newest one, and the workspace of it.
    fn row(&self, flow: &str, step: &str) -> Option<(Arc<Place>, flows::Row)> {
        let (ws, rows) = self.app().store.read(|c| { let Some(f) = flows::flow_of(c, flow)? else { return Ok(None) }; let n = goes(c, flow)?; Ok(Some((f.workspace, flows::rows_of(c, flow, n)?))) }).ok()??;
        Some((self.places.get(&ws)?.clone(), rows.into_iter().rfind(|r| r.step == step)?))
    }
    /// The chat of a step that has its task and is at work on it: waited for, since what gives it the task is the loop of the service.
    async fn at_work(&self, flow: &str, step: &str) -> Result<(Arc<Place>, String), String> {
        until(20, || { let (p, r) = self.row(flow, step)?; let works = r.state == "working" && r.stage == 2 && p.core.chats.lock().unwrap().get(&r.chat).is_some_and(|c| c.status == "working"); works.then_some((p, r.chat)) }).await
            .ok_or_else(|| format!("no agent is at work at {step}: {}", self.row(flow, step).map(|(p, r)| format!("{}/{} #{} stage {}, chat {:?} {}", r.state, r.why, r.attempt, r.stage, r.chat, p.core.chats.lock().unwrap().get(&r.chat).map(|c| c.status.clone()).unwrap_or_default())).unwrap_or("not reached".into())))
    }
    /// The chat a step has, whatever it does.
    fn chat(&self, flow: &str, step: &str) -> Result<(Arc<Place>, String), String> { self.row(flow, step).filter(|(p, r)| p.core.chats.lock().unwrap().contains_key(&r.chat)).map(|(p, r)| (p, r.chat)).ok_or(format!("{step} has no chat")) }
}
/// The run of a workflow that goes (those behind it wait in line), or its newest one.
fn goes(c: &rusqlite::Connection, flow: &str) -> anyhow::Result<i64> { Ok(c.query_row("SELECT COALESCE((SELECT n FROM flow_runs WHERE flow = ?1 AND state = 'open'), (SELECT MAX(run) FROM flow_steps WHERE flow = ?1), 0)", [flow], |r| r.get(0))?) }
/// A state is waited for: `is` is asked until it says something.
pub(crate) async fn until<T>(secs: u64, mut is: impl FnMut() -> Option<T>) -> Option<T> { let end = Instant::now() + Duration::from_secs(secs); loop { if let Some(x) = is() { return Some(x) } if Instant::now() > end { return None } tokio::time::sleep(Duration::from_millis(20)).await } }

// ---------- the acts ----------

/// What a check may do to a world. `flow` — the id of a workflow, `step` — of a step in its newest run; money in dollars.
///
/// - the agent of a step: `answers flow step text {says?: yes | no, usd?}` · `ends flow step` (without a word) · `asks flow step command` (a permission) · `fails
///   flow step text` · `limit flow step` (the provider's limit) · `dies flow step` (its process goes) · `halts flow step` (the owner's "Stop" in the chat) · `helps
///   flow step n`, `reports flow step` (its sub-agents) · `loses flow step` (the chat is deleted) · `talks flow step text answer` (the owner writes in the chat of
///   a step that stands, and the agent answers him) · `terminal flow step on | off` (he takes it into his terminal);
/// - `chat flow step` → its record with `prompts`, all it was told · `chats workspace` → the records of all · `own workspace title` — a chat of the owner's beside them;
/// - `commits workspace branch author subject` — somebody commits in the home of a workspace, and that branch is checked out there;
/// - `workspace name stop | start | silent | answers | broken | sound | gone` (broken: no engine of it comes up; gone: deleted, the core does not know it); `service down | up | restart`; `clock seconds` — it is so much later for the service, and it looks at its runs;
/// - the world around: `set {accounts?, budgets?: the core's own limits, pressure?: what its watch of the memory and of long turns is set to, models?, answers?: the status the channels' receiver gives}`; `device status | null`; `engines workspace [ids]`; `disk full | free` — of
///   the service's store; `spoil flow` — its record does not read any more;
/// - what came out: `told` — to the phone, `got` — to the channels, `asked` — what the core was asked for and does not know; `rows flow` — the newest run as it is kept.
async fn act(w: &Arc<World>, a: &[Value]) -> Result<Value, String> {
    let s = |i: usize| a.get(i).and_then(Value::as_str).unwrap_or("").to_string(); let (flow, step) = (s(1), s(2)); let done = |p: &Place| { p.ring(); Ok(json!({})) };
    match s(0).as_str() {
        "answers" => {
            let (p, c) = w.at_work(&flow, &step).await?; let (o, text) = (a.get(4).cloned().unwrap_or(Value::Null), s(3));
            p.core.answer(&c, &match o["says"].as_str() { Some(e) => format!("{text}\n\nANSWER: {e}"), None => text }); if let Some(usd) = o["usd"].as_f64() { p.core.with(&c, |c| c.cost += usd - 0.25); } done(&p)
        }
        "asks" => {
            let (p, c) = w.at_work(&flow, &step).await?; let input = json!({ "command": s(3), "description": "Run it" }); let rid = format!("rq{}", p.core.with(&c, |c| c.events.len()));
            p.core.event(&c, json!({ "kind": "permission_request", "request_id": rid, "tool_name": "Bash", "input": input, "question": false })); p.core.ask(&c); p.core.with(&c, |c| c.pending = vec![json!({ "request_id": rid, "tool_name": "Bash", "input": input })]); done(&p)
        }
        "fails" => { let (p, c) = w.at_work(&flow, &step).await?; p.core.fail(&c, &s(3)); done(&p) }
        "limit" => { let (p, c) = w.at_work(&flow, &step).await?; p.core.fail(&c, "API Error: 429 usage limit reached"); p.core.with(&c, |c| c.limit = true); done(&p) }
        "ends" => { let (p, c) = w.at_work(&flow, &step).await?; p.core.event(&c, json!({ "kind": "result", "is_error": false, "subtype": "success", "text": "" })); p.core.with(&c, |c| { c.status = "idle".into(); c.turns += 1; }); done(&p) }
        "dies" => { let (p, c) = w.at_work(&flow, &step).await?; p.core.gone(&c); done(&p) }
        "halts" => { let (p, c) = w.at_work(&flow, &step).await?; p.core.stopped(&c); done(&p) }
        "helps" => { let (p, c) = w.at_work(&flow, &step).await?; p.core.helps(&c, a.get(3).and_then(Value::as_u64).unwrap_or(1) as usize); done(&p) }
        "reports" => { let (p, c) = w.chat(&flow, &step)?; p.core.reports(&c); p.core.speaks(&c); done(&p) }
        "talks" => { let (p, c) = w.chat(&flow, &step)?; if !p.core.with(&c, |c| c.alive) { p.core.start(&c); } p.core.event(&c, json!({ "kind": "user", "content": [{ "type": "text", "text": s(3) }] })); p.core.begins(&c, true); p.core.answer(&c, &s(4)); done(&p) }
        "terminal" => { let (p, c) = w.chat(&flow, &step)?; p.core.terminal(&c, s(3) == "on"); done(&p) }
        "own" => { let p = w.place(&flow)?; let id = format!("own-{}", p.core.chats.lock().unwrap().len() + 1); p.core.chats.lock().unwrap().insert(id.clone(), super::Chat { body: json!({ "title": step, "agent": "claude" }), status: "idle".into(), alive: true, turns: 1, cost: 0.1, made: w.now(), ..Default::default() }); p.ring(); Ok(json!({ "id": id })) }
        "loses" => { let (p, c) = w.chat(&flow, &step)?; let mut all = p.core.chats.lock().unwrap(); all.remove(&c); /* (its number is not given again: flowrig.rs counts them) */ all.insert(format!("was-{c}"), super::Chat::default()); drop(all); done(&p) }
        "chat" => { let (p, c) = w.chat(&flow, &step)?; let mut v = p.record(&c, w.now()).ok_or("it is gone")?; v["prompts"] = json!(p.core.with(&c, |c| c.prompts.clone())); Ok(v) }
        "chats" => Ok(json!(w.place(&flow)?.records(w.now()))),
        "workspace" => {
            let p = w.place(&flow)?;
            match step.as_str() { "stop" => p.leaves(), "gone" => { p.leaves(); *p.status.lock().unwrap() = "gone".into(); } "start" => p.returns(), "silent" => p.core.mute.store(true, Ordering::Relaxed), "answers" => p.core.mute.store(false, Ordering::Relaxed), "broken" | "sound" => p.core.broken.store(step == "broken", Ordering::Relaxed), _ => return Err(format!("a workspace does not {step}")) }
            w.moved.fetch_add(1, Ordering::Relaxed); let said = done(&p);
            // (the hub asks every five seconds whether anything has moved: until it has heard that the workspace runs, whatever is asked there is told that it does not)
            if step == "start" { until(20, || (w.app().hub.status_of(&flow).as_deref() == Some("running")).then_some(())).await; }
            said
        }
        "commits" => { let p = w.place(&flow)?; let mut g = p.core.ground.lock().unwrap(); g.repo = Some(String::new()); g.head = step.clone(); let short = g.commit(&step, &s(3), &s(4), w.now()); Ok(json!({ "commit": short })) }
        "service" => { match flow.as_str() { "down" => w.down().await, "up" => w.up().await?, "restart" => { w.down().await; w.up().await? } _ => return Err(format!("the service does not {flow}")) } Ok(json!({})) }
        "clock" => { w.ahead.fetch_add(a.get(1).and_then(Value::as_i64).ok_or("clock: seconds")?, Ordering::Relaxed); flowrun::wake(&w.app()); Ok(json!({ "now": w.now() })) }
        "set" => { for (k, v) in a.get(1).and_then(Value::as_object).ok_or("set: {what: …}")? { if k == "answers" { w.answers.store(v.as_u64().unwrap_or(200) as usize, Ordering::Relaxed); } else { if k == "budgets" { for p in w.places.values() { *p.core.budgets.lock().unwrap() = v.clone(); } } w.says.lock().unwrap()[k.as_str()] = v.clone(); } } forget(w); flowrun::wake(&w.app()); Ok(json!({})) }
        "device" => { let app = w.app(); for d in crate::push::subs(&app.store) { crate::push::remove(&app.store, &d.endpoint).unwrap(); } if let Some(code) = a.get(1).and_then(Value::as_u64) { crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{}/push/{code}", w.front))).unwrap(); } Ok(json!({})) }
        "engines" => { let (p, has) = (w.place(&flow)?, a.get(2).cloned().unwrap_or(json!([]))); for e in p.core.engines.lock().unwrap().as_array_mut().into_iter().flatten() { e["installed"] = json!(has.as_array().is_some_and(|l| l.contains(&e["id"]))); } forget(w); done(&p) }
        "disk" => { w.app().store.read_only(flow == "full"); Ok(json!({})) }
        "spoil" => { w.app().store.tx(|c| { c.execute("UPDATE flows SET graph = '{' WHERE id = ?1", [&flow])?; Ok(()) }).map_err(|e| format!("{e:#}"))?; Ok(json!({})) }
        "told" => { let mut l = w.told.lock().unwrap().clone(); l.extend(w.app().push.sent.lock().unwrap().iter().cloned()); Ok(json!(l)) }
        "got" => Ok(json!(*w.got.lock().unwrap())),
        "asked" => Ok(json!(*w.asked.lock().unwrap())),
        "rows" => Ok(w.app().store.read(|c| { let n = goes(c, &flow)?; Ok(json!(flows::rows_of(c, &flow, n)?.iter().map(|r| format!("{r:?}")).collect::<Vec<_>>())) }).map_err(|e| format!("{e:#}"))?),
        other => Err(format!("no such act: {other}")),
    }
}
/// What the service has kept of the core's lists is old.
fn forget(w: &World) { w.app().runs.flows.around.lock().unwrap().clear(); }

// ---------- the core, as the service and the page see it ----------

fn core_of(w: Arc<World>) -> Router {
    Router::new()
        .route("/api/projects", get(|State(w): W| async move { Json(w.places.iter().filter(|(_, p)| p.there()).map(|(name, p)| project(name, p)).collect::<Vec<_>>()) }))
        .route("/api/projects/{p}", get(|State(w): W, Path(name): Path<String>| async move { match w.places.get(&name).filter(|p| p.there()) { Some(p) => ok(project(&name, p)), None => no(404, format!("project {name} not found")) } }))
        .route("/api/projects/{p}/workspace/{what}", post(|State(w): W, Path((name, what)): Path<(String, String)>| async move { let Some(p) = w.places.get(&name) else { return no(404, "no such workspace") }; if what == "start" { p.returns(); } else { p.leaves(); } w.moved.fetch_add(1, Ordering::Relaxed); ok(project(&name, p)) }))
        .route("/api/projects/{p}/events", get(|State(w): W, Path(name): Path<String>, ws: WebSocketUpgrade| async move { match w.places.get(&name) { Some(p) if p.runs() => { let p = p.clone(); ws.on_upgrade(move |s| events(w, p, s)) } _ => no(502, "agentd does not answer").into_response() } }))
        .route("/api/projects/{p}/sessions/{id}/ws", get(|State(w): W, Path((name, id)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>, ws: WebSocketUpgrade| async move {
            match w.places.get(&name) { Some(p) if p.runs() && p.core.chats.lock().unwrap().contains_key(&id) => { let p = p.clone(); let since = q.get("since").and_then(|s| s.parse().ok()).unwrap_or(0); ws.on_upgrade(move |s| attached(w, p, id, since, s)) } _ => no(404, "agentd: 404 — not found").into_response() } }))
        // the owner's answer to a request for a permission, his "Stop" (agentd session.rs `answer`, `interrupt`)
        .route("/api/projects/{p}/sessions/{id}/permission", post(|State(w): W, Path((name, id)): Path<(String, String)>, Json(b): Json<Value>| async move {
            let Some(p) = w.places.get(&name).filter(|p| p.core.chats.lock().unwrap().contains_key(&id)) else { return no(404, "agentd: 404 — not found") };
            let Some(asked) = p.core.with(&id, |c| { let i = c.pending.iter().position(|q| q["request_id"] == b["request_id"])?; Some(c.pending.remove(i)) }) else { return no(500, "agentd: 500 — there is no request that waits") };
            let e = json!({ "kind": "permission_result", "request_id": b["request_id"], "tool_name": asked["tool_name"], "behavior": b["behavior"], "remember": false }); p.core.event(&id, e.clone()); p.core.with(&id, |c| c.status = "working".into()); p.ring(); ok(e)
        }))
        .route("/api/projects/{p}/sessions/{id}/interrupt", post(|State(w): W, Path((name, id)): Path<(String, String)>| async move { let Some(p) = w.places.get(&name).filter(|p| p.core.chats.lock().unwrap().contains_key(&id)) else { return no(404, "agentd: 404 — not found") }; p.core.stopped(&id); p.ring(); ok(json!({})) }))
        .route("/api/projects/{p}/sessions/{id}/control", post(|| async { Json(json!({ "maxTokens": 1000000, "totalTokens": 40000, "percentage": 4 })) }))
        .route("/api/projects/{p}/fs", get(|Query(q): Query<HashMap<String, String>>| async move {
            let key = q.get("path").map(|p| p.trim_start_matches('~').trim_matches('/').to_string()).unwrap_or_default();
            let Some(l) = [("", vec!["apps", "docs", "README.md"]), ("apps", vec!["api", "web"]), ("apps/api", vec!["main.rs"]), ("apps/web", vec![]), ("docs", vec![])].into_iter().find(|x| x.0 == key).map(|x| x.1) else { return no(404, "agentd: 404 — not found") };
            ok(json!({ "path": format!("/home/coder/{key}").trim_end_matches('/'), "home": "/home/coder", "entries": l.iter().map(|n| json!({ "name": n, "kind": if n.contains('.') { "file" } else { "dir" }, "link": false, "size": 0, "mtime": 0, "mode": 493 })).collect::<Vec<_>>() }))
        }))
        .route("/api/projects/{p}/{*rest}", any(passed_on))
        .route("/api/system/pressure/state", get(|State(w): W| async move { Json(json!([{ "moved": w.moved.load(Ordering::Relaxed) }])) }))
        .route("/api/accounts", get(|State(w): W| async move { Json(json!({ "accounts": w.says.lock().unwrap()["accounts"], "defaults": {}, "blocked": {}, "auto": {} })) }))
        .route("/api/agents/budgets/state", get(|State(w): W| async move { Json(w.says.lock().unwrap()["budgets"].clone()) }))
        .route("/api/gate/models", get(|State(w): W| async move { Json(json!({ "targets": [{ "app": "litellm", "title": "Gateway", "models": w.says.lock().unwrap()["models"] }] })) }))
        .route("/api/internal/secrets/{scope}/{key}", get(|State(w): W, Path((scope, _)): Path<(String, String)>| async move { Json(json!({ "value": format!("{}/outside/{}", w.front, scope.trim_start_matches("notify:")) })) }))
        // what is outside of the installation: the receiver of the channels' webhooks, the push service
        .route("/outside/{channel}", post(|State(w): W, Path(channel): Path<String>, Json(b): Json<Value>| async move { w.got.lock().unwrap().push(json!({ "channel": channel, "title": b["title"], "text": b["text"], "url": b["url"] })); StatusCode::from_u16(w.answers.load(Ordering::Relaxed) as u16).unwrap() }))
        .route("/push/{code}", post(|Path(code): Path<u16>, _b: Bytes| async move { StatusCode::from_u16(code).unwrap() }))
        .fallback(|State(w): W, m: Method, u: Uri| async move {
            let path = u.path().trim_start_matches("/api").to_string();
            let said = of_the_installation(&m, &path, &w.says.lock().unwrap());
            said.map(ok).unwrap_or_else(|| { w.asked.lock().unwrap().push(format!("{m} {path}")); no(404, "no such path") })
        })
        .with_state(w)
}
/// What the page asks of the core beside the workspaces, as an installation with nothing to tell answers it; None — it does not know that (roomrig/live.rs asks the same).
pub(crate) fn of_the_installation(m: &Method, path: &str, says: &Value) -> Option<Value> {
    Some(match path {
        "/status" => json!({ "version": "rig" }), "/auth/state" => json!({ "mode": "off" }), "/usage" => json!({ "total": { "cost_usd": 0.0, "turns": 0 }, "by_project": [] }), "/events" | "/runs" => json!([]), "/system/alerts" => json!({ "alerts": [] }), "/system/pressure" => says.get("pressure").cloned().unwrap_or(json!({})), "/agents/budgets" => json!({}),
        "/agents/layout" => if *m == Method::GET { json!({ "cards": [], "cols": 0, "groups": {} }) } else { json!({}) }, "/settings/desktop" => json!({ "appearance": { "language": "ru" } }),
        p if p.starts_with("/accounts/") && p.ends_with("/limits") => json!({ "account": "", "provider": "", "windows": [], "fetched_at": "", "refreshed_token": false }),
        _ => return None,
    })
}
fn project(name: &str, p: &Place) -> Value { json!({ "name": name, "spec": { "description": "", "hidden": false }, "workspace": { "id": format!("w-{name}"), "status": *p.status.lock().unwrap(), "apps": [] } }) }
/// Everything else of a workspace is asked of its own core (flowrig.rs), in whose journals and records the page's fields are put; whoever listens hears of a change.
async fn passed_on(State(w): W, Path((name, rest)): Path<(String, String)>, m: Method, u: Uri, body: Bytes) -> Response {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let Some(p) = w.places.get(&name).filter(|p| p.there()).cloned() else { return no(404, format!("project {name} not found")).into_response() }; p.core.clock.store(w.now(), Ordering::Relaxed);
    let parts: Vec<&str> = rest.split('/').collect();
    // (its commits it has where somebody has made one there: act `commits`)
    let git = parts[0] == "git" && p.core.ground.lock().unwrap().repo.is_some();
    if !git && !matches!(parts[0], "sessions" | "ptys" | "engines" | "agentd") { if parts[0] == "git" { return ok(json!({ "branch": "main", "entries": [], "ahead": 0, "behind": 0, "worktrees": [], "branches": [] })).into_response() } w.asked.lock().unwrap().push(format!("{m} /projects/{name}/{rest}")); return no(404, "agentd: 404 — not found").into_response() }
    let mut r = HTTP.get_or_init(reqwest::Client::new).request(m.clone(), format!("{}{}", p.base, u.path_and_query().map(|q| q.as_str()).unwrap_or(""))); if !body.is_empty() { r = r.header("content-type", "application/json").body(body); }
    let Ok(r) = r.send().await else { return no(502, "agentd does not answer").into_response() }; let code = r.status(); let mut v: Value = r.json().await.unwrap_or(Value::Null);
    if code.is_success() && m == Method::GET {
        match parts[..] {
            ["sessions"] => v = json!(p.records(w.now())),
            ["sessions", id] => { if let Some(i) = p.record(id, w.now()) { v["caps"] = json!({ "provider": i["agent"], "commands": [], "models": [], "efforts": [], "modes": ["default"] }); v["info"] = i; } }
            ["sessions", id, "events"] => { let l = p.journal(id, 0, w.now()).unwrap_or_default(); for e in v.as_array_mut().into_iter().flatten() { if let Some(x) = l.iter().find(|x| x["seq"] == e["seq"]) { *e = x.clone(); } } }
            _ => {}
        }
    }
    if m != Method::GET { p.ring(); }
    (code, Json(v)).into_response()
}
/// The event socket of a workspace: all its records at every change, until it goes.
async fn events(w: Arc<World>, p: Arc<Place>, mut s: WebSocket) {
    let mut bell = p.bell.subscribe();
    loop {
        if !p.runs() || s.send(Message::Text(json!({ "kind": "snapshot", "sessions": p.records(w.now()), "ptys": [], "engines_v": 1 }).to_string().into())).await.is_err() { return }
        loop { tokio::select! { r = bell.changed() => { if r.is_err() { return } break } m = s.recv() => if !matches!(m, Some(Ok(_))) { return } } }
    }
}
/// The socket of an open chat (agentd main.rs `session_ws`): the greeting, what the page has not seen, then what comes.
async fn attached(w: Arc<World>, p: Arc<Place>, id: String, since: u64, mut s: WebSocket) {
    let mut bell = p.bell.subscribe(); let Some(i) = p.record(&id, w.now()) else { return }; let first = p.journal(&id, since, w.now()).unwrap_or_default(); let mut last = first.last().and_then(|e| e["seq"].as_u64()).unwrap_or(since);
    let pending = p.core.with(&id, |c| c.pending.clone()); if s.send(Message::Text(json!({ "kind": "hello", "protocol": 1, "info": i, "pending": pending, "replay": first.len(), "lite": true }).to_string().into())).await.is_err() { return }
    for e in first { if s.send(Message::Text(e.to_string().into())).await.is_err() { return } }
    loop {
        tokio::select! {
            r = bell.changed() => { if r.is_err() || !p.runs() { return } let Some(l) = p.journal(&id, last, w.now()) else { return }; for e in l { last = e["seq"].as_u64().unwrap_or(last); if s.send(Message::Text(e.to_string().into())).await.is_err() { return } } }
            m = s.recv() => match m { Some(Ok(Message::Text(t))) => { if t.contains("\"ping\"") { let _ = s.send(Message::Text("{\"kind\":\"pong\"}".into())).await; } } Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return, _ => {} }
        }
    }
}

// ---------- the address the checks ask ----------

struct Rig { worlds: Mutex<HashMap<usize, Arc<World>>>, next: AtomicUsize, last: Mutex<Instant>, quit: tokio::sync::Notify }
type R = State<Arc<Rig>>;
fn said(r: Result<Value, String>) -> Out { match r { Ok(v) => ok(v), Err(e) => no(400, e) } }
fn rig(rig: Arc<Rig>) -> Router {
    Router::new()
        .route("/worlds", post(|State(r): R, Json(b): Json<Value>| async move { said(World::new(&b).await.map(|w| { let id = r.next.fetch_add(1, Ordering::Relaxed) + 1; let page = format!("http://127.0.0.1:{}/agents/", w.port.load(Ordering::Relaxed)); r.worlds.lock().unwrap().insert(id, w); json!({ "id": id, "page": page }) })) }))
        .route("/worlds/{id}", post(|State(r): R, Path(id): Path<usize>, Json(a): Json<Vec<Value>>| async move { let w = r.worlds.lock().unwrap().get(&id).cloned(); said(match w { Some(w) => act(&w, &a).await, None => Err(format!("no world {id}")) }) })
            .delete(|State(r): R, Path(id): Path<usize>| async move { let w = r.worlds.lock().unwrap().remove(&id); if let Some(w) = w { w.down().await; let _ = std::fs::remove_dir_all(&w.dir); } Json(json!({})) }))
        .route("/quit", post(|State(r): R| async move { r.quit.notify_one(); Json(json!({})) }))
        .layer(axum::middleware::from_fn_with_state(rig.clone(), |State(r): R, req: axum::extract::Request, next: axum::middleware::Next| async move { *r.last.lock().unwrap() = Instant::now(); next.run(req).await }))
        .with_state(rig)
}

/// The service for a browser, until it is told to end or forgotten.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_service_for_a_browser() {
    let n = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d); let idle = Duration::from_secs(n("FLOW_RIG_IDLE", 900));
    let l = tokio::net::TcpListener::bind(("127.0.0.1", n("FLOW_RIG_PORT", 0) as u16)).await.unwrap(); println!("\nFLOW RIG http://{}", l.local_addr().unwrap());
    let r = Arc::new(Rig { worlds: Default::default(), next: Default::default(), last: Mutex::new(Instant::now()), quit: Default::default() }); { let x = rig(r.clone()); tokio::spawn(async move { axum::serve(l, x).await }); }
    loop { tokio::select! { _ = r.quit.notified() => break, _ = tokio::time::sleep(Duration::from_secs(5)) => if r.last.lock().unwrap().elapsed() > idle { break } } }
    let left: Vec<Arc<World>> = r.worlds.lock().unwrap().drain().map(|x| x.1).collect(); for w in left { w.down().await; let _ = std::fs::remove_dir_all(&w.dir); }
}

/// A world by itself, without a browser: a workflow made and started over the routes goes to its question by what the hub hears of its agent; the service goes down in the middle of a try and finds it
/// where it is; five minutes are not waited for; and only the threads of that service are ahead.
#[tokio::test(flavor = "multi_thread")]
async fn a_world_goes_and_its_clock_is_its_own() {
    let w = World::new(&json!({})).await.unwrap(); let base = format!("http://127.0.0.1:{}/agents/api", w.port.load(Ordering::Relaxed)); let http = reqwest::Client::new(); let a = |l: Value| { let w = w.clone(); async move { act(&w, l.as_array().unwrap()).await.unwrap() } };
    let ask = |m: Method, path: String, b: Value| { let r = http.request(m, format!("{base}{path}")).json(&b); async move { let r = r.send().await.unwrap(); let code = r.status(); let v: Value = r.json().await.unwrap_or(Value::Null); assert!(code.is_success(), "{code} {v}"); v } };
    assert!(until(10, || w.app().hub.loaded().then_some(())).await.is_some());
    let g = json!({ "v": 1, "placed": false, "steps": [{ "id": "s1", "kind": "start" }, { "id": "s2", "kind": "agent", "engine": "claude", "mode": "auto", "task": "Do it." }, { "id": "s3", "kind": "ask" }], "arrows": [{ "from": "s1", "to": "s2", "exit": "" }, { "from": "s2", "to": "s3", "exit": "" }] });
    let id = ask(Method::POST, "/flows".into(), json!({ "name": "x", "workspace": "orbit-api", "dir": "", "graph": g })).await["id"].as_str().unwrap().to_string();
    ask(Method::POST, format!("/flows/{id}/start"), json!({ "key": "12345678" })).await;
    let stands = |st: &'static str| { let (w, id) = (w.clone(), id.clone()); async move { let is = until(20, || w.row(&id, "s2").filter(|(_, r)| format!("{}/{}", r.state, r.why) == st).map(|x| x.1)).await; assert!(is.is_some(), "{st}: {:?}", w.row(&id, "s2").map(|x| x.1)); is.unwrap() } };
    // it goes down when it has seen the limit, and begins anew with that: the pool of accounts has its ninety seconds, which nobody waits for
    let reads = || w.place("orbit-api").unwrap().core.hits.lock().unwrap().iter().filter(|h| h.contains("/events?")).count(); let n = reads();
    a(json!(["limit", id, "s2"])).await; assert!(until(10, || (reads() > n).then_some(())).await.is_some()); a(json!(["service", "restart"])).await; assert!(until(10, || w.app().hub.loaded().then_some(())).await.is_some());
    let limited = || w.row(&id, "s2").map(|x| x.1).filter(|r| (r.state.as_str(), r.why.as_str()) == ("paused", "limit")); let end = Instant::now() + Duration::from_secs(30);
    let r = loop { if let Some(r) = until(3, limited).await { break r } assert!(Instant::now() < end, "{:?}", w.row(&id, "s2").map(|x| x.1)); a(json!(["clock", 91])).await; };
    assert!((r.next_at.unwrap() - r.since - 300).abs() <= 15 && r.since > wall() + 60, "{r:?}, now {}", w.now()); w.place("orbit-api").unwrap().core.with(&r.chat, |c| c.limit = false);
    a(json!(["clock", 301])).await; a(json!(["answers", id, "s2", "Done."])).await; stands("done/").await;
    let run = ask(Method::GET, format!("/flows/{id}/runs/1"), Value::Null).await; assert_eq!((&run["run"]["state"], &run["run"]["why"], &run["steps"][1]["attempt"], &run["steps"][1]["preview"]), (&json!("waiting"), &json!("ask"), &json!(2), &json!("Done.")));
    assert!(w.now() - wall() >= 392, "the world is ahead"); assert!((chrono::Utc::now().timestamp() - std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64).abs() <= 1);
    w.down().await; let _ = std::fs::remove_dir_all(&w.dir);
}
