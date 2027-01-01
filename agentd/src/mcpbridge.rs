//! The bridge of a branded MCP server (variant B): every engine gets the server as a local stdio program, `cloudos-agentd
//! --mcp-bridge <name> --mcp-socket <path>`. The program only carries lines: the engine's JSON-RPC messages to the daemon over
//! a unix socket (0600, like the bots' channel) and back. The daemon passes them to the relay — a WebSocket the Agents service
//! opens to `/v1/mcp/relay` through the core — and the service talks to the remote server with the installation's sign-in. No
//! token ever enters the workspace, and agentd needs no HTTP client for this: the only way out is the socket the service opened
//! from the host.
//!
//! Frames on the relay, one JSON object each:
//! - daemon → service: `{bridge, server, msg}` — one JSON-RPC message of a bridge; `{bridge, server, hello: <initialize>|null}`
//!   for every live bridge when the relay (re)connects, so the service can open its remote session again;
//!   `{bridge, close: true}` when a bridge goes away;
//! - service → daemon: `{bridge, msg}` — one JSON-RPC message for that bridge.
//!
//! When nothing can answer (no relay, a dead relay, no answer in time), the daemon answers a request itself with an error a
//! model can act on — in English, like everything a model reads.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub const BRIDGE_FLAG: &str = "--mcp-bridge";
pub const SOCKET_FLAG: &str = "--mcp-socket";
/// One JSON-RPC message, either way (a tool result with a large document fits; anything bigger is refused)
pub const MSG_MAX: usize = 4 * 1024 * 1024;
/// A request that no answer reached: the service's own limit is 120 s, this is the daemon's last word
pub const DEADLINE: Duration = Duration::from_secs(150);
/// Lines waiting for a slow bridge before it is dropped
const QUEUE: usize = 256;

static SOCKET: OnceLock<PathBuf> = OnceLock::new();
/// The bridges' socket: `<agentd data>/mcp-bridge.sock` (set at start), `~/.cloudos/agentd/mcp-bridge.sock` otherwise
pub fn socket_path() -> PathBuf { SOCKET.get().cloned().unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into())).join(".cloudos/agentd/mcp-bridge.sock")) }

fn rpc_error(id: &Value, message: &str) -> Value { json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": message } }) }
/// A request (it has a method and an id) — the only kind of message that waits for an answer
fn request_id(m: &Value) -> Option<Value> { if m.get("method").is_some() { m.get("id").filter(|i| !i.is_null()).cloned() } else { None } }

// ---------- bounded lines ----------

/// One line read by `LineReader`: the text, or — for a line over the cap — what it still told while streaming by.
enum Line { Text(String), TooLong(Glance) }

/// Lines with a cap on what one may take in memory: a longer line is not kept but read through to its end, with its
/// top-level `id` and `method` noted on the way (`Glance`), so a request can still be answered. Cancel-safe — a call
/// dropped in a `select!` loses nothing: the only await is `fill_buf`, and the partial line lives in the reader.
struct LineReader<R> { r: BufReader<R>, buf: Vec<u8>, over: Option<Glance>, max: usize }
impl<R: AsyncRead + Unpin> LineReader<R> {
    fn new(r: R, max: usize) -> Self { Self { r: BufReader::new(r), buf: Vec::new(), over: None, max } }
    async fn next(&mut self) -> std::io::Result<Option<Line>> {
        loop {
            let chunk = self.r.fill_buf().await?;
            if chunk.is_empty() {
                if self.over.is_none() && self.buf.is_empty() { return Ok(None) }
                return Ok(Some(self.take()));
            }
            let nl = chunk.iter().position(|&b| b == b'\n');
            let part = &chunk[..nl.unwrap_or(chunk.len())];
            if let Some(g) = self.over.as_mut() { g.feed(part) }
            else if self.buf.len() + part.len() > self.max {
                let mut g = Glance::default(); g.feed(&self.buf); g.feed(part);
                self.buf = Vec::new(); self.over = Some(g);
            } else { self.buf.extend_from_slice(part) }
            let n = nl.map(|i| i + 1).unwrap_or(chunk.len());
            self.r.consume(n);
            if nl.is_some() { return Ok(Some(self.take())) }
        }
    }
    fn take(&mut self) -> Line {
        match self.over.take() {
            Some(g) => Line::TooLong(g),
            None => { let mut b = std::mem::take(&mut self.buf); if b.last() == Some(&b'\r') { b.pop(); } Line::Text(String::from_utf8_lossy(&b).into_owned()) }
        }
    }
}

/// The top-level `id` and `method` of a JSON object read byte by byte, without keeping it: string state, nesting depth,
/// the last key at the top; scalars of the top level are kept only up to 256 bytes.
#[derive(Default)]
struct Glance { depth: u32, in_str: bool, esc: bool, s: Option<Vec<u8>>, key: Option<Vec<u8>>, val_of: Option<Vec<u8>>, raw: Option<Vec<u8>>, id: Option<Value>, method: bool }
impl Glance {
    const SHORT: usize = 256;
    fn feed(&mut self, bytes: &[u8]) { for &c in bytes { self.byte(c) } }
    fn byte(&mut self, c: u8) {
        let top = self.depth == 1;
        if self.in_str {
            if let Some(s) = self.s.as_mut() { if s.len() < Self::SHORT { s.push(c) } else { self.s = None } }
            if self.esc { self.esc = false; return }
            if c == b'\\' { self.esc = true; return }
            if c != b'"' { return }
            self.in_str = false;
            if !top { return }
            // a string of the top level ended: a key, or the value of the key before it (the closing quote is kept)
            let s = self.s.take();
            match self.val_of.take() {
                Some(k) => { self.raw = None; self.value(&k, s.map(|mut s| { s.insert(0, b'"'); s })) }
                None => self.key = s.map(|mut s| { s.pop(); s }),
            }
            return;
        }
        match c {
            b'"' => { self.in_str = true; if top { self.s = Some(Vec::new()) } }
            b'{' | b'[' => { if top { if let Some(k) = self.val_of.take() { self.raw = None; self.value(&k, None) } } self.depth += 1 }
            b'}' | b']' => { if top { self.end_scalar() } self.depth = self.depth.saturating_sub(1) }
            b':' if top => { self.val_of = self.key.take(); self.raw = Some(Vec::new()) }
            b',' if top => self.end_scalar(),
            c if top && !c.is_ascii_whitespace() => { if let Some(r) = self.raw.as_mut() { if r.len() < Self::SHORT { r.push(c) } } }
            _ => {}
        }
    }
    fn end_scalar(&mut self) { if let Some(k) = self.val_of.take() { let raw = self.raw.take(); self.value(&k, raw) } }
    fn value(&mut self, key: &[u8], raw: Option<Vec<u8>>) {
        match key {
            b"method" => self.method = true,
            b"id" => self.id = raw.and_then(|r| serde_json::from_slice::<Value>(&r).ok()).filter(|v| v.is_number() || v.is_string()),
            _ => {}
        }
    }
    /// A request's id: it has a method and an id (what `request_id` says of a whole message)
    fn request(&self) -> Option<&Value> { self.id.as_ref().filter(|_| self.method) }
}

// ---------- the bridge process ----------

/// `cloudos-agentd --mcp-bridge <name> [--mcp-socket <path>]`: started by an engine; stdout is the protocol, so nothing else
/// is written there.
pub async fn bridge_main(name: String, socket: Option<PathBuf>) -> anyhow::Result<()> {
    bridge_serve(tokio::io::stdin(), tokio::io::stdout(), &name, &socket.unwrap_or_else(socket_path)).await
}

/// The id of the `initialize` a bridge replays to a restarted daemon (its answer is the bridge's, not the engine's)
const REINIT_ID: &str = "agentverse-bridge-reinit";

/// Carry lines between the engine (`input`/`output`) and the daemon's socket. Without a daemon a request is answered with
/// an error at once, so the engine is not left waiting. When the daemon goes (agentd restarts, e.g. on an update), the
/// requests in flight are answered with an error, and the next message of the engine connects again: the engine's own
/// `initialize` is replayed first (its answer dropped), so the engine keeps its MCP connection.
pub async fn bridge_serve<R, W>(input: R, output: W, name: &str, socket: &Path) -> anyhow::Result<()>
where R: AsyncRead + Unpin + Send + 'static, W: AsyncWrite + Unpin + Send + 'static {
    let out = Arc::new(tokio::sync::Mutex::new(output));
    let pending: Arc<Mutex<HashMap<String, Value>>> = Default::default();
    let mut lines = LineReader::new(input, MSG_MAX);
    let (lost_tx, mut lost_rx) = mpsc::unbounded_channel::<()>();
    let mut init: Option<Value> = None;
    let down_words = format!("AgentVerse OS cannot reach {name} right now: the workspace adapter (agentd) is not running. Try again in a minute; if it persists, ask the owner to check Settings → MCP.");
    let gone_words = format!("The workspace adapter (agentd) restarted while {name} was answering. Try again.");
    let big_words = format!("The message is too large for AgentVerse OS to pass on to {name} (over {} MB). Send less at once — fewer or smaller arguments.", MSG_MAX / (1024 * 1024));
    // at start, so the daemon knows the bridge before its first message; later, again on the next message after a loss
    let mut conn = open_conn(socket, name, None, &out, &pending, &lost_tx).await;
    loop {
        let line = tokio::select! {
            l = lines.next() => match l? {
                Some(Line::Text(l)) => l,
                Some(Line::TooLong(g)) => {
                    // not passed on; a request gets its answer at once, anything else can only be noted
                    match g.request() { Some(id) => say(&out, &rpc_error(id, &big_words)).await, None => eprintln!("mcp-bridge {name}: a message over {MSG_MAX} bytes was not passed on") }
                    continue;
                }
                None => break,
            },
            Some(()) = lost_rx.recv() => {
                // the daemon went: nothing in flight will be answered by it
                if let Some((_, r)) = conn.take() { r.abort(); }
                let left: Vec<Value> = pending.lock().unwrap().drain().map(|(_, id)| id).collect();
                for id in left { say(&out, &rpc_error(&id, &gone_words)).await; }
                continue;
            }
        };
        if line.trim().is_empty() { continue }
        let msg = serde_json::from_str::<Value>(&line).ok();
        let rid = msg.as_ref().and_then(request_id);
        if conn.is_none() {
            // a reconnection: the session at the daemon's end is opened again with the engine's own handshake
            let replay = init.as_ref().filter(|_| msg.as_ref().and_then(|m| m.get("method")).and_then(|m| m.as_str()) != Some("initialize"));
            conn = open_conn(socket, name, replay, &out, &pending, &lost_tx).await;
        }
        if let Some(m) = &msg { if m.get("method").and_then(|x| x.as_str()) == Some("initialize") { init = Some(m.clone()); } }
        let sent = match conn.as_mut() { Some((w, _)) => { if let Some(id) = &rid { pending.lock().unwrap().insert(id.to_string(), id.clone()); } w.write_all(line.as_bytes()).await.is_ok() && w.write_all(b"\n").await.is_ok() } None => false };
        if !sent {
            if let Some(id) = &rid { pending.lock().unwrap().remove(&id.to_string()); say(&out, &rpc_error(id, &down_words)).await; }
            if let Some((_, r)) = conn.take() { r.abort(); }
        }
    }
    // the engine went: the daemon sees the end, answers whatever it still has, and lets the bridge go
    if let Some((mut w, reader)) = conn.take() { let _ = w.shutdown().await; let _ = tokio::time::timeout(Duration::from_secs(5), reader).await; }
    Ok(())
}

async fn say<W: AsyncWrite + Unpin>(out: &tokio::sync::Mutex<W>, v: &Value) { let mut o = out.lock().await; let _ = o.write_all(format!("{v}\n").as_bytes()).await; let _ = o.flush().await; }

type Conn = (tokio::net::unix::OwnedWriteHalf, tokio::task::JoinHandle<()>);
/// Connect a bridge to the daemon: the hello, the replayed handshake if any, and a reader that carries the daemon's lines
/// to the engine (the replayed handshake's answer excepted) and says when the daemon goes.
async fn open_conn<W: AsyncWrite + Unpin + Send + 'static>(socket: &Path, name: &str, replay: Option<&Value>, out: &Arc<tokio::sync::Mutex<W>>, pending: &Arc<Mutex<HashMap<String, Value>>>, lost: &mpsc::UnboundedSender<()>) -> Option<Conn> {
    let stream = tokio::net::UnixStream::connect(socket).await.ok()?;
    let (r, mut w) = stream.into_split();
    w.write_all(format!("{}\n", json!({ "server": name })).as_bytes()).await.ok()?;
    if let Some(i) = replay {
        let mut again = i.clone(); again["id"] = json!(REINIT_ID);
        w.write_all(format!("{again}\n{}\n", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).as_bytes()).await.ok()?;
    }
    let (out2, pending2, lost2) = (out.clone(), pending.clone(), lost.clone());
    let reader = tokio::spawn(async move {
        let mut from = LineReader::new(r, MSG_MAX + 4096);
        while let Ok(Some(l)) = from.next().await {
            let Line::Text(l) = l else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            if v.get("method").is_none() {
                if v.get("id") == Some(&json!(REINIT_ID)) { continue }
                if let Some(id) = v.get("id") { pending2.lock().unwrap().remove(&id.to_string()); }
            }
            say(&out2, &v).await;
        }
        let _ = lost2.send(());
    });
    Some((w, reader))
}

// ---------- the daemon ----------

struct Bridge { server: String, tx: mpsc::Sender<String>, init: Option<Value>, pending: HashMap<String, Value> }

#[derive(Default)]
struct Inner { relay: Option<(u64, mpsc::UnboundedSender<String>)>, bridges: HashMap<u64, Bridge> }

/// The daemon's side: the live bridges and the relay, if the service is attached.
#[derive(Default)]
pub struct Hub { inner: Mutex<Inner>, seq: AtomicU64 }

static HUB: OnceLock<Arc<Hub>> = OnceLock::new();
pub fn hub() -> Arc<Hub> { HUB.get_or_init(|| Arc::new(Hub::default())).clone() }

/// Open the bridges' socket (`path`, 0600; one left by an earlier process is removed).
pub async fn listen(path: PathBuf, hub: Arc<Hub>) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path).map_err(|e| anyhow::anyhow!(said!("socket {}: {e}", path.display())))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let _ = SOCKET.set(path);
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => { let h = hub.clone(); tokio::spawn(async move { h.serve_bridge(stream).await; }); }
                Err(e) => { tracing::warn!("MCP bridges: {e}"); tokio::time::sleep(Duration::from_millis(200)).await; }
            }
        }
    });
    Ok(())
}

impl Hub {
    fn to_relay(&self, frame: Value) -> bool {
        let g = self.inner.lock().unwrap();
        match &g.relay { Some((_, tx)) => tx.send(frame.to_string()).is_ok(), None => false }
    }
    /// A line for a bridge (dropped when its queue is full — a bridge that does not read is broken anyway)
    fn to_bridge(&self, bridge: u64, msg: &Value) {
        let mut g = self.inner.lock().unwrap();
        let Some(b) = g.bridges.get_mut(&bridge) else { return };
        // an answer settles its request
        if msg.get("method").is_none() { if let Some(id) = msg.get("id") { b.pending.remove(&id.to_string()); } }
        let _ = b.tx.try_send(msg.to_string());
    }
    /// Answer a request still waiting with an error (the relay broke, the deadline passed)
    fn fail(&self, bridge: u64, id_key: &str, why: impl Fn(&str) -> String) {
        let mut g = self.inner.lock().unwrap();
        let Some(b) = g.bridges.get_mut(&bridge) else { return };
        if let Some(id) = b.pending.remove(id_key) { let _ = b.tx.try_send(rpc_error(&id, &why(&b.server)).to_string()); }
    }

    /// One bridge: a hello line with the server's name, then JSON-RPC lines both ways until it goes.
    pub async fn serve_bridge(self: Arc<Self>, stream: tokio::net::UnixStream) {
        let (r, mut w) = stream.into_split();
        let mut reader = BufReader::new(r);
        let mut hello = String::new();
        let got = tokio::time::timeout(Duration::from_secs(5), (&mut reader).take(1024).read_line(&mut hello)).await;
        let server = match (got, serde_json::from_str::<Value>(&hello)) { (Ok(Ok(_)), Ok(v)) => v.get("server").and_then(|s| s.as_str()).unwrap_or("").to_string(), _ => String::new() };
        if !crate::mcp::valid_name(&server) { return }
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, mut rx) = mpsc::channel::<String>(QUEUE);
        self.inner.lock().unwrap().bridges.insert(id, Bridge { server: server.clone(), tx, init: None, pending: HashMap::new() });
        let writer = tokio::spawn(async move { while let Some(l) = rx.recv().await { if w.write_all(l.as_bytes()).await.is_err() || w.write_all(b"\n").await.is_err() { break } } let _ = w.shutdown().await; });
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match (&mut reader).take(MSG_MAX as u64 + 1).read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) if n > MSG_MAX => break,
                Ok(_) => {}
            }
            let Ok(msg) = serde_json::from_slice::<Value>(&buf) else { continue };
            if !msg.is_object() { continue }
            let rid = request_id(&msg);
            {
                let mut g = self.inner.lock().unwrap();
                let Some(b) = g.bridges.get_mut(&id) else { break };
                if msg.get("method").and_then(|m| m.as_str()) == Some("initialize") { b.init = Some(msg.clone()); }
                if let Some(r) = &rid { b.pending.insert(r.to_string(), r.clone()); }
            }
            if let Some(r) = &rid {
                // the last word on a request nobody answers
                let (h, key) = (self.clone(), r.to_string());
                tokio::spawn(async move { tokio::time::sleep(DEADLINE).await; h.fail(id, &key, |s| format!("{s} did not answer in {} s through AgentVerse OS. Try again; if it keeps happening, the service may be down.", DEADLINE.as_secs())); });
            }
            if !self.to_relay(json!({ "bridge": id, "server": server, "msg": msg })) {
                if let Some(r) = rid { self.fail(id, &r.to_string(), |s| format!("AgentVerse OS cannot reach {s} right now: the Agents service is not connected to this workspace. Try again in a minute; if it persists, ask the owner to check Settings → MCP.")); }
            }
        }
        self.inner.lock().unwrap().bridges.remove(&id);
        let _ = self.to_relay(json!({ "bridge": id, "close": true }));
        writer.abort();
    }

    /// The service attached (`GET /v1/mcp/relay`): frames out from `rx`, frames in through `deliver`. Returns the
    /// relay's number and the receiver; a newer relay replaces an older one.
    fn attach(&self) -> (u64, mpsc::UnboundedReceiver<String>) {
        let n = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut g = self.inner.lock().unwrap();
        // the live bridges, so the service can open their remote sessions again
        for (id, b) in &g.bridges { let _ = tx.send(json!({ "bridge": id, "server": b.server, "hello": b.init }).to_string()); }
        g.relay = Some((n, tx));
        (n, rx)
    }
    /// The relay went: every request still waiting is answered now — no answer is coming.
    fn detach(&self, n: u64) {
        let waiting: Vec<(u64, String)> = {
            let mut g = self.inner.lock().unwrap();
            if g.relay.as_ref().map(|r| r.0) != Some(n) { return }
            g.relay = None;
            g.bridges.iter().flat_map(|(id, b)| b.pending.keys().map(move |k| (*id, k.clone()))).collect()
        };
        for (id, k) in waiting { self.fail(id, &k, |s| format!("The connection between this workspace and the Agents service broke while {s} was answering. Try again.")); }
    }
    /// A frame from the service
    fn deliver(&self, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let (Some(bridge), Some(msg)) = (v.get("bridge").and_then(|b| b.as_u64()), v.get("msg")) else { return };
        if msg.is_object() { self.to_bridge(bridge, msg); }
    }
    #[cfg(test)]
    pub fn bridges(&self) -> usize { self.inner.lock().unwrap().bridges.len() }
}

/// `GET /v1/mcp/relay` (WebSocket, agentd's token): the Agents service's end of the bridges.
pub async fn relay(hub: Arc<Hub>, mut sock: axum::extract::ws::WebSocket) {
    use axum::extract::ws::Message;
    let (n, mut rx) = hub.attach();
    tracing::info!("MCP bridges: the service “Agents” has connected");
    loop {
        tokio::select! {
            out = rx.recv() => match out { Some(t) => { if sock.send(Message::Text(t.into())).await.is_err() { break } } None => break },
            m = sock.recv() => match m {
                Some(Ok(Message::Text(t))) => { if t.len() <= MSG_MAX + 1024 { hub.deliver(&t); } }
                Some(Ok(Message::Ping(p))) => { let _ = sock.send(Message::Pong(p)).await; }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
    hub.detach(n);
    tracing::info!("MCP bridges: the service “Agents” has disconnected");
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as TMsg;

    fn tmp() -> PathBuf { let d = std::env::temp_dir().join(format!("agentd-bridge-{}-{}", std::process::id(), uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }
    /// A bridge process in-process: what the engine writes, what it reads back
    struct Engine { input: tokio::io::DuplexStream, output: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>, task: tokio::task::JoinHandle<()> }
    fn engine(name: &str, socket: &Path) -> Engine {
        let (input, bridge_in) = tokio::io::duplex(1 << 20); let (bridge_out, output) = tokio::io::duplex(1 << 20);
        let (n, s) = (name.to_string(), socket.to_path_buf());
        let task = tokio::spawn(async move { let _ = bridge_serve(bridge_in, bridge_out, &n, &s).await; });
        Engine { input, output: BufReader::new(output).lines(), task }
    }
    impl Engine {
        async fn send(&mut self, v: Value) { self.input.write_all(format!("{v}\n").as_bytes()).await.unwrap(); }
        async fn read(&mut self) -> Value { serde_json::from_str(&tokio::time::timeout(Duration::from_secs(5), self.output.next_line()).await.expect("an answer in time").unwrap().unwrap()).unwrap() }
    }
    /// The relay route of the daemon on a loopback port, and a fake service attached to it
    async fn relay_route(hub: Arc<Hub>) -> String {
        let r = axum::Router::new().route("/v1/mcp/relay", axum::routing::get(move |ws: axum::extract::ws::WebSocketUpgrade| { let h = hub.clone(); async move { ws.on_upgrade(move |s| relay(h, s)) } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let a = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        format!("ws://{a}/v1/mcp/relay")
    }
    async fn next_frame(ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) -> Value {
        loop { match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("a frame in time") { Some(Ok(TMsg::Text(t))) => return serde_json::from_str(&t).unwrap(), Some(Ok(_)) => continue, other => panic!("relay closed: {other:?}") } }
    }

    #[tokio::test]
    async fn without_a_daemon_or_a_relay_the_engine_gets_words_it_can_act_on() {
        // no daemon at all: the bridge answers by itself
        let dir = tmp();
        let mut e = engine("atlassian", &dir.join("nobody.sock"));
        e.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })).await;
        let a = e.read().await;
        assert_eq!(a["id"], json!(1)); assert!(a["error"]["message"].as_str().unwrap().contains("agentd) is not running"), "{a}");
        e.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await; // a notification gets nothing
        e.send(json!({ "jsonrpc": "2.0", "id": "x", "method": "tools/list" })).await;
        assert_eq!(e.read().await["id"], json!("x"));
        // a daemon, but no service attached
        let hub = Arc::new(Hub::default());
        let sock = dir.join("bridge.sock"); listen(sock.clone(), hub.clone()).await.unwrap();
        let mut e = engine("atlassian", &sock);
        e.send(json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" })).await;
        let a = e.read().await;
        assert_eq!(a["id"], json!(7));
        assert!(a["error"]["message"].as_str().unwrap().contains("cannot reach atlassian") && a["error"]["message"].as_str().unwrap().contains("Settings → MCP"), "{a}");
        // a bad hello (a name a CLI would take for an option) is not served
        let mut raw = tokio::net::UnixStream::connect(&sock).await.unwrap();
        raw.write_all(b"{\"server\":\"--help\"}\n").await.unwrap();
        let mut b = Vec::new(); let _ = tokio::time::timeout(Duration::from_secs(2), raw.read_to_end(&mut b)).await;
        assert!(b.is_empty());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_glance_finds_the_top_level_id_only() {
        let g = |s: &str| { let mut g = Glance::default(); g.feed(s.as_bytes()); (g.request().cloned(), g.id.clone()) };
        assert_eq!(g(r#"{"jsonrpc":"2.0","id":5,"method":"x"}"#).0, Some(json!(5)));
        assert_eq!(g(r#"{"method":"x","params":{"id":1,"s":"a\"}{,\"id\":3"},"id" : "k-1" }"#).0, Some(json!("k-1")));
        assert_eq!(g(r#"{"method":"x","params":{"id":1}}"#).0, None, "a nested id is not the message's");
        assert_eq!(g(r#"{"id":4,"result":{}}"#), (None, Some(json!(4))), "a response is not a request");
        assert_eq!(g(r#"{"id":null,"method":"x"}"#).0, None);
        assert_eq!(g(r#"{"id":[1],"method":"x"}"#).0, None);
        let line = String::from(r#"{"method":"tools/call","params":{"name":"create","arguments":{"id":99,"body":""#) + "xxxx" + r#"\" }"}},"jsonrpc":"2.0","id":12}"#;
        assert_eq!(g(&line).0, Some(json!(12)), "{line}");
    }

    /// A line over the cap: never held whole, read through to its end; a request gets its answer (the TypeScript SDK
    /// writes the id last, after the params), anything else is dropped, and the next line is read as usual.
    #[tokio::test]
    async fn a_message_too_large_is_answered_not_dropped() {
        let big = "x".repeat(MSG_MAX + 10);
        let dir = tmp();
        let mut e = engine("atlassian", &dir.join("nobody.sock"));
        let req = String::from(r#"{"method":"tools/call","params":{"name":"create","arguments":{"id":99,"body":""#) + &big + r#"\" }"}},"jsonrpc":"2.0","id":12}"# + "\n";
        e.input.write_all(req.as_bytes()).await.unwrap();
        let a = e.read().await;
        assert_eq!(a["id"], json!(12));
        assert!(a["error"]["message"].as_str().unwrap().contains("too large for AgentVerse OS to pass on to atlassian"), "{a}");
        let note = String::from(r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"x":""#) + &big + r#""}}"# + "\n";
        e.input.write_all(note.as_bytes()).await.unwrap();
        e.send(json!({ "jsonrpc": "2.0", "id": "next", "method": "tools/list" })).await;
        assert_eq!(e.read().await["id"], json!("next"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// agentd restarts under a live bridge: what was in flight is answered, the next message reconnects and the engine's
    /// handshake is replayed to the new daemon (its answer dropped) — the engine goes on without restarting its server.
    /// The daemons here are held by hand: the first one really goes away (its socket closed and removed).
    #[tokio::test]
    async fn a_bridge_outlives_a_restart_of_the_daemon() {
        let dir = tmp(); let sock = dir.join("bridge.sock");
        async fn read(r: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>) -> Value { serde_json::from_str(&tokio::time::timeout(Duration::from_secs(5), r.next_line()).await.unwrap().unwrap().unwrap()).unwrap() }
        let l1 = tokio::net::UnixListener::bind(&sock).unwrap();
        let mut e = engine("atlassian", &sock);
        e.send(json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "clientInfo": { "name": "claude-code" } } })).await;
        let (c1, _) = l1.accept().await.unwrap(); let (r1, mut w1) = c1.into_split(); let mut r1 = BufReader::new(r1).lines();
        assert_eq!(read(&mut r1).await["server"], json!("atlassian"));
        assert_eq!(read(&mut r1).await["method"], json!("initialize"));
        w1.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{}}\n").await.unwrap();
        assert_eq!(e.read().await["id"], json!(0));
        e.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" })).await;
        assert_eq!(read(&mut r1).await["id"], json!(1));
        // the first daemon goes away with the call in flight
        drop((r1, w1, l1)); std::fs::remove_file(&sock).unwrap();
        let a = e.read().await;
        assert_eq!(a["id"], json!(1)); assert!(a["error"]["message"].as_str().unwrap().contains("restarted while atlassian was answering"), "{a}");
        // while there is no daemon, a request is answered at once
        e.send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await;
        assert!(e.read().await["error"]["message"].as_str().unwrap().contains("agentd) is not running"));
        // the new daemon: the next message reconnects, the handshake is replayed, its answer does not reach the engine
        let l2 = tokio::net::UnixListener::bind(&sock).unwrap();
        e.send(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).await;
        let (c2, _) = l2.accept().await.unwrap(); let (r2, mut w2) = c2.into_split(); let mut r2 = BufReader::new(r2).lines();
        assert_eq!(read(&mut r2).await["server"], json!("atlassian"));
        let re = read(&mut r2).await; assert_eq!((re["method"].as_str(), re["id"].as_str(), re["params"]["clientInfo"]["name"].as_str()), (Some("initialize"), Some(REINIT_ID), Some("claude-code")));
        assert_eq!(read(&mut r2).await["method"], json!("notifications/initialized"));
        assert_eq!(read(&mut r2).await["id"], json!(3));
        w2.write_all(format!("{}\n{}\n", json!({ "jsonrpc": "2.0", "id": REINIT_ID, "result": {} }), json!({ "jsonrpc": "2.0", "id": 3, "result": { "tools": [] } })).as_bytes()).await.unwrap();
        let a = e.read().await;
        assert_eq!(a["id"], json!(3), "the replayed handshake's answer is the bridge's own: {a}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_relay_carries_messages_both_ways_and_answers_for_the_service_when_it_goes() {
        let dir = tmp(); let hub = Arc::new(Hub::default());
        let sock = dir.join("bridge.sock"); listen(sock.clone(), hub.clone()).await.unwrap();
        let url = relay_route(hub.clone()).await;
        let mut jira = engine("atlassian", &sock); let mut lin = engine("linear", &sock);
        let init = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "claude-code" } } });
        jira.send(init.clone()).await;
        assert!(jira.read().await["error"].is_object(), "no relay yet: an error at once");
        let (mut svc, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        // the hello of the live bridge carries its initialize; the other one has none yet
        let mut hellos = vec![next_frame(&mut svc).await, next_frame(&mut svc).await];
        hellos.sort_by_key(|h| h["server"].as_str().unwrap().to_string());
        assert_eq!((hellos[0]["server"].as_str(), hellos[0]["hello"]["method"].as_str()), (Some("atlassian"), Some("initialize")));
        assert_eq!((hellos[1]["server"].as_str(), hellos[1]["hello"].is_null()), (Some("linear"), true));
        // a request goes up with the bridge's number and the server's name; the answer comes back to that bridge only
        jira.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await;
        let f = next_frame(&mut svc).await;
        assert_eq!((f["server"].as_str(), f["msg"]["method"].as_str()), (Some("atlassian"), Some("tools/list")));
        let jb = f["bridge"].as_u64().unwrap();
        lin.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await;
        let g = next_frame(&mut svc).await; let lb = g["bridge"].as_u64().unwrap();
        assert_ne!(jb, lb);
        svc.send(TMsg::Text(json!({ "bridge": lb, "msg": { "jsonrpc": "2.0", "id": 1, "result": { "tools": [{ "name": "linear_tool" }] } } }).to_string().into())).await.unwrap();
        svc.send(TMsg::Text(json!({ "bridge": jb, "msg": { "jsonrpc": "2.0", "method": "notifications/tools/list_changed" } }).to_string().into())).await.unwrap();
        svc.send(TMsg::Text(json!({ "bridge": jb, "msg": { "jsonrpc": "2.0", "id": 1, "result": { "tools": [{ "name": "jira_tool" }] } } }).to_string().into())).await.unwrap();
        assert_eq!(lin.read().await["result"]["tools"][0]["name"], json!("linear_tool"));
        assert_eq!(jira.read().await["method"], json!("notifications/tools/list_changed"));
        assert_eq!(jira.read().await["result"]["tools"][0]["name"], json!("jira_tool"));
        // the relay goes while a request waits: the engine is answered at once, not left hanging
        jira.send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "jira_tool" } })).await;
        let _ = next_frame(&mut svc).await;
        drop(svc);
        let a = jira.read().await;
        assert_eq!(a["id"], json!(2)); assert!(a["error"]["message"].as_str().unwrap().contains("broke while atlassian was answering"), "{a}");
        // a bridge that goes is announced to the next relay
        let (mut svc2, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let _ = (next_frame(&mut svc2).await, next_frame(&mut svc2).await);
        drop(lin.input); let _ = lin.task.await;
        let c = next_frame(&mut svc2).await;
        assert_eq!((c["bridge"].as_u64(), c["close"].as_bool()), (Some(lb), Some(true)));
        assert_eq!(hub.bridges(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
