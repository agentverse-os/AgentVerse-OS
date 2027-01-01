//! cloudos-agentd in the workspace: adapter deployment and the client to it. The binary is built from
//! `../agentd` and embedded into cloudd (build.rs), so a core release carries the adapter too; the unit comes
//! from `bootstrap/workspace/`. cloudd places them into the container the same way as `env.sh`, issues a token
//! from its secret store and talks to the adapter directly over the project network (`http://<workspace
//! ip>:7200`).
use crate::incus::Incus;
use crate::store::Store;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::time::Duration;

pub const PORT: u16 = 7200;
const BIN_PATH: &str = "/usr/local/bin/cloudos-agentd";
const UNIT_PATH: &str = "/etc/systemd/system/cloudos-agentd.service";
const TOKEN_PATH: &str = "/etc/cloudos/agentd.token";
pub const TOKEN_KEY: &str = "agentd_token";
static AGENTD_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cloudos-agentd"));
/// The statically linked build (musl) for owner's servers; empty when it was not built.
static AGENTD_BIN_MUSL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cloudos-agentd-musl"));
pub static AGENTD_UNIT: &str = include_str!("../../bootstrap/workspace/cloudos-agentd.service");

/// Adapter binary: `CLOUDD_AGENTD_BIN` (development) or the embedded one; `None` — agentd was not built when cloudd
/// was built.
pub fn binary() -> Option<std::borrow::Cow<'static, [u8]>> {
    if let Some(p) = std::env::var("CLOUDD_AGENTD_BIN").ok().filter(|p| !p.is_empty()) {
        return std::fs::read(&p).ok().map(Into::into);
    }
    (!AGENTD_BIN.is_empty()).then_some(AGENTD_BIN.into())
}

/// Adapter binary for an owner's server: the static musl build when the core has it (runs on any x86_64 Linux whatever its
/// glibc), otherwise the workspace build; `CLOUDD_AGENTD_BIN_MUSL` overrides in development.
pub fn host_binary() -> Option<std::borrow::Cow<'static, [u8]>> {
    if let Some(p) = std::env::var("CLOUDD_AGENTD_BIN_MUSL").ok().filter(|p| !p.is_empty()) {
        return std::fs::read(&p).ok().map(Into::into);
    }
    if !AGENTD_BIN_MUSL.is_empty() { return Some(AGENTD_BIN_MUSL.into()) }
    binary()
}

pub fn secret_scope(project: &str) -> String {
    format!("workspace:{project}")
}

pub(crate) fn sha256(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(b))
}

fn random_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Deploy {
    pub binary: bool,
    pub unit: bool,
    pub token: bool,
    pub restarted: bool,
    /// The OOM policy drop-in was placed (no restart needed for it)
    pub oom_policy: bool,
}

/// With systemd's default `OOMPolicy=stop` a kernel OOM kill of anything that lives in a unit's cgroup — a script started by a
/// conversation, a command in a terminal — makes systemd stop the whole unit: agentd with every conversation and terminal of the
/// workspace, or the Coder agent with code-server (seen on a live server: the OOM killer ended a runaway script, systemd then
/// restarted agentd). The drop-in turns that off for both units. It is applied with a daemon-reload only — the policy is read at the
/// moment of the kill, nothing is restarted; a unit that does not exist is skipped.
const OOM_DROPIN_SH: &str = r#"c=0
for u in cloudos-agentd.service coder-agent.service; do
  [ -f "/etc/systemd/system/$u" ] || [ -f "/usr/lib/systemd/system/$u" ] || [ -f "/lib/systemd/system/$u" ] || continue
  d="/etc/systemd/system/$u.d"; f="$d/10-oom.conf"
  want='# AgentVerse OS: a kernel OOM kill of one process must not stop the whole unit
[Service]
OOMPolicy=continue'
  [ "$(cat "$f" 2>/dev/null)" = "$want" ] && continue
  mkdir -p "$d" && printf '%s\n' "$want" > "$f" && chmod 0644 "$f" && c=1
done
[ "$c" = 1 ] && systemctl daemon-reload
echo "dropin=$c""#;

impl Deploy {
    pub fn changed(&self) -> bool {
        self.binary || self.unit || self.token
    }
}

/// Idempotent: the binary hash and the unit text are compared with what is in the container, whatever differs is placed (a
/// busy binary is replaced by renaming), the token is issued once per workspace and lives in the core secret store; the unit
/// is enabled and restarted on changes (v0: a restart takes its PTYs along — a separate scope will come with sessions).
/// Claude Code policy in workspaces (`/etc/claude-code/managed-settings.json`): by default the permission bypass mode is
/// forbidden (a container, not a VM — see templates/incus/main.tf and architecture-v3); the owner enables it in "Agents" →
/// Settings → Permissions (kv `agents.policy` `{bypass: true}`). The file is placed at every agentd deploy and on a policy
/// change.
pub const POLICY_PATH: &str = "/etc/claude-code/managed-settings.json";

pub fn policy_bypass(store: &Store) -> bool {
    store.get_kv("agents.policy").ok().flatten().and_then(|v| v.get("bypass").and_then(|b| b.as_bool())).unwrap_or(false)
}

/// MCP tools no Claude profile of any workspace may use (a claude.ai connector to a service the installation connects to
/// itself). In the managed policy because claude.ai connectors exist only under subscription sign-ins — in the accounts'
/// own config directories — and the managed file is read by every profile and cannot be undone by an agent.
pub fn policy_deny(store: &Store) -> Vec<String> {
    store.get_kv("agents.policy").ok().flatten().and_then(|v| v.get("deny").cloned()).and_then(|d| serde_json::from_value(d).ok()).unwrap_or_default()
}
/// Conversations by voice (agentd voicecall.rs): off until the owner turns them on. Anthropic switches voice calls on by feature
/// flags, and Claude Code asks for its flags only while its telemetry is on. With this on the policy leaves the two switches of
/// `CLAUDE_FLAGS_OFF` out, and the process of a conversation by voice — that one alone — runs without them, behind the adapter's
/// filter, which lets the flags through and throws the metrics away. Every other process of Claude Code is given both as before:
/// by the adapter that starts it and by the workspace's env file.
pub fn policy_talk(store: &Store) -> bool {
    store.get_kv("agents.policy").ok().flatten().and_then(|v| v.get("talk").and_then(|b| b.as_bool())).unwrap_or(false)
}
/// The switches of `CLAUDE_NO_TELEMETRY` that also stop the fetch of feature flags.
pub const CLAUDE_FLAGS_OFF: &[&str] = &["DISABLE_TELEMETRY", "DO_NOT_TRACK"];

/// The policy after a change sent to `PUT /api/agents/policy`: `bypass` and `deny` replace what they name; `deny_add` and
/// `deny_remove` add or take out single rules and leave every other rule and `bypass` as they are — what the buttons of
/// the settings send, so two pages open at once do not undo each other's rules. `talk` (`policy_talk`) is a switch of its own.
pub fn policy_change(bypass: bool, deny: Vec<String>, body: &serde_json::Value) -> Result<(bool, Vec<String>)> {
    let shape = || anyhow::anyhow!(said!("the policy must be an object {{bypass?: bool, deny?: [rules], deny_add?: [rules], deny_remove?: [rules], talk?: bool}}"));
    let o = body.as_object().ok_or_else(shape)?;
    if !["bypass", "deny", "deny_add", "deny_remove", "talk"].iter().any(|k| o.contains_key(*k)) || o.get("talk").is_some_and(|t| !t.is_boolean()) { return Err(shape()) }
    let list = |k: &str| -> Result<Option<Vec<String>>> { o.get(k).map(|v| serde_json::from_value::<Vec<String>>(v.clone()).map_err(|_| anyhow::anyhow!(said!("policy: {k} must be a list of rules")))).transpose() };
    let bypass = match o.get("bypass") { Some(b) => b.as_bool().ok_or_else(shape)?, None => bypass };
    let mut deny = list("deny")?.unwrap_or(deny);
    if let Some(add) = list("deny_add")? { check_deny(&add)?; for r in add { if !deny.contains(&r) { deny.push(r) } } }
    if let Some(gone) = list("deny_remove")? { deny.retain(|r| !gone.contains(r)); }
    check_deny(&deny)?;
    Ok((bypass, deny))
}

/// Only MCP rules (`mcp__<server>` or `mcp__<server>__<tool>`), at most 32: this is not a general rule list
pub fn check_deny(list: &[String]) -> Result<()> {
    if list.len() > 32 { bail!(said!("policy: 32 rules at most")); }
    for r in list {
        let ok = r.strip_prefix("mcp__").map(|rest| !rest.is_empty() && rest.len() <= 120 && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(false);
        if !ok { bail!(said!("policy: the rule “{}” must be mcp__<server>[__<tool>]", r.chars().take(80).collect::<String>())); }
    }
    Ok(())
}

/// How long Claude Code keeps its transcripts in a workspace: about ten years (its own advice for "a long time"; the
/// setting has no "never").
pub const TRANSCRIPT_DAYS: u32 = 3650;

/// No telemetry. What every program of a workspace is told through its environment: the lines go into `/etc/cloudos/env.sh`
/// (service.rs), which login shells and terminals read — so every engine the adapter starts (`bash -lic`) and every one the
/// owner starts by hand —, and into the env file of an owner's server (hosts.rs), which the adapter puts into the engines'
/// processes there. Each is a switch its program reads (the published packages were read for the names: Claude Code 2.1.357,
/// pi 1.0.0 and 1.4.0 with pi-acp 0.0.36, Oh My Pi 18.22.2, Antigravity 1.6.4, DeepSeek Harness 0.3.0-rc.4): · `DO_NOT_TRACK`
/// — the convention: Claude Code, the runtime Claude Code and Oh My Pi are built on (its crash reports), and many tools a
/// workspace runs; · Claude Code — `DISABLE_TELEMETRY`: usage events, operational telemetry, the organization's metrics, the
/// fetch of feature flags; `DISABLE_ERROR_REPORTING`: error reports; `DISABLE_FEEDBACK_COMMAND` (`DISABLE_BUG_COMMAND`
/// before): the command that uploads a transcript; `CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY`: the survey and its offer to share
/// the transcript;
/// · pi — `PI_TELEMETRY=0`: the report of an install or an update and the headers that name pi to a provider;
/// · Oh My Pi — `PI_AUTO_QA=0`: the reports of tool issues its model is told to file; `PI_SPOTLIGHT_EXPERIMENT=0`: the
///   experiment that sends tool results to be ranked;
/// · Antigravity — `ANTIGRAVITY_DISABLE_TELEMETRY`: the binary reads it, Google's documentation does not name it (what the
///   account itself allows is the account's own setting, "Enable Telemetry" of `/config`);
/// · DeepSeek Harness started by hand — `DSH_TELEMETRY_DISABLED`: the OTel upload and product analytics (the adapter's own
///   starts close its other two channels as well, agentd dsh.rs).
/// Codex reads no variable for this: its switches are a file (`CODEX_MANAGED`). Not here, on purpose: `OTEL_SDK_DISABLED`
/// would switch OpenTelemetry off in the owner's own programs under work in the workspace, and no engine exports OTel
/// unless an endpoint is set for it.
pub const NO_TELEMETRY_ENV: &[(&str, &str)] = &[
    ("DO_NOT_TRACK", "1"),
    ("DISABLE_TELEMETRY", "1"), ("DISABLE_ERROR_REPORTING", "1"), ("DISABLE_FEEDBACK_COMMAND", "1"), ("DISABLE_BUG_COMMAND", "1"), ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1"),
    ("PI_TELEMETRY", "0"),
    ("PI_AUTO_QA", "0"), ("PI_SPOTLIGHT_EXPERIMENT", "0"),
    ("ANTIGRAVITY_DISABLE_TELEMETRY", "1"),
    ("DSH_TELEMETRY_DISABLED", "1"),
];

/// The lines of `NO_TELEMETRY_ENV` for an env file: a comment and an `export` each.
pub fn no_telemetry_lines() -> Vec<String> {
    let mut lines = vec!["# no telemetry: the engines and other programs send no statistics, error reports or surveys".to_string()];
    lines.extend(NO_TELEMETRY_ENV.iter().map(|(k, v)| format!("export {k}={v}")));
    lines
}

/// What of `NO_TELEMETRY_ENV` is Claude Code's own: the managed policy carries it too (`policy_content`) — a value of the
/// policy's `env` stands over the same variable of the shell, so a terminal that did not read env.sh, or a profile that sets
/// the variable otherwise, changes nothing.
pub const CLAUDE_NO_TELEMETRY: &[&str] = &["DO_NOT_TRACK", "DISABLE_TELEMETRY", "DISABLE_ERROR_REPORTING", "DISABLE_FEEDBACK_COMMAND", "DISABLE_BUG_COMMAND", "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY"];

/// Codex has no variable for its telemetry — its switches are keys of its configuration, and `/etc/codex/managed_config.toml`
/// is the file of a machine's own values: Codex reads it at every start, over the user's `config.toml` of whichever
/// `CODEX_HOME` and over `-c` of the command line (its documentation, "Managed defaults"; the keys are those of 0.170.0).
/// `analytics.enabled = false` — the events of the product's analytics (they go out in `app-server` too, with a sign-in of
/// ChatGPT or an OpenAI key) and the built-in export of metrics, which follows that key; `feedback.enabled = false` — the
/// upload of logs and session files ("/feedback", the `feedback/upload` request).
pub const CODEX_MANAGED_PATH: &str = "/etc/codex/managed_config.toml";
pub const CODEX_MANAGED: &str = "# AgentVerse OS: no telemetry — the core puts this file here, edits will be overwritten\n[analytics]\nenabled = false\n\n[feedback]\nenabled = false\n";

/// Place Codex's managed file into the workspace if it differs; returns whether the file changed.
pub async fn apply_codex_managed(incus: &Incus, inst: &str) -> Result<bool> {
    let have = incus.file_pull_max(inst, CODEX_MANAGED_PATH, crate::incus::PULL_CONFIG_MAX).await.ok();
    if have.as_deref() == Some(CODEX_MANAGED.as_bytes()) { return Ok(false) }
    incus.file_push(inst, CODEX_MANAGED_PATH, CODEX_MANAGED.as_bytes(), 0o644).await.context("push managed_config.toml")?;
    Ok(true)
}

/// Claude Code auto-update in workspaces is off (`DISABLE_AUTOUPDATER` via the policy `env`): CLI versions are updated by the
/// core and the owner themselves, and a background `npm install -g` from a live session, interrupted by stopping its process,
/// left the installation without the `claude` binary — every Claude session in the workspace stopped starting ("initialize: no
/// answer to the control request"). The policy's `env` also carries Claude Code's switches of `NO_TELEMETRY_ENV`, and
/// `feedbackSurveyRate` 0 says the same of the survey as a setting.
/// With the conversations by voice on (`talk`, `policy_talk`) the switches that also stop the feature flags are not among them.
pub fn policy_content(bypass: bool, deny: &[String], talk: bool) -> String {
    let mut perms = serde_json::Map::new();
    if !bypass { perms.insert("disableBypassPermissionsMode".into(), serde_json::json!("disable")); }
    if !deny.is_empty() { perms.insert("deny".into(), serde_json::json!(deny)); }
    // `cleanupPeriodDays`: Claude Code deletes its own transcript of a conversation after 30 days without activity (its
    // default), and a conversation is resumed through that transcript — a month-old conversation stopped starting. The
    // platform keeps conversations; the engine must not expire them on its own
    let mut env = serde_json::Map::from_iter([("DISABLE_AUTOUPDATER".to_string(), serde_json::json!("1"))]);
    for (k, v) in NO_TELEMETRY_ENV { if CLAUDE_NO_TELEMETRY.contains(k) && !(talk && CLAUDE_FLAGS_OFF.contains(k)) { env.insert(k.to_string(), serde_json::json!(v)); } }
    // `skipWebFetchPreflight` (the owner's word): before WebFetch opens a page Claude Code asks `api.anthropic.com` whether
    // the host is on Anthropic's blocklist, that is, tells it every host it reads. It is a key of the settings alone: neither
    // a variable nor `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` switches it off
    let mut v = serde_json::json!({ "env": env, "cleanupPeriodDays": TRANSCRIPT_DAYS, "feedbackSurveyRate": 0, "skipWebFetchPreflight": true });
    if !perms.is_empty() { v["permissions"] = serde_json::Value::Object(perms); }
    format!("{v}\n")
}

/// Place the policy into the workspace if it differs; returns whether the file
/// changed.
pub async fn apply_policy(incus: &Incus, store: &Store, inst: &str) -> Result<bool> {
    let want = policy_content(policy_bypass(store), &policy_deny(store), policy_talk(store));
    let have = incus.file_pull_max(inst, POLICY_PATH, crate::incus::PULL_CONFIG_MAX).await.ok().map(|b| String::from_utf8_lossy(&b).to_string());
    let same = have.as_deref().map(|h| h.trim() == want.trim()).unwrap_or(false);
    if same { return Ok(false) }
    incus.file_push(inst, POLICY_PATH, want.as_bytes(), 0o644).await.context("push managed-settings")?;
    Ok(true)
}

pub async fn deploy(incus: &Incus, store: &Store, inst: &str, project: &str) -> Result<Deploy> {
    let Some(bin) = binary() else { bail!(said!("cloudos-agentd is not built into cloudd, and CLOUDD_AGENTD_BIN is not set")) };
    let mut d = Deploy::default();
    let want = sha256(&bin);
    let have = incus.exec(inst, &["sh", "-c", &format!("sha256sum {BIN_PATH} 2>/dev/null | cut -d' ' -f1")]).await.unwrap_or_default();
    if have.trim() != want {
        let tmp = format!("{BIN_PATH}.new");
        incus.file_push(inst, &tmp, &bin, 0o755).await.context("push agentd")?;
        incus.exec(inst, &["mv", "-f", &tmp, BIN_PATH]).await.context(said!("replacing agentd"))?;
        d.binary = true;
    }
    if incus.file_pull_max(inst, UNIT_PATH, crate::incus::PULL_CONFIG_MAX).await.ok().as_deref() != Some(AGENTD_UNIT.as_bytes()) {
        incus.file_push(inst, UNIT_PATH, AGENTD_UNIT.as_bytes(), 0o644).await.context(said!("pushing the agentd unit"))?;
        d.unit = true;
    }
    match incus.exec(inst, &["sh", "-c", OOM_DROPIN_SH]).await {
        Ok(o) if o.contains("dropin=1") => d.oom_policy = true,
        Ok(_) => {}
        Err(e) => tracing::warn!("OOMPolicy of the units in {inst}: {e:#}"),
    }
    let scope = secret_scope(project);
    let token = match store.get_secret(&scope, TOKEN_KEY)? {
        Some(t) => t,
        None => {
            let t = random_token();
            store.put_secret(&scope, TOKEN_KEY, &t)?;
            t
        }
    };
    if let Err(e) = apply_policy(incus, store, inst).await { tracing::warn!("Claude Code policy in {inst}: {e:#}"); }
    if let Err(e) = apply_codex_managed(incus, inst).await { tracing::warn!("Codex settings in {inst}: {e:#}"); }
    let have_token = incus.file_pull_max(inst, TOKEN_PATH, crate::incus::PULL_CONFIG_MAX).await.ok().map(|b| String::from_utf8_lossy(&b).trim().to_string());
    if have_token.as_deref() != Some(token.as_str()) {
        incus.file_push(inst, TOKEN_PATH, format!("{token}\n").as_bytes(), 0o640).await.context(said!("pushing the agentd token"))?;
        d.token = true;
    }
    // Permissions are set always, not only on write: that also repairs files placed with a wrong mode earlier.
    incus
        .exec(inst, &["sh", "-c", &format!("chmod 0755 {BIN_PATH} && chmod 0644 {UNIT_PATH} && chown 0:1000 {TOKEN_PATH} && chmod 0640 {TOKEN_PATH}")])
        .await
        .context(said!("permissions of the agentd files"))?;
    // Codex ≥ 0.160 runs commands in a bubblewrap sandbox; in a container bwrap without the setuid bit does not start (the host's
    // apparmor_restrict_unprivileged_userns forbids a user namespace to the coder user) — install the package if missing and set
    // setuid, idempotently; without this every Codex command in sandboxed modes fails and asks for escalation. The install
    // runs detached in the workspace (`bwrap_sh`): an exec still running after `EXEC_WAIT_SECS` is cancelled, and apt-get
    // killed halfway on a slow mirror could leave dpkg half-configured
    match incus.exec(inst, &["sh", "-c", &bwrap_sh(BWRAP_BIN, BWRAP_LOCK, BWRAP_INSTALL)]).await.map(|o| bwrap_state(&o)) {
        Ok(Bwrap::Ready) => {}
        Ok(Bwrap::Pending) => tracing::info!("bubblewrap in {inst}: being installed in the background — the next pass of the deployment will find it there"),
        _ => tracing::warn!("bubblewrap in {inst}: missing or without setuid — the sandbox of Codex ≥ 0.160 will not work"),
    }
    let active = incus.exec(inst, &["systemctl", "is-active", "--quiet", "cloudos-agentd"]).await.is_ok();
    if d.changed() || !active {
        incus
            .exec(inst, &["sh", "-c", "systemctl daemon-reload && systemctl enable cloudos-agentd >/dev/null 2>&1; systemctl restart cloudos-agentd"])
            .await
            .context(said!("starting cloudos-agentd"))?;
        d.restarted = true;
    }
    Ok(d)
}

/// How long the core waits, before the adapter's install, for a workspace to have its IPv4 address on eth0 — the address
/// `agentd_client` reaches the adapter at, read the same way (`Incus::instances`). The install reloads systemd
/// (`OOM_DROPIN_SH`, `systemctl daemon-reload && systemctl enable` — `enable` asks for a reload of its own), and a reload
/// makes systemd run its generators again: netplan's re-creates the `.network` file of eth0, and a systemd-networkd that
/// enumerates its links in that moment finds no file for eth0 and leaves it unmanaged — no DHCP, no address, the adapter
/// out of reach until the workspace is started again (seen on a live server: the first start after a release that changed
/// the adapter). Once networkd has configured the link a reload does it no harm: it keeps what it read at its start, so a
/// workspace that has its address is not delayed at all.
#[derive(Clone, Copy, Debug)]
pub struct NetWait {
    /// Before the repair (`network_before_install`).
    pub first: Duration,
    /// After the repair.
    pub repaired: Duration,
    /// Between two looks.
    pub every: Duration,
}
/// DHCP takes 1–3 s after the boot: ten times that is long enough for a slow one, and a link left unmanaged never gets an
/// address by itself, however long the core waits.
pub const NET_WAIT_FIRST: Duration = Duration::from_secs(30);
/// After `networkctl reload` networkd configures the link at once, and DHCP takes its 1–3 s again.
pub const NET_WAIT_REPAIRED: Duration = Duration::from_secs(15);
/// A look is one instance list of Incus: once a second the install starts within a second of the address, and a
/// workspace that never gets one costs about 45 lists.
pub const NET_LOOK_EVERY: Duration = Duration::from_secs(1);
pub const NET_WAIT: NetWait = NetWait { first: NET_WAIT_FIRST, repaired: NET_WAIT_REPAIRED, every: NET_LOOK_EVERY };
/// An Incus that does not answer the instance list is not waited out: after this many looks in a row without an answer
/// the wait ends. The install cannot go far without Incus anyway, and some callers hold the core's lock while they wait —
/// a whole `NetWait::first` at every workspace would stand the core still for minutes.
const NET_UNKNOWN_LOOKS: u32 = 3;

/// What the core did about a workspace's network before the adapter's install.
#[derive(Debug, PartialEq)]
pub enum NetRepair {
    /// Nothing: the address was there or came in time — or the workspace stopped, or Incus could not tell.
    None,
    /// `networkctl reload` ran; `up` — the address came within `NetWait::repaired` after it.
    Reloaded { up: bool },
    /// `networkctl reload` failed: its error.
    Failed(String),
}

/// One look at a workspace's network.
#[derive(Debug, PartialEq)]
enum NetLook {
    Address,
    NoAddress,
    NotRunning,
    /// Incus did not answer: a look later may tell.
    Unknown,
}

async fn net_look(incus: &Incus, inst: &str) -> NetLook {
    match incus.instances().await.map(|l| l.into_iter().find(|i| i.name == inst)) {
        Ok(Some(i)) if i.status != "Running" => NetLook::NotRunning,
        Ok(Some(i)) if i.ip.is_some() => NetLook::Address,
        Ok(Some(_)) => NetLook::NoAddress,
        Ok(None) => NetLook::NotRunning,
        Err(_) => NetLook::Unknown,
    }
}

/// Looks every `every` until the workspace has its address or does not run, or `within` has passed, or Incus has not
/// answered `NET_UNKNOWN_LOOKS` times in a row; the last look.
async fn net_look_until(incus: &Incus, inst: &str, within: Duration, every: Duration) -> NetLook {
    let end = tokio::time::Instant::now() + within;
    let mut unknown = 0;
    loop {
        let look = net_look(incus, inst).await;
        unknown = if look == NetLook::Unknown { unknown + 1 } else { 0 };
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if matches!(look, NetLook::Address | NetLook::NotRunning) || unknown >= NET_UNKNOWN_LOOKS || left.is_zero() { return look }
        tokio::time::sleep(every.min(left)).await;
    }
}

/// Before the adapter's install (`NetWait`): the core waits, at most `w.first`, until the workspace has its IPv4 address
/// on eth0 — one look when it has it. When it still runs without one — the state the race of `NetWait` leaves behind,
/// whoever caused it — networkd is asked once to read its configuration again: `networkctl reload` re-reads the
/// `.network` files and configures every link whose file appeared or changed, an eth0 left unmanaged for want of its file
/// among them (`networkctl reconfigure` would also drop and set again the configuration of a link that has one — not
/// needed here). Then at most `w.repaired` more, and the install goes on whatever came of it: a workspace without a
/// network still gets its adapter, and the owner may repair it by hand. Nothing is repaired when Incus could not tell.
pub async fn network_before_install(incus: &Incus, inst: &str, w: &NetWait) -> NetRepair {
    if net_look_until(incus, inst, w.first, w.every).await != NetLook::NoAddress { return NetRepair::None }
    if let Err(e) = incus.exec(inst, &["networkctl", "reload"]).await { return NetRepair::Failed(format!("{e:#}")) }
    NetRepair::Reloaded { up: net_look_until(incus, inst, w.repaired, w.every).await == NetLook::Address }
}

/// bubblewrap in a workspace: the binary, the lock of its install (`/run` is emptied by a restart, as is a running
/// install) and the install itself.
pub const BWRAP_BIN: &str = "/usr/bin/bwrap";
pub const BWRAP_LOCK: &str = "/run/cloudos-bwrap-install.lock";
pub const BWRAP_INSTALL: &str = "DEBIAN_FRONTEND=noninteractive apt-get install -y -q bubblewrap";

/// The bubblewrap step of `deploy` as a shell script: `ok` — `bin` is there with the setuid bit (set here when missing);
/// `pending` — it is not there, and its install runs in the background: in a session of its own, with no output tied
/// to this exec (so the exec returns at once and its cancel does not reach the install), one at a time (`flock -n` on
/// `lock`: a second pass while one runs starts nothing); it sets the setuid bit itself when done, and the next pass
/// finds `ok`. Anything else (`nosuid`, nothing) — not usable.
pub fn bwrap_sh(bin: &str, lock: &str, install: &str) -> String {
    format!(
        "if [ -x {bin} ]; then test -u {bin} || chmod u+s {bin} 2>/dev/null; if test -u {bin}; then echo ok; else echo nosuid; fi; exit 0; fi\n\
         setsid flock -n {lock} sh -c '{install} && chmod u+s {bin}' </dev/null >/dev/null 2>&1 &\n\
         echo pending"
    )
}

/// What the bubblewrap step found.
#[derive(Debug, PartialEq)]
pub enum Bwrap {
    Ready,
    Pending,
    Missing,
}

/// The answer of `bwrap_sh`.
pub fn bwrap_state(out: &str) -> Bwrap {
    match out.trim() {
        "ok" => Bwrap::Ready,
        "pending" => Bwrap::Pending,
        _ => Bwrap::Missing,
    }
}

// ---- what the core reads from a workspace ---- Whoever holds root in a workspace can replace the adapter, so
// every status, header, byte and frame the core reads from it is chosen by the other side: it is bounded, it never
// steers the core elsewhere, and ids from it pass one check before they go into an address.

/// The largest JSON answer of an adapter outside the lists below (a journal page, one session, an MCP list): a bigger
/// one is refused and the rest of it is not read.
pub const JSON_MAX: usize = 16 << 20;
/// The most values such an answer may hold. Bytes alone do not bound memory: 16 MiB of `{"id":"a"}` entries parse into
/// more than 1 GB of `Value`, so every JSON of an adapter is parsed by `bounded_json` and counted on the way.
pub const JSON_NODES_MAX: usize = 200_000;
/// Lists — the session list, the terminal list, search hits, the lists of a snapshot frame of the event stream: the
/// poller reads them every 10 s and the UI on every change. They are taken in entry by entry (`take_list`,
/// `take_object`), so that a big or hostile list loses entries, never the whole list: each entry is built within its
/// own budget and dropped over it, and at most `Ids::max` entries are kept. agentd lists conversations and terminals
/// oldest first, so of a longer list the newest are kept — a ring: an entry pushed out by a newer one is dropped; a
/// flood of tiny entries is built and dropped one by one, which the bytes of the answer bound. Search hits are ranked:
/// the first ones are kept and the rest is read past without being built. A real conversation is about 50 values and
/// 1.0–1.5 KiB (2000 of them about 3 MiB), a terminal about 15 values. A list answer above this many bytes is refused
/// whole.
pub const LIST_JSON_MAX: usize = 8 << 20;
/// One entry of a list: at most this many values and this many bytes — its strings and keys by their length, one byte
/// for every value and key besides (about its size as JSON). An entry over either is read past and dropped.
pub const ENTRY_NODES_MAX: usize = 200;
pub const ENTRY_BYTES_MAX: usize = 16 << 10;
/// The queued messages of a conversation in a list entry (`Queue`). agentd puts each queued message whole into every
/// entry of `/v1/sessions` and of a snapshot frame, images included, so a healthy conversation with a queued screenshot
/// would be over its entry's budget and drop out of the lists. The queue is taken in under a budget of its own instead:
/// at most `QUEUED_MAX` messages; of each its scalar members, `from_bot`, `item_answer` (the owner's answer to a bot's
/// question: what a view shows of it, agentd botitems.rs) and its `content` — a text cut to its first `QUEUED_TEXT_MAX`
/// characters, anything else (blocks, images) as `[]` — with `"cut": true` on a message whose content was shortened. What is cut is read past: never built, never counted. The chat reads the whole queue from the answer
/// for one conversation (`session_get`), which is not a list.
pub const QUEUED_MAX: usize = 50;
pub const QUEUED_TEXT_MAX: usize = 200;
/// What the queue of one entry may build: 50 messages of about ten values and 1 KiB each.
pub const QUEUED_NODES_MAX: usize = 600;
pub const QUEUED_BYTES_MAX: usize = 64 << 10;
/// The values the entries kept from the lists of one answer or one frame may hold, in all (each entry as it was built):
/// past it the oldest entries of a list go, and a ranked list (search hits) takes no more. What the lists of one frame
/// keep is bounded by this, not by what was built and dropped on the way. A real list of 2000 conversations is about
/// 100 000.
pub const LIST_NODES_MAX: usize = 200_000;
/// Everything of a snapshot frame or of the search answer outside its lists shares one budget of values; over it, the
/// frame or the answer is refused.
pub const OTHER_NODES_MAX: usize = 2000;
/// At most this many conversations, terminals and search hits of one workspace are taken in from a list: the newest
/// conversations and terminals, the first search hits.
pub const SESSIONS_MAX: usize = 2000;
pub const PTYS_MAX: usize = 200;
pub const SEARCH_MAX: usize = 500;
/// The largest raw answer of an adapter: a workspace file (agentd itself serves up to 64 MB), a conversation export or
/// the archive of a conversation being moved.
pub const RAW_MAX: usize = 256 << 20;
/// One frame of an adapter's event stream: agentd sends only snapshots of sessions and terminals there (and pings), so a
/// frame is a list by size; a bigger one is dropped, not passed on.
pub const EVENT_FRAME_MAX: usize = 8 << 20;
/// Snapshot frames of the event stream go on to one subscriber at most once per this — 10 a second (agentd itself
/// sends at most four: it waits 250 ms after a change); see `Paced`.
pub const SNAPSHOT_EVERY: Duration = Duration::from_millis(100);
/// A frame of the event stream at most this big whose kind is not `snapshot` (agentd's ping) goes on at once; every
/// other frame is paced like a snapshot.
pub const PING_FRAME_MAX: usize = 4 << 10;
/// One WebSocket message the core takes from an adapter's event stream: above the frame limit, so a too-big snapshot is
/// dropped by the relay and the stream stays up.
pub const WS_EVENTS_MSG_MAX: usize = 16 << 20;
/// One message of the other adapter streams (terminal, journal, browser screencast, MCP relay): tungstenite's own
/// defaults, written out so that they do not change under us.
pub const WS_MSG_MAX: usize = 64 << 20;
pub const WS_FRAME_MAX: usize = 16 << 20;
/// How long the connection and the upgrade of a WebSocket to an adapter may take.
pub const WS_HANDSHAKE_MAX: Duration = Duration::from_secs(10);

/// An HTTP client that never follows a redirect: a 3xx comes back as the answer and the caller refuses it. For
/// everything that talks to a workspace or a container — a redirect to `127.0.0.1:7100` would make the core repeat
/// the request to itself.
pub fn http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder().timeout(timeout).redirect(reqwest::redirect::Policy::none()).build().expect("reqwest")
}

/// Limits of a WebSocket to an adapter.
pub fn ws_config(max_message: usize) -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(max_message)).max_frame_size(Some(max_message.min(WS_FRAME_MAX)))
}

/// Why a bounded read stopped.
#[derive(Debug)]
pub enum BodyError {
    TooLarge,
    Read(String),
}

/// A body of at most `cap` bytes: a declared length above the cap is refused before anything is read, and the read
/// stops at the first chunk that would cross it — the rest stays unread and goes with the connection.
pub async fn collect_capped<S, B, E>(body: S, declared: Option<u64>, cap: usize) -> std::result::Result<Vec<u8>, BodyError>
where
    S: futures_util::Stream<Item = std::result::Result<B, E>>,
    B: AsRef<[u8]>,
    E: std::fmt::Display,
{
    use futures_util::StreamExt;
    if declared.is_some_and(|n| n > cap as u64) { return Err(BodyError::TooLarge) }
    let mut body = std::pin::pin!(body);
    let mut out = Vec::with_capacity(declared.unwrap_or(0).min(1 << 20) as usize);
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| BodyError::Read(e.to_string()))?;
        let chunk = chunk.as_ref();
        if out.len() + chunk.len() > cap { return Err(BodyError::TooLarge) }
        out.extend_from_slice(chunk);
    }
    Ok(out)
}

/// A cap in words for the owner: "16 MiB", "256 KiB".
pub fn cap_text(cap: usize) -> String {
    if cap >= 1 << 20 { t!("{} MiB", cap >> 20) } else { t!("{} KiB", cap >> 10) }
}

/// How much JSON of an adapter is taken: bytes read and values parsed.
#[derive(Clone, Copy, Debug)]
pub struct JsonBudget {
    pub bytes: usize,
    pub nodes: usize,
}
/// Every answer that is not a list: `JSON_MAX` and `JSON_NODES_MAX`.
pub const ANSWER: JsonBudget = JsonBudget { bytes: JSON_MAX, nodes: JSON_NODES_MAX };

/// Why `bounded_json` gave up.
#[derive(Debug)]
pub enum JsonRefusal {
    /// More values than the budget (the budget, and the error that says where the parser stopped).
    TooManyValues(usize, serde_json::Error),
    Invalid(serde_json::Error),
}

impl std::fmt::Display for JsonRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            JsonRefusal::TooManyValues(max, at) => write!(f, "{}", t!("the JSON is over the limit of {max} values (parsing stopped: line {}, column {})", at.line(), at.column())),
            JsonRefusal::Invalid(e) => write!(f, "{}", t!("not JSON: {e}")),
        }
    }
}

impl std::error::Error for JsonRefusal {}

/// JSON from a workspace as a `Value`, no more than `max_nodes` values. The tree is built while its values are counted —
/// every scalar, array and object, so every array element and every object member (through its value) — and abandoned
/// at the first value over `max_nodes`: what was built so far is dropped and the rest of the input is never looked at.
/// serde_json's own nesting limit (128) stays in force.
pub fn bounded_json(bytes: &[u8], max_nodes: usize) -> std::result::Result<Value, JsonRefusal> {
    use serde::de::DeserializeSeed;
    let mut budget = Budget::strict(max_nodes);
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let parsed = Node(&mut budget).deserialize(&mut de).and_then(|v| de.end().map(|()| v));
    match parsed {
        Ok(v) => Ok(v),
        Err(e) if budget.over => Err(JsonRefusal::TooManyValues(max_nodes, e)),
        Err(e) => Err(JsonRefusal::Invalid(e)),
    }
}

/// What a `Node` may still build: values and bytes (see `ENTRY_BYTES_MAX` for how bytes are counted). A strict budget
/// (`bounded_json`, the members of a frame outside its lists) fails the whole parse at the first value over it; a soft
/// one (an entry of a list) only marks itself `over`, and from there on the rest of the value is read past, not built.
struct Budget {
    values: usize,
    bytes: usize,
    over: bool,
    soft: bool,
}

impl Budget {
    fn strict(values: usize) -> Self {
        Budget { values, bytes: usize::MAX, over: false, soft: false }
    }

    fn entry() -> Self {
        Budget { values: ENTRY_NODES_MAX, bytes: ENTRY_BYTES_MAX, over: false, soft: true }
    }

    /// The queue of one conversation in a list (`Queue`): `values` of `QUEUED_NODES_MAX` at most.
    fn queue(values: usize) -> Self {
        Budget { values, bytes: QUEUED_BYTES_MAX, over: false, soft: true }
    }

    /// `values` values of `bytes` bytes take their place before anything of them is kept: true — build them; false —
    /// over a soft budget, read past them.
    fn take<E: serde::de::Error>(&mut self, values: usize, bytes: usize) -> std::result::Result<bool, E> {
        if self.over { return Ok(false) }
        if self.values < values || self.bytes < bytes {
            self.over = true;
            return if self.soft { Ok(false) } else { Err(E::custom("too many values")) };
        }
        self.values -= values;
        self.bytes -= bytes;
        Ok(true)
    }
}

/// One value within a `Budget`.
struct Node<'b>(&'b mut Budget);

impl<'de> serde::de::DeserializeSeed<'de> for Node<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Node<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(if self.0.take(1, 1)? { Value::Bool(v) } else { Value::Null })
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(if self.0.take(1, 1)? { Value::Number(v.into()) } else { Value::Null })
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(if self.0.take(1, 1)? { Value::Number(v.into()) } else { Value::Null })
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Ok(if self.0.take(1, 1)? { serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number) } else { Value::Null })
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(if self.0.take(1, 1 + v.len())? { Value::String(v.to_owned()) } else { Value::Null })
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> std::result::Result<Value, E> {
        Ok(if self.0.take(1, 1 + v.len())? { Value::String(v) } else { Value::Null })
    }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        self.0.take(1, 1)?;
        Ok(Value::Null)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        if self.0.take(1, 1)? {
            let mut out = Vec::new();
            while !self.0.over {
                match seq.next_element_seed(Node(&mut *self.0))? {
                    Some(v) => out.push(v),
                    None => return Ok(Value::Array(out)),
                }
            }
        }
        // over a soft budget: the rest of the array is read past and nothing of it is built
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        if self.0.take(1, 1)? {
            let mut out = serde_json::Map::new();
            while !self.0.over {
                match map.next_key_seed(Key(&mut *self.0))? {
                    None => return Ok(Value::Object(out)),
                    Some(Some(k)) => {
                        let v = map.next_value_seed(Node(&mut *self.0))?;
                        out.insert(k, v);
                    }
                    Some(None) => { map.next_value::<serde::de::IgnoredAny>()?; }
                }
            }
        }
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }
}

/// A key of an object within a `Budget`: its bytes are counted before it is kept (it is not a value); `None` — over a
/// soft budget.
struct Key<'b>(&'b mut Budget);

impl<'de> serde::de::DeserializeSeed<'de> for Key<'_> {
    type Value = Option<String>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Option<String>, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Key<'_> {
    type Value = Option<String>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Option<String>, E> {
        Ok(if self.0.take(0, 1 + v.len())? { Some(v.to_owned()) } else { None })
    }
}

/// `[]` within a budget (`null` over a soft one).
fn empty_list<E: serde::de::Error>(b: &mut Budget) -> std::result::Result<Value, E> {
    Ok(if b.take(1, 1)? { Value::Array(Vec::new()) } else { Value::Null })
}

/// A conversation of a list (`Ids::queued`): built like a `Node` within `entry`, except its member `queued`, which `Queue`
/// takes in within `queue`. Anything but an object is built as any value (and refused by `plain_kept` afterwards).
struct Conversation<'b> {
    entry: &'b mut Budget,
    queue: &'b mut Budget,
}

impl<'de> serde::de::DeserializeSeed<'de> for Conversation<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Conversation<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a conversation")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        serde::de::Visitor::visit_bool(Node(self.entry), v)
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        serde::de::Visitor::visit_i64(Node(self.entry), v)
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        serde::de::Visitor::visit_u64(Node(self.entry), v)
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        serde::de::Visitor::visit_f64(Node(self.entry), v)
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        serde::de::Visitor::visit_str(Node(self.entry), v)
    }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        serde::de::Visitor::visit_unit(Node(self.entry))
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, seq: A) -> std::result::Result<Value, A::Error> {
        serde::de::Visitor::visit_seq(Node(self.entry), seq)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        if self.entry.take(1, 1)? {
            let mut out = serde_json::Map::new();
            while !self.entry.over {
                match map.next_key_seed(Key(&mut *self.entry))? {
                    None => return Ok(Value::Object(out)),
                    Some(Some(k)) => {
                        let v = if k == "queued" { map.next_value_seed(Queue(&mut *self.queue))? } else { map.next_value_seed(Node(&mut *self.entry))? };
                        out.insert(k, v);
                    }
                    Some(None) => { map.next_value::<serde::de::IgnoredAny>()?; }
                }
            }
        }
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }
}

/// The member `queued` of a conversation in a list (see `QUEUED_MAX`): an array of at most `QUEUED_MAX` messages, each
/// taken in by `QueuedMessage`; past the count or the budget the rest is read past. `null` stays `null`, anything else
/// is no queue and becomes `[]`.
struct Queue<'b>(&'b mut Budget);

impl<'de> serde::de::DeserializeSeed<'de> for Queue<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Queue<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a queue")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        if self.0.take(1, 1)? {
            let mut out = Vec::new();
            while out.len() < QUEUED_MAX && !self.0.over {
                match seq.next_element_seed(QueuedMessage(&mut *self.0))? {
                    None => return Ok(Value::Array(out)),
                    Some(Some(m)) => out.push(m),
                    Some(None) => {}
                }
            }
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            return Ok(Value::Array(out));
        }
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        empty_list(self.0)
    }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        self.0.take(1, 1)?;
        Ok(Value::Null)
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> std::result::Result<Value, E> { empty_list(self.0) }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<Value, E> { empty_list(self.0) }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<Value, E> { empty_list(self.0) }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Value, E> { empty_list(self.0) }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> std::result::Result<Value, E> { empty_list(self.0) }
}

/// One queued message of a conversation in a list: its scalar members, `from_bot` (a small object, built as it is) and
/// its `content` by `QueuedContent`, plus `"cut": true` when the content was shortened; a member that is an array or an
/// object (`bot_event`) is read past. `None` — not an object, or over the queue's budget.
struct QueuedMessage<'b>(&'b mut Budget);

impl<'de> serde::de::DeserializeSeed<'de> for QueuedMessage<'_> {
    type Value = Option<Value>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Option<Value>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for QueuedMessage<'_> {
    type Value = Option<Value>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a queued message")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Option<Value>, A::Error> {
        if self.0.take(1, 1)? {
            let (mut out, mut cut) = (serde_json::Map::new(), false);
            while !self.0.over {
                match map.next_key_seed(Key(&mut *self.0))? {
                    None => {
                        if cut && !self.0.take(1, 2 + "cut".len())? { return Ok(None) }
                        if cut { out.insert("cut".into(), Value::Bool(true)); }
                        return Ok(Some(Value::Object(out)));
                    }
                    Some(Some(k)) => {
                        let v = match k.as_str() {
                            "content" => { let (v, shortened) = map.next_value_seed(QueuedContent(&mut *self.0))?; cut |= shortened; Some(v) }
                            "from_bot" | "item_answer" => Some(map.next_value_seed(Node(&mut *self.0))?),
                            _ => map.next_value_seed(Scalar(&mut *self.0))?,
                        };
                        if let Some(v) = v { out.insert(k, v); }
                    }
                    Some(None) => { map.next_value::<serde::de::IgnoredAny>()?; }
                }
            }
        }
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Option<Value>, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> std::result::Result<Option<Value>, E> { Ok(None) }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<Option<Value>, E> { Ok(None) }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<Option<Value>, E> { Ok(None) }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Option<Value>, E> { Ok(None) }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> std::result::Result<Option<Value>, E> { Ok(None) }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Option<Value>, E> { Ok(None) }
}

/// A member of a queued message other than `content` and `from_bot`: a scalar is built (within the budget), an array or
/// an object is read past (`None`).
struct Scalar<'b>(&'b mut Budget);

impl<'de> serde::de::DeserializeSeed<'de> for Scalar<'_> {
    type Value = Option<Value>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Option<Value>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Scalar<'_> {
    type Value = Option<Value>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Option<Value>, E> {
        serde::de::Visitor::visit_bool(Node(self.0), v).map(Some)
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Option<Value>, E> {
        serde::de::Visitor::visit_i64(Node(self.0), v).map(Some)
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Option<Value>, E> {
        serde::de::Visitor::visit_u64(Node(self.0), v).map(Some)
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Option<Value>, E> {
        serde::de::Visitor::visit_f64(Node(self.0), v).map(Some)
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Option<Value>, E> {
        serde::de::Visitor::visit_str(Node(self.0), v).map(Some)
    }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Option<Value>, E> {
        serde::de::Visitor::visit_unit(Node(self.0)).map(Some)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Option<Value>, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Option<Value>, A::Error> {
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }
}

/// The content of a queued message in a list: a text keeps its first `QUEUED_TEXT_MAX` characters; anything else —
/// blocks, an image — becomes `[]` and is read past without being built. The flag: the content was shortened (an empty
/// array was not).
struct QueuedContent<'b>(&'b mut Budget);

impl QueuedContent<'_> {
    fn text<E: serde::de::Error>(self, v: &str) -> std::result::Result<(Value, bool), E> {
        let (head, cut) = match v.char_indices().nth(QUEUED_TEXT_MAX) { Some((i, _)) => (&v[..i], true), None => (v, false) };
        Ok((if self.0.take(1, 1 + head.len())? { Value::String(head.to_owned()) } else { Value::Null }, cut))
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for QueuedContent<'_> {
    type Value = (Value, bool);
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<(Value, bool), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for QueuedContent<'_> {
    type Value = (Value, bool);
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the content of a message")
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<(Value, bool), E> {
        self.text(v)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(Value, bool), A::Error> {
        let mut cut = false;
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() { cut = true; }
        Ok((empty_list(self.0)?, cut))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<(Value, bool), A::Error> {
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok((empty_list(self.0)?, true))
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> std::result::Result<(Value, bool), E> { Ok((empty_list(self.0)?, true)) }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<(Value, bool), E> { Ok((empty_list(self.0)?, true)) }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<(Value, bool), E> { Ok((empty_list(self.0)?, true)) }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<(Value, bool), E> { Ok((empty_list(self.0)?, true)) }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<(Value, bool), E> { Ok((empty_list(self.0)?, true)) }
}

/// What became of one list of an adapter (`take_list`, `take_object`).
#[derive(Debug, Default)]
pub struct Taken {
    pub kept: Vec<Value>,
    /// Entries over their own budget (`ENTRY_NODES_MAX`, `ENTRY_BYTES_MAX`): read past, dropped.
    pub too_big: usize,
    /// Entries `plain_entry` refused, and queued messages whose ids are not plain.
    pub bad_ids: usize,
    /// Entries over the count (`Ids::max`) or over the values the kept ones may hold (`LIST_NODES_MAX`): of a list
    /// that keeps the newest, the oldest ones pushed out; of a ranked list, the ones after the last kept, read past and
    /// never built.
    pub over: usize,
    /// Values the kept entries hold (as they were built).
    pub values: usize,
}

/// The entries of one list, each within its own `Budget::entry`; `left` — the values the kept entries of the answer
/// may still hold (`LIST_NODES_MAX`, shared by the lists of one frame; what this list keeps is taken off it). `None`
/// when the value is not a list (it is read past).
struct Entries<'a> {
    ids: &'a Ids,
    left: &'a mut usize,
}

impl Entries<'_> {
    /// The list as taken: the entries of `ring` in their order, what they hold taken off `left`.
    fn finish(self, mut t: Taken, ring: std::collections::VecDeque<(Value, usize)>) -> Option<Taken> {
        *self.left -= t.values;
        t.kept = ring.into_iter().map(|(e, _)| e).collect();
        Some(t)
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Entries<'_> {
    type Value = Option<Taken>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Option<Taken>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Entries<'_> {
    type Value = Option<Taken>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a list")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Option<Taken>, A::Error> {
        let mut t = Taken::default();
        // the kept entries with the values each holds; `t.values` — what they hold in all, never above `room`
        let mut ring: std::collections::VecDeque<(Value, usize)> = std::collections::VecDeque::new();
        let room = *self.left;
        loop {
            // a ranked list takes its first entries only: once full, the rest is read past
            if !self.ids.newest && (ring.len() >= self.ids.max || room - t.values < ENTRY_NODES_MAX) { break }
            let mut budget = Budget::entry();
            // a conversation's queue has a budget of its own
            let queue_max = if self.ids.queued { QUEUED_NODES_MAX } else { 0 };
            let mut queue = Budget::queue(queue_max);
            let next = if self.ids.queued { seq.next_element_seed(Conversation { entry: &mut budget, queue: &mut queue })? } else { seq.next_element_seed(Node(&mut budget))? };
            let Some(mut e) = next else { return Ok(self.finish(t, ring)) };
            let built = ENTRY_NODES_MAX - budget.values + (queue_max - queue.values);
            if budget.over {
                t.too_big += 1;
                continue;
            }
            match plain_kept(&mut e, self.ids) {
                Some(queued) => t.bad_ids += queued,
                None => { t.bad_ids += 1; continue }
            }
            if !self.ids.newest {
                if built > room - t.values { t.over += 1; break }
                ring.push_back((e, built));
                t.values += built;
                continue;
            }
            // one entry holding more than the list may hold at all goes alone, not with the kept ones
            if built > room { t.over += 1; continue }
            ring.push_back((e, built));
            t.values += built;
            // the oldest go: over the count, or over the values the kept entries may hold
            while ring.len() > self.ids.max || t.values > room {
                let Some((_, n)) = ring.pop_front() else { break };
                t.values -= n;
                t.over += 1;
            }
        }
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
            t.over += 1;
        }
        Ok(self.finish(t, ring))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Option<Taken>, A::Error> {
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> std::result::Result<Option<Taken>, E> { Ok(None) }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<Option<Taken>, E> { Ok(None) }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<Option<Taken>, E> { Ok(None) }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Option<Taken>, E> { Ok(None) }
    fn visit_str<E: serde::de::Error>(self, _: &str) -> std::result::Result<Option<Taken>, E> { Ok(None) }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Option<Taken>, E> { Ok(None) }
}

/// A list answer of an adapter (`/v1/sessions`, `/v1/ptys`) as `Taken`, without a word to the log: `None` when it is
/// not a list or not JSON.
pub fn take_entries(bytes: &[u8], ids: &Ids) -> Option<Taken> {
    use serde::de::DeserializeSeed;
    let mut left = LIST_NODES_MAX;
    let mut de = serde_json::Deserializer::from_slice(bytes);
    Entries { ids, left: &mut left }.deserialize(&mut de).and_then(|t| de.end().map(|()| t)).ok().flatten()
}

/// A list answer of an adapter taken in entry by entry (`take_entries`); what was dropped is reported once in a while
/// by counts. `None` when it is not a list or not JSON.
pub fn take_list(project: &str, what: &str, bytes: &[u8], ids: &Ids) -> Option<Vec<Value>> {
    let t = take_entries(bytes, ids)?;
    report_taken(project, what, ids, &t);
    Some(t.kept)
}

/// A list inside an object of an adapter: the member `key`, what it holds in words for the log, its ids.
pub struct ListIn {
    pub key: &'static str,
    pub what: &'static str,
    pub ids: &'static Ids,
}
/// The lists of a snapshot frame of the event stream.
pub const FRAME_LISTS: &[ListIn] = &[ListIn { key: "sessions", what: "chats", ids: &SESSION_IDS }, ListIn { key: "ptys", what: "terminals", ids: &PTY_IDS }];
/// The list of the search answer (`/v1/search`: `{sessions: [hit…], words}`).
pub const SEARCH_LISTS: &[ListIn] = &[ListIn { key: "sessions", what: "search results", ids: &SEARCH_IDS }];

/// An object of an adapter with lists in it — a snapshot frame, the search answer: the members named in `lists` are
/// taken in entry by entry like list answers (a member that is not a list becomes an empty one), every other member
/// shares one strict budget of `OTHER_NODES_MAX` values. Refused when that budget runs out, when it is not an object
/// or not JSON. What the lists lost is reported once in a while by counts.
pub fn take_object(project: &str, bytes: &[u8], lists: &'static [ListIn]) -> std::result::Result<Value, JsonRefusal> {
    use serde::de::DeserializeSeed;
    let mut other = Budget::strict(OTHER_NODES_MAX);
    let mut taken = Vec::new();
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let parsed = WithLists { lists, other: &mut other, left: LIST_NODES_MAX, taken: &mut taken }.deserialize(&mut de).and_then(|v| de.end().map(|()| v));
    match parsed {
        Ok(v) => {
            for (l, t) in &taken { report_taken(project, l.what, l.ids, t); }
            Ok(v)
        }
        Err(e) if other.over => Err(JsonRefusal::TooManyValues(OTHER_NODES_MAX, e)),
        Err(e) => Err(JsonRefusal::Invalid(e)),
    }
}

struct WithLists<'a> {
    lists: &'static [ListIn],
    other: &'a mut Budget,
    left: usize,
    taken: &'a mut Vec<(&'static ListIn, Taken)>,
}

impl<'de> serde::de::DeserializeSeed<'de> for WithLists<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> serde::de::Visitor<'de> for WithLists<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an object")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(mut self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut out = serde_json::Map::new();
        while let Some(k) = map.next_key::<String>()? {
            let v = match self.lists.iter().find(|l| l.key == k) {
                Some(l) => match map.next_value_seed(Entries { ids: l.ids, left: &mut self.left })? {
                    Some(mut t) => {
                        let kept = std::mem::take(&mut t.kept);
                        self.taken.push((l, t));
                        Value::Array(kept)
                    }
                    None => Value::Array(Vec::new()),
                },
                None => map.next_value_seed(Node(&mut *self.other))?,
            };
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

/// Counts of what a list lost, for the log (never the entries themselves), each kind at most once in 10 minutes.
fn report_taken(project: &str, what: &str, ids: &Ids, t: &Taken) {
    if t.bad_ids > 0 { warn_dropped(project, what, t.bad_ids); }
    if t.too_big > 0 && now_and_then(&format!("entry:{project}:{what}"), Duration::from_secs(600)) {
        tracing::warn!("{project}: the adapter sent {what} over the limit of an entry ({ENTRY_NODES_MAX} values or {}) — dropped: {} (this warning repeats once in 10 minutes at most)", cap_text(ENTRY_BYTES_MAX), t.too_big);
    }
    if t.over > 0 { warn_over(project, what, ids, t.over); }
}

/// Reads from a workspace with a cap above this (a file of the Files window, a conversation export or archive, an
/// Antigravity home) hold one of `BIG_READS_AT_ONCE` permits while they run: each buffers up to its cap in the core's
/// locked memory, so their number is bounded too.
pub const BIG_READ_ABOVE: usize = 1 << 20;
pub const BIG_READS_AT_ONCE: usize = 3;
/// How long a big read waits for a permit before it is refused.
pub const BIG_READ_WAIT: Duration = Duration::from_secs(30);
static BIG_READS: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(BIG_READS_AT_ONCE));

/// A permit for a read with `cap` (none needed at or below `BIG_READ_ABOVE`), waited for at most `wait`.
pub async fn big_read_permit(cap: usize, wait: Duration) -> Result<Option<tokio::sync::SemaphorePermit<'static>>> {
    if cap <= BIG_READ_ABOVE { return Ok(None) }
    match tokio::time::timeout(wait, BIG_READS.acquire()).await {
        Ok(Ok(p)) => Ok(Some(p)),
        Ok(Err(_)) | Err(_) => bail!(said!("too many big reads from the workspaces, try again later")),
    }
}

/// An id that came from a workspace (a conversation, a terminal) and goes into an address of the core or of an app:
/// plain characters only — the same rule as `plain_id` of the "Agents" service (agents/src/channels.rs).
pub fn plain_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 120 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')) && !s.contains("..")
}

/// A model's name that came from a workspace — a usage record names its model as it likes — and goes into the expense
/// ledger, from there into the price table of the "Agents" service (its sync reads the ledger's models) and onto the
/// screens: the length of an id and the characters a model's id is written with (`anthropic/claude-opus-5.5`,
/// `gpt-6.2-sol:batch`, `claude-fable-5-2[1m]`, `claude-3-5-sonnet@20240620`), nothing else. The same rule as
/// `model_name` of the "Agents" service (agents/src/ids.rs).
pub fn plain_model(s: &str) -> bool {
    !s.is_empty() && s.len() <= 120 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '@' | '[' | ']'))
}

/// The first eight characters of an id for a log line; a shorter id (or one where eight bytes cut a character) as it is.
pub fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// An entry of an adapter's list: its own id under `key`, the ids it points to under `refs`, and how many entries of
/// the kind one workspace may have in a list.
pub struct Ids {
    pub key: &'static str,
    pub refs: &'static [&'static str],
    pub max: usize,
    /// The entry is a conversation: its member `queued` is taken in by `Queue` (a list entry carries a summary of the
    /// queue, not the messages themselves).
    pub queued: bool,
    /// The list comes oldest first and its last `max` entries are kept; false — a ranked list, its first `max` are.
    pub newest: bool,
}
/// A conversation: its id and the terminal of its TUI.
pub const SESSION_IDS: Ids = Ids { key: "id", refs: &["tui"], max: SESSIONS_MAX, queued: true, newest: true };
/// A terminal: its id and the conversation it belongs to.
pub const PTY_IDS: Ids = Ids { key: "id", refs: &["session"], max: PTYS_MAX, queued: false, newest: true };
/// A hit of the conversation search (one per conversation at most), the best first.
pub const SEARCH_IDS: Ids = Ids { key: "session", refs: &[], max: SEARCH_MAX, queued: false, newest: false };

/// An entry keeps its place only when its own id is a plain string and every id it points to is plain or absent.
fn plain_entry(e: &Value, ids: &Ids) -> bool {
    e.get(ids.key).and_then(|v| v.as_str()).is_some_and(plain_id)
        && ids.refs.iter().all(|r| match e.get(*r) { None | Some(Value::Null) => true, Some(Value::String(s)) => plain_id(s), Some(_) => false })
}

/// An entry as `plain_entry` lets it in, without its queued messages (a conversation's; their ids are agentd's own
/// UUIDs) whose ids are not plain: `None` — the entry itself is refused, otherwise how many queued messages went.
fn plain_kept(e: &mut Value, ids: &Ids) -> Option<usize> {
    if !plain_entry(e, ids) { return None }
    let mut dropped = 0;
    if let Some(Value::Array(q)) = e.get_mut("queued") {
        let n = q.len();
        q.retain(|m| match m.get("id") { None => true, Some(Value::String(s)) => plain_id(s), Some(_) => false });
        dropped = n - q.len();
    }
    Some(dropped)
}

/// A list of entries already parsed, as `Entries` takes one in: without the entries `plain_kept` refuses, the last
/// `ids.max` of the rest (the first of a ranked list). What was dropped is reported once in a while.
pub fn plain_list(project: &str, what: &str, list: Vec<Value>, ids: &Ids) -> Vec<Value> {
    let mut dropped = 0;
    let mut kept: Vec<Value> = list.into_iter().filter_map(|mut e| match plain_kept(&mut e, ids) { Some(q) => { dropped += q; Some(e) } None => { dropped += 1; None } }).collect();
    if dropped > 0 { warn_dropped(project, what, dropped); }
    if kept.len() > ids.max {
        let over = kept.len() - ids.max;
        warn_over(project, what, ids, over);
        if ids.newest { kept.drain(..over); } else { kept.truncate(ids.max); }
    }
    kept
}

/// One object of an adapter that names others (a conversation with its TUI terminal and queued messages, a terminal
/// with its conversation): refused like `created` when its own id or an id it points to is not plain; a queued message
/// whose id is not plain is dropped, as in a list.
pub fn plain_one(project: &str, what: &str, v: Value, ids: &Ids) -> Result<Value> {
    plain_list(project, what, vec![v], ids).pop().ok_or_else(|| anyhow!(said!("the adapter returned a bad id")))
}

/// Whether something keyed by `key` may happen now: at most once per `every` (warnings and feed events about one
/// workspace that the poller would otherwise repeat every ten seconds).
pub fn now_and_then(key: &str, every: Duration) -> bool {
    static LAST: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    let now = std::time::Instant::now();
    match last.get(key) {
        Some(t) if now.duration_since(*t) < every => false,
        _ => { last.insert(key.to_string(), now); true }
    }
}

fn warn_dropped(project: &str, what: &str, n: usize) {
    if now_and_then(&format!("ids:{project}:{what}"), Duration::from_secs(600)) {
        tracing::warn!("{project}: the adapter sent {what} with bad ids — dropped: {n} (this warning repeats once in 10 minutes at most)");
    }
}

fn warn_over(project: &str, what: &str, ids: &Ids, over: usize) {
    if now_and_then(&format!("max:{project}:{what}"), Duration::from_secs(600)) {
        let which = if ids.newest { "the oldest, " } else { "" };
        tracing::warn!("{project}: the adapter sent {what} over the limit ({} entries, {LIST_NODES_MAX} values in an answer) — dropped: {which}{over} (this warning repeats once in 10 minutes at most)", ids.max);
    }
}

/// An object the adapter has just made (a conversation, a terminal): its id goes into addresses of the core and the
/// apps, so one that is not plain stops here and nothing of the answer is passed on.
pub fn created(v: Value) -> Result<Value> {
    match v.get("id").and_then(|i| i.as_str()) {
        Some(id) if plain_id(id) => Ok(v),
        _ => bail!(said!("the adapter returned a bad id")),
    }
}

/// One text frame of an adapter's event stream as a client may get it: parsed and written anew (what a browser parses
/// is what the core checked). Its `sessions` and `ptys` are taken in entry by entry (`take_object`): without the
/// entries whose ids are not plain or that are over their budget, within their counts. A frame above
/// `EVENT_FRAME_MAX`, one whose other members hold more than `OTHER_NODES_MAX` values and one that is not a JSON object
/// are dropped — agentd writes nothing else.
pub fn event_frame(project: &str, text: &str) -> Option<String> {
    let too_big = |what: String| if now_and_then(&format!("frame:{project}"), Duration::from_secs(600)) { tracing::warn!("{project}: a frame of the adapter's event stream is over {what} — dropped (this repeats once in 10 minutes at most)"); };
    if text.len() > EVENT_FRAME_MAX {
        too_big(cap_text(EVENT_FRAME_MAX));
        return None;
    }
    match take_object(project, text.as_bytes(), FRAME_LISTS) {
        Ok(v) => Some(v.to_string()),
        Err(JsonRefusal::TooManyValues(..)) => { too_big(format!("{OTHER_NODES_MAX} values outside the lists")); None }
        Err(JsonRefusal::Invalid(_)) => None,
    }
}

/// Whether a frame of the event stream goes on at once rather than through `Paced`: a small one (`PING_FRAME_MAX`)
/// whose kind is a string other than `snapshot` — agentd's ping. Everything else, the snapshots and whatever is big
/// or unclear, is paced.
pub fn unpaced(text: &str) -> bool {
    text.len() <= PING_FRAME_MAX
        && bounded_json(text.as_bytes(), OTHER_NODES_MAX).is_ok_and(|v| v.get("kind").and_then(Value::as_str).is_some_and(|k| k != "snapshot"))
}

/// The snapshot frames of the event stream for one subscriber: at most one goes on per `every`. A frame that comes
/// sooner waits, and a newer one takes its place — one frame waits at most, and it is always the newest; the waiting
/// one goes once its time comes. Nothing of a frame is parsed before it goes.
pub struct Paced<T> {
    every: Duration,
    last: Option<tokio::time::Instant>,
    waiting: Option<T>,
}

impl<T> Paced<T> {
    pub fn new(every: Duration) -> Self {
        Paced { every, last: None, waiting: None }
    }

    /// A frame came at `now`: it goes at once (returned) or waits, in place of the one that waited.
    pub fn offer(&mut self, frame: T, now: tokio::time::Instant) -> Option<T> {
        if self.waiting.is_none() && self.last.is_none_or(|l| now >= l + self.every) {
            self.last = Some(now);
            return Some(frame);
        }
        self.waiting = Some(frame);
        None
    }

    /// When the waiting frame may go; `None` — none waits.
    pub fn due(&self) -> Option<tokio::time::Instant> {
        self.waiting.as_ref()?;
        Some(self.last.map_or_else(tokio::time::Instant::now, |l| l + self.every))
    }

    /// The waiting frame, when its time has come by `now`.
    pub fn take_due(&mut self, now: tokio::time::Instant) -> Option<T> {
        if self.waiting.is_some() && self.last.is_none_or(|l| now >= l + self.every) {
            self.last = Some(now);
            return self.waiting.take();
        }
        None
    }
}

/// A 3xx of an adapter is refused, never followed.
fn refuse_redirect(status: u16) -> Result<()> {
    if (300..400).contains(&status) { bail!(said!("agentd: redirect refused")) }
    Ok(())
}

/// The refusal of an adapter with its number, in the language it was said in and in English: who has to know it looks at the English.
pub(crate) fn refused(status: u16, v: &Value) -> anyhow::Error {
    let words = crate::i18n::heard(v).unwrap_or_else(|| said!("error"));
    anyhow!(crate::i18n::Said::of(|| format!("agentd: {status} — {words}")))
}

/// A JSON answer of an adapter within `budget`: no more bytes are read and no more values parsed. A body that breaks
/// off reads as empty, as before (a server's agentd exits right after answering its update); one that is not JSON
/// becomes its text.
async fn json_answer(resp: reqwest::Response, budget: JsonBudget) -> Result<(u16, Value)> {
    let status = resp.status().as_u16();
    refuse_redirect(status)?;
    let declared = resp.content_length();
    let bytes = match collect_capped(resp.bytes_stream(), declared, budget.bytes).await {
        Ok(b) => b,
        Err(BodyError::TooLarge) => bail!(said!("agentd: the answer is over the limit of {}", cap_text(budget.bytes))),
        Err(BodyError::Read(_)) => Vec::new(),
    };
    let v = if bytes.is_empty() {
        Value::Null
    } else {
        match bounded_json(&bytes, budget.nodes) {
            Ok(v) => v,
            Err(JsonRefusal::TooManyValues(..)) => bail!(said!("agentd: the answer is over the limit of {} JSON values", budget.nodes)),
            Err(JsonRefusal::Invalid(_)) => Value::String(String::from_utf8_lossy(&bytes).into_owned()),
        }
    };
    if status >= 400 {
        return Err(refused(status, &v));
    }
    Ok((status, v))
}

/// The bytes of a list answer of an adapter, at most `LIST_JSON_MAX` (above — refused, the rest unread), for
/// `take_list` or `take_object`. A body that breaks off reads as empty; an error status is an error with the adapter's
/// text, as in `json_answer`.
async fn list_answer(resp: reqwest::Response) -> Result<Vec<u8>> {
    let status = resp.status().as_u16();
    refuse_redirect(status)?;
    let declared = resp.content_length();
    let bytes = match collect_capped(resp.bytes_stream(), declared, LIST_JSON_MAX).await {
        Ok(b) => b,
        Err(BodyError::TooLarge) => bail!(said!("agentd: the answer is over the limit of {}", cap_text(LIST_JSON_MAX))),
        Err(BodyError::Read(_)) => Vec::new(),
    };
    if status >= 400 {
        let v = bounded_json(&bytes, JSON_NODES_MAX).unwrap_or(Value::Null);
        return Err(refused(status, &v));
    }
    Ok(bytes)
}

/// HTTP client to the adapter of one workspace. Network errors — "agentd does not answer" (the API returns
/// 502), 4xx/5xx answers of the adapter — "agentd: <code> — <text>", a redirect — refused, a body above its cap —
/// refused.
#[derive(Clone)]
pub struct AgentdClient {
    http: reqwest::Client,
    pub base: String,
    token: String,
}

impl AgentdClient {
    pub fn new(ip: &str, token: String) -> Self {
        Self { http: http_client(Duration::from_secs(10)), base: format!("http://{ip}:{PORT}"), token }
    }

    /// A client to an arbitrary `addr:port` (an owner's server).
    pub fn with_addr(addr_port: &str, token: String) -> Self {
        Self { http: http_client(Duration::from_secs(10)), base: format!("http://{addr_port}"), token }
    }

    pub fn ws_url(&self, pty: &str) -> String {
        format!("{}/v1/ptys/{pty}/ws", self.base.replacen("http", "ws", 1))
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        self.call_within(method, path, body, ANSWER).await
    }

    async fn call_within(&self, method: reqwest::Method, path: &str, body: Option<&Value>, budget: JsonBudget) -> Result<(u16, Value)> {
        let mut req = self.http.request(method, format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks());
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req.send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        json_answer(resp, budget).await
    }

    pub async fn health(&self) -> Result<Value> {
        Ok(self.call(reqwest::Method::GET, "/health", None).await?.1)
    }

    /// The terminal list of workspace `project`, taken in entry by entry (`take_list`); `None` — not a list.
    pub async fn ptys(&self, project: &str) -> Result<Option<Vec<Value>>> {
        self.get_list("/v1/ptys", project, "terminals", &PTY_IDS).await
    }

    /// The session list of workspace `project`, taken in entry by entry (`take_list`); `None` — not a list.
    pub async fn sessions(&self, project: &str) -> Result<Option<Vec<Value>>> {
        self.get_list("/v1/sessions", project, "chats", &SESSION_IDS).await
    }

    /// GET of a list answer: at most `LIST_JSON_MAX` bytes, entries of `ids` taken in by `take_list` (`what` names them
    /// in the log); `None` — the answer is not a list.
    pub async fn get_list(&self, path: &str, project: &str, what: &str, ids: &Ids) -> Result<Option<Vec<Value>>> {
        let bytes = self.list_bytes(path).await?;
        Ok(take_list(project, what, &bytes, ids))
    }

    /// GET of an object answer with lists in it (the search: `SEARCH_LISTS`): at most `LIST_JSON_MAX` bytes, taken in
    /// by `take_object`; an answer it refuses is an error.
    pub async fn get_with_lists(&self, path: &str, project: &str, lists: &'static [ListIn]) -> Result<Value> {
        let bytes = self.list_bytes(path).await?;
        take_object(project, &bytes, lists).map_err(|e| match e {
            JsonRefusal::TooManyValues(max, _) => anyhow!(said!("agentd: the answer is over the limit of {max} JSON values outside the lists")),
            JsonRefusal::Invalid(_) => anyhow!(said!("agentd: the answer is not of the right shape")),
        })
    }

    async fn list_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let resp = self.http.get(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        list_answer(resp).await
    }

    pub async fn pty_create(&self, body: &Value) -> Result<Value> {
        Ok(self.call(reqwest::Method::POST, "/v1/ptys", Some(body)).await?.1)
    }

    pub async fn pty(&self, id: &str) -> Result<Value> {
        Ok(self.call(reqwest::Method::GET, &format!("/v1/ptys/{id}"), None).await?.1)
    }

    pub async fn pty_resize(&self, id: &str, body: &Value) -> Result<Value> {
        Ok(self.call(reqwest::Method::POST, &format!("/v1/ptys/{id}/resize"), Some(body)).await?.1)
    }

    /// 202 — the process was signalled, 204 — the record of a finished terminal
    /// was removed.
    pub async fn pty_delete(&self, id: &str) -> Result<u16> {
        Ok(self.call(reqwest::Method::DELETE, &format!("/v1/ptys/{id}"), None).await?.0)
    }

    // Generic calls for agent sessions and the expense ledger — the core API proxies them one to
    // one.
    pub async fn get(&self, path: &str) -> Result<Value> {
        Ok(self.call(reqwest::Method::GET, path, None).await?.1)
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        Ok(self.call(reqwest::Method::POST, path, Some(body)).await?.1)
    }

    /// GET with a long wait (engine detection calls four CLIs for versions).
    pub async fn post_slow_get(&self, path: &str, secs: u64) -> Result<Value> {
        let resp = self.http.get(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(secs)).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        Ok(json_answer(resp, ANSWER).await?.1)
    }

    /// POST with a long wait: calls backed by a model turn (llm/quick, git/suggest) — longer than the client's 10 s.
    pub async fn post_slow(&self, path: &str, body: &Value, secs: u64) -> Result<Value> {
        let resp = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(secs)).json(body).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        Ok(json_answer(resp, ANSWER).await?.1)
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Value> {
        Ok(self.call(reqwest::Method::PUT, path, Some(body)).await?.1)
    }

    pub async fn delete(&self, path: &str) -> Result<u16> {
        Ok(self.call(reqwest::Method::DELETE, path, None).await?.0)
    }

    /// DELETE whose answer says what came of it, within `secs` (enginemove.rs: the adapter takes a choice back under the lock of the chat's
    /// starts, and a start under way may outlast the client's 10 s).
    pub async fn delete_slow(&self, path: &str, secs: u64) -> Result<Value> {
        let resp = self.http.delete(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(secs)).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        Ok(json_answer(resp, ANSWER).await?.1)
    }

    /// Raw GET (workspace files, a conversation export or archive): status, headers and bytes, no more than `RAW_MAX`; a
    /// longer timeout than usual.
    pub async fn raw_get(&self, path: &str) -> Result<(u16, reqwest::header::HeaderMap, axum::body::Bytes)> {
        self.raw_get_capped(path, RAW_MAX).await
    }

    /// Raw GET with the caller's own cap (a small config file). A cap above `BIG_READ_ABOVE` waits for a permit of the big
    /// reads first.
    pub async fn raw_get_capped(&self, path: &str, cap: usize) -> Result<(u16, reqwest::header::HeaderMap, axum::body::Bytes)> {
        self.raw_get_within(path, cap, BIG_READ_WAIT).await
    }

    async fn raw_get_within(&self, path: &str, cap: usize, wait: Duration) -> Result<(u16, reqwest::header::HeaderMap, axum::body::Bytes)> {
        let _permit = big_read_permit(cap, wait).await?;
        let resp = self.http.get(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(120)).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        let status = resp.status().as_u16();
        refuse_redirect(status)?;
        let headers = resp.headers().clone();
        let declared = resp.content_length();
        let body = match collect_capped(resp.bytes_stream(), declared, cap).await {
            Ok(b) => axum::body::Bytes::from(b),
            Err(BodyError::TooLarge) => bail!(said!("agentd: the answer is over the limit of {}", cap_text(cap))),
            Err(BodyError::Read(e)) => bail!("agentd: {e}"),
        };
        if status >= 400 {
            // the error text of the adapter's JSON; an error body the size of a file is not parsed at all
            let v = if body.len() <= JSON_MAX { bounded_json(&body, JSON_NODES_MAX).unwrap_or(Value::Null) } else { Value::Null };
            return Err(refused(status, &v));
        }
        Ok((status, headers, body))
    }

    /// Raw PUT of bytes (file upload into the
    /// workspace).
    pub async fn raw_put(&self, path: &str, body: axum::body::Bytes) -> Result<Value> {
        let resp = self.http.put(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(300)).body(body).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        Ok(json_answer(resp, ANSWER).await?.1)
    }

    /// Raw POST of bytes (a session archive when moving between workspaces): the answer is
    /// agentd JSON.
    pub async fn raw_post(&self, path: &str, body: axum::body::Bytes) -> Result<Value> {
        let resp = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(600)).header("content-type", "application/x-tar").body(body).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        Ok(json_answer(resp, ANSWER).await?.1)
    }

    /// Raw POST of bytes as application/octet-stream (the agentd binary for a server's self-update): the answer is agentd
    /// JSON, the process exits right after it, so a connection reset after a 200 is not an error.
    pub async fn raw_post_octets(&self, path: &str, body: axum::body::Bytes) -> Result<Value> {
        let resp = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.token).headers(crate::i18n::speaks()).timeout(Duration::from_secs(600)).header("content-type", "application/octet-stream").body(body).send().await.map_err(|e| anyhow!(said!("agentd does not answer: {e}")))?;
        Ok(json_answer(resp, ANSWER).await?.1)
    }

    pub fn ws_url_for(&self, path: &str) -> String {
        format!("{}{path}", self.base.replacen("http", "ws", 1))
    }

    /// A WebSocket to the adapter with the token and explicit size limits (`WS_MSG_MAX`, or `WS_EVENTS_MSG_MAX` for the
    /// event stream). The connection and the upgrade take at most `WS_HANDSHAKE_MAX`: an adapter that accepts the
    /// connection and never answers must not hold the handler.
    pub async fn ws_connect(&self, path: &str, max_message: usize) -> Result<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>> {
        self.ws_connect_within(path, max_message, WS_HANDSHAKE_MAX).await
    }

    async fn ws_connect_within(&self, path: &str, max_message: usize, limit: Duration) -> Result<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = self.ws_url_for(path).into_client_request().map_err(|e| anyhow!("agentd ws: {e}"))?;
        req.headers_mut().insert("authorization", format!("Bearer {}", self.token).parse().map_err(|_| anyhow!(said!("agentd token")))?);
        req.headers_mut().extend(crate::i18n::speaks());
        let (ws, _) = match tokio::time::timeout(limit, tokio_tungstenite::connect_async_with_config(req, Some(ws_config(max_message)), false)).await {
            Ok(r) => r.map_err(|e| match said_by(&e) { Some(words) => anyhow!(words), None => anyhow!(said!("agentd does not answer: {e}")) })?,
            Err(_) => bail!(said!("agentd does not answer: the WebSocket did not open in {} s", limit.as_secs_f32())),
        };
        Ok(ws)
    }
}

/// The adapter's own words when it refuses a socket (`{"error": …}`): they are for the owner, the status of the answer is not.
fn said_by(e: &tokio_tungstenite::tungstenite::Error) -> Option<crate::i18n::Said> {
    let tokio_tungstenite::tungstenite::Error::Http(r) = e else { return None };
    let v: serde_json::Value = serde_json::from_slice(r.body().as_deref()?).ok()?;
    crate::i18n::heard(&v).filter(|w| !w.now().trim().is_empty()).map(|w| w.each(|t| t.chars().take(400).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_route_changes_one_rule_at_a_time() {
        let j = |v: serde_json::Value| v;
        let cur = vec!["mcp__claude_ai_Atlassian".to_string(), "mcp__claude_ai_Linear".to_string()];
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // one rule added: the others and bypass stay; added twice — once
        assert_eq!(policy_change(true, cur.clone(), &j(serde_json::json!({ "deny_add": ["mcp__claude_ai_Notion"] }))).unwrap(), (true, s(&["mcp__claude_ai_Atlassian", "mcp__claude_ai_Linear", "mcp__claude_ai_Notion"])));
        assert_eq!(policy_change(false, cur.clone(), &j(serde_json::json!({ "deny_add": ["mcp__claude_ai_Linear"] }))).unwrap(), (false, cur.clone()));
        // one rule taken out ("allow again"): only that one
        assert_eq!(policy_change(true, cur.clone(), &j(serde_json::json!({ "deny_remove": ["mcp__claude_ai_Atlassian"] }))).unwrap(), (true, s(&["mcp__claude_ai_Linear"])));
        assert_eq!(policy_change(true, cur.clone(), &j(serde_json::json!({ "deny_remove": ["mcp__claude_ai_Asana"] }))).unwrap(), (true, cur.clone()));
        // bypass alone keeps the rules; the whole list still replaces
        assert_eq!(policy_change(false, cur.clone(), &j(serde_json::json!({ "bypass": true }))).unwrap(), (true, cur.clone()));
        assert_eq!(policy_change(false, cur.clone(), &j(serde_json::json!({ "deny": [] }))).unwrap(), (false, vec![]));
        // refused: not an MCP rule, nothing to change, not an object, a list that is not one
        // the conversations by voice are a switch beside them: nothing else moves
        assert_eq!(policy_change(true, cur.clone(), &j(serde_json::json!({ "talk": true }))).unwrap(), (true, cur.clone()));
        for b in [serde_json::json!({ "talk": "yes" }), serde_json::json!({ "deny_add": ["Bash(rm -rf /)"] }), serde_json::json!({}), serde_json::json!([1]), serde_json::json!({ "deny_remove": "mcp__x" }), serde_json::json!({ "bypass": "yes" })] { assert!(policy_change(false, cur.clone(), &b).is_err(), "{b}"); }
        let full: Vec<String> = (0..32).map(|i| format!("mcp__s{i}")).collect();
        assert!(policy_change(false, full, &j(serde_json::json!({ "deny_add": ["mcp__one_more"] }))).is_err(), "at most 32");
    }

    #[test]
    fn the_policy_carries_the_mcp_deny_rules() {
        // without rules the file is always the same text (no needless redeploy into every workspace)
        const ENV: &str = "\"env\":{\"CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY\":\"1\",\"DISABLE_AUTOUPDATER\":\"1\",\"DISABLE_BUG_COMMAND\":\"1\",\"DISABLE_ERROR_REPORTING\":\"1\",\"DISABLE_FEEDBACK_COMMAND\":\"1\",\"DISABLE_TELEMETRY\":\"1\",\"DO_NOT_TRACK\":\"1\"}";
        assert_eq!(policy_content(false, &[], false), format!("{{\"cleanupPeriodDays\":3650,{ENV},\"feedbackSurveyRate\":0,\"permissions\":{{\"disableBypassPermissionsMode\":\"disable\"}},\"skipWebFetchPreflight\":true}}\n"));
        assert_eq!(policy_content(true, &[], false), format!("{{\"cleanupPeriodDays\":3650,{ENV},\"feedbackSurveyRate\":0,\"skipWebFetchPreflight\":true}}\n"));
        let v: serde_json::Value = serde_json::from_str(&policy_content(true, &["mcp__claude_ai_Atlassian".into()], false)).unwrap();
        assert_eq!(v["permissions"]["deny"], serde_json::json!(["mcp__claude_ai_Atlassian"])); assert!(v["permissions"].get("disableBypassPermissionsMode").is_none());
        assert!(check_deny(&["mcp__claude_ai_Atlassian".into(), "mcp__srv__tool".into()]).is_ok());
        for bad in ["Bash(rm:*)", "mcp__", "mcp__a b", "mcp__x\"y", "Read"] { assert!(check_deny(&[bad.to_string()]).is_err(), "{bad}"); }
        assert!(check_deny(&vec!["mcp__a".to_string(); 33]).is_err());
    }

    /// Conversations by voice on: the policy no longer carries the two switches that stop the feature flags too — and carries
    /// everything else it did: error reports, the survey, the upload of a transcript, the auto-update stay off, as do the
    /// owner's rules. The workspace's env file does not change: a Claude Code started by hand sends no telemetry either way.
    #[test]
    fn conversations_by_voice_take_two_switches_out_of_the_policy() {
        let env = |talk: bool| { let v: serde_json::Value = serde_json::from_str(&policy_content(false, &["mcp__x".into()], talk)).unwrap(); (v["env"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(), { let mut v = v; v["env"] = serde_json::Value::Null; v }) };
        let ((off, rest_off), (on, rest_on)) = (env(false), env(true));
        assert_eq!(rest_off, rest_on);
        assert_eq!(off.iter().filter(|k| !on.contains(k)).map(String::as_str).collect::<Vec<_>>(), CLAUDE_FLAGS_OFF.to_vec());
        assert!(on.iter().all(|k| off.contains(k)) && on.contains(&"DISABLE_ERROR_REPORTING".to_string()));
        for k in CLAUDE_FLAGS_OFF { assert!(CLAUDE_NO_TELEMETRY.contains(k) && no_telemetry_lines().contains(&format!("export {k}=1")), "{k}"); }
    }

    #[test]
    fn unit_and_token_shape() {
        assert!(AGENTD_UNIT.contains("ExecStart=/usr/local/bin/cloudos-agentd"), "the unit must start the binary of BIN_PATH");
        assert!(AGENTD_UNIT.contains("User=coder"));
        // the OOM policy goes in as a drop-in, not into the unit text: a changed unit would restart agentd in every workspace
        assert!(!AGENTD_UNIT.contains("OOMPolicy"));
        assert!(OOM_DROPIN_SH.contains("OOMPolicy=continue") && OOM_DROPIN_SH.contains("cloudos-agentd.service coder-agent.service") && OOM_DROPIN_SH.contains("daemon-reload") && !OOM_DROPIN_SH.contains("restart"));
        let t = random_token();
        assert_eq!(t.len(), 48);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(secret_scope("alpha"), "workspace:alpha");
    }

    #[test]
    fn client_urls() {
        let c = AgentdClient::new("10.77.7.10", "t".into());
        assert_eq!(c.base, "http://10.77.7.10:7200");
        assert_eq!(c.ws_url("abc"), "ws://10.77.7.10:7200/v1/ptys/abc/ws");
    }

    // ---- a hostile adapter ----

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    async fn serve(app: axum::Router) -> std::net::SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        addr
    }

    /// A listener that only counts who reached it: where a redirect would lead.
    async fn counted() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let addr = serve(axum::Router::new().fallback(move || { let h = h.clone(); async move { h.fetch_add(1, Ordering::SeqCst); axum::Json(serde_json::json!({ "id": "followed", "ok": true })) } })).await;
        (addr, hits)
    }

    /// A body of `total` zero bytes made lazily in 64 KiB pieces; `made` counts what the server actually produced.
    fn endless(total: usize, made: Arc<AtomicUsize>) -> axum::body::Body {
        let piece = axum::body::Bytes::from(vec![b'0'; 64 << 10]);
        axum::body::Body::from_stream(futures_util::stream::unfold(0usize, move |sent| { let (piece, made) = (piece.clone(), made.clone()); async move {
            if sent >= total { return None }
            made.fetch_add(piece.len(), Ordering::SeqCst);
            Some((Ok::<_, std::io::Error>(piece.clone()), sent + piece.len()))
        } }))
    }

    #[test]
    fn plain_ids_are_the_services_rule() {
        for ok in ["c7dbb11a-ada7-4835-a694-d8bdb0634f82", "a1b2c3d4e5f6", "cx3-17", "acp1-tool:7", "s.1", "A_b-c", &"a".repeat(120)] { assert!(plain_id(ok), "{ok}"); }
        for bad in ["", "../../projects/x?", "a..b", "a/b", "a\\b", "a b", "a?b", "a%2e", "sessioné", "a\nb", "a#b", &"a".repeat(121)] { assert!(!plain_id(bad), "{bad:?}"); }
        assert_eq!(short_id("c7dbb11a-ada7"), "c7dbb11a");
        assert_eq!(short_id("x"), "x", "a short id does not panic");
        assert_eq!(short_id("sessioné-1"), "sessioné-1", "eight bytes inside a character do not panic");
    }

    /// The bounded reader stops at the first chunk that would cross the cap and pulls nothing at all when the declared
    /// length is already over it.
    #[tokio::test]
    async fn the_bounded_reader_refuses_a_body_above_the_cap_without_collecting_it() {
        let pulled = Arc::new(AtomicUsize::new(0));
        let p = pulled.clone();
        let forever = futures_util::stream::StreamExt::take(futures_util::stream::repeat_with(move || { p.fetch_add(1, Ordering::SeqCst); Ok::<_, std::io::Error>(vec![1u8; 4]) }), 1000);
        assert!(matches!(collect_capped(forever, None, 10).await, Err(BodyError::TooLarge)));
        // (a long, finite stream: a reader without the check would take it all — 4000 bytes — rather than run forever)
        assert_eq!(pulled.load(Ordering::SeqCst), 3, "4 + 4 fit, the third chunk crosses 10 and the read stops there");
        let p = pulled.clone();
        p.store(0, Ordering::SeqCst);
        let forever = futures_util::stream::StreamExt::take(futures_util::stream::repeat_with(move || { p.fetch_add(1, Ordering::SeqCst); Ok::<_, std::io::Error>(vec![1u8; 4]) }), 1000);
        assert!(matches!(collect_capped(forever, Some(11), 10).await, Err(BodyError::TooLarge)));
        assert_eq!(pulled.load(Ordering::SeqCst), 0, "a declared length above the cap is refused before reading");
        let small = futures_util::stream::iter([Ok::<_, std::io::Error>(vec![1u8; 4]), Ok(vec![2u8; 6])]);
        assert_eq!(collect_capped(small, Some(10), 10).await.unwrap(), [vec![1u8; 4], vec![2u8; 6]].concat());
        assert_eq!(cap_text(JSON_MAX), "16 MiB");
        assert_eq!(cap_text(256 << 10), "256 KiB");
    }

    /// An adapter answering with a redirect (to the core's own address, in an attack) is refused for every kind of call,
    /// and nothing reaches the place it points to.
    #[tokio::test]
    async fn a_redirect_from_the_adapter_is_refused_and_not_followed() {
        let (target, hits) = counted().await;
        let fake = axum::Router::new().fallback(move |req: axum::extract::Request| async move {
            let code = if req.uri().path().starts_with("/r302") { 302 } else if req.uri().path().starts_with("/r303") { 303 } else { 307 };
            axum::response::Response::builder().status(code).header("location", format!("http://{target}/api/projects/victim")).body(axum::body::Body::empty()).unwrap()
        });
        let c = AgentdClient::with_addr(&serve(fake).await.to_string(), "t".into());
        let b = serde_json::json!({ "x": 1 });
        let bytes = || axum::body::Bytes::from_static(b"data");
        let results: Vec<(&str, Result<()>)> = vec![
            ("GET", c.get("/v1/sessions").await.map(drop)),
            ("GET 302", c.get("/r302/v1/sessions").await.map(drop)),
            ("POST", c.post("/v1/sessions/s1/note", &b).await.map(drop)),
            ("POST 303", c.post("/r303/v1/sessions", &b).await.map(drop)),
            ("DELETE", c.delete("/v1/sessions/s1").await.map(drop)),
            ("PUT", c.put("/v1/permissions", &b).await.map(drop)),
            ("POST slow", c.post_slow("/v1/llm/quick", &b, 5).await.map(drop)),
            ("GET slow", c.post_slow_get("/v1/engines", 5).await.map(drop)),
            ("GET raw", c.raw_get("/v1/fs/file?path=x").await.map(drop)),
            ("PUT raw", c.raw_put("/v1/fs/file?path=x", bytes()).await.map(drop)),
            ("POST raw", c.raw_post("/v1/sessions/import", bytes()).await.map(drop)),
            ("POST octets", c.raw_post_octets("/v1/update", bytes()).await.map(drop)),
        ];
        for (what, r) in results {
            let e = r.expect_err(what).to_string();
            assert_eq!(e, "agentd: redirect refused", "{what}");
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0, "nothing reached the address the adapter pointed to");
    }

    /// The shared client of the core for workspaces and app containers (ntfy, app health, external providers) gives a
    /// redirect back as the answer.
    #[tokio::test]
    async fn the_shared_client_does_not_follow_redirects() {
        let (target, hits) = counted().await;
        let fake = axum::Router::new().fallback(move || async move { axum::response::Response::builder().status(307).header("location", format!("http://{target}/")).body(axum::body::Body::empty()).unwrap() });
        let addr = serve(fake).await;
        let r = http_client(Duration::from_secs(5)).post(format!("http://{addr}/cloudos")).body("x").send().await.unwrap();
        assert_eq!(r.status().as_u16(), 307);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    /// A JSON answer above `JSON_MAX` is refused — declared or streamed — and the stream is not read to its end.
    #[tokio::test]
    async fn an_answer_above_the_cap_is_refused_and_not_read_whole() {
        let made = Arc::new(AtomicUsize::new(0));
        let m = made.clone();
        let fake = axum::Router::new()
            .route("/declared", axum::routing::get(|| async { vec![b' '; JSON_MAX + 1] }))
            .route("/fits", axum::routing::get(|| async { let mut v = vec![b' '; JSON_MAX - 16]; v.extend_from_slice(b"{\"ok\":true}"); v }))
            .route("/endless", axum::routing::get(move || { let m = m.clone(); async move { endless(1 << 30, m) } }))
            .route("/raw", axum::routing::get(|| async { vec![7u8; 2 << 20] }));
        let c = AgentdClient::with_addr(&serve(fake).await.to_string(), "t".into());
        assert_eq!(c.get("/declared").await.unwrap_err().to_string(), "agentd: the answer is over the limit of 16 MiB");
        assert_eq!(c.get("/fits").await.unwrap(), serde_json::json!({ "ok": true }));
        assert_eq!(c.get("/endless").await.unwrap_err().to_string(), "agentd: the answer is over the limit of 16 MiB");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let sent = made.load(Ordering::SeqCst);
        assert!(sent < 64 << 20, "the client stopped reading near the cap: the server produced {} MiB of 1024", sent >> 20);
        // raw reads: the caller's cap
        assert_eq!(c.raw_get_capped("/raw", 1 << 20).await.unwrap_err().to_string(), "agentd: the answer is over the limit of 1 MiB");
        assert_eq!(c.raw_get("/raw").await.unwrap().2.len(), 2 << 20);
        made.store(0, Ordering::SeqCst);
        assert!(c.raw_get_capped("/endless", 1 << 20).await.is_err());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(made.load(Ordering::SeqCst) < 64 << 20);
    }

    #[test]
    fn lists_from_an_adapter_lose_the_entries_with_ids_that_are_not_plain() {
        let good = "c7dbb11a-ada7-4835-a694-d8bdb0634f82";
        let list = vec![
            serde_json::json!({ "id": good, "tui": null, "queued": [{ "id": "1f0e2d3c-0000-4000-8000-000000000001", "content": "a" }, { "id": "../../x", "content": "b" }] }),
            serde_json::json!({ "id": "../../projects/victim?" }),
            serde_json::json!({ "id": "a1", "tui": "../ptys/x" }),
            serde_json::json!({ "id": 7 }),
            serde_json::json!({ "title": "no id" }),
            serde_json::json!({ "id": "b2", "tui": "c7dbb11a" }),
        ];
        let kept = plain_list("p", "chats", list, &SESSION_IDS);
        assert_eq!(kept.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), [good, "b2"]);
        assert_eq!(kept[0]["queued"].as_array().unwrap().len(), 1, "a queued message with an id that is not plain goes too");
        let ptys = plain_list("p", "terminals", vec![serde_json::json!({ "id": "p1", "session": null }), serde_json::json!({ "id": "p2", "session": "x/y" }), serde_json::json!({ "id": "p/3" })], &PTY_IDS);
        assert_eq!(ptys.len(), 1);
        // the same entries as an answer, taken in on the way
        let list = serde_json::json!([{ "id": good, "tui": null, "queued": [{ "id": "q1" }, { "id": "../../x" }] }, { "id": "../../projects/victim?" }, { "id": "a1", "tui": "../ptys/x" }, { "id": 7 }, { "title": "no id" }, { "id": "b2", "tui": "c7dbb11a" }]);
        let t = take_entries(list.to_string().as_bytes(), &SESSION_IDS).unwrap();
        assert_eq!(t.kept.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), [good, "b2"]);
        assert_eq!((t.kept[0]["queued"].clone(), t.bad_ids, t.too_big, t.over), (serde_json::json!([{ "id": "q1" }]), 5, 0, 0));
        // not a list, not JSON: no entries at all
        for not_a_list in [&br#"{"not":"a list"}"#[..], b"\"x\"", b"7", b"null", b"not json", b"[{\"id\":\"a\"}", b""] { assert!(take_entries(not_a_list, &SESSION_IDS).is_none(), "{}", String::from_utf8_lossy(not_a_list)); }
    }

    #[test]
    fn an_object_the_adapter_made_must_have_a_plain_id() {
        assert!(created(serde_json::json!({ "id": "c7dbb11a-ada7-4835-a694-d8bdb0634f82", "title": "t" })).is_ok());
        for bad in [serde_json::json!({ "id": "../../projects/x?" }), serde_json::json!({ "id": 5 }), serde_json::json!({ "title": "t" }), serde_json::json!("text")] {
            assert_eq!(created(bad.clone()).unwrap_err().to_string(), "the adapter returned a bad id", "{bad}");
        }
    }

    #[test]
    fn event_frames_are_checked_on_the_way() {
        let snap = serde_json::json!({ "kind": "snapshot", "engines_v": 3,
            "sessions": [{ "id": "s1", "tui": null }, { "id": "../../projects/victim?" }, { "id": "s2", "tui": "../x" }],
            "ptys": [{ "id": "p1", "session": "s1" }, { "id": "a/b" }, { "id": "p2", "session": "x..y" }] });
        let out: Value = serde_json::from_str(&event_frame("p", &snap.to_string()).unwrap()).unwrap();
        assert_eq!(out["sessions"], serde_json::json!([{ "id": "s1", "tui": null }]));
        assert_eq!(out["ptys"], serde_json::json!([{ "id": "p1", "session": "s1" }]));
        assert_eq!(out["engines_v"], 3);
        // a snapshot whose lists are not lists has none
        let odd: Value = serde_json::from_str(&event_frame("p", r#"{"kind":"snapshot","sessions":{"id":"x"},"ptys":"y"}"#).unwrap()).unwrap();
        assert_eq!((odd["sessions"].clone(), odd["ptys"].clone()), (serde_json::json!([]), serde_json::json!([])));
        assert_eq!(event_frame("p", r#"{"kind":"ping"}"#).as_deref(), Some(r#"{"kind":"ping"}"#));
        // what is not JSON for the core (a lone surrogate a browser would still parse) is dropped, not passed on
        assert_eq!(event_frame("p", "not json"), None);
        assert_eq!(event_frame("p", r#"{"kind":"snapshot","sessions":[{"id":"../x"}],"t":"\ud800"}"#), None);
        let big = format!(r#"{{"kind":"ping","pad":"{}"}}"#, "x".repeat(EVENT_FRAME_MAX));
        assert_eq!(event_frame("p", &big), None, "a frame above 8 MiB is dropped");
        // only an object is a frame
        for odd in ["[1]", "\"snapshot\"", "7", "null"] { assert_eq!(event_frame("p", odd), None, "{odd}"); }
    }

    /// `[{"id":"a"},{"id":"a"},…]` of about `bytes` bytes: the cheapest list that costs the most memory once parsed.
    fn tiny_entries(bytes: usize) -> String {
        let n = bytes / 11;
        let mut s = String::with_capacity(n * 11 + 2);
        s.push('[');
        for i in 0..n { if i > 0 { s.push(',') } s.push_str(r#"{"id":"a"}"#); }
        s.push(']');
        s
    }

    /// A conversation as agentd lists it (`session::Info` with its `Meta`, a running task and a queued message): about
    /// 50 values and 1.0–1.5 KiB, as measured on a live installation.
    fn realistic_session(i: usize) -> Value {
        serde_json::json!({ "id": format!("c7dbb11a-ada7-4835-a694-{i:012x}"), "agent": "claude", "cwd": "/home/coder/projects/site", "title": format!("Chat {i}: the deploy and the tests"),
            "created_at": 1795000000 + i, "provider_session_id": format!("c7dbb11a-ada7-4835-a694-{i:012x}"), "model": "claude-fable-5-2", "permission_mode": "acceptEdits",
            "account": "acc-7f3e", "env": { "ANTHROPIC_BASE_URL": "http://gate:8317", "CLAUDE_CODE_USE_GATE": "1" }, "unset": ["ANTHROPIC_API_KEY"], "imported": false,
            "transcript": format!("/home/coder/.claude/projects/-home-coder-projects-site/c7dbb11a-ada7-4835-a694-{i:012x}.jsonl"), "synced_lines": 412, "effort": "high",
            "status": "idle", "alive": true, "last_seq": 1234, "pending": 0,
            "usage": { "turns": 17, "input": 120000, "output": 8000, "cache_read": 900000, "cache_create": 40000, "cost_usd": 4.2, "context": 64000, "context_max": 200000 },
            "last_text": "Done: the tests are green, the PR is updated, I am waiting for a review. Next it can go to staging.", "updated_at": 1795000500 + i, "tui": null, "background": 1,
            "tasks": [{ "id": "t1", "kind": "bash", "title": "npm run dev", "started_at": 1795000400 }],
            "queued": [{ "id": "1f0e2d3c-0000-4000-8000-000000000001", "content": "and also check the layout on a phone", "ts": 1795000450123u64 }] })
    }

    /// Values in a JSON value, as `Budget` counts them.
    fn values_in(v: &Value) -> usize {
        1 + match v { Value::Array(a) => a.iter().map(values_in).sum(), Value::Object(m) => m.values().map(values_in).sum(), _ => 0 }
    }

    /// The parser counts values as it builds: 2 MiB of tiny entries is refused where the budget ends — far before the end
    /// of the input, so the tree is never built whole — and a realistic list passes.
    #[test]
    fn json_from_an_adapter_is_parsed_within_a_value_budget() {
        let (bytes, budget) = (2 << 20, 50_000);
        let flood = tiny_entries(bytes - 16);
        assert!(flood.len() <= bytes && flood.len() > bytes - 32);
        match bounded_json(flood.as_bytes(), budget) {
            Err(JsonRefusal::TooManyValues(max, at)) => {
                assert_eq!((max, at.line()), (budget, 1));
                // 50 000 values are 25 000 entries of 11 bytes: the parser stopped near byte 275 000 of 2 MiB
                assert!(at.column() < flood.len() / 4, "stopped at byte {} of {}", at.column(), flood.len());
            }
            other => panic!("{:?}", other.map(|v| v.as_array().map(Vec::len))),
        }
        assert!(matches!(bounded_json(flood.as_bytes(), JSON_NODES_MAX), Err(JsonRefusal::TooManyValues(..))), "380 000 values are over the general budget too");
        let list: Vec<Value> = (0..1000).map(realistic_session).collect();
        let text = serde_json::to_string(&list).unwrap();
        assert_eq!(bounded_json(text.as_bytes(), JSON_NODES_MAX).unwrap(), Value::Array(list), "a realistic list passes as it is");
        // the count: every value, every element, every member (through its value)
        assert_eq!(bounded_json(b"[1,2,3]", 4).unwrap(), serde_json::json!([1, 2, 3]));
        assert!(matches!(bounded_json(b"[1,2,3]", 3), Err(JsonRefusal::TooManyValues(3, _))));
        assert!(matches!(bounded_json(br#"{"a":{"b":1}}"#, 2), Err(JsonRefusal::TooManyValues(..))));
        assert_eq!(bounded_json(br#"{"a":{"b":1}}"#, 3).unwrap(), serde_json::json!({ "a": { "b": 1 } }));
        // still serde_json: its syntax, no trailing data, its nesting limit
        for bad in [&b"[1,"[..], b"[1] x", b"", b"{\"a\" 1}"] { assert!(matches!(bounded_json(bad, 100), Err(JsonRefusal::Invalid(_))), "{}", String::from_utf8_lossy(bad)); }
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(matches!(bounded_json(deep.as_bytes(), 1000), Err(JsonRefusal::Invalid(_))), "serde_json's nesting limit stays");
        let mixed = r#" {"s":"a\"bé","n":-3,"u":18446744073709551615,"f":1.5e3,"t":true,"z":null,"l":[[],{}],"dup":1,"dup":2} "#;
        assert_eq!(bounded_json(mixed.as_bytes(), 100).unwrap(), serde_json::from_str::<Value>(mixed).unwrap(), "values come out as serde_json makes them");
        assert!(bounded_json(flood.as_bytes(), budget).unwrap_err().to_string().starts_with("the JSON is over the limit of 50000 values"));
    }

    /// Every JSON answer of an adapter is parsed within a budget, whatever its bytes: the general one for any answer, the
    /// list ones — entry by entry — for the session and terminal lists and the search; an error body is parsed within
    /// the general one.
    #[tokio::test]
    async fn answers_of_an_adapter_are_parsed_within_their_value_budget() {
        let zeros = |n: usize| { let mut s = "[0".to_string(); s.push_str(&",0".repeat(n - 1)); s.push(']'); s };
        let (over, under) = (zeros(JSON_NODES_MAX + 10), zeros(JSON_NODES_MAX - 10));
        let many_ids = |n: usize, p: &str| serde_json::to_string(&(0..n).map(|i| serde_json::json!({ "id": format!("{p}{i}") })).collect::<Vec<_>>()).unwrap();
        let (ptys, sessions) = (many_ids(50_010, "p"), many_ids(50_010, "s"));
        assert!(over.len() < 1 << 20 && sessions.len() < 1 << 20);
        let hit = |i: usize| { let id = if i == 1 { "../x".to_string() } else { format!("s{i}") }; serde_json::json!({ "session": id, "hits": [{ "seq": 1, "snippet": "…" }] }) };
        let hits = serde_json::json!({ "sessions": (0..SEARCH_MAX + 10).map(hit).collect::<Vec<_>>(), "words": ["the deploy"] }).to_string();
        let (o, u, s2) = (over.clone(), under.clone(), sessions.clone());
        let words = format!(r#"{{"sessions":[],"words":{}}}"#, zeros(OTHER_NODES_MAX));
        let fake = axum::Router::new()
            .route("/over", axum::routing::get(move || { let o = o.clone(); async move { o } }))
            .route("/under", axum::routing::get(move || { let u = u.clone(); async move { u } }))
            .route("/v1/ptys", axum::routing::get(move || { let f = ptys.clone(); async move { f } }))
            .route("/v1/sessions", axum::routing::get(move || { let f = s2.clone(); async move { f } }))
            .route("/v1/search", axum::routing::get(move || { let h = hits.clone(); async move { h } }))
            .route("/search-flat", axum::routing::get(|| async { r#"[{"session":"../x"}]"# }))
            .route("/search-words", axum::routing::get(move || { let w = words.clone(); async move { w } }))
            .route("/err", axum::routing::get(move || { let o = over.clone(); async move { (axum::http::StatusCode::NOT_FOUND, o) } }))
            .route("/err-text", axum::routing::get(|| async { (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "error": "no such file" }))) }))
            .route("/padded", axum::routing::get(|| async { format!("[\"{}\"]", "x".repeat(3 << 20)) }))
            .route("/huge", axum::routing::get(|| async { format!("[\"{}\"]", "x".repeat(LIST_JSON_MAX)) }));
        let c = AgentdClient::with_addr(&serve(fake).await.to_string(), "t".into());
        let general = format!("agentd: the answer is over the limit of {JSON_NODES_MAX} JSON values");
        assert_eq!(c.get("/over").await.unwrap_err().to_string(), general);
        assert_eq!(c.post_slow_get("/over", 5).await.unwrap_err().to_string(), general);
        assert_eq!(c.get("/under").await.unwrap().as_array().map(Vec::len), Some(JSON_NODES_MAX - 10));
        // lists: the newest entries up to the count, never the whole answer refused
        assert_eq!(c.ptys("p").await.unwrap().map(|l| (l.len(), l[0]["id"].clone())), Some((PTYS_MAX, serde_json::json!("p49810"))));
        assert_eq!(c.sessions("p").await.unwrap().map(|l| (l.len(), l[0]["id"].clone(), l[SESSIONS_MAX - 1]["id"].clone())), Some((SESSIONS_MAX, serde_json::json!("s48010"), serde_json::json!("s50009"))));
        assert_eq!(c.get("/v1/sessions").await.unwrap().as_array().map(Vec::len), Some(50_010), "the same answer is not a list for the general budget");
        assert_eq!(c.get_list("/under", "p", "chats", &SESSION_IDS).await.unwrap(), Some(vec![]), "200 000 entries that are not objects: none kept");
        assert_eq!(c.get_list("/over", "p", "chats", &SESSION_IDS).await.unwrap(), Some(vec![]));
        assert_eq!(c.get_list("/padded", "p", "chats", &SESSION_IDS).await.unwrap(), Some(vec![]), "one entry of 3 MiB: dropped, the list stays");
        assert_eq!(c.get_list("/huge", "p", "chats", &SESSION_IDS).await.unwrap_err().to_string(), "agentd: the answer is over the limit of 8 MiB");
        assert_eq!(c.get("/padded").await.unwrap()[0].as_str().map(str::len), Some(3 << 20));
        // the search: at most 500 hits, none with an id that is not plain, the rest of the answer as it is
        let found = c.get_with_lists("/v1/search", "p", SEARCH_LISTS).await.unwrap();
        let s = found["sessions"].as_array().unwrap();
        assert_eq!((s.len(), s[0]["session"].as_str(), s[1]["session"].as_str(), found["words"].clone()), (SEARCH_MAX, Some("s0"), Some("s2"), serde_json::json!(["the deploy"])));
        assert_eq!(c.get_with_lists("/search-flat", "p", SEARCH_LISTS).await.unwrap_err().to_string(), "agentd: the answer is not of the right shape");
        assert_eq!(c.get_with_lists("/search-words", "p", SEARCH_LISTS).await.unwrap_err().to_string(), format!("agentd: the answer is over the limit of {OTHER_NODES_MAX} JSON values outside the lists"));
        // error bodies: the adapter's text, or none when the body is over the budget
        assert_eq!(c.raw_get("/err-text").await.unwrap_err().to_string(), "agentd: 404 — no such file");
        assert_eq!(c.raw_get("/err").await.unwrap_err().to_string(), "agentd: 404 — error");
        assert_eq!(c.get_list("/err-text", "p", "chats", &SESSION_IDS).await.unwrap_err().to_string(), "agentd: 404 — no such file");
    }

    /// A healthy workspace with many conversations keeps them: a realistic list of 2000 (about 50 values and 1.0–1.5 KiB
    /// each, about 3 MiB in all) is served whole, and of 2500 — agentd lists them oldest first — the newest 2000 are
    /// kept in their order: the ones the owner has just started are never the ones lost.
    #[test]
    fn a_healthy_list_of_2000_conversations_is_served_whole() {
        let one = realistic_session(7);
        let (values, bytes) = (values_in(&one), one.to_string().len());
        assert!((45..=55).contains(&values) && (1000..=1536).contains(&bytes), "{values} values, {bytes} bytes");
        let list: Vec<Value> = (0..SESSIONS_MAX).map(realistic_session).collect();
        let text = serde_json::to_string(&list).unwrap();
        assert!(text.len() > 2 << 20 && text.len() < LIST_JSON_MAX / 2, "{}", text.len());
        let t = take_entries(text.as_bytes(), &SESSION_IDS).unwrap();
        assert_eq!((t.too_big, t.bad_ids, t.over), (0, 0, 0));
        assert_eq!(t.kept, list, "a realistic list passes as it is");
        let more: Vec<Value> = (0..2500).map(realistic_session).collect();
        let t = take_entries(serde_json::to_string(&more).unwrap().as_bytes(), &SESSION_IDS).unwrap();
        assert_eq!((t.kept.len(), t.over, t.too_big, t.bad_ids), (SESSIONS_MAX, 500, 0, 0));
        assert_eq!(t.kept, more[500..].to_vec(), "conversations 500..2499, in their order");
        assert_eq!(t.values, SESSIONS_MAX * values, "the values the 2000 kept hold");
        // the same list as a list already parsed
        assert_eq!(plain_list("p", "chats", more.clone(), &SESSION_IDS), more[500..].to_vec());
    }

    /// 8 MiB of the cheapest entries: each is built and dropped as a newer one comes; the newest 2000 are kept, and what
    /// they hold — not what was built on the way — is all the list keeps.
    #[test]
    fn a_flood_of_tiny_entries_keeps_only_the_newest_within_the_count() {
        let flood = tiny_entries(LIST_JSON_MAX - 16);
        assert!(flood.len() <= LIST_JSON_MAX && flood.len() > LIST_JSON_MAX - 32);
        let n = flood.len() / 11;
        let t = take_entries(flood.as_bytes(), &SESSION_IDS).unwrap();
        assert_eq!((t.kept.len(), t.over, t.too_big), (SESSIONS_MAX, n - SESSIONS_MAX, 0));
        assert_eq!(t.values, SESSIONS_MAX * 2, "two values an entry, held by the 2000 kept only");
        let t = take_entries(flood.as_bytes(), &PTY_IDS).unwrap();
        assert_eq!((t.kept.len(), t.values), (PTYS_MAX, PTYS_MAX * 2));
        // entries of 199 values each stop at the values the kept ones may hold, not at the count: the oldest go
        let wide = serde_json::to_string(&(0..1500).map(|i| { let mut e = serde_json::Map::new(); e.insert("id".into(), format!("s{i}").into()); for k in 0..197 { e.insert(format!("k{k}"), 0.into()); } Value::Object(e) }).collect::<Vec<_>>()).unwrap();
        let t = take_entries(wide.as_bytes(), &SESSION_IDS).unwrap();
        let fit = LIST_NODES_MAX / 199;
        assert_eq!((t.kept.len(), t.over, t.values), (fit, 1500 - fit, fit * 199));
        assert_eq!((t.kept[0]["id"].as_str(), t.kept[fit - 1]["id"].as_str()), (Some(format!("s{}", 1500 - fit).as_str()), Some("s1499")));
        // a ranked list keeps its first entries, the rest is read past
        let hits = serde_json::to_string(&(0..1500).map(|i| { let mut e = serde_json::Map::new(); e.insert("session".into(), format!("s{i}").into()); for k in 0..197 { e.insert(format!("k{k}"), 0.into()); } Value::Object(e) }).collect::<Vec<_>>()).unwrap();
        let t = take_entries(hits.as_bytes(), &SEARCH_IDS).unwrap();
        assert_eq!((t.kept.len(), t.kept[0]["session"].as_str(), t.over), (SEARCH_MAX, Some("s0"), 1000));
    }

    /// One entry over its budget — 10 000 values, 100 KiB of text in a value or in a key, deep or flat — is read past and
    /// dropped; the entries around it stay.
    #[test]
    fn an_entry_over_its_budget_loses_only_itself() {
        let normal = |i: usize| serde_json::json!({ "id": format!("s{i}"), "title": "t" });
        let shapes: Vec<(&str, Value)> = vec![
            ("10 000 values", serde_json::json!({ "id": "big", "pad": vec![0; 10_000] })),
            ("100 KiB of text", serde_json::json!({ "id": "big", "pad": "x".repeat(100 << 10) })),
            ("100 KiB in a key", serde_json::json!({ "id": "big", "x".repeat(100 << 10): 1 })),
            ("deep", serde_json::json!({ "id": "big", "a": [[[[{ "b": vec!["y"; 300] }]]]] })),
            ("text first", serde_json::json!({ "a": "x".repeat(17 << 10), "id": "big" })),
        ];
        for (what, big) in shapes {
            let text = serde_json::to_string(&vec![normal(1), big, normal(2)]).unwrap();
            let t = take_entries(text.as_bytes(), &SESSION_IDS).unwrap();
            assert_eq!((t.kept.clone(), t.too_big), (vec![normal(1), normal(2)], 1), "{what}");
            assert!(t.values <= 3 + ENTRY_NODES_MAX + 3, "{what}: {} values built", t.values);
        }
        // the edges: 200 values pass, 201 do not; 16 KiB pass, a byte more does not
        let wide = |n: usize| { let mut e = serde_json::Map::new(); e.insert("id".into(), "w".into()); for k in 0..n - 2 { e.insert(format!("k{k}"), 0.into()); } Value::Object(e) };
        assert_eq!(values_in(&wide(ENTRY_NODES_MAX)), ENTRY_NODES_MAX);
        assert_eq!(take_entries(serde_json::to_string(&vec![wide(ENTRY_NODES_MAX)]).unwrap().as_bytes(), &SESSION_IDS).unwrap().kept.len(), 1);
        assert_eq!(take_entries(serde_json::to_string(&vec![wide(ENTRY_NODES_MAX + 1)]).unwrap().as_bytes(), &SESSION_IDS).unwrap().too_big, 1);
        // {"id":"w","p":"…"}: the object 1, "id" 3, "w" 2, "p" 2, the text 1 + its length
        let long = |n: usize| serde_json::json!([{ "id": "w", "p": "x".repeat(n) }]).to_string();
        assert_eq!(take_entries(long(ENTRY_BYTES_MAX - 9).as_bytes(), &SESSION_IDS).unwrap().kept.len(), 1);
        assert_eq!(take_entries(long(ENTRY_BYTES_MAX - 8).as_bytes(), &SESSION_IDS).unwrap().too_big, 1);
        // still serde_json underneath: what is not JSON after a dropped entry is not a list
        assert!(take_entries(format!(r#"[{{"id":"a","p":"{}"}},{{"id":"b"}}"#, "x".repeat(20 << 10)).as_bytes(), &SESSION_IDS).is_none());
    }

    /// A snapshot frame is taken in like the lists: its sessions and terminals entry by entry (the big one dropped, the
    /// counts kept, a flood read past), everything else within one small budget — over it the frame is dropped.
    #[test]
    fn a_snapshot_frame_is_taken_in_entry_by_entry() {
        let normal = |i: usize| serde_json::json!({ "id": format!("s{i}"), "tui": null });
        for big in [serde_json::json!({ "id": "big", "pad": vec![0; 10_000] }), serde_json::json!({ "id": "big", "pad": "x".repeat(100 << 10) })] {
            let snap = serde_json::json!({ "kind": "snapshot", "engines_v": 3, "sessions": [normal(1), big.clone(), normal(2)], "ptys": [{ "id": "p1" }, big, { "id": "p2" }] });
            let out: Value = serde_json::from_str(&event_frame("p", &snap.to_string()).unwrap()).unwrap();
            assert_eq!(out, serde_json::json!({ "kind": "snapshot", "engines_v": 3, "sessions": [normal(1), normal(2)], "ptys": [{ "id": "p1" }, { "id": "p2" }] }));
        }
        let healthy: Vec<Value> = (0..SESSIONS_MAX + 500).map(realistic_session).collect();
        let snap = serde_json::json!({ "kind": "snapshot", "engines_v": 1, "sessions": healthy, "ptys": (0..PTYS_MAX + 3).map(|i| serde_json::json!({ "id": format!("p{i}") })).collect::<Vec<_>>() }).to_string();
        assert!(snap.len() < EVENT_FRAME_MAX);
        let out: Value = serde_json::from_str(&event_frame("p", &snap).unwrap()).unwrap();
        let ids = |k: &str| out[k].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let (s, p) = (ids("sessions"), ids("ptys"));
        assert_eq!((s.len(), s[0].as_str(), s[SESSIONS_MAX - 1].as_str()), (SESSIONS_MAX, healthy[500]["id"].as_str().unwrap(), healthy[SESSIONS_MAX + 499]["id"].as_str().unwrap()), "the newest 2000");
        assert_eq!((p.len(), p[0].as_str(), p[PTYS_MAX - 1].as_str()), (PTYS_MAX, "p3", "p202"));
        assert_eq!(out["sessions"][5], healthy[505], "an entry comes out as it came");
        // 8 MiB of tiny entries in a frame: its newest 2000
        let flood = format!(r#"{{"kind":"snapshot","sessions":{},"ptys":[]}}"#, tiny_entries(EVENT_FRAME_MAX - 64));
        assert!(flood.len() <= EVENT_FRAME_MAX);
        let out: Value = serde_json::from_str(&event_frame("p", &flood).unwrap()).unwrap();
        assert_eq!(out["sessions"].as_array().map(Vec::len), Some(SESSIONS_MAX));
        // the members outside the lists share 2000 values: the kind, the array and 1998 zeros fit, one more drops the frame
        let others = |n: usize| format!(r#"{{"kind":"snapshot","sessions":[],"pad":[{}]}}"#, vec!["0"; n].join(","));
        assert!(event_frame("p", &others(OTHER_NODES_MAX - 2)).is_some());
        assert_eq!(event_frame("p", &others(OTHER_NODES_MAX - 1)), None);
        let padded = format!(r#"{{"kind":"ping","pad":"{}"}}"#, "x".repeat(EVENT_FRAME_MAX));
        assert_eq!(event_frame("p", &padded), None, "above 8 MiB");
        // a list key in any frame is taken in as a list
        assert_eq!(event_frame("p", r#"{"kind":"ping","sessions":[{"id":"../x"},{"id":"s1"}]}"#).as_deref(), Some(r#"{"kind":"ping","sessions":[{"id":"s1"}]}"#));
    }

    /// agentd puts every queued message whole into each entry of the session list and of a snapshot frame: a healthy
    /// conversation with a queued screenshot stays in both, its queue cut to a summary (`QUEUED_MAX`) — what is cut is
    /// neither built nor counted; the answer for one conversation keeps the queue whole.
    #[test]
    fn a_conversation_with_a_queued_image_stays_in_the_lists() {
        let b64 = "QUJD".repeat(1 << 18);
        assert_eq!(b64.len(), 1 << 20);
        let image = serde_json::json!([{ "type": "text", "text": "here is a screenshot" }, { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": b64 } }]);
        let mut conv = realistic_session(1);
        conv["queued"] = serde_json::json!([
            { "id": "q-image", "content": image, "ts": 1795000450123u64, "bot_event": { "type": "worker_done", "worker": "w" } },
            { "id": "q-long", "content": "é".repeat(1 << 19), "ts": 1795000450124u64, "from_bot": { "id": "b1", "name": "Owl" } },
            { "id": "q-short", "content": "and check as well", "ts": 1795000450125u64 },
            { "id": "q-empty", "content": [], "ts": 1795000450126u64 },
            { "id": "q-answer", "content": "The owner answered your question on item 3", "ts": 1795000450127u64, "qid": "ans:e1:8", "item_answer": { "n": 3, "ask": 7, "option": 1, "label": "US", "title": "Pick the region", "question": "EU or US?" } },
        ]);
        let want = serde_json::json!([
            { "id": "q-image", "content": [], "ts": 1795000450123u64, "cut": true },
            { "id": "q-long", "content": "é".repeat(QUEUED_TEXT_MAX), "ts": 1795000450124u64, "from_bot": { "id": "b1", "name": "Owl" }, "cut": true },
            { "id": "q-short", "content": "and check as well", "ts": 1795000450125u64 },
            { "id": "q-empty", "content": [], "ts": 1795000450126u64 },
            // the owner's answer to a bot's question keeps what a view shows of it
            { "id": "q-answer", "content": "The owner answered your question on item 3", "ts": 1795000450127u64, "qid": "ans:e1:8", "item_answer": { "n": 3, "ask": 7, "option": 1, "label": "US", "title": "Pick the region", "question": "EU or US?" } },
        ]);
        let mut summary = conv.clone();
        summary["queued"] = want.clone();
        let list = serde_json::to_string(&vec![realistic_session(0), conv.clone(), realistic_session(2)]).unwrap();
        assert!(list.len() > 2 << 20 && list.len() < LIST_JSON_MAX, "{}", list.len());
        let t = take_entries(list.as_bytes(), &SESSION_IDS).unwrap();
        assert_eq!((t.kept.len(), t.too_big, t.bad_ids), (3, 0, 0));
        assert_eq!(t.kept[1], summary, "the entry as it came, its queue as a summary");
        assert_eq!(t.values, t.kept.iter().map(values_in).sum::<usize>(), "only what is kept was built and counted");
        // the same conversation in a snapshot frame
        let snap = serde_json::json!({ "kind": "snapshot", "sessions": [realistic_session(0), conv.clone()], "ptys": [] }).to_string();
        let out: Value = serde_json::from_str(&event_frame("p", &snap).unwrap()).unwrap();
        assert_eq!(out["sessions"].as_array().map(Vec::len), Some(2));
        assert_eq!(out["sessions"][1], summary);
        // 500 queued messages: the first 50
        let mut many = realistic_session(3);
        many["queued"] = (0..500).map(|i| serde_json::json!({ "id": format!("q{i}"), "content": format!("message {i}"), "ts": i })).collect();
        let t = take_entries(serde_json::to_string(&vec![many.clone()]).unwrap().as_bytes(), &SESSION_IDS).unwrap();
        let q = t.kept[0]["queued"].as_array().unwrap();
        assert_eq!((q.len(), q[0].clone(), q[49]["id"].as_str()), (QUEUED_MAX, many["queued"][0].clone(), Some("q49")));
        // a queue over its own budget loses its tail, never the conversation
        let mut wide = realistic_session(4);
        wide["queued"] = (0..50).map(|i| { let mut m = serde_json::Map::new(); m.insert("id".into(), format!("q{i}").into()); for k in 0..30 { m.insert(format!("k{k}"), k.into()); } Value::Object(m) }).collect();
        let t = take_entries(serde_json::to_string(&vec![wide]).unwrap().as_bytes(), &SESSION_IDS).unwrap();
        let n = t.kept[0]["queued"].as_array().unwrap().len();
        assert!((1..QUEUED_MAX).contains(&n) && t.too_big == 0, "{n} messages kept");
        // the answer for one conversation is not a list: its queue stays whole
        assert_eq!(plain_one("p", "chats", conv.clone(), &SESSION_IDS).unwrap()["queued"], conv["queued"]);
    }

    /// Snapshots go at most once per `SNAPSHOT_EVERY`: one that comes sooner waits, a newer one takes its place, the
    /// waiting one goes once its time comes; through a long flood at most 10 a second go, and the newest goes last.
    #[test]
    fn snapshots_are_paced_and_the_newest_waits() {
        let t0 = tokio::time::Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut p = Paced::new(SNAPSHOT_EVERY);
        assert_eq!((p.offer(1, ms(0)), p.due()), (Some(1), None), "the first goes at once");
        assert_eq!(p.offer(2, ms(10)), None);
        assert_eq!(p.offer(3, ms(20)), None);
        assert_eq!(p.due(), Some(ms(100)));
        assert_eq!(p.take_due(ms(99)), None);
        assert_eq!(p.take_due(ms(100)), Some(3), "the newest of those that waited");
        assert_eq!(p.take_due(ms(500)), None, "nothing else waited");
        assert_eq!(p.offer(4, ms(150)), None, "50 ms after the last: waits");
        assert_eq!(p.offer(5, ms(250)), None, "time has come, but one waits: the newer takes its place and goes with the timer");
        assert_eq!(p.take_due(ms(250)), Some(5));
        assert_eq!(p.offer(6, ms(400)), Some(6), "a quiet stream is not delayed");
        // a flood: a frame every millisecond for 10 s, the timer looked at every millisecond
        let mut p = Paced::new(SNAPSHOT_EVERY);
        let mut sent: Vec<(u64, u64)> = Vec::new();
        for n in 0..10_000u64 {
            if let Some(f) = p.take_due(ms(n)) { sent.push((n, f)); }
            if let Some(f) = p.offer(n, ms(n)) { sent.push((n, f)); }
        }
        if let Some(d) = p.due() { let at = (d - t0).as_millis() as u64; sent.push((at, p.take_due(d).unwrap())); }
        assert!(sent.len() <= 101, "{} frames in 10 s", sent.len());
        assert!(sent.windows(2).all(|w| w[1].0 - w[0].0 >= 100 && w[1].1 > w[0].1), "100 ms apart, never an older one after a newer");
        assert_eq!(sent.last().unwrap().1, 9_999, "the newest goes last");
    }

    /// Only a small frame whose kind is not a snapshot passes unpaced.
    #[test]
    fn only_a_small_ping_is_not_paced() {
        assert!(unpaced(r#"{"kind":"ping"}"#));
        for paced in [r#"{"kind":"snapshot","sessions":[]}"#.to_string(), r#"{"sessions":[]}"#.into(), "not json".into(), r#"{"kind":7}"#.into(), r#"["ping"]"#.into(), format!(r#"{{"kind":"ping","pad":"{}"}}"#, "x".repeat(PING_FRAME_MAX))] {
            assert!(!unpaced(&paced), "{}", paced.chars().take(60).collect::<String>());
        }
    }

    /// The bubblewrap step, run by `sh` against a stand-in install in a temporary directory: when the binary is missing
    /// the script answers `pending` at once while the install runs on in the background, a second pass meanwhile starts
    /// no second install, and once it is done the next pass finds `ok`.
    #[test]
    fn bubblewrap_is_installed_in_the_background_once() {
        assert_eq!(bwrap_state("ok\n"), Bwrap::Ready);
        assert_eq!(bwrap_state(" pending "), Bwrap::Pending);
        for other in ["", "nosuid", "ok pending", "E: Unable to locate package"] { assert_eq!(bwrap_state(other), Bwrap::Missing, "{other}"); }
        let prod = bwrap_sh(BWRAP_BIN, BWRAP_LOCK, BWRAP_INSTALL);
        assert!(prod.contains("setsid flock -n /run/cloudos-bwrap-install.lock sh -c 'DEBIAN_FRONTEND=noninteractive apt-get install -y -q bubblewrap && chmod u+s /usr/bin/bwrap' </dev/null >/dev/null 2>&1 &"), "{prod}");
        let dir = tempfile::tempdir().unwrap();
        let (bin, lock, runs) = (dir.path().join("bwrap"), dir.path().join("install.lock"), dir.path().join("runs"));
        let install = format!("echo run >> {}; sleep 1.5; : > {bin}; chmod 0755 {bin}", runs.display(), bin = bin.display());
        let script = bwrap_sh(&bin.display().to_string(), &lock.display().to_string(), &install);
        let pass = || { let t = std::time::Instant::now(); let o = std::process::Command::new("sh").arg("-c").arg(&script).output().unwrap(); (String::from_utf8_lossy(&o.stdout).trim().to_string(), t.elapsed()) };
        let (out, took) = pass();
        assert_eq!(out, "pending");
        assert!(took < Duration::from_millis(1000), "the exec returns at once, not after the install: {took:?}");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(pass().0, "pending", "a second pass while the install runs");
        for _ in 0..100 { if bin.exists() && std::fs::metadata(&bin).map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o4000 != 0).unwrap_or(false) { break } std::thread::sleep(Duration::from_millis(50)); }
        assert_eq!(pass().0, "ok", "the install set the setuid bit itself");
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), "run\n", "one install, not two");
        // present without the bit: set here
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(pass().0, "ok");
    }

    /// One object of an adapter that names others: refused when an id it carries is not plain; a queued message whose id
    /// is not plain is dropped.
    #[test]
    fn one_object_of_an_adapter_is_checked_like_a_list_entry() {
        let s = plain_one("p", "chats", serde_json::json!({ "id": "s1", "tui": "p1", "queued": [{ "id": "q1" }, { "id": "../x" }] }), &SESSION_IDS).unwrap();
        assert_eq!(s["queued"], serde_json::json!([{ "id": "q1" }]));
        for bad in [serde_json::json!({ "id": "s1", "tui": "../../projects/victim?" }), serde_json::json!({ "id": "a/b" }), serde_json::json!({ "tui": "p1" }), Value::Null] {
            assert_eq!(plain_one("p", "chats", bad.clone(), &SESSION_IDS).unwrap_err().to_string(), "the adapter returned a bad id", "{bad}");
        }
        assert!(plain_one("p", "terminals", serde_json::json!({ "id": "p1", "session": "s1" }), &PTY_IDS).is_ok());
        assert!(plain_one("p", "terminals", serde_json::json!({ "id": "p1", "session": "x..y" }), &PTY_IDS).is_err());
    }

    /// At most three reads with a cap above 1 MiB run at once, from adapters and from Incus together: a fourth waits for
    /// a permit and is refused once its wait is over; reads with small caps go on meanwhile.
    #[tokio::test]
    async fn big_reads_from_workspaces_wait_for_one_of_three_permits() {
        let (release, open) = tokio::sync::watch::channel(false);
        let arrived = Arc::new(AtomicUsize::new(0));
        let a = arrived.clone();
        let fake = axum::Router::new()
            // the body comes only once the test lets it: a read in progress
            .route("/held", axum::routing::get(move || { let (a, mut open) = (a.clone(), open.clone()); async move {
                a.fetch_add(1, Ordering::SeqCst);
                let _ = tokio::time::timeout(Duration::from_secs(10), open.wait_for(|o| *o)).await;
                "held"
            } }))
            .route("/small", axum::routing::get(|| async { "small" }));
        let c = AgentdClient::with_addr(&serve(fake).await.to_string(), "t".into());
        // Incus on a unix socket: every file read is counted
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("incus.sock");
        let pulls = Arc::new(AtomicUsize::new(0));
        let p = pulls.clone();
        let l = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move { axum::serve(l, axum::Router::new().fallback(move || { let p = p.clone(); async move { p.fetch_add(1, Ordering::SeqCst); "file" } })).await.unwrap(); });
        let incus = crate::incus::Incus::new(sock);
        let held: Vec<_> = (0..3).map(|_| { let c = c.clone(); tokio::spawn(async move { c.raw_get("/held").await }) }).collect();
        // (another test's big read may hold a permit for a moment)
        for _ in 0..100 { if arrived.load(Ordering::SeqCst) == 3 { break } tokio::time::sleep(Duration::from_millis(50)).await; }
        assert_eq!(arrived.load(Ordering::SeqCst), 3);
        let fourth = { let c = c.clone(); tokio::spawn(async move { c.raw_get("/held").await }) };
        let pull = { let i = incus.clone(); tokio::spawn(async move { i.file_pull_max("ws", "/f", crate::incus::PULL_FILES_MAX).await }) };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!((arrived.load(Ordering::SeqCst), pulls.load(Ordering::SeqCst)), (3, 0), "the fourth big read reached neither the adapter nor Incus");
        assert_eq!(c.raw_get_capped("/small", BIG_READ_ABOVE).await.unwrap().2, "small");
        assert_eq!(incus.file_pull_max("ws", "/f", crate::incus::PULL_CONFIG_MAX).await.unwrap(), b"file");
        assert_eq!(pulls.load(Ordering::SeqCst), 1, "a small read is not held");
        let e = c.raw_get_within("/held", RAW_MAX, Duration::from_millis(200)).await.unwrap_err();
        assert_eq!(e.to_string(), "too many big reads from the workspaces, try again later");
        assert_eq!(axum::response::IntoResponse::into_response(crate::api::ApiError::from(e)).status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        release.send(true).unwrap();
        for h in held { assert_eq!(h.await.unwrap().unwrap().2, "held"); }
        assert_eq!(fourth.await.unwrap().unwrap().2, "held");
        assert_eq!(pull.await.unwrap().unwrap(), b"file");
        assert_eq!((arrived.load(Ordering::SeqCst), pulls.load(Ordering::SeqCst)), (4, 2));
    }

    /// An adapter that accepts the connection and never answers the upgrade does not hold the handler.
    #[tokio::test]
    async fn a_websocket_upgrade_that_is_never_answered_ends_by_itself() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { let (s, _) = l.accept().await.unwrap(); tokio::time::sleep(Duration::from_secs(5)).await; drop(s); });
        let c = AgentdClient::with_addr(&addr.to_string(), "t".into());
        let t0 = std::time::Instant::now();
        let r = tokio::time::timeout(Duration::from_secs(3), c.ws_connect_within("/v1/events", WS_EVENTS_MSG_MAX, Duration::from_millis(300))).await.expect("the upgrade must end by itself");
        let e = match r { Ok(_) => panic!("a silent adapter gave a WebSocket"), Err(e) => e.to_string() };
        assert_eq!(e, "agentd does not answer: the WebSocket did not open in 0.3 s");
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert_eq!(WS_HANDSHAKE_MAX, Duration::from_secs(10));
    }

    /// A socket the adapter refuses in words is refused in those words — not "agentd does not answer: HTTP error: 409
    /// Conflict".
    #[test]
    fn the_adapters_words_of_a_refused_socket() {
        use tokio_tungstenite::tungstenite::{http::Response, Error};
        let e = |body: Option<&str>| Error::Http(Box::new(Response::builder().status(409).body(body.map(|b| b.as_bytes().to_vec())).unwrap()));
        assert_eq!(said_by(&e(Some(r#"{"error":"the chat is open in a terminal"}"#))).unwrap(), "the chat is open in a terminal");
        for none in [Some("<html>"), Some(r#"{"error":""}"#), None] { assert_eq!(said_by(&e(none)), None); }
        assert_eq!(said_by(&Error::ConnectionClosed), None);
    }
}
