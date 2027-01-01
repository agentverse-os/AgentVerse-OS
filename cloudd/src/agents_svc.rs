//! The "Agents" service (cloudos-agents) on the host: a separate backend and web app on its own port (7300) and the
//! `/agents/` route behind the edge. The binary is embedded into cloudd (build.rs), and the core itself installs it
//! into `/usr/local/bin`, places the systemd unit and restarts it on change — the same scheme as agentd in workspaces:
//! one update package updates both the core and the service. Without systemd (development) — a quiet skip.
use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

static BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cloudos-agents"));
pub static UNIT: &str = include_str!("../../bootstrap/systemd/cloudos-agents.service");
pub const BIN_PATH: &str = "/usr/local/bin/cloudos-agents";
pub const UNIT_PATH: &str = "/etc/systemd/system/cloudos-agents.service";
pub const SERVICE: &str = "cloudos-agents";

async fn sc(args: &[&str]) -> Result<std::process::Output> { crate::setup::run("systemctl", args, Duration::from_secs(60)).await }

/// The unit for this host: the socket the edge dials, — only for an edge container created without the shared socket
/// directory — the docker bridge address as a second listener, and the core's own loopback key mode when the core has
/// one set: the service asks for the key on its loopback port the same way.
pub fn render_unit(sock: &Path, bridge: Option<&str>, loopback_key: Option<crate::config::LoopbackKey>) -> String {
    let mut u = UNIT.replace("AGENTS_SOCKET=/run/cloudos-edge/agents.sock", &format!("AGENTS_SOCKET={}", sock.display()));
    if let Some(b) = bridge.filter(|b| !b.is_empty()) { u = u.replace("AGENTS_LISTEN=127.0.0.1:7300", &format!("AGENTS_LISTEN=127.0.0.1:7300,{b}")); }
    if let Some(m) = loopback_key { u = u.replace("Environment=CLOUDD_URL=http://127.0.0.1:7100\n", &format!("Environment=CLOUDD_URL=http://127.0.0.1:7100\nEnvironment=AGENTS_LOOPBACK_KEY={}\n", m.as_str())); }
    u
}

/// Install or update the service on the host. Returns what changed.
pub async fn ensure_installed(sock: &Path, bridge: Option<&str>) -> Result<Vec<&'static str>> {
    let unit = render_unit(sock, bridge, crate::config::LoopbackKey::from_env());
    let mut changed = Vec::new();
    if BIN.is_empty() {
        tracing::warn!("cloudos-agents is not built into cloudd — the service “Agents” is not installed");
        return Ok(changed);
    }
    if !Path::new("/run/systemd/system").exists() {
        tracing::debug!("there is no systemd — the installation of cloudos-agents is skipped");
        return Ok(changed);
    }
    if std::fs::read(BIN_PATH).ok().as_deref() != Some(BIN) {
        let tmp = format!("{BIN_PATH}.new");
        std::fs::write(&tmp, BIN).with_context(|| said!("writing {tmp}"))?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&tmp, BIN_PATH).with_context(|| said!("replacing {BIN_PATH}"))?;
        changed.push("binary");
    }
    if std::fs::read_to_string(UNIT_PATH).ok().as_deref() != Some(unit.as_str()) {
        std::fs::write(UNIT_PATH, &unit).with_context(|| said!("writing {UNIT_PATH}"))?;
        changed.push("unit");
    }
    if changed.contains(&"unit") { sc(&["daemon-reload"]).await.context("daemon-reload")?; }
    let active = sc(&["is-active", "--quiet", SERVICE]).await.map(|o| o.status.success()).unwrap_or(false);
    if !active {
        let out = sc(&["enable", "--now", SERVICE]).await.context("enable --now")?;
        if !out.status.success() { anyhow::bail!("systemctl enable --now {SERVICE}: {}", String::from_utf8_lossy(&out.stderr).trim()); }
        changed.push("started");
    } else if !changed.is_empty() {
        let out = sc(&["restart", SERVICE]).await.context("restart")?;
        if !out.status.success() { anyhow::bail!("systemctl restart {SERVICE}: {}", String::from_utf8_lossy(&out.stderr).trim()); }
        changed.push("restarted");
    }
    if !changed.is_empty() { tracing::info!("cloudos-agents: {}", changed.join(", ")); }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unit_runs_the_installed_binary() {
        assert!(UNIT.contains(&format!("ExecStart={BIN_PATH}")), "the unit must start the binary of BIN_PATH");
        assert!(UNIT.contains("After=network-online.target cloudd.service"), "the service starts after the core");
    }

    #[test]
    fn unit_listens_on_the_bridge_only_for_an_old_edge() {
        let sock = Path::new("/run/cloudos-edge/agents.sock");
        let new = render_unit(sock, None, None);
        assert!(new.contains("Environment=AGENTS_LISTEN=127.0.0.1:7300\n") && new.contains("Environment=AGENTS_SOCKET=/run/cloudos-edge/agents.sock\n"), "{new}");
        assert!(!new.contains("172.17.0.1"), "without an old edge the Docker bridge is not listened on: {new}");
        let old = render_unit(sock, Some("172.17.0.1:7300"), None);
        assert!(old.contains("Environment=AGENTS_LISTEN=127.0.0.1:7300,172.17.0.1:7300\n") && old.contains("AGENTS_SOCKET=/run/cloudos-edge/agents.sock"), "{old}");
        assert!(render_unit(Path::new("/srv/edge-run/agents.sock"), None, None).contains("Environment=AGENTS_SOCKET=/srv/edge-run/agents.sock\n"));
    }

    /// The core's loopback key mode goes to the service as it is set; unset — no line, and the service keeps its own
    /// default.
    #[test]
    fn unit_carries_the_loopback_key_mode_of_the_core() {
        use crate::config::LoopbackKey;
        let sock = Path::new("/run/cloudos-edge/agents.sock");
        assert!(!render_unit(sock, None, None).contains("AGENTS_LOOPBACK_KEY"));
        for m in [LoopbackKey::Enforce, LoopbackKey::Report, LoopbackKey::Off] {
            let u = render_unit(sock, Some("172.17.0.1:7300"), Some(m));
            assert_eq!(u.matches("AGENTS_LOOPBACK_KEY").count(), 1, "{u}");
            assert!(u.contains(&format!("Environment=CLOUDD_URL=http://127.0.0.1:7100\nEnvironment=AGENTS_LOOPBACK_KEY={}\n", m.as_str())), "{u}");
        }
        // a word other than the three reaches the service as report, never as itself
        assert_eq!(LoopbackKey::parse(" Enforce "), Some(LoopbackKey::Enforce));
        assert_eq!(LoopbackKey::parse("enforced"), None);
        assert_eq!(LoopbackKey::parse("off\nExecStartPre=/bin/sh"), None);
    }

    /// The "Agents" service runs under a memory ceiling; the core does not: restic and docker compose are its children
    /// in its cgroup, and a ceiling there would kill a large backup.
    #[test]
    fn units_have_memory_ceilings() {
        let u = render_unit(Path::new("/run/cloudos-edge/agents.sock"), None, Some(crate::config::LoopbackKey::Enforce));
        assert!(u.lines().any(|l| l == "MemoryMax=1G"), "{u}");
        let core = include_str!("../../bootstrap/systemd/cloudd.service");
        assert!(!core.lines().any(|l| l.trim_start().starts_with("MemoryMax") || l.trim_start().starts_with("MemoryHigh")), "{core}");
    }

    /// The core may hold many connections at once — what bounds a stranger's stalled bodies: its unit raises the descriptor
    /// limit. It reaches a new installation through the installer; an existing one keeps its unit until it is replaced by hand
    /// (`update.sh` replaces only the binary). The service's unit is left as it is.
    #[test]
    fn the_core_unit_raises_its_descriptor_limit() {
        let core = include_str!("../../bootstrap/systemd/cloudd.service");
        assert_eq!(core.lines().filter(|l| *l == "LimitNOFILE=65536").count(), 1, "{core}");
        assert!(!UNIT.contains("LimitNOFILE"), "{UNIT}");
    }
}
