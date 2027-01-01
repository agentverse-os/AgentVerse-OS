//! The content policy of the app's page (the more of the history lives on the device, the dearer an injected script). The
//! service builds the policy itself and sends it with the HTML shell only — not with the API, not with the assets. It is
//! enforced: five days of observation on the live installation (Report-Only, which blocks nothing) recorded not one
//! violation. The browser reports what it blocks, and the reports are counted here (`/agents/api/csp-report`). The setting
//! `settings.csp`: none — `enforce`; `report` — observation again; `off`; any other value — observation.
//!
//! What the policy lets in, and why:
//! - scripts: our own files; the inline scripts of index.html by their hashes, computed from the embedded page, so the
//!   policy cannot drift from the page; `'wasm-unsafe-eval'` for our WebAssembly modules (logic.wasm, and audio.wasm,
//!   which the dictation worklet compiles in the audio thread); `blob:` for that worklet — it is made from a string
//!   (voice.svelte.ts). No `'unsafe-eval'`: the only `Function(…)` in the build is lodash's `Function("return this")`,
//!   which a browser never reaches.
//! - styles: our files, the Google Fonts sheet and `'unsafe-inline'` — Svelte's `style=` attributes, KaTeX's markup,
//!   mermaid's `<style>` inside its SVG and xterm's own `<style>` cannot carry a nonce.
//! - fonts: our own, Google's, and `data:` — the build inlines the KaTeX faces under 4 KB into its sheet (KaTeX_Size3).
//! - images: our own, `data:` (the arrow of a select, the frames of the agent's browser) and `blob:` (attachments on their
//!   way). Remote images in Markdown are left out on purpose: a model talked into it can put the conversation into the
//!   address of a picture, and the page would send it out. What is blocked is counted, a picture's host kept as `remote`.
//! - connections: our address, its WebSocket named outright (`wss://<host>`: older browsers do not count it as 'self').
//! - frames: dev server previews and code-server — other ports of the same host.
//!
//! A report can carry the address of a page, an address out of a conversation's Markdown, a piece of code. Only the
//! directive, the blocked thing cut down to its origin or a keyword, the reporting script cut down to its file name, and
//! a counter with the first and the last time are kept — never a path, a query, a page address or a sample.
use crate::{ApiError, App};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::Json;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Where the browser sends what it saw (the `report-uri` of the policy).
pub const REPORT_PATH: &str = "/agents/api/csp-report";
/// A report is a few hundred bytes; the policy it quotes is the bulk of it.
pub const BODY_MAX: usize = 32 * 1024;
/// Distinct (directive, blocked, source) lines kept; the ones after it are only counted as `dropped`.
const MAX_ENTRIES: usize = 100;
/// Violations taken from one request body (`application/reports+json` comes in batches).
const MAX_PER_BODY: usize = 20;
/// Accepted reports: a burst of this many, then one a second. A page that breaks on every element must not flood the
/// service; what is refused is counted as `limited`.
const BURST: f64 = 30.0;
const PER_SEC: f64 = 1.0;
/// The counters go to the key-value store this long after the first change, not on every report.
const FLUSH_AFTER: Duration = if cfg!(test) { Duration::from_millis(150) } else { Duration::from_secs(10) };
const KV: &str = "csp_reports";

/// The three modes of the setting `settings.csp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Report, Enforce, Off }

impl Mode {
    /// No setting (or an empty one) — enforcement, the default; `report` — observation; `off`. Any other value is a
    /// mistyped one, and it falls back to observation: it blocks nothing, but the reports still come.
    pub fn parse(v: Option<&str>) -> Mode {
        match v.map(|s| s.trim().to_ascii_lowercase()).as_deref() { None | Some("") | Some("enforce") => Mode::Enforce, Some("report") => Mode::Report, Some("off") => Mode::Off, _ => Mode::Report }
    }
    /// The mode in the service settings, read on every page: switching takes effect at the next opening of the app. A
    /// value that is not a word at all (`true`, a number) is a mistyped one too.
    pub fn of(app: &App) -> Mode {
        let s = app.store.get_kv("settings").ok().flatten();
        match s.as_ref().and_then(|s| s.get("csp")) {
            None | Some(Value::Null) => Mode::parse(None),
            Some(v) => Mode::parse(Some(v.as_str().unwrap_or("?"))),
        }
    }
    pub fn name(self) -> &'static str { match self { Mode::Report => "report", Mode::Enforce => "enforce", Mode::Off => "off" } }
    fn header(self) -> Option<HeaderName> {
        match self { Mode::Report => Some(HeaderName::from_static("content-security-policy-report-only")), Mode::Enforce => Some(header::CONTENT_SECURITY_POLICY), Mode::Off => None }
    }
}

/// `'sha256-…'` of every inline script of a page, in the order of the page. A script with `src` is a file and is let in by
/// `'self'`; the hash covers the exact text between the tags, as the browser takes it.
pub fn inline_script_hashes(html: &str) -> Vec<String> {
    // ASCII lowering keeps every byte offset, so the positions found in `low` cut `html` itself
    let low = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = low[at..].find("<script") {
        let start = at + i;
        let Some(gt) = low[start..].find('>') else { break };
        let attrs = &low[start + "<script".len()..start + gt];
        // `<scripts>` or `<script-x>` is another tag
        if !attrs.is_empty() && !attrs.starts_with(|c: char| c.is_ascii_whitespace() || c == '/') { at = start + "<script".len(); continue; }
        let body = start + gt + 1;
        let Some(end) = low[body..].find("</script") else { break };
        let external = attrs.split(|c: char| c.is_ascii_whitespace() || c == '/').any(|a| a == "src" || a.starts_with("src="));
        if !external { out.push(format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(html[body..body + end].as_bytes())))); }
        at = body + end;
    }
    out
}

/// The hashes of the embedded page, computed once (at start: `start`).
pub fn page_hashes() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| crate::Ui::get("index.html").map(|f| inline_script_hashes(&String::from_utf8_lossy(&f.data))).unwrap_or_default())
}

/// `host[:port]` of a Host header, lowered, if it is a host name (labels of letters, digits and hyphens) with an optional
/// port; anything else — None, and the policy then names no host at all. The header is the client's word: whatever goes
/// into the policy from it must not be able to add a source or a directive.
pub fn host_source(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 260 { return None; }
    let (name, port) = match raw.split_once(':') { Some((n, p)) => (n, Some(p)), None => (raw, None) };
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || p.starts_with('0') || !p.bytes().all(|b| b.is_ascii_digit()) { return None; }
        if p.parse::<u32>().ok().filter(|n| (1..=65535).contains(n)).is_none() { return None; }
    }
    if name.is_empty() || name.len() > 253 { return None; }
    let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !name.split('.').all(label_ok) { return None; }
    Some(raw.to_ascii_lowercase())
}

/// The policy for a page with these inline script hashes, opened through this Host header.
pub fn policy(hashes: &[String], host: Option<&str>) -> String {
    let host = host.and_then(host_source);
    let mut scripts = vec!["'self'".to_string()];
    scripts.extend(hashes.iter().cloned());
    scripts.extend(["'wasm-unsafe-eval'".to_string(), "blob:".to_string()]);
    let (connect, frames) = match &host {
        Some(h) => (format!("'self' wss://{h}"), format!("https://{}:*", h.split(':').next().unwrap_or(h))),
        None => ("'self'".to_string(), "'self'".to_string()),
    };
    [
        "default-src 'none'".to_string(),
        format!("script-src {}", scripts.join(" ")),
        "style-src 'self' 'unsafe-inline' https://fonts.googleapis.com".to_string(),
        "font-src 'self' data: https://fonts.gstatic.com".to_string(),
        "img-src 'self' data: blob:".to_string(),
        "media-src 'self' blob:".to_string(),
        format!("connect-src {connect}"),
        format!("frame-src {frames}"),
        "worker-src 'self'".to_string(),
        "manifest-src 'self'".to_string(),
        "object-src 'none'".to_string(),
        "base-uri 'none'".to_string(),
        "form-action 'none'".to_string(),
        "frame-ancestors 'self'".to_string(),
        format!("report-uri {REPORT_PATH}"),
    ]
    .join("; ")
}

/// The header for the HTML shell answering a request with these headers (None — the mode is `off`).
pub fn header_for(app: &App, req: &HeaderMap) -> Option<(HeaderName, HeaderValue)> {
    let name = Mode::of(app).header()?;
    let host = req.get(header::HOST).and_then(|v| v.to_str().ok());
    HeaderValue::from_str(&policy(page_hashes(), host)).ok().map(|v| (name, v))
}

// ---------- the counter of violations ----------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Entry { directive: String, blocked: String, source: String, count: u64, first: i64, last: i64 }

#[derive(Default)]
struct Inner {
    loaded: bool,
    /// When counting began (the first start with this module, or the last reset)
    since: i64,
    entries: Vec<Entry>,
    /// New lines refused because `MAX_ENTRIES` were already there
    dropped: u64,
    /// Reports refused by the rate
    limited: u64,
    tokens: f64,
    refilled: Option<Instant>,
}

#[derive(Default)]
pub struct CspState { inner: Mutex<Inner>, flush_queued: AtomicBool }

fn now_secs() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

impl Inner {
    fn load(&mut self, app: &App) {
        if self.loaded { return; }
        self.loaded = true;
        if let Ok(Some(v)) = app.store.get_kv(KV) {
            self.since = v.get("since").and_then(|x| x.as_i64()).unwrap_or(0);
            self.entries = v.get("entries").cloned().and_then(|e| serde_json::from_value::<Vec<Entry>>(e).ok()).unwrap_or_default();
            self.entries.truncate(MAX_ENTRIES);
            self.dropped = v.get("dropped").and_then(|x| x.as_u64()).unwrap_or(0);
            self.limited = v.get("limited").and_then(|x| x.as_u64()).unwrap_or(0);
        }
    }
    /// One token of the rate, if there is one.
    fn take(&mut self, now: Instant) -> bool {
        self.tokens = match self.refilled { None => BURST, Some(t) => (self.tokens + now.saturating_duration_since(t).as_secs_f64() * PER_SEC).min(BURST) };
        self.refilled = Some(now);
        if self.tokens >= 1.0 { self.tokens -= 1.0; true } else { false }
    }
    /// Count a reduced violation; true — it is a line not seen before.
    fn count(&mut self, v: &Seen, now: i64) -> bool {
        if let Some(e) = self.entries.iter_mut().find(|e| e.directive == v.directive && e.blocked == v.blocked && e.source == v.source) { e.count += 1; e.last = now; return false; }
        if self.entries.len() >= MAX_ENTRIES { self.dropped += 1; return false; }
        self.entries.push(Entry { directive: v.directive.clone(), blocked: v.blocked.clone(), source: v.source.clone(), count: 1, first: now, last: now });
        true
    }
    fn stored(&self) -> Value { json!({ "since": self.since, "entries": self.entries, "dropped": self.dropped, "limited": self.limited }) }
}

/// At start: the hashes of the page, the stored counters; the first start with this module notes when counting began.
pub fn start(app: &App) {
    let n = page_hashes().len();
    tracing::info!("content policy: mode {}, inline scripts of the page {n}", Mode::of(app).name());
    let mut i = app.csp.inner.lock().unwrap();
    i.load(app);
    if i.since == 0 {
        i.since = now_secs();
        let v = i.stored(); drop(i);
        if let Err(e) = app.store.put_kv(KV, &v) { tracing::warn!("content policy: the counters were not written: {e:#}"); }
    }
}

/// Write the counters now (the debounced write calls this; so do the tests).
pub fn flush(app: &App) {
    let v = { let mut i = app.csp.inner.lock().unwrap(); i.load(app); i.stored() };
    if let Err(e) = app.store.put_kv(KV, &v) { tracing::warn!("content policy: the counters were not written: {e:#}"); }
}

/// One write `FLUSH_AFTER` after the first change; changes made while it waits go with it.
fn flush_later(app: &Arc<App>) {
    if app.csp.flush_queued.swap(true, Ordering::AcqRel) { return; }
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(FLUSH_AFTER).await;
        // cleared before the snapshot is taken: a report counted after it queues the next write
        app.csp.flush_queued.store(false, Ordering::Release);
        flush(&app);
    });
}

/// A violation cut down to what may be kept.
#[derive(Debug, PartialEq)]
struct Seen { directive: String, blocked: String, source: String }

/// Directive names a report may carry; anything else is `other`.
const DIRECTIVES: [&str; 27] = [
    "default-src", "script-src", "script-src-elem", "script-src-attr", "style-src", "style-src-elem", "style-src-attr", "img-src", "font-src",
    "connect-src", "media-src", "object-src", "frame-src", "child-src", "worker-src", "manifest-src", "prefetch-src", "fenced-frame-src",
    "base-uri", "form-action", "frame-ancestors", "navigate-to", "sandbox", "trusted-types", "require-trusted-types-for", "webrtc",
    "upgrade-insecure-requests",
];
/// What browsers put in place of an address.
const KEYWORDS: [&str; 8] = ["inline", "eval", "wasm-eval", "data", "blob", "self", "trusted-types-policy", "trusted-types-sink"];

fn directive_of(raw: &str) -> String {
    // the `violated-directive` of older browsers is the whole directive with its sources: the name is its first word
    let name = raw.split_ascii_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if DIRECTIVES.contains(&name.as_str()) { name } else { "other".into() }
}

fn scheme_of(raw: &str) -> String {
    raw.split_once(':').map(|(s, _)| s.to_ascii_lowercase()).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.')).unwrap_or_default()
}

/// The blocked thing: a keyword, or the origin of an address (scheme, host, port — no user, path, query or fragment).
fn blocked_of(raw: &str) -> String {
    let r = raw.trim();
    if r.is_empty() { return "unknown".into(); }
    let low = r.to_ascii_lowercase();
    if KEYWORDS.contains(&low.as_str()) { return low; }
    match scheme_of(r).as_str() {
        "data" => "data".into(),
        "blob" => "blob".into(),
        "http" | "https" | "ws" | "wss" => reqwest::Url::parse(r).ok().map(|u| u.origin()).filter(|o| o.is_tuple()).map(|o| o.ascii_serialization()).unwrap_or_else(|| "other".into()),
        s if s.ends_with("-extension") => "extension".into(),
        "about" | "filesystem" | "javascript" => scheme_of(r),
        _ => "other".into(),
    }
}

/// The reporting script: its file name when it is a file (`index-…js`), `page` when it is the page itself (an inline
/// script or attribute), otherwise a keyword.
fn source_of(raw: &str, document: &str) -> String {
    let r = raw.trim();
    if r.is_empty() { return String::new(); }
    match scheme_of(r).as_str() {
        "blob" => "blob".into(),
        "data" => "data".into(),
        s if s.ends_with("-extension") => "extension".into(),
        "http" | "https" => {
            let Ok(u) = reqwest::Url::parse(r) else { return "other".into() };
            if let Ok(d) = reqwest::Url::parse(document.trim()) { if d.origin() == u.origin() && d.path() == u.path() { return "page".into(); } }
            let name = u.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
            let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            let file = !name.is_empty() && name.len() <= 100 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
                && ["js", "mjs", "cjs", "css", "wasm", "html", "htm"].contains(&ext.as_str());
            if file { name.to_string() } else { "other".into() }
        }
        _ => "other".into(),
    }
}

/// What is kept of the blocked thing under a directive. A picture or a sound is loaded from where a conversation's text
/// points (an image in Markdown), so even the host of a refused one is a piece of the conversation: it is kept as
/// `remote`, no more. Scripts, connections, frames, fonts and styles are named by the app itself — their origin is what
/// tells which source the policy lacks.
fn kept(directive: &str, blocked: String) -> String {
    if matches!(directive, "img-src" | "media-src") && blocked.contains("://") { "remote".into() } else { blocked }
}

/// The violations of a body in either format: `application/csp-report` (`{"csp-report": {…}}`, `report-uri`) or
/// `application/reports+json` (`[{"type": "csp-violation", "body": {…}}, …]`, the Reporting API).
fn violations(v: &Value) -> Vec<Seen> {
    let s = |o: &Value, k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    if let Some(r) = v.get("csp-report").filter(|r| r.is_object()) {
        let d = Some(s(r, "effective-directive")).filter(|d| !d.is_empty()).unwrap_or_else(|| s(r, "violated-directive"));
        let d = directive_of(&d);
        return vec![Seen { blocked: kept(&d, blocked_of(&s(r, "blocked-uri"))), directive: d, source: source_of(&s(r, "source-file"), &s(r, "document-uri")) }];
    }
    let Some(list) = v.as_array() else { return vec![] };
    list.iter().filter(|x| x.get("type").and_then(|t| t.as_str()) == Some("csp-violation")).filter_map(|x| x.get("body").filter(|b| b.is_object())).take(MAX_PER_BODY)
        .map(|b| { let d = directive_of(&s(b, "effectiveDirective")); Seen { blocked: kept(&d, blocked_of(&s(b, "blockedURL"))), directive: d, source: source_of(&s(b, "sourceFile"), &s(b, "documentURL")) } })
        .collect()
}

/// `POST /agents/api/csp-report` — what a browser saw. Answered 204 whatever the counter did with it: a browser does not
/// retry, and a page has nothing to learn from the answer.
pub async fn report(State(app): State<Arc<App>>, headers: HeaderMap, body: bytes::Bytes) -> Result<StatusCode, ApiError> {
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !matches!(ct.as_str(), "application/csp-report" | "application/reports+json" | "application/json") {
        return Err(ApiError(StatusCode::UNSUPPORTED_MEDIA_TYPE, said!("a violation report must be application/csp-report or application/reports+json").into()));
    }
    let v: Value = serde_json::from_slice(&body).map_err(|_| ApiError(StatusCode::BAD_REQUEST, said!("violation report: not JSON").into()))?;
    let seen = violations(&v);
    if seen.is_empty() { return Err(ApiError(StatusCode::BAD_REQUEST, said!("the report has no violations of the policy").into())); }
    let (now, at) = (now_secs(), Instant::now());
    {
        let mut i = app.csp.inner.lock().unwrap();
        i.load(&app);
        for s in &seen {
            if !i.take(at) { i.limited += 1; continue; }
            if i.count(s, now) { tracing::info!("content policy: a new violation {} ← {} ({})", s.directive, s.blocked, if s.source.is_empty() { "—" } else { s.source.as_str() }); }
        }
    }
    flush_later(&app);
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /agents/api/csp-report` — the counters, the newest first, with the mode and the policy this request would get.
pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Json<Value> {
    let mut v = { let mut i = app.csp.inner.lock().unwrap(); i.load(&app); i.stored() };
    if let Some(e) = v.get_mut("entries").and_then(|e| e.as_array_mut()) { e.sort_by_key(|x| std::cmp::Reverse(x.get("last").and_then(|l| l.as_i64()).unwrap_or(0))); }
    v["mode"] = json!(Mode::of(&app).name());
    v["cap"] = json!(MAX_ENTRIES);
    v["policy"] = json!(policy(page_hashes(), headers.get(header::HOST).and_then(|h| h.to_str().ok())));
    Json(v)
}

/// `DELETE /agents/api/csp-report` — start counting anew (after a fix, so that "a clean week" means one).
pub async fn reset(State(app): State<Arc<App>>) -> StatusCode {
    {
        let mut i = app.csp.inner.lock().unwrap();
        i.load(&app);
        i.entries.clear(); i.dropped = 0; i.limited = 0; i.since = now_secs();
    }
    flush(&app);
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_scripts_are_hashed_as_the_browser_takes_them() {
        let page = "<!doctype html><head><script>alert(1)</script><SCRIPT type=\"module\" src=\"/a.js\"></SCRIPT><scripts>x</scripts><script src=/b.js></script><script type=\"text/javascript\">\n  var a = 1;\n</script></head>";
        // printf 'alert(1)' | openssl dgst -sha256 -binary | base64 — and the same for the text of the third script
        assert_eq!(inline_script_hashes(page), vec!["'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='".to_string(), "'sha256-wYD6gJuOAPxlJHFvhr2Zk0r9F+gmt8nwaf1uW8o5LTY='".to_string()]);
        assert!(inline_script_hashes("<p>no scripts</p><script>unclosed").is_empty());
    }

    #[test]
    fn the_hashes_match_the_embedded_page() {
        let page = String::from_utf8(crate::Ui::get("index.html").expect("index.html is embedded").data.into_owned()).unwrap();
        // found here another way: the bare `<script>` tags of the page (the build puts its own script in with `src`)
        let re = regex::Regex::new(r"(?s)<script>(.*?)</script>").unwrap();
        let mine: Vec<String> = re.captures_iter(&page).map(|c| format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(c[1].as_bytes())))).collect();
        assert_eq!(page_hashes(), mine.as_slice());
        let inline = page.matches("<script").count() - page.matches("<script type=\"module\" crossorigin src=").count();
        assert_eq!(page_hashes().len(), inline, "every inline script of the page has its hash");
        let p = policy(page_hashes(), Some("atlas.example"));
        for h in page_hashes() { assert!(p.contains(h.as_str())); }
        // the real build: the mode hand-over and the theme before the first frame
        if page.contains("cloudos.app.mode") { assert_eq!(page_hashes().len(), 2); }
    }

    /// The marks of the catalog's services (ui/src/lib/mcp-brands/): files made by others that travel inside the app and
    /// are shown by `<img>` under `img-src 'self' data:`. Each must be drawing and nothing else — no script, no handler,
    /// no style, no link, no embedded picture, no text —, small, and named by an entry of the catalog. A mark added later
    /// passes the same list or fails the build.
    #[test]
    fn brand_marks_are_drawing_only() {
        const TAGS: &[&str] = &["svg", "g", "path", "circle", "ellipse", "rect", "polygon", "polyline", "line", "defs", "linearGradient", "radialGradient", "stop", "clipPath", "mask"];
        const ATTRS: &[&str] = &["xmlns", "viewBox", "d", "fill", "stroke", "stroke-width", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-dasharray", "fill-rule", "clip-rule",
            "opacity", "fill-opacity", "stroke-opacity", "transform", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "fx", "fy", "width", "height", "points", "id", "offset",
            "stop-color", "stop-opacity", "gradientUnits", "gradientTransform", "spreadMethod", "clip-path", "mask", "maskUnits", "maskContentUnits", "clipPathUnits"];
        const NOT_DRAWING: &[&str] = &["javascript:", "data:", "http:", "https:", "//", "@import", "expression(", "\\", "&"];
        const SVG_NS: &str = "http://www.w3.org/2000/svg";
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/src/lib");
        let catalog = std::fs::read_to_string(ui.join("mcpCatalog.ts")).unwrap();
        let ids: Vec<String> = regex::Regex::new(r"\{ id: '([a-z0-9-]+)'").unwrap().captures_iter(&catalog).map(|c| c[1].to_string()).collect();
        assert!(ids.len() >= 18, "{ids:?}");
        let tag = regex::Regex::new(r#"<(/?)([A-Za-z][A-Za-z0-9:_-]*)((?:\s+[A-Za-z_:][A-Za-z0-9_:.-]*="[^"<>]*")*)\s*/?>"#).unwrap();
        let attr = regex::Regex::new(r#"\s+([A-Za-z_:][A-Za-z0-9_:.-]*)="([^"<>]*)""#).unwrap();
        let paint = regex::Regex::new(r"^url\(#[A-Za-z0-9_.:-]+\)$").unwrap();
        let mut marks = 0;
        for e in std::fs::read_dir(ui.join("mcp-brands")).unwrap().flatten() {
            let name = e.file_name().into_string().unwrap();
            if name == "README.md" { continue }
            let (id, ext) = name.rsplit_once('.').unwrap();
            assert!(ids.iter().any(|x| x == id), "{name}: no entry of the catalog has this id");
            let bytes = std::fs::read(e.path()).unwrap();
            assert!(bytes.len() <= 8 * 1024, "{name}: {} bytes", bytes.len());
            match ext {
                "png" => {
                    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{name}: not a PNG");
                    // its chunks: the picture and how to show it — nothing a reader could be handed besides
                    let mut i = 8;
                    while i + 12 <= bytes.len() {
                        let n = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
                        let kind = std::str::from_utf8(&bytes[i + 4..i + 8]).unwrap_or("?");
                        assert!(matches!(kind, "IHDR" | "PLTE" | "tRNS" | "IDAT" | "IEND" | "pHYs" | "iCCP" | "sRGB" | "gAMA" | "cHRM"), "{name}: chunk {kind}");
                        i += 12 + n;
                    }
                    assert_eq!(i, bytes.len(), "{name}: bytes after the last chunk");
                }
                "svg" => {
                    let text = String::from_utf8(bytes).unwrap();
                    let body = text.trim_end();
                    assert!(body.starts_with(&format!("<svg xmlns=\"{SVG_NS}\" viewBox=\"")), "{name}: the root");
                    // the whole file is tags of the list one after another: nothing between them, nothing around them
                    let mut at = 0;
                    for m in tag.captures_iter(body) {
                        let whole = m.get(0).unwrap();
                        assert_eq!(whole.start(), at, "{name}: something that is not a tag at byte {at}");
                        at = whole.end();
                        assert!(TAGS.contains(&&m[2]), "{name}: <{}>", &m[2]);
                        for a in attr.captures_iter(&m[3]) {
                            let (key, v) = (&a[1], a[2].trim());
                            assert!(ATTRS.contains(&key), "{name}: attribute {key} on <{}>", &m[2]);
                            if key == "xmlns" { assert_eq!(v, SVG_NS, "{name}"); continue }
                            assert!(!v.contains("url(") || paint.is_match(v), "{name}: {key}={v}");
                            let low = v.to_ascii_lowercase();
                            assert!(!NOT_DRAWING.iter().any(|b| low.contains(b)), "{name}: {key}={v}");
                        }
                    }
                    assert_eq!(at, body.len(), "{name}: something that is not a tag at byte {at}");
                }
                _ => panic!("{name}: a mark is an SVG or a PNG"),
            }
            marks += 1;
        }
        assert!(marks >= 18, "{marks} marks");
    }

    #[test]
    fn the_host_header_is_taken_only_when_it_is_a_host() {
        for (h, want) in [("atlas.agentverse.example", "atlas.agentverse.example"), ("Atlas.Example:8445", "atlas.example:8445"), ("100.64.0.7", "100.64.0.7"), ("localhost:7300", "localhost:7300"), ("a-b.c1.example:1", "a-b.c1.example:1"), ("x.example:65535", "x.example:65535")] {
            assert_eq!(host_source(h).as_deref(), Some(want), "{h}");
        }
        let long = format!("{}.example", "a".repeat(64));
        for h in ["", "evil.example; script-src *", "evil.example 'unsafe-inline'", "a b", "x'y.example", "host:99999", "host:0", "host:080", "host:", ":443", "[::1]:8445", "[fd7a::1]", "-a.example", "a-.example", "a..b",
            ".example", "example.", "a.example:80:90", "user@host", "host/path", "*.example", "*", "host:*", "ex\u{0}ample", "bücher.example", "host\r\nx: y", long.as_str(), "a.example:+80", "https://a.example"] {
            assert_eq!(host_source(h), None, "{h:?}");
        }
        // a hostile header leaves no trace in the policy: the host-dependent sources fall back to 'self' alone
        let p = policy(&["'sha256-x'".to_string()], Some("evil.example; script-src *"));
        assert!(!p.contains("evil") && !p.contains("wss://") && !p.contains("script-src *"));
        assert!(p.contains("connect-src 'self';") && p.contains("frame-src 'self';"));
        assert_eq!(policy(&[], None), p.replace(" 'sha256-x'", ""));
        let good = policy(&["'sha256-x'".to_string()], Some("atlas.example:8445"));
        assert!(good.contains("connect-src 'self' wss://atlas.example:8445;") && good.contains("frame-src https://atlas.example:*;"));
        assert!(good.contains("script-src 'self' 'sha256-x' 'wasm-unsafe-eval' blob:;") && good.ends_with("report-uri /agents/api/csp-report"));
        assert!(!good.contains("'unsafe-eval'"), "{good}");
        // one directive of each name, separated as the grammar says
        let names: Vec<&str> = good.split("; ").map(|d| d.split(' ').next().unwrap()).collect();
        let mut uniq = names.clone(); uniq.sort(); uniq.dedup();
        assert_eq!(names.len(), uniq.len());
    }

    #[test]
    fn the_three_modes() {
        // enforcement by default: no setting, an empty one
        assert_eq!(Mode::parse(None), Mode::Enforce);
        assert_eq!(Mode::parse(Some(" ")), Mode::Enforce);
        assert_eq!(Mode::parse(Some(" Enforce ")), Mode::Enforce);
        assert_eq!(Mode::parse(Some("Report")), Mode::Report);
        assert_eq!(Mode::parse(Some("off")), Mode::Off);
        // a mistyped value: observation, not enforcement and not nothing
        for typo in ["whatever", "enforced", "of", "reprot", "on", "?"] { assert_eq!(Mode::parse(Some(typo)), Mode::Report, "{typo}"); }
        assert_eq!(Mode::Report.header().unwrap().as_str(), "content-security-policy-report-only");
        assert_eq!(Mode::Enforce.header().unwrap(), header::CONTENT_SECURITY_POLICY);
        assert!(Mode::Off.header().is_none());
    }

    #[test]
    fn reports_are_cut_down_to_what_may_be_kept() {
        let doc = "https://atlas.example/agents/?open=orbit-api/a1f3&q=secret";
        assert_eq!(blocked_of("https://user:pw@img.example:8443/private/path.png?token=secret#frag"), "https://img.example:8443");
        assert_eq!(blocked_of("https://img.example/x.png"), "https://img.example");
        assert_eq!(blocked_of("wss://atlas.example:8445/agents/api/hub?x=1"), "wss://atlas.example:8445");
        assert_eq!(blocked_of("inline"), "inline");
        assert_eq!(blocked_of("EVAL"), "eval");
        assert_eq!(blocked_of("wasm-eval"), "wasm-eval");
        assert_eq!(blocked_of("data:image/png;base64,c2VjcmV0"), "data");
        assert_eq!(blocked_of("blob:https://atlas.example/0b7f-secret"), "blob");
        assert_eq!(blocked_of("chrome-extension://abcdefghijklmnop/inject.js"), "extension");
        assert_eq!(blocked_of("javascript:alert(document.cookie)"), "javascript");
        assert_eq!(blocked_of("ftp://files.example/secret"), "other");
        assert_eq!(blocked_of("not a url with secret"), "other");
        assert_eq!(blocked_of(""), "unknown");
        assert_eq!(source_of("https://atlas.example/agents/assets/index-CDj7itPk.js?v=secret#x", doc), "index-CDj7itPk.js");
        assert_eq!(source_of("https://atlas.example/agents/?open=orbit-api/a1f3&q=other", doc), "page");
        assert_eq!(source_of("https://atlas.example/agents/projects/secret-name", doc), "other");
        assert_eq!(source_of("https://atlas.example/agents/api/core/projects/p/fs/file?path=%7E/secret.md", doc), "other");
        assert_eq!(source_of("https://cdn.example/secret%20name.js", doc), "other");
        assert_eq!(source_of("blob:https://atlas.example/7c2e", doc), "blob");
        assert_eq!(source_of("moz-extension://1234/content.js", doc), "extension");
        assert_eq!(source_of("", doc), "");
        assert_eq!(directive_of("img-src"), "img-src");
        assert_eq!(directive_of("script-src 'self' 'sha256-x'"), "script-src");
        assert_eq!(directive_of("img-src https://secret.example/path"), "img-src");
        assert_eq!(directive_of("<b>secret</b>"), "other");
    }

    #[test]
    fn the_rate_and_the_cap() {
        let mut i = Inner { loaded: true, ..Default::default() };
        let t0 = Instant::now();
        let taken = (0..100).filter(|_| i.take(t0)).count();
        assert_eq!(taken, BURST as usize);
        assert!(!i.take(t0 + Duration::from_millis(500)));
        assert!(i.take(t0 + Duration::from_millis(1600)), "a token a second comes back");
        let later = t0 + Duration::from_secs(3600);
        assert_eq!((0..100).filter(|_| i.take(later)).count(), BURST as usize, "the bucket never holds more than the burst");
        for n in 0..MAX_ENTRIES + 25 { i.count(&Seen { directive: "img-src".into(), blocked: format!("https://h{n}.example"), source: String::new() }, 100); }
        assert_eq!(i.entries.len(), MAX_ENTRIES);
        assert_eq!(i.dropped, 25);
        // a line already there is still counted when the cap is reached
        assert!(!i.count(&Seen { directive: "img-src".into(), blocked: "https://h0.example".into(), source: String::new() }, 200));
        assert_eq!((i.entries[0].count, i.entries[0].first, i.entries[0].last), (2, 100, 200));
    }

    // ---------- the service in-process: the route table of main.rs on a loopback port ----------

    fn app_at(dir: &std::path::Path) -> Arc<App> {
        Arc::new(App { http: reqwest::Client::new(), core_http: crate::core_client().unwrap(), cloudd: "http://127.0.0.1:9".into(), store: crate::store::Store::open(dir).unwrap(), data: dir.to_path_buf(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(),
            hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(1)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() })
    }
    async fn serve(app: Arc<App>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = crate::routes(app);
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        format!("http://{addr}")
    }
    fn tmp() -> std::path::PathBuf { std::env::temp_dir().join(format!("agents-csp-{}-{}", std::process::id(), uuid::Uuid::new_v4())) }
    async fn post(base: &str, ct: &str, body: &Value) -> u16 {
        reqwest::Client::new().post(format!("{base}{REPORT_PATH}")).header("content-type", ct).body(body.to_string()).send().await.unwrap().status().as_u16()
    }
    async fn counters(base: &str) -> Value { reqwest::get(format!("{base}{REPORT_PATH}")).await.unwrap().json().await.unwrap() }
    /// A report as Chromium sends it to `report-uri`, with everything a conversation could leak into it.
    fn leaky() -> Value {
        json!({ "csp-report": {
            "document-uri": "https://atlas.example/agents/?open=orbit-api/a1f3c2d4-idem&secret=doc-query",
            "referrer": "https://atlas.example/agents/referrer-path",
            "violated-directive": "img-src", "effective-directive": "img-src",
            "original-policy": "default-src 'none'; img-src 'self'",
            "disposition": "report",
            "blocked-uri": "https://user:hunter2@exfil.example:8443/steal/the-path?conversation=private-words#frag",
            "line-number": 1, "column-number": 99, "status-code": 200,
            "source-file": "https://atlas.example/agents/assets/index-CDj7itPk.js?build=query-part",
            "script-sample": "const key = 'sk-sample-secret'",
        } })
    }

    #[tokio::test]
    async fn the_endpoint_keeps_only_the_reduced_report() {
        let dir = tmp(); let app = app_at(&dir); start(&app); let base = serve(app.clone()).await;
        assert_eq!(post(&base, "application/csp-report", &leaky()).await, 204);
        assert_eq!(post(&base, "application/csp-report", &leaky()).await, 204);
        // the Reporting API format: two violations in one body, one of them an inline script of the page
        let batch = json!([
            { "type": "csp-violation", "age": 10, "url": "https://atlas.example/agents/?secret=batch-url", "user_agent": "x", "body": {
                "documentURL": "https://atlas.example/agents/?secret=batch-url", "blockedURL": "inline", "effectiveDirective": "script-src-elem",
                "sourceFile": "https://atlas.example/agents/?secret=other-query", "sample": "console.log('private-sample')", "disposition": "report", "lineNumber": 3 } },
            { "type": "csp-violation", "body": { "documentURL": "https://atlas.example/agents/", "blockedURL": "wss://other.example/agents/api/hub?token=t0k3n", "effectiveDirective": "connect-src", "sourceFile": "https://atlas.example/agents/assets/index-CDj7itPk.js" } },
            { "type": "deprecation", "body": { "id": "x", "message": "secret-deprecation" } },
        ]);
        assert_eq!(post(&base, "application/reports+json", &batch).await, 204);
        let got = counters(&base).await;
        let entries = got["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3, "{got}");
        let img = entries.iter().find(|e| e["directive"] == "img-src").unwrap();
        assert_eq!((img["blocked"].as_str(), img["source"].as_str(), img["count"].as_u64()), (Some("remote"), Some("index-CDj7itPk.js"), Some(2)), "a picture's host is a piece of the conversation: not kept");
        let inline = entries.iter().find(|e| e["directive"] == "script-src-elem").unwrap();
        assert_eq!((inline["blocked"].as_str(), inline["source"].as_str()), (Some("inline"), Some("page")));
        assert!(entries.iter().any(|e| e["directive"] == "connect-src" && e["blocked"] == "wss://other.example"));
        // nothing of a path, a query, a page address, a sample, a user or a policy — in the answer and in the store
        flush(&app);
        let stored = app.store.get_kv(KV).unwrap().unwrap().to_string();
        let answer = { let mut a = got.clone(); a.as_object_mut().unwrap().remove("policy"); a.to_string() };
        for text in [answer, stored] {
            for leak in ["hunter2", "user", "steal", "the-path", "conversation", "private", "frag", "secret", "query", "orbit-api", "a1f3c2d4", "referrer", "sample", "t0k3n", "token", "/agents", "default-src", "deprecation", "?", "#"] {
                assert!(!text.contains(leak), "{leak:?} in {text}");
            }
        }
        assert_eq!(got["mode"], "enforce");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_endpoint_refuses_what_is_not_a_report() {
        let dir = tmp(); let app = app_at(&dir); let base = serve(app.clone()).await;
        let c = reqwest::Client::new();
        let st = |r: reqwest::Response| r.status().as_u16();
        assert_eq!(st(c.post(format!("{base}{REPORT_PATH}")).header("content-type", "text/plain").body(leaky().to_string()).send().await.unwrap()), 415);
        assert_eq!(st(c.post(format!("{base}{REPORT_PATH}")).header("content-type", "application/csp-report").body("{not json").send().await.unwrap()), 400);
        assert_eq!(post(&base, "application/json", &json!({ "hello": "world" })).await, 400);
        let big = json!({ "csp-report": { "effective-directive": "img-src", "blocked-uri": "inline", "script-sample": "x".repeat(BODY_MAX) } });
        assert_eq!(post(&base, "application/csp-report", &big).await, 413);
        assert!(counters(&base).await["entries"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_flood_is_cut_by_the_rate_and_the_cap() {
        let dir = tmp(); let app = app_at(&dir); let base = serve(app.clone()).await;
        // 120 different blocked hosts as fast as the loop goes: the burst is accepted, the rest is counted as limited
        for n in 0..120 { let r = json!({ "csp-report": { "effective-directive": "connect-src", "blocked-uri": format!("https://h{n}.example/p") } }); assert_eq!(post(&base, "application/csp-report", &r).await, 204); }
        let got = counters(&base).await;
        let kept = got["entries"].as_array().unwrap().iter().map(|e| e["count"].as_u64().unwrap()).sum::<u64>();
        let limited = got["limited"].as_u64().unwrap();
        assert_eq!(kept + limited, 120);
        assert!(kept >= BURST as u64 && kept <= BURST as u64 + 3, "{kept} accepted");
        // a batch counts each of its violations against the rate, and at most MAX_PER_BODY of them
        let many: Vec<Value> = (0..50).map(|n| json!({ "type": "csp-violation", "body": { "effectiveDirective": "connect-src", "blockedURL": format!("https://b{n}.example") } })).collect();
        assert_eq!(post(&base, "application/reports+json", &json!(many)).await, 204);
        let after = counters(&base).await;
        assert_eq!(after["limited"].as_u64().unwrap() + after["entries"].as_array().unwrap().iter().map(|e| e["count"].as_u64().unwrap()).sum::<u64>(), 120 + MAX_PER_BODY as u64);
        assert_eq!(after["cap"], MAX_ENTRIES);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_counters_outlive_the_service_and_are_written_once_for_a_burst() {
        let dir = tmp();
        {
            let app = app_at(&dir); start(&app); let base = serve(app.clone()).await;
            let since = app.store.get_kv(KV).unwrap().unwrap()["since"].as_i64().unwrap();
            assert!(since > 0, "the first start notes when counting began");
            for _ in 0..5 { assert_eq!(post(&base, "application/csp-report", &leaky()).await, 204); }
            // not yet: the write waits for the debounce
            assert!(app.store.get_kv(KV).unwrap().unwrap()["entries"].as_array().unwrap().is_empty());
            tokio::time::sleep(FLUSH_AFTER * 4).await;
            let stored = app.store.get_kv(KV).unwrap().unwrap();
            assert_eq!(stored["entries"][0]["count"], 5);
            assert!(!app.csp.flush_queued.load(Ordering::Acquire));
        }
        // a new process on the same data: the same counters, and they go on
        let app = app_at(&dir); start(&app); let base = serve(app.clone()).await;
        let got = counters(&base).await;
        assert_eq!(got["entries"].as_array().unwrap().len(), 1);
        assert_eq!(got["entries"][0]["count"], 5);
        assert_eq!(post(&base, "application/csp-report", &leaky()).await, 204);
        assert_eq!(counters(&base).await["entries"][0]["count"], 6);
        // a reset starts anew, at once
        assert_eq!(reqwest::Client::new().delete(format!("{base}{REPORT_PATH}")).send().await.unwrap().status().as_u16(), 204);
        assert!(app.store.get_kv(KV).unwrap().unwrap()["entries"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_page_carries_the_policy_and_nothing_else_does() {
        let dir = tmp(); let app = app_at(&dir); let base = serve(app.clone()).await;
        let c = reqwest::Client::new();
        let get = |path: &str, host: &str| c.get(format!("{base}{path}")).header("host", host).send();
        const RO: &str = "content-security-policy-report-only";
        const EN: &str = "content-security-policy";
        // no setting: the policy is enforced
        for path in ["/agents/", "/agents/index.html", "/agents/some/app/path"] {
            let r = get(path, "atlas.example:8445").await.unwrap();
            assert_eq!(r.status(), 200, "{path}");
            assert!(r.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
            let p = r.headers().get(EN).unwrap_or_else(|| panic!("{path}: no policy")).to_str().unwrap().to_string();
            assert_eq!(p, policy(page_hashes(), Some("atlas.example:8445")));
            assert!(p.contains("wss://atlas.example:8445") && p.contains("frame-src https://atlas.example:*"));
            assert!(r.headers().get(RO).is_none());
        }
        assert_eq!(counters(&base).await["mode"], "enforce");
        // a hostile Host still gets the page, with the host-free policy
        let r = get("/agents/", "evil.example;script-src").await.unwrap();
        assert_eq!(r.headers()[EN].to_str().unwrap(), policy(page_hashes(), None));
        // not an asset, not the manifest, not the API
        let asset = crate::Ui::iter().find(|f| f.starts_with("assets/")).map(|f| format!("/agents/{f}")).unwrap_or_else(|| "/agents/favicon.svg".into());
        for path in [asset.as_str(), "/manifest.webmanifest", "/agents/api/csp-report", "/agents/api/health", "/agents/nothing-here.js"] {
            let r = get(path, "atlas.example").await.unwrap();
            assert!(r.headers().get(RO).is_none() && r.headers().get(EN).is_none(), "{path} carries a policy");
        }
        // the switch: report sends the same policy as Report-Only; a mistyped value (a word or not) falls back to it; a
        // null is no setting; enforce is said outright; off sends none
        for (setting, want) in [(json!("report"), RO), (json!("enforse"), RO), (json!(true), RO), (Value::Null, EN), (json!("enforce"), EN)] {
            app.store.put_kv("settings", &json!({ "csp": setting })).unwrap();
            let r = get("/agents/", "atlas.example").await.unwrap();
            let other = if want == RO { EN } else { RO };
            assert!(r.headers().get(other).is_none(), "{setting}");
            assert_eq!(r.headers()[want].to_str().unwrap(), policy(page_hashes(), Some("atlas.example")), "{setting}");
            assert_eq!(counters(&base).await["mode"], if want == RO { "report" } else { "enforce" }, "{setting}");
        }
        app.store.put_kv("settings", &json!({ "csp": "off" })).unwrap();
        let r = get("/agents/", "atlas.example").await.unwrap();
        assert!(r.headers().get(RO).is_none() && r.headers().get(EN).is_none());
        assert_eq!(r.status(), 200);
        let _ = std::fs::remove_dir_all(dir);
    }
}
