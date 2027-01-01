//! The real three together (read by somebody who has not written it): the adapter's own program (real.rs says how it is run), this service with every loop main.rs
//! starts, and — for a browser — the page as it is built, which the service itself serves. How many answers the owner has not read is held here against what was
//! said to him: each end of a turn the adapter knows, a restart of it, an edit, a fork, a chat that goes to another workspace.
//!
//!     cargo build --manifest-path agentd/Cargo.toml
//!     AGENTD=<…/cloudos-agentd> cargo test --manifest-path agents/Cargo.toml -- --ignored --nocapture roomrig::marks
//!
//! `a_service_for_a_browser` (the page is built into agents/ui/dist before) prints `MARKS RIG http://127.0.0.1:<port>` and goes on until `POST /quit`, or until nobody has asked it anything for ten minutes;
//! `MARKS_RIG_PORT` — that port. On that address: `POST /worlds` → `{id, page}`; `POST /worlds/{id} [act, …]` → what came of it; `DELETE /worlds/{id}`. The acts are at `act`.
use super::live::{begin, KEY};
use super::real::{no, passed_on, pumped, Real};
use super::{L, P, S};
use crate::flowrig::live::{of_the_installation, until};
use crate::App;
use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU16, AtomicUsize, Ordering::SeqCst};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const A: &str = "shop";
const B: &str = "site";

/// The workspaces of a world, each with an adapter of its own.
struct Places(Vec<(&'static str, Arc<Real>)>, /// how the cards of the canvas stand
    Mutex<Value>);
impl Places { fn of(&self, name: &str) -> Option<Arc<Real>> { self.0.iter().find(|p| p.0 == name).map(|p| p.1.clone()) } }
type W = State<Arc<Places>>;
fn project(name: &str, r: &Real) -> Value { json!({ "name": name, "kind": "workspace", "spec": { "description": "", "hidden": false }, "workspace": { "id": format!("w-{name}"), "status": if r.off.load(SeqCst) { "stopped" } else { "running" }, "apps": [] } }) }

/// The core: a door to the adapters (real.rs), with the sockets of the chats and the way of a chat from one workspace to another (cloudd api.rs `session_move`).
fn door(w: Arc<Places>) -> Router {
    async fn socket(w: Arc<Places>, name: String, at: String, ws: WebSocketUpgrade) -> Response {
        let Some(r) = w.of(&name).filter(|r| !r.off.load(SeqCst)) else { return no(502, "agentd does not answer") };
        match tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}{at}", r.port)).await { Ok((up, _)) => ws.on_upgrade(move |s| pumped(s, up)), Err(_) => no(502, "agentd does not answer") }
    }
    async fn moved(w: Arc<Places>, name: String, id: String, to: String) -> Option<Value> {
        let (from, to_) = (w.of(&name)?, w.of(&to)?);
        let at = |r: &Real, path: &str| format!("http://127.0.0.1:{}/v1/sessions/{path}", r.port);
        let tar = from.http.get(at(&from, &format!("{id}/export"))).send().await.ok()?.bytes().await.ok()?;
        let r = from.http.post(at(&to_, "import")).header("content-type", "application/x-tar").body(tar).send().await.ok()?;
        if !r.status().is_success() { panic!("import: {} {}", r.status(), r.text().await.unwrap_or_default()) }
        let info = r.json::<Value>().await.ok()?;
        let gone = from.http.delete(at(&from, &id)).send().await.ok()?.status().is_success();
        Some(json!({ "project": to, "session": info, "source_removed": gone }))
    }
    Router::new()
        .route("/api/projects", get(|State(w): W| async move { Json(w.0.iter().map(|(n, r)| project(n, r)).collect::<Vec<_>>()) }))
        .route("/api/projects/{p}", get(|State(w): W, Path(p): Path<String>| async move { match w.of(&p) { Some(r) => Json(project(&p, &r)).into_response(), None => no(404, "project not found") } }))
        .route("/api/projects/{p}/workspace/{what}", post(|State(w): W, Path((p, what)): Path<(String, String)>| async move { let r = w.of(&p).unwrap(); let was = r.off.swap(what != "start", SeqCst); if what == "start" { if was { r.up(); } } else { r.down(); } Json(project(&p, &r)) }))
        .route("/api/projects/{p}/events", get(|State(w): W, Path(p): Path<String>, ws: WebSocketUpgrade| socket(w, p, "/v1/events".into(), ws)))
        .route("/api/projects/{p}/sessions/{id}/ws", get(|State(w): W, Path((p, id)): Path<(String, String)>, u: Uri, ws: WebSocketUpgrade| socket(w, p, format!("/v1/sessions/{id}/ws{}", u.query().map(|q| format!("?{q}")).unwrap_or_default()), ws)))
        .route("/api/projects/{p}/sessions/{id}/move", post(|State(w): W, Path((p, id)): Path<(String, String)>, Json(b): Json<Value>| async move { match moved(w, p, id, b["to"].as_str().unwrap_or("").into()).await { Some(v) => Json(v).into_response(), None => no(500, "it did not move") } }))
        .route("/api/projects/{p}/{*rest}", any(|State(w): W, Path((p, rest)): Path<(String, String)>, m: Method, u: Uri, b: Bytes| async move { match w.of(&p) { Some(r) => passed_on(State(r), Path((p, rest)), m, u, b).await, None => no(404, "project not found") } }))
        .route("/api/agents/layout", get(|State(w): W| async move { Json(w.1.lock().unwrap().clone()) }).put(|State(w): W, Json(b): Json<Value>| async move { *w.1.lock().unwrap() = b; Json(json!({})) }))
        .route("/api/accounts", get(|| async { Json(json!({ "accounts": [], "defaults": {}, "blocked": {}, "auto": {} })) }))
        .route("/api/agents/budgets/state", get(|| async { Json(json!([])) }))
        .route("/api/gate/models", get(|| async { Json(json!({ "targets": [] })) }))
        .fallback(|m: Method, u: Uri| async move { match of_the_installation(&m, u.path().trim_start_matches("/api"), &json!({})) { Some(v) => Json(v).into_response(), None => no(404, "no such path") } })
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(w)
}

pub struct Three { places: Arc<Places>, app: Arc<App>, rt: Option<tokio::runtime::Runtime>, port: AtomicU16, ahead: &'static AtomicI64, http: reqwest::Client, dir: PathBuf, push: String,
    /// what went to the devices by services that are down by now
    told: Mutex<Vec<(String, Value)>> }
impl Three {
    async fn new() -> Three {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (app, dir) = crate::ids::tests::app_at(format!("http://{}", l.local_addr().unwrap()));
        let places = Arc::new(Places([A, B].map(|n| (n, Real::new())).to_vec(), Mutex::new(json!({ "cards": [], "cols": 0, "groups": {} }))));
        { let r = door(places.clone()); tokio::spawn(async move { axum::serve(l, r).await }); }
        std::fs::write(dir.join("internal.token"), KEY).unwrap();
        std::fs::write(dir.join(crate::panelgate::MODE_FILE), "off 1").unwrap();
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap();
        let bot = |id: &str, name: &str, slug: &str| json!({ "id": id, "workspace": A, "name": name, "slug": slug, "role": "", "chat_session": Value::Null, "avatar": "", "mode": "full" });
        app.store.put_kv("bots", &json!([bot(P, "Pilot", "pilot"), bot(S, "Sova", "sova"), bot(L, "Lira", "lira")])).unwrap();
        let push = crate::push::tests::mock_push(Default::default()).await;
        let mut w = Three { places, app, rt: None, port: AtomicU16::new(0), ahead: Box::leak(Box::default()), http: Default::default(), dir, push, told: Default::default() };
        w.device("phone", true);
        w.up().await;
        w
    }
    fn real(&self, ws: &str) -> Arc<Real> { self.places.of(ws).unwrap() }
    fn device(&self, name: &str, closes: bool) { let e = format!("{}/201?{name}", self.push); crate::push::upsert(&self.app.store, crate::push::tests::fake_sub(&e)).unwrap(); if closes { crate::push::closes(&self.app.store, &e); } }
    async fn up(&mut self) {
        let (app, port, ahead) = (crate::ids::tests::reopen(&self.app), self.port.load(SeqCst), self.ahead);
        let (rt, port) = { let app = app.clone(); tokio::task::spawn_blocking(move || begin(&app, port, ahead).unwrap()).await.unwrap() };
        self.port.store(port, SeqCst);
        (self.app, self.rt) = (app, Some(rt));
        let app = self.app.clone();
        assert!(until(60, || (app.hub.listening(A) && app.hub.listening(B)).then_some(())).await.is_some(), "the service hears the workspaces: {}", self.log());
    }
    /// The service goes where it stands.
    async fn down(&mut self) { let l = self.texts(); self.told.lock().unwrap().extend(l); let rt = self.rt.take().unwrap(); tokio::task::spawn_blocking(move || rt.shutdown_timeout(Duration::from_secs(20))).await.unwrap(); }
    async fn end(mut self) { if self.rt.is_some() { self.down().await; } for (_, r) in &self.places.0 { r.down(); let _ = std::fs::remove_dir_all(&r.home); } let _ = std::fs::remove_dir_all(&self.dir); }
    async fn try_ask(&self, m: Method, path: &str, b: Value) -> (StatusCode, Value) { let r = self.http.request(m, format!("http://127.0.0.1:{}/agents/api{path}", self.port.load(SeqCst))).json(&b).send().await.unwrap(); (r.status(), r.json::<Value>().await.unwrap_or(Value::Null)) }
    async fn ask(&self, m: Method, path: &str, b: Value) -> Value { let (code, v) = self.try_ask(m, path, b).await; assert!(code.is_success(), "{path}: {code} {v}\n{}", self.log()); v }
    /// A chat of the owner's in `ws`; its engine takes its turns from the plan of `who` (engine.py), once it was spoken to by that name.
    async fn chat(&self, ws: &str, who: &str) -> String { self.ask(Method::POST, &format!("/core/projects/{ws}/sessions"), json!({ "agent": "claude", "cwd": "/home/coder", "title": who })).await["id"].as_str().unwrap().to_string() }
    async fn says(&self, ws: &str, id: &str, how: &str, more: Value) -> Value { self.ask(Method::POST, &format!("/core/projects/{ws}/sessions/{id}/{how}"), more).await }
    fn record(&self, ws: &str, id: &str) -> Value { self.app.hub.record_of(ws, id).unwrap_or(Value::Null) }
    /// What stands in the lists for this chat.
    fn mark(&self, ws: &str, id: &str) -> Value { crate::readmarks::greeting(&self.app)["marks"][format!("c:{ws}/{id}")].clone() }
    fn new_(&self, ws: &str, id: &str) -> i64 { self.mark(ws, id)["new"].as_i64().unwrap_or(0) }
    async fn events(&self, ws: &str, id: &str) -> Vec<Value> { self.ask(Method::GET, &format!("/core/projects/{ws}/sessions/{id}/events?since=0&limit=5000"), json!({})).await.as_array().unwrap().clone() }
    /// What went to the devices since it was asked last: (the device, the words).
    fn texts(&self) -> Vec<(String, Value)> { std::mem::take(&mut *self.app.push.texts.lock().unwrap()).into_iter().map(|(e, v)| (e.rsplit('?').next().unwrap().to_string(), v)).collect() }
    fn log(&self) -> String { self.places.0.iter().map(|(n, r)| { let t = std::fs::read_to_string(r.home.join("agentd.log")).unwrap_or_default(); let l: Vec<&str> = t.lines().collect(); let a = r.asked.lock().unwrap(); format!("[{n}]\n{}\n{}", l[l.len().saturating_sub(10)..].join("\n"), a[a.len().saturating_sub(8)..].join("\n")) }).collect::<Vec<_>>().join("\n") }
    /// Nothing moves in the chat any more, and the service has it as the adapter does.
    async fn rests(&self, ws: &str, id: &str) -> Value {
        let mut same = (Value::Null, Instant::now());
        for _ in 0..1500 {
            let v = self.try_ask(Method::GET, &format!("/core/projects/{ws}/sessions/{id}"), json!({})).await.1["info"].clone();
            let now = json!([v["status"], v["last_seq"], v["answers"], v["queued"], v["tasks"]]);
            if now != same.0 { same = (now, Instant::now()); }
            let r = self.record(ws, id);
            if !matches!(v["status"].as_str(), Some("working" | "starting") | None) && same.1.elapsed() > Duration::from_millis(900) && r["last_seq"] == v["last_seq"] && r["status"] == v["status"] { return v }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("it does not come to rest: {}\n{}", same.0, self.log())
    }
    async fn is(&self, ws: &str, id: &str, what: &str, ok: impl Fn(&Value) -> bool) { assert!(until(60, || ok(&self.record(ws, id)).then_some(())).await.is_some(), "{what}: {}\n{}", self.record(ws, id), self.log()); }
    /// The feed in short: who speaks, what the ends are, with their numbers.
    async fn feed(&self, ws: &str, id: &str) -> Vec<String> {
        self.events(ws, id).await.iter().filter_map(|e| {
            let (k, n) = (e["kind"].as_str().unwrap_or(""), e["seq"].as_i64().unwrap_or(0));
            let text = || e["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(" ");
            let a = e.get("answers").map(|a| format!(" #{a}")).unwrap_or_default();
            Some(match k {
                "user" => format!("{n} > {}", text()), "assistant" => { let t = text(); if t.is_empty() { return None } format!("{n} {t}") }
                "result" => format!("{n} = {}{}", e["text"].as_str().unwrap_or("-"), ["quiet", "untold", "stopped", "unsaid", "is_error"].iter().filter(|w| e[**w] == json!(true)).map(|w| format!(" {w}")).collect::<String>()),
                "status" => format!("{n} [{}]{a}", e["status"].as_str().unwrap_or("")), "system" if e["subtype"] == "agentd_restart" => format!("{n} (restart){a}"),
                "history_truncated" | "forked" | "permission_request" | "permission_result" | "exit" => format!("{n} ({k}){a}"), _ => return None,
            })
        }).collect()
    }
    /// The page says what was read there.
    async fn reads(&self, ws: &str, id: &str) { let m = self.mark(ws, id); if m.is_null() { return } let v = self.ask(Method::POST, "/read", json!({ "marks": [{ "key": format!("c:{ws}/{id}"), "n": m["of"], "seq": self.record(ws, id)["last_seq"], "hand": m["hand"].as_i64().unwrap_or(0) }] })).await; assert_eq!(v["marks"][format!("c:{ws}/{id}")], Value::Null, "{v}"); }
}
/// Of each push: the kind, the tag's first word.
fn kinds(t: &[(String, Value)]) -> Vec<String> { t.iter().map(|(_, v)| v["kind"].as_str().unwrap_or("").to_string()).collect() }

/// A chat that goes to another workspace ("Move to a workspace") is as read there as it was here: nothing in it is new that he has read, and what he has not stays so. A fork of a chat is read, as what it was made of came before it.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_chat_that_goes_to_another_workspace_is_as_read_as_it_was() {
    let w = Three::new().await;
    let c = w.chat(A, "c1").await;
    w.real(A).plan("c1", &[json!({ "say": "One." }), json!({ "say": "Two." })]);
    w.says(A, &c, "prompt", json!({ "content": "[[c1]] one" })).await;
    w.rests(A, &c).await;
    assert_eq!(w.new_(A, &c), 1);
    w.reads(A, &c).await;
    // (the clock of this computer may step back: the fork is made well behind the answer by any clock)
    let at = w.record(A, &c)["answers"]["at"].as_i64().unwrap();
    assert!(until(30, || (chrono::Utc::now().timestamp_millis() > at + 1000).then_some(())).await.is_some());
    let f = w.says(A, &c, "fork", json!({})).await["id"].as_str().unwrap().to_string();
    w.rests(A, &f).await;
    println!("fork: created {} answer {} mark {}", w.record(A, &f)["created_at"], w.record(A, &f)["answers"], w.mark(A, &f));
    assert_eq!(w.new_(A, &f), 0, "a fork");
    let m = w.ask(Method::POST, &format!("/core/projects/{A}/sessions/{c}/move"), json!({ "to": B })).await;
    assert_eq!(m["source_removed"], true);
    w.is(B, &c, "it is there", |r| !r.is_null()).await;
    assert_eq!(w.mark(B, &c), Value::Null, "read here, read there");
    w.end().await;
}

/// An edit, as the adapter's own program answers it: with no line of his message (it is in the queue by then). So what is new begins, for the service, where he had read to — before that message —, and it is the page that draws the line behind it
/// (Chat.svelte `newsAt`).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn an_edit_is_answered_with_no_line_of_it() {
    let w = Three::new().await;
    let c = w.chat(A, "c1").await;
    w.real(A).plan("c1", &[json!({ "say": "One." }), json!({ "say": "Two." }), json!({ "say": "Otherwise." })]);
    for t in ["one", "two"] { w.says(A, &c, "prompt", json!({ "content": format!("[[c1]] {t}") })).await; w.rests(A, &c).await; w.reads(A, &c).await; }
    let his = |l: &[Value]| l.iter().filter(|e| e["kind"] == "user" && e["content"][0]["type"] == "text").map(|e| e["seq"].as_i64().unwrap()).collect::<Vec<_>>();
    let was = w.events(A, &c).await;
    let said = w.says(A, &c, "edit", json!({ "seq": his(&was)[1], "content": "[[c1]] two otherwise" })).await;
    assert!(said["queued"].is_object() && said["seq"].is_null(), "{said}");
    w.rests(A, &c).await;
    let (now, m) = (w.events(A, &c).await, w.mark(A, &c));
    assert_eq!((w.new_(A, &c), m["from"].as_i64()), (1, was.last().unwrap()["seq"].as_i64()), "{m} {}", w.feed(A, &c).await.join(" | "));
    assert!(his(&now).last() > m["from"].as_i64().as_ref(), "and his own message stands behind that place");
    w.end().await;
}

/// A look at every end of a turn the adapter knows: what stands in the feed, how many answers it says there were, how many of them the lists have as new, what the devices were told. Printed: what is held to be right is in the tests below.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_look_at_every_end() {
    let mut w = Three::new().await;
    let table = Mutex::new(Vec::<String>::new());
    macro_rules! look { ($what:expr, $ws:expr, $id:expr) => {{ w.rests($ws, $id).await; tokio::time::sleep(Duration::from_millis(1200)).await; let l = format!("{:<34} answers {} new {} pushes {:?}\n      {}", $what, w.record($ws, $id)["answers"], w.mark($ws, $id), kinds(&w.texts()), w.feed($ws, $id).await.iter().rev().take(9).rev().cloned().collect::<Vec<_>>().join(" | ")); println!("{l}"); table.lock().unwrap().push(l); }} }
    let c = w.chat(A, "c1").await;
    w.real(A).plan("c1", &[json!({ "say": "One." }), json!({ "helpers": 2, "say": "Started two." }), json!({ "say": "One has answered." }), json!({ "say": "Both have answered." }), json!({ "command": true, "say": "The build is on." }), json!({ "say": "The build is green." }), json!({ "error": "API Error: 529 made up" }), json!({ "wait": "never", "say": "no" }), json!({ "say": "After the stop." }), json!({ "dies": true }), json!({ "say": "After the death." }), json!({ "limit": 5 }), json!({ "say": "After the limit." })]);
    let say = |t: &str| json!({ "content": format!("[[c1]] {t}") });
    w.says(A, &c, "prompt", say("one")).await; look!("an answer", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("two")).await; look!("two helpers at work", A, &c);
    w.real(A).go("c1-1"); look!("the first reports", A, &c);
    w.real(A).go("c1-2"); look!("the second reports", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("assemble")).await; look!("a command at work", A, &c);
    w.real(A).go("c1-c"); look!("the command is over", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("break")).await; look!("an error", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("long")).await;
    w.is(A, &c, "at work", |r| r["status"] == "working").await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    w.says(A, &c, "interrupt", json!({})).await; look!("he stops it", A, &c);
    w.says(A, &c, "prompt", say("go on")).await; look!("the next one", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("die")).await; look!("its process goes", A, &c);
    w.reads(A, &c).await;
    w.ask(Method::POST, &format!("/core/projects/{A}/sessions"), json!({ "resume": c })).await;
    w.says(A, &c, "prompt", say("live")).await; look!("brought back", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("the limit")).await; look!("the limit", A, &c);
    w.reads(A, &c).await;
    // two in a row: the second waits in the line
    w.real(A).plan("c1", &[json!({ "wait": "q", "say": "The first." }), json!({ "say": "The second." }), json!({ "wait": "never", "say": "no" }), json!({ "say": "After the restart." }), json!({ "asks": "npm test", "say": "You may." }), json!({ "asks": ["make a", "make b"], "say": "Both." })]);
    w.says(A, &c, "prompt", say("one")).await;
    w.is(A, &c, "at work", |r| r["status"] == "working").await;
    w.says(A, &c, "queue", say("two")).await;
    w.real(A).go("q"); look!("two in a line", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("long")).await;
    w.is(A, &c, "at work", |r| r["status"] == "working").await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    w.real(A).down(); w.real(A).up(); look!("the adapter is started anew", A, &c);
    w.reads(A, &c).await;
    w.says(A, &c, "prompt", say("go on")).await; look!("after it", A, &c);
    // he does not read it, and the service goes; an answer comes meanwhile
    w.says(A, &c, "prompt", say("may I?")).await;
    w.is(A, &c, "it asks", |r| r["status"] == "waiting").await; look!("a request", A, &c);
    let q = w.ask(Method::GET, &format!("/core/projects/{A}/sessions/{c}"), json!({})).await["pending"][0].clone();
    w.says(A, &c, "permission", json!({ "request_id": q["request_id"], "behavior": "allow", "by": "phone1234" })).await; look!("allowed", A, &c);
    w.down().await; w.up().await; look!("the service is started anew", A, &c);
    // an edit of the second message, a fork, a move
    let seq = w.events(A, &c).await.iter().filter(|e| e["kind"] == "user" && e["content"][0]["type"] == "text").nth(1).unwrap()["seq"].clone();
    w.real(A).plan("c1", &[json!({ "say": "Anew." })]);
    w.says(A, &c, "edit", json!({ "seq": seq, "content": "[[c1]] two otherwise" })).await; look!("an edit", A, &c);
    let f = w.says(A, &c, "fork", json!({})).await["id"].as_str().unwrap().to_string(); look!("a fork of it", A, &f);
    let m = w.ask(Method::POST, &format!("/core/projects/{A}/sessions/{f}/move"), json!({ "to": B })).await; println!("{}", m["source_removed"]);
    w.is(B, &f, "it is there", |r| !r.is_null()).await; look!("… moved", B, &f);
    println!("\n{}", table.lock().unwrap().join("\n"));
    w.end().await;
}

// ---------- a service for a browser ----------

/// What a check may do to a world. `ws` — `shop` or `site`; `who` — the name a chat was spoken to by first (`[[who]]` in a message: engine.py takes the turns of that plan).
///
/// `plan ws who [turn, …]` · `go ws what` — what a turn waits for, a helper that reports · `chat ws who` → its id · `says ws id how body` — a request of another device of his: `prompt`, `queue`, `edit`, `permission`, `interrupt`, `fork` · `moves ws id to` · `adapter ws down | up | before` (AGENTD_BEFORE — the binary of an adapter of before) ·
/// `service down | up` · `forget` — the marks of the service are gone, as before its first start · `unnumber ws` — the journals have no numbers of the answers, as an adapter of before writes them · `clock seconds` · `device name closes` · `rests ws id`, `is ws id field value` — waited for · `life ws seed`, `calm ws`, `said ws who`, `allows ws` — a life by chance (read_marks_life.mjs) · `record ws id` · `feed ws id` · `events ws id` · `marks` · `texts` — what went to the devices since it was asked last · `log`
async fn act(w: &tokio::sync::Mutex<Three>, a: &[Value]) -> Value {
    let s = |i: usize| a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let v = |i: usize| a.get(i).cloned().unwrap_or(Value::Null);
    let (ws, id) = (s(1), s(2));
    let mut g = w.lock().await;
    match s(0).as_str() {
        "plan" => { g.real(&ws).plan(&id, v(3).as_array().unwrap()); json!({}) }
        "go" => { g.real(&ws).go(&id); json!({}) }
        "chat" => json!(g.chat(&ws, &id).await),
        "says" => { let (code, v) = g.try_ask(Method::POST, &format!("/core/projects/{ws}/sessions/{id}/{}", s(3)), v(4)).await; json!({ "status": code.as_u16(), "body": v }) }
        "moves" => g.ask(Method::POST, &format!("/core/projects/{ws}/sessions/{id}/move"), json!({ "to": s(3) })).await,
        "adapter" => { let r = g.real(&ws); match id.as_str() { "down" => r.down(), "before" => { r.before.store(true, SeqCst); r.up() } _ => { r.before.store(false, SeqCst); r.up() } } json!({}) }
        "service" => { if ws == "down" { g.down().await } else { g.up().await } json!({}) }
        "clock" => { g.ahead.fetch_add(v(1).as_i64().unwrap(), Relaxed); json!({}) }
        "device" => { g.device(&ws, v(2) == json!(true)); json!({}) }
        "rests" => g.rests(&ws, &id).await,
        // (what an adapter of before has written has no numbers of the answers)
        "unnumber" => { let r = g.real(&ws); let at = r.home.join(".cloudos/agentd/sessions"); for d in std::fs::read_dir(at).unwrap().flatten() { let f = d.path().join("events.jsonl"); let Ok(t) = std::fs::read_to_string(&f) else { continue }; std::fs::write(&f, t.lines().map(|l| { let mut v: Value = serde_json::from_str(l).unwrap(); if v["answers"].is_u64() { v.as_object_mut().unwrap().remove("answers"); } format!("{v}\n") }).collect::<String>()).unwrap(); } json!({}) }
        "is" => { g.is(&ws, &id, "waited for", |r| r[s(3).as_str()] == v(4)).await; json!({}) }
        // (the service of before knew nothing of what is read)
        "forget" => { g.app.store.tx(|c| Ok(c.execute_batch("DELETE FROM read_chats; DELETE FROM read_rooms; DELETE FROM read_simple; DELETE FROM push_notes;")?)).unwrap(); json!({}) }
        // (engine.py: with a number in `random` an engine with no plan does whatever it likes; `calm` — it only answers)
        "life" => { let r = g.real(&ws); std::fs::create_dir_all(r.home.join("said")).unwrap(); std::fs::write(r.home.join("random"), v(2).to_string()).unwrap(); std::fs::write(r.home.join("long"), "").unwrap(); json!({}) }
        "calm" => { std::fs::write(g.real(&ws).home.join("calm"), "").unwrap(); json!({}) }
        "said" => json!(std::fs::read_to_string(g.real(&ws).home.join("said").join(&id)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>()),
        // (whoever asks for leave gets it)
        "allows" => { for r in g.app.hub.chats_of(&ws) { if r["pending"].as_u64().unwrap_or(0) == 0 { continue } let c = r["id"].as_str().unwrap().to_string(); let v = g.try_ask(Method::GET, &format!("/core/projects/{ws}/sessions/{c}"), json!({})).await.1; for q in v["pending"].as_array().into_iter().flatten() { g.try_ask(Method::POST, &format!("/core/projects/{ws}/sessions/{c}/permission"), json!({ "request_id": q["request_id"], "behavior": "allow" })).await; } } json!({}) }
        // (what is written down of the marks)
        "rows" => json!(g.app.store.read(|c| Ok(c.prepare("SELECT chat || ' total ' || total || ' read ' || read || ' hand ' || hand || ' place ' || place || ' seq ' || seq || ' at ' || at || ' count ' || COALESCE(count, '-') || ' gone ' || COALESCE(gone_at, '-') FROM read_chats WHERE workspace = ?1")?.query_map([&ws], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap()),
        "record" => g.record(&ws, &id),
        "feed" => json!(g.feed(&ws, &id).await),
        "events" => json!(g.events(&ws, &id).await),
        "marks" => crate::readmarks::greeting(&g.app)["marks"].clone(),
        "texts" => json!(g.texts()),
        "log" => json!(g.log()),
        other => panic!("no such act: {other}"),
    }
}
struct Rig { worlds: Mutex<std::collections::HashMap<usize, Arc<tokio::sync::Mutex<Three>>>>, next: AtomicUsize, last: Mutex<Instant>, quit: tokio::sync::Notify }
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_service_for_a_browser() {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", std::env::var("MARKS_RIG_PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(0))).await.unwrap();
    println!("\nMARKS RIG http://{}", l.local_addr().unwrap());
    let r = Arc::new(Rig { worlds: Default::default(), next: Default::default(), last: Mutex::new(Instant::now()), quit: Default::default() });
    let router = Router::new()
        .route("/worlds", post(|State(r): State<Arc<Rig>>| async move { let w = Three::new().await; let (id, port) = (r.next.fetch_add(1, SeqCst) + 1, w.port.load(SeqCst)); r.worlds.lock().unwrap().insert(id, Arc::new(tokio::sync::Mutex::new(w))); Json(json!({ "id": id, "page": format!("http://127.0.0.1:{port}/agents/") })) }))
        .route("/worlds/{id}", post(|State(r): State<Arc<Rig>>, Path(id): Path<usize>, Json(a): Json<Vec<Value>>| async move {
            *r.last.lock().unwrap() = Instant::now();
            let w = r.worlds.lock().unwrap().get(&id).cloned().unwrap();
            // (what does not go is told, and the world goes on)
            match tokio::spawn(async move { act(&w, &a).await }).await { Ok(v) => (StatusCode::OK, Json(json!({ "ok": v }))), Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e.try_into_panic().ok().and_then(|p| p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))) }))) }
        }).delete(|State(r): State<Arc<Rig>>, Path(id): Path<usize>| async move { let w = r.worlds.lock().unwrap().remove(&id); if let Some(w) = w.and_then(|w| Arc::try_unwrap(w).ok()) { w.into_inner().end().await; } Json(json!({})) }))
        .route("/quit", post(|State(r): State<Arc<Rig>>| async move { r.quit.notify_one(); Json(json!({})) }))
        .with_state(r.clone());
    tokio::spawn(async move { axum::serve(l, router).await });
    loop { tokio::select! { _ = r.quit.notified() => break, _ = tokio::time::sleep(Duration::from_secs(5)) => if r.last.lock().unwrap().elapsed() > Duration::from_secs(600) { break } } }
    let left: Vec<_> = r.worlds.lock().unwrap().drain().map(|x| x.1).collect();
    for w in left { if let Ok(w) = Arc::try_unwrap(w) { w.into_inner().end().await; } }
}
