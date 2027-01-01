//! Subscription limits of accounts: provider limit windows in one shape (subscription plan, windows
//! with a usage share and reset time). The core asks the providers itself with the account tokens: Claude —
//! `api.anthropic.com/api/oauth/usage` (+ `/profile` for the plan), ChatGPT — `chatgpt.com/backend-api/wham/usage`; an
//! expired token is refreshed via refresh_token at the same token endpoints as at sign-in, the new sign-in file is saved
//! into the account (it reaches the workspace at the next session). 60 s cache per account, `refresh=1` — forced.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

use crate::accounts::{codex_id_claims, rfc3339_utc, Account, CLAUDE_CLIENT_ID, CLAUDE_TOKEN_URL, CODEX_CLIENT_ID, CODEX_TOKEN_URL};
use crate::service::Service;
use crate::signins::token_mark;

pub const ANTHROPIC_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
pub const ANTHROPIC_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
pub const CHATGPT_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const TTL: Duration = Duration::from_secs(60);

/// Limit window: `id` — the provider's name (five_hour, seven_day, seven_day_opus, primary, secondary…), usage share in
/// percent, reset time (RFC 3339) and the window length in minutes if the provider reports it. `label` — the name of a
/// window that is not one of the account's own (a Codex model's own allowance, code review): the page puts it ahead of
/// the name it makes from the length.
#[derive(Debug, Clone, Serialize)]
pub struct Window {
    pub id: String,
    pub used_pct: f64,
    pub resets_at: Option<String>,
    pub window_mins: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Limits {
    pub account: String,
    pub provider: String,
    pub plan: Option<String>,
    pub windows: Vec<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<Value>,
    pub fetched_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// … in English, when it was said in another language: the page knows an error by it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub en: Option<String>,
    /// The subscription token was expired and refreshed via refresh_token (the new sign-in file is
    /// saved into the account)
    pub refreshed_token: bool,
}

impl Limits {
    fn err(account: &str, provider: &str, e: anyhow::Error) -> Self {
        let said = crate::i18n::said(&e);
        Limits { account: account.into(), provider: provider.into(), plan: None, windows: vec![], credits: None, fetched_at: rfc3339_utc(now_secs()), error: Some(said.now().into()), en: said.beside().map(str::to_string), refreshed_token: false }
    }
}

fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn cache() -> &'static Mutex<HashMap<String, (Instant, Limits)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Limits)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
/// (a connection that does not come about is told from an answer that does not: only the second may have used a token)
pub(crate) fn http(timeout_s: u64) -> Result<reqwest::Client> { Ok(reqwest::Client::builder().connect_timeout(Duration::from_secs(timeout_s.min(8))).timeout(Duration::from_secs(timeout_s)).build()?) }

/// A sign-in file as `freshest_login_file` gives it — a copy a workspace wrote, or a stored one that once came from a
/// workspace: parsed within the value budget of a sign-in (`bounded_json`, `LOGIN_JSON_NODES_MAX`), as accounts.rs
/// parses it.
fn login_json(raw: &str) -> Result<Value> {
    crate::agentd::bounded_json(raw.as_bytes(), crate::accounts::LOGIN_JSON_NODES_MAX).map_err(|e| anyhow!(said!("the sign-in file is not understood: {e}")))
}

/// JWT payload without signature verification — for the `exp` of the ChatGPT
/// access token.
fn jwt_payload(jwt: &str) -> Value {
    let Some(part) = jwt.split('.').nth(1) else { return Value::Null };
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = Vec::with_capacity(part.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in part.bytes() {
        let Some(v) = T.iter().position(|t| *t == c) else { continue };
        buf = (buf << 6) | v as u32; bits += 6;
        if bits >= 8 { bits -= 8; out.push((buf >> bits) as u8 & 0xff); }
    }
    // the token comes from the sign-in file: within the same budget
    crate::agentd::bounded_json(&out, crate::accounts::LOGIN_JSON_NODES_MAX).unwrap_or(Value::Null)
}

/// Human-readable plan name from technical labels: `default_claude_max_5x` → "Max 5x", `claude_pro` → "Pro", `plus` → "Plus".
pub fn plan_label(raw: &str) -> String {
    let s = raw.trim().trim_start_matches("default_").trim_start_matches("claude_").replace(['_', '-'], " ");
    if s.is_empty() { return String::new() }
    let mut out = String::new();
    for (i, w) in s.split_whitespace().enumerate() {
        if i > 0 { out.push(' '); }
        let mut cs = w.chars();
        match cs.next() { Some(f) => { out.extend(f.to_uppercase()); out.push_str(cs.as_str()); } None => {} }
    }
    out
}

/// Windows from the Anthropic `/api/oauth/usage` answer: every object with `utilization` is a window; the name is the
/// key (five_hour, seven_day, seven_day_opus, seven_day_sonnet…), `resets_at` as is, the window length by name.
pub fn claude_windows(body: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    let Some(obj) = body.as_object() else { return out };
    let order = ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"];
    // `extra_usage` (paid usage beyond the plan) is not a limit window: it
    // goes into credits
    let mut keys: Vec<&String> = obj.keys().filter(|k| !k.starts_with("extra") && obj[*k].get("utilization").is_some()).collect();
    keys.sort_by_key(|k| order.iter().position(|o| o == k).unwrap_or(99));
    for k in keys {
        let w = &obj[k];
        let used = w.get("utilization").and_then(|u| u.as_f64()).unwrap_or(0.0);
        let mins = if k.starts_with("five_hour") { Some(300) } else if k.starts_with("seven_day") { Some(7 * 24 * 60) } else { None };
        out.push(Window { id: k.clone(), used_pct: (used * 100.0).round() / 100.0, resets_at: w.get("resets_at").and_then(|r| r.as_str()).map(str::to_string), window_mins: mins, label: None });
    }
    out
}

/// Windows from the ChatGPT `backend-api/wham/usage` answer: `rate_limit.primary_window` / `secondary_window` with
/// used_percent, limit_window_seconds and reset_at (unix); windows with other names are picked up too. Then the limits of
/// their own: every entry of
/// `additional_rate_limits` — a model's own allowance, named by its `limit_name` (an array in this answer, an object keyed
/// by the name in the event form; at most 8) — and `code_review_rate_limits`: windows `<name>:primary`, … with
/// the name as `label`.
pub fn codex_windows(body: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    if let Some(rl) = body.get("rate_limit") { out.extend(codex_limit_windows(rl, None)); }
    let field = |names: &[&str]| names.iter().find_map(|n| body.get(*n).filter(|v| !v.is_null()));
    let entries: Vec<(String, &Value)> = match field(&["additional_rate_limits", "additionalRateLimits"]) {
        Some(Value::Array(a)) => a.iter().filter_map(|e| Some((["limit_name", "limitName", "name"].iter().find_map(|k| e.get(*k).and_then(Value::as_str))?.to_string(), e))).collect(),
        Some(Value::Object(m)) => m.iter().map(|(k, e)| (k.clone(), e)).collect(),
        _ => Vec::new(),
    };
    for (name, e) in entries.into_iter().filter(|(n, _)| codex_limit_name_ok(n)).take(8) {
        let rl = e.get("rate_limit").or_else(|| e.get("rateLimit")).unwrap_or(e);
        out.extend(codex_limit_windows(rl, Some(name.trim())));
    }
    if let Some(rl) = field(&["code_review_rate_limits", "code_review_rate_limit", "codeReviewRateLimits"]) { out.extend(codex_limit_windows(rl, Some(t!("Code review")))); }
    out
}

/// A limit name from the provider is shown and becomes part of a window id: short, without control characters.
fn codex_limit_name_ok(name: &str) -> bool { let n = name.trim(); !n.is_empty() && n.chars().count() <= 128 && !n.chars().any(char::is_control) }

/// The windows of one Codex rate limit (`primary_window` / `secondary_window` in the usage answer, `primary` / `secondary`
/// in the event form), in snake or camel case; `named` — a limit of its own, whose windows carry its name.
fn codex_limit_windows(rl: &Value, named: Option<&str>) -> Vec<Window> {
    let Some(rl) = rl.as_object() else { return Vec::new() };
    let num = |w: &Value, names: &[&str]| names.iter().find_map(|n| w.get(*n).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))));
    let used_of = |w: &Value| num(w, &["used_percent", "usedPercent"]);
    let mut keys: Vec<&String> = rl.keys().filter(|k| rl[*k].is_object() && used_of(&rl[*k]).is_some()).collect();
    keys.sort_by_key(|k| ["primary_window", "primary", "secondary_window", "secondary"].iter().position(|o| o == k).unwrap_or(99));
    let mut out = Vec::new();
    for k in keys {
        let w = &rl[k];
        let mins = num(w, &["limit_window_seconds", "limitWindowSeconds"]).map(|s| s as u64 / 60).or_else(|| num(w, &["window_minutes", "windowMinutes"]).map(|m| m as u64));
        let reset = num(w, &["reset_at", "resetAt"]).filter(|t| *t > 0.0).map(|t| rfc3339_utc(t as u64))
            .or_else(|| num(w, &["reset_after_seconds", "resetAfterSeconds"]).filter(|s| *s >= 0.0).map(|s| rfc3339_utc(now_secs() + s as u64)));
        let base = k.trim_end_matches("_window");
        let id = match named { Some(n) => format!("{n}:{base}"), None => base.to_string() };
        out.push(Window { id, used_pct: used_of(w).unwrap_or(0.0), resets_at: reset, window_mins: mins, label: named.map(str::to_string) });
    }
    out
}

/// Windows from the normalized quota of a sign-in of the LLM proxy (`POST /v0/management/quota/fetch`, written in
/// camel case: `subscription.plan` / `tierName`,
/// `groups[].displayName`, `buckets[].window` / `remainingFraction` / `resetTime`). The snake and Pascal spellings the proxy
/// itself also reads are taken too. A bucket without a numeric remaining share is skipped, as the proxy skips it.
pub fn gate_windows(body: &Value) -> (Option<String>, Vec<Window>) {
    let get = |v: &Value, names: &[&str]| names.iter().find_map(|n| v.get(*n).filter(|x| !x.is_null()).cloned()).unwrap_or(Value::Null);
    let text = |v: Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let sub = get(body, &["subscription", "Subscription"]);
    let plan = text(get(&sub, &["plan", "Plan"])).or_else(|| text(get(&sub, &["tierName", "tier_name", "TierName"])));
    let mut out = Vec::new();
    if let Some(groups) = get(body, &["groups", "Groups"]).as_array() {
        for g in groups {
            let gname = text(get(g, &["displayName", "display_name", "DisplayName", "name", "Name"])).unwrap_or_default();
            let Some(buckets) = get(g, &["buckets", "Buckets"]).as_array().cloned() else { continue };
            for b in &buckets {
                let rem = get(b, &["remainingFraction", "remaining_fraction", "RemainingFraction"]);
                let Some(remaining) = rem.as_f64().or_else(|| rem.as_str().and_then(|s| s.trim().parse::<f64>().ok())).filter(|f| f.is_finite()) else { continue };
                let window = text(get(b, &["window", "Window"])).unwrap_or_default();
                // a reset time as RFC 3339, or unix seconds (or milliseconds) — a plugin's free string otherwise, and
                // then it is not a time the page could count from
                let reset = text(get(b, &["resetTime", "reset_time", "ResetTime"])).and_then(|r| match r.parse::<u64>() {
                    Ok(n) => Some(rfc3339_utc(if n >= 100_000_000_000 { n / 1000 } else { n })),
                    Err(_) => crate::failover::parse_rfc3339(&r).map(rfc3339_utc),
                });
                // the names are a plugin's: no control characters, a bounded length, and — the page keys its rows by the
                // id — never the same id twice in one answer
                let name = if window.is_empty() { gname.clone() } else if gname.is_empty() { window.clone() } else { format!("{gname} · {window}") };
                let name: String = name.chars().filter(|c| !c.is_control()).take(GATE_WINDOW_NAME_MAX).collect();
                let name = if name.trim().is_empty() { t!("quota").to_string() } else { name.trim().to_string() };
                let same = out.iter().filter(|w: &&Window| w.id == name || w.id.strip_prefix(name.as_str()).is_some_and(|rest| rest.starts_with(" #"))).count();
                let id = if same == 0 { name } else { format!("{name} #{}", same + 1) };
                out.push(Window { id, used_pct: ((1.0 - remaining).clamp(0.0, 1.0) * 10000.0).round() / 100.0, resets_at: reset, window_mins: None, label: None });
                if out.len() >= GATE_WINDOWS_MAX { return (plan, out) }
            }
        }
    }
    (plan, out)
}
/// How many windows of one sign-in of a proxy the page is given, and how long a window's name may be (both are a quota
/// plugin's to choose).
const GATE_WINDOWS_MAX: usize = 12;
const GATE_WINDOW_NAME_MAX: usize = 80;

/// The first `agy` that tells its quotas (`agy usage --json`). An older one is not run with the word: it could take it for a request to a model.
const AGY_USAGE_SINCE: [u32; 3] = [1, 5, 22];
/// The version in what `agy --version` prints: the first three numbers with dots between them.
fn agy_version(out: &str) -> Option<[u32; 3]> {
    out.split(|c: char| !c.is_ascii_digit() && c != '.').find_map(|w| { let mut n = w.trim_matches('.').split('.').map(|x| x.parse::<u32>().ok()); Some([n.next()??, n.next()??, n.next()??]) })
}
/// How long a window of a quota is, by its word: `5h`, `7d`, `90m`, `daily`, `weekly`, `PT5H`…; None — a word of another kind.
fn window_minutes(word: &str) -> Option<u64> {
    let w = word.trim().to_ascii_lowercase().replace([' ', '-', '_'], "");
    match w.as_str() { "hourly" | "hour" => return Some(60), "daily" | "day" => return Some(1440), "weekly" | "week" => return Some(10080), "fivehour" | "fivehours" => return Some(300), _ => {} }
    let w = w.trim_start_matches('p').trim_start_matches('t');
    let at = w.find(|c: char| !c.is_ascii_digit())?;
    let n: u64 = w[..at].parse().ok().filter(|n| (1..=100_000).contains(n))?;
    match &w[at..] { "m" | "min" | "mins" | "minute" | "minutes" => Some(n), "h" | "hour" | "hours" => Some(n * 60), "d" | "day" | "days" => Some(n * 1440), "w" | "week" | "weeks" => Some(n * 10080), "s" | "sec" | "seconds" => Some(n / 60).filter(|m| *m > 0), _ => None }
}
/// Windows from the answer of `agy usage --json`: `command.data.groups[].buckets[]`, each `{id, name, window, remaining_fraction?, remaining_amount?, reset_time?}`. The
/// shape is known from the issues of others, not from Google, so every field may be missing: a bucket without its remaining share is skipped, a reset in 1970 is none. A
/// window is called by its group (which models it is of) and its length; by its own name too where that does not tell it from its neighbour, or its length is not
/// understood. The words are the workspace's: bounded, without control characters, no id twice — the page keys its rows by them. None — no such answer.
pub fn agy_windows(out: &str) -> Option<Vec<Window>> {
    let (from, to) = (out.find('{')?, out.rfind('}')?);
    let body = crate::agentd::bounded_json(out.get(from..=to)?.as_bytes(), AGY_USAGE_NODES_MAX).ok()?;
    let groups = ["/command/data/groups", "/data/groups", "/groups"].iter().find_map(|p| body.pointer(p)?.as_array())?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(|s| s.chars().filter(|c| !c.is_control()).take(GATE_WINDOW_NAME_MAX).collect::<String>().trim().to_string()).filter(|s| !s.is_empty());
    let mut rows: Vec<(Option<String>, Option<String>, Window)> = Vec::new();
    for (g, b) in groups.iter().flat_map(|g| g.get("buckets").and_then(Value::as_array).into_iter().flatten().map(move |b| (g, b))) {
        let share = b.get("remaining_fraction").and_then(|r| r.as_f64().or_else(|| r.as_str()?.trim().parse().ok())).filter(|f| f.is_finite());
        let Some(share) = share else { continue };
        let mins = text(b, "window").or_else(|| text(b, "name")).as_deref().and_then(window_minutes);
        let resets_at = b.get("reset_time").and_then(Value::as_str).and_then(crate::failover::parse_rfc3339).filter(|t| *t > 0).map(rfc3339_utc);
        let own = text(b, "name").or_else(|| text(b, "window")).or_else(|| text(b, "id"));
        rows.push((text(g, "name"), own, Window { id: format!("agy:{}", rows.len()), used_pct: ((1.0 - share).clamp(0.0, 1.0) * 10000.0).round() / 100.0, resets_at, window_mins: mins, label: None }));
        if rows.len() >= GATE_WINDOWS_MAX { break }
    }
    let same: Vec<bool> = rows.iter().map(|(g, _, w)| rows.iter().filter(|(g2, _, w2)| g == g2 && w.window_mins == w2.window_mins).count() > 1).collect();
    Some(rows.into_iter().zip(same).map(|((group, own, mut w), same)| {
        w.label = match (group, own) { (Some(g), Some(o)) if same || w.window_mins.is_none() => Some(format!("{g} · {o}")), (Some(g), _) => Some(g), (None, o) => o };
        w
    }).collect())
}
/// The values an answer of `agy usage` may have at most: an answer larger than that is none of its.
const AGY_USAGE_NODES_MAX: usize = 2_000;

/// Windows from the passive quota observation of a sign-in of the LLM proxy (`quota` of an `auth-files`
/// entry): the rate-limit headers the provider sent on the last real request through it, by
/// header name, for Claude and Codex sign-ins only — Claude's `Anthropic-Ratelimit-Unified-5h-Utilization` (a share,
/// 0…1) with `-5h-Reset` (unix seconds) and the same for `7d`; Codex's `X-Codex-Primary-Used-Percent` (0…100),
/// `-Window-Minutes`, `-Reset-At` (unix) or `-Reset-After-Seconds` (counted from `observed_at`), the same for `Secondary`.
/// The picture is as old as that request: used only where the proxy has no quota provider for the sign-in.
pub fn signal_windows(provider: &str, quota: &Value) -> Vec<Window> {
    let Some(signals) = quota.get("signals").and_then(Value::as_object) else { return Vec::new() };
    let sig = |name: &str| signals.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
    let num = |name: &str| sig(name).and_then(|v| v.parse::<f64>().ok()).filter(|f| f.is_finite() && *f >= 0.0);
    let observed = quota.get("observed_at").and_then(Value::as_str).and_then(crate::failover::parse_rfc3339);
    let mut out = Vec::new();
    match provider.to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => for (win, id, mins) in [("5h", "five_hour", 300), ("7d", "seven_day", 10080)] {
            let Some(u) = num(&format!("anthropic-ratelimit-unified-{win}-utilization")) else { continue };
            let reset = sig(&format!("anthropic-ratelimit-unified-{win}-reset")).map(|r| r.parse::<f64>().map(|t| rfc3339_utc(t as u64)).unwrap_or_else(|_| r.to_string()));
            out.push(Window { id: id.into(), used_pct: (u.min(1.0) * 10000.0).round() / 100.0, resets_at: reset, window_mins: Some(mins), label: None });
        },
        "codex" | "openai" => for w in ["primary", "secondary"] {
            let Some(used) = num(&format!("x-codex-{w}-used-percent")) else { continue };
            let reset = num(&format!("x-codex-{w}-reset-at")).filter(|t| *t > 0.0).map(|t| rfc3339_utc(t as u64))
                .or_else(|| Some(rfc3339_utc(observed? + num(&format!("x-codex-{w}-reset-after-seconds"))? as u64)));
            out.push(Window { id: w.into(), used_pct: used.min(100.0), resets_at: reset, window_mins: num(&format!("x-codex-{w}-window-minutes")).map(|m| m as u64), label: None });
        },
        _ => {}
    }
    out
}

impl Service {
    /// Limits of all subscriptions in parallel (60 s cache, `refresh` —
    /// anew).
    pub async fn all_limits(&self, refresh: bool) -> Vec<Limits> {
        let accs: Vec<Account> = self.accounts().unwrap_or_default().into_iter().filter(|a| a.kind == "subscription").collect();
        let mut set = tokio::task::JoinSet::new();
        for a in accs { let me = self.clone(); set.spawn(async move { me.account_limits(&a.id, refresh).await }); }
        let mut out = Vec::new();
        while let Some(r) = set.join_next().await { if let Ok(l) = r { out.push(l); } }
        out.sort_by(|a, b| a.account.cmp(&b.account));
        out
    }

    pub async fn account_limits(&self, id: &str, refresh: bool) -> Limits {
        if !refresh { if let Some((t, l)) = cache().lock().unwrap().get(id) { if t.elapsed() < TTL { return l.clone(); } } }
        // a reading that finishes after a renewal of the account (`forget_account`) is not kept: it may have read the
        // sign-in the renewal replaced
        let renewals = renewal_count(id);
        let a = match self.account(id) { Ok(a) => a, Err(e) => return Limits::err(id, "", e) };
        let r = match a.provider.as_str() {
            "claude" | "anthropic" => self.claude_limits(&a, refresh).await,
            "codex" | "openai" => self.codex_limits(&a, refresh).await,
            "antigravity" => self.agy_limits(&a).await,
            p => Err(anyhow!(said!("limits are not supported for the provider {p}"))),
        };
        let l = match r { Ok(l) => l, Err(e) => Limits::err(&a.id, &a.provider, e) };
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        if renewal_count(id) == renewals { c.insert(id.to_string(), (Instant::now(), l.clone())); }
        l
    }

    // ---- Antigravity: check that the sign-in is valid (`agy models` under the account HOME in the workspace where the account is
    // unpacked; if nowhere — unpack into the workspace it was imported from) and refresh the list of native models; its quotas — by `agy
    // usage` there, where agy is new enough: without an answer the account has no windows, as before ----
    async fn agy_limits(&self, a: &Account) -> Result<Limits> {
        let dir = format!("{}/{}", crate::accounts::WS_DIR, a.id);
        // only a workspace the account was handed to is asked: any other could answer for it
        let mut inst: Option<String> = None;
        for i in self.handed_instances(&a.id).await { if self.agy_home_stamp(&i, &dir).await > 0 { inst = Some(i); break } }
        let inst = match inst {
            Some(i) => i,
            None => {
                let project = a.imported_from.clone().filter(|p| !p.is_empty()).ok_or_else(|| anyhow!(said!("there is no running workspace with this account")))?;
                self.account_session_env(&project, &a.id).await?;
                self.workspace_instance(&project).await
            }
        };
        let models = self.agy_signed_in(&inst, &dir).await.ok_or_else(|| anyhow!(said!("the Antigravity sign-in does not work (agy shows no models) — sign in again")))?;
        if models != a.models { let m = models.clone(); let _ = self.account_change(&a.id, |x| { x.models = m; true }); }
        let windows = self.agy_usage(&inst, &dir).await.unwrap_or_else(|why| { tracing::debug!("account {}: agy quotas: {why}", a.id); Vec::new() });
        Ok(Limits { account: a.id.clone(), provider: a.provider.clone(), plan: Some(t!("models: {}", models.len())), windows, credits: None, fetched_at: rfc3339_utc(now_secs()), error: None, en: None, refreshed_token: false })
    }

    /// The quotas of the sign-in under home directory `home` in workspace `inst`, as its agy tells them; else why not, in a word (never what it printed). The variables of
    /// the project's gate are off, as for a chat of the account; a CLI that finds itself signed out prints a link, and opens no browser (`SSH_CONNECTION`).
    async fn agy_usage(&self, inst: &str, home: &str) -> std::result::Result<Vec<Window>, &'static str> {
        let run = |time: u32, args: &'static str| async move {
            let line = format!("env -u GEMINI_BASE_URL -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL HOME={home} AGY_CLI_DISABLE_AUTO_UPDATE=true SSH_CONNECTION='127.0.0.1 0 127.0.0.1 0' timeout -k 5 {time} agy {args} </dev/null 2>/dev/null | head -c 262144");
            self.incus.exec(inst, &["su", "-", "coder", "-c", &line]).await.ok()
        };
        let version = run(10, "--version").await.as_deref().and_then(agy_version).ok_or("no version named")?;
        if version < AGY_USAGE_SINCE { return Err("older than 1.5.22") }
        agy_windows(&run(25, "usage --json").await.ok_or("no answer")?).ok_or("not the answer expected")
    }

    // ---- Claude: .credentials.json (claudeAiOauth.accessToken / refreshToken / expiresAt in ms)
    // ----
    async fn claude_limits(&self, a: &Account, force: bool) -> Result<Limits> {
        let raw = self.freshest_login_file(a, ".credentials.json").await?;
        let creds = login_json(&raw)?;
        let mut access = Grant::Claude.access(&creds).unwrap_or_default();
        let mut refreshed = false;
        if let Some(r) = self.login_read(a, Grant::Claude, &raw, &creds, force).await? { access = r.0; refreshed = true; }
        let http = http(20)?;
        let usage_url = self.provider_url(ANTHROPIC_USAGE_URL);
        let call = |tok: String| { let http = http.clone(); let url = usage_url.clone(); async move {
            let r = http.get(url).bearer_auth(&tok).header("anthropic-beta", "oauth-2025-04-20").header("User-Agent", "claude-code/2.1.284").send().await?;
            let st = r.status().as_u16(); let body: Value = r.json().await.unwrap_or(Value::Null); Ok::<_, anyhow::Error>((st, body)) } };
        let (mut st, mut body) = call(access.clone()).await?;
        if st == 401 && !refreshed { self.signin_refused(&a.id, &access); (access, _) = self.login_refresh(a, Grant::Claude, &raw, force).await?; refreshed = true; (st, body) = call(access.clone()).await?; }
        if st != 200 { bail!("usage: HTTP {st} {}", body.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("")); }
        self.login_works(a);
        let windows = claude_windows(&body);
        // the plan comes from the organization profile; without it the limits
        // are shown anyway
        let plan = match http.get(self.provider_url(ANTHROPIC_PROFILE_URL)).bearer_auth(&access).header("anthropic-beta", "oauth-2025-04-20").header("User-Agent", "claude-code/2.1.284").send().await {
            Ok(r) if r.status().is_success() => {
                let p: Value = r.json().await.unwrap_or(Value::Null);
                let org = p.get("organization").cloned().unwrap_or(Value::Null);
                org.get("rate_limit_tier").and_then(|t| t.as_str()).or_else(|| org.get("organization_type").and_then(|t| t.as_str())).or_else(|| org.get("billing_type").and_then(|t| t.as_str())).map(plan_label).filter(|s| !s.is_empty())
            }
            _ => None,
        };
        let credits = body.get("extra_usage").cloned().filter(|e| e.is_object() && e.get("is_enabled").and_then(|b| b.as_bool()) == Some(true));
        Ok(Limits { account: a.id.clone(), provider: a.provider.clone(), plan, windows, credits, fetched_at: rfc3339_utc(now_secs()), error: None, en: None, refreshed_token: refreshed })
    }

    // ---- ChatGPT (Codex): auth.json (tokens.access_token / refresh_token / id_token / account_id) ----
    async fn codex_limits(&self, a: &Account, force: bool) -> Result<Limits> {
        let raw = self.freshest_login_file(a, "auth.json").await?;
        let mut auth = login_json(&raw)?;
        let mut access = Grant::Codex.access(&auth).unwrap_or_default();
        let mut refreshed = false;
        if let Some(r) = self.login_read(a, Grant::Codex, &raw, &auth, force).await? { (access, auth) = r; refreshed = true; }
        let account_id = auth.pointer("/tokens/account_id").and_then(|s| s.as_str()).map(str::to_string)
            .or_else(|| auth.pointer("/tokens/id_token").and_then(|s| s.as_str()).and_then(|t| codex_id_claims(t).1));
        let http = http(20)?;
        let usage_url = self.provider_url(CHATGPT_USAGE_URL);
        let call = |tok: String, acc: Option<String>| { let http = http.clone(); let url = usage_url.clone(); async move {
            let mut req = http.get(url).bearer_auth(&tok).header("User-Agent", "codex_cli_rs/0.156.1").header("originator", "codex_cli_rs").header("Accept", "application/json");
            if let Some(acc) = acc { req = req.header("ChatGPT-Account-Id", acc); }
            let r = req.send().await?; let st = r.status().as_u16(); let body: Value = r.json().await.unwrap_or(Value::Null); Ok::<_, anyhow::Error>((st, body)) } };
        let (mut st, mut body) = call(access.clone(), account_id.clone()).await?;
        if st == 401 && !refreshed { self.signin_refused(&a.id, &access); (access, auth) = self.login_refresh(a, Grant::Codex, &raw, force).await?; refreshed = true; (st, body) = call(access.clone(), account_id.clone()).await?; }
        if st != 200 { bail!("usage: HTTP {st} {}", body.pointer("/detail").and_then(|m| m.as_str()).or_else(|| body.pointer("/error/message").and_then(|m| m.as_str())).unwrap_or("")); }
        self.login_works(a);
        let windows = codex_windows(&body);
        let plan = body.get("plan_type").and_then(|p| p.as_str()).map(plan_label)
            .or_else(|| auth.pointer("/tokens/id_token").and_then(|s| s.as_str()).and_then(|t| codex_id_claims(t).2).map(|p| plan_label(&p)));
        let credits = body.get("credits").cloned().filter(|c| c.is_object());
        Ok(Limits { account: a.id.clone(), provider: a.provider.clone(), plan, windows, credits, fetched_at: rfc3339_utc(now_secs()), error: None, en: None, refreshed_token: refreshed })
    }

    /// What a reading of the limits begins with: a fresh access token and its file when the one of `raw` is over. The owner's reading
    /// (`force`) also tries again a sign-in marked as dead whose access token still works — refused again, that one is read on with.
    async fn login_read(&self, a: &Account, g: Grant, raw: &str, file: &Value, force: bool) -> Result<Option<(String, Value)>> {
        let works = g.valid_access(file, now_secs()).is_some();
        let marked = force && a.needs_login.as_ref().is_some_and(|n| n.token.is_some() && n.token == g.refresh_token(file).map(|t| token_mark(&t)));
        if works && !marked { return Ok(None) }
        match self.login_refresh(a, g, raw, force).await { Ok(r) => Ok(Some(r)), Err(_) if works => Ok(None), Err(e) => Err(e) }
    }

    /// A fresh access token of account `a`, whose sign-in file `seen` (as the caller read it) is expired or was refused, and the file
    /// it comes from. Refresh tokens are single-use, and the core is not their only holder:
    /// - one refresh per account at a time (`refresh_lock`), and a hand-out of the account to a workspace (signins.rs
    ///   `signin_given`) reads the stored file under the same lock; inside it the stored file is read again — another task
    ///   may have refreshed it meanwhile;
    /// - an account handed to one running workspace is refreshed by the engine there, not by the core, while there is a
    ///   living copy; one that several hold — by the core for all of them, at its look of the minute; either — by the core
    ///   at the owner's word (`force`, signins.rs), and the workspaces are given it at once. The caller has taken the
    ///   living copy from there already (`freshest_login_file`); if that one is expired too, the engine refreshes it at
    ///   its next turn. When it cannot be known whether a running workspace holds it (the map of handed accounts or the
    ///   list of instances cannot be read), the core does not refresh either;
    /// - the rotated file is stored (the previous one kept, `keep_replaced`) before its token is used; a store that
    ///   fails is an error. It is stored, and a mark is set, only while the stored file is still the one refreshed
    ///   (`while_login_file_is`): a renewal meanwhile (`account_renew`) is never undone;
    /// - a refresh that got no answer, or a 5xx (the origin may have used the token), is not repeated: the account is
    ///   marked `login_unknown`, and the core does not refresh it by itself until a reading succeeds — only the owner's
    ///   forced reading (`force`) tries again. One that never reached the provider (no connection) marks nothing; after
    ///   a 429 refreshes pause for the time the provider names (or 5 minutes);
    /// - a refresh token the provider says is dead (`refresh_refusal`) marks the account `needs_login`; the core tries
    ///   no refresh by itself until a new sign-in renews it — the owner's forced reading tries once more, and a success
    ///   clears the mark. A Claude refresh refused for its scope (`invalid_scope`) is sent once more without one.
    ///
    /// It goes on apart from the request it is made for: a page that closes in the middle would drop the answer, and with it the only
    /// refresh token that works.
    async fn login_refresh(&self, a: &Account, g: Grant, seen: &str, force: bool) -> Result<(String, Value)> {
        let (me, a, seen) = (self.clone(), a.clone(), seen.to_string());
        tokio::spawn(async move { me.login_refreshed(&a, g, &seen, force).await }).await.map_err(|e| anyhow!(said!("renewing the {} sign-in: {e}", g.title())))?
    }
    async fn login_refreshed(&self, a: &Account, g: Grant, seen: &str, force: bool) -> Result<(String, Value)> {
        let lock = refresh_lock(&self.cfg.state_dir, &a.id);
        let one = lock.lock().await;
        // under the lock a hand-out takes too: a hand-out that went first is seen here
        match self.handed_instances_known(&a.id).await {
            Ok(held) if !held.is_empty() && force => { drop(one); return self.signin_now(&a.id, g, seen).await }
            Ok(held) if held.len() > 1 => bail!(MSG_SHARED),
            Ok(held) if !held.is_empty() => bail!(MSG_HANDED),
            Ok(_) => {}
            Err(e) => { tracing::warn!("account {}: {MSG_HANDED_UNKNOWN}: {e:#}", a.id); bail!(MSG_HANDED_UNKNOWN) }
        }
        match self.login_renew(a, g, seen, force, false).await {
            Ok(r) => Ok(r),
            Err(NotRenewed::Refused(why, stored)) => Err(self.refused(a, g, &stored, why)),
            Err(NotRenewed::Other(e)) => Err(e),
        }
    }

    /// The refresh itself (`login_refresh`), by whoever holds the account's lock. `shared` — running workspaces hold the sign-in and are given
    /// the new file next (signins.rs): should the store not take it, it is not lost with that, for they have it. A dead token is said
    /// and not marked: whether it is dead, or an engine was a moment faster, is the caller's to find out.
    pub(crate) async fn login_renew(&self, a: &Account, g: Grant, seen: &str, force: bool, shared: bool) -> std::result::Result<(String, Value), NotRenewed> {
        let scope = format!("account:{}", a.id);
        let key = format!("file:{}", g.file());
        let stored = self.login_stored(a, g.file())?;
        let file = login_json(&stored)?;
        let now = now_secs();
        if stored != seen { if let Some(at) = g.valid_access(&file, now) { return Ok((at, file)) } }
        // the marks as they are now: another task may have set them while this one waited
        let (a, before) = (self.account(&a.id)?, file);
        if let Some(n) = &a.needs_login { if !force { return Err(NotRenewed::from(anyhow!(n.said()))) } }
        if a.login_unknown.is_some() && !force { return Err(NotRenewed::from(anyhow!(MSG_UNKNOWN))) }
        let Some(refresh) = g.refresh_token(&before) else { return Err(NotRenewed::Refused(RefreshRefusal::Expired, stored)) };
        let fresh = match self.login_exchange(&a.id, g, &before, &refresh).await {
            Ok(f) => f,
            Err(NoToken::Refused(why)) => return Err(NotRenewed::Refused(why, stored)),
            Err(NoToken::Unknown(why)) => return Err(NotRenewed::Other(self.unknown(&a, g, &stored, why))),
            Err(NoToken::Other(e)) => return Err(NotRenewed::Other(e)),
        };
        let (new, access) = (fresh.file.to_string(), g.access(&fresh.file).unwrap_or_default());
        // stored only over the file refreshed: after a renewal meanwhile, the rotated token of the sign-in it replaced
        // is dropped and the renewal stays
        let put = self.while_login_file_is(&a.id, g.file(), &stored, || {
            if let Err(e) = self.keep_replaced(&scope, g.file(), &stored) { tracing::warn!("account {}: the former copy of {} was not saved: {e:#}", a.id, g.file()); }
            self.store.put_secret(&scope, &key, &new).map_err(|e| anyhow!(said!("a new {} token was received but not saved ({e:#}) — the former one no longer works, sign in again", g.title())))
        });
        // the refresh token of a copy a workspace wrote may be a stranger's, planted beside an access token of ours: it goes no further
        if self.signin_stranger(&a, g, &before, &fresh).await {
            if matches!(put, Ok(Some(()))) { self.signin_undone(&a, g, &stored, &new); }
            return Err(anyhow!(MSG_STRANGER).into())
        }
        let file = fresh.file;
        match put {
            Ok(Some(())) => {}
            Ok(None) => return Err(anyhow!(MSG_RENEWED).into()),
            // the workspaces get it all the same, and the store takes it from them at the next look
            Err(e) if shared => {
                tracing::error!("account {}: the sign-in was renewed, but the storage did not take it: {e:#} — placing it in the workspaces", a.id);
                let _ = self.store.event("account", &a.id, &t!("the sign-in “{}” was renewed but not written to the storage — it was placed in the workspaces, the write will be repeated", a.label));
                return Ok((access, file));
            }
            Err(e) => return Err(e.into()),
        }
        refresh_unpause(&self.cfg.state_dir, &a.id);
        let _ = self.account_change(&a.id, |x| x.login_unknown.take().is_some() | x.needs_login.take().is_some());
        let _ = self.store.event("account", &a.id, &t!("the token of the {} subscription “{}” was renewed", g.title(), a.label));
        Ok((access, file))
    }

    /// The refresh token of the sign-in file `file` given to the provider for new ones; the file with them. Nothing is stored or marked:
    /// from here on only the answer holds a working token, and it is the caller's to keep.
    pub(crate) async fn login_exchange(&self, id: &str, g: Grant, file: &Value, refresh: &str) -> std::result::Result<Fresh, NoToken> {
        let now = now_secs();
        let paused = |until: u64| NoToken::Other(anyhow!(said!("renewing the {} sign-in is paused until {} — the provider asked to wait (HTTP 429)", g.title(), rfc3339_utc(until))));
        if let Some(until) = refresh_paused_until(&self.cfg.state_dir, id, now) { return Err(paused(until)) }
        // a store that takes nothing (a full disk) is found out before the token is used, not after
        self.store.put_kv(RENEWING_KEY, &json!(rfc3339_utc(now))).map_err(|e| NoToken::Other(anyhow!(said!("the storage does not take the write ({e:#}) — the {} sign-in is not renewed", g.title()))))?;
        let mut with_scope = true;
        let text = loop {
            let sent = http(20).map_err(NoToken::Other)?.post(self.provider_url(g.token_url())).json(&g.refresh_body(file, refresh, with_scope)).header("Accept", "application/json").send().await;
            let resp = match sent {
                Ok(r) => r,
                // the request never reached the provider: its token is untouched, nothing to mark
                Err(e) if e.is_connect() => return Err(NoToken::Other(anyhow!(said!("the renewal of the {} sign-in was not sent — no connection to the provider ({e})", g.title())))),
                Err(e) => return Err(NoToken::Unknown(said!("the renewal of the {} sign-in got no answer ({e})", g.title()).into())),
            };
            let st = resp.status().as_u16();
            let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
            let text = match resp.text().await {
                Ok(t) => t,
                Err(e) if st == 200 || st >= 500 => return Err(NoToken::Unknown(said!("the answer to the renewal of the {} sign-in was not read to the end ({e})", g.title()).into())),
                Err(e) => return Err(NoToken::Other(anyhow!(said!("renewing the {} sign-in: HTTP {st}, the answer was not read to the end ({e})", g.title())))),
            };
            if st == 429 { return Err(paused(refresh_pause(&self.cfg.state_dir, id, now, retry_after))) }
            if st >= 500 { return Err(NoToken::Unknown(said!("renewing the {} sign-in: HTTP {st} — the provider may have taken the token", g.title()).into())) }
            if st != 200 {
                match refresh_refusal(st, &text) {
                    RefreshAnswer::Refused(why) => return Err(NoToken::Refused(why)),
                    RefreshAnswer::InvalidScope if g == Grant::Claude && with_scope => { with_scope = false; continue }
                    _ => return Err(NoToken::Other(anyhow!(said!("renewing the {} sign-in: HTTP {st} {}", g.title(), short_error(&text))))),
                }
            }
            break text;
        };
        let Ok(tok) = serde_json::from_str::<Value>(&text) else { return Err(NoToken::Unknown(said!("the answer to the renewal of the {} sign-in is not JSON", g.title()).into())) };
        let Some(access) = tok.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return Err(NoToken::Unknown(said!("the answer to the renewal of the {} sign-in has no access_token", g.title()).into())) };
        let mut new = file.clone();
        g.apply(&mut new, &tok, access, now);
        let who = match g {
            Grant::Claude => crate::accounts::claude_identity_of_answers(&tok, None).0.map(|i| crate::signins::who(&i)).unwrap_or_default(),
            Grant::Codex => crate::accounts::codex_access_claims(access),
        };
        Ok(Fresh { file: new, who })
    }

    /// The provider says the refresh token of `stored` is dead: the account is marked `needs_login` — unless a renewal
    /// replaced the stored file meanwhile. The error to answer with.
    pub(crate) fn refused(&self, a: &Account, g: Grant, stored: &str, why: RefreshRefusal) -> anyhow::Error {
        let token = login_json(stored).ok().and_then(|v| g.refresh_token(&v)).map(|t| token_mark(&t));
        match self.while_login_file_is(&a.id, g.file(), stored, || self.mark_needs_login(a, why, token)) {
            Ok(Some(())) => anyhow!(why.said()),
            Ok(None) => anyhow!(MSG_RENEWED),
            Err(e) => e,
        }
    }

    /// Whether the provider used the refresh token of `stored` is unknown: the account is marked `login_unknown` —
    /// unless a renewal replaced the stored file meanwhile. The error to answer with, `why` after `MSG_UNKNOWN`.
    fn unknown(&self, a: &Account, g: Grant, stored: &str, why: String) -> anyhow::Error {
        match self.while_login_file_is(&a.id, g.file(), stored, || { self.mark_login_unknown(a); Ok(()) }) {
            Ok(Some(())) => anyhow!(crate::i18n::Said::of(|| format!("{MSG_UNKNOWN}: {why}"))),
            Ok(None) => anyhow!(MSG_RENEWED),
            Err(e) => e,
        }
    }

    /// Mark account `a` as needing a new sign-in, with a feed event.
    fn mark_needs_login(&self, a: &Account, why: RefreshRefusal, token: Option<String>) -> Result<()> {
        let mark = crate::accounts::NeedsLogin { reason: why.reason().into(), at: rfc3339_utc(now_secs()), message: why.message().into(), token };
        self.account_change(&a.id, |x| { x.needs_login = Some(mark); true })?;
        let _ = self.store.event("account", &a.id, &t!("sign-in “{}”: {}", a.label, why.message()));
        Ok(())
    }

    /// Mark account `a`: whether its sign-in still works is unknown.
    fn mark_login_unknown(&self, a: &Account) {
        let at = rfc3339_utc(now_secs());
        if let Err(e) = self.account_change(&a.id, |x| { x.login_unknown = Some(at); true }) { tracing::warn!("account {}: the mark “the sign-in state is unknown” was not recorded: {e:#}", a.id); }
    }

    /// A reading of the limits of `a` succeeded: its sign-in works, the marks of a doubtful or dead one go. But for one: renewed ahead
    /// (signins.rs), a sign-in is known to be dead while its access token still has minutes — that mark stands until the refused token
    /// is another one.
    fn login_works(&self, a: &Account) {
        if a.login_unknown.is_none() && a.needs_login.is_none() { return }
        let now = Grant::of(&a.provider).and_then(|g| self.login_stored(a, g.file()).ok().and_then(|t| login_json(&t).ok()).and_then(|v| g.refresh_token(&v))).map(|t| token_mark(&t));
        let _ = self.account_change(&a.id, |x| {
            let dead = x.needs_login.as_ref().is_some_and(|n| n.token.is_some() && n.token == now);
            x.login_unknown.take().is_some() | (!dead && x.needs_login.take().is_some())
        });
    }
}

/// Said instead of refreshing a sign-in handed to a running workspace.
pub const MSG_HANDED: crate::i18n::Text = text!("the engine in the workspace will refresh the token on its next turn");
/// Said instead when several running workspaces hold it: the core renews it for all of them (signins.rs).
pub const MSG_SHARED: crate::i18n::Text = text!("several workspaces share this sign-in — the core will renew it, usually within a minute");
/// Said when a renewal has brought another account's sign-in (signins.rs `signin_undone`).
pub const MSG_STRANGER: crate::i18n::Text = text!("the renewal token in the copy of the sign-in turned out to be another account's — the former copy is back, check again");
/// Said to the owner instead of renewing it while a workspace may have a later copy than the store's (signins.rs): the store's refresh
/// token may be used up, and sent again it may end the whole sign-in.
pub const MSG_LATER: crate::i18n::Text = text!("one of the workspaces may have a newer sign-in, and it could not be checked now — try again in a few minutes");
/// kv: when the last renewal of a sign-in was begun — written before every one, to know that the store takes what is written.
const RENEWING_KEY: &str = "accounts_renewing";
/// Said while it is unknown whether a sign-in still works.
pub const MSG_UNKNOWN: crate::i18n::Text = text!("the sign-in state is unknown — check the sign-in");
/// Said instead of refreshing a sign-in when it cannot be known whether a running workspace holds it.
pub const MSG_HANDED_UNKNOWN: crate::i18n::Text = text!("could not find out whether workspaces with this sign-in are running — the token is not renewed");
/// Said by a refresh that a renewal of the sign-in overtook: nothing of it is kept.
pub const MSG_RENEWED: crate::i18n::Text = text!("the sign-in has just been renewed — read the limits again");
/// The scope a Claude refresh asks for: the
/// scopes of a claude.ai sign-in without the Console one, as a space-separated string.
pub const CLAUDE_REFRESH_SCOPE: &str = "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
/// How long refreshes pause after a 429 that names no time, and the longest pause a provider's time is taken for.
const REFRESH_PAUSE_DEFAULT_SECS: u64 = 300;
const REFRESH_PAUSE_MAX_SECS: u64 = 6 * 3600;

/// How long before the engines would the core renews a sign-in several workspaces hold (signins.rs).
const RENEW_AHEAD_SECS: u64 = 30 * 60;
/// Codex renews a sign-in so long after the last renewal, however long its token lasts.
const CODEX_RENEWS_SECS: u64 = 8 * 86_400;

/// A renewal that did not come about (`login_renew`).
pub(crate) enum NotRenewed {
    /// The provider says the refresh token of this file is dead.
    Refused(RefreshRefusal, String),
    Other(anyhow::Error),
}
impl From<anyhow::Error> for NotRenewed { fn from(e: anyhow::Error) -> Self { NotRenewed::Other(e) } }

/// What a refresh token has brought (`login_exchange`): the sign-in file with the new tokens, and whom the provider's answer names, if anybody.
pub(crate) struct Fresh { pub file: Value, pub who: crate::signins::Who }
/// A refresh token that brought no new one (`login_exchange`).
pub(crate) enum NoToken {
    /// The provider says it is dead.
    Refused(RefreshRefusal),
    /// Whether the provider has used it up is not known.
    Unknown(String),
    /// It is as good as it was.
    Other(anyhow::Error),
}

/// A subscription sign-in file the core refreshes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Grant { Claude, Codex }

impl Grant {
    pub(crate) fn of(provider: &str) -> Option<Self> { match provider { "claude" | "anthropic" => Some(Grant::Claude), "codex" | "openai" => Some(Grant::Codex), _ => None } }
    pub(crate) fn file(self) -> &'static str { match self { Grant::Claude => ".credentials.json", Grant::Codex => "auth.json" } }
    pub(crate) fn title(self) -> &'static str { match self { Grant::Claude => "Claude", Grant::Codex => "ChatGPT" } }
    fn token_url(self) -> &'static str { match self { Grant::Claude => CLAUDE_TOKEN_URL, Grant::Codex => CODEX_TOKEN_URL } }
    pub(crate) fn access(self, f: &Value) -> Option<String> {
        let p = match self { Grant::Claude => "/claudeAiOauth/accessToken", Grant::Codex => "/tokens/access_token" };
        f.pointer(p).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
    }
    pub(crate) fn refresh_token(self, f: &Value) -> Option<String> {
        let p = match self { Grant::Claude => "/claudeAiOauth/refreshToken", Grant::Codex => "/tokens/refresh_token" };
        f.pointer(p).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
    }
    /// The access token while it stays valid for at least another minute.
    pub(crate) fn valid_access(self, f: &Value, now: u64) -> Option<String> {
        let at = self.access(f)?;
        let exp = match self {
            Grant::Claude => f.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64).map(|ms| ms / 1000).unwrap_or(0),
            Grant::Codex => jwt_payload(&at).get("exp").and_then(Value::as_u64).unwrap_or(0),
        };
        (exp > now + 60).then_some(at)
    }
    /// When a sign-in was renewed last, as its file has it, to tell the later of two apart: Codex writes it down; the access tokens of
    /// Claude Code last alike, so by the end of one.
    pub(crate) fn renewed_at(self, f: &Value) -> u64 {
        match self {
            Grant::Claude => f.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64).unwrap_or(0) / 1000,
            Grant::Codex => f.get("last_refresh").and_then(Value::as_str).and_then(crate::accounts::parse_rfc3339_utc)
                .or_else(|| self.access(f).and_then(|at| jwt_payload(&at).get("exp").and_then(Value::as_u64))).unwrap_or(0),
        }
    }
    /// The core renews the sign-in now, ahead of the engines that hold it (signins.rs): `RENEW_AHEAD_SECS` before Claude Code does,
    /// in the last minutes of the access token, and before Codex does — at its end, or eight days after the last renewal.
    pub(crate) fn due(self, f: &Value, now: u64) -> bool {
        let soon = |t: u64| t < now + RENEW_AHEAD_SECS;
        match self {
            Grant::Claude => soon(f.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64).map(|ms| ms / 1000).unwrap_or(0)),
            Grant::Codex => soon(self.access(f).and_then(|at| jwt_payload(&at).get("exp").and_then(Value::as_u64)).unwrap_or(0))
                || f.get("last_refresh").and_then(Value::as_str).and_then(crate::accounts::parse_rfc3339_utc).is_some_and(|t| soon(t + CODEX_RENEWS_SECS)),
        }
    }
    /// The body of a refresh: Claude's (with `scope`; without one after `invalid_scope`) — and with the
    /// rights the sign-in has besides (plugins, the voice): a refresh gives what it asks for —, ChatGPT's as Codex CLI does.
    fn refresh_body(self, file: &Value, refresh: &str, with_scope: bool) -> Value {
        let mut scope = CLAUDE_REFRESH_SCOPE.to_string();
        for x in file.pointer("/claudeAiOauth/scopes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).take(32) {
            let plain = x.starts_with("user:") && x.len() <= 64 && x.bytes().all(|b| b.is_ascii_lowercase() || b == b':' || b == b'_');
            if plain && !scope.split(' ').any(|s| s == x) { scope.push(' '); scope.push_str(x); }
        }
        match self {
            Grant::Claude if with_scope => json!({ "client_id": CLAUDE_CLIENT_ID, "grant_type": "refresh_token", "refresh_token": refresh, "scope": scope }),
            Grant::Claude => json!({ "client_id": CLAUDE_CLIENT_ID, "grant_type": "refresh_token", "refresh_token": refresh }),
            Grant::Codex => json!({ "client_id": CODEX_CLIENT_ID, "grant_type": "refresh_token", "refresh_token": refresh, "scope": "openid profile email" }),
        }
    }
    /// The answer of a refresh put into the sign-in file.
    fn apply(self, f: &mut Value, tok: &Value, access: &str, now: u64) {
        match self {
            Grant::Claude => {
                if f.get("claudeAiOauth").map(|o| !o.is_object()).unwrap_or(true) { f["claudeAiOauth"] = json!({}); }
                let o = &mut f["claudeAiOauth"];
                o["accessToken"] = json!(access);
                if let Some(rt) = tok.get("refresh_token").and_then(Value::as_str).filter(|s| !s.is_empty()) { o["refreshToken"] = json!(rt); }
                o["expiresAt"] = json!((now + tok.get("expires_in").and_then(Value::as_u64).unwrap_or(3600)) * 1000);
                if let Some(s) = tok.get("scope").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) { o["scopes"] = json!(s.split_whitespace().collect::<Vec<_>>()); }
            }
            Grant::Codex => {
                if f.get("tokens").map(|t| !t.is_object()).unwrap_or(true) { f["tokens"] = json!({}); }
                f["tokens"]["access_token"] = json!(access);
                if let Some(rt) = tok.get("refresh_token").and_then(Value::as_str).filter(|s| !s.is_empty()) { f["tokens"]["refresh_token"] = json!(rt); }
                if let Some(idt) = tok.get("id_token").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    f["tokens"]["id_token"] = json!(idt);
                    if f["tokens"].get("account_id").map(|v| v.is_null()).unwrap_or(true) { if let Some(acc) = codex_id_claims(idt).1 { f["tokens"]["account_id"] = json!(acc); } }
                }
                f["last_refresh"] = json!(rfc3339_utc(now));
            }
        }
    }
}

/// Why a provider no longer takes a refresh token.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RefreshRefusal {
    /// its own time ran out
    Expired,
    /// revoked, unknown to the provider, or used elsewhere
    Revoked,
}

impl RefreshRefusal {
    pub fn reason(self) -> &'static str { match self { RefreshRefusal::Expired => "expired", RefreshRefusal::Revoked => "revoked" } }
    pub fn of(reason: &str) -> Option<Self> { [RefreshRefusal::Expired, RefreshRefusal::Revoked].into_iter().find(|r| r.reason() == reason) }
    /// The words of the mark as an error: in English as well.
    pub fn said(self) -> crate::i18n::Said { crate::i18n::Said::of(|| self.message().to_string()) }
    pub fn message(self) -> &'static str {
        match self {
            RefreshRefusal::Expired => t!("the sign-in has expired — sign in again"),
            RefreshRefusal::Revoked => t!("the sign-in was revoked or used elsewhere — sign in again"),
        }
    }
}

/// What a provider's refusal of a refresh says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RefreshAnswer {
    /// the refresh token is dead for good
    Refused(RefreshRefusal),
    /// the scope asked for is not the grant's: a Claude refresh is sent once more without one
    InvalidScope,
    /// no verdict on the sign-in
    Other,
}

/// A refusal of a refresh read for what the provider says about the refresh token itself: only a 400 or 401 whose JSON
/// body names an error code known to end a sign-in — `{"error": "<code>", "error_description": …}` (OAuth, Anthropic)
/// or `{"error": {"code": "<code>", "message": …}}` (OpenAI). The codes that are final:
/// `refresh_token_reused`, `refresh_token_expired`, `refresh_token_invalidated`, `token_revoked`, `invalid_grant`
/// (Anthropic's `invalid_grant` comes with "Refresh token expired" or "not found or invalid").
/// `invalid_client` says nothing of the token and is left out, as is a 401 that names no code. A 404, `invalid_request`, an HTML page, any other status — no verdict.
pub fn refresh_refusal(status: u16, body: &str) -> RefreshAnswer {
    if status != 400 && status != 401 { return RefreshAnswer::Other }
    let Ok(v) = serde_json::from_str::<Value>(body) else { return RefreshAnswer::Other };
    let (code, text) = match v.get("error") {
        Some(Value::String(c)) => (c.as_str(), v.get("error_description").and_then(Value::as_str).unwrap_or("")),
        Some(Value::Object(o)) => (o.get("code").and_then(Value::as_str).unwrap_or(""), o.get("message").and_then(Value::as_str).unwrap_or("")),
        _ => return RefreshAnswer::Other,
    };
    match code.trim().to_ascii_lowercase().as_str() {
        "refresh_token_expired" => RefreshAnswer::Refused(RefreshRefusal::Expired),
        "invalid_grant" if text.to_ascii_lowercase().contains("expired") => RefreshAnswer::Refused(RefreshRefusal::Expired),
        "invalid_grant" | "refresh_token_reused" | "refresh_token_invalidated" | "token_revoked" => RefreshAnswer::Refused(RefreshRefusal::Revoked),
        "invalid_scope" if status == 400 => RefreshAnswer::InvalidScope,
        _ => RefreshAnswer::Other,
    }
}

/// The provider's error of an answer, short and on one line.
fn short_error(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let m = v.get("error_description").and_then(Value::as_str).or_else(|| v.pointer("/error/message").and_then(Value::as_str)).or_else(|| v.get("error").and_then(Value::as_str)).unwrap_or(text);
    m.chars().filter(|c| !c.is_control()).take(200).collect()
}

type AccountKey = (std::path::PathBuf, String);

/// The lock of an account's refresh, by installation and account; a hand-out of the account to a workspace holds it too
/// (`account_session_env`).
pub(crate) fn refresh_lock(state_dir: &std::path::Path, id: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static L: OnceLock<Mutex<HashMap<AccountKey, std::sync::Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    L.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).entry((state_dir.to_path_buf(), id.to_string())).or_default().clone()
}

/// Refreshes paused after a 429: until when (unix seconds), by installation and account.
fn refresh_pauses() -> &'static Mutex<HashMap<AccountKey, u64>> {
    static P: OnceLock<Mutex<HashMap<AccountKey, u64>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

fn refresh_paused_until(state_dir: &std::path::Path, id: &str, now: u64) -> Option<u64> {
    refresh_pauses().lock().unwrap_or_else(|e| e.into_inner()).get(&(state_dir.to_path_buf(), id.to_string())).copied().filter(|u| *u > now)
}

/// Pause the refreshes of an account for the time the provider named (`retry_after`, seconds), else 5 minutes; until when.
fn refresh_pause(state_dir: &std::path::Path, id: &str, now: u64, retry_after: Option<u64>) -> u64 {
    let until = now + retry_after.filter(|s| *s > 0).unwrap_or(REFRESH_PAUSE_DEFAULT_SECS).min(REFRESH_PAUSE_MAX_SECS);
    refresh_pauses().lock().unwrap_or_else(|e| e.into_inner()).insert((state_dir.to_path_buf(), id.to_string()), until);
    until
}

fn refresh_unpause(state_dir: &std::path::Path, id: &str) {
    refresh_pauses().lock().unwrap_or_else(|e| e.into_inner()).remove(&(state_dir.to_path_buf(), id.to_string()));
}

/// Forget what the core holds in memory about an account's sign-in — its cached limits and a pause of its refreshes: a
/// new sign-in renewed it.
pub(crate) fn forget_account(state_dir: &std::path::Path, id: &str) {
    {
        // under the cache's lock, as `account_limits` checks the count before it keeps a reading
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        c.remove(id);
        *renewals().lock().unwrap_or_else(|e| e.into_inner()).entry(id.to_string()).or_default() += 1;
    }
    refresh_unpause(state_dir, id);
    crate::signins::forget(state_dir, id);
}

/// How many times each account was renewed since the core started (`forget_account`), by account id as the cache is.
fn renewals() -> &'static Mutex<HashMap<String, u64>> {
    static R: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn renewal_count(id: &str) -> u64 {
    renewals().lock().unwrap_or_else(|e| e.into_inner()).get(id).copied().unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn claude_usage_windows() {
        let b = json!({ "five_hour": { "utilization": 42.5, "resets_at": "2026-10-06T15:00:00Z" }, "seven_day": { "utilization": 18, "resets_at": "2026-10-09T09:00:00Z" }, "seven_day_opus": null, "extra_usage": { "is_enabled": false, "utilization": 0.0 } });
        let w = claude_windows(&b);
        assert_eq!(w.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["five_hour", "seven_day"]);
        assert_eq!(w[0].used_pct, 42.5); assert_eq!(w[0].window_mins, Some(300)); assert_eq!(w[1].window_mins, Some(10080));
        assert_eq!(w[0].resets_at.as_deref(), Some("2026-10-06T15:00:00Z"));
    }

    #[test]
    fn codex_usage_windows_and_plan() {
        let b = json!({ "plan_type": "plus", "rate_limit": { "allowed": true, "primary_window": { "used_percent": 88, "limit_window_seconds": 18000, "reset_at": 1791400000 }, "secondary_window": { "used_percent": 31, "limit_window_seconds": 604800, "reset_after_seconds": 3600 } }, "credits": { "has_credits": false } });
        let w = codex_windows(&b);
        assert_eq!(w.iter().map(|x| (x.id.as_str(), x.used_pct, x.window_mins)).collect::<Vec<_>>(), vec![("primary", 88.0, Some(300)), ("secondary", 31.0, Some(10080))]);
        assert_eq!(w[0].resets_at.as_deref(), Some(rfc3339_utc(1791400000).as_str()));
        assert!(w[1].resets_at.is_some());
        assert_eq!(plan_label("plus"), "Plus"); assert_eq!(plan_label("default_claude_max_5x"), "Max 5x"); assert_eq!(plan_label("claude_pro"), "Pro");
    }

    /// What agy may answer (`agy_windows`): a window is called by its group and length; by its own name where neither tells it from its neighbour; a share as a text, one
    /// out of bounds, a length of any spelling, a reset that is none; the words of a workspace are bounded, and no id comes twice.
    #[test]
    fn what_agy_tells_of_its_quotas() {
        let of = |groups: Value| agy_windows(&json!({ "command": { "data": { "groups": groups } } }).to_string()).unwrap();
        let say = |w: &[Window]| w.iter().map(|w| (w.label.clone().unwrap_or_default(), w.used_pct, w.window_mins)).collect::<Vec<_>>();
        let row = |l: &str, p: f64, m: Option<u64>| (l.to_string(), p, m);
        // two of one length in a group; a group without a name; one of an unknown length; nothing but an id
        let w = of(json!([{ "name": "Models", "buckets": [{ "name": "Gemini 4 Pro", "window": "7d", "remaining_fraction": "0.5" }, { "name": "Gemini 4 Flash", "window": "WEEKLY", "remaining_fraction": 1.4 }, { "name": "Images", "window": "billing cycle", "remaining_fraction": -1 }] },
            { "buckets": [{ "name": "Five Hour", "remaining_fraction": 0.9 }, { "id": "x-1", "remaining_fraction": 0.25, "reset_time": "soon" }] }]));
        assert_eq!(say(&w), [row("Models · Gemini 4 Pro", 50.0, Some(10080)), row("Models · Gemini 4 Flash", 0.0, Some(10080)), row("Models · Images", 100.0, None), row("Five Hour", 10.0, Some(300)), row("x-1", 75.0, None)]);
        assert!(w.iter().all(|x| x.resets_at.is_none()) && w.iter().map(|x| &x.id).collect::<std::collections::HashSet<_>>().len() == 5);
        for (word, mins) in [("5h", Some(300)), ("PT5H", Some(300)), ("P7D", Some(10080)), ("90 min", Some(90)), ("18000s", Some(300)), ("five_hour", Some(300)), ("daily", Some(1440)), ("", None), ("h", None), ("0h", None), ("99999999999999999999h", None), ("month", None)] { assert_eq!(window_minutes(word), mins, "{word}"); }
        // a crowd, long names with what is not seen in them
        let many = of(json!([{ "name": format!("a\u{7}{}", "b".repeat(500)), "buckets": vec![json!({ "id": "same", "remaining_fraction": 0.5 }); 40] }]));
        assert!(many.len() == GATE_WINDOWS_MAX && many.iter().all(|w| w.label.as_ref().is_some_and(|l| l.chars().count() <= 2 * GATE_WINDOW_NAME_MAX + 3 && !l.contains('\u{7}'))));
        for none in ["", "Please sign in", "{", "{}", "[]", r#"{"command":{"data":{"groups":{}}}}"#] { assert!(agy_windows(none).is_none(), "{none}"); }
        assert_eq!(of(json!([])).len(), 0);
        for (out, v) in [("1.5.24", Some([1, 5, 24])), ("agy version v1.10.0-beta (2026)", Some([1, 10, 0])), ("Antigravity CLI\n1.5.22\n", Some([1, 5, 22])), ("unknown", None), ("2026", None)] { assert_eq!(agy_version(out), v, "{out}"); }
        assert!([1, 5, 22] >= AGY_USAGE_SINCE && [1, 10, 0] > AGY_USAGE_SINCE && [1, 5, 9] < AGY_USAGE_SINCE);
    }

    /// Antigravity's quotas: asked where its models are, of an agy that has the command — an older one is not run with a word it does not know, which it could take
    /// for a request to a model —, with the update and the browser of a sign-in switched off. An answer that is not there, is no JSON or names no share leaves the
    /// account without windows and without an error, as before.
    #[tokio::test]
    async fn the_quotas_of_antigravity_are_asked_of_an_agy_that_has_them() {
        let usage = json!({ "command": { "name": "usage", "data": { "groups": [
            { "name": "Gemini Models", "buckets": [{ "id": "g-week", "name": "Weekly Limit", "window": "weekly", "remaining_fraction": 0.4, "reset_time": "2027-01-04T09:00:00Z" }, { "id": "g-5h", "name": "Five Hour Limit", "window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z" }] },
            { "name": "Claude and GPT models", "buckets": [{ "id": "c-week", "window": "weekly", "remaining_fraction": 0.0, "reset_time": "2027-01-02T00:00:00Z" }, { "id": "c-day", "window": "daily" }] }] } } }).to_string();
        // the account: a home directory with a sign-in, as it is stored
        let home = {
            let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
            let mut h = tar::Header::new_gnu(); h.set_mode(0o600); h.set_size(12); h.set_uid(0); h.set_gid(0); h.set_mtime(1_790_000_000);
            b.append_data(&mut h, ".gemini/antigravity-cli/antigravity-oauth-token", &b"tok-invented"[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap()
        };
        for (version, said, want) in [
            ("1.5.24\n", usage.as_str(), vec![("Gemini Models", 60.0, Some(10080), true), ("Gemini Models", 0.0, Some(300), false), ("Claude and GPT models", 100.0, Some(10080), true)]),
            ("agy version 1.10.0 (build 7)\n", &format!("A new version is available\n{usage}\n"), vec![("Gemini Models", 60.0, Some(10080), true), ("Gemini Models", 0.0, Some(300), false), ("Claude and GPT models", 100.0, Some(10080), true)]),
            ("1.5.24\n", "", vec![]), ("1.5.24\n", "Please sign in: https://accounts.example/x?code=invented", vec![]), ("1.5.24\n", r#"{"command":{"error":"no quota for an API key"}}"#, vec![]),
            ("1.5.21\n", usage.as_str(), vec![]), ("", usage.as_str(), vec![]),
        ] {
            let d = tempfile::tempdir().unwrap();
            let incus = Arc::new(Mutex::new(crate::tests::FakeIncus { running: vec!["ws-admin-alpha".into()], ..Default::default() }));
            incus.lock().unwrap().says = [("agy models", "gemini-4-pro\tGemini 4 Pro\n"), ("agy --version", version), ("agy usage", said), ("-printf", "1790000000.0\n")].map(|(k, v)| (k.to_string(), v.to_string())).into();
            let s = core(d.path(), incus.clone(), &Default::default()).await;
            let a = s.account_create(crate::accounts::AccountCreate { provider: "antigravity".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("home.tgz".to_string(), crate::accounts::b64std(&home))].into() }).unwrap();
            s.account_change(&a.id, |x| { x.imported_from = Some("alpha".into()); true }).unwrap();
            let l = s.account_limits(&a.id, true).await;
            assert_eq!((l.error.as_deref(), l.plan.as_deref()), (None, Some("models: 1")), "{version}: {said:.60}");
            assert_eq!(l.windows.iter().map(|w| (w.label.as_deref().unwrap_or(""), w.used_pct, w.window_mins, w.resets_at.is_some())).collect::<Vec<_>>(), want, "{version}: {said:.60}");
            let asked: Vec<String> = incus.lock().unwrap().execs.iter().filter_map(|(_, c)| c.last().filter(|c| c.contains("agy usage")).cloned()).collect();
            assert_eq!(asked.len(), usize::from(!matches!(version, "1.5.21\n" | "")), "{version}: {asked:?}");
            for line in &asked { for w in [format!("HOME={}/{}", crate::accounts::WS_DIR, a.id).as_str(), "AGY_CLI_DISABLE_AUTO_UPDATE=true", "SSH_CONNECTION=", "timeout", "--json", "</dev/null"] { assert!(line.contains(w), "{w}: {line}"); } }
        }
    }

    #[test]
    fn gate_quota_windows() {
        let b = json!({ "Subscription": { "Plan": "ultra", "TierName": "Ultra" }, "Groups": [{ "Name": "gemini-3-pro", "Buckets": [{ "RemainingFraction": 0.25, "Window": "5h", "ResetTime": "2026-10-06T15:00:00Z" }] }] });
        let (plan, w) = gate_windows(&b);
        assert_eq!(plan.as_deref(), Some("ultra")); assert_eq!(w.len(), 1); assert_eq!(w[0].id, "gemini-3-pro · 5h"); assert_eq!(w[0].used_pct, 75.0);
        let (p2, w2) = gate_windows(&json!({ "subscription": { "plan": "pro" }, "groups": [{ "name": "g", "buckets": [{ "remaining_fraction": 1.0, "window": "day" }] }] }));
        assert_eq!(p2.as_deref(), Some("pro")); assert_eq!(w2[0].used_pct, 0.0);
    }

    /// A Codex subscription's limits of their own — a model's allowance (`additional_rate_limits`, an array with
    /// `limit_name` in the usage answer, an object keyed by the name in the event form) and code review — come as extra
    /// windows named by their limit; the account's own windows stay first and keep their ids.
    #[test]
    fn codex_windows_of_a_models_own_allowance_and_code_review() {
        let b = json!({ "rate_limit": { "primary_window": { "used_percent": 10, "limit_window_seconds": 18000, "reset_at": 1791400000 } },
            "additional_rate_limits": [{ "limit_name": "GPT-5.3-Codex-Spark", "metered_feature": "codex_bengalfox", "rate_limit": { "allowed": true, "primary_window": { "used_percent": 3, "limit_window_seconds": 18000, "reset_at": 1791401000 }, "secondary_window": { "used_percent": 63, "limit_window_seconds": 604800, "reset_after_seconds": 60 } } },
                { "limit_name": "bad\nname", "rate_limit": { "primary_window": { "used_percent": 1 } } }],
            "code_review_rate_limits": { "primary": { "used_percent": 4, "window_minutes": 300, "reset_after_seconds": 900 } } });
        let w = codex_windows(&b);
        let got: Vec<(&str, f64, Option<u64>, Option<&str>)> = w.iter().map(|x| (x.id.as_str(), x.used_pct, x.window_mins, x.label.as_deref())).collect();
        assert_eq!(got, vec![("primary", 10.0, Some(300), None), ("GPT-5.3-Codex-Spark:primary", 3.0, Some(300), Some("GPT-5.3-Codex-Spark")), ("GPT-5.3-Codex-Spark:secondary", 63.0, Some(10080), Some("GPT-5.3-Codex-Spark")), ("Code review:primary", 4.0, Some(300), Some("Code review"))]);
        assert_eq!(w[1].resets_at.as_deref(), Some(rfc3339_utc(1791401000).as_str()));
        assert!(w[2].resets_at.is_some() && w[3].resets_at.is_some());
        let ev = codex_windows(&json!({ "additionalRateLimits": { "GPT-5.3-Codex-Spark": { "rateLimit": { "primary": { "usedPercent": 13, "windowMinutes": 300, "resetAt": 1787399817 } } } } }));
        assert_eq!((ev[0].id.as_str(), ev[0].used_pct, ev[0].window_mins), ("GPT-5.3-Codex-Spark:primary", 13.0, Some(300)));
        assert_eq!(serde_json::to_value(&w[0]).unwrap().get("label"), None, "the account's own windows carry no label");
    }

    /// The proxy's quota answer is in camel case (`displayName`, `remainingFraction`, `resetTime`,
    /// `subscription.tierName` when no plan); a bucket without a numeric share is skipped.
    #[test]
    fn gate_quota_windows_in_the_proxys_camel_case() {
        let (plan, w) = gate_windows(&json!({ "subscription": { "tierName": "Ultra" }, "groups": [{ "displayName": "Gemini 3 Pro", "buckets": [{ "window": "daily", "remainingFraction": 0.4, "resetTime": "1791400000" }, { "window": "x", "description": "no share" }, { "window": "y", "remainingFraction": "0.9" }] }] }));
        assert_eq!(plan.as_deref(), Some("Ultra"));
        assert_eq!(w.iter().map(|x| (x.id.as_str(), x.used_pct)).collect::<Vec<_>>(), vec![("Gemini 3 Pro · daily", 60.0), ("Gemini 3 Pro · y", 10.0)]);
        assert_eq!(w[0].resets_at.as_deref(), Some(rfc3339_utc(1791400000).as_str()));
    }

    /// What a quota plugin names is foreign text — the page keys its rows by the window's id, so one answer never
    /// gives the same id twice (a nameless bucket gets a name); a name is bounded and carries no control characters; a
    /// reset time is a time (RFC 3339 with an offset, unix seconds or milliseconds) or is left out; the number of
    /// windows is bounded.
    #[test]
    fn gate_quota_windows_are_safe_to_show() {
        let b = |window: &str, reset: Value| json!({ "window": window, "remainingFraction": 0.5, "resetTime": reset });
        let (_, w) = gate_windows(&json!({ "groups": [
            { "displayName": "Tokens", "buckets": [b("day", json!("2026-12-06T03:00:00.5+03:00")), b("day", json!("1791400000123")), b("day", json!("tomorrow"))] },
            { "buckets": [b("", Value::Null), b("", Value::Null)] },
            { "displayName": format!("a\u{7}{}", "x".repeat(300)), "buckets": [b("", Value::Null)] },
        ] }));
        assert_eq!(w.iter().take(5).map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["Tokens · day", "Tokens · day #2", "Tokens · day #3", "quota", "quota #2"]);
        assert_eq!(w.iter().take(3).map(|x| x.resets_at.clone()).collect::<Vec<_>>(), vec![Some("2026-12-06T00:00:00Z".to_string()), Some(rfc3339_utc(1791400000)), None]);
        assert!(w[5].id.chars().count() == GATE_WINDOW_NAME_MAX && w[5].id.starts_with("ax") && !w[5].id.contains('\u{7}'), "{:?}", w[5].id);
        let ids: std::collections::HashSet<&str> = w.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids.len(), w.len());
        let many: Vec<Value> = (0..40).map(|i| b(&format!("w{i}"), Value::Null)).collect();
        assert_eq!(gate_windows(&json!({ "groups": [{ "displayName": "G", "buckets": many }] })).1.len(), GATE_WINDOWS_MAX);
    }

    /// The passive observation of a proxy sign-in (`quota.signals`, the rate-limit headers of its last answer): Claude's
    /// unified 5-hour and 7-day shares, Codex's windows; other providers and an empty one give nothing.
    #[test]
    fn signal_windows_of_claude_and_codex() {
        let q = json!({ "observed_at": "2026-12-05T10:00:00.123456789Z", "signals": { "Anthropic-Ratelimit-Unified-5h-Utilization": "0.37", "Anthropic-Ratelimit-Unified-5h-Reset": "1791400000", "Anthropic-Ratelimit-Unified-7d-Utilization": "0.9", "Anthropic-Ratelimit-Unified-Status": "allowed" } });
        let w = signal_windows("claude", &q);
        assert_eq!(w.iter().map(|x| (x.id.as_str(), x.used_pct, x.window_mins)).collect::<Vec<_>>(), vec![("five_hour", 37.0, Some(300)), ("seven_day", 90.0, Some(10080))]);
        assert_eq!(w[0].resets_at.as_deref(), Some(rfc3339_utc(1791400000).as_str())); assert_eq!(w[1].resets_at, None);
        let c = signal_windows("codex", &json!({ "signals": { "X-Codex-Secondary-Used-Percent": "17", "X-Codex-Secondary-Window-Minutes": "10080", "X-Codex-Secondary-Reset-At": "1791400000" } }));
        assert_eq!((c[0].id.as_str(), c[0].used_pct, c[0].window_mins, c[0].resets_at.as_deref()), ("secondary", 17.0, Some(10080), Some(rfc3339_utc(1791400000).as_str())));
        assert!(signal_windows("xai", &q).is_empty() && signal_windows("claude", &json!({ "signals": {} })).is_empty() && signal_windows("codex", &Value::Null).is_empty());
    }

    /// E: the sign-in file the limits read is parsed within the value budget of a sign-in — a copy padded with a flood of
    /// values is refused before anything else is done with it, for Claude and for ChatGPT; one within the budget is read
    /// as before.
    #[tokio::test]
    async fn the_sign_in_file_of_the_limits_is_parsed_within_its_value_budget() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let pad = crate::accounts::LOGIN_JSON_NODES_MAX;
        // no access and no refresh token: within the budget the limits stop at the missing refresh token, before any request
        let claude = json!({ "claudeAiOauth": { "accessToken": "", "expiresAt": 0 }, "pad": vec![0; pad] }).to_string();
        let codex = json!({ "auth_mode": "chatgpt", "tokens": { "access_token": "" }, "pad": vec![0; pad] }).to_string();
        for (provider, name, flood) in [("claude", ".credentials.json", claude), ("codex", "auth.json", codex)] {
            let a = s.account_create(crate::accounts::AccountCreate { provider: provider.into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [(name.to_string(), flood)].into() }).unwrap();
            let err = s.account_limits(&a.id, true).await.error.unwrap_or_default();
            assert!(err.starts_with("the sign-in file is not understood: the JSON is over the limit of 2000 values"), "{provider}: {err}");
        }
        assert!(login_json(&json!({ "pad": vec![0; pad - 2] }).to_string()).is_ok());
        assert!(login_json(&json!({ "pad": vec![0; pad - 1] }).to_string()).is_err());
        let token = |p: Value| format!("h.{}.s", crate::accounts::b64std(p.to_string().as_bytes()).trim_end_matches('=').replace('+', "-").replace('/', "_"));
        assert_eq!(jwt_payload(&token(json!({ "exp": 1, "pad": vec![0; 10] }))).get("exp").and_then(Value::as_u64), Some(1));
        assert_eq!(jwt_payload(&token(json!({ "exp": 1, "pad": vec![0; pad] }))), Value::Null, "the payload of a token is within the same budget");
    }

    // ---- refreshes without races ----

    use std::sync::Arc;
    use crate::accounts::AccountCreate;

    /// A provider's token endpoint and usage endpoints: counts the calls, answers a refresh as it is told (after
    /// `delay_ms`) — the next of `script` first, then `answer` —, the usage always.
    #[derive(Default)]
    pub(crate) struct Fake { pub token_calls: usize, pub usage_calls: usize, pub bodies: Vec<Value>, pub answer: Option<(u16, Value, Option<u64>)>, pub delay_ms: u64, pub usage_tokens: Vec<String>, pub script: Vec<(u16, Value)>,
        /// the profile says whose a token is by its name (signins.rs); else there is none
        pub people: bool, pub profiles: usize,
        /// tokens that are refused, by a part of the name, and how many times yet; what else the profile answers, and how slowly; the
        /// usage looks at the token too
        pub deny: HashMap<String, usize>, pub profile_code: Option<u16>, pub profile_delay_ms: u64, pub strict_usage: bool }
    impl Fake {
        fn refuses(&mut self, token: &str) -> bool {
            if token.contains("junk") { return true }
            let Some(left) = self.deny.iter_mut().find(|(k, n)| **n > 0 && token.contains(k.as_str())).map(|(_, n)| n) else { return false };
            if *left != usize::MAX { *left -= 1; }
            true
        }
    }

    pub(crate) async fn provider(fake: Arc<Mutex<Fake>>) -> String {
        use axum::response::IntoResponse;
        let (f1, f2, f3, f4, f5) = (fake.clone(), fake.clone(), fake.clone(), fake.clone(), fake.clone());
        let jwt = crate::accounts::sign_in_tests::jwt;
        let app = axum::Router::new()
            // ChatGPT: the refresh, and the usage with the token and the account it was read with
            .route("/oauth/token", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let f = f3.clone(); async move {
                let mut f = f.lock().unwrap(); f.token_calls += 1; f.bodies.push(b);
                if let Some((c, v, _)) = &f.answer { return (axum::http::StatusCode::from_u16(*c).unwrap(), axum::Json(v.clone())).into_response() }
                axum::Json(json!({ "access_token": jwt(json!({ "exp": now_secs() + 3600, "n": "new", "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1" } })), "refresh_token": "rt-new-invented", "id_token": jwt(json!({ "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1", "chatgpt_plan_type": "pro" } })) })).into_response()
            } }))
            .route("/backend-api/wham/usage", axum::routing::get(move |h: axum::http::HeaderMap| { let f = f4.clone(); async move {
                let mut f = f.lock().unwrap(); f.usage_calls += 1;
                f.usage_tokens.push(format!("{} {}", h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or(""), h.get("chatgpt-account-id").and_then(|v| v.to_str().ok()).unwrap_or("")));
                axum::Json(json!({ "plan_type": "pro", "rate_limit": { "primary_window": { "used_percent": 5, "limit_window_seconds": 18000 } } }))
            } }))
            .route("/v1/oauth/token", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let f = f1.clone(); async move {
                let (delay, answer) = { let mut f = f.lock().unwrap(); f.token_calls += 1; f.bodies.push(b); let next = if f.script.is_empty() { f.answer.clone() } else { let (c, v) = f.script.remove(0); Some((c, v, None)) }; (f.delay_ms, next) };
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let (code, body, retry) = answer.unwrap_or((200, json!({ "access_token": "at-new-invented", "refresh_token": "rt-new-invented", "expires_in": 28800 }), None));
                let mut r = (axum::http::StatusCode::from_u16(code).unwrap(), axum::Json(body)).into_response();
                if let Some(s) = retry { r.headers_mut().insert("retry-after", s.to_string().parse().unwrap()); }
                r
            } }))
            .route("/api/oauth/usage", axum::routing::get(move |h: axum::http::HeaderMap| { let f = f2.clone(); async move {
                let mut f = f.lock().unwrap(); f.usage_calls += 1;
                if f.strict_usage && f.refuses(h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("")) { return axum::http::StatusCode::UNAUTHORIZED.into_response() }
                axum::Json(json!({ "five_hour": { "utilization": 10.0 } })).into_response()
            } }))
            .route("/api/oauth/profile", axum::routing::get(move |h: axum::http::HeaderMap| { let f = f5.clone(); async move {
                let wait = f.lock().unwrap().profile_delay_ms;
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let mut f = f.lock().unwrap(); f.profiles += 1;
                if let Some(c) = f.profile_code { return axum::http::StatusCode::from_u16(c).unwrap().into_response() }
                let token = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                if !f.people { return axum::http::StatusCode::NOT_FOUND.into_response() }
                if f.refuses(&token) { return axum::http::StatusCode::UNAUTHORIZED.into_response() }
                let who = if token.contains("other") { "2" } else { "1" };
                axum::Json(json!({ "account": { "uuid": format!("acc-{who}") }, "organization": { "uuid": format!("org-{who}") } })).into_response()
            } }));
        crate::accounts::sign_in_tests::serve(app).await
    }

    /// A core whose provider endpoints are `fake`, over the fake Incus `incus`, with project alpha.
    pub(crate) async fn core(d: &std::path::Path, incus: Arc<Mutex<crate::tests::FakeIncus>>, fake: &Arc<Mutex<Fake>>) -> Service {
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, incus).await);
        s.set_test_provider_base(&provider(fake.clone()).await);
        crate::tests::add_project(&s, "alpha", 1);
        s
    }

    /// A Claude sign-in whose access token expires at `expires` (unix seconds).
    pub(crate) fn claude_account(s: &Service, expires: u64) -> Account {
        let creds = json!({ "claudeAiOauth": { "accessToken": "at-old-invented", "refreshToken": "rt-old-invented", "expiresAt": expires * 1000, "scopes": ["user:inference"] } }).to_string();
        s.account_create(AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [(".credentials.json".to_string(), creds)].into() }).unwrap()
    }
    pub(crate) fn stored(s: &Service, id: &str, key: &str) -> String { s.store.get_secret(&format!("account:{id}"), key).unwrap().unwrap_or_default() }

    /// Two readings of an expired sign-in at once (the page's forced reading and the list): one refresh — the second
    /// finds the file the first stored. The refresh carries the scope; the old file is kept.
    #[tokio::test]
    async fn two_readings_at_once_refresh_an_expired_sign_in_once() {
        let fake = Arc::new(Mutex::new(Fake { delay_ms: 200, ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        let (x, y) = tokio::join!(s.account_limits(&a.id, true), s.account_limits(&a.id, true));
        assert_eq!((x.error.as_deref(), y.error.as_deref()), (None, None));
        let f = fake.lock().unwrap();
        assert_eq!((f.token_calls, f.usage_calls), (1, 2));
        assert_eq!(f.bodies[0], json!({ "client_id": CLAUDE_CLIENT_ID, "grant_type": "refresh_token", "refresh_token": "rt-old-invented", "scope": "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload" }));
        assert!(stored(&s, &a.id, "file:.credentials.json").contains("rt-new-invented"));
        assert!(stored(&s, &a.id, "file:.credentials.json.prev").contains("rt-old-invented"));
    }

    /// An account handed to a running workspace is refreshed by the engine there: the core takes the freshest copy and,
    /// that one expired too, says so and sends nothing. Asked by the owner, it refreshes the sign-in itself, and the
    /// workspace has the new one at once.
    #[tokio::test]
    async fn a_sign_in_handed_to_a_running_workspace_is_left_to_its_engine() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let incus = Arc::new(Mutex::new(crate::tests::FakeIncus { running: vec!["ws-admin-alpha".into()], ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), incus.clone(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        s.account_session_env("alpha", &a.id).await.unwrap();
        let l = s.account_limits(&a.id, false).await;
        assert_eq!(l.error.as_deref(), Some(MSG_HANDED.now()));
        assert_eq!(fake.lock().unwrap().token_calls, 0);
        assert_eq!(s.account_limits(&a.id, true).await.error, None);
        let there = || String::from_utf8(incus.lock().unwrap().files.iter().find(|((_, p), _)| p.ends_with("/.credentials.json")).unwrap().1.clone()).unwrap();
        for _ in 0..200 { if there().contains("rt-new-invented") { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert!(there().contains("rt-new-invented") && fake.lock().unwrap().token_calls == 1);
    }

    /// A rotated token the store does not take is an error, and is not used for the next request.
    #[tokio::test]
    async fn a_rotated_token_that_cannot_be_stored_is_an_error_and_is_not_used() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        rusqlite::Connection::open(s.cfg.db_path()).unwrap().execute_batch("CREATE TRIGGER no_new_sign_in BEFORE INSERT ON secrets WHEN NEW.key = 'file:.credentials.json' BEGIN SELECT RAISE(ABORT, 'disk full (invented)'); END;").unwrap();
        let e = s.account_limits(&a.id, true).await.error.unwrap_or_default();
        assert!(e.starts_with("a new Claude token was received but not saved"), "{e}");
        let f = fake.lock().unwrap();
        assert_eq!((f.token_calls, f.usage_calls), (1, 0));
    }

    /// A refresh token the provider refuses ("not found or invalid") marks the account; the core sends it no more by
    /// itself — only the owner's forced reading tries once more, and when that one goes through, the mark goes. A
    /// new sign-in of the same account clears the mark too.
    #[tokio::test]
    async fn a_refused_refresh_token_marks_the_account_and_is_only_tried_again_when_forced() {
        let fake = Arc::new(Mutex::new(Fake { answer: Some((400, json!({ "error": "invalid_grant", "error_description": "Refresh token not found or invalid" }), None)), ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        let revoked = "the sign-in was revoked or used elsewhere — sign in again";
        assert_eq!(s.account_limits(&a.id, true).await.error.as_deref(), Some(revoked));
        let n = s.account(&a.id).unwrap().needs_login.unwrap();
        assert_eq!((n.reason.as_str(), n.message.as_str()), ("revoked", revoked));
        cache().lock().unwrap().remove(&a.id);
        assert_eq!(s.account_limits(&a.id, false).await.error.as_deref(), Some(revoked));
        assert_eq!(fake.lock().unwrap().token_calls, 1, "a plain reading sends nothing");
        // the owner's forced reading tries once more: refused again, still marked; then it goes through
        assert_eq!(s.account_limits(&a.id, true).await.error.as_deref(), Some(revoked));
        assert_eq!(fake.lock().unwrap().token_calls, 2);
        assert!(s.account(&a.id).unwrap().needs_login.is_some());
        fake.lock().unwrap().answer = None;
        assert_eq!(s.account_limits(&a.id, true).await.error, None);
        assert_eq!(fake.lock().unwrap().token_calls, 3);
        assert!(s.account(&a.id).unwrap().needs_login.is_none());
        // a new sign-in of the same account clears the mark
        s.account_change(&a.id, |x| { x.identity = Some("org-1/acc-1".into()); x.needs_login = Some(n.clone()); true }).unwrap();
        let creds = json!({ "claudeAiOauth": { "accessToken": "at-2-invented", "refreshToken": "rt-2-invented", "expiresAt": (now_secs() + 3600) * 1000 } }).to_string();
        let r = s.account_sign_in(AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "claude · u@example.com".into(), env: Default::default(), files: [(".credentials.json".to_string(), creds)].into() }, Some("org-1/acc-1".into()), None, false).unwrap();
        assert!(r.renewed && s.account(&a.id).unwrap().needs_login.is_none());
        assert_eq!(s.account_limits(&a.id, false).await.error, None, "the renewed sign-in is read at once, not from the cache");
    }

    /// After a 429 the refreshes of the account pause for the time the provider names; nothing is sent meanwhile.
    #[tokio::test]
    async fn a_429_pauses_the_refreshes_of_the_account() {
        let fake = Arc::new(Mutex::new(Fake { answer: Some((429, json!({ "error": "rate_limited" }), Some(120))), ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        let e = s.account_limits(&a.id, true).await.error.unwrap_or_default();
        assert!(e.contains("is paused until") && e.contains("HTTP 429"), "{e}");
        let until = refresh_paused_until(&s.cfg.state_dir, &a.id, now_secs()).unwrap();
        assert!((now_secs() + 115..=now_secs() + 120).contains(&until), "{until}");
        let e2 = s.account_limits(&a.id, true).await.error.unwrap_or_default();
        assert!(e2.contains("is paused until"), "{e2}");
        assert_eq!(fake.lock().unwrap().token_calls, 1);
        assert_eq!(refresh_pause(&s.cfg.state_dir, "other", 1000, None), 1000 + 300, "no time named — 5 minutes");
    }

    /// A refresh that got no answer is not repeated by the core: the account is marked as unknown, a plain reading
    /// sends nothing, the owner's forced one tries again, and a reading that succeeds clears the mark.
    #[tokio::test]
    async fn a_refresh_without_an_answer_is_not_repeated_by_itself() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let good = provider(fake.clone()).await;
        // a listener that takes every connection and drops it at once
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead = format!("http://{}", l.local_addr().unwrap());
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        { let n = accepted.clone(); tokio::spawn(async move { loop { let Ok((sock, _)) = l.accept().await else { break }; n.fetch_add(1, std::sync::atomic::Ordering::SeqCst); drop(sock); } }); }
        s.set_test_provider_base(&dead);
        let a = claude_account(&s, now_secs() - 100);
        let e = s.account_limits(&a.id, true).await.error.unwrap_or_default();
        assert!(e.starts_with(MSG_UNKNOWN.now()), "{e}");
        assert!(s.account(&a.id).unwrap().login_unknown.is_some());
        let n = accepted.load(std::sync::atomic::Ordering::SeqCst);
        assert!(n >= 1);
        cache().lock().unwrap().remove(&a.id);
        assert_eq!(s.account_limits(&a.id, false).await.error.as_deref(), Some(MSG_UNKNOWN.now()));
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), n, "a plain reading sends nothing");
        // the owner checks: a forced reading tries again — and, answered, clears the mark
        s.set_test_provider_base(&good);
        assert_eq!(s.account_limits(&a.id, true).await.error, None);
        assert!(s.account(&a.id).unwrap().login_unknown.is_none());
        assert_eq!(fake.lock().unwrap().token_calls, 1);
    }

    /// An expired ChatGPT sign-in: refreshed once with Codex's body, the new `auth.json` stored (the old one kept, the
    /// account id kept) before its token reads the usage.
    #[tokio::test]
    async fn a_chatgpt_sign_in_is_refreshed_and_stored_before_use() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let jwt = crate::accounts::sign_in_tests::jwt;
        let old = json!({ "auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": { "id_token": jwt(json!({ "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1" } })), "access_token": jwt(json!({ "exp": now_secs() - 100 })), "refresh_token": "rt-old-invented", "account_id": "acc-1" }, "last_refresh": rfc3339_utc(now_secs() - 86_400) }).to_string();
        let a = s.account_create(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("auth.json".to_string(), old.clone())].into() }).unwrap();
        let l = s.account_limits(&a.id, true).await;
        assert_eq!((l.error.as_deref(), l.refreshed_token, l.plan.as_deref()), (None, true, Some("Pro")));
        let f = fake.lock().unwrap();
        assert_eq!(f.bodies, vec![json!({ "client_id": CODEX_CLIENT_ID, "grant_type": "refresh_token", "refresh_token": "rt-old-invented", "scope": "openid profile email" })]);
        let now: Value = serde_json::from_str(&stored(&s, &a.id, "file:auth.json")).unwrap();
        assert_eq!((now["tokens"]["refresh_token"].as_str(), now["tokens"]["account_id"].as_str()), (Some("rt-new-invented"), Some("acc-1")));
        assert_eq!(f.usage_tokens, vec![format!("Bearer {} acc-1", now["tokens"]["access_token"].as_str().unwrap())], "the stored token reads the usage");
        assert_eq!(stored(&s, &a.id, "file:auth.json.prev"), old);
    }

    /// A reading that succeeds — the token valid, say a fresher copy came back from a workspace — clears the marks of a
    /// doubtful or a dead sign-in.
    #[tokio::test]
    async fn a_reading_that_succeeds_clears_the_marks_of_the_sign_in() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() + 3600);
        s.account_change(&a.id, |x| { x.login_unknown = Some("t".into()); x.needs_login = Some(crate::accounts::NeedsLogin { reason: "expired".into(), at: "t".into(), message: "m".into(), token: None }); true }).unwrap();
        assert_eq!(s.account_limits(&a.id, true).await.error, None);
        let now = s.account(&a.id).unwrap();
        assert!(now.login_unknown.is_none() && now.needs_login.is_none(), "{now:?}");
        assert_eq!(fake.lock().unwrap().token_calls, 0);
    }

    /// Wait (at most 5 s) until the fake token endpoint has been called `n` times.
    async fn token_called(fake: &Arc<Mutex<Fake>>, n: usize) {
        for _ in 0..500 { if fake.lock().unwrap().token_calls >= n { return } tokio::time::sleep(Duration::from_millis(10)).await; }
        panic!("the token endpoint was not called {n} times");
    }

    /// A hand-out of the account during a refresh waits for it under the same lock, and the workspace gets the
    /// rotated file, not the one whose refresh token the refresh has just used.
    #[tokio::test]
    async fn a_hand_out_during_a_refresh_waits_for_it_and_gets_the_rotated_file() {
        let fake = Arc::new(Mutex::new(Fake { delay_ms: 500, ..Default::default() }));
        let incus = Arc::new(Mutex::new(crate::tests::FakeIncus { running: vec!["ws-admin-alpha".into()], ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), incus.clone(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        let (s1, id1) = (s.clone(), a.id.clone());
        let reading = tokio::spawn(async move { s1.account_limits(&id1, true).await });
        token_called(&fake, 1).await;
        s.account_session_env("alpha", &a.id).await.unwrap();
        let pushed = incus.lock().unwrap().files.iter().find(|((_, p), _)| p.ends_with("/.credentials.json")).map(|(_, b)| String::from_utf8_lossy(b).to_string()).unwrap();
        assert!(pushed.contains("rt-new-invented") && !pushed.contains("rt-old-invented"), "the workspace got the file the refresh replaced");
        assert_eq!(reading.await.unwrap().error, None);
    }

    /// A refresh looks for a hand-out only once it holds the lock a hand-out takes too. A reading that started while a
    /// hand-out was waiting behind another refresh finds the account handed and leaves it to the engine there — no
    /// second refresh of the file just placed in the workspace.
    #[tokio::test]
    async fn a_refresh_that_waited_for_a_hand_out_leaves_the_sign_in_to_the_engine() {
        let fake = Arc::new(Mutex::new(Fake { delay_ms: 600, answer: Some((400, json!({ "error": "invalid_request", "error_description": "invented" }), None)), ..Default::default() }));
        let incus = Arc::new(Mutex::new(crate::tests::FakeIncus { running: vec!["ws-admin-alpha".into()], ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), incus, &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        let spawn_reading = |s: &Service| { let (s, id) = (s.clone(), a.id.clone()); tokio::spawn(async move { s.account_limits(&id, true).await }) };
        let first = spawn_reading(&s);
        token_called(&fake, 1).await;
        let hand_out = { let (s, id) = (s.clone(), a.id.clone()); tokio::spawn(async move { s.account_session_env("alpha", &id).await }) };
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = { let (s, id) = (s.clone(), a.id.clone()); tokio::spawn(async move { s.account_limits(&id, false).await }) };
        let e = first.await.unwrap().error.unwrap_or_default();
        assert!(e.starts_with("renewing the Claude sign-in: HTTP 400"), "{e}");
        hand_out.await.unwrap().unwrap();
        assert_eq!(second.await.unwrap().error.as_deref(), Some(MSG_HANDED.now()));
        assert_eq!(fake.lock().unwrap().token_calls, 1);
    }

    /// When it cannot be known whether a running workspace holds the sign-in — the map of handed accounts or the
    /// list of instances cannot be read — the core does not refresh it.
    #[tokio::test]
    async fn a_refresh_does_not_go_when_the_holders_of_the_sign_in_cannot_be_known() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let incus = Arc::new(Mutex::new(crate::tests::FakeIncus::default()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), incus.clone(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        s.store.put_kv(crate::accounts::HANDED_KEY, &json!("not a map")).unwrap();
        assert_eq!(s.account_limits(&a.id, true).await.error.as_deref(), Some(MSG_HANDED_UNKNOWN.now()));
        s.store.put_kv(crate::accounts::HANDED_KEY, &json!({ a.id.clone(): ["alpha"] })).unwrap();
        incus.lock().unwrap().instances_fail = true;
        assert_eq!(s.account_limits(&a.id, true).await.error.as_deref(), Some(MSG_HANDED_UNKNOWN.now()));
        assert_eq!(fake.lock().unwrap().token_calls, 0);
        // known again, and no running workspace holds it: refreshed
        incus.lock().unwrap().instances_fail = false;
        assert_eq!(s.account_limits(&a.id, true).await.error, None);
        assert_eq!(fake.lock().unwrap().token_calls, 1);
    }

    /// A renewal while a refresh is under way is not undone — the rotated file of the sign-in it replaced is dropped, a
    /// refusal that comes after it marks nothing, and the reading that finished after it is not kept in the cache.
    #[tokio::test]
    async fn a_renewal_during_a_refresh_is_not_undone() {
        let fake = Arc::new(Mutex::new(Fake { delay_ms: 500, ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        s.account_change(&a.id, |x| { x.identity = Some("org-1/acc-1".into()); true }).unwrap();
        let renew = |at: &str, exp: u64| {
            let creds = json!({ "claudeAiOauth": { "accessToken": at, "refreshToken": format!("rt-{at}"), "expiresAt": exp * 1000 } }).to_string();
            s.account_sign_in(AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "claude · u@example.com".into(), env: Default::default(), files: [(".credentials.json".to_string(), creds)].into() }, Some("org-1/acc-1".into()), None, false).unwrap()
        };
        let spawn_reading = || { let (s, id) = (s.clone(), a.id.clone()); tokio::spawn(async move { s.account_limits(&id, true).await }) };
        let reading = spawn_reading();
        token_called(&fake, 1).await;
        assert!(renew("at-2-invented", now_secs() + 3600).renewed);
        assert_eq!(reading.await.unwrap().error.as_deref(), Some(MSG_RENEWED.now()));
        let now = stored(&s, &a.id, "file:.credentials.json");
        assert!(now.contains("at-2-invented") && !now.contains("rt-new-invented"), "{now}");
        assert!(!stored(&s, &a.id, "file:.credentials.json.prev").contains("rt-new-invented"));
        // not kept: the next plain reading reads the renewed sign-in
        let usage = fake.lock().unwrap().usage_calls;
        assert_eq!(s.account_limits(&a.id, false).await.error, None);
        assert_eq!(fake.lock().unwrap().usage_calls, usage + 1);
        // a refusal that comes after a renewal marks nothing
        renew("at-3-invented", now_secs() - 100);
        fake.lock().unwrap().answer = Some((400, json!({ "error": "invalid_grant", "error_description": "Refresh token not found or invalid" }), None));
        let reading = spawn_reading();
        token_called(&fake, 2).await;
        renew("at-4-invented", now_secs() + 3600);
        assert_eq!(reading.await.unwrap().error.as_deref(), Some(MSG_RENEWED.now()));
        let x = s.account(&a.id).unwrap();
        assert!(x.needs_login.is_none() && x.login_unknown.is_none(), "{x:?}");
        // nor does a 5xx that comes after a renewal
        renew("at-5-invented", now_secs() - 100);
        fake.lock().unwrap().answer = Some((503, json!({}), None));
        let reading = spawn_reading();
        token_called(&fake, 3).await;
        renew("at-6-invented", now_secs() + 3600);
        assert_eq!(reading.await.unwrap().error.as_deref(), Some(MSG_RENEWED.now()));
        let x = s.account(&a.id).unwrap();
        assert!(x.needs_login.is_none() && x.login_unknown.is_none(), "{x:?}");
    }

    /// A 5xx leaves the sign-in in doubt (the origin may have used the token) and is not sent again by itself; a 404
    /// page, a bare 401 or `invalid_client` say nothing of the token — a plain error, no mark, and the next reading
    /// tries again.
    #[tokio::test]
    async fn a_5xx_is_doubt_and_a_page_or_a_bare_refusal_is_no_verdict() {
        let fake = Arc::new(Mutex::new(Fake { answer: Some((503, json!({ "error": "invalid_grant" }), None)), ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        let e = s.account_limits(&a.id, true).await.error.unwrap_or_default();
        assert!(e.starts_with(MSG_UNKNOWN.now()) && e.contains("HTTP 503"), "{e}");
        let x = s.account(&a.id).unwrap();
        assert!(x.login_unknown.is_some() && x.needs_login.is_none(), "{x:?}");
        cache().lock().unwrap().remove(&a.id);
        assert_eq!(s.account_limits(&a.id, false).await.error.as_deref(), Some(MSG_UNKNOWN.now()));
        assert_eq!(fake.lock().unwrap().token_calls, 1);
        s.account_change(&a.id, |x| x.login_unknown.take().is_some()).unwrap();
        for answer in [(404, json!("<html><title>404 Not Found</title></html>")), (401, json!({})), (401, json!({ "error": "invalid_client", "error_description": "Client authentication failed" }))] {
            fake.lock().unwrap().answer = Some((answer.0, answer.1.clone(), None));
            cache().lock().unwrap().remove(&a.id);
            let e = s.account_limits(&a.id, false).await.error.unwrap_or_default();
            assert!(e.starts_with(&format!("renewing the Claude sign-in: HTTP {}", answer.0)), "{e}");
            let x = s.account(&a.id).unwrap();
            assert!(x.login_unknown.is_none() && x.needs_login.is_none(), "{answer:?}: {x:?}");
        }
        assert_eq!(fake.lock().unwrap().token_calls, 4);
    }

    /// A Claude refresh refused for its scope (`invalid_scope`) is sent once more without one; refused for it again, it
    /// is a plain error.
    #[tokio::test]
    async fn a_claude_refresh_refused_for_its_scope_goes_once_more_without_one() {
        let scope_refused = || (400, json!({ "error": "invalid_scope", "error_description": "invented" }));
        let fake = Arc::new(Mutex::new(Fake { script: vec![scope_refused()], ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let a = claude_account(&s, now_secs() - 100);
        assert_eq!(s.account_limits(&a.id, true).await.error, None);
        {
            let f = fake.lock().unwrap();
            assert_eq!(f.token_calls, 2);
            assert_eq!(f.bodies[0]["scope"].as_str(), Some(CLAUDE_REFRESH_SCOPE));
            assert_eq!(f.bodies[1], json!({ "client_id": CLAUDE_CLIENT_ID, "grant_type": "refresh_token", "refresh_token": "rt-old-invented" }));
        }
        assert!(stored(&s, &a.id, "file:.credentials.json").contains("rt-new-invented"));
        let b = claude_account(&s, now_secs() - 100);
        fake.lock().unwrap().script = vec![scope_refused(), scope_refused()];
        let e = s.account_limits(&b.id, true).await.error.unwrap_or_default();
        assert!(e.starts_with("renewing the Claude sign-in: HTTP 400"), "{e}");
        assert_eq!(fake.lock().unwrap().token_calls, 4);
        assert!(s.account(&b.id).unwrap().needs_login.is_none());
    }

    /// A refresh that never reached the provider (no connection) marks nothing — its token is untouched, and the next
    /// reading tries again.
    #[tokio::test]
    async fn a_refresh_that_never_left_marks_nothing() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), Default::default(), &fake).await;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = format!("http://{}", l.local_addr().unwrap());
        drop(l);
        s.set_test_provider_base(&closed);
        let a = claude_account(&s, now_secs() - 100);
        for refresh in [true, false] {
            cache().lock().unwrap().remove(&a.id);
            let e = s.account_limits(&a.id, refresh).await.error.unwrap_or_default();
            assert!(e.starts_with("the renewal of the Claude sign-in was not sent — no connection to the provider"), "{e}");
            let x = s.account(&a.id).unwrap();
            assert!(x.login_unknown.is_none() && x.needs_login.is_none(), "{x:?}");
        }
    }

    /// The answers that end a sign-in for good, told apart; anything else is not a verdict on it.
    #[test]
    fn refusals_of_a_refresh_are_told_apart() {
        use RefreshAnswer::{InvalidScope, Other, Refused};
        use RefreshRefusal::*;
        // what the provider says about the refresh token itself, in either shape
        assert_eq!(refresh_refusal(400, r#"{"error":"invalid_grant","error_description":"Refresh token not found or invalid"}"#), Refused(Revoked));
        assert_eq!(refresh_refusal(400, r#"{"error":{"code":"refresh_token_reused","message":"Your refresh token has already been used"}}"#), Refused(Revoked));
        assert_eq!(refresh_refusal(401, r#"{"error":{"code":"refresh_token_invalidated"}}"#), Refused(Revoked));
        assert_eq!(refresh_refusal(401, r#"{"error":{"code":"token_revoked"}}"#), Refused(Revoked));
        assert_eq!(refresh_refusal(401, r#"{"error":{"code":"refresh_token_expired"}}"#), Refused(Expired));
        assert_eq!(refresh_refusal(400, r#"{"error":"invalid_grant","error_description":"Refresh token expired"}"#), Refused(Expired));
        assert_eq!(refresh_refusal(400, r#"{"error":"invalid_scope","error_description":"scope not granted"}"#), InvalidScope);
        // no verdict: a 404 page, a bare 401, a client or request error, HTML, a known code at another status
        for (st, body) in [(404, "<html><title>404 Not Found</title></html>"), (404, r#"{"error":"not found"}"#), (401, "{}"), (401, "Unauthorized"),
            (401, r#"{"error":"invalid_client","error_description":"Client authentication failed"}"#), (400, r#"{"error":"invalid_request","error_description":"bad scope"}"#),
            (400, "<html>Bad Request: token expired</html>"), (403, r#"{"error":"invalid_grant"}"#), (429, r#"{"error":"invalid_grant"}"#), (503, r#"{"error":"invalid_grant"}"#),
            (500, "{}"), (401, r#"{"error":{"message":"expired","code":null}}"#), (401, r#"{"error":"invalid_scope"}"#)] {
            assert_eq!(refresh_refusal(st, body), Other, "{st} {body}");
        }
        assert_eq!((Expired.message(), Revoked.reason()), ("the sign-in has expired — sign in again", "revoked"));
    }

    #[test]
    fn jwt_payload_decodes() {
        // header.payload.sig with payload
        // {"exp":1791400000}
        let p = jwt_payload("eyJhbGciOiJSUzI1NiJ9.eyJleHAiOjE3OTE0MDAwMDB9.sig");
        assert_eq!(p.get("exp").and_then(|e| e.as_u64()), Some(1791400000));
    }
}
