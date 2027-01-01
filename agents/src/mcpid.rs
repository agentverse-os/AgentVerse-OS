//! Our identity at an MCP server. An external service signs an agent's actions with the name of the program that got the
//! pass from the person. Here the installation registers itself at the server's authorization server once (dynamic client
//! registration, RFC 7591) under its own name (the `brand` setting, "AgentVerse OS" by default) and keeps the client id with
//! what the sign-in needs (mcpconn.rs): the authorization and token endpoints, the revocation endpoint if there is one, the
//! scopes the server lists. One record per server URL serves the whole installation.
//!
//! This makes the service fetch addresses on a caller's word, and everybody inside the perimeter can call the API. So
//! every hop — the MCP URL, the resource metadata, the authorization server's metadata, the registration and token
//! endpoints — has to be https and resolve to public addresses only; a request goes to the very addresses that were checked
//! (no proxy, no second lookup), a redirect is checked the same way before it is followed (and a request that carries a code
//! or a token is never redirected), bodies and times are bounded, and of a server's answer only a short reason ever comes
//! back. The metadata is bound to the server: the resource metadata must name this very URL (RFC 9728 §3.3) and the
//! authorization server's metadata its own issuer (RFC 8414 §3.3) — otherwise a hostile "MCP server" could point at a real
//! authorization server and have a token for someone else sent to it.
use crate::simplechat::{public_addrs, Refused};
use crate::{ApiError, App};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The port of the redirect address `http://localhost:33418/callback` in the registration. Nothing listens on it anywhere:
/// after the consent the browser shows a connection error, and the owner copies the address it ended on into the app.
pub const CALLBACK_PORT: u16 = 33418;
pub const DEFAULT_BRAND: &str = "AgentVerse OS";
/// What `discover` says of a server that answers without a sign-in: there is nothing to sign in to — neither as the
/// installation nor as an engine (the installation's list saves such a server with no sign-in, mcpreg.rs)
pub(crate) const OPEN: crate::i18n::Text = text!("lets in without a sign-in");
const KV: &str = "mcp_identity";
/// Metadata documents, registration and token answers are a few kilobytes; anything bigger is not what we asked for.
const BODY_MAX: usize = 64 * 1024;
pub(crate) const HOP_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_REDIRECTS: usize = 3;
const BRAND_MAX: usize = 40;
const REASON_MAX: usize = 200;
/// A new registration on request at most this often per server: every one is a program under the installation's name
const RENEW_EVERY: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub struct IdState {
    /// One registration at a time per server: two quick clicks must not register the program twice; other servers do not
    /// wait for this one
    locks: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// When a server's registration was last renewed on request
    renewed: std::sync::Mutex<HashMap<String, Instant>>,
    /// The installation's sign-ins and the grants (mcpconn.rs)
    pub(crate) conn: crate::mcpconn::ConnState,
    /// The relays of the workspaces' bridges (mcprelay.rs)
    pub(crate) relay: crate::mcprelay::RelayState,
    /// The installation's list of servers: its locks, what came of laying it out, the last checks (mcpreg.rs)
    pub(crate) reg: crate::mcpreg::RegState,
    /// Tests only: lets the in-process fakes on 127.0.0.1 through the guard over plain http. Nothing a request carries can
    /// set it, and the field does not exist outside test builds.
    #[cfg(test)]
    pub loopback: std::sync::atomic::AtomicBool,
}

/// The installation's registration at one MCP server. No secret in it: tokens live in the core's store (mcpconn.rs).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Identity {
    /// The MCP server URL — origin and path, the key of the record and the only address a token is ever sent to
    pub url: String,
    pub client_id: String,
    pub port: u16,
    /// The authorization server the resource metadata named
    pub issuer: String,
    pub registered_at: u64,
    /// The name the program was registered under. A changed `brand` does not touch it: the connection keeps working under
    /// this name until the owner signs out and in again (the next sign-in registers under the new name)
    pub name: String,
    #[serde(default)] pub authorization_endpoint: String,
    #[serde(default)] pub token_endpoint: String,
    #[serde(default)] pub revocation_endpoint: Option<String>,
    /// What the sign-in asks for: every scope the server lists, as Claude Code does (Atlassian refuses a narrower request)
    #[serde(default)] pub scopes: Vec<String>,
}

/// The one address the program registers to come back to (the owner may paste the `127.0.0.1` form of it — the same port)
pub fn redirect_uri(port: u16) -> String { format!("http://localhost:{port}/callback") }

/// The installation's name: the `brand` setting, or the product's name when it is not set.
pub fn brand_of(app: &App) -> String {
    crate::api::settings_value(app).get("brand").and_then(|b| b.as_str()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_BRAND).to_string()
}

/// The `brand` setting as it may be stored: short plain text that a service shows next to a person's name. `None` — back
/// to the default name.
pub fn clean_brand(v: &Value) -> Result<Option<String>, String> {
    let words = t!("the installation's name takes up to 40 characters — letters, digits, spaces and . - _ & + ' ( ) ! , :");
    if v.is_null() { return Ok(None) }
    let s = v.as_str().ok_or_else(|| words.to_string())?;
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() { return Ok(None) }
    if s.chars().count() > BRAND_MAX || !s.chars().all(|c| c.is_alphanumeric() || " .-_&+'()!,:".contains(c)) { return Err(words.to_string()) }
    Ok(Some(s))
}

pub(crate) fn bad(t: impl Into<crate::i18n::Said>) -> ApiError { ApiError(StatusCode::BAD_REQUEST, t.into()) }
pub(crate) fn upstream(t: impl Into<crate::i18n::Said>) -> ApiError { ApiError(StatusCode::BAD_GATEWAY, t.into()) }
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

// ---------- the guard ----------

#[derive(Clone, Copy)]
pub(crate) struct Guard { loopback: bool }
impl Guard {
    #[cfg(not(test))]
    pub(crate) fn of(_: &App) -> Self { Guard { loopback: false } }
    #[cfg(test)]
    pub(crate) fn of(app: &App) -> Self { Guard { loopback: app.mcp_id.loopback.load(std::sync::atomic::Ordering::Relaxed) } }
}

/// The host of a URL for a message: never its path or query (a server URL may carry a key in it).
pub(crate) fn host_of(u: &reqwest::Url) -> String { match u.port() { Some(p) => format!("{}:{p}", u.host_str().unwrap_or("")), None => u.host_str().unwrap_or("").to_string() } }

/// Check one hop and resolve it: https only, no user name in the address, every address of the host public. Returns the
/// URL and the addresses the request is pinned to.
pub(crate) async fn target(raw: &str, g: Guard) -> Result<(reqwest::Url, Vec<SocketAddr>), ApiError> {
    let u = reqwest::Url::parse(raw.trim()).map_err(|_| bad(said!("the address is not understood")))?;
    if !u.username().is_empty() || u.password().is_some() { return Err(bad(said!("an address with a user name or a password is not accepted"))) }
    if g.loopback && u.scheme() == "http" && u.host_str() == Some("127.0.0.1") { let port = u.port().unwrap_or(80); return Ok((u, vec![SocketAddr::from(([127, 0, 0, 1], port))])) }
    if u.scheme() != "https" { return Err(bad(said!("only https addresses, and this is {}://{}", u.scheme(), host_of(&u)))) }
    match public_addrs(&u).await {
        Ok(addrs) => Ok((u, addrs)),
        Err(Refused::Inside) => Err(bad(said!("{} is an address inside the network; the service goes only to public addresses", host_of(&u)))),
        Err(Refused::NotFound(_)) => Err(upstream(said!("server {} not found (name service)", host_of(&u)))),
    }
}

/// A client for one checked target: pinned to its addresses, no proxy, no redirects of its own.
pub(crate) fn pinned_client(u: &reqwest::Url, addrs: &[SocketAddr], timeout: Duration) -> Result<reqwest::Client, ApiError> {
    let name = u.host_str().unwrap_or("").to_string();
    let mut b = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().timeout(timeout).connect_timeout(Duration::from_secs(5)).user_agent(concat!("AgentVerse-OS/", env!("CARGO_PKG_VERSION")));
    if name.trim_matches(['[', ']']).parse::<IpAddr>().is_err() { b = b.resolve_to_addrs(&name, addrs); }
    b.build().map_err(|e| upstream(said!("HTTP client: {e}")))
}

pub(crate) struct Got { pub status: u16, pub headers: reqwest::header::HeaderMap, pub body: Vec<u8> }

/// What a request carries
pub(crate) enum Payload<'a> { None, Json(&'a Value), Form(&'a [(&'a str, &'a str)]) }

/// One request along checked hops. `follow` — a redirect is checked like the first address and then followed (up to
/// three); without it a redirect is an error (a request carrying a code or a token is never redirected). `read` — the body
/// is read, up to BODY_MAX (the probe of the MCP URL does not read: a server that lets us in may answer with an endless
/// event stream).
pub(crate) async fn fetch(method: reqwest::Method, raw: &str, body: Payload<'_>, accept: &str, follow: bool, read: bool, g: Guard) -> Result<Got, ApiError> {
    let mut t = target(raw, g).await?;
    let mut hops = 0;
    loop {
        let (u, addrs) = &t;
        let host = host_of(u);
        let client = pinned_client(u, addrs, HOP_TIMEOUT)?;
        let mut req = client.request(method.clone(), u.clone()).header("Accept", accept);
        match &body { Payload::None => {}, Payload::Json(j) => { req = req.json(j); } Payload::Form(f) => { req = req.form(f); } }
        let resp = req.send().await.map_err(|e| upstream(if e.is_timeout() { said!("the server {host} did not answer within {} s", HOP_TIMEOUT.as_secs()) } else { said!("the server {host} is unavailable") }))?;
        if resp.status().is_redirection() {
            if !follow { return Err(upstream(said!("{host} redirects the request — the redirect is not followed"))) }
            hops += 1;
            if hops > MAX_REDIRECTS { return Err(upstream(said!("{host}: too many redirects"))) }
            let next = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).and_then(|l| u.join(l).ok()).ok_or_else(|| upstream(said!("{host}: a redirect without an address")))?;
            t = target(next.as_str(), g).await?;
            continue;
        }
        let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
        let mut buf = Vec::new();
        if read {
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let c = chunk.map_err(|_| upstream(said!("the server {host} broke off its answer")))?;
                buf.extend_from_slice(&c);
                if buf.len() > BODY_MAX { return Err(upstream(said!("{host}: the answer is over {} KB — it is not parsed", BODY_MAX / 1024))) }
            }
        }
        return Ok(Got { status, headers, body: buf });
    }
}

/// A JSON object from a GET, or nothing (not there, not JSON). A refusal of the guard is an error, not "nothing".
async fn get_json(url: &str, g: Guard) -> Result<Option<Value>, ApiError> {
    let got = fetch(reqwest::Method::GET, url, Payload::None, "application/json", true, true, g).await?;
    if got.status != 200 { return Ok(None) }
    Ok(serde_json::from_slice::<Value>(&got.body).ok().filter(|v| v.is_object()))
}

/// `resource_metadata` of a `WWW-Authenticate: Bearer …` challenge (RFC 9728 §5.1), quoted or not.
pub(crate) fn resource_metadata(h: &str) -> Option<String> {
    let low = h.to_ascii_lowercase();
    let i = low.find("resource_metadata=")? + "resource_metadata=".len();
    let rest = &h[i..];
    let v = if let Some(q) = rest.strip_prefix('"') { q.split('"').next()? } else { rest.split([',', ' ']).next()? };
    Some(v.trim().to_string()).filter(|s| !s.is_empty())
}

/// A server's words, safe to show: one line, no control characters, at most REASON_MAX characters.
pub(crate) fn short(text: &str) -> String {
    let one: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > REASON_MAX { format!("{}…", one.chars().take(REASON_MAX).collect::<String>()) } else { one }
}

/// The reason of a refusal: the OAuth `error_description` / `error` fields, never the body itself.
pub(crate) fn reason(got: &Got) -> String {
    let v: Value = serde_json::from_slice(&got.body).unwrap_or(Value::Null);
    let pick = |k: &str| v.get(k).and_then(|x| x.as_str()).map(short).filter(|s| !s.is_empty());
    match (pick("error"), pick("error_description")) {
        (Some(e), Some(d)) => short(&format!("{e}: {d}")),
        (None, Some(d)) | (Some(d), None) => d,
        (None, None) => format!("HTTP {}", got.status),
    }
}

/// The places the metadata of an authorization server is looked for (RFC 8414 §3: the well-known name goes between the
/// host and the issuer's path; the appended form and OpenID Connect discovery are what servers also use).
fn as_metadata_urls(issuer: &reqwest::Url) -> Vec<String> {
    let origin = format!("{}://{}", issuer.scheme(), host_of(issuer));
    let path = issuer.path().trim_end_matches('/');
    let mut v = Vec::new();
    for name in ["oauth-authorization-server", "openid-configuration"] {
        v.push(format!("{origin}/.well-known/{name}{path}"));
        v.push(format!("{origin}{path}/.well-known/{name}"));
    }
    v.dedup();
    v
}

/// Two addresses are the same resource: scheme, host, port and path (a trailing "/" aside), and no query on either.
pub(crate) fn same_resource(a: &str, b: &str) -> bool {
    match (reqwest::Url::parse(a.trim()), reqwest::Url::parse(b.trim())) {
        (Ok(x), Ok(y)) => x.scheme() == y.scheme() && x.host_str() == y.host_str() && x.port_or_known_default() == y.port_or_known_default() && x.path().trim_end_matches('/') == y.path().trim_end_matches('/') && x.query() == y.query(),
        _ => false,
    }
}

pub(crate) struct Found { pub issuer: String, pub registration: String, pub authorization_endpoint: String, pub token_endpoint: String, pub revocation_endpoint: Option<String>, pub scopes: Vec<String> }

/// How the server's sign-in is arranged (the MCP authorization spec): an unauthenticated request answers 401 with the
/// address of the resource metadata; that names the authorization server; its metadata names the endpoints. Both
/// documents must be about this server and this issuer.
async fn discover(mcp: &reqwest::Url, brand: &str, g: Guard) -> Result<Found, ApiError> {
    let host = host_of(mcp);
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": brand, "version": crate::VERSION } } });
    let probe = fetch(reqwest::Method::POST, mcp.as_str(), Payload::Json(&init), "application/json, text/event-stream", true, false, g).await?;
    let named = if probe.status == 401 { probe.headers.get_all(reqwest::header::WWW_AUTHENTICATE).iter().filter_map(|v| v.to_str().ok()).find_map(resource_metadata) } else { None };
    if (200..300).contains(&probe.status) { return Err(upstream(said!("{host} {OPEN} — there is no need to sign in to it"))) }
    let mut meta = None;
    // the address the server named first: whatever is wrong with it (inside the network, a redirect inside) is an error
    if let Some(u) = &named { meta = get_json(u, g).await?.filter(|v| v.get("authorization_servers").is_some()); }
    // the well-known places on the MCP server's own origin (RFC 9728 §3), when it named none or that one was empty
    if meta.is_none() {
        let origin = format!("{}://{host}", mcp.scheme());
        let path = mcp.path().trim_end_matches('/');
        let mut places = vec![format!("{origin}/.well-known/oauth-protected-resource")];
        if !path.is_empty() { places.insert(0, format!("{origin}/.well-known/oauth-protected-resource{path}")); }
        for p in places { if let Some(v) = get_json(&p, g).await?.filter(|v| v.get("authorization_servers").is_some()) { meta = Some(v); break } }
    }
    let Some(meta) = meta else {
        return Err(upstream(if probe.status == 401 { said!("the server {host} has no OAuth: it does not say where the data about the protected resource is") } else { said!("{host} does not look like an MCP server with an OAuth sign-in: HTTP {}", probe.status) }));
    };
    // RFC 9728 §3.3: the document is about this very resource, or it is not used
    let resource = meta.get("resource").and_then(|r| r.as_str()).unwrap_or("");
    if !same_resource(resource, mcp.as_str()) { return Err(upstream(said!("the data about the resource {host} is issued for another address — the server is not connected"))) }
    let issuer = meta.get("authorization_servers").and_then(|a| a.as_array()).and_then(|a| a.iter().find_map(|x| x.as_str())).map(str::trim).filter(|s| !s.is_empty())
        .ok_or_else(|| upstream(said!("the server {host} has no OAuth: the data about the resource names no sign-in server")))?.to_string();
    let issuer_url = target(&issuer, g).await?.0;
    let mut asm = None;
    for place in as_metadata_urls(&issuer_url) { if let Some(v) = get_json(&place, g).await? { asm = Some(v); break } }
    let asm = asm.ok_or_else(|| upstream(said!("the sign-in server {} does not give the data about itself (oauth-authorization-server)", host_of(&issuer_url))))?;
    // RFC 8414 §3.3: the metadata names the issuer it was fetched for
    if asm.get("issuer").and_then(|i| i.as_str()).map(|i| i.trim_end_matches('/') != issuer.trim_end_matches('/')).unwrap_or(true) {
        return Err(upstream(said!("the data of the sign-in server {} is issued for another issuer — the server is not connected", host_of(&issuer_url))));
    }
    let ep = |k: &str| asm.get(k).and_then(|r| r.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let Some(registration) = ep("registration_endpoint") else {
        let card = asm.get("client_id_metadata_document_supported").and_then(|b| b.as_bool()) == Some(true);
        return Err(upstream(said!("the sign-in server {} does not register programs on the fly (there is no registration_endpoint){}", host_of(&issuer_url), if card { said!(" — it takes only the “card” of a program at a public address, which the installation does not have yet") } else { Default::default() })));
    };
    let authorization_endpoint = ep("authorization_endpoint").ok_or_else(|| upstream(said!("the sign-in server {} did not name the sign-in address (authorization_endpoint)", host_of(&issuer_url))))?;
    let token_endpoint = ep("token_endpoint").ok_or_else(|| upstream(said!("the sign-in server {} did not name the address that gives the pass (token_endpoint)", host_of(&issuer_url))))?;
    // the browser opens the sign-in address: it must at least be https; the token endpoint goes through the guard on use
    if !authorization_endpoint.starts_with("https://") && !g.loopback { return Err(upstream(said!("the sign-in address of the server {} is not https", host_of(&issuer_url)))) }
    let list = |v: &Value| -> Vec<String> { v.get("scopes_supported").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).filter(|x| !x.is_empty() && x.len() <= 200 && !x.contains(char::is_whitespace)).collect()).unwrap_or_default() };
    let (from_resource, from_as) = (list(&meta), list(&asm));
    let mut scopes = if from_resource.is_empty() { from_as.clone() } else { from_resource };
    // the right to renew the pass: asked for whenever the server knows it (Atlassian refuses a sign-in without it)
    if from_as.iter().any(|s| s == "offline_access") && !scopes.iter().any(|s| s == "offline_access") { scopes.push("offline_access".into()); }
    scopes.truncate(200);
    Ok(Found { issuer, registration, authorization_endpoint, token_endpoint, revocation_endpoint: ep("revocation_endpoint"), scopes })
}

/// Register the program (RFC 7591) and return its client id: a native public client with one loopback return address,
/// the refresh grant (the service renews the pass) and `scope` — exactly what the sign-in will ask for (a registration
/// narrower than the sign-in made Atlassian refuse it). The secret some servers return is not kept: the sign-in is a
/// public client with PKCE.
async fn register(endpoint: &str, brand: &str, scopes: &[String], g: Guard) -> Result<String, ApiError> {
    let mut body = json!({ "client_name": brand, "redirect_uris": [redirect_uri(CALLBACK_PORT)], "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": "none", "application_type": "native" });
    if !scopes.is_empty() { body["scope"] = json!(scopes.join(" ")); }
    let got = fetch(reqwest::Method::POST, endpoint, Payload::Json(&body), "application/json", false, true, g).await?;
    if !(200..300).contains(&got.status) { return Err(upstream(said!("the server refused the registration: {}", reason(&got)))) }
    let v: Value = serde_json::from_slice(&got.body).map_err(|_| upstream(said!("the server's answer to the registration is not JSON")))?;
    let id = v.get("client_id").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| upstream(said!("the server gave no client number (client_id)")))?;
    if id.len() > 256 || id.starts_with('-') || !id.chars().all(|c| c.is_ascii_graphic() && !"'\"\\`".contains(c)) { return Err(upstream(said!("the client number from the server does not look like one — it is not saved"))) }
    Ok(id.to_string())
}

/// The records, strictly: the sign-ins hang on them — one lost is a sign-in that can be neither renewed nor revoked.
fn load(app: &App) -> anyhow::Result<BTreeMap<String, Identity>> { Ok(app.store.read_kv(KV)?.unwrap_or_default()) }
fn save(app: &App, all: &BTreeMap<String, Identity>) -> anyhow::Result<()> { app.store.put_kv(KV, &serde_json::to_value(all).unwrap_or(json!({}))) }

/// A server URL as a record's key: https (plain http to 127.0.0.1 only for the tests' fakes), origin and path; a query is
/// refused (it may carry a key, and the record is listed), the fragment dropped.
pub(crate) fn normalize(url: &str, g: Guard) -> Result<String, ApiError> {
    let mut u = reqwest::Url::parse(url.trim()).map_err(|_| bad(said!("the server's address is not understood")))?;
    u.set_fragment(None);
    if u.scheme() != "https" && !(g.loopback && u.scheme() == "http") { return Err(bad(said!("only an https server can be connected under the installation's name, and this is {}://{}", u.scheme(), host_of(&u)))) }
    if u.query().is_some() { return Err(bad(said!("a server address with parameters after “?” is not connected under the installation's name — remove them"))) }
    if !u.username().is_empty() || u.password().is_some() { return Err(bad(said!("an address with a user name or a password is not accepted"))) }
    Ok(u.to_string())
}

/// The kept record of a server, if any (no network). An error — the records do not read: that is not "none".
pub(crate) fn kept(app: &App, key: &str) -> anyhow::Result<Option<Identity>> { Ok(load(app)?.remove(key)) }
/// Forget a record (the connection is signed out and its registration is to be made anew)
pub(crate) fn forget(app: &App, key: &str) -> anyhow::Result<()> { let mut all = load(app)?; if all.remove(key).is_some() { save(app, &all)?; } Ok(()) }

/// The record for an MCP server: the kept one, or a new registration when there is none or `renew` asks for it (at most
/// once an hour per server). A changed installation name does not re-register here: see `Identity::name`.
pub(crate) async fn ensure(app: &App, url: &str, renew: bool) -> Result<(Identity, bool), ApiError> {
    let g = Guard::of(app);
    let key = normalize(url, g)?;
    // (read for a renewal too: a program must not be registered at the server and then not be written down)
    if let Some(r) = kept(app, &key)?.filter(|_| !renew) { return Ok((r, true)) }
    let lock = app.mcp_id.locks.lock().unwrap().entry(key.clone()).or_default().clone();
    let _one = lock.lock().await;
    // whoever held the lock may have registered meanwhile
    if let Some(r) = kept(app, &key)?.filter(|_| !renew) { return Ok((r, true)) }
    if renew {
        let mut last = app.mcp_id.renewed.lock().unwrap();
        if last.get(&key).map(|t| t.elapsed() < RENEW_EVERY).unwrap_or(false) { return Err(bad(said!("a new registration with this server can be asked for once an hour at most"))) }
        last.insert(key.clone(), Instant::now());
    }
    let u = reqwest::Url::parse(&key).map_err(|_| bad(said!("the server's address is not understood")))?;
    let brand = brand_of(app);
    let (found, client_id) = tokio::time::timeout(TOTAL_TIMEOUT, async {
        let f = discover(&u, &brand, g).await?;
        let id = register(&f.registration, &brand, &f.scopes, g).await?;
        Ok::<_, ApiError>((f, id))
    }).await.map_err(|_| upstream(said!("the server {} takes too long to answer — try again", host_of(&u))))??;
    let rec = Identity { url: key.clone(), client_id, port: CALLBACK_PORT, issuer: found.issuer, registered_at: now(), name: brand, authorization_endpoint: found.authorization_endpoint, token_endpoint: found.token_endpoint, revocation_endpoint: found.revocation_endpoint, scopes: found.scopes };
    let mut all = load(app)?;
    all.insert(key, rec.clone());
    save(app, &all)?;
    tracing::info!("MCP: the program “{}” is registered with {}", rec.name, host_of(&u));
    Ok((rec, false))
}

#[derive(Deserialize)]
pub struct IdBody { pub url: String, #[serde(default)] pub renew: bool }

/// `POST /agents/api/mcp/identity {url, renew?}` → {url, client_id, port, issuer, registered_at, name, …, reused}.
pub async fn create(State(app): State<Arc<App>>, Json(b): Json<IdBody>) -> Result<Json<Value>, ApiError> {
    let (rec, reused) = ensure(&app, &b.url, b.renew).await?;
    let mut v = serde_json::to_value(&rec).unwrap_or(json!({}));
    v["reused"] = json!(reused);
    Ok(Json(v))
}

/// `GET /agents/api/mcp/identity` → {brand, port, identities: […]}.
pub async fn list(State(app): State<Arc<App>>) -> Json<Value> {
    Json(json!({ "brand": brand_of(&app), "port": CALLBACK_PORT, "identities": load(&app).unwrap_or_default().into_values().collect::<Vec<_>>() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State as St;
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[test]
    fn challenges_reasons_and_names() {
        assert_eq!(resource_metadata(r#"Bearer realm="mcp", resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource/v2/mcp", error="invalid_token""#).as_deref(), Some("https://mcp.example.com/.well-known/oauth-protected-resource/v2/mcp"));
        assert_eq!(resource_metadata("Bearer Resource_Metadata=https://a.example/m, realm=x").as_deref(), Some("https://a.example/m"));
        assert_eq!(resource_metadata(r#"Bearer realm="mcp""#), None);
        let long = "x".repeat(900);
        assert!(short(&format!("line one\nline two\t{long}")).starts_with("line one line two x") && short(&long).chars().count() == REASON_MAX + 1);
        let iss = reqwest::Url::parse("https://auth.example.com/tenant-7/").unwrap();
        assert_eq!(as_metadata_urls(&iss), vec!["https://auth.example.com/.well-known/oauth-authorization-server/tenant-7", "https://auth.example.com/tenant-7/.well-known/oauth-authorization-server", "https://auth.example.com/.well-known/openid-configuration/tenant-7", "https://auth.example.com/tenant-7/.well-known/openid-configuration"]);
        assert_eq!(as_metadata_urls(&reqwest::Url::parse("https://auth.example.com").unwrap()).len(), 2);
        assert_eq!(clean_brand(&json!("  Orbit   Lab ")), Ok(Some("Orbit Lab".into())));
        assert_eq!(clean_brand(&json!("")), Ok(None)); assert_eq!(clean_brand(&Value::Null), Ok(None)); assert_eq!(clean_brand(&json!("Élan & Co.")), Ok(Some("Élan & Co.".into())));
        for b in [json!("<script>"), json!("a".repeat(41)), json!("evil\"name"), json!("https://x.example/"), json!(7), json!("tab\tx\u{0}")] { assert!(clean_brand(&b).is_err(), "{b}"); }
        assert_eq!(redirect_uri(33418), "http://localhost:33418/callback");
    }

    // ---------- the service in-process against a fake MCP server with its authorization server ----------

    /// How the fake behaves; switched per check.
    #[derive(Clone, Default)]
    struct Mode {
        /// the probe answers 200 — the server has no OAuth
        open: bool,
        /// the 401 names no metadata (the well-known place still has it), or there is none anywhere
        no_header: bool, no_meta: bool,
        /// the resource metadata names this authorization server instead of ours
        issuer: Option<String>,
        /// the probe is redirected here
        probe_redirect: Option<String>,
        /// the metadata of the authorization server: no registration endpoint (with the client id document flag), a
        /// registration endpoint elsewhere, a huge document
        no_registration: bool, registration: Option<String>, huge: bool,
        /// the registration answers this status and body, or redirects
        refuse: Option<(u16, Value)>, register_redirect: bool,
        /// the metadata is about another resource / another issuer
        wrong_resource: bool, wrong_issuer: bool,
        /// the scopes as some other servers list them: the resource without `offline_access`, the authorization server
        /// with it (Atlassian lists them all at the resource, none at the authorization server)
        scopes_split: bool,
    }
    #[derive(Default)]
    struct Fake { base: Mutex<String>, mode: Mutex<Mode>, registered: Mutex<Vec<Value>>, probes: AtomicUsize, inside_hits: AtomicUsize }

    async fn fake() -> (Arc<Fake>, String) {
        type S = St<Arc<Fake>>;
        let f = Arc::new(Fake::default());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        *f.base.lock().unwrap() = base.clone();
        let r = axum::Router::new()
            .route("/v2/mcp", axum::routing::post(|St(f): S| async move {
                f.probes.fetch_add(1, Ordering::Relaxed);
                let (m, base) = (f.mode.lock().unwrap().clone(), f.base.lock().unwrap().clone());
                if let Some(to) = m.probe_redirect { return (StatusCode::TEMPORARY_REDIRECT, [("location", to)]).into_response() }
                if m.open { return (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }))).into_response() }
                if m.no_header { return (StatusCode::UNAUTHORIZED, [("www-authenticate", "Bearer realm=\"mcp\"".to_string())]).into_response() }
                (StatusCode::UNAUTHORIZED, [("www-authenticate", format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/v2/mcp\""))]).into_response()
            }))
            .route("/.well-known/oauth-protected-resource/v2/mcp", axum::routing::get(|St(f): S| async move {
                let (m, base) = (f.mode.lock().unwrap().clone(), f.base.lock().unwrap().clone());
                if m.no_meta { return StatusCode::NOT_FOUND.into_response() }
                let resource = if m.wrong_resource { "https://mcp.other.example/v2/mcp".to_string() } else { format!("{base}/v2/mcp") };
                let scopes = if m.scopes_split { json!(["read:jira-work", "write:jira-work", "read:me", "read:account"]) } else { json!(["read:jira-work", "write:jira-work", "read:me", "read:account", "email", "offline_access"]) };
                Json(json!({ "resource": resource, "authorization_servers": [m.issuer.unwrap_or(format!("{base}/tenant-7"))], "scopes_supported": scopes })).into_response()
            }))
            .route("/.well-known/oauth-authorization-server/tenant-7", axum::routing::get(|St(f): S| async move {
                let (m, base) = (f.mode.lock().unwrap().clone(), f.base.lock().unwrap().clone());
                if m.huge { return Json(json!({ "issuer": format!("{base}/tenant-7"), "padding": "p".repeat(100 * 1024) })).into_response() }
                let issuer = if m.wrong_issuer { "https://auth.other.example/tenant-9".to_string() } else { format!("{base}/tenant-7") };
                let scopes = if m.scopes_split { json!(["read:jira-work", "write:jira-work", "read:me", "read:account", "offline_access", "manage:everything"]) } else { json!([]) };
                let mut v = json!({ "issuer": issuer, "authorization_endpoint": format!("{base}/tenant-7/authorize"), "token_endpoint": format!("{base}/tenant-7/token"), "revocation_endpoint": format!("{base}/tenant-7/revoke"), "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none", "client_secret_post"], "client_id_metadata_document_supported": true, "scopes_supported": scopes });
                if !m.no_registration { v["registration_endpoint"] = json!(m.registration.unwrap_or(format!("{base}/tenant-7/register"))); }
                Json(v).into_response()
            }))
            .route("/tenant-7/register", axum::routing::post(|St(f): S, Json(b): Json<Value>| async move {
                let m = f.mode.lock().unwrap().clone();
                if m.register_redirect { return (StatusCode::TEMPORARY_REDIRECT, [("location", "/tenant-7/register-again")]).into_response() }
                if let Some((code, body)) = m.refuse { return (StatusCode::from_u16(code).unwrap(), Json(body)).into_response() }
                let mut l = f.registered.lock().unwrap(); l.push(b);
                (StatusCode::CREATED, Json(json!({ "client_id": format!("cid-{}", l.len()), "client_secret": "never-kept", "client_id_issued_at": 1 }))).into_response()
            }))
            .route("/tenant-7/register-again", axum::routing::post(|St(f): S| async move { f.inside_hits.fetch_add(1, Ordering::Relaxed); StatusCode::CREATED }))
            .with_state(f.clone());
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        (f, base)
    }
    fn tmp() -> std::path::PathBuf { std::env::temp_dir().join(format!("agents-mcpid-{}-{}", std::process::id(), uuid::Uuid::new_v4())) }
    fn app_at(dir: &std::path::Path) -> Arc<App> {
        Arc::new(App { http: reqwest::Client::new(), core_http: crate::core_client().unwrap(), cloudd: "http://127.0.0.1:9".into(), store: crate::store::Store::open(dir).unwrap(), data: dir.to_path_buf(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(),
            hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(1)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() })
    }
    async fn serve(app: Arc<App>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = crate::routes(app);
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        format!("http://{addr}/agents/api")
    }
    async fn ask(api: &str, body: Value) -> (u16, Value) {
        let r = reqwest::Client::new().post(format!("{api}/mcp/identity")).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    fn err(v: &Value) -> String { v.get("error").and_then(|e| e.as_str()).unwrap_or("").to_string() }

    #[tokio::test]
    async fn registers_once_and_keeps_the_record() {
        let (f, base) = fake().await;
        let dir = tmp(); let app = app_at(&dir); app.mcp_id.loopback.store(true, Ordering::Relaxed);
        let api = serve(app.clone()).await;
        let url = format!("{base}/v2/mcp");
        let (st, a) = ask(&api, json!({ "url": url })).await;
        assert_eq!(st, 200, "{a}");
        assert_eq!((a["client_id"].as_str(), a["port"].as_u64(), a["name"].as_str(), a["reused"].as_bool()), (Some("cid-1"), Some(33418), Some("AgentVerse OS"), Some(false)));
        assert_eq!(a["issuer"].as_str(), Some(format!("{base}/tenant-7").as_str()));
        // the registration as Atlassian accepts it: our name, one loopback return, refresh allowed, a native public client,
        // and the very scopes the sign-in asks for
        let reg = f.registered.lock().unwrap()[0].clone();
        assert_eq!(reg, json!({ "client_name": "AgentVerse OS", "redirect_uris": ["http://localhost:33418/callback"], "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": "none", "application_type": "native", "scope": "read:jira-work write:jira-work read:me read:account email offline_access" }));
        assert!(!serde_json::to_string(&a).unwrap().contains("never-kept"), "the secret is not kept");
        // what the sign-in needs: the endpoints, and every scope the resource lists (the authorization server lists none)
        assert_eq!(a["scopes"], json!(["read:jira-work", "write:jira-work", "read:me", "read:account", "email", "offline_access"]));
        assert_eq!(reg["scope"].as_str().unwrap().split(' ').collect::<Vec<_>>(), a["scopes"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect::<Vec<_>>());
        assert_eq!((a["token_endpoint"].as_str(), a["revocation_endpoint"].as_str()), (Some(format!("{base}/tenant-7/token").as_str()), Some(format!("{base}/tenant-7/revoke").as_str())));
        // a second workspace gets the same number without asking the server again
        let probes = f.probes.load(Ordering::Relaxed);
        let (st, b) = ask(&api, json!({ "url": format!("{url}#frag") })).await;
        assert_eq!((st, b["client_id"].as_str(), b["reused"].as_bool()), (200, Some("cid-1"), Some(true)));
        assert_eq!((f.registered.lock().unwrap().len(), f.probes.load(Ordering::Relaxed)), (1, probes), "nothing was asked of the server");
        // asked anew — a new number; asked again within the hour — refused (each one is a program under our name)
        let (_, c) = ask(&api, json!({ "url": url, "renew": true })).await;
        assert_eq!((c["client_id"].as_str(), c["reused"].as_bool()), (Some("cid-2"), Some(false)));
        let (st, again) = ask(&api, json!({ "url": url, "renew": true })).await;
        assert!(st == 400 && err(&again).contains("once an hour at most"), "{again}");
        // the installation's name changes: the kept registration stays as it is (the connection keeps its name until the
        // owner signs out and in again — mcpconn.rs registers anew then)
        let put = reqwest::Client::new().put(format!("{api}/settings")).json(&json!({ "brand": "  Orbit   Lab " })).send().await.unwrap();
        assert_eq!(put.status().as_u16(), 204);
        let (_, d) = ask(&api, json!({ "url": url })).await;
        assert_eq!((d["client_id"].as_str(), d["name"].as_str(), d["reused"].as_bool()), (Some("cid-2"), Some("AgentVerse OS"), Some(true)));
        assert_eq!(f.registered.lock().unwrap().len(), 2);
        let bad_name = reqwest::Client::new().put(format!("{api}/settings")).json(&json!({ "brand": "<b>Evil</b>" })).send().await.unwrap();
        assert_eq!(bad_name.status().as_u16(), 400);
        assert_eq!(brand_of(&app), "Orbit Lab", "a refused name changes nothing");
        // the list, and the record survives a restart of the service
        let list: Value = reqwest::get(format!("{api}/mcp/identity")).await.unwrap().json().await.unwrap();
        assert_eq!((list["brand"].as_str(), list["port"].as_u64(), list["identities"].as_array().map(|a| a.len())), (Some("Orbit Lab"), Some(33418), Some(1)));
        let again = app_at(&dir);
        assert_eq!(load(&again).unwrap().get(&url).map(|r| r.client_id.clone()).as_deref(), Some("cid-2"));
        // a query may carry a key, and the record is listed: refused
        let (st, q) = ask(&api, json!({ "url": format!("{url}?token=abc") })).await;
        assert!(st == 400 && err(&q).contains("with parameters"), "{q}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Scopes listed the other way (the resource without the right to renew, the authorization server with it): the
    /// sign-in and the registration both ask for the resource's list plus `offline_access`, nothing else of the server's.
    #[tokio::test]
    async fn scopes_split_between_the_two_documents() {
        let (f, base) = fake().await;
        f.mode.lock().unwrap().scopes_split = true;
        let dir = tmp(); let app = app_at(&dir); app.mcp_id.loopback.store(true, Ordering::Relaxed);
        let api = serve(app.clone()).await;
        let (st, a) = ask(&api, json!({ "url": format!("{base}/v2/mcp") })).await;
        assert_eq!(st, 200, "{a}");
        assert_eq!(a["scopes"], json!(["read:jira-work", "write:jira-work", "read:me", "read:account", "offline_access"]));
        assert_eq!(f.registered.lock().unwrap()[0]["scope"], json!("read:jira-work write:jira-work read:me read:account offline_access"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn metadata_from_the_well_known_place() {
        let (f, base) = fake().await;
        let dir = tmp(); let app = app_at(&dir); app.mcp_id.loopback.store(true, Ordering::Relaxed);
        f.mode.lock().unwrap().no_header = true;
        let (st, a) = ask(&serve(app).await, json!({ "url": format!("{base}/v2/mcp") })).await;
        assert_eq!((st, a["client_id"].as_str()), (200, Some("cid-1")), "{a}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_servers_own_refusals_are_told_in_words() {
        let (f, base) = fake().await;
        let dir = tmp(); let app = app_at(&dir); app.mcp_id.loopback.store(true, Ordering::Relaxed);
        let api = serve(app).await;
        let url = format!("{base}/v2/mcp");
        let set = |m: Mode| *f.mode.lock().unwrap() = m;
        set(Mode { open: true, ..Default::default() });
        let (st, v) = ask(&api, json!({ "url": url })).await; assert!(st == 502 && err(&v).contains(OPEN.now()), "{st} {v}");
        set(Mode { no_header: true, no_meta: true, ..Default::default() });
        let (st, v) = ask(&api, json!({ "url": url })).await; assert!(st == 502 && err(&v).contains("has no OAuth"), "{st} {v}");
        set(Mode { no_registration: true, ..Default::default() });
        let (_, v) = ask(&api, json!({ "url": url })).await; assert!(err(&v).contains("on the fly") && err(&v).contains("card"), "{v}");
        // a refusal with a long unbroken word: the reason comes back, cut short; nothing else of the body does
        let word = format!("redirect_uris_must_use_https_{}", "z".repeat(600));
        set(Mode { refuse: Some((400, json!({ "error": "invalid_client_metadata", "error_description": word, "debug": "internal-trace-7f3a" }))), ..Default::default() });
        let (st, v) = ask(&api, json!({ "url": url })).await;
        let e = err(&v);
        assert!(st == 502 && e.starts_with("the server refused the registration: invalid_client_metadata: redirect_uris_must_use_https_zzz") && e.chars().count() < 260 && !e.contains("internal-trace"), "{e}");
        set(Mode { refuse: Some((503, json!("busy"))), ..Default::default() });
        let (_, v) = ask(&api, json!({ "url": url })).await; assert_eq!(err(&v), "the server refused the registration: HTTP 503");
        set(Mode { huge: true, ..Default::default() });
        let (_, v) = ask(&api, json!({ "url": url })).await; assert!(err(&v).contains("over 64 KB"), "{v}");
        // the registration itself is never redirected — the place it points to is not asked
        // the metadata is bound to the server: another resource, another issuer — refused before any registration
        set(Mode { wrong_resource: true, ..Default::default() });
        let (_, v) = ask(&api, json!({ "url": url })).await; assert!(err(&v).contains("issued for another address"), "{v}");
        set(Mode { wrong_issuer: true, ..Default::default() });
        let (_, v) = ask(&api, json!({ "url": url })).await; assert!(err(&v).contains("for another issuer"), "{v}");
        set(Mode { register_redirect: true, ..Default::default() });
        let (_, v) = ask(&api, json!({ "url": url })).await; assert!(err(&v).contains("is not followed") && f.inside_hits.load(Ordering::Relaxed) == 0, "{v}");
        // nobody listens
        let (st, v) = ask(&api, json!({ "url": "http://127.0.0.1:1/mcp" })).await; assert!(st == 502 && err(&v).contains("is unavailable"), "{st} {v}");
        assert!(f.registered.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The guard with the test hook down — as in production: every spelling of an inside address is refused before any
    /// request, plain http too, and a request cannot lift the hook.
    #[tokio::test]
    async fn only_public_https_addresses() {
        let (f, base) = fake().await;
        let dir = tmp(); let app = app_at(&dir);
        let api = serve(app.clone()).await;
        for u in ["https://127.0.0.1/mcp", "https://127.8.0.1:8443/mcp", "https://0x7f000001/mcp", "https://2130706433/", "https://localhost/mcp", "https://LOCALHOST./mcp", "https://mcp.gate/x", "https://db.internal/", "https://printer.local/",
                  "https://10.0.0.5/mcp", "https://172.20.0.1/", "https://192.168.1.1/", "https://100.80.1.2/", "https://169.254.169.254/latest/meta-data/", "https://0.0.0.0/",
                  "https://[::1]/mcp", "https://[::ffff:127.0.0.1]/mcp", "https://[::ffff:10.0.0.1]/", "https://[::ffff:169.254.169.254]/", "https://[fe80::1]/", "https://[fd7a:115c:a1e0::1]/", "https://[64:ff9b::a00:1]/"] {
            let (st, v) = ask(&api, json!({ "url": u })).await;
            assert!(st == 400 && err(&v).contains("inside the network"), "{u}: {st} {v}");
        }
        for (u, words) in [(format!("{base}/v2/mcp"), "only an https server"), ("http://mcp.example.com/mcp".to_string(), "only an https server"), ("ftp://mcp.example.com/".into(), "only an https server"), ("not a url".into(), "is not understood"), ("https://user:pw@mcp.example.com/mcp".into(), "a user name")] {
            let (st, v) = ask(&api, json!({ "url": u, "loopback": true, "guard": false })).await;
            assert!(st == 400 && err(&v).contains(words), "{u}: {st} {v}");
        }
        assert_eq!(f.probes.load(Ordering::Relaxed), 0, "the fake on loopback was never reached");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every hop after the first is checked as the first one: a redirect of the probe, the resource metadata naming an
    /// authorization server inside, the authorization server naming a registration endpoint inside. The hook lets only
    /// plain http to 127.0.0.1 through; the inside addresses are refused before a connection is tried.
    #[tokio::test]
    async fn every_hop_is_checked() {
        let (f, base) = fake().await;
        let dir = tmp(); let app = app_at(&dir); app.mcp_id.loopback.store(true, Ordering::Relaxed);
        let api = serve(app).await;
        let url = format!("{base}/v2/mcp");
        let cases: Vec<(Mode, &str)> = vec![
            (Mode { probe_redirect: Some("https://10.0.0.7/v2/mcp".into()), ..Default::default() }, "10.0.0.7"),
            (Mode { probe_redirect: Some("https://169.254.169.254/latest/meta-data/".into()), ..Default::default() }, "169.254.169.254"),
            (Mode { probe_redirect: Some("https://[::ffff:192.168.0.10]/mcp".into()), ..Default::default() }, "inside the network"),
            (Mode { probe_redirect: Some("http://10.0.0.7/v2/mcp".into()), ..Default::default() }, "only https"),
            (Mode { issuer: Some("https://192.168.0.10/as".into()), ..Default::default() }, "192.168.0.10"),
            (Mode { issuer: Some("https://localhost/as".into()), ..Default::default() }, "localhost"),
            (Mode { registration: Some("https://[fe80::1]/register".into()), ..Default::default() }, "inside the network"),
            (Mode { registration: Some("https://172.17.0.1/register".into()), ..Default::default() }, "172.17.0.1"),
        ];
        for (m, words) in cases {
            let what = format!("{:?} {:?} {:?}", m.probe_redirect, m.issuer, m.registration);
            *f.mode.lock().unwrap() = m;
            let (st, v) = ask(&api, json!({ "url": url })).await;
            assert!(st == 400 && err(&v).contains(words), "{what}: {st} {v}");
        }
        assert!(f.registered.lock().unwrap().is_empty(), "nothing was registered on the way");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
