//! Providers through the gate: OAuth sign-ins into the LLM proxy (Antigravity, Kimi, xAI Grok, ChatGPT/Codex, Claude, Devin, Meta
//! Muse, GitHub Copilot and plugins like Gemini CLI) from "Agents" → Settings → Accounts. Written against version 8.1.15 of it;
//! an older proxy is told by its `X-CPA-VERSION`. The core stores nothing itself: it calls the Management API of the
//! proxy that grants the `llm` capability to projects — a local app (the panel key is known to the core)
//! or an external one (`llm-external` with an optional management key). Sign-in files live at the proxy, models appear in its
//! `/v1/models` and are available to all projects through `http://llm.gate`. The sign-in link opens on any device: device-code
//! providers (Kimi, xAI) are confirmed with a code, callback providers (Antigravity, Codex, Claude) redirect the browser to
//! `http://localhost:<port>/…` — the page will not open, the owner pastes that address back, the core hands it to the proxy
//! (`POST /v0/management/oauth-callback`), as the proxy's own panel does.
use crate::model::AppKind;
use crate::service::Service;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a refused management key is not sent again: the proxy bans an address for 30 minutes after 5 refused keys,
/// so a key it refused once is not tried
/// for as long — unless the provider's settings change: another key or address is another target here.
const KEY_REFUSED_FOR: Duration = Duration::from_secs(30 * 60);
/// How long management refused for a reason the owner fixes at the proxy (management closed to other addresses, no key
/// set there — the proxy counts neither toward a ban), or by something in front of the proxy, is not asked again.
const REFUSED_BRIEFLY: Duration = Duration::from_secs(60);
/// Quota calls of one target: at most this many at a time, all within one budget — what is not answered by then is left
/// without a reading this time (the overview is a GET the page gives 20 seconds); a reading is reused for a minute.
const QUOTA_PARALLEL: usize = 4;
#[cfg(not(test))]
const QUOTA_BUDGET: Duration = Duration::from_secs(8);
#[cfg(test)]
const QUOTA_BUDGET: Duration = Duration::from_millis(1500);
const QUOTA_FRESH_FOR: Duration = Duration::from_secs(60);
/// How long the proxy keeps a started sign-in (internal/api/handlers/management/oauth_sessions.go, `oauthSessionTTL`):
/// the page waits for a sign-in through the gate as long.
pub const PROXY_SIGN_IN_TTL_SECS: u64 = 30 * 60;
/// Quota calls a proxy does not serve are not repeated for 10 minutes.
const QUOTA_OFF_FOR: Duration = Duration::from_secs(600);
/// The window the proxy's `/v1/models` in the Anthropic format names when its catalog has none: not the model's.
const PROXY_DEFAULT_WINDOW: (u64, u64) = (200_000, 64_000);
/// Said for a management key the proxy refused.
pub const MSG_KEY_REFUSED: crate::i18n::Text = text!("the management key was not accepted — check it in the app settings");
/// Said for an address the proxy no longer has a started sign-in for (the words of the core's own sign-ins, accounts.rs).
const MSG_LINK_STALE: crate::i18n::Text = text!("the link has expired or was already used — get a new one");

/// What the core remembers of each proxy, in this process only: the version its management answers carry, a
/// management key it refused, and the quota calls it does not serve.
#[derive(Default)]
struct Memo {
    /// `X-CPA-VERSION` of the last management answer, by address
    versions: HashMap<String, String>,
    /// a refusal of management: by `refusal_key` → until when it holds, and what the page is told
    refused: HashMap<String, (Instant, crate::i18n::Said)>,
    /// no `quota/fetch` at all (by address), or no quota provider for a provider's sign-ins (by address and provider)
    quota_off: HashMap<String, Instant>,
    /// a quota reading of a sign-in: by address and `auth_index` → when read, the `limits` it gave
    quotas: HashMap<String, (Instant, Value)>,
}
fn memo() -> std::sync::MutexGuard<'static, Memo> {
    static M: OnceLock<Mutex<Memo>> = OnceLock::new();
    M.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn quota_unsupported(key: &str) -> bool { memo().quota_off.get(key).map(|t| t.elapsed() < QUOTA_OFF_FOR).unwrap_or(false) }
fn mark_quota_unsupported(key: &str) {
    let mut m = memo();
    // provider names are the proxy's to choose: what has run out goes, the map does not grow with every name it invents
    m.quota_off.retain(|_, at| at.elapsed() < QUOTA_OFF_FOR);
    m.quota_off.insert(key.to_string(), Instant::now());
}
/// A quota reading of the sign-in `idx` at `base` not older than `QUOTA_FRESH_FOR`.
fn quota_cached(base: &str, idx: &str) -> Option<Value> {
    memo().quotas.get(&format!("{base}\n{idx}")).filter(|(at, _)| at.elapsed() < QUOTA_FRESH_FOR).map(|(_, v)| v.clone())
}
fn quota_remember(base: &str, idx: &str, limits: &Value) {
    let mut m = memo();
    m.quotas.retain(|_, (at, _)| at.elapsed() < QUOTA_FRESH_FOR);
    m.quotas.insert(format!("{base}\n{idx}"), (Instant::now(), limits.clone()));
}
/// The version a proxy's management answers named last.
pub fn known_version(base: &str) -> Option<String> { memo().versions.get(base).cloned() }
/// A target as far as a refusal goes: the app, its address and a digest of its key (the key itself is not kept).
fn refusal_key(t: &MgmtTarget) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(t.key.as_deref().unwrap_or("").as_bytes());
    format!("{}\n{}\n{}", t.app, t.base, digest.iter().map(|b| format!("{b:02x}")).collect::<String>())
}
/// What the page is told while a refusal of management to this target holds.
fn key_refused(t: &MgmtTarget) -> Option<crate::i18n::Said> {
    let mut m = memo();
    let k = refusal_key(t);
    match m.refused.get(&k) {
        Some((until, why)) if Instant::now() < *until => Some(why.clone()),
        Some(_) => { m.refused.remove(&k); None }
        None => None,
    }
}
/// A refusal of management in the owner's words, and how long it holds (internal/api/handlers/management/handler.go
/// 418–503): a refused key (401) counts toward the proxy's ban after 5 — not sent again for 30 minutes; the ban itself
/// (403 "IP banned … Try again in <d>") — for the time it names, at most 30 minutes; management closed to other addresses
/// or without a key at the proxy (403, counted nowhere) — a minute, the owner may be fixing it; any other 403 is not the
/// proxy's key check but something in front of it — a minute. None — not a refusal.
fn refusal(status: u16, v: &Value) -> Option<(Duration, crate::i18n::Said)> {
    let e = v.get("error").and_then(|e| e.as_str()).unwrap_or("").trim();
    match status {
        401 => Some((KEY_REFUSED_FOR, MSG_KEY_REFUSED.into())),
        403 if e == "remote management disabled" => Some((REFUSED_BRIEFLY, said!("the proxy does not accept management from other addresses (remote-management.allow-remote) — turn it on in the proxy settings"))),
        403 if e == "remote management key not set" => Some((REFUSED_BRIEFLY, said!("the proxy has no management key set (remote-management.secret-key) — set it in the proxy settings"))),
        403 if e.starts_with("IP banned") => {
            let left = e.split_once("Try again in").and_then(|(_, d)| go_duration(d.trim().trim_end_matches('.'))).unwrap_or(KEY_REFUSED_FOR).min(KEY_REFUSED_FOR);
            Some((left, said!("{MSG_KEY_REFUSED}; after failed attempts the proxy has closed management to this address for another {} min", left.as_secs().div_ceil(60).max(1))))
        }
        403 => {
            let said: String = e.chars().filter(|c| !c.is_control()).collect();
            let said = said.trim();
            Some((REFUSED_BRIEFLY, if !said.is_empty() && e.chars().count() <= 120 { said!("the proxy refused management (HTTP 403): {said}") } else { said!("the proxy refused management (HTTP 403)") }))
        }
        _ => None,
    }
}
/// A Go duration as `time.Duration.String()` writes it: `29m58s`, `1h0m0s`, `1m5s`, `45s`, `1.5s`, `300ms`.
fn go_duration(s: &str) -> Option<Duration> {
    let (mut total, mut num, mut any) = (0f64, String::new(), false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' { num.push(c); continue }
        let mut unit = c.to_string();
        while let Some(&n) = chars.peek() { if n.is_ascii_digit() || n == '.' { break } unit.push(n); chars.next(); }
        let n: f64 = num.parse().ok()?;
        num.clear();
        total += n * match unit.as_str() { "h" => 3600.0, "m" => 60.0, "s" => 1.0, "ms" => 1e-3, "us" | "µs" => 1e-6, "ns" => 1e-9, _ => return None };
        any = true;
    }
    (any && num.is_empty() && total.is_finite()).then(|| Duration::from_secs_f64(total))
}
/// A management answer seen: its version is kept; a refusal (401/403, `refusal`) holds the target off for its time.
fn note_answer(t: &MgmtTarget, status: u16, headers: &reqwest::header::HeaderMap, body: &Value) {
    let mut m = memo();
    if let Some(v) = headers.get("x-cpa-version").and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty()) { m.versions.insert(t.base.clone(), v.chars().take(64).collect()); }
    if let Some((hold, why)) = refusal(status, body) { m.refused.insert(refusal_key(t), (Instant::now() + hold, why)); }
}

/// `v8.1.15`, `8.1.15`, `v8.1.15-3-gabc1234` (a build from git) or the Plus fork's `v8.0.56-0` → (8, 1, 15); `dev` → None.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let s = v.trim().trim_start_matches(['v', 'V']);
    let core = s.split(|c: char| !c.is_ascii_digit() && c != '.').next()?;
    let mut it = core.split('.');
    let major = it.next()?.parse().ok()?;
    Some((major, it.next().and_then(|x| x.parse().ok()).unwrap_or(0), it.next().and_then(|x| x.parse().ok()).unwrap_or(0)))
}

/// The providers a proxy of `version` offers: one that came later (`min_version`) is left out; an unknown version (no
/// header, a build without one) leaves all — the start then says what is missing.
pub fn providers_for(version: Option<&str>) -> Vec<Value> {
    let have = version.and_then(parse_version);
    builtin_providers().into_iter().filter(|p| match (have, p.get("min_version").and_then(|m| m.as_str()).and_then(parse_version)) { (Some(h), Some(min)) => h >= min, _ => true }).collect()
}

/// The context window and output limit of a `/v1/models` entry in the Anthropic format. The exact pair the proxy fills in
/// when its catalog has neither (`PROXY_DEFAULT_WINDOW`) is not the model's: unknown, the product's own table decides.
fn model_window(m: &Value) -> (Option<u64>, Option<u64>) {
    let (ctx, out) = (m.get("max_input_tokens").and_then(|c| c.as_u64()), m.get("max_tokens").and_then(|c| c.as_u64()));
    if (ctx, out) == (Some(PROXY_DEFAULT_WINDOW.0), Some(PROXY_DEFAULT_WINDOW.1)) { (None, None) } else { (ctx, out) }
}

/// A plugin of the proxy's store that gives a provider sign-in: known by its name, or tagged `oauth` / `login`.
fn store_plugin_signs_in(p: &Value) -> bool {
    let id = p.get("id").and_then(|i| i.as_str()).unwrap_or("").to_ascii_lowercase();
    let tagged = p.get("tags").and_then(|t| t.as_array()).map(|t| t.iter().filter_map(|x| x.as_str()).any(|x| matches!(x.to_ascii_lowercase().as_str(), "oauth" | "login" | "sign-in"))).unwrap_or(false);
    ["gemini", "copilot", "qwen", "iflow"].iter().any(|k| id.contains(k)) || tagged
}

/// The loopback address a sign-in link sends the browser back to (its `redirect_uri`): the one the owner will paste.
fn link_redirect(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url).ok()?;
    let r = u.query_pairs().find(|(k, _)| k == "redirect_uri")?.1.into_owned();
    let ru = reqwest::Url::parse(&r).ok()?;
    matches!(ru.host_str()?, "localhost" | "127.0.0.1" | "[::1]").then_some(r)
}

/// The most bytes of one answer of a proxy the core reads (its lists of sign-ins, plugins, the plugin store, models).
const PROXY_BODY_MAX: usize = 8 << 20;
/// An answer of a proxy: what answers there — the proxy, a plugin inside it, something in front of an external one — is
/// read within `PROXY_BODY_MAX` bytes and the value budget of an adapter's JSON; not JSON — its text, cut.
async fn proxy_body(resp: reqwest::Response) -> Result<Value> {
    let declared = resp.content_length();
    let bytes = match crate::agentd::collect_capped(resp.bytes_stream(), declared, PROXY_BODY_MAX).await {
        Ok(b) => b,
        Err(crate::agentd::BodyError::TooLarge) => bail!(said!("the proxy's answer is over the limit of {} MiB", PROXY_BODY_MAX >> 20)),
        // a body cut short reads as an empty one, as before
        Err(crate::agentd::BodyError::Read(_)) => Vec::new(),
    };
    Ok(crate::agentd::bounded_json(&bytes, crate::agentd::JSON_NODES_MAX).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).chars().take(2000).collect())))
}

#[derive(Debug, Clone)]
pub struct MgmtTarget {
    pub app: String,
    pub title: String,
    pub kind: &'static str,
    pub base: String,
    pub key: Option<String>,
    pub api_key: Option<String>,
}

/// Built-in providers of the proxy: the route `GET /v0/management/<id>-auth-url`, or
/// for one the proxy starts only through its v8 API (`v8`: `GET /v8/management/oauth/auth-url?provider=<id>`),
/// the flow type and the address the provider redirects the browser to after sign-in (it
/// is pasted back; the start answer names the real one when the link carries it). `min_version` — the first proxy version
/// known to have the provider: an older one is not offered it (`providers_for`). Plugins are fetched from
/// `/v0/management/plugins`.
pub fn builtin_providers() -> Vec<Value> {
    vec![
        // the proxy's own OAuth links (sign in in the browser, then the localhost:<port>/… address from the address bar) — the
        // main way, as in the proxy panel (the owner's wish); device/page codes through the core's flows are the fallbacks
        json!({ "id": "codex", "title": "ChatGPT (Codex)", "flow": "callback", "callback": "http://localhost:1455/auth/callback", "models": "GPT-6.x / GPT-5.6" }),
        json!({ "id": "anthropic", "title": "Claude", "flow": "callback", "callback": "http://localhost:54545/callback", "models": "Claude Opus / Sonnet / Fable" }),
        json!({ "id": "antigravity", "title": "Antigravity (Google)", "flow": "callback", "callback": "http://localhost:51121/oauth-callback", "models": t!("Gemini 4 Hydrogen / Gemini 3.x via Antigravity") }),
        json!({ "id": "kimi", "title": "Kimi (Moonshot)", "flow": "device", "models": "Kimi K2 / K3" }),
        json!({ "id": "xai", "title": "xAI Grok", "flow": "device", "models": "Grok 4.x" }),
        // Devin's page takes only http://127.0.0.1:<the proxy's port>/callback (auth_files_devin_oauth.go,
        // devinCallbackURL) — 8317 is the bundled app's port; another proxy's is read from its link
        json!({ "id": "devin", "title": "Devin", "flow": "callback", "callback": "http://127.0.0.1:8317/callback", "min_version": "8.0.0", "models": t!("SWE-2 / GPT-6 / Claude via Devin") }),
        json!({ "id": "codex-device", "title": t!("ChatGPT (Codex) · device code"), "flow": "device", "core": true, "models": "GPT-6.x / GPT-5.6" }),
        json!({ "id": "anthropic-code", "title": t!("Claude · code from the page"), "flow": "code", "core": true, "models": "Claude Opus / Sonnet / Fable" }),
        json!({ "id": "kimi-ai", "title": "Kimi.ai", "flow": "device", "since": "v8", "min_version": "8.0.0", "models": t!("Kimi via kimi.ai") }),
        json!({ "id": "meta", "title": "Meta Muse", "flow": "device", "since": "v8", "min_version": "8.0.0", "models": "Muse Spark / Wonder / Ember" }),
        // built in since 8.1.5 (8.1.0 has it not); started only through the v8 API — status and cancel are the shared ones
        json!({ "id": "copilot", "title": "GitHub Copilot", "flow": "device", "since": "v8.1.5", "min_version": "8.1.5", "v8": true, "models": t!("Claude / GPT / Gemini via Copilot") }),
    ]
}

/// To clients of the Anthropic format (a `/v1/models` request with `anthropic-version`) the proxy returns non-Claude
/// models under the name `claude-fable-5-dd-<id reversed>` and
/// translates such a name back itself on request. These are not duplicates: behind them are GPT (Codex), Gemini, Kimi,
/// Grok, Devin. The real id — for the menu and for the OpenAI format (simple chat, Codex); Claude Code with
/// ANTHROPIC_BASE_URL accepts the real id too.
pub const CLOAK_PREFIX: &str = "claude-fable-5-dd-";
pub fn real_model_id(id: &str) -> String {
    match id.strip_prefix(CLOAK_PREFIX) { Some(enc) if !enc.is_empty() => enc.chars().rev().collect(), _ => id.to_string() }
}

/// Channel (the proxy's account type) when there is no account list (a gate without a management key): the account
/// prefix in the id (`devin/…`) or the model owner.
pub fn guess_channel(real: &str, owned_by: &str) -> String {
    if let Some((pfx, _)) = real.split_once('/') { if !pfx.is_empty() { return pfx.to_ascii_lowercase(); } }
    match owned_by.trim() { "anthropic" => "claude", "openai" => "codex", "moonshot" => "kimi", "google" => "gemini", "" => "other", o => o }.to_string()
}

/// Models that per the proxy's catalog are served by several channels. In the
/// gate list such a model has one `owned_by` (the last registered), so without an account list the channel is added from
/// the table.
const SHARED_MODELS: &[(&str, &str)] = &[("claude-sonnet-4-6", "antigravity"), ("claude-opus-4-6-thinking", "antigravity"), ("gpt-oss-120b-medium", "antigravity")];

/// Model channels in a gate without a management key: by id/owner, plus Claude Code for regular `claude-*` if the gate has
/// such a channel, plus the shared models from the proxy's catalog (Sonnet 4.6 and Opus 4.6 Thinking at Antigravity).
pub fn guess_channels(real: &str, owned_by: &str, present: &std::collections::HashSet<String>) -> Vec<String> {
    let mut v = vec![guess_channel(real, owned_by)];
    let add = |v: &mut Vec<String>, ch: &str| if present.contains(ch) && !v.iter().any(|x| x == ch) { v.push(ch.to_string()); };
    if real.starts_with("claude-") && !real.contains('/') && !real.ends_with("-thinking") { add(&mut v, "claude"); }
    for (id, ch) in SHARED_MODELS { if real == *id { add(&mut v, ch); } }
    v
}

/// Channel label in the model menu.
pub fn channel_title(key: &str) -> String {
    match key {
        "claude" => "Claude Code".into(), "codex" => "Codex · ChatGPT".into(), "antigravity" => "Antigravity".into(), "gemini" | "gemini-cli" => "Gemini".into(),
        "aistudio" => "AI Studio".into(), "vertex" => "Vertex AI".into(), "kimi" => "Kimi".into(), "xai" | "grok" => "Grok · xAI".into(), "devin" => "Devin".into(),
        "meta" => "Meta Muse".into(), "copilot" => "GitHub Copilot".into(),
        "qwen" => "Qwen".into(), "iflow" => "iFlow".into(), "other" => "Other".into(),
        k => { let mut c = k.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }
    }
}

/// Channel order in the menu: the Claude Code and Codex
/// subscriptions first.
pub fn channel_rank(key: &str) -> usize { ["claude", "codex", "antigravity", "gemini", "gemini-cli", "kimi", "xai", "grok", "devin"].iter().position(|k| *k == key).unwrap_or(50) }

/// Model kind: only `chat` goes into the chat menus; images, video, speech (TTS / transcription), music, embeddings and
/// special-purpose models are listed in the catalog but hidden by default. Special-purpose (by the proxy's catalog, each
/// asked once): robotics, computer use and custom tools previews; Deep Research and the Antigravity previews of the Google
/// channel — they answer a chat request "This model only supports Interactions API"; Antigravity's tab-completion models (a
/// 16k window); Codex's own reviewer.
pub fn model_kind(real: &str) -> &'static str {
    let l = real.to_ascii_lowercase();
    let base = l.rsplit('/').next().unwrap_or(&l);
    if l.contains("video") { "video" }
    else if l.contains("image") || l.contains("imagine") || l.contains("nano-banana") { "image" }
    else if l.contains("-tts") || l.ends_with("tts") { "tts" }
    else if l.contains("transcribe") || l.contains("-audio") || l.contains("whisper") || l.contains("speech") || base.starts_with("lyria") || l.contains("music") { "audio" }
    else if l.contains("embed") { "embedding" }
    else if l.contains("robotics") || l.contains("computer-use") || l.contains("customtools") || l.contains("-live") || l.contains("realtime")
        || l.contains("deep-research") || base.starts_with("antigravity-preview") || base.starts_with("tab_") || base.starts_with("tab-") || l.contains("auto-review") { "special" }
    else { "chat" }
}

/// Words after the vendor that are a size, a speed or a generic label, not a product line.
const TIER_WORDS: &[&str] = &["flash", "pro", "lite", "mini", "ultra", "max", "fast", "plus", "turbo", "chat", "large", "medium", "small", "high", "low"];

/// Model family for grouping inside a channel: the vendor word and the first version number of the id
/// (`gemini-3.8-flash-high` → "Gemini 3.8", `devin/gemini-3-5-flash` → "Gemini 3.5", `claude-fable-5-1` → "Claude Fable 5.1",
/// `gpt-6-astra` → "GPT 6", `gemini-flash-latest` → "Gemini latest"); `family_rank` orders families newest first. A word
/// between a known vendor and the version names a product line of its own unless it is a tier (`TIER_WORDS`):
/// `gpt-image-2.5` → "GPT Image 2.5" and not a "GPT 2.5" next to GPT 5.6, `gemini-omni-1.1-flash` → "Gemini Omni 1.1",
/// `grok-imagine-video` → "Grok Imagine", `grok-composer-2.5-fast` → "Grok Composer 2.5". The app repeats the rule for the
/// rows of its price table (`familyOf` in agents/ui/src/lib/api.ts) — change both.
pub fn model_family(real: &str) -> String {
    let id = real.rsplit('/').next().unwrap_or(real).to_ascii_lowercase();
    let segs: Vec<&str> = id.split(|c| c == '-' || c == '_').filter(|s| !s.is_empty()).collect();
    let mut words: Vec<String> = Vec::new();
    let mut version: Option<String> = None;
    let mut i = 0;
    while i < segs.len() {
        let seg = segs[i];
        // a version is digits with an optional dot ("3.8", "5"); sizes like "120b" and dated suffixes (4+ digits) are not
        let is_num = !seg.is_empty() && seg.chars().all(|c| c.is_ascii_digit() || c == '.') && seg.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false);
        if is_num {
            if seg.chars().all(|c| c.is_ascii_digit()) && seg.len() >= 4 { break }
            let mut v = seg.to_string();
            if !seg.contains('.') { if let Some(next) = segs.get(i + 1) { if next.len() <= 2 && next.chars().all(|c| c.is_ascii_digit()) { v = format!("{seg}.{next}"); } } }
            version = Some(v);
            break;
        }
        if seg == "latest" || seg == "preview" { break }
        if words.len() < 2 { words.push(seg.to_string()); }
        i += 1;
    }
    if words.is_empty() { return "Other".into() }
    let cap = |w: &str| -> String { match w { "gpt" => "GPT".into(), "o" => "o".into(), "glm" => "GLM".into(), "oss" => "OSS".into(), "tts" => "TTS".into(), _ => { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() } } };
    // "claude-fable-5" → Claude Fable 5; "gemini-flash-latest" → Gemini latest; "gpt-6-astra" → GPT 6; "gpt-image-2" → GPT Image 2
    let known_vendor = matches!(words[0].as_str(), "gemini" | "gpt" | "grok" | "kimi" | "qwen" | "glm" | "deepseek" | "mistral" | "llama" | "o");
    let line = words.len() == 2 && words[1].chars().all(|c| c.is_ascii_alphabetic()) && !TIER_WORDS.contains(&words[1].as_str());
    let name = if words.len() == 1 || (known_vendor && !line) { cap(&words[0]) } else { format!("{} {}", cap(&words[0]), cap(&words[1])) };
    match version { Some(v) => format!("{name} {v}"), None => if id.contains("latest") { format!("{name} latest") } else { name } }
}

/// Newest family first inside a channel: by the version number in the family name, then by name.
pub fn family_rank(family: &str) -> (std::cmp::Reverse<u64>, String) {
    let ver: f64 = family.rsplit(' ').next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (std::cmp::Reverse((ver * 100.0) as u64), family.to_string())
}

impl Service {
    /// llm provider apps with Management API access. An external one without a management key is returned too (`managed: false`)
    /// so the UI can hint where to get the key.
    pub async fn gate_targets(&self) -> Result<Vec<(MgmtTarget, bool)>> {
        let mut out = Vec::new();
        for a in self.store.list_apps()? {
            if !a.manifest.provides.iter().any(|c| c == "llm") { continue; }
            let scope = format!("app:{}", a.name);
            if a.manifest.kind == AppKind::External {
                let Ok((url, api_key)) = self.external_target(&a) else { continue };
                let key = self.store.get_secret(&scope, "LLM_EXTERNAL_MANAGEMENT_KEY")?.filter(|k| !k.trim().is_empty());
                let managed = key.is_some();
                out.push((MgmtTarget { app: a.name.clone(), title: format!("{} · {}", a.manifest.title.clone().unwrap_or_else(|| a.name.clone()), url), kind: "external", base: url, key, api_key }, managed));
            } else {
                let Some(key) = self.store.get_secret(&scope, "GATE_MANAGEMENT_KEY")?.filter(|k| !k.trim().is_empty()) else { continue };
                let api_key = self.store.get_secret(&scope, "GATE_API_KEY")?.filter(|k| !k.trim().is_empty());
                let container = format!("{}-{}-1", a.name, a.manifest.endpoint.service);
                let base = match self.docker.container_ip(&container, &a.network()).await {
                    Ok(ip) => format!("http://{ip}:{}", a.manifest.endpoint.port),
                    Err(e) => { tracing::warn!("gate {}: the address of the container: {e:#}", a.name); continue }
                };
                out.push((MgmtTarget { app: a.name.clone(), title: t!("{} · local", a.manifest.title.clone().unwrap_or_else(|| a.name.clone())), kind: "local", base, key: Some(key), api_key }, true));
            }
        }
        Ok(out)
    }

    async fn gate_target(&self, app: &str) -> Result<MgmtTarget> {
        let (t, managed) = self.gate_targets().await?.into_iter().find(|(t, _)| t.app == app).ok_or_else(|| anyhow!(said!("llm provider {app} not found")))?;
        if !managed { bail!(said!("{app} has no management key (Management API): set it in the app settings")); }
        Ok(t)
    }

    /// Management API call: status and body (JSON or text). A target whose key the proxy refused is not called again
    /// while the refusal holds (`KEY_REFUSED_FOR`) — the call fails with the reason instead; every answer leaves the
    /// proxy's version (`note_answer`).
    async fn mgmt(&self, t: &MgmtTarget, method: reqwest::Method, path: &str, body: Option<Value>, timeout_s: u64) -> Result<(u16, Value)> {
        if let Some(why) = key_refused(t) { bail!(why) }
        // whatever answers at the proxy's address — a plugin inside it, something in front of an external one — must not
        // steer the core: a redirect is not followed (a 307 would re-send this very request, method and body, wherever
        // it points — the core's own loopback API included), it is an error (as for adapters and apps)
        let http = crate::agentd::http_client(std::time::Duration::from_secs(timeout_s));
        let mut req = http.request(method, format!("{}{path}", t.base.trim_end_matches('/'))).header("Accept", "application/json");
        if let Some(k) = &t.key { req = req.bearer_auth(k); }
        if let Some(b) = body { req = req.json(&b); }
        let resp = req.send().await.map_err(|e| anyhow!("{}: {e}", t.app))?;
        if resp.status().is_redirection() { bail!(said!("{}: the proxy answered with a redirect ({}) — the core does not follow redirects", t.app, resp.status().as_u16())); }
        let status = resp.status().as_u16(); let headers = resp.headers().clone();
        // the status and the version of an answer too big to read still count (a refusal is a refusal)
        let v = match proxy_body(resp).await { Ok(v) => v, Err(e) => { note_answer(t, status, &headers, &Value::Null); bail!(crate::i18n::Said::of(|| format!("{}: {e}", t.app))) } };
        note_answer(t, status, &headers, &v);
        Ok((status, v))
    }

    fn mgmt_err(status: u16, v: &Value) -> crate::i18n::Said {
        let msg = v.get("error").and_then(|e| e.as_str()).or_else(|| v.get("message").and_then(|m| m.as_str())).map(str::to_string).unwrap_or_else(|| v.as_str().unwrap_or("").chars().take(200).collect());
        match status { 401 | 403 => refusal(status, v).map(|r| r.1).unwrap_or_default(), 404 => said!("no such route in this version of the LLM proxy ({status}) {msg}"), _ => format!("{status} {msg}").into() }.each(|s| s.trim().to_string())
    }

    /// Overview: targets with their sign-ins (auth files), plugins with OAuth and providers that can be added. Per target
    /// also the proxy's `version` (`X-CPA-VERSION`, null while unknown), `key_refused` — its management key was refused
    /// and is not sent again for a while (`error` says why) — and `plugins_enabled`, the proxy's global switch of plugins
    /// (null when the proxy does not say).
    pub async fn gate_auth_overview(&self) -> Result<Value> {
        let mut targets = Vec::new();
        for (t, managed) in self.gate_targets().await? {
            let mut v = json!({ "app": t.app, "title": t.title, "kind": t.kind, "managed": managed, "reachable": false, "key_refused": false, "version": Value::Null, "plugins_enabled": Value::Null, "logins": [], "plugins": [], "store": [], "providers": builtin_providers() });
            if !managed { targets.push(v); continue; }
            if let Some(why) = key_refused(&t) {
                let version = known_version(&t.base);
                v["key_refused"] = json!(true); v["error"] = json!(why.now()); v["providers"] = json!(providers_for(version.as_deref())); v["version"] = json!(version);
                targets.push(v); continue;
            }
            match self.mgmt(&t, reqwest::Method::GET, "/v0/management/auth-files", None, 15).await {
                Ok((200, files)) => {
                    v["reachable"] = json!(true);
                    let files: Vec<Value> = files.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
                    let mut list: Vec<Value> = files.iter().map(|f| {
                        let provider = f.get("provider").and_then(|p| p.as_str()).or_else(|| f.get("type").and_then(|p| p.as_str())).unwrap_or("").to_string();
                        // a Codex sign-in's plan is in the claims of its id token (auth_files.go, extractCodexIDTokenClaims)
                        let plan = f.pointer("/id_token/plan_type").filter(|p| p.is_string()).or_else(|| f.get("plan_type")).cloned().unwrap_or(Value::Null);
                        json!({ "name": f.get("name"), "auth_index": f.get("auth_index"), "provider": provider, "label": f.get("label").and_then(|l| l.as_str()).filter(|l| !l.is_empty()).or_else(|| f.get("email").and_then(|e| e.as_str())), "email": f.get("email"), "status": f.get("status"), "status_message": f.get("status_message"), "disabled": f.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false), "unavailable": f.get("unavailable").and_then(|d| d.as_bool()).unwrap_or(false), "plan": plan,
                            // the proxy has a quota provider (or a declared probe) for this sign-in
                            "quota_supported": f.get("supports_quota").and_then(|s| s.as_bool()).unwrap_or(false) })
                    }).collect();
                    self.gate_quotas(&t, &files, &mut list).await;
                    v["logins"] = json!(list);
                }
                Ok((status, body)) => { v["error"] = json!(Self::mgmt_err(status, &body).now()); v["key_refused"] = json!(status == 401 || status == 403); }
                Err(e) => { v["error"] = json!(format!("{e:#}")); }
            }
            if v["reachable"].as_bool() == Some(true) {
                if let Ok((200, pl)) = self.mgmt(&t, reqwest::Method::GET, "/v0/management/plugins", None, 15).await {
                    // without the global switch no plugin loads, whatever its own one says (plugins.go, ListPlugins)
                    v["plugins_enabled"] = pl.get("plugins_enabled").filter(|e| e.is_boolean()).cloned().unwrap_or(Value::Null);
                    let plugins: Vec<Value> = pl.get("plugins").and_then(|p| p.as_array()).cloned().unwrap_or_default().into_iter().map(|p| json!({
                        "id": p.get("id"), "name": p.pointer("/metadata/name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).or_else(|| p.get("id").and_then(|i| i.as_str())), "version": p.pointer("/metadata/version"),
                        "enabled": p.get("effective_enabled").and_then(|e| e.as_bool()).or_else(|| p.get("enabled").and_then(|e| e.as_bool())).unwrap_or(false),
                        "oauth": p.get("supports_oauth").and_then(|e| e.as_bool()).unwrap_or(false), "provider": p.get("oauth_provider"), "providers": p.get("oauth_providers").cloned().unwrap_or(json!([])),
                    })).collect();
                    v["plugins"] = json!(plugins);
                    let ids: Vec<String> = pl.get("plugins").and_then(|p| p.as_array()).cloned().unwrap_or_default().iter().filter_map(|p| p.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect();
                    // plugin store (GitHub): only those that give a provider sign-in — by name or an `oauth` / `login` tag;
                    // `auth_required` there is not that: the download needs registry credentials (plugin_store.go), passed on
                    if let Ok((200, st)) = self.mgmt(&t, reqwest::Method::GET, "/v0/management/plugin-store", None, 25).await {
                        let store: Vec<Value> = st.get("plugins").and_then(|p| p.as_array()).cloned().unwrap_or_default().into_iter()
                            .filter(store_plugin_signs_in)
                            .map(|p| { let id = p.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string(); json!({ "id": id, "name": p.get("name"), "description": p.get("description"), "version": p.get("version"), "installed": ids.contains(&id), "auth_required": p.get("auth_required").and_then(|a| a.as_bool()).unwrap_or(false), "auth_configured": p.get("auth_configured").and_then(|a| a.as_bool()).unwrap_or(false) }) }).collect();
                        v["store"] = json!(store);
                    }
                }
            }
            let version = known_version(&t.base);
            v["providers"] = json!(providers_for(version.as_deref())); v["version"] = json!(version);
            targets.push(v);
        }
        Ok(json!({ "targets": targets }))
    }

    /// Quotas of the proxy's sign-ins → `limits` of each, windows as for core accounts. Asked only for a sign-in the
    /// list marks `supports_quota` (a quota plugin for its provider, or a declared probe): `POST
    /// /v0/management/quota/fetch {auth_index}` (internal/api/handlers/management/plugin_quota.go,
    /// FetchCredentialQuota). 501 — no quota provider for that sign-in: not an error, that provider is not asked for 10
    /// minutes; a 404 other than "auth not found" — a proxy without the route, not asked for 10 minutes. A sign-in left
    /// without a quota gets the passive observation of its last answers instead (`quota.signals`), `source: "signals"`.
    /// The calls go `QUOTA_PARALLEL` at a time within `QUOTA_BUDGET` for the whole target — those not answered by then
    /// are dropped, their sign-ins left without a reading this time; a reading is reused for `QUOTA_FRESH_FOR`.
    async fn gate_quotas(&self, t: &MgmtTarget, files: &[Value], logins: &mut [Value]) {
        let deadline = tokio::time::Instant::now() + QUOTA_BUDGET;
        let provider_of = |l: &Value| l.get("provider").and_then(|p| p.as_str()).unwrap_or("").to_ascii_lowercase();
        let mut jobs: std::collections::VecDeque<(usize, String, String)> = Default::default();
        for (i, (f, l)) in files.iter().zip(logins.iter_mut()).enumerate() {
            let Some(idx) = f.get("auth_index").and_then(|i| i.as_str()) else { continue };
            if !f.get("supports_quota").and_then(|s| s.as_bool()).unwrap_or(false) { continue }
            if let Some(limits) = quota_cached(&t.base, idx) { l["limits"] = limits; continue }
            jobs.push_back((i, idx.to_string(), format!("{}#{}", t.base, provider_of(l))));
        }
        let mut set = tokio::task::JoinSet::new();
        loop {
            while set.len() < QUOTA_PARALLEL {
                let Some((i, idx, provider_off)) = jobs.pop_front() else { break };
                if quota_unsupported(&t.base) || quota_unsupported(&provider_off) { continue }
                let (me, t) = (self.clone(), t.clone());
                set.spawn(async move { let r = me.mgmt(&t, reqwest::Method::POST, "/v0/management/quota/fetch", Some(json!({ "auth_index": idx })), 15).await; (i, idx, provider_off, r) });
            }
            // the budget spent: the calls still running are dropped with the set
            let Ok(Some(done)) = tokio::time::timeout_at(deadline, set.join_next()).await else { break };
            let Ok((i, idx, provider_off, r)) = done else { continue };
            match r {
                Ok((200, q)) => {
                    let (p, windows) = crate::limits::gate_windows(&q);
                    if !windows.is_empty() || p.is_some() {
                        let limits = json!({ "plan": p.or_else(|| logins[i].get("plan").and_then(|p| p.as_str()).map(str::to_string)), "windows": windows, "source": "quota" });
                        quota_remember(&t.base, &idx, &limits);
                        logins[i]["limits"] = limits;
                    }
                }
                Ok((501, _)) => mark_quota_unsupported(&provider_off),
                Ok((404, body)) if body.get("error").and_then(|e| e.as_str()) != Some("auth not found") => mark_quota_unsupported(&t.base),
                _ => {}
            }
        }
        for (f, l) in files.iter().zip(logins.iter_mut()) {
            if l.get("limits").is_some() { continue }
            let provider = provider_of(l);
            let plan = l.get("plan").and_then(|p| p.as_str()).map(str::to_string);
            let quota = f.get("quota").cloned().unwrap_or(Value::Null);
            let windows = crate::limits::signal_windows(&provider, &quota);
            if !windows.is_empty() { l["limits"] = json!({ "plan": plan, "windows": windows, "source": "signals", "observed_at": quota.get("observed_at") }); }
        }
    }

    /// Sign-in file in the proxy format from OpenAI/Anthropic tokens: (file name,
    /// JSON).
    fn gate_auth_file(provider: &str, tok: &Value) -> Result<(String, Value)> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let expires_in = tok.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3600);
        let access = tok.get("access_token").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("the answer has no access_token")))?;
        let refresh = tok.get("refresh_token").and_then(|v| v.as_str()).unwrap_or("");
        let stamp = crate::accounts::rfc3339_utc(now); let expired = crate::accounts::rfc3339_utc(now + expires_in);
        let safe = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || "@.-_".contains(c) { c } else { '_' }).collect::<String>();
        match provider {
            "codex" => {
                let id_token = tok.get("id_token").and_then(|v| v.as_str()).unwrap_or("");
                let (email, account_id, plan) = crate::accounts::codex_id_claims(id_token);
                let email = email.unwrap_or_default(); let plan = plan.unwrap_or_else(|| "unknown".into());
                let name = if email.is_empty() { format!("codex-{}.json", &stamp[..10]) } else { format!("codex-{}-{}.json", safe(&email), safe(&plan)) };
                Ok((name, json!({ "id_token": id_token, "access_token": access, "refresh_token": refresh, "account_id": account_id.unwrap_or_default(), "last_refresh": stamp, "email": email, "type": "codex", "expired": expired, "plan_type": plan })))
            }
            "claude" => {
                let email = tok.pointer("/account/email_address").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let name = if email.is_empty() { format!("claude-{}.json", &stamp[..10]) } else { format!("claude-{}.json", safe(&email)) };
                let mut v = json!({ "id_token": "", "access_token": access, "refresh_token": refresh, "last_refresh": stamp, "email": email, "type": "claude", "expired": expired });
                if let Some(u) = tok.pointer("/account/uuid").and_then(|x| x.as_str()) { v["account_uuid"] = json!(u); }
                if let Some(u) = tok.pointer("/organization/uuid").and_then(|x| x.as_str()) { v["organization_uuid"] = json!(u); }
                if let Some(n) = tok.pointer("/organization/name").and_then(|x| x.as_str()) { v["organization_name"] = json!(n); }
                Ok((name, v))
            }
            other => bail!(said!("sign-in file: unknown provider {other}")),
        }
    }

    /// Uploading a sign-in file to the proxy: `POST /v0/management/auth-files?name=<file>.json` with a JSON body (no
    /// multipart).
    async fn upload_auth_file(&self, t: &MgmtTarget, name: &str, body: &Value) -> Result<()> {
        if let Some(why) = key_refused(t) { bail!(why) }
        // no redirects (as `mgmt`): the body is a sign-in file
        let http = crate::agentd::http_client(std::time::Duration::from_secs(20));
        let mut req = http.post(format!("{}/v0/management/auth-files?name={}", t.base.trim_end_matches('/'), urlencoding::encode(name))).header("Content-Type", "application/json").body(serde_json::to_vec(body)?);
        if let Some(k) = &t.key { req = req.bearer_auth(k); }
        let resp = req.send().await.map_err(|e| anyhow!("{}: {e}", t.app))?;
        let status = resp.status().as_u16(); let headers = resp.headers().clone();
        let v = proxy_body(resp).await.unwrap_or(Value::Null);
        note_answer(t, status, &headers, &v);
        if let Some((_, why)) = refusal(status, &v) { bail!(said!("uploading the sign-in file to the proxy: {why}")); }
        if !(200..300).contains(&status) { bail!(said!("uploading the sign-in file to the proxy: {status} — {}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()).chars().filter(|c| !c.is_control()).take(200).collect::<String>())); }
        let _ = self.store.event("account", &t.app, &t!("gate {}: sign-in {name} added", t.app));
        Ok(())
    }

    /// Start a sign-in: ChatGPT and Claude — through the core's flows (the state in the core's pending marked gate), the rest — a link from the
    /// proxy (the `state` lives at the proxy).
    pub async fn gate_auth_start(&self, app: &str, provider: &str) -> Result<Value> {
        let provider = provider.trim().to_ascii_lowercase();
        if provider.is_empty() || !provider.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') { bail!(said!("provider: letters, digits, “-”")); }
        let t = self.gate_target(app).await?;
        if provider == "codex-device" || provider == "anthropic-code" {
            let core_provider = if provider == "codex-device" { "codex" } else { "claude" };
            let mut r = self.oauth_start_for(core_provider, Some(&t.app)).await?;
            let flow = if core_provider == "codex" { "device" } else { "code" };
            r["app"] = json!(t.app); r["provider"] = json!(provider); r["flow"] = json!(flow); r["title"] = json!(if core_provider == "codex" { t!("ChatGPT (Codex) · device code") } else { t!("Claude · code from the page") }); r["core"] = json!(true);
            return Ok(r);
        }
        let cat = builtin_providers().into_iter().find(|p| p.get("id").and_then(|i| i.as_str()) == Some(provider.as_str()));
        // a provider the proxy's version does not have yet is not started there
        if let (Some(c), Some(have)) = (&cat, known_version(&t.base)) {
            if !providers_for(Some(&have)).iter().any(|p| p.get("id") == c.get("id")) {
                bail!(said!("{} appeared in the LLM proxy {}, and {} has {have}: update the proxy", c["title"].as_str().unwrap_or(&provider), c["min_version"].as_str().unwrap_or("?"), t.app));
            }
        }
        // a provider the proxy starts only through its v8 API (copilot) — there; the rest by their v0 routes
        let path = if cat.as_ref().and_then(|c| c.get("v8")).and_then(|x| x.as_bool()) == Some(true) { format!("/v8/management/oauth/auth-url?provider={}", urlencoding::encode(&provider)) } else { format!("/v0/management/{provider}-auth-url") };
        let (status, v) = self.mgmt(&t, reqwest::Method::GET, &path, None, 45).await?;
        if status != 200 { bail!(said!("sign-in {provider}: {}", Self::mgmt_err(status, &v))); }
        let url = v.get("url").and_then(|u| u.as_str()).ok_or_else(|| anyhow!(said!("the proxy did not return a sign-in link")))?.to_string();
        // the link is opened in the owner's browser: an http(s) address only, whatever the proxy — or a plugin in it — names
        if !reqwest::Url::parse(&url).map(|u| matches!(u.scheme(), "https" | "http")).unwrap_or(false) { bail!(said!("the proxy returned a sign-in link that cannot be used")); }
        let state = v.get("state").and_then(|s| s.as_str()).unwrap_or("").to_string();
        let user_code = v.get("user_code").and_then(|c| c.as_str()).map(str::to_string);
        let flow = v.get("flow").and_then(|f| f.as_str()).map(str::to_string).or_else(|| if user_code.is_some() { Some("device".into()) } else { None }).or_else(|| cat.as_ref().and_then(|c| c.get("flow").and_then(|f| f.as_str()).map(str::to_string))).unwrap_or_else(|| "callback".into());
        // the proxy keeps a started sign-in 30 minutes: the page waits as long, a device code no longer than it lives
        let expires_in = v.get("expires_in").and_then(|e| e.as_u64()).unwrap_or(PROXY_SIGN_IN_TTL_SECS).min(PROXY_SIGN_IN_TTL_SECS);
        let callback = link_redirect(&url).map(Value::String).or_else(|| cat.as_ref().and_then(|c| c.get("callback").cloned())).unwrap_or(Value::Null);
        Ok(json!({ "app": t.app, "provider": provider, "url": url, "state": state, "flow": flow, "user_code": user_code, "expires_in": expires_in, "callback": callback, "title": cat.as_ref().and_then(|c| c.get("title").cloned()).unwrap_or(json!(provider)) }))
    }

    /// The owner closed the sign-in dialog: the proxy drops the started sign-in (`DELETE
    /// /v0/management/oauth-session?state=`, auth_files_provider_oauth.go CancelAuthSession) — a device code it polls
    /// stops being polled. A sign-in through the core's own flow runs nothing by itself (it moves only when the page asks)
    /// and is dropped at its own time-out. `cancelled` — whether the proxy had it pending.
    pub async fn gate_auth_cancel(&self, app: &str, state: &str) -> Result<Value> {
        let t = self.gate_target(app).await?;
        let state = state.trim();
        if state.is_empty() || state.len() > 128 { bail!(said!("invalid sign-in state")); }
        if self.oauth_pending(state)?.is_some_and(|p| p.get("gate").and_then(|g| g.as_str()) == Some(app)) { return Ok(json!({ "cancelled": false, "core": true })); }
        let (status, v) = self.mgmt(&t, reqwest::Method::DELETE, &format!("/v0/management/oauth-session?state={}", urlencoding::encode(state)), None, 15).await?;
        match status {
            200 => Ok(json!({ "cancelled": v.get("cancelled").and_then(|c| c.as_bool()).unwrap_or(false) })),
            // a proxy without the route: its sign-in ends with its own time-out
            404 => Ok(json!({ "cancelled": false })),
            _ => bail!(said!("cancelling the sign-in: {}", Self::mgmt_err(status, &v))),
        }
    }

    pub async fn gate_auth_status(&self, app: &str, state: &str) -> Result<Value> {
        let t = self.gate_target(app).await?;
        // sign-in through the core's flow: we poll the Codex device-code ourselves and put the file into the proxy; Claude
        // waits for the code from the page (callback)
        if let Some(p) = self.oauth_pending(state)? {
            if p.get("gate").and_then(|g| g.as_str()) == Some(app) {
                if p.get("provider").and_then(|v| v.as_str()) != Some("codex") { return Ok(json!({ "status": "wait" })); }
                return match self.codex_device_poll(state).await? {
                    crate::accounts::DevicePoll::Wait => Ok(json!({ "status": "wait" })),
                    crate::accounts::DevicePoll::Error(e) => Ok(json!({ "status": "error", "error": e })),
                    crate::accounts::DevicePoll::Done(tok) => { let (name, body) = Self::gate_auth_file("codex", &tok)?; self.upload_auth_file(&t, &name, &body).await?; Ok(json!({ "status": "ok", "file": name })) }
                };
            }
        }
        let (status, v) = self.mgmt(&t, reqwest::Method::GET, &format!("/v0/management/get-auth-status?state={}", urlencoding::encode(state)), None, 15).await?;
        if status != 200 { bail!(said!("the sign-in state: {}", Self::mgmt_err(status, &v))); }
        let st = v.get("status").and_then(|s| s.as_str()).unwrap_or("wait");
        if st == "ok" { let _ = self.store.event("account", app, &t!("gate {app}: the provider sign-in is complete")); }
        Ok(json!({ "status": st, "error": v.get("error") }))
    }

    /// Callback providers: the address the browser was redirected to (`http://localhost:…/…?code=…&state=…`) — to the
    /// proxy.
    pub async fn gate_auth_callback(&self, app: &str, state: &str, redirect_url: &str) -> Result<Value> {
        let t = self.gate_target(app).await?;
        let raw = redirect_url.trim();
        if raw.is_empty() { bail!(said!("paste the address from the browser's address bar")); }
        // Claude through the core's flow: `code#state` from the page → tokens → a
        // sign-in file into the proxy
        if let Some(p) = self.oauth_pending(state)? {
            if p.get("gate").and_then(|g| g.as_str()) == Some(app) && p.get("provider").and_then(|v| v.as_str()) == Some("claude") {
                let (_, tok) = self.oauth_exchange(state, raw).await?;
                let (name, body) = Self::gate_auth_file("claude", &tok)?; self.upload_auth_file(&t, &name, &body).await?;
                return Ok(json!({ "status": "ok", "done": true, "file": name }));
            }
        }
        // the sign-in the pasted address belongs to is the one its own state names (as the core's own sign-ins take it):
        // the owner may have asked for a link twice and signed in through the first. The proxy prefers the body's state
        // to the address's own (oauth_callback.go), so that one is sent — never the page's latest, which would exchange
        // this code against another session; the proxy keeps each started session by its state and checks it itself
        // (unknown, completed, another provider). An address without a state goes with the page's.
        let mut used = state.trim().to_string();
        if let Some(q) = raw.split_once('?').map(|(_, q)| q.split('#').next().unwrap_or(q)) {
            let own = q.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == "state").map(|(_, v)| urlencoding::decode(v).map(|c| c.into_owned()).unwrap_or_else(|_| v.to_string()));
            if let Some(o) = own.map(|o| o.trim().to_string()).filter(|o| !o.is_empty()) { used = o; }
            if !q.split('&').any(|kv| kv.starts_with("code=") || kv.starts_with("error=")) { bail!(said!("the address has no code — copy the whole address as it is shown after the sign-in")); }
        }
        let body = if raw.starts_with("http://") || raw.starts_with("https://") { json!({ "state": used, "redirect_url": raw }) } else { json!({ "state": used, "code": raw }) };
        let (status, v) = self.mgmt(&t, reqwest::Method::POST, "/v0/management/oauth-callback", Some(body), 15).await?;
        let why = v.get("error").and_then(|e| e.as_str()).unwrap_or("");
        // a session the proxy no longer has, or one already done (oauth_callback.go: 404 unknown or expired, 409
        // completed / not pending)
        if status == 404 || (status == 409 && (why == "oauth flow is already completed" || why == "oauth flow is not pending")) { bail!(MSG_LINK_STALE); }
        if status != 200 { bail!(crate::i18n::Said::of(|| format!("callback: {}", Self::mgmt_err(status, &v)))); }
        Ok(json!({ "status": v.get("status").and_then(|s| s.as_str()).unwrap_or("ok"), "done": false, "state": used }))
    }

    pub async fn gate_login_delete(&self, app: &str, name: &str) -> Result<()> {
        let t = self.gate_target(app).await?;
        if name.trim().is_empty() || name.contains('/') || name.contains("..") { bail!(said!("invalid name of the sign-in file")); }
        let (status, v) = self.mgmt(&t, reqwest::Method::DELETE, &format!("/v0/management/auth-files?name={}", urlencoding::encode(name)), None, 15).await?;
        if !(200..300).contains(&status) { bail!(said!("deleting the sign-in: {}", Self::mgmt_err(status, &v))); }
        let _ = self.store.event("account", app, &t!("gate {app}: sign-in {name} deleted"));
        Ok(())
    }

    pub async fn gate_login_disabled(&self, app: &str, name: &str, disabled: bool) -> Result<Value> {
        let t = self.gate_target(app).await?;
        let (status, v) = self.mgmt(&t, reqwest::Method::PATCH, "/v0/management/auth-files/status", Some(json!({ "name": name, "disabled": disabled })), 15).await?;
        if !(200..300).contains(&status) { bail!(said!("the status of the sign-in: {}", Self::mgmt_err(status, &v))); }
        Ok(json!({ "name": name, "disabled": disabled }))
    }

    /// Proxy models (`/v1/models` with the API key): for a project — only its llm provider, otherwise all targets.
    /// Models by gate accounts (Management API, `auth-files` → `auth-files/models`): real id → the channels that serve
    /// it. None — the gate has no management key or it is unavailable.
    async fn models_by_channel(&self, t: &MgmtTarget) -> Option<std::collections::HashMap<String, Vec<String>>> {
        t.key.as_ref()?;
        let (st, files) = self.mgmt(t, reqwest::Method::GET, "/v0/management/auth-files", None, 15).await.ok()?;
        if st >= 400 { return None; }
        let mut map: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
        for f in files.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default() {
            if f.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false) { continue; }
            let Some(name) = f.get("name").and_then(|n| n.as_str()) else { continue };
            let ch = f.get("provider").and_then(|p| p.as_str()).or_else(|| f.get("type").and_then(|p| p.as_str())).unwrap_or("other").trim().to_ascii_lowercase();
            let Ok((200, ms)) = self.mgmt(t, reqwest::Method::GET, &format!("/v0/management/auth-files/models?name={}", urlencoding::encode(name)), None, 15).await else { continue };
            for m in ms.get("models").and_then(|m| m.as_array()).cloned().unwrap_or_default() {
                if let Some(id) = m.get("id").and_then(|i| i.as_str()) { let e = map.entry(id.to_string()).or_default(); if !e.contains(&ch) { e.push(ch.clone()); } }
            }
        }
        Some(map)
    }

    /// Models of a gate app for the menu: the `/v1/models` list in the Anthropic format (context window and name), the id
    /// translated to the real one (`listed` — as the proxy returned it), the channel by accounts or by id/owner, the kind.
    /// A model served by several channels (Sonnet at Claude Code and at Antigravity) gets an entry per channel; the order
    /// is by channels.
    pub async fn gate_model_list(&self, t: &MgmtTarget) -> Vec<Value> {
        // no redirects (as `mgmt`): the request carries the client key
        let http = crate::agentd::http_client(std::time::Duration::from_secs(10));
        let mut req = http.get(format!("{}/v1/models", t.base.trim_end_matches('/'))).header("Accept", "application/json").header("anthropic-version", "2023-06-01");
        if let Some(k) = &t.api_key { req = req.bearer_auth(k).header("x-api-key", k); }
        let models: Vec<Value> = match req.send().await {
            Ok(r) if r.status().is_success() => proxy_body(r).await.ok().and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned()).unwrap_or_default(),
            Ok(r) => { tracing::warn!("gate {}: /v1/models {}", t.app, r.status()); Vec::new() }
            Err(e) => { tracing::warn!("gate {}: /v1/models {e}", t.app); Vec::new() }
        };
        let by_ch = self.models_by_channel(t).await;
        // channels that exist in this gate at all (by owners) — for the shared models table
        let present: std::collections::HashSet<String> = models.iter().filter_map(|m| { let id = m.get("id").and_then(|i| i.as_str())?; Some(guess_channel(&real_model_id(id), m.get("owned_by").and_then(|o| o.as_str()).unwrap_or(""))) }).collect();
        let mut out: Vec<Value> = Vec::new();
        for m in &models {
            let Some(listed) = m.get("id").and_then(|i| i.as_str()) else { continue };
            let real = real_model_id(listed);
            let owned = m.get("owned_by").and_then(|o| o.as_str()).unwrap_or("");
            let chans = by_ch.as_ref().and_then(|mp| mp.get(&real).or_else(|| mp.get(listed)).cloned()).filter(|v| !v.is_empty()).unwrap_or_else(|| guess_channels(&real, owned, &present));
            let (context, max_output) = model_window(m);
            for ch in chans {
                out.push(json!({ "id": real, "listed": listed, "owned_by": owned, "type": m.get("type"), "name": m.get("display_name").or_else(|| m.get("name")),
                    "context": context, "max_output": max_output,
                    "provider": ch, "provider_title": channel_title(&ch), "kind": model_kind(&real), "family": model_family(&real) }));
            }
        }
        out.sort_by_key(|v| { let p = v.get("provider").and_then(|p| p.as_str()).unwrap_or("").to_string(); (channel_rank(&p), p) });
        out
    }

    pub async fn gate_models(&self, app: Option<&str>, project: Option<&str>) -> Result<Value> {
        let want: Option<String> = match (app, project) {
            (Some(a), _) => Some(a.to_string()),
            (None, Some(p)) => self.store.list_grants(Some(p))?.into_iter().find(|g| g.capability == "llm").map(|g| g.app),
            _ => None,
        };
        let mut out = Vec::new();
        for (t, _) in self.gate_targets().await? {
            if let Some(w) = &want { if &t.app != w { continue; } }
            let list = self.gate_model_list(&t).await;
            out.push(json!({ "app": t.app, "title": t.title, "models": list }));
        }
        Ok(json!({ "targets": out }))
    }

    pub async fn gate_plugin_install(&self, app: &str, id: &str) -> Result<Value> {
        let t = self.gate_target(app).await?;
        // the id goes into the path of a management call: a plain one only (no `..`)
        if !crate::agentd::plain_id(id) { bail!(said!("invalid plugin identifier")); }
        let (status, v) = self.mgmt(&t, reqwest::Method::POST, &format!("/v0/management/plugin-store/{id}/install"), Some(json!({})), 180).await?;
        if !(200..300).contains(&status) { bail!(said!("installing plugin {id}: {}", Self::mgmt_err(status, &v))); }
        let _ = self.mgmt(&t, reqwest::Method::PATCH, &format!("/v0/management/plugins/{id}/enabled"), Some(json!({ "enabled": true })), 15).await;
        let _ = self.store.event("account", app, &t!("gate {app}: plugin {id} installed"));
        Ok(v)
    }

    /// The proxy's global switch of plugins (`plugins.enabled`, off by default): while
    /// it is off no installed plugin loads, whatever its own switch says. Set through the v8 configuration API
    /// (`PUT /v8/management/config/plugins/enabled`), the only management route that writes
    /// it; the first v8 write moves the proxy's config.yaml to the v8 layout (client keys under `access.api-keys`).
    pub async fn gate_plugins_switch(&self, app: &str, enabled: bool) -> Result<Value> {
        let t = self.gate_target(app).await?;
        let (status, v) = self.mgmt(&t, reqwest::Method::PUT, "/v8/management/config/plugins/enabled", Some(json!(enabled)), 20).await?;
        if status == 404 { bail!(said!("plugins: this version of the LLM proxy cannot be set up through Management API v8 — turn on plugins.enabled in the proxy's config.yaml")); }
        if !(200..300).contains(&status) { bail!(said!("plugins: {}", Self::mgmt_err(status, &v))); }
        let _ = self.store.event("account", app, &t!("gate {app}: plugins {}", if enabled { t!("are on") } else { t!("are off") }));
        Ok(json!({ "app": app, "plugins_enabled": enabled }))
    }

    pub async fn gate_plugin_enabled(&self, app: &str, id: &str, enabled: bool) -> Result<Value> {
        let t = self.gate_target(app).await?;
        // the id goes into the path of a management call: a plain one only, as at the install
        if !crate::agentd::plain_id(id) { bail!(said!("invalid plugin identifier")); }
        let (status, v) = self.mgmt(&t, reqwest::Method::PATCH, &format!("/v0/management/plugins/{id}/enabled"), Some(json!({ "enabled": enabled })), 15).await?;
        if !(200..300).contains(&status) { bail!(said!("plugin {id}: {}", Self::mgmt_err(status, &v))); }
        Ok(json!({ "id": id, "enabled": enabled }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn families_and_kinds() {
        use super::{model_family, model_kind};
        assert_eq!(model_family("gemini-3.8-flash-high"), "Gemini 3.8");
        assert_eq!(model_family("devin/gemini-3-5-flash"), "Gemini 3.5");
        assert_eq!(model_family("gemini-4-argon"), "Gemini 4");
        assert_eq!(model_family("gemini-2.5-computer-use-preview-10-2025"), "Gemini 2.5");
        assert_eq!(model_family("gemini-flash-latest"), "Gemini latest");
        assert_eq!(model_family("claude-fable-5-1"), "Claude Fable 5.1");
        assert_eq!(model_family("claude-sonnet-4-6"), "Claude Sonnet 4.6");
        assert_eq!(model_family("gpt-6-astra"), "GPT 6");
        assert_eq!(model_family("gpt-oss-120b-medium"), "GPT OSS");
        assert_eq!(model_family("grok-4-fast"), "Grok 4");
        // a product line inside a vendor is a family of its own; a tier word is not a line; a word with digits is not a line
        for (id, family) in [("gpt-image-2.5", "GPT Image 2.5"), ("gpt-image-2.6-flare", "GPT Image 2.6"), ("gemini-omni-1.1-flash", "Gemini Omni 1.1"), ("gemini-omni-flash-preview", "Gemini Omni"),
            ("gemini-robotics-er-2-preview", "Gemini Robotics 2"), ("gemini-nano-banana-2.1", "Gemini Nano 2.1"), ("grok-imagine-video-1.5-lite", "Grok Imagine 1.5"), ("grok-imagine-image", "Grok Imagine"),
            ("grok-composer-2.5-fast", "Grok Composer 2.5"), ("grok-build-0.1", "Grok Build 0.1"), ("grok-voice-tts-1.0", "Grok Voice 1.0"), ("grok-tts", "Grok TTS"),
            ("gemini-pro-latest", "Gemini latest"), ("gemini-flash-lite-latest", "Gemini latest"), ("gemini-4-hydrogen-tiered-xhigh", "Gemini 4"), ("gemini-3.8-flash-lite-tts", "Gemini 3.8"),
            ("kimi-k3.1-pro-highspeed", "Kimi"), ("kimi-k2", "Kimi"), ("grok-4.20-0309-reasoning", "Grok 4.20"), ("grok-3-mini-fast", "Grok 3"), ("gpt-6-chat-thinking", "GPT 6"), ("gpt-5.6-luna", "GPT 5.6"),
            ("claude-fable-5-2", "Claude Fable 5.2"), ("claude-haiku-4-5-20251001", "Claude Haiku 4.5"), ("gemma-4-31b-it", "Gemma 4"), ("lyria-3-clip-preview", "Lyria 3"),
            ("deep-research-max-preview-04-2026", "Deep Research"), ("antigravity-preview-latest", "Antigravity latest"), ("tab_flash_lite_preview", "Tab Flash"), ("codex-auto-review", "Codex Auto")] {
            assert_eq!(model_family(id), family, "{id}");
        }
        assert_eq!(model_kind("gemini-3.8-flash-tts"), "tts"); assert_eq!(model_kind("gemini-3.5-transcribe"), "audio");
        assert_eq!(model_kind("gemini-robotics-er-2-preview"), "special"); assert_eq!(model_kind("gemini-3.1-pro-preview-customtools"), "special");
        assert_eq!(model_kind("gemini-3-pro-image"), "image"); assert_eq!(model_kind("gemini-nano-banana-2.1"), "image"); assert_eq!(model_kind("gemini-3.8-flash"), "chat");
        // the lines the proxy added later: music is not a chat; the models of the Interactions API, tab completion and Codex's
        // reviewer are special-purpose; the new chat lines stay chats
        for id in ["lyria-3.5", "lyria-3-clip-preview", "lyria-3-pro-preview"] { assert_eq!(model_kind(id), "audio", "{id}"); }
        for id in ["deep-research-preview-04-2026", "deep-research-max-preview-04-2026", "deep-research-pro-preview-12-2025", "antigravity-preview-latest", "antigravity-preview-09-2026",
            "tab_flash_lite_preview", "tab_jump_flash_lite_preview", "codex-auto-review", "devin/deep-research-preview-04-2026"] { assert_eq!(model_kind(id), "special", "{id}"); }
        for id in ["gemini-4-hydrogen", "gemini-4-hydrogen-tiered-xhigh", "gemini-4-hydrogen-sonar", "gemini-omni-1.1-flash", "gemma-4-31b-it", "claude-fable-5-2", "gpt-6.2-astra", "gpt-6-chat-thinking",
            "grok-4.7", "grok-composer-2.5-fast", "grok-build-0.1", "kimi-k3.1-pro", "antigravity", "devin/tablet-1"] { assert_eq!(model_kind(id), "chat", "{id}"); }
        assert_eq!(model_kind("grok-imagine-video-1.5"), "video"); assert_eq!(model_kind("grok-voice-tts-1.0"), "tts"); assert_eq!(model_kind("gpt-image-2.6-sunburst"), "image");
    }
    #[test]
    fn cloaked_ids_and_channels() {
        use super::*;
        assert_eq!(real_model_id("claude-fable-5-dd-artsa-6-tpg"), "gpt-6-astra");
        assert_eq!(real_model_id("claude-fable-5-dd-elbaf-5-edualc/nived"), "devin/claude-5-fable");
        assert_eq!(real_model_id("claude-fable-5-1"), "claude-fable-5-1");
        assert_eq!(real_model_id("claude-fable-5-dd-"), "claude-fable-5-dd-");
        assert_eq!(guess_channel("devin/gpt-6-sol", "openai"), "devin");
        assert_eq!(guess_channel("gpt-6-astra", "openai"), "codex");
        assert_eq!(guess_channel("claude-sonnet-4-6", "anthropic"), "claude");
        assert_eq!(guess_channel("claude-opus-4-6-thinking", "antigravity"), "antigravity");
        assert_eq!(guess_channel("kimi-k2.6", "moonshot"), "kimi");
        assert_eq!(guess_channel("grok-4.7", "xai"), "xai");
        let present: std::collections::HashSet<String> = ["claude", "antigravity", "codex"].iter().map(|s| s.to_string()).collect();
        assert_eq!(guess_channels("claude-sonnet-4-6", "antigravity", &present), vec!["antigravity", "claude"]);
        assert_eq!(guess_channels("claude-sonnet-4-6", "anthropic", &present), vec!["claude", "antigravity"]);
        assert_eq!(guess_channels("claude-opus-4-6-thinking", "antigravity", &present), vec!["antigravity"]);
        assert_eq!(guess_channels("devin/claude-opus-4-6", "anthropic", &present), vec!["devin"]);
        assert_eq!(guess_channels("claude-sonnet-4-6", "anthropic", &["claude".to_string()].into_iter().collect()), vec!["claude"]);
        assert_eq!(channel_title("codex"), "Codex · ChatGPT"); assert_eq!(channel_title("zhipu"), "Zhipu");
        assert!(channel_rank("claude") < channel_rank("codex") && channel_rank("codex") < channel_rank("devin") && channel_rank("devin") < channel_rank("zhipu"));
        assert_eq!(model_kind("gpt-image-2"), "image"); assert_eq!(model_kind("grok-imagine-video-1.5"), "video"); assert_eq!(model_kind("gpt-6-sol"), "chat");
    }
    use super::*;
    #[test]
    fn sign_in_files() {
        let payload = serde_json::to_vec(&json!({ "email": "u@example.com", "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1", "chatgpt_plan_type": "plus" } })).unwrap();
        let b64 = |b: &[u8]| { const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"; let mut o = String::new(); for ch in b.chunks(3) { let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32; o.push(T[(n >> 18) as usize & 63] as char); o.push(T[(n >> 12) as usize & 63] as char); if ch.len() > 1 { o.push(T[(n >> 6) as usize & 63] as char); } if ch.len() > 2 { o.push(T[n as usize & 63] as char); } } o };
        let jwt = format!("h.{}.s", b64(&payload));
        let (name, v) = Service::gate_auth_file("codex", &json!({ "id_token": jwt, "access_token": "at", "refresh_token": "rt", "expires_in": 3600 })).unwrap();
        assert_eq!(name, "codex-u@example.com-plus.json"); assert_eq!(v["type"], "codex"); assert_eq!(v["account_id"], "acc-1"); assert_eq!(v["email"], "u@example.com"); assert!(v["expired"].as_str().unwrap().ends_with('Z'));
        let (name, v) = Service::gate_auth_file("claude", &json!({ "access_token": "sk-ant-oat01-x", "refresh_token": "r", "expires_in": 28800, "account": { "email_address": "c@example.com", "uuid": "u1" }, "organization": { "uuid": "o1", "name": "Org" } })).unwrap();
        assert_eq!(name, "claude-c@example.com.json"); assert_eq!(v["type"], "claude"); assert_eq!(v["organization_name"], "Org"); assert_eq!(v["account_uuid"], "u1");
    }

    #[test]
    fn providers_catalog() {
        let p = builtin_providers();
        assert!(p.iter().any(|x| x["id"] == "antigravity" && x["flow"] == "callback" && x["callback"].as_str().unwrap().contains("51121")));
        assert!(p.iter().any(|x| x["id"] == "kimi" && x["flow"] == "device"));
        assert!(p.iter().any(|x| x["id"] == "codex" && x["callback"].as_str().unwrap().contains("1455")));
        assert_eq!(p[0]["id"], "codex"); assert_eq!(p[1]["id"], "anthropic"); assert!(p.iter().any(|x| x["id"] == "codex-device" && x["core"] == true));
    }

    /// The providers of the proxy 8.1.15: Devin signs in
    /// by a callback to the proxy's own port, Copilot by a device code started through the v8 API only, Meta's models are
    /// Muse; a proxy older than a provider is not offered it, an unknown version is offered all.
    #[test]
    fn providers_of_the_proxy_8_1_15_and_its_versions() {
        let p = builtin_providers();
        let ids: Vec<&str> = p.iter().filter(|x| x.get("core").is_none()).filter_map(|x| x["id"].as_str()).collect();
        assert_eq!(ids, vec!["codex", "anthropic", "antigravity", "kimi", "xai", "devin", "kimi-ai", "meta", "copilot"]);
        let get = |id: &str| p.iter().find(|x| x["id"] == id).unwrap().clone();
        let devin = get("devin");
        assert_eq!((devin["flow"].as_str(), devin["callback"].as_str()), (Some("callback"), Some("http://127.0.0.1:8317/callback")));
        let copilot = get("copilot");
        assert_eq!((copilot["flow"].as_str(), copilot["v8"].as_bool(), copilot["min_version"].as_str()), (Some("device"), Some(true), Some("8.1.5")));
        let meta = get("meta");
        assert_eq!(meta["title"], "Meta Muse"); assert!(meta["models"].as_str().unwrap().contains("Muse"));
        assert_eq!(channel_title("meta"), "Meta Muse"); assert_eq!(channel_title("copilot"), "GitHub Copilot");
        assert_eq!(parse_version("v8.1.15"), Some((8, 1, 15))); assert_eq!(parse_version("8.0.56-0"), Some((8, 0, 56)));
        assert_eq!(parse_version("v8.1.15-3-gabc1234"), Some((8, 1, 15))); assert_eq!(parse_version("dev"), None); assert_eq!(parse_version(""), None);
        let offered = |v: Option<&str>| providers_for(v).iter().filter_map(|x| x["id"].as_str().map(str::to_string)).collect::<Vec<_>>();
        assert!(!offered(Some("v8.1.0")).contains(&"copilot".to_string()) && offered(Some("v8.1.0")).contains(&"devin".to_string()));
        assert!(!offered(Some("v7.9.3")).iter().any(|i| ["devin", "kimi-ai", "meta", "copilot"].contains(&i.as_str())));
        for v in [Some("v8.1.5"), Some("v8.1.15"), None, Some("dev")] { assert!(offered(v).contains(&"copilot".to_string()), "{v:?}"); }
    }

    /// The proxy's Anthropic-format `/v1/models` names 200000 / 64000 for a model its catalog has no window for — not
    /// presented as the model's; a real window is.
    #[test]
    fn the_proxys_fallback_window_is_unknown() {
        assert_eq!(model_window(&json!({ "max_input_tokens": 200000, "max_tokens": 64000 })), (None, None));
        assert_eq!(model_window(&json!({ "max_input_tokens": 1000000, "max_tokens": 128000 })), (Some(1000000), Some(128000)));
        assert_eq!(model_window(&json!({ "max_input_tokens": 200000, "max_tokens": 32000 })), (Some(200000), Some(32000)));
    }
}

/// The core against a fake Management API of the proxy 8.1 — quotas, the plan of a Codex sign-in, a refused key, the
/// version, the new providers, plugins, the cancel of a sign-in and the address of an earlier link.
#[cfg(test)]
mod management_tests {
    use super::*;
    use axum::response::IntoResponse;
    use std::sync::Arc;

    /// The calls the fake got: method, path with query, JSON body.
    type Calls = Arc<Mutex<Vec<(String, String, Value)>>>;
    type Answer = Arc<dyn Fn(&str, &str, &Value) -> (u16, Value) + Send + Sync>;
    fn ans(f: impl Fn(&str, &str, &Value) -> (u16, Value) + Send + Sync + 'static) -> Answer { Arc::new(f) }

    /// A fake management API: records every call and answers from `answer` (method, path with query, body), each answer
    /// with `X-CPA-VERSION: version` as the proxy's key check sends it, refused or not.
    fn fake_proxy(version: &'static str, answer: Answer) -> (String, Calls) {
        let calls: Calls = Default::default();
        let c = calls.clone();
        let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, body: axum::body::Bytes| { let (c, answer) = (c.clone(), answer.clone()); async move {
            let path = uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
            let b: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            c.lock().unwrap().push((method.to_string(), path.clone(), b.clone()));
            let (code, v) = answer(method.as_str(), &path, &b);
            let mut r = (axum::http::StatusCode::from_u16(code).unwrap(), axum::Json(v)).into_response();
            if !version.is_empty() { r.headers_mut().insert("x-cpa-version", version.parse().unwrap()); }
            r
        } });
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let l = tokio::net::TcpListener::from_std(l).unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        (base, calls)
    }

    /// A core whose llm provider is an external proxy at `base` with the management key `key`.
    async fn core(d: &std::path::Path, base: &str, key: Option<&str>) -> Service {
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, Default::default()).await);
        let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/llm-external/manifest.yaml")).unwrap();
        s.store.upsert_app(&crate::model::AppState { name: "llm-external".into(), manifest: serde_yaml_ng::from_str(&y).unwrap(), port: None, komodo_stack_id: None, installed_at: "t".into() }).unwrap();
        s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", base).unwrap();
        if let Some(k) = key { s.store.put_secret("app:llm-external", "LLM_EXTERNAL_MANAGEMENT_KEY", k).unwrap(); }
        s
    }
    fn calls_to(calls: &Calls, method: &str, prefix: &str) -> Vec<(String, Value)> {
        calls.lock().unwrap().iter().filter(|(m, p, _)| m == method && p.starts_with(prefix)).map(|(_, p, b)| (p.clone(), b.clone())).collect()
    }
    async fn target(s: &Service) -> Value { s.gate_auth_overview().await.unwrap()["targets"][0].clone() }

    /// The quota of a sign-in the list marks `supports_quota` comes from `POST quota/fetch {auth_index}` in the camel case
    /// of the proxy's answer; 501 turns that provider off for a while (not an error), "auth not found" only skips the
    /// sign-in; a Codex sign-in's plan is read from its id token and its windows, with no quota provider, from the passive
    /// observation of its last answer.
    #[tokio::test]
    async fn quotas_of_the_proxys_sign_ins_come_from_quota_fetch_or_their_signals() {
        let files = json!({ "files": [
            { "name": "kiro-a.json", "auth_index": "a1", "provider": "kiro", "supports_quota": true },
            { "name": "codex-u.json", "auth_index": "a2", "provider": "codex", "id_token": { "plan_type": "plus" },
              "quota": { "observed_at": "2026-12-05T10:00:00Z", "signals": { "X-Codex-Primary-Used-Percent": "42", "X-Codex-Primary-Window-Minutes": "300", "X-Codex-Primary-Reset-After-Seconds": "600" } } },
            { "name": "kiro-b.json", "auth_index": "a3", "provider": "kiro", "supports_quota": true },
            { "name": "other-c.json", "auth_index": "a4", "provider": "other", "supports_quota": true },
            { "name": "other-d.json", "auth_index": "a5", "provider": "other", "supports_quota": true },
        ] });
        let (base, calls) = fake_proxy("v8.1.15", ans(move |m, p, b| match (m, p) {
            ("GET", "/v0/management/auth-files") => (200, files.clone()),
            ("POST", "/v0/management/quota/fetch") => match b["auth_index"].as_str() {
                Some("a1") => (200, json!({ "subscription": { "plan": "pro" }, "groups": [{ "displayName": "Kiro", "buckets": [{ "window": "5h", "remainingFraction": 0.75, "resetTime": "2026-12-05T15:00:00Z" }, { "window": "week", "remainingFraction": 0 }] }] })),
                Some("a3") => (404, json!({ "error": "auth not found" })),
                Some("a4") => (501, json!({ "error": "no quota provider available for credential" })),
                _ => (200, json!({ "groups": [{ "displayName": "x", "buckets": [{ "remainingFraction": 0.5 }] }] })),
            },
            _ => (404, json!({ "error": "not found" })),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let t = target(&s).await;
        let l = t["logins"].as_array().unwrap();
        let kiro = &l[0]["limits"];
        assert_eq!((kiro["plan"].as_str(), kiro["source"].as_str()), (Some("pro"), Some("quota")));
        let w: Vec<(String, f64, Option<String>)> = kiro["windows"].as_array().unwrap().iter().map(|w| (w["id"].as_str().unwrap().to_string(), w["used_pct"].as_f64().unwrap(), w["resets_at"].as_str().map(str::to_string))).collect();
        assert_eq!(w, vec![("Kiro · 5h".to_string(), 25.0, Some("2026-12-05T15:00:00Z".to_string())), ("Kiro · week".to_string(), 100.0, None)]);
        assert_eq!(l[1]["plan"], "plus", "the plan of a Codex sign-in is in its id token");
        assert_eq!(l[1]["limits"]["source"], "signals");
        assert_eq!(l[1]["limits"]["windows"][0]["id"], "primary");
        assert_eq!((l[1]["limits"]["windows"][0]["used_pct"].as_f64(), l[1]["limits"]["windows"][0]["window_mins"].as_u64()), (Some(42.0), Some(300)));
        assert_eq!(l[1]["limits"]["windows"][0]["resets_at"], "2026-12-05T10:10:00Z");
        assert!(l[2].get("limits").is_none() && l[3].get("limits").is_none() && t.get("error").is_none());
        let supported: Vec<bool> = l.iter().map(|x| x["quota_supported"].as_bool().unwrap()).collect();
        assert_eq!(supported, vec![true, false, true, true, true], "the proxy's own supports_quota, false when absent");
        let asked = |calls: &Calls| { let mut v = calls_to(calls, "POST", "/v0/management/quota/fetch").iter().map(|(_, b)| b["auth_index"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>(); v.sort(); v };
        assert_eq!(asked(&calls), vec!["a1", "a3", "a4", "a5"], "only sign-ins with supports_quota, asked at once");
        assert!(calls_to(&calls, "GET", "/v0/management/quota").is_empty(), "the old route is not asked");
        calls.lock().unwrap().clear();
        let again = target(&s).await;
        assert_eq!(again["logins"][0]["limits"], l[0]["limits"], "a reading of the last minute is shown again");
        assert_eq!(asked(&calls), vec!["a3"], "a1 is read a minute ago, the provider without a quota provider is not asked again");
    }

    /// A proxy without `quota/fetch` (a bare 404) is not asked again for a while.
    #[tokio::test]
    async fn a_proxy_without_quota_fetch_is_not_asked_again() {
        let (base, calls) = fake_proxy("", ans(|m, p, _| match (m, p) {
            ("GET", "/v0/management/auth-files") => (200, json!({ "files": [{ "name": "a", "auth_index": "a1", "provider": "p", "supports_quota": true }, { "name": "b", "auth_index": "a2", "provider": "q", "supports_quota": true }] })),
            _ => (404, Value::Null),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        target(&s).await;
        let first = calls_to(&calls, "POST", "/v0/management/quota/fetch").len();
        assert!((1..=2).contains(&first), "{first}: the calls of the first round go at once");
        target(&s).await;
        assert_eq!(calls_to(&calls, "POST", "/v0/management/quota/fetch").len(), first);
    }

    /// A refused management key is not sent again — the page gets the state and the reason, a start fails with it
    /// without a call — until the key changes; the version comes with the refusal too. No key at all stays as before
    /// (`managed: false`).
    #[tokio::test]
    async fn a_refused_management_key_is_not_sent_again_until_it_changes() {
        let (base, calls) = fake_proxy("v8.1.15", ans(|_, _, _| (401, json!({ "error": "invalid management key" }))));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-wrong-invented")).await;
        let n = |c: &Calls| c.lock().unwrap().len();
        let t = target(&s).await;
        assert_eq!((t["key_refused"].as_bool(), t["error"].as_str(), t["version"].as_str()), (Some(true), Some(MSG_KEY_REFUSED.now()), Some("v8.1.15")));
        assert_eq!(n(&calls), 1);
        let t = target(&s).await;
        assert_eq!((t["key_refused"].as_bool(), t["error"].as_str(), t["reachable"].as_bool()), (Some(true), Some(MSG_KEY_REFUSED.now()), Some(false)));
        assert_eq!(s.gate_auth_start("llm-external", "kimi").await.unwrap_err().to_string(), MSG_KEY_REFUSED);
        assert_eq!(n(&calls), 1, "nothing is sent while the refusal holds");
        s.store.put_secret("app:llm-external", "LLM_EXTERNAL_MANAGEMENT_KEY", "mk-other-invented").unwrap();
        assert_eq!(target(&s).await["key_refused"], true);
        assert_eq!(n(&calls), 2, "another key is tried");
        s.store.put_secret("app:llm-external", "LLM_EXTERNAL_MANAGEMENT_KEY", "").unwrap();
        let t = target(&s).await;
        assert_eq!((t["managed"].as_bool(), t["key_refused"].as_bool()), (Some(false), Some(false)));
        assert_eq!(n(&calls), 2);
    }

    /// A sign-in file is not uploaded under a refused key, and a refusal of the upload is remembered like any other;
    /// the reasons the proxy gives for a 403 are told apart.
    #[tokio::test]
    async fn an_upload_keeps_to_a_refusal_and_records_one() {
        let (base, calls) = fake_proxy("v8.1.15", ans(|_, _, _| (403, json!({ "error": "IP banned due to too many failed attempts. Try again in 29m0s" }))));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let t = MgmtTarget { app: "llm-external".into(), title: "t".into(), kind: "external", base, key: Some("mk-invented".into()), api_key: None };
        let e = s.upload_auth_file(&t, "claude-u.json", &json!({ "type": "claude" })).await.unwrap_err().to_string();
        assert!(e.starts_with(&format!("uploading the sign-in file to the proxy: {MSG_KEY_REFUSED}; after failed attempts the proxy has closed management")), "{e}");
        assert_eq!(key_refused(&t).as_ref().map(|w| w.now()), Some(format!("{MSG_KEY_REFUSED}; after failed attempts the proxy has closed management to this address for another 29 min").as_str()));
        assert_eq!(s.upload_auth_file(&t, "claude-u.json", &json!({})).await.unwrap_err().to_string(), key_refused(&t).unwrap().now());
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    /// Follow-up A: a refusal holds as long as its reason — a refused key (401) 30 minutes; the proxy's ban the time it
    /// names, at most 30 minutes; management closed to other addresses or without a key at the proxy a minute (the owner
    /// may be fixing it right now); any other 403 — something in front of the proxy — a minute, told as that, not as a
    /// refused key.
    #[tokio::test]
    async fn a_refusal_of_management_holds_as_long_as_its_reason() {
        let answer = Arc::new(Mutex::new((401u16, json!({ "error": "invalid management key" }))));
        let a2 = answer.clone();
        let (base, calls) = fake_proxy("v8.1.15", ans(move |_, _, _| a2.lock().unwrap().clone()));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let t = MgmtTarget { app: "llm-external".into(), title: "t".into(), kind: "external", base, key: Some("mk-invented".into()), api_key: None };
        let n = || calls.lock().unwrap().len();
        let k = refusal_key(&t);
        // how long this target's refusal still holds; its end brought to now
        let left = || memo().refused.get(&k).map(|(until, _)| until.saturating_duration_since(Instant::now())).unwrap_or_default();
        let expire = || if let Some(r) = memo().refused.get_mut(&k) { r.0 = Instant::now(); };
        let cases: [(u16, Value, &str, u64, u64); 7] = [
            (401, json!({ "error": "invalid management key" }), MSG_KEY_REFUSED.now(), 1790, 1800),
            (403, json!({ "error": "IP banned due to too many failed attempts. Try again in 1m5s" }), "the management key was not accepted — check it in the app settings; after failed attempts the proxy has closed management to this address for another 2 min", 60, 65),
            (403, json!({ "error": "IP banned due to too many failed attempts. Try again in 5h0m0s" }), "the management key was not accepted — check it in the app settings; after failed attempts the proxy has closed management to this address for another 30 min", 1790, 1800),
            (403, json!({ "error": "remote management disabled" }), "the proxy does not accept management from other addresses (remote-management.allow-remote) — turn it on in the proxy settings", 55, 60),
            (403, json!({ "error": "Request blocked\u{7} by policy" }), "the proxy refused management (HTTP 403): Request blocked by policy", 55, 60),
            (403, json!("<html>Forbidden</html>"), "the proxy refused management (HTTP 403)", 55, 60),
            (403, json!({ "error": "x".repeat(121) }), "the proxy refused management (HTTP 403)", 55, 60),
        ];
        for (status, body, text, at_least, at_most) in cases {
            expire();
            *answer.lock().unwrap() = (status, body);
            let before = n();
            let v = target(&s).await;
            assert_eq!((v["key_refused"].as_bool(), v["error"].as_str()), (Some(true), Some(text)));
            let held = left();
            assert!(held >= Duration::from_secs(at_least) && held <= Duration::from_secs(at_most), "{text}: held {held:?}");
            target(&s).await;
            assert_eq!(n(), before + 1, "{text}: not asked while held");
            expire();
            target(&s).await;
            assert_eq!(n(), before + 2, "{text}: asked again when it ends");
        }
        assert_eq!(go_duration("29m58s"), Some(Duration::from_secs(1798))); assert_eq!(go_duration("1h0m0s"), Some(Duration::from_secs(3600)));
        assert_eq!(go_duration("1.5s"), Some(Duration::from_millis(1500))); assert_eq!(go_duration("soon"), None); assert_eq!(go_duration("12"), None);
    }

    /// A fake management API whose quota answers take 300 ms each (`hang` — never), counting the calls and the most at once.
    fn slow_proxy(files: Value, hang: &'static str) -> (String, Arc<Mutex<(usize, usize, usize)>>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let stats: Arc<Mutex<(usize, usize, usize)>> = Default::default(); // calls, in flight, most in flight
        let (st, in_flight) = (stats.clone(), Arc::new(AtomicUsize::new(0)));
        let app = axum::Router::new()
            .route("/v0/management/auth-files", axum::routing::get(move || { let f = files.clone(); async move { axum::Json(f) } }))
            .route("/v0/management/quota/fetch", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let (st, fl) = (st.clone(), in_flight.clone()); async move {
                let now = fl.fetch_add(1, Ordering::SeqCst) + 1;
                { let mut s = st.lock().unwrap(); s.0 += 1; s.1 = now; s.2 = s.2.max(now); }
                let ms = if b["auth_index"] == hang { 3_600_000 } else { 300 };
                tokio::time::sleep(Duration::from_millis(ms)).await;
                fl.fetch_sub(1, Ordering::SeqCst);
                axum::Json(json!({ "groups": [{ "displayName": "Q", "buckets": [{ "window": "5h", "remainingFraction": 0.5 }] }] }))
            } }));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let l = tokio::net::TcpListener::from_std(l).unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        (base, stats)
    }

    /// Follow-up B: the quota calls of an overview go four at a time — six of 300 ms take two rounds, not six — and a
    /// reading of the last minute is reused without a call.
    #[tokio::test]
    async fn quota_calls_go_four_at_a_time_and_a_reading_is_reused_for_a_minute() {
        let files = json!({ "files": (1..=6).map(|i| json!({ "name": format!("q{i}"), "auth_index": format!("q{i}"), "provider": "kiro", "supports_quota": true })).collect::<Vec<_>>() });
        let (base, stats) = slow_proxy(files, "");
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let started = std::time::Instant::now();
        let t = target(&s).await;
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(550) && took < Duration::from_millis(1400), "{took:?}: two rounds of 300 ms, not six");
        let (calls, _, most) = *stats.lock().unwrap();
        assert_eq!((calls, most), (6, QUOTA_PARALLEL));
        assert!(t["logins"].as_array().unwrap().iter().all(|l| l["limits"]["source"] == "quota"));
        let again = target(&s).await;
        assert_eq!(stats.lock().unwrap().0, 6, "no quota call within the minute");
        assert_eq!(again["logins"], t["logins"]);
    }

    /// Follow-up B: a quota call that never ends does not hold the overview past the budget; the other readings are
    /// there, and the sign-in left without one still gets its passive signals.
    #[tokio::test]
    async fn a_quota_call_that_never_ends_is_dropped_at_the_budget() {
        let files = json!({ "files": [
            { "name": "h", "auth_index": "h1", "provider": "claude", "supports_quota": true, "quota": { "signals": { "Anthropic-Ratelimit-Unified-5h-Utilization": "0.2" } } },
            { "name": "a", "auth_index": "q1", "provider": "kiro", "supports_quota": true },
            { "name": "b", "auth_index": "q2", "provider": "kiro", "supports_quota": true },
        ] });
        let (base, _stats) = slow_proxy(files, "h1");
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let started = std::time::Instant::now();
        let t = target(&s).await;
        let took = started.elapsed();
        assert!(took >= QUOTA_BUDGET && took < QUOTA_BUDGET + Duration::from_millis(1000), "{took:?}");
        let l = t["logins"].as_array().unwrap();
        assert_eq!((l[1]["limits"]["source"].as_str(), l[2]["limits"]["source"].as_str()), (Some("quota"), Some("quota")));
        assert_eq!((l[0]["limits"]["source"].as_str(), l[0]["limits"]["windows"][0]["used_pct"].as_f64()), (Some("signals"), Some(20.0)));
    }

    /// The proxy's version is shown; a proxy older than Copilot is not offered it nor started with it.
    #[tokio::test]
    async fn an_older_proxy_shows_its_version_and_is_not_offered_newer_providers() {
        let (base, calls) = fake_proxy("v8.1.0", ans(|_, p, _| if p == "/v0/management/auth-files" { (200, json!({ "files": [] })) } else { (404, Value::Null) }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let t = target(&s).await;
        assert_eq!(t["version"], "v8.1.0");
        let ids: Vec<&str> = t["providers"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert!(ids.contains(&"devin") && !ids.contains(&"copilot"), "{ids:?}");
        let e = s.gate_auth_start("llm-external", "copilot").await.unwrap_err().to_string();
        assert!(e.starts_with("GitHub Copilot appeared in the LLM proxy 8.1.5"), "{e}");
        assert!(calls_to(&calls, "GET", "/v8/").is_empty());
    }

    /// Copilot starts through the v8 API as a device code, Devin by its v0 route with the callback its link names; the wait
    /// is the proxy's 30 minutes (a longer code is cut, none given is that); closing the dialog cancels the started sign-in
    /// at the proxy.
    #[tokio::test]
    async fn copilot_and_devin_start_and_a_sign_in_is_cancelled() {
        let (base, calls) = fake_proxy("v8.1.15", ans(|m, p, _| match (m, p) {
            ("GET", "/v8/management/oauth/auth-url?provider=copilot") => (200, json!({ "status": "ok", "state": "st-c", "flow": "device", "url": "https://github.com/login/device", "user_code": "ABCD-1234", "expires_in": 899 })),
            ("GET", "/v0/management/devin-auth-url") => (200, json!({ "status": "ok", "state": "st-d", "url": "https://app.devin.ai/oauth/authorize?client_id=x&redirect_uri=http%3A%2F%2F127.0.0.1%3A9317%2Fcallback&state=st-d" })),
            ("GET", "/v0/management/kimi-auth-url") => (200, json!({ "status": "ok", "state": "st-k", "url": "https://kimi.example/device", "user_code": "K-1", "expires_in": 3600 })),
            ("GET", "/v0/management/xai-auth-url") => (200, json!({ "status": "ok", "state": "st-x", "url": "https://x.example/device", "user_code": "X-1" })),
            ("DELETE", "/v0/management/oauth-session?state=st-k") => (200, json!({ "status": "ok", "cancelled": true })),
            _ => (404, Value::Null),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let c = s.gate_auth_start("llm-external", "copilot").await.unwrap();
        assert_eq!((c["flow"].as_str(), c["user_code"].as_str(), c["state"].as_str(), c["expires_in"].as_u64()), (Some("device"), Some("ABCD-1234"), Some("st-c"), Some(899)));
        assert_eq!(c["title"], "GitHub Copilot");
        let dv = s.gate_auth_start("llm-external", "devin").await.unwrap();
        assert_eq!((dv["flow"].as_str(), dv["callback"].as_str()), (Some("callback"), Some("http://127.0.0.1:9317/callback")));
        assert_eq!(s.gate_auth_start("llm-external", "kimi").await.unwrap()["expires_in"], PROXY_SIGN_IN_TTL_SECS);
        assert_eq!(s.gate_auth_start("llm-external", "xai").await.unwrap()["expires_in"], 1800);
        assert_eq!(s.gate_auth_cancel("llm-external", "st-k").await.unwrap(), json!({ "cancelled": true }));
        assert_eq!(calls_to(&calls, "DELETE", "/v0/management/oauth-session").len(), 1);
        // a proxy without the route: nothing to cancel there; a sign-in through the core's own flow is not the proxy's
        assert_eq!(s.gate_auth_cancel("llm-external", "st-unknown").await.unwrap(), json!({ "cancelled": false }));
        let own = s.oauth_start_for("claude", Some("llm-external")).await.unwrap()["state"].as_str().unwrap().to_string();
        assert_eq!(s.gate_auth_cancel("llm-external", &own).await.unwrap(), json!({ "cancelled": false, "core": true }));
        assert_eq!(calls_to(&calls, "DELETE", "/v0/management/oauth-session").len(), 2);
        assert!(calls_to(&calls, "GET", "/v0/management/copilot-auth-url").is_empty());
    }

    /// The proxy's global switch of plugins is shown and set through the v8 configuration API; the store lists the plugins
    /// that sign in, not those whose download needs registry credentials (`auth_required`), which is passed on.
    #[tokio::test]
    async fn plugins_show_and_set_the_global_switch_and_the_store_lists_sign_ins() {
        let (base, calls) = fake_proxy("v8.1.15", ans(|m, p, _| match (m, p) {
            ("GET", "/v0/management/auth-files") => (200, json!({ "files": [] })),
            ("GET", "/v0/management/plugins") => (200, json!({ "plugins_enabled": false, "plugins_dir": "plugins", "plugins": [{ "id": "gemini-cli", "enabled": true, "effective_enabled": false, "supports_oauth": true, "oauth_provider": "gemini-cli", "oauth_providers": ["gemini-cli"] }] })),
            ("GET", "/v0/management/plugin-store") => (200, json!({ "plugins": [{ "id": "private-tool", "auth_required": true }, { "id": "gemini-cli", "auth_required": false }, { "id": "acme", "tags": ["OAuth"], "auth_required": true, "auth_configured": false }] })),
            ("PUT", "/v8/management/config/plugins/enabled") => (200, json!({ "status": "ok", "config-version": 8 })),
            _ => (404, Value::Null),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let t = target(&s).await;
        assert_eq!(t["plugins_enabled"], false);
        assert_eq!((t["plugins"][0]["enabled"].as_bool(), t["plugins"][0]["providers"][0].as_str()), (Some(false), Some("gemini-cli")));
        let store: Vec<(&str, bool)> = t["store"].as_array().unwrap().iter().map(|p| (p["id"].as_str().unwrap(), p["auth_required"].as_bool().unwrap())).collect();
        assert_eq!(store, vec![("gemini-cli", false), ("acme", true)]);
        assert_eq!(s.gate_plugins_switch("llm-external", true).await.unwrap()["plugins_enabled"], true);
        assert_eq!(calls_to(&calls, "PUT", "/v8/management/config/plugins/enabled"), vec![("/v8/management/config/plugins/enabled".to_string(), json!(true))]);
    }

    /// Through the gate's model list, the proxy's fallback window comes out unknown and a real one as it is.
    #[tokio::test]
    async fn the_gate_model_list_drops_the_proxys_fallback_window() {
        let (base, _calls) = fake_proxy("v8.1.15", ans(|_, p, _| match p {
            "/v1/models" => (200, json!({ "data": [{ "id": "claude-x-1", "owned_by": "anthropic", "max_input_tokens": 200000, "max_tokens": 64000 }, { "id": "gpt-6-astra", "owned_by": "openai", "max_input_tokens": 1000000, "max_tokens": 128000 }] })),
            "/v0/management/auth-files" => (200, json!({ "files": [] })),
            _ => (404, Value::Null),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let t = MgmtTarget { app: "llm-external".into(), title: "t".into(), kind: "external", base, key: Some("mk-invented".into()), api_key: Some("k-invented".into()) };
        let list = s.gate_model_list(&t).await;
        let ctx = |id: &str| list.iter().find(|m| m["id"] == id).map(|m| (m["context"].as_u64(), m["max_output"].as_u64())).unwrap();
        assert_eq!(ctx("claude-x-1"), (None, None));
        assert_eq!(ctx("gpt-6-astra"), (Some(1000000), Some(128000)));
    }

    /// A pasted address goes to the proxy with its own state — the owner signed in through an earlier link — and the
    /// answer names that state for the page to poll; one without a state goes with the page's; a session the proxy no
    /// longer has, or has finished, is a stale link.
    #[tokio::test]
    async fn a_pasted_address_goes_with_its_own_state() {
        let (base, calls) = fake_proxy("v8.1.15", ans(|m, p, b| match (m, p, b["state"].as_str()) {
            ("POST", "/v0/management/oauth-callback", Some("st-gone")) => (404, json!({ "status": "error", "error": "unknown or expired state" })),
            ("POST", "/v0/management/oauth-callback", Some("st-done")) => (409, json!({ "status": "error", "error": "oauth flow is already completed" })),
            ("POST", "/v0/management/oauth-callback", Some("st-wrong")) => (400, json!({ "status": "error", "error": "provider does not match state" })),
            ("POST", "/v0/management/oauth-callback", _) => (200, json!({ "status": "ok" })),
            _ => (404, Value::Null),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let cb = |q: &str| format!("http://localhost:51121/oauth-callback?{q}");
        let r = s.gate_auth_callback("llm-external", "st-new", &cb("state=st-old&code=c-1")).await.unwrap();
        assert_eq!((r["state"].as_str(), r["status"].as_str()), (Some("st-old"), Some("ok")));
        let sent = calls_to(&calls, "POST", "/v0/management/oauth-callback");
        assert_eq!(sent[0].1, json!({ "state": "st-old", "redirect_url": cb("state=st-old&code=c-1") }));
        assert_eq!(s.gate_auth_callback("llm-external", "st-new", &cb("code=c-2")).await.unwrap()["state"], "st-new");
        assert_eq!(calls_to(&calls, "POST", "/v0/management/oauth-callback")[1].1["state"], "st-new");
        for q in ["state=st-gone&code=c-3", "state=st-done&code=c-4"] { assert_eq!(s.gate_auth_callback("llm-external", "st-new", &cb(q)).await.unwrap_err().to_string(), MSG_LINK_STALE, "{q}"); }
        let e = s.gate_auth_callback("llm-external", "st-new", &cb("state=st-wrong&code=c-5")).await.unwrap_err().to_string();
        assert!(e.starts_with("callback: 400 provider does not match state"), "{e}");
        assert!(s.gate_auth_callback("llm-external", "st-new", &cb("state=st-old")).await.unwrap_err().to_string().starts_with("the address has no code"));
    }

    /// The sign-in link of a proxy is opened in the owner's browser: only an http(s) address is passed on.
    #[tokio::test]
    async fn a_sign_in_link_of_the_proxy_is_an_http_address() {
        let (base, _) = fake_proxy("v8.1.15", ans(|m, p, _| match (m, p) {
            ("GET", "/v0/management/kimi-auth-url") => (200, json!({ "url": "javascript:alert(1)", "state": "st-1", "user_code": "AB-12" })),
            ("GET", "/v0/management/xai-auth-url") => (200, json!({ "url": "https://accounts.x.example/device?user_code=AB-12", "state": "st-2", "user_code": "AB-12" })),
            _ => (404, json!({})),
        }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        assert_eq!(s.gate_auth_start("llm-external", "kimi").await.unwrap_err().to_string(), "the proxy returned a sign-in link that cannot be used");
        assert_eq!(s.gate_auth_start("llm-external", "xai").await.unwrap()["url"], "https://accounts.x.example/device?user_code=AB-12");
    }

    /// A listener of a test's own (what `fake_proxy` cannot answer: a redirect, a body that is not JSON).
    fn serve(app: axum::Router) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let l = tokio::net::TcpListener::from_std(l).unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        base
    }

    /// An answer of the proxy bigger than the core reads is refused before it is taken into memory: the target is
    /// shown with the reason, not as reachable.
    #[tokio::test]
    async fn an_oversized_answer_of_the_proxy_is_refused() {
        let base = serve(axum::Router::new().fallback(|| async { ([("content-type", "application/json")], vec![b' '; PROXY_BODY_MAX + 1]) }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let over = target(&s).await;
        assert_eq!(over["reachable"], json!(false), "{over}");
        assert!(over["error"].as_str().unwrap_or("").contains("over the limit of 8 MiB"), "{over}");
    }

    /// What answers at the proxy's address does not steer the core: a redirect of a management call, of an upload or
    /// of the model list is not followed — a 307 would re-send the request, method and body, wherever it points, the
    /// core's own loopback API included.
    #[tokio::test]
    async fn a_redirect_from_the_proxy_is_not_followed() {
        // where the redirects point: must never be called
        let hits: Arc<Mutex<Vec<String>>> = Default::default();
        let h = hits.clone();
        let victim = serve(axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri| { let h = h.clone(); async move { h.lock().unwrap().push(format!("{method} {}", uri.path())); axum::Json(json!({ "files": [], "data": [] })) } }));
        // the "proxy": every call is answered 307 → the victim
        let to = victim.clone();
        let base = serve(axum::Router::new().fallback(move || { let to = to.clone(); async move { (axum::http::StatusCode::TEMPORARY_REDIRECT, [("location", format!("{to}/api/projects/victim"))]).into_response() } }));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &base, Some("mk-invented")).await;
        let e = s.gate_login_delete("llm-external", "a.json").await.unwrap_err().to_string();
        assert!(e.contains("with a redirect (307)"), "{e}");
        let over = target(&s).await;
        assert_eq!(over["reachable"], json!(false), "{over}");
        assert!(over["error"].as_str().unwrap_or("").contains("with a redirect"), "{over}");
        let (t, _) = s.gate_targets().await.unwrap().remove(0);
        assert!(s.upload_auth_file(&t, "codex-x.json", &json!({ "type": "codex" })).await.is_err());
        assert!(s.gate_model_list(&t).await.is_empty());
        assert!(hits.lock().unwrap().is_empty(), "a redirect was followed: {:?}", hits.lock().unwrap());
    }
}
