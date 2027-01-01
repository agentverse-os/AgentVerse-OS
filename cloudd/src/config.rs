//! `cloudd` configuration: everything from environment variables or the file `/etc/cloudos/cloudd.env`.
//! Secrets (the Coder token, the Komodo key) — only via env/a file with mode 0600; they never get into
//! the repository.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    /// The file these variables are read from (`env_file_path`); `cloudd ws-net keep` writes into it (`wstrial.rs`).
    pub env_file: PathBuf,
    /// Manifest repository: `projects/<name>/project.yaml`, `store/<app>/manifest.yaml` (+ compose next to
    /// it).
    pub repo_dir: PathBuf,
    /// Core state (tank/core): SQLite, the age key, rendered gate Caddyfiles.
    pub state_dir: PathBuf,
    /// API/Desktop TCP addresses. Loopback only by default: host tools use it, the edge comes through the unix socket in
    /// `edge_run_dir`.
    pub listen: Vec<String>,
    /// Directory shared with the edge container (bind-mounted at the same path): the core's and the "Agents" service's
    /// sockets and Caddy's admin socket. Created once and never recreated — a recreated directory leaves the container
    /// with the old empty one.
    pub edge_run_dir: PathBuf,
    /// Addresses on the docker bridge that an edge container WITHOUT the socket directory still needs (containers created
    /// before there was one): the core listens there only while such a container is running.
    pub edge_bridge_listen: String,
    pub edge_agents_bridge_listen: String,
    /// Entry Point host name (`box.netbird.cloud` / `<box>.<tailnet>.ts.net`).
    pub edge_host: String,
    /// Admin API edge-Caddy (`http://127.0.0.1:2019`).
    pub caddy_admin: String,
    /// Coder port behind the edge (`route: port`) and the internal Coder
    /// URL for the API.
    pub coder_url: String,
    pub coder_port: u16,
    /// Port of "Agents" as a separate app behind the edge (`route: port`): its own origin for the PWA install.
    pub agents_port: u16,
    /// Coder Postgres container for the backup dump.
    pub coder_pg_container: String,
    pub coder_token: String,
    pub coder_template: String,
    pub coder_org: String,
    /// Komodo (App Runtime v1).
    pub komodo_url: String,
    pub komodo_key: String,
    pub komodo_secret: String,
    pub komodo_server: String,
    /// Runtime sockets.
    pub incus_socket: PathBuf,
    pub docker_socket: PathBuf,
    /// Base of the project subnets: `10.77.<n>.0/24`, where n is
    /// assigned by cloudd.
    pub project_subnet_base: String,
    /// App data (tank/apps/<app>) and the Periphery root (where Komodo writes stacks).
    pub apps_data_dir: PathBuf,
    /// Incus pool and the default workspace
    /// image.
    pub incus_pool: String,
    pub workspace_image: String,
    /// First ports for `route: port` apps.
    pub app_port_range: (u16, u16),
    /// The edge Caddy container (cloudd joins it to app networks for path/port routes). Additional Entry Point names/IPs (e.g. the
    /// server's NetBird IP for devices without MagicDNS); the edge_host IPv4 is added automatically.
    pub edge_alt_hosts: Vec<String>,
    pub edge_container: String,
    /// Upstreams from inside the edge container for one without the socket directory: cloudd on the host and Coder
    /// in coder-net. With the directory mounted the edge dials the sockets instead (`Config::edge_upstreams`).
    pub edge_cloudd_upstream: String,
    /// The "Agents" service (cloudos-agents) on the host — the /agents/*
    /// route on the edge.
    pub edge_agents_upstream: String,
    /// Set explicitly in the env file: the operator's upstreams are used as given, whatever the edge mounts.
    pub edge_upstreams_pinned: bool,
    pub edge_coder_upstream: String,
    /// Caddy's internal CA (NetBird) instead of a certificate from
    /// tailscaled/ACME.
    pub tls_internal: bool,
    /// Coder (and Komodo) administrator from bootstrap: shown in Desktop as the Coder sign-in data.
    pub admin_email: String,
    pub admin_password: Option<String>,
    /// Whether the loopback listeners ask every `/api/` caller for the install key (`CLOUDD_LOOPBACK_KEY`).
    pub loopback_key: LoopbackKey,
    /// The workspace network rules (`CLOUDD_WS_NET`); None — not set, the installation's default applies
    /// (`wsnet::WsNetState::load`).
    pub ws_net: Option<WsNetMode>,
    /// Whether the edge serves the control panel only with evidence that it is closed to the workspace networks
    /// (`CLOUDD_PANEL_GUARD`, `panelguard.rs`).
    pub panel_guard: PanelGuard,
    /// The panel login's mode set in the env file (`CLOUDD_PANEL_LOGIN`, `login.rs`); None — not set (or an unknown word):
    /// the mode is the one kept in the store, which the owner changes without a restart.
    pub panel_login: Option<PanelLogin>,
}

/// Whether the control panel asks who is there (`login.rs`): `enforce` lets through only a request with a session of
/// an enrolled device (or the install key), `report` lets everything through and counts what it would have refused,
/// `off` does not look — whoever reaches the panel is the owner, as before the login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelLogin {
    Enforce,
    Report,
    Off,
}

impl PanelLogin {
    /// One of the three words, in any case; anything else is None.
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() { "enforce" => Some(Self::Enforce), "report" => Some(Self::Report), "off" => Some(Self::Off), _ => None }
    }
    /// The override set in `CLOUDD_PANEL_LOGIN`; None when it is not set. An unknown word is None as well — not set: the
    /// mode kept in the store applies (`serve` says so in the log). A typo must neither open a panel the owner closed nor
    /// close one nobody can log in to.
    pub fn from_env() -> Option<Self> {
        env("CLOUDD_PANEL_LOGIN").and_then(|v| Self::parse(&v))
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Enforce => "enforce", Self::Report => "report", Self::Off => "off" }
    }
}

/// What the core does when it cannot show that the control panel is closed to the workspace networks (`panelguard.rs`):
/// `enforce` closes the panel until it can, `report` probes and tells but never closes it, `off` does not look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelGuard {
    Enforce,
    Report,
    Off,
}

impl PanelGuard {
    /// One of the three words, in any case; anything else is None.
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() { "enforce" => Some(Self::Enforce), "report" => Some(Self::Report), "off" => Some(Self::Off), _ => None }
    }
    /// The mode in force for the value of `CLOUDD_PANEL_GUARD` (None — not set). Unset is `report`, and so is an unknown
    /// word: a typo must not lock the owner out of the panel, nor stop the probe.
    pub fn effective(v: Option<&str>) -> Self {
        v.filter(|v| !v.trim().is_empty()).map(|v| Self::parse(v).unwrap_or(Self::Report)).unwrap_or(Self::Report)
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Enforce => "enforce", Self::Report => "report", Self::Off => "off" }
    }
}

/// What the core does with the traffic that leaves a project's bridge and a gate's way out (`wsnet.rs`): `enforce`
/// rejects what is not allowed, `report` lets it through and counts it, `off` keeps no rules at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WsNetMode {
    Enforce,
    Report,
    Off,
}

impl WsNetMode {
    /// One of the three words, in any case; anything else is None.
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() { "enforce" => Some(Self::Enforce), "report" => Some(Self::Report), "off" => Some(Self::Off), _ => None }
    }
    /// The mode set in `CLOUDD_WS_NET`; None when it is not set. An unknown word counts as `report`: a typo must neither
    /// cut the workspaces off nor drop the rules and the count.
    pub fn from_env() -> Option<Self> {
        env("CLOUDD_WS_NET").map(|v| Self::parse(&v).unwrap_or(Self::Report))
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Enforce => "enforce", Self::Report => "report", Self::Off => "off" }
    }
}

/// What the core's loopback listeners do with an `/api/` request that does not show the install key: `enforce` refuses
/// it, `report` serves it and counts it, `off` does not look. The unix socket of the edge and the docker bridge of an
/// old edge are not asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopbackKey {
    Enforce,
    Report,
    Off,
}

impl LoopbackKey {
    /// One of the three words, in any case; anything else is None.
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() { "enforce" => Some(Self::Enforce), "report" => Some(Self::Report), "off" => Some(Self::Off), _ => None }
    }
    /// The mode set in `CLOUDD_LOOPBACK_KEY` (the env file is in the environment once `Config::load` has run); None when
    /// it is not set. An unknown word counts as `report`: a typo must neither lock the host's services out nor silence
    /// the count.
    pub fn from_env() -> Option<Self> {
        env("CLOUDD_LOOPBACK_KEY").map(|v| Self::parse(&v).unwrap_or(Self::Report))
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Enforce => "enforce", Self::Report => "report", Self::Off => "off" }
    }
}

/// Core variables file (`CLOUDD_ENV_FILE`, default /etc/cloudos/cloudd.env) — edited by the first-run wizard.
pub fn env_file_path() -> PathBuf {
    env("CLOUDD_ENV_FILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/etc/cloudos/cloudd.env"))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}
fn env_or(name: &str, default: &str) -> String {
    env(name).unwrap_or_else(|| default.to_string())
}

impl Config {
    /// Reads `/etc/cloudos/cloudd.env` (if present, KEY=VALUE format) into the environment, then builds
    /// the Config.
    pub fn load() -> Result<Self> {
        let env_file = env_file_path();
        if env_file.exists() {
            load_env_file(&env_file)?;
        }
        let coder_url = env_or("CLOUDD_CODER_URL", "http://127.0.0.1:7080");
        Ok(Self {
            env_file,
            repo_dir: PathBuf::from(env_or("CLOUDD_REPO_DIR", "/var/lib/cloudos/repo")),
            state_dir: PathBuf::from(env_or("CLOUDD_STATE_DIR", "/var/lib/cloudos")),
            listen: env_or("CLOUDD_LISTEN", "127.0.0.1:7100").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            edge_run_dir: PathBuf::from(env_or("CLOUDD_EDGE_RUN_DIR", "/run/cloudos-edge")),
            edge_bridge_listen: env_or("CLOUDD_EDGE_BRIDGE_LISTEN", "172.17.0.1:7100"),
            edge_agents_bridge_listen: env_or("CLOUDD_EDGE_AGENTS_BRIDGE_LISTEN", "172.17.0.1:7300"),
            edge_host: env("CLOUDD_EDGE_HOST").context(said!("CLOUDD_EDGE_HOST is not set (the host name of the Entry Point)"))?,
            caddy_admin: env_or("CLOUDD_CADDY_ADMIN", "http://127.0.0.1:2019"),
            coder_url,
            coder_port: env_or("CLOUDD_CODER_PORT", "8444").parse().context("CLOUDD_CODER_PORT")?,
            agents_port: env_or("CLOUDD_AGENTS_PORT", "8445").parse().context("CLOUDD_AGENTS_PORT")?,
            coder_pg_container: env_or("CLOUDD_CODER_PG_CONTAINER", "01-coder-incus-postgres-1"),
            coder_token: env_or("CLOUDD_CODER_TOKEN", ""),
            coder_template: env_or("CLOUDD_CODER_TEMPLATE", "cloudos-incus"),
            coder_org: env_or("CLOUDD_CODER_ORG", "coder"),
            komodo_url: env_or("CLOUDD_KOMODO_URL", "http://127.0.0.1:9120"),
            komodo_key: env_or("CLOUDD_KOMODO_KEY", ""),
            komodo_secret: env_or("CLOUDD_KOMODO_SECRET", ""),
            komodo_server: env_or("CLOUDD_KOMODO_SERVER", "Local"),
            incus_socket: PathBuf::from(env_or("CLOUDD_INCUS_SOCKET", "/var/lib/incus/unix.socket")),
            docker_socket: PathBuf::from(env_or("CLOUDD_DOCKER_SOCKET", "/var/run/docker.sock")),
            project_subnet_base: env_or("CLOUDD_PROJECT_SUBNET_BASE", "10.77"),
            apps_data_dir: PathBuf::from(env_or("CLOUDD_APPS_DATA_DIR", "/srv/apps")),
            incus_pool: env_or("CLOUDD_INCUS_POOL", "default"),
            workspace_image: env_or("CLOUDD_WORKSPACE_IMAGE", "images:ubuntu/24.04/cloud"),
            app_port_range: (
                env_or("CLOUDD_APP_PORT_MIN", "8450").parse().context("CLOUDD_APP_PORT_MIN")?,
                env_or("CLOUDD_APP_PORT_MAX", "8499").parse().context("CLOUDD_APP_PORT_MAX")?,
            ),
            edge_alt_hosts: env_or("CLOUDD_EDGE_ALT_HOSTS", "").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            edge_container: env_or("CLOUDD_EDGE_CONTAINER", "cloudos-edge"),
            edge_cloudd_upstream: env_or("CLOUDD_EDGE_CLOUDD_UPSTREAM", "host.docker.internal:7100"),
            edge_agents_upstream: env_or("CLOUDD_EDGE_AGENTS_UPSTREAM", "host.docker.internal:7300"),
            edge_upstreams_pinned: env("CLOUDD_EDGE_CLOUDD_UPSTREAM").is_some() || env("CLOUDD_EDGE_AGENTS_UPSTREAM").is_some(),
            edge_coder_upstream: env_or("CLOUDD_EDGE_CODER_UPSTREAM", "coder:7080"),
            tls_internal: env_or("CLOUDD_TLS_INTERNAL", "true") == "true",
            admin_email: env_or("CLOUDOS_ADMIN_EMAIL", "admin@cloudos.local"),
            admin_password: std::env::var("CLOUDOS_ADMIN_PASSWORD").ok().filter(|s| !s.is_empty()),
            // report until every caller on the host shows the key; a fresh installation writes enforce into the env file
            loopback_key: LoopbackKey::from_env().unwrap_or(LoopbackKey::Report),
            ws_net: WsNetMode::from_env(),
            // report until the owner turns it on; a fresh installation writes enforce into the env file
            panel_guard: PanelGuard::effective(env("CLOUDD_PANEL_GUARD").as_deref()),
            panel_login: PanelLogin::from_env(),
        })
    }

    /// Socket paths in the directory shared with the edge.
    pub fn cloudd_sock(&self) -> PathBuf { self.edge_run_dir.join("cloudd.sock") }
    pub fn agents_sock(&self) -> PathBuf { self.edge_run_dir.join("agents.sock") }
    pub fn caddy_admin_sock(&self) -> PathBuf { self.edge_run_dir.join("admin.sock") }
    /// What the edge dials and where its admin API listens: the sockets when the container mounts the directory, the docker
    /// bridge and TCP otherwise. Returns (cloudd upstream, agents upstream, admin listen).
    pub fn edge_upstreams(&self, sockets: bool) -> (String, String, String) {
        if !sockets { return (self.edge_cloudd_upstream.clone(), self.edge_agents_upstream.clone(), "0.0.0.0:2019".into()) }
        let unix = |p: PathBuf| format!("unix/{}", p.display());
        let (c, a) = if self.edge_upstreams_pinned { (self.edge_cloudd_upstream.clone(), self.edge_agents_upstream.clone()) } else { (unix(self.cloudd_sock()), unix(self.agents_sock())) };
        (c, a, unix(self.caddy_admin_sock()))
    }

    pub fn db_path(&self) -> PathBuf {
        self.state_dir.join("cloudd.db")
    }
    pub fn age_key_path(&self) -> PathBuf {
        self.state_dir.join("age.key")
    }
    /// The key the services of this host show to the core's internal routes (a file only root reads).
    pub fn internal_token_path(&self) -> PathBuf {
        self.state_dir.join("internal.token")
    }
    pub fn gates_dir(&self) -> PathBuf {
        self.state_dir.join("gates")
    }
    pub fn projects_dir(&self) -> PathBuf {
        self.repo_dir.join("projects")
    }
    pub fn store_dir(&self) -> PathBuf {
        self.repo_dir.join("store")
    }
    /// Public Coder URL behind the edge.
    pub fn coder_public_url(&self) -> String {
        format!("https://{}:{}", self.edge_host, self.coder_port)
    }
    /// Address of "Agents" as a separate app (its own origin).
    pub fn agents_public_url(&self) -> String {
        format!("https://{}:{}/agents/", self.edge_host, self.agents_port)
    }
}

#[cfg(test)]
mod tests {
    use super::PanelGuard;

    #[test]
    fn the_panel_guard_is_one_of_three_words_and_report_when_unset_or_unknown() {
        for (v, m) in [("enforce", PanelGuard::Enforce), (" Report ", PanelGuard::Report), ("OFF", PanelGuard::Off)] {
            assert_eq!(PanelGuard::parse(v), Some(m), "{v:?}");
            assert_eq!(PanelGuard::effective(Some(v)), m);
            assert_eq!(PanelGuard::parse(m.as_str()), Some(m));
        }
        assert_eq!(PanelGuard::parse("enforced"), None);
        // a typo must not close the panel, nor switch the probe off
        for v in [None, Some(""), Some("  "), Some("enforced"), Some("of"), Some("1")] { assert_eq!(PanelGuard::effective(v), PanelGuard::Report, "{v:?}"); }
    }

    /// The panel login's override: one of three words; an unknown one is "not set" (the store's mode applies), never a mode.
    #[test]
    fn the_panel_login_override_is_one_of_three_words_and_unset_when_unknown() {
        use super::PanelLogin;
        for (v, m) in [("enforce", PanelLogin::Enforce), (" Report ", PanelLogin::Report), ("OFF", PanelLogin::Off)] {
            assert_eq!(PanelLogin::parse(v), Some(m), "{v:?}");
            assert_eq!(PanelLogin::parse(m.as_str()), Some(m));
        }
        for v in ["", " ", "enforced", "on", "1", "true"] { assert_eq!(PanelLogin::parse(v), None, "{v:?}"); }
    }

    /// A key given twice takes its later value, as systemd's `EnvironmentFile` does; the environment the process already has
    /// (what systemd put there) still wins over the file.
    #[test]
    fn the_later_line_of_the_env_file_wins() {
        let text = "# the installer\nCLOUDD_PANEL_GUARD=enforce\nCLOUDD_EDGE_HOST=box.example\n\n# appended by hand\nCLOUDD_PANEL_GUARD = \"report\"\n";
        assert_eq!(super::env_file_values(text), vec![("CLOUDD_PANEL_GUARD".to_string(), "report".to_string()), ("CLOUDD_EDGE_HOST".to_string(), "box.example".to_string())]);
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("cloudd.env");
        std::fs::write(&f, "CLOUDD_TEST_R8_LATER=first\nCLOUDD_TEST_R8_LATER=second\nCLOUDD_TEST_R8_SET=file\n").unwrap();
        std::env::remove_var("CLOUDD_TEST_R8_LATER");
        std::env::set_var("CLOUDD_TEST_R8_SET", "environment");
        super::load_env_file(&f).unwrap();
        assert_eq!((std::env::var("CLOUDD_TEST_R8_LATER").unwrap(), std::env::var("CLOUDD_TEST_R8_SET").unwrap()), ("second".to_string(), "environment".to_string()));
    }
}

fn load_env_file(path: &Path) -> Result<()> {
    let text = std::fs::read_to_string(path).with_context(|| said!("reading {}", path.display()))?;
    for (k, v) in env_file_values(&text) {
        if std::env::var_os(&k).is_none() {
            std::env::set_var(k, v);
        }
    }
    Ok(())
}

/// KEY=VALUE pairs of an env file, a key given twice taking its later value — as systemd's `EnvironmentFile` does. With
/// the first one kept, a line appended by hand would give the service one value and every `sudo cloudd …` another.
pub(crate) fn env_file_values(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let (k, v) = (k.trim().to_string(), v.trim().trim_matches('"').trim_matches('\'').to_string());
            match out.iter_mut().find(|(x, _)| *x == k) {
                Some(kv) => kv.1 = v,
                None => out.push((k, v)),
            }
        }
    }
    out
}
