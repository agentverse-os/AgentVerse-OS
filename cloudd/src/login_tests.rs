//! Tests of the panel login (`login.rs`, `login_api.rs`): the ceremonies through the real router with a software
//! authenticator (`webauthn_tests::SoftKey`), the gate on every kind of route and listener, the codes, the enable action,
//! the sessions, the fail-closed state, the token kept out of every log and text, the CLI's operations and the reports.

use crate::config::PanelLogin;
use crate::login::{self, Login};
use crate::webauthn::{self, Rp};
use crate::webauthn_tests::{self as wt, Alg, SoftKey, AT, UP, UV};
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

// ---------------------------------------------------------------------------------------------------------------------
// The harness: a core over a fresh directory (box.example, the "Agents" port 8445), its real router

struct H {
    _d: tempfile::TempDir,
    s: crate::service::Service,
    app: axum::Router,
    key: String,
}

fn rp() -> Option<Rp> { Rp::for_host("box.example", 8445) }

fn harness() -> H { harness_with(None) }

/// `env`: the override of the env file (`CLOUDD_PANEL_LOGIN`).
fn harness_with(env: Option<PanelLogin>) -> H {
    let d = tempfile::tempdir().unwrap();
    let mut s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
    if env.is_some() { s.login = Arc::new(Login::load(s.store.clone(), env, rp())); }
    let app = crate::api::router(s.clone());
    let key = std::fs::read_to_string(s.cfg.internal_token_path()).unwrap().trim().to_string();
    H { _d: d, s, app, key }
}

impl H {
    fn login(&self) -> &Login { &self.s.login }
    /// The same core with another login (a restart: the state read again from the store).
    fn restarted(&mut self, env: Option<PanelLogin>) {
        self.s.login = Arc::new(Login::load(self.s.store.clone(), env, rp()));
        self.app = crate::api::router(self.s.clone());
    }
    fn login_events(&self) -> Vec<String> { self.s.store.recent_events(200).unwrap().into_iter().filter(|e| e.kind == "login").map(|e| e.message).collect() }
}

#[derive(Debug)]
struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
    text: String,
}

impl Resp {
    /// The value our `Set-Cookie` sets (empty when it clears), if any.
    fn cookie(&self) -> Option<String> {
        self.headers.get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).find_map(|v| v.strip_prefix("__Host-cloudos-session=").map(|r| r.split(';').next().unwrap_or("").to_string()))
    }
    fn set_cookie_line(&self) -> Option<String> { self.headers.get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).find(|v| v.starts_with("__Host-cloudos-session=")).map(String::from) }
    /// Refused by the gate: the 401 of the login or the 303 to the login page.
    fn gated(&self) -> bool {
        (self.status == StatusCode::UNAUTHORIZED && self.body == json!({ "error": "login_required", "login": "/login" }))
            || (self.status == StatusCode::SEE_OTHER && self.headers.get("location").and_then(|v| v.to_str().ok()).is_some_and(|l| l.starts_with("/login?next=")))
    }
    fn no_store(&self) -> bool { self.headers.get("cache-control").and_then(|v| v.to_str().ok()) == Some("no-store") }
}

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

async fn call(h: &H, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Resp { call_on(&h.app, method, path, headers, body).await }

fn cookie(token: &str) -> String { format!("{}={token}", login::COOKIE) }

/// A request with the session `token`.
async fn with(h: &H, token: &str, method: &str, path: &str, body: Option<&Value>) -> Resp { call(h, method, path, &[("cookie", &cookie(token))], body).await }

fn b64(b: &[u8]) -> String { webauthn::b64url(b) }
fn unb64(v: &Value) -> Vec<u8> { webauthn::b64url_decode(v.as_str().unwrap(), 4096).unwrap() }

/// What a registration sends, with every part that a test may break.
#[derive(Clone)]
struct Reg { origin: String, kind: &'static str, rp_id: String, flags: u8, cross: Option<bool>, challenge: Option<Vec<u8>> }
impl Default for Reg { fn default() -> Self { Reg { origin: "https://box.example".into(), kind: "webauthn.create", rp_id: "box.example".into(), flags: UP | UV | AT, cross: Some(false), challenge: None } } }

fn reg_credential(k: &SoftKey, challenge: &[u8], r: &Reg) -> Value {
    let cdj = wt::client_data(r.kind, r.challenge.as_deref().unwrap_or(challenge), &r.origin, r.cross);
    let att = wt::attestation(&wt::auth_data(&r.rp_id, r.flags, k.count, Some(k)));
    json!({ "id": b64(&k.id), "rawId": b64(&k.id), "type": "public-key", "response": { "clientDataJSON": b64(&cdj), "attestationObject": b64(&att), "transports": ["internal", "hybrid", "carrier-pigeon"] } })
}

/// What a login sends, with every part that a test may break.
#[derive(Clone)]
struct Get { origin: String, kind: &'static str, rp_id: String, flags: u8, cross: Option<bool>, count: Option<u32>, user: Option<Vec<u8>>, tamper_sig: bool, tamper_ad: bool, challenge: Option<Vec<u8>>, raw_id: Option<Vec<u8>> }
impl Default for Get { fn default() -> Self { Get { origin: "https://box.example".into(), kind: "webauthn.get", rp_id: "box.example".into(), flags: UP | UV, cross: None, count: None, user: None, tamper_sig: false, tamper_ad: false, challenge: None, raw_id: None } } }

fn get_credential(k: &mut SoftKey, challenge: &[u8], g: &Get) -> Value {
    k.count += 1;
    let count = g.count.unwrap_or(k.count);
    let cdj = wt::client_data(g.kind, g.challenge.as_deref().unwrap_or(challenge), &g.origin, g.cross);
    let mut ad = wt::auth_data(&g.rp_id, g.flags, count, None);
    let mut msg = ad.clone();
    msg.extend_from_slice(&webauthn::sha256(&cdj));
    let mut sig = k.sign(&msg);
    if g.tamper_sig { sig[10] ^= 0x40; }
    if g.tamper_ad { ad[33] ^= 0x01; }
    let id = g.raw_id.clone().unwrap_or_else(|| k.id.clone());
    json!({ "id": b64(&id), "rawId": b64(&id), "type": "public-key", "response": { "clientDataJSON": b64(&cdj), "authenticatorData": b64(&ad), "signature": b64(&sig), "userHandle": g.user.as_deref().map(b64) } })
}

async fn enable_with(h: &H, k: &SoftKey, name: &str, r: &Reg) -> Resp {
    let b = call(h, "POST", "/api/auth/enable/begin", &[], None).await;
    if b.status != StatusCode::OK { return b }
    let ch = unb64(&b.body["options"]["challenge"]);
    call(h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "name": name, "credential": reg_credential(k, &ch, r) }))).await
}

/// The enable action with a fresh key of `alg`: the key and the session token.
async fn enable(h: &H, alg: Alg) -> (SoftKey, String) {
    let k = SoftKey::new(alg);
    let r = enable_with(h, &k, "Phone", &Reg::default()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    (k, r.cookie().unwrap())
}

async fn login_with(h: &H, k: &mut SoftKey, g: &Get) -> Resp {
    let b = call(h, "POST", "/api/auth/login/begin", &[], None).await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.text);
    let ch = unb64(&b.body["options"]["challenge"]);
    call(h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": get_credential(k, &ch, g) }))).await
}

async fn pair_passkey(h: &H, code: &str, k: &SoftKey, name: &str) -> Resp {
    let b = call(h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await;
    if b.status != StatusCode::OK { return b }
    let ch = unb64(&b.body["options"]["challenge"]);
    call(h, "POST", "/api/auth/pair/finish", &[], Some(&json!({ "ticket": b.body["ticket"], "name": name, "credential": reg_credential(k, &ch, &Reg::default()) }))).await
}

/// A code device and the login turned on: the session token of that device (no passkey needed).
fn enforce_with_code_device(h: &H) -> String {
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (t, _, _) = h.login().pair_plain(&code, "Laptop", "invented-agent", "box.example").unwrap();
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    t.expose().to_string()
}

/// A protected route of the API.
const PROTECTED: &str = "/api/events";

// ---------------------------------------------------------------------------------------------------------------------
// Ceremonies

/// The whole way for each algorithm: the enable action makes a passkey device and its session and turns the login on;
/// the session opens the API; logout ends it; a login with the passkey makes a new one.
#[tokio::test]
async fn enable_logout_and_login_work_with_es256_eddsa_and_rs256() {
    for alg in [Alg::Es256, Alg::Ed25519, Alg::Rs256] {
        let h = harness();
        assert_eq!(call(&h, "GET", "/api/auth/state", &[], None).await.body, json!({ "mode": "off", "logged_in": false, "passkeys": { "available": true }, "can_enable": true }), "{alg:?}");
        let (mut k, token) = enable(&h, alg).await;
        assert_eq!(h.login().mode(), PanelLogin::Enforce, "{alg:?}");
        assert!(call(&h, "GET", PROTECTED, &[], None).await.gated(), "{alg:?}");
        assert_eq!(with(&h, &token, "GET", PROTECTED, None).await.status, StatusCode::OK, "{alg:?}");
        let st = with(&h, &token, "GET", "/api/auth/state", None).await;
        assert_eq!((st.body["logged_in"].as_bool(), st.body["device"]["name"].as_str(), st.body["device"]["kind"].as_str(), st.body["can_enable"].as_bool()), (Some(true), Some("Phone"), Some("passkey"), Some(false)), "{alg:?}");
        let out = with(&h, &token, "POST", "/api/auth/logout", None).await;
        assert_eq!((out.status, out.cookie().as_deref()), (StatusCode::OK, Some("")), "{alg:?}: the cookie is cleared");
        assert!(with(&h, &token, "GET", PROTECTED, None).await.gated(), "{alg:?}: the session is over");
        let r = login_with(&h, &mut k, &Get::default()).await;
        assert_eq!(r.status, StatusCode::OK, "{alg:?}: {}", r.text);
        let line = r.set_cookie_line().unwrap();
        assert_eq!(line, format!("__Host-cloudos-session={}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000", r.cookie().unwrap()));
        assert!(r.no_store());
        assert_eq!(with(&h, &r.cookie().unwrap(), "GET", PROTECTED, None).await.status, StatusCode::OK, "{alg:?}");
        assert_eq!(h.login().counts(), (1, 1), "{alg:?}: one device, the new session (the old one ended)");
        // the device keeps the key it registered: a login with a user handle of ours passes, another's does not
        let mut ok = Get::default();
        ok.user = Some(h.login().user_id().to_vec());
        assert_eq!(login_with(&h, &mut k, &ok).await.status, StatusCode::OK, "{alg:?}");
    }
}

/// Every part of an assertion broken in turn is refused with one and the same answer and no cookie; the challenge store is
/// not poisoned by them — a correct login still works after all of them.
#[tokio::test]
async fn a_login_is_refused_for_each_broken_part_of_the_assertion() {
    let h = harness();
    let (mut k, _) = enable(&h, Alg::Es256).await;
    let mut stranger = SoftKey::new(Alg::Es256);
    let base = Get::default();
    let cases: Vec<(&str, Get)> = vec![
        ("another port of the same host", Get { origin: "https://box.example:8452".into(), ..base.clone() }),
        ("Coder's port", Get { origin: "https://box.example:8444".into(), ..base.clone() }),
        ("plain http", Get { origin: "http://box.example".into(), ..base.clone() }),
        ("an alternative address", Get { origin: "https://100.64.0.9".into(), ..base.clone() }),
        ("another RP id", Get { rp_id: "evil.example".into(), ..base.clone() }),
        ("no user verification", Get { flags: UP, ..base.clone() }),
        ("no user presence", Get { flags: UV, ..base.clone() }),
        ("the type of a registration", Get { kind: "webauthn.create", ..base.clone() }),
        ("crossOrigin true", Get { cross: Some(true), ..base.clone() }),
        ("a tampered signature", Get { tamper_sig: true, ..base.clone() }),
        ("tampered authenticator data", Get { tamper_ad: true, ..base.clone() }),
        ("an invented challenge", Get { challenge: Some(vec![9; 32]), ..base.clone() }),
        ("a user handle that is not ours", Get { user: Some(vec![1; 16]), ..base.clone() }),
        ("an unknown credential id", Get { raw_id: Some(vec![5; 32]), ..base.clone() }),
    ];
    let mut answers = std::collections::BTreeSet::new();
    for (what, g) in &cases {
        let r = login_with(&h, &mut k, g).await;
        assert_eq!((r.status, r.cookie()), (StatusCode::BAD_REQUEST, None), "{what}: {}", r.text);
        answers.insert(r.text.clone());
    }
    // a key nobody registered, signing correctly
    let r = login_with(&h, &mut stranger, &Get::default()).await;
    assert_eq!((r.status, r.cookie()), (StatusCode::BAD_REQUEST, None));
    answers.insert(r.text);
    // a challenge used twice: the first login passes, the replay of the same answer does not
    let b = call(&h, "POST", "/api/auth/login/begin", &[], None).await;
    let body = json!({ "credential": get_credential(&mut k, &unb64(&b.body["options"]["challenge"]), &Get::default()) });
    assert_eq!(call(&h, "POST", "/api/auth/login/finish", &[], Some(&body)).await.status, StatusCode::OK);
    let replay = call(&h, "POST", "/api/auth/login/finish", &[], Some(&body)).await;
    assert_eq!((replay.status, replay.cookie()), (StatusCode::BAD_REQUEST, None), "replay");
    answers.insert(replay.text);
    // a challenge past its five minutes
    let b = call(&h, "POST", "/api/auth/login/begin", &[], None).await;
    h.login().advance(login::CHALLENGE_TTL + 1);
    let r = call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": get_credential(&mut k, &unb64(&b.body["options"]["challenge"]), &Get::default()) }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "expired challenge");
    answers.insert(r.text);
    // a challenge issued for the enable action does not log in
    let ch = h.login().challenge(&login::Purpose::Enable);
    let r = call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": get_credential(&mut k, &ch, &Get::default()) }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "a challenge of another purpose");
    answers.insert(r.text);
    // a body that is not a credential, an oversized field
    let r = call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": { "rawId": "A".repeat(2000), "response": { "clientDataJSON": "", "authenticatorData": "", "signature": "" } } }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    answers.insert(r.text);
    assert_eq!(answers.len(), 1, "one generic answer for every reason: {answers:?}");
    assert_eq!(serde_json::from_str::<Value>(answers.iter().next().unwrap()).unwrap()["code"], "login_failed");
    let r = call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "nonsense": true }))).await;
    assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_request")));
    assert!(!r.text.contains("nonsense"), "the parser's error is not echoed");
    // after all of them: a correct login
    assert_eq!(login_with(&h, &mut k, &Get::default()).await.status, StatusCode::OK);
}

/// A sign counter that did not grow (both non-zero) is refused and recorded; one that grows, or a passkey that always says
/// 0, passes.
#[tokio::test]
async fn a_sign_counter_that_did_not_grow_is_refused_and_recorded() {
    let h = harness();
    let (mut k, _) = enable(&h, Alg::Ed25519).await;
    assert_eq!(login_with(&h, &mut k, &Get { count: Some(5), ..Get::default() }).await.status, StatusCode::OK);
    for n in [5, 4, 1] {
        let r = login_with(&h, &mut k, &Get { count: Some(n), ..Get::default() }).await;
        assert_eq!((r.status, r.cookie()), (StatusCode::BAD_REQUEST, None), "{n}");
    }
    assert!(h.login_events().iter().any(|m| m.contains("the signature counter of its passkey did not grow (was 5, now 5)")), "{:?}", h.login_events());
    assert_eq!(login_with(&h, &mut k, &Get { count: Some(6), ..Get::default() }).await.status, StatusCode::OK);
    // a key that counted and now says 0 went back as well (stored 9, then 0 — refused)
    assert_eq!(login_with(&h, &mut k, &Get { count: Some(9), ..Get::default() }).await.status, StatusCode::OK);
    let r = login_with(&h, &mut k, &Get { count: Some(0), ..Get::default() }).await;
    assert_eq!((r.status, r.cookie()), (StatusCode::BAD_REQUEST, None), "stored 9, then 0");
    assert!(h.login_events().iter().any(|m| m.contains("(was 9, now 0)")), "{:?}", h.login_events());
    // a synced passkey: 0 for ever
    let mut z = SoftKey::new(Alg::Es256);
    let h3 = harness();
    let r = enable_with(&h3, &z, "The synchronous one", &Reg::default()).await;
    assert_eq!(r.status, StatusCode::OK);
    for _ in 0..3 { assert_eq!(login_with(&h3, &mut z, &Get { count: Some(0), ..Get::default() }).await.status, StatusCode::OK); }
    // no event carries the credential id
    let id = b64(&k.id);
    assert!(h.login_events().iter().all(|m| !m.contains(&id)));
}

/// Every part of a registration broken in turn: nothing is enrolled, the login stays off.
#[tokio::test]
async fn a_registration_is_refused_for_each_broken_part() {
    let h = harness();
    let base = Reg::default();
    let mut es384 = SoftKey::new(Alg::Es256);
    es384.claim_alg = -35;
    let mut long = SoftKey::new(Alg::Es256);
    long.id = vec![3; 1024];
    let cases: Vec<(&str, SoftKey, Reg)> = vec![
        ("another port", SoftKey::new(Alg::Es256), Reg { origin: "https://box.example:8452".into(), ..base.clone() }),
        ("another RP id", SoftKey::new(Alg::Es256), Reg { rp_id: "evil.example".into(), ..base.clone() }),
        ("no user verification", SoftKey::new(Alg::Es256), Reg { flags: UP | AT, ..base.clone() }),
        ("no user presence", SoftKey::new(Alg::Es256), Reg { flags: UV | AT, ..base.clone() }),
        ("the type of a login", SoftKey::new(Alg::Es256), Reg { kind: "webauthn.get", ..base.clone() }),
        ("crossOrigin true", SoftKey::new(Alg::Es256), Reg { cross: Some(true), ..base.clone() }),
        ("an invented challenge", SoftKey::new(Alg::Es256), Reg { challenge: Some(vec![4; 32]), ..base.clone() }),
        ("an algorithm not of the three", es384, base.clone()),
        ("a credential id of 1024 bytes", long, base.clone()),
    ];
    let mut answers = std::collections::BTreeSet::new();
    for (what, k, r) in &cases {
        let resp = enable_with(&h, k, "x", r).await;
        assert_eq!((resp.status, resp.cookie()), (StatusCode::BAD_REQUEST, None), "{what}: {}", resp.text);
        answers.insert(resp.text);
    }
    // truncated and random attestation objects
    for att in [vec![], vec![0xa3], wt::attestation(&wt::auth_data("box.example", UP | UV | AT, 0, Some(&SoftKey::new(Alg::Es256))))[..60].to_vec(), (0..400u32).map(|i| (i * 7919 % 251) as u8).collect()] {
        let b = call(&h, "POST", "/api/auth/enable/begin", &[], None).await;
        let cdj = wt::client_data("webauthn.create", &unb64(&b.body["options"]["challenge"]), "https://box.example", None);
        let r = call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "credential": { "response": { "clientDataJSON": b64(&cdj), "attestationObject": b64(&att) } } }))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        answers.insert(r.text);
    }
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!((h.login().mode(), h.login().counts()), (PanelLogin::Off, (0, 0)));
    // a refused registration does not spend its challenge (only a finished ceremony does — a stranger cannot spend the
    // owner's); the finished one does, and a second finish with it is refused
    let k = SoftKey::new(Alg::Es256);
    let b = call(&h, "POST", "/api/auth/enable/begin", &[], None).await;
    let ch = unb64(&b.body["options"]["challenge"]);
    assert_eq!(call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "credential": reg_credential(&k, &ch, &Reg { flags: UP | AT, ..Reg::default() }) }))).await.status, StatusCode::BAD_REQUEST);
    let done = call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "credential": reg_credential(&k, &ch, &Reg::default()) }))).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.text);
    h.login().set_mode(PanelLogin::Off, "test").unwrap();
    assert_eq!(call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "credential": reg_credential(&SoftKey::new(Alg::Es256), &ch, &Reg::default()) }))).await.status, StatusCode::BAD_REQUEST, "spent");
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    // the same key twice: the second pairing is refused
    let t = done.cookie().unwrap();
    let code = with(&h, &t, "POST", "/api/auth/devices/code", None).await.body["code"].as_str().unwrap().to_string();
    assert_eq!(pair_passkey(&h, &code, &k, "again").await.status, StatusCode::BAD_REQUEST);
}

/// Passkeys need the primary host name: on an IP-address installation and on an alternative address they are not offered;
/// the code login works there.
#[tokio::test]
async fn passkeys_are_offered_only_on_the_primary_host_name() {
    let h = harness();
    let alt = [("host", "100.64.0.9")];
    let st = call(&h, "GET", "/api/auth/state", &alt, None).await;
    assert_eq!((st.body["passkeys"].clone(), st.body["can_enable"].as_bool()), (json!({ "available": false, "reason": "other_host" }), Some(false)));
    assert_eq!(call(&h, "POST", "/api/auth/login/begin", &alt, None).await.body["code"], "passkeys_unavailable");
    assert_eq!(call(&h, "POST", "/api/auth/enable/begin", &alt, None).await.body["code"], "passkeys_unavailable");
    assert_eq!(call(&h, "GET", "/api/auth/state", &[("host", "box.example:8445")], None).await.body["passkeys"]["available"], true);
    // an installation by IP address
    let ip = Login::load(h.s.store.clone(), None, Rp::for_host("100.64.0.9", 8445));
    assert_eq!(ip.passkeys_for(Some("100.64.0.9"), false).err(), Some("ip_host"));
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let r = call(&h, "POST", "/api/auth/pair/plain", &alt, Some(&json!({ "code": code, "name": "The old tablet" }))).await;
    assert_eq!((r.status, r.body["device"]["kind"].as_str()), (StatusCode::OK, Some("code")), "{}", r.text);
}

// ---------------------------------------------------------------------------------------------------------------------
// The gate

/// The router's top-level route prefixes, from the source of `api::router`: one that is not in the table below fails this
/// test until it is classified (and, if public, added to `login::is_public` with a reason).
#[test]
fn a_new_top_level_route_prefix_must_be_classified() {
    let src = include_str!("api.rs");
    let start = src.find("pub fn router(svc: Service) -> Router {").unwrap();
    let body = &src[start..start + src[start..].find("\nasync fn desktop(").unwrap()];
    let nest = body.find(".nest(\"/api\", api)").unwrap();
    let re = regex_lite::Regex::new(r#"\.(?:route|nest)\("([^"]+)""#).unwrap();
    let mut found = std::collections::BTreeSet::new();
    for c in re.captures_iter(body) {
        let full = if c.get(0).unwrap().start() < nest { format!("/api{}", &c[1]) } else { c[1].to_string() };
        if full == "/api" { continue }
        let segs: Vec<&str> = full.split('/').filter(|s| !s.is_empty()).collect();
        found.insert(if segs[0] == "api" { format!("/api/{}", segs[1]) } else { format!("/{}", segs[0]) });
    }
    assert_eq!(found.iter().map(String::as_str).collect::<Vec<_>>(), CLASSIFIED.iter().map(|(p, _)| *p).collect::<Vec<_>>(), "a top-level route prefix appeared or went: classify it in CLASSIFIED (and in login::is_public if anything of it is public)");
    // the fallback serves the Desktop: it needs a session too (`gate_covers_every_group_of_routes`)
    assert!(src.contains(".fallback(desktop)"));
}

/// Every top-level prefix: `session` — nothing under it is public; otherwise the public entries under it.
const CLASSIFIED: &[(&str, &str)] = &[
    ("/api/accounts", "session"), ("/api/agents", "session"), ("/api/apps", "session"),
    ("/api/auth", "public: GET state, POST login/{begin,finish}, pair/{begin,finish,plain}, enable/{begin,finish}"),
    ("/api/backups", "session"), ("/api/ca.crt", "public: GET"), ("/api/events", "session"), ("/api/files", "session"), ("/api/gate", "session"),
    ("/api/hosts", "public: POST register, GET install/<code>[/agentd]"), ("/api/llm", "session"), ("/api/monitor", "session"), ("/api/openapi.json", "session"),
    ("/api/projects", "session"), ("/api/settings", "session"), ("/api/setup", "session"), ("/api/status", "public: GET"), ("/api/system", "session"),
    ("/api/updates", "session"), ("/api/usage", "session"), ("/api/widgets", "session"), ("/login", "public: GET"),
];

/// In `enforce`, under every prefix marked `session`, any method and path is refused without a session and passes the gate
/// with one; the public entries pass without one.
#[tokio::test]
async fn in_enforce_every_session_prefix_is_closed_and_only_the_public_entries_are_open() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    for (prefix, class) in CLASSIFIED {
        if *class != "session" { continue }
        for (m, p) in [("GET", prefix.to_string()), ("POST", format!("{prefix}/x")), ("DELETE", format!("{prefix}/x/y")), ("PUT", format!("{prefix}/x")), ("GET", format!("{prefix}?all=1"))] {
            let r = call(&h, m, &p, &[], None).await;
            assert!(r.gated() && r.no_store(), "{m} {p}: {} {}", r.status, r.text);
        }
        // with a session the gate lets it through: a path no handler has (a handler of a real route may run commands or
        // dial out — the setup wizard, the widgets — which a test does not do)
        let p = format!("{prefix}/__none__/x/y/z");
        assert!(call(&h, "PATCH", &p, &[], None).await.gated(), "PATCH {p}");
        assert!(!with(&h, &t, "PATCH", &p, None).await.gated(), "PATCH {p} with a session");
    }
    let code = "0123456789abcdef0123456789abcdef";
    for (m, p) in [("GET", "/api/auth/state".to_string()), ("POST", "/api/auth/login/begin".into()), ("POST", "/api/auth/login/finish".into()), ("POST", "/api/auth/pair/begin".into()), ("POST", "/api/auth/pair/finish".into()), ("POST", "/api/auth/pair/plain".into()), ("POST", "/api/auth/enable/begin".into()), ("POST", "/api/auth/enable/finish".into()),
                   ("GET", "/api/status".into()), ("HEAD", "/api/status".into()), ("GET", "/api/ca.crt".into()), ("POST", "/api/hosts/register".into()), ("GET", format!("/api/hosts/install/{code}")), ("GET", format!("/api/hosts/install/{code}/agentd")),
                   ("GET", "/login".into()), ("GET", "/login/".into()), ("GET", "/login/assets/x.js".into()), ("GET", "/manifest.webmanifest".into()), ("GET", "/icon-192.png".into()), ("GET", "/favicon.svg".into())] {
        let r = call(&h, m, &p, &[], None).await;
        assert!(!r.gated(), "{m} {p} is public: {} {}", r.status, r.text);
    }
    // close to a public entry but not it
    for (m, p) in [("POST", "/api/auth/state"), ("GET", "/api/auth/devices"), ("POST", "/api/auth/logout"), ("POST", "/api/auth/devices/code"), ("POST", "/api/auth/off"), ("PUT", "/api/auth/settings"), ("POST", "/api/status"), ("GET", "/api/status/"), ("GET", "/api//status"), ("GET", "//api/status"),
                   ("GET", "/api/hosts/install"), ("GET", "/api/hosts/install/short"), ("GET", "/api/hosts/install/0123456789abcdef0123456789abcdeg"), ("GET", "/api/hosts/install/0123456789abcdef0123456789abcdef/other"), ("GET", "/api/hosts/register"), ("POST", "/login"), ("GET", "/login/../api/events"), ("GET", "/login//x"),
                   ("GET", "/manifest.webmanifest/"), ("GET", "/icon-192.png.map"), ("GET", "/sw.js"), ("GET", "/index.html"), ("GET", "/"), ("GET", "/api/auth%2Fstate"), ("GET", "/api/internal/auth/status"), ("POST", "/api/internal/auth/verify")] {
        assert!(call(&h, m, p, &[], None).await.gated(), "{m} {p} is not public");
    }
}

/// The gate covers every group: the API, the static fallback (the Desktop shell and its assets), the WebSocket upgrades,
/// the routes with their own secret — they pass the gate and answer by their own secret.
#[tokio::test]
async fn the_gate_covers_every_group_of_routes() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let asset = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/static/assets")).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.ends_with(".js")).unwrap();
    // a WebSocket handshake as a browser sends it from the panel's own page: `Origin`, no `Sec-Fetch-*`
    let ws = [("connection", "upgrade"), ("upgrade", "websocket"), ("sec-websocket-version", "13"), ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="), ("origin", "https://box.example")];
    for (what, path, headers) in [("API", PROTECTED.to_string(), vec![]), ("Desktop shell", "/".to_string(), vec![]), ("a deep link of the shell", "/apps/whoami".to_string(), vec![]), ("an asset", format!("/assets/{asset}"), vec![]), ("WebSocket of a terminal", "/api/projects/alpha/ptys/p1/ws".to_string(), ws.to_vec()), ("WebSocket of events", "/api/projects/alpha/events".to_string(), ws.to_vec())] {
        let r = call(&h, "GET", &path, &headers, None).await;
        assert!(r.gated(), "{what}: {} {}", r.status, r.text);
        let mut hs = headers.clone();
        let c = cookie(&t);
        hs.push(("cookie", &c));
        assert!(!call(&h, "GET", &path, &hs, None).await.gated(), "{what} with a session");
    }
    // the same handshake from a page on another port of the host, with the owner's cookie: the gate refuses it
    let mut foreign = ws.to_vec();
    foreign[4] = ("origin", "https://box.example:8452");
    let c = cookie(&t);
    foreign.push(("cookie", &c));
    for p in ["/api/projects/alpha/events", "/api/projects/alpha/ptys/p1/ws", "/api/projects/alpha/sessions/s1/ws"] { assert!(call(&h, "GET", p, &foreign, None).await.gated(), "{p}"); }
    // the Desktop shell with a session is the shell
    assert!(with(&h, &t, "GET", "/", None).await.text.to_ascii_lowercase().starts_with("<!doctype html"));
    // the routes with their own secret: past the gate, refused by their secret
    let r = call(&h, "POST", "/api/hosts/register", &[("authorization", "Bearer invented")], Some(&json!({ "address": "10.0.0.9" }))).await;
    assert!(!r.gated() && r.status.is_client_error(), "{} {}", r.status, r.text);
    let r = call(&h, "GET", "/api/hosts/install/0123456789abcdef0123456789abcdef", &[], None).await;
    assert!(!r.gated() && r.status.is_client_error(), "{} {}", r.status, r.text);
}

/// The 303 for a page a browser opens, the 401 for anything else; both `no-store`. `next` is the path and query of the
/// request, percent-encoded; a path a browser would read as another host goes back to `/`.
#[tokio::test]
async fn a_navigation_gets_303_to_the_login_page_and_anything_else_401() {
    let h = harness();
    enforce_with_code_device(&h);
    let r = call(&h, "GET", "/apps/whoami?tab=logs&x=1", &[("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")], None).await;
    assert_eq!((r.status, r.headers["location"].to_str().unwrap(), r.no_store()), (StatusCode::SEE_OTHER, "/login?next=%2Fapps%2Fwhoami%3Ftab%3Dlogs%26x%3D1", true));
    let r = call(&h, "GET", "/", &[("accept", "text/html,application/xhtml+xml")], None).await;
    assert_eq!((r.status, r.headers["location"].to_str().unwrap()), (StatusCode::SEE_OTHER, "/login?next=%2F"));
    let r = call(&h, "GET", "//evil.example/x", &[("accept", "text/html")], None).await;
    assert_eq!(r.headers["location"].to_str().unwrap(), "/login?next=%2F");
    // a form post that navigates — still to the login page
    assert_eq!(call(&h, "POST", "/api/projects", &[("sec-fetch-mode", "navigate")], None).await.status, StatusCode::SEE_OTHER);
    for (m, hs) in [("GET", vec![("accept", "application/json")]), ("GET", vec![]), ("POST", vec![("accept", "text/html")]), ("GET", vec![("sec-fetch-mode", "cors"), ("accept", "*/*")])] {
        let r = call(&h, m, PROTECTED, &hs, None).await;
        assert_eq!((r.status, r.body.clone(), r.no_store()), (StatusCode::UNAUTHORIZED, json!({ "error": "login_required", "login": "/login" }), true), "{m} {hs:?}");
    }
}

/// `off`: everything passes, as before the login; `report`: everything passes and what `enforce` would refuse is counted
/// by reason; `enforce`: refused.
#[tokio::test]
async fn each_mode_does_what_it_says() {
    let h = harness();
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK, "off");
    let t = enforce_with_code_device(&h);
    h.login().set_mode(PanelLogin::Report, "test").unwrap();
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK, "report: no cookie");
    assert_eq!(call(&h, "GET", PROTECTED, &[("cookie", &cookie(&"A".repeat(43)))], None).await.status, StatusCode::OK, "report: an invalid cookie");
    assert_eq!(call(&h, "GET", PROTECTED, &[("cookie", &cookie(&t)), ("sec-fetch-site", "same-site"), ("sec-fetch-mode", "cors")], None).await.status, StatusCode::OK, "report: from another site");
    assert_eq!(call(&h, "GET", "/api/status", &[], None).await.status, StatusCode::OK, "a public route is not counted");
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.status, StatusCode::OK);
    assert_eq!(h.login().report.counts(), json!({ "no_cookie": 1, "invalid": 1, "cross_site": 1 }));
    assert_eq!(h.s.panel_login_view()["without_session"], json!({ "no_cookie": 1, "invalid": 1, "cross_site": 1 }));
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    assert!(call(&h, "GET", PROTECTED, &[], None).await.gated());
    assert_eq!(h.login().report.no_cookie.load(std::sync::atomic::Ordering::Relaxed), 2, "enforce counts the refusals as well");
    // the env file's override wins over the store both ways
    let mut h = h;
    h.restarted(Some(PanelLogin::Off));
    assert_eq!((call(&h, "GET", PROTECTED, &[], None).await.status, h.login().set_by()), (StatusCode::OK, "CLOUDD_PANEL_LOGIN"));
    h.login().set_mode(PanelLogin::Off, "test").unwrap();
    h.restarted(Some(PanelLogin::Enforce));
    assert!(call(&h, "GET", PROTECTED, &[], None).await.gated(), "the override enforces with the stored mode off");
    h.restarted(None);
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK, "the stored off");
}

/// The install key passes the gate on any listener; a wrong one, an empty one or a key in another header does not.
#[tokio::test]
async fn the_install_key_passes_the_gate_and_nothing_like_it_does() {
    let h = harness();
    enforce_with_code_device(&h);
    let key = h.key.clone();
    assert_eq!(call(&h, "GET", PROTECTED, &[(crate::api::INTERNAL_KEY_HEADER, &key)], None).await.status, StatusCode::OK);
    // the key with its last character changed — always to another one
    let wrong = format!("{}{}", &key[..key.len() - 1], if key.ends_with('0') { '1' } else { '0' });
    assert_ne!(wrong, key);
    for (what, hs) in [("a wrong key", vec![(crate::api::INTERNAL_KEY_HEADER, wrong.as_str())]), ("an empty key", vec![(crate::api::INTERNAL_KEY_HEADER, "")]), ("the key in another header", vec![("x-cloudos-internal-key", key.as_str())]), ("the key as authorization", vec![("authorization", key.as_str())])] {
        assert!(call(&h, "GET", PROTECTED, &hs, None).await.gated(), "{what}");
    }
    // the full status for a keyed caller, only the version for a stranger
    let full = call(&h, "GET", "/api/status", &[(crate::api::INTERNAL_KEY_HEADER, &key)], None).await;
    assert_eq!(full.body["edge_host"], "box.example");
}

/// `Sec-Fetch-*`: a request from the panel itself or typed by the user rides on the cookie; from any other site — another
/// port of the same host is `same-site` — only a top-level navigation does. Without the headers (not a browser) it rides.
#[tokio::test]
async fn the_cookie_rides_only_on_same_origin_requests_and_top_level_navigations() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let c = cookie(&t);
    let table: Vec<(&str, Vec<(&str, &str)>, bool)> = vec![
        ("GET", vec![], true),
        ("POST", vec![("sec-fetch-site", "same-origin"), ("sec-fetch-mode", "cors")], true),
        ("GET", vec![("sec-fetch-site", "none"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")], true),
        ("GET", vec![("sec-fetch-site", "same-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")], true),
        ("HEAD", vec![("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")], true),
        ("GET", vec![("sec-fetch-site", "same-site"), ("sec-fetch-mode", "cors"), ("sec-fetch-dest", "empty")], false),
        ("GET", vec![("sec-fetch-site", "same-site"), ("sec-fetch-mode", "no-cors"), ("sec-fetch-dest", "image")], false),
        ("GET", vec![("sec-fetch-site", "same-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "iframe")], false),
        ("POST", vec![("sec-fetch-site", "same-site"), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")], false),
        ("POST", vec![("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "no-cors"), ("sec-fetch-dest", "empty")], false),
        // a WebSocket handshake as Chromium sends it: no `Sec-Fetch-*`, an `Origin` — only the request's own origin rides
        // ; `Host` is `box.example` unless the row names another
        ("GET", vec![("origin", "https://box.example")], true),
        ("GET", vec![("origin", "https://BOX.example")], true),
        ("GET", vec![("origin", "https://box.example:8445"), ("host", "box.example:8445")], true),
        ("GET", vec![("origin", "https://box.example:8452")], false),
        ("GET", vec![("origin", "https://box.example:8445")], false),
        ("GET", vec![("origin", "https://box.example"), ("host", "box.example:8445")], false),
        ("GET", vec![("origin", "https://box.example:443")], false),
        ("GET", vec![("origin", "http://box.example")], false),
        ("GET", vec![("origin", "null")], false),
        ("GET", vec![("origin", "https://evil.example")], false),
        ("GET", vec![("origin", "https://box.example.evil.example")], false),
        ("GET", vec![("origin", "")], false),
        ("GET", vec![("sec-fetch-site", "SAME-ORIGIN")], false),
        ("GET", vec![("sec-fetch-site", "")], false),
    ];
    for (m, hs, rides) in table {
        let mut all = hs.clone();
        all.push(("cookie", &c));
        assert_eq!(!call(&h, m, PROTECTED, &all, None).await.gated(), rides, "{m} {hs:?}");
    }
}

/// Several cookies of our name: the request is in if any is a live session — in any order, in one `Cookie` line or in
/// several; at most eight values are looked at.
#[tokio::test]
async fn any_of_several_cookies_of_our_name_may_carry_the_session() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let junk = "B".repeat(43);
    let line = format!("{}; other=1; {}", cookie(&junk), cookie(&t));
    assert_eq!(call(&h, "GET", PROTECTED, &[("cookie", &line)], None).await.status, StatusCode::OK);
    let line = format!("{}; {}", cookie(&t), cookie("short"));
    assert_eq!(call(&h, "GET", PROTECTED, &[("cookie", &line)], None).await.status, StatusCode::OK);
    assert_eq!(call(&h, "GET", PROTECTED, &[("cookie", &cookie(&junk)), ("cookie", &cookie(&t))], None).await.status, StatusCode::OK, "two Cookie lines");
    // a cookie whose name only looks like ours
    for name in ["__host-cloudos-session", "__Host-cloudos-session2", " __Host-cloudos-sessio", "cloudos-session"] {
        assert!(call(&h, "GET", PROTECTED, &[("cookie", &format!("{name}={t}"))], None).await.gated(), "{name}");
    }
    let many = (0..8).map(|i| cookie(&format!("{i}").repeat(43))).chain(std::iter::once(cookie(&t))).collect::<Vec<_>>().join("; ");
    assert!(call(&h, "GET", PROTECTED, &[("cookie", &many)], None).await.gated(), "the ninth value is not looked at");
}

/// An automation session past its end, a revoked one, an idle one: refused. Idle expiry follows `remember_days` (30, 90,
/// 0 = never), counted from the last visit.
#[tokio::test]
async fn expired_revoked_and_idle_sessions_are_refused() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let (auto, _, _) = h.login().automation("e2e", 600).unwrap();
    let auto = auto.expose().to_string();
    assert_eq!(with(&h, &auto, "GET", PROTECTED, None).await.status, StatusCode::OK);
    // the test clock is the real one plus a skew: margins of a few seconds keep a tick of the real clock out of it
    h.login().advance(590);
    assert_eq!(with(&h, &auto, "GET", PROTECTED, None).await.status, StatusCode::OK);
    h.login().advance(10);
    assert!(with(&h, &auto, "GET", PROTECTED, None).await.gated(), "past its end");
    // revoked by its logout
    assert_eq!(with(&h, &t, "POST", "/api/auth/logout", None).await.status, StatusCode::OK);
    assert!(with(&h, &t, "GET", PROTECTED, None).await.gated(), "revoked");
    // idle, with each setting
    for (days, idle) in [(30u32, Some(30 * 86_400)), (90, Some(90 * 86_400)), (0, None)] {
        let (code, _) = h.login().issue_code("server", true).unwrap();
        let (tok, _, _) = h.login().pair_plain(&code, "x", "", "box.example").unwrap();
        let tok = tok.expose().to_string();
        assert_eq!(with(&h, &tok, "PUT", "/api/auth/settings", Some(&json!({ "remember_days": days }))).await.status, StatusCode::OK);
        // a visit shortly before the limit keeps it alive, and the count starts again from there
        h.login().advance(idle.unwrap_or(400 * 86_400) - 10);
        assert_eq!(with(&h, &tok, "GET", PROTECTED, None).await.status, StatusCode::OK, "{days}: a visit in time");
        h.login().advance(idle.unwrap_or(400 * 86_400) - 10);
        assert_eq!(with(&h, &tok, "GET", PROTECTED, None).await.status, StatusCode::OK, "{days}: again in time");
        if let Some(i) = idle {
            h.login().advance(i + 5);
            assert!(with(&h, &tok, "GET", PROTECTED, None).await.gated(), "{days}: idle too long");
            assert!(with(&h, &tok, "GET", PROTECTED, None).await.gated());
        } else {
            h.login().advance(5 * 365 * 86_400);
            assert_eq!(with(&h, &tok, "GET", PROTECTED, None).await.status, StatusCode::OK, "until revoked");
        }
    }
    for bad in [1, 7, 60, 365] { assert_eq!(h.login().set_settings(bad).err().map(|e| e.to_string()).is_some(), true, "{bad}"); }
}

/// The cookie slides: set again with the same value and a fresh Max-Age at most once a day; `last_seen_at` is written at
/// most once a minute.
#[tokio::test]
async fn the_cookie_slides_once_a_day_and_last_seen_is_written_once_a_minute() {
    let h = harness();
    let (_, t) = enable(&h, Alg::Es256).await;
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.cookie(), None);
    h.login().advance(login::REISSUE_EVERY - 10);
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.cookie(), None);
    h.login().advance(10);
    let r = with(&h, &t, "GET", PROTECTED, None).await;
    assert_eq!(r.set_cookie_line(), Some(format!("__Host-cloudos-session={t}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000")));
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.cookie(), None, "once a day");
    // a logout's clearing cookie is not overwritten by the slide
    h.login().advance(login::REISSUE_EVERY);
    assert_eq!(with(&h, &t, "POST", "/api/auth/logout", None).await.cookie().as_deref(), Some(""));
    // last seen
    let h = harness();
    let (_, t) = enable(&h, Alg::Es256).await;
    let seen = |h: &H| h.s.store.login_rows().unwrap().1.iter().map(|s| s.last_seen_at).max().unwrap();
    let t0 = seen(&h);
    h.login().advance(30);
    with(&h, &t, "GET", PROTECTED, None).await;
    assert_eq!(seen(&h), t0, "not within a minute");
    h.login().advance(31);
    with(&h, &t, "GET", PROTECTED, None).await;
    assert!((t0 + 61..=t0 + 63).contains(&seen(&h)), "written after a minute");
}

// ---------------------------------------------------------------------------------------------------------------------
// Codes

#[tokio::test]
async fn a_pairing_code_lives_ten_minutes_and_a_new_one_cancels_the_old() {
    let h = harness();
    let (_, t) = enable(&h, Alg::Es256).await;
    async fn issue(h: &H, t: &str) -> Resp { with(h, t, "POST", "/api/auth/devices/code", None).await }
    // (a code issued here makes a passkey device only: its first step is `pair/begin`)
    async fn begin(h: &H, code: &str) -> Resp { call(h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await }
    let first = issue(&h, &t).await;
    assert_eq!((first.status, first.body["url"].as_str(), first.no_store()), (StatusCode::OK, Some("https://box.example/login"), true));
    let c1 = first.body["code"].as_str().unwrap().to_string();
    assert!(c1.len() == 8 && c1.bytes().all(|b| b.is_ascii_digit()));
    let c2 = issue(&h, &t).await.body["code"].as_str().unwrap().to_string();
    if c1 != c2 { assert_eq!(begin(&h, &c1).await.body["code"], "code_rejected", "the old code ended"); }
    h.login().advance(login::CODE_TTL);
    assert_eq!(begin(&h, &c2).await.body["code"], "code_rejected", "ten minutes");
    let c3 = issue(&h, &t).await.body["code"].as_str().unwrap().to_string();
    h.login().advance(login::CODE_TTL - 10);
    // typed with a space and a dash
    let typed = format!("{} {}-", &c3[..4], &c3[4..]);
    let r = pair_passkey(&h, &typed, &SoftKey::new(Alg::Ed25519), "Tablet").await;
    assert_eq!((r.status, r.body["device"]["kind"].as_str()), (StatusCode::OK, Some("passkey")), "{}", r.text);
    assert_eq!(begin(&h, &c3).await.body["code"], "code_rejected", "one code, one device");
    // the active code's expiry and attempts show to a session only
    let c4 = issue(&h, &t).await;
    let d = with(&h, &t, "GET", "/api/auth/devices", None).await;
    assert_eq!((d.body["code"]["attempts"].as_u64(), d.body["code"]["attempts_max"].as_u64(), d.body["code"]["expires_at"].as_str().is_some()), (Some(0), Some(5), true));
    assert!(!d.text.contains(c4.body["code"].as_str().unwrap()), "the code is shown once");
    assert_eq!(with(&h, &t, "DELETE", "/api/auth/devices/code", None).await.status, StatusCode::NO_CONTENT);
    assert_eq!(with(&h, &t, "GET", "/api/auth/devices", None).await.body["code"], Value::Null);
    let ev = h.login_events();
    assert!(ev.iter().any(|m| m.contains("a code for a new device was issued on device “Phone”")) && ev.iter().any(|m| m.contains("the code for a new device was cancelled")), "{ev:?}");
    for m in &ev { for c in [&c1, &c2] { assert!(!m.contains(c.as_str()), "an event carries a code: {m}"); } }
}

/// Four wrong guesses leave the code working; the fifth burns it. Every wrong answer is the same as for no code at all.
#[tokio::test]
async fn the_fifth_wrong_guess_burns_the_code() {
    let h = harness();
    let none = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": "12345678" }))).await;
    assert_eq!((none.status, none.body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("code_rejected")));
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let wrong = if code == "00000000" { "11111111" } else { "00000000" };
    for i in 0..4 {
        let r = call(&h, "POST", if i % 2 == 0 { "/api/auth/pair/plain" } else { "/api/auth/pair/begin" }, &[], Some(&json!({ "code": wrong }))).await;
        assert_eq!(r.text, none.text, "guess {i}");
    }
    assert_eq!(h.login().code_state().map(|c| c.1), Some(4));
    assert_eq!(call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code, "name": "a" }))).await.status, StatusCode::OK, "four wrong guesses leave it working");
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let wrong = if code == "00000000" { "11111111" } else { "00000000" };
    for g in [wrong, "1234", "abcdefgh", "", wrong] { assert_eq!(call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": g }))).await.text, none.text); }
    assert_eq!(h.login().code_state(), None, "burned");
    assert_eq!(call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code }))).await.text, none.text);
    // the event is written with the guess, after its answer, and nothing waits for that write
    let t0 = std::time::Instant::now();
    while !h.login_events().iter().any(|m| m.contains("is void")) && t0.elapsed() < std::time::Duration::from_secs(2) { tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
    assert!(h.login_events().iter().any(|m| m.contains("is void")));
    // the attempts survive a restart
    let mut h = h;
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let wrong = if code == "00000000" { "11111111" } else { "00000000" };
    for _ in 0..3 { call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": wrong }))).await; }
    // (the writes after the answers run on their own; the restart comes once they are done)
    h.login().flush();
    h.restarted(None);
    assert_eq!(h.login().code_state().map(|c| c.1), Some(3));
}

/// One code makes one device even when the finishes race: eight plain pairings at once, then two passkey pairings with two
/// tickets of the same code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_makes_exactly_one_device_even_when_finishes_race() {
    let h = Arc::new(harness());
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let mut tasks = Vec::new();
    for i in 0..8 {
        let (h, code) = (h.clone(), code.clone());
        tasks.push(tokio::spawn(async move { call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code, "name": format!("d{i}") }))).await.status }));
    }
    let mut ok = 0;
    for t in tasks { if t.await.unwrap() == StatusCode::OK { ok += 1; } }
    assert_eq!((ok, h.login().counts().0), (1, 1));
    // threads straight on the login, no runtime in between
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let wins: usize = std::thread::scope(|sc| (0..8).map(|_| sc.spawn(|| h.login().pair_plain(&code, "t", "", "box.example").is_ok())).collect::<Vec<_>>().into_iter().map(|j| j.join().unwrap() as usize).sum());
    assert_eq!((wins, h.login().counts().0), (1, 2));
    // two tickets of one code, two passkeys, both finishes at once
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (k1, k2) = (SoftKey::new(Alg::Es256), SoftKey::new(Alg::Ed25519));
    let b1 = call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await;
    let b2 = call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await;
    assert_ne!(b1.body["ticket"], b2.body["ticket"]);
    let f1 = json!({ "ticket": b1.body["ticket"], "name": "p1", "credential": reg_credential(&k1, &unb64(&b1.body["options"]["challenge"]), &Reg::default()) });
    let f2 = json!({ "ticket": b2.body["ticket"], "name": "p2", "credential": reg_credential(&k2, &unb64(&b2.body["options"]["challenge"]), &Reg::default()) });
    let (ha, hb) = (h.clone(), h.clone());
    let (r1, r2) = tokio::join!(tokio::spawn(async move { call(&ha, "POST", "/api/auth/pair/finish", &[], Some(&f1)).await.status }), tokio::spawn(async move { call(&hb, "POST", "/api/auth/pair/finish", &[], Some(&f2)).await.status }));
    let mut st = [r1.unwrap(), r2.unwrap()];
    st.sort();
    assert_eq!(st, [StatusCode::OK, StatusCode::BAD_REQUEST]);
    assert_eq!(h.login().counts().0, 3);
    // a ticket is bound to its code: one of another code, or an invented one, does not pair
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let b = call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await;
    let r = call(&h, "POST", "/api/auth/pair/finish", &[], Some(&json!({ "ticket": b64(&[1; 32]), "credential": reg_credential(&SoftKey::new(Alg::Es256), &unb64(&b.body["options"]["challenge"]), &Reg::default()) }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

/// While the login is off, codes come only from the server: the API does not issue them, even to a session.
#[tokio::test]
async fn codes_are_not_issued_through_the_api_while_the_login_is_off() {
    let h = harness();
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (t, _, _) = h.login().pair_plain(&code, "x", "", "box.example").unwrap();
    let r = with(&h, t.expose(), "POST", "/api/auth/devices/code", None).await;
    assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::CONFLICT, Some("login_off")));
    // a code a device issued ends with that device
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (t2, s2, _) = h.login().pair_plain(&code, "the second device", "", "box.example").unwrap();
    let c = with(&h, t2.expose(), "POST", "/api/auth/devices/code", None).await.body["code"].as_str().unwrap().to_string();
    assert_eq!(with(&h, t.expose(), "DELETE", &format!("/api/auth/devices/{}", s2.device_id), None).await.status, StatusCode::NO_CONTENT);
    assert_eq!(call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": c }))).await.body["code"], "code_rejected");
}

// ---------------------------------------------------------------------------------------------------------------------
// Enable

#[tokio::test]
async fn enable_wipes_every_earlier_device_session_and_code() {
    let h = harness();
    let mut old = Vec::new();
    for n in ["a", "b"] { let (code, _) = h.login().issue_code("server", true).unwrap(); old.push(h.login().pair_plain(&code, n, "", "box.example").unwrap().0.expose().to_string()); }
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (_, t) = enable(&h, Alg::Rs256).await;
    assert_eq!((h.login().counts(), h.login().mode(), h.login().code_state()), ((1, 1), PanelLogin::Enforce, None));
    for o in &old { assert!(with(&h, o, "GET", PROTECTED, None).await.gated()); }
    assert_eq!(call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code }))).await.body["code"], "code_rejected");
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.status, StatusCode::OK);
    // in the store as well: a restart finds the same
    let mut h = h;
    h.restarted(None);
    assert_eq!((h.login().counts(), h.login().mode()), ((1, 1), PanelLogin::Enforce));
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.status, StatusCode::OK);
    let ev = h.login_events();
    assert!(ev.iter().any(|m| m.contains("the panel sign-in was turned on with the passkey of device “Phone”, former devices deleted (2); sign-in mode: enforce (was off)")), "{ev:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_concurrent_enables_one_wins() {
    let h = Arc::new(harness());
    let (k1, k2) = (SoftKey::new(Alg::Es256), SoftKey::new(Alg::Ed25519));
    let b1 = call(&h, "POST", "/api/auth/enable/begin", &[], None).await;
    let b2 = call(&h, "POST", "/api/auth/enable/begin", &[], None).await;
    let f1 = json!({ "name": "one", "credential": reg_credential(&k1, &unb64(&b1.body["options"]["challenge"]), &Reg::default()) });
    let f2 = json!({ "name": "two", "credential": reg_credential(&k2, &unb64(&b2.body["options"]["challenge"]), &Reg::default()) });
    let (ha, hb) = (h.clone(), h.clone());
    let (r1, r2) = tokio::join!(tokio::spawn(async move { call(&ha, "POST", "/api/auth/enable/finish", &[], Some(&f1)).await }), tokio::spawn(async move { call(&hb, "POST", "/api/auth/enable/finish", &[], Some(&f2)).await }));
    let (r1, r2) = (r1.unwrap(), r2.unwrap());
    let mut st = [r1.status, r2.status];
    st.sort();
    assert_eq!(st, [StatusCode::OK, StatusCode::CONFLICT], "{} / {}", r1.text, r2.text);
    let loser = if r1.status == StatusCode::OK { &r2 } else { &r1 };
    assert_eq!((loser.body["code"].as_str(), loser.cookie()), (Some("not_off"), None));
    assert_eq!(h.login().counts(), (1, 1));
}

#[tokio::test]
async fn enable_is_not_available_unless_the_login_is_off() {
    let h = harness();
    let (_, t) = enable(&h, Alg::Es256).await;
    for mode in [PanelLogin::Enforce, PanelLogin::Report] {
        h.login().set_mode(mode, "test").unwrap();
        let r = call(&h, "POST", "/api/auth/enable/begin", &[], None).await;
        assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::CONFLICT, Some("not_off")), "{mode:?}");
        assert_eq!(with(&h, &t, "GET", "/api/auth/state", None).await.body["can_enable"], false);
    }
    // the env file says off, the store says enforce: the owner turns it off on the server first
    let mut h = h;
    h.restarted(Some(PanelLogin::Off));
    assert_eq!(call(&h, "POST", "/api/auth/enable/begin", &[], None).await.status, StatusCode::CONFLICT);
    // a challenge taken while off does not enable after the login went on
    h.login().set_mode(PanelLogin::Off, "test").unwrap();
    h.restarted(None);
    let b = call(&h, "POST", "/api/auth/enable/begin", &[], None).await;
    assert_eq!(b.status, StatusCode::OK);
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    let r = call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "credential": reg_credential(&SoftKey::new(Alg::Es256), &unb64(&b.body["options"]["challenge"]), &Reg::default()) }))).await;
    assert_eq!((r.status, r.cookie()), (StatusCode::CONFLICT, None));
}

// ---------------------------------------------------------------------------------------------------------------------
// Sessions and devices

#[tokio::test]
async fn removing_a_device_cuts_its_sessions_at_once_and_logout_keeps_the_device() {
    let h = harness();
    let (mut ka, ta1) = enable(&h, Alg::Es256).await;
    let ta2 = login_with(&h, &mut ka, &Get::default()).await.cookie().unwrap();
    let code = with(&h, &ta1, "POST", "/api/auth/devices/code", None).await.body["code"].as_str().unwrap().to_string();
    h.login().advance(1);
    let kb = SoftKey::new(Alg::Ed25519);
    let tb = pair_passkey(&h, &code, &kb, "Laptop").await.cookie().unwrap();
    let devices = with(&h, &tb, "GET", "/api/auth/devices", None).await;
    let list = devices.body["devices"].as_array().unwrap().clone();
    assert_eq!(list.iter().map(|d| (d["name"].as_str().unwrap(), d["kind"].as_str().unwrap(), d["current"].as_bool().unwrap(), d["sessions"].as_u64().unwrap())).collect::<Vec<_>>(), vec![("Phone", "passkey", false, 2), ("Laptop", "passkey", true, 1)]);
    assert_eq!(list[1]["transports"], json!(["hybrid", "internal"]), "known transports only");
    // never a credential id or a key
    for k in [&ka.id, &kb.id] { assert!(!devices.text.contains(&b64(k))); }
    let a_id = list[0]["id"].as_str().unwrap().to_string();
    // logout of one session: the device and its other session stay
    assert_eq!(with(&h, &ta2, "POST", "/api/auth/logout", None).await.status, StatusCode::OK);
    assert_eq!(with(&h, &ta1, "GET", PROTECTED, None).await.status, StatusCode::OK);
    assert_eq!(h.login().counts(), (2, 2));
    // rename
    let r = with(&h, &tb, "PATCH", &format!("/api/auth/devices/{a_id}"), Some(&json!({ "name": "  Pixel\u{7} 9 " }))).await;
    assert_eq!(r.body["name"], "Pixel 9");
    assert_eq!(with(&h, &tb, "PATCH", &format!("/api/auth/devices/{a_id}"), Some(&json!({ "name": " " }))).await.status, StatusCode::BAD_REQUEST);
    // remove A from B: A's sessions end at once, its passkey no longer logs in
    assert_eq!(with(&h, &tb, "DELETE", &format!("/api/auth/devices/{a_id}"), None).await.status, StatusCode::NO_CONTENT);
    assert!(with(&h, &ta1, "GET", PROTECTED, None).await.gated());
    assert_eq!(login_with(&h, &mut ka, &Get::default()).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(with(&h, &tb, "DELETE", &format!("/api/auth/devices/{a_id}"), None).await.status, StatusCode::NOT_FOUND);
    // the last device is not removed while the login is on
    let b_id = with(&h, &tb, "GET", "/api/auth/devices", None).await.body["devices"][0]["id"].as_str().unwrap().to_string();
    let r = with(&h, &tb, "DELETE", &format!("/api/auth/devices/{b_id}"), None).await;
    assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::CONFLICT, Some("conflict")));
    assert!(h.login_events().iter().any(|m| m == "device “Pixel 9” is disconnected, its sessions are ended"), "{:?}", h.login_events());
    // in the store: a restart does not bring A back
    let mut h = h;
    h.restarted(None);
    assert_eq!(h.login().counts(), (1, 1));
}

#[tokio::test]
async fn revoke_others_keeps_only_the_callers_session_and_off_turns_the_login_off() {
    let h = harness();
    let (mut k, t1) = enable(&h, Alg::Es256).await;
    let t2 = login_with(&h, &mut k, &Get::default()).await.cookie().unwrap();
    let t3 = enforce_with_code_device_on(&h);
    assert_eq!(with(&h, &t2, "POST", "/api/auth/devices/revoke-others", None).await.body["ended"], 2);
    assert!(with(&h, &t1, "GET", PROTECTED, None).await.gated() && with(&h, &t3, "GET", PROTECTED, None).await.gated());
    assert_eq!(with(&h, &t2, "GET", PROTECTED, None).await.status, StatusCode::OK);
    assert_eq!(h.login().counts(), (2, 1), "the devices stay");
    let r = with(&h, &t2, "POST", "/api/auth/off", None).await;
    assert_eq!((r.status, r.body["mode"].as_str()), (StatusCode::OK, Some("off")));
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK);
    assert!(h.login_events().iter().any(|m| m == "panel sign-in mode: off (was enforce); changed by device “Phone”"), "{:?}", h.login_events());
}

/// A code device on a login that is already on.
fn enforce_with_code_device_on(h: &H) -> String {
    let (code, _) = h.login().issue_code("server", true).unwrap();
    h.login().pair_plain(&code, "Tablet", "", "box.example").unwrap().0.expose().to_string()
}

// ---------------------------------------------------------------------------------------------------------------------
// Every listener, fail closed, the status

/// The gate stands on every listener the core serves: the edge's socket, the loopback port, an operator's address, the
/// docker bridge of an old edge — and on the loopback port the install key passes it, the internal verify route answers.
#[tokio::test]
async fn the_gate_stands_on_every_listener() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let s = &h.s;
    let listeners = [
        ("the edge's socket", crate::api::router(s.clone())),
        ("loopback", crate::api::tcp_router(s.clone(), crate::api::router(s.clone()), Some("127.0.0.1:7100".parse().unwrap()))),
        ("every address", crate::api::tcp_router(s.clone(), crate::api::router(s.clone()), Some("0.0.0.0:7100".parse().unwrap()))),
        ("an operator's address", crate::api::tcp_router(s.clone(), crate::api::router(s.clone()), Some("172.17.0.1:7100".parse().unwrap()))),
        ("the docker bridge", crate::api::bridge_router(s, crate::api::router(s.clone()))),
    ];
    for (what, app) in &listeners {
        for p in [PROTECTED, "/", "/api/no-such-route", "/api/internal/auth/status"] {
            assert!(call_on(app, "GET", p, &[("host", "127.0.0.1:7100")], None).await.gated() || call_on(app, "GET", p, &[("host", "127.0.0.1:7100")], None).await.status == StatusCode::NOT_FOUND, "{what} {p}");
            assert!(call_on(app, "GET", p, &[("host", "127.0.0.1:7100")], None).await.status != StatusCode::OK, "{what} {p}");
        }
        assert_eq!(call_on(app, "GET", PROTECTED, &[("cookie", &cookie(&t))], None).await.status, StatusCode::OK, "{what}");
        assert_eq!(call_on(app, "GET", PROTECTED, &[("host", "127.0.0.1:7100"), (crate::api::INTERNAL_KEY_HEADER, &h.key)], None).await.status, StatusCode::OK, "{what}");
    }
    // the internal verify route is gone (nothing called it, and it took the bare key): on no listener does it answer
    // whether a token is a session
    let v = |tok: &str| json!({ "token": tok });
    for (what, app) in &listeners {
        let r = call_on(app, "POST", "/api/internal/auth/verify", &[("host", "127.0.0.1:7100"), (crate::api::INTERNAL_KEY_HEADER, &h.key)], Some(&v(&t))).await;
        assert!(r.body.get("ok").is_none() && r.body.get("session_id").is_none(), "{what}: {} {}", r.status, r.text.chars().take(80).collect::<String>());
    }
}

/// A state that cannot be read: in `enforce` everything without the install key is refused (no session can be found);
/// the env file's `off` opens the panel; `cloudd login off` does too. A damaged stored mode counts as `enforce`.
#[tokio::test]
async fn a_state_that_cannot_be_read_fails_closed_and_the_owner_gets_back_in_from_the_server() {
    let mut h = harness();
    let t = enforce_with_code_device(&h);
    h.s.store.break_login();
    h.restarted(None);
    assert!(h.login().broken().is_some());
    assert_eq!(h.login().mode(), PanelLogin::Enforce);
    assert!(with(&h, &t, "GET", PROTECTED, None).await.gated(), "a session that cannot be read is none");
    assert_eq!(call(&h, "GET", PROTECTED, &[(crate::api::INTERNAL_KEY_HEADER, &h.key)], None).await.status, StatusCode::OK, "the host's services");
    assert_eq!(call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": "12345678" }))).await.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(h.s.panel_login_view()["broken"], true);
    // the env file
    h.restarted(Some(PanelLogin::Off));
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK);
    // `cloudd login off` on the store (the core not running), then a start without the override
    h.restarted(None);
    let v = crate::login_api::op(h.login(), &crate::login_api::CliOp::Off).unwrap();
    assert_eq!(v["mode"], "off");
    h.restarted(None);
    assert!(h.login().broken().is_some());
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK, "the stored off opens it even with the tables gone");
    // a damaged stored mode
    let h2 = harness();
    h2.s.store.put_kv("panel_login.mode", &json!("enforced")).unwrap();
    let mut h2 = h2;
    h2.restarted(None);
    assert_eq!((h2.login().mode(), h2.login().broken().is_some()), (PanelLogin::Enforce, true));
    assert!(call(&h2, "GET", PROTECTED, &[], None).await.gated());
    crate::login_api::op(h2.login(), &crate::login_api::CliOp::Off).unwrap();
    assert_eq!((h2.login().mode(), h2.login().broken()), (PanelLogin::Off, None), "off repairs it");
}

/// Damaged settings are no dead end: they are no security state — the defaults apply (told once), the login stays
/// whole, `on`, `add-device` and the enable action work, and the next write of the settings replaces them.
#[tokio::test]
async fn damaged_settings_fall_back_to_the_defaults_and_the_next_write_replaces_them() {
    use crate::login_api::{op, CliOp};
    let mut h = harness();
    for bad in [json!({ "remember_days": 7 }), json!("not settings"), json!(null)] {
        h.s.store.put_kv(login::KV_SETTINGS, &bad).unwrap();
        h.restarted(None);
        assert_eq!(h.login().broken(), None, "{bad}");
        assert_eq!(h.login().devices_view(None)["settings"], json!({ "remember_days": 90 }), "{bad}");
    }
    assert_eq!(call(&h, "POST", "/api/auth/enable/begin", &[], None).await.status, StatusCode::OK, "enable is open");
    assert!(op(h.login(), &CliOp::AddDevice { without_key: false }).is_ok());
    let t = enforce_with_code_device(&h);
    assert_eq!(op(h.login(), &CliOp::On).unwrap()["mode"], "enforce");
    assert_eq!(with(&h, &t, "PUT", "/api/auth/settings", Some(&json!({ "remember_days": 30 }))).await.status, StatusCode::OK);
    assert_eq!(h.s.store.get_kv(login::KV_SETTINGS).unwrap(), Some(json!({ "remember_days": 30 })), "the write replaced the damaged value");
    h.restarted(None);
    assert_eq!(h.login().devices_view(None)["settings"], json!({ "remember_days": 30 }));
}

/// The status is public — the installer and the update watchdog wait on it — but with the login on, a stranger learns
/// only the version.
#[tokio::test]
async fn the_status_tells_a_stranger_only_the_version_while_the_login_is_on() {
    let h = harness();
    let full = call(&h, "GET", "/api/status", &[], None).await;
    assert_eq!((full.status, full.body["edge_host"].as_str()), (StatusCode::OK, Some("box.example")), "off: as before");
    let t = enforce_with_code_device(&h);
    let r = call(&h, "GET", "/api/status", &[("x-desktop-presence", "visible")], None).await;
    assert_eq!(r.body.as_object().unwrap().keys().cloned().collect::<Vec<_>>(), vec!["build", "login", "version"]);
    assert!(r.no_store());
    assert!(h.s.agents.desktop_away(), "a stranger does not mark the owner present");
    assert_eq!(with(&h, &t, "GET", "/api/status", None).await.body["edge_host"], "box.example");
    assert_eq!(call(&h, "GET", "/api/status", &[(crate::api::INTERNAL_KEY_HEADER, &h.key)], None).await.body["edge_host"], "box.example");
}

#[test]
fn the_pwa_files_let_through_are_the_ones_the_desktop_build_has() {
    let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/static"));
    for f in login::PWA_FILES { assert!(dir.join(&f[1..]).is_file(), "{f}"); }
    let m: Value = serde_json::from_str(include_str!("../static/manifest.webmanifest")).unwrap();
    let mut named: Vec<String> = m["icons"].as_array().unwrap().iter().map(|i| i["src"].as_str().unwrap().to_string()).collect();
    for s in m["shortcuts"].as_array().unwrap() { for i in s["icons"].as_array().unwrap() { named.push(i["src"].as_str().unwrap().to_string()); } }
    let index = std::fs::read_to_string(dir.join("index.html")).unwrap();
    for cap in regex_lite::Regex::new(r#"<link[^>]+rel="(?:icon|apple-touch-icon|manifest)"[^>]*href="([^"]+)""#).unwrap().captures_iter(&index) { named.push(cap[1].to_string()); }
    named.retain(|n| !n.starts_with("/agents/"));
    assert!(named.len() >= 6, "{named:?}");
    for n in &named { assert!(login::PWA_FILES.contains(&n.as_str()), "{n} is fetched to install the PWA but is not in login::PWA_FILES"); }
    for f in login::PWA_FILES { assert!(named.contains(&f.to_string()), "{f} is public but nothing names it"); }
}

// ---------------------------------------------------------------------------------------------------------------------
// I2: the token is nowhere

#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for Captured {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend_from_slice(b); Ok(b.len()) }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// A full round — enable, requests with the cookie, the slide, the internal verify, every refusal, logout, the CLI's
/// automation session — with every log line captured at TRACE: no token is in the log, in an event, in a `Debug`, in the
/// store in clear, or in an answer other than the `Set-Cookie` that gives it.
#[tokio::test]
async fn the_token_is_never_in_a_log_an_event_a_debug_output_or_the_store() {
    // tracing decides once per call site whether anybody listens; while a single scoped subscriber exists, it asks only the
    // thread that hits the call site first — another test's thread, where nobody listens, and the site is off for good. A
    // second, silent subscriber makes it ask all of them.
    let _silent = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let buf = Captured::default();
    let w = buf.clone();
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(move || w.clone()).finish();
    let _guard = tracing::subscriber::set_default(sub);
    let h = harness();
    let (mut k, t1) = enable(&h, Alg::Es256).await;
    let r = login_with(&h, &mut k, &Get::default()).await;
    let t2 = r.cookie().unwrap();
    let mut seen_bodies = vec![r.text.clone()];
    for (m, p) in [("GET", PROTECTED), ("GET", "/api/auth/devices"), ("GET", "/api/auth/state"), ("POST", "/api/auth/devices/code"), ("GET", "/api/no-such"), ("GET", "/api/status"), ("GET", "/api/system/perimeter")] {
        seen_bodies.push(with(&h, &t1, m, p, None).await.text);
    }
    h.login().advance(login::REISSUE_EVERY + 1);
    seen_bodies.push(with(&h, &t1, "GET", PROTECTED, None).await.text);
    seen_bodies.push(call(&h, "GET", PROTECTED, &[("cookie", &cookie(&t1)), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "cors")], None).await.text);
    seen_bodies.push(login_with(&h, &mut k, &Get { tamper_sig: true, ..Get::default() }).await.text);
    let lo = crate::api::tcp_router(h.s.clone(), crate::api::router(h.s.clone()), Some("127.0.0.1:7100".parse().unwrap()));
    seen_bodies.push(call_on(&lo, "POST", "/api/internal/auth/verify", &[("host", "127.0.0.1:7100"), (crate::api::INTERNAL_KEY_HEADER, &h.key)], Some(&json!({ "token": t2 }))).await.text);
    seen_bodies.push(call_on(&lo, "POST", "/api/internal/auth/verify", &[("host", "127.0.0.1:7100"), (crate::api::INTERNAL_KEY_HEADER, &h.key)], Some(&json!({ "token": [t2.clone()] }))).await.text);
    seen_bodies.push(with(&h, &t2, "POST", "/api/auth/logout", None).await.text);
    let v = crate::login_api::op(h.login(), &crate::login_api::CliOp::Session { name: "e2e".into(), ttl_secs: 600 }).unwrap();
    let t3 = v["token"].as_str().unwrap().to_string();
    seen_bodies.push(with(&h, &t3, "GET", PROTECTED, None).await.text);
    seen_bodies.push(serde_json::to_string(&crate::login_api::op(h.login(), &crate::login_api::CliOp::Status).unwrap()).unwrap());
    let (tok, info, dev) = h.login().login(&h.login().devices_view(None)["devices"][0]["id"].as_str().unwrap().to_string(), 1_000_000, "box.example", &h.login().challenge(&login::Purpose::Login)).unwrap();
    let debug = format!("{tok:?} {info:?} {dev:?} {:?} {:?} {:?}", crate::login::Caller::Session(info.clone()), h.s.store.login_rows().unwrap(), crate::login::LoginError::Login(webauthn::Fail::Signature));
    let tokens = [t1.as_str(), t2.as_str(), t3.as_str(), tok.expose()];
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("panel sign-in"), "the capture works: {} {:?}", log.len(), log.chars().take(600).collect::<String>());
    let events = h.s.store.recent_events(500).unwrap().into_iter().map(|e| e.message).collect::<Vec<_>>().join("\n");
    let db = std::fs::read(h.s.cfg.db_path()).unwrap();
    let wal = std::fs::read(h.s.cfg.db_path().with_extension("db-wal")).unwrap_or_default();
    for t in tokens {
        assert!(!log.contains(t), "the log carries a token");
        assert!(!events.contains(t), "an event carries a token");
        assert!(!debug.contains(t), "a Debug carries a token");
        assert!(!seen_bodies.iter().any(|b| b.contains(t)), "an answer carries a token");
        let raw = t.as_bytes();
        assert!(!db.windows(raw.len()).any(|w| w == raw) && !wal.windows(raw.len()).any(|w| w == raw), "the store keeps a token in clear");
    }
    assert!(!log.contains(&b64(&k.id)) && !events.contains(&b64(&k.id)), "no credential id in the log or an event");
    assert!(debug.contains("Token(…)"));
}

/// What a caller without a session can make the core keep or read is bounded: the challenges (the oldest goes first), the
/// body of a ceremony (64 KB), the body of a refused request (never read).
#[tokio::test]
async fn what_a_stranger_can_make_the_core_keep_or_read_is_bounded() {
    let h = harness();
    // nothing is kept for an issued challenge (`a_strangers_flood_of_begins_pushes_out_nobodys_ceremony`)
    for _ in 0..200 { call(&h, "POST", "/api/auth/login/begin", &[], None).await; }
    assert_eq!(h.login().spent_kept(), 0);
    let big = json!({ "credential": { "response": { "clientDataJSON": "A".repeat(70 * 1024), "authenticatorData": "", "signature": "" } } });
    assert_eq!(call(&h, "POST", "/api/auth/login/finish", &[], Some(&big)).await.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": "1".repeat(70 * 1024) }))).await.status, StatusCode::PAYLOAD_TOO_LARGE);
    enforce_with_code_device(&h);
    let r = call(&h, "POST", "/api/files/home/upload?path=x", &[], Some(&json!({ "pad": "x".repeat(8 << 20) }))).await;
    assert!(r.gated(), "refused before the body is read");
    // the log of refusals keeps at most 256 kinds a minute, whatever paths a caller makes up
    for i in 0..400 { call(&h, "GET", &format!("/api/x{i}/y/z"), &[], None).await; }
    assert!(h.login().report.no_cookie.load(std::sync::atomic::Ordering::Relaxed) >= 401);
}

// ---------------------------------------------------------------------------------------------------------------------
// The CLI, the reports

/// `cloudd login …` works on the store: every operation, the same answers whatever runs; nothing is sent to whatever listens
/// on the core's loopback port — the install key least of all — and the CLI's internal routes are gone.
#[tokio::test]
async fn the_cli_works_on_the_store_and_sends_nothing_to_the_loopback_port() {
    use crate::login_api::{op, CliOp};
    let mut h = harness();
    let l = h.login();
    assert_eq!(op(l, &CliOp::On).err().map(|e| e.to_string()), Some("there is no device that can sign in: add a device first (cloudd login add-device)".into()));
    let v = op(l, &CliOp::AddDevice { without_key: true }).unwrap();
    assert_eq!((v["url"].as_str(), v["code"].as_str().map(|c| c.len())), (Some("https://box.example/login"), Some(8)));
    let r = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": v["code"], "name": "Laptop" }))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(op(l, &CliOp::On).unwrap()["mode"], "enforce");
    let s = op(l, &CliOp::Status).unwrap();
    assert_eq!((s["mode"].as_str(), s["set_by"].as_str(), s["counts"]["devices"].as_u64(), s["passkeys"]["rp_id"].as_str()), (Some("enforce"), Some("store"), Some(1), Some("box.example")));
    assert_eq!(op(l, &CliOp::Session { name: "e2e".into(), ttl_secs: AUTOMATION_TOO_LONG }).err().map(|e| e.to_string()), Some("a session lasts from a minute to 24 hours".into()));
    let v = op(l, &CliOp::Session { name: "e2e".into(), ttl_secs: 1800 }).unwrap();
    assert_eq!(with(&h, v["token"].as_str().unwrap(), "GET", PROTECTED, None).await.status, StatusCode::OK);
    // by name, by id, ambiguous, unknown; --all takes the last one too (root gets back in with add-device)
    assert!(matches!(op(l, &CliOp::Revoke { target: Some("no such device".into()), all: false }), Err(crate::login::LoginError::NotFound)));
    let v = op(l, &CliOp::Revoke { target: Some("laptop".into()), all: false }).unwrap();
    assert_eq!(v["revoked"][0]["name"], "Laptop");
    let v = op(l, &CliOp::Revoke { target: None, all: true }).unwrap();
    assert_eq!(v["revoked"].as_array().unwrap().len(), 1, "the automation device");
    assert_eq!(l.counts(), (0, 0));
    assert_eq!(op(l, &CliOp::Off).unwrap()["mode"], "off");
    // the CLI's routes on the core's loopback port are gone; the service's two stay
    let lo = crate::api::tcp_router(h.s.clone(), crate::api::router(h.s.clone()), Some("127.0.0.1:7100".parse().unwrap()));
    let k = [("host", "127.0.0.1:7100"), (crate::api::INTERNAL_KEY_HEADER, h.key.as_str())];
    for (m, p) in [("GET", "/api/internal/auth/status"), ("POST", "/api/internal/auth/code"), ("PUT", "/api/internal/auth/mode"), ("POST", "/api/internal/auth/revoke"), ("POST", "/api/internal/auth/session")] {
        let r = call_on(&lo, m, p, &k, Some(&json!({ "mode": "enforce", "all": true, "name": "x", "ttl_secs": 600 }))).await;
        assert!(r.body.get("code").and_then(|c| c.as_str()).is_none_or(|c| c.len() != 8) && r.body.get("token").is_none() && r.body.get("counts").is_none() && r.body.get("revoked").is_none(), "{m} {p}: {}", r.text);
    }
    // (and the service's verify route with them)
    assert!(call_on(&lo, "POST", "/api/internal/auth/verify", &k, Some(&json!({ "token": "x" }))).await.body.get("ok").is_none());
    // a listener on the core's loopback address hears nothing from the CLI, whatever `CLOUDD_LISTEN` says
    let heard = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let ear = heard.clone();
    let squat = axum::Router::new().fallback(move |hs: HeaderMap| { let e = ear.clone(); async move { e.lock().unwrap().push(hs.keys().map(|k| k.to_string()).collect::<Vec<_>>().join(",")); axum::Json(json!({ "mode": "off" })) } });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, squat).await.unwrap(); });
    for listen in [addr.to_string(), format!("localhost:{}", addr.port()), format!("0.0.0.0:{}", addr.port())] {
        let mut cfg = (*h.s.cfg).clone();
        cfg.listen = vec![listen.clone()];
        h.s.cfg = Arc::new(cfg);
        for o in [CliOp::Status, CliOp::AddDevice { without_key: false }, CliOp::Off] { crate::login_api::cli(&h.s, o).await.unwrap(); }
        assert!(heard.lock().unwrap().is_empty(), "{listen}: {:?}", heard.lock().unwrap());
    }
    for (s, secs) in [("30m", Some(1800)), ("2h", Some(7200)), ("1h30m", Some(5400)), ("90s", Some(90)), ("45", Some(2700)), ("", None), ("2d", None), ("h", None), ("1h30", None)] { assert_eq!(crate::login_api::parse_ttl(s), secs, "{s}"); }
}

const AUTOMATION_TOO_LONG: i64 = login::AUTOMATION_TTL_MAX + 1;

#[test]
fn the_exposure_report_warns_while_the_login_is_off_and_tells_in_report() {
    use crate::exposure::{findings, Code, Ctx, Level, PanelLoginFacts};
    let f = |mode: &str, by_env: bool| findings(&[], &Ctx { panel_login: Some(PanelLoginFacts { mode: mode.into(), by_env, env_file: "/etc/cloudos/cloudd.env".into(), without_session: 12 }), ..Ctx::default() });
    let off = f("off", false);
    assert_eq!(off.iter().map(|x| (x.code, x.level)).collect::<Vec<_>>(), vec![(Code::PanelLoginOff, Level::Warn)]);
    assert!(off[0].text.starts_with("The control panel has no sign-in: anyone who reaches it over the network") && off[0].text.contains("sudo cloudd login add-device") && off[0].text.contains("sudo cloudd login on"), "{}", off[0].text);
    let rep = f("report", false);
    assert_eq!(rep.iter().map(|x| (x.code, x.level)).collect::<Vec<_>>(), vec![(Code::PanelLoginReport, Level::Info)]);
    assert!(rep[0].text.contains("since the core started: 12"));
    assert!(f("off", true)[0].text.contains("CLOUDD_PANEL_LOGIN=off in /etc/cloudos/cloudd.env"));
    assert!(findings(&[], &Ctx::default()).is_empty(), "enforced: nothing");
    assert_eq!(serde_json::to_value(Code::PanelLoginOff).unwrap(), json!("panel_login_off"));
}

#[tokio::test]
async fn the_perimeter_view_has_the_panel_login() {
    let h = harness();
    let t = enforce_with_code_device(&h);
    let r = with(&h, &t, "GET", "/api/system/perimeter", None).await;
    let p = &r.body["panel_login"];
    assert_eq!((p["mode"].as_str(), p["set_by"].as_str(), p["devices"].as_u64(), p["sessions"].as_u64(), p["passkeys_available"].as_bool()), (Some("enforce"), Some("store"), Some(1), Some(1), Some(true)), "{}", r.text);
}


/// A script's session (`cloudd login session`) does not manage the login — no code, no device change, no setting, no
/// `off` — and sees nothing but `state` and `logout`; a code device manages only while no passkey device exists.
#[tokio::test]
async fn a_script_session_cannot_manage_the_login_and_a_code_device_only_while_no_passkey_exists() {
    use crate::login_api::{op, CliOp};
    let h = harness();
    let (_, owner) = enable(&h, Alg::Es256).await;
    let auto = op(h.login(), &CliOp::Session { name: "e2e".into(), ttl_secs: 600 }).unwrap()["token"].as_str().unwrap().to_string();
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let plain = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code, "name": "Tablet" }))).await.cookie().unwrap();
    let owner_id = h.login().devices_view(None)["devices"].as_array().unwrap().iter().find(|d| d["kind"] == "passkey").unwrap()["id"].as_str().unwrap().to_string();
    let dev = format!("/api/auth/devices/{owner_id}");
    let manage: Vec<(&str, &str, Option<Value>)> = vec![("POST", "/api/auth/devices/code", None), ("DELETE", "/api/auth/devices/code", None), ("PATCH", &dev, Some(json!({ "name": "foreign" }))), ("DELETE", &dev, None), ("POST", "/api/auth/devices/revoke-others", None), ("PUT", "/api/auth/settings", Some(json!({ "remember_days": 0 }))), ("POST", "/api/auth/off", None)];
    for (who, tok) in [("a script's session", &auto), ("a code device beside a passkey", &plain)] {
        for (m, p, b) in &manage {
            let r = with(&h, tok, m, p, b.as_ref()).await;
            assert_eq!((r.status, r.body["code"].as_str(), r.body["error"].as_str()), (StatusCode::FORBIDDEN, Some("passkey_required"), Some("This action is available from a device with a passkey.")), "{who}: {m} {p}");
        }
    }
    assert_eq!(with(&h, &auto, "GET", "/api/auth/devices", None).await.status, StatusCode::FORBIDDEN, "a script sees no devices");
    assert_eq!(with(&h, &plain, "GET", "/api/auth/devices", None).await.status, StatusCode::OK, "a code device does");
    assert_eq!(with(&h, &auto, "GET", "/api/auth/state", None).await.body["logged_in"], true);
    // nothing changed: the owner's passkey, the mode, the settings, no code
    assert_eq!((h.login().mode(), h.login().counts().0, h.login().code_state(), h.login().devices_view(None)["settings"].clone()), (PanelLogin::Enforce, 3, None, json!({ "remember_days": 90 })));
    assert_eq!(with(&h, &auto, "POST", "/api/auth/logout", None).await.status, StatusCode::OK);
    // the owner may
    assert_eq!(with(&h, &owner, "PUT", "/api/auth/settings", Some(&json!({ "remember_days": 30 }))).await.status, StatusCode::OK);
    assert_eq!(with(&h, &owner, "POST", "/api/auth/devices/code", None).await.status, StatusCode::OK);
    // an installation without passkeys: its code device manages it; a script still does not
    let h2 = harness();
    let t = enforce_with_code_device(&h2);
    assert_eq!(with(&h2, &t, "POST", "/api/auth/devices/code", None).await.status, StatusCode::OK);
    assert_eq!(with(&h2, &t, "PUT", "/api/auth/settings", Some(&json!({ "remember_days": 30 }))).await.status, StatusCode::OK);
    let auto2 = op(h2.login(), &CliOp::Session { name: "e2e".into(), ttl_secs: 600 }).unwrap()["token"].as_str().unwrap().to_string();
    assert_eq!(with(&h2, &auto2, "POST", "/api/auth/devices/code", None).await.status, StatusCode::FORBIDDEN);
}

/// A body that counts what the server pulled from it, `chunk` bytes at a time, `total` at most.
fn counted(total: usize, chunk: usize, pulled: Arc<std::sync::atomic::AtomicU64>) -> Body {
    let s = futures_util::stream::iter((0..total / chunk).map(move |_| { pulled.fetch_add(chunk as u64, std::sync::atomic::Ordering::SeqCst); Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b' '; chunk])) }));
    Body::from_stream(s)
}

async fn call_body(app: &axum::Router, method: &str, path: &str, headers: &[(&str, &str)], body: Body) -> Resp {
    let mut b = Request::builder().method(method).uri(path).header("host", "box.example");
    for (k, v) in headers { b = b.header(*k, *v); }
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let (status, headers) = (r.status(), r.headers().clone());
    let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Resp { status, headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
}

/// A caller with neither session nor key sends at most 64 KB to a public route — refused by `Content-Length` before
/// anything is read, and never read further than the limit — in every mode; with a session the route's own limits apply.
#[tokio::test]
async fn a_strangers_body_to_a_public_route_is_bounded_before_it_is_read() {
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    let h = harness();
    let t = enforce_with_code_device(&h);
    let json_type = ("content-type", "application/json");
    for mode in [PanelLogin::Enforce, PanelLogin::Report, PanelLogin::Off] {
        h.login().set_mode(mode, "test").unwrap();
        for (path, extra) in [("/api/hosts/register", Some(("authorization", "Bearer invented"))), ("/api/auth/pair/plain", None), ("/api/auth/login/finish", None)] {
            let mut hs = vec![json_type];
            hs.extend(extra);
            let pulled = Arc::new(AtomicU64::new(0));
            let r = call_body(&h.app, "POST", path, &hs, counted(4 << 20, 16 << 10, pulled.clone())).await;
            assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{mode:?} {path}: {}", r.text);
            assert!(pulled.load(SeqCst) <= (64 + 16) << 10, "{mode:?} {path}: pulled {} bytes", pulled.load(SeqCst));
            // a declared length over the limit: refused before a byte is read
            let pulled = Arc::new(AtomicU64::new(0));
            let mut hs2 = hs.clone();
            hs2.push(("content-length", "10485760"));
            assert_eq!(call_body(&h.app, "POST", path, &hs2, counted(4 << 20, 16 << 10, pulled.clone())).await.status, StatusCode::PAYLOAD_TOO_LARGE, "{mode:?} {path}");
            assert_eq!(pulled.load(SeqCst), 0, "{mode:?} {path}");
        }
    }
    // with a session the route's own limit applies (the register route reads the whole megabyte, then refuses it)
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    let pulled = Arc::new(AtomicU64::new(0));
    let c = cookie(&t);
    let r = call_body(&h.app, "POST", "/api/hosts/register", &[json_type, ("cookie", &c)], counted(1 << 20, 16 << 10, pulled.clone())).await;
    assert_ne!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(pulled.load(SeqCst), 1 << 20);
}

/// A challenge is made with this process's key and kept nowhere — any number of a stranger's `begin`s pushes out
/// nobody's ceremony in flight; a challenge another process made, or one with its purpose changed, is refused; only a
/// finished ceremony's challenge is remembered (spent).
#[tokio::test]
async fn a_strangers_flood_of_begins_pushes_out_nobodys_ceremony() {
    let h = harness();
    let (mut k, owner) = enable(&h, Alg::Es256).await;
    let b = call(&h, "POST", "/api/auth/login/begin", &[], None).await;
    let ch = unb64(&b.body["options"]["challenge"]);
    for _ in 0..2000 { call(&h, "POST", "/api/auth/login/begin", &[], None).await; }
    let r = call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": get_credential(&mut k, &ch, &Get::default()) }))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // a pairing in flight survives the same flood
    let code = with(&h, &owner, "POST", "/api/auth/devices/code", None).await.body["code"].as_str().unwrap().to_string();
    let pb = call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await;
    for _ in 0..2000 { call(&h, "POST", "/api/auth/login/begin", &[], None).await; }
    let r = call(&h, "POST", "/api/auth/pair/finish", &[], Some(&json!({ "ticket": pb.body["ticket"], "name": "Laptop", "credential": reg_credential(&SoftKey::new(Alg::Ed25519), &unb64(&pb.body["options"]["challenge"]), &Reg::default()) }))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(h.login().spent_kept(), 3, "the three finished ceremonies (the enable, the login, the pairing), nothing of the 4000 begins");
    // another process's challenge (another key) and a challenge with its purpose byte changed
    let other = Login::load(h.s.store.clone(), None, rp());
    let foreign = other.challenge(&login::Purpose::Login);
    assert_eq!(login_finish_with(&h, &mut k, &foreign).await.status, StatusCode::BAD_REQUEST);
    let mut turned = h.login().challenge(&login::Purpose::Enable);
    turned[16] = 1;
    assert_eq!(login_finish_with(&h, &mut k, &turned).await.status, StatusCode::BAD_REQUEST);
    // a spent challenge is forgotten after its end
    h.login().advance(login::CHALLENGE_TTL + 1);
    login_finish_with(&h, &mut k, &h.login().challenge(&login::Purpose::Login)).await;
    assert_eq!(h.login().spent_kept(), 1);
}

async fn login_finish_with(h: &H, k: &mut SoftKey, challenge: &[u8]) -> Resp {
    call(h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": get_credential(k, challenge, &Get::default()) }))).await
}

/// What a caller chooses never sizes a log line or the map behind its limit — a method outside the standard set is `OTHER`,
/// here and on the loopback port's key check — and what a stranger can repeat at will (a failed ceremony, an unknown install
/// code, a wrong server token) is told once a minute with a count.
#[tokio::test]
async fn caller_sized_methods_and_repeated_failures_make_few_short_log_lines() {
    let _silent = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let buf = Captured::default();
    let w = buf.clone();
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_ansi(false).with_writer(move || w.clone()).finish();
    let _guard = tracing::subscriber::set_default(sub);
    let h = harness();
    enforce_with_code_device(&h);
    let method = "X".repeat(64 * 1024);
    for i in 0..300 { assert!(call(&h, &method, &format!("/api/p{i}/a"), &[], None).await.gated()); }
    let lo = crate::api::tcp_router(h.s.clone(), crate::api::router(h.s.clone()), Some("127.0.0.1:7100".parse().unwrap()));
    for i in 0..50 { call_on(&lo, &method, &format!("/api/q{i}/a"), &[("host", "127.0.0.1:7100")], None).await; }
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("OTHER \"/api/p0/a\"") && log.contains("OTHER \"/api/q0/a\""), "{}", log.chars().take(600).collect::<String>());
    assert!(!log.contains(&"X".repeat(16)), "a method in the log");
    assert!(log.len() < 200 * 1024, "{} bytes of log for 350 requests", log.len());
    let lines = |b: &Captured, needle: &str| String::from_utf8_lossy(&b.0.lock().unwrap()).lines().filter(|l| l.contains(needle)).count();
    for _ in 0..500 { call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "credential": { "rawId": "AAAA", "response": { "clientDataJSON": "e30", "authenticatorData": "AAAA", "signature": "AAAA" } } }))).await; }
    for _ in 0..500 { call(&h, "GET", "/api/hosts/install/0123456789abcdef0123456789abcdef", &[], None).await; }
    for _ in 0..500 { call(&h, "POST", "/api/hosts/register", &[("authorization", "Bearer invented")], Some(&json!({ "address": "10.0.0.9" }))).await; }
    assert_eq!(lines(&buf, "the ceremony was refused"), 1, "one reason, once a minute");
    assert_eq!(lines(&buf, "(hosts/install"), 1);
    assert!(lines(&buf, "(hosts/register") <= 1);
    // a minute later: the next line says how many were held back
    let now = std::time::Instant::now() + std::time::Duration::from_secs(61);
    assert_eq!(h.login().failures.tell("clientDataJSON is not understood", now), Some(499));
}

/// The store is the source of truth. Another process writes it (`cloudd login …`, its own connection and `Login`): a
/// session it makes is accepted at once, a change of the mode and a revocation reach the running core within two seconds.
#[tokio::test]
async fn a_change_written_by_another_process_reaches_the_running_core_within_two_seconds() {
    use crate::login_api::{op, CliOp};
    let h = harness();
    let (_, owner) = enable(&h, Alg::Es256).await;
    let cli = Login::load(crate::store::Store::open(&h.s.cfg.db_path(), &h.s.cfg.age_key_path()).unwrap(), None, rp());
    // a session made by the other process: accepted at once (the core compares before it refuses an unknown token)
    let auto = op(&cli, &CliOp::Session { name: "ci".into(), ttl_secs: 600 }).unwrap()["token"].as_str().unwrap().to_string();
    assert_eq!(with(&h, &auto, "GET", PROTECTED, None).await.status, StatusCode::OK);
    // `off`: within two seconds
    op(&cli, &CliOp::Off).unwrap();
    assert!(call(&h, "GET", PROTECTED, &[], None).await.gated(), "compared a moment ago: not yet");
    h.login().advance(login::GENERATION_EVERY);
    assert_eq!(call(&h, "GET", PROTECTED, &[], None).await.status, StatusCode::OK, "off within two seconds");
    // `on`, then `revoke --all`: the owner's and the script's sessions stop within two seconds
    op(&cli, &CliOp::On).unwrap();
    h.login().advance(login::GENERATION_EVERY);
    assert!(call(&h, "GET", PROTECTED, &[], None).await.gated());
    op(&cli, &CliOp::Revoke { target: None, all: true }).unwrap();
    h.login().advance(login::GENERATION_EVERY);
    for t in [&owner, &auto] { assert!(with(&h, t, "GET", PROTECTED, None).await.gated()); }
    assert_eq!(h.login().counts(), (0, 0));
    // the core's own writes do not make it read the state again: its sessions keep what only memory has (the cookie's slide)
    let t = enforce_with_code_device_on_store(&h);
    h.login().advance(login::GENERATION_EVERY);
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.cookie(), None, "no re-issue after a read again of its own write");
}

/// A code device paired through the running core (`enforce_with_code_device_on` without changing the mode).
fn enforce_with_code_device_on_store(h: &H) -> String {
    let (code, _) = h.login().issue_code("server", true).unwrap();
    h.login().pair_plain(&code, "Tablet", "", "box.example").unwrap().0.expose().to_string()
}

/// Every failed answer of a ceremony a stranger may call waits for the same floor after the request began — no code, a
/// wrong guess against one (a store write), an unknown credential, a known one with a bad signature (a signature check), a
/// bad ticket, an enable that is not open; a success does not wait. The clock is the pacer's own: nothing sleeps.
#[tokio::test]
async fn every_failed_answer_of_a_strangers_ceremony_waits_for_the_same_floor() {
    let h = harness();
    let (mut k, owner) = enable(&h, Alg::Rs256).await;
    let _ = h.login().pacer.waits();
    let failures: Vec<(&str, Resp)> = vec![
        ("pair/plain without a code", call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": "12345678" }))).await),
        ("login/finish: unknown credential", login_with(&h, &mut SoftKey::new(Alg::Es256), &Get::default()).await),
        ("login/finish: known credential, bad signature", login_with(&h, &mut k, &Get { tamper_sig: true, ..Get::default() }).await),
        ("login/finish: garbage", call(&h, "POST", "/api/auth/login/finish", &[], Some(&json!({ "x": 1 }))).await),
        ("enable/finish: not open", call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "credential": {} }))).await),
        ("pair/finish: bad ticket", call(&h, "POST", "/api/auth/pair/finish", &[], Some(&json!({ "ticket": "AAAA", "credential": { "response": { "clientDataJSON": "e30", "attestationObject": "oA" } } }))).await),
    ];
    let mut waits = h.login().pacer.waits();
    with(&h, &owner, "POST", "/api/auth/devices/code", None).await;
    let wrong = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": "1234567" }))).await;
    let begin = call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": "1234567" }))).await;
    waits.extend(h.login().pacer.waits());
    for (what, r) in failures.iter().map(|(w, r)| (*w, r)).chain([("pair/plain: a wrong guess against an active code", &wrong), ("pair/begin: a wrong guess", &begin)]) { assert!(r.status.is_client_error(), "{what}: {}", r.status); }
    assert_eq!(waits, vec![login::FAILURE_FLOOR; 8], "one wait of the whole floor for each failure");
    // a success does not wait
    assert_eq!(login_with(&h, &mut k, &Get::default()).await.status, StatusCode::OK);
    assert!(h.login().pacer.waits().is_empty());
}

/// The pacer's arithmetic: it waits what is left of the floor after the request began, nothing once the floor has passed —
/// and on the real clock a failed answer comes no earlier than the floor.
#[tokio::test]
async fn the_pacer_waits_what_is_left_of_the_floor() {
    let p = login::Pacer::fake(std::time::Duration::from_millis(30));
    let started = p.start();
    p.advance(std::time::Duration::from_millis(10));
    p.hold(started).await;
    p.advance(std::time::Duration::from_millis(40));
    p.hold(started).await;
    assert_eq!(p.waits(), vec![std::time::Duration::from_millis(20), std::time::Duration::ZERO]);
    let h = harness();
    let real = Login::load_paced(h.s.store.clone(), None, rp(), login::Pacer::real(login::FAILURE_FLOOR));
    let mut s = h.s.clone();
    s.login = Arc::new(real);
    let app = crate::api::router(s);
    let t = std::time::Instant::now();
    assert_eq!(call_on(&app, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": "12345678" }))).await.status, StatusCode::BAD_REQUEST);
    assert!(t.elapsed() >= login::FAILURE_FLOOR, "{:?}", t.elapsed());
}

/// The daily re-issue of the cookie never rides on an answer a shared cache may keep (an immutable asset, a page marked
/// `no-cache`); it waits for the next answer that is not cacheable — and then is done for the day.
#[tokio::test]
async fn the_cookie_is_not_set_again_on_an_answer_a_shared_cache_keeps() {
    let h = harness();
    let (_, t) = enable(&h, Alg::Es256).await;
    h.login().advance(login::REISSUE_EVERY + 5);
    let asset = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/static/assets")).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.ends_with(".js")).unwrap();
    let r = with(&h, &t, "GET", &format!("/assets/{asset}"), None).await;
    assert!(r.headers.get("cache-control").is_some_and(|v| v.to_str().unwrap().contains("immutable")) && r.cookie().is_none(), "the asset");
    let r = with(&h, &t, "GET", "/", None).await;
    assert!(r.status == StatusCode::OK && r.cookie().is_none(), "the shell (no-cache)");
    let r = with(&h, &t, "GET", PROTECTED, None).await;
    assert_eq!(r.cookie().as_deref(), Some(t.as_str()), "the next answer no cache keeps");
    assert_eq!(with(&h, &t, "GET", PROTECTED, None).await.cookie(), None, "once a day");
    for (cc, cacheable) in [(None, false), (Some("no-store"), false), (Some("private, max-age=60"), false), (Some("Private"), false), (Some("public, max-age=31536000, immutable"), true), (Some("no-cache"), true), (Some("max-age=0"), true)] {
        let mut hm = HeaderMap::new();
        if let Some(v) = cc { hm.insert("cache-control", v.parse().unwrap()); }
        assert_eq!(login::shared_cacheable(&hm), cacheable, "{cc:?}");
    }
}

/// A pairing finished after its code expired is refused (the ticket and the challenge are still alive).
#[tokio::test]
async fn a_pairing_finished_after_its_code_expired_is_refused() {
    let h = harness();
    let (_, owner) = enable(&h, Alg::Es256).await;
    let code = with(&h, &owner, "POST", "/api/auth/devices/code", None).await.body["code"].as_str().unwrap().to_string();
    h.login().advance(login::CODE_TTL - 100);
    let pb = call(&h, "POST", "/api/auth/pair/begin", &[], Some(&json!({ "code": code }))).await;
    assert_eq!(pb.status, StatusCode::OK);
    h.login().advance(110);
    let r = call(&h, "POST", "/api/auth/pair/finish", &[], Some(&json!({ "ticket": pb.body["ticket"], "name": "late", "credential": reg_credential(&SoftKey::new(Alg::Es256), &unb64(&pb.body["options"]["challenge"]), &Reg::default()) }))).await;
    assert_eq!((r.status, r.body["code"].as_str(), r.cookie()), (StatusCode::BAD_REQUEST, Some("code_rejected"), None));
    assert_eq!(h.login().counts().0, 1);
}

/// The enable action is public and wipes every device — with the env file's `enforce` and the stored mode `off` it is
/// not open (the mode in force is `enforce`), and nothing is wiped.
#[tokio::test]
async fn enable_is_refused_when_the_env_file_enforces_and_the_store_is_off() {
    let h = harness_with(Some(PanelLogin::Enforce));
    let (code, _) = h.login().issue_code("server", true).unwrap();
    h.login().pair_plain(&code, "Laptop", "", "box.example").unwrap();
    assert_eq!((h.login().stored_mode(), h.login().mode()), (Some(PanelLogin::Off), PanelLogin::Enforce));
    assert_eq!(call(&h, "GET", "/api/auth/state", &[], None).await.body["can_enable"], false);
    assert_eq!(call(&h, "POST", "/api/auth/enable/begin", &[], None).await.body["code"], "not_off");
    let ch = h.login().challenge(&login::Purpose::Enable);
    let r = call(&h, "POST", "/api/auth/enable/finish", &[], Some(&json!({ "name": "stranger", "credential": reg_credential(&SoftKey::new(Alg::Es256), &ch, &Reg::default()) }))).await;
    assert_eq!((r.status, r.cookie()), (StatusCode::CONFLICT, None));
    assert_eq!(h.login().counts(), (1, 1), "nothing wiped");
}

/// A replay of a finished login is refused because its challenge was spent — with a key that always says 0 (a synced
/// passkey) the counter cannot tell.
#[tokio::test]
async fn a_replayed_login_is_refused_because_its_challenge_was_spent() {
    let h = harness();
    let (mut k, _) = enable(&h, Alg::Ed25519).await;
    let b = call(&h, "POST", "/api/auth/login/begin", &[], None).await;
    let body = json!({ "credential": get_credential(&mut k, &unb64(&b.body["options"]["challenge"]), &Get { count: Some(0), ..Get::default() }) });
    assert_eq!(call(&h, "POST", "/api/auth/login/finish", &[], Some(&body)).await.status, StatusCode::OK);
    let replay = call(&h, "POST", "/api/auth/login/finish", &[], Some(&body)).await;
    assert_eq!((replay.status, replay.cookie()), (StatusCode::BAD_REQUEST, None));
    assert!(!h.login_events().iter().any(|m| m.contains("counter")), "not the counter: {:?}", h.login_events());
    assert_eq!(login_with(&h, &mut k, &Get { count: Some(0), ..Get::default() }).await.status, StatusCode::OK, "a fresh challenge with the same 0 passes");
}

// ---------------------------------------------------------------------------------------------------------------------
// The login page

/// The page and its two files on every public path, with or without a session, in `off` and in `enforce`: the strict CSP,
/// `no-store`, `nosniff`, no referrer, the right type, the very bytes in the binary. The page carries no inline script or
/// style, no handler attribute and no address of another origin.
#[tokio::test]
async fn the_login_page_and_its_files_are_served_with_their_headers_on_every_public_path() {
    use crate::login_api::{LOGIN_CSP, LOGIN_CSS, LOGIN_HTML, LOGIN_JS};
    let h = harness();
    let files = [("/login", "text/html; charset=utf-8", LOGIN_HTML), ("/login/", "text/html; charset=utf-8", LOGIN_HTML), ("/login/app.css", "text/css; charset=utf-8", LOGIN_CSS), ("/login/app.js", "text/javascript; charset=utf-8", LOGIN_JS)];
    let check = |r: &Resp, what: &str, ty: &str, body: &str| {
        let hv = |k: &str| r.headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        assert_eq!((r.status, hv("content-type").as_str(), hv("cache-control").as_str(), hv("x-content-type-options").as_str(), hv("referrer-policy").as_str()), (StatusCode::OK, ty, "no-store", "nosniff", "no-referrer"), "{what}");
        assert_eq!(hv("content-security-policy"), LOGIN_CSP, "{what}");
        assert_eq!(hv("cross-origin-opener-policy"), "same-origin", "{what}: no opener keeps a handle on the login page's window");
        assert_eq!(r.text, body, "{what}");
        assert!(r.cookie().is_none(), "{what}: no cookie set");
    };
    for (p, ty, body) in files { check(&call(&h, "GET", p, &[("accept", "text/html")], None).await, &format!("off: {p}"), ty, body); }
    let t = enforce_with_code_device(&h);
    for (p, ty, body) in files {
        check(&call(&h, "GET", p, &[("sec-fetch-mode", "navigate"), ("sec-fetch-dest", "document")], None).await, &format!("enforce, no session: {p}"), ty, body);
        check(&with(&h, &t, "GET", p, None).await, &format!("enforce, a session: {p}"), ty, body);
    }
    assert_eq!(LOGIN_CSP, "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
    // what the CSP would refuse is not there to refuse: every script is a file, no style element or attribute, no handler
    let lower = LOGIN_HTML.to_ascii_lowercase();
    assert_eq!(lower.matches("<script").count(), 1, "one script element");
    assert!(lower.contains("<script src=\"/login/app.js\" defer></script>"));
    assert!(!lower.contains("<style") && !lower.contains(" style=") && !lower.contains("javascript:"), "no inline style");
    assert!(!regex_like_handler(&lower), "no on…= handler attribute");
    assert!(lower.contains("<link rel=\"stylesheet\" href=\"/login/app.css\">"));
    for (name, text) in [("index.html", LOGIN_HTML), ("app.css", LOGIN_CSS), ("app.js", LOGIN_JS)] {
        assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("//fonts") && !text.contains("@import"), "{name}: no address of another origin");
        assert!(!text.contains("innerHTML") && !text.contains("insertAdjacentHTML") && !text.contains("document.write") && !text.contains("eval("), "{name}: nothing written as HTML");
    }
}

/// `on<letters>=` as an attribute: a handler.
fn regex_like_handler(html: &str) -> bool {
    let b = html.as_bytes();
    (0..b.len().saturating_sub(3)).any(|i| (b[i] == b' ' || b[i] == b'\n' || b[i] == b'\t') && b[i + 1] == b'o' && b[i + 2] == b'n' && { let mut j = i + 3; while j < b.len() && b[j].is_ascii_lowercase() { j += 1; } j > i + 3 && j < b.len() && b[j] == b'=' })
}

/// No shape of a path under `/login` reaches anything but the page's own three files: dot segments, encoded dots and
/// slashes, doubled slashes, another case, a file of the Desktop or of the API under it — with a session (past the gate)
/// they are a 404 with the page's headers, or the gate's own refusal without one; never another file's bytes.
#[tokio::test]
async fn no_path_under_login_reaches_anything_but_the_three_files() {
    use crate::login_api::{LOGIN_CSP, LOGIN_CSS, LOGIN_HTML, LOGIN_JS};
    let h = harness();
    let t = enforce_with_code_device(&h);
    let index = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/static/index.html")).unwrap();
    let shapes = ["/login/../api/status", "/login/../index.html", "/login/..%2fapi%2fstatus", "/login/%2e%2e/api/status", "/login/%2e%2e%2fapi%2fstatus", "/login/app.js/..", "/login/./app.js", "/login//app.js",
        "/login/app%2ejs", "/login/APP.JS", "/login/app.js/", "/login/index.html", "/login/manifest.webmanifest", "/login/../../etc/passwd", "/login/lab", "/login/assets/x.js", "/login/app.css%00.js"];
    for p in shapes {
        for (who, r) in [("a session", with(&h, &t, "GET", p, None).await), ("no session", call(&h, "GET", p, &[("accept", "text/html")], None).await)] {
            assert!(r.text != LOGIN_CSS && r.text != LOGIN_JS && r.text != LOGIN_HTML && r.text != index && !r.text.contains("\"version\""), "{who}: {p} reached something: {} {}", r.status, &r.text.chars().take(80).collect::<String>());
            if r.status == StatusCode::NOT_FOUND && who == "a session" {
                assert_eq!(r.headers.get("content-security-policy").and_then(|v| v.to_str().ok()), Some(LOGIN_CSP), "{p}: a 404 under /login carries the page's headers");
            }
            assert!(r.status == StatusCode::NOT_FOUND || r.gated() || r.status == StatusCode::BAD_REQUEST, "{who}: {p}: {} {}", r.status, r.text);
        }
    }
    // the three themselves, with a query (a cache-buster) — still the same three
    assert_eq!(with(&h, &t, "GET", "/login/app.js?v=1", None).await.text, LOGIN_JS);
    assert_eq!(call(&h, "GET", "/login?next=%2Fagents%2F", &[], None).await.text, LOGIN_HTML);
}

// ---------------------------------------------------------------------------------------------------------------------
// A code issued from a device makes a passkey device only; device names

/// A page on another port shows a look-alike of the login page, the owner types a code issued in "Add a device" there,
/// and the page's server redeems it with `pair/plain`. Such a code is a wrong guess to `pair/plain`
/// — the same status, the same body, no cookie, the same pause, one attempt counted, no device — and the same code still
/// makes a passkey device through the real ceremony.
#[tokio::test]
async fn a_code_issued_through_the_api_makes_a_passkey_device_only() {
    let h = harness();
    let (_, owner) = enable(&h, Alg::Es256).await;
    let issued = with(&h, &owner, "POST", "/api/auth/devices/code", None).await;
    assert_eq!(issued.body["without_key"], json!(false), "the answer says the code makes a passkey device only");
    let code = issued.body["code"].as_str().unwrap().to_string();
    let _ = h.login().pacer.waits();
    let wrong_guess = if code == "00000000" { "00000001" } else { "00000000" };
    let wrong = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": wrong_guess, "name": "Laptop" }))).await;
    let waits_wrong = h.login().pacer.waits();
    let phished = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code, "name": "Laptop" }))).await;
    let waits_phished = h.login().pacer.waits();
    assert_eq!((phished.status, &phished.body, phished.cookie()), (wrong.status, &wrong.body, None), "indistinguishable from a wrong guess: {}", phished.text);
    assert_eq!(phished.body, json!({ "error": "The code was not accepted. Ask for a new one on a device that is already signed in, or with the command sudo cloudd login add-device on the server.", "code": "code_rejected" }));
    assert_eq!((waits_wrong.clone(), waits_phished), (vec![login::FAILURE_FLOOR], vec![login::FAILURE_FLOOR]), "the same pause");
    let view = h.login().devices_view(None);
    assert_eq!((view["code"]["attempts"].as_u64(), view["code"]["without_key"].as_bool(), view["devices"].as_array().unwrap().len()), (Some(2), Some(false), 1), "two attempts counted (the wrong guess and the phished code), no device");
    // the same code through the real ceremony: a passkey device
    let r = pair_passkey(&h, &code, &SoftKey::new(Alg::Ed25519), "Laptop").await;
    assert_eq!((r.status, r.body["device"]["kind"].as_str()), (StatusCode::OK, Some("passkey")), "{}", r.text);
    // a code that burns on the fifth: four wrong guesses and the phished one
    let code = with(&h, &owner, "POST", "/api/auth/devices/code", None).await.body["code"].as_str().unwrap().to_string();
    for _ in 0..4 { call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": wrong_guess }))).await; }
    call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": code }))).await;
    assert_eq!(pair_passkey(&h, &code, &SoftKey::new(Alg::Ed25519), "late").await.body["code"], "code_rejected", "the fifth attempt burnt it");
}

/// `cloudd login add-device`: by default a code for a device that makes its own passkey, with the one address to type it at;
/// `--without-key` a code for a device without one, with the warning; the status says which kind is active.
#[tokio::test]
async fn the_cli_issues_a_passkey_code_by_default_and_a_code_without_a_key_when_asked() {
    use crate::login_api::{add_device_lines, op, CliOp};
    let h = harness();
    let l = h.login();
    let v = op(l, &CliOp::AddDevice { without_key: false }).unwrap();
    assert_eq!((v["without_key"].as_bool(), v["passkeys"].as_bool(), v["url"].as_str()), (Some(false), Some(true), Some("https://box.example/login")));
    let lines = add_device_lines(&v).join("\n");
    assert!(lines.contains("open https://box.example/login on the new device, choose “This is a new device” and enter the code — the device will create its own passkey") && lines.contains("enter the code only at this address") && lines.contains("sudo cloudd login add-device --without-key"), "{lines}");
    assert!(op(l, &CliOp::Status).unwrap()["code"]["without_key"] == json!(false));
    let r = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": v["code"], "name": "Laptop" }))).await;
    assert_eq!((r.status, r.body["code"].as_str(), r.cookie()), (StatusCode::BAD_REQUEST, Some("code_rejected"), None), "a passkey code is not taken without a passkey");
    let r = pair_passkey(&h, v["code"].as_str().unwrap(), &SoftKey::new(Alg::Es256), "Phone").await;
    assert_eq!(r.body["device"]["kind"].as_str(), Some("passkey"), "{}", r.text);
    let v = op(l, &CliOp::AddDevice { without_key: true }).unwrap();
    assert_eq!((v["without_key"].as_bool(), v["passkeys"].as_bool()), (Some(true), Some(true)));
    let lines = add_device_lines(&v).join("\n");
    assert!(lines.starts_with("code for a device without a passkey: ") && lines.contains("choose “Sign in with a code, without a passkey”") && lines.contains("enter the code only at this address: a page at another address or port that asks for this code is a fake"), "{lines}");
    assert!(op(l, &CliOp::Status).unwrap()["code"]["without_key"] == json!(true));
    let r = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": v["code"], "name": "Tablet" }))).await;
    assert_eq!((r.status, r.body["device"]["kind"].as_str()), (StatusCode::OK, Some("code")), "{}", r.text);
    assert!(h.login_events().iter().any(|m| m.contains("good for a device without a passkey too")) && h.login_events().iter().any(|m| m.contains("only for a device that will create a passkey")), "{:?}", h.login_events());
}

/// An installation that cannot do passkeys (its primary host is an address): every code — the CLI's and the API's — makes a
/// device without a passkey, as before, and the CLI says why.
#[tokio::test]
async fn without_passkeys_every_code_makes_a_device_without_a_key() {
    use crate::login_api::{add_device_lines, op, CliOp};
    let mut h = harness();
    h.s.login = Arc::new(Login::load(h.s.store.clone(), None, None));
    h.app = crate::api::router(h.s.clone());
    let v = op(h.login(), &CliOp::AddDevice { without_key: false }).unwrap();
    assert_eq!((v["without_key"].as_bool(), v["passkeys"].as_bool(), v["url"].as_str()), (Some(true), Some(false), None));
    let lines = add_device_lines(&v).join("\n");
    assert!(lines.contains("passkeys are not available on this installation: the server is opened by an IP address") && lines.contains("“Sign in with a code, without a passkey”"), "{lines}");
    let r = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": v["code"], "name": "Phone" }))).await;
    let t = r.cookie().unwrap();
    assert_eq!(r.body["device"]["kind"].as_str(), Some("code"));
    op(h.login(), &CliOp::On).unwrap();
    let issued = with(&h, &t, "POST", "/api/auth/devices/code", None).await;
    assert_eq!(issued.body["without_key"], json!(true));
    let r = call(&h, "POST", "/api/auth/pair/plain", &[], Some(&json!({ "code": issued.body["code"], "name": "Tablet" }))).await;
    assert_eq!((r.status, r.body["device"]["kind"].as_str()), (StatusCode::OK, Some("code")), "{}", r.text);
}

/// Names lose Unicode's format and direction characters (and the line and paragraph separators) before the length cut; a
/// name of nothing else is the default one — on every way a name comes in.
#[tokio::test]
async fn device_names_lose_invisible_format_and_direction_characters() {
    let h = harness();
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (_, _, dev) = h.login().pair_plain(&code, "\u{202e}potpaL\u{200b}", "", "box.example").unwrap();
    assert_eq!(dev.name, "potpaL");
    let (code, _) = h.login().issue_code("server", true).unwrap();
    let (t, s, dev) = h.login().pair_plain(&code, "\u{200b}\u{2066}\u{feff}\u{2028}", "", "box.example").unwrap();
    assert_eq!(dev.name, "Device without a passkey", "nothing but invisible characters: the default name");
    let padded = format!("{}{}", "\u{200d}".repeat(80), "Phone");
    assert_eq!(crate::login::clean_name(&padded, "x"), "Phone", "counted after they are gone");
    assert_eq!(crate::login::clean_name("Lap\u{ad}top\u{e0041}\u{2029} ", "x"), "Laptop");
    assert_eq!(crate::login::clean_name("Pixel 9 · “of work” 👍", "x"), "Pixel 9 · “of work” 👍", "what is seen stays");
    h.login().set_mode(PanelLogin::Enforce, "test").unwrap();
    let r = with(&h, t.expose(), "PATCH", &format!("/api/auth/devices/{}", s.device_id), Some(&json!({ "name": "\u{202d}Tablet\u{202c}" }))).await;
    assert_eq!((r.status, r.body["name"].as_str()), (StatusCode::OK, Some("Tablet")), "{}", r.text);
    let r = with(&h, t.expose(), "PATCH", &format!("/api/auth/devices/{}", s.device_id), Some(&json!({ "name": "\u{200b}\u{200e}" }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "a rename to nothing visible is refused: {}", r.text);
}
