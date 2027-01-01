//! The panel login's API (`login.rs`): `/api/auth/*` for the browser, `/api/internal/auth/*` for the "Agents" service, the
//! `cloudd login` CLI (on the store), the reserved `/login` page and the lab (`cloudd login-lab`).
//!
//! Every answer carries `Cache-Control: no-store`; bodies are limited to 64 KB and parsed here, never by an extractor that
//! would echo a part of the input in its error. Without a session a caller learns nothing about the devices: the
//! ceremonies fail with one generic word whatever the reason (the reason goes to the log, without any id).

use crate::config::PanelLogin;
use crate::login::{self, Caller, Device, DeviceKind, Login, LoginError, Purpose, SessionInfo, Token};
use crate::webauthn::{self, Ceremony, Fail, Rp};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// A ceremony's body: a credential with a certificate chain fits many times over.
pub const BODY_MAX: usize = 64 * 1024;

type L = State<Arc<Login>>;
type Who = Option<Extension<Caller>>;

/// `/api/auth/*` (nested under `/api/auth` by `api::router`).
pub fn routes<S: Clone + Send + Sync + 'static>(login: Arc<Login>) -> Router<S> {
    Router::new()
        .route("/state", get(state))
        .route("/login/begin", post(login_begin))
        .route("/login/finish", post(login_finish))
        .route("/pair/begin", post(pair_begin))
        .route("/pair/finish", post(pair_finish))
        .route("/pair/plain", post(pair_plain))
        .route("/enable/begin", post(enable_begin))
        .route("/enable/finish", post(enable_finish))
        .route("/logout", post(logout))
        .route("/devices", get(devices))
        .route("/devices/revoke-others", post(revoke_others))
        .route("/devices/code", post(code_new).delete(code_cancel))
        .route("/devices/{id}", patch(device_rename).delete(device_disable))
        .route("/settings", put(settings_put))
        .route("/off", post(turn_off))
        .layer(axum::middleware::from_fn(no_store))
        .layer(axum::extract::DefaultBodyLimit::max(BODY_MAX))
        .with_state(login)
}

/// `/api/internal/auth/*` (nested by `api::internal_router`: loopback, the install key, no browser marks) — for the "Agents"
/// service only; `cloudd login` works on the store (`cli`). `host` — the primary host name of the panel (`cfg.edge_host`):
/// the login page lives there, and the gate route names it. `POST /api/internal/auth/gate` (merged by `api::internal_router`
/// on loopback, outside the install key's check): the question carries a MAC under the install key, never the key itself,
/// and the answer carries one back — whatever squats the core's port while it restarts learns neither the key nor a cookie,
/// and is not believed. `host` — the primary host name of the panel (`cfg.edge_host`): the login page lives there.
pub fn gate_route<S: Clone + Send + Sync + 'static>(login: Arc<Login>, host: &str, key: Arc<String>) -> Router<S> {
    let gate = GateRoute { login, login_page: Arc::new(login_page_url(host)), key };
    // the body is read by the route itself (`internal_gate`): a question over `BODY_MAX` gets a signed refusal too
    Router::new()
        .route("/api/internal/auth/gate", post(internal_gate))
        .layer(axum::middleware::from_fn(no_store))
        .with_state(gate)
}

async fn no_store(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let mut r = next.run(req).await;
    r.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    r
}

// ---- answers ----

fn answer(status: StatusCode, v: Value) -> Response { (status, Json(v)).into_response() }
fn bad(text: impl Into<crate::i18n::Said>) -> Response { let mut v = crate::i18n::body(&text.into()); v["code"] = json!("bad_request"); answer(StatusCode::BAD_REQUEST, v) }
fn login_required() -> Response { answer(StatusCode::UNAUTHORIZED, json!({ "error": "login_required", "login": "/login" })) }

const LOGIN_FAILED: crate::i18n::Text = text!("The sign-in failed: the passkey was not accepted or the request has expired. Try again.");
const CODE_REJECTED: crate::i18n::Text = text!("The code was not accepted. Ask for a new one on a device that is already signed in, or with the command sudo cloudd login add-device on the server.");

/// The answer to a refused change. The reason of a failed ceremony goes to the log only — without an id or a code, and at
/// most once a minute for each reason (a stranger can fail as often as it likes), with how many were held back.
fn refused(l: &Login, e: LoginError) -> Response {
    match e {
        LoginError::Code => answer(StatusCode::BAD_REQUEST, json!({ "error": CODE_REJECTED.now(), "code": "code_rejected" })),
        LoginError::Login(why) => {
            let reason = why.to_string();
            if let Some(held) = l.failures.tell(&reason, std::time::Instant::now()) { tracing::info!("panel sign-in: the ceremony was refused: {reason}{}", if held > 0 { format!(" (more of these in the last minute: {held})") } else { String::new() }); }
            answer(StatusCode::BAD_REQUEST, json!({ "error": LOGIN_FAILED.now(), "code": "login_failed" }))
        }
        LoginError::Conflict(t) => answer(StatusCode::CONFLICT, json!({ "error": t, "code": "conflict" })),
        LoginError::NotFound => answer(StatusCode::NOT_FOUND, json!({ "error": t!("device not found"), "code": "not_found" })),
        LoginError::Invalid(t) => bad(t),
        LoginError::Store(e) => { tracing::error!("panel sign-in: the storage: {e:#}"); answer(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": t!("the sign-in storage is not available — nothing was changed"), "code": "store" })) }
    }
}

fn ceremony_failed(l: &Login, why: Fail) -> Response { refused(l, LoginError::Login(why)) }

/// A ceremony a stranger may call (`login/finish`, `pair/*`, `enable/finish`): a failed answer is not given earlier than
/// `login::FAILURE_FLOOR` after the request began, whatever failed — a known credential's signature check, a code's write,
/// or nothing at all.
async fn paced(l: &Login, started: std::time::Instant, r: Response) -> Response {
    if !r.status().is_success() { l.pacer.hold(started).await; }
    r
}

const PASSKEY_ONLY: crate::i18n::Text = text!("This action is available from a device with a passkey.");
fn passkey_only() -> Response { answer(StatusCode::FORBIDDEN, json!({ "error": PASSKEY_ONLY.now(), "code": "passkey_required" })) }

/// Who may change the login — issue and cancel codes, rename and remove devices, end other sessions, the settings, `off` :
/// a session of a passkey device; of a code device only while no passkey device exists (an installation that cannot do
/// passkeys must still manage itself); a script's session (`cloudd login session`) never.
fn manager(l: &Login, who: &Who) -> Result<SessionInfo, Response> {
    let s = session(who).ok_or_else(login_required)?;
    match s.kind { DeviceKind::Passkey => Ok(s), DeviceKind::Code if !l.has_passkeys() => Ok(s), _ => Err(passkey_only()) }
}

/// Who may see the devices: a passkey or a code device. A script's session gets `state` and `logout` only.
fn reader(who: &Who) -> Result<SessionInfo, Response> {
    let s = session(who).ok_or_else(login_required)?;
    if s.kind == DeviceKind::Automation { Err(passkey_only()) } else { Ok(s) }
}

/// A body as JSON of `T`; a body that is not — one generic answer, nothing of the input in it.
fn parse<T: serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, Response> { serde_json::from_slice(body).map_err(|_| bad(said!("the request is not understood"))) }

fn caller(who: &Who) -> Caller { who.as_ref().map(|Extension(c)| c.clone()).unwrap_or(Caller::Anonymous) }
fn session(who: &Who) -> Option<SessionInfo> { match caller(who) { Caller::Session(s) => Some(s), _ => None } }
fn internal(who: &Who) -> bool { matches!(caller(who), Caller::Internal) }
fn host(h: &HeaderMap) -> Option<&str> { h.get(header::HOST).and_then(|v| v.to_str().ok()) }
fn agent(h: &HeaderMap) -> String { login::clean_agent(&h.get(header::USER_AGENT).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default()) }

fn device_json(d: &Device) -> Value { json!({ "id": d.id, "name": d.name, "kind": d.kind }) }

/// A new session: the device and the cookie.
fn with_session(token: Token, dev: &Device, extra: Value) -> Response {
    let mut body = json!({ "ok": true, "device": device_json(dev) });
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) { for (k, v) in e { b.insert(k.clone(), v.clone()); } }
    let mut r = answer(StatusCode::OK, body);
    r.headers_mut().append(header::SET_COOKIE, token.set_cookie());
    r
}

/// Passkeys here, for this request — or the answer that says why not.
fn rp_for(l: &Login, h: &HeaderMap, who: &Who) -> Result<Rp, Response> {
    l.passkeys_for(host(h), internal(who)).cloned().map_err(|reason| {
        let text = if reason == "ip_host" { t!("Passkeys are not available: the server is opened by an IP address, and a passkey needs a name. Sign in with a code.") } else { t!("Passkeys work only at the server's main name. Open the panel there, or sign in with a code.") };
        answer(StatusCode::CONFLICT, json!({ "error": text, "code": "passkeys_unavailable", "reason": reason }))
    })
}

// ---- the credential a browser sends (`PublicKeyCredential.toJSON()`) ----

#[derive(Deserialize)]
struct RegCredential {
    #[serde(rename = "rawId", default)]
    raw_id: Option<String>,
    response: RegResponse,
}
#[derive(Deserialize)]
struct RegResponse {
    #[serde(rename = "clientDataJSON")]
    client_data_json: String,
    #[serde(rename = "attestationObject")]
    attestation_object: String,
    #[serde(default)]
    transports: Vec<String>,
}
#[derive(Deserialize)]
struct GetCredential {
    #[serde(rename = "rawId", default)]
    raw_id: Option<String>,
    #[serde(default)]
    id: Option<String>,
    response: GetResponse,
}
#[derive(Deserialize)]
struct GetResponse {
    #[serde(rename = "clientDataJSON")]
    client_data_json: String,
    #[serde(rename = "authenticatorData")]
    authenticator_data: String,
    signature: String,
    #[serde(rename = "userHandle", default)]
    user_handle: Option<String>,
}

fn field(v: &str, name: &'static str, max: usize) -> Result<Vec<u8>, Fail> { webauthn::b64url_decode(v, max).filter(|b| !b.is_empty()).ok_or(Fail::Field(name)) }

/// A registration (enable, pairing) checked: the client data, its challenge (issued by this process for `purpose`, alive,
/// not spent), then the authenticator's part. The credential must be new. The challenge comes back: the change that
/// finishes the ceremony spends it (`Login::enable`, `Login::pair`).
fn registration(l: &Login, rp: &Rp, c: &RegCredential, purpose: &Purpose) -> Result<(webauthn::NewCredential, Vec<u8>), Fail> {
    let cdj = field(&c.response.client_data_json, "clientDataJSON", webauthn::CLIENT_DATA_MAX)?;
    let att = field(&c.response.attestation_object, "attestationObject", webauthn::ATTESTATION_MAX)?;
    let raw_id = match &c.raw_id { Some(r) => Some(field(r, "rawId", webauthn::CRED_ID_MAX)?), None => None };
    let challenge = webauthn::client_data(&cdj, Ceremony::Create, rp)?;
    if !l.challenge_ok(&challenge, purpose) { return Err(Fail::Challenge) }
    let cred = webauthn::registration(rp, &att, raw_id.as_deref())?;
    if l.registered(&cred.id) { return Err(Fail::Registered) }
    Ok((cred, challenge))
}

/// A login assertion checked up to the session: the client data, its challenge (a login's, alive, not spent), the
/// credential found (no signature is checked for one that is not), the authenticator data, the user handle, the signature.
/// The device, its new count and the challenge (`Login::login` spends it).
fn assertion(l: &Login, rp: &Rp, c: &GetCredential) -> Result<(Device, u32, Vec<u8>), Fail> {
    let id = c.raw_id.as_deref().or(c.id.as_deref()).ok_or(Fail::Field("rawId"))?;
    let raw_id = field(id, "rawId", webauthn::CRED_ID_MAX)?;
    let cdj = field(&c.response.client_data_json, "clientDataJSON", webauthn::CLIENT_DATA_MAX)?;
    let ad = field(&c.response.authenticator_data, "authenticatorData", webauthn::AUTH_DATA_MAX)?;
    let sig = field(&c.response.signature, "signature", webauthn::SIGNATURE_MAX)?;
    let user = match c.response.user_handle.as_deref().filter(|u| !u.is_empty()) { Some(u) => Some(field(u, "userHandle", webauthn::USER_HANDLE_MAX)?), None => None };
    let challenge = webauthn::client_data(&cdj, Ceremony::Get, rp)?;
    if !l.challenge_ok(&challenge, &Purpose::Login) { return Err(Fail::Challenge) }
    let dev = l.device_by_credential(&raw_id).ok_or(Fail::UnknownCredential)?;
    let parsed = webauthn::assertion(rp, &ad)?;
    if user.is_some_and(|u| !webauthn::same_bytes(&u, &l.user_id())) { return Err(Fail::UserHandle) }
    if !webauthn::signature_ok(dev.public_key.as_deref().unwrap_or_default(), &ad, &cdj, &sig) { return Err(Fail::Signature) }
    Ok((dev, parsed.sign_count, challenge))
}

// ---- without a session ----

/// `GET /api/auth/state`: the mode, whether this request is logged in, whether passkeys work here, whether the enable
/// action is open — and the caller's own device when logged in. Nothing else.
async fn state(State(l): L, who: Who, h: HeaderMap) -> Response {
    let s = session(&who);
    let passkeys = match l.passkeys_for(host(&h), internal(&who)) { Ok(_) => json!({ "available": true }), Err(reason) => json!({ "available": false, "reason": reason }) };
    let mut v = json!({ "mode": l.mode().as_str(), "logged_in": s.is_some(), "passkeys": passkeys, "can_enable": l.can_enable() && l.passkeys_for(host(&h), internal(&who)).is_ok() });
    if let Some(d) = s.and_then(|s| l.device(&s.device_id)) { v["device"] = device_json(&d); }
    answer(StatusCode::OK, v)
}

async fn login_begin(State(l): L, who: Who, h: HeaderMap) -> Response {
    let rp = match rp_for(&l, &h, &who) { Ok(rp) => rp, Err(r) => return r };
    let challenge = l.challenge(&Purpose::Login);
    answer(StatusCode::OK, json!({ "options": webauthn::request_options(&rp, &challenge) }))
}

#[derive(Deserialize)]
struct LoginBody { credential: GetCredential }

async fn login_finish(State(l): L, who: Who, h: HeaderMap, body: Bytes) -> Response {
    let started = l.pacer.start();
    let r = login_finish_now(&l, &who, &h, &body);
    paced(&l, started, r).await
}
fn login_finish_now(l: &Login, who: &Who, h: &HeaderMap, body: &Bytes) -> Response {
    let rp = match rp_for(l, h, who) { Ok(rp) => rp, Err(r) => return r };
    let b: LoginBody = match parse(body) { Ok(b) => b, Err(r) => return r };
    let (dev, count, challenge) = match assertion(l, &rp, &b.credential) { Ok(x) => x, Err(why) => return ceremony_failed(l, why) };
    match l.login(&dev.id, count, host(h).unwrap_or(""), &challenge) { Ok((token, _, dev)) => with_session(token, &dev, json!({})), Err(e) => refused(l, e) }
}

#[derive(Deserialize)]
struct CodeBody { code: String }

/// `POST /api/auth/pair/begin {code}`: a right code gives the registration options and a ticket bound to the code (the
/// code is spent only when the device is made). The credentials already enrolled are excluded — the caller holds a code
/// the owner issued.
async fn pair_begin(State(l): L, who: Who, h: HeaderMap, body: Bytes) -> Response {
    let started = l.pacer.start();
    let r = pair_begin_now(&l, &who, &h, &body);
    flush_later(&l);
    paced(&l, started, r).await
}

/// What a code guess changed in memory goes to the store after the answer is ready, off its path.
fn flush_later(l: &Arc<Login>) { let l = l.clone(); tokio::task::spawn_blocking(move || l.flush()); }
fn pair_begin_now(l: &Login, who: &Who, h: &HeaderMap, body: &Bytes) -> Response {
    let rp = match rp_for(l, h, who) { Ok(rp) => rp, Err(r) => return r };
    let b: CodeBody = match parse(body) { Ok(b) => b, Err(r) => return r };
    let code_id = match l.code_for_pairing(&b.code) { Ok(id) => id, Err(e) => return refused(l, e) };
    let ticket = l.ticket(&code_id);
    let challenge = l.challenge(&Purpose::Pair { code_id });
    answer(StatusCode::OK, json!({ "options": webauthn::creation_options(&rp, &l.user_id(), &challenge, &l.credential_ids()), "ticket": webauthn::b64url(&ticket) }))
}

#[derive(Deserialize)]
struct PairBody { ticket: String, #[serde(default)] name: String, credential: RegCredential }

async fn pair_finish(State(l): L, who: Who, h: HeaderMap, body: Bytes) -> Response {
    let started = l.pacer.start();
    let r = pair_finish_now(&l, &who, &h, &body);
    paced(&l, started, r).await
}
fn pair_finish_now(l: &Login, who: &Who, h: &HeaderMap, body: &Bytes) -> Response {
    let rp = match rp_for(l, h, who) { Ok(rp) => rp, Err(r) => return r };
    let b: PairBody = match parse(body) { Ok(b) => b, Err(r) => return r };
    // the ticket names the code its `pair/begin` was right for (this process issued it, and it is alive)
    let Some(code_id) = webauthn::b64url_decode(&b.ticket, 128).and_then(|t| l.ticket_code(&t)) else { return refused(l, LoginError::Code) };
    let purpose = Purpose::Pair { code_id: code_id.clone() };
    let (cred, challenge) = match registration(l, &rp, &b.credential, &purpose) { Ok(x) => x, Err(why) => return ceremony_failed(l, why) };
    match l.pair(&code_id, &cred, &b.name, &agent(h), &b.credential.response.transports, host(h).unwrap_or(""), &challenge) { Ok((token, _, dev)) => with_session(token, &dev, json!({})), Err(e) => refused(l, e) }
}

#[derive(Deserialize)]
struct PlainBody { code: String, #[serde(default)] name: String }

/// `POST /api/auth/pair/plain {code, name}`: a device without a passkey, by the code alone.
async fn pair_plain(State(l): L, h: HeaderMap, body: Bytes) -> Response {
    let started = l.pacer.start();
    let r = match parse::<PlainBody>(&body) {
        Ok(b) => match l.pair_plain(&b.code, &b.name, &agent(&h), host(&h).unwrap_or("")) { Ok((token, _, dev)) => with_session(token, &dev, json!({})), Err(e) => refused(&l, e) },
        Err(r) => r,
    };
    flush_later(&l);
    paced(&l, started, r).await
}

fn not_off() -> Response { answer(StatusCode::CONFLICT, json!({ "error": t!("The sign-in can be turned on with this button only while it is off."), "code": "not_off" })) }

/// `POST /api/auth/enable/begin`: only while the login is off.
async fn enable_begin(State(l): L, who: Who, h: HeaderMap) -> Response {
    if !l.can_enable() { return not_off() }
    let rp = match rp_for(&l, &h, &who) { Ok(rp) => rp, Err(r) => return r };
    let challenge = l.challenge(&Purpose::Enable);
    // every earlier device goes with the enable: nothing to exclude
    answer(StatusCode::OK, json!({ "options": webauthn::creation_options(&rp, &l.user_id(), &challenge, &[]) }))
}

#[derive(Deserialize)]
struct EnableBody { #[serde(default)] name: String, credential: RegCredential }

async fn enable_finish(State(l): L, who: Who, h: HeaderMap, body: Bytes) -> Response {
    let started = l.pacer.start();
    let r = enable_finish_now(&l, &who, &h, &body);
    paced(&l, started, r).await
}
fn enable_finish_now(l: &Login, who: &Who, h: &HeaderMap, body: &Bytes) -> Response {
    if !l.can_enable() { return not_off() }
    let rp = match rp_for(l, h, who) { Ok(rp) => rp, Err(r) => return r };
    let b: EnableBody = match parse(body) { Ok(b) => b, Err(r) => return r };
    let (cred, challenge) = match registration(l, &rp, &b.credential, &Purpose::Enable) { Ok(x) => x, Err(why) => return ceremony_failed(l, why) };
    match l.enable(&cred, &b.name, &agent(h), &b.credential.response.transports, host(h).unwrap_or(""), &challenge) {
        Ok((token, _, dev)) => with_session(token, &dev, json!({ "mode": l.mode().as_str(), "set_by": l.set_by() })),
        Err(LoginError::Conflict(_)) => not_off(),
        Err(e) => refused(l, e),
    }
}

// ---- with a session ----

/// `POST /api/auth/logout`: the session ends, the device stays. Without a session — nothing to end, the cookie is cleared all
/// the same.
async fn logout(State(l): L, who: Who) -> Response {
    let r = match session(&who) { Some(s) => l.logout(&s.session_id), None => Ok(()) };
    // the cookie is cleared only when the session ended in the store: a logout that did not reach it leaves the browser able
    // to try again
    let mut resp = match r { Ok(()) => answer(StatusCode::OK, json!({ "ok": true })), Err(e) => return refused(&l, e) };
    resp.headers_mut().append(header::SET_COOKIE, login::clear_cookie());
    resp
}

async fn devices(State(l): L, who: Who) -> Response {
    let s = match reader(&who) { Ok(s) => s, Err(r) => return r };
    answer(StatusCode::OK, l.devices_view(Some(&s)))
}

#[derive(Deserialize)]
struct NameBody { name: String }

async fn device_rename(State(l): L, who: Who, Path(id): Path<String>, body: Bytes) -> Response {
    if let Err(r) = manager(&l, &who) { return r }
    let b: NameBody = match parse(&body) { Ok(b) => b, Err(r) => return r };
    match l.rename(&id, &b.name) { Ok(d) => answer(StatusCode::OK, device_json(&d)), Err(e) => refused(&l, e) }
}

/// `DELETE /api/auth/devices/{id}`: its credential is deleted and its sessions end — the caller's own included.
async fn device_disable(State(l): L, who: Who, Path(id): Path<String>) -> Response {
    let s = match manager(&l, &who) { Ok(s) => s, Err(r) => return r };
    match l.disable(&id, true) {
        Ok(_) => {
            let mut r = StatusCode::NO_CONTENT.into_response();
            if s.device_id == id { r.headers_mut().append(header::SET_COOKIE, login::clear_cookie()); }
            r
        }
        Err(e) => refused(&l, e),
    }
}

/// `POST /api/auth/devices/revoke-others`: every session but this one ends; the devices stay enrolled.
async fn revoke_others(State(l): L, who: Who) -> Response {
    let s = match manager(&l, &who) { Ok(s) => s, Err(r) => return r };
    match l.revoke_others(&s.session_id) { Ok(n) => answer(StatusCode::OK, json!({ "ended": n })), Err(e) => refused(&l, e) }
}

fn login_url(l: &Login, h: &HeaderMap) -> String {
    let host = host(h).map(login::clean_host).filter(|h| !h.is_empty()).or_else(|| l.rp().map(|r| r.id.clone())).unwrap_or_default();
    format!("https://{host}/login")
}

/// `POST /api/auth/devices/code`: a pairing code for a new device, shown once. Not while the login is off: then devices
/// come only by the enable action and from the server. The code makes a passkey device only (`pair/plain` takes it for a
/// wrong guess) while the installation can do passkeys at all (a typed code can be phished by a look-alike page on another
/// port, a passkey cannot); without passkeys it makes a device without one, as before.
async fn code_new(State(l): L, who: Who, h: HeaderMap) -> Response {
    let s = match manager(&l, &who) { Ok(s) => s, Err(r) => return r };
    if l.mode() == PanelLogin::Off { return answer(StatusCode::CONFLICT, json!({ "error": t!("While the sign-in is off, codes for new devices are given only by a command on the server (sudo cloudd login add-device)."), "code": "login_off" })) }
    let without_key = !l.passkeys_possible();
    match l.issue_code(&s.device_id, without_key) { Ok((code, exp)) => answer(StatusCode::OK, json!({ "code": code, "expires_at": rfc3339(exp), "url": login_url(&l, &h), "without_key": without_key })), Err(e) => refused(&l, e) }
}

async fn code_cancel(State(l): L, who: Who) -> Response {
    if let Err(r) = manager(&l, &who) { return r }
    match l.cancel_code() { Ok(()) => StatusCode::NO_CONTENT.into_response(), Err(e) => refused(&l, e) }
}

async fn settings_put(State(l): L, who: Who, body: Bytes) -> Response {
    if let Err(r) = manager(&l, &who) { return r }
    let b: login::Settings = match parse(&body) { Ok(b) => b, Err(r) => return r };
    match l.set_settings(b.remember_days) { Ok(s) => answer(StatusCode::OK, json!(s)), Err(e) => refused(&l, e) }
}

/// `POST /api/auth/off`: the stored mode becomes `off`. The env file's override, if any, still wins — the answer says so.
async fn turn_off(State(l): L, who: Who) -> Response {
    let s = match manager(&l, &who) { Ok(s) => s, Err(r) => return r };
    let by = t!("device “{}”", l.device(&s.device_id).map(|d| d.name).unwrap_or_default());
    match l.set_mode(PanelLogin::Off, &by) { Ok(()) => answer(StatusCode::OK, json!({ "mode": l.mode().as_str(), "set_by": l.set_by() })), Err(e) => refused(&l, e) }
}

pub fn rfc3339(t: i64) -> Option<String> { time::OffsetDateTime::from_unix_timestamp(t).ok().and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok()) }

// ---- internal: the host's services and the CLI ----

/// The state of `/api/internal/auth/gate`: the login, the address of the login page on the primary host, the install key
/// the MACs are made with.
#[derive(Clone)]
struct GateRoute { login: Arc<Login>, login_page: Arc<String>, key: Arc<String> }

/// `https://<host>/login` — the login page lives on the core's origin only (an IPv6 address in brackets).
fn login_page_url(host: &str) -> String {
    let host = login::clean_host(host);
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host };
    format!("https://{host}/login")
}

/// The longest fact the gate route takes (a path, a query, `Accept`, `Origin`, `Host`, in bytes); a word of `Sec-Fetch-*` and
/// a method at most `GATE_WORD_MAX` bytes. The "Agents" service cuts its facts to these very limits (panelgate.rs `Facts::of`).
pub const GATE_TEXT_MAX: usize = 8192;
pub const GATE_WORD_MAX: usize = 64;

/// The facts the "Agents" service sends about a request it serves (`login::Facts`). `cookies` — the SHA-256 of each value of
/// our cookie (hex), at most eight: no value leaves the service; `origin`, `host` — the request's own, for the rule on
/// requests without `Sec-Fetch-Site`; `public` — the route is on the service's own public list.
#[derive(Deserialize)]
struct GateBody {
    method: String,
    path: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    cookies: Vec<String>,
    #[serde(default)]
    sec_fetch_site: Option<String>,
    #[serde(default)]
    sec_fetch_mode: Option<String>,
    #[serde(default)]
    sec_fetch_dest: Option<String>,
    #[serde(default)]
    accept: Option<String>,
    /// The request's `Origin` and `Host` (`:authority`), verbatim: a request without `Sec-Fetch-Site` but with an `Origin`
    /// rides on the cookie only from its own origin (`login::same_origin`).
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    public: bool,
}

/// Whether a question to the gate route is the "Agents" service's: from loopback, with no mark of a browser
/// (`api::from_local_service`), a nonce, a time within `GATE_SKEW` of the core's clock and a MAC over them and the body
/// under the install key. The nonce, for the answer's MAC.
fn questioned_by_the_service(g: &GateRoute, h: &HeaderMap, body: &[u8]) -> Option<String> {
    if !crate::api::from_local_service(h) { return None }
    let text = |k: &str| h.get(k).and_then(|v| v.to_str().ok());
    let nonce = text(login::GATE_NONCE_HEADER).filter(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let time = text(login::GATE_TIME_HEADER).filter(|t| t.len() <= 20)?;
    let at: i64 = time.parse().ok()?;
    let mac = text(login::GATE_MAC_HEADER).and_then(|m| hex32(m))?;
    if login::now_secs().abs_diff(at) > login::GATE_SKEW as u64 { return None }
    login::gate_mac_ok(&g.key, login::GATE_QUESTION, &[nonce.as_bytes(), time.as_bytes(), body], &mac).then(|| nonce.to_string())
}

/// 64 hex characters as 32 bytes.
fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 { return None }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() { *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?; }
    Some(out)
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// `POST /api/internal/auth/gate`: the gate's decision (`login::decide` — the very function of the core's own middleware) for
/// a request the "Agents" service serves. `{ mode, mode_counter?, decision: pass | login | refuse, login_url?, session?: { id,
/// device_id, kind }, reissue?: { cookie, attributes }, why? }`: `mode_counter` — the counter of the mode (absent for the
/// fallback of a state that cannot be read); `login_url` is absolute (the login page is on the primary host only) — with
/// `next` for `login`, without it for `refuse`; `reissue` — the sliding re-issue of the session cookie is due: which of the
/// hashes sent was the session's (`cookie`, its index) and the attributes to set it with — the service holds the value. A
/// question that is not the service's (`questioned_by_the_service`) — an unsigned 404 with nothing; an answer to the
/// service's question is signed with its nonce (`login::GATE_ANSWER`). What is refused or would be is counted and logged as
/// the service's (`Via::Agents`). Facts that do not parse or are too long — a signed 400 that echoes nothing.
async fn internal_gate(State(g): State<GateRoute>, h: HeaderMap, body: axum::body::Body) -> Response {
    // every answer to a question the service signed is signed — a refusal too, and its status with it: the service
    // believes nothing unsigned, so nothing that stands in for the core (or an old core without this route) can refuse
    // in its name. A question whose own signature does not verify — or too big to check — gets an unsigned answer : the
    // core's MAC over a nonce of anyone's choosing would be a refusal anyone could replay.
    let nonce = h.get(login::GATE_NONCE_HEADER).and_then(|v| v.to_str().ok()).filter(|n| n.len() <= 64).unwrap_or("").to_string();
    let Ok(body) = axum::body::to_bytes(body, BODY_MAX).await else { return StatusCode::PAYLOAD_TOO_LARGE.into_response() };
    if questioned_by_the_service(&g, &h, &body).is_none() { return StatusCode::NOT_FOUND.into_response() }
    let refuse = |text: crate::i18n::Said| signed(&g, &nonce, StatusCode::BAD_REQUEST, json!({ "error": text.now(), "code": "bad_request" }).to_string());
    let Ok(b) = serde_json::from_slice::<GateBody>(&body) else { return refuse(said!("the request is not understood")) };
    let words = [&b.sec_fetch_site, &b.sec_fetch_mode, &b.sec_fetch_dest];
    let hashes: Option<Vec<[u8; 32]>> = b.cookies.iter().map(|c| hex32(c)).collect();
    if b.method.is_empty() || b.method.len() > GATE_WORD_MAX || words.iter().any(|w| w.as_ref().is_some_and(|w| w.len() > GATE_WORD_MAX))
        || [Some(&b.path), b.query.as_ref(), b.accept.as_ref(), b.origin.as_ref(), b.host.as_ref()].iter().any(|t| t.is_some_and(|t| t.len() > GATE_TEXT_MAX))
        || !b.path.starts_with('/') || b.cookies.len() > 8 || hashes.is_none() {
        return refuse(said!("the facts of the request cannot be used"));
    }
    let Ok(method) = axum::http::Method::from_bytes(b.method.as_bytes()) else { return refuse(said!("the facts of the request cannot be used")) };
    let f = login::Facts {
        method: &method, path: &b.path, query: b.query.as_deref(), cookies: login::Cookies::Hashes(hashes.unwrap_or_default()),
        sec_fetch_site: b.sec_fetch_site.as_deref().map(std::borrow::Cow::Borrowed), sec_fetch_mode: b.sec_fetch_mode.as_deref().map(std::borrow::Cow::Borrowed), sec_fetch_dest: b.sec_fetch_dest.as_deref().map(std::borrow::Cow::Borrowed),
        accept: b.accept.as_deref(), origin: b.origin.as_deref().map(std::borrow::Cow::Borrowed), host: b.host.as_deref().map(std::borrow::Cow::Borrowed), public: b.public,
    };
    let d = login::decide(&g.login, &f, login::Via::Agents);
    let mut v = json!({ "mode": d.mode.as_str(), "decision": d.verdict.as_str() });
    // the mode's counter: the service orders what it learns by it; none — the mode is the fallback of a state that cannot be
    // read, which the service applies to this request only
    if let Some(c) = d.mode_counter { v["mode_counter"] = json!(c); }
    match (d.verdict, &d.next) {
        (login::Verdict::Login, Some(next)) => v["login_url"] = json!(format!("{}?next={next}", g.login_page)),
        (login::Verdict::Login | login::Verdict::Refuse, _) => v["login_url"] = json!(g.login_page.as_str()),
        (login::Verdict::Pass, _) => {}
    }
    if let Some(s) = &d.session { v["session"] = json!({ "id": s.session_id, "device_id": s.device_id, "kind": s.kind }); }
    // the re-issue is handed to the service: it counts as set (the service attaches it only to an answer a shared cache does
    // not keep; one it drops waits for the next day's)
    if let (Some(login::Reissue::Hash(i)), Some(s)) = (&d.reissue, &d.session) { v["reissue"] = json!({ "cookie": i, "attributes": login::cookie_attributes() }); g.login.reissued(&s.session_id); }
    if let Some(w) = d.why { v["why"] = json!(w.code()); }
    signed(&g, &nonce, StatusCode::OK, v.to_string())
}

/// An answer of the gate route: `status` and `text`, with the MAC over the status, the question's nonce and the text.
fn signed(g: &GateRoute, nonce: &str, status: StatusCode, text: String) -> Response {
    let mac = login::gate_mac(&g.key, login::GATE_ANSWER, &[status.as_str().as_bytes(), nonce.as_bytes(), text.as_bytes()]);
    (status, [(header::CONTENT_TYPE, "application/json".to_string()), (header::HeaderName::from_static(login::GATE_MAC_HEADER), hex(&mac))], text).into_response()
}

// ---- the CLI ----

/// What `cloudd login …` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliOp {
    Status,
    /// `without_key`: a code for a device that cannot make a passkey (`--without-key`); without passkeys on this
    /// installation every code is one.
    AddDevice { without_key: bool },
    On,
    Off,
    Revoke { target: Option<String>, all: bool },
    Session { name: String, ttl_secs: i64 },
}

/// The whole state for `cloudd login status`: the mode and where it is set, passkeys, the devices, the code, the settings.
pub fn status_json(l: &Login) -> Value {
    let mut v = l.devices_view(None);
    let (devices, sessions) = l.counts();
    v["stored"] = json!(l.stored_mode().map(|m| m.as_str()));
    v["broken"] = json!(l.broken());
    v["passkeys"] = match l.rp() { Some(rp) => json!({ "available": true, "rp_id": rp.id }), None => json!({ "available": false, "reason": "ip_host" }) };
    v["counts"] = json!({ "devices": devices, "sessions": sessions });
    if let Some((_, _, by)) = l.code_state() { v["code"]["issued_by"] = json!(if by == "server" { "server" } else { "device" }); }
    v
}

/// One CLI operation, on the store (through this process's `Login`): a running core reads the change within
/// `login::GENERATION_EVERY` seconds.
pub fn op(l: &Login, o: &CliOp) -> Result<Value, LoginError> {
    match o {
        CliOp::Status => Ok(status_json(l)),
        CliOp::AddDevice { without_key } => {
            let possible = l.passkeys_possible();
            let without_key = *without_key || !possible;
            let (code, exp) = l.issue_code("server", without_key)?;
            let url = l.rp().map(|r| format!("https://{}/login", r.id));
            Ok(json!({ "code": code, "expires_at": rfc3339(exp), "url": url, "without_key": without_key, "passkeys": possible }))
        }
        CliOp::On => { l.set_mode(PanelLogin::Enforce, t!("a command on the server"))?; Ok(json!({ "mode": l.mode().as_str(), "stored": "enforce", "set_by": l.set_by() })) }
        CliOp::Off => { l.set_mode(PanelLogin::Off, t!("a command on the server"))?; Ok(json!({ "mode": l.mode().as_str(), "stored": "off", "set_by": l.set_by() })) }
        CliOp::Revoke { target, all } => {
            let view = l.devices_view(None);
            let list: Vec<(String, String)> = view["devices"].as_array().cloned().unwrap_or_default().iter().map(|d| (d["id"].as_str().unwrap_or("").to_string(), d["name"].as_str().unwrap_or("").to_string())).collect();
            let ids: Vec<(String, String)> = if *all { list } else {
                let t = target.as_deref().unwrap_or("").trim();
                if t.is_empty() { return Err(LoginError::Invalid(said!("give the id or the name of a device, or --all").into())) }
                let by_id: Vec<_> = list.iter().filter(|(id, _)| id == t).cloned().collect();
                let by_name: Vec<_> = list.iter().filter(|(_, n)| n.to_lowercase() == t.to_lowercase()).cloned().collect();
                match (by_id.len(), by_name.len()) {
                    (1, _) => by_id,
                    (0, 1) => by_name,
                    (0, 0) => return Err(LoginError::NotFound),
                    _ => return Err(LoginError::Invalid(said!("several devices are named “{t}”: give the id ({})", by_name.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>().join(", ")).into())),
                }
            };
            let mut done = Vec::new();
            for (id, name) in ids { l.disable(&id, false)?; done.push(json!({ "id": id, "name": name })); }
            Ok(json!({ "revoked": done, "mode": l.mode().as_str() }))
        }
        CliOp::Session { name, ttl_secs } => {
            let (token, s, ends) = l.automation(name, *ttl_secs)?;
            Ok(json!({ "token": token.expose(), "session_id": s.session_id, "device_id": s.device_id, "expires_at": rfc3339(ends) }))
        }
    }
}

/// `30m`, `2h`, `1h30m`, `90s`, `45` (minutes): seconds.
pub fn parse_ttl(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() || s.len() > 16 { return None }
    if s.bytes().all(|b| b.is_ascii_digit()) { return s.parse::<i64>().ok().map(|m| m * 60) }
    let (mut total, mut num) = (0i64, String::new());
    for c in s.chars() {
        if c.is_ascii_digit() { num.push(c); continue }
        let n: i64 = num.parse().ok()?;
        num.clear();
        total += n * match c { 'h' => 3600, 'm' => 60, 's' => 1, _ => return None };
    }
    if !num.is_empty() { return None }
    Some(total)
}

/// `cloudd login …`: on the store, always. The store is the source of truth — every change moves the login's
/// generation, and a running core reads the state again within `login::GENERATION_EVERY` seconds — so whether a core
/// runs needs no guessing, and nothing (the install key least of all) is sent to whatever listens on its port.
pub async fn cli(svc: &crate::service::Service, o: CliOp) -> anyhow::Result<()> {
    let v = op(&svc.login, &o).map_err(|e| anyhow::anyhow!("{e}"))?;
    print_cli(&o, &v);
    Ok(())
}

fn print_cli(o: &CliOp, v: &Value) {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let note = || println!("{}", t!("the change is recorded; the running core will apply it within {} s", login::GENERATION_EVERY));
    match o {
        CliOp::Status => {
            let set_by = if s("set_by") == "CLOUDD_PANEL_LOGIN" { t!("CLOUDD_PANEL_LOGIN in the environment file").to_string() } else { t!("the core's storage").to_string() };
            println!("{}", t!("panel sign-in: {} (set by: {set_by}){}", s("mode"), match v["stored"].as_str() { Some(st) if st != s("mode") => t!("; in the storage: {st}"), _ => String::new() }));
            if let Some(b) = v["broken"].as_str() { println!("{}", t!("the sign-in state cannot be read: {b} — the panel is closed; to get access back: sudo cloudd login off")); }
            match v["passkeys"]["rp_id"].as_str() { Some(id) => println!("{}", t!("passkeys: work with the name {id}")), None => println!("{}", t!("passkeys: not available — the server is opened by an IP address; sign-in by code only")) }
            let days = v["settings"]["remember_days"].as_u64().unwrap_or(90);
            println!("{}", t!("devices: {} · sessions: {} · the sign-in is kept: {}", v["counts"]["devices"], v["counts"]["sessions"], if days == 0 { t!("until it is revoked").to_string() } else { t!("{days} days without a visit") }));
            match v["code"].as_object() { Some(c) => println!("{}", t!("code for a new device{}: valid until {}, wrong attempts: {}", if c.get("without_key").and_then(|x| x.as_bool()) == Some(true) { t!(" (good for a device without a passkey too)") } else { t!(" (only with a passkey)") }, c.get("expires_at").and_then(|x| x.as_str()).unwrap_or("?"), c.get("attempts").cloned().unwrap_or(json!(0)))), None => println!("{}", t!("code for a new device: none")) }
            let list = v["devices"].as_array().cloned().unwrap_or_default();
            if list.is_empty() { println!("{}", t!("no devices: sudo cloudd login add-device")); return }
            let mut t = comfy_table::Table::new();
            t.load_preset(comfy_table::presets::UTF8_FULL_CONDENSED).set_header(vec![t!("device"), t!("kind"), t!("added"), t!("last sign-in"), t!("sessions"), "id"]);
            for d in list {
                let kind = match d["kind"].as_str() { Some("passkey") => t!("passkey"), Some("code") => t!("by code"), Some("automation") => t!("script"), _ => "?" };
                t.add_row(vec![d["name"].as_str().unwrap_or("").to_string(), kind.into(), d["created_at"].as_str().unwrap_or("").to_string(), d["last_used_at"].as_str().unwrap_or("—").to_string(), d["sessions"].to_string(), d["id"].as_str().unwrap_or("").to_string()]);
            }
            println!("{t}");
        }
        CliOp::AddDevice { .. } => {
            for line in add_device_lines(v) { println!("{line}"); }
            note();
        }
        CliOp::On => {
            println!("{}", t!("the panel sign-in is on (enforce): without signing in, the panel opens only on devices with a session"));
            if s("mode") != "enforce" { println!("{}", t!("but CLOUDD_PANEL_LOGIN={} of the environment file is in force — remove it and restart the core", s("mode"))); }
            note();
        }
        CliOp::Off => {
            println!("{}", t!("the panel sign-in is off: the panel is open to everyone who reaches it over the network"));
            if s("mode") != "off" { println!("{}", t!("but CLOUDD_PANEL_LOGIN={} of the environment file is in force — remove it and restart the core", s("mode"))); }
            note();
        }
        CliOp::Revoke { .. } => {
            let list = v["revoked"].as_array().cloned().unwrap_or_default();
            if list.is_empty() { println!("{}", t!("nothing to disconnect: there are no devices")); }
            for d in &list { println!("{}", t!("device “{}” is disconnected, its sessions are ended", d["name"].as_str().unwrap_or(""))); }
            if !list.is_empty() && s("mode") == "enforce" { println!("{}", t!("to sign in again: sudo cloudd login add-device")); }
            note();
        }
        // stdout carries only the cookie value: scripts take it as it is; the rest goes to stderr
        CliOp::Session { .. } => {
            println!("{}", s("token"));
            eprintln!("{}", t!("session until {}; cookie {}", s("expires_at"), login::COOKIE));
        }
    }
}

/// What `cloudd login add-device` prints (before the note about the running core): the code, its time, the one address to
/// type it at and what to choose there — by the kind of the code (`op`: `without_key`, `passkeys`).
pub fn add_device_lines(v: &Value) -> Vec<String> {
    let code = v["code"].as_str().unwrap_or("").to_string();
    let shown = if code.len() == 8 { format!("{} {}", &code[..4], &code[4..]) } else { code };
    let url = v["url"].as_str();
    let mut out = Vec::new();
    if v["passkeys"].as_bool() == Some(false) {
        out.push(t!("code for a new device: {shown}"));
        out.push(t!("valid until {} (10 minutes), good for one device", v["expires_at"].as_str().unwrap_or("?")));
        out.push(t!("passkeys are not available on this installation: the server is opened by an IP address, and a passkey needs a name — the code is good for signing in without a passkey").into());
        out.push(match url { Some(u) => t!("open {u} on the new device, choose “Sign in with a code, without a passkey” and enter the code"), None => t!("open the panel's sign-in page on the new device, choose “Sign in with a code, without a passkey” and enter the code").into() });
    } else if v["without_key"].as_bool() == Some(true) {
        out.push(t!("code for a device without a passkey: {shown}"));
        out.push(t!("valid until {} (10 minutes), good for one device", v["expires_at"].as_str().unwrap_or("?")));
        out.push(match url { Some(u) => t!("open {u} on this device, choose “Sign in with a code, without a passkey” and enter the code"), None => t!("open the panel's sign-in page on this device, choose “Sign in with a code, without a passkey” and enter the code").into() });
        out.push(t!("enter the code only at this address: a page at another address or port that asks for this code is a fake, and the code would open the panel to it").into());
    } else {
        out.push(t!("code for a new device: {shown}"));
        out.push(t!("valid until {} (10 minutes), good for one device", v["expires_at"].as_str().unwrap_or("?")));
        out.push(match url { Some(u) => t!("open {u} on the new device, choose “This is a new device” and enter the code — the device will create its own passkey"), None => t!("open the panel's sign-in page on the new device, choose “This is a new device” and enter the code — the device will create its own passkey").into() });
        out.push(t!("enter the code only at this address; a device without a passkey needs another code: sudo cloudd login add-device --without-key").into());
    }
    out
}

// ---- the login page ----

/// The login page (part C: `cloudd/login/`): one HTML file, its style and its script, in the binary. Nothing else is served
/// under `/login`: no file is looked up by the path, so no shape of it (`/login/../…`, an encoded dot) reaches anything but
/// these three.
pub const LOGIN_HTML: &str = include_str!("../login/index.html");
pub const LOGIN_CSS: &str = include_str!("../login/app.css");
pub const LOGIN_JS: &str = include_str!("../login/app.js");

/// What every answer under `/login` carries: the page runs only its own script and style, talks only to its own origin,
/// posts no form, is framed by nobody, kept by no cache and sends no referrer (and `Cross-Origin-Opener-Policy:
/// same-origin`: no opener keeps a handle on its window).
pub const LOGIN_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn login_asset(content_type: &'static str, status: StatusCode, body: &'static str) -> Response {
    (status, [
        (header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "no-store"), (header::CONTENT_SECURITY_POLICY, LOGIN_CSP),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::REFERRER_POLICY, "no-referrer"), (header::X_FRAME_OPTIONS, "DENY"),
        // a page that opened the login page in a window keeps no handle on it: it cannot later send that window to a
        // look-alike of its own
        (header::HeaderName::from_static("cross-origin-opener-policy"), "same-origin"),
    ], body).into_response()
}

/// `/login` and `/login/`: the page. Public — a browser without a session is sent here.
pub async fn login_page() -> Response { login_asset("text/html; charset=utf-8", StatusCode::OK, LOGIN_HTML) }

/// `/login/{*rest}`: the page's style and script by their exact paths as the client sent them (nothing decoded, nothing
/// folded); anything else under `/login/` is a 404 with the same headers.
pub async fn login_file(uri: axum::http::Uri) -> Response {
    match uri.path() {
        "/login/app.css" => login_asset("text/css; charset=utf-8", StatusCode::OK, LOGIN_CSS),
        "/login/app.js" => login_asset("text/javascript; charset=utf-8", StatusCode::OK, LOGIN_JS),
        _ => login_asset("text/plain; charset=utf-8", StatusCode::NOT_FOUND, "not found"),
    }
}

// ---- the lab: a real browser with a virtual authenticator ----

/// The lab's router: the real auth API and gate over `login`, the login page, a lab page with the ceremonies in JavaScript
/// (`/login/lab`, public as all of `/login/*`), a route that needs a session (`/api/lab/protected`, counts what reaches it)
/// and its count (`/login/lab-hits`).
pub fn lab_router(login: Arc<Login>) -> Router {
    let hits = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (h1, h2) = (hits.clone(), hits);
    Router::new()
        .nest("/api/auth", routes(login.clone()))
        .route("/api/lab/protected", axum::routing::any(move || { let h = h1.clone(); async move { h.fetch_add(1, std::sync::atomic::Ordering::SeqCst); Json(json!({ "ok": true })) } }))
        .route("/login", get(login_page))
        .route("/login/", get(login_page))
        .route("/login/lab", get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], LAB_PAGE).into_response() }))
        .route("/login/lab-hits", get(move || { let h = h2.clone(); async move { Json(json!({ "hits": h.load(std::sync::atomic::Ordering::SeqCst) })) } }))
        .route("/login/{*rest}", get(login_file))
        .fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
        .layer(axum::middleware::from_fn_with_state(login::Gate { login, key: None }, login::gate))
}

/// `cloudd login-lab --dir <empty dir>`: the lab's server on 127.0.0.1 (a free port, printed), the RP id `localhost` and the
/// origin `http://localhost:<port>` — injectable here only, never from the environment.
pub async fn lab(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let store = crate::store::Store::open(&dir.join("cloudd.db"), &dir.join("age.key"))?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let rp = Rp { id: "localhost".into(), origins: vec![format!("http://localhost:{port}")] };
    let login = Arc::new(Login::load(store, None, Some(rp)));
    println!("listening {port}");
    use std::io::Write;
    std::io::stdout().flush()?;
    axum::serve(listener, lab_router(login)).await?;
    Ok(())
}

const LAB_PAGE: &str = r#"<!doctype html><html><meta charset="utf-8"><title>panel login lab</title><body><script>
const b64 = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
const unb64 = (s) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((s.length + 3) % 4)), c => c.charCodeAt(0));
const post = async (path, body) => { const r = await fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body ?? {}), credentials: 'same-origin' }); let j = null; try { j = await r.json(); } catch {} return { status: r.status, body: j }; };
const createOpts = (o) => ({ ...o, challenge: unb64(o.challenge), user: { ...o.user, id: unb64(o.user.id) }, excludeCredentials: (o.excludeCredentials || []).map(c => ({ ...c, id: unb64(c.id) })) });
const regJson = (c) => ({ id: c.id, rawId: b64(c.rawId), type: c.type, response: { clientDataJSON: b64(c.response.clientDataJSON), attestationObject: b64(c.response.attestationObject), transports: c.response.getTransports ? c.response.getTransports() : [] } });
const getJson = (c) => ({ id: c.id, rawId: b64(c.rawId), type: c.type, response: { clientDataJSON: b64(c.response.clientDataJSON), authenticatorData: b64(c.response.authenticatorData), signature: b64(c.response.signature), userHandle: c.response.userHandle ? b64(c.response.userHandle) : null } });
window.lab = {
  state: async () => (await fetch('/api/auth/state')).json(),
  protected: async () => (await fetch('/api/lab/protected', { method: 'POST' })).status,
  devices: async () => { const r = await fetch('/api/auth/devices'); return { status: r.status, body: r.status === 200 ? await r.json() : null }; },
  enable: async (name) => { const b = await post('/api/auth/enable/begin'); if (b.status !== 200) return b; const c = await navigator.credentials.create({ publicKey: createOpts(b.body.options) }); return post('/api/auth/enable/finish', { name, credential: regJson(c) }); },
  logout: async () => post('/api/auth/logout'),
  login: async (uv) => { const b = await post('/api/auth/login/begin'); if (b.status !== 200) return b; const o = b.body.options; let c; try { c = await navigator.credentials.get({ publicKey: { ...o, challenge: unb64(o.challenge), userVerification: uv || o.userVerification } }); } catch (e) { return { status: 0, error: String(e.name) }; } return post('/api/auth/login/finish', { credential: getJson(c) }); },
  code: async () => post('/api/auth/devices/code'),
  pairPasskey: async (code, name) => { const b = await post('/api/auth/pair/begin', { code }); if (b.status !== 200) return b; const c = await navigator.credentials.create({ publicKey: createOpts(b.body.options) }); return post('/api/auth/pair/finish', { ticket: b.body.ticket, name, credential: regJson(c) }); },
  pairPlain: async (code, name) => post('/api/auth/pair/plain', { code, name }),
  // a WebSocket handshake to the panel from this page: the lab's route answers it as a plain request (counted), so the
  // socket itself never opens — what matters is whether the handshake got past the gate
  ws: (path) => new Promise((r) => { try { const s = new WebSocket(location.origin.replace('http', 'ws') + path); s.onopen = () => r('open'); s.onerror = () => r('error'); setTimeout(() => r('timeout'), 3000); } catch (e) { r('throw'); } }),
};
document.title = 'lab ready';
</script></body></html>"#;
