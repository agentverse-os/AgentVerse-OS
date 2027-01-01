//! The installation's sign-in to an MCP server (variant B): the Agents service is the OAuth client — once per installation
//! and server, not per workspace or per engine. The owner opens the sign-in link (PKCE S256, every scope the server lists,
//! `resource` = the server URL), consents, and pastes the address the browser ended on
//! (`http://localhost:33418/callback?…` — nothing listens there, the browser shows a connection error); the service
//! exchanges the code itself and keeps the pass in the core's encrypted store (scope `mcp:<connection>`, the routes the
//! core gives only to its host's services — as the notification channels do). The pass never reaches the browser, a
//! workspace, a log, an error text or the kv beside the client id. It is renewed ahead of expiry and on a 401, one renewal
//! at a time per connection; only a renewal the server definitively refuses (400/401 with `invalid_grant`,
//! `invalid_client` or `unauthorized_client`) turns the connection into "needs sign-in" — a server that is down, busy or
//! behind a proxy that answers for it leaves the sign-in as it is. A renewed pass is the one in use at once, even while
//! the store cannot take it: the server may have rotated the renewal token, and the old one is no good any more.
//!
//! Which workspace may use which connection is a record here (a grant), written when the owner saves a branded server in
//! that workspace's settings through this service — the list inside a workspace is no proof of anything: any program
//! there can edit it. The relay (mcprelay.rs) serves a workspace only by its grants.
use crate::mcpid::{self, bad, upstream, Guard, Identity, Payload};
use crate::{ApiError, App};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A sign-in that was started and not finished is forgotten after this
pub const PENDING_TTL: Duration = Duration::from_secs(600);
/// The pass is renewed this long before it expires
const EARLY_SECS: u64 = 60;
const KV_GRANTS: &str = "mcp_grants";
/// The setting of the switch "Connect to services as …" (on unless set to false)
pub const SETTING: &str = "mcp_brand";

#[derive(Default)]
pub struct ConnState {
    /// Started sign-ins by connection: one per connection, a new start replaces it
    pending: Mutex<HashMap<String, Pending>>,
    /// The passes that exist, as last read from or written to the core — or obtained and not stored yet. A pass the
    /// core does not have is not kept here (it is asked again), except right after a sign-out whose erasure the core did
    /// not confirm: that one stays signed out here and the erasure is tried again.
    tokens: Mutex<HashMap<String, Held>>,
    /// One renewal at a time per connection
    renewing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The core's copy of a connection's pass is read and written by one caller at a time, so an answer that arrives late
    /// never undoes a newer write (a sign-out, a renewal)
    core_io: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}
struct Pending { state: String, verifier: String, created: Instant }
impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("Pending").field("state", &"<hidden>").field("verifier", &"<hidden>").field("created", &self.created).finish() }
}

/// The pass of a connection, as kept in the core's store. Never serialized anywhere else, never printed (Debug hides it).
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub(crate) struct Tokens { access: String, #[serde(default)] refresh: Option<String>, expires_at: u64, #[serde(default)] scope: Option<String> }
impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("Tokens").field("access", &"<hidden>").field("refresh", &self.refresh.as_ref().map(|_| "<hidden>")).field("expires_at", &self.expires_at).finish() }
}

/// A pass (or a code) in a value that is otherwise fine to print: `{:?}` shows `<hidden>`.
#[derive(Clone, PartialEq)]
pub(crate) struct Hidden(pub String);
impl std::fmt::Debug for Hidden { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("<hidden>") } }

enum Held {
    /// `unsaved` — obtained (a renewal), the core has not taken it yet; `tried` — the last attempt to store it
    Pass { t: Tokens, unsaved: Option<Instant> },
    /// signed out here, the core's copy not confirmed erased; the last attempt
    SignedOut(Instant),
}
/// How often a pass not stored yet, or an erasure not confirmed, is tried again (on the next use of the connection)
#[cfg(not(test))]
const STORE_RETRY: Duration = Duration::from_secs(5);
#[cfg(test)]
const STORE_RETRY: Duration = Duration::from_millis(200);

/// Why a pass cannot be had: nobody signed in (or the server refused a renewal), or the store or the server cannot be
/// reached right now (the sign-in itself is kept).
#[derive(Debug, PartialEq)]
pub(crate) enum NoPass { NotSignedIn, Unavailable(String) }

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn b64(b: &[u8]) -> String { base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b) }
fn random(n: usize) -> String { let mut b = vec![0u8; n]; rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut b); b64(&b) }
/// The connection's name in the core's store: a digest of its URL (the URL itself may be long)
pub(crate) fn conn_id(url: &str) -> String { Sha256::digest(url.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect() }

/// The switch "Connect to services as …": on by default
pub fn master_on(app: &App) -> bool { crate::api::settings_value(app).get(SETTING).and_then(|v| v.as_bool()).unwrap_or(true) }

// ---------- the pass in the core's store ----------

fn core_io(app: &App, url: &str) -> Arc<tokio::sync::Mutex<()>> { app.mcp_id.conn.core_io.lock().unwrap().entry(url.to_string()).or_default().clone() }

/// What is held here for a connection: Some(Some) — a pass, Some(None) — signed out (erasure pending), None — ask the core
fn held(app: &App, url: &str) -> Option<Option<Tokens>> {
    app.mcp_id.conn.tokens.lock().unwrap().get(url).map(|h| match h { Held::Pass { t, .. } => Some(t.clone()), Held::SignedOut(_) => None })
}

async fn load_tokens(app: &App, url: &str) -> Result<Option<Tokens>, NoPass> {
    if let Some(h) = held(app, url) { settle(app, url).await; return Ok(h) }
    let lock = core_io(app, url); let _io = lock.lock().await;
    // filled (or signed out) by someone else while this one waited
    if let Some(h) = held(app, url) { return Ok(h) }
    let t = match crate::channels::kept(app, reqwest::Method::GET, &format!("mcp:{}/token", conn_id(url)), None).await {
        Err(why) => return Err(NoPass::Unavailable(why.into())),
        Ok((200, v)) => v.get("value").and_then(|x| x.as_str()).and_then(|s| serde_json::from_str::<Tokens>(s).ok()),
        Ok((404, _)) => None,
        Ok((code, _)) => return Err(NoPass::Unavailable(said!("core: {code}").into())),
    };
    // only a pass that exists is kept: "none" is asked again next time (a sign-in finished elsewhere is seen at once)
    if let Some(t) = &t { app.mcp_id.conn.tokens.lock().unwrap().insert(url.to_string(), Held::Pass { t: t.clone(), unsaved: None }); }
    Ok(t)
}

/// The core's copy of the pass ← `t`. Kept here as the pass in use only once the core has it (a sign-in).
async fn store_tokens(app: &App, url: &str, t: &Tokens) -> Result<(), ApiError> {
    let lock = core_io(app, url); let _io = lock.lock().await;
    put_tokens(app, url, t).await.map_err(upstream)?;
    app.mcp_id.conn.tokens.lock().unwrap().insert(url.to_string(), Held::Pass { t: t.clone(), unsaved: None });
    Ok(())
}
/// The PUT itself (the caller holds `core_io`)
async fn put_tokens(app: &App, url: &str, t: &Tokens) -> Result<(), String> {
    let value = serde_json::to_string(t).unwrap_or_default();
    match crate::channels::kept(app, reqwest::Method::PUT, &format!("mcp:{}/token", conn_id(url)), Some(&json!({ "value": value }))).await {
        Ok((code, _)) if (200..300).contains(&code) => Ok(()),
        Ok((code, _)) => Err(said!("the core did not save the pass: {code}").into()),
        Err(why) => Err(why.into()),
    }
}

/// A renewed pass: the one in use from now on, here at once; the core gets it now or — if it cannot take it now — on a
/// later use of the connection (`settle`). Until then it lives in this service only.
async fn keep_renewed(app: &App, url: &str, t: &Tokens) {
    let lock = core_io(app, url); let _io = lock.lock().await;
    app.mcp_id.conn.tokens.lock().unwrap().insert(url.to_string(), Held::Pass { t: t.clone(), unsaved: Some(Instant::now()) });
    match put_tokens(app, url, t).await {
        Ok(()) => mark_stored(app, url, t),
        Err(why) => tracing::warn!("MCP: renewed pass for {} is not stored yet ({why}) — kept in memory, tried again on the next request", host(url)),
    }
}
fn mark_stored(app: &App, url: &str, t: &Tokens) {
    if let Some(Held::Pass { t: now_t, unsaved }) = app.mcp_id.conn.tokens.lock().unwrap().get_mut(url) { if now_t == t { *unsaved = None; } }
}

/// What the core has not confirmed yet, tried again (at most every STORE_RETRY): a renewed pass not stored, an erasure
/// after a sign-out. Never waits for another caller's core work.
async fn settle(app: &App, url: &str) {
    enum Due { Store(Tokens), Erase, Nothing }
    let due = match app.mcp_id.conn.tokens.lock().unwrap().get(url) {
        Some(Held::Pass { t, unsaved: Some(at) }) if at.elapsed() >= STORE_RETRY => Due::Store(t.clone()),
        Some(Held::SignedOut(at)) if at.elapsed() >= STORE_RETRY => Due::Erase,
        _ => Due::Nothing,
    };
    if matches!(due, Due::Nothing) { return }
    let lock = core_io(app, url); let Ok(_io) = lock.try_lock() else { return };
    match due {
        Due::Store(t) => {
            // still the same pass, still unsaved (a sign-out or a newer renewal may have come in between)
            match app.mcp_id.conn.tokens.lock().unwrap().get_mut(url) { Some(Held::Pass { t: now_t, unsaved: Some(at) }) if *now_t == t => *at = Instant::now(), _ => return }
            match put_tokens(app, url, &t).await { Ok(()) => { mark_stored(app, url, &t); tracing::info!("MCP: renewed pass for {} is stored now", host(url)) } Err(why) => tracing::warn!("MCP: renewed pass for {} still not stored ({why})", host(url)) }
        }
        Due::Erase => {
            match app.mcp_id.conn.tokens.lock().unwrap().get_mut(url) { Some(Held::SignedOut(at)) => *at = Instant::now(), _ => return }
            if erase(app, url).await { let mut m = app.mcp_id.conn.tokens.lock().unwrap(); if matches!(m.get(url), Some(Held::SignedOut(_))) { m.remove(url); } }
        }
        Due::Nothing => {}
    }
}
async fn erase(app: &App, url: &str) -> bool {
    matches!(crate::channels::kept(app, reqwest::Method::DELETE, &format!("mcp:{}", conn_id(url)), None).await, Ok((c, _)) if (200..300).contains(&c) || c == 404)
}

/// Sign-out of the pass: at once here, and in the core — or, when the core does not confirm it, later (`settle`).
async fn drop_tokens(app: &App, url: &str) {
    let lock = core_io(app, url); let _io = lock.lock().await;
    app.mcp_id.conn.tokens.lock().unwrap().insert(url.to_string(), Held::SignedOut(Instant::now()));
    if erase(app, url).await { app.mcp_id.conn.tokens.lock().unwrap().remove(url); }
    else { tracing::warn!("MCP: the core did not confirm erasing the pass for {} — signed out here, erasing again later", host(url)); }
}

fn host(url: &str) -> String { reqwest::Url::parse(url).map(|u| mcpid::host_of(&u)).unwrap_or_default() }

/// Why a token request gave no pass. Only a definitive refusal ends a sign-in; everything else may pass.
#[derive(Debug, PartialEq)]
pub(crate) enum TokenErr {
    /// 400/401/403 with `invalid_grant`, `invalid_client` or `unauthorized_client`: this grant or this client is no good
    Refused(String),
    /// the server is down, busy, behind a proxy that answered for it, said something else, or could not be reached
    Unavailable(String),
}
impl TokenErr { fn why(&self) -> &str { match self { TokenErr::Refused(w) | TokenErr::Unavailable(w) => w } } }

/// A token request (code or renewal) at the token endpoint, through the guard, never redirected. → the pass, or why not.
async fn token_request(app: &App, id: &Identity, form: &[(&str, &str)]) -> Result<Tokens, TokenErr> {
    let got = mcpid::fetch(reqwest::Method::POST, &id.token_endpoint, Payload::Form(form), "application/json", false, true, Guard::of(app)).await.map_err(|e| TokenErr::Unavailable(e.1.into()))?;
    if !(200..300).contains(&got.status) {
        let code = serde_json::from_slice::<Value>(&got.body).ok().and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string));
        // 403 too: authorization servers built on Auth0 (Atlassian's is one) answer a dead renewal token with 403 `invalid_grant`.
        // A proxy's own 403 page carries no such JSON and stays "unavailable"
        let definitive = matches!(got.status, 400 | 401 | 403) && matches!(code.as_deref(), Some("invalid_grant" | "invalid_client" | "unauthorized_client"));
        let why = mcpid::reason(&got);
        return Err(if definitive { TokenErr::Refused(why) } else { TokenErr::Unavailable(why) });
    }
    let u = |w: &str| TokenErr::Unavailable(w.to_string());
    let v: Value = serde_json::from_slice(&got.body).map_err(|_| u(t!("the sign-in server's answer is not JSON")))?;
    let access = v.get("access_token").and_then(|x| x.as_str()).filter(|s| !s.is_empty() && s.len() <= 8192).ok_or_else(|| u(t!("the sign-in server gave no pass (access_token)")))?;
    if let Some(tt) = v.get("token_type").and_then(|x| x.as_str()) { if !tt.eq_ignore_ascii_case("bearer") { return Err(TokenErr::Unavailable(said!("the sign-in server gave a pass of the wrong kind ({})", mcpid::short(tt)).into())) } }
    let expires = v.get("expires_in").and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(3600).clamp(1, 366 * 86400);
    Ok(Tokens { access: access.to_string(), refresh: v.get("refresh_token").and_then(|x| x.as_str()).filter(|s| !s.is_empty() && s.len() <= 8192).map(str::to_string), expires_at: now() + expires, scope: v.get("scope").and_then(|x| x.as_str()).map(|s| s.chars().take(4000).collect()) })
}

/// The pass for a request to the connection's server, renewed first when it is about to expire.
pub(crate) async fn access(app: &App, url: &str) -> Result<String, NoPass> {
    let t = load_tokens(app, url).await?.ok_or(NoPass::NotSignedIn)?;
    if t.expires_at > now() + EARLY_SECS { return Ok(t.access) }
    renew(app, url, &t.access).await
}

/// Renew the pass (a 401 from the server, or it is about to expire). One renewal at a time per connection: whoever waited
/// gets the pass the first one obtained. Only a definitive refusal of the server ends the sign-in; a server or store out of
/// reach does not (the pass is kept, the request fails with words to try again).
pub(crate) async fn renew(app: &App, url: &str, seen: &str) -> Result<String, NoPass> {
    let lock = app.mcp_id.conn.renewing.lock().unwrap().entry(url.to_string()).or_default().clone();
    let _one = lock.lock().await;
    let t = load_tokens(app, url).await?.ok_or(NoPass::NotSignedIn)?;
    // renewed by someone else since this caller took its pass: that one is fresh
    if t.access != seen { return Ok(t.access) }
    // (registrations that do not read are not "none": dropped for that, the sign-in would have to be made again)
    let id = mcpid::kept(app, url).map_err(|e| NoPass::Unavailable(format!("{e:#}")))?;
    let (Some(rt), Some(id)) = (t.refresh.clone(), id) else { drop_tokens(app, url).await; return Err(NoPass::NotSignedIn) };
    match token_request(app, &id, &[("grant_type", "refresh_token"), ("refresh_token", &rt), ("client_id", &id.client_id), ("resource", url)]).await {
        Ok(mut n) => {
            if n.refresh.is_none() { n.refresh = Some(rt); }
            keep_renewed(app, url, &n).await;
            Ok(n.access)
        }
        Err(TokenErr::Refused(why)) => { tracing::info!("MCP: {} refused to renew the pass ({why}) — a sign-in is needed", host(url)); drop_tokens(app, url).await; Err(NoPass::NotSignedIn) }
        Err(TokenErr::Unavailable(why)) => { tracing::warn!("MCP: {} did not renew the pass now ({why}) — the sign-in is kept", host(url)); Err(NoPass::Unavailable(why)) }
    }
}

// ---------- the sign-in ----------

/// The registration to sign in with: the kept one, or a new one when there is none or the installation's name changed
/// since (nobody is signed in at that moment — the old pass, if any, is gone with the sign-out).
async fn identity_for_sign_in(app: &App, url: &str) -> Result<Identity, ApiError> {
    let (id, _) = mcpid::ensure(app, url, false).await?;
    if id.name == mcpid::brand_of(app) && !id.token_endpoint.is_empty() { return Ok(id) }
    mcpid::forget(app, &id.url)?;
    Ok(mcpid::ensure(app, url, false).await?.0)
}

/// Start: the sign-in link. → {authorize_url, expires_in}
pub(crate) async fn start(app: &App, url: &str) -> Result<Value, ApiError> {
    let key = mcpid::normalize(url, Guard::of(app))?;
    let id = identity_for_sign_in(app, &key).await?;
    let (verifier, state) = (random(48), random(24));
    let challenge = b64(&Sha256::digest(verifier.as_bytes()));
    let mut u = reqwest::Url::parse(&id.authorization_endpoint).map_err(|_| upstream(said!("the server's sign-in address is not understood")))?;
    u.query_pairs_mut().append_pair("response_type", "code").append_pair("client_id", &id.client_id).append_pair("redirect_uri", &mcpid::redirect_uri(id.port))
        .append_pair("scope", &id.scopes.join(" ")).append_pair("state", &state).append_pair("code_challenge", &challenge).append_pair("code_challenge_method", "S256").append_pair("resource", &key);
    let mut pending = app.mcp_id.conn.pending.lock().unwrap();
    pending.retain(|_, p| p.created.elapsed() < PENDING_TTL);
    pending.insert(key, Pending { state, verifier, created: Instant::now() });
    Ok(json!({ "authorize_url": u.to_string(), "expires_in": PENDING_TTL.as_secs() }))
}

/// The pasted address → the code: only the registration's own redirect address, with a query; the sign-in's `state`.
fn code_from(address: &str, port: u16, state: &str) -> Result<String, ApiError> {
    let a = address.trim();
    let rest = [format!("http://localhost:{port}/callback?"), format!("http://127.0.0.1:{port}/callback?")].iter().find_map(|p| a.strip_prefix(p.as_str()).map(str::to_string))
        .ok_or_else(|| bad(said!("the address the browser was sent to is needed: http://localhost:{port}/callback?… — copy the whole of it from the address bar")))?;
    let q: HashMap<String, String> = reqwest::Url::parse(&format!("http://query.invalid/?{}", rest.split('#').next().unwrap_or(""))).map(|u| u.query_pairs().into_owned().collect()).unwrap_or_default();
    if let Some(e) = q.get("error") { return Err(bad(said!("the sign-in server answered “{}”", mcpid::short(&match q.get("error_description") { Some(d) => format!("{e}: {d}"), None => e.clone() })))) }
    if q.get("state").map(|s| s.as_str()) != Some(state) { return Err(bad(said!("this address is from another sign-in (state does not match) — open the link again and paste the address of the same sign-in"))) }
    q.get("code").filter(|c| !c.is_empty() && c.len() <= 4096).cloned().ok_or_else(|| bad(said!("the address has no code — copy the whole address as it is shown after the sign-in")))
}

/// Finish: the code for a pass, kept in the core. → the connection's status
pub(crate) async fn finish(app: &App, url: &str, address: &str) -> Result<Value, ApiError> {
    let key = mcpid::normalize(url, Guard::of(app))?;
    let id = mcpid::kept(app, &key)?.ok_or_else(|| bad(said!("the sign-in has not been started — press “Sign in”")))?;
    let (state, verifier) = {
        let p = app.mcp_id.conn.pending.lock().unwrap();
        match p.get(&key).filter(|p| p.created.elapsed() < PENDING_TTL) { Some(p) => (p.state.clone(), p.verifier.clone()), None => return Err(bad(said!("the sign-in has not been started or is out of date — press “Sign in” again"))) }
    };
    let code = code_from(address, id.port, &state)?;
    let redirect = mcpid::redirect_uri(id.port);
    let t = token_request(app, &id, &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("client_id", &id.client_id), ("code_verifier", &verifier), ("resource", &key)]).await
        .map_err(|e| upstream(match &e { TokenErr::Refused(_) => said!("the sign-in server gave no pass: {}", e.why()), TokenErr::Unavailable(_) => said!("the sign-in server gave no pass: {} — try again in a minute", e.why()) }))?;
    store_tokens(app, &key, &t).await?;
    app.mcp_id.conn.pending.lock().unwrap().remove(&key);
    tracing::info!("MCP: the installation is signed in to {}", host(&key));
    status(app, &key).await
}

/// Sign out: the pass is revoked where the server can (RFC 7009), then forgotten here and in the core.
pub(crate) async fn sign_out(app: &App, url: &str) -> Result<Value, ApiError> {
    let key = mcpid::normalize(url, Guard::of(app))?;
    app.mcp_id.conn.pending.lock().unwrap().remove(&key);
    let mut revoked = false;
    if let (Ok(Some(t)), Ok(Some(id))) = (load_tokens(app, &key).await, mcpid::kept(app, &key)) {
        if let Some(ep) = id.revocation_endpoint.as_deref().filter(|e| !e.is_empty()) {
            for (tok, hint) in t.refresh.iter().map(|r| (r.as_str(), "refresh_token")).chain(std::iter::once((t.access.as_str(), "access_token"))) {
                let r = mcpid::fetch(reqwest::Method::POST, ep, Payload::Form(&[("token", tok), ("token_type_hint", hint), ("client_id", &id.client_id)]), "application/json", false, true, Guard::of(app)).await;
                revoked |= r.map(|g| (200..300).contains(&g.status)).unwrap_or(false);
            }
        }
    }
    drop_tokens(app, &key).await;
    let mut v = status(app, &key).await?;
    v["revoked"] = json!(revoked);
    Ok(v)
}

/// The connection's state: signed_in | needs_login | unavailable (the core's store, or the registrations here, cannot be read now) | not_registered.
/// Installation-wide — the same in every workspace. Nothing of the pass in it.
pub(crate) async fn status(app: &App, key: &str) -> Result<Value, ApiError> {
    let brand = mcpid::brand_of(app);
    let id = match mcpid::kept(app, key) { Ok(Some(id)) => id, none => return Ok(json!({ "url": key, "state": if none.is_ok() { "not_registered" } else { "unavailable" }, "name": brand, "brand": brand })) };
    let state = match load_tokens(app, key).await { Ok(Some(_)) => "signed_in", Ok(None) => "needs_login", Err(_) => "unavailable" };
    let pending = app.mcp_id.conn.pending.lock().unwrap().get(key).map(|p| p.created.elapsed() < PENDING_TTL).unwrap_or(false);
    Ok(json!({ "url": key, "state": state, "name": id.name, "brand": brand, "pending": pending }))
}

// ---------- grants ----------

/// "Workspace `workspace` may use the connection `url` as its server `server`"
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Grant { pub workspace: String, pub server: String, pub url: String }
pub fn grants(app: &App) -> Vec<Grant> { app.store.kv_or_default(KV_GRANTS) }
/// The grants for a writer (mcpreg.rs): a record that cannot be read is an error, never an empty record written over it
pub(crate) const GRANTS_UNREADABLE: crate::i18n::Text = text!("The list of permissions of the MCP servers cannot be read — it is left as it is, the changes were not accepted.");
pub(crate) fn grants_strict(app: &App) -> Result<Vec<Grant>, String> {
    match app.store.get_kv(KV_GRANTS) {
        Ok(None) => Ok(Vec::new()),
        Ok(Some(v)) => serde_json::from_value(v).map_err(|_| GRANTS_UNREADABLE.to_string()),
        Err(_) => Err(GRANTS_UNREADABLE.to_string()),
    }
}
pub(crate) fn save_grants(app: &App, g: &[Grant]) -> anyhow::Result<()> { app.store.put_kv(KV_GRANTS, &serde_json::to_value(g)?) }
/// The connection a workspace's server may use, if the owner granted it
pub(crate) fn grant_for(app: &App, workspace: &str, server: &str) -> Option<String> { grants(app).into_iter().find(|g| g.workspace == workspace && g.server == server).map(|g| g.url) }

pub(crate) fn valid_workspace(w: &str) -> bool { !w.is_empty() && w.len() <= 64 && w.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false) && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) }

#[derive(Deserialize)]
pub struct SaveBody { #[serde(default)] servers: Vec<Value> }

/// `PUT /agents/api/mcp/workspaces/{ws} {servers}`: the owner's save of a workspace's whole MCP list (the older route,
/// kept for one release). Branded servers get their registration (when the switch is on); the installation's list takes
/// the save first — all of it, or the request fails and nothing is posted —, its grants follow it, and then the workspace
/// is brought to the list (mcpreg.rs): the two never disagree after a save. → the core's answer, with `grants`.
pub async fn save_workspace(State(app): State<Arc<App>>, Path(ws): Path<String>, Json(b): Json<SaveBody>) -> Result<Json<Value>, ApiError> {
    if !valid_workspace(&ws) { return Err(bad(said!("a workspace name takes Latin letters, digits, “-”, “_”, “.”"))) }
    crate::mcpreg::ready(&app)?;
    let on = master_on(&app);
    for s in &b.servers {
        if s.get("brand").and_then(|v| v.as_bool()) != Some(true) { continue }
        let name = s.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !matches!(s.get("transport").and_then(|v| v.as_str()), Some("http") | Some("sse")) { return Err(bad(said!("{name}: connecting under the installation's name is only for http and sse"))) }
        let key = mcpid::normalize(s.get("url").and_then(|v| v.as_str()).unwrap_or(""), Guard::of(&app)).map_err(|e| bad(crate::i18n::Said::of(|| format!("{name}: {}", e.1))))?;
        if on { mcpid::ensure(&app, &key, false).await.map_err(|e| ApiError(e.0, crate::i18n::Said::of(|| format!("{name}: {}", e.1))))?; }
    }
    // not over a laying out of the installation's list in the same workspace; a workspace that cannot take the list (an
    // adapter of before, a damaged list) is told before the list changes
    let lock = crate::mcpreg::ws_lock(&app, &ws); let _one = lock.lock().await;
    crate::mcpreg::held_of(&app, &ws).await.map_err(upstream)?;
    crate::mcpreg::import_saved(&app, &ws, &b.servers).await?;
    let mut v = crate::mcpreg::run_marked(&app, &ws, true).await.map_err(upstream)?.posted.unwrap_or_else(|| json!({}));
    v["grants"] = json!(grants(&app).iter().filter(|g| g.workspace == ws).count());
    Ok(Json(v))
}

/// The switch changed (or a workspace just started): every granted running workspace gets its list laid out again with
/// the switch, so branded servers become the bridge or the plain server — by the installation's list (mcpreg.rs
/// `reconcile`: posted only to an adapter that knows the list, with the platform's entries kept as the workspace has them).
pub(crate) async fn sync_switch(app: &App, only: Option<&str>) {
    let mut done = std::collections::HashSet::new();
    for g in grants(app) {
        if only.map(|w| w != g.workspace).unwrap_or(false) || !done.insert(g.workspace.clone()) { continue }
        let _ = crate::mcpreg::reconcile(app, &g.workspace).await;
    }
}

// ---------- routes ----------

#[derive(Deserialize)]
pub struct UrlBody { url: String, #[serde(default)] address: String }
#[derive(Deserialize)]
pub struct UrlQuery { url: String }

/// `GET /agents/api/mcp/connections` → {brand, on, port, connections: [{url, name, state}]}
pub async fn connections(State(app): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    let keys: Vec<String> = mcpid::list(State(app.clone())).await.0["identities"].as_array().cloned().unwrap_or_default().iter().filter_map(|i| i.get("url").and_then(|u| u.as_str()).map(str::to_string)).collect();
    let mut list = Vec::new();
    for k in keys { list.push(status(&app, &k).await?); }
    Ok(Json(json!({ "brand": mcpid::brand_of(&app), "on": master_on(&app), "port": mcpid::CALLBACK_PORT, "connections": list })))
}
/// `GET /agents/api/mcp/connection?url=` → the connection's state
pub async fn connection(State(app): State<Arc<App>>, Query(q): Query<UrlQuery>) -> Result<Json<Value>, ApiError> {
    let key = mcpid::normalize(&q.url, Guard::of(&app))?;
    Ok(Json(status(&app, &key).await?))
}
/// `POST /agents/api/mcp/connection/signin {url}` → {authorize_url, expires_in}
pub async fn sign_in_start(State(app): State<Arc<App>>, Json(b): Json<UrlBody>) -> Result<Json<Value>, ApiError> { Ok(Json(start(&app, &b.url).await?)) }
/// `POST /agents/api/mcp/connection/finish {url, address}` → the connection's state
pub async fn sign_in_finish(State(app): State<Arc<App>>, Json(b): Json<UrlBody>) -> Result<Json<Value>, ApiError> { Ok(Json(finish(&app, &b.url, &b.address).await?)) }
/// `DELETE /agents/api/mcp/connection/signin?url=` — the started sign-in is forgotten
pub async fn sign_in_cancel(State(app): State<Arc<App>>, Query(q): Query<UrlQuery>) -> Result<StatusCode, ApiError> {
    let key = mcpid::normalize(&q.url, Guard::of(&app))?;
    app.mcp_id.conn.pending.lock().unwrap().remove(&key);
    Ok(StatusCode::NO_CONTENT)
}
/// `POST /agents/api/mcp/connection/signout {url}` → the connection's state, with `revoked`
pub async fn sign_out_route(State(app): State<Arc<App>>, Json(b): Json<UrlBody>) -> Result<Json<Value>, ApiError> { Ok(Json(sign_out(&app, &b.url).await?)) }
/// `GET /agents/api/mcp/grants` → [{workspace, server, url}]
pub async fn grants_list(State(app): State<Arc<App>>) -> Json<Value> { Json(json!(grants(&app))) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcpfake;

    #[test]
    fn pasted_addresses() {
        assert_eq!(code_from("  http://localhost:33418/callback?code=abc&state=s1  ", 33418, "s1").unwrap(), "abc");
        assert_eq!(code_from("http://127.0.0.1:33418/callback?state=s1&code=a%2Fb#frag", 33418, "s1").unwrap(), "a/b");
        assert!(code_from("http://localhost:33418/callback?code=x&state=other", 33418, "s1").unwrap_err().1.now().contains("another sign-in"));
        assert!(code_from("http://localhost:33418/callback?error=access_denied&error_description=The+user+said+no&state=s1", 33418, "s1").unwrap_err().1.now().contains("access_denied: The user said no"));
        for a in ["https://localhost:33418/callback?code=x&state=s1", "http://localhost:33419/callback?code=x&state=s1", "http://evil.example:33418/callback?code=x&state=s1", "http://localhost:33418@evil.example/callback?code=x&state=s1",
                  "http://[::1]:33418/callback?code=x&state=s1", "http://localhost:33418/other?code=x&state=s1", "http://localhost:33418/callback", "http://localhost:33418/callback?state=s1", "javascript:alert(1)", ""] {
            assert!(code_from(a, 33418, "s1").is_err(), "{a:?}");
        }
        assert_eq!(conn_id("https://mcp.atlassian.com/v2/mcp").len(), 24);
    }

    /// The whole sign-in against a fake authorization server and the core's store: the link, the code for a pass kept
    /// only in the core, renewals (single-flight), a refused renewal, the sign-out with revocation.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sign_in_keep_renew_and_sign_out() {
        let w = mcpfake::world().await;
        let app = &w.app; let url = w.mcp_url();
        assert_eq!(status(app, &mcpid::normalize(&url, Guard::of(app)).unwrap()).await.unwrap()["state"], json!("not_registered"));
        let s = start(app, &url).await.unwrap();
        let link = reqwest::Url::parse(s["authorize_url"].as_str().unwrap()).unwrap();
        let q: HashMap<String, String> = link.query_pairs().into_owned().collect();
        assert_eq!(link.path(), "/tenant-7/authorize");
        assert_eq!((q["response_type"].as_str(), q["client_id"].as_str(), q["redirect_uri"].as_str(), q["code_challenge_method"].as_str(), q["resource"].as_str()), ("code", "cid-1", "http://localhost:33418/callback", "S256", url.as_str()));
        assert_eq!(q["scope"], "read:jira-work write:jira-work read:me read:account email offline_access");
        assert_eq!(s["expires_in"], json!(600));
        // the wrong state, a foreign address: nothing is exchanged
        assert!(finish(app, &url, "http://localhost:33418/callback?code=c1&state=nope").await.is_err());
        assert!(finish(app, &url, &format!("http://evil.example:33418/callback?code=c1&state={}", q["state"])).await.is_err());
        assert_eq!(w.up.token_calls(), 0);
        w.up.expect_challenge(&q["code_challenge"]);
        let st = finish(app, &url, &format!("http://localhost:33418/callback?code=c1&state={}", q["state"])).await.unwrap();
        assert_eq!(st["state"], json!("signed_in"));
        let form = w.up.last_token_form();
        assert_eq!((form["grant_type"].as_str(), form["code"].as_str(), form["redirect_uri"].as_str(), form["client_id"].as_str(), form["resource"].as_str()), (Some("authorization_code"), Some("c1"), Some("http://localhost:33418/callback"), Some("cid-1"), Some(url.as_str())));
        assert!(w.up.verifier_ok(), "the code verifier matches the challenge of the link");
        // the pass is in the core's store and nowhere else the service keeps things
        let kept = w.core.secret(&format!("mcp:{}", conn_id(&url)), "token").expect("kept in the core");
        assert!(kept.contains("acc-1") && kept.contains("ref-1"));
        let kv = app.store.get_kv("mcp_identity").unwrap().unwrap().to_string() + &app.store.get_kv("settings").ok().flatten().map(|v| v.to_string()).unwrap_or_default();
        assert!(!kv.contains("acc-1") && !kv.contains("ref-1"), "nothing of the pass beside the client id");
        assert!(!st.to_string().contains("acc-1"), "nor in an answer");
        // the same code again: no pending sign-in any more
        assert!(finish(app, &url, &format!("http://localhost:33418/callback?code=c1&state={}", q["state"])).await.unwrap_err().1.now().contains("has not been started"));
        // the pass about to expire: one renewal for many callers at once (the new pass lives long: a caller that comes after the
        // renewal takes it as it is, and would rightly renew one of a few seconds again)
        assert_eq!(access(app, &url).await.unwrap(), "acc-1");
        app.mcp_id.conn.tokens.lock().unwrap().clear();
        { let t = Tokens { access: "acc-1".into(), refresh: Some("ref-1".into()), expires_at: now() + 5, scope: None }; store_tokens(app, &url, &t).await.unwrap(); }
        let calls = w.up.token_calls();
        let got: Vec<_> = futures_util::future::join_all((0..6).map(|_| access(app, &url))).await;
        assert!(got.iter().all(|r| r.as_deref() == Ok("acc-2")), "{got:?}");
        assert_eq!(w.up.token_calls(), calls + 1, "one renewal for six callers");
        assert_eq!(w.up.last_token_form()["grant_type"], json!("refresh_token"));
        // a 401 after the pass was taken: renew(seen) renews once even though the pass looks fresh
        assert_eq!(renew(app, &url, "acc-2").await.unwrap(), "acc-3");
        assert_eq!(renew(app, &url, "acc-2").await.unwrap(), "acc-3", "a caller that saw the old pass gets the new one without another renewal");
        // the server refuses a renewal: the sign-in is over
        w.up.refuse_refresh(true);
        assert_eq!(renew(app, &url, "acc-3").await, Err(NoPass::NotSignedIn));
        assert_eq!(status(app, &url).await.unwrap()["state"], json!("needs_login"));
        assert!(w.core.secret(&format!("mcp:{}", conn_id(&url)), "token").is_none());
        // sign in again, then out: both tokens are revoked, then forgotten
        w.up.refuse_refresh(false);
        let s = start(app, &url).await.unwrap();
        let q: HashMap<String, String> = reqwest::Url::parse(s["authorize_url"].as_str().unwrap()).unwrap().query_pairs().into_owned().collect();
        w.up.expect_challenge(&q["code_challenge"]);
        finish(app, &url, &format!("http://127.0.0.1:33418/callback?code=c2&state={}", q["state"])).await.unwrap();
        let out = sign_out(app, &url).await.unwrap();
        assert_eq!((out["state"].as_str(), out["revoked"].as_bool()), (Some("needs_login"), Some(true)));
        let revoked = w.up.revoked();
        assert_eq!(revoked.len(), 2); assert!(revoked.iter().any(|f| f["token_type_hint"] == "refresh_token") && revoked.iter().all(|f| f["client_id"] == "cid-1"));
        assert!(w.core.secret(&format!("mcp:{}", conn_id(&url)), "token").is_none());
    }

    fn kept_pass(w: &mcpfake::World, url: &str) -> Option<String> { w.core.secret(&format!("mcp:{}", conn_id(url)), "token") }

    /// Only a definitive refusal of a renewal (400/401 with invalid_grant, invalid_client or unauthorized_client) ends the
    /// sign-in; a busy or broken server, a proxy's page, another error leaves it as it is and the request fails for now.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_a_definitive_refusal_ends_the_sign_in() {
        let w = mcpfake::world().await;
        let (app, url) = (&w.app, w.mcp_url());
        w.sign_in().await;
        let passing = [
            (503, "application/json", r#"{"error":"temporarily_unavailable"}"#),
            (500, "application/json", r#"{"error":"server_error","error_description":"try later"}"#),
            (429, "text/plain", "slow down"),
            (403, "text/html", "<html><body>Forbidden by the front proxy</body></html>"),
            (401, "text/html", "<html><body>Sign in to the proxy</body></html>"),
            (400, "application/json", r#"{"error":"invalid_request"}"#),
            (400, "text/html", "<html>Bad Request</html>"),
            (502, "application/json", r#"{"error":"invalid_grant"}"#),
            (200, "text/html", "<html>maintenance</html>"),
        ];
        for (code, ctype, body) in passing {
            w.up.answer_refresh(Some((code, ctype, body)));
            assert!(matches!(renew(app, &url, "acc-1").await, Err(NoPass::Unavailable(_))), "{code} {body}");
            assert_eq!(status(app, &url).await.unwrap()["state"], json!("signed_in"), "{code} {body}");
            assert!(kept_pass(&w, &url).unwrap().contains("ref-1"), "the pass stays in the core: {code} {body}");
        }
        // the server is back: the same renewal token works
        w.up.answer_refresh(None);
        assert_eq!(renew(app, &url, "acc-1").await.unwrap(), "acc-2");
        assert_eq!(w.up.last_token_form()["refresh_token"], json!("ref-1"));
        let mut seen = "acc-2".to_string();
        for (code, err) in [(400, "invalid_grant"), (401, "invalid_client"), (400, "unauthorized_client"), (403, "invalid_grant")] {
            let body = json!({ "error": err, "error_description": "no" }).to_string();
            w.up.answer_refresh(Some((code, "application/json", &body)));
            assert_eq!(renew(app, &url, &seen).await, Err(NoPass::NotSignedIn), "{code} {err}");
            assert_eq!(status(app, &url).await.unwrap()["state"], json!("needs_login"));
            assert!(kept_pass(&w, &url).is_none(), "{code} {err}");
            w.up.answer_refresh(None);
            w.sign_in().await;
            seen = access(app, &url).await.unwrap();
        }
    }

    /// Registrations that do not read are not "none": a renewal fails for now and the sign-in stays in the core's store — taken for one of a
    /// program nobody registered, it would be erased —, its state is said as unavailable, and once the record reads it is renewed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreadable_registrations_end_no_sign_in() {
        let w = mcpfake::world().await;
        let (app, url) = (&w.app, w.mcp_url());
        w.sign_in().await;
        let good = app.store.kv_text("mcp_identity").unwrap();
        app.store.put_text("mcp_identity", "{\"https://mcp");
        assert!(matches!(renew(app, &url, "acc-1").await, Err(NoPass::Unavailable(w)) if w.contains("cannot be read")));
        assert!(kept_pass(&w, &url).unwrap().contains("ref-1"), "the pass stays in the core");
        assert_eq!(status(app, &url).await.unwrap()["state"], json!("unavailable"));
        app.store.put_text("mcp_identity", &good);
        assert_eq!(renew(app, &url, "acc-1").await.unwrap(), "acc-2");
        assert_eq!(status(app, &url).await.unwrap()["state"], json!("signed_in"));
    }

    /// The server rotates the renewal token and the core cannot take the new pair right now: the new pass is the one in
    /// use at once, lives in the service, and reaches the core on a later use; the old pair never comes back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_renewed_pass_lives_until_the_core_takes_it() {
        let w = mcpfake::world().await;
        let (app, url) = (&w.app, w.mcp_url());
        w.sign_in().await;
        w.core.fail_puts(1);
        assert_eq!(renew(app, &url, "acc-1").await.unwrap(), "acc-2", "the request goes on with the new pass");
        assert!(kept_pass(&w, &url).unwrap().contains("ref-1"), "the core did not take it");
        let gets = w.core.gets();
        assert_eq!(access(app, &url).await.unwrap(), "acc-2");
        assert_eq!(w.core.gets(), gets, "the old pair is not read back over the new one");
        // a later use, after the retry interval: stored now
        tokio::time::sleep(STORE_RETRY + Duration::from_millis(50)).await;
        assert_eq!(access(app, &url).await.unwrap(), "acc-2");
        let kept = kept_pass(&w, &url).unwrap();
        assert!(kept.contains("acc-2") && kept.contains("ref-2"), "{}", kept.len());
        // and the next renewal uses the rotated token
        assert_eq!(renew(app, &url, "acc-2").await.unwrap(), "acc-3");
        assert_eq!(w.up.last_token_form()["refresh_token"], json!("ref-2"));
        // the core down for longer, then a sign-out: the unsaved pass is not stored after it
        w.core.fail_puts(100);
        assert_eq!(renew(app, &url, "acc-3").await.unwrap(), "acc-4");
        sign_out(app, &url).await.unwrap();
        w.core.fail_puts(0);
        tokio::time::sleep(STORE_RETRY + Duration::from_millis(50)).await;
        assert_eq!(access(app, &url).await, Err(NoPass::NotSignedIn));
        assert!(kept_pass(&w, &url).is_none());
    }

    /// "No pass" is not remembered: a pass that appears in the core is seen at once. A sign-out takes effect at once even
    /// when the core does not confirm the erasure, and the erasure is made later.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn absence_is_asked_again_and_a_sign_out_holds() {
        let w = mcpfake::world().await;
        let (app, url) = (&w.app, w.mcp_url());
        w.sign_in().await;
        sign_out(app, &url).await.unwrap();
        assert_eq!(status(app, &url).await.unwrap()["state"], json!("needs_login"));
        let t = Tokens { access: "acc-77".into(), refresh: Some("ref-77".into()), expires_at: now() + 3600, scope: None };
        w.core.put_secret(&format!("mcp:{}", conn_id(&url)), "token", &serde_json::to_string(&t).unwrap());
        assert_eq!(status(app, &url).await.unwrap()["state"], json!("signed_in"), "seen without a restart");
        assert_eq!(access(app, &url).await.unwrap(), "acc-77");
        // the core does not confirm the erasure: signed out here at once all the same
        w.core.fail_deletes(1);
        sign_out(app, &url).await.unwrap();
        assert!(kept_pass(&w, &url).is_some(), "the core still has it");
        assert_eq!(access(app, &url).await, Err(NoPass::NotSignedIn));
        assert_eq!(status(app, &url).await.unwrap()["state"], json!("needs_login"));
        tokio::time::sleep(STORE_RETRY + Duration::from_millis(50)).await;
        assert_eq!(access(app, &url).await, Err(NoPass::NotSignedIn));
        assert!(kept_pass(&w, &url).is_none(), "erased on a later use");
        // a pass never printed
        assert!(!format!("{t:?}").contains("acc-77") && !format!("{t:?}").contains("ref-77"));
        assert!(!format!("{:?}", Pending { state: "st-1".into(), verifier: "ver-1".into(), created: Instant::now() }).contains("ver-1"));
    }

    /// A started sign-in expires; the installation's name changed while signed out — the next sign-in registers anew.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_name_changes_with_the_next_sign_in() {
        let w = mcpfake::world().await;
        let app = &w.app; let url = w.mcp_url();
        start(app, &url).await.unwrap();
        app.mcp_id.conn.pending.lock().unwrap().get_mut(&url).unwrap().created = Instant::now() - PENDING_TTL - Duration::from_secs(1);
        assert!(finish(app, &url, "http://localhost:33418/callback?code=c&state=x").await.unwrap_err().1.now().contains("out of date"));
        let mut s = crate::api::settings_value(app); s["brand"] = json!("Orbit Lab"); app.store.put_kv("settings", &s).unwrap();
        start(app, &url).await.unwrap();
        assert_eq!(mcpid::kept(app, &url).unwrap().unwrap().name, "Orbit Lab");
        assert_eq!(w.up.registrations(), vec!["AgentVerse OS", "Orbit Lab"]);
    }

    /// The owner's save of a workspace list: grants become exactly its branded servers; the list goes on with the switch.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saving_a_workspace_grants_its_branded_servers_only() {
        let w = mcpfake::world().await;
        let api = w.serve().await; let url = w.mcp_url();
        let put = |ws: &str, servers: Value| { let c = reqwest::Client::new(); let u = format!("{api}/mcp/workspaces/{ws}"); async move { let r = c.put(u).json(&json!({ "servers": servers })).send().await.unwrap(); (r.status().as_u16(), r.json::<Value>().await.unwrap_or(Value::Null)) } };
        let jira = json!({ "name": "atlassian", "transport": "http", "url": url, "brand": true });
        let (st, v) = put("orbit-api", json!([jira, { "name": "ctx", "transport": "http", "url": "https://mcp.context7.example/mcp" }])).await;
        assert_eq!((st, v["grants"].as_u64()), (200, Some(1)), "{v}");
        assert_eq!(grant_for(&w.app, "orbit-api", "atlassian").as_deref(), Some(url.as_str()));
        assert!(grant_for(&w.app, "orbit-api", "ctx").is_none() && grant_for(&w.app, "lumen-web", "atlassian").is_none());
        let saved = w.core.saved("orbit-api").unwrap();
        assert_eq!((saved["bridge"].as_bool(), saved["servers"].as_array().map(|a| a.len())), (Some(true), Some(2)));
        assert_eq!(w.up.registrations().len(), 1, "registered once");
        // removed from the list: the grant goes with it; other workspaces keep theirs
        put("lumen-web", json!([jira])).await;
        put("orbit-api", json!([])).await;
        assert!(grant_for(&w.app, "orbit-api", "atlassian").is_none() && grant_for(&w.app, "lumen-web", "atlassian").is_some());
        // refusals: a query in the address, a branded stdio server, a bad workspace name
        let (st, v) = put("orbit-api", json!([{ "name": "a", "transport": "http", "url": format!("{url}?key=1"), "brand": true }])).await; assert!(st == 400 && v["error"].as_str().unwrap().contains("with parameters"), "{v}");
        let (st, _) = put("orbit-api", json!([{ "name": "a", "transport": "stdio", "command": "x", "brand": true }])).await; assert_eq!(st, 400);
        for bad in ["-orbit", "orbit%20api", "a%2Fb"] { let (st, _) = put(bad, json!([])).await; assert_eq!(st, 400, "{bad}"); }
        // the switch off: the list goes on with it, nothing is registered
        let mut s = crate::api::settings_value(&w.app); s[SETTING] = json!(false); w.app.store.put_kv("settings", &s).unwrap();
        put("orbit-api", json!([{ "name": "lin", "transport": "http", "url": "https://mcp.linear.example/mcp", "brand": true }])).await;
        assert_eq!(w.core.saved("orbit-api").unwrap()["bridge"], json!(false));
        assert_eq!(w.up.registrations().len(), 1);
    }
}
