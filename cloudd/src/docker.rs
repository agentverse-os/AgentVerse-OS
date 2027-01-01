//! Docker via bollard: the project macvlan network on the Incus bridge, the gate container (Caddy), app
//! networks, gate connect/disconnect (grant/revoke), Caddy reload inside the gate.

use anyhow::{anyhow, bail, Context, Result};
use bollard::container::{Config as ContainerConfig, CreateContainerOptions, ListContainersOptions, RemoveContainerOptions, StartContainerOptions};
use bollard::exec::{CreateExecOptions, StartExecResults};
use bollard::image::CreateImageOptions;
use bollard::network::{ConnectNetworkOptions, CreateNetworkOptions, DisconnectNetworkOptions, InspectNetworkOptions};
use bollard::secret::{EndpointIpamConfig, EndpointSettings, HostConfig, Ipam, IpamConfig, RestartPolicy, RestartPolicyNameEnum};
use bollard::Docker;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::Path;

pub const GATE_IMAGE: &str = "caddy:2";
/// The version of what a gate container may do (`gate_host_config`), kept in its label `cloudos.gate.spec`: a gate made by
/// an earlier version of the core — no such label, or another value — is made anew at the core's start
/// (`Service::remake_old_gates`).
pub const GATE_SPEC: &str = "2";
const GATE_SPEC_LABEL: &str = "cloudos.gate.spec";

/// The longest the core waits for a gate to say that it reads its file.
pub const RELOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Between two attempts at a Caddy that does not take commands yet.
const ADMIN_PAUSE: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 20 } else { 600 });

/// How often, and with which pause, Docker is asked how a command in a container ended when its output has.
const EXEC_LOOKS: u32 = 40;
const EXEC_PAUSE: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 5 } else { 50 });

/// What became of telling a gate to read its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reloaded {
    Yes,
    /// Caddy read the file and does not take it: the configuration of before runs on.
    Refused(String),
    /// Nobody listens on Caddy's admin port (a process that started without it, or is only starting).
    NoAdmin(String),
}

/// `caddy reload` by its exit code and words; None — neither done nor refused (killed for memory, a file that could not be
/// opened): it is not known.
pub(crate) fn reloaded(code: i64, out: &str) -> Option<Reloaded> {
    let says = |words: &[&str]| words.iter().any(|w| out.contains(w));
    match code {
        0 => Some(Reloaded::Yes),
        // the file does not parse, or the running process would not load what it says (HTTP 400)
        _ if says(&["adapting config using", "caddy responded with error: HTTP 4"]) => Some(Reloaded::Refused(out.trim().to_string())),
        _ if says(&["connection refused", "dial tcp"]) => Some(Reloaded::NoAdmin(out.trim().to_string())),
        _ => None,
    }
}

/// The labels of a gate container.
pub(crate) fn gate_labels() -> HashMap<String, String> {
    HashMap::from([("cloudos.kind".to_string(), "gate".to_string()), (GATE_SPEC_LABEL.to_string(), GATE_SPEC.to_string())])
}

/// Whether a gate with these labels was made with the limits of this version.
pub(crate) fn gate_current(labels: &HashMap<String, String>) -> bool { labels.get(GATE_SPEC_LABEL).map(String::as_str) == Some(GATE_SPEC) }

/// What a gate container runs with. The gate is a reverse proxy and nothing else, and it stands with one foot on its
/// project's bridge and the other on the networks of the apps and of the way out — so it must not be a router between
/// them, and must not be able to forge packets if it is ever taken over:
/// - `net.ipv4.ip_forward=0` in its network namespace. A container's namespace starts with the host's value, which is 1
///   (the host routes for the workspaces): until this limit a workspace could send through its own gate — `ip route add
///   <app network> via <the gate's address>` — to the networks the gate is attached to and to the host's address on them,
///   past the gate's own routes and past the rules of the workspaces' network. Seen on a live server: the orchestrator's
///   port answered a workspace this way. `/proc/sys` is read-only in the container, so the gate cannot turn it back on;
/// - no capability but binding port 80: no raw sockets (a forged source address, ARP answers for another's address), no
///   change of owner or of permissions it does not need; and no new privileges through a set-id file.
pub(crate) fn gate_host_config(macvlan: &str, caddyfile_dir: &Path) -> HostConfig {
    HostConfig {
        binds: Some(vec![format!("{}:/etc/caddy:ro", caddyfile_dir.display())]),
        restart_policy: Some(RestartPolicy { name: Some(RestartPolicyNameEnum::UNLESS_STOPPED), ..Default::default() }),
        network_mode: Some(macvlan.to_string()),
        memory: Some(128 * 1024 * 1024),
        cap_drop: Some(vec!["ALL".to_string()]),
        cap_add: Some(vec!["NET_BIND_SERVICE".to_string()]),
        security_opt: Some(vec!["no-new-privileges".to_string()]),
        sysctls: Some(HashMap::from([("net.ipv4.ip_forward".to_string(), "0".to_string())])),
        ..Default::default()
    }
}

#[derive(Clone)]
pub struct DockerRt {
    pub docker: Docker,
}

#[derive(Debug, Clone, Default)]
pub struct ContainerFacts {
    pub pid: Option<i64>,
    pub running: bool,
    /// (source on the host, destination in the container)
    pub mounts: Vec<(String, String)>,
    /// (network, the container's address in it, prefix length), sorted by network name
    pub networks: Vec<(String, String, u8)>,
    pub labels: HashMap<String, String>,
}

impl DockerRt {
    pub fn new(socket: &Path) -> Result<Self> {
        let docker = Docker::connect_with_unix(socket.to_str().unwrap_or("/var/run/docker.sock"), 60, bollard::API_DEFAULT_VERSION)?;
        Ok(Self { docker })
    }

    pub async fn ping(&self) -> Result<String> {
        let v = self.docker.version().await?;
        Ok(v.version.unwrap_or_default())
    }

    pub async fn network_exists(&self, name: &str) -> Result<bool> {
        match self.docker.inspect_network(name, None::<InspectNetworkOptions<String>>).await {
            Ok(_) => Ok(true),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// App network `<app>-net` — created by the core, compose marks it `external: true`.
    pub async fn ensure_bridge_network(&self, name: &str, labels: HashMap<String, String>) -> Result<()> {
        if self.network_exists(name).await? {
            return Ok(());
        }
        self.docker
            .create_network(CreateNetworkOptions { name: name.to_string(), driver: "bridge".to_string(), labels, ..Default::default() })
            .await?;
        Ok(())
    }

    /// macvlan with parent = the project's Incus bridge: the gate gets an interface right in
    /// `net-<project>`.
    pub async fn ensure_macvlan(&self, name: &str, parent: &str, subnet: &str, gateway: &str, ip_range: &str) -> Result<()> {
        if self.network_exists(name).await? {
            return Ok(());
        }
        let mut opts = HashMap::new();
        opts.insert("parent".to_string(), parent.to_string());
        self.docker
            .create_network(CreateNetworkOptions {
                name: name.to_string(),
                driver: "macvlan".to_string(),
                options: opts,
                ipam: Ipam {
                    config: Some(vec![IpamConfig {
                        subnet: Some(subnet.to_string()),
                        gateway: Some(gateway.to_string()),
                        ip_range: Some(ip_range.to_string()),
                        ..Default::default()
                    }]),
                    ..Default::default()
                },
                labels: HashMap::from([("cloudos.kind".to_string(), "project-macvlan".to_string())]),
                ..Default::default()
            })
            .await?;
        Ok(())
    }

    pub async fn remove_network(&self, name: &str) -> Result<()> {
        if self.network_exists(name).await? {
            self.docker.remove_network(name).await?;
        }
        Ok(())
    }

    pub async fn container_exists(&self, name: &str) -> Result<bool> {
        match self.docker.inspect_container(name, None::<bollard::query_parameters::InspectContainerOptions>).await {
            Ok(_) => Ok(true),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn container_state(&self, name: &str) -> Result<Option<String>> {
        match self.docker.inspect_container(name, None::<bollard::query_parameters::InspectContainerOptions>).await {
            Ok(c) => Ok(c.state.and_then(|s| s.status).map(|s| s.to_string())),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Id of the image a container was created from (`sha256:…`); None — no such container.
    pub async fn container_image_id(&self, name: &str) -> Result<Option<String>> {
        match self.docker.inspect_container(name, None::<bollard::query_parameters::InspectContainerOptions>).await {
            Ok(c) => Ok(c.image),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Id of the image a tag points to on this host right now; None — the image is not pulled.
    pub async fn image_id(&self, image: &str) -> Result<Option<String>> {
        match self.docker.inspect_image(image).await {
            Ok(i) => Ok(i.id),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Host pid of the main process of a running container (`/proc/<pid>/root` is the container's view of the filesystem)
    pub async fn container_pid(&self, name: &str) -> Result<Option<i64>> {
        match self.docker.inspect_container(name, None::<bollard::query_parameters::InspectContainerOptions>).await {
            Ok(c) => Ok(c.state.and_then(|s| s.pid).filter(|p| *p > 0)),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// One inspect of a container for what the edge logic needs: its mounts, its addresses in the docker networks, the
    /// compose labels and the pid. None — there is no such container.
    pub async fn container_facts(&self, name: &str) -> Result<Option<ContainerFacts>> {
        let c = match self.docker.inspect_container(name, None::<bollard::query_parameters::InspectContainerOptions>).await {
            Ok(c) => c,
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mounts = c.mounts.unwrap_or_default().into_iter().filter_map(|m| Some((m.source?, m.destination?))).collect();
        let mut networks: Vec<(String, String, u8)> = c.network_settings.and_then(|n| n.networks).unwrap_or_default().into_iter()
            .filter_map(|(name, e)| { let ip = e.ip_address.filter(|s| !s.is_empty())?; Some((name, ip, e.ip_prefix_len.and_then(|l| u8::try_from(l).ok()).unwrap_or(24))) }).collect();
        networks.sort();
        Ok(Some(ContainerFacts {
            pid: c.state.as_ref().and_then(|s| s.pid).filter(|p| *p > 0),
            running: c.state.and_then(|s| s.running).unwrap_or(false),
            mounts, networks,
            labels: c.config.and_then(|c| c.labels).unwrap_or_default(),
        }))
    }

    /// The running containers that have the host's `socket` bind-mounted: (name, pid, where they have it) — for the watch
    /// in `sockwatch.rs`.
    pub async fn socket_holders(&self, socket: &Path) -> Result<Vec<(String, i64, Vec<String>)>> {
        let list = self.docker.list_containers(Some(ListContainersOptions::<String> { all: false, ..Default::default() })).await?;
        let mut out = Vec::new();
        for c in list {
            let mounts: Vec<(String, String)> = c.mounts.unwrap_or_default().into_iter().filter_map(|m| Some((m.source?, m.destination?))).collect();
            let dests = crate::sockwatch::socket_mounts(&mounts, socket);
            if dests.is_empty() { continue }
            let Some(name) = c.names.unwrap_or_default().first().map(|n| n.trim_start_matches('/').to_string()) else { continue };
            if let Ok(Some(pid)) = self.container_pid(&name).await { out.push((name, pid, dests)); }
        }
        Ok(out)
    }

    pub async fn restart_container(&self, name: &str) -> Result<()> {
        self.docker.restart_container(name, None::<bollard::query_parameters::RestartContainerOptions>).await.map_err(Into::into)
    }

    pub async fn ensure_image(&self, image: &str) -> Result<()> {
        if self.docker.inspect_image(image).await.is_ok() {
            return Ok(());
        }
        let mut s = self.docker.create_image(Some(CreateImageOptions { from_image: image, ..Default::default() }), None, None);
        while let Some(r) = s.next().await {
            r.with_context(|| format!("pull {image}"))?;
        }
        Ok(())
    }

    /// `USER` from the image configuration: a number, `uid:gid` or a name. None — root or
    /// unset.
    pub async fn image_user(&self, image: &str) -> Result<Option<String>> {
        let i = self.docker.inspect_image(image).await?;
        Ok(i.config.and_then(|c| c.user).map(|u| u.trim().to_string()).filter(|u| !u.is_empty() && u != "0" && u != "root" && u != "0:0" && u != "root:root"))
    }

    /// A path inside the image as a tar archive without running the container (create → download → remove): directory owner,
    /// /etc/passwd. None — no such path in the image. Read at most 4 MB: we need the headers, not the content.
    pub async fn image_tar(&self, image: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let name = format!("cloudos-peek-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let cfg = ContainerConfig {
            image: Some(image.to_string()),
            entrypoint: Some(vec!["/bin/sh".to_string()]),
            cmd: Some(vec!["-c".to_string(), "true".to_string()]),
            labels: Some(HashMap::from([("cloudos.kind".to_string(), "peek".to_string())])),
            ..Default::default()
        };
        self.docker.create_container(Some(CreateContainerOptions { name: name.as_str(), platform: None }), cfg).await.with_context(|| said!("create {image} to look at {path}"))?;
        let mut s = self.docker.download_from_container(&name, Some(bollard::container::DownloadFromContainerOptions { path }));
        let mut buf = Vec::new();
        let mut err = None;
        while let Some(chunk) = s.next().await {
            match chunk {
                Ok(b) => { buf.extend_from_slice(&b); if buf.len() > 4 << 20 { break; } }
                Err(e) => { err = Some(e); break; }
            }
        }
        drop(s);
        let _ = self.docker.remove_container(&name, Some(RemoveContainerOptions { force: true, ..Default::default() })).await;
        match err {
            None => Ok(Some(buf)),
            Some(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(None),
            Some(e) => Err(e.into()),
        }
    }

    /// Project gate: Caddy on the macvlan with a static IP, the Caddyfile mounted from state_dir, restart
    /// unless-stopped.
    pub async fn ensure_gate(&self, name: &str, macvlan: &str, ip: &str, caddyfile_dir: &Path) -> Result<()> {
        if self.container_exists(name).await? {
            // an existing gate is only started here; a start that Docker refuses is the caller's business
            // (Service::ensure_gate_running recreates the network and the container)
            return self.start_container(name).await;
        }
        self.ensure_image(GATE_IMAGE).await?;
        let mut endpoints = HashMap::new();
        endpoints.insert(
            macvlan.to_string(),
            EndpointSettings { ipam_config: Some(EndpointIpamConfig { ipv4_address: Some(ip.to_string()), ..Default::default() }), ..Default::default() },
        );
        let cfg = ContainerConfig {
            image: Some(GATE_IMAGE.to_string()),
            labels: Some(gate_labels()),
            host_config: Some(gate_host_config(macvlan, caddyfile_dir)),
            networking_config: Some(bollard::container::NetworkingConfig { endpoints_config: endpoints }),
            ..Default::default()
        };
        self.docker.create_container(Some(CreateContainerOptions { name, platform: None }), cfg).await?;
        self.docker.start_container(name, None::<StartContainerOptions<String>>).await?;
        Ok(())
    }

    /// Whether the gate container `name` was made with the limits of this version (`GATE_SPEC`); None — there is none.
    pub async fn gate_is_current(&self, name: &str) -> Result<Option<bool>> {
        Ok(self.container_facts(name).await?.map(|f| gate_current(&f.labels)))
    }

    /// Start an existing container; "already started" (304) is not an error, anything else is returned to the caller.
    pub async fn start_container(&self, name: &str) -> Result<()> {
        match self.docker.start_container(name, None::<StartContainerOptions<String>>).await {
            Ok(()) => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 304, .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn remove_container(&self, name: &str) -> Result<()> {
        if self.container_exists(name).await? {
            self.docker.remove_container(name, Some(RemoveContainerOptions { force: true, ..Default::default() })).await?;
        }
        Ok(())
    }

    /// grant: the gate gets an interface in the app network — without a restart (StartedAt does not
    /// change).
    pub async fn connect(&self, network: &str, container: &str) -> Result<()> {
        match self.docker.connect_network(network, ConnectNetworkOptions { container, endpoint_config: EndpointSettings::default() }).await {
            Ok(()) => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 403, message }) if message.contains("already exists") => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 409, .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    /// Egress for an external provider: a bridge network with host NAT becomes the container's default gateway (gw_priority).
    /// Without the priority Docker takes the first network alphabetically — for the gate that may be the project macvlan, from
    /// where there is no path to the tailnet.
    pub async fn connect_gateway(&self, network: &str, container: &str, priority: i64) -> Result<()> {
        let endpoint_config = EndpointSettings { gw_priority: Some(priority), ..Default::default() };
        match self.docker.connect_network(network, ConnectNetworkOptions { container, endpoint_config }).await {
            Ok(()) => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 403, message }) if message.contains("already exists") => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 409, .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    pub async fn disconnect(&self, network: &str, container: &str) -> Result<()> {
        match self.docker.disconnect_network(network, DisconnectNetworkOptions { container, force: true }).await {
            Ok(()) => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError { message, .. }) if message.contains("is not connected") => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn exec(&self, container: &str, cmd: Vec<&str>) -> Result<String> {
        match self.exec_out(container, cmd).await? { (0, out) => Ok(out), (code, out) => Err(anyhow!(said!("exec in {container} ended with {code}: {out}"))) }
    }

    /// The exit code of a command in a container and everything it printed.
    async fn exec_out(&self, container: &str, cmd: Vec<&str>) -> Result<(i64, String)> {
        let exec = self
            .docker
            .create_exec(container, CreateExecOptions { cmd: Some(cmd), attach_stdout: Some(true), attach_stderr: Some(true), ..Default::default() })
            .await?;
        let mut out = String::new();
        if let StartExecResults::Attached { mut output, .. } = self.docker.start_exec(&exec.id, None).await? {
            while let Some(chunk) = output.next().await {
                out.push_str(&chunk?.to_string());
            }
        }
        // the output may end a moment before Docker has written down how the command did
        for _ in 0..EXEC_LOOKS {
            let info = self.docker.inspect_exec(&exec.id).await?;
            if let Some(code) = info.exit_code.filter(|_| info.running != Some(true)) { return Ok((code, out)) }
            tokio::time::sleep(EXEC_PAUSE).await;
        }
        Err(anyhow!(said!("exec in {container}: Docker did not say how the command ended: {out}")))
    }

    /// Tell the gate to read its Caddyfile, `RELOAD_WAIT` at most. Caddy starts the new configuration beside the old one:
    /// what is on its way ends under the old one (`gate.rs`, `STREAMS`), and one it does not take changes nothing. The
    /// container is never restarted here: that would cut everything (`Service::write_gate` says when it has to be). A
    /// container that has just started is asked again for a moment: its Caddy may not listen yet. An error — it is not known
    /// whether the gate reads the file.
    pub async fn reload_gate(&self, name: &str) -> Result<Reloaded> {
        for more in (0..5).rev() {
            let told = self.exec_out(name, vec!["caddy", "reload", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"]);
            let (code, out) = tokio::time::timeout(RELOAD_WAIT, told).await.map_err(|_| anyhow!(said!("caddy reload in {name}: no answer in {} s", RELOAD_WAIT.as_secs())))??;
            match reloaded(code, &out) {
                Some(Reloaded::NoAdmin(_)) if more > 0 => tokio::time::sleep(ADMIN_PAUSE).await,
                Some(r) => return Ok(r),
                None => bail!(said!("caddy reload in {name} ended with {code}: {}", out.trim())),
            }
        }
        unreachable!("the last attempt returns")
    }

    /// How many requests go through the gate now, by its Caddy's own count: an answer that is being sent and an open WebSocket
    /// are one each.
    pub async fn gate_requests(&self, name: &str) -> Result<u64> {
        let asked = self.exec_out(name, vec!["wget", "-q", "-O", "-", "http://127.0.0.1:2019/reverse_proxy/upstreams"]);
        let (code, out) = tokio::time::timeout(RELOAD_WAIT, asked).await.map_err(|_| anyhow!(said!("gate {name}: the count of requests was not read in {} s", RELOAD_WAIT.as_secs())))??;
        if code != 0 { bail!(said!("gate {name}: the count of requests was not read ({code}): {}", out.trim())) }
        let v: serde_json::Value = serde_json::from_str(out.trim()).with_context(|| said!("gate {name}: the count of requests is not understood"))?;
        Ok(v.as_array().into_iter().flatten().filter_map(|u| u["num_requests"].as_u64()).sum())
    }

    /// Containers of the app stack (by compose label) — for status.
    pub async fn stack_containers(&self, project: &str) -> Result<Vec<(String, String, String)>> {
        let mut filters = HashMap::new();
        filters.insert("label".to_string(), vec![format!("com.docker.compose.project={project}")]);
        let list = self.docker.list_containers(Some(ListContainersOptions { all: true, filters, ..Default::default() })).await?;
        Ok(list
            .into_iter()
            .map(|c| {
                (
                    c.names.unwrap_or_default().first().map(|n| n.trim_start_matches('/').to_string()).unwrap_or_default(),
                    c.image.unwrap_or_default(),
                    c.state.map(|s| s.to_string()).unwrap_or_default(),
                )
            })
            .collect())
    }

    /// Container IP in a specific network (for hooks from the host: the host sees bridge
    /// networks directly).
    pub async fn container_ip(&self, container: &str, network: &str) -> Result<String> {
        let c = self.docker.inspect_container(container, None::<bollard::query_parameters::InspectContainerOptions>).await?;
        c.network_settings
            .and_then(|n| n.networks)
            .and_then(|n| n.get(network).and_then(|e| e.ip_address.clone()))
            .filter(|ip| !ip.is_empty())
            .ok_or_else(|| anyhow!(said!("{container} has no address in the network {network}")))
    }

    /// Is the app endpoint reachable from the gate? (for health in Desktop) — a simple check via `wget` in the gate is
    /// unnecessary; look at the network.
    pub async fn gate_networks(&self, gate: &str) -> Result<Vec<String>> {
        let c = self.docker.inspect_container(gate, None::<bollard::query_parameters::InspectContainerOptions>).await?;
        Ok(c.network_settings.and_then(|n| n.networks).map(|n| n.keys().cloned().collect()).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a gate container may do: it does not route between its networks and holds no capability but binding its
    /// port; and a gate made without these limits is told from one made with them.
    #[test]
    fn a_gate_does_not_route_and_holds_no_capability_but_its_port() {
        let h = gate_host_config("mv-net-alpha", Path::new("/var/lib/cloudos/gates/alpha"));
        assert_eq!(h.sysctls.as_ref().and_then(|s| s.get("net.ipv4.ip_forward")).map(String::as_str), Some("0"), "a container's namespace starts with the host's value — 1");
        assert_eq!(h.cap_drop, Some(vec!["ALL".to_string()]));
        assert_eq!(h.cap_add, Some(vec!["NET_BIND_SERVICE".to_string()]));
        assert_eq!(h.security_opt, Some(vec!["no-new-privileges".to_string()]));
        // what it had before stays: its configuration read-only, its network, its memory limit, its restart policy
        assert_eq!(h.binds, Some(vec!["/var/lib/cloudos/gates/alpha:/etc/caddy:ro".to_string()]));
        assert_eq!((h.network_mode.as_deref(), h.memory), (Some("mv-net-alpha"), Some(128 * 1024 * 1024)));
        assert_eq!(h.restart_policy.and_then(|r| r.name), Some(RestartPolicyNameEnum::UNLESS_STOPPED));
        assert!(h.privileged.is_none() && h.cap_add.as_ref().unwrap().len() == 1);
        // the label: this version's gate is current; one of the released version (only `cloudos.kind`), of another
        // version, or a container that is no gate at all is not
        assert!(gate_current(&gate_labels()));
        assert_eq!(gate_labels().get("cloudos.kind").map(String::as_str), Some("gate"));
        assert!(!gate_current(&HashMap::from([("cloudos.kind".to_string(), "gate".to_string())])));
        assert!(!gate_current(&HashMap::from([("cloudos.gate.spec".to_string(), "1".to_string())])));
        assert!(!gate_current(&HashMap::new()));
    }
}
