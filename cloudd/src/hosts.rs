//! Owner's servers: cloudos-agentd outside the workspaces, reached over the tailnet. The record lives in the store
//! (`hosts`), the token in the secrets (`host:<name>` / `agentd_token`), the one-time install code in kv
//! `hosts.code.<code>`. Everything the "Agents" service shows goes through the same agentd client as for a workspace:
//! `Service::agentd_client` looks the servers up first, `Service::projects` mixes them into the project list as
//! `ProjectView { kind: "host" }`.
use crate::agentd::{self, AgentdClient, TOKEN_KEY};
use crate::model::{AppKind, Grant, HostState, HostView, ProjectSpec, ProjectView, WorkspaceView};
use crate::service::{env_prefix, parse_env, Service};
use crate::store;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// A one-time install code lives this long.
const CODE_TTL_SECS: i64 = 3600;
/// Probe period of the servers.
pub const PROBE_SECS: u64 = 30;
/// The env file of a server is a small file: a server whose disk hangs must not hold the probes of the others.
const ENV_PUSH_SECS: u64 = 20;
/// A file that would not go is tried again on the next passes, and after these many — once in ENV_RETRY_PASSES (ten minutes).
const ENV_RETRY_SOON: u32 = 3;
const ENV_RETRY_PASSES: u32 = 20;

/// What this core knows of the env files of the servers since its start (`Service::host_push_env` keeps it). The text of the
/// file is the core's own, so a new core may render another one, and a server that never left the network would keep the old
/// file for good — that is how the switches of telemetry did not reach one.
#[derive(Default)]
pub struct HostsEnv {
    /// Servers whose file is known to be this core's
    current: HashSet<String>,
    /// Servers it could not be delivered to: how many passes ago
    failed: HashMap<String, u32>,
}
impl HostsEnv {
    fn forget(&mut self, name: &str) { self.current.remove(name); self.failed.remove(name); }
    /// Is it time to deliver, on this pass of the prober.
    fn due(&mut self, name: &str) -> bool {
        if self.current.contains(name) { return false }
        match self.failed.get_mut(name) { None => true, Some(n) => { *n = n.saturating_add(1); *n <= ENV_RETRY_SOON || *n % ENV_RETRY_PASSES == 0 } }
    }
}

pub fn secret_scope(name: &str) -> String { format!("host:{name}") }
/// Runs on the server by the owner after removal: both unit kinds, then the files.
pub const UNINSTALL_SH: &str = "sudo systemctl disable --now cloudos-agentd 2>/dev/null; systemctl --user disable --now cloudos-agentd 2>/dev/null; sudo rm -f /etc/systemd/system/cloudos-agentd.service 2>/dev/null; rm -rf ~/.cloudos ~/.config/systemd/user/cloudos-agentd.service";
fn code_key(code: &str) -> String { format!("hosts.code.{code}") }

fn random_hex(n: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// FNV-1a fingerprint — the same as agentd's `/health` `build`, so the core can tell a server that is behind.
pub fn fnv1a(b: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for x in b { h ^= *x as u64; h = h.wrapping_mul(0x100000001b3); }
    format!("{h:016x}")
}

/// Fingerprint of the agentd this core gives to servers (the static build; computed once).
pub fn embedded_fingerprint() -> &'static str {
    static FP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FP.get_or_init(|| agentd::host_binary().map(|b| fnv1a(&b)).unwrap_or_default())
}

fn valid_token(t: &str) -> bool { (32..=128).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric()) }

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !name.starts_with('-') && !name.ends_with('-')
}

#[derive(serde::Deserialize, Default)]
pub struct RegisterBody {
    pub code: String,
    pub addr: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub home: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub version: String,
    /// The agentd token the installer generated on the server: the core stores it instead of handing its own out with the
    /// script. Empty — a script issued by an older core, which carried the stored token and sends it as the bearer.
    #[serde(default)]
    pub token: String,
}

impl Service {
    fn host_token(&self, name: &str) -> Result<String> {
        self.store.get_secret(&secret_scope(name), TOKEN_KEY)?.ok_or_else(|| anyhow!(said!("server {name} has no token")))
    }

    /// agentd client of a registered server (any status: the caller decides whether to try an offline one).
    pub fn host_client(&self, h: &HostState) -> Result<AgentdClient> {
        if h.addr.is_empty() { bail!(said!("server {} is not registered yet — run the install command", h.name)); }
        Ok(AgentdClient::with_addr(&h.dial(), self.host_token(&h.name)?))
    }

    pub fn host_view(&self, h: &HostState, install: Option<String>) -> HostView {
        let llm = self.store.list_grants(Some(&h.name)).unwrap_or_default().into_iter().find(|g| g.capability == "llm").map(|g| g.app);
        HostView { state: h.clone(), core_agentd_version: embedded_fingerprint().to_string(), llm, install, uninstall: UNINSTALL_SH.into() }
    }

    pub fn hosts(&self) -> Result<Vec<HostView>> { Ok(self.store.list_hosts()?.iter().map(|h| self.host_view(h, None)).collect()) }

    pub fn host(&self, name: &str) -> Result<HostView> {
        let h = self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} not found")))?;
        Ok(self.host_view(&h, None))
    }

    /// New server: the record, a token and a one-time install code; the answer carries the install command.
    pub fn host_add(&self, name: &str, note: &str) -> Result<HostView> {
        let name = name.trim().to_ascii_lowercase();
        if !valid_name(&name) { bail!(said!("the name of the server: lower-case Latin letters, digits and hyphens, up to 40 characters")); }
        if self.store.get_host(&name)?.is_some() { bail!(said!("server {name} already exists")); }
        if self.store.get_project(&name)?.is_some() { bail!(said!("the name {name} is taken by a project")); }
        let h = HostState { name: name.clone(), note: note.trim().chars().take(500).collect(), status: "new".into(), created_at: store::now(), ..Default::default() };
        self.store.put_host(&h)?;
        self.store.put_secret(&secret_scope(&name), TOKEN_KEY, &random_hex(24))?;
        self.store.event("host", &name, t!("server added — waiting for agentd to be installed"))?;
        let install = self.host_issue_code(&name)?;
        Ok(self.host_view(&h, Some(install)))
    }

    /// (Re)issue the install code: the previous codes of the server stop working.
    pub fn host_issue_code(&self, name: &str) -> Result<String> {
        let h = self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} not found")))?;
        for (k, v) in self.store.kv_prefix("hosts.code.")? {
            if v.get("name").and_then(|n| n.as_str()) == Some(&h.name) { let _ = self.store.delete_kv(&k); }
        }
        let code = random_hex(16);
        let exp = time::OffsetDateTime::now_utc().unix_timestamp() + CODE_TTL_SECS;
        self.store.put_kv(&code_key(&code), &json!({ "name": h.name, "exp": exp }))?;
        Ok(self.host_install_command(&code))
    }

    pub fn host_install_command(&self, code: &str) -> String { format!("curl -fsSL {}/api/hosts/install/{code} | bash", self.public_base()) }

    fn public_base(&self) -> String { format!("https://{}", self.cfg.edge_host) }

    /// The server behind a valid code, or why not.
    pub fn host_by_code(&self, code: &str) -> Result<HostState> {
        if code.len() != 32 || !code.chars().all(|c| c.is_ascii_hexdigit()) { bail!(said!("the install code is not recognised")); }
        let v = self.store.get_kv(&code_key(code))?.ok_or_else(|| anyhow!(said!("install code not found or already used — issue a new one in Desktop → System → Servers")))?;
        let exp = v.get("exp").and_then(|e| e.as_i64()).unwrap_or(0);
        if time::OffsetDateTime::now_utc().unix_timestamp() > exp { let _ = self.store.delete_kv(&code_key(code)); bail!(said!("the install code has expired — issue a new one")); }
        let name = v.get("name").and_then(|n| n.as_str()).unwrap_or("");
        self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} is already deleted")))
    }

    /// The install script for a code: bash, runs on the server under an ordinary user. It carries no secret of the server:
    /// the agentd token is generated there and comes back with the registration — whoever can read the script by its code
    /// learns nothing about a server that is already installed.
    pub fn host_install_script(&self, code: &str) -> Result<String> {
        let h = self.host_by_code(code)?;
        Ok(crate::i18n::WORDS.shell(INSTALL_SH).replace("__CORE__", &self.public_base()).replace("__CODE__", code).replace("__NAME__", &h.name))
    }

    /// The installer reports where agentd listens and with which token; the code is spent, the env is rendered, the first
    /// probe runs. The one-time code is what proves the right to set the token.
    pub async fn host_register(&self, bearer: &str, b: RegisterBody) -> Result<HostView> {
        let mut h = self.host_by_code(&b.code)?;
        let token = b.token.trim();
        if !token.is_empty() {
            if !valid_token(token) { bail!(said!("server token: from 32 to 128 Latin letters and digits")); }
            self.store.put_secret(&secret_scope(&h.name), TOKEN_KEY, token)?;
        } else if bearer.is_empty() || self.host_token(&h.name)? != bearer {
            bail!(said!("the server token does not match"));
        }
        let addr = b.addr.trim().to_string();
        if addr.is_empty() || addr.contains(|c: char| c.is_whitespace() || c == '/') { bail!(said!("the server address is not set: a tailscale address (tailscale ip -4) or ADDR= is needed")); }
        h.addr = addr;
        h.port = b.port.unwrap_or(7200);
        h.user = b.user.trim().chars().take(64).collect();
        h.home = b.home.trim().chars().take(256).collect();
        h.arch = b.arch.trim().chars().take(32).collect();
        h.os = b.os.trim().chars().take(120).collect();
        h.hostname = b.hostname.trim().chars().take(120).collect();
        h.agentd_version = b.version.trim().chars().take(64).collect();
        h.registered_at = Some(store::now());
        h.status = "registered".into();
        self.store.put_host(&h)?;
        let _ = self.store.delete_kv(&code_key(&b.code));
        self.store.event("host", &h.name, &t!("agentd installed: {}@{} ({} {})", h.user, h.dial(), h.os, h.arch))?;
        // the llm capability through the external provider — the only one reachable from outside the
        // platform's host
        if let Err(e) = self.host_grant_llm(&h.name).await { tracing::warn!("{}: llm for the server: {e:#}", h.name); }
        let h = self.host_probe(&h).await;
        if h.online() { if let Err(e) = self.host_push_env(&h).await { tracing::warn!("{}: env.sh: {e:#}", h.name); } }
        Ok(self.host_view(&h, None))
    }

    /// One probe: `/health` → status, version and fingerprint; the record is written back.
    pub async fn host_probe(&self, h: &HostState) -> HostState {
        let mut h = h.clone();
        if h.addr.is_empty() || h.disabled { return h }
        let r = match self.host_client(&h) {
            Ok(c) => tokio::time::timeout(Duration::from_secs(8), c.health()).await.map_err(|_| anyhow!(said!("no answer in 8 s"))).and_then(|r| r),
            Err(e) => Err(e),
        };
        match r {
            Ok(v) => {
                h.status = "online".into();
                h.last_seen = Some(store::now());
                h.last_error = None;
                if let Some(b) = v.get("build").and_then(|b| b.as_str()) { h.agentd_version = b.to_string(); }
                if let Some(x) = v.get("home").and_then(|x| x.as_str()) { if !x.is_empty() { h.home = x.to_string(); } }
                if let Some(x) = v.get("user").and_then(|x| x.as_str()) { if !x.is_empty() { h.user = x.to_string(); } }
                if let Some(x) = v.get("arch").and_then(|x| x.as_str()) { h.arch = x.to_string(); }
                if let Some(x) = v.get("os").and_then(|x| x.as_str()) { h.os = x.to_string(); }
                if let Some(x) = v.get("hostname").and_then(|x| x.as_str()) { h.hostname = x.to_string(); }
                if let Some(x) = v.get("env_file").and_then(|x| x.as_str()) { if !x.is_empty() { h.env_file = x.to_string(); } }
            }
            Err(e) => {
                if h.status == "online" { let _ = self.store.event("host", &h.name, &t!("the server does not answer: {e:#}")); }
                h.status = "offline".into();
                h.last_error = Some(format!("{e:#}").chars().take(200).collect());
            }
        }
        let _ = self.store.put_host(&h);
        h
    }

    /// One pass over the servers: who answers, and the env file for whoever may not have this core's (`HostsEnv`) — every
    /// server on the first pass, one that came back, one it could not be delivered to. The record of a server is read right
    /// before its probe, which writes the whole of it back: what the owner changed while the servers before it were asked
    /// stays.
    pub async fn host_probe_all(&self) {
        let names: Vec<String> = self.store.list_hosts().unwrap_or_default().into_iter().map(|h| h.name).collect();
        { let mut st = self.agents.hosts_env.lock().unwrap(); st.current.retain(|n| names.contains(n)); st.failed.retain(|n, _| names.contains(n)); }
        for name in names {
            let Ok(Some(h)) = self.store.get_host(&name) else { continue };
            if h.addr.is_empty() || h.disabled { self.agents.hosts_env.lock().unwrap().forget(&name); continue }
            let before = h.status.clone();
            let after = self.host_probe(&h).await;
            if !after.online() { self.agents.hosts_env.lock().unwrap().forget(&name); continue }
            if before != "online" {
                let _ = self.store.event("host", &name, &t!("the server is online ({})", h.dial()));
                self.agents.hosts_env.lock().unwrap().forget(&name);
            }
            let due = self.agents.hosts_env.lock().unwrap().due(&name);
            if due { if let Err(e) = self.host_push_env(&after).await { tracing::debug!("{name}: env.sh: {e:#}"); } }
        }
    }

    pub fn start_hosts_prober(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            loop {
                me.host_probe_all().await;
                tokio::time::sleep(Duration::from_secs(PROBE_SECS)).await;
            }
        });
    }

    /// The llm capability for a server: through `llm-external` only (the local providers sit on the project
    /// networks of the platform's host), without a gate — the hook runs with GATE_URL = the provider's own address,
    /// its output becomes the server's secrets like a project's.
    pub async fn host_grant_llm(&self, name: &str) -> Result<Option<String>> {
        let apps = self.store.list_apps()?;
        let Some(app) = apps.iter().find(|a| a.manifest.kind == AppKind::External && a.manifest.provides.iter().any(|c| c == "llm")) else { return Ok(None) };
        let (url, _key) = self.external_target(app)?;
        // the owner's override: the same proxy reached from the server by another address
        let url = match self.store.get_host(name)?.and_then(|h| h.llm_url).filter(|u| !u.trim().is_empty()) { Some(u) => u.trim().trim_end_matches('/').to_string(), None => url };
        let scope = format!("project:{name}:llm");
        if let Some(hook) = &app.manifest.hooks.on_grant {
            let out = self.run_hook_for(app, hook, name, "llm", &url).await.with_context(|| said!("on_grant {} for server {name}", app.name))?;
            for (k, v) in parse_env(&out) { self.store.put_secret(&scope, &k, &v)?; }
        }
        self.store.put_secret(&scope, &format!("{}_URL", env_prefix("llm")), &url)?;
        self.store.put_grant(&Grant { project: name.to_string(), capability: "llm".into(), app: app.name.clone(), granted_at: store::now() })?;
        self.store.event("grant", name, &t!("llm → {} directly ({url}), without a gate", app.name))?;
        Ok(Some(app.name.clone()))
    }

    /// env.sh of a server, delivered: whether the file changed. Whoever asks for it — the prober, the owner's edit, the
    /// button — the outcome is kept (`HostsEnv`): a change and the first failure go to the events (a server would otherwise
    /// stand online with an old file and nobody would know), and what failed is tried again by the prober.
    pub async fn host_push_env(&self, h: &HostState) -> Result<bool> {
        let r = match tokio::time::timeout(Duration::from_secs(ENV_PUSH_SECS), self.host_deliver_env(h)).await { Ok(r) => r, Err(_) => Err(anyhow!(said!("no answer in {ENV_PUSH_SECS} s"))) };
        let first = {
            let mut st = self.agents.hosts_env.lock().unwrap();
            match &r {
                Ok(_) => { st.failed.remove(&h.name); st.current.insert(h.name.clone()); false }
                Err(_) => { st.current.remove(&h.name); let new = !st.failed.contains_key(&h.name); st.failed.entry(h.name.clone()).or_insert(0); new }
            }
        };
        match &r {
            Ok(true) => { let _ = self.store.event("host", &h.name, t!("the server's environment is updated: engines started after this will get it")); }
            Err(e) if first => { let _ = self.store.event("host", &h.name, &t!("the server's environment was not delivered: {}", format!("{e:#}").chars().take(200).collect::<String>())); }
            _ => {}
        }
        r
    }

    /// The same rendering as for a workspace, through agentd's file API into the file agentd reads (`--env-file`, reported by
    /// /health; `~/.cloudos/env.sh` by default).
    async fn host_deliver_env(&self, h: &HostState) -> Result<bool> {
        let client = self.host_client(h)?;
        let mut lines = vec!["# AgentVerse OS: env capabilities of the server — rendered by the core from the grants, edits will be overwritten".to_string()];
        // a marker for scripts and agents on the server (and for the proof that agentd injects this file into processes)
        lines.push(format!("export AGENTVERSE_HOST={}", crate::service::shell_quote(&h.name)));
        //  no telemetry: the adapter puts this file into the processes of the engines it starts on the server
        lines.extend(crate::agentd::no_telemetry_lines());
        //  in a workspace this one stands in the policy of Claude Code (`policy_content`), which the core does not place on a
        // server: its `/etc` is the owner's
        lines.push("export DISABLE_AUTOUPDATER=1".to_string());
        for g in self.store.list_grants(Some(&h.name)).unwrap_or_default() {
            let scope = format!("project:{}:{}", h.name, g.capability);
            lines.push(format!("# {} → {}", g.capability, g.app));
            for k in self.store.list_secret_keys(&scope).unwrap_or_default() {
                if let Ok(Some(v)) = self.store.get_secret(&scope, &k) { lines.push(format!("export {k}={}", crate::service::shell_quote(&v))); }
            }
        }
        let content = lines.join("\n") + "\n";
        let path = if h.env_file.is_empty() { "~/.cloudos/env.sh".to_string() } else { h.env_file.clone() };
        let path = path.as_str();
        let have = client.raw_get_capped(&format!("/v1/fs/file?path={}", urlencoding::encode(path)), crate::incus::PULL_CONFIG_MAX).await.ok().map(|(_, _, b)| String::from_utf8_lossy(&b).to_string());
        if have.as_deref() == Some(content.as_str()) { return Ok(false) }
        client.raw_put(&format!("/v1/fs/file?path={}", urlencoding::encode(path)), content.into()).await.context(said!("env.sh on the server"))?;
        Ok(true)
    }

    /// Push the agentd embedded in this core to the server (`POST /v1/update`); agentd replaces itself and restarts.
    pub async fn host_update_agentd(&self, name: &str) -> Result<Value> {
        let h = self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} not found")))?;
        let Some(bin) = agentd::host_binary() else { bail!(said!("cloudos-agentd is not built into the core")) };
        if !h.arch.is_empty() && h.arch != std::env::consts::ARCH { bail!(said!("server {name}: {} — the core has an agentd build for {} only", h.arch, std::env::consts::ARCH)); }
        let client = self.host_client(&h)?;
        let r = client.raw_post_octets("/v1/update", bin.to_vec().into()).await.context(said!("updating agentd on the server"))?;
        self.store.event("host", name, &t!("agentd updated ({} bytes)", bin.len()))?;
        Ok(r)
    }

    /// Owner's edits: the note and the LLM address override; the llm grant is re-rendered and env.sh re-pushed.
    pub async fn host_edit(&self, name: &str, note: Option<String>, llm_url: Option<String>, enabled: Option<bool>) -> Result<HostView> {
        if let Some(en) = enabled { let v = self.host_set_enabled(name, en).await?; if note.is_none() && llm_url.is_none() { return Ok(v) } }
        let mut h = self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} not found")))?;
        if let Some(n) = note { h.note = n.trim().chars().take(500).collect(); }
        if let Some(u) = llm_url {
            let u = u.trim().to_string();
            if !u.is_empty() && !(u.starts_with("http://") || u.starts_with("https://")) { bail!(said!("the LLM address must begin with http:// or https://")); }
            h.llm_url = (!u.is_empty()).then_some(u);
        }
        self.store.put_host(&h)?;
        if let Err(e) = self.host_grant_llm(&h.name).await { tracing::warn!("{}: llm for the server: {e:#}", h.name); }
        if h.online() { if let Err(e) = self.host_push_env(&h).await { tracing::warn!("{}: env.sh: {e:#}", h.name); } }
        Ok(self.host_view(&h, None))
    }

    /// Ask agentd on the server to stop (`POST /v1/shutdown`, exit 75 — systemd does not restart it). Best effort: an
    /// unreachable server is simply left as is.
    async fn host_shutdown(&self, h: &HostState) -> Option<String> {
        if h.addr.is_empty() { return None }
        let client = self.host_client(h).ok()?;
        match tokio::time::timeout(Duration::from_secs(8), client.post("/v1/shutdown", &json!({}))).await {
            Ok(Ok(_)) => Some(t!("agentd on the server is stopped").into()),
            Ok(Err(e)) => Some(t!("agentd on the server was not stopped: {e:#}")),
            Err(_) => Some(t!("agentd on the server did not answer in 8 s").into()),
        }
    }

    /// The switch in "Servers": off — agentd is told to stop, the record stays, the core neither probes nor uses the server;
    /// on — the record is live again and probed at once (agentd must be started on the server by the owner).
    pub async fn host_set_enabled(&self, name: &str, enabled: bool) -> Result<HostView> {
        let mut h = self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} not found")))?;
        if enabled == !h.disabled { return Ok(self.host_view(&h, None)) }
        if !enabled {
            let note = self.host_shutdown(&h).await.unwrap_or_else(|| t!("agentd was never installed").into());
            h.disabled = true;
            h.status = "disabled".into();
            h.last_error = None;
            self.agents.cache.write().unwrap().remove(&h.name);
            self.store.put_host(&h)?;
            self.store.event("host", &h.name, &t!("the server is switched off: {note}"))?;
            return Ok(self.host_view(&h, None));
        }
        h.disabled = false;
        h.status = "offline".into();
        self.store.put_host(&h)?;
        let h = self.host_probe(&h).await;
        if h.online() { if let Err(e) = self.host_push_env(&h).await { tracing::warn!("{}: env.sh: {e:#}", h.name); } }
        self.store.event("host", &h.name, &t!("the server is switched on: {}", if h.online() { t!("online") } else { t!("agentd on the server does not answer — start it or run the install command again") }))?;
        Ok(self.host_view(&h, None))
    }

    pub async fn host_remove(&self, name: &str) -> Result<()> {
        let h = self.store.get_host(name)?.ok_or_else(|| anyhow!(said!("server {name} not found")))?;
        // stop agentd on the server first (its token stays there, but the core forgets it)
        let note = if h.disabled { None } else { self.host_shutdown(&h).await };
        for (k, v) in self.store.kv_prefix("hosts.code.")? {
            if v.get("name").and_then(|n| n.as_str()) == Some(name) { let _ = self.store.delete_kv(&k); }
        }
        self.agents.cache.write().unwrap().remove(name);
        self.store.delete_host(name)?;
        self.store.event("host", name, &t!("the server is removed from the core ({}; the files on the server stay — see the wipe command)", note.unwrap_or_else(|| t!("agentd was already stopped").into())))?;
        Ok(())
    }

    /// A server as an entry of the project list: the same ProjectView, `kind: host`, the workspace block carries the address
    /// and `running` | `stopped` by the last probe.
    pub fn host_project_view(&self, h: &HostState) -> ProjectView {
        let grants = self.store.list_grants(Some(&h.name)).unwrap_or_default();
        let mut grant_env = std::collections::BTreeMap::new();
        for g in &grants { grant_env.insert(g.capability.clone(), self.store.list_secret_keys(&format!("project:{}:{}", h.name, g.capability)).unwrap_or_default()); }
        let status = if h.online() { "running" } else if h.addr.is_empty() { "pending" } else { "stopped" };
        let agent_status = if h.disabled { "disabled".to_string() } else { h.status.clone() };
        ProjectView {
            name: h.name.clone(),
            kind: "host".into(),
            spec: serde_json::from_value::<ProjectSpec>(json!({ "project": h.name, "description": (!h.note.is_empty()).then(|| h.note.clone()) })).unwrap_or_else(|_| serde_json::from_value(json!({ "project": h.name })).expect("project spec")),
            network: String::new(),
            subnet: String::new(),
            gate: crate::model::ComponentHealth { name: String::new(), status: "none".into(), detail: None },
            workspace: Some(WorkspaceView { id: uuid::Uuid::nil(), name: h.name.clone(), status: status.into(), agent_status: Some(agent_status), instance: None, ip: (!h.addr.is_empty()).then(|| h.dial()), apps: vec![], url: String::new(), memory: None }),
            grants,
            missing_capabilities: vec![],
            grant_env,
            available_capabilities: vec![],
            providers: Default::default(),
            agents: self.agents.cache.read().unwrap().get(&h.name).cloned(),
            net: None,
        }
    }
}

/// The install script. Placeholders: __CORE__, __CODE__, __NAME__. Variables: PORT (7200), ADDR (instead of the tailscale
/// address), NO_SYSTEMD=1 (nohup, for checks), DIR (~/.cloudos). The agentd token is made on the server and sent with the
/// registration.
pub(crate) const INSTALL_SH: &str = r#"#!/usr/bin/env bash
# AgentVerse OS: install cloudos-agentd on this server and register it in the core.
set -euo pipefail
CORE="__CORE__"; CODE="__CODE__"; NAME="__NAME__"
# the token agentd will ask of the core: made here, sent with the registration, never served by the core
TOKEN="$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')"
[ "${#TOKEN}" -eq 48 ] || { echo "«could not get a random token from /dev/urandom»" >&2; exit 1; }
PORT="${PORT:-7200}"; DIR="${DIR:-$HOME/.cloudos}"; USER="${USER:-$(id -un)}"; HOSTNAME_="$(hostname 2>/dev/null || cat /etc/hostname 2>/dev/null || echo unknown)"
if [ "$(id -u)" = "0" ]; then echo "«do not run the installation as root: a regular user is needed (a separate one without sudo is recommended)»" >&2; exit 1; fi
command -v curl >/dev/null || { echo "«curl is needed»" >&2; exit 1; }
ADDR="${ADDR:-}"
if [ -z "$ADDR" ] && command -v tailscale >/dev/null 2>&1; then ADDR="$(tailscale ip -4 2>/dev/null | head -1 || true)"; fi
if [ -z "$ADDR" ]; then echo "«tailscale address not found: connect the server to the tailnet (tailscale up) or put ADDR=<ip> before the command»" >&2; exit 1; fi
ARCH="$(uname -m)"
mkdir -p "$DIR/bin" "$DIR/agentd"; chmod 700 "$DIR"
echo "«downloading cloudos-agentd ($ARCH)…»"
curl -fsSL "$CORE/api/hosts/install/$CODE/agentd?arch=$ARCH" -o "$DIR/bin/cloudos-agentd.new"
chmod 0755 "$DIR/bin/cloudos-agentd.new"; mv -f "$DIR/bin/cloudos-agentd.new" "$DIR/bin/cloudos-agentd"
umask 077; printf '%s\n' "$TOKEN" > "$DIR/agentd.token"; [ -f "$DIR/env.sh" ] || : > "$DIR/env.sh"
UNIT_BODY="[Unit]
Description=AgentVerse OS server agent (cloudos-agentd)
After=network-online.target
Wants=network-online.target

[Service]
Environment=HOME=$HOME
Environment=USER=$USER
Environment=SHELL=${SHELL:-/bin/bash}
Environment=RUST_LOG=info
EnvironmentFile=-$DIR/agentd.env
WorkingDirectory=$HOME
ExecStart=$DIR/bin/cloudos-agentd --listen $ADDR:$PORT --token-file $DIR/agentd.token --env-file $DIR/env.sh --data $DIR/agentd
Restart=always
RestartSec=2
RestartPreventExitStatus=75
"
started=""
if [ "${NO_SYSTEMD:-}" = "1" ]; then
  pkill -f "$DIR/bin/[c]loudos-agentd --listen" 2>/dev/null || true; sleep 0.5
  (HOME="$HOME" USER="$USER" RUST_LOG=info nohup "$DIR/bin/cloudos-agentd" --listen "$ADDR:$PORT" --token-file "$DIR/agentd.token" --env-file "$DIR/env.sh" --data "$DIR/agentd" >"$DIR/agentd.log" 2>&1 &)
  started="nohup"
elif command -v systemctl >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
  printf '%s[Install]\nWantedBy=multi-user.target\n' "$UNIT_BODY" | sed "s|^\[Service\]|[Service]\nUser=$USER\nGroup=$(id -gn)|" | sudo tee /etc/systemd/system/cloudos-agentd.service >/dev/null
  sudo systemctl daemon-reload; sudo systemctl enable cloudos-agentd >/dev/null 2>&1 || true; sudo systemctl restart cloudos-agentd
  started="system unit"
elif command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  mkdir -p "$HOME/.config/systemd/user"
  printf '%s[Install]\nWantedBy=default.target\n' "$UNIT_BODY" > "$HOME/.config/systemd/user/cloudos-agentd.service"
  systemctl --user daemon-reload; systemctl --user enable cloudos-agentd >/dev/null 2>&1 || true; systemctl --user restart cloudos-agentd
  loginctl enable-linger "$USER" 2>/dev/null || echo "«could not turn linger on: agentd will stop when you log out — run: sudo loginctl enable-linger $USER»" >&2
  started="user unit"
else
  echo "«systemd is not available — starting without it (run the installation again after a reboot)»" >&2
  (HOME="$HOME" USER="$USER" nohup "$DIR/bin/cloudos-agentd" --listen "$ADDR:$PORT" --token-file "$DIR/agentd.token" --env-file "$DIR/env.sh" --data "$DIR/agentd" >"$DIR/agentd.log" 2>&1 &)
  started="nohup"
fi
for i in $(seq 1 30); do curl -fs -m 2 "http://$ADDR:$PORT/health" >/dev/null 2>&1 && break; sleep 1; done
VERSION="$("$DIR/bin/cloudos-agentd" --version 2>/dev/null | awk '{print $NF}' || true)"
OS="$(. /etc/os-release 2>/dev/null && printf '%s' "${PRETTY_NAME:-}" || uname -s)"
body=$(printf '{"code":"%s","token":"%s","addr":"%s","port":%s,"user":"%s","home":"%s","arch":"%s","os":"%s","hostname":"%s","version":"%s"}' "$CODE" "$TOKEN" "$ADDR" "$PORT" "$USER" "$HOME" "$ARCH" "$OS" "$HOSTNAME_" "$VERSION")
if out=$(curl -fsS -m 30 -X POST "$CORE/api/hosts/register" -H "Content-Type: application/json" -d "$body"); then
  echo "«server $NAME is registered ($started, $ADDR:$PORT)»: $(printf '%s' "$out" | tr -d '\n' | cut -c1-160)"
else
  echo "«agentd is running ($started), but it could not be registered in the core — check that the server reaches $CORE, and run the command again»" >&2; exit 1
fi
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_dial_and_fingerprint() {
        assert!(valid_name("build-01") && valid_name("gpu") && !valid_name("Bad") && !valid_name("-x") && !valid_name("a b") && !valid_name(""));
        let h = HostState { name: "x".into(), addr: "100.64.1.2".into(), port: 7201, ..Default::default() };
        assert_eq!(h.dial(), "100.64.1.2:7201");
        let h6 = HostState { addr: "fd7a:115c::1".into(), port: 7200, ..Default::default() };
        assert_eq!(h6.dial(), "[fd7a:115c::1]:7200");
        assert_eq!(fnv1a(b""), "cbf29ce484222325");
        assert_eq!(fnv1a(b"a"), "af63dc4c8601ec8c");
        assert!(!HostState::default().online());
    }

    /// A made-up adapter of a server: `/health`, the file API over one file, a count of what it was asked. `up` — does it
    /// answer; `refuse` — does it refuse the write.
    #[derive(Default)]
    struct Srv { up: bool, refuse: bool, env: Option<String>, reads: usize, writes: usize }

    async fn server(s: &Service, srv: &std::sync::Arc<std::sync::Mutex<Srv>>) {
        use axum::{http::StatusCode, response::IntoResponse, routing::get};
        let (h, r, w) = (srv.clone(), srv.clone(), srv.clone());
        let app = axum::Router::new()
            .route("/health", get(move || { let h = h.clone(); async move { if h.lock().unwrap().up { axum::Json(json!({ "ok": true, "build": "old" })).into_response() } else { StatusCode::SERVICE_UNAVAILABLE.into_response() } } }))
            .route("/v1/fs/file", get(move || { let r = r.clone(); async move { let mut x = r.lock().unwrap(); x.reads += 1; match &x.env { Some(t) => t.clone().into_response(), None => StatusCode::NOT_FOUND.into_response() } } })
                .put(move |body: String| { let w = w.clone(); async move { let mut x = w.lock().unwrap(); if x.refuse { return StatusCode::INTERNAL_SERVER_ERROR.into_response() } x.writes += 1; x.env = Some(body); axum::Json(json!({ "ok": true })).into_response() } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        // as after an update of the core: the record still says the server is online
        s.store.put_host(&serde_json::from_value(json!({ "name": "srv", "addr": "127.0.0.1", "port": port, "status": "online", "created_at": "t" })).unwrap()).unwrap();
        s.store.put_secret(&secret_scope("srv"), TOKEN_KEY, "t").unwrap();
    }

    /// Seen live: a new core renders another env file, the server never leaves the network — and kept the old file, without
    /// the switches of telemetry. The first pass of a core compares the file of every server that is online; what is the
    /// same is not written again and not even asked about on the passes after it; a server that was away, and a file that
    /// could not be written, are compared anew.
    #[tokio::test]
    async fn a_server_that_never_left_the_network_gets_the_env_file_of_a_new_core() {
        let srv = std::sync::Arc::new(std::sync::Mutex::new(Srv { up: true, env: Some("# the file of the core before\nexport AGENTVERSE_HOST='srv'\n".into()), ..Default::default() }));
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        server(&s, &srv).await;
        let count = || { let x = srv.lock().unwrap(); (x.reads, x.writes) };
        let events = |what: &str| s.store.recent_events(100).unwrap().iter().filter(|e| e.kind == "host" && e.message.starts_with(what)).count();

        s.host_probe_all().await;
        assert_eq!(count(), (1, 1), "the first pass brings the file");
        let env = srv.lock().unwrap().env.clone().unwrap();
        for (k, v) in crate::agentd::NO_TELEMETRY_ENV { assert_eq!(env.lines().filter(|l| *l == format!("export {k}={v}")).count(), 1, "{k}: {env}"); }
        assert_eq!(env.lines().filter(|l| *l == "export DISABLE_AUTOUPDATER=1").count(), 1, "{env}");
        assert!(env.lines().any(|l| l.starts_with("export AGENTVERSE_HOST=")) && !env.contains("OTEL_"), "{env}");
        assert_eq!((events("the server's environment is updated"), events("the server is online")), (1, 0), "the change is in the journal; the server did not come, it was here");

        for _ in 0..3 { s.host_probe_all().await; }
        assert_eq!(count(), (1, 1), "the passes after it ask nothing about the file");

        // the core started again with nothing new to say: compared once, not written
        *s.agents.hosts_env.lock().unwrap() = HostsEnv::default();
        for _ in 0..2 { s.host_probe_all().await; }
        assert_eq!((count(), events("the server's environment is updated")), ((2, 1), 1));

        // away and back, with another file by then
        let known = || { let st = s.agents.hosts_env.lock().unwrap(); (st.current.len(), st.failed.len()) };
        srv.lock().unwrap().up = false;
        s.host_probe_all().await;
        assert!(known() == (0, 0) && !s.store.get_host("srv").unwrap().unwrap().online());
        { let mut x = srv.lock().unwrap(); x.up = true; x.env = None; x.refuse = true; }
        s.host_probe_all().await;
        assert_eq!((events("the server is online"), events("the server's environment was not delivered"), srv.lock().unwrap().writes, known()), (1, 1, 1, (0, 1)), "the write was refused: not counted as delivered, and told");
        srv.lock().unwrap().refuse = false;
        s.host_probe_all().await;
        assert_eq!((srv.lock().unwrap().writes, events("the server is online"), known()), (2, 1, (1, 0)), "tried again on the next pass, though the server had not left since");
        assert_eq!(srv.lock().unwrap().env.as_deref(), Some(env.as_str()));

        // refused for good: told once, a few passes in a row, then once in ten minutes
        { let mut x = srv.lock().unwrap(); x.refuse = true; x.env = None; x.reads = 0; }
        *s.agents.hosts_env.lock().unwrap() = HostsEnv::default();
        for _ in 0..40 { s.host_probe_all().await; }
        assert_eq!(events("the server's environment was not delivered"), 2, "one more line in the events, not forty");
        assert_eq!(srv.lock().unwrap().reads, 1 + ENV_RETRY_SOON as usize + 1, "the first try, three soon after, one at the twentieth pass");

        // the owner's own edit while the server would not take the file: the next pass brings it, though it was delivered before
        srv.lock().unwrap().refuse = false;
        let h = s.store.get_host("srv").unwrap().unwrap();
        s.host_push_env(&h).await.unwrap();
        assert_eq!(known(), (1, 0));
        srv.lock().unwrap().refuse = true; srv.lock().unwrap().env = None;
        assert!(s.host_push_env(&h).await.is_err());
        assert_eq!(known(), (0, 1));
        srv.lock().unwrap().refuse = false;
        s.host_probe_all().await;
        assert_eq!((known(), srv.lock().unwrap().env.as_deref()), ((1, 0), Some(env.as_str())));

        // switched off by the owner: not asked, and forgotten
        let mut h = s.store.get_host("srv").unwrap().unwrap(); h.disabled = true; s.store.put_host(&h).unwrap();
        let before = count();
        s.host_probe_all().await;
        assert_eq!((count(), known()), (before, (0, 0)));
    }

    #[test]
    fn install_script_is_complete() {
        let s = INSTALL_SH.replace("__CORE__", "https://core.example").replace("__CODE__", "c").replace("__NAME__", "n");
        for needle in ["set -euo pipefail", "id -u", "tailscale ip -4", "/api/hosts/install/$CODE/agentd?arch=", "--env-file", "--token-file", "NO_SYSTEMD", "loginctl enable-linger", "RestartPreventExitStatus=75", "/api/hosts/register"] {
            assert!(s.contains(needle), "{needle}");
        }
        assert!(!s.contains("__"));
        // the token is made on the server and travels to the core in the registration body, under the one-time code; the
        // script the core serves carries no secret
        assert!(s.contains("TOKEN=\"$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \\n')\"") && s.contains("\"token\":\"%s\""), "{s}");
        assert!(!s.contains("Authorization: Bearer"));
        assert!(!INSTALL_SH.contains("__TOKEN__"));
    }

    #[test]
    fn server_token_shape() {
        assert!(valid_token(&"a1".repeat(24)));
        assert!(!valid_token("short") && !valid_token(&"x".repeat(129)) && !valid_token(&format!("{}\";rm -rf", "a".repeat(40))));
    }
}
