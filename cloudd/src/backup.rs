//! Backups: scheduled ZFS snapshots and restic from a snapshot into tank/backups.
//!
//! OFF by default (kv `backup.config`, `enabled: false`): the disk of the server may be small, the user decides. While off, the schedule,
//! policy cleanup and snapshots before removal/redeploy do not run; the manual "snapshot now", "copy now" and app restore are always
//! available. Snapshot names: `<dataset>@cloudos-<kind>-<YYYYMMDD-HHMM>`, kind ∈ hourly | daily | weekly | manual |
//! pre-<operation>-<app>. Snapshots protect "here and now" (app rollback from `.zfs/snapshot`), restic — against disk loss.
use crate::failover::{now_secs, parse_rfc3339};
use crate::service::Service;
use crate::store;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

/// What is snapshotted on schedule (tank/docker is disposable, not
/// snapshotted).
pub const DATASETS: &[&str] = &["tank/core", "tank/postgres", "tank/apps", "tank/workspaces"];
/// What goes to restic: dataset → directory in staging. Workspaces — ZFS snapshots only: Incus zvols cannot be read as
/// files.
pub const RESTIC_SETS: &[(&str, &str)] = &[("tank/core", "core"), ("tank/postgres", "postgres"), ("tank/apps", "apps")];
pub const KV_CONFIG: &str = "backup.config";
pub const KV_LAST: &str = "backup.last";
pub const KV_HEALTH: &str = "backup.health";
pub const STAGE: &str = "/srv/backups/.stage";
pub const RESTIC_REPO: &str = "/srv/backups/restic";
pub const PRE_KEEP: usize = 10;
/// How long the figures of restic (copies, repository size) are answered from memory before they are asked again.
pub const RESTIC_INFO_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BackupConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "d24")]
    pub hourly: u32,
    #[serde(default = "d7")]
    pub daily: u32,
    #[serde(default = "d4")]
    pub weekly: u32,
    /// At night after the daily snapshot — restic into
    /// tank/backups.
    #[serde(default = "dtrue")]
    pub restic: bool,
    #[serde(default = "d7")]
    pub restic_keep_daily: u32,
    #[serde(default = "d4")]
    pub restic_keep_weekly: u32,
    #[serde(default = "d6")]
    pub restic_keep_monthly: u32,
    /// External restic repository (`s3:…`, `sftp:…`, `rclone:…`); empty — local only. Access variables — the secret system/RESTIC_REMOTE_ENV.
    #[serde(default)]
    pub remote: String,
}
fn d24() -> u32 { 24 }
fn d7() -> u32 { 7 }
fn d4() -> u32 { 4 }
fn d6() -> u32 { 6 }
fn dtrue() -> bool { true }
impl Default for BackupConfig {
    fn default() -> Self { Self { enabled: false, hourly: 24, daily: 7, weekly: 4, restic: true, restic_keep_daily: 7, restic_keep_weekly: 4, restic_keep_monthly: 6, remote: String::new() } }
}

impl BackupConfig {
    /// Where a copy goes: the local repository, then the external one, if set.
    pub fn repos(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![("local", RESTIC_REPO.to_string())];
        if !self.remote.trim().is_empty() { v.push(("remote", self.remote.trim().to_string())); }
        v
    }
}

/// What the alerts judge the backups by (kv `backup.health`, alerts.rs), times in unix seconds: when each part was last made
/// and what its last try failed with, a copy by place (`local`, `remote`). `backup.last` cannot tell: a failed copy takes the
/// place of the last good one there, and a failed snapshot leaves nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupHealth {
    pub snapshot_ok: Option<u64>,
    pub snapshot_error: Option<Failure>,
    pub copy_ok: BTreeMap<String, u64>,
    pub copy_error: BTreeMap<String, Failure>,
    /// the last change of the settings: what was just switched on or added is not late yet
    pub changed_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failure { pub at: u64, pub text: String }
impl Failure {
    fn now(text: &str) -> Self { Self { at: now_secs(), text: text.chars().take(1000).collect() } }
}

/// The last `n` characters of `s`, from the beginning of a word: of an address or a key cut in two `masked` would know neither
/// half.
fn last_words(s: &str, n: usize) -> String {
    let skip = s.chars().count().saturating_sub(n);
    if skip == 0 { return s.to_string(); }
    let end: String = s.chars().skip(skip).collect();
    format!("…{}", end.split_once(char::is_whitespace).map_or(end.as_str(), |(_, rest)| rest))
}

/// `text` without any of `secrets`, the longest first: one may be a part of another. A value of three characters is no secret,
/// and to replace it would eat the words around.
pub fn masked(text: &str, mut secrets: Vec<String>) -> String {
    secrets.retain(|s| s.chars().count() > 3);
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.iter().fold(text.to_string(), |t, s| t.replace(s.as_str(), "[hidden]"))
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SnapshotInfo { pub dataset: String, pub name: String, pub kind: String, pub created: i64, pub used: u64 }

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct DatasetInfo { pub name: String, pub mountpoint: String, pub used: u64, pub snapshots: usize, pub snapshots_used: u64, pub last: Option<i64> }

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct BackupStatus {
    pub config: BackupConfig,
    pub datasets: Vec<DatasetInfo>,
    pub restic_installed: bool,
    pub restic_repo: String,
    pub restic_snapshots: usize,
    pub restic_size: u64,
    /// {"snapshot": {...the last snapshot...}, "restic": {...the last copy...}}
    pub last: Value,
    pub running: bool,
}

/// App restore point: a tank/apps snapshot that contains the app directory.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RestorePoint { pub snapshot: String, pub kind: String, pub created: i64, pub path: String }

pub async fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let out = tokio::process::Command::new(cmd).args(args).output().await.with_context(|| format!("{cmd} {}", args.join(" ")))?;
    if !out.status.success() { bail!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()); }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

async fn run_env(cmd: &str, args: &[&str], env: &[(String, String)]) -> Result<String> {
    let mut c = tokio::process::Command::new(cmd);
    c.args(args);
    for (k, v) in env { c.env(k, v); }
    let out = c.output().await.with_context(|| format!("{cmd} {}", args.join(" ")))?;
    // the end of what it said: restic prints its retries first and the reason (`Fatal: …`) last
    if !out.status.success() { bail!("{cmd} {}: {}", args.join(" "), last_words(String::from_utf8_lossy(&out.stderr).trim(), 600)); }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn stamp(t: OffsetDateTime) -> String { format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.year(), t.month() as u8, t.day(), t.hour(), t.minute(), t.second()) }
pub fn snap_name(kind: &str, t: OffsetDateTime) -> String { format!("cloudos-{kind}-{}", stamp(t)) }
/// kind from the snapshot name: `cloudos-hourly-2026…` → hourly, `cloudos-pre-remove-x-2026…`
/// → pre.
pub fn kind_of(snap: &str) -> Option<String> { snap.strip_prefix("cloudos-")?.split('-').next().map(|s| s.to_string()) }

/// All Cloud OS snapshots (across all datasets, including the child
/// tank/workspaces/*).
pub async fn list_snapshots() -> Result<Vec<SnapshotInfo>> {
    let out = run("zfs", &["list", "-t", "snapshot", "-H", "-p", "-o", "name,creation,used"]).await?;
    let mut v = Vec::new();
    for line in out.lines() {
        let mut it = line.split('\t');
        let (Some(full), Some(created), Some(used)) = (it.next(), it.next(), it.next()) else { continue };
        let Some((ds, snap)) = full.split_once('@') else { continue };
        let Some(kind) = kind_of(snap) else { continue };
        v.push(SnapshotInfo { dataset: ds.to_string(), name: snap.to_string(), kind, created: created.trim().parse().unwrap_or(0), used: used.trim().parse().unwrap_or(0) });
    }
    Ok(v)
}

pub async fn datasets() -> Result<Vec<DatasetInfo>> {
    let snaps = list_snapshots().await?;
    let mut v = Vec::new();
    for ds in DATASETS {
        let Ok(out) = run("zfs", &["list", "-H", "-p", "-o", "name,mountpoint,used,usedbysnapshots", ds]).await else { continue };
        let f: Vec<&str> = out.trim().split('\t').collect();
        if f.len() < 4 { continue; }
        let mine: Vec<&SnapshotInfo> = snaps.iter().filter(|s| s.dataset == *ds).collect();
        v.push(DatasetInfo { name: ds.to_string(), mountpoint: f[1].to_string(), used: f[2].parse().unwrap_or(0), snapshots: mine.len(), snapshots_used: f[3].parse().unwrap_or(0), last: mine.iter().map(|s| s.created).max() });
    }
    Ok(v)
}

/// From this fill level of the pool (percent) the scheduled snapshots stop growing in number: a cycle still takes its
/// snapshot, and the oldest of the same kind goes even when the policy would keep it.
pub const POOL_FULL_PCT: u32 = 85;
/// From this fill level nothing new is taken and one snapshot of each scheduled kind is left: a pool that fills up
/// stops everything that lives on it.
pub const POOL_CRITICAL_PCT: u32 = 95;
/// The kinds a schedule makes; `pre` and `manual` snapshots are the owner's and are never shed.
pub const SCHEDULED: [&str; 3] = ["hourly", "daily", "weekly"];

/// What the fill level of the pool means for a scheduled cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolLevel { Ok, Full, Critical }

pub fn pool_level(capacity: u32) -> PoolLevel {
    if capacity >= POOL_CRITICAL_PCT { PoolLevel::Critical } else if capacity >= POOL_FULL_PCT { PoolLevel::Full } else { PoolLevel::Ok }
}

/// How many snapshots of `kind` a top-level dataset keeps after a scheduled cycle. `had` — how many it had before the
/// cycle, `taking` — whether this cycle takes a snapshot of this very kind. Below the limit the policy decides. From
/// the limit the kind being taken does not grow: the new snapshot replaces the oldest (never fewer than one — the one
/// just taken). From the critical level one of each scheduled kind is left. Before, a full pool made the cycle skip its
/// snapshot and prune by the policy alone: the snapshots at hand were the newest, the policy kept them all, nothing was
/// freed and nothing new was taken — for six days.
pub fn keep_at(level: PoolLevel, policy: usize, had: usize, taking: bool) -> usize {
    match level {
        PoolLevel::Ok => policy,
        PoolLevel::Full => if taking { policy.min(had).max(1) } else { policy },
        PoolLevel::Critical => policy.min(1),
    }
}

/// Snapshot of the given datasets (recursively — tank/workspaces has Incus child datasets). Returns the short snapshot
/// name.

/// Fill level of the pool that holds the backed-up datasets, percent (`zpool list -H -o capacity`); `None` — not readable.
pub async fn pool_capacity() -> Option<u32> {
    let pool = DATASETS.first()?.split('/').next()?;
    run("zpool", &["list", "-H", "-o", "capacity", pool]).await.ok()?.trim().trim_end_matches('%').parse().ok()
}

pub async fn snapshot_of(datasets: &[&str], kind: &str) -> Result<String> {
    let mut name = snap_name(kind, OffsetDateTime::now_utc());
    let existing = list_snapshots().await.unwrap_or_default();
    if existing.iter().any(|s| s.name == name) { name.push_str("-2"); }
    for ds in datasets { run("zfs", &["snapshot", "-r", &format!("{ds}@{name}")]).await?; }
    Ok(name)
}

pub async fn destroy(dataset: &str, snap: &str) -> Result<()> { run("zfs", &["destroy", "-r", &format!("{dataset}@{snap}")]).await.map(|_| ()) }

/// What the policy keeps of a kind (pre — 10; manual is never planned for deletion).
pub fn policy_keep(cfg: &BackupConfig, kind: &str) -> usize {
    match kind { "hourly" => cfg.hourly as usize, "daily" => cfg.daily as usize, "weekly" => cfg.weekly as usize, _ => PRE_KEEP }
}

/// What to delete: per top-level dataset and kind keep the newest `keep(dataset, kind)`.
pub fn prune_plan_with(snaps: &[SnapshotInfo], keep: impl Fn(&str, &str) -> usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for ds in DATASETS {
        for kind in ["hourly", "daily", "weekly", "pre"] {
            let mut mine: Vec<&SnapshotInfo> = snaps.iter().filter(|s| s.dataset == *ds && s.kind == kind).collect();
            mine.sort_by(|a, b| b.created.cmp(&a.created));
            for s in mine.into_iter().skip(keep(ds, kind)) { out.push((s.dataset.clone(), s.name.clone())); }
        }
    }
    out
}

/// What to delete by policy: per top-level dataset and kind keep the N newest (pre — 10, manual — all).
pub fn prune_plan(snaps: &[SnapshotInfo], cfg: &BackupConfig) -> Vec<(String, String)> {
    prune_plan_with(snaps, |_, kind| policy_keep(cfg, kind))
}

/// What to delete after a scheduled cycle of `kind` at this fill level. `before` — the snapshots as they were before
/// the cycle (they say how many each dataset had), `now` — as they are after it took, or did not take, its snapshot.
pub fn prune_plan_at(level: PoolLevel, kind: &str, before: &[SnapshotInfo], now: &[SnapshotInfo], cfg: &BackupConfig) -> Vec<(String, String)> {
    prune_plan_with(now, |ds, k| {
        if !SCHEDULED.contains(&k) { return policy_keep(cfg, k); }
        let had = before.iter().filter(|s| s.dataset == ds && s.kind == k).count();
        keep_at(level, policy_keep(cfg, k), had, k == kind)
    })
}

fn human(b: u64) -> String {
    if b >= 1 << 30 { format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64) } else if b >= 1 << 20 { format!("{:.1} MiB", b as f64 / (1u64 << 20) as f64) } else { format!("{} KiB", b / 1024) }
}

impl Service {
    pub fn backup_config(&self) -> BackupConfig {
        self.store.get_kv(KV_CONFIG).ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
    pub fn set_backup_config(&self, c: &BackupConfig) -> Result<BackupConfig> {
        let old = self.backup_config();
        self.store.put_kv(KV_CONFIG, &serde_json::to_value(c)?)?;
        if json!(old) != json!(c) {
            // what is late counts from here, and the errors of the settings before are not about these
            self.backup_health_edit(|h| {
                h.changed_at = Some(now_secs());
                h.snapshot_error = None;
                h.copy_error.clear();
                // the last good copy lies in the repository before: this one has none
                if old.remote.trim() != c.remote.trim() { h.copy_ok.remove("remote"); }
            });
        }
        self.store.event("backup", "config", &t!("backups {}: snapshots hourly {} / daily {} / weekly {}, restic {}{}", if c.enabled { t!("are on") } else { t!("are off") }, c.hourly, c.daily, c.weekly, if c.restic { t!("turned on") } else { t!("turned off") }, if c.remote.is_empty() { String::new() } else { t!(", external repository {}", c.remote) }))?;
        Ok(c.clone())
    }

    /// `BackupHealth` as it stands: the record, or what `backup.last` knows when that is later. A core of before this record
    /// writes `backup.last` alone — there is no record yet, or such a core was put back for some days —, and what it made
    /// would read as missing.
    pub fn backup_health(&self) -> BackupHealth {
        let last = self.store.get_kv(KV_LAST).ok().flatten().unwrap_or_default();
        let (snapshot, copy) = (&last["snapshot"], &last["restic"]);
        let at = |v: &Value, ok: bool| if v["ok"] == ok { parse_rfc3339(v["at"].as_str()?) } else { None };
        let mut h = self.store.get_kv(KV_HEALTH).ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_else(|| BackupHealth {
            // (a failed copy there does not say which place failed, nor when each was last good: the count begins with it, or
            // the place that did get its copy that night would read as one that never had any)
            changed_at: self.store.kv_changed_at(KV_CONFIG).ok().flatten().and_then(|t| parse_rfc3339(&t)).max(at(copy, false)),
            ..Default::default()
        });
        h.snapshot_ok = h.snapshot_ok.max(at(snapshot, true));
        if h.snapshot_error.as_ref().is_some_and(|e| Some(e.at) < h.snapshot_ok) { h.snapshot_error = None; }
        for (place, repo) in self.backup_config().repos() {
            // (a copy in the repository of the settings before is none in this one)
            let Some(t) = at(copy, true).filter(|_| copy[place]["repo"] == repo) else { continue };
            if h.copy_ok.get(place).is_none_or(|had| *had < t) { h.copy_ok.insert(place.into(), t); }
            if h.copy_error.get(place).is_some_and(|e| e.at < t) { h.copy_error.remove(place); }
        }
        h
    }
    pub(crate) fn backup_health_edit(&self, f: impl FnOnce(&mut BackupHealth)) {
        // the settings are saved from a request while a cycle runs: neither may lose what the other wrote
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = self.backup_health();
        f(&mut h);
        if let Err(e) = self.store.put_kv(KV_HEALTH, &json!(h)) { tracing::warn!("kv {KV_HEALTH}: {e:#}"); }
    }
    /// A step without which there is no snapshot: its error is remembered for the alerts.
    fn snapshot_step<T>(&self, r: Result<T>) -> Result<T> {
        if let Err(e) = &r { self.backup_health_edit(|h| h.snapshot_error = Some(Failure::now(&format!("{e:#}")))); }
        r
    }

    /// Destroys what the schedule sheds; how many went. One that stays (a clone left by a copy cut short holds it) is an event
    /// and no more: neither the record of the snapshot just made nor the nightly copy depends on it.
    async fn shed_snapshots(&self, kind: &str, plan: Vec<(String, String)>) -> usize {
        let (planned, mut stuck) = (plan.len(), Vec::new());
        for (ds, s) in plan { if let Err(e) = destroy(&ds, &s).await { stuck.push(format!("{e:#}")); } }
        if let Some(e) = stuck.first() { let _ = self.store.event("backup", kind, &t!("old snapshots not deleted: {} — {e}", stuck.len())); }
        planned - stuck.len()
    }

    /// Scheduler: looks at the clock once a minute. Every hour — an hourly snapshot; at 03:00 UTC — daily (weekly on Sundays) and
    /// restic.
    pub fn start_backup_scheduler(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            me.restic_info_refresh().await;   // the first reader of the status does not wait for restic
            let mut last_hour: Option<i64> = None;
            let mut last_day: Option<i32> = None;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                let cfg = me.backup_config();
                if !cfg.enabled { continue; }
                let now = OffsetDateTime::now_utc();
                let hour_id = now.unix_timestamp() / 3600;
                let day_id = now.to_julian_day();
                if now.hour() == 3 && last_day != Some(day_id) {
                    last_day = Some(day_id);
                    last_hour = Some(hour_id);
                    let kind = if now.weekday() == time::Weekday::Sunday { "weekly" } else { "daily" };
                    if let Err(e) = me.backup_cycle(kind, cfg.restic).await { let _ = me.store.event("backup", kind, &t!("error: {e:#}")); }
                } else if now.minute() < 5 && last_hour != Some(hour_id) && cfg.hourly > 0 {
                    last_hour = Some(hour_id);
                    if let Err(e) = me.backup_cycle("hourly", false).await { let _ = me.store.event("backup", "hourly", &t!("error: {e:#}")); }
                }
            }
        });
    }

    /// Snapshot of all datasets + policy cleanup (+ restic from this snapshot). One cycle at a
    /// time.
    pub async fn backup_cycle(&self, kind: &str, with_restic: bool) -> Result<Value> {
        let _g = self.backup_lock.lock().await;
        self.backup_running.store(true, std::sync::atomic::Ordering::Relaxed);
        let started = std::time::Instant::now();
        let (cfg, began) = (self.backup_config(), now_secs());
        let res = async {
            // A nearly full pool changes what a scheduled cycle does (keep_at): the set of snapshots stops growing, and at
            // the critical level it shrinks to one of each kind and nothing new is taken. Manual and pre-operation
            // snapshots are the owner's decision: they are neither held back nor shed.
            let scheduled = SCHEDULED.contains(&kind);
            let cap = if scheduled { pool_capacity().await } else { None };
            let level = cap.map(pool_level).unwrap_or(PoolLevel::Ok);
            let before = self.snapshot_step(list_snapshots().await)?;
            if level == PoolLevel::Critical {
                let pruned = self.shed_snapshots(kind, prune_plan_at(level, kind, &before, &before, &cfg)).await;
                let cap = cap.unwrap_or(0);
                self.store.event("backup", kind, &t!("the pool is {cap} % full — critical (threshold {POOL_CRITICAL_PCT} %): no new snapshots are made, the last snapshot of each kind is kept, removed: {pruned} — free some space"))?;
                return Ok(json!({ "at": store::now(), "kind": kind, "ok": false, "skipped": "pool_critical", "capacity": cap, "pruned": pruned }));
            }
            let name = self.snapshot_step(snapshot_of(DATASETS, kind).await)?;
            self.backup_health_edit(|h| { h.snapshot_ok = Some(now_secs()); h.snapshot_error = None; });
            let snaps = list_snapshots().await.unwrap_or_default();   // not read — nothing is shed this time
            let pruned = self.shed_snapshots(kind, prune_plan_at(level, kind, &before, &snaps, &cfg)).await;
            let mut res = json!({ "at": store::now(), "kind": kind, "snapshot": name, "pruned": pruned, "ok": true });
            if level == PoolLevel::Full { res["capacity"] = json!(cap); }
            let mut last = self.store.get_kv(KV_LAST)?.unwrap_or_else(|| json!({}));
            last["snapshot"] = res.clone();
            self.store.put_kv(KV_LAST, &last)?;
            match (level, cap) {
                (PoolLevel::Full, Some(cap)) => self.store.event("backup", kind, &t!("snapshot {name} (datasets: {}); the pool is {cap} % full (threshold {POOL_FULL_PCT} %): the number of snapshots does not grow — a new one replaces the oldest, removed: {pruned}", DATASETS.len()))?,
                _ => self.store.event("backup", kind, &t!("snapshot {name} (datasets: {}), removed by policy: {pruned}", DATASETS.len()))?,
            };
            if with_restic && cfg.restic {
                match self.restic_backup(&name, kind, &cfg).await {
                    Ok(v) => { res["restic"] = v.clone(); last["restic"] = v; self.restic_info_refresh().await; }
                    Err(e) => { let m = format!("{e:#}"); res["restic_error"] = json!(m); last["restic"] = json!({ "at": store::now(), "ok": false, "error": m }); self.store.event("backup", "restic", &t!("error: {e:#}"))?; }
                }
                self.store.put_kv(KV_LAST, &last)?;
            }
            res["seconds"] = json!(started.elapsed().as_secs());
            Ok::<Value, anyhow::Error>(res)
        }
        .await;
        // a place this cycle was to copy to and did not come to — no snapshot, a full pool, no stage, the repository before it
        // failed — has no copy for that reason: without it the owner looks for the fault in a storage nobody has tried
        let why = match &res {
            Err(e) => Some(format!("{e:#}")),
            Ok(v) if v["skipped"] == "pool_critical" => Some(t!("the pool is {} % full", v["capacity"])),
            Ok(v) => v["restic_error"].as_str().map(str::to_string),
        };
        if let Some(why) = why.filter(|_| with_restic && cfg.restic) {
            self.backup_health_edit(|h| for (place, _) in cfg.repos() {
                let tried = h.copy_ok.get(place).is_some_and(|t| *t >= began) || h.copy_error.get(place).is_some_and(|e| e.at >= began);
                if !tried { h.copy_error.insert(place.into(), Failure::now(&t!("the backup was not started: {why}"))); }
            });
        }
        self.backup_running.store(false, std::sync::atomic::Ordering::Relaxed);
        res
    }

    fn restic_env(&self, repo: &str) -> Result<Vec<(String, String)>> {
        let pw = match self.store.get_secret("system", "RESTIC_PASSWORD")? {
            Some(p) => p,
            None => { let p = store::generate(crate::model::GenerateKind::Hex64); self.store.put_secret("system", "RESTIC_PASSWORD", &p)?; self.store.event("backup", "restic", t!("the password of the restic repository was created (secret system/RESTIC_PASSWORD — keep it somewhere outside the server)"))?; p }
        };
        let mut env = vec![("RESTIC_REPOSITORY".to_string(), repo.to_string()), ("RESTIC_PASSWORD".to_string(), pw), ("RESTIC_CACHE_DIR".to_string(), "/srv/backups/.cache".to_string())];
        if repo != RESTIC_REPO {
            if let Some(extra) = self.store.get_secret("system", "RESTIC_REMOTE_ENV")? {
                for (k, v) in crate::service::parse_env(&extra) { env.push((k, v)); }
            }
        }
        Ok(env)
    }

    /// restic from a snapshot: dataset clones in /srv/backups/.stage/<name> (stable paths between runs), a Coder Postgres
    /// dump, `restic backup`, `forget --prune` by policy. Then the same into the external repository, if set.
    async fn restic_backup(&self, snap: &str, kind: &str, cfg: &BackupConfig) -> Result<Value> {
        if run("which", &["restic"]).await.is_err() { bail!(said!("there is no restic on the host (apt install restic)")); }
        let stage = Path::new(STAGE);
        std::fs::create_dir_all(stage.join("dumps"))?;
        // snapshot clones with stable paths
        for (ds, sub) in RESTIC_SETS {
            let clone = format!("tank/backups/stage-{sub}");
            let _ = run("zfs", &["destroy", "-f", &clone]).await;
            run("zfs", &["clone", "-o", "readonly=on", "-o", &format!("mountpoint={STAGE}/{sub}"), &format!("{ds}@{snap}"), &clone]).await?;
        }
        // Coder database dump (a logical copy next to the tank/postgres files) the configured container first, then
        // the name the installer's compose project gives (`cloudos-coder`): the default is a legacy project, and on
        // a fresh install the dump used to be skipped silently
        let mut dumped = false; let mut last_err = String::new();
        for c in [self.cfg.coder_pg_container.as_str(), "cloudos-coder-postgres-1"] {
            if c.is_empty() { continue }
            match self.docker.exec(c, vec!["pg_dumpall", "-U", "coder"]).await {
                Ok(sql) if sql.len() > 100 => { std::fs::write(stage.join("dumps/coder.sql"), sql)?; dumped = true; break }
                Ok(_) => { last_err = t!("{c}: the dump is empty"); }
                Err(e) => { last_err = format!("{c}: {e:#}"); }
            }
        }
        if !dumped { self.store.event("backup", "restic", &t!("the dump of the Coder Postgres was not taken: {last_err}"))?; }
        let result = self.restic_copies(snap, kind, cfg).await;
        for (_, sub) in RESTIC_SETS { let _ = run("zfs", &["destroy", "-f", &format!("tank/backups/stage-{sub}")]).await; }
        result
    }

    /// The stage into each repository in turn; the first that fails ends the copy. Its error is written down for its place
    /// without what opens the external repository, the address and the values of `RESTIC_REMOTE_ENV`: the text goes to the
    /// feed, the Desktop and the phone, and restic and the tools it calls repeat both. Each goes only where it stands letter
    /// for letter as it is set: an address written another way and a host name alone stay.
    pub(crate) async fn restic_copies(&self, snap: &str, kind: &str, cfg: &BackupConfig) -> Result<Value> {
        let mut out = json!({ "at": store::now(), "kind": kind, "snapshot": snap, "ok": true });
        for (place, repo) in cfg.repos() {
            match self.restic_copy(place, &repo, kind, cfg).await {
                Ok(v) => out[place] = v,
                Err(e) => {
                    let env = self.store.get_secret("system", "RESTIC_REMOTE_ENV").ok().flatten().map(|t| crate::service::parse_env(&t)).unwrap_or_default();
                    let text = crate::i18n::Said::of(|| masked(&format!("{e:#}"), std::iter::once(cfg.remote.trim().to_string()).chain(env.iter().map(|(_, v)| v.clone())).collect()));
                    self.backup_health_edit(|h| { h.copy_error.insert(place.into(), Failure::now(text.now())); });
                    bail!(text);
                }
            }
        }
        Ok(out)
    }

    /// `restic backup` of the stage into one repository (made when it is not there yet), then `forget --prune` by policy.
    async fn restic_copy(&self, place: &str, repo: &str, kind: &str, cfg: &BackupConfig) -> Result<Value> {
        let env = self.restic_env(repo)?;
        if run_env("restic", &["cat", "config"], &env).await.is_err() {
            run_env("restic", &["init"], &env).await.with_context(|| format!("restic init {repo}"))?;
            self.store.event("backup", "restic", &t!("the repository is initialized: {repo}"))?;
        }
        let bk = run_env("restic", &["backup", "--host", "cloudos", "--tag", kind, "--json", "--quiet", STAGE], &env).await?;
        self.backup_health_edit(|h| { h.copy_ok.insert(place.into(), now_secs()); h.copy_error.remove(place); });
        let summary = bk.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok().filter(|v| v["message_type"] == "summary")).unwrap_or_else(|| json!({}));
        let _ = run_env("restic", &["forget", "--keep-daily", &cfg.restic_keep_daily.to_string(), "--keep-weekly", &cfg.restic_keep_weekly.to_string(), "--keep-monthly", &cfg.restic_keep_monthly.to_string(), "--prune", "--quiet"], &env).await;
        let stats = run_env("restic", &["stats", "--json", "--mode", "raw-data"], &env).await.ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_else(|| json!({}));
        self.store.event("backup", "restic", &t!("backup to {repo}: files: {}, data: {}, added: {}, repository: {}", summary["total_files_processed"], human(summary["total_bytes_processed"].as_u64().unwrap_or(0)), human(summary["data_added"].as_u64().unwrap_or(0)), human(stats["total_size"].as_u64().unwrap_or(0))))?;
        Ok(json!({ "repo": repo, "snapshot_id": summary["snapshot_id"], "files": summary["total_files_processed"], "bytes": summary["total_bytes_processed"], "added": summary["data_added"], "repo_size": stats["total_size"] }))
    }

    /// Asks restic how many copies the local repository holds and how large it is. Takes seconds.
    async fn restic_info_read(&self) -> (usize, u64) {
        let (mut copies, mut size) = (0usize, 0u64);
        if run("which", &["restic"]).await.is_ok() && Path::new(RESTIC_REPO).join("config").exists() {
            if let Ok(env) = self.restic_env(RESTIC_REPO) {
                if let Ok(s) = run_env("restic", &["snapshots", "--json"], &env).await { copies = serde_json::from_str::<Vec<Value>>(&s).map(|v| v.len()).unwrap_or(0); }
                if let Ok(s) = run_env("restic", &["stats", "--json", "--mode", "raw-data"], &env).await { size = serde_json::from_str::<Value>(&s).ok().and_then(|v| v["total_size"].as_u64()).unwrap_or(0); }
            }
        }
        (copies, size)
    }

    /// Refreshes what the status of backups says about restic (`restic_info`): at the start of the core, after every copy
    /// and when the figures are older than `RESTIC_INFO_TTL`.
    pub async fn restic_info_refresh(&self) {
        let (copies, size) = self.restic_info_read().await;
        if let Ok(mut g) = self.restic_info.lock() { *g = Some((std::time::Instant::now(), copies, size)); }
    }

    pub async fn backup_status(&self) -> Result<BackupStatus> {
        let config = self.backup_config();
        let datasets = datasets().await.unwrap_or_default();
        let restic_installed = run("which", &["restic"]).await.is_ok();
        // restic answers in seconds, and the window that asks waits for it: the figures come from memory, a stale answer
        // is refreshed behind the reader's back
        let mut refresh = false;
        let known = match self.restic_info.lock() {
            Ok(mut g) => {
                // a stale answer is stamped as fresh before the refresh starts: readers that come while restic works do
                // not start one more each
                if let Some((at, copies, size)) = *g { if at.elapsed() >= RESTIC_INFO_TTL { *g = Some((std::time::Instant::now(), copies, size)); refresh = true; } }
                *g
            }
            Err(_) => None,
        };
        if refresh { let me = self.clone(); tokio::spawn(async move { me.restic_info_refresh().await; }); }
        let (restic_snapshots, restic_size) = match known {
            Some((_, copies, size)) => (copies, size),
            None => { self.restic_info_refresh().await; self.restic_info.lock().ok().and_then(|g| *g).map(|(_, c, s)| (c, s)).unwrap_or((0, 0)) }
        };
        Ok(BackupStatus { config, datasets, restic_installed, restic_repo: RESTIC_REPO.into(), restic_snapshots, restic_size, last: self.store.get_kv(KV_LAST)?.unwrap_or_else(|| json!({})), running: self.backup_running.load(std::sync::atomic::Ordering::Relaxed) })
    }

    fn apps_snapdir(&self) -> PathBuf { self.cfg.apps_data_dir.join(".zfs").join("snapshot") }

    /// App restore points: tank/apps snapshots that have the app directory (newest first).
    pub async fn app_restore_points(&self, name: &str) -> Result<Vec<RestorePoint>> {
        self.manifest(name)?;
        let mut v: Vec<RestorePoint> = list_snapshots().await?.into_iter().filter(|s| s.dataset == "tank/apps").filter_map(|s| {
            let p = self.apps_snapdir().join(&s.name).join(name);
            p.is_dir().then(|| RestorePoint { snapshot: s.name.clone(), kind: s.kind.clone(), created: s.created, path: p.display().to_string() })
        }).collect();
        v.sort_by(|a, b| b.created.cmp(&a.created));
        Ok(v)
    }

    /// Roll the app data back to a snapshot: a snapshot of the current state (pre-restore), the stack is stopped, the app
    /// directory is replaced with a copy from the snapshot (rsync --delete), the stack is brought up again.
    pub async fn app_restore(&self, name: &str, snap: &str) -> Result<crate::model::AppView> {
        let _g = self.lock.lock().await;
        let Some(_st) = self.store.get_app(name)? else { bail!(said!("app {name} is not installed")) };
        // the stack is brought up again: the host-access gate before the snapshot and the stop
        self.host_access_check(name)?;
        if snap.contains('/') || snap.contains("..") || !snap.starts_with("cloudos-") { bail!(said!("invalid name of the snapshot")); }
        let src = self.apps_snapdir().join(snap).join(name);
        if !src.is_dir() { bail!(said!("snapshot {snap} has no data of the app {name}")); }
        let live = self.cfg.apps_data_dir.join(name);
        let pre = snapshot_of(&["tank/apps"], &format!("pre-restore-{name}")).await?;
        self.store.event("app", name, &t!("restoring from snapshot {snap}; the current state is saved in {pre}"))?;
        // DestroyStack in Komodo is asynchronous: wait until the stack containers disappear, and only then
        // touch the files
        self.komodo.destroy(name).await.context(said!("stopping the stack"))?;
        for _ in 0..60 {
            if self.docker.stack_containers(name).await.map(|c| c.is_empty()).unwrap_or(false) { break; }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        run("rsync", &["-a", "--delete", &format!("{}/", src.display()), &format!("{}/", live.display())]).await?;
        self.restore_bring_up(name, snap).await?;
        drop(_g);
        self.app(name).await
    }

    /// After the copy, before the stack comes up: the snapshot brought back whatever was in the data directory then — a link
    /// the app left there included — so the gate looks again, at what is there now (R-5). Refused: the data stays restored,
    /// the stack stays stopped, the event says so. Passed: the installer gets exactly the compose and env the gate looked at
    /// (not whatever it still holds from the last deploy), then the stack is deployed. The caller holds the lock.
    pub(crate) async fn restore_bring_up(&self, name: &str, snap: &str) -> Result<()> {
        let m = self.manifest(name)?;
        let Some(st) = self.store.get_app(name)? else { bail!(said!("app {name} is not installed")) };
        let compose = self.compose_text(&m)?;
        let env = self.app_env(&m, st.port)?;
        let handover = match self.host_access_handover(&m, &compose, &env) {
            Ok(t) => t,
            Err(e) => {
                self.store.event("app", name, &t!("the data is restored from snapshot {snap}, but the stack is left stopped: after the restore the app asks for something that is not allowed ({e:#})"))?;
                return Err(e);
            }
        };
        let id = match &st.komodo_stack_id {
            Some(id) => id.clone(),
            None => self.komodo.get_stack(name).await?.and_then(|s| s.pointer("/_id/$oid").and_then(|o| o.as_str()).map(String::from)).ok_or_else(|| anyhow::anyhow!(said!("stack {name} not found in the installer — the data is restored, the stack is not running")))?,
        };
        self.deploy_prepare(&m, &compose).await?;
        self.komodo.update_stack(&id, &handover, "").await.context(said!("the stack after the restore"))?;
        // a deploy right after destroy may run into "Stack busy" — retry
        let mut deployed = Ok(());
        for i in 0..10 {
            deployed = self.komodo.deploy(name).await;
            match &deployed { Ok(()) => break, Err(e) if format!("{e:#}").to_lowercase().contains("busy") && i < 9 => tokio::time::sleep(std::time::Duration::from_secs(3)).await, Err(_) => break }
        }
        deployed.context(said!("starting the stack after the restore"))?;
        self.docker_view_deployed(&m, &compose).await?;
        self.spawn_watch(name);
        self.komodo.wait_running(name, 240).await.context(said!("the stack did not come up after the restore"))?;
        self.store.event("app", name, &t!("the data is restored from snapshot {snap}, the stack is restarted"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_keeps_its_end_and_loses_the_secrets() {
        let secrets = || vec!["sftp:box@backup.example:/srv/r".to_string(), "k-invented".into(), "k-invented-and-longer".into(), "eu".into(), String::new()];
        assert_eq!(masked("restic init sftp:box@backup.example:/srv/r: key k-invented-and-longer, not k-invented; status 1 in eu", secrets()),
            "restic init [hidden]: key [hidden], not [hidden]; status 1 in eu");
        // the reason stands last; what the cut goes through is left out whole, so that no half of a key is left to show
        let long = format!("{}k-invented-and-longer Fatal: no space", "a retry in 1 s\n".repeat(60));
        assert_eq!(last_words(&long, 30), "…Fatal: no space");
        assert_eq!(last_words("Fatal: x", 600), "Fatal: x");
    }

    /// A cycle leaves what the alerts judge by. Its commands are stand-ins: this very test binary runs the helper below in a
    /// process of its own whose PATH begins with them — never the real `zfs`, `zpool` and `restic`.
    #[test]
    fn a_cycle_writes_down_what_was_made_and_what_failed() {
        let d = tempfile::tempdir().unwrap();
        let path = crate::tests::stand_ins(&d.path().join("bin"), &[
            ("zpool", "cat \"$CLOUDD_TEST_CYCLES/capacity\""),
            ("zfs", "cd \"$CLOUDD_TEST_CYCLES\"; case $1 in\n\
                list) cat snapshots 2>/dev/null; exit 0;;\n\
                snapshot) [ -e no-snapshot ] && { echo \"cannot create snapshot '$3': out of space\" >&2; exit 1; }; printf '%s\\t%s\\t0\\n' \"$3\" \"$(date +%s)\" >> snapshots;;\n\
                destroy) [ -e clone ] && { echo \"cannot destroy '$3': snapshot has dependent clones\" >&2; exit 1; }; grep -vF \"$3\" snapshots > rest; mv rest snapshots;;\nesac"),
            ("which", "exit 1"),
            ("restic", "[ \"$1\" = stats ] && echo '{\"total_size\":4096}'\n[ \"$1\" = backup ] || exit 0\n\
                if [ -e \"$CLOUDD_TEST_CYCLES/down${RESTIC_REPOSITORY##*/}\" ]; then seq 1 400 >&2; echo \"Fatal: unable to open $RESTIC_REPOSITORY with $AWS_SECRET_ACCESS_KEY\" >&2; exit 1; fi\n\
                echo '{\"message_type\":\"summary\",\"snapshot_id\":\"s1\",\"total_files_processed\":3}'"),
        ]);
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["backup::tests::helper_runs_the_cycles", "--exact", "--test-threads=1", "--nocapture"])
            .env("PATH", path).env("CLOUDD_TEST_CYCLES", d.path()).output().unwrap();
        assert!(out.status.success() && d.path().join("done").exists(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    /// Not a check of its own: the process of `a_cycle_writes_down_what_was_made_and_what_failed`.
    #[tokio::test]
    async fn helper_runs_the_cycles() {
        let Some(d) = std::env::var_os("CLOUDD_TEST_CYCLES").map(PathBuf::from) else { return };
        assert!(std::env::var("PATH").unwrap().starts_with(&format!("{}:", d.join("bin").display())), "only over the stand-ins");
        let s = crate::tests::test_service(&d, crate::tests::fake_incus(&d, Default::default()).await);
        let set = |name: &str, on: bool| if on { std::fs::write(d.join(name), "").unwrap() } else { std::fs::remove_file(d.join(name)).unwrap() };
        std::fs::write(d.join("capacity"), "40%\n").unwrap();
        let cfg = BackupConfig { enabled: true, hourly: 1, remote: "rest:https://box:pass@copy.example/far".into(), ..Default::default() };
        s.set_backup_config(&cfg).unwrap();
        s.store.put_secret("system", "RESTIC_REMOTE_ENV", "AWS_SECRET_ACCESS_KEY=k-invented-1\n").unwrap();
        let fresh = |t: Option<u64>| t.is_some_and(|t| now_secs().abs_diff(t) < 60);
        // everything was made long ago: what a step writes is told from what stood before it
        let old = || BackupHealth { snapshot_ok: Some(100), copy_ok: [("local".to_string(), 100), ("remote".to_string(), 100)].into(), changed_at: Some(50), ..Default::default() };
        // (`backup.last` goes too, and the record is read as it is kept: a later one there would speak for it, `backup_health`)
        let from = |h: BackupHealth| { s.store.delete_kv(KV_LAST).unwrap(); s.backup_health_edit(|now| *now = h) };
        let kept = || -> BackupHealth { serde_json::from_value(s.store.get_kv(KV_HEALTH).unwrap().unwrap()).unwrap() };
        let not_begun = |h: &BackupHealth, why: &str| ["local", "remote"].into_iter().all(|p| h.copy_error.get(p).is_some_and(|e| fresh(Some(e.at)) && e.text.starts_with(&format!("the backup was not started: {why}"))));

        // no snapshot: the last good one stays known, the error stands beside it
        from(old()); set("no-snapshot", true);
        assert!(s.backup_cycle("hourly", false).await.is_err());
        let h = kept();
        let e = h.snapshot_error.clone().unwrap();
        assert!(fresh(Some(e.at)) && e.text.starts_with("zfs snapshot -r tank/core@cloudos-hourly-") && e.text.ends_with("out of space"), "{}", e.text);
        assert_eq!(BackupHealth { snapshot_error: None, ..h }, old());
        // … at night there is no copy without it, and both places know why
        s.backup_cycle("daily", true).await.unwrap_err();
        assert!(not_begun(&kept(), "zfs snapshot -r tank/core@cloudos-daily-") && kept().copy_ok == old().copy_ok, "{:?}", kept());
        // the next one is good: the error is over — and the copy of that night is missing all the same, for the same reason
        set("no-snapshot", false);
        s.backup_cycle("hourly", false).await.unwrap();
        assert!(fresh(kept().snapshot_ok) && kept().snapshot_error.is_none() && not_begun(&kept(), "zfs snapshot"));

        // the snapshot that must make room is held by a clone: an event, and the cycle goes on to its record and to the copy
        from(old()); set("clone", true);
        let r = s.backup_cycle("hourly", true).await.unwrap();
        assert_eq!((r["ok"].clone(), r["pruned"].clone()), (json!(true), json!(0)));
        assert!(fresh(kept().snapshot_ok));
        assert_eq!(s.store.get_kv(KV_LAST).unwrap().unwrap()["snapshot"]["snapshot"], r["snapshot"], "backup.last has it too");
        assert!(s.store.recent_events(20).unwrap().iter().any(|e| e.message.starts_with("old snapshots not deleted: 4 — zfs destroy") && e.message.ends_with("dependent clones")));
        // the copy was tried and could not begin (no restic here): both places have no copy for that reason
        assert!(not_begun(&kept(), "there is no restic") && kept().copy_ok == old().copy_ok, "{:?}", kept());
        set("clone", false);

        // both repositories take the copy
        let r = s.restic_copies("cloudos-daily-x", "daily", &cfg).await.unwrap();
        assert_eq!((r["local"]["repo"].as_str(), r["remote"]["snapshot_id"].as_str(), r["remote"]["repo_size"].as_u64()), (Some(RESTIC_REPO), Some("s1"), Some(4096)));
        let h = kept();
        assert!(fresh(h.copy_ok.get("local").copied()) && fresh(h.copy_ok.get("remote").copied()) && h.copy_error.is_empty(), "{h:?}");
        // the external one does not: the local copy is good all the same, and the reason is told without what opens the other
        from(old()); set("downfar", true);
        let e = format!("{:#}", s.restic_copies("cloudos-daily-x", "daily", &cfg).await.unwrap_err());
        assert!(e.ends_with("Fatal: unable to open [hidden] with [hidden]") && e.contains("--quiet /srv/backups/.stage: …") && !e.contains("copy.example") && !e.contains("k-invented"), "{e}");
        let h = kept();
        assert!(fresh(h.copy_ok.get("local").copied()) && !h.copy_error.contains_key("local"), "{h:?}");
        assert_eq!((h.copy_ok["remote"], h.copy_error["remote"].text.as_str()), (100, e.as_str()));
        // the local one fails first: the turn of the external one does not come, and nothing is said of it as made or tried
        from(old()); set("downrestic", true);
        s.restic_copies("cloudos-daily-x", "daily", &cfg).await.unwrap_err();
        assert_eq!((kept().copy_ok, kept().copy_error.keys().cloned().collect::<Vec<_>>()), (old().copy_ok, vec!["local".to_string()]));

        // at the critical level nothing is made on purpose: neither a good one nor an error is written down. A night's copy is not made
        // either: when the pool has room again, it is missing for that reason
        from(old()); std::fs::write(d.join("capacity"), "96%\n").unwrap();
        assert_eq!(s.backup_cycle("hourly", false).await.unwrap()["skipped"], "pool_critical");
        assert_eq!(kept(), old());
        assert_eq!(s.backup_cycle("daily", true).await.unwrap()["skipped"], "pool_critical");
        assert!(not_begun(&kept(), "the pool is 96 % full"), "{:?}", kept());
        assert_eq!(BackupHealth { copy_error: Default::default(), ..kept() }, old());
        // copies switched off: no place waits for one
        from(old()); s.set_backup_config(&BackupConfig { restic: false, ..cfg.clone() }).unwrap();
        s.backup_cycle("daily", true).await.unwrap();
        assert!(kept().copy_error.is_empty());
        std::fs::write(d.join("done"), "").unwrap();
    }

    /// The record begins with what `backup.last` knows, and a change of the settings starts the count anew.
    #[tokio::test]
    async fn the_record_begins_with_the_last_backup_and_follows_the_settings() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        assert_eq!(s.backup_health(), BackupHealth::default());
        let cfg = BackupConfig { enabled: true, remote: "sftp:box:/r".into(), ..Default::default() };
        s.store.put_kv(KV_CONFIG, &json!(cfg)).unwrap();
        s.store.put_kv(KV_LAST, &json!({ "snapshot": { "at": "2026-12-26T03:00:30Z", "ok": true }, "restic": { "at": "2026-12-25T03:01:00Z", "ok": true, "local": { "repo": RESTIC_REPO } } })).unwrap();
        let h = s.backup_health();
        assert_eq!((h.snapshot_ok, h.copy_ok.clone(), h.snapshot_error.is_none()), (Some(1_798_254_030), [("local".to_string(), 1_798_167_660)].into(), true));
        assert!(h.changed_at.is_some_and(|t| now_secs().abs_diff(t) < 60), "the settings were saved just now");
        // a failed copy in `backup.last` says nothing of a good one — nor which place failed: the count begins with it, when the settings
        // are older
        s.store.put_kv(KV_LAST, &json!({ "restic": { "at": "2026-12-25T03:01:00Z", "ok": false, "error": "x" } })).unwrap();
        assert!(s.backup_health().copy_ok.is_empty());
        rusqlite::Connection::open(s.cfg.db_path()).unwrap().execute("UPDATE kv SET updated_at='2026-11-01T00:00:00Z' WHERE key=?1", [KV_CONFIG]).unwrap();
        assert_eq!(s.backup_health().changed_at, Some(1_798_167_660));

        let failed = |at| Failure { at, text: "x".into() };
        let stood = BackupHealth { snapshot_ok: Some(1), snapshot_error: Some(failed(2)), copy_ok: [("local".to_string(), 3), ("remote".to_string(), 4)].into(), copy_error: [("remote".to_string(), failed(5))].into(), changed_at: Some(6) };
        s.backup_health_edit(|h| *h = stood.clone());
        s.set_backup_config(&cfg).unwrap();
        assert_eq!(s.backup_health(), stood, "saved without a change");
        s.set_backup_config(&BackupConfig { hourly: 3, ..cfg.clone() }).unwrap();
        let h = s.backup_health();
        assert!(h.changed_at.is_some_and(|t| t > 6) && h.snapshot_error.is_none() && h.copy_error.is_empty());
        assert_eq!((h.snapshot_ok, &h.copy_ok), (Some(1), &stood.copy_ok));
        // another repository holds no copy of ours yet
        s.set_backup_config(&BackupConfig { remote: "sftp:other:/r".into(), ..cfg }).unwrap();
        assert_eq!(s.backup_health().copy_ok, [("local".to_string(), 3)].into());
    }

    /// A core of before the record writes `backup.last` alone. When one was put back for some days, what it made speaks for the record that
    /// stood still meanwhile, and the errors from before that are over; what is older there, or lies in another repository, says nothing.
    #[tokio::test]
    async fn what_a_core_without_the_record_made_counts() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        s.store.put_kv(KV_CONFIG, &json!(BackupConfig { enabled: true, remote: " sftp:box:/r ".into(), ..Default::default() })).unwrap();
        const NIGHT: u64 = 1_798_254_030; // 2026-12-26 03:00:30 UTC, in `backup.last` below
        let both = |at: u64| ["local", "remote"].map(|p| (p.to_string(), at)).into();
        let failed = |at| Failure { at, text: "x".into() };
        // everything made at `at`, and each failed a minute later
        let stood = |at: u64| BackupHealth { snapshot_ok: Some(at), snapshot_error: Some(failed(at + 60)), copy_ok: both(at), copy_error: ["local", "remote"].map(|p| (p.to_string(), failed(at + 60))).into(), changed_at: Some(1) };
        let read = |h: &BackupHealth, remote: &str, ok: bool| {
            s.store.put_kv(KV_HEALTH, &json!(h)).unwrap();
            s.store.put_kv(KV_LAST, &json!({ "snapshot": { "at": "2026-12-26T03:00:30.25Z", "ok": true }, "restic": { "at": "2026-12-26T03:00:30Z", "ok": ok, "local": { "repo": RESTIC_REPO }, "remote": { "repo": remote } } })).unwrap();
            s.backup_health()
        };
        let old = stood(NIGHT - 3 * 86_400);
        assert_eq!(read(&old, "sftp:box:/r", true), BackupHealth { snapshot_ok: Some(NIGHT), copy_ok: both(NIGHT), changed_at: Some(1), ..Default::default() });
        for at in [NIGHT, NIGHT + 40] { assert_eq!(read(&stood(at), "sftp:box:/r", true), stood(at), "the record is as late, or later: what it says stands, the error after a good one too"); }
        let h = read(&old, "sftp:old:/r", true);
        assert_eq!((h.copy_ok["local"], h.copy_ok["remote"], h.copy_error.into_keys().collect::<Vec<_>>()), (NIGHT, old.copy_ok["remote"], vec!["remote".to_string()]));
        let h = read(&old, "sftp:box:/r", false);
        assert_eq!((h.copy_ok, h.copy_error, h.changed_at), (old.copy_ok.clone(), old.copy_error.clone(), Some(1)), "a failed copy is none, and the record has a count of its own");
    }
}
