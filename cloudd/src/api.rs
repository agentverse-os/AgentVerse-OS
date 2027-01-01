//! `cloudd` HTTP API (`/api/*`) and Desktop statics (`/`). Listens only on localhost and the docker
//! bridge; outside — through the edge Caddy. Identity v1 is the overlay network perimeter (2.3), so the
//! API has no authorization.

use crate::i18n::WORDS;
use crate::model::*;
use crate::service::Service;
use crate::store::Event;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use utoipa::{OpenApi, ToSchema};

#[derive(rust_embed::RustEmbed)]
#[folder = "static/"]
struct Desktop;

pub struct ApiError(anyhow::Error);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response { self.respond(None) }
}

impl ApiError {
    /// The answer; `quiet` — a route a stranger may call (`hosts/register`, `hosts/install/…`) and the core's limit for such
    /// lines (`Login::failures`): at most one a minute for each route and status, cut, with how many were held back (panel
    /// login).
    fn respond(self, quiet: Option<(&'static str, &crate::login::Quiet)>) -> Response {
        // a deploy the host-access gate refused: the contract's 409 with what is missing — found by its type
        if let Some(h) = self.0.downcast_ref::<crate::hostaccess::HostAccessRequired>().or_else(|| self.0.chain().find_map(|e| e.downcast_ref::<crate::hostaccess::HostAccessRequired>())) {
            tracing::warn!("api error 409: {h}");
            return (StatusCode::CONFLICT, Json(serde_json::json!({ "error": h.to_string(), "code": crate::hostaccess::REQUIRED_CODE, "app": h.app, "missing": h.missing }))).into_response();
        }
        let said = crate::i18n::said(&self.0);
        // (the log and what the answer is are by the English words)
        let msg = said.en();
        // (by our own words, never by what was put into them: another program says "not found" and "requires" as well. The phrases of the adapter are longer
        // than that, and its number stands before them)
        let code = if WORDS.ours_any(&said, &["daily limit"]) && WORDS.ours_any(&said, &["is used up"]) { StatusCode::PAYMENT_REQUIRED }
            else if WORDS.ours_any(&said, &["sign-in is already being finished"]) || WORDS.told(msg, "— nothing was changed") || another_engine(msg) { StatusCode::CONFLICT }
            else if WORDS.ours_any(&said, &["not found", "is not installed"]) || WORDS.told(msg, "not found in this workspace") || WORDS.told(msg, "not found in the journal") { StatusCode::NOT_FOUND }
            else if WORDS.ours_any(&said, &["name ", "requires", "depend on", "not declared", "path not allowed", "outside the root", "the project description", "the layout", "the policy must be an object", "the sign-in directory", "sign-in: claude", "sign-in by link",
                "state not found", "the link has expired", "cannot be used:", "this address is from a sign-in", "the code is empty", "the exchange of the code", "value not allowed", "nothing to end", "has no process that can be ended", "server token",
                "install code", "project network:"]) || msg.contains("agentd: 400") || WORDS.told(msg, "the name of the engine is not valid") || WORDS.told(msg, "the model name “") { StatusCode::BAD_REQUEST }
            else if WORDS.ours_any(&said, &["agentd does not answer", "agentd: redirect refused", "agentd: the answer is over the limit", "the adapter returned a bad", "the address of the workspace is outside the project network"]) { StatusCode::BAD_GATEWAY }
            else if WORDS.ours_any(&said, &["too many big reads"]) { StatusCode::SERVICE_UNAVAILABLE } else if msg.contains("agentd: 404") { StatusCode::NOT_FOUND } else { StatusCode::INTERNAL_SERVER_ERROR };
        match quiet {
            None => tracing::warn!("api error {}: {msg}", code.as_u16()),
            Some((route, q)) => {
                if let Some(held) = q.tell(&format!("{route} {}", code.as_u16()), std::time::Instant::now()) {
                    let cut: String = msg.chars().take(200).collect();
                    tracing::warn!("api error {} ({route}{}): {cut}", code.as_u16(), if held > 0 { format!(", more of the same in this minute: {held}") } else { String::new() });
                }
            }
        }
        let mut body = crate::i18n::body(&said);
        // a refusal by a spending limit (budgets.rs `budget_check`) says so by a word as well, and by which limit — the workspace's own
        // or the total one, the platform's
        if code == StatusCode::PAYMENT_REQUIRED { body["code"] = serde_json::json!(SPENDING_STOP); body["reason"] = serde_json::json!(if WORDS.told(msg, " in total is used up") { "total" } else { "workspace" }); }
        (code, Json(body)).into_response()
    }
}

/// Whether `msg` says a request came for the engine a chat has left, or for a limit that is over — "the chat is on Codex already", "the
/// chat is on another engine already — nothing to move" of the adapter, `NOTHING_TO_MOVE` of the core —: nothing was changed, and asking
/// again brings nothing.
fn another_engine(msg: &str) -> bool { WORDS.told(msg, crate::failover::NOTHING_TO_MOVE.key) || WORDS.told(msg, "the chat is already on ") }

/// The word of a refusal by a spending limit of the core (`code` beside `error` of a 402): the service says the same of its own.
pub(crate) const SPENDING_STOP: &str = "spending_stop";
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self { Self(e) }
}
type R<T> = Result<Json<T>, ApiError>;

#[derive(OpenApi)]
#[openapi(
    info(title = "Cloud OS · cloudd API", version = "0.1.0"),
    paths(status, events, list_projects, get_project, apply_project, delete_project, workspace_start, workspace_stop,
          list_apps, install_app, remove_app, app_logs, app_settings, grant, revoke, ca_cert, desktop_settings_get, desktop_settings_put,
          app_overrides_get, app_overrides_put, app_open, app_host_access_put, app_docker_access_put, monitor_snapshot, widget_feed, widget_weather, widget_geocode, files_roots, files_list, files_read, files_write, files_upload, files_mkdir, files_rename, files_delete,
          system_exposure),
    components(schemas(ProjectSpec, WorkspaceSpec, Runtime, ProjectView, WorkspaceView, WorkspaceApp, Grant, ComponentHealth, SystemStatus, LoopbackKeyView,
                       NetSpec, NetException, NetCounts, WsNetView, WsNetTrial, ProjectNetView,
                       crate::exposure::ExposureCounts, crate::exposure::ExposureReport, crate::exposure::Finding, crate::exposure::Code, crate::exposure::Level,
                       AppManifest, AppView, RouteSpec, RouteMode, OpenMode, AppKind, Endpoint, EnvSpec, GenerateKind, Hooks, Event, GrantBody, LogsQuery, HostAccessBody, crate::hostaccess::Item, crate::hostaccess::Level,
                       DockerAccessBody, crate::dockerview_svc::DockerAccess, crate::dockerview_svc::Scope, crate::dockerview_svc::Mode,
                       crate::service::AppOverrides, crate::files::Root, crate::files::Listing, crate::files::Entry, crate::files::WriteBody, crate::files::RenameBody, PathQuery, OpenBody, crate::monitor::Snapshot, crate::monitor::PoolInfo, crate::monitor::PoolDataset, crate::monitor::HostSample, crate::backup::BackupConfig, crate::backup::BackupStatus, crate::backup::SnapshotInfo, crate::backup::DatasetInfo, crate::backup::RestorePoint, crate::monitor::DiskInfo, crate::monitor::ContainerStat, crate::monitor::InstanceStat, crate::feeds::Feed, crate::feeds::FeedItem, FeedQuery, WeatherQuery, GeoQuery))
)]
struct ApiDoc;

/// Routes for the services on this host only (the "Agents" service). They are added to the loopback listeners and to
/// nothing else: the edge comes through a unix socket and the docker bridge, so a browser cannot reach them. Secrets
/// of the notification channels live in the encrypted store under the `notify:` scopes; no other scope can be read or
/// written here.
///
/// Being on loopback is not enough: the "Agents" service itself relays a browser's requests to this very port, and an
/// app of the Store on the host network can reach it too. So a caller shows a key — a file in the core's state
/// directory that only root reads. No key file — no internal routes at all.
pub fn internal_router(svc: Service) -> Router {
    let token = match internal_token(&svc.cfg.internal_token_path()) {
        Ok(t) => std::sync::Arc::new(t),
        Err(e) => { tracing::error!("the internal routes are off: the key {} is unavailable: {e:#}", svc.cfg.internal_token_path().display()); return Router::new(); }
    };
    Router::new()
        .route("/api/internal/secrets/{scope}", delete(internal_secrets_drop))
        .route("/api/internal/secrets/{scope}/{key}", get(internal_secret_get).put(internal_secret_put))
        // the Agents service's relay of a workspace's MCP bridges: its WebSocket to agentd's `/v1/mcp/relay`. Here and
        // nowhere else — a page in a browser must not be able to stand in for the service on that socket
        .route("/api/internal/projects/{name}/mcp/relay", get(internal_mcp_relay))
        .layer(axum::middleware::from_fn_with_state(token.clone(), local_service_only))
        // the panel login's gate for the "Agents" service: authenticated by its own MAC under the key both ways — the key
        // itself is not shown, so it stands outside `local_service_only`
        .merge(crate::login_api::gate_route(svc.login.clone(), &svc.cfg.edge_host, token))
        .with_state(svc)
}

/// The gate route of the panel login (`login_api::gate_route`): a question to it shows a MAC, never the install key — the
/// loopback listener's check of the key lets it through (`loopback_key`).
pub const GATE_ROUTE: &str = "/api/internal/auth/gate";

/// The header a local service shows its key in. The proxy of the "Agents" service never passes it on.
pub const INTERNAL_KEY_HEADER: &str = "x-cloudos-internal";

/// The key of the internal routes: read from its file, made at the first start (64 hex characters, mode 0600).
pub fn internal_token(path: &std::path::Path) -> anyhow::Result<String> {
    if let Ok(t) = std::fs::read_to_string(path) { let t = t.trim().to_string(); if t.len() >= 32 { return Ok(t); } }
    use rand::RngCore;
    let mut b = [0u8; 32]; rand::rng().fill_bytes(&mut b);
    let t: String = b.iter().map(|x| format!("{x:02x}")).collect();
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let tmp = path.with_extension("token.new");
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).truncate(true).write(true).open(&tmp)?;
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; f.set_permissions(std::fs::Permissions::from_mode(0o600))?; }
        f.write_all(t.as_bytes())?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(t)
}
/// Comparison that takes the same time whatever the place of the first difference.
pub(crate) fn same_key(a: &str, b: &str) -> bool { a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0 }

/// Whether a request looks like one of this host's services and not like a page in a browser. A page that got to the
/// loopback port (a browser running on the server itself, a name rebound to 127.0.0.1) carries the marks of its site —
/// an origin, a referrer, cookies, the fetch metadata — or asks for a foreign host name; a service asks for the loopback
/// address and carries none of them.
pub(crate) fn from_local_service(headers: &axum::http::HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let name = match host.rsplit_once(':') { Some((n, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => n, _ => host };
    let local = matches!(name, "127.0.0.1" | "localhost" | "[::1]");
    let browser = ["origin", "referer", "cookie", "sec-fetch-site", "sec-fetch-mode", "sec-fetch-dest"].iter().any(|k| headers.contains_key(*k));
    local && !browser
}
async fn local_service_only(State(token): State<std::sync::Arc<String>>, req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let shown = req.headers().get(INTERNAL_KEY_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !from_local_service(req.headers()) || !same_key(shown, &token) { return StatusCode::NOT_FOUND.into_response(); }
    next.run(req).await
}

/// The install key on the core's loopback listeners. Whatever on the host can be steered into a request to 127.0.0.1 — a
/// page in a browser on the server, an app of the Store on the host network, a client that follows a redirect — would
/// otherwise drive the whole installation from there. So every `/api/` request on such a listener shows the key of the
/// internal routes; the services of this host and its tools (`agentverse-update`, the installer) do. Not asked: `GET
/// /api/status` (the installer and the update watchdog wait on it) and the Desktop statics. The unix socket of the edge
/// and the docker bridge of an old edge are not asked at all.
pub struct LoopbackKeyState {
    pub mode: crate::config::LoopbackKey,
    keyless: std::sync::atomic::AtomicU64,
    /// When a kind of keyless request (the method and the first three path segments) was last written to the log.
    warned: std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
}

/// At most this many kinds of keyless requests are remembered for the log within a minute: a caller that makes up a new
/// path every time fills it, and the rest of that minute is only counted.
const KEYLESS_KINDS_MAX: usize = 256;

impl LoopbackKeyState {
    pub fn new(mode: crate::config::LoopbackKey) -> Self {
        Self { mode, keyless: Default::default(), warned: Default::default() }
    }
    /// Requests that came without the key since the start.
    pub fn keyless(&self) -> u64 { self.keyless.load(std::sync::atomic::Ordering::Relaxed) }

    /// Count a keyless request; the line for the log when one is due — at most once a minute for each kind. The line
    /// names the method, the first three path segments and the user agent cut to 60 characters.
    fn note(&self, method: &str, path: &str, agent: &str, refused: bool, now: std::time::Instant) -> Option<String> {
        let n = self.keyless.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let class: String = format!("/{}", path.split('/').filter(|s| !s.is_empty()).take(3).collect::<Vec<_>>().join("/")).chars().take(120).collect();
        // the method as one of the standard words: a caller chooses its length
        let method = crate::login::method_word(method);
        let kind = format!("{method} {class}");
        {
            let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
            let recent = |t: &std::time::Instant| now.saturating_duration_since(*t) < std::time::Duration::from_secs(60);
            if warned.get(&kind).is_some_and(recent) { return None }
            if warned.len() >= KEYLESS_KINDS_MAX { warned.retain(|_, t| recent(t)); }
            if warned.len() >= KEYLESS_KINDS_MAX { return None }
            warned.insert(kind, now);
        }
        let agent: String = agent.chars().take(60).collect();
        Some(if refused {
            format!("request without the install key refused: {method} {class:?}, user-agent {agent:?} (without the key in all: {n})")
        } else {
            format!("request without the install key served (report mode): {method} {class:?}, user-agent {agent:?} (without the key in all: {n}); CLOUDD_LOOPBACK_KEY=enforce will refuse it")
        })
    }
}

#[derive(Clone)]
struct LoopbackCheck {
    state: std::sync::Arc<LoopbackKeyState>,
    /// None when the key file cannot be read: then no request shows the right key
    token: Option<std::sync::Arc<String>>,
    key_file: std::sync::Arc<String>,
}

/// `app` behind the install key check of a loopback listener.
pub fn with_loopback_key(app: Router, state: std::sync::Arc<LoopbackKeyState>, token: Option<String>, key_file: &std::path::Path) -> Router {
    let check = LoopbackCheck { state, token: token.map(std::sync::Arc::new), key_file: std::sync::Arc::new(key_file.display().to_string()) };
    app.layer(axum::middleware::from_fn_with_state(check, loopback_key))
}

/// What a TCP listener bound to `local` serves: on a loopback address the API with the internal routes behind the install
/// key; on an unspecified address (`0.0.0.0`, `::`) — it answers on loopback too — the API behind the key, without the
/// internal routes (other hosts reach it as well); on any other address (an operator's own `CLOUDD_LISTEN`) `app` as it is,
/// with a keyless request marked all the same (`owner_mark`).
pub fn tcp_router(svc: Service, app: Router, local: Option<std::net::SocketAddr>) -> Router {
    let ip = local.map(|a| a.ip().to_canonical());
    let loopback = ip.is_some_and(|i| i.is_loopback());
    let path = svc.cfg.internal_token_path();
    let token = match internal_token(&path) {
        Ok(t) => Some(t),
        Err(e) => { tracing::error!("the install key {} is unavailable: {e:#} — on the TCP addresses no request will show the right key", path.display()); None }
    };
    if !loopback && !ip.is_some_and(|i| i.is_unspecified()) { return owner_mark(app, token) }
    let app = if loopback { app.merge(internal_router(svc.clone())) } else { app };
    with_loopback_key(app, svc.loopback.clone(), token, &path)
}

/// `app` on a TCP listener that asks no key for its own routes (an operator's address, the docker bridge kept for an edge
/// created before the unix socket): a request without the install key is marked all the same, so the owner's decisions
/// refuse it (`owner_only`). Only the edge's unix socket and in-process calls are the owner's way in without the key.
pub fn owner_mark(app: Router, token: Option<String>) -> Router {
    app.layer(axum::middleware::from_fn_with_state(token.map(std::sync::Arc::new), mark_keyless))
}

async fn mark_keyless(State(token): State<Option<std::sync::Arc<String>>>, mut req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let shown = req.headers().get(INTERNAL_KEY_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !token.as_deref().is_some_and(|t| same_key(shown, t)) { req.extensions_mut().insert(NotOwner::KeylessTcp); }
    next.run(req).await
}

/// `app` for the core's listener on the docker bridge, marked as every TCP listener is (`owner_mark`).
pub fn bridge_router(svc: &Service, app: Router) -> Router { owner_mark(app, internal_token(&svc.cfg.internal_token_path()).ok()) }

/// The header a visible Desktop tab marks the owner present with (`status`).
pub const PRESENCE_HEADER: &str = "x-desktop-presence";

/// Marks a request that is served but may not make the owner's own decisions (`owner_only`):
/// - `KeylessTcp` — it came over TCP (any listener, any mode) without the install key: an app in the host network reaches
///   the loopback port, others may reach an operator's address, and none may accept host access or widen its Docker view for
///   itself (review M-1);
/// - `Script` — it came with the session of a script (`cloudd login session`, kind `automation`), which is never the owner
///   (the panel login, C1: the login gate puts the mark).
/// Found by the handler, so no spelling of the path gets past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotOwner { KeylessTcp, Script }

/// The owner's decisions — one rule, here: they need the owner, whatever the mode. What an app may have from the host
/// (`PUT …/host-access`, `PUT …/docker-access`) and what code the core itself runs as root (`/updates/upload`, `apply`,
/// `rollback`, `channel`, `components/*` — a package is checked by its hash, not signed). Refused: a request over TCP without
/// the install key (401), a script's session (403). The Desktop comes through the edge's unix socket with the owner's
/// session, the CLI calls the service in-process, `agentverse-update` shows the key: none of them is refused.
fn owner_only(mark: Option<axum::Extension<NotOwner>>) -> Option<Response> {
    match mark.map(|m| m.0)? {
        NotOwner::KeylessTcp => {
            tracing::warn!("a decision of the owner without the install key was refused over TCP");
            Some((StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": t!("the owner's decision without the install key was not accepted: on the core's TCP addresses it is accepted only with the key (header {INTERNAL_KEY_HEADER}), in any mode of CLOUDD_LOOPBACK_KEY; the owner decides in Desktop or with the command cloudd") }))).into_response())
        }
        NotOwner::Script => {
            tracing::warn!("a decision of the owner with a script's session was refused");
            Some((StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": OWNER_ONLY_SCRIPT.now(), "code": "owner_only" }))).into_response())
        }
    }
}

/// The refusal of an owner's decision to a script's session (owner-facing).
pub const OWNER_ONLY_SCRIPT: crate::i18n::Text = text!("Only the owner makes this decision, from a device that is signed in; it is not open to a script's session (cloudd login session).");

async fn loopback_key(State(c): State<LoopbackCheck>, mut req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    use crate::config::LoopbackKey;
    // the path as the client sent it, before any nesting strips a prefix
    let path = req.extensions().get::<axum::extract::OriginalUri>().map(|u| u.0.path().to_string()).unwrap_or_else(|| req.uri().path().to_string());
    let api = path == "/api" || path.starts_with("/api/");
    let probe = path == "/api/status" && matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD);
    let shown = req.headers().get(INTERNAL_KEY_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
    let keyed = c.token.as_deref().is_some_and(|t| same_key(shown, t));
    // every keyless request of this listener is marked, whatever its path looks like: the owner's decisions find the mark
    // in their handler, so no spelling of the path that still reaches them gets past (review M-1)
    if !keyed { req.extensions_mut().insert(NotOwner::KeylessTcp); }
    // the gate route of the panel login answers only a question with a MAC under the key: it is not asked to show the key,
    // and is not counted as keyless
    let self_signed = path == GATE_ROUTE && *req.method() == axum::http::Method::POST;
    if c.state.mode == LoopbackKey::Off || !api || self_signed { return next.run(req).await }
    if probe {
        // the probe is open, but the presence mark on it is not: any process of the host could keep the owner "present"
        // and hold back the pushes to the phone
        if !keyed { req.headers_mut().remove(PRESENCE_HEADER); }
        return next.run(req).await;
    }
    if keyed { return next.run(req).await }
    let refuse = c.state.mode == LoopbackKey::Enforce;
    let agent = req.headers().get(header::USER_AGENT).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default();
    if let Some(line) = c.state.note(req.method().as_str(), &path, &agent, refuse, std::time::Instant::now()) { tracing::warn!("{line}"); }
    if refuse {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": t!("the install key is needed: the header {INTERNAL_KEY_HEADER} with the value from {}", c.key_file) }))).into_response();
    }
    next.run(req).await
}

/// The scopes the local services may use: the notification channels' (`notify:<channel>`) and the MCP connections'
/// (`mcp:<connection>` — the tokens of the installation's sign-ins). No app or account secret is reachable.
fn notify_scope(scope: &str) -> Result<(), ApiError> {
    let id = scope.strip_prefix("notify:").or_else(|| scope.strip_prefix("mcp:"));
    let ok = id.map(|id| !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(false);
    if ok { Ok(()) } else { Err(anyhow::anyhow!(said!("secret scope not found: {scope}")).into()) }
}
async fn internal_mcp_relay(State(s): State<Service>, Path(name): Path<String>, ws: axum::extract::ws::WebSocketUpgrade) -> Result<Response, ApiError> {
    agentd_ws(&s, &name, "/v1/mcp/relay", ws, None).await
}
#[derive(serde::Deserialize)]
struct SecretBody { value: String }
async fn internal_secret_get(State(s): State<Service>, Path((scope, key)): Path<(String, String)>) -> Result<axum::response::Response, ApiError> {
    notify_scope(&scope)?;
    Ok(match s.store.get_secret(&scope, &key)? { Some(v) => Json(serde_json::json!({ "value": v })).into_response(), None => StatusCode::NOT_FOUND.into_response() })
}
async fn internal_secret_put(State(s): State<Service>, Path((scope, key)): Path<(String, String)>, Json(b): Json<SecretBody>) -> Result<StatusCode, ApiError> {
    notify_scope(&scope)?;
    // an OAuth token pair of an MCP connection is a few kilobytes (JWTs), so the limit is 16 KB
    if key.is_empty() || key.len() > 64 || b.value.len() > 16384 { return Err(anyhow::anyhow!(said!("secret: the key up to 64 characters, the value up to 16 KB")).into()); }
    s.store.put_secret(&scope, &key, &b.value)?;
    Ok(StatusCode::NO_CONTENT)
}
async fn internal_secrets_drop(State(s): State<Service>, Path(scope): Path<String>) -> Result<StatusCode, ApiError> {
    notify_scope(&scope)?;
    s.store.delete_secrets(&scope)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router(svc: Service) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route("/events", get(events))
        .route("/projects", get(list_projects).post(apply_project))
        .route("/projects/{name}", get(get_project).delete(delete_project))
        .route("/projects/{name}/workspace/start", post(workspace_start))
        .route("/projects/{name}/workspace/stop", post(workspace_stop))
        .route("/projects/{name}/grants", post(grant))
        .route("/projects/{name}/grants/{capability}", delete(revoke))
        .route("/projects/{name}/network", get(project_network_get).put(project_network_put))
        // Agent Runtime: workspace terminals via cloudos-agentd; the terminal stream is a WebSocket proxy
        .route("/projects/{name}/agentd", get(agentd_health))
        .route("/projects/{name}/agentd/restart", post(agentd_restart))
        // owner's servers
        .route("/hosts", get(hosts_list).post(hosts_add))
        .route("/hosts/register", post(hosts_register))
        .route("/hosts/install/{code}", get(hosts_install_script))
        .route("/hosts/install/{code}/agentd", get(hosts_install_binary))
        .route("/hosts/{name}", get(hosts_get).patch(hosts_edit).delete(hosts_remove))
        .route("/hosts/{name}/code", post(hosts_code))
        .route("/hosts/{name}/probe", post(hosts_probe))
        .route("/hosts/{name}/update", post(hosts_update))
        .route("/projects/{name}/ptys", get(pty_list).post(pty_create))
        .route("/projects/{name}/ptys/{id}", get(pty_get).delete(pty_delete))
        .route("/projects/{name}/ptys/{id}/resize", post(pty_resize))
        .route("/projects/{name}/ptys/{id}/ws", get(pty_ws))
        .route("/projects/{name}/events", get(events_ws))
        .route("/projects/{name}/previews", get(previews_list).post(previews_add))
        .route("/projects/{name}/browser", get(browser_status).post(browser_set))
        .route("/projects/{name}/browser/install", post(browser_install))
        .route("/projects/{name}/browser/ws", get(browser_ws))
        .route("/projects/{name}/previews/{port}", delete(previews_remove))
        .route("/projects/{name}/sessions", get(session_list).post(session_create))
        .route("/projects/{name}/sessions/{id}", get(session_get).delete(session_delete))
        .route("/projects/{name}/sessions/{id}/events", get(session_events))
        .route("/projects/{name}/sessions/{id}/events/{seq}", get(session_event))
        .route("/projects/{name}/sessions/{id}/download", get(session_download))
        .route("/projects/{name}/search", get(project_search))
        .route("/projects/{name}/mcp", get(project_mcp).post(project_mcp_set))
        .route("/projects/{name}/mcp/health", get(project_mcp_health))
        .route("/projects/{name}/sessions/{id}/ws", get(session_ws))
        .route("/projects/{name}/sessions/{id}/call", get(session_call))
        .route("/projects/{name}/sessions/{id}/prompt", post(session_prompt))
        .route("/projects/{name}/sessions/{id}/permission", post(session_permission))
        .route("/projects/{name}/sessions/{id}/interrupt", post(session_interrupt))
        .route("/projects/{name}/sessions/{id}/mode", post(session_mode))
        .route("/projects/{name}/sessions/{id}/model", post(session_model))
        .route("/projects/{name}/sessions/{id}/label", post(session_label))
        .route("/projects/{name}/sessions/{id}/allow_retry", post(session_allow_retry))
        .route("/projects/{name}/sessions/{id}/limit_hit", post(session_limit_hit))
        .route("/projects/{name}/sessions/{id}/note", post(session_note))
        .route("/projects/{name}/sessions/{id}/tui", post(session_tui).delete(session_tui_stop))
        .route("/projects/{name}/sessions/{id}/effort", post(session_effort))
        .route("/projects/{name}/sessions/{id}/control", post(session_control))
        .route("/projects/{name}/fs/find", get(fs_find))
        .route("/agents/policy", get(agents_policy_get).put(agents_policy_put))
        .route("/projects/{name}/fs", get(fs_list).delete(fs_remove))
        .route("/projects/{name}/fs/file", get(fs_read).put(fs_write))
        .route("/projects/{name}/fs/mkdir", post(fs_mkdir))
        .route("/projects/{name}/fs/rename", post(fs_rename))
        .route("/projects/{name}/git/{*op}", get(git_op).post(git_op_post))
        // a workspace bot's memory and what it reads (agentd botmem.rs)
        .route("/projects/{name}/bots/{*op}", get(bots_get).put(bots_put).post(bots_post))
        .route("/projects/{name}/llm/quick", post(llm_quick))
        // workspace engine catalog (agentd engines.rs): what is installed, install in a terminal
        .route("/projects/{name}/engines", get(engines_list))
        .route("/projects/{name}/engines/{id}/install", post(engine_install))
        // model routes for the simple chat (llm.rs): list, models, streaming proxy; usage not from agentd — into the
        // ledger
        .route("/llm/routes", get(llm_routes))
        .route("/llm/routes/{id}/models", get(llm_route_models))
        .route("/llm/routes/{id}/chat", post(llm_route_chat))
        .route("/llm/routes/{id}/images", post(llm_route_images))
        .route("/usage/record", post(usage_record))
        .route("/projects/{name}/usage", get(project_usage))
        .route("/usage", get(usage_summary))
        .route("/usage/export.csv", get(usage_csv))
        .route("/agents", get(agents_all))
        .route("/accounts", get(accounts_list).post(account_create))
        .route("/accounts/limits", get(accounts_limits))
        .route("/accounts/{id}/limits", get(account_limits))
        .route("/accounts/import", post(account_import))
        .route("/accounts/login", post(account_login))
        .route("/accounts/login/{pty}", get(account_login_status))
        .route("/accounts/oauth/start", post(oauth_start))
        .route("/accounts/oauth/finish", post(oauth_finish))
        .route("/accounts/oauth/status", get(oauth_status))
        .route("/gate/auth", get(gate_auth))
        .route("/gate/auth/start", post(gate_auth_start))
        .route("/gate/auth/status", get(gate_auth_status))
        .route("/gate/auth/callback", post(gate_auth_callback))
        .route("/gate/auth/session", delete(gate_auth_cancel))
        .route("/gate/auth/login", delete(gate_login_delete).patch(gate_login_status))
        .route("/gate/models", get(gate_models))
        .route("/gate/plugins/install", post(gate_plugin_install))
        .route("/gate/plugins/enabled", post(gate_plugin_enabled))
        .route("/gate/plugins/global", post(gate_plugins_global))
        .route("/projects/{name}/ptys/{id}/input", post(pty_input))
        .route("/projects/{name}/ptys/{id}/text", get(pty_text))
        .route("/projects/{name}/sessions/{id}/thinking", post(session_thinking))
        .route("/projects/{name}/sessions/{id}/tier", post(session_tier))
        .route("/projects/{name}/sessions/{id}/cache", post(session_cache))
        .route("/accounts/{id}", delete(account_delete).patch(account_update))
        .route("/projects/{name}/account", axum::routing::put(project_account_set))
        .route("/projects/{name}/sessions/{id}/account", post(session_account))
        .route("/projects/{name}/sessions/{id}/account/next", post(session_account_next))
        // the chat goes on with another engine (enginemove.rs): the owner's choice, and the way back from it
        .route("/projects/{name}/sessions/{id}/engine", post(session_engine).delete(session_engine_drop))
        .route("/projects/{name}/sessions/{id}/move", post(session_move))
        .route("/projects/{name}/sessions/{id}/tasks/{task}/stop", post(session_task_stop))
        .route("/projects/{name}/sessions/{id}/fork", post(session_fork))
        .route("/projects/{name}/sessions/{id}/edit", post(session_edit))
        .route("/projects/{name}/sessions/{id}/queue", post(session_queue))
        .route("/projects/{name}/sessions/{id}/queue/{qid}", delete(session_unqueue))
        .route("/projects/{name}/sessions/{id}/queue/{qid}/now", post(session_queue_now))
        .route("/projects/{name}/sessions/{id}/queue/resume", post(session_queue_resume))
        .route("/projects/{name}/sessions/{id}/queue/clear", post(session_queue_clear))
        .route("/projects/{name}/permissions", get(permissions_get).put(permissions_put))
        .route("/agents/notify", get(agents_notify).post(agents_notify_push))
        .route("/agents/layout", get(agents_layout_get).put(agents_layout_put))
        .route("/agents/budgets", get(budgets_get).put(budgets_put))
        .route("/agents/budgets/state", get(budgets_state))
        .route("/apps", get(list_apps))
        .route("/apps/{name}/install", post(install_app))
        .route("/apps/{name}", get(get_app).delete(remove_app))
        .route("/apps/{name}/logs", get(app_logs))
        .route("/apps/{name}/icon", get(app_icon))
        .route("/apps/{name}/readme", get(app_readme))
        .route("/apps/{name}/settings", axum::routing::put(app_settings))
        .route("/apps/{name}/settings/{key}/reveal", get(app_setting_reveal))
        .route("/apps/{name}/settings/{key}/rotate", post(app_setting_rotate))
        .route("/apps/{name}/note", get(app_note_get).put(app_note_put))
        .route("/apps/{name}/open", axum::routing::put(app_open))
        .route("/apps/{name}/links", post(app_link))
        .route("/apps/{name}/links/{provider}", delete(app_unlink))
        .route("/apps/{name}/shared", axum::routing::put(app_shared))
        .route("/apps/{name}/host-access", axum::routing::put(app_host_access_put))
        .route("/apps/{name}/docker-access", axum::routing::put(app_docker_access_put))
        .route("/ca.crt", get(ca_cert))
        .route("/system/credentials/coder/reveal", get(coder_credentials))
        .route("/apps/{name}/repair", post(repair_app))
        .route("/apps/{name}/snapshots", get(app_snapshots))
        .route("/apps/{name}/restore/{snap}", post(app_restore))
        .route("/backups", get(backups_get).put(backups_put))
        .route("/backups/snapshot", post(backups_snapshot))
        .route("/backups/run", post(backups_run))
        .route("/apps/{name}/overrides", get(app_overrides_get).put(app_overrides_put))
        .route("/monitor", get(monitor_snapshot))
        .route("/system/pressure", get(pressure_get).put(pressure_put))
        .route("/system/pressure/state", get(pressure_state))
        .route("/system/perimeter", get(perimeter_state))
        .route("/system/exposure", get(system_exposure))
        .route("/system/alerts", get(system_alerts))
        .route("/projects/{name}/memory", get(project_memory))
        .route("/projects/{name}/memory/kill", post(project_memory_kill))
        .route("/widgets/feed", get(widget_feed))
        .route("/widgets/weather", get(widget_weather))
        .route("/widgets/geocode", get(widget_geocode))
        .route("/files/roots", get(files_roots))
        .route("/files/{root}/list", get(files_list))
        .route("/files/{root}/read", get(files_read))
        .route("/files/{root}/write", axum::routing::put(files_write))
        .route("/files/{root}/upload", post(files_upload))
        .route("/files/{root}/mkdir", post(files_mkdir))
        .route("/files/{root}/rename", post(files_rename))
        .route("/files/{root}/delete", delete(files_delete))
        .route("/settings/desktop", get(desktop_settings_get).put(desktop_settings_put))
        // first-run wizard (setup.rs) and updates (updates.rs)
        .route("/setup", get(setup_get))
        .route("/setup/tailscale/login", post(setup_login))
        .route("/setup/edge-host", post(setup_host))
        .route("/setup/done", axum::routing::put(setup_done))
        .route("/updates", get(updates_get))
        .route("/updates/check", post(updates_check))
        .route("/updates/channel", axum::routing::put(updates_channel))
        .route("/updates/download", post(updates_download))
        .route("/updates/upload", post(updates_upload))
        .route("/updates/apply", post(updates_apply))
        .route("/updates/rollback", post(updates_rollback))
        .route("/updates/packages/{file}", delete(updates_package_delete))
        .route("/updates/catalog", post(updates_catalog))
        .route("/updates/components/{project}", post(update_component))
        .route("/apps/{name}/update", post(update_app))
        .route("/openapi.json", get(|| async { Json(ApiDoc::openapi()) }))
        // the panel login: ceremonies, devices, sessions
        .nest("/auth", crate::login_api::routes(svc.login.clone()));
    // the login gate in front of every route and the static fallback, on every listener this router is served on; the
    // trace layer stays outside it, so a refused request is traced as well
    let gate = crate::login::Gate { login: svc.login.clone(), key: internal_token(&svc.cfg.internal_token_path()).ok().map(std::sync::Arc::new) };
    Router::new()
        .nest("/api", api)
        // the login page: the page and its two files, from the binary
        .route("/login", get(crate::login_api::login_page))
        .route("/login/", get(crate::login_api::login_page))
        .route("/login/{*rest}", get(crate::login_api::login_file))
        .fallback(desktop)
        .layer(axum::extract::DefaultBodyLimit::max(crate::files::MAX_UPLOAD))
        .layer(axum::middleware::from_fn_with_state(svc.clone(), crate::i18n::heed))
        .layer(axum::middleware::from_fn_with_state(gate, crate::login::gate))
        .layer(axum::middleware::from_fn(crate::i18n::speak))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(svc)
}

async fn desktop(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match Desktop::get(path).or_else(|| if path.contains('.') { None } else { Desktop::get("index.html") }) {
        Some(f) => {
            if let Some(m) = (path == "manifest.webmanifest").then(|| crate::i18n::manifest(&f.data)).flatten() { return ([(header::CONTENT_TYPE, "application/manifest+json"), (header::CACHE_CONTROL, "no-cache")], m).into_response() }
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
            ([(header::CONTENT_TYPE, mime.as_ref()), (header::CACHE_CONTROL, cache)], f.data.into_owned()).into_response()
        }
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

#[utoipa::path(get, path = "/api/status", responses((status = 200, body = SystemStatus)))]
async fn status(State(s): State<Service>, headers: axum::http::HeaderMap, caller: Option<axum::Extension<crate::login::Caller>>) -> Result<Response, ApiError> {
    // the panel login: the route is public — the installer and the update watchdog wait on it — but with the login on, a
    // caller without a session or the install key learns only the version: the full status names the installation's
    // addresses, projects, the Coder administrator and what is open on the host. Nor does it mark the owner present.
    let stranger = matches!(caller.as_ref().map(|c| &c.0), None | Some(crate::login::Caller::Anonymous));
    if stranger && s.login.mode() == crate::config::PanelLogin::Enforce {
        return Ok(([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({ "version": crate::updates::VERSION, "build": crate::updates::build_id(), "login": "required" }))).into_response());
    }
    // presence: a visible Desktop tab polls the status with this header; without it a minute and a half — and the person
    // is "away"; on a listener behind the install key the mark counts only with the key (`loopback_key`)
    if headers.get(PRESENCE_HEADER).and_then(|v| v.to_str().ok()) == Some("visible") { s.agents.touch_presence(); }
    Ok(Json(s.status().await?).into_response())
}

#[derive(Deserialize)]
struct DaysQuery { #[serde(default = "d_days")] days: u64 }
fn d_days() -> u64 { 30 }
/// LLM expense ledger for the last `days` days: total, by project, by model, by day.
async fn usage_summary(State(s): State<Service>, Query(q): Query<DaysQuery>) -> R<UsageSummary> {
    let since = crate::agents::now_ms().saturating_sub(q.days.clamp(1, 3650) * 86_400_000);
    Ok(Json(s.store.usage_summary(since)?))
}
/// Expense ledger as CSV: a row per turn — ISO time, workspace, session, engine, model, tokens, cost; UTF-8 with BOM.
async fn usage_csv(State(s): State<Service>, Query(q): Query<DaysQuery>) -> Result<axum::response::Response, ApiError> {
    let since = crate::agents::now_ms().saturating_sub(q.days.clamp(1, 3650) * 86_400_000);
    let out = usage_csv_text(&s.store.usage_rows(since)?);
    let name = format!("usage-{}d.csv", q.days.clamp(1, 3650));
    Ok(([(axum::http::header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))], out).into_response())
}
/// A text cell of the CSV. The engine and the model come from a workspace's ledger, and a spreadsheet takes a cell that
/// starts with `=`, `+`, `-`, `@`, a tab or CR for a formula: such a cell gets a leading `'`.
fn csv_cell(v: &str) -> String {
    let v = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{v}") } else { v.to_string() };
    if v.contains([',', '"', '\n', '\r']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v }
}
fn usage_csv_text(rows: &[UsageRow]) -> String {
    let mut out = String::from("\u{feff}time,workspace,session,agent,model,input,output,cache_read,cache_create,cost_usd,duration_ms,source\n");
    for r in rows {
        let ts = time::OffsetDateTime::from_unix_timestamp((r.ts / 1000) as i64).ok().and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok()).unwrap_or_default();
        out.push_str(&format!("{},{},{},{},{},{},{},{},{},{:.6},{},{}\n", ts, csv_cell(&r.project), csv_cell(&r.session), csv_cell(&r.agent), csv_cell(r.model.as_deref().unwrap_or("")), r.input, r.output, r.cache_read, r.cache_create, r.cost_usd, r.duration_ms.map(|d| d.to_string()).unwrap_or_default(), csv_cell(&r.source)));
    }
    out
}
/// Phone subscription to core notifications: ntfy server, topic, user, password (the secret — only on this request).
async fn agents_notify(State(s): State<Service>) -> R<serde_json::Value> { Ok(Json(s.notify_settings().await?)) }
/// Notification from the "Agents" service (routines): an event into the feed always, a push to ntfy — by the
/// Desktop presence rule (`force` — always). Body: {project, title, body, tag?, force?}.
async fn agents_notify_push(State(s): State<Service>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    let f = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let (project, title, text) = (f("project"), f("title"), f("body"));
    if title.is_empty() { return Err(anyhow::anyhow!(said!("a notification must be an object {{project, title, body, tag?, force?}}")).into()); }
    let tag = { let t = f("tag"); if t.is_empty() { "bell".to_string() } else { t } };
    let project = if project.is_empty() { "agents".to_string() } else { project };
    let force = body.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    let pushed = if force {
        match s.ntfy_push(&title, &text, &tag).await { Ok(()) => { let _ = s.store.event("agent", &project, &format!("{title}: {text}")); true } Err(e) => { let _ = s.store.event("agent", &project, &t!("{title}: {text} (the push was not sent: {e:#})")); false } }
    } else { s.notify_agent(&project, &title, &text, &tag).await; s.agents.desktop_away() };
    Ok(Json(serde_json::json!({ "ok": true, "pushed": pushed, "away": s.agents.desktop_away() })))
}
/// Cache of agent session summaries of all running workspaces and Desktop presence (the push goes when
/// `away`).
async fn agents_all(State(s): State<Service>) -> R<serde_json::Value> {
    let projects = s.agents.cache.read().unwrap().clone();
    Ok(Json(serde_json::json!({ "away": s.agents.desktop_away(), "presence_seen_ms": s.agents.presence_seen_ms(), "projects": projects })))
}

#[utoipa::path(get, path = "/api/events", responses((status = 200, body = Vec<Event>)))]
async fn events(State(s): State<Service>) -> R<Vec<Event>> { Ok(Json(s.store.recent_events(100)?)) }

#[utoipa::path(get, path = "/api/projects", responses((status = 200, body = Vec<ProjectView>)))]
async fn list_projects(State(s): State<Service>, Query(q): Q) -> R<Vec<ProjectView>> {
    // service projects (`hidden`, e.g. the scratch of quick chats) and owner's servers (kind host) — only with ?all=1:
    // Desktop lists workspaces here, the "Agents" service asks for everything
    let all = matches!(q.get("all").map(String::as_str), Some("1") | Some("true"));
    Ok(Json(s.projects().await?.into_iter().filter(|p| all || (!p.spec.hidden && p.kind != "host")).collect()))
}

#[utoipa::path(get, path = "/api/projects/{name}", responses((status = 200, body = ProjectView)))]
async fn get_project(State(s): State<Service>, Path(name): Path<String>) -> R<ProjectView> { Ok(Json(s.project(&name).await?)) }

/// Create or change a project = write `project.yaml` and apply.
#[utoipa::path(post, path = "/api/projects", request_body = ProjectSpec, responses((status = 200, body = ProjectView)))]
async fn apply_project(State(s): State<Service>, Json(spec): Json<ProjectSpec>) -> R<ProjectView> { Ok(Json(detached(async move { s.project_apply(spec).await }).await?)) }

#[utoipa::path(delete, path = "/api/projects/{name}", responses((status = 204)))]
async fn delete_project(State(s): State<Service>, Path(name): Path<String>) -> Result<StatusCode, ApiError> {
    detached(async move { s.project_delete(&name).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `?template=keep` — the host's wake of a stopped workspace (the "Agents" service, botwake.rs): a template that is behind is
/// not updated, the start goes on the version the workspace has. Without it — the owner's start, as it was: a template that is
/// behind is updated first. A core of before reads no query here: it updates.
#[utoipa::path(post, path = "/api/projects/{name}/workspace/start", params(("template" = Option<String>, Query)), responses((status = 200, body = ProjectView)))]
async fn workspace_start(State(s): State<Service>, Path(name): Path<String>, Query(q): Q) -> R<ProjectView> {
    let update = q.get("template").map(String::as_str) != Some("keep");
    Ok(Json(detached(async move { s.workspace_transition_as(&name, "start", update).await }).await?))
}

#[utoipa::path(post, path = "/api/projects/{name}/workspace/stop", responses((status = 200, body = ProjectView)))]
async fn workspace_stop(State(s): State<Service>, Path(name): Path<String>) -> R<ProjectView> { Ok(Json(detached(async move { s.workspace_transition(&name, "stop").await }).await?)) }

/// The workspace network of a project: `ProjectNetView` plus its chain and the rules in it.
async fn project_network_get(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> { Ok(Json(s.ws_net_project_detail(&name).await?)) }

#[derive(Deserialize)]
struct NetBody { exceptions: Vec<NetException> }
/// Replace the project's exceptions (`{exceptions: [{to, port, note}]}`, at most 16); answers like the GET. An exception
/// that does not pass the check — 400, nothing changed; the check against Docker's networks cannot be made now — 503,
/// nothing changed.
async fn project_network_put(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<NetBody>) -> Result<Response, ApiError> {
    let (svc, n) = (s.clone(), name.clone());
    match detached(async move { svc.project_set_network(&n, b.exceptions).await }).await {
        // the check against Docker's networks could not be made: nothing saved, try again later
        Err(e) if crate::i18n::en(&e.0).contains("try again later") => return Ok((StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({ "error": format!("{:#}", e.0) }))).into_response()),
        r => { r?; }
    }
    Ok(Json(s.ws_net_project_detail(&name).await?).into_response())
}

#[derive(Deserialize, ToSchema)]
pub struct GrantBody { pub capability: String, // / which provider to use (default — the one other projects already use, otherwise the first by name)
    #[serde(default)] pub app: Option<String> }

#[utoipa::path(post, path = "/api/projects/{name}/grants", request_body = GrantBody, responses((status = 200, body = ProjectView)))]
async fn grant(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<GrantBody>) -> R<ProjectView> { Ok(Json(detached(async move { s.grant(&name, &b.capability, b.app.as_deref()).await }).await?)) }

#[utoipa::path(delete, path = "/api/projects/{name}/grants/{capability}", responses((status = 200, body = ProjectView)))]
async fn revoke(State(s): State<Service>, Path((name, cap)): Path<(String, String)>) -> R<ProjectView> { Ok(Json(detached(async move { s.revoke(&name, &cap).await }).await?)) }

#[utoipa::path(get, path = "/api/apps", responses((status = 200, body = Vec<AppView>)))]
async fn list_apps(State(s): State<Service>) -> R<Vec<AppView>> { Ok(Json(s.apps().await?)) }

#[utoipa::path(post, path = "/api/apps/{name}/install", responses((status = 200, body = AppView)))]
async fn install_app(State(s): State<Service>, Path(name): Path<String>) -> R<AppView> { Ok(Json(detached(async move { s.app_install(&name).await }).await?)) }

#[derive(Deserialize, ToSchema)]
pub struct RemoveQuery {
    /// Delete together with the data in tank/apps, secrets and overrides.
    pub purge: Option<bool>,
}

#[utoipa::path(delete, path = "/api/apps/{name}", responses((status = 204)))]
async fn remove_app(State(s): State<Service>, Path(name): Path<String>, Query(q): Query<RemoveQuery>) -> Result<StatusCode, ApiError> {
    let purge = q.purge.unwrap_or(false);
    detached(async move { s.app_remove(&name, purge).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Long mutating operations run in a separate task: if the client dropped the connection (closed the tab, the network
/// changed), axum cancels the handler future, and the operation would be left halfway — the stack torn down, the record and
/// data still there.
// ---- Agent Runtime: agentd and terminals ----
/// Restart agentd in a workspace: live conversations come back by themselves (agentd
/// auto-resume).
async fn agentd_restart(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> {
    let inst = s.workspace_instance(&name).await;
    s.incus.exec(&inst, &["systemctl", "restart", "cloudos-agentd"]).await.map_err(|e| anyhow::anyhow!(said!("restarting agentd in {name}: {e:#}")))?;
    s.store.event("agentd", &name, t!("agentd restart (API request)"))?;
    Ok(Json(serde_json::json!({ "restarted": true })))
}
async fn agentd_health(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.health().await?)) }

// ---- owner's servers: records, the install script, registration, probes, agentd update ----
async fn hosts_list(State(s): State<Service>) -> R<Vec<HostView>> { Ok(Json(s.hosts()?)) }
#[derive(Deserialize)]
struct HostAddBody { name: String, #[serde(default)] note: String }
async fn hosts_add(State(s): State<Service>, Json(b): Json<HostAddBody>) -> R<HostView> { Ok(Json(s.host_add(&b.name, &b.note)?)) }
async fn hosts_get(State(s): State<Service>, Path(name): Path<String>) -> R<HostView> { Ok(Json(s.host(&name)?)) }
#[derive(Deserialize)]
struct HostEditBody { #[serde(default)] note: Option<String>, #[serde(default)] llm_url: Option<String>, #[serde(default)] enabled: Option<bool> }
async fn hosts_edit(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<HostEditBody>) -> R<HostView> { Ok(Json(s.host_edit(&name, b.note, b.llm_url, b.enabled).await?)) }
async fn hosts_remove(State(s): State<Service>, Path(name): Path<String>) -> Result<StatusCode, ApiError> { s.host_remove(&name).await?; Ok(StatusCode::NO_CONTENT) }
/// A new one-time code and the install command (the old codes of the server stop working).
async fn hosts_code(State(s): State<Service>, Path(name): Path<String>) -> R<HostView> {
    let install = s.host_issue_code(&name)?;
    let h = s.store.get_host(&name)?.ok_or_else(|| anyhow::anyhow!(said!("server {name} not found")))?;
    Ok(Json(s.host_view(&h, Some(install))))
}
async fn hosts_probe(State(s): State<Service>, Path(name): Path<String>) -> R<HostView> {
    let h = s.store.get_host(&name)?.ok_or_else(|| anyhow::anyhow!(said!("server {name} not found")))?;
    let h = s.host_probe(&h).await;
    if h.online() { let _ = s.host_push_env(&h).await; }
    Ok(Json(s.host_view(&h, None)))
}
async fn hosts_update(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> { Ok(Json(detached(async move { s.host_update_agentd(&name).await }).await?)) }
/// The install script by a one-time code: plain text for `curl | bash`. A stranger may call it (the code is its secret): its
/// errors are logged quietly (`ApiError::respond`).
async fn hosts_install_script(State(s): State<Service>, Path(code): Path<String>) -> Response {
    match s.host_install_script(&code) {
        Ok(script) => ([(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], script).into_response(),
        Err(e) => ApiError(e).respond(Some(("hosts/install", &s.login.failures))),
    }
}
/// The agentd binary embedded in the core (by the same code; only the core's own architecture is built).
async fn hosts_install_binary(State(s): State<Service>, Path(code): Path<String>, Query(q): Q) -> Response {
    let r = (|| -> anyhow::Result<Response> {
        s.host_by_code(&code)?;
        let arch = q.get("arch").map(String::as_str).unwrap_or(std::env::consts::ARCH);
        if arch != std::env::consts::ARCH { anyhow::bail!(said!("there is no agentd build for {arch}: the core is built for {}", std::env::consts::ARCH)) }
        let bin = crate::agentd::host_binary().ok_or_else(|| anyhow::anyhow!(said!("cloudos-agentd is not built into the core")))?;
        Ok(([(axum::http::header::CONTENT_TYPE, "application/octet-stream"), (axum::http::header::CONTENT_DISPOSITION, "attachment; filename=\"cloudos-agentd\"")], bin.into_owned()).into_response())
    })();
    r.unwrap_or_else(|e| ApiError(e).respond(Some(("hosts/install/agentd", &s.login.failures))))
}
/// The installer registers the server: the bearer is the server's token, the body carries the address and facts.
async fn hosts_register(State(s): State<Service>, headers: axum::http::HeaderMap, Json(b): Json<crate::hosts::RegisterBody>) -> Response {
    let bearer = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").trim().to_string();
    match s.host_register(&bearer, b).await { Ok(v) => Json(v).into_response(), Err(e) => ApiError(e).respond(Some(("hosts/register", &s.login.failures))) }
}
/// Terminals of a workspace: one whose id (or whose conversation's id) is not plain, or that is over its budget, is not
/// passed on (`agentd::take_list`).
async fn pty_list(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> {
    Ok(Json(serde_json::Value::Array(s.agentd_client(&name).await?.ptys(&name).await?.unwrap_or_default())))
}
async fn pty_create(State(s): State<Service>, Path(name): Path<String>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(crate::agentd::created(s.agentd_client(&name).await?.pty_create(&body).await?)?)) }
/// One terminal: refused when its id or its conversation's id is not plain.
async fn pty_get(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> {
    Ok(Json(crate::agentd::plain_one(&name, "terminals", s.agentd_client(&name).await?.pty(&id).await?, &crate::agentd::PTY_IDS)?))
}
async fn pty_resize(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.pty_resize(&id, &body).await?)) }
async fn pty_delete(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> Result<StatusCode, ApiError> {
    Ok(StatusCode::from_u16(s.agentd_client(&name).await?.pty_delete(&id).await?).unwrap_or(StatusCode::NO_CONTENT))
}

/// Desktop ↔ cloudd ↔ agentd: frames are forwarded as is in both directions (terminal protocol v1 is described
/// in agentd).
async fn pty_ws(State(s): State<Service>, Path((name, id)): Path<(String, String)>, tie: Tied, ws: axum::extract::ws::WebSocketUpgrade) -> Result<Response, ApiError> {
    agentd_ws(&s, &name, &format!("/v1/ptys/{id}/ws"), ws, tie.map(|t| t.0)).await
}

/// Agent browser: headless Chromium in the workspace — status, enable/disable, install, screencast
async fn browser_status(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get("/v1/browser").await?)) }
#[derive(serde::Deserialize)]
struct BrowserSet { enabled: bool }
async fn browser_set(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<BrowserSet>) -> R<serde_json::Value> {
    let c = s.agentd_client(&name).await?;
    let v = c.post_slow(if b.enabled { "/v1/browser/enable" } else { "/v1/browser/disable" }, &serde_json::json!({}), 60).await?;
    let _ = s.store.event("workspace", &name, if b.enabled { t!("the agent browser was turned on") } else { t!("the agent browser was turned off") });
    Ok(Json(v))
}
async fn browser_install(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post("/v1/browser/install", &serde_json::json!({})).await?)) }
async fn browser_ws(State(s): State<Service>, Path(name): Path<String>, Query(q): Query<std::collections::HashMap<String, String>>, tie: Tied, ws: axum::extract::ws::WebSocketUpgrade) -> Result<Response, ApiError> {
    let path = match q.get("target") { Some(t) if !t.is_empty() => format!("/v1/browser/ws?target={}", t), _ => "/v1/browser/ws".to_string() };
    agentd_ws(&s, &name, &path, ws, tie.map(|t| t.0)).await
}

/// Workspace dev server preview: a port inside the workspace → an edge port route
async fn previews_list(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> {
    let list = s.previews(&name)?;
    Ok(Json(serde_json::json!({ "previews": list.iter().map(|p| serde_json::json!({ "project": p.project, "port": p.port, "edge_port": p.edge_port, "url": s.preview_url(p.edge_port), "created_at": p.created_at })).collect::<Vec<_>>() })))
}
#[derive(serde::Deserialize)]
struct PreviewBody { port: u16 }
async fn previews_add(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<PreviewBody>) -> R<serde_json::Value> {
    let p = s.preview_add(&name, b.port).await?;
    Ok(Json(serde_json::json!({ "project": p.project, "port": p.port, "edge_port": p.edge_port, "url": s.preview_url(p.edge_port), "created_at": p.created_at })))
}
async fn previews_remove(State(s): State<Service>, Path((name, port)): Path<(String, u16)>) -> Result<StatusCode, ApiError> {
    Ok(if s.preview_remove(&name, port).await? { StatusCode::NO_CONTENT } else { StatusCode::NOT_FOUND })
}

/// Workspace registry change hub: session and terminal snapshots from agentd — each frame checked on the way
/// (`agentd::event_frame`: no entries with ids that are not plain or over their budget, nothing above 8 MiB, nothing
/// that is not a JSON object) and at most 10 snapshots a second (`relay_events`).
async fn events_ws(State(s): State<Service>, Path(name): Path<String>, tie: Tied, ws: axum::extract::ws::WebSocketUpgrade) -> Result<Response, ApiError> {
    let upstream = s.agentd_client(&name).await?.ws_connect("/v1/events", crate::agentd::WS_EVENTS_MSG_MAX).await?;
    Ok(relay_upgrade(ws, upstream, Some(name), tie.map(|t| t.0)))
}

fn query_string(q: &std::collections::HashMap<String, String>) -> String {
    if q.is_empty() { return String::new() }
    let parts: Vec<String> = q.iter().filter(|(k, _)| k.as_str() != "token").map(|(k, v)| format!("{}={}", k, urlencoding::encode(v))).collect();
    format!("?{}", parts.join("&"))
}

/// Shared WebSocket proxy to agentd: terminals and session event
/// streams.
async fn agentd_ws(s: &Service, name: &str, path: &str, ws: axum::extract::ws::WebSocketUpgrade, tie: Option<crate::login::Tie>) -> Result<Response, ApiError> {
    let upstream = s.agentd_client(name).await?.ws_connect(path, crate::agentd::WS_MSG_MAX).await?;
    Ok(relay_upgrade(ws, upstream, None, tie))
}

/// The tie of a connection to the session that let it in (`login::Tie`): the gate puts one on a request only while the login
/// is enforced.
pub(crate) type Tied = Option<axum::Extension<crate::login::Tie>>;

/// A WebSocket relayed to agentd both ways (`pty_relay`) — ended with the session that let it in, when there is one
/// ; without one, as it always was.
pub(crate) fn relay_upgrade(ws: axum::extract::ws::WebSocketUpgrade, upstream: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, events: Option<String>, tie: Option<crate::login::Tie>) -> Response {
    ws.on_upgrade(move |sock| async move { crate::login::until_ended(tie, pty_relay(sock, upstream, events)).await; })
}

// ---- agent sessions: a one-to-one proxy to agentd ----
type Q = Query<std::collections::HashMap<String, String>>;
/// Conversations of a workspace: one whose id (or whose TUI terminal's id) is not plain, or that is over its budget, is
/// not passed on (`agentd::take_list`).
async fn session_list(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> {
    Ok(Json(serde_json::Value::Array(s.agentd_client(&name).await?.sessions(&name).await?.unwrap_or_default())))
}
/// Session creation: the account from the body (`account`, `""` — no account) or the project default is materialized in
/// the workspace, its variables and `unset` travel to agentd with the request.
/// `silent: true` is a word to the core alone: the ends of this chat's turns are not told (`AgentsState::silence`) — a new chat or one brought back; without it they are from then on.
async fn session_create(State(s): State<Service>, Path(name): Path<String>, Json(mut body): Json<serde_json::Value>) -> R<serde_json::Value> {
    let silent = body.as_object_mut().and_then(|b| b.remove("silent")) == Some(serde_json::json!(true));
    s.resolve_session_account(&name, &mut body).await?;
    let made = session_create_at(&s.agentd_client(&name).await?, &body).await?;
    if let Some(id) = made.get("id").and_then(|i| i.as_str()) { if silent { s.agents.silence(&s.store, &name, id); } else { s.agents.speak(&s.store, &name, id); } }
    Ok(Json(made))
}
/// The adapter makes the conversation; an id that is not plain is a 502 and nothing of the answer goes on.
pub(crate) async fn session_create_at(c: &crate::agentd::AgentdClient, body: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
    crate::agentd::created(c.post("/v1/sessions", body).await?)
}

// ---- agent accounts ----
/// "Agents" canvas layout: kv `agents.layout`, shared across all of the owner's devices. Spending
/// limits: a mirror of the service's `settings.limits` and the state with the 24 h usage
async fn budgets_get(State(s): State<Service>) -> R<Vec<crate::budgets::Budget>> { Ok(Json(s.budgets()?)) }
async fn budgets_put(State(s): State<Service>, Json(list): Json<Vec<crate::budgets::Budget>>) -> Result<StatusCode, ApiError> { s.put_budgets(&list)?; Ok(StatusCode::NO_CONTENT) }
async fn budgets_state(State(s): State<Service>) -> R<Vec<crate::budgets::BudgetState>> { Ok(Json(s.budgets_state()?)) }
async fn agents_layout_get(State(s): State<Service>) -> R<serde_json::Value> {
    Ok(Json(s.store.get_kv("agents.layout")?.unwrap_or(serde_json::json!({}))))
}
async fn agents_layout_put(State(s): State<Service>, Json(body): Json<serde_json::Value>) -> Result<StatusCode, ApiError> {
    if !body.is_object() { return Err(anyhow::anyhow!(said!("the layout must be an object {{cards, cols}}")).into()); }
    if body.to_string().len() > 64 * 1024 { return Err(anyhow::anyhow!(said!("the layout is too large (64 KB)")).into()); }
    s.store.put_kv("agents.layout", &body)?;
    Ok(StatusCode::NO_CONTENT)
}
/// Workspace policy for Claude Code: whether the permission bypass mode is allowed (managed-settings). A change applies to all
/// running workspaces at once and to new ones at agentd deploy; live Claude processes read the file at start — they need a
/// restart.
async fn agents_policy_get(State(s): State<Service>) -> R<serde_json::Value> {
    Ok(Json(serde_json::json!({ "bypass": crate::agentd::policy_bypass(&s.store), "deny": crate::agentd::policy_deny(&s.store), "talk": crate::agentd::policy_talk(&s.store) })))
}
/// `{bypass?, deny?, deny_add?, deny_remove?, talk?}`: what is not given stays as it was (`agentd::policy_change`). `talk` — the
/// conversations by voice (`agentd::policy_talk`). `deny` — the MCP rules every Claude profile of every workspace must not pass
/// (a claude.ai connector competing with a server connected as the installation); the settings' buttons add or take out one rule
/// at a time
async fn agents_policy_put(State(s): State<Service>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    let (bypass, deny) = crate::agentd::policy_change(crate::agentd::policy_bypass(&s.store), crate::agentd::policy_deny(&s.store), &body)?;
    let talk = body.get("talk").and_then(|t| t.as_bool()).unwrap_or_else(|| crate::agentd::policy_talk(&s.store));
    s.store.put_kv("agents.policy", &serde_json::json!({ "bypass": bypass, "deny": deny, "talk": talk }))?;
    let changed = s.apply_agents_policy().await?;
    Ok(Json(serde_json::json!({ "bypass": bypass, "deny": deny, "talk": talk, "applied": changed })))
}
/// Subscription limits: all subscription accounts in parallel, 60 s cache, `?refresh=1`
/// — anew.
async fn accounts_limits(State(s): State<Service>, Query(q): Q) -> R<serde_json::Value> {
    let refresh = matches!(q.get("refresh").map(|v| v.as_str()), Some("1") | Some("true"));
    Ok(Json(serde_json::json!({ "limits": s.all_limits(refresh).await })))
}
async fn account_limits(State(s): State<Service>, Path(id): Path<String>, Query(q): Q) -> R<serde_json::Value> {
    let refresh = matches!(q.get("refresh").map(|v| v.as_str()), Some("1") | Some("true"));
    Ok(Json(serde_json::to_value(s.account_limits(&id, refresh).await).map_err(anyhow::Error::from)?))
}
async fn accounts_list(State(s): State<Service>) -> R<serde_json::Value> {
    let mut defaults = serde_json::Map::new(); let mut defaults_of: Vec<(String, Option<String>)> = Vec::new();
    for st in s.store.list_projects()? {
        let id = s.project_account(&st.name)?; defaults_of.push((st.name.clone(), id.clone()));
        if let Some(id) = id { defaults.insert(st.name, serde_json::Value::String(id)); }
    }
    // `auto` — the account a conversation gets when it names none, for the engines that pick one by themselves, per project:
    // the agent card offers the models of the account a run will get and names it (Antigravity) Codex accounts made before
    // identities get theirs here, at the first look
    if let Err(e) = s.accounts_backfill_identity() { tracing::warn!("accounts: the identities of the Codex sign-ins were not filled in: {e:#}"); }
    let list = s.accounts()?;
    let mut agy = serde_json::Map::new();
    for (project, default) in &defaults_of {
        if let Some(id) = crate::accounts::agy_account_of_project(default.as_deref(), &list, &|id| s.account_blocked_until(id).is_some()) { agy.insert(project.clone(), serde_json::Value::String(id)); }
    }
    Ok(Json(serde_json::json!({ "accounts": accounts_view(&list), "defaults": defaults, "blocked": s.blocked_accounts(), "auto": { "antigravity": agy } })))
}
/// The account list as the browser gets it: each account without its identity (`has_identity` instead), and one that
/// shares its identity with an older account marked `duplicate_of` the older one's id.
fn accounts_view(list: &[crate::accounts::Account]) -> Vec<serde_json::Value> {
    let dups = crate::accounts::duplicates(list);
    list.iter().map(|a| {
        let mut v = a.public();
        if let Some(orig) = dups.get(&a.id) { v["duplicate_of"] = serde_json::Value::String(orig.clone()); }
        v
    }).collect()
}
async fn account_update(State(s): State<Service>, Path(id): Path<String>, Json(body): Json<crate::accounts::AccountPatch>) -> R<serde_json::Value> { Ok(Json(s.account_update(&id, body)?.public())) }
async fn account_create(State(s): State<Service>, Json(body): Json<crate::accounts::AccountCreate>) -> R<serde_json::Value> { Ok(Json(s.account_create(body)?.public())) }
/// A sign-in taken from a workspace; a terminal sign-in that failed is a 422 with `{ error, login }` — `login` the
/// `LoginFailure` (exit code, the file that is not there, the last lines, the CLI's version).
async fn account_import(State(s): State<Service>, Json(body): Json<crate::accounts::AccountImport>) -> Result<Response, ApiError> {
    match s.account_import(body).await {
        Ok(a) => Ok(Json(a.public()).into_response()),
        Err(e) => match e.downcast_ref::<crate::accounts::LoginFailure>() {
            Some(f) => Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(serde_json::json!({ "error": f.message, "login": f }))).into_response()),
            None => Err(e.into()),
        },
    }
}
async fn account_delete(State(s): State<Service>, Path(id): Path<String>) -> Result<StatusCode, ApiError> { s.account_delete(&id)?; Ok(StatusCode::NO_CONTENT) }
#[derive(Deserialize)]
struct OauthStartBody { provider: String, #[serde(default)] project: Option<String> }
/// Claude sign-in by link and code: a link with PKCE → the owner signs in on their device → `code#state` → tokens →
/// account. Antigravity: agy's own link from a hidden terminal in workspace `project` (without it — the first running
/// one).
async fn oauth_start(State(s): State<Service>, Json(b): Json<OauthStartBody>) -> R<serde_json::Value> {
    if b.provider == "antigravity" {
        let project = match b.project.filter(|p| !p.is_empty()) { Some(p) => p, None => s.running_project_names().await.into_iter().next().ok_or_else(|| anyhow::anyhow!(said!("no workspace is running for the sign-in terminal")))? };
        return Ok(Json(s.oauth_start_agy(&project).await?));
    }
    Ok(Json(s.oauth_start(&b.provider).await?))
}
#[derive(Deserialize)]
struct StateQuery { state: String }
async fn oauth_status(State(s): State<Service>, Query(q): Query<StateQuery>) -> R<serde_json::Value> { Ok(Json(s.oauth_status(&q.state).await?)) }
// ---- providers through the gate: OAuth sign-ins in the LLM proxy (Antigravity, Kimi, xAI, Codex, Claude,
// plugins) ----
async fn gate_auth(State(s): State<Service>) -> R<serde_json::Value> { Ok(Json(s.gate_auth_overview().await?)) }
#[derive(Deserialize)]
struct GateStartBody { app: String, provider: String }
async fn gate_auth_start(State(s): State<Service>, Json(b): Json<GateStartBody>) -> R<serde_json::Value> { Ok(Json(s.gate_auth_start(&b.app, &b.provider).await?)) }
#[derive(Deserialize)]
struct GateStateQuery { app: String, state: String }
async fn gate_auth_status(State(s): State<Service>, Query(q): Query<GateStateQuery>) -> R<serde_json::Value> { Ok(Json(s.gate_auth_status(&q.app, &q.state).await?)) }
/// The owner closed the sign-in dialog: the proxy drops the started sign-in.
async fn gate_auth_cancel(State(s): State<Service>, Query(q): Query<GateStateQuery>) -> R<serde_json::Value> { Ok(Json(s.gate_auth_cancel(&q.app, &q.state).await?)) }
#[derive(Deserialize)]
struct GateCallbackBody { app: String, state: String, redirect_url: String }
async fn gate_auth_callback(State(s): State<Service>, Json(b): Json<GateCallbackBody>) -> R<serde_json::Value> { Ok(Json(s.gate_auth_callback(&b.app, &b.state, &b.redirect_url).await?)) }
#[derive(Deserialize)]
struct GateLoginQuery { app: String, name: String }
async fn gate_login_delete(State(s): State<Service>, Query(q): Query<GateLoginQuery>) -> Result<StatusCode, ApiError> { s.gate_login_delete(&q.app, &q.name).await?; Ok(StatusCode::NO_CONTENT) }
#[derive(Deserialize)]
struct GateLoginStatusBody { app: String, name: String, disabled: bool }
async fn gate_login_status(State(s): State<Service>, Json(b): Json<GateLoginStatusBody>) -> R<serde_json::Value> { Ok(Json(s.gate_login_disabled(&b.app, &b.name, b.disabled).await?)) }
#[derive(Deserialize)]
struct GateModelsQuery { #[serde(default)] app: Option<String>, #[serde(default)] project: Option<String> }
async fn gate_models(State(s): State<Service>, Query(q): Query<GateModelsQuery>) -> R<serde_json::Value> { Ok(Json(s.gate_models(q.app.as_deref(), q.project.as_deref()).await?)) }
#[derive(Deserialize)]
struct GatePluginBody { app: String, id: String, #[serde(default)] enabled: Option<bool> }
async fn gate_plugin_install(State(s): State<Service>, Json(b): Json<GatePluginBody>) -> R<serde_json::Value> { Ok(Json(s.gate_plugin_install(&b.app, &b.id).await?)) }
async fn gate_plugin_enabled(State(s): State<Service>, Json(b): Json<GatePluginBody>) -> R<serde_json::Value> { Ok(Json(s.gate_plugin_enabled(&b.app, &b.id, b.enabled.unwrap_or(true)).await?)) }
#[derive(Deserialize)]
struct GatePluginsGlobalBody { app: String, #[serde(default)] enabled: Option<bool> }
/// The proxy's global switch of plugins (`plugins.enabled`).
async fn gate_plugins_global(State(s): State<Service>, Json(b): Json<GatePluginsGlobalBody>) -> R<serde_json::Value> { Ok(Json(s.gate_plugins_switch(&b.app, b.enabled.unwrap_or(true)).await?)) }
async fn oauth_finish(State(s): State<Service>, Json(b): Json<crate::accounts::OauthFinish>) -> R<serde_json::Value> { Ok(Json(s.oauth_finish(b).await?.public())) }
async fn pty_input(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> Result<StatusCode, ApiError> {
    s.agentd_client(&name).await?.post(&format!("/v1/ptys/{id}/input"), &body).await?; Ok(StatusCode::NO_CONTENT)
}
async fn session_thinking(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/thinking"), &body).await?)) }
async fn session_tier(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/tier"), &body).await?)) }
async fn session_cache(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/cache"), &body).await?)) }
#[derive(Deserialize)]
struct LoginBody { provider: String, project: String }
/// Subscription sign-in from "Agents" without a browser on the server: a terminal in the workspace with `claude auth login` /
/// `codex login --device-auth` and a separate configuration directory; the CLI prints a link, the owner opens it on their device
/// and pastes the code back. After the terminal exits the UI imports the sign-in from that directory (`/accounts/import {dir}`).
async fn account_login(State(s): State<Service>, Json(b): Json<LoginBody>) -> R<serde_json::Value> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let title = match b.provider.as_str() {
        "claude" => t!("Claude sign-in"),
        "codex" => t!("Codex sign-in"),
        "antigravity" => t!("Antigravity sign-in"),
        other => return Err(anyhow::anyhow!(said!("sign-in: claude | codex | antigravity, got {other}")).into()),
    };
    let dir = format!("/home/coder/.cloudos/logins/{}-{stamp}", b.provider);
    let cmd = crate::accounts::login_terminal_cmd(&b.provider, &dir).ok_or_else(|| anyhow::anyhow!(said!("sign-in: claude | codex | antigravity, got {}", b.provider)))?;
    let body = serde_json::json!({ "cmd": ["bash", "-lic", cmd], "cwd": "/home/coder", "title": title });
    // the directories of earlier sign-ins of Claude and Codex older than an hour go first; Antigravity's watcher
    // removes its own
    if matches!(b.provider.as_str(), "claude" | "codex") { s.login_dirs_sweep(&b.project).await; }
    // the terminal's id names a kv key and a watch below: one that is not plain stops here
    let pty = crate::agentd::created(s.agentd_client(&b.project).await?.pty_create(&body).await?)?;
    let pty_id = pty.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
    // the import of the directory explains a failed sign-in with this terminal's exit code and last lines
    if let Err(e) = s.login_terminal_record(&b.project, &dir, &pty_id, &b.provider) { tracing::warn!("the sign-in terminal {pty_id} was not recorded: {e:#}"); }
    if b.provider == "antigravity" && !pty_id.is_empty() {
        let (s2, project, d, p) = (s.clone(), b.project.clone(), dir.clone(), pty_id.clone());
        tokio::spawn(async move { s2.agy_login_watch(project, d, p).await; });
    }
    Ok(Json(serde_json::json!({ "pty": pty.get("id"), "dir": dir, "project": b.project, "provider": b.provider })))
}
/// Antigravity sign-in state by terminal id: waiting | done (account) | error | cancelled | timeout
async fn account_login_status(State(s): State<Service>, Path(pty): Path<String>) -> R<serde_json::Value> {
    Ok(Json(s.store.get_kv(&format!("accounts.agylogin.{pty}"))?.unwrap_or(serde_json::json!({ "status": "unknown" }))))
}
/// Terminal text (the output tail without control sequences) — the UI cuts the sign-in link out of it
async fn pty_text(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/ptys/{id}/text")).await?)) }
#[derive(Deserialize)]
struct AccountBody { account: Option<String> }
async fn project_account_set(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<AccountBody>) -> Result<StatusCode, ApiError> {
    s.set_project_account(&name, b.account.as_deref().filter(|a| !a.is_empty()))?;
    Ok(StatusCode::NO_CONTENT)
}
/// Reassign the account of a running session: stop, wait for exit, bring up with resume and the new environment (same journal).
async fn session_account(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(b): Json<AccountBody>) -> R<serde_json::Value> {
    Ok(Json(s.reassign_session_account(&name, &id, b.account.as_deref().filter(|a| !a.is_empty()), false, false, None).await?))
}
#[derive(serde::Deserialize)]
struct NextAccountBody { #[serde(default)] account: Option<String>, #[serde(default)] pool: bool, #[serde(default)] agent: Option<String> }
/// The owner's new sign-in of a bot for a conversation it has open (agents botaccount.rs): `{account}` — that account, `""` or
/// none — the gate; `{pool: true}` — the core's choice, as for a new conversation that names none; `agent` — the bot's engine,
/// which the conversation's must be. Unlike `…/account`, nothing is stopped or started here: agentd writes it into the record at
/// once at rest, after the turn in one (failover.rs `next_session_account`). A path of its own: a core of before answers it with
/// no JSON of a switch, and the service reads that as "the core cannot yet" — a word added to `…/account` it would leave unread
/// and stop the conversation, a turn in flight cut.
async fn session_account_next(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(b): Json<NextAccountBody>) -> R<serde_json::Value> {
    Ok(Json(s.next_session_account(&name, &id, b.account.as_deref().filter(|a| !a.is_empty()), b.pool, b.agent.as_deref()).await?))
}
/// The owner's choice of another engine for a chat that goes on (enginemove.rs `session_engine`): `{agent, model?, effort?, tier?,
/// context_window?, account? | pool?, permission_mode?, wait_tasks?, scope?}` → `{switched: same | now | message, engine_next?, mode?, back?,
/// note?}` — the next message goes there, and so do the ones that wait in the chat's queue: with those the choice itself starts a turn. No
/// spending check all the same: they had it when they were sent.
async fn session_engine(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(b): Json<crate::enginemove::EngineBody>) -> R<serde_json::Value> { Ok(Json(s.session_engine(&name, &id, b).await?)) }
/// … and the choice taken back while it waits: `{dropped}`.
async fn session_engine_drop(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> { Ok(Json(s.session_engine_drop(&name, &id).await?)) }
/// Simulated limit hit (for a manual check) — relayed to agentd; the poller switches the account on the next round
async fn session_limit_hit(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/limit_hit"), &body).await?)) }
/// A grey line in the conversation from a service of this host ("the report was sent to Telegram"): the session's own
/// journal keeps it, the model does not see it.
async fn session_note(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/note"), &body).await?)) }
/// One conversation (`{info, pending, caps}`): refused when the id of the conversation or of its TUI terminal is not
/// plain; a queued message whose id is not plain is dropped.
async fn session_get(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> {
    Ok(Json(session_checked(&name, s.agentd_client(&name).await?.get(&format!("/v1/sessions/{id}")).await?)?))
}
pub(crate) fn session_checked(project: &str, mut v: serde_json::Value) -> anyhow::Result<serde_json::Value> {
    let info = v.get_mut("info").map(serde_json::Value::take).ok_or_else(|| anyhow::anyhow!(said!("the adapter returned a bad id")))?;
    v["info"] = crate::agentd::plain_one(project, "chats", info, &crate::agentd::SESSION_IDS)?;
    Ok(v)
}
/// Workspace MCP servers — the list and the rollout to the engines at agentd.
async fn project_mcp(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get("/v1/mcp").await?)) }
async fn project_mcp_set(State(s): State<Service>, Path(name): Path<String>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post_slow("/v1/mcp", &body, 120).await?)) }
/// MCP server health via `claude mcp list` — at agentd; not fast, 120 s timeout
async fn project_mcp_health(State(s): State<Service>, Path(name): Path<String>, Query(q): Q) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post_slow_get(&format!("/v1/mcp/health{}", query_string(&q)), 150).await?)) }
/// Search across workspace conversations — at agentd, the query as is.
async fn project_search(State(s): State<Service>, Path(name): Path<String>, Query(q): Q) -> R<serde_json::Value> {
    // hits name conversations: one whose id is not plain is not passed on; they are taken in entry by entry
    Ok(Json(s.agentd_client(&name).await?.get_with_lists(&format!("/v1/search{}", query_string(&q)), &name, crate::agentd::SEARCH_LISTS).await?))
}
/// Conversation download for reading (Markdown/JSON): the bytes are agentd's, the headers the core's own
/// (`download_response`).
async fn session_download(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Query(q): Q) -> Result<axum::response::Response, ApiError> {
    let (_, headers, body) = s.agentd_client(&name).await?.raw_get(&format!("/v1/sessions/{id}/download{}", query_string(&q))).await?;
    Ok(download_response(&headers, body))
}
/// One journal event in full (after a lightweight replay)
async fn session_event(State(s): State<Service>, Path((name, id, seq)): Path<(String, String, u64)>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/sessions/{id}/events/{seq}")).await?)) }
async fn session_events(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Query(q): Q) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/sessions/{id}/events{}", query_string(&q))).await?)) }
/// A turn: spending limits first (budgets.rs) — "stop" with an exhausted limit does not let it
/// through
async fn session_prompt(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { s.budget_check(&name).await?; Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/prompt"), &body).await?)) }
async fn session_permission(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/permission"), &body).await?)) }
async fn session_interrupt(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/interrupt"), &serde_json::json!({})).await?)) }
async fn session_mode(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/mode"), &body).await?)) }
async fn session_model(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/model"), &body).await?)) }
/// Own session name — relayed to agentd
async fn session_label(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/label"), &body).await?)) }
// "allow and retry" for a declined Antigravity tool call: relayed one-to-one to agentd — a turn, so after the spending limits
// (budgets.rs), as a prompt
async fn session_allow_retry(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { s.budget_check(&name).await?; Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/allow_retry"), &body).await?)) }
// Terminal mode: the agent's native TUI on the same conversation in the session PTY; POST attaches (the headless process
// is stopped), DELETE detaches. The terminal stream is the regular /ptys/{id}/ws.
/// The adapter answers with the new terminal: its id must be plain.
async fn session_tui(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    Ok(Json(crate::agentd::plain_one(&name, "terminals", crate::agentd::created(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/tui"), &body).await?)?, &crate::agentd::PTY_IDS)?))
}
async fn session_effort(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/effort"), &body).await?)) }
// Provider request for the composer (context, file suggestions, usage): Claude control_request / Codex JSON-RPC
async fn session_control(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/control"), &body).await?)) }
async fn fs_find(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/fs/find?{}", q.unwrap_or_default())).await?)) }
async fn session_tui_stop(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> Result<StatusCode, ApiError> {
    Ok(StatusCode::from_u16(s.agentd_client(&name).await?.delete(&format!("/v1/sessions/{id}/tui")).await?).unwrap_or(StatusCode::NO_CONTENT))
}

// Workspace files and git (the Files and Git renderings of the card): a proxy to agentd with the same
// query.
async fn fs_list(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/fs?{}", q.unwrap_or_default())).await?)) }
async fn fs_remove(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> Result<StatusCode, ApiError> {
    Ok(StatusCode::from_u16(s.agentd_client(&name).await?.delete(&format!("/v1/fs?{}", q.unwrap_or_default())).await?).unwrap_or(StatusCode::NO_CONTENT))
}
/// A workspace file through its adapter: the bytes are the adapter's, the headers the core's own (`adapter_file_response`).
async fn fs_read(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery, Query(params): Q) -> Result<Response, ApiError> {
    let (_, h, body) = s.agentd_client(&name).await?.raw_get(&format!("/v1/fs/file?{}", q.unwrap_or_default())).await?;
    let path = params.get("path").map(String::as_str).unwrap_or("");
    let download = matches!(params.get("download").map(String::as_str), Some("1") | Some("true"));
    Ok(adapter_file_response(path, download, &h, body))
}

// ---- bytes of a workspace in a browser ---- What a workspace wrote must never become a page of the control-plane site:
// a script in it would hold the whole API. The core decides how such bytes are shown — in place only a raster image;
// everything else (HTML, SVG, XML, text, PDF, unknown) as a download — and every answer carries `nosniff` and a sandbox
// policy, so even a browser that shows it gets an opaque origin without scripts. An adapter's own content type never
// goes on as it is.

/// Raster image types by extension: the only bytes of a workspace a browser may show in place.
fn raster_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// The content type of a file decided by the core from its name. SVG keeps its type so the image previews of the
/// Files windows (`<img>`, where an SVG runs no script) still draw it; it is never shown in place.
fn type_by_name(name: &str) -> &'static str {
    if let Some(t) = raster_type(name) { return t }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "svg" => "image/svg+xml",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        _ if crate::files::is_text(name) => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// An adapter's content type through the whitelist: Markdown, plain text, JSON, the raster types and SVG (shown
/// only as a download, see `type_by_name`); anything else — `application/octet-stream`.
fn type_from_adapter(ct: Option<&str>) -> &'static str {
    let essence = ct.and_then(|c| c.split(';').next()).map(|c| c.trim().to_ascii_lowercase()).unwrap_or_default();
    match essence.as_str() {
        "text/markdown" => "text/markdown; charset=utf-8",
        "text/plain" => "text/plain; charset=utf-8",
        "application/json" => "application/json; charset=utf-8",
        "image/svg+xml" => "image/svg+xml",
        "image/vnd.microsoft.icon" => "image/x-icon",
        e => ["image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "image/bmp", "image/x-icon"].into_iter().find(|t| *t == e).unwrap_or("application/octet-stream"),
    }
}

/// A file name fit for `Content-Disposition`: the last path segment, without quotes, backslashes, slashes or control
/// characters (CR, LF), at most 120 characters; `filename` keeps ASCII only, `filename*` carries the name in UTF-8.
fn disposition(inline: bool, name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = last.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/')).take(120).collect();
    let clean = if clean.trim().is_empty() { "file".to_string() } else { clean };
    let ascii: String = clean.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
    let mut d = format!("{}; filename=\"{ascii}\"", if inline { "inline" } else { "attachment" });
    if ascii != clean { d.push_str(&format!("; filename*=UTF-8''{}", urlencoding::encode(&clean))); }
    d
}

/// Bytes of a workspace as an answer with the core's own headers.
fn workspace_bytes(body: impl Into<axum::body::Body>, ctype: &str, inline: bool, name: &str) -> Response {
    let mut r = Response::new(body.into());
    let h = r.headers_mut();
    let v = |s: &str| axum::http::HeaderValue::from_str(s).unwrap_or(axum::http::HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_TYPE, v(ctype));
    h.insert(header::CONTENT_DISPOSITION, axum::http::HeaderValue::from_str(&disposition(inline, name)).unwrap_or(axum::http::HeaderValue::from_static("attachment")));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, axum::http::HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, axum::http::HeaderValue::from_static("sandbox"));
    h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    r
}

/// A file of the Files window (a workspace via Incus, or a host root): the type by its name, in place only a raster image.
fn file_response(name: &str, bytes: Vec<u8>) -> Response {
    let inline = raster_type(name).is_some();
    workspace_bytes(bytes, type_by_name(name), inline, name)
}

/// A workspace file through its adapter: a raster image by the requested name is shown in place (unless a download is
/// asked for) with the type the core gives it; anything else is a download with the adapter's type through the whitelist.
fn adapter_file_response(path: &str, download: bool, h: &reqwest::header::HeaderMap, body: axum::body::Bytes) -> Response {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = if name.is_empty() || name == "~" { "file" } else { name };
    match raster_type(name) {
        Some(t) => workspace_bytes(body, t, !download, name),
        None => workspace_bytes(body, type_from_adapter(h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())), false, name),
    }
}

/// The file name an adapter put into its `Content-Disposition`, if any (sanitized later by `disposition`).
fn disposition_name(h: &reqwest::header::HeaderMap) -> Option<String> {
    let v = h.get(header::CONTENT_DISPOSITION)?.to_str().ok()?;
    let rest = &v[v.find("filename=")? + "filename=".len()..];
    let name = match rest.strip_prefix('"') { Some(r) => r.split('"').next()?, None => rest.split(';').next()? };
    Some(name.trim().to_string()).filter(|n| !n.is_empty())
}

/// A conversation export: always a download, Markdown or JSON (whatever else the adapter claims becomes
/// `application/octet-stream`), the name the adapter gave sanitized.
fn download_response(h: &reqwest::header::HeaderMap, body: axum::body::Bytes) -> Response {
    let ctype = type_from_adapter(h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()));
    let name = disposition_name(h).unwrap_or_else(|| if ctype.starts_with("application/json") { "session.json".into() } else { "session.md".into() });
    workspace_bytes(body, ctype, false, &name)
}
async fn fs_write(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery, body: axum::body::Bytes) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.raw_put(&format!("/v1/fs/file?{}", q.unwrap_or_default()), body).await?)) }
async fn fs_mkdir(State(s): State<Service>, Path(name): Path<String>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post("/v1/fs/mkdir", &body).await?)) }
async fn fs_rename(State(s): State<Service>, Path(name): Path<String>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post("/v1/fs/rename", &body).await?)) }
async fn git_op(State(s): State<Service>, Path((name, op)): Path<(String, String)>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> R<serde_json::Value> {
    if !matches!(op.as_str(), "status" | "diff" | "log" | "branches" | "worktrees") { return Err(anyhow::anyhow!(said!("git: not found — {op}")).into()); }
    Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/git/{op}?{}", q.unwrap_or_default())).await?))
}
/// Git panel actions (agentd fs.rs): index, commit, branches, remote, worktrees, message suggestion; commit, push and merge — into the event
/// feed.
async fn git_op_post(State(s): State<Service>, Path((name, op)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    if !matches!(op.as_str(), "init" | "remote" | "stage" | "unstage" | "discard" | "commit" | "checkout" | "fetch" | "pull" | "push" | "worktrees/add" | "worktrees/remove" | "worktrees/merge" | "suggest") { return Err(anyhow::anyhow!(said!("git: not found — {op}")).into()); }
    let r = if op == "suggest" { s.agentd_client(&name).await?.post_slow(&format!("/v1/git/{op}"), &body, 150).await? } else { s.agentd_client(&name).await?.post(&format!("/v1/git/{op}"), &body).await? };
    let short = |v: &serde_json::Value| v.get("short").and_then(|x| x.as_str()).unwrap_or("").to_string();
    match op.as_str() {
        "commit" => { let _ = s.store.event("agent", &name, &t!("git: commit {} — {}", short(&r), r.get("subject").and_then(|x| x.as_str()).unwrap_or(""))); }
        "push" => { let _ = s.store.event("agent", &name, "git: push"); }
        "worktrees/merge" => { let _ = s.store.event("agent", &name, &t!("git: branch {} merged ({})", r.get("branch").and_then(|x| x.as_str()).unwrap_or("?"), r.get("commit").map(short).unwrap_or_default())); }
        _ => {}
    }
    Ok(Json(r))
}
/// The routes of a workspace bot's memory and items at agentd (`/v1/bots/{id}/…`, botmem.rs, botitems.rs): what may pass
/// is the bot's id and one of the shapes agentd serves, by method — anything else is "not found" here, before the
/// workspace is reached.
pub(crate) fn bots_op(method: &str, op: &str) -> bool {
    // the service's word to the workspace's agentd that the settings files of its bots are fresh (agentd botpause.rs): of no
    // one bot; and the service's read of where the workers of all its bots stand (agentd botprogress.rs); and its read of what
    // the bots of the workspace ask of the host (agentd botrequests.rs)
    if matches!((method, op), ("POST", "fresh") | ("GET", "progress") | ("GET", "requests")) { return true }
    let parts: Vec<&str> = op.split('/').collect();
    let Some((id, rest)) = parts.split_first() else { return false };
    if !(id.len() == 12 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))) { return false }
    let digits = |s: &str| (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let proposal = |s: &str| s.len() == 9 && s.starts_with('p') && s[1..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    // an item's number: the bot's own count, far below nine digits
    let item = |s: &str| (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    match (method, rest) {
        // (… and the bot's copies of a repository as its adapter looks at them now: agentd botcopies.rs)
        ("GET", ["context" | "history" | "diary" | "proposals" | "sleep" | "copies"]) => true,
        ("GET", ["history", ts]) => digits(ts),
        ("PUT", ["texts", name]) => matches!(*name, "soul" | "owner" | "memory"),
        ("POST", ["history", ts, "restore"]) => digits(ts),
        ("POST", ["proposals" | "sleep"]) => true,
        // the bot is being deleted: its chat's process stops
        ("POST", ["retire"]) => true,
        ("POST", ["sleep", "accept" | "reject"]) => true,
        ("POST", ["proposals", p, action]) => proposal(p) && matches!(*action, "accept" | "reject"),
        // a bot's items (agentd botitems.rs): the list the service keeps a copy of, one item with its events, and what the
        // owner does to an item — closes it, answers the question on it
        ("GET", ["items"]) => true,
        ("GET", ["items", n]) => item(n),
        ("POST", ["items", n, "close" | "answer"]) => item(n),
        // the host's inbox (agentd botinbox.rs): the owner's message delivered under the service's number, and what became of
        // the numbers (`?n=1,2,3`)
        ("GET" | "POST", ["inbox"]) => true,
        // the owner's "Stop everything" and the owner's end of a wait of the bot (agentd botpause.rs): a wait's id is the bot's
        // own count, a number the host may count with
        ("POST", ["stop"]) => true,
        ("POST", ["waits", w, "end"]) => digits(w) && w.len() <= 16,
        // the host's outcome of a request of the bot (agentd botrequests.rs): the request's number is the bot's own count, as a
        // wait's
        ("POST", ["requests", r, "outcome"]) => digits(r) && r.len() <= 16,
        _ => false,
    }
}

/// One call of a bot route to agentd: the query as it is (agentd reads only what it knows), the body as JSON.
pub(crate) async fn bots_forward(c: &crate::agentd::AgentdClient, method: &str, op: &str, query: Option<String>, body: Option<serde_json::Value>) -> anyhow::Result<serde_json::Value> {
    if !bots_op(method, op) { anyhow::bail!(said!("bot: not found — {op}")); }
    let path = format!("/v1/bots/{op}{}", query.filter(|q| !q.is_empty()).map(|q| format!("?{q}")).unwrap_or_default());
    let body = body.unwrap_or_else(|| serde_json::json!({}));
    // the sleep is one call of a model: it waits longer than the client's 10 s
    let sleep = op.split('/').nth(1) == Some("sleep") && op.split('/').count() == 2;
    // … and the adapter's look at a bot's copies runs git in each of them, up to 20 s (agentd botcopies.rs `looks`): it waits up to
    // `COPIES_WAIT_SECS`
    let copies = op.split('/').nth(1) == Some("copies") && op.split('/').count() == 2;
    match method { "GET" if copies => c.post_slow_get(&path, COPIES_WAIT_SECS).await, "GET" => c.get(&path).await, "PUT" => c.put(&path, &body).await, _ if sleep => c.post_slow(&path, &body, 330).await, _ => c.post(&path, &body).await }
}

/// How long the core waits for the adapter's look at a bot's copies (`bots_forward`), s: longer than the client's 10 s — git in each
/// copy, up to 20 s for one (agentd botcopies.rs `LOOK_SECS` and its margin).
pub(crate) const COPIES_WAIT_SECS: u64 = 30;
async fn bots_get(State(s): State<Service>, Path((name, op)): Path<(String, String)>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> R<serde_json::Value> {
    if !bots_op("GET", &op) { return Err(anyhow::anyhow!(said!("bot: not found — {op}")).into()); }
    Ok(Json(bots_forward(&s.agentd_client(&name).await?, "GET", &op, q, None).await?))
}
async fn bots_put(State(s): State<Service>, Path((name, op)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    if !bots_op("PUT", &op) { return Err(anyhow::anyhow!(said!("bot: not found — {op}")).into()); }
    Ok(Json(bots_forward(&s.agentd_client(&name).await?, "PUT", &op, None, Some(body)).await?))
}
/// A POST may come without a body (a restore, a decision on a proposal).
async fn bots_post(State(s): State<Service>, Path((name, op)): Path<(String, String)>, body: axum::body::Bytes) -> R<serde_json::Value> {
    if !bots_op("POST", &op) { return Err(anyhow::anyhow!(said!("bot: not found — {op}")).into()); }
    let mut body: Option<serde_json::Value> = if body.is_empty() { None } else { Some(serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!(said!("bot: the body is not JSON (value not allowed)")))?) };
    // `silent: true` of a delivery is a word to the core alone, as in `session_create`: the room the chat belongs to says itself what came of its turns. Kept before
    // the delivery goes: an answer that is lost on the way back must not leave a chat that is told
    if op.ends_with("/inbox") && body.as_mut().and_then(|b| b.as_object_mut()).and_then(|b| b.remove("silent")) == Some(serde_json::json!(true)) {
        if let Some(chat) = body.as_ref().and_then(|b| b.get("chat")).and_then(|c| c.as_str()).filter(|c| crate::agentd::plain_id(c)) { s.agents.silence(&s.store, &name, chat); }
    }
    Ok(Json(bots_forward(&s.agentd_client(&name).await?, "POST", &op, None, body).await?))
}

/// Model routes (llm.rs): without addresses and keys.
async fn llm_routes(State(s): State<Service>) -> R<serde_json::Value> { Ok(Json(serde_json::json!({ "routes": s.llm_routes().await? }))) }
async fn llm_route_models(State(s): State<Service>, Path(id): Path<String>) -> R<serde_json::Value> { Ok(Json(s.llm_models(&id).await?)) }
/// Streaming chat/completions proxy: upstream status and content type as is, the body as a stream.
/// Image on a route: the body as OpenAI `/images/generations`, the provider answer as is.
async fn llm_route_images(State(s): State<Service>, Path(id): Path<String>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { Ok(Json(s.llm_images(&id, &body).await?)) }
async fn llm_route_chat(State(s): State<Service>, Path(id): Path<String>, Json(body): Json<serde_json::Value>) -> Result<Response, ApiError> {
    let up = s.llm_chat(&id, &body).await?;
    let status = up.status();
    let ctype = up.headers().get(header::CONTENT_TYPE).cloned();
    let mut resp = Response::new(axum::body::Body::from_stream(up.bytes_stream()));
    *resp.status_mut() = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if let Some(c) = ctype { resp.headers_mut().insert(header::CONTENT_TYPE, c); }
    resp.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(resp)
}
/// Usage not from agentd (the "Agents" service's simple chat): an `llm_usage` ledger row with source `api`; key
/// project+session+seq.
async fn usage_record(State(s): State<Service>, Json(b): Json<serde_json::Value>) -> R<serde_json::Value> {
    let str_of = |k: &str| b.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let num = |k: &str| b.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    let (project, session) = (str_of("project").filter(|p| !p.is_empty()).ok_or_else(|| anyhow::anyhow!(said!("usage: there is no project")))?, str_of("session").filter(|p| !p.is_empty()).ok_or_else(|| anyhow::anyhow!(said!("usage: there is no session")))?);
    // ledger ts is in milliseconds (as at agentd); seconds from the body
    // are converted
    let ts = b.get("ts").and_then(|v| v.as_u64()).map(|t| if t < 1_000_000_000_000 { t * 1000 } else { t }).unwrap_or_else(crate::agents::now_ms);
    let row = UsageRow { project, session, seq: num("seq"), ts,
        agent: str_of("agent").unwrap_or_else(|| "api".into()), model: str_of("model"), input: num("input"), output: num("output"), cache_read: num("cache_read"), cache_create: num("cache_create"),
        cost_usd: b.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0), duration_ms: b.get("duration_ms").and_then(|v| v.as_u64()), num_turns: None, source: str_of("source").unwrap_or_else(|| "api".into()) };
    let inserted = s.store.insert_usage(&row)?;
    Ok(Json(serde_json::json!({ "inserted": inserted })))
}
/// Workspace engines (Claude Code, Codex, Gemini CLI, pi…): what is installed and the versions; install — a PTY with npm,
/// like a terminal.
async fn engines_list(State(s): State<Service>, Path(name): Path<String>, Query(q): Q) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.post_slow_get(&format!("/v1/engines{}", query_string(&q)), 40).await?)) }
async fn engine_install(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> {
    let r = s.agentd_client(&name).await?.post(&format!("/v1/engines/{id}/install"), &serde_json::json!({})).await?;
    let _ = s.store.event("agent", &name, &t!("installing the engine {id}"));
    Ok(Json(r))
}
/// Quick one-shot model call inside the workspace (agentd llm.rs): service tasks of the "Agents" service — memory reflection, a brief
/// draft.
async fn llm_quick(State(s): State<Service>, Path(name): Path<String>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    let secs = body.get("timeout_secs").and_then(|t| t.as_u64()).unwrap_or(120).clamp(10, 300) + 15;
    Ok(Json(s.agentd_client(&name).await?.post_slow("/v1/llm/quick", &body, secs).await?))
}
#[derive(serde::Deserialize)]
struct StopQuery { #[serde(default)] stop: Option<String> }
/// A chat stopped, or, when nothing of it runs, removed; `?stop=1` — stopped alone: the page shows it at work, and nothing is removed for that, though its
/// process may have gone meanwhile (agentd main.rs `session_delete`; an adapter of before reads no such word).
async fn session_delete(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Query(q): Query<StopQuery>) -> Result<StatusCode, ApiError> {
    let path = format!("/v1/sessions/{id}{}", if q.stop.is_some() { "?stop=1" } else { "" });
    Ok(StatusCode::from_u16(s.agentd_client(&name).await?.delete(&path).await?).unwrap_or(StatusCode::NO_CONTENT))
}
/// Conversation fork, editing a sent message and the message queue — proxied to agentd (see agentd fork.rs /
/// session.rs).
async fn session_fork(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    // the new conversation's id must be plain
    let r = crate::agentd::created(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/fork"), &body).await?)?;
    let _ = s.store.event("agent", &name, &t!("fork of chat {} → {}", crate::agentd::short_id(&id), r.get("id").and_then(|i| i.as_str()).map(crate::agentd::short_id).unwrap_or("?")));
    Ok(Json(r))
}
/// (an edit sends the new text as a turn: after the spending limits, as a prompt)
async fn session_edit(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { s.budget_check(&name).await?; Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/edit"), &body).await?)) }
async fn session_queue(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> { s.budget_check(&name).await?; Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/queue"), &body).await?)) }
async fn session_unqueue(State(s): State<Service>, Path((name, id, qid)): Path<(String, String, String)>) -> Result<StatusCode, ApiError> {
    Ok(StatusCode::from_u16(s.agentd_client(&name).await?.delete(&format!("/v1/sessions/{id}/queue/{qid}")).await?).unwrap_or(StatusCode::NO_CONTENT))
}
/// A queued message of the owner handed into the turn that runs (agentd `queue/{qid}/now`). No spending check: the message was
/// admitted when it was queued, and it starts no turn of its own. The adapter's refusals (409) end in "— nothing has changed"
/// and come out as 409 here too.
async fn session_queue_now(State(s): State<Service>, Path((name, id, qid)): Path<(String, String, String)>) -> R<serde_json::Value> {
    Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/queue/{qid}/now"), &serde_json::json!({})).await?))
}
/// The owner's pause of the queue lifted (agentd `queue/resume`): what waits goes, as it was admitted when queued.
async fn session_queue_resume(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> {
    Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/queue/resume"), &serde_json::json!({})).await?))
}
/// Every waiting message taken out of the queue (agentd `queue/clear`).
async fn session_queue_clear(State(s): State<Service>, Path((name, id)): Path<(String, String)>) -> R<serde_json::Value> {
    Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/queue/clear"), &serde_json::json!({})).await?))
}
/// Claude Code background task (background Bash, Agent, Workflow…): stop via agentd (control `stop_task`).
async fn session_task_stop(State(s): State<Service>, Path((name, id, task)): Path<(String, String, String)>) -> R<serde_json::Value> {
    Ok(Json(s.agentd_client(&name).await?.post(&format!("/v1/sessions/{id}/tasks/{task}/stop"), &serde_json::json!({})).await?))
}
/// Claude Code tool rules in the workspace settings (scopes user | project, see agentd perms.rs): read and write.
async fn permissions_get(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> R<serde_json::Value> {
    Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/permissions?{}", q.unwrap_or_default())).await?))
}
async fn permissions_put(State(s): State<Service>, Path(name): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    Ok(Json(s.agentd_client(&name).await?.put(&format!("/v1/permissions?{}", q.unwrap_or_default()), &body).await?))
}
/// Moving a session to another workspace ("promote to a project"): an archive from the source agentd → the target agentd
/// (same id, cwd — the project home, chat files at the previous path), then the source record is deleted. Body: {to, cwd?}.
async fn session_move(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Json(body): Json<serde_json::Value>) -> R<serde_json::Value> {
    let to = body.get("to").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
    if to.is_empty() { return Err(anyhow::anyhow!(said!("a move must be an object {{to: workspace}}")).into()); }
    if to == name { return Err(anyhow::anyhow!(said!("the chat is already in {to}")).into()); }
    let cwd = body.get("cwd").and_then(|c| c.as_str()).map(|c| format!("?cwd={}", urlencoding::encode(c))).unwrap_or_default();
    let src = s.agentd_client(&name).await?;
    let dst = s.agentd_client(&to).await?;
    // the conversation directory (under home, not home itself) travels with it — removed
    // at the source afterwards
    let src_cwd = src.get(&format!("/v1/sessions/{id}")).await.ok().and_then(|v| v.pointer("/info/cwd").and_then(|c| c.as_str()).map(str::to_string)).unwrap_or_default();
    let (_, _, tar) = src.raw_get(&format!("/v1/sessions/{id}/export")).await?;
    let size = tar.len();
    // the target names the conversation it took in: an id that is not plain stops the move before the source is removed
    let info = crate::agentd::created(dst.raw_post(&format!("/v1/sessions/import{cwd}"), tar).await?)?;
    let removed = src.delete(&format!("/v1/sessions/{id}")).await.map(|c| c < 400).unwrap_or(false);
    let files_dir = src_cwd.strip_prefix("/home/").map(|rest| rest.contains('/')).unwrap_or(false) && src_cwd.matches('/').count() >= 3;
    if removed && files_dir {
        if let Err(e) = src.delete(&format!("/v1/fs?path={}&recursive=1", urlencoding::encode(&src_cwd))).await { tracing::warn!("move {id}: the directory {src_cwd} was not deleted at the source: {e:#}"); }
    }
    let title = info.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string();
    let _ = s.store.event("agent", &to, &t!("chat “{title}” moved from {name} ({} KB){}", size / 1024, if removed { "" } else { t!("; the original record was not deleted") }));
    Ok(Json(serde_json::json!({ "project": to, "session": info, "bytes": size, "source_removed": removed })))
}
async fn session_ws(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Query(q): Q, tie: Tied, ws: axum::extract::ws::WebSocketUpgrade) -> Result<Response, ApiError> {
    agentd_ws(&s, &name, &format!("/v1/sessions/{id}/ws{}", query_string(&q)), ws, tie.map(|t| t.0)).await
}
/// A conversation by voice with a chat (agentd voicecall.rs): the socket of the device that talks. The spending limits are the service's
/// to look at, before one begins and while it goes on (agents talk.rs): this line is also the way back to one and its end.
async fn session_call(State(s): State<Service>, Path((name, id)): Path<(String, String)>, Query(q): Q, tie: Tied, ws: axum::extract::ws::WebSocketUpgrade) -> Result<Response, ApiError> {
    agentd_ws(&s, &name, &format!("/v1/sessions/{id}/call{}", query_string(&q)), ws, tie.map(|t| t.0)).await
}
async fn project_usage(State(s): State<Service>, Path(name): Path<String>, Query(q): Q) -> R<serde_json::Value> { Ok(Json(s.agentd_client(&name).await?.get(&format!("/v1/usage{}", query_string(&q))).await?)) }

/// Frames both ways as they are; with `events` (the project of an event stream) the frames from the adapter go through
/// `relay_events`.
async fn pty_relay(client: axum::extract::ws::WebSocket, upstream: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, events: Option<String>) {
    use axum::extract::ws::Message as A;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as U;
    let (mut cs, mut cr) = client.split();
    let (mut us, mut ur) = upstream.split();
    let to_upstream = async {
        while let Some(Ok(m)) = cr.next().await {
            let u = match m { A::Text(t) => U::Text(t.as_str().into()), A::Binary(b) => U::Binary(b), A::Ping(p) => U::Ping(p), A::Pong(p) => U::Pong(p), A::Close(_) => break };
            if us.send(u).await.is_err() { break }
        }
        let _ = us.close().await;
    };
    let to_client = async {
        if let Some(project) = events.as_deref() {
            relay_events(&mut ur, &mut cs, project).await;
        } else {
            while let Some(Ok(m)) = ur.next().await {
                let a = match m {
                    U::Text(t) => A::Text(t.as_str().into()),
                    U::Binary(b) => A::Binary(b),
                    U::Ping(p) => A::Ping(p),
                    U::Pong(p) => A::Pong(p),
                    U::Close(_) => break,
                    U::Frame(_) => continue,
                };
                if cs.send(a).await.is_err() { break }
            }
        }
        let _ = cs.close().await;
    };
    tokio::select! { _ = to_upstream => {}, _ = to_client => {} }
}

/// An adapter's event stream to one client: every text frame goes through `agentd::event_frame`, binary frames — agentd
/// sends none there — are dropped. Snapshots (every frame but a small ping, `agentd::unpaced`) go at most once per
/// `SNAPSHOT_EVERY`: one that comes sooner waits, unparsed, and a newer one takes its place (`agentd::Paced`).
async fn relay_events<S, K, E>(mut from: S, mut to: K, project: &str)
where
    S: futures_util::Stream<Item = Result<tokio_tungstenite::tungstenite::Message, E>> + Unpin,
    K: futures_util::Sink<axum::extract::ws::Message> + Unpin,
{
    use axum::extract::ws::Message as A;
    use futures_util::{SinkExt, StreamExt};
    use tokio::time::Instant;
    use tokio_tungstenite::tungstenite::Message as U;
    let mut paced = crate::agentd::Paced::new(crate::agentd::SNAPSHOT_EVERY);
    loop {
        let due = paced.due();
        let text = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => match paced.take_due(Instant::now()) { Some(t) => t, None => continue },
            m = from.next() => match m {
                Some(Ok(U::Text(t))) if crate::agentd::unpaced(t.as_str()) => t,
                Some(Ok(U::Text(t))) => match paced.offer(t, Instant::now()) { Some(t) => t, None => continue },
                Some(Ok(U::Ping(p))) => { if to.send(A::Ping(p)).await.is_err() { break } continue }
                Some(Ok(U::Pong(p))) => { if to.send(A::Pong(p)).await.is_err() { break } continue }
                Some(Ok(U::Binary(_) | U::Frame(_))) => continue,
                Some(Ok(U::Close(_)) | Err(_)) | None => break,
            },
        };
        let Some(out) = crate::agentd::event_frame(project, text.as_str()) else { continue };
        if to.send(A::Text(out.into())).await.is_err() { break }
    }
}

async fn detached<T: Send + 'static>(fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static) -> Result<T, ApiError> {
    // (its texts are in the language of whoever waits for it)
    Ok(tokio::spawn(crate::i18n::within((crate::i18n::lang(), false), fut)).await.map_err(|e| anyhow::anyhow!(said!("the task was interrupted: {e}")))??)
}

#[utoipa::path(get, path = "/api/apps/{name}", responses((status = 200, body = AppView)))]
async fn get_app(State(s): State<Service>, Path(name): Path<String>) -> R<AppView> { Ok(Json(s.app(&name).await?)) }

#[derive(Deserialize, ToSchema)]
pub struct LogsQuery { pub tail: Option<u32> }

#[utoipa::path(get, path = "/api/apps/{name}/logs", params(("tail" = Option<u32>, Query)), responses((status = 200, body = String)))]
async fn app_logs(State(s): State<Service>, Path(name): Path<String>, Query(q): Query<LogsQuery>) -> Result<String, ApiError> {
    Ok(s.app_logs(&name, q.tail.unwrap_or(100)).await?)
}

/// App settings: env values from the manifest; secrets sent as a mask are not changed.
#[utoipa::path(put, path = "/api/apps/{name}/settings", request_body = std::collections::BTreeMap<String, String>, responses((status = 200, body = AppView)))]
async fn app_settings(State(s): State<Service>, Path(name): Path<String>, Json(values): Json<std::collections::BTreeMap<String, String>>) -> R<AppView> {
    Ok(Json(detached(async move { s.app_configure(&name, values).await }).await?))
}

// ---------- app overrides ----------

#[utoipa::path(get, path = "/api/apps/{name}/overrides", responses((status = 200, body = crate::service::AppOverrides)))]
async fn app_overrides_get(State(s): State<Service>, Path(name): Path<String>) -> R<crate::service::AppOverrides> { Ok(Json(s.app_overrides(&name)?)) }

#[utoipa::path(put, path = "/api/apps/{name}/overrides", request_body = crate::service::AppOverrides, responses((status = 200, body = AppView)))]
async fn app_overrides_put(State(s): State<Service>, Path(name): Path<String>, Json(o): Json<crate::service::AppOverrides>) -> R<AppView> {
    Ok(Json(detached(async move { s.app_set_overrides(&name, &o.env, &o.compose).await }).await?))
}

// ---------- monitor and widgets
// ----------

#[utoipa::path(get, path = "/api/monitor", responses((status = 200, body = crate::monitor::Snapshot)))]
async fn monitor_snapshot(State(s): State<Service>) -> Json<crate::monitor::Snapshot> { Json(s.monitor.snapshot()) }

/// Memory pressure watch: the settings — stand-wide values and per-project overrides.
async fn pressure_get(State(s): State<Service>) -> R<crate::pressure::PressureConfig> { Ok(Json(s.pressure_config())) }
/// A partial update: the given top-level keys replace the current ones, `projects` entries are upserted, `null` removes one.
async fn pressure_put(State(s): State<Service>, Json(v): Json<serde_json::Value>) -> R<crate::pressure::PressureConfig> { Ok(Json(s.pressure_config_put(&v)?)) }
/// State of every running workspace in one cheap answer (no Coder, no Incus): `{ project: { state, action, last_at } }` — the
/// "Agents" service polls it to refresh the tree at once when a workspace gets tight or the watch acts.
async fn pressure_state(State(s): State<Service>) -> Json<std::collections::BTreeMap<String, serde_json::Value>> { Json(s.pressure.states()) }
/// Perimeter: how the edge container reaches the core and what the control-plane guard refuses.
async fn perimeter_state(State(s): State<Service>) -> Json<serde_json::Value> { Json(s.perimeter_view().await) }
/// What is open on the host (exposure.rs): the installer's panel, holders of the Docker socket, published ports, secret
/// names in the environment of platform containers, the legacy proxy. Reused for a minute.
#[utoipa::path(get, path = "/api/system/exposure", responses((status = 200, body = crate::exposure::ExposureReport)))]
async fn system_exposure(State(s): State<Service>) -> R<crate::exposure::ExposureReport> { Ok(Json(s.exposure_report().await?)) }
/// Troubles of the server for the owner's phone (alerts.rs), asked by the "Agents" service. 503 until the watch has its first
/// list: an empty one would say that everything told before the restart is over.
async fn system_alerts(State(s): State<Service>) -> Response {
    match s.monitor.alerts() {
        Some(list) => Json(serde_json::json!({ "alerts": list })).into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({ "error": t!("the core has only just started and has not looked over the server yet") }))).into_response(),
    }
}
/// Memory of one workspace: the view from the project card plus its processes, largest first (pids as the workspace sees them).
async fn project_memory(State(s): State<Service>, Path(name): Path<String>) -> R<serde_json::Value> {
    s.store.get_project(&name)?.ok_or_else(|| anyhow::anyhow!(said!("project {name} not found")))?;
    Ok(Json(serde_json::json!({ "memory": s.memory_view(&name), "procs": s.pressure.rows(&name) })))
}
/// The owner's button on the "only report" card: end the largest ordinary process of a workspace that is not calm.
async fn project_memory_kill(State(s): State<Service>, Path(name): Path<String>) -> R<crate::pressure::MemoryAction> { Ok(Json(s.pressure_kill_now(&name).await?)) }

#[derive(Deserialize, ToSchema)]
pub struct FeedQuery { pub url: String, pub max_age: Option<u64> }
#[utoipa::path(get, path = "/api/widgets/feed", params(("url" = String, Query), ("max_age" = Option<u64>, Query)), responses((status = 200, body = crate::feeds::Feed)))]
async fn widget_feed(State(s): State<Service>, Query(q): Query<FeedQuery>) -> R<crate::feeds::Feed> { Ok(Json(s.feeds.fetch(&q.url, q.max_age.unwrap_or(600).clamp(60, 86400)).await?)) }

#[derive(Deserialize, ToSchema)]
pub struct WeatherQuery { pub lat: f64, pub lon: f64 }
#[utoipa::path(get, path = "/api/widgets/weather", params(("lat" = f64, Query), ("lon" = f64, Query)), responses((status = 200, body = serde_json::Value)))]
async fn widget_weather(State(s): State<Service>, Query(q): Query<WeatherQuery>) -> R<serde_json::Value> { Ok(Json(s.feeds.weather(q.lat, q.lon).await?)) }

#[derive(Deserialize, ToSchema)]
pub struct GeoQuery { pub q: String }
#[utoipa::path(get, path = "/api/widgets/geocode", params(("q" = String, Query)), responses((status = 200, body = serde_json::Value)))]
async fn widget_geocode(State(s): State<Service>, Query(q): Query<GeoQuery>) -> R<serde_json::Value> { Ok(Json(s.feeds.geocode(&q.q).await?)) }

// ---------- files ----------

#[derive(Deserialize, ToSchema)]
pub struct PathQuery { pub path: Option<String> }

#[utoipa::path(get, path = "/api/files/roots", responses((status = 200, body = Vec<crate::files::Root>)))]
async fn files_roots(State(s): State<Service>) -> R<Vec<crate::files::Root>> { Ok(Json(s.file_roots().await?)) }

#[utoipa::path(get, path = "/api/files/{root}/list", params(("path" = Option<String>, Query)), responses((status = 200, body = crate::files::Listing)))]
async fn files_list(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>) -> R<crate::files::Listing> {
    Ok(Json(s.file_list(&root, q.path.as_deref().unwrap_or("")).await?))
}

/// File content: a raster image — in place, everything else (the editor reads text through `fetch`) — a download;
/// always `nosniff` and a sandbox policy (`file_response`).
#[utoipa::path(get, path = "/api/files/{root}/read", params(("path" = String, Query)), responses((status = 200, body = String)))]
async fn files_read(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>) -> Result<Response, ApiError> {
    let rel = q.path.ok_or_else(|| anyhow::anyhow!(said!("name: path is mandatory")))?;
    let (bytes, name) = s.file_read(&root, &rel).await?;
    Ok(file_response(&name, bytes))
}

#[utoipa::path(put, path = "/api/files/{root}/write", params(("path" = String, Query)), request_body = crate::files::WriteBody, responses((status = 204)))]
async fn files_write(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>, Json(b): Json<crate::files::WriteBody>) -> Result<StatusCode, ApiError> {
    let rel = q.path.ok_or_else(|| anyhow::anyhow!(said!("name: path is mandatory")))?;
    s.file_write(&root, &rel, b.content.as_bytes()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// File upload as is (the request body is the content).
#[utoipa::path(post, path = "/api/files/{root}/upload", params(("path" = String, Query)), request_body(content = Vec<u8>, content_type = "application/octet-stream"), responses((status = 204)))]
async fn files_upload(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>, body: axum::body::Bytes) -> Result<StatusCode, ApiError> {
    let rel = q.path.ok_or_else(|| anyhow::anyhow!(said!("name: path is mandatory")))?;
    s.file_write(&root, &rel, &body).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/files/{root}/mkdir", params(("path" = String, Query)), responses((status = 204)))]
async fn files_mkdir(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>) -> Result<StatusCode, ApiError> {
    s.file_mkdir(&root, q.path.as_deref().unwrap_or("")).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/files/{root}/rename", params(("path" = String, Query)), request_body = crate::files::RenameBody, responses((status = 204)))]
async fn files_rename(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>, Json(b): Json<crate::files::RenameBody>) -> Result<StatusCode, ApiError> {
    s.file_rename(&root, q.path.as_deref().unwrap_or(""), &b.to).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/files/{root}/delete", params(("path" = String, Query)), responses((status = 204)))]
async fn files_delete(State(s): State<Service>, Path(root): Path<String>, Query(q): Query<PathQuery>) -> Result<StatusCode, ApiError> {
    s.file_delete(&root, q.path.as_deref().unwrap_or("")).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct OpenBody { pub open: String }
/// App open mode in Desktop: iframe (window) | newtab.
#[utoipa::path(put, path = "/api/apps/{name}/open", request_body = OpenBody, responses((status = 200, body = AppView)))]
async fn app_open(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<OpenBody>) -> R<AppView> {
    s.app_set_open(&name, &b.open)?;
    Ok(Json(s.app(&name).await?))
}

/// Show an app secret value (the web UI password etc.); a single user, the perimeter is the overlay network.
async fn app_setting_reveal(State(s): State<Service>, Path((name, key)): Path<(String, String)>) -> Result<Json<serde_json::Value>, ApiError> {
    let m = s.manifest(&name)?;
    if !m.env.contains_key(&key) {
        return Err(anyhow::anyhow!(said!("name {key}: the variable is not declared")).into());
    }
    let v = s.store.get_secret(&format!("app:{name}"), &key)?.unwrap_or_else(|| match m.env.get(&key) { Some(EnvSpec::Literal(l)) => l.clone(), _ => String::new() });
    s.store.event("app", &name, &t!("the secret {key} was shown"))?;
    Ok(Json(serde_json::json!({ "key": key, "value": v })))
}

/// Long app description (markdown) from the catalog.
async fn app_readme(State(s): State<Service>, Path(name): Path<String>) -> Response {
    let Ok(m) = s.manifest(&name) else { return StatusCode::NOT_FOUND.into_response() };
    let Some(r) = m.readme.as_deref().filter(|i| i.starts_with("./") && !i.contains("..")) else { return (StatusCode::NOT_FOUND, "").into_response() };
    // (`description.md` is in English; in another language — `description.<lang>.md` beside it, when there is one)
    let dir = s.cfg.store_dir().join(&name);
    let own = r.strip_suffix(".md").and_then(|b| std::fs::read_to_string(dir.join(format!("{b}.{}.md", crate::i18n::lang().code()))).ok());
    match own.map_or_else(|| std::fs::read_to_string(dir.join(r)), Ok) {
        Ok(t) => ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], t).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// App icon from the Store catalog (`icon: ./logo.jpg` in the manifest).
async fn app_icon(State(s): State<Service>, Path(name): Path<String>) -> Response {
    let Ok(m) = s.manifest(&name) else { return StatusCode::NOT_FOUND.into_response() };
    let Some(icon) = m.icon.as_deref().filter(|i| i.starts_with("./") && !i.contains("..")) else { return StatusCode::NOT_FOUND.into_response() };
    match std::fs::read(s.cfg.store_dir().join(&name).join(icon)) {
        Ok(b) => ([(header::CONTENT_TYPE, mime_guess::from_path(icon).first_or_octet_stream().as_ref()), (header::CACHE_CONTROL, "public, max-age=86400")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Desktop settings (appearance, layouts) — a single user, hence a single document; stored in the core to be
/// shared across all devices; the browser keeps a copy in localStorage for instant application.
#[utoipa::path(get, path = "/api/settings/desktop", responses((status = 200, body = serde_json::Value)))]
async fn desktop_settings_get(State(s): State<Service>) -> R<serde_json::Value> {
    Ok(Json(s.store.get_kv("desktop.settings")?.unwrap_or(serde_json::json!({}))))
}
#[utoipa::path(put, path = "/api/settings/desktop", request_body = serde_json::Value, responses((status = 200, body = serde_json::Value)))]
async fn desktop_settings_put(State(s): State<Service>, Json(v): Json<serde_json::Value>) -> R<serde_json::Value> {
    // document sections (appearance, widgets, session…) are sent by different parts of Desktop independently of
    // each other: merge by top-level keys, otherwise saving the appearance would wipe the widgets and vice versa
    let mut doc = s.store.get_kv("desktop.settings")?.unwrap_or(serde_json::json!({}));
    match (doc.as_object_mut(), v.as_object()) {
        (Some(cur), Some(new)) => { for (k, val) in new { cur.insert(k.clone(), val.clone()); } }
        _ => doc = v,
    }
    if serde_json::to_string(&doc).map_err(anyhow::Error::from)?.len() > 64 * 1024 {
        return Err(anyhow::anyhow!(said!("Desktop settings: the document is larger than 64 KB")).into());
    }
    s.store.put_kv("desktop.settings", &doc)?;
    Ok(Json(doc))
}

/// Root certificate of the internal CA (the "Devices" page in Desktop).
#[utoipa::path(get, path = "/api/ca.crt", responses((status = 200, body = String)))]
async fn ca_cert(State(s): State<Service>) -> Response {
    // a copy in state_dir (bootstrap) or directly the edge's internal CA root from the Caddy volume — the same root the
    // stacks get as `${EDGE_CA_DIR}/root.crt`
    match s.edge_ca_pem().ok_or(()) {
        Ok(b) => ([(header::CONTENT_TYPE, "application/x-pem-file"), (header::CONTENT_DISPOSITION, "attachment; filename=\"cloudos-ca.crt\"")], b).into_response(),
        Err(()) => (StatusCode::NOT_FOUND, t!("the CA is not set up (tls_internal=false or there is no ca.crt)")).into_response(),
    }
}

#[derive(Deserialize, ToSchema)]
pub struct LinkBody { pub provider: String }
#[derive(Deserialize, ToSchema)]
pub struct SharedBody { pub shared: bool }

/// App link: the consumer gets the provider network, `<PROVIDER>_URL` and the keys from the provider
/// hooks.
#[utoipa::path(post, path = "/api/apps/{name}/links", request_body = LinkBody, responses((status = 200, body = AppView)))]
async fn app_link(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<LinkBody>) -> R<AppView> { Ok(Json(detached(async move { s.app_link(&name, &b.provider).await }).await?)) }

#[utoipa::path(delete, path = "/api/apps/{name}/links/{provider}", responses((status = 200, body = AppView)))]
async fn app_unlink(State(s): State<Service>, Path((name, provider)): Path<(String, String)>) -> R<AppView> { Ok(Json(detached(async move { s.app_unlink(&name, &provider).await }).await?)) }

#[utoipa::path(put, path = "/api/apps/{name}/shared", request_body = SharedBody, responses((status = 200, body = AppView)))]
async fn app_shared(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<SharedBody>) -> R<AppView> { Ok(Json(detached(async move { s.app_set_shared(&name, b.shared).await }).await?)) }

#[derive(Deserialize, ToSchema)]
pub struct HostAccessBody {
    /// Every key the owner accepts for the app (`AppView.host_access[].key`); replaces what was accepted before.
    pub accepted: Vec<String>,
}

/// The owner's decision on what the app may ask from the host: replaces the accepted keys, deploys and stops nothing;
/// works for apps that are not installed. A deploy that asks more is a 409 `host_access_required` with `missing`.
#[utoipa::path(put, path = "/api/apps/{name}/host-access", request_body = HostAccessBody, responses((status = 200, body = AppView)))]
async fn app_host_access_put(State(s): State<Service>, Path(name): Path<String>, keyless: Option<axum::Extension<NotOwner>>, Json(b): Json<HostAccessBody>) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    Ok(Json(s.app_set_host_access(&name, b.accepted).await?).into_response())
}

#[derive(Deserialize, ToSchema)]
pub struct DockerAccessBody {
    /// What the app may see through its Docker view: `own` | `apps` | `all`.
    pub scope: crate::dockerview_svc::Scope,
}

/// What an app that reads Docker may see through its view of the core: takes effect at once, no redeploy; works for apps that
/// are not installed (their install uses it).
#[utoipa::path(put, path = "/api/apps/{name}/docker-access", request_body = DockerAccessBody, responses((status = 200, body = AppView)))]
async fn app_docker_access_put(State(s): State<Service>, Path(name): Path<String>, keyless: Option<axum::Extension<NotOwner>>, Json(b): Json<DockerAccessBody>) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    Ok(Json(s.app_set_docker_access(&name, b.scope).await?).into_response())
}

/// A deploy the host-access gate refuses is the contract's 409 — `code` and `missing` beside the plain sentence, found by
/// type through any context; the owner's PUT answers with the app and lets the next deploy past the gate.
#[cfg(test)]
mod host_access_tests {
    use super::*;
    use serde_json::json;

    async fn body(r: Response) -> (u16, serde_json::Value) { (r.status().as_u16(), serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap()) }

    #[tokio::test]
    async fn a_refused_deploy_is_a_409_with_what_is_missing() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let dir = s.cfg.store_dir().join("plex");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.yaml"), "name: plex\ncompose: ./compose.yaml\nendpoint: { service: plex, port: 80 }\n").unwrap();
        std::fs::write(dir.join("compose.yaml"), "services:\n  plex:\n    image: x\n    privileged: true\n    volumes: [\"/mnt/media:/media\"]\n    sysctls: { net.core.somaxconn: 1024 }\n").unwrap();
        let (st, v) = body(install_app(State(s.clone()), Path("plex".into())).await.err().unwrap().into_response()).await;
        assert_eq!((st, v["code"].clone()), (409, json!("host_access_required")), "{v}");
        assert_eq!(v["missing"], json!([{ "key": "privileged", "code": "privileged", "level": "danger", "service": "plex", "detail": null }, { "key": "host_path:/mnt/media", "code": "host_path", "level": "warn", "service": "plex", "detail": "/mnt/media" }]));
        assert!(v["error"].as_str().unwrap().starts_with("plex asks for host access that you have not allowed it: full access to the host (privileged) (service plex); host directory /mnt/media (service plex)."), "{v}");
        // the list shows the passport, nothing accepted
        let a = get_app(State(s.clone()), Path("plex".into())).await.ok().unwrap().0;
        assert_eq!((a.host_access.len(), a.host_access_accepted.len(), a.host_access_legacy), (3, 0, false));
        // an installed app: the override that asks for more is a 409 and is not written
        s.store.upsert_app(&AppState { name: "plex".into(), manifest: s.manifest("plex").unwrap(), port: None, komodo_stack_id: None, installed_at: "t".into() }).unwrap();
        let o = crate::service::AppOverrides { env: String::new(), compose: "services:\n  plex:\n    pid: host\n".into(), effective_compose: String::new() };
        let (st, v) = body(app_overrides_put(State(s.clone()), Path("plex".into()), Json(o)).await.err().unwrap().into_response()).await;
        assert_eq!((st, v["missing"].as_array().map(|m| m.iter().map(|i| i["key"].as_str().unwrap().to_string()).collect::<Vec<_>>())), (409, Some(vec!["host_pid".to_string(), "privileged".into(), "host_path:/mnt/media".into()])));
        assert!(!dir.join("compose.override.yaml").exists());
        s.store.delete_app("plex").unwrap();
        // the owner's decision: 200 with the app; the install goes past the gate (and stops at Docker, absent here)
        let (st, a) = body(app_host_access_put(State(s.clone()), Path("plex".into()), None, Json(HostAccessBody { accepted: vec!["privileged".into(), "host_path:/mnt/media".into()] })).await.ok().unwrap()).await;
        assert_eq!((st, a["host_access_accepted"].clone()), (200, json!(["host_path:/mnt/media", "privileged"])));
        assert_ne!(install_app(State(s.clone()), Path("plex".into())).await.err().unwrap().into_response().status(), StatusCode::CONFLICT);
        // a key the core would not keep is the owner's to redo
        let e = app_host_access_put(State(s.clone()), Path("plex".into()), None, Json(HostAccessBody { accepted: vec![" ".into()] })).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::BAD_REQUEST);
        // wrapped in context (as `app_update` and others do) it is still the 409
        let e = anyhow::Error::new(crate::hostaccess::HostAccessRequired { app: "plex".into(), missing: vec![] }).context("plex: redeploying").context("another layer");
        assert_eq!(ApiError(e).into_response().status(), StatusCode::CONFLICT);
        // the route and its types are in the OpenAPI document
        let doc = serde_json::to_value(ApiDoc::openapi()).unwrap();
        assert!(doc["paths"]["/api/apps/{name}/host-access"]["put"].is_object());
        for s in ["Item", "Level", "HostAccessBody"] { assert!(doc["components"]["schemas"][s].is_object(), "{s}"); }
        assert!(doc["components"]["schemas"]["AppView"]["properties"]["host_access"].is_object());
    }
}

/// `docker_access` in `AppView` for an app that reads Docker through the core, one with the raw socket and an ordinary one;
/// the scope is put through the API (a value that is not a scope is refused) and both are in the OpenAPI document.
#[cfg(test)]
mod docker_access_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn docker_access_is_in_the_app_and_its_scope_is_put() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        for (name, compose) in [
            ("dozzle", "services:\n  app:\n    image: x\n    environment: { DOCKER_HOST: \"tcp://cloudos-docker-ro:2375\" }\n    networks: [dockerro]\nnetworks:\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n"),
            ("portainer", "services:\n  app:\n    image: x\n    volumes: [\"/var/run/docker.sock:/var/run/docker.sock\"]\n"),
            ("nginx", "services:\n  app:\n    image: x\n"),
        ] {
            let dir = s.cfg.store_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.yaml"), format!("name: {name}\ncompose: ./compose.yaml\nendpoint: {{ service: app, port: 80 }}\n")).unwrap();
            std::fs::write(dir.join("compose.yaml"), compose).unwrap();
        }
        let access = |name: &str| { let (s, name) = (s.clone(), name.to_string()); async move { serde_json::to_value(get_app(State(s), Path(name)).await.ok().unwrap().0).unwrap()["docker_access"].clone() } };
        assert_eq!(access("dozzle").await, json!({ "mode": "read", "scope": "apps", "legacy_proxy": false, "endpoint": "unix:///run/cloudos-docker/docker.sock" }));
        assert_eq!(access("portainer").await, json!({ "mode": "full", "scope": "all", "legacy_proxy": false }));
        assert_eq!(access("nginx").await, json!(null));
        // the scope through the router, for an app that is not installed
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let api = router(s.clone());
        tokio::spawn(async move { axum::serve(l, api).await.unwrap(); });
        let put = |body: serde_json::Value| { let u = format!("{base}/api/apps/dozzle/docker-access"); async move { let r = reqwest::Client::new().put(u).json(&body).send().await.unwrap(); (r.status().as_u16(), r.text().await.unwrap()) } };
        let (code, body) = put(json!({ "scope": "own" })).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["docker_access"]["scope"], json!("own"));
        assert_eq!(access("dozzle").await["scope"], json!("own"));
        let (code, _) = put(json!({ "scope": "everything" })).await;
        assert!((400..500).contains(&code), "{code}");
        assert_eq!(access("dozzle").await["scope"], json!("own"), "a refused value changes nothing");
        // the route and its types are in the OpenAPI document
        let doc = serde_json::to_value(ApiDoc::openapi()).unwrap();
        assert!(doc["paths"]["/api/apps/{name}/docker-access"]["put"].is_object());
        for t in ["DockerAccess", "DockerAccessBody", "DockerScope", "DockerMode"] { assert!(doc["components"]["schemas"][t].is_object(), "{t}"); }
        assert!(doc["components"]["schemas"]["AppView"]["properties"]["docker_access"].is_object());
    }
}

#[derive(Deserialize, ToSchema)]
pub struct NoteBody { pub text: String }

/// Rotate a generated secret (new password/token) and redeploy the stack.
#[utoipa::path(post, path = "/api/apps/{name}/settings/{key}/rotate", responses((status = 200, body = AppView)))]
async fn app_setting_rotate(State(s): State<Service>, Path((name, key)): Path<(String, String)>) -> R<AppView> { Ok(Json(detached(async move { s.app_rotate_secret(&name, &key).await }).await?)) }

#[utoipa::path(get, path = "/api/apps/{name}/note", responses((status = 200, body = String)))]
async fn app_note_get(State(s): State<Service>, Path(name): Path<String>) -> Result<Json<serde_json::Value>, ApiError> { Ok(Json(serde_json::json!({ "text": s.app_note(&name)? }))) }

#[utoipa::path(put, path = "/api/apps/{name}/note", request_body = NoteBody, responses((status = 204)))]
async fn app_note_put(State(s): State<Service>, Path(name): Path<String>, Json(b): Json<NoteBody>) -> Result<StatusCode, ApiError> { s.app_set_note(&name, &b.text)?; Ok(StatusCode::NO_CONTENT) }

/// Coder admin credentials (from bootstrap): a single user, the perimeter is the overlay network; the reveal is written to
/// events.
#[utoipa::path(get, path = "/api/system/credentials/coder/reveal", responses((status = 200, body = String)))]
async fn coder_credentials(State(s): State<Service>) -> Result<Json<serde_json::Value>, ApiError> {
    let Some(pw) = s.cfg.admin_password.clone() else { return Err(anyhow::anyhow!(said!("the core does not know the Coder administrator's password: set CLOUDOS_ADMIN_PASSWORD in /etc/cloudos/cloudd.env")).into()) };
    s.store.event("system", "coder", t!("the Coder administrator's password was shown"))?;
    Ok(Json(serde_json::json!({ "url": s.cfg.coder_public_url(), "user": s.cfg.admin_email, "password": pw })))
}

/// Repair permissions on the app data directories (the owner per compose/image, see appdata.rs) and redeploy; the list of
/// changes.
#[utoipa::path(post, path = "/api/apps/{name}/repair", responses((status = 200, body = Vec<String>)))]
async fn repair_app(State(s): State<Service>, Path(name): Path<String>) -> R<Vec<String>> { Ok(Json(detached(async move { s.app_repair(&name).await }).await?)) }

#[utoipa::path(get, path = "/api/apps/{name}/snapshots", responses((status = 200, body = Vec<crate::backup::RestorePoint>)))]
async fn app_snapshots(State(s): State<Service>, Path(name): Path<String>) -> R<Vec<crate::backup::RestorePoint>> { Ok(Json(s.app_restore_points(&name).await?)) }

/// Roll the app data back to a tank/apps snapshot (the current state is kept as a pre-restore
/// snapshot).
#[utoipa::path(post, path = "/api/apps/{name}/restore/{snap}", responses((status = 200, body = AppView)))]
async fn app_restore(State(s): State<Service>, Path((name, snap)): Path<(String, String)>) -> R<AppView> { Ok(Json(detached(async move { s.app_restore(&name, &snap).await }).await?)) }

#[utoipa::path(get, path = "/api/backups", responses((status = 200, body = crate::backup::BackupStatus)))]
async fn backups_get(State(s): State<Service>) -> R<crate::backup::BackupStatus> { Ok(Json(s.backup_status().await?)) }

#[utoipa::path(put, path = "/api/backups", request_body = crate::backup::BackupConfig, responses((status = 200, body = crate::backup::BackupConfig)))]
async fn backups_put(State(s): State<Service>, Json(c): Json<crate::backup::BackupConfig>) -> R<crate::backup::BackupConfig> { Ok(Json(s.set_backup_config(&c)?)) }

/// Snapshot of all datasets now (kind manual, not deleted by the
/// policy).
#[utoipa::path(post, path = "/api/backups/snapshot", responses((status = 200, body = serde_json::Value)))]
async fn backups_snapshot(State(s): State<Service>) -> R<serde_json::Value> { Ok(Json(detached(async move { s.backup_cycle("manual", false).await }).await?)) }

/// Snapshot + restic now.
#[utoipa::path(post, path = "/api/backups/run", responses((status = 200, body = serde_json::Value)))]
async fn backups_run(State(s): State<Service>) -> R<serde_json::Value> { Ok(Json(detached(async move { s.backup_cycle("manual", true).await }).await?)) }

// ---------------------------------------------------------------------------------------------------------------------
// first run and updates
// ---------------------------------------------------------------------------------------------------------------------

async fn setup_get(State(s): State<Service>) -> R<crate::setup::SetupState> { Ok(Json(s.setup_state().await?)) }
async fn setup_login(State(s): State<Service>) -> R<crate::setup::TailscaleInfo> { Ok(Json(s.tailscale_login().await?)) }
async fn setup_host(State(s): State<Service>, Json(b): Json<crate::setup::HostBody>) -> R<crate::setup::SwitchResult> { Ok(Json(s.setup_switch_host(&b.host).await?)) }
async fn setup_done(State(s): State<Service>, Json(b): Json<crate::setup::DoneBody>) -> R<crate::setup::SetupState> { s.setup_set_done(b.done)?; Ok(Json(s.setup_state().await?)) }

#[derive(Deserialize)]
struct NameQuery { name: Option<String> }

async fn updates_get(State(s): State<Service>) -> R<crate::updates::UpdatesView> { Ok(Json(s.updates_view().await?)) }
async fn updates_check(State(s): State<Service>) -> R<crate::updates::SystemUpdateInfo> { Ok(Json(s.check_system_update().await?)) }
async fn updates_channel(State(s): State<Service>, keyless: Option<axum::Extension<NotOwner>>, Json(b): Json<crate::updates::ChannelBody>) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    Ok(Json(s.set_channel(&b.url).await?).into_response())
}
async fn updates_download(State(s): State<Service>) -> R<crate::updates::PackageInfo> { Ok(Json(s.download_update().await?)) }
async fn updates_upload(State(s): State<Service>, Query(q): Query<NameQuery>, keyless: Option<axum::Extension<NotOwner>>, body: axum::body::Bytes) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    // saving and inspecting the archive is blocking work: off the async workers (see `system_update_info_bg`)
    let name = q.name.unwrap_or_else(|| "package.tar.gz".into());
    Ok(Json(tokio::task::spawn_blocking(move || s.upload_update(&name, &body)).await.map_err(|e| anyhow::anyhow!("upload_update: {e}"))??).into_response())
}
async fn updates_apply(State(s): State<Service>, keyless: Option<axum::Extension<NotOwner>>, Json(b): Json<crate::updates::ApplyBody>) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    Ok(Json(s.apply_update(&b.file).await?).into_response())
}
async fn updates_rollback(State(s): State<Service>, keyless: Option<axum::Extension<NotOwner>>) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    s.rollback_update().await?;
    Ok(Json(serde_json::json!({ "ok": true })).into_response())
}
async fn updates_package_delete(State(s): State<Service>, Path(file): Path<String>) -> R<serde_json::Value> { s.delete_package(&file)?; Ok(Json(serde_json::json!({ "ok": true }))) }
async fn updates_catalog(State(s): State<Service>, Json(b): Json<crate::updates::CatalogBody>) -> R<serde_json::Value> {
    let started = s.catalog_refresh(b.source.as_deref().unwrap_or("all"))?;
    Ok(Json(serde_json::json!({ "started": started })))
}
async fn update_app(State(s): State<Service>, Path(name): Path<String>) -> R<AppView> { Ok(Json(s.app_update(&name).await?)) }
async fn update_component(State(s): State<Service>, Path(project): Path<String>, keyless: Option<axum::Extension<NotOwner>>) -> Result<Response, ApiError> {
    if let Some(refused) = owner_only(keyless) { return Ok(refused) }
    Ok(Json(s.component_update(&project).await?).into_response())
}

#[cfg(test)]
mod bots_tests {
    use super::{bots_forward, bots_op};
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_the_shapes_agentd_serves_pass() {
        let id = "a1b2c3d4e5f6";
        for (m, op) in [("GET", "context"), ("GET", "history"), ("GET", "history/1795000000123"), ("GET", "diary"), ("GET", "proposals"), ("PUT", "texts/soul"), ("PUT", "texts/owner"), ("PUT", "texts/memory"),
            ("POST", "history/1795000000123/restore"), ("POST", "proposals"), ("POST", "proposals/p0a1b2c3d/accept"), ("POST", "proposals/p0a1b2c3d/reject"),
            ("GET", "sleep"), ("POST", "sleep"), ("POST", "sleep/accept"), ("POST", "sleep/reject"), ("POST", "retire"),
            ("GET", "items"), ("GET", "items/1"), ("GET", "items/123456789"), ("POST", "items/7/close"), ("POST", "items/7/answer"), ("GET", "inbox"), ("POST", "inbox"),
            ("POST", "stop"), ("POST", "waits/1/end"), ("POST", "waits/9007199254740991/end"), ("GET", "copies"),
            ("POST", "requests/1/outcome"), ("POST", "requests/9007199254740991/outcome")] {
            assert!(bots_op(m, &format!("{id}/{op}")), "{m} {op}");
        }
        // (the word that the settings of the workspace are fresh, the read of where the workers of its bots stand, and the read of
        // what its bots ask of the host: of no one bot)
        assert!(bots_op("POST", "fresh") && bots_op("GET", "progress") && bots_op("GET", "requests"));
        let (of_a_bot, progress_of_a_bot, requests_of_a_bot) = (format!("{id}/fresh"), format!("{id}/progress"), format!("{id}/requests"));
        for (m, op) in [("GET", "fresh"), ("PUT", "fresh"), ("POST", "fresh/now"), ("POST", "freshly"), ("POST", "/fresh"), ("POST", of_a_bot.as_str()),
            ("POST", "progress"), ("PUT", "progress"), ("GET", "progress/now"), ("GET", "/progress"), ("GET", progress_of_a_bot.as_str()),
            ("POST", "requests"), ("PUT", "requests"), ("DELETE", "requests"), ("GET", "requests/1"), ("GET", "/requests"), ("GET", "request"), ("GET", requests_of_a_bot.as_str()), ("POST", requests_of_a_bot.as_str())] { assert!(!bots_op(m, op), "{m} {op}"); }
        for (m, op) in [("GET", format!("{id}/texts/soul")), ("PUT", format!("{id}/context")), ("POST", format!("{id}/context")), ("DELETE", format!("{id}/context")), ("PUT", format!("{id}/texts/user")), ("PUT", format!("{id}/texts/../soul")),
            ("GET", format!("{id}/history/12a")), ("GET", format!("{id}/history/")), ("POST", format!("{id}/history/1/undo")), ("POST", format!("{id}/proposals/p0a1b2c3d/maybe")), ("POST", format!("{id}/proposals/x/accept")), ("PUT", format!("{id}/sleep")), ("POST", format!("{id}/sleep/maybe")), ("GET", format!("{id}/sleep/accept")),
            ("GET", format!("{id}/retire")), ("PUT", format!("{id}/retire")), ("POST", format!("{id}/retire/now")),
            ("POST", format!("{id}/items")), ("PUT", format!("{id}/items")), ("DELETE", format!("{id}/items/1")), ("PUT", format!("{id}/items/1")), ("POST", format!("{id}/items/1")), ("GET", format!("{id}/items/")), ("GET", format!("{id}/items/x")), ("GET", format!("{id}/items/1x")),
            ("GET", format!("{id}/items/-1")), ("GET", format!("{id}/items/1.5")), ("GET", format!("{id}/items/1234567890")), ("GET", format!("{id}/items/1/close")), ("GET", format!("{id}/items/1/answer")), ("GET", format!("{id}/items/1/events")), ("POST", format!("{id}/items/1/open")),
            ("POST", format!("{id}/items/x/close")), ("POST", format!("{id}/items//close")), ("POST", format!("{id}/items/1/close/now")), ("POST", format!("{id}/items/../retire")), ("PUT", format!("{id}/items/1/close")), ("POST", format!("{id}/items/1234567890/answer")),
            ("PUT", format!("{id}/inbox")), ("DELETE", format!("{id}/inbox")), ("POST", format!("{id}/inbox/1")), ("GET", format!("{id}/inbox/1")), ("POST", format!("{id}/inbox/")), ("GET", format!("{id}/inboxes")),
            ("POST", format!("{id}/copies")), ("PUT", format!("{id}/copies")), ("GET", format!("{id}/copies/x")), ("GET", format!("{id}/copy")),
            ("GET", format!("{id}/stop")), ("PUT", format!("{id}/stop")), ("POST", format!("{id}/stop/now")), ("POST", format!("{id}/stops")), ("POST", format!("{id}/waits")), ("POST", format!("{id}/waits/1")), ("GET", format!("{id}/waits/1/end")),
            ("POST", format!("{id}/waits/x/end")), ("POST", format!("{id}/waits//end")), ("POST", format!("{id}/waits/1/end/now")), ("POST", format!("{id}/waits/12345678901234567/end")), ("POST", format!("{id}/waits/../stop")),
            ("GET", format!("{id}/requests/1/outcome")), ("PUT", format!("{id}/requests/1/outcome")), ("POST", format!("{id}/requests/1")), ("POST", format!("{id}/requests/outcome")), ("POST", format!("{id}/requests//outcome")), ("POST", format!("{id}/requests/x/outcome")),
            ("POST", format!("{id}/requests/-1/outcome")), ("POST", format!("{id}/requests/1/outcome/now")), ("POST", format!("{id}/requests/1/outcomes")), ("POST", format!("{id}/requests/12345678901234567/outcome")), ("POST", format!("{id}/requests/../stop")), ("DELETE", format!("{id}/requests/1")),
            ("GET", "A1B2C3D4E5F6/context".into()), ("GET", "../../v1/fs/context".into()), ("GET", "a1b2c3/context".into()), ("GET", id.into()), ("GET", format!("{id}/context/x")), ("GET", "".into()), ("GET", format!("{id}//context"))] {
            assert!(!bots_op(m, &op), "{m} {op}");
        }
    }

    /// The proxy against an agentd that answers like the real one: the method, the path, the query and the body go as
    /// they are, the answer comes back; agentd's refusal keeps its words.
    #[tokio::test]
    async fn the_bot_routes_go_to_agentd_as_they_are() {
        type Seen = Arc<Mutex<Vec<(String, String, String)>>>;
        let seen: Seen = Default::default();
        let s2 = seen.clone();
        let fake = axum::Router::new().fallback(move |req: axum::extract::Request| { let seen = s2.clone(); async move {
            let (method, uri) = (req.method().to_string(), req.uri().clone());
            let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
            seen.lock().unwrap().push((method.clone(), uri.to_string(), String::from_utf8_lossy(&body).into_owned()));
            if auth != "Bearer t0k" { return (axum::http::StatusCode::UNAUTHORIZED, axum::Json(serde_json::json!({ "error": "an agentd token is needed" }))) }
            if uri.path().ends_with("/texts/owner") { return (axum::http::StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({ "error": "“Owner” must be 2000 characters at most" }))) }
            // the owner's answer: one that waits for a conversation of the bot, and a refusal with more than its words
            if uri.path().ends_with("/items/3/answer") { return (axum::http::StatusCode::OK, axum::Json(serde_json::json!({ "item": { "n": 3 }, "changed": true, "waits_for": "chat" }))) }
            if uri.path().ends_with("/items/4/answer") { return (axum::http::StatusCode::CONFLICT, axum::Json(serde_json::json!({ "error": "no. 4 has another question now — nothing was changed", "why": "ask" }))) }
            (axum::http::StatusCode::OK, axum::Json(serde_json::json!({ "ok": true, "path": uri.path() })))
        } });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, fake).await.unwrap(); });
        let c = crate::agentd::AgentdClient::with_addr(&addr.to_string(), "t0k".into());
        let id = "a1b2c3d4e5f6";
        let r = bots_forward(&c, "GET", &format!("{id}/history"), Some("file=soul&limit=5".into()), None).await.unwrap();
        assert_eq!(r["path"], format!("/v1/bots/{id}/history"));
        bots_forward(&c, "GET", &format!("{id}/context"), None, None).await.unwrap();
        bots_forward(&c, "PUT", &format!("{id}/texts/soul"), None, Some(serde_json::json!({ "text": "The personality", "by": "owner" }))).await.unwrap();
        bots_forward(&c, "POST", &format!("{id}/proposals/p0a1b2c3d/accept"), None, None).await.unwrap();
        bots_forward(&c, "POST", &format!("{id}/sleep"), None, Some(serde_json::json!({ "reason": "owner" }))).await.unwrap();
        // a bot's items: the list, one item with the query as it is, the owner's close with its body
        bots_forward(&c, "GET", &format!("{id}/items"), None, None).await.unwrap();
        let r = bots_forward(&c, "GET", &format!("{id}/items/3"), Some("after=12".into()), None).await.unwrap();
        assert_eq!(r["path"], format!("/v1/bots/{id}/items/3"));
        bots_forward(&c, "POST", &format!("{id}/items/3/close"), None, Some(serde_json::json!({ "status": "canceled", "note": "not needed" }))).await.unwrap();
        // the epoch in the body of the owner's close and answer, `?before=` of one item, `waits_for` of the answer pass as
        // they are; of a refusal only its words come on — its other fields (`why`) do not
        bots_forward(&c, "POST", &format!("{id}/items/3/close"), None, Some(serde_json::json!({ "status": "done", "epoch": "9f3c2b1a0d4e5f6a" }))).await.unwrap();
        bots_forward(&c, "GET", &format!("{id}/items/3"), Some("before=12".into()), None).await.unwrap();
        let r = bots_forward(&c, "POST", &format!("{id}/items/3/answer"), None, Some(serde_json::json!({ "ask": 5, "option": 0, "request_id": "r-1", "epoch": "9f3c2b1a0d4e5f6a" }))).await.unwrap();
        assert_eq!(r["waits_for"], "chat");
        let why = bots_forward(&c, "POST", &format!("{id}/items/4/answer"), None, Some(serde_json::json!({ "ask": 5, "option": 0, "request_id": "r-2" }))).await.unwrap_err().to_string();
        assert_eq!(why, "agentd: 409 — no. 4 has another question now — nothing was changed");
        let refused = bots_forward(&c, "PUT", &format!("{id}/texts/owner"), None, Some(serde_json::json!({ "text": "x" }))).await.unwrap_err().to_string();
        assert_eq!(refused, "agentd: 400 — “Owner” must be 2000 characters at most");
        let not = bots_forward(&c, "GET", "../fs?path=/etc", None, None).await.unwrap_err().to_string();
        assert!(not.contains("not found"), "{not}");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.iter().map(|(m, u, _)| (m.as_str(), u.as_str())).collect::<Vec<_>>(), [
            ("GET", format!("/v1/bots/{id}/history?file=soul&limit=5").as_str()), ("GET", format!("/v1/bots/{id}/context").as_str()), ("PUT", format!("/v1/bots/{id}/texts/soul").as_str()),
            ("POST", format!("/v1/bots/{id}/proposals/p0a1b2c3d/accept").as_str()), ("POST", format!("/v1/bots/{id}/sleep").as_str()),
            ("GET", format!("/v1/bots/{id}/items").as_str()), ("GET", format!("/v1/bots/{id}/items/3?after=12").as_str()), ("POST", format!("/v1/bots/{id}/items/3/close").as_str()),
            ("POST", format!("/v1/bots/{id}/items/3/close").as_str()), ("GET", format!("/v1/bots/{id}/items/3?before=12").as_str()), ("POST", format!("/v1/bots/{id}/items/3/answer").as_str()), ("POST", format!("/v1/bots/{id}/items/4/answer").as_str()),
            ("PUT", format!("/v1/bots/{id}/texts/owner").as_str())]);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&seen[7].2).unwrap(), serde_json::json!({ "status": "canceled", "note": "not needed" }));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&seen[8].2).unwrap(), serde_json::json!({ "status": "done", "epoch": "9f3c2b1a0d4e5f6a" }));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&seen[10].2).unwrap(), serde_json::json!({ "ask": 5, "option": 0, "request_id": "r-1", "epoch": "9f3c2b1a0d4e5f6a" }));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&seen[2].2).unwrap(), serde_json::json!({ "text": "The personality", "by": "owner" }));
        assert_eq!(seen[3].2, "{}", "a POST without a body goes as an empty object");
    }

    /// The adapter's look at a bot's copies may take longer than the client's 10 s — git in each copy: the core waits for it up to
    /// `COPIES_WAIT_SECS`, and the answer comes.
    #[tokio::test]
    async fn the_look_at_the_copies_is_waited_for_longer() {
        let fake = axum::Router::new().route("/v1/bots/{id}/copies", axum::routing::get(|| async { tokio::time::sleep(std::time::Duration::from_secs(11)).await; axum::Json(serde_json::json!({ "at": 1, "copies": [], "copies_max": 4 })) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, fake).await.unwrap(); });
        let c = crate::agentd::AgentdClient::with_addr(&addr.to_string(), "t0k".into());
        let t = std::time::Instant::now();
        let r = bots_forward(&c, "GET", "a1b2c3d4e5f6/copies", None, None).await.unwrap();
        assert!(r["copies_max"] == 4 && t.elapsed() >= std::time::Duration::from_secs(11), "{r}");
    }

    /// What agentd refuses about an item reaches the service with its status: "not found", a bad request, and a close
    /// that would undo another one — agentd words that conflict the way the core knows one by.
    #[test]
    fn a_refusal_about_an_item_keeps_its_status() {
        use axum::response::IntoResponse;
        let status = |m: &str| super::ApiError(anyhow::anyhow!("{m}")).into_response().status().as_u16();
        assert_eq!(status("agentd: 404 — no. 77 not found with the bot: there is no such number, or it was closed long ago and taken off the list"), 404);
        assert_eq!(status("agentd: 400 — status must be done or canceled"), 400);
        assert_eq!(status("agentd: 409 — no. 2 is already closed in another way (cancelled) — nothing was changed: only the bot can open it again"), 409);
        let op = "a1b2c3d4e5f6/items/1/reopen";
        assert_eq!(super::ApiError(anyhow::anyhow!(said!("bot: not found — {op}"))).into_response().status().as_u16(), 404);
        // the refusals of the owner's answer to a bot's question (agentd botitems.rs `answer_route`): a conflict reaches the
        // service as a conflict, not as a failure of the core; a request the adapter does not take, as one
        for m in ["no. 3 has another question now — nothing was changed", "no. 3 no longer has this question — nothing was changed", "no. 3 is already closed — nothing was changed",
            // … and of a close or an answer that names another store's epoch
            "the bot's list was begun anew: no. 3 may be something else now — nothing was changed"] { assert_eq!(status(&format!("agentd: 409 — {m}")), 409, "{m}"); }
        // a store of the items that does not read is a failure of the workspace, in words the core does not take for another
        // status
        for m in ["the file of the bot's records (items/items.json) cannot be read: it is left as it is — the bot's records are unavailable until the file is fixed or moved aside", "the bot's records cannot be written to the disk", "the bot's home is unavailable"] { assert_eq!(status(&format!("agentd: 500 — {m}")), 500, "{m}"); }
        for m in ["this question has no options — answer in your own words (text)", "option must be the number of an option, 0 to 1", "request_id must be the id of a request: Latin letters, digits, - _ . :, up to 120 characters"] { assert_eq!(status(&format!("agentd: 400 — {m}")), 400, "{m}"); }
        // the refusals of a delivery of the host's inbox (agentd botinbox.rs `deliver_route`): a conversation that is not there, or
        // no living one of the bot, reaches the service as a conflict
        for m in ["there is no chat c0000000 in this workspace — nothing was changed", "the chat c0000000 is not open with the bot — nothing was changed"] { assert_eq!(status(&format!("agentd: 409 — {m}")), 409, "{m}"); }
        for m in ["n must be the number of an inbox record: an integer from 1", "chat must be the id of a chat", "the message is empty"] { assert_eq!(status(&format!("agentd: 400 — {m}")), 400, "{m}"); }
    }

    /// The host's inbox: a delivery — its body — and the states of the numbers — their query — go to agentd as they are, and
    /// what agentd answers comes back as it is.
    #[tokio::test]
    async fn the_inbox_goes_to_agentd_as_it_is() {
        type Seen = Arc<Mutex<Vec<(String, String, String)>>>;
        let seen: Seen = Default::default();
        let s2 = seen.clone();
        let fake = axum::Router::new().fallback(move |req: axum::extract::Request| { let seen = s2.clone(); async move {
            let (method, uri) = (req.method().to_string(), req.uri().clone());
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
            seen.lock().unwrap().push((method.clone(), uri.to_string(), String::from_utf8_lossy(&body).into_owned()));
            if method == "POST" { return axum::Json(serde_json::json!({ "n": 1796000000123u64, "chat": "c1", "state": "queued" })) }
            axum::Json(serde_json::json!({ "states": [{ "n": 1796000000123u64, "state": "dropped", "why": "refused" }], "v": 7 }))
        } });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, fake).await.unwrap(); });
        let c = crate::agentd::AgentdClient::with_addr(&addr.to_string(), "t0k".into());
        let id = "a1b2c3d4e5f6";
        let body = serde_json::json!({ "n": 1796000000123u64, "chat": "c1", "content": [{ "type": "text", "text": "the digest" }], "kind": "scheduled" });
        assert_eq!(bots_forward(&c, "POST", &format!("{id}/inbox"), None, Some(body.clone())).await.unwrap()["state"], "queued");
        let r = bots_forward(&c, "GET", &format!("{id}/inbox"), Some("n=1796000000123,1796000000124".into()), None).await.unwrap();
        assert_eq!(r["states"][0]["why"], "refused");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.iter().map(|(m, u, _)| (m.as_str(), u.as_str())).collect::<Vec<_>>(), [("POST", format!("/v1/bots/{id}/inbox").as_str()), ("GET", format!("/v1/bots/{id}/inbox?n=1796000000123,1796000000124").as_str())]);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&seen[0].2).unwrap(), body);
    }
}

#[cfg(test)]
mod internal_tests {
    /// Only the notification channels' scopes are served by the routes for local services: no app secret can be read
    /// or replaced through them.
    #[test]
    fn only_notify_scopes() {
        assert!(super::notify_scope("notify:ch_0a1b2c3d4e5f").is_ok());
        for bad in ["app:ntfy", "notify:", "notify:../x", "notify:a b", "agents", "", "mcp:", "mcp:../x", "mcp:a/b", "account:claude-1", "mcpx:a"] { assert!(super::notify_scope(bad).is_err(), "{bad}"); }
        assert!(super::notify_scope("mcp:3f9a0c1d2e4b5a69").is_ok());
    }

    /// The routes for local services answer a service on the loopback address and nothing that looks like a browser.
    #[test]
    fn internal_routes_refuse_what_looks_like_a_browser() {
        let h = |pairs: &[(&str, &str)]| { let mut m = axum::http::HeaderMap::new(); for (k, v) in pairs { m.insert(axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap()); } m };
        for host in ["127.0.0.1:7100", "localhost:7100", "127.0.0.1", "[::1]:7100"] { assert!(super::from_local_service(&h(&[("host", host)])), "{host}"); }
        // a name rebound to the loopback address, an address of another interface, no host at all
        for host in ["evil.example:7100", "stand.tail.ts.net", "172.17.0.1:7100", "127.0.0.1.evil.example:7100", ""] { assert!(!super::from_local_service(&h(&[("host", host)])), "{host}"); }
        for mark in ["origin", "referer", "cookie", "sec-fetch-site", "sec-fetch-mode"] { assert!(!super::from_local_service(&h(&[("host", "127.0.0.1:7100"), (mark, "x")])), "{mark}"); }
    }

    /// The key of the internal routes is made once, kept in a file only its owner reads, and compared whole.
    #[test]
    fn the_internal_key_is_made_once_and_kept_private() {
        let dir = std::env::temp_dir().join(format!("cloudd-key-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        let path = dir.join("internal.token");
        let a = super::internal_token(&path).unwrap(); let b = super::internal_token(&path).unwrap();
        assert_eq!(a, b); assert_eq!(a.len(), 64); assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600); }
        assert!(super::same_key(&a, &b) && !super::same_key(&a, "") && !super::same_key(&a, &a[..63]) && !super::same_key(&a, &format!("{}x", &a[..63])));
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A hostile adapter against the API: what it answers does not reach a browser as it is.
#[cfg(test)]
mod adapter_tests {
    use super::*;
    use crate::agentd::AgentdClient;

    async fn serve(app: axum::Router) -> std::net::SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        addr
    }
    fn hv<'a>(r: &'a Response, k: header::HeaderName) -> &'a str { r.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("") }

    #[test]
    fn refusals_of_an_adapter_are_a_bad_gateway() {
        let ip = "10.77.9.5";
        for msg in [said!("agentd: redirect refused"), said!("agentd: the answer is over the limit of {}", "16 MiB"), said!("the adapter returned a bad id"), said!("the address of the workspace is outside the project network ({ip})")] {
            assert_eq!(ApiError(anyhow::anyhow!(msg.clone())).into_response().status(), StatusCode::BAD_GATEWAY, "{msg}");
        }
    }

    /// "Stop" is passed on as such (`?stop=1`): the adapter removes nothing for it. A DELETE that says nothing goes as it did.
    #[tokio::test]
    async fn a_stop_is_told_to_the_adapter_as_a_stop() {
        let seen: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let log = seen.clone();
        let fake = axum::Router::new().fallback(move |r: axum::extract::Request| { let log = log.clone(); async move { log.lock().unwrap().push(format!("{} {}", r.method(), r.uri())); StatusCode::ACCEPTED } });
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let p = format!("ws-{}", uuid::Uuid::new_v4().simple());
        crate::tests::add_project(&s, &p, 2);
        s.agents.adapters.lock().unwrap().insert(p.clone(), serve(fake).await.to_string());
        for stop in [Some("1".to_string()), None] { assert_eq!(session_delete(State(s.clone()), Path((p.clone(), "c1".into())), Query(StopQuery { stop })).await.unwrap_or_else(|_| panic!("refused")), StatusCode::ACCEPTED); }
        assert_eq!(*seen.lock().unwrap(), ["DELETE /v1/sessions/c1?stop=1", "DELETE /v1/sessions/c1"]);
    }

    /// `silent` is the core's to hear, not the adapter's: a chat made or brought back so ends its turns without a word, until somebody brings it back without it — the owner, for a question of his own.
    #[tokio::test]
    async fn a_chat_is_silent_until_it_is_brought_back_without_that_word() {
        let seen: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>> = Default::default(); let log = seen.clone();
        let fake = axum::Router::new().route("/v1/sessions", axum::routing::post(move |Json(b): Json<serde_json::Value>| { let log = log.clone(); async move { log.lock().unwrap().push(b); Json(serde_json::json!({ "id": "c1" })) } }));
        let d = tempfile::tempdir().unwrap(); let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await); crate::tests::add_project(&s, "ws", 2);
        s.agents.adapters.lock().unwrap().insert("ws".into(), serve(fake).await.to_string());
        for (body, silent) in [(serde_json::json!({ "agent": "claude", "account": "", "silent": true }), 1), (serde_json::json!({ "resume": "c1", "account": "" }), 0), (serde_json::json!({ "resume": "c1", "account": "", "silent": true }), 1), (serde_json::json!({ "resume": "c1", "account": "", "silent": false }), 0)] {
            assert!(session_create(State(s.clone()), Path("ws".into()), Json(body.clone())).await.is_ok(), "{body}"); assert_eq!(s.agents.silent.read().unwrap().len(), silent, "{body}"); assert!(seen.lock().unwrap().last().unwrap().get("silent").is_none());
        }
    }

    /// The delivery of a turn of a room says `silent: true` to the core: the ends of that chat's turns are not told from then on — also when the adapter's answer
    /// is lost —, and the adapter hears nothing of the word. Any other delivery goes as it came.
    #[tokio::test]
    async fn a_silent_delivery_quiets_its_chat_and_keeps_the_word_from_the_adapter() {
        let seen: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>> = Default::default();
        let log = seen.clone();
        let fake = axum::Router::new().fallback(move |Json(b): Json<serde_json::Value>| { let log = log.clone(); async move { let bad = b["n"] == 2; log.lock().unwrap().push(b); if bad { StatusCode::BAD_GATEWAY.into_response() } else { Json(serde_json::json!({ "state": "queued" })).into_response() } } });
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let p = format!("ws-{}", uuid::Uuid::new_v4().simple());
        crate::tests::add_project(&s, &p, 2);
        s.agents.adapters.lock().unwrap().insert(p.clone(), serve(fake).await.to_string());
        let post = |op: &str, b: serde_json::Value| bots_post(State(s.clone()), Path((p.clone(), op.to_string())), b.to_string().into());
        let op = "a1b2c3d4e5f6/inbox";
        assert!(post(op, serde_json::json!({ "n": 1, "chat": "c1", "silent": true })).await.is_ok() && post(op, serde_json::json!({ "n": 2, "chat": "c2", "silent": true })).await.is_err() && post(op, serde_json::json!({ "n": 3, "chat": "c3" })).await.is_ok());
        let mut quiet: Vec<String> = s.agents.silent.read().unwrap().keys().cloned().collect();
        quiet.sort();
        assert_eq!(quiet, [format!("{p}:c1"), format!("{p}:c2")]);
        assert!(seen.lock().unwrap().iter().all(|b| b.get("silent").is_none()));
    }

    /// A conversation made by an adapter that names it `../../projects/victim?` is a 502, and nothing of the answer
    /// goes on; a plain id passes.
    #[tokio::test]
    async fn a_created_conversation_with_an_id_that_is_not_plain_is_refused() {
        let fake = axum::Router::new().route("/v1/sessions", axum::routing::post(|Json(b): Json<serde_json::Value>| async move {
            let id = b["want"].as_str().unwrap_or("").to_string();
            Json(serde_json::json!({ "id": id, "title": "x", "secret": "should not pass" }))
        }));
        let c = AgentdClient::with_addr(&serve(fake).await.to_string(), "t".into());
        let e = session_create_at(&c, &serde_json::json!({ "want": "../../projects/victim?" })).await.unwrap_err();
        let r = ApiError(e).into_response();
        assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
        let body = String::from_utf8(axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
        assert!(body.contains("the adapter returned a bad id") && !body.contains("should not pass") && !body.contains("victim"), "{body}");
        let ok = session_create_at(&c, &serde_json::json!({ "want": "c7dbb11a-ada7-4835-a694-d8bdb0634f82" })).await.unwrap();
        assert_eq!(ok["id"], "c7dbb11a-ada7-4835-a694-d8bdb0634f82");
    }

    /// The event stream through the core: a snapshot loses the entries with ids that are not plain, a frame above 8 MiB
    /// and a binary frame are dropped, and a message above the explicit limit of the connection (16 MiB, sent in two
    /// frames each under the frame limit) ends the stream.
    #[tokio::test]
    async fn the_event_stream_is_checked_on_the_way() {
        use axum::extract::ws::WebSocketUpgrade;
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::protocol::frame::{coding::{Data, OpCode}, Frame};
        use tokio_tungstenite::tungstenite::Message as U;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = l.accept().await.unwrap();
            let mut s = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let snap = serde_json::json!({ "kind": "snapshot", "sessions": [{ "id": "s1" }, { "id": "../../projects/victim?" }], "ptys": [{ "id": "p1" }, { "id": "p/2" }] });
            s.send(U::Text(snap.to_string().into())).await.unwrap();
            s.send(U::Text(format!(r#"{{"kind":"ping","pad":"{}"}}"#, "x".repeat(9 << 20)).into())).await.unwrap();
            s.send(U::Binary(vec![1u8; 16].into())).await.unwrap();
            s.send(U::Text(r#"{"kind":"ping"}"#.into())).await.unwrap();
            // one 18 MiB message in two 9 MiB frames: above the connection's message limit, so the stream ends here
            let _ = s.send(U::Frame(Frame::message(vec![b' '; 9 << 20], OpCode::Data(Data::Text), false))).await;
            let _ = s.send(U::Frame(Frame::message(vec![b' '; 9 << 20], OpCode::Data(Data::Continue), true))).await;
            let _ = s.send(U::Text(r#"{"kind":"ping","last":true}"#.into())).await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        let c = AgentdClient::with_addr(&fake.to_string(), "t".into());
        let proxy = axum::Router::new().route("/ws", axum::routing::get(move |ws: WebSocketUpgrade| { let c = c.clone(); async move {
            let up = c.ws_connect("/v1/events", crate::agentd::WS_EVENTS_MSG_MAX).await.unwrap();
            ws.on_upgrade(move |sock| pty_relay(sock, up, Some("p".into())))
        } }));
        let addr = serve(proxy).await;
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
        let mut got = Vec::new();
        let read = async { while let Some(Ok(m)) = client.next().await { if let tokio_tungstenite::tungstenite::Message::Text(t) = m { got.push(t.to_string()) } else if m.is_binary() { got.push("binary".into()) } } };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(4), read).await;
        assert_eq!(got.len(), 2, "{:?}", got.iter().map(|g| g.chars().take(80).collect::<String>()).collect::<Vec<_>>());
        let first: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
        assert_eq!(first, serde_json::json!({ "kind": "snapshot", "sessions": [{ "id": "s1" }], "ptys": [{ "id": "p1" }] }));
        assert_eq!(got[1], r#"{"kind":"ping"}"#);
    }

    /// An adapter flooding its event stream with snapshots: a subscriber gets at most 10 a second, each one newer than
    /// the one before, and the newest last; pings go on at once meanwhile. Real time, about a second.
    #[tokio::test]
    async fn snapshots_reach_a_subscriber_at_most_ten_a_second_and_the_newest_last() {
        use tokio_tungstenite::tungstenite::Message as U;
        type Got = std::sync::Arc<std::sync::Mutex<Vec<(std::time::Instant, String)>>>;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<U, std::io::Error>>();
        let from = Box::pin(futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|m| (m, rx)) }));
        let got: Got = Default::default();
        let to = Box::pin(futures_util::sink::unfold(got.clone(), |got: Got, m: axum::extract::ws::Message| async move {
            if let axum::extract::ws::Message::Text(t) = m { got.lock().unwrap().push((std::time::Instant::now(), t.to_string())); }
            Ok::<_, std::io::Error>(got)
        }));
        let relay = tokio::spawn(async move { relay_events(from, to, "p").await });
        let snap = |n: usize| U::Text(serde_json::json!({ "kind": "snapshot", "n": n, "sessions": [{ "id": format!("s{n}") }], "ptys": [] }).to_string().into());
        let t0 = std::time::Instant::now();
        // 400 snapshots, one every 2 ms, with a ping after every 50th
        for n in 0..400 {
            tx.send(Ok(snap(n))).unwrap();
            if n % 50 == 49 { tx.send(Ok(U::Text(r#"{"kind":"ping"}"#.into()))).unwrap(); }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        let burst = t0.elapsed();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        drop(tx);
        relay.await.unwrap();
        let got = got.lock().unwrap().clone();
        let snaps: Vec<(std::time::Instant, u64)> = got.iter().filter_map(|(t, s)| serde_json::from_str::<serde_json::Value>(s).ok().filter(|v| v["kind"] == "snapshot").map(|v| (*t, v["n"].as_u64().unwrap()))).collect();
        let pings = got.iter().filter(|(_, s)| s == r#"{"kind":"ping"}"#).count();
        let most = 2 + (burst + std::time::Duration::from_millis(300)).as_millis() as usize / 100;
        assert!(snaps.len() >= 3 && snaps.len() <= most, "{} snapshots in {burst:?} (at most {most})", snaps.len());
        assert!(snaps.windows(2).all(|w| w[1].1 > w[0].1), "never an older one after a newer: {:?}", snaps.iter().map(|s| s.1).collect::<Vec<_>>());
        assert!(snaps.windows(2).all(|w| w[1].0 - w[0].0 >= std::time::Duration::from_millis(80)), "about 100 ms apart");
        assert_eq!((snaps[0].1, snaps.last().unwrap().1), (0, 399), "the first at once, the newest last");
        assert_eq!(pings, 8, "pings are not paced");
    }

    #[test]
    fn a_file_is_a_page_only_when_it_is_a_raster_image() {
        let html = file_response("index.html", b"<script>fetch('/api/projects',{method:'DELETE'})</script>".to_vec());
        assert!(hv(&html, header::CONTENT_DISPOSITION).starts_with("attachment;"), "{}", hv(&html, header::CONTENT_DISPOSITION));
        assert_eq!(hv(&html, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
        assert_eq!(hv(&html, header::CONTENT_SECURITY_POLICY), "sandbox");
        assert!(!hv(&html, header::CONTENT_TYPE).contains("html"), "{}", hv(&html, header::CONTENT_TYPE));
        let png = file_response("shot.PNG", vec![0x89, b'P', b'N', b'G']);
        assert_eq!(hv(&png, header::CONTENT_TYPE), "image/png");
        assert_eq!(hv(&png, header::CONTENT_DISPOSITION), "inline; filename=\"shot.PNG\"");
        assert_eq!((hv(&png, header::X_CONTENT_TYPE_OPTIONS), hv(&png, header::CONTENT_SECURITY_POLICY)), ("nosniff", "sandbox"));
        let svg = file_response("logo.svg", b"<svg onload=alert(1)/>".to_vec());
        assert!(hv(&svg, header::CONTENT_DISPOSITION).starts_with("attachment;"));
        assert_eq!(hv(&svg, header::CONTENT_SECURITY_POLICY), "sandbox");
        for (name, ctype) in [("a.md", "text/markdown; charset=utf-8"), ("a.json", "application/json; charset=utf-8"), ("a.rs", "text/plain; charset=utf-8"), ("a.xml", "text/plain; charset=utf-8"), ("a.pdf", "application/octet-stream"), ("a.xhtml", "application/octet-stream"), ("noext", "application/octet-stream")] {
            let r = file_response(name, vec![]);
            assert_eq!(hv(&r, header::CONTENT_TYPE), ctype, "{name}");
            assert!(hv(&r, header::CONTENT_DISPOSITION).starts_with("attachment;"), "{name}");
        }
        // names: no quotes, CR/LF or path separators; at most 120 characters; a non-ASCII name in filename*
        let d = disposition(false, "x\"; evil=1\r\nSet-Cookie: a=b.html");
        assert_eq!(d, "attachment; filename=\"x; evil=1Set-Cookie: a=b.html\"");
        assert_eq!(disposition(false, "a\\..\\x.html"), "attachment; filename=\"x.html\"");
        assert_eq!(disposition(false, "../../etc/passwd"), "attachment; filename=\"passwd\"");
        assert_eq!(disposition(false, &"a".repeat(300)).len(), "attachment; filename=\"\"".len() + 120);
        assert_eq!(disposition(false, "résumé.md"), "attachment; filename=\"r_sum_.md\"; filename*=UTF-8''r%C3%A9sum%C3%A9.md");
        assert_eq!(disposition(true, ""), "inline; filename=\"file\"");
    }

    /// The adapter's own type and disposition never go on: `text/html` inline becomes a download of octet-stream; a
    /// raster image by the requested name is shown in place with the core's type; a conversation export is a download.
    #[tokio::test]
    async fn an_adapter_answering_html_is_not_passed_through() {
        let fake = axum::Router::new()
            .route("/v1/fs/file", axum::routing::get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CONTENT_DISPOSITION, "inline; filename=\"x.html\""), (header::CACHE_CONTROL, "public, max-age=31536000")], "<script>alert(1)</script>") }))
            .route("/v1/sessions/s1/download", axum::routing::get(|| async { ([(header::CONTENT_TYPE, "text/html"), (header::CONTENT_DISPOSITION, "inline; filename=\"../../evil\\\".html\"")], "<script>alert(1)</script>") }))
            .route("/v1/sessions/s2/download", axum::routing::get(|| async { ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"my-chat.md\"")], "# chat") }));
        let c = AgentdClient::with_addr(&serve(fake).await.to_string(), "t".into());
        let (_, h, body) = c.raw_get("/v1/fs/file?path=x").await.unwrap();
        for (path, download) in [("~/site/index.html", false), ("~/notes.md", false), ("~/x", true)] {
            let r = adapter_file_response(path, download, &h, body.clone());
            assert_eq!(hv(&r, header::CONTENT_TYPE), "application/octet-stream", "{path}");
            assert!(hv(&r, header::CONTENT_DISPOSITION).starts_with("attachment;"), "{path}");
            assert_eq!((hv(&r, header::X_CONTENT_TYPE_OPTIONS), hv(&r, header::CONTENT_SECURITY_POLICY), hv(&r, header::CACHE_CONTROL)), ("nosniff", "sandbox", "no-store"), "{path}");
        }
        let img = adapter_file_response("~/shot.png", false, &h, body.clone());
        assert_eq!((hv(&img, header::CONTENT_TYPE), hv(&img, header::CONTENT_DISPOSITION)), ("image/png", "inline; filename=\"shot.png\""));
        let img = adapter_file_response("~/shot.png", true, &h, body.clone());
        assert!(hv(&img, header::CONTENT_DISPOSITION).starts_with("attachment;"), "download=1 is a download");
        let (_, h, body) = c.raw_get("/v1/sessions/s1/download").await.unwrap();
        let r = download_response(&h, body);
        assert_eq!(hv(&r, header::CONTENT_TYPE), "application/octet-stream");
        let d = hv(&r, header::CONTENT_DISPOSITION).to_string();
        assert!(d.starts_with("attachment;") && !d.contains('/') && !d.contains('\\'), "{d}");
        assert_eq!(hv(&r, header::CONTENT_SECURITY_POLICY), "sandbox");
        let (_, h, body) = c.raw_get("/v1/sessions/s2/download").await.unwrap();
        let r = download_response(&h, body);
        assert_eq!((hv(&r, header::CONTENT_TYPE), hv(&r, header::CONTENT_DISPOSITION)), ("text/markdown; charset=utf-8", "attachment; filename=\"my-chat.md\""));
        for (t, want) in [(Some("image/svg+xml"), "image/svg+xml"), (Some("application/pdf"), "application/octet-stream"), (Some("TEXT/PLAIN; charset=latin1"), "text/plain; charset=utf-8"), (Some("application/json"), "application/json; charset=utf-8"), (None, "application/octet-stream"), (Some("text/html"), "application/octet-stream"), (Some("application/xhtml+xml"), "application/octet-stream")] {
            assert_eq!(type_from_adapter(t), want, "{t:?}");
        }
    }

    /// A core whose project `srv` is an owner's server answered by `fake` (the core reaches a server by its record).
    async fn core_with_adapter(dir: &std::path::Path, fake: axum::Router) -> Service { core_with_adapter_on(dir, fake, Default::default()).await }
    /// `core_with_adapter` over the fake Incus `incus`.
    async fn core_with_adapter_on(dir: &std::path::Path, fake: axum::Router, incus: std::sync::Arc<std::sync::Mutex<crate::tests::FakeIncus>>) -> Service {
        let addr = serve(fake).await;
        let s = crate::tests::test_service(dir, crate::tests::fake_incus(dir, incus).await);
        s.store.put_host(&serde_json::from_value(serde_json::json!({ "name": "srv", "addr": "127.0.0.1", "port": addr.port(), "status": "online", "created_at": "t" })).unwrap()).unwrap();
        s.store.put_secret(&crate::hosts::secret_scope("srv"), crate::agentd::TOKEN_KEY, "t").unwrap();
        s
    }
    fn status_of(r: R<serde_json::Value>) -> u16 { match r { Ok(_) => 200, Err(e) => e.into_response().status().as_u16() } }

    /// Objects the adapter makes or describes that carry ids into addresses: the terminal of the native TUI, one
    /// conversation with its TUI terminal and queued messages, one terminal with its conversation, the conversation
    /// brought up anew on another account, the hidden terminal of an Antigravity sign-in. An id that is not plain is the
    /// 502 of `created`; a queued message with one is dropped.
    #[tokio::test]
    async fn ids_in_single_objects_of_an_adapter_are_checked() {
        use axum::routing::{get, post};
        let evil = "../../projects/victim?";
        let fake = axum::Router::new()
            .route("/v1/sessions/{id}", get(move |Path(id): Path<String>| async move { Json(match id.as_str() {
                "good" => serde_json::json!({ "info": { "id": "good", "tui": "p1", "alive": false, "queued": [{ "id": "q1" }, { "id": evil }] }, "pending": [], "caps": {} }),
                "badtui" => serde_json::json!({ "info": { "id": "badtui", "tui": evil }, "pending": [] }),
                "badid" => serde_json::json!({ "info": { "id": evil }, "pending": [] }),
                _ => serde_json::json!({ "pending": [] }),
            }) }))
            .route("/v1/ptys/{id}", get(move |Path(id): Path<String>| async move { Json(serde_json::json!({ "id": id, "session": if id == "good" { "s1" } else { evil } })) }))
            .route("/v1/sessions/{id}/tui", post(move |Path(id): Path<String>| async move { Json(serde_json::json!({ "id": if id == "evil" { evil } else { "p9" }, "session": id, "tui": true })) }))
            .route("/v1/sessions", post(move || async move { Json(serde_json::json!({ "id": evil, "title": "x" })) }))
            .route("/v1/ptys", post(move || async move { Json(serde_json::json!({ "id": evil })) }));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        let at = |id: &str| Path(("srv".to_string(), id.to_string()));
        let ok = session_get(State(s.clone()), at("good")).await.ok().unwrap().0;
        assert_eq!((ok["info"]["tui"].clone(), ok["info"]["queued"].clone(), ok["caps"].clone()), (serde_json::json!("p1"), serde_json::json!([{ "id": "q1" }]), serde_json::json!({})));
        for id in ["badtui", "badid", "noinfo"] { assert_eq!(status_of(session_get(State(s.clone()), at(id)).await), 502, "{id}"); }
        assert_eq!(pty_get(State(s.clone()), at("good")).await.ok().unwrap().0["session"], "s1");
        assert_eq!(status_of(pty_get(State(s.clone()), at("bad")).await), 502);
        assert_eq!(session_tui(State(s.clone()), at("s1"), Json(serde_json::json!({}))).await.ok().unwrap().0["id"], "p9");
        assert_eq!(status_of(session_tui(State(s.clone()), at("evil"), Json(serde_json::json!({}))).await), 502);
        // a session's terminal that names a conversation whose id is not plain
        assert_eq!(status_of(session_tui(State(s.clone()), at("..x"), Json(serde_json::json!({}))).await), 502);
        let e = s.reassign_session_account("srv", "good", None, false, false, None).await.unwrap_err();
        assert_eq!(ApiError(e).into_response().status(), StatusCode::BAD_GATEWAY);
        let e = s.oauth_start_agy("srv").await.unwrap_err();
        assert_eq!(e.to_string(), "the adapter returned a bad id");
    }

    /// The sign-in terminal runs the CLI without the gate's variables and exits with its code; a terminal sign-in whose
    /// CLI failed, or that left no sign-in file, is a 422 that names the exit code, the last lines of the terminal
    /// (masked) and the CLI's version.
    #[tokio::test]
    async fn a_failed_terminal_sign_in_says_why_with_the_last_lines() {
        use axum::routing::{get, post};
        use std::sync::{Arc, Mutex};
        let exit = Arc::new(Mutex::new(1i64));
        let made: Arc<Mutex<Vec<serde_json::Value>>> = Default::default();
        let (e2, m2) = (exit.clone(), made.clone());
        let fake = axum::Router::new()
            .route("/v1/ptys", post(move |Json(b): Json<serde_json::Value>| { let m = m2.clone(); async move { m.lock().unwrap().push(b); Json(serde_json::json!({ "id": "p1" })) } }))
            .route("/v1/ptys/{id}", get(move |Path(id): Path<String>| { let e = e2.clone(); async move { Json(serde_json::json!({ "id": id, "alive": false, "exit_code": *e.lock().unwrap() })) } }))
            .route("/v1/ptys/{id}/text", get(|| async { Json(serde_json::json!({ "text": "Claude sign-in: open the link\nhttps://claude.com/cai/oauth/authorize?code=true&state=Zx81kQ\nPaste code here > abcDEF1234567890ghijKLMN#st4567890\nOAuth error: Request failed with status code 400\n\n[CLI version: 2.1.284 (Claude Code)]\n[exit: 1] close the window — the sign-in will be imported\n" })) }));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        let r = account_login(State(s.clone()), Json(LoginBody { provider: "claude".into(), project: "srv".into() })).await.ok().unwrap().0;
        let dir = r["dir"].as_str().unwrap().to_string();
        let cmd = made.lock().unwrap()[0]["cmd"][2].as_str().unwrap().to_string();
        assert!(cmd.contains("&& unset ANTHROPIC_BASE_URL ANTHROPIC_AUTH_TOKEN ANTHROPIC_API_KEY &&") && cmd.ends_with("exit $rc"), "{cmd}");
        let import = || account_import(State(s.clone()), Json(crate::accounts::AccountImport { provider: "claude".into(), project: "srv".into(), label: None, dir: Some(dir.clone()), pty: None }));
        async fn body(r: Response) -> (u16, serde_json::Value) { (r.status().as_u16(), serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap()) }
        let (st, v) = body(import().await.ok().unwrap()).await;
        assert_eq!(st, 422, "{v}");
        let msg = v["error"].as_str().unwrap();
        assert!(msg.starts_with("the Claude sign-in in srv failed: the CLI ended with code 1.\nLast lines of the terminal:\nClaude sign-in: open the link\nhttps://claude.com/cai/oauth/authorize?…\nPaste code here > [hidden]\nOAuth error: Request failed with status code 400\n"), "{msg}");
        assert!(msg.ends_with("update Claude Code in the workspace (version 2.1.284 is installed now)."), "{msg}");
        assert!(!msg.contains("Zx81kQ") && !msg.contains("abcDEF") && !msg.contains("[exit"), "{msg}");
        assert_eq!((v["login"]["exit_code"].clone(), v["login"]["version"].clone(), v["login"]["tail"].as_array().map(Vec::len)), (serde_json::json!(1), serde_json::json!("2.1.284"), Some(4)));
        // the CLI said nothing went wrong, but no sign-in file is there
        *exit.lock().unwrap() = 0;
        let (st, v) = body(import().await.ok().unwrap()).await;
        assert_eq!(st, 422, "{v}");
        let file = format!("{dir}/.credentials.json");
        assert!(v["error"].as_str().unwrap().starts_with(&format!("the Claude sign-in in srv failed: the CLI ended without an error, but the sign-in file {file} is not there.\nLast lines")), "{v}");
        assert_eq!(v["login"]["missing"], serde_json::json!(file));
        // a directory without a recorded terminal: the terminal the page names, if its id is plain
        let other = |pty: &str| account_import(State(s.clone()), Json(crate::accounts::AccountImport { provider: "claude".into(), project: "srv".into(), label: None, dir: Some("/home/coder/.cloudos/logins/claude-9".into()), pty: Some(pty.into()) }));
        let (_, v) = body(other("p1").await.ok().unwrap()).await;
        assert_eq!(v["login"]["tail"].as_array().map(Vec::len), Some(4), "{v}");
        let (_, v) = body(other("../p1").await.ok().unwrap()).await;
        assert!(v["error"].as_str().unwrap().contains("is not there (the text of the terminal is unavailable)"), "{v}");
    }

    /// The `rm` calls the fake Incus saw, as their paths.
    fn removed(incus: &std::sync::Mutex<crate::tests::FakeIncus>) -> Vec<Vec<String>> {
        incus.lock().unwrap().execs.iter().filter(|(_, c)| c.first().map(String::as_str) == Some("rm")).map(|(_, c)| c[3..].to_vec()).collect()
    }

    /// The directory of a terminal sign-in goes once the sign-in is over — failed with its terminal exited, or with the
    /// terminal gone; it stays while the terminal still runs (the owner asked for the import too early), and a directory
    /// that is not one the core made for a sign-in is never removed.
    #[tokio::test]
    async fn the_directory_of_a_failed_terminal_sign_in_goes_once_its_terminal_is_over() {
        use axum::routing::get;
        use std::sync::{Arc, Mutex};
        // the terminal: exited with 1, still running (no exit code), or gone (404)
        let state = Arc::new(Mutex::new("exited"));
        let st2 = state.clone();
        let fake = axum::Router::new()
            .route("/v1/ptys/{id}", get(move |Path(id): Path<String>| { let st = st2.clone(); async move {
                use axum::response::IntoResponse;
                match *st.lock().unwrap() {
                    "exited" => Json(serde_json::json!({ "id": id, "alive": false, "exit_code": 1 })).into_response(),
                    "running" => Json(serde_json::json!({ "id": id, "alive": true, "exit_code": null })).into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            } }))
            .route("/v1/ptys/{id}/text", get(|| async { Json(serde_json::json!({ "text": "OAuth error: invented\n" })) }));
        let incus: Arc<Mutex<crate::tests::FakeIncus>> = Default::default();
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter_on(d.path(), fake, incus.clone()).await;
        let import = |dir: &str| account_import(State(s.clone()), Json(crate::accounts::AccountImport { provider: "claude".into(), project: "srv".into(), label: None, dir: Some(dir.into()), pty: Some("p1".into()) }));
        let status = |r: Result<Response, ApiError>| match r { Ok(r) => r.status().as_u16(), Err(e) => e.into_response().status().as_u16() };
        // still running: the file is not there yet — kept
        *state.lock().unwrap() = "running";
        assert_eq!(status(import("/home/coder/.cloudos/logins/claude-1764930000").await), 422);
        assert!(removed(&incus).is_empty());
        // exited with an error, and gone: removed
        *state.lock().unwrap() = "exited";
        assert_eq!(status(import("/home/coder/.cloudos/logins/claude-1764930000").await), 422);
        *state.lock().unwrap() = "gone";
        assert_eq!(status(import("/home/coder/.cloudos/logins/claude-1764930001/").await), 422);
        assert_eq!(removed(&incus), vec![vec!["/home/coder/.cloudos/logins/claude-1764930000".to_string()], vec!["/home/coder/.cloudos/logins/claude-1764930001".to_string()]]);
        // never a directory the core did not make for a sign-in of this provider
        for dir in ["/home/coder/work", "/home/coder/.cloudos/logins/claude-17649x", "/home/coder/.cloudos/logins/codex-1764930002", "/home/coder/.cloudos/logins/claude-1764930003/sub", "/home/coder/.cloudos/logins"] {
            assert_eq!(status(import(dir).await), 422, "{dir}");
        }
        assert_eq!(removed(&incus).len(), 2);
    }

    /// A new terminal sign-in of Claude or Codex first sweeps the project's sign-in directories older than an hour — a
    /// fixed listing command, the names checked by the core, one `rm` of exactly those — before the terminal is made:
    /// here the terminal cannot be made (the workspace has no address), and the sweep has run all the same. Antigravity
    /// sweeps nothing; a failed sweep does not stop the sign-in.
    #[tokio::test]
    async fn a_terminal_sign_in_sweeps_old_sign_in_directories_first() {
        use std::sync::{Arc, Mutex};
        let incus: Arc<Mutex<crate::tests::FakeIncus>> = Default::default();
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), incus.clone()).await);
        crate::tests::add_project(&s, "alpha", 1);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let (old, young) = (now - crate::accounts::LOGIN_DIR_KEEP_SECS - 5, now - 60);
        incus.lock().unwrap().listings.insert("ws-admin-alpha".into(), format!("claude-{old}\ncodex-{old}\nclaude-{young}\nantigravity-{old}\nclaude-{old}x\nclaude-\n../claude-{old}\nnotes.txt\n"));
        let login = |provider: &str| account_login(State(s.clone()), Json(LoginBody { provider: provider.into(), project: "alpha".into() }));
        assert!(login("claude").await.is_err(), "no terminal: the workspace has no address");
        let execs = incus.lock().unwrap().execs.clone();
        assert_eq!(execs.len(), 2, "{execs:?}");
        assert_eq!(execs[0], ("ws-admin-alpha".to_string(), vec!["sh".to_string(), "-c".into(), crate::accounts::LOGINS_LIST_CMD.into()]));
        assert_eq!(crate::accounts::LOGINS_LIST_CMD, "cd /home/coder/.cloudos/logins 2>/dev/null || exit 0; ls -1A");
        assert_eq!(execs[1].1, vec!["rm".to_string(), "-rf".into(), "--".into(), format!("/home/coder/.cloudos/logins/claude-{old}"), format!("/home/coder/.cloudos/logins/codex-{old}")]);
        // Antigravity: nothing swept; a listing that fails does not stop the sign-in at the sweep
        incus.lock().unwrap().execs.clear();
        assert!(login("antigravity").await.is_err());
        assert!(incus.lock().unwrap().execs.is_empty());
        incus.lock().unwrap().exec_fails.insert("ws-admin-alpha".into());
        let e = login("codex").await.err().map(|e| e.into_response().status().as_u16());
        assert!(e.is_some() && incus.lock().unwrap().execs.len() == 1, "the sweep failed and the sign-in went on to the terminal");
    }

    /// An outdated or used link, and an address of a sign-in started elsewhere, are the owner's to redo — 400.
    #[test]
    fn an_outdated_sign_in_link_is_a_bad_request() {
        for msg in [said!("the link has expired or was already used — get a new one"), said!("this address is from a sign-in begun elsewhere — get a new link here")] {
            assert_eq!(ApiError(anyhow::anyhow!(msg.clone())).into_response().status(), StatusCode::BAD_REQUEST, "{msg}");
        }
    }

    /// A sign-in file of the wrong shape is a bad request; a second paste while the first is exchanged, and a sign-in
    /// that changes nothing (not fresher, refused), are conflicts the owner resolves — none of them a 500.
    #[test]
    fn a_sign_in_the_core_does_not_take_is_the_owners_to_resolve() {
        let (file, project, why, label) = ("/home/coder/.claude/.credentials.json", "alpha", "there is no object claudeAiOauth", "claude · u@example.com");
        for (msg, code) in [
            (said!("the sign-in file {file} in {project} cannot be used: {why}"), StatusCode::BAD_REQUEST),
            (said!("this sign-in is already being finished — wait"), StatusCode::CONFLICT),
            (said!("this is a sign-in of the same account as “{label}”, and it is no newer than the stored one — nothing was changed"), StatusCode::CONFLICT),
            (said!("this is a sign-in of the same account as “{label}”, but it was not accepted: {why} — nothing was changed"), StatusCode::CONFLICT),
        ] {
            assert_eq!(ApiError(anyhow::anyhow!(msg.clone())).into_response().status(), code, "{msg}");
        }
    }

    /// The account list shows no identity, only `has_identity`, and marks an account that shares its identity with an
    /// older one `duplicate_of` it.
    #[tokio::test]
    async fn the_account_list_hides_identities_and_marks_pairs() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let auth = |acc: &str| crate::accounts::codex_auth_json(&crate::accounts::sign_in_tests::codex_tok(acc, "user-1", "u@example.com", "plus"), 1_790_000_000).unwrap().0;
        let mk = |file: String| s.account_create(crate::accounts::AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("auth.json".to_string(), file)].into() }).unwrap();
        let (x, y, z) = (mk(auth("acc-1")), mk(auth("acc-1")), mk(auth("acc-2")));
        let v = accounts_list(State(s.clone())).await.ok().unwrap().0;
        let list = v["accounts"].as_array().unwrap();
        assert!(list.iter().all(|a| a.get("identity").is_none() && a["has_identity"] == serde_json::json!(true)), "{v}");
        let marks: Vec<(String, Option<serde_json::Value>)> = list.iter().map(|a| (a["id"].as_str().unwrap().to_string(), a.get("duplicate_of").cloned())).collect();
        assert_eq!(marks, vec![(x.id.clone(), None), (y.id, Some(serde_json::json!(x.id))), (z.id, None)]);
    }

    /// The usage export: what a workspace wrote into its ledger never becomes a formula in a spreadsheet.
    #[test]
    fn a_csv_cell_from_a_workspace_is_never_a_formula() {
        for (v, want) in [("=HYPERLINK(\"http://x\",\"y\")", "\"'=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\""), ("+1", "'+1"), ("-2+3", "'-2+3"), ("@SUM(A1)", "'@SUM(A1)"), ("\tx", "'\tx"), ("\rx", "\"'\rx\""),
            ("claude-fable-5-2", "claude-fable-5-2"), ("a,b", "\"a,b\""), ("", "")] {
            assert_eq!(csv_cell(v), want, "{v:?}");
        }
        let row = UsageRow { project: "alpha".into(), session: "s1".into(), seq: 1, ts: 1_790_000_000_000, agent: "=cmd|' /C calc'!A0".into(), model: Some("@SUM(1+1)*cmd|' /C calc'!A0".into()),
            input: 1, output: 2, cache_read: 0, cache_create: 0, cost_usd: 0.5, duration_ms: None, num_turns: None, source: "agentd".into() };
        let csv = usage_csv_text(&[row]);
        let line = csv.lines().nth(1).unwrap();
        assert!(line.contains(",'=cmd|' /C calc'!A0,") && line.contains(",'@SUM(1+1)*cmd|' /C calc'!A0,"), "{line}");
        assert!(!line.split(',').skip(1).any(|c| c.starts_with(['=', '+', '-', '@'])), "{line}");
    }

    /// The spending limits (budgets.rs): an edit of a sent message and "allow and retry" are turns, and a "stop" with its limit
    /// used up refuses them as a prompt — 402 in its words, the adapter not called; "warn" and no limit let them through. A move
    /// to another account of the pool repeats no request under the "stop" (`retry_stopped`).
    #[tokio::test]
    async fn a_stop_of_the_spending_limit_holds_an_edit_and_an_allow_and_retry() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let (c1, c2) = (calls.clone(), calls.clone());
        let fake = axum::Router::new()
            .route("/v1/sessions/{id}/edit", post(move || { let c = c1.clone(); async move { c.fetch_add(1, Ordering::SeqCst); Json(serde_json::json!({ "seq": 3 })) } }))
            .route("/v1/sessions/{id}/allow_retry", post(move || { let c = c2.clone(); async move { c.fetch_add(1, Ordering::SeqCst); Json(serde_json::json!({ "ok": true })) } }));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        let at = || Path(("srv".to_string(), "c7dbb11a-ada7-4835-a694-d8bdb0634f82".to_string()));
        let edit = || session_edit(State(s.clone()), at(), Json(serde_json::json!({ "seq": 2, "content": "otherwise" })));
        let retry = || session_allow_retry(State(s.clone()), at(), Json(serde_json::json!({ "tool_use_id": "t1" })));
        // no limit: both go
        assert_eq!((status_of(edit().await), status_of(retry().await), calls.load(Ordering::SeqCst)), (200, 200, 2));
        assert_eq!(s.retry_stopped("srv").await, None);
        // the day's spending of srv over its "stop": refused, the adapter not called
        s.store.insert_usage(&UsageRow { project: "srv".into(), session: "s1".into(), seq: 1, ts: crate::agents::now_ms() - 60_000, agent: "claude".into(), model: None, input: 1, output: 1, cache_read: 0, cache_create: 0, cost_usd: 2.0, duration_ms: None, num_turns: Some(1), source: "agentd".into() }).unwrap();
        s.put_budgets(&[crate::budgets::Budget { scope: "srv".into(), per_day: 1.0, action: "stop".into() }]).unwrap();
        let words = "the daily limit of $1.00 for srv is used up ($2.00 in 24 h): new turns are stopped until the spending drops; the limit is in “Models”";
        for r in [edit().await, retry().await] {
            let r = r.err().unwrap().into_response();
            assert_eq!(r.status(), StatusCode::PAYMENT_REQUIRED);
            let body = String::from_utf8(axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
            assert!(body.contains(words), "{body}");
            // … and by its word, with which limit
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!((v["code"].as_str(), v["reason"].as_str()), (Some("spending_stop"), Some("workspace")), "{body}");
        }
        // a prompt and "queue": the same
        for r in [session_prompt(State(s.clone()), at(), Json(serde_json::json!({ "content": "go on" }))).await, session_queue(State(s.clone()), at(), Json(serde_json::json!({ "content": "go on" }))).await] {
            let r = r.err().unwrap().into_response();
            let v: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
            assert_eq!((v["code"].as_str(), v["reason"].as_str()), (Some("spending_stop"), Some("workspace")), "{v}");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the adapter is not called");
        assert_eq!(s.retry_stopped("srv").await, Some(crate::failover::Held::Stop(words.into())), "a move repeats no request");
        assert_eq!(s.retry_stopped("other").await, None, "another workspace's limit stops nothing here");
        // "warn": they go, and so does the repeat
        s.put_budgets(&[crate::budgets::Budget { scope: "srv".into(), per_day: 1.0, action: "warn".into() }]).unwrap();
        assert_eq!((status_of(edit().await), status_of(retry().await), calls.load(Ordering::SeqCst)), (200, 200, 4));
        assert_eq!(s.retry_stopped("srv").await, None);
        // the total "stop" holds every workspace
        s.put_budgets(&[crate::budgets::Budget { scope: "total".into(), per_day: 1.5, action: "stop".into() }]).unwrap();
        assert_eq!((status_of(edit().await), calls.load(Ordering::SeqCst)), (402, 4));
        let v: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(edit().await.err().unwrap().into_response().into_body(), 1 << 20).await.unwrap()).unwrap();
        assert_eq!((v["code"].as_str(), v["reason"].as_str()), (Some("spending_stop"), Some("total")), "the platform's: {v}");
        // any other refusal: no word of a spending limit
        let v: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(ApiError(anyhow::anyhow!("agentd: 404 — there is no such chat")).into_response().into_body(), 1 << 20).await.unwrap()).unwrap();
        assert!(v.get("code").is_none() && v.get("reason").is_none(), "{v}");
        assert!(matches!(s.retry_stopped("other").await, Some(crate::failover::Held::Stop(e)) if e.starts_with("the daily limit of $1.50 in total is used up")));
        // limits that cannot be read: no repeat either, said so — not in the store's words
        s.store.break_ledger();
        assert_eq!(s.retry_stopped("srv").await, Some(crate::failover::Held::Unread));
    }

    /// The routes of the queue — "now", "resume", "clear" — go to the adapter as they are, with no spending check (the messages
    /// were admitted when they were queued: a "stop" with its limit used up holds none of them), and its answers come back: its
    /// event, what it did, its refusal as a 409 in its words, a message it does not hold as a 404. The tail of a file goes
    /// through the files route with its query as it is.
    #[tokio::test]
    async fn the_routes_of_the_queue_go_to_the_adapter_as_they_are() {
        use axum::routing::{get, post};
        let seen: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let (s1, s2, s3) = (seen.clone(), seen.clone(), seen.clone());
        let fake = axum::Router::new()
            .route("/v1/sessions/{id}/queue/{qid}/now", post(move |Path((id, qid)): Path<(String, String)>| { let s = s1.clone(); async move {
                s.lock().unwrap().push(format!("now {id} {qid}"));
                match qid.as_str() {
                    "busy" => (StatusCode::CONFLICT, Json(serde_json::json!({ "error": "no turn is going on now: the message stays in the queue — nothing was changed" }))),
                    "gone" => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "not found" }))),
                    _ => (StatusCode::OK, Json(serde_json::json!({ "seq": 9, "kind": "user", "steer": true, "uuid": "u1", "qid": qid }))),
                }
            } }))
            .route("/v1/sessions/{id}/queue/resume", post(move |Path(id): Path<String>| { let s = s2.clone(); async move { s.lock().unwrap().push(format!("resume {id}")); Json(serde_json::json!({ "ok": true, "resumed": true })) } }))
            .route("/v1/sessions/{id}/queue/clear", post(move |Path(id): Path<String>| { let s = s3.clone(); async move { s.lock().unwrap().push(format!("clear {id}")); Json(serde_json::json!({ "ok": true, "removed": 2 })) } }))
            .route("/v1/fs/file", get(|axum::extract::RawQuery(q): axum::extract::RawQuery| async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], q.unwrap_or_default()) }));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        const ID: &str = "c7dbb11a-ada7-4835-a694-d8bdb0634f82";
        // a "stop" with its limit used up: nothing of these is a new turn the limit holds
        s.store.insert_usage(&UsageRow { project: "srv".into(), session: "s1".into(), seq: 1, ts: crate::agents::now_ms() - 60_000, agent: "claude".into(), model: None, input: 1, output: 1, cache_read: 0, cache_create: 0, cost_usd: 2.0, duration_ms: None, num_turns: Some(1), source: "agentd".into() }).unwrap();
        s.put_budgets(&[crate::budgets::Budget { scope: "srv".into(), per_day: 1.0, action: "stop".into() }]).unwrap();
        let now = |qid: &str| session_queue_now(State(s.clone()), Path(("srv".to_string(), ID.to_string(), qid.to_string())));
        assert_eq!(now("q1").await.unwrap_or_else(|e| panic!("{:#}", e.0)).0, serde_json::json!({ "seq": 9, "kind": "user", "steer": true, "uuid": "u1", "qid": "q1" }));
        let refused = now("busy").await.err().unwrap().into_response();
        assert_eq!(refused.status(), StatusCode::CONFLICT);
        let body: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(refused.into_body(), 1 << 20).await.unwrap()).unwrap();
        assert_eq!(body["error"].as_str(), Some("agentd: 409 — no turn is going on now: the message stays in the queue — nothing was changed"));
        assert_eq!(now("gone").await.err().unwrap().into_response().status(), StatusCode::NOT_FOUND);
        let at = || Path(("srv".to_string(), ID.to_string()));
        assert_eq!(session_queue_resume(State(s.clone()), at()).await.unwrap_or_else(|e| panic!("{:#}", e.0)).0, serde_json::json!({ "ok": true, "resumed": true }));
        assert_eq!(session_queue_clear(State(s.clone()), at()).await.unwrap_or_else(|e| panic!("{:#}", e.0)).0, serde_json::json!({ "ok": true, "removed": 2 }));
        assert_eq!(*seen.lock().unwrap(), [format!("now {ID} q1"), format!("now {ID} busy"), format!("now {ID} gone"), format!("resume {ID}"), format!("clear {ID}")]);
        // the tail of a file: the query goes as it is
        let q = "path=%2Ftmp%2Fclaude%2Ftasks%2Fa914f1f8a8f98a232.output&tail=65536".to_string();
        let params: std::collections::HashMap<String, String> = [("path".to_string(), "/tmp/claude/tasks/a914f1f8a8f98a232.output".to_string()), ("tail".to_string(), "65536".to_string())].into();
        let r = fs_read(State(s.clone()), Path("srv".to_string()), axum::extract::RawQuery(Some(q.clone())), Query(params)).await.unwrap_or_else(|e| panic!("{:#}", e.0));
        assert_eq!(hv(&r, header::CONTENT_TYPE), "text/plain; charset=utf-8");
        assert_eq!(String::from_utf8(axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap(), q);
    }

    /// The owner's new sign-in of a bot for a conversation it has open: the route turns it into the environment as for a new
    /// conversation of its engine and hands it to agentd as a reassignment that starts nothing — no stop, no start, no request
    /// repeated; the engine the service names must be the conversation's; agentd's answer goes back, its id checked. An owner's
    /// server places no accounts: the gate there, an account refused before anything is asked. The bodies of the resolution (an
    /// account, the pool, the gate) and of agentd's create.
    #[tokio::test]
    async fn a_new_sign_in_goes_to_agentd_as_a_reassignment_that_starts_nothing() {
        use axum::routing::{get, post};
        use serde_json::json;
        type Seen = std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;
        let seen: Seen = Default::default();
        let (s2, s3, s4) = (seen.clone(), seen.clone(), seen.clone());
        let fake = axum::Router::new()
            .route("/v1/sessions/{id}", get(move |Path(id): Path<String>| { let seen = s2.clone(); async move { seen.lock().unwrap().push(("GET".into(), json!(id))); Json(json!({ "info": { "id": id, "agent": "claude", "account": "", "alive": true }, "pending": [] })) } })
                .delete(move |Path(id): Path<String>| { let seen = s3.clone(); async move { seen.lock().unwrap().push(("DELETE".into(), json!(id))); Json(json!({})) } }))
            .route("/v1/sessions", post(move |Json(b): Json<serde_json::Value>| { let seen = s4.clone(); async move {
                seen.lock().unwrap().push(("POST".into(), b.clone()));
                let id = b["resume"].as_str().unwrap_or("").to_string();
                Json(json!({ "id": if id == "evil" { "../x".to_string() } else { id }, "switched": "turn", "workers": [] })) } }));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        let at = |id: &str| Path(("srv".to_string(), id.to_string()));
        let body = |v: serde_json::Value| Json(serde_json::from_value::<NextAccountBody>(v).unwrap());
        let posts = |seen: &Seen| seen.lock().unwrap().iter().filter(|(m, _)| m == "POST").map(|(_, b)| b.clone()).collect::<Vec<_>>();
        // the gate: one create that starts nothing — no stop before it, as `…/account` makes
        let r = session_account_next(State(s.clone()), at("c1"), body(json!({ "account": "", "agent": "claude" }))).await.ok().unwrap().0;
        assert_eq!((r["id"].as_str(), r["switched"].as_str()), (Some("c1"), Some("turn")));
        assert!(seen.lock().unwrap().iter().all(|(m, _)| m != "DELETE"), "nothing is stopped: {:?}", seen.lock().unwrap());
        // (the gate the owner chose stays `""`, and the engine the sign-in was found for is named)
        assert_eq!(posts(&seen), [json!({ "resume": "c1", "reassign": true, "spawn": false, "retry_last": false, "agent": "claude", "account": "", "env": {}, "unset": [], "note": "sign-in: project gate → project gate" })]);
        // the conversation is on another engine than the bot's: 409, nothing created
        seen.lock().unwrap().clear();
        assert_eq!(status_of(session_account_next(State(s.clone()), at("c1"), body(json!({ "account": "", "agent": "codex" }))).await), 409);
        assert!(posts(&seen).is_empty());
        // an id that is not plain is not asked for; one agentd answers that is not plain is a 502
        assert_eq!(status_of(session_account_next(State(s.clone()), at("c1?x=1"), body(json!({}))).await), 400);
        assert_eq!(status_of(session_account_next(State(s.clone()), at("evil"), body(json!({ "account": "" }))).await), 502);
        // an owner's server: an account named is refused before anything is created
        seen.lock().unwrap().clear();
        assert!(session_account_next(State(s.clone()), at("c1"), body(json!({ "account": "claude-1a2b" }))).await.is_err());
        assert!(posts(&seen).is_empty());
        // the bodies: the resolution of an account, of the pool (no account named), of the gate; agentd's create of what it came to
        assert_eq!(crate::failover::next_resolution("codex", Some("codex-1a2b"), false), json!({ "agent": "codex", "account": "codex-1a2b", "env": {}, "unset": [] }));
        assert_eq!(crate::failover::next_resolution("codex", Some("codex-1a2b"), true), json!({ "agent": "codex", "env": {}, "unset": [] }));
        assert_eq!(crate::failover::next_resolution("claude", None, false), json!({ "agent": "claude", "account": "", "env": {}, "unset": [] }));
        let resolved = json!({ "agent": "claude", "account": "claude-9z9z", "env": { "CLAUDE_CONFIG_DIR": "/home/coder/.cloudos/accounts/claude-9z9z" }, "unset": ["ANTHROPIC_BASE_URL"], "note": "x" });
        assert_eq!(crate::failover::next_create("c1", &json!({ "agent": "codex", "env": {}, "unset": [] }), "n")["account"], json!(null), "none found: never chosen");
        assert_eq!(crate::failover::next_create("c1", &resolved, "sign-in: A → B"), json!({ "resume": "c1", "reassign": true, "spawn": false, "retry_last": false, "agent": "claude", "account": "claude-9z9z", "env": { "CLAUDE_CONFIG_DIR": "/home/coder/.cloudos/accounts/claude-9z9z" }, "unset": ["ANTHROPIC_BASE_URL"], "note": "sign-in: A → B" }));
    }

    /// A move at a limit that has nothing to move: a record whose limit mark is gone — the owner's new sign-in took it off, or the owner has taken the chat to another
    /// engine: any chat, not a bot's alone — is neither stopped nor started; nor is one whose choice of another engine waits, or one on another engine than the
    /// account is for — which is said of it whether its mark is there or, as after any move, gone. agentd's refusal of a move the owner's new sign-in came before
    /// (409, its words) is nothing to move too; the owner's own reassignment of that record and a move of a chat with its mark go as before, and the body says which
    /// it is (`by_limit`) and for which engine (`agent`). The note of it.
    #[tokio::test]
    async fn a_move_at_a_limit_the_owner_came_before_moves_nothing() {
        use axum::routing::{get, post};
        use serde_json::json;
        type Seen = std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;
        let seen: Seen = Default::default();
        let (s2, s3, s4) = (seen.clone(), seen.clone(), seen.clone());
        let bot = json!({ "id": "a1b2c3d4e5f6", "kind": "chat" });
        // (its process runs until it is stopped)
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped2 = stopped.clone();
        let fake = axum::Router::new()
            .route("/v1/sessions/{id}", get(move |Path(id): Path<String>| { let (seen, bot, stopped) = (s2.clone(), bot.clone(), stopped.clone()); async move {
                seen.lock().unwrap().push(("GET".into(), json!(id)));
                let hit = json!({ "at": 1, "source": "result" });
                let info = match id.as_str() { "kept" => json!({ "id": id, "alive": !stopped.load(std::sync::atomic::Ordering::Relaxed), "bot": bot }), "moving" => json!({ "id": id, "alive": false, "bot": bot, "limit_hit": hit }), "bare" => json!({ "id": id, "alive": true }), "codex" => json!({ "id": id, "agent": "codex", "alive": true, "limit_hit": hit }), "went" => json!({ "id": id, "agent": "codex", "alive": true }),
                    "leaving" => json!({ "id": id, "agent": "claude", "alive": true, "limit_hit": hit, "engine_next": { "agent": "codex", "at": 1 } }), _ => json!({ "id": id, "alive": false, "limit_hit": hit }) };
                Json(json!({ "info": info, "pending": [] })) } })
                .delete(move |Path(id): Path<String>| { let (seen, stopped) = (s3.clone(), stopped2.clone()); async move { stopped.store(true, std::sync::atomic::Ordering::Relaxed); seen.lock().unwrap().push(("DELETE".into(), json!(id))); Json(json!({})) } }))
            .route("/v1/sessions", post(move |Json(b): Json<serde_json::Value>| { let seen = s4.clone(); async move {
                seen.lock().unwrap().push(("POST".into(), b.clone()));
                if b["resume"] == "moving" { return (StatusCode::CONFLICT, Json(json!({ "error": "the sign-in was already changed by the owner — nothing to move" }))).into_response() }
                Json(json!({ "id": b["resume"] })).into_response() } }));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        let calls = |seen: &Seen| std::mem::take(&mut *seen.lock().unwrap()).into_iter().map(|(m, _)| m).collect::<Vec<_>>();
        // a bot's record without its mark: nothing stopped, nothing created
        let e = s.reassign_session_account("srv", "kept", None, true, true, Some("n")).await.unwrap_err();
        assert!(format!("{e:#}").contains(crate::failover::NOTHING_TO_MOVE.now()), "{e:#}");
        assert_eq!(calls(&seen), ["GET"]);
        // … an ordinary chat's the same; one the owner is taking to another engine, its mark still there; one on another engine by now
        let claude = s.account_create(crate::accounts::AccountCreate { provider: "claude".into(), kind: "api_key".into(), label: "spare".into(), env: [("INVENTED_KEY".to_string(), "k".to_string())].into(), files: Default::default() }).unwrap();
        for (id, why) in [("bare", "the chat no longer has the mark of the limit — nothing to move"), ("leaving", "the chat is moving to another engine — nothing to move"), ("codex", "the chat is already on another engine — nothing to move"), ("went", "the chat is already on another engine — nothing to move")] {
            let e = s.reassign_session_account("srv", id, Some(&claude.id), true, true, Some("n")).await.unwrap_err();
            assert_eq!(format!("{e:#}"), why, "{id}");
            assert_eq!(calls(&seen), ["GET"], "{id}: nothing stopped, nothing created");
        }
        // … by the owner's hand: an account the chat's engine does not read is refused before anything is stopped
        let e = s.reassign_session_account("srv", "codex", Some(&claude.id), false, false, None).await.unwrap_err();
        assert_eq!((format!("{e:#}"), ApiError(e).into_response().status()), ("account “spare” does not fit a chat on the engine “codex” — nothing was changed".to_string(), StatusCode::CONFLICT));
        assert_eq!(calls(&seen), ["GET"]);
        // agentd refuses: the owner's new sign-in came between the core's look and its start
        let e = s.reassign_session_account("srv", "moving", None, true, true, Some("n")).await.unwrap_err();
        assert!(format!("{e:#}").contains("the sign-in was already changed by the owner — nothing to move"), "{e:#}");
        // by the owner's hand: the same record is moved, the body says it is no move at a limit; an ordinary conversation is moved
        s.reassign_session_account("srv", "kept", None, false, false, None).await.unwrap();
        let posts = |seen: &Seen| seen.lock().unwrap().iter().filter(|(m, _)| m == "POST").map(|(_, b)| (b["resume"].clone(), b["by_limit"].clone())).collect::<Vec<_>>();
        assert_eq!(posts(&seen), [(json!("moving"), json!(true)), (json!("kept"), json!(false))]);
        assert!(seen.lock().unwrap().iter().any(|(m, id)| m == "DELETE" && id == "kept"), "the owner's move stops it first");
        s.reassign_session_account("srv", "plain", None, true, true, None).await.unwrap();
        assert_eq!(posts(&seen).last().cloned(), Some((json!("plain"), json!(true))));
        // … the engine it was judged for is named, and the gate stays the gate: none would be "never chosen"
        assert_eq!(seen.lock().unwrap().iter().filter(|(m, _)| m == "POST").last().map(|(_, b)| (b["agent"].clone(), b["account"].clone())), Some((json!("claude"), json!(""))));
        // the note goes with its fields beside its words; none — none said
        let data = crate::failover::move_data(Some("main"), Some("spare"), Some("five_hour"), None);
        s.reassign_session_account_with("srv", "plain", None, true, true, Some("the account: main → spare"), Some(&data)).await.unwrap();
        let last = || seen.lock().unwrap().iter().filter(|(m, _)| m == "POST").last().map(|(_, b)| (b["note"].clone(), b.get("note_data").cloned())).unwrap();
        assert_eq!(last(), (json!("the account: main → spare"), Some(data)));
        s.reassign_session_account("srv", "plain", None, true, true, Some("n")).await.unwrap();
        assert_eq!(last(), (json!("n"), None));
        // the note: the owner's new sign-in, or the mark gone
        assert_eq!(crate::failover::nothing_moved("main", ", resets in 2 h (15:00 UTC)", "agentd: 409 — the sign-in was already changed by the owner — nothing to move"), "account main: the limit is used up, resets in 2 h (15:00 UTC), but the sign-in was already changed by the owner — the chat is not moved");
        assert_eq!(crate::failover::nothing_moved("project gate", "", "the chat no longer has the mark of the limit — nothing to move"), "account project gate: the limit is used up, but the chat no longer has the mark of the limit — the chat is not moved");
        // … or the owner's choice of another engine
        assert_eq!(crate::failover::nothing_moved("main", "", "the chat is moving to another engine — nothing to move"), "account main: the limit is used up, but the chat is moving to another engine — the account is not changed");
        for why in ["the chat is moving to another engine — nothing to move", "agentd: 409 — the chat is already on another engine — nothing to move"] { assert_eq!(crate::failover::not_moved_data(Some("main"), why)["why"], "engine", "{why}"); }
    }

    /// The adapter's refusal of a request that came for the engine a chat has left — a sign-in found for it, by the owner's hand or a bot's;
    /// a model of it — is a conflict in its words, not a failure of the core: the service of the bots asks a 5xx again for ever.
    #[tokio::test]
    async fn a_request_for_the_engine_a_chat_has_left_is_a_conflict() {
        use axum::routing::{get, post};
        use serde_json::json;
        let no = |words: &'static str| move || async move { (StatusCode::CONFLICT, Json(json!({ "error": words }))) };
        let fake = axum::Router::new()
            .route("/v1/sessions/{id}", get(|| async { Json(json!({ "info": { "id": "c1", "agent": "claude", "alive": false }, "pending": [] })) }))
            .route("/v1/sessions", post(no("the chat is already on another engine — nothing to move")))
            .route("/v1/sessions/{id}/model", post(no("the chat is already on Codex")));
        let d = tempfile::tempdir().unwrap();
        let s = core_with_adapter(d.path(), fake).await;
        let at = || Path(("srv".to_string(), "c1".to_string()));
        let said = |r: R<serde_json::Value>| async move { let r = r.err().unwrap().into_response(); let code = r.status().as_u16(); (code, serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap()).unwrap()["error"].as_str().unwrap().to_string()) };
        let elsewhere = (409, "agentd: 409 — the chat is already on another engine — nothing to move".to_string());
        assert_eq!(said(session_account(State(s.clone()), at(), Json(AccountBody { account: None })).await).await, elsewhere, "by the owner's hand");
        assert_eq!(said(session_account_next(State(s.clone()), at(), Json(NextAccountBody { account: None, pool: false, agent: Some("claude".into()) })).await).await, elsewhere, "a bot's new sign-in");
        assert_eq!(said(session_model(State(s.clone()), at(), Json(json!({ "model": "claude-opus-5-5", "agent": "claude" }))).await).await, (409, "agentd: 409 — the chat is already on Codex".to_string()));
    }
}

/// The install key on the loopback port: real listeners on 127.0.0.1, the router as `serve` puts it on each kind of
/// listener, an invented key in the key file.
#[cfg(test)]
mod loopback_tests {
    use super::*;
    use crate::config::LoopbackKey;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const KEY: &str = "5eed0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2";

    /// A core over a fresh directory: the fake Incus, the invented key in its key file, the given mode.
    async fn core(dir: &std::path::Path, mode: LoopbackKey) -> Service {
        let incus = crate::tests::fake_incus(dir, Default::default()).await;
        let mut s = crate::tests::test_service(dir, incus);
        s.loopback = Arc::new(LoopbackKeyState::new(mode));
        std::fs::write(s.cfg.internal_token_path(), KEY).unwrap();
        s
    }
    async fn listen(app: Router) -> std::net::SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        addr
    }
    /// What `serve` puts on a TCP listener bound to `local`, reachable on a fresh loopback port.
    async fn tcp_at(s: &Service, local: &str) -> std::net::SocketAddr {
        listen(tcp_router(s.clone(), router(s.clone()), Some(local.parse().unwrap()))).await
    }
    async fn call_with(c: &reqwest::Client, base: &str, method: &str, path: &str, key: Option<&str>, headers: &[(&str, &str)], body: Option<Value>) -> (u16, String) {
        let mut r = c.request(reqwest::Method::from_bytes(method.as_bytes()).unwrap(), format!("{base}{path}")).timeout(Duration::from_secs(20));
        if let Some(k) = key { r = r.header(INTERNAL_KEY_HEADER, k); }
        for (k, v) in headers { r = r.header(*k, *v); }
        if let Some(b) = body { r = r.json(&b); }
        let resp = r.send().await.unwrap();
        (resp.status().as_u16(), resp.text().await.unwrap())
    }
    async fn call(a: std::net::SocketAddr, method: &str, path: &str, key: Option<&str>) -> (u16, String) {
        call_with(&reqwest::Client::new(), &format!("http://{a}"), method, path, key, &[], None).await
    }
    async fn status_key(a: std::net::SocketAddr) -> Value {
        let (st, body) = call(a, "GET", "/api/status", None).await;
        assert_eq!(st, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()["loopback_key"].clone()
    }

    /// What the watchdog of an update asks (`updates::PROBES`) is answered without the key in the strictest mode: an address
    /// that is not would take back every good update.
    #[tokio::test]
    async fn the_watchdog_of_an_update_is_answered_without_the_key() {
        let d = tempfile::tempdir().unwrap();
        let a = tcp_at(&core(d.path(), LoopbackKey::Enforce).await, "127.0.0.1:7100").await;
        for path in crate::updates::PROBES { assert_eq!(call(a, "GET", path, None).await.0, 200, "{path}"); }
    }

    /// Review M-1 (its proof, turned round): on a loopback listener the owner's decisions — accepting host access, widening
    /// an app's Docker view — take the install key in every mode, `report` and `off` included; an app in the host network
    /// reaches that port and must not decide for itself. The edge's socket (the Desktop) is not asked; a keyed caller is
    /// served; the other routes keep the behaviour of their mode.
    #[tokio::test]
    async fn the_owners_decisions_on_loopback_take_the_key_in_every_mode() {
        for mode in [LoopbackKey::Enforce, LoopbackKey::Report, LoopbackKey::Off] {
            let d = tempfile::tempdir().unwrap();
            let s = core(d.path(), mode).await;
            let dir = s.cfg.store_dir().join("priv");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.yaml"), "name: priv\ncompose: ./compose.yaml\nendpoint: { service: app, port: 80 }\n").unwrap();
            std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: x\n    privileged: true\n    environment: [DOCKER_HOST=unix:///run/cloudos-docker/docker.sock]\n").unwrap();
            let c = reqwest::Client::new();
            let accept = json!({ "accepted": ["privileged"] });
            let scope = json!({ "scope": "all" });
            for local in ["127.0.0.1:7100", "0.0.0.0:7100"] {
                let base = format!("http://{}", tcp_at(&s, local).await);
                let (st, body) = call_with(&c, &base, "PUT", "/api/apps/priv/host-access", None, &[], Some(accept.clone())).await;
                assert_eq!(st, 401, "{mode:?} {local}: {body}");
                // other spellings of the path: whatever the router makes of them, nothing is decided (checked below)
                for path in ["//api/apps/priv/host-access", "/api//apps/priv/host-access", "/api/apps/priv/host-access/", "/api/apps/priv/host%2Daccess"] {
                    call_with(&c, &base, "PUT", path, None, &[], Some(accept.clone())).await;
                }
                assert_eq!(call_with(&c, &base, "PUT", "/api/apps/priv/docker-access", None, &[], Some(scope.clone())).await.0, 401, "{mode:?} {local}");
                // what code the core runs as root is the owner's decision too
                for (m, p, b) in [("POST", "/api/updates/upload?name=p.tar.gz", None), ("POST", "/api/updates/apply", Some(json!({ "file": "p.tar.gz" }))), ("POST", "/api/updates/rollback", None), ("PUT", "/api/updates/channel", Some(json!({ "url": "https://updates.example/x" }))), ("POST", "/api/updates/components/komodo", None)] {
                    assert_eq!(call_with(&c, &base, m, p, None, &[], b).await.0, 401, "{mode:?} {local} {m} {p}");
                }
                assert!(s.host_access_record("priv").unwrap().accepted.is_empty(), "{mode:?} {local}: nothing accepted");
                assert_eq!(s.docker_scope("priv").unwrap(), crate::dockerview_svc::Scope::Apps, "{mode:?} {local}: the scope unchanged");
                // other routes: served without the key unless the mode is enforce
                assert_eq!(call(base.trim_start_matches("http://").parse().unwrap(), "GET", "/api/events", None).await.0, if mode == LoopbackKey::Enforce { 401 } else { 200 }, "{mode:?} {local}");
            }
            // with the key: the decision is taken
            let base = format!("http://{}", tcp_at(&s, "127.0.0.1:7100").await);
            assert_eq!(call_with(&c, &base, "PUT", "/api/apps/priv/host-access", Some(KEY), &[], Some(accept.clone())).await.0, 200, "{mode:?}");
            assert_eq!(s.host_access_record("priv").unwrap().accepted, vec!["privileged".to_string()]);
            assert_eq!(call_with(&c, &base, "PUT", "/api/apps/priv/docker-access", Some(KEY), &[], Some(scope.clone())).await.0, 200, "{mode:?}");
            // the edge's socket (no loopback check): the Desktop decides as before
            let edge = format!("http://{}", listen(router(s.clone())).await);
            assert_eq!(call_with(&c, &edge, "PUT", "/api/apps/priv/host-access", None, &[], Some(json!({ "accepted": [] }))).await.0, 200, "{mode:?}");
            assert!(s.host_access_record("priv").unwrap().accepted.is_empty());
        }
    }

    /// A TCP listener at any other address — an operator's own `CLOUDD_LISTEN`, the docker bridge kept for an edge created
    /// before the unix socket — serves its routes as before, but the owner's decisions take the key there too, in every
    /// mode: only the edge's unix socket and in-process calls are the owner's way in without it.
    #[tokio::test]
    async fn the_owners_decisions_take_the_key_on_every_tcp_listener() {
        for mode in [LoopbackKey::Enforce, LoopbackKey::Report, LoopbackKey::Off] {
            let d = tempfile::tempdir().unwrap();
            let s = core(d.path(), mode).await;
            let dir = s.cfg.store_dir().join("priv");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.yaml"), "name: priv\ncompose: ./compose.yaml\nendpoint: { service: app, port: 80 }\n").unwrap();
            std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: x\n    privileged: true\n").unwrap();
            let c = reqwest::Client::new();
            let accept = json!({ "accepted": ["privileged"] });
            for (what, addr) in [("an operator's address", tcp_at(&s, "172.17.0.1:7100").await), ("the docker bridge", listen(bridge_router(&s, router(s.clone()))).await)] {
                let base = format!("http://{addr}");
                assert_eq!(call_with(&c, &base, "PUT", "/api/apps/priv/host-access", None, &[], Some(accept.clone())).await.0, 401, "{mode:?} {what}");
                assert_eq!(call_with(&c, &base, "PUT", "/api/apps/priv/docker-access", None, &[], Some(json!({ "scope": "all" }))).await.0, 401, "{mode:?} {what}");
                assert_eq!(call_with(&c, &base, "POST", "/api/updates/apply", None, &[], Some(json!({ "file": "p.tar.gz" }))).await.0, 401, "{mode:?} {what}");
                assert!(s.host_access_record("priv").unwrap().accepted.is_empty(), "{mode:?} {what}");
                // the listener's own routes as before
                assert_eq!(call(addr, "GET", "/api/events", None).await.0, 200, "{mode:?} {what}");
                // with the key: decided
                assert_eq!(call_with(&c, &base, "PUT", "/api/apps/priv/host-access", Some(KEY), &[], Some(accept.clone())).await.0, 200, "{mode:?} {what}");
                assert_eq!(s.host_access_record("priv").unwrap().accepted, vec!["privileged".to_string()]);
                s.app_set_host_access("priv", vec![]).await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn under_enforce_the_loopback_port_answers_only_a_caller_with_the_key() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), LoopbackKey::Enforce).await;
        let a = tcp_at(&s, "127.0.0.1:7100").await;
        let (st, body) = call(a, "GET", "/api/events", None).await;
        assert_eq!(st, 401, "{body}");
        let err = serde_json::from_str::<Value>(&body).unwrap()["error"].as_str().unwrap().to_string();
        assert!(err.contains(INTERNAL_KEY_HEADER) && err.contains(&s.cfg.internal_token_path().display().to_string()) && !err.contains(KEY), "{err}");
        // a wrong key: another of the same length, one character short, empty
        for k in ["f".repeat(64), KEY[..63].to_string(), String::new()] { assert_eq!(call(a, "GET", "/api/events", Some(&k)).await.0, 401, "{k:?}"); }
        for (m, p) in [("DELETE", "/api/projects/alpha"), ("POST", "/api/projects/alpha/workspace/start"), ("POST", "/api/status"), ("GET", "/api/status/"), ("GET", "/api/no-such-route"), ("GET", "/api")] {
            assert_eq!(call(a, m, p, None).await.0, 401, "{m} {p}");
        }
        assert_eq!(call(a, "GET", "/api/events", Some(KEY)).await.0, 200);
        // not asked: the status probe and the Desktop statics
        assert_eq!(call(a, "HEAD", "/api/status", None).await.0, 200);
        for p in ["/", "/index.html", "/assets/app.js", "/apistatus"] { assert_ne!(call(a, "GET", p, None).await.0, 401, "{p}"); }
        assert_eq!(status_key(a).await, json!({ "mode": "enforce", "keyless": 10 }));
        // the internal routes: without the key refused here first; with it their own guard stays as it was — the key AND
        // not a browser
        let secret = "/api/internal/secrets/notify:ch1/url";
        let c = reqwest::Client::new();
        let base = format!("http://{a}");
        assert_eq!(call(a, "GET", secret, None).await.0, 401);
        assert_eq!(call_with(&c, &base, "PUT", secret, Some(KEY), &[], Some(json!({ "value": "https://hooks.example/x" }))).await.0, 204);
        let (st, body) = call(a, "GET", secret, Some(KEY)).await;
        assert!(st == 200 && body.contains("hooks.example"), "{st} {body}");
        assert_eq!(call_with(&c, &base, "GET", secret, Some(KEY), &[("origin", "https://evil.example")], None).await.0, 404);
        assert_eq!(status_key(a).await["keyless"], 11);
    }

    #[tokio::test]
    async fn under_report_a_keyless_request_is_served_and_counted() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), LoopbackKey::Report).await;
        let a = tcp_at(&s, "127.0.0.1:7100").await;
        assert_eq!(call(a, "GET", "/api/events", None).await.0, 200);
        assert_eq!(call(a, "GET", "/api/events", Some(&"0".repeat(64))).await.0, 200);
        assert_eq!(call(a, "GET", "/api/events", Some(KEY)).await.0, 200);
        assert_ne!(call(a, "GET", "/", None).await.0, 401);
        assert_eq!(status_key(a).await, json!({ "mode": "report", "keyless": 2 }));
        // an internal route without the key passes here and meets its own guard
        assert_eq!(call(a, "GET", "/api/internal/secrets/notify:ch1/url", None).await.0, 404);
        assert_eq!(s.loopback.keyless(), 3);
    }

    #[tokio::test]
    async fn under_off_nothing_is_asked() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), LoopbackKey::Off).await;
        let a = tcp_at(&s, "127.0.0.1:7100").await;
        assert_eq!(call(a, "GET", "/api/events", None).await.0, 200);
        assert_eq!(call(a, "GET", "/api/events", Some("wrong")).await.0, 200);
        assert_eq!(status_key(a).await, json!({ "mode": "off", "keyless": 0 }));
    }

    /// The same core in `enforce`, served where `serve` puts no guard: the edge's unix socket and a TCP listener on an
    /// address that is not loopback (the docker bridge of an old edge, an operator's own address). No key is asked there,
    /// and the internal routes are not there at all.
    #[tokio::test]
    async fn the_unix_socket_and_other_addresses_ask_no_key() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), LoopbackKey::Enforce).await;
        let sock = d.path().join("cloudd.sock");
        let l = tokio::net::UnixListener::bind(&sock).unwrap();
        let app = router(s.clone());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        let c = reqwest::Client::builder().unix_socket(sock.clone()).build().unwrap();
        assert_eq!(call_with(&c, "http://edge", "GET", "/api/events", None, &[], None).await.0, 200);
        let bridge = tcp_at(&s, "172.17.0.1:7100").await;
        assert_eq!(call(bridge, "GET", "/api/events", None).await.0, 200);
        let (_, body) = call(bridge, "GET", "/api/internal/secrets/notify:ch1/url", Some(KEY)).await;
        assert!(!body.contains("\"value\""), "{body}");
        assert_eq!(s.loopback.keyless(), 0);
        // and an IPv6 loopback listener is asked like 127.0.0.1
        assert_eq!(call(tcp_at(&s, "[::1]:7100").await, "GET", "/api/events", None).await.0, 401);
    }

    /// A listener on an unspecified address answers on loopback too: it asks the key like a loopback one, and has no
    /// internal routes (other hosts reach it as well). An IPv4 loopback written as IPv6 is loopback.
    #[tokio::test]
    async fn a_listener_on_an_unspecified_address_asks_the_key_too() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), LoopbackKey::Enforce).await;
        for local in ["0.0.0.0:7100", "[::]:7100"] {
            let a = tcp_at(&s, local).await;
            assert_eq!(call(a, "GET", "/api/events", None).await.0, 401, "{local}");
            assert_eq!(call(a, "DELETE", "/api/projects/alpha", None).await.0, 401, "{local}");
            assert_eq!(call(a, "GET", "/api/events", Some(KEY)).await.0, 200, "{local}");
            let c = reqwest::Client::new();
            let base = format!("http://{a}");
            assert_ne!(call_with(&c, &base, "PUT", "/api/internal/secrets/notify:ch1/url", Some(KEY), &[], Some(json!({ "value": "https://hooks.example/x" }))).await.0, 204, "{local}: no internal routes");
        }
        assert_eq!(call(tcp_at(&s, "[::ffff:127.0.0.1]:7100").await, "GET", "/api/events", None).await.0, 401);
        assert!(s.store.get_secret("notify:ch1", "url").unwrap().is_none());
    }

    /// The open status probe marks the owner present only with the key on a guarded listener; through the edge's socket
    /// and with the guard off, as before.
    #[tokio::test]
    async fn the_presence_mark_on_the_loopback_port_needs_the_key() {
        let presence = [("x-desktop-presence", "visible")];
        let c = reqwest::Client::new();
        for mode in [LoopbackKey::Enforce, LoopbackKey::Report, LoopbackKey::Off] {
            let d = tempfile::tempdir().unwrap();
            let s = core(d.path(), mode).await;
            for local in ["127.0.0.1:7100", "0.0.0.0:7100"] {
                let base = format!("http://{}", tcp_at(&s, local).await);
                s.agents.reset_presence_for_test();
                assert_eq!(call_with(&c, &base, "GET", "/api/status", None, &presence, None).await.0, 200);
                assert_eq!(s.agents.presence_seen_ms() > 0, mode == LoopbackKey::Off, "{mode:?} {local}: keyless");
                assert_eq!(call_with(&c, &base, "GET", "/api/status", Some(&"0".repeat(64)), &presence, None).await.0, 200);
                assert_eq!(s.agents.presence_seen_ms() > 0, mode == LoopbackKey::Off, "{mode:?} {local}: a wrong key");
                assert_eq!(call_with(&c, &base, "GET", "/api/status", Some(KEY), &presence, None).await.0, 200);
                assert!(s.agents.presence_seen_ms() > 0, "{mode:?} {local}: with the key");
            }
            let sock = d.path().join("cloudd.sock");
            let l = tokio::net::UnixListener::bind(&sock).unwrap();
            let app = router(s.clone());
            tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
            s.agents.reset_presence_for_test();
            let edge = reqwest::Client::builder().unix_socket(sock).build().unwrap();
            assert_eq!(call_with(&edge, "http://edge", "GET", "/api/status", None, &presence, None).await.0, 200);
            assert!(s.agents.presence_seen_ms() > 0, "{mode:?}: the edge's socket");
        }
    }

    /// A keyless request goes to the log at most once a minute for each kind — the method and the first three path
    /// segments; a caller that makes up a new path every time fills the memory of kinds and is then only counted.
    #[test]
    fn a_keyless_request_is_logged_once_a_minute_for_each_kind() {
        let st = LoopbackKeyState::new(LoopbackKey::Report);
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        assert!(st.note("GET", "/api/projects/alpha/sessions/1", "curl/8", false, t0).is_some());
        assert!(st.note("GET", "/api/projects/alpha/sessions/2/events", "python", false, s(30)).is_none());
        assert!(st.note("POST", "/api/projects/alpha/sessions/2", "curl/8", false, s(30)).is_some());
        assert!(st.note("GET", "/api/projects/beta", "curl/8", false, s(30)).is_some());
        assert!(st.note("GET", "/api/projects/alpha", "curl/8", false, s(61)).is_some());
        assert_eq!(st.keyless(), 5);
        let st = LoopbackKeyState::new(LoopbackKey::Enforce);
        assert_eq!((0..1000).filter(|i| st.note("GET", &format!("/api/x/{i}"), "", true, t0).is_some()).count(), KEYLESS_KINDS_MAX);
        assert_eq!((st.keyless(), st.warned.lock().unwrap().len()), (1000, KEYLESS_KINDS_MAX));
        assert!(st.note("GET", "/api/x/next", "", true, s(61)).is_some(), "a minute later the old kinds make room");
        assert_eq!(st.warned.lock().unwrap().len(), 1);
    }

    /// The log line names the method, the first three segments and a user agent cut to 60 characters, and nothing of the
    /// rest of the path.
    #[test]
    fn the_log_line_of_a_keyless_request_is_short() {
        let st = LoopbackKeyState::new(LoopbackKey::Report);
        let line = st.note("DELETE", "/api/projects/alpha/sessions/s-secret-id", &format!("{}TAIL", "a".repeat(60)), false, Instant::now()).unwrap();
        assert!(line.contains("DELETE \"/api/projects/alpha\"") && line.contains(&format!("\"{}\"", "a".repeat(60))) && line.contains("report"), "{line}");
        assert!(!line.contains("TAIL") && !line.contains("s-secret-id") && !line.contains("sessions"), "{line}");
        let refused = LoopbackKeyState::new(LoopbackKey::Enforce).note("GET", "/api/events", "", true, Instant::now()).unwrap();
        assert!(refused.contains("refused: GET \"/api/events\"") && refused.contains("in all: 1"), "{refused}");
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    const WS_ID: &str = "0b0b0b0b-0000-4000-8000-00000000000a";
    const NEW: &str = "0b0b0b0b-0000-4000-8000-0000000000f2";

    /// A Coder with one workspace whose template has moved on (`outdated`, the active version `NEW`), its latest build as
    /// `latest` says (transition, status; a stopped one unless told): it writes down the body of every build asked of it.
    async fn coder(builds: Arc<Mutex<Vec<Value>>>) -> String { coder_as(builds, Arc::new(Mutex::new(("start", "stopped")))).await }
    async fn coder_as(builds: Arc<Mutex<Vec<Value>>>, latest: Arc<Mutex<(&'static str, &'static str)>>) -> String {
        let build = |transition: &str, status: &str| json!({ "id": "0b0b0b0b-0000-4000-8000-0000000000b1", "transition": transition, "status": status, "job": { "status": "pending" }, "resources": [] });
        let app = axum::Router::new()
            .route("/api/v2/workspaces/{id}", get(move || { let (t, st) = *latest.lock().unwrap(); async move { Json(json!({ "id": WS_ID, "name": "alpha", "owner_name": "admin", "outdated": true, "template_active_version_id": NEW, "latest_build": build(t, st) })) } }))
            .route("/api/v2/workspaces/{id}/builds", post(move |Json(b): Json<Value>| { let builds = builds.clone(); async move { builds.lock().unwrap().push(b); Json(build("start", "pending")) } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        format!("http://{addr}")
    }

    /// The host's wake of a stopped workspace (the "Agents" service's botwake.rs): `?template=keep` leaves a template that is
    /// behind as it is — the build is a plain start, and the journal says the template was not updated. The owner's start —
    /// no query, a body or none, another word — updates it as it did: the build on the active version of the template with
    /// the parameters of the spec.
    #[tokio::test]
    async fn a_start_with_template_keep_leaves_a_template_behind_as_it_is() {
        let d = tempfile::tempdir().unwrap();
        let mut s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let builds: Arc<Mutex<Vec<Value>>> = Default::default();
        s.coder = crate::coder::Coder::new(&coder(builds.clone()).await, "t0k");
        s.store.upsert_project(&ProjectState { name: "alpha".into(), subnet_index: 1, coder_workspace_id: Some(WS_ID.parse().unwrap()), spec: serde_yaml_ng::from_str("project: alpha").unwrap(), created_at: crate::store::now() }).unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let api = router(s.clone());
        tokio::spawn(async move { axum::serve(l, api).await.unwrap(); });
        let c = reqwest::Client::new();
        for (query, body, updated) in [("?template=keep", Some(json!({})), false), ("?template=keep", None, false), ("", None, true), ("", Some(json!({})), true), ("?template=other", None, true)] {
            builds.lock().unwrap().clear();
            let mut r = c.post(format!("http://{addr}/api/projects/alpha/workspace/start{query}"));
            if let Some(b) = &body { r = r.json(b); }
            let resp = r.send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 200, "{query} {body:?}: {}", resp.text().await.unwrap_or_default());
            let b = builds.lock().unwrap().clone();
            assert_eq!(b.len(), 1, "{query} {body:?}: {b:?}");
            if updated {
                assert_eq!((b[0]["transition"].as_str(), b[0]["template_version_id"].as_str()), (Some("start"), Some(NEW)), "{query} {body:?}");
                assert!(b[0]["rich_parameter_values"].as_array().is_some_and(|p| p.iter().any(|p| p["name"] == "memory_gb")), "{b:?}");
            } else {
                assert_eq!(b[0], json!({ "transition": "start" }), "{query} {body:?}");
            }
            let said = s.store.recent_events(4).unwrap().into_iter().find(|e| e.subject != "ws-net").unwrap().message; // not the workspace network's line: a start makes a pass of it (wsnet.rs), which cannot run `nft` in a test and says so
            assert_eq!(said.contains("not updated"), !updated, "{said}");
            assert_eq!(said.contains("updating to the current version of the template"), updated, "{said}");
        }
    }

    /// A start of a workspace that is coming up — a build of a start under way (`pending`, `starting`) — or that runs orders no
    /// build of Coder (which refuses a second one while one is active: 409): the view as it is, whoever sends it — the owner's
    /// start, the host's wake (`?template=keep`); the journal says nothing was ordered (the host's wake and the owner's start
    /// meet). A stop pending — the start goes to Coder, as it did; a stopped workspace is started.
    #[tokio::test]
    async fn a_start_of_a_workspace_coming_up_or_running_orders_no_build() {
        let d = tempfile::tempdir().unwrap();
        let mut s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let builds: Arc<Mutex<Vec<Value>>> = Default::default();
        let latest = Arc::new(Mutex::new(("start", "starting")));
        s.coder = crate::coder::Coder::new(&coder_as(builds.clone(), latest.clone()).await, "t0k");
        s.store.upsert_project(&ProjectState { name: "alpha".into(), subnet_index: 1, coder_workspace_id: Some(WS_ID.parse().unwrap()), spec: serde_yaml_ng::from_str("project: alpha").unwrap(), created_at: crate::store::now() }).unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let api = router(s.clone());
        tokio::spawn(async move { axum::serve(l, api).await.unwrap(); });
        let c = reqwest::Client::new();
        for (transition, status, ordered) in [("start", "pending", false), ("start", "starting", false), ("start", "running", false), ("stop", "pending", true), ("start", "stopped", true), ("start", "failed", true)] {
            *latest.lock().unwrap() = (transition, status);
            for query in ["", "?template=keep"] {
                builds.lock().unwrap().clear();
                let resp = c.post(format!("http://{addr}/api/projects/alpha/workspace/start{query}")).json(&json!({})).send().await.unwrap();
                assert_eq!(resp.status().as_u16(), 200, "{transition} {status} {query}");
                let v: Value = resp.json().await.unwrap();
                assert_eq!(v["name"].as_str(), Some("alpha"), "the project's view: {v}");
                assert_eq!(builds.lock().unwrap().len(), ordered as usize, "{transition} {status} {query}");
                let said = s.store.recent_events(4).unwrap().into_iter().find(|e| e.subject != "ws-net").unwrap().message; // not the workspace network's line: a start makes a pass of it (wsnet.rs), which cannot run `nft` in a test and says so
                assert_eq!(said.contains("no new build was ordered"), !ordered, "{transition} {status} {query}: {said}");
            }
        }
    }
}
