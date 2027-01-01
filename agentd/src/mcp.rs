//! Workspace MCP servers: one list in `~/.cloudos/mcp.json`; on save it is rolled out to every engine with its own commands (`claude mcp add -s
//! user`, `codex mcp add`), removed servers go away with `mcp remove` (we remember only our own names — the owner's foreign entries are left
//! alone); ACP sessions get the same list in `session/new`. Gemini CLI, retired, is laid out no more; what it was given stays in its own config.
//!
//! Every profile of an engine gets the list — Claude's and Codex's own config directories and those of the subscription accounts
//! (`~/.cloudos/accounts/claude-*`, `codex-*`), which the core gives their sessions as CLAUDE_CONFIG_DIR / CODEX_HOME; a server is touched in a
//! profile only when its definition changed there or it is missing (a stored sign-in is never put at risk by a save of the same list); a server
//! marked `brand` is laid out as the local bridge `cloudos-agentd --mcp-bridge <name>` (mcpbridge.rs) while the installation's switch is on.
//!
//! Pi gets the list too. Its ACP adapter forgets the servers of `session/new` (pi-acp 0.0.36), but pi itself reads them since 0.99 from
//! `~/.pi/agent/mcp.json` — laid out like the profiles above, by writing that file: pi has no command for it (`write_pi`). An older pi takes none,
//! and is said to (`Pi`).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct McpServer {
    pub name: String,
    /// stdio | http | sse
    #[serde(default = "d_stdio")] pub transport: String,
    #[serde(default)] pub command: String,
    #[serde(default)] pub args: Vec<String>,
    #[serde(default)] pub url: String,
    #[serde(default)] pub env: HashMap<String, String>,
    #[serde(default)] pub headers: HashMap<String, String>,
    /// Connect "as AgentVerse OS": the Agents service signs in to this server once for the installation and every
    /// engine reaches it through the bridge — while the registry's `bridge` switch is on. http/sse only
    #[serde(default, skip_serializing_if = "is_false")] pub brand: bool,
    /// Engines that must not get this server (the installation's list says which engines a server is for): it is not
    /// laid out into their profiles (taken out where it was laid out before), not handed to them over ACP and not
    /// counted for them. Ids: claude, codex, pi, omp, dsh
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub off: Vec<String>,
}
fn d_stdio() -> String { "stdio".into() }
fn is_false(b: &bool) -> bool { !*b }
fn yes() -> bool { true }

#[derive(Serialize, Deserialize)]
struct File {
    #[serde(default)] servers: Vec<McpServer>,
    #[serde(default)] managed: Vec<String>,
    /// The installation's switch "Connect to services as …", set by the Agents service: off — branded servers are laid
    /// out as plain entries, each engine signs in itself
    #[serde(default = "yes")] bridge: bool,
}
impl Default for File { fn default() -> Self { File { servers: Vec::new(), managed: Vec::new(), bridge: true } } }

fn home() -> String { std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into()) }

/// The variables that choose an engine's config directory. A layout never inherits them: the child gets them only as a
/// profile sets them (an inherited CLAUDE_CONFIG_DIR would send the default profile's commands into someone else's config).
pub(crate) const CONFIG_VARS: [&str; 3] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "XDG_CONFIG_HOME"];

/// Where the layout runs: the workspace's home, the two CLIs, the bridge command and the default Claude config
/// directory. The tests give a temp home and fake CLIs by absolute path, so they never start a real one.
#[derive(Clone, Debug)]
pub struct Env {
    pub home: PathBuf,
    pub claude: String, pub codex: String,
    /// `<bridge_exe> --mcp-bridge <name> --mcp-socket <bridge_socket>` — what a branded server is laid out as
    pub bridge_exe: String, pub bridge_socket: PathBuf,
    /// The workspace's own CLAUDE_CONFIG_DIR (its env file), the default profile's directory; None — `~/.claude.json`.
    /// The same rule as perms.rs.
    pub claude_default_dir: Option<PathBuf>,
    /// pi's own directory (`PI_CODING_AGENT_DIR` of the env file, as acp.rs `pi_ensure_gate` takes it), and which pi is here
    pub pi_dir: PathBuf, pub pi: Pi,
}

/// The pi of the workspace, for its MCP servers: it reads a list of them since 0.99 (the release `@earendil-works/pi-mcp` came with).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pi {
    /// nobody has looked, or the look gave no answer: taken for one that reads the list
    #[default] Unknown,
    Absent,
    At(String),
}
impl Pi {
    /// Too old to take any: its version
    fn too_old(&self) -> Option<&str> {
        let Pi::At(v) = self else { return None };
        let mut n = v.split('.').map(|x| x.parse::<u64>().ok());
        match (n.next().flatten(), n.next().flatten()) { (Some(0), Some(minor)) if minor < 99 => Some(v), _ => None }
    }
    /// Whether its file is to have the list: not where there is no pi, nor for one that would not read it
    fn reads(&self) -> bool { *self != Pi::Absent && self.too_old().is_none() }
}
/// What was seen of pi last: its program as the file it is, that file's stamp, and the version it said.
/// (A test has none unless it says so: nothing is written into the home it runs in.)
static PI: std::sync::Mutex<(Option<(PathBuf, Stamp)>, Pi)> = std::sync::Mutex::new((None, if cfg!(test) { Pi::Absent } else { Pi::Unknown }));
fn pi_seen() -> Pi { PI.lock().unwrap_or_else(|e| e.into_inner()).1.clone() }
/// Which pi is here, asked of itself through the login shell — and again only once its program is another file: an update, an install.
pub async fn look_at_pi() -> Pi {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    if cfg!(test) { return pi_seen() }
    let _one = ONE.lock().await;
    { let g = PI.lock().unwrap_or_else(|e| e.into_inner()); if g.0.as_ref().is_some_and(|(f, was)| was[0].is_some() && stamp_of(std::slice::from_ref(f)) == *was) { return g.1.clone() } }
    let Some((file, pi)) = ask_pi(None).await else { return pi_seen() };
    let now = (file.map(|f| { let was = stamp_of(std::slice::from_ref(&f)); (f, was) }), pi);
    let mut g = PI.lock().unwrap_or_else(|e| e.into_inner());
    let new = g.1 != now.1;
    *g = now;
    if new { crate::hub::touch(); }
    g.1.clone()
}
/// What a login shell says of pi: its program as the file it is, and which pi that is; None — no answer in time. (`home` — a test's, in the place of the workspace's.)
async fn ask_pi(home: Option<&Path>) -> Option<(Option<PathBuf>, Pi)> {
    let script = format!("{}if p=$(command -v pi 2>/dev/null); then echo \"cloudos-pi:$p|$(timeout 15 pi --version 2>/dev/null | head -1)\"; else echo cloudos-pi:none; fi", crate::engines::PATH_PREFIX);
    let mut sh = tokio::process::Command::new("bash");
    sh.args(["-lc", &script]).envs(home.map(|h| ("HOME", h))).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(20), sh.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // (a login shell may say things of its own)
    match text.lines().find_map(|l| l.strip_prefix("cloudos-pi:"))?.split_once('|') {
        None => Some((None, Pi::Absent)),
        Some((path, v)) => Some((Some(std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))), if v.trim().is_empty() { Pi::Unknown } else { Pi::At(crate::engines::version_of(v)) })),
    }
}
impl Env {
    pub fn workspace() -> Self {
        // the running binary; after a self-update the old file is unlinked and the path carries " (deleted)"
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string()).unwrap_or_else(|_| "/usr/local/bin/cloudos-agentd".into());
        Env { home: PathBuf::from(home()), claude: "claude".into(), codex: "codex".into(), bridge_exe: exe, bridge_socket: crate::mcpbridge::socket_path(), claude_default_dir: workspace_claude_dir(),
            pi_dir: crate::codex::workspace_env().get("PI_CODING_AGENT_DIR").filter(|d| !d.trim().is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(home()).join(".pi/agent")), pi: pi_seen() }
    }
    pub(crate) fn bin(&self, engine: &str) -> &str { match engine { "codex" => &self.codex, _ => &self.claude } }
    fn registry(&self) -> PathBuf { self.home.join(".cloudos/mcp.json") }
    /// What was last laid out where (digests per engine profile and server) — next to the registry
    fn applied_path(&self) -> PathBuf { self.home.join(".cloudos/mcp-applied.json") }
    fn load(&self) -> File { self.read().unwrap_or_default() }
    /// The registry, or why it cannot be had: a file that is not there is an empty list; one that cannot be read or does
    /// not parse is not (a damaged file is never taken for "no servers" and written over by a partial change)
    fn read(&self) -> Result<File, String> {
        match std::fs::read(self.registry()) {
            Ok(b) => serde_json::from_slice(&b).map_err(|_| DAMAGED.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
            Err(_) => Err(DAMAGED.to_string()),
        }
    }
}

/// What a damaged registry is called in an answer
pub const DAMAGED: crate::i18n::Text = text!("the workspace's list of MCP servers (~/.cloudos/mcp.json) is damaged — fix or delete the file");
/// What this adapter understands of a list the Agents service posts (its health, `mcp_list`): 2 — `off` of a server and
/// `keep` of a save. The service posts nothing to an adapter below that.
pub const MCP_LIST: u32 = 2;

/// The workspace's default Claude config directory: CLAUDE_CONFIG_DIR of its env file, if it sets one (perms.rs uses the
/// same rule for the rules file).
pub fn workspace_claude_dir() -> Option<PathBuf> { crate::codex::workspace_env().get("CLAUDE_CONFIG_DIR").filter(|d| !d.trim().is_empty()).map(PathBuf::from) }

fn load() -> File { Env::workspace().load() }
pub fn servers() -> Vec<McpServer> { load().servers }
/// The engines that get the workspace's servers at all: Claude Code and Codex by their profiles, pi by its file, the other ACP
/// engines at the start of a session. Antigravity gets none.
pub const ENGINES: [&str; 5] = ["claude", "codex", "pi", "omp", "dsh"];
/// Whether `engine` gets server `s`
pub fn gets(engine: &str, s: &McpServer) -> bool { ENGINES.contains(&engine) && !s.off.iter().any(|e| e == engine) }
/// The servers `engine` gets (the composer's count, a bot's panel)
pub fn servers_for(engine: &str) -> Vec<McpServer> { servers_for_in(&Env::workspace(), engine) }
fn servers_for_in(env: &Env, engine: &str) -> Vec<McpServer> { if engine == "pi" && env.pi.too_old().is_some() { return Vec::new() } env.load().servers.into_iter().filter(|s| gets(engine, s)).collect() }
/// How many servers `engine` gets: what the composer shows (`caps.mcp`)
pub fn count_for(engine: &str) -> usize { servers_for(engine).len() }
/// `GET /v1/mcp`: {servers, bridge, engines, unreadable} — `unreadable: true` when the file is there and cannot be read
/// (the servers then are none, and the file stays as it is)
pub fn answer() -> Value { answer_in(&Env::workspace()) }
fn answer_in(env: &Env) -> Value {
    let (f, unreadable) = match env.read() { Ok(f) => (f, false), Err(_) => (File::default(), true) };
    json!({ "servers": f.servers, "bridge": f.bridge, "engines": engine_counts_in(env), "unreadable": unreadable, "notes": notes_in(env, &f) })
}

/// A server name: latin letters, digits, `-`, `_`, `.`, up to 64, starting with a letter or a digit (a name starting with
/// "-" would be read by a CLI as an option, quoting or not).
pub fn valid_name(n: &str) -> bool { n.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false) && n.chars().count() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) }

/// What an engine is given for a server: a branded one while the switch is on — the bridge as a stdio server; anything
/// else — the server itself.
fn effective(env: &Env, s: &McpServer, bridge: bool) -> McpServer {
    if !(s.brand && bridge) { return s.clone() }
    McpServer { name: s.name.clone(), transport: "stdio".into(), command: env.bridge_exe.clone(), args: vec![crate::mcpbridge::BRIDGE_FLAG.into(), s.name.clone(), crate::mcpbridge::SOCKET_FLAG.into(), env.bridge_socket.to_string_lossy().into_owned()], ..Default::default() }
}
/// What one engine is given: the servers it gets (`gets`), as `effective` makes them; and the names that are off for it
fn effective_for(env: &Env, f: &File, engine: &str) -> (Vec<McpServer>, HashSet<String>) {
    let (on, off): (Vec<&McpServer>, Vec<&McpServer>) = f.servers.iter().partition(|s| gets(engine, s));
    (on.into_iter().map(|s| effective(env, s, f.bridge)).collect(), off.into_iter().map(|s| s.name.clone()).collect())
}

/// List in the ACP `session/new.mcpServers` format: stdio — {name, command, args, env:[{name,value}]}, http/sse — {type, name, url,
/// headers:[…]}. A branded server goes as the bridge, like to the CLIs. Only the servers `engine` gets — pi none this way: it has them in its file,
/// and would have each twice under an ACP adapter that hands them on.
pub fn acp_servers(engine: &str) -> Vec<Value> { acp_servers_in(&Env::workspace(), engine) }
fn acp_servers_in(env: &Env, engine: &str) -> Vec<Value> {
    if engine == "pi" { return Vec::new() }
    effective_for(env, &env.load(), engine).0.iter().map(|s| {
        if s.transport == "stdio" {
            json!({ "name": s.name, "command": s.command, "args": s.args, "env": s.env.iter().map(|(k, v)| json!({ "name": k, "value": v })).collect::<Vec<_>>() })
        } else {
            json!({ "type": s.transport, "name": s.name, "url": s.url, "headers": s.headers.iter().map(|(k, v)| json!({ "name": k, "value": v })).collect::<Vec<_>>() })
        }
    }).collect()
}

// ---------- profiles: the config directories of the engines ----------

pub const DEFAULT_PROFILE: &str = "default";

/// One config directory of an engine: the default one, or a subscription account's `~/.cloudos/accounts/<engine>-<id>/`
/// that the core gives its sessions as CLAUDE_CONFIG_DIR (Claude) or CODEX_HOME (Codex). Each keeps its own MCP list and
/// its own sign-ins, so the registry is laid out into every one of them. `dir` None — the engine's own default place.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile { pub engine: &'static str, pub id: String, pub dir: Option<PathBuf> }

/// The profiles of an engine that exist now: the default one and every real directory `<engine>-*` of the accounts (a link
/// is not taken — it could point anywhere). A name from outside is only ever matched against this list, never joined into
/// a path.
pub fn profiles(env: &Env, engine: &'static str) -> Vec<Profile> {
    let default_dir = match engine { "claude" => env.claude_default_dir.clone(), "pi" => Some(env.pi_dir.clone()), _ => None };
    let mut v = vec![Profile { engine, id: DEFAULT_PROFILE.into(), dir: default_dir }];
    let prefix = format!("{engine}-");
    let mut acc: Vec<Profile> = std::fs::read_dir(env.home.join(".cloudos/accounts")).map(|rd| rd.flatten().filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        if !name.starts_with(&prefix) || !valid_name(&name) || !e.file_type().ok()?.is_dir() { return None }
        Some(Profile { engine, id: name, dir: Some(e.path()) })
    }).collect()).unwrap_or_default();
    acc.sort_by(|a, b| a.id.cmp(&b.id));
    v.extend(acc);
    v
}
/// The profile a session runs in, by its config directory variable (none — the default profile); a directory that is not
/// one of the workspace's profiles gets nothing.
pub fn profile_of(env: &Env, engine: &'static str, config_dir: Option<&str>) -> Option<Profile> {
    let all = profiles(env, engine);
    let Some(d) = config_dir.map(|d| d.trim_end_matches('/')).filter(|d| !d.is_empty()) else { return all.into_iter().find(|p| p.id == DEFAULT_PROFILE) };
    all.into_iter().find(|p| p.dir.as_deref() == Some(Path::new(d)))
}
/// The file a profile keeps its MCP list in
fn config_file(env: &Env, p: &Profile) -> PathBuf {
    match p.engine {
        "codex" => p.dir.clone().unwrap_or_else(|| env.home.join(".codex")).join("config.toml"),
        "pi" => p.dir.clone().unwrap_or_else(|| env.pi_dir.clone()).join("mcp.json"),
        _ => p.dir.clone().unwrap_or_else(|| env.home.clone()).join(".claude.json"),
    }
}

/// How many servers each CLI knows (their default configs), and per profile: a check that the rollout went through.
fn engine_counts_in(env: &Env) -> Value {
    let count = |p: &Profile| configured(env, p).len();
    let per = |engine: &'static str| -> Vec<Value> { profiles(env, engine).iter().map(|p| json!({ "id": p.id, "servers": count(p) })).collect() };
    let first = |engine: &'static str| profiles(env, engine).first().map(|p| if config_file(env, p).exists() { Some(count(p)) } else { None }).unwrap_or(None);
    json!({ "claude": first("claude"), "codex": first("codex"), "pi": first("pi"), "claude_profiles": per("claude"), "codex_profiles": per("codex") })
}

/// The engines whose own configs the list is laid out into, those that are here to read them. (Claude Code and Codex say themselves that they are
/// not: `script_for`.)
fn laid_out(env: &Env) -> Vec<&'static str> { ["claude", "codex", "pi"].into_iter().filter(|e| *e != "pi" || env.pi.reads()).collect() }

/// A server as pi's file has it: a local one by its command, a remote one by its address and the way it speaks.
fn pi_entry(s: &McpServer) -> Value {
    let map = |m: &HashMap<String, String>| m.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<_, _>>();
    if s.transport == "stdio" {
        let mut e = json!({ "command": s.command, "args": s.args });
        if !s.env.is_empty() { e["env"] = Value::Object(map(&s.env)); }
        return e
    }
    let mut e = json!({ "type": s.transport, "url": s.url });
    if !s.headers.is_empty() { e["headers"] = Value::Object(map(&s.headers)); }
    e
}
/// pi's file: an object whose `mcpServers`, if it has them, are one too. None there, or an empty one — an empty object; None — what is there is something
/// else, and it is the owner's to mend.
fn pi_doc(path: &Path) -> Option<Value> {
    match std::fs::read(path) {
        Ok(b) if b.iter().all(|c| c.is_ascii_whitespace()) => Some(json!({})),
        Ok(b) => serde_json::from_slice::<Value>(&b).ok().filter(|v| v.is_object() && v.get("mcpServers").is_none_or(|m| m.is_object())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(json!({})),
        Err(_) => None,
    }
}
const PI_DAMAGED: crate::i18n::Text = text!("pi's file of MCP servers (~/.pi/agent/mcp.json) cannot be read in this workspace — the list was not written there, fix or delete the file");
/// Our entries into pi's file: what is to go is taken out, what is to be there is put in, the rest of the file — the owner's own servers, whatever else pi keeps — stays.
/// It is replaced whole; a new one is the owner's alone to read: the values of headers and variables are in it.
fn write_pi(path: &Path, remove: &[String], add: &[McpServer]) -> Ran {
    let fail = |why: String| Ran { missing: false, ok: HashSet::new(), problems: vec![why] };
    let Some(mut doc) = pi_doc(path) else { return fail(PI_DAMAGED.into()) };
    if doc.get("mcpServers").is_none() { doc["mcpServers"] = json!({}); }
    if let Some(list) = doc["mcpServers"].as_object_mut() {
        for n in remove { list.remove(n); }
        for s in add { list.insert(s.name.clone(), pi_entry(s)); }
    }
    let bytes = serde_json::to_vec_pretty(&doc).unwrap_or_default();
    let wrote = path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| if std::fs::symlink_metadata(path).is_ok() { crate::fs::write_whole(path, &bytes) } else { crate::dsh::write_private(path, &bytes) });
    match wrote { Ok(()) => Ran { missing: false, ok: add.iter().map(|s| s.name.clone()).collect(), problems: vec![] }, Err(e) => fail(format!("pi: {e}")) }
}

/// The entries a profile's config has now: Claude — `mcpServers` of its JSON, Codex — the
/// `[mcp_servers.<name>]` tables of config.toml (command, args, url; enough to tell whether an entry is ours).
fn configured(env: &Env, p: &Profile) -> BTreeMap<String, Value> {
    let f = config_file(env, p);
    if p.engine == "codex" { return codex_entries(&std::fs::read_to_string(f).unwrap_or_default()) }
    std::fs::read(f).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v.get("mcpServers").and_then(|m| m.as_object()).map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())).unwrap_or_default()
}

/// The MCP tables of a Codex config.toml, read just enough: `command = "…"`, `url = "…"`, `args = ["…", …]`. A quoted
/// table name (`[mcp_servers."a.b"]`) is taken whole; the nested `.env` tables are skipped.
fn codex_entries(text: &str) -> BTreeMap<String, Value> {
    let mut out: BTreeMap<String, Value> = BTreeMap::new();
    let mut cur: Option<String> = None;
    let unq = |s: &str| -> Option<String> { let s = s.trim(); s.strip_prefix('"')?.strip_suffix('"').map(|x| x.replace("\\\"", "\"").replace("\\\\", "\\")) };
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            cur = None;
            let Some(rest) = l.strip_prefix("[mcp_servers.").and_then(|r| r.strip_suffix(']')) else { continue };
            // `"a.b"` whole, `a`; `a.env` / `"a.b".env` are nested tables of a server, not servers
            let name = match rest.strip_prefix('"') { Some(q) => q.split_once('"').filter(|(_, after)| after.is_empty()).map(|(n, _)| n.to_string()), None => Some(rest.to_string()).filter(|r| !r.contains('.')) };
            if let Some(n) = name { out.entry(n.clone()).or_insert_with(|| json!({})); cur = Some(n); }
            continue;
        }
        let (Some(n), Some((k, v))) = (cur.as_ref(), l.split_once('=')) else { continue };
        let (k, v) = (k.trim(), v.trim());
        let val = match k {
            "command" | "url" => unq(v).map(Value::String),
            "args" => v.strip_prefix('[').and_then(|x| x.strip_suffix(']')).map(|inner| Value::Array(split_toml_list(inner).into_iter().filter_map(|x| unq(&x)).map(Value::String).collect())),
            _ => None,
        };
        if let (Some(val), Some(e)) = (val, out.get_mut(n)) { e[k] = val; }
    }
    out
}
fn split_toml_list(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q, mut esc) = (Vec::new(), String::new(), false, false);
    for c in s.chars() {
        if esc { cur.push(c); esc = false; continue }
        match c { '\\' if q => { cur.push(c); esc = true; } '"' => { q = !q; cur.push(c); } ',' if !q => { out.push(cur.trim().to_string()); cur.clear(); } _ => cur.push(c) }
    }
    if !cur.trim().is_empty() { out.push(cur.trim().to_string()); }
    out
}

/// Whether a config entry already is this server, as the engine's own `mcp add` writes it: Claude `{type, command, args,
/// env}` / `{type, url, headers}`, Codex `command`/`args` or `url`. Used once, when nothing has been laid out yet: such an entry is recorded as laid out instead of being removed
/// and added again (that could cost the owner a sign-in the engine keeps for it).
fn entry_matches(engine: &str, e: &Value, s: &McpServer) -> bool {
    let str_of = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let args: Vec<String> = e.get("args").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let map_of = |k: &str| -> HashMap<String, String> { e.get(k).and_then(|m| m.as_object()).map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default() };
    if s.transport == "stdio" {
        let env_ok = engine == "codex" || map_of("env") == s.env;
        return str_of("command") == s.command && args == s.args && env_ok;
    }
    let url_ok = match engine { "codex" => str_of("url") == s.url && s.transport == "http", _ => str_of("url") == s.url && (str_of("type").is_empty() || str_of("type") == s.transport) };
    url_ok && (engine == "codex" || map_of("headers") == s.headers)
}

fn sh(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

/// Commands of one engine profile: remove the given names (stale ones, and the changed servers before they are added
/// again), add the given servers; every add that went through prints `__ok__ <name>`. None — nothing to do, no CLI is
/// started at all.
fn script_for(env: &Env, p: &Profile, remove: &[String], servers: &[McpServer]) -> Option<String> {
    let engine = p.engine;
    let scope = match engine { "claude" => " -s user", "codex" => "", _ => return None };
    if remove.is_empty() && servers.is_empty() { return None }
    // a plain word or path as it is (the commands stay readable), anything else quoted
    let bin = env.bin(engine); let bin = if bin.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) { bin.to_string() } else { sh(bin) };
    let mut sc = String::from("set +e\n");
    // the profile's directory and nothing inherited: the login shell's profile may set any of these
    sc.push_str(&format!("unset {}\n", CONFIG_VARS.join(" ")));
    match (engine, &p.dir) { ("claude", Some(d)) => sc.push_str(&format!("export CLAUDE_CONFIG_DIR={}\n", sh(&d.to_string_lossy()))), ("codex", Some(d)) => sc.push_str(&format!("export CODEX_HOME={}\n", sh(&d.to_string_lossy()))), _ => {} }
    sc.push_str(&format!("command -v {bin} >/dev/null 2>&1 || {{ echo '__missing__'; exit 0; }}\n"));
    let mut gone: Vec<&String> = remove.iter().chain(servers.iter().map(|s| &s.name)).collect(); gone.dedup();
    for n in gone { sc.push_str(&format!("{bin} mcp remove{scope} {} >/dev/null 2>&1\n", sh(n))); }
    for s in servers {
        let name = sh(&s.name);
        let line = match (engine, s.transport.as_str()) {
            // claude: `-e` is multi-valued — after the name, before `--` (otherwise it swallows the name)
            ("claude", "stdio") => {
                let env: String = sorted(&s.env).iter().map(|(k, v)| format!(" -e {}", sh(&format!("{k}={v}")))).collect();
                format!("{bin} mcp add{scope} {name}{env} -- {} {}", sh(&s.command), s.args.iter().map(|a| sh(a)).collect::<Vec<_>>().join(" "))
            }
            ("claude", t) => {
                let hd: String = sorted(&s.headers).iter().map(|(k, v)| format!(" -H {}", sh(&format!("{k}: {v}")))).collect();
                format!("{bin} mcp add{scope} -t {t} {name} {}{hd}", sh(&s.url))
            }
            ("codex", "stdio") => {
                let env: String = sorted(&s.env).iter().map(|(k, v)| format!(" --env {}", sh(&format!("{k}={v}")))).collect();
                format!("{bin} mcp add {name}{env} -- {} {}", sh(&s.command), s.args.iter().map(|a| sh(a)).collect::<Vec<_>>().join(" "))
            }
            ("codex", "http") => format!("{bin} mcp add {name} --url {}", sh(&s.url)),
            _ => continue,
        };
        let mark = s.name.replace('"', "");
        sc.push_str(&format!("if out=$({line} 2>&1); then echo \"__ok__ {mark}\"; else echo \"__err__ {mark}: $(echo \"$out\" | tail -1)\"; fi\n"));
    }
    Some(sc)
}
fn sorted(m: &HashMap<String, String>) -> Vec<(&String, &String)> { let mut v: Vec<_> = m.iter().collect(); v.sort(); v }

/// One profile's commands may take this long in a save (a CLI that hangs is killed with its group)
#[cfg(not(test))]
const RUN_LIMIT: std::time::Duration = std::time::Duration::from_secs(90);
#[cfg(test)]
const RUN_LIMIT: std::time::Duration = std::time::Duration::from_secs(4);
/// The same before a session: shorter than what the session start waits for it (ENSURE_WAIT), so the ensure ends by its
/// own limit and kills what it started
#[cfg(not(test))]
const ENSURE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(test)]
const ENSURE_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);
const ENSURE_WAIT: std::time::Duration = std::time::Duration::from_secs(45);

/// The process group of a layout's command: killed when the wait for it is abandoned for any reason — its own limit, or
/// the caller dropping the future (bash alone would die by `kill_on_drop`; the CLI under it could still write the config
/// later, after the layout lock is gone)
struct Group(Option<i32>);
impl Group { fn done(&mut self) { self.0 = None; } }
impl Drop for Group {
    // SAFETY: plain kill(2) on the group this command leads
    fn drop(&mut self) { if let Some(pid) = self.0.take() { unsafe { libc::kill(-pid, libc::SIGKILL); } } }
}

/// The outcome of one engine profile's script: the CLI missing, the names whose add went through, the words.
struct Ran { missing: bool, ok: HashSet<String>, problems: Vec<String> }

/// The CLI runs in the layout's own home, with none of the config directory variables but the ones the script sets, in its
/// own process group: when the time is up the whole group goes (a CLI left behind could still write the config later),
/// and nothing of that run counts as done.
async fn run(env: &Env, engine: &str, script: String, limit: std::time::Duration) -> Ran {
    let mut cmd = tokio::process::Command::new("bash");
    cmd.args(["-lc", &script]).env("HOME", &env.home).current_dir(&env.home).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
    for v in CONFIG_VARS { cmd.env_remove(v); }
    for (k, v) in crate::session::engine_own_env(engine) { cmd.env(k, v); }
    let fail = |why: String| Ran { missing: false, ok: HashSet::new(), problems: vec![why] };
    let child = match cmd.spawn() { Ok(c) => c, Err(e) => return fail(format!("{engine}: {e}")) };
    let mut group = Group(child.id().map(|p| p as i32));
    let out = match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(o)) => { group.done(); o }
        Ok(Err(e)) => return fail(format!("{engine}: {e}")),
        Err(_) => return fail(t!("{engine}: no answer for {} s", limit.as_secs())),
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if text.contains("__missing__") { return Ran { missing: true, ok: HashSet::new(), problems: vec![] } }
    let ok = text.lines().filter_map(|l| l.strip_prefix("__ok__ ")).map(|n| n.trim().to_string()).collect();
    let problems = text.lines().filter_map(|l| l.strip_prefix("__err__ ")).map(str::to_string).collect();
    Ran { missing: false, ok, problems }
}

/// A server's definition, reduced to a digest: what decides whether a profile has to be touched. Maps are sorted — the
/// registry's own order must not count as a change.
fn digest(s: &McpServer) -> String {
    let canon = json!([s.name, s.transport, s.command, s.args, s.url, sorted(&s.env), sorted(&s.headers)]);
    crate::fnv1a(canon.to_string().as_bytes())
}

/// What was laid out where: per profile, a name and the digest of what was laid out under it. A digest that starts with
/// `INTENT` is what a layout was about to lay out when it began, not confirmed yet (it may have been stopped at its time
/// limit after the CLI wrote the entry): such a name is ours all the same — laid out again, replaced, removed —, never a
/// person's. An intent goes once a later layout confirms the entry or finds it absent.
type Applied = BTreeMap<String, BTreeMap<String, String>>;
const INTENT: char = '?';
/// The record of what was laid out; None — there is none yet (or it cannot be read), the first layout seeds it.
fn applied_load(env: &Env) -> Option<Applied> { std::fs::read(env.applied_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()) }
/// Written whole and renamed into place: a crash halfway leaves the old record, never half of one.
fn applied_save(env: &Env, a: &Applied) {
    let p = env.applied_path();
    if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(a).unwrap_or_default()).is_ok() { let _ = std::fs::rename(&tmp, &p); }
}
fn key(p: &Profile) -> String { format!("{}:{}", p.engine, p.id) }
/// One profile's record written into the record file, the others' as they are there (profiles are laid out side by side)
fn record_profile(env: &Env, k: &str, m: &BTreeMap<String, String>) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = ONE.lock().unwrap_or_else(|p| p.into_inner());
    let mut a = applied_load(env).unwrap_or_default();
    a.insert(k.to_string(), m.clone());
    applied_save(env, &a);
}
/// A profile's record of what is ours in its config. The kept one; when the record has no word on this profile, the
/// entries that already are the registry's servers AND carry a name of `managed` count as laid out (a profile is not laid
/// out anew for them). An intent stands only while the config's entry is the one it was written for: when the list's server
/// still has the fingerprint the intent carries, an entry that matches it is confirmed by the config, and one that does not
/// is a person's (the intent goes); when the server has changed since, the intent stands (a layout stopped at its limit).
fn done_for(env: &Env, applied: &Applied, p: &Profile, servers: &[McpServer], managed: &[String]) -> BTreeMap<String, String> {
    let managed = if p.engine == "pi" { &[] } else { managed };
    let have = configured(env, p);
    let mut m = match applied.get(&key(p)) {
        Some(m) => m.clone(),
        None => servers.iter().filter(|s| managed.contains(&s.name) && have.get(&s.name).map(|e| entry_matches(p.engine, e, s)).unwrap_or(false)).map(|s| (s.name.clone(), digest(s))).collect(),
    };
    for s in servers {
        let Some(d) = m.get(&s.name).and_then(|v| v.strip_prefix(INTENT)).map(str::to_string) else { continue };
        if d != digest(s) { continue }
        match have.get(&s.name) {
            Some(e) if entry_matches(p.engine, e, s) => { m.insert(s.name.clone(), d); }
            Some(_) => { m.remove(&s.name); }
            None => {}
        }
    }
    m
}

/// The names of `managed` that count as ours in profile `p`: all of them in a profile with no record of its own (one laid
/// out before the per-profile records, or by the older adapters); none where the profile's record exists — there the record
/// alone (done or intent) decides. None in pi's file: nothing was laid out there before the records
fn managed_for(applied: &Applied, p: &Profile, managed: &[String]) -> Vec<String> { if p.engine == "pi" || applied.contains_key(&key(p)) { Vec::new() } else { managed.to_vec() } }

/// An entry of a profile's config that a person made: the config has it, the profile's record does not show it as ours
/// (done or intent), and its name is not one of `managed` — the names the platform laid out in this workspace before the
/// per-profile records, or under the older adapters, as the registry had them at the start of this layout
fn own_entry(name: &str, has: &HashSet<String>, done: &BTreeMap<String, String>, managed: &[String]) -> bool { has.contains(name) && !done.contains_key(name) && !managed.iter().any(|n| n == name) }

/// What one engine profile needs: the names to remove (ours, no longer in the registry, still in its config), the servers
/// to (re)add (new, changed since they were laid out here, or missing from the config), the words of what is left out,
/// and the servers left out because the config holds a person's own entry of that name (such an entry is never laid over,
/// nor removed when the server leaves the list). Codex has no sse — such a server is left out without a CLI call. What is
/// removed is what the record says was laid out here (or, in a workspace from before the records, a name of the registry
/// that is not `off` for this engine now or in the list it replaces).
fn plan(engine: &str, servers: &[McpServer], off: &HashSet<String>, managed: &[String], done: &BTreeMap<String, String>, has: &HashSet<String>) -> (Vec<String>, Vec<McpServer>, Vec<String>, Vec<String>) {
    let names: HashSet<&str> = servers.iter().map(|s| s.name.as_str()).collect();
    let mut remove: Vec<String> = done.keys().chain(managed.iter().filter(|n| !off.contains(*n))).filter(|n| !names.contains(n.as_str()) && has.contains(*n)).cloned().collect();
    remove.sort(); remove.dedup();
    let (mut add, mut skipped, mut own) = (Vec::new(), Vec::new(), Vec::new());
    for s in servers {
        if engine == "codex" && s.transport == "sse" { skipped.push(t!("{}: codex does not support sse", s.name)); continue }
        if own_entry(&s.name, has, done, managed) { own.push(s.name.clone()); continue }
        if done.get(&s.name) != Some(&digest(s)) || !has.contains(&s.name) { add.push(s.clone()); }
    }
    (remove, add, skipped, own)
}

/// The words for a server left out of an engine because the engine has a person's own entry of that name
pub fn own_note(engine: &str, name: &str) -> String { t!("{} has an entry “{name}” of its own in this workspace — left as it is", match engine { "codex" => "Codex", "pi" => "pi", _ => "Claude Code" }) }
/// … and for one a pi too old to read any is left without.
fn old_pi_note(v: &str) -> String { t!("pi {v} in this workspace takes no MCP servers — pi 0.99 and newer do: update it") }

/// The servers left out of an engine's profile for a person's own entry: [{server, engine, note}], once per server and
/// engine (any of its profiles) — in `GET /v1/mcp` and in the answer of a save, for the Agents service to show
fn notes_in(env: &Env, f: &File) -> Vec<Value> {
    let applied = applied_load(env).unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    let mut out: Vec<Value> = Vec::new();
    // pi: too old for any, or a file of its own the platform does not touch — said of every server it was to get
    let of_pi = match env.pi.too_old() { Some(v) => Some(old_pi_note(v)), None if env.pi.reads() && pi_doc(&env.pi_dir.join("mcp.json")).is_none() => Some(PI_DAMAGED.to_string()), None => None };
    if let Some(note) = &of_pi { out.extend(effective_for(env, f, "pi").0.iter().map(|s| json!({ "server": s.name, "engine": "pi", "note": note }))); }
    for engine in laid_out(env) {
        if engine == "pi" && of_pi.is_some() { continue }
        let (eff, _) = effective_for(env, f, engine);
        for p in profiles(env, engine) {
            let done = done_for(env, &applied, &p, &eff, &f.managed);
            let has: HashSet<String> = configured(env, &p).into_keys().collect();
            let managed = managed_for(&applied, &p, &f.managed);
            for s in eff.iter().filter(|s| !(engine == "codex" && s.transport == "sse")) {
                if own_entry(&s.name, &has, &done, &managed) { seen.insert((s.name.clone(), engine)); }
            }
        }
    }
    out.extend(seen.into_iter().map(|(name, engine)| json!({ "server": name, "engine": engine, "note": own_note(engine, &name) })));
    out
}

/// One engine profile laid out: (words, added, removed) and its new record — only what the CLI said and the config shows
/// is done; what was about to be laid out is written down as an intent before the CLI starts, and stays one while the
/// config holds it unconfirmed (a run stopped at its limit), so it is never taken for a person's entry.
async fn layout_one(env: &Env, p: &Profile, servers: &[McpServer], off: &HashSet<String>, managed: &[String], done: BTreeMap<String, String>, limit: std::time::Duration) -> ((String, usize, usize), BTreeMap<String, String>) {
    let has: HashSet<String> = configured(env, p).into_keys().collect();
    let (remove, add, skipped, _own) = plan(p.engine, servers, off, managed, &done, &has);
    let names: HashSet<&str> = servers.iter().map(|s| s.name.as_str()).collect();
    // (pi: nothing is run, its file is written)
    let of_pi = p.engine == "pi";
    let Some(script) = (if of_pi { (!remove.is_empty() || !add.is_empty()).then(String::new) } else { script_for(env, p, &remove, &add) }) else {
        // nothing to touch; names gone from the registry and from the config are forgotten
        let mut m = done; m.retain(|n, _| names.contains(n.as_str()));
        return ((if skipped.is_empty() { "ok".into() } else { skipped.join("; ") }, 0, 0), m);
    };
    let mut m = done;
    for s in &add { m.insert(s.name.clone(), format!("{INTENT}{}", digest(s))); }
    record_profile(env, &key(p), &m);
    let ran = if of_pi { write_pi(&config_file(env, p), &remove, &add) } else { run(env, p.engine, script, limit).await };
    let now: HashSet<String> = configured(env, p).into_keys().collect();
    // removed: what is really gone; added: what the CLI said it added and the config shows; an intent the config holds
    // unconfirmed stays one, an intent the config does not hold goes
    for n in &remove { if !now.contains(n) { m.remove(n); } }
    m.retain(|n, _| names.contains(n.as_str()) || now.contains(n));
    let mut added = 0;
    for s in &add {
        if ran.ok.contains(&s.name) && now.contains(&s.name) { m.insert(s.name.clone(), digest(s)); added += 1; }
        else if !now.contains(&s.name) { m.remove(&s.name); }
    }
    if ran.missing { return ((t!("not installed").into(), 0, 0), m) }
    let mut words = ran.problems; words.extend(skipped);
    ((if words.is_empty() { "ok".into() } else { words.join("; ").chars().take(300).collect() }, added, remove.iter().filter(|n| !now.contains(*n)).count()), m)
}

/// One layout at a time per home: a save and the ensures before sessions must not run their CLIs over each other (one
/// home in a workspace; the tests have one each).
static LAYOUTS: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, std::sync::Arc<tokio::sync::Mutex<()>>>>> = std::sync::OnceLock::new();
fn layout_lock(env: &Env) -> std::sync::Arc<tokio::sync::Mutex<()>> { LAYOUTS.get_or_init(Default::default).lock().unwrap().entry(env.home.clone()).or_default().clone() }
/// How many CLIs run at once (each is a Node process of a few hundred MB; a live server has frozen from memory
/// pressure)
const PARALLEL: usize = 2;

/// Save the list (and the switch, when given) and roll it out to every engine profile. An error only from validation;
/// engine problems come back in `applied`. `keep` — names whose entry stays as this registry has it now, whatever the
/// list carries for them: present — kept as it is, absent — not added (the Agents service lays its list out with the
/// platform's `browser` kept, so a toggle of the agent's browser in between is not undone).
pub async fn save(servers: Vec<McpServer>, bridge: Option<bool>, keep: &[String]) -> Result<Value, String> { look_at_pi().await; save_keep_in(&Env::workspace(), servers, bridge, keep).await }

#[cfg(test)]
pub async fn save_in(env: &Env, servers: Vec<McpServer>, bridge: Option<bool>) -> Result<Value, String> { save_keep_in(env, servers, bridge, &[]).await }

pub async fn save_keep_in(env: &Env, servers: Vec<McpServer>, bridge: Option<bool>, keep: &[String]) -> Result<Value, String> {
    if keep.is_empty() { validate(&servers)?; }
    let lock = layout_lock(env); let _one = lock.lock().await;
    // a damaged registry is replaced only by a whole list: what to keep of it cannot be known
    let prev = match env.read() { Ok(f) => f, Err(e) if !keep.is_empty() => return Err(e), Err(_) => File::default() };
    let servers = if keep.is_empty() { servers } else {
        let mut l: Vec<McpServer> = servers.into_iter().filter(|s| !keep.contains(&s.name)).collect();
        l.extend(prev.servers.iter().filter(|s| keep.contains(&s.name)).cloned());
        validate(&l)?;
        l
    };
    save_locked(env, prev, servers, bridge).await
}

/// A change of the list as it is now, under the layout lock (agentd browser.rs: the agent's browser on or off): `f`
/// changes it and says whether it did. → the outcome of the save, None — nothing changed.
pub async fn edit(f: impl FnOnce(&mut Vec<McpServer>) -> bool) -> Result<Option<Value>, String> { look_at_pi().await; edit_in(&Env::workspace(), f).await }
pub async fn edit_in(env: &Env, f: impl FnOnce(&mut Vec<McpServer>) -> bool) -> Result<Option<Value>, String> {
    let lock = layout_lock(env); let _one = lock.lock().await;
    let prev = env.read()?;
    let mut list = prev.servers.clone();
    if !f(&mut list) { return Ok(None) }
    validate(&list)?;
    save_locked(env, prev, list, None).await.map(Some)
}

/// The save itself (the caller holds the layout lock; `prev` — the registry it replaces)
async fn save_locked(env: &Env, prev: File, servers: Vec<McpServer>, bridge: Option<bool>) -> Result<Value, String> {
    // `managed` never gains a name (what is laid out from now on is tracked by the per-profile records); a name leaves it
    // with its server
    let f = File { servers: servers.clone(), managed: prev.managed.iter().filter(|n| servers.iter().any(|s| &s.name == *n)).cloned().collect(), bridge: bridge.unwrap_or(prev.bridge) };
    if let Some(d) = env.registry().parent() { let _ = std::fs::create_dir_all(d); }
    let tmp = env.registry().with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&f).unwrap_or_default()).and_then(|_| std::fs::rename(&tmp, env.registry())).map_err(|e| t!("writing {}: {e}", env.registry().display()))?;
    let all: Vec<Profile> = laid_out(env).into_iter().flat_map(|e| profiles(env, e)).collect();
    let applied = applied_load(env).unwrap_or_default();
    // decided once, before any profile writes the record file
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(PARALLEL));
    let handles: Vec<_> = all.iter().map(|p| {
        let (eff, mut off) = effective_for(env, &f, p.engine);
        // a name that was off for this engine in the list being replaced was never ours in its profiles either
        off.extend(prev.servers.iter().filter(|s| !gets(p.engine, s)).map(|s| s.name.clone()));
        let (env, managed, p, done, gate) = (env.clone(), managed_for(&applied, p, &prev.managed), p.clone(), done_for(env, &applied, p, &eff, &prev.managed), gate.clone());
        tokio::spawn(async move { let _slot = gate.acquire_owned().await; let (r, m) = layout_one(&env, &p, &eff, &off, &managed, done, RUN_LIMIT).await; (p, r, m) })
    }).collect();
    let mut results: Vec<(Profile, (String, usize, usize))> = Vec::new();
    for h in handles { if let Ok((p, r, m)) = h.await { record_profile(env, &key(&p), &m); results.push((p, r)); } }
    let mut words = serde_json::Map::new();
    for e in laid_out(env) {
        let mine: Vec<&(Profile, (String, usize, usize))> = results.iter().filter(|r| r.0.engine == e).collect();
        let ok = mine.iter().filter(|r| r.1 .0 == "ok").count();
        let label = match e { "claude" => "Claude", "codex" => "Codex", _ => "pi" };
        let text = if mine.len() <= 1 { mine.first().map(|r| r.1 .0.clone()).unwrap_or_default() }
            else if mine.iter().all(|r| crate::i18n::WORDS.is(&r.1 .0, "not installed")) { t!("not installed").into() }
            else if ok == mine.len() { t!("ok · {label} profiles: {ok}") }
            else { t!("ok in {ok} of {} {label} profiles; {}", mine.len(), mine.iter().filter(|r| r.1 .0 != "ok").map(|r| format!("{}: {}", r.0.id, r.1 .0)).collect::<Vec<_>>().join("; ")).chars().take(300).collect() };
        words.insert(e.to_string(), json!(text));
    }
    if let Some(v) = env.pi.too_old() { words.insert("pi".into(), json!(old_pi_note(v))); }
    bridge_note(&mut words, &f);
    let layout: Vec<Value> = results.iter().map(|(p, (r, a, d))| json!({ "engine": p.engine, "profile": p.id, "result": r, "added": a, "removed": d })).collect();
    Ok(json!({ "servers": servers, "bridge": f.bridge, "applied": words, "layout": layout, "engines": engine_counts_in(env), "notes": notes_in(env, &f) }))
}

/// The checks of a list before anything is written or run.
fn validate(servers: &[McpServer]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for s in servers {
        if !valid_name(&s.name) { return Err(said!("the name “{}” must be Latin letters, digits, “-”, “_”, “.”, up to 64 characters, beginning with a letter or a digit", s.name).into()) }
        if !seen.insert(s.name.clone()) { return Err(said!("the name “{}” is there twice", s.name).into()) }
        match s.transport.as_str() {
            "stdio" => if s.command.trim().is_empty() { return Err(said!("{}: a command is needed", s.name).into()) },
            "http" | "sse" => if !(s.url.starts_with("http://") || s.url.starts_with("https://")) { return Err(said!("{}: the address must begin with http:// or https://", s.name).into()) },
            t => return Err(said!("{}: unknown transport “{t}”", s.name).into()),
        }
        if s.brand && s.transport == "stdio" { return Err(said!("{}: connecting as the installation is only for http and sse", s.name).into()) }
        if s.off.len() > 16 || s.off.iter().any(|e| e.is_empty() || e.len() > 32 || !e.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')) { return Err(said!("{}: the list of engines without the server must be short names of engines", s.name).into()) }
    }
    Ok(())
}

/// The layout's outcome says in words what a branded server became: the bridge for every engine that gets it while the
/// switch is on.
fn bridge_note(applied: &mut serde_json::Map<String, Value>, f: &File) {
    if !f.bridge { return }
    for (engine, v) in applied.iter_mut() {
        let ours: Vec<&str> = f.servers.iter().filter(|s| s.brand && gets(engine, s)).map(|s| s.name.as_str()).collect();
        if ours.is_empty() { continue }
        let Some(cur) = v.as_str().filter(|t| t.starts_with("ok")).map(str::to_string) else { continue };
        *v = json!(t!("{cur} · {} — through the installation's bridge", ours.join(", ")));
    }
}

type Stamp = Vec<Option<(std::time::SystemTime, u64)>>;
fn stamp_of(paths: &[PathBuf]) -> Stamp { paths.iter().map(|p| std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())))).collect() }
/// The last ensure of each profile that found or left nothing to do: the registry, the record and the profile's config as
/// they were then. Unchanged — nothing is read.
static ENSURED: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Stamp>>> = std::sync::OnceLock::new();

/// Make one profile have the registry's servers — right before a session starts in it: accounts appear after the registry
/// was saved. Cheap when nothing changed: three `stat`s; when a file did change — the three files are read and compared,
/// and a CLI runs only for a server that is missing or changed. A save in progress is not waited for (the session starts
/// at once; the save lays this profile out itself). Returns the words of the layout when it ran.
pub async fn ensure_in(env: &Env, p: &Profile) -> Option<String> {
    let paths = [env.registry(), env.applied_path(), config_file(env, p)];
    let ck = format!("{}#{}", env.applied_path().display(), key(p));
    let cache = ENSURED.get_or_init(Default::default);
    if cache.lock().unwrap().get(&ck) == Some(&stamp_of(&paths)) { return None }
    let lock = layout_lock(env); let Ok(_one) = lock.try_lock() else { return None };
    // a damaged registry lays nothing out and takes nothing away: it is not "no servers"
    let Ok(f) = env.read() else { return None };
    let (eff, off) = effective_for(env, &f, p.engine);
    let k = key(p);
    let applied = applied_load(env).unwrap_or_default();
    let ran = if eff.is_empty() && applied.get(&k).map(|m| m.is_empty()).unwrap_or(true) { None } else {
        let ((words, added, removed), m) = layout_one(env, p, &eff, &off, &managed_for(&applied, p, &f.managed), done_for(env, &applied, p, &eff, &f.managed), ENSURE_LIMIT).await;
        // written also when it equals what was there: the layout may have written intents in between
        if applied_load(env).and_then(|a| a.get(&k).cloned()).as_ref() != Some(&m) { record_profile(env, &k, &m); }
        (added + removed > 0 || words != "ok").then(|| format!("profile {} {}: {words}", p.engine, p.id))
    };
    cache.lock().unwrap().insert(ck, stamp_of(&paths));
    ran
}

/// The ensure for a session about to start: its config directory variable names the profile. Never holds the start for
/// long and never fails it — a server that could not be laid out shows up in "Settings → MCP".
pub async fn ensure_for_session(engine: &'static str, config_dir: Option<&str>) {
    if engine == "pi" { look_at_pi().await; }
    let env = Env::workspace();
    if !laid_out(&env).contains(&engine) { return }
    let Some(p) = profile_of(&env, engine, config_dir) else { return };
    match tokio::time::timeout(ENSURE_WAIT, ensure_in(&env, &p)).await {
        Ok(Some(words)) => tracing::info!("MCP before the session: {words}"),
        Ok(None) => {}
        Err(_) => tracing::warn!("MCP before the session: laying it out into the profile {} {} did not fit in {} s — the session starts without it", engine, p.id, ENSURE_WAIT.as_secs()),
    }
}

/// Server health via `claude mcp list`: the CLI connects to each one itself — "✔ Connected", "⚠ Needs authentication", "✘
/// Failed to connect — …"; parsing the "name: … (TRANSPORT) - status" line. 30 s cache: the check is not fast.
#[derive(Debug, Clone, serde::Serialize)]
pub struct McpHealth { pub name: String, pub transport: String, pub status: String, pub detail: String }
static HEALTH_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, Vec<McpHealth>)>>> = std::sync::OnceLock::new();
pub fn parse_health(out: &str) -> Vec<McpHealth> {
    let mut v = Vec::new();
    for line in out.lines() {
        let l = line.trim();
        let Some((name, rest)) = l.split_once(": ") else { continue };
        if name.is_empty() || name.contains(' ') { continue }
        let Some((left, st)) = rest.rsplit_once(" - ") else { continue };
        let transport = left.rsplit_once(" (").and_then(|(_, t)| t.strip_suffix(')')).unwrap_or("").to_lowercase();
        let st = st.trim();
        let status = if st.starts_with('✔') || st.starts_with('✓') || st.to_lowercase().contains("connected") && !st.to_lowercase().contains("failed") { "ok" }
            else if st.to_lowercase().contains("auth") { "auth" } else if st.starts_with('✘') || st.starts_with('✗') || st.to_lowercase().contains("fail") { "fail" } else { "unknown" };
        let detail = st.trim_start_matches(['✔', '✓', '✘', '✗', '⚠', ' ']).to_string();
        v.push(McpHealth { name: name.to_string(), transport, status: status.into(), detail });
    }
    v
}
pub async fn health(refresh: bool) -> Vec<McpHealth> {
    let cache = HEALTH_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if !refresh { if let Some((t, v)) = cache.lock().unwrap().as_ref() { if t.elapsed() < std::time::Duration::from_secs(30) { return v.clone() } } }
    let out = tokio::time::timeout(std::time::Duration::from_secs(120), crate::session::claude_quiet(&mut tokio::process::Command::new("bash")).args(["-lc", "claude mcp list 2>&1"]).output()).await;
    let text = match out { Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).to_string(), Ok(Err(e)) => { tracing::warn!("mcp list: {e}"); String::new() } Err(_) => { tracing::warn!("mcp list: timed out after 120 s"); String::new() } };
    let v = parse_health(&text);
    *cache.lock().unwrap() = Some((std::time::Instant::now(), v.clone()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcptest;

    fn env0() -> Env { Env { home: PathBuf::from("/home/coder"), claude: "claude".into(), codex: "codex".into(), bridge_exe: "/usr/local/bin/cloudos-agentd".into(), bridge_socket: PathBuf::from("/home/coder/.cloudos/agentd/mcp-bridge.sock"), claude_default_dir: None, pi_dir: PathBuf::from("/home/coder/.pi/agent"), pi: Pi::Absent } }
    fn def(engine: &'static str) -> Profile { Profile { engine, id: DEFAULT_PROFILE.into(), dir: None } }
    fn http(name: &str, url: &str, brand: bool) -> McpServer {
        McpServer { name: name.into(), transport: "http".into(), url: url.into(), headers: HashMap::from([("X-Team".to_string(), "core".to_string()), ("X-Env".to_string(), "prod".to_string())]), brand, ..Default::default() }
    }
    fn stdio() -> McpServer { McpServer { name: "echo".into(), transport: "stdio".into(), command: "npx".into(), args: vec!["-y".into(), "@x/mcp".into()], env: HashMap::from([("K".to_string(), "v w".to_string()), ("A".to_string(), "1".to_string())]), ..Default::default() } }

    #[test]
    fn scripts_and_formats() {
        assert!(valid_name("context7") && valid_name("fs_tools.v2") && valid_name("7ctx") && !valid_name("bad name") && !valid_name("") && !valid_name("-help") && !valid_name("--x") && !valid_name(".") && !valid_name("..") && !valid_name("_a"));
        let e = env0(); let (s, h) = (stdio(), http("ctx", "https://mcp.example.com/mcp", false));
        let c = script_for(&e, &def("claude"), &["old".into()], &[s.clone(), h.clone()]).unwrap();
        assert!(c.contains("claude mcp remove -s user 'old'") && c.contains("claude mcp add -s user 'echo' -e 'A=1' -e 'K=v w' -- 'npx' '-y' '@x/mcp'") && c.contains("claude mcp add -s user -t http 'ctx' 'https://mcp.example.com/mcp' -H 'X-Env: prod' -H 'X-Team: core'"), "{c}");
        assert!(c.contains("then echo \"__ok__ echo\"") && c.contains("__err__ ctx:"), "every add marks itself: {c}");
        // nothing inherited, even for the default profile; the unset comes before any CLI
        assert!(c.starts_with("set +e\nunset CLAUDE_CONFIG_DIR CODEX_HOME XDG_CONFIG_HOME\ncommand -v claude"), "{c}");
        let x = script_for(&e, &def("codex"), &[], &[s.clone(), h.clone()]).unwrap();
        assert!(x.contains("codex mcp add 'echo' --env 'A=1' --env 'K=v w' -- 'npx' '-y' '@x/mcp'") && x.contains("codex mcp add 'ctx' --url 'https://mcp.example.com/mcp'"));
        // Gemini CLI is retired: nothing is laid out for it
        assert!(script_for(&e, &def("gemini"), &[], &[s.clone()]).is_none());
        // profiles: an account's directory, and the workspace's own default directory
        let acc = Profile { engine: "codex", id: "codex-1".into(), dir: Some(PathBuf::from("/home/coder/.cloudos/accounts/codex-1")) };
        assert!(script_for(&e, &acc, &[], &[h.clone()]).unwrap().contains("unset CLAUDE_CONFIG_DIR CODEX_HOME XDG_CONFIG_HOME\nexport CODEX_HOME='/home/coder/.cloudos/accounts/codex-1'\n"));
        let own = Env { claude_default_dir: Some(PathBuf::from("/home/coder/.claude-own")), ..env0() };
        let p = profiles(&own, "claude").remove(0);
        assert_eq!(config_file(&own, &p), PathBuf::from("/home/coder/.claude-own/.claude.json"));
        assert!(script_for(&own, &p, &[], &[h.clone()]).unwrap().contains("export CLAUDE_CONFIG_DIR='/home/coder/.claude-own'"));
        assert!(script_for(&e, &def("claude"), &[], &[]).is_none(), "nothing to do — no CLI");
        assert_eq!(sh("it's"), "'it'\\''s'");
        // a branded server is the bridge while the switch is on, the server itself otherwise
        let b = http("atlassian", "https://mcp.atlassian.com/v2/mcp", true);
        let on = effective(&e, &b, true);
        assert_eq!((on.transport.as_str(), on.command.as_str(), on.args.clone()), ("stdio", "/usr/local/bin/cloudos-agentd", vec!["--mcp-bridge".to_string(), "atlassian".into(), "--mcp-socket".into(), "/home/coder/.cloudos/agentd/mcp-bridge.sock".into()]));
        assert!(on.url.is_empty() && on.headers.is_empty(), "nothing of the remote server reaches an engine");
        assert_eq!(effective(&e, &b, false).url, "https://mcp.atlassian.com/v2/mcp");
        assert_eq!(digest(&http("a", "u", false)), digest(&http("a", "u", false)));
        let j: Value = serde_json::to_value([b.clone(), http("plain", "https://p.example/mcp", false)]).unwrap();
        assert_eq!(j[0]["brand"], json!(true)); assert!(j[1].get("brand").is_none());
        assert!(validate(&[McpServer { brand: true, ..stdio() }]).unwrap_err().contains("only for http and sse"));
        assert!(validate(&[McpServer { name: "-rf".into(), ..stdio() }]).unwrap_err().contains("beginning with a letter or a digit"));
    }

    #[test]
    fn config_entries_are_read_as_the_engines_write_them() {
        let t = "model = \"x\"\n[mcp_servers.echo]\ncommand = \"npx\"\nargs = [\"-y\", \"@x/mcp\", \"a,b\"]\n[mcp_servers.echo.env]\nK = \"v\"\n[mcp_servers.\"fs.v2\"]\nurl = \"https://fs.example/mcp\"\n[mcp_servers.\"fs.v2\".env]\nA = \"1\"\n[profiles.x]\ncommand = \"no\"\n";
        let m = codex_entries(t);
        assert_eq!(m.keys().cloned().collect::<Vec<_>>(), vec!["echo", "fs.v2"]);
        assert_eq!(m["echo"], json!({ "command": "npx", "args": ["-y", "@x/mcp", "a,b"] }));
        assert_eq!(m["fs.v2"], json!({ "url": "https://fs.example/mcp" }));
        let s = stdio();
        assert!(entry_matches("claude", &json!({ "type": "stdio", "command": "npx", "args": ["-y", "@x/mcp"], "env": { "K": "v w", "A": "1" } }), &s));
        assert!(!entry_matches("claude", &json!({ "type": "stdio", "command": "npx", "args": ["-y", "@x/other"], "env": { "K": "v w", "A": "1" } }), &s));
        assert!(!entry_matches("claude", &json!({ "type": "stdio", "command": "npx", "args": ["-y", "@x/mcp"] }), &s), "env differs");
        let h = http("ctx", "https://mcp.example.com/mcp", false);
        assert!(entry_matches("claude", &json!({ "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "X-Team": "core", "X-Env": "prod" } }), &h));
        assert!(entry_matches("codex", &json!({ "url": "https://mcp.example.com/mcp" }), &h));
        assert!(!entry_matches("claude", &json!({ "type": "sse", "url": "https://mcp.example.com/mcp", "headers": {} }), &h));
    }

    /// (engine, profile directory name or "-", verb, server) of every call
    fn calls(h: &mcptest::Home) -> Vec<(String, String, String, String)> {
        h.calls().into_iter().map(|(e, d, a)| {
            let w: Vec<&str> = a.split_whitespace().collect();
            let name = w.iter().skip(2).scan(false, |skip, x| { let r = if *skip { None } else { Some(*x) }; *skip = matches!(*x, "-s" | "-t" | "-e" | "-H" | "--url" | "--env"); Some(r) }).flatten().find(|x| !x.starts_with('-')).unwrap_or("").to_string();
            (e, if d == "-" { d } else { Path::new(&d).file_name().unwrap().to_string_lossy().into_owned() }, w.get(1).copied().unwrap_or("").to_string(), name)
        }).collect()
    }

    /// Every profile of every engine gets the registry (the old gap: sessions of an account saw no servers); a branded
    /// server is the bridge while the switch is on; a save touches a server in a profile only when it changed or is missing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_profile_and_only_what_changed() {
        let h = mcptest::home();
        let (a, b, cx) = (h.account("claude-aaaa1111"), h.account("claude-bbbb2222"), h.account("codex-cccc3333"));
        std::fs::create_dir_all(h.path().join("outside")).unwrap();
        std::os::unix::fs::symlink(h.path().join("outside"), h.path().join(".cloudos/accounts/claude-link")).unwrap();
        std::fs::write(h.path().join(".cloudos/accounts/claude-file"), b"x").unwrap();
        let ids = |e: &'static str| profiles(&h.env, e).into_iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids("claude"), vec!["default", "claude-aaaa1111", "claude-bbbb2222"], "real claude-* directories only");
        assert_eq!(ids("codex"), vec!["default", "codex-cccc3333"]);
        let atl = http("atlassian", "https://mcp.atlassian.com/v2/mcp", true);
        let r = save_in(&h.env, vec![stdio(), atl.clone()], Some(true)).await.unwrap();
        assert_eq!(r["applied"]["claude"], json!("ok · Claude profiles: 3 · atlassian — through the installation's bridge"), "{r}");
        assert_eq!(r["applied"]["codex"], json!("ok · Codex profiles: 2 · atlassian — through the installation's bridge"));
        assert!(r["applied"].get("gemini").is_none() && r["engines"].get("gemini").is_none() && !h.path().join(".gemini").exists(), "the retired Gemini CLI gets nothing: {r}");
        let sock = h.path().join(".cloudos/agentd/mcp-bridge.sock").to_string_lossy().into_owned();
        for d in [None, Some(a.as_path()), Some(b.as_path())] {
            let e = h.claude_entries(d);
            assert_eq!(e["atlassian"], json!({ "type": "stdio", "command": "/usr/local/bin/cloudos-agentd", "args": ["--mcp-bridge", "atlassian", "--mcp-socket", sock], "env": {} }), "{d:?}");
            assert_eq!(e["echo"]["command"], json!("npx"));
        }
        for d in [None, Some(cx.as_path())] { let t = h.codex_text(d); assert!(t.contains("[mcp_servers.atlassian]\ncommand = \"/usr/local/bin/cloudos-agentd\"") && t.contains("[mcp_servers.echo]"), "{d:?}: {t}"); }
        assert!(!h.codex_text(None).contains("mcp.atlassian.com"), "no engine gets the remote address of a bridged server");
        // the same list again: no CLI at all
        h.clear();
        save_in(&h.env, vec![stdio(), atl.clone()], None).await.unwrap();
        assert!(h.calls().is_empty(), "unchanged servers are not touched: {:?}", h.calls());
        // the switch off: the branded server becomes the server itself everywhere, nothing else is touched
        let r = save_in(&h.env, vec![stdio(), atl.clone()], Some(false)).await.unwrap();
        let c = calls(&h);
        assert!(c.iter().all(|x| x.3 == "atlassian") && c.iter().filter(|x| x.2 == "add").count() == 5, "{c:?}");
        assert_eq!(h.claude_entries(Some(&b))["atlassian"]["url"], json!("https://mcp.atlassian.com/v2/mcp"));
        assert_eq!((r["bridge"].as_bool(), r["applied"]["codex"].as_str()), (Some(false), Some("ok · Codex profiles: 2")));
        // lost from one profile (removed by hand): only there it comes back
        assert!(h.cli("claude").args(["mcp", "remove", "-s", "user", "echo"]).env("CLAUDE_CONFIG_DIR", &a).status().unwrap().success());
        h.clear();
        save_in(&h.env, vec![stdio(), atl.clone()], None).await.unwrap();
        assert_eq!(calls(&h).iter().filter(|x| x.2 == "add").map(|x| (x.1.clone(), x.3.clone())).collect::<Vec<_>>(), vec![("claude-aaaa1111".to_string(), "echo".to_string())]);
        // taken out of the registry: removed everywhere, nothing added
        h.clear();
        save_in(&h.env, vec![atl.clone()], None).await.unwrap();
        let c = calls(&h);
        assert!(c.iter().all(|x| x.2 == "remove" && x.3 == "echo") && c.len() == 5, "{c:?}");
        for d in [None, Some(a.as_path()), Some(b.as_path())] { assert_eq!(h.claude_names(d), vec!["atlassian"]); }
        // a failed add is not recorded: the next save tries it again, and says where it failed
        std::fs::write(h.path().join("fake-fail-claude-echo"), b"").unwrap(); h.clear();
        let r = save_in(&h.env, vec![atl.clone(), stdio()], None).await.unwrap();
        assert!(r["applied"]["claude"].as_str().unwrap().starts_with("ok in 0 of 3 Claude profiles; default: echo: boom"), "{}", r["applied"]["claude"]);
        std::fs::remove_file(h.path().join("fake-fail-claude-echo")).unwrap(); h.clear();
        save_in(&h.env, vec![atl, stdio()], None).await.unwrap();
        assert_eq!(calls(&h).iter().filter(|x| x.0 == "claude" && x.2 == "add").count(), 3);
        // the record is written whole: no temp file left beside it
        assert!(h.path().join(".cloudos/mcp-applied.json").exists() && !h.path().join(".cloudos/mcp-applied.json.tmp").exists());
    }

    /// A CLI that hangs: its whole process group is killed, nothing of the run counts as done, the next save tries again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hung_cli_is_killed_with_its_group_and_nothing_is_recorded() {
        let h = mcptest::home();
        std::fs::write(h.path().join("fake-hang-codex"), b"").unwrap();
        let r = save_in(&h.env, vec![stdio()], None).await.unwrap();
        assert!(r["applied"]["codex"].as_str().unwrap().contains("no answer"), "{r}");
        let pid: i32 = std::fs::read_to_string(h.path().join("fake-hang-pid")).unwrap().trim().parse().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!Path::new(&format!("/proc/{pid}")).exists() || std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|s| s.contains(") Z ")).unwrap_or(true), "the CLI under bash is gone too");
        std::fs::remove_file(h.path().join("fake-hang-codex")).unwrap(); h.clear();
        save_in(&h.env, vec![stdio()], None).await.unwrap();
        assert_eq!(calls(&h).iter().filter(|x| x.0 == "codex" && x.2 == "add").count(), 1, "codex is tried again");
        assert!(calls(&h).iter().all(|x| x.0 == "codex"), "the others were done the first time");
    }

    /// The first layout of an installation whose configs already have entries the platform did not lay out (no name of
    /// `managed`): they are the person's, matching the registry's server or not — left as they are, never removed and added
    /// again; the engine that has none gets the server; a record that cannot be read changes nothing of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_first_layout_keeps_what_is_already_there() {
        let h = mcptest::home();
        let ctx = http("ctx", "https://mcp.example.com/mcp", false);
        let add = |args: &[&str]| assert!(h.cli("claude").args(args).status().unwrap().success());
        add(&["mcp", "add", "-s", "user", "-t", "http", "ctx", "https://mcp.example.com/mcp", "-H", "X-Team: core", "-H", "X-Env: prod"]);
        add(&["mcp", "add", "-s", "user", "echo", "-e", "K=v w", "--", "npx", "-y", "@x/old"]);
        h.clear();
        save_in(&h.env, vec![ctx.clone(), stdio()], None).await.unwrap();
        let c = calls(&h);
        assert!(!c.iter().any(|x| x.0 == "claude" && x.3 == "ctx"), "the matching entry is kept as it is: {c:?}");
        assert!(!c.iter().any(|x| x.0 == "claude" && x.3 == "echo"), "a different one is the person's own, not laid over: {c:?}");
        assert_eq!(h.claude_entries(None)["echo"]["args"], json!(["-y", "@x/old"]));
        assert!(c.iter().any(|x| x.0 == "codex" && x.2 == "add" && x.3 == "echo"), "Codex, which has none, gets it: {c:?}");
        std::fs::write(h.path().join(".cloudos/mcp-applied.json"), b"{ broken").unwrap(); h.clear();
        save_in(&h.env, vec![ctx, stdio()], None).await.unwrap();
        assert!(h.calls().is_empty(), "a broken record is seeded from the configs, not treated as nothing laid out: {:?}", h.calls());
    }

    /// A record that knows one profile only (an account's first session wrote it): the next save seeds the others from what
    /// they already hold — the default profile's matching entries are left alone, no CLI runs for them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_profile_missing_from_the_record_is_seeded_not_redone() {
        let h = mcptest::home();
        let acc = h.account("claude-aaaa1111");
        let ctx = http("ctx", "https://mcp.example.com/mcp", false);
        // the default profile holds the server already (the owner added it, or an older layout did)
        std::fs::write(h.path().join(".claude.json"), json!({ "mcpServers": { "ctx": { "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "X-Team": "core", "X-Env": "prod" } } } }).to_string()).unwrap();
        std::fs::write(h.path().join(".cloudos/mcp.json"), json!({ "servers": [ctx], "managed": ["ctx"] }).to_string()).unwrap();
        // the account's first session: its ensure writes a record with its own key only
        let pa = profile_of(&h.env, "claude", Some(acc.to_str().unwrap())).unwrap();
        ensure_in(&h.env, &pa).await;
        let rec: Value = serde_json::from_slice(&std::fs::read(h.path().join(".cloudos/mcp-applied.json")).unwrap()).unwrap();
        assert!(rec.get("claude:claude-aaaa1111").is_some() && rec.get("claude:default").is_none(), "{rec}");
        let before = h.claude_entries(None)["ctx"].clone();
        h.clear();
        save_in(&h.env, vec![http("ctx", "https://mcp.example.com/mcp", false)], None).await.unwrap();
        assert!(!h.calls().iter().any(|c| c.0 == "claude" && c.1 == "-"), "no CLI for the default profile: {:?}", h.calls());
        assert_eq!(h.claude_entries(None)["ctx"], before, "its entry is left as it was");
    }

    /// A CLI that hangs under the ensure before a session: the ensure ends by its own limit (shorter than the session's
    /// wait) and the CLI is gone; a caller that gives up earlier (drops the future) leaves nothing running either.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hung_cli_under_an_ensure_is_gone_when_it_returns() {
        assert!(ENSURE_LIMIT < ENSURE_WAIT);
        let h = mcptest::home();
        std::fs::write(h.path().join(".cloudos/mcp.json"), json!({ "servers": [stdio()], "managed": ["echo"] }).to_string()).unwrap();
        std::fs::write(h.path().join("fake-hang-claude"), b"").unwrap();
        let gone = |pid: i32| !Path::new(&format!("/proc/{pid}")).exists() || std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|s| s.contains(") Z ")).unwrap_or(true);
        let pid_of = || -> i32 { std::fs::read_to_string(h.path().join("fake-hang-pid")).unwrap().trim().parse().unwrap() };
        let p = profiles(&h.env, "claude").remove(0);
        let t = std::time::Instant::now();
        let words = ensure_in(&h.env, &p).await;
        assert!(t.elapsed() < ENSURE_LIMIT + std::time::Duration::from_secs(2) && words.unwrap_or_default().contains("no answer"));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(gone(pid_of()), "the hung CLI went with the ensure");
        // abandoned from outside, earlier than the ensure's own limit
        std::fs::remove_file(h.path().join("fake-hang-pid")).unwrap();
        let other = h.account("claude-bbbb2222"); let q = profile_of(&h.env, "claude", Some(other.to_str().unwrap())).unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_millis(1200), ensure_in(&h.env, &q)).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(gone(pid_of()), "the CLI went with the dropped future, not only its bash");
    }

    /// A profile that appears after the save gets the servers right before its first session; then nothing is run again
    /// until something changes; a save in progress is not waited for.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ensure_before_a_session() {
        let h = mcptest::home();
        h.account("claude-aaaa1111");
        let atl = http("atlassian", "https://mcp.atlassian.com/v2/mcp", true);
        save_in(&h.env, vec![stdio(), atl.clone()], Some(true)).await.unwrap();
        let (late, late_cx) = (h.account("claude-late0001"), h.account("codex-late0002"));
        h.clear();
        let p = profile_of(&h.env, "claude", Some(&format!("{}/", late.display()))).expect("the account's directory is a profile");
        let words = ensure_in(&h.env, &p).await;
        assert!(words.as_deref().unwrap_or("").contains("profile claude claude-late0001: ok"), "{words:?}");
        let c = calls(&h);
        assert!(c.len() == 4 && c.iter().all(|x| x.0 == "claude" && x.1 == "claude-late0001"), "only the new profile is touched: {c:?}");
        let q = profile_of(&h.env, "codex", Some(late_cx.to_str().unwrap())).unwrap();
        h.clear(); ensure_in(&h.env, &q).await;
        assert!(calls(&h).iter().all(|x| x.0 == "codex" && x.1 == "codex-late0002") && h.codex_text(Some(&late_cx)).contains("--mcp-bridge"));
        // nothing changed: nothing read, nothing run
        h.clear();
        assert_eq!(ensure_in(&h.env, &p).await, None); assert!(h.calls().is_empty());
        // Claude rewrote its config (its own keys): read and compared, still no CLI
        let f = late.join(".claude.json"); let mut v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap(); v["numStartups"] = json!(7); std::fs::write(&f, v.to_string()).unwrap();
        assert_eq!(ensure_in(&h.env, &p).await, None); assert!(h.calls().is_empty());
        // while a save holds the layout, the ensure does not wait for it
        let other = h.account("claude-busy0003"); let busy = profile_of(&h.env, "claude", Some(other.to_str().unwrap())).unwrap();
        { let lock = layout_lock(&h.env); let _held = lock.lock().await; let t = std::time::Instant::now(); assert_eq!(ensure_in(&h.env, &busy).await, None); assert!(t.elapsed() < std::time::Duration::from_secs(1)); }
        assert!(h.calls().is_empty() && h.claude_names(Some(&other)).is_empty());
        assert!(ensure_in(&h.env, &busy).await.is_some(), "the next start lays it out");
        // a directory that is not a profile of this workspace gets nothing; no directory is the default profile
        assert!(profile_of(&h.env, "claude", Some("/home/coder/.cloudos/accounts/claude-elsewhere")).is_none() && profile_of(&h.env, "claude", Some("/etc")).is_none());
        assert_eq!(profile_of(&h.env, "claude", None).map(|p| p.id), Some("default".into()));
        // an empty registry with nothing laid out: not even the config is read
        let h2 = mcptest::home();
        assert_eq!(ensure_in(&h2.env, &profiles(&h2.env, "claude").remove(0)).await, None); assert!(h2.calls().is_empty());
    }

    /// A server off for an engine: not laid out into that engine's profiles, taken out where it was laid out before, not
    /// handed to it over ACP and not counted for it; the other engines keep it. An entry of the same name the owner made
    /// in that engine's config themselves stays, through a save and an ensure before a session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_off_for_an_engine_is_not_given_to_it() {
        let h = mcptest::home();
        let acc = h.account("claude-aaaa1111");
        let (ctx, atl) = (http("ctx", "https://mcp.example.com/mcp", false), http("atlassian", "https://mcp.atlassian.com/v2/mcp", true));
        let off = |s: &McpServer, e: &[&str]| McpServer { off: e.iter().map(|x| x.to_string()).collect(), ..s.clone() };
        save_in(&h.env, vec![stdio(), ctx.clone(), atl.clone()], Some(true)).await.unwrap();
        assert_eq!(h.claude_names(None), vec!["atlassian", "ctx", "echo"]);
        assert!(h.codex_text(None).contains("[mcp_servers.ctx]") && h.codex_text(None).contains("[mcp_servers.atlassian]"));
        // echo off for Claude Code and pi, ctx and atlassian off for Codex: taken out where they were, nothing added
        h.clear();
        let list = vec![off(&stdio(), &["claude", "pi"]), off(&ctx, &["codex"]), off(&atl, &["codex"])];
        let r = save_in(&h.env, list.clone(), None).await.unwrap();
        let c = calls(&h);
        assert!(c.iter().all(|x| x.2 == "remove") && c.len() == 4, "{c:?}");
        for d in [None, Some(acc.as_path())] { assert_eq!(h.claude_names(d), vec!["atlassian", "ctx"], "{d:?}"); }
        let t = h.codex_text(None);
        assert!(t.contains("[mcp_servers.echo]") && !t.contains("[mcp_servers.ctx]") && !t.contains("[mcp_servers.atlassian]"), "{t}");
        assert_eq!(r["applied"]["codex"], json!("ok"), "no bridge is named for an engine that does not get it: {r}");
        assert!(r["applied"]["claude"].as_str().unwrap().ends_with("atlassian — through the installation's bridge"), "{r}");
        // the record keeps `off`; a server without it does not write the field
        let reg: Value = serde_json::from_slice(&std::fs::read(h.path().join(".cloudos/mcp.json")).unwrap()).unwrap();
        assert_eq!(reg["servers"][0]["off"], json!(["claude", "pi"]));
        assert!(serde_json::to_value(stdio()).unwrap().get("off").is_none());
        // the same list again: no CLI
        h.clear(); save_in(&h.env, list.clone(), None).await.unwrap();
        assert!(h.calls().is_empty(), "{:?}", h.calls());
        // what each ACP engine is handed, and the count the composer shows
        let names = |e: &str| acp_servers_in(&h.env, e).iter().map(|s| s["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names("pi"), Vec::<String>::new(), "pi has its own in its file");
        assert_eq!(names("omp"), vec!["echo", "ctx", "atlassian"]);
        assert_eq!(names("antigravity"), Vec::<String>::new());
        let count = |e: &str| servers_for_in(&h.env, e).len();
        assert_eq!((count("claude"), count("codex"), count("pi"), count("dsh"), count("antigravity")), (2, 1, 2, 3, 0));
        // DeepSeek Harness's own filter still works on top: the local server whose command it cannot find goes, the
        // bridge (an absolute path) and the http server stay
        let (kept, notes) = crate::dsh::mcp_servers(acp_servers_in(&h.env, "dsh"), &[h.path().join("no-such-dir")]);
        assert_eq!(kept.iter().map(|s| s["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["ctx", "atlassian"]);
        assert!(notes.len() == 1 && notes[0].contains("echo"), "{notes:?}");
        // the owner adds their own ctx to Codex by hand: a save and an ensure leave it as it is
        assert!(h.cli("codex").args(["mcp", "add", "ctx", "--url", "https://own.example/mcp"]).status().unwrap().success());
        h.clear(); save_in(&h.env, list.clone(), None).await.unwrap();
        assert!(h.calls().is_empty(), "{:?}", h.calls());
        assert_eq!(ensure_in(&h.env, &profiles(&h.env, "codex").remove(0)).await, None);
        assert!(h.calls().is_empty() && h.codex_text(None).contains("https://own.example/mcp"));
        // on for Codex again: the person's own ctx there stays as it is — and the answer says so
        h.clear(); let r = save_in(&h.env, vec![off(&stdio(), &["claude", "pi"]), ctx.clone(), off(&atl, &["codex"])], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp") && !h.codex_text(None).contains("https://mcp.example.com/mcp"));
        assert!(h.calls().is_empty(), "{:?}", h.calls());
        assert_eq!(r["notes"], json!([{ "server": "ctx", "engine": "codex", "note": "Codex has an entry “ctx” of its own in this workspace — left as it is" }]));
        assert!(validate(&[off(&stdio(), &["bad id"])]).is_err() && validate(&[off(&stdio(), &["dsh"])]).is_ok());
    }

    /// A person's own entry in an engine's config survives the server that was off for that engine leaving the list or
    /// being renamed (fix 4); what the platform laid out elsewhere is taken out as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_own_entry_survives_a_server_that_was_off_leaving() {
        let h = mcptest::home();
        let off_codex = |name: &str| McpServer { off: vec!["codex".into()], ..http(name, "https://mcp.example.com/mcp", false) };
        save_in(&h.env, vec![off_codex("ctx")], Some(true)).await.unwrap();
        assert!(h.cli("codex").args(["mcp", "add", "ctx", "--url", "https://own.example/mcp"]).status().unwrap().success());
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp"), "{}", h.codex_text(None));
        assert!(h.claude_names(None).is_empty(), "what was laid out into Claude Code's profile goes");
        // off again, then renamed while off: still the person's
        save_in(&h.env, vec![off_codex("ctx")], None).await.unwrap();
        save_in(&h.env, vec![off_codex("ctx2")], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp"));
        assert_eq!(h.claude_names(None), vec!["ctx2"]);
    }

    /// A (second pass): a list server named like an entry a person made in an engine's config is not laid over it in that
    /// profile, nor is the entry removed when the server leaves the list — through saves and the check before a session;
    /// the other engines get the server, and the answers say what was left as it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_persons_own_entry_is_never_laid_over() {
        let h = mcptest::home();
        let acc = h.account("codex-aaaa1111");
        save_in(&h.env, vec![stdio()], None).await.unwrap();
        // the person's own `github` in Codex's default profile, made by hand before the server came to the list
        assert!(h.cli("codex").args(["mcp", "add", "github", "--url", "https://own.example/mcp"]).status().unwrap().success());
        let github = http("github", "https://api.githubcopilot.example/mcp/", false);
        h.clear();
        let r = save_in(&h.env, vec![stdio(), github.clone()], None).await.unwrap();
        let note = "Codex has an entry “github” of its own in this workspace — left as it is";
        assert!(!calls(&h).iter().any(|x| x.0 == "codex" && x.1 == "-" && x.3 == "github"), "{:?}", calls(&h));
        assert!(h.codex_text(None).contains("https://own.example/mcp") && h.codex_text(Some(&acc)).contains("api.githubcopilot.example"));
        assert_eq!(h.claude_entries(None)["github"]["url"], json!("https://api.githubcopilot.example/mcp/"));
        assert_eq!((r["notes"].clone(), r["applied"]["codex"].as_str()), (json!([{ "server": "github", "engine": "codex", "note": note }]), Some("ok · Codex profiles: 2")));
        assert_eq!(answer_in(&h.env)["notes"], r["notes"], "GET says it too");
        // again, and before a session: still the person's
        h.clear(); save_in(&h.env, vec![stdio(), github.clone()], None).await.unwrap();
        assert_eq!(ensure_in(&h.env, &profiles(&h.env, "codex").remove(0)).await, None);
        assert!(h.calls().is_empty() && h.codex_text(None).contains("https://own.example/mcp"), "{:?}", h.calls());
        // the server leaves the list: ours go, the person's stays
        h.clear(); let r = save_in(&h.env, vec![stdio()], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp") && !h.codex_text(Some(&acc)).contains("github") && h.claude_entries(None).get("github").is_none());
        assert_eq!(r["notes"], json!([]));
    }

    /// A1 (third pass): a layout stopped at its time limit after the CLI wrote entries leaves them ours (intents in the
    /// record): the next change is laid over them, no note calls them a person's, and leaving the list takes them away.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_layout_stopped_at_its_limit_keeps_its_entries_ours() {
        let h = mcptest::home();
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(h.path().join(".cloudos/mcp-applied.json").exists(), "a workspace with per-profile records");
        std::fs::write(h.path().join("fake-hang-after-codex"), b"2").unwrap();
        let (a, b) = (http("a1", "https://a1.example/mcp", false), http("a2", "https://a2.example/mcp", false));
        let r = save_in(&h.env, vec![a.clone(), b.clone()], None).await.unwrap();
        assert!(r["applied"]["codex"].as_str().unwrap_or("").contains("no answer"), "{r}");
        let t = h.codex_text(None);
        assert!(t.contains("[mcp_servers.a1]") && t.contains("[mcp_servers.a2]"), "both written before the stop: {t}");
        assert_eq!(r["notes"], json!([]));
        std::fs::remove_file(h.path().join("fake-hang-after-codex")).unwrap();
        let moved = |s: &McpServer| McpServer { url: s.url.replace(".example/", ".example/v2/"), ..s.clone() };
        let r = save_in(&h.env, vec![moved(&a), moved(&b)], None).await.unwrap();
        let t = h.codex_text(None);
        assert!(t.contains("https://a1.example/v2/mcp") && t.contains("https://a2.example/v2/mcp"), "{t}");
        assert_eq!(r["notes"], json!([]), "no note calls them a person's");
        let rec = std::fs::read_to_string(h.path().join(".cloudos/mcp-applied.json")).unwrap();
        assert!(!rec.contains(INTENT), "confirmed now: {rec}");
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(!h.codex_text(None).contains("a1.example") && !h.codex_text(None).contains("a2.example"));
    }

    /// A2 (third pass): where per-profile records exist, an entry a profile's record does not show is a person's own even
    /// when it matches the server exactly (a profile that appeared after the last save): left out, said, and not removed
    /// when the server leaves the list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_matching_own_entry_is_not_taken_for_ours() {
        let h = mcptest::home();
        save_in(&h.env, vec![stdio()], None).await.unwrap();
        let acc = h.account("codex-bbbb2222");
        let url = "https://api.githubcopilot.example/mcp/";
        assert!(h.cli("codex").env("CODEX_HOME", &acc).args(["mcp", "add", "github", "--url", url]).status().unwrap().success());
        let github = http("github", url, false);
        h.clear();
        let r = save_in(&h.env, vec![stdio(), github.clone()], None).await.unwrap();
        assert!(!calls(&h).iter().any(|x| x.1 == "codex-bbbb2222" && x.3 == "github"), "{:?}", calls(&h));
        assert_eq!(r["notes"], json!([{ "server": "github", "engine": "codex", "note": own_note("codex", "github") }]));
        assert!(h.codex_text(None).contains("[mcp_servers.github]"), "the default profile, which has none, gets it");
        save_in(&h.env, vec![stdio()], None).await.unwrap();
        assert!(h.codex_text(Some(&acc)).contains(url) && !h.codex_text(None).contains("[mcp_servers.github]"), "the person's stays, ours goes");
    }

    /// No record file is no evidence — in a workspace that never had a platform list, an entry that matches a list
    /// server is the person's all the same, through the server's coming and going. Ours are the names the record shows
    /// and the names of `managed` (laid out before the records or by the older adapters), and `managed` never gains a
    /// name.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_record_file_is_no_evidence() {
        let h = mcptest::home();
        let u = "https://gh.example/mcp";
        assert!(h.cli("codex").args(["mcp", "add", "gh", "--url", u]).status().unwrap().success());
        let r = save_in(&h.env, vec![http("gh", u, false)], None).await.unwrap();
        assert_eq!(r["notes"], json!([{ "server": "gh", "engine": "codex", "note": own_note("codex", "gh") }]));
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(h.codex_text(None).contains("[mcp_servers.gh]"), "{}", h.codex_text(None));
        let registry = |h: &mcptest::Home| -> Value { serde_json::from_slice(&std::fs::read(h.path().join(".cloudos/mcp.json")).unwrap()).unwrap() };
        assert_eq!(registry(&h)["managed"], json!([]));
        // a name an adapter of before laid out (in `managed`): ours — replaced, then taken away; and it leaves `managed`
        let h = mcptest::home();
        std::fs::write(h.path().join(".cloudos/mcp.json"), json!({ "servers": [http("ctx", "https://old.example/mcp", false)], "managed": ["ctx"] }).to_string()).unwrap();
        assert!(h.cli("codex").args(["mcp", "add", "ctx", "--url", "https://old.example/mcp"]).status().unwrap().success());
        let r = save_in(&h.env, vec![http("ctx", "https://new.example/mcp", false)], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://new.example/mcp") && r["notes"] == json!([]));
        assert_eq!(registry(&h)["managed"], json!(["ctx"]));
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(!h.codex_text(None).contains("[mcp_servers.ctx]") && registry(&h)["managed"] == json!([]));
    }

    /// `managed` counts only in a profile with no record of its own (last check): where the record exists it alone decides —
    /// a person's entry made after we took ours out (the server off for that engine) is left as it is when the server is on
    /// again, and stays when it leaves the list. A `managed` name in a profile without a record is still ours: see
    /// `no_record_file_is_no_evidence`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn managed_counts_only_where_a_profile_has_no_record() {
        let h = mcptest::home();
        let ctx = http("ctx", "https://mcp.example.com/mcp", false);
        std::fs::write(h.path().join(".cloudos/mcp.json"), json!({ "servers": [ctx], "managed": ["ctx"] }).to_string()).unwrap();
        save_in(&h.env, vec![ctx.clone()], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://mcp.example.com/mcp"));
        save_in(&h.env, vec![McpServer { off: vec!["codex".into()], ..ctx.clone() }], None).await.unwrap();
        assert!(!h.codex_text(None).contains("[mcp_servers.ctx]"), "taken out of Codex");
        assert!(h.cli("codex").args(["mcp", "add", "ctx", "--url", "https://own.example/mcp"]).status().unwrap().success());
        let r = save_in(&h.env, vec![ctx.clone()], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp"), "{}", h.codex_text(None));
        assert_eq!(r["notes"], json!([{ "server": "ctx", "engine": "codex", "note": own_note("codex", "ctx") }]));
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp") && h.claude_entries(None).get("ctx").is_none());
    }

    /// A1 leftover (last pass): an intent that outlived its run (the final record never written) makes a name ours only while
    /// the config's entry is the one it was written for — a person's entry of that name made since is left as it is, said,
    /// and not removed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_intent_stands_only_for_its_own_entry() {
        let h = mcptest::home();
        save_in(&h.env, vec![], None).await.unwrap();
        let gh = http("gh", "https://gh.example/mcp", false);
        record_profile(&h.env, "codex:default", &BTreeMap::from([("gh".to_string(), format!("{INTENT}{}", digest(&gh)))]));
        assert!(h.cli("codex").args(["mcp", "add", "gh", "--url", "https://own.example/mcp"]).status().unwrap().success());
        h.clear();
        let r = save_in(&h.env, vec![gh.clone()], None).await.unwrap();
        assert!(!calls(&h).iter().any(|x| x.0 == "codex" && x.3 == "gh"), "{:?}", calls(&h));
        assert_eq!(r["notes"], json!([{ "server": "gh", "engine": "codex", "note": own_note("codex", "gh") }]));
        let rec = std::fs::read_to_string(h.path().join(".cloudos/mcp-applied.json")).unwrap();
        assert!(!rec.contains(INTENT), "the intent went: {rec}");
        save_in(&h.env, vec![], None).await.unwrap();
        assert!(h.codex_text(None).contains("https://own.example/mcp"));
    }

    /// `keep` (fix 5): the entries named stay as the registry has them at the save — present kept, absent not added,
    /// whatever the list carries. A damaged registry (fix 11) is said by `GET /v1/mcp`, laid out from by nobody, changed
    /// by no partial save, kept as it is — and replaced by a whole list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn keep_and_a_damaged_registry() {
        let h = mcptest::home();
        let browser = McpServer { name: "browser".into(), transport: "stdio".into(), command: "npx".into(), args: vec!["-y".into(), "@playwright/mcp@latest".into()], ..Default::default() };
        let names = |h: &mcptest::Home| h.env.load().servers.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        save_in(&h.env, vec![browser.clone()], None).await.unwrap();
        // a list read before the browser was turned on: the browser stays
        save_keep_in(&h.env, vec![stdio()], None, &["browser".into()]).await.unwrap();
        assert_eq!(names(&h), vec!["echo", "browser"]);
        // turned off meanwhile, and the list still carries it: not put back
        assert!(edit_in(&h.env, |l| { l.retain(|s| s.name != "browser"); true }).await.unwrap().is_some());
        assert!(edit_in(&h.env, |_| false).await.unwrap().is_none(), "nothing changed, nothing saved");
        save_keep_in(&h.env, vec![stdio(), browser.clone()], None, &["browser".into()]).await.unwrap();
        assert_eq!(names(&h), vec!["echo"]);
        assert_eq!(answer_in(&h.env)["unreadable"], json!(false));
        // damaged
        let file = h.path().join(".cloudos/mcp.json");
        std::fs::write(&file, b"{ broken").unwrap();
        let a = answer_in(&h.env);
        assert_eq!((a["unreadable"].clone(), a["servers"].clone()), (json!(true), json!([])));
        h.clear();
        assert_eq!(ensure_in(&h.env, &profiles(&h.env, "claude").remove(0)).await, None);
        assert!(h.calls().is_empty() && h.claude_names(None) == vec!["echo"], "nothing taken away for a damaged file");
        assert_eq!(edit_in(&h.env, |l| { l.push(stdio()); true }).await.unwrap_err(), DAMAGED);
        assert_eq!(save_keep_in(&h.env, vec![stdio()], None, &["browser".into()]).await.unwrap_err(), DAMAGED);
        assert_eq!(std::fs::read(&file).unwrap(), b"{ broken", "the file stays as it is");
        save_in(&h.env, vec![stdio()], None).await.unwrap();
        assert_eq!((names(&h), answer_in(&h.env)["unreadable"].clone()), (vec!["echo".to_string()], json!(false)));
    }

    /// A profile name is only matched against the directories that exist; the fakes refuse a config directory outside
    /// their home (an inherited CLAUDE_CONFIG_DIR would otherwise reach a real config).
    #[test]
    fn profiles_are_matched_and_the_fakes_stay_home() {
        let h = mcptest::home();
        h.account("claude-aaaa1111");
        std::fs::create_dir_all(h.path().join("outside")).unwrap();
        std::os::unix::fs::symlink(h.path().join("outside"), h.path().join(".cloudos/accounts/claude-sneaky")).unwrap();
        let find = |id: &str| profiles(&h.env, "claude").into_iter().find(|p| p.id == id);
        assert!(find("claude-aaaa1111").is_some() && find("default").is_some());
        for bad in ["", "..", "../outside", "claude-aaaa1111/..", "/etc", "claude-sneaky", "codex-x", "claude-missing"] { assert!(find(bad).is_none(), "{bad:?}"); }
        let elsewhere = std::env::temp_dir().join(format!("not-a-test-home-{}", uuid::Uuid::new_v4()));
        let st = std::process::Command::new(&h.env.claude).args(["mcp", "add", "-s", "user", "x", "--", "true"]).env("HOME", h.path()).env("CLAUDE_CONFIG_DIR", &elsewhere).output().unwrap();
        assert_eq!(st.status.code(), Some(3)); assert!(!elsewhere.exists() && h.calls().is_empty());
        let st = std::process::Command::new(&h.env.claude).args(["mcp", "add", "-s", "user", "x", "--", "true"]).env("HOME", &elsewhere).output().unwrap();
        assert_eq!(st.status.code(), Some(3));
    }

    // ---- pi: its list is a file of its own ----

    /// pi's file as it is now; Null — there is none
    fn pi_file(h: &mcptest::Home) -> Value { std::fs::read(h.path().join(".pi/agent/mcp.json")).ok().map(|b| serde_json::from_slice(&b).unwrap()).unwrap_or(Value::Null) }

    /// pi reads its servers from `~/.pi/agent/mcp.json` — what `session/new` names its ACP adapter forgets —: a save writes the list there as it lays it out
    /// into the other engines, a branded server as the bridge, one that is off for pi not at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pi_gets_the_list_in_its_own_file() {
        let mut h = mcptest::home();
        h.env.pi = Pi::At("1.3.0".into());
        let (ctx, atl) = (http("ctx", "https://mcp.example.com/mcp", false), http("atlassian", "https://mcp.atlassian.com/v2/mcp", true));
        let r = save_in(&h.env, vec![stdio(), ctx.clone(), atl.clone(), McpServer { name: "not-pi".into(), off: vec!["pi".into()], ..stdio() }], Some(true)).await.unwrap();
        assert_eq!(pi_file(&h), json!({ "mcpServers": {
            "echo": { "command": "npx", "args": ["-y", "@x/mcp"], "env": { "A": "1", "K": "v w" } },
            "ctx": { "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "X-Env": "prod", "X-Team": "core" } },
            "atlassian": { "command": "/usr/local/bin/cloudos-agentd", "args": ["--mcp-bridge", "atlassian", "--mcp-socket", h.path().join(".cloudos/agentd/mcp-bridge.sock")] } } }));
        assert_eq!((r["applied"]["pi"].as_str(), r["engines"]["pi"].as_u64(), r["notes"].clone()), (Some("ok · atlassian — through the installation's bridge"), Some(3), json!([])), "{r}");
        // the values of headers and variables are in it: the owner's alone to read
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let f = h.path().join(".pi/agent/mcp.json");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        // the same list again writes nothing; a changed server is replaced, one off for pi or gone from the list is taken out
        let ino = std::fs::metadata(&f).unwrap().ino();
        save_in(&h.env, vec![stdio(), ctx.clone(), atl.clone()], None).await.unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().ino(), ino);
        save_in(&h.env, vec![McpServer { args: vec!["new".into()], ..stdio() }, McpServer { off: vec!["pi".into()], ..ctx.clone() }], None).await.unwrap();
        assert_eq!(pi_file(&h), json!({ "mcpServers": { "echo": { "command": "npx", "args": ["new"], "env": { "A": "1", "K": "v w" } } } }));
        // … and with the installation's switch off a branded server is itself
        save_in(&h.env, vec![atl.clone()], Some(false)).await.unwrap();
        assert_eq!(pi_file(&h)["mcpServers"], json!({ "atlassian": { "type": "http", "url": "https://mcp.atlassian.com/v2/mcp", "headers": { "X-Env": "prod", "X-Team": "core" } } }));
    }

    /// What the owner keeps in pi's file stays: his servers, whatever else is there, the file's own rights; a server of the list named like one of his is left out
    /// and said, and leaves his entry alone when it goes. A file that does not read is not touched, and that is said too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_the_owner_wrote_into_pis_file_stays() {
        use std::os::unix::fs::PermissionsExt;
        let mut h = mcptest::home();
        h.env.pi = Pi::At("1.0.0".into());
        let (f, ctx) = (h.path().join(".pi/agent/mcp.json"), http("ctx", "https://mcp.example.com/mcp", false));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        // (an entry of his that is the list's to the letter is his all the same, though the name was laid out for the other engines long ago)
        let his = json!({ "settings": { "toolPrefix": "x" }, "mcpServers": { "mine": { "command": "mine-mcp", "lifecycle": "lazy" }, "ctx": pi_entry(&ctx) } });
        std::fs::write(&f, his.to_string()).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::write(h.path().join(".cloudos/mcp.json"), json!({ "servers": [ctx], "managed": ["ctx"] }).to_string()).unwrap();
        let r = save_in(&h.env, vec![stdio(), ctx.clone()], None).await.unwrap();
        let mut want = his.clone(); want["mcpServers"]["echo"] = pi_entry(&stdio());
        assert_eq!((pi_file(&h), std::fs::metadata(&f).unwrap().permissions().mode() & 0o777), (want, 0o640));
        assert_eq!(r["notes"], json!([{ "server": "ctx", "engine": "pi", "note": "pi has an entry “ctx” of its own in this workspace — left as it is" }]));
        save_in(&h.env, vec![], None).await.unwrap();
        assert_eq!(pi_file(&h), his);
        // a file with a comment, a list in the place of the servers: as it was, to the byte
        for odd in ["{\n  // my servers\n  \"mcpServers\": {}\n}", "{ \"mcpServers\": [] }", "[]"] {
            std::fs::write(&f, odd).unwrap();
            let r = save_in(&h.env, vec![stdio()], None).await.unwrap();
            assert_eq!((std::fs::read_to_string(&f).unwrap().as_str(), r["notes"].clone(), r["applied"]["pi"].as_str()), (odd, json!([{ "server": "echo", "engine": "pi", "note": PI_DAMAGED.now() }]), Some(PI_DAMAGED.now())), "{odd}");
        }
    }

    /// A pi older than 0.99 reads no servers: none are written for it, none are counted, and the settings are told why under each; where there is no pi nothing is written
    /// and nothing said. Once there is one that reads them — installed, updated — its next session finds the list in place.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_old_pi_takes_no_servers_and_is_said_to() {
        for (v, old) in [("0.87.1", true), ("0.5", true), ("0.98.9", true), ("0.99.0", false), ("1.4.0", false), ("2", false), ("dev", false)] { assert_eq!(Pi::At(v.into()).too_old().is_some(), old, "{v}"); }
        assert!(Pi::Unknown.reads() && !Pi::Absent.reads(), "a look that gave no answer refuses nobody");
        let mut h = mcptest::home();
        let count = |e: &Env| servers_for_in(e, "pi").len();
        h.env.pi = Pi::At("0.87.1".into());
        let r = save_in(&h.env, vec![stdio(), McpServer { off: vec!["pi".into()], ..http("ctx", "https://mcp.example.com/mcp", false) }], None).await.unwrap();
        let note = "pi 0.87.1 in this workspace takes no MCP servers — pi 0.99 and newer do: update it";
        assert_eq!((pi_file(&h), count(&h.env), r["applied"]["pi"].as_str(), r["notes"].clone(), r["engines"]["pi"].clone()), (Value::Null, 0, Some(note), json!([{ "server": "echo", "engine": "pi", "note": note }]), Value::Null));
        assert_eq!(answer_in(&h.env)["notes"], r["notes"]);
        h.env.pi = Pi::Absent;
        let r = save_in(&h.env, vec![stdio()], None).await.unwrap();
        assert_eq!((pi_file(&h), count(&h.env), r["applied"].get("pi"), r["notes"].clone()), (Value::Null, 1, None, json!([])));
        // it is updated: the ensure before its session, once
        h.env.pi = Pi::At("1.4.0".into());
        let p = profile_of(&h.env, "pi", None).unwrap();
        assert!(ensure_in(&h.env, &p).await.is_some());
        assert_eq!((pi_file(&h)["mcpServers"]["echo"].clone(), ensure_in(&h.env, &p).await), (pi_entry(&stdio()), None));
        // … and in a directory of its own, when the workspace gives it one
        h.env.pi_dir = h.path().join("pi-home");
        assert_eq!(profile_of(&h.env, "pi", Some(&h.env.pi_dir.to_string_lossy())).map(|p| config_file(&h.env, &p)), Some(h.path().join("pi-home/mcp.json")));
    }

    /// Which pi is here is asked of pi itself: the program behind the name, by its version line; one that says nothing is not known to be too old.
    #[tokio::test]
    async fn pi_is_asked_which_one_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let h = mcptest::home();
        let (real, bin) = (h.path().join("lib/pi.sh"), h.path().join(".local/bin/pi"));
        for d in [&real, &bin] { std::fs::create_dir_all(d.parent().unwrap()).unwrap(); }
        std::os::unix::fs::symlink(&real, &bin).unwrap();
        for (says, want) in [("echo 1.3.0", Pi::At("1.3.0".into())), ("echo 'pi v0.87.1 (node 22)'", Pi::At("0.87.1".into())), ("echo oops >&2; exit 1", Pi::Unknown)] {
            std::fs::write(&real, format!("#!/bin/sh\n{says}\n")).unwrap();
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(ask_pi(Some(h.path())).await, Some((Some(std::fs::canonicalize(&real).unwrap()), want)), "{says}");
        }
    }

    /// An adapter that goes down between the note of what it is about to write and the write, or right after it, leaves nothing to a person: the next look
    /// finishes what was begun, and takes out what has left the list since.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_into_pis_file_cut_short_is_finished() {
        for wrote in [false, true] {
            let mut h = mcptest::home();
            h.env.pi = Pi::At("1.4.0".into());
            let p = profile_of(&h.env, "pi", None).unwrap();
            std::fs::write(h.path().join(".cloudos/mcp.json"), json!({ "servers": [stdio()] }).to_string()).unwrap();
            record_profile(&h.env, &key(&p), &BTreeMap::from([("echo".to_string(), format!("{INTENT}{}", digest(&stdio())))]));
            if wrote { write_pi(&config_file(&h.env, &p), &[], &[stdio()]); }
            ensure_in(&h.env, &p).await;
            assert_eq!((pi_file(&h)["mcpServers"]["echo"].clone(), applied_load(&h.env).unwrap()[&key(&p)]["echo"].clone()), (pi_entry(&stdio()), digest(&stdio())), "written: {wrote}");
            save_in(&h.env, vec![], None).await.unwrap();
            assert_eq!(pi_file(&h), json!({ "mcpServers": {} }));
        }
    }
}

#[cfg(test)]
mod health_tests {
    #[test]
    fn parses_claude_mcp_list() {
        let out = "Checking MCP server health…\n\ncontext7: npx -y @upstash/context7-mcp (stdio) - ✔ Connected\nlinear: https://mcp.linear.app/mcp (HTTP) - ⚠ Needs authentication\nprobe: https://mcp.example.com/mcp (HTTP) - ✘ Failed to connect — ENOTFOUND: getaddrinfo ENOTFOUND mcp.example.com\n";
        let v = super::parse_health(out);
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].name.as_str(), v[0].transport.as_str(), v[0].status.as_str()), ("context7", "stdio", "ok"));
        assert_eq!((v[1].status.as_str(), v[1].detail.as_str()), ("auth", "Needs authentication"));
        assert_eq!(v[2].status, "fail"); assert!(v[2].detail.contains("ENOTFOUND"));
        assert!(super::parse_health("No MCP servers configured. Use `claude mcp add` to add a server.").is_empty());
    }
}
