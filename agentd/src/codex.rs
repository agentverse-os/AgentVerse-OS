//! Codex provider: `codex app-server` — line-delimited JSON-RPC 2.0 over stdio. The shapes are taken from the schema
//! the CLI itself prints (`codex app-server generate-json-schema`): `initialize` → `thread/start|resume` →
//! `turn/start`; notifications `item/started|completed`, `turn/completed`, `thread/tokenUsage/updated`; requests to
//! the client `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`,
//! `item/permissions/requestApproval`, `item/tool/requestUserInput`. All of it is translated into the same journal
//! record kinds as for Claude — there is one Chat card.
use crate::session::{Pending, Session, Status};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Codex thread state inside a session.
#[derive(Default)]
pub struct CodexState {
    pub thread_id: Option<String>,
    pub turn_id: Option<String>,
    /// The last usage report as it came (`thread/tokenUsage/updated`): its `last` is one request to the model — the size of
    /// the context, and the `usage` of a turn's result — not what a turn spent. It stays in place between turns
    pub last_usage: Option<Value>,
    /// What the turn in progress has spent: `last` of every usage report of it that moved the thread's `total` — a request
    /// to the model each — added up, and taken when the turn ends (`turn/completed`)
    pub turn_spent: cloudos_shared::cost::Tokens,
    /// `total` of the last usage report of each thread (the conversation's own; a helper's, where Codex runs helpers): a
    /// report that leaves its thread's `total` where it was spent nothing
    pub usage_totals: HashMap<String, Value>,
    /// Model context window (from `thread/tokenUsage/updated` /
    /// `task_started`)
    pub context_window: Option<u64>,
    /// app-server model catalog (`model/list`): displayName, reasoning levels with descriptions, service
    /// tiers
    pub models: Vec<Value>,
    pub last_text: String,
    /// Why the turn in progress failed, as the feed has it already (`codex_failed`)
    pub told_errors: std::collections::HashSet<String>,
    pub turn_started_ms: u64,
    /// Process start marker: app-server request ids start from zero at every start, while the session journal is one for
    /// all starts, so `cx<marker>-<id>` goes outside.
    pub epoch: u64,
    /// The answer of the turn in progress, for a talk by voice: its last message that is no word on the way (`phase: commentary`), with the
    /// parts of it given before (`partial_answer`)
    pub answer: String,
    pub in_parts: bool,
    /// The app-server has told that the turn (`turn_id`) began; it began by itself — a request of a talk, not told yet —
    pub begun: bool,
    pub unasked: bool,
    /// Our own `turn/start`s whose turns are not known yet: the id of the request, when it went (ms). The first turn that begins is of the
    /// first of them. The page that sent the message may have gone meanwhile: the answer comes all the same (`answered`)
    pub asking: VecDeque<(String, u64)>,
    /// The turns those answers named while another one was open: theirs, should they begin. (Up to 0.147 a message taken into the turn that
    /// goes on is answered with an id no turn ever has.)
    pub named: VecDeque<String>,
    /// The last turns that ended: an answer to a `turn/start` that comes after its turn does not open it again
    pub ended: VecDeque<String>,
    /// A request of a talk whose turn has not begun yet (its mark)
    pub awaited: Option<u64>,
    /// Turns still finishing though the next one has begun: their ends are told after that
    pub before: Vec<Past>,
    /// The chat was at rest when it began to wait for the owner's decision: a helper that has outlived the chat's turn asks
    pub asked_at_rest: bool,
    /// A tier or an effort was given to this thread: it keeps them until it is told otherwise (`turn_settings`)
    pub told_tier: bool,
    pub told_effort: bool,
    /// One change of what the turns go by at a time: the thread and the chat's record say the same (`codex_settings_lock`)
    pub settings: Arc<tokio::sync::Mutex<()>>,
    /// Tool name by item id — so `tool_result` knows which call it belongs to.
    pub tools: std::collections::HashMap<String, String>,
    /// The changes of files under way, by item id: a request for the owner's decision on one names the item and nothing else (`change_text`)
    pub file_changes: HashMap<String, Value>,
    /// app-server notifications without a handler — one log record per name (to notice new methods, e.g. deltas)
    pub seen: std::collections::HashSet<String>,
    /// The last subscription window report (`account/rateLimits/updated`, normalized): a turn cut by the limit takes its
    /// window and reset time from here
    pub last_rate: Option<Value>,
}

/// What a request of a talk begins (`codex_turn_by_voice`): `begins` — a turn of its own, `awaited` — which has not begun yet; `turn` — the
/// one that goes on.
pub(crate) struct ByVoice { pub begins: bool, pub awaited: Option<u64>, pub turn: Option<String> }

/// What the end of a turn is told with: its last words, its answer, when it began, what it spent.
#[derive(Default)]
pub struct Past { id: String, text: String, answer: String, started: u64, spent: cloudos_shared::cost::Tokens }

/// How long a turn is taken for that of a `turn/start` nobody has heard of again.
const ASKING_MS: u64 = 10_000;
/// How many turns are remembered by their ids alone (`CodexState::named`, `ended`).
const IDS_KEPT: usize = 8;
fn remember(ids: &mut VecDeque<String>, id: &str) { ids.push_back(id.to_string()); if ids.len() > IDS_KEPT { ids.pop_front(); } }

impl CodexState {
    /// The process has ended: its turns are nobody's any more. (What the thread was given — `told_tier` — it keeps: it is resumed with it.)
    /// What they had spent and nobody was told of comes with the next turn that ends.
    pub(crate) fn process_gone(&mut self) {
        self.turn_id = None; self.begun = false; self.unasked = false; self.asking.clear(); self.named.clear(); self.awaited = None; self.file_changes.clear();
        for b in std::mem::take(&mut self.before) { self.turn_spent.add(&b.spent); }
    }
    /// A turn of the chat goes on, or one is about to begin.
    fn in_turn(&self) -> bool { self.turn_id.is_some() || self.awaited.is_some() || self.is_asking() }
    fn is_asking(&self) -> bool { self.asking.iter().any(|(_, at)| crate::session::now_ms().saturating_sub(*at) < ASKING_MS) }
    /// The answer to `request` has come: one to a `turn/start` of ours names the message's turn — in its place among all the app-server says,
    /// whether somebody waits for it or not. A turn that is open stays so until the next one is told to begin.
    fn answered(&mut self, request: &str, turn: Option<&str>) {
        let Some(i) = self.asking.iter().position(|(r, _)| r == request) else { return };
        self.asking.remove(i);
        let Some(t) = turn.filter(|t| !self.ended.iter().any(|e| e == t)) else { return };
        if self.turn_id.is_none() { self.turn_opens(t); } else if self.turn_id.as_deref() != Some(t) { remember(&mut self.named, t); }
    }
    /// Turn `id` has begun: whether it is of a message of ours.
    fn is_ours(&mut self, id: &str) -> bool {
        if self.turn_id.as_deref() == Some(id) { return true }
        if let Some(i) = self.named.iter().position(|n| n == id) { self.named.remove(i); return true }
        self.is_asking() && self.asking.pop_front().is_some()
    }
    /// What a turn starts with.
    fn turn_begins(&mut self) { self.last_text.clear(); self.answer.clear(); self.in_parts = false; self.told_errors.clear(); self.turn_started_ms = crate::session::now_ms(); }
    /// Turn `id` is the chat's from now on. One still open is finishing, its end is told after this: what it said is kept apart. (The message
    /// of this one may have been sent while that one was open: its words are none of this one's, whichever comes first.)
    fn turn_opens(&mut self, id: &str) {
        if self.turn_id.as_deref() == Some(id) { return }
        if let Some(old) = self.turn_id.take().filter(|_| self.begun) { let past = self.past(old); self.before.push(past); }
        if self.before.len() > IDS_KEPT { self.before.remove(0); }
        self.turn_begins();
        self.turn_id = Some(id.to_string());
        self.begun = false;
    }
    /// What the turn so far comes to; what it has spent is taken.
    fn past(&mut self, id: String) -> Past { Past { id, text: self.last_text.clone(), answer: self.answer.clone(), started: self.turn_started_ms, spent: std::mem::take(&mut self.turn_spent) } }
    /// Turn `id` is over: what its end is told with, and whether it is an end told late — the chat is in the next turn, or that one is over
    /// too: nothing of the chat's changes by it. (What the turns before have spent and is not told yet comes with this end: theirs may never
    /// come.)
    fn turn_ends(&mut self, id: &str) -> (Past, bool) {
        remember(&mut self.ended, id);
        if let Some(i) = self.before.iter().position(|b| b.id == id) { return (self.before.remove(i), true) }
        // (one nobody has heard of, while the chat's own goes on to an end of its own)
        if self.begun && !id.is_empty() && self.turn_id.as_deref() != Some(id) { return (Past { started: crate::session::now_ms(), ..Past::default() }, true) }
        let mut past = self.past(id.to_string());
        for b in &mut self.before { past.spent.add(&std::mem::take(&mut b.spent)); }
        (past, false)
    }
    /// … and the chat is at rest.
    fn turn_closes(&mut self) { self.turn_id = None; self.begun = false; self.unasked = false; self.told_errors.clear(); }
    /// A message of the agent as the turn's answer: by its phase — a word on the way is none, a part goes before what follows it.
    fn answers(&mut self, text: &str, phase: Option<&str>) {
        match phase {
            Some("commentary") => return,
            _ if self.in_parts => { self.answer.push_str("\n\n"); self.answer.push_str(text); }
            _ => self.answer = text.to_string(),
        }
        self.in_parts = phase == Some("partial_answer");
    }
}

/// The limit mark for a turn that Codex ended with a usage-limit error. Codex reports the hit as a turn error while the
/// last window report usually still says 99 % ("allowed_warning"), so the window and the reset time come from that report;
/// a reset time that has already passed is not taken (the report is from an earlier window).
pub fn limit_mark_from_rate(rate: Option<&Value>, text: &str, now: u64) -> Value {
    let resets = rate.and_then(|r| r.get("resetsAt")).and_then(|r| r.as_u64()).filter(|t| *t > now).map(crate::session::rfc3339);
    json!({ "window": rate.and_then(|r| r.get("rateLimitType")), "resets_at": resets, "utilization": rate.and_then(|r| r.get("utilization")), "source": "result", "text": text.chars().take(200).collect::<String>() })
}

pub fn args() -> Vec<String> {
    vec!["codex".into(), "app-server".into()]
}

/// How many changes of files are remembered while they go on (`CodexState::file_changes`): one whose turn was cut short never ends.
const CHANGES_KEPT: usize = 32;
/// Of how many threads the last `total` of the usage is remembered (`CodexState::usage_totals`).
const USAGE_THREADS_MAX: usize = 64;

/// A breakdown of the app-server's token usage (`tokenUsage.last`, `.total`) by the four kinds a price table prices: the
/// cached part is inside `inputTokens` there and apart here.
fn tokens_of(b: &Value) -> cloudos_shared::cost::Tokens {
    let g = |k: &str| b.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    cloudos_shared::cost::Tokens { input: g("inputTokens").saturating_sub(g("cachedInputTokens")), output: g("outputTokens"), cache_read: g("cachedInputTokens"), cache_write: g("cacheWriteInputTokens") }
}

/// Session permission mode → Codex approval policy and sandbox. Both Claude names and native Codex names are
/// accepted. Turn sandbox (app-server 0.160 `turn/start.sandboxPolicy`, "for this and the following turns"): an
/// object from the thread's `SandboxMode` — after a mode change in a live session the sandbox changes from the next
/// turn, not only approvalPolicy
pub fn sandbox_policy(sandbox: &str) -> Value {
    match sandbox {
        "danger-full-access" => json!({ "type": "dangerFullAccess" }),
        "read-only" => json!({ "type": "readOnly" }),
        _ => json!({ "type": "workspaceWrite" }),
    }
}

pub fn approval(mode: Option<&str>) -> (&'static str, &'static str) {
    match mode.unwrap_or("default") {
        "bypassPermissions" | "never" | "danger-full-access" => ("never", "danger-full-access"),
        "dontAsk" => ("never", "workspace-write"),
        "untrusted" => ("untrusted", "workspace-write"),
        "plan" | "read-only" => ("untrusted", "read-only"),
        _ => ("on-request", "workspace-write"),
    }
}

/// `export K='v'` from the gate's env.sh (the process login shell reads it; here it is needed to know the route in
/// advance).
pub fn parse_env_sh(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("export ") else { continue };
        let Some((k, v)) = rest.split_once('=') else { continue };
        let v = v.trim();
        let v = if (v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2) || (v.starts_with('"') && v.ends_with('"') && v.len() >= 2) { &v[1..v.len() - 1] } else { v };
        out.insert(k.trim().to_string(), v.replace("'\\''", "'"));
    }
    out
}

/// Final process environment: the gate's env.sh, account variables on top, minus `unset`.
/// Workspace environment without an account: the gate's env.sh (the login shell reads the
/// same one).
pub fn workspace_env() -> HashMap<String, String> {
    std::fs::read_to_string(env_file()).map(|t| parse_env_sh(&t)).unwrap_or_default()
}

/// Path of the gate env file: `--env-file` at startup (`/etc/cloudos/env.sh` in a workspace, `~/.cloudos/env.sh` on an
/// owner's server).
static ENV_FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
pub fn set_env_file(p: std::path::PathBuf) { let _ = ENV_FILE.set(p); }
pub fn env_file() -> &'static std::path::Path { ENV_FILE.get().map(|p| p.as_path()).unwrap_or(std::path::Path::new("/etc/cloudos/env.sh")) }

pub fn effective_env(meta: &crate::session::Meta) -> HashMap<String, String> {
    let mut env = std::fs::read_to_string(env_file()).map(|t| parse_env_sh(&t)).unwrap_or_default();
    for (k, v) in &meta.env { env.insert(k.clone(), v.clone()); }
    for k in &meta.unset { env.remove(k); }
    env
}

/// Route to the model: with `CODEX_HOME` (the account's login files) Codex uses its own subscription; otherwise with
/// `OPENAI_BASE_URL` — the project gate or the account key as the `cloudos` provider over the Responses API (Codex 0.156 does not
/// read these variables itself — we override the configuration in `thread/start`). Model tiers for the composer switch:
/// `serviceTiers` (objects `{id, displayName, description}` or strings) as one list of `{id, name}` objects. In 0.160 "Fast" is the
/// `priority` tier ("2x speed, increased usage"); `additionalSpeedTiers: [fast]` is a different notion (the TUI speed tier), it does
/// not go into the switch and is returned separately as `speed_tiers`.
pub fn tiers_of(m: &Value) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut push = |t: &Value| {
        let (id, name) = match t { Value::String(s) => (s.clone(), s.clone()), Value::Object(o) => (o.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string(), o.get("displayName").or_else(|| o.get("name")).and_then(|n| n.as_str()).map(str::to_string).unwrap_or_default()), _ => return };
        if id.is_empty() || out.iter().any(|x| x.get("id").and_then(|i| i.as_str()) == Some(id.as_str())) { return }
        let mut v = match t { Value::Object(_) => t.clone(), _ => json!({}) };
        v["id"] = json!(id); if v.get("name").is_none() { v["name"] = json!(if name.is_empty() { id.clone() } else { name }); }
        out.push(v);
    };
    if let Some(a) = m.get("serviceTiers").and_then(|a| a.as_array()) { for t in a { push(t); } }
    Value::Array(out)
}

/// Context window by model family when the service catalog did not pass it (the same numbers as in the service's
/// prices.rs): Codex 0.160–0.163 takes the 272k default for GPT-6 Astra/Luna (×0.95 = 258 400 in tokenUsage),
/// although the model accepts more — on a live server a turn with 284k went through; at OpenRouter the whole GPT-6
/// line has 1 050 000.
pub fn default_context_window(model: &str) -> Option<u64> {
    let m = model.trim().to_ascii_lowercase();
    if m.starts_with("gpt-6") { Some(1_050_000) } else if m.starts_with("gpt-5.6") { Some(400_000) } else { None }
}

/// Is the effort level allowed for the model per the model/list catalog: without a catalog or without a level list —
/// trust as is; without an explicit model — by the model with `default: true`
pub fn effort_allowed(models: &[Value], model: Option<&str>, effort: &str) -> bool {
    let entry = match model {
        Some(m) => models.iter().find(|x| x.get("value").and_then(|v| v.as_str()) == Some(m)),
        None => models.iter().find(|x| x.get("default").and_then(|d| d.as_bool()) == Some(true)),
    };
    match entry.and_then(|x| x.get("efforts")).and_then(|e| e.as_array()) {
        Some(list) if !list.is_empty() => list.iter().any(|v| v.as_str() == Some(effort)),
        _ => true,
    }
}

/// Codex configuration overrides for the thread: the model context window (`model_context_window`) on top of the gate
/// provider
pub fn thread_config(gate: Option<&Value>, context_window: Option<u64>) -> Option<Value> {
    let mut cfg = gate.cloned();
    if let Some(w) = context_window.filter(|w| *w >= 16_000) {
        let c = cfg.get_or_insert_with(|| json!({}));
        c["model_context_window"] = json!(w);
    }
    cfg
}

/// The parameters of `thread/start` (and of `thread/resume`, with the thread's id added): the thread's common ones, and the
/// start text of a bot's chat (bots.rs `launch_engine`) as the thread's own instructions. A resumed thread is given the
/// text as it is now too; whether it takes it in place of the one it began with is the app-server's (not checked live).
pub fn thread_start_params(common: &Value, instructions: Option<&str>) -> Value {
    let mut p = common.clone();
    if let Some(t) = instructions { p["developerInstructions"] = json!(t); }
    p
}

pub fn gate_config(env: &HashMap<String, String>) -> Option<Value> {
    if env.contains_key("CODEX_HOME") { return None }
    let base = env.get("OPENAI_BASE_URL")?;
    Some(json!({ "model_provider": "cloudos", "model_providers": { "cloudos": { "name": "AgentVerse gate", "base_url": base, "env_key": "OPENAI_API_KEY", "wire_api": "responses" } } }))
}

/// Arguments of the native TUI on the same thread (terminal mode): `codex resume <thread>`; the gate provider — with the
/// same keys as in `thread/start`, but via `-c` (values in TOML quotes); without a thread (the session has not started
/// yet) — a new conversation. Mode: `bypass` → `--dangerously-bypass-approvals-and-sandbox`, otherwise `-a`/`-s` from the
/// session mode. The TUI's `-a` is only on-request | never: a chat that asks before every edit (`untrusted`) says so in the configuration, or its
/// terminal would write files without a question (codex 0.170.0).
pub fn tui_args(meta: &crate::session::Meta, gate: Option<&Value>, model: Option<&str>, bypass: bool) -> Vec<String> {
    let mut a = vec!["codex".to_string()];
    if let Some(cfg) = gate {
        a.push("-c".into()); a.push(format!("model_provider={:?}", cfg["model_provider"].as_str().unwrap_or("cloudos")));
        if let Some(p) = cfg.pointer("/model_providers/cloudos").and_then(|p| p.as_object()) {
            let mut keys: Vec<_> = p.keys().collect(); keys.sort();
            for k in keys { if let Some(v) = p[k].as_str() { a.push("-c".into()); a.push(format!("model_providers.cloudos.{k}={v:?}")); } }
        }
    }
    if let Some(w) = meta.context_window.or_else(|| model.and_then(default_context_window)) { a.push("-c".into()); a.push(format!("model_context_window={w}")); }
    let (policy, sandbox) = approval(meta.permission_mode.as_deref());
    if !bypass && policy == "untrusted" { a.push("-c".into()); a.push("approval_policy=\"untrusted\"".into()); }
    if let Some(tid) = &meta.provider_session_id { a.push("resume".into()); a.push(tid.clone()); }
    if let Some(m) = model { a.push("-m".into()); a.push(m.to_string()); }
    if bypass { a.push("--dangerously-bypass-approvals-and-sandbox".into()); } else {
        if policy != "untrusted" { a.push("-a".into()); a.push(if policy == "never" { "never" } else { "on-request" }.into()); }
        a.push("-s".into()); a.push(sandbox.into());
    }
    a
}

/// Which gate model to take when neither the session nor `CODEX_MODEL` set it: codex models first, then "bare" gpt-*
/// (no vendor prefix), then any gpt-*; otherwise — the CLI default, and the route error surfaces in the first turn.
pub fn rank_models(ids: &[String]) -> Option<String> {
    let pick = |f: &dyn Fn(&str) -> bool| { let mut v: Vec<&String> = ids.iter().filter(|s| f(s)).collect(); v.sort(); v.first().map(|s| s.to_string()) };
    pick(&|s| s.contains("codex") && !s.contains('/')).or_else(|| pick(&|s| s.starts_with("gpt-"))).or_else(|| pick(&|s| s.contains("codex"))).or_else(|| pick(&|s| s.contains("gpt-")))
}

pub(crate) async fn pick_gate_model(env: &HashMap<String, String>) -> Option<String> { rank_models(&gate_model_ids(env).await) }

/// Gate models (`/v1/models` with the key); empty — unavailable or not a
/// gate.
pub(crate) async fn gate_model_ids(env: &HashMap<String, String>) -> Vec<String> {
    let Some(base) = env.get("OPENAI_BASE_URL") else { return Vec::new() };
    let key = env.get("OPENAI_API_KEY").cloned().unwrap_or_default();
    let out = tokio::time::timeout(std::time::Duration::from_secs(15), tokio::process::Command::new("curl").args(["-sS", "-m", "10", "-H", &format!("Authorization: Bearer {key}"), &format!("{}/models", base.trim_end_matches('/'))]).output()).await;
    let Ok(Ok(out)) = out else { return Vec::new() };
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else { return Vec::new() };
    v.get("data").and_then(|d| d.as_array()).map(|a| a.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect()).unwrap_or_default()
}

/// Codex login directory of the session: the account's CODEX_HOME or the
/// regular ~/.codex.
pub(crate) fn codex_home(env: &HashMap<String, String>) -> std::path::PathBuf {
    env.get("CODEX_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(env.get("HOME").cloned().or_else(|| std::env::var("HOME").ok()).unwrap_or_else(|| "/home/coder".into())).join(".codex"))
}

/// The files of an item that changes files (`changes`).
fn change_paths(changes: &Value) -> Vec<Value> { changes.as_array().map(|a| a.iter().filter_map(|c| c.get("path").cloned()).collect()).unwrap_or_default() }
/// … and what it does to them, a file after a file: of one changed Codex gives the lines of a diff, of one added or removed its text alone. None — it has not said it of
/// every one of them.
fn change_text(changes: &Value) -> Option<String> {
    let mut out = String::new();
    for c in changes.as_array().filter(|a| !a.is_empty())? {
        let sign = match c.pointer("/kind/type").or_else(|| c.get("kind")).and_then(|k| k.as_str()) { Some("add") => "+ ", Some("delete") => "- ", _ => "" };
        out.push_str(&format!("--- {}\n", c.get("path")?.as_str()?));
        for l in c.get("diff")?.as_str()?.lines() { out.push_str(&format!("{sign}{l}\n")); }
    }
    Some(out.trim_end().to_string())
}

/// How to name a Codex item in card terms: a command — Bash, an edit — Edit, MCP — server.tool.
fn tool_call(item: &Value) -> Option<(String, Value)> {
    let t = item.get("type").and_then(|t| t.as_str())?;
    match t {
        "commandExecution" => Some(("Bash".into(), json!({ "command": item.get("command"), "cwd": item.get("cwd") }))),
        "fileChange" => {
            let paths = change_paths(item.get("changes").unwrap_or(&Value::Null));
            Some(("Edit".into(), json!({ "file_path": paths.first().and_then(|p| p.as_str()).unwrap_or(""), "changes": paths })))
        }
        "mcpToolCall" => Some((format!("{}.{}", item.get("server").and_then(|s| s.as_str()).unwrap_or("mcp"), item.get("tool").and_then(|s| s.as_str()).unwrap_or("tool")), item.get("arguments").cloned().unwrap_or(Value::Null))),
        "dynamicToolCall" => Some((item.get("tool").and_then(|s| s.as_str()).unwrap_or("tool").to_string(), item.get("arguments").cloned().unwrap_or(Value::Null))),
        _ => None,
    }
}

fn tool_output(item: &Value) -> (String, bool) {
    match item.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "commandExecution" => {
            let out = item.get("aggregatedOutput").and_then(|o| o.as_str()).unwrap_or("").to_string();
            let status = item.get("status").and_then(|s| s.as_str()).unwrap_or("");
            let code = item.get("exitCode").and_then(|c| c.as_i64());
            (if out.is_empty() { t!("(exit code {})", code.unwrap_or(0)) } else { out }, status == "failed" || status == "declined" || code.map(|c| c != 0).unwrap_or(false))
        }
        "fileChange" => {
            let status = item.get("status").and_then(|s| s.as_str()).unwrap_or("");
            let diff = item.get("changes").and_then(|c| c.as_array()).map(|a| a.iter().filter_map(|c| c.get("diff").and_then(|d| d.as_str())).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            (if diff.is_empty() { status.to_string() } else { diff }, status == "failed" || status == "declined")
        }
        "mcpToolCall" => (item.get("result").map(|r| r.to_string()).or_else(|| item.get("error").map(|e| e.to_string())).unwrap_or_default(), item.get("error").is_some()),
        "dynamicToolCall" => (item.get("contentItems").map(|c| c.to_string()).unwrap_or_default(), item.get("success").and_then(|s| s.as_bool()) == Some(false)),
        _ => (String::new(), false),
    }
}

impl Session {
    /// JSON-RPC request to the app-server waiting for
    /// the answer.
    pub(crate) async fn codex_call(&self, method: &str, params: Value) -> Result<Value> {
        let asked = self.codex_ask(self.next_ctrl_id(), method, params).await?;
        self.codex_said(method, asked).await
    }
    /// The two halves of `codex_call`: the request is written — the app-server does those of a thread in the order they came —, and its
    /// answer is waited for.
    async fn codex_ask(&self, id: String, method: &str, params: Value) -> Result<(String, tokio::sync::oneshot::Receiver<Value>)> {
        let rx = self.ctrl_wait(&id);
        self.write(&json!({ "jsonrpc": "2.0", "id": id.parse::<u64>().map(Value::from).unwrap_or(Value::String(id.clone())), "method": method, "params": params })).await?;
        Ok((id, rx))
    }
    async fn codex_said(&self, method: &str, (id, rx): (String, tokio::sync::oneshot::Receiver<Value>)) -> Result<Value> {
        match tokio::time::timeout(std::time::Duration::from_secs(120), rx).await {
            Ok(Ok(v)) => {
                if let Some(err) = v.get("error") { bail!("codex {method}: {}", err.get("message").and_then(|m| m.as_str()).unwrap_or(t!("error"))); }
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            // the request went out and no answer came: the app-server may have acted on it (a turn begun), and the queue
            // tells this from a request that reached nothing (session.rs `drain_now`)
            Ok(Err(_)) => Err(crate::session::Unanswered(said!("the process ended before it answered {method}")).into()),
            Err(_) => { self.ctrl_forget(&id); Err(crate::session::Unanswered(said!("no answer to {method} in 120 s")).into()) }
        }
    }

    /// Start: initialize → initialized → thread/start (or resume). The thread is the session's
    /// provider_session_id.
    pub(crate) async fn codex_start(self: &Arc<Self>, resume: bool) -> Result<()> {
        let meta = self.meta.lock().unwrap().clone();
        self.codex_call("initialize", json!({ "clientInfo": { "name": "cloudos-agentd", "title": "AgentVerse OS", "version": env!("CARGO_PKG_VERSION") }, "capabilities": { "experimentalApi": true } })).await.context("initialize")?;
        let _ = self.write(&json!({ "jsonrpc": "2.0", "method": "initialized" })).await;
        let (policy, sandbox) = approval(meta.permission_mode.as_deref());
        let env = effective_env(&meta);
        let gate = gate_config(&env);
        let mut model = meta.model.clone().or_else(|| env.get("CODEX_MODEL").cloned()).or_else(|| env.get("OPENAI_MODEL").cloned());
        // the Codex model catalog — as in its picker (displayName, reasoning levels, tiers); cached per workspace for stopped
        // sessions
        let ml = self.codex_call("model/list", match &gate { Some(cfg) => json!({ "config": cfg }), None => json!({}) }).await;
        let catalog_ids: Vec<String> = ml.as_ref().ok().and_then(|v| v.get("data").and_then(|d| d.as_array())).map(|a| a.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect()).unwrap_or_default();
        // check the model against the route catalog: after an account change (gate ↔ subscription) the previous model may
        // be foreign — then for the gate take the best of its list, for the subscription the CLI default (otherwise the
        // first turn fails with "model not found")
        if gate.is_some() {
            let ids = gate_model_ids(&env).await;
            if let Some(m) = &model { if !ids.is_empty() && !ids.contains(m) { tracing::warn!("session {}: the gate has no model {m} — taking one from the gate's list", &meta.id[..8]); model = None; } }
            if model.is_none() { model = rank_models(&ids); }
        } else if let Some(m) = &model {
            if !catalog_ids.is_empty() && !catalog_ids.contains(m) { tracing::warn!("session {}: the Codex catalog of this sign-in has no model {m} — the CLI's default", &meta.id[..8]); model = None; }
        }
        let mut common = json!({ "cwd": meta.cwd, "approvalPolicy": policy, "sandbox": sandbox });
        if let Some(m) = &model { common["model"] = json!(m); }
        // context window: from the service catalog (meta.context_window) or the family default — Codex itself does not know
        // every model; without an explicit model take the family of the catalog's default model (isDefault)
        let default_id = ml.as_ref().ok().and_then(|v| v.get("data").and_then(|d| d.as_array())).and_then(|a| a.iter().find(|m| m.get("isDefault").and_then(|x| x.as_bool()) == Some(true))).and_then(|m| m.get("id").and_then(|i| i.as_str()).map(str::to_string));
        let ctx_win = meta.context_window.or_else(|| model.as_deref().or(default_id.as_deref()).and_then(default_context_window));
        if let Some(cfg) = thread_config(gate.as_ref(), ctx_win) { common["config"] = cfg; }
        if let Some(w) = ctx_win { tracing::info!("session {}: codex model_context_window = {w}", &meta.id[..8]); }
        if let Ok(v) = ml {
            let list: Vec<Value> = v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default().into_iter().map(|m| json!({
                "value": m.get("id"), "label": m.get("displayName"), "description": m.get("description"), "hidden": m.get("hidden"), "default": m.get("isDefault"),
                "efforts": m.get("supportedReasoningEfforts").and_then(|e| e.as_array()).map(|a| a.iter().filter_map(|x| x.get("reasoningEffort").cloned()).collect::<Vec<_>>()).unwrap_or_default(),
                "effort_hints": m.get("supportedReasoningEfforts").and_then(|e| e.as_array()).map(|a| a.iter().filter_map(|x| Some((x.get("reasoningEffort")?.as_str()?.to_string(), x.get("description").cloned().unwrap_or(Value::Null)))).collect::<serde_json::Map<_, _>>()).unwrap_or_default(),
                "default_effort": m.get("defaultReasoningEffort"), "tiers": tiers_of(&m),
                // 0.160: replacement hint (gpt-5.5 → gpt-6-sol), default tier, modalities, personality
                "upgrade": m.get("upgrade"), "default_tier": m.get("defaultServiceTier"), "speed_tiers": m.get("additionalSpeedTiers"), "input_modalities": m.get("inputModalities"), "supports_personality": m.get("supportsPersonality"),
            })).collect();
            if !list.is_empty() {
                if let Some(parent) = self.dir().parent() { let _ = std::fs::write(parent.join("codex-models.json"), serde_json::to_vec(&list).unwrap_or_default()); }
                self.codex.lock().unwrap().models = list;
            }
        }
        tracing::info!("session {}: codex through {}, model {}", &meta.id[..8], if gate.is_some() { "gate/key (OPENAI_BASE_URL)" } else if env.contains_key("CODEX_HOME") { "account (CODEX_HOME)" } else { "its own sign-in ~/.codex" }, model.as_deref().unwrap_or("default"));
        // a bot's chat (bots.rs): its start text goes to a new thread as the thread's instructions
        let instructions = self.bot_rules().filter(|(d, _)| *d == crate::bots::INSTRUCTIONS).map(|(_, t)| t);
        // why the thread the chat had did not open, when a new one took its place
        let mut unopened: Option<String> = None;
        let res = match (&meta.provider_session_id, resume) {
            (Some(tid), true) => {
                // the text goes to a resumed thread too: an app-server that keeps the one the thread began with ignores it
                let mut p = thread_start_params(&common, instructions.as_deref()); p["threadId"] = json!(tid);
                let mut opened = self.codex_call("thread/resume", p.clone()).await;
                // a thread whose file is in its place is asked for once more before another one takes its place for good: the app-server may have been
                // busy — its state locked by another process of its, the server under load after an update
                if opened.is_err() && self.bring_record().await.is_some_and(|b| b.place.is_some()) { opened = self.codex_call("thread/resume", p).await; }
                match opened {
                    Ok(r) => r,
                    Err(e) => {
                        // the thread's files live in the login directory it ran under (~/.codex or an account's CODEX_HOME), and were brought to
                        // this one before the start (session.rs `bring_record`): one that does not open is nowhere — a new thread, the
                        // conversation history is in the agentd journal
                        tracing::warn!("session {}: thread/resume failed ({e:#}) — a new thread", &meta.id[..8]);
                        let r = self.codex_call("thread/start", thread_start_params(&common, instructions.as_deref())).await.context("thread/start")?;
                        // (only once there is a new one: when the start is refused too, the old thread may open the next time)
                        unopened = Some(e.to_string().chars().take(120).collect());
                        crate::bots::conversation_opened(self);
                        r
                    }
                }
            }
            _ => { let r = self.codex_call("thread/start", thread_start_params(&common, instructions.as_deref())).await.context("thread/start")?; crate::bots::conversation_opened(self); r }
        };
        let tid = res.pointer("/thread/id").or_else(|| res.get("threadId")).or_else(|| res.get("id")).and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| anyhow!(said!("thread/start without an id: {}", res.to_string().chars().take(200).collect::<String>())))?;
        { let mut c = self.codex.lock().unwrap(); c.thread_id = Some(tid.clone()); c.epoch = crate::session::now_ms() % 100_000_000; }
        {
            let mut m = self.meta.lock().unwrap();
            m.provider_session_id = Some(tid.clone());
            if let Some(model) = res.pointer("/thread/model").and_then(|v| v.as_str()) { m.model = Some(model.to_string()); }
        }
        // What was said is owed to the new thread (retell.rs) — on the record with its id, in one write —, and the feed says so. Not where
        // nothing was: a thread without turns is on no disk, so every change of the login begins it anew; nor when it was owed before this
        // start: the thread that did not open knew nothing yet. A bot's worker is told by its bot what it needs, as ever
        let anew = unopened.is_some();
        if let Some(why) = unopened {
            let worker = meta.bot.as_ref().is_some_and(|b| b.is_worker());
            let knows = if worker { self.spoken().then(|| t!(": it does not remember what was said above").to_string()) } else { crate::retell::lost(self, "lost", meta.provider_session_id.as_deref()).then(|| format!(". {}", crate::retell::promise())) };
            if let Some(knows) = knows { self.emit(json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": t!("Codex did not find the former conversation under this sign-in and began a new one{knows}. The chat itself is intact. ({why})") } })); }
        }
        self.save_meta();
        let mut init = json!({ "kind": "init", "model": res.pointer("/thread/model"), "session_id": tid, "cwd": meta.cwd, "permission_mode": meta.permission_mode, "provider": "codex", "route": if gate.is_some() { "gate" } else if env.contains_key("CODEX_HOME") { "account" } else { "codex-home" } });
        // (a new thread in place of one that did not open: a retelling given to that one is not this one's, botmem.rs `recap_source`)
        if anew { init["loaded"] = json!(false); }
        self.emit(init);
        // (stopped while its last answer was being written down: the chat has no process then, and is not at rest beside one)
        if self.status() == Status::Starting { self.set_status(Status::Idle); self.drain_queue(); }
        Ok(())
    }

    /// User message → `turn/start`; images — as files next to the journal (`localImage`).
    pub(crate) async fn codex_prompt(&self, content: &Value) -> Result<()> {
        let tid = self.codex.lock().unwrap().thread_id.clone().ok_or_else(|| anyhow!(said!("the Codex thread has not been created yet")))?;
        let mut input = Vec::new();
        for (i, b) in content.as_array().cloned().unwrap_or_default().iter().enumerate() {
            match b.get("type").and_then(|t| t.as_str()) {
                Some("text") => input.push(json!({ "type": "text", "text": b.get("text").and_then(|t| t.as_str()).unwrap_or("") })),
                Some("image") => {
                    let data = b.pointer("/source/data").and_then(|d| d.as_str()).unwrap_or("");
                    let ext = match b.pointer("/source/media_type").and_then(|m| m.as_str()).unwrap_or("image/png") { "image/jpeg" => "jpg", "image/webp" => "webp", "image/gif" => "gif", _ => "png" };
                    let bytes = base64_decode(data)?;
                    let path = self.dir().join(format!("img-{}-{i}.{ext}", crate::session::now_ms()));
                    std::fs::write(&path, bytes)?;
                    input.push(json!({ "type": "localImage", "path": path.to_string_lossy() }));
                }
                _ => {}
            }
        }
        if input.is_empty() { bail!(said!("the message is empty")); }
        // (the settings that go with a turn are the thread's from then on: a change of them does not come in between)
        let one = self.codex_settings_lock().await;
        let meta = self.meta.lock().unwrap().clone();
        let (mut params, refused) = self.turn_settings(&meta);
        params["threadId"] = json!(tid);
        params["input"] = json!(input);
        // a foreign level of effort is not sent — the turn goes with the model's default, a note stays in the conversation
        if let Some((e, m)) = refused {
            self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("the effort level “{e}” is not available on {m} — the turn goes with its default; choose a level in “Parameters”") } }));
        }
        let id = self.next_ctrl_id();
        // (one that goes on may take the message into itself: what it has said stays)
        { let mut c = self.codex.lock().unwrap(); if c.turn_id.is_none() { c.turn_begins(); } c.asking.push_back((id.clone(), crate::session::now_ms())); }
        let asked = self.codex_ask(id.clone(), "turn/start", params).await;
        drop(one);
        let res = match asked { Ok(a) => self.codex_said("turn/start", a).await, Err(e) => Err(e) };
        // (answered, its turn is known by now — `answered` —; one that was not begins none)
        self.codex.lock().unwrap().asking.retain(|(r, _)| *r != id);
        res.map(|_| ())
    }

    /// What the turns of the chat go by, as the app-server takes it with a turn and keeps for the following ones: the model, the
    /// permissions, the effort, the tier. The effort — only from the list the model declared in model/list (after a model change the
    /// previous level may be foreign: Luna has no ultra); a foreign one is given back with the model's name. What was once given to the
    /// thread is taken back in words — "Fast" switched off, the effort put back to the model's own —: left out, the thread keeps it.
    /// What never was is left to Codex's own configuration.
    fn turn_settings(&self, m: &crate::session::Meta) -> (Value, Option<(String, String)>) {
        let (policy, sandbox) = approval(m.permission_mode.as_deref());
        let mut params = json!({ "approvalPolicy": policy, "sandboxPolicy": sandbox_policy(sandbox) });
        if let Some(model) = &m.model { params["model"] = json!(model); }
        let mut c = self.codex.lock().unwrap();
        if m.service_tier.is_some() || c.told_tier { params["serviceTier"] = json!(m.service_tier); c.told_tier = true; }
        let mut refused = None;
        let effort = m.effort.clone().filter(|e| { let ok = effort_allowed(&c.models, m.model.as_deref(), e); if !ok { refused = Some((e.clone(), m.model.clone().unwrap_or_else(|| t!("the default model").into()))); } ok });
        let own = || c.models.iter().find(|x| match &m.model { Some(v) => x["value"].as_str() == Some(v), None => x["default"] == true }).and_then(|x| x["default_effort"].as_str()).map(str::to_string);
        let effort = match effort { Some(e) => { c.told_effort = true; Some(e) } None if c.told_effort => own(), None => None };
        if let Some(e) = effort { params["effort"] = json!(e); }
        (params, refused)
    }

    /// One change of the settings at a time, from the request to the app-server to the chat's record.
    pub(crate) async fn codex_settings_lock(&self) -> tokio::sync::OwnedMutexGuard<()> { let l = self.codex.lock().unwrap().settings.clone(); l.lock_owned().await }

    /// The owner changes what the turns of a Codex chat go by (session.rs `set_permission_mode`, `set_model`, …): a talk with it takes the
    /// change first (voicecall.rs `settings_to`), and what is given back is held until the chat's record says it too. None — nobody talks,
    /// and nothing is waited for: the next turn takes the settings with it.
    pub(crate) async fn codex_change(&self, change: impl FnOnce(&mut crate::session::Meta)) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>> {
        if !crate::voicecall::codex_talks(self) { return Ok(None) }
        let one = self.codex_settings_lock().await;
        crate::voicecall::settings_to(self, change).await?;
        Ok(Some(one))
    }
    /// … and the record says it: a talk that has begun this moment may have taken the settings there were before.
    pub(crate) async fn codex_changed(&self, held: Option<tokio::sync::OwnedMutexGuard<()>>) -> Result<()> {
        if held.is_none() { self.codex_change(|_| {}).await?; }
        Ok(())
    }

    /// The settings `m` says, for the turns Codex begins by itself: those of a talk (voicecall/codex.rs) take them from the thread.
    pub(crate) async fn codex_settings(&self, m: &crate::session::Meta) -> Result<()> {
        let tid = self.codex.lock().unwrap().thread_id.clone().ok_or_else(|| anyhow!(said!("the Codex thread has not been created yet")))?;
        let (mut params, _) = self.turn_settings(m);
        params["threadId"] = json!(tid);
        self.codex_call("thread/settings/update", params).await.map(|_| ())
    }

    /// A request was handed to the agent aloud (voicecall/codex.rs `asked`): what it begins. Its turn is told by itself, at times before the
    /// request (`turn/started`); with one going on already the request goes into it.
    pub(crate) fn codex_turn_by_voice(&self) -> ByVoice {
        let mut c = self.codex.lock().unwrap();
        if c.turn_id.is_some() { return ByVoice { begins: std::mem::take(&mut c.unasked), awaited: None, turn: c.turn_id.clone() } }
        if c.awaited.is_some() || c.is_asking() { return ByVoice { begins: false, awaited: None, turn: None } }
        c.turn_begins();
        c.awaited = Some(crate::session::now_ms().max(1));
        ByVoice { begins: true, awaited: c.awaited, turn: None }
    }
    /// The turn a request was to begin has not begun: it is waited for no longer.
    pub(crate) fn codex_turn_dropped(&self, mark: u64) -> bool { let mut c = self.codex.lock().unwrap(); if c.awaited == Some(mark) { c.awaited = None; c.turn_id.is_none() } else { false } }

    /// The turn a request is of; of one that a helper has asked — another thread of the same app-server — with no turn named, the thread.
    fn asked_by(&self, params: &Value) -> Option<String> {
        let own = self.codex.lock().unwrap().thread_id.clone();
        params.get("turnId").or_else(|| params.get("threadId").filter(|t| t.as_str() != own.as_deref())).and_then(|t| t.as_str()).map(str::to_string)
    }

    /// What turn `turn` asked goes with it: a stopped one leaves its request behind, and nobody waits for the answer. Not what a helper of the agent's asked —
    /// that is a turn of its own, and may outlive the chat's. Whether nothing is asked any more because of that.
    fn turn_asks_no_more(&self, turn: &str) -> bool {
        let mut p = self.pending.lock().unwrap();
        let had = p.len();
        p.retain(|_, q| !q.kind.starts_with("codex") || q.turn.as_deref().is_some_and(|t| t != turn));
        had > 0 && p.is_empty()
    }

    /// Why a turn failed, into the feed — once: the app-server says the same words twice, with `error` and with `turn/completed`, and
    /// sometimes with the second alone.
    fn codex_failed(&self, why: &str) {
        if !why.trim().is_empty() && self.codex.lock().unwrap().told_errors.insert(why.to_string()) { self.emit(crate::session::turn_error(why)); }
    }

    pub(crate) async fn codex_interrupt(&self) -> Result<Value> {
        let (tid, turn) = { let c = self.codex.lock().unwrap(); (c.thread_id.clone(), c.turn_id.clone()) };
        let (Some(tid), Some(turn)) = (tid, turn) else { bail!(said!("there is no active turn")) };
        self.codex_call("turn/interrupt", json!({ "threadId": tid, "turnId": turn })).await
    }

    /// Answer to an app-server request by the kind of the
    /// pending request.
    pub(crate) async fn codex_answer(&self, p: &Pending, rid: &Value, behavior: &str, answers: Option<Value>, remember: bool) -> Result<()> {
        let result = match (p.kind.as_str(), behavior) {
            ("codex_question", _) => {
                // answers by question id; the "question text → id" mapping lies in input.question_ids
                let ids = p.input.get("question_ids").cloned().unwrap_or(json!({}));
                let mut out = serde_json::Map::new();
                if let Some(a) = answers.as_ref().and_then(|a| a.as_object()) {
                    for (q, v) in a {
                        let id = ids.get(q).and_then(|i| i.as_str()).unwrap_or(q.as_str());
                        let list: Vec<Value> = match v { Value::Array(x) => x.clone(), Value::String(s) => s.split(", ").map(|s| json!(s)).collect(), other => vec![other.clone()] };
                        out.insert(id.to_string(), json!({ "answers": list }));
                    }
                }
                json!({ "answers": out })
            }
            ("codex_perms", "allow") => json!({ "permissions": p.input.get("permissions").cloned().unwrap_or(json!({})) }),
            ("codex_perms", _) => json!({ "permissions": {} }),
            (_, "allow") => json!({ "decision": if remember { "acceptForSession" } else { "accept" } }),
            (_, _) => json!({ "decision": "decline" }),
        };
        self.write(&json!({ "jsonrpc": "2.0", "id": rid, "result": result })).await
    }

    /// The owner has decided on the last request there was: the turn goes on. But the one who asked may have been a helper: no turn of the
    /// chat runs when it has asked after the chat's own, or that one has ended meanwhile. None is going to end then — the chat is at rest, not
    /// "at work" for good, and what waited in its queue goes.
    pub(crate) fn codex_decided(self: &Arc<Self>) {
        let waits = self.status() == Status::Waiting;
        let goes_on = { let c = self.codex.lock().unwrap(); c.in_turn() || waits && !c.asked_at_rest };
        if goes_on { return self.set_status(Status::Working) }
        self.rests_again();
        self.drain_queue();
    }

    /// Whether a turn of the chat goes on (`CodexState::in_turn`).
    pub(crate) fn codex_in_turn(&self) -> bool { self.codex.lock().unwrap().in_turn() }

    /// app-server notifications and requests → the
    /// session journal.
    pub(crate) async fn codex_on_message(self: &Arc<Self>, v: Value) {
        let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
        if method.is_empty() {
            // answer to our request
            if let Some(id) = v.get("id") {
                let key = match id { Value::Number(n) => n.to_string(), Value::String(s) => s.clone(), _ => String::new() };
                self.codex.lock().unwrap().answered(&key, v.pointer("/result/turn/id").and_then(|t| t.as_str()));
                self.ctrl_resolve(&key, v.clone());
            }
            return;
        }
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        let is_request = v.get("id").is_some();
        if is_request {
            self.codex_on_request(&method, v.get("id").cloned().unwrap_or(Value::Null), params).await;
            return;
        }
        // another thread of the same app-server — a helper the agent has given a part to —: what it does is shown, its turns and its answers
        // are not the chat's
        let helper = { let c = self.codex.lock().unwrap(); params.get("threadId").and_then(|t| t.as_str()).zip(c.thread_id.as_deref()).is_some_and(|(t, own)| t != own) };
        if helper && (matches!(method.as_str(), "turn/started" | "turn/completed") || method.starts_with("thread/realtime/")) { return }
        if crate::voicecall::codex_said(self, &method, &params) { return }
        match method.as_str() {
            "item/started" | "item/completed" => {
                let item = params.get("item").cloned().unwrap_or(Value::Null);
                let id = item.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                let t = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                let completed = method == "item/completed";
                match t {
                    "agentMessage" if completed => {
                        let text = item.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                        if !text.trim().is_empty() {
                            if !helper { let mut c = self.codex.lock().unwrap(); c.last_text = text.clone(); c.answers(&text, item.get("phase").and_then(|p| p.as_str())); }
                            self.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": text }], "model": self.meta.lock().unwrap().model, "uuid": id }));
                        }
                        self.live_reset();
                    }
                    "agentMessage" => { self.live_reset(); }
                    "reasoning" if completed => {
                        let text = item.get("summary").or_else(|| item.get("content")).and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
                        if !text.trim().is_empty() { self.emit(json!({ "kind": "assistant", "content": [{ "type": "thinking", "thinking": text }], "uuid": id })); }
                    }
                    "plan" if completed => {
                        if let Some(text) = item.get("text").and_then(|t| t.as_str()) { self.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": format!("📋 {text}") }], "uuid": id })); }
                    }
                    "commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall" => {
                        if t == "fileChange" {
                            let mut c = self.codex.lock().unwrap();
                            if completed { c.file_changes.remove(&id); } else { if c.file_changes.len() >= CHANGES_KEPT { c.file_changes.clear(); } c.file_changes.insert(id.clone(), item.get("changes").cloned().unwrap_or(Value::Null)); }
                        }
                        if !completed {
                            if let Some((name, input)) = tool_call(&item) {
                                self.codex.lock().unwrap().tools.insert(id.clone(), name.clone());
                                self.emit(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }], "uuid": id }));
                            }
                        } else {
                            let known = self.codex.lock().unwrap().tools.contains_key(&id);
                            if !known {
                                if let Some((name, input)) = tool_call(&item) { self.emit(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }], "uuid": id })); }
                            }
                            let (out, err) = tool_output(&item);
                            self.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": out.chars().take(20000).collect::<String>(), "is_error": err }] }));
                        }
                    }
                    _ => {}
                }
                // an item of a running turn shows the conversation as working. A command that outlived its turn (the turn was
                // cut by a limit error while the command was still running) completes later: with no turn there is nothing to
                // bring the status back, the conversation would stay "working" for hours and queue everything typed into it
                if self.status() == Status::Idle && self.codex.lock().unwrap().turn_id.is_some() { self.set_status(Status::Working); }
            }
            // the steps of the turn's plan (its `update_plan`): a bot's worker keeps them in its journal, where the platform
            // reads where its work stands (botprogress.rs); any other conversation goes on as before
            "turn/plan/updated" if crate::botprogress::is_worker(self) => { self.emit(crate::botprogress::codex_plan(&params)); }
            // live answer text: agent message deltas as the turn goes
            "item/agentMessage/delta" => { if let Some(d) = params.get("delta").and_then(|d| d.as_str()) { self.live_push(d); } }
            "turn/started" => {
                if let Some(turn) = params.pointer("/turn/id").and_then(|v| v.as_str()) {
                    let (ours, known) = {
                        let mut c = self.codex.lock().unwrap();
                        let ours = c.is_ours(turn);
                        let known = c.awaited.take().is_some();
                        c.turn_opens(turn);
                        c.begun = true;
                        (ours, known)
                    };
                    // begun by the engine itself: a request of a talk is behind it, told already or about to be
                    let told = !ours && crate::voicecall::codex_turn_began(self, turn);
                    self.codex.lock().unwrap().unasked = !ours && !known && !told;
                }
                self.set_status(Status::Working);
            }
            "thread/tokenUsage/updated" => {
                let mut c = self.codex.lock().unwrap();
                c.last_usage = params.get("tokenUsage").cloned();
                // what the turn spends: `last` of a report is one request to the model, `total` the running sum of its thread.
                // A report that leaves `total` where it was spent nothing (Codex restates the size of the context after a
                // compaction), and one that comes while no turn is open is no turn's (a resumed thread replays its last
                // report): neither is counted, both move the mark
                let thread = params.get("threadId").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let total = params.pointer("/tokenUsage/total").filter(|t| !t.is_null()).cloned();
                if (total.is_none() || total.as_ref() != c.usage_totals.get(&thread)) && c.turn_id.is_some() {
                    if let Some(last) = params.pointer("/tokenUsage/last") { let t = tokens_of(last); c.turn_spent.add(&t); }
                }
                if let Some(total) = total {
                    // the marks of a few threads; an engine that names a new thread in every report does not grow them
                    if c.usage_totals.len() >= USAGE_THREADS_MAX && !c.usage_totals.contains_key(&thread) { c.usage_totals.clear(); }
                    c.usage_totals.insert(thread, total);
                }
                if let Some(w) = params.pointer("/tokenUsage/modelContextWindow").or_else(|| params.get("modelContextWindow")).and_then(|w| w.as_u64()) { c.context_window = Some(w); }
            }
            "turn/completed" => {
                let turn = params.get("turn").cloned().unwrap_or(Value::Null);
                let id = turn.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                let (usage, Past { text, answer, started, spent, .. }, late) = { let mut c = self.codex.lock().unwrap(); let (past, late) = c.turn_ends(&id); (c.last_usage.clone(), past, late) };
                let last = usage.as_ref().and_then(|u| u.get("last")).cloned().unwrap_or(json!({}));
                let g = |k: &str| last.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                let error = turn.get("error").filter(|e| !e.is_null()).map(|e| e.get("message").and_then(|m| m.as_str()).unwrap_or(t!("error")).to_string());
                if let Some(e) = &error { self.codex_failed(e); }
                let duration = turn.get("durationMs").and_then(|d| d.as_u64()).unwrap_or_else(|| crate::session::now_ms().saturating_sub(started));
                let mut ev = json!({
                    "kind": "result", "subtype": if error.is_some() { "error_during_execution" } else { "success" }, "is_error": error.is_some(), "duration_ms": duration, "num_turns": 1,
                    "total_cost_usd": 0.0, "cost_source": "none",
                    "usage": { "input_tokens": g("inputTokens").saturating_sub(g("cachedInputTokens")), "output_tokens": g("outputTokens"), "cache_read_input_tokens": g("cachedInputTokens"), "cache_creation_input_tokens": g("cacheWriteInputTokens") },
                    "model_usage": self.meta.lock().unwrap().model.clone().map(|m| json!({ m: { "inputTokens": g("inputTokens"), "outputTokens": g("outputTokens"), "cachedInputTokens": g("cachedInputTokens") } })),
                    "text": error.clone().unwrap_or(text),
                    "session_id": self.codex.lock().unwrap().thread_id,
                });
                // `usage` above is the last request alone, as the core's ledger has always read it; what the whole turn spent
                // goes next to it for a bot's turn, which is priced by it (bots.rs)
                crate::bots::turn_spent(self, &mut ev, &spent);
                if let Some(msg) = error.as_deref().filter(|m| crate::session::is_limit_text(m)) {
                    let rate = self.codex.lock().unwrap().last_rate.clone();
                    self.set_limit_hit(limit_mark_from_rate(rate.as_ref(), msg, crate::session::now_ms() / 1000));
                }
                let said = ev.get("text").and_then(|t| t.as_str()).map(str::to_string);
                if late { self.record_result_late(ev) } else { self.record_result(ev) }
                // (of a turn the owner stopped nothing is said)
                let answer = if turn.get("status").and_then(|t| t.as_str()) == Some("interrupted") { "" } else { answer.as_str() };
                crate::voicecall::codex_turn_over(self, &id, answer, error.as_deref(), !late);
                // (what the turn asked goes with it, an end that comes late too)
                let decided = self.turn_asks_no_more(&id);
                if late { if decided { self.codex_decided(); } return self.turn_passed(said.as_deref(), error.is_some()) }
                self.codex.lock().unwrap().turn_closes();
                self.set_status(Status::Idle);
                // what waited in the queue during the turn goes now, as after a turn of the other engines — the owner's
                // queued message, a worker's event to a bot's chat (bots.rs `deliver`); a bot's worker ends its turn as one
                // on Claude Code does
                self.turn_over(said.as_deref(), error.is_some());
            }
            "error" => {
                // route-to-model errors: with a retry — only into the log, without a retry — into the journal (the turn ends with
                // turn/completed anyway, which says the same)
                let msg = params.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("").to_string();
                if params.get("willRetry").and_then(|w| w.as_bool()) == Some(true) { tracing::debug!("session {}: codex retry: {msg}", &self.id()[..8]); }
                else { self.codex_failed(&msg); }
            }
            // ChatGPT subscription limits: primary/secondary windows → the same rate_limit_event as for Claude, so the
            // composer chip and auto-switching work the same for both engines
            "account/rateLimits/updated" => {
                if let Some(info) = codex_rate_limit_info(&params) {
                    self.codex.lock().unwrap().last_rate = Some(info.clone());
                    let rejected = info.get("status").and_then(|s| s.as_str()) == Some("rejected");
                    if rejected {
                        let resets = info.get("resetsAt").and_then(|r| r.as_u64()).map(crate::session::rfc3339);
                        self.set_limit_hit(json!({ "window": info.get("rateLimitType"), "resets_at": resets, "utilization": info.get("utilization"), "source": "rate_limit_event" }));
                    }
                    self.emit(json!({ "kind": "rate_limit_event", "data": { "type": "rate_limit_event", "rate_limit_info": info, "source": "codex" } }));
                }
            }
            // 0.160 service notifications with no action on our side: thread status, its settings, account, limits, remote control,
            // MCP plugins
            "thread/started" | "thread/status/changed" | "thread/settings/updated" | "account/updated" | "configWarning" | "remoteControl/status/changed" | "mcpServer/startupStatus/updated" => {}
            // nobody waits for a request any more: we have answered it, or it was taken back with its turn (0.170.0 says so right after the end of one
            // interrupted, or before it)
            "serverRequest/resolved" => {
                let key = self.pending.lock().unwrap().values().find(|p| p.kind.starts_with("codex") && p.rpc_id.as_ref() == params.get("requestId")).map(|p| p.request_id.clone());
                let gone = key.is_some_and(|k| self.pending.lock().unwrap().remove(&k).is_some());
                if gone && self.pending.lock().unwrap().is_empty() { self.codex_decided(); crate::enginemove::go(self, false); }
            }
            _ => { if self.codex.lock().unwrap().seen.insert(method.clone()) { tracing::info!("session {}: codex: a notification without a handler {method}", &self.id()[..8]); } }
        }
    }

    async fn codex_on_request(self: &Arc<Self>, method: &str, rid: Value, params: Value) {
        let raw = match &rid { Value::Number(n) => n.to_string(), Value::String(s) => s.clone(), _ => "0".into() };
        let rid_key = format!("cx{}-{raw}", self.codex.lock().unwrap().epoch);
        // what the record that waits says where it is not what the card of the feed does, and whether it is not all of it (`Pending`)
        let mut record: Option<(Value, bool)> = None;
        let (kind, tool, input, question) = match method {
            "item/commandExecution/requestApproval" => ("codex_command", "Bash".to_string(), json!({ "command": params.get("command"), "cwd": params.get("cwd"), "reason": params.get("reason") }), false),
            "item/fileChange/requestApproval" => {
                let changes = params.get("itemId").and_then(|i| i.as_str()).and_then(|i| self.codex.lock().unwrap().file_changes.get(i).cloned()).unwrap_or(Value::Null);
                let paths = change_paths(&changes);
                let mut input = json!({ "file_path": paths.first().or(params.get("grantRoot")), "reason": params.get("reason") });
                if !paths.is_empty() { input["changes"] = json!(paths); if let Some(root) = params.get("grantRoot").filter(|r| !r.is_null()) { input["grant_root"] = root.clone(); } }
                let mut kept = input.clone();
                let text = change_text(&changes);
                if let Some(t) = &text { input["diff"] = json!(crate::dsh::short(t, crate::acp::CHANGE_SHOWN)); kept["diff"] = json!(t); }
                let short = crate::dsh::kept(&kept);
                record = Some((short.clone(), text.is_none() || short != kept));
                ("codex_file", "Edit".to_string(), input, false)
            }
            "item/permissions/requestApproval" => ("codex_perms", "Permissions".to_string(), json!({ "permissions": params.get("permissions"), "reason": params.get("reason"), "cwd": params.get("cwd") }), false),
            "item/tool/requestUserInput" => {
                // into the Claude AskUserQuestion shape: the Chat card already knows
                // how to draw it
                let mut ids = serde_json::Map::new();
                let questions: Vec<Value> = params.get("questions").and_then(|q| q.as_array()).cloned().unwrap_or_default().iter().map(|q| {
                    let text = q.get("question").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    ids.insert(text.clone(), q.get("id").cloned().unwrap_or(Value::Null));
                    json!({ "question": text, "header": q.get("header"), "multiSelect": false, "options": q.get("options").and_then(|o| o.as_array()).cloned().unwrap_or_default().iter().map(|o| match o { Value::String(s) => json!({ "label": s, "description": "" }), other => json!({ "label": other.get("label").or_else(|| other.get("value")).cloned().unwrap_or(json!("?")), "description": other.get("description").cloned().unwrap_or(json!("")) }) }).collect::<Vec<_>>() })
                }).collect();
                ("codex_question", "AskUserQuestion".to_string(), json!({ "questions": questions, "question_ids": ids }), true)
            }
            other => {
                let _ = self.write(&json!({ "jsonrpc": "2.0", "id": rid, "error": { "code": -32601, "message": format!("agentd: {other} is not supported") } })).await;
                return;
            }
        };
        let ev = self.emit(json!({ "kind": "permission_request", "request_id": rid_key, "tool_name": tool, "input": input, "question": question, "provider": "codex", "description": params.get("reason") }));
        let seq = ev.get("seq").and_then(|s| s.as_u64()).unwrap_or(0);
        // of several requests at once the first is told of
        if self.pending.lock().unwrap().is_empty() {
            let rests = self.status() == Status::Idle;
            self.codex.lock().unwrap().asked_at_rest = rests;
            // (a bot's worker: its bot hears of it, as of one on Claude Code)
            crate::bots::waiting(self, &tool, &input);
            crate::voicecall::codex_waits(self, question.then(|| input.get("questions")).flatten());
        }
        let (input, cut) = record.unwrap_or((input, false));
        self.pending.lock().unwrap().insert(rid_key.clone(), Pending { request_id: rid_key, tool_name: tool, input, seq, kind: kind.into(), cut, rpc_id: Some(rid), turn: self.asked_by(&params), ..Default::default() });
        self.set_status(Status::Waiting);
    }
}

fn base64_decode(s: &str) -> Result<Vec<u8>> {
    // no dependency: the standard alphabet, padding allowed
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if c == b'=' || c == b'\n' || c == b'\r' { continue }
        let v = T.iter().position(|&t| t == c).ok_or_else(|| anyhow!(said!("not base64")))? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((buf >> bits) as u8); buf &= (1 << bits) - 1; }
    }
    Ok(out)
}

/// app-server `account/rateLimits/updated` → `rate_limit_info` in the Claude Code format: windows by duration (300 min →
/// five_hour, 10080 → seven_day, otherwise `w<min>`), utilization 0–1, status allowed / allowed_warning (≥ 80 %) /
/// rejected (≥ 100 %); app-server fields in camelCase (usedPercent, windowDurationMins, resetsAt) and snake_case — both
/// are read
pub fn codex_rate_limit_info(params: &Value) -> Option<Value> {
    let rl = params.get("rateLimits").or_else(|| params.get("rate_limits")).or_else(|| params.get("rateLimit")).unwrap_or(params);
    let obj = rl.as_object()?;
    let num = |w: &Value, keys: &[&str]| keys.iter().find_map(|k| w.get(*k).and_then(|v| v.as_f64()));
    let mut windows = serde_json::Map::new();
    let mut top: Option<(f64, String, Option<u64>)> = None;
    for key in ["primary", "secondary", "primary_window", "secondary_window"] {
        let Some(w) = obj.get(key).filter(|w| w.is_object()) else { continue };
        let Some(used) = num(w, &["usedPercent", "used_percent"]) else { continue };
        let mins = num(w, &["windowDurationMins", "windowMinutes", "window_duration_mins", "window_minutes"]).map(|m| m as u64).or_else(|| num(w, &["limit_window_seconds"]).map(|s| (s / 60.0) as u64));
        let resets = num(w, &["resetsAt", "resets_at", "reset_at"]).map(|r| if r > 10_000_000_000.0 { (r / 1000.0) as u64 } else { r as u64 });
        let id = match mins { Some(300) => "five_hour".to_string(), Some(10080) => "seven_day".to_string(), Some(m) => format!("w{m}"), None => key.trim_end_matches("_window").to_string() };
        let util = (used / 100.0).max(0.0);
        if top.as_ref().map(|t| util > t.0).unwrap_or(true) { top = Some((util, id.clone(), resets)); }
        windows.insert(id, json!({ "utilization": util, "resetsAt": resets, "windowMins": mins }));
    }
    let (util, id, resets) = top?;
    let status = if util >= 1.0 { "rejected" } else if util >= 0.8 { "allowed_warning" } else { "allowed" };
    Some(json!({ "status": status, "utilization": util, "rateLimitType": id, "resetsAt": resets, "unifiedWindows": windows, "planType": rl.get("planType").or_else(|| rl.get("plan_type")) }))
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod turns;

#[cfg(test)]
mod tests {
    #[test]
    fn limit_mark_takes_window_and_reset_from_the_last_report() {
        let rate = serde_json::json!({ "status": "allowed_warning", "utilization": 0.99, "rateLimitType": "five_hour", "resetsAt": 1_793_013_548u64 });
        let m = super::limit_mark_from_rate(Some(&rate), "You’ve hit your usage limit. Try again at 11:19 AM.", 1_793_003_122);
        assert_eq!(m["window"], "five_hour");
        assert_eq!(m["resets_at"], "2026-10-26T11:19:08Z");
        assert_eq!(m["source"], "result");
        // a report from an earlier window: its reset time is in the past and is not taken
        let late = super::limit_mark_from_rate(Some(&rate), "usage limit", 1_793_100_000);
        assert!(late["resets_at"].is_null() && late["window"] == "five_hour");
        // no report at all (the limit hit on the first turn)
        let none = super::limit_mark_from_rate(None, "usage limit", 1_793_003_122);
        assert!(none["window"].is_null() && none["resets_at"].is_null() && none["text"] == "usage limit");
    }

    #[test]
    fn codex_rate_limits_normalize_to_claude_shape() {
        let p = serde_json::json!({ "rateLimits": { "primary": { "usedPercent": 83, "windowDurationMins": 300, "resetsAt": 1792070000 }, "secondary": { "usedPercent": 12, "windowDurationMins": 10080, "resetsAt": 1792500000 }, "planType": "plus" } });
        let i = super::codex_rate_limit_info(&p).unwrap();
        assert_eq!(i["status"], "allowed_warning"); assert_eq!(i["rateLimitType"], "five_hour"); assert_eq!(i["resetsAt"], 1792070000);
        assert_eq!(i["unifiedWindows"]["seven_day"]["utilization"], 0.12); assert_eq!(i["planType"], "plus");
        let full = serde_json::json!({ "rate_limits": { "primary_window": { "used_percent": 100, "limit_window_seconds": 18000, "reset_at": 1792070000 } } });
        assert_eq!(super::codex_rate_limit_info(&full).unwrap()["status"], "rejected");
        assert!(super::codex_rate_limit_info(&serde_json::json!({ "rateLimits": {} })).is_none());
    }
    use super::*;
    #[test]
    fn maps_items_to_tool_calls_and_outputs() {
        let cmd = json!({ "type": "commandExecution", "id": "i1", "command": "ls -la", "cwd": "/home/coder", "status": "completed", "exitCode": 0, "aggregatedOutput": "total 0" });
        let (name, input) = tool_call(&cmd).unwrap();
        assert_eq!(name, "Bash");
        assert_eq!(input["command"], "ls -la");
        assert_eq!(tool_output(&cmd), ("total 0".to_string(), false));
        let failed = json!({ "type": "commandExecution", "command": "x", "status": "failed", "exitCode": 1, "aggregatedOutput": "" });
        assert_eq!(tool_output(&failed), ("(exit code 1)".to_string(), true));
        let fc = json!({ "type": "fileChange", "id": "i2", "status": "completed", "changes": [{ "path": "/a.txt", "diff": "+hello" }] });
        assert_eq!(tool_call(&fc).unwrap().0, "Edit");
        assert_eq!(tool_output(&fc).0, "+hello");
        assert!(tool_call(&json!({ "type": "agentMessage" })).is_none());
    }

    #[test]
    fn tui_args_resume_gate_and_bypass() {
        let mut m = crate::session::Meta { id: "s1".into(), agent: "codex".into(), cwd: "/w".into(), title: "t".into(), label: None, limit_hit: None, created_at: 0, provider_session_id: Some("thread-1".into()), model: None, permission_mode: Some("plan".into()), account: None, env: Default::default(), unset: vec![], imported: false, transcript: None, synced_lines: None, usage_base: None, effort: None, import_v: None, max_thinking_tokens: None, service_tier: None, fast_off: None, cache_ttl: None, allowed_tools: Vec::new(), disallowed_tools: Vec::new(), resume_at: None, context_window: None, own_run: None, journal_rev: 0, bot: None, origin: None, asleep: false, queue_paused: false, engine: None };
        let env = parse_env_sh("export OPENAI_BASE_URL='http://llm.gate/v1'\n");
        let a = tui_args(&m, gate_config(&env).as_ref(), Some("gpt-5-codex"), false).join(" ");
        assert!(a.starts_with("codex -c model_provider=\"cloudos\" -c model_providers.cloudos.base_url=\"http://llm.gate/v1\""), "{a}");
        assert!(a.ends_with(" -c approval_policy=\"untrusted\" resume thread-1 -m gpt-5-codex -s read-only"), "{a}");
        for (mode, end) in [("untrusted", " -c approval_policy=\"untrusted\" resume thread-1 -s workspace-write"), ("on-request", "codex resume thread-1 -a on-request -s workspace-write"), ("never", "codex resume thread-1 -a never -s danger-full-access")] {
            m.permission_mode = Some(mode.into());
            let t = tui_args(&m, None, None, false).join(" ");
            assert!(t.ends_with(end), "{mode}: {t}");
        }
        m.provider_session_id = None;
        let b = tui_args(&m, None, None, true);
        assert_eq!(b, vec!["codex", "--dangerously-bypass-approvals-and-sandbox"]);
        // context window: from the catalog (meta) or by model family; thread_config puts it next to the gate provider
        let c = tui_args(&m, None, Some("gpt-6-astra"), true).join(" ");
        assert!(c.contains("-c model_context_window=1050000 -m gpt-6-astra"), "{c}");
        m.context_window = Some(900_000);
        let d = tui_args(&m, None, Some("gpt-6-astra"), true).join(" ");
        assert!(d.contains("-c model_context_window=900000"), "{d}");
        assert_eq!(default_context_window("gpt-6.1-sol"), Some(1_050_000)); assert_eq!(default_context_window("claude-opus-5-5"), None);
        let cfg = thread_config(gate_config(&env).as_ref(), Some(1_050_000)).unwrap();
        assert_eq!(cfg["model_context_window"], 1_050_000); assert_eq!(cfg["model_provider"], "cloudos");
        assert_eq!(thread_config(None, Some(1_050_000)).unwrap(), serde_json::json!({ "model_context_window": 1_050_000 }));
        assert!(thread_config(None, None).is_none()); assert!(thread_config(None, Some(1000)).is_none(), "a suspiciously small window is not passed on");
        let t = crate::session::claude_transcript("/home/coder/.claude", "/home/coder/my.app", "abc");
        assert_eq!(t.to_string_lossy(), "/home/coder/.claude/projects/-home-coder-my-app/abc.jsonl");
    }

    #[test]
    fn effort_allowed_follows_the_model_catalog() {
        let models = vec![json!({ "value": "gpt-6-astra", "efforts": ["low", "medium", "high", "xhigh", "max", "ultra"], "default": true }), json!({ "value": "gpt-6-luna", "efforts": ["low", "medium", "high", "xhigh", "max"] }), json!({ "value": "custom" })];
        assert!(effort_allowed(&models, Some("gpt-6-astra"), "ultra"));
        assert!(!effort_allowed(&models, Some("gpt-6-luna"), "ultra"), "Luna has no ultra");
        assert!(effort_allowed(&models, Some("gpt-6-luna"), "max"));
        assert!(effort_allowed(&models, None, "ultra"), "without a model — the default of the catalog (Astra)");
        assert!(effort_allowed(&models, Some("custom"), "whatever"), "without a list of levels it is taken on trust");
        assert!(effort_allowed(&[], Some("gpt-6-luna"), "ultra"), "without a catalog it is taken on trust");
        assert!(effort_allowed(&models, Some("unknown-model"), "high"), "a model that is not in the catalog is taken on trust");
    }

    #[test]
    fn approval_mapping_and_env() {
        assert_eq!(sandbox_policy("danger-full-access"), serde_json::json!({ "type": "dangerFullAccess" }));
        assert_eq!(sandbox_policy("read-only")["type"], "readOnly"); assert_eq!(sandbox_policy("workspace-write")["type"], "workspaceWrite");
        assert_eq!(approval(None), ("on-request", "workspace-write"));
        assert_eq!(approval(Some("bypassPermissions")), ("never", "danger-full-access"));
        assert_eq!(approval(Some("plan")), ("untrusted", "read-only"));
        assert_eq!(approval(Some("untrusted")), ("untrusted", "workspace-write"));
        let env = parse_env_sh("# comment\nexport OPENAI_BASE_URL='http://llm.gate/v1'\nexport OPENAI_API_KEY=\"k1\"\nexport X=plain\n");
        assert_eq!(env.get("OPENAI_BASE_URL").map(String::as_str), Some("http://llm.gate/v1"));
        assert_eq!(env.get("OPENAI_API_KEY").map(String::as_str), Some("k1"));
        assert_eq!(env.get("X").map(String::as_str), Some("plain"));
        let cfg = gate_config(&env).unwrap();
        assert_eq!(cfg["model_provider"], "cloudos");
        assert_eq!(cfg["model_providers"]["cloudos"]["base_url"], "http://llm.gate/v1");
        let mut with_home = env.clone(); with_home.insert("CODEX_HOME".into(), "/x".into());
        assert!(gate_config(&with_home).is_none());
        assert!(gate_config(&HashMap::new()).is_none());
        let ids: Vec<String> = ["devin/gpt-5-3-codex", "kimi-k3", "gpt-oss-120b-medium", "devin/gpt-6-astra"].iter().map(|s| s.to_string()).collect();
        assert_eq!(rank_models(&ids).as_deref(), Some("gpt-oss-120b-medium"));
        let ids2: Vec<String> = ["gpt-5.1", "gpt-5-codex", "claude-x"].iter().map(|s| s.to_string()).collect();
        assert_eq!(rank_models(&ids2).as_deref(), Some("gpt-5-codex"));
        assert_eq!(rank_models(&["claude-x".to_string()]), None);
    }

    #[test]
    fn base64_roundtrip() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGk").unwrap(), b"hi");
        assert!(base64_decode("!!").is_err());
    }
}
