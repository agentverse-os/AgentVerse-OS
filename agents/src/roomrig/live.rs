//! The real service for a browser, with rooms in it: what flowrig/live.rs is for the workflows. The whole router behind the gate of the panel, the hub and every
//! loop that main.rs starts, on a port of 127.0.0.1, with the page as it is built (`ui/dist`, read from the disk in a build of the tests), over the made-up core of
//! roomrig.rs, whose bots say nothing until they are told to. Test code: nothing of it is in the program, and the one test here that serves is not run by itself.
//!
//!     cargo test --manifest-path agents/Cargo.toml -- --ignored --exact --nocapture roomrig::live::a_service_for_a_browser
//!
//! prints `ROOM RIG http://127.0.0.1:<port>` and goes on until `POST /quit`, or until nobody has asked it anything for `ROOM_RIG_IDLE` seconds (900); `ROOM_RIG_PORT` — that port. On that address:
//!
//!     POST /worlds {workspaces?: {name: status}, bots?: [{id, workspace, name, slug, …}], rooms?: [{name, bots: [handle], lead?, everyone?, day_usd?}], settings?, device?: false}
//!                                  → {id, page, bots: {handle: id}, rooms: {name: id}}: a core, a store and a service of its own; `page` — the address of the app, `…/agents/`
//!     POST /worlds/{id} [act, …]   → what came of it; 400 {error} — it could not be done
//!     DELETE /worlds/{id}
//!
//! The acts are listed at `act`. The owner's part — a new room, a message, ■, "Continue", "Allow" — is not here: that is what the browser is for, or
//! `…/agents/api/rooms` in its place. By itself a world has the bots of an installation: six in `orbit-api`, which runs,
//! two in `fern-shop`, which is stopped, one in `lone`; and no room.
//!
//! The adapter here is that of roomrig.rs, as strict as the real one: a turn is over for it with the first `result`, a bot goes on by himself when his helpers report, a message may reach him in the middle of that.
//! The hub hears of all of it over an event socket, the way it does in life. The service can be taken down in the middle of anything and brought up on the same store and port; its clock can be moved ahead.
use super::{router, told, Chat, Core, Fault, WS};
use crate::flowrig::live::{clock, of_the_installation, until};
use crate::{rooms, App};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

fn wall() -> i64 { chrono::Utc::now().timestamp() }

/// A workspace: its chats and its adapter (roomrig.rs `Core`, on an address of their own), how it stands in Coder's word, a bell for whoever listens to its events.
struct Place { core: Arc<Core>, base: String, status: Mutex<String>, bell: watch::Sender<u64>, /// what each waiting chat asks the owner
    asks: Mutex<HashMap<String, Vec<Value>>>, /// when each event of a journal was seen first, ms
    stamps: Mutex<HashMap<(String, i64), i64>>, /// its adapter began anew: whoever listened hears that it went
    anew: AtomicUsize, /// what its bots ask of the host and has no outcome yet, each with its bot; what the host said, by number; how many were asked (agentd botrequests.rs)
    asking: Mutex<Vec<(String, Value)>>, outcomes: Mutex<HashMap<i64, Value>>, numbers: AtomicI64 }
impl Place {
    /// `GET /v1/bots/requests` of the adapter: what has no outcome yet, bot by bot.
    fn requests(&self) -> Value {
        let mut of: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for (b, r) in self.asking.lock().unwrap().iter() { of.entry(b.clone()).or_default().push(r.clone()); }
        json!({ "v": self.numbers.load(SeqCst), "at": wall() * 1000, "bots": of.into_iter().map(|(bot, requests)| json!({ "bot": bot, "requests": requests })).collect::<Vec<_>>() })
    }
    /// `POST …/requests/{n}/outcome`: the host's word on one, once.
    fn outcome(&self, bot: &str, n: &str, said: &Value) -> Out {
        let n = n.parse::<i64>().unwrap_or(0);
        let mut l = self.asking.lock().unwrap();
        let Some(i) = l.iter().position(|(b, r)| b == bot && r["n"] == n && r["epoch"] == said["epoch"]) else { return no(409, format!("agentd: 409 — no such request: no. {n} — nothing was changed")) };
        l.remove(i);
        self.outcomes.lock().unwrap().insert(n, said.clone());
        ok(json!({ "n": n, "epoch": said["epoch"], "state": said["state"] }))
    }
    fn ring(&self) { self.bell.send_modify(|n| *n += 1); }
    fn known(&self) -> bool { *self.status.lock().unwrap() != "gone" }
    /// Its adapter answers.
    fn there(&self) -> bool { *self.status.lock().unwrap() == "running" && !self.core.away.load(SeqCst) }
    /// The workspace stops, with everything in it; `word` — what Coder says of it then.
    fn leaves(&self, word: &str) { *self.status.lock().unwrap() = word.into(); self.core.stopped.store(true, SeqCst); self.begins_anew(); self.ring(); }
    /// Its adapter begins anew, and every process with it: nobody asks the owner anything any more, his turn is given once more.
    fn begins_anew(&self) { self.core.restart(); self.asks.lock().unwrap().clear(); for c in self.core.chats.lock().unwrap().values_mut() { if !c.extra["pending"].is_null() { c.extra = json!({}); } } }
    fn returns(&self) { *self.status.lock().unwrap() = "running".into(); self.core.stopped.store(false, SeqCst); self.ring(); }
    /// What an adapter that is there does by itself: a limit that is over lets its chat go on, the queues go on.
    fn beats(&self, at: i64) {
        self.core.clock.store(at as usize, SeqCst);
        if !self.there() { return }
        let ids: Vec<String> = { let mut all = self.core.chats.lock().unwrap(); for c in all.values_mut() { if c.extra["limit_until"].as_i64().is_some_and(|u| u <= at * 1000) { goes(c); } } all.keys().cloned().collect() };
        for id in ids { self.core.begin(&id); }
    }
    /// The record of a chat: what roomrig.rs says of it, and the fields the page draws (agentd session.rs `Info`).
    fn record(&self, id: &str, c: &Chat) -> Value {
        let (mut v, b) = (Core::record(id, c), &c.made);
        let agent = v["agent"].as_str().unwrap_or("claude").to_string();
        let model = b["model"].as_str().filter(|m| !m.is_empty()).unwrap_or(match agent.as_str() { "codex" => "gpt-6.2-sol", "claude" => "claude-opus-5-5", _ => "kimi-k3" });
        let said: String = c.journal.iter().rev().filter(|e| e["kind"] == "assistant").find_map(|e| e["content"].as_array()?.iter().rev().find_map(|x| x["text"].as_str())).unwrap_or("").chars().take(300).collect();
        for (k, x) in [("cwd", b.get("cwd").cloned().filter(|c| c.is_string()).unwrap_or(json!("/home/coder"))), ("model", json!(model)), ("permission_mode", b["permission_mode"].clone()), ("account", b["account"].clone()), ("effort", b["effort"].clone()), ("last_text", json!(said))] { v[k] = x; }
        if v["pending"].is_null() { v["pending"] = json!(0); }
        v
    }
    fn records(&self, at: i64) -> Vec<Value> {
        self.beats(at);
        let mut all = self.core.chats.lock().unwrap();
        for c in all.values_mut() { if c.shown != c.seq() { (c.shown, c.touched) = (c.seq(), at as usize); } }
        self.asks.lock().unwrap().retain(|id, _| all.get(id).is_some_and(|c| c.status == "waiting"));
        all.iter().map(|(id, c)| self.record(id, c)).collect()
    }
    /// The journal of a chat behind `since`, each event with its moment.
    fn journal(&self, id: &str, since: i64, at: i64) -> Option<Vec<Value>> { let ev: Vec<Value> = self.core.chats.lock().unwrap().get(id)?.journal.iter().filter(|e| e["seq"].as_i64().unwrap_or(0) > since).cloned().collect(); Some(ev.into_iter().map(|e| self.stamped(id, e, at)).collect()) }
    fn stamped(&self, id: &str, mut e: Value, at: i64) -> Value { e["ts"] = json!(*self.stamps.lock().unwrap().entry((id.to_string(), e["seq"].as_i64().unwrap_or(0))).or_insert(at * 1000)); e }
    /// A chat asks the owner: for a permission, a question of its agent, a plan — by the tool.
    fn asks(&self, id: &str, tool: &str, input: Value) {
        let mut rid = String::new();
        self.core.set(id, |c| { rid = format!("rq{}", c.seq()); c.put(json!({ "kind": "permission_request", "request_id": rid, "tool_name": tool, "input": input, "question": tool == "AskUserQuestion" })); c.status = "waiting".into(); c.itself = false; c.extra = json!({ "pending": 1 }); });
        self.asks.lock().unwrap().insert(id.into(), vec![json!({ "request_id": rid, "tool_name": tool, "input": input, "question": tool == "AskUserQuestion" })]);
    }
}
/// What has held a chat is over: its turn goes on.
fn goes(c: &mut Chat) { c.extra = json!({}); if c.runs.is_some() { c.status = "working".into(); c.itself = false; } }

struct World { dir: std::path::PathBuf, front: String, port: AtomicUsize, ahead: &'static AtomicI64, places: BTreeMap<String, Arc<Place>>,
    /// the service while it is up: its threads; and the App of it, which can be asked after it went down, too
    runs: Mutex<Option<tokio::runtime::Runtime>>, app: Mutex<Arc<App>>,
    /// what the devices were told, by services that are down by now
    told: Mutex<Vec<Value>>,
    /// what the core says of the whole installation: accounts, budgets, models; one more at a change of a workspace, so that the hub looks at once (its question of every five seconds)
    says: Mutex<Value>, moved: AtomicUsize, asked: Mutex<Vec<String>> }
type W = State<Arc<World>>;
type Out = (StatusCode, Json<Value>);
fn no(code: u16, why: impl Into<String>) -> Out { (StatusCode::from_u16(code).unwrap(), Json(json!({ "error": why.into() }))) }
fn ok(v: Value) -> Out { (StatusCode::OK, Json(v)) }
pub(super) const KEY: &str = "7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de";
const LOST: &str = "agentd: 404 — chat not found";
const NONE_YET: &str = "no chat yet";

/// The bots of the page's own made-up service.
fn bots() -> Value {
    let b = |id: &str, ws: &str, name: &str, slug: &str, avatar: &str, role: &str, agent: &str| json!({ "id": id, "workspace": ws, "name": name, "slug": slug, "avatar": avatar, "role": role, "agent": agent });
    json!([b(super::P, WS, "Pilot", "pilot", "face:pilot:blue", "coordinator", "claude"), b(super::S, WS, "Sova", "sova", "face:owl:violet", "reviewer", "codex"), b(super::L, WS, "Lira", "lira", "face:fox:green", "texts", "claude"),
        b("d1b2c3d4e5f6", WS, "Gnom", "gnom", "face:bear:amber", "tester", "pi"), b("e1b2c3d4e5f6", WS, "A very long name of a bot to no purpose", "dlinnyi", "", "", "claude"), b("f1b2c3d4e5f6", WS, "Kit", "kit", "", "", "claude"),
        b("a2b2c3d4e5f6", "fern-shop", "Bobr", "bobr", "", "coordinator", "claude"), b("b2b2c3d4e5f6", "fern-shop", "Vydra", "vydra", "", "", "claude"), b("c2b2c3d4e5f6", "lone", "Odin", "odin", "", "", "claude")])
}

impl World {
    async fn new(b: &Value) -> Result<Arc<World>, String> {
        let or = |k: &str, d: Value| b.get(k).cloned().filter(|v| !v.is_null()).unwrap_or(d);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
        let front = format!("http://{}", l.local_addr().unwrap());
        let mut places = BTreeMap::new();
        for (name, status) in or("workspaces", json!({ WS: "running", "fern-shop": "stopped", "lone": "running" })).as_object().ok_or("workspaces: {name: status}")? {
            let (core, at) = (Arc::new(Core::default()), tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?);
            // (ids of their own: a chat is asked for by its id alone here and there)
            core.made.store(1000 * places.len(), SeqCst);
            let base = format!("http://{}", at.local_addr().unwrap());
            { let r = router(core.clone()); tokio::spawn(async move { axum::serve(at, r).await }); }
            let p = Arc::new(Place { core, base, status: Mutex::new("running".into()), bell: watch::channel(0).0, asks: Default::default(), stamps: Default::default(), anew: Default::default(), asking: Default::default(), outcomes: Default::default(), numbers: Default::default() });
            if status != "running" { p.leaves(status.as_str().unwrap_or("stopped")); }
            places.insert(name.clone(), p);
        }
        let (app, dir) = crate::ids::tests::app_at(front.clone());
        std::fs::write(dir.join("internal.token"), KEY).unwrap();
        // (the panel login as it stands by itself: off; the gate knows it from its file, this core has no word for it)
        std::fs::write(dir.join(crate::panelgate::MODE_FILE), "off 1").unwrap();
        app.store.put_kv("settings", &or("settings", json!({ "timezone": "Europe/Berlin" }))).unwrap();
        let mut all = or("bots", bots());
        for b in all.as_array_mut().ok_or("bots: […]")? { for (k, v) in [("chat_session", Value::Null), ("role", json!("")), ("avatar", json!(""))] { if b.get(k).is_none() { b[k] = v; } } }
        app.store.put_kv("bots", &all).unwrap();
        for r in or("rooms", json!([])).as_array().ok_or("rooms: [{name, bots}]")? {
            let of: Vec<&Value> = r["bots"].as_array().into_iter().flatten().filter_map(|h| all.as_array()?.iter().find(|b| b["slug"] == *h || b["id"] == *h)).collect();
            let id = |b: &Value| b["id"].as_str().unwrap_or("").to_string();
            let (Some(first), at) = (of.first(), wall() * 1000) else { return Err("rooms: [{name, bots: [handle]}]".into()) };
            let lead = of.iter().find(|b| b["slug"] == r["lead"]).unwrap_or(first);
            let room = rooms::Room { id: format!("rm_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]), workspace: first["workspace"].as_str().unwrap_or("").into(), name: r["name"].as_str().unwrap_or("").into(), lead: id(lead), everyone: r["everyone"] == true, n: 0, day_usd: r["day_usd"].as_f64().unwrap_or(0.0),
                day: String::new(), day_cost: 0.0, day_more: 0.0, day_unpriced: false, created_at: at, updated_at: at, members: of.iter().map(|b| rooms::Member { bot: id(b), ..Default::default() }).collect(), ..Default::default() };
            app.store.tx(|c| rooms::insert(c, &room, &room.id)).map_err(|e| format!("{e:#}"))?;
        }
        if or("device", json!(true)) != false { crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{front}/push/201"))).unwrap(); }
        let account = |id: &str, by: &str, label: &str, file: &str| json!({ "id": id, "provider": by, "kind": "subscription", "label": label, "created_at": "2026-09-01T00:00:00Z", "env_keys": [], "files": [file] });
        let model = |id: &str, name: &str, by: &str, family: &str| json!({ "id": id, "name": name, "provider": by, "provider_title": by, "kind": "chat", "family": family, "context": 400000 });
        let says = json!({ "accounts": [account("claude-9f8e7d6c", "claude", "Personal Claude", ".credentials.json"), account("codex-1a2b3c4d", "codex", "Personal ChatGPT", "auth.json")], "budgets": [],
            "models": [model("claude-opus-5-5", "Opus 5.5", "claude", "Claude Opus 5.5"), model("gpt-6.2-sol", "gpt-6.2-sol", "codex", "GPT 6.2"), model("kimi-k3", "Kimi K3", "kimi", "Kimi 3")] });
        let w = Arc::new(World { dir, front, port: Default::default(), ahead: Box::leak(Box::default()), places, runs: Default::default(), app: Mutex::new(app), told: Default::default(), says: Mutex::new(says), moved: Default::default(), asked: Default::default() });
        { let r = core_of(w.clone()); tokio::spawn(async move { axum::serve(l, r).await }); }
        w.up().await?;
        Ok(w)
    }
    /// The service hears every workspace that runs, and the settings of its bots are there: a turn that came before that would lie for ten seconds.
    fn ready(&self) -> bool { let app = self.app(); let there = |ws: &str| self.places.get(ws).is_some_and(|p| p.there()); app.hub.loaded() && self.places.keys().filter(|ws| there(ws)).all(|ws| app.hub.listening(ws)) && crate::bots::all(&app).iter().filter(|b| there(&b.workspace)).all(|b| !crate::bots::settings_behind(&app, b)) }
    fn now(&self) -> i64 { wall() + self.ahead.load(SeqCst) }
    fn app(&self) -> Arc<App> { self.app.lock().unwrap().clone() }
    fn place(&self, name: &str) -> Result<Arc<Place>, String> { self.places.get(name).cloned().ok_or(format!("no such workspace: {name}")) }

    /// The service begins, over the store as it is: what main.rs does, in threads of its own.
    async fn up(self: &Arc<Self>) -> Result<(), String> {
        let w = self.clone();
        tokio::task::spawn_blocking(move || {
            if w.runs.lock().unwrap().is_some() { return Err("the service is up".to_string()) }
            let app = crate::ids::tests::reopen(&w.app());
            let (rt, port) = begin(&app, w.port.load(SeqCst) as u16, w.ahead)?;
            w.port.store(port as usize, SeqCst);
            *w.app.lock().unwrap() = app;
            *w.runs.lock().unwrap() = Some(rt);
            Ok(())
        }).await.map_err(|e| e.to_string())?
    }
    /// It is gone where it stands: every task of it dies at its next breath, its sockets close, its memory goes. The store and the core stay.
    async fn down(self: &Arc<Self>) {
        let w = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let rt = w.runs.lock().unwrap().take();
            if let Some(rt) = rt { rt.shutdown_timeout(Duration::from_secs(20)); }
            let sent = std::mem::take(&mut *w.app().push.sent.lock().unwrap());
            w.told.lock().unwrap().extend(sent);
        }).await;
    }

    /// Room `room`, by its id or name.
    fn room(&self, room: &str) -> Result<rooms::Room, String> { self.app().store.read(|c| rooms::rooms(c, "id = ?1 OR name = ?1 ORDER BY created_at DESC", &[&room])).map_err(|e| format!("{e:#}"))?.into_iter().next().ok_or(format!("no such room: {room}")) }
    /// The clock of the schedules looks now, in the threads of the service, whose time is its own (routines.rs `start` has it every 15 s).
    async fn ticks(&self) {
        let look = { let app = self.app(); self.runs.lock().unwrap().as_ref().map(|rt| rt.spawn(async move { crate::botjobs::tick(&app, chrono::Utc::now().timestamp_millis()).await })) };
        if let Some(t) = look { let _ = t.await; }
    }
    /// The chat bot `bot` — his name, handle or id — has in room `room` — its id or name.
    fn seat(&self, room: &str, bot: &str) -> Result<(Arc<Place>, String), String> {
        let (app, r, room, bot) = (self.app(), self.room(room)?, room.to_string(), bot.to_string());
        let b = crate::bots::all(&app).into_iter().find(|b| b.id == bot || b.slug == bot || b.name == bot).ok_or(format!("no such bot: {bot}"))?;
        let p = self.place(&r.workspace)?;
        let chat = r.member(&b.id).and_then(|m| m.chat.clone()).filter(|c| p.core.chats.lock().unwrap().contains_key(c)).ok_or(format!("{bot} has {NONE_YET} in {room}"))?;
        Ok((p, chat))
    }
    /// … once he has one, and once he is in a turn there: what brings him his words is the loop of the service.
    async fn seated(&self, room: &str, bot: &str) -> Result<(Arc<Place>, String), String> { until(20, || match self.seat(room, bot) { Err(e) if e.contains(NONE_YET) => None, r => Some(r) }).await.unwrap_or_else(|| self.seat(room, bot)) }
    async fn at_work(&self, room: &str, bot: &str) -> Result<(Arc<Place>, String), String> {
        let (p, id) = self.seated(room, bot).await?;
        until(20, || { let all = p.core.chats.lock().unwrap(); (p.there() && all.get(&id).is_some_and(|c| c.runs.is_some() && c.status != "waiting")).then_some(()) }).await
            .ok_or_else(|| format!("{bot} is in no turn: {}", p.core.chats.lock().unwrap().get(&id).map(|c| p.record(&id, c)).unwrap_or(Value::Null)))?;
        Ok((p, id))
    }
}

/// What main.rs does, in threads of its own, whose clock is `ahead` of the wall's: every loop, and the router behind the gate of the panel on `port` (0 — any). The port it has got.
pub(super) fn begin(app: &Arc<App>, port: u16, ahead: &'static AtomicI64) -> Result<(tokio::runtime::Runtime, u16), String> {
    *app.channels.key_file.lock().unwrap() = app.data.join("internal.token");
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().on_thread_start(move || clock::of_this_thread(ahead)).build().map_err(|e| e.to_string())?;
    let a = app.clone();
    let port = rt.block_on(async move {
        let end = Instant::now() + Duration::from_secs(10);
        let l = loop { match tokio::net::TcpListener::bind(("127.0.0.1", port)).await { Ok(l) => break l, Err(e) if Instant::now() > end => return Err(format!("the port {port}: {e}")), Err(_) => tokio::time::sleep(Duration::from_millis(20)).await } };
        let port = l.local_addr().unwrap().port();
        // (in a task of the runtime: this thread keeps the clock of the wall)
        tokio::spawn(async move {
            crate::csp::start(&a); crate::flowrun::serve(&a); crate::roomrun::mark(&a); crate::readmarks::serve(&a); crate::notesover::start(a.clone());
            crate::routines::start(a.clone()); crate::hub::start(a.clone()); crate::channels::start(a.clone()); crate::bots::start(a.clone()); crate::botsleep::start(a.clone()); crate::mcprelay::start(a.clone()); crate::botinbox::start(a.clone()); crate::botwake::start(a.clone()); crate::roomrun::start(a.clone());
            // (as the edge brings a browser to it: main.rs serves its socket so)
            let gate = Arc::new(crate::panelgate::Gate::new(&a.data));
            let r = crate::panelgate::socket(crate::routes(a.clone()), &a, &gate);
            tokio::spawn(async move { axum::serve(l, r).await });
        }).await.map_err(|e| e.to_string())?;
        Ok(port)
    })?;
    Ok((rt, port))
}

// ---------- the acts ----------

/// What a check may do to a world. `room` — the id of a room or its name, `bot` — the handle of a bot, his name or id; what he is to do in a turn waits until he is in one (20 s).
///
/// - `says room bot text {usd?}`: his turn ends with it (`@handle: …` on a line of its own asks a colleague; `NO_REPLY` — nothing to add) · `fails room bot words`: with an error of the engine;
/// - `helps room bot n text`: it ends, and `n` helpers of his go on; `reports room bot`: one of them is done, and he has begun a turn for it, which `says` ends · `leaves room bot text`: a command is left running, which `reports` ends;
/// - `asks room bot command`: he waits for "Allow" · `asks room bot {tool, input}`: a question (`AskUserQuestion`), a plan (`ExitPlanMode`), any tool · the owner's
/// answer comes from the page;
/// - `limit room bot seconds`: his sign-in is used up until then, and he goes on by himself · `holds room bot word`: he waits for `slot`, `pause`, `budget`, `limit` (with no time), `settings`, `host_limit` · `goes room bot`: that is over;
/// - `alone room bot [text]`: he begins a turn of his own — and has ended it with that · `worker room bot [title]` → `{id}`: he has given something to a worker · `chat_asks workspace id command`, `chat_ends workspace id`: of a worker;
/// - `sets room bot {name, text, schedule | at | minutes, where?, result_to?, job?}` → the word of the host, `{state, reason?, limit?, data?}`: he sets a job with his tool, or changes one of his · `cancels room bot job` · `copy room bot` → what
///   his file of the jobs says of them now; `pauses bot`, `goes_on bot`: his pause;
/// - `declines workspace word`: what a bot has brought himself is not taken there, for that word — `budget`, `paused`, `stop_all`, `spending` —; without a word it is;
/// - `breaks room bot words`: his engine does not start · `hangs room bot`: it starts and never comes up; `mends room bot` · `loses room bot`: his chat is deleted there · `deaf room bot`: the next ■ leaves something of it running;
/// - `gives room bot text files`: in his turn he hands files in with his tool (`send_report`) → `{said}`, what the tool reads of it; `gives_late` — whatever he is at. `files` — `[[name, text | {b64}], …]`;
/// - `file workspace path text`: a file of the workspace itself · `lies workspace part` → `{path: sha256}` of what the rooms have laid there and has `part` in its path · `space workspace bytes | null`: so much more goes on its disk ·
///   `fills room n megabytes days name`: line `n` has one more file, so large, so many days old, and nothing in it · `left megabytes | null`: so much is free on the disk of the server · `keeps` → `{files: {name: size}, rows, litter}`: what the
///   service has of files;
/// - `chat room bot` → its record with `prompts`, all he was told, and `journal`; `chats workspace` → the records of all; `own workspace title` → `{id}`: a chat of the owner's beside them;
/// - `chat_says workspace id text {usd?}`: the chat with this id ends its turn, or one of its own, with it — one the room has let go, too: nobody finds that by its bot any more · `compresses room bot`: his engine makes the chat shorter, and what it was
///   told once is gone · `lines room n`: so many answers of the lead stand in the feed already;
/// - `workspace name stop | start | silent | answers | unknown | known | gone | old | new`: `silent` — its adapter does not answer, `unknown` — Coder does not say how it is, `gone` — it was deleted, `old` — its adapter knows no rooms;
///   `adapter name`: it begins anew, and every process with it · `wrong workspace words fault`: the next request of the service with these words in its method and address goes wrong (roomrig.rs `Fault`: `DeafBefore`, `DeafAfter`,
///   `Sick`, `Torn`; `Hold` — it waits until `go workspace`);
/// - `service down | up | restart` · `clock seconds`: it is so much later for the service · `disk full | free`: of its store · `set {accounts?, budgets?, models?, pressure?}`: what the core says of the installation · `device status | null`;
/// - `told` — what went to the phone · `feed room` — its lines in short · `rows room` — the turns as they are kept · `asked` — what the core was asked for and does not know.
async fn act(w: &Arc<World>, a: &[Value]) -> Result<Value, String> {
    let s = |i: usize| a.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    let (one, two, text) = (s(1), s(2), s(3));
    let done = |p: &Place| { p.ring(); Ok(json!({})) };
    for p in w.places.values() { p.core.clock.store(w.now() as usize, SeqCst); }
    match s(0).as_str() {
        // (the money first: the service may look between the two, and would count it a turn later)
        "says" => { let (p, c) = w.at_work(&one, &two).await?; if let Some(usd) = a.get(4).and_then(|o| o["usd"].as_f64()) { p.core.set(&c, |c| c.cost += usd - 0.05); } p.core.end(&c, "answered", &text); done(&p) }
        "fails" => { let (p, c) = w.at_work(&one, &two).await?; p.core.end(&c, "error", &text); done(&p) }
        "helps" => { let (p, c) = w.at_work(&one, &two).await?; p.core.helps(&c, a.get(3).and_then(Value::as_u64).unwrap_or(1) as usize, &s(4)); done(&p) }
        "leaves" => { let (p, c) = w.at_work(&one, &two).await?; p.core.leaves(&c, &text); done(&p) }
        "reports" => { let (p, c) = w.seated(&one, &two).await?; if p.core.chats.lock().unwrap()[&c].tasks.is_empty() { return Err(format!("{two} has left nothing at work")) } p.core.reports(&c); p.core.speaks(&c); done(&p) }
        "asks" => { let (p, c) = w.at_work(&one, &two).await?; match a.get(3) { Some(Value::Object(o)) => p.asks(&c, o.get("tool").and_then(Value::as_str).unwrap_or("Bash"), o.get("input").cloned().unwrap_or(json!({}))), _ => p.asks(&c, "Bash", json!({ "command": text, "description": "Run it" })) } done(&p) }
        "limit" => { let (p, c) = w.at_work(&one, &two).await?; let until = (w.now() + a.get(3).and_then(Value::as_i64).ok_or("limit: seconds")?) * 1000; p.core.set(&c, |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": "limit", "limit_until": until }); }); done(&p) }
        "holds" => { let (p, c) = w.at_work(&one, &two).await?; p.core.set(&c, |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": text }); }); done(&p) }
        "goes" => { let (p, c) = w.seated(&one, &two).await?; p.core.set(&c, goes); done(&p) }
        "alone" => { let (p, c) = w.seated(&one, &two).await?; if p.core.chats.lock().unwrap()[&c].runs.is_some() { return Err(format!("{two} is in a turn")) } p.core.alone(&c); if !text.is_empty() { p.core.end(&c, "answered", &text); } done(&p) }
        "chat_says" => { let p = w.place(&one)?; if !p.core.chats.lock().unwrap().contains_key(&two) { return Err(format!("no such chat: {two}")) } if let Some(usd) = a.get(4).and_then(|o| o["usd"].as_f64()) { p.core.set(&two, |c| c.cost += usd - 0.05); } p.core.end(&two, "answered", &text); done(&p) }
        "compresses" => { let (p, c) = w.seated(&one, &two).await?; p.core.set(&c, |c| { c.put(json!({ "kind": "system", "subtype": "compact_boundary" })); }); done(&p) }
        "lines" => {
            let (app, r, n) = (w.app(), w.room(&one)?, a.get(2).and_then(Value::as_i64).ok_or("lines: how many")?);
            app.store.tx(|c| { for k in 1..=n { rooms::add(c, &r.id, &rooms::Line { kind: "answer".into(), bot: r.lead.clone(), text: format!("Line {k}."), data: json!({ "asks": [], "for": [] }), at: w.now() * 1000, ..Default::default() })?; } Ok(()) }).map_err(|e| format!("{e:#}"))?;
            crate::roomrun::changed(&app, &r.id); Ok(json!({}))
        }
        "worker" => { let (p, c) = w.seated(&one, &two).await?; let b = p.core.chats.lock().unwrap()[&c].made["bot"]["id"].as_str().unwrap_or("").to_string(); let id = p.core.worker(&b, &c); if !text.is_empty() { p.core.set(&id, |c| c.made["title"] = json!(text)); } p.ring(); Ok(json!({ "id": id })) }
        "sets" | "cancels" => {
            let (p, c) = w.seated(&one, &two).await?;
            let bot = p.core.chats.lock().unwrap()[&c].made["bot"]["id"].as_str().unwrap_or("").to_string();
            let (kind, data) = if s(0) == "sets" { ("job_set", a.get(3).cloned().filter(Value::is_object).ok_or("sets: {name, text, schedule | at | minutes}")?) } else { ("job_cancel", json!({ "job": a.get(3).and_then(Value::as_i64).ok_or("cancels: the number of the job")? })) };
            let n = p.numbers.fetch_add(1, SeqCst) + 1;
            p.asking.lock().unwrap().push((bot, json!({ "n": n, "epoch": "rig", "kind": kind, "chat": c, "data": data, "at": chrono::Utc::now().timestamp_millis() + w.ahead.load(SeqCst) * 1000 })));
            p.ring();
            // (his tool waits for the word of the host)
            until(20, || p.outcomes.lock().unwrap().remove(&n)).await.ok_or_else(|| format!("the host says nothing to request {n}"))
        }
        "pauses" | "goes_on" => { let app = w.app(); let mut all = app.store.get_kv("bots").map_err(|e| format!("{e:#}"))?.ok_or("no bots")?; for b in all.as_array_mut().into_iter().flatten().filter(|b| b["slug"] == one || b["name"] == one || b["id"] == one) { b["paused"] = json!(s(0) == "pauses"); } app.store.put_kv("bots", &all).map_err(|e| format!("{e:#}"))?; Ok(json!({})) }
        "declines" => { *w.place(&one)?.core.declines.lock().unwrap() = Some(two).filter(|w| !w.is_empty()); Ok(json!({})) }
        "copy" => { let (p, c) = w.seated(&one, &two).await?; let slug = crate::bots::all(&w.app()).into_iter().find(|b| Some(b.id.as_str()) == p.core.chats.lock().unwrap()[&c].made["bot"]["id"].as_str()).map(|b| b.slug).unwrap_or_default(); let f = p.core.files.lock().unwrap().iter().find(|(k, _)| k.ends_with(&format!("{slug}/jobs.json"))).map(|(_, t)| t.clone()).ok_or("he has no such file yet")?; serde_json::from_str(&f).map_err(|e| e.to_string()) }
        "chat_asks" | "chat_ends" => { let p = w.place(&one)?; if !p.core.chats.lock().unwrap().contains_key(&two) { return Err(format!("no such chat: {two}")) } if s(0) == "chat_asks" { p.asks(&two, "Bash", json!({ "command": text, "description": "Run it" })); } else { p.core.set(&two, |c| { c.status = "exited".into(); c.extra = json!({}); }); } done(&p) }
        "breaks" => { let (p, c) = w.seated(&one, &two).await?; p.core.set(&c, |c| { c.dead = true; c.status = "exited".into(); c.extra = json!({ "failed": text }); }); done(&p) }
        "hangs" => { let (p, c) = w.seated(&one, &two).await?; p.core.set(&c, |c| c.hangs = true); done(&p) }
        "mends" => { let (p, c) = w.seated(&one, &two).await?; p.core.set(&c, |c| { (c.dead, c.hangs) = (false, false); c.status = "idle".into(); c.extra = json!({}); }); done(&p) }
        "loses" => { let (p, c) = w.seated(&one, &two).await?; p.core.chats.lock().unwrap().remove(&c); p.core.v.fetch_add(1, SeqCst); done(&p) }
        "deaf" => { let (p, _) = w.seated(&one, &two).await?; p.core.deaf.fetch_add(1, SeqCst); Ok(json!({})) }
        "gives" | "gives_late" => {
            let (p, c) = if s(0) == "gives" { w.at_work(&one, &two).await? } else { w.seated(&one, &two).await? };
            let at = format!("/home/coder/.cloudos/outbox/{c}");
            // (agentd botrequests.rs `put_report`: into an open box alone, all of it in one moment; the tool waits for the word of the service)
            until(20, || p.core.read(&format!("{at}/.open")).map(|_| ())).await.ok_or("his box is shut")?;
            let name = format!("r-{}", p.core.made.fetch_add(1, SeqCst) + 1);
            let mut all = vec![(format!("{at}/{name}/report.md"), text.clone().into_bytes())];
            for f in a.get(4).and_then(Value::as_array).into_iter().flatten() { all.push((format!("{at}/{name}/files/{}", f[0].as_str().ok_or("files: [[name, text | {b64}], …]")?), bytes_of(&f[1])?)); }
            p.core.put_all(all);
            p.ring();
            let said = until(20, || p.core.read(&format!("{at}/{name}.status"))).await.ok_or("nothing is said of it")?;
            Ok(json!({ "said": String::from_utf8_lossy(&said) }))
        }
        "file" => { w.place(&one)?.core.files.lock().unwrap().insert(two, text); Ok(json!({})) }
        "lies" => { let c = &w.place(&one)?.core; Ok(json!(c.lies(&two).into_iter().filter(|p| p.contains("/agentverse-files/")).map(|p| { use sha2::Digest; let b = c.read(&p).unwrap_or_default(); (p, sha2::Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect::<String>()) }).collect::<BTreeMap<_, _>>())) }
        "space" => { *w.place(&one)?.core.space.lock().unwrap() = a.get(2).and_then(Value::as_u64).map(|n| n as usize); Ok(json!({})) }
        "fills" => {
            let (app, n, size, days) = (w.app(), a.get(2).and_then(Value::as_i64).ok_or("fills: room n megabytes days name")?, a.get(3).and_then(Value::as_i64).unwrap_or(1) * 1024 * 1024, a.get(4).and_then(Value::as_i64).unwrap_or(0));
            let (id, room, at) = (uuid::Uuid::new_v4().simple().to_string(), w.room(&one)?.id, (w.now() - days * 86_400) * 1000);
            std::fs::create_dir_all(app.data.join("files")).and_then(|_| std::fs::File::create(crate::uploads::path(&app, &id))?.set_len(size as u64)).map_err(|e| e.to_string())?;
            app.store.tx(|c| Ok(c.execute("INSERT INTO room_files (file, room, n, name, mime, size, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", rusqlite::params![id, room, n, s(5), crate::roomfiles::kind(&s(5), b""), size, at])?)).map_err(|e| format!("{e:#}"))?;
            crate::roomrun::changed(&app, &room);
            Ok(json!({ "file": id }))
        }
        "left" => { *w.app().channels.reports.files.host.says.lock().unwrap() = a.get(1).and_then(Value::as_i64).map(|n| n * 1024 * 1024); Ok(json!({})) }
        "keeps" => {
            let app = w.app(); let of = |sql: &str| app.store.read(|c| Ok(c.prepare(sql)?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).map_err(|e| format!("{e:#}"));
            let files: BTreeMap<String, u64> = std::fs::read_dir(app.data.join("files")).into_iter().flatten().flatten().filter_map(|e| Some((e.file_name().into_string().ok()?, e.metadata().ok()?.len()))).collect();
            Ok(json!({ "files": files, "rows": of("SELECT name || CASE WHEN gone THEN ' gone' ELSE '' END || CASE WHEN n = 0 THEN ' nowhere' ELSE '' END FROM room_files ORDER BY rowid")?, "litter": of("SELECT path FROM room_litter ORDER BY path")? }))
        }
        "chat" => {
            let (p, id) = w.seated(&one, &two).await?; let c = p.core.chats.lock().unwrap()[&id].clone(); let mut v = p.record(&id, &c);
            v["prompts"] = json!(c.journal.iter().filter(|e| e["kind"] == "user").filter_map(|e| e["content"][0]["text"].as_str()).collect::<Vec<_>>()); v["journal"] = json!(p.journal(&id, 0, w.now())); Ok(v)
        }
        "chats" => { let p = w.place(&one)?; Ok(json!(p.records(w.now()))) }
        "own" => { let p = w.place(&one)?; let id = own(&p, json!({ "title": two, "agent": "claude" }), w.now()); p.ring(); Ok(json!({ "id": id })) }
        "workspace" => {
            let p = w.place(&one)?;
            match two.as_str() { "stop" => p.leaves("stopped"), "gone" => p.leaves("gone"), "start" => p.returns(), "unknown" => *p.status.lock().unwrap() = "unknown: coder: 502".into(), "known" => *p.status.lock().unwrap() = "running".into(), "silent" => p.core.away.store(true, SeqCst), "answers" => p.core.away.store(false, SeqCst), "old" => p.core.old.store(true, SeqCst), "new" => p.core.old.store(false, SeqCst), _ => return Err(format!("a workspace does not {two}")) }
            w.moved.fetch_add(1, SeqCst); done(&p)
        }
        "adapter" => { let p = w.place(&one)?; p.begins_anew(); p.anew.fetch_add(1, SeqCst); done(&p) }
        "wrong" => { let f = match text.as_str() { "DeafBefore" => Fault::DeafBefore, "DeafAfter" => Fault::DeafAfter, "Sick" => Fault::Sick, "Torn" => Fault::Torn, "Hold" => Fault::Hold, _ => return Err(format!("no such fault: {text}")) }; w.place(&one)?.core.wrong(&two, f); Ok(json!({})) }
        "go" => { w.place(&one)?.core.go.notify_one(); Ok(json!({})) }
        "service" => { match one.as_str() { "down" => w.down().await, "up" => w.up().await?, "restart" => { w.down().await; w.up().await? } _ => return Err(format!("the service does not {one}")) } if one != "down" { until(20, || w.ready().then_some(())).await; } Ok(json!({})) }
        "clock" => { w.ahead.fetch_add(a.get(1).and_then(Value::as_i64).ok_or("clock: seconds")?, SeqCst); let app = w.app(); for (name, p) in &w.places { crate::botinbox::look_now(&app, name); crate::roomrun::frame(&app, name); p.ring(); } w.ticks().await; Ok(json!({ "now": w.now() })) }
        "disk" => { w.app().store.read_only(one == "full"); Ok(json!({})) }
        "set" => { for (k, v) in a.get(1).and_then(Value::as_object).ok_or("set: {what: …}")? { w.says.lock().unwrap()[k.as_str()] = v.clone(); } w.moved.fetch_add(1, SeqCst); Ok(json!({})) }
        "device" => { let app = w.app(); for d in crate::push::subs(&app.store) { crate::push::remove(&app.store, &d.endpoint).unwrap(); } if let Some(code) = a.get(1).and_then(Value::as_u64) { crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{}/push/{code}", w.front))).unwrap(); } Ok(json!({})) }
        "told" => { let mut l = w.told.lock().unwrap().clone(); l.extend(w.app().push.sent.lock().unwrap().iter().cloned()); Ok(json!(l)) }
        "feed" | "rows" => {
            let (app, id) = (w.app(), w.room(&one)?.id);
            Ok(if s(0) == "feed" { json!(told(&app, &id)) } else { json!(super::turns(&app, &id).iter().map(|t| format!("{t:?}")).collect::<Vec<_>>()) })
        }
        "asked" => Ok(json!(*w.asked.lock().unwrap())),
        other => Err(format!("no such act: {other}")),
    }
}
/// The bytes of a file: its text, or `{b64}`.
fn bytes_of(v: &Value) -> Result<Vec<u8>, String> { use base64::Engine; match v["b64"].as_str() { Some(b) => base64::engine::general_purpose::STANDARD.decode(b).map_err(|e| e.to_string()), None => Ok(v.as_str().ok_or("a file: its text, or {b64}")?.as_bytes().to_vec()) } }
/// A chat that is no room's.
fn own(p: &Place, made: Value, at: i64) -> String { let id = format!("5e57{:04}-0000-4000-8000-000000000000", p.core.made.fetch_add(1, SeqCst) + 1); p.core.chats.lock().unwrap().insert(id.clone(), Chat { made, status: "idle".into(), extra: json!({}), at: at as usize, ..Default::default() }); p.core.v.fetch_add(1, SeqCst); id }

// ---------- the core, as the service and the page see it ----------

fn core_of(w: Arc<World>) -> Router {
    Router::new()
        .route("/api/projects", get(|State(w): W| async move { Json(w.places.iter().filter(|(_, p)| p.known()).map(|(name, p)| project(name, p)).collect::<Vec<_>>()) }))
        .route("/api/projects/{p}", get(|State(w): W, Path(name): Path<String>| async move { match w.places.get(&name).filter(|p| p.known()) { Some(p) => ok(project(&name, p)), None => no(404, format!("project {name} not found")) } }))
        .route("/api/projects/{p}/workspace/{what}", post(|State(w): W, Path((name, what)): Path<(String, String)>| async move { let Some(p) = w.places.get(&name).filter(|p| p.known()) else { return no(404, format!("project {name} not found")) }; if what == "start" { p.returns(); } else { p.leaves("stopped"); } w.moved.fetch_add(1, SeqCst); ok(project(&name, p)) }))
        .route("/api/projects/{p}/events", get(|State(w): W, Path(name): Path<String>, ws: WebSocketUpgrade| async move { match w.places.get(&name) { Some(p) if p.there() => { let p = p.clone(); ws.on_upgrade(move |s| events(w, p, s)) } _ => no(502, "agentd does not answer").into_response() } }))
        .route("/api/projects/{p}/sessions/{id}/ws", get(|State(w): W, Path((name, id)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>, ws: WebSocketUpgrade| async move {
            match w.places.get(&name) { Some(p) if p.there() && p.core.chats.lock().unwrap().contains_key(&id) => { let p = p.clone(); let since = q.get("since").and_then(|s| s.parse().ok()).unwrap_or(0); ws.on_upgrade(move |s| attached(w, p, id, since, s)) } _ => no(404, LOST).into_response() } }))
        // the owner's answer to a request (agentd session.rs `answer`)
        .route("/api/projects/{p}/sessions/{id}/permission", post(|State(w): W, Path((name, id)): Path<(String, String)>, Json(b): Json<Value>| async move {
            let Some(p) = w.places.get(&name).filter(|p| p.there() && p.core.chats.lock().unwrap().contains_key(&id)) else { return no(404, LOST) };
            let Some(asked) = ({ let mut all = p.asks.lock().unwrap(); let q = all.get_mut(&id); q.and_then(|q| { let i = q.iter().position(|x| x["request_id"] == b["request_id"])?; Some(q.remove(i)) }) }) else { return no(500, "agentd: 500 — there is no request that waits") };
            let e = json!({ "kind": "permission_result", "request_id": b["request_id"], "tool_name": asked["tool_name"], "behavior": b["behavior"], "remember": false });
            p.core.set(&id, |c| { c.put(e.clone()); goes(c); if c.runs.is_none() { c.status = "working".into(); } }); p.ring(); ok(e)
        }))
        .route("/api/projects/{p}/sessions/{id}/control", post(|| async { Json(json!({ "maxTokens": 1000000, "totalTokens": 40000, "percentage": 4 })) }))
        .route("/api/projects/{p}/{*rest}", any(passed_on))
        .route("/api/system/pressure/state", get(|State(w): W| async move { Json(json!([{ "moved": w.moved.load(SeqCst) }])) }))
        .route("/api/accounts", get(|State(w): W| async move { Json(json!({ "accounts": w.says.lock().unwrap()["accounts"], "defaults": {}, "blocked": {}, "auto": {} })) }))
        .route("/api/agents/budgets/state", get(|State(w): W| async move { Json(w.says.lock().unwrap()["budgets"].clone()) }))
        .route("/api/gate/models", get(|State(w): W| async move { Json(json!({ "targets": [{ "app": "litellm", "title": "Gateway", "models": w.says.lock().unwrap()["models"] }] })) }))
        .route("/push/{code}", post(|Path(code): Path<u16>, _b: Bytes| async move { StatusCode::from_u16(code).unwrap() }))
        .fallback(|State(w): W, m: Method, u: Uri| async move {
            let path = u.path().trim_start_matches("/api").to_string();
            let said = of_the_installation(&m, &path, &w.says.lock().unwrap());
            said.map(ok).unwrap_or_else(|| { w.asked.lock().unwrap().push(format!("{m} {path}")); no(404, "no such path") })
        })
        // (a file of the largest size: cloudd api.rs)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(w)
}
fn project(name: &str, p: &Place) -> Value { json!({ "name": name, "kind": "workspace", "spec": { "description": "", "hidden": false }, "workspace": { "id": format!("w-{name}"), "status": *p.status.lock().unwrap(), "apps": [] } }) }
/// Everything else of a workspace: what the rooms and the bots ask goes to its own core (roomrig.rs), whose faults and refusals are its own; the rest is said here. Whoever listens hears of a change.
async fn passed_on(State(w): W, Path((name, rest)): Path<(String, String)>, m: Method, u: Uri, body: Bytes) -> Response {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let Some(p) = w.places.get(&name).filter(|p| p.known()).cloned() else { return no(404, format!("project {name} not found")).into_response() };
    let at = w.now();
    p.core.clock.store(at as usize, SeqCst);
    let (parts, sent): (Vec<&str>, Value) = (rest.split('/').collect(), serde_json::from_slice(&body).unwrap_or(Value::Null));
    if p.core.stopped.load(SeqCst) { return no(500, format!("workspace {name} is not running")).into_response() }
    if p.core.away.load(SeqCst) { return no(502, "agentd does not answer: connection refused").into_response() }
    match parts[..] {
        ["sessions", id] if m == Method::GET => {
            p.records(at);
            let Some(c) = p.core.chats.lock().unwrap().get(id).cloned() else { return no(404, LOST).into_response() };
            let v = p.record(id, &c); let agent = v["agent"].clone();
            return ok(json!({ "info": v, "pending": p.asks.lock().unwrap().get(id).cloned().unwrap_or_default(), "caps": { "provider": agent, "commands": [], "models": [], "efforts": [], "modes": ["default"] } })).into_response()
        }
        ["sessions"] if m == Method::POST && sent["origin"] != "room" => { let id = own(&p, sent.clone(), at); p.ring(); return ok(json!({ "id": id, "title": sent["title"], "status": "starting", "alive": true, "bot": sent["bot"], "agent": sent["agent"], "origin": sent["origin"] })).into_response() }
        ["sessions", ..] | ["agentd"] | ["fs"] | ["fs", "file" | "mkdir"] | ["bots", _, "inbox"] => {}
        ["engines"] => { let e = |id: &str, title: &str| json!({ "id": id, "title": title, "protocol": id, "icon": id, "bin": id, "npm": [], "installed": true, "path": null, "version": null, "missing": [], "login_hint": "", "model_flag": "--model", "bot": null, "worker": null }); return ok(json!([e("claude", "Claude Code"), e("codex", "Codex"), e("pi", "pi")])).into_response() }
        ["ptys"] => return ok(json!([])).into_response(),
        // what the bots ask of the host, and its word on it: past the core of roomrig.rs
        ["bots", "requests"] => return ok(p.requests()).into_response(),
        ["bots", bot, "requests", n, "outcome"] if m == Method::POST => return p.outcome(bot, n, &sent).into_response(),
        ["git", ..] => return ok(json!({ "branch": "main", "entries": [], "ahead": 0, "behind": 0, "worktrees": [], "branches": [] })).into_response(),
        _ => { w.asked.lock().unwrap().push(format!("{m} /projects/{name}/{rest}")); return no(404, "agentd: 404 — not found").into_response() }
    }
    let mut r = HTTP.get_or_init(reqwest::Client::new).request(m.clone(), format!("{}{}", p.base, u.path_and_query().map(|q| q.as_str()).unwrap_or("")));
    if !body.is_empty() { r = r.header("content-type", "application/json").body(body); }
    let Ok(r) = r.send().await else { return no(502, "agentd does not answer").into_response() };
    let code = r.status();
    if parts[0] == "fs" { let b = r.bytes().await.unwrap_or_default(); return (code, b).into_response() }
    let mut v: Value = r.json().await.unwrap_or(Value::Null);
    if code.is_success() {
        match parts[..] {
            // (a list that broke off on its way stays as it came)
            ["sessions"] if m == Method::GET && v.as_array().is_some_and(|l| !l.is_empty()) => v = json!(p.records(at)),
            // (its bots can ask the host for a job, and the runs of their jobs are known to it)
            ["agentd"] => for k in ["bot_requests", "bot_jobs"] { v[k] = json!(1); },
            ["sessions", id, "events"] => for e in v.as_array_mut().into_iter().flatten() { *e = p.stamped(id, e.take(), at); },
            ["sessions", id, "engine"] => if let Some(c) = p.core.chats.lock().unwrap().get_mut(id) { c.made["agent"] = sent["agent"].clone(); },
            _ => {}
        }
    }
    if m != Method::GET { p.ring(); }
    (code, Json(v)).into_response()
}
/// The event socket of a workspace: all its records at every change, until its adapter goes.
async fn events(w: Arc<World>, p: Arc<Place>, mut s: WebSocket) {
    let (mut bell, was) = (p.bell.subscribe(), p.anew.load(SeqCst));
    loop {
        if !p.there() || p.anew.load(SeqCst) != was { return }
        let list = p.records(w.now());
        if s.send(Message::Text(json!({ "kind": "snapshot", "sessions": list, "ptys": [], "engines_v": 1, "inbox_v": p.core.v.load(SeqCst), "requests_v": p.numbers.load(SeqCst) }).to_string().into())).await.is_err() { return }
        loop { tokio::select! { r = bell.changed() => { if r.is_err() { return } break } m = s.recv() => if !matches!(m, Some(Ok(_))) { return } } }
    }
}
/// The socket of an open chat (agentd main.rs `session_ws`): the greeting, what the page has not seen, then what comes.
async fn attached(w: Arc<World>, p: Arc<Place>, id: String, since: i64, mut s: WebSocket) {
    let mut bell = p.bell.subscribe();
    let Some(c) = p.core.chats.lock().unwrap().get(&id).cloned() else { return };
    let first = p.journal(&id, since, w.now()).unwrap_or_default();
    let mut last = first.last().and_then(|e| e["seq"].as_i64()).unwrap_or(since);
    let pending = p.asks.lock().unwrap().get(&id).cloned().unwrap_or_default();
    if s.send(Message::Text(json!({ "kind": "hello", "protocol": 1, "info": p.record(&id, &c), "pending": pending, "replay": first.len(), "lite": true }).to_string().into())).await.is_err() { return }
    for e in first { if s.send(Message::Text(e.to_string().into())).await.is_err() { return } }
    loop {
        tokio::select! {
            r = bell.changed() => { if r.is_err() || !p.there() { return } let Some(l) = p.journal(&id, last, w.now()) else { return }; for e in l { last = e["seq"].as_i64().unwrap_or(last); if s.send(Message::Text(e.to_string().into())).await.is_err() { return } } }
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
        .route("/worlds", post(|State(r): R, Json(b): Json<Value>| async move { let w = World::new(&b).await; if let Ok(w) = &w { until(20, || w.ready().then_some(())).await; } said(w.map(|w| {
            let id = r.next.fetch_add(1, SeqCst) + 1;
            let page = format!("http://127.0.0.1:{}/agents/", w.port.load(SeqCst));
            let bots: serde_json::Map<String, Value> = crate::bots::all(&w.app()).into_iter().map(|b| (b.slug, json!(b.id))).collect();
            let rooms: serde_json::Map<String, Value> = w.app().store.read(|c| rooms::rooms(c, "1", &[])).unwrap_or_default().into_iter().map(|r| (r.name, json!(r.id))).collect();
            r.worlds.lock().unwrap().insert(id, w);
            json!({ "id": id, "page": page, "bots": bots, "rooms": rooms })
        })) }))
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
    let n = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let idle = Duration::from_secs(n("ROOM_RIG_IDLE", 900));
    let l = tokio::net::TcpListener::bind(("127.0.0.1", n("ROOM_RIG_PORT", 0) as u16)).await.unwrap();
    println!("\nROOM RIG http://{}", l.local_addr().unwrap());
    let r = Arc::new(Rig { worlds: Default::default(), next: Default::default(), last: Mutex::new(Instant::now()), quit: Default::default() });
    { let x = rig(r.clone()); tokio::spawn(async move { axum::serve(l, x).await }); }
    loop { tokio::select! { _ = r.quit.notified() => break, _ = tokio::time::sleep(Duration::from_secs(5)) => if r.last.lock().unwrap().elapsed() > idle { break } } }
    let left: Vec<Arc<World>> = r.worlds.lock().unwrap().drain().map(|x| x.1).collect();
    for w in left { w.down().await; let _ = std::fs::remove_dir_all(&w.dir); }
}

/// A world by itself, without a browser. A room made over its routes: the lead calls two; one leaves a helper at work, the other meets his limit; the service goes down in the middle and finds both where they are;
/// an hour is not waited for; the lead asks for leave and gets it past the page; ■ ends what the next message began. All of it the service hears over the event socket and its own loops.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_goes_through_the_whole_service() {
    let w = World::new(&json!({ "rooms": [{ "name": "The other one", "bots": ["lira", "gnom"], "lead": "gnom", "everyone": true }] })).await.unwrap();
    let (base, http) = (format!("http://127.0.0.1:{}/agents/api", w.port.load(SeqCst)), reqwest::Client::new());
    let a = |l: Value| { let w = w.clone(); async move { act(&w, l.as_array().unwrap()).await.unwrap() } };
    let ask = |m: Method, path: String, b: Value| { let r = http.request(m, format!("{base}{path}")).json(&b); async move { let r = r.send().await.unwrap(); let code = r.status(); let v: Value = r.json().await.unwrap_or(Value::Null); assert!(code.is_success(), "{code} {v}"); v } };
    let ready = || async { assert!(until(20, || w.ready().then_some(())).await.is_some(), "the service has begun") };
    ready().await;
    let id = ask(Method::POST, "/rooms".into(), json!({ "rid": "room-one", "workspace": WS, "name": "Release 1.4", "bots": [super::P, super::S, super::L], "lead": super::P })).await["room"]["id"].as_str().unwrap().to_string();
    let other = ask(Method::GET, "/rooms".into(), Value::Null).await["rooms"].as_array().unwrap().iter().find(|r| r["name"] == "The other one").cloned().unwrap();
    assert_eq!((other["workspace"].as_str(), other["lead"].as_str(), other["everyone"].as_bool(), other["bots"].as_array().unwrap().len()), (Some(WS), Some("d1b2c3d4e5f6"), Some(true), 2));
    let say = |rid: &str, text: &str| ask(Method::POST, format!("/rooms/{id}/messages"), json!({ "rid": rid, "text": text, "shown": [super::P] }));
    let comes = |want: Vec<&'static str>| { let (w, id) = (w.clone(), id.clone()); async move { let is = until(30, || (told(&w.app(), &id) == want).then_some(())).await; assert!(is.is_some(), "{want:?}: {:?}\n{:?}", told(&w.app(), &id), super::turns(&w.app(), &id)); } };
    let waits = |bot: &'static str, word: &'static str| { let (w, id) = (w.clone(), id.clone()); async move { let is = until(30, || super::turns(&w.app(), &id).iter().any(|t| t.bot == bot && t.waits_for.as_deref() == Some(word)).then_some(())).await; assert!(is.is_some(), "{word}: {:?}", super::turns(&w.app(), &id)); } };
    say("m1", "What keeps the release from going out?").await;
    a(json!(["says", id, "pilot", "Calling.\n@sova: payment\n@lira: description"])).await;
    a(json!(["helps", id, "lira", 1, "Started one."])).await;
    a(json!(["limit", id, "sova", 3600])).await;
    waits(super::S, "limit").await;
    a(json!(["service", "restart"])).await;
    assert!(w.ready());
    comes(vec!["me: What keeps the release from going out?", "P: Calling. →S payment →L description"]).await;
    a(json!(["clock", 3601])).await;
    a(json!(["says", id, "sova", "The payment is clean."])).await;
    comes(vec!["me: What keeps the release from going out?", "P: Calling. →S payment →L description", "S: The payment is clean."]).await;
    a(json!(["reports", "Release 1.4", "Lira"])).await;
    a(json!(["says", id, "lira", "Done, six lines."])).await;
    a(json!(["clock", 30])).await;
    a(json!(["asks", id, "pilot", "npm test"])).await;
    waits(super::P, "owner").await;
    let chat = a(json!(["chat", id, "pilot"])).await;
    assert_eq!((chat["status"].as_str(), chat["prompts"].as_array().unwrap().len(), chat["silent"].as_bool()), (Some("waiting"), 2, None));
    let q = ask(Method::GET, format!("/core/projects/{WS}/sessions/{}", chat["id"].as_str().unwrap()), Value::Null).await["pending"][0].clone();
    assert_eq!((q["tool_name"].as_str(), q["input"]["command"].as_str()), (Some("Bash"), Some("npm test")));
    ask(Method::POST, format!("/core/projects/{WS}/sessions/{}/permission", chat["id"].as_str().unwrap()), json!({ "request_id": q["request_id"], "behavior": "allow" })).await;
    a(json!(["says", id, "pilot", "One thing was in the way."])).await;
    comes(vec!["me: What keeps the release from going out?", "P: Calling. →S payment →L description", "S: The payment is clean.", "L: Done, six lines.", "P: One thing was in the way."]).await;
    assert!(until(20, || w.app().push.sent.lock().unwrap().iter().any(|p| p["title"] == "Release 1.4: the answer is ready").then_some(())).await.is_some());
    say("m2", "more").await;
    assert!(w.at_work(&id, "pilot").await.is_ok());
    ask(Method::POST, format!("/rooms/{id}/stop"), json!({})).await;
    let is = until(30, || (told(&w.app(), &id).last().unwrap() == "[stopped]" && super::turns(&w.app(), &id).iter().all(|t| t.is == crate::roomrules::Is::Done)).then_some(())).await;
    assert!(is.is_some(), "{:?}", told(&w.app(), &id));
    w.down().await;
    let _ = std::fs::remove_dir_all(&w.dir);
}
