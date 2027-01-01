//! The panel login in front of the "Agents" service. The core decides who is logged in (cloudd `login.rs`); this service
//! serves the app, its API and its WebSockets and relays many requests to the core with its own install key (proxy.rs,
//! loopback.rs) — which the core's gate lets through as one of the host's services. So the service must ask the core for every
//! request a browser makes, and obey.
//!
//! One decision, in the core: this module does not judge a cookie. It gathers the facts of a request (the method, the path
//! and query, the session cookie, the `Sec-Fetch-*` words, `Accept`, `Origin`, `Host`, whether the route is on the public
//! list below) — normalised in one place to the core's own limits (`Facts::of`) — and asks `POST /api/internal/auth/gate`
//! on the core's loopback port; the core answers with the very function its own middleware uses (`login::decide`). `pass`
//! runs the handler (the session in an `Extension`, the sliding re-issue of the cookie appended); `login` is a 303 to the
//! core's login page; `refuse` a 401.
//!
//! The question and its answer: the service sends the SHA-256 of each cookie value, never a value, and no install key — the
//! question carries a nonce, its time and an HMAC-SHA256 under the key over them and its body; the answer carries an HMAC over
//! the question's nonce and the answer's body, and one without it is no answer. Whatever squats the core's port while it
//! restarts learns neither the key nor a token, and is not obeyed. The core cannot set the cookie again (it holds no value):
//! it says which hash was the session's and the cookie's attributes, and the service composes the `Set-Cookie` from the value
//! it holds — only on an answer no shared cache keeps.
//!
//! Where it stands: on every listener a browser can reach (main.rs serves them all through `socket` and `tcp` here) — the
//! edge's unix socket, a TCP listener at another address than the loopback (the docker bridge of an edge made without the
//! socket), and the loopback port. Only a request that showed the install key on the loopback port (loopback.rs
//! `Came::Keyed`) is one of the host's services and passes without asking; the key check of the loopback port stays as it
//! is, in front of this one.
//!
//! The default is "needs a session": `is_public` is a short explicit list (the health route, what a browser fetches without
//! credentials to install the app, the routines' webhooks that carry their own secret). A public route without our cookie is
//! served as a stranger's without asking the core and without touching the memory of decisions.
//!
//! The memory: a `pass` that carries a session is reused for at most `FRESH` for the same facts (`key`: a hash of the set of
//! cookie values, the method, the `Sec-Fetch-*` words, `Origin`, `Host`, public or not — never a cookie value in clear); while
//! the core says the mode is `off`, nothing is asked for `FRESH`. Bounded (`CACHE_MAX`, the oldest goes). When the core does
//! not answer — a connection error, a timeout, a 5xx, an answer without its MAC; it restarts for a few seconds on every update
//! — it is marked down: for `DOWN_FOR` nobody asks, then one request at a time probes it while the others are answered from
//! memory. From memory: the last mode the core gave (kept in a file of the data directory) being `off` — pass, as before the
//! login; otherwise a `pass` for the same facts within `GRACE`; anything else gets a 503. A 4xx, or an answer the service
//! cannot act on, refuses that one request and changes nothing else.
//!
//! A connection that outlives its request — a WebSocket of the proxy, the hub, the voice stream; an event stream — let in on a
//! session while the login is enforced ends with the session (`SessionWatch`). With the login `off` or in `report` nothing is
//! watched.
//!
//! The token: in the request that brings it, in memory while the request (or its connection) lasts, in the `Set-Cookie` the
//! service composes — and nowhere else: not in the memory of decisions, a question to the core, a log line, a `Debug` or an
//! error text; no other request of the service carries the browser's `Cookie`.
use crate::loopback::Came;
use crate::App;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The session cookie of the panel (cloudd `caddy::PANEL_COOKIE`): the edge keeps it from apps and previews.
pub const COOKIE: &str = "__Host-cloudos-session";
/// The cookie values of our name looked at, at most (the core looks at as many).
const COOKIE_VALUES_MAX: usize = 8;
/// A path, a query, `Accept`, `Origin`, `Host`, at most this many bytes — the core's own limit (cloudd `login_api::GATE_TEXT_MAX`).
const TEXT_MAX: usize = 8192;
/// A `Sec-Fetch-*` word and a method, at most this many bytes (cloudd `login_api::GATE_WORD_MAX`).
const WORD_MAX: usize = 64;
/// A decision is reused this long for the same facts; `off` is remembered this long.
pub const FRESH: Duration = Duration::from_secs(2);
/// While the core does not answer, a `pass` this recent still lets the same facts through.
pub const GRACE: Duration = Duration::from_secs(60);
/// Decisions kept, at most: a stranger can send any number of different cookie values.
pub const CACHE_MAX: usize = 1024;
/// How long the core is given to answer one question.
const ASK_TIMEOUT: Duration = Duration::from_secs(3);
/// After the core did not answer, it is not asked again for this long: a burst of the app's requests does not wait for it
/// one by one.
pub const DOWN_FOR: Duration = Duration::from_secs(1);
/// The core's answer, at most (it is a few hundred bytes).
const ANSWER_MAX: usize = 16 * 1024;
/// A connection let in on a session asks the core again about it at most this often (`SessionWatch`).
pub const WATCH_EVERY: Duration = Duration::from_secs(15);
/// The file of the data directory that keeps the last mode the core gave.
pub const MODE_FILE: &str = "panel-login-mode";
/// The headers of the gate route's MACs and what they cover (cloudd `login::GATE_*`).
const NONCE_HEADER: &str = "x-cloudos-gate-nonce";
const TIME_HEADER: &str = "x-cloudos-gate-time";
const MAC_HEADER: &str = "x-cloudos-gate-mac";
const QUESTION: &[u8] = b"cloudos panel gate question v1";
const ANSWER: &[u8] = b"cloudos panel gate answer v1";

/// Who the gate let in: an `Extension` on every request it passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    /// A service of this host: it showed the install key on the loopback port.
    Keyed,
    /// A session of the panel login.
    Session(Session),
    /// The login is off: whoever reaches the service is the owner, as before the login.
    Open,
    /// `report`: no session; let through, counted by the core.
    Report,
    /// A public route without a session while the login is on — or while nobody can tell (the core does not answer).
    Stranger,
}

/// A session as the core names it: never the token.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Session {
    pub id: String,
    pub device_id: String,
    pub kind: String,
}

/// Whether a stranger asks: the health route tells such a caller only that the service is alive. A request no gate
/// marked (a router served without one: tests of other modules) is not a stranger's.
pub fn stranger(who: Option<&Who>) -> bool { matches!(who, Some(Who::Stranger)) }

// ---------------------------------------------------------------------------------------------------------------------
// The public list

/// The files a browser fetches without credentials to install the app from this service's own address: the icons
/// the manifest names, the icons the page's HTML links (agents/ui/public/manifest.webmanifest, index.html — a
/// test checks the list against them). The manifest itself is `/manifest.webmanifest` (main.rs).
pub const PWA_FILES: [&str; 5] = ["/agents/icon-192.png", "/agents/icon-512.png", "/agents/icon-512-maskable.png", "/agents/apple-touch-icon.png", "/agents/favicon.svg"];

/// The routes of the service that need no session. Default is "needs a session": this list is short and explicit, each
/// entry with why, matched on the path as the client sent it, method by method.
pub fn is_public(method: &Method, path: &str) -> bool {
    let get = *method == Method::GET || *method == Method::HEAD;
    match path {
        // the probes: alive or not — a stranger hears nothing else (api.rs `health`)
        crate::loopback::HEALTH => get,
        // the manifest the page links: on the separate address of "Agents" it is this service's; a browser fetches it, and
        // what it names, without credentials to install the app
        "/manifest.webmanifest" => get,
        p if PWA_FILES.contains(&p) => get,
        // a routine's webhook (routines.rs `hook_route`): its secret is the token in the path — 128 random bits, shaped as
        // the service makes them, compared before the body is read — and a signed one checks the body's signature besides;
        // a sender outside has no session
        p => *method == Method::POST && p.strip_prefix("/agents/api/hooks/rt_").is_some_and(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The facts

/// `s` cut to at most `max` bytes, on a character's edge.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max { return s.to_string() }
    let mut end = max;
    while !s.is_char_boundary(end) { end -= 1; }
    s[..end].to_string()
}

/// A header the core compares against a few fixed ASCII words or an origin: visible ASCII, or as absent — the core's rules
/// can never match a value that is not; cut to the core's limit.
fn visible(h: &HeaderMap, name: &str, max: usize) -> Option<String> { h.get(name).and_then(|v| v.to_str().ok()).map(|v| cut(v, max)) }

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// The SHA-256 of a cookie value, hex: what the core gets instead of the value (it keeps sessions by it).
fn hashed(v: &str) -> String { use sha2::Digest; hex(&sha2::Sha256::digest(v.as_bytes())) }

/// The facts of one request, as the core's gate takes them (cloudd `login_api::GateBody`). The cookie values are tokens:
/// they stay in this service's memory — the core gets their hashes — and no `Debug` shows them.
pub struct Facts {
    method: String,
    path: String,
    query: Option<String>,
    cookies: Vec<String>,
    site: Option<String>,
    mode: Option<String>,
    dest: Option<String>,
    accept: Option<String>,
    /// `Origin` and `Host` (for HTTP/2 the `:authority`) as the request carried them: a browser's WebSocket handshake has no
    /// `Sec-Fetch-*`, and the core's rule for such a request goes by these two.
    origin: Option<String>,
    host: Option<String>,
    public: bool,
}

impl std::fmt::Debug for Facts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Facts").field("method", &self.method).field("path", &self.path).field("cookies", &self.cookies.len()).field("site", &self.site).field("mode", &self.mode).field("dest", &self.dest).field("origin", &self.origin).field("host", &self.host).field("public", &self.public).finish_non_exhaustive()
    }
}

/// Every value of our cookie in the request's `Cookie` headers (HTTP/2 may split them into several), at most eight — read
/// as the core reads its own.
pub fn cookie_values(h: &HeaderMap) -> Vec<String> {
    let mut out = Vec::new();
    for v in h.get_all(header::COOKIE) {
        let Ok(s) = v.to_str() else { continue };
        for pair in s.split(';') {
            if let Some((n, val)) = pair.split_once('=') { if n.trim() == COOKIE { out.push(val.trim().to_string()); } }
            if out.len() >= COOKIE_VALUES_MAX { return out }
        }
    }
    out
}

impl Facts {
    /// The facts of a request — the one place they are made, to the core's own limits: whatever a request carries, the core
    /// can judge what is sent (a 400 of the core would refuse the owner's request). A path that is not one (`OPTIONS *`,
    /// `CONNECT`) is left as it is: `judgeable` says the core cannot take it.
    pub fn of(method: &Method, h: &HeaderMap, uri: &axum::http::Uri, public: bool) -> Self {
        Facts {
            method: cut(method.as_str(), WORD_MAX), path: cut(uri.path(), TEXT_MAX), query: uri.query().map(|q| cut(q, TEXT_MAX)), cookies: cookie_values(h),
            site: visible(h, "sec-fetch-site", WORD_MAX), mode: visible(h, "sec-fetch-mode", WORD_MAX), dest: visible(h, "sec-fetch-dest", WORD_MAX),
            accept: visible(h, header::ACCEPT.as_str(), TEXT_MAX), origin: visible(h, header::ORIGIN.as_str(), TEXT_MAX),
            host: visible(h, header::HOST.as_str(), TEXT_MAX).or_else(|| uri.authority().map(|a| cut(a.as_str(), TEXT_MAX))), public,
        }
    }
    /// Whether the core can judge the request: its path is a path (`*` and an empty one are not — such a request needs a
    /// session and is refused here, without asking).
    pub fn judgeable(&self) -> bool { self.path.starts_with('/') }
    /// What goes to the core: the cookie as the hashes of its values.
    pub(crate) fn body(&self) -> Vec<u8> {
        let cookies: Vec<String> = self.cookies.iter().map(|c| hashed(c)).collect();
        json!({ "method": self.method, "path": self.path, "query": self.query, "cookies": cookies, "sec_fetch_site": self.site, "sec_fetch_mode": self.mode, "sec_fetch_dest": self.dest, "accept": self.accept, "origin": self.origin, "host": self.host, "public": self.public }).to_string().into_bytes()
    }
    /// The key of a decision for these facts: a hash of the set of cookie values, the method, the `Sec-Fetch-*` words,
    /// `Origin`, `Host` and whether the route is public — what decides between a `pass` and anything else. The path and
    /// `Accept` only choose between `login` and `refuse` (and the page to come back to), which are never reused.
    pub(crate) fn key(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        let mut put = |b: &[u8]| { h.update((b.len() as u64).to_be_bytes()); h.update(b); };
        put(b"cloudos-agents panel gate v1");
        put(&[self.public as u8]);
        put(self.method.as_bytes());
        for w in [&self.site, &self.mode, &self.dest, &self.origin, &self.host] { match w { Some(w) => { put(b"+"); put(w.as_bytes()); } None => put(b"-") } }
        let mut set: Vec<&String> = self.cookies.iter().collect();
        set.sort();
        set.dedup();
        put(&(set.len() as u64).to_be_bytes());
        for c in set { put(c.as_bytes()); }
        h.finalize().into()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The question to the core and its answer

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// HMAC-SHA256 under `key` (the install key's text) over `domain` and each of `parts` with its length (8 bytes, big-endian)
/// before it — as cloudd `login::gate_mac` makes it.
fn mac(key: &str, domain: &[u8], parts: &[&[u8]]) -> HmacSha256 {
    use hmac::Mac;
    let mut m = <HmacSha256 as Mac>::new_from_slice(key.as_bytes()).expect("HMAC takes a key of any length");
    m.update(domain);
    for p in parts { m.update(&(p.len() as u64).to_be_bytes()); m.update(p); }
    m
}

/// 64 hex characters as 32 bytes.
fn unhex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 { return None }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() { *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?; }
    Some(out)
}

/// What the core decided (cloudd `login_api::internal_gate`).
struct Answer {
    mode: Mode,
    /// The mode's counter (cloudd `KV_MODE_COUNTER`): the order of the modes is the core's, not the order the questions went
    /// out in. None — the core could not read its state and `mode` is its fallback: the verdict stands for this request, the
    /// mode is not learned.
    counter: Option<u64>,
    verdict: Verdict,
    /// `login`: the page with `next`; `refuse`: the page.
    login_url: Option<HeaderValue>,
    session: Option<Session>,
    /// The re-issue of the session cookie: which of the values sent was the session's, the cookie's attributes.
    reissue: Option<(usize, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode { Off, Report, Enforce }

impl Mode {
    fn word(self) -> &'static str { match self { Mode::Off => "off", Mode::Report => "report", Mode::Enforce => "enforce" } }
    fn parse(w: &str) -> Option<Self> { match w.trim() { "off" => Some(Mode::Off), "report" => Some(Mode::Report), "enforce" => Some(Mode::Enforce), _ => None } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict { Pass, Login, Refuse }

#[derive(serde::Deserialize)]
struct RawReissue { cookie: usize, attributes: String }

#[derive(serde::Deserialize)]
struct Raw {
    mode: String,
    #[serde(default)]
    mode_counter: Option<u64>,
    decision: String,
    #[serde(default)]
    login_url: Option<String>,
    #[serde(default)]
    session: Option<Session>,
    #[serde(default)]
    reissue: Option<RawReissue>,
}

/// The answer, or nothing when it is not one the gate can act on: an unknown word, a refusal without the address of the
/// login page (or one that is not `https://`), a re-issue of a value that was not sent or with attributes that are not
/// plain — or a pass in `enforce` without a session for a route that is not public (that would be a core that judges
/// otherwise than its own gate).
fn parse(bytes: &[u8], facts: &Facts) -> Option<Answer> {
    let r: Raw = serde_json::from_slice(bytes).ok()?;
    let mode = Mode::parse(&r.mode)?;
    let verdict = match r.decision.as_str() { "pass" => Verdict::Pass, "login" => Verdict::Login, "refuse" => Verdict::Refuse, _ => return None };
    let login_url = match verdict {
        Verdict::Pass => None,
        _ => Some(r.login_url.filter(|u| u.starts_with("https://") && u.len() <= 4 * TEXT_MAX).and_then(|u| HeaderValue::from_str(&u).ok())?),
    };
    let reissue = match r.reissue {
        Some(ri) if ri.cookie < facts.cookies.len() && ri.attributes.starts_with("Path=/;") && ri.attributes.len() <= 256 && ri.attributes.bytes().all(|b| (0x20..0x7f).contains(&b) && b != b',') => Some((ri.cookie, ri.attributes)),
        Some(_) => return None,
        None => None,
    };
    if verdict == Verdict::Pass && mode == Mode::Enforce && r.session.is_none() && !facts.public { return None }
    Some(Answer { mode, counter: r.mode_counter, verdict, login_url, session: r.session, reissue })
}

/// What asking the core came to.
enum Asked {
    Answer(Answer),
    /// A signed refusal of the core (a 4xx), or a signed answer the gate cannot act on: that one request is refused, and no
    /// remembered `off` stands against it.
    Refused,
    /// A question too big to send, refused here, unsent: that one request is refused, nothing else changes.
    Unsent,
    /// A connection error, a timeout, an answer without the MAC of this very question — whatever its status: the core is
    /// not answering. A core from before the login has no gate route and looks so too: core and service are updated
    /// together (the service's binary comes inside the core's).
    Down,
}

/// The longest question the core's gate route reads (cloudd `login_api::BODY_MAX`): a longer one would get a refusal, so it is
/// not sent at all.
const QUESTION_MAX: usize = 64 * 1024;

/// The question, signed: a fresh nonce, the time, the MAC under `key` over them and the body (the key itself is not sent).
fn question(app: &App, key: &str, body: &[u8]) -> anyhow::Result<(reqwest::RequestBuilder, String)> {
    use hmac::Mac;
    use rand_core::RngCore;
    let mut n = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut n);
    let (nonce, time) = (hex(&n), chrono::Utc::now().timestamp().to_string());
    let tag = mac(key, QUESTION, &[nonce.as_bytes(), time.as_bytes(), body]).finalize().into_bytes();
    let url = reqwest::Url::parse(&app.core_url("/internal/auth/gate")?)?;
    let r = app.core_request_as(reqwest::Method::POST, url, false)?.timeout(ASK_TIMEOUT).header(header::CONTENT_TYPE, "application/json").header(NONCE_HEADER, &nonce).header(TIME_HEADER, &time).header(MAC_HEADER, hex(&tag)).body(body.to_vec());
    Ok((r, nonce))
}

/// The answer's body, read as it comes and given up past `ANSWER_MAX`: nothing that answers can make the service hold
/// more.
async fn read_limited(resp: &mut reqwest::Response) -> Option<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > ANSWER_MAX as u64) { return None }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if out.len() + chunk.len() > ANSWER_MAX { return None }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

/// Ask the core about `facts`. An answer is believed only with the MAC over its status, this question's nonce and its body
/// ; without it the key file is read once more — the core may have been installed again with a new key — and, when the key
/// changed, the question goes once more.
async fn ask(app: &App, facts: &Facts) -> Asked {
    let body = facts.body();
    if body.len() > QUESTION_MAX { return Asked::Unsent }
    let Some(mut key) = crate::channels::internal_key(app, false) else { return Asked::Down };
    for again in [false, true] {
        let Ok((req, nonce)) = question(app, &key, &body) else { return Asked::Down };
        let Ok(mut resp) = app.core_send(req).await else { return Asked::Down };
        let status = resp.status();
        let tag = resp.headers().get(MAC_HEADER).and_then(|v| v.to_str().ok()).and_then(unhex32);
        let Some(bytes) = read_limited(&mut resp).await else { return Asked::Down };
        // an answer without the MAC of this very question is nobody's answer: whatever answers in the core's place is not
        // obeyed — not even its refusals —, and a replayed answer is not one to this question
        let signed = tag.is_some_and(|t| { use hmac::Mac; mac(&key, ANSWER, &[status.as_str().as_bytes(), nonce.as_bytes(), &bytes]).verify_slice(&t).is_ok() });
        if !signed {
            if !again { if let Some(fresh) = crate::channels::internal_key(app, true).filter(|f| *f != key) { key = fresh; continue } }
            return Asked::Down;
        }
        if status != reqwest::StatusCode::OK { return Asked::Refused }
        return match parse(&bytes, facts) { Some(a) => Asked::Answer(a), None => Asked::Refused };
    }
    Asked::Down
}

// ---------------------------------------------------------------------------------------------------------------------
// The gate's memory

/// A `pass` with a session the core gave: who it let in, when, whether the login was enforced (then a connection is tied to
/// the session, `SessionWatch`).
struct Entry { at: Instant, who: Who, tied: bool }

#[derive(Default)]
struct Memory {
    entries: HashMap<[u8; 32], Entry>,
    /// When the core last said the mode is `off`.
    off_at: Option<Instant>,
    /// The mode of the newest answer applied: when it changes, nothing remembered from before is used again; while the core
    /// does not answer, `off` lets everything through as before the login.
    known: Option<Mode>,
    /// The highest counter of the mode seen: an answer with a lower one — judged by the core before a later change of the
    /// mode, whenever it arrives — changes no mode.
    counter: u64,
    /// The core answering `off` at a counter below `counter`, and since when without an answer to the contrary: after
    /// `LOWER_OFF_AFTER` that `off` is taken, its counter the new highest (a store replaced).
    lower_off: Option<(u64, Instant)>,
    /// What the mode file holds, as far as this process wrote (or read) it: a write that failed leaves it as it was, and the
    /// next answer writes again.
    persisted: Option<(Mode, u64)>,
    /// When the core was last found not answering: never moved back.
    down_at: Option<Instant>,
}

/// The gate of the service: its memory of the core's answers and its clock (tests stop it and move it). One for all
/// listeners.
pub struct Gate {
    memory: Mutex<Memory>,
    skew_ms: AtomicU64,
    /// Tests: the clock stands at this moment (plus `skew_ms`) and moves only when told.
    frozen: Option<Instant>,
    /// Where the last mode is kept (`MODE_FILE`); None — nowhere (tests). One writer at a time.
    mode_file: Option<std::path::PathBuf>,
    file_lock: Mutex<()>,
    /// A question is out that the others do not wait for: to a core marked down, or any while the login is off.
    asking: AtomicBool,
    /// Moves each time the core's answers show the login became `enforce`: connections let in without a session end then
    /// .
    enforced: tokio::sync::watch::Sender<u64>,
    /// Connections let in without a session open now, and whether the one task that asks for the mode for them runs.
    untied: AtomicUsize,
    polling: AtomicBool,
    /// Connections tied to their session so far (`SessionWatch::ended`): the tests see none is with the login off.
    watchers: AtomicU64,
    /// How often a tied connection asks about its session (`WATCH_EVERY`), how often the mode is asked for while connections
    /// without a session are open (`POLL_EVERY`), how long a stranger has for a body (`BODY_TIME`) — tests: less.
    watch_every: Duration,
    poll_every: Duration,
    body_time: Duration,
}

/// While connections let in without a session are open and the login is not known to be enforced, the mode is asked for this
/// often — one question for the whole process.
pub const POLL_EVERY: Duration = Duration::from_secs(15);
/// With the login off a request waits at most this long for the core's answer, then it is answered from memory and the
/// question goes on in the background.
pub const OFF_WAIT: Duration = Duration::from_millis(100);
/// How long a caller without a session has, in all, to deliver the body of a public route (cloudd
/// `login::STRANGER_BODY_TIME`). What is left: a stranger who keeps opening stalled bodies on a public POST route (the
/// webhooks) costs one descriptor for at most this long each — with the login off, for as long as he keeps it, as before the
/// login; that is bounded by the unit's descriptor limit and by the edge, not by this code. No pool of places: one would let
/// a stranger lock the owner out.
pub const BODY_TIME: Duration = Duration::from_secs(10);
/// With the login remembered `off` at a higher counter than the core now sends (its store replaced: restored from an older
/// copy, or made after a clock that ran ahead), the core's `off` at the lower counter is taken only after it has said so,
/// with that same counter and nothing to the contrary, for this long.
pub const LOWER_OFF_AFTER: Duration = Duration::from_secs(60);

impl Default for Gate {
    fn default() -> Self {
        Gate { memory: Mutex::new(Memory::default()), skew_ms: AtomicU64::new(0), frozen: None, mode_file: None, file_lock: Mutex::new(()), asking: AtomicBool::new(false), enforced: tokio::sync::watch::channel(0).0,
            untied: AtomicUsize::new(0), polling: AtomicBool::new(false), watchers: AtomicU64::new(0), watch_every: WATCH_EVERY, poll_every: POLL_EVERY, body_time: BODY_TIME }
    }
}

/// What the gate does with a request.
enum Applied {
    /// `epoch`: `Gate::enforced` before the question — a connection let in without a session ends if it moved since.
    Pass { who: Who, reissue: Option<HeaderValue>, tied: bool, at: Instant, epoch: u64 },
    Login(HeaderValue),
    Refuse(HeaderValue),
    /// The core does not answer and nothing recent stands for it.
    Unknown,
    /// The core refused the question (a signed 4xx) or answered what cannot be acted on: this request only.
    Refused,
}

/// What a tied connection learns about its session (`SessionWatch`).
enum Recheck { Stays, Ends, Unknown }

/// Marks that a question is out that others do not wait for, and unmarks it however it ends (a client gone drops it).
struct Asking(Arc<Gate>);
impl Drop for Asking { fn drop(&mut self) { self.0.asking.store(false, Ordering::Release); } }

impl Gate {
    /// The gate of a service with its data in `data`: the last mode the core gave, and its counter, are read from there
    /// (`MODE_FILE`: "enforce 1766500000000"; a file from before the counter — the word alone — is read as counter 0).
    pub fn new(data: &std::path::Path) -> Self {
        let file = data.join(MODE_FILE);
        let kept = std::fs::read_to_string(&file).ok().and_then(|t| parse_mode_file(&t));
        Gate { memory: Mutex::new(Memory { known: kept.map(|k| k.0), counter: kept.map_or(0, |k| k.1), persisted: kept, ..Default::default() }), mode_file: Some(file), ..Default::default() }
    }
    fn now(&self) -> Instant { self.frozen.unwrap_or_else(Instant::now) + Duration::from_millis(self.skew_ms.load(Ordering::Relaxed)) }
    /// Tests: a gate whose clock moves only by `advance`.
    #[cfg(test)]
    pub fn frozen() -> Self { Gate { frozen: Some(Instant::now()), ..Default::default() } }
    /// Tests: a frozen gate over the data directory `data` (its mode file).
    #[cfg(test)]
    pub fn frozen_at(data: &std::path::Path) -> Self { Gate { frozen: Some(Instant::now()), ..Gate::new(data) } }
    /// Tests: tied connections ask about their session this often.
    #[cfg(test)]
    pub fn watching_every(mut self, d: Duration) -> Self { self.watch_every = d; self }
    /// Tests: the mode is asked for this often while connections without a session are open.
    #[cfg(test)]
    pub fn polling_every(mut self, d: Duration) -> Self { self.poll_every = d; self }
    /// Tests: a stranger has this long for a body.
    #[cfg(test)]
    pub fn body_time(mut self, d: Duration) -> Self { self.body_time = d; self }
    /// Tests move the clock.
    #[cfg(test)]
    pub fn advance(&self, d: Duration) { self.skew_ms.fetch_add(d.as_millis() as u64, Ordering::Relaxed); }
    fn memory(&self) -> std::sync::MutexGuard<'_, Memory> { self.memory.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Decisions kept now.
    #[cfg(test)]
    pub fn kept(&self) -> usize { self.memory().entries.len() }
    /// Connections tied to their session so far.
    #[cfg(test)]
    pub fn watchers(&self) -> u64 { self.watchers.load(Ordering::Relaxed) }
    /// Tests: `body` as an event stream let in without a session-tied watch (`untied_body`), now.
    #[cfg(test)]
    pub fn untied_body_now(self: &Arc<Self>, app: &Arc<App>, body: axum::body::Body) -> axum::body::Body { self.untied_body(app, *self.enforced.borrow(), body) }
    /// Connections let in without a session open now; whether the task asking for the mode runs.
    #[cfg(test)]
    pub fn untied_open(&self) -> (usize, bool) { (self.untied.load(Ordering::Acquire), self.polling.load(Ordering::Acquire)) }
    /// Tests: the pause after a failure.
    #[cfg(test)]
    pub fn down_since(&self) -> Option<Instant> { self.memory().down_at }
    #[cfg(test)]
    pub fn now_for_tests(&self) -> Instant { self.now() }

    /// Who a public route's caller without our cookie is, from what is known — nothing is asked: the login last known `off`
    /// — the owner, as before; `report` — let through; on, or nothing known — a stranger.
    fn public_who(&self) -> Who {
        match self.memory().known { Some(Mode::Off) => Who::Open, Some(Mode::Report) => Who::Report, _ => Who::Stranger }
    }

    /// The core not answering, found at `at`: the pause starts there and never moves back.
    pub(crate) fn mark_down(&self, at: Instant, facts: &Facts) {
        let mut m = self.memory();
        // told once per outage: the method and the first three segments of the path, nothing else of the request
        if m.down_at.is_none() {
            let class: String = facts.path.trim_start_matches('/').split('/').take(3).collect::<Vec<_>>().join("/").chars().take(120).collect();
            tracing::warn!("panel sign-in: the core did not answer the question about the sign-in ({} /{class}) — what the core let through in the last {} s passes (with the sign-in off — everything); the rest gets a 503", crate::loopback::method_word(&facts.method), GRACE.as_secs());
        }
        m.down_at = Some(m.down_at.map_or(at, |d| d.max(at)));
    }

    /// What a question came to, written down when it is known: a failure marks the core down at that moment; an answer clears
    /// the mark and teaches the mode (`learn`); a signed refusal drops a remembered `off`; a question not sent changes nothing.
    fn record(&self, asked: &Asked, facts: &Facts) {
        let now = self.now();
        match asked {
            Asked::Down => self.mark_down(now, facts),
            Asked::Answer(a) => {
                if self.memory().down_at.take().is_some() { tracing::info!("panel sign-in: the core answers the questions about the sign-in again"); }
                self.learn(a, now);
            }
            Asked::Refused => {
                { let mut m = self.memory(); m.lower_off = None; forget_off(&mut m); }
                self.persist();
            }
            Asked::Unsent => {}
        }
    }

    /// Ask the core — unless it is marked down: for `DOWN_FOR` nobody asks, then one request at a time probes it and the
    /// others are answered from memory at once. With the login last known `off`, one question at a time always, and nobody
    /// waits for it longer than `OFF_WAIT`: it goes on in the background.
    async fn consult(self: &Arc<Self>, app: &Arc<App>, facts: &Arc<Facts>) -> Asked {
        let now = self.now();
        let (off, down) = { let m = self.memory(); (m.known == Some(Mode::Off), m.down_at) };
        let probe = match down { Some(d) if now.saturating_duration_since(d) < DOWN_FOR => return Asked::Down, Some(_) => true, None => false };
        let single = probe || off;
        if single && self.asking.swap(true, Ordering::AcqRel) { return Asked::Down }
        let (g, a, f) = (self.clone(), app.clone(), facts.clone());
        let question = async move {
            let _one = single.then(|| Asking(g.clone()));
            let asked = ask(&a, &f).await;
            g.record(&asked, &f);
            asked
        };
        if !off { return question.await }
        match tokio::time::timeout(OFF_WAIT, tokio::spawn(question)).await { Ok(Ok(asked)) => asked, _ => Asked::Down }
    }

    /// What an answer teaches (a signed refusal always beats a remembered `off`; the counter only orders `off`):
    /// - an answer that is not "`off`, pass" — a refusal, a `login`, `report` or `enforce`, with or without a counter, with a
    ///   lower one — drops a remembered `off` at once (memory and file): the gate stops passing without asking, which can
    ///   only cost a question to the core. It teaches its own mode only with a counter not below the highest seen (into
    ///   `enforce` it ends the connections let in without a session); without one — the fallback of a state the core cannot
    ///   read — or with a lower one, nothing more, and it ends nothing;
    /// - `off` is taken only with a counter not below the highest seen — or, below it, once the core has answered `off` with
    ///   that same counter for `LOWER_OFF_AFTER` without an answer to the contrary (its store replaced): its counter becomes
    ///   the highest. Until then every request asks the core, and the core's decision for it is applied as always.
    /// A change of the mode drops everything remembered from before; `off` is not asked about again for `FRESH`.
    fn learn(&self, a: &Answer, now: Instant) {
        let enforced = {
            let mut m = self.memory();
            if a.mode != Mode::Off || a.verdict != Verdict::Pass {
                m.lower_off = None;
                match a.counter.filter(|c| *c >= m.counter) {
                    Some(c) if a.mode != Mode::Off => { m.counter = c; take_mode(&mut m, a.mode, now) }
                    _ => { forget_off(&mut m); false }
                }
            } else {
                match a.counter {
                    // no counter: not the core's mode (the real core always sends one with `off`)
                    None => false,
                    Some(c) if c >= m.counter => { m.counter = c; m.lower_off = None; take_mode(&mut m, Mode::Off, now) }
                    Some(c) => match m.lower_off {
                        Some((lc, since)) if lc == c && now.saturating_duration_since(since) >= LOWER_OFF_AFTER => {
                            tracing::warn!("panel sign-in: for {} s the core has been answering “the sign-in is off” with a smaller counter of the mode ({c}) than the service remembers ({}) — the core's store was replaced; its counter is taken", LOWER_OFF_AFTER.as_secs(), m.counter);
                            m.counter = c;
                            m.lower_off = None;
                            take_mode(&mut m, Mode::Off, now)
                        }
                        Some((lc, _)) if lc == c => false,
                        _ => { m.lower_off = Some((c, now)); false }
                    },
                }
            }
        };
        if enforced { self.enforced.send_modify(|v| *v = v.wrapping_add(1)); }
        self.persist();
    }

    /// The mode file brought to what is known: the mode and its counter, or — nothing known — no file. What the gate falls
    /// back on while the core does not answer: with the login last known `off`, everything passes as before; an owner who turns
    /// the login on while the core is down gets it when the core is back. A write that fails is tried again with the next
    /// answer, so a stale `off` does not stay behind.
    fn persist(&self) {
        let Some(file) = &self.mode_file else { return };
        let _one = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (want, persisted) = { let m = self.memory(); (m.known.map(|k| (k, m.counter)), m.persisted) };
        if want == persisted { return }
        let done = match want {
            Some((mode, counter)) => { let tmp = file.with_extension("new"); std::fs::write(&tmp, format!("{} {counter}", mode.word())).and_then(|_| std::fs::rename(&tmp, file)) }
            None => std::fs::remove_file(file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        match done {
            Ok(()) => self.memory().persisted = want,
            Err(e) => tracing::warn!("panel sign-in: the mode {} was not written to {} — it will be with the core's next answer: {e}", want.map_or("(unknown)", |w| w.0.word()), file.display()),
        }
    }

    /// The decision for `facts`: remembered, asked, or — the core not answering — from memory.
    async fn decide(self: &Arc<Self>, app: &Arc<App>, facts: &Arc<Facts>) -> Applied {
        let key = facts.key();
        // before the question: a switch to `enforce` the answer shows ends a connection let in on this pass
        let epoch = *self.enforced.borrow();
        {
            let now = self.now();
            let m = self.memory();
            if m.off_at.is_some_and(|t| now.saturating_duration_since(t) < FRESH) { return Applied::Pass { who: Who::Open, reissue: None, tied: false, at: now, epoch } }
            if let Some(e) = m.entries.get(&key).filter(|e| now.saturating_duration_since(e.at) < FRESH) { return Applied::Pass { who: e.who.clone(), reissue: None, tied: e.tied, at: e.at, epoch } }
        }
        let a = match self.consult(app, facts).await {
            Asked::Answer(a) => a,
            Asked::Refused | Asked::Unsent => return Applied::Refused,
            Asked::Down => {
                let now = self.now();
                let m = self.memory();
                // the login last known `off`: as before the login, whatever the core does
                if m.known == Some(Mode::Off) { return Applied::Pass { who: Who::Open, reissue: None, tied: false, at: now, epoch } }
                if let Some(e) = m.entries.get(&key).filter(|e| now.saturating_duration_since(e.at) < GRACE) { return Applied::Pass { who: e.who.clone(), reissue: None, tied: e.tied, at: e.at, epoch } }
                return Applied::Unknown;
            }
        };
        let now = self.now();
        let counter = a.counter;
        match a.verdict {
            Verdict::Pass => {
                let tied = a.mode == Mode::Enforce && a.session.is_some();
                // without a session: the login off — the owner, as before; `report` — let through and counted; `enforce` —
                // only a public route passes, as a stranger's
                let who = match (a.session, a.mode) { (Some(s), _) => Who::Session(s), (None, Mode::Off) => Who::Open, (None, Mode::Report) => Who::Report, (None, Mode::Enforce) => Who::Stranger };
                // only a pass that carries a session is remembered — and only from an answer of the mode in force (its counter
                // is the highest seen)
                if matches!(who, Who::Session(_)) {
                    let mut m = self.memory();
                    if counter.is_some_and(|c| c >= m.counter) {
                        if m.entries.len() >= CACHE_MAX && !m.entries.contains_key(&key) {
                            m.entries.retain(|_, e| now.saturating_duration_since(e.at) < GRACE);
                            if m.entries.len() >= CACHE_MAX { if let Some(oldest) = m.entries.iter().min_by_key(|(_, e)| e.at).map(|(k, _)| *k) { m.entries.remove(&oldest); } }
                        }
                        m.entries.insert(key, Entry { at: now, who: who.clone(), tied });
                    }
                }
                // the re-issue, composed from the value this service holds — the session's own, by its index
                let reissue = a.reissue.and_then(|(i, attrs)| HeaderValue::from_str(&format!("{COOKIE}={}; {attrs}", facts.cookies[i])).ok()).map(|mut v| { v.set_sensitive(true); v });
                Applied::Pass { who, reissue, tied, at: now, epoch }
            }
            verdict => {
                self.memory().entries.remove(&key);
                let url = a.login_url.unwrap_or_else(|| HeaderValue::from_static("/"));
                if verdict == Verdict::Login { Applied::Login(url) } else { Applied::Refuse(url) }
            }
        }
    }

    /// The core asked again about a tied connection's facts (past the memory of decisions): a pass keeps it, a refusal ends
    /// it, and while the core does not answer nobody can tell.
    async fn recheck(self: &Arc<Self>, app: &Arc<App>, facts: &Arc<Facts>) -> Recheck {
        match self.consult(app, facts).await {
            Asked::Answer(a) => if a.verdict == Verdict::Pass { Recheck::Stays } else { Recheck::Ends },
            Asked::Refused | Asked::Unsent => Recheck::Ends,
            Asked::Down => Recheck::Unknown,
        }
    }

    /// A connection let in without a session: it runs as a task of its own, exactly as it would have run, and what waits
    /// here is woken twice at most — when the connection ends, or when the core's answers show the login became `enforce`
    /// (then the connection's task is ended). Nothing runs for a message.
    async fn untied<F>(self: &Arc<Self>, app: &Arc<App>, epoch: u64, fut: F) -> Option<F::Output> where F: std::future::Future + Send + 'static, F::Output: Send + 'static {
        let mut rx = self.enforced.subscribe();
        // enforced between the decision and now: not let on
        if *rx.borrow_and_update() != epoch { return None }
        self.untied.fetch_add(1, Ordering::AcqRel);
        let _open = UntiedOpen(self.clone());
        self.poll_mode(app);
        let mut conn = tokio::spawn(fut);
        let _abort = AbortOnDrop(conn.abort_handle());
        tokio::select! {
            out = &mut conn => out.ok(),
            Ok(()) = rx.changed() => None,
        }
    }

    /// An event stream let in without a session-tied watch: it ends when the login becomes `enforce`, as a WebSocket does. What
    /// waits for that is one task holding the receiver; the stream is the same body behind an abort flag — per event one atomic
    /// read, when the stream waits for its source one registration of its waker (no lock, nothing allocated). Enforced between
    /// the decision and now: it ends at once.
    fn untied_body(self: &Arc<Self>, app: &Arc<App>, epoch: u64, body: axum::body::Body) -> axum::body::Body {
        let mut rx = self.enforced.subscribe();
        if *rx.borrow_and_update() != epoch { return axum::body::Body::empty() }
        let (stream, stop) = futures_util::stream::abortable(body.into_data_stream());
        self.untied.fetch_add(1, Ordering::AcqRel);
        let open = UntiedOpen(self.clone());
        self.poll_mode(app);
        let waiting = tokio::spawn(async move { if rx.changed().await.is_ok() { stop.abort(); } });
        axum::body::Body::from_stream(Held { stream, alive: Some((open, AbortOnDrop(waiting.abort_handle()))) })
    }

    /// While connections let in without a session are open and the login is not known to be enforced, one task asks the core
    /// for the mode every `POLL_EVERY` — a question without cookies about a public route, which the core counts nowhere: the
    /// service learns the mode only by asking, and the answer `enforce` ends those connections. One task for the process.
    fn poll_mode(self: &Arc<Self>, app: &Arc<App>) {
        if self.polling.swap(true, Ordering::AcqRel) { return }
        let (g, a) = (self.clone(), app.clone());
        tokio::spawn(async move {
            let done = |g: &Gate| g.untied.load(Ordering::Acquire) == 0 || g.memory().known == Some(Mode::Enforce);
            loop {
                tokio::time::sleep(g.poll_every).await;
                if done(&g) {
                    g.polling.store(false, Ordering::Release);
                    // a connection that came meanwhile found the task running: take the polling back for it
                    if done(&g) || g.polling.swap(true, Ordering::AcqRel) { return }
                    continue;
                }
                let _ = g.consult(&a, &Arc::new(Facts::mode_question())).await;
            }
        });
    }
}

/// Ends the task of a connection when what waits on it goes (the server let the connection go).
struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop { fn drop(&mut self) { self.0.abort(); } }

/// A stream and what lives as long as it does (`Gate::untied_body`) — let go when the stream ends or is dropped.
struct Held<S, W> { stream: S, alive: Option<W> }
impl<S: futures_util::Stream + Unpin, W: Unpin> futures_util::Stream for Held<S, W> {
    type Item = S::Item;
    fn poll_next(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<S::Item>> {
        let me = self.get_mut();
        let p = std::pin::Pin::new(&mut me.stream).poll_next(cx);
        if let std::task::Poll::Ready(None) = p { me.alive = None; }
        p
    }
}

/// The mode an answer with a trusted counter gives: a change drops everything remembered from before; `off` is not asked
/// about again for `FRESH`. Whether it moved into `enforce`.
fn take_mode(m: &mut Memory, mode: Mode, now: Instant) -> bool {
    if mode == Mode::Off { m.off_at = Some(now); }
    if m.known == Some(mode) { return false }
    m.entries.clear();
    if mode != Mode::Off { m.off_at = None; }
    m.known = Some(mode);
    mode == Mode::Enforce
}

/// A remembered `off` no longer stands: nothing passes without asking the core until it says `off` again.
fn forget_off(m: &mut Memory) {
    m.off_at = None;
    if m.known == Some(Mode::Off) { m.known = None; m.entries.clear(); }
}

/// The mode file's text: the mode and its counter; the word alone (a file from before the counter) — counter 0.
fn parse_mode_file(t: &str) -> Option<(Mode, u64)> {
    let mut w = t.split_whitespace();
    let mode = Mode::parse(w.next()?)?;
    let counter = match w.next() { None => 0, Some(c) => c.parse().ok()? };
    Some((mode, counter))
}

/// An open connection let in without a session, counted while it lasts.
struct UntiedOpen(Arc<Gate>);
impl Drop for UntiedOpen { fn drop(&mut self) { self.0.untied.fetch_sub(1, Ordering::AcqRel); } }

impl Facts {
    /// The question that only asks for the mode: no cookie, the health route (public — the core counts it nowhere).
    fn mode_question() -> Self {
        Facts { method: "GET".into(), path: crate::loopback::HEALTH.into(), query: None, cookies: vec![], site: None, mode: None, dest: None, accept: None, origin: None, host: None, public: true }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// A connection that outlives its request ends with its session, or when the login becomes `enforce`

/// What ends a long-lived connection — the gate puts one on the request (a handler runs its connection in `until_ended`).
/// Tied to a session (the login enforced): it ends when the core stops passing the session. Let in without one — the login
/// `off` or in `report` — on a WebSocket: it ends when the login becomes `enforce`. A host service with the key gets none:
/// its connection is as it always was.
#[derive(Clone)]
pub struct SessionWatch(Watched);

#[derive(Clone)]
enum Watched {
    Tied { gate: Arc<Gate>, app: Arc<App>, facts: Arc<Facts>, at: Instant },
    Untied { gate: Arc<Gate>, app: Arc<App>, epoch: u64 },
}

impl SessionWatch {
    /// Ends when the session stops passing: the core is asked about it again every `WATCH_EVERY` (past the memory of
    /// decisions); anything but `pass` ends it; while the core does not answer, `GRACE` after the last pass. Counted in the
    /// gate's `watchers` when made. (An untied watch never ends this way: `until_ended` waits for `enforce` instead.)
    pub fn ended(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let tied = match &self.0 { Watched::Tied { gate, app, facts, at } => Some((gate.clone(), app.clone(), facts.clone(), *at)), Watched::Untied { .. } => None };
        if let Some((g, ..)) = &tied { g.watchers.fetch_add(1, Ordering::Relaxed); }
        async move {
            let Some((gate, app, facts, at)) = tied else { return std::future::pending().await };
            let mut last = at;
            loop {
                tokio::time::sleep(gate.watch_every).await;
                match gate.recheck(&app, &facts).await {
                    Recheck::Stays => last = gate.now(),
                    Recheck::Ends => return,
                    Recheck::Unknown => if gate.now().saturating_duration_since(last) >= GRACE { return },
                }
            }
        }
    }
}

/// `fut` — a connection's whole life — until it ends; tied to a session, until the session stops passing; let in without
/// one, until the login becomes `enforce` (then it is dropped: the connection closes). Without a watch nothing is made: the
/// connection is as it always was.
pub async fn until_ended<F>(watch: Option<SessionWatch>, fut: F) -> Option<F::Output> where F: std::future::Future + Send + 'static, F::Output: Send + 'static {
    match watch.map(|w| w.0) {
        None => Some(fut.await),
        Some(Watched::Untied { gate, app, epoch }) => gate.untied(&app, epoch, fut).await,
        Some(tied) => {
            let ended = SessionWatch(tied).ended();
            tokio::select! { out = fut => Some(out), _ = ended => None }
        }
    }
}

/// Whether an answer is an event stream (it lasts as long as its source: the gate ties it to the session).
fn event_stream(h: &HeaderMap) -> bool { h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.trim_start().to_ascii_lowercase().starts_with("text/event-stream")) }

/// Whether a request asks to become a WebSocket.
fn upgrade(h: &HeaderMap) -> bool { h.get(header::UPGRADE).and_then(|v| v.to_str().ok()).is_some_and(|u| u.trim().eq_ignore_ascii_case("websocket")) }

// ---------------------------------------------------------------------------------------------------------------------
// The layer and the listeners

/// The answer while the core does not answer and nothing recent stands for it (owner-facing).
pub const UNKNOWN_TEXT: crate::i18n::Text = text!("The core does not answer, and the sign-in cannot be checked now. Try again in a few seconds.");
/// The answer when the core refused the question about this request (owner-facing).
pub const UNCHECKED_TEXT: crate::i18n::Text = text!("The core did not accept the question about the sign-in for this request — the request was not let through.");

fn unavailable(path: &str, text: &str, code: &str) -> Response {
    let h = [(header::CACHE_CONTROL, "no-store"), (header::RETRY_AFTER, "5")];
    if path.starts_with("/agents/api/") { return (StatusCode::SERVICE_UNAVAILABLE, h, Json(json!({ "error": text, "code": code }))).into_response() }
    let page = format!("<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{} · AgentVerse OS</title><body style=\"font:16px system-ui;margin:3rem auto;max-width:32rem;padding:0 1rem\"><p>{text}</p></body></html>", crate::i18n::lang().code(), t!("Agents"));
    (StatusCode::SERVICE_UNAVAILABLE, h, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
}

/// The most a caller without a session may send to a public route (the routines' webhooks take 64 KB), as the core bounds its
/// own public routes (cloudd `login::bounded`).
pub const STRANGER_BODY_MAX: usize = 64 * 1024;

fn too_large() -> Response { (StatusCode::PAYLOAD_TOO_LARGE, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "error": t!("the body of the request is over 64 KB"), "code": "too_large" }))).into_response() }

/// The error of a stranger's body not delivered in time (`bounded`): a handler that reads the body answers 408 and closes.
#[derive(Debug)]
pub struct TooSlow;
impl std::fmt::Display for TooSlow { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(t!("the body of the request did not come within 10 seconds")) } }
impl std::error::Error for TooSlow {}

/// Whether the reading of a body failed because the stranger did not deliver it in time.
pub fn too_slow(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if err.is::<TooSlow>() { return true }
        if let Some(io) = err.downcast_ref::<std::io::Error>() { if io.get_ref().is_some_and(|inner| inner.is::<TooSlow>()) { return true } }
        cur = err.source();
    }
    false
}

/// The answer to a stranger's body not delivered in time: 408, and the connection is closed.
pub fn too_slow_answer() -> Response { (StatusCode::REQUEST_TIMEOUT, [(header::CACHE_CONTROL, "no-store"), (header::CONNECTION, "close")], Json(json!({ "error": t!("the body of the request did not come within 10 seconds"), "code": "too_slow" }))).into_response() }

/// Whether a request announces a body: a `Content-Length` above 0, a `Transfer-Encoding` (chunked), or a body that is not
/// over before it starts (HTTP/2) — cloudd `login::announces_body`.
fn announces_body(req: &Request) -> bool {
    use axum::body::HttpBody;
    let declared = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).map(|v| v.trim().parse::<u64>().map_or(true, |n| n > 0));
    declared == Some(true) || req.headers().contains_key(header::TRANSFER_ENCODING) || !req.body().is_end_stream()
}

/// The answer to a GET or HEAD of a public route that announces a body: 400 at once, nothing read, and the connection is
/// closed.
fn body_not_taken() -> Response { (StatusCode::BAD_REQUEST, [(header::CACHE_CONTROL, "no-store"), (header::CONNECTION, "close")], Json(json!({ "error": t!("a GET or HEAD request has no body"), "code": "body_not_allowed" }))).into_response() }

/// A request to a public route by a caller without a session, its body bounded — and not read here: a GET or HEAD that
/// announces a body is refused at once; a declared length above `STRANGER_BODY_MAX` is refused at once, and the body stops at
/// it as the handler reads it, if it reads it at all (the webhook looks at its token first); and — `deadline` — the gate's
/// `body_time` after now ends it in all (a body that never finishes holds a connection no longer). With the login off there
/// is no deadline: nothing is refused that was not before the login.
fn bounded(req: Request, gate: &Gate, deadline: bool) -> Result<Request, Response> {
    use futures_util::StreamExt;
    if matches!(*req.method(), Method::GET | Method::HEAD) {
        return if announces_body(&req) { Err(body_not_taken()) } else { Ok(req) };
    }
    let declared = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > STRANGER_BODY_MAX as u64) { return Err(too_large()) }
    let (parts, body) = req.into_parts();
    let deadline = deadline.then(|| tokio::time::Instant::now() + gate.body_time);
    let body = futures_util::stream::unfold((body.into_data_stream(), 0usize, false), move |(mut inner, mut seen, done)| async move {
        if done { return None }
        let next = match deadline {
            Some(d) => match tokio::time::timeout_at(d, inner.next()).await {
                Err(_) => return Some((Err(std::io::Error::new(std::io::ErrorKind::TimedOut, TooSlow)), (inner, seen, true))),
                Ok(next) => next,
            },
            None => inner.next().await,
        };
        match next {
            None => None,
            Some(Err(e)) => Some((Err(std::io::Error::other(e)), (inner, seen, true))),
            Some(Ok(chunk)) => {
                seen += chunk.len();
                if seen > STRANGER_BODY_MAX { return Some((Err(std::io::Error::other(t!("the body of the request is over 64 KB"))), (inner, seen, true))) }
                Some((Ok(chunk), (inner, seen, false)))
            }
        }
    });
    Ok(Request::from_parts(parts, axum::body::Body::from_stream(body)))
}

/// Whether an answer may be kept by a shared cache (`Cache-Control` without `no-store` or `private`): the re-issued session
/// cookie is never set on one (cloudd `login::shared_cacheable`).
fn shared_cacheable(h: &HeaderMap) -> bool {
    let mut any = false;
    for v in h.get_all(header::CACHE_CONTROL) {
        any = true;
        let text = String::from_utf8_lossy(v.as_bytes()).to_ascii_lowercase();
        if text.split(',').any(|d| matches!(d.split('=').next().unwrap_or("").trim(), "no-store" | "private")) { return false }
    }
    any
}

async fn check(State((app, gate)): State<(Arc<App>, Arc<Gate>)>, mut req: Request, next: Next) -> Response {
    // a service of this host, with the install key on the loopback port (loopback.rs marks it); a request no listener
    // marked is taken for a keyless one
    if req.extensions().get::<Came>() == Some(&Came::Keyed) {
        req.extensions_mut().insert(Who::Keyed);
        return next.run(req).await;
    }
    let public = is_public(req.method(), req.uri().path());
    let ws = upgrade(req.headers());
    let facts = Facts::of(req.method(), req.headers(), req.uri(), public);
    let no_store = (header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // a request the core cannot judge (`OPTIONS *`, `CONNECT`) needs a session it cannot show: refused here, nothing asked
    if !facts.judgeable() { return (StatusCode::UNAUTHORIZED, [no_store], Json(json!({ "error": "login_required" }))).into_response() }
    let untied = |epoch: u64| ws.then(|| SessionWatch(Watched::Untied { gate: gate.clone(), app: app.clone(), epoch }));
    // a public route without our cookie: a stranger's (or the owner's while the login is off) — nothing asked, nothing kept
    if public && facts.cookies.is_empty() {
        let (who, epoch) = (gate.public_who(), *gate.enforced.borrow());
        req = match bounded(req, &gate, who != Who::Open) { Ok(r) => r, Err(resp) => return resp };
        req.extensions_mut().insert(who);
        if let Some(w) = untied(epoch) { req.extensions_mut().insert(w); }
        let resp = next.run(req).await;
        if !event_stream(resp.headers()) { return resp }
        let (parts, body) = resp.into_parts();
        return Response::from_parts(parts, gate.untied_body(&app, epoch, body));
    }
    let facts = Arc::new(facts);
    match gate.decide(&app, &facts).await {
        Applied::Pass { who, reissue, tied, at, epoch } => {
            // a public route for a caller without a session: what it sends is bounded
            if public && !matches!(who, Who::Session(_)) { req = match bounded(req, &gate, who != Who::Open) { Ok(r) => r, Err(resp) => return resp }; }
            let watch = tied.then(|| SessionWatch(Watched::Tied { gate: gate.clone(), app: app.clone(), facts: facts.clone(), at }));
            req.extensions_mut().insert(who);
            if let Some(w) = watch.clone().or_else(|| untied(epoch)) { req.extensions_mut().insert(w); }
            let mut resp = next.run(req).await;
            if let Some(c) = reissue { if !resp.headers().contains_key(header::SET_COOKIE) && !shared_cacheable(resp.headers()) { resp.headers_mut().append(header::SET_COOKIE, c); } }
            // an event stream let in on a session ends with it; one let in without — the login off or in `report` — when the
            // login becomes `enforce`
            if event_stream(resp.headers()) {
                use futures_util::StreamExt;
                let (parts, body) = resp.into_parts();
                resp = Response::from_parts(parts, match watch {
                    Some(w) => axum::body::Body::from_stream(body.into_data_stream().take_until(w.ended())),
                    None => gate.untied_body(&app, epoch, body),
                });
            }
            resp
        }
        Applied::Login(url) => (StatusCode::SEE_OTHER, [(header::LOCATION, url), no_store]).into_response(),
        Applied::Refuse(url) => (StatusCode::UNAUTHORIZED, [no_store], Json(json!({ "error": "login_required", "login": url.to_str().unwrap_or("") }))).into_response(),
        // a public route stays reachable, as a stranger's; anything else is refused while nobody can tell
        Applied::Unknown | Applied::Refused if public => {
            req = match bounded(req, &gate, true) { Ok(r) => r, Err(resp) => return resp };
            req.extensions_mut().insert(Who::Stranger);
            next.run(req).await
        }
        Applied::Unknown => unavailable(&facts.path, UNKNOWN_TEXT.now(), "login_unknown"),
        Applied::Refused => unavailable(&facts.path, UNCHECKED_TEXT.now(), "login_unchecked"),
    }
}

/// `router` behind the gate: every route and the fallback (inside the marks of the listener — the gate reads `Came`).
fn guard(router: Router, app: &Arc<App>, gate: &Arc<Gate>) -> Router { router.layer(axum::middleware::from_fn_with_state((app.clone(), gate.clone()), check)).layer(axum::middleware::from_fn(crate::i18n::speak)) }

/// The routes of the edge's unix socket: marked `Came::Socket` (loopback.rs), behind the gate.
pub fn socket(router: Router, app: &Arc<App>, gate: &Arc<Gate>) -> Router { crate::loopback::from_socket(guard(router, app, gate)) }
/// The routes of a TCP listener at `local`: the loopback's key check (loopback.rs `router_for`) in front, the gate behind
/// it — on the loopback port a request with the key passes the gate, one without asks like any other.
pub fn tcp(router: Router, app: &Arc<App>, gate: &Arc<Gate>, local: SocketAddr) -> Router { crate::loopback::router_for(guard(router, app, gate), app, local) }
/// A TCP listener whose address cannot be told: asked for the key as a loopback one, behind the gate.
pub fn tcp_unknown(router: Router, app: &Arc<App>, gate: &Arc<Gate>) -> Router { crate::loopback::guarded(guard(router, app, gate), app) }
