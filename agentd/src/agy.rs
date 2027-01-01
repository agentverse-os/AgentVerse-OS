//! Antigravity CLI (`agy`) — our own adapter on top of the headless stream-json mode (path 2). The `agy --input-format
//! stream-json --output-format stream-json --print=` process lives between turns: every turn is one
//! `{"event":"user","message":{"content":"…"}}` line, the answer is `init` (conversation id, model, tools), `step_update`
//! (text as it streams, tools with parameters and output, usage) and `result` (turn outcome, `denied_actions`). The protocol
//! has no interrupt — only stopping the process; resume is `--conversation <id>` (the conversation is native, agy remembers
//! it itself). Changing the model, effort or mode on a live session restarts the process at the next message.
use crate::session::{now_ms, Session, Status};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// agy effort levels (`--effort`); they work the same with gate models
/// (gemini-api://…).
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// Context window when the gate catalog does not know it (agy itself assumes 1M
/// for Gemini).
pub const DEFAULT_WINDOW: u64 = 1_000_000;

#[derive(Default)]
pub struct AgyState {
    pub conversation_id: Option<String>,
    pub in_turn: bool,
    /// Text of the current answer (flushed to the journal on a tool call and at the end of
    /// the answer)
    pub text: String,
    /// Whole text of the turn — for the result
    pub turn_text: String,
    pub turn_started_ms: u64,
    /// Active tools of the turn: step_index → (card id, name)
    pub tools: HashMap<u64, (String, String)>,
    /// Tools of the turn that finished without output (card ids): if the result lists `denied_actions`, these are the
    /// declined ones
    pub silent: Vec<String>,
    /// Prompt tokens of the last step — context usage
    pub last_input_tokens: u64,
    pub out_tokens: u64,
    /// Arguments the process was spawned with: if they differ from the current ones (model/effort/mode) — restart at the
    /// next message
    pub spawned_args: Vec<String>,
    pub init_tools: Vec<String>,
    pub model: Option<String>,
    /// Native mode (Google account): no gate; models come from `agy models` under the process
    /// HOME
    pub native: bool,
    pub native_models: Vec<(String, String)>,
    /// Text of the current prompt and whether it was already re-sent once after a "no capacity" answer
    pub last_text: String,
    pub retried: bool,
    /// How many times a quota back within minutes (`Failure::Brief`) has refused this turn — counted apart from the retry of a
    /// busy model: a turn may meet both, and the one must not use up the other's
    pub brief_refusals: u8,
    /// Retry generation: a pending retry is dropped when the turn was closed (stop, interrupt) meanwhile
    pub retry_gen: u64,
    /// The home a start left the conversation of another account's home for (`agy_resume_conversation`), until agy has begun a new one there
    /// (`init`): the note about it is given once per move, not at every start of a process that failed
    pub moved_note: Option<String>,
}

/// A quota that comes back within this many seconds is not the account's limit but a brief one — Google's per-minute limit
/// ("Your quota will reset after 0s."), the gate's short cooldown: the turn is retried once it is back instead of moving the
/// conversation. Five minutes is where the gate itself stops waiting for an Antigravity credential and treats it as exhausted.
pub const BRIEF_LIMIT_SECS: u64 = 300;
/// The window a seconds-long quota is counted over, a minute. An answer that names a reset "0s" or a few seconds away is
/// asked again when it says, and — refused once more — again after this long: a refusal five seconds later may still be the
/// same minute's. Refused then too, the account is blocked for at least this long. The reset the answer names would be past
/// before the core's poller (every 10 s) looks, and a mark whose reset has passed is dropped at once (session.rs `info`):
/// nothing would be blocked or moved, however often the account refuses, while the journal says the core will switch.
pub const BRIEF_BLOCK_SECS: u64 = 60;

/// The pause before a turn refused by a short quota is sent again, by how many times it has been refused (`secs` — the
/// reset the answer names); None — no more retries, the account is out for now. Once when the answer says the quota is
/// back. A seconds-long quota once more, a whole minute later: only an account that still refuses then is left — the move
/// costs agy its own conversation, too much for a limit that passes by itself within the minute.
pub fn brief_wait(refusals: u8, secs: u64) -> Option<u64> {
    match refusals {
        1 => Some((secs + 2).max(5)),
        2 if secs < BRIEF_BLOCK_SECS => Some((secs + 2).max(BRIEF_BLOCK_SECS)),
        _ => None,
    }
}
/// The file in the session directory that names the home the agy conversation lives under (written at `init`)
pub const HOME_MARK: &str = "agy-home";

/// What a failed agy turn ran into.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Google has no capacity for the model right now (503 / UNAVAILABLE / overloaded): one retry after 20 s
    Capacity,
    /// A quota back within `BRIEF_LIMIT_SECS`, in this many seconds: the account is fine — one retry once it is back
    Brief(u64),
    /// The account's limit, with the reset time (epoch seconds) when the text names it: the conversation is marked (`limit_hit`)
    /// and the core moves it to the next pool account
    Limit(Option<u64>),
    Other,
}

/// The error of a failed turn, sorted. A model without capacity is never the account's limit, whatever status it came with; a
/// limit whose reset is at most `BRIEF_LIMIT_SECS` away is brief; the weaker signs of a busy model (503, UNAVAILABLE, "try again
/// later") count only when the text is not about a limit.
pub fn failure(err: &str, now: u64) -> Failure {
    if crate::session::is_capacity_text(err) { return Failure::Capacity }
    if crate::session::is_limit_text(err) {
        return match limit_reset(err, now) { Some(t) if t <= now + BRIEF_LIMIT_SECS => Failure::Brief(t.saturating_sub(now)), t => Failure::Limit(t) };
    }
    if is_capacity_error(err) { Failure::Capacity } else { Failure::Other }
}

/// When the limit named in an error comes back, epoch seconds — the forms Google's and the gate's answers carry, read as the LLM proxy
/// behind the gate reads them: `quotaResetTimeStamp` (RFC 3339), "Your quota will reset after 1h43m56s." (a Go duration),
/// `reset_seconds` of the gate's own cooldown, `quotaResetDelay` / `retryDelay` ("0.479417207s").
pub fn limit_reset(err: &str, now: u64) -> Option<u64> {
    let l = err.to_ascii_lowercase();
    // the value after a JSON key: past the closing quote, the colon, spaces and an opening quote
    let after = |key: &str| -> Option<&str> { let i = l.find(key)? + key.len(); Some(err[i..].trim_start_matches(|c: char| c == '"' || c == ':' || c == '\\' || c.is_whitespace())) };
    if let Some(t) = after("quotaresettimestamp").and_then(|v| crate::session::epoch_of_rfc3339(v.get(..v.find(['"', '\\', ',', '}']).unwrap_or(v.len()))?)) { return Some(t) }
    if let Some(d) = l.find("reset after").and_then(|i| go_duration(err[i + "reset after".len()..].trim_start())) { return Some(now + d) }
    if let Some(s) = after("reset_seconds").and_then(|v| v.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok()) { return Some(now + s) }
    for key in ["quotaresetdelay", "retrydelay"] { if let Some(d) = after(key).and_then(go_duration) { return Some(now + d) } }
    None
}

/// The leading Go duration of `s` ("1h43m56s", "0s", "479.417207ms", "2m"), rounded up to whole seconds; None if `s` does not start with one.
pub fn go_duration(s: &str) -> Option<u64> {
    let mut rest = s;
    let mut total = 0f64;
    let mut parts = 0;
    loop {
        let n = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        if n == 0 { break }
        let Ok(v) = rest[..n].parse::<f64>() else { break };
        let unit = &rest[n..];
        let (mult, len) = if unit.starts_with("ms") { (0.001, 2) } else if unit.starts_with("us") { (0.000_001, 2) } else if unit.starts_with("µs") { (0.000_001, "µs".len()) } else if unit.starts_with("ns") { (0.000_000_001, 2) }
            else if unit.starts_with('h') { (3600.0, 1) } else if unit.starts_with('m') { (60.0, 1) } else if unit.starts_with('s') { (1.0, 1) } else { break };
        total += v * mult; parts += 1; rest = &unit[len..];
    }
    if parts == 0 { None } else { Some(total.ceil() as u64) }
}

/// The home agy keeps a conversation under (`.gemini/antigravity-cli/conversations`, left out of an account's archive): the
/// session's `HOME` — an Antigravity account's directory — or agentd's own (the gate).
pub fn conversation_home(meta: &crate::session::Meta) -> String {
    meta.env.get("HOME").cloned().unwrap_or_else(|| std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into()))
}

/// Rules in Claude Code's syntax, translated for agy and joined without repeats (what agy has no word for is left out)
fn agy_rules(lists: &[&Vec<String>]) -> Vec<String> {
    let mut out = Vec::new();
    for l in lists { for r in l.iter() { if let Some(x) = claude_rule_to_agy(r) { if !out.contains(&x) { out.push(x); } } } }
    out
}

/// The workspace's own rules — the user scope and the project scope of `cwd` (perms.rs) — as agy's permissions under `home`:
/// what a terminal with agy starts with. agy reads its settings at start only, and `sync_rules` keeps there what the conversation
/// that last started headless under this home was given (a schedule agent's allow list among them) — here those are taken out:
/// they were that conversation's, not the terminal's.
pub fn sync_workspace_rules(home: &str, cwd: &str) {
    let (ua, ud) = crate::perms::rules_of("user", "");
    let (pa, pd) = crate::perms::rules_of("project", cwd);
    if let Err(e) = sync_rules(home, &agy_rules(&[&ua, &pa]), &agy_rules(&[&ud, &pd])) { tracing::warn!("agy permissions for the terminal were not written: {e}"); }
}

/// `agy models` under the home directory `home` (Google account): (id, name) pairs; empty without a
/// sign-in.
pub async fn native_models(home: Option<&str>) -> Vec<(String, String)> {
    let mut cmd = tokio::process::Command::new("bash");
    let script = match home { Some(h) => format!("HOME={} exec timeout 60 agy models", shell_quote(h)), None => "exec timeout 60 agy models".to_string() };
    cmd.args(["-lc", &script]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let out = match tokio::time::timeout(std::time::Duration::from_secs(70), cmd.output()).await { Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).to_string(), _ => String::new() };
    parse_models(&out)
}
/// Whether an account has the model: its own list (`agy models` under its home) names the id. An empty list — the account could
/// not be asked — settles nothing, and the model stays.
pub fn account_has_model(native: &[(String, String)], model: &str) -> bool { native.is_empty() || native.iter().any(|(id, _)| id == model) }
pub fn parse_models(out: &str) -> Vec<(String, String)> {
    out.lines().filter_map(|l| { let mut it = l.split('\t'); let id = it.next()?.trim(); let name = it.next()?.trim(); if id.is_empty() || name.is_empty() || id.contains(' ') { None } else { Some((id.to_string(), name.to_string())) } }).collect()
}
fn shell_quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

/// Permission mode flags (our modes → `--mode` / `--dangerously-skip-permissions`): "ask" (default) has no flags:
/// headless agy edits inside the workspace on its own and declines commands without a rule (it cannot ask).
pub fn mode_flags(mode: Option<&str>) -> Vec<String> {
    let norm = mode.unwrap_or("default").chars().filter(|c| *c != '_' && *c != '-').collect::<String>().to_ascii_lowercase();
    match norm.as_str() {
        "auto" | "yolo" | "bypasspermissions" | "dontask" | "never" => vec!["--dangerously-skip-permissions".into()],
        "acceptedits" | "autoedit" => vec!["--mode".into(), "accept-edits".into()],
        "plan" => vec!["--mode".into(), "plan".into()],
        _ => Vec::new(),
    }
}

/// Modes for the composer (caps.mode_options): ids are ours, descriptions say what agy
/// does with them.
pub fn mode_options() -> Value {
    json!([
        { "id": "default", "name": t!("Ask"), "description": t!("file edits in the workspace go without asking; headless agy declines commands (it cannot ask) — allow them with a rule (of the workspace, of the agent, or by the button “Allow and retry”) or choose “auto”") },
        { "id": "acceptEdits", "name": t!("Accept file edits"), "description": t!("accept-edits mode: edits without asking, commands only by the rules") },
        { "id": "plan", "name": t!("Plan"), "description": t!("only reading and a plan, no edits and no commands") },
        { "id": "auto", "name": t!("Auto"), "description": t!("all tools without asking (--dangerously-skip-permissions)") },
    ])
}

/// agy process arguments for a session: model (through the gate — gemini-api://<id>), effort, mode, conversation
/// resume.
pub fn args(model: Option<&str>, effort: Option<&str>, mode: Option<&str>, gate: bool, conversation: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec!["agy".into(), "--input-format".into(), "stream-json".into(), "--output-format".into(), "stream-json".into(), "--print=".into(), "--print-timeout".into(), "0".into()];
    if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) { a.push("--model".into()); a.push(crate::acp::antigravity_model(m, gate)); }
    if let Some(e) = effort.map(str::trim).filter(|e| EFFORTS.contains(e)) { a.push("--effort".into()); a.push(e.to_string()); }
    a.extend(mode_flags(mode));
    if let Some(c) = conversation.filter(|c| !c.is_empty()) { a.push("--conversation".into()); a.push(c.to_string()); }
    a
}

/// agy tool name → card name (as in Claude Code: Bash/Read/Write/Edit/…) and input parameters in the familiar fields.
pub fn tool_card(name: &str, params: &Value) -> (String, Value) {
    let p = |k: &str| params.get(k).cloned().unwrap_or(Value::Null);
    let mut input = if params.is_object() { params.clone() } else { json!({}) };
    let card = match name {
        "run_command" => { if let Some(c) = p("CommandLine").as_str() { input["command"] = json!(c); } if let Some(c) = p("Cwd").as_str() { input["cwd"] = json!(c); } "Bash" }
        "view_file" | "view_file_outline" | "view_code_item" | "view_content_chunk" => { if let Some(f) = p("AbsolutePath").as_str() { input["file_path"] = json!(f); } "Read" }
        "write_to_file" => { if let Some(f) = p("TargetFile").as_str() { input["file_path"] = json!(f); } if let Some(c) = p("CodeContent").as_str() { input["content"] = json!(c); } "Write" }
        "replace_file_content" | "multi_replace_file_content" => { if let Some(f) = p("TargetFile").as_str() { input["file_path"] = json!(f); } if let Some(o) = p("TargetContent").as_str() { input["old_string"] = json!(o); } if let Some(n) = p("ReplacementContent").as_str() { input["new_string"] = json!(n); } "Edit" }
        "list_dir" => { if let Some(d) = p("DirectoryPath").as_str() { input["path"] = json!(d); } "LS" }
        "grep_search" => { if let Some(q) = p("Query").as_str() { input["pattern"] = json!(q); } "Grep" }
        "find_by_name" => { if let Some(q) = p("Pattern").as_str() { input["pattern"] = json!(q); } "Glob" }
        "search_web" => "WebSearch",
        "read_url_content" => { if let Some(u) = p("Url").as_str() { input["url"] = json!(u); } "WebFetch" }
        "ask_question" | "ask_permission" | "ask_custom_permission" => "AskUserQuestion",
        n if n.starts_with("browser_") => "Browser",
        n if n.starts_with("subagent") || n == "run_subagent" || n == "spawn_subagent" => "Agent",
        _ => name,
    };
    (card.to_string(), input)
}

/// Prompt text from content blocks (headless agy accepts text only; images and files go as a path/note).
pub fn prompt_text(content: &Value) -> String {
    let mut out = String::new();
    for b in content.as_array().cloned().unwrap_or_default() {
        match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => { if let Some(t) = b.get("text").and_then(|t| t.as_str()) { if !out.is_empty() { out.push('\n'); } out.push_str(t); } }
            Some("image") => { if !out.is_empty() { out.push('\n'); } out.push_str("[an image is attached, but headless agy takes text only]"); }
            Some("file") | Some("document") => { if let Some(p) = b.get("path").or(b.get("name")).and_then(|t| t.as_str()) { if !out.is_empty() { out.push('\n'); } out.push_str(&format!("@{p}")); } }
            _ => {}
        }
    }
    out
}

/// The declined tools of `result.denied_actions`, one name each: "RunCommand (command)".
pub fn denied_names(denied: &Value) -> Vec<String> {
    denied.as_array().map(|list| list.iter().map(|d| {
        let action = d.get("action").and_then(|a| a.as_str()).unwrap_or("");
        let name = d.get("display_name").and_then(|a| a.as_str()).unwrap_or("");
        if name.is_empty() && action.is_empty() { t!("action").to_string() } else if name.is_empty() { action.to_string() } else if action.is_empty() { name.to_string() } else { format!("{name} ({action})") }
    }).collect()).unwrap_or_default()
}

/// Note about declined tools from `result.denied_actions`.
pub fn denied_note(denied: &Value) -> Option<String> {
    let what = denied_names(denied);
    if what.is_empty() { return None }
    Some(t!("Antigravity declined: {} — in headless mode agy cannot ask for permission. Allow the action with a rule (the button “Allow and retry” on the card, the rules of the workspace or of the agent), or switch the chat to the mode “auto” (all tools) and send the message again.", what.join(", ")))
}

/// Claude Code tool rule → agy permission rule: `Bash(npm test:*)` → `command(npm test)`, `Bash(git status)` →
/// `command(regex:^git status$)`, `Bash` → `command(*)`, `Read`/`Read(p)` → `read_file(*|p)`,
/// `Edit`/`Write`/`MultiEdit`/`NotebookEdit` → `write_file(…)`, `WebFetch(domain:x)` → `read_url(x)`, `mcp__s__t` → `mcp(s/t)`,
/// `mcp__s` → `mcp(s/*)`; anything else (WebSearch, Agent, Glob…) has no agy counterpart.
pub fn claude_rule_to_agy(rule: &str) -> Option<String> {
    let rule = rule.trim();
    let (tool, arg) = match rule.find('(') { Some(i) if rule.ends_with(')') => (&rule[..i], Some(rule[i + 1..rule.len() - 1].trim())), _ => (rule, None) };
    let path_rule = |kind: &str| Some(match arg { Some(a) if !a.is_empty() => format!("{kind}({a})"), _ => format!("{kind}(*)") });
    match tool {
        "Bash" => Some(match arg {
            None | Some("") | Some("*") => "command(*)".to_string(),
            Some(a) if a.ends_with(":*") => format!("command({})", a[..a.len() - 2].trim()),
            Some(a) if a.ends_with('*') => format!("command({})", a[..a.len() - 1].trim()),
            Some(a) => format!("command(regex:^{}$)", regex_escape(a)),
        }),
        "Read" => path_rule("read_file"),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => path_rule("write_file"),
        "WebFetch" => Some(match arg { Some(a) if !a.is_empty() && a != "*" => format!("read_url({})", a.trim_start_matches("domain:").trim()), _ => "read_url(*)".to_string() }),
        t if t.starts_with("mcp__") => {
            let mut parts = t.trim_start_matches("mcp__").splitn(2, "__");
            let server = parts.next().unwrap_or("").trim();
            if server.is_empty() { return None }
            Some(match parts.next().filter(|x| !x.trim().is_empty()) { Some(tool) => format!("mcp({server}/{tool})"), None => format!("mcp({server}/*)") })
        }
        _ => None,
    }
}
fn regex_escape(s: &str) -> String { let mut o = String::new(); for c in s.chars() { if "\\.+*?()[]{}|^$".contains(c) { o.push('\\'); } o.push(c); } o }

/// Our rules into agy's `permissions.allow`/`deny` of `<home>/.gemini/antigravity-cli/settings.json`: the rules written last
/// time (remembered in `<home>/.cloudos/agy-rules.json`) are removed first, the owner's own rules stay. Returns whether the
/// file changed.
pub fn sync_rules(home: &str, allow: &[String], deny: &[String]) -> std::io::Result<bool> {
    // the settings file and the marker are read, changed and written back: a headless start and a terminal's may come
    // together under one home, and the one's lists must not land beside the other's marker
    static ONE_WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE_WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = format!("{home}/.gemini/antigravity-cli");
    std::fs::create_dir_all(&dir)?;
    let path = format!("{dir}/settings.json");
    let marker = format!("{home}/.cloudos/agy-rules.json");
    let mut st: Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
    if !st.is_object() { st = json!({}); }
    let prev: Value = std::fs::read(&marker).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
    let list = |v: &Value, k: &str| -> Vec<String> { v.get(k).and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    let mut changed = false;
    for (key, ours) in [("allow", allow), ("deny", deny)] {
        let before = list(st.get("permissions").unwrap_or(&Value::Null), key);
        let old_ours = list(&prev, key);
        let mut cur: Vec<String> = before.iter().filter(|r| !old_ours.contains(r)).cloned().collect();
        for r in ours { if !cur.contains(r) { cur.push(r.clone()); } }
        if cur != before {
            changed = true;
            if !st.get("permissions").map(|p| p.is_object()).unwrap_or(false) { st["permissions"] = json!({}); }
            if cur.is_empty() { st["permissions"].as_object_mut().unwrap().remove(key); } else { st["permissions"][key] = json!(cur); }
        }
    }
    if st.get("permissions").map(|p| p.as_object().map(|o| o.is_empty()).unwrap_or(false)).unwrap_or(false) { st.as_object_mut().unwrap().remove("permissions"); }
    if changed { std::fs::write(&path, serde_json::to_vec_pretty(&st).unwrap_or_default())?; }
    let _ = std::fs::create_dir_all(format!("{home}/.cloudos"));
    std::fs::write(&marker, serde_json::to_vec_pretty(&json!({ "allow": allow, "deny": deny })).unwrap_or_default())?;
    Ok(changed)
}

/// Google answered that there is no capacity for the model right now (503 / UNAVAILABLE / overloaded) — a temporary
/// condition worth one retry. A text about a limit is sorted by `failure` first.
pub fn is_capacity_error(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    l.contains("no capacity") || l.contains("503") || l.contains("unavailable") || l.contains("overloaded") || l.contains("try again later")
}

/// Claude Code rule for a declined agy tool call (card name and input): the "allow and retry" button. Commands get a
/// one- or two-word prefix (`git`, `npm`, `cargo`… take the subcommand too), files their path, MCP tools `mcp__s__t`.
pub fn rule_for_tool(card: &str, input: &Value) -> Option<String> {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    match card {
        "Bash" => {
            let cmd = s("command")?;
            let words: Vec<&str> = cmd.split_whitespace().collect();
            let first = *words.first()?;
            let two = matches!(first, "git" | "npm" | "npx" | "pnpm" | "yarn" | "cargo" | "docker" | "kubectl" | "go" | "make" | "python" | "python3" | "pip" | "pip3" | "uv" | "gh" | "incus" | "systemctl");
            let prefix = if two && words.len() > 1 && !words[1].starts_with('-') { format!("{first} {}", words[1]) } else { first.to_string() };
            Some(format!("Bash({prefix}:*)"))
        }
        "Read" => Some(match s("file_path") { Some(p) => format!("Read({p})"), None => "Read".to_string() }),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => Some(match s("file_path") { Some(p) => format!("Edit({p})"), None => "Edit".to_string() }),
        "WebFetch" => Some(match s("url").and_then(|u| u.split("//").nth(1).map(|h| h.split('/').next().unwrap_or("").to_string())).filter(|h| !h.is_empty()) { Some(h) => format!("WebFetch(domain:{h})"), None => "WebFetch".to_string() }),
        t if t.starts_with("mcp__") => Some(t.to_string()),
        _ => None,
    }
}

impl Session {
    /// Does the process need a restart with new arguments (model/effort/mode changed on a live
    /// session).
    pub(crate) fn agy_restart_needed(&self, gate: bool) -> bool {
        let meta = self.meta.lock().unwrap().clone();
        let st = self.agy.lock().unwrap();
        if st.spawned_args.is_empty() { return false }
        let conv = st.conversation_id.clone().or(meta.provider_session_id.clone());
        let want = args(meta.model.as_deref(), meta.effort.as_deref(), meta.permission_mode.as_deref(), gate, conv.as_deref());
        strip_conversation(&want) != strip_conversation(&st.spawned_args)
    }

    pub(crate) async fn agy_prompt(self: &Arc<Self>, content: &Value) -> Result<()> {
        let text = prompt_text(content);
        if text.trim().is_empty() { bail!(said!("the message is empty")); }
        { let mut st = self.agy.lock().unwrap(); if st.in_turn { bail!(said!("the turn is still going on — wait for the answer or stop it")); } st.in_turn = true; st.turn_started_ms = now_ms(); st.turn_text.clear(); st.text.clear(); st.tools.clear(); st.silent.clear(); st.retried = false; st.brief_refusals = 0; }
        // a bot's chat whose engine session has not been given its start text: in front of it all, this once — a retry
        // (`last_text`) goes with the message alone, and the retelling when it carries one (bots.rs `preamble_for`)
        self.agy.lock().unwrap().last_text = text.clone();
        let preamble = crate::bots::preamble_for(self);
        let sent = match &preamble { Some(p) => crate::bots::with_preamble(&p.text, &text), None => text };
        // a write that did not go opens no turn: the mark would stay up with nothing to take it down, and every message after
        // would wait in the queue for a result that never comes
        if let Err(e) = self.write(&json!({ "event": "user", "message": { "content": sent } })).await { self.agy.lock().unwrap().in_turn = false; return Err(e) }
        if let Some(p) = &preamble { crate::bots::preamble_taken(self, p); }
        Ok(())
    }

    /// The conversation to resume with `--conversation`, or None when it stays behind: agy keeps a conversation under the home it
    /// ran in, and an Antigravity account is a home of its own, so after a change of account — by hand, or by the pool on a limit —
    /// the id names nothing under the new home. agy then starts a new conversation there, and from its `init` on the history is
    /// owed to it (retell.rs) — not from here: a start that fails there, and one back under the first home, finds the conversation
    /// whole. The home a conversation lives under is written at `init` (`HOME_MARK`); without the mark (a conversation that has not
    /// run since) the id is passed as before.
    pub(crate) fn agy_resume_conversation(&self, meta: &crate::session::Meta) -> Option<String> {
        let conv = meta.provider_session_id.clone()?;
        let home = conversation_home(meta);
        let Some(was) = self.agy_home_mark().filter(|w| *w != home) else { return Some(conv) };
        let first = { let mut st = self.agy.lock().unwrap(); if st.moved_note.as_deref() == Some(home.as_str()) { false } else { st.moved_note = Some(home.clone()); true } };
        if first {
            tracing::info!("session {}: the agy conversation stayed under {was}; under {home} — a new conversation with a recap", &meta.id[..8.min(meta.id.len())]);
            self.note(&t!("the agy conversation is kept with the former account and does not move to this one: agy will begin a new one and get a recap of this chat with the first message (up to {} characters)", crate::retell::spaced(crate::retell::RETOLD_MAX)));
        }
        None
    }

    /// The home the conversation lives under, as its mark says (nothing: it has not run since the mark appeared)
    fn agy_home_mark(&self) -> Option<String> {
        std::fs::read_to_string(self.dir().join(HOME_MARK)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// The same question for a terminal with agy (the conversation's CLI tab): the id when the conversation lives under the
    /// session's home, nothing when it stayed under another account's — the terminal then opens a new conversation; nothing is
    /// noted and nothing is retold, the owner is at the keyboard.
    pub(crate) fn agy_conversation_here(&self, meta: &crate::session::Meta) -> Option<String> {
        let conv = meta.provider_session_id.clone()?;
        match self.agy_home_mark() { Some(was) if was != conversation_home(meta) => None, _ => Some(conv) }
    }

    /// Before the session's account changes (`Manager::create` with `reassign`): a conversation that has not run since the mark
    /// appeared gets the mark of the home it has lived under so far. Without it the first start under the new account would pass
    /// its id to an agy that has no such conversation there.
    pub(crate) fn agy_mark_home_before_move(&self) {
        let meta = self.meta.lock().unwrap().clone();
        if meta.provider_session_id.is_none() || self.agy_home_mark().is_some() { return }
        if let Err(e) = std::fs::write(self.dir().join(HOME_MARK), conversation_home(&meta)) { tracing::warn!("session {}: {HOME_MARK} was not written: {e}", &self.id()[..8]); }
    }

    /// The model a process under an account's home starts with: the session's, unless the account's own list does not name it
    /// — the conversation came from the gate or from another account, or a schedule agent's model was picked from the gate's
    /// list. agy would refuse such a model at the first turn and nothing would move the conversation on: it starts on the
    /// account's default, the record forgets the model and the journal says so (once — the record no longer names it).
    pub(crate) fn agy_model_for_account(&self, model: Option<String>, native: &[(String, String)]) -> Option<String> {
        let m = model?;
        if account_has_model(native, &m) { return Some(m) }
        { self.meta.lock().unwrap().model = None; }
        self.save_meta();
        self.note(&t!("this Antigravity account has no model {m} — agy will take its default model"));
        None
    }

    /// The state of a process about to start (`Session::spawn`): its arguments, no turn, nothing of the previous process's. A
    /// retry that waits (`agy_retry_later`) was that one's: a new generation drops it, or it would write the then-last message
    /// into the new process in the middle of whatever turn runs by then.
    pub(crate) fn agy_reset_for_start(&self, args: &[String], gate: bool, native_models: Vec<(String, String)>) {
        let mut st = self.agy.lock().unwrap();
        st.spawned_args = args.to_vec(); st.in_turn = false; st.retry_gen += 1; st.text.clear(); st.tools.clear(); st.native = !gate;
        if !native_models.is_empty() { st.native_models = native_models; }
    }

    /// The home this conversation lives under, as of its `init` — the next start compares it with the session's
    fn agy_mark_home(&self) {
        let home = conversation_home(&self.meta.lock().unwrap());
        let path = self.dir().join(HOME_MARK);
        if std::fs::read_to_string(&path).map(|s| s.trim() == home).unwrap_or(false) { return }
        if let Err(e) = std::fs::write(&path, &home) { tracing::warn!("session {}: {HOME_MARK} was not written: {e}", &self.id()[..8]); }
    }

    /// agy stdout line → journal.
    pub(crate) async fn agy_on_message(self: &Arc<Self>, v: Value) {
        match v.get("event").and_then(|e| e.as_str()).unwrap_or("") {
            "init" => {
                let conv = v.get("conversation_id").and_then(|c| c.as_str()).map(str::to_string);
                let init = v.get("init").cloned().unwrap_or(Value::Null);
                let tools: Vec<String> = init.get("tools").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let model = init.get("model").and_then(|m| m.as_str()).map(|m| m.trim_start_matches("gemini-api://").to_string());
                { let mut st = self.agy.lock().unwrap(); st.conversation_id = conv.clone(); st.init_tools = tools.clone(); st.model = model.clone(); }
                let (resumed, worker) = { let mut m = self.meta.lock().unwrap(); let was = m.provider_session_id.clone(); m.provider_session_id = conv.clone(); (was.is_some() && was == conv, m.bot.as_ref().is_some_and(|b| b.is_worker())) };
                // a new conversation: a chat somebody has spoken in owes it what was said (retell.rs) — on the record with its id, in one
                // write; a bot's worker only after a change of account, as it always did —, and a bot's chat sends its start text with the
                // first message (bots.rs)
                let moved = self.agy.lock().unwrap().moved_note.take().is_some();
                if !resumed && (moved || !worker) { crate::retell::lost(self, "lost", None); }
                self.save_meta();
                if !resumed { crate::bots::conversation_opened(self); }
                self.agy_mark_home();
                let (meta_model, mode) = { let m = self.meta.lock().unwrap(); (m.model.clone(), m.permission_mode.clone()) };
                self.emit(json!({ "kind": "init", "protocol": "agy", "provider": "antigravity", "model": model.or(meta_model), "cwd": init.get("cwd"), "tools": tools, "permission_mode": mode.unwrap_or_else(|| "default".into()),
                    "agy_permission_mode": init.get("permission_mode"), "session_id": conv, "loaded": resumed, "modes": mode_options() }));
                if self.status() == Status::Starting { self.set_status(Status::Idle); self.drain_queue(); }
            }
            "step_update" => {
                let s = v.get("step_update").cloned().unwrap_or(Value::Null);
                let idx = s.get("step_index").and_then(|i| i.as_u64()).unwrap_or(0);
                let state = s.get("state").and_then(|x| x.as_str()).unwrap_or("");
                let step = s.get("step_type").and_then(|x| x.as_str()).unwrap_or("");
                if let Some(u) = s.get("usage") { let mut st = self.agy.lock().unwrap(); if let Some(i) = u.get("input_tokens").and_then(|x| x.as_u64()) { st.last_input_tokens = i; } if let Some(o) = u.get("output_tokens").and_then(|x| x.as_u64()) { st.out_tokens += o; } }
                match step {
                    "agent_response" => {
                        if let Some(t) = s.get("text_delta").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                            { let mut st = self.agy.lock().unwrap(); st.text.push_str(t); st.turn_text.push_str(t); }
                            self.live_push(t);
                            if self.status() == Status::Idle { self.set_status(Status::Working); }
                        }
                        if state == "DONE" || state == "ERROR" { self.agy_flush(); }
                    }
                    "tool" | "tool_call" => {
                        let info = s.get("tool_info").cloned().unwrap_or(Value::Null);
                        let name = info.get("name").and_then(|n| n.as_str()).or(s.get("tool_name").and_then(|n| n.as_str())).unwrap_or("tool").to_string();
                        let params = info.get("parameters").cloned().unwrap_or(json!({}));
                        if state == "ACTIVE" {
                            self.agy_flush();
                            let conv = self.agy.lock().unwrap().conversation_id.clone().unwrap_or_default();
                            let tid = format!("agy-{}-{}", conv.chars().take(8).collect::<String>(), idx);
                            let (card, input) = tool_card(&name, &params);
                            { self.agy.lock().unwrap().tools.insert(idx, (tid.clone(), card.clone())); }
                            self.emit(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": tid, "name": card, "input": input }], "uuid": tid }));
                            self.set_status(Status::Working);
                        } else {
                            let tid = { let mut st = self.agy.lock().unwrap(); st.tools.remove(&idx).map(|(t, _)| t) };
                            let Some(tid) = tid else { return };
                            let out = info.get("output").and_then(|o| o.as_str()).unwrap_or("").to_string();
                            let err = state == "ERROR";
                            // no output (DONE or ERROR — agy closes a declined step either way): if the turn result names declined
                            // actions, the card gets an explanation as a second tool_result (the UI takes the last one per id)
                            if out.trim().is_empty() { self.agy.lock().unwrap().silent.push(tid.clone()); }
                            self.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": tid, "content": out.chars().take(20000).collect::<String>(), "is_error": err }] }));
                        }
                    }
                    _ => {}
                }
            }
            "result" => {
                // a result outside a turn comes from a process we stopped ourselves (restart with new parameters,
                // interrupt): agy answers "stream input cancelled" — not journaled
                if !self.agy.lock().unwrap().in_turn { return }
                let r = v.get("result").cloned().unwrap_or(Value::Null);
                let status = r.get("status").and_then(|s| s.as_str()).unwrap_or("");
                let err = r.get("error").and_then(|e| e.as_str()).map(str::to_string);
                let stop = match status { "SUCCESS" => "end_turn", "CANCELED" | "INTERRUPTED" => "cancelled", _ => "error" };
                if let (true, Some(e)) = (stop == "error", err.as_deref()) {
                    // each kind of wait has retries of its own: a busy model answered by a short quota, or the other way round, has
                    // not used the other's up
                    let first = || { let mut st = self.agy.lock().unwrap(); !std::mem::replace(&mut st.retried, true) };
                    let refused = || { let mut st = self.agy.lock().unwrap(); st.brief_refusals = st.brief_refusals.saturating_add(1); st.brief_refusals };
                    let short: String = e.chars().take(160).collect();
                    let now = now_ms() / 1000;
                    match failure(e, now) {
                        // Google has no capacity for the model (503 / UNAVAILABLE): one automatic retry after 20 s
                        Failure::Capacity => if first() { self.agy_retry_later(t!("Antigravity: Google has no capacity for the model now ({short}) — the request is repeated in 20 s"), 20); return },
                        // a quota back within minutes: the account is fine — the turn is sent again when the quota is back, a
                        // seconds-long one once more a minute later (`brief_wait`). Refused then too, the conversation is marked
                        // with the reset the answer names, a minute at the least (`BRIEF_BLOCK_SECS`): the core blocks the account
                        // for that long, not for its default half an hour, and moves the conversation if the pool has another
                        Failure::Brief(secs) => {
                            let refusals = refused();
                            if let Some(wait) = brief_wait(refusals, secs) {
                                // the second wait is longer than the answer asks for: the person watching is told why, and what follows
                                let note = if refusals == 1 { t!("Antigravity: the model asks to wait {secs} s ({short}) — the request is repeated in {wait} s") }
                                    else { t!("Antigravity: the quota is not back after the retry either ({short}) — one more retry in {wait} s; if that one is refused too, it is the limit of the account") };
                                self.agy_retry_later(note, wait); return
                            }
                            self.agy_limit_hit(e, Some(now + secs.max(BRIEF_BLOCK_SECS)));
                        }
                        // the account's limit: the mark makes the core move the conversation to the next pool account
                        Failure::Limit(reset) => self.agy_limit_hit(e, reset),
                        Failure::Other => {}
                    }
                }
                self.agy_finish_turn(stop, err, &r);
            }
            _ => {}
        }
    }

    /// Accumulated answer text → one journal message.
    pub(crate) fn agy_flush(&self) {
        let (text, model) = { let mut st = self.agy.lock().unwrap(); (std::mem::take(&mut st.text), st.model.clone()) };
        let model = model.or_else(|| self.meta.lock().unwrap().model.clone());
        if !text.trim().is_empty() { self.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": text }], "model": model })); }
        self.live_reset();
    }

    pub(crate) fn agy_finish_turn(self: &Arc<Self>, stop: &str, err: Option<String>, r: &Value) {
        // a turn the owner's interrupt has closed meanwhile is that one's to end (`agy_close_turn`)
        let Some((said, is_error)) = self.agy_close_turn(stop, err, r) else { return };
        // a bot's worker ends its turn as one on Claude Code does; anything else drains its queue
        self.turn_over(Some(&said), is_error);
    }

    /// The account's limit in a failed turn: the mark the core's poller acts on — it blocks the account until `resets_at` and moves
    /// the conversation to the next pool account, repeating this request. Set here and not left to `record_result`: the result's
    /// text is the answer's own when agy had written some before the error.
    fn agy_limit_hit(&self, err: &str, resets_at: Option<u64>) {
        self.set_limit_hit(json!({ "source": "result", "text": err.chars().take(200).collect::<String>(), "resets_at": resets_at.map(crate::session::rfc3339) }));
    }

    /// "No capacity" from Google, or a quota back within minutes: keep the turn open (status stays Working, new messages wait in
    /// the queue), explain in the journal and re-send the same text once after `wait_secs`. Stop/interrupt meanwhile closes the turn
    /// and drops the retry.
    fn agy_retry_later(self: &Arc<Self>, note: String, wait_secs: u64) {
        self.agy_flush();
        let (open, gen) = { let mut st = self.agy.lock().unwrap(); st.retry_gen += 1; (st.tools.drain().map(|(_, v)| v).collect::<Vec<_>>(), st.retry_gen) };
        for (tid, _) in open { self.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": tid, "content": "", "is_error": true }] })); }
        self.note(&note);
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(wait_secs)).await;
            let (text, live) = { let st = me.agy.lock().unwrap(); (st.last_text.clone(), st.in_turn && st.retry_gen == gen) };
            if !live || !me.alive() { return }
            { let mut st = me.agy.lock().unwrap(); st.turn_started_ms = now_ms(); st.text.clear(); st.silent.clear(); }
            if let Err(e) = me.write(&json!({ "event": "user", "message": { "content": text } })).await {
                me.agy_finish_turn("error", Some(t!("the retry failed: {e}")), &json!({}));
            }
        });
    }

    /// Turn result into the journal (without the queue — agy_finish_turn releases it; on an interrupt the process is
    /// stopped anyway). What the turn said and whether it failed — or None: the turn is not open, someone closed it first.
    /// Taken and closed under one lock (`in_turn`): of a `result` and the owner's interrupt in the same moment, the one that
    /// takes the turn closes it — one result in the journal, one end of the turn for a bot's worker's bot.
    pub(crate) fn agy_close_turn(&self, stop: &str, err: Option<String>, r: &Value) -> Option<(String, bool)> {
        if !std::mem::replace(&mut self.agy.lock().unwrap().in_turn, false) { return None }
        self.agy_flush();
        // tools left without DONE (interrupted) — close them with an error so the cards stop
        // spinning
        let open: Vec<(String, String)> = { let mut st = self.agy.lock().unwrap(); st.retry_gen += 1; st.tools.drain().map(|(_, v)| v).collect() };
        for (tid, _) in open { self.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": tid, "content": "", "is_error": true }] })); }
        let (started, text, model, conv, used) = { let st = self.agy.lock().unwrap(); (st.turn_started_ms, st.turn_text.clone(), st.model.clone(), st.conversation_id.clone(), st.last_input_tokens) };
        let (meta_model, window) = { let m = self.meta.lock().unwrap(); (m.model.clone(), m.context_window.unwrap_or(DEFAULT_WINDOW)) };
        // declined tools: agy closes their step as DONE without output — mark the cards as "declined" errors and explain with a note
        let silent: Vec<String> = std::mem::take(&mut self.agy.lock().unwrap().silent);
        if let Some(note) = r.get("denied_actions").and_then(denied_note) {
            for tid in silent { self.emit(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": tid, "content": t!("declined: headless agy cannot ask for permission"), "is_error": true, "declined": true }] })); }
            self.note(&note);
        }
        if let Some(e) = &err { self.emit(json!({ "kind": "error", "message": e })); }
        let is_error = stop == "error";
        let subtype = match stop { "end_turn" => "success", "cancelled" => "interrupted", _ => "error_during_execution" };
        let usage = r.get("usage").map(|u| json!({ "input_tokens": u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0), "output_tokens": u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0), "thinking_tokens": u.get("thinking_tokens") })).unwrap_or(Value::Null);
        let duration = r.get("duration_seconds").and_then(|d| d.as_f64()).map(|d| (d * 1000.0) as u64).unwrap_or_else(|| now_ms().saturating_sub(started));
        let said = if text.trim().is_empty() { err.clone().unwrap_or_default() } else { text };
        let mut ev = json!({ "kind": "result", "subtype": subtype, "is_error": is_error, "duration_ms": duration, "num_turns": r.get("num_turns").and_then(|n| n.as_u64()).unwrap_or(1), "total_cost_usd": Value::Null, "usage": usage, "model_usage": Value::Null,
            "text": said, "session_id": conv, "model": model.or(meta_model), "stop_reason": stop,
            "context": { "sessionUpdate": "usage_update", "used": used, "size": window } });
        // what agy declined, on the result itself: a turn nobody watches (a schedule's run) ends well all the same, and the
        // service that judges it by this event tells the owner (cloudos-agents routines.rs)
        let denied = r.get("denied_actions").map(denied_names).unwrap_or_default();
        if !denied.is_empty() { ev["denied"] = json!(denied); }
        // (… and its error, apart from what the turn said: a failed turn's inbox messages say it)
        self.record_result_with(ev, None, Some(err.as_deref().unwrap_or_default()));
        self.pending.lock().unwrap().clear();
        self.set_status(Status::Idle);
        Some((said, is_error))
    }

    /// Our rules → agy's `permissions.allow`/`deny` before the process starts: the session rules
    /// (`allowed_tools`/`disallowed_tools`) plus the workspace rules of the user and project scopes (perms.rs), translated.
    pub(crate) fn agy_sync_rules(&self) {
        let meta = self.meta.lock().unwrap().clone();
        let (ua, ud) = crate::perms::rules_of("user", "");
        let (pa, pd) = crate::perms::rules_of("project", &meta.cwd);
        let mut allow = agy_rules(&[&meta.allowed_tools, &ua, &pa]);
        let deny = agy_rules(&[&meta.disallowed_tools, &ud, &pd]);
        // (the file of the whole talk, which a retelling names: headless agy cannot ask whether it may read it — retell.rs `file_of`)
        let coming = self.agy.lock().unwrap().moved_note.is_some();
        if let Some(p) = crate::retell::file_of(self, coming) { allow.push(format!("read_file({})", p.display())); }
        let home = conversation_home(&meta);
        match sync_rules(&home, &allow, &deny) {
            Ok(true) => tracing::info!("session {}: agy permissions — allow {} deny {}", &self.id()[..8], allow.len(), deny.len()),
            Ok(false) => {}
            Err(e) => tracing::warn!("session {}: agy permissions were not written: {e}", &self.id()[..8]),
        }
    }

    /// The tool call with this id as the journal has it — its name and input, from the last answer that holds it. Looked
    /// for from the end of the journal, among the agent's answers only (the index tells which lines they are), one at a
    /// time.
    pub(crate) fn tool_call(&self, tool_use_id: &str) -> Option<(String, Value)> {
        self.or_nothing(self.journal_read(|j| j.pick(|e| e.seq_or_0() > 0 && e.kind == crate::journal::Kind::Assistant), |answers| {
            let mut found = None;
            answers.each_rev(|_, e| {
                if e.get("kind").and_then(|k| k.as_str()) != Some("assistant") { return true }
                found = e.get("content").and_then(|c| c.as_array()).and_then(|a| a.iter().find(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use") && b.get("id").and_then(|i| i.as_str()) == Some(tool_use_id)))
                    .map(|b| (b.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), b.get("input").cloned().unwrap_or(json!({}))));
                found.is_none()
            })?;
            Ok(found)
        }))
    }

    /// "Allow and retry": a Claude-style rule for the declined tool call goes into the project scope
    /// (`<cwd>/.claude/settings.local.json`, perms.rs), agy's settings get its translation, the process restarts on the
    /// same conversation (agy reads rules at start only — verified) and the conversation gets a short message to go on.
    pub(crate) async fn agy_allow_retry(self: &Arc<Self>, tool_use_id: &str) -> Result<Value> {
        let found = self.tool_call(tool_use_id);
        let Some((card, input)) = found else { bail!(said!("tool call {tool_use_id} not found in the journal")) };
        let Some(rule) = rule_for_tool(&card, &input) else { bail!(said!("no rule can be made for the tool {card}")) };
        let cwd = self.meta.lock().unwrap().cwd.clone();
        let added = crate::perms::add_rule("project", &cwd, "allow", &rule)?;
        self.agy_sync_rules();
        self.note(&t!("{}: {rule} (scope “project”, {cwd}/.claude/settings.local.json) — restarting agy with this rule", if added { t!("the rule was added") } else { t!("the rule was there already") }));
        if self.alive() { let _ = self.agy_close_turn("cancelled", None, &json!({})); }
        self.restart().await?;
        // the message goes through the usual prompt path (queued if a turn is still running) — the reply only says that it was accepted
        let ev = self.prompt(json!([{ "type": "text", "text": "Permission granted — run the command and go on." }])).await?;
        Ok(json!({ "ok": true, "rule": rule, "added": added, "sent": true, "queued": ev.get("queued").is_some() }))
    }

    /// Interrupt the turn: agy has no cancel protocol — stop the process and close the turn as interrupted; the
    /// conversation resumes via `--conversation`.
    pub(crate) async fn agy_interrupt(&self) -> Result<Value> {
        // a bot's worker: its bot hears of the turn the owner cut, as of one on Claude Code (the process is stopped below
        // whatever comes of it) — unless a `result` has closed it in the same moment: that one tells (`agy_close_turn`)
        if let Some((said, is_error)) = self.agy_close_turn("cancelled", None, &json!({})) { crate::bots::worker_turn_ended(self, Some(&said), is_error); }
        self.stop()?;
        Ok(json!({ "ok": true, "restart": true }))
    }

    /// Capabilities for the composer: gate models, agy modes, effort levels, context
    /// usage.
    pub(crate) fn agy_caps(&self, meta: &crate::session::Meta, gate_models: &[String]) -> Value {
        let st = self.agy.lock().unwrap();
        let current = st.model.clone().or(meta.model.clone());
        // native mode (Google account): agy's own models
        if st.native && !st.native_models.is_empty() {
            let models: Vec<Value> = st.native_models.iter().map(|(id, name)| json!({ "value": id, "label": name, "description": id, "default": current.as_deref() == Some(id.as_str()) })).collect();
            let window = meta.context_window.unwrap_or(DEFAULT_WINDOW);
            let hints = json!({ "low": t!("quick, no long deliberation"), "medium": t!("balanced"), "high": t!("thinks deeper"), "xhigh": t!("deeper still"), "max": t!("maximum thinking") });
            return json!({ "models": models, "mode_options": mode_options(), "modes": ["default", "acceptEdits", "plan", "auto"], "current_mode": meta.permission_mode.clone().unwrap_or_else(|| "default".into()),
                "commands": [], "config_options": [], "acp_usage": { "used": st.last_input_tokens, "size": window }, "context_window": window, "model": current, "efforts": EFFORTS, "effort_hints": hints, "auth_methods": [], "tools": st.init_tools, "native": true });
        }
        let mut ids: Vec<String> = gate_models.iter().filter(|s| { let l = s.to_ascii_lowercase(); !l.contains("image") && !l.contains("imagine") && !l.contains("video") && !l.contains("-dd-") }).cloned().collect();
        let rank = |id: &str| if id.starts_with("devin/") { 4 } else if id.starts_with("claude-") { 0 } else if id.starts_with("gpt-") { 1 } else if id.starts_with("gemini-") { 2 } else { 3 };
        ids.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
        if let Some(c) = &current { if !ids.contains(c) { ids.insert(0, c.clone()); } }
        let models: Vec<Value> = ids.iter().map(|id| json!({ "value": id, "label": id, "default": current.as_deref() == Some(id.as_str()) })).collect();
        let window = meta.context_window.unwrap_or(DEFAULT_WINDOW);
        let hints = json!({ "low": t!("quick, no long deliberation"), "medium": t!("balanced"), "high": t!("thinks deeper"), "xhigh": t!("deeper still"), "max": t!("maximum thinking") });
        json!({
            "models": models, "mode_options": mode_options(), "modes": ["default", "acceptEdits", "plan", "auto"], "current_mode": meta.permission_mode.clone().unwrap_or_else(|| "default".into()),
            "commands": [], "config_options": [], "acp_usage": { "used": st.last_input_tokens, "size": window }, "context_window": window, "model": current,
            "efforts": EFFORTS, "effort_hints": hints, "auth_methods": [], "tools": st.init_tools,
        })
    }
}

fn strip_conversation(a: &[String]) -> Vec<String> {
    let mut out = Vec::new(); let mut skip = false;
    for x in a { if skip { skip = false; continue } if x == "--conversation" { skip = true; continue } out.push(x.clone()); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn args_and_modes() {
        let a = args(Some("gemini-3.8-flash-high"), Some("high"), Some("default"), true, None);
        assert_eq!(a, vec!["agy", "--input-format", "stream-json", "--output-format", "stream-json", "--print=", "--print-timeout", "0", "--model", "gemini-api://gemini-3.8-flash-high", "--effort", "high"]);
        assert_eq!(mode_flags(Some("auto")), vec!["--dangerously-skip-permissions"]); assert_eq!(mode_flags(Some("bypassPermissions")), vec!["--dangerously-skip-permissions"]);
        assert_eq!(mode_flags(Some("acceptEdits")), vec!["--mode", "accept-edits"]); assert_eq!(mode_flags(Some("plan")), vec!["--mode", "plan"]); assert!(mode_flags(None).is_empty());
        let b = args(None, Some("turbo"), Some("plan"), false, Some("abc")); assert_eq!(&b[8..], &["--mode", "plan", "--conversation", "abc"], "an effort that is not known is not passed on, the chat stands at the end");
        assert_eq!(strip_conversation(&b), &b[..b.len() - 2]);
        assert_eq!(args(Some("gemini-api://x"), None, None, true, None)[9], "gemini-api://x");
    }
    #[test]
    fn tools_prompt_and_denied() {
        let (n, i) = tool_card("run_command", &json!({ "CommandLine": "id -un", "Cwd": "/tmp" })); assert_eq!(n, "Bash"); assert_eq!(i["command"], "id -un"); assert_eq!(i["cwd"], "/tmp"); assert_eq!(i["CommandLine"], "id -un");
        let (n, i) = tool_card("write_to_file", &json!({ "TargetFile": "/a/b.txt", "CodeContent": "hi" })); assert_eq!(n, "Write"); assert_eq!(i["file_path"], "/a/b.txt"); assert_eq!(i["content"], "hi");
        assert_eq!(tool_card("view_file", &json!({ "AbsolutePath": "/x" })).0, "Read"); assert_eq!(tool_card("browser_click_element", &json!({})).0, "Browser"); assert_eq!(tool_card("weird_tool", &json!({})).0, "weird_tool");
        assert_eq!(prompt_text(&json!([{ "type": "text", "text": "a" }, { "type": "image", "source": {} }, { "type": "text", "text": "b" }])), "a\n[an image is attached, but headless agy takes text only]\nb");
        let n = denied_note(&json!([{ "action": "command", "display_name": "RunCommand" }])).unwrap(); assert!(n.contains("RunCommand (command)") && n.contains("“auto”") && n.contains("“Allow and retry”") && !n.contains("settings.json"));
        assert!(denied_note(&json!([])).is_none() && denied_note(&Value::Null).is_none());
        assert_eq!(denied_names(&json!([{ "action": "command", "display_name": "RunCommand" }, { "action": "file" }, { "display_name": "ReadUrl" }, {}])), vec!["RunCommand (command)", "file", "ReadUrl", "action"]);
        assert!(denied_names(&json!([])).is_empty() && denied_names(&Value::Null).is_empty());
        assert_eq!(mode_options().as_array().unwrap().len(), 4);
        assert_eq!(parse_models("Fetching available models...\ngemini-3.1-pro-high\tGemini 3.1 Pro (High)\nbad line\n"), vec![("gemini-3.1-pro-high".to_string(), "Gemini 3.1 Pro (High)".to_string())]);
        assert!(parse_models("Error: Please sign in").is_empty()); assert_eq!(shell_quote("/a b'c"), "'/a b'\\''c'");
        // a model of the gate's list, or of another account, that this account's own list does not name
        let own = parse_models("gemini-3.1-pro-high\tGemini 3.1 Pro (High)\n");
        assert!(account_has_model(&own, "gemini-3.1-pro-high") && !account_has_model(&own, "claude-opus-5-5") && !account_has_model(&own, "gemini-3.1-pro"));
        assert!(account_has_model(&[], "anything"), "a list that could not be asked for settles nothing");
    }
    /// A failed turn sorted. The texts: agy's own on a live server ("Error 503, Message: … Status: UNAVAILABLE"),
    /// Google's answers behind Antigravity and the cooldown of the gate's LLM proxy.
    #[test]
    fn failures_sorted_into_busy_brief_and_the_accounts_limit() {
        let now = 1_795_000_000u64;
        // a model without capacity: a retry, never the account's limit — also as a 429 with RESOURCE_EXHAUSTED
        assert_eq!(failure("Error 503, Message: No capacity available for model gemini-3-pro, Status: UNAVAILABLE", now), Failure::Capacity);
        assert_eq!(failure("The model is overloaded. Please try again later.", now), Failure::Capacity);
        assert_eq!(failure(r#"{"error":{"code":429,"message":"No capacity available for model gemini-3.1-flash-image on the server","status":"RESOURCE_EXHAUSTED","details":[{"reason":"MODEL_CAPACITY_EXHAUSTED"}]}}"#, now), Failure::Capacity);
        // the account's quota: the reset Google names, or none
        assert_eq!(failure("Error 429, Message: You have exhausted your capacity on this model. Your quota will reset after 1h43m56s., Status: RESOURCE_EXHAUSTED", now), Failure::Limit(Some(now + 6236)));
        assert_eq!(failure(r#"{"error":{"status":"RESOURCE_EXHAUSTED","message":"QUOTA_EXHAUSTED"}}"#, now), Failure::Limit(None));
        assert_eq!(failure(r#"{"error":{"code":429,"message":"Resource has been exhausted (e.g. check quota).","status":"RESOURCE_EXHAUSTED"}}"#, now), Failure::Limit(None));
        // the gate: every credential of the model cools down — with its cooldown, a long one or a short one
        assert_eq!(failure("API Error: Request rejected (429) · All credentials for model gemini-3.8-flash-high are cooling down", now), Failure::Limit(None));
        assert_eq!(failure(r#"{"error":{"code":"model_cooldown","message":"All credentials for model gemini-3.8-flash-high are cooling down via provider antigravity","reset_time":"1h0m0s","reset_seconds":3600}}"#, now), Failure::Limit(Some(now + 3600)));
        assert_eq!(failure(r#"{"error":{"code":"model_cooldown","message":"All credentials for model x are cooling down","reset_time":"45s","reset_seconds":45}}"#, now), Failure::Brief(45));
        // Google's per-minute limit — the account is fine: back in seconds, by the message, the timestamp or the retry delay
        assert_eq!(failure("You have exhausted your capacity on this model. Your quota will reset after 0s.", now), Failure::Brief(0));
        let stamp = crate::session::epoch_of_rfc3339("2026-04-20T09:19:49Z").unwrap();
        let ui = r#"{"error":{"code":429,"message":"You have exhausted your capacity on this model. Your quota will reset after 0s.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"RATE_LIMIT_EXCEEDED","domain":"cloudcode-pa.googleapis.com","metadata":{"model":"claude-opus-4-6-thinking","quotaResetDelay":"479.417207ms","quotaResetTimeStamp":"2026-04-20T09:19:49Z","uiMessage":"true"}},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"0.479417207s"}]}}"#;
        assert_eq!(failure(ui, stamp - 3), Failure::Brief(3), "the timestamp comes first");
        assert_eq!(failure(r#"{"error":{"status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"RATE_LIMIT_EXCEEDED"},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"0.5s"}]}}"#, now), Failure::Brief(1));
        // the same JSON as agy may quote it, escaped inside its own message
        assert_eq!(limit_reset(r#"Error 429: {\"quotaResetTimeStamp\": \"2026-04-20T09:19:49Z\"}"#, now), Some(stamp));
        // anything else is an ordinary error
        assert_eq!(failure("API key not valid. Please pass a valid API key.", now), Failure::Other);
        assert_eq!(failure("stream input cancelled", now), Failure::Other);
        // Go durations as Google and the gate write them
        assert_eq!(go_duration("1h43m56s."), Some(6236)); assert_eq!(go_duration("0s"), Some(0)); assert_eq!(go_duration("479.417207ms"), Some(1));
        assert_eq!(go_duration("2m"), Some(120)); assert_eq!(go_duration("1.5h"), Some(5400)); assert_eq!(go_duration("soon"), None); assert_eq!(go_duration(""), None);
    }

    #[test]
    fn a_short_quota_is_asked_again_twice_at_most() {
        // when the answer says it is back (five seconds at the least), then a minute later — a seconds-long quota only
        assert_eq!((brief_wait(1, 0), brief_wait(2, 0), brief_wait(3, 0)), (Some(5), Some(60), None));
        assert_eq!((brief_wait(1, 30), brief_wait(2, 30), brief_wait(3, 30)), (Some(32), Some(60), None));
        // the time a minutes-long one names is waited once: the minute has passed with it
        assert_eq!((brief_wait(1, 125), brief_wait(2, 125)), (Some(127), None));
        assert_eq!((brief_wait(2, 59), brief_wait(2, 60)), (Some(61), None));
    }

    #[test]
    fn rules_translate_and_sync() {
        assert_eq!(claude_rule_to_agy("Bash(npm test:*)").as_deref(), Some("command(npm test)"));
        assert_eq!(claude_rule_to_agy("Bash(git status)").as_deref(), Some("command(regex:^git status$)"));
        assert_eq!(claude_rule_to_agy("Bash(rm -rf *)").as_deref(), Some("command(rm -rf)"));
        assert_eq!(claude_rule_to_agy("Bash").as_deref(), Some("command(*)"));
        assert_eq!(claude_rule_to_agy("Read").as_deref(), Some("read_file(*)"));
        assert_eq!(claude_rule_to_agy("Edit(src/)").as_deref(), Some("write_file(src/)"));
        assert_eq!(claude_rule_to_agy("WebFetch(domain:example.com)").as_deref(), Some("read_url(example.com)"));
        assert_eq!(claude_rule_to_agy("mcp__linter__lint").as_deref(), Some("mcp(linter/lint)"));
        assert_eq!(claude_rule_to_agy("mcp__linter").as_deref(), Some("mcp(linter/*)"));
        assert!(claude_rule_to_agy("WebSearch").is_none() && claude_rule_to_agy("Agent").is_none() && claude_rule_to_agy("mcp__").is_none());
        // "allow and retry": a rule from the declined call
        assert_eq!(rule_for_tool("Bash", &json!({ "command": "npm run docs:build --silent" })).as_deref(), Some("Bash(npm run:*)"));
        assert_eq!(rule_for_tool("Bash", &json!({ "command": "ls -la" })).as_deref(), Some("Bash(ls:*)"));
        assert_eq!(rule_for_tool("Bash", &json!({ "command": "git -C /x status" })).as_deref(), Some("Bash(git:*)"));
        assert_eq!(rule_for_tool("Edit", &json!({ "file_path": "/home/coder/a.txt" })).as_deref(), Some("Edit(/home/coder/a.txt)"));
        assert_eq!(rule_for_tool("WebFetch", &json!({ "url": "https://docs.example.com/x/y" })).as_deref(), Some("WebFetch(domain:docs.example.com)"));
        assert_eq!(rule_for_tool("mcp__srv__tool", &json!({})).as_deref(), Some("mcp__srv__tool"));
        assert!(rule_for_tool("Bash", &json!({})).is_none() && rule_for_tool("Agent", &json!({})).is_none());
        assert!(is_capacity_error("Error 503, Message: No capacity available for model gemini-3-pro, Status: UNAVAILABLE") && is_capacity_error("The model is overloaded. Please try again later."));
        assert!(!is_capacity_error("API key not valid. Please pass a valid API key.") && !is_capacity_error("rate limit exceeded (429)"));
        // sync keeps the owner's rules and replaces only ours
        let dir = std::env::temp_dir().join(format!("agy-rules-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir);
        let home = dir.to_string_lossy().to_string();
        std::fs::create_dir_all(format!("{home}/.gemini/antigravity-cli")).unwrap();
        std::fs::write(format!("{home}/.gemini/antigravity-cli/settings.json"), r#"{"modelProvider":"gemini","permissions":{"allow":["command(make)"]}}"#).unwrap();
        assert!(sync_rules(&home, &["command(npm test)".into()], &["command(rm -rf)".into()]).unwrap());
        let st: Value = serde_json::from_slice(&std::fs::read(format!("{home}/.gemini/antigravity-cli/settings.json")).unwrap()).unwrap();
        assert_eq!(st["permissions"]["allow"], json!(["command(make)", "command(npm test)"])); assert_eq!(st["permissions"]["deny"], json!(["command(rm -rf)"])); assert_eq!(st["modelProvider"], "gemini");
        assert!(!sync_rules(&home, &["command(npm test)".into()], &["command(rm -rf)".into()]).unwrap());
        assert!(sync_rules(&home, &[], &[]).unwrap());
        let st: Value = serde_json::from_slice(&std::fs::read(format!("{home}/.gemini/antigravity-cli/settings.json")).unwrap()).unwrap();
        assert_eq!(st["permissions"]["allow"], json!(["command(make)"])); assert!(st["permissions"].get("deny").is_none());
        // a terminal with agy under the same home: what a headless conversation was given there (a schedule agent's allow list)
        // is taken out before it starts; the owner's own rule stays
        // (the step `sync_workspace_rules` makes, with the workspace's rules given here: the function itself is not called —
        // it reads the real ones from the settings of the machine the test runs on, so which scopes it reads is not tested)
        assert!(sync_rules(&home, &["command(rm)".into()], &[]).unwrap());
        let workspace = vec!["Read".to_string(), "Bash(cargo test:*)".to_string()];
        assert!(sync_rules(&home, &agy_rules(&[&workspace]), &agy_rules(&[&Vec::new()])).unwrap());
        let st: Value = serde_json::from_slice(&std::fs::read(format!("{home}/.gemini/antigravity-cli/settings.json")).unwrap()).unwrap();
        assert_eq!(st["permissions"]["allow"], json!(["command(make)", "read_file(*)", "command(cargo test)"]), "the schedule's `command(rm)` is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
