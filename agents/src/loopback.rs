//! The service's own loopback port asks for the install key. Whatever can be steered to `127.0.0.1` — a page in a browser on
//! the server itself, a name rebound to the loopback address, another process of the host — used to get the whole API of the
//! service there, the proxy to the core included; the edge never needs that port, it comes through the unix socket. A
//! request to `/agents/api/*` on a TCP listener bound to a loopback address (or to every address at once, which answers on
//! loopback too) now shows `x-cloudos-internal` with the key the core made (`channels::internal_key`, the same file the
//! service shows the core). The unix socket and a listener on another address (the docker bridge of an edge made without the
//! socket) are not asked.
//!
//! `AGENTS_LOOPBACK_KEY`: `enforce` — a request without the right key is refused with 401; `report` (the default for
//! now, and what any other value falls back to) — it passes, is counted, and is written to the log at most once a
//! minute per kind; `off` — nothing is checked. Asked besides `/agents/api/*`: every request outside it with a method
//! other than GET and HEAD (`POST /agents/share`…). Never asked: the health route the probes use and the GETs outside
//! `/agents/api/` (the app's page and files).
//!
//! On a loopback listener a request whose `Host` is not a loopback name (`127.0.0.1`, `localhost`, `[::1]`, a port or
//! not) is keyless whatever it shows: that is what a page of a name rebound to the loopback address sends. It is
//! counted apart (`foreign_host`).
//!
//! Every request is marked with how it came (`Came`): the proxy to the core lends the service's own key only to a
//! request that came through the socket or showed the key here (proxy.rs) — a keyless one that `report` lets through
//! reaches the core as keyless as it came. Behind this check, on every listener, stands the panel login (panelgate.rs): only
//! `Came::Keyed` passes it without asking the core.
use crate::App;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What is asked for the key
const API: &str = "/agents/api/";
/// The route the probes use: never asked
pub const HEALTH: &str = "/agents/api/health";
/// One log line per kind of request (method and the first three segments of the path) at most this often…
const TELL_EVERY: Duration = Duration::from_secs(60);
/// …for at most this many kinds at a time: a caller that makes up a new path for every request is counted, not logged
const KINDS_MAX: usize = 256;
/// A request showing a key other than the one the service holds makes the key file be read again (the core may have
/// been installed again), at most this often: a caller showing wrong keys must not have the file read for every request
const REREAD_EVERY: Duration = Duration::from_secs(5);

/// How a request came, put on every request by its listener (`router_for`, `from_socket`). The proxy to the core shows
/// the service's key for `Socket` and `Keyed` only (proxy.rs); a request without the mark is taken for `Keyless`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Came {
    /// through the unix socket of the edge, or a TCP listener at another address than the loopback
    Socket,
    /// to a loopback listener, under a loopback name, showing the install key
    Keyed,
    /// to a loopback listener without the key, or under a name that is not the loopback's
    Keyless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Enforce, Report, Off }
impl Mode {
    /// `enforce`, `off`; anything else — `report`: the default for now, and what a mistyped value falls back to.
    pub fn parse(v: Option<&str>) -> Mode {
        match v.map(|s| s.trim().to_ascii_lowercase()).as_deref() { Some("enforce") => Mode::Enforce, Some("off") => Mode::Off, _ => Mode::Report }
    }
    pub fn name(self) -> &'static str { match self { Mode::Enforce => "enforce", Mode::Report => "report", Mode::Off => "off" } }
}

/// The mode, the counters of requests that came without the right key (and of those among them under a name that is not
/// the loopback's), when each kind of them was last logged, when the key file was last read again for a wrong key.
pub struct Guard { mode: AtomicU8, keyless: AtomicU64, foreign_host: AtomicU64, told: Mutex<HashMap<String, Instant>>, reread: Mutex<Option<Instant>> }
impl Default for Guard {
    fn default() -> Self { Self { mode: AtomicU8::new(Mode::Report as u8), keyless: AtomicU64::new(0), foreign_host: AtomicU64::new(0), told: Default::default(), reread: Default::default() } }
}
impl Guard {
    pub fn set_mode(&self, m: Mode) { self.mode.store(m as u8, Ordering::Relaxed); }
    pub fn mode(&self) -> Mode { match self.mode.load(Ordering::Relaxed) { x if x == Mode::Enforce as u8 => Mode::Enforce, x if x == Mode::Off as u8 => Mode::Off, _ => Mode::Report } }
    /// `{mode, keyless, foreign_host}` for the health answer
    pub fn status(&self) -> Value { json!({ "mode": self.mode().name(), "keyless": self.keyless.load(Ordering::Relaxed), "foreign_host": self.foreign_host.load(Ordering::Relaxed) }) }
    /// Whether the key file may be read again at `now` for a key that did not match: once per `REREAD_EVERY`.
    fn may_reread(&self, now: Instant) -> bool {
        let mut last = self.reread.lock().unwrap();
        if last.map(|t| now.saturating_duration_since(t) < REREAD_EVERY).unwrap_or(false) { return false }
        *last = Some(now);
        true
    }
    /// Whether a request of `kind` is to be logged at `now`: once per `TELL_EVERY`, for at most `KINDS_MAX` kinds.
    fn tell(&self, kind: &str, now: Instant) -> bool {
        let mut told = self.told.lock().unwrap();
        if let Some(t) = told.get(kind) { if now.saturating_duration_since(*t) < TELL_EVERY { return false } }
        if !told.contains_key(kind) && told.len() >= KINDS_MAX {
            told.retain(|_, t| now.saturating_duration_since(*t) < TELL_EVERY);
            if told.len() >= KINDS_MAX { return false }
        }
        told.insert(kind.to_string(), now);
        true
    }
}

/// Whether a TCP listener at `local` is asked for the key: a loopback address, or every address at once.
pub fn asks(local: SocketAddr) -> bool {
    match local.ip() {
        IpAddr::V4(a) => a.is_loopback() || a.is_unspecified(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unspecified() || a.to_ipv4_mapped().map(|m| m.is_loopback() || m.is_unspecified()).unwrap_or(false),
    }
}

/// The routes for a TCP listener at `local` (main.rs): asked for the key when `asks`, otherwise marked as the socket's.
pub fn router_for(router: Router, app: &Arc<App>, local: SocketAddr) -> Router { if asks(local) { guarded(router, app) } else { from_socket(router) } }
/// The routes asked for the key.
pub fn guarded(router: Router, app: &Arc<App>) -> Router { router.layer(axum::middleware::from_fn_with_state(app.clone(), check)) }
/// The routes of the unix socket (and of a listener at another address than the loopback): not asked, marked `Socket`.
pub fn from_socket(router: Router) -> Router { router.layer(axum::Extension(Came::Socket)) }

/// Comparison that takes the same time whatever the place of the first difference.
pub(crate) fn same_key(a: &str, b: &str) -> bool { a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0 }

/// Whether the request shows the install key. A key that does not match is checked once more against the file read
/// again — the core may have made a new one since (it was installed again) and the caller read that one — but the file
/// is read again at most once per `REREAD_EVERY`, and a read that fails keeps the key the service holds.
fn shows_key(app: &App, headers: &HeaderMap) -> bool {
    let Some(shown) = headers.get(crate::channels::INTERNAL_KEY_HEADER).and_then(|v| v.to_str().ok()) else { return false };
    if crate::channels::internal_key(app, false).map(|k| same_key(shown, &k)).unwrap_or(false) { return true }
    if !app.loopback.may_reread(Instant::now()) { return false }
    crate::channels::internal_key(app, true).map(|k| same_key(shown, &k)).unwrap_or(false)
}

/// Whether `host` (a `Host` header, the authority of a request) is a loopback name: `127.0.0.1`, `localhost`, `[::1]`,
/// with a port or without.
fn loopback_name(host: &str) -> bool {
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') { Some((n, p)) => (n, p), None => return false },
        None => host.find(':').map(|i| (&host[..i], &host[i..])).unwrap_or((host, "")),
    };
    let port_ok = port.is_empty() || port.strip_prefix(':').map(|d| (1..=5).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit())).unwrap_or(false);
    let name_ok = if host.starts_with('[') { name == "::1" } else { name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost") };
    port_ok && name_ok
}
/// Whether a request names the loopback: its `Host` and, when the request line carries one, its authority — at least one
/// of them there, every one there a loopback name.
fn names_loopback(req: &Request) -> bool {
    let host = req.headers().get(header::HOST).map(|v| v.to_str().ok());
    let authority = req.uri().authority().map(|a| a.as_str());
    if host.is_none() && authority.is_none() { return false }
    host.map(|h| h.map(loopback_name).unwrap_or(false)).unwrap_or(true) && authority.map(loopback_name).unwrap_or(true)
}
/// Whether the guard asks a request at `path` with `method` for the key: the service's API but its health route, and
/// whatever outside it is not a GET or a HEAD.
fn in_scope(method: &Method, path: &str) -> bool {
    if path.starts_with(API) { path != HEALTH } else { method != Method::GET && method != Method::HEAD }
}

/// A request's method as the log keeps it: one of the standard words, or `OTHER` — a method is caller-chosen text (as the
/// core's `login::method_word`).
pub(crate) fn method_word(m: &str) -> &'static str {
    const KNOWN: [&str; 9] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE"];
    KNOWN.iter().find(|k| **k == m).copied().unwrap_or("OTHER")
}

/// The kind of a request for the log: its method and the first three segments of its path — no ids, no query.
fn kind(method: &str, path: &str) -> String {
    let segs: Vec<String> = path.trim_start_matches('/').split('/').take(3).map(|s| s.chars().take(40).collect()).collect();
    format!("{} /{}", method_word(method), segs.join("/"))
}

async fn check(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Response {
    // how the request came, whatever the mode and the path: the proxy to the core goes by it
    let local_name = names_loopback(&req);
    let keyed = local_name && shows_key(&app, req.headers());
    req.extensions_mut().insert(if keyed { Came::Keyed } else { Came::Keyless });
    let mode = app.loopback.mode();
    if keyed || mode == Mode::Off || !in_scope(req.method(), req.uri().path()) { return next.run(req).await }
    let n = app.loopback.keyless.fetch_add(1, Ordering::Relaxed) + 1;
    if !local_name { app.loopback.foreign_host.fetch_add(1, Ordering::Relaxed); }
    let kind = format!("{}{}", kind(req.method().as_str(), req.uri().path()), if local_name { "" } else { " (a foreign host name)" });
    if app.loopback.tell(&kind, Instant::now()) {
        let agent: String = req.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").chars().take(60).collect();
        let host: String = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").chars().take(60).collect();
        let what = if mode == Mode::Enforce { "refused" } else { "let through" };
        if local_name { tracing::warn!("loopback address: request without the install key (the check: {what}) — {kind}, agent {agent:?}; without a key in all: {n}"); }
        else { tracing::warn!("loopback address: request with a foreign host name {host:?}, taken for one without a key (the check: {what}) — {kind}, agent {agent:?}; without a key in all: {n}"); }
    }
    if mode == Mode::Enforce { return (StatusCode::UNAUTHORIZED, Json(json!({ "error": t!("the install key is needed (x-cloudos-internal)") }))).into_response() }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A method is caller-chosen text: the log line and the map behind its once-a-minute limit keep one of the standard
    /// words or `OTHER`, whatever length came.
    #[test]
    fn a_method_outside_the_standard_set_is_logged_as_other() {
        assert_eq!(kind("GET", "/agents/api/a/b"), "GET /agents/api/a");
        for m in ["X".repeat(380 * 1024), "get".into(), "PROPFIND".into(), "GETX".into()] { assert_eq!(kind(&m, "/agents/api/a/b"), "OTHER /agents/api/a", "{}", m.len()); }
        for m in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE"] { assert_eq!(method_word(m), m); }
    }

    const KEY: &str = "5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e5ca1ab1e";
    static N: AtomicUsize = AtomicUsize::new(0);

    /// The service with a key file of an invented key, served as main.rs serves a TCP listener at `bind`.
    async fn serve(bind: &str) -> (Arc<App>, String, std::path::PathBuf) {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("internal-{}.token", N.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&file, KEY).unwrap();
        *app.channels.key_file.lock().unwrap() = file;
        let l = tokio::net::TcpListener::bind(bind).await.unwrap();
        let local = l.local_addr().unwrap();
        let r = router_for(crate::routes(app.clone()), &app, local);
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        (app, format!("http://{local}"), dir)
    }
    async fn status(base: &str, path: &str, key: Option<&str>) -> u16 {
        let mut r = reqwest::Client::new().get(format!("{base}{path}"));
        if let Some(k) = key { r = r.header("x-cloudos-internal", k); }
        r.send().await.unwrap().status().as_u16()
    }
    async fn health(base: &str) -> Value { reqwest::get(format!("{base}{HEALTH}")).await.unwrap().json().await.unwrap() }

    #[test]
    fn the_modes_and_the_listeners_asked() {
        assert_eq!(Mode::parse(None), Mode::Report, "the default for now");
        assert_eq!(Mode::parse(Some(" Enforce ")), Mode::Enforce);
        assert_eq!(Mode::parse(Some("off")), Mode::Off);
        assert_eq!(Mode::parse(Some("enforced")), Mode::Report, "a mistyped value does not switch the check off");
        let g = Guard::default();
        for m in [Mode::Enforce, Mode::Off, Mode::Report] { g.set_mode(m); assert_eq!(g.mode(), m); }
        for a in ["127.0.0.1:7300", "127.0.0.2:7300", "[::1]:7300", "0.0.0.0:7300", "[::]:7300", "[::ffff:127.0.0.1]:7300"] { assert!(asks(a.parse().unwrap()), "{a}"); }
        for a in ["172.17.0.1:7300", "100.64.0.7:7300", "[fd7a::1]:7300", "[::ffff:172.17.0.1]:7300"] { assert!(!asks(a.parse().unwrap()), "{a}"); }
        assert_eq!(kind("GET", "/agents/api/bots/b_7f3a/chat"), "GET /agents/api/bots");
        assert_eq!(kind("POST", &format!("/agents/api/{}", "x".repeat(500))), format!("POST /agents/api/{}", "x".repeat(40)));
    }

    /// At most one log line a minute per kind, for a bounded number of kinds; the counter counts every request.
    #[test]
    fn the_log_is_rate_limited_per_kind() {
        let g = Guard::default();
        let t0 = Instant::now();
        assert!(g.tell("GET /agents/api/workspaces", t0));
        assert!(!g.tell("GET /agents/api/workspaces", t0 + Duration::from_secs(59)));
        assert!(g.tell("POST /agents/api/workspaces", t0 + Duration::from_secs(1)), "another method is another kind");
        assert!(g.tell("GET /agents/api/workspaces", t0 + Duration::from_secs(61)));
        // a flood of made-up paths fills the kinds and is then counted, not logged
        let t1 = t0 + Duration::from_secs(200);
        let logged = (0..KINDS_MAX * 2).filter(|i| g.tell(&format!("GET /agents/api/x{i}"), t1)).count();
        assert_eq!(logged, KINDS_MAX);
        assert!(g.told.lock().unwrap().len() <= KINDS_MAX);
        // a minute later the old kinds make room again
        assert!(g.tell("GET /agents/api/fresh", t1 + Duration::from_secs(61)));
    }

    /// `report`, the default: a request without the key passes and is counted; with the key — not counted; the health
    /// route and the app's files are not asked at all.
    #[tokio::test]
    async fn report_counts_and_lets_through() {
        let (app, base, dir) = serve("127.0.0.1:0").await;
        assert_eq!(app.loopback.mode(), Mode::Report);
        assert_eq!(status(&base, "/agents/api/settings", None).await, 200);
        assert_eq!(status(&base, "/agents/api/settings", Some("not-the-key")).await, 200);
        assert_eq!(status(&base, "/agents/api/settings", Some(KEY)).await, 200);
        assert_eq!(status(&base, "/agents/", None).await, 200);
        assert_eq!(status(&base, "/agents/some/app/path", None).await, 200);
        let h = health(&base).await;
        assert_eq!(h["loopback"], json!({ "mode": "report", "keyless": 2, "foreign_host": 0 }), "{h}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `enforce`: 401 without the key or with a wrong one, a short error in words; the key opens; health and the app's
    /// files stay open; a key file made again after the start is read again.
    #[tokio::test]
    async fn enforce_refuses_without_the_key() {
        let (app, base, dir) = serve("127.0.0.1:0").await;
        app.loopback.set_mode(Mode::Enforce);
        for (path, key) in [("/agents/api/settings", None), ("/agents/api/settings", Some("0".repeat(64))), ("/agents/api/core/projects", None), ("/agents/api/hub", None), ("/agents/api/csp-report", Some(KEY[1..].to_string()))] {
            let mut r = reqwest::Client::new().get(format!("{base}{path}"));
            if let Some(k) = &key { r = r.header("x-cloudos-internal", k); }
            let r = r.send().await.unwrap();
            assert_eq!(r.status().as_u16(), 401, "{path}");
            assert_eq!(r.json::<Value>().await.unwrap()["error"], "the install key is needed (x-cloudos-internal)");
        }
        assert_eq!(status(&base, "/agents/api/settings", Some(KEY)).await, 200);
        assert_eq!(status(&base, HEALTH, None).await, 200);
        assert_eq!(status(&base, "/agents/", None).await, 200);
        assert_eq!(health(&base).await["loopback"], json!({ "mode": "enforce", "keyless": 5, "foreign_host": 0 }));
        // the core was installed again: a new key in the file, the service still holding the old one (and the file last
        // read again for a wrong key long enough ago)
        let fresh = "f".repeat(64);
        let _ = crate::channels::internal_key(&app, false);
        std::fs::write(&*app.channels.key_file.lock().unwrap(), &fresh).unwrap();
        a_while_later(&app);
        assert_eq!(status(&base, "/agents/api/settings", Some(&fresh)).await, 200);
        assert_eq!(status(&base, "/agents/api/settings", Some(KEY)).await, 401);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// As if the key file had last been read again for a wrong key `REREAD_EVERY` ago.
    fn a_while_later(app: &App) { *app.loopback.reread.lock().unwrap() = Instant::now().checked_sub(REREAD_EVERY); }

    /// `off`: nothing is asked and nothing is counted.
    #[tokio::test]
    async fn off_asks_nothing() {
        let (app, base, dir) = serve("127.0.0.1:0").await;
        app.loopback.set_mode(Mode::Off);
        assert_eq!(status(&base, "/agents/api/settings", None).await, 200);
        assert_eq!(health(&base).await["loopback"], json!({ "mode": "off", "keyless": 0, "foreign_host": 0 }));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A caller showing wrong keys does not have the key file read for every request: at most once per 5 s. A read that
    /// fails (the file gone) keeps the key the service holds.
    #[tokio::test]
    async fn a_wrong_key_reads_the_file_again_at_most_every_5_s() {
        let (app, base, dir) = serve("127.0.0.1:0").await;
        app.loopback.set_mode(Mode::Enforce);
        let file = app.channels.key_file.lock().unwrap().clone();
        let (fresh, wrong) = ("f".repeat(64), "0".repeat(64));
        assert_eq!(status(&base, "/agents/api/settings", Some(KEY)).await, 200);
        // a wrong key: the file is read again — and then not again for 5 s, whatever is shown
        assert_eq!(status(&base, "/agents/api/settings", Some(&wrong)).await, 401);
        std::fs::write(&file, &fresh).unwrap();
        for _ in 0..20 { assert_eq!(status(&base, "/agents/api/settings", Some(&fresh)).await, 401, "the new file is not read yet"); }
        assert_eq!(status(&base, "/agents/api/settings", Some(KEY)).await, 200, "the key held still opens");
        a_while_later(&app);
        assert_eq!(status(&base, "/agents/api/settings", Some(&fresh)).await, 200, "5 s later the file is read again");
        assert_eq!(status(&base, "/agents/api/settings", Some(KEY)).await, 401);
        // the file gone: the read for a wrong key fails, the key held stays
        std::fs::remove_file(&file).unwrap();
        a_while_later(&app);
        assert_eq!(status(&base, "/agents/api/settings", Some(&wrong)).await, 401);
        assert_eq!(status(&base, "/agents/api/settings", Some(&fresh)).await, 200, "a failed read keeps the key held");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loopback_names() {
        for h in ["127.0.0.1", "127.0.0.1:7300", "localhost", "LocalHost:7300", "[::1]", "[::1]:7300"] { assert!(loopback_name(h), "{h}"); }
        for h in ["", "rebound.example", "rebound.example:7300", "127.0.0.2:7300", "127.0.0.1.nip.io", "localhost.", "localhost:", "localhost:x", "localhost:123456", "[::1", "::1", "[::2]:7300", "0.0.0.0:7300", "127.0.0.1:7300@evil", "[::1]x"] { assert!(!loopback_name(h), "{h:?}"); }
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

    /// How a request came decides whether the proxy shows the core the install key: a keyless request on the loopback
    /// port reaches the core keyless (`report` lets it through here; the core judges by its own mode), one that showed the
    /// key or came through the socket reaches it with the key. A `Host` that is not a loopback name — a page of a name
    /// rebound to the loopback address — makes a request keyless whatever it shows, and is counted apart; in `enforce` it
    /// gets 401, as does a POST outside the API.
    #[tokio::test]
    async fn the_proxy_lends_the_key_only_to_who_came_with_it() {
        use crate::ids::tests::{any_core, app_over_keyed, TEST_KEY};
        let (app, log, dir) = app_over_keyed(any_core()).await;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local = l.local_addr().unwrap();
        let r = router_for(crate::routes(app.clone()), &app, local);
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        let sock = dir.join("agents.sock");
        let ul = tokio::net::UnixListener::bind(&sock).unwrap();
        let r = from_socket(crate::routes(app.clone()));
        tokio::spawn(async move { axum::serve(ul, r).await.unwrap(); });
        let (base, c) = (format!("http://{local}"), reqwest::Client::new());
        let get = |key: Option<&str>, host: Option<&str>| {
            let mut r = c.get(format!("{base}/agents/api/core/status"));
            if let Some(k) = key { r = r.header("x-cloudos-internal", k); }
            if let Some(h) = host { r = r.header("host", h); }
            async move { r.send().await.unwrap().status().as_u16() }
        };
        assert_eq!(get(None, None).await, 200, "report lets it through");
        assert_eq!(get(Some(TEST_KEY), None).await, 200);
        assert_eq!(get(Some(TEST_KEY), Some(&format!("localhost:{}", local.port()))).await, 200);
        assert_eq!(get(Some(TEST_KEY), Some(&format!("rebound.example:{}", local.port()))).await, 200, "report lets it through, keyless");
        let raw = over_socket(&sock, "GET /agents/api/core/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
        assert!(raw.starts_with("HTTP/1.1 200"), "{raw}");
        drop(tokio_tungstenite::connect_async(format!("ws://{local}/agents/api/core/projects/ws/events")).await.unwrap());
        let keyed: Vec<bool> = log.seen().iter().map(|(_, k)| k == TEST_KEY).collect();
        assert_eq!(keyed, [false, true, true, false, true, false], "{:?}", log.paths());
        assert_eq!(app.loopback.status(), json!({ "mode": "report", "keyless": 3, "foreign_host": 1 }));
        // enforce: the foreign name gets 401 with the key; so does a POST outside the API without it — not with it, not
        // through the socket; the app's page stays open
        app.loopback.set_mode(Mode::Enforce);
        assert_eq!(get(Some(TEST_KEY), Some("rebound.example")).await, 401);
        assert_eq!(c.post(format!("{base}/agents/share")).send().await.unwrap().status().as_u16(), 401);
        assert_ne!(c.post(format!("{base}/agents/share")).header("x-cloudos-internal", TEST_KEY).send().await.unwrap().status().as_u16(), 401);
        assert!(!over_socket(&sock, "POST /agents/share HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.starts_with("HTTP/1.1 401"));
        assert_eq!(c.get(format!("{base}/agents/")).send().await.unwrap().status().as_u16(), 200);
        assert_eq!(app.loopback.status(), json!({ "mode": "enforce", "keyless": 5, "foreign_host": 2 }));
        assert_eq!(log.seen().len(), 6, "nothing more reached the core");
        let _ = std::fs::remove_dir_all(dir);
    }
}
