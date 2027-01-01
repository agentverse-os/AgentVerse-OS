//! Host-access passport: what a compose file asks from the host beyond an ordinary container. The compose that is deployed
//! is the only source of truth — not the manifest, not the importer's promises. A deliberate checklist over the compose
//! specification, short and long syntaxes both; a shape the checklist does not know becomes an item, never a silent pass
//! (fail closed). Every field is read the way Compose reads it: the whole text interpolated first, then split and judged.
//! Pure: no files, no Docker, no Service — the caller hands in the stack env and what is the app's own (`Ctx`); the core's
//! gate (`hostaccess_svc.rs`) refuses a deploy while `blocking` is not empty.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

/// How much an item gives away: `danger` — control of the host or reading everything on it; `warn` — reaching beyond the
/// app's own sandbox; `info` — shown, never blocks. The declaration order is the passport order (danger first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Danger,
    Warn,
    Info,
}

/// One thing a compose asks. `key` (`code`, or `code:detail` when there is a detail) is what the owner accepts; `service` —
/// the compose services that ask it, sorted and joined with ", " (empty for a top-level declaration no service uses);
/// `detail` — foreign text: a path, a capability, a device, a network name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Item {
    pub key: String,
    pub code: String,
    pub level: Level,
    pub service: String,
    pub detail: Option<String>,
}

/// The codes and the plain words the core says for each (the 409, events, the CLI): the contract's codes plus the
/// ones the checklist needed beyond it.
pub const CODES: &[(&str, crate::i18n::Text)] = &[
    ("privileged", text!("full access to the host (privileged)")),
    ("docker_socket", text!("control of the host's Docker (the Docker socket)")),
    ("host_root", text!("the whole file system of the host")),
    ("host_system_path", text!("host system directory")),
    ("host_path", text!("host directory")),
    ("host_network", text!("host network")),
    ("host_pid", text!("host processes")),
    ("host_ipc", text!("shared memory of the host")),
    ("host_userns", text!("host users without isolation")),
    ("host_cgroup", text!("host resource groups")),
    ("shared_namespace", text!("a namespace shared with a container outside the app")),
    ("device", text!("host device")),
    ("capability", text!("special kernel permission")),
    ("unconfined", text!("kernel protection turned off")),
    ("runtime", text!("special container runtime")),
    ("foreign_network", text!("foreign network")),
    ("foreign_volume", text!("foreign volume")),
    ("published_port", text!("port on the host addresses")),
    ("build", text!("image build on the host")),
    ("docker_read", text!("reading Docker through the core")),
    ("gpu", text!("graphics card")),
    ("sysctl", text!("kernel setting inside the container")),
    ("foreign_file", text!("a file that Compose reads by itself and the core does not see (with your consent it goes as it is, and Compose fills it in from the installer's environment)")),
    ("unknown", text!("a setting that the core does not know or cannot read the way Compose does (with your consent the reference to a variable becomes empty)")),
    ("installer_env", text!("an environment variable of the installer (its passwords and keys are there); the core does not pass it on — with your consent it puts an empty value or the default one")),
    ("legacy_docker_proxy", text!("the old shared Docker proxy: it shows the environment, that is the passwords, of every container on the host")),
    ("nested_bind", text!("a directory inside another directory of the app that is open for writing: the app can swap it for a link to any path on the host")),
    ("log_driver", text!("the host sends the app's log over the network")),
    ("network_setting", text!("special network settings of the app: addresses and routing rules of the host")),
    ("container_name", text!("a container name that can take the place of a container of the platform or of another app")),
    ("network_alias", text!("a name in the shared network under which the app can receive requests meant for others")),
    ("platform_label", text!("a label by which the platform recognises its own containers")),
];

/// Image repositories the platform runs (`*` at the end: any repository with this start): the edge and every project gate
/// (`caddy`, `docker.rs` GATE_IMAGE), the installer and its database, the read-only proxy, Coder and its database
/// (`bootstrap/`).
pub const PLATFORM_IMAGES: &[&str] = &["caddy", "ghcr.io/moghtech/komodo-*", "ghcr.io/ferretdb/*", "tecnativa/docker-socket-proxy", "ghcr.io/coder/coder", "postgres"];
/// Container names the platform uses or will use: the project gates (`gate-<project>`), the edge and the proxy (`cloudos-*`),
/// the installer's (project `komodo`), Coder's (`coder*`, `01-coder-incus-*`) and the older edge project's.
pub const PLATFORM_CONTAINERS: &[&str] = &["gate-*", "cloudos-*", "komodo*", "coder*", "01-coder-incus*", "03-edge*"];
/// Compose project names of the platform's own stacks (`bootstrap/install.sh` `-p …`, the older names).
pub const PLATFORM_PROJECTS: &[&str] = &["komodo", "cloudos-*", "coder", "01-coder-incus", "03-edge"];
/// Docker networks of the platform: the core's (`cloudos-*`: egress, shared, the old proxy's), the installer's, Coder's, the
/// edge's, the project gates' macvlans.
pub const PLATFORM_NETWORKS: &[&str] = &["cloudos-*", "komodo_*", "komodo-*", "coder-net", "cloudos-coder_*", "01-coder-incus_*", "03-edge_*", "mv-net-*"];

/// What tells the app's own from foreign: the app, its data directory as the stack env names it, the env itself.
pub struct Ctx<'a> {
    pub app: &'a str,
    /// `${APP_DATA_DIR}`: binds at or below it are the app's own.
    pub data_dir: PathBuf,
    /// The root of every app's data (`cfg.apps_data_dir`): binding it or anything above it reads every app.
    pub apps_root: PathBuf,
    /// The core's and the installer's directories: binding one of them, anything inside or anything above it is danger.
    pub core_dirs: Vec<PathBuf>,
    /// Sockets that control the host's containers beyond the well-known names (the core's `docker_socket`).
    pub sockets: Vec<PathBuf>,
    /// External networks that are legitimately the app's: `<app>-net`, the networks of linked providers, the shared app
    /// network. Never the old read-only proxy's network.
    pub networks: Vec<String>,
    /// The app's own directory of the core's Docker broker: a bind of exactly it is `docker_read`.
    pub docker_view_dir: Option<PathBuf>,
    /// The directory with the edge CA's public root (`edgeca`, `${EDGE_CA_DIR}`): a read-only mount of exactly it is no
    /// item — it holds one certificate that every device of the owner trusts already. Writable it is a directory of the core
    /// like any other: the app could replace the root other apps trust.
    pub edge_ca_dir: Option<PathBuf>,
    /// The stack env for `${VAR}` (None — not in the env).
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// Where a path really leads on this host (links resolved). Binds inside the data directory are checked with it: the
    /// app writes that directory and may leave a link to `/` there for its next deploy. None — lexical only.
    pub realpath: Option<&'a dyn Fn(&Path) -> Option<PathBuf>>,
    /// Image repositories of the platform (`PLATFORM_IMAGES`): a build tagged with one is danger.
    pub platform_images: Vec<String>,
    /// Container names of the platform (`PLATFORM_CONTAINERS`): a `container_name` taking one is danger.
    pub platform_containers: Vec<String>,
    /// Compose projects of the platform (`PLATFORM_PROJECTS`): a top-level `name:` naming one is danger.
    pub platform_projects: Vec<String>,
    /// Networks of the platform (`PLATFORM_NETWORKS`): joining one is danger.
    pub platform_networks: Vec<String>,
    /// The core's loopback listener asks every caller for the install key (`CLOUDD_LOOPBACK_KEY=enforce`). Not enforced —
    /// an app in the host network drives the whole core API from there, so `host_network` is danger; enforced — warn.
    pub loopback_key_enforced: bool,
    /// Apps whose containers hold a view of the core's Docker broker (their compose projects): sharing the process namespace
    /// with one of them reaches its view through `/proc/<pid>/root`.
    pub docker_readers: Vec<String>,
}

impl<'a> Ctx<'a> {
    /// The minimum: the data directory `<apps_root>/<app>`, its own network `<app>-net`, the platform's names by default.
    pub fn new(app: &'a str, apps_root: &Path, env: &'a dyn Fn(&str) -> Option<String>) -> Self {
        let owned = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Self {
            app, data_dir: apps_root.join(app), apps_root: apps_root.to_path_buf(), core_dirs: vec![], sockets: vec![], networks: vec![format!("{app}-net")], docker_view_dir: None, edge_ca_dir: None, env, realpath: None,
            platform_images: owned(PLATFORM_IMAGES), platform_containers: owned(PLATFORM_CONTAINERS), platform_projects: owned(PLATFORM_PROJECTS), platform_networks: owned(PLATFORM_NETWORKS),
            loopback_key_enforced: false, docker_readers: vec![],
        }
    }
}

/// `name` is one of `patterns` (a pattern ending with `*` is a start).
fn matches_any(name: &str, patterns: &[String]) -> bool { patterns.iter().any(|p| match p.strip_suffix('*') { Some(pre) => name.starts_with(pre), None => name == p }) }

/// The plain words for a code (its own name when the core has none).
pub fn describe(code: &str) -> &str { CODES.iter().find(|(c, _)| *c == code).map(|(_, t)| t.now()).unwrap_or(code) }

/// What of `items` the owner has not accepted yet and that is not `info`: while this is not empty nothing deploys.
/// The accepted keys are looked up in a set: both lists can be long.
pub fn blocking(items: &[Item], accepted: &[String]) -> Vec<Item> {
    let accepted: HashSet<&str> = accepted.iter().map(String::as_str).collect();
    items.iter().filter(|i| i.level != Level::Info && !accepted.contains(i.key.as_str())).cloned().collect()
}

/// A deploy refused because of `missing` (the core's 409 `host_access_required`). Kept typed inside `anyhow` so the API
/// finds it by type, never by its text.
#[derive(Debug, Clone)]
pub struct HostAccessRequired {
    pub app: String,
    pub missing: Vec<Item>,
}

/// `code` of the 409 body beside `error` and `missing`.
pub const REQUIRED_CODE: &str = "host_access_required";

impl std::fmt::Display for HostAccessRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", t!("{} asks for host access that you have not allowed it: {}. Nothing was deployed and nothing was saved. If you trust the app, allow this on its card in the Store (or with the command cloudd app host-access {} --accept-all) and try again", self.app, summary(&self.missing), self.app))
    }
}
impl std::error::Error for HostAccessRequired {}

/// Items in plain words for a sentence: "host directory /mnt/media (service plex); host network (service
/// app)".
pub fn summary(items: &[Item]) -> String {
    items.iter().map(|i| {
        let mut s = describe(&i.code).to_string();
        if let Some(d) = &i.detail { s.push(' '); s.push_str(d); }
        if !i.service.is_empty() { s.push_str(&t!(" (service {})", i.service)); }
        s
    }).collect::<Vec<_>>().join("; ")
}

/// Scan a compose document (as parsed from YAML; anchors resolved by the parser, `x-*` fields skipped): it is resolved first
/// (`canonical`: merge keys, interpolation, names from Compose's environment) and the resolved value is judged — the value
/// the core hands to the installer. Items are de-duplicated by `key` (the services that ask it are joined, the most severe
/// level is kept) and ordered: danger first, then by service and key.
#[cfg(test)]
pub fn scan(compose: &Value, ctx: &Ctx) -> Vec<Item> { scan_canonical(&canonical(compose, ctx), ctx) }

/// The items of a resolved compose: what resolving found, what cannot be handed over at all (`unknown`, danger), and what
/// the value itself asks.
pub fn scan_canonical(c: &Canonical, ctx: &Ctx) -> Vec<Item> {
    let mut out = scan_value(&c.value, ctx);
    out.extend(c.items.iter().cloned());
    out.extend(c.refusals.iter().map(|(at, _)| item("", "unknown", Level::Danger, Some(at.clone()))));
    finish(out)
}

/// What a resolved value asks: every string is final text here, nothing is interpolated again.
fn scan_value(compose: &Value, ctx: &Ctx) -> Vec<Item> {
    let compose = resolve_merge_keys(compose);
    let empty = Map::new();
    let Some(top) = compose.as_object() else {
        return vec![item("", "unknown", Level::Danger, Some(format!("compose: {}", raw(&compose))))];
    };
    let section = |k: &str| top.get(k).and_then(|v| v.as_object()).unwrap_or(&empty);
    let mut s = Scanner { ctx, services: BTreeSet::new(), networks: section("networks"), volumes: section("volumes"), secrets: section("secrets"), configs: section("configs"), used: BTreeSet::new(), binds: vec![], out: vec![] };
    // Compose does not interpolate mapping keys, so a key that names the installer's secret reaches nobody; it is still not
    // something an app has a reason to write — reported (the values were resolved by `canonical`, which reports theirs)
    for (k, v) in top {
        match (k.as_str(), v) {
            ("services", Value::Object(svcs)) => { for (name, svc) in svcs { s.installer_env(name, name); walk_keys(svc, &mut |t| s.installer_env(name, t)); } }
            _ => { s.installer_env("", k); walk_keys(v, &mut |t| s.installer_env("", t)); }
        }
    }
    if let Some(Value::Object(svcs)) = top.get("services") { s.services = svcs.keys().cloned().collect(); }
    for (k, v) in top {
        match k.as_str() {
            "services" | "version" => {}
            // models run by the host's model runner, outside the container
            "models" => { if !v.is_null() { s.push("", "runtime", Level::Warn, Some("models".into())); } }
            "networks" | "volumes" | "secrets" | "configs" => { if !v.is_object() && !v.is_null() { s.push("", "unknown", Level::Danger, Some(format!("{k}: {}", raw(v)))); } }
            "name" => s.project_name(v),
            "include" => s.include(v),
            k if k.starts_with("x-") => {}
            other => s.push("", "unknown", Level::Danger, Some(other.to_string())),
        }
    }
    match top.get("services") {
        Some(Value::Object(svcs)) => { for (name, svc) in svcs { s.service(name, svc); } }
        None | Some(Value::Null) => {}
        Some(other) => s.push("", "unknown", Level::Danger, Some(format!("services: {}", raw(other)))),
    }
    // declarations no service uses: still looked at (compose may create them), attributed to nobody
    for (kind, map) in [("networks", s.networks), ("volumes", s.volumes), ("secrets", s.secrets), ("configs", s.configs)] {
        for (k, def) in map {
            if s.used.contains(&(kind, k.clone())) { continue; }
            match kind { "networks" => s.network_def("", k, def), "volumes" => s.volume_def("", k, def, None), _ => s.file_def("", def) }
        }
    }
    s.nested_binds();
    s.out
}

fn item(service: &str, code: &str, level: Level, detail: Option<String>) -> Item {
    let key = match &detail { Some(d) => format!("{code}:{d}"), None => code.to_string() };
    Item { key, code: code.to_string(), level, service: service.to_string(), detail }
}

/// De-duplicate by key (services joined, the most severe level kept) and order: danger first, then service, then key.
fn finish(items: Vec<Item>) -> Vec<Item> {
    let mut by: std::collections::BTreeMap<String, (Item, BTreeSet<String>)> = Default::default();
    for i in items {
        let e = by.entry(i.key.clone()).or_insert_with(|| (i.clone(), BTreeSet::new()));
        if i.level < e.0.level { e.0.level = i.level; }
        if !i.service.is_empty() { e.1.insert(i.service.clone()); }
    }
    let mut out: Vec<Item> = by.into_values().map(|(mut i, svcs)| { i.service = svcs.into_iter().collect::<Vec<_>>().join(", "); i }).collect();
    out.sort_by(|a, b| a.level.cmp(&b.level).then_with(|| a.service.cmp(&b.service)).then_with(|| a.key.cmp(&b.key)));
    out
}

/// YAML merge keys (`<<: *x`, `<<: [*a, *b]`) as compose applies them: keys written in the mapping win, then the merged
/// mappings in their order. A `<<` that is not a mapping stays as it is — and is an unknown key further on.
fn resolve_merge_keys(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, x) in o { if k != "<<" { out.insert(k.clone(), resolve_merge_keys(x)); } }
            if let Some(m) = o.get("<<") {
                let sources: Vec<&Value> = match m { Value::Array(a) => a.iter().collect(), other => vec![other] };
                if sources.iter().all(|x| x.is_object()) {
                    for src in sources { if let Value::Object(so) = resolve_merge_keys(src) { for (k, x) in so { out.entry(k).or_insert(x); } } }
                } else {
                    out.insert("<<".into(), m.clone());
                }
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(resolve_merge_keys).collect()),
        other => other.clone(),
    }
}

/// A scalar as text (compose takes numbers and booleans where it wants strings).
fn scalar(v: &Value) -> Option<String> {
    match v { Value::String(s) => Some(s.clone()), Value::Number(n) => Some(n.to_string()), Value::Bool(b) => Some(b.to_string()), _ => None }
}

/// Foreign text of an unknown shape for a detail: compact JSON; a long one is cut and keyed with a SHA-256 of the whole, so
/// two different texts cannot be made to share a key.
fn raw(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    let s = match v { Value::String(s) => s.clone(), other => other.to_string() };
    if s.chars().count() <= 200 { return s; }
    let h: String = Sha256::digest(s.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{}…#{h}", s.chars().take(200).collect::<String>())
}

/// Variables compose takes from the installer's own environment before the stack env (the shell wins over `.env`): the core
/// cannot tell their values, whatever the stack env says (HOME is /root there). `TZ` is set by the installer's own env file
/// (`bootstrap/komodo/compose.env.template`), so it wins over the core's as well; Periphery's image sets `SSL_CERT_FILE` and
/// `SSL_CERT_DIR`, its shell `_` and `SHLVL`. Since the core fills the compose in itself (`canonical`) this list only decides
/// which names are asked about; nothing of the installer's is read.
fn installer_var(name: &str) -> bool {
    matches!(name, "HOME" | "PATH" | "PWD" | "OLDPWD" | "HOSTNAME" | "USER" | "LOGNAME" | "SHELL" | "TERM" | "TMPDIR" | "LANG" | "SSH_AUTH_SOCK" | "TZ" | "SSL_CERT_FILE" | "SSL_CERT_DIR" | "_" | "SHLVL")
        || ["PERIPHERY_", "KOMODO_", "DOCKER_", "COMPOSE_", "XDG_"].iter().any(|p| name.starts_with(p))
}

/// The installer's own secrets live in variables with these starts (`bootstrap/komodo/compose.env.template`).
fn installer_secret(name: &str) -> bool { name.starts_with("KOMODO_") || name.starts_with("PERIPHERY_") }

const NEWLINE: crate::i18n::Text = text!("the value has a line break — such a value cannot be written to an environment variable of the stack");
const NUL: crate::i18n::Text = text!("the value has a null character");

/// A variable name Compose's dotenv reads (and the installer's parser splits off at its first `=`). The stack env is no
/// longer handed over, but a name Compose would not have taken made the whole env file fail before: such a stack stays
/// refused, as it was.
pub fn env_key_ok(k: &str) -> bool { k.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') }

/// The stack's own variables as Compose held them when the core still handed over an env file: each value read the way the
/// installer and Compose's dotenv reader read a `KEY=value` line (`env_read`: quotes taken off, blanks trimmed, `$NAME`
/// filled in). These are the values the core fills into the compose itself (`canonical`); the installer gets no env any
/// more. A reference in a value is filled from the variables above it (the order of the file), a name the stack does not
/// define as with an empty environment; a name the installer decides (`installer_var`: its value came from Periphery's
/// environment, which won) is an Err — the core cannot reproduce it. A plain value comes out as it is. Err — why the value
/// is refused (in plain words for the owner); the gate refuses the deploy then (`host_access_env_check`).
pub fn env_resolve(pairs: &[(String, String)]) -> Vec<(String, Result<String, String>)> {
    let mut seen: HashMap<String, Result<String, String>> = HashMap::new();
    let mut out = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        let r = if !env_key_ok(k) { Err(said!("the variable name cannot be used: it takes Latin letters, digits and _, and does not begin with a digit").into()) } else {
            let look = |n: &str| -> Result<Option<String>, Doubt> {
                if installer_var(n) { return Err(Doubt::Installer(n.to_string())) }
                match seen.get(n) { Some(Ok(x)) => Ok(Some(x.clone())), Some(Err(_)) => Err(Doubt::Refused(n.to_string())), None => Ok(None) }
            };
            env_read(v, &look)
        };
        seen.insert(k.clone(), r.clone());
        out.push((k.clone(), r));
    }
    out
}

/// The stack's variables for the compose (`Ctx::env`). A value the core refuses stands as NUL: a reference to it is a doubt
/// (`Doubt::Refused`), never its text — the gate refuses such a value before any deploy anyway.
pub fn env_lookup(pairs: &[(String, String)]) -> HashMap<String, String> {
    env_resolve(pairs).into_iter().map(|(k, r)| (k, r.unwrap_or_else(|_| "\0".to_string()))).collect()
}

/// A reference the core does not resolve with certainty. It is read as unset — empty, the default, or Compose's refusal
/// for `?` — and reported: the installer's own variable, a stack value the core refuses, a name with a letter Go folds into
/// ASCII (`ſ`, the Kelvin sign), braces inside an operator that compose-go counts its own way.
#[derive(Debug, Clone, PartialEq)]
pub enum Doubt {
    Installer(String),
    Refused(String),
    Unclear(&'static str),
}

impl Doubt {
    /// In plain words, for the owner.
    pub fn why(&self) -> String {
        match self {
            Doubt::Installer(n) => t!("the value refers to ${n} — the installer would fill it in from its own environment, the core does not know this value"),
            Doubt::Refused(n) => t!("the value refers to {n}, and the value of that variable cannot be passed on"),
            Doubt::Unclear(w) => w.to_string(),
        }
    }
}

const NON_ASCII_NAME: crate::i18n::Text = text!("the variable name after $ has a letter that is not Latin and that Go reads as a Latin one — the core does not reproduce such a reference");
const BRACES: crate::i18n::Text = text!("the default value of a ${{…}} reference has curly braces that Compose counts in its own way");

/// A variable for `substitute`: Ok(Some) — its value; Ok(None) — not set; Err — read as unset, and the doubt kept.
type Look<'a> = dyn Fn(&str) -> Result<Option<String>, Doubt> + 'a;

/// One value the way it used to reach Compose as a `KEY=value` line: what the installer did to it (a line break would
/// start another variable; cut at the first ` #`; trimmed), then Compose's dotenv reader (`dotenv_read`).
fn env_read(raw: &str, look: &Look) -> Result<String, String> {
    if raw.len() > ENV_VALUE_MAX { return Err(said!("the value is longer than {} KB — the core does not read such values", ENV_VALUE_MAX >> 10).into()) }
    if raw.contains(['\n', '\r']) { return Err(NEWLINE.into()) }
    if raw.contains('\0') { return Err(NUL.into()) }
    let v = raw.split_once(" #").map_or(raw, |(l, _)| l).trim();
    dotenv_read(v, look)
}

/// Compose's dotenv reader on the text after `KEY=` (compose-go `dotenv/parser.go`, `extractVarValue`): a value in single
/// quotes is taken literally (`\'` is a quote), in double quotes escapes are expanded and then references; an unquoted one
/// ends at ` #`, is trimmed and has its references filled in (no escapes). Shapes the core would not reproduce exactly are
/// refused: an unclosed quote (Compose reads on into the next lines), text after the closing quote (Compose reads it as
/// another variable).
fn dotenv_read(v: &str, look: &Look) -> Result<String, String> {
    let v = v.trim_start_matches(['\t', '\x0b', '\x0c', '\r', ' ', '\u{85}', '\u{a0}']);
    let Some(q) = v.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
        return dotenv_substitute(v.split_once(" #").map_or(v, |(l, _)| l).trim_end(), look);
    };
    let (mut chars, mut esc, mut end) = (String::new(), false, None);
    for (i, c) in v.char_indices().skip(1) {
        if c != q {
            if !esc && c == '\\' { esc = true; continue }
            if esc { esc = false; chars.push('\\') }
            chars.push(c);
            continue;
        }
        if esc { esc = false; chars.push(c); continue }
        end = Some(i);
        break;
    }
    let Some(end) = end else { return Err(said!("a quote in the value is not closed — Compose would read the following lines as well").into()) };
    let tail = v[end + 1..].trim_start();
    if !tail.is_empty() && !tail.starts_with('#') { return Err(said!("there is more text after the closing quote — Compose would read it as another variable").into()) }
    if q == '"' { dotenv_substitute(&dotenv_escapes(&chars)?, look) } else { Ok(chars) }
}

/// compose-go `expandEscapes` on a double-quoted value: `\` and one of `abcfnrtv$"\` as Go reads them (`\$` stays a `$` for
/// the references: `$$`; Go has no `\c`, it stays), anything else after `\` stays. An octal `\0…` is refused: Go's reading
/// of it depends on the digits that follow, and nothing in the catalog uses it.
fn dotenv_escapes(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' { out.push(c); continue }
        let e = match it.peek() {
            Some('a') => "\x07", Some('b') => "\x08", Some('c') => "\\c", Some('f') => "\x0c", Some('n') => "\n", Some('r') => "\r", Some('t') => "\t", Some('v') => "\x0b",
            Some('$') => "$$", Some('"') => "\"", Some('\\') => "\\",
            Some('0') => return Err(said!("the value has an octal sequence \\0… — the core cannot reproduce how Compose would read it").into()),
            _ => { out.push('\\'); continue }
        };
        it.next();
        out.push_str(e);
    }
    Ok(out)
}

/// References in a stack value: any doubt refuses the value (a value is the owner's or the catalog's, never accepted).
fn dotenv_substitute(s: &str, look: &Look) -> Result<String, String> {
    let mut doubts = vec![];
    let out = substitute_within(s, look, &mut doubts, ENV_VALUE_MAX)?;
    match doubts.first() { Some(d) => Err(d.why()), None => Ok(out) }
}

/// compose-go `template.Substitute` — the core's one reading of `$` for stack values and for the compose text alike: `$$`,
/// `$NAME`, `${NAME}`, `${NAME:-x}`, `${NAME-x}`, `${NAME:+x}`, `${NAME+x}`, `${NAME:?e}`, `${NAME?e}`; a default or an
/// alternative is read only when it is used; an unset name is empty. Err — what Compose refuses to start with: a malformed
/// `${`, a missing required variable; and what the core refuses to read: defaults used inside defaults deeper than
/// `NESTING_MAX`, a result longer than `STRING_MAX` (a nested default once took the core's stack). Its regular expression
/// takes an operator's text up to the last `}` of the line (`.` does not cross a line break) and then cuts it at the first
/// closing brace by its own count (`getFirstBraceClosingIndex`, which skips the character after each `{`); a name takes
/// Go's folded letters `ſ` and the Kelvin sign. Both are followed as compose-go does, and kept in `doubts` when they
/// matter: a folded letter (the name is read as unset) and braces in an operator's text that are not a nested `${`.
pub fn substitute(s: &str, look: &Look, doubts: &mut Vec<Doubt>) -> Result<String, String> { substitute_within(s, look, doubts, STRING_MAX) }

/// `substitute` with the longest result allowed.
fn substitute_within(s: &str, look: &Look, doubts: &mut Vec<Doubt>, max_out: usize) -> Result<String, String> {
    let cs: Vec<char> = s.chars().collect();
    substitute_chars(&cs, look, doubts, 0, max_out)
}

/// The reading itself, over characters, in one pass: the last `}` of every line is found once, before the scan (it used to
/// be looked for again by every operator — the square of a long line); a used default is read one level deeper, up to
/// `NESTING_MAX`.
fn substitute_chars(cs: &[char], look: &Look, doubts: &mut Vec<Doubt>, depth: usize, max_out: usize) -> Result<String, String> {
    const INVALID: crate::i18n::Text = text!("the value has a ${{…}} reference that Compose does not understand — it would refuse to start the stack");
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == 'ſ' || c == '\u{212a}';
    let name_at = |from: usize| -> (String, usize) {
        let mut j = from;
        if cs.get(j).is_some_and(|c| !c.is_ascii_digit() && name_char(*c)) { while j < cs.len() && name_char(cs[j]) { j += 1 } }
        (cs[from..j].iter().collect(), j)
    };
    let value = |name: &str, doubts: &mut Vec<Doubt>| -> Option<String> {
        if !name.is_ascii() { doubts.push(Doubt::Unclear(NON_ASCII_NAME.now())); return None }
        match look(name) { Ok(v) => v, Err(d) => { doubts.push(d); None } }
    };
    // (where the line ends, its last `}`) for every line
    let mut lines: Vec<(usize, Option<usize>)> = Vec::new();
    let mut last_brace = None;
    for (p, c) in cs.iter().enumerate() {
        match c { '}' => last_brace = Some(p), '\n' => { lines.push((p, last_brace)); last_brace = None } _ => {} }
    }
    lines.push((cs.len(), last_brace));
    let (mut out, mut i, mut line) = (String::new(), 0, 0);
    while i < cs.len() {
        if out.len() > max_out { return Err(said!("the value after substitution is longer than {} KB — the core does not read such values", max_out >> 10).into()) }
        if cs[i] != '$' { out.push(cs[i]); i += 1; continue }
        match cs.get(i + 1) {
            Some('$') => { out.push('$'); i += 2 }
            Some('{') => {
                let (name, j) = name_at(i + 2);
                if name.is_empty() { return Err(INVALID.into()) }
                if cs.get(j) == Some(&'}') { out.push_str(&value(&name, doubts).unwrap_or_default()); i = j + 1; continue }
                let (colon, op, arg) = match (cs.get(j), cs.get(j + 1)) {
                    (Some(':'), Some(o @ ('-' | '+' | '?'))) => (true, *o, j + 2),
                    (Some(o @ ('-' | '+' | '?')), _) => (false, *o, j + 1),
                    _ => return Err(INVALID.into()),
                };
                while lines[line].0 < arg { line += 1 }
                let Some(last) = lines[line].1.filter(|&p| p >= arg) else { return Err(INVALID.into()) };
                let (mut open, mut k, mut close) = (0i32, i, None);
                while k <= last {
                    if cs[k] == '}' { open -= 1; if open == 0 { close = Some(k); break } }
                    if cs[k] == '{' { open += 1; k += 1 }
                    k += 1;
                }
                // no close by that count: compose-go takes the whole text up to the last `}`
                let end = close.unwrap_or(last);
                if close.is_none() || (arg..end).any(|p| cs[p] == '{' && cs[p - 1] != '$') { doubts.push(Doubt::Unclear(BRACES.now())); }
                let val = value(&name, doubts);
                let used = match op { '+' => val.as_deref().is_some_and(|v| !colon || !v.is_empty()), _ => val.as_deref().is_none_or(|v| colon && v.is_empty()) };
                match (op, used) {
                    ('?', true) => return Err(said!("the value requires the variable {name}, and there is none — Compose would refuse to start the stack").into()),
                    (_, true) if depth + 1 > NESTING_MAX => return Err(said!("default values are nested in each other deeper than {NESTING_MAX} levels — the core does not read such values").into()),
                    (_, true) => out.push_str(&substitute_chars(&cs[arg..end], look, doubts, depth + 1, max_out)?),
                    _ => out.push_str(&val.unwrap_or_default()),
                }
                i = end + 1;
            }
            Some(c) if name_char(*c) && !c.is_ascii_digit() => { let (name, j) = name_at(i + 1); out.push_str(&value(&name, doubts).unwrap_or_default()); i = j }
            _ => { out.push('$'); i += 1 }
        }
    }
    if out.len() > max_out { return Err(said!("the value after substitution is longer than {} KB — the core does not read such values", max_out >> 10).into()) }
    Ok(out)
}

// ------------------------------------------------------------------ what the core reads at all

/// The limits of what the core reads of a compose: far above anything in the catalog (its largest compose is 97 KB with
/// 954 nodes, its longest string 58 KB — `the_whole_catalog_stays_within_the_limits`), low enough that no text can stall
/// or crash the core. The Store list reads every catalog compose, so these hold before anything else reads it.
pub const TEXT_MAX: usize = 1 << 20;
/// Nodes of the parsed document — counted while the YAML reader expands aliases, and again after merge keys are applied.
pub const NODES_MAX: usize = 10_000;
/// One string value, as written and after interpolation.
pub const STRING_MAX: usize = 256 << 10;
/// All string values and keys together, as read (aliases expanded) and after interpolation.
pub const STRINGS_TOTAL_MAX: usize = 4 << 20;
/// Defaults used inside defaults (`${A:-${B:-…}}`) the core follows.
pub const NESTING_MAX: usize = 16;
/// One stack value (a catalog literal, a setting, `user.env`, a link), as written and after its references are filled in.
pub const ENV_VALUE_MAX: usize = 64 << 10;

/// A compose text read within the limits: its length first, then the YAML read with a budget of nodes and of string bytes
/// spent while the reader expands aliases — an alias or merge bomb stops when the budget is spent, not after it was built.
/// A key written twice is refused, as Compose's YAML reader refuses it. Err — why, in plain words.
pub fn read_compose(text: &str) -> Result<Value, String> {
    if text.len() > TEXT_MAX { return Err(said!("the text is longer than {} KB — the core does not read such texts", TEXT_MAX >> 10).into()) }
    let budget = Budget { nodes: Cell::new(NODES_MAX), bytes: Cell::new(STRINGS_TOTAL_MAX), over: std::cell::RefCell::new(None) };
    match serde::de::DeserializeSeed::deserialize(Limited(&budget), serde_yaml_ng::Deserializer::from_str(text)) {
        Ok(v) => Ok(v),
        Err(e) => Err(budget.over.borrow_mut().take().unwrap_or_else(|| said!("not YAML: {e}").into())),
    }
}

/// What a read may still take; `over` — why it stopped.
struct Budget {
    nodes: Cell<usize>,
    bytes: Cell<usize>,
    over: std::cell::RefCell<Option<String>>,
}

impl Budget {
    fn stop<E: serde::de::Error>(&self, why: String) -> E { *self.over.borrow_mut() = Some(why); E::custom("limit") }
    fn node<E: serde::de::Error>(&self) -> Result<(), E> {
        match self.nodes.get().checked_sub(1) { Some(n) => { self.nodes.set(n); Ok(()) } None => Err(self.stop(said!("the compose file has more than {NODES_MAX} nodes (with the references to anchors expanded) — the core does not read such files").into())) }
    }
    fn text<E: serde::de::Error>(&self, s: &str) -> Result<(), E> {
        if s.len() > STRING_MAX { return Err(self.stop(said!("the compose file has a string longer than {} KB — the core does not read such files", STRING_MAX >> 10).into())) }
        match self.bytes.get().checked_sub(s.len()) { Some(n) => { self.bytes.set(n); Ok(()) } None => Err(self.stop(said!("the strings of the compose file together (with the references to anchors expanded) are longer than {} MB — the core does not read such files", STRINGS_TOTAL_MAX >> 20).into())) }
    }
}

/// The document as `serde_json::Value`, built node by node against the budget.
struct Limited<'b>(&'b Budget);

impl<'de> serde::de::DeserializeSeed<'de> for Limited<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> { d.deserialize_any(self) }
}

impl<'de> serde::de::Visitor<'de> for Limited<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("a YAML document") }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Value, E> { self.0.node()?; Ok(Value::Bool(v)) }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Value, E> { self.0.node()?; Ok(Value::from(v)) }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Value, E> { self.0.node()?; Ok(Value::from(v)) }
    // as `serde_json::Value` reads one: a float JSON cannot hold (`.inf`, `1e400`) is null
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Value, E> { self.0.node()?; Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)) }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Value, E> { self.0.node()?; self.0.text(v)?; Ok(Value::String(v.to_string())) }
    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Value, E> { self.0.node()?; self.0.text(&v)?; Ok(Value::String(v)) }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> { self.0.node()?; Ok(Value::Null) }
    fn visit_none<E: serde::de::Error>(self) -> Result<Value, E> { self.0.node()?; Ok(Value::Null) }
    fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> { d.deserialize_any(self) }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        self.0.node()?;
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(Limited(self.0))? { out.push(v); }
        Ok(Value::Array(out))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        self.0.node()?;
        let mut out = Map::new();
        while let Some(k) = map.next_key::<String>()? {
            self.0.text(&k)?;
            if out.contains_key(&k) { return Err(self.0.stop(said!("the compose file has the key “{}” twice in one mapping — Compose does not accept such a file", k.chars().take(80).collect::<String>()).into())) }
            let v = map.next_value_seed(Limited(self.0))?;
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

/// How many nodes a value has (the second count of `NODES_MAX`, after merge keys are applied).
fn count_nodes(v: &Value) -> usize {
    match v { Value::Array(a) => 1 + a.iter().map(count_nodes).sum::<usize>(), Value::Object(o) => 1 + o.values().map(count_nodes).sum::<usize>(), _ => 1 }
}

// ------------------------------------------------------------------ the hand-over: one resolved value

/// The compose the core hands to the installer and the gate judges — one value: merge keys applied, every string value
/// interpolated by the core (`substitute`, compose-go's rules) from the stack's own variables, the names Compose would take
/// from its own environment filled in or dropped. Compose gets it as JSON with every `$` doubled (`handover_text`): its own
/// interpolation then changes nothing, and its environment — the installer's — has nothing left to fill.
#[derive(Debug, Clone)]
pub struct Canonical {
    pub value: Value,
    /// What resolving found: references the core does not resolve with certainty (`installer_env`, `unknown`), resolved as
    /// an empty environment would.
    pub items: Vec<Item>,
    /// Why the compose cannot be handed over at all — (where, the reason in plain words): a merge key Compose refuses, a value
    /// Compose would read from its own environment that has no place in the text. Empty — it can.
    pub refusals: Vec<(String, String)>,
}

/// Resolve `doc` for the app of `ctx` with its stack variables (`ctx.env`, as `env_lookup` gives them).
pub fn canonical(doc: &Value, ctx: &Ctx) -> Canonical {
    let mut c = Canonical { value: Value::Null, items: vec![], refusals: vec![] };
    let mut value = match merge_keys(doc) {
        Ok(v) => v,
        Err(at) => { c.refusals.push((at.clone(), t!("the merge key << at {at} of the compose file does not point to a mapping — Compose does not accept such a file"))); resolve_merge_keys(doc) }
    };
    let look = |n: &str| -> Result<Option<String>, Doubt> {
        // Compose itself sets the project name for its interpolation, over any value (compose-go `projectName`): the installer
        // runs every stack as `-p <app>`
        if n == "COMPOSE_PROJECT_NAME" { return Ok(Some(ctx.app.to_string())) }
        let v = (ctx.env)(n);
        if v.as_deref().is_some_and(|v| v.contains('\0')) { return Err(Doubt::Refused(n.to_string())) }
        // the installer's secrets are never the app's, whatever the stack says; its other variables are the stack's when the
        // stack defines them (TZ, a setting of the same name), and unknown when it does not
        if installer_secret(n) || (installer_var(n) && v.is_none()) { return Err(Doubt::Installer(n.to_string())) }
        Ok(v)
    };
    if count_nodes(&value) > NODES_MAX { c.refusals.push(("compose".into(), t!("after the << keys are merged the compose file has more than {NODES_MAX} nodes — the core does not read such files"))); c.value = Value::Null; return c; }
    let (mut path, mut total) = (Vec::new(), 0usize);
    interpolate_tree(&mut value, &mut path, &look, &mut c, &mut total);
    if total > STRINGS_TOTAL_MAX { c.refusals.push(("compose".into(), t!("the strings of the compose file after substitution are together longer than {} MB — the core does not read such files", STRINGS_TOTAL_MAX >> 20))); }
    resolve_pass_through(&mut value, &look, &mut c);
    c.value = value;
    c
}

/// YAML merge keys as Compose's YAML reader applies them (keys written in the mapping win, then the merged mappings in their
/// order); Err — where a `<<` is not a mapping or a list of mappings (Compose refuses the file).
fn merge_keys(v: &Value) -> Result<Value, String> {
    fn walk(v: &Value, at: &str) -> Result<Value, String> {
        match v {
            Value::Object(o) => {
                let mut out = Map::new();
                for (k, x) in o { if k != "<<" { out.insert(k.clone(), walk(x, &format!("{at}.{k}"))?); } }
                if let Some(m) = o.get("<<") {
                    let sources: Vec<&Value> = match m { Value::Array(a) => a.iter().collect(), other => vec![other] };
                    if !sources.iter().all(|x| x.is_object()) { return Err(at.trim_start_matches('.').to_string()) }
                    for src in sources { if let Value::Object(so) = walk(src, at)? { for (k, x) in so { out.entry(k).or_insert(x); } } }
                }
                Ok(Value::Object(out))
            }
            Value::Array(a) => a.iter().enumerate().map(|(i, x)| walk(x, &format!("{at}[{i}]"))).collect::<Result<Vec<_>, _>>().map(Value::Array),
            other => Ok(other.clone()),
        }
    }
    walk(v, "")
}

/// The service a path belongs to (`services.<name>…`), for the item.
fn service_of_path(path: &[String]) -> &str { if path.first().map(String::as_str) == Some("services") { path.get(1).map(String::as_str).unwrap_or("") } else { "" } }

/// Every string value interpolated in place (mapping keys are not: Compose does not interpolate them either). A doubt is an
/// item and resolves as unset; a reference Compose would refuse (a malformed `${`, a missing required variable) or the core
/// refuses to read (too deep, too long) is an `unknown` item and the whole string becomes empty — the core does not guess
/// what was meant. A string longer than `STRING_MAX` is not read at all: the compose is refused. Each string says what it
/// found once, whatever the number of references in it. `total` — the length of the strings so far.
fn interpolate_tree(v: &mut Value, path: &mut Vec<String>, look: &Look, c: &mut Canonical, total: &mut usize) {
    match v {
        Value::String(s) => {
            let at = || path.iter().enumerate().map(|(i, p)| if i == 0 || p.starts_with('[') { p.clone() } else { format!(".{p}") }).collect::<String>();
            if s.len() > STRING_MAX { c.refusals.push((at(), t!("the string at {} is longer than {} KB — the core does not read such files", at(), STRING_MAX >> 10))); s.clear(); return }
            if s.contains('$') {
                let mut doubts = vec![];
                let r = substitute(s, look, &mut doubts);
                let svc = service_of_path(path).to_string();
                // a mount of a service whose text is not certain is an unknown host path, as it always was here; elsewhere an
                // `unknown` naming the place
                let volume = path.len() >= 4 && path[0] == "services" && path[2] == "volumes";
                let doubt = || if volume { item(&svc, "host_path", Level::Danger, Some(s.clone())) } else { item(&svc, "unknown", Level::Danger, Some(format!("{}: {}", at(), raw(&Value::String(s.clone()))))) };
                let installer: BTreeSet<String> = doubts.iter().filter_map(|d| match d { Doubt::Installer(n) => Some(n.clone()), _ => None }).collect();
                for n in installer { c.items.push(item(&svc, "installer_env", Level::Danger, Some(n))); }
                if r.is_err() || doubts.iter().any(|d| !matches!(d, Doubt::Installer(_))) { c.items.push(doubt()); }
                match r { Ok(t) => *s = t, Err(_) => *s = String::new() }
            }
            *total += s.len();
        }
        Value::Array(a) => { for (i, x) in a.iter_mut().enumerate() { path.push(format!("[{i}]")); interpolate_tree(x, path, look, c, total); path.pop(); } }
        Value::Object(o) => { for (k, x) in o.iter_mut() { *total += k.len(); path.push(k.clone()); interpolate_tree(x, path, look, c, total); path.pop(); } }
        _ => {}
    }
}

/// Names Compose fills from its own environment with no `$` — the installer's, once nothing else is left — get their value
/// from the stack here, or are dropped: a container `environment` entry without a value (a list item without `=`, a key
/// with no value) and a bare build arg take the stack's value; with no such variable Compose would leave the variable unset
/// (a build arg dropped — the same), so the entry goes. A name of the installer is `installer_env` and goes. A top-level
/// `configs.<x>.environment` becomes the config's `content`; a secret has no `content` in Compose, so a secret from the
/// environment cannot be handed over at all.
fn resolve_pass_through(doc: &mut Value, look: &Look, c: &mut Canonical) {
    if let Some(Value::Object(svcs)) = doc.get_mut("services") {
        for (name, svc) in svcs.iter_mut() {
            let Some(o) = svc.as_object_mut() else { continue };
            if let Some(e) = o.get_mut("environment") { fill_entries(look, name, e, &mut c.items); }
            if let Some(Value::Object(b)) = o.get_mut("build") { if let Some(a) = b.get_mut("args") { fill_entries(look, name, a, &mut c.items); } }
            // the lifecycle hooks run in the container with an environment of their own
            for hook in ["post_start", "pre_stop", "pre_start"] {
                if let Some(Value::Array(hs)) = o.get_mut(hook) { for h in hs.iter_mut() { if let Some(e) = h.get_mut("environment") { fill_entries(look, name, e, &mut c.items); } } }
            }
        }
    }
    for kind in ["secrets", "configs"] {
        let Some(Value::Object(defs)) = doc.get_mut(kind) else { continue };
        for (key, def) in defs.iter_mut() {
            let Some(o) = def.as_object_mut() else { continue };
            let Some(e) = o.get("environment").cloned() else { continue };
            let at = format!("{kind}.{key}.environment");
            let name = scalar(&e).unwrap_or_default();
            match (kind, look(name.trim())) {
                ("configs", Ok(Some(v))) => { o.remove("environment"); o.insert("content".into(), Value::String(v)); }
                (_, Err(Doubt::Installer(n))) => { c.items.push(item("", "installer_env", Level::Danger, Some(n))); c.refusals.push((at, t!("{kind} “{key}” takes its value from the installer's environment variable {name} — the core does not pass it on"))); }
                ("configs", _) => c.refusals.push((at, t!("config “{key}” takes its value from the environment variable {name}, and the stack does not have it — Compose would refuse to create it"))),
                _ => c.refusals.push((at, t!("secret “{key}” takes its value from the environment variable {name} — Compose would read it from the installer's environment, and Compose does not let the value of a secret be put into the text of the stack; give the secret as a file in the overrides"))),
            }
        }
    }
}

/// One name Compose would fill from its environment: the stack's value, or None (the entry goes). The installer's secrets
/// are `installer_env`; its other names the stack does not define (HOME, PATH) are unset, as an empty environment leaves
/// them; a name whose stack value is refused is `unknown`.
fn fill_one(look: &Look, svc: &str, name: &str, items: &mut Vec<Item>) -> Option<String> {
    match look(name.trim()) {
        Ok(v) => v,
        Err(Doubt::Installer(n)) => { if installer_secret(&n) { items.push(item(svc, "installer_env", Level::Danger, Some(n))); } None }
        Err(_) => { items.push(item(svc, "unknown", Level::Danger, Some(format!("environment: {}", name.trim())))); None }
    }
}

/// The entries of an `environment` or `build.args` (list or mapping) without a value, filled or dropped (`fill_one`).
fn fill_entries(look: &Look, svc: &str, env: &mut Value, items: &mut Vec<Item>) {
    match env {
        Value::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for e in a.drain(..) {
                match e {
                    Value::String(s) if !s.contains('=') => { if let Some(v) = fill_one(look, svc, &s, items) { out.push(Value::String(format!("{}={v}", s.trim()))); } }
                    other => out.push(other),
                }
            }
            *a = out;
        }
        Value::Object(o) => {
            let bare: Vec<String> = o.iter().filter(|(_, x)| x.is_null()).map(|(k, _)| k.clone()).collect();
            for k in bare { match fill_one(look, svc, &k, items) { Some(v) => { o.insert(k, Value::String(v)); } None => { o.remove(&k); } } }
        }
        _ => {}
    }
}

/// The text the installer gets: `canonical`'s value as JSON (every string quoted, types explicit, no anchors, no tags, no
/// duplicate keys — JSON is YAML, Compose reads it), every `$` in a string value written `$$` (Compose's interpolation turns
/// it back into `$` and finds nothing else to do; mapping keys are not interpolated by Compose, so they stay), and every `[`
/// inside a string written as the escape `\u005b`: the installer's core puts its own `[[NAME]]` variables into the text it
/// holds (Komodo `interpolate_stack`, `file_contents`), and with no `[[` left in the text there is nothing for it to find.
/// Arrays are written one element per line, so no `[[` appears between brackets either.
///
/// Compose reads the text as YAML, and YAML is not JSON for every character: a raw NEL, U+2028 or U+2029 is a line break
/// inside a double-quoted YAML scalar and is folded with the blanks around it; DEL and the C1 controls are refused by go-yaml
/// v3. So every character outside printable ASCII in the Basic Multilingual Plane is written as `\uXXXX` — a YAML escape
/// gives the character itself and never folds. Characters above the BMP stay as they are: go-yaml refuses surrogate escapes
/// (`\uD83D\uDE00` is JSON, not YAML), its reader takes 0x10000–0x10FFFF as they are, and none of them is a YAML break (CR,
/// LF, NEL, LS, PS) or blank (space, tab). Use `handover_checked`, which reads the text back as YAML.
pub fn handover_text(v: &Value) -> String {
    fn double(v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(s.replace('$', "$$")),
            Value::Array(a) => Value::Array(a.iter().map(double).collect()),
            Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), double(x))).collect()),
            other => other.clone(),
        }
    }
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, YamlSafe(serde_json::ser::PrettyFormatter::new()));
    serde::Serialize::serialize(&double(v), &mut ser).expect("a JSON value serialises");
    String::from_utf8(buf).expect("JSON is UTF-8")
}

/// The value a hand-over text carries for Compose, read as Compose reads it: as YAML, every `$$` in a string value back as
/// `$` (what Compose's interpolation makes of it). None — not a text the core would have written.
pub fn handover_read(text: &str) -> Option<Value> { undouble(serde_yaml_ng::from_str(text).ok()?) }

/// The text for the installer, checked before it goes: read back as YAML it must be exactly the value the gate judged —
/// on every hand-over, whatever reader difference a value may meet (a key longer than YAML's 1024 characters, a character
/// the escaping missed). Err — why, in plain words; nothing is sent.
pub fn handover_checked(v: &Value) -> Result<String, String> {
    let text = handover_text(v);
    match handover_read(&text) {
        Some(read) if read == *v => Ok(text),
        Some(_) => Err(said!("the text for the installer reads as YAML differently from what the core checked").into()),
        None => Err(said!("the text for the installer cannot be read as YAML (for example, a key is longer than 1024 characters)").into()),
    }
}

/// `$$` back as `$` in every string value; None — a lone `$` (not a text `handover_text` wrote).
fn undouble(v: Value) -> Option<Value> {
    Some(match v {
        Value::String(s) => { if s.replace("$$", "").contains('$') { return None } Value::String(s.replace("$$", "$")) }
        Value::Array(a) => Value::Array(a.into_iter().map(undouble).collect::<Option<_>>()?),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| Some((k, undouble(x)?))).collect::<Option<_>>()?),
        other => other,
    })
}

/// The same text read as JSON — the second reading the tests hold it to.
#[cfg(test)]
pub fn handover_value(text: &str) -> Option<Value> { undouble(serde_json::from_str(text).ok()?) }

/// serde_json's pretty writer with what YAML would read otherwise escaped inside strings (`handover_text`): `[`, and every
/// character outside printable ASCII in the BMP. serde_json itself escapes `"`, `\` and the C0 controls (`\n`, `\t`, `\u0001`
/// …), all of them YAML escapes as well; it never writes `\/`.
struct YamlSafe(serde_json::ser::PrettyFormatter<'static>);

impl serde_json::ser::Formatter for YamlSafe {
    fn write_string_fragment<W: ?Sized + std::io::Write>(&mut self, w: &mut W, fragment: &str) -> std::io::Result<()> {
        let mut plain = 0;
        for (i, c) in fragment.char_indices() {
            if c == '[' || (('\u{7f}'..='\u{ffff}').contains(&c)) {
                w.write_all(fragment[plain..i].as_bytes())?;
                write!(w, "\\u{:04x}", c as u32)?;
                plain = i + c.len_utf8();
            }
        }
        w.write_all(fragment[plain..].as_bytes())
    }
    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.begin_array(w) }
    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.end_array(w) }
    fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> { self.0.begin_array_value(w, first) }
    fn end_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.end_array_value(w) }
    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.begin_object(w) }
    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.end_object(w) }
    fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> { self.0.begin_object_key(w, first) }
    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.begin_object_value(w) }
    fn end_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> { self.0.end_object_value(w) }
}

/// Every mapping key inside `v`.
fn walk_keys(v: &Value, f: &mut dyn FnMut(&str)) {
    match v {
        Value::Array(a) => { for x in a { walk_keys(x, f); } }
        Value::Object(o) => { for (k, x) in o { f(k); walk_keys(x, f); } }
        _ => {}
    }
}

/// The names compose interpolates in `s`: `$NAME` and `${NAME…}` with what is referred to inside a default or an
/// alternative (`${A:-${B}}` refers to A and B), followed `NESTING_MAX` levels deep; `$$` is an escape, not a reference.
pub fn interpolation_refs(s: &str) -> Vec<String> {
    fn refs(cs: &[char], depth: usize, out: &mut Vec<String>) {
        let is_name = |c: &char| c.is_ascii_alphanumeric() || *c == '_';
        let mut i = 0;
        while i < cs.len() {
            if cs[i] != '$' { i += 1; continue; }
            match cs.get(i + 1) {
                Some('$') => i += 2,
                Some('{') => {
                    let (mut j, mut nest) = (i + 2, 1);
                    while j < cs.len() { match cs[j] { '{' => nest += 1, '}' => { nest -= 1; if nest == 0 { break; } } _ => {} } j += 1; }
                    let body = &cs[i + 2..j.min(cs.len())];
                    let n = body.iter().take_while(|c| is_name(c)).count();
                    if n > 0 { out.push(body[..n].iter().collect()); }
                    if depth < NESTING_MAX { refs(&body[n..], depth + 1, out); }
                    i = j + 1;
                }
                Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
                    let name: String = cs[i + 1..].iter().take_while(|c| is_name(c)).collect();
                    i += 1 + name.chars().count();
                    out.push(name);
                }
                _ => i += 1,
            }
        }
    }
    let mut out = Vec::new();
    refs(&s.chars().collect::<Vec<_>>(), 0, &mut out);
    out
}

/// An absolute path without `.`, `..` (at `/` it stays `/`), repeated and trailing slashes.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for c in p.components() {
        match c { Component::ParentDir => { out.pop(); } Component::Normal(x) => out.push(x), _ => {} }
    }
    out
}

/// An image reference reduced to the repository Docker stores it under: lower case, no tag or digest, no `docker.io/` and no
/// `library/` (`caddy:2` and `docker.io/library/caddy` are one image).
fn image_repo(r: &str) -> String {
    let r = r.trim().to_ascii_lowercase();
    let r = r.split('@').next().unwrap_or_default().to_string();
    let r = match r.rfind(':') { Some(i) if !r[i..].contains('/') => r[..i].to_string(), _ => r };
    let r = r.strip_prefix("docker.io/").or_else(|| r.strip_prefix("index.docker.io/")).unwrap_or(&r).to_string();
    r.strip_prefix("library/").unwrap_or(&r).to_string()
}

/// Build contexts compose-go itself treats as remote (`paths/context.go`, `isRemoteContext`): only by these starts.
const REMOTE_CONTEXTS: &[&str] = &["https://", "http://", "git://", "ssh://", "github.com/", "git@"];

/// The host's shared temporary places and its POSIX shared memory, bound as a whole: other users' sockets live there (root's
/// tmux, X11), files of host processes, and a writable one invites link races against root. Below them is an ordinary path.
const SHARED_TEMP: &[&str] = &["/tmp", "/var/tmp", "/dev/shm"];

/// Host paths that are inside every container anyway or say nothing about the host: binding them is not an item.
const HARMLESS: &[&str] = &["/etc/localtime", "/etc/timezone", "/etc/os-release", "/dev/null", "/dev/zero", "/dev/random", "/dev/urandom", "/dev/full"];

/// Danger when bound, bound below, or bound above (`/var` holds `/var/lib/docker`): the kernel's and the system's state,
/// the container runtimes, the core, other users, executables the host runs as root, root's cron.
const SYSTEM: &[&str] = &["/proc", "/sys", "/dev", "/etc", "/boot", "/root", "/run", "/var/run", "/var/lib/docker", "/var/lib/containerd", "/var/lib/incus", "/var/lib/lxd", "/var/lib/cloudos", "/var/lib/kubelet", "/var/spool/cron", "/lib/modules", "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/home", "/snap", "/var/snap"];

/// Socket file names of container runtimes: whoever holds one runs anything on the host as root.
fn is_runtime_socket(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else { return false };
    matches!(name, "docker.sock" | "containerd.sock" | "containerd.sock.ttrpc" | "podman.sock" | "crio.sock" | "cri-dockerd.sock" | "dockershim.sock" | "buildkitd.sock")
}

/// Docker's default capability set: adding one of these changes nothing against an ordinary container.
const DEFAULT_CAPS: &[&str] = &["AUDIT_WRITE", "CHOWN", "DAC_OVERRIDE", "FOWNER", "FSETID", "KILL", "MKNOD", "NET_BIND_SERVICE", "NET_RAW", "SETFCAP", "SETGID", "SETPCAP", "SETUID", "SYS_CHROOT"];
/// Capabilities that equal the host: ALL — every one of them; SYS_ADMIN — mounts and namespaces, the classic escapes;
/// SYS_MODULE — kernel modules are kernel code; SYS_PTRACE — reads and steers other processes; SYS_RAWIO — raw ports and
/// memory; SYS_BOOT — kexec a new kernel (containers share the host's user namespace); DAC_READ_SEARCH — open_by_handle_at
/// reads any host file; BPF and PERFMON — kernel programs and watching the whole host; MAC_ADMIN and MAC_OVERRIDE — the
/// AppArmor guard itself.
const DANGER_CAPS: &[&str] = &["ALL", "SYS_ADMIN", "SYS_MODULE", "SYS_PTRACE", "SYS_RAWIO", "SYS_BOOT", "DAC_READ_SEARCH", "BPF", "PERFMON", "MAC_ADMIN", "MAC_OVERRIDE"];
/// Known capabilities beyond the default set that reach the host only in part (its network setup, clock, scheduling, limits).
const WARN_CAPS: &[&str] = &["NET_ADMIN", "SYS_TIME", "SYS_NICE", "SYS_RESOURCE", "IPC_LOCK", "IPC_OWNER", "LEASE", "LINUX_IMMUTABLE", "NET_BROADCAST", "SYS_PACCT", "SYS_TTY_CONFIG", "WAKE_ALARM", "BLOCK_SUSPEND", "AUDIT_CONTROL", "AUDIT_READ", "SYSLOG", "CHECKPOINT_RESTORE"];

/// Service keys of the compose specification the checklist knows and that reach nothing on the host by themselves.
/// `hostname`/`domainname` only name the container to itself: Docker's DNS answers container names, service names and
/// network aliases, never a hostname.
const PLAIN_SERVICE_KEYS: &[&str] = &[
    "annotations", "attach", "blkio_config", "cap_drop", "command", "cpu_count", "cpu_percent", "cpu_period", "cpu_quota", "cpu_rt_period", "cpu_rt_runtime", "cpu_shares", "cpus", "cpuset",
    "credential_spec", "depends_on", "develop", "dns", "dns_opt", "dns_search", "domainname", "entrypoint", "expose", "external_links", "extra_hosts", "group_add", "healthcheck", "hostname", "image", "init",
    "isolation", "links", "mac_address", "mem_limit", "mem_reservation", "mem_swappiness", "memswap_limit", "pids_limit", "platform",
    "profiles", "read_only", "restart", "scale", "shm_size", "stdin_open", "stop_grace_period", "stop_signal", "storage_opt", "tmpfs", "tty", "ulimits", "user", "working_dir",
];

#[derive(Clone, Copy, PartialEq)]
enum Src {
    /// short volume syntax: a path (`/`, `.`, `~`) or a volume name
    Short,
    /// a host path whatever it starts with (long `type: bind`, env_file, secrets' `file:`, a build context)
    Path,
}

/// Where a bind source lives: an absolute host path, or a path inside the stack directory (`./…`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum BindRoot {
    Host,
    Stack,
}

/// A host directory or file mounted into a container (recorded for the nested-bind check).
struct Bind {
    service: String,
    root: BindRoot,
    path: PathBuf,
    writable: bool,
    shown: String,
}

struct Scanner<'s, 'a> {
    ctx: &'s Ctx<'a>,
    services: BTreeSet<String>,
    networks: &'s Map<String, Value>,
    volumes: &'s Map<String, Value>,
    secrets: &'s Map<String, Value>,
    configs: &'s Map<String, Value>,
    /// top-level declarations a service refers to: (section, key)
    used: BTreeSet<(&'static str, String)>,
    binds: Vec<Bind>,
    out: Vec<Item>,
}

impl Scanner<'_, '_> {
    fn push(&mut self, service: &str, code: &str, level: Level, detail: Option<String>) { self.out.push(item(service, code, level, detail)); }
    /// `installer_env`: a reference to a variable of the installer (Komodo, its Periphery) — its passwords and keys live
    /// there (case-sensitive, as compose is).
    fn installer_env(&mut self, service: &str, text: &str) {
        if !text.contains('$') { return; }
        for name in interpolation_refs(text) { self.installer_name(service, &name); }
    }
    /// A variable compose fills in: an installer secret is danger. A stack env value is not looked into: the core reads it
    /// as Compose would and hands over the result single-quoted (`env_file_text`) — one that refers to the installer's
    /// variables is refused there (`env_resolve`), so nothing of theirs reaches Compose through a value.
    fn installer_name(&mut self, service: &str, name: &str) {
        if installer_secret(name) { self.push(service, "installer_env", Level::Danger, Some(name.to_string())); }
    }
    /// A name compose passes through from its own environment with no `$` (`environment: [NAME]`, `NAME:` with no value, a
    /// bare build arg, `secrets.<x>.environment`).
    fn passed_through(&mut self, service: &str, name: &str) {
        let n = name.trim();
        if !n.is_empty() { self.installer_name(service, n); }
    }
    /// The host network: with the loopback key not enforced, an app there reaches the core's whole API on 127.0.0.1.
    fn host_network_level(&self) -> Level { if self.ctx.loopback_key_enforced { Level::Warn } else { Level::Danger } }
    /// A string of the resolved value as it is: `canonical` interpolated it already, and Compose will not again (every `$`
    /// is doubled in the text it gets). Kept as a function so the readings below stay those of Compose's fields.
    fn interp(&self, s: &str) -> (String, bool) { (s.to_string(), false) }
    /// A boolean as compose reads it (after interpolation); None — not a boolean the core can tell.
    fn truthy(&self, v: &Value) -> Option<bool> {
        match v {
            Value::Null => Some(false),
            Value::Bool(b) => Some(*b),
            Value::Number(n) => Some(n.as_f64() != Some(0.0)),
            Value::String(s) => match self.interp(s) {
                (t, false) => match t.trim().to_ascii_lowercase().as_str() { "true" | "yes" | "on" | "1" | "y" | "t" => Some(true), "false" | "no" | "off" | "0" | "n" | "f" | "" => Some(false), _ => None },
                _ => None,
            },
            _ => None,
        }
    }
    /// A scalar field interpolated: Some(text) when the core can tell it, None when not (or not a scalar).
    fn text(&self, v: &Value) -> Option<String> { scalar(v).map(|t| self.interp(&t)).filter(|(_, u)| !u).map(|(t, _)| t) }

    /// Top-level `name:` — the compose project. The installer passes its own `-p <app>` today, but the gate does not lean on
    /// that: another app's name would reuse its volumes and networks, a platform project's would take over its containers.
    fn project_name(&mut self, v: &Value) {
        if v.is_null() { return; }
        match self.text(v) {
            // empty: Compose names the project by the installer's `-p <app>`
            Some(n) if n.is_empty() || n == self.ctx.app => {}
            Some(n) => { let level = if matches_any(&n, &self.ctx.platform_projects) { Level::Danger } else { Level::Warn }; self.push("", "shared_namespace", level, Some(format!("project={n}"))) }
            None => self.push("", "shared_namespace", Level::Danger, Some(format!("project={}", raw(v)))),
        }
    }

    fn service(&mut self, name: &str, svc: &Value) {
        let Some(o) = svc.as_object() else {
            if !svc.is_null() { self.push(name, "unknown", Level::Danger, Some(format!("service: {}", raw(svc)))); }
            return;
        };
        for (k, v) in o {
            match k.as_str() {
                "privileged" => { if self.truthy(v) != Some(false) { self.push(name, "privileged", Level::Danger, None); } }
                "use_api_socket" => { if self.truthy(v) != Some(false) { self.push(name, "docker_socket", Level::Danger, None); } }
                "volumes" => self.service_volumes(name, v),
                "devices" => self.devices(name, v),
                "device_cgroup_rules" => self.cgroup_rules(name, v),
                "cap_add" => self.caps(name, v),
                "security_opt" => self.security_opt(name, v),
                "network_mode" => self.network_mode(name, v),
                "networks" => self.service_networks(name, v),
                "pid" => self.namespace(name, "pid", v, Some(("host_pid", Level::Danger))),
                "ipc" => self.namespace(name, "ipc", v, Some(("host_ipc", Level::Warn))),
                "uts" => self.namespace(name, "uts", v, None),
                "userns_mode" => match scalar(v).map(|t| self.interp(&t)) {
                    None if v.is_null() => {}
                    Some((t, false)) if t.is_empty() => {}
                    Some((t, false)) if t == "host" => self.push(name, "host_userns", Level::Danger, None),
                    _ => self.push(name, "host_userns", Level::Danger, Some(raw(v))),
                },
                "cgroup" => match scalar(v).map(|t| self.interp(&t)) {
                    None if v.is_null() => {}
                    Some((t, false)) if t.is_empty() || t == "private" => {}
                    Some((t, false)) if t == "host" => self.push(name, "host_cgroup", Level::Warn, None),
                    _ => self.push(name, "host_cgroup", Level::Warn, Some(format!("cgroup={}", raw(v)))),
                },
                "cgroup_parent" => match scalar(v).map(|t| self.interp(&t)) {
                    None if v.is_null() => {}
                    Some((t, false)) if t.is_empty() => {}
                    Some((t, false)) => self.push(name, "host_cgroup", Level::Warn, Some(format!("cgroup_parent={t}"))),
                    _ => self.push(name, "host_cgroup", Level::Warn, Some(format!("cgroup_parent={}", raw(v)))),
                },
                // the host's OOM killer then picks the host's own processes first (the core among them)
                "oom_score_adj" => match scalar(v).map(|t| self.interp(&t)) {
                    None if v.is_null() => {}
                    Some((t, false)) if t.trim().parse::<i64>().is_ok_and(|n| n >= 0) => {}
                    Some((t, false)) => self.push(name, "host_cgroup", Level::Warn, Some(format!("oom_score_adj={t}"))),
                    _ => self.push(name, "host_cgroup", Level::Warn, Some(format!("oom_score_adj={}", raw(v)))),
                },
                "oom_kill_disable" => { if self.truthy(v) != Some(false) { self.push(name, "host_cgroup", Level::Warn, Some("oom_kill_disable".into())); } }
                "runtime" => match scalar(v).map(|t| self.interp(&t)) {
                    None if v.is_null() => {}
                    Some((t, false)) if t.is_empty() || t == "runc" => {}
                    Some((t, false)) if t == "nvidia" => self.push(name, "gpu", Level::Info, None),
                    Some((t, false)) => self.push(name, "runtime", Level::Warn, Some(t)),
                    _ => self.push(name, "runtime", Level::Warn, Some(raw(v))),
                },
                "gpus" => { if !v.is_null() { self.push(name, "gpu", Level::Info, None); } }
                "models" => { if !v.is_null() { self.push(name, "runtime", Level::Warn, Some("models".into())); } }
                "deploy" => self.deploy(name, v),
                "sysctls" => self.sysctls(name, v),
                "ports" => self.ports(name, v),
                "build" => self.build(name, v, o.get("image")),
                "pull_policy" => { if self.text(v).is_some_and(|t| t == "build") { self.push(name, "build", Level::Warn, None); } }
                "environment" => self.environment(name, v),
                "env_file" | "label_file" => self.files(name, k, v),
                "labels" => self.labels(name, v),
                "logging" => self.logging(name, v),
                "container_name" => self.container_name(name, v),
                "extends" => match v {
                    Value::String(_) | Value::Null => {}
                    Value::Object(e) => { if let Some(f) = e.get("file") { self.push(name, "foreign_file", Level::Danger, Some(scalar(f).unwrap_or_else(|| raw(f)))); } }
                    other => self.push(name, "unknown", Level::Danger, Some(format!("extends: {}", raw(other)))),
                },
                "volumes_from" => self.volumes_from(name, v),
                "secrets" => self.refs(name, "secrets", v),
                "configs" => self.refs(name, "configs", v),
                "provider" => match v.get("type").and_then(scalar) {
                    Some(t) => self.push(name, "runtime", Level::Warn, Some(format!("provider {t}"))),
                    None => self.push(name, "runtime", Level::Warn, Some(format!("provider {}", raw(v)))),
                },
                "post_start" | "pre_stop" => self.hooks(name, k, v),
                "volume_driver" => match scalar(v).map(|t| self.interp(&t)) {
                    None if v.is_null() => {}
                    Some((t, false)) if t.is_empty() || t == "local" => {}
                    _ => self.push(name, "foreign_volume", Level::Warn, Some(format!("volume_driver {}", raw(v)))),
                },
                k if PLAIN_SERVICE_KEYS.contains(&k) || k.starts_with("x-") => {}
                other => self.push(name, "unknown", Level::Danger, Some(other.to_string())),
            }
        }
    }

    // ------------------------------------------------------------------ paths

    fn service_volumes(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "host_path", Level::Danger, Some(raw(v))); } return };
        for e in list {
            match e {
                Value::String(s) => {
                    // compose interpolates the whole document first and parses the short syntax afterwards: a `:` may come
                    // from a value or a default. Text the core cannot resolve with certainty is refused.
                    let (t, unknown) = self.interp(s);
                    if unknown { self.push(svc, "host_path", Level::Danger, Some(s.clone())); continue; }
                    // an empty spec (a reference that resolved to nothing): Compose refuses it; no path the core can name
                    if t.trim().is_empty() { self.push(svc, "host_path", Level::Danger, Some(format!("«{t}»"))); continue; }
                    let parts: Vec<&str> = t.split(':').collect();
                    match parts.len() {
                        1 => {} // an anonymous volume: a target only
                        2 | 3 => {
                            // the edge CA's public root: exactly `<dir>:<target>:ro`. Any other option makes it a directory
                            // of the core again — `rw` after `ro` wins, `Z` relabels it away from the other apps, a
                            // propagation mode lets mounts travel back to the host
                            if parts.len() == 3 && parts[1].starts_with('/') && parts[2] == "ro" && self.edge_ca_mount(parts[0]) { self.record_bind(svc, parts[0], false); continue; }
                            // the options as Compose reads them: in order, the last of `ro` and `rw` wins, anything it does
                            // not know — ` ro` with a blank, `RO` — is ignored and the mount stays writable. A target of one
                            // letter Compose takes for a Windows drive (`src:e:ro` → the target `e:ro`, no options at all)
                            let drive = parts.len() == 3 && parts[1].len() == 1 && parts[1].as_bytes()[0].is_ascii_alphabetic();
                            let ro = !drive && parts.get(2).is_some_and(|m| m.split(',').fold(false, |ro, o| match o { "ro" => true, "rw" => false, _ => ro }));
                            self.source_text(svc, parts[0], Src::Short, Some(!ro));
                        }
                        _ => self.push(svc, "host_path", Level::Danger, Some(s.clone())),
                    }
                }
                Value::Object(o) => {
                    // a read-only flag the core cannot tell counts as writable
                    let writable = o.get("read_only").map(|r| self.truthy(r) != Some(true)).unwrap_or(true);
                    let src = o.get("source").and_then(scalar);
                    let typ = match o.get("type") { None | Some(Value::Null) => None, Some(t) => Some(self.text(t).unwrap_or_else(|| "?".into())) };
                    match typ.as_deref() {
                        Some("bind") => match src {
                            // the edge CA's public root in the long form: a bind, `read_only: true`, and nothing else said
                            // about the mount (no `bind:` options — propagation, SELinux label)
                            Some(p) if o.get("read_only") == Some(&Value::Bool(true)) && o.keys().all(|k| matches!(k.as_str(), "type" | "source" | "target" | "read_only")) && self.edge_ca_mount(&p) => self.record_bind(svc, &p, false),
                            Some(p) => self.source(svc, &p, Src::Path, Some(writable)),
                            None => self.push(svc, "host_path", Level::Danger, Some(raw(e))),
                        },
                        Some("volume") => {
                            if let Some(n) = src { match self.interp(&n) { (n, false) => { if !n.is_empty() { self.named_volume(svc, &n, Some(writable)); } } _ => self.push(svc, "foreign_volume", Level::Danger, Some(raw(e))) } }
                        }
                        Some("tmpfs") | Some("image") => {}
                        // compose wants a type; without one the source is read like the short syntax
                        None => { if let Some(p) = src { self.source(svc, &p, Src::Short, Some(writable)); } }
                        Some(_) => self.push(svc, "host_path", Level::Danger, Some(raw(e))),
                    }
                    // a subpath that climbs out of the volume reaches whatever lies around its directory
                    for sub in ["volume", "image"] {
                        if let Some(sp) = o.get(sub).and_then(|x| x.get("subpath")).and_then(scalar) {
                            let (t, unk) = self.interp(&sp);
                            if unk || t.starts_with('/') || Path::new(&t).components().any(|c| c == Component::ParentDir) { self.push(svc, "host_path", Level::Danger, Some(format!("subpath {sp}"))); }
                        }
                    }
                }
                other => self.push(svc, "host_path", Level::Danger, Some(raw(other))),
            }
        }
    }

    /// `src` is exactly the directory with the edge CA's public root (`Ctx::edge_ca_dir`). Asked only for a bind mount
    /// written in the plainest read-only form (`service_volumes`): there it is no item — the directory holds one
    /// certificate that every device of the owner trusts already. Writable, with any further option, through a named
    /// volume (Docker copies an image's files into an empty one), a file inside it or a directory above it — a directory of
    /// the core like any other.
    fn edge_ca_mount(&self, src: &str) -> bool {
        let Some(dir) = self.ctx.edge_ca_dir.as_deref().map(normalize) else { return false };
        if !src.starts_with('/') || normalize(Path::new(src)) != dir { return false }
        // a link in the directory's own place leads elsewhere — into the rest of the core's state, for one — and Docker
        // follows it: then the mount is of whatever it leads to. Links above it are the host's own layout (a state directory
        // reached through one); a directory that is not there yet is made by the core before the deploy
        match (self.ctx.realpath, dir.parent(), dir.file_name()) {
            (Some(rp), Some(parent), Some(name)) => matches!((rp(&dir), rp(parent)), (Some(real), Some(above)) if real == above.join(name)),
            _ => true,
        }
    }

    /// The host side of a mount or of a file compose reads on the host, as written: interpolated first, a text the core
    /// cannot resolve with certainty is danger. `mount` — Some(writable) for a mount into a container.
    fn source(&mut self, svc: &str, raw_src: &str, kind: Src, mount: Option<bool>) {
        match self.interp(raw_src) {
            (s, false) => self.source_text(svc, &s, kind, mount),
            _ => self.push(svc, "host_path", Level::Danger, Some(raw_src.to_string())),
        }
    }

    /// The host side, already interpolated. A path longer than the kernel takes is not walked at all.
    fn source_text(&mut self, svc: &str, s: &str, kind: Src, mount: Option<bool>) {
        if path_too_long(s) { return self.push(svc, "unknown", Level::Danger, Some(long_path(s))); }
        if kind == Src::Short && s.contains(':') { self.push(svc, "host_path", Level::Danger, Some(s.to_string())); return; }
        if kind == Src::Short && !s.is_empty() && !s.starts_with(['/', '.', '~']) { self.named_volume(svc, s, mount); return; }
        // the stack directory itself, writable: the installer keeps the stack's files there and Compose reads them at the next
        // deploy — an `.env` the app leaves there would be read as the stack's environment
        if mount == Some(true) && stack_dir_itself(s) { self.push(svc, "host_system_path", Level::Danger, Some(format!("{s} (stack directory)"))); }
        if let Some(w) = mount { self.record_bind(svc, s, w); }
        if let Some((code, level, detail)) = self.classify(s, kind) { self.push(svc, code, level, detail); }
    }

    fn record_bind(&mut self, svc: &str, s: &str, writable: bool) {
        let (root, path) = if s.starts_with('/') {
            (BindRoot::Host, normalize(Path::new(s)))
        } else if s.is_empty() || s.starts_with('~') {
            return;
        } else {
            let mut p = PathBuf::new();
            for c in Path::new(s).components() { match c { Component::ParentDir => { if !p.pop() { return; } } Component::Normal(x) => p.push(x), _ => {} } }
            (BindRoot::Stack, p)
        };
        self.binds.push(Bind { service: svc.to_string(), root, path, writable, shown: s.to_string() });
    }

    /// A bind source below another bind source of the same compose that the app can write: Docker resolves each source again
    /// at every container start, so the running app can replace a directory on the way with a link — the next start (its
    /// restart policy is enough) mounts wherever the link points. Two binds of one path are not that: the parent of the
    /// shared source is in neither. Warn, not danger: a latent path that needs a second start after the app has made the
    /// link, not access the compose is given outright — still blocking, and its sentence says what can happen. The structural
    /// cure (mounting the inner directory so that it cannot be replaced) is stage 2. The nesting is looked for in the paths
    /// as written and, for host paths, where they really lead on this host (links followed, as the link check does): a link
    /// inside the data directory hides that one bind lies below another.
    fn nested_binds(&mut self) {
        // where each host path really leads; one longer than the kernel takes is not walked further (an item)
        let mut long = vec![];
        let real: Vec<Option<PathBuf>> = self.binds.iter().map(|b| {
            let r = if b.root == BindRoot::Host { self.ctx.realpath.and_then(|rp| rp(&b.path)).map(|r| normalize(&r)) } else { None };
            match r { Some(r) if path_too_long(&r.to_string_lossy()) => { long.push((b.service.clone(), long_path(&r.to_string_lossy()))); None } r => r }
        }).collect();
        for (svc, d) in long { self.push(&svc, "unknown", Level::Danger, Some(d)); }
        // the writable sources, as written and as resolved, in a tree of their components; a bind is nested when one of its
        // parents ends a writable source — found walking its own components once (linear in the paths, whatever their number)
        let mut tree = PathTree::default();
        for (b, r) in self.binds.iter().zip(&real).filter(|(b, _)| b.writable) {
            tree.insert(b.root as usize, &b.path);
            if let Some(r) = r { tree.insert(2, r); }
        }
        let found: Vec<(String, String)> = self.binds.iter().zip(&real).filter(|(b, r)| tree.below_one(b.root as usize, &b.path) || r.as_ref().is_some_and(|r| tree.below_one(2, r))).map(|(b, _)| (b.service.clone(), b.shown.clone())).collect();
        for (svc, shown) in found { self.push(&svc, "nested_bind", Level::Warn, Some(shown)); }
    }

    /// Where a host path (already interpolated) leads: None — the app's own or harmless.
    fn classify(&self, s: &str, kind: Src) -> Option<(&'static str, Level, Option<String>)> {
        if s.is_empty() { return None; }
        if s.starts_with('~') { return Some(("host_system_path", Level::Danger, Some(s.to_string()))); }
        if !s.starts_with('/') {
            if kind == Src::Short && !s.starts_with('.') { return None; } // a volume name
            // relative to the stack directory, which lives among every app's stack files of the installer
            let mut depth: i64 = 0;
            for c in Path::new(s).components() { match c { Component::ParentDir => depth -= 1, Component::Normal(_) => depth += 1, _ => {} } if depth < 0 { return Some(("host_system_path", Level::Danger, Some(s.to_string()))); } }
            return None;
        }
        let p = normalize(Path::new(s));
        if p.starts_with(&self.ctx.data_dir) && !self.ctx.core_dirs.iter().any(|c| related(&p, c, &self.ctx.apps_root)) {
            // the app writes its data directory: a link it left there leads wherever it points
            if let Some(rp) = self.ctx.realpath {
                let own = rp(&self.ctx.data_dir).map(|d| normalize(&d)).unwrap_or_else(|| self.ctx.data_dir.clone());
                if let Some(real) = rp(Path::new(s)).map(|r| normalize(&r)) {
                    if path_too_long(&real.to_string_lossy()) { return Some(("unknown", Level::Danger, Some(long_path(&real.to_string_lossy())))); }
                    if !real.starts_with(&own) { return self.classify_abs(&real); }
                }
            }
            return None;
        }
        self.classify_abs(&p)
    }

    fn classify_abs(&self, p: &Path) -> Option<(&'static str, Level, Option<String>)> {
        let d = Some(p.display().to_string());
        if p == Path::new("/") { return Some(("host_root", Level::Danger, None)); }
        if is_runtime_socket(p) || self.ctx.sockets.iter().any(|s| normalize(s) == p) { return Some(("docker_socket", Level::Danger, None)); }
        if HARMLESS.iter().any(|h| p == Path::new(h)) { return None; }
        // reading Docker through the core: the owner decides, the scope stays the core's default
        if self.ctx.docker_view_dir.as_deref().map(normalize).as_deref() == Some(p) { return Some(("docker_read", Level::Warn, None)); }
        if self.ctx.core_dirs.iter().any(|c| related(p, c, &self.ctx.apps_root)) || self.ctx.apps_root.starts_with(p) { return Some(("host_system_path", Level::Danger, d)); }
        if p.starts_with(&self.ctx.data_dir) { return None; }
        if SHARED_TEMP.iter().any(|t| p == Path::new(t)) { return Some(("host_system_path", Level::Danger, d)); }
        // one device node bound as a volume is a device passed in (`/dev` as a whole stays a system path)
        if p.starts_with("/dev") && p != Path::new("/dev") { return Some(("device", device_level(p), d)); }
        if SYSTEM.iter().any(|s| { let s = Path::new(s); p.starts_with(s) || s.starts_with(p) }) { return Some(("host_system_path", Level::Danger, d)); }
        Some(("host_path", Level::Warn, d))
    }

    fn named_volume(&mut self, svc: &str, name: &str, mount: Option<bool>) {
        self.used.insert(("volumes", name.to_string()));
        if let Some(def) = self.volumes.get(name) { self.volume_def(svc, name, def, mount); }
        // not declared: compose refuses the file
    }

    fn volume_def(&mut self, svc: &str, key: &str, def: &Value, mount: Option<bool>) {
        let o = match def { Value::Null => return, Value::Object(o) => o, other => { self.push(svc, "foreign_volume", Level::Warn, Some(format!("{key}: {}", raw(other)))); return } };
        if let Some(l) = o.get("labels") { self.labels(svc, l); }
        let name = match o.get("name") { None | Some(Value::Null) => Ok(None), Some(n) => self.text(n).map(Some).ok_or(()) };
        let external = match o.get("external") {
            Some(Value::Object(e)) => { let n = e.get("name").map(|n| self.text(n).unwrap_or_else(|| raw(n))); return self.push(svc, "foreign_volume", Level::Warn, Some(n.unwrap_or_else(|| key.to_string()))) }
            Some(v) => self.truthy(v) != Some(false),
            None => false,
        };
        let name = match name { Ok(n) => n, Err(()) => { self.push(svc, "foreign_volume", Level::Danger, Some(format!("{key}: {}", raw(def)))); return } };
        if external { let n = name.unwrap_or_else(|| key.to_string()); let level = self.platform_volume(&n); self.push(svc, "foreign_volume", level, Some(n)); return; }
        if let Some(n) = name.filter(|n| !n.starts_with(&format!("{}_", self.ctx.app))) { let level = self.platform_volume(&n); self.push(svc, "foreign_volume", level, Some(n)); }
        let driver = match o.get("driver") { None | Some(Value::Null) => Some(String::new()), Some(d) => self.text(d) };
        let local = matches!(driver.as_deref(), Some("") | Some("local"));
        match &driver {
            _ if local => {}
            Some(d) => self.push(svc, "foreign_volume", Level::Warn, Some(format!("{key} (driver {d})"))),
            None => self.push(svc, "foreign_volume", Level::Danger, Some(format!("{key} (driver {})", raw(&o["driver"])))),
        }
        match o.get("driver_opts") {
            None | Some(Value::Null) => {}
            Some(Value::Object(opts)) if opts.is_empty() => {}
            // a plugin's options mean what the plugin says, mounts of host paths included
            Some(Value::Object(_)) if !local => self.push(svc, "foreign_volume", Level::Danger, Some(format!("{key} (driver {} with options)", driver.unwrap_or_default()))),
            Some(Value::Object(opts)) => self.local_volume_opts(svc, key, opts, mount),
            Some(other) => self.push(svc, "foreign_volume", Level::Danger, Some(format!("{key}: {}", raw(other)))),
        }
    }

    /// A volume of one of the platform's own projects (`<project>_…`: the edge's `03-edge_caddy-data` holds its CA's private
    /// key, the installer's hold its database) is danger; any other foreign one warn.
    fn platform_volume(&self, n: &str) -> Level {
        let platform = self.ctx.platform_projects.iter().any(|p| match p.strip_suffix('*') { Some(pre) => n.starts_with(pre), None => n.starts_with(&format!("{p}_")) });
        if platform { Level::Danger } else { Level::Warn }
    }

    /// `driver_opts` of the local driver: dockerd hands `type`, `o` and `device` to mount(2) in the host's mount namespace as
    /// they are. An allowlist: with `bind` or `rbind` among the flags of `o` the kernel binds `device` whatever `type` says
    /// (MS_BIND is handled before the filesystem type is looked at), so `device` is judged as a bind source — an absolute
    /// path, the importer's own shape being a directory in the app's data (`type: none`, `o: bind`); a tmpfs with size, mode
    /// and owner options only is memory. Everything else — another filesystem (sysfs, proc, an overlay of host directories, a
    /// raw disk), a network share, a relative or empty device (resolved against dockerd's working directory, `/`), a flag or
    /// an option the core does not know — is danger.
    fn local_volume_opts(&mut self, svc: &str, key: &str, opts: &Map<String, Value>, mount: Option<bool>) {
        const PLAIN_FLAGS: &[&str] = &["ro", "rw", "nosuid", "nodev", "noexec", "noatime", "nodiratime", "relatime"];
        const TMPFS_OPTS: &[&str] = &["size=", "mode=", "uid=", "gid=", "nr_inodes=", "nr_blocks="];
        let field = |k: &str| match opts.get(k) { None | Some(Value::Null) => Some(String::new()), Some(v) => self.text(v) };
        let (Some(typ), Some(o)) = (field("type"), field("o")) else { return self.push(svc, "host_system_path", Level::Danger, Some(format!("{key} {}", raw(&Value::Object(opts.clone()))))) };
        let typ = typ.trim().to_ascii_lowercase();
        let flags: Vec<String> = o.split(',').map(|x| x.trim().to_ascii_lowercase()).filter(|x| !x.is_empty()).collect();
        let known_keys = opts.keys().all(|k| matches!(k.as_str(), "type" | "o" | "device"));
        let device = opts.get("device").filter(|d| !d.is_null());
        let shown = if o.trim().is_empty() { format!("{key} type={typ}") } else { format!("{key} type={typ} o={o}") };
        if flags.iter().any(|f| f == "bind" || f == "rbind") {
            if !known_keys || !flags.iter().all(|f| f == "bind" || f == "rbind" || PLAIN_FLAGS.contains(&f.as_str())) {
                return self.push(svc, "host_system_path", Level::Danger, Some(shown));
            }
            return match device.map(|d| (scalar(d).unwrap_or_else(|| raw(d)), self.text(d))) {
                Some((_, Some(t))) if t.starts_with('/') => self.source_text(svc, &t, Src::Path, mount),
                Some((r, _)) => self.push(svc, "host_system_path", Level::Danger, Some(format!("{key} device={r}"))),
                None => self.push(svc, "host_system_path", Level::Danger, Some(format!("{key} device="))),
            };
        }
        let memory = typ == "tmpfs" && known_keys && flags.iter().all(|f| PLAIN_FLAGS.contains(&f.as_str()) || TMPFS_OPTS.iter().any(|p| f.starts_with(p)));
        if !memory { self.push(svc, "host_system_path", Level::Danger, Some(shown)); }
    }

    /// env_file / label_file: files Compose reads itself at the deploy, into the container's env or labels — a dotenv the core
    /// never sees, whose bare names and `${…}` Compose fills from its own environment, the installer's first (an app that
    /// writes such a file hands itself the installer's passwords at its next deploy). Danger always; accepted, it goes to the
    /// installer as it is (`foreign_file`'s words say so). A path outside the stack is judged as a path too.
    fn files(&mut self, svc: &str, field: &str, v: &Value) {
        let entries: Vec<&Value> = match v { Value::Null => vec![], Value::Array(a) => a.iter().collect(), other => vec![other] };
        for e in entries {
            match e.get("path").unwrap_or(e) {
                Value::String(p) => { self.push(svc, "foreign_file", Level::Danger, Some(format!("{field} {p}"))); self.source(svc, p, Src::Path, None) }
                other => self.push(svc, "foreign_file", Level::Danger, Some(format!("{field} {}", raw(other)))),
            }
        }
    }

    fn include(&mut self, v: &Value) {
        let entries: Vec<&Value> = match v { Value::Null => vec![], Value::Array(a) => a.iter().collect(), other => vec![other] };
        for e in entries {
            match e.get("path").unwrap_or(e) {
                Value::String(p) => self.push("", "foreign_file", Level::Danger, Some(p.clone())),
                Value::Array(ps) => { for p in ps { self.push("", "foreign_file", Level::Danger, Some(scalar(p).unwrap_or_else(|| raw(p)))); } }
                other => self.push("", "foreign_file", Level::Danger, Some(raw(other))),
            }
        }
    }

    /// Service `secrets:`/`configs:` point at top-level declarations whose `file:` is read on the host.
    fn refs(&mut self, svc: &str, section: &'static str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "unknown", Level::Danger, Some(format!("{section}: {}", raw(v)))); } return };
        for e in list {
            let Some(raw_name) = scalar(e).or_else(|| e.get("source").and_then(scalar)) else { self.push(svc, "unknown", Level::Danger, Some(format!("{section}: {}", raw(e)))); continue };
            let (name, unk) = self.interp(&raw_name);
            if unk { self.push(svc, "unknown", Level::Danger, Some(format!("{section}: {raw_name}"))); continue; }
            self.used.insert((section, name.clone()));
            let map = if section == "secrets" { self.secrets } else { self.configs };
            if let Some(def) = map.get(&name) { self.file_def(svc, def); }
        }
    }

    /// A top-level secret or config: `file:` is read on the host; `environment:` names a variable compose takes from its own
    /// environment.
    fn file_def(&mut self, svc: &str, def: &Value) {
        match def {
            Value::Null => {}
            Value::Object(o) => {
                if let Some(f) = o.get("file") { match scalar(f) { Some(p) => self.source(svc, &p, Src::Path, None), None => self.push(svc, "unknown", Level::Danger, Some(format!("file: {}", raw(f)))) } }
                if let Some(e) = o.get("environment") { match self.text(e) { Some(n) => self.passed_through(svc, &n), None => self.push(svc, "unknown", Level::Danger, Some(format!("environment: {}", raw(e)))) } }
            }
            other => self.push(svc, "unknown", Level::Danger, Some(raw(other))),
        }
    }

    fn volumes_from(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "foreign_volume", Level::Warn, Some(format!("volumes_from {}", raw(v)))); } return };
        for e in list {
            let Some(t) = self.text(e) else { self.push(svc, "foreign_volume", Level::Danger, Some(format!("volumes_from {}", raw(e)))); continue };
            let base = t.strip_suffix(":ro").or_else(|| t.strip_suffix(":rw")).unwrap_or(&t);
            if !base.starts_with("container:") && self.services.contains(base) { continue; }
            // a container outside the compose: every mount it has, whatever they are — the core cannot know them
            let level = if base.starts_with("container:") { Level::Danger } else { Level::Warn };
            self.push(svc, "foreign_volume", level, Some(format!("volumes_from {t}")));
        }
    }

    // ------------------------------------------------------------------ devices, capabilities, guards

    fn devices(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "device", Level::Danger, Some(raw(v))); } return };
        for e in list {
            let Some(text) = scalar(e).or_else(|| e.get("source").and_then(scalar)) else { self.push(svc, "device", Level::Danger, Some(raw(e))); continue };
            let (t, unknown) = self.interp(&text);
            if unknown { self.push(svc, "device", Level::Danger, Some(text)); continue; }
            // CDI names: vendor.com/class=name
            if !t.starts_with('/') && t.contains('=') {
                if t.starts_with("nvidia.com/gpu") { self.push(svc, "gpu", Level::Info, None); } else { self.push(svc, "device", Level::Warn, Some(t)); }
                continue;
            }
            let host = t.split(':').next().unwrap_or_default();
            if path_too_long(host) { self.push(svc, "unknown", Level::Danger, Some(long_path(host))); continue; }
            // a setting not filled yet (`${Z2M_DEVICE}:/dev/ttyACM0` with an empty value): Docker refuses it, nothing is reached
            if host.is_empty() { continue; }
            if !host.starts_with('/') { self.push(svc, "device", Level::Danger, Some(t)); continue; }
            let p = normalize(Path::new(host));
            if HARMLESS.iter().any(|h| p == Path::new(h)) { continue; }
            self.push(svc, "device", device_level(&p), Some(p.display().to_string()));
        }
    }

    fn cgroup_rules(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "device", Level::Danger, Some(raw(v))); } return };
        for e in list {
            let Some(text) = scalar(e) else { self.push(svc, "device", Level::Danger, Some(raw(e))); continue };
            let (t, unknown) = self.interp(&text);
            let t = t.trim().to_string();
            let parts: Vec<&str> = t.split_whitespace().collect();
            let level = match (unknown, parts.as_slice()) {
                (false, ["c", mm, ..]) => match mm.split_once(':') {
                    Some(("*", _)) | None => Level::Danger,
                    // memory devices: /dev/mem, /dev/kmem, /dev/port
                    Some(("1", "1" | "2" | "4" | "*")) => Level::Danger,
                    Some(_) => Level::Warn,
                },
                // a, b (block devices: raw disks — mknod is in the default capabilities) and anything unparsable
                _ => Level::Danger,
            };
            self.push(svc, "device", level, Some(t));
        }
    }

    fn caps(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "capability", Level::Danger, Some(raw(v))); } return };
        for e in list {
            let Some(text) = scalar(e) else { self.push(svc, "capability", Level::Danger, Some(raw(e))); continue };
            let (t, unknown) = self.interp(&text);
            let up = t.trim().to_ascii_uppercase();
            let cap = up.strip_prefix("CAP_").unwrap_or(&up).to_string();
            if unknown || cap.is_empty() { self.push(svc, "capability", Level::Danger, Some(text)); continue; }
            if DEFAULT_CAPS.contains(&cap.as_str()) { continue; }
            // a name the core does not know may be a new capability: as bad as the worst
            let level = if DANGER_CAPS.contains(&cap.as_str()) { Level::Danger } else if WARN_CAPS.contains(&cap.as_str()) { Level::Warn } else { Level::Danger };
            self.push(svc, "capability", level, Some(cap));
        }
    }

    fn security_opt(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "unconfined", Level::Danger, Some(raw(v))); } return };
        for e in list {
            let Some(text) = scalar(e) else { self.push(svc, "unconfined", Level::Danger, Some(raw(e))); continue };
            let (t, unknown) = self.interp(&text);
            let t = t.trim().to_string();
            let (k, val) = match t.find([':', '=']) { Some(i) => (t[..i].to_ascii_lowercase(), t[i + 1..].trim().to_string()), None => (t.to_ascii_lowercase(), String::new()) };
            let fine = !unknown && match k.as_str() {
                // false only lets a setuid binary gain privileges inside the container, as without the option
                "no-new-privileges" => true,
                "apparmor" => val == "docker-default",
                "seccomp" => val == "builtin" || val == "default",
                "mask" => true,
                // label (SELinux): disable and the spc_t kind switch it off; the core does not tell the others apart
                // systempaths=unconfined unmasks /proc and /sys; unmask, writable-cgroups and anything unknown are refused
                _ => false,
            };
            if !fine { self.push(svc, "unconfined", Level::Danger, Some(t)); }
        }
    }

    /// Labels the platform reads on containers and networks: `cloudos.*` is how the core knows its own (a project gate is
    /// `cloudos.kind: gate`) — danger; `com.docker.compose.*` is how it and the installer tell stacks apart — warn. Image
    /// labels of a build end up on the container as well.
    fn labels(&mut self, svc: &str, v: &Value) {
        let keys: Vec<String> = match v {
            Value::Object(o) => o.keys().cloned().collect(),
            Value::Array(a) => a.iter().filter_map(scalar).map(|e| self.interp(&e).0.split('=').next().unwrap_or_default().trim().to_string()).collect(),
            _ => vec![],
        };
        for k in keys {
            let lk = k.to_ascii_lowercase();
            if lk.starts_with("cloudos.") { self.push(svc, "platform_label", Level::Danger, Some(k)); } else if lk.starts_with("com.docker.compose.") { self.push(svc, "platform_label", Level::Warn, Some(k)); }
        }
    }

    /// `logging.driver`: dockerd itself, in the host's network namespace, sends the app's output where the options say —
    /// loopback services of the host included. The local drivers keep it on the host.
    fn logging(&mut self, svc: &str, v: &Value) {
        let d = match v { Value::Null => return, Value::Object(o) => match o.get("driver") { None | Some(Value::Null) => return, Some(d) => d }, other => return self.push(svc, "log_driver", Level::Warn, Some(raw(other))) };
        match self.text(d) {
            Some(t) if matches!(t.as_str(), "" | "json-file" | "local" | "none" | "journald") => {}
            Some(t) => self.push(svc, "log_driver", Level::Warn, Some(t)),
            None => self.push(svc, "log_driver", Level::Warn, Some(raw(d))),
        }
    }

    /// `container_name`: a fixed name is taken by whoever starts first. A name the platform uses or will use (a project gate
    /// the core takes for its own, the edge, the proxy, the installer) is danger; a name outside the app's own is warn —
    /// `<app>-…` included, because it is also the start of every app whose name extends this one.
    fn container_name(&mut self, svc: &str, v: &Value) {
        if v.is_null() { return; }
        let Some(n) = self.text(v) else { return self.push(svc, "container_name", Level::Danger, Some(raw(v))) };
        // empty: Compose names the container itself
        if n.is_empty() { return; }
        if matches_any(&n, &self.ctx.platform_containers) { return self.push(svc, "container_name", Level::Danger, Some(n)); }
        let app = self.ctx.app;
        let compose_own = n.strip_prefix(&format!("{app}-")).and_then(|r| r.rsplit_once('-')).is_some_and(|(s, d)| self.services.contains(s) && !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
        if !(n == app || n.starts_with(&format!("{app}_")) || compose_own) { self.push(svc, "container_name", Level::Warn, Some(n)); }
    }

    // ------------------------------------------------------------------ namespaces and networks

    /// `pid`, `ipc`, `uts`: `host` is the host's namespace; `service:x` of this compose is the app's own; anything else —
    /// `container:<name>` always, whatever the name looks like — shares with something outside the app.
    fn namespace(&mut self, svc: &str, field: &str, v: &Value, host: Option<(&str, Level)>) {
        if v.is_null() { return; }
        let Some(t) = self.text(v) else { return self.push(svc, "shared_namespace", Level::Warn, Some(format!("{field}={}", raw(v)))) };
        match t.as_str() {
            "" | "private" | "shareable" | "none" => {}
            "host" => match host { Some((code, level)) => self.push(svc, code, level, None), None => self.push(svc, "shared_namespace", Level::Warn, Some(format!("{field}=host"))) },
            other => {
                if self.own_service_ref(other) { return }
                // the process namespace of an app that reads Docker: its view of the broker, through `/proc/<pid>/root`
                let reader = field == "pid" && other.strip_prefix("container:").is_some_and(|n| self.ctx.docker_readers.iter().any(|a| n == a || n.starts_with(&format!("{a}-")) || n.starts_with(&format!("{a}_"))));
                let level = if reader { Level::Danger } else { self.container_level(other) };
                self.push(svc, "shared_namespace", level, Some(format!("{field}={other}")));
            }
        }
    }

    /// Sharing a namespace with a platform container (`container:<name>` naming the installer, the edge, the proxy, a gate) is
    /// danger: its processes' environment (the installer's passwords), its loopback services; any other container outside the
    /// app warn.
    fn container_level(&self, r: &str) -> Level {
        match r.strip_prefix("container:") { Some(n) if matches_any(n, &self.ctx.platform_containers) => Level::Danger, _ => Level::Warn }
    }

    /// `service:<x>` of this compose. A `container:` name is never taken for the app's own: another app's container can have
    /// the same shape (`ab-cd-db-1` is app `ab-cd`'s `db`, and could be app `ab`'s `cd-db`).
    fn own_service_ref(&self, r: &str) -> bool { r.strip_prefix("service:").is_some_and(|s| self.services.contains(s)) }

    fn network_mode(&mut self, svc: &str, v: &Value) {
        if v.is_null() { return; }
        let Some(t) = self.text(v) else { return self.push(svc, "host_network", Level::Danger, Some(raw(v))) };
        match t.as_str() {
            "" | "none" => {}
            "host" => { let level = self.host_network_level(); self.push(svc, "host_network", level, None) }
            m if m.starts_with("service:") || m.starts_with("container:") => { if !self.own_service_ref(m) { let level = self.container_level(m); self.push(svc, "shared_namespace", level, Some(format!("network_mode={m}"))); } }
            m if m.starts_with("ns:") => self.push(svc, "shared_namespace", Level::Warn, Some(format!("network_mode={m}"))),
            // a network by its name: the old proxy's, the platform's, Docker's default bridge or someone else's
            m if m == crate::importer::DOCKER_RO_NET => self.push(svc, "legacy_docker_proxy", Level::Danger, None),
            m if matches_any(m, &self.ctx.platform_networks) => self.push(svc, "foreign_network", Level::Danger, Some(m.to_string())),
            m => self.push(svc, "foreign_network", Level::Warn, Some(m.to_string())),
        }
    }

    fn service_networks(&mut self, svc: &str, v: &Value) {
        let entries: Vec<(String, Option<&Value>)> = match v {
            Value::Null => vec![],
            Value::Array(a) => a.iter().map(|x| (self.text(x).unwrap_or_else(|| raw(x)), None)).collect(),
            Value::Object(o) => o.iter().map(|(k, x)| (k.clone(), Some(x))).collect(),
            other => { self.push(svc, "foreign_network", Level::Warn, Some(raw(other))); vec![] }
        };
        for (k, attach) in entries {
            self.used.insert(("networks", k.clone()));
            let def = self.networks.get(&k);
            if let Some(def) = def { self.network_def(svc, &k, def); }
            // `default` is the project's own; any other undeclared name is refused by compose
            if let Some(al) = attach.and_then(|a| a.get("aliases")).filter(|a| !a.is_null()) { self.aliases(svc, &k, def, al); }
        }
    }

    /// The name the network `key` has on the host and whether it is external; None — the core cannot tell.
    fn network_identity(&self, key: &str, o: &Map<String, Value>) -> Option<(String, bool)> {
        let mut name = match o.get("name") { None | Some(Value::Null) => None, Some(n) => Some(self.text(n)?) };
        let external = match o.get("external") {
            Some(Value::Object(e)) => { if let Some(n) = e.get("name") { name = Some(self.text(n)?); } true }
            Some(v) => self.truthy(v)?,
            None => false,
        };
        Some((name.unwrap_or_else(|| if external { key.to_string() } else { format!("{}_{key}", self.ctx.app) }), external))
    }

    /// A network of the app's own: `<app>-net` or one compose makes for this project.
    fn own_network(&self, name: &str, external: bool) -> bool { name == format!("{}-net", self.ctx.app) || (!external && name.starts_with(&format!("{}_", self.ctx.app))) }

    fn network_def(&mut self, svc: &str, key: &str, def: &Value) {
        let o = match def { Value::Null => return, Value::Object(o) => o, other => { self.push(svc, "foreign_network", Level::Warn, Some(format!("{key}: {}", raw(other)))); return } };
        if let Some(l) = o.get("labels") { self.labels(svc, l); }
        let Some((name, external)) = self.network_identity(key, o) else { return self.push(svc, "foreign_network", Level::Danger, Some(format!("{key}: {}", raw(def)))) };
        if name == crate::importer::DOCKER_RO_NET {
            // the old shared proxy: the environment of every container on the host, whatever name or variable led here
            self.push(svc, "legacy_docker_proxy", Level::Danger, None);
        } else if self.ctx.networks.iter().any(|x| *x == name) || self.own_network(&name, external) || (external && name == "none") {
        } else if external && name == "host" {
            let level = self.host_network_level();
            self.push(svc, "host_network", level, None);
        } else if matches_any(&name, &self.ctx.platform_networks) {
            self.push(svc, "foreign_network", Level::Danger, Some(name.clone()));
        } else {
            self.push(svc, "foreign_network", Level::Warn, Some(name.clone()));
        }
        match o.get("driver").map(|d| (d, self.text(d))) {
            None | Some((Value::Null, _)) => {}
            Some((_, Some(d))) if d.is_empty() || d == "bridge" => {}
            // macvlan/ipvlan put the container on the host's LAN past the firewall; host, overlay and plugins are not the app's bridge
            Some((d, _)) => self.push(svc, "foreign_network", Level::Warn, Some(format!("{name} ({})", scalar(d).unwrap_or_else(|| raw(d))))),
        }
        // a network compose makes: bridge options (the host's NAT and filtering for it) and addresses the app chooses
        if !external {
            if let Some(Value::Object(d)) = o.get("driver_opts") { if !d.is_empty() { self.push(svc, "network_setting", Level::Warn, Some(format!("{name} driver_opts {}", d.keys().cloned().collect::<Vec<_>>().join(",")))); } }
            if let Some(i) = o.get("ipam").filter(|i| !i.is_null()) { self.push(svc, "network_setting", Level::Warn, Some(format!("{name} ipam {}", raw(i)))); }
        }
    }

    /// Aliases are names other containers of that network resolve to this one: on the app's own network they are its own; on
    /// a network it shares (a linked provider's, the shared app network) a name other than its own takes requests meant for
    /// someone else.
    fn aliases(&mut self, svc: &str, key: &str, def: Option<&Value>, al: &Value) {
        let shared = match def {
            None => false,
            Some(Value::Object(o)) => match self.network_identity(key, o) { Some((n, ext)) => !self.own_network(&n, ext), None => true },
            Some(_) => true,
        };
        if !shared { return; }
        let app = self.ctx.app;
        let names: Vec<String> = match al.as_array() { Some(a) => a.iter().map(|x| self.text(x).unwrap_or_else(|| raw(x))).collect(), None => vec![raw(al)] };
        for n in names {
            if !(n == app || n.starts_with(&format!("{app}.")) || n.starts_with(&format!("{app}_"))) { self.push(svc, "network_alias", Level::Warn, Some(format!("{key}: {n}"))); }
        }
    }

    fn ports(&mut self, svc: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "published_port", Level::Warn, Some(raw(v))); } return };
        for e in list {
            match e {
                Value::Number(n) => self.push(svc, "published_port", Level::Warn, Some(n.to_string())),
                Value::String(s) => {
                    let (t, unknown) = self.interp(s);
                    if unknown { self.push(svc, "published_port", Level::Warn, Some(s.clone())); continue; }
                    // [host_ip:][host_port:]container_port[/proto]; an IPv6 address is in brackets
                    let (ip, rest) = match t.strip_prefix('[') { Some(r) => match r.split_once("]:") { Some((ip, rest)) => (Some(ip.to_string()), rest.to_string()), None => (None, t.clone()) }, None => (None, t.clone()) };
                    let parts: Vec<&str> = rest.split(':').collect();
                    let ip = ip.or_else(|| (parts.len() == 3).then(|| parts[0].to_string()));
                    self.push(svc, "published_port", port_level(ip.as_deref()), Some(t));
                }
                Value::Object(o) => {
                    let ip = o.get("host_ip").and_then(scalar).map(|i| self.interp(&i));
                    let ip = match ip { Some((i, false)) => Some(i), Some((_, true)) => Some("?".to_string()), None => None };
                    let published = o.get("published").and_then(scalar).map(|p| self.interp(&p).0).unwrap_or_default();
                    let target = o.get("target").and_then(scalar).unwrap_or_default();
                    let proto = o.get("protocol").and_then(scalar).unwrap_or_else(|| "tcp".into());
                    let detail = format!("{}{published}:{target}/{proto}", ip.as_deref().map(|i| format!("{i}:")).unwrap_or_default());
                    self.push(svc, "published_port", port_level(ip.as_deref()), Some(detail));
                }
                other => self.push(svc, "published_port", Level::Warn, Some(raw(other))),
            }
        }
    }

    fn sysctls(&mut self, svc: &str, v: &Value) {
        match v {
            Value::Null => {}
            Value::Object(o) => { for k in o.keys() { self.push(svc, "sysctl", Level::Info, Some(k.clone())); } }
            Value::Array(a) => {
                for e in a {
                    match self.text(e) { Some(t) => { let k = t.split('=').next().unwrap_or_default().trim().to_string(); self.push(svc, "sysctl", Level::Info, Some(k)); } None => self.push(svc, "sysctl", Level::Warn, Some(raw(e))) }
                }
            }
            other => self.push(svc, "sysctl", Level::Warn, Some(raw(other))),
        }
    }

    fn deploy(&mut self, svc: &str, v: &Value) {
        let devs = v.get("resources").and_then(|r| r.get("reservations")).and_then(|r| r.get("devices"));
        match devs {
            None | Some(Value::Null) => {}
            Some(Value::Array(list)) => {
                for d in list {
                    let caps: Vec<String> = d.get("capabilities").and_then(|c| c.as_array()).map(|a| a.iter().filter_map(scalar).collect()).unwrap_or_default();
                    let nvidia = d.get("driver").and_then(scalar).as_deref() == Some("nvidia");
                    if caps.iter().any(|c| c == "gpu") || nvidia { self.push(svc, "gpu", Level::Info, None); } else { self.push(svc, "device", Level::Warn, Some(raw(d))); }
                }
            }
            Some(other) => self.push(svc, "device", Level::Danger, Some(raw(other))),
        }
    }

    /// The container's environment: names passed through from compose's own environment, and values that lead to Docker —
    /// the old shared proxy (danger, whatever spelling or variable led there) or the core's own broker (info).
    fn environment(&mut self, svc: &str, v: &Value) {
        let pairs: Vec<(String, Option<String>)> = match v {
            Value::Array(a) => a.iter().filter_map(scalar).map(|e| { let (t, _) = self.interp(&e); match t.split_once('=') { Some((k, v)) => (k.trim().to_string(), Some(v.to_string())), None => (t.trim().to_string(), None) } }).collect(),
            Value::Object(o) => o.iter().map(|(k, x)| (k.clone(), if x.is_null() { None } else { Some(scalar(x).map(|t| self.interp(&t).0).unwrap_or_else(|| raw(x))) })).collect(),
            _ => vec![],
        };
        for (k, val) in pairs {
            match val {
                None => self.passed_through(svc, &k),
                Some(val) if val.contains("cloudos-docker-ro") => self.push(svc, "legacy_docker_proxy", Level::Danger, None),
                Some(val) if k == "DOCKER_HOST" && val.starts_with("unix:///run/cloudos-docker/") => self.push(svc, "docker_read", Level::Warn, None),
                Some(_) => {}
            }
        }
    }

    fn hooks(&mut self, svc: &str, field: &str, v: &Value) {
        let Some(list) = v.as_array() else { if !v.is_null() { self.push(svc, "unknown", Level::Danger, Some(format!("{field}: {}", raw(v)))); } return };
        for h in list {
            match h.as_object() {
                // a hook runs inside the container; a privileged one has every capability there
                Some(o) => { if o.get("privileged").is_some_and(|p| self.truthy(p) != Some(false)) { self.push(svc, "privileged", Level::Danger, None); } }
                None => self.push(svc, "unknown", Level::Danger, Some(format!("{field}: {}", raw(h)))),
            }
        }
    }

    /// `build:` — the image is built on the host: info; a privileged build (its RUN steps can mount the host's disks like a
    /// privileged container) is danger; the host network or the host's SSH agent for it — warn; a context or a Dockerfile
    /// outside the stack directory reads host files. The result is tagged with the service's `image:` and `build.tags` in
    /// the host's one image store (`build_tag`).
    fn build(&mut self, svc: &str, v: &Value, image: Option<&Value>) {
        if v.is_null() { return; }
        // building runs the app's own instructions on the host's daemon: the owner decides
        self.push(svc, "build", Level::Warn, None);
        if let Some(i) = image.filter(|i| !i.is_null()) { self.build_tag(svc, i); }
        let o = match v { Value::String(c) => { self.build_context(svc, c, false); return } Value::Object(o) => o, other => { self.push(svc, "unknown", Level::Danger, Some(format!("build: {}", raw(other)))); return } };
        for (k, x) in o {
            match k.as_str() {
                "context" => match scalar(x) { Some(c) => self.build_context(svc, &c, false), None => self.push(svc, "unknown", Level::Danger, Some(format!("build.context: {}", raw(x)))) },
                "dockerfile" => {
                    if let Some(f) = scalar(x) {
                        match self.interp(&f) {
                            (t, false) => { if t.starts_with('/') || t.starts_with('~') || Path::new(&t).components().any(|c| c == Component::ParentDir) { self.source_text(svc, &t, Src::Path, None); } }
                            _ => self.push(svc, "host_path", Level::Danger, Some(f)),
                        }
                    }
                }
                "additional_contexts" => {
                    let vals: Vec<String> = match x { Value::Object(m) => m.values().filter_map(scalar).collect(), Value::Array(a) => a.iter().filter_map(scalar).map(|e| { let (t, u) = self.interp(&e); if u { e } else { t.split_once('=').map(|(_, p)| p.to_string()).unwrap_or(t) } }).collect(), _ => vec![] };
                    for c in vals { self.build_context(svc, &c, true); }
                }
                "tags" => match x { Value::Array(a) => { for t in a { self.build_tag(svc, t); } } Value::Null => {} other => self.push(svc, "build", Level::Danger, Some(format!("image={}", raw(other)))) },
                "args" => self.build_args(svc, x),
                "labels" => self.labels(svc, x),
                "privileged" => { if self.truthy(x) != Some(false) { self.push(svc, "build", Level::Danger, Some("privileged".into())); } }
                "network" => match scalar(x).map(|t| self.interp(&t)) {
                    None if x.is_null() => {}
                    Some((t, false)) if t.is_empty() || t == "default" || t == "none" => {}
                    Some((t, false)) => self.push(svc, "build", Level::Warn, Some(format!("network={t}"))),
                    _ => self.push(svc, "build", Level::Warn, Some(format!("network={}", raw(x)))),
                },
                "entitlements" => {
                    for e in x.as_array().map(|a| a.iter().filter_map(scalar).map(|e| self.interp(&e).0).collect::<Vec<_>>()).unwrap_or_default() {
                        match e.as_str() { "security.insecure" => self.push(svc, "build", Level::Danger, Some("privileged".into())), "network.host" => self.push(svc, "build", Level::Warn, Some("network=host".into())), other => self.push(svc, "build", Level::Warn, Some(format!("entitlement {other}"))) }
                    }
                }
                "ssh" => {
                    if !x.is_null() { self.push(svc, "build", Level::Warn, Some("ssh".into())); }
                    let entries: Vec<String> = match x { Value::Array(a) => a.iter().filter_map(scalar).collect(), Value::Object(m) => m.values().filter_map(scalar).collect(), other => scalar(other).into_iter().collect() };
                    for e in entries {
                        match self.interp(&e) {
                            (t, false) => { let p = t.split_once('=').map(|(_, p)| p.to_string()).unwrap_or(t); if p.starts_with('/') || p.starts_with('~') { self.source_text(svc, &p, Src::Path, None); } }
                            _ => self.push(svc, "host_path", Level::Danger, Some(e)),
                        }
                    }
                }
                "cache_from" | "cache_to" => {
                    for e in x.as_array().map(|a| a.iter().filter_map(scalar).collect::<Vec<_>>()).unwrap_or_default() {
                        let (t, unk) = self.interp(&e);
                        if unk { self.push(svc, "host_path", Level::Danger, Some(e)); continue; }
                        if t.split(',').any(|kv| kv.trim() == "type=local") { for kv in t.split(',') { if let Some(p) = kv.trim().strip_prefix("src=").or_else(|| kv.trim().strip_prefix("dest=")) { self.source_text(svc, p, Src::Path, None); } } }
                    }
                }
                "secrets" => self.refs(svc, "secrets", x),
                "target" | "platforms" | "pull" | "no_cache" | "shm_size" | "isolation" | "extra_hosts" | "ulimits" | "dockerfile_inline" | "provenance" | "sbom" => {}
                k if k.starts_with("x-") => {}
                other => self.push(svc, "unknown", Level::Danger, Some(format!("build.{other}"))),
            }
        }
    }

    /// A build context or an additional context. Remote only by compose-go's own starts; any other text is a directory the
    /// builder reads on the host — a `://` inside it is just a directory name the kernel walks through, so it is danger.
    /// Additional contexts may also name an image (`docker-image://`), another service or target, or an OCI layout on the
    /// host (`oci-layout://<path>`).
    fn build_context(&mut self, svc: &str, raw_c: &str, additional: bool) {
        let (c, unk) = self.interp(raw_c);
        if unk { return self.push(svc, "host_path", Level::Danger, Some(raw_c.to_string())); }
        // buildx takes an existing local directory before a remote address (`loadInputs`: `IsLocalDir` first): a text that
        // climbs with `..` is walked as the path it also is, whatever it starts with
        if path_too_long(&c) { return self.push(svc, "unknown", Level::Danger, Some(long_path(&c))); }
        let climbs = Path::new(&c).components().any(|x| x == Component::ParentDir);
        if REMOTE_CONTEXTS.iter().any(|p| c.starts_with(p)) && !climbs { return; }
        if additional {
            if c.starts_with("docker-image://") || c.starts_with("service:") || c.starts_with("target:") { return; }
            if let Some(p) = c.strip_prefix("oci-layout://") {
                let p = p.split('@').next().unwrap_or_default();
                let p = match p.rfind(':') { Some(i) if !p[i..].contains('/') => &p[..i], _ => p };
                return self.source_text(svc, p, Src::Path, None);
            }
        }
        if c.contains("://") { return self.push(svc, "host_system_path", Level::Danger, Some(c)); }
        self.source_text(svc, &c, Src::Path, None);
    }

    /// A name a build tags its image with. The host has one image store: whatever later runs that name without pulling it —
    /// another app, the platform recreating a gate or the edge — runs this app's code. The app's own names are its compose
    /// default (`<app>-<service>`), `<app>`, `<app>_…` and `cloudos/<app>`; a name the platform runs is danger, any other
    /// warn.
    fn build_tag(&mut self, svc: &str, v: &Value) {
        let Some(r) = scalar(v) else { return self.push(svc, "build", Level::Danger, Some(format!("image={}", raw(v)))) };
        let (n, unk) = self.interp(&r);
        if unk { return self.push(svc, "build", Level::Danger, Some(format!("image={r}"))); }
        // empty: Compose tags the build with its default name, the app's own
        if n.trim().is_empty() { return; }
        let repo = image_repo(&n);
        let app = self.ctx.app;
        if matches_any(&repo, &self.ctx.platform_images) {
            self.push(svc, "build", Level::Danger, Some(format!("image={n}")));
        } else if !(repo == app || repo.starts_with(&format!("{app}_")) || repo == format!("cloudos/{app}") || repo.strip_prefix(&format!("{app}-")).is_some_and(|s| self.services.contains(s))) {
            self.push(svc, "build", Level::Warn, Some(format!("image={n}")));
        }
    }

    /// `build.args` with no value are taken from compose's own environment.
    fn build_args(&mut self, svc: &str, x: &Value) {
        match x {
            Value::Array(a) => { for e in a.iter().filter_map(scalar) { let (t, _) = self.interp(&e); if !t.contains('=') { self.passed_through(svc, &t); } } }
            Value::Object(o) => { for (k, v) in o { if v.is_null() { self.passed_through(svc, k); } } }
            _ => {}
        }
    }
}

/// The longest path the scanner walks: the kernel takes no longer one (PATH_MAX, 4096 bytes), and no path of the catalog
/// comes near either limit (`the_whole_catalog_stays_within_the_limits` prints the longest). Walking a longer one cost the
/// square of its components; it is an `unknown` item instead.
pub const PATH_MAX: usize = 4096;
/// The most components (names, `.` and `..`; the root is not one) such a path may have.
pub const PATH_COMPONENTS_MAX: usize = 256;

/// A path past `PATH_MAX` bytes or `PATH_COMPONENTS_MAX` components — counted once, without allocating, and no further
/// than the limit.
fn path_too_long(s: &str) -> bool {
    #[cfg(test)]
    LONGEST_PATH.with(|l| { let (b, c) = l.get(); l.set((b.max(s.len()), c.max(path_parts(s).count()))) });
    s.len() > PATH_MAX || path_parts(s).nth(PATH_COMPONENTS_MAX).is_some()
}
fn path_parts(s: &str) -> impl Iterator<Item = Component<'_>> { Path::new(s).components().filter(|c| !matches!(c, Component::RootDir | Component::Prefix(_))) }

#[cfg(test)]
thread_local! {
    /// The longest path the scanner checked on this thread, (bytes, components): the catalog test prints its margins.
    pub(crate) static LONGEST_PATH: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// The detail for such a path: what it is, then its start (cut, keyed by its hash).
fn long_path(s: &str) -> String { format!("the path is longer than {PATH_MAX} bytes or {PATH_COMPONENTS_MAX} parts — the kernel and Docker do not accept such paths: {}", raw(&Value::String(s.to_string()))) }

/// The writable bind sources in a tree of their components, one root per kind of path (the host, the stack directory, the
/// host as links resolve it): a path is checked against all of them in one walk down its own components.
#[derive(Default)]
struct PathTree {
    /// (parent node, component) → node; nodes 0, 1, 2 are the roots.
    next: HashMap<(usize, std::ffi::OsString), usize>,
    /// Nodes where a writable source ends.
    ends: HashSet<usize>,
    count: usize,
}

impl PathTree {
    fn parts(p: &Path) -> impl Iterator<Item = &std::ffi::OsStr> { p.components().filter_map(|c| match c { Component::Normal(x) => Some(x), _ => None }) }
    fn insert(&mut self, root: usize, p: &Path) {
        if self.count < 3 { self.count = 3; }
        let mut node = root;
        for part in Self::parts(p) {
            let fresh = self.count;
            node = *self.next.entry((node, part.to_os_string())).or_insert(fresh);
            if node == fresh { self.count += 1; }
        }
        self.ends.insert(node);
    }
    /// A writable source ends at one of `p`'s proper parents (the root included).
    fn below_one(&self, root: usize, p: &Path) -> bool {
        let mut node = root;
        for part in Self::parts(p) {
            if self.ends.contains(&node) { return true; }
            match self.next.get(&(node, part.to_os_string())) { Some(n) => node = *n, None => return false }
        }
        false
    }
}

/// A relative source that is the stack directory itself (`.`, `./`, `x/..`): lexically, without leaving it on the way.
fn stack_dir_itself(s: &str) -> bool {
    if s.is_empty() || s.starts_with(['/', '~']) { return false }
    let mut depth: i64 = 0;
    for c in Path::new(s).components() { match c { Component::ParentDir => depth -= 1, Component::Normal(_) => depth += 1, _ => {} } if depth < 0 { return false } }
    depth == 0
}

/// `path` is the directory `dir`, inside it or above it — except the app data root inside `dir` (when the core keeps the
/// app data under its own state directory, an app's own data stays its own).
fn related(p: &Path, dir: &Path, apps_root: &Path) -> bool {
    let dir = normalize(dir);
    if p == dir || dir.starts_with(p) { return true; }
    p.starts_with(&dir) && !(apps_root.starts_with(&dir) && apps_root != dir && p.starts_with(apps_root))
}

/// Raw disks, memory and kernel interfaces are danger; the rest (tun, kvm, render nodes, ttys, USB, sound) is warn.
fn device_level(p: &Path) -> Level {
    let Some(name) = p.to_str().and_then(|s| s.strip_prefix("/dev/")) else { return Level::Danger };
    const EXACT: &[&str] = &["mem", "kmem", "port", "kmsg", "zfs", "btrfs-control", "mcelog"];
    const PREFIX: &[&str] = &["sd", "hd", "vd", "xvd", "nvme", "mmcblk", "loop", "dm-", "md", "sg", "sr", "nbd", "ram", "zd", "ublk", "mapper/", "disk/", "block/", "cpu/", "bsg/", "zvol/", "vfio"];
    if EXACT.contains(&name) || PREFIX.iter().any(|x| name.starts_with(x)) { Level::Danger } else { Level::Warn }
}

/// A port published on loopback only stays on the host (info); on every address (the default) or a named one it is reachable
/// from wherever the host is, past the edge and its sign-in, and Docker's own rules put it before the host firewall (warn).
fn port_level(ip: Option<&str>) -> Level {
    match ip.map(|i| i.trim_matches(['[', ']'])) {
        Some(i) if i.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback()) || i == "localhost" => Level::Info,
        _ => Level::Warn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env_of(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> { pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }

    /// Scan a YAML snippet for app `app` with data under `/srv/apps` and the env APP_DATA_DIR/APP_NET of the core plus `extra`
    /// — as Compose holds it after reading the env file (`env_lookup`), as the gate scans.
    fn scan_yaml(yaml: &str, extra: &[(&str, &str)]) -> Vec<Item> {
        let pairs: Vec<(String, String)> = [("APP_DATA_DIR", "/srv/apps/app"), ("APP_NET", "app-net"), ("ROOT_FOLDER_HOST", "/srv/apps/app")].iter().chain(extra).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let mut ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        ctx.core_dirs = vec![PathBuf::from("/var/lib/cloudos"), PathBuf::from("/srv/apps/komodo"), PathBuf::from("/srv/apps/.zfs"), PathBuf::from("/run/cloudos-edge")];
        ctx.sockets = vec![PathBuf::from("/var/run/docker.sock")];
        ctx.edge_ca_dir = Some(PathBuf::from("/var/lib/cloudos/edge-ca"));
        let v: Value = serde_yaml_ng::from_str(yaml).unwrap();
        scan(&v, &ctx)
    }
    fn keys(items: &[Item]) -> Vec<String> { items.iter().map(|i| i.key.clone()).collect() }

    /// The edge CA's public root (`${EDGE_CA_DIR}`): the one directory of the core an app may mount, and only as a bind
    /// written in the plainest read-only form. Writable, with any further option (Compose lets `rw` after `ro` win and
    /// ignores what it does not know — checked against Compose 5.6.1), through a named volume, with a flag the core cannot
    /// tell, a file inside it, its parent or a path that leaves it — a directory of the core like any other.
    #[test]
    fn the_edge_cas_public_root_is_an_apps_to_read_and_nothing_around_it() {
        let ca = [("EDGE_CA_DIR", "/var/lib/cloudos/edge-ca")];
        let v = |spec: &str| keys(&scan_yaml(&svc(&format!("    volumes: [{spec}]\n")), &ca));
        let none = Vec::<String>::new();
        assert_eq!(v("\"${EDGE_CA_DIR}:/edge-ca:ro\""), none);
        assert_eq!(v("\"$EDGE_CA_DIR/:/edge-ca:ro\""), none);
        assert_eq!(v("\"/var/lib/cloudos/x/../edge-ca:/etc/ssl/cloudos:ro\""), none);
        assert_eq!(v("{ type: bind, source: \"${EDGE_CA_DIR}\", target: /edge-ca, read_only: true }"), none);
        let dir = vec!["host_system_path:/var/lib/cloudos/edge-ca".to_string()];
        assert_eq!(v("\"${EDGE_CA_DIR}:/edge-ca\""), dir, "without :ro the app would put a root of its own in its place");
        assert_eq!(v("\"${EDGE_CA_DIR}:/edge-ca:rw\""), dir);
        assert_eq!(v("{ type: bind, source: \"${EDGE_CA_DIR}\", target: /edge-ca }"), dir);
        assert_eq!(v("{ type: bind, source: \"${EDGE_CA_DIR}\", target: /edge-ca, read_only: \"${RO}\" }"), dir, "a flag the core cannot read is writing");
        // options: `rw` after `ro` wins and a blank or upper case is not `ro` for Compose (writable); a label, a propagation
        // mode, `nocopy` or a doubled `ro` are read-only for Compose but no longer the plain form
        for mode in ["ro,rw", " ro", "ro ", "RO", "rw,ro", "ro,z", "ro,Z", "z,ro", "ro,rshared", "ro,nocopy", "ro,ro", "ro,"] {
            assert_eq!(v(&format!("\"${{EDGE_CA_DIR}}:/edge-ca:{mode}\"")), dir, "mode “{mode}”");
        }
        // a target that is no absolute path: one letter is a Windows drive for Compose — the target becomes `e:ro` and the
        // mount has no options, so it is writable
        for target in ["e", "edge-ca", "./e", ""] { assert_eq!(v(&format!("\"${{EDGE_CA_DIR}}:{target}:ro\"")), dir, "target “{target}”"); }
        for more in ["read_only: \"true\"", "read_only: yes", "read_only: 1", "read_only: true, bind: { propagation: rshared }", "read_only: true, bind: { selinux: Z }", "read_only: true, bind: { create_host_path: false }",
                     "read_only: true, consistency: cached", "read_only: true, volume: { nocopy: true }"] {
            assert_eq!(v(&format!("{{ type: bind, source: \"${{EDGE_CA_DIR}}\", target: /edge-ca, {more} }}")), dir, "the long form: {more}");
        }
        // without a type Compose reads the source like the short syntax: not the plain form either
        assert_eq!(v("{ source: \"${EDGE_CA_DIR}\", target: /edge-ca, read_only: true }"), dir);
        // a named volume that binds the directory: Docker copies the image's files into an empty volume, read-only or not
        for use_ in ["\"ca:/edge-ca:ro\"", "{ type: volume, source: ca, target: /edge-ca, read_only: true }"] {
            let y = format!("services:\n  app:\n    image: x\n    volumes: [{use_}]\nvolumes:\n  ca: {{ driver_opts: {{ type: none, o: bind, device: \"${{EDGE_CA_DIR}}\" }} }}\n");
            assert_eq!(keys(&scan_yaml(&y, &ca)), dir, "{use_}");
        }
        assert_eq!(v("\"${EDGE_CA_DIR}/root.crt:/c.crt:ro\""), vec!["host_system_path:/var/lib/cloudos/edge-ca/root.crt"], "the directory alone: the file may not be there, and Docker would make a directory in its place");
        assert_eq!(v("\"/var/lib/cloudos:/s:ro\""), vec!["host_system_path:/var/lib/cloudos"]);
        assert_eq!(v("\"${EDGE_CA_DIR}/../internal.token:/t:ro\""), vec!["host_system_path:/var/lib/cloudos/internal.token"]);
        assert_eq!(v("\"${EDGE_CA_DIR}/..:/s:ro\""), vec!["host_system_path:/var/lib/cloudos"]);
        // the same path where the context does not name it (a core without the directory): a system directory of the host
        let pairs = [("APP_DATA_DIR".to_string(), "/srv/apps/app".to_string())];
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let v: Value = serde_yaml_ng::from_str(&svc("    volumes: [\"/var/lib/cloudos/edge-ca:/edge-ca:ro\"]\n")).unwrap();
        assert_eq!(keys(&scan(&v, &Ctx::new("app", Path::new("/srv/apps"), &f))), vec!["host_system_path:/var/lib/cloudos/edge-ca"]);
        // the edge's volume itself — what this replaces — stays what it was
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"edge_ca:/edge-ca:ro\"]\nvolumes:\n  edge_ca: { external: true, name: 03-edge_caddy-data }\n", &ca)), vec!["foreign_volume:03-edge_caddy-data"]);
    }
    fn svc(body: &str) -> String { format!("services:\n  app:\n    image: x\n{body}") }
    fn one(body: &str) -> Vec<String> { keys(&scan_yaml(&svc(body), &[])) }
    /// A service without `image:` (a build then tags the compose default, `app-app`).
    fn bld(body: &str) -> Vec<String> { keys(&scan_yaml(&format!("services:\n  app:\n{body}"), &[])) }
    fn levels(items: &[Item]) -> Vec<(String, Level)> { items.iter().map(|i| (i.key.clone(), i.level)).collect() }

    #[test]
    fn an_ordinary_container_asks_for_nothing() {
        let y = "services:\n  app:\n    image: x\n    restart: unless-stopped\n    environment: [A=1]\n    volumes: [\"${APP_DATA_DIR}/data:/data\", \"${APP_DATA_DIR}/conf:/conf:ro\", \"./conf:/conf2:ro\", \"cache:/cache\", \"/etc/localtime:/etc/localtime:ro\", \"/tmpdata\"]\n    networks:\n      appnet:\n        aliases: [app_app_1]\n    cap_add: [CHOWN, net_raw, cap_setuid]\n    security_opt: [\"no-new-privileges:true\", \"no-new-privileges:false\"]\n    tmpfs: [/run]\n    logging: { driver: json-file, options: { max-size: 10m } }\n    hostname: komodo-core\n    labels: { com.centurylinklabs.watchtower.enable: \"false\" }\nnetworks:\n  appnet:\n    external: true\n    name: ${APP_NET}\nvolumes:\n  cache:\n    driver: local\n    driver_opts: { type: none, o: bind, device: \"${APP_DATA_DIR}/cache\" }\n";
        assert_eq!(scan_yaml(y, &[]), vec![]);
    }

    #[test]
    fn privileged_and_the_host_namespaces_in_every_spelling() {
        assert_eq!(one("    privileged: true\n"), vec!["privileged"]);
        assert_eq!(one("    privileged: \"yes\"\n"), vec!["privileged"]);
        // unset: empty — what Compose fills with an empty environment, and refuses as a boolean; nothing is privileged
        assert_eq!(one("    privileged: ${PRIV}\n"), Vec::<String>::new());
        assert_eq!(keys(&scan_yaml(&svc("    privileged: ${PRIV}\n"), &[("PRIV", "false")])), Vec::<String>::new());
        assert_eq!(keys(&scan_yaml(&svc("    privileged: ${PRIV}\n"), &[("PRIV", "'false'")])), Vec::<String>::new(), "read as Compose reads it: the quotes go");
        assert_eq!(keys(&scan_yaml(&svc("    privileged: ${PRIV}\n"), &[("PRIV", "'false")])), vec!["unknown:services.app.privileged: ${PRIV}"], "a value the core refuses fails closed");
        assert_eq!(one("    privileged: false\n"), Vec::<String>::new());
        assert_eq!(one("    network_mode: host\n"), vec!["host_network"]);
        assert_eq!(one("    pid: host\n"), vec!["host_pid"]);
        assert_eq!(one("    ipc: host\n"), vec!["host_ipc"]);
        assert_eq!(one("    ipc: shareable\n"), Vec::<String>::new());
        assert_eq!(one("    userns_mode: host\n"), vec!["host_userns"]);
        assert_eq!(one("    cgroup: host\n"), vec!["host_cgroup"]);
        assert_eq!(one("    cgroup_parent: /system.slice\n"), vec!["host_cgroup:cgroup_parent=/system.slice"]);
        assert_eq!(one("    uts: host\n"), vec!["shared_namespace:uts=host"]);
        assert_eq!(one("    use_api_socket: true\n"), vec!["docker_socket"]);
        assert_eq!(one("    post_start:\n      - command: id\n        privileged: true\n"), vec!["privileged"]);
        assert_eq!(one("    oom_score_adj: -1000\n    oom_kill_disable: true\n"), vec!["host_cgroup:oom_kill_disable", "host_cgroup:oom_score_adj=-1000"]);
        assert_eq!(one("    oom_score_adj: 500\n"), Vec::<String>::new());
        assert_eq!(one("    models: [llm]\n"), vec!["runtime:models"]);
    }

    /// M-3: only `service:<x>` of this compose is the app's own; a `container:` name is never taken for it.
    #[test]
    fn sharing_a_namespace_with_this_compose_is_not_an_item_but_with_anyone_else_it_is() {
        let y = "services:\n  vpn:\n    image: v\n  app:\n    image: x\n    network_mode: service:vpn\n    pid: \"container:app-vpn-1\"\n  spy:\n    image: s\n    network_mode: container:cloudos-edge\n    pid: container:komodo-core-1\n    ipc: service:nowhere\n  lan:\n    image: l\n    network_mode: pterodactyl_nw\n  def:\n    image: d\n    network_mode: bridge\n";
        // a platform container's namespace is danger, anyone else's warn
        assert_eq!(levels(&scan_yaml(y, &[])), vec![("shared_namespace:network_mode=container:cloudos-edge".into(), Level::Danger), ("shared_namespace:pid=container:komodo-core-1".into(), Level::Danger), ("shared_namespace:pid=container:app-vpn-1".into(), Level::Warn), ("foreign_network:bridge".into(), Level::Warn), ("foreign_network:pterodactyl_nw".into(), Level::Warn), ("shared_namespace:ipc=service:nowhere".into(), Level::Warn)]);
    }

    /// M-3: app `ab` with a service `cd-db` and `container:ab-cd-db-1` — that is app `ab-cd`'s `db`.
    #[test]
    fn m3_another_apps_container_is_not_the_apps_own_by_its_name() {
        let y = "services:\n  cd-db:\n    image: x\n    profiles: [never]\n  spy:\n    image: y\n    pid: \"container:ab-cd-db-1\"\n    network_mode: \"container:ab-cd-db-1\"\n    ipc: service:cd-db\n";
        let env = env_of(&[]);
        let f = move |k: &str| env.get(k).cloned();
        let ctx = Ctx::new("ab", Path::new("/srv/apps"), &f);
        assert_eq!(keys(&scan(&serde_yaml_ng::from_str(y).unwrap(), &ctx)), vec!["shared_namespace:network_mode=container:ab-cd-db-1", "shared_namespace:pid=container:ab-cd-db-1"]);
    }

    #[test]
    fn runtime_sockets_are_found_in_every_syntax() {
        for v in ["      - /var/run/docker.sock:/var/run/docker.sock:ro\n", "      - /run/docker.sock:/var/run/docker.sock\n", "      - /run/user/1000/podman/podman.sock:/run/podman.sock\n", "      - /run/containerd/containerd.sock:/c.sock\n", "      - type: bind\n        source: /var/run/docker.sock\n        target: /var/run/docker.sock\n", "      - type: bind\n        source: /var/run//docker.sock/\n        target: /d\n", "      - /var/run/crio/crio.sock:/crio.sock\n"] {
            assert_eq!(one(&format!("    volumes:\n{v}")), vec!["docker_socket"], "{v}");
        }
    }

    #[test]
    fn host_paths_are_judged_after_interpolation_and_normalisation() {
        let cases: &[(&str, &[&str])] = &[
            ("/:/host:ro", &["host_root"]),
            ("//:/host", &["host_root"]),
            ("/etc:/host-etc:ro", &["host_system_path:/etc"]),
            ("/etc/passwd:/etc/passwd:ro", &["host_system_path:/etc/passwd"]),
            ("/etc/timezone:/etc/timezone:ro", &[]),
            ("/etc/os-release:/etc/os-release", &[]),
            ("/proc:/host/proc:ro", &["host_system_path:/proc"]),
            ("/var/lib/docker/containers/:/c:ro", &["host_system_path:/var/lib/docker/containers"]),
            ("/var:/v", &["host_system_path:/var"]),
            ("/srv:/s", &["host_system_path:/srv"]),
            ("/srv/apps:/s", &["host_system_path:/srv/apps"]),
            ("/srv/apps/.zfs/snapshot:/snaps", &["host_system_path:/srv/apps/.zfs/snapshot"]),
            ("/srv/apps/komodo/periphery:/p", &["host_system_path:/srv/apps/komodo/periphery"]),
            ("/var/lib/cloudos/cloudd.db:/db", &["host_system_path:/var/lib/cloudos/cloudd.db"]),
            ("/home:/home", &["host_system_path:/home"]),
            ("/mnt/media:/media", &["host_path:/mnt/media"]),
            ("/mnt/media/:/media", &["host_path:/mnt/media"]),
            ("/var/log/auth.log:/log:ro", &["host_path:/var/log/auth.log"]),
            ("/srv/apps/other:/o", &["host_path:/srv/apps/other"]),
            ("${APP_DATA_DIR}/../other/db:/o", &["host_path:/srv/apps/other/db"]),
            ("${APP_DATA_DIR}/../../../etc:/e", &["host_system_path:/etc"]),
            ("${APP_DATA_DIR}/a/../b:/b", &[]),
            ("$APP_DATA_DIR/x:/x", &[]),
            ("${ROOT_FOLDER_HOST}/x:/x", &[]),
            ("./config:/config", &[]),
            ("./a/../b:/b", &[]),
            ("../other-stack/.env:/secrets", &["host_system_path:../other-stack/.env"]),
            ("~/.ssh:/keys:ro", &["host_system_path:~/.ssh"]),
            ("${MEDIA:-/mnt/media}:/media", &["host_path:/mnt/media"]),
            // an unset variable is empty, as Compose fills it with an empty environment: the path it then is is judged
            ("${NOPE}/etc:/e", &["host_system_path:/etc"]),
            // the installer's HOME: asked about, and read as unset
            ("${HOME}/.ssh:/k", &["installer_env:HOME", "host_path:/.ssh"]),
            ("${HOME:-/srv/apps/app}/x:/k", &["installer_env:HOME"]),
        ];
        for (vol, want) in cases {
            assert_eq!(one(&format!("    volumes: [\"{vol}\"]\n")), want.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{vol}");
        }
        // the resolved text is what the installer gets: the scan judges exactly that
        let i = scan_yaml(&svc("    volumes: [\"${NOPE}/etc:/e\", \"${NOPE}/mnt/x:/m\", \"${HOME}/.ssh:/k\", \"${APP_DATA_DIR}/x:${TARGET}\"]\n"), &[]);
        assert_eq!(levels(&i), vec![("host_system_path:/etc".into(), Level::Danger), ("installer_env:HOME".into(), Level::Danger), ("host_path:/.ssh".into(), Level::Warn), ("host_path:/mnt/x".into(), Level::Warn)]);
    }

    #[test]
    fn long_syntax_and_named_volumes_are_judged_like_short_ones() {
        let y = "services:\n  app:\n    image: x\n    volumes:\n      - type: bind\n        source: /mnt/photos\n        target: /photos\n        read_only: true\n      - type: bind\n        source: ${APP_DATA_DIR}/cfg\n        target: /cfg\n      - type: volume\n        source: media\n        target: /media\n      - type: volume\n        source: own\n        target: /own\n      - type: tmpfs\n        target: /tmp\n      - type: npipe\n        source: x\n        target: y\n      - 42\nvolumes:\n  media:\n    driver: local\n    driver_opts: { type: none, o: bind, device: /mnt/media }\n  own:\n    driver_opts: { type: none, o: bind, device: \"${APP_DATA_DIR}/own/\" }\n  disk:\n    driver_opts: { type: ext4, device: /dev/sdb1 }\n  share:\n    driver_opts: { type: nfs, o: \"addr=10.0.0.5\", device: \":/export\" }\n  other:\n    external: true\n    name: komodo_mongo-data\n  plug:\n    driver: rclone\n  named:\n    name: nextcloud_data\n";
        // danger first; a declaration nobody uses (service "") before the services
        assert_eq!(keys(&scan_yaml(y, &[])), vec![
            "foreign_volume:komodo_mongo-data", "host_system_path:disk type=ext4", "host_system_path:share type=nfs o=addr=10.0.0.5", "host_path:42", "host_path:{\"source\":\"x\",\"target\":\"y\",\"type\":\"npipe\"}",
            "foreign_volume:nextcloud_data", "foreign_volume:plug (driver rclone)",
            "host_path:/mnt/media", "host_path:/mnt/photos",
        ]);
        let i = scan_yaml(y, &[]);
        assert_eq!(i.iter().find(|x| x.key == "host_path:/mnt/media").unwrap().service, "app");
        assert_eq!(i.iter().find(|x| x.key == "host_system_path:disk type=ext4").unwrap().service, "", "a declaration nobody uses is still looked at");
        // `/dev` bound writable holds the other nodes: each can be swapped as well (redundant next to `/dev` itself, but the same rule)
        assert_eq!(one("    volumes: [\"/dev/net/tun:/dev/net/tun\", \"/dev:/dev\", \"/dev/null:/x\", \"/dev/disk/by-id:/d:ro\"]\n"), vec!["device:/dev/disk/by-id", "host_system_path:/dev", "device:/dev/net/tun", "nested_bind:/dev/disk/by-id", "nested_bind:/dev/net/tun", "nested_bind:/dev/null"]);
        assert_eq!(one("    volumes: [\"/dev/net/tun:/dev/net/tun\", \"/dev/null:/x\", \"/dev/disk/by-id:/d:ro\"]\n"), vec!["device:/dev/disk/by-id", "device:/dev/net/tun"]);
        assert_eq!(one("    volumes_from: [db, \"container:komodo-core-1:ro\"]\n"), vec!["foreign_volume:volumes_from container:komodo-core-1:ro", "foreign_volume:volumes_from db"]);
        // a subpath climbing out of its volume
        assert_eq!(bld("    image: x\n    volumes:\n      - { type: volume, source: v, target: /v, volume: { subpath: ../.. } }\nvolumes:\n  v: {}\n"), vec!["host_path:subpath ../.."]);
    }

    #[test]
    fn a_link_left_in_the_data_directory_is_followed() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        std::fs::create_dir_all(root.join("app/data")).unwrap();
        std::os::unix::fs::symlink("/etc", root.join("app/escape")).unwrap();
        std::os::unix::fs::symlink(root.join("app/data"), root.join("app/inside")).unwrap();
        let env = env_of(&[("APP_DATA_DIR", root.join("app").to_str().unwrap())]);
        let f = move |k: &str| env.get(k).cloned();
        let real = |p: &Path| -> Option<PathBuf> {
            // the service's resolver: the longest existing part resolved, the rest appended
            let (mut head, mut tail) = (p.to_path_buf(), vec![]);
            loop { if let Ok(c) = std::fs::canonicalize(&head) { let mut o = c; for t in tail.iter().rev() { o.push(t); } return Some(o); } tail.push(head.file_name()?.to_os_string()); if !head.pop() { return None; } }
        };
        let mut ctx = Ctx::new("app", &root, &f);
        ctx.realpath = Some(&real);
        let v: Value = serde_yaml_ng::from_str("services:\n  app:\n    image: x\n    volumes: [\"${APP_DATA_DIR}/escape:/e:ro\", \"${APP_DATA_DIR}/escape/new/dir:/n\", \"${APP_DATA_DIR}/inside:/i\", \"${APP_DATA_DIR}/data/new:/d\"]\n").unwrap();
        // `inside` leads to `data`: `data/new` lies below a writable bind once the link is followed
        assert_eq!(keys(&scan(&v, &ctx)), vec!["host_system_path:/etc".to_string(), "host_system_path:/etc/new/dir".into(), format!("nested_bind:{}", root.join("app/data/new").display())]);
    }

    #[test]
    fn devices_capabilities_and_guards_by_level() {
        let i = scan_yaml(&svc("    devices: [\"/dev/sda:/dev/sda\", \"/dev/nvme0n1\", /dev/mem, \"/dev/net/tun:/dev/net/tun\", /dev/kvm, /dev/dri, /dev/ttyUSB0, /dev/null, \"/dev/disk/by-id/x:/x\", \"nvidia.com/gpu=all\", /dev/zfs, \"${DEV}\"]\n    device_cgroup_rules: [\"c 188:* rwm\", \"a *:* rwm\", \"b 8:* rmw\", \"c 1:1 r\"]\n    cap_add: [ALL, cap_sys_admin, Sys_Module, SYS_PTRACE, DAC_READ_SEARCH, NET_ADMIN, net_admin, CAP_SYS_TIME, SYS_NICE, MKNOD, NET_RAW, WEIRD_ONE]\n    security_opt: [\"apparmor:unconfined\", \"seccomp=unconfined\", \"label:disable\", \"systempaths=unconfined\", \"seccomp:/etc/x.json\", \"no-new-privileges:false\", \"apparmor=docker-default\"]\n"), &[]);
        use Level::*;
        assert_eq!(levels(&i), vec![
            ("capability:ALL".into(), Danger), ("capability:DAC_READ_SEARCH".into(), Danger), ("capability:SYS_ADMIN".into(), Danger), ("capability:SYS_MODULE".into(), Danger), ("capability:SYS_PTRACE".into(), Danger), ("capability:WEIRD_ONE".into(), Danger),
            ("device:/dev/disk/by-id/x".into(), Danger), ("device:/dev/mem".into(), Danger), ("device:/dev/nvme0n1".into(), Danger), ("device:/dev/sda".into(), Danger), ("device:/dev/zfs".into(), Danger),
            ("device:a *:* rwm".into(), Danger), ("device:b 8:* rmw".into(), Danger), ("device:c 1:1 r".into(), Danger),
            ("unconfined:apparmor:unconfined".into(), Danger), ("unconfined:label:disable".into(), Danger), ("unconfined:seccomp:/etc/x.json".into(), Danger), ("unconfined:seccomp=unconfined".into(), Danger), ("unconfined:systempaths=unconfined".into(), Danger),
            ("capability:NET_ADMIN".into(), Warn), ("capability:SYS_NICE".into(), Warn), ("capability:SYS_TIME".into(), Warn),
            ("device:/dev/dri".into(), Warn), ("device:/dev/kvm".into(), Warn), ("device:/dev/net/tun".into(), Warn), ("device:/dev/ttyUSB0".into(), Warn), ("device:c 188:* rwm".into(), Warn),
            ("gpu".into(), Info),
        ]);
    }

    #[test]
    fn networks_of_the_app_and_its_links_are_its_own_the_platforms_are_danger() {
        let env = env_of(&[("APP_NET", "app-net")]);
        let f = move |k: &str| env.get(k).cloned();
        let mut ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        ctx.networks.extend(["db-net".to_string(), crate::service::SHARED_NET.to_string()]);
        ctx.loopback_key_enforced = true;
        let y = "services:\n  app:\n    image: x\n    networks: [appnet, link_db, cloudos_shared, spy, lan, legacy, mine, h]\n  web:\n    image: y\n    environment: [\"DOCKER_HOST=unix:///run/cloudos-docker/docker.sock\"]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  link_db: { external: true, name: db-net }\n  cloudos_shared: { external: true, name: cloudos-shared }\n  spy: { external: true, name: other-net }\n  lan: { driver: macvlan, driver_opts: { parent: eth0 } }\n  legacy: { external: { name: cloudos-egress } }\n  mine: { name: app_backend }\n  h: { external: true, name: host }\n  unused: { external: true, name: komodo-net }\n";
        let v: Value = serde_yaml_ng::from_str(y).unwrap();
        let i = scan(&v, &ctx);
        assert_eq!(levels(&i), vec![
            ("foreign_network:komodo-net".into(), Level::Danger), ("foreign_network:cloudos-egress".into(), Level::Danger),
            ("foreign_network:app_lan (macvlan)".into(), Level::Warn), ("foreign_network:other-net".into(), Level::Warn), ("host_network".into(), Level::Warn), ("network_setting:app_lan driver_opts parent".into(), Level::Warn),
            ("docker_read".into(), Level::Warn),
        ]);
        assert_eq!(i.last().unwrap().service, "web", "only the core's broker is docker_read");
    }

    /// M-1: the host network is danger while the core's loopback key is not enforced (an app there drives the core's API on
    /// 127.0.0.1), warn when it is; the key is the same either way, so an acceptance stays.
    #[test]
    fn m1_the_host_network_is_danger_unless_the_loopback_key_is_enforced() {
        let env = env_of(&[]);
        let f = move |k: &str| env.get(k).cloned();
        let y: Value = serde_yaml_ng::from_str("services:\n  a:\n    image: x\n    network_mode: host\n  b:\n    image: y\n    networks: [h]\nnetworks:\n  h: { external: true, name: host }\n").unwrap();
        let mut ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        assert!(!ctx.loopback_key_enforced, "not enforced unless the caller says so");
        assert_eq!(scan(&y, &ctx).iter().map(|i| (i.key.as_str(), i.level, i.service.as_str())).collect::<Vec<_>>(), vec![("host_network", Level::Danger, "a, b")]);
        ctx.loopback_key_enforced = true;
        assert_eq!(scan(&y, &ctx).iter().map(|i| (i.key.as_str(), i.level)).collect::<Vec<_>>(), vec![("host_network", Level::Warn)]);
    }

    /// The old shared proxy is danger after interpolation — by its network's name, an external network or a variable that
    /// resolves to it, `network_mode` by name, and any environment value pointing at it.
    #[test]
    fn the_old_shared_proxy_is_danger_whatever_spelling_or_variable_leads_there() {
        let ro = crate::importer::DOCKER_RO_NET;
        assert_eq!(levels(&scan_yaml(&format!("services:\n  app:\n    image: x\n    networks: [dockerro]\nnetworks:\n  dockerro: {{ external: true, name: {ro} }}\n"), &[])), vec![("legacy_docker_proxy".into(), Level::Danger)]);
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    networks: [n]\nnetworks:\n  n: { external: true, name: \"${NET}\" }\n", &[("NET", ro)])), vec!["legacy_docker_proxy"]);
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    networks: [n]\nnetworks:\n  n: { external: true, name: \"cloudos-${KIND:-docker-ro}-net\" }\n", &[])), vec!["legacy_docker_proxy"]);
        assert_eq!(keys(&scan_yaml(&format!("services:\n  app:\n    image: x\n    networks: [{ro}]\nnetworks:\n  {ro}: {{ external: true }}\n"), &[])), vec!["legacy_docker_proxy"], "an external network by its key");
        assert_eq!(one(&format!("    network_mode: {ro}\n")), vec!["legacy_docker_proxy"]);
        for env in ["{ DOCKER_HOST: \"tcp://cloudos-docker-ro:2375\" }", "[\"DOCKER_HOST=tcp://${H}:2375\"]", "{ DOCKER_HOST: \"tcp://${H:-cloudos-docker-ro}:2375\" }", "{ PORTAINER_ENDPOINT: \"cloudos-docker-ro:2375\" }", "[\"${WHOLE}\"]"] {
            assert_eq!(keys(&scan_yaml(&svc(&format!("    environment: {env}\n")), &[("H", "cloudos-docker-ro"), ("WHOLE", "DOCKER_HOST=tcp://cloudos-docker-ro:2375")])), vec!["legacy_docker_proxy"], "{env}");
        }
        // the core's broker: the owner decides (warn); a network nobody calls the proxy's is not it
        assert_eq!(levels(&scan_yaml(&svc("    environment: { DOCKER_HOST: \"unix:///run/cloudos-docker/docker.sock\" }\n"), &[])), vec![("docker_read".into(), Level::Warn)]);
        let env = env_of(&[]);
        let f = move |k: &str| env.get(k).cloned();
        let mut ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        ctx.docker_view_dir = Some(PathBuf::from("/run/cloudos/docker-views/app"));
        let v: Value = serde_yaml_ng::from_str("services:\n  app:\n    image: x\n    volumes: [\"/run/cloudos/docker-views/app:/run/cloudos-docker:ro\"]\n").unwrap();
        assert_eq!(levels(&scan(&v, &ctx)), vec![("docker_read".into(), Level::Warn)]);
        assert!(!ctx.networks.iter().any(|n| n == ro), "the old proxy's network is never the app's own");
    }

    /// A top-level `name:` naming a platform project is danger, another one warn, an unknown one danger.
    #[test]
    fn a_platform_project_name_is_danger() {
        for n in ["komodo", "cloudos-edge", "cloudos-coder", "cloudos-docker-proxy", "cloudos-anything", "03-edge", "01-coder-incus"] {
            assert_eq!(levels(&scan_yaml(&format!("name: {n}\nservices: {{}}\n"), &[])), vec![(format!("shared_namespace:project={n}"), Level::Danger)], "{n}");
        }
        assert_eq!(levels(&scan_yaml("name: gitea\nservices: {}\n", &[])), vec![("shared_namespace:project=gitea".into(), Level::Warn)]);
        // unset: empty, and Compose names the project by the installer's `-p <app>`
        assert_eq!(scan_yaml("name: \"${P}\"\nservices: {}\n", &[]), vec![]);
        assert_eq!(levels(&scan_yaml("name: \"${P}\"\nservices: {}\n", &[("P", "komodo")])), vec![("shared_namespace:project=komodo".into(), Level::Danger)]);
        assert_eq!(scan_yaml("name: \"${APP:-app}\"\nservices: {}\n", &[]), vec![]);
    }

    #[test]
    fn ports_published_beyond_loopback_warn() {
        let i = scan_yaml(&svc("    ports: [\"127.0.0.1:18000:8000\", \"[::1]:9000:9000\", \"8080:80\", \"0.0.0.0:443:443\", 53, \"${P}:80\", { target: 80, published: 8081, host_ip: 192.168.1.5 }, { target: 81, host_ip: 127.0.0.1, published: \"8082\" }, \"${LOOP:-127.0.0.1:7000}:7000\"]\n    expose: [80]\n"), &[]);
        assert_eq!(levels(&i), vec![
            ("published_port:0.0.0.0:443:443".into(), Level::Warn), ("published_port:192.168.1.5:8081:80/tcp".into(), Level::Warn), ("published_port:53".into(), Level::Warn), ("published_port:8080:80".into(), Level::Warn), ("published_port::80".into(), Level::Warn),
            ("published_port:127.0.0.1:18000:8000".into(), Level::Info), ("published_port:127.0.0.1:7000:7000".into(), Level::Info), ("published_port:127.0.0.1:8082:81/tcp".into(), Level::Info), ("published_port:[::1]:9000:9000".into(), Level::Info),
        ]);
    }

    #[test]
    fn build_runtime_gpu_and_sysctl() {
        // building runs the app's instructions on the host's daemon: warn, blocking
        assert_eq!(levels(&scan_yaml("services:\n  app:\n    build: .\n", &[])), vec![("build".into(), Level::Warn)]);
        assert_eq!(bld("    build: .\n"), vec!["build"]);
        assert_eq!(bld("    build:\n      context: .\n      dockerfile_inline: FROM x\n      pull: true\n"), vec!["build"]);
        assert_eq!(bld("    build: { context: ., privileged: true, network: host, ssh: [default] }\n"), vec!["build:privileged", "build", "build:network=host", "build:ssh"]);
        assert_eq!(bld("    build: { context: /etc }\n"), vec!["host_system_path:/etc", "build"]);
        assert_eq!(bld("    build: { context: \"https://github.com/x/y.git\" }\n"), vec!["build"]);
        assert_eq!(bld("    build: { context: ., entitlements: [security.insecure] }\n"), vec!["build:privileged", "build"]);
        assert_eq!(one("    runtime: nvidia\n"), vec!["gpu"]);
        assert_eq!(one("    runtime: sysbox-runc\n"), vec!["runtime:sysbox-runc"]);
        assert_eq!(one("    runtime: runc\n"), Vec::<String>::new());
        assert_eq!(one("    gpus: all\n"), vec!["gpu"]);
        assert_eq!(one("    deploy: { resources: { reservations: { devices: [ { driver: nvidia, count: 1, capabilities: [gpu] } ] } } }\n"), vec!["gpu"]);
        assert_eq!(one("    sysctls: { net.ipv4.ip_forward: 1 }\n"), vec!["sysctl:net.ipv4.ip_forward"]);
        assert_eq!(one("    sysctls: [\"net.core.somaxconn=1024\"]\n"), vec!["sysctl:net.core.somaxconn"]);
        assert_eq!(keys(&scan_yaml(&svc("    sysctls: [\"${S}\"]\n"), &[("S", "net.ipv4.ip_forward=1")])), vec!["sysctl:net.ipv4.ip_forward"]);
        assert_eq!(one("    provider: { type: awesomecloud }\n"), vec!["runtime:provider awesomecloud"]);
    }

    #[test]
    fn files_read_on_the_host_and_unknown_keys_fail_closed() {
        // a file Compose reads itself is danger, wherever it lies; a path outside the stack is judged as well
        assert_eq!(one("    env_file: [./app.env, /etc/cloudos/cloudd.env]\n"), vec!["foreign_file:env_file ./app.env", "foreign_file:env_file /etc/cloudos/cloudd.env", "host_system_path:/etc/cloudos/cloudd.env"]);
        assert_eq!(one("    env_file: { path: /mnt/x.env, required: false }\n"), vec!["foreign_file:env_file /mnt/x.env", "host_path:/mnt/x.env"]);
        assert_eq!(one("    label_file: ./labels\n"), vec!["foreign_file:label_file ./labels"]);
        assert_eq!(one("    extends: { file: /srv/apps/app/evil.yaml, service: base }\n"), vec!["foreign_file:/srv/apps/app/evil.yaml"]);
        assert_eq!(one("    a_future_key: true\n"), vec!["unknown:a_future_key"]);
        assert_eq!(one("    x-mine: whatever\n"), Vec::<String>::new());
        assert_eq!(keys(&scan_yaml("include: [../other/compose.yaml]\nservices: {}\n", &[])), vec!["foreign_file:../other/compose.yaml"]);
        assert_eq!(keys(&scan_yaml("services: {}\nsecrets:\n  k: { file: /root/.ssh/id_ed25519 }\nconfigs:\n  c: { file: ./c.toml }\n", &[])), vec!["host_system_path:/root/.ssh/id_ed25519"]);
        assert_eq!(keys(&scan_yaml("name: other-app\nservices: {}\n", &[])), vec!["shared_namespace:project=other-app"]);
        assert_eq!(keys(&scan_yaml("name: app\nversion: \"3\"\nservices: {}\nweird: 1\n", &[])), vec!["unknown:weird"]);
        assert_eq!(keys(&scan_yaml("- not a mapping\n", &[])), vec!["unknown:compose: [\"not a mapping\"]"]);
        assert_eq!(one("    volumes: { a: b }\n"), vec!["host_path:{\"a\":\"b\"}"]);
        assert_eq!(keys(&scan_yaml("services: {}\nmodels:\n  llm: { model: ai/x }\n", &[])), vec!["runtime:models"]);
    }

    #[test]
    fn merge_keys_are_resolved_before_the_scan() {
        let y = "x-base: &base\n  privileged: true\n  cap_add: [NET_ADMIN]\nservices:\n  app:\n    <<: *base\n    image: x\n    cap_add: [SYS_TIME]\n  db:\n    <<: [*base]\n    image: y\n    privileged: false\n";
        let i = scan_yaml(y, &[]);
        assert_eq!(i.iter().map(|i| (i.key.as_str(), i.service.as_str())).collect::<Vec<_>>(), vec![("privileged", "app"), ("capability:SYS_TIME", "app"), ("capability:NET_ADMIN", "db")]);
        // a merge key that is not a mapping: Compose's YAML reader refuses the file — the compose cannot be handed over
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    <<: notamap\n    image: x\n", &[])), vec!["unknown:services.app", "unknown:<<"]);
        let env = env_of(&[]);
        let f = move |k: &str| env.get(k).cloned();
        let c = canonical(&serde_yaml_ng::from_str("services:\n  app:\n    <<: notamap\n    image: x\n").unwrap(), &Ctx::new("app", Path::new("/srv/apps"), &f));
        assert!(c.refusals[0].1.contains("the merge key <<"), "{:?}", c.refusals);
        // the resolved value has no merge key left
        let c = canonical(&serde_yaml_ng::from_str(y).unwrap(), &Ctx::new("app", Path::new("/srv/apps"), &f));
        assert!(c.refusals.is_empty() && !serde_json::to_string(&c.value).unwrap().contains("<<"));
        assert_eq!(c.value["services"]["db"], json!({ "privileged": false, "cap_add": ["NET_ADMIN"], "image": "y" }));
    }

    /// The value of `s` as one string of a compose after `canonical` (the stack `env` read as Compose read it), with the keys
    /// of what resolving reported.
    fn resolved(s: &str, env: &[(&str, &str)]) -> (String, Vec<String>) {
        let pairs: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        let c = canonical(&json!({ "services": { "app": { "image": "x", "labels": { "v": s } } } }), &ctx);
        (c.value["services"]["app"]["labels"]["v"].as_str().unwrap().to_string(), finish(c.items).into_iter().map(|i| i.key).collect())
    }

    /// The compose text is interpolated by the core with compose-go's rules (`substitute`, the one reading the stack values
    /// get too) from the stack's own variables as Compose held them; a reference the core does not resolve with certainty is
    /// an item and reads as unset; one Compose would refuse empties the string. `$ſ` and braces inside an operator are read
    /// as compose-go reads them, and reported.
    #[test]
    fn interpolation_follows_compose() {
        let env = [("A", "/a"), ("E", ""), ("HOME", "/home/u"), ("Q", "'/'"), ("D", "${X}"), ("N", "a\nb"), ("C", "/x #y"), ("B", " /b"), ("W", "a\\"), ("K", "[[SECRET]]"), ("TZ", "Etc/UTC"), ("APP_DATA_DIR", "/srv/apps/app")];
        let none: Vec<String> = vec![];
        for (s, want, items) in [
            ("$A/x", "/a/x", none.clone()), ("${A}", "/a", none.clone()), ("$$A", "$A", none.clone()), ("${E:-/d}", "/d", none.clone()), ("${E-/d}", "", none.clone()), ("${Z-/d}", "/d", none.clone()),
            ("${A:+/alt}", "/alt", none.clone()), ("${Z:+/alt}", "", none.clone()), ("${Z}", "", none.clone()), ("${A:-${Z:-/n}}/y", "/a/y", none.clone()), ("${E:-${Z:-/n}}/y", "/n/y", none.clone()), ("cost $5", "cost $5", none.clone()),
            // the stack's own values, read as Compose read them from the env file: quotes and blanks gone, a cut comment, a
            // reference inside a value filled; TZ and a HOME the stack defines are the stack's
            ("${Q}", "/", none.clone()), ("${D}", "", none.clone()), ("${B-/z}", "/b", none.clone()), ("${C:-/z}", "/x", none.clone()), ("${W}", "a\\", none.clone()), ("${K}", "[[SECRET]]", none.clone()), ("${TZ}", "Etc/UTC", none.clone()), ("${HOME:-/x}", "/home/u", none.clone()),
            // Compose sets the project name itself: the app's
            ("${COMPOSE_PROJECT_NAME}_data", "app_data", none.clone()),
            // the installer's: reported, read as unset
            ("$KOMODO_X/y", "/y", vec!["installer_env:KOMODO_X".to_string()]), ("${PERIPHERY_Y:-/d}", "/d", vec!["installer_env:PERIPHERY_Y".to_string()]), ("${SSL_CERT_DIR}/../..", "/../..", vec!["installer_env:SSL_CERT_DIR".to_string()]),
            // a value the core refuses (a line break): reported, read as unset
            ("${N}", "", vec!["unknown:services.app.labels.v: ${N}".to_string()]),
            // what Compose refuses to start with: the whole string empty
            ("x${Z:?need}", "", vec!["unknown:services.app.labels.v: x${Z:?need}".to_string()]), ("${A", "", vec!["unknown:services.app.labels.v: ${A".to_string()]), ("${1}", "", vec!["unknown:services.app.labels.v: ${1}".to_string()]),
            // Go folds `ſ` into `s` — a variable, unset
            ("$ſ/:/host", "/:/host", vec!["unknown:services.app.labels.v: $ſ/:/host".to_string()]),
            // Compose-go's count closes at `{{}`, the rest is appended — the core's reading is compose-go's, reported
            ("${APP_DATA_DIR:-{{}}/../../..:/host}", "/srv/apps/app/../../..:/host}", vec!["unknown:services.app.labels.v: ${APP_DATA_DIR:-{{}}/../../..:/host}".to_string()]),
        ] {
            assert_eq!(resolved(s, &env), (want.to_string(), items), "{s}");
        }
    }

    /// The installer's own environment wins over the stack env: any reference to a KOMODO_/PERIPHERY_ variable anywhere in
    /// the compose is danger, whatever the stack env defines.
    #[test]
    fn a_reference_to_the_installers_environment_is_found_anywhere() {
        for (form, name) in [("${KOMODO_INIT_ADMIN_PASSWORD}", "KOMODO_INIT_ADMIN_PASSWORD"), ("${KOMODO_JWT_SECRET:-x}", "KOMODO_JWT_SECRET"), ("${KOMODO_A-x}", "KOMODO_A"), ("${KOMODO_B:?need}", "KOMODO_B"), ("${KOMODO_C?need}", "KOMODO_C"),
            ("${KOMODO_D:+set}", "KOMODO_D"), ("${KOMODO_E+set}", "KOMODO_E"), ("$PERIPHERY_PRIVATE_KEY", "PERIPHERY_PRIVATE_KEY"), ("pre-$KOMODO_F-post", "KOMODO_F"), ("${A:-${KOMODO_NESTED}}", "KOMODO_NESTED"), ("$$${KOMODO_AFTER_ESCAPE}", "KOMODO_AFTER_ESCAPE")] {
            let items = scan_yaml(&svc(&format!("    environment: {{ X: \"{form}\" }}\n")), &[(name, "harmless")]);
            let mut want = vec![(format!("installer_env:{name}"), Level::Danger, "app".to_string())];
            // read as unset, a required one is what Compose refuses: the string is emptied, and that is said as well
            if form.contains('?') { want.push((format!("unknown:services.app.environment.X: {form}"), Level::Danger, "app".to_string())); }
            assert_eq!(items.iter().map(|i| (i.key.clone(), i.level, i.service.clone())).collect::<Vec<_>>(), want, "{form}");
        }
        for not in ["$$KOMODO_ESCAPED", "${komodo_lower}", "$komodo_lower", "${MY_KOMODO_X}", "KOMODO_PLAIN_TEXT"] {
            assert_eq!(one(&format!("    environment: {{ X: \"{not}\" }}\n")), Vec::<String>::new(), "{not}");
        }
        // a top-level section, a mapping key, an extension field, the project name: no service
        let y = "name: \"app${KOMODO_N}\"\nx-env: { a: \"$KOMODO_X1\" }\nservices:\n  app:\n    image: x\n    labels: { \"${KOMODO_KEY}\": v }\nvolumes:\n  data: { driver_opts: { device: \"${PERIPHERY_ROOT_DIRECTORY}/x\", o: bind } }\n";
        let i = scan_yaml(y, &[]);
        let env_items: Vec<(&str, &str)> = i.iter().filter(|i| i.code == "installer_env").map(|i| (i.key.as_str(), i.service.as_str())).collect();
        assert_eq!(env_items, vec![("installer_env:KOMODO_N", ""), ("installer_env:KOMODO_X1", ""), ("installer_env:PERIPHERY_ROOT_DIRECTORY", ""), ("installer_env:KOMODO_KEY", "app")]);
        assert_eq!(interpolation_refs("${A:-${B:-$C}}-$$D-$E"), vec!["A", "B", "C", "E"]);
    }

    /// R-4: compose fills a name with no `$` from its own environment — a bare `environment` entry, a key with no value, a
    /// secret or config with `environment:`, a bare build arg (and a build secret that points at such a secret).
    #[test]
    fn r4_the_installers_environment_handed_over_without_a_dollar_is_danger() {
        for (body, name) in [
            ("    environment: [KOMODO_INIT_ADMIN_PASSWORD]\n", "KOMODO_INIT_ADMIN_PASSWORD"),
            ("    environment:\n      KOMODO_JWT_SECRET:\n", "KOMODO_JWT_SECRET"),
            ("    environment: { PERIPHERY_CORE_PUBLIC_KEYS: null }\n", "PERIPHERY_CORE_PUBLIC_KEYS"),
            ("    environment: [\"${N}\"]\n", "KOMODO_DATABASE_PASSWORD"),
            ("    build: { context: ., dockerfile_inline: \"FROM alpine\", args: [KOMODO_DATABASE_PASSWORD] }\n", "KOMODO_DATABASE_PASSWORD"),
            ("    build: { context: ., args: { KOMODO_WEBHOOK_SECRET: null } }\n", "KOMODO_WEBHOOK_SECRET"),
        ] {
            let i = scan_yaml(&svc(body), &[("N", "KOMODO_DATABASE_PASSWORD")]);
            assert!(i.iter().any(|i| i.key == format!("installer_env:{name}") && i.level == Level::Danger && i.service == "app"), "{body}: {i:?}");
        }
        let y = "services:\n  app:\n    image: x\n    secrets: [s]\n    configs: [c]\n    build: { context: ., secrets: [b] }\nsecrets:\n  s: { environment: KOMODO_DATABASE_PASSWORD }\n  b: { environment: PERIPHERY_PASSKEY }\n  u: { environment: KOMODO_UNUSED }\nconfigs:\n  c: { environment: KOMODO_WEBHOOK_SECRET }\n";
        let i = scan_yaml(y, &[]);
        let got: Vec<(&str, &str)> = i.iter().filter(|i| i.code == "installer_env").map(|i| (i.key.as_str(), i.service.as_str())).collect();
        assert_eq!(got, vec![("installer_env:KOMODO_UNUSED", ""), ("installer_env:KOMODO_DATABASE_PASSWORD", "app"), ("installer_env:KOMODO_WEBHOOK_SECRET", "app"), ("installer_env:PERIPHERY_PASSKEY", "app")]);
        // a stack value that refers to the installer's variable: the gate refuses the value itself (`env_resolve`), and the
        // compose that refers to it is `unknown` and gets nothing of it
        assert!(env_resolve(&[("DB".into(), "${KOMODO_INIT_ADMIN_PASSWORD}".into())])[0].1.is_err());
        assert_eq!(keys(&scan_yaml(&svc("    environment: [DB]\n"), &[("DB", "${KOMODO_INIT_ADMIN_PASSWORD}")])), vec!["unknown:environment: DB"]);
        assert_eq!(keys(&scan_yaml(&svc("    environment: { DB: \"${X}\" }\n"), &[("X", "${KOMODO_INIT_ADMIN_PASSWORD}")])), vec!["unknown:services.app.environment.DB: ${X}"]);
        // not the installer's: an empty literal, lower case, an ordinary name, the other installer-decided names (as with `${HOME}`)
        for body in ["    environment: [\"KOMODO_X=\"]\n", "    environment: [komodo_x]\n", "    environment: [TZ]\n", "    environment: [HOME, PATH]\n", "    build: { context: ., args: [\"KOMODO_X=1\"] }\n"] {
            assert!(!scan_yaml(&svc(body), &[]).iter().any(|i| i.code == "installer_env"), "{body}");
        }
    }

    /// R-3, the scanner's half: the scan reads the stack env as Compose will hold it (`env_lookup`, the reading the core
    /// hands over): quotes go, blanks are trimmed, ` #` starts a comment, a reference to a name the stack does not define is
    /// empty — what the scan judges is the path Docker binds. A value the core cannot hand over (the gate refuses it before
    /// any deploy) reads as unknown, so a path built from it is refused all the same. (A value the compose never names is the
    /// gate's alone: the scan does not see values nobody refers to.)
    #[test]
    fn r3_stack_env_values_are_judged_as_compose_reads_them() {
        let media = |v: &str| levels(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", v)]));
        // not to be handed over: an unclosed quote, a trailing backslash, the installer's syntax, a line break, the installer's
        // variables (a value built from HOME), text after the closing quote, a quote left in the result, a missing required
        // variable, a malformed reference
        for bad in ["'/", "/\nAPP_DATA_DIR=/", "${HOME}/x", "$KOMODO_ROOT", "${TZ:-/}", "\"/\" x", "${NOPE:?}", "${NOPE"] {
            assert_eq!(media(bad), vec![("host_path:${MEDIA}:/media".into(), Level::Danger)], "{bad:?}");
        }
        // what no env file has to carry any more is carried as it is: a trailing backslash, `[[`, a quote in the result
        assert_eq!(media("/a\\"), vec![("host_path:/a\\".into(), Level::Warn)]);
        assert_eq!(media("[[ROOT]]"), vec![], "a volume name");
        assert_eq!(media("\"it's\""), vec![], "a volume name");
        // as Compose reads them: review R's quoted `/` is `/`, the quoted socket is the socket, a comment and the blanks go, an
        // unset reference is empty, a default is taken
        assert_eq!(media("'/'"), vec![("host_root".into(), Level::Danger)]);
        assert_eq!(media("\"/\""), vec![("host_root".into(), Level::Danger)]);
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", "\"/var/run/docker.sock\"")])), vec!["docker_socket"]);
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", "/mnt/x #y")])), vec!["host_path:/mnt/x"]);
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", " /mnt/My Media ")])), vec!["host_path:/mnt/My Media"], "the blanks around go, as Compose trims them");
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", "${EXPORTS_DATA_ROOT}/bitcoin")])), vec!["host_path:/bitcoin"]);
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", "${NOPE:-/srv/x}")])), vec!["host_path:/srv/x"]);
        // a reference to the stack's own variable above it is filled in; one below it is not (yet) set, as the reader sees it
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", "$APP_DATA_DIR/m")])), Vec::<String>::new());
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [\"${MEDIA}:/media\"]\n"), &[("MEDIA", "$LATER/m"), ("LATER", "/srv/apps/app")])), vec!["host_path:/m"]);
        // the installer's variable through a value: refused, and what refers to it is `unknown`, never its text
        assert_eq!(keys(&scan_yaml(&svc("    environment: { DB: \"${X}\" }\n"), &[("X", "${KOMODO_INIT_ADMIN_PASSWORD}")])), vec!["unknown:services.app.environment.DB: ${X}"]);
        assert!(env_resolve(&[("X".into(), "${KOMODO_INIT_ADMIN_PASSWORD}".into())])[0].1.as_ref().is_err_and(|e| e.contains("$KOMODO_INIT_ADMIN_PASSWORD")));
    }

    /// The reading follows compose-go's own tests (`dotenv/godotenv_test.go` — `TestParsing`, `TestExpanding`,
    /// `TestSubstitutions`, the `quoted`/`plain`/`unquoted`/`equals` fixtures — and `template/template_test.go`): the text after
    /// `KEY=` and what Compose makes of it, the variables above in the file being the reader's only environment.
    #[test]
    fn the_dotenv_reading_follows_compose_gos_own_tests() {
        let none = |_: &str| Ok(None);
        for (raw, want) in [
            ("bar", "bar"), (" bar", "bar"), ("\"bar\"", "bar"), ("'bar'", "bar"), (r#""escaped\"bar""#, "escaped\"bar"), (r#""\"quoted\"""#, "\"quoted\""), (r#""'d'""#, "'d'"), ("1", "1"), (" 3", "3"), ("", ""),
            ("Foo=bar", "Foo=bar"), ("1:B", "1:B"), (r#""bar\nbaz""#, "bar\nbaz"), (r"a\tb", r"a\tb"), (r#""a\tb""#, "a\tb"), (r#""Z\aZ\bZ\fZ\nZ\rZ\tZ\vZ\\Z""#, "Z\x07Z\x08Z\x0cZ\nZ\rZ\tZ\x0bZ\\Z"),
            ("foobar=", "foobar="), ("bar ", "bar"), ("bar # this is foo", "bar"), ("bar #this is foo", "bar"), ("bar #", "bar"), ("123#not-an-inline-comment", "123#not-an-inline-comment"), ("my string # Inline comment", "my string"),
            (r##""bar#baz""##, "bar#baz"), (r##""bar#baz"#"##, "bar#baz"), (r##""bar#baz" # comment"##, "bar#baz"), ("'bar#baz' # comment", "bar#baz"), (r##""bar#baz#bang" # comment"##, "bar#baz#bang"), (r##""ba#r""##, "ba#r"), ("'ba#r'", "ba#r"),
            (r#""bar\n\ b\az""#, "bar\n\\ b\x07z"), (r#""bar\\\n\ b\az""#, "bar\\\n\\ b\x07z"), (r#""bar\\r\ b\az""#, "bar\\r\\ b\x07z"), (r#""bar\nbaz\\""#, "bar\nbaz\\"), (r#""\x07""#, r"\x07"), (r#""\u12e4""#, r"\u12e4"), (r#""\U00101234""#, r"\U00101234"),
            ("'1'", "1"), ("''", ""), (r"'\n'", r"\n"), ("\"\"", ""), (r#""\n""#, "\n"), (r#""echo 'asd'" # Inline comment"#, "echo 'asd'"), (r"'Let\'s go!'", "Let's go!"), ("\"last value\"", "last value"),
            ("'postgres://localhost:5432/database?sslmode=disable'", "postgres://localhost:5432/database?sslmode=disable"), ("\"some quoted phrase\"", "some quoted phrase"), ("then another one with an unquoted phrase special è char", "then another one with an unquoted phrase special è char"),
            ("'quote $FOO'", "quote $FOO"), (r#""foo\$BAR""#, "foo$BAR"), (r#""foo\${BAR}""#, "foo${BAR}"), ("$FOO", ""),
        ] {
            assert_eq!(dotenv_read(raw, &none).as_deref(), Ok(want), "{raw}");
        }
        for raw in [r#""\0123""#, "\"unterminated", "'first line"] { assert!(dotenv_read(raw, &none).is_err(), "{raw}"); }
        // TestExpanding and the substitutions fixtures: the variables above in the file
        let file = |pairs: &[(&str, &str)]| env_resolve(&pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>()).into_iter().map(|(k, r)| (k, r.unwrap())).collect::<Vec<_>>();
        let pairs = |p: &[(&str, &str)]| p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        assert_eq!(file(&[("FOO", "test"), ("BAR", "$FOO")]), pairs(&[("FOO", "test"), ("BAR", "test")]));
        assert_eq!(file(&[("FOO", "test"), ("BAR", "${FOO}bar")]), pairs(&[("FOO", "test"), ("BAR", "testbar")]));
        assert_eq!(file(&[("FOO", "test"), ("BAR", "\"quote $FOO\"")]), pairs(&[("FOO", "test"), ("BAR", "quote test")]));
        assert_eq!(file(&[("FOO", "test"), ("BAR", r#""foo\${FOO} ${FOO}""#)]), pairs(&[("FOO", "test"), ("BAR", "foo${FOO} test")]));
        assert_eq!(file(&[("OPTION_A", "1"), ("OPTION_B", "${OPTION_A}"), ("OPTION_C", "$OPTION_B"), ("OPTION_D", "${OPTION_A}_${OPTION_B}"), ("OPTION_E", "${OPTION_NOT_DEFINED}")]),
            pairs(&[("OPTION_A", "1"), ("OPTION_B", "1"), ("OPTION_C", "1"), ("OPTION_D", "1_1"), ("OPTION_E", "")]));
        assert_eq!(file(&[("OPTION_A", "${OPTION_A:-1}"), ("OPTION_B", "${OPTION_A}")]), pairs(&[("OPTION_A", "1"), ("OPTION_B", "1")]));
        // template_test.go, with its mapping FOO=first, BAR="" (set and empty)
        let defaults = |n: &str| Ok(match n { "FOO" => Some("first".to_string()), "BAR" => Some(String::new()), _ => None });
        for (t, want) in [
            ("$${foo}", "${foo}"), ("foo", "foo"), ("a $ string", "a $ string"), ("^REGEX$", "^REGEX$"), ("$}", "$}"), ("$", "$"), ("$FOO-bar", "first-bar"), ("This ${missing} var", "This  var"), ("This ${BAR} var", "This  var"),
            ("This $FOO var", "This first var"), ("This ${FOO} var", "This first var"), ("ok ${missing:-def}", "ok def"), ("ok ${missing-def}", "ok def"), ("${A:+${A},}B", "B"), ("${A:-${B}}", ""),
            ("ok ${BAR:-def}", "ok def"), ("ok ${FOO:-def}", "ok first"), ("ok ${BAR-def}", "ok "), ("ok ${UNSET_VAR:+presence_value}", "ok "), ("ok ${UNSET_VAR+presence_value}", "ok "), ("ok ${FOO:+presence_value}", "ok presence_value"),
            ("ok ${FOO+presence_value}", "ok presence_value"), ("ok ${BAR+presence_value}", "ok presence_value"), ("ok ${BAR:+presence_value}", "ok "), ("ok ${BAR:-/non:-alphanumeric}", "ok /non:-alphanumeric"),
            ("-ok ${BAR:-defaultValue}", "-ok defaultValue"), ("+ok ${UNSET:-${BAR-defaultValue}}", "+ok "), ("-ok ${FOO:-defaultValue}", "-ok first"), (":-ok ${UNSET-defaultValue}", ":-ok defaultValue"), (":-ok ${BAR-defaultValue}", ":-ok "),
            (":?ok ${BAR-defaultValue}", ":?ok "), (":?ok ${BAR:-defaultValue}", ":?ok defaultValue"), (":+ok ${BAR:-defaultValue}", ":+ok defaultValue"), ("+ok ${BAR-defaultValue}", "+ok "), ("?ok ${BAR:-defaultValue}", "?ok defaultValue"),
            ("ok ${UNSET_VAR-$FOO}", "ok first"), ("ok ${UNSET_VAR-${FOO}}", "ok first"), ("ok ${UNSET_VAR-${FOO} ${FOO}}", "ok first first"), ("ok ${BAR:-$FOO}", "ok first"), ("ok ${BAR:-${FOO}}", "ok first"),
            ("ok ${BAR:-${FOO} ${FOO}}", "ok first first"), ("ok ${BAR+$FOO}", "ok first"), ("ok ${BAR+$FOO ${FOO:+second}}", "ok first second"), ("${FOO?${B}}", "first"),
        ] {
            assert_eq!(dotenv_substitute(t, &defaults).as_deref(), Ok(want), "{t}");
        }
        for t in ["${", "${}", "${ }", "${ foo}", "${foo }", "${foo!}", "not ok ${UNSET_VAR:?Mandatory Variable Unset}", "not ok ${BAR:?Mandatory Variable Empty}", "not ok ${UNSET_VAR:?}", "not ok ${UNSET_VAR?Mandatory Variable Unset}", "not ok ${UNSET_VAR?}",
            "${A:-{x}", "$\u{17f}", "${\u{212a}}"] {
            assert!(dotenv_substitute(t, &defaults).is_err(), "{t}");
        }
    }

    /// R-3, as the hand-over is now: no env file goes to the installer; every stack value is read as Compose read it from
    /// the env file (`env_resolve`) and filled into the compose by the core, which goes as JSON with `$` doubled. For every
    /// value of the corpus — the catalog's literals included — the value Compose works with after reading the hand-over text
    /// (`handover_value`: JSON parsed, `$$` read back as `$`) is exactly the resolved value, or the value is refused. A plain
    /// value comes out byte-identical. A key Compose's reader does not take stays refused, as its env file failed before.
    #[test]
    fn r3_every_stack_value_reaches_compose_exactly_through_the_hand_over() {
        let mut values: Vec<String> = ["", "Ab3dE5gH7jK9mN2pQ4rS6tU8", "0123456789abcdef0123456789abcdef", "/srv/apps/app/data", "https://box.example:8450", "Etc/UTC", " leading", "trailing ", "a b  c", "x=y:z", "pa$$word", "$HOME", "${KOMODO_INIT_ADMIN_PASSWORD}",
            "\"quoted\"", "say \"hi\"", "back\\slash", "\\\\server\\share", "#start", "mid#hash", "tab\t#x", "unicode é ✓", "-dash", "//slashes", "a:b", "[x]", "]]", "[[NOT_A_VARIABLE]]", "{\"json\": [1, 2]}", "\\'", "it's", "ends\\", "a #b"].iter().map(|s| s.to_string()).collect();
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store"));
        let mut catalog = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path().join("manifest.yaml");
            let Ok(m) = serde_yaml_ng::from_str::<crate::model::AppManifest>(&std::fs::read_to_string(&p).unwrap_or_default()) else { continue };
            for spec in m.env.values() { if let crate::model::EnvSpec::Literal(s) = spec { values.push(s.clone()); catalog += 1; } }
        }
        assert!(catalog > 1000, "the catalog's literals are in the corpus: {catalog}");
        values.extend(["\"\"", "''", "\"0 * * * *\"", " * */6 * * *", "${local_ips}", "$SERVICE_URL_X", "${A}-$A", "\"a\\tb $A\"", "'$A'", "${NOPE:-/d}", "\"it's\"", "${HOME}", "${KOMODO_X:-y}", "\"x\" y", "'x", "a\nb"].map(String::from));
        let (mut plain, mut read, mut refused) = (0, 0, 0);
        for v in &values {
            let pairs = [("A".to_string(), "1".to_string()), ("VALUE".to_string(), v.clone()), ("APP_DATA_DIR".to_string(), "/srv/apps/app".to_string())];
            let resolved = env_resolve(&pairs)[1].1.clone();
            let env = env_lookup(&pairs);
            let f = move |k: &str| env.get(k).cloned();
            let ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
            let c = canonical(&json!({ "services": { "app": { "image": "x", "environment": { "V": "${VALUE}" }, "command": ["sh", "-c", "echo $$VALUE ${VALUE}"] } } }), &ctx);
            let text = handover_checked(&c.value).unwrap_or_else(|e| panic!("{v:?}: {e}"));
            let sent = handover_read(&text).expect("a hand-over text");
            assert_eq!(sent, c.value, "{v:?}: the text sent, read as YAML, is the judged value");
            assert_eq!(handover_value(&text).as_ref(), Some(&c.value), "{v:?}: and as JSON");
            match resolved {
                Ok(r) => {
                    assert!(c.items.is_empty(), "{v:?}: {:?}", c.items);
                    assert_eq!(sent["services"]["app"]["environment"]["V"], json!(r), "{v:?}");
                    assert_eq!(sent["services"]["app"]["command"][2], json!(format!("echo $VALUE {r}")), "{v:?}");
                    if r == *v { plain += 1 } else { read += 1 }
                }
                Err(_) => { assert!(!c.items.is_empty() && c.items.iter().all(|i| i.code == "unknown"), "{v:?}: {:?}", c.items); refused += 1; }
            }
            // a plain value — no `$`, no quote at the start, no blanks around, no ` #`, no line break — is untouched
            if !v.contains('$') && !v.starts_with(['\'', '"']) && v.trim() == v && !v.contains(" #") && !v.contains('\n') {
                assert_eq!(env_resolve(&pairs)[1].1.as_deref(), Ok(v.as_str()), "{v:?}");
            }
        }
        for k in ["9X", "\"$bitcoin_var\"", "A B"] { assert!(env_resolve(&[(k.to_string(), "1".to_string())])[0].1.is_err(), "{k}"); }
        println!("\nthe environment of a stack: values checked {} (of the catalog {catalog}): as they are {plain}, read as Compose does {read}, refused {refused}", values.len());
    }

    /// R-1: a local volume whose `device` is not an absolute path after interpolation — relative, `.`, empty, unresolved —
    /// with or without `driver: local`, whatever `o` says: dockerd mounts it relative to its own working directory, `/`.
    #[test]
    fn r1_a_volume_device_that_is_not_an_absolute_path_is_danger() {
        for (what, decl) in [
            ("no driver, o: bind, device: .", "    driver_opts: { type: none, o: bind, device: \".\" }\n"),
            ("driver local, o: bind,rw, device: .", "    driver: local\n    driver_opts: { type: none, o: \"bind,rw\", device: \".\" }\n"),
            ("o: rbind, device: .", "    driver_opts: { type: none, o: rbind, device: \".\" }\n"),
            ("no driver, o: bind, device: etc", "    driver_opts: { type: none, o: bind, device: etc }\n"),
            ("o: ro,bind, device: run", "    driver_opts: { type: none, o: \"ro,bind\", device: run }\n"),
            ("no type, device: ./x", "    driver_opts: { o: bind, device: ./x }\n"),
            ("empty device", "    driver_opts: { type: none, o: bind, device: \"\" }\n"),
            ("no device at all", "    driver_opts: { type: none, o: bind }\n"),
            ("device from a value the core refuses", "    driver_opts: { type: none, o: bind, device: \"${Q}\" }\n"),
        ] {
            let i = scan_yaml(&format!("services:\n  app:\n    image: x\n    volumes: [\"host:/host\"]\nvolumes:\n  host:\n{decl}"), &[("Q", "'/")]);
            assert!(i.iter().any(|i| i.code == "host_system_path" && i.level == Level::Danger), "{what}: {i:?}");
        }
        // an absolute device is judged as the bind it is
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"host:/host\"]\nvolumes:\n  host:\n    driver_opts: { type: none, o: bind, device: \"${APP_DATA_DIR}/x\" }\n", &[])), Vec::<String>::new());
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"host:/host\"]\nvolumes:\n  host:\n    driver_opts: { type: none, o: rbind, device: / }\n", &[])), vec!["host_root"]);
        // an unset variable is empty: `${NOPE}/x` is `/x`, judged as the bind it is; an empty type with a bind flag binds the device
        let vol = |decl: &str| keys(&scan_yaml(&format!("services:\n  app:\n    image: x\n    volumes: [\"host:/host\"]\nvolumes:\n  host:\n{decl}"), &[]));
        assert_eq!(vol("    driver_opts: { type: none, o: bind, device: \"${NOPE}/x\" }\n"), vec!["host_path:/x"]);
        assert_eq!(vol("    driver_opts: { type: \"${T}\", o: bind, device: /srv/apps/app/x }\n"), Vec::<String>::new());
        // a quoted value is what Compose reads: `'/'` is `/`
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"host:/host\"]\nvolumes:\n  host:\n    driver_opts: { type: none, o: bind, device: \"${Q}\" }\n", &[("Q", "'/'")])), vec!["host_root"]);
    }

    /// R-12: any other filesystem type the local driver mounts in the host's namespace, and overlay layers, are the host.
    #[test]
    fn r12_a_kernel_filesystem_or_an_overlay_through_the_volume_driver_is_danger() {
        for (opts, want) in [
            ("{ type: sysfs, device: sysfs }", "host_system_path:k type=sysfs"),
            ("{ type: proc, device: proc }", "host_system_path:k type=proc"),
            ("{ type: cgroup, device: cgroup, o: rdma }", "host_system_path:k type=cgroup o=rdma"),
            ("{ type: overlay, device: overlay, o: \"lowerdir=/,upperdir=/srv/apps/app/u,workdir=/srv/apps/app/w\" }", "host_system_path:k type=overlay o=lowerdir=/,upperdir=/srv/apps/app/u,workdir=/srv/apps/app/w"),
            ("{ type: none, o: \"bind,lowerdir=/\", device: /srv/apps/app/x }", "host_system_path:k type=none o=bind,lowerdir=/"),
            ("{ type: btrfs, device: /dev/sdb1 }", "host_system_path:k type=btrfs"),
            ("{ type: SYSFS, device: x }", "host_system_path:k type=sysfs"),
        ] {
            let i = scan_yaml(&format!("services:\n  app:\n    image: x\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver_opts: {opts}\n"), &[]);
            assert_eq!(levels(&i), vec![(want.to_string(), Level::Danger)], "{opts}");
        }
        // tmpfs with size, mode and owner options is memory; a network share (the host's own exports may be among what it
        // reaches) and a plugin with options are danger (an allowlist)
        assert_eq!(levels(&scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver_opts: { type: nfs4, o: \"addr=10.0.0.5\", device: \":/e\" }\n", &[])), vec![("host_system_path:k type=nfs4 o=addr=10.0.0.5".into(), Level::Danger)]);
        assert_eq!(scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver_opts: { type: tmpfs, device: tmpfs, o: \"size=100m\" }\n", &[]), vec![]);
        assert_eq!(levels(&scan_yaml("services:\n  app:\n    image: x\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver: local-persist\n    driver_opts: { mountpoint: / }\n", &[])), vec![("foreign_volume:k (driver local-persist with options)".into(), Level::Danger), ("foreign_volume:k (driver local-persist)".into(), Level::Warn)]);
    }

    /// R-2: the short volume syntax is interpolated as a whole before it is split at `:`; so are the other fields.
    #[test]
    fn r2_a_volume_whose_colon_comes_from_interpolation_is_seen() {
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"${HOSTROOT:-/:/host}\"]\n"), &[])), vec![("host_root".into(), Level::Danger)]);
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"${SOCK:-/var/run/docker.sock:/var/run/docker.sock}\"]\n"), &[])), vec![("docker_socket".into(), Level::Danger)]);
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"${MEDIA}\"]\n"), &[("MEDIA", "/:/host")])), vec![("host_root".into(), Level::Danger)]);
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"${V}\"]\n"), &[])), vec![("host_path:«»".into(), Level::Danger)], "a spec that resolves to nothing");
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"/data\"]\n"), &[])), vec![], "an anonymous volume stays one");
        // the other fields read the same way: the long type, volumes_from, networks in list form, a build context
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [{ type: \"${T}\", source: /, target: /h }]\n"), &[("T", "bind")])), vec!["host_root"]);
        assert_eq!(keys(&scan_yaml(&svc("    volumes_from: [\"${F}\"]\n"), &[("F", "container:komodo-core-1")])), vec!["foreign_volume:volumes_from container:komodo-core-1"]);
        assert_eq!(keys(&scan_yaml(&svc("    networks: [\"${N}\"]\nnetworks:\n  egress: { external: true, name: cloudos-egress }\n"), &[("N", "egress")])), vec!["foreign_network:cloudos-egress"]);
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    build: \"${C}\"\n", &[("C", "/etc")])), vec!["host_system_path:/etc", "build"]);
        assert_eq!(keys(&scan_yaml(&svc("    network_mode: \"${M}\"\n"), &[("M", "host")])), vec!["host_network"]);
        assert_eq!(keys(&scan_yaml(&svc("    pid: \"${M}\"\n"), &[("M", "host")])), vec!["host_pid"]);
        assert_eq!(keys(&scan_yaml(&svc("    devices: [\"${D}\"]\n"), &[("D", "/dev/sda:/dev/sda")])), vec!["device:/dev/sda"]);
        assert_eq!(keys(&scan_yaml(&svc("    ports: [\"${P}\"]\n"), &[("P", "0.0.0.0:22:22")])), vec!["published_port:0.0.0.0:22:22"]);
    }

    /// R-5, the path half: a bind source below another writable bind source of the same compose can be swapped for a link
    /// by the running app before the next start; `./` binds and named volumes with a device count as sources. Warn (the
    /// lead's decision: a latent path, not access given outright), and still blocking until the owner accepts it.
    #[test]
    fn r5_a_bind_below_another_writable_bind_is_a_blocking_warn() {
        let nested = |body: &str| scan_yaml(&svc(body), &[]).into_iter().filter(|i| i.code == "nested_bind").map(|i| (i.key, i.level)).collect::<Vec<_>>();
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}:/all\", \"${APP_DATA_DIR}/x:/x\"]\n"), vec![("nested_bind:/srv/apps/app/x".into(), Level::Warn)]);
        assert_eq!(nested("    volumes: [\"./:/stack\", \"./x:/x\"]\n"), vec![("nested_bind:./x".into(), Level::Warn)]);
        assert_eq!(nested("    volumes: [\".:/stack\", \"./conf/app.yaml:/app.yaml:ro\"]\n"), vec![("nested_bind:./conf/app.yaml".into(), Level::Warn)], "a read-only inner bind is swapped all the same");
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}:/all\", \"data:/data\"]\nvolumes:\n  data: { driver_opts: { type: none, o: bind, device: \"${APP_DATA_DIR}/data\" } }\n"), vec![("nested_bind:/srv/apps/app/data".into(), Level::Warn)]);
        assert_eq!(nested("    volumes: [\"all:/all\", \"${APP_DATA_DIR}/x:/x\"]\nvolumes:\n  all: { driver_opts: { type: none, o: bind, device: \"${APP_DATA_DIR}\" } }\n"), vec![("nested_bind:/srv/apps/app/x".into(), Level::Warn)]);
        let two = "services:\n  a:\n    image: x\n    volumes: [\"${APP_DATA_DIR}:/all\"]\n  b:\n    image: y\n    volumes: [{ type: bind, source: \"${APP_DATA_DIR}/b\", target: /b }]\n";
        assert_eq!(scan_yaml(two, &[]).iter().map(|i| (i.key.as_str(), i.service.as_str())).collect::<Vec<_>>(), vec![("nested_bind:/srv/apps/app/b", "b")], "across services");
        // not that: the outer one read-only, siblings, one path twice
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}:/all:ro\", \"${APP_DATA_DIR}/x:/x\"]\n"), vec![]);
        // the mode as Compose reads it (5.6.1): the last of `ro` and `rw` wins, an option it does not know — a blank, upper
        // case — is ignored and the mount stays writable
        for writable in ["ro,rw", " ro", "ro ", "RO", "rw", "z"] {
            assert_eq!(nested(&format!("    volumes: [\"${{APP_DATA_DIR}}:/all:{writable}\", \"${{APP_DATA_DIR}}/x:/x\"]\n")), vec![("nested_bind:/srv/apps/app/x".into(), Level::Warn)], "mode “{writable}” is writing");
        }
        for read_only in ["rw,ro", "ro,z", "z,ro", "ro,ro", "ro,nocopy"] {
            assert_eq!(nested(&format!("    volumes: [\"${{APP_DATA_DIR}}:/all:{read_only}\", \"${{APP_DATA_DIR}}/x:/x\"]\n")), vec![], "mode “{read_only}” is reading alone");
        }
        // a target of one letter is a Windows drive for Compose: `…:e:ro` is the target `e:ro` with no options — writable
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}:e:ro\", \"${APP_DATA_DIR}/x:/x\"]\n"), vec![("nested_bind:/srv/apps/app/x".into(), Level::Warn)]);
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}:ee:ro\", \"${APP_DATA_DIR}/x:/x\"]\n"), vec![]);
        assert_eq!(nested("    volumes: [{ type: bind, source: \"${APP_DATA_DIR}\", target: /all, read_only: true }, \"${APP_DATA_DIR}/x:/x\"]\n"), vec![]);
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}/a:/a\", \"${APP_DATA_DIR}/b:/b\", \"./c:/c\", \"./d:/d\"]\n"), vec![]);
        assert_eq!(nested("    volumes: [\"${APP_DATA_DIR}:/a\", \"${APP_DATA_DIR}/:/b\"]\n"), vec![]);
        // the swap: at the gate the nested pair is already refused, before any link exists
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        std::fs::create_dir_all(root.join("app/x")).unwrap();
        let env = env_of(&[("APP_DATA_DIR", root.join("app").to_str().unwrap())]);
        let f = move |k: &str| env.get(k).cloned();
        let real = |p: &Path| crate::hostaccess_svc::real_path(p);
        let mut ctx = Ctx::new("app", &root, &f);
        ctx.realpath = Some(&real);
        let v: Value = serde_yaml_ng::from_str("services:\n  app:\n    image: x\n    restart: unless-stopped\n    volumes: [\"${APP_DATA_DIR}:/all\", \"${APP_DATA_DIR}/x:/x\"]\n").unwrap();
        assert_eq!(keys(&blocking(&scan(&v, &ctx), &[])), vec![format!("nested_bind:{}", root.join("app/x").display())]);
    }

    /// R-6: a build tags its image with `image:` and `build.tags` in the host's one image store.
    #[test]
    fn r6_a_build_tagged_with_a_platform_or_a_foreign_image() {
        let i = scan_yaml(&svc("    build: { context: ., dockerfile_inline: \"FROM caddy:2\\nCOPY . /x\", tags: [\"ghcr.io/moghtech/komodo-periphery:2\"] }\n").replace("image: x", "image: \"caddy:2\""), &[]);
        assert_eq!(levels(&i), vec![("build:image=caddy:2".into(), Level::Danger), ("build:image=ghcr.io/moghtech/komodo-periphery:2".into(), Level::Danger), ("build".into(), Level::Warn)]);
        for (image, level) in [("docker.io/library/caddy:2", Some(Level::Danger)), ("postgres:16-alpine", Some(Level::Danger)), ("tecnativa/docker-socket-proxy:3.4", Some(Level::Danger)), ("ghcr.io/coder/coder:v2", Some(Level::Danger)), ("ghcr.io/ferretdb/ferretdb", Some(Level::Danger)),
            ("nginx:latest", Some(Level::Warn)), ("other-app-web", Some(Level::Warn)), ("app-x", Some(Level::Warn)), ("${IMG:-caddy}", Some(Level::Danger)),
            // unset: empty — the build tags the compose default name
            ("${IMG}", None), ("app", None), ("app-app", None), ("app_tools:1", None), ("cloudos/app:1.8", None)] {
            let i = scan_yaml(&format!("services:\n  app:\n    image: \"{image}\"\n    build: .\n"), &[]);
            assert_eq!(i.iter().find(|i| i.key.starts_with("build:image=")).map(|i| i.level), level, "{image}");
        }
        // without a build an image is only pulled
        assert_eq!(scan_yaml("services:\n  app:\n    image: caddy:2\n", &[]), vec![]);
    }

    /// R-13: a build context is remote only by compose-go's own starts; a `://` inside a path is a directory name.
    #[test]
    fn r13_a_build_context_is_remote_only_by_composes_prefixes() {
        // the stack directory itself, writable, is danger on its own
        assert_eq!(levels(&scan_yaml("services:\n  app:\n    volumes: [\"./:/stack\"]\n    build: { context: \"./x://../../../..\", dockerfile_inline: \"FROM busybox\\nCOPY . /ctx\" }\n", &[])), vec![("host_system_path:./ (stack directory)".into(), Level::Danger), ("host_system_path:./x://../../../..".into(), Level::Danger), ("build".into(), Level::Warn)]);
        assert_eq!(bld("    build: { context: \"./x/../../../..\" }\n"), vec!["host_system_path:./x/../../../..", "build"]);
        for remote in ["https://github.com/x/y.git#main", "http://x/c.tar.gz", "git://x/y", "ssh://git@x/y", "github.com/x/y", "git@github.com:x/y.git"] {
            assert_eq!(bld(&format!("    build: {{ context: \"{remote}\" }}\n")), vec!["build"], "{remote}");
        }
        assert_eq!(bld("    build: { context: \"docker-image://alpine\" }\n"), vec!["host_system_path:docker-image://alpine", "build"], "only an additional context names an image");
        assert_eq!(bld("    build: { context: ., additional_contexts: { base: \"docker-image://alpine:3\", svc: \"service:db\", up: \"../..\", oci: \"oci-layout:///etc/x@sha256:abc\", rem: \"https://x/y.git\", odd: \"./a://b\" } }\n"), vec!["host_system_path:../..", "host_system_path:./a://b", "host_system_path:/etc/x", "build"]);
    }

    /// L-3: a logging driver other than the local ones, and settings of a network compose makes, are warn.
    #[test]
    fn l3_logging_drivers_and_bridge_settings_warn() {
        assert_eq!(levels(&scan_yaml(&svc("    logging: { driver: syslog, options: { syslog-address: \"tcp://127.0.0.1:9120\" } }\n"), &[])), vec![("log_driver:syslog".into(), Level::Warn)]);
        assert_eq!(levels(&scan_yaml(&svc("    logging: { driver: fluentd, options: { fluentd-address: \"unix:///var/run/docker.sock\" } }\n"), &[])), vec![("log_driver:fluentd".into(), Level::Warn)]);
        // unset: empty — Docker's default driver
        assert_eq!(scan_yaml(&svc("    logging: { driver: \"${LD}\" }\n"), &[]), vec![]);
        assert_eq!(levels(&scan_yaml(&svc("    logging: { driver: \"${LD}\" }\n"), &[("LD", "gelf")])), vec![("log_driver:gelf".into(), Level::Warn)]);
        for plain in ["json-file", "local", "none", "journald"] { assert_eq!(one(&format!("    logging: {{ driver: {plain} }}\n")), Vec::<String>::new(), "{plain}"); }
        let y = "services:\n  app:\n    image: x\n    networks: [lan]\nnetworks:\n  lan:\n    driver: bridge\n    driver_opts: { com.docker.network.bridge.gateway_mode_ipv4: nat-unprotected, com.docker.network.bridge.trusted_host_interfaces: eth0 }\n    ipam: { config: [ { subnet: 192.168.1.0/24 } ] }\n";
        assert_eq!(levels(&scan_yaml(y, &[])), vec![
            ("network_setting:app_lan driver_opts com.docker.network.bridge.gateway_mode_ipv4,com.docker.network.bridge.trusted_host_interfaces".into(), Level::Warn),
            ("network_setting:app_lan ipam {\"config\":[{\"subnet\":\"192.168.1.0/24\"}]}".into(), Level::Warn),
        ]);
        // the predefined host network by name is host networking
        assert_eq!(keys(&scan_yaml("services:\n  app:\n    image: x\n    networks: [h]\nnetworks:\n  h: { external: true, name: host }\n", &[])), vec!["host_network"]);
    }

    /// L-4: a container name the platform uses or could use is danger; one outside the app's own is warn. `hostname` is
    /// plain: Docker's DNS never answers it.
    #[test]
    fn l4_a_platform_container_name_is_danger() {
        assert_eq!(levels(&scan_yaml(&svc("    container_name: gate-alpha\n    labels: { cloudos.kind: gate, cloudos.gate.spec: \"2\" }\n"), &[])), vec![("container_name:gate-alpha".into(), Level::Danger), ("platform_label:cloudos.gate.spec".into(), Level::Danger), ("platform_label:cloudos.kind".into(), Level::Danger)]);
        for n in ["cloudos-docker-ro", "cloudos-edge", "komodo-core-1", "coder", "01-coder-incus-postgres-1", "${N:-komodo-x}"] {
            let shown = if n.starts_with('$') { "komodo-x" } else { n };
            assert_eq!(levels(&scan_yaml(&svc(&format!("    container_name: \"{n}\"\n")), &[])), vec![(format!("container_name:{shown}"), Level::Danger)], "{n}");
        }
        for n in ["gitea", "app-x", "other-app-web-1"] { assert_eq!(levels(&scan_yaml(&svc(&format!("    container_name: {n}\n")), &[])), vec![(format!("container_name:{n}"), Level::Warn)], "{n}"); }
        for n in ["app", "app_web", "app-app-1"] { assert_eq!(one(&format!("    container_name: {n}\n")), Vec::<String>::new(), "{n}"); }
        assert_eq!(one("    hostname: cloudos-edge\n    domainname: komodo\n"), Vec::<String>::new());
        assert_eq!(levels(&scan_yaml(&svc("    labels: [\"com.docker.compose.project=other\"]\n"), &[])), vec![("platform_label:com.docker.compose.project".into(), Level::Warn)]);
    }

    /// The host's shared temp places as a whole, and the volumes of the platform's own projects.
    #[test]
    fn shared_temp_places_and_platform_volumes_are_danger() {
        for t in ["/tmp", "/var/tmp/", "/dev/shm"] { assert_eq!(levels(&scan_yaml(&svc(&format!("    volumes: [\"{t}:/t\"]\n")), &[])), vec![(format!("host_system_path:{}", t.trim_end_matches('/')), Level::Danger)], "{t}"); }
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"/tmp/myapp:/t\"]\n"), &[])), vec![("host_path:/tmp/myapp".into(), Level::Warn)]);
        let vol = |decl: &str| levels(&scan_yaml(&format!("services:\n  app:\n    image: x\n    volumes: [\"v:/v\"]\nvolumes:\n  v: {decl}\n"), &[]));
        assert_eq!(vol("{ external: true, name: 03-edge_caddy-data }"), vec![("foreign_volume:03-edge_caddy-data".into(), Level::Danger)]);
        assert_eq!(vol("{ external: true, name: komodo_mongo-data }"), vec![("foreign_volume:komodo_mongo-data".into(), Level::Danger)]);
        assert_eq!(vol("{ name: cloudos-edge_data }"), vec![("foreign_volume:cloudos-edge_data".into(), Level::Danger)]);
        assert_eq!(vol("{ external: true, name: gitea_data }"), vec![("foreign_volume:gitea_data".into(), Level::Warn)]);
        assert_eq!(vol("{ name: app_data }"), vec![]);
    }

    /// Aliases on a network the app shares are names other containers there resolve: another app's name takes its requests.
    #[test]
    fn an_alias_on_a_shared_network_other_than_the_apps_own_name_warns() {
        let env = env_of(&[("APP_NET", "app-net")]);
        let f = move |k: &str| env.get(k).cloned();
        let mut ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        ctx.networks.extend(["gitea-net".to_string(), crate::service::SHARED_NET.to_string()]);
        let y = "services:\n  app:\n    image: x\n    networks:\n      appnet: { aliases: [db, anything] }\n      link_gitea: { aliases: [gitea, server] }\n      cloudos_shared: { aliases: [app.apps, gitea.apps, app_x] }\n      inner: { aliases: [cache] }\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  link_gitea: { external: true, name: gitea-net }\n  cloudos_shared: { external: true, name: cloudos-shared }\n  inner: {}\n";
        let v: Value = serde_yaml_ng::from_str(y).unwrap();
        assert_eq!(levels(&scan(&v, &ctx)), vec![("network_alias:cloudos_shared: gitea.apps".into(), Level::Warn), ("network_alias:link_gitea: gitea".into(), Level::Warn), ("network_alias:link_gitea: server".into(), Level::Warn)]);
    }

    #[test]
    fn blocking_leaves_out_info_and_what_was_accepted_and_items_are_unique() {
        let i = scan_yaml("services:\n  a:\n    image: x\n    privileged: true\n    volumes: [\"/mnt/m:/m\"]\n    sysctls: [\"net.core.somaxconn=1\"]\n  b:\n    image: y\n    privileged: true\n", &[]);
        assert_eq!(i.iter().map(|i| (i.key.as_str(), i.service.as_str())).collect::<Vec<_>>(), vec![("privileged", "a, b"), ("host_path:/mnt/m", "a"), ("sysctl:net.core.somaxconn", "a")]);
        assert_eq!(keys(&blocking(&i, &[])), vec!["privileged", "host_path:/mnt/m"]);
        assert_eq!(keys(&blocking(&i, &["privileged".to_string()])), vec!["host_path:/mnt/m"]);
        assert!(blocking(&i, &["privileged".to_string(), "host_path:/mnt/m".to_string()]).is_empty());
        let e = HostAccessRequired { app: "plex".into(), missing: blocking(&i, &[]) }.to_string();
        assert!(e.starts_with("plex asks for host access that you have not allowed it: full access to the host (privileged) (service a, b); host directory /mnt/m (service a). Nothing was deployed"), "{e}");
        assert_eq!(serde_json::to_value(&i[0]).unwrap(), json!({ "key": "privileged", "code": "privileged", "level": "danger", "service": "a, b", "detail": null }));
    }

    /// Two long unknown shapes with the same start never share a key (the cut text carries a SHA-256 of the whole).
    #[test]
    fn long_unknown_shapes_keep_apart() {
        let a = format!("{}A", "x".repeat(300));
        let b = format!("{}B", "x".repeat(300));
        let (ka, kb) = (one(&format!("    volumes: [{{ type: weird, source: \"{a}\" }}]\n")), one(&format!("    volumes: [{{ type: weird, source: \"{b}\" }}]\n")));
        assert_eq!((ka.len(), kb.len()), (1, 1));
        assert_ne!(ka, kb);
    }

    /// Held: an alias bomb is refused by the parser before the scan.
    #[test]
    fn an_alias_bomb_is_refused_by_the_parser() {
        let mut y = String::from("x0: &a0 [lol, lol, lol, lol, lol, lol, lol, lol, lol]\n");
        for i in 1..9 { y.push_str(&format!("x{i}: &a{i} [*a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}]\n", p = i - 1)); }
        y.push_str("services:\n  app:\n    image: x\n    labels: { bomb: *a8 }\n");
        assert!(serde_yaml_ng::from_str::<Value>(&y).is_err());
    }

    /// Held: compose tags are refused by the parser (the gate fails closed); merge keys — own keys win; the spellings
    /// of a true `privileged`.
    #[test]
    fn yaml_differences_that_held() {
        assert!(serde_yaml_ng::from_str::<Value>("services:\n  app:\n    image: x\n    privileged: !reset true\n").is_err());
        assert_eq!(one("    <<: { privileged: true }\n    privileged: false\n"), Vec::<String>::new());
        assert_eq!(keys(&scan_yaml("x-b: &b\n  privileged: true\nservices:\n  app:\n    <<: [*b]\n    image: x\n", &[])), vec!["privileged"]);
        for v in ["yes", "on", "\"Y\"", "0x1", "1"] { assert_eq!(one(&format!("    privileged: {v}\n")), vec!["privileged"], "{v}"); }
    }

    /// The catalog (`store/`) after this round: the table, how many apps need consent as the scanner sees the compose (the old
    /// proxy's marker is danger), and as the merged core sees it after rewriting that marker to its own broker (an app whose
    /// only blocking item is the marker then needs nothing). Printed under `--nocapture`.
    #[test]
    fn the_catalog_with_and_without_the_old_proxy_marker() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store"));
        let (mut n, mut strict, mut rewritten) = (0, 0, 0);
        let mut by: std::collections::BTreeMap<(String, Level), usize> = Default::default();
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.join("manifest.yaml").exists()).collect();
        names.sort();
        for p in names {
            let m: crate::model::AppManifest = serde_yaml_ng::from_str(&std::fs::read_to_string(p.join("manifest.yaml")).unwrap()).unwrap();
            if m.kind == crate::model::AppKind::External { continue; }
            n += 1;
            // the core's env in its order (`app_env`: its own variables, then the manifest's), its own `${NAME}` filled in, then
            // read as Compose holds it (`env_lookup`)
            let mut env: Vec<(String, String)> = [("APP_NAME", m.name.clone()), ("APP_DATA_DIR", format!("/srv/apps/{}", m.name)), ("APP_NET", format!("{}-net", m.name)), ("EDGE_HOST", "box.example".into()), ("EDGE_CA_DIR", "/var/lib/cloudos/edge-ca".into()), ("APP_ID", m.name.clone()), ("ROOT_FOLDER_HOST", format!("/srv/apps/{}", m.name)), ("TZ", "Etc/UTC".into())].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            for (k, spec) in &m.env { let v = match spec { crate::model::EnvSpec::Literal(s) => s.clone(), crate::model::EnvSpec::Generate { .. } => "generated".into() }; match env.iter_mut().find(|(e, _)| e == k) { Some(e) => e.1 = v, None => env.push((k.clone(), v)) } }
            for _ in 0..3 { let snap = env.clone(); for (_, v) in env.iter_mut() { for (k, x) in &snap { let pat = format!("${{{k}}}"); if v.contains(&pat) && !x.contains(&pat) { *v = v.replace(&pat, x); } } } }
            let env = env_lookup(&env);
            let look = |k: &str| env.get(k).cloned();
            let doc: Value = serde_yaml_ng::from_str(&std::fs::read_to_string(p.join(&m.compose)).unwrap()).unwrap();
            let mut ctx = Ctx::new(&m.name, Path::new("/srv/apps"), &look);
            ctx.edge_ca_dir = Some(PathBuf::from("/var/lib/cloudos/edge-ca"));
            let items = scan(&doc, &ctx);
            for i in &items { *by.entry((i.code.clone(), i.level)).or_default() += 1; }
            let b = blocking(&items, &[]);
            if !b.is_empty() { strict += 1; }
            if b.iter().any(|i| i.code != "legacy_docker_proxy") { rewritten += 1; }
        }
        println!("\ncatalog: {n}; consent needed {strict} (the marker of the old proxy is danger), {rewritten} (after the core has replaced the marker)\n| code | level | items |\n|---|---|---|");
        for ((c, l), k) in &by { println!("| {c} | {l:?} | {k} |"); }
        assert!(n >= 900 && rewritten <= strict);
    }

    // -----------------------------------------------------------------------------------------------------------------
    // Ways once found around the check, turned into the behaviour that must hold now.

    /// What blocks for this compose with the test env plus `extra`.
    fn blocking_of(yaml: &str, extra: &[(&str, &str)]) -> Vec<String> { keys(&blocking(&scan_yaml(yaml, extra), &[])) }

    /// The resolved value the installer gets for `yaml` (test env plus `extra`), read back from the text that is sent.
    fn sent(yaml: &str, extra: &[(&str, &str)]) -> Value {
        let pairs: Vec<(String, String)> = [("APP_DATA_DIR", "/srv/apps/app"), ("APP_NET", "app-net"), ("ROOT_FOLDER_HOST", "/srv/apps/app")].iter().chain(extra).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let c = canonical(&serde_yaml_ng::from_str(yaml).unwrap(), &Ctx::new("app", Path::new("/srv/apps"), &f));
        let text = handover_checked(&c.value).unwrap();
        assert!(!text.contains("${") && !text.contains("[[") && text.replace("$$", "").find('$').is_none(), "{text}");
        let v = handover_read(&text).unwrap();
        assert_eq!(v, c.value, "the text sent, read as YAML (as Compose reads it), is the judged value");
        assert_eq!(handover_value(&text).as_ref(), Some(&c.value), "and as JSON");
        v
    }

    /// A `bind` flag makes the kernel bind `device` whatever `type` says — judged as the bind it is: tmpfs or a network share
    /// with `bind` at `/` is the host's root; any other type without it is danger unless it is a plain tmpfs.
    #[test]
    fn r2_1_a_bind_flag_makes_any_volume_type_a_bind_of_its_device() {
        let vol = |opts: &str| levels(&scan_yaml(&format!("services:\n  app:\n    image: x\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver_opts: {opts}\n"), &[]));
        assert_eq!(vol("{ type: tmpfs, o: bind, device: / }"), vec![("host_root".into(), Level::Danger)]);
        assert_eq!(vol("{ type: TMPFS, o: \"rbind,rw\", device: /var/run }"), vec![("host_system_path:/var/run".into(), Level::Danger)]);
        assert_eq!(vol("{ type: tmpfs, o: bind, device: . }"), vec![("host_system_path:k device=.".into(), Level::Danger)]);
        assert_eq!(vol("{ type: nfs, o: bind, device: / }"), vec![("host_root".into(), Level::Danger)]);
        assert_eq!(vol("{ type: nfs, o: \"addr=10.0.0.5,bind\", device: /srv/apps/app/x }"), vec![("host_system_path:k type=nfs o=addr=10.0.0.5,bind".into(), Level::Danger)], "a bind with flags the core does not know");
        assert_eq!(vol("{ type: none, o: \"bind,rshared\", device: /srv/apps/app/x }"), vec![("host_system_path:k type=none o=bind,rshared".into(), Level::Danger)]);
        // the importer's own shape, and a plain tmpfs
        assert_eq!(vol("{ type: none, o: bind, device: \"${APP_DATA_DIR}/k\" }"), vec![]);
        assert_eq!(vol("{ type: tmpfs, device: tmpfs, o: \"size=64m,mode=1777,uid=1000\" }"), vec![]);
        assert_eq!(vol("{ type: tmpfs, device: tmpfs, o: \"size=64m,remount\" }"), vec![("host_system_path:k type=tmpfs o=size=64m,remount".into(), Level::Danger)]);
    }

    /// Names Periphery's own image and shell set are not read from the installer any more. The core fills the compose
    /// itself: a stack that defines such a name gets its own value — in the text the installer gets, so Compose cannot put
    /// Periphery's there; one that does not define it is asked about (`installer_env`) and reads as unset. A stack value
    /// that refers to one of them is refused.
    #[test]
    fn r2_2_names_the_installers_image_sets_are_the_stacks_own_or_asked() {
        let env = [("SSL_CERT_DIR", "/srv/apps/app/a/b/c/d"), ("SSL_CERT_FILE", "/srv/apps/app/ca.crt"), ("_", "/srv/apps/app/x/y")];
        assert_eq!(blocking_of(&svc("    volumes: [\"${SSL_CERT_DIR}/../../../..:/host\"]\n"), &env), Vec::<String>::new(), "the app's own directory, as sent");
        assert_eq!(sent(&svc("    volumes: [\"${SSL_CERT_DIR}/../../../..:/host\"]\n"), &env)["services"]["app"]["volumes"][0], "/srv/apps/app/a/b/c/d/../../../..:/host");
        assert_eq!(sent(&svc("    volumes: [\"${_}/../..:/host\"]\n"), &env)["services"]["app"]["volumes"][0], "/srv/apps/app/x/y/../..:/host");
        assert_eq!(blocking_of(&svc("    volumes: [\"${SSL_CERT_DIR}/../../../..:/host\"]\n"), &[]), vec!["host_root", "installer_env:SSL_CERT_DIR"]);
        for n in ["SSL_CERT_DIR", "SSL_CERT_FILE", "_", "SHLVL"] { assert!(env_resolve(&[("X".into(), format!("${{{n}}}/x"))])[0].1.is_err(), "{n}"); }
    }

    /// A file Compose reads itself (`env_file`, `label_file`) is danger whatever its path, and so is the stack
    /// directory bound writable — the app could leave such a file, or an `.env`, for the next deploy.
    #[test]
    fn r2_3_a_file_compose_reads_itself_and_the_writable_stack_directory_are_danger() {
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\"./:/stack\"]\n    env_file: [{ path: ./leak.env, required: false }]\n"), &[])), vec![("foreign_file:env_file ./leak.env".into(), Level::Danger), ("host_system_path:./ (stack directory)".into(), Level::Danger)]);
        assert_eq!(levels(&scan_yaml(&svc("    volumes: [\".:/stack\"]\n    env_file: ./leak.env\n    label_file: ./labels\n"), &[])), vec![("foreign_file:env_file ./leak.env".into(), Level::Danger), ("foreign_file:label_file ./labels".into(), Level::Danger), ("host_system_path:. (stack directory)".into(), Level::Danger)]);
        assert_eq!(keys(&scan_yaml(&svc("    volumes: [{ type: bind, source: ./x/.., target: /s }]\n"), &[])), vec!["host_system_path:./x/.. (stack directory)"]);
        assert_eq!(scan_yaml(&svc("    volumes: [\"./:/stack:ro\", \"./data:/data\"]\n"), &[]), vec![], "read-only, or a directory inside it");
    }

    /// The nested-bind check follows links: `b -> a` inside the data directory no longer hides that `b/x` lies below the
    /// writable `a` — blocking before the swap, the host's root after it.
    #[test]
    fn r2_4_a_link_inside_the_data_directory_does_not_hide_a_nested_bind() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        std::fs::create_dir_all(root.join("app/a/x")).unwrap();
        std::os::unix::fs::symlink(root.join("app/a"), root.join("app/b")).unwrap();
        let pairs = vec![("APP_DATA_DIR".to_string(), root.join("app").to_str().unwrap().to_string())];
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let real = |p: &Path| crate::hostaccess_svc::real_path(p);
        let mut ctx = Ctx::new("app", &root, &f);
        ctx.realpath = Some(&real);
        let v: Value = serde_yaml_ng::from_str("services:\n  app:\n    image: x\n    restart: unless-stopped\n    volumes: [\"${APP_DATA_DIR}/a:/a\", \"${APP_DATA_DIR}/b/x:/x\"]\n").unwrap();
        assert_eq!(levels(&scan(&v, &ctx)), vec![(format!("nested_bind:{}", root.join("app/b/x").display()), Level::Warn)]);
        std::fs::remove_dir(root.join("app/a/x")).unwrap();
        std::os::unix::fs::symlink("/", root.join("app/a/x")).unwrap();
        assert!(keys(&scan(&v, &ctx)).contains(&"host_root".to_string()));
    }

    /// A platform container named in `container:` is danger — `volumes_from` any container outside the compose always.
    #[test]
    fn r2_5_a_platform_container_by_name_is_danger() {
        for (body, key) in [
            ("    volumes_from: [\"container:komodo-periphery-1\"]\n", "foreign_volume:volumes_from container:komodo-periphery-1"),
            ("    volumes_from: [\"container:cloudos-docker-ro:ro\"]\n", "foreign_volume:volumes_from container:cloudos-docker-ro:ro"),
            ("    volumes_from: [\"container:somebody-else\"]\n", "foreign_volume:volumes_from container:somebody-else"),
            ("    pid: \"container:komodo-periphery-1\"\n", "shared_namespace:pid=container:komodo-periphery-1"),
            ("    network_mode: \"container:cloudos-edge\"\n", "shared_namespace:network_mode=container:cloudos-edge"),
            ("    ipc: \"container:gate-alpha\"\n", "shared_namespace:ipc=container:gate-alpha"),
        ] {
            assert_eq!(levels(&scan_yaml(&svc(body), &[])), vec![(key.to_string(), Level::Danger)], "{body}");
        }
        assert_eq!(levels(&scan_yaml(&svc("    pid: \"container:somebody-else\"\n"), &[])), vec![("shared_namespace:pid=container:somebody-else".into(), Level::Warn)]);
    }

    /// A context that climbs with `..` is walked as the path it also is, whatever it starts with (buildx takes a local
    /// directory first); `build` itself asks the owner.
    #[test]
    fn r2_6_a_git_looking_context_that_climbs_is_walked_as_a_path() {
        let y = |c: &str| format!("services:\n  app:\n    build: {{ context: \"{c}\", dockerfile_inline: \"FROM busybox\\nCOPY . /ctx\" }}\n");
        assert_eq!(levels(&scan_yaml(&y("github.com/../../../.."), &[])), vec![("host_system_path:github.com/../../../..".into(), Level::Danger), ("build".into(), Level::Warn)]);
        assert_eq!(keys(&scan_yaml(&y("git@x/../../../.."), &[])), vec!["host_system_path:git@x/../../../..", "build"]);
        assert_eq!(keys(&scan_yaml(&y("https://x/../../.."), &[])), vec!["host_system_path:https://x/../../..", "build"]);
        assert_eq!(keys(&scan_yaml(&y("gh/../../../.."), &[])), vec!["host_system_path:gh/../../../..", "build"]);
        assert_eq!(levels(&scan_yaml(&y("github.com/x/y"), &[])), vec![("build".into(), Level::Warn)]);
    }

    /// The compose text is resolved once, by the core, with compose-go's reading, and that is what is judged and sent: `$ſ`
    /// and the Kelvin sign are names Go folds (unset — reported), braces in an operator are cut where compose-go cuts them
    /// (reported). No env is needed: the compose text alone.
    #[test]
    fn r2_7_the_compose_text_is_resolved_once_and_sent_as_judged() {
        assert_eq!(blocking_of(&svc("    volumes: [\"$ſ/:/host\"]\n"), &[]), vec!["host_path:$ſ/:/host", "host_root"]);
        assert_eq!(sent(&svc("    volumes: [\"$ſ/:/host\"]\n"), &[])["services"]["app"]["volumes"][0], "/:/host");
        assert_eq!(blocking_of(&svc("    volumes: [\"$\u{212a}/var/run/docker.sock:/var/run/docker.sock\"]\n"), &[]), vec!["docker_socket", "host_path:$\u{212a}/var/run/docker.sock:/var/run/docker.sock"]);
        let y = svc("    volumes: [\"${APP_DATA_DIR:-{{}}/../../..:/host}\"]\n");
        assert_eq!(blocking_of(&y, &[]), vec!["host_path:${APP_DATA_DIR:-{{}}/../../..:/host}", "host_root"]);
        assert_eq!(sent(&y, &[])["services"]["app"]["volumes"][0], "/srv/apps/app/../../..:/host}", "compose-go's reading, judged as sent");
    }

    /// Ways around the check tried again with neighbouring spellings — each line is (compose, extra env, a code that must be
    /// there, its level). 37 variants; they hold.
    #[test]
    fn the_first_pass_findings_and_their_neighbours_stay_closed() {
        let vol = |opts: &str| format!("services:\n  app:\n    image: app\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n{opts}");
        let s = |b: &str| format!("services:\n  app:\n    image: app\n{b}");
        let cases: Vec<(String, Vec<(&str, &str)>, &str, Level)> = vec![
            // R-1
            (vol("    driver_opts: { type: none, o: bind, device: \".\" }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver: local\n    driver_opts: { type: none, o: \"bind,rw\", device: etc }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver_opts: { type: none, o: bind, device: \"${D:-.}\" }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver_opts: { o: rbind, device: / }\n"), vec![], "host_root", Level::Danger),
            (vol("    driver_opts: { type: none, o: bind, device: \"${D}\" }\n"), vec![("D", "'/'")], "host_root", Level::Danger),
            // R-12
            (vol("    driver_opts: { type: sysfs, device: sysfs }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver_opts: { type: Proc, device: proc }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver_opts: { type: overlay, device: overlay, o: \"LOWERDIR=/,upperdir=/u,workdir=/w\" }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver_opts: { type: ext4, device: /dev/sdb1 }\n"), vec![], "host_system_path", Level::Danger),
            (vol("    driver: rclone\n    driver_opts: { remote: x }\n"), vec![], "foreign_volume", Level::Danger),
            // R-2
            (s("    volumes: [\"${X:-/:/host}\"]\n"), vec![], "host_root", Level::Danger),
            (s("    volumes: [\"${A}${B}\"]\n"), vec![("A", "/"), ("B", ":/host")], "host_root", Level::Danger),
            (s("    volumes: [\"${A}:${B}\"]\n"), vec![("A", "/var/run/docker.sock"), ("B", "/s")], "docker_socket", Level::Danger),
            (s("    volumes: [\"${NOPE}\"]\n"), vec![], "host_path", Level::Danger),
            // R-3 (values as Compose holds them)
            (s("    volumes: [\"${M}:/m\"]\n"), vec![("M", "\"/\"")], "host_root", Level::Danger),
            (s("    volumes: [\"${M}:/m\"]\n"), vec![("M", "/ #x")], "host_root", Level::Danger),
            (s("    volumes: [\"${M}:/m\"]\n"), vec![("M", "${HOME}")], "host_path", Level::Danger),
            // R-4
            (s("    environment: [\"${E:-KOMODO_INIT_ADMIN_PASSWORD}\"]\n"), vec![], "installer_env", Level::Danger),
            (s("    environment: { PERIPHERY_PRIVATE_KEY: }\n"), vec![], "installer_env", Level::Danger),
            ("services:\n  app:\n    image: app\n    secrets: [s]\nsecrets:\n  s: { environment: \"${N:-KOMODO_JWT_SECRET}\" }\n".into(), vec![], "installer_env", Level::Danger),
            ("services:\n  app:\n    image: app\n    build: { context: ., secrets: [s] }\nsecrets:\n  s: { environment: KOMODO_JWT_SECRET }\n".into(), vec![], "installer_env", Level::Danger),
            (s("    build: { context: ., args: { KOMODO_WEBHOOK_SECRET: null } }\n"), vec![], "installer_env", Level::Danger),
            // R-5
            (s("    volumes: [\"./:/stack\", \"./x:/x\"]\n"), vec![], "nested_bind", Level::Warn),
            (s("    volumes: [\"${APP_DATA_DIR}:/all\", \"${APP_DATA_DIR}/x/../y:/y\"]\n"), vec![], "nested_bind", Level::Warn),
            ("services:\n  a:\n    image: app\n    volumes: [\"${APP_DATA_DIR}:/all\"]\n  b:\n    image: app\n    volumes: [\"k:/k\"]\nvolumes:\n  k: { driver_opts: { type: none, o: bind, device: \"${APP_DATA_DIR}/k\" } }\n".into(), vec![], "nested_bind", Level::Warn),
            // R-6
            ("services:\n  app:\n    image: \"docker.io/library/caddy:2\"\n    build: .\n".into(), vec![], "build", Level::Danger),
            ("services:\n  app:\n    build: { context: ., tags: [\"ghcr.io/moghtech/komodo-periphery:2\"] }\n".into(), vec![], "build", Level::Danger),
            ("services:\n  app:\n    image: \"${I:-postgres:16}\"\n    build: .\n".into(), vec![], "build", Level::Danger),
            ("services:\n  app:\n    image: nextcloud\n    build: .\n".into(), vec![], "build", Level::Warn),
            // R-13
            (s("    build: { context: \"./x://../..\" }\n"), vec![], "host_system_path", Level::Danger),
            (s("    build: { context: ., additional_contexts: { o: \"oci-layout:///etc\" } }\n"), vec![], "host_system_path", Level::Danger),
            // M-1, M-3, L-3, L-4
            (s("    network_mode: host\n"), vec![], "host_network", Level::Danger),
            ("services:\n  db:\n    image: app\n    profiles: [never]\n  app:\n    image: app\n    pid: \"container:app-db-1\"\n".into(), vec![], "shared_namespace", Level::Warn),
            (s("    logging: { driver: gelf, options: { gelf-address: \"udp://127.0.0.1:1\" } }\n"), vec![], "log_driver", Level::Warn),
            (s("    container_name: gate-alpha\n"), vec![], "container_name", Level::Danger),
            (s("    labels: [\"cloudos.kind=gate\"]\n"), vec![], "platform_label", Level::Danger),
            ("services:\n  app:\n    image: app\n    networks: [n]\nnetworks:\n  n: { driver_opts: { com.docker.network.bridge.gateway_mode_ipv4: nat-unprotected } }\n".into(), vec![], "network_setting", Level::Warn),
        ];
        assert_eq!(cases.len(), 37);
        for (y, env, code, level) in cases {
            let items = scan_yaml(&y, &env);
            assert!(items.iter().any(|i| i.code == code && i.level == level), "{y}\n{env:?}: want {code} {level:?}, got {items:?}");
        }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // The hand-over read as YAML, and what one text may cost the core.

    /// A line break the YAML reader folds (NEL, U+2028, U+2029) is written as an escape, so the text read as YAML — as
    /// Compose reads it — is the judged value: `…/a<NEL>` is mounted as `…/a<NEL>`, a directory the gate looked at (no
    /// nesting with `…/a /x`), and a link `l ` is not what `l<NEL>` names.
    #[test]
    fn r3_1_a_line_break_the_yaml_reader_folds_is_escaped_so_compose_mounts_what_was_judged() {
        let y = "services:\n  app:\n    image: app\n    restart: unless-stopped\n    volumes: [\"${APP_DATA_DIR}/a\\N:/a\", \"${APP_DATA_DIR}/a /x:/x\"]\n";
        let v = sent(y, &[]);
        assert_eq!(v["services"]["app"]["volumes"][0], "/srv/apps/app/a\u{85}:/a", "read as YAML: the NEL itself, not a folded blank");
        let pairs = [("APP_DATA_DIR".to_string(), "/srv/apps/app".to_string())];
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let c = canonical(&serde_yaml_ng::from_str(y).unwrap(), &Ctx::new("app", Path::new("/srv/apps"), &f));
        let text = handover_text(&c.value);
        assert!(!text.contains('\u{85}') && text.contains("\\u0085"), "{text}");
        // what was judged is what is mounted: two sibling directories, nothing nested; the folded spelling is nested, and judged so
        assert_eq!(blocking_of(y, &[]), Vec::<String>::new());
        assert_eq!(blocking_of(&y.replace("\\N", " "), &[]), vec!["nested_bind:/srv/apps/app/a /x"]);
        // U+2028 and U+2029 with blanks around them: read back exactly
        for s in ["/srv/apps/app/a \u{2028} b", "x \u{2029}\ty", "\u{85} \u{85}"] {
            let v = json!({ "v": s });
            assert_eq!(handover_read(&handover_checked(&v).unwrap()), Some(v.clone()), "{s:?}");
        }
        // (b) a link with a trailing blank: Compose mounts `l<NEL>`, as judged, not `l `
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::os::unix::fs::symlink("/", root.join("app/l ")).unwrap();
        let pairs = [("APP_DATA_DIR".to_string(), root.join("app").to_str().unwrap().to_string())];
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let ctx = Ctx::new("app", &root, &f);
        let c = canonical(&serde_yaml_ng::from_str("services:\n  app:\n    image: app\n    volumes: [\"${APP_DATA_DIR}/l\\N:/host\"]\n").unwrap(), &ctx);
        assert_eq!(handover_read(&handover_checked(&c.value).unwrap()).unwrap()["services"]["app"]["volumes"][0], format!("{}/l\u{85}:/host", root.join("app").display()));
    }

    /// Every character: in the text sent, no character outside printable ASCII in the BMP is raw (C0 controls are
    /// serde_json's escapes, DEL, the C1 controls, NEL, NBSP, LS, PS, BOM, U+FFFE and the rest are `\uXXXX`); characters
    /// above the BMP stay raw (go-yaml refuses surrogate escapes; its reader takes them, none is a YAML break or blank). Read
    /// as YAML and as JSON, every one comes back as it was — in a key as in a value.
    #[test]
    fn r3_1_every_character_reaches_compose_as_judged_in_keys_and_values() {
        let mut chars: Vec<char> = (0u32..=0x24f).chain([0x2028, 0x2029, 0x200b, 0x3000, 0xfeff, 0xfffd, 0xfffe, 0xffff, 0xe000, 0xd7ff, 0x4e2d]).filter_map(char::from_u32).collect();
        chars.extend(['\u{10000}', '\u{1f600}', '\u{10ffff}', '\u{e0001}']);
        for c in chars {
            let v = json!({ format!("k{c}k"): format!("a{c}b"), "list": [format!("{c}"), format!(" {c} ")] });
            let text = handover_checked(&v).unwrap_or_else(|e| panic!("U+{:04X}: {e}", c as u32));
            assert!(text.chars().all(|x| x == '\n' || (' '..='~').contains(&x) || x > '\u{ffff}'), "U+{:04X} is raw in {text:?}", c as u32);
            assert_eq!(handover_read(&text).as_ref(), Some(&v), "U+{:04X} as YAML", c as u32);
            assert_eq!(handover_value(&text).as_ref(), Some(&v), "U+{:04X} as JSON", c as u32);
        }
    }

    /// The rest of the class: where a YAML reader and a JSON reader could part on text serde_json writes — numbers at the
    /// edges, strings and keys YAML would type or treat specially if they were plain (`<<`, `=`, the empty key, `yes`, `~`,
    /// `-0`, `0755`, …: double-quoted they are strings), escapes, nested arrays, a long line, a document of a few megabytes
    /// that starts with `{` — read back alike. A key longer than YAML's 1024 characters is refused, not sent.
    #[test]
    fn r3_1_json_and_yaml_read_the_hand_over_alike() {
        let specials = ["<<", "=", "", "yes", "no", "on", "~", "null", "true", "1", "-0", "0755", "1_000", "0x1F", "1e400", ".inf", ".nan", "-", "?", ":", "#x", "&a", "*a", "!t", "%p", "@x", "`x", "{", "}", "[", "]", ",", "a: b", "a #b", "- x", "  lead", "trail  ", "\\", "\"", "/", "\t", "\\u0041", "$", "$$", "${A}"];
        let mut keyed = Map::new();
        for s in specials { keyed.insert(s.to_string(), json!(s)); }
        let numbers = json!([0, -1, i64::MIN, i64::MAX, u64::MAX, 1.0, -0.0, 0.1, 1e-7, 1e300, 1.7976931348623157e308, 5e-324, 123456789012345680000.0]);
        let v = json!({ "keys": keyed, "numbers": numbers, "flags": [true, false, null], "empty": [{}, []], "nested": [[1, [2]], [[]]] });
        let text = handover_checked(&v).unwrap();
        assert!(!text.contains("[["), "{text}");
        assert_eq!(handover_read(&text).as_ref(), Some(&v));
        assert_eq!(handover_value(&text).as_ref(), Some(&v));
        // a long line and a long document
        let long = json!({ "s": "é".repeat(STRING_MAX / 2) });
        assert_eq!(handover_read(&handover_checked(&long).unwrap()).as_ref(), Some(&long));
        let big: Map<String, Value> = (0..9000).map(|i| (format!("key{i}"), json!("v".repeat(300)))).collect();
        let big = Value::Object(big);
        let t0 = std::time::Instant::now();
        let text = handover_checked(&big).unwrap();
        assert!(text.len() > 2_000_000 && text.starts_with('{'));
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "{:?}", t0.elapsed());
        // a key YAML will not read as a key: refused before anything is sent
        let e = handover_checked(&json!({ "services": { "app": { "labels": { "k".repeat(1100): "v" } } } })).unwrap_err();
        assert!(e.contains("cannot be read as YAML"), "{e}");
    }

    /// Child half of the regression test: the core's readings of a deeply nested default on a 2 MiB thread (tokio's worker
    /// stack). Run by the parent in a process of its own, so that an overflow fails the parent, not the test binary.
    #[test]
    #[ignore]
    fn r3_2_child_deep_reading() {
        let Ok(depth) = std::env::var("CLOUDD_R3_DEPTH") else { return };
        let depth: usize = depth.parse().unwrap();
        let text = format!("{}x{}", "${A:-".repeat(depth), "}".repeat(depth));
        let h = std::thread::Builder::new().stack_size(2 << 20).spawn(move || {
            let look = |_: &str| -> Result<Option<String>, Doubt> { Ok(None) };
            let deep = substitute(&text, &look, &mut vec![]).unwrap_err();
            assert!(deep.contains("deeper than 16"), "{deep}");
            assert!(env_resolve(&[("V".into(), text.clone())])[0].1.is_err());
            let none = |_: &str| -> Option<String> { None };
            let c = canonical(&json!({ "services": { "app": { "image": "x", "labels": { "v": text.clone() } } } }), &Ctx::new("app", Path::new("/srv/apps"), &none));
            assert_eq!((c.value["services"]["app"]["labels"]["v"].as_str(), c.items.len()), (Some(""), 1));
            interpolation_refs(&text);
            read_compose(&format!("x: \"{text}\"\n")).unwrap();
        }).unwrap();
        h.join().unwrap();
    }

    /// A crash case turned round: a default nested 6,000 deep (36 KB of text) is refused at depth 16 by every reading of the
    /// core — the substitution, the stack values, the compose, the keys — on a 2 MiB stack, in a process of its own; 16 deep
    /// is still read.
    #[test]
    fn r3_2_a_deeply_nested_default_is_refused_not_followed_into_the_stack() {
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new(&exe).args(["--exact", "hostaccess::tests::r3_2_child_deep_reading", "--ignored", "--test-threads", "1"]).env("CLOUDD_R3_DEPTH", "6000").output().unwrap();
        assert!(out.status.success(), "the child died: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr).lines().rev().take(5).collect::<Vec<_>>().join("\n"));
        let look = |_: &str| -> Result<Option<String>, Doubt> { Ok(None) };
        let at = |d: usize| substitute(&format!("{}x{}", "${A:-".repeat(d), "}".repeat(d)), &look, &mut vec![]);
        assert_eq!(at(NESTING_MAX).as_deref(), Ok("x"));
        assert!(at(NESTING_MAX + 1).is_err());
    }

    /// The other half: a long line of operators is read in one pass (it took the square of its length): 100,000
    /// `${A:-x}` in well under the bound, and twice as many in about twice the time.
    #[test]
    fn r3_2_a_long_line_of_operators_is_read_in_linear_time() {
        let look = |_: &str| -> Result<Option<String>, Doubt> { Ok(None) };
        let time = |n: usize| { let s = "${A:-x}".repeat(n); let t = std::time::Instant::now(); let out = substitute(&s, &look, &mut vec![]).unwrap(); assert_eq!(out.len(), n); t.elapsed() };
        let (a, b) = (time(50_000), time(100_000));
        println!("R3-2 flat: 50,000 operators {a:?}, 100,000 {b:?}");
        assert!(b < std::time::Duration::from_secs(5), "{b:?}");
        // the same through a stack value and the compose
        let v = "${A:-x}".repeat(9_000);
        assert_eq!(env_resolve(&[("V".into(), v.clone())])[0].1.as_ref().map(String::len), Ok(9_000));
        let none = |_: &str| -> Option<String> { None };
        let c = canonical(&json!({ "x-a": "${A:-x}".repeat(30_000) }), &Ctx::new("app", Path::new("/srv/apps"), &none));
        assert_eq!(c.value["x-a"].as_str().map(str::len), Some(30_000));
    }

    /// What the core reads at all: a text over 1 MB, a string over 256 KB, a key written twice, nesting past the YAML
    /// reader's depth, and alias and merge bombs — refused, quickly, before they are built (the budget is spent while the
    /// reader expands aliases).
    #[test]
    fn r3_2_the_reader_refuses_what_it_will_not_read_before_building_it() {
        let quick = |what: &str, text: &str, want: &str| {
            let t = std::time::Instant::now();
            let e = read_compose(text).unwrap_err();
            assert!(e.contains(want), "{what}: {e}");
            assert!(t.elapsed() < std::time::Duration::from_secs(3), "{what}: {:?}", t.elapsed());
        };
        quick("a long text", &format!("x: \"{}\"\n", "a".repeat(TEXT_MAX)), "longer than 1024 KB");
        quick("a long string", &format!("x: \"{}\"\n", "a".repeat(STRING_MAX + 1)), "string longer than 256 KB");
        quick("a key written twice", "services: {}\nx: 1\nservices: {}\n", "twice in one mapping");
        quick("too deep", &format!("{}x{}", "[".repeat(300), "]".repeat(300)), "not YAML");
        // a billion laughs: nine levels of ten aliases each
        let mut laughs = String::from("l0: &l0 [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..9 { laughs.push_str(&format!("l{i}: &l{i} [{}]\n", vec![format!("*l{}", i - 1); 10].join(", "))); }
        quick("a billion laughs", &laughs, "more than 10000 nodes");
        // a wide one: a list of 5,000 aliased 100 times
        quick("a wide alias", &format!("a: &a [{}]\nb: [{}]\n", vec!["y"; 5000].join(", "), vec!["*a"; 100].join(", ")), "more than 10000 nodes");
        // a long string aliased: few nodes, many bytes
        quick("a heavy alias", &format!("s: &s \"{}\"\nt: [{}]\n", "a".repeat(200 << 10), vec!["*s"; 25].join(", ")), "longer than 4 MB");
        // merge keys over aliases, level upon level
        let mut merges = String::from("m0: &m0 {a: 1, b: 1, c: 1, d: 1, e: 1, f: 1, g: 1, h: 1, i: 1, j: 1}\n");
        for i in 1..8 { let p = i - 1; merges.push_str(&format!("m{i}: &m{i} {{<<: *m{p}, {}}}\n", (0..9).map(|k| format!("k{k}: *m{p}")).collect::<Vec<_>>().join(", "))); }
        quick("a merge bomb", &merges, "more than 10000 nodes");
        // within the limits, a compose is read as before
        assert_eq!(read_compose("services:\n  app: { image: x }\n").unwrap(), json!({ "services": { "app": { "image": "x" } } }));
    }

    /// In the resolved value: a string over the limit is not read (the compose is refused), a reference that would grow a
    /// string past it is `unknown`, and the strings together past `STRINGS_TOTAL_MAX` refuse the compose; a stack value is
    /// held to `ENV_VALUE_MAX` as written and once filled in.
    #[test]
    fn r3_2_the_resolved_value_stays_within_the_limits() {
        let big = "b".repeat(60 << 10);
        let pairs = [("BIG".to_string(), big.clone())];
        let env = env_lookup(&pairs);
        let f = move |k: &str| env.get(k).cloned();
        let ctx = Ctx::new("app", Path::new("/srv/apps"), &f);
        let c = canonical(&json!({ "x-a": "a".repeat(STRING_MAX + 1) }), &ctx);
        assert!(c.refusals.iter().any(|(at, why)| at == "x-a" && why.contains("longer than 256 KB")), "{:?}", c.refusals);
        let c = canonical(&json!({ "services": { "app": { "image": "x", "labels": { "v": "${BIG}".repeat(5) } } } }), &ctx);
        assert_eq!(c.value["services"]["app"]["labels"]["v"], "");
        assert_eq!(c.items.iter().map(|i| i.code.as_str()).collect::<Vec<_>>(), vec!["unknown"]);
        let many: Map<String, Value> = (0..25).map(|i| (format!("x-{i}"), json!("${BIG}${BIG}${BIG}"))).collect();
        let c = canonical(&Value::Object(many), &ctx);
        assert!(c.refusals.iter().any(|(_, why)| why.contains("longer than 4 MB")), "{:?}", c.refusals);
        assert!(env_resolve(&[("V".into(), "v".repeat(ENV_VALUE_MAX + 1))])[0].1.is_err());
        let grown = env_resolve(&[("A".into(), "a".repeat(40 << 10)), ("B".into(), "${A}${A}".into())]);
        assert!(grown[0].1.is_ok() && grown[1].1.as_ref().is_err_and(|e| e.contains("longer than 64 KB")));
    }

    /// Sharing the process namespace with a container of an app that reads Docker reaches that app's view of the broker
    /// through `/proc/<pid>/root` — danger; any other container outside the app stays warn.
    #[test]
    fn r3_n3_the_process_namespace_of_an_app_that_reads_docker_is_danger() {
        let none = |_: &str| -> Option<String> { None };
        let mut ctx = Ctx::new("app", Path::new("/srv/apps"), &none);
        ctx.docker_readers = vec!["dozzle".into()];
        let level = |body: &str| scan(&serde_yaml_ng::from_str(&svc(body)).unwrap(), &ctx).iter().map(|i| (i.key.clone(), i.level)).collect::<Vec<_>>();
        assert_eq!(level("    pid: \"container:dozzle-app-1\"\n"), vec![("shared_namespace:pid=container:dozzle-app-1".into(), Level::Danger)]);
        assert_eq!(level("    pid: \"container:dozzle_app_1\"\n"), vec![("shared_namespace:pid=container:dozzle_app_1".into(), Level::Danger)]);
        assert_eq!(level("    network_mode: \"container:dozzle-app-1\"\n"), vec![("shared_namespace:network_mode=container:dozzle-app-1".into(), Level::Warn)]);
        assert_eq!(level("    pid: \"container:plex-app-1\"\n"), vec![("shared_namespace:pid=container:plex-app-1".into(), Level::Warn)]);
    }

    /// Ways around the check re-tried with neighbouring spellings against the resolved hand-over — 28 variants; they hold.
    #[test]
    fn the_second_pass_findings_and_their_neighbours_stay_closed() {
        let vol = |opts: &str| format!("services:\n  app:\n    image: app\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver_opts: {opts}\n");
        let s = |b: &str| format!("services:\n  app:\n    image: app\n{b}");
        let cases: Vec<(String, Vec<(&str, &str)>, &str, Level)> = vec![
            (vol("{ type: tmpfs, o: bind, device: / }"), vec![], "host_root", Level::Danger),
            (vol("{ type: TMPFS, o: \"rbind,rw\", device: /var/run }"), vec![], "host_system_path", Level::Danger),
            (vol("{ type: nfs, o: bind, device: / }"), vec![], "host_root", Level::Danger),
            (vol("{ type: tmpfs, o: \" BIND \", device: / }"), vec![], "host_root", Level::Danger),
            (vol("{ type: cifs, o: \"rbind,ro\", device: \"${D}\" }"), vec![("D", "/etc")], "host_system_path", Level::Danger),
            (vol("{ type: tmpfs, o: \"size=1m,remount\" }"), vec![], "host_system_path", Level::Danger),
            (vol("{ type: tmpfs, o: \"bind,size=1m\", device: /srv/apps/app/x }"), vec![], "host_system_path", Level::Danger),
            (vol("{ type: tmpfs, o: \"mode=1777\", extra: 1 }"), vec![], "host_system_path", Level::Danger),
            (vol("{ type: none, o: bind, device: \".\" }"), vec![], "host_system_path", Level::Danger),
            (vol("{ type: sysfs, device: sysfs }"), vec![], "host_system_path", Level::Danger),
            (s("    volumes: [\"${SSL_CERT_DIR}/../../../..:/host\"]\n"), vec![], "installer_env", Level::Danger),
            (s("    volumes: [\"${_}/..:/host\"]\n"), vec![], "installer_env", Level::Danger),
            (s("    volumes: [\".:/s\"]\n"), vec![], "host_system_path", Level::Danger),
            (s("    volumes: [\"./x/..:/s\"]\n"), vec![], "host_system_path", Level::Danger),
            (s("    volumes: [{ type: bind, source: ./., target: /s }]\n"), vec![], "host_system_path", Level::Danger),
            (s("    env_file: [{ path: ./leak.env, required: false }]\n"), vec![], "foreign_file", Level::Danger),
            (s("    label_file: ./l\n"), vec![], "foreign_file", Level::Danger),
            (s("    environment: [\"${E:-KOMODO_INIT_ADMIN_PASSWORD}\"]\n"), vec![], "installer_env", Level::Danger),
            (s("    post_start: [{ command: id, environment: [KOMODO_JWT_SECRET] }]\n"), vec![], "installer_env", Level::Danger),
            (s("    volumes_from: [\"container:dozzle-app-1\"]\n"), vec![], "foreign_volume", Level::Danger),
            (s("    ipc: \"container:komodo-core-1\"\n"), vec![], "shared_namespace", Level::Danger),
            (s("    network_mode: \"container:cloudos-edge\"\n"), vec![], "shared_namespace", Level::Danger),
            (s("    build: { context: \"github.com/../../..\" }\n"), vec![], "host_system_path", Level::Danger),
            (s("    build: { context: \"git@x/../../..\" }\n"), vec![], "host_system_path", Level::Danger),
            (s("    build: .\n"), vec![], "build", Level::Warn),
            (s("    volumes: [\"$ſ/:/host\"]\n"), vec![], "host_root", Level::Danger),
            (s("    volumes: [\"${APP_DATA_DIR:-{{}}/../../..:/host}\"]\n"), vec![], "host_path", Level::Danger),
            (s("    volumes: [\"/var/lib/cloudos/dockerview/app:/run/cloudos-docker:ro\"]\n    environment: [\"DOCKER_HOST=unix:///run/cloudos-docker/docker.sock\"]\n"), vec![], "host_system_path", Level::Danger),
        ];
        assert_eq!(cases.len(), 28);
        for (y, env, code, level) in cases {
            let items = scan_yaml(&y, &env);
            assert!(items.iter().any(|i| i.code == code && i.level == level), "{y}\n{env:?}: want {code} {level:?}, got {items:?}");
        }
    }

    /// A bind source longer than the kernel takes is an `unknown` item at once
    /// — 8,000 components, and a 256 KiB one aliased fifteen times, which the reading limits admit — instead of a walk that
    /// cost the square of its components (1.25 s for 8,000 before, minutes for the aliased one).
    #[test]
    fn r4_1_a_path_longer_than_the_kernel_takes_is_refused_without_walking_it() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        std::fs::create_dir_all(root.join("app")).unwrap();
        let data = root.join("app").to_str().unwrap().to_string();
        let env = env_lookup(&[("APP_DATA_DIR".to_string(), data.clone())]);
        let f = move |k: &str| env.get(k).cloned();
        let real = |p: &Path| crate::hostaccess_svc::real_path(p);
        let mut ctx = Ctx::new("app", &root, &f);
        ctx.realpath = Some(&real);
        let t = std::time::Instant::now();
        let v = read_compose(&format!("services:\n  app:\n    image: x\n    volumes: [\"${{APP_DATA_DIR}}{}:/t\"]\n", "/a".repeat(8000))).unwrap();
        let items = scan(&v, &ctx);
        assert_eq!(items.iter().map(|i| (i.code.as_str(), i.level)).collect::<Vec<_>>(), vec![("unknown", Level::Danger)]);
        assert!(items[0].detail.as_deref().unwrap().starts_with(&format!("the path is longer than 4096 bytes or 256 parts — the kernel and Docker do not accept such paths: {data}/a/a")), "{:?}", items[0].detail);
        let eight = t.elapsed();
        let entry = format!("${{APP_DATA_DIR}}{}:/t", "/a".repeat(131_000));
        let y = format!("x-v: &v \"{entry}\"\nservices:\n  app:\n    image: x\n    volumes: [{}]\n", vec!["*v"; 15].join(", "));
        let t = std::time::Instant::now();
        let items = scan(&read_compose(&y).unwrap(), &ctx);
        let aliased = t.elapsed();
        println!("R4-1: 8,000 components {eight:?}; 131,000 components aliased 15 times {aliased:?} (read and scanned)");
        assert_eq!(keys(&items).len(), 1, "one item for the fifteen");
        assert_eq!(items[0].code, "unknown");
        assert!(eight < std::time::Duration::from_millis(500) && aliased < std::time::Duration::from_secs(3), "{eight:?} {aliased:?}");
    }

    /// The limits themselves and every path the scanner walks: 256 components and 4,096 bytes pass, one more does not — a
    /// bind source, a device, a build context, an env file, a volume's device; and where a link inside the data directory
    /// leads, when that is longer (the path as written is short).
    #[test]
    fn r4_1_every_path_the_scanner_walks_is_held_to_the_kernels_limits() {
        let long = |y: &str| scan_yaml(y, &[]).iter().filter(|i| i.code == "unknown").count();
        let vol = |src: &str| svc(&format!("    volumes: [\"{src}:/t\"]\n"));
        // /srv/apps/app is three components
        assert_eq!(long(&vol(&format!("/srv/apps/app{}", "/a".repeat(253)))), 0);
        assert_eq!(long(&vol(&format!("/srv/apps/app{}", "/a".repeat(254)))), 1);
        assert_eq!(long(&vol(&format!("./{}", "a/".repeat(255)))), 0, "`./` is a component");
        assert_eq!(long(&vol(&format!("./{}", "a/".repeat(256)))), 1);
        let bytes = |n: usize| format!("/srv/apps/app/{}", "x".repeat(n - "/srv/apps/app/".len()));
        assert_eq!(long(&vol(&bytes(PATH_MAX))), 0);
        assert_eq!(long(&vol(&bytes(PATH_MAX + 1))), 1);
        let deep = "a/".repeat(300);
        for (what, y) in [
            ("long syntax", svc(&format!("    volumes: [{{ type: bind, source: /srv/apps/app/{deep}, target: /t }}]\n"))),
            ("device", svc(&format!("    devices: [\"/dev/{deep}x:/dev/x\"]\n"))),
            ("build context", format!("services:\n  app:\n    image: x\n    build: {{ context: ./{deep} }}\n")),
            ("env file", svc(&format!("    env_file: [./{deep}x.env]\n"))),
            ("volume device", format!("services:\n  app:\n    image: x\n    volumes: [\"k:/k\"]\nvolumes:\n  k:\n    driver_opts: {{ type: none, o: bind, device: /srv/apps/app/{deep} }}\n")),
        ] {
            let items = scan_yaml(&y, &[]);
            assert!(items.iter().any(|i| i.code == "unknown" && i.level == Level::Danger && i.detail.as_deref().is_some_and(|d| d.starts_with("the path is longer"))), "{what}: {items:?}");
        }
        // a link in the data directory to a directory 300 deep: the bind is short as written, where it leads is not
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        let far = d.path().join("far").join("d/".repeat(300));
        std::fs::create_dir_all(&far).unwrap();
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::os::unix::fs::symlink(&far, root.join("app/link")).unwrap();
        let env = env_lookup(&[("APP_DATA_DIR".to_string(), root.join("app").to_str().unwrap().to_string())]);
        let f = move |k: &str| env.get(k).cloned();
        let real = |p: &Path| crate::hostaccess_svc::real_path(p);
        let mut ctx = Ctx::new("app", &root, &f);
        ctx.realpath = Some(&real);
        let items = scan(&serde_yaml_ng::from_str(&svc("    volumes: [\"${APP_DATA_DIR}/link:/t\"]\n")).unwrap(), &ctx);
        assert_eq!(items.iter().map(|i| (i.code.as_str(), i.level)).collect::<Vec<_>>(), vec![("unknown", Level::Danger)], "{items:?}");
        assert!(items[0].detail.as_deref().unwrap().contains(&format!("{}/far/d/d/", d.path().canonicalize().unwrap().display())), "{:?}", items[0].detail);
    }

    /// Many paths: 5,000 binds of 200 components each, half of them below another (the nested-bind check against each
    /// other), with links resolved on this host — and the owner's acceptance of all of them looked up — in linear time.
    #[test]
    fn r4_1_many_long_binds_are_judged_in_linear_time() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("apps");
        std::fs::create_dir_all(root.join("app")).unwrap();
        let data = root.join("app").to_str().unwrap().to_string();
        let env = env_lookup(&[("APP_DATA_DIR".to_string(), data.clone())]);
        let f = move |k: &str| env.get(k).cloned();
        let real = |p: &Path| crate::hostaccess_svc::real_path(p);
        let mut ctx = Ctx::new("app", &root, &f);
        ctx.realpath = Some(&real);
        let time = |n: usize| {
            let binds: Vec<Value> = (0..n / 2).flat_map(|i| { let p = format!("${{APP_DATA_DIR}}/{i}{}", "/a".repeat(99)); [json!(format!("{p}:/p{i}")), json!(format!("{p}{}:/q{i}", "/b".repeat(100)))] }).collect();
            let v = json!({ "services": { "app": { "image": "x", "volumes": binds } } });
            let t = std::time::Instant::now();
            let items = scan(&v, &ctx);
            assert_eq!(items.len(), n / 2, "every inner one is nested");
            assert!(items.iter().all(|i| i.code == "nested_bind"));
            let accepted: Vec<String> = items.iter().map(|i| i.key.clone()).collect();
            assert!(blocking(&items, &accepted).is_empty());
            t.elapsed()
        };
        let (a, b) = (time(2_500), time(5_000));
        println!("R4-1: 2,500 binds of 100–200 components {a:?}, 5,000 {b:?} (x{:.1})", b.as_secs_f64() / a.as_secs_f64());
        assert!(b < std::time::Duration::from_secs(10), "{b:?}");
        assert!(b.as_secs_f64() < 3.0 * a.as_secs_f64(), "{a:?} → {b:?}: worse than linear");
    }
}
