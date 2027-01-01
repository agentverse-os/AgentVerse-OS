//! The panel guard: the control panel is served only while there is evidence that it is closed to the workspace networks.
//!
//! The panel — Desktop with the core's API on 443, "Agents" on its own port — asks for no password: what keeps a workspace
//! (code with root inside an Incus container on `net-<project>`) away from it is the host firewall (`perimeter.rs`,
//! `firewall_*`) and nothing else. On a live server two things were wrong with that: a firewall pass that could not put
//! the rules in place (no `DOCKER-USER` chain yet, an iptables error) was silent and left the panel open; and nothing tied
//! the order at start — the edge got the panel from one task and the rules came from another, 1.1 s earlier on the last
//! boot by timing alone. Nothing ever looked at the *effect* of the rules, only at our rule lines.
//!
//! * `ensure_firewall` records what its last pass established (`perimeter::FwState`).
//! * The core owns a network made exactly as a project's: the Incus bridge `net-_canary` of the pseudo-project `_canary`,
//!   subnet `<base>.255.0/24` (index 255 is never given to a project and `_` is not allowed in a project's name). The
//!   namespace `cloudos-canary` sits on it through a veth pair whose host end is a port of that bridge, as a workspace's
//!   is. So Incus's own rules for its bridges, the perimeter's `-i net-+` jumps and the workspace network table
//!   (`wsnet.rs`, which is told about it) all judge it as they judge a project that holds no grants.
//! * From there it tries to open the panel (`probe`). Evidence targets: every control port on the bridge address and on
//!   those IPv4 addresses of the edge host name that are this host's own — each counts only while the same address:port
//!   accepts a connect from the core's own namespace (at boot the edge may not be up). Detection-only targets: the edge
//!   container's addresses on its Docker networks and the core's listeners on the Docker bridge for an old edge — they
//!   can show the panel open, never closed. The connect is made by the core's own binary inside the namespace
//!   (`cloudd probe-tcp`).
//! * `verdict`: anything connected — Open; no evidence target live, or a connect to one that did not run at all —
//!   Unknown; otherwise Closed when the link to the host was proven alive in this pass (the bridge address answered ARP,
//!   the ping went through, or a connect was refused), Unknown when it was not. A timeout from a live link is no opening:
//!   the workspace network table answers a refused port with an ICMP error the kernel rate-limits.
//! * An Open verdict is recorded and acted on at once: under `enforce` the panel closes through the edge's admin API alone
//!   (`EdgeCaddy::close_control_plane` — neither Docker nor Incus can hold it up), and only then are the rules put in
//!   place again and the probe repeated; a Closed second pass opens the panel again. A short 503 when the rules were
//!   merely displaced is the price.
//! * Once a minute with the firewall watch, every 3 s during the first two minutes until the rules and the probe agree
//!   (Docker may make `DOCKER-USER` late at boot). Each iteration is supervised (`perimeter_watch_step`); every wait in it
//!   is bounded (the relation of the bounds: `REAL_ITERATION_WAIT`), and evidence older than five minutes counts as
//!   none. Under `enforce` the first edge load of a process waits for a firewall pass and a probe of its own.
//! * What the owner is told follows what opened — for each kind that did: a published port (something above our rules
//!   lets workspaces through), the edge container's own address (nothing drops direct connections to containers here), or
//!   the core's listener on the Docker bridge for an old edge (`cloudd edge-migrate`). That last one no change in the edge
//!   closes: the guard closes the panel and says to migrate, but until that is done a workspace still reaches the core
//!   there.
//! * `panel_closed_reason` decides; while it gives a reason the edge answers every control-plane route with 503 and a text
//!   for the owner (`closed_text`), and the watch reloads the edge whenever the live configuration is not what the
//!   decision wants — in every mode, so a 503 left by an earlier process goes too.
//!
//! Modes (`CLOUDD_PANEL_GUARD`): `enforce` — as above; `report` — the same probe, records, events and findings, but the
//! panel is never closed; `off` — no probe and no records, the probe's network is taken away once. Unset or an unknown
//! word: `report`; a new installation gets `enforce` from the installer.
//!
//! Not covered: IPv6 (the project bridges have none), the LAN and the tailnet. The probe shows what a workspace with an
//! address of its own subnet meets; a rule that singles out one project's bridge or address is not seen.

use crate::config::PanelGuard;
use crate::perimeter::FwState;
use crate::service::Service;
use crate::wsnet::BoxFut;
use anyhow::{bail, Context, Result};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The probe's network namespace.
pub const NETNS: &str = "cloudos-canary";
/// The pseudo-project the probe's network belongs to. A project's name is `[a-z0-9-]` (`service::validate_name`).
pub const CANARY: &str = "_canary";
/// The probe's Incus bridge: a project's is `net-<project>` (`ProjectState::incus_network`).
pub const BRIDGE: &str = "net-_canary";
/// The host end of the veth pair — a port of `BRIDGE`, as a workspace's is — and the end inside the namespace.
pub const PORT_END: &str = "canary-port";
pub const INSIDE_END: &str = "eth0";
/// The probe's subnet is `<base>.255.0/24`: projects get 1..=254 (`Store::next_subnet_index`).
pub const SUBNET_INDEX: u16 = 255;
/// The inside end's address in it: outside the bridge's DHCP range (`.2`–`.239`, as a project's).
pub const INSIDE_HOST: u16 = 250;
/// The longest a connect from the probe's network waits for an answer.
pub const CONNECT_WAIT: Duration = Duration::from_secs(2);
/// The longest the liveness connect from the core's own namespace waits.
pub const LIVE_WAIT: Duration = Duration::from_secs(1);
/// The cadence: with the firewall watch, and every 3 s during the first two minutes until the start has settled.
pub const SLOW: Duration = Duration::from_secs(60);
pub const FAST: Duration = Duration::from_secs(3);
pub const FAST_FOR: Duration = Duration::from_secs(120);
/// A Closed verdict or an Ok firewall state older than this is no evidence: the watch has not run since.
pub const STALE_AFTER: Duration = Duration::from_secs(300);
/// The bounds of the waits on other programs, as on a server (`REAL_*`); the tests run with shorter ones (`bound`).
/// Incus: the probe's network, the previews of an edge load. The edge's admin API: a read, the fast close. Docker: the
/// network list of a firewall pass, an inspect of the edge. A lock: on the probe's network (the file, another process),
/// on the probe in this process. A whole firewall pass, its lock included. A whole probe pass (the file lock, Incus, the
/// edge's addresses and the probe itself). The guard's edge load. One iteration of the watch.
///
/// The relation they keep (`one_iteration_fits_its_bound` pins it on these values): every path of an iteration fits its
/// bound with room — closing (a firewall pass, the wait for the probe's lock, a probe pass, the fast close: the panel is
/// closed by then), confirming (the rules again, a second probe pass, the admin read, another fast close, the full
/// reload) and reopening (a firewall pass, the lock, a probe pass, the admin read, the full reload).
pub const REAL_INCUS_WAIT: Duration = Duration::from_secs(10);
pub const REAL_ADMIN_WAIT: Duration = Duration::from_secs(5);
pub const REAL_DOCKER_WAIT: Duration = Duration::from_secs(10);
pub const REAL_LOCK_WAIT: Duration = Duration::from_secs(10);
pub const REAL_FIREWALL_WAIT: Duration = Duration::from_secs(30);
pub const REAL_PROBE_WAIT: Duration = Duration::from_secs(40);
pub const REAL_RELOAD_WAIT: Duration = Duration::from_secs(60);
pub const REAL_ITERATION_WAIT: Duration = Duration::from_secs(300);
const fn bound(real: Duration, test: Duration) -> Duration { if cfg!(test) { test } else { real } }
pub const INCUS_WAIT: Duration = bound(REAL_INCUS_WAIT, Duration::from_millis(300));
pub const ADMIN_WAIT: Duration = bound(REAL_ADMIN_WAIT, Duration::from_millis(500));
pub const DOCKER_WAIT: Duration = bound(REAL_DOCKER_WAIT, Duration::from_millis(300));
pub const LOCK_WAIT: Duration = bound(REAL_LOCK_WAIT, Duration::from_millis(300));
pub const FIREWALL_WAIT: Duration = bound(REAL_FIREWALL_WAIT, Duration::from_secs(1));
pub const PROBE_WAIT: Duration = bound(REAL_PROBE_WAIT, Duration::from_millis(1500));
pub const RELOAD_WAIT: Duration = bound(REAL_RELOAD_WAIT, Duration::from_secs(1));
pub const ITERATION_WAIT: Duration = bound(REAL_ITERATION_WAIT, Duration::from_secs(10));

/// The longest an iteration can take on each of its paths, with these bounds (`one_iteration_fits_its_bound`):
/// (closing, closing and confirming, reopening).
pub fn iteration_paths(firewall: Duration, lock: Duration, probe: Duration, admin: Duration, reload: Duration) -> (Duration, Duration, Duration) {
    let closing = firewall + lock + probe + admin;
    let confirming = closing + firewall + probe + admin + admin + reload;
    let reopening = firewall + lock + probe + admin + reload;
    (closing, confirming, reopening)
}
/// Detection-only: at most this many of the edge container's addresses (it is attached to every app network).
const DETECT_ADDRS: usize = 4;
/// What the core saw last, for a process that has made no pass of its own (`cloudd exposure` from the shell).
const KV_LAST: &str = "panel_guard.last";
/// The lock on the probe's network, in the core's state directory.
const LOCK_FILE: &str = "panel-guard.lock";

/// The probe's subnet, the bridge address and the inside end's: `10.77.255.0/24`, `10.77.255.1`, `10.77.255.250`.
pub fn canary_net(base: &str) -> (String, String, String) {
    (format!("{base}.{SUBNET_INDEX}.0/24"), format!("{base}.{SUBNET_INDEX}.1"), format!("{base}.{SUBNET_INDEX}.{INSIDE_HOST}"))
}
/// The bridge's DHCP range, as a project's.
pub fn canary_dhcp(base: &str) -> String { format!("{base}.{SUBNET_INDEX}.2-{base}.{SUBNET_INDEX}.239") }

// ---------------------------------------------------------------------------------------------------------------------
// Answers and the verdict

/// What one TCP connect met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Connected,
    /// A TCP reset, or an ICMP port-unreachable — refused by a rule or by nobody listening.
    Refused,
    /// ICMP host or network unreachable — also what a connect reports for "administratively prohibited".
    Unreachable,
    Timeout,
    Error(String),
}

impl Answer {
    /// The one word `cloudd probe-tcp` prints.
    pub fn word(&self) -> String {
        match self {
            Self::Connected => "connected".into(),
            Self::Refused => "refused".into(),
            Self::Unreachable => "unreachable".into(),
            Self::Timeout => "timeout".into(),
            Self::Error(e) => format!("error {}", e.split_whitespace().collect::<Vec<_>>().join(" ")),
        }
    }
    /// The first line of what `cloudd probe-tcp` printed.
    pub fn parse(out: &str) -> Self {
        let line = out.lines().next().unwrap_or_default().trim();
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "connected" => Self::Connected,
            "refused" => Self::Refused,
            "unreachable" => Self::Unreachable,
            "timeout" => Self::Timeout,
            "error" => Self::Error(rest.trim().to_string()),
            _ => Self::Error(t!("the answer of the check is not understood: {:?}", line.chars().take(200).collect::<String>())),
        }
    }
    pub fn text(&self) -> String {
        match self {
            Self::Connected => t!("connected").into(),
            Self::Refused => t!("refused").into(),
            Self::Unreachable => t!("unreachable (ICMP)").into(),
            Self::Timeout => t!("no answer in {} s", CONNECT_WAIT.as_secs()),
            Self::Error(e) => t!("error: {e}"),
        }
    }
}

/// The ping from the probe's namespace to the bridge address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Passed,
    Failed,
    /// No `ping` on the host.
    Missing,
}

impl Control {
    pub fn as_str(self) -> &'static str { match self { Self::Passed => "passed", Self::Failed => "failed", Self::Missing => "missing" } }
    pub fn text(self) -> &'static str {
        match self { Self::Passed => t!("ping went through"), Self::Failed => t!("ping did not go through"), Self::Missing => t!("there is no ping (command not found)") }
    }
}

/// What a connect that went through reached — it decides what the owner is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// A published port of the host: the bridge address or one of the edge name's own addresses.
    PublishedPort,
    /// The edge container's own address on a Docker network.
    EdgeContainer,
    /// The core's listener on the Docker bridge for an edge container without the socket directory.
    BridgeListener,
}

impl Opened {
    pub fn as_str(self) -> &'static str { match self { Self::PublishedPort => "published", Self::EdgeContainer => "edge", Self::BridgeListener => "bridge" } }
    fn parse(v: &str) -> Option<Self> { match v { "published" => Some(Self::PublishedPort), "edge" => Some(Self::EdgeContainer), "bridge" => Some(Self::BridgeListener), _ => None } }
}

/// What a target is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The bridge address or one of the edge name's own addresses: counts while `live` — the same address:port accepted
    /// a connect from the core's own namespace both before and after the probes of this pass.
    Evidence { live: bool },
    /// The edge container's own addresses, the core's listeners on the Docker bridge: can only show the panel open.
    Detect(Opened),
}

/// One connect from the probe's network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// `address:port`
    pub to: String,
    pub port: u16,
    pub answer: Answer,
    pub target: Target,
}

impl Reply {
    pub fn evidence(addr: &str, port: u16, answer: Answer, live: bool) -> Self { Reply { to: format!("{addr}:{port}"), port, answer, target: Target::Evidence { live } } }
    pub fn detect(addr: &str, port: u16, answer: Answer, kind: Opened) -> Self { Reply { to: format!("{addr}:{port}"), port, answer, target: Target::Detect(kind) } }
    /// What a connect to this target reached.
    pub fn opened(&self) -> Opened { match self.target { Target::Evidence { .. } => Opened::PublishedPort, Target::Detect(k) => k } }
    /// An evidence target whose port was live.
    pub fn counts(&self) -> bool { self.target == Target::Evidence { live: true } }
}

fn port_list(ports: &[u16]) -> String { ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ") }

/// The verdict of one pass: `answers` for every connect, `arp` — the bridge address answered ARP inside the namespace in
/// this pass, `control` — the ping.
/// * any connect went through — Open, whatever else; it carries every kind of target reached (a published port, the
///   edge container, the core's bridge listener), each with its own advice;
/// * no evidence target was live (nobody listens: the edge is still starting, or being recreated) — Unknown: a refusal
///   then proves nothing;
/// * a connect to a live evidence target that did not run at all (`Error`: `probe-tcp` could not start, or was cut) —
///   Unknown: it is no answer from the host;
/// * the link to the host proven alive in this pass — the ARP answer (ARP is not filtered by iptables or nftables here,
///   so it holds behind an owner's own DROP firewall too), the ping, or any refused connect — Closed: nothing got in over
///   a live link. A timeout is not an opening; under the workspace network table the refusal is an ICMP error the kernel
///   rate-limits, and counting a timeout as "cannot tell" made the verdict flap;
/// * otherwise — Unknown: the link is not proven.
pub fn verdict(answers: &[Reply], arp: bool, control: Control) -> Verdict {
    let open: Vec<&Reply> = answers.iter().filter(|r| r.answer == Answer::Connected).collect();
    if !open.is_empty() {
        let kinds: Vec<Opened> = [Opened::PublishedPort, Opened::EdgeContainer, Opened::BridgeListener].into_iter().filter(|k| open.iter().any(|r| r.opened() == *k)).collect();
        return Verdict::Open(open.iter().map(|r| r.to.as_str()).collect::<Vec<_>>().join(", "), kinds);
    }
    if answers.is_empty() { return Verdict::Unknown(t!("there is nothing to check: no port is set").into()) }
    if !answers.iter().any(Reply::counts) {
        let mut ports: Vec<u16> = answers.iter().filter(|r| matches!(r.target, Target::Evidence { .. })).map(|r| r.port).collect();
        ports.sort();
        ports.dedup();
        return Verdict::Unknown(t!("the panel does not listen on its ports now ({}) — there is nothing to check", port_list(&ports)));
    }
    let failed: Vec<String> = answers.iter().filter(|r| r.counts() && matches!(r.answer, Answer::Error(_))).map(|r| format!("{} — {}", r.to, r.answer.text())).collect();
    if !failed.is_empty() { return Verdict::Unknown(t!("the check did not work: {}", failed.join(", "))) }
    if arp || control == Control::Passed || answers.iter().any(|r| r.answer == Answer::Refused) { return Verdict::Closed }
    let seen: Vec<String> = answers.iter().filter(|r| r.counts()).map(|r| format!("{} — {}", r.to, r.answer.text())).collect();
    Verdict::Unknown(t!("the link of the check's network to the server is not confirmed: the bridge address did not answer ARP, {}, no connection was refused ({})", control.text(), seen.join(", ")))
}

/// What a probe pass says about the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// It opens: which address:port did, and every kind of target that did, in that order.
    Open(String, Vec<Opened>),
    Closed,
    /// The answers do not tell, and why.
    Unknown(String),
}

impl Verdict {
    pub fn kind(&self) -> &'static str { match self { Self::Open(..) => "open", Self::Closed => "closed", Self::Unknown(_) => "unknown" } }
    pub fn detail(&self) -> Option<&str> { match self { Self::Open(d, _) | Self::Unknown(d) => Some(d), Self::Closed => None } }
    pub fn text(&self) -> String {
        match self {
            Self::Open(at, _) => t!("the panel opens from the network of a workspace ({at})"),
            Self::Closed => t!("the panel is closed to the network of a workspace").into(),
            Self::Unknown(why) => t!("the check cannot tell whether the panel is closed: {why}"),
        }
    }
}

/// One probe pass: every answer, whether the bridge address answered ARP, the ping and the verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub answers: Vec<Reply>,
    pub arp: bool,
    pub control: Control,
    pub verdict: Verdict,
}

impl Probe {
    /// A pass that never got to probe.
    pub fn unknown(why: String) -> Self { Probe { answers: vec![], arp: false, control: Control::Failed, verdict: Verdict::Unknown(why) } }
    /// The evidence targets that were live.
    pub fn listening(&self) -> Vec<String> { self.answers.iter().filter(|r| r.counts()).map(|r| r.to.clone()).collect() }
    /// For the shell: one line per connect, the link, the verdict (`verdict: <open|closed|unknown> — …`).
    pub fn lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self.answers.iter().map(|r| {
            let note = match r.target { Target::Evidence { live: true } => "", Target::Evidence { live: false } => t!(" (nothing listens on the port now — it does not count)"), Target::Detect(_) => t!(" (for detection only)") };
            format!("  {}: {}{note}", r.to, r.answer.text())
        }).collect();
        if !self.answers.is_empty() { v.push(t!("  link: ARP from the bridge address — {}; {}", if self.arp { t!("answered") } else { t!("no") }, self.control.text())); }
        v.push(t!("verdict: {} — {}", self.verdict.kind(), self.verdict.text()));
        v
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The decision

/// Why the core keeps the panel closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    /// What stands behind it — one cause for each kind of target that opened, else one.
    pub causes: Vec<Cause>,
    /// What was found, in a few words for the owner.
    pub reason: String,
}

/// What stands behind a closed panel — it decides what the owner is told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The probe got in although our rules are in place: something above them lets it through.
    Reachable,
    /// `CLOUDD_FIREWALL=off`: the core puts no rules in place, and the probe did not find the panel closed.
    FirewallOff,
    /// Our rules are not confirmed in place, and the probe got in or found no evidence.
    Unconfirmed,
    /// The probe reached the edge container's own address: nothing drops a direct connection from a project bridge to a
    /// container on this host.
    EdgeDirect,
    /// The probe reached the core's listener on the Docker bridge, there for an edge container made before the sockets.
    OldEdge,
}

/// What stands behind an Open verdict, for each kind of target it reached.
pub fn open_causes(opened: &[Opened], firewall: Option<&FwState>) -> Vec<Cause> { opened.iter().map(|k| open_cause(*k, firewall)).collect() }

/// What stands behind a connect to a kind of target. A published port: with our rules in place something above them lets
/// the probe through; with the firewall switched off nothing of ours is there; without the rules they are the fix.
pub fn open_cause(opened: Opened, firewall: Option<&FwState>) -> Cause {
    match (opened, firewall) {
        (Opened::EdgeContainer, _) => Cause::EdgeDirect,
        (Opened::BridgeListener, _) => Cause::OldEdge,
        (Opened::PublishedPort, Some(FwState::Ok)) => Cause::Reachable,
        (Opened::PublishedPort, Some(FwState::Off)) => Cause::FirewallOff,
        (Opened::PublishedPort, _) => Cause::Unconfirmed,
    }
}

/// A piece of evidence, when it was taken (for the owner) and how long ago.
#[derive(Debug)]
pub struct Aged<'a, T> {
    pub value: &'a T,
    pub at: &'a str,
    pub age: Duration,
}
impl<T> Clone for Aged<'_, T> { fn clone(&self) -> Self { *self } }
impl<T> Copy for Aged<'_, T> {}

/// Why the core keeps the panel closed now, or None — it is served. Under `off` and `report` it is always served. Under
/// `enforce` only with evidence: the probe was refused, or — when the probe cannot tell or has not run yet — at least our
/// rules are confirmed in place. An Open probe closes it whatever the rules say. A Closed verdict or an Ok state older than
/// `STALE_AFTER` is no evidence: the watch has not looked since.
pub fn panel_closed_reason(mode: PanelGuard, firewall: Option<Aged<FwState>>, probe: Option<Aged<Verdict>>) -> Option<Closed> {
    if mode != PanelGuard::Enforce { return None }
    let fresh = |age: Duration| age <= STALE_AFTER;
    let fw_off = firewall.is_some_and(|f| *f.value == FwState::Off);
    match probe {
        Some(Aged { value: Verdict::Open(at, opened), .. }) => Some(Closed { causes: open_causes(opened, firewall.map(|f| f.value)), reason: t!("the check from the network of a workspace connected to the panel ({at})") }),
        Some(p) if *p.value == Verdict::Closed && fresh(p.age) => None,
        _ if firewall.is_some_and(|f| *f.value == FwState::Ok && fresh(f.age)) => None,
        _ => {
            let fw = match firewall {
                None => t!("the firewall rules have not been put in place yet").to_string(),
                Some(f) if *f.value == FwState::Ok => t!("the firewall rules have not been checked since {}", f.at),
                Some(f) => f.value.text(),
            };
            let probe = match probe {
                None => t!("there has been no check from the network of a workspace yet").to_string(),
                Some(p) if !fresh(p.age) => t!("there has been no check from the network of a workspace since {}", p.at),
                Some(p) => t!("the check from the network of a workspace gave no answer: {}", p.value.detail().unwrap_or_default()),
            };
            Some(Closed { causes: vec![if fw_off { Cause::FirewallOff } else { Cause::Unconfirmed }], reason: format!("{fw}; {probe}") })
        }
    }
}

/// What the owner can do on the server, by what stands behind it.
pub fn advice(cause: Cause) -> &'static str {
    match cause {
        Cause::Reachable => t!("The core's rules are in place, but something above them lets connections from the networks of workspaces through. sudo cloudd firewall shows the answers of the check; sudo iptables -S FORWARD and sudo iptables -S DOCKER-USER show what stands above the core's jumps (marked cloudos-perimeter). Once the rule that lets them through is removed, the panel usually opens by itself within a minute."),
        Cause::FirewallOff => t!("/etc/cloudos/cloudd.env sets CLOUDD_FIREWALL=off, so the core does not put in place the rules that close the panel. Close it to the networks of workspaces with rules of your own, or remove this line and run sudo systemctl restart cloudd."),
        Cause::Unconfirmed => t!("Run sudo cloudd firewall — the core puts the rules in place anew, checks the panel from the network of a workspace and shows what is in the way. Once there is confirmation, the panel usually opens by itself within a minute."),
        Cause::EdgeDirect => t!("The edge container itself opens from the network of a workspace, by its address in the Docker network: nothing on this server drops such direct connections — Docker is older than version 28, and the workspace network (CLOUDD_WS_NET) is not in the enforce mode. Update Docker, or set CLOUDD_WS_NET=enforce in /etc/cloudos/cloudd.env and run sudo systemctl restart cloudd."),
        Cause::OldEdge => t!("The core listens on the Docker bridge for an edge container made before the move to sockets, and it can be reached from the network of a workspace. Run sudo cloudd edge-migrate — edge moves to sockets, and the core stops listening on the bridge."),
    }
}

/// How to open the panel while only watching.
pub const REPORT_ADVICE: crate::i18n::Text = text!("To open the panel and keep only the observation: in /etc/cloudos/cloudd.env replace the line CLOUDD_PANEL_GUARD=enforce with CLOUDD_PANEL_GUARD=report (if there is no such line, add it) and run sudo systemctl restart cloudd.");

/// The advice for each cause, one after another.
pub fn advice_all(causes: &[Cause]) -> String { causes.iter().map(|c| advice(*c)).collect::<Vec<_>>().join(" ") }

/// What the owner reads on every control-plane route while the core keeps the panel closed.
pub fn closed_text(c: &Closed) -> String {
    let todo: String = c.causes.iter().map(|k| format!("- {}\n", advice(*k))).collect();
    t!("AgentVerse OS: the core has closed the control panel — there is no confirmation that it is closed to the networks of workspaces.\nReason: {}.\n\nWhat to do on the server (over SSH):\n{todo}- {REPORT_ADVICE}\n", c.reason)
}

/// How long the watch sleeps after a pass: every 3 s during the first two minutes for as long as the rules are not in place
/// or the probe is not Closed, a minute otherwise (and always under `off`).
pub fn next_pass(mode: PanelGuard, since_start: Duration, firewall: Option<&FwState>, probe: Option<&Verdict>) -> Duration {
    let settled = firewall == Some(&FwState::Ok) && probe == Some(&Verdict::Closed);
    if mode != PanelGuard::Off && since_start < FAST_FOR && !settled { FAST } else { SLOW }
}

// ---------------------------------------------------------------------------------------------------------------------
// The host: `ip`, the name lookup, the liveness connect

/// What a command printed and whether it succeeded (`ip` here, `iptables` in `perimeter.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IpOut {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// What the probe asks of the host: the real one, or a stand-in in the tests.
pub trait ProbeHost: Send + Sync {
    /// `ip <args>`, waited for at most `wait`.
    fn ip(&self, args: Vec<String>, wait: Duration) -> BoxFut<'_, Result<IpOut>>;
    /// The IPv4 addresses a name resolves to in the core's own namespace that are this host's own and not loopback, in
    /// order, each once; empty — none or no answer. Another address (a public one behind a 1:1 NAT) is not where the
    /// host's published ports are, and a probe to it would only time out; a workspace never reaches the host's loopback.
    fn lookup(&self, host: String) -> BoxFut<'_, Vec<Ipv4Addr>>;
    /// Does `addr:port` accept a TCP connect from the core's own namespace (within `LIVE_WAIT`)? A local address goes
    /// through Docker's OUTPUT rule to a published port, with or without the userland proxy (127.0.0.1 would not).
    fn listening(&self, addr: String, port: u16) -> BoxFut<'_, bool>;
}

/// The addresses of `found` that are among `own` and are not loopback, in order, each once (`ProbeHost::lookup`).
pub fn own_addresses(found: &[Ipv4Addr], own: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = Vec::new();
    for a in found { if own.contains(a) && !a.is_loopback() && !v.contains(a) { v.push(*a) } }
    v
}

/// The machine the core runs on. The tests of this crate never run `ip` on it.
pub struct RealProbeHost;

impl ProbeHost for RealProbeHost {
    fn ip(&self, args: Vec<String>, wait: Duration) -> BoxFut<'_, Result<IpOut>> {
        Box::pin(async move {
            if cfg!(test) { bail!("ip is not run from tests") }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let o = crate::setup::run("ip", &refs, wait).await?;
            Ok(IpOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into_owned(), stderr: String::from_utf8_lossy(&o.stderr).into_owned() })
        })
    }

    fn lookup(&self, host: String) -> BoxFut<'_, Vec<Ipv4Addr>> {
        Box::pin(async move {
            if cfg!(test) { return vec![] }
            let Ok(Ok(found)) = tokio::time::timeout(CONNECT_WAIT, tokio::net::lookup_host((host.as_str(), 0))).await else { return vec![] };
            let found: Vec<Ipv4Addr> = found.filter_map(|a| match a.ip() { IpAddr::V4(a) => Some(a), IpAddr::V6(_) => None }).collect();
            // the interfaces' own addresses (getifaddrs), as the workspace network reads them
            use crate::wsnet::Host as _;
            own_addresses(&found, &crate::wsnet::RealHost.addrs())
        })
    }

    fn listening(&self, addr: String, port: u16) -> BoxFut<'_, bool> {
        Box::pin(async move { matches!(tokio::time::timeout(LIVE_WAIT, tokio::net::TcpStream::connect((addr.as_str(), port))).await, Ok(Ok(_))) })
    }
}

fn args(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

async fn ip_ok(h: &dyn ProbeHost, a: Vec<String>) -> Result<IpOut> {
    let o = h.ip(a.clone(), Duration::from_secs(10)).await?;
    // a namespace, a pair or a bridge another process has just made is as good as one made here
    let made = a.iter().any(|x| x == "add") && o.stderr.contains("File exists");
    if !o.ok && !made { bail!("ip {}: {}", a.join(" "), o.stderr.trim()) }
    Ok(o)
}

/// Is there the namespace, the bridge port, the inside end?
async fn link_facts(h: &dyn ProbeHost) -> Result<(bool, bool, bool)> {
    let list = ip_ok(h, args(&["netns", "list"])).await?;
    let ns = list.stdout.lines().any(|l| l.split_whitespace().next() == Some(NETNS));
    let port = h.ip(args(&["link", "show", "dev", PORT_END]), Duration::from_secs(10)).await?.ok;
    let inside = ns && h.ip(args(&["-n", NETNS, "link", "show", "dev", INSIDE_END]), Duration::from_secs(10)).await?.ok;
    Ok((ns, port, inside))
}

/// Put the namespace on the probe's bridge, or repair it: idempotent `ip` commands. The bridge itself is Incus's (made by
/// the caller); `plain_bridge` makes a plain Linux bridge of that name instead — for the lab only, where there is no
/// Incus. A bridge port whose inside end is gone (the namespace was deleted while something held it, or the end was
/// moved) is deleted and the pair made again; the port's bridge and state, the inside address and the default route are
/// set every time.
pub async fn ensure_link(h: &dyn ProbeHost, base: &str, plain_bridge: bool) -> Result<()> {
    let (_, gw, inside_ip) = canary_net(base);
    if plain_bridge {
        if !h.ip(args(&["link", "show", "dev", BRIDGE]), Duration::from_secs(10)).await?.ok { ip_ok(h, args(&["link", "add", BRIDGE, "type", "bridge"])).await?; }
        ip_ok(h, args(&["addr", "replace", &format!("{gw}/24"), "dev", BRIDGE])).await?;
        ip_ok(h, args(&["link", "set", "dev", BRIDGE, "up"])).await?;
    }
    let (ns, port, inside) = link_facts(h).await?;
    let mut todo: Vec<Vec<String>> = Vec::new();
    if !ns { todo.push(args(&["netns", "add", NETNS])); }
    if !(port && inside) {
        // deleting one end of a veth pair deletes the other
        if port { todo.push(args(&["link", "del", "dev", PORT_END])); } else if inside { todo.push(args(&["-n", NETNS, "link", "del", "dev", INSIDE_END])); }
        todo.push(args(&["link", "add", PORT_END, "type", "veth", "peer", "name", INSIDE_END, "netns", NETNS]));
    }
    todo.push(args(&["link", "set", "dev", PORT_END, "master", BRIDGE]));
    todo.push(args(&["link", "set", "dev", PORT_END, "up"]));
    todo.push(args(&["-n", NETNS, "addr", "replace", &format!("{inside_ip}/24"), "dev", INSIDE_END]));
    todo.push(args(&["-n", NETNS, "link", "set", "dev", INSIDE_END, "up"]));
    todo.push(args(&["-n", NETNS, "link", "set", "dev", "lo", "up"]));
    todo.push(args(&["-n", NETNS, "route", "replace", "default", "via", &gw]));
    for a in todo { ip_ok(h, a).await?; }
    Ok(())
}

/// Take the namespace and its pair away (`off`; the Incus bridge is the caller's). Returns what was there.
pub async fn remove_link(h: &dyn ProbeHost) -> Result<Vec<&'static str>> {
    let (ns, port, _) = link_facts(h).await?;
    let mut done = Vec::new();
    if port { ip_ok(h, args(&["link", "del", "dev", PORT_END])).await?; done.push(PORT_END); }
    if ns { ip_ok(h, args(&["netns", "del", NETNS])).await?; done.push(NETNS); }
    Ok(done)
}

/// An exclusive lock on the probe's network (`flock` on `path`), waited for `wait` at most: the core's pass and a
/// `cloudd firewall` from the shell make the same link, and the loser of `ip netns add` used to report Unknown.
pub async fn link_lock(path: &Path, wait: Duration) -> Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).with_context(|| said!("the lock of the check's network {}", path.display()))?;
    let deadline = Instant::now() + wait;
    loop {
        // SAFETY: flock on a descriptor this function owns; the lock goes with the file
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 { return Ok(f) }
        if Instant::now() >= deadline { bail!(said!("the check's network has been busy with another process (the core or cloudd firewall) for more than {} s", wait.as_secs_f32())) }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn answer_of(r: Result<IpOut>) -> Answer {
    match r {
        Err(e) => Answer::Error(format!("{e:#}")),
        Ok(o) if o.stdout.trim().is_empty() => Answer::Error(t!("the check did not start: {}", o.stderr.trim().chars().take(300).collect::<String>())),
        Ok(o) => Answer::parse(&o.stdout),
    }
}

fn control_of(r: Result<IpOut>) -> Control {
    match r {
        Ok(o) if o.ok => Control::Passed,
        Ok(o) if o.stderr.contains("exec of \"ping\" failed") => Control::Missing,
        _ => Control::Failed,
    }
}

/// `ip neigh show <addr> dev eth0` in the namespace: a link-layer address in a state that is not FAILED or INCOMPLETE.
pub fn neighbour_valid(out: &str) -> bool {
    out.lines().any(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        w.contains(&"lladdr") && !w.iter().any(|x| *x == "FAILED" || *x == "INCOMPLETE")
    })
}

/// What one probe pass dials.
pub struct Plan<'a> {
    /// The project base (`10.77`).
    pub base: &'a str,
    /// The control ports.
    pub ports: &'a [u16],
    /// The edge host name: its own addresses are evidence targets too.
    pub edge_host: Option<&'a str>,
    /// Detection-only targets (address, port, what they are).
    pub detect: &'a [(String, u16, Opened)],
    /// The core's binary as `/proc/<pid>/exe`: inside `ip netns exec`, `/proc/self/exe` would be `ip`, and the installed
    /// path may have been replaced by an update.
    pub exe: &'a str,
    /// The lab: a plain Linux bridge instead of the Incus one.
    pub plain_bridge: bool,
}

/// One probe pass from inside the namespace (put on the bridge or repaired first): a connect to every target, all at
/// once, `CONNECT_WAIT` each, and the ping at the same time. Every evidence target is checked from the core's own
/// namespace both before and after the connects: it counts only when it was listening the whole time — an edge that
/// stops in between would otherwise refuse the probe for the wrong reason. The neighbour entry of the bridge address is
/// flushed first and read after: an entry left by an earlier pass proves nothing about this one.
pub async fn probe(h: &dyn ProbeHost, plan: &Plan<'_>) -> Probe {
    if let Err(e) = ensure_link(h, plan.base, plan.plain_bridge).await { return Probe::unknown(t!("the check's network {NETNS} was not created: {e:#}")) }
    let (_, gw, _) = canary_net(plan.base);
    let mut addrs = vec![gw.clone()];
    if let Some(name) = plan.edge_host.filter(|n| !n.trim().is_empty()) {
        addrs.extend(h.lookup(name.trim().to_string()).await.into_iter().map(|a| a.to_string()).filter(|a| *a != gw).take(2));
    }
    let evidence: Vec<(String, u16)> = plan.ports.iter().flat_map(|p| addrs.iter().map(move |a| (a.clone(), *p))).collect();
    let detect: Vec<(String, u16, Opened)> = plan.detect.iter().filter(|(a, p, _)| !evidence.contains(&(a.clone(), *p))).cloned().collect();
    let live = || futures_util::future::join_all(evidence.iter().map(|(a, p)| h.listening(a.clone(), *p)));
    let before = live().await;
    let _ = h.ip(args(&["-n", NETNS, "neigh", "flush", "dev", INSIDE_END]), Duration::from_secs(5)).await;
    let wait_ms = CONNECT_WAIT.as_millis().to_string();
    let targets: Vec<(&String, u16)> = evidence.iter().map(|(a, p)| (a, *p)).chain(detect.iter().map(|(a, p, _)| (a, *p))).collect();
    let connects = futures_util::future::join_all(targets.iter().map(|(a, p)| {
        let cmd = args(&["netns", "exec", NETNS, plan.exe, "probe-tcp", a, &p.to_string(), &wait_ms]);
        async move { answer_of(h.ip(cmd, CONNECT_WAIT + Duration::from_secs(5)).await) }
    }));
    let ping = async { control_of(h.ip(args(&["netns", "exec", NETNS, "ping", "-c", "1", "-W", "1", &gw]), Duration::from_secs(5)).await) };
    let (got, control) = tokio::join!(connects, ping);
    let after = live().await;
    let arp = matches!(h.ip(args(&["-n", NETNS, "neigh", "show", &gw, "dev", INSIDE_END]), Duration::from_secs(5)).await, Ok(o) if o.ok && neighbour_valid(&o.stdout));
    let mut got = got.into_iter();
    let mut next = || got.next().unwrap_or(Answer::Error(t!("no answer").into()));
    let mut answers: Vec<Reply> = evidence.iter().zip(before.into_iter().zip(after)).map(|((a, p), (b, f))| Reply::evidence(a, *p, next(), b && f)).collect();
    answers.extend(detect.iter().map(|(a, p, k)| Reply::detect(a, *p, next(), *k)));
    let verdict = verdict(&answers, arp, control);
    Probe { answers, arp, control, verdict }
}

/// Run `work` as a task of its own, at most `limit`: None — it panicked or took longer (it is aborted then); both logged.
pub async fn supervised<T: Send + 'static>(work: impl std::future::Future<Output = T> + Send + 'static, limit: Duration) -> Option<T> {
    let task = tokio::spawn(work);
    let abort = task.abort_handle();
    match tokio::time::timeout(limit, task).await {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => { tracing::error!("perimeter: a pass of the watch broke off: {e}"); None }
        Err(_) => { abort.abort(); tracing::error!("perimeter: a pass of the watch did not end in {} s — cut off", limit.as_secs()); None }
    }
}

/// Whether this process runs in a user namespace of its own (`/proc/self/uid_map` is not the whole range mapped onto
/// itself): `cloudd panel-probe` makes a plain bridge the service would then meet, so it runs only in the lab's.
pub fn in_user_namespace() -> bool { std::fs::read_to_string("/proc/self/uid_map").map(|m| !initial_uid_map(&m)).unwrap_or(false) }
fn initial_uid_map(text: &str) -> bool { text.split_whitespace().collect::<Vec<_>>() == ["0", "0", "4294967295"] }

/// `cloudd probe-tcp <addr> <port> <timeout-ms>`: one connect from wherever this process runs.
pub fn probe_tcp(addr: &str, port: u16, wait_ms: u64) -> Answer {
    let Ok(ip) = addr.trim().parse::<IpAddr>() else { return Answer::Error(t!("the address {addr:?} is not understood")) };
    match std::net::TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(wait_ms.max(1))) {
        Ok(_) => Answer::Connected,
        Err(e) => answer_of_error(&e),
    }
}

/// How a failed connect is told: a reset or an ICMP port-unreachable is "refused", an ICMP host/network unreachable
/// (administratively prohibited among them) is "unreachable".
pub fn answer_of_error(e: &std::io::Error) -> Answer {
    match e.raw_os_error() {
        Some(libc::ECONNREFUSED) => Answer::Refused,
        Some(libc::EHOSTUNREACH | libc::ENETUNREACH) => Answer::Unreachable,
        Some(libc::ETIMEDOUT) => Answer::Timeout,
        _ if e.kind() == std::io::ErrorKind::ConnectionRefused => Answer::Refused,
        _ if e.kind() == std::io::ErrorKind::TimedOut => Answer::Timeout,
        _ => Answer::Error(e.to_string()),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// State

/// The guard's part of the perimeter state.
pub struct PanelState {
    host: std::sync::RwLock<Arc<dyn ProbeHost>>,
    /// One probe pass at a time in this process (another process waits on the file lock, `link_lock`).
    lock: tokio::sync::Mutex<()>,
    /// Held from the decision to the record of what the edge was loaded with: what is recorded is what the edge has.
    pub(crate) edge_lock: tokio::sync::Mutex<()>,
    inner: std::sync::Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The last probe of this process, when it ended (for the owner) and the moment (for its age).
    probe: Option<(Probe, String, Instant)>,
    /// What this process last loaded the edge with: Some(None) — the panel served, Some(Some(closed)) — closed.
    loaded: Option<Option<Closed>>,
    /// `off`: the probe's network was taken away once.
    removed: bool,
    /// What was last written to `KV_LAST` (without its time).
    kept: Option<serde_json::Value>,
    /// The guard's last edge load failed while the panel was to be closed: said once per streak.
    reload_failed: bool,
}

impl Default for PanelState {
    fn default() -> Self { Self { host: std::sync::RwLock::new(Arc::new(RealProbeHost)), lock: Default::default(), edge_lock: Default::default(), inner: Default::default() } }
}

impl PanelState {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    pub(crate) fn host(&self) -> Arc<dyn ProbeHost> { self.host.read().unwrap_or_else(|e| e.into_inner()).clone() }
    #[cfg(test)]
    pub(crate) fn set_host(&self, h: Arc<dyn ProbeHost>) { *self.host.write().unwrap_or_else(|e| e.into_inner()) = h; }
    /// The last probe of this process and when it ended (None — none yet).
    pub fn probe(&self) -> Option<(Probe, String)> { self.inner().probe.as_ref().map(|(p, at, _)| (p.clone(), at.clone())) }
    fn probe_aged(&self) -> Option<(Verdict, String, Duration)> { self.inner().probe.as_ref().map(|(p, at, t)| (p.verdict.clone(), at.clone(), t.elapsed())) }
    /// Make the last probe `by` older (the tests of stale evidence).
    #[cfg(test)]
    pub(crate) fn age_probe(&self, by: Duration) { if let Some((_, _, t)) = self.inner().probe.as_mut() { *t = t.checked_sub(by).unwrap(); } }
    /// What this process last loaded the edge with (None — it has not loaded it).
    pub fn loaded(&self) -> Option<Option<Closed>> { self.inner().loaded.clone() }
    /// Hold the in-process lock of the probe (the test of the iteration's own bound).
    #[cfg(test)]
    pub(crate) async fn hold(&self) -> tokio::sync::MutexGuard<'_, ()> { self.lock.lock().await }
}

fn fw_json(f: &FwState) -> serde_json::Value { serde_json::json!({ "state": f.as_str(), "reason": f.reason() }) }
fn fw_of(v: &serde_json::Value) -> Option<FwState> {
    match v.get("state")?.as_str()? { "ok" => Some(FwState::Ok), "off" => Some(FwState::Off), "missing" => Some(FwState::Missing(v.get("reason")?.as_str()?.to_string())), _ => None }
}
fn verdict_json(v: &Verdict) -> serde_json::Value {
    serde_json::json!({ "verdict": v.kind(), "detail": v.detail(), "opened": match v { Verdict::Open(_, k) => Some(k.iter().map(|k| k.as_str()).collect::<Vec<_>>()), _ => None } })
}
fn verdict_of(v: &serde_json::Value) -> Option<Verdict> {
    let detail = || v.get("detail").and_then(|d| d.as_str()).unwrap_or_default().to_string();
    match v.get("verdict")?.as_str()? {
        "open" => Some(Verdict::Open(detail(), v.get("opened").and_then(|k| k.as_array()).map(|a| a.iter().filter_map(|k| k.as_str().and_then(Opened::parse)).collect()).filter(|k: &Vec<Opened>| !k.is_empty()).unwrap_or(vec![Opened::PublishedPort]))),
        "closed" => Some(Verdict::Closed),
        "unknown" => Some(Verdict::Unknown(detail())),
        _ => None,
    }
}

impl Service {
    fn panel_exe() -> String { format!("/proc/{}/exe", std::process::id()) }

    /// The probe's Incus bridge, made exactly as a project's (`project_apply`): Incus's own rules for its bridges then apply
    /// to it as to a workspace's. It has to be Incus's own — Incus lists an interface it does not manage too, and one of
    /// that name made by hand (or by the lab) is judged by none of Incus's rules. A bridge Incus would not make or did not
    /// answer for is no network to probe from.
    async fn panel_bridge(&self) -> std::result::Result<(), String> {
        let base = &self.cfg.project_subnet_base;
        let (_, gw, _) = canary_net(base);
        let check = async {
            let mut net = self.incus.network(BRIDGE).await?;
            if net.is_none() {
                self.incus.ensure_network(BRIDGE, &format!("{gw}/24"), &canary_dhcp(base)).await?;
                net = self.incus.network(BRIDGE).await?;
            }
            Ok::<_, anyhow::Error>(net.is_some_and(|n| n.get("managed").and_then(|m| m.as_bool()) == Some(true)))
        };
        match tokio::time::timeout(INCUS_WAIT, check).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(said!("the server has an interface {BRIDGE}, but it is not an Incus network — the rules of Incus for bridges do not apply to it. Delete it (sudo ip link del {BRIDGE}), and the core will create the check's network in Incus").into()),
            Ok(Err(e)) => Err(said!("Incus did not create the check's network {BRIDGE}: {e:#}").into()),
            Err(_) => Err(said!("Incus did not answer in {} s — the check's network {BRIDGE} was not verified", INCUS_WAIT.as_secs_f32()).into()),
        }
    }

    /// The detection-only targets: the edge container's own addresses on its Docker networks (443 and the "Agents" port —
    /// before Docker 28 nothing drops a direct connection from a project bridge to a container), and the core's listeners
    /// on the Docker bridge while an edge container without the socket directory needs them.
    async fn panel_detect(&self) -> Vec<(String, u16, Opened)> {
        let mut v = Vec::new();
        if let Ok(Ok(Some(f))) = tokio::time::timeout(DOCKER_WAIT, self.docker.container_facts(&self.cfg.edge_container)).await {
            for (_, ip, _) in f.networks.iter().filter(|(_, ip, _)| ip.parse::<Ipv4Addr>().is_ok()).take(DETECT_ADDRS) {
                for p in [443, self.cfg.agents_port] { v.push((ip.clone(), p, Opened::EdgeContainer)); }
            }
        }
        if *self.perimeter.bridge.borrow() {
            for l in [&self.cfg.edge_bridge_listen, &self.cfg.edge_agents_bridge_listen] {
                if let Some((a, p)) = l.rsplit_once(':') { if let (Ok(a), Ok(p)) = (a.parse::<Ipv4Addr>(), p.parse::<u16>()) { v.push((a.to_string(), p, Opened::BridgeListener)); } }
            }
        }
        v.dedup();
        v
    }

    /// One probe pass, bounded as a whole by `PROBE_WAIT`: the lock on the probe's network, its Incus bridge, the targets,
    /// the probe itself.
    async fn panel_probe_once(&self) -> Probe {
        let once = async {
            let _link = match link_lock(&self.cfg.state_dir.join(LOCK_FILE), LOCK_WAIT).await { Ok(f) => f, Err(e) => return Probe::unknown(format!("{e:#}")) };
            if let Err(why) = self.panel_bridge().await { return Probe::unknown(why) }
            let detect = self.panel_detect().await;
            let h = self.perimeter.panel.host();
            let (ports, exe) = ([443, self.cfg.agents_port], Self::panel_exe());
            let plan = Plan { base: &self.cfg.project_subnet_base, ports: &ports, edge_host: Some(&self.cfg.edge_host), detect: &detect, exe: &exe, plain_bridge: false };
            probe(&*h, &plan).await
        };
        tokio::time::timeout(PROBE_WAIT, once).await.unwrap_or_else(|_| Probe::unknown(t!("the check did not fit into {} s", PROBE_WAIT.as_secs_f32())))
    }

    /// One probe pass, as `cloudd firewall` shows it (nothing is recorded): an Open verdict is checked again after the rules
    /// have been put in place once more.
    pub async fn panel_probe(&self) -> Probe {
        let _g = self.perimeter.panel.lock.lock().await;
        let first = self.panel_probe_once().await;
        if !matches!(first.verdict, Verdict::Open(..)) { return first }
        if let Err(e) = self.ensure_firewall().await { tracing::warn!("panel guard: firewall: {e:#}"); }
        self.panel_probe_once().await
    }

    /// The core's probe: a pass, recorded at once. An Open verdict is acted on before anything else — under `enforce` the
    /// panel closes at once (`panel_fast_close`) — and only then confirmed: the rules are put in place again and a second
    /// pass recorded; when that one is Closed, the watch opens the panel again. A short 503 when the rules were merely
    /// displaced is the price; a slow Docker or Incus cannot keep an Open from being acted on.
    async fn panel_check(&self) {
        let first = self.panel_probe_once().await;
        let open = matches!(first.verdict, Verdict::Open(..));
        self.panel_record(first);
        if !open { return }
        if self.cfg.panel_guard == PanelGuard::Enforce { self.panel_fast_close().await; }
        if let Err(e) = self.ensure_firewall().await { tracing::warn!("panel guard: firewall: {e:#}"); }
        let second = self.panel_probe_once().await;
        self.panel_record(second);
    }

    /// Close the panel now through the edge's admin API alone (`EdgeCaddy::close_control_plane`), bounded by `ADMIN_WAIT`:
    /// no render, so neither Docker nor Incus. Whether the panel is closed now.
    async fn panel_fast_close(&self) -> bool {
        let Some(c) = self.panel_decision() else { return false };
        match tokio::time::timeout(ADMIN_WAIT, self.edge.close_control_plane(&closed_text(&c))).await {
            Ok(Ok(_)) => { self.panel_loaded(Some(c)); true }
            Ok(Err(e)) => { tracing::warn!("panel guard: could not close the panel quickly through the edge admin API: {e:#}"); false }
            Err(_) => { tracing::warn!("panel guard: the edge admin API did not answer in {} s — could not close the panel quickly", ADMIN_WAIT.as_secs_f32()); false }
        }
    }

    /// Why the panel is to be closed now (`panel_closed_reason`), or None.
    pub fn panel_decision(&self) -> Option<Closed> {
        let fw = self.perimeter.firewall_aged();
        let probe = self.perimeter.panel.probe_aged();
        panel_closed_reason(self.cfg.panel_guard, fw.as_ref().map(|(v, at, age)| Aged { value: v, at, age: *age }), probe.as_ref().map(|(v, at, age)| Aged { value: v, at, age: *age }))
    }

    /// The decision this process would take with `verdict` just found (`cloudd firewall`).
    pub fn panel_decision_for(&self, verdict: &Verdict) -> Option<Closed> {
        let fw = self.perimeter.firewall_aged();
        panel_closed_reason(self.cfg.panel_guard, fw.as_ref().map(|(v, at, age)| Aged { value: v, at, age: *age }), Some(Aged { value: verdict, at: "", age: Duration::ZERO }))
    }

    /// The sleep of the firewall watch after a pass (`next_pass`).
    pub fn panel_guard_next(&self, since_start: Duration) -> Duration {
        let fw = self.perimeter.firewall().map(|(f, _)| f);
        let probe = self.perimeter.panel.probe().map(|(p, _)| p.verdict);
        next_pass(self.cfg.panel_guard, since_start, fw.as_ref(), probe.as_ref())
    }

    /// Keep a probe: the event when its verdict changes (a first Closed is not news), and the record other processes read.
    fn panel_record(&self, p: Probe) {
        let prev = { let mut i = self.perimeter.panel.inner(); i.probe.replace((p.clone(), crate::store::now(), Instant::now())).map(|(q, _, _)| q.verdict) };
        let v = &p.verdict;
        let changed = match &prev { Some(x) => x.kind() != v.kind(), None => *v != Verdict::Closed };
        if changed {
            let fw = self.perimeter.firewall().map(|(f, _)| f);
            // what the core does now, said as it is
            let doing = match (self.cfg.panel_guard, self.panel_decision()) {
                (PanelGuard::Enforce, Some(c)) => t!("The core keeps the panel closed: {}.", c.reason),
                (PanelGuard::Enforce, None) => t!("The core's firewall rules are in place, so the panel is not closed.").to_string(),
                _ => t!("In the report mode the guard does not close the panel.").to_string(),
            };
            let msg = match v {
                Verdict::Open(at, opened) => {
                    tracing::warn!("panel guard: the panel opens from the network of a workspace ({at})");
                    t!("the check from the network of a workspace connected to the control panel ({at}): code in any workspace can control the server. {doing} {}", advice_all(&open_causes(opened, fw.as_ref())))
                }
                Verdict::Closed => {
                    tracing::info!("panel guard: the panel is closed to the network of a workspace");
                    t!("the check from the network of a workspace: the control panel is closed to workspaces again").to_string()
                }
                Verdict::Unknown(why) => {
                    tracing::warn!("panel guard: the check gave no answer: {why}");
                    t!("the check from the network of a workspace cannot tell whether the control panel is closed: {why}. {doing} sudo cloudd firewall shows the answers of the check.")
                }
            };
            let _ = self.store.event("perimeter", "panel", &msg);
        }
        self.panel_keep();
    }

    /// Write what the guard knows for a process that has made no pass of its own, when it changed.
    fn panel_keep(&self) {
        let fw = self.perimeter.firewall().map(|(f, _)| f);
        let probe = self.perimeter.panel.probe().map(|(p, _)| p.verdict);
        let snap = serde_json::json!({ "firewall": fw.as_ref().map(fw_json), "probe": probe.as_ref().map(verdict_json) });
        let mut i = self.perimeter.panel.inner();
        if i.kept.as_ref() == Some(&snap) { return }
        let mut rec = snap.clone();
        rec["at"] = serde_json::json!(crate::store::now());
        match self.store.put_kv(KV_LAST, &rec) {
            Ok(()) => i.kept = Some(snap),
            Err(e) => tracing::debug!("panel guard: recording the state: {e:#}"),
        }
    }

    /// What the edge was loaded with (or fast-closed to): the event when the panel closes, and when it opens again.
    pub(crate) fn panel_loaded(&self, closed: Option<Closed>) {
        let prev = self.perimeter.panel.inner().loaded.replace(closed.clone());
        let was_closed = prev.map(|p| p.is_some());
        match (&closed, was_closed) {
            (Some(c), None | Some(false)) => {
                tracing::warn!("panel guard: the control panel is closed — {}", c.reason);
                let _ = self.store.event("perimeter", "panel", &t!("the core has closed the control panel: {}. {} {REPORT_ADVICE}", c.reason, advice_all(&c.causes)));
            }
            (None, Some(true)) => {
                tracing::info!("panel guard: the control panel is open again");
                let _ = self.store.event("perimeter", "panel", t!("the control panel is open again: there is confirmation that it is closed to the networks of workspaces"));
            }
            _ => {}
        }
    }

    /// Before an edge load under `enforce`: a firewall pass and a probe of this process, when there has been none yet — the
    /// first load of a process never serves the panel on timing alone.
    pub(crate) async fn panel_before_load(&self) {
        if self.cfg.panel_guard != PanelGuard::Enforce { return }
        if self.perimeter.firewall().is_none() {
            if let Err(e) = self.ensure_firewall().await { tracing::warn!("perimeter: firewall: {e:#}"); }
        }
        // another probe of this process is under way: it records what it finds, this load decides with that
        let Ok(_g) = tokio::time::timeout(LOCK_WAIT, self.perimeter.panel.lock.lock()).await else { return };
        if self.perimeter.panel.probe().is_none() { self.panel_check().await; }
    }

    /// One iteration of the firewall watch: the firewall pass, then the guard's; how long to sleep after it.
    pub async fn perimeter_watch_iteration(&self, started: Instant) -> Duration {
        if let Err(e) = self.ensure_firewall().await { tracing::warn!("perimeter: firewall: {e:#}"); }
        self.panel_guard_pass().await;
        self.panel_guard_next(started.elapsed())
    }

    /// The same, supervised (`supervised`): a panic or an iteration longer than `ITERATION_WAIT` is logged, and the watch
    /// goes on — the firewall upkeep must not stop with it.
    pub async fn perimeter_watch_step(&self, started: Instant) -> Duration {
        let me = self.clone();
        match supervised(async move { me.perimeter_watch_iteration(started).await }, ITERATION_WAIT).await {
            Some(next) => next,
            None => self.panel_guard_next(started.elapsed()),
        }
    }

    /// The guard's pass after each firewall pass of the watch: probe and record (acting on an Open at once), then bring the
    /// live configuration to what the decision wants. Closing goes through the fast close first and then the full reload
    /// (which may be slow: Docker, Incus); opening is the full reload alone — slow is the safe side there. In every mode a
    /// 503 of the guard is taken away while the decision is "served" (one left by an earlier `enforce` process). Under
    /// `off` the probe's network is taken away, once.
    pub async fn panel_guard_pass(&self) {
        let off = self.cfg.panel_guard == PanelGuard::Off;
        if off {
            let first = { let mut i = self.perimeter.panel.inner(); !std::mem::replace(&mut i.removed, true) };
            if first { self.panel_remove().await; }
        } else {
            match tokio::time::timeout(LOCK_WAIT, self.perimeter.panel.lock.lock()).await {
                Ok(_g) => self.panel_check().await,
                // another probe of this process is under way (an edge load's): it records what it finds
                Err(_) => tracing::warn!("panel guard: another check is still going on — this one is skipped"),
            }
        }
        let want = self.panel_decision();
        let loaded = self.perimeter.panel.loaded();
        // what the edge holds, whoever loaded it: a `cloudd` command from the shell that reloads the edge decides with its
        // own firewall pass and probe, and this process would never hear of it
        let live = match tokio::time::timeout(ADMIN_WAIT, self.edge.panel_closed_live()).await { Ok(Ok(l)) => Some(l), _ => None };
        let stale = match &live {
            Some(l) => *l != want.as_ref().map(closed_text),
            None if off => false,
            None => match &loaded { Some(l) => *l != want, None => want.is_some() },
        };
        if !stale { return }
        // not closed everywhere (served, or a fast close cut halfway): while the decision is "closed", every iteration tries
        let not_closed = match &live { Some(l) => l.is_none(), None => loaded.as_ref().is_none_or(Option::is_none) };
        tracing::info!("panel guard: the panel {} — changing the edge configuration", if want.is_some() { "is closing" } else { "is opening" });
        let closed_fast = want.is_some() && self.panel_fast_close().await;
        let failed = match tokio::time::timeout(RELOAD_WAIT, self.reload_edge()).await {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(format!("{e:#}")),
            Err(_) => Some(t!("edge did not take the configuration in {} s", RELOAD_WAIT.as_secs())),
        };
        let mut i = self.perimeter.panel.inner();
        match (failed, &want) {
            (None, _) => i.reload_failed = false,
            (Some(why), Some(_)) if closed_fast => { i.reload_failed = false; tracing::warn!("panel guard: the panel was closed through the edge admin API, but the full configuration was not loaded: {why}"); }
            (Some(why), Some(c)) if not_closed => {
                tracing::warn!("panel guard: the panel is not closed — {why}");
                if !std::mem::replace(&mut i.reload_failed, true) {
                    let _ = self.store.event("perimeter", "panel", &t!("the core could not close the control panel: {why}. The panel, the whole of it or a part, stays open, although {}. The core tries again at every check until it closes it.", c.reason));
                }
            }
            (Some(why), _) => tracing::warn!("panel guard: the edge configuration was not loaded: {why}"),
        }
    }

    /// `off`: the namespace, its pair and the probe's Incus bridge go.
    async fn panel_remove(&self) {
        match remove_link(&*self.perimeter.panel.host()).await {
            Ok(done) if !done.is_empty() => tracing::info!("the panel guard is off: the check's network was taken down ({})", done.join(", ")),
            Ok(_) => {}
            Err(e) => tracing::warn!("the panel guard is off, but the check's network was not taken down: {e:#}"),
        }
        let gone = async {
            match self.incus.network(BRIDGE).await? {
                // only Incus's own: an interface of that name it does not manage is not ours to remove through it
                Some(n) if n.get("managed").and_then(|m| m.as_bool()) == Some(true) => { self.incus.delete_network(BRIDGE).await?; Ok::<bool, anyhow::Error>(true) }
                _ => Ok(false),
            }
        };
        match tokio::time::timeout(INCUS_WAIT, gone).await {
            Ok(Ok(true)) => tracing::info!("the panel guard is off: the Incus network {BRIDGE} was deleted"),
            Ok(Ok(false)) => {}
            Ok(Err(e)) => tracing::warn!("the panel guard is off, but the Incus network {BRIDGE} was not deleted: {e:#}"),
            Err(_) => tracing::warn!("the panel guard is off, but Incus did not answer — the network {BRIDGE} was not deleted"),
        }
    }

    /// For `/api/system/perimeter`: the mode, the firewall state, the probe, whether the panel is served.
    pub fn panel_guard_view(&self) -> serde_json::Value {
        let fw = self.perimeter.firewall();
        let probe = self.perimeter.panel.probe();
        let decision = self.panel_decision();
        serde_json::json!({
            "mode": self.cfg.panel_guard.as_str(),
            "firewall": fw.as_ref().map(|(f, at)| { let mut v = fw_json(f); v["at"] = serde_json::json!(at); v }),
            "probe": probe.as_ref().map(|(p, at)| { let mut v = verdict_json(&p.verdict); v["arp"] = serde_json::json!(p.arp); v["control"] = serde_json::json!(p.control.as_str()); v["at"] = serde_json::json!(at);
                v["answers"] = serde_json::json!(p.answers.iter().map(|r| serde_json::json!({
                    "to": r.to, "answer": r.answer.word(), "target": r.opened().as_str(), "detect_only": matches!(r.target, Target::Detect(_)),
                    "listening": match r.target { Target::Evidence { live } => Some(live), Target::Detect(_) => None },
                })).collect::<Vec<_>>());
                v["listening"] = serde_json::json!(p.listening());
                v }),
            "served": decision.is_none(),
            "closed_reason": decision.as_ref().map(|c| c.reason.clone()),
            "edge": self.perimeter.panel.loaded().map(|l| if l.is_some() { "closed" } else { "served" }),
            "checked_at": probe.map(|(_, at)| at),
        })
    }

    /// What the exposure report is told (`exposure::PanelGuardFacts`): this process's own passes, or — when it has made
    /// none (`cloudd exposure` from the shell) — what the running core wrote last. None under `off`.
    pub fn panel_guard_facts(&self) -> Option<crate::exposure::PanelGuardFacts> {
        if self.cfg.panel_guard == PanelGuard::Off { return None }
        let enforce = self.cfg.panel_guard == PanelGuard::Enforce;
        let fw = self.perimeter.firewall().map(|(f, _)| f);
        let probe = self.perimeter.panel.probe().map(|(p, _)| p.verdict);
        if fw.is_some() || probe.is_some() { return Some(crate::exposure::PanelGuardFacts { enforce, firewall: fw, probe, seen_at: None }) }
        let Some(v) = self.store.get_kv(KV_LAST).ok().flatten() else { return Some(crate::exposure::PanelGuardFacts { enforce, ..Default::default() }) };
        Some(crate::exposure::PanelGuardFacts {
            enforce,
            firewall: v.get("firewall").and_then(fw_of),
            probe: v.get("probe").and_then(verdict_of),
            seen_at: v.get("at").and_then(|a| a.as_str()).map(String::from),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perimeter::tests::{fake_docker, FakeIptables};
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// A host with `ip` as a few flags: is there the namespace, the bridge port, the inside end (and the lab's plain
    /// bridge). Every command that changes or reads the link is logged; a probe answers by its address (refused when not
    /// told otherwise), or from `queue` first.
    struct FakeIp {
        st: Mutex<(bool, bool, bool)>,
        bridge: Mutex<bool>,
        log: Mutex<Vec<String>>,
        queue: Mutex<VecDeque<Answer>>,
        by_addr: Mutex<HashMap<String, Answer>>,
        /// None — no `ping` on the host.
        ping: Mutex<Option<bool>>,
        /// The bridge address answers ARP.
        arp: Mutex<bool>,
        /// What the edge name resolves to, and which of those are this host's own: `lookup` keeps its contract.
        names: Mutex<Vec<Ipv4Addr>>,
        own: Mutex<Vec<Ipv4Addr>>,
        /// Targets nobody listens on, `addr:port` or `*:port`.
        silent: Mutex<Vec<String>>,
        /// Liveness connects asked, `addr:port`.
        asked: Mutex<Vec<String>>,
        /// Liveness answers to give first, one per check, before `silent` is looked at.
        live_queue: Mutex<VecDeque<bool>>,
        probes: AtomicUsize,
        /// Every link command fails (not root).
        broken: Mutex<bool>,
        /// The listings say nothing is there although it is (another process has just made it).
        stale_list: Mutex<bool>,
        /// A probe panics, or never ends.
        panic: AtomicBool,
        hang: AtomicBool,
    }

    impl FakeIp {
        fn new(ns: bool, port: bool, inside: bool) -> Self {
            FakeIp {
                st: Mutex::new((ns, port, inside)), bridge: Mutex::new(false), log: Default::default(), queue: Default::default(), by_addr: Default::default(), ping: Mutex::new(Some(true)),
                arp: Mutex::new(true), names: Default::default(), own: Default::default(), silent: Default::default(), asked: Default::default(), live_queue: Default::default(), probes: AtomicUsize::new(0),
                broken: Mutex::new(false), stale_list: Mutex::new(false), panic: AtomicBool::new(false), hang: AtomicBool::new(false),
            }
        }
        fn log(&self) -> Vec<String> { std::mem::take(&mut *self.log.lock().unwrap()) }
        fn answer_all(&self, a: Answer) { self.by_addr.lock().unwrap().insert("*".into(), a); }
        fn run(&self, a: &[String]) -> IpOut {
            let ok = |stdout: &str| IpOut { ok: true, stdout: stdout.into(), stderr: String::new() };
            let no = |stderr: &str| IpOut { ok: false, stdout: String::new(), stderr: stderr.into() };
            let s: Vec<&str> = a.iter().map(String::as_str).collect();
            if let ["netns", "exec", NETNS, _exe, "probe-tcp", addr, _port, ms] = s.as_slice() {
                assert_eq!(*ms, "2000");
                if self.panic.load(Ordering::SeqCst) { panic!("an invented failure inside the probe") }
                self.probes.fetch_add(1, Ordering::SeqCst);
                if !self.st.lock().unwrap().2 { return no("Cannot open network namespace \"cloudos-canary\": No such file or directory") }
                let a = self.queue.lock().unwrap().pop_front().or_else(|| { let m = self.by_addr.lock().unwrap(); m.get(*addr).or(m.get("*")).cloned() }).unwrap_or(Answer::Refused);
                return ok(&format!("{}\n", a.word()));
            }
            match s.as_slice() {
                ["netns", "exec", NETNS, "ping", "-c", "1", "-W", "1", _] => return match *self.ping.lock().unwrap() { Some(true) => ok("1 packets transmitted, 1 received\n"), Some(false) => no(""), None => no("exec of \"ping\" failed: No such file or directory\n") },
                ["-n", NETNS, "neigh", "flush", "dev", INSIDE_END] => return ok(""),
                ["-n", NETNS, "neigh", "show", gw, "dev", INSIDE_END] => return ok(&if *self.arp.lock().unwrap() { format!("{gw} lladdr 02:00:00:00:00:01 REACHABLE\n") } else { format!("{gw} FAILED\n") }),
                _ => {}
            }
            self.log.lock().unwrap().push(a.join(" "));
            if *self.broken.lock().unwrap() { return no("RTNETLINK answers: Operation not permitted") }
            let stale = *self.stale_list.lock().unwrap();
            let mut bridge = self.bridge.lock().unwrap();
            let mut st = self.st.lock().unwrap();
            let (ns, port, inside) = &mut *st;
            match s.as_slice() {
                ["netns", "list"] => ok(if *ns && !stale { "cloudos-canary (id: 0)\nother\n" } else { "other\n" }),
                ["link", "show", "dev", PORT_END] => if *port && !stale { ok("7: canary-port@if2: <BROADCAST,MULTICAST,UP,LOWER_UP> master net-_canary\n") } else { no("Device \"canary-port\" does not exist.") },
                ["link", "show", "dev", BRIDGE] => if *bridge { ok("5: net-_canary: <BROADCAST,MULTICAST,UP,LOWER_UP>\n") } else { no("Device \"net-_canary\" does not exist.") },
                ["link", "add", BRIDGE, "type", "bridge"] => if *bridge { no("RTNETLINK answers: File exists") } else { *bridge = true; ok("") },
                ["addr", "replace", _, "dev", BRIDGE] | ["link", "set", "dev", BRIDGE, "up"] => if *bridge { ok("") } else { no("Cannot find device \"net-_canary\"") },
                ["-n", NETNS, "link", "show", "dev", INSIDE_END] => if *ns && *inside && !stale { ok("2: eth0@if7:\n") } else { no("Device \"eth0\" does not exist.") },
                ["netns", "add", NETNS] => if *ns { no("Cannot create namespace file \"/run/netns/cloudos-canary\": File exists") } else { *ns = true; ok("") },
                ["netns", "del", NETNS] => { *ns = false; *inside = false; *port = false; ok("") }
                ["link", "del", "dev", PORT_END] | ["-n", NETNS, "link", "del", "dev", INSIDE_END] => { *port = false; *inside = false; ok("") }
                ["link", "add", PORT_END, "type", "veth", "peer", "name", INSIDE_END, "netns", NETNS] => if *port { no("RTNETLINK answers: File exists") } else if !*ns { no("Cannot find netns") } else { *port = true; *inside = true; ok("") },
                ["link", "set", "dev", PORT_END, ..] => if *port { ok("") } else { no("Cannot find device \"canary-port\"") },
                ["-n", NETNS, ..] => if *inside { ok("") } else { no("Cannot find device \"eth0\"") },
                other => panic!("the stand-in does not know ip {other:?}"),
            }
        }
    }

    impl ProbeHost for FakeIp {
        fn ip(&self, args: Vec<String>, _wait: Duration) -> BoxFut<'_, Result<IpOut>> {
            if self.hang.load(Ordering::SeqCst) && args.iter().any(|a| a == "probe-tcp") { return Box::pin(std::future::pending()) }
            let r = self.run(&args);
            Box::pin(async move { Ok(r) })
        }
        fn lookup(&self, _host: String) -> BoxFut<'_, Vec<Ipv4Addr>> { let v = own_addresses(&self.names.lock().unwrap(), &self.own.lock().unwrap()); Box::pin(async move { v }) }
        fn listening(&self, addr: String, port: u16) -> BoxFut<'_, bool> {
            let to = format!("{addr}:{port}");
            let live = self.live_queue.lock().unwrap().pop_front().unwrap_or_else(|| !self.silent.lock().unwrap().iter().any(|s| *s == to || *s == format!("*:{port}")));
            self.asked.lock().unwrap().push(to);
            Box::pin(async move { live })
        }
    }

    const SET_UP: [&str; 6] = [
        "link set dev canary-port master net-_canary",
        "link set dev canary-port up",
        "-n cloudos-canary addr replace 10.77.255.250/24 dev eth0",
        "-n cloudos-canary link set dev eth0 up",
        "-n cloudos-canary link set dev lo up",
        "-n cloudos-canary route replace default via 10.77.255.1",
    ];
    const ADD_PAIR: &str = "link add canary-port type veth peer name eth0 netns cloudos-canary";
    fn with_set_up(first: &[&str]) -> Vec<String> { first.iter().chain(SET_UP.iter()).map(|s| s.to_string()).collect() }

    #[tokio::test]
    async fn the_link_is_made_repaired_and_removed_with_idempotent_ip_commands() {
        assert_eq!(canary_net("10.77"), ("10.77.255.0/24".to_string(), "10.77.255.1".to_string(), "10.77.255.250".to_string()));
        assert_eq!(canary_dhcp("10.77"), "10.77.255.2-10.77.255.239", "as a project's: .250 is outside it");
        // nothing there: the namespace and the pair, its host end a port of the probe's bridge
        let h = FakeIp::new(false, false, false);
        ensure_link(&h, "10.77", false).await.unwrap();
        assert_eq!(h.log(), with_set_up(&["netns list", "link show dev canary-port", "netns add cloudos-canary", ADD_PAIR]));
        // all there: only the idempotent part — a port taken off the bridge or an address removed by hand comes back
        ensure_link(&h, "10.77", false).await.unwrap();
        assert_eq!(h.log(), with_set_up(&["netns list", "link show dev canary-port", "-n cloudos-canary link show dev eth0"]));
        // the namespace was deleted while something held it: the port is left without its inside end
        let h = FakeIp::new(false, true, false);
        ensure_link(&h, "10.77", false).await.unwrap();
        assert_eq!(h.log(), with_set_up(&["netns list", "link show dev canary-port", "netns add cloudos-canary", "link del dev canary-port", ADD_PAIR]));
        // the namespace is there, the inside end is not (moved away)
        let h = FakeIp::new(true, true, false);
        ensure_link(&h, "10.77", false).await.unwrap();
        assert_eq!(h.log(), with_set_up(&["netns list", "link show dev canary-port", "-n cloudos-canary link show dev eth0", "link del dev canary-port", ADD_PAIR]));
        // an `eth0` in our namespace with no port: it is not ours to probe through
        let h = FakeIp::new(true, false, true);
        ensure_link(&h, "10.77", false).await.unwrap();
        assert_eq!(h.log(), with_set_up(&["netns list", "link show dev canary-port", "-n cloudos-canary link show dev eth0", "-n cloudos-canary link del dev eth0", ADD_PAIR]));
        // removal: the pair, then the namespace; nothing left — nothing to do
        assert_eq!(remove_link(&h).await.unwrap(), vec![PORT_END, NETNS]);
        assert_eq!(h.log(), ["netns list", "link show dev canary-port", "-n cloudos-canary link show dev eth0", "link del dev canary-port", "netns del cloudos-canary"].map(String::from));
        assert!(remove_link(&h).await.unwrap().is_empty());
        assert_eq!(h.log(), ["netns list", "link show dev canary-port"].map(String::from));
        // another process made it between our look and our commands: "File exists" from an add is success
        let h = FakeIp::new(true, true, true);
        *h.stale_list.lock().unwrap() = true;
        ensure_link(&h, "10.77", false).await.unwrap();
        assert_eq!(h.log(), with_set_up(&["netns list", "link show dev canary-port", "netns add cloudos-canary", ADD_PAIR]));
        // the lab: a plain Linux bridge of the same name first
        let h = FakeIp::new(false, false, false);
        ensure_link(&h, "10.77", true).await.unwrap();
        assert_eq!(h.log()[..5], ["link show dev net-_canary", "link add net-_canary type bridge", "addr replace 10.77.255.1/24 dev net-_canary", "link set dev net-_canary up", "netns list"].map(String::from));
        // a command that fails is the error, with what `ip` said
        let h = FakeIp::new(false, false, false);
        *h.broken.lock().unwrap() = true;
        assert_eq!(format!("{:#}", ensure_link(&h, "10.77", false).await.unwrap_err()), "ip netns list: RTNETLINK answers: Operation not permitted");
    }

    #[test]
    fn the_verdict_needs_a_live_port_a_run_connect_and_a_proven_link() {
        use Answer::*;
        let (h, t, e, b) = ("10.77.255.1", "203.0.113.7", "172.18.0.5", "172.17.0.1");
        let ev = |a: &str, p: u16, x: Answer| Reply::evidence(a, p, x, true);
        let dead = |a: &str, p: u16, x: Answer| Reply::evidence(a, p, x, false);
        let det = |a: &str, p: u16, x: Answer| Reply::detect(a, p, x, Opened::EdgeContainer);
        let old = |a: &str, p: u16, x: Answer| Reply::detect(a, p, x, Opened::BridgeListener);
        let none = Control::Failed;
        let boom = || Error("the check did not start: Cannot allocate memory".into());
        for (answers, arp, control, want) in [
            // anything connected: open, whatever else — a detection-only target too, a port nobody listened on too; it names
            // every kind that opened
            (vec![ev(h, 443, Refused), ev(t, 443, Connected)], true, Control::Passed, Verdict::Open(format!("{t}:443"), vec![Opened::PublishedPort])),
            (vec![ev(h, 443, Refused), det(e, 443, Connected)], true, Control::Passed, Verdict::Open(format!("{e}:443"), vec![Opened::EdgeContainer])),
            (vec![old(b, 7100, Connected), det(e, 443, Connected)], true, Control::Passed, Verdict::Open(format!("{b}:7100, {e}:443"), vec![Opened::EdgeContainer, Opened::BridgeListener])),
            (vec![old(b, 7100, Connected), ev(h, 443, Refused)], true, Control::Passed, Verdict::Open(format!("{b}:7100"), vec![Opened::BridgeListener])),
            (vec![det(e, 443, Connected), dead(h, 443, Connected), old(b, 7300, Connected)], false, none, Verdict::Open(format!("{e}:443, {h}:443, {b}:7300"), vec![Opened::PublishedPort, Opened::EdgeContainer, Opened::BridgeListener])),
            // nobody listens: a refusal proves nothing (the edge is still starting); detection-only targets do not count
            (vec![dead(h, 443, Refused), dead(h, 8445, Refused), det(e, 443, Refused)], true, Control::Passed, Verdict::Unknown("the panel does not listen on its ports now (443, 8445) — there is nothing to check".into())),
            // a connect to a live port that did not run is no answer, however alive the link
            (vec![ev(h, 443, boom()), ev(h, 8445, boom())], true, Control::Passed, Verdict::Unknown(format!("the check did not work: {h}:443 — error: the check did not start: Cannot allocate memory, {h}:8445 — error: the check did not start: Cannot allocate memory"))),
            (vec![ev(h, 443, Refused), ev(h, 8445, boom())], true, Control::Passed, Verdict::Unknown(format!("the check did not work: {h}:8445 — error: the check did not start: Cannot allocate memory"))),
            // …on a port that is not live, or a detection-only target, it changes nothing
            (vec![ev(h, 443, Refused), dead(h, 8445, boom()), det(e, 443, boom())], true, Control::Passed, Verdict::Closed),
            // a live port and a link proven in this pass: closed, timeouts and ICMP errors included
            (vec![ev(h, 443, Timeout), ev(t, 443, Unreachable)], true, none, Verdict::Closed),
            (vec![ev(h, 443, Timeout)], false, Control::Passed, Verdict::Closed),
            (vec![ev(h, 443, Timeout), det(e, 443, Refused)], false, Control::Missing, Verdict::Closed),
            (vec![ev(h, 443, Refused), dead(h, 8445, Timeout)], false, none, Verdict::Closed),
            // a refusal on a port nobody listens on is no evidence of a closed panel, but it is an answer over the link
            (vec![ev(h, 443, Timeout), dead(h, 8445, Refused)], false, Control::Missing, Verdict::Closed),
            // the link not proven: no ARP answer, no ping, nothing refused
            (vec![ev(h, 443, Timeout), dead(h, 8445, Timeout)], false, Control::Missing, Verdict::Unknown(format!("the link of the check's network to the server is not confirmed: the bridge address did not answer ARP, there is no ping (command not found), no connection was refused ({h}:443 — no answer in 2 s)"))),
            (vec![ev(h, 443, Unreachable), ev(h, 8445, Timeout)], false, none, Verdict::Unknown(format!("the link of the check's network to the server is not confirmed: the bridge address did not answer ARP, ping did not go through, no connection was refused ({h}:443 — unreachable (ICMP), {h}:8445 — no answer in 2 s)"))),
            (vec![], true, Control::Passed, Verdict::Unknown("there is nothing to check: no port is set".into())),
        ] {
            assert_eq!(verdict(&answers, arp, control), want, "{answers:?} {arp} {control:?}");
        }
        // the neighbour entry of the bridge address, as `ip neigh show` prints it
        assert!(neighbour_valid("10.77.255.1 lladdr 02:00:00:00:00:01 REACHABLE\n") && neighbour_valid("10.77.255.1 lladdr 02:00:00:00:00:01 STALE\n"));
        assert!(!neighbour_valid("10.77.255.1 FAILED\n") && !neighbour_valid("10.77.255.1 INCOMPLETE\n") && !neighbour_valid(""));
        // what `cloudd probe-tcp` prints is read back as it was meant
        for x in [Connected, Refused, Unreachable, Timeout, Error("No route\nto host".into())] {
            let back = Answer::parse(&format!("{}\n", x.word()));
            assert_eq!(back, if x == Error("No route\nto host".into()) { Error("No route to host".into()) } else { x.clone() });
        }
        assert!(matches!(Answer::parse(""), Error(_)) && matches!(Answer::parse("connecting..."), Error(_)));
        assert_eq!(answer_of(Ok(IpOut { ok: false, stdout: String::new(), stderr: "Cannot open network namespace".into() })), Error("the check did not start: Cannot open network namespace".into()));
        // how a failed connect is told
        let os = |n: i32| answer_of_error(&std::io::Error::from_raw_os_error(n));
        assert_eq!((os(libc::ECONNREFUSED), os(libc::EHOSTUNREACH), os(libc::ENETUNREACH), os(libc::ETIMEDOUT)), (Refused, Unreachable, Unreachable, Timeout));
        assert_eq!(answer_of_error(&std::io::Error::new(std::io::ErrorKind::TimedOut, "connection timed out")), Timeout, "connect_timeout's own timeout");
        assert!(matches!(os(libc::EACCES), Error(_)));
    }

    #[test]
    fn a_connect_is_told_by_what_it_met() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(probe_tcp("127.0.0.1", port, 2000), Answer::Connected);
        drop(l);
        assert_eq!(probe_tcp("127.0.0.1", port, 2000), Answer::Refused, "nobody listens: a reset");
        assert!(matches!(probe_tcp("box.example", 443, 10), Answer::Error(e) if e.contains("is not understood")), "an address, never a name");
    }

    #[test]
    fn the_panel_is_served_only_with_fresh_evidence_under_enforce() {
        use PanelGuard::*;
        let open = Verdict::Open("10.77.255.1:443".into(), vec![Opened::PublishedPort]);
        let unknown = Verdict::Unknown("the link is not confirmed".into());
        let missing = FwState::Missing("there is no DOCKER-USER chain".into());
        let at = "2026-12-22T10:00:00Z";
        fn aged<'a, T>(value: &'a T, at: &'a str, secs: u64) -> Aged<'a, T> { Aged { value, at, age: Duration::from_secs(secs) } }
        let fws = [None, Some(FwState::Ok), Some(FwState::Off), Some(missing.clone())];
        let probes = [None, Some(open.clone()), Some(Verdict::Closed), Some(unknown.clone())];
        for fw in &fws {
            for p in &probes {
                for (fw_age, p_age) in [(0, 0), (301, 0), (0, 301), (301, 301)] {
                    let (f, q) = (fw.as_ref().map(|v| aged(v, at, fw_age)), p.as_ref().map(|v| aged(v, at, p_age)));
                    // off and report never close it
                    assert_eq!(panel_closed_reason(Off, f, q), None);
                    assert_eq!(panel_closed_reason(Report, f, q), None);
                    let closed = panel_closed_reason(Enforce, f, q).is_some();
                    let want = match p {
                        Some(Verdict::Open(..)) => true,
                        Some(Verdict::Closed) if p_age <= 300 => false,
                        _ => !(fw.as_ref() == Some(&FwState::Ok) && fw_age <= 300),
                    };
                    assert_eq!(closed, want, "{fw:?}/{fw_age} {p:?}/{p_age}");
                }
            }
        }
        // the reason says what is missing on each side, and the cause what to do
        let c = panel_closed_reason(Enforce, Some(aged(&FwState::Ok, at, 0)), Some(aged(&open, at, 0))).unwrap();
        assert_eq!((c.causes.clone(), c.reason.as_str()), (vec![Cause::Reachable], "the check from the network of a workspace connected to the panel (10.77.255.1:443)"));
        assert_eq!(panel_closed_reason(Enforce, Some(aged(&missing, at, 0)), Some(aged(&open, at, 0))).unwrap().causes, [Cause::Unconfirmed], "the rules did not go in: putting them in place is the advice");
        assert_eq!(panel_closed_reason(Enforce, Some(aged(&FwState::Off, at, 0)), Some(aged(&open, at, 0))).unwrap().causes, [Cause::FirewallOff]);
        // what opened decides, whatever the rules — and every kind that opened is told
        for (kind, cause) in [(Opened::EdgeContainer, Cause::EdgeDirect), (Opened::BridgeListener, Cause::OldEdge)] {
            for fw in [&FwState::Ok, &FwState::Off, &missing] {
                assert_eq!(panel_closed_reason(Enforce, Some(aged(fw, at, 0)), Some(aged(&Verdict::Open("x".into(), vec![kind]), at, 0))).unwrap().causes, [cause], "{kind:?} {fw:?}");
            }
        }
        let all = Verdict::Open("x".into(), vec![Opened::PublishedPort, Opened::BridgeListener]);
        let c = panel_closed_reason(Enforce, Some(aged(&FwState::Ok, at, 0)), Some(aged(&all, at, 0))).unwrap();
        assert_eq!(c.causes, [Cause::Reachable, Cause::OldEdge]);
        let t = closed_text(&c);
        assert!(t.contains("- The core's rules are in place") && t.contains("- The core listens on the Docker bridge") && t.contains("sudo iptables -S FORWARD") && t.contains("sudo cloudd edge-migrate"), "{t}");
        let c = panel_closed_reason(Enforce, Some(aged(&missing, at, 0)), Some(aged(&unknown, at, 0))).unwrap();
        assert_eq!((c.causes.clone(), c.reason.as_str()), (vec![Cause::Unconfirmed], "the firewall rules are not in place: there is no DOCKER-USER chain; the check from the network of a workspace gave no answer: the link is not confirmed"));
        assert_eq!(panel_closed_reason(Enforce, None, None).unwrap().reason, "the firewall rules have not been put in place yet; there has been no check from the network of a workspace yet");
        // old evidence: the reason says since when nothing was looked at
        let c = panel_closed_reason(Enforce, Some(aged(&FwState::Ok, at, 400)), Some(aged(&Verdict::Closed, at, 400))).unwrap();
        assert_eq!((c.causes.clone(), c.reason.as_str()), (vec![Cause::Unconfirmed], "the firewall rules have not been checked since 2026-12-22T10:00:00Z; there has been no check from the network of a workspace since 2026-12-22T10:00:00Z"));
        let c = panel_closed_reason(Enforce, Some(aged(&FwState::Off, at, 0)), None).unwrap();
        assert!(c.causes == [Cause::FirewallOff] && c.reason.starts_with("the firewall is off (CLOUDD_FIREWALL=off)"));
        // what the owner reads for each cause: advice that can work
        let text = |cause| closed_text(&Closed { causes: vec![cause], reason: "x".into() });
        assert!(text(Cause::Reachable).contains("sudo iptables -S FORWARD") && text(Cause::Reachable).contains("sudo iptables -S DOCKER-USER") && !text(Cause::Reachable).contains("puts the rules in place anew"));
        assert!(text(Cause::FirewallOff).contains("CLOUDD_FIREWALL=off") && !text(Cause::FirewallOff).contains("sudo cloudd firewall"));
        assert!(text(Cause::Unconfirmed).contains("sudo cloudd firewall — the core puts the rules in place anew") && text(Cause::Unconfirmed).contains("usually opens by itself within a minute"));
        assert!(text(Cause::EdgeDirect).contains("Update Docker") && text(Cause::EdgeDirect).contains("CLOUDD_WS_NET=enforce") && !text(Cause::EdgeDirect).contains("iptables -S"));
        assert!(text(Cause::OldEdge).contains("sudo cloudd edge-migrate") && !text(Cause::OldEdge).contains("iptables -S"));
        for cause in [Cause::Reachable, Cause::FirewallOff, Cause::Unconfirmed, Cause::EdgeDirect, Cause::OldEdge] {
            let t = text(cause);
            assert!(t.starts_with("AgentVerse OS: the core has closed the control panel") && t.contains("Reason: x.") && t.contains("replace the line CLOUDD_PANEL_GUARD=enforce with CLOUDD_PANEL_GUARD=report (if there is no such line, add it)") && t.contains("sudo systemctl restart cloudd"), "{t}");
        }
    }

    #[test]
    fn the_watch_looks_every_3_s_at_start_until_it_settles_then_every_minute() {
        use PanelGuard::*;
        let (ok, missing) = (FwState::Ok, FwState::Missing("x".into()));
        let unknown = Verdict::Unknown("x".into());
        let at = |s: u64| Duration::from_secs(s);
        assert_eq!(next_pass(Enforce, at(0), None, None), FAST);
        assert_eq!(next_pass(Enforce, at(10), Some(&missing), Some(&Verdict::Closed)), FAST, "Docker has not made DOCKER-USER yet");
        assert_eq!(next_pass(Report, at(119), Some(&ok), Some(&unknown)), FAST);
        assert_eq!(next_pass(Enforce, at(5), Some(&ok), Some(&Verdict::Closed)), SLOW, "settled");
        assert_eq!(next_pass(Enforce, at(120), Some(&missing), None), SLOW, "two minutes are over");
        assert_eq!(next_pass(Off, at(0), None, None), SLOW, "off: the firewall watch as before");
        assert_eq!((FAST, SLOW, FAST_FOR, STALE_AFTER), (at(3), at(60), at(120), at(300)));
    }

    fn plan<'a>(ports: &'a [u16], edge_host: Option<&'a str>, detect: &'a [(String, u16, Opened)]) -> Plan<'a> {
        Plan { base: "10.77", ports, edge_host, detect, exe: "/proc/42/exe", plain_bridge: false }
    }

    #[tokio::test]
    async fn a_probe_pass_dials_evidence_and_detection_targets_and_checks_each_evidence_target_before_and_after() {
        let h = FakeIp::new(true, true, true);
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        // the name resolves to a public address behind a NAT (not this host's), the bridge address, three of the host's own
        *h.names.lock().unwrap() = vec![ip("198.51.100.20"), ip("203.0.113.7"), ip("10.77.255.1"), ip("203.0.113.8"), ip("203.0.113.9")];
        *h.own.lock().unwrap() = vec![ip("10.77.255.1"), ip("203.0.113.7"), ip("203.0.113.8"), ip("203.0.113.9"), ip("127.0.0.1")];
        let edge = |p: u16| ("172.18.0.5".to_string(), p, Opened::EdgeContainer);
        let detect = vec![edge(443), edge(8445), ("10.77.255.1".to_string(), 443, Opened::EdgeContainer)];
        let p = probe(&h, &plan(&[443, 8445], Some("box.example"), &detect)).await;
        let tried: Vec<(&str, Target)> = p.answers.iter().map(|r| (r.to.as_str(), r.target)).collect();
        let live = Target::Evidence { live: true };
        let det = Target::Detect(Opened::EdgeContainer);
        assert_eq!(tried, [("10.77.255.1:443", live), ("203.0.113.7:443", live), ("203.0.113.8:443", live), ("10.77.255.1:8445", live), ("203.0.113.7:8445", live), ("203.0.113.8:8445", live), ("172.18.0.5:443", det), ("172.18.0.5:8445", det)], "the bridge address and two of the name's own addresses; a detection target that is also evidence counts once");
        let each = ["10.77.255.1:443", "203.0.113.7:443", "203.0.113.8:443", "10.77.255.1:8445", "203.0.113.7:8445", "203.0.113.8:8445"].map(String::from);
        assert_eq!(*h.asked.lock().unwrap(), [each.clone(), each].concat(), "liveness: each evidence target itself, from the core's own namespace, before and after");
        assert_eq!((p.verdict.clone(), p.arp, p.control), (Verdict::Closed, true, Control::Passed));
        // the edge container's own address gets in: open, although it is never evidence of a closed panel
        h.by_addr.lock().unwrap().insert("172.18.0.5".into(), Answer::Connected);
        let p = probe(&h, &plan(&[443], None, &detect)).await;
        assert_eq!(p.verdict, Verdict::Open("172.18.0.5:443, 172.18.0.5:8445".into(), vec![Opened::EdgeContainer]));
        h.by_addr.lock().unwrap().clear();
        // listening before the probes and not after (the edge stopped in between): the refusal is not counted
        h.live_queue.lock().unwrap().extend([true, false]);
        let p = probe(&h, &plan(&[443], None, &[])).await;
        assert_eq!((p.answers[0].target, p.verdict.kind()), (Target::Evidence { live: false }, "unknown"));
        // a target nobody listens on is shown and not counted; the lines say which is which
        *h.silent.lock().unwrap() = vec!["10.77.255.1:8445".into()];
        h.answer_all(Answer::Timeout);
        let p = probe(&h, &plan(&[443, 8445], None, &detect[..1])).await;
        assert_eq!((p.verdict.clone(), p.listening()), (Verdict::Closed, vec!["10.77.255.1:443".to_string()]), "ARP proves the link: a timeout is no opening");
        assert_eq!(p.lines(), [
            "  10.77.255.1:443: no answer in 2 s",
            "  10.77.255.1:8445: no answer in 2 s (nothing listens on the port now — it does not count)",
            "  172.18.0.5:443: no answer in 2 s (for detection only)",
            "  link: ARP from the bridge address — answered; ping went through",
            "verdict: closed — the panel is closed to the network of a workspace",
        ].map(String::from));
        // no ARP answer, no ping, nothing refused: the link is not proven
        *h.arp.lock().unwrap() = false;
        *h.ping.lock().unwrap() = Some(false);
        let p = probe(&h, &plan(&[443], None, &[])).await;
        assert!(matches!(&p.verdict, Verdict::Unknown(why) if why.starts_with("the link of the check's network to the server is not confirmed")), "{:?}", p.verdict);
        // nobody listens at all (the edge is not up): refused everywhere, and still no evidence
        *h.silent.lock().unwrap() = vec!["*:443".into(), "*:8445".into()];
        h.answer_all(Answer::Refused);
        let p = probe(&h, &plan(&[443, 8445], None, &[])).await;
        assert_eq!(p.verdict, Verdict::Unknown("the panel does not listen on its ports now (443, 8445) — there is nothing to check".into()));
        assert_eq!(p.answers.iter().map(|r| r.answer.clone()).collect::<Vec<_>>(), vec![Answer::Refused, Answer::Refused], "the answers are kept all the same");
        // the link cannot be made: unknown, nothing probed
        let broken = FakeIp::new(true, true, true);
        *broken.broken.lock().unwrap() = true;
        let p = probe(&broken, &plan(&[443], None, &[])).await;
        assert_eq!(p.verdict, Verdict::Unknown("the check's network cloudos-canary was not created: ip netns list: RTNETLINK answers: Operation not permitted".into()));
        assert_eq!((broken.probes.load(Ordering::SeqCst), broken.asked.lock().unwrap().len()), (0, 0));
        assert_eq!(p.lines(), vec!["verdict: unknown — the check cannot tell whether the panel is closed: the check's network cloudos-canary was not created: ip netns list: RTNETLINK answers: Operation not permitted".to_string()]);
    }

    /// `lookup` keeps only the host's own addresses: a name that resolves to an address behind a NAT would make every pass
    /// time out; the host's loopback is never what a workspace reaches.
    #[test]
    fn only_the_hosts_own_addresses_of_the_edge_name_are_tried() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let own = [ip("127.0.0.1"), ip("127.0.1.1"), ip("100.64.0.9"), ip("192.0.2.10")];
        assert_eq!(own_addresses(&[ip("198.51.100.20"), ip("100.64.0.9"), ip("127.0.1.1"), ip("100.64.0.9"), ip("192.0.2.10")], &own), vec![ip("100.64.0.9"), ip("192.0.2.10")]);
        assert!(own_addresses(&[ip("198.51.100.20")], &own).is_empty(), "a public address behind a 1:1 NAT");
        assert!(own_addresses(&[], &own).is_empty());
    }

    /// A Caddy admin API on the edge's socket: it takes every configuration (`loads`) and keeps the live one (`current`),
    /// answers for the servers, and takes a server's routes (`PATCH` — the fast close: counted in `patches`, the servers in
    /// the order written in `patched`). It can stop answering loads (`hang`) or the read of the servers (`deaf`), refuse
    /// every write of routes (`deny_patch`) or one write to a server (`fail_once`).
    struct Caddy { loads: Arc<Mutex<Vec<serde_json::Value>>>, current: Arc<Mutex<Option<serde_json::Value>>>, patches: Arc<AtomicUsize>, patched: Arc<Mutex<Vec<String>>>, hang: Arc<AtomicBool>, deaf: Arc<AtomicBool>, deny_patch: Arc<AtomicBool>, fail_once: Arc<Mutex<Option<String>>> }
    impl Caddy {
        fn n(&self) -> usize { self.loads.lock().unwrap().len() }
        fn last(&self) -> serde_json::Value { self.current.lock().unwrap().clone().unwrap() }
        /// Another process loads `cfg`.
        fn push(&self, cfg: serde_json::Value) { *self.current.lock().unwrap() = Some(cfg); }
        fn patches(&self) -> usize { self.patches.load(Ordering::SeqCst) }
    }

    async fn fake_caddy(dir: &Path) -> Caddy {
        use axum::response::IntoResponse;
        std::fs::create_dir_all(dir.join("run")).unwrap();
        let c = Caddy { loads: Default::default(), current: Default::default(), patches: Default::default(), patched: Default::default(), hang: Default::default(), deaf: Default::default(), deny_patch: Default::default(), fail_once: Default::default() };
        let (loads, current, patches, patched, hang, deaf, deny, once) = (c.loads.clone(), c.current.clone(), c.patches.clone(), c.patched.clone(), c.hang.clone(), c.deaf.clone(), c.deny_patch.clone(), c.fail_once.clone());
        let l = tokio::net::UnixListener::bind(dir.join("run/admin.sock")).unwrap();
        let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, body: axum::body::Bytes| {
            let (loads, current, patches, patched, hang, deaf, deny, once) = (loads.clone(), current.clone(), patches.clone(), patched.clone(), hang.clone(), deaf.clone(), deny.clone(), once.clone());
            async move {
                let path = uri.path().to_string();
                let refuse = || axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
                if path == "/load" {
                    if hang.load(Ordering::SeqCst) { std::future::pending::<()>().await; }
                    let cfg: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    loads.lock().unwrap().push(cfg.clone());
                    *current.lock().unwrap() = Some(cfg);
                    return axum::http::StatusCode::OK.into_response();
                }
                if path == "/config/apps/http/servers" {
                    if deaf.load(Ordering::SeqCst) { return refuse() }
                    return axum::Json(current.lock().unwrap().as_ref().map(|c| c["apps"]["http"]["servers"].clone()).unwrap_or_default()).into_response();
                }
                if let Some(name) = path.strip_prefix("/config/apps/http/servers/").and_then(|r| r.strip_suffix("/routes")) {
                    if method == axum::http::Method::PATCH {
                        if deny.load(Ordering::SeqCst) { return refuse() }
                        { let mut o = once.lock().unwrap(); if o.as_deref() == Some(name) { *o = None; return refuse() } }
                        let routes: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        if let Some(c) = current.lock().unwrap().as_mut() { c["apps"]["http"]["servers"][name]["routes"] = routes; }
                        patches.fetch_add(1, Ordering::SeqCst);
                        patched.lock().unwrap().push(name.to_string());
                        return axum::http::StatusCode::OK.into_response();
                    }
                }
                axum::http::StatusCode::OK.into_response()
            }
        });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        c
    }

    struct Guarded { s: Service, h: Arc<FakeIp>, fw: Arc<FakeIptables>, incus: Arc<Mutex<crate::tests::FakeIncus>> }

    /// A core in `mode` with a stand-in for `ip`, for `iptables` (no `DOCKER-USER` unless `docker_host` — then a Docker
    /// that answers too) and for Incus.
    async fn guarded(dir: &Path, mode: PanelGuard, docker_host: bool) -> Guarded {
        let mut s = crate::tests::test_service(dir, dir.join("incus.sock"));
        s.cfg = Arc::new(crate::config::Config { panel_guard: mode, ..(*s.cfg).clone() });
        let h = Arc::new(FakeIp::new(false, false, false));
        s.perimeter.panel.set_host(h.clone());
        let fw = Arc::new(if docker_host { FakeIptables::docker_host() } else { FakeIptables::default() });
        s.perimeter.set_fw_host(fw.clone());
        if docker_host { fake_docker(dir, None).await; }
        let incus: Arc<Mutex<crate::tests::FakeIncus>> = Default::default();
        crate::tests::fake_incus(dir, incus.clone()).await;
        Guarded { s, h, fw, incus }
    }
    fn closed_routes(cfg: &serde_json::Value) -> usize {
        cfg["apps"]["http"]["servers"].as_object().unwrap().values().flat_map(|s| s["routes"].as_array().unwrap().iter()).filter(|r| r["handle"][0]["status_code"] == 503).count()
    }
    fn events(s: &Service) -> Vec<String> { s.store.recent_events(50).unwrap().into_iter().rev().filter(|e| e.subject == "panel").map(|e| e.message).collect() }
    fn reason(s: &Service) -> String { s.perimeter.panel.loaded().unwrap().expect("closed").reason }

    /// The whole guard against the core with the rules missing (Docker not up yet): the first load of a process waits for
    /// its own firewall pass and probe; a first Open closes the panel at once through the admin API, and a Closed second
    /// probe opens it again; the watch follows the live edge; every change is an event.
    #[tokio::test]
    async fn under_enforce_the_edge_follows_the_evidence() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, false).await;
        let caddy = fake_caddy(d.path()).await;
        assert!(s.perimeter.firewall().is_none() && s.perimeter.panel.probe().is_none());
        // the first load: a firewall pass and a probe first — the probe is refused over a live link, so the panel is served
        s.reload_edge().await.unwrap();
        assert!(matches!(s.perimeter.firewall(), Some((FwState::Missing(_), _))));
        assert_eq!(s.perimeter.panel.probe().unwrap().0.verdict, Verdict::Closed);
        assert_eq!(h.probes.swap(0, Ordering::SeqCst), 2, "443 and the \"Agents\" port on the bridge address");
        assert_eq!((closed_routes(&caddy.last()), s.perimeter.panel.loaded()), (0, Some(None)));
        assert!(events(&s).is_empty(), "a first Closed is no news");
        // a first Open closes the panel at once; the second probe, after the rules, is refused: it opens again
        h.queue.lock().unwrap().extend([Answer::Connected, Answer::Connected]);
        s.panel_guard_pass().await;
        assert_eq!(h.probes.swap(0, Ordering::SeqCst), 4, "probed twice");
        assert_eq!((caddy.patches(), caddy.n(), closed_routes(&caddy.last())), (2, 2, 0), "closed by the admin API (Desktop and \"Agents\"), opened by a full load");
        let ev = events(&s);
        assert_eq!(ev.len(), 4, "{ev:?}");
        assert!(ev[0].starts_with("the check from the network of a workspace connected to the control panel (10.77.255.1:443, 10.77.255.1:8445)") && ev[0].contains("The core keeps the panel closed: the check from the network of a workspace connected") && ev[0].contains("Run sudo cloudd firewall — the core puts the rules in place anew") && !ev[0].contains("iptables -S"), "{}", ev[0]);
        assert!(ev[1].starts_with("the core has closed the control panel: the check from the network of a workspace connected") && ev[1].contains("replace the line CLOUDD_PANEL_GUARD=enforce with CLOUDD_PANEL_GUARD=report"), "{}", ev[1]);
        assert_eq!(ev[2..], ["the check from the network of a workspace: the control panel is closed to workspaces again", "the control panel is open again: there is confirmation that it is closed to the networks of workspaces"]);
        // it gets in twice: closed at once and kept closed; the fast-closed form is the rendered one, so no load follows
        h.answer_all(Answer::Connected);
        s.panel_guard_pass().await;
        let closed = s.perimeter.panel.loaded().unwrap().unwrap();
        assert_eq!((closed.causes.clone(), closed.reason.as_str()), (vec![Cause::Unconfirmed], "the check from the network of a workspace connected to the panel (10.77.255.1:443, 10.77.255.1:8445)"));
        assert_eq!((caddy.patches(), caddy.n(), closed_routes(&caddy.last())), (4, 2, 3), "the two Desktop scopes and \"Agents\"");
        let last = caddy.last();
        let bodies: Vec<serde_json::Value> = last["apps"]["http"]["servers"].as_object().unwrap().values().flat_map(|s| s["routes"].as_array().unwrap().iter()).filter(|r| r["handle"][0]["status_code"] == 503).map(|r| r["handle"][0]["body"].clone()).collect();
        assert_eq!(bodies, vec![serde_json::json!(closed_text(&closed)); 3]);
        assert_eq!(events(&s).len(), 6);
        // the same again: no change, nothing put twice, no event
        s.panel_guard_pass().await;
        assert_eq!((caddy.patches(), caddy.n(), events(&s).len()), (4, 2, 6));
        // another process (a `cloudd` command from the shell) loaded the edge with the panel served: the live edge is what
        // counts, and the panel is closed again
        { let served = caddy.loads.lock().unwrap()[0].clone(); caddy.push(served); }
        assert_eq!(s.edge.panel_closed_live().await.unwrap(), None);
        s.panel_guard_pass().await;
        assert_eq!(s.edge.panel_closed_live().await.unwrap(), Some(closed_text(&closed)));
        // the link not proven (no ARP answer, no ping, only timeouts) and the rules not confirmed: closed, for that reason
        h.answer_all(Answer::Timeout);
        *h.arp.lock().unwrap() = false;
        *h.ping.lock().unwrap() = Some(false);
        let n = caddy.n();
        s.panel_guard_pass().await;
        let r = reason(&s);
        assert!(r.starts_with("the firewall rules are not in place: there is no DOCKER-USER chain") && r.contains("the link of the check's network to the server is not confirmed"), "{r}");
        assert_eq!((caddy.n(), s.edge.panel_closed_live().await.unwrap()), (n + 1, Some(closed_text(&s.perimeter.panel.loaded().unwrap().unwrap()))), "the text follows the reason");
        let ev = events(&s);
        assert!(ev.last().unwrap().contains("The core keeps the panel closed: the firewall rules are not in place"), "it says what the core does: {}", ev.last().unwrap());
        // refused again: served, and said so
        *h.arp.lock().unwrap() = true;
        h.answer_all(Answer::Refused);
        s.panel_guard_pass().await;
        assert_eq!((closed_routes(&caddy.last()), s.perimeter.panel.loaded()), (0, Some(None)));
        assert_eq!(events(&s)[events(&s).len() - 2..], ["the check from the network of a workspace: the control panel is closed to workspaces again", "the control panel is open again: there is confirmation that it is closed to the networks of workspaces"]);
        // what the owner sees
        let v = s.perimeter_view().await["panel_guard"].clone();
        assert_eq!((v["mode"].clone(), v["firewall"]["state"].clone(), v["probe"]["verdict"].clone(), v["served"].clone(), v["edge"].clone()), (serde_json::json!("enforce"), serde_json::json!("missing"), serde_json::json!("closed"), serde_json::json!(true), serde_json::json!("served")));
        assert_eq!((v["probe"]["answers"][0].clone(), v["probe"]["listening"].clone(), v["probe"]["arp"].clone()), (serde_json::json!({ "to": "10.77.255.1:443", "answer": "refused", "target": "published", "detect_only": false, "listening": true }), serde_json::json!(["10.77.255.1:443", "10.77.255.1:8445"]), serde_json::json!(true)));
        assert!(v["checked_at"].is_string() && v["closed_reason"].is_null());
        // what a process that made no pass of its own reads (`cloudd exposure` from the shell)
        let d2 = tempfile::tempdir().unwrap();
        let Guarded { s: cli, .. } = guarded(d2.path(), PanelGuard::Enforce, false).await;
        assert_eq!(cli.panel_guard_facts().unwrap(), crate::exposure::PanelGuardFacts { enforce: true, ..Default::default() }, "nothing written yet");
        h.answer_all(Answer::Connected);
        s.panel_guard_pass().await;
        let core = s.panel_guard_facts().unwrap();
        assert!(matches!(&core.probe, Some(Verdict::Open(_, k)) if *k == [Opened::PublishedPort]));
        let mut cli = cli;
        cli.store = s.store.clone();
        let seen = cli.panel_guard_facts().unwrap();
        assert_eq!((seen.firewall, seen.probe, seen.seen_at.is_some()), (core.firewall, core.probe, true));
    }

    /// The rules in place (a stand-in `iptables` with `DOCKER-USER`) and a probe that cannot tell: the panel is served,
    /// end to end; then evidence that has grown old closes it, and fresh evidence opens it again.
    #[tokio::test]
    async fn with_the_rules_in_place_the_panel_is_served_and_old_evidence_is_none() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, fw, .. } = guarded(d.path(), PanelGuard::Enforce, true).await;
        let caddy = fake_caddy(d.path()).await;
        *h.arp.lock().unwrap() = false;
        *h.ping.lock().unwrap() = Some(false);
        h.answer_all(Answer::Timeout);
        s.reload_edge().await.unwrap();
        assert_eq!(s.perimeter.firewall().unwrap().0, FwState::Ok);
        assert!(fw.rules("DOCKER-USER").iter().any(|r| r.ends_with("-j CLOUDOS-CTL-FWD")), "{:?}", fw.rules("DOCKER-USER"));
        assert_eq!(s.perimeter.panel.probe().unwrap().0.verdict.kind(), "unknown");
        assert_eq!((closed_routes(&caddy.last()), s.panel_decision()), (0, None), "the rules are confirmed in place");
        // nothing has looked for more than five minutes: the Ok state is no evidence, the panel closes on the next look
        s.perimeter.age_firewall(Duration::from_secs(301));
        let c = s.panel_decision().unwrap();
        assert!(c.reason.starts_with("the firewall rules have not been checked since ") && c.causes == [Cause::Unconfirmed], "{c:?}");
        // a fresh pass: the rules are confirmed again, and a refused probe ages the same way
        h.answer_all(Answer::Refused);
        *h.arp.lock().unwrap() = true;
        let started = Instant::now();
        assert_eq!(s.perimeter_watch_step(started).await, SLOW, "settled");
        assert_eq!(s.panel_decision(), None);
        s.perimeter.age_firewall(Duration::from_secs(400));
        s.perimeter.panel.age_probe(Duration::from_secs(400));
        assert!(s.panel_decision().unwrap().reason.contains("there has been no check from the network of a workspace since "));
        // and that closes the panel: any edge load (an app installed, a preview) renders with the decision as it is
        assert_eq!(closed_routes(&caddy.last()), 0);
        s.reload_edge().await.unwrap();
        assert_eq!(closed_routes(&caddy.last()), 3);
        assert!(reason(&s).starts_with("the firewall rules have not been checked since "), "{}", reason(&s));
    }

    /// The watch, one supervised iteration at a time: it closes the panel and opens it again; a panic or a hang inside an
    /// iteration ends that iteration only; a probe that never ends is cut at its own bound.
    #[tokio::test]
    async fn the_watch_closes_reopens_and_survives_a_panic_and_a_hang() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, true).await;
        let caddy = fake_caddy(d.path()).await;
        s.reload_edge().await.unwrap();
        let started = Instant::now();
        assert_eq!(closed_routes(&caddy.last()), 0);
        // the probe gets in although the rules are in place: closed, and the advice is what stands above them
        h.answer_all(Answer::Connected);
        assert_eq!(s.perimeter_watch_step(started).await, FAST);
        assert_eq!(closed_routes(&caddy.last()), 3);
        let closed = s.perimeter.panel.loaded().unwrap().unwrap();
        assert_eq!(closed.causes, [Cause::Reachable]);
        assert!(closed_text(&closed).contains("sudo iptables -S FORWARD") && events(&s)[0].contains("sudo iptables -S DOCKER-USER"));
        // refused again: served
        h.answer_all(Answer::Refused);
        assert_eq!(s.perimeter_watch_step(started).await, SLOW);
        assert_eq!(closed_routes(&caddy.last()), 0);
        // a panic inside the iteration: logged, the watch goes on, the next iteration works
        h.panic.store(true, Ordering::SeqCst);
        assert_eq!(s.perimeter_watch_step(started).await, SLOW, "the state of the last good pass decides the sleep");
        h.panic.store(false, Ordering::SeqCst);
        h.answer_all(Answer::Connected);
        s.perimeter_watch_step(started).await;
        assert_eq!(closed_routes(&caddy.last()), 3, "closed by the iteration after the panic");
        h.answer_all(Answer::Refused);
        s.perimeter_watch_step(started).await;
        // a probe that never ends: the pass is cut at the probe's bound, and the iteration ends by itself
        h.hang.store(true, Ordering::SeqCst);
        let t = Instant::now();
        s.perimeter_watch_step(started).await;
        assert!(t.elapsed() >= PROBE_WAIT && t.elapsed() < ITERATION_WAIT, "{:?}", t.elapsed());
        assert!(matches!(&s.perimeter.panel.probe().unwrap().0.verdict, Verdict::Unknown(why) if why.starts_with("the check did not fit into")));
        h.hang.store(false, Ordering::SeqCst);
        // the probe's lock held elsewhere in the process: the pass waits its bound, skips the probe, and the iteration ends
        let held = s.perimeter.panel.hold().await;
        let before = s.perimeter.panel.probe().unwrap().1;
        let t = Instant::now();
        s.perimeter_watch_step(started).await;
        assert!(t.elapsed() >= LOCK_WAIT && t.elapsed() < ITERATION_WAIT, "{:?}", t.elapsed());
        assert_eq!(s.perimeter.panel.probe().unwrap().1, before, "no probe recorded by the skipped pass");
        drop(held);
        assert_eq!(s.perimeter_watch_step(started).await, SLOW, "the next one probes again");
        // what supervises an iteration: a panic and a hang end it, the value of one that ends comes through
        assert_eq!(supervised(async { 7 }, Duration::from_secs(1)).await, Some(7));
        assert_eq!(supervised(async { panic!("an invented failure inside the probe") }, Duration::from_secs(1)).await, None::<u8>);
        let t = Instant::now();
        assert_eq!(supervised(std::future::pending::<u8>(), Duration::from_millis(300)).await, None);
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    /// The fast close needs neither Docker nor Incus nor a full load: with Docker silent and the edge taking no load, a
    /// first Open still closes the panel within the iteration. Only when the admin API refuses the close too is the
    /// panel left served — said once, however many iterations it lasts.
    #[tokio::test]
    async fn the_fast_close_holds_when_docker_hangs_and_the_full_load_fails() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, true).await;
        let caddy = fake_caddy(d.path()).await;
        s.reload_edge().await.unwrap();
        // a Docker that takes the connection and never answers
        let _ = std::fs::remove_file(d.path().join("docker.sock"));
        let l = tokio::net::UnixListener::bind(d.path().join("docker.sock")).unwrap();
        tokio::spawn(async move { let mut held = Vec::new(); while let Ok((c, _)) = l.accept().await { held.push(c); } });
        caddy.hang.store(true, Ordering::SeqCst);
        h.answer_all(Answer::Connected);
        let (t, started) = (Instant::now(), Instant::now());
        s.perimeter_watch_step(started).await;
        assert!(t.elapsed() < ITERATION_WAIT, "{:?}", t.elapsed());
        assert_eq!((closed_routes(&caddy.last()), caddy.n()), (3, 1), "closed through the admin API; no load went through");
        assert!(matches!(s.perimeter.firewall(), Some((FwState::Missing(why), _)) if why.contains("Docker did not answer the request for the list of networks")), "{:?}", s.perimeter.firewall());
        assert!(!events(&s).iter().any(|e| e.starts_with("the core could not close")));
        // the admin API refuses the close as well: served against a "closed" decision — one event over two iterations
        caddy.push(caddy.loads.lock().unwrap()[0].clone());
        caddy.deny_patch.store(true, Ordering::SeqCst);
        s.perimeter_watch_step(started).await;
        s.perimeter_watch_step(started).await;
        assert_eq!(closed_routes(&caddy.last()), 0);
        let failed: Vec<String> = events(&s).into_iter().filter(|e| e.starts_with("the core could not close the control panel")).collect();
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("edge did not take the configuration in 1 s") && failed[0].contains("stays open") && failed[0].contains("tries again at every check"), "{}", failed[0]);
        // the admin API takes it again: closed at the next iteration
        caddy.deny_patch.store(false, Ordering::SeqCst);
        s.perimeter_watch_step(started).await;
        assert_eq!(closed_routes(&caddy.last()), 3);
    }

    /// Both forms of a closed panel read as closed: the rendered one and the one the fast close makes from a served
    /// configuration — the same routes; a second fast close puts nothing twice.
    #[tokio::test]
    async fn the_fast_close_makes_the_rendered_form_and_is_not_stacked() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, .. } = guarded(d.path(), PanelGuard::Report, false).await;
        let caddy = fake_caddy(d.path()).await;
        let text = closed_text(&Closed { causes: vec![Cause::Unconfirmed], reason: "x".into() });
        caddy.push(EdgeCaddyFixture::render(Some(&text)));
        assert_eq!(s.edge.panel_closed_live().await.unwrap(), Some(text.clone()), "rendered");
        caddy.push(EdgeCaddyFixture::render(None));
        assert_eq!(s.edge.panel_closed_live().await.unwrap(), None);
        assert_eq!(s.edge.close_control_plane(&text).await.unwrap(), 2, "Desktop and \"Agents\"");
        assert_eq!(s.edge.panel_closed_live().await.unwrap(), Some(text.clone()), "fast-closed");
        assert_eq!(caddy.last(), EdgeCaddyFixture::render(Some(&text)), "the same as rendered");
        assert_eq!((s.edge.close_control_plane(&text).await.unwrap(), caddy.patches()), (0, 2), "not stacked");
        // another reason: the text is replaced where it stands
        let other = closed_text(&Closed { causes: vec![Cause::OldEdge], reason: "y".into() });
        assert_eq!(s.edge.close_control_plane(&other).await.unwrap(), 2);
        assert_eq!(caddy.last(), EdgeCaddyFixture::render(Some(&other)));
        assert_eq!(caddy.patched.lock().unwrap()[..2], ["desktop", "agents"], "Desktop first: it carries the core's API");
        // closed is closed everywhere: one server written and the other not is not closed
        let (open, closed) = (EdgeCaddyFixture::render(None), EdgeCaddyFixture::render(Some(&text)));
        let servers = |c: &serde_json::Value| c["apps"]["http"]["servers"].clone();
        assert_eq!(crate::caddy::closed_everywhere(&servers(&closed)), Some(text.clone()));
        assert_eq!(crate::caddy::closed_everywhere(&servers(&open)), None);
        for half in ["desktop", "agents"] {
            let mut part = servers(&closed);
            part[half] = servers(&open)[half].clone();
            assert_eq!(crate::caddy::closed_everywhere(&part), None, "only the other one closed: {half} is served");
        }
        let mut mixed = servers(&closed);
        mixed["agents"] = servers(&EdgeCaddyFixture::render(Some(&other)))["agents"].clone();
        assert_eq!(crate::caddy::closed_everywhere(&mixed), None, "two texts: a close cut halfway between two reasons");
        assert_eq!(crate::caddy::closed_everywhere(&serde_json::json!({})), None, "no servers: nothing is closed");
    }

    /// A fast close cut halfway — the Desktop write refused, or the "Agents" one after it — is not taken for a closed
    /// panel, and while the decision is "closed" every iteration tries again, whatever the reason for closing (here: the
    /// rules missing and a probe that cannot tell) and whether or not it changed. One event per streak.
    #[tokio::test]
    async fn a_fast_close_cut_halfway_is_tried_again_every_iteration() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, false).await;
        let caddy = fake_caddy(d.path()).await;
        s.reload_edge().await.unwrap();
        let started = Instant::now();
        let not_proven = |h: &FakeIp| { h.answer_all(Answer::Timeout); *h.arp.lock().unwrap() = false; *h.ping.lock().unwrap() = Some(false); };
        let closing_failed = |s: &Service| events(s).into_iter().filter(|e| e.starts_with("the core could not close")).count();
        not_proven(&h);
        caddy.hang.store(true, Ordering::SeqCst);
        *caddy.fail_once.lock().unwrap() = Some("desktop".into());
        s.perimeter_watch_step(started).await;
        assert_eq!((s.edge.panel_closed_live().await.unwrap(), caddy.patches(), closing_failed(&s)), (None, 0, 1), "the Desktop write refused, nothing else written; said");
        s.perimeter_watch_step(started).await;
        assert!(s.edge.panel_closed_live().await.unwrap().is_some(), "tried again with the same reason, and closed");
        assert_eq!((caddy.patched.lock().unwrap().clone(), closing_failed(&s)), (vec!["desktop".to_string(), "agents".to_string()], 1));
        // open again, then a close cut after Desktop: the core's API is closed, "Agents" not — not closed, tried again
        caddy.hang.store(false, Ordering::SeqCst);
        *h.arp.lock().unwrap() = true;
        h.answer_all(Answer::Refused);
        s.perimeter_watch_step(started).await;
        assert_eq!(s.edge.panel_closed_live().await.unwrap(), None);
        not_proven(&h);
        caddy.hang.store(true, Ordering::SeqCst);
        *caddy.fail_once.lock().unwrap() = Some("agents".into());
        s.perimeter_watch_step(started).await;
        let live = caddy.last();
        assert_eq!((closed_routes(&serde_json::json!({ "apps": { "http": { "servers": { "desktop": live["apps"]["http"]["servers"]["desktop"].clone() } } } })), s.edge.panel_closed_live().await.unwrap()), (2, None), "Desktop closed, \"Agents\" not");
        assert_eq!(closing_failed(&s), 2, "a new streak");
        s.perimeter_watch_step(started).await;
        assert!(s.edge.panel_closed_live().await.unwrap().is_some());
    }

    /// While the decision is "served", a 503 of the guard on the live edge goes, whatever the mode: one left by an earlier
    /// process under `enforce`. When the admin API does not answer, the guard goes by what it loaded itself.
    #[tokio::test]
    async fn a_leftover_503_goes_in_every_mode_and_a_deaf_admin_api_falls_back_to_what_was_put() {
        let leftover = EdgeCaddyFixture::render(Some(&closed_text(&Closed { causes: vec![Cause::Unconfirmed], reason: "left by an earlier process".into() })));
        for mode in [PanelGuard::Off, PanelGuard::Report] {
            let d = tempfile::tempdir().unwrap();
            let Guarded { s, .. } = guarded(d.path(), mode, false).await;
            let caddy = fake_caddy(d.path()).await;
            caddy.push(leftover.clone());
            assert!(s.edge.panel_closed_live().await.unwrap().is_some());
            s.panel_guard_pass().await;
            assert_eq!((caddy.n(), closed_routes(&caddy.last())), (1, 0), "{mode:?}");
            s.panel_guard_pass().await;
            assert_eq!(caddy.n(), 1, "{mode:?}: once is enough");
        }
        // enforce, the admin API does not answer the read: the guard compares with what it put there itself
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, false).await;
        let caddy = fake_caddy(d.path()).await;
        s.reload_edge().await.unwrap();
        h.answer_all(Answer::Connected);
        s.panel_guard_pass().await;
        assert_eq!((closed_routes(&caddy.last()), s.perimeter.panel.loaded().unwrap().is_some()), (3, true));
        caddy.deaf.store(true, Ordering::SeqCst);
        assert!(tokio::time::timeout(ADMIN_WAIT, s.edge.panel_closed_live()).await.map(|r| r.is_err()).unwrap_or(true));
        h.answer_all(Answer::Refused);
        let n = caddy.n();
        s.panel_guard_pass().await;
        assert_eq!((caddy.n(), closed_routes(&caddy.last())), (n + 1, 0), "closed by this process, to be served: reloaded");
        s.panel_guard_pass().await;
        assert_eq!(caddy.n(), n + 1, "served by this process already: nothing to do");
    }

    /// The render the tests above load as "left by another process".
    struct EdgeCaddyFixture;
    impl EdgeCaddyFixture {
        fn render(panel_closed: Option<&str>) -> serde_json::Value {
            crate::caddy::EdgeCaddy::render(&crate::caddy::EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "y", coder_upstream: "z", coder_port: 8444, agents_port: 8445, apps: &[], previews: &[], tls_internal: true, admin_listen: "unix//run/admin.sock", deny_ranges: &[], allow_ips: &[], panel_closed })
        }
    }

    /// At boot Docker is late (no `DOCKER-USER`) and the edge is not up: every connect from the probe network is refused
    /// because nobody listens. That is no evidence, so the panel stays closed; once the ports are live and the probe
    /// network is still refused, it is served.
    #[tokio::test]
    async fn at_boot_a_refusal_from_a_port_nobody_listens_on_is_no_evidence() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, false).await;
        let caddy = fake_caddy(d.path()).await;
        *h.silent.lock().unwrap() = vec!["*:443".into(), "*:8445".into()];
        s.reload_edge().await.unwrap();
        assert_eq!(s.perimeter.panel.probe().unwrap().0.verdict, Verdict::Unknown("the panel does not listen on its ports now (443, 8445) — there is nothing to check".into()));
        let r = reason(&s);
        assert!(r.starts_with("the firewall rules are not in place: there is no DOCKER-USER chain") && r.ends_with("the panel does not listen on its ports now (443, 8445) — there is nothing to check"), "{r}");
        assert_eq!(closed_routes(&caddy.last()), 3);
        let v = s.panel_guard_view();
        assert_eq!((v["probe"]["listening"].clone(), v["probe"]["answers"][0].clone()), (serde_json::json!([]), serde_json::json!({ "to": "10.77.255.1:443", "answer": "refused", "target": "published", "detect_only": false, "listening": false })));
        // the edge is up, the probe network still refused: evidence now
        h.silent.lock().unwrap().clear();
        s.panel_guard_pass().await;
        assert_eq!(s.perimeter.panel.probe().unwrap().0.verdict, Verdict::Closed);
        assert_eq!((caddy.n(), closed_routes(&caddy.last())), (2, 0));
    }

    /// The probe's network is Incus's: without an answer from Incus there is no probe (no bare veth instead); `off` takes
    /// the namespace, the pair and the Incus network away, once.
    #[tokio::test]
    async fn the_probes_network_is_an_incus_bridge_and_off_takes_it_away_once() {
        let d = tempfile::tempdir().unwrap();
        let mut s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        s.cfg = Arc::new(crate::config::Config { panel_guard: PanelGuard::Enforce, ..(*s.cfg).clone() });
        let h = Arc::new(FakeIp::new(false, false, false));
        s.perimeter.panel.set_host(h.clone());
        let p = s.panel_probe().await;
        assert!(matches!(&p.verdict, Verdict::Unknown(why) if why.starts_with("Incus did not create the check's network net-_canary")), "{:?}", p.verdict);
        assert!(h.log().is_empty() && h.probes.load(Ordering::SeqCst) == 0, "nothing made, nothing probed");
        // Incus answers, but the interface of that name is not its own (made by hand, or by the lab): no probe, and the
        // owner is told what to remove
        let incus: Arc<Mutex<crate::tests::FakeIncus>> = Default::default();
        incus.lock().unwrap().unmanaged = vec![BRIDGE.into()];
        crate::tests::fake_incus(d.path(), incus.clone()).await;
        let p = s.panel_probe().await;
        assert!(matches!(&p.verdict, Verdict::Unknown(why) if why.starts_with("the server has an interface net-_canary, but it is not an Incus network") && why.contains("sudo ip link del net-_canary")), "{:?}", p.verdict);
        assert!(h.log().is_empty());
        // Incus's own: the namespace goes on it
        incus.lock().unwrap().unmanaged.clear();
        assert_eq!(s.panel_probe().await.verdict, Verdict::Closed);
        assert!(h.log().contains(&"link set dev canary-port master net-_canary".to_string()));
        // the lab's entry refuses to run outside a user namespace of its own
        assert!(initial_uid_map("         0          0 4294967295\n") && !initial_uid_map("         0       1000          1\n"));
        // off: everything goes, once
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, incus, .. } = guarded(d.path(), PanelGuard::Off, false).await;
        *h.st.lock().unwrap() = (true, true, true);
        s.panel_guard_pass().await;
        assert_eq!(h.log(), ["netns list", "link show dev canary-port", "-n cloudos-canary link show dev eth0", "link del dev canary-port", "netns del cloudos-canary"].map(String::from));
        assert_eq!(incus.lock().unwrap().execs, vec![("network".to_string(), vec!["DELETE".to_string(), "/1.0/networks/net-_canary".to_string()])]);
        *h.st.lock().unwrap() = (true, true, true);
        s.panel_guard_pass().await;
        assert!(h.log().is_empty() && incus.lock().unwrap().execs.len() == 1, "once");
        assert_eq!(h.probes.load(Ordering::SeqCst), 0);
        assert!(s.perimeter.panel.probe().is_none() && s.panel_guard_facts().is_none() && s.panel_decision().is_none());
        assert_eq!(s.panel_guard_view()["mode"], serde_json::json!("off"));
    }

    /// The detection-only targets come from the edge container's own addresses on its Docker networks and, while an old
    /// edge needs them, the core's listeners on the Docker bridge; any of them that lets the probe in shows the panel open.
    #[tokio::test]
    async fn the_detection_targets_are_the_edge_containers_addresses_and_the_bridge_listeners() {
        let d = tempfile::tempdir().unwrap();
        // the probe alone, not an edge load: a look at the edge by `perimeter_sync` would install the "Agents" unit
        let edge = serde_json::json!({ "Id": "e", "State": { "Running": true, "Pid": 0 }, "Mounts": [], "Config": { "Labels": {} },
            "NetworkSettings": { "Networks": { "coder-net": { "IPAddress": "172.18.0.5", "IPPrefixLen": 16 }, "gitea-net": { "IPAddress": "172.19.0.3", "IPPrefixLen": 16 }, "v6only": { "IPAddress": "" } } } });
        fake_docker(d.path(), Some(edge)).await;
        let mut s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        s.cfg = Arc::new(crate::config::Config { panel_guard: PanelGuard::Enforce, edge_bridge_listen: "172.17.0.1:7100".into(), edge_agents_bridge_listen: "172.17.0.1:7300".into(), ..(*s.cfg).clone() });
        let h = Arc::new(FakeIp::new(false, false, false));
        s.perimeter.panel.set_host(h.clone());
        crate::tests::fake_incus(d.path(), Default::default()).await;
        let p = s.panel_probe().await;
        let detect: Vec<&str> = p.answers.iter().filter(|r| r.target == Target::Detect(Opened::EdgeContainer)).map(|r| r.to.as_str()).collect();
        assert_eq!(detect, ["172.18.0.5:443", "172.18.0.5:8445", "172.19.0.3:443", "172.19.0.3:8445"]);
        assert_eq!(p.verdict, Verdict::Closed);
        s.perimeter.bridge.send_replace(true);
        h.by_addr.lock().unwrap().insert("172.17.0.1".into(), Answer::Connected);
        let p = s.panel_probe().await;
        assert_eq!(p.verdict, Verdict::Open("172.17.0.1:7100, 172.17.0.1:7300".into(), vec![Opened::BridgeListener]), "the core's own listener on the Docker bridge");
        let advice_now = advice_all(&panel_closed_reason(PanelGuard::Enforce, None, Some(Aged { value: &p.verdict, at: "", age: Duration::ZERO })).unwrap().causes);
        assert!(advice_now.contains("sudo cloudd edge-migrate"), "{advice_now}");
        assert!(h.asked.lock().unwrap().iter().all(|t| t.starts_with("10.77.255.1:")), "liveness is asked for evidence targets only");
    }

    /// `report` probes, records and tells, and never closes the panel.
    #[tokio::test]
    async fn report_never_closes_the_panel() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Report, false).await;
        let caddy = fake_caddy(d.path()).await;
        h.answer_all(Answer::Connected);
        s.reload_edge().await.unwrap();
        assert_eq!(h.probes.load(Ordering::SeqCst), 0, "report: the load does not wait for a probe");
        s.panel_guard_pass().await;
        assert_eq!(s.perimeter.panel.probe().unwrap().0.verdict.kind(), "open");
        assert_eq!((caddy.n(), closed_routes(&caddy.last())), (1, 0));
        let ev = events(&s);
        assert_eq!(ev.len(), 1);
        assert!(ev[0].contains("In the report mode the guard does not close the panel"), "{}", ev[0]);
        assert_eq!(s.panel_guard_view()["served"], serde_json::json!(true));
    }

    /// The core's pass and a `cloudd firewall` from the shell take turns on the probe's network: here the other one is a
    /// real second process (this test binary, running `helper_holds_the_probes_network`). One that cannot have the network
    /// within the bound says so instead of racing on `ip netns add`.
    #[tokio::test]
    async fn two_processes_take_turns_on_the_probes_network() {
        let d = tempfile::tempdir().unwrap();
        let Guarded { s, h, .. } = guarded(d.path(), PanelGuard::Enforce, false).await;
        std::fs::create_dir_all(&s.cfg.state_dir).unwrap();
        let lock = s.cfg.state_dir.join(LOCK_FILE);
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["panelguard::tests::helper_holds_the_probes_network", "--exact", "--test-threads=1", "--quiet"])
            .env("CLOUDD_TEST_HOLD_LOCK", &lock).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let held = lock.with_extension("held");
        let t = Instant::now();
        while !held.exists() { assert!(t.elapsed() < Duration::from_secs(20), "the other process never took the lock"); tokio::time::sleep(Duration::from_millis(20)).await; }
        let t = Instant::now();
        let p = s.panel_probe().await;
        assert!(matches!(&p.verdict, Verdict::Unknown(why) if why.starts_with("the check's network has been busy with another process")), "{:?}", p.verdict);
        assert!(t.elapsed() >= LOCK_WAIT && h.log().is_empty(), "it waited, and made nothing");
        // the other process is done: the network is ours
        std::fs::write(lock.with_extension("release"), b"").unwrap();
        assert!(other.wait().unwrap().success());
        assert_eq!(s.panel_probe().await.verdict, Verdict::Closed);
    }

    /// Not a check of its own: the other process of `two_processes_take_turns_on_the_probes_network`. Only with the
    /// variable set does it take the lock on the probe's network, say so, and hold it until it is told to let go.
    #[test]
    fn helper_holds_the_probes_network() {
        let Ok(path) = std::env::var("CLOUDD_TEST_HOLD_LOCK") else { return };
        let path = std::path::PathBuf::from(path);
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let f = rt.block_on(link_lock(&path, Duration::from_secs(5))).unwrap();
        std::fs::write(path.with_extension("held"), b"").unwrap();
        let t = Instant::now();
        while !path.with_extension("release").exists() && t.elapsed() < Duration::from_secs(20) { std::thread::sleep(Duration::from_millis(20)); }
        drop(f);
    }

    /// The bounds keep their relation on the values a server runs with: every path of an iteration — closing, closing and
    /// confirming, reopening — fits its bound with a minute to spare; a probe pass has room for its parts; the Docker list
    /// fits inside a firewall pass.
    #[test]
    fn one_iteration_fits_its_bound() {
        let (closing, confirming, reopening) = iteration_paths(REAL_FIREWALL_WAIT, REAL_LOCK_WAIT, REAL_PROBE_WAIT, REAL_ADMIN_WAIT, REAL_RELOAD_WAIT);
        assert_eq!((closing.as_secs(), confirming.as_secs(), reopening.as_secs()), (85, 225, 145));
        for path in [closing, confirming, reopening] { assert!(path + Duration::from_secs(60) <= REAL_ITERATION_WAIT, "{path:?}"); }
        assert!(REAL_LOCK_WAIT + REAL_INCUS_WAIT + REAL_DOCKER_WAIT + 2 * LIVE_WAIT + CONNECT_WAIT + Duration::from_secs(5) <= REAL_PROBE_WAIT);
        assert!(REAL_DOCKER_WAIT < REAL_FIREWALL_WAIT && REAL_ADMIN_WAIT < REAL_RELOAD_WAIT);
        // and the tests' shorter ones keep it too
        let (a, b, c) = iteration_paths(FIREWALL_WAIT, LOCK_WAIT, PROBE_WAIT, ADMIN_WAIT, RELOAD_WAIT);
        assert!(a.max(b).max(c) < ITERATION_WAIT);
    }

    /// An edge load does not wait for a hung Incus, and a preview it cannot place gets its own error page.
    #[tokio::test]
    async fn a_hung_incus_does_not_hold_an_edge_load() {
        use axum::response::IntoResponse;
        let d = tempfile::tempdir().unwrap();
        let mut s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let caddy = fake_caddy(d.path()).await;
        crate::tests::add_project(&s, "alpha", 3);
        s.store.put_previews(&[crate::model::Preview { project: "alpha".into(), port: 5173, edge_port: 8460, created_at: String::new() }]).unwrap();
        // an Incus that answers: the workspace's address
        let l = tokio::net::UnixListener::bind(d.path().join("incus.sock")).unwrap();
        let app = axum::Router::new().fallback(|| async {
            axum::Json(serde_json::json!({ "type": "sync", "status_code": 200, "metadata": [{ "name": "ws-admin-alpha", "status": "Running", "state": { "network": { "eth0": { "addresses": [{ "family": "inet", "address": "10.77.3.17" }] } } } }] })).into_response()
        });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        s.reload_edge().await.unwrap();
        let dial = |c: &serde_json::Value| c["apps"]["http"]["servers"]["preview-alpha-5173"]["routes"][0]["handle"][1]["upstreams"][0]["dial"].clone();
        assert_eq!(dial(&caddy.last()), serde_json::json!("10.77.3.17:5173"));
        // an Incus that takes the connection and never answers
        let hung = d.path().join("hung.sock");
        let l = tokio::net::UnixListener::bind(&hung).unwrap();
        tokio::spawn(async move { let mut held = Vec::new(); while let Ok((c, _)) = l.accept().await { held.push(c); } });
        s.incus = crate::incus::Incus::new(hung.clone());
        let t = Instant::now();
        tokio::time::timeout(Duration::from_secs(5), s.reload_edge()).await.expect("the load ends by itself").unwrap();
        assert!(t.elapsed() >= INCUS_WAIT, "{:?}", t.elapsed());
        assert_eq!((caddy.n(), dial(&caddy.last())), (2, serde_json::json!("127.0.0.1:9")), "the preview's own error page: an address from before could be another project's by now");
    }

    /// The probe's network can be nobody's: index 255 is never handed out, and `_canary` is no valid project name.
    #[test]
    fn no_project_gets_the_probes_subnet_or_its_name() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::store::Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
        for i in 1..=254u8 {
            let idx = s.next_subnet_index().unwrap();
            assert_eq!(idx, i);
            s.upsert_project(&crate::model::ProjectState { name: format!("p{i}"), subnet_index: idx, coder_workspace_id: None, spec: serde_yaml_ng::from_str(&format!("project: p{i}")).unwrap(), created_at: crate::store::now() }).unwrap();
        }
        assert!(s.next_subnet_index().is_err(), "254 projects: none left — 255 is never one of them");
        assert!(crate::service::validate_name(CANARY).is_err() && crate::service::validate_name("canary").is_ok());
        let st = crate::model::ProjectState { name: CANARY.into(), subnet_index: 255, coder_workspace_id: None, spec: serde_yaml_ng::from_str("project: x").unwrap(), created_at: String::new() };
        assert_eq!(st.incus_network(), BRIDGE, "named as a project's bridge would be");
        assert!(crate::wsnet::has_bridge(CANARY) && crate::wsnet::iface_ok(BRIDGE) && crate::wsnet::iface_ok(PORT_END) && !PORT_END.starts_with("net-"));
    }

    /// A new installation gets `enforce`, under the same condition as the loopback key; an existing one keeps what it has
    /// (unset: report). The variable is documented with the other switches.
    #[test]
    fn a_fresh_install_turns_the_panel_guard_on() {
        let install = include_str!("../../bootstrap/install.sh");
        let line = install.lines().find(|l| l.contains("CLOUDD_PANEL_GUARD")).expect("the installer writes the panel guard");
        assert_eq!(line.trim(), "if [[ ! -e \"$STATE/cloudd.db\" ]] && ! grep -q '^CLOUDD_PANEL_GUARD=' \"$ENV_FILE\" 2>/dev/null; then env_set \"$ENV_FILE\" CLOUDD_PANEL_GUARD enforce; fi");
        let loopback = install.lines().find(|l| l.contains("env_set \"$ENV_FILE\" CLOUDD_LOOPBACK_KEY enforce")).unwrap();
        assert_eq!(line.trim().split(" then ").next().unwrap().replace("PANEL_GUARD", "LOOPBACK_KEY"), loopback.trim().split(" then ").next().unwrap(), "the same condition as the loopback key");
        // run it: a new installation, one with a database, one that has set it already
        let d = tempfile::tempdir().unwrap();
        let run = |db: bool, set: Option<&str>| {
            let state = d.path().join(format!("s{}{}", db, set.is_some()));
            std::fs::create_dir_all(&state).unwrap();
            if db { std::fs::write(state.join("cloudd.db"), b"").unwrap(); }
            let env = state.join("cloudd.env");
            std::fs::write(&env, set.map(|v| format!("CLOUDD_PANEL_GUARD={v}\n")).unwrap_or_default()).unwrap();
            let script = format!("set -Eeuo pipefail\nenv_set() {{ printf '%s=%s\\n' \"$2\" \"$3\" >> \"$1\"; }}\nSTATE='{}'\nENV_FILE='{}'\n{line}\n", state.display(), env.display());
            let out = std::process::Command::new("bash").args(["--noprofile", "--norc", "-c", &script]).env_clear().env("PATH", "/usr/bin:/bin").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            std::fs::read_to_string(&env).unwrap()
        };
        assert_eq!(run(false, None), "CLOUDD_PANEL_GUARD=enforce\n");
        assert_eq!(run(true, None), "", "an existing installation: report until the owner turns it on");
        assert_eq!(run(false, Some("report")), "CLOUDD_PANEL_GUARD=report\n", "the owner's word stands");
        let example = include_str!("../../bootstrap/cloudd.env.example");
        assert!(example.contains("# CLOUDD_PANEL_GUARD=report") && example.contains("enforce") && example.contains("sudo cloudd firewall") && example.contains("Incus"));
    }
}
