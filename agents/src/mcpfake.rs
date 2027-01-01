//! Test world of the MCP gateway (mcpid.rs, mcpconn.rs, mcprelay.rs), all in-process on loopback ports: the core (its
//! store of secrets behind the internal key, the workspace MCP lists, the keyed relay route), a remote server with its
//! authorization server (metadata, registration, tokens, revocation, a streamable-HTTP MCP endpoint that wants a bearer),
//! and agentd's end of a relay. Nothing real is reached; the service's guard lets these fakes through only by its
//! test-build hook.
use crate::App;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as TMsg;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

// ---------- the core ----------

/// No `Debug` here or on `FakeUp`: they hold passes and codes, like the real thing.
#[derive(Default)]
pub struct FakeCore { secrets: Mutex<HashMap<String, String>>, saved: Mutex<HashMap<String, Value>>, fail_puts: AtomicUsize, fail_deletes: AtomicUsize, gets: AtomicUsize,
    /// workspace lists posted, by workspace (mcpreg.rs: a list goes only when it differs)
    posts: Mutex<HashMap<String, usize>>,
    /// workspaces whose agentd does not answer: their list can be neither read nor saved
    down: Mutex<HashSet<String>>,
    /// what a workspace's health check answers (`GET …/mcp/health`)
    health: Mutex<HashMap<String, Value>>,
    /// `mcp_list` of a workspace's adapter health (`GET …/agentd`): 2 unless set — an adapter that knows `off` and `keep`
    levels: Mutex<HashMap<String, u64>>,
    /// workspaces whose own list is damaged (agentd: `unreadable: true`, a save with `keep` refused)
    unreadable: Mutex<HashSet<String>>,
    /// the agent's browser turned on (`Some`) or off (`None`) in a workspace right before its next save arrives — as agentd
    /// browser.rs may between the service's read and its post
    toggles: Mutex<HashMap<String, Option<Value>>>,
    /// the last body posted to a workspace
    bodies: Mutex<HashMap<String, Value>>,
    /// what a workspace's adapter says it left as a person made it (`notes` of its list, agentd mcp.rs `notes_in`)
    notes: Mutex<HashMap<String, Value>>,
    /// the next `n` reads of a secret fail as a core that does not answer
    fail_gets: AtomicUsize }
impl FakeCore {
    pub fn secret(&self, scope: &str, key: &str) -> Option<String> { self.secrets.lock().unwrap().get(&format!("{scope}/{key}")).cloned() }
    /// every secret the core keeps, joined: nothing of a value may be anywhere else
    pub fn all_secrets(&self) -> String { self.secrets.lock().unwrap().iter().map(|(k, v)| format!("{k}={v}\n")).collect() }
    pub fn saved(&self, ws: &str) -> Option<Value> { self.saved.lock().unwrap().get(ws).cloned() }
    /// a workspace's list as agentd holds it, put there by hand (a person's own servers, the platform's `browser`)
    pub fn seed(&self, ws: &str, servers: Value) { self.saved.lock().unwrap().insert(ws.to_string(), json!({ "servers": servers, "bridge": true })); }
    pub fn posts(&self, ws: &str) -> usize { self.posts.lock().unwrap().get(ws).copied().unwrap_or(0) }
    pub fn set_down(&self, ws: &str, down: bool) { let mut d = self.down.lock().unwrap(); if down { d.insert(ws.to_string()); } else { d.remove(ws); } }
    pub fn set_health(&self, ws: &str, v: Value) { self.health.lock().unwrap().insert(ws.to_string(), v); }
    pub fn set_level(&self, ws: &str, n: u64) { self.levels.lock().unwrap().insert(ws.to_string(), n); }
    pub fn set_unreadable(&self, ws: &str, bad: bool) { let mut d = self.unreadable.lock().unwrap(); if bad { d.insert(ws.to_string()); } else { d.remove(ws); } }
    pub fn toggle_before_next_save(&self, ws: &str, browser: Option<Value>) { self.toggles.lock().unwrap().insert(ws.to_string(), browser); }
    pub fn last_body(&self, ws: &str) -> Option<Value> { self.bodies.lock().unwrap().get(ws).cloned() }
    pub fn set_notes(&self, ws: &str, v: Value) { self.notes.lock().unwrap().insert(ws.to_string(), v); }
    /// the secrets of a scope gone, as a store that lost them
    pub fn drop_secrets(&self, scope: &str) { self.secrets.lock().unwrap().retain(|k, _| !k.starts_with(&format!("{scope}/"))); }
    pub fn fail_gets(&self, n: usize) { self.fail_gets.store(n, Ordering::Relaxed); }
    /// the next `n` writes of a secret answer 503 and keep nothing
    pub fn fail_puts(&self, n: usize) { self.fail_puts.store(n, Ordering::Relaxed); }
    /// the next `n` erasures answer 503 and erase nothing
    pub fn fail_deletes(&self, n: usize) { self.fail_deletes.store(n, Ordering::Relaxed); }
    /// a secret put by hand, as another writer would
    pub fn put_secret(&self, scope: &str, key: &str, v: &str) { self.secrets.lock().unwrap().insert(format!("{scope}/{key}"), v.to_string()); }
    pub fn gets(&self) -> usize { self.gets.load(Ordering::Relaxed) }
}
fn take_one(n: &AtomicUsize) -> bool { n.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |x| x.checked_sub(1)).is_ok() }
fn keyed(h: &HeaderMap) -> bool { h.get("x-cloudos-internal").and_then(|v| v.to_str().ok()) == Some(KEY) }

async fn core() -> (Arc<FakeCore>, String) {
    type S = State<Arc<FakeCore>>;
    let c = Arc::new(FakeCore::default());
    let r = axum::Router::new()
        .route("/api/internal/secrets/{scope}/{key}", axum::routing::get(|State(c): S, h: HeaderMap, Path((s, k)): Path<(String, String)>| async move {
            if !keyed(&h) { return StatusCode::NOT_FOUND.into_response() }
            if take_one(&c.fail_gets) { return StatusCode::SERVICE_UNAVAILABLE.into_response() }
            c.gets.fetch_add(1, Ordering::Relaxed);
            match c.secrets.lock().unwrap().get(&format!("{s}/{k}")) { Some(v) => Json(json!({ "value": v })).into_response(), None => StatusCode::NOT_FOUND.into_response() }
        }).put(|State(c): S, h: HeaderMap, Path((s, k)): Path<(String, String)>, Json(b): Json<Value>| async move {
            if !keyed(&h) { return StatusCode::NOT_FOUND }
            if take_one(&c.fail_puts) { return StatusCode::SERVICE_UNAVAILABLE }
            c.secrets.lock().unwrap().insert(format!("{s}/{k}"), b["value"].as_str().unwrap_or("").to_string()); StatusCode::NO_CONTENT
        }))
        .route("/api/internal/secrets/{scope}", axum::routing::delete(|State(c): S, h: HeaderMap, Path(s): Path<String>| async move {
            if !keyed(&h) { return StatusCode::NOT_FOUND }
            if take_one(&c.fail_deletes) { return StatusCode::SERVICE_UNAVAILABLE }
            c.secrets.lock().unwrap().retain(|k, _| !k.starts_with(&format!("{s}/"))); StatusCode::NO_CONTENT
        }))
        .route("/api/internal/projects/{ws}/mcp/relay", axum::routing::get(|h: HeaderMap, ws: axum::extract::ws::WebSocketUpgrade| async move {
            if !keyed(&h) { return StatusCode::NOT_FOUND.into_response() }
            ws.on_upgrade(|_s| async {}).into_response()
        }))
        .route("/api/projects/{ws}/mcp", axum::routing::post(|State(c): S, Path(ws): Path<String>, Json(b): Json<Value>| async move {
            if c.down.lock().unwrap().contains(&ws) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "the workspace's agent does not answer" }))).into_response() }
            let keep: Vec<String> = b["keep"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if !keep.is_empty() && c.unreadable.lock().unwrap().contains(&ws) { return (StatusCode::BAD_REQUEST, Json(json!({ "error": "the list is damaged" }))).into_response() }
            *c.posts.lock().unwrap().entry(ws.clone()).or_default() += 1;
            c.bodies.lock().unwrap().insert(ws.clone(), b.clone());
            let mut saved = c.saved.lock().unwrap();
            let mut cur: Vec<Value> = saved.get(&ws).and_then(|v| v["servers"].as_array().cloned()).unwrap_or_default();
            if let Some(t) = c.toggles.lock().unwrap().remove(&ws) { cur.retain(|e| e["name"] != "browser"); cur.extend(t); }
            // agentd mcp.rs `save`: a name of `keep` stays as the workspace has it now
            let mut list: Vec<Value> = b["servers"].as_array().cloned().unwrap_or_default().into_iter().filter(|e| !keep.iter().any(|k| e["name"] == k.as_str())).collect();
            list.extend(cur.into_iter().filter(|e| keep.iter().any(|k| e["name"] == k.as_str())));
            saved.insert(ws.clone(), json!({ "servers": list, "bridge": b["bridge"] }));
            let notes = c.notes.lock().unwrap().get(&ws).cloned().unwrap_or(json!([]));
            Json(json!({ "servers": list, "bridge": b["bridge"], "applied": { "claude": "ok" }, "engines": {}, "notes": notes })).into_response()
        }).get(|State(c): S, Path(ws): Path<String>| async move {
            if c.down.lock().unwrap().contains(&ws) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "the workspace's agent does not answer" }))).into_response() }
            if c.unreadable.lock().unwrap().contains(&ws) { return Json(json!({ "servers": [], "bridge": true, "unreadable": true })).into_response() }
            let mut v = c.saved.lock().unwrap().get(&ws).cloned().unwrap_or(json!({ "servers": [], "bridge": true }));
            v["notes"] = c.notes.lock().unwrap().get(&ws).cloned().unwrap_or(json!([]));
            Json(v).into_response()
        }))
        .route("/api/projects/{ws}/agentd", axum::routing::get(|State(c): S, Path(ws): Path<String>| async move {
            if c.down.lock().unwrap().contains(&ws) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "the workspace's agent does not answer" }))).into_response() }
            Json(json!({ "version": "0.0.0", "mcp_list": c.levels.lock().unwrap().get(&ws).copied().unwrap_or(2) })).into_response()
        }))
        .route("/api/projects/{ws}/mcp/health", axum::routing::get(|State(c): S, Path(ws): Path<String>| async move {
            if c.down.lock().unwrap().contains(&ws) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "the workspace's agent does not answer" }))).into_response() }
            Json(c.health.lock().unwrap().get(&ws).cloned().unwrap_or(json!({ "servers": [] }))).into_response()
        }))
        .with_state(c.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
    (c, base)
}

// ---------- the remote server and its authorization server ----------

#[derive(Default)]
pub struct FakeUp {
    base: Mutex<String>,
    regs: Mutex<Vec<String>>,
    token_forms: Mutex<Vec<Value>>,
    expect: Mutex<Option<String>>,
    verifier_ok: AtomicBool,
    expires_in: AtomicU64,
    refuse: AtomicBool,
    issued: AtomicU64,
    valid: Mutex<HashSet<String>>,
    revoked: Mutex<Vec<Value>>,
    sessions: Mutex<HashSet<String>>,
    n_sess: AtomicU64,
    last_init: Mutex<Value>,
    last_headers: Mutex<HashMap<String, String>>,
    pinged: AtomicBool,
    stall: AtomicBool,
    deleted: Mutex<Vec<String>>,
    /// notifications that reached the server, `tools/call` requests that did (before a stall)
    notes: AtomicUsize,
    calls: AtomicUsize,
    /// renewals are answered with this (status, content type, body) instead, while it is set
    refresh_answer: Mutex<Option<(u16, &'static str, String)>>,
}
impl FakeUp {
    pub fn registrations(&self) -> Vec<String> { self.regs.lock().unwrap().clone() }
    pub fn token_calls(&self) -> usize { self.token_forms.lock().unwrap().len() }
    pub fn last_token_form(&self) -> Value { self.token_forms.lock().unwrap().last().cloned().unwrap_or(Value::Null) }
    pub fn expect_challenge(&self, c: &str) { *self.expect.lock().unwrap() = Some(c.to_string()); }
    pub fn verifier_ok(&self) -> bool { self.verifier_ok.load(Ordering::Relaxed) }
    pub fn set_expires_in(&self, s: u64) { self.expires_in.store(s, Ordering::Relaxed); }
    pub fn refuse_refresh(&self, b: bool) { self.refuse.store(b, Ordering::Relaxed); }
    /// renewals get this answer until `None`: a refusal of the server, a proxy's page, a busy server…
    pub fn answer_refresh(&self, a: Option<(u16, &'static str, &str)>) { *self.refresh_answer.lock().unwrap() = a.map(|(c, t, b)| (c, t, b.to_string())); }
    pub fn revoked(&self) -> Vec<Value> { self.revoked.lock().unwrap().clone() }
    pub fn last_initialize(&self) -> Value { self.last_init.lock().unwrap().clone() }
    pub fn last_headers(&self) -> HashMap<String, String> { self.last_headers.lock().unwrap().clone() }
    pub fn pinged(&self) -> bool { self.pinged.load(Ordering::Relaxed) }
    pub fn forget_sessions(&self) { self.sessions.lock().unwrap().clear(); }
    pub fn revoke_access(&self, t: &str) { self.valid.lock().unwrap().remove(t); }
    pub fn stall(&self, b: bool) { self.stall.store(b, Ordering::Relaxed); }
    pub fn deleted(&self) -> Vec<String> { self.deleted.lock().unwrap().clone() }
    pub fn sessions_opened(&self) -> u64 { self.n_sess.load(Ordering::Relaxed) }
    pub fn notes(&self) -> usize { self.notes.load(Ordering::Relaxed) }
    pub fn calls(&self) -> usize { self.calls.load(Ordering::Relaxed) }
    fn issue(&self) -> Value {
        let n = self.issued.fetch_add(1, Ordering::Relaxed) + 1;
        let access = format!("acc-{n}");
        self.valid.lock().unwrap().insert(access.clone());
        json!({ "access_token": access, "refresh_token": format!("ref-{n}"), "token_type": "Bearer", "expires_in": self.expires_in.load(Ordering::Relaxed), "scope": "read:jira-work write:jira-work" })
    }
}

fn form_of(body: &str) -> Value { Value::Object(reqwest::Url::parse(&format!("http://x.invalid/?{body}")).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), json!(v.into_owned()))).collect()) }
fn sse(events: &[Value]) -> axum::response::Response {
    let body: String = events.iter().map(|e| format!("event: message\ndata: {e}\n\n")).collect();
    ([("content-type", "text/event-stream")], body).into_response()
}

async fn upstream() -> (Arc<FakeUp>, String) {
    type S = State<Arc<FakeUp>>;
    let f = Arc::new(FakeUp::default()); f.set_expires_in(3600);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    *f.base.lock().unwrap() = base.clone();
    let r = axum::Router::new()
        .route("/.well-known/oauth-protected-resource/v2/mcp", axum::routing::get(|State(f): S| async move { let b = f.base.lock().unwrap().clone(); Json(json!({ "resource": format!("{b}/v2/mcp"), "authorization_servers": [format!("{b}/tenant-7")], "scopes_supported": ["read:jira-work", "write:jira-work", "read:me", "read:account", "email", "offline_access"] })) }))
        .route("/.well-known/oauth-authorization-server/tenant-7", axum::routing::get(|State(f): S| async move { let b = f.base.lock().unwrap().clone(); Json(json!({ "issuer": format!("{b}/tenant-7"), "authorization_endpoint": format!("{b}/tenant-7/authorize"), "token_endpoint": format!("{b}/tenant-7/token"), "revocation_endpoint": format!("{b}/tenant-7/revoke"), "registration_endpoint": format!("{b}/tenant-7/register"), "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none", "client_secret_post"], "client_id_metadata_document_supported": true, "scopes_supported": [] })) }))
        .route("/tenant-7/register", axum::routing::post(|State(f): S, Json(b): Json<Value>| async move {
            let mut r = f.regs.lock().unwrap(); r.push(b["client_name"].as_str().unwrap_or("").to_string());
            (StatusCode::CREATED, Json(json!({ "client_id": format!("cid-{}", r.len()) })))
        }))
        .route("/tenant-7/token", axum::routing::post(|State(f): S, body: String| async move {
            let form = form_of(&body); f.token_forms.lock().unwrap().push(form.clone());
            if form["grant_type"] == "refresh_token" {
                if let Some((code, ctype, body)) = f.refresh_answer.lock().unwrap().clone() { return (StatusCode::from_u16(code).unwrap(), [("content-type", ctype)], body).into_response() }
            }
            match form["grant_type"].as_str() {
                Some("authorization_code") => {
                    if let Some(want) = f.expect.lock().unwrap().clone() { let got = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_str().unwrap_or("").as_bytes())); f.verifier_ok.store(got == want, Ordering::Relaxed); if got != want { return (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant" }))).into_response() } }
                    (StatusCode::OK, Json(f.issue())).into_response()
                }
                Some("refresh_token") if !f.refuse.load(Ordering::Relaxed) => (StatusCode::OK, Json(f.issue())).into_response(),
                _ => (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant", "error_description": "refresh token revoked" }))).into_response(),
            }
        }))
        .route("/tenant-7/revoke", axum::routing::post(|State(f): S, body: String| async move { let form = form_of(&body); if let Some(t) = form["token"].as_str() { f.valid.lock().unwrap().remove(t); } f.revoked.lock().unwrap().push(form); StatusCode::OK }))
        .route("/open/mcp", axum::routing::post(|Json(m): Json<Value>| async move { Json(json!({ "jsonrpc": "2.0", "id": m.get("id").cloned().unwrap_or(Value::Null), "result": { "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": { "name": "open", "version": "1" } } })) }))
        .route("/v2/mcp", axum::routing::post(|State(f): S, h: HeaderMap, Json(m): Json<Value>| async move {
            let base = f.base.lock().unwrap().clone();
            let bearer = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::to_string);
            if !bearer.map(|b| f.valid.lock().unwrap().contains(&b)).unwrap_or(false) {
                return (StatusCode::UNAUTHORIZED, [("www-authenticate", format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/v2/mcp\""))]).into_response();
            }
            *f.last_headers.lock().unwrap() = h.iter().filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string()))).collect();
            let method = m["method"].as_str().unwrap_or("").to_string();
            if method == "initialize" {
                *f.last_init.lock().unwrap() = m.clone();
                let sid = format!("sess-{}", f.n_sess.fetch_add(1, Ordering::Relaxed) + 1);
                f.sessions.lock().unwrap().insert(sid.clone());
                return ([("mcp-session-id", sid)], Json(json!({ "jsonrpc": "2.0", "id": m["id"], "result": { "protocolVersion": m["params"]["protocolVersion"], "capabilities": { "tools": {} }, "serverInfo": { "name": "fake-atlassian", "version": "1" } } }))).into_response();
            }
            let sid = h.get("mcp-session-id").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            if !f.sessions.lock().unwrap().contains(&sid) { return StatusCode::NOT_FOUND.into_response() }
            // our answer to the server's own request
            if method.is_empty() { if m["id"] == json!("srv-1") && m.get("result").is_some() { f.pinged.store(true, Ordering::Relaxed); } return StatusCode::ACCEPTED.into_response() }
            if m.get("id").is_none() { f.notes.fetch_add(1, Ordering::Relaxed); return StatusCode::ACCEPTED.into_response() }
            match method.as_str() {
                "tools/list" => Json(json!({ "jsonrpc": "2.0", "id": m["id"], "result": { "tools": [{ "name": "addCommentToJiraIssue", "inputSchema": { "type": "object" } }] } })).into_response(),
                "tools/call" => {
                    f.calls.fetch_add(1, Ordering::Relaxed);
                    if f.stall.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_secs(30)).await; }
                    let issue = m["params"]["arguments"]["issueIdOrKey"].as_str().unwrap_or("").to_string();
                    sse(&[json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progress": 1 } }), json!({ "jsonrpc": "2.0", "id": "srv-1", "method": "ping" }), json!({ "jsonrpc": "2.0", "id": m["id"], "result": { "content": [{ "type": "text", "text": format!("comment left on {issue}") }] } })])
                }
                _ => Json(json!({ "jsonrpc": "2.0", "id": m["id"], "error": { "code": -32601, "message": "no such method" } })).into_response(),
            }
        }).delete(|State(f): S, h: HeaderMap| async move { if let Some(s) = h.get("mcp-session-id").and_then(|v| v.to_str().ok()) { f.deleted.lock().unwrap().push(s.to_string()); f.sessions.lock().unwrap().remove(s); } StatusCode::NO_CONTENT }))
        .with_state(f.clone());
    tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
    (f, base)
}

// ---------- the world ----------

pub struct World { pub app: Arc<App>, pub core: Arc<FakeCore>, pub up: Arc<FakeUp>, up_base: String, dir: std::path::PathBuf }
impl Drop for World { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

pub async fn world() -> World {
    let (core, core_base) = core().await;
    let (up, up_base) = upstream().await;
    let dir = std::env::temp_dir().join(format!("agents-mcp-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("internal.token"), KEY).unwrap();
    let app = Arc::new(App { http: reqwest::Client::new(), core_http: crate::core_client().unwrap(), cloudd: core_base, store: crate::store::Store::open(&dir).unwrap(), data: dir.clone(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(),
        hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(1)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() });
    *app.channels.key_file.lock().unwrap() = dir.join("internal.token");
    app.mcp_id.loopback.store(true, Ordering::Relaxed);
    // the hub has taken its first snapshot (no workspace yet): the list may be changed
    app.hub.set_projects(Vec::new());
    World { app, core, up, up_base, dir }
}

impl World {
    pub fn mcp_url(&self) -> String { format!("{}/v2/mcp", self.up_base) }
    /// An MCP server that answers anyone: it has no sign-in
    pub fn open_url(&self) -> String { format!("{}/open/mcp", self.up_base) }
    /// The whole sign-in, as the owner does it: the link, the consent (here: a made-up code), the pasted address
    pub async fn sign_in(&self) {
        let s = crate::mcpconn::start(&self.app, &self.mcp_url()).await.unwrap();
        let q: HashMap<String, String> = reqwest::Url::parse(s["authorize_url"].as_str().unwrap()).unwrap().query_pairs().into_owned().collect();
        self.up.expect_challenge(&q["code_challenge"]);
        crate::mcpconn::finish(&self.app, &self.mcp_url(), &format!("http://localhost:33418/callback?code=c&state={}", q["state"])).await.unwrap();
    }
    /// The service's API on a loopback port: `http://…/agents/api`
    pub async fn serve(&self) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = crate::routes(self.app.clone());
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        format!("http://{addr}/agents/api")
    }
    /// agentd's end of a relay of workspace `ws`, with the service's end serving it
    pub async fn agentd(&self, ws: &str) -> Agentd {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let accept = tokio::spawn(async move { let (s, _) = l.accept().await.unwrap(); tokio_tungstenite::accept_async(s).await.unwrap() });
        let (client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/")).await.unwrap();
        let server = accept.await.unwrap();
        let (app, ws) = (self.app.clone(), ws.to_string());
        tokio::spawn(async move { crate::mcprelay::serve(app, ws, client).await; });
        Agentd { ws: server, seen: String::new() }
    }
}

pub struct Agentd { ws: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>, seen: String }
impl Agentd {
    pub async fn send(&mut self, bridge: u64, server: &str, msg: Value) { self.ws.send(TMsg::Text(json!({ "bridge": bridge, "server": server, "msg": msg }).to_string().into())).await.unwrap(); }
    pub async fn close(&mut self, bridge: u64) { self.ws.send(TMsg::Text(json!({ "bridge": bridge, "close": true }).to_string().into())).await.unwrap(); }
    pub async fn recv(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), self.ws.next()).await.expect("a frame from the service in time") {
                Some(Ok(TMsg::Text(t))) => { self.seen.push_str(&t); return serde_json::from_str(&t).unwrap() }
                Some(Ok(_)) => continue,
                other => panic!("the relay closed: {other:?}"),
            }
        }
    }
    pub fn seen(&self) -> &str { &self.seen }
}
