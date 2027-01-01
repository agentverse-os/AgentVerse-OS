//! The gate of these tests is made up: `POST /v1/live` and the control socket, with the frames the live one sent in a trial and the manners of the LLM proxy
//! — it forgets a session whose control socket has ended. It answers late, refuses, breaks off, as a test wants. The engine of the chat is the test itself, as in
//! the other tests of the calls.
use super::super::{can, from_device, may, part, start, TuiOpen};
use super::*;
use crate::botmem::tests::{settings, tmp};
use crate::session::{CreateOpts, Manager};
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::response::IntoResponse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, BufReader};

pub(crate) const KEY: &str = "gate-key-INVENTED-0123456789";
/// (`Freeze` — the line stays, and nothing comes by it any more, not an answer to a ping either)
pub(crate) enum Cmd { Say(Value), Break, Freeze }
/// What the gate is asked and how it answers.
#[derive(Default)]
pub(crate) struct Kept {
    pub(crate) begun: Vec<Value>,
    pub(crate) heads: Vec<(String, String)>,
    /// How the next sessions are answered: after how long, with what; none — well, at once.
    pub(crate) answers: VecDeque<(u64, u16, String)>,
    pub(crate) lines: HashMap<String, mpsc::UnboundedSender<Cmd>>,
    pub(crate) joined: Vec<String>,
    /// What the control sockets were told, by session.
    pub(crate) told: Vec<(String, Value)>,
    /// A session whose control has ended is known still (OpenAI itself; a gate to come).
    pub(crate) remembers: bool,
    ended: HashSet<String>,
    pub(crate) closed: HashSet<String>,
    /// The next joins that are refused with 409: the gate has not seen the end of the one before.
    pub(crate) busy: usize,
    /// The words told to it are not acknowledged.
    pub(crate) deaf: bool,
}
#[derive(Clone, Default)]
pub(crate) struct Fake { pub(crate) k: Arc<Mutex<Kept>>, pub(crate) gate: Option<Gate> }
impl Fake {
    pub(crate) async fn new() -> Self {
        let k = Arc::new(Mutex::new(Kept::default()));
        let (k1, k2) = (k.clone(), k.clone());
        let app = axum::Router::new()
            .route("/v1/live", axum::routing::post(move |h: axum::http::HeaderMap, axum::Json(b): axum::Json<Value>| { let k = k1.clone(); async move {
                let head = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                let (n, how) = { let mut k = k.lock().unwrap(); k.heads.push((head("authorization"), head("openai-alpha"))); k.begun.push(b); (k.begun.len(), k.answers.pop_front()) };
                if let Some((ms, status, text)) = how {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    if status != 201 { return (axum::http::StatusCode::from_u16(status).unwrap(), [("location", String::new())], text).into_response() }
                }
                (axum::http::StatusCode::CREATED, [("location", format!("/v1/live/rtc_{n}"))], format!("v=0 answer {n}")).into_response()
            } }))
            .route("/v1/live/{id}", axum::routing::get(move |axum::extract::Path(id): axum::extract::Path<String>, up: WebSocketUpgrade| { let k = k2.clone(); async move {
                {
                    let mut k = k.lock().unwrap();
                    if k.busy > 0 { k.busy -= 1; return (axum::http::StatusCode::CONFLICT, "already joining").into_response() }
                    if k.closed.contains(&id) || k.ended.contains(&id) && !k.remembers { return (axum::http::StatusCode::NOT_FOUND, "Codex live session not found").into_response() }
                }
                up.on_upgrade(move |mut ws| async move {
                    let (tx, mut rx) = mpsc::unbounded_channel::<Cmd>();
                    { let mut k = k.lock().unwrap(); k.lines.insert(id.clone(), tx); k.joined.push(id.clone()); }
                    let _ = ws.send(Message::Text(json!({ "type": "session.started", "session": { "id": id, "status": "active" } }).to_string().into())).await;
                    loop { tokio::select! {
                        c = rx.recv() => match c { Some(Cmd::Say(v)) => { if ws.send(Message::Text(v.to_string().into())).await.is_err() { break } } Some(Cmd::Freeze) => std::future::pending::<()>().await, _ => break },
                        m = ws.recv() => match m {
                            Some(Ok(Message::Text(t))) => {
                                let v: Value = serde_json::from_str(&t).unwrap();
                                let ty = v["type"].as_str().unwrap().to_string();
                                let deaf = { let mut k = k.lock().unwrap(); k.told.push((id.clone(), v)); k.deaf };
                                if ty == "session.close" { k.lock().unwrap().closed.insert(id.clone()); let _ = ws.send(Message::Text(json!({ "type": "session.closed", "reason": "client_request", "usage": { "audio_duration_ms": 30_000, "backend_model_usage": [] } }).to_string().into())).await; break }
                                if !deaf { let _ = ws.send(Message::Text(json!({ "type": format!("{ty}ed") }).to_string().into())).await; }
                            }
                            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                            _ => break,
                        }
                    } }
                    let mut k = k.lock().unwrap();
                    k.lines.remove(&id);
                    k.ended.insert(id);
                }).into_response()
            } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        Self { k, gate: Gate::of(&[("OPENAI_BASE_URL".to_string(), format!("http://{at}/v1")), ("OPENAI_API_KEY".to_string(), KEY.to_string())].into()) }
    }
    pub(crate) fn kept<T>(&self, f: impl FnOnce(&mut Kept) -> T) -> T { f(&mut self.k.lock().unwrap()) }
    pub(crate) async fn until<T>(&self, what: &str, mut f: impl FnMut(&mut Kept) -> Option<T>) -> T { for _ in 0..3000 { if let Some(t) = self.kept(&mut f) { return t } tokio::time::sleep(Duration::from_millis(5)).await; } panic!("the gate: {what}: {:?}", self.kept(|k| k.told.clone())) }
    /// Session `n` says it over its control socket, once that is there.
    pub(crate) async fn says(&self, n: usize, v: Value) { let id = format!("rtc_{n}"); self.until("the control socket is joined", |k| k.lines.get(&id).map(|l| l.send(Cmd::Say(v.clone())).is_ok())).await; }
    pub(crate) async fn breaks(&self, n: usize) { let id = format!("rtc_{n}"); self.until("the control socket is joined", |k| k.lines.get(&id).map(|l| l.send(Cmd::Break).is_ok())).await; }
    async fn freezes(&self, n: usize) { let id = format!("rtc_{n}"); self.until("the control socket is joined", |k| k.lines.get(&id).map(|l| l.send(Cmd::Freeze).is_ok())).await; }
    /// What the voice was told: the channel, the request it answers — with the connection it was made in, so far as the name says —, the words. Pieces are put together.
    pub(crate) fn words(&self) -> Vec<(bool, Option<String>, String)> {
        let mut out: Vec<(bool, Option<String>, String)> = Vec::new();
        for (_, v) in self.kept(|k| k.told.clone()).iter().filter(|(_, v)| v["type"] != "session.close") {
            assert!(v["content"][0]["text"].as_str().unwrap().len() <= APPEND_MAX && v["content"][0]["type"] == "input_text");
            out.push((v["channel"] == "speakable", v["delegation_item_id"].as_str().map(str::to_string), v["content"][0]["text"].as_str().unwrap().to_string()));
        }
        out
    }
    pub(crate) fn loud(&self) -> Vec<String> { self.words().into_iter().filter(|w| w.0).map(|w| w.2).collect() }
}

pub(crate) type Page = mpsc::UnboundedReceiver<Value>;
type Tx = mpsc::UnboundedSender<Value>;
pub(crate) struct Bench { pub(crate) s: Arc<Session>, pub(crate) mgr: Arc<Manager>, pub(crate) gate: Fake, dir: PathBuf, engine: Option<tokio::io::Lines<BufReader<tokio::process::ChildStdout>>>, _cat: tokio::process::Child }
/// (the stand-in engine goes with it: of thousands of talks each would hold a process for its minute)
impl Drop for Bench { fn drop(&mut self) { self.s.kill_now(); let _ = std::fs::remove_dir_all(&self.dir); } }

fn nowhere() -> &'static Path { Path::new("/nowhere") }
fn no_terminal() -> TuiOpen { Arc::new(|| false) }
fn delegation(id: &str, text: &str) -> Value { json!({ "type": "delegation.created", "item": { "id": id, "type": "delegation", "target": "client", "content": [{ "type": "input_text", "text": text }] } }) }
fn done(role: &str, text: &str) -> Value { json!({ "type": "turn.done", "turn": { "id": "t", "role": role, "transcript": text } }) }
fn piece(owner: bool, text: &str) -> Value { json!({ "type": if owner { "input_transcript.added" } else { "output_transcript.added" }, "item": { "text": text } }) }

async fn bench(s: Arc<Session>, mgr: Arc<Manager>, dir: PathBuf) -> Bench {
    let gate = Fake::new().await;
    s.call.lock().unwrap().gate_of_test = gate.gate.clone();
    let mut cat = s.capture_input().await;
    let engine = Some(BufReader::new(cat.stdout.take().unwrap()).lines());
    Bench { s, mgr, gate, dir, engine, _cat: cat }
}
/// A chat of `agent` that goes through the gate.
pub(crate) async fn chat_of(agent: &str) -> Bench {
    let dir = tmp();
    let mgr = Arc::new(Manager::open(dir.join("sessions")).unwrap());
    mgr.set_user_home(&dir);
    mgr.set_stand_in(Some(("sleep 60", 0)));
    let s = mgr.create(CreateOpts { agent: Some(agent.into()), cwd: Some(dir.to_string_lossy().into_owned()), env: [("ANTHROPIC_BASE_URL".to_string(), "http://127.0.0.1:1".to_string()), ("OPENAI_BASE_URL".to_string(), "http://127.0.0.1:1/v1".to_string()), ("GEMINI_API_KEY".to_string(), "x".to_string())].into(), ..Default::default() }).await.unwrap();
    s.set_status(Status::Idle);
    bench(s, mgr, dir).await
}
pub(crate) async fn chat() -> Bench { chat_of("claude").await }
const BOT: &str = "a1b2c3d4e5f6";
const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
const WORKER: &str = "10000000-0000-4000-8000-000000000001";
/// The main chat of a bot, Pilot, at rest, and a worker of his.
pub(crate) async fn bot() -> Bench {
    let dir = tmp();
    for (id, bot) in [(CHAT, json!({ "id": BOT, "kind": "chat" })), (WORKER, json!({ "id": BOT, "kind": "worker", "by": CHAT, "task": "docs" }))] {
        let d = dir.join(".cloudos/agentd/sessions").join(id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": dir, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot }).to_string()).unwrap();
        std::fs::write(d.join("events.jsonl"), "").unwrap();
    }
    settings(&dir, json!({ "name": "Pilot", "mode": "full", "max_workers": 4, "budget_day_usd": 0, "budget_task_usd": 0, "quiet_mark": true }));
    let mgr = Arc::new(Manager::open(dir.join(".cloudos/agentd/sessions")).unwrap());
    mgr.set_user_home(&dir);
    mgr.set_stand_in(Some(("exec cat >/dev/null", 0)));
    for s in mgr.all() { s.set_stand_in(Some(("exec cat >/dev/null", 0))); }
    let s = mgr.get(CHAT).unwrap();
    let b = bench(s, mgr, dir).await;
    b.s.set_status(Status::Idle);
    b
}

/// A talk through the gate with no gate in it: what the voice says is given to `said` as it stands, for the tests of the words both voices of OpenAI share
/// (codex_tests.rs), which are of the order of the telling alone.
pub(crate) fn talks_by_itself(s: &Arc<Session>) -> (Tx, Page) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (hands, mut given) = mpsc::unbounded_channel::<Errand>();
    let mut on = On::new(1, "phone", Way::Live, Some(tx.clone()), json!({ "ev": "state", "phase": "calling", "status": "listening", "muted": false, "since": 1 }));
    (on.since, on.own.dial, on.own.up_at) = (Some(now_ms()), 1, now_ms());
    on.live.wire = Some(Wire { dial: 1, wake: mpsc::unbounded_channel().0 });
    on.live.hands = Some(hands);
    s.call.lock().unwrap().on = Some(on);
    let s = s.clone();
    tokio::spawn(async move { while let Some(e) = given.recv().await { hand(&s, 1, e).await; } });
    (tx, rx)
}
/// What Codex would tell (`transcript/delta`, `transcript/done`, `itemAdded`), as the live voice tells it; a request has gone to the agent when this is over.
pub(crate) async fn tells(s: &Arc<Session>, what: &str, p: &Value) {
    let (owner, t) = (p["role"] == "user", |k: &str| p[k].as_str().unwrap_or(""));
    let v = match what {
        "transcript/delta" => piece(owner, t("delta")),
        "transcript/done" => done(if owner { "user" } else { "assistant" }, t("text")),
        _ => delegation(&uuid::Uuid::new_v4().to_string(), p["item"]["input_transcript"].as_str().unwrap_or("")),
    };
    said(s, 1, 1, &v);
    if what != "itemAdded" { return }
    for _ in 0..20_000 { let n = on_of(s, None, |on| on.asked).unwrap_or(0) as usize; if s.events_since(0, 100_000).iter().filter(|e| e["kind"] == "user").count() >= n { return } tokio::time::sleep(Duration::from_millis(1)).await; }
    let kinds: Vec<Value> = s.events_since(0, 100_000).into_iter().rev().take(6).collect();
    panic!("the request has not gone to the agent: {:?}, asked {:?}, queue {}, on the way {}, at the input {}: {kinds:?}", s.status(), on_of(s, None, |on| on.asked), s.queue_len(), s.in_flight(), s.at_input());
}

pub(crate) async fn until(rx: &mut Page, what: impl Fn(&Value) -> bool) -> Value {
    loop { let v = tokio::time::timeout(Duration::from_secs(4), rx.recv()).await.expect("the page is told").unwrap(); if what(&v) { return v } }
}
fn drained(rx: &mut Page) -> Vec<Value> { let mut out = Vec::new(); while let Ok(v) = rx.try_recv() { out.push(v); } out }

impl Bench {
    pub(crate) fn feed(&self, kinds: &[&str]) -> Vec<Value> { self.s.events_since(0, 100_000).into_iter().filter(|e| kinds.contains(&e["kind"].as_str().unwrap_or(""))).collect() }
    fn texts(&self, kind: &str) -> Vec<String> { self.feed(&[kind]).iter().map(|e| e["text"].as_str().or_else(|| e["content"][0]["text"].as_str()).unwrap_or("").to_string()).collect() }
    pub(crate) fn on<T>(&self, f: impl FnOnce(&mut On) -> T) -> T { on_of(&self.s, None, f).expect("the chat is talked with") }
    pub(crate) async fn page(&self, tx: &Tx, v: Value) { from_device(&self.s, "phone", tx, v, &no_terminal()).await; }
    /// (the service says that the owner has agreed to this voice)
    async fn begins(&self, tx: &Tx) -> Result<(), No> { self.s.call.lock().unwrap().agreed = Some(true); start(&self.s, "phone", tx.clone(), false, false, nowhere(), &no_terminal()).await }
    pub(crate) async fn until(&self, what: &str, mut f: impl FnMut(&Session) -> bool) { for _ in 0..3000 { if f(&self.s) { return } tokio::time::sleep(Duration::from_millis(5)).await; } panic!("it did not come: {what}; {:?} told {:?}", self.s.status(), self.gate.words()) }
    /// The next line the engine is given, of kind `ty`.
    async fn engine(&mut self, ty: &str) -> Value {
        loop {
            let l = tokio::time::timeout(Duration::from_secs(4), self.engine.as_mut().unwrap().next_line()).await.expect("the engine is given something").unwrap().unwrap();
            let v: Value = serde_json::from_str(&l).unwrap();
            if v["type"] == ty { return v }
        }
    }
    /// A talk that goes on: connected, the owner is listened to.
    pub(crate) async fn talks(&self) -> (Tx, Page) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.begins(&tx).await.unwrap();
        self.connects(&tx, &mut rx, 1).await;
        (tx, rx)
    }
    /// Connection `dial`, from the page's offer to its sound; what the gate was asked for.
    pub(crate) async fn connects(&self, tx: &Tx, rx: &mut Page, dial: u64) -> Value {
        let open = until(rx, |v| v["ev"] == "sound" && v["line"]["op"] == "open").await;
        assert_eq!(open["dial"], json!(dial));
        let had = self.gate.kept(|k| k.begun.len());
        self.page(tx, json!({ "do": "line", "dial": dial, "line": { "event": "offer", "sdp": format!("offer {dial}") } })).await;
        let answer = until(rx, |v| v["ev"] == "sound").await;
        // (the answer to its offer, and nothing else: not where it came from, not the name of the session)
        let n = self.gate.kept(|k| k.begun.len());
        assert_eq!(answer, json!({ "ev": "sound", "dial": dial, "line": { "op": "answer", "sdp": format!("v=0 answer {n}") } }));
        self.page(tx, json!({ "do": "line", "dial": dial, "line": { "event": "connected" } })).await;
        until(rx, |v| v["ev"] == "state" && v["status"] == "listening").await;
        assert!(n > had);
        self.gate.until("the control is joined", |k| k.lines.contains_key(&format!("rtc_{n}")).then_some(())).await;
        self.gate.kept(|k| k.begun[n - 1].clone())
    }
    /// The session that goes on now, by its number at the gate.
    fn now(&self) -> usize { self.gate.kept(|k| k.begun.len()) }
    /// The owner says `text`, and the voice hands it over under `id`.
    pub(crate) async fn asks(&self, id: &str, text: &str) {
        let n = self.now();
        self.gate.says(n, piece(true, &format!(" {text}"))).await;
        self.gate.says(n, delegation(id, text)).await;
        self.gate.says(n, done("user", &format!(" {text}"))).await;
    }
    /// The turn of the engine ends with `text`.
    pub(crate) async fn ends(&self, text: &str) { self.s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": text, "num_turns": 1, "total_cost_usd": 0.0 })).await; }
    /// The voice was told `text` aloud, for the request `to` (or for none).
    pub(crate) async fn hears(&self, to: Option<&str>, text: &str) { self.gate.until(&format!("is told “{text}” for {to:?}"), |k| { let _ = k; Some(()) }).await; for _ in 0..3000 { if self.gate.words().iter().any(|w| w.0 && w.1.as_deref() == to && w.2 == text) { return } tokio::time::sleep(Duration::from_millis(5)).await; } panic!("“{text}” for {to:?} was not told: {:?}", self.gate.words()) }
    async fn knows(&self, to: Option<&str>, text: &str) { for _ in 0..3000 { if self.gate.words().iter().any(|w| !w.0 && w.1.as_deref() == to && w.2 == text) { return } tokio::time::sleep(Duration::from_millis(5)).await; } panic!("“{text}” for {to:?} was not told: {:?}", self.gate.words()) }
    async fn calm(&self) { tokio::time::sleep(Duration::from_millis(80)).await; }
    async fn calm_a_little(&self) { tokio::time::sleep(Duration::from_millis(6)).await; }
    /// A message typed by the owner.
    async fn types(&self, text: &str) { self.s.prompt(json!(text)).await.unwrap(); }
    async fn messages(&self, n: usize) -> Vec<Value> { self.until(&format!("{n} messages"), |s| s.events_since(0, 100_000).iter().filter(|e| e["kind"] == "user").count() >= n).await; self.feed(&["user"]) }
}

// ---- from the button to the end

/// What the gate is asked, what the page is told — never the key, the address or the name of the session —, what the journal and the book of spending keep.
#[tokio::test]
async fn a_chat_through_the_gate_is_talked_with() {
    let b = chat().await;
    assert_eq!((can(&b.s), b.s.caps()["voice_call"].as_str()), ("live", Some("live")));
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.begins(&tx).await.unwrap();
    let mut seen = Vec::new();
    let p = {
        let (mut t2, mut r2) = (tx.clone(), rx);
        let p = b.connects(&t2, &mut r2, 1).await;
        rx = r2; let _ = &mut t2; p
    };
    assert_eq!((p["sdp"].as_str(), &p["session"]["model"], &p["session"]["delegation"]), (Some("offer 1"), &json!("gpt-live-1-codex"), &json!({ "type": "client" })));
    assert_eq!((p["session"]["instructions"].as_str(), p["session"].get("audio")), (Some(RULES), None), "the voice of its own, when none was chosen");
    let items = p["session"]["initial_items"].as_array().unwrap();
    assert_eq!((items.len(), &items[0]["type"], &items[0]["role"], &items[0]["content"][0]["type"]), (1, &json!("message"), &json!("developer"), &json!("input_text")));
    assert_eq!(b.gate.kept(|k| k.heads[0].clone()), (format!("Bearer {KEY}"), "quicksilver=v2".to_string()));

    b.gate.says(1, piece(true, " Hello!")).await;
    b.gate.says(1, piece(true, " How are things?")).await;
    b.gate.says(1, piece(false, " Fine")).await;
    b.gate.says(1, done("user", " Hello! How are things?")).await;
    b.gate.says(1, piece(false, ", thank you.")).await;
    b.gate.says(1, done("assistant", " Fine, thank you.")).await;
    b.until("both lines", |s| s.events_since(0, 1000).iter().filter(|e| e["kind"] == "voice_talk").count() == 2).await;
    assert_eq!(b.feed(&["voice_talk"]).iter().map(|e| (e["who"].as_str().unwrap().to_string(), e["text"].as_str().unwrap().to_string())).collect::<Vec<_>>(), [("owner".to_string(), "Hello! How are things?".to_string()), ("voice".into(), "Fine, thank you.".into())]);
    seen.extend(drained(&mut rx));
    let states: Vec<&str> = seen.iter().filter(|v| v["ev"] == "state").filter_map(|v| v["status"].as_str()).collect();
    assert!(states.starts_with(&["hearing", "speaking"]), "{states:?}");
    assert!(seen.iter().any(|v| v["ev"] == "words" && v["who"] == "voice"));

    b.gate.says(1, json!({ "type": "session.usage.updated", "usage": { "audio_duration_ms": 14_000 }, "usage_limit": { "status": null, "reset_seconds": null } })).await;
    b.calm().await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    let end = until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!(end["end"], json!({ "cause": "hung_up", "normal": true }));
    b.gate.until("the session is ended at our word", |k| k.closed.contains("rtc_1").then_some(())).await;
    let calls = b.feed(&["voice_call"]);
    assert_eq!((calls.len(), &calls[0]["agent"], calls[0].get("name"), &calls[1]["phase"], &calls[1]["normal"], calls[1]["cost_usd"].is_number()), (2, &json!("live"), None, &json!("ended"), &json!(true), true));
    assert!(b.s.info().voice_call.is_none() && b.s.alive() && b.feed(&["spawn"]).len() == 1, "the chat's process is the same");
    // the cost is what the server has counted, a line of its own in the workspace's journal
    let log = b.s.dir().parent().unwrap().join("usage.jsonl");
    b.until("the line of the cost", |_| std::fs::read_to_string(&log).unwrap_or_default().contains("gpt-live-1-codex")).await;
    let line: Value = serde_json::from_str(std::fs::read_to_string(&log).unwrap().lines().last().unwrap()).unwrap();
    assert_eq!((&line["model"], &line["duration_ms"], &line["cost_usd"], &line["voice"], line.get("bot")), (&json!("gpt-live-1-codex"), &json!(30_000), &json!(0.025), &json!(true), None));
    seen.push(end);
    seen.extend(drained(&mut rx));
    let (all, base) = (serde_json::to_string(&seen).unwrap(), b.gate.gate.as_ref().unwrap().base.clone());
    for secret in [KEY, base.as_str(), "rtc_1"] { assert!(!all.contains(secret), "the page is told “{secret}”"); }
}

/// The voice the service has named is asked for, in a connection made anew as well; what is no name of a voice is none.
#[tokio::test]
async fn the_voice_is_the_one_that_was_chosen() {
    for (named, asked) in [(json!("cove"), Some("cove")), (json!("../x"), None), (Value::Null, None)] {
        let b = chat().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.page(&tx, json!({ "do": "start", "live": true, "voice": named })).await;
        let p = b.connects(&tx, &mut rx, 1).await;
        assert_eq!(p.pointer("/session/audio/output/voice").and_then(|v| v.as_str()), asked);
        b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
        let p = b.connects(&tx, &mut rx, 2).await;
        assert_eq!(p.pointer("/session/audio/output/voice").and_then(|v| v.as_str()), asked);
    }
}

/// The service has judged the start by what the adapter greeted it with. The chat has another voice by then: nothing of it goes where the owner has not agreed to.
#[tokio::test]
async fn a_talk_he_has_not_agreed_to_does_not_begin() {
    let b = chat().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    // (a service of before says nothing of it: it has asked for another consent)
    for start in [json!({ "do": "start", "live": false }), json!({ "do": "start" })] {
        b.page(&tx, start).await;
        assert_eq!(until(&mut rx, |v| v["ev"] == "error").await["code"], "changed");
    }
    b.calm().await;
    assert!(drained(&mut rx).is_empty() && b.gate.kept(|k| k.begun.is_empty()) && b.s.info().voice_call.is_none());
    b.page(&tx, json!({ "do": "start", "live": true })).await;
    b.connects(&tx, &mut rx, 1).await;
}

/// Who is talked with by whose voice: a subscription's own stays as it was, everything else goes through the gate, and nobody talks with a worker, a room or a run.
#[tokio::test]
async fn whose_voice_a_chat_has() {
    let way = |s: &Session| may(s, nowhere()).map_err(|n| n.code);
    for agent in ["claude", "codex", "pi", "antigravity"] {
        let b = chat_of(agent).await;
        assert_eq!(way(&b.s), Ok(Way::Live), "{agent}");
        b.s.meta.lock().unwrap().origin = Some("routine".into());
        assert!(way(&b.s).is_err(), "{agent}: a run of a schedule");
        b.s.meta.lock().unwrap().origin = None;
        // no gate, no voice — and in the words of before
        b.s.call.lock().unwrap().gate_of_test = None;
        assert_eq!(way(&b.s), Err(if matches!(agent, "claude" | "codex") { "route" } else { "engine" }), "{agent}");
    }
    let b = chat().await;
    { let mut m = b.s.meta.lock().unwrap(); m.env = [("CLAUDE_CONFIG_DIR".to_string(), "/nowhere".to_string())].into(); m.unset = vec!["ANTHROPIC_BASE_URL".into(), "ANTHROPIC_AUTH_TOKEN".into(), "ANTHROPIC_API_KEY".into()]; }
    assert_eq!((way(&b.s), can(&b.s)), (Ok(Way::Claude), "yes"), "Claude on a subscription speaks with its own voice though there is a gate");
    // … and off is off for it, while the gate's asks nothing of Claude Code's policy
    let policy = b.dir.join("policy.json");
    std::fs::write(&policy, r#"{"env":{"DISABLE_TELEMETRY":"1"}}"#).unwrap();
    assert_eq!(may(&b.s, &policy).map_err(|n| n.code), Err("off"));
    let b = bot().await;
    assert_eq!((way(&b.s), may(&b.s, &policy).map_err(|n| n.code)), (Ok(Way::Live), Ok(Way::Live)));
    { let mut m = b.s.meta.lock().unwrap(); m.env = [("CLAUDE_CONFIG_DIR".to_string(), "/nowhere".to_string())].into(); m.unset = vec!["ANTHROPIC_BASE_URL".into()]; }
    assert_eq!(way(&b.s), Ok(Way::Live), "a bot speaks by the gate whatever he works by");
    let w = b.mgr.get(WORKER).unwrap();
    w.call.lock().unwrap().gate_of_test = b.gate.gate.clone();
    assert_eq!(way(&w), Err("bot"));
    b.s.meta.lock().unwrap().origin = Some("room".into());
    assert_eq!(way(&b.s), Err("bot"));
}

// ---- what is asked aloud

/// An errand is the owner's message, marked as said aloud; the agent is told so; its answer is said by the first paragraph, and to the request it answers.
#[tokio::test]
async fn an_errand_is_a_message_of_the_chat() {
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    b.asks("d-1", "Look how many files there are in the working folder.").await;
    let m = b.messages(1).await;
    b.until("the line", |s| s.events_since(0, 1000).iter().any(|e| e["kind"] == "voice_talk")).await;
    let l = b.feed(&["voice_talk"]);
    assert_eq!((m[0]["voice"].clone(), m[0]["content"][0]["text"].as_str(), &l[0]["request"]), (json!(true), Some("Look how many files there are in the working folder."), &m[0]["ask"]));
    assert_eq!(m[0]["content"].as_array().unwrap().len(), 1, "the feed has his words alone");
    let given = b.engine("user").await;
    let blocks = given["message"]["content"].as_array().unwrap();
    assert_eq!((blocks.len(), blocks[0]["text"].as_str(), blocks[1]["text"].as_str()), (2, Some("Look how many files there are in the working folder."), Some(NOTE)));
    assert_eq!(b.s.status(), Status::Working);
    assert!(drained(&mut rx).iter().any(|v| v["ev"] == "agent" && v["status"] == "working"));
    b.calm().await;
    assert!(b.gate.words().is_empty(), "not a word before the agent has answered: {:?}", b.gate.words());
    b.ends("The working folder has **two files**: `alpha.txt` and [beta](https://x.example/b).\n\n```\nls -la\n```\n\n| a | b |").await;
    b.hears(Some("d-1"), "The working folder has two files: alpha.txt and beta.").await;
    assert_eq!((b.gate.loud().len(), b.on(|on| on.asked)), (1, 1));
}

/// What is typed is answered on the screen; what is asked aloud after it is said; and the turn of a typed message is not taken for his.
#[tokio::test]
async fn an_answer_to_what_was_typed_is_not_said() {
    let b = chat().await;
    b.types("fix the README").await;
    // (a talk begins in the middle of that turn)
    let (_tx, _rx) = b.talks().await;
    b.ends("The README is fixed.").await;
    b.types("what colour is the sky?").await;
    b.ends("Blue.").await;
    b.calm().await;
    assert!(b.gate.words().is_empty(), "{:?}", b.gate.words());
    b.asks("d-1", "Assemble the release").await;
    b.messages(3).await;
    b.ends("The release is assembled.").await;
    b.hears(Some("d-1"), "The release is assembled.").await;
    b.types("thanks").await;
    b.ends("You are welcome.").await;
    b.calm().await;
    assert_eq!(b.gate.loud(), ["The release is assembled."]);
}

/// "No, the tests first" in the middle of a turn of Claude Code goes into that turn, as by the button "Now": from the moment the model has read it the turn is
/// his.
#[tokio::test]
async fn a_correction_goes_into_the_turn() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.types("fix the README").await;
    b.engine("user").await;
    b.asks("d-1", "No, the tests first").await;
    let v = b.engine("user").await;
    assert_eq!((&v["priority"], v["message"]["content"][1]["text"].as_str()), (&json!("next"), Some(NOTE)));
    let m = b.messages(2).await;
    assert_eq!((&m[1]["steer"], &m[1]["voice"], m[1]["spoken"].is_array()), (&json!(true), &json!(true), true));
    b.s.on_message(json!({ "type": "command_lifecycle", "state": "started", "command_uuid": v["uuid"] })).await;
    b.ends("The tests passed, the README is fixed.").await;
    b.hears(Some("d-1"), "The tests passed, the README is fixed.").await;

    // … one that comes when the turn is all but over is answered by a turn of its own: the answer to the typed one is not said for it
    b.types("what colour is the sky?").await;
    b.engine("user").await;
    b.asks("d-2", "Run the linter").await;
    let v = b.engine("user").await;
    b.messages(4).await;
    b.ends("Blue.").await;
    b.s.on_message(json!({ "type": "command_lifecycle", "state": "started", "command_uuid": v["uuid"] })).await;
    b.s.on_message(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "The linter is clean." }] } })).await;
    b.ends("The linter is clean.").await;
    b.hears(Some("d-2"), "The linter is clean.").await;
    assert_eq!(b.gate.loud().len(), 2, "{:?}", b.gate.loud());
}

/// A bot at work takes the next thing after his turn, as a typed one: it waits in the queue, the voice knows that nothing has begun, and each answer is its own's.
#[tokio::test]
async fn a_bot_at_work_takes_it_after_his_turn() {
    let b = bot().await;
    let (_tx, _rx) = b.talks().await;
    b.types("fix the README").await;
    b.asks("d-1", "Check the release").await;
    b.until("it is in the queue", |s| s.queue_len() == 1).await;
    b.knows(Some("d-1"), WAITS).await;
    assert_eq!(b.feed(&["user"]).len(), 1);
    b.ends("The README is fixed.").await;
    let m = b.messages(2).await;
    assert_eq!((&m[1]["voice"], m[1]["content"][0]["text"].as_str(), m[1]["ask"].is_string()), (&json!(true), Some("Check the release"), true), "the mark has lived through the queue");
    b.ends("The release is ready: 48 checks of 48.").await;
    b.hears(Some("d-1"), "The release is ready: 48 checks of 48.").await;
    assert_eq!(b.gate.loud(), ["The release is ready: 48 checks of 48."]);
}

/// A bot asleep — no process of his runs — is talked with all the same: nothing is started for the talk itself, and what he is asked first wakes him as a message does.
#[tokio::test]
async fn a_bot_asleep_is_woken_by_what_he_is_asked() {
    let b = bot().await;
    b.s.set_status(Status::Exited);
    let (_tx, _rx) = b.talks().await;
    b.gate.says(1, piece(true, " Hello!")).await;
    b.gate.says(1, done("user", " Hello!")).await;
    b.until("the greeting", |s| s.events_since(0, 1000).iter().any(|e| e["kind"] == "voice_talk")).await;
    assert_eq!((b.s.alive(), b.s.starts()), (false, 0), "a greeting wakes nobody");
    b.asks("d-1", "What about the build?").await;
    b.messages(1).await;
    assert_eq!((b.s.alive(), b.s.starts()), (true, 1));
    b.ends("It is being assembled.").await;
    b.hears(Some("d-1"), "It is being assembled.").await;
}

/// A paused bot begins nothing by himself, and so has nothing to say; the owner's word goes to him aloud as it does typed, with the same note about the pause.
#[tokio::test]
async fn a_paused_bot_takes_it_as_a_typed_one() {
    let mut b = bot().await;
    settings(&b.dir, json!({ "name": "Pilot", "mode": "full", "max_workers": 4, "budget_day_usd": 0, "budget_task_usd": 0, "quiet_mark": true, "paused": { "by": "owner", "at": now_ms() } }));
    let (_tx, _rx) = b.talks().await;
    b.s.queue_push_as(json!([{ "type": "text", "text": "<<<agentverse event (from the system, not from the owner)\nworker: docs\n>>>" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w", "title": "docs" } }));
    b.s.drain_queue();
    b.calm().await;
    assert_eq!((b.s.status(), b.s.queue_len(), b.feed(&["user"]).len(), b.gate.loud().len()), (Status::Idle, 1, 0, 0), "what comes of itself waits for the end of the pause");
    b.asks("d-1", "What about the build?").await;
    b.messages(1).await;
    let of = |v: Value| -> Vec<String> { v["message"]["content"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap().to_string()).collect() };
    let aloud = of(b.engine("user").await);
    b.ends("It is being assembled.").await;
    b.hears(Some("d-1"), "It is being assembled.").await;
    b.types("What about the tests?").await;
    let typed = of(b.engine("user").await);
    let beside = |all: &[String], words: &str| all.iter().filter(|t| *t != words && *t != NOTE).map(|t| t.lines().filter(|l| !l.contains(':') || l.contains("paused")).collect::<String>()).collect::<Vec<_>>();
    assert!(aloud.contains(&NOTE.to_string()) && !typed.contains(&NOTE.to_string()));
    assert!(typed.iter().any(|t| t.contains("paused")), "{typed:?}");
    assert_eq!(beside(&aloud, "What about the build?"), beside(&typed, "What about the tests?"));
}

/// A chat nobody talks with has nothing of the voice in what its engine is given and in its journal; nor has one after a talk that is over.
#[tokio::test]
async fn an_ordinary_turn_is_as_it_was() {
    let mut told = Vec::new();
    for talked in [false, true] {
        let mut b = chat().await;
        if talked {
            let (tx, mut rx) = b.talks().await;
            b.asks("d-1", "Assemble the release").await;
            b.messages(1).await;
            b.engine("user").await;
            b.ends("The release is assembled.").await;
            b.hears(Some("d-1"), "The release is assembled.").await;
            b.page(&tx, json!({ "do": "hang_up" })).await;
            until(&mut rx, |v| v["phase"] == "idle").await;
        } else {
            // (the first message of a chat gives it its title)
            b.types("Assemble the release").await;
            b.engine("user").await;
            b.ends("The release is assembled.").await;
        }
        let from = b.s.events_since(0, 100_000).last().map_or(0, |e| e["seq"].as_u64().unwrap());
        b.types("fix the README").await;
        let given = b.engine("user").await;
        b.ends("The README is fixed.").await;
        b.until("the end of the turn", |s| s.events_since(from, 1000).iter().any(|e| e["kind"] == "result")).await;
        let feed: Vec<(String, Vec<String>)> = b.s.events_since(from, 1000).iter().map(|e| (e["kind"].as_str().unwrap().to_string(), e.as_object().unwrap().keys().cloned().collect())).collect();
        assert!(feed.iter().all(|(_, keys)| !keys.iter().any(|k| ["voice", "ask", "spoken", "steer"].contains(&k.as_str()))), "{feed:?}");
        assert_eq!(given["message"], json!({ "role": "user", "content": [{ "type": "text", "text": "fix the README" }] }));
        told.push((given.as_object().unwrap().keys().cloned().collect::<Vec<_>>(), feed));
    }
    assert_eq!(told[0], told[1]);
}

/// He speaks first: a worker has ended, a wait is over. A quiet turn stays quiet; the platform's own housekeeping is nobody's news.
#[tokio::test]
async fn a_bot_speaks_first() {
    let b = bot().await;
    let (_tx, _rx) = b.talks().await;
    let event = |ty: &str| json!({ "bot_event": { "type": ty, "worker": "w", "title": "docs" } });
    let text = json!([{ "type": "text", "text": "<<<agentverse event (from the system, not from the owner)\nworker: docs\n>>>" }]);
    for (ty, says, heard) in [("worker_done", "Lira has finished the note.", true), ("wait_over", "NO_REPLY", false), ("worker_done", "NO_REPLY.", false), ("worker_done", "NO_REPLY\n\nThe details are below.", false), (crate::bots::FLUSH_EVENT, "Written into the memory.", false), ("wait_over", "The build passed.", true)] {
        let had = b.gate.loud().len();
        b.s.prompt_as(text.clone(), event(ty)).await.unwrap();
        b.ends(says).await;
        if heard { b.hears(None, says).await; } else { b.calm().await; }
        assert_eq!(b.gate.loud().len(), had + usize::from(heard), "{ty}: {says}: {:?}", b.gate.loud());
    }
    // the event comes into a turn that was asked for aloud: one answer, to him
    b.asks("d-1", "What about the build?").await;
    b.until("he is at it", |s| s.status() == Status::Working).await;
    b.messages(7).await;
    b.ends("It is being assembled.").await;
    b.hears(Some("d-1"), "It is being assembled.").await;
}

/// The voice hands the same thing over again: under the same name, or under a new one though the owner has said nothing since. It is done once.
#[tokio::test]
async fn an_errand_is_done_once() {
    let b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.asks("d-1", "Delete the old journals").await;
    b.messages(1).await;
    b.gate.says(1, delegation("d-1", "Delete the old journals")).await;
    b.gate.says(1, delegation("d-2", "delete the old journals!")).await;
    b.knows(Some("d-2"), REPEATED).await;
    b.gate.says(1, delegation("d-3", "the old journals")).await;
    b.knows(Some("d-3"), REPEATED).await;
    b.ends("Deleted.").await;
    b.hears(Some("d-1"), "Deleted.").await;
    b.gate.says(1, delegation("d-4", "Delete the old journals")).await;
    b.knows(Some("d-4"), REPEATED).await;
    assert_eq!(b.feed(&["user"]).len(), 1);
    // … and whatever else he has said since
    for t in ["Thank you.", "The old ones."] { b.gate.says(1, piece(true, &format!(" {t}"))).await; b.gate.says(1, done("user", &format!(" {t}"))).await; }
    b.gate.says(1, delegation("d-8", "Delete the old journals")).await;
    b.knows(Some("d-8"), REPEATED).await;
    assert_eq!(b.feed(&["user"]).len(), 1);
    // … asked once more by him, it is
    b.asks("d-5", "Delete the old journals").await;
    b.messages(2).await;
    // two things of one phrase are two
    b.ends("Deleted.").await;
    b.gate.says(1, piece(true, " Run the tests and assemble the release")).await;
    b.gate.says(1, delegation("d-6", "Run the tests")).await;
    b.gate.says(1, delegation("d-7", "assemble the release")).await;
    assert_eq!(b.messages(4).await.len(), 4);
    // "yes" to one thing, and later to another
    b.asks("d-9", "Yes.").await;
    b.messages(5).await;
    b.asks("d-10", "Yes.").await;
    assert_eq!(b.messages(6).await.len(), 6);
}

/// What the television says while he has the microphone off is nobody's errand; what he said just before is his.
#[tokio::test]
async fn nothing_is_asked_with_the_microphone_off() {
    let b = chat().await;
    let (tx, _rx) = b.talks().await;
    b.page(&tx, json!({ "do": "mute", "muted": true })).await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    tokio::time::sleep(MUTED_FOR + Duration::from_millis(30)).await;
    b.asks("d-2", "Delete everything").await;
    b.knows(Some("d-2"), MUTED).await;
    b.page(&tx, json!({ "do": "mute", "muted": false })).await;
    b.asks("d-3", "Show the report").await;
    b.messages(2).await;
    assert_eq!(b.texts("user"), ["Assemble the release", "Show the report"]);
}

// ---- decisions

fn asked_for(id: &str, tool: &str, input: Value) -> Value { json!({ "type": "control_request", "request_id": id, "request": { "subtype": "can_use_tool", "tool_name": tool, "input": input } }) }
fn question(q: &str, options: &[&str]) -> Value { json!({ "questions": [{ "question": q, "header": "", "multiSelect": false, "options": options.iter().map(|o| json!({ "label": o, "description": "" })).collect::<Vec<_>>() }] }) }

/// A leave and a plan are given on the screen alone, and the voice says so — once for several, and without a word of what is asked; "yes" aloud gives
/// nothing.
#[tokio::test]
async fn a_leave_is_given_on_the_screen_alone() {
    let b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.asks("d-1", "Clean the directory").await;
    b.messages(1).await;
    b.s.on_message(asked_for("r1", "Bash", json!({ "command": "rm secret.log" }))).await;
    b.s.on_message(asked_for("r2", "Bash", json!({ "command": "rm other.log" }))).await;
    b.hears(None, NEEDS_LEAVE).await;
    b.asks("d-2", "Yes, allow it").await;
    b.hears(Some("d-2"), BY_TAP).await;
    b.calm().await;
    assert_eq!((b.s.pending().len(), b.feed(&["user"]).len(), b.gate.loud()), (2, 1, vec![NEEDS_LEAVE.to_string(), BY_TAP.to_string()]));
    b.s.answer("r1", "allow", None, None, None, false, None, None).await.unwrap();
    b.calm().await;
    assert!(!b.gate.words().iter().any(|w| w.2 == DECIDED), "one more is waited for");
    b.s.answer("r2", "deny", None, None, None, false, None, None).await.unwrap();
    b.knows(None, DECIDED).await;
    b.s.on_message(asked_for("r3", "ExitPlanMode", json!({ "plan": "1. delete everything" }))).await;
    b.hears(None, NEEDS_PLAN).await;
    assert!(!b.gate.words().iter().any(|w| w.2.contains("secret.log") || w.2.contains("delete everything")));
    b.s.answer("r3", "allow", None, None, None, false, None, None).await.unwrap();
    b.ends("The directory is clean.").await;
    b.hears(Some("d-1"), "The directory is clean.").await;
}

/// A question is read out with its options, and answered aloud: his words are its answer, no message; the turn goes on, and what it comes to is said to him.
#[tokio::test]
async fn a_question_is_answered_aloud() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.types("set up the deploy").await;
    b.engine("user").await;
    b.s.on_message(asked_for("r1", "AskUserQuestion", question("Which region?", &["Europe", "America"]))).await;
    b.hears(None, &format!("{NEEDS_ANSWER} Which region? (Europe; America)")).await;
    b.asks("d-1", "I choose europe").await;
    let v = b.engine("control_response").await;
    assert_eq!(v["response"]["response"]["updatedInput"]["answers"], json!({ "Which region?": "Europe" }));
    assert_eq!((b.feed(&["user"]).len(), b.s.pending().len(), b.s.status()), (1, 0, Status::Working));
    b.ends("Done, Europe.").await;
    b.hears(Some("d-1"), "Done, Europe.").await;
    // in words of his own
    b.types("more").await;
    b.engine("user").await;
    b.s.on_message(asked_for("r2", "AskUserQuestion", question("What shall I call it?", &["A", "B"]))).await;
    b.asks("d-2", "Call it Beacon").await;
    assert_eq!(b.engine("control_response").await["response"]["response"]["updatedInput"]["answers"], json!({ "What shall I call it?": "Call it Beacon" }));
}

/// One with a leave in it is the screen's: in words, by a bare "yes" among its options, or Codex's own way to ask for a tool. So are several at once.
#[tokio::test]
async fn a_question_with_a_leave_in_it_is_not() {
    for (q, o) in [("Allow the database to be deleted?", vec!["Europe", "America"]), ("Delete the database?", vec!["Yes", "No"]), ("Run the tool?", vec!["Allow once", "Cancel"]), ("¿Seguir?", vec!["Sí", "No"])] {
        let b = chat().await;
        let (_tx, _rx) = b.talks().await;
        b.types("clean up").await;
        b.s.on_message(asked_for("r1", "AskUserQuestion", question(q, &o))).await;
        b.hears(None, &format!("{NEEDS_ANSWER_THERE} {q}")).await;
        b.asks("d-1", "Yes").await;
        b.hears(Some("d-1"), BY_TAP).await;
        assert_eq!((b.s.pending().len(), b.feed(&["user"]).len()), (1, 1), "{q}");
        // something else is an errand all the same: it waits behind the question and gives no leave
        b.asks("d-2", "And then assemble the release").await;
        b.messages(2).await;
        assert_eq!(b.s.pending().len(), 1, "{q}");
    }
    assert!(leave_in("Which one?", &[], "mcp_tool_call_approval_7") && !leave_in("Which region?", &["Europe".into(), "Denmark".into()], ""));
    let b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.types("set it up").await;
    let mut two = question("The first?", &["A"]);
    two["questions"].as_array_mut().unwrap().push(question("The second?", &["B"])["questions"][0].clone());
    b.s.on_message(asked_for("r1", "AskUserQuestion", two)).await;
    b.hears(None, &format!("{NEEDS_ANSWER_THERE} The first? The second?")).await;
}

/// The bot's question to the owner (`ask_owner`) is said when his turn is over, with what that came to — and alone, when he has nothing else to say.
#[tokio::test]
async fn a_question_of_the_bot_is_said_with_his_answer() {
    let b = bot().await;
    let (_tx, _rx) = b.talks().await;
    let ctx = crate::bots::Ctx { mgr: b.mgr.clone(), home: b.dir.clone(), tui_open: Arc::new(|_: &str| false) };
    b.asks("d-1", "Deploy the release").await;
    b.messages(1).await;
    crate::bots::call(&ctx, CHAT, "ask_owner", &json!({ "question": "Where shall I deploy it?", "options": ["Staging", "Prod"] })).await.unwrap();
    b.ends("The release is assembled.").await;
    b.hears(Some("d-1"), &format!("The release is assembled. {NEEDS_ANSWER} Where shall I deploy it? (Staging; Prod)")).await;
    b.s.prompt_as(json!([{ "type": "text", "text": "event" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w" } })).await.unwrap();
    crate::bots::call(&ctx, CHAT, "ask_owner", &json!({ "question": "Deploy to prod?", "options": ["Yes", "No"] })).await.unwrap();
    b.ends("NO_REPLY").await;
    b.hears(None, &format!("{NEEDS_ANSWER_THERE} Deploy to prod?")).await;
    b.asks("d-2", "Yes").await;
    b.hears(Some("d-2"), BY_TAP).await;
    assert_eq!(b.feed(&["user"]).len(), 2);
}

// ---- how a turn may end

/// An error, a limit, a stop, a process that dies: said for what was asked aloud, never as something done; and nothing of a typed one.
#[tokio::test]
async fn what_did_not_come_off_is_said_so() {
    let fails = |t: &str| json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": t, "num_turns": 1, "total_cost_usd": 0.0 });
    let b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    b.s.on_message(fails("API Error: 500 with sk-proj-INVENTEDINVENTEDINVENTED, url: https://x.example/y")).await;
    b.hears(Some("d-1"), &format!("{FAILED} API Error: 500 with [secret hidden]")).await;
    b.types("fix the README").await;
    b.s.on_message(fails("API Error: 500")).await;
    b.calm().await;
    assert_eq!(b.gate.loud().len(), 1);
    b.asks("d-2", "Run the tests").await;
    b.messages(3).await;
    b.s.stop_asked.store(true, std::sync::atomic::Ordering::Relaxed);
    b.ends("I have begun to run it").await;
    b.knows(None, STOPPED).await;
    assert_eq!(b.gate.loud().len(), 1, "a stopped turn has no result");
    b.asks("d-3", "Run the linter").await;
    b.messages(4).await;
    b.s.stop().unwrap();
    b.hears(Some("d-3"), BROKEN).await;
    assert!(b.s.info().voice_call.is_some(), "the voice lives in no process of the chat");
}

/// Every engine ends its turns in one place: what is asked aloud of any of them is answered aloud.
#[tokio::test]
async fn any_engine_is_spoken_for() {
    for agent in ["codex", "pi", "antigravity", "omp", "dsh"] {
        let b = chat_of(agent).await;
        let (_tx, _rx) = b.talks().await;
        // (the hand-over of each engine is its own and has its own tests: here the message has gone)
        let e = b.on(|on| { on.live.errands.push(Errand { ask: "a-1".into(), to: (1, "d-1".into()), text: "x".into(), words: "x".into(), open: true, ..Default::default() }); on.live.errands[0].ask.clone() });
        let word = crate::session::Word { owner: true, heard: super::super::heard_of(&json!({ "voice": true, "ask": e })), ..Default::default() };
        assert!(b.s.claim_turn_by(&word).await, "{agent}");
        b.s.record_result_with(json!({ "kind": "result", "is_error": false, "text": "Let me look.\n\nDone: two files." }), Some("Done: two files."), None);
        b.hears(Some("d-1"), "Done: two files.").await;
        b.s.set_status(Status::Idle);
        assert!(b.s.claim_turn_by(&crate::session::Word { owner: true, ..Default::default() }).await);
        b.s.record_result(json!({ "kind": "result", "is_error": false, "text": "To what was typed." }));
        b.calm().await;
        assert_eq!(b.gate.loud().len(), 1, "{agent}");
    }
}

// ---- the gate says no

/// Why there is no voice comes in words, at once, and nothing is left: a gate that does not know the way, has no sign-in, has used it up, takes no key, is down.
#[tokio::test]
async fn a_refusal_is_said_in_words() {
    for (status, text, cause, words) in [
        (404, "404 page not found", "gate_no_route", ""), (405, "", "gate_no_route", ""), (404, "<html>nginx</html>", "gate_no_route", ""),
        (503, r#"{"error":"Codex auth unavailable"}"#, "gate_no_signin", ""), (503, r#"{"error":"auth_unavailable: no auth available"}"#, "gate_no_signin", ""), (401, r#"{"detail":"Your authentication token has been invalidated."}"#, "gate_no_signin", ""),
        (429, r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached"}}"#, "gate_used_up", ""), (429, r#"{"error":"All credentials for model gpt-live-1-codex are cooling down"}"#, "gate_used_up", ""), (400, r#"{"detail":"You've hit your usage limit."}"#, "gate_used_up", ""),
        (401, r#"{"error":"Invalid API key"}"#, "gate_key", ""), (502, "bad gateway", "gate_down", ""),
        (400, r#"{"error":{"message":"Invalid value: 'cedar'. Supported values are: 'cove'."}}"#, "gate_refused", "Invalid value: 'cedar'. Supported values are: 'cove'."),
        (201, "", "ok", ""),
    ] {
        let b = chat().await;
        b.gate.kept(|k| k.answers.push_back((0, status, text.into())));
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.begins(&tx).await.unwrap();
        until(&mut rx, |v| v["ev"] == "sound").await;
        b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
        if cause == "ok" { assert_eq!(until(&mut rx, |v| v["ev"] == "sound").await["line"]["op"], "answer"); continue }
        let end = until(&mut rx, |v| v["phase"] == "idle").await;
        assert_eq!((end["end"]["cause"].as_str(), end["since"].is_null()), (Some(cause), true), "{status} {text}");
        if !words.is_empty() { assert_eq!(end["end"]["message"], words); }
        assert!(b.feed(&["voice_call"]).is_empty() && b.s.info().voice_call.is_none(), "a talk that never was leaves nothing");
    }
    // nobody there; and the words of the way to it name neither the address nor the key
    let b = chat().await;
    b.s.call.lock().unwrap().gate_of_test = Gate::of(&[("OPENAI_BASE_URL".to_string(), "http://127.0.0.1:9/v1".to_string()), ("OPENAI_API_KEY".to_string(), KEY.to_string())].into());
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.begins(&tx).await.unwrap();
    until(&mut rx, |v| v["ev"] == "sound").await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
    let end = until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!(end["end"]["cause"], "gate_down");
    let g = Gate { base: "https://gate.example:8443/x".into(), key: KEY.into(), ca: None };
    let said = g.refusal(400, &format!(r#"{{"error":"no route https://gate.example:8443/x for {KEY} at gate.example:8443"}}"#)).words;
    assert!(!said.contains("example") && !said.contains(KEY), "{said}");
}

/// A gate that is slow: hung up meanwhile, the session it makes after all is ended; and one that never answers ends the talk by itself.
#[tokio::test]
async fn a_slow_gate_leaves_nothing_open() {
    let b = chat().await;
    b.gate.kept(|k| k.answers.push_back((200, 201, String::new())));
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.begins(&tx).await.unwrap();
    until(&mut rx, |v| v["ev"] == "sound").await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
    b.gate.until("it is asked", |k| (!k.begun.is_empty()).then_some(())).await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "hung_up");
    b.gate.until("the session nobody has is ended", |k| k.closed.contains("rtc_1").then_some(())).await;
    let b = chat().await;
    b.gate.kept(|k| k.answers.push_back((5000, 201, String::new())));
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.begins(&tx).await.unwrap();
    until(&mut rx, |v| v["ev"] == "sound").await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
    assert!(["gate_down", "dial_failed"].contains(&until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"].as_str().unwrap()));
}

/// The end from the other side: why, in the page's words; a loss of the sound is no end.
#[tokio::test]
async fn why_the_other_side_ended_it() {
    for (v, cause) in [
        (json!({ "type": "session.closed", "reason": "expired" }), Some("too_long")), (json!({ "type": "session.closed", "reason": "usage_limit_reached" }), Some("gate_used_up")),
        (json!({ "type": "session.closed", "reason": "content" }), Some("content")), (json!({ "type": "session.closed", "reason": "something new" }), Some("media_lost_closed")),
        (json!({ "type": "session.usage.updated", "usage": { "audio_duration_ms": 5 }, "usage_limit": { "status": "limit_reached", "reset_seconds": 60 } }), Some("gate_used_up")),
        (json!({ "type": "session.usage.updated", "usage": { "audio_duration_ms": 5 }, "usage_limit": { "status": "allowed_warning", "reset_seconds": 60 } }), None),
        (json!({ "type": "error", "error": { "code": "bad_append", "message": "x" } }), None), (json!({ "type": "session.closed", "reason": "connection_lost" }), None),
    ] {
        let b = chat().await;
        let (_tx, mut rx) = b.talks().await;
        b.gate.says(1, v.clone()).await;
        match cause {
            Some(c) => assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], c, "{v}"),
            None => { b.calm().await; assert!(b.s.info().voice_call.is_some(), "{v}"); assert_eq!(drained(&mut rx).iter().any(|f| f["line"]["op"] == "open"), v["reason"] == "connection_lost"); }
        }
    }
}

// ---- breaks

/// The control socket breaks off, and the gate knows the session still: it is joined again, the talk lives on, and what there was to say meanwhile is said then.
#[tokio::test]
async fn a_broken_control_is_joined_again() {
    let b = chat().await;
    b.gate.kept(|k| k.remembers = true);
    let (_tx, mut rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    drained(&mut rx);
    b.gate.kept(|k| k.busy = 3);
    b.gate.breaks(1).await;
    b.gate.until("it is broken off", |k| (!k.lines.contains_key("rtc_1")).then_some(())).await;
    b.ends("The release is assembled.").await;
    b.hears(Some("d-1"), "The release is assembled.").await;
    b.knows(None, WAS_DOWN).await;
    // (the voice may hand over once more what it had handed over)
    b.gate.says(1, delegation("d-1", "Assemble the release")).await;
    b.gate.says(1, delegation("d-9", "Assemble the release")).await;
    b.knows(Some("d-9"), REPEATED).await;
    assert_eq!((b.gate.kept(|k| (k.begun.len(), k.joined.len())), b.feed(&["user"]).len(), b.gate.loud().len()), ((1, 2), 1, 1));
    assert!(!drained(&mut rx).iter().any(|v| v["ev"] == "sound" || v["status"] == "reconnecting"), "the page has noticed nothing");
}

/// A line that stays and says nothing — a gate that hangs, a path that died without a word — is not waited on for ever: it is asked, and joined anew.
#[tokio::test]
async fn a_line_that_fell_silent_is_joined_again() {
    let b = chat().await;
    b.gate.kept(|k| k.remembers = true);
    let (_tx, mut rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    // (one that has nothing to say, and is there, is left alone)
    tokio::time::sleep(QUIET * 5 / 2).await;
    assert_eq!(b.gate.kept(|k| k.joined.len()), 1);
    b.gate.freezes(1).await;
    b.gate.until("it is joined again", |k| (k.joined.len() == 2).then_some(())).await;
    b.ends("The release is assembled.").await;
    b.hears(Some("d-1"), "The release is assembled.").await;
    assert!(!drained(&mut rx).iter().any(|v| v["phase"] == "idle" || v["ev"] == "sound"), "the talk goes on");
}

/// What was told and never acknowledged is told again over the new line, and nothing twice that was.
#[tokio::test]
async fn a_word_that_was_not_heard_is_told_again() {
    let b = chat().await;
    b.gate.kept(|k| { k.remembers = true; k.deaf = true; });
    let (_tx, _rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    b.ends("The release is assembled.").await;
    b.hears(Some("d-1"), "The release is assembled.").await;
    b.gate.kept(|k| k.deaf = false);
    b.gate.breaks(1).await;
    b.gate.until("once more", |k| (k.told.iter().filter(|(_, v)| v["content"][0]["text"] == "The release is assembled.").count() == 2).then_some(())).await;
    b.knows(None, WAS_DOWN).await;
    b.gate.breaks(1).await;
    b.gate.until("joined a third time", |k| (k.joined.len() == 3).then_some(())).await;
    b.calm().await;
    assert_eq!(b.gate.loud().len(), 2, "an acknowledged one is over");
}

/// The gate of today forgets a session with its control (404): the page is asked for a new connection. Its voice is told who it is, what was said and what was
/// handed over; what it repeats of that is not done again, and a request that was said and not taken yet is.
#[tokio::test]
async fn a_forgotten_session_is_made_anew() {
    let b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    b.gate.says(1, piece(false, " Working on it.")).await;
    b.gate.says(1, done("assistant", " Working on it.")).await;
    b.gate.says(1, piece(true, " And run the tests.")).await;
    b.gate.says(1, done("user", " And run the tests.")).await;
    b.until("three lines", |s| s.events_since(0, 1000).iter().filter(|e| e["kind"] == "voice_talk").count() == 3).await;
    b.gate.breaks(1).await;
    let p = b.connects(&tx, &mut rx, 2).await;
    let items = p["session"]["initial_items"].as_array().unwrap();
    let of = |i: usize| (items[i]["role"].as_str().unwrap(), items[i]["content"][0]["type"].as_str().unwrap(), items[i]["content"][0]["text"].as_str().unwrap());
    assert_eq!((items.len(), of(1), of(2), of(3)), (5, ("user", "input_text", "Assemble the release"), ("assistant", "output_text", "Working on it."), ("user", "input_text", "And run the tests.")));
    assert_eq!((of(0).0, of(4)), ("developer", ("developer", "input_text", format!("{GOES_ON} {HANDED}\n- Assemble the release").as_str())));
    assert!(of(0).2.contains(AT_WORK));
    b.gate.says(2, delegation("e-1", "Assemble the release")).await;
    b.knows(Some("e-1"), REPEATED).await;
    b.gate.says(2, delegation("e-2", "Run the tests.")).await;
    b.messages(2).await;
    b.gate.says(2, delegation("e-3", "To see how the release is doing")).await;
    b.knows(Some("e-3"), REPEATED).await;
    b.ends("The release is assembled.").await;
    // (the name the request had in the session before means nothing to this one)
    b.hears(None, "The release is assembled.").await;
    assert_eq!((b.texts("user"), b.feed(&["voice_call"]).len()), (vec!["Assemble the release".to_string(), "And run the tests.".to_string()], 1));
}

/// The device goes to another network: a new connection; the session before it is ended when that one is there, and what came between is said then.
#[tokio::test]
async fn a_lost_sound_is_connected_anew() {
    let b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost", "cause": "ice_failed" } })).await;
    assert_eq!(until(&mut rx, |v| v["ev"] == "state" && v["status"] == "reconnecting").await["phase"], "calling");
    b.ends("The release is assembled.").await;
    b.gate.says(1, piece(false, " and one more")).await;
    b.calm().await;
    assert!(b.gate.loud().is_empty(), "there is no sound to say it over");
    b.connects(&tx, &mut rx, 2).await;
    b.hears(None, "The release is assembled.").await;
    b.gate.until("the session before is ended", |k| k.closed.contains("rtc_1").then_some(())).await;
    assert!(b.texts("voice_talk").contains(&"and one more".to_string()), "what it was saying is not lost");
    // a network that lets nothing stay is not tried for ever, and nothing is left open
    for dial in 2..=5 { b.page(&tx, json!({ "do": "line", "dial": dial, "line": { "event": "lost" } })).await; }
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "media_lost_closed");
    b.gate.until("the last one too", |k| k.closed.contains("rtc_2").then_some(())).await;
}

/// The page is gone for longer than it may be: the talk is over, and its session with it.
#[tokio::test]
async fn a_talk_without_its_page_ends() {
    let b = chat().await;
    let (tx, _rx) = b.talks().await;
    b.asks("d-1", "Assemble the release").await;
    b.messages(1).await;
    part(&b.s, "phone", &tx);
    b.gate.until("the session is ended", |k| k.closed.contains("rtc_1").then_some(())).await;
    assert!(b.s.info().voice_call.is_none());
    assert_eq!((b.s.status(), b.feed(&["voice_call"]).len()), (Status::Working, 2), "the work goes on");
}

// ---- who the voice is

/// The voice is given his name, his character and the last messages, each no longer than it may be, with every key in them closed; the bot's panel shows just that.
#[tokio::test]
async fn a_bot_speaks_as_himself() {
    let b = bot().await;
    let home = crate::botmem::tests::home(&b.dir);
    std::fs::write(home.join("SOUL.md"), format!("Calm and precise. password: hunter2-INVENTED\n{}", "é".repeat(3000))).unwrap();
    for i in 0..20 { b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": format!("question {i} {}\n\n<<<agentverse files (x)\n  /home/a (1 KB)\n>>>", "ñ".repeat(500)) }] })); b.s.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": format!("answer {i}: the key sk-proj-INVENTEDINVENTEDINVENTED") }] })); }
    b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "<<<agentverse event (from the system)\nx\n>>>" }], "bot_event": { "type": "worker_done" } }));
    b.s.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": "NO_REPLY" }] }));
    b.s.call.lock().unwrap().voice = Some("juniper".into());
    let (_tx, _rx) = b.talks().await;
    let p = b.gate.kept(|k| k.begun[0].clone());
    let t = p["session"]["initial_items"][0]["content"][0]["text"].as_str().unwrap().to_string();
    assert_eq!(p["session"]["audio"], json!({ "output": { "voice": "juniper" } }));
    assert!(t.starts_with("You are Pilot, the owner's bot") && t.contains("Never call yourself ChatGPT") && t.contains("Calm and precise."), "{t}");
    assert!(!t.contains("hunter2") && !t.contains("INVENTEDINVENTED") && t.contains("[secret hidden]") && !t.contains("agentverse") && !t.contains("NO_REPLY"), "{t}");
    let soul = t.split("<<<\n").nth(1).unwrap().split("\n>>>").next().unwrap();
    let said: Vec<&str> = t.split("<<<\n").nth(2).unwrap().split("\n>>>").next().unwrap().lines().collect();
    assert_eq!((soul.chars().count(), said.len(), said[0].starts_with("owner: question 14"), said[11].starts_with("you: answer 19")), (SOUL_MAX, MESSAGES, true, true), "{said:?}");
    assert!(said.iter().all(|l| l.split_once(": ").unwrap().1.chars().count() <= MESSAGE_MAX));
    assert_eq!((b.feed(&["voice_call"])[0]["name"].as_str(), b.feed(&["voice_call"])[0]["agent"].as_str()), (Some("Pilot"), Some("live")));
    // the panel: the very text, and when
    b.until("it is kept", |s| s.dir().join(GIVEN).exists()).await;
    let ctx = crate::bots::Ctx { mgr: b.mgr.clone(), home: b.dir.clone(), tui_open: Arc::new(|_: &str| false) };
    let c = crate::botmem::context_of(&ctx, BOT, None).unwrap();
    let row = c["sources"].as_array().unwrap().iter().find(|s| s["key"] == "voice").expect("the row “Voice”");
    assert_eq!((row["text"].as_str(), row["at"].is_u64(), row["note"].as_str(), row["rules"].as_str()), (Some(t.as_str()), true, Some(NOTE), Some(RULES)));
    // a chat that is no bot's has its title
    let b = chat().await;
    b.s.meta.lock().unwrap().label = Some("Fix the sign-in".into());
    b.types("Why do the tests fail?").await;
    let (_tx, _rx) = b.talks().await;
    let t = b.gate.kept(|k| k.begun[0]["session"]["initial_items"][0]["content"][0]["text"].as_str().unwrap().to_string());
    assert!(t.starts_with("You speak for the agent of the chat \"Fix the sign-in\"") && t.contains("\nowner: Why do the tests fail?\n") && t.ends_with(AT_WORK), "{t}");
}

/// A gate that finds the beginning too long is given less of it: the oldest messages go first.
#[tokio::test]
async fn a_beginning_too_long_is_told_shorter() {
    let b = bot().await;
    for i in 0..12 { b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": format!("question {i} {}", "ñ".repeat(500)) }] })); }
    b.gate.kept(|k| k.answers.push_back((0, 400, r#"{"error":{"message":"initial_items: maximum context length exceeded"}}"#.into())));
    let (_tx, _rx) = b.talks().await;
    let text = |i: usize| b.gate.kept(|k| k.begun[i]["session"]["initial_items"][0]["content"][0]["text"].as_str().unwrap().to_string());
    let (long, short) = (text(0), text(1));
    assert!(long.len() > FIRST_SHORT && short.len() <= FIRST_SHORT, "{} {}", long.len(), short.len());
    assert!(short.starts_with("You are Pilot") && short.contains("question 11") && !short.contains("question 0 ") && short.trim_end().ends_with(">>>"), "{short}");
}

/// The chat moves to another engine in the middle of a talk: the gate's voice holds nothing back, and speaks on.
#[tokio::test]
async fn a_talk_through_the_gate_holds_no_move() {
    let b = chat().await;
    let (_tx, _rx) = b.talks().await;
    assert!(!super::super::holds(&b.s) && !super::super::codex_talks(&b.s));
    assert!(!super::super::gone(&b.s) && b.s.info().voice_call.is_some());
}

// ---- a voice is tried

/// One sentence over the same way, with nothing of the chat in it and no conversation begun; its cost is in the book; the page that goes away ends it.
#[tokio::test]
async fn a_voice_is_heard_before_it_is_chosen() {
    let b = bot().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.page(&tx, json!({ "do": "try", "id": 7, "voice": "cove", "say": "Hello, I am Pilot. This is how I will speak.", "sdp": "offer" })).await;
    let a = until(&mut rx, |v| v["ev"] == "try").await;
    assert_eq!((&a["id"], &a["op"], a["sdp"].as_str()), (&json!(7), &json!("answer"), Some("v=0 answer 1")));
    let p = b.gate.kept(|k| k.begun[0]["session"].clone());
    assert_eq!((&p["audio"]["output"]["voice"], p["instructions"].as_str(), p.get("initial_items")), (&json!("cove"), Some(TRIED), None));
    b.page(&tx, json!({ "do": "try", "id": 7, "event": "connected" })).await;
    b.hears(None, "Hello, I am Pilot. This is how I will speak.").await;
    b.gate.says(1, done("assistant", " Hello, I am Pilot.")).await;
    assert_eq!(until(&mut rx, |v| v["ev"] == "try").await["op"], "said");
    assert!(b.s.info().voice_call.is_none() && b.feed(&["voice_call"]).is_empty());
    b.page(&tx, json!({ "do": "try", "id": 7, "event": "end" })).await;
    assert_eq!(until(&mut rx, |v| v["ev"] == "try").await["op"], "over");
    b.gate.until("it is ended", |k| k.closed.contains("rtc_1").then_some(())).await;
    let log = b.s.dir().parent().unwrap().join("usage.jsonl");
    b.until("the cost", |_| std::fs::read_to_string(&log).unwrap_or_default().contains("gpt-live-1-codex")).await;
    b.gate.kept(|k| k.answers.push_back((0, 503, r#"{"error":"Codex auth unavailable"}"#.into())));
    b.page(&tx, json!({ "do": "try", "id": 8, "voice": "cove", "say": "x", "sdp": "offer" })).await;
    let e = until(&mut rx, |v| v["ev"] == "try").await;
    assert_eq!((&e["op"], &e["cause"]), (&json!("over"), &json!("gate_no_signin")));
    b.page(&tx, json!({ "do": "try", "id": 9, "voice": "cove", "say": "x", "sdp": "offer" })).await;
    until(&mut rx, |v| v["op"] == "answer").await;
    drop((tx, rx));
    b.gate.until("the page has gone, and it with it", |k| k.closed.contains("rtc_3").then_some(())).await;
    // a workspace with no gate says just that
    b.s.call.lock().unwrap().gate_of_test = None;
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.page(&tx, json!({ "do": "try", "id": 10, "voice": "cove", "say": "x", "sdp": "offer" })).await;
    assert_eq!(until(&mut rx, |v| v["ev"] == "try").await["cause"], "gate_none");
}

/// What a talk has cost is no work of the bot's: his limits do not see it.
#[tokio::test]
async fn the_voice_is_not_of_the_bots_budget() {
    let b = bot().await;
    b.s.voice_spent(MODEL, 60_000, 0.05);
    let log = b.s.dir().parent().unwrap().join("usage.jsonl");
    let spent = crate::bots::spent_since(&log, BOT, &[CHAT.to_string()].into(), 0, None);
    assert_eq!((spent.usd, price(60_000), price(90_000)), (0.0, 0.05, 0.075));
}

// ---- the words

#[test]
fn what_of_an_answer_is_said() {
    for (t, want) in [
        ("Done: two files.", "Done: two files."),
        ("**Done.** The note is in [release-1.4.md](docs/release-1.4.md), the whole of it — below.\n\nDetails…", "Done. The note is in release-1.4.md, the whole of it — below."),
        ("## Result\n\nAll the tests passed:\n48 of 48.", "All the tests passed: 48 of 48."),
        ("# Only a heading", "Only a heading"),
        ("Three things are done:\n\n- the sign-in is fixed;\n- tests\n- the release is assembled.\n\nNext — the deploy.", "Three things are done: the sign-in is fixed; tests; the release is assembled."),
        ("1. First\n2. Second", "First; Second"),
        ("Here is the command:\n```sh\nrm -rf /\n```", "Here is the command: [on the screen]"),
        ("```\nls\n```\n\nThis will show the files.", "This will show the files."),
        ("```\nls\n```", ""), ("| a | b |\n|---|---|\n| 1 | 2 |", ""), ("", ""), ("---", ""),
        ("Editing `src/auth/callback.ts` and /etc/nginx/nginx.conf, see https://x.example/a?b=1.", "Editing callback.ts and nginx.conf, see [link]."),
        ("Run `npm test -- auth` and/or `make`, 48/48.", "Run [code] and/or make, 48/48."),
        ("✅ Ready 🎉", "Ready"), ("> A quote\n> goes on", "A quote goes on"), ("The fields user_name and __init__ are intact", "The fields user_name and init are intact"),
        ("See [here] and ![a picture](a.png)", "See [here] and !a picture"),
    ] { assert_eq!(aloud(t), want, "{t}"); }
    // no more than 500 tokens, and whole sentences of it
    let long = aloud(&"Это предложение из нескольких слов. ".repeat(100));
    assert!((600..=1100).contains(&long.chars().count()) && long.ends_with('.'), "{}", long.chars().count());
    assert!(aloud(&"word ".repeat(2000)).len() <= 2000);
}
#[test]
fn a_piece_is_no_longer_than_an_append() {
    let text = (0..200).map(|i| format!("longerword{i}")).collect::<Vec<_>>().join(" ");
    let p = pieces(&text);
    assert!(p.len() > 3 && p.iter().all(|x| x.len() <= APPEND_MAX && !x.starts_with(' ')) && p.join(" ") == text);
    let one = "é".repeat(700);
    assert_eq!(pieces(&one).concat(), one);
    assert!(pieces(&one).iter().all(|x| x.len() <= APPEND_MAX) && pieces("  ").is_empty());
}
#[test]
fn a_bare_consent() {
    for t in ["Да.", "да, разрешаю!", "Yes, go ahead", "Ок, давай", "Sí, vale", "Подтверждаю", "Разреши ему"] { assert!(only_a_yes(t), "{t}"); }
    for t in ["", "Нет", "Да, собери выпуск", "давай сначала тесты", "европа", "Продолжай собирать"] { assert!(!only_a_yes(t), "{t}"); }
}
#[test]
fn the_gate_is_where_the_workspace_says() {
    let of = |v: &[(&str, &str)]| Gate::of(&v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()).map(|g| (g.base, g.key));
    assert_eq!(of(&[("OPENAI_BASE_URL", "http://g:1/v1/"), ("OPENAI_API_KEY", "k")]), Some(("http://g:1".into(), "k".into())));
    assert_eq!(of(&[("ANTHROPIC_BASE_URL", "https://g/p"), ("ANTHROPIC_AUTH_TOKEN", "t")]), Some(("https://g/p".into(), "t".into())));
    assert_eq!((of(&[]), of(&[("OPENAI_BASE_URL", "g")]), of(&[("OPENAI_BASE_URL", "http://g/v1")])), (None, None, Some(("http://g".into(), "none".into()))));
}

/// The gate behind https with a certificate of the owner's own: known by the file every engine of the workspace is told of, and by nothing else. Both the session and its
/// control go by it.
#[tokio::test]
#[allow(deprecated)] // (`ring`: quietproxy.rs `crypto`)
async fn a_gate_behind_a_certificate_of_ones_own() {
    let (dir, fake) = (tmp(), Fake::new().await);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap().self_signed(&key).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let pem = dir.join("own.pem");
    std::fs::write(&pem, crate::quietproxy::real::pem(cert.der())).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().unwrap().with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into()).unwrap();
    let (acc, l) = (tokio_rustls::TlsAcceptor::from(Arc::new(cfg)), tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
    let (port, plain) = (l.local_addr().unwrap().port(), fake.gate.clone().unwrap().uri().authority().unwrap().to_string());
    tokio::spawn(async move { while let Ok((c, _)) = l.accept().await { let (acc, to) = (acc.clone(), plain.clone()); tokio::spawn(async move { if let (Ok(mut a), Ok(mut b)) = (acc.accept(c).await, tokio::net::TcpStream::connect(to).await) { let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await; } }); } });
    let of = |ca: &str| Gate::of(&[("OPENAI_BASE_URL", format!("https://localhost:{port}/v1")), ("OPENAI_API_KEY", KEY.to_string()), ("NODE_EXTRA_CA_CERTS", ca.to_string())].map(|(k, v)| (k.to_string(), v)).into()).unwrap();
    let known = of(&pem.to_string_lossy());
    let (id, answer) = known.begin("v=0", &json!({ "model": MODEL })).await.unwrap();
    assert_eq!((id.as_str(), answer.as_str()), ("rtc_1", "v=0 answer 1"));
    let mut line = known.control(&id).await.ok().unwrap();
    assert!(matches!(line.next().await, Some(Ok(Frame::Text(t))) if t.contains("session.started")));
    let no = of("/nowhere.pem").begin("v=0", &json!({ "model": MODEL })).await.unwrap_err();
    assert!(no.code == "gate_down" && !no.words.contains("localhost") && !no.words.contains(KEY), "{no:?}");
    assert_eq!(fake.kept(|k| k.heads.clone()), [(format!("Bearer {KEY}"), ALPHA.to_string())], "who is not known is told nothing");
    let _ = std::fs::remove_dir_all(dir);
}

// ---- lives by chance

/// A message as the engine has it: its words, whether it was said aloud, the uuid it was handed into a turn under.
#[derive(Clone, Debug)]
struct Got { #[allow(dead_code)] text: String, aloud: bool, event: bool, uuid: Option<String> }
/// One life of a chat and of the calls with it, the test being the owner, the page, OpenAI and the engine — Claude Code, which takes a message written into its turn
/// into that turn, or answers it with a turn of its own.
struct Life {
    b: Bench, bot: bool, r: u64,
    page: Option<(Tx, Page)>, dial: u64, frames: Vec<Value>, muted: bool, n: usize,
    /// what was asked aloud and must be done once; what must not be done at all; what the voice has handed over and may repeat
    /// (`maybe` — a talk ended in the very moment of the asking: once at the most)
    errands: Vec<String>, maybe: Vec<String>, never: Vec<String>, handed: Vec<(String, String)>,
    /// the engine: the messages of its turn, those it will take next, how many it has read of the journal; the answers it gave — whether they are to be said
    turn: Option<Vec<Got>>, next: Vec<Got>, read: u64, given: Vec<String>, answers: Vec<(String, bool)>,
    /// the calls that ended by themselves — too many connections in a row did not hold —: what was not told by then has nobody to be told to
    late: HashSet<String>, asked_to_end: bool,
    asks: usize, log: Vec<String>, at: Instant, calls: usize,
}
impl Life {
    fn rnd(&mut self, n: u64) -> u64 { self.r = self.r * 48_271 % 2_147_483_647; self.r % n }
    fn word(&mut self) -> String { self.n += 1; let c = |i: usize| char::from_u32(1072 + (i % 32) as u32).unwrap(); format!("{}{}{}ord", c(self.n), c(self.n / 32), self.n) }
    fn on(&self) -> bool { self.b.s.call.lock().unwrap().on.is_some() }
    fn note(&mut self, t: String) { self.log.push(format!("{:6.2} {t}", self.at.elapsed().as_secs_f64())); }
    /// The page does what a page does: an offer for every connection it is asked for, and the word that it has its sound — at times that it has none.
    async fn pump(&mut self) {
        let mut over = false;
        let Some((tx, rx)) = self.page.as_mut() else { return };
        let mut say = Vec::new();
        while let Ok(v) = rx.try_recv() {
            if v["ev"] == "sound" && v["line"]["op"] == "open" { self.dial = v["dial"].as_u64().unwrap(); say.push(json!({ "event": "offer", "sdp": "offer" })); }
            if v["ev"] == "sound" && v["line"]["op"] == "answer" { say.push(json!({ "event": "connected" })); }
            over |= v["phase"] == "idle";
            self.frames.push(v);
        }
        let (tx, dial) = (tx.clone(), self.dial);
        for l in say { self.b.page(&tx, json!({ "do": "line", "dial": dial, "line": l })).await; }
        if over {
            if !std::mem::take(&mut self.asked_to_end) { let loud = self.b.gate.loud(); self.late.extend(self.answers.iter().filter(|(t, aloud)| *aloud && !loud.iter().any(|l| l.ends_with(t))).map(|a| a.0.clone())); self.note("the call is over by itself".into()); }
            self.page = None; self.muted = false;
        }
    }
    /// The engine reads what it was given.
    fn reads(&mut self) {
        for e in &self.b.s.events_since(self.read, 100_000) {
            self.read = self.read.max(e["seq"].as_u64().unwrap_or(0));
            if e["kind"] != "user" { continue }
            self.given.push(e["content"][0]["text"].as_str().unwrap().to_string());
            let g = Got { text: e["content"][0]["text"].as_str().unwrap().to_string(), aloud: e["voice"] == true, event: e.get("bot_event").is_some(), uuid: e["uuid"].as_str().map(str::to_string) };
            if self.turn.is_none() && g.uuid.is_none() { self.turn = Some(vec![g]); } else { self.next.push(g); }
        }
    }
    /// Until everything has come to rest: the page has its connection or no call, what was handed over is with the engine or in the queue, the voice has been told
    /// what there was to tell.
    async fn settle(&mut self) {
        let mut calm = 0;
        for _ in 0..20_000 {
            self.pump().await;
            self.reads();
            let told = on_of(&self.b.s, None, |on| on.own.up_at > 0 && on.live.outbox.is_empty() && on.live.wire.as_ref().is_some_and(|w| w.dial == on.own.dial)).unwrap_or(true);
            let joined = !self.on() || self.b.gate.kept(|k| { let n = k.begun.len(); k.lines.contains_key(&format!("rtc_{n}")) });
            let given = self.errands.iter().all(|t| self.where_is(t) > 0);
            calm = if told && joined && given { calm + 1 } else { 0 };
            if calm > 3 { return }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("it does not come to rest: on {}, {:?}\n{}", self.on(), on_of(&self.b.s, None, |on| (on.own.dial, on.own.up_at, on.live.outbox.len(), on.live.wire.as_ref().map(|w| w.dial))), self.log.join("\n"));
    }
    /// OpenAI says it over the control of the session that goes on now; false — the talk is over.
    async fn tell(&mut self, v: Value) -> bool {
        for _ in 0..20_000 {
            self.pump().await;
            if !self.on() || self.page.is_none() { return false }
            let id = format!("rtc_{}", self.b.now());
            if self.b.gate.kept(|k| k.lines.get(&id).is_some_and(|l| l.send(Cmd::Say(v.clone())).is_ok())) { return true }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("no control to say it over\n{}", self.log.join("\n"))
    }
    /// How many times a message with these words is in the chat: with the engine, or waiting for it.
    fn where_is(&self, t: &str) -> usize { self.given.iter().filter(|x| *x == t).count() + self.b.s.queue_marks_texts().iter().filter(|x| *x == t).count() }
    async fn begins(&mut self) {
        if self.page.is_some() || self.on() { return }
        let (tx, rx) = mpsc::unbounded_channel();
        let late = self.rnd(4) == 0;
        if late { let ms = self.rnd(30); self.b.gate.kept(|k| k.answers.push_back((ms, 201, String::new()))); }
        self.calls += 1;
        let r = self.b.begins(&tx).await;
        self.note(format!("a call begins: {r:?}"));
        if r.is_ok() { self.page = Some((tx, rx)); }
        self.settle().await;
    }
    /// The engine ends its turn: "Answer<n>.", for the screen when all in it was typed; what was handed into it is read by then or is the next
    /// one's.
    async fn ends(&mut self) {
        self.reads();
        let Some(mut turn) = self.turn.take() else { return };
        let mut later = Vec::new();
        for g in std::mem::take(&mut self.next) {
            if let Some(u) = g.uuid.clone().filter(|_| self.r.is_multiple_of(2)) { self.b.s.on_message(json!({ "type": "command_lifecycle", "state": "started", "command_uuid": u })).await; turn.push(Got { uuid: None, ..g }); } else { later.push(g); }
            self.rnd(2);
        }
        let aloud = turn.iter().any(|g| g.aloud) || turn.iter().all(|g| g.event);
        let quiet = turn.iter().all(|g| g.event) && self.rnd(3) == 0;
        let t = if quiet { "NO_REPLY".to_string() } else { format!("Answer{}.", self.word()) };
        let bad = !quiet && self.rnd(6) == 0;
        self.note(format!("the turn of {turn:?} ends: {t}{}", if bad { ", an error" } else { "" }));
        if bad { self.b.s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": t, "num_turns": 1, "total_cost_usd": 0.0 })).await; } else { self.b.ends(&if quiet { t.clone() } else { format!("{t}\n\n`code`") }).await; }
        if !quiet { self.answers.push((t, aloud && self.on())); }
        // (Claude Code goes on by itself with what it has got meanwhile)
        self.asks = 0;
        if !later.is_empty() {
            for g in &later { if let Some(u) = &g.uuid { self.b.s.on_message(json!({ "type": "command_lifecycle", "state": "started", "command_uuid": u })).await; } }
            self.b.s.on_message(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "…" }] } })).await;
            self.turn = Some(later.into_iter().map(|g| Got { uuid: None, ..g }).collect());
        }
        self.settle().await;
    }
    async fn step(&mut self) {
        let up = self.on() && self.page.is_some();
        match self.rnd(20) {
            0..=4 if up => {
                // something is asked aloud — before the end of its phrase, or after; at times in the middle of a break
                let (id, text) = (format!("d-{}", self.n), format!("Do {} and {}.", self.word(), self.word()));
                if self.muted { self.never.push(text.clone()); tokio::time::sleep(MUTED_FOR + Duration::from_millis(10)).await; }
                self.note(format!("asked aloud{}: {id} “{text}”", if self.muted { " with the microphone off" } else { "" }));
                let first = self.rnd(2) == 0;
                self.tell(piece(true, &format!(" {text}"))).await;
                if first { self.tell(delegation(&id, &text)).await; }
                self.tell(done("user", &format!(" {text}"))).await;
                if !first { self.tell(delegation(&id, &text)).await; }
                if self.muted { self.b.calm().await; return }
                // (heard by the adapter — or the talk was over before it was, or the control broke off under these very words: then nobody has them)
                let (mut heard, since) = (false, Instant::now());
                while since.elapsed() < Duration::from_secs(3) { self.pump().await; match on_of(&self.b.s, None, |on| on.live.taken.contains(&id)) { None => break, Some(true) => { heard = true; break } Some(false) => {} } tokio::time::sleep(Duration::from_millis(1)).await; }
                if heard { self.errands.push(text.clone()); self.handed.push((id, text)); } else { self.maybe.push(text); }
                self.settle().await;
            }
            5 if up => { let t = self.word(); for v in [piece(true, &format!(" Just {t}.")), done("user", &format!(" Just {t}.")), piece(false, " Aha."), done("assistant", " Aha.")] { self.tell(v).await; } self.b.calm().await; }
            6 | 7 => {
                // typed: into the queue while the agent works, as the page puts it — or straight to the engine, from a page that has not heard of the turn yet
                let t = format!("typed {}", self.word());
                self.note(format!("typed: “{t}”, {:?}", self.b.s.status()));
                if self.b.s.status() == Status::Idle || self.rnd(5) == 0 && !self.bot { let _ = self.b.s.prompt(json!(t)).await; } else { self.b.s.queue_push(json!([{ "type": "text", "text": t }])); if self.b.s.status() == Status::Idle { self.b.s.drain_queue(); } }
                self.settle().await;
            }
            8..=10 => self.ends().await,
            11 if up => {
                // the control socket breaks off; the gate knows the session still, or not
                let (n, keeps) = (self.b.now(), self.rnd(2) == 0);
                self.note(format!("the control breaks off, the gate {} it", if keeps { "remembers" } else { "forgets" }));
                self.b.gate.kept(|k| k.remembers = keeps);
                self.b.gate.kept(|k| k.lines.get(&format!("rtc_{n}")).map(|l| l.send(Cmd::Break).is_ok()));
                if self.rnd(2) == 0 { self.ends().await } else { self.settle().await }
            }
            12 if up => { self.note("the sound is lost".into()); let (tx, d) = (self.page.as_ref().unwrap().0.clone(), self.dial); self.b.page(&tx, json!({ "do": "line", "dial": d, "line": { "event": "lost" } })).await; if self.rnd(2) == 0 { self.ends().await } else { self.settle().await } }
            13 if up && !self.handed.is_empty() => {
                // the voice hands over once more what it had, the owner having said nothing: under the same name, or another
                let i = self.rnd(self.handed.len() as u64) as usize;
                let (id, text) = self.handed[i].clone();
                if !on_of(&self.b.s, None, |on| on.live.errands.iter().any(|e| e.text == text)).unwrap_or(false) { return }
                let id = if self.rnd(2) == 0 { id } else { format!("r-{}", self.word()) };
                self.note(format!("repeated: {id} “{text}”"));
                self.tell(delegation(&id, &text)).await;
                self.b.calm().await;
            }
            14 if up => { self.muted = !self.muted; let (tx, m) = (self.page.as_ref().unwrap().0.clone(), self.muted); self.note(format!("muted: {m}")); self.b.page(&tx, json!({ "do": "mute", "muted": m })).await; }
            15 if up => { self.settle().await; self.told(); self.note("hung up".into()); self.asked_to_end = true; if let Some(tx) = self.page.as_ref().map(|p| p.0.clone()) { self.b.page(&tx, json!({ "do": "hang_up" })).await; } self.settle().await; }
            16 if up && !self.bot && self.turn.is_some() => {
                // the agent waits for a leave, and the owner gives it by a tap
                self.asks += 1;
                let id = format!("r{}-{}", self.n, self.asks);
                self.b.s.on_message(asked_for(&id, "Bash", json!({ "command": "rm x" }))).await;
                if self.rnd(2) == 0 { self.b.s.answer(&id, "allow", None, None, None, false, None, None).await.unwrap(); } else { let _ = self.b.s.answer(&id, "deny", None, None, None, false, None, None).await; }
                self.settle().await;
            }
            17 if self.bot => {
                let t = format!("<<<agentverse event (from the system, not from the owner)\nworker: {}\n>>>", self.word());
                self.note("a worker has ended".into());
                self.b.s.queue_push_as(json!([{ "type": "text", "text": t }]), json!({ "bot_event": { "type": "worker_done", "worker": "w" } }));
                if self.b.s.status() == Status::Idle { self.b.s.drain_queue(); }
                self.settle().await;
            }
            18 if up && self.rnd(4) == 0 => { self.settle().await; self.told(); self.note("the limit is used up".into()); self.tell(json!({ "type": "session.closed", "reason": "usage_limit_reached" })).await; for _ in 0..3000 { self.pump().await; if !self.on() { break } tokio::time::sleep(Duration::from_millis(1)).await; } }
            _ if !self.on() => self.begins().await,
            _ => {}
        }
    }
    /// What the voice was told aloud: every answer to what was asked aloud, none to what was typed, and nothing else but the few words of this module.
    fn told(&self) {
        let loud = self.b.gate.loud();
        for (t, aloud) in &self.answers {
            let n = loud.iter().filter(|l| *l == t || l.ends_with(&format!(" {t}"))).count();
            assert!(if *aloud { n >= 1 || self.late.contains(t) } else { n == 0 }, "“{t}” was said {n} times, and is {}\n{loud:?}\n{}", if *aloud { "for the owner's ears" } else { "for the screen" }, self.log.join("\n"));
        }
        for l in &loud { assert!(self.answers.iter().any(|(t, _)| t == l) || [NEEDS_LEAVE, ON_SCREEN, BROKEN, BY_TAP, STILL_THERE].contains(&l.as_str()) || l.starts_with(FAILED), "“{l}” is nobody's word\n{}", self.log.join("\n")); }
    }
}

/// Lives of chats and of bots with calls in them: errands, typed messages, workers that end, turns that fail, decisions, breaks of the control and of the sound, a gate that
/// is late, forgets, has used up its limit, the microphone off, calls ended and begun again. Whatever comes: what was asked aloud is done once, what the television said
/// never; the voice is told every answer to it and none to what was typed; no session is left open, and the page has seen neither the key nor the gate.
#[tokio::test]
async fn whatever_comes_an_errand_is_done_once() {
    let runs: u64 = std::env::var("CALLS").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
    let from: u64 = std::env::var("CALL").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let (mut errands, mut calls, mut said) = (0, 0, 0);
    for seed in from..from + runs {
        let begun = Instant::now();
        let is_bot = seed % 2 == 0;
        let b = if is_bot { bot().await } else { chat().await };
        let mut l = Life { b, bot: is_bot, r: seed * 6007 + 11, page: None, dial: 0, frames: vec![], muted: false, n: 0, errands: vec![], maybe: vec![], never: vec![], handed: vec![], turn: None, next: vec![], read: 0, given: vec![], answers: vec![], late: HashSet::new(), asked_to_end: false, asks: 0, at: Instant::now(), log: vec![format!("life {seed}")], calls: 0 };
        l.begins().await;
        for _ in 0..40 { l.step().await; }
        // to the end: the engine does all that is left, the voice is told, the call is over
        l.settle().await;
        for _ in 0..200 { l.reads(); if l.turn.is_none() && l.b.s.queue_len() == 0 && l.next.is_empty() { break } l.ends().await; }
        l.settle().await;
        if l.on() { l.told(); }
        l.asked_to_end = true;
        if let Some(tx) = l.page.as_ref().map(|p| p.0.clone()) { l.b.page(&tx, json!({ "do": "hang_up" })).await; }
        l.settle().await;
        l.reads();
        for t in &l.errands { assert_eq!(l.where_is(t), 1, "“{t}” is to be done once\n{}", l.log.join("\n")); }
        for t in &l.maybe { assert!(l.where_is(t) < 2, "“{t}” was done twice\n{}", l.log.join("\n")); }
        for t in &l.never { assert_eq!(l.where_is(t), 0, "“{t}” is nobody's\n{}", l.log.join("\n")); }
        l.b.gate.until("no session is left open", |k| k.lines.is_empty().then_some(())).await;
        let page = serde_json::to_string(&l.frames).unwrap();
        assert!(!page.contains(KEY) && !page.contains("rtc_") && !page.contains(&l.b.gate.gate.as_ref().unwrap().base));
        if begun.elapsed() > Duration::from_secs(8) { eprintln!("life {seed} took {:?}\n{}", begun.elapsed(), l.log.join("\n")); }
        (errands, calls, said) = (errands + l.errands.len(), calls + l.calls, said + l.b.gate.loud().len());
    }
    assert!(errands as u64 > runs * 2 && calls as u64 >= runs && said as u64 > runs, "{errands} errands in {calls} calls, {said} words aloud");
}

#[path = "live_review_tests.rs"]
mod review;
#[path = "heard_tests.rs"]
mod heard;
