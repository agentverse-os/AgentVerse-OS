//! The providers of the gates by address: what their names resolve to, what each gate was told, and when it is told anew.
//!
//! A gate's Caddyfile (`gate.rs`) names an external provider by the addresses the core has resolved, so the gate itself asks
//! nobody for the name. The names are looked up in every pass of the workspace network (`wsnet.rs`), every 15 seconds; an
//! address stays known for an hour after it was last in an answer, and a look-up that fails changes nothing
//! (`wsnet::remember`). What is known is in the store (`KV_KNOWN`): a restarted core, and a command beside the running one,
//! know the same addresses.
//!
//! **The order.** What the core lets a gate reach is always at least what the gate may use:
//! * a new address goes into the table first; the gate is told of it when the kernel has that table (`WsNetState::gate_may`);
//! * one that is gone leaves the gate's file first. The table keeps it (`Told::uses`) until the gate reads the new file and
//!   holds no connection to it any more: an answer that began before the change ends where it began.
//!
//! What a gate was told is therefore written down (`KV_TOLD`) before its file is.
//!
//! **No answer on its way is cut**: `gate.rs`, `STREAMS`, and `Service::write_gate` — for a new address a gate is only ever
//! asked to read its file, never restarted; one that does not answer is asked again at the next pass.

use crate::model::{AppKind, ProjectState};
use crate::service::Service;
use crate::wsnet::{host_port, remember, DNS_WAIT, WATCH};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

/// A provider's name → its addresses, each with the time it was last in an answer (unix seconds).
const KV_KNOWN: &str = "gate.known";
/// A project → what its gate was told (`Told`).
const KV_TOLD: &str = "gate.told";
/// A change that can wait — one address more or fewer while the first one in the file still answers — is written once in this
/// many seconds at most: a name that answers with other addresses every minute must not have the gates read their files
/// every minute.
const CALM: i64 = 600;
/// The same for a name that has moved: no address in the file is one it answers with now. The first time this is at once.
const MOVED: i64 = 60;
/// …and for one that has had more than `POOL` addresses within the hour: it goes round a large pool, and an answer without any
/// address of the file is nothing unusual there.
const MOVED_POOL: i64 = 300;
const POOL: usize = 8;
/// A name nobody has asked about for this long is forgotten.
const FORGET: i64 = 86_400;
/// The longest an address that has left the file is held for a connection that does not end.
const HOLD: i64 = 86_400;
/// The longest one gate is waited for, with the service lock held: what the owner does meanwhile waits behind it. One that is
/// owed a change of the owner's is waited for until it has been restarted (`RELOAD_WAIT` and the restart).
const ONE_GATE: Duration = Duration::from_secs(20);
const OWED_GATE: Duration = Duration::from_secs(60);

/// A gate that gives no answer is asked at every round this many times, after that in every `SELDOM`-th round: each time
/// takes the service lock for as long as it is waited for.
const PATIENT: u32 = 4;
const SELDOM: u32 = 10;

type Known = BTreeMap<String, BTreeMap<Ipv4Addr, i64>>;

/// What a name was looked up to: `fresh` — the answer of the last look-up (None — it failed), `known` — with what it was
/// within the hour.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Addrs {
    pub fresh: Option<Vec<Ipv4Addr>>,
    pub known: BTreeMap<Ipv4Addr, i64>,
}

/// What the gate of a project was told of its providers (`host:port` → addresses).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    /// The addresses in its file, the one to use first at the front. A provider that stands there by its name is not here.
    pub now: BTreeMap<String, Vec<Ipv4Addr>>,
    /// Those that have left the file and may still carry something on its way, and since when.
    #[serde(default)]
    pub before: BTreeMap<String, BTreeMap<Ipv4Addr, i64>>,
    /// When the addresses in the file were last changed (unix seconds).
    #[serde(default)]
    pub at: i64,
    /// The file was written and the gate has not said that it reads it.
    #[serde(default)]
    pub unread: bool,
}

impl Told {
    /// Every address the gate may use now, with its port.
    pub fn uses(&self) -> impl Iterator<Item = (Ipv4Addr, u16)> + '_ {
        let port = |p: &str| p.rsplit_once(':').and_then(|(_, n)| n.parse::<u16>().ok());
        let now = self.now.iter().filter_map(move |(p, a)| Some((port(p)?, a.clone())));
        let before = self.before.iter().filter_map(move |(p, a)| Some((port(p)?, a.keys().copied().collect())));
        now.chain(before).flat_map(|(p, a)| a.into_iter().map(move |a| (a, p)))
    }

    /// What it becomes when the file says `next`: an address that leaves the file is remembered as one that may still be in
    /// use. A provider that is not in the file at all — revoked, or its address changed by the owner — is not: that is the
    /// owner's will and holds at once.
    fn tell(&self, next: BTreeMap<String, Vec<Ipv4Addr>>, granted: &BTreeSet<String>, now: i64) -> Told {
        let mut before: BTreeMap<String, BTreeMap<Ipv4Addr, i64>> = BTreeMap::new();
        for p in granted {
            let stays = next.get(p).cloned().unwrap_or_default();
            let mut gone = self.before.get(p).cloned().unwrap_or_default();
            for a in self.now.get(p).into_iter().flatten() { gone.entry(*a).or_insert(now); }
            gone.retain(|a, _| !stays.contains(a));
            if !gone.is_empty() { before.insert(p.clone(), gone); }
        }
        let at = if next == self.now { self.at } else { now };
        Told { now: next, before, at, unread: self.unread }
    }
}

/// The addresses a gate's file is to have for one provider, the one to use first at the front. `file` — what it has now
/// (empty: the name), `at` — since when; `known` — what the gate may be told of; `fresh` — the last answer.
///
/// The file is left as it is while its first address is one the name still has and nothing else has changed, and whenever
/// the look-up failed. It changes when the name has moved: no address of the file is in the answer (`MOVED`, `MOVED_POOL`). Any
/// other change waits for its turn (`CALM`). What is in the answer goes to the front, the rest behind it, the latest seen first.
pub fn plan(file: &[Ipv4Addr], at: i64, known: &BTreeMap<Ipv4Addr, i64>, fresh: &[Ipv4Addr], now: i64) -> Vec<Ipv4Addr> {
    let mut want: Vec<Ipv4Addr> = known.keys().copied().collect();
    want.sort_by_key(|a| if fresh.contains(a) { (0, 0, *a) } else { (1, -known[a], *a) });
    let Some(first) = file.first() else { return want };
    if want.is_empty() || fresh.is_empty() { return file.to_vec() }
    let moved = !file.iter().any(|a| fresh.contains(a));
    let other = file.iter().collect::<BTreeSet<_>>() != want.iter().collect::<BTreeSet<_>>();
    // not in an answer for `CALM`: the name does not have it any more
    let lost = !fresh.contains(first) && known.get(first).is_none_or(|seen| now - seen >= CALM);
    // a clock that was moved back does not make the turn a long one
    let turn = |every: i64| !(0..every).contains(&(now - at));
    if moved && turn(if file.len() > POOL { MOVED_POOL } else { MOVED }) || (other || lost) && turn(CALM) { want } else { file.to_vec() }
}

/// The addresses this network namespace holds a connection to: `/proc/<pid>/net/tcp`. One that is over on both sides
/// (TIME_WAIT, CLOSE) and a listening socket are none.
pub fn peers(tcp: &str) -> BTreeSet<Ipv4Addr> {
    tcp.lines().skip(1).filter_map(|l| {
        let mut f = l.split_whitespace().skip(2);
        let (remote, state) = (f.next()?, f.next()?);
        if matches!(state, "06" | "07" | "0A") { return None }
        // the kernel prints the address as a number in the machine's own byte order
        Some(Ipv4Addr::from(u32::from_str_radix(remote.split_once(':')?.0, 16).ok()?.to_ne_bytes()))
    }).collect()
}

/// What this process keeps for itself.
#[derive(Default)]
pub struct GateAddrs {
    /// The last look-up of each name and its answer.
    looks: Mutex<HashMap<String, (Instant, Option<Vec<Ipv4Addr>>)>>,
    /// Projects whose gate did not take a file with addresses: by name until the core starts again (`Service::write_gate`).
    by_name: Mutex<HashSet<String>>,
    /// Projects whose gate waits for a moment without anything on its way (`Service::write_gate`).
    waits: Mutex<HashSet<String>>,
    /// Projects whose gate has not read yet what the owner has changed, or has refused it (`Service::write_gate`): that has to
    /// arrive.
    owed: Mutex<HashSet<String>>,
    /// The last trouble told of each gate.
    said: Mutex<HashMap<String, String>>,
    /// For how many rounds a gate has given no answer, those in which it was not asked counted.
    silent: Mutex<HashMap<String, u32>>,
    /// One `gates_follow` at a time.
    follows: tokio::sync::Mutex<()>,
}

impl GateAddrs {
    pub(crate) fn is_by_name(&self, project: &str) -> bool { self.by_name.lock().unwrap_or_else(|e| e.into_inner()).contains(project) }
    pub(crate) fn set_by_name(&self, project: &str) { self.by_name.lock().unwrap_or_else(|e| e.into_inner()).insert(project.into()); }
    pub(crate) fn waits(&self, project: &str) -> bool { self.waits.lock().unwrap_or_else(|e| e.into_inner()).contains(project) }
    /// True — it did not wait before.
    pub(crate) fn set_waits(&self, project: &str, on: bool) -> bool {
        let mut w = self.waits.lock().unwrap_or_else(|e| e.into_inner());
        if on { w.insert(project.into()) } else { w.remove(project); false }
    }
    pub(crate) fn owes(&self, project: &str) -> bool { self.owed.lock().unwrap_or_else(|e| e.into_inner()).contains(project) }
    /// True — nothing was owed to it before.
    pub(crate) fn set_owes(&self, project: &str, on: bool) -> bool {
        let mut o = self.owed.lock().unwrap_or_else(|e| e.into_inner());
        if on { o.insert(project.into()) } else { o.remove(project); false }
    }
    /// Whether this is news about a gate; None — it is well again.
    pub(crate) fn news(&self, project: &str, trouble: Option<&str>) -> bool {
        let mut said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        match trouble { Some(t) => said.insert(project.into(), t.into()).as_deref() != Some(t), None => { said.remove(project); false } }
    }
    /// Whether a gate is asked in this round: one that has been silent for `PATIENT` of them only in every `SELDOM`-th.
    fn its_turn(&self, project: &str) -> bool {
        let mut silent = self.silent.lock().unwrap_or_else(|e| e.into_inner());
        let Some(n) = silent.get_mut(project).filter(|n| **n >= PATIENT) else { return true };
        *n += 1;
        *n % SELDOM == 0
    }
    fn answered(&self, project: &str, yes: bool) {
        let mut silent = self.silent.lock().unwrap_or_else(|e| e.into_inner());
        if yes { silent.remove(project); return }
        let n = silent.entry(project.into()).or_default();
        if *n < PATIENT { *n += 1; }
    }
    /// A project that is gone: one made again under its name begins anew.
    pub(crate) fn forget(&self, project: &str) {
        for set in [&self.by_name, &self.waits, &self.owed] { set.lock().unwrap_or_else(|e| e.into_inner()).remove(project); }
        self.said.lock().unwrap_or_else(|e| e.into_inner()).remove(project);
        self.silent.lock().unwrap_or_else(|e| e.into_inner()).remove(project);
    }
    /// A gate has the file it is to have and reads it: nothing is owed to it, and its next trouble is news.
    pub(crate) fn well(&self, project: &str) {
        self.set_owes(project, false);
        self.answered(project, true);
        self.news(project, None);
    }
    #[cfg(test)]
    pub(crate) fn forget_looks(&self) { self.looks.lock().unwrap().clear(); }
}

impl Service {
    /// The addresses of these providers. Names are looked up all at once, `DNS_WAIT` at most — one whose last answer is
    /// younger than `young` is not asked again — and what is known of them is brought up to date in the store.
    pub(crate) async fn provider_addrs(&self, targets: &BTreeSet<(String, u16)>, young: Duration) -> BTreeMap<String, Addrs> {
        let asked: BTreeMap<&str, u16> = targets.iter().map(|(n, p)| (n.as_str(), *p)).collect();
        if asked.is_empty() { return BTreeMap::new() }
        let host = self.wsnet.host();
        let looked = futures_util::future::join_all(asked.iter().map(|(name, port)| {
            let host = host.clone();
            let last = self.gateaddr.looks.lock().unwrap_or_else(|e| e.into_inner()).get(*name).filter(|(t, _)| t.elapsed() < young).map(|(_, a)| a.clone());
            async move {
                if let Some(a) = last { return (*name, a, false) }
                let a = match name.parse::<Ipv4Addr>() {
                    Ok(ip) => Some(vec![ip]),
                    // the server's own /etc/hosts may name a provider that lives on it by a loopback address; a gate that dials
                    // one, or 0.0.0.0, dials itself
                    Err(_) => tokio::time::timeout(DNS_WAIT, host.lookup(name.to_string(), *port)).await.ok().flatten().map(|a| a.into_iter().filter(|a| !a.is_loopback() && !a.is_unspecified()).collect()),
                };
                (*name, a.filter(|a| !a.is_empty()), true)
            }
        })).await;
        {
            let mut looks = self.gateaddr.looks.lock().unwrap_or_else(|e| e.into_inner());
            for (name, a, new) in &looked { if *new { looks.insert(name.to_string(), (Instant::now(), a.clone())); } }
        }
        let now = host.now().wall;
        let known = self.store.update_kv(KV_KNOWN, |doc: &mut Known| {
            for (name, fresh, _) in &looked { remember(doc.entry(name.to_string()).or_default(), fresh.as_deref(), now); }
            // a provider nobody has any more; an entry without an address is only noise
            doc.retain(|name, v| !v.is_empty() && (asked.contains_key(name.as_str()) || v.values().any(|t| now - *t < FORGET)));
            doc.clone()
        }).unwrap_or_else(|e| { tracing::warn!("the addresses of the providers were not recorded: {e:#}"); Known::new() });
        looked.into_iter().map(|(name, fresh, _)| {
            let mut a = Addrs { known: known.get(name).cloned().unwrap_or_default(), fresh };
            // a store that does not write: what was answered now is known at least
            for ip in a.fresh.iter().flatten() { a.known.entry(*ip).or_insert(now); }
            (name.to_string(), a)
        }).collect()
    }

    /// What every gate was told.
    pub(crate) fn gates_told(&self) -> BTreeMap<String, Told> {
        self.store.get_kv(KV_TOLD).ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
    /// Write down what a gate was told; None — it has no gate any more.
    pub(crate) fn gate_tell(&self, project: &str, told: Option<Told>) -> anyhow::Result<()> {
        self.store.update_kv(KV_TOLD, |doc: &mut BTreeMap<String, Told>| match told.filter(|t| *t != Told::default()) { Some(t) => { doc.insert(project.into(), t); } None => { doc.remove(project); } })
    }

    /// The external providers of a project's grants, as `host:port` → `https://host[:port]`; those given by an address
    /// are not here: they stand in the file as they are.
    pub(crate) fn gate_providers(&self, project: &str) -> anyhow::Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        for g in self.store.list_grants(Some(project))? {
            let Some(app) = self.store.get_app(&g.app)?.filter(|a| a.manifest.kind == AppKind::External) else { continue };
            let Ok((url, _)) = self.external_target(&app) else { continue };
            if let Some((host, port)) = host_port(&url).filter(|(h, _)| h.parse::<Ipv4Addr>().is_err()) { out.insert(format!("{host}:{port}"), url); }
        }
        Ok(out)
    }

    /// How the external providers stand in the gates' files, a line each (`cloudd ws-net show`).
    pub fn gates_say(&self) -> anyhow::Result<Vec<String>> {
        let told = self.gates_told();
        let mut out = Vec::new();
        for st in self.store.list_projects()? {
            let t = told.get(&st.name).cloned().unwrap_or_default();
            for provider in self.gate_providers(&st.name)?.into_keys() {
                let how = match t.now.get(&provider) {
                    Some(a) => t!("by the addresses {}{}", a.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", "), if t.unread { t!(" (the gate has not read the new file yet)") } else { "" }),
                    None => t!("by name (the address is not known yet, or the gate is busy with an answer and will read the new file when it is free)").into(),
                };
                out.push(t!("gate of project {}: {provider} — {how}", st.name));
            }
        }
        Ok(out)
    }

    /// The addresses the file of a project's gate is to have now (`plan`), by provider; one without any stands by its name.
    /// `told` — what it was told so far. Nothing is looked up: the known ones and the last answer are used.
    pub(crate) fn gate_plan(&self, project: &str, providers: &BTreeMap<String, String>, told: &Told) -> BTreeMap<String, Vec<Ipv4Addr>> {
        if self.gateaddr.is_by_name(project) { return BTreeMap::new() }
        let known: Known = self.store.get_kv(KV_KNOWN).ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let now = self.wsnet.host().now().wall;
        let mut out = BTreeMap::new();
        for (provider, url) in providers {
            let Some((host, port)) = host_port(url) else { continue };
            let file = told.now.get(provider).map(Vec::as_slice).unwrap_or_default();
            // one it was told already is let through already
            let may = |a: &Ipv4Addr| file.contains(a) || self.wsnet.gate_may(project, (*a, port));
            let known: BTreeMap<Ipv4Addr, i64> = known.get(&host).into_iter().flatten().filter(|(a, _)| may(a)).map(|(a, t)| (*a, *t)).collect();
            let fresh = self.gateaddr.looks.lock().unwrap_or_else(|e| e.into_inner()).get(&host).and_then(|(_, a)| a.clone()).unwrap_or_default();
            let fresh: Vec<Ipv4Addr> = fresh.into_iter().filter(|a| known.contains_key(a)).collect();
            let next = plan(file, told.at, &known, &fresh, now);
            if !next.is_empty() { out.insert(provider.clone(), next); }
        }
        out
    }

    /// The gates follow the addresses of their providers — after a pass, so that the table has them already: a file that is
    /// to have others is written anew and read, one a gate has not read yet is offered again, and an address that has left
    /// a file is let go once nothing uses it. The service lock is taken for one gate at a time, and whatever holds it comes
    /// first; what is not done now is done at the next pass.
    pub(crate) async fn gates_follow(&self) {
        let Ok(_one) = self.gateaddr.follows.try_lock() else { return };
        let Ok(projects) = self.store.list_projects() else { return };
        // under `off` no pass looks the names up: they are looked up here
        let targets: BTreeSet<(String, u16)> = projects.iter().flat_map(|st| self.gate_providers(&st.name).unwrap_or_default().into_values()).filter_map(|u| host_port(&u)).collect();
        self.provider_addrs(&targets, WATCH / 2).await;
        for st in projects.iter().filter(|st| self.gateaddr.its_turn(&st.name)) {
            let Ok(_g) = tokio::time::timeout(Duration::from_secs(5), self.lock.lock()).await else { return };
            // cut short, it leaves the file as one the gate has not read (`Told::unread`): it is offered again
            let wait = if self.gateaddr.owes(&st.name) { OWED_GATE } else { ONE_GATE };
            let done = tokio::time::timeout(wait, self.gate_follows(st)).await.unwrap_or_else(|_| Err(anyhow::anyhow!(said!("no answer in {} s", wait.as_secs()))));
            self.gateaddr.answered(&st.name, done.is_ok() && !self.gateaddr.owes(&st.name));
            if let Err(e) = done { if self.gateaddr.news(&st.name, Some(&format!("{e:#}"))) { tracing::warn!("gate {}: the provider's addresses were not passed on: {e:#}", st.gate_name()); } }
        }
        // a project that is gone
        for name in self.gates_told().keys().filter(|n| matches!(self.store.get_project(n), Ok(None))) { let _ = self.gate_tell(name, None); }
    }

    /// `gates_follow` for one gate, under the service lock: its grants are what they are now.
    async fn gate_follows(&self, st: &ProjectState) -> anyhow::Result<()> {
        // deleted while this round waited for the lock: a file written now would bring a part of it back
        if self.store.get_project(&st.name)?.is_none() { self.gateaddr.forget(&st.name); return Ok(()) }
        let mut t = self.gates_told().remove(&st.name).unwrap_or_default();
        if self.gate_lets_go(st, &mut t).await { self.gate_tell(&st.name, Some(t.clone()))?; }
        if !t.unread && !self.gateaddr.waits(&st.name) && !self.gateaddr.owes(&st.name) && self.gate_plan(&st.name, &self.gate_providers(&st.name)?, &t) == t.now { return Ok(()) }
        self.write_gate(st, self.gateaddr.owes(&st.name)).await
    }

    /// The addresses that have left the file of a gate which reads it, and to which it holds no connection any more, are
    /// forgotten: the next pass takes them out of the table. True — something was. When it cannot be told, they stay —
    /// `HOLD` at most.
    async fn gate_lets_go(&self, st: &ProjectState, t: &mut Told) -> bool {
        if t.before.is_empty() || t.unread { return false }
        let held: Option<BTreeSet<Ipv4Addr>> = match self.docker.container_facts(&st.gate_name()).await {
            // not running: it holds nothing
            Ok(None) => Some(BTreeSet::new()),
            Ok(Some(f)) if !f.running => Some(BTreeSet::new()),
            Ok(Some(f)) => f.pid.and_then(|pid| self.wsnet.host().read(&format!("/proc/{pid}/net/tcp"))).map(|t| peers(&t)),
            Err(_) => None,
        };
        let now = self.wsnet.host().now().wall;
        let was = t.before.clone();
        for v in t.before.values_mut() { v.retain(|a, since| now - *since < HOLD && held.as_ref().is_none_or(|h| h.contains(a))); }
        t.before.retain(|_, v| !v.is_empty());
        t.before != was
    }

    /// `Told` for a file that says `next`.
    pub(crate) fn gate_told_next(&self, told: &Told, next: BTreeMap<String, Vec<Ipv4Addr>>, providers: &BTreeMap<String, String>) -> Told {
        told.tell(next, &providers.keys().cloned().collect(), self.wsnet.host().now().wall)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WsNetMode;
    use crate::wsnet::tests::{setup, Sim, CONTAINERS, NETWORKS};
    use crate::wsnet::WsNetState;
    use crate::wstrial::Now;
    use axum::response::IntoResponse;
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    const T0: i64 = 1_798_000_000;
    fn ip(s: &str) -> Ipv4Addr { s.parse().unwrap() }
    fn ips(s: &[&str]) -> Vec<Ipv4Addr> { s.iter().map(|a| ip(a)).collect() }
    const A: &str = "203.0.113.7";
    const B: &str = "203.0.113.9";
    const C: &str = "203.0.113.11";

    // ---- what is decided without a host ----

    #[test]
    fn the_file_follows_the_name() {
        let known = |v: &[(&str, i64)]| -> BTreeMap<Ipv4Addr, i64> { v.iter().map(|(a, t)| (ip(a), T0 + t)).collect() };
        let plan = |file: &[&str], at: i64, k: &[(&str, i64)], fresh: &[&str], now: i64| plan(&ips(file), T0 + at, &known(k), &ips(fresh), T0 + now);
        // by its name until there is an address
        assert_eq!(plan(&[], 0, &[], &[], 0), ips(&[]));
        assert_eq!(plan(&[], 0, &[(A, 0), (B, 0)], &[B], 0), ips(&[B, A]), "what it answers with is first");
        assert_eq!(plan(&[], 0, &[(A, 0), (B, -300)], &[], 0), ips(&[A, B]), "no answer yet: the one seen last");
        // nothing new, in any order
        assert_eq!(plan(&[B, A], 0, &[(A, 0), (B, 0)], &[A, B], 5000), ips(&[B, A]));
        // the name has moved: at once, the new address first, the old one still there
        assert_eq!(plan(&[A], 0, &[(A, 900), (B, 1000)], &[B], 1000), ips(&[B, A]));
        // …and moves again and again: once a minute
        assert_eq!(plan(&[B, A], 1000, &[(A, 900), (B, 1000), (C, 1015)], &[C], 1015), ips(&[B, A]));
        assert_eq!(plan(&[B, A], 1000, &[(A, 900), (B, 1000), (C, 1015)], &[C], 1060), ips(&[C, B, A]));
        // one more, or one fewer: when it is its turn
        assert_eq!(plan(&[A], 1000, &[(A, 1300), (B, 1300)], &[A, B], 1300), ips(&[A]));
        assert_eq!(plan(&[A], 1000, &[(A, 1600), (B, 1600)], &[A, B], 1600), ips(&[A, B]));
        assert_eq!(plan(&[B, A], 0, &[(B, 3600)], &[B], 3600), ips(&[B]));
        // back to the first address: the order alone changes, once the other one has not been answered with for ten minutes
        assert_eq!(plan(&[B, A], 0, &[(A, 1200), (B, 900)], &[A], 1200), ips(&[B, A]));
        assert_eq!(plan(&[B, A], 0, &[(A, 1500), (B, 900)], &[A], 1500), ips(&[A, B]));
        // a name that answers with one of its addresses each time is not a name that moves
        assert_eq!(plan(&[A, B], 0, &[(A, 4800), (B, 5000)], &[B], 5000), ips(&[A, B]));
        // a look-up that failed changes nothing, whatever is known; nor does an answer the table does not have yet
        assert_eq!(plan(&[B, A], 0, &[(A, 0)], &[], 90_000), ips(&[B, A]));
        assert_eq!(plan(&[A], 0, &[], &[], 90_000), ips(&[A]));
        // a clock moved back by a day does not make anybody wait for a day
        assert_eq!(plan(&[A], 0, &[(A, -86_400), (B, -86_400)], &[A, B], -86_400), ips(&[A, B]));
    }

    #[test]
    fn what_was_told_covers_what_may_still_be_used() {
        let p = "p.example:443".to_string();
        let granted = BTreeSet::from([p.clone()]);
        let t = Told::default().tell([(p.clone(), ips(&[A]))].into(), &granted, T0);
        assert_eq!((t.uses().collect::<Vec<_>>(), t.at), (vec![(ip(A), 443)], T0));
        let t = t.tell([(p.clone(), ips(&[B, C]))].into(), &granted, T0 + 5);
        assert_eq!((t.uses().collect::<BTreeSet<_>>(), t.at), (ips(&[A, B, C]).into_iter().map(|a| (a, 443)).collect(), T0 + 5));
        // the same file for another reason: nothing begins anew; an address that comes back is in the file again
        let same = t.tell(t.now.clone(), &granted, T0 + 50);
        assert_eq!(same, t);
        let t = t.tell([(p.clone(), ips(&[A, B]))].into(), &granted, T0 + 60);
        assert_eq!(t.before[&p], BTreeMap::from([(ip(C), T0 + 60)]));
        // by its name again: what was dialled by address may still be on its way
        assert_eq!(t.tell(BTreeMap::new(), &granted, T0 + 70).uses().count(), 3);
        // revoked: at once
        assert_eq!(t.tell(BTreeMap::new(), &BTreeSet::new(), T0 + 70).uses().count(), 0);
    }

    fn tcp(rows: &[(&str, &str)]) -> String {
        let hex = |a: &str| format!("{:08X}", u32::from_ne_bytes(ip(a).octets()));
        rows.iter().enumerate().fold("  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n".to_string(), |t, (i, (a, state))| {
            t + &format!("   {i}: {}:9C40 {}:01BB {state} 00000000:00000000 00:00000000 00000000     0        0 1234 1 0000000000000000 20 4 30 10 -1\n", hex("10.200.5.2"), hex(a))
        })
    }

    #[test]
    fn the_connections_of_a_gate() {
        assert_eq!(peers(&tcp(&[(A, "01"), (B, "06"), (C, "08"), ("0.0.0.0", "0A")])), ips(&[A, C]).into_iter().collect());
        for junk in ["", "header\n", "header\n  garbage\n 0: 00:00 zz:01BB 01\n"] { assert!(peers(junk).is_empty(), "{junk:?}"); }
    }

    // ---- with a made-up Docker and host ----

    /// What became of one `caddy reload`: the project, the providers' addresses in the file at that moment, and whether the
    /// table in the kernel let the gate reach every one of them by then.
    type Read = (String, Vec<Ipv4Addr>, bool);

    /// The gates of the made-up Docker.
    #[derive(Default)]
    struct Gates {
        reads: Vec<Read>,
        restarts: Vec<String>,
        /// What the next reloads end with (exit code, words); after them they go through.
        answers: VecDeque<(i32, String)>,
        stopped: bool,
        /// Docker does not restart them.
        stuck: bool,
        /// How many times yet Docker is asked how a command ended before it has written that down.
        early: usize,
        /// Requests on their way; None — nobody can tell.
        requests: Option<u64>,
        execs: HashMap<String, (String, Vec<String>)>,
    }

    fn addrs_in(text: &str) -> Vec<Ipv4Addr> {
        text.lines().filter(|l| l.trim_start().starts_with("reverse_proxy ")).flat_map(|l| l.split_whitespace()).filter_map(|w| w.trim_start_matches("http://").split_once(':')?.0.parse().ok()).collect()
    }

    /// The networks and containers of the tests of `wsnet`, and a gate per project that reads its file when it is told to.
    async fn docker(dir: &Path, sim: Arc<Mutex<Option<Arc<Sim>>>>) -> Arc<Mutex<Gates>> {
        let l = tokio::net::UnixListener::bind(dir.join("docker.sock")).unwrap();
        let gates = Arc::new(Mutex::new(Gates { requests: Some(0), ..Default::default() }));
        let (state, dir) = (gates.clone(), dir.to_path_buf());
        let app = axum::Router::new().fallback(move |mut req: axum::extract::Request| {
            let (gates, dir, sim) = (state.clone(), dir.clone(), sim.lock().unwrap().clone());
            async move {
                let path = req.uri().path().to_string();
                let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && !p.starts_with("v1.")).collect();
                let json = |v: serde_json::Value| axum::Json(v).into_response();
                match parts.as_slice() {
                    ["networks"] => json(serde_json::from_str(NETWORKS).unwrap()),
                    ["containers", "json"] => json(serde_json::from_str(CONTAINERS).unwrap()),
                    ["containers", _, "json"] => { let on = !gates.lock().unwrap().stopped; json(serde_json::json!({ "Id": "g", "State": { "Status": if on { "running" } else { "exited" }, "Running": on, "Pid": if on { 4242 } else { 0 } } })) }
                    ["containers", _, "restart"] if gates.lock().unwrap().stuck => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, axum::Json(serde_json::json!({ "message": "cannot restart container" }))).into_response(),
                    ["containers", name, "restart"] => { gates.lock().unwrap().restarts.push(name.to_string()); axum::http::StatusCode::NO_CONTENT.into_response() }
                    ["containers", name, "exec"] => {
                        let name = name.to_string();
                        let body = axum::body::to_bytes(std::mem::take(req.body_mut()), 1 << 20).await.unwrap();
                        let cmd: Vec<String> = serde_json::from_value(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["Cmd"].clone()).unwrap();
                        let mut g = gates.lock().unwrap();
                        let id = format!("x{}", g.execs.len());
                        g.execs.insert(id.clone(), (name, cmd));
                        json(serde_json::json!({ "Id": id }))
                    }
                    ["exec", id, "start"] => {
                        let (code, words) = {
                            let mut g = gates.lock().unwrap();
                            let (name, cmd) = g.execs[*id].clone();
                            let project = name.trim_start_matches("gate-").to_string();
                            if cmd[0] == "wget" {
                                match g.requests { Some(n) => (0, serde_json::json!([{ "address": "a:1", "num_requests": n, "fails": 0 }, { "address": "b:1", "num_requests": 0, "fails": 1 }]).to_string()), None => (1, "wget: can't connect to remote host".to_string()) }
                            } else {
                                assert_eq!(cmd, ["caddy", "reload", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"]);
                                let file = addrs_in(&std::fs::read_to_string(dir.join("state/gates").join(&project).join("Caddyfile")).unwrap());
                                let let_through = file.iter().all(|a| sim.as_ref().is_some_and(|s| s.lets(*a)));
                                g.reads.push((project, file, let_through));
                                g.answers.pop_front().unwrap_or((0, "using config from file".into()))
                            }
                        };
                        let id = id.to_string();
                        gates.lock().unwrap().execs.insert(format!("{id}-ended"), (code.to_string(), vec![]));
                        let up = hyper::upgrade::on(&mut req);
                        tokio::spawn(async move {
                            use tokio::io::AsyncWriteExt;
                            let mut io = hyper_util::rt::TokioIo::new(up.await.unwrap());
                            let mut frame = vec![2u8, 0, 0, 0];
                            frame.extend((words.len() as u32).to_be_bytes());
                            frame.extend(words.as_bytes());
                            io.write_all(&frame).await.unwrap();
                            io.shutdown().await.unwrap();
                        });
                        (axum::http::StatusCode::SWITCHING_PROTOCOLS, [("connection", "upgrade"), ("upgrade", "tcp")]).into_response()
                    }
                    ["exec", _, "json"] if { let mut g = gates.lock().unwrap(); let early = g.early > 0; g.early = g.early.saturating_sub(1); early } => json(serde_json::json!({ "ExitCode": null, "Running": true })),
                    ["exec", id, "json"] => { let code: i32 = gates.lock().unwrap().execs[&format!("{id}-ended")].0.parse().unwrap(); json(serde_json::json!({ "ExitCode": code, "Running": false })) }
                    _ => (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "message": "not found" }))).into_response(),
                }
            }
        });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        gates
    }

    struct Stand { s: Service, sim: Arc<Sim>, gates: Arc<Mutex<Gates>>, dir: tempfile::TempDir }
    impl Stand {
        /// Two projects; alpha has a model provider over https at `p.example` and an app of its own. `mode` holds, the name
        /// answers with `addrs`, and nothing has run yet.
        async fn new(mode: WsNetMode, addrs: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let slot = Arc::new(Mutex::new(None));
            let gates = docker(dir.path(), slot.clone()).await;
            let sim = setup(&crate::tests::test_service(dir.path(), dir.path().join("incus.sock")));
            *slot.lock().unwrap() = Some(sim.clone());
            let st = Stand { s: Self::core(dir.path(), mode, &sim), sim, gates, dir };
            st.s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", "https://p.example").unwrap();
            let mut gitea = st.s.store.get_app("gitea").unwrap().unwrap();
            gitea.manifest.endpoint = crate::model::Endpoint { service: "gitea".into(), port: 3000 };
            st.s.store.upsert_app(&gitea).unwrap();
            st.answers(addrs);
            st.clock(0);
            st
        }
        fn core(dir: &Path, mode: WsNetMode, sim: &Arc<Sim>) -> Service {
            let mut s = crate::tests::test_service(dir, dir.join("incus.sock"));
            s.wsnet = Arc::new(WsNetState::load(&s.store, Some(mode), false));
            s.wsnet.set_host(sim.clone());
            s
        }
        fn answers(&self, addrs: &[&str]) { let mut n = self.sim.names.lock().unwrap(); if addrs.is_empty() { n.clear(); } else { n.insert("p.example".into(), ips(addrs)); } }
        fn clock(&self, secs: i64) { *self.sim.clock.lock().unwrap() = Some(Now { wall: T0 + secs, boot: "b".into(), up: 100 + secs }); }
        /// One round of the watch: the pass, then the gates.
        async fn round(&self) { let _ = self.s.ensure_ws_net().await; self.s.gates_follow().await; }
        fn path(&self) -> PathBuf { self.dir.path().join("state/gates/alpha/Caddyfile") }
        fn file(&self) -> String { std::fs::read_to_string(self.path()).unwrap() }
        fn reads(&self) -> Vec<Read> { std::mem::take(&mut self.gates.lock().unwrap().reads) }
        fn restarts(&self) -> usize { self.gates.lock().unwrap().restarts.len() }
        fn holds(&self, rows: &[(&str, &str)]) { self.sim.files.lock().unwrap().insert("/proc/4242/net/tcp".into(), tcp(rows)); }
        fn told(&self) -> Told { self.s.gates_told().remove("alpha").unwrap_or_default() }
        fn events(&self) -> Vec<String> { self.s.store.recent_events(50).unwrap().into_iter().filter(|e| e.kind == "gate").map(|e| e.message).rev().collect() }
        fn alpha(&self) -> ProjectState { self.s.store.get_project("alpha").unwrap().unwrap() }
    }
    fn read(addrs: &[&str]) -> Read { ("alpha".into(), ips(addrs), true) }

    /// The whole life of an address: let through, then told; gone from the file, held while something uses it, then gone.
    #[tokio::test]
    async fn an_address_is_let_through_first_and_told_after_and_leaves_the_other_way_round() {
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[A])]);
        assert!(st.file().contains(&format!("reverse_proxy @models {A}:443 {{\n      header_up Host p.example:443\n")) && st.file().contains("  reverse_proxy gitea:3000 {\n"), "{}", st.file());
        // the same again: nobody is told anything
        st.clock(1000);
        st.round().await;
        assert_eq!(st.reads(), vec![]);
        // the provider moves while an answer from the old address is on its way
        st.holds(&[(A, "01")]);
        st.answers(&[B]);
        st.s.ensure_ws_net().await.unwrap();
        assert!(st.sim.lets(ip(B)) && st.sim.lets(ip(A)) && !st.file().contains(B), "the table first");
        st.s.gates_follow().await;
        assert_eq!(st.reads(), vec![read(&[B, A])], "the new one is used first, the old one stays");
        // an hour later the old one leaves the file — not the table: the answer still comes
        st.clock(1000 + 3600);
        st.round().await;
        assert_eq!((st.reads(), st.told().before["p.example:443"].len()), (vec![read(&[B])], 1));
        for _ in 0..3 { st.round().await; }
        assert!(st.sim.lets(ip(A)), "as long as the gate holds a connection to it");
        // the answer has ended
        st.holds(&[(A, "06"), (B, "01")]);
        st.round().await;
        assert!(st.told().before.is_empty() && st.sim.lets(ip(A)), "let go; the next pass takes it out");
        st.round().await;
        assert!(!st.sim.lets(ip(A)) && st.sim.lets(ip(B)));
        assert_eq!((st.reads(), st.restarts()), (vec![], 0));
    }

    #[tokio::test]
    async fn a_look_up_that_fails_changes_nothing_not_even_after_a_restart() {
        let st = Stand::new(WsNetMode::Enforce, &[A, B]).await;
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[A, B])]);
        let file = st.file();
        st.answers(&[]);
        for secs in [15, 3600, 90_000] { st.clock(secs); st.round().await; }
        assert_eq!((st.file(), st.reads()), (file.clone(), vec![]));
        assert!(st.sim.lets(ip(A)) && st.sim.lets(ip(B)));
        // the core starts again and the names still do not answer: the same table, the same file, nobody is told
        let s2 = Stand::core(st.dir.path(), WsNetMode::Enforce, &st.sim);
        st.sim.reboot();
        s2.ensure_ws_net().await.unwrap();
        s2.write_gate(&st.alpha(), true).await.unwrap();
        s2.gates_follow().await;
        assert!(st.sim.lets(ip(A)) && st.sim.lets(ip(B)));
        assert_eq!((st.file(), st.reads()), (file, vec![]));
    }

    #[tokio::test]
    async fn by_its_name_until_there_is_an_address() {
        for mode in [WsNetMode::Enforce, WsNetMode::Report, WsNetMode::Off] {
            let st = Stand::new(mode, &[]).await;
            st.s.write_gate(&st.alpha(), true).await.unwrap();
            assert!(st.file().contains("reverse_proxy @models https://p.example {\n      header_up Host {upstream_hostport}\n"), "{}", st.file());
            st.round().await;
            assert_eq!(st.reads().len(), 1, "{mode:?}: no address, nothing new");
            assert_eq!(st.s.gates_say().unwrap(), vec!["gate of project alpha: p.example:443 — by name (the address is not known yet, or the gate is busy with an answer and will read the new file when it is free)"]);
            st.answers(&[A]);
            st.s.gateaddr.forget_looks();
            st.round().await;
            // under `off` there is no table to let anything through
            assert_eq!(st.reads(), vec![("alpha".into(), ips(&[A]), mode != WsNetMode::Off)], "{mode:?}");
            assert_eq!(st.s.gates_say().unwrap(), vec![format!("gate of project alpha: p.example:443 — by the addresses {A}")]);
        }
    }

    /// Under `enforce` a gate is not told of an address the table does not have, however long that takes; where nothing is
    /// refused it does not wait for the table.
    #[tokio::test]
    async fn a_table_that_does_not_go_in_holds_the_news_back() {
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.round().await;
        st.reads();
        st.answers(&[B]);
        st.sim.refuse(&[B]);
        for secs in [100, 1000] { st.clock(secs); st.round().await; }
        assert_eq!((st.reads(), st.told().now["p.example:443"].clone()), (vec![], ips(&[A])));
        st.sim.refuse(&[]);
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[B, A])]);
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        st.sim.refuse(&[A]);
        st.round().await;
        assert_eq!(st.reads(), vec![("alpha".into(), ips(&[A]), false)]);
    }

    /// A gate that does not answer is not restarted for a new address — that would cut every answer on its way — but asked
    /// again; until it has read the file both the old and the new addresses are let through. For a change of the owner's it is.
    #[tokio::test]
    async fn a_gate_that_does_not_answer_is_asked_again_and_not_restarted() {
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.round().await;
        st.reads();
        st.answers(&[B]);
        st.clock(100);
        let deaf = (1, "Error: sending configuration to instance: performing request: Post \"http://localhost:2019/load\": dial tcp 127.0.0.1:2019: connect: connection refused".to_string());
        st.gates.lock().unwrap().answers = std::iter::repeat_n(deaf.clone(), 5).chain([(137, String::new())]).collect();
        st.round().await;
        assert_eq!((st.reads().len(), st.told().unread, st.restarts()), (5, true, 0));
        // killed for want of memory
        st.round().await;
        assert_eq!((st.reads().len(), st.told().unread, st.restarts()), (1, true, 0));
        st.holds(&[]);
        assert!(st.sim.lets(ip(A)) && st.sim.lets(ip(B)), "it reads the old file still, whatever it holds now");
        st.round().await;
        assert_eq!((st.reads(), st.told().unread, st.restarts()), (vec![read(&[B, A])], false, 0));
        // a grant or a revocation has to arrive
        st.s.store.delete_grant("alpha", "git").unwrap();
        st.gates.lock().unwrap().answers = std::iter::repeat_n(deaf, 5).collect();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert_eq!((st.reads().len(), st.told().unread, st.restarts()), (5, false, 1));
        // one that only begins to listen is not restarted either
        st.s.store.put_grant(&crate::model::Grant { project: "alpha".into(), capability: "git".into(), app: "gitea".into(), granted_at: String::new() }).unwrap();
        st.gates.lock().unwrap().answers = [(1, "dial tcp [::1]:2019: connect: connection refused".to_string())].into();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert_eq!((st.reads().len(), st.restarts()), (2, 1));
        // a stopped one reads the file when it starts
        st.gates.lock().unwrap().stopped = true;
        st.s.store.delete_grant("alpha", "git").unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert_eq!((st.reads().len(), st.told().unread, st.restarts()), (0, false, 1));
        assert!(!st.file().contains("gitea"));
    }

    /// An address has left the file, but the gate has not read that: it may dial it any moment, so it stays let through though
    /// no connection to it is open — also when the core starts again in between.
    #[tokio::test]
    async fn an_address_stays_until_the_gate_has_read_that_it_is_gone() {
        let st = Stand::new(WsNetMode::Enforce, &[A, B]).await;
        st.round().await;
        st.reads();
        st.answers(&[B]);
        st.clock(3600);
        st.holds(&[]);
        let deaf = (1, "Error: performing request: dial tcp 127.0.0.1:2019: connect: connection refused".to_string());
        st.gates.lock().unwrap().answers = std::iter::repeat_n(deaf, 15).collect();
        for _ in 0..2 { st.round().await; }
        assert_eq!((addrs_in(&st.file()), st.told().unread, st.told().before.len()), (ips(&[B]), true, 1));
        let s2 = Stand::core(st.dir.path(), WsNetMode::Enforce, &st.sim);
        s2.ensure_ws_net().await.unwrap();
        s2.gates_follow().await;
        assert!(st.sim.lets(ip(A)) && st.sim.lets(ip(B)));
        assert_eq!((st.reads().len(), st.restarts()), (15, 0));
        // it reads the file: nothing uses the address any more
        st.round().await;
        assert_eq!((st.reads(), st.told().unread), (vec![read(&[B])], false));
        st.round().await;
        st.round().await;
        assert!(!st.sim.lets(ip(A)) && st.sim.lets(ip(B)) && st.told().before.is_empty());
    }

    /// A Caddy that does not take the file goes on with what it has: it gets the file with the names, as before; a file it
    /// does not take is never left in its place, and it is never restarted into one.
    #[tokio::test]
    async fn a_file_caddy_does_not_take_is_replaced_by_the_one_with_the_names() {
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.s.store.put_secret("app:llm-external", "LLM_EXTERNAL_KEY", "k-invented").unwrap();
        let mut app = st.s.store.get_app("llm-external").unwrap().unwrap();
        app.manifest.external.as_mut().unwrap().key_env = Some("LLM_EXTERNAL_KEY".into());
        st.s.store.upsert_app(&app).unwrap();
        let no = |w: &str| (1, format!("Error: adapting config using caddyfile: /etc/caddy/Caddyfile:12: {w} near k-invented"));
        st.gates.lock().unwrap().answers = [no("unrecognized subdirective stream_close_delay")].into();
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[A]), read(&[])]);
        let file = st.file();
        assert!(file.contains("reverse_proxy @models https://p.example {\n") && file.contains("\"k-invented\"") && !file.contains("stream_close_delay"), "{file}");
        assert_eq!(st.events(), vec!["the gate did not accept the file with the addresses of the providers — the providers stay in it by name: Error: adapting config using caddyfile: /etc/caddy/Caddyfile:12: unrecognized subdirective stream_close_delay near •••"]);
        // it stays so, and grants go on in the same way
        for secs in [15, 5000] { st.clock(secs); st.round().await; }
        st.s.store.delete_grant("alpha", "git").unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert_eq!((st.reads().len(), st.file().contains("stream_close_delay"), st.restarts()), (1, false, 0));
        // it takes neither: the file it runs with is put back, and that is said once
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.round().await;
        st.reads();
        let file = st.file();
        st.answers(&[B]);
        st.gates.lock().unwrap().answers = std::iter::repeat_n((1, "Error: sending configuration to instance: caddy responded with error: HTTP 400: {\"error\":\"loading config\"}".to_string()), 4).collect();
        st.clock(100);
        for _ in 0..2 { st.round().await; }
        assert_eq!((st.reads().len(), st.file(), st.told().now["p.example:443"].clone(), st.restarts()), (4, file, ips(&[A]), 0));
        assert_eq!(st.events().len(), 1, "{:?}", st.events());
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[B, A])], "taken in the end");
    }

    /// The first file of the new kind waits for a gate that carries nothing: the one before said nothing about streams, and
    /// Caddy closes an open WebSocket with it. What the owner changes does not wait.
    #[tokio::test]
    async fn the_first_new_file_waits_for_a_quiet_moment() {
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        // the file as the version before made it
        let routes = [
            crate::gate::GateRoute { capability: "git", upstream: crate::gate::Upstream::Internal("gitea:3000".into()) },
            crate::gate::GateRoute { capability: "llm", upstream: crate::gate::Upstream::External { url: "https://p.example".into(), key: None, addrs: vec![] } },
        ];
        let old = crate::gate::render_plain("alpha", &routes);
        crate::gate::write_caddyfile(st.path().parent().unwrap(), &old).unwrap();
        for (requests, secs) in [(Some(2), 0), (Some(1), 15), (None, 30)] {
            st.gates.lock().unwrap().requests = requests;
            st.clock(secs);
            st.round().await;
            // a start of the core does not hurry it either
            st.s.write_gate(&st.alpha(), true).await.unwrap();
            assert_eq!((st.reads(), st.file()), (vec![], old.clone()), "{requests:?}");
        }
        st.gates.lock().unwrap().requests = Some(0);
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[A])]);
        // from now on nothing waits for anything
        st.gates.lock().unwrap().requests = Some(3);
        st.answers(&[B]);
        st.clock(200);
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[B, A])]);
        // the owner's change over the old file
        crate::gate::write_caddyfile(st.path().parent().unwrap(), &old).unwrap();
        st.s.store.delete_grant("alpha", "git").unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert_eq!(st.reads().len(), 1);
    }

    /// What is revoked is refused at once, as before: neither the file nor the table keeps it for anything on its way.
    #[tokio::test]
    async fn a_revoked_provider_is_kept_for_nothing() {
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.round().await;
        st.holds(&[(A, "01")]);
        st.s.store.delete_grant("alpha", "llm").unwrap();
        st.s.ensure_ws_net().await.unwrap();
        assert!(!st.sim.lets(ip(A)));
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert_eq!((st.told().now, st.told().before, st.file().contains("llm.gate")), (BTreeMap::new(), BTreeMap::new(), false));
        // the owner's own new address of the provider is another provider
        st.s.store.put_grant(&crate::model::Grant { project: "alpha".into(), capability: "llm".into(), app: "llm-external".into(), granted_at: String::new() }).unwrap();
        st.round().await;
        assert!(st.sim.lets(ip(A)));
        st.sim.names.lock().unwrap().insert("q.example".into(), ips(&[C]));
        st.s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", "http://q.example:8080").unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        st.round().await;
        st.round().await;
        assert!(st.sim.lets(ip(C)) && !st.sim.lets(ip(A)));
        assert!(st.file().contains(&format!("reverse_proxy @models http://{C}:8080 {{\n      header_up Host q.example:8080\n")), "{}", st.file());
        // a project that is gone is forgotten
        st.s.store.delete_project("alpha").unwrap();
        st.round().await;
        assert!(st.s.gates_told().is_empty());
    }

    /// Two processes of the core at once — a command beside the running one — lose nothing of what the other wrote.
    #[tokio::test]
    async fn what_is_known_is_shared_by_the_core_and_its_commands() {
        let st = Stand::new(WsNetMode::Enforce, &[A]).await;
        st.round().await;
        let cli = Stand::core(st.dir.path(), WsNetMode::Enforce, &st.sim);
        st.answers(&[B]);
        cli.ensure_ws_net().await.unwrap();
        assert!(st.sim.lets(ip(A)) && st.sim.lets(ip(B)), "a pass of a command takes nothing away from the gate");
        let version = st.sim.mode();
        st.clock(100);
        st.round().await;
        assert_eq!((st.sim.mode(), st.told().now["p.example:443"].clone()), (version, ips(&[B, A])));
    }

    /// The watch as the core starts it: the table, then the gates; and a command is taken by it while it runs.
    #[tokio::test]
    async fn the_running_core_keeps_the_order_and_takes_a_trial() {
        let st = Stand::new(WsNetMode::Report, &[A, B]).await;
        st.s.start_ws_net_watch();
        for _ in 0..1000 { if !st.gates.lock().unwrap().reads.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await }
        assert_eq!(st.reads(), vec![read(&[A, B])]);
        let cli = Stand::core(st.dir.path(), WsNetMode::Report, &st.sim);
        crate::wstrial::begin(&cli, WsNetMode::Enforce, 900).await.unwrap();
        assert_eq!(st.sim.mode(), Some(WsNetMode::Enforce));
        assert!(st.sim.lets(ip(A)) && st.sim.lets(ip(B)), "the gate goes on reaching what it was told");
        crate::wstrial::back(&cli).await.unwrap();
        assert_eq!((st.sim.mode(), st.reads()), (Some(WsNetMode::Report), vec![]), "the gates are not asked to read anything for that");
    }

    #[test]
    fn what_caddy_says_of_a_reload() {
        use crate::docker::{reloaded, Reloaded};
        assert_eq!(reloaded(0, "using config from file"), Some(Reloaded::Yes));
        assert!(matches!(reloaded(1, "Error: adapting config using caddyfile: Caddyfile:3: unrecognized directive\n"), Some(Reloaded::Refused(w)) if w.ends_with("directive")));
        assert!(matches!(reloaded(1, "Error: sending configuration to instance: caddy responded with error: HTTP 400: {\"error\":\"loading config: dial tcp\"}"), Some(Reloaded::Refused(_))));
        assert!(matches!(reloaded(1, "Error: sending configuration to instance: performing request: Post \"http://localhost:2019/load\": dial tcp 127.0.0.1:2019: connect: connection refused"), Some(Reloaded::NoAdmin(_))));
        for (code, out) in [(137, ""), (1, "Error: reading config from file: open /etc/caddy/Caddyfile: permission denied"), (126, "OCI runtime exec failed")] { assert_eq!(reloaded(code, out), None, "{out}"); }
    }

    /// A grant, a revocation, a new key: what the owner changes arrives, also at a gate of whose reload nothing is known — killed
    /// for want of memory each time, or without an answer. At once it is only asked again; the second time it is restarted.
    #[tokio::test]
    async fn a_change_of_the_owners_arrives_at_a_gate_nobody_can_tell() {
        let deaf = (1, "Error: performing request: dial tcp 127.0.0.1:2019: connect: connection refused".to_string());
        for then in [(137, String::new()), deaf] {
            let st = Stand::new(WsNetMode::Report, &[A]).await;
            st.round().await;
            st.reads();
            st.gates.lock().unwrap().answers = std::iter::once((137, String::new())).chain(std::iter::repeat_n(then.clone(), 1000)).collect();
            st.s.store.delete_grant("alpha", "git").unwrap();
            st.s.write_gate(&st.alpha(), true).await.unwrap();
            assert_eq!((st.reads().len(), st.told().unread, st.restarts()), (1, true, 0));
            for n in 1..=20 { st.clock(15 * n); st.round().await; }
            assert_eq!((st.restarts(), st.told().unread, st.file().contains("gitea")), (1, false, false), "{then:?}: five minutes later");
            // from then on nothing is owed to it: for an address it is not restarted
            st.answers(&[B]);
            for n in 30..=40 { st.clock(15 * n); st.round().await; }
            assert_eq!((st.restarts(), st.told().unread), (1, true), "{then:?}");
        }
    }

    /// The provider lives on the server itself, and the server's own /etc/hosts names it by a loopback address (Debian and Ubuntu
    /// write the host's own name to 127.0.1.1). For the gate such an address is the gate: it stands by its name, as before.
    #[tokio::test]
    async fn an_address_that_means_this_very_machine_is_none_for_a_gate() {
        for own in ["127.0.1.1", "127.0.0.1", "0.0.0.0"] {
            let st = Stand::new(WsNetMode::Report, &[own]).await;
            st.s.write_gate(&st.alpha(), true).await.unwrap();
            for n in 0..3 { st.clock(15 * n); st.round().await; }
            assert_eq!(addrs_in(&st.file()), ips(&[]), "{own}");
            assert!(st.file().contains("reverse_proxy @models https://p.example {\n"), "{own}: {}", st.file());
            // one that can be reached beside it is taken alone
            st.answers(&[own, A]);
            st.s.gateaddr.forget_looks();
            st.round().await;
            assert_eq!(addrs_in(&st.file()), ips(&[A]), "{own}");
        }
    }

    /// A name that answers with one address of a large pool, another one at every look: the gates do not read their files every
    /// minute for it. The whole pool replaced by another is news all the same, within minutes.
    #[test]
    fn a_name_that_goes_round_a_pool_does_not_keep_the_gates_reading() {
        let mut x = 88172645463325252u64;
        let mut pick = |of: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x % of };
        for pool in [100u32, 400, 1000] {
            let (mut known, mut file, mut at, mut reads, mut moved) = (BTreeMap::new(), Vec::new(), T0, Vec::new(), None);
            for look in 0..(4 * 240) {
                let now = T0 + 15 * look;
                let net = if look < 3 * 240 { 0x0A00_0000 } else { 0x0B00_0000 };
                let fresh = vec![Ipv4Addr::from(net + pick(pool as u64) as u32)];
                remember(&mut known, Some(&fresh), now);
                let next = plan(&file, at, &known, &fresh, now);
                if next != file { (file, at) = (next, now); reads.push(now); }
                if look >= 3 * 240 && moved.is_none() && file[0].octets()[0] == 11 { moved = Some(now - T0 - 3 * 3600); }
            }
            let hours: Vec<usize> = (0..3).map(|h| reads.iter().filter(|t| (T0 + h * 3600..T0 + (h + 1) * 3600).contains(*t)).count()).collect();
            assert!(hours.iter().all(|n| *n <= 20) && moved.is_some_and(|s| s <= 300), "one of {pool}: read so often in each of three hours: {hours:?}; the new pool was first after {moved:?} s");
        }
    }

    /// A gate that does not answer costs the service lock for as long as it is waited for — up to 20 seconds of every 30, while
    /// the owner's own actions stand behind it. One that has been silent for a minute is asked now and then only, and told as
    /// soon as it answers.
    #[tokio::test]
    async fn a_gate_that_stays_silent_is_not_asked_at_every_round() {
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        st.round().await;
        st.reads();
        st.answers(&[B]);
        st.gates.lock().unwrap().answers = std::iter::repeat_n((137, String::new()), 1000).collect();
        for n in 0..4 { st.clock(100 + 15 * n); st.round().await; }
        assert_eq!(st.reads().len(), 4, "for a minute at every round");
        for n in 4..44 { st.clock(100 + 15 * n); st.round().await; }
        let asked = st.reads().len();
        assert!((2..=6).contains(&asked), "asked {asked} times in the ten minutes after that");
        st.gates.lock().unwrap().answers.clear();
        let mut rounds = 0;
        while st.told().unread { rounds += 1; assert!(rounds <= 10, "{rounds}"); st.clock(800 + 15 * rounds); st.round().await; }
        // well again: at once as before
        st.answers(&[C]);
        st.clock(2000);
        st.reads();
        st.round().await;
        assert_eq!(st.reads(), vec![read(&[C, B, A])]);
    }

    /// A project the owner deletes while a round waits for its turn: nothing of it comes back, and a project made again under its
    /// name begins anew.
    #[tokio::test]
    async fn a_project_deleted_in_the_middle_of_a_round_does_not_come_back() {
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        // its gate still waits for a quiet moment, with the file of the version before
        let routes = [
            crate::gate::GateRoute { capability: "git", upstream: crate::gate::Upstream::Internal("gitea:3000".into()) },
            crate::gate::GateRoute { capability: "llm", upstream: crate::gate::Upstream::External { url: "https://p.example".into(), key: None, addrs: vec![] } },
        ];
        crate::gate::write_caddyfile(st.path().parent().unwrap(), &crate::gate::render_plain("alpha", &routes)).unwrap();
        st.gates.lock().unwrap().requests = Some(1);
        st.round().await;
        assert!(st.s.gateaddr.waits("alpha"));
        let held = st.s.lock.lock().await;
        let ((), ()) = tokio::join!(st.s.gates_follow(), async {
            // the round has read the list of projects and waits for the lock; what the deletion does with the gate
            tokio::time::sleep(Duration::from_millis(300)).await;
            for g in st.s.store.list_grants(Some("alpha")).unwrap() { st.s.store.delete_grant("alpha", &g.capability).unwrap(); }
            std::fs::remove_dir_all(st.path().parent().unwrap()).unwrap();
            st.s.gate_tell("alpha", None).unwrap();
            st.s.store.delete_project("alpha").unwrap();
            drop(held);
        });
        assert!(!st.path().parent().unwrap().exists(), "{}", st.file());
        st.round().await;
        assert!(!st.s.gateaddr.waits("alpha"));
    }

    /// A gate that takes no commands and that Docker cannot restart either: the grant or the start of the core that wanted it told
    /// goes on, as it always did, and the gate is told when it can be.
    #[tokio::test]
    async fn a_gate_that_cannot_be_restarted_does_not_fail_what_the_owner_does() {
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        st.round().await;
        st.s.store.delete_grant("alpha", "git").unwrap();
        let deaf = (1, "Error: performing request: dial tcp 127.0.0.1:2019: connect: connection refused".to_string());
        { let mut g = st.gates.lock().unwrap(); g.stuck = true; g.answers = std::iter::repeat_n(deaf, 1000).collect(); }
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        st.clock(15);
        st.round().await;
        assert_eq!((st.restarts(), st.told().unread), (0, true));
        st.gates.lock().unwrap().stuck = false;
        st.clock(30);
        st.round().await;
        assert_eq!((st.restarts(), st.told().unread), (1, false));
    }

    /// What a command has printed may end a moment before Docker has written down how it ended (`Running`, no exit code). That is no
    /// success: a gate that has refused the file would be taken for one that reads it, and never asked again.
    #[tokio::test]
    async fn a_reload_docker_has_not_judged_yet_is_not_taken_for_a_success() {
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        { let mut g = st.gates.lock().unwrap(); g.early = 3; g.answers = [(1, "Error: adapting config using caddyfile: Caddyfile:12: unrecognized subdirective".to_string())].into(); }
        st.round().await;
        assert_eq!((st.reads().len(), addrs_in(&st.file())), (2, ips(&[])), "refused, and the file with the names after it");
        // one that never says it: not known, asked again
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        st.gates.lock().unwrap().early = usize::MAX;
        st.round().await;
        assert!(st.told().unread);
    }

    /// Caddy takes neither file of a change of the owner's, so the one before goes back — and the change is offered again, as new
    /// addresses are: it arrives when Caddy takes it, and one that is refused for good is not offered at every round.
    #[tokio::test]
    async fn a_change_of_the_owners_that_caddy_has_refused_is_offered_again() {
        let st = Stand::new(WsNetMode::Report, &[A]).await;
        st.round().await;
        st.reads();
        let no = (1, "Error: sending configuration to instance: caddy responded with error: HTTP 400: {\"error\":\"loading config\"}".to_string());
        st.gates.lock().unwrap().answers = std::iter::repeat_n(no.clone(), 4).collect();
        st.s.store.delete_grant("alpha", "git").unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert!(st.file().contains("gitea") && !st.told().unread, "the file Caddy runs with is back in its place");
        for n in 1..=2 { st.clock(15 * n); st.round().await; }
        assert_eq!((st.file().contains("gitea"), st.told().unread, st.restarts(), st.events().len()), (false, false, 0, 1));
        // …for good
        st.reads();
        st.gates.lock().unwrap().answers = std::iter::repeat_n(no, 1000).collect();
        st.s.store.put_grant(&crate::model::Grant { project: "alpha".into(), capability: "git".into(), app: "gitea".into(), granted_at: String::new() }).unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        for n in 3..=43 { st.clock(15 * n); st.round().await; }
        let offered = st.reads().len();
        assert!((6..=20).contains(&offered) && !st.file().contains("gitea"), "offered {offered} times in ten minutes");
        // the owner takes it back: the file is what Caddy runs with, nothing is owed, and new addresses are told at once again
        st.s.store.delete_grant("alpha", "git").unwrap();
        st.s.write_gate(&st.alpha(), true).await.unwrap();
        assert!(!st.s.gateaddr.owes("alpha"));
        st.gates.lock().unwrap().answers.clear();
        st.answers(&[B]);
        st.reads();
        for n in 44..=45 { st.clock(15 * n); st.round().await; }
        assert_eq!(st.reads(), vec![read(&[B, A])]);
    }
}
