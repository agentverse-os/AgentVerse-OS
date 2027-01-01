//! Monitor (2.9: health and consumption only, no time series on disk): a collector of host, Docker container and
//! Incus instance metrics every 5 s with a 5-minute ring history — for the "System monitor" widget and the System
//! tab.

use crate::docker::DockerRt;
use crate::incus::Incus;
use bollard::query_parameters::StatsOptions;
use futures_util::StreamExt;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, RwLock};
use sysinfo::{Disks, System};
use utoipa::ToSchema;

pub const HISTORY: usize = 60;

#[derive(Debug, Clone, Serialize, ToSchema, Default)]
pub struct HostSample {
    pub at: String,
    pub cpu_pct: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub load1: f32,
    pub load5: f32,
    pub load15: f32,
    pub uptime_s: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DiskInfo {
    pub mount: String,
    pub total: u64,
    pub avail: u64,
    pub fs: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ContainerStat {
    pub name: String,
    pub app: Option<String>,
    pub cpu_pct: f32,
    pub mem_used: u64,
    pub mem_limit: u64,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct InstanceStat {
    pub name: String,
    pub status: String,
    pub cpu_pct: f32,
    pub mem_used: u64,
    pub disk_used: u64,
    pub processes: i64,
}

/// A ZFS pool as `zpool list` sees it, with what its top-level datasets hold. Mount points of one pool all report the
/// same free space, so the pool is what a reader wants to see — and its fill level is what limits scheduled snapshots.
#[derive(Debug, Clone, Serialize, ToSchema, PartialEq, Default)]
pub struct PoolInfo {
    pub name: String,
    pub size: u64,
    pub alloc: u64,
    pub free: u64,
    /// percent, as `zpool list` rounds it — the figure the snapshot schedule compares with its limit
    pub capacity: u32,
    pub health: String,
    /// top-level datasets, the largest first
    pub datasets: Vec<PoolDataset>,
}

/// A top-level dataset of a pool: its name without the pool and the bytes it holds, snapshots and children included.
#[derive(Debug, Clone, Serialize, ToSchema, PartialEq, Default)]
pub struct PoolDataset {
    pub name: String,
    pub used: u64,
}

/// The answers of `zpool list -Hp -o name,size,allocated,free,capacity,health` and `zfs list -Hp -o name,used -d 1`
/// as pools. A line that does not parse is skipped: the monitor shows what it could read.
pub fn parse_pools(zpool: &str, zfs: &str) -> Vec<PoolInfo> {
    let mut pools: Vec<PoolInfo> = zpool.lines().filter_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() < 6 { return None; }
        Some(PoolInfo { name: f[0].to_string(), size: f[1].trim().parse().ok()?, alloc: f[2].trim().parse().ok()?, free: f[3].trim().parse().ok()?,
            capacity: f[4].trim().trim_end_matches('%').parse().ok()?, health: f[5].trim().to_string(), datasets: Vec::new() })
    }).collect();
    for l in zfs.lines() {
        let mut f = l.split('\t');
        let (Some(name), Some(used)) = (f.next(), f.next()) else { continue };
        // depth 1 gives the pool itself and its children; only the children are wanted
        let Some((pool, child)) = name.split_once('/') else { continue };
        if child.contains('/') { continue; }
        let Ok(used) = used.trim().parse::<u64>() else { continue };
        if let Some(p) = pools.iter_mut().find(|p| p.name == pool) { p.datasets.push(PoolDataset { name: child.to_string(), used }); }
    }
    for p in &mut pools { p.datasets.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.name.cmp(&b.name))); }
    pools
}

/// How often the pools are asked about: they change slowly, and each question is two processes.
const POOLS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// The pools as they are now; empty — no ZFS here, or `zpool` did not answer in 8 s.
pub(crate) async fn read_pools() -> Vec<PoolInfo> {
    let ask = |cmd: &'static str, args: &'static [&'static str]| async move {
        match tokio::time::timeout(std::time::Duration::from_secs(8), crate::backup::run(cmd, args)).await { Ok(Ok(out)) => out, _ => String::new() }
    };
    let zpool = ask("zpool", &["list", "-Hp", "-o", "name,size,allocated,free,capacity,health"]).await;
    if zpool.trim().is_empty() { return Vec::new(); }
    let zfs = ask("zfs", &["list", "-Hp", "-o", "name,used", "-d", "1", "-t", "filesystem,volume"]).await;
    parse_pools(&zpool, &zfs)
}

#[derive(Debug, Clone, Serialize, ToSchema, Default)]
pub struct Snapshot {
    pub host: HostSample,
    pub disks: Vec<DiskInfo>,
    /// ZFS pools (empty where there is no ZFS); refreshed once a minute
    #[serde(default)]
    pub pools: Vec<PoolInfo>,
    /// the pool fill level, percent, from which the scheduled snapshots stop growing in number (backup.rs)
    pub pool_full_pct: u32,
    /// …and the one from which no new scheduled snapshot is taken
    pub pool_critical_pct: u32,
    pub containers: Vec<ContainerStat>,
    pub instances: Vec<InstanceStat>,
    /// history of host CPU% and memory, old → new
    pub history_cpu: Vec<f32>,
    pub history_mem: Vec<u64>,
    pub cores: usize,
}

#[derive(Clone)]
pub struct Monitor {
    inner: Arc<RwLock<Inner>>,
}

struct Inner {
    sys: System,
    snap: Snapshot,
    hist_cpu: VecDeque<f32>,
    hist_mem: VecDeque<u64>,
    /// for the CPU% of Incus instances: the previous cpu usage
    /// (ns) and time
    incus_prev: HashMap<String, (u64, std::time::Instant)>,
    pools: Vec<PoolInfo>,
    pools_at: Option<std::time::Instant>,
    /// troubles of the server for the owner (alerts.rs); None until there is a first list
    alerts: Option<Vec<serde_json::Value>>,
}

impl Monitor {
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        Self { inner: Arc::new(RwLock::new(Inner { sys, snap: Snapshot::default(), hist_cpu: VecDeque::new(), hist_mem: VecDeque::new(), incus_prev: HashMap::new(), pools: Vec::new(), pools_at: None, alerts: None })) }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.read().map(|i| i.snap.clone()).unwrap_or_default()
    }

    pub fn alerts(&self) -> Option<Vec<serde_json::Value>> { self.inner.read().ok()?.alerts.clone() }
    pub fn set_alerts(&self, list: Vec<serde_json::Value>) { if let Ok(mut g) = self.inner.write() { g.alerts = Some(list); } }

    /// Background collector: every 5 s.
    pub fn spawn(self, docker: DockerRt, incus: Incus, apps: impl Fn() -> Vec<String> + Send + Sync + 'static) {
        tokio::spawn(async move {
            loop {
                self.tick(&docker, &incus, &apps).await;
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        });
    }

    async fn tick(&self, docker: &DockerRt, incus: &Incus, apps: &(impl Fn() -> Vec<String> + Send + Sync)) {
        // ---- host ----
        let (host, cores) = {
            let mut g = match self.inner.write() { Ok(g) => g, Err(_) => return };
            g.sys.refresh_cpu_usage();
            g.sys.refresh_memory();
            let la = System::load_average();
            let host = HostSample {
                at: crate::store::now(),
                cpu_pct: g.sys.global_cpu_usage(),
                mem_used: g.sys.used_memory(),
                mem_total: g.sys.total_memory(),
                load1: la.one as f32,
                load5: la.five as f32,
                load15: la.fifteen as f32,
                uptime_s: System::uptime(),
            };
            let cores = g.sys.cpus().len();
            (host, cores)
        };
        let disks: Vec<DiskInfo> = Disks::new_with_refreshed_list()
            .iter()
            .filter(|d| { let m = d.mount_point().to_string_lossy(); m == "/" || m == "/var/lib/docker" || m == "/var/lib/cloudos" || (m.starts_with("/srv/") && m.matches('/').count() == 2) })
            .map(|d| DiskInfo { mount: d.mount_point().to_string_lossy().to_string(), total: d.total_space(), avail: d.available_space(), fs: d.file_system().to_string_lossy().to_string() })
            .collect();
        // ---- pools: once a minute, and only where a mount point says there is ZFS ----
        let stale = self.inner.read().map(|g| g.pools_at.map(|t| t.elapsed() >= POOLS_EVERY).unwrap_or(true)).unwrap_or(false);
        if stale {
            let pools = if disks.iter().any(|d| d.fs == "zfs") { read_pools().await } else { Vec::new() };
            if let Ok(mut g) = self.inner.write() { g.pools = pools; g.pools_at = Some(std::time::Instant::now()); }
        }

        // ---- containers (one-shot stats, in parallel) ----
        let app_names = apps();
        let mut containers = Vec::new();
        if let Ok(list) = docker.docker.list_containers(Some(bollard::query_parameters::ListContainersOptions { all: false, ..Default::default() })).await {
            let futs = list.into_iter().map(|c| {
                let d = docker.docker.clone();
                let app_names = app_names.clone();
                async move {
                    let id = c.id.clone().unwrap_or_default();
                    let name = c.names.unwrap_or_default().first().map(|n| n.trim_start_matches('/').to_string()).unwrap_or_default();
                    let mut s = d.stats(&id, Some(StatsOptions { stream: false, one_shot: false }));
                    let st = s.next().await.and_then(|r| r.ok());
                    let (cpu, mem, lim) = st.map(|s| {
                        let cs = s.cpu_stats.unwrap_or_default();
                        let ps = s.precpu_stats.unwrap_or_default();
                        let total = cs.cpu_usage.as_ref().and_then(|u| u.total_usage).unwrap_or(0);
                        let ptotal = ps.cpu_usage.as_ref().and_then(|u| u.total_usage).unwrap_or(0);
                        let cpu_delta = total.saturating_sub(ptotal) as f64;
                        let sys_delta = cs.system_cpu_usage.unwrap_or(0).saturating_sub(ps.system_cpu_usage.unwrap_or(0)) as f64;
                        let ncpu = cs.online_cpus.unwrap_or(1) as f64;
                        let pct = if sys_delta > 0.0 { (cpu_delta / sys_delta * ncpu * 100.0) as f32 } else { 0.0 };
                        let ms = s.memory_stats.unwrap_or_default();
                        let cache = ms.stats.as_ref().map(|m| m.get("inactive_file").or_else(|| m.get("cache")).copied().unwrap_or(0)).unwrap_or(0);
                        (pct, ms.usage.unwrap_or(0).saturating_sub(cache), ms.limit.unwrap_or(0))
                    }).unwrap_or((0.0, 0, 0));
                    let app = app_names.iter().find(|a| name.starts_with(&format!("{a}-"))).cloned();
                    ContainerStat { name, app, cpu_pct: cpu, mem_used: mem, mem_limit: lim, state: c.state.map(|s| s.to_string()).unwrap_or_default() }
                }
            });
            containers = futures_util::future::join_all(futs).await;
            containers.sort_by(|a, b| b.mem_used.cmp(&a.mem_used));
        }

        // ---- Incus instances ----
        let mut instances = Vec::new();
        if let Ok(list) = incus.instances_full().await {
            let now = std::time::Instant::now();
            let mut g = match self.inner.write() { Ok(g) => g, Err(_) => return };
            for i in list {
                let cpu_ns = i.cpu_usage_ns;
                let pct = match g.incus_prev.get(&i.name) {
                    Some((prev, t)) if cpu_ns >= *prev => { let dt = now.duration_since(*t).as_nanos() as f64; if dt > 0.0 { ((cpu_ns - prev) as f64 / dt * 100.0) as f32 } else { 0.0 } }
                    _ => 0.0,
                };
                g.incus_prev.insert(i.name.clone(), (cpu_ns, now));
                instances.push(InstanceStat { name: i.name, status: i.status, cpu_pct: pct, mem_used: i.memory_bytes, disk_used: i.disk_bytes, processes: i.processes });
            }
        }

        if let Ok(mut g) = self.inner.write() {
            g.hist_cpu.push_back(host.cpu_pct);
            g.hist_mem.push_back(host.mem_used);
            while g.hist_cpu.len() > HISTORY { g.hist_cpu.pop_front(); }
            while g.hist_mem.len() > HISTORY { g.hist_mem.pop_front(); }
            g.snap = Snapshot { host, disks, pools: g.pools.clone(), pool_full_pct: crate::backup::POOL_FULL_PCT, pool_critical_pct: crate::backup::POOL_CRITICAL_PCT, containers, instances, history_cpu: g.hist_cpu.iter().copied().collect(), history_mem: g.hist_mem.iter().copied().collect(), cores };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pools_are_read_from_zpool_and_zfs_lists() {
        let zpool = "tank\t234075717632\t176093659136\t57982058496\t75\tONLINE\nscratch\t10737418240\t1073741824\t9663676416\t10%\tDEGRADED\nbroken line\n";
        let zfs = "tank\t170000000000\ntank/apps\t1288490188\ntank/workspaces\t161061273600\ntank/docker\t11811160064\ntank/workspaces/containers\t53687091200\nscratch\t1000\nscratch/a\t500\nother/x\t1\ntank/odd\tnot-a-number\n";
        let p = parse_pools(zpool, zfs);
        assert_eq!(p.len(), 2, "a line that does not parse is skipped");
        assert_eq!((p[0].name.as_str(), p[0].size, p[0].alloc, p[0].free, p[0].capacity, p[0].health.as_str()), ("tank", 234075717632, 176093659136, 57982058496, 75, "ONLINE"));
        // children only, the largest first; a grandchild and the pool itself are not in the list
        assert_eq!(p[0].datasets.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), vec!["workspaces", "docker", "apps"]);
        assert_eq!(p[0].datasets[0].used, 161061273600);
        assert_eq!((p[1].capacity, p[1].health.as_str(), p[1].datasets.len()), (10, "DEGRADED", 1), "a percent sign is tolerated");
        assert!(parse_pools("", zfs).is_empty() && parse_pools(zpool, "")[0].datasets.is_empty());
    }
}
