//! The relay of the branded MCP servers (variant B). For every running workspace that has a grant (mcpconn.rs), the service
//! opens a WebSocket to the workspace's agentd — `/api/internal/projects/<ws>/mcp/relay` of the core, a route only this
//! host's services can use, which goes on to agentd's `/v1/mcp/relay` (agentd mcpbridge.rs). Each frame carries a bridge
//! (one engine's MCP connection), the server's name in that workspace and one JSON-RPC message.
//!
//! Per bridge the service keeps one session at the remote server (streamable HTTP: POST with `Accept: application/json,
//! text/event-stream`; the answer is JSON or an event stream; `Mcp-Session-Id` and the negotiated `MCP-Protocol-Version`
//! on later requests; DELETE when the bridge goes). The bearer is the installation's pass, sent only to the URL the sign-in
//! was made for, never along a redirect. A 404 for a known session — the session is opened again with that bridge's own
//! `initialize` and the request retried once; a 401 — the pass is renewed once and the request retried. Going up,
//! `initialize` gets the installation's name as `clientInfo` and loses the client capabilities `sampling`, `elicitation`,
//! `roots`: requests from the server to the client are not relayed in this version (a server's `ping` is answered here,
//! anything else refused). A request has a time limit, a workspace a limit of requests in flight, a message a size limit:
//! a slow or dead remote server never holds a bridge for long. The content of the messages is passed on, not kept.
use crate::mcpconn::{self, Hidden, NoPass};
use crate::mcpid::{self, Guard};
use crate::App;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as TMsg;

/// One JSON-RPC message (as agentd's bridge limits it)
pub const MSG_MAX: usize = 4 * 1024 * 1024;
/// An event stream answering one request, all of it
const STREAM_MAX: usize = 16 * 1024 * 1024;
/// Messages of one workspace (requests and notifications alike) waiting for the remote servers at once
const IN_FLIGHT: usize = 16;
/// Bridges of one workspace at once (one per engine's MCP connection: a few in practice)
const BRIDGES_MAX: usize = 16;
/// A bridge's `hello` and its `initialize` (the one its session is opened again with, kept while the bridge lives)
const HELLO_MAX: usize = 64 * 1024;
/// `notifications/cancelled` of one bridge relayed per second at most. They go without a place among the messages in
/// flight — they are what frees the places held by requests that wait — so their own number is bounded: this rate, and
/// at most `CANCELS_AT_ONCE` of them of a workspace at once
const CANCELS_PER_SEC: u32 = 20;
const CANCELS_AT_ONCE: usize = 64;
/// Frames waiting to go down to one workspace's agentd; a bridge whose frame finds the queue full is closed
const DOWN_QUEUE: usize = 256;
/// A warning about one workspace's relay, at most this often
const WARN_EVERY: Duration = Duration::from_secs(60);
/// A pinned client is checked by the guard again after this (the name may resolve elsewhere by now)
const CLIENT_TTL: Duration = Duration::from_secs(300);
const PROTOCOL_FALLBACK: &str = "2025-06-18";

#[derive(Default)]
pub struct RelayState {
    subs: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    started: AtomicBool,
    /// Workspaces whose list was brought in line with the switch since they last started
    synced: Mutex<HashSet<String>>,
    clients: Mutex<HashMap<String, (reqwest::Client, Instant)>>,
    /// Tests only: a shorter time limit per request
    #[cfg(test)]
    pub limit: Mutex<Option<Duration>>,
}
fn request_limit(app: &App) -> Duration {
    #[cfg(test)]
    if let Some(d) = *app.mcp_id.relay.limit.lock().unwrap() { return d }
    let _ = app;
    Duration::from_secs(120)
}

/// Start the relay manager (once, at service start): every 10 s the wanted relays — running workspaces with grants, while
/// the switch is on — are started or stopped.
pub fn start(app: Arc<App>) {
    if app.mcp_id.relay.started.swap(true, Ordering::SeqCst) { return }
    tokio::spawn(async move {
        loop {
            let on = mcpconn::master_on(&app);
            let running = app.hub.running();
            let granted: HashSet<String> = mcpconn::grants(&app).into_iter().map(|g| g.workspace).collect();
            // a workspace that started: its list follows the switch (it may have changed while it was stopped)
            let fresh: Vec<String> = { let mut s = app.mcp_id.relay.synced.lock().unwrap(); s.retain(|w| running.contains(w)); granted.iter().filter(|w| running.contains(*w) && s.insert((*w).clone())).cloned().collect() };
            for w in fresh { let a = app.clone(); tokio::spawn(async move { mcpconn::sync_switch(&a, Some(&w)).await; }); }
            // every running workspace gets the installation's list once since it started — at service start too (mcpreg.rs)
            crate::mcpreg::watch(&app);
            let wanted: HashSet<String> = if on { running.intersection(&granted).cloned().collect() } else { HashSet::new() };
            {
                let mut subs = app.mcp_id.relay.subs.lock().unwrap();
                subs.retain(|w, h| { let keep = wanted.contains(w) && !h.is_finished(); if !keep { h.abort(); } keep });
                for w in wanted { if !subs.contains_key(&w) { let (a, n) = (app.clone(), w.clone()); subs.insert(w, tokio::spawn(async move { relay_loop(a, n).await })); } }
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
}

/// One workspace's relay: connect, serve, reconnect 3 → 30 s.
async fn relay_loop(app: Arc<App>, ws: String) {
    let mut wait = 3u64;
    loop {
        // the relay route is the core's internal one: without the key there is nothing to try
        if crate::channels::internal_key(&app, false).is_none() { tracing::warn!("MCP bridges: the key of the core's internal routes is not available — {ws} is without a bridge"); }
        else {
            match app.core_ws(&format!("/internal/projects/{ws}/mcp/relay"), Some(ws_config())).await {
                Ok(stream) => { wait = 3; tracing::info!("MCP bridges: connected to {ws}"); serve(app.clone(), ws.clone(), stream).await; tracing::info!("MCP bridges: {ws} disconnected — trying again in {wait} s"); }
                Err(e) => { let _ = crate::channels::internal_key(&app, true); tracing::warn!("MCP bridges: {ws}: {} — trying again in {wait} s", short_err(&format!("{e:#}"))); }
            }
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(30);
    }
}
fn ws_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig { tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(MSG_MAX + 4096)).max_frame_size(Some(MSG_MAX + 4096)) }
fn short_err(s: &str) -> String { s.chars().take(160).collect() }

/// The remote session of a bridge
#[derive(Clone)]
struct Remote { sid: Option<String>, version: String }
struct Bridge { server: String, init: Mutex<Option<Value>>, session: tokio::sync::Mutex<Option<Remote>>, url: Mutex<Option<String>>,
    /// closed: what is still on its way to it is dropped
    closed: AtomicBool,
    /// the second the bridge's cancellations are counted in, and how many went in it (`CANCELS_PER_SEC`)
    cancels: Mutex<Option<(Instant, u32)>> }
impl Bridge {
    /// Whether one more `notifications/cancelled` of this bridge may go at `now`
    fn may_cancel(&self, now: Instant) -> bool {
        let mut c = self.cancels.lock().unwrap();
        match *c {
            Some((t, n)) if now.saturating_duration_since(t) < Duration::from_secs(1) => { if n >= CANCELS_PER_SEC { return false } *c = Some((t, n + 1)); true }
            _ => { *c = Some((now, 1)); true }
        }
    }
}

/// The bridges of one relay connection, at most `BRIDGES_MAX` (their number is the workspace's word).
#[derive(Default)]
struct Bridges(Mutex<HashMap<u64, Arc<Bridge>>>);
impl Bridges {
    /// Bridge `id`, made if there is room for one more; None — the workspace has as many as it may
    fn of(&self, id: u64, server: &str) -> Option<Arc<Bridge>> {
        let mut m = self.0.lock().unwrap();
        if let Some(b) = m.get(&id) { return Some(b.clone()) }
        if m.len() >= BRIDGES_MAX { return None }
        let b = Arc::new(Bridge { server: server.to_string(), init: Mutex::new(None), session: Default::default(), url: Mutex::new(None), closed: AtomicBool::new(false), cancels: Mutex::new(None) });
        m.insert(id, b.clone());
        Some(b)
    }
    fn remove(&self, id: u64) -> Option<Arc<Bridge>> { let b = self.0.lock().unwrap().remove(&id); if let Some(b) = &b { b.closed.store(true, Ordering::Relaxed); } b }
    /// `b` goes if it is still bridge `id` (an old bridge's overflow does not close a new one of the same number)
    fn remove_this(&self, id: u64, b: &Arc<Bridge>) {
        b.closed.store(true, Ordering::Relaxed);
        let mut m = self.0.lock().unwrap();
        if m.get(&id).map(|x| Arc::ptr_eq(x, b)).unwrap_or(false) { m.remove(&id); }
    }
    fn drain(&self) -> Vec<Arc<Bridge>> { self.0.lock().unwrap().drain().map(|(_, b)| b).collect() }
}

/// The way down to one relay connection's agentd: a bounded queue. A workspace that asks and does not read its answers
/// fills it; the bridge whose frame finds it full is closed instead of the service keeping its frames.
#[derive(Clone)]
struct Down { tx: mpsc::Sender<String>, bridges: Arc<Bridges> }
impl Down {
    /// A message down to bridge `id`; true — the queue was full and this closed the bridge (its remote session is to end)
    fn send(&self, id: u64, b: &Arc<Bridge>, m: Value) -> bool {
        if b.closed.load(Ordering::Relaxed) { return false }
        match self.tx.try_send(json!({ "bridge": id, "msg": m }).to_string()) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => false,
            Err(mpsc::error::TrySendError::Full(_)) => { self.bridges.remove_this(id, b); true }
        }
    }
}
/// The same, and the remote session of a bridge closed this way is ended
fn deliver(app: &Arc<App>, down: &Down, id: u64, b: &Arc<Bridge>, m: Value) {
    if down.send(id, b, m) {
        tracing::warn!("MCP bridges: the agent does not take the answers — bridge {id} ({}) is closed", b.server);
        let (a, b) = (app.clone(), b.clone());
        tokio::spawn(async move { close_session(&a, &b).await; });
    }
}

/// A `hello` no larger than `HELLO_MAX` — counted as it is written out, not built whole
fn hello_fits(hello: &Value) -> bool {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0 += b.len(); if self.0 > HELLO_MAX { Err(std::io::Error::other("too large")) } else { Ok(b.len()) } }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    serde_json::to_writer(&mut Count(0), hello).is_ok()
}

/// A JSON-RPC refusal of request `id` in the words of `f`
fn refusal(id: &Value, f: &Fault, server: &str) -> Value { json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": f.words(server) } }) }

/// Why a message could not be relayed; each becomes words a model can act on.
#[derive(Debug)]
enum Fault {
    NotSignedIn, Unavailable, NoGrant, Off, Busy, TooManyBridges, Timeout(u64), Http(u16, String), Unreachable(String), Reset,
    /// an `initialize` larger than `HELLO_MAX`: not relayed, and its bridge not kept
    InitTooLarge,
    /// the server refused this pass (hidden from `{:?}`): renewed once, unless someone renewed it since
    Unauthorized(Hidden),
    /// the server forgot this session (its id, hidden too): opened again once, unless someone did that since
    SessionGone(Hidden),
}
impl Fault {
    fn words(&self, name: &str) -> String {
        match self {
            Fault::NotSignedIn | Fault::Unauthorized(_) => format!("AgentVerse OS is not signed in to {name}. Ask the owner to sign in: Settings → MCP."),
            Fault::Unavailable => format!("AgentVerse OS cannot use its sign-in to {name} right now. Try again in a minute."),
            Fault::NoGrant => format!("This workspace may not use {name} through AgentVerse OS. Ask the owner to add {name} again in Settings → MCP."),
            Fault::Off => "Connecting to services as AgentVerse OS is turned off. Ask the owner to turn it on in Settings → MCP.".into(),
            Fault::Busy => format!("Too many requests to {name} are in flight from this workspace. Try again in a moment."),
            Fault::TooManyBridges => format!("Too many MCP connections of this workspace go through AgentVerse OS at once ({BRIDGES_MAX}). Close one (restart an MCP server or a session) and connect to {name} again."),
            Fault::Timeout(s) => format!("{name} did not answer within {s} s."),
            Fault::Http(code, why) => format!("{name} answered HTTP {code}{}.", if why.is_empty() { String::new() } else { format!(": {why}") }),
            Fault::Unreachable(why) => format!("{name} is unreachable right now ({why})."),
            Fault::Reset | Fault::SessionGone(_) => format!("The connection to {name} was reset. Restart the MCP server {name} (or the session) to connect again."),
            Fault::InitTooLarge => format!("The initialize message for {name} is larger than {} KiB, so AgentVerse OS does not relay it.", HELLO_MAX / 1024),
        }
    }
}
impl From<NoPass> for Fault { fn from(n: NoPass) -> Self { match n { NoPass::NotSignedIn => Fault::NotSignedIn, NoPass::Unavailable(_) => Fault::Unavailable } } }

fn request_id(m: &Value) -> Option<Value> { if m.get("method").is_some() { m.get("id").filter(|i| !i.is_null()).cloned() } else { None } }

/// `initialize` as it goes up: the installation's name, and no client capabilities this relay cannot carry back
fn rewrite_init(app: &App, mut m: Value) -> Value {
    if let Some(p) = m.get_mut("params").and_then(|p| p.as_object_mut()) {
        p.insert("clientInfo".into(), json!({ "name": mcpid::brand_of(app), "version": crate::VERSION }));
        if let Some(c) = p.get_mut("capabilities").and_then(|c| c.as_object_mut()) { for k in ["sampling", "elicitation", "roots"] { c.remove(k); } }
    }
    m
}

/// Serve one relay connection until it closes.
pub(crate) async fn serve<S>(app: Arc<App>, ws: String, stream: tokio_tungstenite::WebSocketStream<S>)
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static {
    let (mut sink, mut source) = stream.split();
    let (tx, mut rx) = mpsc::channel::<String>(DOWN_QUEUE);
    let writer = tokio::spawn(async move { while let Some(t) = rx.recv().await { if sink.send(TMsg::Text(t.into())).await.is_err() { break } } });
    let bridges: Arc<Bridges> = Default::default();
    let down = Down { tx, bridges: bridges.clone() };
    let flight = Arc::new(tokio::sync::Semaphore::new(IN_FLIGHT));
    let cancels = Arc::new(tokio::sync::Semaphore::new(CANCELS_AT_ONCE));
    let mut warned: Option<Instant> = None;
    let mut warn = |what: &str| { if warned.map(|t| t.elapsed() >= WARN_EVERY).unwrap_or(true) { warned = Some(Instant::now()); tracing::warn!("MCP bridges: {ws}: {what}"); } };
    while let Some(m) = source.next().await {
        let text = match m { Ok(TMsg::Text(t)) => t, Ok(TMsg::Close(_)) | Err(_) => break, _ => continue };
        let Ok(f) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(id) = f.get("bridge").and_then(|b| b.as_u64()) else { continue };
        let server = f.get("server").and_then(|s| s.as_str()).unwrap_or("").to_string();
        if f.get("close").and_then(|c| c.as_bool()) == Some(true) {
            if let Some(b) = bridges.remove(id) { let a = app.clone(); tokio::spawn(async move { close_session(&a, &b).await; }); }
            continue;
        }
        if let Some(hello) = f.get("hello") {
            // kept for as long as the bridge lives: a big one is refused, and the bridge is not made for it
            if !hello_fits(hello) { warn(&format!("the hello of bridge {id} is over {} KiB — not accepted", HELLO_MAX / 1024)); continue }
            match bridges.of(id, &server) {
                Some(b) => { if hello.is_object() { *b.init.lock().unwrap() = Some(hello.clone()); } }
                None => warn(&format!("more than {BRIDGES_MAX} bridges — the new one is not accepted")),
            }
            continue;
        }
        let Some(msg) = f.get("msg").filter(|m| m.is_object()).cloned() else { continue };
        let rid = request_id(&msg);
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        // an `initialize` is kept while its bridge lives, as a `hello` is: a big one is refused, and its bridge not kept
        if method == "initialize" && !hello_fits(&msg) {
            warn(&format!("the initialize of bridge {id} is over {} KiB — not accepted", HELLO_MAX / 1024));
            if let Some(rid) = &rid { let _ = down.tx.try_send(json!({ "bridge": id, "msg": refusal(rid, &Fault::InitTooLarge, &server) }).to_string()); }
            if let Some(b) = bridges.remove(id) { let a = app.clone(); tokio::spawn(async move { close_session(&a, &b).await; }); }
            continue;
        }
        let cancel = rid.is_none() && method == "notifications/cancelled";
        let Some(b) = bridges.of(id, &server) else {
            warn(&format!("more than {BRIDGES_MAX} bridges — the new one is not accepted"));
            if let Some(rid) = &rid { let _ = down.tx.try_send(json!({ "bridge": id, "msg": refusal(rid, &Fault::TooManyBridges, &server) }).to_string()); }
            continue;
        };
        // a place among the messages in flight: a notification takes one as a request does, and without one a request is
        // refused in words while a notification is dropped. A cancellation is what frees a place held by a request that
        // waits, so it does not wait for one: it has places of its own, at most CANCELS_PER_SEC a second per bridge
        let permit = if cancel {
            let p = if b.may_cancel(Instant::now()) { cancels.clone().try_acquire_owned().ok() } else { None };
            match p { Some(p) => p, None => { warn(&format!("cancellations of bridge {id}: more than {CANCELS_PER_SEC} a second or {CANCELS_AT_ONCE} at once — the extra ones are not passed on")); continue } }
        } else {
            match flight.clone().try_acquire_owned() {
                Ok(p) => p,
                Err(_) => { if let Some(rid) = &rid { deliver(&app, &down, id, &b, refusal(rid, &Fault::Busy, &b.server)); } continue }
            }
        };
        let (app, ws, down) = (app.clone(), ws.clone(), down.clone());
        tokio::spawn(async move { handle(app, ws, id, b, msg, down, permit).await; });
    }
    writer.abort();
    for b in bridges.drain() { b.closed.store(true, Ordering::Relaxed); let a = app.clone(); tokio::spawn(async move { close_session(&a, &b).await; }); }
}

/// One message of a bridge (holding its place among the messages in flight): checked against the switch and the grants,
/// relayed, answered.
async fn handle(app: Arc<App>, ws: String, bridge: u64, b: Arc<Bridge>, msg: Value, down: Down, _place: tokio::sync::OwnedSemaphorePermit) {
    let rid = request_id(&msg);
    let fail = |f: Fault| { if let Some(id) = &rid { deliver(&app, &down, bridge, &b, refusal(id, &f, &b.server)); } };
    if !mcpconn::master_on(&app) { return fail(Fault::Off) }
    // the grant, read for every message: the owner's removal takes effect at once
    let Some(url) = mcpconn::grant_for(&app, &ws, &b.server) else { return fail(Fault::NoGrant) };
    *b.url.lock().unwrap() = Some(url.clone());
    let limit = request_limit(&app);
    match tokio::time::timeout(limit, forward(&app, &url, &b, msg)).await {
        Ok(Ok(msgs)) => { for m in msgs { deliver(&app, &down, bridge, &b, m) } }
        Ok(Err(Fault::InitTooLarge)) => { fail(Fault::InitTooLarge); down.bridges.remove_this(bridge, &b); close_session(&app, &b).await; }
        Ok(Err(f)) => fail(f),
        Err(_) => fail(Fault::Timeout(limit.as_secs())),
    }
}

/// A pinned client for the connection's URL, checked by the guard again every few minutes.
async fn client_for(app: &App, url: &str) -> Result<reqwest::Client, Fault> {
    if let Some((c, at)) = app.mcp_id.relay.clients.lock().unwrap().get(url) { if at.elapsed() < CLIENT_TTL { return Ok(c.clone()) } }
    let (u, addrs) = mcpid::target(url, Guard::of(app)).await.map_err(|e| Fault::Unreachable(e.1.into()))?;
    let c = mcpid::pinned_client(&u, &addrs, request_limit(app)).map_err(|e| Fault::Unreachable(e.1.into()))?;
    app.mcp_id.relay.clients.lock().unwrap().insert(url.to_string(), (c.clone(), Instant::now()));
    Ok(c)
}

struct Posted { sid: Option<String>, msgs: Vec<Value> }

/// One message to the remote server with the pass; the messages that come back (none for a notification).
async fn post(app: &App, url: &str, remote: Option<&Remote>, msg: &Value) -> Result<Posted, Fault> {
    let pass = mcpconn::access(app, url).await?;
    let client = client_for(app, url).await?;
    let mut req = client.post(url).bearer_auth(&pass).header("Accept", "application/json, text/event-stream").header("Content-Type", "application/json").body(msg.to_string());
    if let Some(r) = remote {
        if let Some(sid) = &r.sid { req = req.header("Mcp-Session-Id", sid); }
        req = req.header("MCP-Protocol-Version", &r.version);
    }
    let resp = req.send().await.map_err(|e| if e.is_timeout() { Fault::Timeout(request_limit(app).as_secs()) } else { app.mcp_id.relay.clients.lock().unwrap().remove(url); Fault::Unreachable("no connection".into()) })?;
    let status = resp.status().as_u16();
    let sid = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).filter(|s| !s.is_empty() && s.len() <= 256 && s.chars().all(|c| c.is_ascii_graphic())).map(str::to_string);
    if status == 401 { return Err(Fault::Unauthorized(Hidden(pass))) }
    if status == 404 { if let Some(sid) = remote.and_then(|r| r.sid.as_ref()) { return Err(Fault::SessionGone(Hidden(sid.clone()))) } }
    if (300..400).contains(&status) { return Err(Fault::Http(status, "a redirect is not followed with the pass".into())) }
    let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !(200..300).contains(&status) {
        let body = read_limited(resp, 64 * 1024).await.unwrap_or_default();
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let why = v.pointer("/error/message").or_else(|| v.get("error_description")).or_else(|| v.get("error")).and_then(|x| x.as_str()).map(mcpid::short).unwrap_or_default();
        return Err(Fault::Http(status, why));
    }
    if status == 202 || status == 204 { return Ok(Posted { sid, msgs: vec![] }) }
    let mut msgs = Vec::new();
    if ctype.starts_with("text/event-stream") {
        // the events, one JSON-RPC message each, until the stream ends (it ends after the answer)
        let mut stream = resp.bytes_stream();
        let (mut buf, mut total, mut data) = (Vec::<u8>::new(), 0usize, String::new());
        while let Some(chunk) = stream.next().await {
            let c = chunk.map_err(|_| Fault::Unreachable("the answer broke off".into()))?;
            total += c.len(); if total > STREAM_MAX { return Err(Fault::Http(status, "the answer is too large".into())) }
            buf.extend_from_slice(&c);
            while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=nl).collect();
                let line = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
                if line.is_empty() { if !data.is_empty() { if let Ok(v) = serde_json::from_str::<Value>(&data) { msgs.push(v); } data.clear(); } continue }
                if let Some(d) = line.strip_prefix("data:") { if data.len() + d.len() > MSG_MAX { return Err(Fault::Http(status, "a message is too large".into())) } if !data.is_empty() { data.push('\n'); } data.push_str(d.strip_prefix(' ').unwrap_or(d)); }
            }
        }
        if !data.is_empty() { if let Ok(v) = serde_json::from_str::<Value>(&data) { msgs.push(v); } }
    } else {
        let body = read_limited(resp, MSG_MAX).await.map_err(|_| Fault::Http(status, "the answer is too large".into()))?;
        match serde_json::from_slice::<Value>(&body) { Ok(Value::Array(a)) => msgs.extend(a), Ok(v) if v.is_object() => msgs.push(v), _ => {} }
    }
    Ok(Posted { sid, msgs })
}
async fn read_limited(resp: reqwest::Response, max: usize) -> Result<Vec<u8>, ()> {
    let mut s = resp.bytes_stream(); let mut out = Vec::new();
    while let Some(c) = s.next().await { let c = c.map_err(|_| ())?; out.extend_from_slice(&c); if out.len() > max { return Err(()) } }
    Ok(out)
}

/// The messages for the bridge: server requests are not relayed — a `ping` is answered here, anything else refused (the
/// capabilities that would invite them were removed from `initialize`).
async fn keep_for_bridge(app: &App, url: &str, remote: &Remote, msgs: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for m in msgs {
        match request_id(&m) {
            Some(id) => {
                let answer = if m.get("method").and_then(|x| x.as_str()) == Some("ping") { json!({ "jsonrpc": "2.0", "id": id, "result": {} }) } else { json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "AgentVerse OS does not pass requests from the server to the client in this version" } }) };
                let _ = post(app, url, Some(remote), &answer).await;
            }
            None => out.push(m),
        }
    }
    out
}

/// Open the remote session with a bridge's `initialize`: (the session, the answers). `announce` — send
/// `notifications/initialized` too (when the engine is not the one doing it: a session opened again after a 404 or a restart).
async fn open(app: &App, url: &str, init: &Value, announce: bool) -> Result<(Remote, Vec<Value>), Fault> {
    let p = post(app, url, None, init).await?;
    let answer = p.msgs.iter().find(|m| m.get("id") == init.get("id"));
    if let Some(e) = answer.and_then(|a| a.get("error")) { return Err(Fault::Http(200, e.get("message").and_then(|m| m.as_str()).map(mcpid::short).unwrap_or_default())) }
    let version = answer.and_then(|a| a.pointer("/result/protocolVersion")).and_then(|v| v.as_str()).or_else(|| init.pointer("/params/protocolVersion").and_then(|v| v.as_str())).unwrap_or(PROTOCOL_FALLBACK).to_string();
    let remote = Remote { sid: p.sid, version };
    if announce { let _ = post(app, url, Some(&remote), &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await?; }
    Ok((remote, p.msgs))
}

/// One message of a bridge to the remote server and back, with the retries the protocol allows: a 401 — the pass renewed
/// once; a 404 for a known session — the session opened again (with this bridge's `initialize`) once.
async fn forward(app: &App, url: &str, b: &Bridge, msg: Value) -> Result<Vec<Value>, Fault> {
    let is_init = msg.get("method").and_then(|m| m.as_str()) == Some("initialize");
    // kept while the bridge lives: no larger than a `hello` (`serve` refuses a bigger one before it comes here)
    let msg = if is_init { let m = rewrite_init(app, msg); if !hello_fits(&m) { return Err(Fault::InitTooLarge) } *b.init.lock().unwrap() = Some(m.clone()); m } else { msg };
    let (mut renewed, mut reopened) = (false, false);
    loop {
        let result = if is_init {
            match open(app, url, &msg, false).await { Ok((remote, msgs)) => { *b.session.lock().await = Some(remote.clone()); Ok((remote, msgs)) } Err(e) => Err(e) }
        } else {
            let remote = {
                let mut s = b.session.lock().await;
                if s.is_none() {
                    // a bridge that initialized before this relay (the service restarted): its session is opened again
                    let init = b.init.lock().unwrap().clone().map(|i| rewrite_init(app, i)).ok_or(Fault::Reset)?;
                    *s = Some(open(app, url, &init, true).await?.0);
                }
                s.clone().unwrap()
            };
            post(app, url, Some(&remote), &msg).await.map(|p| (remote, p.msgs))
        };
        match result {
            Ok((remote, msgs)) => return Ok(keep_for_bridge(app, url, &remote, msgs).await),
            Err(Fault::Unauthorized(seen)) if !renewed => { renewed = true; mcpconn::renew(app, url, &seen.0).await?; }
            Err(Fault::SessionGone(gone)) if !reopened && !is_init => {
                reopened = true;
                // only the session this request used: another request of the bridge may have opened a new one already
                let mut s = b.session.lock().await;
                if s.as_ref().and_then(|r| r.sid.as_deref()) == Some(gone.0.as_str()) { *s = None; }
            }
            Err(e) => return Err(e),
        }
    }
}

/// The bridge went: its remote session ends (DELETE), quietly.
async fn close_session(app: &App, b: &Bridge) {
    let (Some(remote), Some(url)) = (b.session.lock().await.take(), b.url.lock().unwrap().clone()) else { return };
    let Some(sid) = remote.sid else { return };
    let (Ok(pass), Ok(c)) = (mcpconn::access(app, &url).await, client_for(app, &url).await) else { return };
    let _ = tokio::time::timeout(Duration::from_secs(10), c.delete(&url).bearer_auth(pass).header("Mcp-Session-Id", sid).header("MCP-Protocol-Version", remote.version).send()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcpfake;

    /// The relay against the fake core (standing in for agentd on the relay socket) and the fake remote server: the
    /// handshake under our name, one session per bridge, JSON and event-stream answers, the session lost and opened again,
    /// the pass renewed on a 401, the grant and the switch, the time limit, the DELETE when a bridge goes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn bridges_reach_the_remote_server_under_our_name() {
        let w = mcpfake::world().await;
        let url = w.mcp_url();
        w.sign_in().await;
        let _ = mcpconn::save_workspace(axum::extract::State(w.app.clone()), axum::extract::Path("orbit-api".into()), axum::Json(serde_json::from_value(json!({ "servers": [{ "name": "atlassian", "transport": "http", "url": url, "brand": true }] })).unwrap())).await.unwrap();
        let mut a = w.agentd("orbit-api").await;
        // initialize: our name goes up, the capabilities we cannot carry back do not
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": { "roots": { "listChanged": true }, "sampling": {}, "elicitation": {}, "experimental": { "x": 1 } }, "clientInfo": { "name": "claude-code", "version": "2.1.332" } } })).await;
        let r = a.recv().await;
        assert_eq!((r["bridge"].as_u64(), r["msg"]["result"]["serverInfo"]["name"].as_str()), (Some(1), Some("fake-atlassian")));
        let init = w.up.last_initialize();
        assert_eq!(init["params"]["clientInfo"], json!({ "name": "AgentVerse OS", "version": crate::VERSION }));
        assert_eq!(init["params"]["capabilities"], json!({ "experimental": { "x": 1 } }));
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
        // a JSON answer, with the session and the protocol version on the request
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await;
        let r = a.recv().await;
        assert_eq!(r["msg"]["result"]["tools"][0]["name"], json!("addCommentToJiraIssue"));
        let h = w.up.last_headers();
        assert_eq!((h.get("mcp-session-id").map(String::as_str), h.get("mcp-protocol-version").map(String::as_str), h.get("authorization").map(String::as_str)), (Some("sess-1"), Some("2025-06-18"), Some("Bearer acc-1")));
        // an event stream: a notification, a server ping (answered here, not passed on), then the answer
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "addCommentToJiraIssue", "arguments": { "issueIdOrKey": "ORB-7" } } })).await;
        let (n, r) = (a.recv().await, a.recv().await);
        assert_eq!(n["msg"]["method"], json!("notifications/progress")); assert_eq!(r["msg"]["result"]["content"][0]["text"], json!("comment left on ORB-7"));
        assert!(w.up.pinged(), "the server's ping was answered by the relay");
        // a second bridge: its own session
        a.send(2, "atlassian", json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "codex" } } })).await;
        let _ = a.recv().await;
        a.send(2, "atlassian", json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" })).await;
        let _ = a.recv().await;
        assert_eq!(w.up.last_headers().get("mcp-session-id").map(String::as_str), Some("sess-2"));
        // the remote server forgot the session: opened again with the bridge's own initialize, the request retried once
        w.up.forget_sessions();
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).await;
        assert!(a.recv().await["msg"]["result"].is_object());
        assert_eq!(w.up.last_headers().get("mcp-session-id").map(String::as_str), Some("sess-3"));
        // forgotten again, two requests of the bridge at once: both get 404 for the same session, one session is opened
        // (the second request does not throw away the session the first one just opened)
        w.up.forget_sessions();
        let opened = w.up.sessions_opened();
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 30, "method": "tools/list" })).await;
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 31, "method": "tools/list" })).await;
        let (x, y) = (a.recv().await, a.recv().await);
        assert!(x["msg"]["result"].is_object() && y["msg"]["result"].is_object(), "{x} {y}");
        assert_eq!(w.up.sessions_opened(), opened + 1, "one new session for both");
        // the pass expired at the server: renewed once, retried
        w.up.revoke_access("acc-1");
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" })).await;
        assert!(a.recv().await["msg"]["result"].is_object());
        assert_eq!(w.up.last_headers().get("authorization").map(String::as_str), Some("Bearer acc-2"));
        // a server that does not answer: the time limit answers for it
        *w.app.mcp_id.relay.limit.lock().unwrap() = Some(Duration::from_millis(800));
        w.up.stall(true);
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "slow" } })).await;
        let r = a.recv().await;
        assert!(r["msg"]["error"]["message"].as_str().unwrap().contains("did not answer within"), "{r}");
        w.up.stall(false); *w.app.mcp_id.relay.limit.lock().unwrap() = None;
        // a server name the workspace has no grant for; another workspace
        a.send(3, "linear", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await;
        assert!(a.recv().await["msg"]["error"]["message"].as_str().unwrap().contains("may not use linear"));
        // the switch off: refused in words
        let mut s = crate::api::settings_value(&w.app); s[mcpconn::SETTING] = json!(false); w.app.store.put_kv("settings", &s).unwrap();
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" })).await;
        assert!(a.recv().await["msg"]["error"]["message"].as_str().unwrap().contains("turned off"));
        s[mcpconn::SETTING] = json!(true); w.app.store.put_kv("settings", &s).unwrap();
        // signed out: the model is told what to ask for
        mcpconn::sign_out(&w.app, &url).await.unwrap();
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list" })).await;
        assert!(a.recv().await["msg"]["error"]["message"].as_str().unwrap().contains("is not signed in to atlassian"));
        // a bridge that goes: its session ends at the server
        w.sign_in().await;
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" })).await;
        let _ = a.recv().await;
        let sid = w.up.last_headers().get("mcp-session-id").cloned();
        a.close(1).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(w.up.deleted(), sid.into_iter().collect::<Vec<_>>());
        // nothing of the pass ever went down to the workspace
        assert!(!a.seen().contains("acc-"), "no pass in a frame to agentd");
    }

    /// The number of bridges is the workspace's word: at most `BRIDGES_MAX`, a bridge that went makes room.
    #[test]
    fn a_workspace_has_a_limited_number_of_bridges() {
        let bridges = Bridges::default();
        for i in 0..BRIDGES_MAX as u64 { assert!(bridges.of(i, "atlassian").is_some(), "{i}"); }
        assert!(bridges.of(BRIDGES_MAX as u64, "atlassian").is_none(), "one more is not made");
        assert!(bridges.of(3, "atlassian").is_some(), "one that is there is found");
        let gone = bridges.remove(3).unwrap();
        assert!(gone.closed.load(Ordering::Relaxed));
        assert!(bridges.of(BRIDGES_MAX as u64, "atlassian").is_some(), "room after one went");
        assert!(Fault::TooManyBridges.words("atlassian").contains("Too many MCP connections"));
        // a hello is kept while its bridge lives: no larger than 64 KiB
        assert!(hello_fits(&json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "clientInfo": { "name": "claude-code" } } })));
        assert!(hello_fits(&json!({ "x": "a".repeat(HELLO_MAX - 16) })));
        assert!(!hello_fits(&json!({ "x": "a".repeat(HELLO_MAX) })));
        assert!(!hello_fits(&json!({ "params": { "list": vec!["a".repeat(1024); 70] } })));
    }

    /// A workspace that asks and does not read its answers: the queue down to it is bounded, and the bridge whose answer
    /// finds it full is closed — its later answers are dropped, a new bridge of the same number is not touched.
    #[test]
    fn a_full_queue_down_closes_the_bridge() {
        let (tx, mut rx) = mpsc::channel::<String>(2);
        let bridges: Arc<Bridges> = Default::default();
        let down = Down { tx, bridges: bridges.clone() };
        let (one, two) = (bridges.of(1, "atlassian").unwrap(), bridges.of(2, "linear").unwrap());
        assert!(!down.send(1, &one, json!({ "n": 1 })) && !down.send(1, &one, json!({ "n": 2 })));
        assert!(down.send(1, &one, json!({ "n": 3 })), "the queue is full: this closes the bridge");
        assert!(one.closed.load(Ordering::Relaxed) && bridges.0.lock().unwrap().get(&1).is_none());
        assert!(!two.closed.load(Ordering::Relaxed), "the other bridge is not closed for it");
        let _ = rx.try_recv();
        assert!(!down.send(1, &one, json!({ "n": 4 })), "a closed bridge sends nothing more");
        assert_eq!(rx.try_recv().unwrap(), json!({ "bridge": 1, "msg": { "n": 2 } }).to_string());
        assert!(rx.try_recv().is_err());
        // the same number again is a new bridge; the old one's overflow does not close it
        let again = bridges.of(1, "atlassian").unwrap();
        bridges.remove_this(1, &one);
        assert!(bridges.0.lock().unwrap().get(&1).is_some() && !again.closed.load(Ordering::Relaxed));
        assert_eq!(DOWN_QUEUE, 256);
    }

    /// Notifications take a place among the messages in flight as requests do: with every place held by a request that
    /// waits, a notification does not go up (a request is refused in words), and goes again once places are free. But
    /// `notifications/cancelled` is what frees those places: it goes up without one — at most 20 a second per bridge.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn notifications_wait_for_a_place_but_cancellations_do_not() {
        let w = mcpfake::world().await;
        let url = w.mcp_url();
        w.sign_in().await;
        let _ = mcpconn::save_workspace(axum::extract::State(w.app.clone()), axum::extract::Path("orbit-api".into()), axum::Json(serde_json::from_value(json!({ "servers": [{ "name": "atlassian", "transport": "http", "url": url, "brand": true }] })).unwrap())).await.unwrap();
        let mut a = w.agentd("orbit-api").await;
        async fn until(what: &str, f: impl Fn() -> bool) { for _ in 0..250 { if f() { return } tokio::time::sleep(Duration::from_millis(20)).await; } panic!("{what}"); }
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "claude-code" } } })).await;
        let _ = a.recv().await;
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
        until("the first notification went up", || w.up.notes() == 1).await;
        *w.app.mcp_id.relay.limit.lock().unwrap() = Some(Duration::from_secs(2));
        w.up.stall(true);
        for i in 0..IN_FLIGHT { a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 100 + i, "method": "tools/call", "params": { "name": "slow" } })).await; }
        until("every place is held", || w.up.calls() == IN_FLIGHT).await;
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "method": "notifications/roots/list_changed" })).await;
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" })).await;
        let r = a.recv().await;
        assert!(r["msg"]["error"]["message"].as_str().unwrap_or("").contains("Too many requests"), "{r}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(w.up.notes(), 1, "the notification did not go up");
        // a cancellation goes up all the same
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 100 } })).await;
        until("the cancellation went up without a place", || w.up.notes() == 2).await;
        // the waiting requests reach their time limit; the places are free again
        for _ in 0..IN_FLIGHT { assert!(a.recv().await["msg"]["error"]["message"].as_str().unwrap_or("").contains("did not answer within")); }
        w.up.stall(false);
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "method": "notifications/roots/list_changed" })).await;
        until("a notification goes once there is a place", || w.up.notes() == 3).await;
        // a burst of cancellations: at most CANCELS_PER_SEC of them in a second
        tokio::time::sleep(Duration::from_millis(1100)).await;
        for i in 0..CANCELS_PER_SEC + 10 { a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 200 + i } })).await; }
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(w.up.notes(), 3 + CANCELS_PER_SEC as usize);
    }

    /// An `initialize` is kept while its bridge lives, like a `hello`: one larger than 64 KiB is refused in words, never
    /// goes up, and its bridge is not kept (the next message of the bridge finds no session to open again).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_big_initialize_is_refused_and_its_bridge_not_kept() {
        let w = mcpfake::world().await;
        let url = w.mcp_url();
        w.sign_in().await;
        let _ = mcpconn::save_workspace(axum::extract::State(w.app.clone()), axum::extract::Path("orbit-api".into()), axum::Json(serde_json::from_value(json!({ "servers": [{ "name": "atlassian", "transport": "http", "url": url, "brand": true }] })).unwrap())).await.unwrap();
        let mut a = w.agentd("orbit-api").await;
        let pad = "a".repeat(HELLO_MAX);
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": { "experimental": { "pad": pad } }, "clientInfo": { "name": "claude-code" } } })).await;
        let r = a.recv().await;
        assert!(r["msg"]["error"]["message"].as_str().unwrap_or("").contains("larger than 64 KiB"), "{r}");
        a.send(1, "atlassian", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await;
        let r = a.recv().await;
        assert!(r["msg"]["error"]["message"].as_str().unwrap_or("").contains("was reset"), "{r}");
        assert_eq!((w.up.sessions_opened(), w.up.last_initialize()), (0, Value::Null), "nothing of it went up");
        // one that fits is relayed as before
        a.send(2, "atlassian", json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "claude-code" } } })).await;
        assert!(a.recv().await["msg"]["result"].is_object());
    }

    /// The relay manager: only running workspaces with grants, only while the switch is on; the relay route needs the key.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_relay_route_wants_the_key() {
        let w = mcpfake::world().await;
        // without the key the fake core refuses, as the real one does (404)
        let url = format!("{}/api/internal/projects/orbit-api/mcp/relay", w.app.cloudd.replacen("http", "ws", 1));
        assert!(tokio_tungstenite::connect_async(&url).await.is_err());
        assert_eq!(rewrite_init(&w.app, json!({ "method": "initialize", "params": { "capabilities": { "roots": {} } } }))["params"]["clientInfo"]["name"], json!("AgentVerse OS"));
        // a store or server out of reach: words to try again; a pass or a session id never shows in a printed fault
        assert!(Fault::from(NoPass::Unavailable("core: 503".into())).words("atlassian").contains("Try again in a minute"));
        let printed = format!("{:?} {:?}", Fault::Unauthorized(Hidden("acc-secret-9".into())), Fault::SessionGone(Hidden("sess-secret-9".into())));
        assert!(!printed.contains("secret") && printed.contains("<hidden>"), "{printed}");
    }

    /// The relay's socket is a way to the core like any other: judged, and showing the install key.
    #[tokio::test]
    async fn the_relay_goes_to_the_core_by_the_judged_way() {
        let (app, log, dir) = crate::ids::tests::app_over_keyed(crate::ids::tests::any_core()).await;
        let good = tokio::spawn(relay_loop(app.clone(), "orbit-api".into()));
        let bad = tokio::spawn(relay_loop(app.clone(), "../../projects/victim".into()));
        for _ in 0..250 { if !log.seen().is_empty() { break } tokio::time::sleep(Duration::from_millis(20)).await; }
        tokio::time::sleep(Duration::from_millis(100)).await;
        good.abort(); bad.abort();
        assert_eq!(log.paths(), ["GET /api/internal/projects/orbit-api/mcp/relay"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        let _ = std::fs::remove_dir_all(dir);
    }
}
