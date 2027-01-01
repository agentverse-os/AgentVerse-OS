//! Exposure report: the core tells the owner what is open on the host, instead of somebody finding it by a manual check. A
//! read-only look at a live server found four things nobody had been told about:
//!
//! * the installer's web panel (Komodo core, :9120) published on every address of the host — and the installer's agent
//!   (Komodo Periphery) holds the full Docker socket, so between the network and root on the host there was only Komodo's
//!   login;
//! * two holders of the real Docker socket: Periphery (expected: it installs the apps) and the shared read-only proxy of the
//!   Store (`bootstrap/docker-proxy`, legacy);
//! * passwords of the platform in the environment of its containers — whoever can read `inspect` reads them;
//! * the shared proxy running with apps attached to its network: it serves the environment and the files of every container
//!   on the host to any of them.
//!
//! Besides Docker, the core's own records: the apps whose running stack is still set up for the shared proxy
//! (`docker_access.legacy_proxy`), and the apps whose host access the core accepted itself when they were installed before
//! the passport (`host_access_legacy`); also an app installed with `route.mode: path`, which the edge no longer serves.
//!
//! `findings` is pure: plain facts in, findings out, tested against those facts. The facts come from
//! `Service::exposure_report`: one list call (ports, bind mounts, compose labels, networks) and an inspect of the platform
//! containers only, for the names of their environment variables. Names only: `EnvName` cannot carry a value, and
//! `Container` has no field that could (a test pins both). The whole report is reused for a minute — `GET /api/status`
//! asks for its counts on every poll of Desktop.
//!
//! Not reported: the ports of a container in the host network. Docker publishes nothing for it, and which of the host's
//! listeners belong to it cannot be told reliably from here; the passport shows `host_network` for Store apps.

use crate::model::AppKind;
use crate::service::Service;
use anyhow::{Context, Result};
use bollard::models::{ContainerInspectResponse, ContainerSummary, MountPointTypeEnum};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use utoipa::ToSchema;

/// How bad a finding is. The order is the order of the report: danger first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Equals control of the host or reading everything on it.
    Danger,
    /// Reaches beyond what the platform intends.
    Warn,
    /// Shown so that the owner knows; expected or harmless on its own.
    Info,
}

/// What was found. Within a level the report follows this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The panel guard's probe opened the control panel from a network of a workspace's kind (`panelguard.rs`).
    PanelReachable,
    /// The firewall rules that close the control panel to the workspaces are not confirmed in place, and the probe did not
    /// find it closed either.
    PanelUnconfirmed,
    /// The panel guard's probe cannot tell whether the control panel is closed to the workspaces.
    PanelProbeUnknown,
    /// The installer (Komodo) publishes its panel — or its agent's port — on an address other than loopback.
    InstallerPanelOpen,
    /// The control panel has no login (`login.rs` mode `off`): whoever reaches it over the network is its owner.
    PanelLoginOff,
    /// The control panel's login only watches (`report`): it lets everyone in and counts who it would have refused.
    PanelLoginReport,
    /// The core's loopback listener serves its API without the install key (`CLOUDD_LOOPBACK_KEY` is not `enforce`): any
    /// process of the host — a container in the host network among them — drives the core from 127.0.0.1.
    CoreApiOpen,
    /// A container bind-mounts the real Docker socket (or a directory it lies in).
    SocketHolder,
    /// A container other than the edge and the installer publishes a port on an address other than loopback.
    PortPublished,
    /// The shared read-only proxy of the Store runs; who is still attached to its network.
    LegacyDockerProxy,
    /// A platform container keeps secrets in its environment (their names).
    SecretsInEnv,
    /// What an app installed before the host-access passport has from the host was accepted by the core itself, not by the
    /// owner (`legacy`).
    HostAccessLegacy,
    /// An app installed with `route.mode: path`: the edge no longer serves it.
    PathAppNotServed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Finding {
    pub code: Code,
    pub level: Level,
    /// The container it is about.
    pub subject: String,
    /// Foreign text: addresses with ports, host paths, variable names, container names. None — nothing to add.
    pub detail: Option<String>,
    /// One plain sentence for the owner, in their language: what is open and what it means.
    pub text: String,
}

/// `GET /api/system/exposure`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ExposureReport {
    /// When the facts were gathered (RFC 3339, UTC).
    pub checked_at: String,
    pub findings: Vec<Finding>,
}

/// `SystemStatus.exposure`: how many findings of the two levels that need the owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExposureCounts {
    pub danger: u32,
    pub warn: u32,
}

pub fn counts(findings: &[Finding]) -> ExposureCounts {
    let n = |l: Level| findings.iter().filter(|f| f.level == l).count() as u32;
    ExposureCounts { danger: n(Level::Danger), warn: n(Level::Warn) }
}

// ---------------------------------------------------------------------------------------------------------------------
// Facts

/// What the report knows about one running container. Made by `from_summary` (and `env_names` for a platform container)
/// and nothing else. There is deliberately no field for a value of the environment, of a label or of the command line:
/// the report must never be a way to read what it warns about. A test pins the field set.
#[derive(Debug, Clone, Default)]
pub struct Container {
    pub name: String,
    pub image: String,
    /// Compose project and service (labels `com.docker.compose.project` / `.service`).
    pub project: Option<String>,
    pub service: Option<String>,
    /// Ports published on the host; those Docker only lists as exposed are not here.
    pub ports: Vec<Published>,
    /// Host sources of the bind mounts.
    pub binds: Vec<String>,
    /// Names of the docker networks it is attached to, sorted.
    pub networks: Vec<String>,
    /// Names of its environment variables, sorted — gathered for platform containers only.
    pub env: Vec<EnvName>,
}

/// A published port: the host address as Docker lists it (empty — every address), the host port, the protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub host_ip: String,
    pub port: u16,
    pub proto: String,
}

/// The name of an environment variable — never its value. The only way to make one is `from_entry`: it takes the whole
/// `NAME=value` entry as Docker gives it and keeps what stands before the first `=`. Of the value it keeps two yes/no:
/// whether it is a URL with a password in it (`postgres://user:pw@db/…`, how Coder and FerretDB get their database) — so
/// that such a variable is reported by its name like any other secret — and whether it holds no secret whatever the name
/// says: nothing at all, or the place of a file (`file:/config/keys/periphery.key`, how the installer's images name their
/// key). The fields are private: no code outside this module can put a value into one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnvName {
    name: String,
    url_with_password: bool,
    holds_no_secret: bool,
}

impl EnvName {
    pub fn from_entry(entry: &str) -> Self {
        let (name, value) = entry.split_once('=').unwrap_or((entry, ""));
        Self { name: name.to_string(), url_with_password: url_with_password(value), holds_no_secret: value.is_empty() || file_pointer(value) }
    }
    pub fn name(&self) -> &str { &self.name }
    /// A secret by its name (`secret_name`), unless the value holds none, or by the shape of its value.
    pub fn secret(&self) -> bool { self.url_with_password || (!self.holds_no_secret && secret_name(&self.name)) }
}

/// `file:/an/absolute/path` and nothing else — where a secret lies, not the secret (`PERIPHERY_PRIVATE_KEY` as the
/// installer's image sets it). The path is letters, digits, `.`, `_`, `-` and `/` only: a `?`, `#`, `:`, `=` or `&` after
/// it could carry the secret itself (a database address `file:/data/app.db?_auth_pass=…`). Anything else under a secret's
/// name is taken for the secret: the report then names a variable that holds none, never the other way round.
fn file_pointer(v: &str) -> bool {
    v.strip_prefix("file:").is_some_and(|p| p.starts_with('/') && p.len() > 1 && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-')))
}

/// `scheme://user:password@…` — a password in the user part of a URL. A doubtful case counts as one: the report then names
/// a variable that holds no password, never the other way round.
fn url_with_password(v: &str) -> bool {
    let Some((_, rest)) = v.trim().split_once("://") else { return false };
    let head = rest.split(['?', '#']).next().unwrap_or("");
    let Some((userinfo, _)) = head.rsplit_once('@') else { return false };
    userinfo.split_once(':').is_some_and(|(_, pw)| !pw.is_empty())
}

/// Whether a variable's name says it holds a secret. Word by word (split at `_`, `-`, `.`), so that `TOKENIZER` or `MONKEY`
/// are no secrets:
/// * a word ending in PASSWORD, PASSWD, SECRET, TOKEN, PASSKEY, PASSPHRASE, APIKEY, PRIVATEKEY (or their plural), or the
///   word PASS or PWD;
/// * the last word KEY or KEYS, unless the one before it is PUBLIC (`KOMODO_PERIPHERY_PUBLIC_KEY`);
/// * not when the last word names where the secret lies or a property of it, not the secret itself: `*_FILE` (`KEY_FILE`,
///   `KOMODO_JWT_SECRET_FILE` — a path), `*_PATH`, `*_DIR`, `*_LIFETIME`, `*_TTL`, `*_LENGTH`, `*_ENABLED`, `*_URL` (a URL with a
///   password in it is told by its value, see `EnvName`).
pub fn secret_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    let words: Vec<&str> = up.split(['_', '-', '.']).filter(|w| !w.is_empty()).collect();
    let Some(last) = words.last() else { return false };
    const NOT_THE_SECRET: [&str; 20] = ["FILE", "FILES", "PATH", "DIR", "LIFETIME", "TTL", "EXPIRY", "EXPIRES", "EXPIRATION", "TIMEOUT", "LENGTH", "LEN", "ENABLED", "ENABLE", "DISABLED", "DISABLE", "TYPE", "MODE", "URL", "AUTH"];
    if NOT_THE_SECRET.contains(last) { return false }
    const SECRET_WORDS: [&str; 8] = ["PASSWORD", "PASSWD", "SECRET", "TOKEN", "PASSKEY", "PASSPHRASE", "APIKEY", "PRIVATEKEY"];
    let secret_word = |w: &str| matches!(w, "PASS" | "PWD") || SECRET_WORDS.iter().any(|s| w.ends_with(s) || w.strip_suffix('S').is_some_and(|x| x.ends_with(s)));
    if words.iter().any(|w| secret_word(w)) { return true }
    matches!(*last, "KEY" | "KEYS") && (words.len() == 1 || words[words.len() - 2] != "PUBLIC")
}

const PROJECT_LABEL: &str = "com.docker.compose.project";
const SERVICE_LABEL: &str = "com.docker.compose.service";

/// The facts of one container from the list call (`GET /containers/json`): name, image, compose project and service, the
/// published ports, the host sources of bind mounts, the networks. Only those two labels are read; a container without a
/// name is skipped.
pub fn from_summary(c: &ContainerSummary) -> Option<Container> {
    let name = c.names.as_ref()?.first()?.trim_start_matches('/').to_string();
    if name.is_empty() { return None }
    let label = |k: &str| c.labels.as_ref().and_then(|l| l.get(k)).filter(|v| !v.is_empty()).cloned();
    let ports = c.ports.iter().flatten().filter_map(|p| Some(Published {
        host_ip: p.ip.clone().unwrap_or_default(),
        port: p.public_port.filter(|n| *n > 0)?,
        proto: p.typ.as_ref().map(|t| t.to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "tcp".into()),
    })).collect();
    let binds = c.mounts.iter().flatten().filter(|m| matches!(m.typ, Some(MountPointTypeEnum::BIND))).filter_map(|m| m.source.clone()).collect();
    let mut networks: Vec<String> = c.network_settings.as_ref().and_then(|n| n.networks.as_ref()).map(|n| n.keys().cloned().collect()).unwrap_or_default();
    networks.sort();
    Some(Container { name, image: c.image.clone().unwrap_or_default(), project: label(PROJECT_LABEL), service: label(SERVICE_LABEL), ports, binds, networks, env: vec![] })
}

/// The names of a container's environment variables from its inspect — `EnvName` keeps nothing of the values.
pub fn env_names(i: &ContainerInspectResponse) -> Vec<EnvName> {
    let mut v: Vec<EnvName> = i.config.as_ref().and_then(|c| c.env.as_ref()).map(|e| e.iter().map(|x| EnvName::from_entry(x)).collect()).unwrap_or_default();
    v.sort();
    v.dedup();
    v
}

/// The host port of a URL (`http://127.0.0.1:9120` → 9120; none given — the scheme's).
pub fn url_port(url: &str) -> Option<u16> { reqwest::Url::parse(url).ok()?.port_or_known_default() }

// ---------------------------------------------------------------------------------------------------------------------
// Findings

/// What `findings` is told besides the containers.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    /// The edge container: its published ports are the common entrance.
    pub edge: String,
    /// The host port the core reaches the installer at (`CLOUDD_KOMODO_URL`).
    pub installer_port: Option<u16>,
    /// The real Docker socket with its links resolved: a bind of it or of any directory above it holds it.
    pub socket_real: String,
    /// Other spellings of the same socket (`/var/run/docker.sock`, bind sources that are the same file): a bind of one of
    /// them or of the directory it is in holds it.
    pub socket_aliases: Vec<String>,
    /// The network of the shared read-only proxy (`importer::DOCKER_RO_NET`).
    pub legacy_net: String,
    /// Compose projects of the installed Store apps; every other container is the platform's (or nobody's).
    pub store_projects: BTreeSet<String>,
    /// Installed apps whose running stack still reads Docker through the legacy proxy (`docker_access.legacy_proxy`): they
    /// are attached to it whenever they run, whatever Docker shows right now.
    pub legacy_apps: BTreeSet<String>,
    /// Apps whose host access the core accepted itself (installed before the passport).
    pub host_access_legacy: Vec<LegacyAccess>,
    /// The core's loopback key when it is not enforced: the mode and the file it is set in. None — enforced.
    pub core_api_open: Option<CoreApi>,
    /// What the panel guard knows. None — the guard is off (`CLOUDD_PANEL_GUARD=off`).
    pub panel_guard: Option<PanelGuardFacts>,
    /// Installed apps with `route.mode: path` (only a hand-written manifest has it), sorted.
    pub path_apps: Vec<String>,
    /// The panel login when it does not refuse anybody (`off` or `report`). None — it is enforced.
    pub panel_login: Option<PanelLoginFacts>,
}

/// The panel login when it lets everyone through (`login.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelLoginFacts {
    /// `off` or `report`.
    pub mode: String,
    /// Set in the env file (`CLOUDD_PANEL_LOGIN`), not in the store.
    pub by_env: bool,
    /// The core's env file.
    pub env_file: String,
    /// Requests without a session since the start (what `report` would have refused).
    pub without_session: u64,
}

/// What the panel guard knows (`panelguard.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelGuardFacts {
    /// `enforce`: the core closes the panel without evidence; otherwise it only tells.
    pub enforce: bool,
    /// What the last firewall pass established (None — none yet).
    pub firewall: Option<crate::perimeter::FwState>,
    /// The last probe's verdict (None — none yet).
    pub probe: Option<crate::panelguard::Verdict>,
    /// When the running core wrote these down, for a process that made no pass of its own (`cloudd exposure`).
    pub seen_at: Option<String>,
}

/// How the core's loopback listener is set when it does not ask for the install key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreApi {
    /// `report` or `off` (`CLOUDD_LOOPBACK_KEY`).
    pub mode: String,
    /// The core's env file the setting lives in (`CLOUDD_ENV_FILE`, by default /etc/cloudos/cloudd.env).
    pub env_file: String,
}

/// An app whose host access the core accepted on the owner's behalf: what it accepted, and whether any of it equals control
/// of the host (a `danger` item of its passport).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyAccess {
    pub app: String,
    pub accepted: Vec<String>,
    pub danger: bool,
}

/// The name of the legacy proxy's container (`bootstrap/docker-proxy`): the subject when it does not run.
const LEGACY_PROXY: &str = "cloudos-docker-ro";

impl Ctx {
    fn store_app<'a>(&self, c: &'a Container) -> Option<&'a str> { c.project.as_deref().filter(|p| self.store_projects.contains(*p)) }
}

/// The installer's part a container plays, told by its image or compose service: Komodo's core serves the panel, its
/// Periphery is the agent that holds the socket. Its database containers (`postgres`, `ferretdb` of the same project) are
/// not the installer: the container name is not looked at, it carries the project name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installer { Panel, Agent }

fn installer_part(c: &Container) -> Option<Installer> {
    let image = c.image.to_ascii_lowercase();
    let service = c.service.as_deref().unwrap_or("").to_ascii_lowercase();
    if !image.contains("komodo") && !service.contains("komodo") { return None }
    Some(if image.contains("periphery") || service.contains("periphery") { Installer::Agent } else { Installer::Panel })
}

/// The shared read-only proxy: a platform container that is the proxy image, or that holds the socket and sits on the
/// proxy's network.
fn legacy_proxy(c: &Container, ctx: &Ctx) -> bool {
    ctx.store_app(c).is_none() && (c.image.contains("docker-socket-proxy") || (!socket_sources(&c.binds, ctx).is_empty() && c.networks.iter().any(|n| *n == ctx.legacy_net)))
}

fn norm_path(p: &str) -> String { let t = p.trim_end_matches('/'); if t.is_empty() { "/".into() } else { t.into() } }

/// The bind sources through which a container holds the host's Docker socket: the socket itself under any of its spellings,
/// the directory it is in (`/var/run`, `/run`), any directory above its real path, `/`.
pub fn socket_sources(binds: &[String], ctx: &Ctx) -> Vec<String> {
    let real = norm_path(&ctx.socket_real);
    let aliases: Vec<String> = ctx.socket_aliases.iter().map(|a| norm_path(a)).collect();
    let holds = |b: &str| {
        let b = norm_path(b);
        b == "/" || b == real || real.starts_with(&format!("{b}/"))
            || aliases.iter().any(|a| *a == b || Path::new(a).parent().is_some_and(|p| p.to_string_lossy() == b.as_str()))
    };
    let mut v: Vec<String> = binds.iter().filter(|b| holds(b)).cloned().collect();
    v.sort();
    v.dedup();
    v
}

/// An address only this host reaches: `127.0.0.0/8`, `::1` (also as `::ffff:127.0.0.1`). Empty, a wildcard or anything that
/// does not parse is not.
pub fn loopback(ip: &str) -> bool {
    ip.trim().trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok_and(|a| a.to_canonical().is_loopback())
}

fn wildcard(ip: &str) -> bool { matches!(ip.trim(), "" | "0.0.0.0" | "::" | "[::]") }

/// How a host address is shown: the IPv4 wildcard for an empty one, IPv6 in brackets.
fn shown(ip: &str) -> String {
    match ip.trim().trim_start_matches('[').trim_end_matches(']') {
        "" | "0.0.0.0" => "0.0.0.0".into(),
        a if a.contains(':') => format!("[{a}]"),
        a => a.into(),
    }
}

/// One port of a container open beyond loopback: the detail (`0.0.0.0:9120`, `192.0.2.7:53/udp`, …) and where it is open in
/// words. IPv4 and IPv6 wildcards of the same port and protocol are one entry — Docker lists both for `9120:9120`.
struct OpenPort { port: u16, detail: String, where_: String }

fn open_ports(c: &Container) -> Vec<OpenPort> {
    let mut by_port: BTreeMap<u16, BTreeSet<(String, String)>> = BTreeMap::new();
    for p in c.ports.iter().filter(|p| !loopback(&p.host_ip)) {
        by_port.entry(p.port).or_default().insert((p.proto.clone(), shown(&p.host_ip)));
    }
    by_port.into_iter().map(|(port, mut addrs)| {
        let v4_any: Vec<String> = addrs.iter().filter(|(_, a)| a == "0.0.0.0").map(|(proto, _)| proto.clone()).collect();
        addrs.retain(|(proto, a)| !(a == "[::]" && v4_any.contains(proto)));
        let detail = addrs.iter().map(|(proto, a)| if proto == "tcp" { format!("{a}:{port}") } else { format!("{a}:{port}/{proto}") }).collect::<Vec<_>>().join(", ");
        let concrete: BTreeSet<&str> = addrs.iter().filter(|(_, a)| !wildcard(a)).map(|(_, a)| a.as_str()).collect();
        let where_ = if addrs.iter().any(|(_, a)| wildcard(a)) { t!("on all addresses of the server").to_string() }
            else if concrete.len() == 1 { t!("on the server address {}", concrete.iter().next().unwrap()) }
            else { t!("on the server addresses {}", concrete.into_iter().collect::<Vec<_>>().join(", ")) };
        OpenPort { port, detail, where_ }
    }).collect()
}

/// Everything the report says about these containers, danger first, without repeats. See the module comment for why each
/// one matters; the texts are what the owner reads.
pub fn findings(containers: &[Container], ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut push = |code: Code, level: Level, subject: &str, detail: Option<String>, text: String| out.push(Finding { code, level, subject: subject.to_string(), detail, text });
    for c in containers {
        let app = ctx.store_app(c);
        let part = if app.is_some() { None } else { installer_part(c) };
        // published ports: the edge's are the common entrance
        if c.name != ctx.edge {
            for p in open_ports(c) {
                let (code, level, text) = match (app, part) {
                    (Some(app), _) => (Code::PortPublished, Level::Warn, t!("App {app} opens port {} {}, bypassing the shared entrance: connections to it are direct, past HTTPS and the platform's rules. Take the publishing of the port out of the app's settings.", p.port, p.where_)),
                    (None, Some(Installer::Agent)) => (Code::InstallerPanelOpen, Level::Danger, t!("The agent of the app installer (Komodo Periphery) accepts connections {}: the server's Docker is controlled through it. Remove the publishing of its port.", p.where_)),
                    (None, Some(Installer::Panel)) => (Code::InstallerPanelOpen, Level::Danger, t!("The panel of the app installer (Komodo) is open {}: it has full access to Docker, and only a password separates it from the network. Bind it to localhost.", p.where_)),
                    // whatever serves the installer's port on the host is what the core talks to as the installer
                    (None, None) if Some(p.port) == ctx.installer_port => (Code::InstallerPanelOpen, Level::Danger, t!("The port of the app installer's panel ({}) is open {}: the core controls apps through it, and the installer has full access to Docker. Bind the port to localhost.", p.port, p.where_)),
                    (None, None) => (Code::PortPublished, Level::Warn, t!("Container {} opens port {} {}: connections to it are direct, past the shared entrance. If access from outside is not needed, bind the port to localhost.", c.name, p.port, p.where_)),
                };
                push(code, level, &c.name, Some(p.detail), text);
            }
        }
        // the real Docker socket
        let held = socket_sources(&c.binds, ctx);
        if !held.is_empty() {
            let (level, text) = if let Some(app) = app {
                (Level::Danger, t!("App {app} holds the server's Docker socket — this is full access to the server. The permission for it is shown in the app's passport."))
            } else if part == Some(Installer::Agent) {
                (Level::Info, t!("The agent of the app installer (Komodo Periphery) holds the server's Docker socket — this is by design: apps are installed through it. It is full access to the server, so the installer's panel must be closed to the network.").to_string())
            } else if legacy_proxy(c, ctx) {
                (Level::Warn, t!("The old shared Docker proxy holds the server's Docker socket: it only reads, but it shows the environment variables and the files of every container on the server.").to_string())
            } else {
                (Level::Danger, t!("Container {} holds the server's Docker socket — this is full access to the server. The platform installs nothing of the kind: if you do not know where it comes from, stop it.", c.name))
            };
            push(Code::SocketHolder, level, &c.name, Some(held.join(", ")), text);
        }
        // the legacy proxy and who still talks to it: the containers on its network, and the apps whose stack is set up for it
        // (they attach whenever they run)
        if legacy_proxy(c, ctx) {
            let attached: Vec<&str> = containers.iter().filter(|o| o.name != c.name && o.networks.iter().any(|n| *n == ctx.legacy_net)).map(|o| o.name.as_str()).collect::<BTreeSet<_>>().into_iter().collect();
            let apps = ctx.legacy_apps.iter().cloned().collect::<Vec<_>>().join(", ");
            let reinstall = t!(" Apps still set up for it: {apps}. Reinstall them — each gets its own access to Docker through the core, without the passwords and files of others, and the proxy can then be stopped.");
            let detail = || Some(attached.iter().map(|s| s.to_string()).chain(ctx.legacy_apps.iter().cloned()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", "));
            if attached.is_empty() && ctx.legacy_apps.is_empty() {
                push(Code::LegacyDockerProxy, Level::Info, &c.name, None, t!("The old shared Docker proxy is running, but no container is connected to it: it can be stopped.").to_string());
            } else if attached.is_empty() {
                push(Code::LegacyDockerProxy, Level::Warn, &c.name, detail(), t!("The old shared Docker proxy is running. No container is connected to it now, but the apps {apps} are set up for it and will connect when they start — then any of them will be able to read through it the environment variables and the files of every container on the server. Reinstall them — each gets its own access to Docker through the core, and the proxy can then be stopped."));
            } else {
                push(Code::LegacyDockerProxy, Level::Warn, &c.name, detail(), t!("The old shared Docker proxy is running, containers connected to it: {}. Any of them can read through it the environment variables and the files of every container on the server, the platform's passwords included.{}", attached.len(), if ctx.legacy_apps.is_empty() { String::new() } else { reinstall }));
            }
        }
        // secrets in the environment of the platform's containers (a Store app's own are its business). The installer's
        // agent runs `docker compose` of the Store apps with its own environment, which Compose prefers over the stack's env
        // file: a compose that names one of the installer's variables would get its real value.
        if app.is_none() {
            let names: Vec<&str> = c.env.iter().filter(|e| e.secret()).map(|e| e.name()).collect::<BTreeSet<_>>().into_iter().collect();
            let installer_secrets = part == Some(Installer::Agent) && names.iter().any(|n| n.starts_with("KOMODO_") || n.starts_with("PERIPHERY_"));
            if installer_secrets {
                push(Code::SecretsInEnv, Level::Warn, &c.name, Some(names.join(", ")), t!("The agent of the app installer (Komodo Periphery) keeps the installer's passwords and keys in its environment ({}). It runs docker compose of the Store apps with its own environment, and Compose takes the values of variables from there first, so a compose file with a reference such as ${{KOMODO_INIT_ADMIN_PASSWORD}} would get the real password. The host access passport stops such a compose file (installer_env). For the agent to have none of these passwords, split the installer's environment file on the server: the agent gets only the variables of its own.", names.len()));
            } else if !names.is_empty() {
                push(Code::SecretsInEnv, Level::Info, &c.name, Some(names.join(", ")), t!("Container {} keeps passwords and keys in environment variables ({}): anyone to whom Docker shows the details of containers can read them.", c.name, names.len()));
            }
        }
    }
    // apps still set up for the legacy proxy that does not run: they see no Docker until they are reinstalled
    if !ctx.legacy_apps.is_empty() && !containers.iter().any(|c| legacy_proxy(c, ctx)) {
        let apps = ctx.legacy_apps.iter().cloned().collect::<Vec<_>>().join(", ");
        push(Code::LegacyDockerProxy, Level::Info, LEGACY_PROXY, Some(apps.clone()), t!("The old shared Docker proxy does not work, and the apps {apps} are still set up for it: they do not see Docker now. Reinstall them — each gets its own access to Docker through the core."));
    }
    // the core's own API on loopback without the key: whoever runs on the host drives it — a container in the host network
    // as well, which an app of the Store can ask for. The owner's own decisions (host access, Docker scope) take the key in
    // every mode; everything else (installs, removals, settings, projects) does not until the key is enforced.
    if let Some(api) = &ctx.core_api_open {
        let host_net: Vec<&str> = containers.iter().filter(|c| c.networks.iter().any(|n| n == "host")).map(|c| c.name.as_str()).collect::<BTreeSet<_>>().into_iter().collect();
        let fix = t!("Turn the key on: CLOUDD_LOOPBACK_KEY=enforce in {}, then restart the core — this step is the owner's; the services of this server that go to the core show the key already.", api.env_file);
        if host_net.is_empty() {
            push(Code::CoreApiOpen, Level::Warn, "cloudd", None, t!("The core's API on the server's loopback address answers without the install key (CLOUDD_LOOPBACK_KEY={}): any process on the server can install and remove apps and change their settings. Decisions about host access are not accepted without the key, the rest is. {fix}", api.mode));
        } else {
            push(Code::CoreApiOpen, Level::Danger, "cloudd", Some(host_net.join(", ")), t!("The core's API on the server's loopback address answers without the install key (CLOUDD_LOOPBACK_KEY={}), and containers run in the server's network ({}): any of them can install and remove apps and change their settings through the core. Decisions about host access are not accepted without the key, the rest is. {fix}", api.mode, host_net.len()));
        }
    }
    // the control panel's login (`login.rs`): without it, every machine that reaches the host and every app in the host's
    // network controls the installation through the panel
    if let Some(l) = &ctx.panel_login {
        let env = if l.by_env { t!(" The mode is set by the line CLOUDD_PANEL_LOGIN={} in {} — remove it, otherwise these commands will not change it.", l.mode, l.env_file) } else { String::new() };
        if l.mode == "report" {
            push(Code::PanelLoginReport, Level::Info, "cloudd", None, t!("The sign-in to the control panel is in the observation mode (report): the panel lets everyone in, and the core only counts the requests without a sign-in (since the core started: {}). Once the sign-in is checked on your devices, turn it on: sudo cloudd login on.{env}", l.without_session));
        } else {
            push(Code::PanelLoginOff, Level::Warn, "cloudd", None, t!("The control panel has no sign-in: anyone who reaches it over the network — from any computer that sees the server and from any app in the server's network — opens it and controls the whole server. Turn on the sign-in with a passkey: run sudo cloudd login add-device on the server, sign in by the code from a phone or a computer, then run sudo cloudd login on.{env}"));
        }
    }
    // the control panel and the workspace networks (`panelguard.rs`). One finding at most, the strongest: a probe that got
    // in says more than rules that are not confirmed, and those more than a probe that cannot tell
    if let Some(g) = &ctx.panel_guard {
        use crate::panelguard::Verdict;
        use crate::perimeter::FwState;
        use crate::panelguard::{advice, Cause};
        let now = if g.enforce { t!("While this is so, the core keeps the panel closed.") } else { t!("In the report mode the guard does not close the panel; in the enforce mode the core would close it.") };
        let seen = |d: &str| Some(match &g.seen_at { Some(at) => t!("{d} (by the core's record of {at})"), None => d.to_string() });
        let fw_off = g.firewall == Some(FwState::Off);
        let fw_unconfirmed = g.firewall.as_ref().is_some_and(|f| *f != FwState::Ok);
        match &g.probe {
            Some(Verdict::Open(at, opened)) => push(Code::PanelReachable, Level::Danger, "cloudd", seen(at), t!("The control panel opens from the network of a workspace: the core's check connected to it ({at}). Code in any workspace can control the server through the panel. {now} {}", crate::panelguard::advice_all(&crate::panelguard::open_causes(opened, g.firewall.as_ref())))),
            probe if fw_unconfirmed && probe.as_ref() != Some(&Verdict::Closed) => {
                let fw = g.firewall.as_ref().map(FwState::text).unwrap_or_default();
                let detail = match &g.firewall { Some(FwState::Missing(why)) => why.as_str(), _ => "CLOUDD_FIREWALL=off" };
                let probe = match probe { Some(Verdict::Unknown(why)) => t!("the check from the network of a workspace gave no answer: {why}"), _ => t!("there has been no check from the network of a workspace yet").into() };
                push(Code::PanelUnconfirmed, Level::Danger, "cloudd", seen(detail), t!("The rules that close the control panel to workspaces are not confirmed: {fw}; {probe}. {now} {}", advice(if fw_off { Cause::FirewallOff } else { Cause::Unconfirmed })));
            }
            Some(Verdict::Unknown(why)) => {
                let fw = if g.firewall == Some(FwState::Ok) { t!(" The firewall rules are in place, so the panel is not closed, but their effect is not confirmed.") } else { "" };
                push(Code::PanelProbeUnknown, Level::Warn, "cloudd", seen(why), t!("The core's check from the network of a workspace cannot tell whether the control panel is closed to workspaces: {why}.{fw} If it stays so, sudo cloudd firewall shows the answers of the check."));
            }
            _ => {}
        }
    }
    // what the core accepted from the host on the owner's behalf for the apps installed before the passport
    for l in &ctx.host_access_legacy {
        let (level, also) = if l.danger { (Level::Warn, t!(", and some of it equals full access to the server")) } else { (Level::Info, "") };
        push(Code::HostAccessLegacy, level, &l.app, Some(l.accepted.join(", ")), t!("App {} was installed before the check of host access, and the core itself allowed it what it already had (permissions: {}){also}. Open the app's passport and confirm the permissions, or remove what is not needed.", l.app, l.accepted.len()));
    }
    // an app under /apps/<name>/ of the panel's own address: the edge does not serve it
    for app in &ctx.path_apps {
        push(Code::PathAppNotServed, Level::Warn, app, Some("route.mode: path".into()), t!("App {app} is installed with the route path — under the address of the control panel itself (/apps/{app}/). There its pages would get everything your session in the panel can do, so the shared entrance no longer opens it. Change route.mode to port in its manifest and reinstall it — the app will have a port of its own."));
    }
    out.sort_by(|a, b| (a.level, a.code, &a.subject, &a.detail).cmp(&(b.level, b.code, &b.subject, &b.detail)));
    out.dedup_by(|a, b| a.code == b.code && a.subject == b.subject && a.detail == b.detail);
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// Gathering

/// How long a report is reused.
const FRESH: Duration = Duration::from_secs(60);
/// How long `status()` waits for a check: a Docker that hangs must not hold the status page.
const STATUS_WAIT: Duration = Duration::from_secs(5);

/// What the last report was made of, and when: its sentences are said anew, in the language of whoever asks.
struct Seen { at: String, containers: Vec<Container>, ctx: Ctx }
/// … and the socket it was made through. One core process serves one host; the socket keys it all the same, so that the cores of the tests, each
/// with its own fake Docker, never see each other's.
static LAST: std::sync::LazyLock<tokio::sync::Mutex<Option<(PathBuf, Instant, Seen)>>> = std::sync::LazyLock::new(Default::default);

/// The real path of the socket and its other spellings: as configured, with links resolved, `/var/run` ↔ `/run` (the one is
/// a link to the other on the host, and Docker reports a bind source as it was written), and every bind source that is the
/// same file.
fn socket_paths<'a>(socket: &Path, binds: impl Iterator<Item = &'a String>) -> (String, Vec<String>) {
    let given = socket.display().to_string();
    let real = std::fs::canonicalize(socket).map(|p| p.display().to_string()).unwrap_or_else(|_| given.clone());
    let mut aliases = vec![given.clone(), real.clone()];
    for p in [&given, &real] {
        if let Some(r) = p.strip_prefix("/var/run/") { aliases.push(format!("/run/{r}")) } else if let Some(r) = p.strip_prefix("/run/") { aliases.push(format!("/var/run/{r}")) }
    }
    if let Some(host) = crate::sockwatch::file_id(socket) {
        for b in binds { if crate::sockwatch::file_id(Path::new(b)) == Some(host) { aliases.push(b.clone()) } }
    }
    aliases.sort();
    aliases.dedup();
    (real, aliases)
}

impl Service {
    /// The exposure report, reused for a minute (see the module comment).
    pub async fn exposure_report(&self) -> Result<ExposureReport> {
        let report = |s: &Seen| ExposureReport { checked_at: s.at.clone(), findings: findings(&s.containers, &s.ctx) };
        let mut last = LAST.lock().await;
        if let Some((sock, at, seen)) = last.as_ref() {
            if *sock == self.cfg.docker_socket && at.elapsed() < FRESH { return Ok(report(seen)) }
        }
        let seen = self.exposure_gather().await?;
        let r = report(&seen);
        *last = Some((self.cfg.docker_socket.clone(), Instant::now(), seen));
        Ok(r)
    }

    /// For `/api/status`: the counts, or None when the check could not run (Docker down or slow) — that never fails the
    /// status.
    pub async fn exposure_counts(&self) -> Option<ExposureCounts> {
        match tokio::time::timeout(STATUS_WAIT, self.exposure_report()).await {
            Ok(Ok(r)) => Some(counts(&r.findings)),
            Ok(Err(e)) => { tracing::debug!("the check of what is open on the server: {e:#}"); None }
            Err(_) => { tracing::debug!("the check of what is open on the server did not finish in {} s", STATUS_WAIT.as_secs()); None }
        }
    }

    /// One list call for every running container; an inspect of each platform container for the names of its environment.
    /// A container gone between the two calls is left without names; any other failure fails the whole check — a report
    /// that silently misses part of what it looks at would say less than it seems to.
    async fn exposure_gather(&self) -> Result<Seen> {
        let list = self.docker.docker.list_containers(Some(bollard::query_parameters::ListContainersOptions { all: false, ..Default::default() })).await.context(said!("Docker did not answer the request for the list of containers"))?;
        let mut containers: Vec<Container> = list.iter().filter_map(from_summary).collect();
        let store_projects: BTreeSet<String> = self.store.list_apps()?.into_iter().filter(|a| a.manifest.kind != AppKind::External).map(|a| a.stack_name()).collect();
        for c in containers.iter_mut().filter(|c| !c.project.as_ref().is_some_and(|p| store_projects.contains(p))) {
            match self.docker.docker.inspect_container(&c.name, None::<bollard::query_parameters::InspectContainerOptions>).await {
                Ok(i) => c.env = env_names(&i),
                Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => {}
                Err(e) => return Err(e).with_context(|| said!("Docker did not answer the request for the details of container {}", c.name)),
            }
        }
        let (socket_real, socket_aliases) = socket_paths(&self.cfg.docker_socket, containers.iter().flat_map(|c| c.binds.iter()));
        let (legacy_apps, host_access_legacy) = self.exposure_legacy_apps()?;
        let core_api_open = (self.loopback.mode != crate::config::LoopbackKey::Enforce).then(|| CoreApi { mode: self.loopback.mode.as_str().to_string(), env_file: crate::config::env_file_path().display().to_string() });
        let mode = self.login.mode();
        let panel_login = (mode != crate::config::PanelLogin::Enforce).then(|| PanelLoginFacts { mode: mode.as_str().to_string(), by_env: self.login.set_by() == "CLOUDD_PANEL_LOGIN", env_file: crate::config::env_file_path().display().to_string(), without_session: self.login.report.total() });
        let ctx = Ctx { edge: self.cfg.edge_container.clone(), installer_port: url_port(&self.cfg.komodo_url), socket_real, socket_aliases, legacy_net: crate::importer::DOCKER_RO_NET.to_string(), store_projects, legacy_apps, host_access_legacy, core_api_open, panel_guard: self.panel_guard_facts(), path_apps: self.exposure_path_apps()?, panel_login };
        Ok(Seen { at: crate::store::now(), containers, ctx })
    }

    /// The installed apps with `route.mode: path`, by their stored manifest — the one the edge renders from.
    fn exposure_path_apps(&self) -> Result<Vec<String>> {
        let mut v: Vec<String> = self.store.list_apps()?.into_iter().filter(|a| a.manifest.route.mode == crate::model::RouteMode::Path).map(|a| a.name).collect();
        v.sort();
        Ok(v)
    }

    /// From the core's own records: the installed apps still set up for the legacy proxy, and those whose host access the
    /// core accepted itself. An app whose manifest or compose cannot be read is left out (its card says why).
    fn exposure_legacy_apps(&self) -> Result<(BTreeSet<String>, Vec<LegacyAccess>)> {
        let links = self.store.list_links()?;
        let (mut legacy_apps, mut accepted) = (BTreeSet::new(), Vec::new());
        for st in self.store.list_apps()?.iter().filter(|a| a.manifest.kind != AppKind::External) {
            let Ok(m) = self.manifest(&st.name) else { continue };
            let Ok((items, keys, legacy)) = self.host_access_view(&m, Some(st), &links) else { continue };
            if self.docker_access(&m, Some(st), &items).ok().flatten().is_some_and(|d| d.legacy_proxy) { legacy_apps.insert(st.name.clone()); }
            if legacy && !keys.is_empty() {
                let danger = items.iter().any(|i| i.level == crate::hostaccess::Level::Danger && keys.contains(&i.key));
                accepted.push(LegacyAccess { app: st.name.clone(), accepted: keys, danger });
            }
        }
        Ok((legacy_apps, accepted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx {
            edge: "cloudos-edge".into(),
            installer_port: Some(9120),
            socket_real: "/run/docker.sock".into(),
            socket_aliases: vec!["/run/docker.sock".into(), "/var/run/docker.sock".into()],
            legacy_net: "cloudos-docker-ro-net".into(),
            store_projects: ["dozzle", "plex", "uptime-kuma"].iter().map(|s| s.to_string()).collect(),
            legacy_apps: BTreeSet::new(),
            host_access_legacy: vec![],
            // enforced: the other tests look at containers only
            core_api_open: None,
            panel_guard: None,
            path_apps: vec![],
            // enforced: the other tests look at containers only
            panel_login: None,
        }
    }

    fn port(ip: &str, port: u16, proto: &str) -> Published { Published { host_ip: ip.into(), port, proto: proto.into() } }

    fn ct(name: &str, image: &str, project: Option<&str>, service: Option<&str>) -> Container {
        Container { name: name.into(), image: image.into(), project: project.map(Into::into), service: service.map(Into::into), ..Default::default() }
    }

    /// Review M-1: the core's API on loopback without the install key is told — danger when a container runs in the host
    /// network (named), warn when none does, nothing when the key is enforced; the text names the setting and its file.
    #[test]
    fn the_core_api_without_the_key_is_told_with_who_reaches_it() {
        let api = Some(CoreApi { mode: "report".into(), env_file: "/etc/cloudos/cloudd.env".into() });
        let mut agent = ct("beszel-agent-app-1", "henrygd/beszel-agent", Some("beszel-agent"), Some("app"));
        agent.networks = vec!["host".into()];
        let plain = ct("plex-app-1", "plex", Some("plex"), Some("app"));
        let core_api = |f: Vec<Finding>| f.into_iter().filter(|x| x.code == Code::CoreApiOpen).collect::<Vec<_>>();
        let f = core_api(findings(&[agent.clone(), plain.clone()], &Ctx { core_api_open: api.clone(), ..ctx() }));
        assert_eq!(f.iter().map(|x| (x.level, x.subject.as_str(), x.detail.as_deref())).collect::<Vec<_>>(), vec![(Level::Danger, "cloudd", Some("beszel-agent-app-1"))]);
        assert!(f[0].text.contains("CLOUDD_LOOPBACK_KEY=report") && f[0].text.contains("CLOUDD_LOOPBACK_KEY=enforce in /etc/cloudos/cloudd.env") && f[0].text.contains("this step is the owner's"), "{}", f[0].text);
        let f = core_api(findings(&[plain.clone()], &Ctx { core_api_open: api, ..ctx() }));
        assert_eq!(f.iter().map(|x| (x.level, x.detail.clone())).collect::<Vec<_>>(), vec![(Level::Warn, None)]);
        assert!(core_api(findings(&[agent, plain], &ctx())).is_empty(), "enforced: nothing to tell");
        assert_eq!(serde_json::to_value(Code::CoreApiOpen).unwrap(), serde_json::json!("core_api_open"));
    }

    /// The panel guard: a probe that got in is danger; rules not confirmed while the probe did not find the panel closed are
    /// danger; a probe that cannot tell is a warning. One finding at most, the strongest; none when the probe found it
    /// closed, and none with the guard off.
    #[test]
    fn the_panel_guard_tells_what_it_found() {
        use crate::panelguard::Verdict;
        use crate::perimeter::FwState;
        let missing = FwState::Missing("there is no DOCKER-USER chain".into());
        let open = Verdict::Open("10.77.255.1:443".into(), vec![crate::panelguard::Opened::PublishedPort]);
        let unknown = Verdict::Unknown("10.77.255.1:443 — no answer in 2 s; the control ping went through".into());
        let guard = |enforce: bool, firewall: Option<FwState>, probe: Option<Verdict>| findings(&[], &Ctx { panel_guard: Some(PanelGuardFacts { enforce, firewall, probe, seen_at: None }), ..ctx() });
        let key = |f: &[Finding]| f.iter().map(|x| (x.code, x.level, x.subject.clone(), x.detail.clone())).collect::<Vec<_>>();
        let one = |code: Code, level: Level, detail: &str| vec![(code, level, "cloudd".to_string(), Some(detail.to_string()))];
        // the probe got in: danger, whatever the rules
        for fw in [None, Some(FwState::Ok), Some(missing.clone())] {
            let f = guard(true, fw.clone(), Some(open.clone()));
            assert_eq!(key(&f), one(Code::PanelReachable, Level::Danger, "10.77.255.1:443"), "{fw:?}");
            assert!(f[0].text.starts_with("The control panel opens from the network of a workspace: the core's check connected to it (10.77.255.1:443).") && f[0].text.contains("While this is so, the core keeps the panel closed.") && f[0].text.contains("sudo cloudd firewall"), "{}", f[0].text);
        }
        assert!(guard(false, Some(FwState::Ok), Some(open.clone())).first().unwrap().text.contains("In the report mode the guard does not close the panel"));
        // the advice has to be one that can work: with our rules in place something above them lets it through; with the
        // firewall switched off the core installs nothing
        let t = guard(true, Some(FwState::Ok), Some(open.clone()))[0].text.clone();
        assert!(t.contains("sudo iptables -S FORWARD") && t.contains("sudo iptables -S DOCKER-USER") && !t.contains("puts the rules in place anew"), "{t}");
        let t = guard(true, Some(FwState::Off), Some(open))[0].text.clone();
        assert!(t.contains("CLOUDD_FIREWALL=off") && !t.contains("sudo cloudd firewall"), "{t}");
        let t = guard(true, Some(FwState::Off), Some(unknown.clone()))[0].text.clone();
        assert!(t.contains("with rules of your own") && !t.contains("sudo cloudd firewall"), "{t}");
        // the rules not confirmed and the probe did not find it closed (cannot tell, or has not run): danger
        let f = guard(true, Some(missing.clone()), Some(unknown.clone()));
        assert_eq!(key(&f), one(Code::PanelUnconfirmed, Level::Danger, "there is no DOCKER-USER chain"));
        assert!(f[0].text.starts_with("The rules that close the control panel to workspaces are not confirmed: the firewall rules are not in place: there is no DOCKER-USER chain; the check from the network of a workspace gave no answer: 10.77.255.1:443"), "{}", f[0].text);
        assert_eq!(key(&guard(false, Some(missing.clone()), None)), one(Code::PanelUnconfirmed, Level::Danger, "there is no DOCKER-USER chain"));
        assert_eq!(key(&guard(true, Some(FwState::Off), Some(unknown.clone()))), one(Code::PanelUnconfirmed, Level::Danger, "CLOUDD_FIREWALL=off"));
        // the rules in place (or not looked at yet) and the probe cannot tell: a warning
        let f = guard(true, Some(FwState::Ok), Some(unknown.clone()));
        assert_eq!(key(&f), one(Code::PanelProbeUnknown, Level::Warn, "10.77.255.1:443 — no answer in 2 s; the control ping went through"));
        assert!(f[0].text.contains("The firewall rules are in place, so the panel is not closed, but their effect is not confirmed."), "{}", f[0].text);
        assert_eq!(key(&guard(false, None, Some(unknown.clone()))).len(), 1);
        // found closed — nothing, whatever the rules; nothing known yet — nothing; the guard off — nothing
        for fw in [None, Some(FwState::Ok), Some(missing.clone()), Some(FwState::Off)] { assert!(guard(true, fw, Some(Verdict::Closed)).is_empty()); }
        assert!(guard(true, None, None).is_empty() && guard(true, Some(FwState::Ok), None).is_empty());
        assert!(findings(&[], &ctx()).is_empty());
        // read from what the running core wrote down: said so
        let f = findings(&[], &Ctx { panel_guard: Some(PanelGuardFacts { enforce: true, firewall: Some(FwState::Ok), probe: Some(unknown), seen_at: Some("2026-12-22T10:00:00Z".into()) }), ..ctx() });
        assert!(f[0].detail.as_deref().unwrap().ends_with("(by the core's record of 2026-12-22T10:00:00Z)"));
        // danger first, with the others of its level
        assert_eq!(counts(&guard(true, Some(missing), None)), ExposureCounts { danger: 1, warn: 0 });
        assert_eq!(serde_json::to_value([Code::PanelReachable, Code::PanelUnconfirmed, Code::PanelProbeUnknown]).unwrap(), serde_json::json!(["panel_reachable", "panel_unconfirmed", "panel_probe_unknown"]));
    }

    /// The containers of a live server as a manual check saw them (addresses of the documentation ranges).
    fn stand() -> Vec<Container> {
        let mut core = ct("komodo-core-1", "ghcr.io/moghtech/komodo-core:2", Some("komodo"), Some("core"));
        core.ports = vec![port("0.0.0.0", 9120, "tcp"), port("::", 9120, "tcp")];
        core.env = ["KOMODO_DATABASE_ADDRESS=ferretdb:27017", "KOMODO_DATABASE_USERNAME=admin", "KOMODO_DATABASE_PASSWORD=invented-db", "KOMODO_INIT_ADMIN_PASSWORD=invented-admin",
            "KOMODO_JWT_SECRET=invented-jwt", "KOMODO_WEBHOOK_SECRET=invented-hook", "KOMODO_PERIPHERY_PUBLIC_KEY=file:/config/keys/periphery.pub", "KOMODO_JWT_TTL=1-day", "PATH=/usr/bin"]
            .iter().map(|e| EnvName::from_entry(e)).collect();
        let mut periphery = ct("komodo-periphery-1", "ghcr.io/moghtech/komodo-periphery:2", Some("komodo"), Some("periphery"));
        periphery.binds = vec!["/var/run/docker.sock".into(), "/proc".into(), "/srv/apps/komodo/periphery".into()];
        let mut ferret = ct("komodo-ferretdb-1", "ghcr.io/ferretdb/ferretdb", Some("komodo"), Some("ferretdb"));
        ferret.env = vec![EnvName::from_entry("FERRETDB_POSTGRESQL_URL=postgres://admin:invented-db@postgres:5432/postgres")];
        let mut proxy = ct("cloudos-docker-ro", "tecnativa/docker-socket-proxy:3.4", Some("cloudos-docker-proxy"), Some("docker-ro"));
        proxy.binds = vec!["/var/run/docker.sock".into()];
        proxy.networks = vec!["cloudos-docker-ro-net".into()];
        let mut edge = ct("cloudos-edge", "caddy:2", Some("cloudos-edge"), Some("caddy"));
        edge.ports = vec![port("0.0.0.0", 80, "tcp"), port("::", 80, "tcp"), port("0.0.0.0", 443, "tcp"), port("::", 443, "tcp"), port("0.0.0.0", 443, "udp"), port("0.0.0.0", 8444, "tcp"), port("0.0.0.0", 8445, "tcp"), port("0.0.0.0", 8452, "tcp")];
        let mut coder = ct("cloudos-coder-coder-1", "ghcr.io/coder/coder:v2.37.14", Some("cloudos-coder"), Some("coder"));
        coder.ports = vec![port("127.0.0.1", 7080, "tcp")];
        coder.env = ["CODER_PG_CONNECTION_URL=postgres://coder:invented-pg@postgres/coder?sslmode=disable", "CODER_MAX_TOKEN_LIFETIME=8760h", "CODER_ACCESS_URL=https://box.example:8444"].iter().map(|e| EnvName::from_entry(e)).collect();
        let mut dozzle = ct("dozzle-dozzle-1", "amir20/dozzle", Some("dozzle"), Some("dozzle"));
        dozzle.networks = vec!["cloudos-docker-ro-net".into(), "dozzle-net".into()];
        let mut kuma = ct("uptime-kuma-app-1", "louislam/uptime-kuma:1", Some("uptime-kuma"), Some("app"));
        kuma.networks = vec!["cloudos-docker-ro-net".into(), "uptime-kuma-net".into()];
        kuma.env = vec![EnvName::from_entry("UPTIME_KUMA_PASSWORD=invented-app")];
        let quiet = ct("gate-alpha", "caddy:2", None, None);
        vec![core, periphery, ferret, proxy, edge, coder, dozzle, kuma, quiet]
    }

    fn find<'a>(f: &'a [Finding], code: Code, subject: &str) -> Option<&'a Finding> { f.iter().find(|x| x.code == code && x.subject == subject) }

    #[test]
    fn the_manual_check_of_the_stand_becomes_findings_of_the_core() {
        let f = findings(&stand(), &ctx());
        let panel = find(&f, Code::InstallerPanelOpen, "komodo-core-1").expect("the installer's panel is open");
        assert_eq!((panel.level, panel.detail.as_deref()), (Level::Danger, Some("0.0.0.0:9120")), "IPv4 and IPv6 of one port are one finding");
        assert_eq!(panel.text, "The panel of the app installer (Komodo) is open on all addresses of the server: it has full access to Docker, and only a password separates it from the network. Bind it to localhost.");
        assert_eq!(f.iter().filter(|x| x.subject == "komodo-core-1" && x.code == Code::InstallerPanelOpen).count(), 1);
        // two holders of the socket: the installer's agent as intended, the legacy proxy as a warning
        let agent = find(&f, Code::SocketHolder, "komodo-periphery-1").unwrap();
        assert_eq!((agent.level, agent.detail.as_deref()), (Level::Info, Some("/var/run/docker.sock")));
        let proxy = find(&f, Code::SocketHolder, "cloudos-docker-ro").unwrap();
        assert_eq!(proxy.level, Level::Warn);
        assert_eq!(f.iter().filter(|x| x.code == Code::SocketHolder).count(), 2, "{f:#?}");
        // the legacy proxy and the two apps still attached to it
        let legacy = find(&f, Code::LegacyDockerProxy, "cloudos-docker-ro").unwrap();
        assert_eq!((legacy.level, legacy.detail.as_deref()), (Level::Warn, Some("dozzle-dozzle-1, uptime-kuma-app-1")));
        assert!(legacy.text.contains("containers connected to it: 2"), "{}", legacy.text);
        // the platform's passwords by their names; the URL with a password in it by its name; not the app's own
        let komodo = find(&f, Code::SecretsInEnv, "komodo-core-1").unwrap();
        assert_eq!((komodo.level, komodo.detail.as_deref()), (Level::Info, Some("KOMODO_DATABASE_PASSWORD, KOMODO_INIT_ADMIN_PASSWORD, KOMODO_JWT_SECRET, KOMODO_WEBHOOK_SECRET")));
        assert_eq!(find(&f, Code::SecretsInEnv, "komodo-ferretdb-1").unwrap().detail.as_deref(), Some("FERRETDB_POSTGRESQL_URL"));
        assert_eq!(find(&f, Code::SecretsInEnv, "cloudos-coder-coder-1").unwrap().detail.as_deref(), Some("CODER_PG_CONNECTION_URL"), "how long a token lives is no secret");
        assert!(find(&f, Code::SecretsInEnv, "uptime-kuma-app-1").is_none(), "the secrets of Store apps are stage 2, not this report");
        // the edge's ports are the common entrance; Coder on loopback; a container with no ports: nothing
        assert!(!f.iter().any(|x| x.subject == "cloudos-edge" || x.subject == "gate-alpha" || x.code == Code::PortPublished), "{f:#?}");
        assert!(!f.iter().any(|x| x.subject == "cloudos-coder-coder-1" && x.code != Code::SecretsInEnv));
        // no value ever gets into the report
        let json = serde_json::to_string(&f).unwrap();
        assert!(!json.contains("invented"), "{json}");
        assert_eq!(counts(&f), ExposureCounts { danger: 1, warn: 2 });
    }

    #[test]
    fn the_panel_on_loopback_is_not_a_finding() {
        let mut s = stand();
        s[0].ports = vec![port("127.0.0.1", 9120, "tcp")];
        let f = findings(&s, &ctx());
        assert!(!f.iter().any(|x| x.code == Code::InstallerPanelOpen), "{f:#?}");
        assert_eq!(counts(&f).danger, 0);
        // a concrete address other than loopback is open all the same, and the text names it
        s[0].ports = vec![port("192.0.2.10", 9120, "tcp")];
        let f = findings(&s, &ctx());
        let panel = find(&f, Code::InstallerPanelOpen, "komodo-core-1").unwrap();
        assert_eq!(panel.detail.as_deref(), Some("192.0.2.10:9120"));
        assert!(panel.text.contains("is open on the server address 192.0.2.10:"), "{}", panel.text);
        // whatever publishes the installer's port is what the core talks to as the installer, whatever its image
        let mut other = ct("someone", "nginx", None, None);
        other.ports = vec![port("", 9120, "tcp")];
        let f = findings(&[other], &ctx());
        assert_eq!((f[0].code, f[0].level, f[0].detail.as_deref()), (Code::InstallerPanelOpen, Level::Danger, Some("0.0.0.0:9120")));
        // the installer's agent publishing its port is as bad as the panel
        let mut agent = ct("komodo-periphery-1", "ghcr.io/moghtech/komodo-periphery:1", Some("komodo"), Some("periphery"));
        agent.ports = vec![port("0.0.0.0", 8120, "tcp")];
        let f = findings(&[agent], &ctx());
        assert_eq!((f[0].code, f[0].level), (Code::InstallerPanelOpen, Level::Danger));
        assert!(f[0].text.starts_with("The agent of the app installer (Komodo Periphery) accepts connections on all addresses of the server"), "{}", f[0].text);
    }

    #[test]
    fn a_published_port_of_a_store_app_bypasses_the_common_entrance() {
        let mut plex = ct("plex-plex-1", "plexinc/pms-docker", Some("plex"), Some("plex"));
        // what a user override can add: the IPv4 and IPv6 wildcards of one port, a UDP port, one on loopback
        plex.ports = vec![port("0.0.0.0", 32400, "tcp"), port("::", 32400, "tcp"), port("0.0.0.0", 1900, "udp"), port("127.0.0.1", 8080, "tcp"), port("::1", 8081, "tcp")];
        let mut db = ct("komodo-postgres-1", "ghcr.io/ferretdb/postgres-documentdb", Some("komodo"), Some("postgres"));
        db.ports = vec![port("::", 5432, "tcp")];
        db.env = vec![EnvName::from_entry("POSTGRES_PASSWORD=invented")];
        let f = findings(&[plex, db], &ctx());
        let plex_ports: Vec<_> = f.iter().filter(|x| x.subject == "plex-plex-1").collect();
        assert_eq!(plex_ports.iter().map(|x| (x.code, x.level, x.detail.as_deref().unwrap())).collect::<Vec<_>>(),
            vec![(Code::PortPublished, Level::Warn, "0.0.0.0:1900/udp"), (Code::PortPublished, Level::Warn, "0.0.0.0:32400")], "on loopback it is no finding; IPv4 and IPv6 are one");
        assert_eq!(plex_ports[1].text, "App plex opens port 32400 on all addresses of the server, bypassing the shared entrance: connections to it are direct, past HTTPS and the platform's rules. Take the publishing of the port out of the app's settings.");
        // the installer's database is not the installer: its port is an ordinary one, and it is a platform container
        let pg = find(&f, Code::PortPublished, "komodo-postgres-1").unwrap();
        assert_eq!(pg.detail.as_deref(), Some("[::]:5432"), "IPv6 alone is shown as IPv6");
        assert!(pg.text.starts_with("Container komodo-postgres-1 opens port 5432 on all addresses of the server"), "{}", pg.text);
        assert_eq!(find(&f, Code::SecretsInEnv, "komodo-postgres-1").unwrap().detail.as_deref(), Some("POSTGRES_PASSWORD"));
        // two concrete addresses of one port: one finding that names both
        let mut two = ct("x", "busybox", None, None);
        two.ports = vec![port("192.0.2.7", 53, "udp"), port("2001:db8::7", 53, "udp"), port("192.0.2.7", 53, "tcp")];
        let f = findings(&[two], &ctx());
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(f[0].detail.as_deref(), Some("192.0.2.7:53, 192.0.2.7:53/udp, [2001:db8::7]:53/udp"));
        assert!(f[0].text.contains("on the server addresses 192.0.2.7, [2001:db8::7]"), "{}", f[0].text);
    }

    #[test]
    fn whoever_else_holds_the_socket_is_danger() {
        let mut portainer = ct("portainer-portainer-1", "portainer/portainer-ce", Some("dozzle"), None);
        portainer.binds = vec!["/run/docker.sock".into()];
        let mut stranger = ct("miner", "example/miner", None, None);
        stranger.binds = vec!["/var/run/".into()];
        let mut root = ct("backup", "example/backup", None, None);
        root.binds = vec!["/".into(), "/srv".into()];
        let mut near = ct("logs", "example/logs", None, None);
        near.binds = vec!["/var".into(), "/var/run/docker.sock.bak".into(), "/run/user".into()];
        let f = findings(&[portainer, stranger, root, near], &ctx());
        let app = find(&f, Code::SocketHolder, "portainer-portainer-1").unwrap();
        assert_eq!((app.level, app.detail.as_deref()), (Level::Danger, Some("/run/docker.sock")));
        assert_eq!(app.text, "App dozzle holds the server's Docker socket — this is full access to the server. The permission for it is shown in the app's passport.");
        let s = find(&f, Code::SocketHolder, "miner").unwrap();
        assert_eq!((s.level, s.detail.as_deref()), (Level::Danger, Some("/var/run/")), "a directory with the socket is the same socket");
        assert!(s.text.starts_with("Container miner holds the server's Docker socket"), "{}", s.text);
        assert_eq!(find(&f, Code::SocketHolder, "backup").unwrap().detail.as_deref(), Some("/"));
        assert!(find(&f, Code::SocketHolder, "logs").is_none(), "/var, a file beside it and another directory in /run are no socket: {f:#?}");
        // the proxy is told by its image even off its network; Periphery is told by its image or its service
        let mut proxy = ct("old-proxy", "tecnativa/docker-socket-proxy:latest", None, None);
        proxy.binds = vec!["/var/run/docker.sock".into()];
        let mut agent = ct("periphery", "example.org/mirror/agent:2", Some("komodo"), Some("periphery-komodo"));
        agent.binds = vec!["/var/run/docker.sock".into()];
        let f = findings(&[proxy, agent], &ctx());
        assert_eq!(find(&f, Code::SocketHolder, "old-proxy").unwrap().level, Level::Warn);
        assert_eq!(find(&f, Code::SocketHolder, "periphery").unwrap().level, Level::Info);
        // a socket somewhere else: a directory above its real path holds it, its other spellings by the file
        let c = Ctx { socket_real: "/srv/docker/run/docker.sock".into(), socket_aliases: vec!["/var/run/docker.sock".into(), "/srv/docker/run/docker.sock".into()], ..ctx() };
        assert_eq!(socket_sources(&["/srv/docker".into(), "/srv".into(), "/var/run".into(), "/srv/docker/run/other.sock".into()], &c), vec!["/srv", "/srv/docker", "/var/run"]);
    }

    #[test]
    fn the_legacy_proxy_with_nobody_attached_is_only_information() {
        let s: Vec<Container> = stand().into_iter().filter(|c| !c.networks.iter().any(|n| n == "cloudos-docker-ro-net") || c.name == "cloudos-docker-ro").collect();
        let f = findings(&s, &ctx());
        let legacy = find(&f, Code::LegacyDockerProxy, "cloudos-docker-ro").unwrap();
        assert_eq!((legacy.level, legacy.detail.as_deref()), (Level::Info, None));
        assert_eq!(legacy.text, "The old shared Docker proxy is running, but no container is connected to it: it can be stopped.");
        // no proxy running: nothing about it, whoever is left on its network
        let s: Vec<Container> = stand().into_iter().filter(|c| c.name != "cloudos-docker-ro").collect();
        assert!(!findings(&s, &ctx()).iter().any(|x| x.code == Code::LegacyDockerProxy));
    }

    /// Part C: the apps still set up for the legacy proxy are named whether their containers run now or not, and with the
    /// proxy gone they are information; what the core accepted from the host on the owner's behalf is shown (a warning when
    /// it holds a danger); the installer's agent holding the installer's own secrets is a warning that says why.
    #[test]
    fn legacy_apps_the_cores_own_acceptance_and_the_installers_secrets_are_told() {
        let c = Ctx { legacy_apps: ["dozzle", "uptime-kuma"].iter().map(|s| s.to_string()).collect(), ..ctx() };
        let f = findings(&stand(), &c);
        let legacy = find(&f, Code::LegacyDockerProxy, "cloudos-docker-ro").unwrap();
        assert_eq!((legacy.level, legacy.detail.as_deref()), (Level::Warn, Some("dozzle, dozzle-dozzle-1, uptime-kuma, uptime-kuma-app-1")));
        assert!(legacy.text.contains("containers connected to it: 2") && legacy.text.contains("Apps still set up for it: dozzle, uptime-kuma."), "{}", legacy.text);
        // nobody attached right now: still a warning — the apps attach when they run
        let s: Vec<Container> = stand().into_iter().filter(|x| !x.networks.iter().any(|n| n == "cloudos-docker-ro-net") || x.name == "cloudos-docker-ro").collect();
        let f = findings(&s, &c);
        let legacy = find(&f, Code::LegacyDockerProxy, "cloudos-docker-ro").unwrap();
        assert_eq!((legacy.level, legacy.detail.as_deref()), (Level::Warn, Some("dozzle, uptime-kuma")));
        assert!(legacy.text.contains("will connect when they start"), "{}", legacy.text);
        // the proxy does not run: the apps see no Docker until they are reinstalled — information
        let s: Vec<Container> = stand().into_iter().filter(|x| x.name != "cloudos-docker-ro").collect();
        let f = findings(&s, &c);
        let legacy = find(&f, Code::LegacyDockerProxy, "cloudos-docker-ro").unwrap();
        assert_eq!((legacy.level, legacy.detail.as_deref()), (Level::Info, Some("dozzle, uptime-kuma")));
        assert!(legacy.text.starts_with("The old shared Docker proxy does not work, and the apps dozzle, uptime-kuma"), "{}", legacy.text);
        assert!(!findings(&s, &ctx()).iter().any(|x| x.code == Code::LegacyDockerProxy), "no proxy, no app on it: nothing");
        // the core's own acceptance
        let c = Ctx { host_access_legacy: vec![LegacyAccess { app: "netdata".into(), accepted: vec!["host_pid".into(), "privileged".into()], danger: true }, LegacyAccess { app: "beszel".into(), accepted: vec!["host_network".into()], danger: false }], ..ctx() };
        let f = findings(&[], &c);
        assert_eq!(f.iter().map(|x| (x.code, x.level, x.subject.as_str(), x.detail.as_deref())).collect::<Vec<_>>(), vec![(Code::HostAccessLegacy, Level::Warn, "netdata", Some("host_pid, privileged")), (Code::HostAccessLegacy, Level::Info, "beszel", Some("host_network"))]);
        assert!(f[0].text.starts_with("App netdata was installed before the check of host access, and the core itself allowed it what it already had (permissions: 2), and some of it equals full access to the server."), "{}", f[0].text);
        assert_eq!(serde_json::to_value(Code::HostAccessLegacy).unwrap(), serde_json::json!("host_access_legacy"));
        // the installer's agent with the installer's secrets: a warning; with others only, or another container: information
        let agent = |env: &[&str]| { let mut a = ct("komodo-periphery-1", "ghcr.io/moghtech/komodo-periphery:2", Some("komodo"), Some("periphery")); a.env = env.iter().map(|e| EnvName::from_entry(e)).collect(); a };
        let f = findings(&[agent(&["KOMODO_INIT_ADMIN_PASSWORD=invented", "PERIPHERY_PASSKEYS=invented", "TZ=Etc/UTC"])], &ctx());
        let s = find(&f, Code::SecretsInEnv, "komodo-periphery-1").unwrap();
        assert_eq!((s.level, s.detail.as_deref()), (Level::Warn, Some("KOMODO_INIT_ADMIN_PASSWORD, PERIPHERY_PASSKEYS")));
        assert!(s.text.contains("${KOMODO_INIT_ADMIN_PASSWORD}") && s.text.contains("(installer_env)") && s.text.contains("split the installer's environment file"), "{}", s.text);
        assert_eq!(find(&findings(&[agent(&["GIT_TOKEN=invented"])], &ctx()), Code::SecretsInEnv, "komodo-periphery-1").unwrap().level, Level::Info);
        assert_eq!(find(&findings(&stand(), &ctx()), Code::SecretsInEnv, "komodo-core-1").unwrap().level, Level::Info, "the panel keeps them by design; the agent hands them on");
        assert!(!serde_json::to_string(&f).unwrap().contains("invented"));
    }

    #[test]
    fn the_report_is_ordered_danger_first_and_says_each_thing_once() {
        let mut s = stand();
        s.extend(stand());   // the same containers twice (a list that repeats itself)
        let mut app = ct("plex-plex-1", "plexinc/pms-docker", Some("plex"), None);
        app.ports = vec![port("0.0.0.0", 32400, "tcp")];
        app.binds = vec!["/var/run/docker.sock".into()];
        s.insert(0, app);
        let f = findings(&s, &ctx());
        let levels: Vec<Level> = f.iter().map(|x| x.level).collect();
        let mut sorted = levels.clone();
        sorted.sort();
        assert_eq!(levels, sorted, "{f:#?}");
        let keys: Vec<(Code, &str, Option<&str>)> = f.iter().map(|x| (x.code, x.subject.as_str(), x.detail.as_deref())).collect();
        assert_eq!(keys, vec![
            (Code::InstallerPanelOpen, "komodo-core-1", Some("0.0.0.0:9120")),
            (Code::SocketHolder, "plex-plex-1", Some("/var/run/docker.sock")),
            (Code::SocketHolder, "cloudos-docker-ro", Some("/var/run/docker.sock")),
            (Code::PortPublished, "plex-plex-1", Some("0.0.0.0:32400")),
            (Code::LegacyDockerProxy, "cloudos-docker-ro", Some("dozzle-dozzle-1, uptime-kuma-app-1")),
            (Code::SocketHolder, "komodo-periphery-1", Some("/var/run/docker.sock")),
            (Code::SecretsInEnv, "cloudos-coder-coder-1", Some("CODER_PG_CONNECTION_URL")),
            (Code::SecretsInEnv, "komodo-core-1", Some("KOMODO_DATABASE_PASSWORD, KOMODO_INIT_ADMIN_PASSWORD, KOMODO_JWT_SECRET, KOMODO_WEBHOOK_SECRET")),
            (Code::SecretsInEnv, "komodo-ferretdb-1", Some("FERRETDB_POSTGRESQL_URL")),
        ]);
        assert_eq!(counts(&f), ExposureCounts { danger: 2, warn: 3 });
        assert_eq!(counts(&[]), ExposureCounts::default());
        let j = serde_json::to_value(&f[0]).unwrap();
        assert_eq!(j, serde_json::json!({ "code": "installer_panel_open", "level": "danger", "subject": "komodo-core-1", "detail": "0.0.0.0:9120", "text": f[0].text }));
        assert_eq!(serde_json::to_value(counts(&f)).unwrap(), serde_json::json!({ "danger": 2, "warn": 3 }));
    }

    /// An app installed with `route.mode: path` is not served by the edge any more — a warning that says why and what to
    /// do, one per app, from the core's own records (the stored manifest, the one the edge renders from).
    #[tokio::test]
    async fn an_app_installed_with_a_path_route_is_told_as_not_served() {
        let f = findings(&[], &Ctx { path_apps: vec!["grafana".into(), "wiki".into()], ..ctx() });
        assert_eq!(f.iter().map(|x| (x.code, x.level, x.subject.as_str(), x.detail.as_deref())).collect::<Vec<_>>(), vec![(Code::PathAppNotServed, Level::Warn, "grafana", Some("route.mode: path")), (Code::PathAppNotServed, Level::Warn, "wiki", Some("route.mode: path"))]);
        for part in ["App grafana is installed with the route path", "(/apps/grafana/)", "everything your session in the panel can do", "no longer opens it", "route.mode to port in its manifest and reinstall it"] { assert!(f[0].text.contains(part), "{part}: {}", f[0].text); }
        assert_eq!(counts(&f), ExposureCounts { danger: 0, warn: 2 });
        assert_eq!(serde_json::to_value(Code::PathAppNotServed).unwrap(), serde_json::json!("path_app_not_served"));
        assert!(findings(&[], &ctx()).is_empty(), "no such app: nothing");
        // gathered from the installed apps
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let app = |name: &str, mode: &str| crate::model::AppState { name: name.into(), manifest: serde_yaml_ng::from_str(&format!("name: {name}\nroute: {{ mode: {mode} }}\n")).unwrap(), port: None, komodo_stack_id: None, installed_at: String::new() };
        for a in [app("wiki", "path"), app("gitea", "port"), app("grafana", "path")] { s.store.upsert_app(&a).unwrap(); }
        assert_eq!(s.exposure_path_apps().unwrap(), vec!["grafana".to_string(), "wiki".to_string()]);
    }

    #[test]
    fn secret_names_are_matched_word_by_word() {
        for n in ["KOMODO_DATABASE_PASSWORD", "KOMODO_INIT_ADMIN_PASSWORD", "MYSQL_ROOT_PASSWORD", "DB_PASSWD", "SMTP_PASS", "DB_PWD", "KOMODO_JWT_SECRET", "OIDC_CLIENT_SECRETS",
                  "GITHUB_TOKEN", "APITOKEN", "KOMODO_PASSKEY", "PERIPHERY_PASSKEYS", "GPG_PASSPHRASE", "OPENAI_API_KEY", "SERVICE_APIKEY", "KOMODO_PRIVATE_KEY", "SSH_PRIVATEKEY",
                  "CLOUDD_KOMODO_KEY", "AWS_SECRET_ACCESS_KEY", "ENCRYPTION_KEYS", "KEY", "secret_key_base", "rootpassword"] {
            assert!(secret_name(n), "{n} is a secret");
        }
        for n in ["KOMODO_PERIPHERY_PUBLIC_KEY", "PERIPHERY_CORE_PUBLIC_KEYS", "SSL_KEY_FILE", "KOMODO_JWT_SECRET_FILE", "POSTGRES_PASSWORD_FILE", "TLS_KEY_PATH", "SECRETS_DIR",
                  "CODER_MAX_TOKEN_LIFETIME", "KOMODO_JWT_TTL", "PASSWORD_MIN_LENGTH", "TOKEN_URL", "PASSWORD_AUTH", "TOKENIZER_MODEL", "MONKEY", "KEYCLOAK_ADMIN", "AWS_ACCESS_KEY_ID",
                  "KOMODO_DATABASE_USERNAME", "PATH", "HOME", "KEY_PREFIX", "", "_"] {
            assert!(!secret_name(n), "{n} is no secret");
        }
        // a URL with a password is told by its value — and only the answer is kept
        assert!(EnvName::from_entry("DATABASE_URL=postgres://u:p@db:5432/x?sslmode=disable").secret());
        assert!(EnvName::from_entry("X=mongodb://admin:admin@ferretdb:27017").secret());
        assert!(!EnvName::from_entry("X=https://user@example.org/").secret(), "without a password");
        assert!(!EnvName::from_entry("X=https://example.org/?q=a:b@c").secret());
        assert!(!EnvName::from_entry("PATH=/usr/bin:/bin").secret());
        assert!(!EnvName::from_entry("NOVALUE").secret());
        assert_eq!(EnvName::from_entry("A=b=c").name(), "A");
        // a secret's name over no secret: nothing at all, or the place of a file (the installer's agent as its image sets it)
        for e in ["PERIPHERY_PRIVATE_KEY=file:/config/keys/periphery.key", "KOMODO_JWT_SECRET=file:/run/secrets/jwt", "KOMODO_AWS_SECRET_ACCESS_KEY=", "DB_PASSWORD"] {
            assert!(!EnvName::from_entry(e).secret(), "{e}");
        }
        // anything else under such a name is the secret — a relative or empty path, a blank, text after the path, another scheme
        for e in ["PERIPHERY_PRIVATE_KEY=invented", "DB_PASSWORD=file:secret.txt", "DB_PASSWORD=file:", "DB_PASSWORD=file:/", "DB_PASSWORD=file:/run/s x", "DB_PASSWORD= ", "DB_PASSWORD=/run/secrets/db",
                  "DB_PASSWORD=FILE:/run/secrets/db", "DB_PASSWORD=file:///run/secrets/db\nreal",
                  // a path with a tail that can carry the secret itself
                  "DB_PASSWORD=file:/data/app.db?_auth_user=admin&_auth_pass=invented", "SQLITE_KEY=file:/data/app.db?key=invented", "TLS_KEY_PASSPHRASE=file:/k.pem:invented", "API_TOKEN=file:/x#invented",
                  "API_TOKEN=file:/x;invented", "API_TOKEN=file:/x@invented", "API_TOKEN=file:/x\u{200b}y", "API_TOKEN=file:/x%20y", "API_TOKEN=file:/x,invented"] {
            assert!(EnvName::from_entry(e).secret(), "{e}");
        }
        assert!(EnvName::from_entry("DATABASE_URL=postgres://u:p@db/x").secret() && !EnvName::from_entry("DATABASE_URL=").secret());
    }

    /// The adapter type carries facts, never a value of the environment: the field set is pinned (a new field breaks this
    /// test, and whoever adds it reads why), `EnvName` keeps only the name, and what comes out of an inspect full of values
    /// has none of them.
    #[test]
    fn the_facts_have_no_place_for_a_value() {
        let c = Container::default();
        let Container { name, image, project, service, ports, binds, networks, env } = c;
        let _: (String, String, Option<String>, Option<String>) = (name, image, project, service);
        let _: (Vec<Published>, Vec<String>, Vec<String>, Vec<EnvName>) = (ports, binds, networks, env);
        let Published { host_ip, port: number, proto } = port("0.0.0.0", 1, "tcp");
        let _: (String, u16, String) = (host_ip, number, proto);
        // an inspect as Docker gives it, values and all
        let inspect: ContainerInspectResponse = serde_json::from_value(serde_json::json!({
            "Name": "/komodo-core-1",
            "Config": { "Env": ["KOMODO_INIT_ADMIN_PASSWORD=val-admin-0", "KOMODO_DATABASE_URI=mongodb://admin:val-db-1@ferretdb:27017", "TZ=Etc/UTC", "EMPTY=", "TZ=Etc/UTC"],
                        "Labels": { "com.docker.compose.project": "komodo", "secret.label": "val-label-2" }, "Cmd": ["--password", "val-cmd-3"] }
        })).unwrap();
        let names = env_names(&inspect);
        assert_eq!(names.iter().map(|e| e.name()).collect::<Vec<_>>(), vec!["EMPTY", "KOMODO_DATABASE_URI", "KOMODO_INIT_ADMIN_PASSWORD", "TZ"]);
        assert_eq!(names.iter().filter(|e| e.secret()).count(), 2);
        let summary: ContainerSummary = serde_json::from_value(serde_json::json!({
            "Names": ["/komodo-core-1"], "Image": "ghcr.io/moghtech/komodo-core:2", "Command": "core --password val-cmd-4",
            "Labels": { "com.docker.compose.project": "komodo", "com.docker.compose.service": "core", "token": "val-label-5" },
            "Ports": [{ "IP": "0.0.0.0", "PrivatePort": 9120, "PublicPort": 9120, "Type": "tcp" }, { "PrivatePort": 9121, "Type": "tcp" }],
            "Mounts": [{ "Type": "bind", "Source": "/srv/apps/komodo", "Destination": "/x" }, { "Type": "volume", "Name": "keys", "Source": "/var/lib/docker/volumes/keys/_data", "Destination": "/config/keys" }],
            "NetworkSettings": { "Networks": { "komodo_default": { "IPAddress": "172.18.0.4" } } }
        })).unwrap();
        let mut c = from_summary(&summary).unwrap();
        c.env = names;
        assert_eq!((c.name.as_str(), c.project.as_deref(), c.service.as_deref()), ("komodo-core-1", Some("komodo"), Some("core")));
        assert_eq!(c.ports, vec![port("0.0.0.0", 9120, "tcp")], "the published ones alone");
        assert_eq!(c.binds, vec!["/srv/apps/komodo"], "the bind mounts of host directories alone, not the volumes");
        assert_eq!(c.networks, vec!["komodo_default"]);
        let seen = format!("{c:?}");
        assert!(!seen.contains("val-"), "{seen}");
        let report = serde_json::to_string(&findings(&[c], &ctx())).unwrap();
        assert!(!report.contains("val-") && report.contains("KOMODO_DATABASE_URI, KOMODO_INIT_ADMIN_PASSWORD"), "{report}");
        assert!(from_summary(&ContainerSummary::default()).is_none(), "no name — skipped");
        assert_eq!(url_port("http://127.0.0.1:9120"), Some(9120));
        assert_eq!(url_port("https://komodo.example"), Some(443));
        assert_eq!(url_port("not a url"), None);
    }

    #[test]
    fn loopback_is_told_from_everything_else() {
        for ip in ["127.0.0.1", "127.1.2.3", "::1", "[::1]", "::ffff:127.0.0.1"] { assert!(loopback(ip), "{ip}"); }
        for ip in ["", "0.0.0.0", "::", "[::]", "192.0.2.1", "100.64.0.1", "fe80::1", "localhost", "garbage"] { assert!(!loopback(ip), "{ip}"); }
    }

    /// The installer's agent holds the host's Docker socket and runs every stack's `docker compose`: a fresh install hands
    /// it its own variables only, never the panel's passwords. Upstream gives it the whole env file; the override drops
    /// that (`!override`: Compose joins lists across files otherwise) and names each variable — a bare name, filled from
    /// `--env-file`. Every PERIPHERY_* variable of the env template is named, each named one is in the template (one that
    /// is not would reach the agent empty), and none of them is a secret by its name.
    #[test]
    fn a_fresh_install_hands_the_installers_agent_its_own_variables_only() {
        use serde_yaml_ng::Value;
        let main: Value = serde_yaml_ng::from_str(include_str!("../../bootstrap/komodo/ferretdb.compose.yaml")).unwrap();
        let over: Value = serde_yaml_ng::from_str(include_str!("../../bootstrap/komodo/compose.override.yaml")).unwrap();
        assert_eq!(main["services"]["periphery"]["env_file"].as_str(), Some("./compose.env"), "upstream gives the agent the whole file — so it has to be replaced");
        assert!(main["services"]["periphery"].get("environment").is_none(), "upstream has no list of its own: ours is the only one");
        let agent = &over["services"]["periphery"];
        match &agent["env_file"] { Value::Tagged(t) if t.tag == "override" && t.value.as_sequence().is_some_and(|s| s.is_empty()) => {} other => panic!("env_file of the agent: {other:?}") }
        let named: Vec<&str> = agent["environment"].as_sequence().expect("a list of names").iter().map(|v| v.as_str().expect("a name without a value")).collect();
        let template: Vec<&str> = include_str!("../../bootstrap/komodo/compose.env.template").lines().filter_map(|l| l.split_once('=').map(|(k, _)| k)).filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')).collect();
        let own: Vec<&str> = template.iter().copied().filter(|k| k.starts_with("PERIPHERY_")).collect();
        assert!(own.len() >= 9 && template.iter().any(|k| k.starts_with("KOMODO_")), "{own:?}");
        for k in &own { assert!(named.contains(k), "{k} of the template will not reach the agent"); }
        for k in &named {
            assert!(k.starts_with("PERIPHERY_") || *k == "TZ", "{k}: not a variable of the agent");
            assert!(template.contains(k), "{k}: not in the template — the agent would get an empty value");
            assert!(!secret_name(k), "{k}: a secret by its name");
        }
        assert_eq!(named.len(), named.iter().collect::<std::collections::BTreeSet<_>>().len(), "without repeats");
        // the panel keeps its own file: nothing in the override touches its environment
        assert!(over["services"]["core"].get("env_file").is_none() && over["services"]["core"].get("environment").is_none());
        assert_eq!(main["services"]["core"]["env_file"].as_str(), Some("./compose.env"));
    }

    /// A fresh install starts no shared Docker proxy: the installer neither asks for its compose file nor brings it up,
    /// and the file is not shipped — an app that reads Docker gets its own view from the core. What the core knows about
    /// the old proxy (its name among the platform's projects, the finding of the report) stays for hosts installed
    /// earlier.
    #[test]
    fn a_fresh_install_starts_no_shared_docker_proxy() {
        let install = include_str!("../../bootstrap/install.sh");
        let code: String = install.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
        for gone in ["docker-proxy", "cloudos-docker-ro", "docker-socket-proxy"] { assert!(!code.contains(gone), "the installer still mentions {gone}"); }
        assert!(!std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../bootstrap/docker-proxy")).exists(), "the file of the old proxy is not shipped");
        assert!(!include_str!("../../bootstrap/update.sh").contains("docker-proxy"));
        assert!(crate::dockerview_svc::PLATFORM_PROJECTS.contains(&"cloudos-docker-proxy"), "the name stays one of the platform's: on hosts of before the proxy may still run");
    }

    /// A fresh install publishes nothing of the installer beyond loopback: the shipped main file binds the panel there by
    /// itself, the override the installer applies says the same, no other service of the project publishes a port (the
    /// agent connects out to the core), and the installer stops when what came up is open all the same.
    #[test]
    fn a_fresh_install_publishes_the_installer_on_loopback_only() {
        use serde_yaml_ng::Value;
        let main: Value = serde_yaml_ng::from_str(include_str!("../../bootstrap/komodo/ferretdb.compose.yaml")).unwrap();
        let over: Value = serde_yaml_ng::from_str(include_str!("../../bootstrap/komodo/compose.override.yaml")).unwrap();
        let strs = |v: &[Value]| v.iter().map(|p| p.as_str().map(String::from).unwrap_or_else(|| format!("{p:?}"))).collect::<Vec<_>>();
        let base = |svc: &str| main["services"][svc]["ports"].as_sequence().map(|s| strs(s)).unwrap_or_default();
        // Compose's merge of `ports`: the lists are joined, `!override` replaces, `!reset` removes
        let merged = |svc: &str| match over.get("services").and_then(|s| s.get(svc)).and_then(|s| s.get("ports")) {
            None => base(svc),
            Some(Value::Tagged(t)) if t.tag == "override" => strs(t.value.as_sequence().unwrap()),
            Some(Value::Tagged(t)) if t.tag == "reset" => vec![],
            Some(Value::Sequence(s)) => base(svc).into_iter().chain(strs(s)).collect(),
            Some(other) => panic!("{svc}: ports {other:?}"),
        };
        assert_eq!(base("core"), vec!["127.0.0.1:9120:9120"], "the main file itself binds the panel to localhost");
        assert_eq!(merged("core"), vec!["127.0.0.1:9120:9120"]);
        let services: Vec<String> = main["services"].as_mapping().unwrap().keys().filter_map(|k| k.as_str().map(String::from)).collect();
        assert_eq!(services, vec!["postgres", "ferretdb", "core", "periphery"]);
        for svc in services.iter().filter(|s| *s != "core") { assert!(merged(svc).is_empty(), "{svc} publishes nothing: {:?}", merged(svc)); }
        assert!(over["services"].as_mapping().unwrap().keys().all(|k| services.iter().any(|s| k.as_str() == Some(s))), "the override adds no new services");
        // the installer applies both files and then checks what came up
        let install = include_str!("../../bootstrap/install.sh");
        assert!(install.contains("docker compose -p komodo --env-file compose.env -f ferretdb.compose.yaml -f compose.override.yaml up -d)\n  local open; open=\"$(komodo_open_ports)\"\n  [[ -z \"$open\" ]] || die "));
        let at = install.find("komodo_open_ports() {").unwrap();
        let func = &install[at..at + install[at..].find("\n}\n").unwrap() + 3];
        let run = |containers: &str, ports: &str| {
            let stub = format!("docker() {{ case \"$1\" in ps) [[ \"$*\" == 'ps -q --filter label=com.docker.compose.project=komodo' ]] && printf '{containers}' ;; port) case \"$2\" in {ports} esac ;; esac; }}");
            let out = std::process::Command::new("bash").args(["--noprofile", "--norc", "-c", &format!("set -Eeuo pipefail\n{func}{stub}\nkomodo_open_ports")]).env_clear().env("PATH", "/usr/bin:/bin").output().unwrap();
            (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
        };
        // a container gone between the two calls does not end the look at the others
        let ports = "core) printf '9120/tcp -> 0.0.0.0:9120\\n9120/tcp -> [::]:9120\\n' ;; local) printf '9120/tcp -> 127.0.0.1:9120\\n5432/tcp -> [::1]:5432\\n' ;; agent) ;; gone) return 1 ;;";
        assert_eq!(run("gone\\ncore\\nlocal\\nagent\\n", ports), (Some(0), "0.0.0.0:9120\n[::]:9120\n".to_string()));
        assert_eq!(run("local\\nagent\\ngone\\n", ports), (Some(0), String::new()), "loopback alone — nothing");
        assert_eq!(run("", ports), (Some(0), String::new()));
    }

    /// The core gathers the facts itself: one list call, an inspect of the platform containers only (never of a Store app),
    /// the report reused within a minute; a Docker that does not answer leaves the status without counts.
    #[tokio::test]
    async fn the_service_lists_once_and_inspects_only_platform_containers() {
        use axum::response::IntoResponse;
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        // no Docker at all: no counts, and the status does not fail on it — it just has no `exposure`
        assert_eq!(s.exposure_counts().await, None);
        assert!(s.exposure_report().await.is_err());
        let st = s.status().await.unwrap();
        assert_eq!(st.exposure, None);
        assert!(serde_json::to_value(&st).unwrap().get("exposure").is_none());
        let _ = std::fs::remove_file(d.path().join("docker.sock"));
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let l = tokio::net::UnixListener::bind(d.path().join("docker.sock")).unwrap();
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let seen = seen.clone();
            async move {
                let p = uri.path().to_string();
                seen.lock().unwrap().push(p.split_once("/containers/").map(|(_, r)| r.to_string()).unwrap_or(p.clone()));
                let body = |v: serde_json::Value| axum::Json(v).into_response();
                if p.ends_with("/containers/json") {
                    return body(serde_json::json!([
                        { "Id": "a", "Names": ["/komodo-core-1"], "Image": "ghcr.io/moghtech/komodo-core:2", "Labels": { "com.docker.compose.project": "komodo", "com.docker.compose.service": "core" },
                          "Ports": [{ "IP": "0.0.0.0", "PrivatePort": 9120, "PublicPort": 9120, "Type": "tcp" }, { "IP": "::", "PrivatePort": 9120, "PublicPort": 9120, "Type": "tcp" }] },
                        { "Id": "b", "Names": ["/plex-plex-1"], "Image": "plexinc/pms-docker", "Labels": { "com.docker.compose.project": "plex" },
                          "Ports": [{ "IP": "0.0.0.0", "PrivatePort": 32400, "PublicPort": 32400, "Type": "tcp" }] },
                        { "Id": "c", "Names": ["/gone"], "Image": "busybox" }
                    ]));
                }
                if p.ends_with("/containers/komodo-core-1/json") { return body(serde_json::json!({ "Config": { "Env": ["KOMODO_INIT_ADMIN_PASSWORD=invented-admin"] } })) }
                if p.ends_with("/containers/plex-plex-1/json") { return body(serde_json::json!({ "Config": { "Env": ["PLEX_CLAIM_TOKEN=invented-claim"] } })) }
                (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "message": "no such container" }))).into_response()
            }
        });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        let m: crate::model::AppManifest = serde_yaml_ng::from_str("name: plex\n").unwrap();
        s.store.upsert_app(&crate::model::AppState { name: "plex".into(), manifest: m, port: None, komodo_stack_id: None, installed_at: String::new() }).unwrap();
        let r = s.exposure_report().await.unwrap();
        let keys: Vec<(Code, &str)> = r.findings.iter().map(|f| (f.code, f.subject.as_str())).collect();
        // a test core runs its loopback key in `report`: the core's API is open on loopback (no container in the host network);
        // its panel login is off, as on every installation until the owner turns it on
        assert_eq!(keys, vec![(Code::InstallerPanelOpen, "komodo-core-1"), (Code::PanelLoginOff, "cloudd"), (Code::CoreApiOpen, "cloudd"), (Code::PortPublished, "plex-plex-1"), (Code::SecretsInEnv, "komodo-core-1")]);
        assert!(r.findings[3].text.starts_with("App plex opens port 32400"), "{}", r.findings[3].text);
        assert!(!serde_json::to_string(&r).unwrap().contains("invented"));
        assert_eq!(*asked.lock().unwrap(), vec!["json", "komodo-core-1/json", "gone/json"], "a Store app is not opened");
        // within a minute the same report, no new requests
        assert_eq!(s.exposure_counts().await, Some(ExposureCounts { danger: 1, warn: 3 }));
        assert_eq!(s.exposure_report().await.unwrap(), r);
        // … and who asks in another language within that minute reads it in theirs
        let es = crate::i18n::within((crate::i18n::Lang::Es, false), s.exposure_report()).await.unwrap();
        assert!(es.checked_at == r.checked_at && es.findings.iter().zip(&r.findings).all(|(a, b)| (a.code, &a.subject) == (b.code, &b.subject) && a.text != b.text && !a.text.contains(|c: char| ('\u{400}'..='\u{4ff}').contains(&c))), "{es:?}");
        assert_eq!(asked.lock().unwrap().len(), 3);
        // the same through the API: the report, the counts in the status, the route in the OpenAPI document
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let api = crate::api::router(s.clone());
        tokio::spawn(async move { axum::serve(l, api).await.unwrap(); });
        let get = |p: &str| { let u = format!("{base}{p}"); async move { let r = reqwest::get(u).await.unwrap(); (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap()) } };
        let (code, body) = get("/api/system/exposure").await;
        assert_eq!(code, 200);
        assert_eq!(body["findings"][0], serde_json::json!({ "code": "installer_panel_open", "level": "danger", "subject": "komodo-core-1", "detail": "0.0.0.0:9120", "text": r.findings[0].text }));
        assert_eq!(body["checked_at"], serde_json::json!(r.checked_at));
        let (code, body) = get("/api/status").await;
        assert_eq!((code, &body["exposure"]), (200, &serde_json::json!({ "danger": 1, "warn": 3 })));
        let (_, doc) = get("/api/openapi.json").await;
        assert!(doc["paths"]["/api/system/exposure"]["get"].is_object() && doc["components"]["schemas"]["ExposureCounts"].is_object() && doc["components"]["schemas"]["Finding"].is_object());
    }
}
