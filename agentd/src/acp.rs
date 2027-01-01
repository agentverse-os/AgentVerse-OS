//! Providers over ACP — the Agent Client Protocol: line-delimited JSON-RPC 2.0 over stdio, one protocol for pi (the
//! `pi-acp` adapter on top of `pi --mode rpc`), Oh My Pi (`omp acp`), DeepSeek Harness (`dsh --profile acp`, dsh.rs) and
//! the other agents of the ACP registry (Gemini CLI, the first of them, is retired — engines.rs `RETIRED`). We are the
//! client: `initialize` → `session/new` | `session/load` | `session/resume` → `session/prompt` (the answer arrives when the
//! turn is over); the agent sends `session/update` notifications (text and thought chunks, tool calls and their results,
//! plan, commands, mode, context usage) and `session/request_permission` requests. All of it lands in the same journal as
//! for Claude and Codex — there is one Chat card. We do not delegate the file system and terminal over ACP (the agent works
//! with the container disk itself); the workspace's MCP servers go with `session/new` (mcp.rs `acp_servers`) — pi, whose
//! adapter forgets them, reads them from its own file.
use crate::session::{Pending, Session, Status};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub const PROTOCOL_VERSION: u64 = 1;
/// How much of a change of files the card of a request shows (the record that waits — dsh.rs `kept` — has less).
pub const CHANGE_SHOWN: usize = 20_000;

/// ACP session state inside our session.
#[derive(Default)]
pub struct AcpState {
    pub session_id: Option<String>,
    /// Process start marker: request ids start from zero at every start, the journal is one for all starts — and for all the engines of the chat
    /// (session.rs `forget_engine`)
    pub epoch: u64,
    /// Resume: the history is replayed by the agent as `session/update`, we do not put it into the journal
    /// (it is already there)
    pub loading: bool,
    /// Accumulate text and thought chunks: into the journal on a tool call and at the end
    /// of the turn
    pub text: String,
    pub thought: String,
    /// Tool calls of the turn: id → (card name, agent title, accumulated output)
    pub tools: HashMap<String, (String, String, String)>,
    pub tool_order: Vec<String>,
    /// `modes` from the session/new answer: { currentModeId, availableModes: [{id, name,
    /// description}] }
    pub modes: Value,
    /// `models` (an unstable ACP field): { currentModelId, availableModels: [{modelId, name, description}] }
    pub models: Value,
    pub config_options: Value,
    /// `available_commands_update`: [{name, description, input}]
    pub commands: Vec<Value>,
    /// `usage_update` (unstable): { used, size, cost? }
    pub usage: Option<Value>,
    pub turn_started_ms: u64,
    pub turn_text: String,
    pub auth_methods: Vec<Value>,
    pub load_session: bool,
    /// Current model according to the agent (currentModelId or the model
    /// from init)
    pub model: Option<String>,
    /// pi: how many toolResult records from the session file have already been shown (bash output
    /// arrives only there)
    pub pi_tool_idx: usize,
    /// is a turn in progress (between session/prompt and its answer): agent text outside a turn is a service
    /// note, not an answer
    pub in_turn: bool,
    /// The agent's modes live in configOptions (`mode`) rather than in `modes` (omp): switch via
    /// session/set_config_option
    pub mode_via_config: bool,
    /// `sessionCapabilities.resume` of the agent: its session is brought back by `session/resume`, without a replay of the
    /// history (DeepSeek Harness, which has no `session/load`)
    pub resume_session: bool,
    /// `promptCapabilities.image` of the agent, when it said it in so many words: whether a message to it may carry a
    /// picture (none — it did not say, or was not asked yet; kept with the session, `acp.json`). The app offers the clip
    /// and the camera by it (`images_taken`)
    pub images: Option<bool>,
    /// What each tool call of the turn asks for, by its id: a permission request may name the call and nothing else
    /// (renewed by the call's updates, gone when the call or the turn ends)
    pub tool_inputs: HashMap<String, Call>,
    /// The ids two calls of a turn came under: which of them a request by that id means cannot be told
    pub tool_twice: std::collections::HashSet<String>,
    /// The effort a new session of the agent started on (its option's value before anything set it): what "auto" goes
    /// back to where the agent offers no value for "the model's own"
    pub effort_default: Option<String>,
    /// DeepSeek Harness: where the reading of its session files stands (dsh.rs `Tally` — the tokens of a turn), and
    /// whether this process was already told the harness finds no sandbox
    pub dsh: crate::dsh::Tally,
    pub sandbox_told: bool,
    /// What the engine's launcher said for itself before the protocol began (a line of its stderr that starts with its
    /// name): the reason of a start that never answered — DeepSeek Harness refuses to start over a `.env` of the working
    /// directory that sets where it runs or where it sends (`dsh: … sets "NAME", which only the launching environment may
    /// set`), and says so only there
    pub start_said: Option<String>,
}

/// What a call of a tool asks for: its input, kept short (dsh.rs `kept`); `told` — the agent has said it, and it is not the call's title standing in the place of
/// it; `cut` — some of it was left out. By the two a request for the owner's decision is known to be shown whole.
#[derive(Clone, Default)]
pub struct Call { pub input: Value, pub told: bool, pub cut: bool }
impl Call {
    /// `raw` — what the agent gave as the input of the call; `input` — that, and what stands beside it.
    fn of(name: &str, raw: Option<&Value>, input: Value) -> Call {
        let says = match (name, raw) { (_, None) => false, ("Bash", Some(r)) => r.get("command").and_then(|c| c.as_str()).is_some_and(|c| !c.trim().is_empty()), _ => true };
        let short = crate::dsh::kept(&input);
        Call { told: says || name != "Bash" && input.get("diff").is_some(), cut: short != input, input: short }
    }
    /// The call as an update or a request tells it again: an input takes the place of the one there was, and so does a change of files.
    fn again(self, name: &str, raw: Option<&Value>, change: Option<&str>) -> Call {
        if raw.is_none() && change.is_none() { return self }
        let mut input = raw.cloned().or_else(|| Some(self.input.clone()).filter(|i| i.is_object())).unwrap_or_else(|| json!({}));
        if let Some(d) = change.map(Value::from).or_else(|| self.input.get("diff").cloned()) { input["diff"] = d; }
        let now = Call::of(name, raw, input);
        if raw.is_some() { now } else { Call { told: now.told || self.told, cut: now.cut || self.cut, input: now.input } }
    }
}
/// The input an agent gave with a call or a word about it; None — it gave none, or an empty one.
fn raw_input(u: &Value) -> Option<&Value> { u.get("rawInput").filter(|r| r.as_object().is_some_and(|o| !o.is_empty())) }

/// The entry of an agent's `configOptions` with this id.
pub fn config_option<'a>(config: &'a Value, id: &str) -> Option<&'a Value> { config.as_array()?.iter().find(|o| o.get("id").and_then(|i| i.as_str()) == Some(id)) }

/// The choices of a select option, flat: an agent may give them in groups (`{group, name, options: […]}` — DeepSeek
/// Harness groups its models by route).
pub fn option_choices(option: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    for c in option.get("options").and_then(|v| v.as_array()).into_iter().flatten() {
        match c.get("options").and_then(|g| g.as_array()) { Some(group) if c.get("value").is_none() => out.extend(group.iter()), _ => out.push(c) }
    }
    out
}

/// A model as the product keeps it: DeepSeek Harness's JSON pair `["route","model"]` is `route/model` (dsh.rs `shown`);
/// any other value is itself.
pub fn model_shown(wire: &str) -> String { crate::dsh::shown(wire).unwrap_or_else(|| wire.to_string()) }

/// The models of the agent's `model` option: (the agent's own value, the value the product keeps, the choice).
pub fn model_choices(config: &Value) -> Vec<(String, String, Value)> {
    let Some(o) = config_option(config, "model") else { return Vec::new() };
    option_choices(o).into_iter().filter_map(|c| { let w = c.get("value")?.as_str()?; Some((w.to_string(), model_shown(w), c.clone())) }).collect()
}

/// The option by which an agent is told how hard its model thinks: DeepSeek Harness's `reasoning_effort` (ACP's category
/// `thought_level`). It is there only for a model that has such levels.
pub fn effort_option(config: &Value) -> Option<&Value> {
    config.as_array()?.iter().find(|o| o.get("id").and_then(|i| i.as_str()) == Some("reasoning_effort") || o.get("category").and_then(|c| c.as_str()) == Some("thought_level"))
}

/// Whether the app may offer a picture for a message to the agent (the clip, the camera, a paste): what the agent said
/// of it (`AcpState::images`). An agent that said nothing is taken as before — pictures go to it — except DeepSeek
/// Harness: it always says, takes them only on a route that declares pictures (not the gate's), and turns the whole
/// message down otherwise (`inline image prompts were not advertised by this connection`), so until it says yes there
/// is nothing to offer.
pub fn images_taken(dsh: bool, said: Option<bool>) -> bool { said.unwrap_or(!dsh) }

/// What an agent's error says: its message, and the details beside it (`data.details` of the adapters, a string, or
/// whatever the agent put there) — otherwise only "Internal error" is visible.
fn rpc_error_details(err: &Value) -> String {
    err.get("data").map(|d| d.get("details").and_then(|x| x.as_str()).map(str::to_string).unwrap_or_else(|| if d.is_string() { d.as_str().unwrap_or("").to_string() } else { d.to_string() })).filter(|d| !d.is_empty() && d != "null").map(|d| d.chars().take(300).collect::<String>()).unwrap_or_default()
}

/// `modes` from the configOptions entry with id `mode`: { currentModeId, availableModes: [{id, name,
/// description}] }
pub fn modes_from_config(config: &Value) -> Option<Value> {
    let o = config.as_array()?.iter().find(|o| o.get("id").and_then(|i| i.as_str()) == Some("mode"))?;
    let opts: Vec<Value> = o.get("options")?.as_array()?.iter().filter_map(|v| Some(json!({ "id": v.get("value")?.as_str()?, "name": v.get("name").and_then(|n| n.as_str()).unwrap_or(v.get("value")?.as_str()?), "description": v.get("description") }))).collect();
    if opts.is_empty() { return None }
    Some(json!({ "currentModeId": o.get("currentValue"), "availableModes": opts }))
}

fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

/// Tool name for the card from the ACP kind (`kind`) and title: the Chat card knows Bash/Edit/Read/Grep/WebFetch/Agent.
pub fn tool_name(kind: Option<&str>, title: &str, raw_input: &Value) -> String {
    match kind.unwrap_or("") {
        "execute" => "Bash", "edit" => "Edit", "delete" | "move" => "Bash", "read" => "Read", "search" => "Grep", "fetch" => "WebFetch", "think" => "Agent",
        _ => {
            // ACP agents put the tool name into rawInput or the title ("run_shell_command", "bash", "edit")
            let t = title.to_ascii_lowercase();
            if t.contains("shell") || t.contains("bash") || t.starts_with("run ") || raw_input.get("command").is_some() { "Bash" } else if t.contains("edit") || t.contains("write") || t.contains("replace") { "Edit" } else if t.contains("read") { "Read" } else if t.contains("search") || t.contains("grep") || t.contains("glob") || t.contains("find") { "Grep" } else if t.contains("fetch") || t.contains("http") { "WebFetch" } else { "Tool" }
        }
    }.to_string()
}

/// Text from ACP content blocks (ToolCallContent: `content` with a ContentBlock, `diff`,
/// `terminal`).
pub fn content_text(content: &Value) -> String {
    let mut out = String::new();
    for c in content.as_array().cloned().unwrap_or_default() {
        match c.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "content" => { if let Some(t) = c.pointer("/content/text").and_then(|t| t.as_str()) { out.push_str(t); out.push('\n'); } }
            "diff" => {
                let path = c.get("path").and_then(|p| p.as_str()).unwrap_or("");
                let old = c.get("oldText").and_then(|p| p.as_str()).unwrap_or("");
                let new = c.get("newText").and_then(|p| p.as_str()).unwrap_or("");
                out.push_str(&format!("--- {path}\n"));
                for l in old.lines() { out.push_str(&format!("- {l}\n")); }
                for l in new.lines() { out.push_str(&format!("+ {l}\n")); }
            }
            "text" => { if let Some(t) = c.get("text").and_then(|t| t.as_str()) { out.push_str(t); out.push('\n'); } }
            "terminal" => { out.push_str("[terminal]\n"); }
            _ => {}
        }
    }
    out
}

/// The changes of files among such blocks (`diff`), apart from the agent's other words: the files and the lines. None — there are none.
pub fn change_text(content: Option<&Value>) -> Option<String> {
    let blocks: Vec<Value> = content?.as_array()?.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("diff")).cloned().collect();
    Some(content_text(&Value::Array(blocks))).filter(|t| !t.is_empty())
}

/// Session mode in the agent's terms: whatever the agent listed in availableModes is accepted as is; a name it did not list
/// is not passed on.
pub fn map_mode(mode: &str, available: &[String]) -> Option<String> {
    // ACP engines name modes their own way: compare case-insensitively and ignoring `_`/`-`
    let norm = |s: &str| s.chars().filter(|c| *c != '_' && *c != '-').collect::<String>().to_ascii_lowercase();
    available.iter().find(|a| norm(a) == norm(mode)).cloned()
}

/// Permission option for the owner's answer: allow (+ remember) → allow_always, otherwise allow_once; deny →
/// reject_once / reject_always; nothing suitable — cancel.
pub fn pick_option(options: &Value, behavior: &str, remember: bool) -> Option<String> {
    let opts: Vec<(String, String)> = options.as_array().cloned().unwrap_or_default().iter().filter_map(|o| Some((o.get("optionId").and_then(|i| i.as_str())?.to_string(), o.get("kind").and_then(|k| k.as_str()).unwrap_or("").to_string()))).collect();
    let find = |kind: &str| opts.iter().find(|(_, k)| k == kind).map(|(id, _)| id.clone());
    match (behavior, remember) {
        ("allow", true) => find("allow_always").or_else(|| find("allow_once")),
        ("allow", false) => find("allow_once").or_else(|| find("allow_always")),
        (_, true) => find("reject_always").or_else(|| find("reject_once")),
        _ => find("reject_once").or_else(|| find("reject_always")),
    }
}

/// Names that Gemini CLI used to replace with its own "latest" models (resolveModel: gemini-3-flash → gemini-3.8-flash etc.)
/// and aliases with no version: never the default Gemini model of Antigravity through the gate (`pick_gemini_model`).
const GEMINI_REMAPPED: &[&str] = &["gemini-3-flash", "gemini-3.5-flash", "gemini-3-flash-preview", "gemini-3.1-flash-lite", "gemini-3.5-flash-lite", "flash", "flash-lite", "pro", "auto"];

/// Rank of a Gemini model for the default: version number (3.8 > 3.1), then pro > flash, high > plain >
/// low.
fn gemini_rank(id: &str) -> f64 {
    let ver: f64 = id.trim_start_matches("gemini-").split('-').next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let tier = if id.contains("pro") { 0.3 } else if id.contains("flash") { 0.2 } else { 0.1 };
    let think = if id.ends_with("-high") { 0.03 } else if id.ends_with("-low") { 0.01 } else { 0.02 };
    ver * 10.0 + tier + think
}

/// Words of an id that mark a Gemini model as no chat line: speech, images, robotics and the rest.
const GEMINI_NOT_CHAT: &[&str] = &["image", "lite", "tts", "transcribe", "audio", "robotics", "computer-use", "customtools", "omni", "nano-banana", "embed", "live", "realtime"];

/// How many chat variants the catalog lists beside an id of the shape `gemini-<version>-<word>` (`gemini-4-hydrogen` next to
/// `gemini-4-hydrogen-high`, `-tiered-xhigh`, …). A codename line with such variants is the current flagship, the one
/// Antigravity's own accounts offer; a lone codename entry is not (the catalog has carried a dead `gemini-4-argon`), and a
/// speech or image variant beside it proves nothing.
fn gemini_variants(id: &str, ids: &[String]) -> usize {
    let mut seg = id.trim_start_matches("gemini-").split('-');
    let (Some(ver), Some(word), None) = (seg.next(), seg.next(), seg.next()) else { return 0 };
    if ver.parse::<f64>().is_err() || word.is_empty() || !word.chars().all(|c| c.is_ascii_alphabetic()) { return 0 }
    ids.iter().filter(|x| x.strip_prefix(id).map(|rest| rest.starts_with('-') && !GEMINI_NOT_CHAT.iter().any(|w| rest.contains(w))).unwrap_or(false)).count()
}

/// Gemini chat models from the gate catalog (no image, lite, foreign prefixes or replaced names), best to worst — the
/// candidates for Antigravity's default model through the gate.
pub fn gemini_gate_models(ids: &[String]) -> Vec<String> {
    // only the chat lines — flash, pro and a flagship under a codename (`gemini_variants`): the gate catalog also carries
    // speech, transcription, robotics, computer-use, omni and stray codename entries that must never become the default.
    // Of two lines of one version the one the catalog lists with more variants stands first, then by name
    let mut v: Vec<String> = ids.iter().filter(|s| s.starts_with("gemini-") && (s.contains("flash") || s.contains("pro") || gemini_variants(s, ids) > 0) && !GEMINI_NOT_CHAT.iter().any(|w| s.contains(w)) && !s.contains('/') && !GEMINI_REMAPPED.contains(&s.as_str())).cloned().collect();
    v.sort_by(|a, b| gemini_rank(b).partial_cmp(&gemini_rank(a)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| gemini_variants(b, ids).cmp(&gemini_variants(a, ids))).then_with(|| a.cmp(b)));
    v
}

/// Default Gemini model through the gate (Antigravity in Gemini API key mode, its TUI from the "+" menu) — the best of
/// `gemini_gate_models`.
pub fn pick_gemini_model(ids: &[String]) -> Option<String> { gemini_gate_models(ids).into_iter().next() }

/// Default pi model through the gate: the newest Claude Sonnet without a dated suffix (the gate usually no longer
/// serves those), then Opus, then GPT, otherwise the first one from the catalog.
pub fn pick_pi_model(ids: &[String]) -> Option<String> {
    let ver = |s: &str, prefix: &str| -> Option<(u32, u32)> {
        let mut nums: Vec<u32> = Vec::new();
        for seg in s.strip_prefix(prefix)?.split(|c| c == '-' || c == '.') {
            if let Ok(n) = seg.parse::<u32>() { if n >= 1000 { return None } nums.push(n); }
        }
        Some((*nums.first()?, nums.get(1).copied().unwrap_or(0)))
    };
    for prefix in ["claude-sonnet-", "claude-opus-", "gpt-"] {
        if let Some(best) = ids.iter().filter_map(|s| ver(s, prefix).map(|v| (v, s))).max_by_key(|(v, _)| *v).map(|(_, s)| s.clone()) { return Some(best) }
    }
    ids.first().cloned()
}

/// Gate provider for pi in `~/.pi/agent/models.json`: the gate's OpenAI-compatible `/v1` with the models from its
/// catalog (no image and video ones). The rest of the file is left alone; without the owner's own model settings — the
/// default is on the gate.
pub async fn pi_ensure_gate(env: &HashMap<String, String>) -> Option<String> {
    let base = env.get("OPENAI_BASE_URL")?.trim_end_matches('/').to_string();
    if !env.contains_key("OPENAI_API_KEY") { return None }
    let ids = crate::codex::gate_model_ids(env).await;
    let models: Vec<Value> = ids.iter().filter(|s| { let l = s.to_ascii_lowercase(); !l.contains("image") && !l.contains("imagine") && !l.contains("video") && !l.contains("-dd-") }).map(|id| json!({ "id": id, "name": id })).collect();
    if models.is_empty() { return None }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into());
    let dir = env.get("PI_CODING_AGENT_DIR").cloned().unwrap_or_else(|| format!("{home}/.pi/agent"));
    let _ = std::fs::create_dir_all(&dir);
    let path = format!("{dir}/models.json");
    let mut doc: Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
    if !doc.is_object() { doc = json!({}); }
    if !doc.get("providers").map(|p| p.is_object()).unwrap_or(false) { doc["providers"] = json!({}); }
    doc["providers"]["agentverse-gate"] = json!({ "baseUrl": base, "api": "openai-completions", "apiKey": "$OPENAI_API_KEY", "models": models });
    let _ = std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap_or_default());
    // model default: only if the owner configured nothing themselves (no defaultModel in
    // settings.json)
    let default = pick_pi_model(&ids);
    let spath = format!("{dir}/settings.json");
    let mut st: Value = std::fs::read(&spath).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
    if !st.is_object() { st = json!({}); }
    // …or if our provider's default disappeared from the gate catalog (otherwise every session without an explicit model
    // ends in a 404)
    let stale = st.get("defaultProvider").and_then(|p| p.as_str()) == Some("agentverse-gate") && st.get("defaultModel").and_then(|m| m.as_str()).map(|m| !ids.iter().any(|i| i == m)).unwrap_or(false);
    if st.get("defaultModel").is_none() || stale { if let Some(d) = &default { st["defaultProvider"] = json!("agentverse-gate"); st["defaultModel"] = json!(d); } }
    if st.get("quietStartup").is_none() { st["quietStartup"] = json!(true); }
    let _ = std::fs::write(&spath, serde_json::to_vec_pretty(&st).unwrap_or_default());
    default.map(|d| format!("agentverse-gate/{d}"))
}

/// Oh My Pi through the gate: the `agentverse-gate` provider in `~/.omp/agent/models.yml` (on first start omp migrates
/// models.json to models.yml and from then on reads only YAML — we write YAML right away via serde_yaml_ng, the owner's
/// other providers are preserved), context windows per family. The default model as the `--model agentverse-gate/<id>` flag
/// — we return it (omp does not read config.json with modelRoles).
pub async fn omp_ensure_gate(env: &HashMap<String, String>) -> Option<String> {
    let base = env.get("OPENAI_BASE_URL")?.trim_end_matches('/').to_string();
    if !env.contains_key("OPENAI_API_KEY") { return None }
    let ids = crate::codex::gate_model_ids(env).await;
    let models: Vec<Value> = ids.iter().filter(|s| { let l = s.to_ascii_lowercase(); !l.contains("image") && !l.contains("imagine") && !l.contains("video") && !l.contains("-dd-") }).map(|id| {
        let l = id.to_ascii_lowercase();
        let (ctx, max) = if l.starts_with("gemini") || l.contains("/gemini") { (1_000_000u64, 65_536u64) } else if l.starts_with("gpt") || l.starts_with("o3") || l.starts_with("o4") { (400_000, 128_000) } else { (200_000, 32_000) };
        json!({ "id": id, "name": id, "contextWindow": ctx, "maxTokens": max })
    }).collect();
    if models.is_empty() { return None }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into());
    let dir = format!("{home}/.omp/agent");
    let _ = std::fs::create_dir_all(&dir);
    let path = format!("{dir}/models.yml");
    let provider = json!({ "baseUrl": base, "api": "openai-completions", "apiKey": "$OPENAI_API_KEY", "models": models });
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if let Some(y) = omp_models_yaml(&existing, provider) { let _ = std::fs::write(&path, y); }
    // the first-run wizard (startup.setupWizard) is not needed in the TUI: the provider is already configured — turn it off in
    // config.yml, leave the rest alone
    let cpath = format!("{dir}/config.yml");
    let ctext = std::fs::read_to_string(&cpath).unwrap_or_default();
    let mut cfg: Value = if ctext.trim().is_empty() { json!({}) } else { serde_yaml_ng::from_str::<Value>(&ctext).unwrap_or(json!({})) };
    if !cfg.is_object() { cfg = json!({}); }
    if cfg.pointer("/startup/setupWizard") != Some(&json!(false)) {
        if !cfg.get("startup").map(|v| v.is_object()).unwrap_or(false) { cfg["startup"] = json!({}); }
        cfg["startup"]["setupWizard"] = json!(false);
        if let Ok(y) = serde_yaml_ng::to_string(&cfg) { let _ = std::fs::write(&cpath, y); }
    }
    // models.json from an older adapter (omp migrates it to YAML at start): if only our provider is there
    // — remove it
    let jpath = format!("{dir}/models.json");
    if let Some(j) = std::fs::read(&jpath).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        if j.get("providers").and_then(|p| p.as_object()).map(|p| p.len() == 1 && p.contains_key("agentverse-gate")).unwrap_or(false) { let _ = std::fs::remove_file(&jpath); }
    }
    pick_pi_model(&ids).map(|d| format!("agentverse-gate/{d}"))
}

/// omp models.yml with our provider: the other providers and other keys are preserved; None — nothing to
/// change.
pub fn omp_models_yaml(existing: &str, provider: Value) -> Option<String> {
    let mut doc: Value = if existing.trim().is_empty() { json!({}) } else { serde_yaml_ng::from_str::<Value>(existing).unwrap_or(json!({})) };
    if !doc.is_object() { doc = json!({}); }
    if !doc.get("providers").map(|p| p.is_object()).unwrap_or(false) { doc["providers"] = json!({}); }
    if doc["providers"].get("agentverse-gate") == Some(&provider) { return None }
    doc["providers"]["agentverse-gate"] = provider;
    match serde_yaml_ng::to_string(&doc) { Ok(y) => Some(y), Err(e) => { tracing::warn!("omp models.yml: {e}"); None } }
}

/// pi session file by ACP session id (pi-acp keeps the map `~/.pi/pi-acp/session-map.json`) — for the TUI `pi --session
/// <file>`.
pub fn pi_session_file(sid: &str) -> Option<String> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into());
    let v: Value = serde_json::from_slice(&std::fs::read(format!("{home}/.pi/pi-acp/session-map.json")).ok()?).ok()?;
    v.pointer(&format!("/sessions/{sid}/sessionFile")).and_then(|f| f.as_str()).map(str::to_string)
}

/// pi-acp swallows pi errors (the turn ends with end_turn and no text): look at the last assistant record in the pi session
/// file.
pub fn pi_last_error(sid: Option<&str>) -> Option<String> {
    let s = std::fs::read_to_string(pi_session_file(sid?)?).ok()?;
    let last = s.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v.get("type").and_then(|t| t.as_str()) == Some("message") && v.pointer("/message/role").and_then(|r| r.as_str()) == Some("assistant"))?;
    if last.pointer("/message/stopReason").and_then(|r| r.as_str()) != Some("error") { return None }
    Some(last.pointer("/message/errorMessage").and_then(|e| e.as_str()).unwrap_or(t!("model error")).to_string())
}

/// For bash pi-acp returns only a terminal reference (`{type: terminal}`), not the output; the output lies in the pi
/// session file as a `toolResult` record. Take the first not-yet-shown record after `skip` of them; return (text, error?,
/// new skip).
pub fn pi_tool_output(sid: Option<&str>, skip: usize) -> Option<(String, bool, usize)> {
    let s = std::fs::read_to_string(pi_session_file(sid?)?).ok()?;
    let mut seen = 0usize;
    for l in s.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if v.get("type").and_then(|t| t.as_str()) != Some("message") || v.pointer("/message/role").and_then(|r| r.as_str()) != Some("toolResult") { continue }
        seen += 1;
        if seen <= skip { continue }
        let text = content_text(v.pointer("/message/content").unwrap_or(&Value::Null));
        let is_err = v.pointer("/message/isError").and_then(|e| e.as_bool()).unwrap_or(false);
        return Some((text, is_err, seen));
    }
    None
}

/// pi turn tokens — from the session file: the sum of `usage` of the assistant records after the last user
/// message (over ACP pi-acp reports only the context usage).
pub fn pi_turn_usage(sid: Option<&str>) -> Option<Value> {
    let s = std::fs::read_to_string(pi_session_file(sid?)?).ok()?;
    let (mut inp, mut out, mut cr, mut cw, mut n) = (0u64, 0u64, 0u64, 0u64, 0u32);
    for l in s.lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if v.get("type").and_then(|t| t.as_str()) != Some("message") { continue }
        match v.pointer("/message/role").and_then(|r| r.as_str()) {
            Some("user") => break,
            Some("assistant") => {
                let g = |k: &str| v.pointer(&format!("/message/usage/{k}")).and_then(|x| x.as_u64()).unwrap_or(0);
                inp += g("input"); out += g("output"); cr += g("cacheRead"); cw += g("cacheWrite"); n += 1;
            }
            _ => {}
        }
    }
    if n == 0 { return None }
    Some(json!({ "input_tokens": inp, "output_tokens": out, "cache_read_input_tokens": cr, "cache_creation_input_tokens": cw }))
}

/// Model value for the agent: for pi it is `provider/model` — a bare name is completed from its list (our gate provider
/// first).
pub fn acp_model_value(st: &AcpState, model: &str) -> String {
    // (the agent's own value, the value the product keeps): the two differ where the agent names a model by a JSON pair
    let mut candidates: Vec<(String, String)> = model_choices(&st.config_options).into_iter().map(|(wire, shown, _)| (wire, shown)).collect();
    if let Some(ms) = st.models.get("availableModels").and_then(|a| a.as_array()) { candidates.extend(ms.iter().filter_map(|m| m.get("modelId").and_then(|x| x.as_str()).map(|id| (id.to_string(), id.to_string())))); }
    // a model the agent lists, named either way, goes by the agent's own value
    if let Some((wire, _)) = candidates.iter().find(|(wire, shown)| shown == model || wire == model) { return wire.clone() }
    if model.contains('/') { return model.to_string() }
    let suffix = format!("/{model}");
    candidates.iter().find(|(_, shown)| shown.as_str() == format!("agentverse-gate/{model}")).or_else(|| candidates.iter().find(|(_, shown)| shown.ends_with(&suffix))).map(|(wire, _)| wire.clone()).unwrap_or_else(|| model.to_string())
}

/// Antigravity through the gate: `agy`'s own Gemini API key mode — `modelProvider: "gemini"` in
/// `~/.gemini/antigravity-cli/settings.json` plus GEMINI_API_KEY and GOOGLE_GEMINI_BASE_URL from the gate environment; gate
/// models are passed as `gemini-api://<id>` (that way agy sends the id as is; "known" names like gemini-3.8-flash-high it cuts
/// down itself to gemini-3.8-flash with a thinking level, and the gate has no such id). Returns whether the gate mode is on
/// (key and address in place).
pub fn antigravity_gate(env: &HashMap<String, String>) -> bool {
    env.contains_key("GEMINI_API_KEY") && (env.contains_key("GEMINI_BASE_URL") || env.contains_key("GOOGLE_GEMINI_BASE_URL"))
}
pub fn antigravity_ensure_gate(env: &HashMap<String, String>) -> bool {
    if !antigravity_gate(env) { return false }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into());
    let dir = format!("{home}/.gemini/antigravity-cli");
    let _ = std::fs::create_dir_all(&dir);
    let path = format!("{dir}/settings.json");
    let mut st: Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
    if !st.is_object() { st = json!({}); }
    if st.get("modelProvider").and_then(|v| v.as_str()) != Some("gemini") {
        st["modelProvider"] = json!("gemini");
        let _ = std::fs::write(&path, serde_json::to_vec_pretty(&st).unwrap_or_default());
    }
    true
}
/// Model for `agy` in gate mode: `gemini-api://<id>`; its own URL forms and the mode without a gate
/// — as is.
pub fn antigravity_model(model: &str, gate: bool) -> String {
    let m = model.trim();
    if gate && !m.contains("://") && !m.starts_with("blade:") && !m.starts_with("evergreen:") { format!("gemini-api://{m}") } else { m.to_string() }
}
/// Environment variables of the Antigravity adapter/TUI: the gate address in GOOGLE_GEMINI_BASE_URL (agy reads
/// only that one).
pub fn antigravity_env(env: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if !env.contains_key("GOOGLE_GEMINI_BASE_URL") { if let Some(b) = env.get("GEMINI_BASE_URL") { v.push(("GOOGLE_GEMINI_BASE_URL".to_string(), b.clone())); } }
    v
}

/// Arguments of the google-antigravity-acp adapter: model `-m`, effort `-e` (the adapter knows only low|medium|high — anything
/// else is not passed, the model takes its default), permissions — the adapter approves everything itself by default, so in the
/// "ask" modes we set `--no-skip-permissions`, and in auto/bypass we leave the auto-approval.
pub fn antigravity_args(model: Option<&str>, effort: Option<&str>, mode: Option<&str>, gate: bool) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) { a.push("-m".into()); a.push(antigravity_model(m, gate)); }
    if let Some(e) = effort.map(str::trim).filter(|e| ["low", "medium", "high"].contains(e)) { a.push("-e".into()); a.push(e.to_string()); }
    let norm = mode.unwrap_or("default").chars().filter(|c| *c != '_' && *c != '-').collect::<String>().to_ascii_lowercase();
    if !matches!(norm.as_str(), "auto" | "yolo" | "bypasspermissions" | "dontask" | "never" | "acceptedits" | "autoedit") { a.push("--no-skip-permissions".into()); }
    a
}

/// Can the agent change the model on the fly: via `configOptions` (id `model`, as pi-acp does) or `session/set_model`
/// (an agent that returned `models`).
pub fn acp_model_switchable(st: &AcpState) -> bool {
    st.config_options.as_array().map(|a| a.iter().any(|o| o.get("id").and_then(|i| i.as_str()) == Some("model"))).unwrap_or(false)
        || st.models.get("availableModels").and_then(|a| a.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
}

impl Session {
    pub(crate) async fn acp_call(&self, method: &str, params: Value, timeout_s: u64) -> Result<Value> {
        let id = self.next_ctrl_id();
        let rx = self.ctrl_wait(&id);
        self.write(&json!({ "jsonrpc": "2.0", "id": id.parse::<u64>().map(Value::from).unwrap_or(Value::String(id.clone())), "method": method, "params": params })).await?;
        match tokio::time::timeout(std::time::Duration::from_secs(timeout_s), rx).await {
            Ok(Ok(v)) => {
                if let Some(err) = v.get("error") {
                    // error details (`data.details` of the adapters, e.g. "agy process exited before emitting init event") — into the text, otherwise only "Internal error"
                    // is visible
                    let details = Some(rpc_error_details(err)).filter(|d| !d.is_empty()).map(|d| format!(" — {d}")).unwrap_or_default();
                    bail!(said!("{method}: {} (code {}){details}", err.get("message").and_then(|m| m.as_str()).map_or_else(|| said!("error"), Into::into), err.get("code").and_then(|c| c.as_i64()).unwrap_or(0)));
                }
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Ok(Err(_)) => bail!(said!("the process ended before it answered {method}")),
            Err(_) => { self.ctrl_forget(&id); bail!(said!("no answer to {method} in {timeout_s} s")) }
        }
    }

    async fn acp_notify(&self, method: &str, params: Value) -> Result<()> {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params })).await
    }

    fn acp_persist(&self) {
        let agent = self.meta.lock().unwrap().agent.clone();
        let st = self.acp.lock().unwrap();
        let v = json!({ "agent": agent, "modes": st.modes, "models": st.models, "commands": st.commands, "config_options": st.config_options, "model": st.model, "effort_default": st.effort_default, "images": st.images });
        let _ = std::fs::write(self.dir().join("acp.json"), serde_json::to_vec(&v).unwrap_or_default());
    }

    /// `session/new` or `session/resume` with the session's MCP servers. DeepSeek Harness refuses the whole session for one
    /// server it cannot start, and names it (dsh.rs `mcp_failed`): that server is left out, the journal is told, and the
    /// session is asked for again. A session's file still held by the process that ran it before — it is on its way out —
    /// is waited for, a few times.
    pub(crate) async fn acp_open(self: &Arc<Self>, method: &str, mut params: Value, servers: &mut Vec<Value>, timeout_s: u64) -> Result<Value> {
        let mut held = 0;
        loop {
            params["mcpServers"] = json!(servers);
            let e = match self.acp_call(method, params.clone(), timeout_s).await { Ok(v) => return Ok(v), Err(e) => e };
            let text = format!("{e:#}");
            if let Some(name) = crate::dsh::mcp_failed(&text) {
                let before = servers.len();
                servers.retain(|s| s.get("name").and_then(|n| n.as_str()) != Some(name.as_str()));
                if servers.len() < before { self.note(&t!("MCP server “{name}” did not start — the chat goes on without it")); continue }
            }
            if method == "session/resume" && held < 4 && (text.contains("already owned by an active write handle") || text.contains("session is already active")) {
                held += 1;
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                continue
            }
            return Err(e)
        }
    }

    /// Start: initialize → the session it had (`session/load`, or `session/resume` where the agent has that instead — a
    /// session brought back without a replay), or `session/new`. The model — `session/set_model` (or the `model` config
    /// option) if the agent returned a model list.
    pub(crate) async fn acp_start(self: &Arc<Self>, resume: bool) -> Result<()> {
        let meta = self.meta.lock().unwrap().clone();
        let engine = crate::engines::get(&meta.agent).ok_or_else(|| anyhow!(said!("unknown engine {}", meta.agent)))?;
        { let mut st = self.acp.lock().unwrap(); st.epoch += 1; st.session_id = None; st.loading = false; st.text.clear(); st.thought.clear(); st.tools.clear(); st.tool_order.clear(); st.tool_inputs.clear(); st.tool_twice.clear(); st.sandbox_told = false; }
        let init = self.acp_call("initialize", json!({ "protocolVersion": PROTOCOL_VERSION, "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false }, "clientInfo": { "name": "cloudos-agentd", "title": "AgentVerse OS", "version": env!("CARGO_PKG_VERSION") } }), 60).await?;
        {
            let mut st = self.acp.lock().unwrap();
            st.auth_methods = init.get("authMethods").and_then(|a| a.as_array()).cloned().unwrap_or_default();
            st.load_session = init.pointer("/agentCapabilities/loadSession").and_then(|b| b.as_bool()).unwrap_or(false);
            st.resume_session = init.pointer("/agentCapabilities/sessionCapabilities/resume").map(|r| !r.is_null()).unwrap_or(false);
            st.images = init.pointer("/agentCapabilities/promptCapabilities/image").and_then(|b| b.as_bool());
        }
        let env = crate::codex::effective_env(&meta);
        let is_dsh = crate::dsh::is(engine.id);
        let gate = if is_dsh { matches!(crate::dsh::route(&env), crate::dsh::Route::Gate(_)) } else { env.contains_key("OPENAI_BASE_URL") && !env.contains_key("CODEX_HOME") };
        // `session/load` where the agent has it; `session/resume` where it has only that
        // (… and only DeepSeek Harness is brought back so: every other engine starts as it did before that one came)
        let (can_load, can_resume) = { let st = self.acp.lock().unwrap(); (st.load_session, is_dsh && !st.load_session && st.resume_session) };
        let back = resume && (can_load || can_resume);
        // a conversation this engine had and cannot bring back is lost, whatever stopped its process: a bot's worker is
        // marked so — its bot reads it and is told it when it writes (bots.rs `began_anew`)
        if resume && !can_load && !can_resume && meta.provider_session_id.is_some() { crate::bots::began_anew(self); }
        // the workspace's MCP servers; DeepSeek Harness takes a local one by the absolute path of its command and no SSE
        let mut servers = crate::mcp::acp_servers(engine.id);
        if is_dsh {
            let (kept, notes) = crate::dsh::mcp_servers(servers, &crate::dsh::path_dirs(&self.user_home()));
            servers = kept;
            for n in &notes { self.note(n); }
        }
        let mut restarted = false;
        let res = match (&meta.provider_session_id, back) {
            (Some(sid), true) => {
                let r = if can_load {
                    self.acp.lock().unwrap().loading = true;
                    let r = self.acp_call("session/load", json!({ "sessionId": sid, "cwd": meta.cwd, "mcpServers": servers }), 300).await;
                    self.acp.lock().unwrap().loading = false;
                    r
                } else { self.acp_open("session/resume", json!({ "sessionId": sid, "cwd": meta.cwd }), &mut servers, 300).await };
                match r {
                    Ok(mut v) => { if v.get("sessionId").is_none() { v["sessionId"] = json!(sid); } Ok(v) }
                    Err(e) => { tracing::warn!("session {}: {}: {e:#} — a new ACP session on the same journal", &meta.id[..8], if can_load { "session/load" } else { "session/resume" }); restarted = true; self.acp_open("session/new", json!({ "cwd": meta.cwd }), &mut servers, 120).await }
                }
            }
            _ => self.acp_open("session/new", json!({ "cwd": meta.cwd }), &mut servers, 120).await,
        };
        // not signed in: the engine's own sign-in hint (pi and Oh My Pi sign in to subscriptions in their TUI)
        if let Err(e) = &res {
            let msg = e.to_string();
            if msg.contains("-32000") || msg.to_ascii_lowercase().contains("auth") { bail!(said!("{}: a sign-in is needed — {} ({msg})", engine.title, engine.login_hint)) }
        }
        let r = res?;
        let sid = r.get("sessionId").and_then(|s| s.as_str()).ok_or_else(|| anyhow!(said!("session/new without sessionId")))?.to_string();
        // DeepSeek Harness's session is a directory of the platform's store by this name (dsh.rs `Tally`, `forget`): a
        // name that is no plain name is no session of it
        if is_dsh && !crate::dsh::plain(&sid, false) { bail!(said!("DeepSeek Harness gave its session an id that cannot be the id of a session — the chat is not running")) }
        {
            let mut st = self.acp.lock().unwrap();
            st.session_id = Some(sid.clone());
            if let Some(m) = r.get("modes").filter(|m| m.is_object()) { st.modes = m.clone(); }
            if let Some(m) = r.get("models").filter(|m| m.is_object()) { st.models = m.clone(); st.model = m.get("currentModelId").and_then(|c| c.as_str()).map(str::to_string); }
            if let Some(c) = r.get("configOptions").filter(|c| c.is_array()) { st.config_options = c.clone(); }
            // modes only in configOptions (omp: `mode` default | plan) — bring them to the modes shape, switching —
            // set_config_option
            if st.modes.is_null() { if let Some(m) = modes_from_config(&st.config_options) { st.modes = m; st.mode_via_config = true; } }
            // an agent that names a model by a JSON pair (DeepSeek Harness): the session's current one, as the product keeps it
            if st.model.is_none() { st.model = config_option(&st.config_options, "model").and_then(|o| o.get("currentValue")).and_then(|v| v.as_str()).and_then(crate::dsh::shown); }
            // the effort a session of the agent starts on, taken from a new one; one brought back carries what was set in it,
            // and what it started on is in the record of its options (`acp_persist` — read before this start writes it anew)
            let fresh = meta.provider_session_id.is_none() || !back || restarted;
            if fresh { st.effort_default = effort_option(&st.config_options).and_then(|o| o.get("currentValue")).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_string); }
            else if st.effort_default.is_none() { st.effort_default = std::fs::read(self.dir().join("acp.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v.get("effort_default").and_then(|e| e.as_str()).map(str::to_string)); }
        }
        // DeepSeek Harness: what its session files hold by now is no turn of this process (dsh.rs `Tally`)
        if is_dsh {
            let root = crate::dsh::sessions_root(&self.user_home());
            let mut tally = std::mem::take(&mut self.acp.lock().unwrap().dsh);
            tally.mark(&root, &sid);
            self.acp.lock().unwrap().dsh = tally;
        }
        {
            let mut m = self.meta.lock().unwrap();
            m.provider_session_id = Some(sid.clone());
            // the model from the agent's answer (pi: currentModelId) if the session did
            // not set its own
            if m.model.is_none() { if let Some(cur) = self.acp.lock().unwrap().model.clone() { m.model = Some(cur); } }
        }
        // a new session of the agent (not the earlier one loaded): a chat somebody has spoken in owes it what was said (retell.rs) —
        // on the record with its id, in one write —, whether the agent failed to bring its session back or never does (pi, Oh My Pi:
        // after every start). A bot's worker gets that in the first case alone, as it always did: in the second its bot is told, and
        // tells it what it needs (`began_anew`)
        let anew = meta.provider_session_id.is_none() || !back || restarted;
        let worker = meta.bot.as_ref().is_some_and(|b| b.is_worker());
        let lost = anew && (restarted || !worker) && crate::retell::lost(self, "lost", None);
        self.save_meta();
        // … and a bot's chat sends its start text with the first message (bots.rs)
        if anew { crate::bots::conversation_opened(self); }
        // pi through the gate without an explicit model: the agent's current model may have disappeared from the gate catalog (404 on
        // every turn) — check and change
        if engine.id == "pi" && gate && meta.model.is_none() {
            let cur = { let st = self.acp.lock().unwrap(); st.config_options.as_array().and_then(|a| a.iter().find(|o| o.get("id").and_then(|i| i.as_str()) == Some("model"))).and_then(|o| o.get("currentValue").and_then(|v| v.as_str()).map(str::to_string)) };
            if let Some(cur) = cur { if let Some(bare) = cur.strip_prefix("agentverse-gate/") {
                let ids = crate::codex::gate_model_ids(&env).await;
                if !ids.is_empty() && !ids.iter().any(|i| i == bare) {
                    if let Some(pick) = pick_pi_model(&ids) {
                        match self.acp_apply_model(&sid, &pick).await {
                            Ok(v) => { self.meta.lock().unwrap().model = Some(v.clone()); self.save_meta(); self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("model {cur} is no longer in the gate catalog — the chat was switched to {v}") } })); }
                            Err(e) => tracing::warn!("session {}: pi: changing the outdated model {cur}: {e:#}", &meta.id[..8]),
                        }
                    }
                }
            } }
        }
        // the session model: session/set_model if the agent returned a list
        let switchable = acp_model_switchable(&self.acp.lock().unwrap());
        if let Some(model) = meta.model.clone() {
            let current = self.acp.lock().unwrap().model.clone();
            if switchable && current.as_deref().map(|c| c != model && !c.ends_with(&format!("/{model}"))).unwrap_or(true) {
                if let Err(e) = self.acp_apply_model(&sid, &model).await { tracing::warn!("session {}: set_model {model}: {e:#}", &meta.id[..8]); self.emit(json!({ "kind": "system", "subtype": "provider_error", "data": { "message": t!("model {model}: {e:#}") } })); }
            }
        }
        // the session mode (ours or Codex's) → the agent's mode, if it knows
        // such
        let available: Vec<String> = self.acp.lock().unwrap().modes.get("availableModes").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect()).unwrap_or_default();
        if let Some(mode) = meta.permission_mode.as_deref() {
            if let Some(target) = map_mode(mode, &available) {
                let cur = self.acp.lock().unwrap().modes.get("currentModeId").and_then(|c| c.as_str()).map(str::to_string);
                if cur.as_deref() != Some(target.as_str()) {
                    let via_config = self.acp.lock().unwrap().mode_via_config;
                    let r = if via_config { self.acp_call("session/set_config_option", json!({ "sessionId": sid, "configId": "mode", "value": target }), 60).await } else { self.acp_call("session/set_mode", json!({ "sessionId": sid, "modeId": target }), 60).await };
                    if let Err(e) = r { tracing::warn!("session {}: set_mode {target}: {e:#}", &meta.id[..8]); }
                    else { self.acp.lock().unwrap().modes["currentModeId"] = json!(target); }
                }
            }
        }
        // the session's effort, where the agent has such an option for its model (DeepSeek Harness)
        if is_dsh { if let Some(effort) = meta.effort.clone() {
            if let Err(e) = self.acp_apply_effort(&sid, Some(&effort)).await { tracing::warn!("session {}: effort {effort}: {e:#}", &meta.id[..8]); self.emit(json!({ "kind": "system", "subtype": "provider_error", "data": { "message": t!("effort {effort}: {e:#}") } })); }
        } }
        self.acp_persist();
        let (modes, models, model) = { let st = self.acp.lock().unwrap(); (st.modes.clone(), st.models.clone(), st.model.clone().or(meta.model.clone())) };
        // (DeepSeek Harness has no modes of its own: the two the adapter keeps for it — dsh.rs `modes`)
        let (mode_now, mode_list) = if is_dsh { (json!(crate::dsh::mode_of(meta.permission_mode.as_deref(), crate::session::bypass_allowed())), crate::dsh::modes()) } else { (modes.get("currentModeId").cloned().unwrap_or(json!(meta.permission_mode)), modes.get("availableModes").cloned().unwrap_or(Value::Null)) };
        self.emit(json!({ "kind": "init", "model": model, "session_id": sid, "cwd": meta.cwd, "permission_mode": mode_now, "provider": engine.id, "protocol": "acp", "route": if gate { "gate" } else { "own" }, "modes": mode_list, "models": models.get("availableModels"), "loaded": resume && !anew }));
        // (nothing in a chat nobody has written in: there is nothing to forget; nor when the chat owed a retelling before this start: the
        // session that did not open knew nothing yet. An agent that never brings a session back has failed at nothing: the feed has the line of
        // the retelling when it goes)
        if restarted && lost {
            self.emit(json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": t!("The agent could not open the former conversation and began a new one. {}. The chat itself is intact.", crate::retell::promise()) } }));
        }
        if self.status() == Status::Starting { self.set_status(Status::Idle); self.drain_queue(); }
        Ok(())
    }

    /// User message → session/prompt; the answer (stopReason) means the end of the turn.
    pub(crate) async fn acp_prompt(self: &Arc<Self>, content: &Value) -> Result<()> {
        let sid = self.acp.lock().unwrap().session_id.clone().ok_or_else(|| anyhow!(said!("the ACP session has not been created yet")))?;
        // a bot's chat whose engine session has not been given its start text: in front of it all (bots.rs `preamble_for`)
        let preamble = crate::bots::preamble_for(self);
        let content = match &preamble { Some(p) => crate::bots::preamble_blocks(content, &p.text), None => content.clone() };
        let content = &content;
        let blocks: Vec<Value> = content.as_array().cloned().unwrap_or_default().into_iter().filter_map(|b| match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => Some(json!({ "type": "text", "text": b.get("text").and_then(|t| t.as_str()).unwrap_or("") })),
            Some("image") => Some(json!({ "type": "image", "data": b.pointer("/source/data").and_then(|d| d.as_str()).unwrap_or(""), "mimeType": b.pointer("/source/media_type").and_then(|d| d.as_str()).unwrap_or("image/png") })),
            _ => None,
        }).collect();
        // DeepSeek Harness: what its session files hold before the turn is not the turn's (dsh.rs `Tally`)
        if crate::dsh::is(&self.meta.lock().unwrap().agent) {
            let root = crate::dsh::sessions_root(&self.user_home());
            let mut tally = std::mem::take(&mut self.acp.lock().unwrap().dsh);
            tally.mark(&root, &sid);
            self.acp.lock().unwrap().dsh = tally;
        }
        { let mut st = self.acp.lock().unwrap(); st.turn_started_ms = now_ms(); st.turn_text.clear(); st.text.clear(); st.thought.clear(); st.in_turn = true; }
        let id = self.next_ctrl_id();
        let rx = self.ctrl_wait(&id);
        // a write that did not go opens no turn, and nothing waits for its answer
        if let Err(e) = self.write(&json!({ "jsonrpc": "2.0", "id": id.parse::<u64>().map(Value::from).unwrap_or(Value::String(id.clone())), "method": "session/prompt", "params": { "sessionId": sid, "prompt": blocks } })).await {
            self.acp.lock().unwrap().in_turn = false;
            self.ctrl_forget(&id);
            return Err(e)
        }
        // the session has taken it: a retry goes with the message alone
        if let Some(p) = &preamble { crate::bots::preamble_taken(self, p); }
        // the process this turn is of (`acp_start` counts each start): its answer ends this turn and no other
        let run = self.acp.lock().unwrap().epoch;
        let me = self.clone();
        tokio::spawn(async move {
            let r = tokio::time::timeout(std::time::Duration::from_secs(4 * 3600), rx).await;
            let (stop, err): (String, Option<String>) = match r {
                Ok(Ok(v)) => match v.get("error") {
                    Some(e) => ("error".into(), Some(me.acp_turn_error(e))),
                    None => (v.pointer("/result/stopReason").and_then(|s| s.as_str()).unwrap_or("end_turn").to_string(), None),
                },
                Ok(Err(_)) => return, // the process exited — exit is already in the journal
                Err(_) => { me.ctrl_forget(&id); ("error".into(), Some(t!("no answer to the turn in 4 hours").into())) }
            };
            me.acp_finish_turn(run, &stop, err);
        });
        Ok(())
    }

    /// What the error an agent ended a turn with says. DeepSeek Harness puts all of it into the message, under the
    /// wrappers of its ACP server (dsh.rs `error_text`), and what it says of a missing key gets the hint of where a key is
    /// given; the other agents' message stands as it is.
    fn acp_turn_error(&self, err: &Value) -> String {
        let message = err.get("message").and_then(|m| m.as_str()).unwrap_or(t!("error")).to_string();
        let agent = self.meta.lock().unwrap().agent.clone();
        if !crate::dsh::is(&agent) { return message }
        let details = rpc_error_details(err);
        let text = crate::dsh::error_text(&if details.is_empty() || message.contains(&details) { message } else { format!("{message}: {details}") });
        if let Some(hint) = crate::dsh::login_hint(&text) { self.note(&hint); }
        text
    }

    /// End of turn: report what was accumulated, write result (ACP gives no costs — tokens are zero, the turn is
    /// counted). Nothing when the process of the turn (`run`: its start, `acp_start`) has ended meanwhile — the answer and
    /// the end came in the same moment, and the end has told what there was (session.rs `watch`, bots.rs `exited`); one
    /// that ends while this is written takes the status first and leaves the conversation as it is (`idle_unless_gone`).
    pub(crate) fn acp_finish_turn(self: &Arc<Self>, run: u64, stop: &str, err: Option<String>) {
        if !self.alive() || self.acp.lock().unwrap().epoch != run { return }
        // the last message of the turn — what it said after its last call of a tool (`acp_flush` takes the text at each call) —: the
        // quiet mark is looked for there, the result keeps the whole text
        let last = self.acp.lock().unwrap().text.clone();
        self.acp_flush();
        { let mut st = self.acp.lock().unwrap(); st.in_turn = false; st.tool_inputs.clear(); st.tool_twice.clear(); }
        let (started, text, model, usage, sid) = { let st = self.acp.lock().unwrap(); (st.turn_started_ms, st.turn_text.clone(), st.model.clone(), st.usage.clone(), st.session_id.clone()) };
        let (meta_model, agent) = { let m = self.meta.lock().unwrap(); (m.model.clone(), m.agent.clone()) };
        // pi-acp returns end_turn on a model error too (404/401 from the gate) — without text; the truth comes from
        // the pi session file
        let mut stop = stop.to_string(); let mut err = err;
        if agent == "pi" && stop == "end_turn" && text.trim().is_empty() && err.is_none() {
            if let Some(e) = pi_last_error(sid.as_deref()) { stop = "error".into(); err = Some(e); }
        }
        let stop = stop.as_str();
        let is_error = stop == "error" || stop == "refusal";
        let subtype = match stop { "end_turn" => "success", "cancelled" => "interrupted", "max_tokens" => "max_tokens", "max_turn_requests" => "max_turns", "refusal" => "refusal", _ => "error_during_execution" };
        if let Some(e) = &err { self.emit(json!({ "kind": "error", "message": e })); }
        // tokens: pi keeps them only in its session file, and so does DeepSeek Harness (its own and its sub-agents', dsh.rs
        // `Tally`); the others report the context usage alone (usage_update)
        let tokens: Value = if agent == "pi" { pi_turn_usage(sid.as_deref()).unwrap_or(Value::Null) } else if crate::dsh::is(&agent) {
            let root = crate::dsh::sessions_root(&self.user_home());
            let mut tally = std::mem::take(&mut self.acp.lock().unwrap().dsh);
            let t = sid.as_deref().and_then(|s| tally.take(&root, s));
            self.acp.lock().unwrap().dsh = tally;
            t.unwrap_or(Value::Null)
        } else { Value::Null };
        let said = if text.trim().is_empty() { err.clone().unwrap_or_default() } else { text };
        let ev = json!({ "kind": "result", "subtype": subtype, "is_error": is_error, "duration_ms": now_ms().saturating_sub(started), "num_turns": 1, "total_cost_usd": Value::Null, "usage": tokens, "model_usage": Value::Null,
            "text": said, "session_id": self.acp.lock().unwrap().session_id, "model": model.or(meta_model), "stop_reason": stop, "context": usage });
        // (… and its error, apart from what the turn said: a failed turn's inbox messages say it)
        self.record_result_with(ev, Some(&last), Some(err.as_deref().unwrap_or_default()));
        self.pending.lock().unwrap().clear();
        if !self.idle_unless_gone() { return }
        // a bot's worker ends its turn as one on Claude Code does; anything else drains its queue
        self.turn_over(Some(&said), is_error);
    }

    /// Accumulated thoughts and text — into the
    /// journal.
    fn acp_flush(&self) {
        let (thought, text, model) = { let mut st = self.acp.lock().unwrap(); (std::mem::take(&mut st.thought), std::mem::take(&mut st.text), st.model.clone()) };
        if !thought.trim().is_empty() { self.emit(json!({ "kind": "assistant", "content": [{ "type": "thinking", "thinking": thought }] })); }
        if !text.trim().is_empty() { self.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": text }], "model": model })); }
        self.live_reset();
    }

    pub(crate) async fn acp_on_message(self: &Arc<Self>, v: Value) {
        let method = v.get("method").and_then(|m| m.as_str()).map(str::to_string);
        let id = v.get("id").cloned();
        match (method, id) {
            (None, Some(id)) => {
                let key = match &id { Value::Number(n) => n.to_string(), Value::String(s) => s.clone(), _ => String::new() };
                self.ctrl_resolve(&key, v);
            }
            (Some(m), Some(id)) => self.acp_on_request(&m, id, v.get("params").cloned().unwrap_or(Value::Null)).await,
            (Some(m), None) => self.acp_on_notification(&m, v.get("params").cloned().unwrap_or(Value::Null)),
            (None, None) => {}
        }
    }

    fn acp_on_notification(self: &Arc<Self>, method: &str, params: Value) {
        if method != "session/update" { return }
        if self.acp.lock().unwrap().loading { return }
        let u = params.get("update").cloned().unwrap_or(Value::Null);
        let kind = u.get("sessionUpdate").and_then(|k| k.as_str()).unwrap_or("");
        match kind {
            "agent_message_chunk" => {
                // outside a turn (an agent's text notification, e.g. after session/set_mode) — a service line, the status
                // is untouched
                let in_turn = self.acp.lock().unwrap().in_turn;
                if !in_turn { if let Some(t) = u.pointer("/content/text").and_then(|t| t.as_str()).filter(|t| !t.trim().is_empty()) { self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t.trim() } })); } return }
                if let Some(t) = u.pointer("/content/text").and_then(|t| t.as_str()) { { let mut st = self.acp.lock().unwrap(); st.text.push_str(t); st.turn_text.push_str(t); } self.live_push(t); }
                if self.status() == Status::Idle { self.set_status(Status::Working); }
            }
            "agent_thought_chunk" => { if let Some(t) = u.pointer("/content/text").and_then(|t| t.as_str()) { self.acp.lock().unwrap().thought.push_str(t); } }
            "user_message_chunk" => {}
            "tool_call" => {
                self.acp_flush();
                let tid = u.get("toolCallId").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let title = u.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let raw = u.get("rawInput").cloned().unwrap_or(Value::Null);
                // DeepSeek Harness calls every tool `other` and titles it by its name: its own tools by the card's names
                // (dsh.rs `tool_name`), an MCP tool by its own, the rest as a tool
                let dsh = crate::dsh::is(&self.meta.lock().unwrap().agent);
                let name = if dsh { crate::dsh::tool_name(&title).map(str::to_string).unwrap_or_else(|| if title.starts_with("mcp__") { title.clone() } else { "Tool".to_string() }) } else { tool_name(u.get("kind").and_then(|k| k.as_str()), &title, &raw) };
                let mut input = if raw.is_object() { raw.clone() } else { json!({}) };
                if input.get("title").is_none() && !title.is_empty() { input["title"] = json!(title); }
                // the content at call start is a description ("[cwd] (why)"), not output: into
                // input.detail
                if let Some(c) = u.get("content").filter(|c| c.is_array()) { let txt = content_text(c); if !txt.trim().is_empty() && !txt.trim().starts_with("[terminal]") && input.get("detail").is_none() { input["detail"] = json!(txt.trim_end()); } }
                if let Some(l) = u.get("locations").filter(|l| l.as_array().map(|a| !a.is_empty()).unwrap_or(false)) { input["locations"] = l.clone(); }
                if name == "Bash" && input.get("command").is_none() && !title.is_empty() { input["command"] = json!(title); }
                let call = Call::of(&name, raw_input(&u), input.clone()).again(&name, None, change_text(u.get("content")).as_deref());
                { let mut st = self.acp.lock().unwrap(); st.tools.insert(tid.clone(), (name.clone(), title.clone(), String::new())); st.tool_order.push(tid.clone()); if st.tool_inputs.insert(tid.clone(), call).is_some() { st.tool_twice.insert(tid.clone()); } }
                self.emit(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": tid, "name": name, "input": input }], "uuid": tid }));
                // already finished (the agent sent the
                // result right away)
                let status = u.get("status").and_then(|s| s.as_str()).unwrap_or("pending");
                if matches!(status, "completed" | "failed") { self.acp_tool_done(&tid, status, &u); }
                // (a room's chat is shown at work from the beginning of its turn on, and by nothing that comes outside one: nothing would end that — botroom.rs)
                if !crate::botroom::is_room(self) { self.set_status(Status::Working); }
            }
            "tool_call_update" => {
                let tid = u.get("toolCallId").and_then(|t| t.as_str()).unwrap_or("").to_string();
                // content in an update is the full state (not a delta): replace the accumulated
                // output
                if let Some(c) = u.get("content").filter(|c| c.is_array()) { let txt = content_text(c); if let Some(t) = self.acp.lock().unwrap().tools.get_mut(&tid) { if !txt.trim().is_empty() { t.2 = txt; } } }
                // the call's input as the agent has it by now: what a request about the call will show
                { let mut st = self.acp.lock().unwrap(); if let Some(call) = st.tool_inputs.remove(&tid) { let name = st.tools.get(&tid).map(|t| t.0.clone()).unwrap_or_default(); st.tool_inputs.insert(tid.clone(), call.again(&name, raw_input(&u), change_text(u.get("content")).as_deref())); } }
                if let Some(status) = u.get("status").and_then(|s| s.as_str()) { if matches!(status, "completed" | "failed") { self.acp_tool_done(&tid, status, &u); } }
            }
            "plan" => { self.emit(json!({ "kind": "system", "subtype": "plan", "data": { "entries": u.get("entries") } })); }
            "available_commands_update" => { self.acp.lock().unwrap().commands = u.get("availableCommands").and_then(|a| a.as_array()).cloned().unwrap_or_default(); self.acp_persist(); }
            // (DeepSeek Harness has no modes: the conversation's mode is the adapter's own answer to its requests, and is not
            // the engine's to set)
            "current_mode_update" if !crate::dsh::is(&self.meta.lock().unwrap().agent) => {
                if let Some(m) = u.get("currentModeId").and_then(|m| m.as_str()) {
                    self.acp.lock().unwrap().modes["currentModeId"] = json!(m);
                    // (pi's modes are the levels of its thinking, no rights: its word is where it stands — `caps` —, not the chat's mode, which is
                    // the owner's and which the next engine's is chosen by)
                    if self.meta.lock().unwrap().agent != "pi" { self.meta.lock().unwrap().permission_mode = Some(m.to_string()); self.save_meta(); }
                    self.acp_persist();
                    self.emit(json!({ "kind": "permission_mode", "mode": m }));
                }
            }
            "config_option_update" => { if let Some(c) = u.get("configOptions") { self.acp.lock().unwrap().config_options = c.clone(); self.acp_persist(); } }
            "usage_update" => { self.acp.lock().unwrap().usage = Some(u.clone()); }
            _ => {}
        }
    }

    fn acp_tool_done(self: &Arc<Self>, tid: &str, status: &str, u: &Value) {
        let (name, out) = { let mut st = self.acp.lock().unwrap(); st.tool_inputs.remove(tid); st.tool_twice.remove(tid); match st.tools.remove(tid) { Some((n, _, o)) => (n, o), None => ("Tool".to_string(), String::new()) } };
        let mut text = out;
        if text.trim().is_empty() { if let Some(r) = u.get("rawOutput") { text = if let Some(s) = r.as_str() { s.to_string() } else { serde_json::to_string_pretty(r).unwrap_or_default() }; } }
        let _ = name;
        let agent = self.meta.lock().unwrap().agent.clone();
        // DeepSeek Harness ran nothing for want of a sandbox: said once per process, in the owner's words
        if crate::dsh::is(&agent) && crate::dsh::sandbox_missing(&text) && !std::mem::replace(&mut self.acp.lock().unwrap().sandbox_told, true) { self.note(crate::dsh::SANDBOX_HINT.now()); }
        if agent == "pi" && (text.trim().is_empty() || text.trim() == "[terminal]") {
            // tool output — from pi's own conversation record (toolResult); the record appears a little after the completed
            // status, wait up to 3 s
            let (me, tid, status) = (Arc::clone(self), tid.to_string(), status.to_string());
            tokio::spawn(async move {
                let mut got: Option<(String, bool)> = None;
                for _ in 0..15 {
                    let (sid, skip) = { let st = me.acp.lock().unwrap(); (st.session_id.clone(), st.pi_tool_idx) };
                    if let Some((t, e, n)) = pi_tool_output(sid.as_deref(), skip) { me.acp.lock().unwrap().pi_tool_idx = n; got = Some((t, e)); break; }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
                let (t, e) = got.unwrap_or_default();
                me.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": tid, "content": t.chars().take(20000).collect::<String>(), "is_error": e || status == "failed" }] }));
            });
            return;
        }
        self.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": tid, "content": text.chars().take(20000).collect::<String>(), "is_error": status == "failed" }] }));
    }

    async fn acp_on_request(self: &Arc<Self>, method: &str, rid: Value, params: Value) {
        match method {
            "session/request_permission" => {
                let raw = match &rid { Value::Number(n) => n.to_string(), Value::String(s) => s.clone(), _ => "0".into() };
                let key = format!("acp{}-{raw}", self.acp.lock().unwrap().epoch);
                let tc = params.get("toolCall").cloned().unwrap_or(Value::Null);
                let tid = tc.get("toolCallId").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let title = tc.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let rawi = tc.get("rawInput").cloned().unwrap_or(Value::Null);
                let name = self.acp.lock().unwrap().tools.get(&tid).map(|t| t.0.clone()).unwrap_or_else(|| tool_name(tc.get("kind").and_then(|k| k.as_str()), &title, &rawi));
                // a request that names the call and nothing else (DeepSeek Harness): what the call was is what was kept of it
                let (raw, change) = (raw_input(&tc), change_text(tc.get("content")));
                let mut call = self.acp.lock().unwrap().tool_inputs.get(&tid).cloned().unwrap_or_default().again(&name, raw, change.as_deref());
                if !call.input.is_object() { call.input = json!({}); }
                // … the card of the feed has it as it came, the record that waits (`Pending`) as it is kept
                let mut input = raw.cloned().unwrap_or_else(|| call.input.clone());
                if let Some(d) = change.map(|c| json!(crate::dsh::short(&c, CHANGE_SHOWN))).or_else(|| call.input.get("diff").cloned()) { input["diff"] = d; }
                let detail = Some(content_text(&tc.get("content").cloned().unwrap_or(json!([])))).filter(|d| !d.trim().is_empty() && input.get("diff").is_none());
                for i in [&mut input, &mut call.input] {
                    if i.get("title").is_none() && !title.is_empty() { i["title"] = json!(title); }
                    if name == "Bash" && i.get("command").is_none() && !title.is_empty() { i["command"] = json!(title); }
                    if let Some(d) = &detail { i["detail"] = json!(d.chars().take(4000).collect::<String>()); }
                }
                let options = params.get("options").cloned().unwrap_or(json!([]));
                // DeepSeek Harness works in its sandbox of the working directory and asks for a way out of it; its ACP has no
                // modes, so the conversation's mode is the adapter's answer: granted without asking ("without asking"),
                // refused for a conversation nobody answers for, else the owner's to decide (dsh.rs `grants`, `refuses`)
                let (agent, mode) = { let m = self.meta.lock().unwrap(); (m.agent.clone(), m.permission_mode.clone()) };
                let mut card = (title.clone(), Value::Null);
                if crate::dsh::is(&agent) {
                    // the request names a call the adapter has not seen, or one of two that came under the same id: there
                    // is nothing sure to show the owner, and nothing is granted blind — in any mode
                    let twice = self.acp.lock().unwrap().tool_twice.contains(&tid);
                    if twice || !input.as_object().map(|o| o.keys().any(|k| k != "title")).unwrap_or(false) {
                        let result = match pick_option(&options, "deny", false) { Some(opt) => json!({ "outcome": { "outcome": "selected", "optionId": opt } }), None => json!({ "outcome": { "outcome": "cancelled" } }) };
                        let _ = self.write(&json!({ "jsonrpc": "2.0", "id": rid, "result": result })).await;
                        self.note(if twice { t!("DeepSeek Harness asked permission for a call under whose number two different calls have come — declined: there is no telling which of them you would allow") } else { t!("DeepSeek Harness asked permission for a call the adapter has not seen — declined: there would be nothing to show you") });
                        return
                    }
                    // what the card says: what is asked for, in the platform's words, and why, in the agent's
                    card = (crate::dsh::asked_for(&input).to_string(), input.get("justification").and_then(|j| j.as_str()).map(|j| json!(t!("The agent's explanation: {}", j.chars().take(600).collect::<String>()))).unwrap_or(Value::Null));
                    // (the workspace's policy is asked at the request itself: a record may say "without asking" from before
                    // the policy forbade it, or from a start that named the mode)
                    let auto = if crate::dsh::grants(mode.as_deref()) && crate::session::bypass_allowed() { Some("allow") } else if crate::dsh::refuses(mode.as_deref()) { Some("deny") } else { None };
                    if let Some(behavior) = auto {
                        let result = match pick_option(&options, behavior, false) { Some(opt) => json!({ "outcome": { "outcome": "selected", "optionId": opt } }), None => json!({ "outcome": { "outcome": "cancelled" } }) };
                        let _ = self.write(&json!({ "jsonrpc": "2.0", "id": rid, "result": result })).await;
                        let what = ["command", "file_path", "path"].iter().find_map(|k| input.get(*k).and_then(|c| c.as_str())).map(|c| format!("{name}: {}", c.chars().take(200).collect::<String>())).unwrap_or_else(|| name.clone());
                        let asked = if input.get("sandbox_permissions").and_then(|m| m.as_str()) == Some("workspace-write") { t!("write") } else { t!("leaving the sandbox") };
                        self.note(&if behavior == "allow" { t!("{asked}: allowed without a question (mode “without asking”) — {what}") } else { t!("{asked}: declined, the chat runs unattended — {what}") });
                        return
                    }
                }
                let ev = self.emit(json!({ "kind": "permission_request", "request_id": key, "tool_name": name, "input": input, "question": false, "provider": "acp", "options": options, "tool_use_id": tid, "title": card.0, "decision_reason": card.1 }));
                let seq = ev.get("seq").and_then(|s| s.as_u64()).unwrap_or(0);
                // a bot's worker: its bot hears of the first request still unanswered, as of one on Claude Code
                if self.pending.lock().unwrap().is_empty() { crate::bots::waiting(self, &name, &input); }
                // (the words of the card where they are the platform's: the agent's own title is in the input)
                self.pending.lock().unwrap().insert(key.clone(), Pending { request_id: key, tool_name: name, input: call.input, seq, kind: "acp".into(), cut: !call.told || call.cut, title: Some(card.0).filter(|t| *t != title), reason: card.1.as_str().map(str::to_string), options: Some(options), rpc_id: Some(rid), ..Default::default() });
                self.set_status(Status::Waiting);
            }
            other => {
                // we do not delegate files and terminal (declared in initialize) — the agent works with
                // the disk itself
                let _ = self.write(&json!({ "jsonrpc": "2.0", "id": rid, "error": { "code": -32601, "message": format!("agentd: {other} is not supported") } })).await;
            }
        }
    }

    /// Answer to a permission request: the agent's chosen option or
    /// cancel.
    pub(crate) async fn acp_answer(&self, p: &Pending, rid: &Value, behavior: &str, remember: bool) -> Result<()> {
        let options = p.options.clone().unwrap_or(json!([]));
        let result = match pick_option(&options, behavior, remember) {
            Some(opt) => json!({ "outcome": { "outcome": "selected", "optionId": opt } }),
            None => json!({ "outcome": { "outcome": "cancelled" } }),
        };
        self.write(&json!({ "jsonrpc": "2.0", "id": rid, "result": result })).await
    }

    pub(crate) async fn acp_interrupt(&self) -> Result<Value> {
        let sid = self.acp.lock().unwrap().session_id.clone().ok_or_else(|| anyhow!(said!("the ACP session has not been created yet")))?;
        self.acp_notify("session/cancel", json!({ "sessionId": sid })).await?;
        Ok(json!({ "ok": true }))
    }

    /// Changing the agent's model: `session/set_config_option` (configId `model`) if it offered such an option, otherwise
    /// `session/set_model`.
    async fn acp_apply_model(&self, sid: &str, model: &str) -> Result<String> {
        let (value, via_config) = { let st = self.acp.lock().unwrap(); (acp_model_value(&st, model), st.config_options.as_array().map(|a| a.iter().any(|o| o.get("id").and_then(|i| i.as_str()) == Some("model"))).unwrap_or(false)) };
        if via_config {
            let r = self.acp_call("session/set_config_option", json!({ "sessionId": sid, "configId": "model", "value": value }), 60).await?;
            if let Some(c) = r.get("configOptions").filter(|c| c.is_array()) { self.acp.lock().unwrap().config_options = c.clone(); }
        } else {
            self.acp_call("session/set_model", json!({ "sessionId": sid, "modelId": value }), 60).await?;
        }
        // (kept as the product names it: an agent's JSON pair is `route/model`)
        let shown = model_shown(&value);
        let mut st = self.acp.lock().unwrap(); st.model = Some(shown.clone()); st.models["currentModelId"] = json!(value); drop(st); self.acp_persist();
        Ok(shown)
    }

    /// The effort of the session's model, by the agent's option for it (`effort_option`): `effort` — one of the levels it
    /// offers; none — the level a session of the agent starts on (the agent's own value for that, an empty one, where it
    /// offers it). Whether there was anything to set: a model without levels has no such option.
    pub(crate) async fn acp_apply_effort(&self, sid: &str, effort: Option<&str>) -> Result<bool> {
        let (id, value, current) = {
            let st = self.acp.lock().unwrap();
            let Some(o) = effort_option(&st.config_options) else { return Ok(false) };
            let values: Vec<&str> = option_choices(o).iter().filter_map(|c| c.get("value").and_then(|v| v.as_str())).collect();
            let value = match effort.map(str::trim).filter(|e| !e.is_empty()) {
                Some(e) if values.contains(&e) => e.to_string(),
                Some(e) => bail!(said!("the model has no effort level “{e}” (it has: {})", values.iter().filter(|v| !v.is_empty()).cloned().collect::<Vec<_>>().join(", "))),
                None if values.contains(&"") => String::new(),
                None => match st.effort_default.clone().filter(|d| values.contains(&d.as_str())) { Some(d) => d, None => return Ok(false) },
            };
            (o.get("id").and_then(|i| i.as_str()).unwrap_or("reasoning_effort").to_string(), value, o.get("currentValue").and_then(|v| v.as_str()).unwrap_or("").to_string())
        };
        if current == value { return Ok(true) }
        let r = self.acp_call("session/set_config_option", json!({ "sessionId": sid, "configId": id, "value": value }), 60).await?;
        if let Some(c) = r.get("configOptions").filter(|c| c.is_array()) { self.acp.lock().unwrap().config_options = c.clone(); }
        self.acp_persist();
        Ok(true)
    }

    /// Effort of a live session (session.rs `set_effort`): set at once where the agent has an option for it.
    pub(crate) async fn acp_set_effort(&self, effort: Option<&str>) -> Result<Value> {
        let Some(sid) = self.acp.lock().unwrap().session_id.clone() else { return Ok(json!({ "ok": true, "applied": "next_start" })) };
        Ok(if self.acp_apply_effort(&sid, effort).await? { json!({ "ok": true, "applied": "live" }) } else { json!({ "ok": true, "applied": "none" }) })
    }

    /// Mode: session/set_mode if the agent knows it (translating our names); otherwise — at the next start.
    pub(crate) async fn acp_set_mode(&self, mode: &str) -> Result<Value> {
        let via_config = self.acp.lock().unwrap().mode_via_config;
        let (sid, available) = { let st = self.acp.lock().unwrap(); (st.session_id.clone(), st.modes.get("availableModes").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default()) };
        let Some(sid) = sid else { return Ok(json!({ "ok": true, "applied": "next_start" })) };
        match map_mode(mode, &available) {
            Some(target) => {
                if via_config { let r = self.acp_call("session/set_config_option", json!({ "sessionId": sid, "configId": "mode", "value": target }), 60).await?; if let Some(c) = r.get("configOptions").filter(|c| c.is_array()) { self.acp.lock().unwrap().config_options = c.clone(); } }
                else { self.acp_call("session/set_mode", json!({ "sessionId": sid, "modeId": target }), 60).await?; }
                self.acp.lock().unwrap().modes["currentModeId"] = json!(target); self.acp_persist(); Ok(json!({ "ok": true, "mode": target }))
            }
            None => Ok(json!({ "ok": true, "applied": "next_start", "note": t!("the agent does not know such a mode") })),
        }
    }

    /// Model: session/set_model if the agent returned a list; otherwise — at the next
    /// start.
    pub(crate) async fn acp_set_model(&self, model: Option<&str>) -> Result<Value> {
        let (sid, has) = { let st = self.acp.lock().unwrap(); (st.session_id.clone(), acp_model_switchable(&st)) };
        match (sid, has, model) {
            (Some(sid), true, Some(m)) => { let v = self.acp_apply_model(&sid, m).await?; Ok(json!({ "ok": true, "applied": "live", "model": v })) }
            _ => Ok(json!({ "ok": true, "applied": "next_start" })),
        }
    }

    /// The ACP engine part of caps: models (the agent's), modes with labels,
    /// commands, context.
    pub(crate) fn acp_caps(&self, meta: &crate::session::Meta) -> Value {
        let mut st = self.acp.lock().unwrap();
        // (nothing of the agent's in memory: a conversation not started in this process — what the last one kept; not another
        // agent's, which the chat has left. A file from before it said whose it is is this one's while the chat has had no other)
        if st.models.is_null() && st.modes.is_null() && st.config_options.is_null() {
            let own = |v: &Value| match v.get("agent").and_then(|a| a.as_str()) { Some(a) => a == meta.agent, None => meta.engine.as_ref().is_none_or(|e| e.left.is_none() && e.past.is_empty()) };
            if let Some(v) = std::fs::read(self.dir().join("acp.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(own) {
                st.modes = v.get("modes").cloned().unwrap_or(Value::Null); st.models = v.get("models").cloned().unwrap_or(Value::Null);
                st.commands = v.get("commands").and_then(|c| c.as_array()).cloned().unwrap_or_default(); st.config_options = v.get("config_options").cloned().unwrap_or(Value::Null);
                if st.model.is_none() { st.model = v.get("model").and_then(|m| m.as_str()).map(str::to_string); }
                if st.effort_default.is_none() { st.effort_default = v.get("effort_default").and_then(|m| m.as_str()).map(str::to_string); }
                if st.images.is_none() { st.images = v.get("images").and_then(|b| b.as_bool()); }
                if st.modes.is_null() { if let Some(m) = modes_from_config(&st.config_options) { st.modes = m; st.mode_via_config = true; } }
            }
        }
        // the model only in configOptions (omp, DeepSeek Harness): current — currentValue, list — options, flat or in groups,
        // each value as the product keeps it (`model_shown`)
        let cfg_model = config_option(&st.config_options, "model").cloned();
        if st.model.is_none() { if let Some(cur) = cfg_model.as_ref().and_then(|o| o.get("currentValue")).and_then(|v| v.as_str()) { st.model = Some(model_shown(cur)); } }
        let current = st.model.clone().or(meta.model.clone());
        let mut models: Vec<Value> = st.models.get("availableModels").and_then(|a| a.as_array()).cloned().unwrap_or_default().iter().filter_map(|m| {
            let id = m.get("modelId").and_then(|i| i.as_str())?;
            Some(json!({ "value": id, "label": m.get("name").and_then(|n| n.as_str()).unwrap_or(id), "description": m.get("description"), "default": current.as_deref() == Some(id) }))
        }).collect();
        if models.is_empty() {
            models = model_choices(&st.config_options).iter().map(|(_, id, m)| json!({ "value": id, "label": m.get("name").and_then(|n| n.as_str()).unwrap_or(id), "description": m.get("description"), "default": current.as_deref() == Some(id.as_str()) })).collect();
        }
        // pi through the gate: of all pi providers show only ours (`agentverse-gate/…`), the label without the
        // prefix
        if models.iter().any(|m| m.get("value").and_then(|v| v.as_str()).map(|v| v.starts_with("agentverse-gate/")).unwrap_or(false)) {
            models.retain(|m| m.get("value").and_then(|v| v.as_str()).map(|v| v.starts_with("agentverse-gate/")).unwrap_or(false));
            for m in models.iter_mut() { if let Some(v) = m.get("value").and_then(|v| v.as_str()).map(str::to_string) { m["label"] = json!(v.trim_start_matches("agentverse-gate/")); } }
            // the gate catalog order is random — families by rank (Claude, GPT, Gemini, the rest, Devin), by name within
            let rank = |m: &Value| { let id = m.get("label").and_then(|l| l.as_str()).unwrap_or(""); (if id.starts_with("devin/") { 4 } else if id.starts_with("claude-") { 0 } else if id.starts_with("gpt-") { 1 } else if id.starts_with("gemini-") { 2 } else { 3 }, id.to_string()) };
            models.sort_by_key(rank);
        }
        // DeepSeek Harness has no modes of its own — the two the adapter keeps for it (dsh.rs `modes`) —, and tells how hard
        // its model thinks by an option of the session: the levels of the model the session is on, and where it stands
        let dsh = crate::dsh::is(&meta.agent);
        let modes: Vec<Value> = if dsh { crate::dsh::modes().as_array().cloned().unwrap_or_default() } else { st.modes.get("availableModes").and_then(|a| a.as_array()).cloned().unwrap_or_default() };
        let current_mode = if dsh { json!(crate::dsh::mode_of(meta.permission_mode.as_deref(), crate::session::bypass_allowed())) } else { st.modes.get("currentModeId").cloned().unwrap_or(Value::Null) };
        let effort = effort_option(&st.config_options).filter(|_| dsh);
        let levels: Vec<&Value> = effort.map(|o| option_choices(o).into_iter().filter(|c| c.get("value").and_then(|v| v.as_str()).map(|v| !v.is_empty()).unwrap_or(false)).collect()).unwrap_or_default();
        let efforts: Vec<Value> = levels.iter().filter_map(|c| c.get("value").cloned()).collect();
        let effort_hints: serde_json::Map<String, Value> = levels.iter().filter_map(|c| Some((c.get("value")?.as_str()?.to_string(), c.get("description").filter(|d| d.is_string()).cloned()?))).collect();
        let effort_now = effort.and_then(|o| o.get("currentValue")).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_string);
        let commands: Vec<Value> = st.commands.iter().filter_map(|c| { let name = c.get("name").and_then(|n| n.as_str())?; Some(json!({ "name": name, "description": c.get("description"), "argumentHint": c.pointer("/input/hint") })) }).collect();
        let usage = st.usage.clone();
        json!({
            "models": models, "mode_options": modes, "modes": modes.iter().filter_map(|m| m.get("id").cloned()).collect::<Vec<_>>(), "current_mode": current_mode,
            "commands": commands, "config_options": st.config_options, "acp_usage": usage,
            "context_window": usage.as_ref().and_then(|u| u.get("size")).and_then(|s| s.as_u64()),
            "auth_methods": st.auth_methods, "model": current,
            "efforts": efforts, "effort_hints": effort_hints, "effort": effort_now, "default_effort": st.effort_default, "has_effort": effort.is_some(),
            "images": images_taken(dsh, st.images),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn omp_models_yaml_keeps_other_providers() {
        let existing = "providers:\n  mine:\n    baseUrl: http://x/v1\n    api: openai-completions\n    apiKey: k\n    models:\n      - id: m1\n        name: m1\nother: 7\n";
        let prov = json!({ "baseUrl": "http://llm.gate/v1", "api": "openai-completions", "apiKey": "$OPENAI_API_KEY", "models": [{ "id": "a", "name": "a", "contextWindow": 200000, "maxTokens": 32000 }] });
        let y = omp_models_yaml(existing, prov.clone()).unwrap();
        let back: Value = serde_yaml_ng::from_str(&y).unwrap();
        assert_eq!(back["providers"]["mine"]["baseUrl"], "http://x/v1"); assert_eq!(back["other"], 7);
        assert_eq!(back["providers"]["agentverse-gate"]["apiKey"], "$OPENAI_API_KEY"); assert_eq!(back["providers"]["agentverse-gate"]["models"][0]["id"], "a");
        assert!(omp_models_yaml(&y, prov).is_none(), "without changes it is not written anew");
        assert!(omp_models_yaml("", json!({ "baseUrl": "b" })).unwrap().contains("agentverse-gate"));
    }
    #[test]
    fn modes_from_config_options() {
        let cfg = json!([{ "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{ "value": "default", "name": "Default", "description": "Standard" }, { "value": "plan", "name": "Plan", "description": "Read-only" }] }, { "id": "model", "options": [] }]);
        let m = modes_from_config(&cfg).unwrap();
        assert_eq!(m["currentModeId"], "default"); assert_eq!(m["availableModes"][1]["id"], "plan"); assert_eq!(m["availableModes"][1]["name"], "Plan");
        assert!(modes_from_config(&json!([{ "id": "model" }])).is_none() && modes_from_config(&Value::Null).is_none());
    }
    #[test]
    fn mapping() {
        assert_eq!(tool_name(Some("execute"), "ls", &json!({})), "Bash");
        assert_eq!(tool_name(None, "run_shell_command", &json!({})), "Bash");
        assert_eq!(tool_name(None, "Edit file", &json!({})), "Edit");
        assert_eq!(tool_name(Some("fetch"), "", &json!({})), "WebFetch");
        assert_eq!(tool_name(None, "Mystery", &json!({ "command": "x" })), "Bash");
        assert_eq!(content_text(&json!([{ "type": "content", "content": { "type": "text", "text": "hi" } }, { "type": "diff", "path": "/a", "oldText": "x", "newText": "y" }])), "hi\n--- /a\n- x\n+ y\n");
        assert_eq!(antigravity_args(Some("gemini-3.5-pro"), Some("high"), Some("default"), false), vec!["-m", "gemini-3.5-pro", "-e", "high", "--no-skip-permissions"]);
        assert_eq!(antigravity_args(Some("gemini-3.8-flash-high"), Some("low"), Some("auto"), true), vec!["-m", "gemini-api://gemini-3.8-flash-high", "-e", "low"], "through the gate the id of the model as it is, under gemini-api://");
        assert_eq!(antigravity_model("gemini-api://x", true), "gemini-api://x"); assert_eq!(antigravity_model("gemini-3-flash", false), "gemini-3-flash");
        let mut genv = HashMap::new(); genv.insert("GEMINI_API_KEY".to_string(), "k".to_string());
        assert!(!antigravity_gate(&genv), "without an address of the gate the mode of the key is not switched on");
        genv.insert("GEMINI_BASE_URL".to_string(), "http://llm.gate".to_string());
        assert!(antigravity_gate(&genv) && antigravity_env(&genv) == vec![("GOOGLE_GEMINI_BASE_URL".to_string(), "http://llm.gate".to_string())]);
        assert_eq!(antigravity_args(None, Some("xhigh"), Some("bypassPermissions"), true), Vec::<String>::new(), "xhigh is unknown to the adapter, in auto no leave is asked for");
        assert_eq!(antigravity_args(None, None, Some("plan"), false), vec!["--no-skip-permissions"]);
        // a mode is the agent's own: matched by name (case, `_` and `-` aside), never made up for a name it did not list
        let modes = ["default".to_string(), "plan".into(), "accept_edits".into()];
        assert_eq!(map_mode("Plan", &modes).as_deref(), Some("plan"));
        assert_eq!(map_mode("acceptEdits", &modes).as_deref(), Some("accept_edits"));
        assert_eq!(map_mode("bypassPermissions", &modes), None);
        assert_eq!(map_mode("default", &[]), None);
        assert_eq!(map_mode("default", &["low".to_string()]), None);
        let mut st = AcpState::default();
        st.config_options = json!([{ "id": "model", "options": [{ "value": "anthropic/claude-sonnet-4-6" }, { "value": "agentverse-gate/claude-sonnet-4-6" }, { "value": "agentverse-gate/gpt-5.5" }] }]);
        assert_eq!(acp_model_value(&st, "claude-sonnet-4-6"), "agentverse-gate/claude-sonnet-4-6");
        assert_eq!(acp_model_value(&st, "openai/gpt-5.5"), "openai/gpt-5.5");
        assert_eq!(acp_model_value(&st, "kimi-k2"), "kimi-k2");
        assert!(acp_model_switchable(&st));
        assert!(!acp_model_switchable(&AcpState::default()));
        assert_eq!(map_mode("low", &["low".to_string()]).as_deref(), Some("low"));
        let opts = json!([{ "optionId": "proceed_once", "kind": "allow_once" }, { "optionId": "proceed_always", "kind": "allow_always" }, { "optionId": "cancel", "kind": "reject_once" }]);
        assert_eq!(pick_option(&opts, "allow", false).as_deref(), Some("proceed_once"));
        assert_eq!(pick_option(&opts, "allow", true).as_deref(), Some("proceed_always"));
        assert_eq!(pick_option(&opts, "deny", true).as_deref(), Some("cancel"));
        assert_eq!(pick_option(&json!([]), "deny", false), None);
        let ids = ["gemini-3-flash".to_string(), "gemini-3.1-pro-low".into(), "gemini-3.1-flash-image".into(), "devin/gemini-3-1-pro".into(), "gemini-pro-agent".into(), "gemini-3.8-flash-high".into(), "gemini-3.5-flash-lite".into()];
        assert_eq!(pick_gemini_model(&ids).as_deref(), Some("gemini-3.8-flash-high"));
        assert_eq!(gemini_gate_models(&ids), vec!["gemini-3.8-flash-high".to_string(), "gemini-3.1-pro-low".into(), "gemini-pro-agent".into()]);
        assert_eq!(pick_gemini_model(&["gemini-3-flash".to_string(), "gemini-3.5-flash-lite".into()]), None);
        // the new gate channel lists speech, transcription, robotics and a dead codename above the chat lines — none may win
        let wide: Vec<String> = ["gemini-4-argon", "gemini-3.8-flash-tts", "gemini-3.5-transcribe", "gemini-robotics-er-2-preview", "gemini-2.5-computer-use-preview-10-2025", "gemini-3.1-pro-preview-customtools", "gemini-omni-1.1-flash", "gemini-nano-banana-2.1", "gemini-3.8-flash", "gemini-3.1-pro-preview", "gemini-pro-latest"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_gemini_model(&wide).as_deref(), Some("gemini-3.8-flash"));
        assert_eq!(gemini_gate_models(&wide), vec!["gemini-3.8-flash".to_string(), "gemini-3.1-pro-preview".into(), "gemini-pro-latest".into()]);
        // a catalog of the proxy: the flagship stands under a codename, with its variants in the Antigravity channel — it is the
        // default now (it answered while gemini-3.8-flash was silent); its variants are not candidates, and a codename entry with
        // no variants (the dead one) still never wins
        let now: Vec<String> = ["gemini-4-hydrogen-high", "gemini-4-hydrogen-tiered-xhigh", "gemini-4-hydrogen-sonar", "gemini-3.8-flash-tiered", "gemini-3.8-flash", "gemini-4-hydrogen", "gemini-3.7-flash", "gemini-2.5-pro", "gemini-4-argon", "gemini-omni-1.1-flash", "gemini-flash-latest", "gemma-4-31b-it", "devin/gemini-4-hydrogen"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_gemini_model(&now).as_deref(), Some("gemini-4-hydrogen"));
        assert_eq!(gemini_gate_models(&now), vec!["gemini-4-hydrogen".to_string(), "gemini-3.8-flash".into(), "gemini-3.8-flash-tiered".into(), "gemini-3.7-flash".into(), "gemini-2.5-pro".into(), "gemini-flash-latest".into()]);
        let lone: Vec<String> = ["gemini-4-hydrogen", "gemini-3.8-flash"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_gemini_model(&lone).as_deref(), Some("gemini-3.8-flash"), "a codename with no variants beside it is not taken");
        assert_eq!(pick_gemini_model(&["gemini-5-neon".to_string(), "gemini-5-neonate-high".into(), "gemini-3.8-flash".into()]).as_deref(), Some("gemini-3.8-flash"), "another line that only starts with the same letters is no variant");
        // a speech or image entry beside a codename proves nothing; of two codename lines of one version the one with more
        // variants stands first, whatever the alphabet says
        let dead: Vec<String> = ["gemini-4-argon", "gemini-4-argon-tts", "gemini-4-argon-image-preview", "gemini-4-hydrogen", "gemini-4-hydrogen-high", "gemini-4-hydrogen-low", "gemini-3.8-flash"].iter().map(|s| s.to_string()).collect();
        assert_eq!(gemini_gate_models(&dead), vec!["gemini-4-hydrogen".to_string(), "gemini-3.8-flash".into()]);
        let two: Vec<String> = ["gemini-4-argon", "gemini-4-argon-high", "gemini-4-hydrogen", "gemini-4-hydrogen-high", "gemini-4-hydrogen-low"].iter().map(|s| s.to_string()).collect();
        assert_eq!(gemini_gate_models(&two), vec!["gemini-4-hydrogen".to_string(), "gemini-4-argon".into()]);
        let pi: Vec<String> = ["claude-sonnet-4-20250514", "claude-opus-5-5", "claude-sonnet-4-6", "claude-sonnet-5-5", "gpt-5.5"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_pi_model(&pi).as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(pick_pi_model(&["gpt-5.5".to_string(), "gpt-5.6-terra".into(), "kimi-k2".into()]).as_deref(), Some("gpt-5.6-terra"));
        assert_eq!(pick_pi_model(&["kimi-k2".to_string()]).as_deref(), Some("kimi-k2"));
    }
}
