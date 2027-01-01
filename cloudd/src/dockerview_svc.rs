//! The Docker view in the core: an app that reads Docker gets its own socket from the core's broker (`dockerview.rs`) instead
//! of the shared read-only proxy of the Store (`bootstrap/docker-proxy`). That proxy knew neither who asks nor what may be
//! seen, and handed the environment and the files of every container on the host to any app attached to its network.
//!
//! * The catalog is not regenerated. The importer still marks such a service with `DOCKER_HOST=tcp://cloudos-docker-ro:2375`
//!   and the external network `cloudos-docker-ro-net`; the core rewrites that marker in the one place where the compose for
//!   the installer is made (`Service::compose_text_with`, see `rewrite_legacy_docker`): a read-only bind of the app's own
//!   view directory at `/run/cloudos-docker` and `DOCKER_HOST=unix:///run/cloudos-docker/docker.sock`. The owner sees the
//!   rewritten compose, the host-access gate judges it (the bind of exactly that directory is `docker_read`).
//! * The sockets live at `<state_dir>/dockerview/<app>/docker.sock`. The directory is mounted, not the socket, and it
//!   survives a reboot; the socket inside is made anew by the running core.
//! * The serving core (`cloudd serve`) owns the sockets: a socket lives as long as the process that listens on it. A CLI
//!   command changes what is stored (an install, a removal, a scope) and the serving core follows within `SYNC_EVERY`.
//! * What an app sees (`Scope`, kv `app.dockerview.scope.<name>`): its own containers, those of the installed Store apps (the
//!   default), or every container. The broker tells containers apart by the compose project label and a Store app's project
//!   is its name, so a compose project of the platform itself never goes into the set and never becomes an app's name.
//! * Legacy: an app installed before this version keeps talking to the old proxy until its next deploy; every deploy
//!   records that it went through this path (kv `app.dockerview.deployed.<name>`).

use crate::dockerview::Allowed;
use crate::hostaccess::Item;
use crate::importer::DOCKER_RO_NET;
use crate::model::*;
use crate::service::Service;
use crate::store;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use utoipa::ToSchema;

/// Where the app's view directory is mounted inside its container.
pub const VIEW_MOUNT: &str = "/run/cloudos-docker";
/// What the app is told to use (`docker_access.endpoint`; typed by hand into apps like Uptime Kuma).
pub const VIEW_HOST: &str = "unix:///run/cloudos-docker/docker.sock";
/// Any `DOCKER_HOST` that points into the mounted view directory.
const VIEW_PREFIX: &str = "unix:///run/cloudos-docker/";
/// Compose projects of the platform itself (`bootstrap/install.sh`). Never an app's name, never in what an app may see.
pub const PLATFORM_PROJECTS: &[&str] = &["komodo", "cloudos-edge", "cloudos-coder", "cloudos-docker-proxy"];
/// How often the serving core brings its views in line with what is stored.
const SYNC_EVERY: Duration = Duration::from_secs(30);
/// A Docker that does not answer the list call in this long leaves the last known host projects in place.
const DOCKER_WAIT: Duration = Duration::from_secs(5);
/// A stack the installer deployed lives in its agent's stacks directory (the rule of `updates.rs` `components()`).
const INSTALLER_STACKS: &str = "/periphery/stacks/";
const PROJECT_LABEL: &str = "com.docker.compose.project";
const WORKING_DIR_LABEL: &str = "com.docker.compose.project.working_dir";

fn scope_key(name: &str) -> String { format!("app.dockerview.scope.{name}") }
fn deployed_key(name: &str) -> String { format!("app.dockerview.deployed.{name}") }

/// What an app that reads Docker may see (contract: `own` | `apps` | `all`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = DockerScope)]
pub enum Scope {
    /// Only its own containers (its compose project).
    Own,
    /// The containers of the installed Store apps of type `app`.
    #[default]
    Apps,
    /// Every container on the host (still without secrets).
    All,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Self> {
        match s { "own" => Some(Self::Own), "apps" => Some(Self::Apps), "all" => Some(Self::All), _ => None }
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::Own => "own", Self::Apps => "apps", Self::All => "all" }
    }
    /// The owner's words for it.
    pub fn words(self) -> &'static str {
        match self { Self::Own => t!("only its own containers"), Self::Apps => t!("the containers of Store apps"), Self::All => t!("every container on the server") }
    }
}

/// How the app reaches Docker: through the core's view, or with the raw socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = DockerMode)]
pub enum Mode {
    Read,
    Full,
}

/// `AppView.docker_access`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DockerAccess {
    pub mode: Mode,
    /// For `full` always `all`: the raw socket sees everything.
    pub scope: Scope,
    /// The running stack still talks to the old shared proxy: deployed before this version and not since.
    pub legacy_proxy: bool,
    /// For `read`: the address the app uses (`unix:///run/cloudos-docker/docker.sock`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

// ---------------------------------------------------------------------------------------------------------------------
// The rewrite of the importer's marker

/// Whether a top-level network definition is the old proxy's network: its real name is `cloudos-docker-ro-net`.
fn legacy_net(key: &str, def: &Value) -> bool {
    match def {
        Value::Object(o) => {
            let name = o.get("name").and_then(Value::as_str).or_else(|| o.get("external").and_then(|e| e.get("name")).and_then(Value::as_str));
            let external = o.get("external").is_some_and(|e| e.as_bool() != Some(false) && !e.is_null());
            name == Some(DOCKER_RO_NET) || (name.is_none() && external && key == DOCKER_RO_NET)
        }
        _ => false,
    }
}

/// Every `DOCKER_HOST` a service sets (list and mapping forms of `environment`).
fn docker_hosts(s: &Map<String, Value>) -> Vec<String> {
    match s.get("environment") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).filter_map(|e| e.strip_prefix("DOCKER_HOST=")).map(String::from).collect(),
        Some(Value::Object(o)) => o.get("DOCKER_HOST").and_then(Value::as_str).map(String::from).into_iter().collect(),
        _ => vec![],
    }
}

/// The networks a service is attached to by key (list and mapping forms).
fn service_networks(s: &Map<String, Value>) -> Vec<String> {
    match s.get("networks") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        Some(Value::Object(o)) => o.keys().cloned().collect(),
        _ => vec![],
    }
}

/// A short volume entry split at its colons, `${VAR:-default}` kept whole.
fn split_mount(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let (mut parts, mut start, mut depth, mut i) = (Vec::new(), 0, 0usize, 0);
    while i < b.len() {
        if b[i] == b'$' && b.get(i + 1) == Some(&b'{') { depth += 1; i += 2; continue; }
        if b[i] == b'}' && depth > 0 { depth -= 1; } else if b[i] == b':' && depth == 0 { parts.push(&s[start..i]); start = i + 1; }
        i += 1;
    }
    parts.push(&s[start..]);
    parts
}

/// Whether a volume entry mounts something at the view's place in the container (or inside it): that place is the core's.
fn targets_view(v: &Value) -> bool {
    let target = match v {
        Value::String(s) => { let p = split_mount(s); if p.len() == 1 { p[0].to_string() } else { p[1].to_string() } }
        Value::Object(o) => o.get("target").and_then(Value::as_str).unwrap_or_default().to_string(),
        _ => return false,
    };
    let t = target.trim().trim_end_matches('/');
    t == VIEW_MOUNT || t.starts_with(&format!("{VIEW_MOUNT}/"))
}

/// Whether a service reads Docker the old way (the importer's marker, or the old proxy's network) or asks for the view by
/// its address without the bind.
fn reader(s: &Map<String, Value>, legacy_keys: &BTreeSet<String>) -> bool {
    docker_hosts(s).iter().any(|h| h.contains("cloudos-docker-ro") || h.starts_with(VIEW_PREFIX))
        || service_networks(s).iter().any(|k| legacy_keys.contains(k))
        || s.get("network_mode").and_then(Value::as_str) == Some(DOCKER_RO_NET)
}

/// Rewrite the importer's marker of an app that reads Docker (`DOCKER_HOST=tcp://cloudos-docker-ro:2375` and the network
/// `cloudos-docker-ro-net`) into the app's own view, on every service that carries it:
/// * the bind `<view_dir>:/run/cloudos-docker:ro` (read-only: connecting to a unix socket needs no writable mount, and the
///   app must not remove or replace the socket); whatever else the service mounted at that place goes;
/// * `DOCKER_HOST=unix:///run/cloudos-docker/docker.sock`, once (list and mapping forms);
/// * the old network off the service and off the top level. A service left with no network at all gets what the importer
///   gives by default (`appnet` with its alias) when the compose declares `appnet`, otherwise compose's default network.
///
/// A service that already names the view in `DOCKER_HOST` gets the bind as well, so rewriting twice changes nothing.
/// Other services are not touched. Returns whether anything changed.
pub fn rewrite_legacy_docker(compose: &mut Value, app: &str, view_dir: &Path) -> bool {
    let before = compose.clone();
    let Some(top) = compose.as_object_mut() else { return false };
    let nets = top.get("networks").and_then(Value::as_object);
    let legacy_keys: BTreeSet<String> = nets.map(|n| n.iter().filter(|(k, d)| legacy_net(k, d)).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
    let has_appnet = nets.is_some_and(|n| n.contains_key("appnet"));
    let bind = format!("{}:{VIEW_MOUNT}:ro", view_dir.display());
    if let Some(Value::Object(services)) = top.get_mut("services") {
        for (name, svc) in services.iter_mut() {
            let Some(s) = svc.as_object_mut() else { continue };
            if !reader(s, &legacy_keys) { continue }
            // networks: the old proxy's goes
            let mut dropped = false;
            if s.get("network_mode").and_then(Value::as_str) == Some(DOCKER_RO_NET) { s.remove("network_mode"); dropped = true; }
            let left = match s.get_mut("networks") {
                Some(Value::Array(a)) => { let n = a.len(); a.retain(|k| !k.as_str().is_some_and(|k| legacy_keys.contains(k))); dropped |= a.len() < n; !a.is_empty() }
                Some(Value::Object(o)) => { let n = o.len(); o.retain(|k, _| !legacy_keys.contains(k)); dropped |= o.len() < n; !o.is_empty() }
                Some(Value::Null) | None => false,
                Some(_) => true, // a shape compose refuses: left to compose and to the gate as it is
            };
            if dropped && !left && !s.contains_key("network_mode") {
                if has_appnet { s.insert("networks".into(), json!({ "appnet": { "aliases": [format!("{app}_{name}_1")] } })); } else { s.remove("networks"); }
            }
            // DOCKER_HOST: the view, once
            let want = format!("DOCKER_HOST={VIEW_HOST}");
            match s.get_mut("environment") {
                Some(Value::Array(a)) => {
                    let is_host = |e: &Value| e.as_str().is_some_and(|t| t == "DOCKER_HOST" || t.starts_with("DOCKER_HOST="));
                    match a.iter().position(is_host) {
                        Some(i) => {
                            a[i] = Value::String(want);
                            let mut k = 0;
                            a.retain(|e| { let keep = k == i || !is_host(e); k += 1; keep });
                        }
                        None => a.push(Value::String(want)),
                    }
                }
                Some(Value::Object(o)) => { o.insert("DOCKER_HOST".into(), json!(VIEW_HOST)); }
                Some(Value::Null) | None => { s.insert("environment".into(), json!({ "DOCKER_HOST": VIEW_HOST })); }
                Some(_) => {}
            }
            // the bind of the app's own view directory, once; nothing else at that place
            match s.get_mut("volumes") {
                Some(Value::Array(a)) => {
                    let mut seen = false;
                    a.retain(|v| if v.as_str() == Some(bind.as_str()) { let first = !seen; seen = true; first } else { !targets_view(v) });
                    if !seen { a.push(Value::String(bind.clone())); }
                }
                Some(Value::Null) | None => { s.insert("volumes".into(), json!([bind])); }
                Some(_) => {}
            }
        }
    }
    if !legacy_keys.is_empty() {
        if let Some(Value::Object(n)) = top.get_mut("networks") {
            n.retain(|k, _| !legacy_keys.contains(k));
            if n.is_empty() { top.remove("networks"); }
        }
    }
    *compose != before
}

/// Whether a (rewritten) compose reads Docker through the core's view: a service names the view in `DOCKER_HOST` or mounts
/// something at its place.
pub fn reads_docker(compose: &Value) -> bool {
    let Some(services) = compose.get("services").and_then(Value::as_object) else { return false };
    services.values().filter_map(Value::as_object).any(|s| docker_hosts(s).iter().any(|h| h.starts_with(VIEW_PREFIX)) || s.get("volumes").and_then(Value::as_array).is_some_and(|a| a.iter().any(targets_view)))
}

/// `reads_docker` of a compose text; a text that does not parse reads nothing (the gate refuses it before any deploy).
fn text_reads_docker(compose: &str) -> bool { crate::hostaccess::read_compose(compose).is_ok_and(|v| reads_docker(&v)) }

// ---------------------------------------------------------------------------------------------------------------------
// What an app may see

/// Compose projects on the host the installer did not deploy, from (project, working directory) of every container: the
/// platform's own (Komodo, the edge, Coder, the old proxy, an edge under an older project name) and anything else run by
/// hand. A container with a project and no working directory counts as well.
pub fn host_projects<'a>(containers: impl Iterator<Item = (Option<&'a str>, Option<&'a str>)>) -> BTreeSet<String> {
    containers.filter_map(|(p, wd)| p.filter(|p| !p.is_empty() && !wd.is_some_and(|w| w.contains(INSTALLER_STACKS))).map(String::from)).collect()
}

/// What the broker lets the app see for a scope: `own` — its project; `apps` — the projects of the installed Store apps of
/// type `app` and its own; `all` — everything. A reserved project (the platform's, or any the installer did not deploy) is
/// never in the set, even when it is the app's own name.
pub fn allowed_for(scope: Scope, app: &str, apps: &BTreeSet<String>, reserved: &BTreeSet<String>) -> Allowed {
    let keep = |n: &String| !reserved.contains(n);
    match scope {
        Scope::All => Allowed::All,
        Scope::Own => Allowed::Projects(std::iter::once(app.to_string()).filter(keep).collect()),
        Scope::Apps => Allowed::Projects(apps.iter().cloned().chain(std::iter::once(app.to_string())).filter(keep).collect()),
    }
}

/// The compose projects of the installed Store apps of type `app` (not `system`, not `external`).
fn app_projects(installed: &[AppState]) -> BTreeSet<String> {
    installed.iter().filter(|a| a.manifest.kind == AppKind::App).map(|a| a.stack_name()).collect()
}

/// The core's views and what it knows about them.
pub struct DockerViewState {
    pub views: crate::dockerview::DockerViews,
    base: PathBuf,
    /// This process serves the views (`cloudd serve`); a CLI process only changes what is stored.
    live: AtomicBool,
    /// The host's own compose projects as Docker listed them last.
    host_projects: std::sync::Mutex<BTreeSet<String>>,
    /// The last failure to open a view per app: told in the log once, not on every pass.
    told: std::sync::Mutex<HashMap<String, String>>,
}

impl DockerViewState {
    pub fn new(docker_socket: &Path, state_dir: &Path) -> Self {
        let base = state_dir.join("dockerview");
        Self { views: crate::dockerview::DockerViews::new(docker_socket.to_path_buf(), base.clone()), base, live: AtomicBool::new(false), host_projects: Default::default(), told: Default::default() }
    }
}

impl Service {
    /// The app's view directory on the host (`<state_dir>/dockerview/<app>`), mounted into the app at `/run/cloudos-docker`.
    pub(crate) fn docker_view_dir(&self, name: &str) -> PathBuf { self.dockerview.views.dir(name) }

    /// The compose text for the installer with the importer's marker rewritten (`rewrite_legacy_docker`). A text without the
    /// marker is returned as it is, byte for byte; one that does not parse as well (the gate refuses it).
    pub(crate) fn docker_view_rewrite_text(&self, name: &str, text: String) -> String {
        if !text.contains("cloudos-docker-ro") && !text.contains(VIEW_PREFIX) { return text }
        let Ok(mut doc) = serde_yaml_ng::from_str::<Value>(&text) else { return text };
        if !rewrite_legacy_docker(&mut doc, name, &self.docker_view_dir(name)) { return text }
        serde_yaml_ng::to_string(&doc).unwrap_or(text)
    }

    /// The host's own compose projects as Docker listed them last (empty before the first pass): the gate takes them for
    /// the platform's (hostaccess_svc.rs).
    pub(crate) fn docker_known_host_projects(&self) -> BTreeSet<String> { self.dockerview.host_projects.lock().unwrap().clone() }

    /// The apps whose view of the broker is open now: their containers hold the view (hostaccess_svc.rs, `pid:` sharing).
    pub(crate) fn docker_view_apps(&self) -> Vec<String> { self.dockerview.views.counters().into_iter().map(|c| c.app).collect() }

    /// This process serves the views from now on (`cloudd serve`).
    pub(crate) fn docker_views_serve(&self) { self.dockerview.live.store(true, Ordering::SeqCst); }
    fn docker_views_live(&self) -> bool { self.dockerview.live.load(Ordering::SeqCst) }
    fn docker_view_listening(&self, name: &str) -> bool { self.dockerview.views.counters().iter().any(|c| c.app == name && c.listening) }

    /// The base directory: only root (the core, the Docker daemon) lists it; a remapped root may still pass through
    /// (0711). The app sees only its own directory, through its mount.
    fn docker_view_base(&self) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(&self.dockerview.base).with_context(|| said!("{}: could not create the directory", self.dockerview.base.display()))?;
        std::fs::set_permissions(&self.dockerview.base, std::fs::Permissions::from_mode(0o711))?;
        Ok(())
    }

    /// The scope the owner chose (`apps` when none). A stored value the core cannot read sees the least: `own`.
    pub fn docker_scope(&self, name: &str) -> Result<Scope> {
        Ok(match self.store.get_kv(&scope_key(name))? {
            None | Some(Value::Null) => Scope::default(),
            Some(v) => v.as_str().and_then(Scope::parse).unwrap_or_else(|| { tracing::warn!("Docker access {name}: the value {v} cannot be read — the app sees only its own containers"); Scope::Own }),
        })
    }

    /// `AppView.docker_access` from the app's passport: the raw socket (`docker_socket`) — `full`; reading through the core
    /// (`docker_read`) — `read` with the scope, the address, and whether the running stack still uses the old proxy.
    pub(crate) fn docker_access(&self, m: &AppManifest, inst: Option<&AppState>, items: &[Item]) -> Result<Option<DockerAccess>> {
        if m.kind == AppKind::External { return Ok(None) }
        if items.iter().any(|i| i.code == "docker_socket") { return Ok(Some(DockerAccess { mode: Mode::Full, scope: Scope::All, legacy_proxy: false, endpoint: None })) }
        if !items.iter().any(|i| i.code == "docker_read") { return Ok(None) }
        let legacy = inst.is_some() && self.store.get_kv(&deployed_key(&m.name))?.is_none_or(|v| v.is_null());
        Ok(Some(DockerAccess { mode: Mode::Read, scope: self.docker_scope(&m.name)?, legacy_proxy: legacy, endpoint: Some(VIEW_HOST.into()) }))
    }

    /// `PUT /api/apps/{name}/docker-access`: what the app may see. Stored for an app that is not installed too (its install
    /// uses it); a running view takes it at once, no redeploy. In a CLI process the serving core takes it on its next pass.
    pub async fn app_set_docker_access(&self, name: &str, scope: Scope) -> Result<AppView> {
        // as `app_set_host_access`: an installed app whose catalog entry cannot be read can still be narrowed
        self.manifest_or_installed(name)?;
        self.store.put_kv(&scope_key(name), &json!(scope.as_str()))?;
        self.store.event("app", name, &t!("Docker access: the app sees {}", scope.words()))?;
        if self.docker_view_listening(name) {
            let allowed = self.docker_allowed(name).await;
            self.dockerview.views.open(name, allowed).await.with_context(|| said!("{name}: the Docker access was not changed"))?;
        }
        self.app(name).await
    }

    /// The host's own compose projects, asked from Docker now (and remembered).
    async fn docker_host_projects(&self) -> Result<BTreeSet<String>> {
        let opts = bollard::query_parameters::ListContainersOptions { all: true, ..Default::default() };
        let list = tokio::time::timeout(DOCKER_WAIT, self.docker.docker.list_containers(Some(opts))).await.map_err(|_| anyhow!(said!("Docker did not answer in {} s", DOCKER_WAIT.as_secs())))?.context(said!("Docker did not answer the request for the list of containers"))?;
        fn label<'a>(c: &'a bollard::models::ContainerSummary, k: &str) -> Option<&'a str> { c.labels.as_ref().and_then(|l| l.get(k)).map(String::as_str) }
        let set = host_projects(list.iter().map(|c| (label(c, PROJECT_LABEL), label(c, WORKING_DIR_LABEL))));
        *self.dockerview.host_projects.lock().unwrap() = set.clone();
        Ok(set)
    }

    /// Projects no app may see by name: the platform's and the host's own (as Docker lists them now, or as it did last).
    async fn docker_reserved(&self) -> BTreeSet<String> {
        let host = match self.docker_host_projects().await {
            Ok(h) => h,
            Err(e) => { tracing::debug!("Docker access: the server's projects were not read again ({e:#}) — using the known ones"); self.dockerview.host_projects.lock().unwrap().clone() }
        };
        PLATFORM_PROJECTS.iter().map(|p| p.to_string()).chain(host).collect()
    }

    /// What the app's view lets it see now (its scope over the installed apps, without reserved projects).
    async fn docker_allowed(&self, name: &str) -> Allowed {
        let reserved = self.docker_reserved().await;
        let apps = self.store.list_apps().map(|a| app_projects(&a)).unwrap_or_default();
        allowed_for(self.docker_scope(name).unwrap_or(Scope::Own), name, &apps, &reserved)
    }

    /// Before an install creates anything: the name must not be a compose project of the host's own. The installer deploys
    /// the stack under the app's name, so an app called `komodo` would land in the installer's own project and its Docker
    /// view would show the installer's containers. The app's own earlier stack (deployed by the installer) does not count.
    pub(crate) async fn app_name_free(&self, name: &str) -> Result<()> {
        if PLATFORM_PROJECTS.contains(&name) {
            bail!(said!("the name {name} is taken: a component of the platform on the server is called that. An app with this name would get into its Docker project and see its containers — the installation is cancelled, nothing was created"));
        }
        let host = self.docker_host_projects().await.with_context(|| said!("cannot check whether “{name}” is free among the Docker projects on the server — the installation is cancelled"))?;
        if host.contains(name) {
            bail!(said!("the name {name} is taken: a Docker project on the server is called that, and it was not brought up by the app installer (a component of the platform or one started by hand). An app with this name would get into that project and see its containers — the installation is cancelled, nothing was created"));
        }
        Ok(())
    }

    /// Before a deploy of `compose` (the text the installer gets): an app that reads Docker finds its socket listening when
    /// its container starts. In a CLI process only the directory is made; the serving core opens the socket in it on its
    /// next pass.
    pub(crate) async fn docker_view_prepare(&self, m: &AppManifest, compose: &str) -> Result<()> {
        if !text_reads_docker(compose) { return Ok(()) }
        self.docker_view_base()?;
        if !self.docker_views_live() {
            use std::os::unix::fs::PermissionsExt;
            let dir = self.docker_view_dir(&m.name);
            std::fs::create_dir_all(&dir).with_context(|| said!("{}: could not create the directory", dir.display()))?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))?;
            return Ok(())
        }
        let allowed = self.docker_allowed(&m.name).await;
        self.dockerview.views.open(&m.name, allowed).await.with_context(|| said!("{}: could not give the app access to Docker through the core — the deployment is cancelled", m.name))
    }

    /// After the installer took a deploy of `compose`: the stack no longer uses the old proxy; an app that stopped reading
    /// Docker (an override took it away) loses its view.
    pub(crate) async fn docker_view_deployed(&self, m: &AppManifest, compose: &str) -> Result<()> {
        self.store.put_kv(&deployed_key(&m.name), &json!({ "at": store::now() }))?;
        if self.docker_views_live() && !text_reads_docker(compose) && self.docker_view_listening(&m.name) {
            if let Err(e) = self.dockerview.views.close(&m.name).await { tracing::warn!("Docker access {}: {e:#}", m.name); }
        }
        Ok(())
    }

    /// The app is removed: its view stops (the directory stays, as the data does), the others' `apps` scope loses it.
    /// `purge` — the directory and the chosen scope go too.
    pub(crate) async fn docker_view_forget(&self, name: &str, purge: bool) -> Result<()> {
        self.store.put_kv(&deployed_key(name), &Value::Null)?;
        if let Err(e) = self.dockerview.views.close(name).await { tracing::warn!("Docker access {name}: {e:#}"); }
        if purge {
            self.store.put_kv(&scope_key(name), &Value::Null)?;
            let dir = self.docker_view_dir(name);
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!("{}: could not delete the directory: {e}", dir.display()),
            }
        }
        self.docker_views_sync().await;
        Ok(())
    }

    /// One pass of the serving core: every installed app whose effective compose reads Docker has its view listening with
    /// what it may see now; a view of an app that is not installed or reads Docker no more is closed. An app whose compose
    /// cannot be read keeps its view as it is. A view that cannot be opened is told in the log once and the pass goes on.
    /// The caller holds the service lock or is an operation that does.
    pub(crate) async fn docker_views_sync(&self) {
        if !self.docker_views_live() { return }
        let installed = match self.store.list_apps() { Ok(a) => a, Err(e) => { tracing::warn!("Docker access: the list of apps was not read: {e:#}"); return } };
        let (mut want, mut unsure) = (Vec::new(), BTreeSet::new());
        for st in installed.iter().filter(|a| a.manifest.kind != AppKind::External) {
            match self.manifest(&st.name).and_then(|m| self.compose_text(&m)) {
                Ok(text) => { if text_reads_docker(&text) { want.push(st.name.clone()) } }
                Err(e) => { tracing::debug!("Docker access {}: the compose file was not read ({e:#}) — its access is left as it is", st.name); unsure.insert(st.name.clone()); }
            }
        }
        if !want.is_empty() { if let Err(e) = self.docker_view_base() { tracing::warn!("Docker access: {e:#}"); } }
        let reserved = if want.is_empty() { BTreeSet::new() } else { self.docker_reserved().await };
        let apps = app_projects(&installed);
        for name in &want {
            let allowed = allowed_for(self.docker_scope(name).unwrap_or(Scope::Own), name, &apps, &reserved);
            let r = self.dockerview.views.open(name, allowed).await;
            self.docker_view_told(name, r.err().map(|e| format!("{e:#}")));
        }
        for c in self.dockerview.views.counters() {
            if c.listening && !want.contains(&c.app) && !unsure.contains(&c.app) {
                if let Err(e) = self.dockerview.views.close(&c.app).await { tracing::warn!("Docker access {}: {e:#}", c.app); }
            }
        }
    }

    /// A view that could not be opened is told in the log when its reason is new, not on every pass.
    fn docker_view_told(&self, name: &str, failed: Option<String>) {
        let mut told = self.dockerview.told.lock().unwrap();
        match failed {
            None => { told.remove(name); }
            Some(e) => { if told.get(name) != Some(&e) { tracing::warn!("Docker access {name}: the socket is not open, the app does not see Docker: {e}"); told.insert(name.to_string(), e); } }
        }
    }

    /// `cloudd serve`: this process serves the views; a pass now (the sockets of the previous process are gone) and then every
    /// `SYNC_EVERY` (installs, removals and scopes made by the CLI; a socket file removed by someone). Never fails the start.
    pub fn start_docker_views(&self) {
        self.docker_views_serve();
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                { let _g = me.lock.lock().await; me.docker_views_sync().await; }
                tokio::time::sleep(SYNC_EVERY).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: &str = "/var/lib/cloudos/dockerview/app";

    fn rewrite(yaml: &str) -> (Value, bool) {
        let mut v: Value = serde_yaml_ng::from_str(yaml).unwrap();
        let changed = rewrite_legacy_docker(&mut v, "app", Path::new(VIEW));
        (v, changed)
    }

    /// The services that carry the importer's marker: `DOCKER_HOST` at the old proxy or the old proxy's network.
    fn marked(v: &Value) -> BTreeSet<String> {
        let keys: BTreeSet<String> = v["networks"].as_object().map(|n| n.iter().filter(|(k, d)| legacy_net(k, d)).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
        v["services"].as_object().unwrap().iter().filter(|(_, s)| s.as_object().is_some_and(|s| reader(s, &keys))).map(|(n, _)| n.clone()).collect()
    }

    /// Every compose of the catalog that carries the marker is rewritten: nothing of the old proxy is left anywhere in the
    /// text, the bind and the address are on exactly the services that had the marker, the other services are untouched,
    /// the YAML reads back the same, and a second rewrite changes nothing. Prints the apps (`--nocapture`).
    #[test]
    fn every_catalog_compose_with_the_marker_is_rewritten() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store"));
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.join("compose.yaml").exists()).collect();
        names.sort();
        let (mut covered, mut untouched) = (Vec::new(), 0);
        for p in names {
            let app = p.file_name().unwrap().to_string_lossy().to_string();
            let text = std::fs::read_to_string(p.join("compose.yaml")).unwrap();
            let orig: Value = serde_yaml_ng::from_str(&text).unwrap_or(Value::Null);
            if !text.contains("cloudos-docker-ro") {
                let mut v = orig.clone();
                assert!(!rewrite_legacy_docker(&mut v, &app, Path::new(VIEW)) && v == orig, "{app}: a compose without the marker is not touched");
                untouched += 1;
                continue;
            }
            let view = format!("/var/lib/cloudos/dockerview/{app}");
            let before = marked(&orig);
            assert!(!before.is_empty(), "{app}: the marker is on a service");
            let mut v = orig.clone();
            assert!(rewrite_legacy_docker(&mut v, &app, Path::new(&view)), "{app}");
            let out = serde_yaml_ng::to_string(&v).unwrap();
            assert!(!out.contains("cloudos-docker-ro"), "{app}: {out}");
            assert_eq!(serde_yaml_ng::from_str::<Value>(&out).unwrap(), v, "{app}: the YAML reads back the same");
            let bind = format!("{view}:{VIEW_MOUNT}:ro");
            for (name, s) in v["services"].as_object().unwrap() {
                if before.contains(name) {
                    assert_eq!(s["volumes"].as_array().unwrap().iter().filter(|x| x.as_str() == Some(bind.as_str())).count(), 1, "{app}/{name}");
                    assert_eq!(docker_hosts(s.as_object().unwrap()), vec![VIEW_HOST.to_string()], "{app}/{name}");
                    assert!(s.get("network_mode").is_some() || !service_networks(s.as_object().unwrap()).is_empty(), "{app}/{name}: still on a network");
                } else {
                    assert_eq!(s, &orig["services"][name], "{app}/{name}: another service is untouched");
                }
            }
            assert!(reads_docker(&v), "{app}");
            let again = v.clone();
            assert!(!rewrite_legacy_docker(&mut v, &app, Path::new(&view)) && v == again, "{app}: rewriting twice changes nothing");
            covered.push(app);
        }
        println!("\nrewritten: {} compose files of the catalog (without the marker — {untouched}): {}", covered.len(), covered.join(", "));
        assert!(covered.len() >= 25 && untouched >= 900, "{} / {untouched}", covered.len());
    }

    #[test]
    fn list_and_mapping_forms_of_environment_and_networks() {
        // mapping env, list networks (the hand-written Dozzle)
        let (v, changed) = rewrite("services:\n  app:\n    image: x\n    environment: { A: \"1\", DOCKER_HOST: \"tcp://cloudos-docker-ro:2375\" }\n    networks: [appnet, dockerro]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n");
        assert!(changed);
        assert_eq!(v["services"]["app"], json!({ "image": "x", "environment": { "A": "1", "DOCKER_HOST": VIEW_HOST }, "networks": ["appnet"], "volumes": [format!("{VIEW}:{VIEW_MOUNT}:ro")] }));
        assert_eq!(v["networks"], json!({ "appnet": { "external": true, "name": "${APP_NET}" } }));
        // list env (twice, as a merge can leave it), mapping networks, a volume list of its own, a second service untouched
        let (v, _) = rewrite("services:\n  app:\n    image: x\n    environment: [\"DOCKER_HOST=tcp://cloudos-docker-ro:2375\", \"B=2\", \"DOCKER_HOST=tcp://cloudos-docker-ro:2375\"]\n    networks: { appnet: { aliases: [a] }, dockerro: {} }\n    volumes: [\"${APP_DATA_DIR}/d:/d\", \"/var/run/docker.sock:/run/cloudos-docker/docker.sock\"]\n  db:\n    image: y\n    environment: [\"DOCKER_HOST=tcp://elsewhere:2375\"]\n    networks: [appnet]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n");
        assert_eq!(v["services"]["app"]["environment"], json!([format!("DOCKER_HOST={VIEW_HOST}"), "B=2"]));
        assert_eq!(v["services"]["app"]["networks"], json!({ "appnet": { "aliases": ["a"] } }));
        assert_eq!(v["services"]["app"]["volumes"], json!(["${APP_DATA_DIR}/d:/d", format!("{VIEW}:{VIEW_MOUNT}:ro")]), "whatever sat at the view's place goes");
        assert_eq!(v["services"]["db"], json!({ "image": "y", "environment": ["DOCKER_HOST=tcp://elsewhere:2375"], "networks": ["appnet"] }));
        // the host network (Beszel's agent): no networks to drop, the bind works there all the same
        let (v, _) = rewrite("services:\n  agent:\n    image: x\n    network_mode: host\n    environment: [\"DOCKER_HOST=tcp://cloudos-docker-ro:2375\"]\n    volumes: []\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n");
        assert_eq!(v["services"]["agent"], json!({ "image": "x", "network_mode": "host", "environment": [format!("DOCKER_HOST={VIEW_HOST}")], "volumes": [format!("{VIEW}:{VIEW_MOUNT}:ro")] }));
        // left with no network: what the importer gives by default; without `appnet` declared, compose's default network
        let (v, _) = rewrite("services:\n  web:\n    image: x\n    networks: [dockerro]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n");
        assert_eq!(v["services"]["web"]["networks"], json!({ "appnet": { "aliases": ["app_web_1"] } }));
        assert_eq!(v["services"]["web"]["environment"], json!({ "DOCKER_HOST": VIEW_HOST }), "the address comes with the network");
        let (v, _) = rewrite("services:\n  web:\n    image: x\n    networks: { ro: {} }\nnetworks:\n  ro: { external: { name: cloudos-docker-ro-net } }\n");
        assert!(v["services"]["web"].get("networks").is_none() && v.get("networks").is_none(), "{v}");
        // a network that is not the old proxy's under the same key stays, and the service is no reader then
        let (v, changed) = rewrite("services:\n  web:\n    image: x\n    networks: [dockerro]\nnetworks:\n  dockerro: { external: true, name: other-net }\n");
        assert!(!changed && v["networks"]["dockerro"]["name"] == "other-net");
        // a service that names the view without the bind gets it; with it, nothing changes
        let (v, changed) = rewrite(&format!("services:\n  web:\n    image: x\n    environment: [\"DOCKER_HOST={VIEW_HOST}\"]\n"));
        assert!(changed && v["services"]["web"]["volumes"] == json!([format!("{VIEW}:{VIEW_MOUNT}:ro")]));
        let (_, changed) = rewrite(&format!("services:\n  web:\n    image: x\n    environment: [\"DOCKER_HOST={VIEW_HOST}\"]\n    volumes: [\"{VIEW}:{VIEW_MOUNT}:ro\"]\n"));
        assert!(!changed);
        // the volume entry parser keeps `${VAR:-default}` whole
        assert_eq!(split_mount("${A:-/x}:/run/cloudos-docker:ro"), vec!["${A:-/x}", "/run/cloudos-docker", "ro"]);
        assert!(targets_view(&json!("/run/cloudos-docker/")) && targets_view(&json!({ "type": "bind", "source": "/x", "target": "/run/cloudos-docker/docker.sock" })) && !targets_view(&json!("/run/cloudos-dockerx:/y")));
    }

    #[test]
    fn a_compose_without_the_marker_reads_nothing_and_the_view_is_read_from_the_rewritten_one() {
        let (v, changed) = rewrite("services:\n  app:\n    image: x\n    environment: [\"DOCKER_HOST=tcp://docker:2376\"]\n    volumes: [\"/var/run/docker.sock:/var/run/docker.sock\"]\n");
        assert!(!changed && !reads_docker(&v));
        let (v, _) = rewrite("services:\n  app:\n    image: x\n    environment: { DOCKER_HOST: \"tcp://cloudos-docker-ro:2375\" }\n");
        assert!(reads_docker(&v));
        assert!(!text_reads_docker("services: [broken"));
    }

    #[test]
    fn a_scope_maps_to_what_the_broker_lets_the_app_see() {
        let apps: BTreeSet<String> = ["dozzle", "plex", "komodo"].iter().map(|s| s.to_string()).collect();
        let reserved: BTreeSet<String> = PLATFORM_PROJECTS.iter().map(|s| s.to_string()).chain(["03-edge".to_string()]).collect();
        let set = |v: &[&str]| Allowed::Projects(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(allowed_for(Scope::Own, "dozzle", &apps, &reserved), set(&["dozzle"]));
        assert_eq!(allowed_for(Scope::Apps, "dozzle", &apps, &reserved), set(&["dozzle", "plex"]), "an app named like the installer's project is never seen by name");
        assert_eq!(allowed_for(Scope::Apps, "kuma", &apps, &reserved), set(&["dozzle", "kuma", "plex"]), "its own project always");
        assert_eq!(allowed_for(Scope::All, "dozzle", &apps, &reserved), Allowed::All);
        assert_eq!(allowed_for(Scope::Own, "03-edge", &apps, &reserved), set(&[]), "a reserved name sees nothing of its own either");
        assert_eq!(host_projects([(Some("komodo"), Some("/srv/komodo")), (Some("dozzle"), Some("/srv/apps/komodo/periphery/stacks/dozzle")), (Some("03-edge"), None), (None, Some("/x")), (Some(""), None)].into_iter()), ["03-edge", "komodo"].iter().map(|s| s.to_string()).collect());
        for (s, t) in [("own", Scope::Own), ("apps", Scope::Apps), ("all", Scope::All)] { assert_eq!((Scope::parse(s), t.as_str()), (Some(t), s)); }
        assert_eq!(Scope::parse("everything"), None);
        assert_eq!(serde_json::to_value(DockerAccess { mode: Mode::Read, scope: Scope::Apps, legacy_proxy: false, endpoint: Some(VIEW_HOST.into()) }).unwrap(), json!({ "mode": "read", "scope": "apps", "legacy_proxy": false, "endpoint": VIEW_HOST }));
        assert_eq!(serde_json::to_value(DockerAccess { mode: Mode::Full, scope: Scope::All, legacy_proxy: false, endpoint: None }).unwrap(), json!({ "mode": "full", "scope": "all", "legacy_proxy": false }));
    }

    // ---------------------------------------------------------------------------------------------------------- the core

    const MARKED: &str = "services:\n  app:\n    image: amir20/dozzle\n    environment: { DOCKER_HOST: \"tcp://cloudos-docker-ro:2375\" }\n    networks: [appnet, dockerro]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n";
    const PLAIN: &str = "# a comment the owner keeps\nservices:\n  app:\n    image: nginx\n    networks: [appnet]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n";
    const RAW: &str = "services:\n  app:\n    image: portainer/portainer-ce\n    volumes: [\"/var/run/docker.sock:/var/run/docker.sock\"]\n";

    fn put_app(s: &Service, name: &str, kind: &str, compose: &str) {
        let dir = s.cfg.store_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let external = if kind == "external" { "external: { url_env: URL }\nenv: { URL: \"https://llm.example\" }\n" } else { "" };
        std::fs::write(dir.join("manifest.yaml"), format!("name: {name}\ntype: {kind}\ncompose: ./compose.yaml\norigin: manual\nroute: {{ mode: port }}\nendpoint: {{ service: app, port: 80 }}\n{external}")).unwrap();
        std::fs::write(dir.join("compose.yaml"), compose).unwrap();
    }
    /// Recorded as installed the way an earlier version left it: no deploy through this one.
    fn installed(s: &Service, name: &str) {
        s.store.upsert_app(&AppState { name: name.into(), manifest: s.manifest(name).unwrap(), port: Some(8460), komodo_stack_id: None, installed_at: "t".into() }).unwrap();
    }

    /// The gate and the owner look at the rewritten compose: the marker is gone, the view directory is `docker_read` and not a
    /// path of the host, an override that brings the old proxy back is rewritten too, and a compose without the marker is
    /// handed on byte for byte. `docker_access` follows the passport: `read`, `full`, none.
    #[tokio::test]
    async fn the_owner_and_the_gate_see_the_rewritten_compose() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        for (n, c) in [("dozzle", MARKED), ("nginx", PLAIN), ("portainer", RAW)] { put_app(&s, n, "app", c); }
        let view = s.docker_view_dir("dozzle");
        assert_eq!(view, d.path().join("state/dockerview/dozzle"));
        let m = s.manifest("dozzle").unwrap();
        let text = s.compose_text(&m).unwrap();
        assert!(!text.contains("cloudos-docker-ro") && text.contains(&format!("{}:{VIEW_MOUNT}:ro", view.display())) && text.contains(VIEW_HOST), "{text}");
        assert_eq!(s.app_overrides("dozzle").unwrap().effective_compose, text, "the owner sees what the installer gets");
        let keys: Vec<String> = s.host_access_items(&m).unwrap().into_iter().map(|i| i.key).collect();
        assert_eq!(keys, vec!["docker_read"], "the view directory is the core's own: no host path");
        assert_eq!(s.compose_text(&s.manifest("nginx").unwrap()).unwrap(), PLAIN, "without the marker: the catalog text as it is");
        // an override that brings the old address and network back (list forms) is rewritten as well
        std::fs::write(s.cfg.store_dir().join("dozzle/compose.override.yaml"), "services:\n  app:\n    environment: [\"DOCKER_HOST=tcp://cloudos-docker-ro:2375\", \"A=1\"]\n    networks: [appnet, legacy]\nnetworks:\n  legacy: { external: true, name: cloudos-docker-ro-net }\n").unwrap();
        let v: Value = serde_yaml_ng::from_str(&s.compose_text(&m).unwrap()).unwrap();
        assert_eq!(v["services"]["app"]["environment"], json!([format!("DOCKER_HOST={VIEW_HOST}"), "A=1"]));
        assert_eq!(v["services"]["app"]["networks"], json!(["appnet"]), "{v}");
        assert!(!v.to_string().contains("cloudos-docker-ro"));
        // the view directory of another app is not this app's: a path of the core
        std::fs::write(s.cfg.store_dir().join("dozzle/compose.override.yaml"), format!("services:\n  app:\n    volumes: [\"{}:/spy:ro\"]\n", s.docker_view_dir("nginx").display())).unwrap();
        let items = s.host_access_items(&m).unwrap();
        assert!(items.iter().any(|i| i.code == "host_system_path" && i.level == crate::hostaccess::Level::Danger), "{items:?}");
        std::fs::remove_file(s.cfg.store_dir().join("dozzle/compose.override.yaml")).unwrap();
        // docker_access in the card: read through the core, the raw socket, none
        let a = s.app("dozzle").await.unwrap();
        assert_eq!(a.docker_access, Some(DockerAccess { mode: Mode::Read, scope: Scope::Apps, legacy_proxy: false, endpoint: Some(VIEW_HOST.into()) }));
        assert_eq!(s.app("portainer").await.unwrap().docker_access, Some(DockerAccess { mode: Mode::Full, scope: Scope::All, legacy_proxy: false, endpoint: None }));
        assert_eq!(s.app("nginx").await.unwrap().docker_access, None);
        assert!(serde_json::to_value(s.app("nginx").await.unwrap()).unwrap()["docker_access"].is_null());
        // the scope of an app that is not installed is kept for its install; in a process that serves no views nothing opens
        assert_eq!(s.app_set_docker_access("dozzle", Scope::Own).await.unwrap().docker_access.unwrap().scope, Scope::Own);
        assert!(s.store.recent_events(5).unwrap().iter().any(|e| e.subject == "dozzle" && e.message == "Docker access: the app sees only its own containers"));
        s.docker_view_prepare(&m, &text).await.unwrap();
        assert!(view.is_dir() && !view.join(crate::dockerview::DockerViews::SOCKET_NAME).exists(), "a CLI process makes the directory, the serving core the socket");
        s.store.put_kv(&scope_key("dozzle"), &json!("everything")).unwrap();
        assert_eq!(s.docker_scope("dozzle").unwrap(), Scope::Own, "a value the core cannot read sees the least");
    }

    /// What the fake installer saw when the stack was created: the app, whether its view socket answered, the compose.
    #[derive(Default)]
    struct Installer { created: Vec<(String, bool, String)>, deploys: usize }

    /// A Komodo on loopback: stacks are unknown until created, every created stack runs at once.
    async fn fake_komodo(views: PathBuf, st: std::sync::Arc<std::sync::Mutex<Installer>>) -> String {
        use axum::response::IntoResponse;
        let app = axum::Router::new().fallback(move |body: axum::body::Bytes| {
            let (views, st) = (views.clone(), st.clone());
            async move {
                let v: Value = serde_json::from_slice(&body).unwrap_or_default();
                let p = &v["params"];
                let not_found = || (axum::http::StatusCode::NOT_FOUND, "Did not find").into_response();
                match v["type"].as_str().unwrap_or_default() {
                    "GetStack" => not_found(),
                    "CreateStack" => {
                        let name = p["name"].as_str().unwrap_or_default().to_string();
                        let listening = tokio::net::UnixStream::connect(views.join(&name).join("docker.sock")).await.is_ok();
                        st.lock().unwrap().created.push((name, listening, p["config"]["file_contents"].as_str().unwrap_or_default().to_string()));
                        axum::Json(json!({ "_id": { "$oid": "stack-1" } })).into_response()
                    }
                    "DeployStack" => { st.lock().unwrap().deploys += 1; axum::Json(json!({})).into_response() }
                    "ListStacks" => axum::Json(Value::Array(st.lock().unwrap().created.iter().map(|(n, _, _)| json!({ "name": n, "info": { "state": "running" } })).collect())).into_response(),
                    "ListStackServices" => axum::Json(json!([])).into_response(),
                    _ => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "not in the fake").into_response(),
                }
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        url
    }

    fn container(id: char, name: &str, project: &str, wd: &str) -> Value {
        json!({ "Id": id.to_string().repeat(64), "Names": [format!("/{name}")], "Image": "x", "State": "running", "Labels": { PROJECT_LABEL: project, WORKING_DIR_LABEL: wd } })
    }

    /// A Docker on `dir/docker.sock`: the containers of the host, app networks that do not exist yet and are created; joining
    /// the edge to a network fails, so that an install stops right after its deploy (before the edge and the host firewall);
    /// the edge container cannot be inspected. Returns the networks created.
    async fn fake_docker(dir: &Path) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
        use axum::response::IntoResponse;
        let made = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = made.clone();
        let stacks = "/srv/apps/komodo/periphery/stacks";
        let list = json!([
            container('a', "dozzle-app-1", "dozzle", &format!("{stacks}/dozzle")), container('b', "plex-app-1", "plex", &format!("{stacks}/plex")),
            container('c', "old-app-1", "old", &format!("{stacks}/old")), container('d', "garage-app-1", "garage", &format!("{stacks}/garage")),
            container('e', "komodo-core-1", "komodo", "/srv/apps/komodo"), container('f', "edge-caddy-1", "03-edge", "/opt/cloudos/edge"),
            container('1', "llm-app-1", "llm", &format!("{stacks}/llm")),
        ]);
        let l = tokio::net::UnixListener::bind(dir.join("docker.sock")).unwrap();
        let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, body: axum::body::Bytes| {
            let (seen, list) = (seen.clone(), list.clone());
            async move {
                let p = uri.path();
                let fail = || (axum::http::StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({ "message": "not in the fake" }))).into_response();
                match method.as_str() {
                    "GET" if p.ends_with("/containers/json") => axum::Json(list).into_response(),
                    "POST" if p.ends_with("/networks/create") => {
                        let v: Value = serde_json::from_slice(&body).unwrap_or_default();
                        seen.lock().unwrap().push(v["Name"].as_str().unwrap_or_default().to_string());
                        (axum::http::StatusCode::CREATED, axum::Json(json!({ "Id": "n1", "Warning": "" }))).into_response()
                    }
                    "GET" if p.contains("/networks/") => (axum::http::StatusCode::NOT_FOUND, axum::Json(json!({ "message": "network not found" }))).into_response(),
                    _ => fail(),
                }
            }
        });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        made
    }

    /// What an app sees through its view: the names of the containers `GET /containers/json` gives it.
    async fn seen_by(s: &Service, app: &str) -> Vec<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let sock = s.docker_view_dir(app).join(crate::dockerview::DockerViews::SOCKET_NAME);
        let ask = async {
            let mut c = tokio::net::UnixStream::connect(&sock).await.unwrap();
            c.write_all(b"GET /containers/json?all=1 HTTP/1.1\r\nHost: docker\r\nConnection: close\r\n\r\n").await.unwrap();
            let mut buf = Vec::new();
            c.read_to_end(&mut buf).await.unwrap();
            String::from_utf8(buf).unwrap()
        };
        let answer = tokio::time::timeout(Duration::from_secs(10), ask).await.expect("the view answers");
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let v: Value = serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"));
        let mut names: Vec<String> = v.as_array().unwrap().iter().map(|c| c["Names"][0].as_str().unwrap().trim_start_matches('/').to_string()).collect();
        names.sort();
        names
    }

    /// The whole life of a view with a real broker on a temp directory, a fake installer and a fake Docker: opened before the
    /// stack is created (the installer finds the socket answering), the old proxy's network never made, the scope followed at
    /// once and by every install and removal, the platform's projects never seen, an app named like one refused before
    /// anything is made, an app installed earlier reported on the old proxy with its view open all the same, and on removal
    /// the socket closed with the directory kept — and gone with `purge`.
    #[tokio::test]
    async fn a_view_lives_from_before_the_deploy_until_the_removal() {
        let d = tempfile::tempdir().unwrap();
        let networks = fake_docker(d.path()).await;
        let mut s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        // a removal reloads the edge, which looks up the edge's host name: an address, so that nothing is asked of DNS
        s.cfg = std::sync::Arc::new(crate::config::Config { edge_host: "127.0.0.1".into(), ..(*s.cfg).clone() });
        let installer = std::sync::Arc::new(std::sync::Mutex::new(Installer::default()));
        s.komodo = crate::komodo::Komodo::new(&fake_komodo(d.path().join("state/dockerview"), installer.clone()).await, "", "", "");
        for (n, kind, c) in [("dozzle", "app", MARKED), ("plex", "app", PLAIN), ("old", "app", MARKED), ("garage", "system", PLAIN), ("llm", "external", ""), ("03-edge", "app", PLAIN), ("komodo", "app", PLAIN)] { put_app(&s, n, kind, c); }
        for n in ["plex", "old", "garage", "llm"] { installed(&s, n); }
        s.docker_views_serve();
        // reading Docker is the owner's decision; the install then goes up to the edge (refused by the fake Docker): the
        // stack is created and deployed
        let refused = s.app_install("dozzle").await.unwrap_err();
        assert_eq!(refused.downcast_ref::<crate::hostaccess::HostAccessRequired>().unwrap().missing.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), vec!["docker_read"]);
        s.app_set_host_access("dozzle", vec!["docker_read".into()]).await.unwrap();
        let e = s.app_install("dozzle").await.unwrap_err();
        assert!(format!("{e:#}").contains("not in the fake"), "{e:#}");
        let (name, listening, compose) = installer.lock().unwrap().created[0].clone();
        assert_eq!(name, "dozzle");
        assert!(listening, "the view answered when the installer got the stack");
        assert!(compose.contains(&format!("{}:{VIEW_MOUNT}:ro", s.docker_view_dir("dozzle").display())) && !compose.contains("cloudos-docker-ro"), "{compose}");
        assert_eq!(*networks.lock().unwrap(), vec!["dozzle-net".to_string()], "the old proxy's network is not made any more");
        assert_eq!(installer.lock().unwrap().deploys, 1);
        let a = s.app("dozzle").await.unwrap().docker_access.unwrap();
        assert_eq!((a.mode, a.scope, a.legacy_proxy), (Mode::Read, Scope::Apps, false));
        // the installed apps of type `app`, never a system or an external one, never the installer or the edge; its own stack
        // already on the host (deployed by the installer) did not make its name taken
        assert_eq!(seen_by(&s, "dozzle").await, vec!["dozzle-app-1", "old-app-1", "plex-app-1"]);
        // the app installed by an earlier version: on the old proxy until reinstalled, its view open all the same
        assert!(s.app("old").await.unwrap().docker_access.unwrap().legacy_proxy);
        assert_eq!(seen_by(&s, "old").await, vec!["dozzle-app-1", "old-app-1", "plex-app-1"]);
        // the scope takes effect at once
        s.app_set_docker_access("dozzle", Scope::Own).await.unwrap();
        assert_eq!(seen_by(&s, "dozzle").await, vec!["dozzle-app-1"]);
        s.app_set_docker_access("dozzle", Scope::All).await.unwrap();
        assert_eq!(seen_by(&s, "dozzle").await.len(), 7);
        s.app_set_docker_access("dozzle", Scope::Apps).await.unwrap();
        // a name that is a compose project of the host's own is refused before anything is made
        for n in ["komodo", "03-edge"] {
            let e = s.app_install(n).await.unwrap_err();
            assert!(e.to_string().starts_with(&format!("the name {n} is taken")), "{e:#}");
            assert!(s.store.get_app(n).unwrap().is_none());
        }
        assert_eq!(networks.lock().unwrap().len(), 1, "nothing was made for them");
        assert_eq!(installer.lock().unwrap().created.len(), 1);
        // a removal changes what "the installed apps" are for the others
        let e = s.app_remove("plex", false).await.unwrap_err();
        assert!(format!("{e:#}").contains("caddy"), "the edge is not there: {e:#}");
        assert_eq!(seen_by(&s, "dozzle").await, vec!["dozzle-app-1", "old-app-1"]);
        // removed without purge: the socket is closed, the directory stays (as the data does), the next deploy starts anew
        let (dir, sock) = (s.docker_view_dir("dozzle"), s.docker_view_dir("dozzle").join(crate::dockerview::DockerViews::SOCKET_NAME));
        let _ = s.app_remove("dozzle", false).await.unwrap_err();
        assert!(dir.is_dir() && !sock.exists());
        assert!(s.dockerview.views.counters().iter().any(|c| c.app == "dozzle" && !c.listening));
        assert!(s.store.get_kv(&deployed_key("dozzle")).unwrap().is_none_or(|v| v.is_null()), "the next deploy is recorded anew");
        assert_eq!(s.docker_scope("dozzle").unwrap(), Scope::Apps, "the owner's choice stays for a reinstall");
        // with purge the directory and the choice go too
        s.app_set_docker_access("old", Scope::Own).await.unwrap();
        let _ = s.app_remove("old", true).await.unwrap_err();
        assert!(!s.docker_view_dir("old").exists());
        assert!(s.store.get_kv(&scope_key("old")).unwrap().is_none_or(|v| v.is_null()));
        // the pass of the serving core opens nothing for apps that are gone
        s.docker_views_sync().await;
        assert!(s.dockerview.views.counters().iter().all(|c| !c.listening), "{:?}", s.dockerview.views.counters());
    }

    /// The serving core's pass: a view whose socket file somebody removed is made again; an app whose compose stopped reading
    /// Docker loses its view; a socket left by a previous process is replaced.
    #[tokio::test]
    async fn the_pass_of_the_serving_core_brings_the_views_in_line() {
        let d = tempfile::tempdir().unwrap();
        let _networks = fake_docker(d.path()).await;
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        put_app(&s, "dozzle", "app", MARKED);
        installed(&s, "dozzle");
        // a socket file of the previous process sits there, nobody listens
        std::fs::create_dir_all(s.docker_view_dir("dozzle")).unwrap();
        drop(std::os::unix::net::UnixListener::bind(s.docker_view_dir("dozzle").join("docker.sock")).unwrap());
        s.docker_views_sync().await;
        assert!(s.dockerview.views.counters().is_empty(), "a process that serves no views opens none");
        s.docker_views_serve();
        s.docker_views_sync().await;
        assert_eq!(seen_by(&s, "dozzle").await, vec!["dozzle-app-1"], "installed alone: the apps are itself");
        std::fs::remove_file(s.docker_view_dir("dozzle").join("docker.sock")).unwrap();
        s.docker_views_sync().await;
        assert_eq!(seen_by(&s, "dozzle").await, vec!["dozzle-app-1"]);
        // the override takes Docker away: the next pass closes the view
        std::fs::write(s.cfg.store_dir().join("dozzle/compose.override.yaml"), "services:\n  app:\n    environment: { DOCKER_HOST: \"\" }\n    networks: [appnet]\n").unwrap();
        s.docker_views_sync().await;
        assert!(!s.docker_view_dir("dozzle").join("docker.sock").exists());
        let base = d.path().join("state/dockerview");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&base).unwrap().permissions().mode() & 0o777, 0o711, "the base lists nothing to others");
    }
}
