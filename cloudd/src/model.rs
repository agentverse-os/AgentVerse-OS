//! Contracts (architecture section 2): `project.yaml`, the app manifest, the core state.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

// ---------- project.yaml (2.7) ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ProjectSpec {
    #[serde(default = "one")]
    pub schema: u32,
    pub project: String,
    #[serde(default)]
    pub workspace: WorkspaceSpec,
    #[serde(default)]
    pub agents: Vec<String>,
    /// Capability names; a capability resolves to the installed app that `provides` it and becomes the route
    /// `http://<capability>.gate` on the project gate.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Owner's note: what this project is and what happens in it — so there is a human mark besides a name like
    /// `alpha`. The core does not interpret it; up to 2000 characters, an empty one on apply becomes absence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Service project (the `scratch` workspace of quick chats): served like the others, but shown in the project
    /// list (`GET /api/projects`) only with `?all=1` — Desktop and the "Workplaces" tree do not see it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// What the workspace may reach past the core's network rules: the owner's exceptions.
    #[serde(default, skip_serializing_if = "NetSpec::is_empty")]
    pub net: NetSpec,
}

/// The network settings of a project (`net:` in project.yaml).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct NetSpec {
    /// "This project may reach that": accepted before the refusals of the tailnet and the private ranges. A published
    /// port of the host is judged before them and the host itself is not behind the bridge, so an exception never opens
    /// either. At most 16 (`wsnet::normalize_exceptions`, `wsnet::exception_conflict`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<NetException>,
}

impl NetSpec {
    pub fn is_empty(&self) -> bool { self.exceptions.is_empty() }
}

/// One exception: an IPv4 address or network (at most /16 wide), a port or any port, and the owner's note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NetException {
    pub to: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceSpec {
    #[serde(default = "default_runtime")]
    pub runtime: Runtime,
    #[serde(default = "default_cpu")]
    pub cpu: u32,
    /// In GiB; YAML allows `8GiB`/`8`.
    #[serde(default = "default_memory", deserialize_with = "de_gib", serialize_with = "ser_gib")]
    pub memory: u32,
    #[serde(default = "default_home", deserialize_with = "de_gib", serialize_with = "ser_gib")]
    pub home: u32,
    #[serde(default)]
    pub image: Option<String>,
}

impl Default for WorkspaceSpec {
    fn default() -> Self {
        Self { runtime: default_runtime(), cpu: default_cpu(), memory: default_memory(), home: default_home(), image: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Runtime {
    Incus,
    IncusNesting,
    IncusVm,
}
impl Runtime {
    pub fn as_param(&self) -> &'static str {
        match self {
            Runtime::Incus => "incus",
            Runtime::IncusNesting => "incus-nesting",
            Runtime::IncusVm => "incus-vm",
        }
    }
}

fn one() -> u32 { 1 }
fn default_runtime() -> Runtime { Runtime::IncusNesting }
fn default_cpu() -> u32 { 2 }
fn default_memory() -> u32 { 4 }
fn default_home() -> u32 { 50 }

fn de_gib<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V { N(u32), S(String) }
    match V::deserialize(d)? {
        V::N(n) => Ok(n),
        V::S(s) => {
            let t = s.trim().trim_end_matches("GiB").trim_end_matches("Gi").trim_end_matches('G').trim();
            t.parse().map_err(|_| serde::de::Error::custom(t!("expected a number of GiB, got {s:?}")))
        }
    }
}
fn ser_gib<S: serde::Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format!("{v}GiB"))
}

// ---------- app manifest (2.6) ----------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppManifest {
    #[serde(default = "one")]
    pub schema: u32,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Manifest text translations by the Desktop UI language (keys en/ru/uk/es): `i18n.<lang>.description` is shown,
    /// without a translation — `description`. Empty for imported manifests: their descriptions are English, from upstream.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub i18n: std::collections::BTreeMap<String, I18nText>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: AppKind,
    /// Compose path relative to the manifest directory (empty for `type:
    /// external`).
    #[serde(default)]
    pub compose: String,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub route: RouteSpec,
    #[serde(default)]
    pub auth: Option<String>,
    /// Environment variables generated by the core → secret store → the
    /// stack `.env`.
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, EnvSpec>,
    /// What to snapshot and back up (`tank/apps/<name>`); the core creates the
    /// `APP_DATA_DIR` directory.
    #[serde(default)]
    pub data: Vec<String>,
    /// Healthcheck URL inside the app network (`http://<service>:<port>/path`).
    #[serde(default)]
    pub health: Option<String>,
    /// Where routes lead: the service and port inside `<app>-net` (for the edge
    /// and the gate).
    #[serde(default)]
    pub endpoint: Endpoint,
    #[serde(default)]
    pub hooks: Hooks,
    /// External capability provider (`type: external`): a service outside this server. The project gate proxies
    /// `http://<cap>.gate` to the address from the `url_env` setting and inserts the key from `key_env`; hooks work as for a
    /// regular provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<ExternalSpec>,
    /// `manual` (hand-written) | `runtipi` (importer); the importer leaves
    /// manual alone.
    #[serde(default = "manual")]
    pub origin: String,
    /// Upstream catalog metadata: source, author, version, categories.
    #[serde(default)]
    pub upstream: Option<serde_json::Value>,
    /// App settings from the catalog (form_fields) — for the UI; the values live in
    /// `env`.
    #[serde(default)]
    pub settings: Vec<serde_json::Value>,
    /// Mounts the host's docker.sock — show a warning (the platform trust level).
    #[serde(default)]
    pub host_docker_socket: bool,
    #[serde(default)]
    pub notes: Vec<String>,
    /// Screenshots from the catalog (URLs); shown in the app card.
    #[serde(default)]
    pub gallery: Vec<String>,
    /// Long description (markdown) — the path to a file next to the manifest
    /// (`./description.md`).
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Sign-in data (the "Access" section in Desktop): what the core knows about the app's login
    /// and password.
    #[serde(default)]
    pub login: LoginSpec,
    /// Curated "Recommended" list (store/recommended.yaml): the place on the shelf and the reason. Mixed in when the manifest
    /// is read.
    #[serde(default)]
    pub recommended: Option<Recommended>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Recommended {
    pub rank: u32,
    pub reason: String,
    /// Reason translations by UI language (`i18n.<lang>.reason`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub i18n: std::collections::BTreeMap<String, I18nText>,
}

/// Translatable texts of the manifest and the "Recommended" list in
/// one language.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct I18nText {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// … of every other text of the manifest (`label`, `hint`, `login.note`, `notes`): the English text — its translation.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub texts: std::collections::BTreeMap<String, String>,
}

fn manual() -> String { "manual".into() }

/// How to sign in to the app. `user`/`password` — a variable name from `env` (the value is taken from the secret store or
/// settings) or a literal. Filled by the importer (see `importer::derive_login`), refined by a `login.yaml` file next to
/// the manifest.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct LoginSpec {
    #[serde(default)]
    pub mode: LoginMode,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    /// Sign-in page path relative to the app URL.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum LoginMode {
    /// The core knows the login and password: generated at install or set in the
    /// settings.
    Generated,
    /// Default password from the app image (a literal) — change after the first sign-in.
    Default,
    /// Sign-in is set up in the app itself (first-run wizard) or there is none — the catalog cannot tell
    /// them apart.
    #[default]
    App,
    /// No sign-in: access is limited by the Cloud
    /// OS network.
    None,
    /// Sign-in through an external service
    /// (OAuth etc.).
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AppKind {
    #[default]
    App,
    System,
    /// External capability provider: a service outside this server, the core starts nothing (see
    /// `AppManifest::external`).
    External,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Endpoint {
    pub service: String,
    pub port: u16,
}

/// External provider: the names of the manifest settings with the address (`https://host[:port]`, no path) and the key; the
/// reachability check path.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExternalSpec {
    pub url_env: String,
    #[serde(default)]
    pub key_env: Option<String>,
    /// Check path at install and in the card (default `/`): any HTTP answer — "available", a connection error — no.
    #[serde(default)]
    pub check_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RouteSpec {
    pub mode: RouteMode,
    /// For `path`: the `/apps/<name>/` prefix; for `port`: the desired port (otherwise the core assigns one); for
    /// `host` — the subdomain.
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub open: OpenMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum RouteMode {
    /// Under `/apps/<name>/` of the panel's own address. Not served and refused at install and update
    /// (`service::refuse_path_route`); kept so that a stored manifest still parses.
    Path,
    #[default]
    Port,
    Host,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum OpenMode {
    #[default]
    Iframe,
    Newtab,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum EnvSpec {
    Literal(String),
    Generate { generate: GenerateKind },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum GenerateKind {
    /// 32 hex characters (16 bytes)
    Token,
    /// 24 characters [A-Za-z0-9] without
    /// look-alikes
    Password,
    /// 64 hex characters (32 bytes) — Garage rpc_secret and the
    /// like
    Hex64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Hooks {
    #[serde(default)]
    pub on_grant: Option<String>,
    #[serde(default)]
    pub on_revoke: Option<String>,
}

// ---------- state (what the core created)
// ----------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProjectState {
    pub name: String,
    /// Third octet of the project subnet:
    /// `10.77.<n>.0/24`.
    pub subnet_index: u8,
    pub coder_workspace_id: Option<uuid::Uuid>,
    pub spec: ProjectSpec,
    pub created_at: String,
}

impl ProjectState {
    pub fn incus_network(&self) -> String { format!("net-{}", self.name) }
    pub fn macvlan_network(&self) -> String { format!("mv-net-{}", self.name) }
    pub fn gate_name(&self) -> String { format!("gate-{}", self.name) }
    pub fn subnet(&self, base: &str) -> String { format!("{base}.{}.0/24", self.subnet_index) }
    pub fn gateway(&self, base: &str) -> String { format!("{base}.{}.1", self.subnet_index) }
    pub fn gate_ip(&self, base: &str) -> String { format!("{base}.{}.250", self.subnet_index) }
    pub fn gate_ip_range(&self, base: &str) -> String { format!("{base}.{}.240/28", self.subnet_index) }
}

/// Workspace dev server preview: a port inside the workspace published as an edge port route.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preview {
    pub project: String,
    /// Dev server port inside the workspace
    pub port: u16,
    /// Edge port from the app range (`route: port`)
    pub edge_port: u16,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppState {
    pub name: String,
    pub manifest: AppManifest,
    /// Assigned port for `route: port`.
    pub port: Option<u16>,
    pub komodo_stack_id: Option<String>,
    pub installed_at: String,
}

impl AppState {
    pub fn network(&self) -> String { format!("{}-net", self.name) }
    pub fn stack_name(&self) -> String { self.name.clone() }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Grant {
    pub project: String,
    pub capability: String,
    pub app: String,
    pub granted_at: String,
}

/// App link: the consumer is joined to the provider network and gets its address (and the keys from hooks)
/// in env.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppLink {
    pub consumer: String,
    pub provider: String,
    pub created_at: String,
}

// ---------- summaries for API/Desktop
// ----------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProjectView {
    pub name: String,
    /// `workspace` (an Incus workspace of the project) or `host` (an owner's server).
    #[serde(default = "kind_workspace")]
    pub kind: String,
    pub spec: ProjectSpec,
    pub network: String,
    pub subnet: String,
    pub gate: ComponentHealth,
    pub workspace: Option<WorkspaceView>,
    pub grants: Vec<Grant>,
    pub missing_capabilities: Vec<String>,
    /// Env contract variable names per capability (the values are secrets, not exposed).
    #[serde(default)]
    pub grant_env: std::collections::BTreeMap<String, Vec<String>>,
    /// Capabilities that can be granted (there is an installed
    /// provider).
    #[serde(default)]
    pub available_capabilities: Vec<String>,
    /// Installed providers per capability — to choose whom to grant through.
    #[serde(default)]
    pub providers: std::collections::BTreeMap<String, Vec<String>>,
    /// Agent sessions in the workspace (a core cache, refreshed by polling agentd every 10 s); None — the
    /// workspace is not running.
    #[serde(default)]
    pub agents: Option<AgentsSummary>,
    /// The workspace network: mode, counters, reachable published ports, exceptions; None for an owner's server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<ProjectNetView>,
}

/// What the core's network rules refused (`enforce`) or would refuse (`report`), by kind: the number of different
/// (source, address, port) triples tried, each counted at most once an hour, up to the bound of the project's own set (the
/// table's 65535 shared out evenly among the projects) — not packets or connections. Counted in the mode in force: a
/// change of the rules carries them on — but any replacement of the table (a new address of a provider, a Docker network
/// appearing or going, Tailscale's routes changing, a gate's address changing, a preview, a grant, an exception, a
/// project) empties the sets, so a triple may be counted once more then; a change of mode starts them again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NetCounts {
    /// To the tailnet: `100.64.0.0/10` and the subnet routes of Tailscale's table.
    pub tailnet: u64,
    /// To the private and link-local ranges: the local network, the Docker networks, other projects' bridges.
    pub private: u64,
    /// To a published port of the host that is not the project's own (Komodo, the panel, other projects' apps).
    pub port: u64,
    /// From the project's gate to anything but its providers (and the resolvers Docker has it ask).
    pub gate: u64,
    /// From a source address that is not the bridge's own (a forged one), or over IPv6, which the workspaces do not have;
    /// on the egress bridge — from an address that is no gate's.
    #[serde(default)]
    pub spoof: u64,
    /// The counts of this project together reached the size of its set: "not less than N: the set is full, the count
    /// is incomplete" — triples beyond it were not counted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full: bool,
}

/// The workspace network for `/api/status`: the mode, where it came from, the counters of all projects and the last pass.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct WsNetView {
    /// `enforce | report | off` — what the kernel is to have (`off` under `CLOUDD_FIREWALL=off`).
    pub mode: String,
    /// `CLOUDD_WS_NET`, `trial` (`cloudd ws-net <mode> --for`), `CLOUDD_FIREWALL` (set to `off`: the table is taken away), or
    /// `install`: the installation's own
    /// default — `enforce` when it started without a database, `off` when it already had one (an update adds no rule;
    /// the owner turns `report` on, then `enforce`).
    pub set_by: String,
    pub counts: NetCounts,
    /// The same by project (only those with a count); `-` — an address on the egress bridge that is no gate's, or a
    /// project bridge the core does not know.
    #[serde(default)]
    pub by_project: std::collections::BTreeMap<String, NetCounts>,
    /// When the rules were last checked; None — not yet.
    #[serde(default)]
    pub checked_at: Option<String>,
    /// Why the last pass did not finish (the rules may be partly in place); None — it did.
    #[serde(default)]
    pub error: Option<String>,
    /// What the last pass could not do in full, or should be known: a provider's address unknown, no resolver for the
    /// gates, Docker silent, a project without a bridge, a dropped exception, a Tailscale exit node in use.
    #[serde(default)]
    pub notes: Vec<String>,
    /// What the kernel holds when it differs from what is configured: no table, a table of another mode or version, a
    /// table that could not be read. None — it holds what it should.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
    /// Since when the mode holds (RFC 3339); None — longer than the core has written it down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The mode is only tried: it goes back by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<WsNetTrial>,
}

/// A trial of a mode of the workspace network (`cloudd ws-net <mode> --for <time>`): until when (RFC 3339), and the mode
/// that holds then.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct WsNetTrial {
    pub until: String,
    pub then: String,
}

/// The workspace network of one project.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct ProjectNetView {
    pub mode: String,
    pub counts: NetCounts,
    /// The host's published ports this workspace may reach: Coder, its apps (the providers of its grants), its previews.
    pub ports: Vec<u16>,
    pub exceptions: Vec<NetException>,
    /// The last pass did not finish (shared by all projects).
    #[serde(default)]
    pub error: Option<String>,
    /// The mode is only tried (`WsNetView::trial`): until when (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_until: Option<String>,
}

/// An owner's server with agentd outside the workspaces. The token is in the secrets (`host:<name>` /
/// `agentd_token`), the one-time install code in kv `hosts.code.<code>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HostState {
    pub name: String,
    /// Owner's note (what this server is).
    #[serde(default)]
    pub note: String,
    /// Address the core dials (tailnet IP or name) and agentd port; empty until the installer registers.
    #[serde(default)]
    pub addr: String,
    #[serde(default = "agentd_port")]
    pub port: u16,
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
    pub agentd_version: String,
    /// `new` (not registered) | `online` | `offline`.
    #[serde(default)]
    pub status: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    /// Last probe error (shown in the card while offline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// The LLM provider address as seen from this server, when it differs from the one in the provider's settings (another
    /// route to the same proxy); empty — the provider's own address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_url: Option<String>,
    /// Where agentd on the server reads its env file (`--env-file`, reported by /health); the core writes there.
    #[serde(default)]
    pub env_file: String,
    /// Switched off by the owner: agentd was told to stop, the core neither probes nor uses the server until it is switched
    /// on again (and agentd is started on the server).
    #[serde(default)]
    pub disabled: bool,
}
fn agentd_port() -> u16 { 7200 }
fn kind_workspace() -> String { "workspace".into() }

impl HostState {
    pub fn online(&self) -> bool { self.status == "online" && !self.disabled }
    /// `addr:port` for the agentd client.
    pub fn dial(&self) -> String { if self.addr.contains(':') && !self.addr.starts_with('[') && self.addr.matches(':').count() > 1 { format!("[{}]:{}", self.addr, self.port) } else { format!("{}:{}", self.addr, self.port) } }
}

/// The server in the API: the record plus what the core knows about the install.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HostView {
    #[serde(flatten)]
    pub state: HostState,
    /// The agentd version embedded in this core — the server is "behind" when its version differs.
    pub core_agentd_version: String,
    /// The llm capability granted to the server (through the external provider).
    pub llm: Option<String>,
    /// Install command — only in the answer to the creation or to a re-issued code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
    /// What the owner runs on the server to stop and wipe agentd after removal (the core cannot do it remotely).
    pub uninstall: String,
}

/// Summary of agent sessions of one workspace (agents.rs).
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct AgentsSummary {
    pub total: usize,
    pub working: usize,
    pub waiting: usize,
    pub sessions: Vec<AgentSessionBrief>,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AgentSessionBrief {
    pub id: String,
    pub title: String,
    pub agent: String,
    pub status: String,
    pub alive: bool,
    pub pending: usize,
    pub last_text: Option<String>,
    pub cost_usd: f64,
    /// Session account (id) and limit hit — for auto-switching
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_hit: Option<serde_json::Value>,
    /// A bot's conversation or worker (its record's `bot` tag, the workspace's word): the request a limit cut waits at the head
    /// of its queue, and the bot repeats it itself (failover.rs `move_note`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
    /// The owner's choice of another engine waits in the chat (`engine_next` of its record): the pool does not move it meanwhile
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leaving: bool,
    /// A restart of the adapter has cut its last turn (`cut_by` of its record): it stands at rest, and no answer comes
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// How many answers the chat has had (`answers.n` of its record): a turn the owner stopped is none of them. None — an adapter of before
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<u64>,
}

/// LLM expense ledger row: one `result` of an agent session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageRow {
    pub project: String,
    pub session: String,
    pub seq: u64,
    pub ts: u64,
    pub agent: String,
    pub model: Option<String>,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_create: u64,
    pub cost_usd: f64,
    pub duration_ms: Option<u64>,
    pub num_turns: Option<u64>,
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageTotals {
    pub cost_usd: f64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_create: u64,
    pub turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageBucket {
    pub key: String,
    #[serde(flatten)]
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSummary {
    pub since_ts: u64,
    pub total: UsageTotals,
    pub by_project: Vec<UsageBucket>,
    pub by_model: Vec<UsageBucket>,
    pub by_day: Vec<UsageBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceView {
    pub id: uuid::Uuid,
    pub name: String,
    /// `running | stopped | starting | stopping | pending | failed | deleting | deleted | unknown`
    pub status: String,
    pub agent_status: Option<String>,
    pub instance: Option<String>,
    pub ip: Option<String>,
    pub apps: Vec<WorkspaceApp>,
    pub url: String,
    /// Memory of the running workspace as the pressure watch sees it; None — not running or an owner's server
    #[serde(default)]
    pub memory: Option<crate::pressure::MemoryView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceApp {
    pub slug: String,
    pub display_name: String,
    pub url: String,
    pub health: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppView {
    pub name: String,
    pub manifest: AppManifest,
    pub installed: bool,
    pub port: Option<u16>,
    /// Public URL through the edge (if installed).
    pub url: Option<String>,
    pub state: Option<String>,
    pub granted_to: Vec<String>,
    /// Current values of the configurable env (secret types are masked).
    #[serde(default)]
    pub settings_values: std::collections::BTreeMap<String, String>,
    /// Links: which apps it is connected to (providers) and who is connected to it (consumers).
    #[serde(default)]
    pub links_to: Vec<String>,
    #[serde(default)]
    pub links_from: Vec<String>,
    /// In the shared app network (name
    /// `<app>.apps`).
    #[serde(default)]
    pub shared_net: bool,
    /// Address inside Cloud OS: `http://<endpoint.service>:<port>` — for linked apps and the shared network.
    #[serde(default)]
    pub internal_url: Option<String>,
    /// Variables the app gets from links (secrets masked).
    #[serde(default)]
    pub link_env: std::collections::BTreeMap<String, String>,
    /// There is a user note (encrypted as a secret; the text comes with a separate
    /// request).
    #[serde(default)]
    pub has_note: bool,
    /// What the effective compose (catalog + override + links) asks from the host beyond an ordinary container
    /// (hostaccess.rs); [] when nothing.
    #[serde(default)]
    pub host_access: Vec<crate::hostaccess::Item>,
    /// Keys the owner accepted for this app.
    #[serde(default)]
    pub host_access_accepted: Vec<String>,
    /// The acceptance was recorded by the core itself for an app installed before the check existed.
    #[serde(default)]
    pub host_access_legacy: bool,
    /// How the app reaches Docker (dockerview_svc.rs): `read` through its own view of the core, `full` with the raw
    /// socket; null — it asks for no Docker access.
    #[serde(default)]
    pub docker_access: Option<crate::dockerview_svc::DockerAccess>,
    /// The app is installed and its catalog entry cannot be read or is gone: the card shows the manifest stored at its
    /// install, the owner can still change what it may access and remove it; install, redeploy and update wait for the
    /// catalog. Absent from older cores.
    #[serde(default)]
    pub catalog_broken: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ComponentHealth {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SystemStatus {
    pub edge_host: String,
    /// Additional Entry Point addresses (IPs for devices without
    /// MagicDNS).
    #[serde(default)]
    pub edge_alt_hosts: Vec<String>,
    pub coder_url: String,
    /// Address of "Agents" as a separate app — its own origin for the PWA install
    #[serde(default)]
    pub agents_url: String,
    /// Coder admin login and whether the core has its password (reveal —
    /// /api/system/credentials/coder/reveal).
    #[serde(default)]
    pub coder_user: String,
    #[serde(default)]
    pub coder_password_set: bool,
    pub components: Vec<ComponentHealth>,
    pub version: String,
    /// Build identifier (CLOUDD_BUILD at build time; dev).
    #[serde(default)]
    pub build: String,
    /// The first-run wizard is done (kv setup.done).
    #[serde(default)]
    pub setup_done: bool,
    /// Per the last channel check: there is a system update; how many apps can be updated from the catalog.
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub app_updates: u32,
    /// The install key on the core's loopback port: its mode and the requests that came without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loopback_key: Option<LoopbackKeyView>,
    /// The workspace network rules: the mode, where it came from (`off` by default on an installation that had a
    /// database before this version) and what was refused in all projects — different (source, address, port) triples,
    /// each at most once an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws_net: Option<WsNetView>,
    /// What is open on the host (`GET /api/system/exposure`): findings of the levels that need the owner. Absent when the
    /// check could not run (Docker down or slow).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<crate::exposure::ExposureCounts>,
}

/// `{ mode, keyless }`: `enforce | report | off` and how many `/api/` requests on the loopback port came without the
/// install key since the core started (refused under `enforce`, served under `report`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct LoopbackKeyView {
    pub mode: String,
    pub keyless: u64,
}
