//! Edge Caddy: `cloudd` owns the whole configuration and loads it through the Admin API (`POST /load`, idempotent; 3.1). One
//! hostname, the `path` and `port` modes (2.2). TLS — Caddy's internal CA (NetBird) or a certificate from tailscaled
//! (Tailscale).

use crate::i18n::{in_all, with, Lang};
use crate::model::{AppState, RouteMode};
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};

/// Does an answer of `GET /config/apps/http/servers/<name>` mean the server is there? A restarted edge comes up with the
/// bootstrap config: with no `apps.http` in it Caddy answers 400 "invalid traversal path", with the app but without the
/// server — 404 or `null`. Both mean "no server" (the watchdog then uploads the configuration again); only other statuses are
/// an unknown state. The 400 used to count as "unknown", so a restarted edge stayed silent until a core restart.
pub fn server_present(status: u16, body: &str) -> Option<bool> {
    match status {
        200..=299 => Some(body.trim() != "null" && !body.trim().is_empty()),
        400 | 404 => Some(false),
        _ => None,
    }
}

#[derive(Clone)]
pub struct EdgeCaddy {
    /// Admin API over TCP (the host's 127.0.0.1:2019) — an edge container created before the unix socket.
    admin: String,
    http: reqwest::Client,
    /// Admin API on a unix socket in the directory shared with the edge container: unlike a TCP listener inside the
    /// container, nothing in the app networks can reach it.
    sock: std::path::PathBuf,
    uds: reqwest::Client,
}

/// Lifetime of the internal CA's leaf certificates. By default Caddy issues them for 12 hours and reissues every ~8: a browser
/// without the root installed (the "accept the risk" exception, Firefox) loses the exception on every reissue — the shell opens from
/// the cache while API requests are rejected. 90 days and signing by the root (without the intermediate that lives 7 days) make the
/// exception stable.
pub const LEAF_LIFETIME: &str = "2160h";

/// Preview for the render: project name, dev server port, edge port, upstream `ip:port` (None — the workspace is not running: only the
/// error page)
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewRoute { pub project: String, pub port: u16, pub edge_port: u16, pub upstream: Option<String> }

pub struct EdgeInput<'a> {
    pub host: &'a str,
    /// Additional names/IPs of the same Entry Point: the same routes and certificate (the internal CA can
    /// do IP SANs).
    pub alt_hosts: &'a [String],
    pub cloudd_upstream: &'a str,
    /// The "Agents" service on the host: `/agents/*` goes to it,
    /// bypassing the core.
    pub agents_upstream: &'a str,
    pub coder_upstream: &'a str,
    pub coder_port: u16,
    /// "Agents" as a separate app: its own server on this port, the same service, `/` → `/agents/`
    pub agents_port: u16,
    pub apps: &'a [AppState],
    /// Dev server previews: a server on the edge port → the workspace IP and the dev server port
    pub previews: &'a [PreviewRoute],
    /// `internal` — the internal CA; `auto` — regular ACME/tailscale (no explicit
    /// issuer).
    pub tls_internal: bool,
    /// Where the admin API listens: a unix socket in the directory shared with the host, or `0.0.0.0:2019` for a container
    /// created without it.
    pub admin_listen: &'a str,
    /// Sources that must not reach the control plane (Desktop, the API, "Agents") directly: the subnets of the docker networks
    /// the edge is attached to — app containers share those networks with it.
    pub deny_ranges: &'a [String],
    /// …except these addresses inside them: the gateway of the edge's default route — connections to the published ports arrive
    /// from it after NAT.
    pub allow_ips: &'a [String],
    /// While the core keeps the control panel closed (`panelguard::panel_closed_reason`): the text for the owner that every
    /// control-plane route answers with 503 (`panelguard::closed_text`). None — served.
    pub panel_closed: Option<&'a str>,
}

/// The share target of the "Agents" PWA (manifest.webmanifest `share_target.action`).
const SHARE_PATH: &str = "/agents/share";

/// Methods that change state. `CONNECT` is how a browser opens a WebSocket over HTTP/2.
const UNSAFE_METHODS: [&str; 5] = ["POST", "PUT", "PATCH", "DELETE", "CONNECT"];

/// The control panel's session cookie. Reserved for the panel login: the name is kept from apps, previews and Coder.
/// `__Host-` binds it to `Secure`, `Path=/` and no `Domain`, but not to a port: the browser still sends it to every port
/// of the host name (RFC 6265 §8.5), and a page served on any of those ports may set it.
pub const PANEL_COOKIE: &str = "__Host-cloudos-session";

/// Coder's own cookies (`coder_session_token`, its app tokens) all start with this. The session token controls Coder, and
/// through it every workspace.
pub const CODER_COOKIE_PREFIX: &str = "coder_";

/// A cookie name the edge keeps away from an upstream: every name with this prefix, or this one name.
#[derive(Clone, Copy)]
enum CookieName { Prefix(&'static str), Exact(&'static str) }

/// What an untrusted upstream — a Store app, a dev-server preview inside a workspace — must not see or set: the owner's
/// Coder session and the panel's.
const FOREIGN_SESSIONS: [CookieName; 2] = [CookieName::Prefix(CODER_COOKIE_PREFIX), CookieName::Exact(PANEL_COOKIE)];

/// Coder keeps its own cookies; only the panel's is none of its business.
const PANEL_SESSION: [CookieName; 1] = [CookieName::Exact(PANEL_COOKIE)];

/// What a `Set-Cookie` for a kept name turns into: a cookie nothing uses, expired at once — the browser stores nothing.
///
/// What the filter covers is the edge's HTTP path: the upstream never receives the value of a kept cookie, and cannot set
/// one of those names with a response header. What it does not cover, and the edge cannot: a page of the app (or preview)
/// sets cookies from its own script — `document.cookie` with a more specific `Path` puts a `coder_session_token` of its
/// choosing in front of the owner's — and it can push the owner's cookies out of the browser's jar by setting a couple of
/// hundred ordinary ones (the per-host limit). The worst of that is that the owner is logged out; a planted cookie helps
/// only someone who already holds a valid token of their own.
pub const BLOCKED_SET_COOKIE: &str = "cloudos-blocked=; Max-Age=0; Path=/";

/// The request-side `replace` ops for `Cookie` and the response-side one for `Set-Cookie` that keep `names` away from an
/// upstream. Caddy applies a field's replacements in list order to every value of it — each `Cookie` line of HTTP/1.1; Go
/// joins the `cookie` fields of HTTP/2 into one value before any handler runs.
///
/// Names are matched exactly, case included: browsers keep `Coder_x` and `coder_x` as two cookies, Coder (Go) reads only
/// `coder_session_token`, and the panel core will compare its cookie's name exactly too — `CODER_LANG` or
/// `__host-cloudos-session` belong to the app that set them. The names are plain text in the patterns (`_` and `-` are
/// no RE2 operators).
///
/// `Cookie`: a pair is dropped when its name — the text before the first `=`, spaces and tabs around it ignored — starts
/// with a prefix of `names` or equals one of its exact names (a pair without `=` counts by its prefix only: it carries no
/// value). RE2 has no look-around, so two replacements, in this order:
/// 1. every dropped pair that is not the first, together with the `;` before it;
/// 2. then the first pair if it is dropped, together with the `;` and spaces after it — by now the pair after it is a kept
///    one, so the result starts with a kept pair (the other order leaves `coder_b` of `coder_a=1; coder_b=2`).
///
/// `[^;]*` runs to the end of the pair: a pair ends only at `;`. Not quote-aware on purpose — a browser never puts `;`
/// into a cookie value (Set-Cookie ends the value at the first `;`), so `;` always ends a pair, and a neighbouring cookie
/// chosen by an attacker, such as `x="`, cannot make a following `coder_…` pair look like part of its value.
///
/// `Set-Cookie`: a line whose cookie name matches is replaced whole by `BLOCKED_SET_COOKIE`. Also a nameless cookie
/// (`=coder_session_token=…`): the browser sends it back as its bare value — the same text as the real cookie.
fn cookie_filter_ops(names: &[CookieName]) -> (Value, Value) {
    debug_assert!(names.iter().all(|n| { let (CookieName::Prefix(s) | CookieName::Exact(s)) = n; s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') }));
    let alt = |pair: &dyn Fn(&CookieName) -> String| names.iter().map(pair).collect::<Vec<_>>().join("|");
    let pair = alt(&|n| match n { CookieName::Prefix(p) => format!("{p}[^;]*"), CookieName::Exact(e) => format!(r"{e}[ \t]*=[^;]*") });
    let set = alt(&|n| match n { CookieName::Prefix(p) => p.to_string(), CookieName::Exact(e) => format!(r"{e}[ \t]*(?:[=;]|$)") });
    (
        json!([
            { "search_regexp": format!(r";[ \t]*(?:{pair})"), "replace": "" },
            { "search_regexp": format!(r"^[ \t]*(?:{pair})(?:;[ \t]*)?"), "replace": "" }
        ]),
        json!([{ "search_regexp": format!(r"^[ \t]*(?:=[ \t]*)?(?:{set}).*"), "replace": BLOCKED_SET_COOKIE }]),
    )
}

/// `handler` — the `headers` handler with deferred response ops that already stands first in an app, preview or Coder
/// route — that also keeps the cookies `names` from the upstream (`cookie_filter_ops`), both ways. The ops join that
/// handler rather than a handler of their own: the route keeps its shape (`headers`, then `reverse_proxy`), which the panel
/// guard's tests index into. Deferred: the `Set-Cookie` lines exist only once the upstream answers — the WebSocket
/// handshake's 101 included.
fn with_cookie_filter(mut handler: Value, names: &[CookieName]) -> Value {
    debug_assert!(handler["handler"] == "headers" && handler["response"]["deferred"] == true, "{handler}");
    let (cookie, set_cookie) = cookie_filter_ops(names);
    handler["request"]["replace"]["Cookie"] = cookie;
    handler["response"]["replace"]["Set-Cookie"] = set_cookie;
    handler
}

/// A plain-text answer of the edge itself.
fn text_answer(status: u16, text: &str) -> Value {
    json!([{ "handler": "static_response", "status_code": status, "headers": { "Content-Type": ["text/plain; charset=utf-8"], "Cache-Control": ["no-store"] }, "body": text }])
}

/// The panel guard's 503 for one control-plane scope (host and/or path).
fn closed_route(scope: &Value, text: &str) -> Value {
    json!({ "match": [scope.clone()], "handle": text_answer(503, text), "terminal": true })
}

fn is_answer(route: &Value, status: u16) -> bool { route["handle"][0]["handler"] == "static_response" && route["handle"][0]["status_code"] == status }

/// The routes of a live server with the guard's 503 put before every group of control-plane guards (`control_guards`):
/// what the render gives for a closed panel, made from the live configuration alone — so that closing needs neither
/// Docker nor Incus (`EdgeCaddy::close_control_plane`). Each group starts with a 403 guard; its scope is the guard's own
/// host and path. A 503 already standing there takes `text`; nothing is put twice. A server without guards (Coder, an
/// app, a preview) is left as it is.
pub fn close_routes(routes: &[Value], text: &str) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(routes.len() + 2);
    for (i, r) in routes.iter().enumerate() {
        if is_answer(r, 503) { out.push(closed_route(&r["match"][0], text)); continue }
        let first_guard = is_answer(r, 403) && (i == 0 || !(is_answer(&routes[i - 1], 403) || is_answer(&routes[i - 1], 503)));
        if first_guard {
            let scope: serde_json::Map<String, Value> = r["match"][0].as_object().map(|m| m.iter().filter(|(k, _)| *k == "host" || *k == "path").map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
            out.push(closed_route(&Value::Object(scope), text));
        }
        out.push(r.clone());
    }
    out
}

/// The text of the guard's 503 when every server of `servers` (the live `apps.http.servers`) that carries control-plane
/// guards holds that 503 before each group of them — the panel is closed everywhere; None — it is not (nothing closed, or
/// only part of it: a fast close cut halfway leaves the core's API served on 443 while "Agents" answers 503).
pub fn closed_everywhere(servers: &Value) -> Option<String> {
    let mut text: Option<String> = None;
    let mut groups = 0;
    for srv in servers.as_object()?.values() {
        let Some(routes) = srv["routes"].as_array() else { continue };
        for (i, r) in routes.iter().enumerate() {
            if !is_answer(r, 403) || (i > 0 && is_answer(&routes[i - 1], 403)) { continue }
            groups += 1;
            let before = (i > 0).then(|| &routes[i - 1]).filter(|p| is_answer(p, 503))?;
            let body = before["handle"][0]["body"].as_str().unwrap_or_default();
            match &text { None => text = Some(body.to_string()), Some(t) if t == body => {} Some(_) => return None }
        }
    }
    (groups > 0).then_some(text).flatten()
}

/// Guards in front of a route to cloudd or to "Agents"; `scope` is the matcher of the guarded route (host and/or path), every
/// guard is matched together with it.
/// 1. Another site in the owner's browser: an `Origin` that is not ours on a request that changes state or opens a WebSocket.
///    The browser sends no preflight for a POST without a body and does not apply the same-origin rule to WebSockets, so
///    without this any page could read the event stream and drive conversations. Requests without `Origin` (curl, the server
///    install script) pass as before.
/// 2. A container that shares a docker network with the edge and comes to it directly, past the published ports.
///
/// While the core keeps the panel closed (`panel_closed`), a 503 with the owner's text stands before both, for everyone.
fn control_guards(scope: &Value, origins: &[String], deny_ranges: &[String], allow_ips: &[String], panel_closed: Option<&str>) -> Vec<Value> {
    let with_scope = |extra: Value| {
        let mut m = scope.as_object().cloned().unwrap_or_default();
        for (k, v) in extra.as_object().cloned().unwrap_or_default() { m.insert(k, v); }
        Value::Object(m)
    };
    let refuse = |text: &str| text_answer(403, text);
    // ours: the server's own origins — and the share target of the installed app: the phone posts to it from the system
    // share sheet, a navigation without a page behind it, which browsers mark with `Origin: null`. What lands there is a
    // draft the owner still has to send.
    let foreign = json!([{ "header": { "Origin": origins } }, { "path": [SHARE_PATH], "header": { "Origin": ["null"] } }]);
    let mut out = Vec::new();
    if let Some(text) = panel_closed { out.push(closed_route(&with_scope(json!({})), text)); }
    out.push(json!({
        "match": [
            with_scope(json!({ "method": UNSAFE_METHODS, "header": { "Origin": ["*"] }, "not": foreign })),
            with_scope(json!({ "header": { "Origin": ["*"], "Upgrade": ["websocket", "WebSocket", "Websocket"] }, "not": foreign })),
        ],
        "handle": refuse(&in_all(|| t!("AgentVerse OS: a request from another site was refused (the Origin header does not belong to this server).\n").into())),
        "terminal": true
    }));
    if !deny_ranges.is_empty() {
        let mut m = json!({ "remote_ip": { "ranges": deny_ranges } });
        if !allow_ips.is_empty() { m["not"] = json!([{ "remote_ip": { "ranges": allow_ips } }]); }
        out.push(json!({
            "match": [with_scope(m)],
            "handle": refuse(&in_all(|| t!("AgentVerse OS: the control panel and the API cannot be reached from the networks of apps.\n").into())),
            "terminal": true
        }));
    }
    out
}

impl EdgeCaddy {
    pub fn new(admin: &str, sock: &std::path::Path) -> Self {
        let uds = reqwest::Client::builder().unix_socket(sock.to_path_buf()).build().unwrap_or_default();
        Self { admin: admin.trim_end_matches('/').to_string(), http: reqwest::Client::new(), sock: sock.to_path_buf(), uds }
    }

    /// One admin request: through the socket when the file is there, over TCP otherwise — or when nothing accepts on the
    /// socket (a file left behind by a container that was since replaced with one without the shared directory).
    async fn send(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<reqwest::Response> {
        let build = |c: &reqwest::Client, base: &str| {
            let r = c.request(method.clone(), format!("{base}{path}")).timeout(std::time::Duration::from_secs(30));
            match body { Some(b) => r.json(b), None => r }
        };
        if self.sock.exists() {
            match build(&self.uds, "http://edge").send().await {
                Ok(r) => return Ok(r),
                Err(e) if !e.is_connect() => return Err(e).context(said!("caddy admin (socket)")),
                Err(_) => {}
            }
        }
        build(&self.http, &self.admin).send().await.context("caddy admin")
    }

    pub async fn ping(&self) -> Result<()> {
        let r = self.send(reqwest::Method::GET, "/config/", None).await?;
        if !r.status().is_success() {
            return Err(anyhow!("caddy admin: HTTP {}", r.status()));
        }
        Ok(())
    }

    /// Does the live edge configuration have our server (after the container is recreated Caddy starts with the bootstrap config
    /// without it)
    pub async fn has_server(&self, name: &str) -> Result<bool> {
        let r = self.send(reqwest::Method::GET, &format!("/config/apps/http/servers/{name}"), None).await?;
        let status = r.status().as_u16();
        let body = if r.status().is_success() { r.text().await.unwrap_or_default() } else { String::new() };
        server_present(status, &body).ok_or_else(|| anyhow!("caddy admin: HTTP {status}"))
    }

    /// Where the live configuration says the admin API listens (None — the bootstrap config or no answer).
    pub async fn admin_listen(&self) -> Option<String> {
        let r = self.send(reqwest::Method::GET, "/config/admin/listen", None).await.ok()?;
        if !r.status().is_success() { return None }
        r.json::<Value>().await.ok()?.as_str().map(str::to_string)
    }

    /// Whether the live configuration keeps the panel closed everywhere (`closed_everywhere`): Some(text) — every
    /// control-plane guard group of every server is behind the guard's 503, as the render and a completed fast close
    /// (`close_control_plane`) leave it; None — not, or only partly. An error — no answer.
    pub async fn panel_closed_live(&self) -> Result<Option<String>> {
        let r = self.send(reqwest::Method::GET, "/config/apps/http/servers", None).await?;
        if !r.status().is_success() { return Err(anyhow!("caddy admin: HTTP {}", r.status())) }
        let servers: Value = r.json().await.context(said!("caddy admin: not JSON"))?;
        Ok(closed_everywhere(&servers))
    }

    /// The fast close: the guard's 503 before every group of control-plane guards of the live configuration
    /// (`close_routes`), through the admin API alone — no render, so no Docker and no Incus; the Desktop server first.
    /// Idempotent. Returns how many servers changed; an error leaves the rest unwritten (`panel_closed_live` then says
    /// "not closed", and the guard tries again).
    pub async fn close_control_plane(&self, text: &str) -> Result<usize> {
        let r = self.send(reqwest::Method::GET, "/config/apps/http/servers", None).await?;
        if !r.status().is_success() { return Err(anyhow!("caddy admin: HTTP {}", r.status())) }
        let servers: Value = r.json().await.context(said!("caddy admin: not JSON"))?;
        let mut changed = 0;
        // Desktop first: it carries the core's API — if a later write fails, that one is closed already
        let mut order: Vec<(&String, &Value)> = servers.as_object().into_iter().flatten().collect();
        order.sort_by_key(|(name, _)| name.as_str() != "desktop");
        for (name, srv) in order {
            let Some(routes) = srv["routes"].as_array() else { continue };
            let closed = close_routes(routes, text);
            if closed == *routes { continue }
            let r = self.send(reqwest::Method::PATCH, &format!("/config/apps/http/servers/{name}/routes"), Some(&Value::Array(closed))).await?;
            if !r.status().is_success() { return Err(anyhow!("caddy admin: PATCH {name}/routes: HTTP {}: {}", r.status(), r.text().await.unwrap_or_default())) }
            changed += 1;
        }
        Ok(changed)
    }

    pub async fn load(&self, config: &Value) -> Result<()> {
        let r = self.send(reqwest::Method::POST, "/load", Some(config)).await.context("caddy /load")?;
        if !r.status().is_success() {
            return Err(anyhow!("caddy /load: HTTP {}: {}", r.status(), r.text().await.unwrap_or_default()));
        }
        Ok(())
    }

    /// Full JSON configuration of the edge.
    pub fn render(input: &EdgeInput<'_>) -> Value {
        let host = input.host;
        let mut hosts: Vec<String> = vec![host.to_string()];
        hosts.extend(input.alt_hosts.iter().filter(|h| !h.is_empty() && h.as_str() != host).cloned());
        // origins allowed to frame previews, apps and Coder: Desktop (:443) and "Agents" on its own port
        let own_origins: Vec<String> = hosts.iter().flat_map(|h| [format!("https://{h}"), format!("https://{h}:{}", input.agents_port)]).collect();
        let origins = own_origins.join(" ");
        let guards = |scope: Value| control_guards(&scope, &own_origins, input.deny_ranges, input.allow_ips, input.panel_closed);
        let mut servers = serde_json::Map::new();

        // ---- Desktop + cloudd API (:443) ----
        let mut desktop_routes = Vec::new();
        desktop_routes.extend(guards(json!({ "path": ["/agents", "/agents/*"] })));
        // the "Agents" app is a separate service on the same host; the prefix is not stripped, the service itself
        // lives under /agents/
        desktop_routes.push(json!({
            "match": [{ "path": ["/agents", "/agents/*"] }],
            "handle": [ { "handler": "encode", "encodings": { "gzip": {}, "zstd": {} }, "prefer": ["zstd", "gzip"], "minimum_length": 1024 }, reverse_proxy(input.agents_upstream) ]
        }));
        // No route for an app with `route.mode: path`: under /apps/<name>/ it would share the panel's origin — its pages call
        // the core's API with the owner's cookies and pass the Origin guard, and its service worker with scope `/` answers the
        // panel's own pages. Installs refuse such a manifest (`service::refuse_path_route`); one installed before is not served,
        // and the exposure report says so. Every path of the host is the control plane.
        desktop_routes.extend(guards(json!({ "host": hosts.clone() })));
        desktop_routes.push(json!({
            "match": [{ "host": hosts.clone() }],
            "handle": [
                { "handler": "headers", "response": { "set": {
                    "X-Frame-Options": ["DENY"], "Content-Security-Policy": ["frame-ancestors 'none'"] }, "delete": ["Server"] } },
                // the Store catalog is 2 MB of JSON; over WireGuard with MTU 1200 without
                // compression that is seconds
                { "handler": "encode", "encodings": { "gzip": {}, "zstd": {} }, "prefer": ["zstd", "gzip"], "minimum_length": 1024 },
                reverse_proxy(input.cloudd_upstream)
            ],
            "terminal": true
        }));
        servers.insert("desktop".into(), json!({ "listen": [":443"], "routes": desktop_routes }));

        // ---- Coder: route: port. Coder sets `frame-ancestors 'self'` (origin :8444) — extend it to the Desktop origin so
        // VS Code Web and the terminal open in Desktop windows (3.12: a targeted rewrite only to the Desktop origin). Coder
        // gets its own cookies, never the panel's.
        servers.insert(
            "coder".into(),
            json!({ "listen": [format!(":{}", input.coder_port)], "routes": [ { "match": [{ "host": hosts.clone() }], "handle": [
                with_cookie_filter(json!({ "handler": "headers", "response": { "deferred": true, "delete": ["X-Frame-Options"],
                    "replace": { "Content-Security-Policy": [ { "search_regexp": "frame-ancestors 'self'", "replace": format!("frame-ancestors 'self' {origins}") } ] } } }), &PANEL_SESSION),
                reverse_proxy(input.coder_upstream)
            ], "terminal": true } ] }),
        );

        // ---- "Agents" as a separate app: its own origin on a port so Chrome installs it separately from Desktop ----
        let mut agents_routes = guards(json!({ "host": hosts.clone() }));
        agents_routes.push(json!({ "match": [{ "host": hosts.clone(), "path": ["/"] }], "handle": [ { "handler": "static_response", "status_code": 302, "headers": { "Location": ["/agents/"] } } ], "terminal": true }));
        agents_routes.push(json!({ "match": [{ "host": hosts.clone() }], "handle": [
            { "handler": "encode", "encodings": { "gzip": {}, "zstd": {} }, "prefer": ["zstd", "gzip"], "minimum_length": 1024 },
            reverse_proxy(input.agents_upstream)
        ], "terminal": true }));
        servers.insert("agents".into(), json!({ "listen": [format!(":{}", input.agents_port)], "routes": agents_routes, "errors": error_page(host, "agents", &|| t!("Agents").into()) }));

        // ---- route: port apps — a separate origin on a port; a third-party container: no foreign session cookie either
        // way ----
        for app in input.apps.iter().filter(|a| a.manifest.route.mode == RouteMode::Port) {
            let Some(port) = app.port else { continue };
            servers.insert(
                format!("app-{}", app.name),
                json!({ "listen": [format!(":{port}")], "routes": [ { "match": [{ "host": hosts.clone() }], "handle": [
                    with_cookie_filter(frame_ancestors_rewrite(&origins), &FOREIGN_SESSIONS),
                    reverse_proxy(&format!("{}:{}", app.manifest.endpoint.service, app.manifest.endpoint.port))
                ], "terminal": true } ],
                "errors": error_page(host, &app.name, &|| app.manifest.title.clone().unwrap_or_else(|| app.name.clone())) }),
            );
        }

        // ---- dev server previews: like route: port apps, the upstream is the workspace IP — a process an agent runs, as
        // untrusted as an app ----
        for pv in input.previews {
            let name = format!("preview-{}-{}", pv.project, pv.port);
            // (said in every language by the page itself)
            let title = || t!("preview {} :{}", pv.project, pv.port);
            let mut handle = vec![with_cookie_filter(frame_ancestors_rewrite(&origins), &FOREIGN_SESSIONS)];
            handle.push(reverse_proxy(pv.upstream.as_deref().unwrap_or("127.0.0.1:9")));
            servers.insert(name.clone(), json!({ "listen": [format!(":{}", pv.edge_port)], "routes": [ { "match": [{ "host": hosts.clone() }], "handle": handle, "terminal": true } ],
                "errors": error_page(host, &name, &title) }));
        }

        // A client without SNI (a browser by IP address) gets the IP certificate: default_sni on all servers. Otherwise Caddy answers with alert
        // internal error.
        if let Some(ip) = hosts.iter().find(|h| h.parse::<std::net::IpAddr>().is_ok()) {
            for (_, srv) in servers.iter_mut() {
                srv["tls_connection_policies"] = json!([{ "default_sni": ip }]);
            }
        }
        // h1/h2 only: the edge container publishes only TCP, and an Alt-Svc h3 header makes browsers (especially Firefox) try QUIC and wait
        for (_, srv) in servers.iter_mut() {
            srv["protocols"] = json!(["h1", "h2"]);
        }

        let mut cfg = json!({
            "admin": { "listen": input.admin_listen },
            "apps": { "http": { "servers": Value::Object(servers) } }
        });
        if input.tls_internal {
            cfg["apps"]["tls"] = json!({ "automation": { "policies": [ { "subjects": hosts.clone(), "issuers": [ { "module": "internal", "lifetime": LEAF_LIFETIME, "sign_with_root": true } ] } ] } });
        } else {
            // Tailscale: for the machine name (<box>.<tailnet>.ts.net) Caddy itself takes a Let's Encrypt certificate from tailscaled
            // via /var/run/tailscale/tailscaled.sock — no policy is set for it. Fallback names and IPs get no public certificate: the
            // internal CA remains for them (with a browser exception).
            let others: Vec<String> = hosts.iter().skip(1).cloned().collect();
            if !others.is_empty() {
                cfg["apps"]["tls"] = json!({ "automation": { "policies": [ { "subjects": others, "issuers": [ { "module": "internal", "lifetime": LEAF_LIFETIME, "sign_with_root": true } ] } ] } });
            }
        }
        cfg
    }
}

fn reverse_proxy(upstream: &str) -> Value {
    json!({ "handler": "reverse_proxy", "upstreams": [{ "dial": upstream }] })
}

/// An app with `open: iframe` is framed by Desktop: lift the framing ban only for the Desktop origin
/// (3.12).
fn frame_ancestors_rewrite(origins: &str) -> Value {
    json!({ "handler": "headers", "response": { "deferred": true, "delete": ["X-Frame-Options"],
        "set": { "Content-Security-Policy": [format!("frame-ancestors 'self' {origins}")] } } })
}

/// Instead of a bare 502/503/504 from reverse_proxy — an AgentVerse OS page: the app is still starting or has crashed, a link to the
/// card and the logs, auto-refresh every 5 seconds. The user works only from the browser, and this is all they will see. It is one
/// for everybody — the edge keeps it, and a configuration that changed with the language of whoever asked last would be loaded
/// again and again —: it has the words of every language, and shows those of the page's cookie, else of the browser.
fn error_page(host: &str, name: &str, title: &dyn Fn() -> String) -> Value {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    let (h, n) = (esc(host), esc(name));
    let words: String = Lang::ALL.iter().map(|l| with(*l, || {
        let t = esc(&title());
        let card = format!("<a href=\"https://{h}/#app={n}\">{}</a>", t!("the card of the app"));
        format!("<div lang=\"{}\" data-t=\"{}\"{}><h1><span class=\"s\"></span>{}</h1><p>{}</p><p>{}</p></div>", l.code(), t!("{t} does not answer"), if *l == Lang::En { "" } else { " hidden" }, t!("{t} does not answer yet"),
            t!("The app is still starting, or its container has crashed (code {code}). The page refreshes by itself in 5 seconds.", code = "{http.error.status_code}"),
            t!("If it does not come up: open {card} in AgentVerse OS, the state of the stack and the “Logs” button are there. The usual reasons: the app waits for a setting it cannot do without, the image is still being downloaded, the app has too few rights to its data directory."))
    })).collect();
    let head = with(Lang::En, || { let t = esc(&title()); format!("<title>{}</title>", t!("{t} does not answer")) });
    let body = format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta http-equiv=\"refresh\" content=\"5\">{head}{ERROR_STYLE}</head><body><div class=\"c\">{words}</div>{ERROR_SCRIPT}</body></html>", ERROR_SCRIPT = ERROR_SCRIPT.replace("COOKIE", cloudos_shared::i18n::COOKIE));
    json!({ "routes": [ { "handle": [ { "handler": "headers", "response": { "set": { "Cache-Control": ["no-store"], "Content-Type": ["text/html; charset=utf-8"] } } },
        { "handler": "static_response", "status_code": "{http.error.status_code}", "body": body } ] } ] })
}
const ERROR_STYLE: &str = "<style>body{margin:0;min-height:100vh;display:grid;place-items:center;font:15px/1.5 system-ui,sans-serif;background:#121416;color:#F2F4F4}.c{max-width:520px;padding:28px 32px;border:1px solid #2A3438;border-radius:14px;background:#171c1f}h1{font-size:1.15rem;margin:0 0 8px}p{margin:6px 0;color:#9AA3A8}a{color:#5BBFCB}.s{display:inline-block;width:12px;height:12px;border:2px solid #5BBFCB;border-right-color:transparent;border-radius:50%;animation:r .8s linear infinite;vertical-align:-2px;margin-right:8px}@keyframes r{to{transform:rotate(360deg)}}</style>";
const ERROR_SCRIPT: &str = "<script>for(const l of [(document.cookie.match(/COOKIE=([a-z]{2})/)||[])[1],...navigator.languages]){const d=l&&document.querySelector('div[lang='+l.slice(0,2)+']');if(d){for(const x of document.querySelectorAll('div[lang]'))x.hidden=x!==d;document.documentElement.lang=d.lang;document.title=d.dataset.t;break}}</script>";

#[cfg(test)]
mod tests {
    #[test]
    fn server_present_reads_the_admin_answer() {
        assert_eq!(super::server_present(200, "{\"listen\":[\":443\"]}"), Some(true));
        assert_eq!(super::server_present(200, "null\n"), Some(false));
        assert_eq!(super::server_present(404, ""), Some(false));
        assert_eq!(super::server_present(400, ""), Some(false), "a bootstrap config without apps.http: invalid traversal path");
        assert_eq!(super::server_present(500, ""), None);
    }
}
