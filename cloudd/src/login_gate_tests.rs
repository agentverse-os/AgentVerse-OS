//! Tests of the gate's one decision (`login::decide`): the core's middleware and the internal route the "Agents" service
//! asks (`POST /api/internal/auth/gate`) decide alike — a table run through both, the real `api::router` and the real
//! loopback listener — and the route answers only a question signed with the install key on loopback (never the bare
//! key), signs its answer, takes hashes of the cookie values and never a value, slides the cookie by index, refuses facts
//! that do not fit, and is counted and logged apart in `report`. A connection let in on a session while the login is
//! enforced ends with it.

use crate::config::PanelLogin;
use crate::login::{self, Login, Via, Why};
use std::sync::Arc;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

struct H {
    _d: tempfile::TempDir,
    s: crate::service::Service,
    /// The router of the edge's socket.
    app: axum::Router,
    /// The loopback listener's router: the internal routes behind the install key.
    lo: axum::Router,
    key: String,
}

/// A core over a fresh directory (`box.example`), its socket router and its loopback router.
fn harness() -> H {
    let d = tempfile::tempdir().unwrap();
    let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
    let app = crate::api::router(s.clone());
    let lo = crate::api::tcp_router(s.clone(), crate::api::router(s.clone()), Some("127.0.0.1:7100".parse().unwrap()));
    let key = std::fs::read_to_string(s.cfg.internal_token_path()).unwrap().trim().to_string();
    H { _d: d, s, app, lo, key }
}

struct Resp { status: StatusCode, headers: HeaderMap, body: Value, text: String }

async fn call_on(app: &axum::Router, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Resp {
    let mut b = Request::builder().method(method).uri(path);
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) { b = b.header("host", "box.example"); }
    for (k, v) in headers { b = b.header(*k, *v); }
    let body = match body { Some(v) => { b = b.header("content-type", "application/json"); Body::from(serde_json::to_vec(v).unwrap()) } None => Body::empty() };
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let (status, headers) = (r.status(), r.headers().clone());
    let bytes = axum::body::to_bytes(r.into_body(), 64 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Resp { status, headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// The headers of a question signed with `key` at `time` over `body` (as the "Agents" service makes them: panelgate.rs).
fn signed(key: &str, nonce: &str, time: i64, body: &[u8]) -> Vec<(&'static str, String)> {
    let t = time.to_string();
    let mac = login::gate_mac(key, login::GATE_QUESTION, &[nonce.as_bytes(), t.as_bytes(), body]);
    vec![("host", "127.0.0.1:7100".into()), (login::GATE_NONCE_HEADER, nonce.into()), (login::GATE_TIME_HEADER, t), (login::GATE_MAC_HEADER, hex(&mac))]
}

static NONCES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn nonce() -> String { format!("{:032x}", NONCES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) }

/// A raw question to the gate route of `app` with these headers and body.
async fn raw_ask(app: &axum::Router, headers: &[(&str, String)], body: &[u8]) -> Resp {
    let mut b = Request::builder().method("POST").uri("/api/internal/auth/gate").header("content-type", "application/json");
    for (k, v) in headers { b = b.header(*k, v.as_str()); }
    let r = app.clone().oneshot(b.body(Body::from(body.to_vec())).unwrap()).await.unwrap();
    let (status, headers) = (r.status(), r.headers().clone());
    let bytes = axum::body::to_bytes(r.into_body(), 64 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Resp { status, headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
}

/// The route as the "Agents" service calls it: loopback, no browser marks, the question signed with the install key — and
/// the answer's MAC checked as the service checks it (over the question's nonce and the answer's body).
async fn ask(h: &H, facts: &Value) -> Resp { ask_n(h, facts).await.0 }
/// `ask`, and the question's nonce.
async fn ask_n(h: &H, facts: &Value) -> (Resp, String) {
    let body = serde_json::to_vec(facts).unwrap();
    let n = nonce();
    let r = raw_ask(&h.lo, &signed(&h.key, &n, login::now_secs(), &body), &body).await;
    assert!(answer_signed(&h, &n, &r), "every answer to the service's question is signed — its status, the question's nonce, its body: {} {}", r.status, r.text);
    (r, n)
}

/// Whether an answer of the gate route carries the MAC over its status, `nonce` and its body.
fn answer_signed(h: &H, nonce: &str, r: &Resp) -> bool {
    let mac = r.headers.get(login::GATE_MAC_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
    mac == hex(&login::gate_mac(&h.key, login::GATE_ANSWER, &[r.status.as_str().as_bytes(), nonce.as_bytes(), r.text.as_bytes()]))
}

fn cookie(token: &str) -> String { format!("{}={token}", login::COOKIE) }

/// A code device, its session token, the login in `enforce`.
fn enforce_with_code_device(h: &H) -> String {
    let (code, _) = h.s.login.issue_code("server", true).unwrap();
    let (t, _, _) = h.s.login.pair_plain(&code, "Laptop", "invented-agent", "box.example").unwrap();
    h.s.login.set_mode(PanelLogin::Enforce, "test").unwrap();
    t.expose().to_string()
}

/// The hash of a cookie value, as the service sends it.
fn hashed(v: &str) -> String { hex(&login::token_hash(v)) }

/// What the service would send for a request with these headers: the hashes of our cookie's values as the core reads them,
/// the `Sec-Fetch-*` words, `Accept`, and whether the route is public — here the core's own list, so both sides judge alike.
fn facts_of(method: &str, target: &str, headers: &[(&str, &str)]) -> Value {
    let (path, query) = match target.split_once('?') { Some((p, q)) => (p, Some(q)), None => (target, None) };
    let mut hm = HeaderMap::new();
    for (k, v) in headers { hm.append(HeaderName::from_bytes(k.as_bytes()).unwrap(), HeaderValue::from_str(v).unwrap()); }
    let get = |k: &str| hm.get(k).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let m = axum::http::Method::from_bytes(method.as_bytes()).unwrap();
    json!({ "method": method, "path": path, "query": query, "cookies": login::cookie_values(&hm).iter().map(|v| hashed(v)).collect::<Vec<_>>(), "sec_fetch_site": get("sec-fetch-site"), "sec_fetch_mode": get("sec-fetch-mode"),
            "sec_fetch_dest": get("sec-fetch-dest"), "accept": hm.get("accept").and_then(|v| v.to_str().ok()), "origin": get("origin"), "host": get("host").unwrap_or_else(|| "box.example".into()), "public": login::is_public(&m, path) })
}

/// What the middleware did with a request: passed it (the handler answered), sent it to the login page (with `next`), or
/// refused it.
#[derive(Debug, PartialEq, Eq)]
enum Outcome { Pass, Login(String), Refuse }

fn of_middleware(r: &Resp) -> Outcome {
    let loc = r.headers.get("location").and_then(|v| v.to_str().ok()).unwrap_or("");
    if r.status == StatusCode::SEE_OTHER && loc.starts_with("/login?next=") { return Outcome::Login(loc["/login?next=".len()..].to_string()) }
    if r.status == StatusCode::UNAUTHORIZED && r.body == json!({ "error": "login_required", "login": "/login" }) { return Outcome::Refuse }
    Outcome::Pass
}

fn of_route(r: &Resp) -> Outcome {
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let url = r.body["login_url"].as_str().unwrap_or("");
    match r.body["decision"].as_str() {
        Some("pass") => { assert!(r.body.get("login_url").is_none(), "{}", r.text); Outcome::Pass }
        Some("login") => Outcome::Login(url.strip_prefix("https://box.example/login?next=").unwrap_or_else(|| panic!("{url}")).to_string()),
        Some("refuse") => { assert_eq!(url, "https://box.example/login", "refuse names the page without next"); Outcome::Refuse }
        other => panic!("{other:?}: {}", r.text),
    }
}

/// (no_cookie, invalid, cross_site) counted so far: all of them, and the service's share.
fn counts(h: &H) -> ([u64; 3], [u64; 3]) {
    let r = &h.s.login.report;
    let o = std::sync::atomic::Ordering::Relaxed;
    ([r.no_cookie.load(o), r.invalid.load(o), r.cross_site.load(o)], [r.agents_no_cookie.load(o), r.agents_invalid.load(o), r.agents_cross_site.load(o)])
}
fn minus(a: [u64; 3], b: [u64; 3]) -> [u64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }

/// The table: every case through the real router of the edge's socket and through the gate route, in each mode — the same
/// outcome, the same `next`, the same reason counted (the route's by the service's share), a session named only when one
/// passed.
#[tokio::test]
async fn the_middleware_and_the_gate_route_decide_alike() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let (valid, junk) = (cookie(&t), cookie(&"A".repeat(43)));
    let both = format!("{junk}; other=1; {valid}");
    const P: &str = "/api/events";
    let cases: Vec<(&str, &str, Vec<(&str, &str)>)> = vec![
        ("GET", P, vec![]),
        ("GET", P, vec![("cookie", &valid)]),
        ("GET", P, vec![("cookie", &junk)]),
        ("GET", P, vec![("cookie", &both)]),
        ("GET", P, vec![("cookie", "__Host-cloudos-session=short")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "same-origin"), ("sec-fetch-mode", "cors"), ("sec-fetch-dest", "empty")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "cors"), ("sec-fetch-dest", "empty")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]),
        ("HEAD", P, vec![("cookie", &valid), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "iframe")]),
        ("POST", "/api/projects", vec![("cookie", &valid), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "SAME-ORIGIN")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "")]),
        ("GET", P, vec![("cookie", &valid), ("sec-fetch-site", "none"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]),
        ("GET", "/apps/whoami?tab=logs&x=1", vec![("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]),
        ("GET", "/", vec![("accept", "text/html,application/xhtml+xml")]),
        ("GET", "/", vec![("accept", " text/html")]),
        ("POST", "/api/projects", vec![("sec-fetch-mode", "navigate")]),
        ("POST", P, vec![("accept", "text/html")]),
        ("GET", P, vec![("accept", "application/json")]),
        ("GET", P, vec![("sec-fetch-mode", "cors"), ("accept", "*/*")]),
        ("GET", "//evil.example/x", vec![("accept", "text/html")]),
        ("GET", "/api/status", vec![]),
        ("GET", "/api/status", vec![("cookie", &junk), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "cors")]),
        // a WebSocket handshake as Chromium sends it: the cookie and `Origin`, no `Sec-Fetch-*` — from another port of the host
        // the cookie does not ride, from the panel's own origin it does; `null` is no origin of ours
        ("GET", "/api/projects/alpha/events", vec![("cookie", &valid), ("origin", "https://box.example:8452"), ("upgrade", "websocket"), ("connection", "upgrade")]),
        ("GET", "/api/projects/alpha/events", vec![("cookie", &valid), ("origin", "https://box.example"), ("upgrade", "websocket"), ("connection", "upgrade")]),
        ("GET", "/api/projects/alpha/events", vec![("cookie", &valid), ("origin", "null"), ("upgrade", "websocket"), ("connection", "upgrade")]),
        ("GET", "/api/projects/alpha/events", vec![("cookie", &junk), ("origin", "https://box.example"), ("upgrade", "websocket"), ("connection", "upgrade")]),
        ("GET", "/manifest.webmanifest", vec![]),
        ("GET", "/login", vec![("sec-fetch-mode", "navigate")]),
        ("POST", "/api/status", vec![]),
    ];
    let mut seen = std::collections::BTreeSet::new();
    for mode in [PanelLogin::Off, PanelLogin::Report, PanelLogin::Enforce] {
        h.s.login.set_mode(mode, "test").unwrap();
        for (m, target, hs) in &cases {
            let what = format!("{mode:?} {m} {target} {hs:?}");
            let c0 = counts(&h);
            let mw = of_middleware(&call_on(&h.app, m, target, hs, None).await);
            let c1 = counts(&h);
            let r = ask(&h, &facts_of(m, target, hs)).await;
            let c2 = counts(&h);
            let route = of_route(&r);
            assert_eq!(mw, route, "{what}: {}", r.text);
            assert_eq!(r.body["mode"].as_str(), Some(mode.as_str()), "{what}");
            // the same reason counted: the middleware's as the core's, the route's as the service's
            assert_eq!(minus(c1.1, c0.1), [0, 0, 0], "{what}: the middleware's request is not the service's");
            assert_eq!(minus(c1.0, c0.0), minus(c2.1, c1.1), "{what}: the same reason");
            assert_eq!(minus(c2.0, c1.0), minus(c2.1, c1.1), "{what}: the service's share is in the totals");
            let why = r.body["why"].as_str();
            let counted = minus(c2.1, c1.1);
            assert_eq!(why, [Why::NoCookie, Why::Invalid, Why::CrossSite].iter().zip(counted).find(|(_, n)| *n == 1).map(|(w, _)| w.code()), "{what}: {}", r.text);
            // a session is named only on a pass, for a request that carried the live token
            if r.body["session"]["id"].as_str().is_some() {
                assert!(route == Outcome::Pass && why.is_none() && hs.iter().any(|(k, v)| *k == "cookie" && v.contains(&t)), "{what}: {}", r.text);
                assert_eq!((r.body["session"]["kind"].as_str(), r.body["session"]["device_id"].as_str().map(str::len)), (Some("code"), Some(36)), "{what}");
            }
            seen.insert(match route { Outcome::Pass => "pass", Outcome::Login(_) => "login", Outcome::Refuse => "refuse" });
        }
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["login", "pass", "refuse"], "the table reaches every verdict");
}

/// Whether a session is found, for every way a cookie can come: the core's own `/api/auth/state` says `logged_in` (its
/// handler sees `Caller::Session`), the route names the session — alike in every mode.
#[tokio::test]
async fn the_middleware_and_the_gate_route_find_the_same_session() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let (valid, junk) = (cookie(&t), cookie(&"A".repeat(43)));
    let several = format!("{junk}; {}; {valid}", cookie("short"));
    let ways: Vec<Vec<(&str, &str)>> = vec![
        vec![], vec![("cookie", &valid)], vec![("cookie", &junk)], vec![("cookie", &several)], vec![("cookie", &junk), ("cookie", &valid)],
        vec![("cookie", &valid), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "cors")],
        vec![("cookie", &valid), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")],
        vec![("cookie", &valid), ("sec-fetch-site", "none")],
    ];
    let mut found = 0;
    for mode in [PanelLogin::Off, PanelLogin::Report, PanelLogin::Enforce] {
        h.s.login.set_mode(mode, "test").unwrap();
        for hs in &ways {
            let mw = call_on(&h.app, "GET", "/api/auth/state", hs, None).await.body["logged_in"].as_bool().unwrap();
            let r = ask(&h, &facts_of("GET", "/api/auth/state", hs)).await;
            assert_eq!(mw, r.body["session"]["id"].is_string(), "{mode:?} {hs:?}: {}", r.text);
            found += mw as usize;
        }
    }
    assert_eq!(found, 3 * 5, "five ways carry an honoured live session, in each mode");
}

/// The route answers only a question signed with the install key, on loopback, without a browser's marks: no MAC, the bare
/// key in its place, a MAC under another key or over another body, a time more than 30 s off, a nonce that is not one, a
/// browser mark, a foreign host name — a signed 404 with nothing in it; the bare key is never asked for, not even when the loopback
/// listener asks every other request for it (`CLOUDD_LOOPBACK_KEY=enforce`). On the edge's socket and every other listener
/// the route is not there at all.
#[tokio::test]
async fn the_gate_route_answers_only_a_question_signed_with_the_key_on_loopback() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let f = facts_of("GET", "/agents/api/settings", &[("cookie", &cookie(&t))]);
    assert_eq!(ask(&h, &f).await.body["decision"], "pass");
    let body = serde_json::to_vec(&f).unwrap();
    let now = login::now_secs();
    let with = |extra: (&'static str, String)| { let mut hs = signed(&h.key, &nonce(), now, &body); hs.push(extra); hs };
    let other_key = "0".repeat(h.key.len());
    let cases: Vec<(&str, Vec<(&str, String)>, Vec<u8>)> = vec![
        ("no MAC at all", vec![("host", "127.0.0.1:7100".into())], body.clone()),
        ("the bare key instead of a MAC", vec![("host", "127.0.0.1:7100".into()), (crate::api::INTERNAL_KEY_HEADER, h.key.clone())], body.clone()),
        ("a MAC under another key", signed(&other_key, &nonce(), now, &body), body.clone()),
        ("a MAC over another body", signed(&h.key, &nonce(), now, b"{}"), body.clone()),
        ("a time 31 s behind", signed(&h.key, &nonce(), now - 31, &body), body.clone()),
        ("a time 31 s ahead", signed(&h.key, &nonce(), now + 31, &body), body.clone()),
        ("a nonce that is not hex", signed(&h.key, &"z".repeat(32), now, &body), body.clone()),
        ("a short nonce", signed(&h.key, "0123", now, &body), body.clone()),
        ("a cookie", with(("cookie", "a=1".into())), body.clone()),
        ("fetch metadata", with(("sec-fetch-site", "same-origin".into())), body.clone()),
        ("an origin", with(("origin", "https://box.example".into())), body.clone()),
    ];
    for (what, hs, b) in &cases {
        let r = raw_ask(&h.lo, hs, b).await;
        // refused with nothing in it — and unsigned (a question whose own MAC does not verify gets no MAC of the core over a
        // nonce of the asker's choosing); the service takes an unsigned answer for the core not answering
        assert_eq!((r.status, r.text.as_str(), r.headers.contains_key(login::GATE_MAC_HEADER)), (StatusCode::NOT_FOUND, "", false), "{what}");
    }
    let mut foreign = signed(&h.key, &nonce(), now, &body);
    foreign[0] = ("host", "rebound.example:7100".into());
    assert_eq!(raw_ask(&h.lo, &foreign, &body).await.status, StatusCode::NOT_FOUND, "a foreign host name");
    // within the 30 s either way: answered
    for at in [now - 29, now + 29] { assert_eq!(raw_ask(&h.lo, &signed(&h.key, &nonce(), at, &body), &body).await.body["decision"], "pass"); }
    // the loopback listener that asks every other request for the key: the gate route is answered without it, and not
    // counted as a keyless request
    let mut s2 = h.s.clone();
    s2.loopback = std::sync::Arc::new(crate::api::LoopbackKeyState::new(crate::config::LoopbackKey::Enforce));
    let strict = crate::api::tcp_router(s2.clone(), crate::api::router(s2.clone()), Some("127.0.0.1:7100".parse().unwrap()));
    assert_eq!(raw_ask(&strict, &signed(&h.key, &nonce(), now, &body), &body).await.body["decision"], "pass");
    assert_eq!(s2.loopback.keyless(), 0);
    assert_eq!(call_on(&strict, "GET", "/api/events", &[("host", "127.0.0.1:7100")], None).await.status, StatusCode::UNAUTHORIZED, "every other route still asks for the key");
    let s = &h.s;
    for (what, app) in [("the edge's socket", crate::api::router(s.clone())), ("every address", crate::api::tcp_router(s.clone(), crate::api::router(s.clone()), Some("0.0.0.0:7100".parse().unwrap()))),
                        ("an operator's address", crate::api::tcp_router(s.clone(), crate::api::router(s.clone()), Some("172.17.0.1:7100".parse().unwrap()))), ("the docker bridge", crate::api::bridge_router(s, crate::api::router(s.clone())))] {
        let r = raw_ask(&app, &signed(&h.key, &nonce(), now, &body), &body).await;
        assert!(r.body.get("decision").is_none(), "{what}: {} {}", r.status, r.text);
        let mut hs = signed(&h.key, &nonce(), now, &body);
        hs.push(("cookie", cookie(&t)));
        let r = raw_ask(&app, &hs, &body).await;
        assert!(r.body.get("decision").is_none(), "{what} with a session: {} {}", r.status, r.text);
    }
}

/// The sliding re-issue reaches the service as which of its hashes was the session's and the attributes to set the cookie
/// with — the core holds no token of the service's requests, and none is in any answer; once a day; the session is named.
#[tokio::test]
async fn the_gate_route_slides_the_cookie_by_index_and_names_the_session() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let f = facts_of("GET", "/agents/", &[("cookie", &format!("{}; {}", cookie(&"B".repeat(43)), cookie(&t))), ("sec-fetch-site", "none"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")]);
    let r = ask(&h, &f).await;
    assert_eq!((r.body["decision"].as_str(), r.body.get("reissue"), r.body["session"]["kind"].as_str()), (Some("pass"), None, Some("code")), "{}", r.text);
    assert!(r.headers.get("cache-control").is_some_and(|v| v == "no-store"));
    h.s.login.advance(login::REISSUE_EVERY + 1);
    let r = ask(&h, &f).await;
    assert_eq!(r.body["reissue"], json!({ "cookie": 1, "attributes": "Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000" }), "{}", r.text);
    assert!(r.body.get("set_cookie").is_none() && !r.text.contains(&t), "no token in the answer");
    assert_eq!(ask(&h, &f).await.body.get("reissue"), None, "once a day");
    // a revoked session stops passing at once
    h.s.login.logout(r.body["session"]["id"].as_str().unwrap()).unwrap();
    let r = ask(&h, &f).await;
    assert_eq!((r.body["decision"].as_str(), r.body["why"].as_str(), r.body["login_url"].as_str()), (Some("login"), Some("invalid"), Some("https://box.example/login?next=%2Fagents%2F")));
}

/// Facts that do not fit are refused with one word and nothing of them echoed: too many cookie values, a value or a path too
/// long, a path that is not one, a method that is not one, a body that is not the facts.
#[tokio::test]
async fn the_gate_route_refuses_facts_that_do_not_fit() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let base = facts_of("GET", "/agents/", &[("cookie", &cookie(&t))]);
    let with = |k: &str, v: Value| { let mut f = base.clone(); f[k] = v; f };
    for (what, f) in [("nine cookie values", with("cookies", json!(vec![hashed(&t); 9]))), ("a cookie value in clear, not its hash", with("cookies", json!([t.clone()]))), ("a hash cut short", with("cookies", json!([hashed(&t)[..63].to_string()]))), ("a hash that is not hex", with("cookies", json!(["g".repeat(64)]))), ("a long path", with("path", json!(format!("/{}", "a".repeat(8192))))),
                      ("a path without a slash", with("path", json!("agents/"))), ("an empty method", with("method", json!(""))), ("a method with a space", with("method", json!("GE T"))), ("a long word", with("sec_fetch_site", json!("s".repeat(65)))), ("a long origin", with("origin", json!("o".repeat(8193)))), ("a long host", with("host", json!("h".repeat(8193)))), ("an origin that is not text", with("origin", json!(7))),
                      ("no method", { let mut f = base.clone(); f.as_object_mut().unwrap().remove("method"); f }), ("a list", json!([t.clone()])), ("cookies as text", with("cookies", json!(t.clone())))] {
        let r = ask(&h, &f).await;
        assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_request")), "{what}: {}", r.text);
        assert!(!r.text.contains(&t) && !r.text.contains("GE T"), "{what}: nothing echoed");
    }
    // eight values are fine, the live one last
    let mut eight = vec![hashed(&"B".repeat(43)); 7];
    eight.push(hashed(&t));
    assert_eq!(ask(&h, &with("cookies", json!(eight))).await.body["decision"], "pass");
    // `origin` and `host` are taken and looked at: without `Sec-Fetch-Site`, the cookie rides only from the request's own
    // origin; without them — as before
    let mut f = with("origin", json!("https://box.example:8452"));
    f["host"] = json!("box.example:8445");
    assert_eq!(ask(&h, &f).await.body["decision"], "refuse");
    f["origin"] = json!("https://box.example:8445");
    assert_eq!(ask(&h, &f).await.body["decision"], "pass");
    let mut f = base.clone();
    for k in ["origin", "host", "query", "accept", "sec_fetch_site", "sec_fetch_mode", "sec_fetch_dest", "public"] { f.as_object_mut().unwrap().remove(k); }
    assert_eq!(ask(&h, &f).await.body["decision"], "pass");
}

/// `report`: the requests the service asked about are counted in the totals and apart, the perimeter view shows both, and the
/// log line names the service — the core's own line is as it was.
#[tokio::test]
async fn report_counts_the_services_requests_apart_and_logs_them_by_who_asked() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    h.s.login.set_mode(PanelLogin::Report, "test").unwrap();
    assert_eq!(call_on(&h.app, "GET", "/api/events", &[], None).await.status, StatusCode::OK);
    for f in [facts_of("GET", "/agents/api/workspaces", &[]), facts_of("GET", "/agents/api/workspaces", &[("cookie", &cookie(&"C".repeat(43)))]), facts_of("POST", "/agents/api/bots", &[("cookie", &cookie(&t)), ("sec-fetch-site", "same-site")])] {
        let r = ask(&h, &f).await;
        assert_eq!((r.body["decision"].as_str(), r.body["mode"].as_str()), (Some("pass"), Some("report")), "{}", r.text);
    }
    // a public route of the service is not counted
    let mut public = facts_of("GET", "/agents/api/health", &[]);
    public["public"] = json!(true);
    let r = ask(&h, &public).await;
    assert!(r.body["mode_counter"].as_i64().is_some_and(|c| c > 0), "{}", r.text);
    assert_eq!(r.body, json!({ "mode": "report", "mode_counter": r.body["mode_counter"], "decision": "pass" }));
    let v = h.s.panel_login_view();
    assert_eq!((v["without_session"].clone(), v["without_session_agents"].clone()), (json!({ "no_cookie": 2, "invalid": 1, "cross_site": 1 }), json!({ "no_cookie": 1, "invalid": 1, "cross_site": 1 })));
    let r = login::Report::default();
    let now = std::time::Instant::now();
    assert_eq!(r.note(Why::NoCookie, Via::Core, "GET", "/api/events/x/y", false, now).unwrap(), "panel sign-in (report mode): a request without a cookie was let through: GET \"/api/events/x\" (such requests in all: 1); in the enforce mode it would be refused");
    assert_eq!(r.note(Why::Invalid, Via::Core, "GET", "/api/events", true, now).unwrap(), "panel sign-in: a request with an invalid session was refused: GET \"/api/events\" (such requests in all: 1)");
    assert_eq!(r.note(Why::NoCookie, Via::Agents, "GET", "/api/events/x/y", true, now).unwrap(), "panel sign-in (the “Agents” service): a request without a cookie was refused: GET \"/api/events/x\" (such requests in all: 2)", "another kind: its own line in the same minute");
    assert!(r.note(Why::NoCookie, Via::Agents, "GET", "/api/events/x/z", true, now).is_none(), "the same kind within the minute");
    assert_eq!((r.counts(), r.agents_counts()), (json!({ "no_cookie": 3, "invalid": 1, "cross_site": 0 }), json!({ "no_cookie": 2, "invalid": 0, "cross_site": 0 })));
}

// ---------------------------------------------------------------------------------------------------------------------
// A connection let in on a session ends with it — and nothing changes with the login off or in report

/// `router` behind the core's gate, over the login of `h`.
fn gated(h: &H, router: axum::Router) -> axum::Router { router.layer(axum::middleware::from_fn_with_state(login::Gate { login: h.s.login.clone(), key: None }, login::gate)) }

async fn serve(r: axum::Router) -> std::net::SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
    a
}

/// An adapter's WebSocket that echoes every text frame and stays open.
async fn echo_upstream() -> std::net::SocketAddr {
    use futures_util::{SinkExt, StreamExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            tokio::spawn(async move {
                let Ok(mut s) = tokio_tungstenite::accept_async(tcp).await else { return };
                while let Some(Ok(m)) = s.next().await { if m.is_text() && s.send(m).await.is_err() { break } }
            });
        }
    });
    a
}

/// A route relaying a WebSocket to `up` the way the core's terminal, conversation and event sockets do
/// (`api::relay_upgrade`), and a route answering whether the gate tied the request.
fn sockets(up: std::net::SocketAddr) -> axum::Router {
    axum::Router::new()
        .route("/api/projects/alpha/ptys/p1/ws", axum::routing::get(move |tie: crate::api::Tied, ws: axum::extract::ws::WebSocketUpgrade| async move {
            let (upstream, _) = tokio_tungstenite::connect_async(format!("ws://{up}/")).await.unwrap();
            crate::api::relay_upgrade(ws, upstream, None, tie.map(|t| t.0))
        }))
        .route("/api/tied", axum::routing::get(|tie: crate::api::Tied| async move { axum::Json(json!(tie.is_some())) }))
}

/// A client WebSocket with the session `token`.
async fn ws_with(addr: std::net::SocketAddr, token: &str) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{addr}/api/projects/alpha/ptys/p1/ws").into_client_request().unwrap();
    req.headers_mut().insert("cookie", cookie(token).parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

/// Whether the socket still relays: a frame there and back within a second.
async fn relays(c: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) -> bool {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    if c.send(Message::Text("ping".into())).await.is_err() { return false }
    matches!(tokio::time::timeout(std::time::Duration::from_secs(1), c.next()).await, Ok(Some(Ok(Message::Text(t)))) if t.as_str() == "ping")
}

/// Whether the socket was closed by the core within a second — sooner than the generation check (`GENERATION_EVERY`): a
/// change made in this process wakes the watcher at once.
async fn closed(c: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) -> bool {
    use futures_util::StreamExt;
    matches!(tokio::time::timeout(std::time::Duration::from_secs(1), c.next()).await, Ok(None | Some(Err(_)) | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))))
}

/// A new device paired by code and its session token.
fn another_session(h: &H) -> String {
    let (code, _) = h.s.login.issue_code("server", true).unwrap();
    h.s.login.pair_plain(&code, "Tablet", "invented-agent", "box.example").unwrap().0.expose().to_string()
}

/// The gate ties a request to its session only while the login is enforced and a session let it in: with the login `off`
/// or in `report` — a session or not — nothing is put on it.
#[tokio::test]
async fn only_a_session_in_enforce_ties_a_request() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let app = gated(&h, sockets("127.0.0.1:9".parse().unwrap()));
    for (mode, tied) in [(PanelLogin::Off, false), (PanelLogin::Report, false), (PanelLogin::Enforce, true)] {
        h.s.login.set_mode(mode, "test").unwrap();
        assert_eq!(call_on(&app, "GET", "/api/tied", &[("cookie", &cookie(&t))], None).await.body, json!(tied), "{mode:?} with the session");
        if mode != PanelLogin::Enforce { assert_eq!(call_on(&app, "GET", "/api/tied", &[], None).await.body, json!(false), "{mode:?} without one"); }
    }
    assert_eq!(h.s.login.watchers.load(std::sync::atomic::Ordering::Relaxed), 0, "a tie is not a watcher until a connection is tied");
}

/// A terminal's (a conversation's, the events') WebSocket let in on the owner's session while the login is enforced: it
/// relays, and the logout of that session closes it at once. With the login `off` or in `report` the same socket is not
/// watched at all — no watcher is made — and the end of its session leaves it relaying.
#[tokio::test]
async fn a_websocket_ends_with_its_session_in_enforce_and_is_left_alone_with_the_login_off_or_in_report() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let addr = serve(gated(&h, sockets(echo_upstream().await))).await;
    let watchers = || h.s.login.watchers.load(std::sync::atomic::Ordering::Relaxed);
    let mut c = ws_with(addr, &t).await;
    assert!(relays(&mut c).await);
    assert_eq!(watchers(), 1);
    let id = h.s.login.verify_token(&t).unwrap().session_id;
    h.s.login.logout(&id).unwrap();
    assert!(closed(&mut c).await, "the logout closed the terminal at once");
    for mode in [PanelLogin::Off, PanelLogin::Report] {
        let t2 = another_session(&h);
        h.s.login.set_mode(mode, "test").unwrap();
        let mut c = ws_with(addr, &t2).await;
        assert!(relays(&mut c).await, "{mode:?}");
        assert_eq!(watchers(), 1, "{mode:?}: no watcher was made");
        h.s.login.logout(&h.s.login.verify_token(&t2).unwrap().session_id).unwrap();
        assert!(relays(&mut c).await, "{mode:?}: the socket lives on as before the login");
        h.s.login.set_mode(PanelLogin::Enforce, "test").unwrap();
    }
}

/// An event stream (the chat's answer through the core) let in on a session ends with it: at the end of an automation
/// session's time, and after a revocation another process wrote to the store (`cloudd login revoke` — seen by the generation
/// check within `GENERATION_EVERY`). With the login `off` it is not wrapped at all.
#[tokio::test]
async fn an_event_stream_ends_at_its_sessions_end_and_after_a_revocation_by_another_process() {
    use futures_util::StreamExt;
    let h = harness();
    let t = enforce_with_code_device(&h);
    let stream = || axum::body::Body::from_stream(futures_util::stream::unfold(0u64, |n| async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(format!("data: {n}\n\n"))), n + 1))
    }));
    let app = gated(&h, axum::Router::new().route("/api/llm/routes/r1/chat", axum::routing::post(move || async move { ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], stream()) })));
    let open = |token: String| { let app = app.clone(); async move {
        let req = Request::builder().method("POST").uri("/api/llm/routes/r1/chat").header("host", "box.example").header("cookie", cookie(&token)).body(Body::empty()).unwrap();
        let r = app.oneshot(req).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.into_body().into_data_stream()
    } };
    let ends = |mut s: axum::body::BodyDataStream, within: u64| async move {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(within);
        loop {
            match tokio::time::timeout_at(deadline.into(), s.next()).await { Ok(None) => return true, Ok(Some(_)) => continue, Err(_) => return false }
        }
    };
    // an automation session of one hour: past its end, the stream stops at once
    let auto = crate::login_api::op(&h.s.login, &crate::login_api::CliOp::Session { name: "ci".into(), ttl_secs: 3600 }).unwrap()["token"].as_str().unwrap().to_string();
    let mut s = open(auto).await;
    assert!(s.next().await.is_some());
    h.s.login.advance(3601);
    assert!(ends(s, 1).await, "past the session's end");
    // another process disables the device of the session: the store's generation moves, the core reads it again
    let s = open(t.clone()).await;
    let device = h.s.login.verify_token(&t).unwrap().device_id;
    let other = Login::load(h.s.store.clone(), None, None);
    other.disable(&device, false).unwrap();
    assert!(ends(s, 2 * login::GENERATION_EVERY as u64 + 2).await, "a revocation written by another process");
    // the login off: the stream is not wrapped, no watcher is made, and it runs on
    let t2 = another_session(&h);
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let before = h.s.login.watchers.load(std::sync::atomic::Ordering::Relaxed);
    let mut s = open(t2.clone()).await;
    h.s.login.logout(&h.s.login.verify_token(&t2).unwrap().session_id).unwrap();
    for _ in 0..5 { assert!(s.next().await.is_some()); }
    assert_eq!(h.s.login.watchers.load(std::sync::atomic::Ordering::Relaxed), before);
}

/// The facts and the decision keep the token out of every `Debug`.
#[test]
fn no_debug_of_the_facts_or_the_decision_shows_a_token() {
    let token = "T0kenT0kenT0kenT0kenT0kenT0kenT0kenT0kenT0k";
    let mut hm = HeaderMap::new();
    hm.insert("cookie", HeaderValue::from_str(&cookie(token)).unwrap());
    let m = axum::http::Method::GET;
    let f = login::Facts::of_request(&m, &hm, "/agents/", None, false);
    assert!(matches!(&f.cookies, login::Cookies::Values(v) if v == &[token]));
    let d = login::Decision { mode: PanelLogin::Enforce, mode_counter: Some(1), verdict: login::Verdict::Login, session: None, reissue: None, why: Some(Why::Invalid), next: Some("%2Fagents%2F".into()) };
    let shown = format!("{f:?} {d:?}");
    assert!(!shown.contains(token) && shown.contains("cookies: 1"), "{shown}");
}

// ---------------------------------------------------------------------------------------------------------------------
// The service's gate against the real core

/// A raw HTTP/1.1 exchange over the unix socket at `path`: the status line of the answer.
async fn over_socket(path: &std::path::Path, req: &[u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(mut s) = tokio::net::UnixStream::connect(path).await else { return "no connection".into() };
    if s.write_all(req).await.is_err() { return "not sent".into() }
    let mut out = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).lines().next().unwrap_or("").to_string()
}

/// A request through the edge's socket of the service: `method path`, the header lines `extra` (any bytes), no body.
fn edge(method: &str, path: &str, extra: &[u8]) -> Vec<u8> { [format!("{method} {path} HTTP/1.1\r\nHost: box.example\r\nConnection: close\r\n").into_bytes(), extra.to_vec(), b"\r\n".to_vec()].concat() }

/// The service's own binary (`AGENTS_BIN`: `cargo build` in `agents/`) in front of this core's real loopback router on
/// 127.0.0.1 — the gate route with its MACs, `login::decide` — reached through its edge socket as a browser reaches it. A
/// stranger sends every hostile shape found (bytes that are not text, words and texts over the limits, nine cookies, a
/// method of 100 characters, `OPTIONS *`, `CONNECT`); after each the owner's request passes at once — the core never
/// answers 400 (that would be a 503 for the stranger) and is never taken for down. A session revoked at the core stops
/// passing within 2 s; a switch of the login from `off` to `enforce` takes effect within 2 s — and ends the hub's
/// WebSocket opened while it was off. Every answer the service believes is signed over its status, and the service keeps
/// the mode with the core's counter of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "runs the service's binary: AGENTS_BIN=<agents/target/debug/cloudos-agents> cargo test -- --ignored"]
async fn the_services_gate_obeys_the_real_core_whatever_a_stranger_sends() {
    let bin = std::env::var("AGENTS_BIN").expect("AGENTS_BIN: the path of cloudos-agents");
    let h = harness();
    let t = enforce_with_code_device(&h);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let core = l.local_addr().unwrap();
    let lo = crate::api::tcp_router(h.s.clone(), crate::api::router(h.s.clone()), Some(core));
    tokio::spawn(async move { axum::serve(l, lo).await.unwrap(); });
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agents.sock");
    let log = std::fs::File::create(dir.path().join("agents.log")).unwrap();
    let mut child = tokio::process::Command::new(&bin)
        .env("AGENTS_LISTEN", "127.0.0.1:0").env("AGENTS_SOCKET", &sock).env("AGENTS_DATA", dir.path().join("data")).env("CLOUDD_URL", format!("http://{core}"))
        .env("CLOUDD_INTERNAL_KEY", h.s.cfg.internal_token_path()).env("RUST_LOG", "cloudos_agents=info").env_remove("AGENTS_LOOPBACK_KEY")
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log).kill_on_drop(true).spawn().unwrap();
    for _ in 0..200 { if sock.exists() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    assert!(sock.exists(), "the service did not start");
    let owner = |method: &str| edge(method, "/agents/api/settings", format!("Cookie: {}\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Mode: cors\r\n", cookie(&t)).as_bytes());
    assert_eq!(over_socket(&sock, &owner("GET")).await, "HTTP/1.1 200 OK");
    let nine = (0..9).map(|i| format!("{}=v{i}", login::COOKIE)).collect::<Vec<_>>().join("; ");
    let ff = [b"Sec-Fetch-Site: ".to_vec(), vec![0xFF; 22], b"\r\n".to_vec()].concat();
    let hostile: Vec<(&str, Vec<u8>, &str)> = vec![
        ("Sec-Fetch-Site of 22 bytes 0xFF", edge("GET", "/agents/api/settings", &ff), "HTTP/1.1 401 Unauthorized"),
        ("the same to the health route", edge("GET", "/agents/api/health", &ff), "HTTP/1.1 200 OK"),
        ("the same with a junk cookie to the health route", edge("GET", "/agents/api/health", &[ff.clone(), format!("Cookie: {}\r\n", cookie(&"J".repeat(43))).into_bytes()].concat()), "HTTP/1.1 200 OK"),
        ("a Sec-Fetch-Mode of 200 bytes", edge("GET", "/agents/api/settings", format!("Sec-Fetch-Mode: {}\r\n", "a".repeat(200)).as_bytes()), "HTTP/1.1 401 Unauthorized"),
        ("an Origin with UTF-8", edge("GET", "/agents/api/settings", "Origin: https://é.example\r\n".as_bytes()), "HTTP/1.1 401 Unauthorized"),
        ("an Accept of bytes that are not text", edge("GET", "/agents/api/settings", b"Accept: text/html\xff\r\n"), "HTTP/1.1 401 Unauthorized"),
        ("a path of 9000 bytes", edge("GET", &format!("/agents/api/{}", "x".repeat(9000)), b""), "HTTP/1.1 401 Unauthorized"),
        ("a query of 9000 bytes", edge("GET", &format!("/agents/api/settings?{}", "q".repeat(9000)), b""), "HTTP/1.1 401 Unauthorized"),
        ("a Host of 9000 bytes", [format!("GET /agents/api/settings HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", "h".repeat(9000)).into_bytes()].concat(), "HTTP/1.1 401 Unauthorized"),
        ("nine cookies of ours", edge("GET", "/agents/api/settings", format!("Cookie: {nine}\r\n").as_bytes()), "HTTP/1.1 401 Unauthorized"),
        ("a method of 100 characters", edge(&"X".repeat(100), "/agents/api/settings", b""), "HTTP/1.1 401 Unauthorized"),
        ("OPTIONS *", edge("OPTIONS", "*", b""), "HTTP/1.1 401 Unauthorized"),
        ("CONNECT", b"CONNECT box.example:443 HTTP/1.1\r\nHost: box.example:443\r\nConnection: close\r\n\r\n".to_vec(), "HTTP/1.1 401 Unauthorized"),
    ];
    let methods = ["GET", "HEAD", "PUT", "DELETE", "PATCH", "OPTIONS"];
    for (i, (what, req, want)) in hostile.iter().enumerate() {
        assert_eq!(over_socket(&sock, req).await, *want, "{what}");
        // the owner at once, with facts the service has not remembered (another method): asked and let in
        let o = over_socket(&sock, &owner(methods[i % methods.len()])).await;
        assert!(!o.contains(" 503 ") && !o.contains(" 401 "), "{what}: the owner got {o}");
    }
    // a session revoked at the core stops passing within 2 s, the stranger hammering all the while
    let stranger = tokio::spawn({ let sock = sock.clone(); let ff = ff.clone(); async move { for _ in 0..60 { over_socket(&sock, &edge("GET", "/agents/api/health", &ff)).await; tokio::time::sleep(std::time::Duration::from_millis(50)).await; } } });
    let id = h.s.login.verify_token(&t).unwrap().session_id;
    h.s.login.logout(&id).unwrap();
    let started = std::time::Instant::now();
    while over_socket(&sock, &owner("GET")).await != "HTTP/1.1 401 Unauthorized" { assert!(started.elapsed() < std::time::Duration::from_millis(2500), "the revoked session still passes"); tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
    // the login off, then on again: a stranger is let in while it is off and refused within 2 s of the switch
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let plain = edge("GET", "/agents/api/settings", b"");
    let started = std::time::Instant::now();
    while over_socket(&sock, &plain).await != "HTTP/1.1 200 OK" { assert!(started.elapsed() < std::time::Duration::from_millis(2500), "the login off did not take"); tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
    // the hub's WebSocket opened while the login is off — no session — ends when the switch to enforce is seen
    use futures_util::StreamExt;
    let unix = tokio::net::UnixStream::connect(&sock).await.unwrap();
    let (mut hub, _) = tokio_tungstenite::client_async("ws://box.example/agents/api/hub", unix).await.expect("the hub with the login off");
    assert!(matches!(hub.next().await, Some(Ok(tokio_tungstenite::tungstenite::Message::Text(_)))), "the hub's first frame");
    h.s.login.set_mode(PanelLogin::Enforce, "test").unwrap();
    let started = std::time::Instant::now();
    while over_socket(&sock, &plain).await != "HTTP/1.1 401 Unauthorized" { assert!(started.elapsed() < std::time::Duration::from_millis(2500), "the switch to enforce did not take within 2 s"); tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
    let ended = tokio::time::timeout(std::time::Duration::from_secs(3), async { loop { match hub.next().await { Some(Ok(m)) if !m.is_close() => continue, _ => return } } }).await;
    assert!(ended.is_ok(), "the hub's WebSocket opened with the login off ended with the switch to enforce");
    // the service keeps the mode with the core's own counter of it
    let kept = std::fs::read_to_string(dir.path().join("data").join("panel-login-mode")).unwrap_or_default();
    assert_eq!(kept, format!("enforce {}", h.s.store.login_mode_counter().unwrap()), "the service's mode file");
    stranger.await.unwrap();
    // what the service counted as the core not answering: nothing
    let said = std::fs::read_to_string(dir.path().join("agents.log")).unwrap_or_default();
    assert!(!said.contains("the core did not answer the question about the sign-in"), "the service took the core for down");
    let _ = child.kill().await;
}

// ---------------------------------------------------------------------------------------------------------------------
// The gate route signs everything; the owner's decisions; connections opened before the login was enforced

/// Every answer to a question the service signed is signed over its status, the question's nonce and its body — facts that
/// do not fit (a 400) as well as a decision — and the status is covered: the same body and MAC under another status do not
/// verify. A question whose own MAC does not verify — under another key, with a nonce of the asker's choosing, dated
/// `i64::MIN` (without a panic), or too big to check — gets an unsigned answer: nobody without the key gets the core's MAC
/// over anything.
#[tokio::test]
async fn the_gate_route_signs_its_answers_to_the_services_questions_only() {
    let h = harness();
    enforce_with_code_device(&h);
    let now = login::now_secs();
    let bad = br#"{"method":"GET"}"#;
    let n = nonce();
    let r = raw_ask(&h.lo, &signed(&h.key, &n, now, bad), bad).await;
    assert_eq!((r.status, r.body["code"].as_str(), answer_signed(&h, &n, &r)), (StatusCode::BAD_REQUEST, Some("bad_request"), true), "facts that do not fit");
    let big = vec![b' '; crate::login_api::BODY_MAX + 1];
    let r = raw_ask(&h.lo, &signed(&h.key, &nonce(), now, &big), &big).await;
    assert_eq!((r.status, r.headers.contains_key(login::GATE_MAC_HEADER)), (StatusCode::PAYLOAD_TOO_LARGE, false), "a question too big to check");
    let other_key = "0".repeat(h.key.len());
    let chosen = format!("{:032x}", 0xabc0);
    let r = raw_ask(&h.lo, &signed(&other_key, &chosen, now, b"{}"), b"{}").await;
    assert_eq!((r.status, r.headers.contains_key(login::GATE_MAC_HEADER)), (StatusCode::NOT_FOUND, false), "a nonce of the asker's choosing, signed without the key");
    let mut hs = signed(&h.key, &nonce(), now, b"{}");
    hs[2] = (login::GATE_TIME_HEADER, i64::MIN.to_string());
    let r = raw_ask(&h.lo, &hs, b"{}").await;
    assert_eq!((r.status, r.headers.contains_key(login::GATE_MAC_HEADER)), (StatusCode::NOT_FOUND, false), "a time of i64::MIN");
    let (r, n) = ask_n(&h, &facts_of("GET", "/agents/", &[])).await;
    let mac = r.headers[login::GATE_MAC_HEADER].to_str().unwrap().to_string();
    for other in [StatusCode::NOT_FOUND, StatusCode::BAD_REQUEST, StatusCode::INTERNAL_SERVER_ERROR] {
        assert_ne!(mac, hex(&login::gate_mac(&h.key, login::GATE_ANSWER, &[other.as_str().as_bytes(), n.as_bytes(), r.text.as_bytes()])), "{other}: the status is in the MAC");
    }
}

/// Every route that uses the owner's rule (`api::owner_only`) — found in the source, so a new one is walked too — refuses a
/// script's session (`cloudd login session`) with 403 and the owner-facing text, before anything is done; the rule takes a
/// code device's session and the owner's.
#[tokio::test]
async fn every_owner_only_route_refuses_a_scripts_session() {
    let h = harness();
    enforce_with_code_device(&h);
    let auto = crate::login_api::op(&h.s.login, &crate::login_api::CliOp::Session { name: "ci".into(), ttl_secs: 600 }).unwrap()["token"].as_str().unwrap().to_string();
    let src = include_str!("api.rs");
    let guarded: Vec<String> = regex_lite::Regex::new(r"(?s)async fn ([a-z_]+)\([^{]*?\{\n    if let Some\(refused\) = owner_only\(").unwrap().captures_iter(src).map(|c| c[1].to_string()).collect();
    assert!(guarded.len() >= 7, "{guarded:?}");
    let body = &src[src.find("pub fn router(svc: Service) -> Router {").unwrap()..];
    let mut walked = 0;
    for handler in &guarded {
        let re = regex_lite::Regex::new(&format!(r#"\.route\("([^"]+)",[^\n]*?\b(get|post|put|delete|patch)\({handler}\)"#)).unwrap();
        let c = re.captures(body).unwrap_or_else(|| panic!("no route for {handler}"));
        let path = format!("/api{}", regex_lite::Regex::new(r"\{[^}]+\}").unwrap().replace_all(&c[1], "x"));
        let method = c[2].to_uppercase();
        // a body each extractor before the rule takes (the rule runs in the handler, after them)
        let json = json!({ "accepted": [], "scope": "own", "url": "https://updates.example/channel.json", "file": "x.tar.gz" });
        let r = call_on(&h.app, &method, &format!("{path}?name=x.tar.gz"), &[("cookie", &cookie(&auto)), ("content-type", "application/json")], Some(&json)).await;
        assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::FORBIDDEN, Some(crate::api::OWNER_ONLY_SCRIPT.now())), "{method} {path} ({handler}): {}", r.text);
        walked += 1;
    }
    assert_eq!(walked, guarded.len());
}

/// An adapter's WebSocket that echoes every text frame, closes on `bye`, and counts the connections that ended.
async fn counted_upstream() -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicUsize>) {
    use futures_util::{SinkExt, StreamExt};
    let ended = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    let e = ended.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            let e = e.clone();
            tokio::spawn(async move {
                if let Ok(mut s) = tokio_tungstenite::accept_async(tcp).await {
                    while let Some(Ok(m)) = s.next().await {
                        if m.is_text() && m.to_text().unwrap_or("") == "bye" { let _ = s.close(None).await; break }
                        if m.is_text() && s.send(m).await.is_err() { break }
                    }
                }
                e.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
        }
    });
    (a, ended)
}

/// A client WebSocket without a cookie.
async fn ws_plain(addr: std::net::SocketAddr) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    tokio_tungstenite::connect_async(format!("ws://{addr}/api/projects/alpha/ptys/p1/ws")).await.unwrap().0
}

/// What a client sees of a relayed WebSocket over its whole life: two frames there and back, then — `client_ends` — it closes
/// and the adapter's side ends; or the adapter closes (`bye`) and the client sees the end.
async fn life(addr: std::net::SocketAddr, ended: &std::sync::atomic::AtomicUsize, client_ends: bool) -> Vec<String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let mut c = ws_plain(addr).await;
    let mut seen = vec![];
    for m in ["a", "b"] {
        c.send(Message::Text(m.into())).await.unwrap();
        seen.push(format!("{:?}", tokio::time::timeout(std::time::Duration::from_secs(1), c.next()).await.ok().flatten().and_then(|m| m.ok()).map(|m| m.to_string())));
    }
    let before = ended.load(std::sync::atomic::Ordering::SeqCst);
    if client_ends {
        c.close(None).await.unwrap();
        let t0 = std::time::Instant::now();
        while ended.load(std::sync::atomic::Ordering::SeqCst) == before && t0.elapsed() < std::time::Duration::from_secs(2) { tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        seen.push(format!("the adapter's side ended: {}", ended.load(std::sync::atomic::Ordering::SeqCst) > before));
    } else {
        c.send(Message::Text("bye".into())).await.unwrap();
        let end = tokio::time::timeout(std::time::Duration::from_secs(2), async { loop { match c.next().await { Some(Ok(m)) if !m.is_close() => continue, _ => return true } } }).await;
        seen.push(format!("the client saw the end: {}", end.unwrap_or(false)));
    }
    seen
}

/// With the login off, a WebSocket let in without a session behaves and ends exactly as one served before the login
/// existed — the same frames, the client's close ends the adapter's side, the adapter's close reaches the client — and no
/// session watcher is made; while it is open it is counted, and it is counted no more when it ends.
#[tokio::test]
async fn with_the_login_off_a_websocket_relays_and_ends_exactly_as_before() {
    let h = harness();
    let (up, ended) = counted_upstream().await;
    let tied = serve(gated(&h, sockets(up))).await;
    let before = serve(axum::Router::new().route("/api/projects/alpha/ptys/p1/ws", axum::routing::get(move |ws: axum::extract::ws::WebSocketUpgrade| async move {
        let (upstream, _) = tokio_tungstenite::connect_async(format!("ws://{up}/")).await.unwrap();
        crate::api::relay_upgrade(ws, upstream, None, None)
    }))).await;
    assert_eq!(h.s.login.mode(), PanelLogin::Off);
    for client_ends in [true, false] {
        let then = life(before, &ended, client_ends).await;
        let now = life(tied, &ended, client_ends).await;
        assert_eq!(now, then, "client_ends={client_ends}");
        assert!(then.iter().all(|s| !s.contains("None") && !s.contains("false")), "{then:?}");
    }
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!((h.s.login.untied_open(), h.s.login.watchers.load(std::sync::atomic::Ordering::Relaxed)), (0, 0), "nothing left open, no watcher made");
}

/// A WebSocket let in without a session — a stranger's with the login off, the owner's in `report` — ends when the login
/// becomes `enforce`: at once when this core changes the mode; within the generation check when `cloudd login on` writes the
/// store in another process, though no request comes.
#[tokio::test]
async fn a_websocket_let_in_without_a_session_ends_when_the_login_is_enforced() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let addr = serve(gated(&h, sockets(echo_upstream().await))).await;
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let mut c = ws_plain(addr).await;
    assert!(relays(&mut c).await);
    assert_eq!(h.s.login.untied_open(), 1);
    h.s.login.set_mode(PanelLogin::Enforce, "test").unwrap();
    assert!(closed(&mut c).await, "the stranger's terminal, at the switch");
    h.s.login.set_mode(PanelLogin::Report, "test").unwrap();
    let mut c = ws_with(addr, &t).await;
    assert!(relays(&mut c).await);
    h.s.login.set_mode(PanelLogin::Enforce, "test").unwrap();
    assert!(closed(&mut c).await, "the owner's, opened in report with a session, at the switch");
    // `cloudd login on` from another process, no request after it
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let mut c = ws_plain(addr).await;
    assert!(relays(&mut c).await);
    crate::login_api::op(&Login::load(h.s.store.clone(), None, None), &crate::login_api::CliOp::On).unwrap();
    use futures_util::StreamExt;
    let end = tokio::time::timeout(std::time::Duration::from_secs(2 * login::GENERATION_EVERY as u64 + 2), async { loop { match c.next().await { Some(Ok(m)) if !m.is_close() => continue, _ => return } } }).await;
    assert!(end.is_ok(), "ended by the generation check");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(h.s.login.untied_open(), 0);
}

/// A body that sends `n` bytes, one every 100 ms (on the test's clock).
fn trickle(n: usize) -> Body {
    Body::from_stream(futures_util::stream::unfold(0usize, move |i| async move {
        if i == n { return None }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b" ")), i + 1))
    }))
}

/// A POST of `body` to `path` on the core's socket router, waited for at most `within` of the test's clock: None — no answer.
async fn post_within(h: &H, path: &str, body: Body, within: std::time::Duration) -> Option<axum::response::Response> {
    let req = Request::builder().method("POST").uri(path).header("host", "box.example").header("content-type", "application/json").body(body).unwrap();
    tokio::time::timeout(within, h.app.clone().oneshot(req)).await.ok().map(|r| r.unwrap())
}

/// A caller with neither session nor key has 10 seconds in all to deliver the body of a public route — a body that never
/// finishes, and one that trickles in (a byte every 100 ms for 12 s: the deadline is for the whole body, not for each read),
/// get 408 and `Connection: close` at 10 s. The test waits 11 s of its paused clock at most: without the deadline it fails,
/// it does not hang. With the login off there is no deadline: the 12-second trickle reaches the handler, as before the login.
#[tokio::test(start_paused = true)]
async fn a_strangers_body_gets_10_seconds_in_all_and_none_with_the_login_off() {
    use futures_util::StreamExt;
    let h = harness();
    enforce_with_code_device(&h);
    for path in ["/api/hosts/register", "/api/auth/pair/plain"] {
        for kind in ["stalled", "trickle"] {
            let body = if kind == "stalled" { Body::from_stream(futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b' '; 1000]))]).chain(futures_util::stream::pending())) } else { trickle(120) };
            let t0 = tokio::time::Instant::now();
            let r = post_within(&h, path, body, login::STRANGER_BODY_TIME + std::time::Duration::from_secs(1)).await.unwrap_or_else(|| panic!("{path} {kind}: no answer within 11 s"));
            assert_eq!((r.status(), r.headers().get("connection").and_then(|v| v.to_str().ok())), (StatusCode::REQUEST_TIMEOUT, Some("close")), "{path} {kind}");
            assert!((login::STRANGER_BODY_TIME..login::STRANGER_BODY_TIME + std::time::Duration::from_millis(200)).contains(&t0.elapsed()), "{path} {kind}: {:?}", t0.elapsed());
        }
    }
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    for path in ["/api/hosts/register", "/api/auth/pair/plain"] {
        let t0 = tokio::time::Instant::now();
        let r = post_within(&h, path, trickle(120), std::time::Duration::from_secs(20)).await.unwrap_or_else(|| panic!("{path}: no answer"));
        assert!(!matches!(r.status(), StatusCode::REQUEST_TIMEOUT | StatusCode::SERVICE_UNAVAILABLE), "{path}: the login off — the handler answers ({})", r.status());
        assert!(t0.elapsed() >= std::time::Duration::from_secs(12), "{path}: the whole body was read: {:?}", t0.elapsed());
    }
}

/// The wall clock stepping back an hour does not stop the comparisons with the store's generation: a `revoke --all` and a
/// `login off` written by another process reach the running core within `GENERATION_EVERY` of the monotonic clock.
#[tokio::test]
async fn a_wall_clock_stepping_back_does_not_stop_the_reload() {
    use crate::login_api::{op, CliOp};
    let h = harness();
    let t = enforce_with_code_device(&h);
    let app = &h.app;
    assert_eq!(call_on(app, "GET", "/api/events", &[("cookie", &cookie(&t))], None).await.status, StatusCode::OK);
    h.s.login.advance(-3600);
    let cli = Login::load(h.s.store.clone(), None, None);
    op(&cli, &CliOp::Revoke { target: None, all: true }).unwrap();
    h.s.login.advance(login::GENERATION_EVERY);
    assert_eq!(call_on(app, "GET", "/api/events", &[("cookie", &cookie(&t))], None).await.status, StatusCode::UNAUTHORIZED, "the revocation is seen");
    op(&cli, &CliOp::Off).unwrap();
    h.s.login.advance(login::GENERATION_EVERY);
    assert_eq!(call_on(app, "GET", "/api/events", &[], None).await.status, StatusCode::OK, "the login off is seen");
}

/// A wrong guess is counted in memory under the lock — memory decides — and the store gets it after the answer: with the
/// store held by another connection the guess is answered at once; a reload while the count is pending does not give the
/// guesses back; a write that came later carries it to the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_code_guess_is_counted_in_memory_and_reaches_the_store_after_the_answer() {
    let h = harness();
    enforce_with_code_device(&h);
    let (code, _) = h.s.login.issue_code("server", true).unwrap();
    let wrong = if code == "11112222" { "22221111" } else { "11112222" };
    let stored = |h: &H| h.s.store.login_rows().unwrap().2.first().map(|c| c.attempts);
    // the store held for 2 s by another connection: the guess does not wait for it
    let db = h.s.cfg.db_path();
    let (tx, rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || { let c = rusqlite::Connection::open(&db).unwrap(); c.execute_batch("BEGIN IMMEDIATE").unwrap(); tx.send(()).unwrap(); std::thread::sleep(std::time::Duration::from_secs(2)); c.execute_batch("COMMIT").unwrap(); });
    rx.recv().unwrap();
    let t0 = std::time::Instant::now();
    assert!(h.s.login.pair_plain(wrong, "x", "", "box.example").is_err());
    assert!(t0.elapsed() < std::time::Duration::from_millis(500), "answered without waiting for the store: {:?}", t0.elapsed());
    assert_eq!(h.s.login.code_state().map(|c| c.1), Some(1), "counted in memory");
    holder.join().unwrap();
    assert_eq!(stored(&h), Some(0), "not in the store yet");
    // another process writes: the core reads the store again — the pending count stands
    assert!(h.s.login.pair_plain(wrong, "x", "", "box.example").is_err());
    let cli = Login::load(h.s.store.clone(), None, None);
    cli.set_settings(30).unwrap();
    assert!(h.s.login.refresh());
    assert_eq!(h.s.login.code_state().map(|c| c.1), Some(2), "a reload gives no guess back");
    // the next login write carries it
    h.s.login.set_settings(90).unwrap();
    assert_eq!(stored(&h), Some(2));
    // the flush after an answer does the same, and a burned code stays burned through a reload
    for _ in 0..3 { assert!(h.s.login.pair_plain(wrong, "x", "", "box.example").is_err()); }
    assert_eq!(h.s.login.code_state(), None, "burned in memory");
    cli.set_settings(30).unwrap();
    assert!(h.s.login.refresh());
    assert_eq!(h.s.login.code_state(), None, "not brought back by the reload");
    h.s.login.flush();
    assert_eq!(stored(&h), None, "burned in the store");
}

/// A code `cloudd login add-device` has just written in another process is taken at once — the generation is compared
/// before a code is refused, as before an unknown cookie.
#[tokio::test]
async fn a_code_written_by_another_process_is_taken_at_once() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    // the core compared a moment ago
    assert_eq!(call_on(&h.app, "GET", "/api/events", &[("cookie", &cookie(&t))], None).await.status, StatusCode::OK);
    let cli = Login::load(h.s.store.clone(), None, None);
    // both places a code is refused: the passkey pairing's first step and the pairing without a passkey — each right after
    // a code the core has not read yet
    for path in ["/api/auth/pair/begin", "/api/auth/pair/plain"] {
        let code = crate::login_api::op(&cli, &crate::login_api::CliOp::AddDevice { without_key: true }).unwrap()["code"].as_str().unwrap().to_string();
        let r = call_on(&h.app, "POST", path, &[], Some(&json!({ "code": code, "name": "New" }))).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text);
    }
}

/// A revocation that did not reach the store changes nothing in memory (its answer says "nothing has changed"):
/// the other device's session still passes, before and after a reload.
#[tokio::test]
async fn a_revocation_that_did_not_reach_the_store_changes_nothing() {
    let h = harness();
    let owner = enforce_with_code_device(&h);
    let other = another_session(&h);
    let other_device = h.s.login.verify_token(&other).unwrap().device_id;
    let other_session = h.s.login.verify_token(&other).unwrap().session_id;
    h.s.store.break_login();
    for r in [h.s.login.disable(&other_device, false).err(), h.s.login.logout(&other_session).err(), h.s.login.revoke_others(&h.s.login.verify_token(&owner).unwrap().session_id).err()] {
        assert!(matches!(r, Some(login::LoginError::Store(_))));
    }
    assert!(h.s.login.verify_token(&other).is_some(), "the session is still in memory");
    assert_eq!(call_on(&h.app, "GET", "/api/events", &[("cookie", &cookie(&other))], None).await.status, StatusCode::OK);
}

/// A write of this core that lands right after one of another process does not hide that one: the generation the core
/// takes for its own is only ever the next one (`Login::wrote`), so the next comparison reads the other's change.
#[tokio::test]
async fn a_core_write_right_after_a_cli_write_does_not_hide_it() {
    let h = harness();
    enforce_with_code_device(&h);
    let other = another_session(&h);
    let device = h.s.login.verify_token(&other).unwrap().device_id;
    let cli = Login::load(h.s.store.clone(), None, None);
    cli.disable(&device, false).unwrap();
    // the core writes before it compares: the generation jumps by two
    h.s.login.set_settings(30).unwrap();
    h.s.login.refresh();
    assert!(h.s.login.verify_token(&other).is_none(), "the other process's revocation is seen");
}

// ---------------------------------------------------------------------------------------------------------------------
// The mode's counter, signed refusals, the login off, event streams, strangers' bodies, the store's hiccups

/// The mode and its counter in the gate route's answer.
async fn counter_of(h: &H) -> (String, Option<i64>) {
    let r = ask(h, &facts_of("GET", "/agents/", &[])).await;
    (r.body["mode"].as_str().unwrap_or("").to_string(), r.body["mode_counter"].as_i64())
}

/// The gate route's answer carries the mode's counter. It is 0 before the mode was ever changed, grows with every change of
/// the mode — by this core, by `cloudd login` in another process — stays while the mode stays (another login write does not
/// move it), is the same after a restart, and is never below the wall clock in milliseconds: a store made anew (a reinstall)
/// starts above an old one's.
#[tokio::test]
async fn the_mode_counter_grows_with_every_change_of_the_mode_and_survives_a_restart() {
    let h = harness();
    assert_eq!(counter_of(&h).await, ("off".to_string(), Some(0)));
    let t0 = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    enforce_with_code_device(&h);
    let (mode, c1) = counter_of(&h).await;
    let c1 = c1.unwrap();
    assert!(mode == "enforce" && c1 >= t0, "{mode} {c1}");
    h.s.login.set_settings(30).unwrap();
    assert_eq!(counter_of(&h).await.1, Some(c1), "another login write leaves it");
    h.s.login.set_mode(PanelLogin::Report, "test").unwrap();
    let c2 = counter_of(&h).await.1.unwrap();
    assert!(c2 > c1);
    h.s.login.set_mode(PanelLogin::Report, "test").unwrap();
    let c3 = counter_of(&h).await.1.unwrap();
    assert!(c3 > c2, "every write of the mode moves it");
    let cli = Login::load(h.s.store.clone(), None, None);
    crate::login_api::op(&cli, &crate::login_api::CliOp::Off).unwrap();
    assert!(h.s.login.refresh());
    let (mode, c4) = counter_of(&h).await;
    assert!(mode == "off" && c4.unwrap() > c3, "the CLI's change: {mode} {c4:?}");
    assert_eq!(h.s.store.login_mode_counter().unwrap(), c4.unwrap());
    let again = Login::load(h.s.store.clone(), None, None);
    assert_eq!(again.mode_state(), (PanelLogin::Off, c4), "a restart");
}

/// An event stream let in without a session-tied watch — with the login off and no cookie, in `report` on a session — ends
/// when the login becomes `enforce`, as a WebSocket does; with the login off one that ends by itself gives exactly the
/// events it gives without the gate, and nothing of it is left open after.
#[tokio::test]
async fn an_event_stream_let_in_without_a_session_ends_when_the_login_is_enforced() {
    use futures_util::StreamExt;
    let h = harness();
    let t = enforce_with_code_device(&h);
    let events = |n: Option<u64>| axum::body::Body::from_stream(futures_util::stream::unfold(0u64, move |i| async move {
        if Some(i) == n { return None }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(format!("data: {i}\n\n"))), i + 1))
    }));
    let routes = move || axum::Router::new()
        .route("/api/llm/routes/r1/chat", axum::routing::post(move || async move { ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], events(None)) }))
        .route("/api/llm/routes/r2/chat", axum::routing::post(move || async move { ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], events(Some(30))) }));
    let app = gated(&h, routes());
    let open = |cookie_value: Option<String>, path: &'static str| {
        let app = app.clone();
        async move {
            let mut b = Request::builder().method("POST").uri(path).header("host", "box.example");
            if let Some(c) = cookie_value { b = b.header("cookie", c); }
            app.oneshot(b.body(Body::empty()).unwrap()).await.unwrap().into_body().into_data_stream()
        }
    };
    for (mode, c) in [(PanelLogin::Off, None), (PanelLogin::Report, Some(cookie(&t)))] {
        h.s.login.set_mode(mode, "test").unwrap();
        let mut s = open(c, "/api/llm/routes/r1/chat").await;
        assert!(s.next().await.is_some());
        assert_eq!(h.s.login.untied_open(), 1, "{mode:?}");
        h.s.login.set_mode(PanelLogin::Enforce, "test").unwrap();
        let rest = tokio::time::timeout(std::time::Duration::from_secs(2), async { let mut n = 0; while let Some(Ok(_)) = s.next().await { n += 1 } n }).await;
        assert!(rest.as_ref().is_ok_and(|n| *n <= 2), "{mode:?}: ended at the switch: {rest:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(h.s.login.untied_open(), 0, "{mode:?}");
    }
    // the login off: a stream that ends by itself, as without the gate
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let all = |s: axum::body::BodyDataStream| async move { s.map(|b| String::from_utf8_lossy(&b.unwrap()).into_owned()).collect::<Vec<_>>().await };
    let gated_events = all(open(None, "/api/llm/routes/r2/chat").await).await;
    let req = Request::builder().method("POST").uri("/api/llm/routes/r2/chat").header("host", "box.example").body(Body::empty()).unwrap();
    let plain_events = all(routes().oneshot(req).await.unwrap().into_body().into_data_stream()).await;
    assert_eq!(gated_events.len(), 30);
    assert_eq!(gated_events, plain_events);
    assert_eq!((h.s.login.untied_open(), h.s.login.watchers.load(std::sync::atomic::Ordering::Relaxed)), (0, 0));
}

/// A connection whose login became `enforce` between the gate's decision and the connection's start is not let on — a
/// WebSocket's work never starts, an event stream ends before its first event. (Without the comparison both would run until
/// the next switch: the test waits 2 s at most.)
#[tokio::test]
async fn a_connection_enforced_between_the_decision_and_its_start_is_not_let_on() {
    use futures_util::StreamExt;
    let h = harness();
    enforce_with_code_device(&h);
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let (l1, l2) = (h.s.login.clone(), h.s.login.clone());
    let app = gated(&h, axum::Router::new()
        .route("/api/late/ws", axum::routing::get(move |tie: crate::api::Tied| { let login = l1.clone(); async move {
            login.set_mode(PanelLogin::Enforce, "test").unwrap();
            let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let r2 = ran.clone();
            let out = tokio::time::timeout(std::time::Duration::from_secs(2), login::until_ended(tie.map(|t| t.0), async move { r2.store(true, std::sync::atomic::Ordering::SeqCst); std::future::pending::<()>().await })).await;
            axum::Json(json!({ "ended": out.is_ok(), "ran": ran.load(std::sync::atomic::Ordering::SeqCst) }))
        } }))
        .route("/api/late/stream", axum::routing::post(move || { let login = l2.clone(); async move {
            login.set_mode(PanelLogin::Enforce, "test").unwrap();
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], axum::body::Body::from_stream(futures_util::stream::repeat_with(|| Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"data: x\n\n")))))
        } })));
    let r = call_on(&app, "GET", "/api/late/ws", &[("upgrade", "websocket"), ("connection", "upgrade")], None).await;
    assert_eq!(r.body, json!({ "ended": true, "ran": false }));
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let req = Request::builder().method("POST").uri("/api/late/stream").header("host", "box.example").body(Body::empty()).unwrap();
    let mut s = app.oneshot(req).await.unwrap().into_body().into_data_stream();
    let first = tokio::time::timeout(std::time::Duration::from_secs(2), s.next()).await;
    assert!(matches!(first, Ok(None)), "the stream ended before its first event: {first:?}");
}

/// A GET or HEAD of a public route that announces a body — `Content-Length` above 0, chunked, a body that does not end — is
/// refused at once with 400 and `Connection: close`, nothing read: a public GET never waits on a body, in any mode. A GET
/// without a body is answered as ever; a POST is still read (and bounded) as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_public_get_never_waits_on_a_body() {
    use futures_util::StreamExt;
    let h = harness();
    enforce_with_code_device(&h);
    let stalled = || Body::from_stream(futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"x"))]).chain(futures_util::stream::pending()));
    for mode in [PanelLogin::Enforce, PanelLogin::Off] {
        h.s.login.set_mode(mode, "test").unwrap();
        for (method, path, length) in [("GET", "/api/status", Some("60000")), ("HEAD", "/api/status", Some("60000")), ("GET", "/api/auth/state", None), ("GET", "/api/ca.crt", Some("1"))] {
            let mut b = Request::builder().method(method).uri(path).header("host", "box.example");
            if let Some(n) = length { b = b.header("content-length", n); }
            let t0 = std::time::Instant::now();
            let r = tokio::time::timeout(std::time::Duration::from_secs(2), h.app.clone().oneshot(b.body(stalled()).unwrap())).await.unwrap_or_else(|_| panic!("{mode:?} {method} {path}: waited on the body")).unwrap();
            assert_eq!((r.status(), r.headers().get("connection").and_then(|v| v.to_str().ok())), (StatusCode::BAD_REQUEST, Some("close")), "{mode:?} {method} {path}");
            assert!(t0.elapsed() < std::time::Duration::from_millis(500), "{mode:?} {method} {path}: {:?}", t0.elapsed());
        }
        assert_eq!(call_on(&h.app, "GET", "/api/status", &[], None).await.status, StatusCode::OK, "{mode:?}: without a body, as ever");
        assert_eq!(call_on(&h.app, "GET", "/api/status", &[("content-length", "0")], None).await.status, StatusCode::OK, "{mode:?}: a length of 0 is no body");
    }
    // over a real connection: the 400 comes at once and the connection is closed
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = serve(h.app.clone()).await;
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    c.write_all(b"GET /api/status HTTP/1.1\r\nHost: box.example\r\nContent-Length: 60000\r\n\r\nx").await.unwrap();
    let mut out = Vec::new();
    let read = tokio::time::timeout(std::time::Duration::from_secs(2), c.read_to_end(&mut out)).await;
    assert!(read.is_ok() && String::from_utf8_lossy(&out).starts_with("HTTP/1.1 400"), "{}", String::from_utf8_lossy(&out).lines().next().unwrap_or(""));
}

/// An event stream let in without a session-tied watch lets go of what it holds the moment it ends by itself
/// — before its body is dropped.
#[tokio::test]
async fn an_event_stream_that_ends_lets_go_at_once() {
    use futures_util::StreamExt;
    let h = harness();
    let app = gated(&h, axum::Router::new().route("/api/llm/routes/r2/chat", axum::routing::post(|| async { ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], axum::body::Body::from_stream(futures_util::stream::iter((0..3).map(|i| Ok::<_, std::io::Error>(axum::body::Bytes::from(format!("data: {i}\n\n"))))))) })));
    let req = Request::builder().method("POST").uri("/api/llm/routes/r2/chat").header("host", "box.example").body(Body::empty()).unwrap();
    let mut s = app.oneshot(req).await.unwrap().into_body().into_data_stream();
    assert_eq!(h.s.login.untied_open(), 1);
    for _ in 0..3 { assert!(s.next().await.is_some()); }
    assert!(s.next().await.is_none());
    assert_eq!(h.s.login.untied_open(), 0, "let go at its end, the body still held");
    drop(s);
}

/// With the login off, a moment in which the store cannot be read (its generation and its mode garbage) refuses new
/// requests — fail closed — but ends no connection: the WebSocket opened with the login off relays on, and on after the
/// store is whole again. Only a mode read from the store ends it.
#[tokio::test]
async fn with_the_login_off_a_store_that_cannot_be_read_ends_no_connection() {
    let h = harness();
    enforce_with_code_device(&h);
    h.s.login.set_mode(PanelLogin::Off, "test").unwrap();
    let addr = serve(gated(&h, sockets(echo_upstream().await))).await;
    let mut c = ws_plain(addr).await;
    assert!(relays(&mut c).await);
    let db = rusqlite::Connection::open(h.s.cfg.db_path()).unwrap();
    let put = |key: &str, value: &str| { db.execute("INSERT OR REPLACE INTO kv(key, value, updated_at) VALUES(?1, ?2, 'now')", [key, value]).unwrap(); };
    put(login::KV_GENERATION, "x");
    put(login::KV_MODE, "garbage");
    h.s.login.refresh();
    assert!(h.s.login.broken().is_some() && h.s.login.mode() == PanelLogin::Enforce);
    assert_eq!(call_on(&h.app, "GET", "/api/events", &[], None).await.status, StatusCode::UNAUTHORIZED, "fail closed");
    assert!(relays(&mut c).await, "the socket opened with the login off lives on");
    put(login::KV_MODE, "\"off\"");
    put(login::KV_GENERATION, "100");
    h.s.login.refresh();
    assert!(h.s.login.broken().is_none() && h.s.login.mode() == PanelLogin::Off);
    assert_eq!(call_on(&h.app, "GET", "/api/events", &[], None).await.status, StatusCode::OK);
    assert!(relays(&mut c).await, "and after the store is whole again");
    put(login::KV_MODE, "\"enforce\"");
    put(login::KV_GENERATION, "101");
    h.s.login.refresh();
    assert!(closed(&mut c).await, "a mode read from the store ends it");
}

/// A second guess right after a first one does not wait for the store to take the first — the write after the answer holds
/// no lock a guess (or the gate's reload) needs. With the store held for 2 s both are answered at once; the store gets the
/// count once it is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_guess_does_not_wait_for_the_first_ones_write() {
    let h = harness();
    enforce_with_code_device(&h);
    let (code, _) = h.s.login.issue_code("server", true).unwrap();
    let wrong = if code == "11112222" { "22221111" } else { "11112222" };
    let db = h.s.cfg.db_path();
    let (tx, rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || { let c = rusqlite::Connection::open(&db).unwrap(); c.execute_batch("BEGIN IMMEDIATE").unwrap(); tx.send(()).unwrap(); std::thread::sleep(std::time::Duration::from_secs(2)); c.execute_batch("COMMIT").unwrap(); });
    rx.recv().unwrap();
    let guess = json!({ "code": wrong, "name": "x" });
    let t0 = std::time::Instant::now();
    assert!(call_on(&h.app, "POST", "/api/auth/pair/plain", &[], Some(&guess)).await.status.is_client_error());
    assert!(t0.elapsed() < std::time::Duration::from_millis(500), "the first: {:?}", t0.elapsed());
    // the first one's write is under way, waiting for the store
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let t0 = std::time::Instant::now();
    assert!(call_on(&h.app, "POST", "/api/auth/pair/plain", &[], Some(&guess)).await.status.is_client_error());
    assert!(t0.elapsed() < std::time::Duration::from_millis(500), "the second did not wait for the first one's write: {:?}", t0.elapsed());
    assert_eq!(h.s.login.code_state().map(|c| c.1), Some(2));
    holder.join().unwrap();
    let stored = || h.s.store.login_rows().unwrap().2.first().map(|c| c.attempts);
    let t0 = std::time::Instant::now();
    while stored() != Some(2) && t0.elapsed() < std::time::Duration::from_secs(5) { tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
    assert_eq!(stored(), Some(2), "the store got both");
}

/// Counted guesses reach the store in any order — its count never goes back.
#[tokio::test]
async fn a_counted_guess_never_goes_back_in_the_store() {
    let h = harness();
    enforce_with_code_device(&h);
    h.s.login.issue_code("server", true).unwrap();
    let id = h.s.store.login_rows().unwrap().2[0].id.clone();
    for n in [3u32, 1, 2] { h.s.store.login_apply(&[login::LoginOp::CodeAttempts { id: id.clone(), attempts: n }]).unwrap(); }
    assert_eq!(h.s.store.login_rows().unwrap().2[0].attempts, 3);
}

/// A logout that did not reach the store answers its error and keeps the cookie — the session still passes, and the browser
/// can log out again; one that reached the store clears it.
#[tokio::test]
async fn a_logout_that_did_not_reach_the_store_keeps_the_cookie() {
    let h = harness();
    enforce_with_code_device(&h);
    let cleared = |r: &Resp| r.headers.get_all("set-cookie").iter().any(|v| v == login::clear_cookie());
    let first = another_session(&h);
    let r = call_on(&h.app, "POST", "/api/auth/logout", &[("cookie", &cookie(&first))], None).await;
    assert_eq!((r.status, cleared(&r)), (StatusCode::OK, true), "{}", r.text);
    let other = another_session(&h);
    h.s.store.break_login();
    let r = call_on(&h.app, "POST", "/api/auth/logout", &[("cookie", &cookie(&other))], None).await;
    assert!(r.status.is_server_error(), "{} {}", r.status, r.text);
    assert!(!cleared(&r), "the cookie stays");
    assert!(r.headers.get_all("set-cookie").iter().all(|v| !v.to_str().unwrap_or("").contains("Max-Age=0")));
    assert_eq!(call_on(&h.app, "GET", "/api/events", &[("cookie", &cookie(&other))], None).await.status, StatusCode::OK, "the session still passes");
}
