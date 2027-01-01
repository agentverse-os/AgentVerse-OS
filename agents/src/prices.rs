//! Model prices: the `settings.prices` reference ($ per 1M tokens) and synchronization with the public OpenRouter model list
//! (`GET /api/v1/models`, no key) — input, output, cache read and cache write prices for Anthropic and OpenAI. Our ids are
//! what the CLIs call them (`claude-opus-5-5`, `gpt-6.1-sol`); mapping to the source ids — `candidates()`.
use crate::{App, ApiError};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

pub const DEFAULT_SOURCE: &str = "https://openrouter.ai/api/v1/models";

/// Default prices for a fresh installation (checked against platform.claude.com and OpenRouter; the lines that came since
/// — Fable 5.2, GPT 6.2, Gemini 4 Hydrogen — as the source gave them): input, output, cache read, cache write.
pub fn default_prices() -> Value {
    json!({
        "claude-fable-5-2": { "input": 8.0, "output": 40.0, "cache_read": 0.20, "cache_write": 10.0, "context": 1000000 },
        "claude-fable-5-1": { "input": 10.0, "output": 50.0, "cache_read": 0.25, "cache_write": 12.5, "context": 200000 },
        "claude-opus-5-5": { "input": 4.0, "output": 20.0, "cache_read": 0.20, "cache_write": 5.0, "context": 200000 },
        "claude-opus-5": { "input": 5.0, "output": 25.0, "cache_read": 0.50, "cache_write": 6.25, "context": 200000 },
        "claude-sonnet-5-5": { "input": 2.0, "output": 10.0, "cache_read": 0.10, "cache_write": 2.5, "context": 200000 },
        "claude-sonnet-5": { "input": 2.0, "output": 10.0, "cache_read": 0.20, "cache_write": 2.5, "context": 200000 },
        "claude-haiku-5-5": { "input": 0.10, "output": 0.50, "cache_read": 0.01, "cache_write": 0.125, "context": 200000 },
        "claude-haiku-4-5-20251001": { "input": 1.0, "output": 5.0, "cache_read": 0.10, "cache_write": 1.25, "context": 200000 },
        "gpt-6.2-astra": { "input": 8.0, "output": 40.0, "cache_read": 0.40, "cache_write": 10.0, "context": 1050000 },
        "gpt-6.2-sol": { "input": 2.0, "output": 10.0, "cache_read": 0.10, "cache_write": 2.5, "context": 1050000 },
        "gpt-6-astra": { "input": 10.0, "output": 50.0, "cache_read": 1.0, "cache_write": 12.5, "context": 1050000 },
        "gpt-6.1-sol": { "input": 2.0, "output": 10.0, "cache_read": 0.10, "cache_write": 2.5, "context": 1050000 },
        "gpt-6-sol": { "input": 2.0, "output": 10.0, "cache_read": 0.20, "cache_write": 2.5, "context": 1050000 },
        "gpt-6-luna": { "input": 0.10, "output": 0.50, "cache_read": 0.01, "cache_write": 0.125, "context": 1050000 },
        "gpt-5.6-terra": { "input": 2.0, "output": 12.0, "cache_read": 0.20, "cache_write": 2.5, "context": 400000 },
        "gpt-oss-120b-medium": { "input": 0.037, "output": 0.17, "cache_read": 0.0, "cache_write": 0.0, "context": 131072 },
        "gemini-4-hydrogen": { "input": 1.5, "output": 7.5, "cache_read": 0.075, "cache_write": 0.0833, "context": 1048576 }
    })
}

/// Base id for the price lookup: without `[1m]`, `:batch` and the effort suffix of
/// open-weight models. The rule is `shared`'s: the workspace adapter finds a model's row by it too (agentd bots.rs).
pub fn base_id(id: &str) -> String { cloudos_shared::cost::base_id(id) }

/// Possible ids in the source space (OpenRouter: `vendor/model`), in decreasing precision.
pub fn candidates(id: &str) -> Vec<String> {
    let s = base_id(id);
    let mut out = Vec::new();
    if s.contains('/') { out.push(s.clone()); }
    if let Some(rest) = s.strip_prefix("claude-") {
        // claude-opus-5-5 → opus-5.5; claude-haiku-4-5-20251001 → haiku-4.5; claude-3-5-haiku-20241022 → 3.5-haiku; claude-opus-5 → opus-5
        let parts: Vec<&str> = rest.split('-').filter(|p| !(p.len() == 8 && p.chars().all(|c| c.is_ascii_digit()))).collect();
        let mut joined = String::new();
        for (i, p) in parts.iter().enumerate() {
            let prev_num = i > 0 && parts[i - 1].chars().all(|c| c.is_ascii_digit());
            let num = p.chars().all(|c| c.is_ascii_digit());
            if i > 0 { joined.push(if prev_num && num { '.' } else { '-' }); }
            joined.push_str(p);
        }
        out.push(format!("anthropic/claude-{joined}"));
        out.push(format!("anthropic/claude-{}", rest));
    } else if s.starts_with("gpt-") || s.starts_with("o1") || s.starts_with("o3") || s.starts_with("o4") || s.starts_with("codex") {
        out.push(format!("openai/{s}"));
        // gpt-oss-120b-medium → gpt-oss-120b (the effort is not
        // the model)
        for suf in ["-minimal", "-low", "-medium", "-high", "-xhigh"] { if let Some(k) = s.strip_suffix(suf) { out.push(format!("openai/{k}")); } }
    } else if s.starts_with("gemini-") || s.starts_with("gemma-") {
        // gemini-3.8-flash-high → google/gemini-3.8-flash (the thinking level is not the model); 3-5 → 3.5 as OpenRouter spells it
        let mut base = s.clone();
        for suf in ["-minimal", "-low", "-medium", "-high", "-xhigh"] { if let Some(k) = s.strip_suffix(suf) { base = k.to_string(); } }
        out.push(format!("google/{base}"));
        let dotted = dot_version(&base);
        if dotted != base { out.push(format!("google/{dotted}")); }
        // the Antigravity channel's `-tiered` variants (gemini-4-hydrogen-tiered-xhigh, gemini-3.8-flash-tiered) are the same
        // model billed by the size of the request: the plain model's price is the estimate
        if let Some(k) = base.strip_suffix("-tiered") { out.push(format!("google/{k}")); let d = dot_version(k); if d != k { out.push(format!("google/{d}")); } }
    } else if s.starts_with("grok-") {
        out.push(format!("x-ai/{s}"));
    } else if s.starts_with("kimi-") {
        out.push(format!("moonshotai/{s}"));
    } else if let Some(rest) = s.strip_prefix("devin/") {
        // the Devin channel relays other vendors' models under its own prefix: look the real model up
        out.extend(candidates(rest));
    }
    out
}

/// `gemini-3-5-flash` → `gemini-3.5-flash`: a major and a one-digit minor joined by a dash become a dotted version.
fn dot_version(id: &str) -> String {
    let parts: Vec<&str> = id.split('-').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let p = parts[i];
        if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() && p.len() <= 2 { if let Some(n) = parts.get(i + 1) { if n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()) { out.push(format!("{p}.{n}")); i += 2; continue; } } }
        out.push(p.to_string()); i += 1;
    }
    out.join("-")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Price { pub input: f64, pub output: f64, pub cache_read: f64, pub cache_write: f64, pub context: Option<u64> }

/// Default context windows (tokens, OpenRouter): Codex 0.160 does not know them for every model and takes 272k — on
/// Astra that gave "284k of 258k". The value goes to Codex as `model_context_window` (see agentd codex.rs).
pub fn default_context(id: &str) -> Option<u64> {
    let b = base_id(id);
    if b.starts_with("gpt-6") { return Some(1_050_000) }
    if b.starts_with("gpt-5.6") { return Some(400_000) }
    if b.starts_with("gpt-oss") { return Some(131_072) }
    if b.starts_with("claude-") { return Some(200_000) }
    None
}

/// Parsing the source answer: id → price per 1M tokens (OpenRouter has per-token prices as
/// strings).
pub fn parse_source(v: &Value) -> BTreeMap<String, Price> {
    let per_m = |p: &Value, k: &str| -> f64 { p.get(k).and_then(|x| x.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| x.as_f64())).map(|x| (x * 1e6 * 10000.0).round() / 10000.0).unwrap_or(0.0) };
    let mut out = BTreeMap::new();
    for m in v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default() {
        let (Some(id), Some(p)) = (m.get("id").and_then(|i| i.as_str()), m.get("pricing")) else { continue };
        let pr = Price { input: per_m(p, "prompt"), output: per_m(p, "completion"), cache_read: per_m(p, "input_cache_read"), cache_write: per_m(p, "input_cache_write"), context: m.get("context_length").and_then(|c| c.as_u64()).filter(|c| *c > 0) };
        if pr.input < 0.0 || pr.output < 0.0 { continue } // "-1" for dynamic prices
        out.insert(id.to_string(), pr);
    }
    out
}

pub fn lookup<'a>(src: &'a BTreeMap<String, Price>, id: &str) -> Option<(&'a str, &'a Price)> {
    for c in candidates(id) { if let Some((k, p)) = src.get_key_value(&c) { return Some((k.as_str(), p)); } }
    None
}

/// How long a priced row of a model that no route lists any more and nothing has used stays in the table: the proxy's
/// catalog flickers (a channel whose sign-ins are cooling down drops out of it for minutes), and a model met again within
/// the term keeps its price without a gap.
pub const GONE_KEEP_SECS: u64 = 14 * 86400;
const NO_PRICE: crate::i18n::Text = text!("no price");
/// The mark of a model without a price, which the table keeps as it was written, in the language of whoever reads the table.
pub fn read(mut prices: Value) -> Value {
    for row in prices.as_object_mut().into_iter().flat_map(|o| o.values_mut()) { if row["note"].as_str().is_some_and(|n| NO_PRICE.is(n)) { row["note"] = json!(NO_PRICE.now()); } }
    prices
}

/// Merge: candidates = table keys ∪ used models ∪ route models; found ones are overwritten (including "subscription"), not found
/// stay, new not-found ones from the expense ledger are added with a "no price" mark. Returns (table, report).
///
/// `used` is everything that is current: the built-in models, the models used over the year, the models the routes list now and
/// the models set on agents, bots and as defaults. With `prune` (every list `used` is made of was read — see `sync`) the rows of
/// the sync's own making — a source price or the "no price" mark, never a row the source does not know that was written by hand
/// — that are not current leave the table: at once when the row has no price (nothing is lost with it), and `GONE_KEEP_SECS`
/// after the model was first missed (`gone_at`) when it has one — also when its whole channel is gone from the catalog: a
/// channel whose sign-ins cool down drops out of it for a while, and without the row a run on its model is estimated at nothing.
/// The table used to grow only: in time seventy of its 164 rows were of models no gate listed.
pub fn merge(prices: &Value, used: &[String], src: &BTreeMap<String, Price>, now: u64, prune: bool) -> (Value, Value) {
    let mut table = prices.as_object().cloned().unwrap_or_default();
    let mut ids: Vec<String> = table.keys().cloned().collect();
    for u in used { let b = base_id(u); if !b.is_empty() && b != "?" && !ids.contains(&b) { ids.push(b); } }
    let current: std::collections::HashSet<String> = used.iter().map(|u| base_id(u)).filter(|b| !b.is_empty() && b != "?").collect();
    let (mut updated, mut added, mut missing) = (Vec::new(), Vec::new(), Vec::new());
    for id in ids {
        match lookup(src, &id) {
            Some((k, p)) => {
                let existed = table.contains_key(&id);
                // context window: from the source; none — the previous table value or the family
                // default
                let ctx = p.context.or_else(|| table.get(&id).and_then(|v| v.get("context")).and_then(|c| c.as_u64())).or_else(|| default_context(&id));
                let mut row = json!({ "input": p.input, "output": p.output, "cache_read": p.cache_read, "cache_write": p.cache_write, "source": "openrouter", "source_id": k, "synced_at": now });
                if let Some(c) = ctx { row["context"] = json!(c); }
                // the day the model was first missed in the routes stays with the row: the price is found anew at every sync
                if let Some(g) = table.get(&id).and_then(|v| v.get("gone_at")).cloned() { row["gone_at"] = g; }
                table.insert(id.clone(), row);
                if existed { updated.push(id); } else { added.push(id); }
            }
            None => {
                if !table.contains_key(&id) { table.insert(id.clone(), json!({ "note": NO_PRICE.now() })); }
                missing.push(id);
            }
        }
    }
    let mut dropped: Vec<String> = Vec::new();
    for id in table.keys().cloned().collect::<Vec<_>>() {
        let Some(row) = table.get_mut(&id).and_then(|r| r.as_object_mut()) else { continue };
        if current.contains(&id) { row.remove("gone_at"); continue }
        if !prune { continue }
        let no_price = row.get("note").and_then(|n| n.as_str()).is_some_and(|n| NO_PRICE.is(n)) && row.get("input").is_none();
        if !no_price && row.get("source").and_then(|s| s.as_str()) != Some("openrouter") { continue }
        let since = row.get("gone_at").and_then(|t| t.as_u64());
        if no_price || since.map(|t| now.saturating_sub(t) > GONE_KEEP_SECS).unwrap_or(false) { table.remove(&id); dropped.push(id); }
        else if since.is_none() { row.insert("gone_at".into(), json!(now)); }
    }
    for list in [&mut updated, &mut added, &mut missing] { list.retain(|id| !dropped.contains(id)); }
    (Value::Object(table), json!({ "updated": updated, "added": added, "missing": missing, "dropped": dropped }))
}

/// Rows may leave the table only when everything that says which models are current was read: the catalog of every gate
/// (none empty), the year's usage and the routes. A core that did not answer one of them leaves the table as it is.
pub fn may_prune(catalog_whole: bool, usage_read: bool, routes_read: bool) -> bool { catalog_whole && usage_read && routes_read }

/// The models that are set somewhere and may not have run yet: the default models of the settings, the models of the
/// schedule agents, the models of the bots (the bot's own, its workers', the one it sleeps on). pi's models carry the gate
/// provider in front — the price row is that of the model itself.
pub fn configured_models(settings: &Value, agents: &Value, bots: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // (… and DeepSeek Harness's carry the route in front, the gate's or its own: `deepseek-official/deepseek-flash`)
    let mut take = |v: Option<&Value>| if let Some(s) = v.and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()) { out.push(s.strip_prefix("agentverse-gate/").or_else(|| s.strip_prefix("deepseek-official/")).unwrap_or(s).to_string()); };
    // of the defaults only the models: the same object keeps the default permission and cache modes
    for engine in ["claude", "codex", "pi", "omp", "antigravity", "dsh"] { take(settings.pointer(&format!("/defaults/{engine}"))); }
    for a in agents.as_array().cloned().unwrap_or_default() { take(a.get("model")); }
    for b in bots.as_array().cloned().unwrap_or_default() { take(b.get("model")); take(b.get("worker_model")); take(b.pointer("/memory/sleep_model")); }
    out
}

/// The models of the year's usage, as the core's expense ledger names them (`by_model` of `/usage`). The names are the
/// workspaces' word — a usage record names its model as it likes — and each would become a row of the table: only those
/// that can be a model's name are taken (ids.rs `model_name`).
pub fn used_models(by_model: &[Value]) -> Vec<String> {
    by_model.iter().filter_map(|b| b.get("key").and_then(|k| k.as_str())).filter(|k| crate::ids::model_name(k)).map(str::to_string).collect()
}

fn source_url(app: &App) -> String {
    crate::api::settings_value(app).get("prices_source").and_then(|s| s.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| DEFAULT_SOURCE.to_string())
}

/// `POST /agents/api/prices/sync` — source → price table; the report and timestamp are saved in the settings (`prices_sync`).
pub async fn sync(State(app): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    // (strictly, and before anything is asked: the table is saved with the whole settings)
    let settings_now = crate::api::settings_of(&app)?;
    let url = source_url(&app);
    let r = app.http.get(&url).timeout(Duration::from_secs(40)).send().await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, said!("price source: {e}").into()))?;
    if !r.status().is_success() { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("price source: HTTP {}", r.status().as_u16()).into())); }
    let v: Value = r.json().await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, said!("price source: invalid JSON: {e}").into()))?;
    let src = parse_source(&v);
    if src.is_empty() { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("price source: the list of models is empty").into())); }
    // candidates: the built-in catalog of current models, the models set on agents, bots and the steps of the workflows and as defaults (a model that is
    // configured but has not run yet must keep its price: the first run is estimated by it), those used over the year, the gate
    // route models
    let mut used: Vec<String> = default_prices().as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    // every list read from here on decides what is current: one that was not read would make its models look gone
    let list = |key: &str| app.store.get_kv(key).ok().map(|v| v.unwrap_or(json!([]))).filter(|v| v.is_array());
    let (agents, bots) = (list("agents"), list("bots"));
    let flows = crate::flows::models(&app).ok();
    let listed = agents.is_some() && bots.is_some() && flows.is_some();
    used.extend(configured_models(&json!({}), &json!(flows.unwrap_or_default()), &json!([])));
    used.extend(configured_models(&settings_now, &agents.unwrap_or_default(), &bots.unwrap_or_default()));
    let usage = app.core_get("/usage?days=365").await.ok().and_then(|u| u.get("by_model").and_then(|m| m.as_array()).cloned());
    used.extend(used_models(&usage.clone().unwrap_or_default()));
    let routes = app.core_get("/llm/routes").await.ok().and_then(|rt| rt.get("routes").and_then(|r| r.as_array()).cloned());
    for r in routes.clone().unwrap_or_default() {
        for m in r.get("models").and_then(|m| m.as_array()).cloned().unwrap_or_default() { if let Some(id) = m.get("id").and_then(|i| i.as_str()).or_else(|| m.as_str()) { used.push(id.to_string()); } }
    }
    // the gate catalog: every chat model of every channel gets a row — with the source price when the source knows the model,
    // otherwise "no price"; speech, image and special-purpose models stay out of the table Rows of models that are gone are dropped
    // only when the catalog of every gate was read: a gate that did not answer would make all of its models look gone
    let mut whole = false;
    if let Ok(g) = app.core_get("/gate/models").await {
        let targets = g.get("targets").and_then(|t| t.as_array()).cloned().unwrap_or_default();
        whole = !targets.is_empty();
        for tg in targets {
            let models = tg.get("models").and_then(|m| m.as_array()).cloned().unwrap_or_default();
            if models.is_empty() { whole = false; }
            for m in models {
                if m.get("kind").and_then(|k| k.as_str()).unwrap_or("chat") != "chat" { continue }
                if let Some(id) = m.get("id").and_then(|i| i.as_str()) { used.push(id.to_string()); }
            }
        }
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut settings = crate::api::settings_of(&app)?;
    let (table, report) = merge(settings.get("prices").unwrap_or(&json!({})), &used, &src, now, may_prune(whole && listed, usage.is_some(), routes.is_some()));
    let n = table.as_object().map(|o| o.len()).unwrap_or(0);
    settings["prices"] = table;
    settings["prices_sync"] = json!({ "at": now, "source": url, "models": n, "updated": report["updated"].as_array().map(|a| a.len()).unwrap_or(0), "added": report["added"].as_array().map(|a| a.len()).unwrap_or(0), "dropped": report["dropped"].as_array().map(|a| a.len()).unwrap_or(0), "missing": report["missing"].clone() });
    app.store.put_kv("settings", &settings).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string().into()))?;
    Ok(Json(json!({ "ok": true, "at": now, "source": settings["prices_sync"]["source"], "models": n, "updated": report["updated"], "added": report["added"], "dropped": report["dropped"], "missing": report["missing"] })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mark of a model without a price is read in the language of whoever asks, whatever language it was written in; the rest of the table is as it is.
    #[test]
    fn a_missing_price_is_said_in_the_language_of_the_reader() {
        let kept = json!({ "a": { "note": "нет цены" }, "b": { "note": "no price" }, "c": { "input": 1.0, "note": "the subscription" }, "d": [1], "e": { "input": 2.0 } });
        let es = crate::i18n::with(crate::i18n::Lang::Es, || read(kept.clone()));
        assert!(es["a"]["note"] == es["b"]["note"] && es["a"]["note"] != kept["a"]["note"] && es["a"]["note"] != kept["b"]["note"], "{es}");
        assert_eq!((&es["c"], &es["d"], &es["e"]), (&kept["c"], &kept["d"], &kept["e"]));
        assert_eq!(read(Value::Null), Value::Null);
    }

    #[test]
    fn ids_map_to_source_namespace() {
        assert_eq!(candidates("claude-opus-5-5")[0], "anthropic/claude-opus-5.5");
        assert_eq!(candidates("claude-opus-5-5[1m]")[0], "anthropic/claude-opus-5.5");
        assert_eq!(candidates("claude-haiku-4-5-20251001")[0], "anthropic/claude-haiku-4.5");
        assert_eq!(candidates("claude-3-5-haiku-20241022")[0], "anthropic/claude-3.5-haiku");
        assert_eq!(candidates("gemini-3.8-flash-high"), vec!["google/gemini-3.8-flash".to_string()]);
        assert_eq!(candidates("devin/gemini-3-5-flash"), vec!["devin/gemini-3-5-flash".to_string(), "google/gemini-3-5-flash".into(), "google/gemini-3.5-flash".into()]);
        assert_eq!(candidates("devin/gpt-5-4")[1], "openai/gpt-5-4");
        assert_eq!(candidates("grok-4-fast")[0], "x-ai/grok-4-fast"); assert_eq!(candidates("kimi-k2.5")[0], "moonshotai/kimi-k2.5");
        assert_eq!(dot_version("gemini-3-5-flash"), "gemini-3.5-flash"); assert_eq!(dot_version("gemini-2.5-pro"), "gemini-2.5-pro"); assert_eq!(dot_version("gemini-4-argon"), "gemini-4-argon");
        assert_eq!(candidates("claude-opus-5")[0], "anthropic/claude-opus-5");
        assert_eq!(candidates("claude-fable-5-1")[0], "anthropic/claude-fable-5.1");
        assert_eq!(candidates("gpt-6.1-sol"), vec!["openai/gpt-6.1-sol"]);
        assert_eq!(candidates("gpt-oss-120b-medium"), vec!["openai/gpt-oss-120b-medium", "openai/gpt-oss-120b"]);
        assert_eq!(candidates("gemini-3-pro")[0], "google/gemini-3-pro");
        assert_eq!(candidates("devin/swe-2"), vec!["devin/swe-2"]);
        assert!(candidates("?").is_empty());
    }

    #[test]
    fn source_parses_per_token_strings_and_merge_reports() {
        let v = json!({ "data": [
            { "id": "anthropic/claude-opus-5.5", "context_length": 200000, "pricing": { "prompt": "0.000004", "completion": "0.00002", "input_cache_read": "0.0000002", "input_cache_write": "0.000005" } },
            { "id": "openai/gpt-oss-120b", "pricing": { "prompt": "0.000000037", "completion": "0.00000017" } },
            { "id": "openrouter/auto", "pricing": { "prompt": "-1", "completion": "-1" } }
        ]});
        let src = parse_source(&v);
        assert_eq!(src["anthropic/claude-opus-5.5"], Price { input: 4.0, output: 20.0, cache_read: 0.2, cache_write: 5.0, context: Some(200000) });
        assert_eq!(src["openai/gpt-oss-120b"].input, 0.037); assert_eq!(src["openai/gpt-oss-120b"].context, None);
        assert!(!src.contains_key("openrouter/auto"));
        let prices = json!({ "claude-opus-5-5": { "input": 15.0, "output": 75.0, "cache_read": 1.5, "cache_write": 18.75, "context": 200000 }, "gpt-6-astra": { "input": 0.0, "output": 0.0, "note": "the subscription", "context": 1050000 } });
        let (table, report) = merge(&prices, &["claude-opus-5-5[1m]".into(), "gpt-oss-120b-medium".into(), "devin/swe-2".into(), "?".into()], &src, 1700000000, false);
        assert_eq!(table["claude-opus-5-5"]["input"], 4.0); assert_eq!(table["claude-opus-5-5"]["source_id"], "anthropic/claude-opus-5.5");
        assert_eq!(table["gpt-oss-120b-medium"]["input"], 0.037);
        assert_eq!(table["claude-opus-5-5"]["context"], 200000, "the window from the source");
        assert_eq!(table["gpt-oss-120b-medium"]["context"], 131072, "a source without a window — the default of the family");
        assert_eq!(table["gpt-6-astra"]["note"], "the subscription", "one that is not found stays as it was");
        assert_eq!(default_context("gpt-6-astra"), Some(1_050_000)); assert_eq!(default_context("gpt-6-astra[1m]"), Some(1_050_000)); assert_eq!(default_context("devin/swe-2"), None);
        assert_eq!(table["devin/swe-2"]["note"], "no price");
        assert!(table.get("?").is_none() && table.get("claude-opus-5-5[1m]").is_none());
        assert_eq!(report["updated"], json!(["claude-opus-5-5"])); assert_eq!(report["added"], json!(["gpt-oss-120b-medium"]));
        assert_eq!(report["missing"], json!(["gpt-6-astra", "devin/swe-2"]));
    }

    /// The names of the models in the core's ledger are what the workspaces wrote into their usage records. A name that
    /// is not a model's — one of 64 KB that the source "knows" by its start, a name with a space, a tag — becomes no row of
    /// the table; a row such a name got before leaves the table like any model that is current no more.
    #[test]
    fn a_name_from_the_ledger_becomes_a_row_only_when_it_can_be_a_models_name() {
        let src = parse_source(&json!({ "data": [{ "id": "anthropic/claude-opus-5.5", "context_length": 200000, "pricing": { "prompt": "0.000004", "completion": "0.00002", "input_cache_read": "0.0000002", "input_cache_write": "0.000005" } }] }));
        // every part of eight digits is "a date" for the lookup: the source knows the long name as Opus 5.5
        let long = format!("claude-opus-5-5{}", "-20260101".repeat(7200));
        assert!(lookup(&src, &long).is_some());
        let by_model = |names: &[&str]| -> Vec<Value> { names.iter().map(|n| json!({ "key": n, "cost_usd": 0.0, "input": 1, "output": 1 })).collect() };
        let ledger = by_model(&["claude-opus-5-5", "agentverse-gate/kimi-k3", "claude-opus-5-5-20260101", long.as_str(), "gpt 6", "<b>x</b>", "the model", "?", "", "claude-3-5-sonnet@20240620", "gpt-6.2-sol:batch", "claude-fable-5-2[1m]"]);
        let used = used_models(&ledger);
        assert_eq!(used, ["claude-opus-5-5", "agentverse-gate/kimi-k3", "claude-opus-5-5-20260101", "claude-3-5-sonnet@20240620", "gpt-6.2-sol:batch", "claude-fable-5-2[1m]"]);
        assert!(used_models(&[json!({ "key": 7 }), json!("x"), json!({ "name": "gpt-6.2-sol" })]).is_empty());
        for (name, ok) in [("m", true), (&*"m".repeat(120), true), (&*"m".repeat(121), false), ("a/b.c-d_e:f@g[1m]", true), ("a b", false), ("a\tb", false), ("a\"b", false), ("a{b}", false), ("a,b", false), ("a\\b", false), ("ä", false), ("", false)] { assert_eq!(crate::ids::model_name(name), ok, "{name:?}"); }
        // the sync with these names: a row for each that is a model's name, none for the rest
        let table = default_prices();
        let rows = table.as_object().unwrap().len();
        let (next, report) = merge(&table, &used, &src, 1_797_000_000, false);
        assert_eq!(next.as_object().unwrap().len(), rows + 3, "{}", report["added"]);
        assert!(next.get(&long).is_none() && next.get("gpt 6").is_none() && next["claude-opus-5-5-20260101"]["input"] == 4.0 && next["agentverse-gate/kimi-k3"]["note"] == "no price" && next.get("claude-3-5-sonnet@20240620").is_some());
        assert!(next.as_object().unwrap().keys().all(|k| k.len() <= 120));
        // a table that got such rows before the check: once the lists are whole, a row without a price goes at once, a
        // priced one is marked and goes after the term — the ledger no longer keeps them current
        let mut dirty = next.clone();
        dirty[long.as_str()] = json!({ "input": 4.0, "output": 20.0, "source": "openrouter", "source_id": "anthropic/claude-opus-5.5", "synced_at": 1 });
        dirty["gpt 6"] = json!({ "note": "no price" });
        let current: Vec<String> = default_prices().as_object().unwrap().keys().cloned().chain(used_models(&by_model(&[long.as_str(), "gpt 6", "claude-opus-5-5-20260101", "agentverse-gate/kimi-k3", "claude-3-5-sonnet@20240620"]))).collect();
        let (cleaned, _) = merge(&dirty, &current, &src, 1_797_000_000, true);
        assert!(cleaned.get("gpt 6").is_none() && cleaned[long.as_str()]["gone_at"] == 1_797_000_000u64 && cleaned["claude-opus-5-5-20260101"].get("gone_at").is_none());
        let (later, _) = merge(&cleaned, &current, &src, 1_797_000_000 + GONE_KEEP_SECS + 1, true);
        assert!(later.get(&long).is_none() && later.get("claude-opus-5-5-20260101").is_some());
    }

    /// The sync saves the whole settings: with a record that does not read it refuses before anything is asked, and writes nothing.
    /// With a list of agents that does not read no row leaves the table: the model set on an agent only looks gone.
    #[tokio::test]
    async fn the_sync_writes_over_nothing_it_could_not_read() {
        let source = { let r = axum::Router::new().fallback(|| async { Json(json!({ "data": [{ "id": "openai/gpt-6.2-sol", "pricing": { "prompt": "0.000002", "completion": "0.00001" } }] })) }); let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let a = l.local_addr().unwrap(); tokio::spawn(async move { axum::serve(l, r).await.unwrap(); }); format!("http://{a}/models") };
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        rec.answer("GET /api/usage", json!({ "by_model": [] }));
        rec.answer("GET /api/llm/routes", json!({ "routes": [] }));
        rec.answer("GET /api/gate/models", json!({ "targets": [{ "models": [{ "id": "gpt-6.2-sol" }] }] }));
        let text = "{\"limits\": [{\"scope\": \"total\"";
        app.store.put_text("settings", text);
        assert_eq!(sync(State(app.clone())).await.unwrap_err().0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!((app.store.kv_text("settings").as_deref(), rec.seen().len()), (Some(text), 0));
        // the row of a model no list names but the agents'
        let table = json!({ "prices_source": source, "timezone": "Asia/Dubai", "prices": { "kimi-of-an-agent": { "note": "no price" } } });
        let agents = json!([{ "id": "ag", "model": "kimi-of-an-agent" }]);
        for (list, stays) in [(agents.to_string().as_str(), true), ("[{\"id\": \"ag\", \"model\": \"kimi", true), ("\"x\"", true), ("[]", false)] {
            app.store.put_kv("settings", &table).unwrap();
            app.store.put_text("agents", list);
            let r = sync(State(app.clone())).await.unwrap().0;
            let now = crate::api::settings_of(&app).unwrap();
            assert_eq!((now["prices"].get("kimi-of-an-agent").is_some(), now["prices"]["gpt-6.2-sol"]["input"].as_f64(), now["timezone"].as_str()), (stays, Some(2.0), Some("Asia/Dubai")), "{list}: {r}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The models of the steps of the workflows are current: of every scheme, and of a run that goes on by a copy from before an edit. A step's first turn is counted by the row, and a limit of money
    /// holds by it. A model that only a run that is over has named goes as any; and while the schemes do not read, or one of them, nothing goes.
    #[tokio::test]
    async fn sync_keeps_the_prices_of_the_steps() {
        let source = { let r = axum::Router::new().fallback(|| async { Json(json!({ "data": [{ "id": "openai/gpt-6.2-sol", "pricing": { "prompt": "0.000002", "completion": "0.00001" } }] })) }); let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let a = l.local_addr().unwrap(); tokio::spawn(async move { axum::serve(l, r).await.unwrap(); }); format!("http://{a}/models") };
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        rec.answer("GET /api/usage", json!({ "by_model": [] })); rec.answer("GET /api/llm/routes", json!({ "routes": [] })); rec.answer("GET /api/gate/models", json!({ "targets": [{ "models": [{ "id": "gpt-6.2-sol" }] }] }));
        let scheme = |models: &[&str]| json!({ "v": 1, "placed": false, "steps": std::iter::once(json!({ "id": "s0", "kind": "start" })).chain(models.iter().enumerate().map(|(i, m)| json!({ "id": format!("s{}", i + 1), "kind": "agent", "engine": "pi", "model": m, "task": "x" }))).collect::<Vec<_>>(), "arrows": [] }).to_string();
        crate::flows::insert_flow(&app, &crate::flows::Flow { id: "fl_1".into(), workspace: "ws".into(), name: "x".into(), graph: scheme(&["agentverse-gate/of-a-step", "", "deepseek-official/of-another"]), ..Default::default() }).unwrap();
        for (n, state, model) in [(1, "done", "of-a-run-that-is-over"), (2, "open", "of-the-run")] { app.store.tx(|c| { c.execute("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at, graph) VALUES ('fl_1', ?1, 'manual', ?1, 1, ?2, 1, ?3)", rusqlite::params![n, state, scheme(&[model])])?; Ok(()) }).unwrap(); }
        let all = ["of-a-step", "of-another", "of-the-run", "of-a-run-that-is-over", "of-nobody"];
        let left = |what: &str| { let (app, source, what) = (app.clone(), source.clone(), what.to_string()); async move {
            // (a row without a price goes at once when nothing names its model)
            app.store.put_kv("settings", &json!({ "prices_source": source, "prices": all.iter().map(|m| (m.to_string(), json!({ "note": NO_PRICE.now() }))).collect::<serde_json::Map<_, _>>() })).unwrap();
            let r = sync(State(app.clone())).await.unwrap().0; let now = crate::api::settings_of(&app).unwrap();
            assert_eq!(now["prices"]["gpt-6.2-sol"]["input"], 2.0, "{what}: {r}");
            all.into_iter().filter(|m| now["prices"].get(*m).is_some()).collect::<Vec<_>>()
        } };
        assert_eq!(left("by the schemes and the open run").await, ["of-a-step", "of-another", "of-the-run"]);
        app.store.tx(|c| { c.execute("INSERT INTO flows (id, workspace, name, updated_at, graph) VALUES ('fl_2', 'ws', 'x', 1, '{\"v\": 1, \"steps\"')", [])?; Ok(()) }).unwrap(); assert_eq!(left("one scheme does not read").await, all);
        app.store.tx(|c| { c.execute("DELETE FROM flows WHERE id = 'fl_2'", [])?; c.execute("ALTER TABLE flows RENAME TO flows_away", [])?; Ok(()) }).unwrap(); assert_eq!(left("the workflows do not read").await, all);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn defaults_cover_current_models() {
        let d = default_prices();
        for id in ["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "gpt-6.2-astra", "gpt-6.2-sol", "gpt-6-astra", "gpt-6.1-sol", "gemini-4-hydrogen"] { assert!(d.get(id).is_some(), "{id}"); }
        assert_eq!(d["claude-fable-5-1"]["cache_read"], 0.25); assert_eq!(d["claude-opus-5-5"]["output"], 20.0); assert_eq!(d["claude-fable-5-2"]["input"], 8.0);
    }

    #[test]
    fn a_tiered_variant_is_priced_as_its_model() {
        assert_eq!(candidates("gemini-4-hydrogen-tiered-xhigh"), vec!["google/gemini-4-hydrogen-tiered", "google/gemini-4-hydrogen"]);
        assert_eq!(candidates("gemini-3.8-flash-tiered"), vec!["google/gemini-3.8-flash-tiered", "google/gemini-3.8-flash"]);
        assert_eq!(candidates("devin/gemini-3-8-flash-tiered"), vec!["devin/gemini-3-8-flash-tiered", "google/gemini-3-8-flash-tiered", "google/gemini-3.8-flash-tiered", "google/gemini-3-8-flash", "google/gemini-3.8-flash"], "the dashed spelling of a version finds the dotted id of the source");
        assert_eq!(candidates("gemini-4-hydrogen-high"), vec!["google/gemini-4-hydrogen"]);
        let src: BTreeMap<String, Price> = [("google/gemini-4-hydrogen".to_string(), Price { input: 1.5, output: 7.5, cache_read: 0.075, cache_write: 0.0833, context: Some(1048576) })].into_iter().collect();
        assert_eq!(lookup(&src, "gemini-4-hydrogen-tiered-high").map(|(k, p)| (k, p.input)), Some(("google/gemini-4-hydrogen", 1.5)));
        assert_eq!(lookup(&src, "gemini-4-hydrogen").map(|(k, _)| k), Some("google/gemini-4-hydrogen"));
        assert!(lookup(&src, "gemini-4-hydrogen-sonar").is_none(), "a variant of another name is not guessed");
    }

    #[test]
    fn rows_of_models_that_are_gone_leave_the_table() {
        let src: BTreeMap<String, Price> = [("anthropic/claude-opus-5.5", 4.0), ("anthropic/claude-fable-5.1", 10.0), ("openai/gpt-6.1-sol", 2.0), ("moonshotai/kimi-k3", 0.2), ("x-ai/grok-4.6", 2.0)]
            .into_iter().map(|(k, i)| (k.to_string(), Price { input: i, output: i * 5.0, cache_read: 0.0, cache_write: 0.0, context: None })).collect();
        let or = |id: &str, input: f64| json!({ "input": input, "output": input * 5.0, "cache_read": 0.0, "cache_write": 0.0, "source": "openrouter", "source_id": id, "synced_at": 1 });
        let t0: u64 = 1_800_000_000;
        let before = json!({
            "claude-opus-5-5": or("anthropic/claude-opus-5.5", 4.0),                    // listed now
            "devin/claude-fable-5-1": or("anthropic/claude-fable-5.1", 10.0),           // a priced row of a channel that is gone whole
            "devin/swe-2": { "note": "no price" },                                      // a row with no price of that channel
            "claude-opus-4-6-thinking": { "note": "no price" },                         // no price, no channel prefix, not listed
            "grok-4.6": or("x-ai/grok-4.6", 2.0),                                       // priced, not listed: kept for the term
            "kimi-k3": { "input": 0.2, "output": 16.0, "source": "openrouter", "source_id": "moonshotai/kimi-k3", "synced_at": 1, "gone_at": t0 - GONE_KEEP_SECS - 1 },   // missed long ago
            "gpt-6.1-sol": { "input": 2.0, "output": 10.0, "source": "openrouter", "source_id": "openai/gpt-6.1-sol", "synced_at": 1, "gone_at": t0 - 3600 },             // missed an hour ago and back
            "my-own-model": { "input": 1.0, "output": 2.0 },                            // written by hand: never touched
            "gpt-6-astra": { "input": 0.0, "output": 0.0, "note": "the subscription" },         // a mark of another kind: never touched
            "kiro/claude-opus-5-5": { "note": "no price" }                              // its channel is still listed, the model is not
        });
        let current: Vec<String> = ["claude-opus-5-5[1m]", "gpt-6.1-sol", "kiro/claude-sonnet-5-5"].iter().map(|s| s.to_string()).collect();
        let (table, report) = merge(&before, &current, &src, t0, true);
        let has = |id: &str| table.get(id).is_some();
        assert!(has("claude-opus-5-5") && table["claude-opus-5-5"].get("gone_at").is_none());
        assert!(!has("devin/swe-2") && has("devin/claude-fable-5-1") && table["devin/claude-fable-5-1"]["gone_at"] == t0, "a channel that is gone whole is no exception: its priced row waits the term too (the catalog flickers by channels), the one with no price goes");
        assert!(!has("claude-opus-4-6-thinking") && !has("kiro/claude-opus-5-5"), "a row with no price is not kept for a model nothing lists");
        assert!(has("grok-4.6") && table["grok-4.6"]["gone_at"] == t0 && table["grok-4.6"]["input"] == 2.0, "a priced row is kept and the day it was missed is written down");
        assert!(!has("kimi-k3"), "missed for longer than the term");
        assert!(has("gpt-6.1-sol") && table["gpt-6.1-sol"].get("gone_at").is_none(), "met again — the mark is taken off");
        assert!(has("my-own-model") && has("gpt-6-astra") && table["my-own-model"].get("gone_at").is_none(), "rows the sync did not make are left alone");
        assert_eq!(table["kiro/claude-sonnet-5-5"]["note"], "no price", "a model listed now gets its row even with no price");
        let mut dropped: Vec<String> = report["dropped"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect(); dropped.sort();
        assert_eq!(dropped, vec!["claude-opus-4-6-thinking", "devin/swe-2", "kimi-k3", "kiro/claude-opus-5-5"]);
        assert!(!report["missing"].as_array().unwrap().iter().any(|v| dropped.contains(&v.as_str().unwrap().to_string())), "what was dropped is not reported missing");
        // the term: a second sync a day later keeps the mark and the row; one after the term drops it
        let (later, _) = merge(&table, &current, &src, t0 + 86400, true);
        assert_eq!(later["grok-4.6"]["gone_at"], t0);
        let (after, rep) = merge(&later, &current, &src, t0 + GONE_KEEP_SECS + 1, true);
        let mut gone: Vec<String> = rep["dropped"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect(); gone.sort();
        assert!(after.get("grok-4.6").is_none() && after.get("devin/claude-fable-5-1").is_none() && gone == vec!["devin/claude-fable-5-1", "grok-4.6"]);
        // a gate did not answer: nothing is dropped and no mark is put, whatever the catalog looks like
        let (kept, rep) = merge(&before, &current, &src, t0, false);
        assert!(["devin/claude-fable-5-1", "devin/swe-2", "claude-opus-4-6-thinking", "grok-4.6", "kimi-k3", "kiro/claude-opus-5-5"].iter().all(|id| kept.get(*id).is_some()) && rep["dropped"] == json!([]));
        assert!(kept["grok-4.6"].get("gone_at").is_none());
    }

    #[test]
    fn rows_go_only_when_every_list_of_current_models_was_read() {
        assert!(may_prune(true, true, true));
        assert!(!may_prune(false, true, true), "a gate that did not answer");
        assert!(!may_prune(true, false, true), "the year's usage was not read: the models used over the year would look gone");
        assert!(!may_prune(true, true, false), "the routes were not read");
    }

    #[test]
    fn a_model_that_is_set_but_has_not_run_yet_is_current() {
        let settings = json!({ "defaults": { "claude": "claude-fable-5-2[1m]", "codex": "", "pi": "agentverse-gate/gpt-6.2-astra", "perm_claude": "acceptEdits" } });
        let agents = json!([{ "id": "ag_1", "provider": "antigravity", "model": "gemini-4-hydrogen-high" }, { "id": "ag_2", "provider": "claude", "model": null }, { "id": "ag_3", "provider": "pi", "model": " agentverse-gate/kimi-k3 " }]);
        let bots = json!([{ "id": "b1", "model": "claude-opus-5-5", "worker_model": "claude-haiku-5-5", "memory": { "sleep_model": "claude-sonnet-5-5" } }, { "id": "b2", "model": "", "worker_model": "" }]);
        let mut got = configured_models(&settings, &agents, &bots); got.sort();
        assert_eq!(got, vec!["claude-fable-5-2[1m]", "claude-haiku-5-5", "claude-opus-5-5", "claude-sonnet-5-5", "gemini-4-hydrogen-high", "gpt-6.2-astra", "kimi-k3"], "the models only — not the default permission mode kept beside them");
        assert!(configured_models(&json!({}), &json!(null), &json!("x")).is_empty());
        // DeepSeek Harness's default carries its route in front, the gate's or its own: the row is the model's
        assert_eq!(configured_models(&json!({ "defaults": { "dsh": "deepseek-official/deepseek-flash" } }), &json!([]), &json!([])), ["deepseek-flash"]);
        assert_eq!(configured_models(&json!({ "defaults": { "dsh": "agentverse-gate/deepseek-v4-pro" } }), &json!([]), &json!([])), ["deepseek-v4-pro"]);
        // such a model keeps its priced row though no gate lists it and nothing has used it
        let src: BTreeMap<String, Price> = [("openai/gpt-6.2-astra".to_string(), Price { input: 8.0, output: 40.0, cache_read: 0.4, cache_write: 10.0, context: None })].into_iter().collect();
        let before = json!({ "gpt-6.2-astra": { "input": 8.0, "output": 40.0, "source": "openrouter", "source_id": "openai/gpt-6.2-astra", "synced_at": 1, "gone_at": 1 }, "claude-fable-5-2": { "note": "no price" } });
        let (table, rep) = merge(&before, &got, &src, 1_800_000_000, true);
        assert!(table["gpt-6.2-astra"].get("gone_at").is_none() && table.get("claude-fable-5-2").is_some() && rep["dropped"] == json!([]), "the [1m] mark and the provider prefix do not hide the model");
    }
}
