//! Orchestration (architecture section 4): `cloudd` applies `project.yaml` and the manifests
//! idempotently, deletion rolls the artifacts back in reverse order.

use crate::caddy::{EdgeCaddy, EdgeInput};
use crate::coder::{Coder, RichParam};
use crate::config::Config;
use crate::docker::{DockerRt, Reloaded};
use crate::gate;
use crate::incus::Incus;
use crate::komodo::Komodo;
use crate::model::*;
use crate::store::{self, Store};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct Service {
    pub cfg: Arc<Config>,
    pub store: Store,
    pub incus: Incus,
    pub docker: DockerRt,
    pub coder: Coder,
    pub komodo: Komodo,
    pub edge: EdgeCaddy,
    pub monitor: crate::monitor::Monitor,
    pub feeds: crate::feeds::Feeds,
    /// One reconcile at a time: operations are long and change shared
    /// state.
    pub(crate) lock: Arc<tokio::sync::Mutex<()>>,
    /// One backup cycle at a time plus an "in
    /// progress" flag for the UI.
    pub(crate) backup_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) backup_running: Arc<std::sync::atomic::AtomicBool>,
    /// what restic said last about its local repository: (when, copies, size) — backup.rs
    pub(crate) restic_info: Arc<std::sync::Mutex<Option<(std::time::Instant, usize, u64)>>>,
    /// Parsed catalog (942 manifests ≈ 1 s of YAML parsing) with a fingerprint of file mtimes: re-read only after changes.
    catalog_cache: Arc<std::sync::Mutex<Option<(u128, Vec<AppManifest>)>>>,
    /// A catalog re-import from upstream is running
    /// (updates.rs).
    pub(crate) importing: Arc<std::sync::atomic::AtomicBool>,
    /// Agent Runtime: session cache per workspace and Desktop presence (agents.rs).
    pub(crate) agents: Arc<crate::agents::AgentsState>,
    /// Spending limits (budgets.rs): when we warned last
    pub(crate) budgets_st: Arc<crate::budgets::BudgetsState>,
    /// Memory pressure watch (pressure.rs): the latest sample, state and action per workspace
    pub(crate) pressure: Arc<crate::pressure::PressureState>,
    /// Perimeter (perimeter.rs): how the edge container reaches the core, the bridge listener switch
    pub(crate) perimeter: Arc<crate::perimeter::PerimeterState>,
    /// The install key on the loopback listeners (api.rs): the mode and the count of requests without it
    pub(crate) loopback: Arc<crate::api::LoopbackKeyState>,
    /// The workspace network rules (wsnet.rs): the mode, the counters, the last pass
    pub(crate) wsnet: Arc<crate::wsnet::WsNetState>,
    /// What the names of the gates' providers were last looked up to (gateaddr.rs)
    pub(crate) gateaddr: Arc<crate::gateaddr::GateAddrs>,
    /// The host-access passport of every app for the Store list (hostaccess_svc.rs)
    pub(crate) host_access: Arc<crate::hostaccess_svc::HostAccessCache>,
    /// The per-app Docker views of the Store apps that read Docker (dockerview_svc.rs)
    pub(crate) dockerview: Arc<crate::dockerview_svc::DockerViewState>,
    /// The control panel's login (login.rs): the mode, the devices and sessions in memory, the challenges
    pub(crate) login: Arc<crate::login::Login>,
}

impl Service {
    pub fn new(cfg: Config) -> Result<Self> {
        // no database yet: a new installation (the installer's own criterion) — its workspace network starts in enforce
        let fresh = !cfg.db_path().exists();
        let store = Store::open(&cfg.db_path(), &cfg.age_key_path())?;
        match store.fix_cumulative_costs() { Ok(0) => {} Ok(n) => tracing::info!("spending ledger: rows recalculated from running totals into the cost of a turn: {n}"), Err(e) => tracing::warn!("spending ledger: could not recalculate: {e:#}") }
        let incus = Incus::new(cfg.incus_socket.clone());
        let docker = DockerRt::new(&cfg.docker_socket)?;
        let coder = Coder::new(&cfg.coder_url, &cfg.coder_token);
        let komodo = Komodo::new(&cfg.komodo_url, &cfg.komodo_key, &cfg.komodo_secret, &cfg.komodo_server);
        let edge = EdgeCaddy::new(&cfg.caddy_admin, &cfg.caddy_admin_sock());
        let agents = Arc::new(crate::agents::AgentsState::load(&store)); let budgets_st = Arc::new(crate::budgets::BudgetsState::load(&store));
        let pressure = Arc::new(crate::pressure::PressureState::load(&store));
        let loopback = Arc::new(crate::api::LoopbackKeyState::new(cfg.loopback_key));
        let wsnet = Arc::new(crate::wsnet::WsNetState::load(&store, cfg.ws_net, fresh));
        let dockerview = Arc::new(crate::dockerview_svc::DockerViewState::new(&cfg.docker_socket, &cfg.state_dir));
        let login = Arc::new(crate::login::Login::for_config(store.clone(), &cfg));
        Ok(Self { cfg: Arc::new(cfg), store, incus, docker, coder, komodo, edge, monitor: crate::monitor::Monitor::new(), feeds: crate::feeds::Feeds::default(), lock: Arc::new(tokio::sync::Mutex::new(())), backup_lock: Arc::new(tokio::sync::Mutex::new(())), backup_running: Arc::new(std::sync::atomic::AtomicBool::new(false)), restic_info: Arc::new(std::sync::Mutex::new(None)), catalog_cache: Default::default(), importing: Default::default(), agents, budgets_st, pressure, perimeter: Default::default(), loopback, wsnet, gateaddr: Default::default(), host_access: Default::default(), dockerview, login })
    }

    // =====================================================================
    // Store: reading manifests from the repository
    // =====================================================================

    pub fn catalog(&self) -> Result<Vec<AppManifest>> {
        let dir = self.cfg.store_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        // fingerprint: mtime and size of every manifest.yaml / login.yaml and recommended.yaml (≈1000 stats ≈
        // milliseconds)
        let mut fp: u128 = 0;
        let mut paths = Vec::new();
        for e in std::fs::read_dir(&dir)? {
            let p = e?.path();
            for f in ["manifest.yaml", "login.yaml"] {
                let fpth = p.join(f);
                if let Ok(md) = std::fs::metadata(&fpth) {
                    let t = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                    fp = fp.wrapping_mul(1_000_003).wrapping_add(t ^ (md.len() as u128));
                    if f == "manifest.yaml" { paths.push(fpth); }
                }
            }
        }
        if let Ok(md) = std::fs::metadata(dir.join("recommended.yaml")) {
            let t = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            fp = fp.wrapping_mul(1_000_003).wrapping_add(t ^ (md.len() as u128));
        }
        if let Some((cfp, cached)) = self.catalog_cache.lock().unwrap().as_ref() {
            if *cfp == fp { return Ok(cached.clone()); }
        }
        let mut out = Vec::new();
        for p in paths {
            // one manifest the core cannot read (broken, or beyond the reading limits) must not take the whole Store list with
            // it: the entry is left out and named in the log; `manifest(name)` still reports it by name
            match load_manifest(&p) {
                Ok(m) => out.push(m),
                Err(e) => tracing::warn!("catalog: {} was not read and is skipped — {e:#}", p.display()),
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        let rec = self.recommended();
        for m in &mut out {
            m.recommended = rec.get(&m.name).cloned();
        }
        *self.catalog_cache.lock().unwrap() = Some((fp, out.clone()));
        Ok(out)
    }
    pub fn manifest(&self, name: &str) -> Result<AppManifest> {
        validate_name(name)?;
        let p = self.cfg.store_dir().join(name).join("manifest.yaml");
        if !p.exists() {
            bail!(said!("there is no app {name} in the Store ({})", p.display()));
        }
        let mut m = load_manifest(&p)?;
        m.recommended = self.recommended().get(name).cloned();
        if m.name != name {
            bail!(said!("manifest {}: name={} does not match the directory", p.display(), m.name));
        }
        Ok(m)
    }
    /// The manifest the app's card and the owner's access decisions go by: the catalog's; for an installed app whose catalog
    /// entry cannot be read or is gone, the one stored at its install, and `true` — the app runs, so the owner can still see
    /// it and change what it may access. What deploys (install, redeploy, update) takes `manifest` and fails naming the
    /// file. Not installed — the catalog's error.
    pub(crate) fn manifest_or_installed(&self, name: &str) -> Result<(AppManifest, bool)> {
        let e = match self.manifest(name) { Ok(m) => return Ok((m, false)), Err(e) => e };
        validate_name(name)?;
        match self.store.get_app(name)? {
            Some(st) => {
                tracing::warn!("{name}: the catalog entry cannot be read — the card goes by the manifest saved at the installation ({e:#})");
                Ok((st.manifest, true))
            }
            None => Err(e),
        }
    }
    /// App compose with the user override (`store/<app>/compose.override.yaml`, docker-compose.override semantics: deep merge
    /// by services). The override lives in a separate file, so a catalog re-import leaves it alone.
    pub(crate) fn compose_text(&self, m: &AppManifest) -> Result<String> { self.compose_text_with(m, None) }
    /// `compose_text` with `override_text` in place of the saved `compose.override.yaml`: the host-access gate looks at an
    /// override before it is written. The importer's marker of an app that reads Docker (the old shared proxy) becomes the
    /// app's own view of the core here, in the one place the compose for the installer is made: the owner sees it and the
    /// gate judges it (dockerview_svc.rs).
    pub(crate) fn compose_text_with(&self, m: &AppManifest, override_text: Option<&str>) -> Result<String> {
        let dir = self.cfg.store_dir().join(&m.name);
        let base = std::fs::read_to_string(dir.join(&m.compose)).with_context(|| format!("compose {}", dir.join(&m.compose).display()))?;
        let ov = dir.join("compose.override.yaml");
        let ov_text = match override_text { Some(t) => t.to_string(), None if ov.exists() => std::fs::read_to_string(&ov)?, None => String::new() };
        // the first read of the texts, within the limits: nothing below reads them before this (the Store list judges every
        // catalog compose — one text must not stall or crash the core)
        let a_checked = crate::hostaccess::read_compose(&base).map_err(|why| crate::hostaccess_svc::compose_unreadable(&m.name, &why))?;
        let b_checked = if ov_text.trim().is_empty() { None } else { Some(crate::hostaccess::read_compose(&ov_text).map_err(|why| crate::hostaccess_svc::compose_unreadable(&format!("{} (compose.override.yaml)", m.name), &why))?) };
        let has_links = self.is_shared(&m.name)? || self.store.list_links()?.iter().any(|l| l.consumer == m.name);
        if ov_text.trim().is_empty() && !has_links {
            return Ok(self.docker_view_rewrite_text(&m.name, base)); // unchanged — the original catalog text with comments — unless it reads Docker the old way
        }
        let mut a = a_checked;
        if let Some(b) = b_checked { merge_json(&mut a, &b); }
        self.inject_links(m, &mut a)?;
        crate::dockerview_svc::rewrite_legacy_docker(&mut a, &m.name, &self.docker_view_dir(&m.name));
        Ok(serde_yaml_ng::to_string(&a)?)
    }

    /// Links and the shared network in the consumer's compose: provider networks as external, address variables as `${VAR}` (values are
    /// in the stack env).
    fn inject_links(&self, m: &AppManifest, compose: &mut serde_json::Value) -> Result<()> {
        let providers: Vec<(String, String)> = self.store.list_links()?.into_iter().filter(|l| l.consumer == m.name).map(|l| (l.provider.clone(), format!("{}-net", l.provider))).collect();
        let shared = self.is_shared(&m.name)?;
        if providers.is_empty() && !shared {
            return Ok(());
        }
        let keys: Vec<String> = self.link_env(m)?.into_iter().map(|(k, _)| k).collect();
        inject_links(compose, &m.name, &m.endpoint.service, &providers, shared, &keys);
        Ok(())
    }

    fn is_shared(&self, name: &str) -> Result<bool> {
        Ok(self.store.get_kv(&format!("app.shared.{name}"))?.and_then(|v| v.as_bool()).unwrap_or(false))
    }

    /// Variables from links: `<PROVIDER>_URL` (the address inside Cloud OS) plus the provider hook output saved at link time.
    fn link_env(&self, m: &AppManifest) -> Result<Vec<(String, String)>> {
        let mut out: Vec<(String, String)> = Vec::new();
        // the names given so far: a hook's output can be long
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for l in self.store.list_links()?.into_iter().filter(|l| l.consumer == m.name) {
            if let Some(p) = self.store.get_app(&l.provider)? {
                let k = format!("{}_URL", env_prefix(&l.provider));
                seen.insert(k.clone());
                out.push((k, internal_url(&p)));
            }
            let scope = format!("link:{}:{}", l.consumer, l.provider);
            for k in self.store.list_secret_keys(&scope)? {
                if let Some(v) = self.store.get_secret(&scope, &k)? {
                    if seen.insert(k.clone()) { out.push((k, v)); }
                }
            }
        }
        Ok(out)
    }

    /// User env overrides (`store/<app>/user.env`, KEY=VALUE) — on top of the manifest and settings.
    fn user_env(&self, name: &str) -> Vec<(String, String)> {
        std::fs::read_to_string(self.cfg.store_dir().join(name).join("user.env")).map(|t| parse_env(&t)).unwrap_or_default()
    }

    pub fn app_overrides(&self, name: &str) -> Result<AppOverrides> {
        self.manifest(name)?;
        let dir = self.cfg.store_dir().join(name);
        Ok(AppOverrides {
            env: std::fs::read_to_string(dir.join("user.env")).unwrap_or_default(),
            compose: std::fs::read_to_string(dir.join("compose.override.yaml")).unwrap_or_default(),
            effective_compose: self.manifest(name).and_then(|m| self.compose_text(&m)).unwrap_or_default(),
        })
    }

    /// Save the overrides and, if the app is installed, redeploy the stack.
    pub async fn app_set_overrides(&self, name: &str, env: &str, compose: &str) -> Result<AppView> {
        let _g = self.lock.lock().await;
        let m = self.manifest(name)?;
        if !compose.trim().is_empty() {
            let v = crate::hostaccess::read_compose(compose).map_err(|why| anyhow!(said!("the file by the name compose.override.yaml: {why}")))?;
            if !v.is_object() { bail!(said!("the file by the name compose.override.yaml: expected an object with services")); }
        }
        for (k, _) in parse_env(env) { if k.starts_with("APP_") && k != "APP_PORT" { bail!(said!("the name {k}: the service variables APP_* cannot be overridden")); } }
        // a value the installer would hand to Compose as something else is refused before it is written (R-3)
        self.host_access_env_check_from(&m, &parse_env(env), Some(t!("correct it in the app's overrides (user.env)")))?;
        let dir = self.cfg.store_dir().join(name);
        // an installed app deploys the new override now: the host-access gate looks at it before it is written; one that is
        // not installed keeps it, its install asks
        let installed = self.store.get_app(name)?;
        if let Some(st) = installed.as_ref().filter(|a| a.manifest.kind != AppKind::External) { self.host_access_gate(&m, &self.compose_text_with(&m, Some(compose))?, &self.app_env_dry(&m, st.port, None, Some(env))?)?; }
        std::fs::write(dir.join("user.env"), env)?;
        std::fs::write(dir.join("compose.override.yaml"), compose)?;
        self.host_access_forget(name);
        if let Some(st) = installed {
            let env_pairs = self.app_env(&m, st.port)?;
            let compose_text = self.compose_text(&m)?;
            for n in self.prepare_data_dirs(name, &compose_text, &env_pairs).await? { self.store.event("app", name, &t!("data directory {n}"))?; }
            if let (Some(id), Ok(Some(_))) = (&st.komodo_stack_id, self.komodo.get_stack(name).await) {
                // the gate once more on exactly what is handed over, after the directories were made
                let handover = self.host_access_handover(&m, &compose_text, &env_pairs)?;
                self.deploy_prepare(&m, &compose_text).await?;
                self.komodo.update_stack(id, &handover, "").await?;
                self.komodo.deploy(name).await?;
                self.docker_view_deployed(&m, &compose_text).await?;
                self.komodo.wait_running(name, 240).await?;
                self.store.event("app", name, t!("the overrides are applied, the stack is redeployed"))?;
            }
        } else {
            self.store.event("app", name, t!("the overrides are saved (they apply at the installation)"))?;
        }
        self.app(name).await
    }

    pub fn project_spec_from_repo(&self, name: &str) -> Result<Option<ProjectSpec>> {
        validate_name(name)?;
        let p = self.cfg.projects_dir().join(name).join("project.yaml");
        if !p.exists() {
            return Ok(None);
        }
        let spec: ProjectSpec = serde_yaml_ng::from_str(&std::fs::read_to_string(&p)?).with_context(|| format!("{}", p.display()))?;
        Ok(Some(spec))
    }
    pub fn write_project_spec(&self, spec: &ProjectSpec) -> Result<()> {
        let dir = self.cfg.projects_dir().join(&spec.project);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("project.yaml"), serde_yaml_ng::to_string(spec)?)?;
        Ok(())
    }

    // =====================================================================
    // Projects
    // =====================================================================

    /// Apply `project.yaml`: Incus network + macvlan + gate; workspace in Coder; grants by capabilities.
    pub async fn project_apply(&self, spec: ProjectSpec) -> Result<ProjectView> {
        let _g = self.lock.lock().await;
        validate_name(&spec.project)?;
        let known = self.store.get_project(&spec.project)?.map(|p| p.spec.net.exceptions).unwrap_or_default();
        let spec = ProjectSpec { description: normalize_description(spec.description)?, net: NetSpec { exceptions: self.ws_net_exceptions(spec.net.exceptions, &known).await? }, ..spec };
        let base = &self.cfg.project_subnet_base;
        let now = store::now();
        let previous = self.store.get_project(&spec.project)?;
        // A change of the note alone does not touch the network, gate and workspace: write the spec and leave. A fully
        // identical spec takes the long path — that way `cloudd project apply` remains the way to repair a project.
        if let Some(p) = previous.as_ref().filter(|p| p.spec.description != spec.description && ProjectSpec { description: p.spec.description.clone(), ..spec.clone() } == p.spec) {
            let mut st = p.clone();
            st.spec = spec.clone();
            self.write_project_spec(&spec)?;
            self.store.upsert_project(&st)?;
            self.store.event("project", &st.name, if spec.description.is_some() { t!("the description was updated") } else { t!("the description was removed") })?;
            return self.project_view(&st).await;
        }
        // cpu/memory/home are workspace parameters: a change is applied by a start build with parameters; the home volume
        // only grows (Incus cannot shrink a block volume), so a smaller value is refused before anything is written
        if let Some(p) = previous.as_ref() { if spec.workspace.home < p.spec.workspace.home && spec.workspace.home > 0 { bail!(said!("the home of project {} cannot be made smaller, from {} to {} GiB — an Incus volume does not shrink; it can only grow", spec.project, p.spec.workspace.home, spec.workspace.home)); } }
        let workspace_changed = previous.as_ref().map(|p| p.spec.workspace.cpu != spec.workspace.cpu || p.spec.workspace.memory != spec.workspace.memory || p.spec.workspace.home != spec.workspace.home).unwrap_or(false);
        if let Some(p) = &previous {
            if p.spec.workspace.runtime != spec.workspace.runtime {
                bail!(said!("the runtime of project {} cannot be changed after the project is created ({} → {}): delete the project and create it anew", spec.project, p.spec.workspace.runtime.as_param(), spec.workspace.runtime.as_param()));
            }
        }
        let mut st = match previous {
            Some(mut s) => {
                s.spec = spec.clone();
                s
            }
            None => ProjectState { name: spec.project.clone(), subnet_index: self.store.next_subnet_index()?, coder_workspace_id: None, spec: spec.clone(), created_at: now },
        };
        self.write_project_spec(&spec)?;
        self.store.upsert_project(&st)?;

        // 1. project network (Incus) with DNS *.gate
        // → gate
        let gw = st.gateway(base);
        let gate_ip = st.gate_ip(base);
        let dhcp = format!("{base}.{}.2-{base}.{}.239", st.subnet_index, st.subnet_index);
        self.incus.ensure_network(&st.incus_network(), &format!("{gw}/24"), &dhcp).await?;
        self.incus_set_gate_dns(&st.incus_network(), &gate_ip).await?;
        // the new bridge is judged by its own chain from the start, before the workspace runs
        if let Err(e) = self.ensure_ws_net().await { tracing::warn!("workspace network after the bridge {}: {e:#}", st.incus_network()); }
        // 2. Docker macvlan on the project bridge +
        // gate
        self.docker.ensure_macvlan(&st.macvlan_network(), &st.incus_network(), &st.subnet(base), &gw, &st.gate_ip_range(base)).await?;
        self.render_gate(&st).await?;
        self.ensure_gate_running(&st).await?;
        if self.has_external_grants(&st.name)? {
            self.ensure_egress(&st).await?;
        }
        self.reload_gate(&st).await;
        self.store.event("project", &st.name, t!("the network and the gate are ready"))?;

        // 3. workspace via Coder
        if self.cfg.coder_token.is_empty() {
            self.store.event("project", &st.name, t!("CLOUDD_CODER_TOKEN is not set — the workspace is skipped"))?;
        } else {
            let me = self.coder.me().await?;
            let existing = match st.coder_workspace_id {
                Some(id) => self.coder.workspace(id).await?,
                None => self.coder.workspace_by_name(&me.username, &st.name).await?,
            };
            match existing {
                Some(ws) if ws.simple_status() != "deleted" => {
                    st.coder_workspace_id = Some(ws.id);
                    if workspace_changed {
                        // new cpu/memory are applied by a start build with parameters (Incus updates the limits in
                        // place)
                        let params = self.rich_params(&st);
                        let b = self.coder.build_with_params(ws.id, "start", &params).await?;
                        self.store.event("workspace", &st.name, &t!("the parameters were changed: {} CPU, {} GiB, home {} GiB — build {}", st.spec.workspace.cpu, st.spec.workspace.memory, st.spec.workspace.home, b.id))?;
                        self.push_env_when_running(st.clone());
                        // the instance is not rebooted, yet the new build has a different agent token: restart the
                        // agent unit, it re-reads user.coder_agent_token through the guest API
                        let svc = self.clone();
                        let (build_id, inst, name) = (b.id, format!("ws-{}-{}", ws.owner_name, ws.name).to_lowercase(), st.name.clone());
                        tokio::spawn(async move {
                            if svc.coder.wait_build(build_id, 300).await.is_ok() {
                                match svc.incus.exec(&inst, &["systemctl", "restart", "coder-agent"]).await {
                                    Ok(_) => { let _ = svc.store.event("workspace", &name, t!("the agent was restarted with a new token")); }
                                    Err(e) => tracing::warn!("restart coder-agent in {inst}: {e}"),
                                }
                            }
                        });
                    }
                }
                _ => {
                    let tpl = self.coder.template(&self.cfg.coder_org, &self.cfg.coder_template).await?;
                    let params = self.rich_params(&st);
                    let ws = self.coder.create_workspace(&me.username, &tpl, &st.name, &params).await?;
                    st.coder_workspace_id = Some(ws.id);
                    self.store.event("workspace", &st.name, &t!("workspace {} was created (build {})", ws.id, ws.latest_build.id))?;
                    // the instance is still being built: the capabilities env lands as soon as Incus reports running (the push at the end
                    // of apply will not catch it)
                    self.push_env_when_running(st.clone());
                }
            }
            self.store.upsert_project(&st)?;
        }

        // 4. grants by capabilities (what we can — we grant; what is missing —
        // into missing)
        let apps = self.store.list_apps()?;
        let current = self.store.list_grants(Some(&st.name))?;
        for cap in &spec.capabilities {
            if current.iter().any(|g| &g.capability == cap) {
                continue;
            }
            if let Some(app) = self.default_provider(cap, &apps)? {
                self.grant_inner(&st, cap, app).await?;
            }
        }
        for g in current.iter().filter(|g| !spec.capabilities.contains(&g.capability)) {
            self.revoke_inner(&st, &g.capability).await?;
        }
        self.render_gate(&st).await?;
        self.push_workspace_env(&st).await;
        // a new project gets its chain; a changed one its exceptions and ports
        self.ws_net_soon();
        self.project_view(&st).await
    }

    fn rich_params<'a>(&'a self, st: &'a ProjectState) -> Vec<RichParam<'a>> {
        let w = &st.spec.workspace;
        vec![
            RichParam { name: "runtime", value: w.runtime.as_param().to_string() },
            RichParam { name: "network", value: st.incus_network() },
            RichParam { name: "cpu", value: w.cpu.to_string() },
            RichParam { name: "memory_gb", value: w.memory.to_string() },
            RichParam { name: "home_gb", value: w.home.to_string() },
            RichParam { name: "image", value: w.image.clone().unwrap_or_else(|| self.cfg.workspace_image.clone()) },
        ]
    }

    async fn incus_set_gate_dns(&self, network: &str, gate_ip: &str) -> Result<()> {
        // the project network's dnsmasq answers *.gate with the gate address — so the workspace sees
        // http://s3.gate without /etc/hosts
        let v: serde_json::Value = serde_json::json!({ "raw.dnsmasq": format!("address=/.gate/{gate_ip}") });
        self.incus.patch_network(network, v).await
    }

    /// The project gate must be running. An existing container is started; when Docker refuses — after a host boot the gate's
    /// macvlan network can be listed but not loaded by the driver, because Docker came up before the Incus bridge under it
    /// ("network id … not found", seen on a live server: three projects were left without their LLM route) — the container
    /// and its macvlan network are recreated with the same address and the gate is joined again to the egress network and to
    /// the networks of the granted providers. Returns what was done (`None` — the gate was already running). The caller holds
    /// the service lock.
    pub(crate) async fn ensure_gate_running(&self, st: &ProjectState) -> Result<Option<&'static str>> {
        let base = &self.cfg.project_subnet_base;
        let (name, mv, gate_ip) = (st.gate_name(), st.macvlan_network(), st.gate_ip(base));
        let gate_dir = self.cfg.gates_dir().join(&st.name);
        if self.docker.container_state(&name).await?.as_deref() == Some("running") { return Ok(None) }
        let mut done = t!("created");
        if self.docker.container_exists(&name).await? {
            match self.docker.start_container(&name).await {
                Ok(()) => { self.store.event("gate", &st.name, t!("the gate was stopped — it was started"))?; return Ok(Some(t!("started"))) }
                Err(e) => {
                    tracing::warn!("gate {name}: could not start it ({e:#}) — recreating the container and the network {mv}");
                    self.docker.remove_container(&name).await?;
                    // nothing but the gate lives on the project macvlan; a network the driver has lost can only be recreated
                    if let Err(e) = self.docker.remove_network(&mv).await { tracing::warn!("gate {name}: the network {mv} was not deleted: {e:#}"); }
                    done = t!("recreated");
                }
            }
        }
        self.docker.ensure_macvlan(&mv, &st.incus_network(), &st.subnet(base), &st.gateway(base), &st.gate_ip_range(base)).await?;
        if !gate_dir.join("Caddyfile").exists() { self.render_gate(st).await?; }
        self.docker.ensure_gate(&name, &mv, &gate_ip, &gate_dir).await?;
        // a new container knows only the macvlan: bring back the provider networks of the project's grants
        let mut egress = false;
        for g in self.store.list_grants(Some(&st.name))? {
            match self.store.get_app(&g.app)? {
                Some(app) if app.manifest.kind == AppKind::External => egress = true,
                Some(app) => { if let Err(e) = self.docker.connect(&app.network(), &name).await { tracing::warn!("gate {name}: network {} ({}): {e:#}", app.network(), g.capability); } }
                None => {}
            }
        }
        if egress { self.ensure_egress(st).await?; }
        self.reload_gate(st).await;
        self.store.event("gate", &st.name, &t!("gate {done}: {gate_ip}, the networks of the providers are connected anew"))?;
        Ok(Some(done))
    }

    /// Gates run the image of the edge (`GATE_IMAGE`), but the core creates them itself, outside compose: when the image is
    /// pulled for the edge, the running gates stay on the old one and keep its vulnerabilities. Recreates every gate whose
    /// image is not the one the tag points to now, with the same address and networks — a couple of seconds without the
    /// LLM route per project. A gate that fails to come back is picked up by the watchdog. Returns the recreated
    /// containers.
    pub async fn refresh_gates(&self) -> Result<Vec<String>> {
        let Some(current) = self.docker.image_id(crate::docker::GATE_IMAGE).await? else { return Ok(vec![]) };
        let mut done = vec![];
        for st in self.store.list_projects()? {
            let name = st.gate_name();
            if !stale_image(self.docker.container_image_id(&name).await?.as_deref(), &current) { continue }
            let _g = self.lock.lock().await;
            self.docker.remove_container(&name).await?;
            self.ensure_gate_running(&st).await.with_context(|| said!("{name}: recreating it on the new image"))?;
            done.push(name);
        }
        Ok(done)
    }

    /// Gates made by an earlier version of the core carry none of the limits a gate container has now (docker.rs
    /// `gate_host_config`: no routing between its networks, no capability but binding its port). Each such gate is made
    /// anew — the container removed and created again with the same address, its provider networks joined again
    /// (`ensure_gate_running`) — one at a time, under the service lock. A project's route to its models is away for the
    /// second or two this takes; the core starts when the installation is updated or the host boots, not in the middle
    /// of work. A gate that cannot be told (Docker does not answer) is left for the next start; one whose remake fails
    /// is missing, and the watch below brings it back.
    async fn remake_old_gates(&self) {
        for st in self.store.list_projects().unwrap_or_default() {
            let name = st.gate_name();
            if !matches!(self.docker.gate_is_current(&name).await, Ok(Some(false))) { continue }
            let _g = self.lock.lock().await;
            tracing::info!("gate {name}: made by an earlier version — recreating it with the limits of this one");
            if let Err(e) = self.docker.remove_container(&name).await { tracing::warn!("gate {name}: not deleted: {e:#}"); continue }
            match self.ensure_gate_running(&st).await {
                Ok(_) => { let _ = self.store.event("gate", &st.name, t!("the gate was recreated with the limits of the new version: it does not forward packets between its networks and has no extra rights")); }
                Err(e) => {
                    tracing::warn!("gate {name}: not recreated: {e:#}");
                    let _ = self.store.event("gate", &st.name, &t!("the gate was not recreated: {}", format!("{e:#}").chars().take(200).collect::<String>()));
                }
            }
        }
    }

    /// Gate watchdog: every 30 s each project's gate is checked and a stopped or missing one is brought back
    /// (`ensure_gate_running`). The first pass runs right after the start — together with `serve --reconcile` this closes
    /// the boot-order race between Docker and the Incus bridges. A project that keeps failing is retried every tenth pass
    /// (5 min) and reported once per distinct error.
    pub fn start_gate_watch(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut failing: HashMap<String, (u32, String)> = HashMap::new();
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            // once, at the core's start: gates made by an earlier version, without the limits of this one
            me.remake_old_gates().await;
            loop {
                let projects = me.store.list_projects().unwrap_or_default();
                for st in &projects {
                    match me.docker.container_state(&st.gate_name()).await {
                        Ok(Some(s)) if s == "running" => { failing.remove(&st.name); continue }
                        Ok(_) => {}
                        Err(_) => continue,   // Docker itself does not answer — the next pass
                    }
                    if let Some((n, _)) = failing.get_mut(&st.name) { *n += 1; if *n % 10 != 0 { continue } }
                    let _g = me.lock.lock().await;
                    match me.ensure_gate_running(st).await {
                        // a recreated gate may have another address on the egress bridge: its refusals are counted by it
                        Ok(done) => { failing.remove(&st.name); if done.is_some() { me.ws_net_soon(); } }
                        Err(e) => {
                            let m = format!("{e:#}");
                            let known = failing.get(&st.name).map(|(_, prev)| *prev == m).unwrap_or(false);
                            if !known {
                                tracing::warn!("gate {}: did not come up: {m}", st.gate_name());
                                let _ = me.store.event("gate", &st.name, &t!("the gate did not come up: {}", m.chars().take(200).collect::<String>()));
                            }
                            let n = failing.get(&st.name).map(|(n, _)| *n).unwrap_or(0);
                            failing.insert(st.name.clone(), (n.max(1), m));
                        }
                    }
                }
                failing.retain(|name, _| projects.iter().any(|p| &p.name == name));
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
        });
    }

    /// The gate's file for a change of the project: `write_gate`, and a gate that cannot be told to read it is restarted.
    async fn render_gate(&self, st: &ProjectState) -> Result<()> { self.write_gate(st, true).await }

    /// The gate's file as the grants and the addresses of the providers are now (`gate.rs`, `gateaddr.rs`), and the gate
    /// told to read it. Caddy takes the new configuration beside the old one: an answer on its way ends under the old one.
    /// `restart` — a change of the owner's, which has to arrive: a gate whose Caddy cannot be told (no admin API: an old
    /// process) is restarted, which cuts what is on its way, and so is one of which it is still not known at the next pass
    /// whether it reads the file; for new addresses of a provider alone it never is — it is told again at the next pass.
    ///
    /// A gate that reads a file of an earlier version, without a word about its streams, closes an open WebSocket when it gets
    /// another one. When the file is only to be made in the new way it waits for a moment without anything on its way (it is
    /// asked at every pass); a change the owner makes does not wait.
    ///
    /// Caddy may not take a file; it goes on with the one before then. The next thing it is offered is the file as it was
    /// made before the addresses (`gate::render_plain`), and the gate stays with that until the core starts again. When it
    /// takes neither, the old file goes back in its place, so that a gate started again finds one it can read.
    pub(crate) async fn write_gate(&self, st: &ProjectState, restart: bool) -> Result<()> {
        let grants = self.store.list_grants(Some(&st.name))?;
        let apps = self.store.list_apps()?;
        let told = self.gates_told().remove(&st.name).unwrap_or_default();
        let providers = self.gate_providers(&st.name)?;
        let plan = self.gate_plan(&st.name, &providers, &told);
        let mut externals = HashMap::new();
        for a in apps.iter().filter(|a| a.manifest.kind == AppKind::External) {
            match self.external_target(a) {
                Ok((url, key)) => {
                    let addrs = crate::wsnet::host_port(&url).and_then(|(h, p)| plan.get(&format!("{h}:{p}"))).cloned().unwrap_or_default();
                    externals.insert(a.name.clone(), (url, key, addrs));
                }
                Err(e) => tracing::warn!("gate {}: external provider {}: {e:#}", st.name, a.name),
            }
        }
        let routes = gate::routes_for(&grants, &apps, &externals);
        let dir = self.cfg.gates_dir().join(&st.name);
        let was = std::fs::read_to_string(dir.join("Caddyfile")).ok();
        let (plain, by_name) = (gate::render_plain(&st.name, &routes), self.gateaddr.is_by_name(&st.name));
        let text = if by_name { plain.clone() } else { gate::render_caddyfile(&st.name, &routes) };
        // (the first line is our own remark, and its words have changed since the file was written)
        fn rules(text: &str) -> &str { text.split_once('\n').map_or(text, |t| t.1) }
        let waits = text != plain && was.as_deref().map(rules) == Some(rules(&plain)) && self.gate_carries(st).await;
        if self.gateaddr.set_waits(&st.name, waits) { tracing::info!("gate {}: an answer is under way — the gate will read the file with the addresses of the providers when it is free", st.gate_name()); }
        if waits { return Ok(()) }
        let Some(why) = self.gate_reads(st, &dir, &text, self.gate_told_next(&told, plan, &providers), restart).await? else { return Ok(()) };
        if !by_name {
            let now = self.gates_told().remove(&st.name).unwrap_or_default();
            if self.gate_reads(st, &dir, &plain, self.gate_told_next(&now, Default::default(), &providers), restart).await?.is_none() {
                self.gateaddr.set_by_name(&st.name);
                return self.store.event("gate", &st.name, &t!("the gate did not accept the file with the addresses of the providers — the providers stay in it by name: {why}"));
            }
        }
        if let Some(was) = was { gate::write_caddyfile(&dir, &was)?; }
        self.gate_tell(&st.name, Some(told))?;
        // new addresses are offered again anyway, because they are not in the file; what the owner has changed, for this
        if restart { self.gateaddr.set_owes(&st.name, true); }
        if !self.gateaddr.news(&st.name, Some(&why)) { return Ok(()) }
        self.store.event("gate", &st.name, &t!("the gate did not accept the new configuration, the former one stays in use: {why}"))
    }

    /// One file offered to the gate: None — it reads it, or will: when it starts, or when it is asked again
    /// (`gates_follow`). Some — Caddy does not take it, and why. What the gate is told of the addresses is written down
    /// before the file is, and that it reads them — after it said so.
    async fn gate_reads(&self, st: &ProjectState, dir: &std::path::Path, text: &str, next: crate::gateaddr::Told, restart: bool) -> Result<Option<String>> {
        let name = st.gate_name();
        let told = self.gates_told().remove(&st.name).unwrap_or_default();
        let read = crate::gateaddr::Told { unread: false, ..next };
        if !told.unread && std::fs::read_to_string(dir.join("Caddyfile")).is_ok_and(|t| t == text) {
            if told != read { self.gate_tell(&st.name, Some(read))?; }
            self.gateaddr.well(&st.name);
            return Ok(None);
        }
        self.gate_tell(&st.name, Some(crate::gateaddr::Told { unread: true, ..read.clone() }))?;
        gate::write_caddyfile(dir, text)?;
        // one that does not run reads the file when it starts
        if self.docker.container_state(&name).await?.as_deref() == Some("running") {
            let (deaf, why) = match self.docker.reload_gate(&name).await {
                Ok(Reloaded::Yes) => (false, None),
                Ok(Reloaded::Refused(why)) => return Ok(Some(self.gate_words(&why))),
                Ok(Reloaded::NoAdmin(why)) => (true, Some(t!("Caddy takes no commands: {why}"))),
                Err(e) => (false, Some(format!("{e:#}"))),
            };
            if let Some(why) = why.map(|w| self.gate_words(&w)) {
                if !restart { bail!("{why}") }
                let first = self.gateaddr.set_owes(&st.name, true);
                if first && !deaf { tracing::warn!("gate {name}: {why} — will ask once more at the next pass"); return Ok(None) }
                tracing::warn!("gate {name}: {why} — restarting the container");
                if let Err(e) = self.docker.restart_container(&name).await { tracing::warn!("gate {name}: could not restart it: {e:#} — once more at the next pass"); return Ok(None) }
            }
        }
        self.gateaddr.well(&st.name);
        self.gate_tell(&st.name, Some(read))?;
        Ok(None)
    }

    /// Whether something goes through a gate now. What cannot be told counts as "yes", and is said once; one that does not run
    /// carries nothing.
    async fn gate_carries(&self, st: &ProjectState) -> bool {
        let name = st.gate_name();
        let n = match self.docker.container_state(&name).await {
            Ok(Some(s)) if s == "running" => self.docker.gate_requests(&name).await,
            Ok(_) => return false,
            Err(e) => Err(e),
        };
        n.map_err(|e| if self.gateaddr.news(&st.name, Some(&format!("{e:#}"))) { tracing::warn!("gate {name}: cannot tell whether an answer goes through it — the file stays as it was: {e:#}"); }).map_or(true, |n| n > 0)
    }

    /// The gate asked to read the file it has — once more changes nothing in Caddy. Only one that takes no commands is
    /// restarted.
    async fn reload_gate(&self, st: &ProjectState) {
        let name = st.gate_name();
        let bad = match self.docker.reload_gate(&name).await {
            Ok(Reloaded::Yes) => return,
            Ok(Reloaded::NoAdmin(_)) => match self.docker.restart_container(&name).await { Ok(()) => return, Err(e) => format!("could not restart it: {e:#}") },
            Ok(Reloaded::Refused(why)) => why,
            Err(e) => format!("{e:#}"),
        };
        tracing::warn!("reload gate {name}: {}", self.gate_words(&bad));
    }

    /// Words of a gate's Caddy for the log and the events: short, and without the providers' keys its file holds.
    fn gate_words(&self, text: &str) -> String {
        let text = self.external_keys().unwrap_or_default().values().fold(text.trim().to_string(), |t, k| t.replace(k.as_str(), "•••"));
        text.chars().take(300).collect()
    }

    pub async fn project_delete(&self, name: &str) -> Result<()> {
        let _g = self.lock.lock().await;
        let Some(st) = self.store.get_project(name)? else { bail!(said!("project {name} not found")) };
        // reverse order: revoke → workspace → gate →
        // networks
        for g in self.store.list_grants(Some(name))? {
            self.revoke_inner(&st, &g.capability).await.ok();
        }
        if let Some(id) = st.coder_workspace_id {
            if let Some(ws) = self.coder.workspace(id).await? {
                if ws.simple_status() != "deleted" {
                    let b = self.coder.build(id, "delete").await?;
                    self.coder.wait_build(b.id, 300).await?;
                    self.store.event("workspace", name, t!("the workspace was deleted"))?;
                }
            }
        }
        self.docker.remove_container(&st.gate_name()).await?;
        self.docker.remove_network(&st.macvlan_network()).await?;
        self.incus.delete_network(&st.incus_network()).await?;
        let _ = std::fs::remove_dir_all(self.cfg.gates_dir().join(name));
        self.gate_tell(name, None)?;
        self.gateaddr.forget(name);
        let _ = std::fs::remove_dir_all(self.cfg.projects_dir().join(name));
        self.store.delete_project(name)?;
        // its chain goes with it
        self.ws_net_soon();
        // after the project is gone (a seed under way then records nothing for it): where accounts were handed and whether
        // its workspace was read are forgotten, so a project made again under this name starts clean
        self.handed_forget_project(name)?;
        self.store.event("project", name, t!("the project was deleted"))?;
        Ok(())
    }

    pub async fn workspace_transition(&self, name: &str, transition: &str) -> Result<ProjectView> { self.workspace_transition_as(name, transition, true).await }

    /// `update` false — a start that leaves a template that is behind as it is: the host's wake of a stopped workspace for the
    /// owner's message (the "Agents" service, its botwake.rs: `?template=keep` of the route) goes on the version the workspace
    /// has — an update is the owner's to see happen, at his own start. A start of a workspace that is coming up — a build of a
    /// start under way (`pending`, `starting`) — or that runs orders nothing of Coder: its view, as it is. Coder would refuse a
    /// second build while one is active (409), and the owner's start, the host's wake and the apps' meet here: a second start
    /// is harmless whoever sends it.
    pub async fn workspace_transition_as(&self, name: &str, transition: &str, update: bool) -> Result<ProjectView> {
        let Some(st) = self.store.get_project(name)? else { bail!(said!("project {name} not found")) };
        let id = st.coder_workspace_id.ok_or_else(|| anyhow!(said!("project {name} has no workspace")))?;
        let ws = self.coder.workspace(id).await?;
        if transition == "start" && ws.as_ref().is_some_and(|w| match w.simple_status().as_str() { "running" | "starting" => true, "pending" => w.latest_build.transition == "start", _ => false }) {
            self.store.event("workspace", name, t!("start: it is already running or starting — no new build was ordered"))?;
            return self.project_view(&st).await;
        }
        // start of a lagging workspace — right away on the current version of its template (like `coder update`): new
        // extensions, the agent runner and cloud-init of new instances arrive without a separate step. Parameters — from
        // the spec, as at creation.
        let latest = match ws {
            Some(ws) if transition == "start" && ws.outdated => ws.template_active_version_id,
            _ => None,
        };
        let kept = latest.is_some() && !update;
        let latest = latest.filter(|_| update);
        let b = match latest {
            Some(v) => self.coder.build_on_version(id, transition, v, &self.rich_params(&st)).await?,
            None => self.coder.build(id, transition).await?,
        };
        let note = if latest.is_some() { t!(" (updating to the current version of the template)") } else if kept { t!(" (the template is behind — not updated: a start without an update)") } else { "" };
        self.store.event("workspace", name, &format!("{transition}: build {}{note}", b.id))?;
        if transition == "start" {
            self.push_env_when_running(st.clone());
        }
        // the rules do not depend on the workspace running, but a start is the moment to make sure they are in place
        self.ws_net_soon();
        self.project_view(&st).await
    }

    /// The container comes up asynchronously after start, and the grants may have changed while the workspace was
    /// stopped (a push on grant into a stopped instance is impossible): place the env contract as soon as Incus
    /// reports running.
    fn push_env_when_running(&self, st: ProjectState) {
        let s = self.clone();
        tokio::spawn(async move {
            let inst = s.workspace_instance(&st.name).await;
            for _ in 0..90 {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if s.incus.instance_running(&inst).await.unwrap_or(false) {
                    if s.push_workspace_env(&st).await {
                        let _ = s.store.event("workspace", &st.name, t!("env capabilities written after the start"));
                    }
                    return;
                }
            }
            tracing::warn!("{}: the instance {inst} did not come up in 3 minutes — env capabilities not written", st.name);
        });
    }

    pub async fn projects(&self) -> Result<Vec<ProjectView>> {
        let mut out = Vec::new();
        for st in self.store.list_projects()? {
            out.push(self.project_view(&st).await?);
        }
        // owner's servers in the same list, kind: host
        for h in self.store.list_hosts()? { out.push(self.host_project_view(&h)); }
        Ok(out)
    }
    pub async fn project(&self, name: &str) -> Result<ProjectView> {
        if let Some(h) = self.store.get_host(name)? { return Ok(self.host_project_view(&h)); }
        let st = self.store.get_project(name)?.ok_or_else(|| anyhow!(said!("project {name} not found")))?;
        self.project_view(&st).await
    }

    pub(crate) async fn project_view(&self, st: &ProjectState) -> Result<ProjectView> {
        let base = &self.cfg.project_subnet_base;
        let gate_status = self.docker.container_state(&st.gate_name()).await.unwrap_or(None).unwrap_or_else(|| "missing".into());
        let grants = self.store.list_grants(Some(&st.name))?;
        let apps = self.store.list_apps()?;
        let missing = st.spec.capabilities.iter().filter(|c| !apps.iter().any(|a| a.manifest.provides.contains(c))).cloned().collect();
        let workspace = match (st.coder_workspace_id, self.cfg.coder_token.is_empty()) {
            (Some(id), false) => match self.coder.workspace(id).await {
                Ok(Some(ws)) => {
                    let inst = self.incus.instances().await.unwrap_or_default();
                    let mine = ws.instance_name().and_then(|n| inst.into_iter().find(|i| i.name == n));
                    let public = self.cfg.coder_public_url();
                    let agent = ws.agent();
                    Some(WorkspaceView {
                        id: ws.id,
                        name: ws.name.clone(),
                        status: ws.simple_status(),
                        agent_status: agent.map(|a| if a.lifecycle_state.is_empty() { a.status.clone() } else { format!("{}/{}", a.status, a.lifecycle_state) }),
                        instance: mine.as_ref().map(|i| i.name.clone()),
                        ip: mine.as_ref().and_then(|i| i.ip.clone()),
                        apps: agent
                            .map(|a| {
                                a.apps
                                    .iter()
                                    .map(|app| WorkspaceApp {
                                        slug: app.slug.clone(),
                                        display_name: if app.display_name.is_empty() { app.slug.clone() } else { app.display_name.clone() },
                                        url: format!("{public}/@{}/{}.{}/apps/{}/", ws.owner_name, ws.name, a.name, app.slug),
                                        health: app.health.clone(),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                        url: format!("{public}/@{}/{}", ws.owner_name, ws.name),
                        memory: self.memory_view(&st.name),
                    })
                }
                Ok(None) => None,
                Err(e) => Some(WorkspaceView { id, name: st.name.clone(), status: format!("unknown: {e}"), agent_status: None, instance: None, ip: None, apps: vec![], url: self.cfg.coder_public_url(), memory: None }),
            },
            _ => None,
        };
        let mut grant_env = std::collections::BTreeMap::new();
        for g in &grants {
            grant_env.insert(g.capability.clone(), self.store.list_secret_keys(&format!("project:{}:{}", st.name, g.capability))?);
        }
        let mut available: Vec<String> = apps.iter().flat_map(|a| a.manifest.provides.iter().cloned()).collect();
        available.sort();
        available.dedup();
        let mut providers: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for a in &apps {
            for c in &a.manifest.provides { providers.entry(c.clone()).or_default().push(a.name.clone()); }
        }
        for v in providers.values_mut() { v.sort(); }
        let net = Some(self.ws_net_project_view(st, &grants, &apps));
        Ok(ProjectView {
            name: st.name.clone(),
            kind: "workspace".into(),
            spec: st.spec.clone(),
            network: st.incus_network(),
            subnet: st.subnet(base),
            gate: ComponentHealth { name: st.gate_name(), status: gate_status, detail: Some(st.gate_ip(base)) },
            workspace,
            grants,
            missing_capabilities: missing,
            grant_env,
            available_capabilities: available,
            providers,
            agents: self.agents.cache.read().unwrap().get(&st.name).cloned(),
            net,
        })
    }

    // =====================================================================
    // Apps (App Runtime = Komodo)
    // =====================================================================

    pub async fn apps(&self) -> Result<Vec<AppView>> {
        let installed = self.store.list_apps()?;
        let grants = self.store.list_grants(None)?;
        // stack states — one request to Komodo, not one per app
        let states = if installed.is_empty() { Default::default() } else { self.komodo.states().await.unwrap_or_default() };
        let by_name: HashMap<&str, &AppState> = installed.iter().map(|a| (a.name.as_str(), a)).collect();
        let state_of = |a: &AppState| if a.manifest.kind == AppKind::External { Some(self.external_state_cached(&a.name)) } else { states.get(&a.name).cloned() };
        let catalog = self.catalog()?;
        let mut out = Vec::new();
        for m in &catalog {
            let inst = by_name.get(m.name.as_str()).copied();
            out.push(self.app_view_with(m, inst, &grants, inst.and_then(state_of))?);
        }
        // an installed app whose catalog entry cannot be read or is gone stays in the list, from the manifest stored with it
        // and flagged — it runs, and the owner must still see it, change what it may access and remove it
        let listed: std::collections::HashSet<&str> = catalog.iter().map(|m| m.name.as_str()).collect();
        let mut broken = false;
        for st in installed.iter().filter(|a| !listed.contains(a.name.as_str())) {
            let mut v = self.app_view_with(&st.manifest, Some(st), &grants, state_of(st))?;
            v.catalog_broken = true;
            out.push(v);
            broken = true;
        }
        if broken { out.sort_by(|a, b| a.name.cmp(&b.name)); }
        Ok(out)
    }

    /// One app (card, 🔑 in the window) — without walking the whole
    /// catalog.
    pub async fn app(&self, name: &str) -> Result<AppView> {
        let (m, broken) = self.manifest_or_installed(name)?;
        let inst = self.store.get_app(name)?;
        let grants = self.store.list_grants(None)?;
        let mut v = self.app_view(&m, inst.as_ref(), &grants).await?;
        v.catalog_broken = broken;
        Ok(v)
    }

    async fn app_view(&self, m: &AppManifest, inst: Option<&AppState>, grants: &[Grant]) -> Result<AppView> {
        let state = match inst {
            Some(a) if a.manifest.kind == AppKind::External => Some(self.external_state_probe(a).await),
            Some(_) => self.komodo.status(&m.name).await.ok().flatten().map(|s| s.state),
            None => None,
        };
        self.app_view_with(m, inst, grants, state)
    }

    fn app_view_with(&self, m: &AppManifest, inst: Option<&AppState>, grants: &[Grant], state: Option<String>) -> Result<AppView> {
        let mut manifest = inst.map(|a| a.manifest.clone()).unwrap_or(m.clone());
        // open mode and login data — current ones from the catalog; the user's choice on top of the mode (kv app.open.<name>)
        manifest.route.open = m.route.open;
        manifest.login = m.login.clone();
        manifest.recommended = m.recommended.clone();
        // (… and the translations of both: an app installed before them has none of its own)
        manifest.i18n = m.i18n.clone();
        if let Some(v) = self.store.get_kv(&format!("app.open.{}", m.name))?.and_then(|v| v.as_str().map(|s| s.to_string())) {
            manifest.route.open = if v == "newtab" { OpenMode::Newtab } else { OpenMode::Iframe };
        }
        if manifest.kind == AppKind::External { manifest.route.open = OpenMode::Newtab; } // a foreign site will not open in an iframe
        let mut settings_values = std::collections::BTreeMap::new();
        // the settings that hide their value, once — not every setting for every variable
        let hidden: std::collections::HashSet<&str> = manifest.settings.iter().filter(|f| matches!(f.get("type").and_then(|t| t.as_str()), Some("password" | "random"))).filter_map(|f| f.get("env").and_then(|e| e.as_str())).collect();
        for (k, spec) in &manifest.env {
            let secret = matches!(spec, EnvSpec::Generate { .. }) || hidden.contains(k.as_str());
            let v = self.store.get_secret(&format!("app:{}", manifest.name), k)?.unwrap_or_else(|| match spec { EnvSpec::Literal(s) => s.clone(), _ => String::new() });
            settings_values.insert(k.clone(), if secret && !v.is_empty() { "••••••".into() } else { v });
        }
        let links = self.store.list_links()?;
        let (host_access, host_access_accepted, host_access_legacy) = self.host_access_view(m, inst, &links)?;
        let docker_access = self.docker_access(m, inst, &host_access)?;
        let link_env: std::collections::BTreeMap<String, String> = if inst.is_some() {
            self.link_env(m)?.into_iter().map(|(k, v)| { let secret = ["KEY", "TOKEN", "PASSWORD", "SECRET"].iter().any(|w| k.contains(w)); (k, if secret && !v.is_empty() { "••••••".into() } else { v }) }).collect()
        } else { Default::default() };
        Ok(AppView {
            has_note: !self.store.list_secret_keys(&format!("note:{}", m.name))?.is_empty(),
            links_to: links.iter().filter(|l| l.consumer == m.name).map(|l| l.provider.clone()).collect(),
            links_from: links.iter().filter(|l| l.provider == m.name).map(|l| l.consumer.clone()).collect(),
            shared_net: self.is_shared(&m.name)?,
            internal_url: inst.filter(|a| a.manifest.kind != AppKind::External).map(internal_url),
            link_env,
            name: m.name.clone(),
            url: inst.and_then(|a| self.app_url(a)),
            port: inst.and_then(|a| a.port),
            installed: inst.is_some(),
            state,
            granted_to: grants.iter().filter(|g| g.app == m.name).map(|g| g.project.clone()).collect(),
            manifest,
            settings_values,
            host_access,
            host_access_accepted,
            host_access_legacy,
            docker_access,
            catalog_broken: false,
        })
    }

    /// Where the owner opens the app. None for an app installed with `route.mode: path`: the edge does not serve it any more ,
    /// and its old address `https://<host>/apps/<name>/` is the control panel's own — a link there opens the panel.
    pub(crate) fn app_url(&self, a: &AppState) -> Option<String> {
        if a.manifest.kind == AppKind::External {
            return Some(self.external_target(a).map(|(u, _)| u).unwrap_or_default());
        }
        match a.manifest.route.mode {
            RouteMode::Path => None,
            RouteMode::Port => Some(format!("https://{}:{}/", self.cfg.edge_host, a.port.unwrap_or(0))),
            RouteMode::Host => Some(format!("https://{}.{}/", a.name, self.cfg.edge_host)),
        }
    }

    /// Address and key of an external provider from its settings: `https://host[:port]` without a path (Caddy does not accept
    /// a path in an upstream).
    pub(crate) fn external_target(&self, a: &AppState) -> Result<(String, Option<String>)> {
        let spec = a.manifest.external.as_ref().ok_or_else(|| anyhow!(said!("{}: type external without an external section", a.name)))?;
        let scope = format!("app:{}", a.name);
        let raw = self
            .store
            .get_secret(&scope, &spec.url_env)?
            .filter(|v| !v.trim().is_empty())
            .or_else(|| match a.manifest.env.get(&spec.url_env) { Some(EnvSpec::Literal(s)) if !s.is_empty() => Some(s.clone()), _ => None })
            .ok_or_else(|| anyhow!(said!("{}: the address is not set ({})", a.name, spec.url_env)))?;
        let url = normalize_external_url(&raw)?;
        let key = match &spec.key_env { Some(k) => self.store.get_secret(&scope, k)?.filter(|v| !v.trim().is_empty()), None => None };
        Ok((url, key))
    }

    /// Does the external provider answer? Any HTTP status means "available" (401 without a key too), a
    /// connection/TLS/DNS error — no.
    async fn external_reachable(&self, a: &AppState) -> Result<String> {
        let (url, key) = self.external_target(a)?;
        let path = a.manifest.external.as_ref().and_then(|e| e.check_path.clone()).unwrap_or_else(|| "/".into());
        // a redirect is an answer too, and is not followed
        let client = crate::agentd::http_client(std::time::Duration::from_secs(5));
        let mut req = client.get(format!("{url}{path}"));
        if let Some(k) = &key { req = req.bearer_auth(k).header("x-api-key", k); }
        let r = req.send().await.map_err(|e| anyhow!("{url}{path}: {e}"))?;
        Ok(format!("HTTP {}", r.status().as_u16()))
    }

    /// External provider state for the card: a live check, the result is cached for the Store list.
    async fn external_state_probe(&self, a: &AppState) -> String {
        let state = match self.external_reachable(a).await {
            Ok(_) => "running",
            Err(e) => { tracing::warn!("external provider {}: {e:#}", a.name); "unreachable" }
        };
        let _ = self.store.put_kv(&format!("app.external.state.{}", a.name), &serde_json::Value::String(state.into()));
        state.to_string()
    }
    fn external_state_cached(&self, name: &str) -> String {
        self.store.get_kv(&format!("app.external.state.{name}")).ok().flatten().and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "running".into())
    }

    /// External provider: nothing is started — check the address and reachability from the server, record the state, issue pending
    /// grants.
    async fn external_install(&self, name: &str, m: &AppManifest) -> Result<AppView> {
        let now = store::now();
        let mut st = self.store.get_app(name)?.unwrap_or(AppState { name: name.to_string(), manifest: m.clone(), port: None, komodo_stack_id: None, installed_at: now });
        st.manifest = m.clone();
        let (url, key) = self.external_target(&st)?;
        let probe = self.external_reachable(&st).await.with_context(|| said!("{name}: the external address {url} cannot be reached from the server"))?;
        self.store.upsert_app(&st)?;
        self.store.put_kv(&format!("app.external.state.{name}"), &serde_json::Value::String("running".into()))?;
        self.store.event("app", name, &t!("external provider {url} ({probe}{})", if key.is_some() { t!(", the key is set") } else { t!(", without a key") }))?;
        for p in self.store.list_projects()? {
            for cap in &p.spec.capabilities {
                if m.provides.contains(cap) && !self.store.list_grants(Some(&p.name))?.iter().any(|g| &g.capability == cap) {
                    self.grant_inner(&p, cap, &st).await?;
                    self.render_gate(&p).await?;
                }
            }
        }
        // grants kept from an earlier install of this provider may still hold its key in their env
        if let Err(e) = self.mask_gate_keys().await { tracing::warn!("the key of the llm provider in the environment of projects: {e:#}"); }
        self.app(name).await
    }

    /// install(manifest, env): core network → env from the secret store → CreateStack/UpdateStack + DeployStack → edge
    /// route.
    pub async fn app_install(&self, name: &str) -> Result<AppView> {
        let _g = self.lock.lock().await;
        let m = self.manifest(name)?;
        refuse_path_route(&m)?;
        for req in &m.requires {
            let apps = self.store.list_apps()?;
            if !apps.iter().any(|a| a.manifest.provides.contains(req)) {
                bail!(said!("{name} requires the capability {req}: install an app that provides it"));
            }
        }
        if m.kind == AppKind::External {
            return self.external_install(name, &m).await;
        }
        let now = store::now();
        let mut st = self.store.get_app(name)?.unwrap_or(AppState { name: name.to_string(), manifest: m.clone(), port: None, komodo_stack_id: None, installed_at: now });
        st.manifest = m.clone();
        if m.route.mode == RouteMode::Port && st.port.is_none() {
            st.port = Some(self.alloc_port(m.route.port)?);
        }
        // 0. the compose that goes to Komodo, looked at by the host-access gate before anything is created or written
        let compose = self.compose_text(&m)?;
        self.host_access_gate(&m, &compose, &self.app_env_dry(&m, st.port, None, None)?)?;
        // 0b. the name is not a compose project of the host's own: the stack would land in it, and the app's Docker view would
        // show that project's containers
        self.app_name_free(name).await?;
        // 1. app network — created by the core
        let net = st.network();
        self.docker.ensure_bridge_network(&net, HashMap::from([("cloudos.app".into(), name.to_string())])).await?;
        // (an app that reads Docker gets its own view of the core, not the old shared proxy and its network)
        // 2. app data
        let data_dir = self.cfg.apps_data_dir.join(name);
        ensure_data_dir(&data_dir)?;
        // 3. env: generated → secret store (once), literal — as is
        let env_pairs = self.app_env(&m, st.port)?;
        // directories under bind volumes (${APP_DATA_DIR}/…) must exist before `compose up` (Docker does not create the device for
        // driver_opts bind) and belong to the container user (appdata.rs: the image's user:/PUID/USER, otherwise 1000:1000 as in
        // Umbrel/Runtipi)
        for n in self.prepare_data_dirs(name, &compose, &env_pairs).await? { self.store.event("app", name, &t!("data directory {n}"))?; }
        // 3b. the gate once more on exactly what is handed over — the env with its generated secrets, after the directories
        // were made — and the env text it goes with
        let handover = self.host_access_handover(&m, &compose, &env_pairs)?;
        // 4. Komodo; an app that reads Docker finds its view listening when its container starts
        self.deploy_prepare(&m, &compose).await?;
        match (&st.komodo_stack_id, self.komodo.get_stack(name).await?) {
            (Some(id), Some(_)) => self.komodo.update_stack(id, &handover, "").await?,
            (_, Some(existing)) => {
                let id = existing.get("_id").and_then(|i| i.get("$oid")).and_then(|o| o.as_str()).unwrap_or_default().to_string();
                self.komodo.update_stack(&id, &handover, "").await?;
                st.komodo_stack_id = Some(id);
            }
            _ => st.komodo_stack_id = Some(self.komodo.create_stack(name, &handover, "").await?),
        }
        self.store.upsert_app(&st)?;
        // the views of the other apps that see "the installed apps" see this one from now on
        self.docker_views_sync().await;
        self.komodo.deploy(name).await?;
        self.docker_view_deployed(&m, &compose).await?;
        self.store.event("app", name, t!("the deploy has started"))?;
        self.spawn_watch(name);
        let status = self.komodo.wait_running(name, 240).await?;
        self.store.event("app", name, &t!("the stack is running, services: {}", status.services.len()))?;
        // Komodo considers the stack running even if the container is in a crash loop — check health from the
        // manifest from the host
        if let Some(h) = &m.health {
            self.wait_health(&st, h, 90).await.with_context(|| said!("{name}: health {h} did not pass; logs: cloudd app logs {name}"))?;
            self.store.event("app", name, "health OK")?;
        }
        // 5. edge route: edge Caddy joins the app network and reloads its config
        self.docker.connect(&net, &self.cfg.edge_container).await?;
        self.reload_edge().await?;
        self.store.event("app", name, &t!("route {}", self.app_url(&st).unwrap_or_default()))?;
        // 6. if projects were waiting for this
        // capability — grant it
        for p in self.store.list_projects()? {
            for cap in &p.spec.capabilities {
                if m.provides.contains(cap) && !self.store.list_grants(Some(&p.name))?.iter().any(|g| &g.capability == cap) {
                    self.grant_inner(&p, cap, &st).await?;
                    self.render_gate(&p).await?;
                }
            }
        }
        self.app(name).await
    }

    /// uninstall: revoke at the projects → edge route → DestroyStack/DeleteStack → network → record (the data in tank/apps
    /// stays). Remove the app. `purge` — together with the data in tank/apps, secrets, notes and overrides; otherwise all of
    /// it is kept and a reinstall brings the app back with the same passwords.
    pub async fn app_remove(&self, name: &str, purge: bool) -> Result<()> {
        let _g = self.lock.lock().await;
        let Some(st) = self.store.get_app(name)? else { bail!(said!("app {name} is not installed")) };
        let external = st.manifest.kind == AppKind::External;
        let dependents: Vec<String> = self
            .store
            .list_apps()?
            .into_iter()
            .filter(|a| a.name != name && a.manifest.requires.iter().any(|r| st.manifest.provides.contains(r)))
            .map(|a| a.name)
            .collect();
        if !dependents.is_empty() {
            bail!(said!("these depend on {name}: {} — remove them first", dependents.join(", ")));
        }
        if !external && self.backup_config().enabled {
            match crate::backup::snapshot_of(&["tank/apps"], &format!("pre-remove-{name}")).await { Ok(s) => self.store.event("app", name, &t!("snapshot before the removal: {s}"))?, Err(e) => tracing::warn!("snapshot before the removal of {name}: {e:#}") }
        }
        let links = self.store.list_links()?;
        let consumers: Vec<String> = links.iter().filter(|l| l.provider == name).map(|l| l.consumer.clone()).collect();
        if !consumers.is_empty() {
            bail!(said!("connected to {name}: {} — disconnect them first", consumers.join(", ")));
        }
        for l in links.iter().filter(|l| l.consumer == name) {
            self.store.delete_secrets(&format!("link:{}:{}", l.consumer, l.provider))?;
            self.store.delete_link(&l.consumer, &l.provider)?;
        }
        for g in self.store.list_grants(None)?.into_iter().filter(|g| g.app == name) {
            if let Some(p) = self.store.get_project(&g.project)? {
                self.revoke_inner(&p, &g.capability).await.ok();
                self.render_gate(&p).await.ok();
            }
        }
        if !external {
            self.docker.disconnect(&st.network(), &self.cfg.edge_container).await.ok();
            if self.komodo.get_stack(name).await?.is_some() {
                self.komodo.destroy(name).await?;
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                if let Some(id) = &st.komodo_stack_id {
                    self.komodo.delete_stack(id).await?;
                }
            }
            // the network may have vanished during an interrupted previous attempt — deletion must be
            // carried through
            if let Err(e) = self.docker.remove_network(&st.network()).await {
                tracing::warn!("network {}: {e:#}", st.network());
            }
        }
        self.store.put_kv(&format!("app.external.state.{name}"), &serde_json::Value::Null)?;
        self.store.delete_app(name)?;
        // its Docker view stops (the directory goes only with purge); the others' "installed apps" lose it
        self.docker_view_forget(name, purge).await?;
        self.reload_edge().await?;
        if purge {
            validate_name(name)?;
            self.store.delete_secrets(&format!("app:{name}"))?;
            self.store.put_kv(&format!("app.open.{name}"), &serde_json::Value::Null)?;
            self.store.put_kv(&format!("app.shared.{name}"), &serde_json::Value::Null)?;
            // what the owner accepted from the host goes too; without purge it stays, as the passwords do
            self.store.put_kv(&format!("app.hostaccess.{name}"), &serde_json::Value::Null)?;
            self.host_access_forget(name);
            self.store.delete_secrets(&format!("note:{name}"))?;
            let dir = self.cfg.apps_data_dir.join(name);
            if dir.exists() {
                let root = self.cfg.apps_data_dir.canonicalize()?;
                if !dir.canonicalize()?.starts_with(&root) {
                    bail!(said!("the data directory {} is outside {}", dir.display(), root.display()));
                }
                std::fs::remove_dir_all(&dir).with_context(|| said!("deleting {}", dir.display()))?;
            }
            for f in ["user.env", "compose.override.yaml"] {
                let _ = std::fs::remove_file(self.cfg.store_dir().join(name).join(f));
            }
            self.store.event("app", name, t!("removed completely: the data, the secrets and the overrides"))?;
        } else {
            self.store.event("app", name, t!("removed (the data in tank/apps and the passwords are kept)"))?;
        }
        Ok(())
    }

    /// How to open the app in Desktop: in a window (iframe) or a new tab — the user's choice over the manifest.
    pub fn app_set_open(&self, name: &str, open: &str) -> Result<()> {
        self.manifest(name)?;
        if !matches!(open, "iframe" | "newtab") { bail!(said!("the name in open: iframe | newtab")); }
        self.store.put_kv(&format!("app.open.{name}"), &serde_json::Value::String(open.into()))
    }

    /// App settings (the catalog's form_fields): save the values and, if installed, redeploy the stack.
    pub async fn app_configure(&self, name: &str, values: std::collections::BTreeMap<String, String>) -> Result<AppView> {
        let _g = self.lock.lock().await;
        let m = self.manifest(name)?;
        let scope = format!("app:{name}");
        if let Some(k) = values.keys().find(|k| !m.env.contains_key(*k)) {
            bail!(said!("{name}: the variable {k} is not declared in the manifest"));
        }
        // a value the installer would hand to Compose as something else is refused before it is saved, installed or not
        // (R-3); a masked secret keeps the stored value
        let typed: Vec<(String, String)> = values.iter().filter(|(_, v)| v.as_str() != "••••••").map(|(k, v)| (k.clone(), v.clone())).collect();
        self.host_access_env_check(&m, &typed)?;
        // an installed app deploys with these values now: the host-access gate looks at that deploy before any value is
        // saved
        let compose = match self.store.get_app(name)? {
            Some(st) if st.manifest.kind != AppKind::External => { let c = self.compose_text(&m)?; self.host_access_gate(&m, &c, &self.app_env_dry(&m, st.port, Some(&values), None)?)?; Some(c) }
            _ => None,
        };
        for (k, v) in &values {
            if v == "••••••" {
                continue;
            }
            self.store.put_secret(&scope, k, v)?;
        }
        self.host_access_forget(name);
        if let Some(st) = self.store.get_app(name)? {
            if st.manifest.kind == AppKind::External {
                let mut st = st;
                st.manifest = m.clone();
                let (url, _) = self.external_target(&st)?;
                let probe = self.external_reachable(&st).await.with_context(|| said!("{name}: the external address {url} cannot be reached from the server"))?;
                self.store.upsert_app(&st)?;
                self.store.put_kv(&format!("app.external.state.{name}"), &serde_json::Value::String("running".into()))?;
                for g in self.store.list_grants(None)?.into_iter().filter(|g| g.app == name) {
                    if let Some(p) = self.store.get_project(&g.project)? {
                        self.grant_inner(&p, &g.capability, &st).await?;
                        self.render_gate(&p).await?;
                    }
                }
                if let Err(e) = self.mask_gate_keys().await { tracing::warn!("the key of the llm provider in the environment of projects: {e:#}"); }
                self.store.event("app", name, &t!("the settings are applied: {url} ({probe}), the grants of projects are updated"))?;
                return self.app(name).await;
            }
            let env_pairs = self.app_env(&m, st.port)?;
            if let (Some(id), Ok(Some(_))) = (&st.komodo_stack_id, self.komodo.get_stack(name).await) {
                let compose = compose.as_deref().ok_or_else(|| anyhow!(said!("{name}: host access was not checked — the deployment is cancelled")))?;
                // the gate once more with the env as saved, on exactly the compose that goes
                let handover = self.host_access_handover(&m, compose, &env_pairs)?;
                self.deploy_prepare(&m, compose).await?;
                self.komodo.update_stack(id, &handover, "").await?;
                self.komodo.deploy(name).await?;
                self.docker_view_deployed(&m, compose).await?;
                self.komodo.wait_running(name, 240).await?;
                if let Some(h) = &m.health {
                    self.wait_health(&st, h, 90).await?;
                }
                self.store.event("app", name, t!("the settings are applied, the stack is redeployed"))?;
            }
        } else {
            self.store.event("app", name, t!("the settings are saved (they apply at the installation)"))?;
        }
        self.app(name).await
    }

    pub async fn app_logs(&self, name: &str, tail: u32) -> Result<String> {
        let st = self.store.get_app(name)?.ok_or_else(|| anyhow!(said!("app {name} is not installed")))?;
        if st.manifest.kind == AppKind::External { bail!(said!("{name}: an external service, the core has no logs of it")); }
        self.komodo.logs(name, &[st.manifest.endpoint.service.clone()], tail).await
    }

    /// health from the manifest: `http://<service>:<port>/path` → the same URL by the container IP in the app network (the host sees the
    /// bridge directly).
    async fn wait_health(&self, st: &AppState, health: &str, timeout_s: u64) -> Result<()> {
        let url = reqwest::Url::parse(health).context("health URL")?;
        let service = url.host_str().unwrap_or(&st.manifest.endpoint.service).to_string();
        let container = format!("{}-{service}-1", st.name);
        let client = crate::agentd::http_client(std::time::Duration::from_secs(3));
        let start = std::time::Instant::now();
        let mut last = crate::i18n::Said::default();
        loop {
            if let Ok(ip) = self.docker.container_ip(&container, &st.network()).await {
                let mut u = url.clone();
                let _ = u.set_host(Some(&ip));
                match client.get(u.clone()).send().await {
                    Ok(r) if health_up(r.status()) => return Ok(()),
                    Ok(r) => last = format!("HTTP {}", r.status()).into(),
                    Err(e) => last = e.to_string().into(),
                }
            } else {
                last = said!("the container {container} has no address in {}", st.network());
            }
            if start.elapsed().as_secs() > timeout_s {
                bail!(last);
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    }

    pub(crate) fn alloc_port(&self, wanted: Option<u16>) -> Result<u16> {
        let mut used = self.store.used_ports()?;
        used.extend(self.store.previews()?.iter().map(|p| p.edge_port));
        let (lo, hi) = self.cfg.app_port_range;
        let reserved = |p: u16| p == self.cfg.coder_port || p == self.cfg.agents_port;
        if let Some(p) = wanted {
            if !used.contains(&p) && !reserved(p) {
                return Ok(p);
            }
        }
        (lo..=hi).find(|p| !used.contains(p) && !reserved(*p)).ok_or_else(|| anyhow!(said!("there are no free ports for route: port")))
    }

    // =====================================================================
    // Grants
    // =====================================================================

    /// `app` — which of the installed providers to use (default — see default_provider); for an already granted capability a
    /// provider change removes the old grant (on_revoke hook, network) and issues a new one.
    pub async fn grant(&self, project: &str, capability: &str, app: Option<&str>) -> Result<ProjectView> {
        let _g = self.lock.lock().await;
        let mut st = self.store.get_project(project)?.ok_or_else(|| anyhow!(said!("project {project} not found")))?;
        let apps = self.store.list_apps()?;
        let providers: Vec<&AppState> = apps.iter().filter(|a| a.manifest.provides.contains(&capability.to_string())).collect();
        let app = match app {
            Some(n) => providers.iter().copied().find(|a| a.name == n).ok_or_else(|| anyhow!(said!("{n} is not installed or does not provide {capability}")))?,
            None => self.default_provider(capability, &apps)?.ok_or_else(|| anyhow!(said!("there is no installed app that provides {capability}")))?,
        };
        let old = self.store.list_grants(Some(project))?.into_iter().find(|g| g.capability == capability && g.app != app.name);
        if old.is_some() {
            self.revoke_inner(&st, capability).await?;
        }
        if let Err(e) = self.grant_inner(&st, capability, app).await {
            // the provider change failed (hook, network): bring back the previous one so the project is not
            // left without the capability
            if let Some(old) = &old {
                if let Some(prev) = apps.iter().find(|a| a.name == old.app) {
                    match self.grant_inner(&st, capability, prev).await {
                        Ok(()) => { let _ = self.store.event("grant", project, &t!("{capability}: could not change the provider to {}, {} stays", app.name, prev.name)); }
                        Err(e2) => tracing::error!("{project}/{capability}: could not go back to {} either: {e2:#}", prev.name),
                    }
                    self.render_gate(&st).await.ok();
                }
            }
            return Err(e);
        }
        if let Some(old) = &old {
            self.store.event("grant", project, &t!("{capability}: provider {} → {}", old.app, app.name))?;
        }
        if !st.spec.capabilities.iter().any(|c| c == capability) {
            st.spec.capabilities.push(capability.to_string());
            self.write_project_spec(&st.spec)?;
            self.store.upsert_project(&st)?;
        }
        self.render_gate(&st).await?;
        // the provider's published port is now the project's own; an external one is where its gate may go
        self.ws_net_soon();
        self.project_view(&st).await
    }
    pub async fn revoke(&self, project: &str, capability: &str) -> Result<ProjectView> {
        let _g = self.lock.lock().await;
        let mut st = self.store.get_project(project)?.ok_or_else(|| anyhow!(said!("project {project} not found")))?;
        self.revoke_inner(&st, capability).await?;
        st.spec.capabilities.retain(|c| c != capability);
        self.write_project_spec(&st.spec)?;
        self.store.upsert_project(&st)?;
        self.render_gate(&st).await?;
        self.ws_net_soon();
        self.project_view(&st).await
    }

    /// grant = the gate joins `<app>-net` + the `<cap>.gate` route (no restarts) + the provider's `on_grant` hook, whose
    /// result (KEY=VALUE) becomes project secrets and the capability's env contract in the workspace (2.5). Default
    /// capability provider: with several installed — the one other projects already get this capability through (a new
    /// project behaves like the rest: "everyone through llm"), on a tie — the first by name.
    fn default_provider<'a>(&self, capability: &str, apps: &'a [AppState]) -> Result<Option<&'a AppState>> {
        let mut candidates: Vec<&AppState> = apps.iter().filter(|a| a.manifest.provides.iter().any(|c| c == capability)).collect();
        if candidates.len() > 1 {
            let grants = self.store.list_grants(None)?;
            candidates.sort_by_key(|a| std::cmp::Reverse(grants.iter().filter(|g| g.capability == capability && g.app == a.name).count()));
        }
        Ok(candidates.into_iter().next())
    }

    async fn grant_inner(&self, st: &ProjectState, capability: &str, app: &AppState) -> Result<()> {
        if app.manifest.kind != AppKind::External {
            self.docker.connect(&app.network(), &st.gate_name()).await?;
        } else {
            self.ensure_egress(st).await?;
        }
        let scope = format!("project:{}:{capability}", st.name);
        if let Some(hook) = &app.manifest.hooks.on_grant {
            let out = self.run_hook(app, hook, st, capability).await.with_context(|| said!("on_grant {} for {}", app.name, st.name))?;
            // The gate inserts an External provider's key itself — the workspace gets a placeholder in its place (the hook
            // stays as it is: the owner's servers have no gate and need the real key, hosts.rs)
            let key = if app.manifest.kind == AppKind::External { self.external_target(app).ok().and_then(|(_, k)| k) } else { None };
            for (k, v) in mask_gate_key(parse_env(&out), key.as_deref()) {
                self.store.put_secret(&scope, &k, &v)?;
            }
        }
        // the capability address on the gate — always,
        // even without a hook
        self.store.put_secret(&scope, &format!("{}_URL", env_prefix(capability)), &format!("http://{capability}.gate"))?;
        self.store.put_grant(&Grant { project: st.name.clone(), capability: capability.to_string(), app: app.name.clone(), granted_at: store::now() })?;
        self.store.event("grant", &st.name, &format!("{capability} → {} (http://{capability}.gate)", app.name))?;
        self.push_workspace_env(st).await;
        Ok(())
    }
    async fn revoke_inner(&self, st: &ProjectState, capability: &str) -> Result<()> {
        let grants = self.store.list_grants(Some(&st.name))?;
        let Some(g) = grants.iter().find(|g| g.capability == capability) else { return Ok(()) };
        let app = self.store.get_app(&g.app)?;
        if let Some(app) = &app {
            if let Some(hook) = &app.manifest.hooks.on_revoke {
                if let Err(e) = self.run_hook(app, hook, st, capability).await {
                    tracing::warn!("on_revoke {} for {}: {e:#}", app.name, st.name);
                }
            }
            // the network may be disconnected only if no other grants of this project go through the same
            // app
            if app.manifest.kind != AppKind::External && !grants.iter().any(|o| o.capability != capability && o.app == g.app) {
                self.docker.disconnect(&app.network(), &st.gate_name()).await?;
            }
            // egress is needed while the project has at least one external
            // provider
            if app.manifest.kind == AppKind::External && !grants.iter().any(|o| o.capability != capability && self.is_external_app(&o.app)) {
                self.docker.disconnect(EGRESS_NET, &st.gate_name()).await?;
            }
        }
        self.store.delete_secrets(&format!("project:{}:{capability}", st.name))?;
        self.store.delete_grant(&st.name, capability)?;
        self.store.event("revoke", &st.name, &t!("{capability} was revoked"))?;
        self.push_workspace_env(st).await;
        Ok(())
    }

    /// An external provider lives outside the server, while the gate sits on the project macvlan, from where there is no
    /// path to the tailnet or the internet: for the duration of such grants the gate joins `cloudos-egress` (bridge, host
    /// NAT), which becomes its default gateway.
    async fn ensure_egress(&self, st: &ProjectState) -> Result<()> {
        self.docker.ensure_bridge_network(EGRESS_NET, HashMap::from([("cloudos.kind".into(), "egress".into())])).await?;
        self.docker.connect_gateway(EGRESS_NET, &st.gate_name(), 100).await.with_context(|| said!("{}: the way out for an external provider", st.gate_name()))
    }
    fn is_external_app(&self, name: &str) -> bool {
        matches!(self.store.get_app(name), Ok(Some(a)) if a.manifest.kind == AppKind::External)
    }
    fn has_external_grants(&self, project: &str) -> Result<bool> {
        Ok(self.store.list_grants(Some(project))?.iter().any(|g| self.is_external_app(&g.app)))
    }

    /// The migration of what grants stored before the placeholder: project variables equal to the key of their External
    /// provider become `GATE_KEY_PLACEHOLDER`, and the env of running workspaces is pushed again (a stopped one gets it at
    /// its start); so do the variables of the accounts made from a project gate (`mask_gate_account_keys`). Runs with
    /// reconcile at the core's start and after the provider's settings change; the caller holds the service lock. A key that
    /// is the placeholder itself changes nothing. Returns the projects changed.
    pub(crate) async fn mask_gate_keys(&self) -> Result<Vec<String>> {
        let keys = self.external_keys()?;
        if keys.is_empty() { return Ok(Vec::new()) }
        // accounts made from a project gate copied its variables: the same key goes there too
        let rewritten = self.mask_gate_account_keys(&keys)?;
        if !rewritten.is_empty() { tracing::info!("the key of the external llm provider was removed from the gate accounts: {}", rewritten.join(", ")); }
        let grants = self.store.list_grants(None)?;
        let is_project = |p: &str| matches!(self.store.get_project(p), Ok(Some(_))) && matches!(self.store.get_host(p), Ok(None));
        let secrets = |scope: &str| self.store.list_secret_keys(scope).unwrap_or_default().into_iter().filter_map(|k| self.store.get_secret(scope, &k).ok().flatten().map(|v| (k, v))).collect::<Vec<_>>();
        let rewrites = gate_key_rewrites(&grants, &keys, &is_project, &secrets);
        let mut projects: Vec<String> = Vec::new();
        for (project, scope, k) in &rewrites {
            self.store.put_secret(scope, k, GATE_KEY_PLACEHOLDER)?;
            if !projects.contains(project) { projects.push(project.clone()); }
        }
        for p in &projects {
            let Some(st) = self.store.get_project(p)? else { continue };
            self.push_workspace_env(&st).await;
            self.store.event("grant", p, t!("the model key in the environment of the workspace was replaced with a placeholder — the gate puts in the real key"))?;
        }
        if !projects.is_empty() { tracing::info!("the key of the external llm provider was removed from the environment of projects: {}", projects.join(", ")); }
        Ok(projects)
    }

    /// The keys of the External providers that have one: app name → key (the gate inserts it, a workspace never needs it).
    pub(crate) fn external_keys(&self) -> Result<HashMap<String, String>> {
        let mut keys = HashMap::new();
        for a in self.store.list_apps()?.into_iter().filter(|a| a.manifest.kind == AppKind::External) {
            if let Ok((_, Some(k))) = self.external_target(&a) { keys.insert(a.name.clone(), k); }
        }
        Ok(keys)
    }

    /// `mask_gate_keys` for the accounts made from a project gate (`gate_account_rewrites`); a `gate` account that points
    /// straight at a provider is left as it is and named in the log. Returns the accounts changed.
    fn mask_gate_account_keys(&self, keys: &HashMap<String, String>) -> Result<Vec<String>> {
        let accounts = self.accounts()?;
        let secrets = |scope: &str| self.store.list_secret_keys(scope).unwrap_or_default().into_iter().filter_map(|k| self.store.get_secret(scope, &k).ok().flatten().map(|v| (k, v))).collect::<Vec<_>>();
        let (rewrites, direct) = gate_account_rewrites(&accounts, keys, &secrets);
        for id in &direct { tracing::warn!("account {id}: this gate account leads straight to the provider, not through the project gate — the key in it is not touched; it is better deleted"); }
        let mut changed: Vec<String> = Vec::new();
        for (id, k) in &rewrites {
            self.store.put_secret(&format!("account:{id}"), k, GATE_KEY_PLACEHOLDER)?;
            if !changed.contains(id) { changed.push(id.clone()); }
        }
        for id in &changed { self.store.event("account", id, t!("the model key in the gate account was replaced with a placeholder — the gate puts in the real key"))?; }
        Ok(changed)
    }

    /// Provider hook: a script from the app's Store directory, executed on the host (cloudd sees app networks directly)
    /// with the app env (incl. generated secrets), PROJECT, CAPABILITY, APP_IP of the main service. stdout → KEY=VALUE.
    async fn run_hook(&self, app: &AppState, hook: &str, st: &ProjectState, capability: &str) -> Result<String> {
        self.run_hook_for(app, hook, &st.name, capability, &format!("http://{capability}.gate")).await
    }

    /// The same mechanics for app links: PROJECT=`app-<consumer>`, GATE_URL — the provider address inside Cloud OS.
    pub(crate) async fn run_hook_for(&self, app: &AppState, hook: &str, project: &str, capability: &str, gate_url: &str) -> Result<String> {
        let dir = self.cfg.store_dir().join(&app.name);
        let script = dir.join(hook);
        if !script.exists() {
            bail!(said!("hook {} not found", script.display()));
        }
        let mut env = self.app_env(&app.manifest, app.port)?;
        env.push(("PROJECT".into(), project.to_string()));
        env.push(("CAPABILITY".into(), capability.to_string()));
        env.push(("GATE_URL".into(), gate_url.to_string()));
        if app.manifest.kind != AppKind::External {
            let ip = self.docker.container_ip(&format!("{}-{}-1", app.name, app.manifest.endpoint.service), &app.network()).await?;
            env.push(("APP_IP".into(), ip));
        }
        let out = tokio::process::Command::new("bash")
            .arg(&script)
            .current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
            .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .output()
            .await?;
        if !out.status.success() {
            bail!(said!("{} ended with {}: {}", hook, out.status, String::from_utf8_lossy(&out.stderr).chars().take(500).collect::<String>()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// App env for the stack and hooks: service variables + manifest (generated — from the secret
    /// store).
    pub(crate) fn app_env(&self, m: &AppManifest, port: Option<u16>) -> Result<Vec<(String, String)>> { self.app_env_inner(m, port, None) }
    /// What `app_env` would give, written nowhere — the host-access gate looks at the next deploy before anything is saved
    /// : `settings` are values about to be saved over the stored ones (a masked secret keeps the stored value), `user_env`
    /// the text of a new `user.env`; a generated secret not stored yet stands as a placeholder (generated values are
    /// letters and digits, where a path leads does not depend on them).
    pub(crate) fn app_env_dry(&self, m: &AppManifest, port: Option<u16>, settings: Option<&std::collections::BTreeMap<String, String>>, user_env: Option<&str>) -> Result<Vec<(String, String)>> {
        self.app_env_inner(m, port, Some((settings, user_env)))
    }
    fn app_env_inner(&self, m: &AppManifest, port: Option<u16>, dry: Option<(Option<&std::collections::BTreeMap<String, String>>, Option<&str>)>) -> Result<Vec<(String, String)>> {
        let net = format!("{}-net", m.name);
        let data_dir = self.cfg.apps_data_dir.join(&m.name);
        let scope = format!("app:{}", m.name);
        let mut env = vec![
            ("APP_NAME".to_string(), m.name.clone()),
            ("APP_DATA_DIR".to_string(), data_dir.display().to_string()),
            ("APP_NET".to_string(), net),
            ("EDGE_HOST".to_string(), self.cfg.edge_host.clone()),
            // the edge CA's public root, for a read-only mount (`edgeca`)
            ("EDGE_CA_DIR".to_string(), self.edge_ca_dir().display().to_string()),
        ];
        if let Some(p) = port {
            env.push(("APP_PORT".into(), p.to_string()));
        }
        // Runtipi/Coolify directory conventions so their compose works without
        // edits
        env.push(("APP_ID".into(), m.name.clone()));
        env.push(("APP_HOST".into(), self.cfg.edge_host.clone()));
        env.push(("APP_PROTOCOL".into(), "https".into()));
        env.push(("APP_DOMAIN".into(), match port { Some(p) => format!("{}:{p}", self.cfg.edge_host), None => self.cfg.edge_host.clone() }));
        env.push(("APP_EXPOSED".into(), "true".into()));
        env.push(("ROOT_FOLDER_HOST".into(), data_dir.display().to_string()));
        env.push(("INTERNAL_IP".into(), self.cfg.edge_host.clone()));
        env.push(("TZ".into(), "Etc/UTC".into()));
        env.push(("TIPI_VERSION".into(), "cloudos".into()));
        for (k, spec) in &m.env {
            let pending = dry.and_then(|(s, _)| s).and_then(|s| s.get(k)).filter(|v| v.as_str() != "••••••");
            let v = match spec {
                _ if pending.is_some() => pending.cloned().unwrap_or_default(),
                // a literal can be overridden by a setting (stored in the app's secret store)
                EnvSpec::Literal(s) => self.store.get_secret(&scope, k)?.unwrap_or_else(|| s.clone()),
                EnvSpec::Generate { generate } => match self.store.get_secret(&scope, k)? {
                    Some(v) => v,
                    None if dry.is_some() => crate::hostaccess_svc::GENERATED_PLACEHOLDER.to_string(),
                    None => {
                        let v = store::generate(*generate);
                        self.store.put_secret(&scope, k, &v)?;
                        v
                    }
                },
            };
            env.push((k.clone(), v));
        }
        // where each name stands first (a manifest name can repeat a service variable; the first one is the one set), so a
        // long `user.env` is not searched line by line
        let mut at: HashMap<String, usize> = HashMap::new();
        for (i, (k, _)) in env.iter().enumerate() { at.entry(k.clone()).or_insert(i); }
        let mut set = |env: &mut Vec<(String, String)>, k: String, v: String, over: &dyn Fn(&str, &str) -> bool| match at.get(&k) {
            Some(&i) => { if over(&k, &env[i].1) { env[i].1 = v; } }
            None => { at.insert(k.clone(), env.len()); env.push((k, v)); }
        };
        // links: the provider address always, keys from hooks — only if the app's value is empty (its own settings matter
        // more)
        for (k, v) in self.link_env(m)? { set(&mut env, k, v, &|k, old| old.is_empty() || k.ends_with("_URL")); }
        // user overrides (user.env) — on top of everything
        let user = match dry.and_then(|(_, u)| u) { Some(text) => parse_env(text), None => self.user_env(&m.name) };
        for (k, v) in user { set(&mut env, k, v, &|_, _| true); }
        // ${OTHER} references inside values (Umbrel/Coolify catalogs): compose does not expand values from .env — we do it
        // ourselves
        fill_env_refs(&mut env);
        Ok(env)
    }

    /// Incus instance name of the project workspace:
    /// `ws-<owner>-<project>`.
    pub(crate) async fn workspace_instance(&self, project: &str) -> String {
        // TODO: owner from Coder once there is more than one user
        match self.coder_owner().await { Some(o) => format!("ws-{o}-{project}"), None => format!("ws-admin-{project}") }
    }

    const ENV_SH: &'static str = "/etc/cloudos/env.sh";
    /// Hooks that read env.sh: /etc/bash.bashrc for code-server terminals (an interactive non-login bash — ~/.profile is not read,
    /// hence the PATH to the agent CLIs here too), /etc/profile.d for login shells. Prints "profile.d created" if the stub was
    /// missing.
    const ENV_HOOKS_SH: &'static str = "chmod 0644 /etc/cloudos/env.sh 2>/dev/null; grep -q cloudos/env.sh /etc/bash.bashrc || echo '[ -r /etc/cloudos/env.sh ] && . /etc/cloudos/env.sh' >> /etc/bash.bashrc\ngrep -q npm-global/bin /etc/bash.bashrc || echo 'export PATH=\"$HOME/.npm-global/bin:$HOME/.local/bin:$PATH\"' >> /etc/bash.bashrc\nif [ ! -f /etc/profile.d/cloudos-env.sh ]; then\n  printf '%s\\n' '# Cloud OS: env capabilities of the project for login shells (the Coder agent -> code-server, extensions, terminals); put here by cloudd' 'if [ -r /etc/cloudos/env.sh ]; then . /etc/cloudos/env.sh; fi' > /etc/profile.d/cloudos-env.sh\n  echo 'profile.d created'\nfi";

    /// Capabilities env contract in the workspace: /etc/cloudos/env.sh — survives stop/start (rootfs). It is read by
    /// interactive terminals (/etc/bash.bashrc) and login shells (/etc/profile.d/cloudos-env.sh): the Coder agent starts via
    /// `su - coder`, so code-server, extensions and agent scripts inherit the variables. An already running agent will not see
    /// new values — when the file changed (or the profile.d stub has only just appeared) and the unit is active, it is
    /// restarted; on the first boot the unit is not active yet (cloud-init), and the agent simply starts with the env ready.
    /// The adapter's install waits for the workspace's network first (`agentd::NetWait`) — env.sh and its hooks do not:
    /// they reload nothing, and the agent should find them ready at its first start.
    /// Returns whether anything changed in the instance.
    async fn push_workspace_env(&self, st: &ProjectState) -> bool {
        self.push_workspace_env_within(st, &crate::agentd::NET_WAIT).await
    }

    /// `push_workspace_env` with the wait for the workspace's network given: the tests pass short ones.
    async fn push_workspace_env_within(&self, st: &ProjectState, net: &crate::agentd::NetWait) -> bool {
        let inst = self.workspace_instance(&st.name).await;
        if !self.incus.instance_running(&inst).await.unwrap_or(false) {
            return false;
        }
        let mut lines = vec!["# Cloud OS: env capabilities of the project — rendered by cloudd from the grants, edits will be overwritten".to_string()];
        //  no telemetry: the switches every engine and tool of the workspace reads from its environment
        lines.extend(crate::agentd::no_telemetry_lines());
        for g in self.store.list_grants(Some(&st.name)).unwrap_or_default() {
            let scope = format!("project:{}:{}", st.name, g.capability);
            lines.push(format!("# {} → {}", g.capability, g.app));
            for k in self.store.list_secret_keys(&scope).unwrap_or_default() {
                if let Ok(Some(v)) = self.store.get_secret(&scope, &k) {
                    lines.push(format!("export {k}={}", shell_quote(&v)));
                }
            }
        }
        let content = lines.join("\n") + "\n";
        let was = self.incus.file_pull_max(&inst, Self::ENV_SH, crate::incus::PULL_CONFIG_MAX).await.ok();
        let env_changed = was.as_deref() != Some(content.as_bytes());
        // (a comment written in other words is no reason to restart what reads the values)
        let values = |t: &str| t.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect::<Vec<_>>();
        let values_changed = was.is_none_or(|w| values(&String::from_utf8_lossy(&w)) != values(&content));
        if env_changed {
            if let Err(e) = self.incus.file_push(&inst, Self::ENV_SH, content.as_bytes(), 0o644).await {
                tracing::warn!("env in {inst}: {e}");
                return false;
            }
        }
        let hooks = self.incus.exec(&inst, &["sh", "-c", Self::ENV_HOOKS_SH]).await.unwrap_or_else(|e| {
            tracing::warn!("env hooks in {inst}: {e}");
            String::new()
        });
        let hooked = hooks.contains("profile.d created");
        let changed = env_changed || hooked;
        self.push_workspace_agentd(st, &inst, net).await;
        if (values_changed || hooked) && self.incus.exec(&inst, &["systemctl", "is-active", "--quiet", "coder-agent"]).await.is_ok() {
            match self.incus.exec(&inst, &["systemctl", "try-restart", "coder-agent"]).await {
                Ok(_) => { let _ = self.store.event("workspace", &st.name, t!("env capabilities changed — the Coder agent was restarted, code-server and the terminals will reopen")); }
                Err(e) => tracing::warn!("try-restart coder-agent in {inst}: {e}"),
            }
        }
        changed
    }

    /// The agentd adapter travels into the workspace together with env.sh: idempotent, an event only on changes.
    /// Its install reloads systemd, so not before the workspace has its network (`agentd::NetWait`); a workspace
    /// that had to be repaired for it gets one event.
    async fn push_workspace_agentd(&self, st: &ProjectState, inst: &str, net: &crate::agentd::NetWait) {
        use crate::agentd::NetRepair;
        let reread = t!("the core asked systemd-networkd to re-read the network settings");
        let outcome = match crate::agentd::network_before_install(&self.incus, inst, net).await {
            NetRepair::None => None,
            NetRepair::Reloaded { up: true } => Some(t!("{reread}, and the address appeared")),
            NetRepair::Reloaded { up: false } => Some(t!("{reread}, but after {} s there is still no address: agentd is installed all the same, and there will be no connection to it while the workspace has no network — stop the workspace and start it", net.repaired.as_secs())),
            NetRepair::Failed(e) => Some(t!("the core could not ask systemd-networkd to re-read the network settings ({}): stop the workspace and start it", e.chars().take(200).collect::<String>())),
        };
        if let Some(outcome) = outcome {
            let _ = self.store.event("workspace", &st.name, &t!("the workspace's network did not come up at the start: no IPv4 address in {} s — {outcome}", net.first.as_secs()));
        }
        match crate::agentd::deploy(&self.incus, &self.store, inst, &st.name).await {
            Ok(d) if d.changed() => {
                let what = if d.binary { t!("agentd was deployed") } else { t!("agentd was set up") };
                let _ = self.store.event("workspace", &st.name, &format!("{what}{}", if d.restarted { t!(" and started") } else { "" }));
            }
            Ok(d) if d.oom_policy => {
                let _ = self.store.event("workspace", &st.name, t!("the units of agentd and of the Coder agent no longer stop as a whole when the system ends one of their processes for lack of memory (OOMPolicy=continue, without a restart)"));
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("agentd in {inst}: {e:#}"),
        }
    }

    /// Claude Code permission bypass policy — into every running workspace; returns the names of those where the file
    /// changed.
    pub async fn apply_agents_policy(&self) -> Result<Vec<String>> {
        let running: std::collections::HashSet<String> = self.incus.instances().await?.into_iter().filter(|i| i.status == "Running").map(|i| i.name).collect();
        let mut changed = Vec::new();
        for st in self.store.list_projects()? {
            let inst = self.workspace_instance(&st.name).await;
            if !running.contains(&inst) { continue }
            match crate::agentd::apply_policy(&self.incus, &self.store, &inst).await {
                Ok(true) => { changed.push(st.name.clone()); let deny = crate::agentd::policy_deny(&self.store).len(); let _ = self.store.event("workspace", &st.name, &t!("Claude Code policy: permission bypass mode {}{}", if crate::agentd::policy_bypass(&self.store) { t!("allowed") } else { t!("forbidden") }, if deny > 0 { t!(", MCP bans: {deny}") } else { String::new() } + if crate::agentd::policy_talk(&self.store) { t!(", conversation by voice on") } else { "" })); }
                Ok(false) => {}
                Err(e) => tracing::warn!("Claude Code policy in {inst}: {e:#}"),
            }
        }
        Ok(changed)
    }

    /// Client to the agentd of a running workspace: the address from Incus, the
    /// token from the secret store.
    pub async fn agentd_client(&self, project: &str) -> Result<crate::agentd::AgentdClient> {
        // an owner's server is reached by its record, not through Incus
        if let Some(h) = self.store.get_host(project)? {
            if h.disabled { bail!(said!("server {project} is switched off — switch it on in “Servers”")); }
            if h.addr.is_empty() { bail!(said!("server {project} has not been installed yet")); }
            return self.host_client(&h);
        }
        #[cfg(test)]
        if let Some(at) = self.agents.adapters.lock().unwrap().get(project) { return Ok(crate::agentd::AgentdClient::with_addr(at, "t".into())) }
        let inst = self.workspace_instance(project).await;
        let info = self.incus.instances().await?.into_iter().find(|i| i.name == inst).ok_or_else(|| anyhow!(said!("workspace {project} not found")))?;
        if info.status != "Running" {
            bail!(said!("workspace {project} is not running"));
        }
        let ip = info.ip.ok_or_else(|| anyhow!(said!("workspace {project} has no IP yet")))?;
        self.workspace_addr_check(project, &ip)?;
        let token = self.store.get_secret(&crate::agentd::secret_scope(project), crate::agentd::TOKEN_KEY)?.ok_or_else(|| anyhow!(said!("agentd is not deployed in {project} yet")))?;
        Ok(crate::agentd::AgentdClient::new(&ip, token))
    }

    /// The address Incus reports for a project's workspace must lie in that project's network (`workspace_addr_ok`):
    /// otherwise an error, a warning and a feed event (at most once in ten minutes per project — the poller asks every ten
    /// seconds).
    fn workspace_addr_check(&self, project: &str, ip: &str) -> Result<()> {
        let st = self.store.get_project(project)?.ok_or_else(|| anyhow!(said!("project {project} not found")))?;
        if workspace_addr_ok(ip, &self.cfg.project_subnet_base, st.subnet_index) { return Ok(()) }
        let ip: String = ip.chars().filter(|c| c.is_ascii_graphic()).take(64).collect();
        if crate::agentd::now_and_then(&format!("addr:{project}"), std::time::Duration::from_secs(600)) {
            tracing::warn!("{project}: the address of the workspace {ip} is outside the project network {} — requests of the core and previews do not go there", st.subnet(&self.cfg.project_subnet_base));
            let _ = self.store.event("workspace", project, &t!("the address of the workspace is outside the project network ({ip}, network {}) — the core does not contact it; the workspace may have been broken into", st.subnet(&self.cfg.project_subnet_base)));
        }
        bail!(said!("the address of the workspace is outside the project network ({ip})"))
    }

    async fn coder_owner(&self) -> Option<String> {
        if self.cfg.coder_token.is_empty() {
            return None;
        }
        self.coder.me().await.ok().map(|u| u.username.to_lowercase())
    }

    // =====================================================================
    // Edge, status
    // =====================================================================

    pub async fn reload_edge(&self) -> Result<()> {
        let apps = self.store.list_apps()?;
        let alt = self.edge_alt_hosts();
        let previews = self.preview_routes().await;
        // sockets in the shared directory when the container mounts it, the docker bridge for an older one
        let (cloudd_upstream, agents_upstream, admin_listen) = self.cfg.edge_upstreams(self.perimeter_sync().await);
        let (deny_ranges, allow_ips) = self.edge_guard().await;
        // the panel guard: under enforce the first load of a process waits for its own firewall pass and probe; the
        // decision and the record of what was loaded are taken under one lock
        self.panel_before_load().await;
        let loading = self.perimeter.panel.edge_lock.lock().await;
        // (in the owner's language whoever has asked: the text stays at the edge, and is compared with what stands there)
        let (panel_closed, closed_text) = crate::i18n::with(crate::i18n::owner(), || { let c = self.panel_decision(); let t = c.as_ref().map(crate::panelguard::closed_text); (c, t) });
        let cfg = EdgeCaddy::render(&EdgeInput {
            host: &self.cfg.edge_host,
            alt_hosts: &alt,
            cloudd_upstream: &cloudd_upstream,
            agents_upstream: &agents_upstream,
            coder_upstream: &self.cfg.edge_coder_upstream,
            coder_port: self.cfg.coder_port,
            agents_port: self.cfg.agents_port,
            apps: &apps,
            previews: &previews,
            tls_internal: self.cfg.tls_internal,
            admin_listen: &admin_listen,
            deny_ranges: &deny_ranges,
            allow_ips: &allow_ips,
            panel_closed: closed_text.as_deref(),
        });
        self.edge.load(&cfg).await?;
        self.perimeter.guard_loaded(&deny_ranges, &allow_ips);
        self.panel_loaded(panel_closed);
        drop(loading);
        // a new app network is a new docker bridge: the firewall jumps follow right away, not at the next minute; Docker
        // has put its own jump first in FORWARD again, and a preview or an app is a port a project may now reach
        let me = self.clone();
        tokio::spawn(async move {
            if let Err(e) = me.ensure_firewall().await { tracing::warn!("perimeter: firewall: {e:#}"); }
            let _ = me.ensure_ws_net().await;
        });
        Ok(())
    }

    /// Dev server previews: routes for the edge render — upstream by the IP of the running workspace. Incus (and Coder, for
    /// the instance's name) are waited for `panelguard::INCUS_WAIT` at most: Incus does hang (a ZFS stall, Incus still
    /// starting), and an edge load — the panel guard's among them — must not hang with it. Without an answer every preview
    /// gets its error page: an address remembered from before could by now belong to another project that got the deleted
    /// one's subnet.
    async fn preview_routes(&self) -> Vec<crate::caddy::PreviewRoute> {
        let list = self.store.previews().unwrap_or_default();
        if list.is_empty() { return Vec::new(); }
        let fresh = async {
            let instances = self.incus.instances().await?;
            let mut out = Vec::new();
            for p in &list {
                let inst = self.workspace_instance(&p.project).await;
                let ip = instances.iter().find(|i| i.name == inst && i.status == "Running").and_then(|i| i.ip.clone());
                // an address outside the project network gets no route, as if the workspace were stopped
                let ip = ip.filter(|ip| self.workspace_addr_check(&p.project, ip).is_ok());
                out.push(crate::caddy::PreviewRoute { project: p.project.clone(), port: p.port, edge_port: p.edge_port, upstream: ip.map(|ip| format!("{ip}:{}", p.port)) });
            }
            Ok::<_, anyhow::Error>(out)
        };
        let why = match tokio::time::timeout(crate::panelguard::INCUS_WAIT, fresh).await {
            Ok(Ok(out)) => return out,
            Ok(Err(e)) => format!("{e:#}"),
            Err(_) => t!("did not answer in {} s", crate::panelguard::INCUS_WAIT.as_secs_f32()),
        };
        tracing::warn!("edge: Incus — {why}; previews go without the addresses of workspaces");
        list.into_iter().map(|p| crate::caddy::PreviewRoute { project: p.project, port: p.port, edge_port: p.edge_port, upstream: None }).collect()
    }
    pub fn preview_url(&self, edge_port: u16) -> String { format!("https://{}:{}/", self.cfg.edge_host, edge_port) }
    pub fn previews(&self, project: &str) -> Result<Vec<crate::model::Preview>> { Ok(self.store.previews()?.into_iter().filter(|p| p.project == project).collect()) }
    /// Enable a port preview: an existing route is returned as is, a new one takes a free edge port and re-renders the edge
    pub async fn preview_add(&self, project: &str, port: u16) -> Result<crate::model::Preview> {
        let _g = self.lock.lock().await;
        self.store.get_project(project)?.ok_or_else(|| anyhow!(said!("project {project} not found")))?;
        if port == 0 { bail!(said!("the port of the dev server is not set")); }
        let mut list = self.store.previews()?;
        if let Some(p) = list.iter().find(|p| p.project == project && p.port == port) { return Ok(p.clone()); }
        let edge_port = self.alloc_port(None)?;
        let p = crate::model::Preview { project: project.to_string(), port, edge_port, created_at: crate::store::now() };
        list.push(p.clone());
        self.store.put_previews(&list)?;
        if let Err(e) = self.reload_edge().await { tracing::warn!("edge after the preview {project}:{port}: {e:#}"); }
        let _ = self.store.event("workspace", project, &t!("the preview of the dev server :{port} is published on port {edge_port}"));
        Ok(p)
    }
    pub async fn preview_remove(&self, project: &str, port: u16) -> Result<bool> {
        let _g = self.lock.lock().await;
        let mut list = self.store.previews()?;
        let n = list.len();
        list.retain(|p| !(p.project == project && p.port == port));
        if list.len() == n { return Ok(false); }
        self.store.put_previews(&list)?;
        if let Err(e) = self.reload_edge().await { tracing::warn!("edge after the preview {project}:{port} was taken down: {e:#}"); }
        let _ = self.store.event("workspace", project, &t!("the preview of the dev server :{port} was taken down"));
        Ok(true)
    }

    pub async fn status(&self) -> Result<SystemStatus> {
        let mut c = Vec::new();
        let h = |name: &str, r: Result<String>| match r {
            Ok(v) => ComponentHealth { name: name.into(), status: "ok".into(), detail: Some(v) },
            Err(e) => ComponentHealth { name: name.into(), status: "error".into(), detail: Some(e.to_string()) },
        };
        c.push(h("docker", self.docker.ping().await));
        c.push(h("incus", self.incus.ping().await));
        c.push(h("coder", self.coder.health().await));
        c.push(h("komodo", self.komodo.ping().await));
        c.push(h("caddy", self.edge.ping().await.map(|_| "admin api".into())));
        let (update_available, app_updates) = self.update_summary();
        let loopback_key = Some(LoopbackKeyView { mode: self.loopback.mode.as_str().into(), keyless: self.loopback.keyless() });
        let exposure = self.exposure_counts().await;
        Ok(SystemStatus { edge_host: self.cfg.edge_host.clone(), edge_alt_hosts: self.edge_alt_hosts(), coder_url: self.cfg.coder_public_url(), agents_url: self.cfg.agents_public_url(), coder_user: self.cfg.admin_email.clone(), coder_password_set: self.cfg.admin_password.is_some(), components: c, version: crate::updates::VERSION.into(), build: crate::updates::build_id().into(), setup_done: self.setup_done(), update_available, app_updates, loopback_key, ws_net: Some(self.ws_net_view()), exposure })
    }

    /// Start the background metrics collector (serve mode only).
    pub fn start_monitor(&self) {
        let store = self.store.clone();
        self.monitor.clone().spawn(self.docker.clone(), self.incus.clone(), move || store.list_apps().map(|a| a.into_iter().map(|x| x.name).collect()).unwrap_or_default());
    }

    /// Join the edge to the app networks and upload its configuration: at start and when the edge container was
    /// recreated (it comes up with the bootstrap config without our servers — without this the server stays
    /// silent until a core restart).
    pub async fn restore_edge(&self) -> Result<()> {
        for st in self.store.list_apps()? {
            if st.manifest.kind == AppKind::External { continue; }
            if let Err(e) = self.docker.connect(&st.network(), &self.cfg.edge_container).await {
                let m = format!("{e:#}");
                if !m.contains("already") { tracing::warn!("reconcile: edge → network {}: {m}", st.network()); }
            }
        }
        self.reload_edge().await
    }

    /// The edge gets its certificate from tailscaled through the socket directory bind-mounted into the container. When
    /// tailscaled restarts (its own auto-update does that), systemd recreates `/run/tailscale` unless the unit keeps it
    /// (`RuntimeDirectoryPreserve`, set by the installer); the container is left with the old empty directory and every TLS
    /// handshake by the tailnet name fails. Seen from the host: the socket is there, and it is not in the container's view of
    /// the same path. Without Tailscale certificates (`tls_internal`) there is nothing to lose.
    async fn edge_lost_tailscale(&self) -> bool {
        const SOCK: &str = "/var/run/tailscale/tailscaled.sock";
        if self.cfg.tls_internal || !std::path::Path::new(SOCK).exists() { return false }
        match self.docker.container_pid(&self.cfg.edge_container).await {
            Ok(Some(pid)) => !std::path::Path::new(&format!("/proc/{pid}/root{SOCK}")).exists(),
            _ => false,
        }
    }

    /// Edge watchdog: every 20 s checks whether the live Caddy configuration has the `desktop` server; if not (container
    /// recreated or restarted) — restores the networks and configuration itself; and whether the container still sees the
    /// Tailscale socket (`edge_lost_tailscale`).
    pub fn start_edge_watch(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut restarted: Option<std::time::Instant> = None;
            let mut sockets = me.perimeter_sync().await;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                // the container was replaced by one that reaches the core differently (sockets ↔ the docker bridge): the
                // configuration it needs is another one
                let now = me.perimeter_sync().await;
                if now != sockets {
                    sockets = now;
                    tracing::info!("edge: the container is {} now — loading the configuration anew", if now { "with the socket directory" } else { "without the socket directory" });
                    if let Err(e) = me.restore_edge().await { tracing::warn!("edge: could not restore it: {e:#}"); }
                    continue;
                }
                // not more often than once in five minutes: a restart that did not help must not turn into a loop
                if restarted.map(|t| t.elapsed() > std::time::Duration::from_secs(300)).unwrap_or(true) && me.edge_lost_tailscale().await {
                    tracing::warn!("edge: the container does not see the tailscaled socket (tailscaled was restarted) — restarting {}", me.cfg.edge_container);
                    let _ = me.store.event("edge", "tailscale", t!("edge lost the Tailscale socket after tailscaled was restarted and could not get a certificate — the edge container was restarted"));
                    if let Err(e) = me.docker.restart_container(&me.cfg.edge_container).await { tracing::warn!("edge: could not restart it: {e:#}"); }
                    restarted = Some(std::time::Instant::now());
                    continue;   // the next pass finds the bootstrap config and uploads ours
                }
                match me.edge.has_server("desktop").await {
                    Ok(true) => {
                        // the edge's networks or its default gateway changed under a loaded guard (see `guard_stale`)
                        let (deny, allow) = me.edge_guard().await;
                        if me.perimeter.guard_stale(&deny, &allow) {
                            tracing::info!("edge: the networks of the container have changed — loading the configuration with a fresh guard");
                            if let Err(e) = me.reload_edge().await { tracing::warn!("edge: could not reload the configuration: {e:#}"); }
                        }
                    }
                    Ok(false) => {
                        tracing::warn!("edge: the Caddy configuration has no server desktop (was the container recreated?) — loading it anew");
                        if let Err(e) = me.restore_edge().await { tracing::warn!("edge: could not restore it: {e:#}"); } else { tracing::info!("edge: the configuration is restored"); }
                    }
                    Err(_) => {}   // the admin API is unavailable — the container is still coming up; next check in 20 s
                }
            }
        });
    }

    /// Reconcile everything: re-read the repository and apply every project; bring up
    /// the edge.
    pub async fn reconcile_all(&self) -> Result<()> {
        // The key of an External llm provider out of the stored project env (grants made before the placeholder)
        { let _g = self.lock.lock().await; if let Err(e) = self.mask_gate_keys().await { tracing::warn!("the key of the llm provider in the environment of projects: {e:#}"); } }
        // the edge may have been recreated (new image, new volumes): connections to app networks are lost then — restore them
        self.restore_edge().await?;
        let dir = self.cfg.projects_dir();
        if dir.exists() {
            for e in std::fs::read_dir(&dir)? {
                let name = e?.file_name().to_string_lossy().to_string();
                if let Some(spec) = self.project_spec_from_repo(&name)? {
                    if let Err(err) = self.project_apply(spec).await {
                        tracing::error!("reconcile {name}: {err:#}");
                    }
                }
            }
        }
        self.ws_net_soon();
        Ok(())
    }
}

/// An app answers its health check: a success, or a redirect (a login page) — which is not followed any more, so it
/// counts as the answer of a live server.
pub fn health_up(status: reqwest::StatusCode) -> bool {
    status.is_success() || status.is_redirection()
}

/// Whether `ip` — what Incus reports for a workspace, i.e. the container's own word — lies where the project network
/// hands out addresses: inside `<base>.<index>.0/24`, in the DHCP range `.2`–`.239`; not the network address, not the
/// gateway `.1`, not the gate range `.240`–`.255`. The core sends the workspace's adapter token there and the edge
/// sends previews there.
pub fn workspace_addr_ok(ip: &str, base: &str, index: u8) -> bool {
    let (Ok(a), Ok(net)) = (ip.trim().parse::<std::net::Ipv4Addr>(), format!("{base}.{index}.0").parse::<std::net::Ipv4Addr>()) else { return false };
    let (a, net) = (a.octets(), net.octets());
    a[..3] == net[..3] && (2..240).contains(&a[3])
}

/// Project note: surrounding whitespace is trimmed, an empty one becomes absence, longer than 2000 characters is
/// rejected.
pub fn normalize_description(d: Option<String>) -> Result<Option<String>> {
    let d = d.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(n) = d.as_ref().map(|s| s.chars().count()).filter(|n| *n > 2000) {
        bail!(said!("the project description: up to 2000 characters, got {n}"));
    }
    Ok(d)
}

/// A container runs a stale image when it exists and was created from another image than the tag points to now. A
/// missing container is not stale: bringing it back is the watchdog's job.
pub fn stale_image(container: Option<&str>, current: &str) -> bool {
    matches!(container, Some(id) if id != current)
}

pub fn validate_name(n: &str) -> Result<()> {
    if n.is_empty() || n.len() > 48 || !n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || n.starts_with('-') {
        bail!(said!("the name {n:?}: only [a-z0-9-], up to 48 characters"));
    }
    Ok(())
}

/// What a workspace's env gets in place of an External `llm` provider's key: the project gate inserts the real key into
/// every request it forwards, and a client only needs a non-empty value to send. Nothing in the core, the adapter or
/// the service reads the value of these variables — only whether they are set.
pub const GATE_KEY_PLACEHOLDER: &str = "gate";

/// Hook output with every value equal to `key` replaced by `GATE_KEY_PLACEHOLDER`; without a key — as is.
pub fn mask_gate_key(pairs: Vec<(String, String)>, key: Option<&str>) -> Vec<(String, String)> {
    let Some(key) = key.filter(|k| maskable_key(k)) else { return pairs };
    pairs.into_iter().map(|(k, v)| if v == key { (k, GATE_KEY_PLACEHOLDER.to_string()) } else { (k, v) }).collect()
}

/// The migration of `mask_gate_key` over what is stored already: for every grant of a workspace project (`is_project`;
/// an owner's server keeps its real key) whose provider app has a key in `keys` (External apps with a key), the variables
/// of the grant's scope whose value `secrets` reports equal to that key. A key that is the placeholder itself rewrites
/// nothing (it would rewrite on every start). Returns (project, scope, variable).
pub fn gate_key_rewrites(grants: &[Grant], keys: &HashMap<String, String>, is_project: &dyn Fn(&str) -> bool, secrets: &dyn Fn(&str) -> Vec<(String, String)>) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for g in grants {
        let Some(key) = keys.get(&g.app).filter(|k| maskable_key(k)) else { continue };
        if !is_project(&g.project) { continue }
        let scope = format!("project:{}:{}", g.project, g.capability);
        for (k, v) in secrets(&scope) { if &v == key { out.push((g.project.clone(), scope.clone(), k)); } }
    }
    out
}

/// A provider key whose copies are replaced by the placeholder: not empty, and not the placeholder itself.
fn maskable_key(k: &str) -> bool {
    !k.trim().is_empty() && k != GATE_KEY_PLACEHOLDER
}

/// The migration of `mask_gate_key` over the accounts made from a project gate (`account_import` of `gate`: provider
/// `gate`, kind `proxy`), whose variables were copied from a project's `llm` grant and held the provider's real key
/// before the placeholder. Of such an account that points at the gate (a value is an `http://llm.gate` address), the
/// variables equal to one of `keys` (the External providers' keys); an account of another provider, one that points
/// straight at a provider, is not touched — the second list names the `gate` accounts that do. Returns ((account id,
/// variable), …).
pub fn gate_account_rewrites(accounts: &[crate::accounts::Account], keys: &HashMap<String, String>, secrets: &dyn Fn(&str) -> Vec<(String, String)>) -> (Vec<(String, String)>, Vec<String>) {
    let keys: Vec<&String> = keys.values().filter(|k| maskable_key(k)).collect();
    let (mut out, mut direct) = (Vec::new(), Vec::new());
    if keys.is_empty() { return (out, direct) }
    for a in accounts.iter().filter(|a| a.provider == "gate" && a.kind == "proxy") {
        let vars = secrets(&format!("account:{}", a.id));
        let keyed: Vec<&String> = vars.iter().filter(|(_, v)| keys.contains(&v)).map(|(k, _)| k).collect();
        if keyed.is_empty() { continue }
        if !vars.iter().any(|(_, v)| v.trim().to_ascii_lowercase().starts_with("http://llm.gate")) { direct.push(a.id.clone()); continue }
        out.extend(keyed.into_iter().map(|k| (a.id.clone(), k.clone())));
    }
    (out, direct)
}

/// KEY=VALUE per line; lines without `=` and comments are skipped.
pub fn parse_env(out: &str) -> Vec<(String, String)> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string())))
        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

/// `${NAME}` inside the stack variables' values, filled with the other variables: three passes, each one level deep — a
/// name is looked up among the values as they stood before the pass, the first variable of that name whose value does not
/// name itself. Each value is read once per pass; a value that would grow past `hostaccess::ENV_VALUE_MAX` stays as it
/// was, and so does every value once the filling has written `hostaccess::STRINGS_TOTAL_MAX` bytes in all. Replacing name
/// after name cost the number of values times the number of variables, and values that name each other twice doubled at
/// every name. What stays unfilled is judged by the gate as it is. The catalog's values come out as they did
/// (`r4_1_filling_references_gives_the_catalog_what_replacing_name_by_name_gave`).
pub(crate) fn fill_env_refs(env: &mut [(String, String)]) {
    let mut budget = crate::hostaccess::STRINGS_TOTAL_MAX;
    for _ in 0..3 {
        let snapshot = env.to_vec();
        let mut by: HashMap<&str, &str> = HashMap::new();
        for (k, v) in &snapshot {
            if !by.contains_key(k.as_str()) && !(v.contains("${") && v.contains(&format!("${{{k}}}"))) { by.insert(k, v); }
        }
        let mut changed = false;
        for (_, v) in env.iter_mut() {
            if !v.contains("${") { continue; }
            if let Some(nv) = fill_refs_once(v, &by, &mut budget) { if nv != *v { *v = nv; changed = true; } }
        }
        if !changed { break; }
    }
}

/// One pass over `s`: every `${NAME}` whose name is in `by` replaced by its value; None — nothing to replace, or the
/// result would be longer than `ENV_VALUE_MAX` or than what is left of `budget`. What is written is taken from `budget`
/// either way, so the work of all passes is bounded. A name runs to the next `}` and holds no `$`, `{` (`${${A}}` fills the
/// inner one), so each byte of `s` is looked at a bounded number of times.
fn fill_refs_once(s: &str, by: &HashMap<&str, &str>, budget: &mut usize) -> Option<String> {
    let max = (*budget).min(crate::hostaccess::ENV_VALUE_MAX);
    let b = s.as_bytes();
    let mut out = String::new();
    let (mut i, mut from) = (0, 0);
    while let Some(at) = s[i..].find("${").map(|x| x + i) {
        let end = at + 2 + b[at + 2..].iter().take_while(|c| !matches!(c, b'}' | b'$' | b'{')).count();
        if b.get(end) == Some(&b'}') {
            if let Some(val) = by.get(&s[at + 2..end]) {
                if out.len() + (at - from) + val.len() > max { *budget -= out.len(); return None; }
                out.push_str(&s[from..at]);
                out.push_str(val);
                from = end + 1;
                i = from;
                continue;
            }
        }
        i = at + 2;
    }
    if from == 0 { return None; }
    if out.len() + (s.len() - from) > max { *budget -= out.len(); return None; }
    out.push_str(&s[from..]);
    *budget -= out.len();
    Some(out)
}

/// `https://host[:port]/` → `https://host[:port]`: http(s) scheme, host required, path forbidden — the gate proxies the
/// root, paths (`/v1` etc.) are added by clients.
pub fn normalize_external_url(raw: &str) -> Result<String> {
    let u = reqwest::Url::parse(raw.trim()).map_err(|e| anyhow!(said!("address {raw:?}: {e}")))?;
    if !matches!(u.scheme(), "http" | "https") { bail!(said!("address {raw:?}: the scheme http or https is needed")); }
    let host = u.host_str().ok_or_else(|| anyhow!(said!("address {raw:?}: no host")))?;
    if !matches!(u.path(), "" | "/") || u.query().is_some() { bail!(said!("address {raw:?}: give only the scheme and the host, without a path — clients add /v1 and the like")); }
    Ok(match u.port() { Some(p) => format!("{}://{host}:{p}", u.scheme()), None => format!("{}://{host}", u.scheme()) })
}

/// `storage.s3` → `STORAGE_S3` (the capability variable
/// prefix).
pub fn env_prefix(capability: &str) -> String {
    capability.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect()
}

pub fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}

/// `${APP_DATA_DIR}/<path>` subdirectories from compose (without "file" paths with an extension in the last
/// segment).
pub fn data_subdirs(compose: &str) -> Vec<String> {
    let re = regex_lite::Regex::new(r"\$\{APP_DATA_DIR\}/([A-Za-z0-9_./-]+)").unwrap();
    let mut out: Vec<String> = re.captures_iter(compose).map(|c| c[1].trim_end_matches('/').to_string()).filter(|p| !p.contains("..") && !p.rsplit('/').next().unwrap_or("").contains('.')).collect();
    out.sort(); out.dedup(); out
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct AppOverrides {
    pub env: String,
    pub compose: String,
    #[serde(default)]
    pub effective_compose: String,
}

/// Deep merge of JSON objects (override over base); arrays are replaced whole.
pub fn merge_json(a: &mut serde_json::Value, b: &serde_json::Value) {
    match (a, b) {
        (serde_json::Value::Object(ao), serde_json::Value::Object(bo)) => {
            for (k, v) in bo {
                match ao.get_mut(k) {
                    Some(av) if av.is_object() && v.is_object() => merge_json(av, v),
                    _ => { ao.insert(k.clone(), v.clone()); }
                }
            }
        }
        (a, b) => *a = b.clone(),
    }
}

/// What installs and updates refuse: an app with `route.mode: path` would be served under `/apps/<name>/` of the control
/// panel's own address — its pages would call the core's API with the owner's session and its service worker could
/// answer the panel's pages. The catalog has none (the importer writes `port`); only a hand-written manifest can. `Path`
/// stays in `RouteMode` so that stored manifests still parse.
pub(crate) fn refuse_path_route(m: &AppManifest) -> Result<()> {
    if m.route.mode == RouteMode::Path {
        bail!(said!("{}: route.mode: path is not supported — the app would get the address of the control panel itself, and with it everything your session in the panel can do. Set route.mode: port in the manifest: the app will have a port of its own", m.name));
    }
    Ok(())
}

/// Manifest from the catalog plus a refinement of the `login` section by a `login.yaml` file next to it (a catalog
/// re-import leaves it alone).
pub fn load_manifest(p: &std::path::Path) -> Result<AppManifest> {
    // read within the core's limits first (a catalog file must not stall the Store list with an alias bomb)
    let read = |p: &std::path::Path| -> Result<String> {
        let text = std::fs::read_to_string(p).with_context(|| format!("{}", p.display()))?;
        crate::hostaccess::read_compose(&text).map_err(|why| anyhow!("{}: {why}", p.display()))?;
        Ok(text)
    };
    let mut m: AppManifest = serde_yaml_ng::from_str(&read(p)?).with_context(|| said!("manifest {}", p.display()))?;
    let lp = p.with_file_name("login.yaml");
    if lp.exists() {
        m.login = serde_yaml_ng::from_str(&read(&lp)?).with_context(|| format!("{}", lp.display()))?;
    }
    Ok(m)
}

/// The "Recommended" list: `store/recommended.yaml` — the order sets the place on
/// the shelf.
#[derive(Debug, Default, serde::Deserialize)]
pub struct RecommendedList {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub items: Vec<RecommendedItem>,
}
#[derive(Debug, serde::Deserialize)]
pub struct RecommendedItem {
    pub app: String,
    #[serde(default)]
    pub reason: String,
    /// Reason translations: `i18n: { ru: { reason: … }
    /// }`.
    #[serde(default)]
    pub i18n: std::collections::BTreeMap<String, crate::model::I18nText>,
}

impl Service {
    /// App name → place and reason. A file parse error is a warning and an empty list; the catalog does not break because of
    /// it.
    pub fn recommended(&self) -> std::collections::BTreeMap<String, Recommended> {
        let p = self.cfg.store_dir().join("recommended.yaml");
        let Ok(text) = std::fs::read_to_string(&p) else { return Default::default() };
        if let Err(why) = crate::hostaccess::read_compose(&text) { tracing::warn!("{}: {why}", p.display()); return Default::default() }
        match serde_yaml_ng::from_str::<RecommendedList>(&text) {
            Ok(l) => l.items.into_iter().enumerate().map(|(i, it)| (it.app, Recommended { rank: i as u32 + 1, reason: it.reason, i18n: it.i18n })).collect(),
            Err(e) => {
                tracing::warn!("{}: {e}", p.display());
                Default::default()
            }
        }
    }
}

impl Service {
    /// Alternative Entry Point addresses: from the configuration plus the IPv4 addresses edge_host resolves to on the server
    /// itself (the NetBird IP). Needed by devices where MagicDNS does not work: `https://<ip>/` opens the same Desktop with
    /// the same CA.
    pub fn edge_alt_hosts(&self) -> Vec<String> {
        use std::net::ToSocketAddrs;
        let mut out: Vec<String> = self.cfg.edge_alt_hosts.clone();
        if let Ok(addrs) = (self.cfg.edge_host.as_str(), 443u16).to_socket_addrs() {
            for a in addrs {
                if let std::net::IpAddr::V4(v4) = a.ip() {
                    if !v4.is_loopback() && !v4.is_unspecified() {
                        let s = v4.to_string();
                        if !out.contains(&s) { out.push(s); }
                    }
                }
            }
        }
        out
    }
}

pub const SHARED_NET: &str = "cloudos-shared";
/// Gate egress for external providers (a bridge with host NAT → host routes, incl. the tailnet); joined only for the
/// duration of grants with `type: external` and becomes the gate's default gateway.
pub const EGRESS_NET: &str = "cloudos-egress";

/// App address inside Cloud OS: the main service name resolves in its network (and in the shared one) for connected
/// containers.
pub fn internal_url(a: &AppState) -> String {
    format!("http://{}:{}", a.manifest.endpoint.service, a.manifest.endpoint.port)
}

/// Mix the provider networks and the shared network into compose, the link variables — as `${VAR}` in every service's
/// environment (values live in the stack variables; the core fills them in only in the text it hands to the installer, so
/// the compose the owner sees holds no secrets). Services in `network_mode: host` and
/// without `networks` are left alone.
pub fn inject_links(compose: &mut serde_json::Value, app: &str, endpoint_service: &str, providers: &[(String, String)], shared: bool, env_keys: &[String]) {
    use serde_json::{json, Value};
    let Some(obj) = compose.as_object_mut() else { return };
    let mut nets = obj.get("networks").and_then(|n| n.as_object()).cloned().unwrap_or_default();
    let mut added: Vec<String> = Vec::new();
    for (p, net) in providers {
        let key = format!("link_{}", p.replace(['-', '.'], "_"));
        nets.insert(key.clone(), json!({ "external": true, "name": net }));
        added.push(key);
    }
    if shared {
        nets.insert("cloudos_shared".to_string(), json!({ "external": true, "name": SHARED_NET }));
    }
    obj.insert("networks".to_string(), Value::Object(nets));
    let Some(services) = obj.get_mut("services").and_then(|s| s.as_object_mut()) else { return };
    for (sname, svc) in services.iter_mut() {
        let Some(s) = svc.as_object_mut() else { continue };
        if s.get("network_mode").is_some() { continue; }
        let mut netmap: serde_json::Map<String, Value> = match s.get("networks") {
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(|n| (n.to_string(), json!({}))).collect(),
            Some(Value::Object(o)) => o.clone(),
            _ => continue,
        };
        for key in &added { netmap.entry(key.clone()).or_insert(json!({})); }
        if shared {
            let e = if sname == endpoint_service { json!({ "aliases": [format!("{app}.apps")] }) } else { json!({}) };
            netmap.entry("cloudos_shared".to_string()).or_insert(e);
        }
        s.insert("networks".to_string(), Value::Object(netmap));
        if env_keys.is_empty() { continue; }
        match s.get_mut("environment") {
            Some(Value::Array(a)) => {
                for k in env_keys {
                    if !a.iter().any(|x| x.as_str().map(|e| e.split('=').next() == Some(k.as_str())).unwrap_or(false)) {
                        a.push(Value::String(format!("{k}=${{{k}}}")));
                    }
                }
            }
            Some(Value::Object(o)) => { for k in env_keys { o.entry(k.clone()).or_insert(Value::String(format!("${{{k}}}"))); } }
            _ => { s.insert("environment".to_string(), json!(env_keys.iter().map(|k| format!("{k}=${{{k}}}")).collect::<Vec<_>>())); }
        }
    }
}

impl Service {
    /// Redeploy an installed app with the current compose and env (links, shared network, settings).
    pub(crate) async fn redeploy(&self, name: &str) -> Result<()> {
        let m = self.manifest(name)?;
        let Some(st) = self.store.get_app(name)? else { return Ok(()) };
        // the host-access gate before anything is generated, created or sent
        let compose = self.compose_text(&m)?;
        self.host_access_gate(&m, &compose, &self.app_env_dry(&m, st.port, None, None)?)?;
        let env_pairs = self.app_env(&m, st.port)?;
        for n in self.prepare_data_dirs(name, &compose, &env_pairs).await? { self.store.event("app", name, &t!("data directory {n}"))?; }
        if let (Some(id), Ok(Some(_))) = (&st.komodo_stack_id, self.komodo.get_stack(name).await) {
            // the gate once more on exactly what is handed over — the env with hook outputs and generated secrets, after the
            // directories were made
            let handover = self.host_access_handover(&m, &compose, &env_pairs)?;
            self.deploy_prepare(&m, &compose).await?;
            self.komodo.update_stack(id, &handover, "").await?;
            self.komodo.deploy(name).await?;
            self.docker_view_deployed(&m, &compose).await?;
            self.spawn_watch(name);
            self.komodo.wait_running(name, 240).await?;
            if let Some(h) = &m.health { self.wait_health(&st, h, 90).await?; }
        }
        Ok(())
    }

    /// Link a consumer to a provider: the provider network in the consumer's compose, `<PROVIDER>_URL`, provider hooks (keys) — and a
    /// redeploy.
    pub async fn app_link(&self, consumer: &str, provider: &str) -> Result<AppView> {
        let _g = self.lock.lock().await;
        if consumer == provider { bail!(said!("an app cannot be connected to itself")); }
        let Some(c) = self.store.get_app(consumer)? else { bail!(said!("app {consumer} is not installed")) };
        let Some(p) = self.store.get_app(provider)? else { bail!(said!("provider {provider} is missing from the server")) };
        if p.manifest.kind == AppKind::External || c.manifest.kind == AppKind::External {
            bail!(said!("external providers do not take part in the links of apps yet: give their address and key in the settings of the app that uses them"));
        }
        // the consumer is redeployed: the host-access gate before the provider's hook and the link (a link adds only the
        // provider's network, which is the consumer's own)
        self.host_access_check(consumer)?;
        let scope = format!("link:{consumer}:{provider}");
        let gate_url = internal_url(&p);
        if let Some(hook) = &p.manifest.hooks.on_grant {
            for cap in &p.manifest.provides {
                let out = self.run_hook_for(&p, hook, &format!("app-{consumer}"), cap, &gate_url).await.with_context(|| said!("on_grant {provider} for {consumer}"))?;
                // the provider's output becomes the consumer's env: refused before anything is saved if the installer would
                // hand it to Compose as something else (R-3)
                self.host_access_env_check_from(&self.manifest(consumer)?, &parse_env(&out), Some(&t!("the provider {provider} gave it at the connection: correct the provider")))?;
                for (k, v) in parse_env(&out) { self.store.put_secret(&scope, &k, &v)?; }
            }
        }
        self.store.put_link(&AppLink { consumer: consumer.into(), provider: provider.into(), created_at: store::now() })?;
        self.redeploy(consumer).await?;
        self.store.event("app", consumer, &t!("connected to {provider}: network {provider}-net, {}_URL={gate_url}", env_prefix(provider)))?;
        self.store.event("app", provider, &t!("{consumer} was connected to it"))?;
        self.app(consumer).await
    }

    pub async fn app_unlink(&self, consumer: &str, provider: &str) -> Result<AppView> {
        let _g = self.lock.lock().await;
        self.host_access_check(consumer)?;
        if let Some(p) = self.store.get_app(provider)? {
            if let Some(hook) = &p.manifest.hooks.on_revoke {
                for cap in &p.manifest.provides {
                    if let Err(e) = self.run_hook_for(&p, hook, &format!("app-{consumer}"), cap, &internal_url(&p)).await { tracing::warn!("on_revoke {provider} for {consumer}: {e:#}"); }
                }
            }
        }
        self.store.delete_secrets(&format!("link:{consumer}:{provider}"))?;
        self.store.delete_link(consumer, provider)?;
        self.redeploy(consumer).await?;
        self.store.event("app", consumer, &t!("disconnected from {provider}"))?;
        self.app(consumer).await
    }

    /// Shared app network: a second network `cloudos-shared` and the name `<app>.apps` for
    /// everyone in it.
    pub async fn app_set_shared(&self, name: &str, shared: bool) -> Result<AppView> {
        let _g = self.lock.lock().await;
        self.manifest(name)?;
        if self.store.get_app(name)?.is_some_and(|a| a.manifest.kind == AppKind::External) { bail!(said!("{name}: an external service, it does not join the shared network of apps")); }
        self.host_access_check(name)?;
        if shared {
            self.docker.ensure_bridge_network(SHARED_NET, HashMap::from([("cloudos.kind".into(), "shared".into())])).await?;
        }
        self.store.put_kv(&format!("app.shared.{name}"), &serde_json::Value::Bool(shared))?;
        self.redeploy(name).await?;
        self.store.event("app", name, if shared { t!("joined the shared network of apps") } else { t!("left the shared network of apps") })?;
        self.app(name).await
    }
}

impl Service {
    /// Rotate a generated app secret (password, token): a new value of the same shape, a stack redeploy. Works for
    /// apps that read env at start; those that stored the password at initialization must be changed inside them.
    pub async fn app_rotate_secret(&self, name: &str, key: &str) -> Result<AppView> {
        let _g = self.lock.lock().await;
        let m = self.manifest(name)?;
        let Some(EnvSpec::Generate { generate }) = m.env.get(key) else { bail!(said!("{key}: only a generated secret can be changed (generate in the manifest)")) };
        self.host_access_check(name)?;
        let v = store::generate(*generate);
        self.store.put_secret(&format!("app:{name}"), key, &v)?;
        self.redeploy(name).await?;
        self.store.event("app", name, &t!("the secret {key} was changed, the stack is redeployed"))?;
        self.app(name).await
    }

    /// User note for the app (the account from the first-run wizard etc.) — stored encrypted.
    pub fn app_note(&self, name: &str) -> Result<String> {
        self.manifest(name)?;
        let t = self.store.get_secret(&format!("note:{name}"), "text")?.unwrap_or_default();
        if !t.is_empty() { self.store.event("app", name, t!("the note was shown"))?; }
        Ok(t)
    }
    pub fn app_set_note(&self, name: &str, text: &str) -> Result<()> {
        self.manifest(name)?;
        let scope = format!("note:{name}");
        if text.trim().is_empty() { self.store.delete_secrets(&scope)?; } else { self.store.put_secret(&scope, "text", text)?; }
        Ok(())
    }
}

/// App data directory: create the missing levels with the default owner (1000:1000, see appdata.rs). The exact owner per
/// compose and image is set by `Service::prepare_data_dirs`; existing directories are left alone here.
pub fn ensure_data_dir(dir: &std::path::Path) -> Result<()> {
    let mut missing: Vec<std::path::PathBuf> = Vec::new();
    let mut p = dir.to_path_buf();
    while !p.exists() {
        missing.push(p.clone());
        match p.parent() { Some(par) => p = par.to_path_buf(), None => break }
    }
    std::fs::create_dir_all(dir)?;
    for d in missing {
        let _ = std::os::unix::fs::chown(&d, Some(crate::appdata::DEFAULT_OWNER.0), Some(crate::appdata::DEFAULT_OWNER.1));
    }
    Ok(())
}

#[cfg(test)]
mod network_before_install_tests {
    //! The adapter's install waits for the workspace's network (`agentd::NetWait`). The fake Incus answers the instance
    //! list with or without an IPv4 address on eth0 and writes into one list, in the order they came, every look at that
    //! list, every command run in the workspace and every file placed there.
    use super::*;
    use serde_json::{json, Value};
    use std::sync::Mutex;
    use std::time::Duration;

    const INST: &str = "ws-admin-alpha";
    /// The command of `agentd::deploy` that reloads systemd and restarts the adapter.
    const RESTART: &str = "exec: sh -c systemctl daemon-reload && systemctl enable cloudos-agentd >/dev/null 2>&1; systemctl restart cloudos-agentd";
    const BINARY: &str = "push: /usr/local/bin/cloudos-agentd.new";

    #[derive(Default)]
    struct Fake {
        /// From which look on the list gives the address (0 — from the first); None — never.
        address_from: Option<usize>,
        /// The instance list is refused (the one instance is still answered): an Incus that cannot tell.
        list_fails: bool,
        looks: usize,
        /// `look: address` / `look: none`, `exec: <command>`, `push: <path>`.
        log: Vec<String>,
        files: HashMap<String, Vec<u8>>,
    }

    async fn fake_incus(dir: &std::path::Path, fake: Arc<Mutex<Fake>>) -> std::path::PathBuf {
        use axum::response::IntoResponse;
        let sock = dir.join("incus.sock");
        let l = tokio::net::UnixListener::bind(&sock).unwrap();
        let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, body: axum::body::Bytes| { let fake = fake.clone(); async move {
            let ok = |m: Value| axum::Json(json!({ "type": "sync", "status_code": 200, "metadata": m })).into_response();
            let missing = || (axum::http::StatusCode::NOT_FOUND, axum::Json(json!({ "type": "error", "error": "not found", "error_code": 404 }))).into_response();
            let path = uri.query().and_then(|q| q.strip_prefix("path=")).map(|p| urlencoding::decode(p).unwrap().into_owned()).unwrap_or_default();
            let parts: Vec<&str> = uri.path().trim_start_matches('/').split('/').collect();
            let mut f = fake.lock().unwrap();
            match (method.as_str(), parts.as_slice()) {
                ("GET", ["1.0", "instances"]) if f.list_fails => { f.looks += 1; f.log.push("look: fails".into()); missing() }
                ("GET", ["1.0", "instances"]) => {
                    let up = f.address_from.is_some_and(|n| f.looks >= n);
                    f.looks += 1;
                    f.log.push(format!("look: {}", if up { "address" } else { "none" }));
                    // a link-local IPv6 address is there either way: it is not an address the core can reach
                    let mut addresses = vec![json!({ "family": "inet6", "address": "fe80::1", "scope": "link" })];
                    if up { addresses.push(json!({ "family": "inet", "address": "10.77.1.5", "scope": "global" })); }
                    ok(json!([{ "name": INST, "status": "Running", "state": { "network": { "eth0": { "addresses": addresses } } } }]))
                }
                ("GET", ["1.0", "instances", _]) => ok(json!({ "name": INST, "status": "Running" })),
                ("GET", ["1.0", "instances", _, "files"]) => match f.files.get(&path) { Some(b) => b.clone().into_response(), None => missing() },
                ("POST", ["1.0", "instances", _, "files"]) => { f.log.push(format!("push: {path}")); f.files.insert(path, body.to_vec()); ok(json!({})) }
                ("POST", ["1.0", "instances", _, "exec"]) => {
                    let cmd: Vec<String> = serde_json::from_slice::<Value>(&body).ok().and_then(|v| serde_json::from_value(v["command"].clone()).ok()).unwrap_or_default();
                    f.log.push(format!("exec: {}", cmd.join(" ")));
                    ok(json!({ "metadata": { "return": 0, "output": {} } }))
                }
                _ => missing(),
            }
        } });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        sock
    }

    /// A core with project `alpha`, its workspace running in the fake. The embedded adapter is empty unless agentd was
    /// built before cloudd, so the tests give one through the development override: any small file does — the fake
    /// only records that it was placed — and the crate's manifest is always there (nothing to write or clean up).
    async fn core(fake: &Arc<Mutex<Fake>>) -> (Service, ProjectState, tempfile::TempDir) {
        static ADAPTER: std::sync::Once = std::sync::Once::new();
        ADAPTER.call_once(|| std::env::set_var("CLOUDD_AGENTD_BIN", concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")));
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
        crate::tests::add_project(&s, "alpha", 1);
        let st = s.store.get_project("alpha").unwrap().unwrap();
        (s, st, d)
    }

    /// A command that makes systemd run its generators again: `daemon-reload`, and `enable`, which asks for one itself.
    fn reloads(entry: &str) -> bool {
        entry.starts_with("exec: ") && (entry.contains("daemon-reload") || entry.contains("systemctl enable"))
    }

    fn net_events(s: &Service) -> Vec<String> {
        s.store.recent_events(100).unwrap().into_iter().filter(|e| e.message.starts_with("the workspace's network")).map(|e| e.message).collect()
    }

    /// Seen on a live server: a workspace just started has no address for a few looks. Nothing that reloads systemd runs
    /// in it before the address is there; then the install goes on, and nothing is repaired.
    #[tokio::test]
    async fn nothing_reloads_systemd_in_a_workspace_before_it_has_its_address() {
        let fake = Arc::new(Mutex::new(Fake { address_from: Some(3), ..Default::default() }));
        let (s, st, _d) = core(&fake).await;
        let w = crate::agentd::NetWait { first: Duration::from_secs(10), repaired: Duration::from_secs(10), every: Duration::from_millis(5) };
        s.push_workspace_env_within(&st, &w).await;
        let log = fake.lock().unwrap().log.clone();
        let up = log.iter().position(|e| e == "look: address").unwrap_or_else(|| panic!("the address was never looked for: {log:#?}"));
        assert_eq!(log[..up].iter().filter(|e| *e == "look: none").count(), 3, "{log:#?}");
        let reload_at: Vec<usize> = log.iter().enumerate().filter(|(_, e)| reloads(e)).map(|(i, _)| i).collect();
        assert!(!reload_at.is_empty() && reload_at.iter().all(|i| *i > up), "a reload before the address: {log:#?}");
        assert!(log[up..].iter().any(|e| e == BINARY) && log[up..].iter().any(|e| e == RESTART), "the install: {log:#?}");
        assert!(!log.iter().any(|e| e.contains("networkctl")), "{log:#?}");
        assert!(net_events(&s).is_empty());
    }

    /// A workspace that never gets its address — what the race leaves behind: after the first wait networkd is asked once
    /// to read its configuration again, the core waits once more and the install goes on; one event says so.
    #[tokio::test]
    async fn a_workspace_without_an_address_is_repaired_once_and_still_gets_its_adapter() {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let (s, st, _d) = core(&fake).await;
        let w = crate::agentd::NetWait { first: Duration::from_millis(80), repaired: Duration::from_millis(40), every: Duration::from_millis(10) };
        let t0 = std::time::Instant::now();
        s.push_workspace_env_within(&st, &w).await;
        let elapsed = t0.elapsed();
        let log = fake.lock().unwrap().log.clone();
        let repairs: Vec<usize> = log.iter().enumerate().filter(|(_, e)| *e == "exec: networkctl reload").map(|(i, _)| i).collect();
        assert_eq!(repairs.len(), 1, "one repair: {log:#?}");
        let r = repairs[0];
        assert!(log[..r].iter().filter(|e| *e == "look: none").count() >= 2 && !log[..r].iter().any(|e| reloads(e)), "the repair after the wait, nothing reloaded before it: {log:#?}");
        assert!(log[r..].iter().any(|e| e == "look: none"), "looked again after the repair: {log:#?}");
        assert!(log[r..].iter().any(|e| e == BINARY) && log[r..].iter().any(|e| e == RESTART), "the install went on: {log:#?}");
        assert!(elapsed >= w.first + w.repaired, "both waits: {elapsed:?}");
        let events = net_events(&s);
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(events[0].contains("to re-read the network settings") && events[0].contains("there is still no address"), "{}", events[0]);
    }

    /// An Incus that does not answer the instance list is not waited out — some callers hold the core's lock meanwhile:
    /// three looks, no repair, no event, and the install goes on as it did before.
    #[tokio::test]
    async fn an_incus_that_cannot_tell_is_not_waited_out() {
        let fake = Arc::new(Mutex::new(Fake { list_fails: true, ..Default::default() }));
        let (s, st, _d) = core(&fake).await;
        let w = crate::agentd::NetWait { first: Duration::from_secs(30), repaired: Duration::from_secs(15), every: Duration::from_millis(5) };
        let t0 = std::time::Instant::now();
        s.push_workspace_env_within(&st, &w).await;
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
        let log = fake.lock().unwrap().log.clone();
        assert_eq!(log.iter().filter(|e| e.starts_with("look: ")).collect::<Vec<_>>(), ["look: fails"; 3], "{log:#?}");
        assert!(!log.iter().any(|e| e.contains("networkctl")) && log.iter().any(|e| e == RESTART), "{log:#?}");
        assert!(net_events(&s).is_empty());
    }

    /// A workspace that has its address, with the core's own waits: one look, no wait, no repair, no event.
    #[tokio::test]
    async fn a_workspace_with_its_address_is_not_delayed() {
        let fake = Arc::new(Mutex::new(Fake { address_from: Some(0), ..Default::default() }));
        let (s, st, _d) = core(&fake).await;
        let t0 = std::time::Instant::now();
        s.push_workspace_env(&st).await;
        assert!(t0.elapsed() < crate::agentd::NET_WAIT_FIRST / 3, "{:?}", t0.elapsed());
        let log = fake.lock().unwrap().log.clone();
        assert_eq!(log.iter().filter(|e| e.starts_with("look: ")).collect::<Vec<_>>(), ["look: address"], "{log:#?}");
        assert!(log.iter().any(|e| e == RESTART), "the install: {log:#?}");
        assert!(!log.iter().any(|e| e.contains("networkctl")), "{log:#?}");
        assert!(net_events(&s).is_empty());
    }

    /// A comment of env.sh written in other words — an update of the core — puts the file anew and restarts nothing: the Coder agent, and with it
    /// the editor and the terminals, is restarted for a value alone.
    #[tokio::test]
    async fn a_comment_in_other_words_restarts_nothing() {
        let fake = Arc::new(Mutex::new(Fake { address_from: Some(0), ..Default::default() }));
        let (s, st, _d) = core(&fake).await;
        s.push_workspace_env(&st).await;
        let again = |from: &str, to: &str| {
            let mut f = fake.lock().unwrap();
            let was = String::from_utf8(f.files["/etc/cloudos/env.sh"].clone()).unwrap();
            assert!(was.contains(from), "{was}");
            f.files.insert("/etc/cloudos/env.sh".into(), was.replacen(from, to, 1).into_bytes());
            f.log.clear();
        };
        let did = || { let l = fake.lock().unwrap().log.clone(); (l.iter().any(|e| e == "push: /etc/cloudos/env.sh"), l.iter().any(|e| e.contains("try-restart coder-agent"))) };
        again("rendered by cloudd", "written by the core");
        assert!(s.push_workspace_env(&st).await, "the file is another one");
        assert_eq!(did(), (true, false));
        again("export DO_NOT_TRACK=1", "export DO_NOT_TRACK=0");
        s.push_workspace_env(&st).await;
        assert_eq!(did(), (true, true));
    }

    /// No telemetry. A workspace's env file carries the switch of every engine that reads one from its environment; Codex,
    /// which reads none, gets its managed file with the analytics and the upload of feedback off; the policy of Claude Code
    /// carries its own switches beside the ones it had. OpenTelemetry is not switched off for the workspace — the owner's
    /// own programs there may export it. A second push places nothing anew.
    #[tokio::test]
    async fn a_workspace_is_told_to_send_no_telemetry() {
        let fake = Arc::new(Mutex::new(Fake { address_from: Some(0), ..Default::default() }));
        let (s, st, _d) = core(&fake).await;
        s.push_workspace_env(&st).await;
        let file = |path: &str| String::from_utf8(fake.lock().unwrap().files.get(path).cloned().unwrap_or_else(|| panic!("{path} was not placed"))).unwrap();
        let env = file("/etc/cloudos/env.sh");
        for (k, v) in crate::agentd::NO_TELEMETRY_ENV { assert_eq!(env.lines().filter(|l| *l == format!("export {k}={v}")).count(), 1, "{k}: {env}"); }
        for must in ["DO_NOT_TRACK", "DISABLE_TELEMETRY", "DISABLE_ERROR_REPORTING", "DISABLE_FEEDBACK_COMMAND", "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "PI_TELEMETRY", "PI_AUTO_QA", "ANTIGRAVITY_DISABLE_TELEMETRY", "DSH_TELEMETRY_DISABLED"] {
            assert!(crate::agentd::NO_TELEMETRY_ENV.iter().any(|(k, _)| *k == must), "{must} is among the switches");
        }
        assert!(!env.contains("OTEL_"), "{env}");
        // every line of the file is a comment or an export a shell reads as it stands
        assert!(env.lines().all(|l| l.starts_with("# ") || l.starts_with("export ")), "{env}");
        let codex = file(crate::agentd::CODEX_MANAGED_PATH);
        let tables: Vec<&str> = codex.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).collect();
        assert_eq!(tables, ["[analytics]", "enabled = false", "[feedback]", "enabled = false"], "{codex}");
        let policy: Value = serde_json::from_str(&file(crate::agentd::POLICY_PATH)).unwrap();
        for k in crate::agentd::CLAUDE_NO_TELEMETRY { assert_eq!(policy["env"][*k], "1", "{k}: {policy}"); }
        assert_eq!((policy["env"]["DISABLE_AUTOUPDATER"].as_str(), policy["feedbackSurveyRate"].as_i64(), policy["cleanupPeriodDays"].as_i64()), (Some("1"), Some(0), Some(3650)), "{policy}");
        assert_eq!(policy["skipWebFetchPreflight"], true, "a page's host is not told to anyone before the page is read: {policy}");
        assert_eq!(policy["env"].as_object().map(|o| o.len()), Some(crate::agentd::CLAUDE_NO_TELEMETRY.len() + 1), "nothing of another engine in the policy of Claude Code: {policy}");
        let placed = |f: &Arc<Mutex<Fake>>| f.lock().unwrap().log.iter().filter(|e| ["/etc/cloudos/env.sh", crate::agentd::POLICY_PATH, crate::agentd::CODEX_MANAGED_PATH].iter().any(|p| **e == format!("push: {p}"))).count();
        let before = placed(&fake);
        assert_eq!(before, 3, "the env file, the policy and Codex's file, once each: {:#?}", fake.lock().unwrap().log);
        s.push_workspace_env(&st).await;
        assert_eq!(placed(&fake), before, "what is there already is not placed again: {:#?}", fake.lock().unwrap().log);
    }
}
