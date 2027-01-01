//! Docker view: a per-app, read-only broker in front of the host's Docker socket.
//!
//! Store apps that want to *see* Docker (log viewers, uptime monitors, dashboards) used to share one read-only socket
//! proxy (`tecnativa/docker-socket-proxy`) that knew neither who asks nor what may be seen: `GET /containers/{id}/json`
//! handed out the environment of every container on the host — the platform's own passwords among them — and
//! `archive`/`export` handed out their files. Here every such app gets its own unix socket in its own directory
//! (`<base_dir>/<app>/docker.sock`; the directory is bind-mounted into the app at `/run/cloudos-docker`), and who asks is
//! known by the socket a request came in on: no keys, no network port. Behind the socket the core answers a small
//! read-only subset of the Docker Engine API about the containers this app may see (`Allowed`), with everything that can
//! carry a secret removed. Clients are third-party (the Go SDK in Dozzle, dockerode in Uptime Kuma, docker-py) and notice
//! nothing: requests are forwarded as raw HTTP with the client's API-version prefix, streams stay streams.
//!
//! Written for a hostile client: the app behind the socket is assumed to be taken over. The default is refusal, a refused
//! request never reaches Docker, an answer that has to be rewritten and cannot be read never reaches the client, and no
//! client can hold a task forever. The policy is pure functions (`route`, `redact_*`, `filter_*`) tested without sockets;
//! the server around them is at the bottom.

use anyhow::{bail, Context as _, Result};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full, Limited, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, TRANSFER_ENCODING, UPGRADE, USER_AGENT};
use hyper::http::response::Parts;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{oneshot, watch, OwnedSemaphorePermit, Semaphore};

/// The label that makes a container (or volume) part of a Store app: the compose project is the app's name.
const PROJECT_LABEL: &str = "com.docker.compose.project";
/// The label of the network the core makes for an app itself (`<app>-net`): its value is the app's name.
const APP_LABEL: &str = "cloudos.app";
/// Longest path (without the query) a Docker client needs: a version prefix, a 64-char id or a long image reference.
const MAX_PATH: usize = 512;
/// Longest query: `filters` is URL-encoded JSON, a few labels fit many times over.
const MAX_QUERY: usize = 8192;
/// Longest container, network or volume reference (Docker names stay far below).
const MAX_REF: usize = 128;
/// Longest image reference (registry/namespace/name:tag@digest).
const MAX_IMAGE_REF: usize = 256;
/// The read buffer of a client connection, and so the most a request head may take (hyper answers 431 beyond it).
const HEAD_BUF: usize = 16 << 10;
/// Longest `Accept` or `User-Agent` value forwarded; a longer one is dropped.
const MAX_FORWARDED_HEADER: usize = 256;
/// `/info` hands out these in place of the daemon's id and the host's name: the host name is an identifier the owner
/// does not want handed out, and a client only needs something stable.
const INFO_ID: &str = "cloudos-docker-view";
const INFO_NAME: &str = "cloudos";
/// `State.Error` of a container in place of the daemon's text (see `redact_container_inspect`).
const STATE_ERROR: &str = "the container failed to start (the reason is hidden by the Docker view)";
/// One warning in the log per app per this long, however many requests are refused.
const WARN_EVERY: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------------------------------------------------
// What an app may see

/// What an app may see: containers (and volumes) of these compose projects, or everything on the host.
#[allow(dead_code)] // built at the install and the start of an app; until then only the tests open views
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allowed {
    All,
    Projects(BTreeSet<String>),
}

impl Allowed {
    /// Whether an object with this compose project is in the view. No project — only `All` sees it.
    fn sees_project(&self, project: Option<&str>) -> bool {
        match self {
            Allowed::All => true,
            Allowed::Projects(set) => project.is_some_and(|p| set.contains(p)),
        }
    }

    /// Whether an object with these labels (a JSON map) is in the view: by its `com.docker.compose.project`.
    fn sees(&self, labels: Option<&Value>) -> bool { self.sees_project(labels.and_then(|l| l.get(PROJECT_LABEL)).and_then(Value::as_str)) }

    /// Whether a network is in the view: one of an allowed compose project, or the app's own network the core makes
    /// itself (`<app>-net`, label `cloudos.app`; a Store app's project is its name, so the same set applies). A network
    /// of no project (`bridge`, the core's shared ones) — only `All` sees it.
    fn sees_network(&self, labels: Option<&Value>) -> bool {
        self.sees(labels) || self.sees_project(labels.and_then(|l| l.get(APP_LABEL)).and_then(Value::as_str))
    }
}

/// What one app's view did since the core started (for the owner: "what it sees in Docker").
#[allow(dead_code)] // read at the install
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ViewCounters {
    pub app: String,
    /// The socket is open now; false after `close` (the numbers stay until the core restarts).
    pub listening: bool,
    /// Requests answered on behalf of Docker (including Docker's own errors).
    pub served: u64,
    /// Requests refused by the view: not served, outside the view, over a limit.
    pub refused: u64,
    /// The last refused request: method and path, never the query.
    pub last_refused: Option<String>,
}

// ---------------------------------------------------------------------------------------------------------------------
// Routing: which requests are served at all

/// A request the view serves. References are as the client wrote them (checked to be one plain segment); a container
/// reference is resolved by Docker during the scope check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Ping,
    Version,
    Info,
    ContainerList,
    ContainerInspect(String),
    ContainerLogs(String),
    ContainerStats(String),
    Events,
    ImageList,
    ImageInspect(String),
    NetworkList,
    NetworkInspect(String),
    VolumeList,
    VolumeInspect(String),
}

/// What `route` decided about a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Routed {
    /// Served: the route, the client's API-version prefix (`v1.47`) to forward, and the query cut to the parameters this
    /// route knows (decoded; encoded again when forwarded).
    Serve { route: Route, version: Option<String>, query: Vec<(String, String)>, head: bool },
    /// Refused before anything is forwarded: 403 (not served) or 400 (not a plain request); the reason goes to the client.
    Refuse { status: u16, reason: &'static str },
}

/// The routing decision for a request line. The default is refusal: only the routes listed here are served, matched
/// segment by segment on a path that has no escapes, no empty, `.` or `..` segments and nothing a Docker client never
/// sends — so that the daemon behind cannot read the path differently (Go decodes `%2F`, gorilla/mux cleans `..`).
pub(crate) fn route(method: &str, path_and_query: &str) -> Routed {
    let refuse = |status, reason| Routed::Refuse { status, reason };
    let head = match method {
        "GET" => false,
        "HEAD" => true,
        _ => return refuse(403, "the Docker view of this app is read-only: only GET and HEAD are served"),
    };
    let (path, query) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
    if path.len() > MAX_PATH || query.len() > MAX_QUERY {
        return refuse(400, "the request path is too long");
    }
    if !path.starts_with('/') || !path.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-:@/".contains(&b)) {
        return refuse(400, "the path is not plain: escapes and unusual characters are not served");
    }
    let segs: Vec<&str> = path[1..].split('/').collect();
    if segs.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
        return refuse(400, "the path is not plain: empty, '.' and '..' segments are not served");
    }
    let (version, rest) = match segs.split_first() {
        Some((v, rest)) if is_api_version(v) => (Some(v.to_string()), rest),
        _ => (None, &segs[..]),
    };
    let found = match rest {
        ["_ping"] => Ok(Route::Ping),
        ["version"] => Ok(Route::Version),
        ["info"] => Ok(Route::Info),
        ["containers", "json"] => Ok(Route::ContainerList),
        ["containers", r, "json"] => object_ref(r).map(Route::ContainerInspect),
        ["containers", r, "logs"] => object_ref(r).map(Route::ContainerLogs),
        ["containers", r, "stats"] => object_ref(r).map(Route::ContainerStats),
        ["events"] => Ok(Route::Events),
        ["images", "json"] => Ok(Route::ImageList),
        // Docker's route is `/images/{name:.*}/json`: a name with a registry or a namespace has slashes in it
        ["images", name @ .., "json"] if !name.is_empty() => image_ref(name).map(Route::ImageInspect),
        ["networks"] => Ok(Route::NetworkList),
        ["networks", r] => object_ref(r).map(Route::NetworkInspect),
        ["volumes"] => Ok(Route::VolumeList),
        ["volumes", r] => object_ref(r).map(Route::VolumeInspect),
        _ => return refuse(403, "not served by the Docker view of this app (it shows containers, their logs and stats, events, images, networks and volumes, read-only)"),
    };
    let route = match found {
        Ok(r) => r,
        Err(reason) => return refuse(400, reason),
    };
    if head && route != Route::Ping {
        // `HEAD /containers/{id}/archive` is a file stat in a header; nothing but the version probe needs HEAD
        return refuse(403, "HEAD is served for /_ping only");
    }
    match parse_query(query, query_keys(&route)).and_then(|q| clean_filters(q, filter_keys(&route))) {
        Ok(query) => Routed::Serve { route, version, query, head },
        Err(reason) => refuse(400, reason),
    }
}

/// `v1.47`: the API-version prefix Docker accepts.
fn is_api_version(s: &str) -> bool {
    let Some((major, minor)) = s.strip_prefix('v').and_then(|v| v.split_once('.')) else { return false };
    (1..=2).contains(&major.len()) && (1..=3).contains(&minor.len()) && major.bytes().chain(minor.bytes()).all(|b| b.is_ascii_digit())
}

/// A container, network or volume reference: a name or an id (or an id prefix), one segment. Colons and `@` are for
/// images only.
fn object_ref(r: &str) -> std::result::Result<String, &'static str> {
    let ok = r.len() <= MAX_REF && r.starts_with(|c: char| c.is_ascii_alphanumeric()) && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    if ok { Ok(r.to_string()) } else { Err("not a container, network or volume name or id") }
}

/// An image reference: `nginx`, `nginx:1.27`, `ghcr.io/owner/app:tag`, `app@sha256:…`, `sha256:…`.
fn image_ref(segs: &[&str]) -> std::result::Result<String, &'static str> {
    let ok = segs.len() <= 8
        && segs.iter().all(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-:@".contains(&b)));
    let name = segs.join("/");
    if ok && name.len() <= MAX_IMAGE_REF { Ok(name) } else { Err("not an image reference") }
}

/// Query parameters a route forwards; everything else is dropped. Left out on purpose:
/// - `details` of logs: it adds the attributes the log driver was told to attach — values of environment variables and
///   labels;
/// - `before`/`since` of the container list (the legacy parameters): the daemon resolves them as a container id or name
///   itself and fails the whole list with "No such container" — 200 or 404 would tell whether a hidden container exists;
/// - `manifests` of images: each manifest's `ImageData.Containers` lists the ids of every container using the image.
fn query_keys(route: &Route) -> &'static [&'static str] {
    match route {
        Route::Ping | Route::Version | Route::Info | Route::VolumeInspect(_) => &[],
        Route::ContainerList => &["all", "limit", "size", "filters"],
        Route::ContainerInspect(_) => &["size"],
        Route::ContainerLogs(_) => &["follow", "stdout", "stderr", "since", "until", "timestamps", "tail"],
        Route::ContainerStats(_) => &["stream", "one-shot"],
        Route::Events => &["since", "until", "filters"],
        Route::ImageList => &["all", "filters", "shared-size", "digests"],
        Route::ImageInspect(_) => &["platform"],
        Route::NetworkList | Route::VolumeList => &["filters"],
        Route::NetworkInspect(_) => &["verbose", "scope"],
    }
}

/// `filters` keys a route forwards. Only keys the daemon uses to *match* what it lists — against the object's own
/// fields — so that the answer is the same list cut by the view whether a reference names something hidden or nothing
/// at all. Left out because the daemon *resolves* their value itself and fails the list when it is not there (an oracle
/// of what exists outside the view): `before`/`since` of containers (a container id or name, moby `idOrNameFilter`) and
/// of images (an image reference), and `ancestor` of containers (an image looked up, its descendants walked).
fn filter_keys(route: &Route) -> &'static [&'static str] {
    match route {
        Route::ContainerList => &["exited", "expose", "health", "id", "is-task", "isolation", "label", "name", "network", "publish", "status", "volume"],
        Route::ImageList => &["dangling", "label", "reference", "until"],
        Route::NetworkList => &["dangling", "driver", "id", "label", "name", "scope", "type"],
        Route::VolumeList => &["dangling", "driver", "label", "name"],
        Route::Events => &["container", "event", "image", "label", "type"],
        _ => &[],
    }
}

/// The query with its `filters` rewritten by `canon_filters`; only the first `filters` counts (the daemon reads the
/// first one too), an empty result is not sent at all.
fn clean_filters(q: Vec<(String, String)>, keep: &[&str]) -> std::result::Result<Vec<(String, String)>, &'static str> {
    let mut out = Vec::with_capacity(q.len());
    let mut seen = false;
    for (k, v) in q {
        if k != "filters" {
            out.push((k, v));
        } else if !seen {
            seen = true;
            if let Some(f) = canon_filters(&v, keep)? {
                out.push((k, f));
            }
        }
    }
    Ok(out)
}

/// Docker's `filters` JSON (`{"key": {"value": true}}`, or the legacy `{"key": ["value"]}`) rebuilt from the keys in
/// `keep`, in the first form, by the view: what the daemon parses is ours. Anything that is not that shape, or a value
/// with a control character, refuses the request.
pub(crate) fn canon_filters(raw: &str, keep: &[&str]) -> std::result::Result<Option<String>, &'static str> {
    const BAD: &str = "the filters are not Docker's filter JSON";
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(raw) else { return Err(BAD) };
    // sorted keys and values: the same filters are always the same bytes, whatever order the client wrote
    let mut out: std::collections::BTreeMap<String, BTreeSet<String>> = Default::default();
    for (k, vals) in m {
        let values: Option<Vec<String>> = match vals {
            Value::Array(a) => a.into_iter().map(|x| x.as_str().map(str::to_string)).collect(),
            Value::Object(o) => o.into_iter().map(|(s, b)| b.is_boolean().then_some(s)).collect(),
            _ => None,
        };
        let values = values.ok_or(BAD)?;
        if values.iter().any(|s| s.chars().any(char::is_control)) {
            return Err(BAD);
        }
        if keep.contains(&k.as_str()) && !values.is_empty() {
            out.entry(k).or_default().extend(values);
        }
    }
    let json: Map<String, Value> = out.into_iter().map(|(k, vals)| (k, Value::Object(vals.into_iter().map(|s| (s, Value::Bool(true))).collect()))).collect();
    Ok((!json.is_empty()).then(|| Value::Object(json).to_string()))
}

/// The query as Go's `ParseQuery` reads it (`+` is a space), cut to `keep`. A broken escape, bytes no client sends or
/// a control character after decoding refuse the request: what is forwarded is encoded again by us, so the daemon cannot
/// read it differently.
pub(crate) fn parse_query(q: &str, keep: &[&str]) -> std::result::Result<Vec<(String, String)>, &'static str> {
    if !q.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("the query has characters a Docker client never sends");
    }
    let mut out = Vec::new();
    for pair in q.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (form_decode(k)?, form_decode(v)?);
        if keep.contains(&k.as_str()) {
            out.push((k, v));
        }
    }
    Ok(out)
}

/// One `application/x-www-form-urlencoded` component, strictly: `%` must be followed by two hex digits.
fn form_decode(s: &str) -> std::result::Result<String, &'static str> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = |c: u8| (c as char).to_digit(16);
                let (Some(h), Some(l)) = (b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c))) else { return Err("a broken escape in the query") };
                out.push((h * 16 + l) as u8);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    let s = String::from_utf8(out).map_err(|_| "the query is not UTF-8")?;
    if s.chars().any(char::is_control) {
        return Err("control characters in the query");
    }
    Ok(s)
}

/// The query encoded again for the daemon.
fn encode_query(q: &[(String, String)]) -> String {
    q.iter().map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v))).collect::<Vec<_>>().join("&")
}

/// The request target sent to the daemon: the client's version prefix, a path built by us, the cut query.
fn target(version: Option<&str>, path: &str, query: &[(String, String)]) -> String {
    let mut t = version.map(|v| format!("/{v}")).unwrap_or_default();
    t.push_str(path);
    let q = encode_query(query);
    if !q.is_empty() {
        t.push('?');
        t.push_str(&q);
    }
    t
}

/// `limit` of a container list counts the containers Docker was asked about; the view cuts the list afterwards, so the
/// limit is taken out and applied to what the app sees. A positive limit implies `all` (Docker's own rule).
fn take_limit(mut q: Vec<(String, String)>) -> (Vec<(String, String)>, Option<usize>) {
    let limit = q.iter().find(|(k, _)| k == "limit").and_then(|(_, v)| v.trim().parse::<i64>().ok()).filter(|n| *n > 0).map(|n| n as usize);
    q.retain(|(k, _)| k != "limit");
    if limit.is_some() {
        q.retain(|(k, _)| k != "all");
        q.push(("all".into(), "1".into()));
    }
    (q, limit)
}

// ---------------------------------------------------------------------------------------------------------------------
// Rewriting answers: what is removed and why

/// An answer that had to be rewritten was not what Docker sends: the whole answer is dropped (502).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Shape(pub &'static str);

/// Replace the value at a JSON pointer, if it is there (an absent field stays absent: the shape of older API versions).
fn replace(v: &mut Value, pointer: &str, with: Value) {
    if let Some(x) = v.pointer_mut(pointer) {
        *x = with;
    }
}

/// Remove the field at a JSON pointer, if it is there.
fn remove(v: &mut Value, pointer: &str) {
    let Some((parent, key)) = pointer.rsplit_once('/') else { return };
    let parent = if parent.is_empty() { Some(v) } else { v.pointer_mut(parent) };
    if let Some(Value::Object(m)) = parent {
        m.remove(key);
    }
}

/// Apply `f` to every element of the array at a JSON pointer.
fn each(v: &mut Value, pointer: &str, f: impl FnMut(&mut Value)) {
    if let Some(Value::Array(a)) = v.pointer_mut(pointer) {
        a.iter_mut().for_each(f);
    }
}

/// A full container id: 64 lowercase hex digits. The id a forwarded request is built with comes from the daemon's
/// answer and is checked all the same — nothing but this shape goes into a path.
fn full_id(v: &Value) -> Option<&str> { v.get("Id").and_then(Value::as_str).filter(|id| is_full_id(id)) }

fn is_full_id(id: &str) -> bool { id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }

/// Compose labels whose values are host paths (the stack's directory and files, its `.env`): not secrets, but they show
/// the host's layout and, under a home directory, the owner's user name.
const HOST_PATH_LABELS: [&str; 3] = ["com.docker.compose.project.working_dir", "com.docker.compose.project.config_files", "com.docker.compose.project.environment_file"];

/// Whether a label (or annotation) key names a credential. Labels are kept — Dozzle groups by them, dashboards discover
/// services by them — but some apps take credentials as labels (`homepage.widget.key`, `…basicauth.users`), and every
/// container's labels go to every app that sees it.
fn credential_key(key: &str) -> bool {
    const PARTS: [&str; 14] = ["password", "passwd", "passphrase", "secret", "token", "apikey", "api_key", "api-key", "credential", "basicauth", "digestauth", "privatekey", "private_key", "private-key"];
    const LAST: [&str; 5] = ["key", "pass", "pwd", "auth", "cookie"];
    let k = key.to_ascii_lowercase();
    PARTS.iter().any(|p| k.contains(p)) || k.rsplit(['.', '_', '-', '/']).next().is_some_and(|w| LAST.contains(&w))
}

/// Whether a value holds a URL with a password in it (`https://user:pass@host`).
fn has_url_password(s: &str) -> bool {
    s.match_indices("://").any(|(i, _)| {
        let authority = s[i + 3..].split(['/', '?', '#', ' ']).next().unwrap_or("");
        authority.rsplit_once('@').is_some_and(|(userinfo, _)| userinfo.contains(':'))
    })
}

/// A label map with the values of credential-named keys, host-path compose labels and URLs with passwords blanked. Keys
/// stay (a client that looks for a key still finds it).
pub(crate) fn redact_labels(labels: &mut Value) {
    if let Value::Object(m) = labels {
        for (k, v) in m.iter_mut() {
            if credential_key(k) || HOST_PATH_LABELS.contains(&k.as_str()) || v.as_str().is_some_and(has_url_password) {
                *v = Value::String(String::new());
            }
        }
    }
}

/// The container config (of a container or an image): the command line and the environment are where secrets live.
fn redact_config(v: &mut Value, at: &str) {
    replace(v, &format!("{at}/Env"), json!([]));
    replace(v, &format!("{at}/Cmd"), Value::Null);
    replace(v, &format!("{at}/Entrypoint"), Value::Null);
    replace(v, &format!("{at}/OnBuild"), Value::Null);
    // the test is a command line (`curl -u admin:…`)
    remove(v, &format!("{at}/Healthcheck"));
    if let Some(l) = v.pointer_mut(&format!("{at}/Labels")) {
        redact_labels(l);
    }
}

/// A mount of `HostConfig.Mounts`: a bind's source is a host path.
fn hide_mount_source(m: &mut Value) {
    let bind = m.get("Type").and_then(Value::as_str) == Some("bind") || m.get("Source").and_then(Value::as_str).is_some_and(|s| s.starts_with('/'));
    if bind {
        replace(m, "/Source", json!(""));
    }
}

/// A `HostConfig.Binds` entry `src:dst[:opts]` with a host path for `src` shown as `:dst[:opts]`; a named volume
/// (`data:/data`) and an anonymous one (`/data`, a path in the container) stay.
fn hide_bind_source(b: &str) -> String {
    match b.split_once(':') {
        Some((src, rest)) if src.starts_with('/') => format!(":{rest}"),
        _ => b.to_string(),
    }
}

/// Container inspect, rewritten: a denylist over a big object — the known carriers of secrets are removed, everything a
/// monitor reads (state, health status, image, labels, networks, limits) stays.
pub(crate) fn redact_container_inspect(c: &mut Value) -> std::result::Result<(), Shape> {
    let id = full_id(c).ok_or(Shape("a container inspect without a full Id"))?.to_string();
    // `Path` + `Args` are the command line again (the entrypoint or the command, then the rest of it)
    replace(c, "/Path", json!(""));
    replace(c, "/Args", json!([]));
    // ids of exec sessions lead to their command lines (`/exec/{id}/json`)
    replace(c, "/ExecIDs", Value::Null);
    // host file paths: the daemon's directory on the host
    for p in ["/LogPath", "/ResolvConfPath", "/HostnamePath", "/HostsPath", "/HostConfig/ContainerIDFile", "/NetworkSettings/SandboxKey"] {
        replace(c, p, json!(""));
    }
    redact_config(c, "/Config");
    // with `network_mode: host` (45 apps of the catalog) the container's host name is the host's; a monitor needs none
    replace(c, "/Config/Hostname", json!(id[..12]));
    replace(c, "/Config/Domainname", json!(""));
    // the output of health checks: whatever the check printed
    replace(c, "/State/Health/Log", json!([]));
    // why the last start failed: a failed mount of a CIFS/NFS volume quotes its options (`data: username=…,password=…`)
    if c.pointer("/State/Error").and_then(Value::as_str).is_some_and(|e| !e.is_empty()) {
        replace(c, "/State/Error", json!(STATE_ERROR));
    }
    // log driver options: loki-url with basic auth, splunk-token, fluentd/syslog addresses, the names in `env`/`labels`
    replace(c, "/HostConfig/LogConfig/Config", json!({}));
    each(c, "/HostConfig/Mounts", |m| {
        // volume driver options: CIFS/NFS `o: username=…,password=…`
        replace(m, "/VolumeOptions/DriverConfig/Options", json!({}));
        hide_mount_source(m);
    });
    if let Some(Value::Array(binds)) = c.pointer_mut("/HostConfig/Binds") {
        for b in binds.iter_mut() {
            if let Some(s) = b.as_str() {
                *b = json!(hide_bind_source(s));
            }
        }
    }
    if let Some(a) = c.pointer_mut("/HostConfig/Annotations") {
        redact_labels(a);
    }
    // the layers' directories on the host
    replace(c, "/GraphDriver/Data", json!({}));
    each(c, "/Mounts", |m| replace(m, "/Source", json!("")));
    Ok(())
}

/// One item of `/containers/json`: the command line is blanked (`Command`), labels and mounts as in inspect.
pub(crate) fn redact_container_summary(c: &mut Value) -> std::result::Result<(), Shape> {
    full_id(c).ok_or(Shape("a container list item without a full Id"))?;
    replace(c, "/Command", json!(""));
    if let Some(l) = c.pointer_mut("/Labels") {
        redact_labels(l);
    }
    if let Some(a) = c.pointer_mut("/HostConfig/Annotations") {
        redact_labels(a);
    }
    each(c, "/Mounts", |m| replace(m, "/Source", json!("")));
    Ok(())
}

/// `/containers/json`: only containers in the view, each rewritten. Any item that is not a container makes the whole
/// answer unknown.
pub(crate) fn filter_containers(list: &mut Value, allowed: &Allowed) -> std::result::Result<(), Shape> {
    let Value::Array(items) = list else { return Err(Shape("a container list that is not an array")) };
    if items.iter().any(|c| full_id(c).is_none()) {
        return Err(Shape("a container list item without a full Id"));
    }
    items.retain(|c| allowed.sees(c.get("Labels")));
    items.iter_mut().try_for_each(redact_container_summary)
}

/// What an app sees of the host, read from one container list (`all=1`): the ids of the containers in the view, the
/// images they run (an image is in the view only through a container that is), and the counters `/info` hands out.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Visible {
    pub(crate) containers: HashSet<String>,
    pub(crate) images: HashSet<String>,
    total: u64,
    running: u64,
    paused: u64,
}

pub(crate) fn visible_from(list: &Value, allowed: &Allowed) -> std::result::Result<Visible, Shape> {
    let Value::Array(items) = list else { return Err(Shape("a container list that is not an array")) };
    let mut v = Visible::default();
    for c in items.iter().filter(|c| allowed.sees(c.get("Labels"))) {
        v.total += 1;
        match c.get("State").and_then(Value::as_str) {
            Some("running") => v.running += 1,
            Some("paused") => v.paused += 1,
            _ => {}
        }
        if let Some(id) = full_id(c) {
            v.containers.insert(id.to_string());
        }
        if let Some(image) = c.get("ImageID").and_then(Value::as_str).filter(|i| !i.is_empty()) {
            v.images.insert(image.to_string());
        }
    }
    Ok(v)
}

/// `/info` keys handed out: what describes the engine and the machine's size. Everything else is dropped — proxies with
/// their credentials (`HttpProxy`…), `RegistryConfig` (private mirrors), daemon `Labels`, `Swarm` (node and manager
/// addresses), `Plugins`, `Runtimes` (paths), `DockerRootDir`, `Warnings` (they name what is exposed), `DriverStatus`,
/// `GenericResources`, `SecurityOptions`, `CDISpecDirs` and whatever a newer daemon adds.
const INFO_KEEP: [&str; 25] = [
    "NCPU", "MemTotal", "ServerVersion", "OperatingSystem", "OSType", "OSVersion", "Architecture", "KernelVersion", "Driver", "CgroupVersion", "CgroupDriver", "Images",
    "SystemTime", "LoggingDriver", "MemoryLimit", "SwapLimit", "CpuCfsPeriod", "CpuCfsQuota", "CPUShares", "CPUSet", "PidsLimit", "OomKillDisable", "ExperimentalBuild", "DefaultRuntime", "Isolation",
];

/// `/info`, rebuilt from an allowlist; the id and the host name are constants, the container counters are recomputed
/// for what the app sees, and so is `Images` unless it sees everything (the count of the host's images would say how
/// much is installed beside it).
pub(crate) fn filter_info(info: &Value, seen: &Visible, allowed: &Allowed) -> std::result::Result<Value, Shape> {
    let Value::Object(src) = info else { return Err(Shape("/info that is not an object")) };
    let mut out = Map::new();
    for k in INFO_KEEP {
        if let Some(v) = src.get(k) {
            out.insert(k.to_string(), v.clone());
        }
    }
    out.insert("ID".into(), json!(INFO_ID));
    out.insert("Name".into(), json!(INFO_NAME));
    out.insert("Containers".into(), json!(seen.total));
    out.insert("ContainersRunning".into(), json!(seen.running));
    out.insert("ContainersPaused".into(), json!(seen.paused));
    out.insert("ContainersStopped".into(), json!(seen.total.saturating_sub(seen.running + seen.paused)));
    if *allowed != Allowed::All {
        out.insert("Images".into(), json!(seen.images.len()));
    }
    Ok(Value::Object(out))
}

/// Image inspect: the image's own config carries `ENV`/`CMD`/`ENTRYPOINT`/`HEALTHCHECK`/`ONBUILD` of its Dockerfile (a
/// locally built image may have a secret there); `ContainerConfig` (older APIs) is the config of the build container.
pub(crate) fn redact_image_inspect(i: &mut Value) -> std::result::Result<(), Shape> {
    if i.get("Id").and_then(Value::as_str).is_none() {
        return Err(Shape("an image inspect without an Id"));
    }
    redact_config(i, "/Config");
    replace(i, "/ContainerConfig", Value::Null);
    replace(i, "/GraphDriver/Data", json!({}));
    // the container the image was committed from (older APIs) — possibly one the app may not see
    replace(i, "/Container", json!(""));
    hide_manifest_containers(i);
    Ok(())
}

/// `Manifests[].ImageData.Containers` (containerd image store, `manifests=1`): the ids of every container that uses the
/// image, hidden ones included. The view does not ask for manifests; should a daemon send them anyway, the ids go.
fn hide_manifest_containers(i: &mut Value) {
    each(i, "/Manifests", |m| remove(m, "/ImageData/Containers"));
}

/// `/images/json`: only images a container in the view runs (`visible` — their ids; None for `Allowed::All`), labels
/// rewritten. The list of every image would tell the app what else is installed.
pub(crate) fn filter_images(list: &mut Value, visible: Option<&HashSet<String>>) -> std::result::Result<(), Shape> {
    let Value::Array(items) = list else { return Err(Shape("an image list that is not an array")) };
    if items.iter().any(|i| i.get("Id").and_then(Value::as_str).is_none()) {
        return Err(Shape("an image list item without an Id"));
    }
    if let Some(visible) = visible {
        items.retain(|i| i.get("Id").and_then(Value::as_str).is_some_and(|id| visible.contains(id)));
    }
    for i in items.iter_mut() {
        if let Some(l) = i.pointer_mut("/Labels") {
            redact_labels(l);
        }
        // how many containers on the host use the image: not for an app that does not see them all; -1 is Docker's
        // own "not counted"
        if visible.is_some() {
            replace(i, "/Containers", json!(-1));
        }
        hide_manifest_containers(i);
    }
    Ok(())
}

/// `/networks`: only networks of an allowed project (`Allowed::sees_network`), each rewritten by `redact_network`.
pub(crate) fn filter_networks(list: &mut Value, allowed: &Allowed, visible: Option<&HashSet<String>>) -> std::result::Result<(), Shape> {
    let Value::Array(items) = list else { return Err(Shape("a network list that is not an array")) };
    if items.iter().any(|n| n.get("Id").and_then(Value::as_str).is_none()) {
        return Err(Shape("a network without an Id"));
    }
    items.retain(|n| allowed.sees_network(n.get("Labels")));
    items.iter_mut().try_for_each(|n| redact_network(n, visible))
}

/// A network (list item or inspect): its `Containers` cut to the containers in the view (`visible` — None for
/// `Allowed::All`). Swarm's `Peers` (node names = host names, addresses) and `Services` go.
pub(crate) fn redact_network(n: &mut Value, visible: Option<&HashSet<String>>) -> std::result::Result<(), Shape> {
    if n.get("Id").and_then(Value::as_str).is_none() {
        return Err(Shape("a network without an Id"));
    }
    if let (Some(Value::Object(members)), Some(visible)) = (n.get_mut("Containers"), visible) {
        members.retain(|id, _| visible.contains(id));
    }
    remove(n, "/Peers");
    remove(n, "/Services");
    if let Some(l) = n.pointer_mut("/Labels") {
        redact_labels(l);
    }
    Ok(())
}

/// A volume: driver options blanked (CIFS/NFS credentials), driver `Status` and swarm's `ClusterVolume` (its spec names
/// secrets) dropped, the host path of its data blanked.
pub(crate) fn redact_volume(v: &mut Value) -> std::result::Result<(), Shape> {
    if v.get("Name").and_then(Value::as_str).is_none() {
        return Err(Shape("a volume without a Name"));
    }
    replace(v, "/Options", json!({}));
    replace(v, "/Mountpoint", json!(""));
    remove(v, "/Status");
    remove(v, "/ClusterVolume");
    // `RefCount`: how many containers on the host use the volume, hidden ones included
    remove(v, "/UsageData");
    if let Some(l) = v.pointer_mut("/Labels") {
        redact_labels(l);
    }
    Ok(())
}

/// `/volumes`: only volumes in the view (by their compose project label), each rewritten; `Warnings` dropped.
pub(crate) fn filter_volumes(list: &mut Value, allowed: &Allowed) -> std::result::Result<(), Shape> {
    let Value::Object(o) = list else { return Err(Shape("a volume list that is not an object")) };
    match o.get_mut("Volumes") {
        Some(Value::Array(items)) => {
            if items.iter().any(|v| v.get("Name").and_then(Value::as_str).is_none()) {
                return Err(Shape("a volume without a Name"));
            }
            items.retain(|v| allowed.sees(v.get("Labels")));
            items.iter_mut().try_for_each(redact_volume)?;
        }
        Some(Value::Null) | None => {}
        Some(_) => return Err(Shape("a volume list whose Volumes is not an array")),
    }
    if o.contains_key("Warnings") {
        o.insert("Warnings".into(), json!([]));
    }
    Ok(())
}

/// Container actions an event may carry. Never `exec_*` (the action text is the command line), `attach`, `top`,
/// `export`, `archive-path`, `copy`, `commit`, `resize`…
fn event_action_allowed(a: &str) -> bool {
    matches!(
        a,
        "create" | "start" | "stop" | "die" | "destroy" | "restart" | "pause" | "unpause" | "kill" | "oom" | "rename" | "update"
            | "health_status" | "health_status: healthy" | "health_status: unhealthy" | "health_status: starting"
    )
}

/// One line of `/events`: Some(the line to send, newline included) for a container event in the view with an allowed
/// action, rebuilt from known fields with its attributes (the container's labels) rewritten; None for everything else,
/// a line that does not parse included.
pub(crate) fn filter_event(line: &[u8], allowed: &Allowed) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let o = v.as_object()?;
    if o.get("Type")?.as_str()? != "container" {
        return None;
    }
    let action = o.get("Action")?.as_str()?;
    if !event_action_allowed(action) {
        return None;
    }
    let actor = o.get("Actor")?.as_object()?;
    let id = actor.get("ID")?.as_str().filter(|id| is_full_id(id))?;
    let mut attrs = match actor.get("Attributes") {
        Some(a @ Value::Object(_)) => a.clone(),
        None | Some(Value::Null) => json!({}),
        Some(_) => return None,
    };
    if !allowed.sees(Some(&attrs)) {
        return None;
    }
    redact_labels(&mut attrs);
    let mut out = Map::new();
    out.insert("Type".into(), json!("container"));
    out.insert("Action".into(), json!(action));
    out.insert("Actor".into(), json!({ "ID": id, "Attributes": attrs }));
    if let Some(scope) = o.get("scope").and_then(Value::as_str).filter(|s| matches!(*s, "local" | "swarm")) {
        out.insert("scope".into(), json!(scope));
    }
    for k in ["time", "timeNano"] {
        if let Some(x) = o.get(k).filter(|x| x.is_number()) {
            out.insert(k.into(), x.clone());
        }
    }
    // the fields of older API versions, filled from the checked ones
    if o.contains_key("status") {
        out.insert("status".into(), json!(action));
    }
    if o.contains_key("id") {
        out.insert("id".into(), json!(id));
    }
    if let Some(from) = o.get("from").and_then(Value::as_str) {
        out.insert("from".into(), json!(from));
    }
    let mut bytes = serde_json::to_vec(&Value::Object(out)).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

// ---------------------------------------------------------------------------------------------------------------------
// The views

/// How much one app may take, and how long anything may wait.
#[derive(Debug, Clone)]
struct Limits {
    /// Open connections of one app; one more is closed at once.
    conns: usize,
    /// Open streams (logs, stats, events) of one app; one more is answered 429.
    streams: usize,
    /// A non-streaming request from its head to the last byte of the answer read from the daemon; for a stream — until
    /// the daemon's answer head.
    request_timeout: Duration,
    /// Connecting to the daemon's socket: a daemon that is down is a 502 at once, a stuck one after this.
    connect_timeout: Duration,
    /// A request head must come in this long after the connection opened or the previous answer ended (slow or idle
    /// clients are let go).
    header_timeout: Duration,
    /// A client that stops reading is let go after this long without progress.
    write_stall: Duration,
    /// An answer that has to be rewritten may be this large.
    body_cap: usize,
    /// An error answer of the daemon, `/_ping` and `/version` may be this large.
    small_cap: usize,
    /// One line of `/events` may be this long.
    line_cap: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            conns: 64,
            streams: 16,
            request_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(3),
            header_timeout: Duration::from_secs(30),
            write_stall: Duration::from_secs(30),
            body_cap: 16 << 20,
            small_cap: 64 << 10,
            line_cap: 1 << 20,
        }
    }
}

/// The per-app Docker views (one unix socket each) in front of the daemon's socket.
#[allow(dead_code)] // wired into install/remove/start
#[derive(Clone)]
pub struct DockerViews {
    inner: Arc<Inner>,
}

struct Inner {
    conf: Arc<Conf>,
    base_dir: PathBuf,
    apps: Mutex<HashMap<String, Arc<AppState>>>,
    /// One `open`/`close` at a time.
    ops: tokio::sync::Mutex<()>,
}

/// What every connection needs: where the daemon is and the limits.
struct Conf {
    upstream: PathBuf,
    limits: Limits,
}

struct AppState {
    name: String,
    /// What the app may see now; requests read it when they start, open streams follow its changes.
    allowed: watch::Sender<Arc<Allowed>>,
    stats: Mutex<Stats>,
    conns: Arc<Semaphore>,
    streams: Arc<Semaphore>,
    listener: Mutex<Option<Listening>>,
}

#[derive(Default)]
struct Stats {
    served: u64,
    refused: u64,
    last_refused: Option<String>,
    last_warn: Option<Instant>,
}

/// A listening socket: its accept loop, the way to stop it, and the socket file it made (device, inode).
struct Listening {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    socket: (u64, u64),
}

/// A lock that a panic elsewhere does not turn into a panic here.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

impl AppState {
    fn new(name: &str, limits: &Limits) -> Self {
        Self {
            name: name.to_string(),
            allowed: watch::channel(Arc::new(Allowed::Projects(BTreeSet::new()))).0,
            stats: Mutex::default(),
            conns: Arc::new(Semaphore::new(limits.conns)),
            streams: Arc::new(Semaphore::new(limits.streams)),
            listener: Mutex::new(None),
        }
    }

    fn served(&self) { lock(&self.stats).served += 1; }

    /// A refusal: counted, remembered (method and path only) and told in the log not more often than once a minute.
    fn refuse(&self, what: &str, reason: &str) {
        let mut s = lock(&self.stats);
        s.refused += 1;
        s.last_refused = Some(what.to_string());
        if s.last_warn.is_none_or(|t| t.elapsed() >= WARN_EVERY) {
            s.last_warn = Some(Instant::now());
            tracing::warn!("Docker access of app {}: refused “{what}” ({reason}); refusals in all: {}", self.name, s.refused);
        }
    }

    fn listening(&self) -> bool { lock(&self.listener).as_ref().is_some_and(|l| !l.task.is_finished()) }
}

/// The directory name of an app: the name itself when it is a valid app name; anything else becomes one harmless segment
/// (no `/`, never `.` or `..`, never a valid app name), so that no input points outside `base_dir`. `open` refuses such
/// names anyway.
fn dir_name(app: &str) -> String {
    if crate::service::validate_name(app).is_ok() {
        return app.to_string();
    }
    let s: String = app.chars().take(48).map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' { c } else { '_' }).collect();
    if s.is_empty() || !s.contains('_') { format!("_{s}") } else { s }
}

/// Remove whatever sits at `p` (a stale socket, a file, a link — not followed — or a directory a container made there).
fn clear(p: &Path) -> Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p).with_context(|| said!("{}: could not remove the directory", p.display())),
        Ok(_) => std::fs::remove_file(p).with_context(|| said!("{}: could not remove the former file", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("{}", p.display())),
    }
}

/// The app's socket `<base>/<app>/docker.sock`, mode 0666 in a 0755 directory. The directory is only ever created, never
/// removed: a running container holds a bind mount of it and sees a socket made anew after a core restart. The socket is
/// bound and given its mode in a staging directory next to it that no container sees, then renamed into place: the
/// app's directory may be writable from inside its container, and a path there must never be followed (a chmod through
/// a link planted in place of the socket would change a file of the host).
fn bind_socket(base: &Path, app: &str) -> Result<(UnixListener, (u64, u64))> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    std::fs::create_dir_all(base).with_context(|| said!("{}: could not create the directory", base.display()))?;
    let dir = base.join(app);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => bail!(said!("{}: this is not a directory", dir.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&dir).with_context(|| said!("{}: could not create the directory", dir.display()))?,
        Err(e) => return Err(e).with_context(|| format!("{}", dir.display())),
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))?;
    let stage = base.join(format!(".bind-{app}"));
    clear(&stage)?;
    std::fs::create_dir(&stage)?;
    std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700))?;
    let staged = stage.join(DockerViews::SOCKET_NAME);
    let listener = UnixListener::bind(&staged).with_context(|| said!("{}: could not open the socket", staged.display()))?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o666))?;
    let made = std::fs::symlink_metadata(&staged).map(|m| (m.dev(), m.ino()))?;
    let socket = dir.join(DockerViews::SOCKET_NAME);
    clear(&socket)?;
    std::fs::rename(&staged, &socket).with_context(|| said!("{}: could not put the socket in place", socket.display()))?;
    let _ = std::fs::remove_dir(&stage);
    Ok((listener, made))
}

/// Stop an accept loop and wait until its connections (and with them their streams) are gone.
async fn stop(l: Listening) {
    let _ = l.stop.send(());
    let _ = l.task.await;
}

#[allow(dead_code)] // called at install/remove/start
impl DockerViews {
    pub const SOCKET_NAME: &'static str = "docker.sock";

    /// `upstream` — the daemon's socket; `base_dir` — where the per-app directories are made.
    pub fn new(upstream: PathBuf, base_dir: PathBuf) -> Self { Self::with_limits(upstream, base_dir, Limits::default()) }

    fn with_limits(upstream: PathBuf, base_dir: PathBuf, limits: Limits) -> Self {
        Self { inner: Arc::new(Inner { conf: Arc::new(Conf { upstream, limits }), base_dir, apps: Mutex::default(), ops: tokio::sync::Mutex::new(()) }) }
    }

    /// `<base_dir>/<app>`: the directory bind-mounted into the app. Always a direct child of `base_dir`, whatever `app` is.
    pub fn dir(&self, app: &str) -> PathBuf { self.inner.base_dir.join(dir_name(app)) }

    /// Start the app's view, or only change what it may see when it is open (clients stay connected; open streams of
    /// what is no longer seen end). A stale socket file of a previous run is replaced.
    pub async fn open(&self, app: &str, allowed: Allowed) -> Result<()> {
        crate::service::validate_name(app)?;
        let _one = self.inner.ops.lock().await;
        let state = lock(&self.inner.apps).entry(app.to_string()).or_insert_with(|| Arc::new(AppState::new(app, &self.inner.conf.limits))).clone();
        state.allowed.send_replace(Arc::new(allowed));
        let socket = self.dir(app).join(Self::SOCKET_NAME);
        let old = {
            let mut l = lock(&state.listener);
            let ours = l.as_ref().is_some_and(|l| !l.task.is_finished() && crate::sockwatch::file_id(&socket) == Some(l.socket));
            if ours {
                return Ok(());
            }
            l.take()
        };
        // not listening, or the socket file is not the one this listener made (removed, replaced): listen anew
        if let Some(old) = old {
            stop(old).await;
        }
        let (listener, made) = bind_socket(&self.inner.base_dir, app)?;
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(accept_loop(listener, state.clone(), self.inner.conf.clone(), rx));
        *lock(&state.listener) = Some(Listening { stop: tx, task, socket: made });
        Ok(())
    }

    /// Stop listening: open connections and streams end, the socket file is removed, the directory stays.
    pub async fn close(&self, app: &str) -> Result<()> {
        crate::service::validate_name(app)?;
        let _one = self.inner.ops.lock().await;
        let state = lock(&self.inner.apps).get(app).cloned();
        if let Some(state) = state {
            let l = lock(&state.listener).take();
            if let Some(l) = l {
                stop(l).await;
            }
        }
        let socket = self.dir(app).join(Self::SOCKET_NAME);
        match std::fs::symlink_metadata(&socket) {
            Ok(m) if !m.is_dir() => std::fs::remove_file(&socket).with_context(|| said!("{}: could not delete the socket", socket.display()))?,
            _ => {}
        }
        Ok(())
    }

    /// What every view did since the core started, by app name.
    pub fn counters(&self) -> Vec<ViewCounters> {
        let apps: Vec<Arc<AppState>> = lock(&self.inner.apps).values().cloned().collect();
        let mut out: Vec<ViewCounters> = apps
            .iter()
            .map(|a| {
                let listening = a.listening();
                let s = lock(&a.stats);
                ViewCounters { app: a.name.clone(), listening, served: s.served, refused: s.refused, last_refused: s.last_refused.clone() }
            })
            .collect();
        out.sort_by(|a, b| a.app.cmp(&b.app));
        out
    }
}

/// Accept connections until stopped; over the connection limit a connection is closed at once. Stopping ends every
/// connection of the app (they live in the `JoinSet`) and waits for them.
async fn accept_loop(listener: UnixListener, app: Arc<AppState>, conf: Arc<Conf>, mut stop: oneshot::Receiver<()>) {
    let mut conns = tokio::task::JoinSet::new();
    let mut last_err: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = &mut stop => break,
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
            r = listener.accept() => match r {
                Ok((stream, _)) => match app.conns.clone().try_acquire_owned() {
                    Ok(permit) => { conns.spawn(serve_conn(stream, app.clone(), conf.clone(), permit)); }
                    Err(_) => app.refuse("connection", "too many connections"),
                },
                // out of file descriptors and the like: told once a minute, retried after a pause
                Err(e) => {
                    if last_err.is_none_or(|t| t.elapsed() >= WARN_EVERY) {
                        last_err = Some(Instant::now());
                        tracing::warn!("Docker access of app {}: cannot accept a connection: {e}", app.name);
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    conns.shutdown().await;
}

/// One client connection: HTTP/1.1 only, a small head buffer, a deadline for request heads (slow and idle clients) and
/// for a stalled write (a client that does not read).
async fn serve_conn(stream: UnixStream, app: Arc<AppState>, conf: Arc<Conf>, _permit: OwnedSemaphorePermit) {
    let io = TokioIo::new(StallGuard::new(stream, conf.limits.write_stall));
    let header_timeout = conf.limits.header_timeout;
    let svc = hyper::service::service_fn(move |req| {
        let (app, conf) = (app.clone(), conf.clone());
        async move { Ok::<_, std::convert::Infallible>(handle(&app, &conf, req).await) }
    });
    let mut b = hyper::server::conn::http1::Builder::new();
    b.timer(TokioTimer::new()).header_read_timeout(header_timeout).max_buf_size(HEAD_BUF);
    let _ = b.serve_connection(io, svc).await;
}

/// A client stream whose writes may not stay pending longer than `limit`: hyper waits for a client that does not read
/// for ever, holding the daemon's stream open behind it.
struct StallGuard<S> {
    inner: S,
    limit: Duration,
    stalled: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl<S> StallGuard<S> {
    fn new(inner: S, limit: Duration) -> Self { Self { inner, limit, stalled: None } }

    fn watch<T>(&mut self, cx: &mut Context<'_>, r: Poll<std::io::Result<T>>) -> Poll<std::io::Result<T>> {
        match r {
            Poll::Ready(x) => {
                self.stalled = None;
                Poll::Ready(x)
            }
            Poll::Pending => {
                let limit = self.limit;
                let timer = self.stalled.get_or_insert_with(|| Box::pin(tokio::time::sleep(limit)));
                if timer.as_mut().poll(cx).is_ready() {
                    Poll::Ready(Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the client stopped reading")))
                } else {
                    Poll::Pending
                }
            }
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for StallGuard<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.get_mut().inner).poll_read(cx, buf) }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for StallGuard<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        let r = Pin::new(&mut this.inner).poll_write(cx, buf);
        this.watch(cx, r)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        let r = Pin::new(&mut this.inner).poll_flush(cx);
        this.watch(cx, r)
    }
    fn poll_write_vectored(self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[std::io::IoSlice<'_>]) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        let r = Pin::new(&mut this.inner).poll_write_vectored(cx, bufs);
        this.watch(cx, r)
    }
    fn is_write_vectored(&self) -> bool { self.inner.is_write_vectored() }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.get_mut().inner).poll_shutdown(cx) }
}

type Body = UnsyncBoxBody<Bytes, std::io::Error>;

fn full(bytes: impl Into<Bytes>) -> Body { Full::new(bytes.into()).map_err(|never| match never {}).boxed_unsync() }

/// An answer in Docker's error shape `{"message": "…"}` (clients show the message).
fn error(status: u16, message: &str) -> Response<Body> {
    let mut body = serde_json::to_vec(&json!({ "message": message })).unwrap_or_default();
    body.push(b'\n');
    let mut r = Response::new(full(body));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

/// Why a served request did not get the daemon's answer.
#[derive(Debug)]
enum Fail {
    /// The object exists but is outside the app's view: answered exactly like "not there" (404), counted as a refusal.
    Hidden(String),
    /// The daemon's own error (or "not there"), passed on with its status.
    Status(u16, String),
    /// The daemon is unreachable, broke off, or answered something the view cannot read.
    Upstream(&'static str),
    /// Too many open streams.
    Busy,
}

impl From<Shape> for Fail {
    fn from(s: Shape) -> Self {
        tracing::warn!("Docker access: Docker's answer is not of the kind expected ({}) — not passed on", s.0);
        Fail::Upstream("Docker answered in a shape the view does not know")
    }
}

/// Response headers of the daemon handed on; the rest (and every hop-by-hop header) is dropped.
const RESPONSE_HEADERS: [&str; 8] = ["api-version", "docker-experimental", "ostype", "server", "builder-version", "swarm", "cache-control", "pragma"];

fn copy_headers(from: &HeaderMap, to: &mut HeaderMap, content_type: bool) {
    for name in RESPONSE_HEADERS.iter().copied().chain(content_type.then_some("content-type")) {
        let name = HeaderName::from_static(name);
        for v in from.get_all(&name) {
            to.append(name.clone(), v.clone());
        }
    }
}

/// The parts of a client request that are forwarded: two headers and the API-version prefix. `Host` is ours; nothing
/// else of the client's (auth headers, cookies, `X-Registry-Auth`, `Connection`) reaches the daemon.
struct Fwd {
    accept: Option<HeaderValue>,
    user_agent: Option<HeaderValue>,
    version: Option<String>,
    head: bool,
}

/// The daemon's answer, with the connection it came on (aborted when this is dropped: a client that leaves closes the
/// daemon's stream).
struct Answer {
    parts: Parts,
    body: Incoming,
    _send: hyper::client::conn::http1::SendRequest<Empty<Bytes>>,
    _conn: AbortOnDrop,
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) { self.0.abort(); }
}

impl Answer {
    /// The whole body, at most `cap` bytes.
    async fn bytes(self, cap: usize) -> std::result::Result<Bytes, Fail> {
        Limited::new(self.body, cap).collect().await.map(|c| c.to_bytes()).map_err(|_| Fail::Upstream("the answer of Docker is too large or broken"))
    }

    /// The daemon's error as Docker's error shape with its status; anything else it may say is not passed on.
    async fn into_fail(self, cap: usize) -> Fail {
        let status = self.parts.status.as_u16();
        let message = self.bytes(cap).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string));
        match (status, message) {
            (400..=599, Some(m)) => Fail::Status(status, m),
            _ => Fail::Upstream("Docker answered with something the view does not pass on"),
        }
    }
}

/// Why a request is refused before its route is looked at: an upgrade (attach, exec), a body, an absolute target.
fn refuse_request<B: hyper::body::Body>(req: &Request<B>) -> Option<(u16, &'static str)> {
    let h = req.headers();
    if req.uri().scheme().is_some() || req.uri().authority().is_some() {
        return Some((400, "absolute request targets are not served"));
    }
    let upgrade = h.contains_key(UPGRADE) || h.get_all(CONNECTION).iter().any(|v| v.to_str().map(|s| s.to_ascii_lowercase().contains("upgrade")).unwrap_or(true));
    if upgrade {
        return Some((403, "connection upgrades (attach, exec) are not served by the Docker view"));
    }
    let length = h.get(CONTENT_LENGTH).map(|v| v.to_str().ok().map(str::trim) == Some("0")).unwrap_or(true);
    if h.contains_key(TRANSFER_ENCODING) || !length || !req.body().is_end_stream() {
        return Some((400, "the Docker view takes no request body"));
    }
    None
}

/// The path of a request as the counters and the log show it: no query, nothing unprintable, not too long.
fn shown_path(p: &str) -> String { p.chars().take(160).map(|c| if c.is_control() { '?' } else { c }).collect() }

fn forwarded_header(h: &HeaderMap, name: HeaderName) -> Option<HeaderValue> { h.get(name).filter(|v| v.len() <= MAX_FORWARDED_HEADER).cloned() }

/// One request of a client.
async fn handle(app: &AppState, conf: &Conf, req: Request<Incoming>) -> Response<Body> {
    let shown = format!("{} {}", req.method(), shown_path(req.uri().path()));
    if let Some((status, reason)) = refuse_request(&req) {
        app.refuse(&shown, reason);
        return error(status, reason);
    }
    let pq = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("");
    match route(req.method().as_str(), pq) {
        Routed::Refuse { status, reason } => {
            app.refuse(&shown, reason);
            error(status, reason)
        }
        Routed::Serve { route, version, query, head } => {
            let fwd = Fwd { accept: forwarded_header(req.headers(), ACCEPT), user_agent: forwarded_header(req.headers(), USER_AGENT), version, head };
            drop(req);
            match tokio::time::timeout(conf.limits.request_timeout, conf.serve(app, route, query, &fwd)).await {
                Ok(Ok(resp)) => {
                    app.served();
                    resp
                }
                Ok(Err(Fail::Hidden(message))) => {
                    app.refuse(&shown, "outside the app's view");
                    error(404, &message)
                }
                Ok(Err(Fail::Busy)) => {
                    app.refuse(&shown, "too many open streams");
                    error(429, "too many open streams (logs, stats, events) for this app; close one and retry")
                }
                Ok(Err(Fail::Status(status, message))) => {
                    app.served();
                    error(status, &message)
                }
                Ok(Err(Fail::Upstream(message))) => {
                    app.served();
                    error(502, message)
                }
                Err(_) => {
                    app.served();
                    error(504, "the Docker daemon did not answer in time")
                }
            }
        }
    }
}

impl Conf {
    /// One request to the daemon on a connection of its own.
    async fn call(&self, method: &str, target: &str, fwd: &Fwd) -> std::result::Result<Answer, Fail> {
        let down = || Fail::Upstream("the Docker daemon is not reachable");
        let stream = match tokio::time::timeout(self.limits.connect_timeout, UnixStream::connect(&self.upstream)).await {
            Ok(Ok(s)) => s,
            _ => return Err(down()),
        };
        let (mut send, conn) = hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(TokioIo::new(stream)).await.map_err(|_| down())?;
        let conn = AbortOnDrop(tokio::spawn(async move {
            let _ = conn.await;
        }));
        let mut req = Request::builder().method(method).uri(target).header(HOST, "docker");
        if let Some(a) = &fwd.accept {
            req = req.header(ACCEPT, a.clone());
        }
        if let Some(u) = &fwd.user_agent {
            req = req.header(USER_AGENT, u.clone());
        }
        let req = req.body(Empty::new()).map_err(|_| Fail::Upstream("the request could not be built"))?;
        send.ready().await.map_err(|_| down())?;
        let resp = send.send_request(req).await.map_err(|_| Fail::Upstream("the Docker daemon broke off"))?;
        let (parts, body) = resp.into_parts();
        Ok(Answer { parts, body, _send: send, _conn: conn })
    }

    /// A JSON answer of the daemon (200 only), read in full under the cap.
    async fn fetch_json(&self, target: &str, fwd: &Fwd) -> std::result::Result<(Parts, Value), Fail> {
        let a = self.call("GET", target, fwd).await?;
        if a.parts.status != StatusCode::OK {
            return Err(a.into_fail(self.limits.small_cap).await);
        }
        let parts = a.parts.clone();
        let bytes = a.bytes(self.limits.body_cap).await?;
        let v = serde_json::from_slice(&bytes).map_err(|_| Fail::Upstream("Docker answered with something that is not JSON"))?;
        Ok((parts, v))
    }

    /// A list (or the event stream) the client asked for with its own filters, or a lookup by its own reference. When it
    /// fails, the daemon's words are not passed on: they would name what the client made it look up, and whether that
    /// exists. The client's own mistake (400) stays a 400, anything else is a 502; a refused API version is about the
    /// client and is passed on.
    fn list_failed(f: Fail) -> Fail {
        match f {
            Fail::Status(400, m) if m.starts_with("client version") => Fail::Status(400, m),
            Fail::Status(400, _) => Fail::Status(400, "Docker refused this request: check its parameters and filters".into()),
            Fail::Status(_, _) => Fail::Upstream("Docker could not answer this request"),
            other => other,
        }
    }

    async fn fetch_list(&self, target: &str, fwd: &Fwd) -> std::result::Result<(Parts, Value), Fail> { self.fetch_json(target, fwd).await.map_err(Self::list_failed) }

    /// What the app sees of the host's containers (None — everything): one container list, however many containers
    /// and images there are — the cost of a request stays bounded.
    async fn visible(&self, allowed: &Allowed, fwd: &Fwd) -> std::result::Result<Option<Visible>, Fail> {
        if *allowed == Allowed::All {
            return Ok(None);
        }
        let (_, list) = self.fetch_json(&target(fwd.version.as_deref(), "/containers/json", &[("all".into(), "1".into())]), fwd).await?;
        Ok(Some(visible_from(&list, allowed)?))
    }

    /// One object the daemon resolves from a reference the client wrote (a name, an id, a prefix of one, an image tag),
    /// for a scope check. "Not there" is always answered with `not_there` — the daemon's own words differ between
    /// versions and from ours for what is hidden, and an ambiguous prefix ("multiple IDs found…", 400 or 409) would tell
    /// that hidden objects share it. Only a refused API version (about the client) is passed on; any other failure is a
    /// 502 in fixed words (the daemon's would be about a reference the client chose, maybe a hidden one).
    async fn lookup_object(&self, path: &str, query: &[(String, String)], not_there: &str, fwd: &Fwd) -> std::result::Result<(Parts, Value), Fail> {
        let a = self.call("GET", &target(fwd.version.as_deref(), path, query), fwd).await?;
        match a.parts.status.as_u16() {
            200 => {}
            404 => return Err(Fail::Status(404, not_there.to_string())),
            400 | 409 => {
                return Err(match a.into_fail(self.limits.small_cap).await {
                    Fail::Status(400, m) if m.starts_with("client version") => Fail::Status(400, m),
                    _ => Fail::Status(404, not_there.to_string()),
                })
            }
            _ => return Err(Self::list_failed(a.into_fail(self.limits.small_cap).await)),
        }
        let parts = a.parts.clone();
        let bytes = a.bytes(self.limits.body_cap).await?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| Fail::Upstream("Docker answered with something that is not JSON"))?;
        if !v.is_object() {
            return Err(Shape("an inspect answer that is not an object").into());
        }
        Ok((parts, v))
    }

    /// The scope check of a container reference. Docker resolves it (a name, an id or a prefix of one); the container is
    /// in the view when its compose project is allowed. Outside the view and not there are answered alike, so the app
    /// does not learn what exists. Gives the inspect answer, the full id (what the forwarded request is built with — no
    /// window for a rename between check and use) and the project.
    async fn lookup(&self, reference: &str, query: &[(String, String)], allowed: &Allowed, fwd: &Fwd) -> std::result::Result<(Parts, Value, String, Option<String>), Fail> {
        let not_there = format!("No such container: {reference}");
        let (parts, v) = self.lookup_object(&format!("/containers/{reference}/json"), query, &not_there, fwd).await?;
        let id = full_id(&v).ok_or(Shape("a container inspect without a full Id"))?.to_string();
        let project = v.pointer("/Config/Labels").and_then(|l| l.get(PROJECT_LABEL)).and_then(Value::as_str).map(str::to_string);
        if !allowed.sees_project(project.as_deref()) {
            return Err(Fail::Hidden(not_there));
        }
        Ok((parts, v, id, project))
    }

    /// `/_ping` and `/version`: passed on as they are (small, nothing secret).
    async fn passthrough(&self, path: &str, fwd: &Fwd) -> std::result::Result<Response<Body>, Fail> {
        let a = self.call(if fwd.head { "HEAD" } else { "GET" }, &target(fwd.version.as_deref(), path, &[]), fwd).await?;
        if !a.parts.status.is_success() {
            return Err(a.into_fail(self.limits.small_cap).await);
        }
        let parts = a.parts.clone();
        let bytes = if fwd.head { Bytes::new() } else { a.bytes(self.limits.small_cap).await? };
        let mut r = Response::new(full(bytes));
        *r.status_mut() = parts.status;
        copy_headers(&parts.headers, r.headers_mut(), true);
        Ok(r)
    }

    /// Logs or stats of a container in the view, streamed; the forwarded request names the container by the full id the
    /// scope check found.
    #[allow(clippy::too_many_arguments)]
    async fn container_stream(&self, app: &AppState, r: &str, what: &str, query: &[(String, String)], allowed: &Allowed, scope: watch::Receiver<Arc<Allowed>>, fwd: &Fwd) -> std::result::Result<Response<Body>, Fail> {
        let permit = app.streams.clone().try_acquire_owned().map_err(|_| Fail::Busy)?;
        let (_, _, id, project) = self.lookup(r, &[], allowed, fwd).await?;
        let a = self.call("GET", &target(fwd.version.as_deref(), &format!("/containers/{id}/{what}"), query), fwd).await?;
        if a.parts.status != StatusCode::OK {
            return Err(a.into_fail(self.limits.small_cap).await);
        }
        Ok(stream_answer(a.parts.clone(), pass_stream(a, project, scope, permit)))
    }

    /// A request that is served: the daemon is asked, the answer is cut to the view and rewritten.
    async fn serve(&self, app: &AppState, route: Route, query: Vec<(String, String)>, fwd: &Fwd) -> std::result::Result<Response<Body>, Fail> {
        let scope = app.allowed.subscribe();
        let allowed = scope.borrow().clone();
        let v = fwd.version.as_deref();
        let all = [("all".to_string(), "1".to_string())];
        match route {
            Route::Ping => self.passthrough("/_ping", fwd).await,
            Route::Version => self.passthrough("/version", fwd).await,
            Route::Info => {
                let (parts, info) = self.fetch_json(&target(v, "/info", &[]), fwd).await?;
                let (_, list) = self.fetch_json(&target(v, "/containers/json", &all), fwd).await?;
                Ok(json_answer(&parts, &filter_info(&info, &visible_from(&list, &allowed)?, &allowed)?))
            }
            Route::ContainerList => {
                let (query, limit) = take_limit(query);
                let (parts, mut list) = self.fetch_list(&target(v, "/containers/json", &query), fwd).await?;
                filter_containers(&mut list, &allowed)?;
                if let (Some(n), Value::Array(items)) = (limit, &mut list) {
                    items.truncate(n);
                }
                Ok(json_answer(&parts, &list))
            }
            Route::ContainerInspect(r) => {
                let (parts, mut c, _, _) = self.lookup(&r, &query, &allowed, fwd).await?;
                redact_container_inspect(&mut c)?;
                Ok(json_answer(&parts, &c))
            }
            Route::ContainerLogs(r) => self.container_stream(app, &r, "logs", &query, &allowed, scope, fwd).await,
            Route::ContainerStats(r) => self.container_stream(app, &r, "stats", &query, &allowed, scope, fwd).await,
            Route::Events => {
                let permit = app.streams.clone().try_acquire_owned().map_err(|_| Fail::Busy)?;
                let a = self.call("GET", &target(v, "/events", &query), fwd).await?;
                if a.parts.status != StatusCode::OK {
                    return Err(Self::list_failed(a.into_fail(self.limits.small_cap).await));
                }
                Ok(stream_answer(a.parts.clone(), events_stream(a, scope, permit, self.limits.line_cap)))
            }
            Route::ImageList => {
                let (parts, mut list) = self.fetch_list(&target(v, "/images/json", &query), fwd).await?;
                let visible = self.visible(&allowed, fwd).await?;
                filter_images(&mut list, visible.as_ref().map(|s| &s.images))?;
                Ok(json_answer(&parts, &list))
            }
            Route::ImageInspect(r) => {
                // the container list first, whether the image is there or not: "hidden" and "not there" cost the same
                let visible = self.visible(&allowed, fwd).await?;
                let not_there = format!("No such image: {r}");
                let (parts, mut i) = self.lookup_object(&format!("/images/{r}/json"), &query, &not_there, fwd).await?;
                let id = i.get("Id").and_then(Value::as_str).ok_or(Shape("an image inspect without an Id"))?;
                if visible.as_ref().is_some_and(|s| !s.images.contains(id)) {
                    return Err(Fail::Hidden(not_there));
                }
                redact_image_inspect(&mut i)?;
                Ok(json_answer(&parts, &i))
            }
            Route::NetworkList => {
                let (parts, mut list) = self.fetch_list(&target(v, "/networks", &query), fwd).await?;
                let visible = self.visible(&allowed, fwd).await?;
                filter_networks(&mut list, &allowed, visible.as_ref().map(|s| &s.containers))?;
                Ok(json_answer(&parts, &list))
            }
            Route::NetworkInspect(r) => {
                // the check is the inspect itself: what is handed out is exactly what was checked, no second request
                let not_there = format!("No such network: {r}");
                let (parts, mut n) = self.lookup_object(&format!("/networks/{r}"), &query, &not_there, fwd).await?;
                if !allowed.sees_network(n.get("Labels")) {
                    return Err(Fail::Hidden(not_there));
                }
                let visible = self.visible(&allowed, fwd).await?;
                redact_network(&mut n, visible.as_ref().map(|s| &s.containers))?;
                Ok(json_answer(&parts, &n))
            }
            Route::VolumeList => {
                let (parts, mut list) = self.fetch_list(&target(v, "/volumes", &query), fwd).await?;
                filter_volumes(&mut list, &allowed)?;
                Ok(json_answer(&parts, &list))
            }
            Route::VolumeInspect(r) => {
                let not_there = format!("get {r}: no such volume");
                let (parts, mut vol) = self.lookup_object(&format!("/volumes/{r}"), &[], &not_there, fwd).await?;
                if !allowed.sees(vol.get("Labels")) {
                    return Err(Fail::Hidden(not_there));
                }
                redact_volume(&mut vol)?;
                Ok(json_answer(&parts, &vol))
            }
        }
    }
}

/// A rewritten JSON answer: the daemon's status and headers, our body with a fresh length.
fn json_answer(parts: &Parts, v: &Value) -> Response<Body> {
    let mut body = serde_json::to_vec(v).unwrap_or_default();
    body.push(b'\n');
    let mut r = Response::new(full(body));
    *r.status_mut() = parts.status;
    copy_headers(&parts.headers, r.headers_mut(), false);
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

/// A streamed answer: the daemon's status and headers (its `Content-Type` tells multiplexed logs from raw ones).
fn stream_answer(parts: Parts, body: Body) -> Response<Body> {
    let mut r = Response::new(body);
    *r.status_mut() = parts.status;
    copy_headers(&parts.headers, r.headers_mut(), true);
    r
}

/// Logs and stats as they come. The stream ends with either side, when the view is closed (the connection is dropped,
/// and with it the daemon's), and when the container leaves the view because `open` narrowed it.
fn pass_stream(a: Answer, project: Option<String>, scope: watch::Receiver<Arc<Allowed>>, permit: OwnedSemaphorePermit) -> Body {
    let s = futures_util::stream::unfold(Some((a, project, scope, permit)), |state| async move {
        let (mut a, project, mut scope, permit) = state?;
        loop {
            tokio::select! {
                f = a.body.frame() => match f {
                    Some(Ok(f)) => match f.into_data() {
                        Ok(d) => return Some((Ok(Frame::data(d)), Some((a, project, scope, permit)))),
                        Err(_) => continue, // trailers are not passed on
                    },
                    Some(Err(e)) => return Some((Err(std::io::Error::other(e)), None)),
                    None => return None,
                },
                c = scope.changed() => {
                    if c.is_err() || !scope.borrow().sees_project(project.as_deref()) {
                        return None;
                    }
                }
            }
        }
    });
    StreamBody::new(s).boxed_unsync()
}

/// `/events` line by line through `filter_event`, with what the app may see at the moment each line comes. A line longer
/// than `cap` ends the stream.
fn events_stream(a: Answer, scope: watch::Receiver<Arc<Allowed>>, permit: OwnedSemaphorePermit, cap: usize) -> Body {
    struct St {
        a: Answer,
        scope: watch::Receiver<Arc<Allowed>>,
        _permit: OwnedSemaphorePermit,
        buf: Vec<u8>,
    }
    let s = futures_util::stream::unfold(Some(St { a, scope, _permit: permit, buf: Vec::new() }), move |st| async move {
        let mut st = st?;
        loop {
            match st.a.body.frame().await {
                Some(Ok(f)) => {
                    let Ok(d) = f.into_data() else { continue };
                    let scanned = st.buf.len();
                    st.buf.extend_from_slice(&d);
                    let allowed = st.scope.borrow().clone();
                    let mut out = Vec::new();
                    let mut start = 0;
                    let mut from = scanned;
                    while let Some(nl) = st.buf[from..].iter().position(|b| *b == b'\n').map(|i| from + i) {
                        if let Some(e) = filter_event(&st.buf[start..nl], &allowed) {
                            out.extend_from_slice(&e);
                        }
                        start = nl + 1;
                        from = start;
                    }
                    st.buf.drain(..start);
                    if st.buf.len() > cap {
                        return Some((Err(std::io::Error::other("an event line longer than the view takes")), None));
                    }
                    if !out.is_empty() {
                        return Some((Ok(Frame::data(Bytes::from(out))), Some(st)));
                    }
                }
                Some(Err(e)) => return Some((Err(std::io::Error::other(e)), None)),
                None => return None,
            }
        }
    });
    StreamBody::new(s).boxed_unsync()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // -----------------------------------------------------------------------------------------------------------------
    // Fixtures: three containers — this app's, another app's (its id shares the first hex digit with ours) and one that
    // is not part of any compose project. Every field that must not reach the app carries a marker.

    /// Planted in every secret the daemon has; no byte the client gets may contain it.
    const SECRET: &str = "TOPSECRET";
    /// Planted in host paths and the host's name: identifiers, not secrets, but not handed out either.
    const HOSTMARK: &str = "HOSTMARK";

    fn cid(prefix: &str) -> String { format!("{prefix:0<64}") }
    fn mine() -> String { cid("aa11") }
    fn other() -> String { cid("ab22") }
    fn loose() -> String { cid("cc33") }
    fn all_containers() -> Vec<(String, &'static str, Option<&'static str>)> {
        vec![(mine(), "mine-web-1", Some("mine")), (other(), "other-db-1", Some("other")), (loose(), "loose", None)]
    }

    fn labels(project: Option<&str>) -> Value {
        let mut l = json!({
            "org.opencontainers.image.title": "web",
            "com.docker.compose.service": "web",
            "com.docker.compose.project.working_dir": format!("/home/{HOSTMARK}/stacks/app"),
            "com.docker.compose.project.config_files": format!("/home/{HOSTMARK}/stacks/app/docker-compose.yml"),
            "homepage.widget.key": format!("{SECRET}-label-key"),
            "traefik.http.middlewares.auth.basicauth.users": format!("admin:{SECRET}-label-hash"),
            "app.public_url": format!("https://user:{SECRET}-label-url@example.org/x"),
            "DB_PASSWORD": format!("{SECRET}-label-pw"),
        });
        if let Some(p) = project {
            l[PROJECT_LABEL] = json!(p);
        }
        l
    }

    fn inspect(id: &str, name: &str, project: Option<&str>) -> Value {
        json!({
            "Id": id, "Created": "2026-12-01T00:00:00Z", "Name": format!("/{name}"),
            "Path": format!("/entry-{SECRET}-path"), "Args": ["--password", format!("{SECRET}-args")],
            "State": { "Status": "running", "Running": true, "Paused": false, "Restarting": false, "OOMKilled": false, "Dead": false, "Pid": 4242, "ExitCode": 0,
                "Error": format!("failed to mount local volume: mount :/share, data: username=u,password={SECRET}-state-error"),
                "StartedAt": "2026-12-01T00:00:01Z", "FinishedAt": "0001-01-01T00:00:00Z",
                "Health": { "Status": "healthy", "FailingStreak": 0, "Log": [{ "Start": "x", "End": "y", "ExitCode": 0, "Output": format!("{SECRET}-health-output") }] } },
            "Image": image_of(name).0, "ResolvConfPath": format!("/var/lib/docker/{HOSTMARK}/resolv.conf"), "HostnamePath": format!("/var/lib/docker/{HOSTMARK}/hostname"),
            "HostsPath": format!("/var/lib/docker/{HOSTMARK}/hosts"), "LogPath": format!("/var/lib/docker/{HOSTMARK}/x-json.log"),
            "RestartCount": 0, "Driver": "overlay2", "Platform": "linux", "MountLabel": "", "ProcessLabel": "", "AppArmorProfile": "",
            "ExecIDs": [format!("{SECRET}-execid")],
            "HostConfig": {
                "Binds": [format!("/home/{HOSTMARK}/media:/media:ro"), "named:/data"], "ContainerIDFile": format!("/home/{HOSTMARK}/cid"),
                "LogConfig": { "Type": "loki", "Config": { "loki-url": format!("https://u:{SECRET}-loki@loki/push"), "env": "DB_PASSWORD" } },
                "NetworkMode": "host", "RestartPolicy": { "Name": "unless-stopped", "MaximumRetryCount": 0 }, "Privileged": false,
                "Mounts": [{ "Type": "volume", "Source": "share", "Target": "/share", "VolumeOptions": { "DriverConfig": { "Name": "local", "Options": { "type": "cifs", "o": format!("username=u,password={SECRET}-mount-opts") } } } },
                           { "Type": "bind", "Source": format!("/home/{HOSTMARK}/media"), "Target": "/media" }],
                "Annotations": { "io.example.api-token": format!("{SECRET}-annotation") },
                "Memory": 0, "NanoCpus": 0
            },
            "GraphDriver": { "Name": "overlay2", "Data": { "MergedDir": format!("/var/lib/docker/overlay2/{HOSTMARK}/merged") } },
            "Mounts": [{ "Type": "bind", "Source": format!("/home/{HOSTMARK}/media"), "Destination": "/media", "Mode": "ro", "RW": false, "Propagation": "rprivate" },
                       { "Type": "volume", "Name": "share", "Source": format!("/var/lib/docker/volumes/{HOSTMARK}/_data"), "Destination": "/share", "Driver": "local", "RW": true }],
            "Config": {
                "Hostname": format!("{HOSTMARK}-host"), "Domainname": "", "User": "", "Tty": false,
                "Env": [format!("DB_PASSWORD={SECRET}-env"), "PATH=/usr/bin"], "Cmd": ["serve", format!("--token={SECRET}-cmd")],
                "Healthcheck": { "Test": ["CMD-SHELL", format!("curl -u admin:{SECRET}-healthcheck http://localhost")], "Interval": 30000000000i64 },
                "Image": "nginx:1.27", "WorkingDir": "/app", "Entrypoint": ["/entry", format!("{SECRET}-entrypoint")], "OnBuild": [format!("RUN echo {SECRET}-onbuild")],
                "Labels": labels(project)
            },
            "NetworkSettings": { "SandboxID": "s1", "SandboxKey": format!("/var/run/docker/netns/{HOSTMARK}"),
                "Networks": { "mine_default": { "IPAddress": "172.18.0.2", "NetworkID": "n1", "EndpointID": "e1" } } }
        })
    }

    // Images: nginx is run by this app's container and by the container of no project (one image, a visible and a hidden
    // user), postgres only by another app's container, busybox by none. The ids of the first two share a first digit.
    fn img_nginx() -> String { format!("sha256:{}", cid("1a11")) }
    fn img_postgres() -> String { format!("sha256:{}", cid("1b22")) }
    fn img_busybox() -> String { format!("sha256:{}", cid("3c33")) }
    fn all_images() -> Vec<(String, &'static str)> { vec![(img_nginx(), "nginx:1.27"), (img_postgres(), "postgres:16"), (img_busybox(), "busybox:1")] }
    fn image_of(container: &str) -> (String, &'static str) { if container == "other-db-1" { (img_postgres(), "postgres:16") } else { (img_nginx(), "nginx:1.27") } }

    fn summary(id: &str, name: &str, project: Option<&str>) -> Value {
        let (image_id, tag) = image_of(name);
        json!({
            "Id": id, "Names": [format!("/{name}")], "Image": tag, "ImageID": image_id, "Command": format!("sh -c 'serve --token={SECRET}-list-command'"),
            "Created": 1, "State": "running", "Status": "Up 2 hours (healthy)", "Ports": [], "Labels": labels(project),
            "HostConfig": { "NetworkMode": "bridge", "Annotations": { "io.example.api-token": format!("{SECRET}-list-annotation") } },
            "Mounts": [{ "Type": "bind", "Source": format!("/home/{HOSTMARK}/media"), "Destination": "/media" }],
            "NetworkSettings": { "Networks": { "mine_default": { "IPAddress": "172.18.0.2" } } }
        })
    }

    fn info() -> Value {
        json!({
            "ID": format!("{HOSTMARK}-daemon-id"), "Name": format!("{HOSTMARK}-hostname"), "NCPU": 8, "MemTotal": 33554432000i64, "ServerVersion": "27.5.1",
            "OperatingSystem": "Ubuntu 24.04.1 LTS", "OSType": "linux", "OSVersion": "24.04", "Architecture": "x86_64", "KernelVersion": "7.0.0", "Driver": "overlay2",
            "CgroupVersion": "2", "CgroupDriver": "systemd", "Images": 41, "Containers": 3, "ContainersRunning": 3, "ContainersPaused": 0, "ContainersStopped": 0,
            "HttpProxy": format!("http://user:{SECRET}-proxy@proxy:3128"), "HttpsProxy": format!("http://user:{SECRET}-proxy@proxy:3128"), "NoProxy": format!("{HOSTMARK}.lan"),
            "RegistryConfig": { "Mirrors": [format!("https://u:{SECRET}-mirror@mirror")] }, "Labels": [format!("owner={SECRET}-daemon-label")],
            "Swarm": { "NodeAddr": format!("{HOSTMARK}-node"), "LocalNodeState": "inactive" }, "DockerRootDir": format!("/{HOSTMARK}/docker"),
            "Warnings": [format!("{SECRET}-warning")], "Plugins": { "Volume": ["local"] }, "Runtimes": { "runc": { "path": format!("/{HOSTMARK}/runc") } },
            "DriverStatus": [["Backing Filesystem", format!("{HOSTMARK}")]], "SecurityOptions": ["name=seccomp"], "GenericResources": null
        })
    }

    fn image_inspect() -> Value { image_inspect_of(&img_nginx(), "nginx:1.27") }

    fn image_inspect_of(id: &str, tag: &str) -> Value {
        json!({
            "Id": id, "RepoTags": [tag], "RepoDigests": [format!("{}@sha256:2222", tag.split(':').next().unwrap())], "Created": "2026-01-01T00:00:00Z", "Architecture": "amd64", "Os": "linux", "Size": 1000,
            "Config": { "Env": [format!("TOKEN={SECRET}-image-env")], "Cmd": [format!("{SECRET}-image-cmd")], "Entrypoint": [format!("{SECRET}-image-entrypoint")],
                "Healthcheck": { "Test": ["CMD", format!("{SECRET}-image-healthcheck")] }, "OnBuild": [format!("RUN {SECRET}-image-onbuild")], "ExposedPorts": { "80/tcp": {} },
                "Labels": { "org.opencontainers.image.title": "nginx", "com.example.api_key": format!("{SECRET}-image-label") } },
            "ContainerConfig": { "Env": [format!("X={SECRET}-container-config")] }, "Container": other(), "Manifests": manifests(),
            "GraphDriver": { "Name": "overlay2", "Data": { "MergedDir": format!("/{HOSTMARK}/overlay2") } }
        })
    }

    /// What the containerd image store sends with `manifests=1` (the fake sends it whatever is asked): the ids of every
    /// container that uses the image — here another app's, which the view must never hand out.
    fn manifests() -> Value {
        json!([{ "ID": "sha256:m1", "Kind": "image", "Available": true, "ImageData": { "Platform": { "os": "linux" }, "Containers": [other(), format!("{SECRET}-container-id")] } }])
    }

    fn image_list() -> Value {
        Value::Array(
            all_images()
                .into_iter()
                .map(|(id, tag)| {
                    json!({ "Id": id, "RepoTags": [tag], "Created": 1, "Size": 1000, "Containers": 2, "Manifests": manifests(),
                            "Labels": { "org.opencontainers.image.title": tag, "com.example.api_key": format!("{SECRET}-image-list-label") } })
                })
                .collect(),
        )
    }

    // Networks: this app's compose network (shared with another app's and a loose container), another app's (its id
    // shares the first digit with ours), the one the core makes for the app (only `cloudos.app`), and `bridge` (no
    // labels at all).
    fn net_mine() -> String { cid("e1e1") }
    fn net_other() -> String { cid("e2e2") }
    fn net_core() -> String { cid("d3d3") }
    fn net_bridge() -> String { cid("f4f4") }

    fn net(name: &str, id: &str, labels: Value, members: &[(String, &str)]) -> Value {
        let members: Map<String, Value> = members.iter().map(|(id, name)| (id.clone(), json!({ "Name": name, "EndpointID": "e", "IPv4Address": "172.18.0.2/16" }))).collect();
        json!({
            "Name": name, "Id": id, "Driver": "bridge", "Scope": "local", "Internal": false, "Attachable": false,
            "IPAM": { "Driver": "default", "Options": null, "Config": [{ "Subnet": "172.18.0.0/16" }] },
            "Options": { "com.docker.network.bridge.name": "br-n1" }, "Labels": labels, "Containers": members,
            "Peers": [{ "Name": format!("{HOSTMARK}-peer"), "IP": "10.0.0.1" }], "Services": { "x": {} }
        })
    }

    fn networks() -> Vec<Value> {
        let token = format!("{SECRET}-network-label");
        vec![
            net("mine_default", &net_mine(), json!({ PROJECT_LABEL: "mine", "org.example.token": token }), &[(mine(), "mine-web-1"), (other(), "other-db-1"), (loose(), "loose")]),
            net("other_default", &net_other(), json!({ PROJECT_LABEL: "other", "org.example.token": token }), &[(other(), "other-db-1")]),
            net("mine-net", &net_core(), json!({ APP_LABEL: "mine" }), &[(mine(), "mine-web-1")]),
            net("bridge", &net_bridge(), json!({}), &[(loose(), "loose")]),
        ]
    }

    fn network() -> Value { networks().remove(0) }

    fn volume(name: &str, project: Option<&str>) -> Value {
        json!({
            "Name": name, "Driver": "local", "Scope": "local", "CreatedAt": "2026-12-01T00:00:00Z", "Labels": project.map(|p| json!({ PROJECT_LABEL: p })),
            "Options": { "type": "cifs", "o": format!("username=u,password={SECRET}-volume-options") }, "Mountpoint": format!("/var/lib/docker/volumes/{HOSTMARK}/_data"),
            "Status": { "detail": format!("{SECRET}-volume-status") }, "UsageData": { "RefCount": 3, "Size": -1 }
        })
    }

    fn volumes() -> Value {
        json!({ "Volumes": [volume("mine_data", Some("mine")), volume("other_data", Some("other")), volume("anon1", None)], "Warnings": null })
    }

    fn event(id: &str, name: &str, project: Option<&str>, action: &str) -> String {
        let mut attrs = json!({ "name": name, "image": "nginx:1.27", "homepage.widget.password": format!("{SECRET}-event-label") });
        if let Some(p) = project {
            attrs[PROJECT_LABEL] = json!(p);
        }
        json!({ "Type": "container", "Action": action, "Actor": { "ID": id, "Attributes": attrs }, "scope": "local", "time": 1, "timeNano": 1000, "status": action, "id": id, "from": "nginx:1.27" }).to_string()
    }

    /// The `/events` stream of the fake: lifecycle events of all three containers, the things never passed on, and a
    /// `die` split across two writes.
    fn event_chunks() -> Vec<Bytes> {
        let die = event(&mine(), "mine-web-1", Some("mine"), "die");
        let (a, b) = die.split_at(die.len() / 2);
        let lines = [
            event(&mine(), "mine-web-1", Some("mine"), "start"),
            event(&other(), "other-db-1", Some("other"), "start"),
            event(&loose(), "loose", None, "start"),
            event(&mine(), "mine-web-1", Some("mine"), &format!("exec_create: sh -c \"echo {SECRET}-exec\"")),
            event(&mine(), "mine-web-1", Some("mine"), "exec_start: sh"),
            json!({ "Type": "image", "Action": "pull", "Actor": { "ID": "nginx:1.27", "Attributes": { "name": format!("{SECRET}-image-event") } } }).to_string(),
            format!("not json {SECRET}-garbage"),
            json!({ "Type": "container", "Action": "start", "Actor": { "ID": mine(), "Attributes": [PROJECT_LABEL, "mine"] } }).to_string(),
        ];
        let mut out: Vec<Bytes> = vec![Bytes::from(lines.join("\n") + "\n" + a)];
        out.push(Bytes::from(format!("{b}\n{}\n", event(&mine(), "mine-web-1", Some("mine"), "health_status: healthy"))));
        out
    }

    /// The `filters` of a request as the fake daemon reads them (either of Docker's JSON forms).
    fn fake_filters(query: &str) -> Vec<(String, Vec<String>)> {
        let Some((_, raw)) = parse_query(query, &["filters"]).unwrap_or_default().into_iter().next() else { return vec![] };
        let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&raw) else { return vec![] };
        m.into_iter()
            .map(|(k, v)| {
                let vals = match v {
                    Value::Array(a) => a.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                    Value::Object(o) => o.into_iter().map(|(s, _)| s).collect(),
                    _ => vec![],
                };
                (k, vals)
            })
            .collect()
    }

    /// Whether an object passes the filters the way Docker's *matching* filters work: `label` against its labels (`k` or
    /// `k=v`), `status` against its state, any other key by its value appearing in the object. Keys in `resolved` are
    /// left to the caller (Docker resolves them instead of matching).
    fn fake_matches(obj: &Value, labels: Option<&Value>, filters: &[(String, Vec<String>)], resolved: &[&str]) -> bool {
        filters.iter().filter(|(k, _)| !resolved.contains(&k.as_str())).all(|(k, vals)| {
            vals.iter().any(|v| match k.as_str() {
                "label" => {
                    let (lk, lv) = v.split_once('=').map(|(a, b)| (a, Some(b))).unwrap_or((v.as_str(), None));
                    labels.and_then(|l| l.get(lk)).and_then(Value::as_str).is_some_and(|x| lv.is_none_or(|lv| x == lv))
                }
                "status" => obj.get("State").and_then(Value::as_str) == Some(v.as_str()),
                _ => obj.to_string().contains(v.as_str()),
            })
        })
    }

    /// The container list as moby makes it: `before`/`since` are a container id or name looked up (not there fails the
    /// whole list, `idOrNameFilter`), `ancestor` is an image looked up (not there matches nothing), the rest match.
    fn fake_container_list(filters: &[(String, Vec<String>)]) -> Response<Body> {
        for (_, vals) in filters.iter().filter(|(k, _)| k == "before" || k == "since") {
            for v in vals {
                if !all_containers().iter().any(|(id, name, _)| id == v || *name == v.trim_start_matches('/')) {
                    return docker_error(404, &format!("No such container: {v}"));
                }
            }
        }
        let ancestors: Option<Vec<String>> = filters.iter().find(|(k, _)| k == "ancestor").map(|(_, vals)| vals.iter().filter_map(|v| resolve_image(v).ok().map(|(id, _)| id)).collect());
        let list: Vec<Value> = all_containers()
            .iter()
            .map(|(i, n, p)| summary(i, n, *p))
            .filter(|c| fake_matches(c, c.get("Labels"), filters, &["before", "since", "ancestor"]))
            .filter(|c| ancestors.as_ref().is_none_or(|a| a.iter().any(|id| c["ImageID"] == id.as_str())))
            .collect();
        reply_json(&Value::Array(list))
    }

    /// The image list as moby makes it: `before`/`since` are an image looked up (not there fails the list).
    fn fake_image_list(filters: &[(String, Vec<String>)]) -> Response<Body> {
        for (_, vals) in filters.iter().filter(|(k, _)| k == "before" || k == "since") {
            for v in vals {
                if resolve_image(v).is_err() {
                    return docker_error(404, &format!("No such image: {v}"));
                }
            }
        }
        let list: Vec<Value> = image_list().as_array().unwrap().iter().filter(|i| fake_matches(i, i.get("Labels"), filters, &["before", "since"])).cloned().collect();
        reply_json(&Value::Array(list))
    }

    /// The event lines (whole, the split one joined again) that pass the filters, as one write.
    fn fake_event_chunks(filters: &[(String, Vec<String>)]) -> Vec<Bytes> {
        if filters.is_empty() {
            return event_chunks();
        }
        let text: String = event_chunks().iter().map(|b| String::from_utf8_lossy(b).into_owned()).collect();
        let kept: String = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|e| fake_matches(e, e.pointer("/Actor/Attributes"), filters, &[]))
            .map(|e| e.to_string() + "\n")
            .collect();
        if kept.is_empty() { vec![] } else { vec![Bytes::from(kept)] }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // The fake daemon: answers the routes above on a unix socket, records every request, streams forever where Docker
    // does, and counts its open streams (a stream is closed when the view drops the connection).

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Mode {
        Normal,
        Garbage,
        Huge,
        Hang,
        HangBody,
        WrongShape,
        Flood,
        BadVersion,
    }

    #[derive(Debug, Clone)]
    struct Seen {
        method: String,
        target: String,
        headers: Vec<(String, String)>,
    }

    struct FakeState {
        seen: Mutex<Vec<Seen>>,
        mode: Mutex<Mode>,
        open: Arc<AtomicUsize>,
    }

    struct Fake {
        _dir: tempfile::TempDir,
        sock: PathBuf,
        st: Arc<FakeState>,
    }

    impl Fake {
        fn seen(&self) -> Vec<Seen> { lock(&self.st.seen).clone() }
        fn targets(&self) -> Vec<String> { self.seen().into_iter().map(|s| s.target).collect() }
        fn forget(&self) { lock(&self.st.seen).clear(); }
        fn mode(&self, m: Mode) { *lock(&self.st.mode) = m; }
        fn open_streams(&self) -> usize { self.st.open.load(Ordering::SeqCst) }
    }

    struct Tracker(Arc<AtomicUsize>);
    impl Drop for Tracker {
        fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
    }

    /// A stream that sends `first`, then `tick` every `every` for ever (None: nothing more, but the stream stays open).
    fn endless(st: &FakeState, first: Vec<Bytes>, tick: Option<Bytes>, every: Duration) -> Body {
        st.open.fetch_add(1, Ordering::SeqCst);
        let t = Tracker(st.open.clone());
        let s = futures_util::stream::unfold((t, first.into_iter()), move |(t, mut first)| {
            let tick = tick.clone();
            async move {
                if let Some(b) = first.next() {
                    return Some((Ok::<_, std::io::Error>(Frame::data(b)), (t, first)));
                }
                let Some(tick) = tick else { return std::future::pending().await };
                if every.is_zero() { tokio::task::yield_now().await } else { tokio::time::sleep(every).await }
                Some((Ok(Frame::data(tick)), (t, first)))
            }
        });
        StreamBody::new(s).boxed_unsync()
    }

    fn reply(status: u16, content_type: &str, body: impl Into<Bytes>) -> Response<Body> {
        let mut r = Response::new(full(body));
        *r.status_mut() = StatusCode::from_u16(status).unwrap();
        let h = r.headers_mut();
        h.insert(CONTENT_TYPE, HeaderValue::from_str(content_type).unwrap());
        h.insert("api-version", HeaderValue::from_static("1.47"));
        h.insert("ostype", HeaderValue::from_static("linux"));
        h.insert("server", HeaderValue::from_static("Docker/27.5.1 (linux)"));
        h.insert("x-leak", HeaderValue::from_str(&format!("{SECRET}-header")).unwrap());
        r
    }
    fn reply_json(v: &Value) -> Response<Body> { reply(200, "application/json", serde_json::to_vec(v).unwrap()) }
    fn docker_error(status: u16, message: &str) -> Response<Body> { reply(status, "application/json", serde_json::to_vec(&json!({ "message": message })).unwrap()) }

    /// A container reference resolved the way Docker does: full id, then name, then a unique id prefix.
    fn resolve(r: &str) -> std::result::Result<(String, &'static str, Option<&'static str>), Response<Body>> {
        let all = all_containers();
        if let Some(c) = all.iter().find(|(id, name, _)| id == r || *name == r.trim_start_matches('/')) {
            return Ok(c.clone());
        }
        let by_prefix: Vec<_> = all.iter().filter(|(id, _, _)| id.starts_with(r)).collect();
        match by_prefix.len() {
            1 => Ok(by_prefix[0].clone()),
            0 => Err(docker_error(404, &format!("No such container: {r}"))),
            _ => Err(docker_error(400, &format!("multiple IDs found with provided prefix: {r}"))),
        }
    }

    /// A network by id, name or unique id prefix. The daemon's own words for "not there" differ from the view's.
    fn resolve_network(r: &str) -> std::result::Result<Value, Response<Body>> {
        let all = networks();
        if let Some(n) = all.iter().find(|n| n["Id"] == r || n["Name"] == r) {
            return Ok(n.clone());
        }
        let by_prefix: Vec<&Value> = all.iter().filter(|n| n["Id"].as_str().unwrap().starts_with(r)).collect();
        match by_prefix.len() {
            1 => Ok(by_prefix[0].clone()),
            0 => Err(docker_error(404, &format!("network {r} not found"))),
            n => Err(docker_error(400, &format!("network {r} is ambiguous ({n} matches found based on ID prefix)"))),
        }
    }

    /// An image by tag, full id (with or without `sha256:`) or unique id prefix.
    fn resolve_image(r: &str) -> std::result::Result<(String, &'static str), Response<Body>> {
        let all = all_images();
        if let Some(i) = all.iter().find(|(id, tag)| id == r || *tag == r) {
            return Ok(i.clone());
        }
        let hex = r.strip_prefix("sha256:").unwrap_or(r);
        let by_prefix: Vec<_> = all.iter().filter(|(id, _)| id["sha256:".len()..].starts_with(hex)).collect();
        match by_prefix.len() {
            1 => Ok(by_prefix[0].clone()),
            0 => Err(docker_error(404, &format!("No such image: {r}:latest"))),
            _ => Err(docker_error(409, &format!("multiple images found with prefix {r}"))),
        }
    }

    async fn fake_answer(st: Arc<FakeState>, req: Request<Incoming>) -> Response<Body> {
        let target = req.uri().path_and_query().map(|p| p.to_string()).unwrap_or_default();
        let headers = req.headers().iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
        lock(&st.seen).push(Seen { method: req.method().to_string(), target: target.clone(), headers });
        let mode = *lock(&st.mode);
        match mode {
            Mode::Hang => std::future::pending::<()>().await,
            Mode::Garbage => return reply(200, "application/json", format!("<html>{SECRET}-garbage {{ not json")),
            Mode::Huge => {
                let chunk = Bytes::from("1,".repeat(512 << 10));
                let mut first = vec![Bytes::from_static(b"[")];
                first.extend(std::iter::repeat_n(chunk, 20));
                first.push(Bytes::from(format!("\"{SECRET}-huge\"]")));
                let mut r = Response::new(endless(&st, first, None, Duration::ZERO));
                r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                return r;
            }
            Mode::HangBody => {
                let s = futures_util::stream::pending::<std::result::Result<Frame<Bytes>, std::io::Error>>();
                let mut r = Response::new(StreamBody::new(s).boxed_unsync());
                r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                r.headers_mut().insert(CONTENT_LENGTH, HeaderValue::from_static("1000"));
                return r;
            }
            Mode::BadVersion if target.starts_with("/v1.12/") => return docker_error(400, "client version 1.12 is too old. Minimum supported API version is 1.24, please upgrade your client to a newer version"),
            _ => {}
        }
        let wrong = mode == Mode::WrongShape;
        let path = req.uri().path();
        let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let segs: &[&str] = if segs.first().is_some_and(|s| s.starts_with("v1.")) { &segs[1..] } else { &segs[..] };
        let query = req.uri().query().unwrap_or("");
        let follow = query.split('&').any(|p| p == "follow=1" || p == "follow=true");
        let filters = fake_filters(query);
        match segs {
            ["_ping"] => {
                let mut r = reply(200, "text/plain; charset=utf-8", "OK");
                r.headers_mut().insert("docker-experimental", HeaderValue::from_static("false"));
                r.headers_mut().insert("cache-control", HeaderValue::from_static("no-cache, no-store, must-revalidate"));
                r.headers_mut().insert("pragma", HeaderValue::from_static("no-cache"));
                r
            }
            ["version"] => reply_json(&json!({ "Version": "27.5.1", "ApiVersion": "1.47", "MinAPIVersion": "1.24", "Os": "linux", "Arch": "amd64" })),
            ["info"] => reply_json(&if wrong { json!([1]) } else { info() }),
            ["containers", "json"] if wrong => reply_json(&json!({ "unexpected": true })),
            ["containers", "json"] => fake_container_list(&filters),
            ["containers", r, what] => {
                let (id, name, project) = match resolve(r) {
                    Ok(c) => c,
                    Err(resp) => return resp,
                };
                match *what {
                    "json" if wrong => reply_json(&json!([])),
                    "json" => reply_json(&inspect(&id, name, project)),
                    "logs" if mode == Mode::Flood => {
                        let mut r = Response::new(endless(&st, vec![], Some(Bytes::from(vec![b'x'; 64 << 10])), Duration::ZERO));
                        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/vnd.docker.multiplexed-stream"));
                        r
                    }
                    "logs" => {
                        let line = Bytes::from_static(b"\x01\x00\x00\x00\x00\x00\x00\x0chello world\n");
                        let mut r = if follow { Response::new(endless(&st, vec![line.clone()], Some(line), Duration::from_millis(10))) } else { Response::new(full(line)) };
                        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/vnd.docker.multiplexed-stream"));
                        r
                    }
                    "stats" => {
                        let one = Bytes::from(json!({ "id": id, "name": format!("/{name}"), "cpu_stats": { "online_cpus": 8 }, "memory_stats": { "usage": 1000 } }).to_string() + "\n");
                        let once = query.contains("stream=0") || query.contains("stream=false") || query.contains("one-shot");
                        let mut r = if once { Response::new(full(one)) } else { Response::new(endless(&st, vec![one.clone()], Some(one), Duration::from_millis(10))) };
                        r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                        r
                    }
                    _ => docker_error(404, "page not found"),
                }
            }
            ["events"] => {
                let tick = json!({ "Type": "image", "Action": "tag", "Actor": { "ID": "x", "Attributes": {} } });
                let tick = fake_matches(&tick, None, &filters, &[]).then(|| Bytes::from(tick.to_string() + "\n"));
                let mut r = Response::new(endless(&st, fake_event_chunks(&filters), tick, Duration::from_millis(10)));
                r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                r
            }
            ["images", "json"] if wrong => reply_json(&json!({})),
            ["images", "json"] => fake_image_list(&filters),
            ["images", .., "json"] if wrong => reply_json(&json!([])),
            ["images", name @ .., "json"] => match resolve_image(&name.join("/")) {
                Ok((id, tag)) => reply_json(&image_inspect_of(&id, tag)),
                Err(resp) => resp,
            },
            ["networks"] => reply_json(&Value::Array(networks().into_iter().filter(|n| fake_matches(n, n.get("Labels"), &filters, &[])).collect())),
            ["networks", r] => match resolve_network(r) {
                Ok(n) => reply_json(&n),
                Err(resp) => resp,
            },
            ["volumes"] if wrong => reply_json(&json!({ "Volumes": {} })),
            ["volumes"] => {
                let kept: Vec<Value> = volumes()["Volumes"].as_array().unwrap().iter().filter(|v| fake_matches(v, v.get("Labels"), &filters, &[])).cloned().collect();
                reply_json(&json!({ "Volumes": kept, "Warnings": null }))
            }
            ["volumes", name] => match volumes()["Volumes"].as_array().unwrap().iter().find(|v| v["Name"] == *name) {
                Some(v) => reply_json(v),
                None => docker_error(404, &format!("get {name}: no such volume")),
            },
            _ => docker_error(404, "page not found"),
        }
    }

    async fn fake() -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("docker.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let st = Arc::new(FakeState { seen: Mutex::default(), mode: Mutex::new(Mode::Normal), open: Arc::default() });
        let s2 = st.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let st = s2.clone();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req| {
                        let st = st.clone();
                        async move {
                            // Docker's middleware puts these on every answer; a header the view does not know rides along
                            let mut r = fake_answer(st, req).await;
                            let h = r.headers_mut();
                            h.entry("api-version").or_insert(HeaderValue::from_static("1.47"));
                            h.entry("ostype").or_insert(HeaderValue::from_static("linux"));
                            h.entry("x-leak").or_insert(HeaderValue::from_static("TOPSECRET-header"));
                            Ok::<_, std::convert::Infallible>(r)
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
                });
            }
        });
        Fake { _dir: dir, sock, st }
    }

    /// A fake daemon and views in front of it, with `mine` open and allowed to see its own project.
    struct Rig {
        fake: Fake,
        _base: tempfile::TempDir,
        views: DockerViews,
    }

    impl Rig {
        fn sock(&self, app: &str) -> PathBuf { self.views.dir(app).join(DockerViews::SOCKET_NAME) }
        fn mine(&self) -> PathBuf { self.sock("mine") }
        fn counters(&self, app: &str) -> ViewCounters { self.views.counters().into_iter().find(|c| c.app == app).unwrap() }
    }

    fn projects(p: &[&str]) -> Allowed { Allowed::Projects(p.iter().map(|s| s.to_string()).collect()) }

    async fn rig_with(limits: Limits) -> Rig {
        let fake = fake().await;
        let base = tempfile::tempdir().unwrap();
        let views = DockerViews::with_limits(fake.sock.clone(), base.path().join("views"), limits);
        views.open("mine", projects(&["mine"])).await.unwrap();
        Rig { fake, _base: base, views }
    }
    async fn rig() -> Rig { rig_with(Limits::default()).await }

    // -----------------------------------------------------------------------------------------------------------------
    // A raw HTTP/1.1 client: what the app sends, byte for byte, and every byte it gets back.

    #[derive(Debug)]
    struct Resp {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        raw: Vec<u8>,
    }

    impl Resp {
        fn header(&self, name: &str) -> Option<&str> { self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()) }
        fn json(&self) -> Value { serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body))) }
        fn text(&self) -> String { String::from_utf8_lossy(&self.body).into_owned() }
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> { hay.windows(needle.len()).position(|w| w == needle) }

    /// One answer from a connection: the head, then the body by its length or its chunks (or until the end when it has
    /// neither). Status 0 — the connection was closed without an answer.
    /// Read once more from the connection into `raw`; false at its end.
    async fn more(s: &mut UnixStream, raw: &mut Vec<u8>, deadline: tokio::time::Instant) -> bool {
        let mut buf = vec![0u8; 65536];
        match tokio::time::timeout_at(deadline, s.read(&mut buf)).await.expect("the answer did not come in 10 s") {
            Ok(0) | Err(_) => false,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                true
            }
        }
    }

    async fn read_resp(s: &mut UnixStream, head_only: bool) -> Resp {
        let mut raw = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let head_end = loop {
            if let Some(i) = find(&raw, b"\r\n\r\n") {
                break i + 4;
            }
            if !more(s, &mut raw, deadline).await {
                return Resp { status: 0, headers: vec![], body: vec![], raw };
            }
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
        let get = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
        let body = if head_only {
            vec![]
        } else if let Some(len) = get("content-length").map(|l| l.parse::<usize>().unwrap()) {
            while raw.len() < head_end + len {
                if !more(s, &mut raw, deadline).await {
                    break;
                }
            }
            raw[head_end..].to_vec()
        } else if get("transfer-encoding").is_some_and(|t| t.contains("chunked")) {
            while find(&raw[head_end..], b"0\r\n\r\n").is_none() {
                if !more(s, &mut raw, deadline).await {
                    break;
                }
            }
            dechunk(&raw[head_end..])
        } else {
            while more(s, &mut raw, deadline).await {}
            raw[head_end..].to_vec()
        };
        Resp { status, headers, body, raw }
    }

    fn dechunk(mut b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(i) = find(b, b"\r\n") {
            let Ok(n) = usize::from_str_radix(String::from_utf8_lossy(&b[..i]).trim(), 16) else { break };
            if n == 0 || b.len() < i + 2 + n {
                break;
            }
            out.extend_from_slice(&b[i + 2..i + 2 + n]);
            b = &b[(i + 4 + n).min(b.len())..];
        }
        out
    }

    async fn send_raw(sock: &Path, req: &[u8]) -> Resp {
        let mut s = UnixStream::connect(sock).await.unwrap();
        if s.write_all(req).await.is_err() {
            // closed before the request was out (over the connection limit): whatever answer is there, or none
            return read_resp(&mut s, false).await;
        }
        read_resp(&mut s, req.starts_with(b"HEAD ")).await
    }

    async fn request(sock: &Path, method: &str, path: &str) -> Resp { send_raw(sock, format!("{method} {path} HTTP/1.1\r\nHost: docker\r\nConnection: close\r\n\r\n").as_bytes()).await }
    async fn get(sock: &Path, path: &str) -> Resp { request(sock, "GET", path).await }

    /// The one check of every byte an app got: no planted secret, no host path or host name.
    fn assert_clean(r: &Resp, what: &str) {
        for bytes in [&r.raw, &r.body] {
            for m in [SECRET, HOSTMARK] {
                assert!(find(bytes, m.as_bytes()).is_none(), "{what}: {m} reached the client:\n{}", String::from_utf8_lossy(bytes));
            }
        }
    }

    /// Open a streaming request and read until `until` shows up in what came.
    async fn open_stream(sock: &Path, path: &str, until: &[u8]) -> (UnixStream, Vec<u8>) {
        let mut s = UnixStream::connect(sock).await.unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: docker\r\n\r\n").as_bytes()).await.unwrap();
        let mut got = Vec::new();
        let mut buf = vec![0u8; 65536];
        while find(&got, until).is_none() {
            let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await.expect("the stream did not bring it in 5 s").unwrap();
            assert!(n > 0, "the stream ended before it brought {:?}: {}", String::from_utf8_lossy(until), String::from_utf8_lossy(&got));
            got.extend_from_slice(&buf[..n]);
        }
        (s, got)
    }

    /// Wait (bounded) until a condition holds.
    async fn eventually(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "{what}: still not so after 5 s");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The stream ends: the connection is closed (EOF) or the chunked body ends, within a bound.
    async fn stream_ends(s: &mut UnixStream) {
        let mut buf = vec![0u8; 65536];
        let mut tail = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await.expect("the stream did not end in 5 s") {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    tail.extend_from_slice(&buf[..n]);
                    if tail.starts_with(b"0\r\n\r\n") || find(&tail, b"\r\n0\r\n\r\n").is_some() {
                        return;
                    }
                    if tail.len() > 1 << 20 {
                        tail.drain(..tail.len() - 16);
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // Routing (pure)

    fn served(method: &str, pq: &str) -> Route {
        match route(method, pq) {
            Routed::Serve { route, .. } => route,
            r => panic!("{method} {pq}: {r:?}"),
        }
    }
    fn refused(method: &str, pq: &str) -> u16 {
        match route(method, pq) {
            Routed::Refuse { status, .. } => status,
            r => panic!("{method} {pq} is served: {r:?}"),
        }
    }

    #[test]
    fn exactly_the_listed_routes_are_served_with_and_without_a_version_prefix() {
        let id = mine();
        for prefix in ["", "/v1.47", "/v1.41", "/v1.52", "/v2.0"] {
            let p = |s: &str| format!("{prefix}{s}");
            assert_eq!(served("GET", &p("/_ping")), Route::Ping);
            assert_eq!(served("HEAD", &p("/_ping")), Route::Ping);
            assert_eq!(served("GET", &p("/version")), Route::Version);
            assert_eq!(served("GET", &p("/info")), Route::Info);
            assert_eq!(served("GET", &p("/containers/json?all=1")), Route::ContainerList);
            assert_eq!(served("GET", &p(&format!("/containers/{id}/json"))), Route::ContainerInspect(id.clone()));
            assert_eq!(served("GET", &p("/containers/mine-web-1/logs?follow=1")), Route::ContainerLogs("mine-web-1".into()));
            assert_eq!(served("GET", &p("/containers/aa11/stats?stream=0")), Route::ContainerStats("aa11".into()));
            assert_eq!(served("GET", &p("/events")), Route::Events);
            assert_eq!(served("GET", &p("/images/json")), Route::ImageList);
            assert_eq!(served("GET", &p("/images/nginx:1.27/json")), Route::ImageInspect("nginx:1.27".into()));
            assert_eq!(served("GET", &p("/images/ghcr.io/owner/app:v1/json")), Route::ImageInspect("ghcr.io/owner/app:v1".into()));
            assert_eq!(served("GET", &p("/images/app@sha256:abcd/json")), Route::ImageInspect("app@sha256:abcd".into()));
            assert_eq!(served("GET", &p("/images/localhost:5000/app/json")), Route::ImageInspect("localhost:5000/app".into()));
            assert_eq!(served("GET", &p("/networks")), Route::NetworkList);
            assert_eq!(served("GET", &p("/networks/mine_default")), Route::NetworkInspect("mine_default".into()));
            assert_eq!(served("GET", &p("/volumes")), Route::VolumeList);
            assert_eq!(served("GET", &p("/volumes/mine_data")), Route::VolumeInspect("mine_data".into()));
        }
        // the version prefix is passed on as the client wrote it
        assert!(matches!(route("GET", "/v1.47/containers/json"), Routed::Serve { version: Some(v), .. } if v == "v1.47"));
        assert!(matches!(route("GET", "/containers/json"), Routed::Serve { version: None, .. }));
        // dockerode strips an empty query, but a trailing `?` is still a plain request
        assert_eq!(served("GET", "/containers/json?"), Route::ContainerList);
    }

    /// The deny list of the brief — for the tests, not for the code: the code serves only what `route` lists.
    const DENIED: [&str; 40] = [
        "/containers/{id}/archive?path=/etc/shadow", "/containers/{id}/export", "/containers/{id}/changes", "/containers/{id}/top", "/containers/{id}/top?ps_args=aux",
        "/containers/{id}/attach", "/containers/{id}/attach/ws", "/containers/{id}/exec", "/containers/{id}/resize", "/containers/{id}/wait", "/containers/{id}",
        "/exec/abcd/json", "/images/nginx/get", "/images/get?names=nginx", "/images/nginx/history", "/images/search?term=x", "/system/df", "/secrets", "/secrets/x",
        "/configs", "/swarm", "/swarm/unlockkey", "/services", "/services/x/logs", "/tasks", "/nodes", "/plugins", "/plugins/privileges", "/distribution/nginx/json",
        "/session", "/grpc", "/build", "/auth", "/commit", "/containers/create", "/containers/prune", "/v1.47/containers/{id}/export", "/networks/x/connect", "/volumes/x/y",
        "/events/x",
    ];

    #[test]
    fn everything_else_is_refused_by_default() {
        for p in DENIED {
            let p = p.replace("{id}", &mine());
            assert_eq!(refused("GET", &p), 403, "{p}");
        }
        for p in ["/", "/v1.47", "/containers", "/images", "/info/x", "/_ping/x", "/v1.47/v1.47/containers/json", "/volumes/x/y", "/containers/x/logs/x", "/metrics", "/debug/pprof"] {
            assert!(matches!(route("GET", p), Routed::Refuse { .. }), "{p}");
        }
    }

    #[test]
    fn only_get_is_served_and_head_only_for_the_version_probe() {
        let id = mine();
        for m in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS", "CONNECT", "TRACE", "get", "PROPFIND"] {
            for p in ["/_ping", "/containers/json", &format!("/containers/{id}/json"), &format!("/containers/{id}"), &format!("/containers/{id}/stop"), &format!("/containers/{id}/exec"), "/images/create?fromImage=x", "/networks/create", "/volumes/create", "/build"] {
                assert_eq!(refused(m, p), 403, "{m} {p}");
            }
        }
        // a HEAD of the archive is a stat of a file in its header (X-Docker-Container-Path-Stat)
        assert_eq!(refused("HEAD", &format!("/containers/{id}/archive?path=/etc/shadow")), 403);
        assert_eq!(refused("HEAD", "/containers/json"), 403);
        assert_eq!(refused("HEAD", &format!("/containers/{id}/json")), 403);
    }

    #[test]
    fn path_tricks_are_refused_before_anything_is_forwarded() {
        let long = "a".repeat(5000);
        let ref200 = "a".repeat(200);
        for p in [
            "/containers/x/../y/json", "//containers/json", "/containers//json", "/containers/%2e%2e/json", "/containers/x%2Fexport", "/containers/x%2fexport",
            "/v1.47/../v1.47/containers/json", "/./containers/json", "/containers/./json", "/containers/x/json/", &format!("/containers/{long}/json"),
            &format!("/containers/{ref200}/json"), "/containers/x\0/json", "/containers/x%00/json", "/containers/x\\..\\y/json", "/containers/.hidden/json",
            "/containers/-x/json", "/containers/x;y/json", "/containers/x:y/json", "/containers/x@y/json", "/containers/ü/json", "/containers/x y/json",
            "/networks/%2e%2e", "/volumes/x%2F..%2F..", "/images/../containers/x/json", "/images/a/../../containers/x/json", "/containers/json%3F", "containers/json",
            "/images/a/b/c/d/e/f/g/h/i/json", "/images/-x/json", "/images/x%3A1/json",
        ] {
            let status = refused("GET", p);
            assert!(status == 400 || status == 403, "{p}: {status}");
        }
        // the query: broken escapes, control characters after decoding, bytes no client sends
        for q in ["filters=%zz", "filters=%", "filters=%0a", "filters=%00", "filters=a\u{1}", "filters=a b", "filters=%ff%fe", &format!("filters={}", "a".repeat(9000))] {
            assert_eq!(refused("GET", &format!("/containers/json?{q}")), 400, "{q}");
        }
    }

    #[test]
    fn the_query_is_cut_to_what_the_route_knows_and_encoded_again() {
        let q = |pq: &str| match route("GET", pq) {
            Routed::Serve { query, .. } => query,
            r => panic!("{pq}: {r:?}"),
        };
        // `details` of logs adds the attributes the log driver attaches (environment values and labels)
        assert_eq!(q("/containers/x/logs?follow=1&details=1&stdout=1&tail=300"), vec![("follow".into(), "1".into()), ("stdout".into(), "1".into()), ("tail".into(), "300".into())]);
        assert_eq!(q("/containers/x/logs?details=true"), vec![]);
        assert_eq!(q("/containers/x/stats?stream=0&x=1"), vec![("stream".into(), "0".into())]);
        assert_eq!(q("/_ping?x=1"), vec![]);
        assert_eq!(q("/volumes/x?filters=1"), vec![]);
        let filters = q("/containers/json?all=1&filters=%7B%22label%22%3A%7B%22com.docker.compose.project%3Dmine%22%3Atrue%7D%7D");
        assert_eq!(filters[1], ("filters".to_string(), r#"{"label":{"com.docker.compose.project=mine":true}}"#.to_string()));
        // what goes upstream is encoded by us: nothing the client wrote reaches the daemon's parser as it was
        let t = target(Some("v1.47"), "/containers/json", &[("filters".into(), "{\"a\":\"b&c=d/../x\"}".into()), ("all".into(), "1".into())]);
        assert_eq!(t, "/v1.47/containers/json?filters=%7B%22a%22%3A%22b%26c%3Dd%2F..%2Fx%22%7D&all=1");
        assert_eq!(target(None, "/info", &[]), "/info");
        // `+` is a space as Go reads it
        assert_eq!(parse_query("filters=a+b", &["filters"]).unwrap(), vec![("filters".to_string(), "a b".to_string())]);
        // a positive container-list limit is applied to what the app sees and implies `all`
        assert_eq!(take_limit(vec![("limit".into(), "5".into()), ("all".into(), "0".into())]), (vec![("all".into(), "1".into())], Some(5)));
        assert_eq!(take_limit(vec![("limit".into(), "-1".into())]), (vec![], None));
        assert_eq!(take_limit(vec![("limit".into(), "x".into()), ("all".into(), "0".into())]), (vec![("all".into(), "0".into())], None));
    }

    /// A filter or parameter the daemon resolves on its own (and fails the list when the thing is not there) is never
    /// passed on, nor `manifests`; the filters that are passed on are rebuilt by the view.
    #[test]
    fn filters_are_rebuilt_from_the_keys_a_route_matches_by() {
        let q = |pq: &str| match route("GET", pq) {
            Routed::Serve { query, .. } => query.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(),
            r => panic!("{pq}: {r:?}"),
        };
        let enc = |v: Value| urlencoding::encode(&v.to_string()).into_owned();
        // the container list: the legacy `before`/`since` parameters and the `before`/`since`/`ancestor` keys go
        let f = enc(json!({ "before": ["other-db-1"], "since": ["x"], "ancestor": ["postgres:16"], "name": ["web"] }));
        assert_eq!(q(&format!("/containers/json?all=1&before=other-db-1&since=x&filters={f}")), vec!["all=1", r#"filters={"name":{"web":true}}"#]);
        assert_eq!(q(&format!("/containers/json?filters={}", enc(json!({ "before": ["x"] })))), Vec::<String>::new(), "nothing left: no filters at all");
        // images: `manifests` and the `before`/`since` keys go
        let f = enc(json!({ "before": { "postgres:16": true }, "since": ["x"], "reference": ["nginx"], "dangling": ["false"] }));
        assert_eq!(q(&format!("/images/json?manifests=1&all=1&filters={f}")), vec!["all=1", r#"filters={"dangling":{"false":true},"reference":{"nginx":true}}"#]);
        assert_eq!(q("/images/nginx/json?manifests=1&platform=linux"), vec!["platform=linux"]);
        // the legacy array form becomes the map form, sorted; keys a route does not match by go; the first `filters` counts
        let f = enc(json!({ "type": ["container"], "node": ["x"], "container": ["b", "a", "b"] }));
        assert_eq!(q(&format!("/events?filters={f}")), vec![r#"filters={"container":{"a":true,"b":true},"type":{"container":true}}"#]);
        let (a, b) = (enc(json!({ "name": ["one"] })), enc(json!({ "name": ["two"] })));
        assert_eq!(q(&format!("/networks?filters={a}&filters={b}")), vec![r#"filters={"name":{"one":true}}"#]);
        assert_eq!(q(&format!("/volumes?filters={}", enc(json!({})))), Vec::<String>::new());
        // what is not Docker's filter JSON is refused, not passed on
        for bad in ["notjson", "null", "[1]", r#"{"name":"x"}"#, r#"{"name":[1]}"#, r#"{"name":{"x":"yes"}}"#, r#"{"before":[{"x":1}]}"#, r#"{"name":["a\u0001"]}"#] {
            assert_eq!(refused("GET", &format!("/containers/json?filters={}", urlencoding::encode(bad))), 400, "{bad}");
        }
        // no route matches by a key the daemon resolves itself
        for r in [Route::ContainerList, Route::ImageList, Route::NetworkList, Route::VolumeList, Route::Events] {
            for k in ["before", "since", "ancestor"] {
                assert!(!filter_keys(&r).contains(&k), "{r:?} {k}");
            }
            assert!(!query_keys(&r).contains(&"before") && !query_keys(&r).contains(&"manifests"), "{r:?}");
        }
        assert!(!query_keys(&Route::ImageInspect("x".into())).contains(&"manifests"));
    }

    #[test]
    fn an_api_version_prefix_is_two_numbers_and_nothing_else() {
        for ok in ["v1.47", "v1.4", "v1.100", "v10.1"] {
            assert!(is_api_version(ok), "{ok}");
        }
        for bad in ["v1", "1.47", "v1.47.1", "v.47", "v1.", "va.b", "v1.4747", "v123.1", "V1.47", "v1.47x", "v1,47"] {
            assert!(!is_api_version(bad), "{bad}");
        }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // Rewriting (pure)

    fn text(v: &Value) -> String { v.to_string() }

    #[test]
    fn container_inspect_loses_every_known_secret_carrier_and_keeps_what_a_monitor_reads() {
        let mut c = inspect(&mine(), "mine-web-1", Some("mine"));
        redact_container_inspect(&mut c).unwrap();
        let s = text(&c);
        assert!(!s.contains(SECRET) && !s.contains(HOSTMARK), "{s}");
        assert_eq!(c["Config"]["Env"], json!([]));
        assert_eq!(c["Config"]["Cmd"], Value::Null);
        assert_eq!(c["Config"]["Entrypoint"], Value::Null);
        assert_eq!(c["Config"]["OnBuild"], Value::Null);
        assert!(c["Config"].get("Healthcheck").is_none());
        assert_eq!(c["Args"], json!([]));
        assert_eq!(c["Path"], json!(""));
        assert_eq!(c["ExecIDs"], Value::Null);
        assert_eq!(c["State"]["Health"]["Log"], json!([]));
        assert_eq!(c["State"]["Error"], json!(STATE_ERROR));
        assert_eq!(c["HostConfig"]["LogConfig"], json!({ "Type": "loki", "Config": {} }));
        assert_eq!(c["HostConfig"]["Mounts"][0]["VolumeOptions"]["DriverConfig"]["Options"], json!({}));
        assert_eq!(c["HostConfig"]["Mounts"][1]["Source"], json!(""));
        assert_eq!(c["HostConfig"]["Mounts"][0]["Source"], json!("share"), "a named volume is not a host path");
        assert_eq!(c["HostConfig"]["Binds"], json!([":/media:ro", "named:/data"]));
        for p in ["/LogPath", "/ResolvConfPath", "/HostnamePath", "/HostsPath", "/HostConfig/ContainerIDFile", "/NetworkSettings/SandboxKey", "/Mounts/0/Source", "/Mounts/1/Source"] {
            assert_eq!(c.pointer(p), Some(&json!("")), "{p}");
        }
        assert_eq!(c["GraphDriver"]["Data"], json!({}));
        assert_eq!(c["Config"]["Hostname"], json!("aa1100000000"), "with network_mode host this is the host's name");
        // what a monitor reads stays as Docker sent it
        assert_eq!(c["Id"], json!(mine()));
        assert_eq!(c["Name"], json!("/mine-web-1"));
        assert_eq!(c["State"]["Status"], json!("running"));
        assert_eq!(c["State"]["Health"]["Status"], json!("healthy"));
        assert_eq!(c["State"]["Health"]["FailingStreak"], json!(0));
        assert_eq!(c["State"]["StartedAt"], json!("2026-12-01T00:00:01Z"));
        assert_eq!(c["Config"]["Image"], json!("nginx:1.27"));
        assert_eq!(c["Config"]["Labels"][PROJECT_LABEL], json!("mine"));
        assert_eq!(c["Config"]["Labels"]["com.docker.compose.service"], json!("web"));
        assert_eq!(c["Config"]["Labels"]["homepage.widget.key"], json!(""), "the key stays, its value goes");
        assert_eq!(c["HostConfig"]["RestartPolicy"]["Name"], json!("unless-stopped"));
        assert_eq!(c["NetworkSettings"]["Networks"]["mine_default"]["IPAddress"], json!("172.18.0.2"));
        assert_eq!(c["Mounts"][0]["Destination"], json!("/media"));
        // an empty error stays empty; fields an older API does not have are not invented
        let mut c = json!({ "Id": mine(), "State": { "Error": "" } });
        redact_container_inspect(&mut c).unwrap();
        assert_eq!(c, json!({ "Id": mine(), "State": { "Error": "" } }));
        // without a full id it is not a container inspect: the answer is dropped
        for bad in [json!({ "Id": "short" }), json!({}), json!([]), json!("x"), json!({ "Id": cid("AA11") }), json!({ "Id": format!("{}/", &mine()[..63]) })] {
            assert!(redact_container_inspect(&mut bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn credential_labels_host_paths_and_passwords_in_urls_are_blanked_other_labels_stay() {
        let mut l = json!({
            "homepage.widget.key": "s", "homepage.widget.password": "s", "traefik.http.middlewares.a.basicauth.users": "s", "my.api_key": "s", "x.apikey": "s",
            "SECRET_THING": "s", "x.token": "s", "x.auth": "s", "x.client-secret": "s", "x.private-key": "s", "x.credentials": "s", "x.pass": "s", "x.pwd": "s",
            "url": "https://user:pw@example.org/x", "db": "postgres://u:p@db:5432/x",
            "com.docker.compose.project.working_dir": "/home/x", "com.docker.compose.project.environment_file": "/home/x/.env",
            "com.docker.compose.project": "mine", "com.docker.compose.service": "web", "org.opencontainers.image.title": "x", "homepage.href": "https://example.org/x",
            "keyboard.layout": "us", "monkey": "x", "traefik.enable": "true", "user.url": "https://user@example.org", "homepage.icon": "x.png",
        });
        redact_labels(&mut l);
        for k in ["homepage.widget.key", "homepage.widget.password", "traefik.http.middlewares.a.basicauth.users", "my.api_key", "x.apikey", "SECRET_THING", "x.token", "x.auth",
                  "x.client-secret", "x.private-key", "x.credentials", "x.pass", "x.pwd", "url", "db", "com.docker.compose.project.working_dir", "com.docker.compose.project.environment_file"] {
            assert_eq!(l[k], json!(""), "{k}");
        }
        for (k, v) in [("com.docker.compose.project", "mine"), ("com.docker.compose.service", "web"), ("org.opencontainers.image.title", "x"), ("homepage.href", "https://example.org/x"),
                       ("keyboard.layout", "us"), ("monkey", "x"), ("traefik.enable", "true"), ("user.url", "https://user@example.org"), ("homepage.icon", "x.png")] {
            assert_eq!(l[k], json!(v), "{k}");
        }
        // not a map: left alone (labels are null for containers without any)
        let mut n = Value::Null;
        redact_labels(&mut n);
        assert_eq!(n, Value::Null);
    }

    #[test]
    fn the_container_list_keeps_only_allowed_projects_and_drops_unknown_shapes() {
        let list = || Value::Array(all_containers().iter().map(|(i, n, p)| summary(i, n, *p)).collect());
        let mut l = list();
        filter_containers(&mut l, &projects(&["mine"])).unwrap();
        assert_eq!(l.as_array().unwrap().len(), 1);
        assert_eq!(l[0]["Id"], json!(mine()));
        assert_eq!(l[0]["Command"], json!(""));
        assert_eq!(l[0]["Status"], json!("Up 2 hours (healthy)"));
        assert!(!text(&l).contains(SECRET) && !text(&l).contains(HOSTMARK), "{l}");
        let mut l = list();
        filter_containers(&mut l, &projects(&[])).unwrap();
        assert_eq!(l, json!([]));
        let mut l = list();
        filter_containers(&mut l, &Allowed::All).unwrap();
        assert_eq!(l.as_array().unwrap().len(), 3, "All shows a container that is in no project…");
        assert!(!text(&l).contains(SECRET), "…still rewritten");
        // an item that is not a container makes the whole answer unknown
        for bad in [json!({}), json!([{ "Id": "x" }]), json!([summary(&mine(), "m", Some("mine")), 1]), json!(null)] {
            assert!(filter_containers(&mut bad.clone(), &Allowed::All).is_err(), "{bad}");
        }
    }

    #[test]
    fn info_is_rebuilt_from_an_allowlist_with_counters_of_what_the_app_sees() {
        let list = Value::Array(all_containers().iter().map(|(i, n, p)| summary(i, n, *p)).collect());
        let mine_only = projects(&["mine"]);
        let i = filter_info(&info(), &visible_from(&list, &mine_only).unwrap(), &mine_only).unwrap();
        let s = text(&i);
        assert!(!s.contains(SECRET) && !s.contains(HOSTMARK), "{s}");
        for k in ["HttpProxy", "HttpsProxy", "NoProxy", "RegistryConfig", "Labels", "Swarm", "Plugins", "Runtimes", "DockerRootDir", "Warnings", "GenericResources", "DriverStatus", "SecurityOptions"] {
            assert!(i.get(k).is_none(), "{k}");
        }
        assert_eq!((i["ID"].clone(), i["Name"].clone()), (json!(INFO_ID), json!(INFO_NAME)));
        assert_eq!((i["Containers"].clone(), i["ContainersRunning"].clone(), i["ContainersStopped"].clone()), (json!(1), json!(1), json!(0)));
        for (k, v) in [("NCPU", json!(8)), ("ServerVersion", json!("27.5.1")), ("OSType", json!("linux")), ("Architecture", json!("x86_64")), ("CgroupVersion", json!("2"))] {
            assert_eq!(i[k], v, "{k}");
        }
        assert_eq!(i["Images"], json!(1), "the images the app's containers run, not the host's 41");
        let everything = filter_info(&info(), &visible_from(&list, &Allowed::All).unwrap(), &Allowed::All).unwrap();
        assert_eq!((everything["Images"].clone(), everything["Containers"].clone()), (json!(41), json!(3)), "All: the daemon's image count");
        assert!(filter_info(&json!([]), &Visible::default(), &Allowed::All).is_err());
        assert!(visible_from(&json!({}), &Allowed::All).is_err());
    }

    #[test]
    fn images_lose_their_build_config_and_credential_labels() {
        let mut i = image_inspect();
        redact_image_inspect(&mut i).unwrap();
        assert!(!text(&i).contains(SECRET) && !text(&i).contains(HOSTMARK), "{i}");
        assert_eq!((i["Config"]["Env"].clone(), i["Config"]["Cmd"].clone(), i["ContainerConfig"].clone()), (json!([]), Value::Null, Value::Null));
        assert_eq!(i["RepoTags"], json!(["nginx:1.27"]));
        assert_eq!(i["Config"]["Labels"]["org.opencontainers.image.title"], json!("nginx"));
        assert_eq!(i["Config"]["ExposedPorts"], json!({ "80/tcp": {} }));
        let mut l = image_list();
        filter_images(&mut l, None).unwrap();
        assert_eq!(l.as_array().unwrap().len(), 3, "All: every image");
        assert!(!text(&l).contains(SECRET));
        assert_eq!(l[0]["Labels"]["org.opencontainers.image.title"], json!("nginx:1.27"));
        assert!(redact_image_inspect(&mut json!({})).is_err());
        for bad in [json!({}), json!([1]), json!([{ "RepoTags": [] }]), json!([{ "Id": 1 }])] {
            assert!(filter_images(&mut bad.clone(), None).is_err(), "{bad}");
        }
    }

    #[test]
    fn images_are_cut_to_what_the_containers_in_the_view_run() {
        let list = Value::Array(all_containers().iter().map(|(i, n, p)| summary(i, n, *p)).collect());
        let set = |v: &[String]| v.iter().cloned().collect::<HashSet<String>>();
        let seen = visible_from(&list, &projects(&["mine"])).unwrap();
        assert_eq!((seen.containers.clone(), seen.images.clone()), (set(&[mine()]), set(&[img_nginx()])));
        assert_eq!(visible_from(&list, &projects(&["other"])).unwrap().images, set(&[img_postgres()]));
        assert_eq!(visible_from(&list, &projects(&[])).unwrap(), Visible::default());
        assert_eq!(visible_from(&list, &Allowed::All).unwrap().images, set(&[img_nginx(), img_postgres()]));
        // nginx is run by this app's container and by a hidden one: shown; postgres (another app's) and busybox (nobody's) are not
        let mut l = image_list();
        filter_images(&mut l, Some(&seen.images)).unwrap();
        assert_eq!(l.as_array().unwrap().iter().map(|i| i["Id"].clone()).collect::<Vec<_>>(), vec![json!(img_nginx())]);
        assert!(!text(&l).contains(SECRET) && !text(&l).contains("postgres") && !text(&l).contains("busybox"), "{l}");
        // a container whose image id is missing or empty makes no image visible
        let odd = json!([{ "Id": mine(), "Labels": { PROJECT_LABEL: "mine" } }, { "Id": cid("aa12"), "ImageID": "", "Labels": { PROJECT_LABEL: "mine" } }]);
        let seen = visible_from(&odd, &projects(&["mine"])).unwrap();
        assert!(seen.images.is_empty() && seen.containers.len() == 2);
        let mut l = image_list();
        filter_images(&mut l, Some(&seen.images)).unwrap();
        assert_eq!(l, json!([]));
    }

    #[test]
    fn networks_are_cut_to_allowed_projects_and_the_apps_own_network() {
        let mine_only = projects(&["mine"]);
        let visible: HashSet<String> = [mine()].into_iter().collect();
        let names = |l: &Value| l.as_array().unwrap().iter().map(|n| n["Name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let mut l = Value::Array(networks());
        filter_networks(&mut l, &mine_only, Some(&visible)).unwrap();
        assert_eq!(names(&l), vec!["mine_default", "mine-net"], "its compose network and the one the core made for it");
        assert_eq!(l[0]["Containers"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(), vec![mine()]);
        let s = text(&l);
        assert!(!s.contains("other_default") && !s.contains(&net_other()) && !s.contains(&net_bridge()), "{s}");
        assert!(!s.contains(SECRET) && !s.contains(HOSTMARK), "{s}");
        let mut l = Value::Array(networks());
        filter_networks(&mut l, &Allowed::All, None).unwrap();
        assert_eq!(names(&l), vec!["mine_default", "other_default", "mine-net", "bridge"]);
        assert_eq!(l[0]["Containers"].as_object().unwrap().len(), 3, "All: members as they are");
        assert!(!text(&l).contains(SECRET) && !text(&l).contains(HOSTMARK));
        // the rule itself
        assert!(mine_only.sees_network(Some(&json!({ APP_LABEL: "mine" }))));
        assert!(mine_only.sees_network(Some(&json!({ PROJECT_LABEL: "mine" }))));
        for hidden in [json!({ APP_LABEL: "other" }), json!({ PROJECT_LABEL: "other", APP_LABEL: "other" }), json!({}), Value::Null, json!({ APP_LABEL: 1 }), json!([APP_LABEL, "mine"])] {
            assert!(!mine_only.sees_network(Some(&hidden)), "{hidden}");
        }
        assert!(!mine_only.sees_network(None));
        assert!(Allowed::All.sees_network(None));
        assert!(!mine_only.sees(Some(&json!({ APP_LABEL: "mine" }))), "`cloudos.app` counts for networks only, not for containers or volumes");
        for bad in [json!({}), json!([{}]), json!([{ "Id": 1 }]), json!([1])] {
            assert!(filter_networks(&mut bad.clone(), &Allowed::All, None).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_networks_members_are_cut_to_the_view() {
        let visible: HashSet<String> = [mine()].into_iter().collect();
        let mut n = network();
        redact_network(&mut n, Some(&visible)).unwrap();
        assert_eq!(n["Containers"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(), vec![mine()]);
        assert!(!text(&n).contains("other-db-1") && !text(&n).contains(HOSTMARK), "{n}");
        assert!(n.get("Peers").is_none() && n.get("Services").is_none());
        assert_eq!(n["Options"]["com.docker.network.bridge.name"], json!("br-n1"));
        let mut n = network();
        redact_network(&mut n, None).unwrap();
        assert_eq!(n["Containers"].as_object().unwrap().len(), 3, "All sees every member");
        assert!(redact_network(&mut json!([]), None).is_err());
    }

    #[test]
    fn volumes_are_cut_to_the_view_and_lose_their_driver_options() {
        let mut v = volumes();
        filter_volumes(&mut v, &projects(&["mine"])).unwrap();
        assert_eq!(v["Volumes"].as_array().unwrap().len(), 1);
        assert_eq!(v["Volumes"][0]["Name"], json!("mine_data"));
        assert_eq!(v["Volumes"][0]["Options"], json!({}));
        assert_eq!(v["Volumes"][0]["Mountpoint"], json!(""));
        assert!(v["Volumes"][0].get("Status").is_none());
        assert_eq!(v["Warnings"], json!([]));
        assert!(!text(&v).contains(SECRET) && !text(&v).contains(HOSTMARK), "{v}");
        let mut v = volumes();
        filter_volumes(&mut v, &Allowed::All).unwrap();
        assert_eq!(v["Volumes"].as_array().unwrap().len(), 3);
        assert!(!text(&v).contains(SECRET));
        // Docker sends `"Volumes": null` when there are none
        let mut v = json!({ "Volumes": null, "Warnings": null });
        filter_volumes(&mut v, &Allowed::All).unwrap();
        for bad in [json!([]), json!({ "Volumes": {} }), json!({ "Volumes": [{ "Driver": "local" }] })] {
            assert!(filter_volumes(&mut bad.clone(), &Allowed::All).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_lifecycle_events_of_containers_in_the_view_pass() {
        let sees = |line: &str, a: &Allowed| filter_event(line.as_bytes(), a).map(|b| String::from_utf8(b).unwrap());
        let mine_start = event(&mine(), "mine-web-1", Some("mine"), "start");
        let out = sees(&mine_start, &projects(&["mine"])).expect("this app's start passes");
        assert!(out.ends_with('\n') && !out.contains(SECRET), "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!((v["Type"].clone(), v["Action"].clone(), v["Actor"]["ID"].clone()), (json!("container"), json!("start"), json!(mine())));
        assert_eq!(v["Actor"]["Attributes"]["name"], json!("mine-web-1"));
        assert_eq!(v["Actor"]["Attributes"]["homepage.widget.password"], json!(""));
        assert_eq!((v["status"].clone(), v["id"].clone(), v["from"].clone(), v["timeNano"].clone()), (json!("start"), json!(mine()), json!("nginx:1.27"), json!(1000)));
        for a in ["create", "stop", "die", "destroy", "restart", "pause", "unpause", "kill", "oom", "rename", "update", "health_status: healthy", "health_status: unhealthy", "health_status: starting"] {
            assert!(sees(&event(&mine(), "m", Some("mine"), a), &projects(&["mine"])).is_some(), "{a}");
        }
        for a in ["exec_create: sh -c \"echo secret\"", "exec_start: sh", "exec_die", "attach", "detach", "top", "export", "archive-path", "extract-to-dir", "copy", "commit", "resize", "prune", "Start", "start "] {
            assert!(sees(&event(&mine(), "m", Some("mine"), a), &Allowed::All).is_none(), "{a}");
        }
        assert!(sees(&event(&other(), "other-db-1", Some("other"), "start"), &projects(&["mine"])).is_none(), "another app's container");
        assert!(sees(&event(&loose(), "loose", None, "start"), &projects(&["mine"])).is_none(), "a container of no project");
        assert!(sees(&event(&loose(), "loose", None, "start"), &Allowed::All).is_some());
        for bad in [
            "".to_string(), "not json".into(), "[]".into(), "{}".into(), json!({ "Type": "image", "Action": "pull", "Actor": { "ID": "x" } }).to_string(),
            json!({ "Type": "network", "Action": "connect", "Actor": { "ID": "n1", "Attributes": { "container": mine(), PROJECT_LABEL: "mine" } } }).to_string(),
            json!({ "Type": "container", "Action": "start", "Actor": { "ID": mine(), "Attributes": [1] } }).to_string(),
            json!({ "Type": "container", "Action": "start", "Actor": { "ID": 1 } }).to_string(),
            json!({ "Type": "container", "Action": 1, "Actor": { "ID": mine() } }).to_string(),
            json!({ "Type": "container", "Action": "start" }).to_string(),
        ] {
            assert!(sees(&bad, &Allowed::All).is_none(), "{bad}");
        }
        // the line is rebuilt from known fields of known types: nothing else is passed on
        let extra = json!({ "Type": "container", "Action": "start", "Actor": { "ID": mine(), "Attributes": { PROJECT_LABEL: "mine" }, "Extra": SECRET }, "Extra": SECRET,
                            "time": SECRET, "timeNano": [SECRET], "scope": SECRET, "status": SECRET, "id": SECRET, "from": 1 }).to_string();
        let out = sees(&extra, &projects(&["mine"])).unwrap();
        assert!(!out.contains("Extra") && !out.contains(SECRET), "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!((v["status"].clone(), v["id"].clone()), (json!("start"), json!(mine())), "the old fields are filled from the checked ones");
        assert!(v.get("time").is_none() && v.get("scope").is_none() && v.get("from").is_none());
        // the actor's id is a container id the daemon gave; a line that names something else is dropped
        let odd = json!({ "Type": "container", "Action": "start", "Actor": { "ID": format!("{SECRET}-not-an-id"), "Attributes": {} } }).to_string();
        assert!(sees(&odd, &Allowed::All).is_none());
    }

    #[test]
    fn app_directories_never_leave_the_base_directory() {
        let views = DockerViews::new(PathBuf::from("/nonexistent/docker.sock"), PathBuf::from("/base"));
        assert_eq!(views.dir("mine"), PathBuf::from("/base/mine"));
        for bad in ["..", ".", "", "../etc", "a/b", "/etc", "a/../../x", "A", "-x", "x y", "ü", "a\0b", &"a".repeat(49), "_x", "x_", ".hidden"] {
            let d = views.dir(bad);
            assert_eq!(d.parent(), Some(Path::new("/base")), "{bad:?} → {}", d.display());
            let name = d.file_name().unwrap().to_str().unwrap();
            assert!(name != ".." && name != "." && !name.contains('/'), "{bad:?}");
            assert!(crate::service::validate_name(name).is_err(), "{bad:?} must not land in a valid app's directory ({name})");
        }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // Through a real view

    #[tokio::test]
    async fn every_served_route_answers_like_docker_with_and_without_a_version_prefix() {
        let r = rig().await;
        let id = mine();
        for prefix in ["", "/v1.47"] {
            let p = |s: &str| format!("{prefix}{s}");
            let ping = get(&r.mine(), &p("/_ping")).await;
            assert_eq!((ping.status, ping.text().as_str()), (200, "OK"));
            assert_eq!(ping.header("api-version"), Some("1.47"));
            assert_eq!(ping.header("ostype"), Some("linux"));
            assert_eq!(ping.header("content-type"), Some("text/plain; charset=utf-8"));
            assert_eq!(ping.header("x-leak"), None, "headers the view does not know are not passed on");
            let head = request(&r.mine(), "HEAD", &p("/_ping")).await;
            assert_eq!((head.status, head.header("api-version")), (200, Some("1.47")));
            assert!(head.body.is_empty());
            let version = get(&r.mine(), &p("/version")).await;
            assert_eq!((version.status, version.json()["ApiVersion"].clone()), (200, json!("1.47")));
            let checks: Vec<(String, Box<dyn Fn(&Value) -> bool>)> = vec![
                (p("/info"), Box::new(|v| v["Containers"] == json!(1) && v["NCPU"] == json!(8))),
                (p("/containers/json?all=1"), Box::new(|v| v.as_array().unwrap().len() == 1)),
                (p(&format!("/containers/{id}/json")), Box::new(|v| v["State"]["Status"] == json!("running"))),
                (p(&format!("/containers/{id}/stats?stream=0")), Box::new(|v| v["memory_stats"]["usage"] == json!(1000))),
                (p("/images/json"), Box::new(|v| v[0]["RepoTags"] == json!(["nginx:1.27"]))),
                (p("/images/nginx:1.27/json"), Box::new(|v| v["Id"] == json!(img_nginx()))),
                (p("/networks"), Box::new(|v| v.as_array().unwrap().len() == 2)),
                (p("/networks/mine_default"), Box::new(|v| v["Containers"].as_object().unwrap().len() == 1)),
                (p("/volumes"), Box::new(|v| v["Volumes"].as_array().unwrap().len() == 1)),
                (p("/volumes/mine_data"), Box::new(|v| v["Name"] == json!("mine_data"))),
            ];
            for (path, ok) in checks {
                let resp = get(&r.mine(), &path).await;
                assert_eq!(resp.status, 200, "{path}: {}", resp.text());
                assert_eq!(resp.header("content-type"), Some("application/json"), "{path}");
                assert_eq!(resp.header("api-version"), Some("1.47"), "{path}");
                if resp.header("transfer-encoding").is_none() {
                    assert_eq!(resp.header("content-length").map(|l| l.parse::<usize>().unwrap()), Some(resp.body.len()), "{path}: a fresh length");
                }
                assert!(ok(&resp.json()), "{path}: {}", resp.text());
                assert_clean(&resp, &path);
            }
            let logs = get(&r.mine(), &p(&format!("/containers/{id}/logs?stdout=1"))).await;
            assert_eq!((logs.status, logs.header("content-type")), (200, Some("application/vnd.docker.multiplexed-stream")));
            assert_eq!(logs.body, b"\x01\x00\x00\x00\x00\x00\x00\x0chello world\n");
        }
        // every request reached the daemon with the client's version prefix, or without one
        let targets = r.fake.targets();
        assert!(targets.contains(&"/v1.47/info".to_string()) && targets.contains(&"/info".to_string()), "{targets:?}");
        assert!(targets.contains(&format!("/v1.47/containers/{id}/logs?stdout=1")), "{targets:?}");
        assert_eq!(r.counters("mine").refused, 0);
    }

    #[tokio::test]
    async fn another_apps_container_is_invisible_everywhere_and_all_shows_it_still_redacted() {
        let r = rig().await;
        let hidden = [other(), loose()];
        let list = get(&r.mine(), "/containers/json?all=1").await;
        assert!(!list.text().contains("other-db-1") && !list.text().contains(&other()), "{}", list.text());
        for h in hidden.iter().map(String::as_str).chain(["other-db-1", "loose", "ab22", "cc"]) {
            for what in ["json", "logs?follow=1", "stats", "logs"] {
                let resp = get(&r.mine(), &format!("/containers/{h}/{what}")).await;
                assert_eq!(resp.status, 404, "{h}/{what}");
                assert_eq!(resp.json(), json!({ "message": format!("No such container: {h}") }), "exactly what Docker says for a container that is not there");
            }
        }
        // a container that is really not there looks the same
        let none = get(&r.mine(), "/containers/nosuch/json").await;
        assert_eq!((none.status, none.json()), (404, json!({ "message": "No such container: nosuch" })));
        // nothing but the scope checks reached the daemon for them: no logs or stats of a hidden container were asked for
        assert!(r.fake.targets().iter().all(|t| !t.contains("/logs") && !t.contains("/stats")), "{:?}", r.fake.targets());
        let net = get(&r.mine(), "/networks/mine_default").await;
        assert!(!net.text().contains("other-db-1") && !net.text().contains(&other()) && !net.text().contains(&loose()), "{}", net.text());
        let vols = get(&r.mine(), "/volumes").await;
        assert!(!vols.text().contains("other_data") && !vols.text().contains("anon1"), "{}", vols.text());
        assert_eq!(get(&r.mine(), "/volumes/other_data").await.status, 404);
        assert_eq!(get(&r.mine(), "/volumes/anon1").await.status, 404);
        let (mut s, got) = open_stream(&r.mine(), "/events", b"health_status").await;
        let got = String::from_utf8_lossy(&got).into_owned();
        assert!(got.contains("\"start\"") && got.contains("\"die\""), "{got}");
        assert!(!got.contains("other-db-1") && !got.contains(&other()) && !got.contains("\"loose\""), "{got}");
        drop(s.shutdown().await);
        // the refusals were counted: 4 refs × 4 routes … plus the volumes
        let c = r.counters("mine");
        assert!(c.refused >= 18, "{c:?}");

        // Allowed::All shows them all — still rewritten
        r.views.open("mine", Allowed::All).await.unwrap();
        let list = get(&r.mine(), "/containers/json?all=1").await;
        assert_eq!(list.json().as_array().unwrap().len(), 3);
        assert_clean(&list, "list with All");
        for h in &hidden {
            let i = get(&r.mine(), &format!("/containers/{h}/json")).await;
            assert_eq!(i.status, 200);
            assert_clean(&i, "inspect with All");
            assert_eq!(get(&r.mine(), &format!("/containers/{h}/logs")).await.status, 200);
        }
        let net = get(&r.mine(), "/networks/mine_default").await;
        assert_eq!(net.json()["Containers"].as_object().unwrap().len(), 3);
        assert_eq!(get(&r.mine(), "/volumes").await.json()["Volumes"].as_array().unwrap().len(), 3);
        let (_s, got) = open_stream(&r.mine(), "/events", b"health_status").await;
        let got = String::from_utf8_lossy(&got).into_owned();
        assert!(got.contains("other-db-1") && got.contains("\"loose\""), "{got}");
        assert!(!got.contains(SECRET), "{got}");
    }

    /// What the daemon was asked for one client request, from a clean record.
    async fn upstream_calls(r: &Rig, path: &str) -> (Resp, Vec<String>) {
        r.fake.forget();
        let resp = get(&r.mine(), path).await;
        (resp, r.fake.targets())
    }

    #[tokio::test]
    async fn another_apps_network_is_absent_from_the_list_and_not_found_on_inspect() {
        let r = rig().await;
        let all = "/containers/json?all=1".to_string();
        let (list, calls) = upstream_calls(&r, "/networks").await;
        let names: Vec<Value> = list.json().as_array().unwrap().iter().map(|n| n["Name"].clone()).collect();
        assert_eq!(names, vec![json!("mine_default"), json!("mine-net")]);
        assert_clean(&list, "/networks");
        assert_eq!(calls, vec!["/networks".to_string(), all.clone()], "the networks and one container list, however many there are");
        // the network the core made for the app (only `cloudos.app`), by name, id and id prefix; its compose network too
        for reference in ["mine-net".to_string(), net_core(), "d3d3".into(), "mine_default".into(), net_mine(), "e1".into()] {
            let (n, calls) = upstream_calls(&r, &format!("/networks/{reference}")).await;
            assert_eq!(n.status, 200, "{reference}: {}", n.text());
            assert_clean(&n, &reference);
            assert_eq!(calls, vec![format!("/networks/{reference}"), all.clone()], "the inspect is the check: no second request for the network");
        }
        // another app's network and one of no project, by name, id and id prefix: exactly like one that is not there
        let refused = r.counters("mine").refused;
        let hidden = ["other_default".to_string(), net_other(), "e2e2".into(), "bridge".into(), net_bridge(), "f4".into()];
        for reference in &hidden {
            let (n, calls) = upstream_calls(&r, &format!("/networks/{reference}")).await;
            assert_eq!((n.status, n.json()), (404, json!({ "message": format!("No such network: {reference}") })), "{reference}");
            assert_clean(&n, reference);
            assert_eq!(calls, vec![format!("/networks/{reference}")], "{reference}: one request");
        }
        assert_eq!(r.counters("mine").refused, refused + hidden.len() as u64, "hidden ones are refusals");
        for reference in ["nosuch", "e"] {
            // not there, and a prefix both ours and another app's start with: the daemon's own words are not passed on
            let n = get(&r.mine(), &format!("/networks/{reference}")).await;
            assert_eq!((n.status, n.json()), (404, json!({ "message": format!("No such network: {reference}") })), "{reference}");
        }

        // All: every network, members as they are, still rewritten
        r.views.open("mine", Allowed::All).await.unwrap();
        let (list, calls) = upstream_calls(&r, "/networks").await;
        assert_eq!(list.json().as_array().unwrap().len(), 4);
        assert_clean(&list, "/networks with All");
        assert_eq!(calls, vec!["/networks".to_string()], "All needs no container list");
        for reference in hidden.iter().chain(["mine-net".to_string()].iter()) {
            let (n, calls) = upstream_calls(&r, &format!("/networks/{reference}")).await;
            assert_eq!(n.status, 200, "{reference}");
            assert_clean(&n, reference);
            assert_eq!(calls.len(), 1);
        }
        assert_eq!(get(&r.mine(), "/networks/mine_default").await.json()["Containers"].as_object().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn another_apps_image_is_absent_from_the_list_and_not_found_on_inspect() {
        let r = rig().await;
        let all = "/containers/json?all=1".to_string();
        let (list, calls) = upstream_calls(&r, "/images/json").await;
        assert_eq!(list.json().as_array().unwrap().iter().map(|i| i["Id"].clone()).collect::<Vec<_>>(), vec![json!(img_nginx())], "nginx, run by this app's container (and a hidden one)");
        assert_clean(&list, "/images/json");
        assert!(!list.text().contains("postgres") && !list.text().contains("busybox"));
        assert_eq!(calls, vec!["/images/json".to_string(), all.clone()]);
        let nginx_hex = img_nginx()["sha256:".len()..].to_string();
        for reference in ["nginx:1.27".to_string(), img_nginx(), nginx_hex.clone(), "1a11".into(), "sha256:1a".into()] {
            let (i, calls) = upstream_calls(&r, &format!("/v1.47/images/{reference}/json")).await;
            assert_eq!((i.status, i.json()["Id"].clone()), (200, json!(img_nginx())), "{reference}: {}", i.text());
            assert_clean(&i, &reference);
            assert_eq!(calls, vec![format!("/v1.47{all}"), format!("/v1.47/images/{reference}/json")]);
        }
        // another app's image and one nobody runs, by tag, id and prefix; not there and an ambiguous prefix: all alike, at
        // the same cost (the container list is asked first, whatever the image is)
        let refused = r.counters("mine").refused;
        let hidden = ["postgres:16".to_string(), img_postgres(), "1b22".into(), "sha256:1b".into(), "busybox:1".into(), img_busybox(), "3c".into()];
        for reference in hidden.iter().chain(["nosuch:1".to_string(), "1".into()].iter()) {
            let (i, calls) = upstream_calls(&r, &format!("/images/{reference}/json")).await;
            assert_eq!((i.status, i.json()), (404, json!({ "message": format!("No such image: {reference}") })), "{reference}");
            assert_clean(&i, reference);
            assert_eq!(calls, vec![all.clone(), format!("/images/{reference}/json")], "{reference}");
        }
        assert_eq!(r.counters("mine").refused, refused + hidden.len() as u64, "hidden ones are refusals, not-there ones are not");
        assert_eq!(get(&r.mine(), "/info").await.json()["Images"], json!(1));

        // All: every image, still rewritten, no container list needed
        r.views.open("mine", Allowed::All).await.unwrap();
        let (list, calls) = upstream_calls(&r, "/images/json").await;
        assert_eq!(list.json().as_array().unwrap().len(), 3);
        assert_clean(&list, "/images/json with All");
        assert_eq!(calls, vec!["/images/json".to_string()]);
        for reference in &hidden {
            let (i, calls) = upstream_calls(&r, &format!("/images/{reference}/json")).await;
            assert_eq!(i.status, 200, "{reference}");
            assert_clean(&i, reference);
            assert_eq!(calls, vec![format!("/images/{reference}/json")]);
        }
        assert_eq!(get(&r.mine(), "/info").await.json()["Images"], json!(41));
    }

    /// An answer as bytes, without the `date` header (the only thing that may differ between two answers a second apart).
    fn without_date(raw: &[u8]) -> Vec<u8> {
        let text = String::from_utf8_lossy(raw);
        text.split("\r\n").filter(|l| !l.to_ascii_lowercase().starts_with("date:")).collect::<Vec<_>>().join("\r\n").into_bytes()
    }

    /// Everything a stream brings in `wait` (head included), for comparing two streams.
    async fn read_for(sock: &Path, path: &str, wait: Duration) -> Vec<u8> {
        let mut s = UnixStream::connect(sock).await.unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: docker\r\n\r\n").as_bytes()).await.unwrap();
        let mut got = Vec::new();
        let mut buf = vec![0u8; 65536];
        let until = tokio::time::Instant::now() + wait;
        while let Ok(Ok(n)) = tokio::time::timeout_at(until, s.read(&mut buf)).await {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
        got
    }

    fn with_filter(path: &str, key: &str, value: &str) -> String {
        let sep = if path.contains('?') { '&' } else { '?' };
        format!("{path}{sep}filters={}", urlencoding::encode(&json!({ key: [value] }).to_string()))
    }

    /// `before`/`since` of the container list are resolved by the daemon as a container id or name, and a list with
    /// one that is not there fails with "No such container" — 200 or 404 told whether a hidden container exists. The
    /// view no longer passes them on (nor `ancestor`, nor the legacy parameters, nor the image list's
    /// `before`/`since`): hidden and missing give the same bytes.
    #[tokio::test]
    async fn a_list_filter_does_not_tell_which_hidden_containers_exist() {
        let r = rig().await;
        // the fake daemon does what moby does: asked directly, it tells
        for k in ["before", "since"] {
            assert_eq!(get(&r.fake.sock, &with_filter("/containers/json?all=1", k, "other-db-1")).await.status, 200, "{k}");
            assert_eq!(get(&r.fake.sock, &with_filter("/containers/json?all=1", k, "nothing-here")).await.status, 404, "{k}");
            assert_eq!(get(&r.fake.sock, &with_filter("/images/json", k, "postgres:16")).await.status, 200, "{k}");
            assert_eq!(get(&r.fake.sock, &with_filter("/images/json", k, "nothing:1")).await.status, 404, "{k}");
        }
        assert_eq!(get(&r.fake.sock, &with_filter("/containers/json?all=1", "ancestor", "postgres:16")).await.json().as_array().unwrap().len(), 1);
        r.fake.forget();
        // through the view: one answer, whatever the reference is
        let refs = ["other-db-1".to_string(), other(), "ab22".into(), "loose".into(), "nothing-here".into(), "mine-web-1".into(), "postgres:16".into(), "nothing:1".into()];
        for k in ["before", "since", "ancestor"] {
            let mut answers = Vec::new();
            for v in &refs {
                let resp = get(&r.mine(), &with_filter("/containers/json?all=1", k, v)).await;
                assert_eq!(resp.status, 200, "{k}={v}: {}", resp.text());
                assert_eq!(resp.json().as_array().unwrap().iter().map(|c| c["Id"].clone()).collect::<Vec<_>>(), vec![json!(mine())]);
                answers.push(without_date(&resp.raw));
            }
            assert!(answers.windows(2).all(|w| w[0] == w[1]), "{k}: the answers differ");
        }
        for q in ["before=other-db-1", "before=nothing-here", "since=other-db-1", "since=nothing-here"] {
            let resp = get(&r.mine(), &format!("/containers/json?all=1&{q}")).await;
            assert_eq!((resp.status, resp.json().as_array().unwrap().len()), (200, 1), "{q}");
        }
        let images: Vec<Vec<u8>> = {
            let mut v = Vec::new();
            for (k, reference) in [("before", "postgres:16"), ("before", "nothing:1"), ("since", "busybox:1"), ("since", "nothing:1")] {
                let resp = get(&r.mine(), &with_filter("/images/json", k, reference)).await;
                assert_eq!(resp.status, 200);
                v.push(without_date(&resp.raw));
            }
            v
        };
        assert!(images.windows(2).all(|w| w[0] == w[1]), "the image list's answers differ");
        // none of them reached the daemon
        for t in r.fake.targets() {
            for k in ["before", "since", "ancestor"] {
                assert!(!t.contains(k), "{t}");
            }
        }
    }

    /// `manifests` of images is no longer passed on, and what names or counts containers in an image (or a volume)
    /// answer is gone even when a daemon sends it anyway.
    #[tokio::test]
    async fn image_manifests_and_counts_do_not_name_hidden_containers() {
        assert!(!query_keys(&Route::ImageList).contains(&"manifests") && !query_keys(&Route::ImageInspect("x".into())).contains(&"manifests"));
        let manifest = json!([{ "ID": "sha256:2222", "Kind": "image", "ImageData": { "Platform": { "os": "linux" }, "Containers": [other()] } }]);
        let mut list = json!([{ "Id": "sha256:1111", "RepoTags": ["postgres:16"], "Containers": 2, "Manifests": manifest }]);
        filter_images(&mut list, Some(&["sha256:1111".to_string()].into_iter().collect())).unwrap();
        assert!(list[0]["Manifests"][0]["ImageData"].get("Containers").is_none());
        assert_eq!((list[0]["Manifests"][0]["ImageData"]["Platform"].clone(), list[0]["Containers"].clone()), (json!({ "os": "linux" }), json!(-1)), "the rest of the manifest stays; the count is Docker's \"not counted\"");
        let mut list = json!([{ "Id": "sha256:1111", "Containers": 2, "Manifests": manifest }]);
        filter_images(&mut list, None).unwrap();
        assert_eq!(list[0]["Containers"], json!(2), "All sees every container: the count stays");
        assert!(list[0]["Manifests"][0]["ImageData"].get("Containers").is_none());
        let mut one = json!({ "Id": "sha256:1111", "Container": other(), "Manifests": manifest });
        redact_image_inspect(&mut one).unwrap();
        assert!(one["Manifests"][0]["ImageData"].get("Containers").is_none());
        assert_eq!(one["Container"], json!(""));
        let mut vol = volume("mine_data", Some("mine"));
        redact_volume(&mut vol).unwrap();
        assert!(vol.get("UsageData").is_none());

        // through the view: the fake sends manifests, counts and the committed-from container whatever is asked
        let r = rig().await;
        for p in ["/images/json?manifests=1", "/images/json", "/v1.47/images/nginx:1.27/json?manifests=1", "/images/nginx:1.27/json", "/volumes", "/volumes/mine_data"] {
            let resp = get(&r.mine(), p).await;
            assert_eq!(resp.status, 200, "{p}");
            assert_clean(&resp, p);
            assert!(find(&resp.raw, other().as_bytes()).is_none(), "{p}: a hidden container's id reached the app");
            assert!(find(&resp.raw, b"RefCount").is_none(), "{p}");
        }
        assert_eq!(get(&r.mine(), "/images/json").await.json()[0]["Containers"], json!(-1));
        assert!(r.fake.targets().iter().all(|t| !t.contains("manifests")), "{:?}", r.fake.targets());
        r.views.open("mine", Allowed::All).await.unwrap();
        let all = get(&r.mine(), "/images/json?manifests=1").await;
        assert!(all.json().as_array().unwrap().iter().all(|i| i["Containers"] == json!(2)));
        assert_clean(&all, "/images/json with All");
    }

    /// Every `filters` key the view passes on, on every list route and on events: a value naming only what the app may
    /// not see and a value naming nothing give byte-identical answers. The fake daemon applies the filters the way
    /// Docker's matching filters do, and is shown (asked directly) to answer the two values differently.
    #[tokio::test]
    async fn every_accepted_filter_key_answers_a_hidden_and_a_missing_reference_byte_for_byte() {
        let r = rig().await;
        let routes = [
            (Route::ContainerList, "/containers/json?all=1", "other-db-1", "com.docker.compose.project=other"),
            (Route::ImageList, "/images/json", "postgres", "org.opencontainers.image.title=postgres:16"),
            (Route::NetworkList, "/networks", "other_default", "com.docker.compose.project=other"),
            (Route::VolumeList, "/volumes", "other_data", "com.docker.compose.project=other"),
            (Route::Events, "/events", "other-db-1", "com.docker.compose.project=other"),
        ];
        let missing = "nothing-here";
        let mut walked = 0;
        for (route, path, token, label) in routes {
            for key in filter_keys(&route) {
                let hidden = if *key == "label" { label } else { token };
                let stream = route == Route::Events;
                // the daemon itself tells them apart (only `status` matches nothing either way in the fake)
                if *key != "status" {
                    let (h, m) = if stream {
                        (read_for(&r.fake.sock, &with_filter(path, key, hidden), Duration::from_millis(100)).await, read_for(&r.fake.sock, &with_filter(path, key, missing), Duration::from_millis(100)).await)
                    } else {
                        (get(&r.fake.sock, &with_filter(path, key, hidden)).await.body, get(&r.fake.sock, &with_filter(path, key, missing)).await.body)
                    };
                    let token_seen = |b: &[u8]| find(b, token.as_bytes()).is_some();
                    assert!(token_seen(&h) && !token_seen(&m), "{path} {key}: the fake does not tell them apart, the check would prove nothing");
                }
                r.fake.forget();
                let (h, m) = if stream {
                    (read_for(&r.mine(), &with_filter(path, key, hidden), Duration::from_millis(100)).await, read_for(&r.mine(), &with_filter(path, key, missing), Duration::from_millis(100)).await)
                } else {
                    (get(&r.mine(), &with_filter(path, key, hidden)).await.raw, get(&r.mine(), &with_filter(path, key, missing)).await.raw)
                };
                assert!(h.starts_with(b"HTTP/1.1 200 "), "{path} {key}: {}", String::from_utf8_lossy(&h));
                assert_eq!(String::from_utf8_lossy(&without_date(&h)), String::from_utf8_lossy(&without_date(&m)), "{path} {key}");
                assert!(find(&h, token.as_bytes()).is_none(), "{path} {key}: {}", String::from_utf8_lossy(&h));
                // and the key really went to the daemon (the walk is not over keys the view drops)
                let sent = r.fake.targets();
                assert!(sent.iter().filter(|t| t.contains(&format!("%22{key}%22"))).count() >= 2, "{path} {key}: {sent:?}");
                walked += 1;
            }
        }
        assert_eq!(walked, [Route::ContainerList, Route::ImageList, Route::NetworkList, Route::VolumeList, Route::Events].iter().map(|r| filter_keys(r).len()).sum::<usize>());
        eventually("the event streams are closed", || r.fake.open_streams() == 0).await;
    }

    #[tokio::test]
    async fn no_planted_secret_reaches_the_client_on_any_served_route() {
        let r = rig().await;
        r.views.open("mine", Allowed::All).await.unwrap();
        let id = mine();
        for p in [
            "/info".to_string(), "/v1.47/info".into(), "/containers/json?all=1".into(), "/containers/json?all=1&size=1".into(), format!("/containers/{id}/json"),
            format!("/containers/{id}/json?size=1"), format!("/containers/{}/json", other()), "/containers/other-db-1/json".into(), "/images/json".into(),
            "/images/nginx:1.27/json".into(), "/networks".into(), "/networks/mine_default".into(), "/volumes".into(), "/volumes/mine_data".into(), "/volumes/other_data".into(),
            "/_ping".into(), "/version".into(), format!("/containers/{id}/stats?stream=0"), format!("/containers/{id}/logs?details=1&stdout=1"),
            "/images/postgres:16/json".into(), "/images/busybox:1/json".into(), "/networks/other_default".into(), "/networks/bridge".into(), "/networks/mine-net".into(),
        ] {
            let resp = get(&r.mine(), &p).await;
            assert_eq!(resp.status, 200, "{p}: {}", resp.text());
            assert_clean(&resp, &p);
        }
        // the events stream: the exec command line, the labels, a line that does not parse
        let (_s, got) = open_stream(&r.mine(), "/events", b"health_status").await;
        let resp = Resp { status: 200, headers: vec![], body: got.clone(), raw: got };
        assert_clean(&resp, "/events");
        // and `details` never reached the daemon
        assert!(r.fake.targets().iter().all(|t| !t.contains("details")), "{:?}", r.fake.targets());
    }

    #[tokio::test]
    async fn refused_requests_never_reach_the_daemon() {
        let r = rig().await;
        let id = mine();
        let mut cases: Vec<(Vec<u8>, &[u16])> = Vec::new();
        let line = |m: &str, p: &str| format!("{m} {p} HTTP/1.1\r\nHost: docker\r\nConnection: close\r\n\r\n").into_bytes();
        for p in DENIED {
            cases.push((line("GET", &p.replace("{id}", &id)), &[403]));
        }
        for m in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            for p in ["/containers/json", &format!("/containers/{id}/json"), &format!("/containers/{id}"), &format!("/containers/{id}/stop"), &format!("/containers/{id}/exec"), "/images/create?fromImage=x", "/build", "/_ping"] {
                cases.push((line(m, p), &[403]));
            }
        }
        cases.push((line("HEAD", &format!("/containers/{id}/archive?path=/")), &[403]));
        for p in [
            "/containers/x/../y/json", "//containers/json", "/containers/%2e%2e/json", "/containers/x%2Fexport", &format!("/containers/{id}%2Fexport"), "/v1.47/../v1.47/containers/json",
            &format!("/containers/{}/json", "a".repeat(5000)), "/containers/x%00/json", "/containers/x\\y/json", "/containers/json?filters=%zz",
            &format!("/containers/{id}/logs?follow=1&tail=%0a"),
        ] {
            cases.push((line("GET", p), &[400, 403]));
        }
        // bytes hyper itself refuses: NUL and a raw space in the target, an absolute target, a head over the buffer
        cases.push((b"GET /containers/x\0/json HTTP/1.1\r\nHost: docker\r\n\r\n".to_vec(), &[400]));
        cases.push((b"GET /containers/a b/json HTTP/1.1\r\nHost: docker\r\n\r\n".to_vec(), &[400]));
        cases.push((b"GET http://docker/containers/json HTTP/1.1\r\nHost: docker\r\nConnection: close\r\n\r\n".to_vec(), &[400]));
        cases.push((format!("GET /containers/json HTTP/1.1\r\nHost: docker\r\nX-Big: {}\r\n\r\n", "a".repeat(20 << 10)).into_bytes(), &[431, 0]));
        // upgrades (attach, exec over a hijacked connection), and bodies
        cases.push((b"GET /containers/json HTTP/1.1\r\nHost: docker\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n".to_vec(), &[403]));
        cases.push((b"GET /containers/json HTTP/1.1\r\nHost: docker\r\nUpgrade: tcp\r\n\r\n".to_vec(), &[403]));
        cases.push((format!("POST /containers/{id}/attach?stream=1&stdin=1 HTTP/1.1\r\nHost: docker\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n").into_bytes(), &[403]));
        cases.push((b"GET /containers/json HTTP/1.1\r\nHost: docker\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(), &[400]));
        cases.push((b"GET /containers/json HTTP/1.1\r\nHost: docker\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n".to_vec(), &[400]));
        cases.push((b"GET /containers/json HTTP/1.1\r\nHost: docker\r\nContent-Length: 100\r\n\r\n".to_vec(), &[400]));
        for (req, statuses) in &cases {
            let resp = send_raw(&r.mine(), req).await;
            let shown = String::from_utf8_lossy(&req[..req.len().min(120)]).into_owned();
            assert!(statuses.contains(&resp.status), "{shown}: {} {}", resp.status, resp.text());
            if !resp.body.is_empty() {
                assert!(resp.json()["message"].is_string(), "{shown}: Docker's error shape");
            }
        }
        assert!(r.fake.seen().is_empty(), "the daemon was asked: {:?}", r.fake.targets());
        let c = r.counters("mine");
        assert!(c.refused as usize >= cases.len() - 5, "{c:?}");
        assert_eq!(c.served, 0);
    }

    #[tokio::test]
    async fn the_body_of_a_refused_request_is_not_read_as_the_next_request() {
        // request smuggling: a body that is another request must never be served (and never forwarded)
        let r = rig().await;
        let inner = "GET /containers/json HTTP/1.1\r\nHost: docker\r\n\r\n";
        let req = format!("GET /_ping HTTP/1.1\r\nHost: docker\r\nContent-Length: {}\r\n\r\n{inner}", inner.len());
        let mut s = UnixStream::connect(r.mine()).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let first = read_resp(&mut s, false).await;
        assert_eq!(first.status, 400);
        // whatever comes next (the end of the connection, or nothing), it is not an answer to the smuggled request
        let mut buf = vec![0u8; 4096];
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(500), s.read(&mut buf)).await {
            assert!(find(&buf[..n], b" 200 ").is_none(), "{}", String::from_utf8_lossy(&buf[..n]));
        }
        assert!(r.fake.seen().is_empty(), "{:?}", r.fake.targets());
    }

    #[tokio::test]
    async fn pipelined_requests_are_judged_one_by_one() {
        let r = rig().await;
        let id = mine();
        let mut s = UnixStream::connect(r.mine()).await.unwrap();
        let reqs = format!(
            "GET /_ping HTTP/1.1\r\nHost: docker\r\n\r\nGET /containers/{id}/export HTTP/1.1\r\nHost: docker\r\n\r\nGET /containers/other-db-1/json HTTP/1.1\r\nHost: docker\r\n\r\nGET /containers/json HTTP/1.0\r\nHost: docker\r\n\r\n"
        );
        s.write_all(reqs.as_bytes()).await.unwrap();
        // the last one is HTTP/1.0: the view closes the connection after it
        let mut all = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut all)).await.unwrap().unwrap();
        let text = String::from_utf8_lossy(&all).into_owned();
        let statuses: Vec<&str> = text.match_indices("HTTP/1.").map(|(i, _)| &text[i + 9..i + 12]).collect();
        assert_eq!(statuses, ["200", "403", "404", "200"], "{text}");
        assert_eq!(r.fake.targets(), vec!["/_ping".to_string(), "/containers/other-db-1/json".into(), "/containers/json".into()], "the export was never asked for");
    }

    #[tokio::test]
    async fn only_accept_and_user_agent_of_the_client_reach_the_daemon() {
        let r = rig().await;
        let req = "GET /v1.47/containers/json HTTP/1.1\r\nHost: evil.example\r\nAccept: application/json\r\nUser-Agent: Docker-Client/28.0.0 (linux)\r\nAuthorization: Bearer x\r\nX-Registry-Auth: e30=\r\nCookie: a=b\r\nAccept-Encoding: gzip\r\nX-Forwarded-For: 1.2.3.4\r\nConnection: close\r\n\r\n";
        assert_eq!(send_raw(&r.mine(), req.as_bytes()).await.status, 200);
        let seen = r.fake.seen();
        assert_eq!(seen.len(), 1);
        let mut names: Vec<&str> = seen[0].headers.iter().map(|(k, _)| k.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["accept", "host", "user-agent"]);
        assert!(seen[0].headers.contains(&("host".to_string(), "docker".to_string())));
        assert!(seen[0].headers.contains(&("user-agent".to_string(), "Docker-Client/28.0.0 (linux)".to_string())));
        assert_eq!(seen[0].method, "GET");
    }

    #[tokio::test]
    async fn a_container_is_found_by_name_id_or_prefix_and_the_forwarded_request_uses_its_full_id() {
        let r = rig().await;
        let id = mine();
        for reference in [id.as_str(), "mine-web-1", "aa11", "aa1100000000", "aa"] {
            for what in ["logs?stdout=1", "stats?stream=0"] {
                r.fake.forget();
                let resp = get(&r.mine(), &format!("/v1.47/containers/{reference}/{what}")).await;
                assert_eq!(resp.status, 200, "{reference}/{what}: {}", resp.text());
                let t = r.fake.targets();
                assert_eq!(t, vec![format!("/v1.47/containers/{reference}/json"), format!("/v1.47/containers/{id}/{what}")], "the check by the reference, the use by the full id");
            }
            let i = get(&r.mine(), &format!("/containers/{reference}/json")).await;
            assert_eq!((i.status, i.json()["Id"].clone()), (200, json!(id)));
        }
        // `a` is ambiguous: ours and another app's share it — answered like a container that is not there, so the app does
        // not learn that a hidden one starts with it
        let amb = get(&r.mine(), "/containers/a/json").await;
        assert_eq!((amb.status, amb.json()), (404, json!({ "message": "No such container: a" })));
        // the daemon's other errors are passed on in Docker's shape (an API version it does not take)
        r.fake.mode(Mode::BadVersion);
        let old = get(&r.mine(), "/v1.12/containers/aa11/json").await;
        assert_eq!(old.status, 400);
        assert!(old.json()["message"].as_str().unwrap().starts_with("client version 1.12 is too old"));
    }

    #[tokio::test]
    async fn logs_follow_streams_and_a_client_that_leaves_closes_the_daemons_stream() {
        let r = rig().await;
        let (s, got) = open_stream(&r.mine(), "/containers/mine-web-1/logs?follow=1&stdout=1&details=1", b"hello world\n").await;
        let head = String::from_utf8_lossy(&got).to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 200") && head.contains("content-type: application/vnd.docker.multiplexed-stream"), "{head}");
        // more lines keep coming
        let (s, _) = {
            let mut s = s;
            let mut buf = vec![0u8; 4096];
            let mut more = Vec::new();
            while more.windows(12).filter(|w| *w == b"hello world\n").count() < 3 {
                let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await.unwrap().unwrap();
                assert!(n > 0);
                more.extend_from_slice(&buf[..n]);
            }
            (s, more)
        };
        assert_eq!(r.fake.open_streams(), 1);
        assert!(r.fake.targets().iter().all(|t| !t.contains("details")), "{:?}", r.fake.targets());
        drop(s);
        eventually("the daemon's stream is closed when the client leaves", || r.fake.open_streams() == 0).await;
        // and the permit of the stream is back: as many new streams as the limit allows
        let mut open = Vec::new();
        for _ in 0..Limits::default().streams {
            open.push(open_stream(&r.mine(), "/containers/aa11/stats", b"memory_stats").await.0);
        }
        let busy = get(&r.mine(), "/containers/aa11/logs?follow=1").await;
        assert_eq!(busy.status, 429, "{}", busy.text());
        drop(open);
        eventually("all streams closed", || r.fake.open_streams() == 0).await;
        eventually("permits are back", || r.views.inner.apps.lock().unwrap()["mine"].streams.available_permits() == Limits::default().streams).await;
        assert_eq!(get(&r.mine(), "/containers/aa11/logs").await.status, 200);
    }

    #[tokio::test]
    async fn streams_and_connections_leave_no_task_behind() {
        let r = rig().await;
        let alive = || tokio::runtime::Handle::current().metrics().num_alive_tasks();
        // the accept loops of the view and of the fake daemon
        let before = alive();
        let (logs, _) = open_stream(&r.mine(), "/containers/aa11/logs?follow=1", b"hello world\n").await;
        let (events, _) = open_stream(&r.mine(), "/events", b"health_status").await;
        assert_eq!(get(&r.mine(), "/containers/aa11/logs").await.status, 200, "a stream the daemon ends by itself");
        assert_eq!(get(&r.mine(), "/containers/json").await.status, 200);
        assert!(alive() > before);
        drop((logs, events));
        eventually("every task of the requests is gone (the view's connections, its connections to the daemon, the fake's)", || alive() == before).await;
        assert_eq!(r.fake.open_streams(), 0);
    }

    #[test]
    fn refusals_are_told_in_the_log_once_a_minute_and_counted_every_time() {
        let a = AppState::new("mine", &Limits::default());
        a.refuse("GET /a", "x");
        let first = lock(&a.stats).last_warn;
        a.refuse("GET /b", "x");
        let s = lock(&a.stats);
        assert!(first.is_some() && s.last_warn == first, "no second warning within the minute");
        assert_eq!((s.refused, s.last_refused.as_deref()), (2, Some("GET /b")));
    }

    #[tokio::test]
    async fn close_ends_open_streams_removes_the_socket_and_keeps_the_directory() {
        let r = rig().await;
        let (mut logs, _) = open_stream(&r.mine(), "/containers/aa11/logs?follow=1", b"hello world\n").await;
        let (mut events, _) = open_stream(&r.mine(), "/events", b"health_status").await;
        let mut idle = UnixStream::connect(r.mine()).await.unwrap();
        eventually("two streams open at the daemon", || r.fake.open_streams() == 2).await;
        tokio::time::timeout(Duration::from_secs(5), r.views.close("mine")).await.expect("close is bounded").unwrap();
        stream_ends(&mut logs).await;
        stream_ends(&mut events).await;
        stream_ends(&mut idle).await;
        eventually("the daemon's streams are closed", || r.fake.open_streams() == 0).await;
        assert!(!r.mine().exists(), "the socket file is removed");
        assert!(r.views.dir("mine").is_dir(), "the directory stays (it is bind-mounted into the app)");
        assert!(UnixStream::connect(r.mine()).await.is_err());
        let c = r.counters("mine");
        assert!(!c.listening, "{c:?}");
        // closing again, or an app that was never open, is fine; a bad name is not
        r.views.close("mine").await.unwrap();
        r.views.close("never-opened").await.unwrap();
        assert!(r.views.close("../x").await.is_err());
        // and it opens again
        r.views.open("mine", projects(&["mine"])).await.unwrap();
        assert_eq!(get(&r.mine(), "/_ping").await.status, 200);
        assert!(r.counters("mine").listening);
    }

    #[tokio::test]
    async fn opening_again_changes_the_scope_without_closing_the_socket() {
        use std::os::unix::fs::MetadataExt;
        let r = rig().await;
        let inode = std::fs::metadata(r.mine()).unwrap().ino();
        // one keep-alive connection across the change
        let mut s = UnixStream::connect(r.mine()).await.unwrap();
        let ask = "GET /containers/json?all=1 HTTP/1.1\r\nHost: docker\r\n\r\n";
        s.write_all(ask.as_bytes()).await.unwrap();
        let before = read_resp(&mut s, false).await;
        assert_eq!(before.json().as_array().unwrap().iter().map(|c| c["Id"].clone()).collect::<Vec<_>>(), vec![json!(mine())]);
        let (mut logs, _) = open_stream(&r.mine(), "/containers/aa11/logs?follow=1", b"hello world\n").await;
        let (mut stats_other, _) = {
            r.views.open("mine", projects(&["mine", "other"])).await.unwrap();
            open_stream(&r.mine(), "/containers/other-db-1/stats", b"memory_stats").await
        };
        r.views.open("mine", projects(&["other"])).await.unwrap();
        s.write_all(ask.as_bytes()).await.unwrap();
        let after = read_resp(&mut s, false).await;
        assert_eq!(after.json().as_array().unwrap().iter().map(|c| c["Id"].clone()).collect::<Vec<_>>(), vec![json!(other())], "the same connection, the new scope");
        assert_eq!(std::fs::metadata(r.mine()).unwrap().ino(), inode, "the socket was not made anew");
        // a stream of a container that left the view ends; one that is still in it goes on
        stream_ends(&mut logs).await;
        let mut buf = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(5), stats_other.read(&mut buf)).await.unwrap().unwrap();
        assert!(n > 0 && find(&buf[..n], b"memory_stats").is_some());
        assert_eq!(get(&r.mine(), "/containers/aa11/json").await.status, 404);
        assert_eq!(get(&r.mine(), "/containers/other-db-1/json").await.status, 200);
    }

    #[tokio::test]
    async fn a_stale_socket_or_whatever_was_planted_in_its_place_does_not_stop_open() {
        use std::os::unix::fs::PermissionsExt;
        let fake = fake().await;
        let base = tempfile::tempdir().unwrap();
        let views = DockerViews::new(fake.sock.clone(), base.path().to_path_buf());
        // a socket file left by a previous run of the core
        let dir = views.dir("one");
        std::fs::create_dir_all(&dir).unwrap();
        drop(std::os::unix::net::UnixListener::bind(dir.join("docker.sock")).unwrap());
        views.open("one", Allowed::All).await.unwrap();
        assert_eq!(get(&dir.join("docker.sock"), "/_ping").await.status, 200);
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&dir), 0o755);
        assert_eq!(mode(&dir.join("docker.sock")), 0o666);
        // a link planted in place of the socket by whoever could write into the directory: replaced, never followed
        let victim = base.path().join("victim");
        std::fs::write(&victim, "keep").unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o600)).unwrap();
        let dir2 = views.dir("two");
        std::fs::create_dir_all(&dir2).unwrap();
        std::os::unix::fs::symlink(&victim, dir2.join("docker.sock")).unwrap();
        views.open("two", Allowed::All).await.unwrap();
        assert_eq!(get(&dir2.join("docker.sock"), "/_ping").await.status, 200);
        assert_eq!((std::fs::read_to_string(&victim).unwrap().as_str(), mode(&victim)), ("keep", 0o600), "the link's target is untouched");
        // a directory planted there, and a plain file
        let dir3 = views.dir("three");
        std::fs::create_dir_all(dir3.join("docker.sock/inner")).unwrap();
        views.open("three", Allowed::All).await.unwrap();
        assert_eq!(get(&dir3.join("docker.sock"), "/_ping").await.status, 200);
        // the socket file removed under a running view: the next open listens anew
        std::fs::remove_file(dir.join("docker.sock")).unwrap();
        views.open("one", Allowed::All).await.unwrap();
        assert_eq!(get(&dir.join("docker.sock"), "/_ping").await.status, 200);
        // the app's directory itself is a link: refused, nothing is made through it
        let elsewhere = base.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, views.dir("four")).unwrap();
        assert!(views.open("four", Allowed::All).await.is_err());
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
        // no staging directory is left behind
        let names: Vec<String> = std::fs::read_dir(base.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.starts_with(".bind-")), "{names:?}");
    }

    #[tokio::test]
    async fn bad_app_names_are_refused_by_open_and_close() {
        let fake = fake().await;
        let base = tempfile::tempdir().unwrap();
        let views = DockerViews::new(fake.sock.clone(), base.path().join("views"));
        for bad in ["", "..", ".", "../x", "a/b", "/etc", "A", "-x", "x_y", "x.y", &"a".repeat(49), "a\0b"] {
            assert!(views.open(bad, Allowed::All).await.is_err(), "{bad:?}");
            assert!(views.close(bad).await.is_err(), "{bad:?}");
        }
        assert!(!base.path().join("views").exists() || std::fs::read_dir(base.path().join("views")).unwrap().next().is_none(), "nothing was made for them");
        assert!(views.counters().is_empty());
    }

    #[tokio::test]
    async fn garbage_oversized_wrongly_shaped_and_hanging_answers_are_bounded() {
        let r = rig_with(Limits { request_timeout: Duration::from_millis(400), ..Limits::default() }).await;
        let id = mine();
        let rewritten = ["/info".to_string(), "/containers/json".into(), format!("/containers/{id}/json"), "/images/json".into(), "/images/x/json".into(), "/networks".into(), "/volumes".into(), "/volumes/mine_data".into()];
        for mode in [Mode::Garbage, Mode::Huge, Mode::WrongShape] {
            r.fake.mode(mode);
            for p in &rewritten {
                let resp = get(&r.mine(), p).await;
                if mode == Mode::WrongShape && (p.starts_with("/networks") || p.starts_with("/volumes/")) {
                    continue; // the fake has no wrong shape for these
                }
                assert_eq!(resp.status, 502, "{mode:?} {p}: {}", resp.text());
                assert!(resp.json()["message"].is_string());
                assert_clean(&resp, p);
                assert!(find(&resp.raw, b"<html>").is_none() && find(&resp.raw, b"1,1,1").is_none(), "nothing of the answer reaches the client");
            }
            eventually("no stream of the daemon is left open", || r.fake.open_streams() == 0).await;
        }
        // a daemon that never answers, or stops in the middle of an answer: a timeout, bounded
        for mode in [Mode::Hang, Mode::HangBody] {
            r.fake.mode(mode);
            for p in ["/containers/json", "/info", &format!("/containers/{id}/json"), "/_ping"] {
                let t = Instant::now();
                let resp = get(&r.mine(), p).await;
                assert_eq!(resp.status, 504, "{mode:?} {p}");
                assert!(t.elapsed() < Duration::from_secs(3), "{mode:?} {p}: {:?}", t.elapsed());
            }
        }
        // a daemon that is not there: 502 at once
        let base = tempfile::tempdir().unwrap();
        let views = DockerViews::new(base.path().join("no-docker.sock"), base.path().join("views"));
        views.open("x", Allowed::All).await.unwrap();
        let t = Instant::now();
        let resp = get(&views.dir("x").join(DockerViews::SOCKET_NAME), "/containers/json").await;
        assert_eq!(resp.status, 502);
        assert!(t.elapsed() < Duration::from_secs(1));
        views.close("x").await.unwrap();
    }

    #[tokio::test]
    async fn slow_and_idle_clients_and_clients_that_do_not_read_are_let_go() {
        let limits = Limits { header_timeout: Duration::from_millis(300), write_stall: Duration::from_millis(300), conns: 4, streams: 2, ..Limits::default() };
        let r = rig_with(limits).await;
        // connects and says nothing
        let mut idle = UnixStream::connect(r.mine()).await.unwrap();
        let t = Instant::now();
        stream_ends(&mut idle).await;
        assert!(t.elapsed() < Duration::from_secs(3));
        // sends its head a byte at a time, slower than the deadline
        let mut slow = UnixStream::connect(r.mine()).await.unwrap();
        let t = Instant::now();
        let mut cut = false;
        for b in b"GET /containers/json HTTP/1.1\r\nHost: docker\r\n\r\n" {
            if slow.write_all(&[*b]).await.is_err() {
                cut = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if !cut {
            let resp = read_resp(&mut slow, false).await;
            assert!(resp.status == 0 || resp.status == 408, "{resp:?}");
        }
        assert!(t.elapsed() < Duration::from_secs(4));
        assert!(r.fake.seen().is_empty(), "{:?}", r.fake.targets());
        // keeps a connection between requests: let go after the same deadline
        let mut keep = UnixStream::connect(r.mine()).await.unwrap();
        keep.write_all(b"GET /_ping HTTP/1.1\r\nHost: docker\r\n\r\n").await.unwrap();
        assert_eq!(read_resp(&mut keep, false).await.status, 200);
        stream_ends(&mut keep).await;
        // opens a stream that floods and never reads: the view lets it go, and the daemon's stream closes with it
        r.fake.mode(Mode::Flood);
        let mut flood = UnixStream::connect(r.mine()).await.unwrap();
        flood.write_all(b"GET /containers/aa11/logs?follow=1 HTTP/1.1\r\nHost: docker\r\n\r\n").await.unwrap();
        eventually("the flood started", || r.fake.open_streams() == 1).await;
        eventually("a client that does not read is let go", || r.fake.open_streams() == 0).await;
        drop(flood);
        // …but a quiet stream is not a stalled one: events that are all filtered out for longer than both deadlines, and a
        // client that reads the flood as it comes, stay connected
        r.fake.mode(Mode::Normal);
        let (mut quiet, _) = open_stream(&r.mine(), "/events", b"health_status").await;
        r.fake.mode(Mode::Flood);
        let mut reader = UnixStream::connect(r.mine()).await.unwrap();
        reader.write_all(b"GET /containers/aa11/logs?follow=1 HTTP/1.1\r\nHost: docker\r\n\r\n").await.unwrap();
        let t = Instant::now();
        let mut buf = vec![0u8; 1 << 20];
        let mut total = 0usize;
        while t.elapsed() < Duration::from_millis(900) {
            let n = tokio::time::timeout(Duration::from_secs(2), reader.read(&mut buf)).await.unwrap().unwrap();
            assert!(n > 0, "a client that reads is not let go");
            total += n;
        }
        assert!(total > 1 << 20, "{total}");
        assert_eq!(r.fake.open_streams(), 2, "both streams are still open at the daemon");
        assert!(tokio::time::timeout(Duration::from_millis(50), quiet.read(&mut buf)).await.is_err(), "the quiet stream is still open and quiet");
    }

    #[tokio::test]
    async fn a_connection_over_the_limit_is_closed_at_once() {
        let r = rig_with(Limits { conns: 4, ..Limits::default() }).await;
        let mut held = vec![open_stream(&r.mine(), "/events", b"health_status").await.0];
        for _ in 0..3 {
            held.push(UnixStream::connect(r.mine()).await.unwrap());
        }
        let over = get(&r.mine(), "/_ping").await;
        assert_eq!(over.status, 0, "{over:?}");
        assert_eq!(r.counters("mine").last_refused.as_deref(), Some("connection"));
        drop(held);
        eventually("the stream is closed", || r.fake.open_streams() == 0).await;
        eventually("connections are free again", || r.views.inner.apps.lock().unwrap()["mine"].conns.available_permits() == 4).await;
        assert_eq!(get(&r.mine(), "/_ping").await.status, 200);
    }

    #[tokio::test]
    async fn counters_count_and_remember_the_last_refusal_without_its_query() {
        let r = rig().await;
        assert_eq!(get(&r.mine(), "/_ping").await.status, 200);
        assert_eq!(get(&r.mine(), "/containers/json").await.status, 200);
        assert_eq!(get(&r.mine(), "/containers/nosuch/json").await.status, 404);
        assert_eq!(get(&r.mine(), &format!("/containers/{}/archive?path=/etc/shadow", mine())).await.status, 403);
        let c = r.counters("mine");
        assert_eq!((c.app.as_str(), c.listening, c.served, c.refused), ("mine", true, 3, 1));
        assert_eq!(c.last_refused, Some(format!("GET /containers/{}/archive", mine())));
        assert_eq!(get(&r.mine(), "/containers/other-db-1/json?size=1").await.status, 404);
        let c = r.counters("mine");
        assert_eq!((c.served, c.refused, c.last_refused.as_deref()), (3, 2, Some("GET /containers/other-db-1/json")));
        r.views.open("second", Allowed::All).await.unwrap();
        assert_eq!(r.views.counters().iter().map(|c| c.app.as_str()).collect::<Vec<_>>(), vec!["mine", "second"]);
    }

    /// The request lines real clients send, as far as they can be written down without the clients: the Docker Go SDK
    /// (Dozzle) negotiates with `HEAD /_ping` and then prefixes its version; dockerode (Uptime Kuma) sends no version and
    /// `true` for booleans; docker-py asks `/version` first.
    #[tokio::test]
    async fn requests_shaped_like_the_go_sdk_dockerode_and_docker_py_are_served() {
        let r = rig().await;
        let id = mine();
        let go = |line: &str| format!("{line} HTTP/1.1\r\nHost: api.moby.localhost\r\nUser-Agent: Docker-Client/28.3.0 (linux)\r\nAccept-Encoding: gzip\r\n\r\n");
        let mut s = UnixStream::connect(r.mine()).await.unwrap();
        // Ping (version negotiation)
        s.write_all(go("HEAD /_ping").as_bytes()).await.unwrap();
        let ping = read_resp(&mut s, true).await;
        assert_eq!((ping.status, ping.header("api-version")), (200, Some("1.47")));
        // ContainerList with a label filter, on the same keep-alive connection
        s.write_all(go("GET /v1.47/containers/json?all=1&filters=%7B%22label%22%3A%7B%22com.docker.compose.project%3Dmine%22%3Atrue%7D%7D").as_bytes()).await.unwrap();
        let list = read_resp(&mut s, false).await;
        assert_eq!((list.status, list.json().as_array().unwrap().len()), (200, 1));
        // ContainerInspect
        s.write_all(go(&format!("GET /v1.47/containers/{id}/json")).as_bytes()).await.unwrap();
        let i = read_resp(&mut s, false).await;
        assert_eq!((i.status, i.json()["Name"].clone()), (200, json!("/mine-web-1")));
        // ContainerLogs as Dozzle asks (follow, both streams, tail, timestamps, since)
        let (logs, _) = {
            let mut l = UnixStream::connect(r.mine()).await.unwrap();
            l.write_all(go(&format!("GET /v1.47/containers/{id}/logs?follow=1&since=1733011200&stderr=1&stdout=1&tail=300&timestamps=1")).as_bytes()).await.unwrap();
            let mut got = Vec::new();
            let mut buf = vec![0u8; 4096];
            while find(&got, b"hello world").is_none() {
                let n = tokio::time::timeout(Duration::from_secs(5), l.read(&mut buf)).await.unwrap().unwrap();
                assert!(n > 0);
                got.extend_from_slice(&buf[..n]);
            }
            (l, got)
        };
        drop(logs);
        // Events with a type filter
        let mut e = UnixStream::connect(r.mine()).await.unwrap();
        e.write_all(go("GET /v1.47/events?filters=%7B%22type%22%3A%7B%22container%22%3Atrue%7D%7D").as_bytes()).await.unwrap();
        let mut got = Vec::new();
        let mut buf = vec![0u8; 4096];
        while find(&got, b"health_status").is_none() {
            let n = tokio::time::timeout(Duration::from_secs(5), e.read(&mut buf)).await.unwrap().unwrap();
            assert!(n > 0);
            got.extend_from_slice(&buf[..n]);
        }
        drop(e);
        let t = r.fake.targets();
        for want in [
            "/_ping".to_string(),
            "/v1.47/containers/json?all=1&filters=%7B%22label%22%3A%7B%22com.docker.compose.project%3Dmine%22%3Atrue%7D%7D".into(),
            format!("/v1.47/containers/{id}/json"),
            format!("/v1.47/containers/{id}/logs?follow=1&since=1733011200&stderr=1&stdout=1&tail=300&timestamps=1"),
            "/v1.47/events?filters=%7B%22type%22%3A%7B%22container%22%3Atrue%7D%7D".into(),
        ] {
            assert!(t.contains(&want), "{want} not in {t:?}");
        }
        assert_eq!(r.fake.seen().iter().find(|s| s.target == "/_ping").unwrap().method, "HEAD");

        // dockerode: listContainers({all: true}) and getContainer(name).inspect()
        let node = |line: &str| format!("{line} HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n");
        let mut s = UnixStream::connect(r.mine()).await.unwrap();
        s.write_all(node("GET /containers/json?all=true").as_bytes()).await.unwrap();
        let list = read_resp(&mut s, false).await;
        assert_eq!((list.status, list.json()[0]["Names"].clone()), (200, json!(["/mine-web-1"])));
        s.write_all(node("GET /containers/mine-web-1/json").as_bytes()).await.unwrap();
        let i = read_resp(&mut s, false).await;
        assert_eq!((i.status, i.json()["State"]["Health"]["Status"].clone()), (200, json!("healthy")));
        s.write_all(node("GET /containers/json?all=true&filters=%7B%22status%22%3A%5B%22running%22%5D%7D").as_bytes()).await.unwrap();
        assert_eq!(read_resp(&mut s, false).await.status, 200);

        // docker-py: version first, then a list with its default parameters
        let py = |line: &str| format!("{line} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: docker-sdk-python/7.1.0\r\nAccept-Encoding: gzip, deflate\r\nAccept: */*\r\nConnection: keep-alive\r\n\r\n");
        let mut s = UnixStream::connect(r.mine()).await.unwrap();
        s.write_all(py("GET /version").as_bytes()).await.unwrap();
        assert_eq!(read_resp(&mut s, false).await.json()["ApiVersion"], json!("1.47"));
        s.write_all(py("GET /v1.47/containers/json?limit=-1&all=0&size=0&trunc_cmd=0").as_bytes()).await.unwrap();
        assert_eq!(read_resp(&mut s, false).await.json().as_array().unwrap().len(), 1);
        assert!(r.fake.targets().contains(&"/v1.47/containers/json?all=0&size=0".to_string()), "{:?}", r.fake.targets());
        assert_eq!(r.counters("mine").refused, 0);
    }

    #[tokio::test]
    async fn a_container_list_limit_counts_what_the_app_sees() {
        let r = rig().await;
        r.views.open("mine", projects(&["mine", "other"])).await.unwrap();
        let resp = get(&r.mine(), "/containers/json?limit=1").await;
        assert_eq!(resp.json().as_array().unwrap().len(), 1);
        assert_eq!(r.fake.targets(), vec!["/containers/json?all=1".to_string()], "the limit is not passed on (it would count hidden containers)");
        assert_eq!(get(&r.mine(), "/containers/json?limit=5").await.json().as_array().unwrap().len(), 2);
    }
}
