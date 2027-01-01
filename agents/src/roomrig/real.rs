//! The rooms over the adapter itself. What roomrig.rs says of the adapter in miniature is held here against its program: agentd as it is built, with a home of its
//! own, an engine made of a script in the place of Claude Code (engine.py: the frames of its stream in the order of a live server's log), and this service over
//! both — every loop of it, its hub on the adapter's event socket. The core between them is a door: it passes on what cloudd passes on, with its words for what
//! goes wrong. It needs the adapter's binary, so it is not run by itself:
//!
//!     cargo build --manifest-path agentd/Cargo.toml
//!     AGENTD=<…/cloudos-agentd> cargo test --manifest-path agents/Cargo.toml -- --ignored --nocapture roomrig::real
//!
//! Nothing of the machine is touched: HOME of the adapter and of the engine is a directory of the test, every address is of 127.0.0.1.
mod in_order;
use super::live::{begin, KEY};
use super::{state, told, turns, L, P, S, WS};
use crate::flowrig::live::{of_the_installation, until};
use crate::roomrules::{Is, State as Req};
use crate::App;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HOME: &str = "/home/coder";

/// A workspace: the home, and the adapter while it is up; `off` — the workspace does not run.
pub(super) struct Real { pub(super) home: PathBuf, pub(super) port: u16, child: Mutex<Option<std::process::Child>>, pub(super) off: AtomicBool, /// the adapter that goes up is one of before (marks.rs)
    pub(super) before: AtomicBool, pub(super) http: reqwest::Client, /// what the core was asked for: method, address, answer
    pub(super) asked: Mutex<Vec<String>> }
impl Real {
    pub(super) fn new() -> Arc<Real> {
        use std::os::unix::fs::PermissionsExt;
        // (short: the path of a socket has a hundred bytes)
        let home = std::env::temp_dir().join(format!("w{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        for d in ["bin", "go", "plan", "told", ".claude", ".cloudos"] { std::fs::create_dir_all(home.join(d)).unwrap(); }
        std::fs::write(home.join("engine.py"), include_str!("engine.py")).unwrap();
        std::fs::write(home.join("bin/claude"), format!("#!/bin/bash\nexec python3 -I '{}' \"$@\"\n", home.join("engine.py").display())).unwrap();
        std::fs::set_permissions(home.join("bin/claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // (a login shell begins its PATH anew)
        std::fs::write(home.join(".bash_profile"), "export PATH=\"$HOME/bin:$PATH\"\n").unwrap();
        std::fs::write(home.join("env.sh"), "").unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let r = Arc::new(Real { home, port, child: Default::default(), off: Default::default(), before: Default::default(), http: Default::default(), asked: Default::default() });
        r.up();
        r
    }
    pub(super) fn up(&self) {
        let log = || std::fs::OpenOptions::new().create(true).append(true).open(self.home.join("agentd.log")).unwrap();
        let c = std::process::Command::new(if self.before.load(SeqCst) { std::env::var("AGENTD_BEFORE").expect("AGENTD_BEFORE: the binary of an adapter of before") } else { std::env::var("AGENTD").expect("AGENTD: the adapter's binary") }).args(["--listen", &format!("127.0.0.1:{}", self.port), "--insecure"]).arg("--data").arg(self.home.join(".cloudos/agentd")).arg("--env-file").arg(self.home.join("env.sh"))
            .env_clear().env("HOME", &self.home).env("PATH", "/usr/local/bin:/usr/bin:/bin").env("LANG", "C.UTF-8").current_dir(&self.home).stdin(std::process::Stdio::null()).stdout(log()).stderr(log()).spawn().unwrap();
        *self.child.lock().unwrap() = Some(c);
    }
    /// The adapter goes where it stands, and the engines with it, as a service of the workspace does when it is started anew.
    pub(super) fn down(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() { let _ = c.kill(); let _ = c.wait(); }
        for pid in std::fs::read_to_string(self.home.join("pids")).unwrap_or_default().lines() { let _ = std::process::Command::new("kill").args(["-9", pid]).stderr(std::process::Stdio::null()).status(); }
        let _ = std::fs::remove_file(self.home.join("pids"));
    }
    /// What a bot does in his next turns (engine.py).
    pub(super) fn plan(&self, who: &str, turns: &[Value]) { std::fs::write(self.home.join("plan").join(who), turns.iter().map(|t| format!("{t}\n")).collect::<String>()).unwrap(); }
    pub(super) fn go(&self, what: &str) { std::fs::write(self.home.join("go").join(what), "").unwrap(); }
    /// What he was told, turn by turn.
    pub(super) fn told(&self, who: &str) -> Vec<Value> { std::fs::read_to_string(self.home.join("told").join(who)).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect() }
    pub(super) fn asked(&self, what: &str) -> usize { self.asked.lock().unwrap().iter().filter(|a| a.contains(what)).count() }
}
impl Drop for Real { fn drop(&mut self) { self.down(); } }

type R = State<Arc<Real>>;
pub(super) fn no(code: u16, why: impl Into<String>) -> Response { (StatusCode::from_u16(code).unwrap(), Json(json!({ "error": why.into() }))).into_response() }
fn project(r: &Real) -> Value { json!({ "name": WS, "kind": "workspace", "spec": { "description": "", "hidden": false }, "workspace": { "id": "w-1", "status": if r.off.load(SeqCst) { "stopped" } else { "running" }, "apps": [] } }) }
/// The core: what cloudd passes on to an adapter, and its words for an adapter that refuses or is not there (cloudd agentd.rs, api.rs).
fn core(r: Arc<Real>) -> Router {
    Router::new()
        .route("/api/projects", get(|State(r): R| async move { Json(json!([project(&r)])) }))
        .route("/api/projects/{p}", get(|State(r): R| async move { Json(project(&r)) }))
        .route("/api/projects/{p}/workspace/start", axum::routing::post(|State(r): R| async move { if r.off.swap(false, SeqCst) { r.up(); } Json(project(&r)) }))
        .route("/api/projects/{p}/events", get(|State(r): R, ws: WebSocketUpgrade| async move {
            let there = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/v1/events", r.port)).await;
            match there { Ok((up, _)) => ws.on_upgrade(move |s| pumped(s, up)), Err(_) => no(502, "agentd does not answer") }
        }))
        .route("/api/projects/{p}/{*rest}", any(passed_on))
        .route("/api/accounts", get(|| async { Json(json!({ "accounts": [], "defaults": {}, "blocked": {}, "auto": {} })) }))
        .route("/api/agents/budgets/state", get(|| async { Json(json!([])) }))
        .route("/api/gate/models", get(|| async { Json(json!({ "targets": [] })) }))
        .route("/api/internal/secrets/{scope}/{key}", get(|Path((scope, key)): Path<(String, String)>| async move { Json(json!({ "value": crate::msgrig::more_slack::secret(&scope, &key) })) }))
        .fallback(|m: Method, u: Uri| async move { match of_the_installation(&m, u.path().trim_start_matches("/api"), &json!({})) { Some(v) => Json(v).into_response(), None => no(404, "no such path") } })
        .with_state(r)
}
pub(super) async fn pumped(mut s: WebSocket, mut up: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) {
    loop {
        tokio::select! {
            m = up.next() => match m { Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t))) => if s.send(Message::Text(t.to_string().into())).await.is_err() { return }, Some(Ok(_)) => {} _ => return },
            m = s.recv() => match m { Some(Ok(Message::Text(t))) => if up.send(tokio_tungstenite::tungstenite::Message::Text(t.to_string().into())).await.is_err() { return }, Some(Ok(_)) => {} _ => return },
        }
    }
}
pub(super) async fn passed_on(State(r): R, Path((_, rest)): Path<(String, String)>, m: Method, u: Uri, body: Bytes) -> Response {
    if r.off.load(SeqCst) { return no(500, format!("workspace {WS} is not running")) }
    // (the workspace's home is a directory of the test)
    let (home, query) = (r.home.display().to_string(), u.query().map(|q| format!("?{q}")).unwrap_or_default());
    let at = match rest.split('/').next() { Some("agentd") => "/health".to_string(), _ => format!("/v1/{rest}{}", query.replace(HOME, &home).replace("%2Fhome%2Fcoder", &home.replace('/', "%2F"))) };
    let raw = rest == "fs/file" && m == Method::PUT;
    let mut sent = String::from_utf8(body.to_vec()).map(|t| t.replace(HOME, &home).into_bytes()).unwrap_or_else(|_| body.to_vec());
    // (`silent` is a word to the core alone)
    if let (false, Ok(mut v)) = (raw, serde_json::from_slice::<Value>(&sent)) { if v.as_object_mut().is_some_and(|o| o.remove("silent").is_some()) { sent = v.to_string().into_bytes(); } }
    let mut q = r.http.request(m.clone(), format!("http://127.0.0.1:{}{at}", r.port)).timeout(Duration::from_secs(10));
    if !sent.is_empty() { q = q.header("content-type", if raw { "application/octet-stream" } else { "application/json" }).body(sent); }
    let a = match q.send().await { Ok(a) => a, Err(_) => return no(502, "agentd does not answer: connection refused") };
    let (code, bytes) = (a.status(), a.bytes().await.unwrap_or_default());
    let text = String::from_utf8_lossy(&bytes).replace(&home, HOME);
    r.asked.lock().unwrap().push(format!("{m} {rest}{query} → {code}{}", if code.is_success() { String::new() } else { format!(" {}", text.chars().take(200).collect::<String>()) }));
    if code.is_success() { return (if code == StatusCode::ACCEPTED || code == StatusCode::NO_CONTENT { StatusCode::OK } else { code }, [("content-type", "application/json")], if text.is_empty() { "null".into() } else { text }).into_response() }
    if rest.starts_with("fs/") { return (code, text).into_response() }
    let why = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or(text);
    no(match code.as_u16() { c @ (400 | 404 | 409) => c, _ => 500 }, format!("agentd: {} — {why}", code.as_u16()))
}

struct World { real: Arc<Real>, app: Arc<App>, rt: Option<tokio::runtime::Runtime>, port: AtomicU16, ahead: &'static AtomicI64, http: reqwest::Client, room: String, dir: PathBuf }
impl World {
    async fn new() -> World {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (app, dir) = crate::ids::tests::app_at(format!("http://{}", l.local_addr().unwrap()));
        let real = Real::new();
        { let r = core(real.clone()); tokio::spawn(async move { axum::serve(l, r).await }); }
        std::fs::write(dir.join("internal.token"), KEY).unwrap();
        std::fs::write(dir.join(crate::panelgate::MODE_FILE), "off 1").unwrap();
        app.store.put_kv("settings", &json!({ "timezone": "Europe/Berlin" })).unwrap();
        let bot = |id: &str, name: &str, slug: &str| json!({ "id": id, "workspace": WS, "name": name, "slug": slug, "role": "", "chat_session": Value::Null, "avatar": "", "mode": "full" });
        app.store.put_kv("bots", &json!([bot(P, "Pilot", "pilot"), bot(S, "Sova", "sova"), bot(L, "Lira", "lira")])).unwrap();
        crate::push::upsert(&app.store, crate::push::tests::fake_sub("http://127.0.0.1:9/push")).unwrap();
        let mut w = World { real, app, rt: None, port: AtomicU16::new(0), ahead: Box::leak(Box::default()), http: Default::default(), room: String::new(), dir };
        w.up().await;
        let v = w.ask(Method::POST, "/rooms", json!({ "rid": "one", "workspace": WS, "name": "Release 1.4", "bots": [P, S, L], "lead": P })).await;
        w.room = v["room"]["id"].as_str().unwrap().to_string();
        w
    }
    async fn up(&mut self) {
        let (app, port, ahead) = (crate::ids::tests::reopen(&self.app), self.port.load(SeqCst), self.ahead);
        let (rt, port) = { let app = app.clone(); tokio::task::spawn_blocking(move || begin(&app, port, ahead).unwrap()).await.unwrap() };
        self.port.store(port, SeqCst);
        (self.app, self.rt) = (app, Some(rt));
        let app = self.app.clone();
        assert!(until(40, || (app.hub.listening(WS) && crate::bots::all(&app).iter().all(|b| !crate::bots::settings_behind(&app, b))).then_some(())).await.is_some(), "the service hears the workspace: {}", self.log());
    }
    /// The service goes where it stands.
    async fn down(&mut self) { let rt = self.rt.take().unwrap(); tokio::task::spawn_blocking(move || rt.shutdown_timeout(Duration::from_secs(20))).await.unwrap(); }
    async fn ask(&self, m: Method, path: &str, b: Value) -> Value {
        let r = self.http.request(m, format!("http://127.0.0.1:{}/agents/api{path}", self.port.load(SeqCst))).json(&b).send().await.unwrap();
        let (code, v) = (r.status(), r.json::<Value>().await.unwrap_or(Value::Null));
        assert!(code.is_success(), "{path}: {code} {v}");
        v
    }
    async fn says(&self, rid: &str, text: &str, to: &[&str]) { self.ask(Method::POST, &format!("/rooms/{}/messages", self.room), json!({ "rid": rid, "text": text, "to": to, "shown": if to.is_empty() { vec![P] } else { to.to_vec() } })).await; }
    async fn stop(&self, bot: Option<&str>) { self.ask(Method::POST, &format!("/rooms/{}/stop", self.room), match bot { Some(b) => json!({ "bot": b }), None => json!({}) }).await; }
    /// The feed comes to end so; the whole of it is told when it does not.
    async fn ends(&self, want: &[&str]) {
        let is = until(60, || { let t = told(&self.app, &self.room); t.ends_with(&want.iter().map(|w| w.to_string()).collect::<Vec<_>>()).then_some(()) }).await;
        assert!(is.is_some(), "{want:?}, not\n{}\n{}\n{}", told(&self.app, &self.room).join("\n"), turns(&self.app, &self.room).iter().filter(|t| t.is != Is::Done).map(|t| format!("{t:?}")).collect::<Vec<_>>().join("\n"), self.log());
    }
    async fn over(&self) { assert!(until(30, || (state(&self.app, &self.room).0 == Req::Over).then_some(())).await.is_some(), "{:?}", state(&self.app, &self.room)); }
    /// What the page shows of a bot now, waited for.
    async fn shows(&self, bot: &str, want: &str) {
        let mut last = Value::Null;
        for _ in 0..1500 {
            let v = self.ask(Method::GET, &format!("/rooms/{}", self.room), json!({})).await;
            let is = v["live"]["turns"].as_array().unwrap().iter().find(|t| t["bot"] == bot).map(|t| format!("{} {}", t["state"].as_str().unwrap(), t["why"].as_str().unwrap()).trim_end().to_string()).unwrap_or_else(|| "rests".into());
            if is == want { return }
            last = v["live"].clone();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{bot} {want}, not {last}\n{}", self.log());
    }
    /// Whoever asks for leave gets it.
    async fn allows(&self) {
        for b in [P, S, L] {
            let c = self.chat(b);
            if c.is_empty() || !self.app.hub.record_of(WS, &c).is_some_and(|r| r["pending"].as_i64().unwrap_or(0) > 0) { continue }
            let at = format!("http://127.0.0.1:{}/agents/api/core/projects/{WS}/sessions/{c}", self.port.load(SeqCst));
            let Ok(r) = self.http.get(&at).send().await else { continue };
            let v = r.json::<Value>().await.unwrap_or(Value::Null);
            for q in v["pending"].as_array().into_iter().flatten() { let _ = self.http.post(format!("{at}/permission")).json(&json!({ "request_id": q["request_id"], "behavior": "allow" })).send().await; }
        }
    }
    fn chat(&self, bot: &str) -> String { super::chat(&self.app, &self.room, bot) }
    async fn record(&self, bot: &str) -> Value { self.ask(Method::GET, &format!("/core/projects/{WS}/sessions/{}", self.chat(bot)), json!({})).await }
    fn log(&self) -> String { let t = std::fs::read_to_string(self.real.home.join("agentd.log")).unwrap_or_default(); let l: Vec<&str> = t.lines().collect(); format!("{}\n{}", l[l.len().saturating_sub(12)..].join("\n"), { let a = self.real.asked.lock().unwrap(); a[a.len().saturating_sub(14)..].join("\n") }) }
    async fn end(mut self) { self.down().await; self.real.down(); for d in [&self.dir, &self.real.home] { let _ = std::fs::remove_dir_all(d); } }
}
fn pushes(app: &App) -> Vec<String> { app.push.sent.lock().unwrap().iter().filter(|p| p.get("room").is_some()).map(|p| p["title"].as_str().unwrap().to_string()).collect() }

/// The room of the design's pictures over the adapter: the lead calls two, one of them leaves two helpers at work, the other one a command; each answer stands in the feed once, in the bot's last words, and is
/// read by its place in the journal; the word comes back; one notification; the money is that of the engine. Then a picture, and a room that is deleted takes its chats along.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_request_goes_its_whole_way() {
    let w = World::new().await;
    w.real.plan("pilot", &[json!({ "say": "Calling.\n@sova: payment\n@lira: description" }), json!({ "say": "One thing is in the way: the double payment." })]);
    w.real.plan("sova", &[json!({ "helpers": 2, "say": "Started two, waiting." }), json!({ "say": "One has answered, waiting for the other." }), json!({ "say": "The second press makes a second payment." })]);
    w.real.plan("lira", &[json!({ "command": true, "say": "Done, six lines. The build is on." }), json!({ "say": "The build is green." })]);
    w.says("m1", "What keeps 1.4 from going out today?", &[]).await;
    w.ends(&["P: Calling. →S payment →L description", "L: Done, six lines. The build is on."]).await;
    w.shows(S, "thinks").await;
    w.real.go("sova-1");
    // (he has heard the first, says so, and is at rest: that is no answer)
    let there = || w.app.hub.record_of(WS, &w.chat(S)).unwrap_or(Value::Null);
    assert!(until(30, || { let r = there(); (r["status"] == "idle" && r["tasks"].as_array().is_some_and(|t| t.len() == 1)).then_some(()) }).await.is_some(), "{}\n{}", there(), w.log());
    let read = w.real.asked("/events?");
    w.ahead.fetch_add(61, SeqCst);
    assert!(until(30, || (w.real.asked("/events?") > read).then_some(())).await.is_some());
    assert_eq!((told(&w.app, &w.room).len(), turns(&w.app, &w.room).iter().filter(|t| t.is != Is::Done).count()), (3, 1));
    w.real.go("sova-2");
    w.ends(&["S: The second press makes a second payment.", "P: One thing is in the way: the double payment."]).await;
    w.over().await;
    let t = w.real.told("pilot");
    assert!(t.len() == 2 && t[1]["text"].as_str().unwrap().contains("Lira: Done, six lines. The build is on.\n  [4] Sova: The second press makes a second payment.\nEveryone you asked has finished"), "{t:?}");
    // the numbers of the journal are his message and his last end
    let (rows, sova) = (turns(&w.app, &w.room), w.record(S).await);
    let row = rows.iter().find(|t| t.bot == S).unwrap();
    assert!(row.from_seq.is_some_and(|n| n > 0) && row.to_seq == sova["info"]["last_seq"].as_i64().or(sova["last_seq"].as_i64()).map(|n| n.min(row.to_seq.unwrap())), "{row:?} {sova}");
    // a command that is over speaks late, and calls nobody
    w.real.go("lira-c");
    w.ends(&["P: One thing is in the way: the double payment.", "L(late): The build is green."]).await;
    assert!(until(20, || (pushes(&w.app) == ["Release 1.4: the answer is ready", "Release 1.4: Lira answers"]).then_some(())).await.is_some(), "{:?}", pushes(&w.app));
    // (pilot 2 × 0.05, sova 3, lira 2)
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    assert_eq!((v["requests"][0]["cost_usd"].as_f64(), v["requests"][0]["unpriced"].as_bool(), v["room"]["state"].as_str()), (Some(0.35), Some(false), Some("quiet")), "{v}");
    // a picture goes with the words
    w.real.plan("sova", &[json!({ "say": "I see." })]);
    w.ask(Method::POST, &format!("/rooms/{}/messages", w.room), json!({ "rid": "m2", "text": "and this?", "to": [S], "shown": [S], "files": [{ "mime": "image/png", "data": "iVBORw0KGgo=" }] })).await;
    w.ends(&["me: and this?", "S: I see."]).await;
    let t = w.real.told("sova").pop().unwrap();
    assert!(t["pictures"] == 1 && t["text"].as_str().unwrap().trim_end().ends_with("The owner writes in the room:\nand this?"), "{t}");
    // the room is deleted, and its chats with it
    w.over().await;
    let chats: Vec<String> = [P, S, L].map(|b| w.chat(b)).into();
    w.ask(Method::DELETE, &format!("/rooms/{}", w.room), json!({})).await;
    let left = || chats.iter().filter(|c| w.app.hub.record_of(WS, c).is_some()).count();
    assert!(until(60, || (left() == 0 && w.app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM room_gone", [], |r| r.get::<_, i64>(0))?)).unwrap() == 0).then_some(())).await.is_some(), "{} left\n{}", left(), w.log());
    w.end().await;
}

/// ■ over the adapter: of one whose helpers are at work — they stop with him, and nothing of it speaks later —, of the whole room in the middle of a turn, with a message right behind it; a permission the owner is asked for
/// and gives; a bot who waits for nothing but it is no reason to stop anybody else.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn stops_and_leaves() {
    let w = World::new().await;
    w.real.plan("pilot", &[json!({ "say": "Calling.\n@sova: payment\n@lira: description" }), json!({ "wait": "never", "say": "The result." }), json!({ "say": "I go on." })]);
    w.real.plan("sova", &[json!({ "helpers": 2, "say": "Started two." }), json!({ "say": "Nobody will read this." })]);
    w.real.plan("lira", &[json!({ "asks": "npm test", "say": "The tests are green." })]);
    w.says("m1", "let us begin", &[]).await;
    w.shows(L, "waits owner").await;
    let q = w.record(L).await["pending"][0].clone();
    assert_eq!((q["tool_name"].as_str(), q["input"]["command"].as_str()), (Some("Bash"), Some("npm test")), "{q}");
    w.shows(S, "thinks").await;
    assert!(until(30, || w.app.hub.record_of(WS, &w.chat(S)).is_some_and(|r| crate::roomread::helpers(&r) && r["status"] == "idle").then_some(())).await.is_some());
    w.stop(Some(S)).await;
    w.ends(&["P: Calling. →S payment →L description", "S[stopped]"]).await;
    // (they report when it is too late: nobody hears of it)
    for k in 1..3 { w.real.go(&format!("sova-{k}")); }
    w.ask(Method::POST, &format!("/core/projects/{WS}/sessions/{}/permission", w.chat(L)), json!({ "request_id": q["request_id"], "behavior": "allow" })).await;
    w.ends(&["S[stopped]", "L: The tests are green."]).await;
    w.shows(P, "thinks").await;
    assert!(until(30, || (w.real.told("pilot").len() == 2).then_some(())).await.is_some());
    w.stop(None).await;
    w.says("m2", "something else", &[]).await;
    w.ends(&["L: The tests are green.", "[stopped]", "me: something else", "P: I go on."]).await;
    w.over().await;
    assert_eq!((w.real.told("sova").len(), w.real.told("pilot").len()), (1, 3));
    w.shows(P, "rests").await;
    w.end().await;
}

/// The owner changes the room over the adapter: a bot taken out in the middle of her turn is stopped, and once more when a command she had left running wakes her;
/// nothing of it is in the feed. Brought back she goes on in the chat she had. Begun anew in the middle of another turn the room has new chats, which know nothing
/// of before, the former ones are gone from the workspace, and every turn is counted, those that were cut off too.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_room_that_the_owner_changes() {
    let w = World::new().await;
    w.real.plan("pilot", &[json!({ "say": "Calling.\n@sova: payment" }), json!({ "say": "Without her." }), json!({ "wait": "never", "say": "Nobody will read this." }), json!({ "say": "I remember nothing." })]);
    w.real.plan("sova", &[json!({ "command": true, "say": "Here I am. The build is on." }), json!({ "wait": "never", "say": "Nor this." }), json!({ "wait": "never", "say": "Nor what has been built." }), json!({ "say": "Here again." })]);
    let put = |b: Value| { let path = format!("/rooms/{}", w.room); let w = &w; async move { w.ask(Method::PUT, &path, b).await } };
    let rests = |b: &'static str| { let w = &w; async move { assert!(until(60, || { let r = w.app.store.read(|c| crate::rooms::room(c, &w.room)).unwrap().unwrap(); (r.member(b).unwrap().stop_at.is_none() && turns(&w.app, &w.room).iter().all(|t| t.bot != b || t.is == Is::Done) && w.app.hub.record_of(WS, &w.chat(b)).is_some_and(|r| r["status"] == "idle" || r["status"] == "exited")).then_some(()) }).await.is_some(), "{:?}\n{}", w.app.hub.record_of(WS, &w.chat(b)), w.log()) } };
    w.says("m0", "Sova, are you here?", &[S]).await;
    w.ends(&["S: Here I am. The build is on."]).await;
    w.over().await;
    w.says("m1", "what is in the way?", &[]).await;
    assert!(until(60, || (w.real.told("sova").len() == 2).then_some(())).await.is_some(), "{}", w.log());
    let hers = w.chat(S);
    put(json!({ "out": S })).await;
    w.ends(&["P: Calling. →S payment", "S[out]", "P: Without her."]).await;
    assert!(w.real.told("pilot").pop().unwrap()["text"].as_str().unwrap().contains("(Sova was taken out of the room by the owner)\nYou wait for nobody any more"));
    rests(S).await;
    let stops = w.real.asked(&format!("{hers}/interrupt"));
    w.real.go("sova-c");
    assert!(until(60, || (w.real.asked(&format!("{hers}/interrupt")) > stops).then_some(())).await.is_some(), "{}", w.log());
    rests(S).await;
    put(json!({ "add": S })).await;
    w.says("m2", "Sova?", &[S]).await;
    w.ends(&["P: Without her.", "S[joined]", "me: Sova?", "S: Here again."]).await;
    let t = w.real.told("sova").pop().unwrap()["text"].as_str().unwrap().to_string();
    assert!(w.chat(S) == hers && t.contains("You were out of this room for a while, and the owner has brought you back.") && t.contains("] Owner: what is in the way?\n") && !t.contains("asks you, as a colleague"), "{t}");
    w.over().await;
    w.says("m3", "A secret: blue", &[]).await;
    assert!(until(60, || (w.real.told("pilot").len() == 3).then_some(())).await.is_some());
    let was = [w.chat(P), hers];
    let n = w.app.store.read(|c| crate::rooms::room(c, &w.room)).unwrap().unwrap().n;
    w.ask(Method::POST, &format!("/rooms/{}/anew", w.room), json!({ "after": n })).await;
    w.says("m4", "What did I say?", &[]).await;
    w.ends(&["me: A secret: blue", "[anew]", "me: What did I say?", "P: I remember nothing."]).await;
    let t = w.real.told("pilot").pop().unwrap()["text"].as_str().unwrap().to_string();
    assert!(!was.contains(&w.chat(P)) && t.contains("The owner has begun this room anew") && !t.contains("A secret") && !t.contains("Said since"), "{t}");
    assert!(until(60, || (was.iter().all(|c| w.app.hub.record_of(WS, c).is_none()) && w.app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM room_gone", [], |r| r.get::<_, i64>(0))?)).unwrap() == 0).then_some(())).await.is_some(), "{}", w.log());
    // (sova 4 × 0.05, pilot 3 in the former chat and 1 in the new one)
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    assert_eq!(v["live"]["today"]["usd"], 0.4, "{v}");
    w.end().await;
}

/// One who is out has left four commands and a server running. Taken out at rest she keeps them; the first command that is over wakes her, and that is the end of
/// it: she is stopped before she has said a word, her process goes with all the rest, and nothing wakes her any more. Brought back she is given her next turn in
/// the chat she had.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn one_who_is_out_is_woken_once() {
    let w = World::new().await;
    w.real.plan("sova", &[json!({ "commands": 4, "server": true, "say": "Watching the four of them." }), json!({ "wait": "never", "say": "Not a word." }), json!({ "say": "Here again." })]);
    let put = |b: Value| { let path = format!("/rooms/{}", w.room); let w = &w; async move { w.ask(Method::PUT, &path, b).await } };
    w.says("m0", "Sova, watch and bring the server up", &[S]).await;
    w.ends(&["S: Watching the four of them."]).await;
    w.over().await;
    let (hers, pid) = (w.chat(S), std::fs::read_to_string(w.real.home.join("server")).unwrap());
    let runs = || std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|s| !s.contains(") Z "));
    let rec = || w.app.hub.record_of(WS, &hers).unwrap_or(Value::Null);
    let owed = || w.app.store.read(|c| crate::rooms::room(c, &w.room)).unwrap().unwrap().member(S).unwrap().stop_at.is_some();
    put(json!({ "out": S })).await;
    assert!(until(60, || (!owed()).then_some(())).await.is_some(), "{}", w.log());
    assert_eq!((runs(), rec()["background"].as_i64(), w.real.asked("stop=1")), (true, Some(4), 0), "at rest she is left be: {}", rec());
    let (told_, from) = (w.real.told("sova").len(), std::time::Instant::now());
    w.real.go("sova-c1");
    assert!(until(60, || (rec()["status"] == "exited" && !owed()).then_some(())).await.is_some(), "{}\n{}", rec(), w.log());
    println!("woken, stopped and gone {:.1} s behind the command", from.elapsed().as_secs_f64());
    assert!(!runs() && w.real.asked("stop=1") == 1, "{}", w.log());
    for k in 2..=4 { w.real.go(&format!("sova-c{k}")); }
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    assert_eq!((v["live"]["turns"].clone(), v["room"]["state"].clone(), told(&w.app, &w.room)), (json!([]), json!("quiet"), ["me: Sova, watch and bring the server up", "S: Watching the four of them.", "S[out]"].map(str::to_string).to_vec()));
    put(json!({ "add": S })).await;
    w.says("m1", "Sova?", &[S]).await;
    w.ends(&["S[joined]", "me: Sova?", "S: Here again."]).await;
    assert_eq!((w.chat(S), w.real.told("sova").len(), w.real.asked("stop=1")), (hers.clone(), told_ + 1, 1), "nothing had begun in between");
    w.end().await;
}

/// What goes away in the middle: the service — the answer is there once it is back, once; the adapter — it gives the number again, and a bot whose helpers went with it has no answer; the engine's process, which says so.
/// An engine that hangs at its start: two minutes, ten more, its process is stopped, and the next message is answered.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn what_goes_away_in_the_middle() {
    let mut w = World::new().await;
    w.real.plan("pilot", &[json!({ "wait": "a", "say": "One." }), json!({ "wait": "b", "say": "This is not there." }), json!({ "say": "Two." }), json!({ "helpers": 1, "say": "Waiting for it." }), json!({ "dies": true }), json!({ "say": "Five." })]);
    w.says("m1", "one", &[]).await;
    assert!(until(60, || (w.real.told("pilot").len() == 1).then_some(())).await.is_some(), "{}", w.log());
    w.down().await;
    w.real.go("a");
    w.up().await;
    w.ends(&["me: one", "P: One."]).await;
    w.says("m2", "two", &[]).await;
    assert!(until(60, || (w.real.told("pilot").len() == 2).then_some(())).await.is_some());
    w.real.down();
    w.real.up();
    w.ends(&["me: two", "P: Two."]).await;
    w.says("m3", "three", &[]).await;
    assert!(until(60, || w.app.hub.record_of(WS, &w.chat(P)).is_some_and(|r| crate::roomread::helpers(&r) && r["status"] == "idle").then_some(())).await.is_some(), "{}", w.log());
    w.real.down();
    w.real.up();
    w.ends(&["me: three", "P[no_answer unknown]"]).await;
    w.says("m4", "four", &[]).await;
    w.ends(&["me: four", "P[no_answer error]"]).await;
    assert_eq!(super::feed(&w.app, &w.room).pop().unwrap().data["words"], "the engine's program closed in the middle of the answer");
    // it hangs: the clock of the service is moved, not waited for
    std::fs::write(w.real.home.join("hangs"), "").unwrap();
    w.says("m5", "five", &[]).await;
    assert!(until(60, || w.app.hub.record_of(WS, &w.chat(P)).is_some_and(|r| r["status"] == "starting").then_some(())).await.is_some(), "{:?}", w.app.hub.record_of(WS, &w.chat(P)));
    let later = |s: i64| { w.ahead.fetch_add(s, SeqCst); crate::botinbox::look_now(&w.app, WS); crate::roomrun::frame(&w.app, WS); };
    later(130);
    w.shows(P, "waits engine").await;
    later(610);
    w.ends(&["me: five", "P[no_answer engine]"]).await;
    assert!(until(60, || w.app.hub.record_of(WS, &w.chat(P)).is_some_and(|r| r["alive"] == false).then_some(())).await.is_some(), "its process is stopped: {:?}\n{}", w.app.hub.record_of(WS, &w.chat(P)), w.log());
    std::fs::remove_file(w.real.home.join("hangs")).unwrap();
    w.says("m6", "six", &[]).await;
    w.ends(&["me: six", "P: Five."]).await;
    w.end().await;
}

/// The usage limit of the sign-in, for some seconds: the page says until when, he goes on by himself, and his answer is one — also when the limit has cut off the
/// turn for a helper's report. The workspace stops in the middle: the room stands, "Continue" wakes it, what was cut there is taken back, and he goes on once.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_limit_and_a_workspace_that_stops() {
    let w = World::new().await;
    w.real.plan("pilot", &[json!({ "limit": 3 }), json!({ "say": "Waited it out." }), json!({ "helpers": 1, "say": "Waiting for it." }), json!({ "limit": 3 }), json!({ "say": "Waited for that one too." }), json!({ "wait": "never", "say": "This is not there." })]);
    w.says("m1", "one", &[]).await;
    w.shows(P, "waits limit").await;
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    assert!(v["live"]["turns"][0]["until"].as_i64().is_some_and(|u| (u - v["now"].as_i64().unwrap()).abs() < 5), "{}", v["live"]);
    w.ends(&["me: one", "P: Waited it out."]).await;
    w.says("m2", "two", &[]).await;
    w.real.go("pilot-1");
    w.shows(P, "waits limit").await;
    assert_eq!(told(&w.app, &w.room).pop().unwrap(), "me: two", "what he said before it is no answer");
    w.ends(&["me: two", "P: Waited for that one too."]).await;
    w.says("m3", "three", &[]).await;
    assert!(until(60, || (w.real.told("pilot").iter().any(|t| t["text"].as_str().unwrap().contains("three"))).then_some(())).await.is_some());
    w.shows(P, "thinks").await;
    let stops = w.ahead.load(SeqCst);
    w.real.off.store(true, SeqCst);
    w.real.down();
    assert!(until(60, || (!w.app.hub.running().contains(WS)).then_some(())).await.is_some());
    // (the request stands two minutes after the stop was seen)
    assert!(until(30, || { w.ahead.fetch_add(20, SeqCst); crate::roomrun::frame(&w.app, WS); (state(&w.app, &w.room).0 == Req::Stopped).then_some(()) }).await.is_some(), "{:?}, {} s on", state(&w.app, &w.room), w.ahead.load(SeqCst) - stops);
    // (the adapter gives him the cut turn again as soon as it is up: it waits, and is taken back)
    w.real.plan("pilot", &vec![json!({ "wait": "now", "say": "I went on." }); 3]);
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    assert_eq!((v["live"]["can"].clone(), v["room"]["state"].as_str()), (json!(["continue"]), Some("waiting")));
    w.ask(Method::POST, &format!("/rooms/{}/continue", w.room), json!({ "request": v["live"]["request"]["id"] })).await;
    assert!(until(90, || w.real.told("pilot").last().is_some_and(|t| t["text"].as_str().unwrap().contains("The owner pressed \"Continue\"")).then_some(())).await.is_some(), "{:?}\n{}", turns(&w.app, &w.room).pop(), w.log());
    w.real.go("now");
    w.ends(&["me: three", "[workspace]", "P: I went on."]).await;
    w.over().await;
    w.end().await;
}

/// What a room could do to the owner's other things, over the adapter: a bot who gives a part to a worker at every turn of his, with a limit of the day — each end of a worker wakes him, and he starts the next one —, comes to stand within some turns, for good, and one
/// press lets him go on; a turn cut by a restart of the adapter is given again with a word of it; a worker the main chat has given its next part outlives the room it was started in; the owner's word goes in the main chat while the bot waits for him in two rooms.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn nothing_else_of_the_owners_is_hurt() {
    let w = World::new().await;
    let calls = |who: &str| std::fs::read_to_string(w.real.home.join("calls").join(who)).unwrap_or_default().lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).collect::<Vec<_>>();
    let part = |title: &str, who: &str| json!([["start_worker", { "title": title, "task": format!("[[{who}]] do it") }]]);
    let main = w.ask(Method::POST, &format!("/bots/{P}/chat"), json!({})).await["session"]["id"].as_str().unwrap().to_string();
    let wrote = |rid: &str, text: &str| { let (main, rid, text) = (main.clone(), rid.to_string(), text.to_string()); let w = &w; async move { w.ask(Method::POST, &format!("/bots/{P}/inbox"), json!({ "chat": main, "content": text, "request_id": rid })).await } };
    // the day's money
    w.ask(Method::PUT, &format!("/rooms/{}", w.room), json!({ "day_usd": 0.2 })).await;
    w.real.plan("pilot", &(0..60).map(|k| json!({ "calls": part(&format!("part {k}"), "wk"), "say": format!("Part {k} is given away.") })).collect::<Vec<_>>());
    w.real.plan("wk", &vec![json!({ "say": "It is done." }); 60]);
    w.says("m1", "Do everything", &[]).await;
    assert!(until(60, || (state(&w.app, &w.room) == (Req::Limit, "day".into())).then_some(())).await.is_some(), "{:?}\n{}", state(&w.app, &w.room), w.log());
    w.shows(P, "rests").await;
    let n = calls("pilot").len();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    println!("stood after {n} turns, {} of {}", v["live"]["today"]["usd"], v["live"]["today"]["limit_usd"]);
    // (the room stops him in the middle of his last call, or behind it: then that one is refused)
    let went = |c: &Value| c["code"] == 0 || c["said"].as_str().is_some_and(|s| s.contains("the owner has stopped this conversation"));
    assert!(calls("pilot").len() == n && n < 20 && calls("pilot").iter().all(went) && calls("pilot").iter().filter(|c| c["code"] != 0).count() < 2 && v["live"]["today"]["usd"].as_f64().unwrap() < 1.6, "{n} turns, {}, {:?}", v["live"], calls("pilot"));
    assert_eq!((told(&w.app, &w.room).iter().filter(|l| *l == "P[money]").count(), pushes(&w.app).iter().filter(|p| p.ends_with("the daily limit")).count()), (1, 1));
    // one press; and there he is cut off by a restart of the adapter
    w.ask(Method::PUT, &format!("/rooms/{}", w.room), json!({ "day_usd": 0 })).await;
    w.real.plan("pilot", &[json!({ "wait": "never", "say": "no" }), json!({ "say": "I have finished it." })]);
    let had = w.real.told("pilot").len();
    w.ask(Method::POST, &format!("/rooms/{}/continue", w.room), json!({ "request": v["live"]["request"]["id"] })).await;
    assert!(until(60, || (w.real.told("pilot").len() == had + 1).then_some(())).await.is_some(), "{}", w.log());
    w.real.down(); w.real.up();
    w.ends(&["P: I have finished it."]).await;
    let t = w.real.told("pilot");
    assert!(!t[had]["text"].as_str().unwrap().contains("given to you again") && t[had + 1]["text"].as_str().unwrap().contains("\nevent: room\nThis turn is given to you again: the platform was restarted in the middle of it"), "{}", t[had + 1]);
    // a worker of the room goes over to the main chat, and the room is deleted
    w.real.plan("pilot", &[json!({ "calls": part("the build", "wk2"), "say": "The build is given away." }), json!({ "say": "The build is ready." })]);
    w.real.plan("wk2", &[json!({ "say": "Assembled." }), json!({ "wait": "tests", "say": "The tests are added." })]);
    w.says("m2", "Assemble", &[]).await;
    w.ends(&["P: The build is given away.", "P(late): The build is ready."]).await;
    let worker = || w.app.hub.chats_of(WS).into_iter().find(|c| c["bot"]["task"] == "the build").unwrap();
    let id = worker()["id"].as_str().unwrap().to_string();
    w.real.plan("main", &[json!({ "calls": [["message_worker", { "worker": id, "text": "[[wk2]] now add the tests" }]], "say": "I will tell you when it is done." }), json!({ "say": "The tests are added, I am telling you." }), json!({ "say": "I stopped it." })]);
    wrote("a1", "[[main]] Let the worker add the tests").await;
    assert!(until(60, || (w.real.told("wk2").len() == 2).then_some(())).await.is_some(), "{:?}\n{}", calls("main"), w.log());
    w.ask(Method::DELETE, &format!("/rooms/{}", w.room), json!({})).await;
    assert!(until(60, || w.app.hub.chats_of(WS).iter().all(|c| c["origin"] != "room").then_some(())).await.is_some(), "{}", w.log());
    assert_eq!((worker()["status"].as_str(), worker()["alive"].as_bool()), (Some("working"), Some(true)), "{}", worker());
    w.real.go("tests");
    assert!(until(60, || (w.real.told("main").len() == 2).then_some(())).await.is_some(), "the main chat hears of its end: {}", w.log());
    // two rooms wait for the owner's leave, and he writes in the main chat
    for (rid, name) in [("two", "The second one"), ("three", "The third one")] {
        let r = w.ask(Method::POST, "/rooms", json!({ "rid": rid, "workspace": WS, "name": name, "bots": [P, S], "lead": P })).await["room"]["id"].as_str().unwrap().to_string();
        w.real.plan("pilot", &vec![json!({ "asks": "rm -r build", "say": "I have done it." }); 2]);
        w.ask(Method::POST, &format!("/rooms/{r}/messages"), json!({ "rid": rid, "text": "Clean up", "to": [], "shown": [P] })).await;
    }
    assert!(until(60, || (w.app.hub.chats_of(WS).iter().filter(|c| c["status"] == "waiting" && c["origin"] == "room").count() == 2).then_some(())).await.is_some(), "{}", w.log());
    wrote("a2", "Urgent: stop the deploy!").await;
    assert!(until(20, || (w.real.told("main").len() == 3).then_some(())).await.is_some(), "{}", w.log());
    w.end().await;
}

/// Random lives over the adapter: the bots say a token of their own at each turn, ask each other, leave helpers and commands at work, ask for permissions, fail, die, meet a limit; the owner writes, stops one and all, goes on; the
/// service and — in every other life — the adapter go down and come up in the middle. Then calm: no turn is left, nobody is at work, no token stands in the feed twice; and where the adapter was not touched, the last
/// word of every matter that came to its end is there, or counted. `FROM` — the first life, `LIVES` — how many (3), some of them side by side in processes of their own.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn any_life_over_the_adapter() {
    let n = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let mut met: std::collections::BTreeMap<&'static str, u64> = Default::default();
    for seed in n("FROM", 1)..n("FROM", 1) + n("LIVES", 3) {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut die = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
        let mut w = World::new().await;
        std::fs::write(w.real.home.join("random"), seed.to_string()).unwrap();
        std::fs::create_dir_all(w.real.home.join("said")).unwrap();
        let kills = seed % 2 == 0;
        let (mut said, mut log) = (0, Vec::<String>::new());
        macro_rules! hit { ($k:expr) => {{ *met.entry($k).or_default() += 1; log.push(format!("{} {}", told(&w.app, &w.room).len(), $k)); }} }
        for _ in 0..40 {
            match die(16) {
                0..=3 if said < 9 => {
                    let to: Vec<&str> = [P, S, L].into_iter().filter(|_| die(2) == 0).collect();
                    w.says(&format!("m{said}"), &format!("m{said}."), &to).await;
                    said += 1;
                    hit!("message");
                }
                4 => { w.stop(Some([P, S, L][die(3) as usize])).await; hit!("stop one"); }
                5 => if die(2) == 0 { w.stop(None).await; hit!("stop all"); },
                6 => { w.down().await; w.up().await; hit!("the service"); }
                7 if kills => { w.real.down(); if die(2) == 0 { tokio::time::sleep(Duration::from_millis(die(1500))).await; } w.real.up(); hit!("the adapter"); }
                8 => { w.ahead.fetch_add(die(400) as i64, SeqCst); crate::roomrun::frame(&w.app, WS); hit!("time"); }
                _ => {}
            }
            w.allows().await;
            let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
            if v["live"]["can"] == json!(["continue"]) && die(3) == 0 { let _ = w.http.post(format!("http://127.0.0.1:{}/agents/api/rooms/{}/continue", w.port.load(SeqCst), w.room)).json(&json!({ "request": v["live"]["request"]["id"] })).send().await; hit!("went on"); }
            // (a moment of any length: what falls into it is chance)
            tokio::time::sleep(Duration::from_millis(die(700))).await;
        }
        std::fs::write(w.real.home.join("calm"), "").unwrap();
        let quiet = |w: &World| {
            let rest = [P, S, L].iter().all(|b| { let c = w.chat(b); c.is_empty() || w.app.hub.record_of(WS, &c).is_some_and(|r| !crate::roomread::busy(&r) && !crate::roomread::held(&r) && w.app.store.read(|x| Ok(x.query_row("SELECT seen_seq FROM room_members WHERE room = ?1 AND bot = ?2", rusqlite::params![w.room, b], |r| r.get::<_, i64>(0))?)).unwrap_or(0) >= r["last_seq"].as_i64().unwrap_or(0) - 3) });
            rest && turns(&w.app, &w.room).iter().all(|t| t.is == Is::Done) && (said == 0 || state(&w.app, &w.room).0 != Req::Open)
        };
        let show = |w: &World| format!("seed {seed}\n{}\n{}\n{log:?}\n{}", told(&w.app, &w.room).join("\n"), turns(&w.app, &w.room).iter().filter(|t| t.is != Is::Done).map(|t| format!("{t:?}")).collect::<Vec<_>>().join("\n"), w.log());
        let mut calm = 0;
        for _ in 0..1200 {
            w.allows().await;
            calm = if quiet(&w) { calm + 1 } else { 0 };
            if calm > 25 { break }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let where_ = |w: &World| [P, S, L].map(|b| { let c = w.chat(b); (b, w.app.hub.record_of(WS, &c).map(|r| json!({ "status": r["status"], "tasks": r["tasks"].as_array().map(|t| t.len()), "last": r["last_seq"], "waits": r["waits_for"], "queued": r["queued"] })), w.app.store.read(|x| rooms_member(x, &w.room, b)).ok()) });
        assert!(calm > 25, "it does not come to rest: {}\n{:?}", show(&w), where_(&w));
        let f = super::feed(&w.app, &w.room);
        let first = |t: &str| t.lines().next().unwrap_or("").to_string();
        let counted: i64 = f.iter().filter_map(|l| l.data["more"].as_i64()).sum();
        let mut missing = Vec::new();
        for who in ["pilot", "sova", "lira"] {
            let all: Vec<Value> = std::fs::read_to_string(w.real.home.join("said").join(who)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            for (k, t) in all.iter().enumerate() {
                let n = f.iter().filter(|l| l.kind == "answer" && first(&l.text) == t["token"].as_str().unwrap()).count();
                assert!(n <= 1, "{} stands there {n} times: {}", t["token"], show(&w));
                // (the last word of its matter, well said, with nothing of it to come: it is the answer, or a late one)
                if n == 0 && t["how"] == "said" && t["more"] == 0 && !all[k + 1..].iter().any(|x| x["matter"] == t["matter"]) { missing.push(t["token"].as_str().unwrap().to_string()); }
            }
        }
        if !kills { assert!(missing.len() as i64 <= counted, "{missing:?} are not there, {counted} are counted: {}", show(&w)); }
        w.end().await;
    }
    println!("{met:?}");
}
fn rooms_member(c: &rusqlite::Connection, room: &str, bot: &str) -> anyhow::Result<String> { Ok(c.query_row("SELECT 'seen ' || seen_seq || ', stop ' || COALESCE(stop_at, '-') FROM room_members WHERE room = ?1 AND bot = ?2", [room, bot], |r| r.get(0))?) }

/// Files both ways over the adapter: one the owner sends lies in the directory of the bot's chat, whole, and Git sees nothing of it; the bot hands it in with his
/// own tool, reads that it is in the room, and it stands under his answer and comes back byte for byte; a colleague he asks finds both; what the tool refuses
/// leaves nothing; a room that is deleted takes the copies along.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn files_go_both_ways() {
    let w = World::new().await;
    let bytes: String = (0..60_000).map(|k| format!("{k},review\n")).collect();
    let at = |path: &str| format!("http://127.0.0.1:{}/agents/api{path}", w.port.load(SeqCst));
    let (id, all) = ("h7k2m9x4p1q8r5t3v6w0y2z4", bytes.as_bytes());
    let mut have = 0;
    while have < all.len() { let r = w.http.put(at(&format!("/uploads/{id}?at={have}&size={}", all.len()))).body(all[have..all.len().min(have + crate::uploads::PIECE_MAX)].to_vec()).send().await.unwrap(); assert!(r.status().is_success(), "{}", r.status()); have = r.json::<Value>().await.unwrap()["have"].as_u64().unwrap() as usize; }
    let (one, folder) = ("reviews_of_December.csv", format!("agentverse-files/{}", w.room));
    w.real.plan("pilot", &[json!({ "calls": [["send_report", { "text": "Here", "files": [format!("{folder}/1/{one}")] }], ["send_report", { "text": "And this", "files": ["no such file.csv"] }]], "say": "In the table.\n@sova: check" }), json!({ "say": "The result." })]);
    w.real.plan("sova", &[json!({ "say": "Right." })]);
    w.ask(Method::POST, &format!("/rooms/{}/messages", w.room), json!({ "rid": "m1", "text": "Where do people get lost?", "files": [{ "file": id, "name": "reviews of December.csv" }], "shown": [P] })).await;
    w.ends(&["P: In the table. →S check", "S: Right.", "P: The result."]).await;
    let home = &w.real.home;
    assert_eq!((std::fs::read_to_string(home.join(&folder).join("1").join(one)).unwrap() == bytes, std::fs::read_to_string(home.join("agentverse-files/.gitignore")).unwrap().as_str()), (true, "*\n"));
    let calls = std::fs::read_to_string(home.join("calls/pilot")).unwrap();
    assert!(calls.contains("sent: the file is in the room, under your answer.") && calls.lines().count() == 2 && calls.lines().nth(1).unwrap().contains("there is no such file"), "{calls}");
    let v = w.ask(Method::GET, &format!("/rooms/{}", w.room), json!({})).await;
    let f = &v["lines"][1]["files"][0];
    assert_eq!((f["name"].as_str(), f["size"].as_u64(), v["members"][0]["dir"].as_str()), (Some(one), Some(all.len() as u64), home.to_str()), "{v}");
    assert!(w.http.get(at(&format!("/rooms/{}/files/{}", w.room, f["file"].as_str().unwrap()))).send().await.unwrap().bytes().await.unwrap() == all);
    let t = w.real.told("sova")[0]["text"].as_str().unwrap().replace(&home.display().to_string(), HOME);
    assert!(t.contains(&format!("  file of [1]: {HOME}/{folder}/1/{one} (")) && t.contains(&format!("  file of [2]: {HOME}/{folder}/2/{one} (")), "{t}");
    w.ask(Method::DELETE, &format!("/rooms/{}", w.room), json!({})).await;
    assert!(until(30, || (!home.join(&folder).exists()).then_some(())).await.is_some(), "{}", w.log());
    w.end().await;
}

/// A bot as a step of a workflow, over the adapter: he gives the work to a worker, says so and ends his turn. The step is with him until that one has reported and he has told what came of it; the next step gets that. And "Stop" takes the worker along.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_step_waits_for_the_workers_of_its_bot() {
    let w = World::new().await;
    let given = json!([["start_worker", { "title": "the build", "task": "[[wk]] build it" }]]);
    w.real.plan("pilot", &[json!({ "calls": given, "say": "Given to a worker, I will tell you how it ends." }), json!({ "say": "The build is green: 214 tests." })]);
    w.real.plan("wk", &[json!({ "wait": "wk-go", "say": "Built, 214 tests." }), json!({ "wait": "never", "say": "no" })]);
    let g = json!({ "v": 1, "placed": false, "steps": [{ "id": "s1", "kind": "start" }, { "id": "p", "kind": "bot", "name": "Pilot", "bot": P, "chat": "own", "task": "[[pilot]] Build it and say what came of it." }, { "id": "a", "kind": "ask", "question": "Release it?" }], "arrows": [{ "from": "s1", "to": "p", "exit": "" }, { "from": "p", "to": "a", "exit": "" }] });
    let id = w.ask(Method::POST, "/flows", json!({ "workspace": WS, "dir": "", "name": "The release", "graph": g })).await["id"].as_str().unwrap().to_string();
    let run = |n: i64| { let (w, id) = (&w, id.clone()); async move { w.ask(Method::GET, &format!("/flows/{id}/runs/{n}"), json!({})).await } };
    let step = |v: &Value, s: &str| v["steps"].as_array().into_iter().flatten().find(|x| x["id"] == s).map(|x| format!("{}/{} {}", x["state"].as_str().unwrap(), x["why"].as_str().unwrap(), x["preview"].as_str().unwrap())).unwrap_or("-".into());
    let worker = || w.app.hub.chats_of(WS).into_iter().rfind(|c| c["bot"]["kind"] == "worker").unwrap_or(Value::Null);
    w.ask(Method::POST, &format!("/flows/{id}/start"), json!({ "key": "hand-0001" })).await;
    assert!(until(60, || (worker()["status"] == "working" && w.app.hub.chats_of(WS).iter().any(|c| c["title"] == "The release" && c["status"] == "idle" && c["usage"]["turns"] == 1)).then_some(())).await.is_some(), "{}\n{}", worker(), w.log());
    tokio::time::sleep(Duration::from_secs(12)).await; let v = run(1).await; assert_eq!((step(&v, "p").as_str(), step(&v, "a").as_str()), ("working/ ", "-"), "his worker is at it: {v}");
    w.real.go("wk-go"); let mut v = Value::Null; for _ in 0..120 { v = run(1).await; if step(&v, "a").starts_with("waiting") { break } tokio::time::sleep(Duration::from_millis(500)).await; }
    assert_eq!((step(&v, "p").as_str(), step(&v, "a").as_str()), ("done/ The build is green: 214 tests.", "waiting/ask "), "{v}\n{}", w.log());
    // the next one is stopped while its worker is at it
    w.ask(Method::POST, &format!("/flows/{id}/runs/1/stop"), json!({})).await; w.real.plan("pilot", &[json!({ "calls": given, "say": "Given away." })]); let had = worker()["id"].clone(); w.ask(Method::POST, &format!("/flows/{id}/start"), json!({ "key": "hand-0002" })).await;
    assert!(until(60, || (worker()["id"] != had && worker()["status"] == "working").then_some(())).await.is_some(), "{}\n{}", worker(), w.log()); tokio::time::sleep(Duration::from_secs(3)).await; w.ask(Method::POST, &format!("/flows/{id}/runs/2/stop"), json!({})).await;
    assert!(until(60, || (worker()["alive"] == false).then_some(())).await.is_some(), "{}\n{}", worker(), w.log());
    w.end().await;
}
