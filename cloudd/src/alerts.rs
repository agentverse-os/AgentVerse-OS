//! Troubles of the server the owner must hear of on the phone: backups that are not made, a pool that fills up, an update
//! that did not take. In November 2026 no snapshot was made for six days, and only the feed of events said so.
//!
//! The watch looks once a minute and keeps the list in memory (`Monitor::alerts`). The "Agents" service asks for it
//! (`GET /api/system/alerts`), words the pushes and remembers what was told. An alert that is not in the list reads as "over"
//! there, so what cannot be judged at the moment — the pool does not answer, a backup cycle is running — changes nothing, and
//! after a start of the core there is no list until the pool has answered.
use crate::backup::{pool_level, BackupConfig, BackupHealth, PoolLevel, DATASETS, POOL_CRITICAL_PCT, POOL_FULL_PCT};
use crate::failover::{now_secs, parse_rfc3339};
use crate::monitor::PoolInfo;
use crate::service::Service;
use anyhow::Result;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);
/// The first list waits for `zpool` this long: a server without ZFS has other troubles to tell.
const BLIND: Duration = Duration::from_secs(600);
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
const GIB: u64 = 1 << 30;

/// What one look goes by. `now` is unix time; the spans are seconds by `Instant`: a machine whose clock is set after the start
/// of the core would look days old otherwise.
pub struct Facts<'a> {
    pub now: u64,
    /// how long the core has been up
    pub up: u64,
    /// how long the schedule has been able to take an hourly snapshot: from the start of the core, from the end of a cycle
    /// longer than an hour (the schedule waits for it), from the critical level of the pool
    pub free: u64,
    /// how long the running backup cycle has been seen
    pub cycle: Option<u64>,
    pub cfg: &'a BackupConfig,
    pub health: &'a BackupHealth,
    /// the pool that holds `DATASETS`; None — it did not answer
    pub pool: Option<&'a PoolInfo>,
    /// the record of the last update (kv `update.applied`)
    pub applied: &'a Value,
    /// the build that runs
    pub build: &'a str,
}

/// The troubles as they stand now; `before` — as the last look left them.
pub fn evaluate(before: &[Value], f: &Facts) -> Vec<Value> {
    let mut out: Vec<Value> = pool_alert(before, f).into_iter().collect();
    // at the critical level the schedule makes nothing on purpose, and the pool's own alert says so
    if f.cfg.enabled && !critical(&out) { out.extend(late_backups(before, f)); }
    out.extend(not_applied(f));
    out
}

fn critical(list: &[Value]) -> bool { list.iter().any(|a| a["what"] == "critical") }

/// A level is left two points below its limit: at the limit itself the figure goes up and down with every snapshot.
fn pool_alert(before: &[Value], f: &Facts) -> Option<Value> {
    let was = before.iter().find(|a| a["kind"] == "pool");
    let Some(p) = f.pool else { return was.cloned() };
    let at = |limit: u32, stood: bool| p.capacity >= limit || (stood && p.capacity > limit - 2);
    let (what, limit) = if at(POOL_CRITICAL_PCT, was.is_some_and(|a| a["what"] == "critical")) { ("critical", POOL_CRITICAL_PCT) }
        else if at(POOL_FULL_PCT, was.is_some()) { ("full", POOL_FULL_PCT) }
        else { return None };
    // in whole GiB: to the byte the sizes are others every minute, and at each change of the list the service writes its state
    // and derives the inbox anew
    let largest: Vec<Value> = p.datasets.iter().filter(|d| d.used >= GIB).take(3).map(|d| json!({ "name": d.name, "used": d.used / GIB * GIB })).collect();
    // just below the limit the alert still stands and the snapshots are made again
    let stopped = f.cfg.enabled && pool_level(p.capacity) == PoolLevel::Critical;
    Some(json!({ "kind": "pool", "what": what, "pool": p.name, "capacity": p.capacity, "limit": limit, "backups": f.cfg.enabled, "stopped": stopped, "largest": largest }))
}

/// One rule for the snapshots and for the copy in each place: nothing good for too long, with the last error beside it. A
/// single failed hour makes no noise, a failed night is told in the morning.
fn late_backups(before: &[Value], f: &Facts) -> Vec<Value> {
    let (h, mut out) = (f.health, Vec::new());
    let since = |ok: Option<u64>| ok.max(h.changed_at).unwrap_or(f.now.saturating_sub(f.up));
    // made at 03:00 UTC: the last good one is older than the latest such hour that is six hours past. A span ("30 hours")
    // would never run out: every release starts the core anew
    let due = f.now.saturating_sub(9 * HOUR);
    let missed_night = |ok| since(ok) < due - due % DAY + 3 * HOUR;
    // `held` — nothing new is told yet, and what stood before stands: "over" for the time of every failing try would be untrue.
    // While a cycle runs: no hourly snapshot can be made beside a long copy, and the copy itself is on its way; one that has
    // run for a day hangs
    let at_work = f.cycle.is_some_and(|s| s < DAY);
    let mut tell = |late: bool, held: bool, a: Value| if late && (!held || before.iter().any(|b| b["what"] == a["what"] && b["place"] == a["place"])) { out.push(a) };
    let (late, held) = if f.cfg.hourly > 0 {
        // after a pause the next one needs its hour — unless they were failing before it: a restart does not mend that
        let failing = h.snapshot_error.as_ref().is_some_and(|e| e.at < f.now.saturating_sub(f.free));
        let pause = f.cycle.is_none() && f.free < 2 * HOUR && !failing;
        (f.now.saturating_sub(since(h.snapshot_ok)) > 6 * HOUR, at_work || pause)
    } else { (missed_night(h.snapshot_ok), at_work) };
    tell(late, held, json!({ "kind": "backup", "what": "snapshot", "since": h.snapshot_ok, "error": h.snapshot_error }));
    if f.cfg.restic {
        for (place, _) in f.cfg.repos() {
            let ok = h.copy_ok.get(place).copied();
            tell(missed_night(ok), at_work, json!({ "kind": "backup", "what": "copy", "place": place, "since": ok, "error": h.copy_error.get(place) }));
        }
    }
    out
}

/// An update that did not take (`updates::update_outcome`), for a week — and while the build its record speaks of still runs:
/// one put in by hand since then makes the record history.
fn not_applied(f: &Facts) -> Option<Value> {
    let r = f.applied;
    let since = r["taken_back"].as_u64().or_else(|| parse_rfc3339(r["at"].as_str()?))?;
    let stands = r["result"] == "version_mismatch" && r["rolled_back"] != true && r["running_build"] == f.build && f.now.saturating_sub(since) <= 7 * DAY;
    stands.then(|| json!({ "kind": "update", "what": "not_applied", "since": since, "taken_back": r["taken_back"].is_u64(), "build": r["build"], "running": f.build }))
}

/// What the watch remembers between two looks besides the list.
struct Watch { started: Instant, free: Instant, cycle: Option<Instant> }

impl Service {
    /// The watch described at the top of this file.
    pub fn start_alerts_watch(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut w = Watch { started: Instant::now(), free: Instant::now(), cycle: None };
            loop {
                let pools = crate::monitor::read_pools().await;
                if let Err(e) = me.alerts_look(&mut w, &pools) { tracing::warn!("server troubles: the list was not updated: {e:#}"); }
                tokio::time::sleep(EVERY).await;
            }
        });
    }

    fn alerts_look(&self, w: &mut Watch, pools: &[PoolInfo]) -> Result<()> {
        // read first and with its error: a store that does not answer must not read as "backups are off"
        let applied = self.store.get_kv(crate::updates::APPLIED_KEY)?.unwrap_or_default();
        // a first list without the pool would say "over" of a full disk told before the restart, and call late the copies that
        // full disk holds back
        if pools.is_empty() && self.monitor.alerts().is_none() && w.started.elapsed() < BLIND { return Ok(()); }
        w.cycle = if self.backup_running.load(std::sync::atomic::Ordering::Relaxed) { w.cycle.or_else(|| Some(Instant::now())) } else { None };
        if w.cycle.is_some_and(|t| t.elapsed().as_secs() > HOUR) { w.free = Instant::now(); }
        let list = evaluate(&self.monitor.alerts().unwrap_or_default(), &Facts {
            now: now_secs(), up: w.started.elapsed().as_secs(), free: w.free.elapsed().as_secs(), cycle: w.cycle.map(|t| t.elapsed().as_secs()),
            cfg: &self.backup_config(), health: &self.backup_health(),
            pool: pools.iter().find(|p| DATASETS[0].split('/').next() == Some(p.name.as_str())),
            applied: &applied, build: crate::updates::build_id(),
        });
        if critical(&list) { w.free = Instant::now(); }
        self.monitor.set_alerts(list);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::Failure;
    use crate::monitor::PoolDataset;

    /// 2026-12-26 00:00 UTC
    const MIDNIGHT: u64 = 1_798_243_200;
    fn at(hour: u64, minute: u64) -> u64 { MIDNIGHT + hour * HOUR + minute * 60 }

    struct Server { now: u64, up: u64, free: u64, cycle: Option<u64>, cfg: BackupConfig, health: BackupHealth, pool: Option<PoolInfo>, applied: Value }
    impl Server {
        fn look(&self, before: &[Value]) -> Vec<Value> {
            evaluate(before, &Facts { now: self.now, up: self.up, free: self.free, cycle: self.cycle, cfg: &self.cfg, health: &self.health, pool: self.pool.as_ref(), applied: &self.applied, build: "20261225-old" })
        }
        fn whats(&self, before: &[Value]) -> Vec<String> { names(&self.look(before)) }
    }
    /// `snapshot`, `copy:remote`, `full`…
    fn names(list: &[Value]) -> Vec<String> { list.iter().map(|a| format!("{}{}", a["what"].as_str().unwrap(), a["place"].as_str().map(|p| format!(":{p}")).unwrap_or_default())).collect() }
    fn tank(capacity: u32) -> Option<PoolInfo> {
        let set = |name: &str, used| PoolDataset { name: name.into(), used };
        Some(PoolInfo { name: "tank".into(), capacity, datasets: vec![set("workspaces", 400 * GIB + 1), set("docker", 300 * GIB), set("backups", 3 * GIB / 2), set("apps", GIB)], ..Default::default() })
    }
    /// Noon, the core up for a day; hourly snapshots and both copies on, everything made in its time, the pool at 40 %.
    fn quiet() -> Server {
        let copy_ok = [("local".to_string(), at(3, 10)), ("remote".to_string(), at(3, 20))].into();
        Server {
            now: at(12, 0), up: DAY, free: DAY, cycle: None, pool: tank(40), applied: Value::Null,
            cfg: BackupConfig { enabled: true, remote: "sftp:box:/r".into(), ..Default::default() },
            health: BackupHealth { snapshot_ok: Some(at(12, 0)), copy_ok, ..Default::default() },
        }
    }
    fn failure(at: u64) -> Failure { Failure { at, text: "no space".into() } }

    #[test]
    fn hourly_snapshots_are_late_after_six_hours() {
        assert!(quiet().look(&[]).is_empty());
        let late = |f: &dyn Fn(&mut Server)| { let mut s = quiet(); s.health.snapshot_ok = Some(at(5, 59)); f(&mut s); s.look(&[]) };
        assert_eq!(late(&|_| {}), vec![json!({ "kind": "backup", "what": "snapshot", "since": at(5, 59), "error": null })]);
        assert!(late(&|s| s.health.snapshot_ok = Some(at(6, 0))).is_empty(), "six hours is not more than six");
        // the last error stands beside; a failed hour alone is no alert
        assert_eq!(late(&|s| s.health.snapshot_error = Some(failure(at(11, 0))))[0]["error"], json!({ "at": at(11, 0), "text": "no space" }));
        assert!(late(&|s| { s.health.snapshot_ok = Some(at(10, 0)); s.health.snapshot_error = Some(failure(at(11, 0))); }).is_empty());
        // a core that has just started (a server that was off, an update) makes the next one within the hour: two hours it is
        // let be, one try that fails meanwhile included…
        assert!(late(&|s| { s.up = 2 * HOUR - 1; s.free = s.up; s.health.snapshot_error = Some(failure(at(11, 0))); }).is_empty());
        assert_eq!(late(&|s| { s.up = 2 * HOUR; s.free = s.up; }).len(), 1);
        // …but not when the tries were failing before: at every release the phone would read that the trouble is over
        assert_eq!(late(&|s| { s.up = 60; s.free = 60; s.health.snapshot_error = Some(failure(at(11, 0))); }).len(), 1);
        // the same after a copy that ran for half a day and after a full pool: the schedule could make none meanwhile
        assert!(late(&|s| s.free = HOUR).is_empty());
        // just switched on: counted from the change of the settings
        assert!(late(&|s| s.health.changed_at = Some(at(6, 0))).is_empty());
        assert_eq!(late(&|s| s.health.changed_at = Some(at(5, 59))).len(), 1);
        // never made: from the change of the settings, neither known — from the start of the core
        let never = |changed_at, up| late(&|s| { s.health.snapshot_ok = None; s.health.changed_at = changed_at; s.up = up; });
        assert_eq!(never(Some(at(5, 0)), DAY), vec![json!({ "kind": "backup", "what": "snapshot", "since": null, "error": null })]);
        assert_eq!((never(None, 6 * HOUR).len(), never(None, 6 * HOUR + 1).len()), (0, 1));
    }

    #[test]
    fn what_is_made_at_night_is_late_when_the_night_is_six_hours_past() {
        // tonight's copy did not reach the external repository; the local one is there
        let mut s = quiet();
        s.health.copy_ok.insert("remote".into(), at(3, 20) - DAY);
        s.health.copy_error.insert("remote".into(), failure(at(3, 40)));
        s.now = at(8, 59);
        assert!(s.look(&[]).is_empty(), "the morning has not come");
        s.now = at(9, 0);
        assert_eq!(s.look(&[]), vec![json!({ "kind": "backup", "what": "copy", "place": "remote", "since": at(3, 20) - DAY, "error": { "at": at(3, 40), "text": "no space" } })]);
        // the core has just been restarted, as at every release: told all the same
        (s.up, s.free) = (30, 30);
        assert_eq!(s.whats(&[]), ["copy:remote"]);
        // no error is known (the core was off at three): told as well
        s.health.copy_error.clear();
        assert_eq!(s.look(&[])[0]["error"], Value::Null);
        // no external repository, no copies at all
        s.cfg.remote = " ".into();
        assert!(s.look(&[]).is_empty());
        s.health.copy_ok.clear();
        s.up = DAY;
        assert_eq!(s.whats(&[]), ["copy:local"], "never made, and the core was up at three");
        s.cfg.restic = false;
        assert!(s.look(&[]).is_empty());

        // a repository added this morning has its first night ahead
        let mut s = quiet();
        s.health.copy_ok.remove("remote");
        s.health.changed_at = Some(at(8, 0));
        assert!(s.look(&[]).is_empty());
        s.now = at(9, 0) + DAY; s.health.snapshot_ok = Some(s.now);
        assert_eq!(s.whats(&[]), ["copy:local", "copy:remote"]);

        // hourly snapshots off: the nightly one is judged as the copies are
        let mut s = quiet();
        s.cfg.hourly = 0;
        s.health.snapshot_ok = Some(at(3, 0));
        assert!(s.look(&[]).is_empty());
        s.health.snapshot_ok = Some(at(3, 0) - 1);
        assert_eq!(s.whats(&[]), ["snapshot"]);
        s.now = at(8, 59);
        assert!(s.look(&[]).is_empty());
    }

    #[test]
    fn nothing_is_said_of_backups_that_are_off_held_back_or_under_way() {
        let late = || { let mut s = quiet(); s.health = BackupHealth { snapshot_ok: Some(at(3, 0) - DAY), copy_ok: [("local".to_string(), at(3, 10) - DAY), ("remote".to_string(), at(3, 20) - DAY)].into(), ..Default::default() }; s };
        let all = ["snapshot", "copy:local", "copy:remote"];
        assert_eq!(late().whats(&[]), all);
        let mut s = late(); s.cfg.enabled = false;
        assert!(s.look(&[]).is_empty());
        // at the critical level the schedule makes nothing on purpose
        let mut s = late(); s.pool = tank(96);
        assert_eq!(s.whats(&[]), ["critical"]);
        s.pool = tank(90);
        assert_eq!(s.whats(&[]), ["full", "snapshot", "copy:local", "copy:remote"]);

        // a cycle at work tells nothing new…
        let mut s = late(); s.cycle = Some(DAY - 1); s.free = 0;
        assert!(s.look(&[]).is_empty());
        // …and what stood before stands until the cycle has made it: "over" for the time of every failing try would be untrue
        let stood = late().look(&[]);
        assert_eq!(s.look(&stood), stood);
        s.health.snapshot_ok = Some(at(12, 0));
        assert_eq!(s.whats(&stood), ["copy:local", "copy:remote"]);
        // a cycle that runs for a day hangs
        let mut s = late(); s.cycle = Some(DAY); s.free = 0;
        assert_eq!(s.whats(&[]), all);
    }

    #[test]
    fn a_pool_is_told_from_its_limits_and_left_two_points_below() {
        let look = |capacity: Option<u32>, before: &[Value]| { let mut s = quiet(); s.pool = capacity.and_then(tank); s.look(before) };
        assert!(look(Some(84), &[]).is_empty());
        let full = look(Some(85), &[]);
        assert_eq!(full, vec![json!({ "kind": "pool", "what": "full", "pool": "tank", "capacity": 85, "limit": 85, "backups": true, "stopped": false,
            "largest": [{ "name": "workspaces", "used": 400 * GIB }, { "name": "docker", "used": 300 * GIB }, { "name": "backups", "used": GIB }] })]);
        // a minute later each holds some megabytes more: the list is the same one. What holds less than a GiB is not named
        let sizes = |f: &dyn Fn(&mut PoolDataset)| { let mut s = quiet(); s.pool = tank(85); s.pool.as_mut().unwrap().datasets.iter_mut().for_each(f); s.look(&full) };
        assert_eq!(sizes(&|d| d.used += 70 << 20), full);
        assert_eq!(sizes(&|d| if d.name != "workspaces" { d.used = GIB - 1 })[0]["largest"], json!([{ "name": "workspaces", "used": 400 * GIB }]));
        assert_eq!(look(Some(84), &full)[0]["capacity"], 84, "at the limit the figure goes up and down");
        assert!(look(Some(83), &full).is_empty());
        let critical = look(Some(95), &full);
        assert_eq!((names(&critical), critical[0]["limit"].clone(), critical[0]["stopped"].clone()), (vec!["critical".to_string()], json!(95), json!(true)));
        // the alert stands, and the snapshots are made again
        let at_94 = look(Some(94), &critical);
        assert_eq!((names(&at_94), at_94[0]["stopped"].clone()), (vec!["critical".to_string()], json!(false)));
        assert_eq!(names(&look(Some(93), &critical)), ["full"]);
        assert_eq!(names(&look(Some(84), &critical)), ["full"], "and the lower level is left in its turn");
        assert!(look(Some(83), &critical).is_empty());
        // no answer changes nothing
        assert_eq!(look(None, &critical), critical);
        assert!(look(None, &[]).is_empty());
        // without backups there is nothing to stop
        let mut s = quiet(); s.cfg.enabled = false; s.pool = tank(97);
        assert_eq!((s.look(&[])[0]["backups"].clone(), s.look(&[])[0]["stopped"].clone()), (json!(false), json!(false)));
    }

    #[test]
    fn an_update_that_did_not_take_is_told_for_a_week() {
        let look = |f: &dyn Fn(&mut Value)| {
            let mut s = quiet();
            s.applied = json!({ "to": "0.2.0", "build": "20261226-new", "at": "2026-12-26T10:00:00Z", "pending": false, "result": "version_mismatch", "running_build": "20261225-old" });
            f(&mut s.applied);
            s.look(&[])
        };
        let alert = |since: u64, taken_back: bool| vec![json!({ "kind": "update", "what": "not_applied", "since": since, "taken_back": taken_back, "build": "20261226-new", "running": "20261225-old" })];
        assert_eq!(look(&|_| {}), alert(at(10, 0), false));
        assert_eq!(look(&|r| r["taken_back"] = json!(at(10, 1))), alert(at(10, 1), true));
        assert_eq!(look(&|r| r["build"] = Value::Null)[0]["build"], Value::Null);
        for quiet in [json!({ "result": "ok" }), json!({ "result": null, "pending": true }), json!({ "rolled_back": true }), json!({ "running_build": "20261224-older" }), json!({ "at": "2026-12-19T11:59:59Z" })] {
            assert!(look(&|r| crate::service::merge_json(r, &quiet)).is_empty(), "{quiet}");
        }
        assert_eq!(look(&|r| r["at"] = json!("2026-12-19T12:00:00Z")).len(), 1);
    }

    /// A look that got no answer of `zpool` is no first one: until the pool is seen there is no list, and the route says "not
    /// yet". A server without ZFS gets its list after ten minutes.
    #[tokio::test]
    async fn the_first_list_waits_for_the_pool() {
        let core = || async { let d = tempfile::tempdir().unwrap(); let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await); (s, d) };
        let (s, _d) = core().await;
        // the full pool has held the copy back since the day before yesterday
        s.store.put_kv(crate::backup::KV_CONFIG, &json!({ "enabled": true })).unwrap();
        s.backup_health_edit(|h| { h.snapshot_ok = Some(now_secs()); h.copy_ok.insert("local".into(), now_secs() - 40 * HOUR); h.changed_at = None; });
        let mut w = Watch { started: Instant::now(), free: Instant::now(), cycle: None };
        s.alerts_look(&mut w, &[]).unwrap();
        assert_eq!(s.monitor.alerts(), None);
        s.alerts_look(&mut w, &[tank(97).unwrap()]).unwrap();
        assert_eq!(names(&s.monitor.alerts().unwrap()), ["critical"]);
        let (s, _d) = core().await;
        w.started = Instant::now() - BLIND;
        s.alerts_look(&mut w, &[]).unwrap();
        assert_eq!(s.monitor.alerts(), Some(vec![]));
    }

    /// The first look of the core that brings the record of the backups (`backup_health`), when the last copy before it failed:
    /// neither the place that got its copy that night nor the other is told as one that never had any.
    #[tokio::test]
    async fn a_failed_copy_of_before_the_record_is_not_told_as_never_made() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let ago = |secs: u64| time::OffsetDateTime::from_unix_timestamp((now_secs() - secs) as i64).unwrap().format(&time::format_description::well_known::Rfc3339).unwrap();
        s.store.put_kv(crate::backup::KV_CONFIG, &json!({ "enabled": true, "remote": "sftp:box:/r" })).unwrap();
        rusqlite::Connection::open(s.cfg.db_path()).unwrap().execute("UPDATE kv SET updated_at=?1 WHERE key=?2", [ago(60 * DAY).as_str(), crate::backup::KV_CONFIG]).unwrap();
        let last = |failed: u64| json!({ "snapshot": { "at": ago(600), "ok": true }, "restic": { "at": ago(failed), "ok": false, "error": "unable to open repository" } });
        let told = || { s.alerts_look(&mut Watch { started: Instant::now(), free: Instant::now(), cycle: None }, &[tank(40).unwrap()]).unwrap(); names(&s.monitor.alerts().unwrap()) };
        s.store.put_kv(crate::backup::KV_LAST, &last(60)).unwrap();
        assert!(told().is_empty(), "the next night is ahead");
        s.store.put_kv(crate::backup::KV_LAST, &last(40 * HOUR)).unwrap();
        assert_eq!(told(), ["copy:local", "copy:remote"], "a night has passed since, and nothing was made");
    }

    /// The watch over a core: the route says "not yet" until the first look, the list then follows what the store, the running
    /// cycle and the pool say; the pools are handed to it — no `zpool` runs here.
    #[tokio::test]
    async fn the_watch_keeps_the_list_the_service_asks_for() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/system/alerts", l.local_addr().unwrap());
        let api = crate::api::router(s.clone());
        tokio::spawn(async move { axum::serve(l, api).await.unwrap(); });
        let ask = || async { let r = reqwest::get(&url).await.unwrap(); (r.status().as_u16(), r.json::<Value>().await.unwrap()) };
        assert_eq!(ask().await.0, 503);
        let ago = |s: u64| Instant::now() - Duration::from_secs(s);
        let mut w = Watch { started: ago(DAY), free: ago(DAY), cycle: None };
        let pools = |capacity| vec![PoolInfo { name: "media".into(), capacity: 99, ..Default::default() }, tank(capacity).unwrap()];
        s.alerts_look(&mut w, &pools(40)).unwrap();
        assert_eq!(ask().await, (200, json!({ "alerts": [] })));

        // a cycle is seen at work for half a day: a late snapshot is not told, nor right after the cycle has ended
        s.store.put_kv(crate::backup::KV_CONFIG, &json!({ "enabled": true, "restic": false })).unwrap();
        s.backup_health_edit(|h| { h.snapshot_ok = Some(now_secs() - 12 * HOUR); h.changed_at = None; });
        let running = |on| s.backup_running.store(on, std::sync::atomic::Ordering::Relaxed);
        let told = || names(&s.monitor.alerts().unwrap());
        running(true);
        s.alerts_look(&mut w, &pools(40)).unwrap();
        assert!(w.cycle.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) && told().is_empty());
        w.cycle = Some(ago(12 * HOUR));
        s.alerts_look(&mut w, &pools(40)).unwrap();
        running(false);
        s.alerts_look(&mut w, &pools(40)).unwrap();
        assert!(w.cycle.is_none() && told().is_empty(), "the next hourly one has not had its hour");
        w.free = ago(2 * HOUR);
        s.alerts_look(&mut w, &pools(40)).unwrap();
        assert_eq!(told(), ["snapshot"]);
        // a short cycle is no pause: one every hour would put the alert off for ever
        running(true); s.alerts_look(&mut w, &pools(40)).unwrap(); running(false);
        s.alerts_look(&mut w, &pools(40)).unwrap();
        assert!(told() == ["snapshot"] && w.free.elapsed() >= Duration::from_secs(2 * HOUR));
        // the critical level is one
        s.alerts_look(&mut w, &pools(95)).unwrap();
        assert_eq!(told(), ["critical"]);
        s.alerts_look(&mut w, &[]).unwrap();
        assert_eq!(told(), ["critical"], "no answer of zpool");
        s.alerts_look(&mut w, &pools(80)).unwrap();
        assert!(told().is_empty());
        // an update that was taken back, from the record of its end
        let applied = json!({ "to": crate::updates::VERSION, "build": "20261226-new", "at": crate::store::now(), "pending": true });
        s.record_applied(&applied).unwrap();
        std::fs::create_dir_all(s.updates_dir()).unwrap();
        std::fs::write(s.rollback_mark(), now_secs().to_string()).unwrap();
        s.finish_pending_update();
        s.alerts_look(&mut w, &pools(40)).unwrap();
        let (_, body) = ask().await;
        assert_eq!((body["alerts"][0]["what"].as_str(), body["alerts"][0]["taken_back"].as_bool(), body["alerts"][0]["running"].as_str()), (Some("not_applied"), Some(true), Some(crate::updates::build_id())));
    }
}
