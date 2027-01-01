//! The control panel's login: device keys (passkeys, `webauthn.rs`), long-lived device sessions and the request gate in
//! front of every handler of the core.
//!
//! Before this, whoever reached the panel over the network was its owner. Now, in `enforce`, a request reaches a handler
//! only with a session of an enrolled device or with the install key of the host's own services; a short, explicit list of
//! public routes (`is_public`) is the only exception. `report` evaluates every request the same way but lets everything
//! through and counts what it would have refused; `off` does not look.
//!
//! The mode: `CLOUDD_PANEL_LOGIN` in the env file is an override (the owner's way back in from the server: `off` plus a
//! restart opens the panel as before); without it the mode is kept in the store (kv `panel_login.mode`, `off` by default)
//! and changed by the enable action, the API and `cloudd login` without a restart.
//!
//! A session comes into being only four ways (`Login::login`, `Login::pair`/`pair_plain`, `Login::enable`,
//! `Login::automation`): a passkey assertion with user verification from an enrolled credential, a pairing code (one code,
//! one device), the atomic enable while the login is off, the root CLI. The token is 32 random bytes; the store keeps only
//! its SHA-256. The token is never logged, never put into an event or an error, and has no `Debug` of its own (`Token`).
//!
//! The live devices and sessions are kept in memory (`Inner`), loaded at start; every change goes through this module, one
//! store transaction first, memory after. A state that cannot be read makes the login "broken": the gate then refuses as in
//! `enforce` unless the env file says otherwise (fail closed).
//!
//! The store is the source of truth: every write bumps a generation counter in the same transaction (kv
//! `panel_login.generation`), and a running core compares it at most every `GENERATION_EVERY` seconds — and at once before
//! it refuses a cookie it does not know — and reads the state again when it moved. So `cloudd login …` writes the store
//! directly, with or without a running core, and the core follows within two seconds.

use crate::config::PanelLogin;
use crate::store::Store;
use crate::webauthn::{self, NewCredential, Rp};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The session cookie (reserved: the edge keeps it from apps, previews and Coder).
pub const COOKIE: &str = crate::caddy::PANEL_COOKIE;
/// 400 days — the browsers' cap on a cookie's life. The server's own expiry is `remember_days` since the last visit.
pub const COOKIE_MAX_AGE: i64 = 34_560_000;
/// The cookie is set again (same token, fresh Max-Age) at most this often while the session is used: it slides.
pub const REISSUE_EVERY: i64 = 86_400;
/// `last_seen_at` is written at most this often per session (memory has it to the second).
pub const SEEN_WRITE_EVERY: i64 = 60;
/// A pairing code lives ten minutes, takes five wrong guesses, makes one device.
pub const CODE_TTL: i64 = 600;
pub const CODE_TRIES: u32 = 5;
/// A ceremony's challenge (and a pairing ticket) lives as long as the browser is told to wait (`webauthn::TIMEOUT_MS`).
/// Nothing is kept for an issued one (`Login::challenge`).
pub const CHALLENGE_TTL: i64 = 300;
/// A failed answer of a ceremony a stranger may call is never given earlier than this after the request began: whether a
/// code is active, whether a credential id is known, must not show in the time (`Pacer`).
pub const FAILURE_FLOOR: Duration = Duration::from_millis(30);
/// A running core compares its state with the store's generation at most this often (seconds), and at once before it
/// refuses a cookie it does not know.
pub const GENERATION_EVERY: i64 = 2;
/// An automation session (`cloudd login session`) ends at most this long after it began.
pub const AUTOMATION_TTL_MAX: i64 = 86_400;
/// `remember_days` the owner may choose: a month, three months, until revoked.
pub const REMEMBER_DAYS: [u32; 3] = [30, 90, 0];
/// The cookie values of our name looked at in one request (a page on another port may have set one more).
const COOKIE_VALUES_MAX: usize = 8;
const NAME_MAX: usize = 64;
const AGENT_MAX: usize = 200;
const HOST_MAX: usize = 255;
/// Kinds of requests remembered for the log within a minute (as `api::LoopbackKeyState`).
const REPORT_KINDS_MAX: usize = 256;

pub const KV_MODE: &str = "panel_login.mode";
pub const KV_SETTINGS: &str = "panel_login.settings";
pub const KV_USER: &str = "panel_login.user";
/// Bumped by every login write, in its transaction (`Store::login_apply`).
pub const KV_GENERATION: &str = "panel_login.generation";
/// The counter of the stored mode: moves with every change of the mode, in its transaction, and only grows
/// (`Store::login_apply`). The gate route's answer carries it: the service orders the modes it learns by it, not by the order
/// its questions went out.
pub const KV_MODE_COUNTER: &str = "panel_login.mode_counter";

/// A request's method as a log line and the map behind its once-a-minute limit keep it: one of the standard words, or
/// `OTHER` — a method is caller-chosen text of any length.
pub fn method_word(m: &str) -> &'static str {
    const KNOWN: [&str; 9] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE"];
    KNOWN.iter().find(|k| **k == m).copied().unwrap_or("OTHER")
}

/// At most one log line a minute for each of a bounded set of kinds, with how many were not written in between — for what
/// a stranger can make the core say as often as it likes (a failed ceremony, an unknown install code).
pub struct Quiet {
    seen: Mutex<HashMap<String, (Instant, u64)>>,
}

impl Default for Quiet { fn default() -> Self { Quiet { seen: Mutex::new(HashMap::new()) } } }

impl Quiet {
    /// Kinds kept: the callers pass a few fixed words; past this, a new kind is only counted.
    const KINDS_MAX: usize = 64;
    /// Whether a line of `kind` is due now: Some(how many of it were held back since the last line).
    pub fn tell(&self, kind: &str, now: Instant) -> Option<u64> {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, held)) = seen.get_mut(kind) {
            if now.saturating_duration_since(*at) < Duration::from_secs(60) { *held += 1; return None }
            let n = *held;
            *at = now;
            *held = 0;
            return Some(n);
        }
        if seen.len() >= Self::KINDS_MAX { return None }
        seen.insert(kind.chars().take(120).collect(), (now, 0));
        Some(0)
    }
}

/// How long a failed ceremony waits before it answers (`FAILURE_FLOOR` after the request began) — on the real clock, or,
/// in tests, on a clock of its own that only records the waits (nothing sleeps).
pub struct Pacer {
    floor: Duration,
    /// Tests: the clock stands here and the waits are written down instead of slept.
    fake: Option<Mutex<(Instant, Vec<Duration>)>>,
}

impl Pacer {
    pub fn real(floor: Duration) -> Self { Pacer { floor, fake: None } }
    pub fn fake(floor: Duration) -> Self { Pacer { floor, fake: Some(Mutex::new((Instant::now(), Vec::new()))) } }
    /// When a request began, on this pacer's clock.
    pub fn start(&self) -> Instant { match &self.fake { Some(f) => f.lock().unwrap_or_else(|e| e.into_inner()).0, None => Instant::now() } }
    /// Wait until `floor` after `started`.
    pub async fn hold(&self, started: Instant) {
        match &self.fake {
            Some(f) => { let mut f = f.lock().unwrap_or_else(|e| e.into_inner()); let left = (started + self.floor).saturating_duration_since(f.0); f.1.push(left); }
            None => { let left = (started + self.floor).saturating_duration_since(Instant::now()); if !left.is_zero() { tokio::time::sleep(left).await; } }
        }
    }
    /// Tests: move the clock; the waits written down so far (taken).
    #[cfg(test)]
    pub fn advance(&self, d: Duration) { if let Some(f) = &self.fake { f.lock().unwrap().0 += d; } }
    #[cfg(test)]
    pub fn waits(&self) -> Vec<Duration> { self.fake.as_ref().map(|f| std::mem::take(&mut f.lock().unwrap().1)).unwrap_or_default() }
}

/// What kind of device a session belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    /// A passkey: logs in again by itself.
    Passkey,
    /// Paired by a code alone (a device without WebAuthn): once its session ends, it needs a new code.
    Code,
    /// A session for scripts made by `cloudd login session`, absolute expiry.
    Automation,
}

impl DeviceKind {
    pub fn as_str(self) -> &'static str { match self { Self::Passkey => "passkey", Self::Code => "code", Self::Automation => "automation" } }
    pub fn parse(s: &str) -> Option<Self> { match s { "passkey" => Some(Self::Passkey), "code" => Some(Self::Code), "automation" => Some(Self::Automation), _ => None } }
    /// A way back in for the owner: passkey and code devices, not a script's.
    fn owners(self) -> bool { self != Self::Automation }
}

/// An enrolled device (a row of `login_devices`).
#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub created_at: i64,
    /// `enable`, `code:server`, `code:<device id>`, `cli`.
    pub created_via: String,
    pub credential_id: Option<Vec<u8>>,
    /// The COSE key bytes.
    pub public_key: Option<Vec<u8>>,
    pub algorithm: Option<i64>,
    pub sign_count: u32,
    pub backup_eligible: bool,
    pub backup_state: bool,
    pub transports: Vec<String>,
    pub last_used_at: Option<i64>,
    pub user_agent: String,
}

/// Never the credential id or the key: a `Debug` may end up in a log.
impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("Device").field("id", &self.id).field("name", &self.name).field("kind", &self.kind).finish_non_exhaustive() }
}

/// A live session (a row of `login_sessions`): the token's SHA-256, never the token.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub token_hash: [u8; 32],
    pub device_id: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    /// Absolute end — automation sessions only.
    pub expires_at: Option<i64>,
    /// The host name the session was made on.
    pub host: String,
}

impl std::fmt::Debug for SessionRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("SessionRow").field("id", &self.id).field("device_id", &self.device_id).finish_non_exhaustive() }
}

/// An unused pairing code (a row of `login_codes`): a salted SHA-256, never the code.
#[derive(Clone, PartialEq, Eq)]
pub struct CodeRow {
    pub id: String,
    pub salt: [u8; 16],
    pub hash: [u8; 32],
    pub created_at: i64,
    pub expires_at: i64,
    /// `server` or the id of the device that issued it.
    pub issued_by: String,
    pub attempts: u32,
    /// Whether the code may make a device without a passkey (`pair/plain`). A typed code can be phished — a look-alike page
    /// on another port of the host takes it and redeems it from its own server — while a passkey cannot (the ceremony's
    /// origin is checked, the port included): a code issued through the API makes a passkey device only, as long as the
    /// installation can do passkeys at all. `cloudd login add-device --without-key` issues one that may.
    pub without_key: bool,
}

impl std::fmt::Debug for CodeRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("CodeRow").field("id", &self.id).field("attempts", &self.attempts).finish_non_exhaustive() }
}

/// One step of a change, applied by `Store::login_apply` in one transaction with the others of the change.
#[derive(Clone)]
pub enum LoginOp {
    WipeAll,
    PutDevice(Device),
    DisableDevice { id: String, at: i64 },
    RenameDevice { id: String, name: String },
    DeviceUsed { id: String, at: i64, sign_count: Option<u32> },
    PutSession(SessionRow),
    RevokeSession { id: String, at: i64 },
    RevokeDeviceSessions { device_id: String, at: i64, except: Option<String> },
    RevokeOtherSessions { except: String, at: i64 },
    SessionSeen { id: String, at: i64 },
    DeleteSession { id: String },
    PutCode(CodeRow),
    /// Every unused code ends (replaced, cancelled, burned).
    EndCodes { at: i64 },
    CodeAttempts { id: String, attempts: u32 },
    /// One code ends (expired, burned) — if it is still unused.
    EndCode { id: String, at: i64 },
    /// The code makes its device: exactly once — a code already used fails the transaction.
    CodeUsed { id: String, at: i64, device: Option<String> },
    Kv { key: String, value: Value },
}

/// A session token in clear. It lives in the cookie the core sets and in the request that brings it back, and in
/// nothing else: no `Debug`, `Display` or `Serialize` shows it.
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Token(…)") }
}

impl Token {
    fn new() -> Self { Token(webauthn::b64url(&random::<32>())) }
    /// The `Set-Cookie` value that gives the browser this session.
    pub fn set_cookie(&self) -> HeaderValue {
        HeaderValue::from_str(&format!("{COOKIE}={}; {}", self.0, cookie_attributes())).unwrap_or_else(|_| HeaderValue::from_static(""))
    }
    /// The cookie value for a script (`cloudd login session` prints it, nothing else).
    pub fn expose(&self) -> &str { &self.0 }
}

/// The `Set-Cookie` value that ends the session cookie in the browser.
pub fn clear_cookie() -> HeaderValue { HeaderValue::from_static("__Host-cloudos-session=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0") }

/// The attributes of the session cookie, after its value: the "Agents" service composes the sliding re-issue from the value
/// it holds and these (it never sends the core a value, `/api/internal/auth/gate`).
pub fn cookie_attributes() -> String { format!("Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={COOKIE_MAX_AGE}") }

/// A value shaped like a token: 32 bytes in base64url without padding.
fn token_shaped(v: &str) -> bool { v.len() == 43 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') }

/// What the store and memory keep of a token — and what the "Agents" service sends instead of a cookie value.
pub fn token_hash(v: &str) -> [u8; 32] { webauthn::sha256(v.as_bytes()) }

// ---- the gate route's own authentication: HMAC-SHA256 under the install key, both ways ----

/// What the MAC of a question of the "Agents" service covers, and of the core's answer (`gate_mac`).
pub const GATE_QUESTION: &[u8] = b"cloudos panel gate question v1";
pub const GATE_ANSWER: &[u8] = b"cloudos panel gate answer v1";
/// A question whose time is further than this from the core's clock (seconds) is not answered.
pub const GATE_SKEW: i64 = 30;
/// The headers of the gate route's MACs: a fresh nonce and the time of the question; the MAC of a question, and of its answer.
pub const GATE_NONCE_HEADER: &str = "x-cloudos-gate-nonce";
pub const GATE_TIME_HEADER: &str = "x-cloudos-gate-time";
pub const GATE_MAC_HEADER: &str = "x-cloudos-gate-mac";

/// HMAC-SHA256 under `key` (the install key's text) over `domain` and each of `parts` with its length (8 bytes, big-endian)
/// before it: a question — its nonce, its time, its body; an answer — the question's nonce and the answer's body.
pub fn gate_mac(key: &str, domain: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_bytes());
    let mut ctx = ring::hmac::Context::with_key(&k);
    ctx.update(domain);
    for p in parts { ctx.update(&(p.len() as u64).to_be_bytes()); ctx.update(p); }
    ctx.sign().as_ref().try_into().unwrap_or([0; 32])
}

/// Whether `tag` is the MAC of `parts` under `key` — compared in constant time (`ring::hmac::verify`).
pub fn gate_mac_ok(key: &str, domain: &[u8], parts: &[&[u8]], tag: &[u8]) -> bool {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_bytes());
    let mut msg = domain.to_vec();
    for p in parts { msg.extend_from_slice(&(p.len() as u64).to_be_bytes()); msg.extend_from_slice(p); }
    ring::hmac::verify(&k, &msg, tag).is_ok()
}

/// Who made a request, as the gate found it — an extension on every request behind the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// Showed the install key: a service of this host or its CLI.
    Internal,
    Session(SessionInfo),
    Anonymous,
}

/// What a handler and the log know of a session: never the token.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub device_id: String,
    pub kind: DeviceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub remember_days: u32,
}

impl Default for Settings { fn default() -> Self { Settings { remember_days: 90 } } }

/// What a ceremony's challenge was issued for. A pairing's challenge is bound to its code (the code id comes back in the
/// pairing's ticket, `Login::ticket`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    Login,
    Enable,
    Pair { code_id: String },
}

impl Purpose {
    fn byte(&self) -> u8 { match self { Purpose::Login => 1, Purpose::Enable => 2, Purpose::Pair { .. } => 3 } }
    /// What else the tag covers: the code id of a pairing.
    fn bound(&self) -> &[u8] { match self { Purpose::Pair { code_id } => code_id.as_bytes(), _ => &[] } }
}

/// A challenge: 16 random bytes ‖ the purpose (1) ‖ the end of its life (8, unix seconds) ‖ HMAC-SHA256 tag (32).
const CHALLENGE_LEN: usize = 16 + 1 + 8 + 32;
/// A ticket: 16 random bytes ‖ the end of its life (8) ‖ the code id (a uuid, 36) ‖ tag (32).
const TICKET_LEN: usize = 16 + 8 + 36 + 32;

/// A session in memory: the row, when its `last_seen_at` was last written, when the cookie was last set.
struct Live { row: SessionRow, written: i64, cookie_at: i64 }

struct Inner {
    /// The store's generation this state was read at (`KV_GENERATION`); -1 for a state that could not be read.
    generation: i64,
    /// Why the state could not be read: then nobody has a session and `mode` is not trusted.
    broken: Option<String>,
    mode: PanelLogin,
    /// The counter of the mode (`KV_MODE_COUNTER`), and whether the mode was read from the store at all: the fallback of a
    /// state that cannot be read (`enforce`) refuses, but it is no change of the mode — it ends nothing and teaches the
    /// service nothing.
    mode_counter: i64,
    mode_read: bool,
    settings: Settings,
    user: [u8; 16],
    devices: HashMap<String, Device>,
    by_credential: HashMap<Vec<u8>, String>,
    sessions: HashMap<[u8; 32], Live>,
    code: Option<CodeRow>,
}

impl Inner {
    /// A state that cannot be read: no device, no session. `mode` is the stored mode when that much could be read (`off`
    /// written by `cloudd login off` opens the panel even so), `enforce` when not.
    fn broken(why: String, mode: Option<(PanelLogin, i64)>) -> Self {
        Inner { generation: -1, broken: Some(why), mode: mode.map_or(PanelLogin::Enforce, |m| m.0), mode_counter: mode.map_or(0, |m| m.1), mode_read: mode.is_some(), settings: Settings::default(), user: [0; 16], devices: HashMap::new(), by_credential: HashMap::new(), sessions: HashMap::new(), code: None }
    }
    fn owner_devices(&self) -> usize { self.devices.values().filter(|d| d.kind.owners()).count() }
    fn passkeys(&self) -> usize { self.devices.values().filter(|d| d.kind == DeviceKind::Passkey).count() }
    fn sessions_of(&self, device: &str) -> usize { self.sessions.values().filter(|s| s.row.device_id == device).count() }
}

/// Why a change was refused.
#[derive(Debug)]
pub enum LoginError {
    /// A pairing code did not do it — whatever the reason (none, wrong, expired, burned, used): the caller hears one word.
    Code,
    /// A login did not do it — the reason goes to the log only.
    Login(webauthn::Fail),
    /// Not now: the text says why (in the owner's language).
    Conflict(String),
    NotFound,
    Invalid(String),
    /// The store failed: nothing changed.
    Store(anyhow::Error),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoginError::Code => f.write_str(t!("the code was not accepted")),
            LoginError::Login(w) => write!(f, "{}", t!("the sign-in failed: {w}")),
            LoginError::Conflict(t) | LoginError::Invalid(t) => f.write_str(t),
            LoginError::NotFound => f.write_str(t!("device not found")),
            LoginError::Store(e) => write!(f, "{}", t!("the sign-in storage: {e:#}")),
        }
    }
}

type LResult<T> = Result<T, LoginError>;

/// Counts of what `report` (and `enforce`) found without a session, and the log lines about them. The totals count every
/// request the gate decided, the core's own and the ones the "Agents" service asked about (`Via::Agents`); the service's
/// share is counted apart as well (`agents_counts`).
#[derive(Default)]
pub struct Report {
    /// No cookie of ours at all.
    pub no_cookie: AtomicU64,
    /// A cookie of ours, but no live session behind it.
    pub invalid: AtomicU64,
    /// A cookie of ours on a request from another site that is not a top-level navigation: not honoured.
    pub cross_site: AtomicU64,
    /// The same three for the requests the "Agents" service asked about (part of the totals above).
    pub agents_no_cookie: AtomicU64,
    pub agents_invalid: AtomicU64,
    pub agents_cross_site: AtomicU64,
    warned: Mutex<HashMap<String, std::time::Instant>>,
}

/// Why a request had no session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why { NoCookie, Invalid, CrossSite }

impl Why {
    fn as_str(self) -> &'static str { match self { Why::NoCookie => "without a cookie", Why::Invalid => "with an invalid session", Why::CrossSite => "from another site" } }
    /// The word the internal gate route answers with.
    pub fn code(self) -> &'static str { match self { Why::NoCookie => "no_cookie", Why::Invalid => "invalid", Why::CrossSite => "cross_site" } }
}

/// Who asked the gate about a request: the core's own middleware, or the "Agents" service about a request it serves itself
/// (`POST /api/internal/auth/gate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via { Core, Agents }

impl Report {
    pub fn counts(&self) -> Value {
        json!({ "no_cookie": self.no_cookie.load(Ordering::Relaxed), "invalid": self.invalid.load(Ordering::Relaxed), "cross_site": self.cross_site.load(Ordering::Relaxed) })
    }
    /// The share of the "Agents" service in `counts`.
    pub fn agents_counts(&self) -> Value {
        json!({ "no_cookie": self.agents_no_cookie.load(Ordering::Relaxed), "invalid": self.agents_invalid.load(Ordering::Relaxed), "cross_site": self.agents_cross_site.load(Ordering::Relaxed) })
    }
    pub fn total(&self) -> u64 { self.no_cookie.load(Ordering::Relaxed) + self.invalid.load(Ordering::Relaxed) + self.cross_site.load(Ordering::Relaxed) }
    /// Count one request without a session; the line for the log when one is due — at most once a minute for each kind
    /// (who asked, the reason, the method and the first three path segments; never a query, a header or a cookie).
    pub fn note(&self, why: Why, via: Via, method: &str, path: &str, refused: bool, now: std::time::Instant) -> Option<String> {
        let counter = match why { Why::NoCookie => &self.no_cookie, Why::Invalid => &self.invalid, Why::CrossSite => &self.cross_site };
        let n = counter.fetch_add(1, Ordering::Relaxed) + 1;
        if via == Via::Agents { match why { Why::NoCookie => &self.agents_no_cookie, Why::Invalid => &self.agents_invalid, Why::CrossSite => &self.agents_cross_site }.fetch_add(1, Ordering::Relaxed); }
        let class: String = format!("/{}", path.split('/').filter(|s| !s.is_empty()).take(3).collect::<Vec<_>>().join("/")).chars().take(120).collect();
        let method = method_word(method);
        let by = if via == Via::Agents { " (the “Agents” service)" } else { "" };
        let kind = format!("{} {method} {class}{by}", why.as_str());
        {
            let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
            let recent = |t: &std::time::Instant| now.saturating_duration_since(*t) < std::time::Duration::from_secs(60);
            if warned.get(&kind).is_some_and(recent) { return None }
            if warned.len() >= REPORT_KINDS_MAX { warned.retain(|_, t| recent(t)); }
            if warned.len() >= REPORT_KINDS_MAX { return None }
            warned.insert(kind, now);
        }
        Some(if refused {
            format!("panel sign-in{by}: a request {} was refused: {method} {class:?} (such requests in all: {n})", why.as_str())
        } else {
            format!("panel sign-in{by} (report mode): a request {} was let through: {method} {class:?} (such requests in all: {n}); in the enforce mode it would be refused", why.as_str())
        })
    }
}

/// The panel login's state: one per core.
pub struct Login {
    store: Store,
    env: Option<PanelLogin>,
    rp: Option<Rp>,
    inner: Mutex<Inner>,
    /// One change at a time: a check and the change it allows happen under it, so no race gets between them.
    write: Mutex<()>,
    /// The key of the challenges and tickets this process issues (made at start: a restart ends the ceremonies in flight —
    /// they are started again; nothing is kept for an issued challenge, so a stranger who asks for any number of them pushes
    /// out nobody's).
    mac: ring::hmac::Key,
    /// The challenges that completed a ceremony successfully, until their end (the tag → the end): a replay of a finished
    /// ceremony is refused. Only a successful ceremony puts one here — nothing a stranger can make.
    spent: Mutex<HashMap<[u8; 32], i64>>,
    /// When the state was last compared with the store's generation: milliseconds of the monotonic clock (`mono_ms`) — a wall
    /// clock that steps back must not stop the comparisons.
    checked: AtomicU64,
    /// The start of this `Login`'s monotonic clock.
    born: Instant,
    pub report: Report,
    /// The log lines a stranger can make the core repeat at will — a failed ceremony (`login_api`), an error of a route with
    /// its own secret (`api::ApiError::respond`): once a minute for each kind.
    pub failures: Quiet,
    /// How long a failed ceremony waits before it answers.
    pub pacer: Pacer,
    /// Moves after every change of the state (`write`'s guard, `resolve`'s end of a session, a reload): what waits on a
    /// session (`Tie::ended`) looks again at once.
    changed: tokio::sync::watch::Sender<u64>,
    /// How many connections have been tied to their session (`Tie::ended`): the tests see that none is with the login off.
    pub watchers: AtomicU64,
    /// Moves each time the mode in force becomes `enforce`: a connection let in without a session — the login off or in
    /// `report` — ends then (`Tie::Untied`).
    enforced: tokio::sync::watch::Sender<u64>,
    /// The mode in force when the last change was let go (`WriteGuard`): a change into `enforce` moves `enforced`.
    last_mode: Mutex<PanelLogin>,
    /// Connections let in without a session that are open now, and whether the one task that compares the generation for them
    /// runs (`watch_generation`).
    untied: AtomicUsize,
    generation_watch: AtomicBool,
    /// What a failed code guess changed in memory and the store has not got yet (memory decides, the store is written
    /// after the answer, `flush`) — written ahead of the next login write when the flush failed. Each with its number
    /// (`pending_seq`): a write that carried them takes off what it carried, nothing that came since. Until then a reload
    /// sees them (`with_pending`) — a flush in flight included.
    pending: Mutex<Vec<(u64, LoginOp)>>,
    pending_seq: AtomicU64,
    pending_events: Mutex<Vec<String>>,
    /// One flush at a time — not under `write`: a guess does not wait for the store's answer to the one before.
    flush_lock: Mutex<()>,
    /// Tests move the clocks: the wall clock (`skew`, seconds, either way) and the monotonic one (`mono_skew`, ms, forward).
    skew: AtomicI64,
    mono_skew: AtomicU64,
}

/// The lock of one change (`Login::write`): when it is let go, the state has changed — whatever waits on a session looks
/// again, and a change into `enforce` ends the connections let in without a session.
struct WriteGuard<'a> {
    _g: MutexGuard<'a, ()>,
    login: &'a Login,
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        self.login.changed();
        self.login.note_mode();
    }
}

pub fn now_secs() -> i64 { time::OffsetDateTime::now_utc().unix_timestamp() }

fn random<const N: usize>() -> [u8; N] {
    use ring::rand::SecureRandom;
    let mut b = [0u8; N];
    // the system's generator does not fail on Linux; if it ever did, the zeros would make every token the same — so no
    // token at all is better: panic
    ring::rand::SystemRandom::new().fill(&mut b).expect("the system's random number generator is not available");
    b
}

fn uuid() -> String { uuid::Uuid::new_v4().to_string() }

/// A name the owner gave (or the default): no control characters, no invisible format or direction characters
/// (`\u{202e}potpaL\u{200b}` was listed as "Laptop"), at most 64 characters — counted after they are gone.
pub(crate) fn clean_name(name: &str, default: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control() && !invisible(*c)).collect::<String>().trim().chars().take(NAME_MAX).collect();
    if n.is_empty() { default.to_string() } else { n }
}

/// Unicode's format characters (general category Cf, Unicode 16) and the line and paragraph separators: they draw nothing
/// themselves and change how the text around them reads — the direction overrides and isolates, the zero-width characters,
/// the tags.
fn invisible(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E | 0x200B..=0x200F | 0x2028..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

pub fn clean_agent(ua: &str) -> String { ua.chars().filter(|c| !c.is_control()).take(AGENT_MAX).collect() }

pub fn clean_host(host: &str) -> String { host.chars().filter(|c| c.is_ascii_graphic()).take(HOST_MAX).collect() }

/// A guessed code as typed: spaces and dashes are ignored; eight digits or nothing.
fn code_digits(guess: &str) -> Option<String> {
    if guess.len() > 32 { return None }
    let d: String = guess.chars().filter(|c| !matches!(c, ' ' | '-' | '\u{a0}')).collect();
    (d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).then_some(d)
}

fn code_hash(salt: &[u8; 16], digits: &str) -> [u8; 32] {
    let mut b = Vec::with_capacity(16 + digits.len());
    b.extend_from_slice(salt);
    b.extend_from_slice(digits.as_bytes());
    webauthn::sha256(&b)
}

/// Eight uniform digits.
fn new_code() -> String {
    loop {
        let r = u32::from_be_bytes(random::<4>());
        // 4_200_000_000 is the largest multiple of 10^8 below 2^32: no digit is likelier than another
        if r < 4_200_000_000 { return format!("{:08}", r % 100_000_000) }
    }
}

/// The host name of a `Host` header, without the port.
pub fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') { return rest.split(']').next().unwrap_or("") }
    match host.rsplit_once(':') { Some((n, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => n, _ => host }
}

impl Login {
    /// The login of a core: the relying party of its host name (none for an IP address).
    pub fn for_config(store: Store, cfg: &crate::config::Config) -> Self {
        Self::load(store, cfg.panel_login, Rp::for_host(&cfg.edge_host, cfg.agents_port))
    }

    /// The login over `store`. A failed ceremony waits `FAILURE_FLOOR` before it answers — on the real clock in the core, on
    /// a clock that only writes the waits down in the tests (none of them sleeps; `load_paced` gives the real one).
    pub fn load(store: Store, env: Option<PanelLogin>, rp: Option<Rp>) -> Self {
        let pacer = if cfg!(test) { Pacer::fake(FAILURE_FLOOR) } else { Pacer::real(FAILURE_FLOOR) };
        Self::load_paced(store, env, rp, pacer)
    }

    pub fn load_paced(store: Store, env: Option<PanelLogin>, rp: Option<Rp>, pacer: Pacer) -> Self {
        let inner = read_or_broken(&store, now_secs());
        let mac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &random::<32>());
        let mode = env.unwrap_or(inner.mode);
        Login { store, env, rp, inner: Mutex::new(inner), write: Mutex::new(()), mac, spent: Mutex::new(HashMap::new()), checked: AtomicU64::new(0), born: Instant::now(), report: Report::default(), failures: Quiet::default(), pacer, changed: tokio::sync::watch::channel(0).0, watchers: AtomicU64::new(0),
            enforced: tokio::sync::watch::channel(0).0, last_mode: Mutex::new(mode), untied: AtomicUsize::new(0), generation_watch: AtomicBool::new(false), pending: Mutex::new(Vec::new()), pending_seq: AtomicU64::new(0), pending_events: Mutex::new(Vec::new()), flush_lock: Mutex::new(()), skew: AtomicI64::new(0), mono_skew: AtomicU64::new(0) }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    fn write(&self) -> WriteGuard<'_> { WriteGuard { _g: self.write.lock().unwrap_or_else(|e| e.into_inner()), login: self } }
    fn changed(&self) { self.changed.send_modify(|v| *v = v.wrapping_add(1)); }
    /// The mode in force after a change: into `enforce` — the connections let in without a session end (`enforced`). Only a
    /// mode read from the store or set by a change counts: the fallback of a state that cannot be read ends nothing — and
    /// what counts next is compared with the last mode that did.
    fn note_mode(&self) {
        let (now, counter) = self.mode_state();
        if counter.is_none() { return }
        let was = std::mem::replace(&mut *self.last_mode.lock().unwrap_or_else(|e| e.into_inner()), now);
        if now == PanelLogin::Enforce && was != PanelLogin::Enforce { self.enforced.send_modify(|v| *v = v.wrapping_add(1)); }
    }

    pub fn now(&self) -> i64 { now_secs() + self.skew.load(Ordering::Relaxed) }
    /// Milliseconds of this `Login`'s monotonic clock.
    fn mono_ms(&self) -> u64 { self.born.elapsed().as_millis() as u64 + self.mono_skew.load(Ordering::Relaxed) }
    /// Tests move the clocks (the wall one either way, the monotonic one forward only) — and whatever waits on a session
    /// looks at it again (a session's end may have come).
    #[cfg(test)]
    pub fn advance(&self, secs: i64) { self.skew.fetch_add(secs, Ordering::Relaxed); if secs > 0 { self.mono_skew.fetch_add(secs as u64 * 1000, Ordering::Relaxed); } self.changed(); }

    // ---- the store is the source of truth: follow its generation ----

    /// Compare with the store's generation when the last comparison is `GENERATION_EVERY` seconds old — on the monotonic clock.
    pub fn refresh_if_due(&self) {
        if self.mono_ms().saturating_sub(self.checked.load(Ordering::Relaxed)) >= GENERATION_EVERY as u64 * 1000 { self.refresh(); }
    }

    /// Compare with the store's generation now, and read the state again when it moved (another process — `cloudd login …`
    /// — wrote). True when the state was read again. A generation that cannot be read is read as moved: reading the state
    /// then fails too, and a state that cannot be read refuses (fail closed).
    pub fn refresh(&self) -> bool {
        self.checked.store(self.mono_ms(), Ordering::Relaxed);
        let stored = self.store.login_generation();
        if stored.as_ref().is_ok_and(|g| *g == self.inner().generation) { return false }
        let _w = self.write();
        let was_broken = self.inner().broken.is_some();
        let fresh = read_or_broken_told(&self.store, self.now(), !was_broken);
        let mut i = self.inner();
        if fresh.generation == i.generation && fresh.broken.is_none() && i.broken.is_none() { return false }
        let fresh = self.with_pending(carry_over(&i, fresh));
        *i = fresh;
        true
    }

    /// A write of this process moved the generation to `g`: when nobody else wrote in between (`g` is the next one), the state
    /// in memory is that generation; otherwise the next comparison reads the state again.
    fn wrote(&self, g: i64) {
        let mut i = self.inner();
        if i.generation >= 0 && g == i.generation + 1 { i.generation = g; }
    }

    /// One change in the store (its generation moves with it) — with what a failed code guess left for the store before it
    /// (`pending`), in the same transaction: a flush that failed is retried with the next login write.
    /// The mode's new counter when the ops set the mode.
    fn store_apply(&self, ops: &[LoginOp]) -> anyhow::Result<Option<i64>> {
        let (carried, upto) = self.pending_now();
        let mut all = carried;
        all.extend(ops.iter().cloned());
        let (g, counter) = self.store.login_apply(&all)?;
        // what was pending and is written now: taken off (what failed stays pending, for the next write)
        self.written(upto);
        self.wrote(g);
        Ok(counter)
    }

    /// What is pending now, and the number of the last of it.
    fn pending_now(&self) -> (Vec<LoginOp>, u64) {
        let p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        (p.iter().map(|(_, op)| op.clone()).collect(), p.last().map_or(0, |(n, _)| *n))
    }
    /// The pending ops up to the number `upto` reached the store.
    fn written(&self, upto: u64) { self.pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|(n, _)| *n > upto); }

    /// What a failed code guess changed in memory goes to the store — after the answer, off its path: called by the API once
    /// the answer is ready. Not under the lock of changes (`write`): the next guess does not wait for the store to take this
    /// one — counts only grow in the store (`attempts = MAX(…)`), and what is pending stays visible to a reload until it is
    /// written. A write that fails leaves it pending for the next login write. Over the store's second connection: while it
    /// waits for a busy database it holds neither the lock of changes nor the connection every other read of the core goes
    /// through. The events about the guesses go after what they tell of.
    pub fn flush(&self) {
        let _one = self.flush_lock.lock().unwrap_or_else(|e| e.into_inner());
        // the events first: what they tell of was made pending before them — it is in `ops`, or a write carried it already
        let events = std::mem::take(&mut *self.pending_events.lock().unwrap_or_else(|e| e.into_inner()));
        let (ops, upto) = self.pending_now();
        if !ops.is_empty() {
            match self.store.login_apply_aside(&ops) {
                Ok((g, _)) => { self.written(upto); self.wrote(g); }
                Err(e) => {
                    tracing::warn!("panel sign-in: an attempt at the code was not recorded, it will be recorded with the next change: {e:#}");
                    let mut p = self.pending_events.lock().unwrap_or_else(|e| e.into_inner());
                    let later = std::mem::take(&mut *p);
                    *p = events.into_iter().chain(later).collect();
                    return;
                }
            }
        }
        for msg in events { self.event(&msg); }
    }

    /// Pending code changes applied to a state read from the store (a reload must not give a code back the guesses memory
    /// counted, nor bring back a code memory burned).
    fn with_pending(&self, mut fresh: Inner) -> Inner {
        for (_, op) in self.pending.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            match op {
                LoginOp::CodeAttempts { id, attempts } => { if let Some(c) = fresh.code.as_mut().filter(|c| &c.id == id) { c.attempts = c.attempts.max(*attempts); } }
                LoginOp::EndCode { id, .. } => { if fresh.code.as_ref().is_some_and(|c| &c.id == id) { fresh.code = None; } }
                _ => {}
            }
        }
        fresh
    }

    /// The mode in force: the env file's override, else the stored one (with a state that cannot be read: the stored mode
    /// if that much could be read, `enforce` if not — and nobody has a session).
    pub fn mode(&self) -> PanelLogin {
        if let Some(m) = self.env { return m }
        self.inner().mode
    }
    /// The mode in force and its counter, read together; no counter — the mode is the fallback of a state that cannot be
    /// read, not one read from the store. The env file's override counts as read.
    pub fn mode_state(&self) -> (PanelLogin, Option<i64>) {
        let i = self.inner();
        match self.env {
            Some(m) => (m, Some(i.mode_counter)),
            None => (i.mode, i.mode_read.then_some(i.mode_counter)),
        }
    }
    /// The stored mode; None when the state cannot be read.
    pub fn stored_mode(&self) -> Option<PanelLogin> { let i = self.inner(); i.broken.is_none().then_some(i.mode) }
    pub fn set_by(&self) -> &'static str { if self.env.is_some() { "CLOUDD_PANEL_LOGIN" } else { "store" } }
    pub fn broken(&self) -> Option<String> { self.inner().broken.clone() }
    pub fn rp(&self) -> Option<&Rp> { self.rp.as_ref() }
    pub fn user_id(&self) -> [u8; 16] { self.inner().user }
    /// (devices, sessions) — for the perimeter view; no names.
    pub fn counts(&self) -> (usize, usize) { let i = self.inner(); (i.devices.len(), i.sessions.len()) }

    /// Whether passkeys can be used for a request that names `host`: only on the primary host name (the RP id), never on an
    /// alternative address. A caller with the install key (the "Agents" service, part B) is not asked for the host: the
    /// origin in `clientDataJSON` is checked all the same.
    pub fn passkeys_for(&self, host: Option<&str>, internal: bool) -> Result<&Rp, &'static str> {
        let Some(rp) = &self.rp else { return Err("ip_host") };
        if internal || host.is_some_and(|h| host_name(h).trim_end_matches('.').eq_ignore_ascii_case(&rp.id)) { Ok(rp) } else { Err("other_host") }
    }

    /// The enable action is open: the login is off — both the mode in force and the stored one — and the state is read.
    pub fn can_enable(&self) -> bool {
        let i = self.inner();
        i.broken.is_none() && i.mode == PanelLogin::Off && self.env.is_none_or(|m| m == PanelLogin::Off)
    }

    // ---- the gate's side: sessions from cookies ----

    /// The session behind any of the cookie values (several may come: a page on another port of the host can set one).
    /// Updates `last_seen_at` (written at most once a minute) and says when the cookie should be set again — the token to
    /// set it with is the one that came; it counts as set only once whoever answers says so (`reissued`). An expired or idle
    /// session is ended here.
    pub fn resolve(&self, values: &[&str], now: i64) -> Option<(SessionInfo, Option<Token>)> {
        let shaped: Vec<&str> = values.iter().take(COOKIE_VALUES_MAX).copied().filter(|v| token_shaped(v)).collect();
        let hashes: Vec<[u8; 32]> = shaped.iter().map(|v| token_hash(v)).collect();
        self.resolve_hashes(&hashes, now).map(|(s, i)| (s, i.map(|i| Token(shaped[i].to_string()))))
    }

    /// `resolve` over the hashes of cookie values (what the "Agents" service sends, `/api/internal/auth/gate`): the session,
    /// and — when its cookie is due to be set again — which of `hashes` it was (the core holds no value to set it with).
    pub fn resolve_hashes(&self, hashes: &[[u8; 32]], now: i64) -> Option<(SessionInfo, Option<usize>)> {
        let mut found = None;
        let mut ops: Vec<LoginOp> = Vec::new();
        let mut ended = false;
        {
            let mut guard = self.inner();
            let Inner { broken, settings, devices, sessions, .. } = &mut *guard;
            if broken.is_some() { return None }
            let idle = settings.remember_days as i64 * 86_400;
            let mut dead: Vec<[u8; 32]> = Vec::new();
            for (i, h) in hashes.iter().take(COOKIE_VALUES_MAX).enumerate() {
                let Some(live) = sessions.get_mut(h) else { continue };
                let Some(device) = devices.get(&live.row.device_id) else { dead.push(*h); continue };
                let gone = match live.row.expires_at { Some(end) => now >= end, None => idle > 0 && now - live.row.last_seen_at > idle };
                if gone { dead.push(*h); continue }
                live.row.last_seen_at = live.row.last_seen_at.max(now);
                if now - live.written >= SEEN_WRITE_EVERY {
                    live.written = now;
                    ops.push(LoginOp::SessionSeen { id: live.row.id.clone(), at: now });
                    ops.push(LoginOp::DeviceUsed { id: live.row.device_id.clone(), at: now, sign_count: None });
                }
                let reissue = (device.kind != DeviceKind::Automation && now - live.cookie_at >= REISSUE_EVERY).then_some(i);
                found = Some((SessionInfo { session_id: live.row.id.clone(), device_id: live.row.device_id.clone(), kind: device.kind }, reissue));
                break;
            }
            // a session found over (idle, past its end, its device gone) ends here, in memory and in the store
            for h in dead { if let Some(l) = sessions.remove(&h) { ops.push(LoginOp::DeleteSession { id: l.row.id }); ended = true; } }
            if let Some((info, _)) = &found { if let Some(d) = devices.get_mut(&info.device_id) { if ops.iter().any(|o| matches!(o, LoginOp::DeviceUsed { .. })) { d.last_used_at = Some(now); } } }
        }
        if ended { self.changed(); }
        // the writes happen outside the memory lock; a failed one changes nothing the gate decides on
        if !ops.is_empty() { if let Err(e) = self.store_apply(&ops) { tracing::warn!("panel sign-in: the time of the last sign-in was not recorded: {e:#}"); } }
        found
    }

    /// How long the session `id` has left, as memory has it now: None — it is over (gone, past its end, idle, its device
    /// gone, the state unreadable); Some(None) — no end in sight; Some(Some(seconds)) — this long until its end.
    fn session_left(&self, id: &str) -> Option<Option<i64>> {
        let now = self.now();
        let i = self.inner();
        if i.broken.is_some() { return None }
        let live = i.sessions.values().find(|l| l.row.id == id)?;
        i.devices.get(&live.row.device_id)?;
        let idle = i.settings.remember_days as i64 * 86_400;
        // as `resolve_hashes` judges it: past `expires_at`, or unseen for more than `idle`
        let ends = [live.row.expires_at, (idle > 0).then(|| live.row.last_seen_at + idle + 1)].into_iter().flatten().min();
        match ends { Some(end) if now >= end => None, Some(end) => Some(Some(end - now)), None => Some(None) }
    }

    /// The cookie of `session_id` was set again (the answer carried the re-issue `resolve` asked for).
    pub fn reissued(&self, session_id: &str) {
        let now = self.now();
        if let Some(l) = self.inner().sessions.values_mut().find(|l| l.row.id == session_id) { l.cookie_at = now; }
    }

    /// The session of a token a service of this host shows (`/api/internal/auth/verify`); a token not known here is looked
    /// for again after the state is compared with the store (`cloudd login session` may have just made it).
    pub fn verify_token(&self, token: &str) -> Option<SessionInfo> {
        self.refresh_if_due();
        match self.resolve(&[token], self.now()) {
            Some((s, _)) => Some(s),
            None if self.refresh() => self.resolve(&[token], self.now()).map(|(s, _)| s),
            None => None,
        }
    }

    // ---- challenges and tickets: made with this process's key, kept nowhere ----

    fn tag(&self, domain: &[u8], parts: &[&[u8]]) -> ring::hmac::Tag {
        let mut ctx = ring::hmac::Context::with_key(&self.mac);
        ctx.update(domain);
        for p in parts { ctx.update(&(p.len() as u64).to_be_bytes()); ctx.update(p); }
        ctx.sign()
    }
    fn tag_ok(&self, domain: &[u8], parts: &[&[u8]], tag: &[u8]) -> bool {
        let mut msg = domain.to_vec();
        for p in parts { msg.extend_from_slice(&(p.len() as u64).to_be_bytes()); msg.extend_from_slice(p); }
        ring::hmac::verify(&self.mac, &msg, tag).is_ok()
    }

    /// A fresh challenge for `purpose`: random bytes, the purpose, the end of its life and a tag over them (and the code of a
    /// pairing). Nothing is kept: `challenge_ok` checks it by its tag.
    pub fn challenge(&self, purpose: &Purpose) -> Vec<u8> {
        let mut out = random::<16>().to_vec();
        out.push(purpose.byte());
        out.extend_from_slice(&(self.now() + CHALLENGE_TTL).to_be_bytes());
        let tag = self.tag(b"cloudd panel login challenge v1", &[&out, purpose.bound()]);
        out.extend_from_slice(tag.as_ref());
        out
    }
    /// Whether `bytes` is a challenge this process issued for `purpose`, alive and not spent by a finished ceremony.
    pub fn challenge_ok(&self, bytes: &[u8], purpose: &Purpose) -> bool {
        if bytes.len() != CHALLENGE_LEN || bytes[16] != purpose.byte() { return false }
        let (body, tag) = bytes.split_at(CHALLENGE_LEN - 32);
        if !self.tag_ok(b"cloudd panel login challenge v1", &[body, purpose.bound()], tag) { return false }
        let end = i64::from_be_bytes(body[17..25].try_into().unwrap_or_default());
        self.now() < end && !self.spent.lock().unwrap_or_else(|e| e.into_inner()).contains_key(tag)
    }
    /// A ceremony finished with `challenge`: it is spent until its end. False when it was spent already (a replay racing the
    /// first use) — the caller holds `write`, so of two finishes with one challenge one wins.
    fn spend(&self, challenge: &[u8]) -> bool {
        if challenge.len() != CHALLENGE_LEN { return false }
        let now = self.now();
        let end = i64::from_be_bytes(challenge[17..25].try_into().unwrap_or_default());
        let tag: [u8; 32] = challenge[CHALLENGE_LEN - 32..].try_into().unwrap_or([0; 32]);
        let mut spent = self.spent.lock().unwrap_or_else(|e| e.into_inner());
        spent.retain(|_, e| now < *e);
        spent.insert(tag, end).is_none()
    }
    #[cfg(test)]
    pub fn spent_kept(&self) -> usize { self.spent.lock().unwrap().len() }

    /// A pairing's ticket: the code its `pair/begin` was right for, until the end of the ceremony's time — a tag over them.
    pub fn ticket(&self, code_id: &str) -> Vec<u8> {
        let mut out = random::<16>().to_vec();
        out.extend_from_slice(&(self.now() + CHALLENGE_TTL).to_be_bytes());
        out.extend_from_slice(code_id.as_bytes());
        let tag = self.tag(b"cloudd panel login ticket v1", &[&out]);
        out.extend_from_slice(tag.as_ref());
        out
    }
    /// The code id of a live ticket this process issued.
    pub fn ticket_code(&self, ticket: &[u8]) -> Option<String> {
        if ticket.len() != TICKET_LEN { return None }
        let (body, tag) = ticket.split_at(TICKET_LEN - 32);
        if !self.tag_ok(b"cloudd panel login ticket v1", &[body], tag) { return None }
        let end = i64::from_be_bytes(body[16..24].try_into().ok()?);
        if self.now() >= end { return None }
        String::from_utf8(body[24..].to_vec()).ok()
    }

    pub fn credential_ids(&self) -> Vec<Vec<u8>> { self.inner().by_credential.keys().cloned().collect() }
    pub fn registered(&self, credential_id: &[u8]) -> bool { self.inner().by_credential.contains_key(credential_id) }
    /// The enabled passkey device of a credential.
    pub fn device_by_credential(&self, credential_id: &[u8]) -> Option<Device> {
        let i = self.inner();
        let id = i.by_credential.get(credential_id)?;
        i.devices.get(id).filter(|d| d.kind == DeviceKind::Passkey && d.public_key.is_some()).cloned()
    }
    pub fn device(&self, id: &str) -> Option<Device> { self.inner().devices.get(id).cloned() }
    /// Whether an enabled passkey device exists (then a code device may not manage the login, `login_api::manager`).
    pub fn has_passkeys(&self) -> bool { self.inner().passkeys() > 0 }

    // ---- changes: each under `write`, one transaction, memory after ----

    /// The mode's new counter when the ops set the mode.
    fn apply(&self, ops: &[LoginOp]) -> LResult<Option<i64>> { self.store_apply(ops).map_err(LoginError::Store) }

    fn event(&self, msg: &str) { let _ = self.store.event("login", "panel", msg); }

    fn new_session(&self, device_id: &str, host: &str, expires_at: Option<i64>, now: i64) -> (Token, SessionRow) {
        let token = Token::new();
        let row = SessionRow { id: uuid(), token_hash: token_hash(&token.0), device_id: device_id.to_string(), created_at: now, last_seen_at: now, expires_at, host: clean_host(host) };
        (token, row)
    }

    fn add_live(i: &mut Inner, row: SessionRow, now: i64) -> SessionInfo {
        let kind = i.devices.get(&row.device_id).map(|d| d.kind).unwrap_or(DeviceKind::Passkey);
        let info = SessionInfo { session_id: row.id.clone(), device_id: row.device_id.clone(), kind };
        i.sessions.insert(row.token_hash, Live { written: now, cookie_at: now, row });
        info
    }

    fn add_device(i: &mut Inner, d: Device) {
        if let Some(c) = &d.credential_id { i.by_credential.insert(c.clone(), d.id.clone()); }
        i.devices.insert(d.id.clone(), d);
    }

    fn ready(&self) -> LResult<()> {
        match self.inner().broken.clone() { Some(why) => Err(LoginError::Store(anyhow::anyhow!(said!("the sign-in state was not read: {why}")))), None => Ok(()) }
    }

    fn passkey_device(cred: &NewCredential, name: &str, agent: &str, transports: &[String], via: String, now: i64) -> Device {
        Device {
            id: uuid(), name: clean_name(name, t!("Device")), kind: DeviceKind::Passkey, created_at: now, created_via: via,
            credential_id: Some(cred.id.clone()), public_key: Some(cred.public_key.clone()), algorithm: Some(cred.alg), sign_count: cred.sign_count,
            backup_eligible: cred.backup_eligible, backup_state: cred.backup_state, transports: webauthn::transports(transports), last_used_at: Some(now), user_agent: clean_agent(agent),
        }
    }

    /// A passkey login (the assertion is verified): the sign counter rule, the challenge spent (a replay of a finished
    /// login is refused whatever the counter says), then a session.
    pub fn login(&self, device_id: &str, sign_count: u32, host: &str, challenge: &[u8]) -> LResult<(Token, SessionInfo, Device)> {
        let _w = self.write();
        self.ready()?;
        let now = self.now();
        let dev = self.inner().devices.get(device_id).cloned().ok_or(LoginError::Login(webauthn::Fail::UnknownCredential))?;
        if !webauthn::counter_ok(dev.sign_count, sign_count) {
            self.event(&t!("the sign-in of device “{}” was refused: the signature counter of its passkey did not grow (was {}, now {}) — the passkey may have been copied; if this was not you, disconnect the device", dev.name, dev.sign_count, sign_count));
            return Err(LoginError::Login(webauthn::Fail::Counter));
        }
        if !self.spend(challenge) { return Err(LoginError::Login(webauthn::Fail::Challenge)) }
        let count = dev.sign_count.max(sign_count);
        let (token, row) = self.new_session(device_id, host, None, now);
        self.apply(&[LoginOp::DeviceUsed { id: device_id.to_string(), at: now, sign_count: Some(count) }, LoginOp::PutSession(row.clone())])?;
        let mut i = self.inner();
        let dev = match i.devices.get_mut(device_id) { Some(d) => { d.sign_count = count; d.last_used_at = Some(now); d.clone() } None => dev };
        let info = Self::add_live(&mut i, row, now);
        Ok((token, info, dev))
    }

    /// The enable action: only while the login is off. In one transaction every earlier device, session and code goes,
    /// the new passkey device and its session come, and the stored mode becomes `enforce`.
    pub fn enable(&self, cred: &NewCredential, name: &str, agent: &str, transports: &[String], host: &str, challenge: &[u8]) -> LResult<(Token, SessionInfo, Device)> {
        let _w = self.write();
        self.ready()?;
        if !self.can_enable() { return Err(LoginError::Conflict(said!("the sign-in is already on: it cannot be turned on anew with this button").into())) }
        if !self.spend(challenge) { return Err(LoginError::Login(webauthn::Fail::Challenge)) }
        let now = self.now();
        let dev = Self::passkey_device(cred, name, agent, transports, "enable".into(), now);
        let (token, row) = self.new_session(&dev.id, host, None, now);
        let before = self.inner().devices.len();
        let counter = self.apply(&[LoginOp::WipeAll, LoginOp::PutDevice(dev.clone()), LoginOp::PutSession(row.clone()), LoginOp::Kv { key: KV_MODE.into(), value: json!("enforce") }])?;
        let info = {
            let mut i = self.inner();
            i.devices.clear();
            i.by_credential.clear();
            i.sessions.clear();
            i.code = None;
            i.mode = PanelLogin::Enforce;
            if let Some(c) = counter { i.mode_counter = c; i.mode_read = true; }
            Self::add_device(&mut i, dev.clone());
            Self::add_live(&mut i, row, now)
        };
        self.event(&t!("the panel sign-in was turned on with the passkey of device “{}”{}; sign-in mode: enforce (was off)", dev.name, if before > 0 { t!(", former devices deleted ({before})") } else { String::new() }));
        if let Some(m) = self.env.filter(|m| *m != PanelLogin::Enforce) { self.event(&t!("the sign-in mode in the storage is enforce, but CLOUDD_PANEL_LOGIN={} is in force", m.as_str())); }
        Ok((token, info, dev))
    }

    /// A guess at the active pairing code (the caller holds `write`): its id when right. A wrong guess counts against the
    /// code, the fifth burns it. No code, an expired one, a wrong one — the same answer. Memory decides and is changed here,
    /// under the lock; the store gets it after the answer (`flush`) — no guess waits for the store. `without_key`: the guess
    /// would make a device without a passkey (`pair/plain`) — a code that may not (`CodeRow:: without_key`) is then a wrong
    /// guess like any other: the same answer, and it counts.
    fn check_code(&self, guess: &str, now: i64, without_key: bool) -> LResult<String> {
        let mut i = self.inner();
        let Some(code) = i.code.clone() else {
            // the same work as with a code: the answer takes no less time when there is none
            let _ = code_hash(&[0; 16], guess);
            return Err(LoginError::Code);
        };
        if now >= code.expires_at {
            i.code = None;
            drop(i);
            self.pend(LoginOp::EndCode { id: code.id, at: now });
            return Err(LoginError::Code);
        }
        let digits = code_digits(guess).unwrap_or_default();
        let right = webauthn::same_bytes(&code_hash(&code.salt, &digits), &code.hash) && !digits.is_empty();
        if right && (code.without_key || !without_key) { return Ok(code.id) }
        let attempts = code.attempts + 1;
        if attempts >= CODE_TRIES {
            i.code = None;
            drop(i);
            self.pend(LoginOp::EndCode { id: code.id, at: now });
            self.pend_event(t!("the code for a new device is void after too many wrong attempts ({CODE_TRIES})"));
        } else {
            if let Some(c) = i.code.as_mut() { c.attempts = attempts; }
            drop(i);
            self.pend(LoginOp::CodeAttempts { id: code.id, attempts });
        }
        Err(LoginError::Code)
    }

    fn pend(&self, op: LoginOp) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.pending_seq.fetch_add(1, Ordering::Relaxed) + 1;
        p.push((n, op));
    }
    /// An event about a code, written with the flush (it is a store write too).
    fn pend_event(&self, msg: String) { self.pending_events.lock().unwrap_or_else(|e| e.into_inner()).push(msg); }

    /// `pair/begin`: the code is right — its id (the ticket is bound to it); the code is not spent yet. A code not known here
    /// may be one `cloudd login add-device` has just written: the generation is compared before it is refused.
    pub fn code_for_pairing(&self, guess: &str) -> LResult<String> {
        let first = { let _w = self.write(); self.ready()?; self.check_code(guess, self.now(), false) };
        match first {
            Err(LoginError::Code) if self.refresh() => { let _w = self.write(); self.ready()?; self.check_code(guess, self.now(), false) }
            r => r,
        }
    }

    /// The code `code_id` makes the device `dev` and its session: the code must still be the active one; it is spent in the
    /// same transaction, exactly once (and the ceremony's `challenge`, for a passkey, with it).
    fn pair_locked(&self, code_id: &str, dev: Device, host: &str, now: i64, challenge: Option<&[u8]>) -> LResult<(Token, SessionInfo, Device)> {
        let issued_by = {
            let i = self.inner();
            match &i.code { Some(c) if c.id == code_id && now < c.expires_at => c.issued_by.clone(), _ => return Err(LoginError::Code) }
        };
        if challenge.is_some_and(|c| !self.spend(c)) { return Err(LoginError::Login(webauthn::Fail::Challenge)) }
        let mut dev = dev;
        dev.created_via = format!("code:{issued_by}");
        let (token, row) = self.new_session(&dev.id, host, None, now);
        self.apply(&[LoginOp::CodeUsed { id: code_id.to_string(), at: now, device: Some(dev.id.clone()) }, LoginOp::EndCodes { at: now }, LoginOp::PutDevice(dev.clone()), LoginOp::PutSession(row.clone())]).map_err(|e| { tracing::warn!("panel sign-in: the device was not added by the code: {e}"); LoginError::Code })?;
        let info = {
            let mut i = self.inner();
            i.code = None;
            Self::add_device(&mut i, dev.clone());
            Self::add_live(&mut i, row, now)
        };
        let how = if dev.kind == DeviceKind::Passkey { t!("passkey") } else { t!("by code only, without a passkey") };
        let by = if issued_by == "server" { t!("a command on the server").to_string() } else { t!("device “{}”", self.device(&issued_by).map(|d| d.name).unwrap_or_else(|| "?".into())) };
        self.event(&t!("device “{}” was added ({how}); the code was given by {by}", dev.name));
        Ok((token, info, dev))
    }

    /// `pair/finish`: a passkey device by the code its ticket was bound to.
    pub fn pair(&self, code_id: &str, cred: &NewCredential, name: &str, agent: &str, transports: &[String], host: &str, challenge: &[u8]) -> LResult<(Token, SessionInfo, Device)> {
        let _w = self.write();
        self.ready()?;
        if self.registered(&cred.id) { return Err(LoginError::Login(webauthn::Fail::Registered)) }
        let now = self.now();
        let dev = Self::passkey_device(cred, name, agent, transports, String::new(), now);
        self.pair_locked(code_id, dev, host, now, Some(challenge))
    }

    /// `pair/plain`: a device without a passkey by the code alone — the guess and the device under one lock. A code not known
    /// here may be one `cloudd login add-device` has just written: the generation is compared before it is refused.
    pub fn pair_plain(&self, guess: &str, name: &str, agent: &str, host: &str) -> LResult<(Token, SessionInfo, Device)> {
        match self.pair_plain_once(guess, name, agent, host) {
            Err(LoginError::Code) if self.refresh() => self.pair_plain_once(guess, name, agent, host),
            r => r,
        }
    }

    fn pair_plain_once(&self, guess: &str, name: &str, agent: &str, host: &str) -> LResult<(Token, SessionInfo, Device)> {
        let _w = self.write();
        self.ready()?;
        let now = self.now();
        let code_id = self.check_code(guess, now, true)?;
        let dev = Device { id: uuid(), name: clean_name(name, t!("Device without a passkey")), kind: DeviceKind::Code, created_at: now, created_via: String::new(), credential_id: None, public_key: None, algorithm: None, sign_count: 0, backup_eligible: false, backup_state: false, transports: vec![], last_used_at: Some(now), user_agent: clean_agent(agent) };
        self.pair_locked(&code_id, dev, host, now, None)
    }

    /// Whether this installation can do passkeys at all: its primary host is a name, not an address.
    pub fn passkeys_possible(&self) -> bool { self.rp.is_some() }

    /// A new pairing code (the old one ends): the code in clear — shown once — and when it expires. `without_key`: the code
    /// may make a device without a passkey too (`CodeRow::without_key`).
    pub fn issue_code(&self, issued_by: &str, without_key: bool) -> LResult<(String, i64)> {
        let _w = self.write();
        self.ready()?;
        let now = self.now();
        let code = new_code();
        let salt = random::<16>();
        let row = CodeRow { id: uuid(), salt, hash: code_hash(&salt, &code), created_at: now, expires_at: now + CODE_TTL, issued_by: issued_by.to_string(), attempts: 0, without_key };
        self.apply(&[LoginOp::EndCodes { at: now }, LoginOp::PutCode(row.clone())])?;
        let expires = row.expires_at;
        self.inner().code = Some(row);
        let by = if issued_by == "server" { t!("by a command on the server").to_string() } else { t!("on device “{}”", self.device(issued_by).map(|d| d.name).unwrap_or_else(|| "?".into())) };
        self.event(&t!("a code for a new device was issued {by} (valid for {} min; {})", CODE_TTL / 60, if without_key { t!("good for a device without a passkey too") } else { t!("only for a device that will create a passkey") }));
        Ok((code, expires))
    }

    pub fn cancel_code(&self) -> LResult<()> {
        let _w = self.write();
        self.ready()?;
        let now = self.now();
        self.apply(&[LoginOp::EndCodes { at: now }])?;
        let had = self.inner().code.take().is_some();
        if had { self.event(t!("the code for a new device was cancelled")); }
        Ok(())
    }

    /// The active code: (expires_at, attempts, issued_by).
    pub fn code_state(&self) -> Option<(i64, u32, String)> {
        let now = self.now();
        self.inner().code.as_ref().filter(|c| now < c.expires_at).map(|c| (c.expires_at, c.attempts, c.issued_by.clone()))
    }

    pub fn rename(&self, id: &str, name: &str) -> LResult<Device> {
        let _w = self.write();
        self.ready()?;
        if !self.inner().devices.contains_key(id) { return Err(LoginError::NotFound) }
        let name = clean_name(name, "");
        if name.is_empty() { return Err(LoginError::Invalid(said!("the name of the device is empty").into())) }
        self.apply(&[LoginOp::RenameDevice { id: id.to_string(), name: name.clone() }])?;
        let mut i = self.inner();
        let d = i.devices.get_mut(id).ok_or(LoginError::NotFound)?;
        d.name = name;
        Ok(d.clone())
    }

    /// Disable a device: its credential is deleted, its sessions end at once, a code it issued ends too. `guard` — the
    /// owner's API: the last device the owner can log in with is not taken while the login is on (the CLI is not guarded:
    /// root gets back in with `cloudd login add-device`). Memory changes only once the store has the change: a failed write
    /// changes nothing, as its answer says.
    pub fn disable(&self, id: &str, guard: bool) -> LResult<Device> {
        let _w = self.write();
        self.ready()?;
        let now = self.now();
        let (dev, code_ends) = {
            let i = self.inner();
            let dev = i.devices.get(id).cloned().ok_or(LoginError::NotFound)?;
            let on = i.mode == PanelLogin::Enforce || self.env == Some(PanelLogin::Enforce);
            if guard && on && dev.kind.owners() && i.owner_devices() <= 1 {
                return Err(LoginError::Conflict(said!("this is the last device that can sign in: add another one first, or turn the sign-in off").into()));
            }
            (dev, i.code.as_ref().is_some_and(|c| c.issued_by == id))
        };
        let mut ops = vec![LoginOp::DisableDevice { id: id.to_string(), at: now }, LoginOp::RevokeDeviceSessions { device_id: id.to_string(), at: now, except: None }];
        if code_ends { ops.push(LoginOp::EndCodes { at: now }); }
        self.apply(&ops)?;
        {
            let mut i = self.inner();
            i.devices.remove(id);
            i.by_credential.retain(|_, d| d != id);
            i.sessions.retain(|_, s| s.row.device_id != id);
            if code_ends { i.code = None; }
        }
        self.event(&t!("device “{}” is disconnected, its sessions are ended{}", dev.name, if code_ends { t!(", the code it gave is cancelled") } else { "" }));
        Ok(dev)
    }

    /// End every session but `session_id` (the devices stay enrolled).
    pub fn revoke_others(&self, session_id: &str) -> LResult<usize> {
        let _w = self.write();
        self.ready()?;
        let now = self.now();
        self.apply(&[LoginOp::RevokeOtherSessions { except: session_id.to_string(), at: now }])?;
        let n = { let mut i = self.inner(); let before = i.sessions.len(); i.sessions.retain(|_, s| s.row.id == session_id); before - i.sessions.len() };
        if n > 0 { self.event(&t!("sessions ended on other devices: {n}")); }
        Ok(n)
    }

    pub fn logout(&self, session_id: &str) -> LResult<()> {
        let _w = self.write();
        let now = self.now();
        self.apply(&[LoginOp::RevokeSession { id: session_id.to_string(), at: now }])?;
        self.inner().sessions.retain(|_, s| s.row.id != session_id);
        Ok(())
    }

    pub fn set_settings(&self, remember_days: u32) -> LResult<Settings> {
        let _w = self.write();
        self.ready()?;
        if !REMEMBER_DAYS.contains(&remember_days) { return Err(LoginError::Invalid(said!("the sign-in can be kept for 30 days, for 90 days or until it is revoked (0)").into())) }
        let s = Settings { remember_days };
        self.apply(&[LoginOp::Kv { key: KV_SETTINGS.into(), value: json!(s) }])?;
        self.inner().settings = s;
        Ok(s)
    }

    /// Change the stored mode. `enforce` needs a device the owner can log in with. `off` works on a state that cannot be
    /// read as well — it is the way out of it (the state is read again after).
    pub fn set_mode(&self, mode: PanelLogin, by: &str) -> LResult<()> {
        let _w = self.write();
        let (broken, was, owners) = { let i = self.inner(); (i.broken.is_some(), i.mode, i.owner_devices()) };
        if broken && mode != PanelLogin::Off { self.ready()?; }
        if mode == PanelLogin::Enforce && owners == 0 { return Err(LoginError::Conflict(said!("there is no device that can sign in: add a device first (cloudd login add-device)").into())) }
        let counter = self.apply(&[LoginOp::Kv { key: KV_MODE.into(), value: json!(mode.as_str()) }])?;
        if broken {
            // read again: the state may be whole now; if not, the stored `off` is read all the same and opens the panel
            *self.inner() = read_or_broken(&self.store, self.now());
        } else {
            let mut i = self.inner();
            i.mode = mode;
            if let Some(c) = counter { i.mode_counter = c; i.mode_read = true; }
        }
        if broken || was != mode { self.event(&t!("panel sign-in mode: {} (was {}); changed by {by}", mode.as_str(), if broken { t!("not read") } else { was.as_str() })); }
        Ok(())
    }

    /// A device for a script with one session that ends `ttl` seconds from now (at most a day). Automation devices whose
    /// sessions are over go at the same time.
    pub fn automation(&self, name: &str, ttl: i64) -> LResult<(Token, SessionInfo, i64)> {
        let _w = self.write();
        self.ready()?;
        if !(60..=AUTOMATION_TTL_MAX).contains(&ttl) { return Err(LoginError::Invalid(said!("a session lasts from a minute to 24 hours").into())) }
        let now = self.now();
        let stale: Vec<String> = { let i = self.inner(); i.devices.values().filter(|d| d.kind == DeviceKind::Automation && i.sessions_of(&d.id) == 0).map(|d| d.id.clone()).collect() };
        let dev = Device { id: uuid(), name: clean_name(name, t!("Script")), kind: DeviceKind::Automation, created_at: now, created_via: "cli".into(), credential_id: None, public_key: None, algorithm: None, sign_count: 0, backup_eligible: false, backup_state: false, transports: vec![], last_used_at: None, user_agent: String::new() };
        let (token, row) = self.new_session(&dev.id, "cli", Some(now + ttl), now);
        let mut ops: Vec<LoginOp> = stale.iter().map(|id| LoginOp::DisableDevice { id: id.clone(), at: now }).collect();
        ops.push(LoginOp::PutDevice(dev.clone()));
        ops.push(LoginOp::PutSession(row.clone()));
        self.apply(&ops)?;
        let info = {
            let mut i = self.inner();
            for id in &stale { i.devices.remove(id); }
            Self::add_device(&mut i, dev.clone());
            Self::add_live(&mut i, row, now)
        };
        self.event(&t!("device “{}” was added (automation: a session for {} min, given by a command on the server)", dev.name, ttl / 60));
        Ok((token, info, now + ttl))
    }

    /// The devices for the owner: kind, last use, sessions, whether it is the caller's; the active code's expiry and
    /// attempts; the settings. Never a credential id or a key.
    pub fn devices_view(&self, current: Option<&SessionInfo>) -> Value {
        let now = self.now();
        let i = self.inner();
        let mut list: Vec<&Device> = i.devices.values().collect();
        list.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        let at = |t: i64| time::OffsetDateTime::from_unix_timestamp(t).ok().and_then(|t| t.format(&time::format_description::well_known::Rfc3339).ok());
        let devices: Vec<Value> = list.iter().map(|d| {
            let ends = i.sessions.values().filter(|s| s.row.device_id == d.id).filter_map(|s| s.row.expires_at).max();
            json!({
                "id": d.id, "name": d.name, "kind": d.kind, "created_at": at(d.created_at), "created_via": d.created_via.split(':').next().unwrap_or(""),
                "last_used_at": d.last_used_at.and_then(at), "sessions": i.sessions_of(&d.id), "current": current.is_some_and(|c| c.device_id == d.id),
                "synced": d.backup_state, "transports": d.transports, "user_agent": d.user_agent, "session_ends_at": ends.and_then(at),
            })
        }).collect();
        let code = i.code.as_ref().filter(|c| now < c.expires_at).map(|c| json!({ "expires_at": at(c.expires_at), "attempts": c.attempts, "attempts_max": CODE_TRIES, "without_key": c.without_key }));
        json!({ "devices": devices, "code": code, "settings": i.settings, "mode": self.env.unwrap_or(i.mode).as_str(), "set_by": self.set_by() })
    }
}

/// The stored mode. An entry that is there but cannot be read is an error, never "absent".
fn read_mode(store: &Store) -> anyhow::Result<PanelLogin> {
    match store.get_kv_raw(KV_MODE)? {
        None => Ok(PanelLogin::Off),
        Some(raw) => serde_json::from_str::<Value>(&raw).ok().as_ref().and_then(|v| v.as_str()).and_then(PanelLogin::parse).ok_or_else(|| anyhow::anyhow!(said!("{KV_MODE}: not a sign-in mode"))),
    }
}

/// The state, or the broken one with why (logged once: a state already broken that is read again — every
/// `GENERATION_EVERY` seconds while it stays so — is not told again).
fn read_or_broken(store: &Store, now: i64) -> Inner { read_or_broken_told(store, now, true) }

fn read_or_broken_told(store: &Store, now: i64, tell: bool) -> Inner {
    match read(store, now) {
        Ok(i) => i,
        Err(e) => {
            let mode = read_mode(store).ok().and_then(|m| Some((m, store.login_mode_counter().ok()?)));
            let mode_only = mode.map(|m| m.0);
            if tell { tracing::error!("panel sign-in: the state was not read ({e:#}) — {}; to get access back from the server: sudo cloudd login off, or CLOUDD_PANEL_LOGIN=off in {} and a restart of the core", if mode_only == Some(PanelLogin::Off) { "the sign-in is off, the panel is open" } else { "the panel is closed to everyone but the services with the install key" }, crate::config::env_file_path().display()); }
            Inner::broken(format!("{e:#}"), mode)
        }
    }
}

/// Damaged settings were told in the log already (once per process).
static SETTINGS_TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The state in the store. An entry that is there but cannot be read is an error, never "absent" — except the settings:
/// they are no security state, so damaged ones are the defaults (told once), and the next write replaces them.
fn read(store: &Store, now: i64) -> anyhow::Result<Inner> {
    // the generation first: a write that comes while the rest is read makes it older than the state, never newer — the next
    // comparison reads again
    let generation = store.login_generation()?;
    let mode = read_mode(store)?;
    let mode_counter = store.login_mode_counter()?;
    let settings = match store.get_kv_raw(KV_SETTINGS)? {
        None => Settings::default(),
        Some(raw) => match serde_json::from_str::<Settings>(&raw) {
            Ok(s) if REMEMBER_DAYS.contains(&s.remember_days) => s,
            _ => {
                if !SETTINGS_TOLD.swap(true, Ordering::Relaxed) { tracing::warn!("panel sign-in: {KV_SETTINGS} cannot be read — the default settings are in force (keep the sign-in for 90 days); the next change of the settings will write them anew"); }
                Settings::default()
            }
        },
    };
    let user = match store.get_kv_raw(KV_USER)? {
        Some(raw) => serde_json::from_str::<String>(&raw).ok().and_then(|s| webauthn::b64url_decode(&s, 16)).and_then(|b| <[u8; 16]>::try_from(b).ok()).ok_or_else(|| anyhow::anyhow!(said!("{KV_USER}: not an identifier")))?,
        None => { let u = random::<16>(); store.put_kv(KV_USER, &json!(webauthn::b64url(&u)))?; u }
    };
    let (devices, sessions, codes) = store.login_rows()?;
    let mut inner = Inner { generation, broken: None, mode, mode_counter, mode_read: true, settings, user, devices: HashMap::new(), by_credential: HashMap::new(), sessions: HashMap::new(), code: None };
    for d in devices { Login::add_device(&mut inner, d); }
    for s in sessions.into_iter().filter(|s| inner.devices.contains_key(&s.device_id)) {
        // cookie_at 0: the first visit after a restart sets the cookie again — once
        inner.sessions.insert(s.token_hash, Live { written: s.last_seen_at, cookie_at: 0, row: s });
    }
    inner.code = codes.into_iter().find(|c| now < c.expires_at);
    Ok(inner)
}

/// A state read again (`Login::refresh`) keeps what only memory had of the sessions both have: the last visit to the
/// second, when `last_seen_at` was written, when the cookie was last set.
fn carry_over(old: &Inner, mut fresh: Inner) -> Inner {
    for (h, l) in fresh.sessions.iter_mut() {
        if let Some(o) = old.sessions.get(h) {
            l.row.last_seen_at = l.row.last_seen_at.max(o.row.last_seen_at);
            l.written = o.written;
            l.cookie_at = o.cookie_at;
        }
    }
    fresh
}

// ---------------------------------------------------------------------------------------------------------------------
// The gate

/// What the gate needs: the login and the install key of the host's services (None — no key file: no request shows it).
#[derive(Clone)]
pub struct Gate {
    pub login: Arc<Login>,
    pub key: Option<Arc<String>>,
}

/// Every value of our cookie in the request's `Cookie` headers (HTTP/2 may split them into several), at most eight.
pub fn cookie_values(h: &HeaderMap) -> Vec<&str> {
    let mut out = Vec::new();
    for v in h.get_all(header::COOKIE) {
        let Ok(s) = v.to_str() else { continue };
        for pair in s.split(';') {
            if let Some((n, val)) = pair.split_once('=') { if n.trim() == COOKIE { out.push(val.trim()); } }
            if out.len() >= COOKIE_VALUES_MAX { return out }
        }
    }
    out
}

/// A header's value as the gate compares it: byte for byte — a value that is not text never equals one of the words it
/// looks for, but it is there (`String::from_utf8_lossy` keeps both).
fn lossy(h: &HeaderMap, name: &str) -> Option<std::borrow::Cow<'static, str>> { h.get(name).map(|v| std::borrow::Cow::Owned(String::from_utf8_lossy(v.as_bytes()).into_owned())) }

/// The facts of one request the gate decides on — all it looks at. The core's middleware reads them from the request
/// itself (`of_request`); the "Agents" service sends them for a request it serves (`/api/internal/auth/gate`), and the same
/// `decide` judges both. `public`: the route is on the public list of whoever serves it (`is_public` for the core's own).
/// The cookie values are tokens: no `Debug` of this type shows them.
pub struct Facts<'a> {
    pub method: &'a Method,
    pub path: &'a str,
    pub query: Option<&'a str>,
    /// Our cookie: its values (the core's own requests, `cookie_values`) or the hashes of its values (the "Agents" service
    /// sends no value) — at most `COOKIE_VALUES_MAX`.
    pub cookies: Cookies<'a>,
    pub sec_fetch_site: Option<std::borrow::Cow<'a, str>>,
    pub sec_fetch_mode: Option<std::borrow::Cow<'a, str>>,
    pub sec_fetch_dest: Option<std::borrow::Cow<'a, str>>,
    /// `Accept`, when it is text (a value that is not is as good as none: it does not start with `text/html`).
    pub accept: Option<&'a str>,
    /// `Origin` and `Host` (for HTTP/2 the `:authority`) as the request carried them: a request without `Sec-Fetch-Site` but
    /// with an `Origin` (a browser's WebSocket handshake) rides on the cookie only from its own origin (`honoured`).
    pub origin: Option<std::borrow::Cow<'a, str>>,
    pub host: Option<std::borrow::Cow<'a, str>>,
    pub public: bool,
}

impl std::fmt::Debug for Facts<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Facts").field("method", self.method).field("path", &self.path).field("cookies", &self.cookies.len()).field("sec_fetch_site", &self.sec_fetch_site).field("sec_fetch_mode", &self.sec_fetch_mode).field("sec_fetch_dest", &self.sec_fetch_dest).field("origin", &self.origin).field("host", &self.host).field("public", &self.public).finish_non_exhaustive()
    }
}

/// The session cookie of a request as the gate gets it: its values, or the SHA-256 of each (`token_hash`).
pub enum Cookies<'a> {
    Values(Vec<&'a str>),
    Hashes(Vec<[u8; 32]>),
}

impl Cookies<'_> {
    pub fn len(&self) -> usize { match self { Cookies::Values(v) => v.len(), Cookies::Hashes(h) => h.len() } }
    pub fn is_empty(&self) -> bool { self.len() == 0 }
}

impl<'a> Facts<'a> {
    /// The facts of a request the core serves itself (`Host` from the headers: the gate adds the `:authority` of HTTP/2).
    pub fn of_request(method: &'a Method, h: &'a HeaderMap, path: &'a str, query: Option<&'a str>, public: bool) -> Self {
        Facts { method, path, query, cookies: Cookies::Values(cookie_values(h)), sec_fetch_site: lossy(h, "sec-fetch-site"), sec_fetch_mode: lossy(h, "sec-fetch-mode"), sec_fetch_dest: lossy(h, "sec-fetch-dest"), accept: h.get(header::ACCEPT).and_then(|v| v.to_str().ok()), origin: lossy(h, "origin"), host: lossy(h, "host"), public }
    }
    /// Whether the request may ride on the session cookie. A browser says where a request comes from (`Sec-Fetch-Site`):
    /// from the panel itself (`same-origin`) or typed by the user (`none`) — yes; from anywhere else, another port of the
    /// same host included (that is `same-site`) — only a top-level navigation (`GET`/`HEAD`, `navigate`, `document`).
    /// No `Sec-Fetch-Site`: a browser's WebSocket handshake carries none of the `Sec-Fetch-*` (Chromium sends `Origin` and
    /// the cookie only) — so with an `Origin`, only the request's own origin rides (`same_origin`); without either (a client
    /// that is not a browser, an old browser's plain GET) — yes, the edge's `Origin` guard stays the second line.
    fn honoured(&self) -> bool {
        let Some(site) = self.sec_fetch_site.as_deref() else { return self.origin.as_deref().is_none_or(|o| same_origin(o, self.host.as_deref())) };
        if site == "same-origin" || site == "none" { return true }
        (*self.method == Method::GET || *self.method == Method::HEAD) && self.sec_fetch_mode.as_deref() == Some("navigate") && self.sec_fetch_dest.as_deref() == Some("document")
    }
    /// A request a browser makes to show a page: it is sent to the login page; anything else gets a 401.
    fn navigation(&self) -> bool {
        self.sec_fetch_mode.as_deref() == Some("navigate") || (*self.method == Method::GET && self.accept.is_some_and(|a| a.trim_start().starts_with("text/html")))
    }
}

/// Whether `origin` is the origin of a request to `host` (`Host`, or the `:authority` of HTTP/2): `https://` and the same
/// authority — the port included as `Host` names it, compared exactly but for the case of the name — or `http://` when the
/// host is `localhost` (the lab: `http://localhost` is a secure context). `null`, another scheme, another port: no.
pub fn same_origin(origin: &str, host: Option<&str>) -> bool {
    let Some(host) = host.filter(|h| !h.is_empty()) else { return false };
    let rest = match (origin.strip_prefix("https://"), origin.strip_prefix("http://")) {
        (Some(r), _) => r,
        (None, Some(r)) if host_name(host).eq_ignore_ascii_case("localhost") => r,
        _ => return false,
    };
    rest.eq_ignore_ascii_case(host)
}

/// What the gate decided for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// To the handler.
    Pass,
    /// No session, `enforce`, a page a browser opens: to the login page.
    Login,
    /// No session, `enforce`, anything else: 401.
    Refuse,
}

impl Verdict {
    pub fn as_str(self) -> &'static str { match self { Verdict::Pass => "pass", Verdict::Login => "login", Verdict::Refuse => "refuse" } }
}

/// The sliding re-issue of a session cookie that is due: the token itself (the core's own requests — it sets the cookie), or
/// which of the hashes the "Agents" service sent was the session's (it sets the cookie from the value it holds).
#[derive(Debug)]
pub enum Reissue {
    Token(Token),
    Hash(usize),
}

/// The gate's decision: the mode it was made in, the verdict, the session found (if any), the cookie to set again when its
/// sliding re-issue is due (`Reissue` — `Token` shows the token to nobody), why there was no session, and — for `Login` —
/// the `next` of the login page (`login_next`, percent-encoded).
#[derive(Debug)]
pub struct Decision {
    pub mode: PanelLogin,
    /// The mode's counter (`KV_MODE_COUNTER`); None — `mode` is the fallback of a state that cannot be read.
    pub mode_counter: Option<i64>,
    pub verdict: Verdict,
    pub session: Option<SessionInfo>,
    pub reissue: Option<Reissue>,
    pub why: Option<Why>,
    pub next: Option<String>,
}

/// The session behind the cookie of `f`, and the re-issue when one is due.
fn find(login: &Login, f: &Facts<'_>) -> Option<(SessionInfo, Option<Reissue>)> {
    match &f.cookies {
        Cookies::Values(v) => login.resolve(v, login.now()).map(|(s, t)| (s, t.map(Reissue::Token))),
        Cookies::Hashes(h) => login.resolve_hashes(h, login.now()).map(|(s, i)| (s, i.map(Reissue::Hash))),
    }
}

/// The one decision of the gate, for the core's own requests (`gate`) and for those the "Agents" service serves
/// (`/api/internal/auth/gate`): a session behind an honoured cookie passes (and slides); then the mode `off` and a public
/// route pass; then, without a session, `report` counts and passes and `enforce` refuses — a page to the login page,
/// anything else with a 401. What is refused or would be is counted and logged by who asked (`via`).
pub fn decide(login: &Login, f: &Facts<'_>, via: Via) -> Decision {
    // the store is the source of truth: another process (`cloudd login …`) may have changed it
    login.refresh_if_due();
    let honoured = f.honoured();
    let mut found = if honoured && !f.cookies.is_empty() { find(login, f) } else { None };
    // a token this state does not know may be a session another process has just made (`cloudd login session`): compare with
    // the store before it is refused (a hash may be any token's)
    let maybe_token = match &f.cookies { Cookies::Values(v) => v.iter().any(|v| token_shaped(v)), Cookies::Hashes(h) => !h.is_empty() };
    if found.is_none() && honoured && maybe_token && login.refresh() { found = find(login, f); }
    let (mode, mode_counter) = login.mode_state();
    if let Some((info, reissue)) = found { return Decision { mode, mode_counter, verdict: Verdict::Pass, session: Some(info), reissue, why: None, next: None } }
    // 2. the login is off; 3. a public route
    if mode == PanelLogin::Off || f.public { return Decision { mode, mode_counter, verdict: Verdict::Pass, session: None, reissue: None, why: None, next: None } }
    // 5. no session
    let why = if f.cookies.is_empty() { Why::NoCookie } else if !honoured { Why::CrossSite } else { Why::Invalid };
    let refuse = mode == PanelLogin::Enforce;
    if let Some(line) = login.report.note(why, via, f.method.as_str(), f.path, refuse, std::time::Instant::now()) { tracing::warn!("{line}"); }
    let verdict = if !refuse { Verdict::Pass } else if f.navigation() { Verdict::Login } else { Verdict::Refuse };
    let next = (verdict == Verdict::Login).then(|| login_next(f.path, f.query));
    Decision { mode, mode_counter, verdict, session: None, reissue: None, why: Some(why), next }
}

/// The `next` of the login page for a request: its path and query, percent-encoded; a path a browser would read as another
/// host (`//x`, `/\x`) goes back to `/`.
pub fn login_next(path: &str, query: Option<&str>) -> String {
    let path = if path.starts_with("//") || path.starts_with("/\\") { "/" } else { path };
    let next = match query { Some(q) => format!("{path}?{q}"), None => path.to_string() };
    urlencoding::encode(&next).into_owned()
}

/// The Desktop files a browser fetches without credentials to install the PWA (`cloudd/static`: the manifest and the icons
/// it and `index.html` name). A test checks the list against the build.
pub const PWA_FILES: [&str; 7] = ["/manifest.webmanifest", "/icon-192.png", "/icon-512.png", "/icon-512-maskable.png", "/apple-touch-icon.png", "/favicon.ico", "/favicon.svg"];

/// The routes that need no session. Default is "needs a session": this list is short and explicit, each entry with why.
/// Matched on the path as the client sent it (the router matches the same text), method by method; a path with an empty or
/// a dot segment is never public.
pub fn is_public(method: &Method, path: &str) -> bool {
    let get = *method == Method::GET || *method == Method::HEAD;
    let post = *method == Method::POST;
    let segs: Vec<&str> = path.split('/').skip(1).collect();
    if segs.iter().any(|s| *s == "." || *s == "..") { return false }
    match path {
        // the login page and its own assets: a browser without a session must be able to load them (`login_api::login_page`,
        // `login_file`: the page, `/login/app.css`, `/login/app.js`; anything else under it is a 404)
        "/login" | "/login/" => get,
        p if p.starts_with("/login/") => get && segs.iter().skip(1).all(|s| !s.is_empty()),
        // the ceremonies that make a session, and what the login page needs to know which to offer
        "/api/auth/state" => get,
        "/api/auth/login/begin" | "/api/auth/login/finish" | "/api/auth/pair/begin" | "/api/auth/pair/finish" | "/api/auth/pair/plain" | "/api/auth/enable/begin" | "/api/auth/enable/finish" => post,
        // the installer and the update watchdog wait on it (without a session it answers only the version, `api::status`)
        "/api/status" => get,
        // the root certificate of the internal CA: a device installs it before it can trust the panel at all
        "/api/ca.crt" => get,
        // a server being added registers itself with the token in its own header (`hosts::host_register`)
        "/api/hosts/register" => post,
        // what a browser fetches without credentials to install the PWA
        p if PWA_FILES.contains(&p) => get,
        // the install script and the agentd binary of a server being added: the one-time code in the path is their secret
        _ => get && matches!(segs.as_slice(), ["api", "hosts", "install", code] | ["api", "hosts", "install", code, "agentd"] if code.len() == 32 && code.bytes().all(|b| b.is_ascii_hexdigit())),
    }
}

/// The most a caller with neither session nor key may send to a public route: the router's own limit is that of the
/// uploads.
pub const STRANGER_BODY_MAX: usize = 64 * 1024;

/// The answer to a stranger's body over `STRANGER_BODY_MAX`.
fn too_large() -> Response {
    (StatusCode::PAYLOAD_TOO_LARGE, [(header::CACHE_CONTROL, "no-store")], axum::Json(json!({ "error": t!("the body of the request is over 64 KB"), "code": "too_large" }))).into_response()
}

/// How long a caller with neither session nor key has, in all, to deliver the body of a public route: a body that never
/// finishes would hold the connection — and a descriptor — for ever. What is left: a stranger who keeps opening stalled bodies
/// on a public POST route costs one descriptor for at most 10 seconds each — with the login off, for as long as he keeps it,
/// as before the login; that is bounded by the unit's descriptor limit (`LimitNOFILE`) and by the edge, not by this code. No
/// pool of places: one would let a stranger lock the owner out of his own login.
pub const STRANGER_BODY_TIME: Duration = Duration::from_secs(10);

/// The answer to a stranger's body not delivered within `STRANGER_BODY_TIME`: 408, and the connection is closed.
fn too_slow() -> Response {
    (StatusCode::REQUEST_TIMEOUT, [(header::CACHE_CONTROL, "no-store"), (header::CONNECTION, "close")], axum::Json(json!({ "error": t!("the body of the request did not come within 10 seconds"), "code": "too_slow" }))).into_response()
}

/// Whether a request announces a body: a `Content-Length` above 0, a `Transfer-Encoding` (chunked), or a body that is not
/// over before it starts (HTTP/2).
fn announces_body(req: &Request) -> bool {
    use axum::body::HttpBody;
    let declared = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).map(|v| v.trim().parse::<u64>().map_or(true, |n| n > 0));
    declared == Some(true) || req.headers().contains_key(header::TRANSFER_ENCODING) || !req.body().is_end_stream()
}

/// The answer to a GET or HEAD of a public route that announces a body: 400 at once, nothing read, and the connection is
/// closed — a method that carries no body does not get one read.
fn body_not_taken() -> Response {
    (StatusCode::BAD_REQUEST, [(header::CACHE_CONTROL, "no-store"), (header::CONNECTION, "close")], axum::Json(json!({ "error": t!("a GET or HEAD request has no body"), "code": "body_not_allowed" }))).into_response()
}

/// A stranger's request to a public route, its body bounded before the handler sees it: a GET or HEAD that announces a body
/// is refused at once, nothing read; otherwise refused by `Content-Length` before anything is read, read at most
/// `STRANGER_BODY_MAX` bytes, and — `deadline` — within `STRANGER_BODY_TIME` in all. With the login off there is no
/// deadline: nothing is refused that was not before the login.
async fn bounded(req: Request, deadline: bool) -> Result<Request, Response> {
    if matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD) {
        return if announces_body(&req) { Err(body_not_taken()) } else { Ok(req) };
    }
    let declared = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > STRANGER_BODY_MAX as u64) { return Err(too_large()) }
    let (parts, body) = req.into_parts();
    let read = axum::body::to_bytes(body, STRANGER_BODY_MAX);
    let bytes = if deadline {
        match tokio::time::timeout(STRANGER_BODY_TIME, read).await { Err(_) => return Err(too_slow()), Ok(read) => read.map_err(|_| too_large())? }
    } else {
        read.await.map_err(|_| too_large())?
    };
    Ok(Request::from_parts(parts, axum::body::Body::from(bytes)))
}

/// Whether an answer may be kept by a shared cache: it carries `Cache-Control`, and that has neither `no-store` nor
/// `private`. The re-issued session cookie never rides on such an answer — it waits for the next request.
pub fn shared_cacheable(h: &HeaderMap) -> bool {
    let mut any = false;
    for v in h.get_all(header::CACHE_CONTROL) {
        any = true;
        let text = String::from_utf8_lossy(v.as_bytes()).to_ascii_lowercase();
        if text.split(',').any(|d| matches!(d.split('=').next().unwrap_or("").trim(), "no-store" | "private")) { return false }
    }
    any
}

/// The core's own answer to a request without a session in `enforce`: `Login` — 303 to its login page with `next` (this
/// very request); `Refuse` — 401; both `no-store`.
fn refusal(next: Option<&str>) -> Response {
    if let Some(next) = next {
        let loc = format!("/login?next={next}");
        return (StatusCode::SEE_OTHER, [(header::LOCATION, loc.as_str()), (header::CACHE_CONTROL, "no-store")]).into_response();
    }
    (StatusCode::UNAUTHORIZED, [(header::CACHE_CONTROL, "no-store")], axum::Json(json!({ "error": "login_required", "login": "/login" }))).into_response()
}

// ---- a connection that outlives its request ends with its session, or when the login is enforced ----

/// What ends a WebSocket (and an event stream) that outlives its request. `Session`: let in on a session while the login is
/// enforced — it ends when the session stops passing (`Tie::ended`). `Untied`: let in without one — the login `off` or in
/// `report`, a stranger or the owner alike — it ends when the login becomes `enforce`; `epoch` is `Login::enforced` when
/// the request was decided. A caller with the install key gets neither: its connection is as it always was.
#[derive(Clone)]
pub enum Tie {
    Session { login: Arc<Login>, session_id: String },
    Untied { login: Arc<Login>, epoch: u64 },
}

impl std::fmt::Debug for Tie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self { Tie::Session { session_id, .. } => f.debug_struct("Tie::Session").field("session_id", session_id).finish(), Tie::Untied { epoch, .. } => f.debug_struct("Tie::Untied").field("epoch", epoch).finish() }
    }
}

impl Tie {
    /// Ends when the session stops passing — driven by the state in memory: a logout, a device disabled, the sessions
    /// ended by the owner wake it at once (`Login::changed`), the end of the session's time by a timer set to it. A change
    /// another process wrote to the store (`cloudd login revoke`) reaches memory by the generation check every
    /// `GENERATION_EVERY` seconds — the same the gate makes. Counted in `Login::watchers` when made. (An `Untied` tie never
    /// ends this way: `until_ended` waits for the login to be enforced instead.)
    pub fn ended(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let tied = match self { Tie::Session { login, session_id } => Some((login.clone(), session_id.clone())), Tie::Untied { .. } => None };
        if let Some((login, _)) = &tied { login.watchers.fetch_add(1, Ordering::Relaxed); }
        async move {
            let Some((login, id)) = tied else { return std::future::pending().await };
            let mut rx = login.changed.subscribe();
            loop {
                let Some(left) = login.session_left(&id) else { return };
                let wait = Duration::from_secs(left.unwrap_or(GENERATION_EVERY).clamp(0, GENERATION_EVERY) as u64);
                tokio::select! {
                    r = rx.changed() => { if r.is_err() { return } }
                    _ = tokio::time::sleep(wait) => login.refresh_if_due(),
                }
            }
        }
    }
}

/// Ends the task of a connection when what waits on it goes (the server let the connection go).
struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop { fn drop(&mut self) { self.0.abort(); } }

/// A stream and what lives as long as it does (`Login::untied_body`) — let go when the stream ends or is dropped.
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

/// An open connection let in without a session, counted while it lasts (`Login::untied`).
struct UntiedOpen(Arc<Login>);
impl Drop for UntiedOpen { fn drop(&mut self) { self.0.untied.fetch_sub(1, Ordering::AcqRel); } }

impl Login {
    /// A connection let in without a session (`Tie::Untied`): it runs as a task of its own, exactly as it would have run, and
    /// what waits here is woken twice at most — when the connection ends, or when the login becomes `enforce` (then the
    /// connection's task is ended). Nothing runs for a message: the waiting is a receiver of a notification that does not
    /// come while the login stays off.
    async fn untied<F>(self: &Arc<Self>, epoch: u64, fut: F) -> Option<F::Output> where F: std::future::Future + Send + 'static, F::Output: Send + 'static {
        let mut rx = self.enforced.subscribe();
        // enforced between the decision and now: not let on
        if *rx.borrow_and_update() != epoch { return None }
        self.untied.fetch_add(1, Ordering::AcqRel);
        let _open = UntiedOpen(self.clone());
        self.watch_generation();
        let mut conn = tokio::spawn(fut);
        let _abort = AbortOnDrop(conn.abort_handle());
        tokio::select! {
            out = &mut conn => out.ok(),
            Ok(()) = rx.changed() => None,
        }
    }

    /// While connections let in without a session are open and the login is not enforced, one task compares the store's
    /// generation every `GENERATION_EVERY` seconds: a change `cloudd login on` made in another process reaches memory — and
    /// ends them — though no request comes. One task for the process, not one per connection.
    fn watch_generation(self: &Arc<Self>) {
        if self.generation_watch.swap(true, Ordering::AcqRel) { return }
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(GENERATION_EVERY as u64)).await;
                if me.untied.load(Ordering::Acquire) == 0 || me.mode() == PanelLogin::Enforce {
                    me.generation_watch.store(false, Ordering::Release);
                    // a connection that came meanwhile found the task running: take the watch back for it
                    if me.untied.load(Ordering::Acquire) == 0 || me.mode() == PanelLogin::Enforce || me.generation_watch.swap(true, Ordering::AcqRel) { return }
                    continue;
                }
                me.refresh_if_due();
            }
        });
    }

    /// How many times the login has become `enforce` so far (`enforced`): the gate reads it before its decision, and a
    /// WebSocket or event stream let in without a session ends when it moves (`Tie::Untied`, `untied_body`).
    fn epoch(&self) -> u64 { *self.enforced.borrow() }

    /// An event stream let in without a session-tied watch: it ends when the login becomes `enforce`, as a WebSocket does.
    /// What waits for that is one task holding the receiver; the stream itself is the same body behind an abort flag — per
    /// event one atomic read, when the stream waits for its source one registration of its waker (no lock, nothing
    /// allocated). Enforced between the decision and now: it ends at once.
    fn untied_body(self: &Arc<Self>, epoch: u64, body: axum::body::Body) -> axum::body::Body {
        let mut rx = self.enforced.subscribe();
        if *rx.borrow_and_update() != epoch { return axum::body::Body::empty() }
        let (stream, stop) = futures_util::stream::abortable(body.into_data_stream());
        self.untied.fetch_add(1, Ordering::AcqRel);
        let open = UntiedOpen(self.clone());
        self.watch_generation();
        let waiting = tokio::spawn(async move { if rx.changed().await.is_ok() { stop.abort(); } });
        axum::body::Body::from_stream(Held { stream, alive: Some((open, AbortOnDrop(waiting.abort_handle()))) })
    }
    /// Connections let in without a session open now.
    #[cfg(test)]
    pub fn untied_open(&self) -> usize { self.untied.load(Ordering::Acquire) }
}

/// `fut` — a connection's whole life — until it ends; tied to a session, until the session stops passing; let in without
/// one, until the login becomes `enforce` (then it is dropped: the connection closes). Without a tie nothing is made: the
/// connection is as it always was.
pub async fn until_ended<F>(tie: Option<Tie>, fut: F) -> Option<F::Output> where F: std::future::Future + Send + 'static, F::Output: Send + 'static {
    match tie {
        None => Some(fut.await),
        Some(Tie::Untied { login, epoch }) => login.untied(epoch, fut).await,
        Some(tie) => {
            let ended = tie.ended();
            tokio::select! { out = fut => Some(out), _ = ended => None }
        }
    }
}

/// Whether an answer is an event stream (it lasts as long as its source: the gate ties it to the session).
fn event_stream(h: &HeaderMap) -> bool { h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.trim_start().to_ascii_lowercase().starts_with("text/event-stream")) }

/// The body of an event stream, ended when the session of `tie` stops passing.
fn tied_body(tie: Tie, body: axum::body::Body) -> axum::body::Body {
    use futures_util::StreamExt;
    axum::body::Body::from_stream(body.into_data_stream().take_until(tie.ended()))
}

/// Whether a request asks to become a WebSocket.
fn upgrade(h: &HeaderMap) -> bool { h.get(header::UPGRADE).and_then(|v| v.to_str().ok()).is_some_and(|u| u.trim().eq_ignore_ascii_case("websocket")) }

/// The gate: one decision per request (`decide`), on every listener's router, before any handler — the WebSocket upgrades
/// and the static fallback included.
pub async fn gate(State(g): State<Gate>, mut req: Request, next: Next) -> Response {
    // 1. the install key: a service of this host or its CLI
    let shown = req.headers().get(crate::api::INTERNAL_KEY_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
    if g.key.as_deref().is_some_and(|k| !shown.is_empty() && crate::api::same_key(shown, k)) {
        req.extensions_mut().insert(Caller::Internal);
        return next.run(req).await;
    }
    let uri = req.extensions().get::<axum::extract::OriginalUri>().map(|u| u.0.clone()).unwrap_or_else(|| req.uri().clone());
    let public = is_public(req.method(), uri.path());
    // a WebSocket or an event stream let in without a session ends when the login is enforced: the epoch before the decision
    let epoch = g.login.epoch();
    let untied = upgrade(req.headers()).then(|| Tie::Untied { login: g.login.clone(), epoch });
    let d = {
        let mut f = Facts::of_request(req.method(), req.headers(), uri.path(), uri.query(), public);
        if f.host.is_none() { f.host = uri.authority().map(|a| std::borrow::Cow::Owned(a.as_str().to_string())); }
        decide(&g.login, &f, Via::Core)
    };
    match (d.verdict, d.session) {
        (Verdict::Pass, Some(info)) => {
            let id = info.session_id.clone();
            // a script's session (`cloudd login session`) never decides as the owner (C1: `api::owner_only`)
            if info.kind == DeviceKind::Automation { req.extensions_mut().insert(crate::api::NotOwner::Script); }
            req.extensions_mut().insert(Caller::Session(info));
            // let in on the session itself (the login enforced): a connection that outlives the request ends with it; otherwise
            // (`off`, `report`) a WebSocket ends when the login is enforced
            let tie = (d.mode == PanelLogin::Enforce).then(|| Tie::Session { login: g.login.clone(), session_id: id.clone() });
            if let Some(t) = tie.clone().or(untied) { req.extensions_mut().insert(t); }
            let mut resp = next.run(req).await;
            if let Some(Reissue::Token(t)) = d.reissue {
                if !resp.headers().contains_key(header::SET_COOKIE) && !shared_cacheable(resp.headers()) { resp.headers_mut().append(header::SET_COOKIE, t.set_cookie()); g.login.reissued(&id); }
            }
            if event_stream(resp.headers()) {
                let (parts, body) = resp.into_parts();
                resp = Response::from_parts(parts, match tie { Some(t) => tied_body(t, body), None => g.login.untied_body(epoch, body) });
            }
            resp
        }
        (Verdict::Pass, None) => {
            req.extensions_mut().insert(Caller::Anonymous);
            if let Some(t) = untied { req.extensions_mut().insert(t); }
            // a public route for a caller with neither session nor key: what it sends is bounded before it is read
            if public { req = match bounded(req, d.mode != PanelLogin::Off).await { Ok(r) => r, Err(resp) => return resp }; }
            let resp = next.run(req).await;
            if !event_stream(resp.headers()) { return resp }
            let (parts, body) = resp.into_parts();
            Response::from_parts(parts, g.login.untied_body(epoch, body))
        }
        (_, _) => refusal(d.next.as_deref()),
    }
}
