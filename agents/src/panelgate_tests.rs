//! Tests of the panel gate of the service (panelgate.rs), in-process over a fake core that decides as the real one does
//! (cloudd `login::decide`) over a table of live tokens, checks a question as the real gate route does (its MAC under the
//! install key, its time, the facts' limits — a 400 for facts that do not fit), signs its answer, and writes down every
//! request it gets: every route group of the real `routes()` with and without a session, the public list and a new
//! top-level prefix, the three verdicts applied exactly, the listeners, the modes, the memory (2 s, the 60-second grace,
//! the bound), the 503 when nobody can tell, nothing leaving with the cookie, the token in no log and no `Debug` — and
//! besides: hostile facts, sockets tied to their session, the last mode kept, the memory a stranger cannot fill, the pause
//! after a failure, the impostor at the core's port, the webhook's token before its body.
use crate::ids::tests::{app_over, give_key, TEST_KEY};
use futures_util::StreamExt;
use crate::panelgate::{self, Gate, Who, CACHE_MAX, COOKIE, FRESH, GRACE};
use crate::App;
use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// An invented session token (43 characters, as the core makes them) and another one.
const TOKEN: &str = "Zk3vQ9pL2mX7wR4tY8uB1nC6dE5fG0hJ_aS-oKqWeIr";
const OTHER: &str = "Pq0wE9rT8yU7iO6pA5sD4fG3hJ2kL1zX_cV-bNmQwEr";

fn cookie(t: &str) -> String { format!("{COOKIE}={t}") }

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
/// The SHA-256 of a cookie value, hex — what the service sends instead of it.
fn hashed(v: &str) -> String { use sha2::Digest; hex(&sha2::Sha256::digest(v.as_bytes())) }
/// HMAC-SHA256 under `key` over `domain` and each of `parts` with its length — as cloudd `login::gate_mac`.
fn mac(key: &str, domain: &[u8], parts: &[&[u8]]) -> String {
    use hmac::Mac;
    let mut m = <hmac::Hmac<sha2::Sha256> as Mac>::new_from_slice(key.as_bytes()).unwrap();
    m.update(domain);
    for p in parts { m.update(&(p.len() as u64).to_be_bytes()); m.update(p); }
    hex(&m.finalize().into_bytes())
}

/// What the fake core was sent: "METHOD /path?query", the headers, the body.
#[derive(Clone, Debug)]
struct Seen { what: String, headers: Vec<(String, String)>, body: String }

/// A core that decides as cloudd `login::decide` does — over `live` (token → session id) and `mode` — answers everything
/// else with `{"ok": true}` (a WebSocket with a socket that stays open), and writes down every request.
struct Core {
    mode: Mutex<&'static str>,
    live: Mutex<HashMap<String, String>>,
    /// The gate route answers 503: the core restarting.
    down: AtomicBool,
    /// The gate route takes 10 s to answer: a core that hangs.
    hang: AtomicBool,
    /// The next pass with a session carries the sliding re-issue.
    reissue: AtomicBool,
    /// An answer of the gate route instead of the decision (a core that answers otherwise) — signed as the real one signs.
    script: Mutex<Option<Value>>,
    /// The gate route answers 400 to a question without a cookie (a core that refuses some facts).
    refuse_strangers: AtomicBool,
    /// The gate route answers a signed 400 to every question (a core that refuses).
    refuse_all: AtomicBool,
    /// The gate route answers this status unsigned, with an empty body (an old core, an impostor): 0 — it behaves.
    unsigned: std::sync::atomic::AtomicU16,
    /// The gate route answers a body that never ends (unsigned, 200).
    endless: AtomicBool,
    /// The key the core signs with (the install key; another after a reinstall).
    key: Mutex<String>,
    /// A question about `/agents/api/slow` is answered 300 ms late, `off` and `pass`, with the counter before the last change
    /// (judged before it, delivered after).
    slow_off: AtomicBool,
    /// A question about `/agents/api/late` is judged 300 ms after it came (by the mode then).
    late: AtomicBool,
    /// The core cannot read its state: `enforce` as its fallback, without a counter, refusing what is not public.
    no_counter: AtomicBool,
    /// The mode's counter (cloudd `KV_MODE_COUNTER`): moves with every change of the mode.
    counter: std::sync::atomic::AtomicU64,
    /// WebSockets through the fallback (the proxy's relay, the voice provider) that ended.
    ws_ended: AtomicUsize,
    /// A decision's text is padded with spaces to this many bytes (0 — not padded).
    pad_to: AtomicUsize,
    /// Questions answered, and answered with 400.
    asks: AtomicUsize,
    bad: AtomicUsize,
    seen: Mutex<Vec<Seen>>,
}

impl Core {
    fn new(mode: &'static str) -> Arc<Self> {
        let live = HashMap::from([(TOKEN.to_string(), "s-1".to_string())]);
        Arc::new(Core { mode: Mutex::new(mode), live: Mutex::new(live), down: AtomicBool::new(false), hang: AtomicBool::new(false), reissue: AtomicBool::new(false), script: Mutex::new(None), refuse_strangers: AtomicBool::new(false), refuse_all: AtomicBool::new(false),
            unsigned: std::sync::atomic::AtomicU16::new(0), endless: AtomicBool::new(false), key: Mutex::new(TEST_KEY.to_string()), slow_off: AtomicBool::new(false), late: AtomicBool::new(false), no_counter: AtomicBool::new(false), counter: std::sync::atomic::AtomicU64::new(1), ws_ended: AtomicUsize::new(0), pad_to: AtomicUsize::new(0), asks: AtomicUsize::new(0), bad: AtomicUsize::new(0), seen: Mutex::new(vec![]) })
    }
    fn asks(&self) -> usize { self.asks.load(Ordering::SeqCst) }
    fn bad(&self) -> usize { self.bad.load(Ordering::SeqCst) }
    /// The owner changes the mode: its counter moves with it.
    fn set_mode(&self, m: &'static str) { let mut g = self.mode.lock().unwrap(); *g = m; self.counter.fetch_add(1, Ordering::SeqCst); }
    fn counter(&self) -> u64 { self.counter.load(Ordering::SeqCst) }
    fn revoke(&self, t: &str) { self.live.lock().unwrap().remove(t); }
    fn note(&self, req: &axum::http::request::Parts, body: &str) {
        let headers = req.headers.iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
        self.seen.lock().unwrap().push(Seen { what: format!("{} {}", req.method, req.uri), headers, body: body.to_string() });
    }
    /// The gate route's checks of the facts (cloudd `login_api::internal_gate`): a 400 for what does not fit.
    fn fits(f: &Value) -> bool {
        let s = |k: &str| f[k].as_str();
        let method = s("method").unwrap_or("");
        let words_ok = ["sec_fetch_site", "sec_fetch_mode", "sec_fetch_dest"].iter().all(|k| s(k).is_none_or(|w| w.len() <= 64));
        let texts_ok = ["path", "query", "accept", "origin", "host"].iter().all(|k| s(k).is_none_or(|t| t.len() <= 8192));
        let cookies = f["cookies"].as_array();
        !method.is_empty() && method.len() <= 64 && words_ok && texts_ok && s("path").unwrap_or("").starts_with('/') && cookies.is_some_and(|c| c.len() <= 8 && c.iter().all(|h| h.as_str().is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))))
            && axum::http::Method::from_bytes(method.as_bytes()).is_ok()
    }
    /// The decision, as the real core's `login::decide` makes it, over the hashes of the cookie values.
    fn decide(&self, f: &Value, mode: &str) -> Value {
        let s = |k: &str| f[k].as_str();
        let method = s("method").unwrap_or("");
        let cookies: Vec<&str> = f["cookies"].as_array().unwrap().iter().filter_map(|c| c.as_str()).collect();
        // without `Sec-Fetch-Site` but with an `Origin` (a browser's WebSocket handshake): only the request's own origin rides
        // on the cookie — `https://` + `Host`, or `http://` for `localhost` (cloudd `login::same_origin`)
        let host = s("host").unwrap_or("");
        let own = |o: &str| !host.is_empty() && o.strip_prefix("https://").or_else(|| o.strip_prefix("http://").filter(|_| host.split(':').next() == Some("localhost"))).is_some_and(|r| r.eq_ignore_ascii_case(host));
        let honoured = match s("sec_fetch_site") { None => s("origin").is_none_or(own), Some("same-origin") | Some("none") => true, _ => matches!(method, "GET" | "HEAD") && s("sec_fetch_mode") == Some("navigate") && s("sec_fetch_dest") == Some("document") };
        if honoured {
            let live: HashMap<String, String> = self.live.lock().unwrap().iter().map(|(t, id)| (hashed(t), id.clone())).collect();
            if let Some((i, id)) = cookies.iter().enumerate().find_map(|(i, c)| live.get(*c).map(|id| (i, id.clone()))) {
                let mut v = json!({ "mode": mode, "decision": "pass", "session": { "id": id, "device_id": "d-1", "kind": "passkey" } });
                if self.reissue.swap(false, Ordering::SeqCst) { v["reissue"] = json!({ "cookie": i, "attributes": "Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000" }); }
                return v;
            }
        }
        if mode == "off" || f["public"] == json!(true) { return json!({ "mode": mode, "decision": "pass" }) }
        let why = if cookies.is_empty() { "no_cookie" } else if !honoured { "cross_site" } else { "invalid" };
        if mode == "report" { return json!({ "mode": mode, "decision": "pass", "why": why }) }
        let nav = s("sec_fetch_mode") == Some("navigate") || (method == "GET" && s("accept").is_some_and(|a| a.trim_start().starts_with("text/html")));
        if !nav { return json!({ "mode": mode, "decision": "refuse", "login_url": "https://box.example/login", "why": why }) }
        let next = match s("query") { Some(q) => format!("{}?{q}", s("path").unwrap()), None => s("path").unwrap().to_string() };
        json!({ "mode": mode, "decision": "login", "login_url": format!("https://box.example/login?next={}", encode(&next)), "why": why })
    }
    /// The gate route as the real one (cloudd `login_api::internal_gate`): a question signed with the core's key within 30 s
    /// (no key shown), at most 64 KB, facts that fit; every answer to such a question signed — its status, the question's
    /// nonce, its body — but what the knobs make unsigned; a question whose MAC does not verify, or too big to check, gets an
    /// unsigned refusal. A decision carries the mode's counter.
    async fn gate(&self, req: Request) -> axum::response::Response {
        let (parts, body) = req.into_parts();
        let h = |k: &str| parts.headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let (nonce, time) = (h("x-cloudos-gate-nonce"), h("x-cloudos-gate-time"));
        let key = self.key.lock().unwrap().clone();
        let Ok(body) = axum::body::to_bytes(body, 64 * 1024).await else { self.bad.fetch_add(1, Ordering::SeqCst); return StatusCode::PAYLOAD_TOO_LARGE.into_response() };
        self.note(&parts, &String::from_utf8_lossy(&body));
        if self.hang.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_secs(10)).await; }
        if self.down.load(Ordering::SeqCst) { return StatusCode::SERVICE_UNAVAILABLE.into_response() }
        let st = self.unsigned.load(Ordering::SeqCst);
        if st != 0 { return StatusCode::from_u16(st).unwrap().into_response() }
        if self.endless.load(Ordering::SeqCst) {
            let chunk = axum::body::Bytes::from(vec![b' '; 1 << 16]);
            return axum::body::Body::from_stream(futures_util::stream::repeat(chunk).map(Ok::<_, std::io::Error>)).into_response();
        }
        let fresh = time.parse::<i64>().is_ok_and(|t| (chrono::Utc::now().timestamp() - t).abs() <= 30);
        if !fresh || nonce.len() != 32 || h("x-cloudos-gate-mac") != mac(&key, b"cloudos panel gate question v1", &[nonce.as_bytes(), time.as_bytes(), &body]) { return StatusCode::NOT_FOUND.into_response() }
        let f: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if !Self::fits(&f) || self.refuse_all.load(Ordering::SeqCst) || (self.refuse_strangers.load(Ordering::SeqCst) && f["cookies"].as_array().is_some_and(|c| c.is_empty())) {
            self.bad.fetch_add(1, Ordering::SeqCst);
            return signed_as(StatusCode::BAD_REQUEST, &nonce, &key, &json!({ "code": "bad_request", "error": "the facts of the request cannot be used" }).to_string());
        }
        self.asks.fetch_add(1, Ordering::SeqCst);
        if self.slow_off.load(Ordering::SeqCst) && f["path"] == "/agents/api/slow" {
            let before = self.counter() - 1;
            tokio::time::sleep(Duration::from_millis(300)).await;
            return signed_as(StatusCode::OK, &nonce, &key, &json!({ "mode": "off", "mode_counter": before, "decision": "pass" }).to_string());
        }
        if self.late.load(Ordering::SeqCst) && f["path"] == "/agents/api/late" { tokio::time::sleep(Duration::from_millis(300)).await; }
        if self.no_counter.load(Ordering::SeqCst) {
            let v = if f["public"] == json!(true) { json!({ "mode": "enforce", "decision": "pass" }) } else { json!({ "mode": "enforce", "decision": "refuse", "login_url": "https://box.example/login" }) };
            return signed(&nonce, &key, &v.to_string());
        }
        let v = self.script.lock().unwrap().clone().unwrap_or_else(|| {
            // the mode and its counter, read together
            let (mode, counter) = { let m = self.mode.lock().unwrap(); (*m, self.counter()) };
            let mut v = self.decide(&f, mode);
            v["mode_counter"] = json!(counter);
            v
        });
        let mut text = v.to_string();
        let pad = self.pad_to.load(Ordering::SeqCst);
        if text.len() < pad { text.push_str(&" ".repeat(pad - text.len())); }
        signed(&nonce, &key, &text)
    }
    fn router(self: &Arc<Self>) -> axum::Router {
        let (c1, c2) = (self.clone(), self.clone());
        axum::Router::new()
            .route("/api/internal/auth/gate", axum::routing::post(move |req: Request| { let c = c1.clone(); async move { c.gate(req).await } }))
            .fallback(move |req: Request| { let c = c2.clone(); async move {
                if req.headers().contains_key("upgrade") { let (parts, body) = req.into_parts(); c.note(&parts, ""); return c.ws(Request::from_parts(parts, body)).await }
                let (parts, body) = req.into_parts();
                let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
                c.note(&parts, &String::from_utf8_lossy(&body));
                axum::Json(json!({ "ok": true, "text": "hello" })).into_response()
            } })
    }
    /// A WebSocket through the fallback: a conversation's (`/api/projects/…`) echoes text and closes on `bye`; anything else
    /// (the voice provider) takes what comes; each counted in `ws_ended` when it ends.
    async fn ws(self: Arc<Self>, req: Request) -> axum::response::Response {
        use axum::extract::{ws::{Message, WebSocketUpgrade}, FromRequestParts};
        let echo = req.uri().path().starts_with("/api/projects/");
        let (mut parts, _) = req.into_parts();
        let Ok(ws) = <WebSocketUpgrade as FromRequestParts<()>>::from_request_parts(&mut parts, &()).await else { return StatusCode::BAD_REQUEST.into_response() };
        ws.on_upgrade(move |mut sock| async move {
            while let Some(Ok(m)) = sock.recv().await {
                if let Message::Text(t) = &m {
                    if echo && t.as_str() == "bye" { let _ = sock.send(Message::Close(None)).await; break }
                    if echo && sock.send(m.clone()).await.is_err() { break }
                }
            }
            self.ws_ended.fetch_add(1, Ordering::SeqCst);
        })
    }
    /// The questions the gate route got, as JSON.
    fn questions(&self) -> Vec<Value> { self.seen.lock().unwrap().iter().filter(|x| x.what == "POST /api/internal/auth/gate").map(|x| serde_json::from_str(&x.body).unwrap_or(Value::Null)).collect() }
}

/// An answer of the gate route, signed under `key` — its status, the question's `nonce`, its body (cloudd `login_api::signed`).
fn signed_as(status: StatusCode, nonce: &str, key: &str, text: &str) -> axum::response::Response {
    (status, [("content-type", "application/json".to_string()), ("x-cloudos-gate-mac", mac(key, b"cloudos panel gate answer v1", &[status.as_str().as_bytes(), nonce.as_bytes(), text.as_bytes()]))], text.to_string()).into_response()
}
fn signed(nonce: &str, key: &str, text: &str) -> axum::response::Response { signed_as(StatusCode::OK, nonce, key, text) }

/// `urlencoding::encode` (the core's): everything but the unreserved characters, percent-encoded.
fn encode(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }

/// The service over a fake core in `mode`, its gate, and the socket's router served on a loopback port for the client (as
/// proxy.rs's tests serve it).
struct S { app: Arc<App>, core: Arc<Core>, gate: Arc<Gate>, dir: std::path::PathBuf, base: String }
impl Drop for S { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

async fn service(mode: &'static str) -> S { service_with(mode, |_| Gate::frozen()).await }

/// The service with the gate `gate` makes over its data directory.
async fn service_with(mode: &'static str, gate: impl FnOnce(&std::path::Path) -> Gate) -> S {
    let core = Core::new(mode);
    let (app, dir) = app_over(core.router()).await;
    give_key(&app, &dir, TEST_KEY);
    // the clock moves only when a test moves it
    let gate = Arc::new(gate(&dir));
    let base = serve(panelgate::socket(crate::routes(app.clone()), &app, &gate)).await;
    S { app, core, gate, dir, base }
}

async fn serve(r: axum::Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
    format!("http://{addr}")
}

/// A client that follows no redirect: the login page is at an invented host and is never fetched.
fn client() -> reqwest::Client { reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap() }

struct Got { status: u16, headers: reqwest::header::HeaderMap, text: String }
impl Got {
    fn json(&self) -> Value { serde_json::from_str(&self.text).unwrap_or(Value::Null) }
    fn location(&self) -> &str { self.headers.get("location").and_then(|v| v.to_str().ok()).unwrap_or("") }
    /// Refused by the gate: the 401 of the login or the 303 to the core's login page.
    fn gated(&self) -> bool {
        (self.status == 401 && self.json() == json!({ "error": "login_required", "login": "https://box.example/login" })) || (self.status == 303 && self.location().starts_with("https://box.example/login?next="))
    }
    fn no_store(&self) -> bool { self.headers.get("cache-control").is_some_and(|v| v == "no-store") }
}

async fn go(base: &str, method: &str, path: &str, headers: &[(&str, &str)]) -> Got {
    let mut r = client().request(reqwest::Method::from_bytes(method.as_bytes()).unwrap(), format!("{base}{path}"));
    for (k, v) in headers { r = r.header(*k, *v); }
    let r = r.send().await.unwrap();
    let (status, headers) = (r.status().as_u16(), r.headers().clone());
    Got { status, headers, text: r.text().await.unwrap_or_default() }
}

/// A router behind the socket's gate that answers with who the gate let in (and whether it tied the request to its
/// session), and serves an endless event stream and one of 30 events.
async fn echo(s: &S) -> String { serve(panelgate::socket(echo_routes(), &s.app, &s.gate)).await }

fn echo_routes() -> axum::Router {
    let who = |w: Option<axum::Extension<Who>>| async move { axum::Json(json!(format!("{:?}", w.map(|w| w.0)))) };
    let tied = |w: Option<axum::Extension<panelgate::SessionWatch>>| async move { axum::Json(json!(w.is_some())) };
    let stream = || async { ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], axum::body::Body::from_stream(futures_util::stream::unfold(0u64, |n| async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(format!("data: {n}\n\n"))), n + 1))
    }))) };
    let finite = || async { ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], axum::body::Body::from_stream(futures_util::stream::unfold(0u64, |n| async move {
        if n == 30 { return None }
        tokio::time::sleep(Duration::from_millis(10)).await;
        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(format!("data: {n}\n\n"))), n + 1))
    }))) };
    axum::Router::new().route("/agents/api/whoami", axum::routing::any(who)).route("/agents/page", axum::routing::get(who)).route(crate::loopback::HEALTH, axum::routing::get(who))
        .route("/agents/api/tied", axum::routing::get(tied)).route("/agents/api/stream", axum::routing::get(stream)).route("/agents/api/finite", axum::routing::get(finite))
}

// ---------------------------------------------------------------------------------------------------------------------
// The route table

/// Every top-level prefix of `routes()`: `session` — nothing under it is public; otherwise the public entries under it.
const CLASSIFIED: &[(&str, &str)] = &[
    ("/", "session"), ("/agents", "session"), ("/agents/", "session"), ("/agents/share", "session"), ("/agents/{*path}", "public: GET PWA_FILES"),
    ("/agents/api/agents", "session"), ("/agents/api/bots", "session"), ("/agents/api/chat", "session"), ("/agents/api/chats", "session"), ("/agents/api/core", "session"),
    ("/agents/api/csp-report", "session"), ("/agents/api/flows", "session"), ("/agents/api/health", "public: GET"), ("/agents/api/hooks", "public: POST rt_<32 hex>"), ("/agents/api/hub", "session"), ("/agents/api/inbox", "session"),
    ("/agents/api/mcp", "session"), ("/agents/api/messengers", "session"), ("/agents/api/models", "session"), ("/agents/api/notify", "session"), ("/agents/api/prices", "session"), ("/agents/api/push", "session"), ("/agents/api/read", "session"),
    ("/agents/api/rooms", "session"), ("/agents/api/routines", "session"), ("/agents/api/runs", "session"), ("/agents/api/scheduled", "session"), ("/agents/api/search", "session"), ("/agents/api/settings", "session"),
    ("/agents/api/share", "session"), ("/agents/api/skills", "session"), ("/agents/api/talk", "session"), ("/agents/api/uploads", "session"), ("/agents/api/voice", "session"), ("/agents/api/workspaces", "session"), ("/manifest.webmanifest", "public: GET"),
];

/// The top-level prefixes of `routes()`, from its source: one that is not in `CLASSIFIED` fails this test until it is
/// classified (and, if anything of it is public, added to `panelgate::is_public` with a reason).
#[test]
fn every_top_level_route_prefix_of_the_service_is_classified() {
    let src = include_str!("main.rs");
    let start = src.find("fn routes(app: Arc<App>) -> Router {").unwrap();
    let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
    let re = regex::Regex::new(r#"\.route\(\s*(?:"([^"]+)"|([A-Za-z_:]+))"#).unwrap();
    let mut found = std::collections::BTreeSet::new();
    for c in re.captures_iter(body) {
        let path = match (c.get(1), c.get(2)) { (Some(p), _) => p.as_str().to_string(), (_, Some(id)) if id.as_str() == "csp::REPORT_PATH" => crate::csp::REPORT_PATH.to_string(), (_, id) => panic!("a route at {id:?}: name its path here") };
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        found.insert(match segs.as_slice() {
            [] => "/".to_string(),
            ["agents", "api", seg, ..] => format!("/agents/api/{seg}"),
            ["agents"] => path.clone(),
            ["agents", seg, ..] => format!("/agents/{seg}"),
            [first, ..] => format!("/{first}"),
        });
    }
    assert!(found.len() > 25, "{found:?}");
    let classified: std::collections::BTreeSet<String> = CLASSIFIED.iter().map(|(p, _)| p.to_string()).collect();
    assert_eq!(classified.len(), CLASSIFIED.len());
    assert_eq!(found, classified, "a top-level route prefix appeared or went: classify it in CLASSIFIED (and in panelgate::is_public if anything of it is public)");
}

/// In `enforce`, under every prefix marked `session`, any method and path is refused without a session and passes the gate
/// with one; the public entries pass without one; what is close to a public entry but not it is refused; the fallback too.
#[tokio::test]
async fn in_enforce_every_session_group_is_closed_and_only_the_public_entries_are_open() {
    let s = service("enforce").await;
    let c = cookie(TOKEN);
    for (prefix, class) in CLASSIFIED {
        if *class != "session" || prefix.contains('{') { continue }
        let p = prefix.trim_end_matches('/');
        for (m, path) in [("GET", prefix.to_string()), ("POST", format!("{p}/x")), ("PUT", format!("{p}/x")), ("DELETE", format!("{p}/x/y")), ("GET", format!("{prefix}?all=1")), ("GET", format!("{p}/x/y/z"))] {
            let r = go(&s.base, m, &path, &[]).await;
            assert!(r.gated() && r.no_store(), "{m} {path}: {} {}", r.status, r.text);
        }
        // with a session the gate lets it through: a path no handler has (a handler of a real route may dial out)
        let path = format!("{p}/__none__/x/y/z");
        assert!(go(&s.base, "PATCH", &path, &[]).await.gated(), "PATCH {path}");
        assert!(!go(&s.base, "PATCH", &path, &[("cookie", &c)]).await.gated(), "PATCH {path} with a session");
    }
    let hook = format!("/agents/api/hooks/rt_{}", "0123456789abcdef".repeat(2));
    let mut public: Vec<(&str, String)> = vec![("GET", crate::loopback::HEALTH.into()), ("HEAD", crate::loopback::HEALTH.into()), ("GET", format!("{}?probe=1", crate::loopback::HEALTH)), ("GET", "/manifest.webmanifest".into()), ("POST", hook.clone())];
    for f in panelgate::PWA_FILES { public.push(("GET", f.to_string())); }
    for (m, p) in &public {
        let r = go(&s.base, m, p, &[]).await;
        assert!(!r.gated() && r.status != 503, "{m} {p} is public: {} {}", r.status, r.text);
    }
    assert_eq!(go(&s.base, "POST", &hook, &[]).await.json()["error"], "webhook not found", "past the gate, refused by its own secret");
    for (m, p) in [("POST", crate::loopback::HEALTH.to_string()), ("GET", format!("{}/", crate::loopback::HEALTH)), ("GET", "/agents//api/health".into()), ("GET", "/Agents/api/health".into()), ("GET", "/agents/api/%68ealth".into()),
                   ("GET", hook.clone()), ("POST", format!("/agents/api/hooks/rt_{}", "0123456789abcdef".repeat(2).to_uppercase())), ("POST", format!("/agents/api/hooks/rt_{}", "a".repeat(31))), ("POST", format!("/agents/api/hooks/rt_{}", "a".repeat(33))), ("POST", format!("{hook}/x")), ("POST", "/agents/api/hooks/x".into()),
                   ("POST", "/manifest.webmanifest".into()), ("GET", "/agents/manifest.webmanifest".into()), ("GET", "/agents/icon.svg".into()), ("GET", "/agents/sw.js".into()), ("GET", "/agents/icon-192.png.map".into()), ("GET", "/agents/pictures/".into()),
                   ("GET", "/agents/index.html".into()), ("GET", "/agents/assets/index-x.js".into()), ("GET", "/nothing/here".into()), ("OPTIONS", "/agents/api/settings".into())] {
        assert!(go(&s.base, m, &p, &[]).await.gated(), "{m} {p} is not public");
    }
}

/// The groups of the real table with their real handlers: the app shell, an API route, the WebSockets (the proxy's relay and
/// the hub), `/agents/share`, the content-policy reports.
#[tokio::test]
async fn the_real_handlers_of_every_group_answer_only_with_a_session() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let s = service("enforce").await;
    let c = cookie(TOKEN);
    let nav = [("sec-fetch-site", "none"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")];
    let r = go(&s.base, "GET", "/agents/?section=chat", &nav).await;
    assert_eq!((r.status, r.location(), r.no_store()), (303, "https://box.example/login?next=%2Fagents%2F%3Fsection%3Dchat", true));
    let mut with = nav.to_vec();
    with.push(("cookie", &c));
    let r = go(&s.base, "GET", "/agents/?section=chat", &with).await;
    assert_eq!(r.status, 200);
    assert!(r.text.to_ascii_lowercase().starts_with("<!doctype html"), "{}", r.text);
    assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated());
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &c)]).await.status, 200);
    let addr = s.base.trim_start_matches("http://").to_string();
    for path in ["/agents/api/core/projects/ws/events", "/agents/api/hub"] {
        assert!(tokio_tungstenite::connect_async(format!("ws://{addr}{path}")).await.is_err(), "{path} without a session");
        let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
        req.headers_mut().insert("cookie", c.parse().unwrap());
        drop(tokio_tungstenite::connect_async(req).await.unwrap_or_else(|e| panic!("{path}: {e}")));
    }
    let form = [("content-type", "multipart/form-data; boundary=x")];
    let r = client().post(format!("{}/agents/share", s.base)).header("content-type", form[0].1).body("--x--\r\n").send().await.unwrap();
    assert_eq!(r.status(), 401, "a share without a session");
    let r = client().post(format!("{}/agents/share", s.base)).header("content-type", form[0].1).header("sec-fetch-mode", "navigate").body("--x--\r\n").send().await.unwrap();
    assert_eq!((r.status().as_u16(), r.headers()["location"].to_str().unwrap()), (303, "https://box.example/login?next=%2Fagents%2Fshare"));
    let r = client().post(format!("{}/agents/share", s.base)).header("content-type", form[0].1).header("cookie", &c).body("--x--\r\n").send().await.unwrap();
    assert_eq!((r.status().as_u16(), r.headers()["location"].to_str().unwrap()), (303, "/agents/"), "the share's own answer");
    let r = client().post(format!("{}{}", s.base, crate::csp::REPORT_PATH)).header("content-type", "application/csp-report").body("{}").send().await.unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(go(&s.base, "GET", crate::csp::REPORT_PATH, &[("cookie", &c)]).await.status, 200);
}

/// The files a browser fetches without credentials to install the app are the ones the manifest and the page name.
#[test]
fn the_pwa_files_let_through_are_the_ones_the_app_names() {
    let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/ui"));
    let m: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("public/manifest.webmanifest")).unwrap()).unwrap();
    let mut named: Vec<String> = vec![];
    for i in m["icons"].as_array().unwrap() { named.push(i["src"].as_str().unwrap().to_string()); }
    for s in m["shortcuts"].as_array().unwrap() { for i in s["icons"].as_array().unwrap() { named.push(i["src"].as_str().unwrap().to_string()); } }
    let index = std::fs::read_to_string(dir.join("index.html")).unwrap();
    let mut manifest = vec![];
    for cap in regex::Regex::new(r#"<link[^>]+rel="(icon|apple-touch-icon|manifest)"[^>]*href="([^"]+)""#).unwrap().captures_iter(&index) {
        if &cap[1] == "manifest" { manifest.push(cap[2].to_string()); } else { named.push(cap[2].to_string()); }
    }
    assert_eq!(manifest, ["/manifest.webmanifest"], "the page links the root manifest (main.rs serves it here)");
    assert!(named.len() >= 7, "{named:?}");
    for n in &named { assert!(panelgate::PWA_FILES.contains(&n.as_str()), "{n} is fetched to install the app but is not in panelgate::PWA_FILES"); }
    for f in panelgate::PWA_FILES {
        assert!(named.contains(&f.to_string()), "{f} is public but nothing names it");
        assert!(dir.join("public").join(f.trim_start_matches("/agents/")).is_file(), "{f}: no such file in ui/public");
    }
}

/// main.rs serves every listener through the gate: no listener is made with the loopback marks alone.
#[test]
fn main_puts_every_listener_behind_the_gate() {
    let src = include_str!("main.rs");
    let start = src.find("async fn main() -> Result<()> {").unwrap();
    let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
    for direct in ["loopback::router_for(", "loopback::from_socket(", "loopback::guarded("] { assert!(!body.contains(direct), "main serves a listener without the gate: {direct}"); }
    for gated in ["panelgate::tcp(", "panelgate::tcp_unknown(", "panelgate::socket("] { assert!(body.contains(gated), "{gated}"); }
    assert_eq!(body.matches("axum::serve(").count(), 2, "two places serve: the TCP listeners and the socket");
}

// ---------------------------------------------------------------------------------------------------------------------
// The verdicts, the listeners, the modes

/// `pass`: the handler runs with the session in the `Extension`, the re-issue of the cookie is appended as the core gave it;
/// `login`: 303 to the core's address, `no-store`, nothing else; `refuse`: 401 with the page without `next`, `no-store`.
#[tokio::test]
async fn pass_login_and_refuse_are_applied_exactly() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    s.core.reissue.store(true, Ordering::SeqCst);
    let r = go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await;
    assert_eq!((r.status, r.json()), (200, json!("Some(Session(Session { id: \"s-1\", device_id: \"d-1\", kind: \"passkey\" }))")));
    let set: Vec<&str> = r.headers.get_all("set-cookie").iter().map(|v| v.to_str().unwrap()).collect();
    assert_eq!(set, [format!("{COOKIE}={TOKEN}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000").as_str()]);
    assert!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.headers.get("set-cookie").is_none(), "only when the core gives one");
    let r = go(&e, "GET", "/agents/page?x=1&y=été", &[("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]).await;
    assert_eq!((r.status, r.location(), r.no_store(), r.text.as_str()), (303, "https://box.example/login?next=%2Fagents%2Fpage%3Fx%3D1%26y%3D%25C3%25A9t%25C3%25A9", true, ""));
    let r = go(&e, "GET", "/agents/page", &[("accept", "text/html")]).await;
    assert_eq!((r.status, r.location()), (303, "https://box.example/login?next=%2Fagents%2Fpage"));
    for (m, hs) in [("GET", vec![]), ("POST", vec![("accept", "text/html")]), ("GET", vec![("accept", "application/json"), ("cookie", "__Host-cloudos-session=nope")]), ("GET", vec![("cookie", c.as_str()), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "cors")])] {
        let r = go(&e, m, "/agents/api/whoami", &hs).await;
        assert_eq!((r.status, r.json(), r.no_store()), (401, json!({ "error": "login_required", "login": "https://box.example/login" }), true), "{m} {hs:?}");
        assert!(r.headers.get("set-cookie").is_none());
    }
}

/// A signed answer the gate cannot act on refuses that one request and nothing else: a pass in `enforce` without a session
/// for a route that is not public, an unknown word, a login page that is not `https://`, a re-issue of a value that was
/// not sent or with attributes that are not plain — 503 for the request, never open, and the core is not taken for down
/// (the next request asks again at once).
#[tokio::test]
async fn an_answer_that_cannot_be_acted_on_refuses_that_request_only() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    let session = json!({ "id": "s", "device_id": "d", "kind": "passkey" });
    for a in [json!({ "mode": "enforce", "decision": "pass" }), json!({ "mode": "enforced", "decision": "pass", "session": session }), json!({ "mode": "off", "decision": "maybe" }),
              json!({ "mode": "enforce", "decision": "login", "login_url": "http://box.example/login" }), json!({ "mode": "enforce", "decision": "refuse" }), json!({ "mode": "enforce", "decision": "login", "login_url": "https://box.example/login\nx" }),
              json!({ "mode": "enforce", "decision": "pass", "session": session, "reissue": { "cookie": 1, "attributes": "Path=/; Secure" } }), json!({ "mode": "enforce", "decision": "pass", "session": session, "reissue": { "cookie": 0, "attributes": "Path=/; Secure, other=1" } }),
              json!({ "mode": "enforce", "decision": "pass", "session": session, "reissue": { "cookie": 0, "attributes": "Domain=evil.example" } }), json!("pass"), json!(null)] {
        *s.core.script.lock().unwrap() = Some(a.clone());
        let n = s.core.asks();
        let r = go(&e, "GET", "/agents/api/whoami", &[("cookie", &cookie(TOKEN))]).await;
        assert_eq!((r.status, r.json()["code"].as_str()), (503, Some("login_unchecked")), "{a}: {}", r.text);
        assert_eq!(s.core.asks(), n + 1, "{a}: asked — not taken for down after the last one");
    }
    // the same pass without a session is believed for a public route
    *s.core.script.lock().unwrap() = Some(json!({ "mode": "enforce", "decision": "pass" }));
    assert_eq!(go(&e, "GET", crate::loopback::HEALTH, &[("cookie", &cookie(OTHER))]).await.json(), json!("Some(Stranger)"));
}

/// The install key passes the gate only where loopback.rs marked it (`Came::Keyed`: the loopback port, a loopback name) and
/// then the core is not asked; through the socket and at another TCP address the key opens nothing — those ask, as a
/// keyless request on the loopback port does.
#[tokio::test]
async fn the_key_passes_only_on_the_loopback_port_and_every_listener_asks() {
    let s = service("enforce").await;
    let c = cookie(TOKEN);
    let routes = || crate::routes(s.app.clone());
    // the unix socket
    let sock = s.dir.join("agents.sock");
    let ul = tokio::net::UnixListener::bind(&sock).unwrap();
    let r = panelgate::socket(routes(), &s.app, &s.gate);
    tokio::spawn(async move { axum::serve(ul, r).await.unwrap(); });
    let n = s.core.asks();
    assert!(over_socket(&sock, "GET /agents/api/settings HTTP/1.1\r\nHost: box.example\r\nConnection: close\r\n\r\n").await.starts_with("HTTP/1.1 401"));
    assert!(over_socket(&sock, &format!("GET /agents/api/settings HTTP/1.1\r\nHost: box.example\r\nx-cloudos-internal: {TEST_KEY}\r\nConnection: close\r\n\r\n")).await.starts_with("HTTP/1.1 401"), "the key opens nothing on the socket");
    assert!(over_socket(&sock, &format!("GET /agents/api/settings HTTP/1.1\r\nHost: box.example\r\nCookie: {c}\r\nConnection: close\r\n\r\n")).await.starts_with("HTTP/1.1 200"));
    assert_eq!(s.core.asks(), n + 3);
    // the loopback port: the key passes without a question; without it — asked (the loopback check itself in `report`)
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = l.local_addr().unwrap();
    let r = panelgate::tcp(routes(), &s.app, &s.gate, local);
    tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
    let lo = format!("http://{local}");
    // (the pass of the socket's request with the cookie is not reused here)
    s.gate.advance(FRESH);
    let n = s.core.asks();
    assert_eq!(go(&lo, "GET", "/agents/api/settings", &[("x-cloudos-internal", TEST_KEY)]).await.status, 200);
    assert_eq!(go(&lo, "GET", "/agents/", &[("x-cloudos-internal", TEST_KEY)]).await.status, 200);
    assert_eq!(s.core.asks(), n, "a host service with the key is not asked about");
    assert!(go(&lo, "GET", "/agents/api/settings", &[]).await.gated());
    assert!(go(&lo, "GET", "/agents/api/settings", &[("x-cloudos-internal", &"0".repeat(64))]).await.gated());
    assert!(go(&lo, "GET", "/agents/", &[("x-cloudos-internal", TEST_KEY), ("host", "rebound.example")]).await.gated(), "a foreign name is keyless whatever it shows");
    assert_eq!(go(&lo, "GET", "/agents/api/settings", &[("cookie", &c)]).await.status, 200);
    assert_eq!(s.core.asks(), n + 4);
    // the health route without the key on the loopback port: public — a stranger's
    assert_eq!(go(&lo, "GET", crate::loopback::HEALTH, &[]).await.json(), json!({ "ok": true, "login": "required" }));
    // another address (the docker bridge of an old edge): marked as the socket's — asked, the key opens nothing
    let bridge = serve(panelgate::tcp(routes(), &s.app, &s.gate, "172.17.0.1:7300".parse().unwrap())).await;
    assert!(go(&bridge, "GET", "/agents/api/settings", &[("x-cloudos-internal", TEST_KEY)]).await.gated());
    assert_eq!(go(&bridge, "GET", "/agents/api/settings", &[("cookie", &c)]).await.status, 200);
    // the router of a listener whose address cannot be told: as the loopback port
    let unknown = serve(panelgate::tcp_unknown(routes(), &s.app, &s.gate)).await;
    assert_eq!(go(&unknown, "GET", "/agents/api/settings", &[("x-cloudos-internal", TEST_KEY)]).await.status, 200);
    assert!(go(&unknown, "GET", "/agents/api/settings", &[]).await.gated());
}

/// A raw HTTP/1.1 exchange over the unix socket at `path`.
async fn over_socket(path: &std::path::Path, req: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::UnixStream::connect(path).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

/// While the core says the login is `off`, the gate does not ask per request: once, then not for 2 s, whatever the facts;
/// whoever comes is the owner, as before the login.
#[tokio::test]
async fn the_login_off_is_remembered_for_2_s_and_not_asked_per_request() {
    let s = service("off").await;
    let e = echo(&s).await;
    for (i, hs) in [vec![], vec![("cookie", "__Host-cloudos-session=junk")], vec![("sec-fetch-site", "cross-site")], vec![("cookie", "a=1")]].iter().enumerate() {
        let r = go(&e, if i % 2 == 0 { "GET" } else { "POST" }, "/agents/api/whoami", hs).await;
        assert_eq!((r.status, r.json()), (200, json!("Some(Open)")), "{hs:?}");
    }
    assert_eq!(s.core.asks(), 1);
    s.gate.advance(FRESH - Duration::from_millis(10));
    go(&e, "GET", "/agents/api/whoami", &[]).await;
    assert_eq!(s.core.asks(), 1, "still within 2 s");
    s.gate.advance(Duration::from_millis(10));
    go(&e, "GET", "/agents/api/whoami", &[]).await;
    assert_eq!(s.core.asks(), 2, "asked again after 2 s");
    // the health route answers in full: the owner, as before
    assert!(go(&s.base, "GET", crate::loopback::HEALTH, &[]).await.json()["features"].is_array());
    // the login turned on: within 2 s every request asks again and is refused
    s.core.set_mode("enforce");
    s.gate.advance(FRESH);
    assert!(go(&e, "GET", "/agents/api/whoami", &[]).await.gated());
}

/// `report`: a request without a session passes — the core counts it — and the handler knows it as such; with a session it
/// is the session; the health route answers in full, as the core's status does in `report` — from the mode the gate knows,
/// without asking.
#[tokio::test]
async fn report_lets_through_without_a_session_and_the_core_counts() {
    let s = service("report").await;
    let e = echo(&s).await;
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[]).await.json(), json!("Some(Report)"));
    assert_eq!(go(&e, "POST", "/agents/api/whoami", &[("cookie", &cookie(OTHER))]).await.json(), json!("Some(Report)"));
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &cookie(TOKEN))]).await.json(), json!("Some(Session(Session { id: \"s-1\", device_id: \"d-1\", kind: \"passkey\" }))"));
    assert!(go(&s.base, "GET", crate::loopback::HEALTH, &[]).await.json()["features"].is_array());
    let asked: Vec<Value> = s.core.seen.lock().unwrap().iter().filter(|x| x.what.starts_with("POST /api/internal/auth/gate")).map(|x| serde_json::from_str(&x.body).unwrap()).collect();
    assert_eq!(asked.iter().map(|f| (f["method"].as_str().unwrap(), f["path"].as_str().unwrap(), f["cookies"].as_array().unwrap().len(), f["public"].as_bool().unwrap())).collect::<Vec<_>>(),
        [("GET", "/agents/api/whoami", 0, false), ("POST", "/agents/api/whoami", 1, false), ("GET", "/agents/api/whoami", 1, false)]);
}

// ---------------------------------------------------------------------------------------------------------------------
// The memory

/// A pass is reused for at most 2 s for the same facts; other facts (another method, another set of cookies, the
/// `Sec-Fetch-*` words) are asked about; a session revoked at the core stops passing within 2 s.
#[tokio::test]
async fn a_pass_is_reused_for_2_s_and_a_revoked_session_stops_passing_within_2_s() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    for _ in 0..5 { assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200); }
    assert_eq!(s.core.asks(), 1);
    // the same set of values in another order, with another cookie between: the same facts
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &format!("x=1; {c}"))]).await.status, 200);
    assert_eq!(s.core.asks(), 1);
    // other facts
    go(&e, "POST", "/agents/api/whoami", &[("cookie", &c)]).await;
    go(&e, "GET", "/agents/api/whoami", &[("cookie", &format!("{c}; {}", cookie(OTHER)))]).await;
    go(&e, "GET", "/agents/api/whoami", &[("cookie", &c), ("sec-fetch-site", "same-origin")]).await;
    assert_eq!(s.core.asks(), 4);
    // revoked at the core: the remembered pass holds less than 2 s, then the core is asked and refuses
    s.core.revoke(TOKEN);
    s.gate.advance(FRESH - Duration::from_millis(10));
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200, "the pass of under 2 s ago");
    s.gate.advance(Duration::from_millis(10));
    assert!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.gated(), "2 s later: asked, refused");
    assert_eq!(s.core.asks(), 5);
    // a refusal is never reused: the next request asks again
    assert!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.gated());
    assert_eq!(s.core.asks(), 6);
}

/// The core restarts: a pass it gave for the same facts within 60 s keeps working — and only that; past 60 s, or for any
/// other facts, the request gets 503 (JSON for the API, a page otherwise), a public route passes as a stranger's. The core
/// back: asked again at once.
#[tokio::test]
async fn the_grace_of_60_s_while_the_core_is_down_and_its_end() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200);
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    let r = go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await;
    assert_eq!((r.status, r.json()), (200, json!("Some(Session(Session { id: \"s-1\", device_id: \"d-1\", kind: \"passkey\" }))")), "within the grace");
    // other facts: nothing recent stands for them
    let r = go(&e, "GET", "/agents/api/whoami", &[]).await;
    assert_eq!((r.status, r.json()["error"].as_str(), r.json()["code"].as_str(), r.no_store()), (503, Some(panelgate::UNKNOWN_TEXT.now()), Some("login_unknown"), true));
    let r = go(&e, "GET", "/agents/page", &[("cookie", &cookie(OTHER)), ("sec-fetch-mode", "navigate")]).await;
    assert_eq!(r.status, 503);
    assert!(r.headers["content-type"].to_str().unwrap().starts_with("text/html") && r.text.contains(panelgate::UNKNOWN_TEXT.now()), "{}", r.text);
    assert_eq!(go(&e, "GET", crate::loopback::HEALTH, &[]).await.json(), json!("Some(Stranger)"), "a public route passes, as a stranger's");
    assert_eq!(go(&s.base, "GET", crate::loopback::HEALTH, &[]).await.json(), json!({ "ok": true, "login": "required" }));
    // up to the end of the 60 s since the pass — then 503
    s.gate.advance(GRACE - FRESH - Duration::from_millis(10));
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200, "just under 60 s");
    s.gate.advance(Duration::from_millis(10));
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 503, "60 s: the grace is over");
    // the core back
    s.core.down.store(false, Ordering::SeqCst);
    s.gate.advance(Duration::from_secs(1));
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200);
    assert!(go(&e, "GET", "/agents/api/whoami", &[]).await.gated());
}

/// A core that never answered (it does not listen at all) and nothing known: everything but the public routes is refused —
/// whatever the request shows. The `off` the core last gave keeps the service open for as long as the core does not answer
/// — as before the login (before it, for 60 s only).
#[tokio::test]
async fn unknown_refuses_and_the_last_off_holds_while_the_core_does_not_answer() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed = l.local_addr().unwrap();
    drop(l);
    let (app, dir) = crate::ids::tests::app_at(format!("http://{closed}"));
    give_key(&app, &dir, TEST_KEY);
    let gate = Arc::new(Gate::default());
    let base = serve(panelgate::socket(crate::routes(app.clone()), &app, &gate)).await;
    let c = cookie(TOKEN);
    for (m, p, hs) in [("GET", "/agents/", vec![("sec-fetch-mode", "navigate")]), ("GET", "/agents/api/settings", vec![("cookie", c.as_str())]), ("POST", "/agents/share", vec![]), ("GET", "/agents/api/core/status", vec![])] {
        assert_eq!(go(&base, m, p, &hs).await.status, 503, "{m} {p}");
    }
    assert_eq!(go(&base, "GET", crate::loopback::HEALTH, &[]).await.json(), json!({ "ok": true, "login": "required" }));
    let _ = std::fs::remove_dir_all(dir);
    // the core said `off`, then went away
    let s = service("off").await;
    let e = echo(&s).await;
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[]).await.json(), json!("Some(Open)"));
    s.core.down.store(true, Ordering::SeqCst);
    for after in [GRACE - Duration::from_millis(10), Duration::from_secs(10), Duration::from_secs(600)] {
        s.gate.advance(after);
        assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", "x=1")]).await.json(), json!("Some(Open)"), "{after:?} more with the core down");
        assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    }
}

/// The memory is bounded however many sessions come (only a pass with a session is remembered); the key of a decision is
/// a hash — the same for the same set in any order, never the value in it.
#[tokio::test]
async fn the_memory_is_bounded_and_keeps_no_cookie_in_clear() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    s.core.live.lock().unwrap().extend((0..CACHE_MAX + 40).map(|i| (format!("made-up-{i:05}"), format!("s-{i}"))));
    for i in 0..CACHE_MAX + 40 {
        // a millisecond apart: the oldest is the first
        s.gate.advance(Duration::from_millis(1));
        let r = go(&e, "GET", "/agents/api/whoami", &[("cookie", &cookie(&format!("made-up-{i:05}")))]).await;
        assert_eq!(r.status, 200);
        assert!(s.gate.kept() <= CACHE_MAX);
    }
    assert_eq!(s.gate.kept(), CACHE_MAX);
    // the oldest went: the first value is asked about again, the last one is not
    let n = s.core.asks();
    go(&e, "GET", "/agents/api/whoami", &[("cookie", &cookie(&format!("made-up-{:05}", CACHE_MAX + 39)))]).await;
    assert_eq!(s.core.asks(), n);
    go(&e, "GET", "/agents/api/whoami", &[("cookie", &cookie("made-up-00000"))]).await;
    assert_eq!(s.core.asks(), n + 1);
    let facts = |c: &str| { let mut h = HeaderMap::new(); h.insert("cookie", c.parse().unwrap()); panelgate::Facts::of(&axum::http::Method::GET, &h, &"/agents/".parse().unwrap(), false) };
    let (a, b) = (facts(&format!("{}; {}", cookie(TOKEN), cookie(OTHER))), facts(&format!("{}; x=1; {}", cookie(OTHER), cookie(TOKEN))));
    assert_eq!(a.key(), b.key(), "a set: the order does not matter");
    assert_ne!(a.key(), facts(&cookie(TOKEN)).key());
    for k in [a.key(), b.key()] { assert!(!k.windows(8).any(|w| TOKEN.as_bytes().windows(8).any(|t| t == w))); }
    assert!(!format!("{a:?}").contains(TOKEN) && format!("{a:?}").contains("cookies: 2"), "{a:?}");
}

/// A WebSocket handshake as Chromium sends it — the cookie and `Origin`, no `Sec-Fetch-*` — reaches the core with its facts
/// complete, and the core's rule for such a request (only the request's own origin rides on the cookie) refuses one from
/// another port; two requests that differ in `Origin` or in `Host` never share a remembered decision.
#[tokio::test]
async fn a_websocket_handshake_reaches_the_core_with_its_origin_and_host() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let s = service("enforce").await;
    let addr = s.base.trim_start_matches("http://").to_string();
    let mut req = format!("ws://{addr}/agents/api/core/projects/ws/sessions/s1/ws?since=3").into_client_request().unwrap();
    req.headers_mut().insert("cookie", cookie(TOKEN).parse().unwrap());
    req.headers_mut().insert("origin", "https://box.example:8452".parse().unwrap());
    // from another port of the host: refused (the fake core decides as the real one)
    assert!(tokio_tungstenite::connect_async(req).await.is_err());
    let asked: Vec<Value> = s.core.seen.lock().unwrap().iter().filter(|x| x.what == "POST /api/internal/auth/gate").map(|x| serde_json::from_str(&x.body).unwrap()).collect();
    assert_eq!(asked, [json!({ "method": "GET", "path": "/agents/api/core/projects/ws/sessions/s1/ws", "query": "since=3", "cookies": [hashed(TOKEN)], "sec_fetch_site": null, "sec_fetch_mode": null, "sec_fetch_dest": null,
                                "accept": null, "origin": "https://box.example:8452", "host": addr, "public": false })]);
    // the request's own origin, twice: the second is remembered; another `Origin` and `Host`, no `Origin` — each asked
    // about; another port's `Origin` for the same `Host` — asked and refused (a refusal is never remembered)
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    for (hs, status) in [(vec![("origin", "https://box.example"), ("host", "box.example")], 200), (vec![("origin", "https://box.example"), ("host", "box.example")], 200), (vec![("origin", "https://box.example:8445"), ("host", "box.example:8445")], 200), (vec![], 200), (vec![("origin", "https://box.example:8452"), ("host", "box.example")], 401)] {
        let mut all = hs.clone();
        all.push(("cookie", &c));
        assert_eq!(go(&e, "GET", "/agents/api/whoami", &all).await.status, status, "{hs:?}");
    }
    assert_eq!(s.core.asks(), 1 + 4);
}

// ---------------------------------------------------------------------------------------------------------------------
// The cookie and the token

/// Nothing leaves with the cookie: whatever a browser sends — the session cookie, an authorization, its own key, its marks —
/// the core sees only the facts of the gate's question (the hashes of the cookie's values, never a value, and no install
/// key) and the few headers the proxy passes on, over HTTP and over a WebSocket; the voice provider sees the audio and its
/// own key; a share stays in the service. No request anywhere carries a token.
#[tokio::test]
async fn nothing_leaves_with_the_cookie() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let s = service("enforce").await;
    // a voice provider that writes down what it gets, at the address of the fake core's fallback (it answers `text`)
    s.app.store.put_kv("voice", &json!({ "provider": "elevenlabs", "elevenlabs": { "key": "k-invented-voice-1234", "base": s.app.cloudd } })).unwrap();
    let c = format!("{}; theme=dark; {}", cookie(TOKEN), cookie(OTHER));
    let browser: Vec<(&str, &str)> = vec![("cookie", &c), ("authorization", "Bearer browser-own"), ("x-cloudos-internal", "b-browser-key"), ("origin", "https://box.example"), ("referer", "https://box.example/agents/"), ("sec-fetch-site", "same-origin"), ("sec-fetch-mode", "cors"), ("x-desktop-presence", "visible")];
    let mut r = client().get(format!("{}/agents/api/core/projects/ws/fs/file?path=a.md", s.base));
    for (k, v) in &browser { r = r.header(*k, *v); }
    assert_eq!(r.send().await.unwrap().status(), 200);
    let mut r = client().post(format!("{}/agents/api/core/projects/ws/sessions/s1/prompt", s.base)).json(&json!({ "content": "x" }));
    for (k, v) in &browser { r = r.header(*k, *v); }
    assert_eq!(r.send().await.unwrap().status(), 200);
    let mut r = client().post(format!("{}/agents/api/voice/transcribe", s.base)).header("content-type", "audio/webm").body("OPUS-invented");
    for (k, v) in &browser { r = r.header(*k, *v); }
    let r = r.send().await.unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap_or_default());
    let mut r = client().post(format!("{}/agents/share", s.base)).header("content-type", "multipart/form-data; boundary=x").body("--x\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nshared\r\n--x--\r\n");
    for (k, v) in &browser { r = r.header(*k, *v); }
    assert_eq!(r.send().await.unwrap().status(), 303);
    let addr = s.base.trim_start_matches("http://").to_string();
    let mut req = format!("ws://{addr}/agents/api/core/projects/ws/sessions/s1/ws").into_client_request().unwrap();
    for (k, v) in &browser { req.headers_mut().insert(*k, v.parse().unwrap()); }
    drop(tokio_tungstenite::connect_async(req).await.unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let seen = s.core.seen.lock().unwrap().clone();
    let what: Vec<&str> = seen.iter().map(|x| x.what.split('?').next().unwrap()).collect();
    for want in ["POST /api/internal/auth/gate", "GET /api/projects/ws/fs/file", "POST /api/projects/ws/sessions/s1/prompt", "POST /v1/speech-to-text", "GET /api/projects/ws/sessions/s1/ws"] { assert!(what.contains(&want), "{want} in {what:?}"); }
    let browsers_own = ["cookie", "authorization", "origin", "referer", "sec-fetch-site", "sec-fetch-mode", "sec-fetch-dest"];
    for x in &seen {
        for (k, v) in &x.headers {
            assert!(!browsers_own.contains(&k.as_str()), "{}: the browser's {k} went along", x.what);
            for t in [TOKEN, OTHER, "browser-own", "b-browser-key"] { assert!(!v.contains(t), "{}: a header carries what the browser sent", x.what); }
            if k == "x-cloudos-internal" { assert_eq!(v, TEST_KEY, "{}: only the service's own key", x.what); }
        }
        for t in [TOKEN, OTHER] {
            assert!(!x.what.contains(t), "{}: in the address", x.what);
            assert!(!x.body.contains(t), "{}: a token in the body", x.what);
        }
        if x.what == "POST /v1/speech-to-text" { assert!(x.headers.iter().any(|(k, v)| k == "xi-api-key" && v == "k-invented-voice-1234")); }
    }
    // the proxy's own HTTP requests carry nothing but the listed headers (and what the client adds itself)
    for x in seen.iter().filter(|x| x.what.starts_with("GET /api/projects/ws/fs") || x.what.starts_with("POST /api/projects/ws/sessions")) {
        let names: std::collections::BTreeSet<&str> = x.headers.iter().map(|(k, _)| k.as_str()).collect();
        assert!(names.iter().all(|n| ["content-type", "accept", "x-desktop-presence", "content-disposition", "x-cloudos-internal", "host", "content-length"].contains(n)), "{}: {names:?}", x.what);
    }
    // the gate's question: JSON, its MAC, no key and no browser mark; the cookie as the hashes of its values
    let questions: Vec<&Seen> = seen.iter().filter(|x| x.what == "POST /api/internal/auth/gate").collect();
    assert!(!questions.is_empty());
    for x in questions {
        let names: std::collections::BTreeSet<&str> = x.headers.iter().map(|(k, _)| k.as_str()).collect();
        assert!(names.iter().all(|n| ["content-type", "accept", "host", "content-length", "x-cloudos-gate-nonce", "x-cloudos-gate-time", "x-cloudos-gate-mac"].contains(n)), "{names:?}");
        assert!(names.contains("x-cloudos-gate-mac") && !names.contains("x-cloudos-internal"));
        assert_eq!(serde_json::from_str::<Value>(&x.body).unwrap()["cookies"], json!([hashed(TOKEN), hashed(OTHER)]));
    }
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Captured {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend_from_slice(b); Ok(b.len()) }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// Every log line at TRACE captured over a round — a pass with the re-issue, a refusal, a login, the core gone (the grace,
/// the 503), an answer that cannot be acted on, the core back — and every `Debug` of the gate's types: the token is in none.
#[tokio::test]
async fn the_token_is_in_no_log_and_no_debug() {
    // as cloudd's login tests: a second, silent subscriber makes tracing ask every thread whether anybody listens
    let _silent = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let buf = Captured::default();
    let w = buf.clone();
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(move || w.clone()).finish();
    let _guard = tracing::subscriber::set_default(sub);
    let s = service("enforce").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    s.core.reissue.store(true, Ordering::SeqCst);
    let mut bodies = vec![];
    for (m, p, hs) in [("GET", "/agents/api/whoami", vec![("cookie", c.as_str())]), ("GET", "/agents/page", vec![("cookie", c.as_str()), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "iframe")]), ("POST", "/agents/api/whoami", vec![("cookie", c.as_str()), ("sec-fetch-site", "same-site")])] {
        bodies.push(go(&e, m, p, &hs).await.text);
    }
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    bodies.push(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.text);
    bodies.push(go(&e, "PUT", "/agents/api/whoami", &[("cookie", &c)]).await.text);
    s.gate.advance(GRACE);
    bodies.push(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.text);
    s.core.down.store(false, Ordering::SeqCst);
    *s.core.script.lock().unwrap() = Some(json!({ "mode": "enforce", "decision": "pass", "session": { "id": "s", "device_id": "d", "kind": "passkey" }, "reissue": { "cookie": 3, "attributes": format!("Path=/; {TOKEN}") } }));
    s.gate.advance(FRESH);
    bodies.push(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.text);
    *s.core.script.lock().unwrap() = None;
    s.gate.advance(Duration::from_secs(1));
    bodies.push(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &c)]).await.text);
    let mut h = HeaderMap::new();
    h.insert("cookie", c.parse().unwrap());
    let f = panelgate::Facts::of(&axum::http::Method::GET, &h, &"/agents/".parse().unwrap(), false);
    let debug = format!("{f:?} {:?}", Who::Session(panelgate::Session { id: "s-1".into(), device_id: "d-1".into(), kind: "passkey".into() }));
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("panel sign-in: the core did not answer") && log.contains("answers the questions about the sign-in again"), "the capture works: {}", log.chars().take(400).collect::<String>());
    assert!(!log.contains(TOKEN), "the log carries the token");
    assert!(!debug.contains(TOKEN), "a Debug carries the token: {debug}");
    assert!(!bodies.iter().any(|b| b.contains(TOKEN)), "an answer's body carries the token");
}

/// The health route tells a stranger only that the service is alive while the login is on (the probes); the owner — with a
/// session, or with the login off or in `report` — hears all of it.
#[tokio::test]
async fn the_health_route_tells_a_stranger_only_that_it_is_alive() {
    let s = service("enforce").await;
    let r = go(&s.base, "GET", crate::loopback::HEALTH, &[]).await;
    assert_eq!((r.status, r.json()), (200, json!({ "ok": true, "login": "required" })));
    let full = go(&s.base, "GET", crate::loopback::HEALTH, &[("cookie", &cookie(TOKEN))]).await.json();
    assert_eq!((full["ok"].as_bool(), full["version"].as_str(), full["features"].is_array(), full["loopback"]["mode"].as_str()), (Some(true), Some(crate::VERSION), true, Some("report")), "{full}");
    let n = s.core.seen.lock().unwrap().iter().filter(|x| x.what.starts_with("GET /api/status")).count();
    for _ in 0..3 { go(&s.base, "GET", crate::loopback::HEALTH, &[]).await; }
    assert_eq!(s.core.seen.lock().unwrap().iter().filter(|x| x.what.starts_with("GET /api/status")).count(), n, "a stranger does not make the service call the core's status");
}

// ---------------------------------------------------------------------------------------------------------------------
// The panel login: what a stranger sends to a public route is bounded; the re-issued cookie never rides on an answer a
// shared cache keeps

/// A raw request on the service's listener: the status line of its answer, or what happened instead within 5 s.
async fn status_line(base: &str, head: &str, body: &[u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(base.trim_start_matches("http://")).await.unwrap();
    s.write_all(head.as_bytes()).await.unwrap();
    let _ = s.write_all(body).await;
    let mut buf = vec![0u8; 4096];
    match tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string(),
        Ok(_) => "closed".into(),
        Err(_) => "no answer in 5 s".into(),
    }
}

/// A routine's webhook is public and its secret is in the path: a caller without a session — whoever knows or guesses the
/// address — sends at most 64 KB. A declared length above it is refused before anything is read (the request below sends no
/// body at all: a service that waited for it would not answer). The token is looked at before the body: to an unknown token
/// a body that never ends is answered at once, unread (not 413 after 64 KB were read); to a known one it is read no further
/// than the limit; a small body reaches the handler.
#[tokio::test]
async fn a_strangers_body_to_a_public_route_is_bounded_and_the_webhooks_token_comes_first() {
    let s = service("enforce").await;
    let known = format!("rt_{}", "cd34".repeat(8));
    s.app.store.put_kv("routines", &json!([{ "id": "rt_1", "name": "hook", "agent": "ag_none", "prompt": "x", "trigger": { "kind": "webhook" }, "token": known, "enabled": true }])).unwrap();
    let host = s.base.trim_start_matches("http://").to_string();
    for token in [format!("rt_{}", "ab12".repeat(8)), known.clone()] {
        let path = format!("/agents/api/hooks/{token}");
        let declared = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", 100 * 1024);
        assert_eq!(status_line(&s.base, &declared, b"").await, "HTTP/1.1 413 Payload Too Large", "{token}");
    }
    let chunked = |token: &str| format!("POST /agents/api/hooks/{token} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n");
    let chunk = [format!("{:x}\r\n", 48 * 1024).into_bytes(), vec![b' '; 48 * 1024], b"\r\n".to_vec()].concat();
    let endless = [chunk.clone(), chunk].concat();
    assert_eq!(status_line(&s.base, &chunked(&format!("rt_{}", "ab12".repeat(8))), &endless).await, "HTTP/1.1 404 Not Found", "an unknown token: answered without the body");
    assert_eq!(status_line(&s.base, &chunked(&known), &endless).await, "HTTP/1.1 413 Payload Too Large", "a known token: the body stops at 64 KB");
    // a small body: the handler answers (no such routine; for the known one — past the token, what the routine says)
    let r = client().post(format!("{}/agents/api/hooks/rt_{}", s.base, "ab12".repeat(8))).body(vec![b'{', b'}']).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 404, "{}", r.text().await.unwrap_or_default());
    let r = client().post(format!("{}/agents/api/hooks/{known}", s.base)).body(vec![b'{', b'}']).send().await.unwrap();
    assert_ne!(r.status().as_u16(), 413);
    assert_ne!(r.json::<Value>().await.unwrap_or(Value::Null)["error"], "webhook not found");
}

/// The sliding re-issue of the session cookie (the core hands it with a `pass`) is set only on an answer no shared cache
/// keeps — never on an immutable asset — and the next answer that is not cacheable carries it.
#[tokio::test]
async fn the_reissued_cookie_is_not_set_on_an_answer_a_shared_cache_keeps() {
    let s = service("enforce").await;
    let r = axum::Router::new()
        .route("/agents/assets/app.js", axum::routing::get(|| async { ([(axum::http::header::CACHE_CONTROL, "public, max-age=31536000, immutable")], "js") }))
        .route("/agents/page", axum::routing::get(|| async { ([(axum::http::header::CACHE_CONTROL, "no-cache")], "page") }))
        .route("/agents/api/x", axum::routing::get(|| async { axum::Json(json!({ "ok": true })) }))
        .route("/agents/api/private", axum::routing::get(|| async { ([(axum::http::header::CACHE_CONTROL, "private, max-age=60")], "mine") }));
    let base = serve(panelgate::socket(r, &s.app, &s.gate)).await;
    let c = cookie(TOKEN);
    let hs = [("cookie", c.as_str()), ("sec-fetch-site", "same-origin")];
    for (path, set) in [("/agents/assets/app.js", false), ("/agents/page", false), ("/agents/api/x", true), ("/agents/api/private", true)] {
        s.core.reissue.store(true, Ordering::SeqCst);
        s.gate.advance(FRESH + Duration::from_millis(1));
        let got = go(&base, "GET", path, &hs).await;
        assert_eq!(got.status, 200, "{path}");
        assert_eq!(got.headers.get("set-cookie").is_some(), set, "{path}");
    }
}


/// A raw HTTP/1.1 request (any bytes) on a listener: the status line of its answer.
async fn raw(base: &str, req: &[u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(base.trim_start_matches("http://")).await.unwrap();
    s.write_all(req).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).lines().next().unwrap_or("").to_string()
}

/// A GET of `path` with the header lines `extra` (raw bytes: what reqwest will not send), and the connection closed.
fn raw_get(method: &str, path: &str, extra: &[u8]) -> Vec<u8> { [format!("{method} {path} HTTP/1.1\r\nHost: box.example\r\nConnection: close\r\n").into_bytes(), extra.to_vec(), b"\r\n".to_vec()].concat() }

/// The facts are made in one place, to the core's own limits in bytes on a character's edge; a header the core only
/// compares with fixed ASCII words (or an origin) that is not visible ASCII is sent as absent; a path the core cannot judge
/// is not sent at all. Whatever comes, what is sent fits the core's checks.
#[test]
fn facts_are_made_to_the_cores_own_limits() {
    let facts = |m: &str, target: &str, hs: &[(&str, &[u8])]| {
        let mut h = HeaderMap::new();
        for (k, v) in hs { h.append(axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), axum::http::HeaderValue::from_bytes(v).unwrap()); }
        panelgate::Facts::of(&axum::http::Method::from_bytes(m.as_bytes()).unwrap(), &h, &target.parse().unwrap(), false)
    };
    let sent = |f: &panelgate::Facts| serde_json::from_slice::<Value>(&f.body()).unwrap();
    let ff = vec![0xFFu8; 22];
    let long_word = "a".repeat(200);
    let accented = "é".repeat(40);
    let f = facts("GET", "/agents/api/settings", &[("sec-fetch-site", &ff), ("sec-fetch-mode", long_word.as_bytes()), ("sec-fetch-dest", accented.as_bytes()), ("origin", "https://é.example".as_bytes()), ("accept", &[b'a', 0x80])]);
    let v = sent(&f);
    assert_eq!((v["sec_fetch_site"].clone(), v["sec_fetch_mode"].as_str().map(str::len), v["sec_fetch_dest"].clone(), v["origin"].clone(), v["accept"].clone()), (Value::Null, Some(64), Value::Null, Value::Null, Value::Null), "{v}");
    let path = format!("/agents/{}", "p".repeat(9000));
    let v = sent(&facts(&"X".repeat(100), &format!("{path}?{}", "q".repeat(9000)), &[("host", "h".repeat(9000).as_bytes()), ("origin", format!("https://{}", "o".repeat(9000)).as_bytes())]));
    assert_eq!([&v["method"], &v["path"], &v["query"], &v["host"], &v["origin"]].map(|x| x.as_str().unwrap().len()), [64, 8192, 8192, 8192, 8192]);
    // what the fake core checks as the real one does
    for f in [facts("GET", "/agents/", &[("sec-fetch-site", &ff)]), facts(&"M".repeat(300), &path, &[("cookie", (0..12).map(|i| format!("{COOKIE}=v{i}")).collect::<Vec<_>>().join("; ").as_bytes())])] {
        let v = sent(&f);
        assert!(Core::fits(&v), "{v}");
        assert!(v["cookies"].as_array().unwrap().len() <= 8);
    }
    // `OPTIONS *` and `CONNECT host:port`: not a path the core can judge
    assert!(!facts("OPTIONS", "*", &[]).judgeable());
    assert!(!facts("CONNECT", "box.example:443", &[]).judgeable());
    assert!(facts("GET", "/", &[]).judgeable());
}

/// A stranger's hostile requests — headers of bytes that are not text, words and texts over the core's limits, nine cookies,
/// a method of 100 characters, `OPTIONS *`, `CONNECT` — never make the core answer 400 and never make the gate take the core
/// for down: after each, the owner's next request with new facts is asked about at once and passes. A 4xx the core does give
/// refuses that one request and leaves everybody else's alone.
#[tokio::test]
async fn a_strangers_hostile_requests_leave_the_owner_alone() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    let nine = (0..9).map(|i| format!("{COOKIE}=v{i}")).collect::<Vec<_>>().join("; ");
    let hostile: Vec<(String, Vec<u8>)> = vec![
        ("Sec-Fetch-Site of 22 bytes 0xFF".into(), raw_get("GET", "/agents/api/settings", &[b"Sec-Fetch-Site: ".to_vec(), vec![0xFF; 22], b"\r\n".to_vec()].concat())),
        ("the same to the health route".into(), raw_get("GET", crate::loopback::HEALTH, &[b"Sec-Fetch-Site: ".to_vec(), vec![0xFF; 22], b"\r\n".to_vec()].concat())),
        ("a Sec-Fetch-Mode of 200 bytes".into(), raw_get("GET", "/agents/api/settings", format!("Sec-Fetch-Mode: {}\r\n", "a".repeat(200)).as_bytes())),
        ("an Origin with UTF-8".into(), raw_get("GET", "/agents/api/settings", "Origin: https://é.example\r\n".as_bytes())),
        ("a path of 9000 bytes".into(), raw_get("GET", &format!("/agents/api/{}", "x".repeat(9000)), b"")),
        ("a query of 9000 bytes".into(), raw_get("GET", &format!("/agents/api/settings?{}", "q".repeat(9000)), b"")),
        ("nine cookies of ours".into(), raw_get("GET", "/agents/api/settings", format!("Cookie: {nine}\r\n").as_bytes())),
        ("a method of 100 characters".into(), raw_get(&"X".repeat(100), "/agents/api/settings", b"")),
        ("OPTIONS *".into(), raw_get("OPTIONS", "*", b"")),
        ("CONNECT".into(), b"CONNECT box.example:443 HTTP/1.1\r\nHost: box.example:443\r\nConnection: close\r\n\r\n".to_vec()),
    ];
    for (i, (what, req)) in hostile.iter().enumerate() {
        let line = raw(&s.base, req).await;
        assert!(!line.contains(" 503 "), "{what}: {line}");
        s.gate.advance(FRESH);
        let n = s.core.asks();
        // the owner's request with facts not asked about before (another method each time is not needed: the memory is past)
        let r = go(&e, if i % 2 == 0 { "GET" } else { "POST" }, "/agents/api/whoami", &[("cookie", &c), ("sec-fetch-site", "same-origin")]).await;
        assert_eq!((r.status, s.core.asks()), (200, n + 1), "{what}: the owner asked about at once and let in");
    }
    assert_eq!(s.core.bad(), 0, "the core never answered 400");
    assert_eq!(raw(&s.base, &raw_get("OPTIONS", "*", b"")).await, "HTTP/1.1 401 Unauthorized", "refused here, nothing asked");
    // a core that answers 400 to a stranger's facts: that request is refused, nobody else's changes
    s.core.refuse_strangers.store(true, Ordering::SeqCst);
    let r = go(&e, "GET", "/agents/api/whoami", &[]).await;
    assert_eq!((r.status, r.json()["code"].as_str()), (503, Some("login_unchecked")));
    let n = s.core.asks();
    assert_eq!(go(&e, "PUT", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200);
    assert_eq!(s.core.asks(), n + 1, "the owner is asked about at once: the 400 did not mark the core down");
    // the stranger keeps at it; the owner's session is revoked at the core — it stops within 2 s, not on a grace
    s.core.revoke(TOKEN);
    for _ in 0..3 { go(&e, "GET", "/agents/api/whoami", &[]).await; }
    s.gate.advance(FRESH);
    assert!(go(&e, "PUT", "/agents/api/whoami", &[("cookie", &c)]).await.gated(), "a revoked session stops within 2 s");
}

/// For every kind of long-lived connection the service has — the proxy's WebSocket to the core, the hub, the voice stream,
/// an event stream — one let in on a session while the login is enforced is tied to it and ends when the core stops passing
/// that session.
#[tokio::test]
async fn every_kind_of_long_lived_connection_ends_with_its_session() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let s = service_with("enforce", |_| Gate::frozen().watching_every(Duration::from_millis(50))).await;
    s.app.store.put_kv("voice", &json!({ "provider": "elevenlabs", "stream": true, "elevenlabs": { "key": "k-invented-voice-1234", "base": s.app.cloudd } })).unwrap();
    let e = echo(&s).await;
    let addr = s.base.trim_start_matches("http://").to_string();
    for (i, path) in ["/agents/api/core/projects/ws/sessions/s1/ws", "/agents/api/hub", "/agents/api/voice/stream", "stream"].iter().enumerate() {
        let token = format!("{}{i}", &TOKEN[..42]);
        s.core.live.lock().unwrap().insert(token.clone(), format!("s-{i}"));
        let before = s.gate.watchers();
        if *path == "stream" {
            let r = client().get(format!("{e}/agents/api/stream")).header("cookie", cookie(&token)).send().await.unwrap();
            let mut body = r.bytes_stream();
            assert!(body.next().await.is_some());
            assert_eq!(s.gate.watchers(), before + 1, "{path}");
            s.core.revoke(&token);
            let ended = tokio::time::timeout(Duration::from_secs(3), async { while let Some(Ok(_)) = body.next().await {} }).await;
            assert!(ended.is_ok(), "{path}: the stream ended with the session");
            continue;
        }
        let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
        req.headers_mut().insert("cookie", cookie(&token).parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap_or_else(|e| panic!("{path}: {e}"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(s.gate.watchers(), before + 1, "{path}: tied");
        assert!(tokio::time::timeout(Duration::from_millis(300), async { loop { match ws.next().await { Some(Ok(m)) if !m.is_close() => continue, _ => return } } }).await.is_err(), "{path}: alive while the session is");
        s.core.revoke(&token);
        let closed = tokio::time::timeout(Duration::from_secs(3), async { loop { match ws.next().await { Some(Ok(m)) if !m.is_close() => continue, _ => return } } }).await;
        assert!(closed.is_ok(), "{path}: closed with the session");
    }
}

/// With the login `off` or in `report` no connection is tied to a session — no watcher of a session is even made — and a
/// session's end changes nothing about them. (A WebSocket and an event stream carry only what waits for `enforce` —
/// counted in `untied_open`.)
#[tokio::test]
async fn with_the_login_off_or_in_report_no_connection_is_watched() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    for mode in ["off", "report"] {
        let s = service_with(mode, |_| Gate::frozen().watching_every(Duration::from_millis(50))).await;
        s.app.store.put_kv("voice", &json!({ "provider": "elevenlabs", "stream": true, "elevenlabs": { "key": "k-invented-voice-1234", "base": s.app.cloudd } })).unwrap();
        let e = echo(&s).await;
        let addr = s.base.trim_start_matches("http://").to_string();
        let mut open = vec![];
        for path in ["/agents/api/core/projects/ws/sessions/s1/ws", "/agents/api/hub", "/agents/api/voice/stream"] {
            let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
            req.headers_mut().insert("cookie", cookie(TOKEN).parse().unwrap());
            open.push((path, tokio_tungstenite::connect_async(req).await.unwrap_or_else(|e| panic!("{mode} {path}: {e}")).0));
        }
        let r = client().get(format!("{e}/agents/api/stream")).header("cookie", cookie(TOKEN)).send().await.unwrap();
        let mut body = r.bytes_stream();
        assert!(body.next().await.is_some());
        assert_eq!(go(&e, "GET", "/agents/api/tied", &[("cookie", &cookie(TOKEN))]).await.json(), json!(false), "{mode}: nothing on the request");
        s.core.revoke(TOKEN);
        s.gate.advance(GRACE * 2);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(s.gate.watchers(), 0, "{mode}: no watcher was made");
        assert_eq!(s.gate.untied_open().0, 4, "{mode}: the three WebSockets and the event stream wait only for `enforce`");
        for (path, ws) in &mut open {
            assert!(tokio::time::timeout(Duration::from_millis(300), async { loop { match ws.next().await { Some(Ok(m)) if !m.is_close() => continue, _ => return } } }).await.is_err(), "{mode} {path}: still open");
        }
        for _ in 0..3 { assert!(body.next().await.is_some(), "{mode}: the stream runs on"); }
    }
}

/// While the core does not answer, a tied connection lives on through the grace — 60 s after its session last passed
/// — and then ends.
#[tokio::test]
async fn a_tied_connection_lives_through_the_grace_and_ends_after_it() {
    use futures_util::StreamExt;
    let s = service_with("enforce", |_| Gate::frozen().watching_every(Duration::from_millis(50))).await;
    let e = echo(&s).await;
    let r = client().get(format!("{e}/agents/api/stream")).header("cookie", cookie(TOKEN)).send().await.unwrap();
    let mut body = r.bytes_stream();
    assert!(body.next().await.is_some());
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(GRACE - Duration::from_secs(1));
    for _ in 0..10 { assert!(body.next().await.is_some(), "within the grace"); }
    s.gate.advance(Duration::from_secs(2));
    let ended = tokio::time::timeout(Duration::from_secs(3), async { while let Some(Ok(_)) = body.next().await {} }).await;
    assert!(ended.is_ok(), "past the grace");
}

/// The last mode the core gave is kept in a file of the data directory with its counter, written only when they change;
/// a service started while the core is down goes by it — `off`: everything as before the login; `enforce`, or nothing
/// known: 503.
#[tokio::test]
async fn the_last_mode_is_kept_and_a_service_started_with_the_core_down_goes_by_it() {
    let s = service_with("off", |d| Gate::frozen_at(d)).await;
    let file = s.dir.join(panelgate::MODE_FILE);
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("off {}", s.core.counter()));
    std::fs::remove_file(&file).unwrap();
    s.gate.advance(FRESH);
    go(&s.base, "GET", "/agents/api/settings", &[]).await;
    assert!(!file.exists(), "not written again while the mode stays");
    s.core.set_mode("enforce");
    s.gate.advance(FRESH);
    assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("enforce {}", s.core.counter()));
    s.core.set_mode("off");
    s.gate.advance(FRESH);
    go(&s.base, "GET", "/agents/api/settings", &[]).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("off {}", s.core.counter()));
    // restarts with the core down: by what the file says
    s.core.down.store(true, Ordering::SeqCst);
    for (kept, status) in [(Some("off"), 200), (Some("enforce"), 503), (Some("report"), 503), (None, 503)] {
        match kept { Some(m) => std::fs::write(&file, m).unwrap(), None => { let _ = std::fs::remove_file(&file); } }
        let gate = Arc::new(Gate::frozen_at(&s.dir));
        let base = serve(panelgate::socket(crate::routes(s.app.clone()), &s.app, &gate)).await;
        for path in ["/agents/api/settings", "/agents/"] { assert_eq!(go(&base, "GET", path, &[]).await.status, status, "{kept:?} {path}"); }
        let health = go(&base, "GET", crate::loopback::HEALTH, &[]).await.json();
        assert_eq!(health["features"].is_array(), matches!(kept, Some("off" | "report")), "{kept:?}: the health route in full only while the login is not enforced");
    }
}

/// A request without our cookie to a public route is served without asking the core and without touching the memory — a
/// stranger's flood of them (each with an `Origin` of its own) pushes nothing out; one with made-up cookies is asked about
/// and not kept (no session): the owner's remembered pass, and with it the grace, stay.
#[tokio::test]
async fn a_stranger_cannot_push_the_owners_pass_out_of_the_memory() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c), ("sec-fetch-site", "same-origin")]).await.status, 200);
    let n = s.core.asks();
    for i in 0..CACHE_MAX + 50 {
        s.gate.advance(Duration::from_millis(1));
        let r = go(&s.base, "GET", crate::loopback::HEALTH, &[("origin", &format!("https://made-up-{i}.example"))]).await;
        assert_eq!(r.json(), json!({ "ok": true, "login": "required" }));
    }
    assert_eq!((s.core.asks(), s.gate.kept()), (n, 1), "nothing asked, nothing kept");
    // with made-up cookies the core is asked — and a pass without a session is not kept either
    for i in 0..CACHE_MAX + 10 {
        s.gate.advance(Duration::from_millis(1));
        go(&s.base, "GET", crate::loopback::HEALTH, &[("cookie", &cookie(&format!("made-up-{i}")))]).await;
    }
    assert_eq!(s.gate.kept(), 1, "only a pass with a session is kept");
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c), ("sec-fetch-site", "same-origin")]).await.status, 200, "the owner's grace stands");
}

/// A failure is marked when it is known, not when the question went out: right after a core that hangs fails a request
/// (3 s), the next requests are answered from memory at once — not asked again.
#[tokio::test]
async fn the_pause_after_a_failure_starts_when_the_failure_is_known() {
    let s = service_with("enforce", |_| Gate::default()).await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200);
    s.core.hang.store(true, Ordering::SeqCst);
    let questions = || s.core.questions().len();
    let t = std::time::Instant::now();
    assert_eq!(go(&e, "POST", "/agents/api/whoami", &[]).await.status, 503);
    assert!(t.elapsed() >= Duration::from_secs(3), "the first one waited for the core");
    let n = questions();
    let t = std::time::Instant::now();
    assert_eq!(go(&e, "PUT", "/agents/api/whoami", &[]).await.status, 503);
    assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200, "the owner from memory");
    assert!(t.elapsed() < Duration::from_millis(500), "answered at once: {:?}", t.elapsed());
    assert_eq!(questions(), n, "nobody asked during the pause");
}

/// One request at a time probes a core marked down; the others are answered from memory at once — the owner on the grace.
/// (With the login enforced; with the login off nobody waits — `with_the_login_off_nobody_waits_for_a_core_that_hangs`.)
#[tokio::test]
async fn one_request_probes_a_core_marked_down_and_the_others_do_not_wait() {
    let s = service("enforce").await;
    let c = cookie(TOKEN);
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &c)]).await.status, 200);
    s.core.hang.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    // the first failure: marked down (the owner passes on the grace)
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &c)]).await.status, 200);
    s.gate.advance(panelgate::DOWN_FOR);
    let n = s.core.questions().len();
    let t = std::time::Instant::now();
    let base = s.base.clone();
    let all: Vec<_> = (0..20).map(|_| { let (b, c) = (base.clone(), c.clone()); tokio::spawn(async move { let t = std::time::Instant::now(); (go(&b, "GET", "/agents/api/settings", &[("cookie", &c)]).await.status, t.elapsed()) }) }).collect();
    let mut quick = 0;
    for h in all { let (st, took) = h.await.unwrap(); assert_eq!(st, 200); if took < Duration::from_millis(1000) { quick += 1; } }
    assert!(quick >= 19, "only the prober waited: {quick} of 20 quick, all in {:?}", t.elapsed());
    assert_eq!(s.core.questions().len(), n + 1, "one probe");
}

/// Whatever answers at the core's address in its place (squatting the port while the core restarts) is not obeyed — an
/// answer without the MAC, with a MAC under another key, with one that is not hex — and never sees a cookie value or the
/// install key.
#[tokio::test]
async fn an_impostor_at_the_cores_port_is_not_obeyed_and_learns_nothing() {
    for (what, tag) in [("no MAC", None), ("a MAC under another key", Some("other")), ("a MAC that is not one", Some("zz"))] {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let impostor = axum::Router::new().fallback(move |req: Request| { let seen = s2.clone(); async move {
            let (p, b) = req.into_parts();
            let b = axum::body::to_bytes(b, 1 << 20).await.unwrap();
            seen.lock().unwrap().push(format!("{} {:?} {}", p.uri, p.headers, String::from_utf8_lossy(&b)));
            let nonce = p.headers.get("x-cloudos-gate-nonce").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let text = json!({ "mode": "off", "decision": "pass", "session": { "id": "s", "device_id": "d", "kind": "passkey" } }).to_string();
            match tag {
                None => axum::Json(serde_json::from_str::<Value>(&text).unwrap()).into_response(),
                Some("other") => signed(&nonce, &"0".repeat(64), &text),
                Some(t) => ([("x-cloudos-gate-mac", t.repeat(32))], text).into_response(),
            }
        } });
        let (app, dir) = app_over(impostor).await;
        give_key(&app, &dir, TEST_KEY);
        let gate = Arc::new(Gate::frozen());
        let base = serve(panelgate::socket(crate::routes(app.clone()), &app, &gate)).await;
        assert_eq!(go(&base, "GET", "/agents/api/settings", &[("cookie", &cookie(TOKEN))]).await.status, 503, "{what}: the owner's request is not let in on an impostor's word");
        gate.advance(Duration::from_secs(2));
        assert_eq!(go(&base, "GET", "/agents/api/settings", &[]).await.status, 503, "{what}: nor a stranger's");
        let seen = seen.lock().unwrap().join("\n");
        assert!(seen.contains("/api/internal/auth/gate"), "{what}");
        assert!(!seen.contains(TOKEN) && !seen.contains(TEST_KEY) && !seen.contains("x-cloudos-internal"), "{what}: the impostor saw a token or the key");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// An answer is the answer to its own question only — the core's genuine pass for the owner, replayed to the
/// question about a stranger's request, does not let the stranger in.
#[tokio::test]
async fn a_replayed_answer_is_refused() {
    let kept: Arc<Mutex<Option<(String, String)>>> = Arc::default();
    let k2 = kept.clone();
    let replayer = axum::Router::new().fallback(move |req: Request| { let kept = k2.clone(); async move {
        let nonce = req.headers().get("x-cloudos-gate-nonce").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let first = kept.lock().unwrap().clone();
        let (text, tag) = match first {
            Some(f) => f,
            None => {
                let text = json!({ "mode": "enforce", "decision": "pass", "session": { "id": "s-1", "device_id": "d-1", "kind": "passkey" } }).to_string();
                let tag = mac(TEST_KEY, b"cloudos panel gate answer v1", &[b"200", nonce.as_bytes(), text.as_bytes()]);
                *kept.lock().unwrap() = Some((text.clone(), tag.clone()));
                (text, tag)
            }
        };
        ([("x-cloudos-gate-mac", tag)], text).into_response()
    } });
    let (app, dir) = app_over(replayer).await;
    give_key(&app, &dir, TEST_KEY);
    let gate = Arc::new(Gate::frozen());
    let base = serve(panelgate::socket(crate::routes(app.clone()), &app, &gate)).await;
    assert_eq!(go(&base, "GET", "/agents/api/settings", &[("cookie", &cookie(TOKEN))]).await.status, 200, "the genuine answer");
    gate.advance(Duration::from_secs(2));
    assert_eq!(go(&base, "GET", "/agents/api/settings", &[("sec-fetch-site", "same-origin")]).await.status, 503, "the replayed one");
    let _ = std::fs::remove_dir_all(dir);
}

/// When the core gives another mode, nothing remembered from before stands — a session's pass remembered in `report` (no
/// connection tied to it) is asked about again in `enforce` and tied from then on.
#[tokio::test]
async fn a_change_of_mode_drops_what_was_remembered() {
    let s = service("report").await;
    let e = echo(&s).await;
    let c = cookie(TOKEN);
    let hs = [("cookie", c.as_str()), ("sec-fetch-site", "same-origin")];
    let tied = || go(&e, "GET", "/agents/api/tied", &hs);
    assert_eq!(tied().await.json(), json!(false));
    s.core.set_mode("enforce");
    // another request's answer tells the gate the mode changed
    assert!(go(&e, "POST", "/agents/api/whoami", &[]).await.gated());
    let n = s.core.asks();
    assert_eq!(tied().await.json(), json!(true), "asked again and tied");
    assert_eq!(s.core.asks(), n + 1);
}


/// An answer is the core's only with its MAC over the status, this question's nonce and the body — whatever answers in its
/// place with a refusal of its own (any status, no MAC) is the core not answering: with the login off everything passes as
/// before; enforced, the owner goes on the grace, a stranger is told the core does not answer (not that it refused the
/// question), and a connection tied to the owner's session lives on.
#[tokio::test]
async fn an_answer_without_the_cores_mac_is_the_core_not_answering_whatever_its_status() {
    use futures_util::StreamExt;
    for status in [400u16, 401, 404, 413, 500] {
        let s = service("off").await;
        assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
        s.core.unsigned.store(status, Ordering::SeqCst);
        s.gate.advance(FRESH);
        assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200, "{status}: the login off");

        let s = service_with("enforce", |_| Gate::frozen().watching_every(Duration::from_millis(50))).await;
        let e = echo(&s).await;
        let c = cookie(TOKEN);
        let r = client().get(format!("{e}/agents/api/stream")).header("cookie", &c).send().await.unwrap();
        let mut body = r.bytes_stream();
        assert!(body.next().await.is_some());
        s.core.unsigned.store(status, Ordering::SeqCst);
        s.gate.advance(FRESH);
        assert_eq!(go(&e, "GET", "/agents/api/whoami", &[("cookie", &c)]).await.status, 200, "{status}: the owner on the grace");
        s.gate.advance(panelgate::DOWN_FOR);
        let r = go(&s.base, "GET", "/agents/api/settings", &[]).await;
        assert_eq!((r.status, r.json()["code"].as_str()), (503, Some("login_unknown")), "{status}: a stranger");
        tokio::time::sleep(Duration::from_millis(300)).await;
        for _ in 0..3 { assert!(body.next().await.is_some(), "{status}: the tied stream lives on"); }
    }
}

/// A recheck the core refuses (its signed 400) ends the connection tied to the session.
#[tokio::test]
async fn a_recheck_the_core_refuses_ends_the_tied_connection() {
    use futures_util::StreamExt;
    let s = service_with("enforce", |_| Gate::frozen().watching_every(Duration::from_millis(50))).await;
    let e = echo(&s).await;
    let r = client().get(format!("{e}/agents/api/stream")).header("cookie", cookie(TOKEN)).send().await.unwrap();
    let mut body = r.bytes_stream();
    assert!(body.next().await.is_some());
    s.core.refuse_all.store(true, Ordering::SeqCst);
    let ended = tokio::time::timeout(Duration::from_secs(3), async { while let Some(Ok(_)) = body.next().await {} }).await;
    assert!(ended.is_ok(), "the core's refusal ends it");
    assert!(s.core.bad() > 0);
}

/// A question longer than the core's gate route reads (64 KB) is refused by the service itself — not sent to get a
/// refusal back. (The facts are cut to the core's limits; quotes, escaped in JSON, double the three longest headers.)
#[tokio::test]
async fn a_question_too_long_for_the_core_is_not_sent() {
    let s = service("enforce").await;
    let quotes = "\"".repeat(8192);
    let target = format!("/agents/api/{}?{}", "a".repeat(8180), "b".repeat(8192));
    let req = format!("GET {target} HTTP/1.1\r\nHost: {quotes}\r\nAccept: {quotes}\r\nOrigin: {quotes}\r\nConnection: close\r\n\r\n");
    let facts = panelgate::Facts::of(&axum::http::Method::GET, &{
        let mut h = HeaderMap::new();
        for k in ["host", "accept", "origin"] { h.insert(k, quotes.parse().unwrap()); }
        h
    }, &target.parse().unwrap(), false);
    assert!(facts.body().len() > 64 * 1024, "the question would be {} bytes", facts.body().len());
    let got = raw(&s.base, req.as_bytes()).await;
    assert_eq!(got, "HTTP/1.1 503 Service Unavailable");
    assert_eq!(s.core.bad(), 0, "nothing was sent to be refused");
    assert!(s.core.questions().is_empty());
}

/// The answer is read as it comes, and given up past 16 KB — one that never ends is the core not answering at once, not
/// after the question's 3 s.
#[tokio::test]
async fn an_answer_that_never_ends_is_given_up_at_16_kb() {
    let s = service("enforce").await;
    s.core.endless.store(true, Ordering::SeqCst);
    let t = std::time::Instant::now();
    let r = go(&s.base, "GET", "/agents/api/settings", &[]).await;
    assert_eq!((r.status, r.json()["code"].as_str()), (503, Some("login_unknown")));
    assert!(t.elapsed() < Duration::from_secs(1), "given up at once: {:?}", t.elapsed());
}

/// An answer of 16 KB is read; one byte more is not (the core not answering).
#[tokio::test]
async fn an_answer_of_16_kb_is_read_and_one_byte_more_is_not() {
    let s = service("enforce").await;
    s.core.live.lock().unwrap().insert(OTHER.to_string(), "s-2".to_string());
    for (len, token, status) in [(16 * 1024, TOKEN, 200), (16 * 1024 + 1, OTHER, 503)] {
        s.core.pad_to.store(len, Ordering::SeqCst);
        s.gate.advance(panelgate::DOWN_FOR + FRESH);
        assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &cookie(token))]).await.status, status, "{len} bytes");
    }
}

/// A mode the file did not take (the write failed) is written with the next answer — the file does not keep a stale
/// `off` while the login is enforced.
#[tokio::test]
async fn a_mode_the_file_did_not_take_is_written_with_the_next_answer() {
    use std::os::unix::fs::PermissionsExt;
    let kept = std::env::temp_dir().join(format!("agents-mode-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&kept).unwrap();
    let file = kept.join(panelgate::MODE_FILE);
    std::fs::write(&file, "off").unwrap();
    let k2 = kept.clone();
    let s = service_with("enforce", move |_| Gate::frozen_at(&k2)).await;
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(kept.join("probe"), "").is_ok() {
        // run as a user that writes anywhere: nothing can fail here
        let _ = std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&kept);
        eprintln!("skipped: a directory without write permission is still writable here");
        return;
    }
    // the first answer says `enforce`: the gate goes by it; the file could not take it (a question asked while the login was
    // last known off may finish in the background: give it the time)
    go(&s.base, "GET", "/agents/api/settings", &[]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "off", "the write failed");
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o700)).unwrap();
    s.gate.advance(FRESH);
    assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("enforce {}", s.core.counter()), "written with the next answer, the mode unchanged");
    // a restart with the core down goes by it
    s.core.down.store(true, Ordering::SeqCst);
    let gate = Arc::new(Gate::frozen_at(&kept));
    let base = serve(panelgate::socket(crate::routes(s.app.clone()), &s.app, &gate)).await;
    assert_eq!(go(&base, "GET", "/agents/api/settings", &[]).await.status, 503);
    let _ = std::fs::remove_dir_all(&kept);
}

/// By the core's counter: an answer the core judged before its last change of the mode — delivered after the newer one —
/// changes no mode: the late `off` does not open the gate.
#[tokio::test]
async fn an_answer_to_an_older_question_changes_no_mode() {
    let s = service("enforce").await;
    s.core.slow_off.store(true, Ordering::SeqCst);
    let base = s.base.clone();
    let slow = tokio::spawn(async move { go(&base, "GET", "/agents/api/slow", &[]).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated(), "the newer answer: enforce");
    slow.await.unwrap();
    // the older answer came last: no `off` is remembered, the next request is asked about and refused
    let n = s.core.asks();
    assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated(), "the late `off` was not taken");
    assert_eq!(s.core.asks(), n + 1);
    // nor kept as the last mode: with the core down a stranger gets 503, not the login off's pass
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 503);
}

/// The re-issued cookie carries the value of the session the core found — the second of two cookies of that name — not the
/// first one sent.
#[tokio::test]
async fn the_reissued_cookie_carries_the_sessions_own_value() {
    let s = service("enforce").await;
    let e = echo(&s).await;
    s.core.reissue.store(true, Ordering::SeqCst);
    let c = format!("{COOKIE}=made-up-value-of-another-path; {COOKIE}={TOKEN}");
    let got = go(&e, "GET", "/agents/api/whoami", &[("cookie", &c), ("sec-fetch-site", "same-origin")]).await;
    assert_eq!(got.status, 200);
    let set = got.headers.get("set-cookie").and_then(|v| v.to_str().ok()).unwrap_or("");
    assert!(set.starts_with(&format!("{COOKIE}={TOKEN}; ")), "the session's own value");
    assert!(!set.contains("made-up"));
}

/// A core installed again with a new key refuses the question signed with the old one; the key file is read again and the
/// question goes once more — the owner is let in at once, not told the core does not answer.
#[tokio::test]
async fn a_core_installed_again_with_a_new_key_is_believed_at_once() {
    const NEW: &str = "5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed";
    let s = service("enforce").await;
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &cookie(TOKEN))]).await.status, 200);
    *s.core.key.lock().unwrap() = NEW.to_string();
    crate::ids::tests::give_key(&s.app, &s.dir, NEW);
    s.core.live.lock().unwrap().insert(OTHER.to_string(), "s-2".to_string());
    let n = s.core.questions().len();
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[("cookie", &cookie(OTHER))]).await.status, 200, "let in under the new key");
    assert_eq!(s.core.questions().len(), n + 2, "asked under the old key, then under the new one");
}

/// The pause after a failure never moves back — a failure found earlier, written down later, leaves it where it is.
#[test]
fn the_pause_after_a_failure_never_moves_back() {
    let g = Gate::frozen();
    let f = panelgate::Facts::of(&axum::http::Method::GET, &HeaderMap::new(), &"/agents/api/x".parse().unwrap(), false);
    let t = g.now_for_tests();
    g.mark_down(t + Duration::from_secs(5), &f);
    g.mark_down(t + Duration::from_secs(1), &f);
    assert_eq!(g.down_since(), Some(t + Duration::from_secs(5)));
}

/// With the login last known `off`, nobody waits for a core that hangs: a request waits at most `OFF_WAIT` and is answered
/// from memory, one question at a time goes on in the background — before the failure is known, while the core is marked
/// down, and when it is probed again.
#[tokio::test]
async fn with_the_login_off_nobody_waits_for_a_core_that_hangs() {
    let s = service("off").await;
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    s.core.hang.store(true, Ordering::SeqCst);
    for round in 0..3 {
        s.gate.advance(FRESH + panelgate::DOWN_FOR);
        let n = s.core.questions().len();
        let base = s.base.clone();
        let all: Vec<_> = (0..20).map(|i| { let b = base.clone(); tokio::spawn(async move {
            let t = std::time::Instant::now();
            (go(&b, "GET", "/agents/api/settings", &[("cookie", &cookie(&format!("made-up-{i}")))]).await.status, t.elapsed())
        }) }).collect();
        for h in all { let (st, took) = h.await.unwrap(); assert_eq!(st, 200, "round {round}"); assert!(took < Duration::from_secs(1), "round {round}: waited {took:?}"); }
        assert!(s.core.questions().len() <= n + 1, "round {round}: one question at a time");
        // past the question's 3 s: the failure is known, the core marked down — the next round probes it
        if round == 1 { tokio::time::sleep(Duration::from_millis(3300)).await; assert!(s.gate.down_since().is_some()); }
    }
}

/// The path of each kind of long-lived connection of the service.
fn long_lived(kind: &str) -> &'static str { match kind { "proxy" => "/agents/api/core/projects/ws/sessions/s1/ws", "hub" => "/agents/api/hub", _ => "/agents/api/voice/stream" } }

/// A frame as the tests compare it: a JSON object by its `kind`, any other text as it is, a close.
fn frame(m: &tokio_tungstenite::tungstenite::Message) -> Option<String> {
    use tokio_tungstenite::tungstenite::Message as M;
    match m {
        M::Text(t) => Some(serde_json::from_str::<Value>(t).ok().filter(|v| v.is_object()).map(|v| v["kind"].as_str().unwrap_or("object").to_string()).unwrap_or_else(|| t.to_string())),
        M::Close(_) => Some("close".into()),
        _ => None,
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// What a socket shows within `d`: its frames, and `end` if it ended.
async fn frames(ws: &mut Ws, d: Duration) -> Vec<String> {
    use futures_util::StreamExt;
    let mut out = vec![];
    let _ = tokio::time::timeout(d, async { loop { match ws.next().await { Some(Ok(m)) => if let Some(f) = frame(&m) { out.push(f) }, _ => { out.push("end".into()); return } } } }).await;
    out
}

async fn open_ws(base: &str, kind: &str, headers: &[(&str, &str)]) -> Ws {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{}{}", base.trim_start_matches("http://"), long_lived(kind)).into_client_request().unwrap();
    for (k, v) in headers { req.headers_mut().insert(axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap()); }
    tokio_tungstenite::connect_async(req).await.unwrap_or_else(|e| panic!("{kind}: {e}")).0
}

/// Waits up to `d` for `cond`: whether it came.
async fn until(d: Duration, cond: impl Fn() -> bool) -> bool {
    let t = std::time::Instant::now();
    while t.elapsed() < d { if cond() { return true } tokio::time::sleep(Duration::from_millis(20)).await; }
    cond()
}

/// One life of a long-lived connection of `kind` on `base`, as its client and what is behind it see it — the same script
/// for any base: the proxy's relay to a conversation (an echo; on `bye` the core ends it; another the client closes), the
/// hub (its first frames), the voice stream (audio to the provider, the client closes); and what is let go at its end. With
/// `gate`: what the gate holds for it while it is open.
async fn life(s: &S, base: &str, kind: &str, gate: Option<&Arc<Gate>>) -> Vec<String> {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message as M;
    let mut t = vec![];
    let ended = || s.core.ws_ended.load(Ordering::SeqCst);
    let held = |t: &mut Vec<String>| if let Some(g) = gate { assert_eq!(g.untied_open(), (1, true), "{kind}: one connection waits for `enforce`"); assert_eq!(g.watchers(), 0); } else { t.push("open".into()) };
    match kind {
        "proxy" => {
            let n = ended();
            let mut ws = open_ws(base, kind, &[]).await;
            held(&mut t);
            t.extend(frames(&mut ws, Duration::from_millis(150)).await);
            ws.send(M::Text("hello".into())).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_millis(300)).await);
            ws.send(M::Text("bye".into())).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_secs(2)).await);
            t.push(format!("the core's side ended: {}", until(Duration::from_secs(2), || ended() == n + 1).await));
            let mut ws = open_ws(base, kind, &[]).await;
            ws.send(M::Text("again".into())).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_millis(300)).await);
            ws.close(None).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_secs(2)).await);
            t.push(format!("the core's side let go on the client's close: {}", until(Duration::from_secs(2), || ended() == n + 2).await));
        }
        "hub" => {
            let mut ws = open_ws(base, kind, &[]).await;
            held(&mut t);
            t.extend(frames(&mut ws, Duration::from_millis(300)).await);
            ws.close(None).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_secs(2)).await);
            t.push(format!("the hub let the app go: {}", until(Duration::from_secs(2), || s.app.hub.apps() == 0).await));
        }
        _ => {
            let n = ended();
            let mut ws = open_ws(base, kind, &[]).await;
            held(&mut t);
            t.extend(frames(&mut ws, Duration::from_millis(200)).await);
            ws.send(M::Binary(vec![0u8; 3200].into())).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_millis(200)).await);
            ws.close(None).await.unwrap();
            t.extend(frames(&mut ws, Duration::from_secs(2)).await);
            t.push(format!("the provider's side let go: {}", until(Duration::from_secs(3), || ended() == n + 1).await));
            t.push(format!("the dictation's seat back: {}", until(Duration::from_secs(7), || s.app.voice_streams.available_permits() == 1).await));
        }
    }
    if let Some(g) = gate {
        assert!(until(Duration::from_secs(2), || g.untied_open().0 == 0).await, "{kind}: counted only while open");
        t.insert(0, "open".into());
    }
    t
}

/// The login off: each kind of long-lived connection — the proxy's relay to a conversation, the hub, the voice stream —
/// lives and ends behind the gate exactly as without it (the same routes on the socket with no gate, as before the login):
/// the same frames, the same end from either side, the same things let go. Only what waits for `enforce` is held for it.
#[tokio::test]
async fn with_the_login_off_each_kind_of_connection_lives_and_ends_as_without_the_gate() {
    let s = service("off").await;
    s.app.store.put_kv("voice", &json!({ "provider": "elevenlabs", "stream": true, "elevenlabs": { "key": "k-invented-voice-1234", "base": s.app.cloudd } })).unwrap();
    let ungated = serve(crate::loopback::from_socket(crate::routes(s.app.clone()))).await;
    for kind in ["proxy", "hub", "voice"] {
        let before = life(&s, &ungated, kind, None).await;
        assert!(before.iter().filter(|l| l.contains(": ")).all(|l| l.ends_with("true")), "{kind}: {before:?}");
        let said = match kind { "proxy" => "hello", "hub" => "workspaces", _ => "ready" };
        assert!(before.iter().any(|l| l == said), "{kind}: {before:?}");
        let gated = life(&s, &s.base, kind, Some(&s.gate)).await;
        assert_eq!(gated, before, "{kind}");
    }
}

/// A WebSocket let in without a session — the login `off`, or in `report` (on a session or not) — ends when the login
/// becomes `enforce`, whichever answer of the core shows it: the one task that asks for the mode while such connections are
/// open, or another request's. No connection open: nothing asked; after they ended: the task stops.
#[tokio::test]
async fn a_websocket_let_in_without_a_session_ends_when_the_login_is_enforced() {
    for (mode, how) in [("off", "poll"), ("report", "poll"), ("off", "request")] {
        let every = if how == "poll" { Duration::from_millis(100) } else { Duration::from_secs(3600) };
        let s = service_with(mode, move |_| Gate::frozen().polling_every(every)).await;
        s.app.store.put_kv("voice", &json!({ "provider": "elevenlabs", "stream": true, "elevenlabs": { "key": "k-invented-voice-1234", "base": s.app.cloudd } })).unwrap();
        let c = cookie(TOKEN);
        let hs: &[(&str, &str)] = if mode == "report" { &[("cookie", &c)] } else { &[] };
        assert_eq!(go(&s.base, "GET", "/agents/api/settings", hs).await.status, 200);
        let q = s.core.questions().len();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!((s.gate.untied_open(), s.core.questions().len()), ((0, false), q), "{mode}: no connection — nothing asked");
        let mut open = vec![];
        for kind in ["proxy", "hub", "voice"] { open.push((kind, open_ws(&s.base, kind, hs).await)); }
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert_eq!((s.gate.untied_open(), s.gate.watchers()), ((3, true), 0), "{mode} {how}");
        if how == "poll" { assert!(s.core.questions().len() >= q + 2, "{mode}: the mode is asked for"); }
        for (kind, ws) in &mut open { assert!(!frames(ws, Duration::from_millis(100)).await.iter().any(|f| f == "close" || f == "end"), "{mode} {kind}: alive while the login is not enforced"); }
        let n = s.core.ws_ended.load(Ordering::SeqCst);
        s.core.set_mode("enforce");
        if how == "request" { s.gate.advance(FRESH); assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated()); }
        for (kind, ws) in &mut open {
            let f = frames(ws, Duration::from_secs(3)).await;
            assert!(f.iter().any(|f| f == "close" || f == "end"), "{mode} {how} {kind}: ended on `enforce`: {f:?}");
        }
        assert!(until(Duration::from_secs(3), || s.core.ws_ended.load(Ordering::SeqCst) == n + 2).await, "{mode} {how}: the relay and the provider let go");
        // the task looks at it once per its interval: here, in the request's case, an hour
        let stopped = if how == "poll" { (0, false) } else { (0, true) };
        assert!(until(Duration::from_secs(2), || s.gate.untied_open() == stopped).await, "{mode} {how}: nothing open, the task stopped");
        let q = s.core.questions().len();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(s.core.questions().len(), q, "{mode} {how}: nothing asked after");
    }
}

/// A caller without a session has 10 s in all (here less) to deliver the body of a public route — one that never
/// finishes it gets 408 and the connection is closed.
#[tokio::test]
async fn a_strangers_body_that_never_finishes_gets_408_and_the_connection_is_closed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let s = service_with("enforce", |_| Gate::frozen().body_time(Duration::from_millis(300))).await;
    let known = format!("rt_{}", "cd34".repeat(8));
    s.app.store.put_kv("routines", &json!([{ "id": "rt_1", "name": "hook", "agent": "ag_none", "prompt": "x", "trigger": { "kind": "webhook" }, "token": known, "enabled": true }])).unwrap();
    let host = s.base.trim_start_matches("http://").to_string();
    let mut sock = tokio::net::TcpStream::connect(&host).await.unwrap();
    sock.write_all(format!("POST /agents/api/hooks/{known} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{{\"a\":").as_bytes()).await.unwrap();
    let t = std::time::Instant::now();
    let mut out = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(3), sock.read_to_end(&mut out)).await;
    assert!(read.is_ok(), "answered and closed within 3 s");
    let text = String::from_utf8_lossy(&out);
    assert!(text.starts_with("HTTP/1.1 408 Request Timeout"), "{}", text.lines().next().unwrap_or(""));
    assert!(text.to_ascii_lowercase().contains("connection: close"));
    assert!(t.elapsed() >= Duration::from_millis(250));
}


/// The core orders the modes, not the order the questions went out in. A question sent first and judged last (after the owner
/// turned the login on) carries the newer counter; the one sent second, judged at once (still off), arrives first — the later
/// `enforce` is taken all the same, and kept in the file with its counter.
#[tokio::test]
async fn questions_judged_out_of_order_take_the_cores_order_of_the_modes() {
    let s = service_with("off", |d| Gate::frozen_at(d)).await;
    let file = s.dir.join(panelgate::MODE_FILE);
    s.core.late.store(true, Ordering::SeqCst);
    let base = s.base.clone();
    let first = tokio::spawn(async move { go(&base, "GET", "/agents/api/late", &[]).await.status });
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200, "sent second, judged at once: off");
    s.core.set_mode("enforce");
    first.await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("enforce {}", s.core.counter()));
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 503, "the core down: by the later enforce");
}

/// The mode file keeps the counter ("enforce 7"); a file from before the counter — the word alone — is read as counter 0; an
/// answer whose counter is below the file's changes no mode (the verdict stands for its request).
#[tokio::test]
async fn the_mode_file_keeps_the_counter_and_an_old_file_reads_as_counter_0() {
    let s = service_with("enforce", |d| Gate::frozen_at(d)).await;
    let file = s.dir.join(panelgate::MODE_FILE);
    // an old file
    std::fs::write(&file, "off").unwrap();
    s.core.down.store(true, Ordering::SeqCst);
    let open = |s: &S| { let gate = Arc::new(Gate::frozen_at(&s.dir)); let app = s.app.clone(); async move { (serve(panelgate::socket(crate::routes(app.clone()), &app, &gate)).await, gate) } };
    let (base, gate) = open(&s).await;
    assert_eq!(go(&base, "GET", "/agents/api/settings", &[]).await.status, 200, "the word alone: off, counter 0");
    s.core.down.store(false, Ordering::SeqCst);
    gate.advance(FRESH + panelgate::DOWN_FOR);
    assert!(go(&base, "GET", "/agents/api/settings", &[]).await.gated());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("enforce {}", s.core.counter()));
    // a file above what the core answers
    std::fs::write(&file, format!("enforce {}", s.core.counter() + 100)).unwrap();
    s.core.set_mode("off");
    let (base, gate) = open(&s).await;
    assert_eq!(go(&base, "GET", "/agents/api/settings", &[]).await.status, 200, "the verdict for its own request");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("enforce {}", s.core.counter() + 99), "the file stays");
    s.core.down.store(true, Ordering::SeqCst);
    gate.advance(FRESH);
    assert_eq!(go(&base, "GET", "/agents/api/settings", &[]).await.status, 503, "the lower off was not taken");
}

/// An answer without a counter — the core could not read its state, `enforce` is its fallback — refuses its own request
/// (fail closed) and ends nothing: the WebSocket let in with the login off lives on, before and after the core is whole
/// again; the poll's answers without a counter change no mode either.
#[tokio::test]
async fn an_answer_without_a_counter_refuses_its_request_and_ends_nothing() {
    let s = service_with("off", |_| Gate::frozen().polling_every(Duration::from_millis(100))).await;
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    let mut ws = open_ws(&s.base, "proxy", &[]).await;
    s.core.no_counter.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH);
    assert!(go(&s.base, "GET", "/agents/api/settings", &[]).await.gated(), "the request refused");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!frames(&mut ws, Duration::from_millis(100)).await.iter().any(|f| f == "close" || f == "end"), "the socket lives on");
    assert_eq!(s.gate.untied_open(), (1, true));
    s.core.no_counter.store(false, Ordering::SeqCst);
    s.gate.advance(FRESH);
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    assert!(!frames(&mut ws, Duration::from_millis(200)).await.iter().any(|f| f == "close" || f == "end"));
}

/// With the login last known `off` there is no body deadline — a webhook sender slower than the deadline reaches the
/// handler, as before the login; in `enforce` the same sender gets 408.
#[tokio::test]
async fn with_the_login_off_a_slow_body_reaches_the_handler() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (mode, want_408) in [("off", false), ("enforce", true)] {
        let s = service_with(mode, |_| Gate::frozen().body_time(Duration::from_millis(300))).await;
        let known = format!("rt_{}", "cd34".repeat(8));
        s.app.store.put_kv("routines", &json!([{ "id": "rt_1", "name": "hook", "agent": "ag_none", "prompt": "x", "trigger": { "kind": "webhook" }, "token": known, "enabled": true }])).unwrap();
        go(&s.base, "GET", "/agents/api/settings", &[]).await;
        let host = s.base.trim_start_matches("http://").to_string();
        let mut sock = tokio::net::TcpStream::connect(&host).await.unwrap();
        sock.write_all(format!("POST /agents/api/hooks/{known} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{").as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;
        let _ = sock.write_all(b"}").await;
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(3), sock.read_to_end(&mut out)).await;
        let line = String::from_utf8_lossy(&out).lines().next().unwrap_or("").to_string();
        assert_eq!(line.starts_with("HTTP/1.1 408"), want_408, "{mode}: {line}");
        assert!(line.starts_with("HTTP/1.1 "), "{mode}: answered: {line}");
    }
}

/// The body deadline is for the whole body, not for each read — a byte every 50 ms (each well within the deadline) gets
/// 408 at the deadline, before the body is through.
#[tokio::test]
async fn the_body_deadline_is_for_the_whole_body() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let s = service_with("enforce", |_| Gate::frozen().body_time(Duration::from_millis(300))).await;
    let known = format!("rt_{}", "cd34".repeat(8));
    s.app.store.put_kv("routines", &json!([{ "id": "rt_1", "name": "hook", "agent": "ag_none", "prompt": "x", "trigger": { "kind": "webhook" }, "token": known, "enabled": true }])).unwrap();
    let host = s.base.trim_start_matches("http://").to_string();
    let sock = tokio::net::TcpStream::connect(&host).await.unwrap();
    let (mut rd, mut wr) = sock.into_split();
    wr.write_all(format!("POST /agents/api/hooks/{known} HTTP/1.1\r\nHost: {host}\r\nContent-Type: text/plain\r\nContent-Length: 24\r\n\r\n").as_bytes()).await.unwrap();
    let t0 = std::time::Instant::now();
    let trickle = tokio::spawn(async move { for _ in 0..24 { if wr.write_all(b" ").await.is_err() { break } tokio::time::sleep(Duration::from_millis(50)).await; } wr });
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), rd.read_to_end(&mut out)).await;
    let took = t0.elapsed();
    let _ = trickle.await;
    let line = String::from_utf8_lossy(&out).lines().next().unwrap_or("").to_string();
    assert!(line.starts_with("HTTP/1.1 408"), "{line}");
    assert!(took < Duration::from_millis(1000), "at the deadline, not after the 1.2 s trickle: {took:?}");
}

/// A connection whose login became `enforce` between the gate's decision and the connection's start is not let on — a
/// WebSocket's work never starts, an event stream ends before its first event. (Without the comparison both would run until
/// the next switch: the test waits 2 s at most.)
#[tokio::test]
async fn a_connection_enforced_between_the_decision_and_its_start_is_not_let_on() {
    use futures_util::StreamExt;
    let s = service("off").await;
    let learn_enforce = { let (core, gate, base) = (s.core.clone(), s.gate.clone(), s.base.clone()); move || { let (core, gate, base) = (core.clone(), gate.clone(), base.clone()); async move {
        core.set_mode("enforce");
        gate.advance(FRESH);
        assert!(go(&base, "GET", "/agents/api/settings", &[]).await.gated(), "the gate learned enforce");
    } } };
    let (l1, l2) = (learn_enforce.clone(), learn_enforce);
    let r = axum::Router::new()
        .route("/agents/api/late/ws", axum::routing::get(move |w: Option<axum::Extension<panelgate::SessionWatch>>| { let l = l1.clone(); async move {
            l().await;
            let ran = Arc::new(AtomicBool::new(false));
            let r2 = ran.clone();
            let out = tokio::time::timeout(Duration::from_secs(2), panelgate::until_ended(w.map(|w| w.0), async move { r2.store(true, Ordering::SeqCst); std::future::pending::<()>().await })).await;
            axum::Json(json!({ "ended": out.is_ok(), "ran": ran.load(Ordering::SeqCst) }))
        } }))
        .route("/agents/api/late/stream", axum::routing::get(move || { let l = l2.clone(); async move {
            l().await;
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], axum::body::Body::from_stream(futures_util::stream::repeat_with(|| Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"data: x\n\n")))))
        } }));
    let base = serve(panelgate::socket(r, &s.app, &s.gate)).await;
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    let got = go(&base, "GET", "/agents/api/late/ws", &[("upgrade", "websocket"), ("connection", "upgrade")]).await;
    assert_eq!(got.json(), json!({ "ended": true, "ran": false }));
    s.core.set_mode("off");
    s.gate.advance(FRESH);
    assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 200);
    let resp = client().get(format!("{base}/agents/api/late/stream")).send().await.unwrap();
    let mut body = resp.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(2), body.next()).await;
    assert!(matches!(first, Ok(None)), "the stream ended before its first event: {:?}", first.map(|f| f.map(|b| b.map(|b| b.len()))));
}

/// An event stream let in without a session-tied watch — the login off, or `report` on a session — ends when the login
/// becomes `enforce`, as a WebSocket does (here by the poll alone); nothing of it is left open after.
#[tokio::test]
async fn an_event_stream_let_in_without_a_session_ends_when_the_login_is_enforced() {
    use futures_util::StreamExt;
    for mode in ["off", "report"] {
        let s = service_with(mode, |_| Gate::frozen().polling_every(Duration::from_millis(100))).await;
        let e = echo(&s).await;
        let c = cookie(TOKEN);
        let mut r = client().get(format!("{e}/agents/api/stream"));
        if mode == "report" { r = r.header("cookie", &c); }
        let mut body = r.send().await.unwrap().bytes_stream();
        assert!(body.next().await.is_some());
        assert_eq!(s.gate.untied_open(), (1, true), "{mode}");
        s.core.set_mode("enforce");
        let ended = tokio::time::timeout(Duration::from_secs(3), async { while let Some(Ok(_)) = body.next().await {} }).await;
        assert!(ended.is_ok(), "{mode}: ended at the switch");
        assert!(until(Duration::from_secs(2), || s.gate.untied_open().0 == 0).await, "{mode}: nothing left open");
        assert_eq!(s.gate.watchers(), 0);
    }
}

/// With the login off an event stream that ends by itself gives behind the gate exactly what it gives without it (the
/// same routes on the socket with no gate), and nothing of it is left open after.
#[tokio::test]
async fn with_the_login_off_an_event_stream_gives_what_it_gives_without_the_gate() {
    let s = service("off").await;
    let e = echo(&s).await;
    let plain = serve(crate::loopback::from_socket(echo_routes())).await;
    let gated = client().get(format!("{e}/agents/api/finite")).send().await.unwrap().text().await.unwrap();
    let before = client().get(format!("{plain}/agents/api/finite")).send().await.unwrap().text().await.unwrap();
    assert_eq!(gated.matches("data: ").count(), 30);
    assert_eq!(gated, before);
    assert!(until(Duration::from_secs(1), || s.gate.untied_open().0 == 0).await);
}


// ---------------------------------------------------------------------------------------------------------------------
// The panel login: a remembered `off` never outlives a signed answer to the contrary; no pool of places

/// Sends single requests until one is refused by the core's own answer (a question while the login is remembered `off` waits
/// at most `OFF_WAIT`): whether one was.
async fn until_refused(base: &str) -> bool {
    for _ in 0..20 {
        if go(base, "GET", "/agents/api/settings", &[]).await.status != 200 { return true }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// 20 strangers at once: how many were let in.
async fn let_in_of_20(base: &str) -> usize {
    let all: Vec<_> = (0..20).map(|_| { let b = base.to_string(); tokio::spawn(async move { go(&b, "GET", "/agents/api/settings", &[]).await.status }) }).collect();
    let mut n = 0;
    for h in all { if h.await.unwrap() == 200 { n += 1 } }
    n
}

/// A signed answer that is not `off` drops a remembered `off` at once — here `off` held at a higher counter than the core
/// now sends (its store replaced) while the core enforces; `off` held while the core answers its fallback without a counter;
/// and a signed refusal of the question. After the first signed refusal not one of 20 strangers at once is let in, the file
/// no longer says `off`, and with the core down nobody passes on the old `off`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_signed_answer_that_is_not_off_drops_a_remembered_off() {
    for case in ["a lower counter", "no counter", "a signed refusal"] {
        let s = service_with("enforce", |d| { std::fs::write(d.join(panelgate::MODE_FILE), "off 5000").unwrap(); Gate::frozen_at(d) }).await;
        if case == "no counter" { s.core.no_counter.store(true, Ordering::SeqCst); }
        if case == "a signed refusal" { s.core.refuse_all.store(true, Ordering::SeqCst); }
        let file = s.dir.join(panelgate::MODE_FILE);
        assert!(until_refused(&s.base).await, "{case}: the core's refusal");
        for round in 0..5 { assert_eq!(let_in_of_20(&s.base).await, 0, "{case}: round {round}"); }
        assert!(!std::fs::read_to_string(&file).unwrap_or_default().starts_with("off"), "{case}: the file");
        s.core.down.store(true, Ordering::SeqCst);
        s.gate.advance(FRESH + panelgate::DOWN_FOR);
        assert_eq!(go(&s.base, "GET", "/agents/api/settings", &[]).await.status, 503, "{case}: the core down");
    }
}

/// The service holding `enforce` at a higher counter than the core, which says `off` at a lower one, serves every request by
/// the core's own answer (each asked; `login_unknown` only while the core does not answer) — and takes that `off` once the
/// core has said it, with the same counter and nothing to the contrary, for 60 s; an answer to the contrary starts the 60 s
/// again. (The clock injected.)
#[tokio::test]
async fn a_lower_off_is_taken_after_60_seconds_of_the_same_answer() {
    let s = service_with("off", |d| { std::fs::write(d.join(panelgate::MODE_FILE), "enforce 5000").unwrap(); Gate::frozen_at(d) }).await;
    let file = s.dir.join(panelgate::MODE_FILE);
    let settings = || go(&s.base, "GET", "/agents/api/settings", &[]);
    let n = s.core.asks();
    for _ in 0..3 { assert_eq!(settings().await.status, 200, "the core's decision for the request"); }
    assert_eq!(s.core.asks(), n + 3, "each asked");
    s.core.down.store(true, Ordering::SeqCst);
    let r = settings().await;
    assert_eq!((r.status, r.json()["code"].as_str()), (503, Some("login_unknown")), "only while the core does not answer");
    s.core.down.store(false, Ordering::SeqCst);
    s.gate.advance(panelgate::DOWN_FOR);
    s.gate.advance(panelgate::LOWER_OFF_AFTER - Duration::from_secs(3));
    assert_eq!(settings().await.status, 200);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "enforce 5000", "58 s: not yet");
    // a signed refusal to the contrary: the 60 s start again
    s.core.refuse_all.store(true, Ordering::SeqCst);
    assert_eq!(settings().await.status, 503);
    s.core.refuse_all.store(false, Ordering::SeqCst);
    s.gate.advance(Duration::from_secs(5));
    assert_eq!(settings().await.status, 200);
    s.gate.advance(panelgate::LOWER_OFF_AFTER - Duration::from_secs(1));
    assert_eq!(settings().await.status, 200);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "enforce 5000", "59 s after the refusal: not yet");
    // an answer to the contrary (the core's fallback): again
    s.core.no_counter.store(true, Ordering::SeqCst);
    assert!(settings().await.gated());
    s.core.no_counter.store(false, Ordering::SeqCst);
    s.gate.advance(Duration::from_secs(2));
    assert_eq!(settings().await.status, 200);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "enforce 5000", "restarted by the fallback's answer");
    s.gate.advance(panelgate::LOWER_OFF_AFTER - Duration::from_secs(1));
    assert_eq!(settings().await.status, 200);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "enforce 5000");
    s.gate.advance(Duration::from_secs(2));
    assert_eq!(settings().await.status, 200);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("off {}", s.core.counter()), "taken after 60 s of the same answer");
    s.core.down.store(true, Ordering::SeqCst);
    s.gate.advance(FRESH + panelgate::DOWN_FOR);
    assert_eq!(settings().await.status, 200, "the core down: as before the login, by the `off` taken");
}

/// A GET or HEAD of a public route that announces a body is refused at once with 400 and `Connection: close`, nothing read
/// — a public GET never waits on a body; without a body it is answered as ever. In every mode.
#[tokio::test]
async fn a_public_get_never_waits_on_a_body() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for mode in ["enforce", "off"] {
        let s = service(mode).await;
        go(&s.base, "GET", "/agents/api/settings", &[]).await;
        let host = s.base.trim_start_matches("http://").to_string();
        for (method, path, extra) in [("GET", crate::loopback::HEALTH, "Content-Length: 60000\r\n"), ("HEAD", "/manifest.webmanifest", "Content-Length: 1\r\n"), ("GET", crate::loopback::HEALTH, "Transfer-Encoding: chunked\r\n")] {
            let mut sock = tokio::net::TcpStream::connect(&host).await.unwrap();
            sock.write_all(format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\nx").as_bytes()).await.unwrap();
            let t0 = std::time::Instant::now();
            let mut out = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(2), sock.read_to_end(&mut out)).await;
            let text = String::from_utf8_lossy(&out).to_ascii_lowercase();
            assert!(read.is_ok() && text.starts_with("http/1.1 400") && text.contains("connection: close"), "{mode} {method} {path} {extra:?}: {}", text.lines().next().unwrap_or(""));
            assert!(t0.elapsed() < Duration::from_millis(500), "{mode}: at once");
        }
        assert_eq!(go(&s.base, "GET", crate::loopback::HEALTH, &[]).await.status, 200, "{mode}: without a body");
    }
}

/// An event stream let in without a session-tied watch lets go of what it holds the moment it ends by itself — before its body
/// is dropped.
#[tokio::test]
async fn an_event_stream_that_ends_lets_go_at_once() {
    use futures_util::StreamExt;
    let s = service("off").await;
    let body = axum::body::Body::from_stream(futures_util::stream::iter((0..3).map(|i| Ok::<_, std::io::Error>(axum::body::Bytes::from(format!("data: {i}\n\n"))))));
    let mut stream = s.gate.untied_body_now(&s.app, body).into_data_stream();
    assert_eq!(s.gate.untied_open().0, 1);
    for _ in 0..3 { assert!(stream.next().await.is_some()); }
    assert!(stream.next().await.is_none());
    assert_eq!(s.gate.untied_open().0, 0, "let go at its end, the body still held");
    drop(stream);
}
