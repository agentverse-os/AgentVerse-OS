//! Workspace network: what may leave a project's bridge, and the gates' own way out.
//!
//! The opponent is code with root inside one workspace. Until now forwarding from a project bridge went anywhere but other
//! project bridges and the panel: into the tailnet (as the server itself — the bridge masquerades), the local network,
//! Komodo, the published ports of other projects' apps.
//!
//! **One table of ours.** The rules live in the nftables table `inet cloudos_wsnet`, whose base chains `ws_forward` and
//! `ws_input` hang on the forward and input hooks at priority -5 — before the `filter` priority of iptables. A `drop` or
//! `reject` there is final whatever Docker, Tailscale, Incus or the perimeter keep in their own tables; an `accept` only
//! ends our chain and the packet goes on to theirs. Nothing of ours stands in a chain another program owns. A refusal of
//! a packet whose source is the workspace's or the gate's own answers at once (a TCP reset; an ICMP admin-prohibited for
//! the rest and for every destination-NATed flow, over TCP too — the kernel sends a reset for a packet from a bridge
//! port past the reverse translation, see the `refuse` chain in `render`); a forged source and IPv6 are dropped — an
//! answer would go to the forged address on the attacker's behalf.
//!
//! **What it says** (the order matters; see `render`):
//! * From `net-<project>`: IPv6 that stays on the bridge passes (the project's own layer two); other IPv6, the bridge's
//!   own address and any source outside the project's subnet are dropped (`spoof`; bridged frames pass the forward hook
//!   too with `br_netfilter`). Then answers pass only for flows opened toward the project's subnet from a platform Docker
//!   subnet (a preview through the edge, Coder; the host's own flows to a workspace never pass the forward hook). Then its
//!   own subnet; the ports the host publishes for it (Coder, the apps it holds grants from, its previews) by the protocol
//!   each is published with; every other destination-NATed flow is refused (`port`); the owner's exceptions; the tailnet
//!   range and Tailscale's subnet routes are refused (`tailnet`), and the private and link-local ranges (`private`). The
//!   rest is the internet — also through a Tailscale exit node.
//! * From a `net-*` bridge the core does not know: the same refusals, counted under `-`.
//! * The panel guard's probe (`net-_canary`, `panelguard.rs`) is a project with no grants; its counts are not shown.
//! * What a workspace sends to the host itself (the input hook) must carry a source of its own subnet (`i_<project>`):
//!   the perimeter judges it then; a forged source is dropped — the host would answer the forged address.
//! * A source of the project base that comes in by any other interface is dropped, forwarded or to the host itself
//!   (`spoof`): the second line behind the gates' own limits — a workspace that routes through its gate onto an app
//!   network arrives there with its own address.
//! * A packet conntrack calls invalid is dropped silently before any refusal (a reset would kill a healthy connection
//!   whose segment fell out of the window) and is not counted; under `report` it passes.
//! * A gate is known by all its addresses, IPv4 and IPv6, on every network. From the egress bridge every packet, and from
//!   an app network a packet with any gate's address as its source, goes to the gate rules (both hooks): on the egress
//!   bridge a source that is no gate's address is dropped (`spoof`); answers to flows a platform container or the host
//!   opened pass; a gate's own project's providers pass (the original direction, by where the gate dialled); DNS to the
//!   resolvers the host itself names (`/etc/resolv.conf` when they are real addresses, Docker's `dns`); the only other
//!   thing a gate may do on an app network is reach that network's own containers with its address on it, other gates
//!   excepted; everything else, forwarded or to the host itself, is refused (`gate`).
//!
//! What a workspace needs of the host is not in this table: its DNS and DHCP are the bridge's dnsmasq on the host itself
//! (INPUT, judged by the perimeter's `CLOUDOS-WS-IN`); the core and the "Agents" service call the adapter, never the
//! other way round; the Coder agent dials Coder's public address — a published port of the host, the Coder port.
//!
//! **How it is put in place.** The version of the table — a hash of all of it: hooks, priority, policy, the sets, the
//! counters, the chains and their rules — is the comment of one rule in `ws_forward`. A pass that wants another version
//! replaces the table whole in one `nft -f` transaction (`delete table` and the new table together). Within one mode the
//! counts go on: each counter of the new table starts from the old one's packets and bytes, read in the same pass; the
//! sets start empty, so a triple may be counted once more after any replacement. A table of the wanted version is
//! compared with what was put, by a fingerprint of the terse listing (handles and counter values left out), and put
//! again when a hand has changed it. `off` is one `delete table`. With no table in the kernel the first pass after the
//! core's start puts at once what the store alone allows (no Docker networks — answers then pass for flows opened from
//! outside the project base —, no published port but Coder's, no gate rules, no exception this process has not checked;
//! its version ends in `:partial`) and completes it when Docker answers. With a table of the same mode there and no answer
//! from Docker yet, the table is left exactly as it is; a table of another mode is replaced by the store-only table of
//! this one (under `report` it refuses nothing). A pass waits for Docker and DNS a bounded time and without the lock; an
//! older pass puts neither its table nor its facts over a newer one's.
//!
//! **What is counted.** Each refusal goes through a counting chain: the (source, destination, destination port — 0
//! without ports; for `port` the address and port that were dialled) triple is looked up in its project's set with a
//! timeout of an hour; a triple not in it is added and counted on the named counter of that project and kind. When the
//! set is full the add fails and the packet goes on to its verdict uncounted — counting never drops anything, and one
//! project's scan fills only its own set. A counter is the number of different triples tried, each at most once an hour,
//! up to its project's share of `SET_TOTAL` at a time. The counters carry the mode in their name: a change of mode
//! starts them again.
//!
//! Modes (`CLOUDD_WS_NET`): `enforce` refuses; `report` has the same chains with every refusal replaced by counting
//! alone — nothing in the table drops or rejects; `off` deletes the table. Unset: `enforce` on an installation that
//! started without a database, `off` on one that had a database already — decided at the first start of this version
//! and remembered (kv `ws_net.default`); there the owner turns `report` on by hand, then `enforce`.
//! `CLOUDD_FIREWALL=off` deletes the table and touches nothing else. A mode can be tried for a time (`wstrial.rs`):
//! `WsNetState::mode` is the one that holds at this moment.
//!
//! The addresses of the providers — looked up here every pass, kept an hour after they were last in an answer — are the
//! gates' too (`gateaddr.rs`): the table lets a gate reach an address before the gate is told of it, and as long as it may
//! still use it.

use crate::config::WsNetMode;
use crate::model::{AppKind, AppState, Grant, NetCounts, NetException, NetSpec, Preview, ProjectNetView, ProjectState, ProjectView, WsNetView};
use crate::service::{Service, EGRESS_NET};
use crate::store::Store;
use crate::wstrial::{Held, Now, Trial};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Our table, family `inet`.
pub const TABLE: &str = "cloudos_wsnet";
/// The base chains' priority: before iptables' `filter` (0).
pub const PRIORITY: i32 = -5;
/// The comment that carries the version of the table: `cloudos-wsnet:v4:<mode>:<hash>`.
const VERSION_PREFIX: &str = "cloudos-wsnet:v4:";
/// How many triples the counting remembers at a time, per address family, shared out evenly among the projects' sets.
pub const SET_TOTAL: u32 = 65535;
pub const TS_IFACE: &str = "tailscale0";
/// The tailnet's addresses (Tailscale, and NetBird's too).
pub const TAILNET: &str = "100.64.0.0/10";
/// Link-local: a cloud's metadata and time service, never an exception.
pub const LINK_LOCAL: &str = "169.254.0.0/16";
/// Private and link-local ranges: the local network, the Docker networks, other projects' bridges, a cloud's metadata.
pub const PRIVATE: [&str; 4] = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", LINK_LOCAL];
/// The kinds of refusal, as counted.
pub const KINDS: [&str; 5] = ["tailnet", "private", "port", "gate", "spoof"];
/// The project a refusal is counted under when it belongs to none: an unknown bridge, an address on the egress bridge
/// that is no gate's.
pub const NOBODY: &str = "-";
/// `NOBODY` in the names of chains, sets and counters: a project's id never starts with `_` (names start with a letter or
/// digit).
const NOBODY_ID: &str = "_none";
pub const MAX_EXCEPTIONS: usize = 16;
pub const NOTE_MAX: usize = 200;
/// How often the table is looked at.
pub const WATCH: Duration = Duration::from_secs(15);
/// The longest a pass waits for Docker's answer, and for the lookup of the providers' names.
pub const DOCKER_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });
pub const DNS_WAIT: Duration = Duration::from_secs(3);
/// A provider's name that stopped resolving to an address keeps it allowed this long (seconds): a name served round-robin
/// answers with a part of its set each time.
const ADDR_KEEP: i64 = 3600;
/// When an address was last in an answer is written down to this many seconds: the list is in the store (`gateaddr.rs`).
const SEEN_STEP: i64 = 300;
const KV_DEFAULT: &str = "ws_net.default";
/// The version and fingerprint of the table the core last put (it outlives a restart: a hand change is seen after one).
const KV_KERNEL: &str = "ws_net.kernel";

fn strs(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

// ---------------------------------------------------------------------------------------------------------------------
// The owner's exceptions

/// `a.b.c.d` or `a.b.c.d/n` → (address as a number, prefix).
fn parse_cidr(s: &str) -> Option<(u32, u8)> {
    let (a, p) = match s.split_once('/') { Some((a, p)) => (a, p.parse::<u8>().ok()?), None => (s, 32) };
    if p > 32 { return None }
    Some((u32::from(a.parse::<Ipv4Addr>().ok()?), p))
}
fn mask(a: u32, prefix: u8) -> u32 { if prefix == 0 { 0 } else { a & (u32::MAX << (32 - prefix)) } }
fn overlap((a, pa): (u32, u8), (b, pb): (u32, u8)) -> bool { let p = pa.min(pb); mask(a, p) == mask(b, p) }

/// The exceptions of a project as the owner gave them, checked and in one form. `to` is an IPv4 address (`100.82.1.2`) or
/// network (`10.10.10.0/24`, no host bits) — the bridges have no IPv6; at most /16 wide (never `0.0.0.0/0`: an exception
/// opens an address or a small network, not everything); not loopback, `0.0.0.0/8`, multicast or reserved; not in
/// `169.254.0.0/16`; not inside the project networks `<base>.0.0/16` (the project's own is open anyway, the others are
/// closed by the host whatever this says). `port` is 1–65535, or none for every port. The note is trimmed, at most 200
/// characters, without control characters. No repeats, at most 16. A single address is kept without `/32`. What the host
/// has now (its own addresses, the platform's Docker networks) is checked by `exception_conflict`.
pub fn normalize_exceptions(list: Vec<NetException>, base: &str) -> Result<Vec<NetException>> {
    if list.len() > MAX_EXCEPTIONS { bail!(said!("project network: at most {MAX_EXCEPTIONS} exceptions, got {}", list.len())) }
    let projects = parse_cidr(&format!("{base}.0.0/16"));
    let link_local = parse_cidr(LINK_LOCAL).expect("a network");
    let mut out: Vec<NetException> = Vec::new();
    for e in list {
        let to = e.to.trim();
        let (addr, prefix) = parse_cidr(to).ok_or_else(|| anyhow!(said!("project network: “{to}” is neither an IPv4 address nor a network such as 10.10.10.0/24 (the bridges of projects have no IPv6)")))?;
        if prefix < 16 { bail!(said!("project network: {to} is wider than /16 — an exception opens an address or a small network, not the whole internet or every private network")) }
        let net = mask(addr, prefix);
        if net != addr { bail!(said!("project network: {to} has host bits set — the address of this network is {}/{prefix}", Ipv4Addr::from(net))) }
        let first = Ipv4Addr::from(net).octets()[0];
        if first == 0 || first == 127 || first >= 224 { bail!(said!("project network: {to} is a special address (local, multicast or reserved), nothing goes to it through the bridge")) }
        if overlap((net, prefix), link_local) { bail!(said!("project network: {to} lies in {LINK_LOCAL} — that is the metadata of the cloud, its time and the link-local addresses; an exception does not open them")) }
        if let Some(p) = projects { if overlap((net, prefix), p) { bail!(said!("project network: {to} lies in the networks of projects {base}.0.0/16 — the project's own network is open as it is, those of others are closed by the host")) } }
        if e.port == Some(0) { bail!(said!("project network: port 0 of {to} — give 1–65535 or null (every port)")) }
        let note = e.note.trim();
        if note.chars().count() > NOTE_MAX { bail!(said!("project network: the note to {to} — at most {NOTE_MAX} characters")) }
        if note.chars().any(char::is_control) { bail!(said!("project network: the note to {to} — without control characters and line breaks")) }
        let to = if prefix == 32 { Ipv4Addr::from(net).to_string() } else { format!("{}/{prefix}", Ipv4Addr::from(net)) };
        if out.iter().any(|x| x.to == to && x.port == e.port) { bail!(said!("project network: {to}{} is given twice", e.port.map(|p| format!(":{p}")).unwrap_or_default())) }
        out.push(NetException { to, port: e.port, note: note.to_string() });
    }
    Ok(out)
}

/// Why a checked exception cannot stand on this host now, or None. One of the host's own addresses: traffic to the host
/// itself is INPUT, which the perimeter's `CLOUDOS-WS-IN` judges — the exception would open nothing. A network that
/// overlaps one of the platform's Docker networks (the egress bridge, the app networks, Coder's, the edge's): their
/// containers are not opened by an exception. A range that merely contains an address of the host is fine — a LAN /24
/// for a NAS: a published port of the host is judged before any exception.
pub fn exception_conflict(e: &NetException, facts: &NetFacts) -> Option<String> {
    let (net, prefix) = parse_cidr(&e.to)?;
    if prefix == 32 && facts.host_addrs.contains(&Ipv4Addr::from(net)) {
        return Some(t!("project network: {} is an address of the host itself: an exception will not open it (it is the perimeter that lets a workspace reach the host itself, the chain CLOUDOS-WS-IN)", e.to));
    }
    for b in &facts.bridges {
        for s in &b.subnets {
            if parse_cidr(s).is_some_and(|c| overlap((net, prefix), c)) {
                return Some(t!("project network: {} overlaps with the platform's network {} ({s}) — an exception does not open its containers", e.to, b.name));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------------------------------
// What the rules are made of

/// One of the platform's Docker bridge networks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DockerNet {
    pub name: String,
    /// Its bridge on the host (`br-<id>` or the name Docker was given), checked by `iface_ok`.
    pub iface: String,
    /// IPv4 subnets.
    pub subnets: Vec<String>,
}

/// What the host has, as the rules need it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetFacts {
    /// Docker answered (in this pass or an earlier one of this process): the fields down to `docker_notes` are known.
    pub docker: bool,
    /// The Docker bridge networks.
    pub bridges: Vec<DockerNet>,
    /// The egress bridge, when there is one.
    pub egress: Option<String>,
    /// Every gate's address on every Docker bridge it is attached to: (project, bridge, address). Sorted.
    pub gates: Vec<(String, String, Ipv4Addr)>,
    /// The same for the gates' IPv6 addresses, where a network gives them one.
    pub gates6: Vec<(String, String, std::net::Ipv6Addr)>,
    /// The host's published ports and the protocols each is published with.
    pub published: BTreeMap<u16, BTreeSet<&'static str>>,
    /// What Docker's part could not tell.
    pub docker_notes: Vec<String>,
    /// The resolvers a gate's DNS goes to through the bridge, from the host alone (`gate_resolvers`).
    pub gate_dns: Vec<Ipv4Addr>,
    /// Tailscale's subnet routes (table 52) outside the tailnet range and the private ranges.
    pub ts_routes: Vec<String>,
    /// Table 52 has a default route: an exit node is in use.
    pub exit_node: bool,
    /// The host's own IPv4 addresses.
    pub host_addrs: Vec<Ipv4Addr>,
}

/// One project as the rules see it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectNet {
    pub name: String,
    /// `10.77.3.0/24`
    pub subnet: String,
    /// The host's own address on its bridge.
    pub gateway: Ipv4Addr,
    /// The host's published ports its workspace may reach (`project_ports`), each with a protocol it is published with.
    pub ports: Vec<(u16, &'static str)>,
    pub exceptions: Vec<NetException>,
}

/// The providers each project's gate may reach: project → (address, port).
pub type Providers = BTreeMap<String, Vec<(Ipv4Addr, u16)>>;

/// One chain of our table: base chains carry their hook.
#[derive(Debug, Clone, PartialEq)]
pub struct NftChain {
    pub name: String,
    pub hook: Option<&'static str>,
    pub rules: Vec<String>,
}

/// What the core wants in the kernel: under `off` nothing (no table).
#[derive(Debug, Clone, PartialEq)]
pub struct Want {
    pub mode: WsNetMode,
    /// The counting sets: (name, IPv6, size).
    pub sets: Vec<(String, bool, u32)>,
    pub counters: Vec<String>,
    pub chains: Vec<NftChain>,
    /// Made without Docker's answer (the store-only table): no Docker networks, no published port but Coder's, no gates.
    pub partial: bool,
    /// `cloudos-wsnet:v4:<mode>:<hash>[:partial]`; empty under `off`.
    pub version: String,
    /// The providers it was made for: with the table in the kernel this is what the gates may be told of (`gateaddr.rs`).
    pub providers: Providers,
}

impl Want {
    pub fn off() -> Self { Want { mode: WsNetMode::Off, sets: vec![], counters: vec![], chains: vec![], partial: false, version: String::new(), providers: Providers::new() } }
}

/// The published ports of the host a project's workspace may reach: Coder's, those of the apps it holds grants from (not
/// the external ones — those have no port here), its previews'. Sorted.
pub fn project_ports(coder_port: u16, project: &str, grants: &[Grant], apps: &[AppState], previews: &[Preview]) -> Vec<u16> {
    let mut v = vec![coder_port];
    for g in grants.iter().filter(|g| g.project == project) {
        if let Some(a) = apps.iter().find(|a| a.name == g.app && a.manifest.kind != AppKind::External) { v.extend(a.port); }
    }
    v.extend(previews.iter().filter(|p| p.project == project).map(|p| p.edge_port));
    v.sort();
    v.dedup();
    v
}

/// Each port with the protocols the host publishes it with; TCP when Docker does not say (the edge publishes TCP).
pub fn with_protocols(ports: &[u16], published: &BTreeMap<u16, BTreeSet<&'static str>>) -> Vec<(u16, &'static str)> {
    let mut v = Vec::new();
    for p in ports {
        match published.get(p).filter(|s| !s.is_empty()) {
            Some(set) => v.extend(set.iter().map(|proto| (*p, *proto))),
            None => v.push((*p, "tcp")),
        }
    }
    v
}

/// Whether `net-<project>` fits an interface name (15 characters): a project that does not has no bridge — Incus refuses
/// to make it — and no chain.
pub fn has_bridge(name: &str) -> bool { name.len() + 4 <= 15 }

/// A bridge name that may go into the table's text: letters, digits, `_`, `.`, `-`, as Linux takes them (1–15).
pub fn iface_ok(name: &str) -> bool { !name.is_empty() && name.len() <= 15 && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) }

/// A project in the names of chains, sets and counters: `[a-z0-9_]` (names are `[a-z0-9-]`, so this is one to one).
fn ident(project: &str) -> String { if project == NOBODY { NOBODY_ID.to_string() } else { project.replace('-', "_") } }
fn project_chain(project: &str) -> String { format!("p_{}", ident(project)) }
/// A project's chain on the input hook: `i_alpha`.
fn input_chain(project: &str) -> String { format!("i_{}", ident(project)) }
/// The counting chain of a refusal: `n_alpha_tailnet`, `n__none_spoof`.
fn refusal_chain(project: &str, kind: &str) -> String { format!("n_{}_{kind}", ident(project)) }
/// A project's counting set: `s4_alpha`, `s6__none`.
fn set_name(project: &str, v6: bool) -> String { format!("s{}_{}", if v6 { 6 } else { 4 }, ident(project)) }
/// The named counter of a project and kind in a mode: `enforce_alpha_tailnet`, `report__none_spoof`.
pub fn counter_name(mode: WsNetMode, project: &str, kind: &str) -> String { format!("{}_{}_{kind}", mode.as_str(), ident(project)) }
/// (mode, project, kind) of one of our counters.
pub fn parse_counter(name: &str) -> Option<(WsNetMode, String, String)> {
    let (mode, rest) = name.split_once('_')?;
    let (id, kind) = rest.rsplit_once('_')?;
    let mode = WsNetMode::parse(mode)?;
    if !KINDS.contains(&kind) || id.is_empty() { return None }
    let project = if id == NOBODY_ID { NOBODY.to_string() } else if id == ident(crate::panelguard::CANARY) { crate::panelguard::CANARY.to_string() } else { id.replace('_', "-") };
    Some((mode, project, kind.to_string()))
}

/// Networks as one nft value: nested ones folded into the wider (an anonymous set refuses overlapping intervals), a single
/// address without `/32`, sorted.
fn nets<S: AsRef<str>>(list: &[S]) -> Vec<String> {
    let mut parsed: Vec<(u32, u8)> = list.iter().filter_map(|s| parse_cidr(s.as_ref())).map(|(a, p)| (mask(a, p), p)).collect();
    parsed.sort_by_key(|(a, p)| (*p, *a));
    let mut kept: Vec<(u32, u8)> = Vec::new();
    for (a, p) in parsed { if !kept.iter().any(|(k, kp)| *kp <= p && mask(a, *kp) == *k) { kept.push((a, p)); } }
    kept.sort();
    kept.into_iter().map(|(a, p)| if p == 32 { Ipv4Addr::from(a).to_string() } else { format!("{}/{p}", Ipv4Addr::from(a)) }).collect()
}
/// IPv6 addresses, sorted, each once.
fn v6_of<'a>(list: impl Iterator<Item = &'a std::net::Ipv6Addr>) -> Vec<String> { let mut v: Vec<_> = list.copied().collect(); v.sort(); v.dedup(); v.iter().map(|a| a.to_string()).collect() }
fn v6_sorted(list: &[String]) -> Vec<String> { v6_of(list.iter().filter_map(|a| a.parse::<std::net::Ipv6Addr>().ok()).collect::<Vec<_>>().iter()) }
/// One value or an anonymous set.
fn anon<S: AsRef<str>>(items: &[S]) -> String {
    match items { [one] => one.as_ref().to_string(), _ => format!("{{ {} }}", items.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", ")) }
}
fn addrs_of<'a>(list: impl Iterator<Item = &'a Ipv4Addr>) -> Vec<String> { nets(&list.map(|a| a.to_string()).collect::<Vec<_>>()) }

/// The rules being rendered for one mode: the refusals they lead to are collected for their counting chains.
struct Render<'a> {
    mode: WsNetMode,
    facts: &'a NetFacts,
    refusals: BTreeSet<(String, &'static str)>,
    /// The project base, `10.77.0.0/16`.
    base_net: String,
}

impl Render<'_> {
    /// The verdict after counting: under `report` let through; under `enforce` a forged source (and IPv6) is dropped —
    /// an answer would go to the forged address — and the rest refused with an answer.
    fn verdict(&self, kind: &str) -> &'static str {
        match (self.mode, kind) { (WsNetMode::Enforce, "spoof") => "drop", (WsNetMode::Enforce, _) => "goto refuse", _ => "accept" }
    }
    /// For what is refused without being counted (link-local IPv6 — never routed, sent by every kernel by itself).
    fn silent(&self) -> &'static str { if self.mode == WsNetMode::Enforce { "drop" } else { "accept" } }
    /// The way to a refusal of `kind` for `project`.
    fn no(&mut self, project: &str, kind: &'static str) -> String {
        self.refusals.insert((project.to_string(), kind));
        format!("goto {}", refusal_chain(project, kind))
    }
    fn docker_subnets(&self) -> Vec<String> { self.facts.bridges.iter().flat_map(|b| b.subnets.iter().cloned()).collect() }
    /// A packet conntrack calls invalid (an out-of-window segment of a healthy stream among them) misses every `ct` rule:
    /// dropped silently before any refusal — a reset would kill the healthy connection — and not counted.
    fn invalid(&self) -> String { format!("ct state invalid {}", self.silent()) }

    /// Link-local IPv6 (from `fe80::/10`, or to `ff02::/16`: neighbour discovery, router solicitation, MLD) — never
    /// routed, sent by every kernel by itself: refused without counting.
    fn link_local6(&self) -> Vec<String> { vec![format!("ip6 saddr fe80::/10 {}", self.silent()), format!("ip6 daddr ff02::/16 {}", self.silent())] }

    /// What stands first for a bridge: DHCP before the client has an address (a broadcast that stays on the bridge); IPv6
    /// that stays on the bridge (`iface`, a project's own layer two); link-local IPv6 without counting; any other IPv6;
    /// the host's own addresses on it (`hosts`) and any source outside `own` — forged.
    fn lead(&mut self, project: &str, own: &str, hosts: &[String], iface: Option<&str>) -> Vec<String> {
        let mut v = vec!["ip saddr 0.0.0.0 ip daddr 255.255.255.255 udp dport 67 accept".to_string()];
        if let Some(i) = iface { v.push(format!("meta nfproto ipv6 oifname \"{i}\" accept")); }
        v.extend(self.link_local6());
        v.push(format!("meta nfproto ipv6 {}", self.no(project, "spoof")));
        if !hosts.is_empty() { v.push(format!("ip saddr {} {}", anon(&nets(hosts)), self.no(project, "spoof"))); }
        v.push(format!("ip saddr != {own} {}", self.no(project, "spoof")));
        v
    }

    /// Answers to flows opened toward `toward` from a platform Docker subnet. Before Docker has answered (the store-only
    /// table): from any address outside the project base — the edge and Coder keep working after a reboot.
    fn answers(&self, toward: &str) -> Option<String> {
        let docker = self.docker_subnets();
        if !self.facts.docker { return Some(format!("ct direction reply ct original ip saddr != {} ct original ip daddr {toward} accept", self.base_net)) }
        (!docker.is_empty()).then(|| format!("ct direction reply ct original ip saddr {} ct original ip daddr {toward} accept", anon(&nets(&docker))))
    }

    /// The tailnet (its range and Tailscale's subnet routes), the private and link-local ranges. Never the output
    /// interface: an exit node carries the internet through `tailscale0`.
    fn generic(&mut self, project: &str) -> Vec<String> {
        let mut tailnet = vec![TAILNET.to_string()];
        tailnet.extend(self.facts.ts_routes.iter().cloned());
        vec![format!("ip daddr {} {}", anon(&nets(&tailnet)), self.no(project, "tailnet")), format!("ip daddr {} {}", anon(&PRIVATE), self.no(project, "private"))]
    }

    /// A project's chain, in order (see the module comment).
    fn project(&mut self, p: &ProjectNet) -> Vec<String> {
        let mut v = vec![self.invalid()];
        v.extend(self.lead(&p.name, &p.subnet, &[p.gateway.to_string()], Some(&format!("net-{}", p.name))));
        v.extend(self.answers(&p.subnet));
        v.push(format!("ip daddr {} accept", p.subnet));
        // a published port of the host, before any exception: one that covers an address of the host must not open
        // every published port on it
        for proto in ["tcp", "udp"] {
            let ports: Vec<String> = p.ports.iter().filter(|(_, pr)| *pr == proto).map(|(n, _)| n.to_string()).collect();
            if !ports.is_empty() { v.push(format!("ct status dnat ct direction original meta l4proto {proto} ct original proto-dst {} accept", anon(&ports))); }
        }
        v.push(format!("ct status dnat ct direction original {}", self.no(&p.name, "port")));
        for e in &p.exceptions {
            match e.port {
                Some(port) => for proto in ["tcp", "udp"] { v.push(format!("ip daddr {} {proto} dport {port} accept", e.to)); },
                None => v.push(format!("ip daddr {} accept", e.to)),
            }
        }
        v.extend(self.generic(&p.name));
        v
    }

    /// The host's own addresses inside `net`.
    fn hosts_in(&self, net: &str) -> Vec<String> {
        self.facts.host_addrs.iter().filter(|a| parse_cidr(net).is_some_and(|n| overlap((u32::from(**a), 32), n))).map(|a| a.to_string()).collect()
    }

    /// What a workspace sends to the host itself (the input hook): the perimeter (`CLOUDOS-WS-IN`) judges it, but only with
    /// a source of its own subnet — a forged one would make the host answer the forged address. DHCP before an address
    /// passes.
    fn input(&mut self, project: &str, own: &str, hosts: &[String]) -> Vec<String> { self.lead(project, own, hosts, None) }

    /// A `net-*` bridge the core does not know: nothing outside the project base and none of the host's addresses in it,
    /// then the generic refusals.
    fn unknown(&mut self, base_net: &str) -> Vec<String> {
        let mut v = vec![self.invalid()];
        v.extend(self.lead(NOBODY, base_net, &self.hosts_in(base_net), None));
        v.extend(self.answers(base_net));
        v.push(format!("ct status dnat ct direction original {}", self.no(NOBODY, "port")));
        v.extend(self.generic(NOBODY));
        v
    }

    /// The gate rules: `g_egress` (the egress bridge: IPv6 that is no gate's and a source that is no gate's address),
    /// `gates` (what a gate may reach), `g_refuse` (the rest, counted under the gate's project). A gate is known by all its
    /// addresses, on every network.
    fn gates(&mut self, providers: &Providers) -> Vec<NftChain> {
        let f = self.facts;
        let mut by_project: BTreeMap<&str, (Vec<Ipv4Addr>, Vec<String>)> = BTreeMap::new();
        for (p, _, a) in &f.gates { by_project.entry(p.as_str()).or_default().0.push(*a); }
        for (p, _, a) in &f.gates6 { by_project.entry(p.as_str()).or_default().1.push(a.to_string()); }
        let all4 = addrs_of(f.gates.iter().map(|(_, _, a)| a));
        let all6 = v6_of(f.gates6.iter().map(|(_, _, a)| a));
        let mut egress = vec![self.invalid()];
        egress.extend(self.link_local6());
        if !all6.is_empty() { egress.push(format!("ip6 saddr {} goto gates", anon(&all6))); }
        egress.push(format!("meta nfproto ipv6 {}", self.no(NOBODY, "spoof")));
        egress.push(if all4.is_empty() { self.no(NOBODY, "spoof") } else { format!("ip saddr != {} {}", anon(&all4), self.no(NOBODY, "spoof")) });
        egress.push("goto gates".to_string());
        let mut gates = vec![self.invalid()];
        let docker = self.docker_subnets();
        if !docker.is_empty() { gates.push(format!("ct direction reply ct original ip saddr {} accept", anon(&nets(&docker)))); }
        // a gate's own project's providers only, from any of its addresses; the original direction, by where the gate
        // dialled (a provider behind a published port of the host is DNAT'ed)
        for (p, (v4, _)) in &by_project {
            if v4.is_empty() { continue }
            for (ip, port) in providers.get(*p).map(Vec::as_slice).unwrap_or(&[]) {
                gates.push(format!("ip saddr {} ct direction original ct original ip daddr {ip} meta l4proto tcp ct original proto-dst {port} accept", anon(&addrs_of(v4.iter()))));
            }
        }
        let dns = addrs_of(f.gate_dns.iter());
        if !dns.is_empty() { for proto in ["udp", "tcp"] { gates.push(format!("ip daddr {} {proto} dport 53 accept", anon(&dns))); } }
        gates.push("goto g_refuse".to_string());
        let mut refuse = Vec::new();
        for (p, (v4, v6)) in &by_project {
            if !v4.is_empty() { refuse.push(format!("ip saddr {} {}", anon(&addrs_of(v4.iter())), self.no(p, "gate"))); }
            if !v6.is_empty() { refuse.push(format!("ip6 saddr {} {}", anon(&v6_sorted(v6)), self.no(p, "gate"))); }
        }
        refuse.push(self.no(NOBODY, "gate"));
        let chain = |name: &str, rules| NftChain { name: name.into(), hook: None, rules };
        let mut out = vec![chain("gates", gates), chain("g_refuse", refuse)];
        if f.egress.is_some() { out.insert(0, chain("g_egress", egress)); }
        out
    }

    /// A counting chain: a triple not seen within the hour is added to its project's set and counted; when that set is
    /// full the add fails and the packet goes on to the verdict uncounted. `port` is keyed on what was dialled (before
    /// destination NAT). IPv6 only reaches the `spoof` ones.
    fn counting(&self, project: &str, kind: &str) -> Vec<String> {
        let (c, verdict) = (counter_name(self.mode, project, kind), self.verdict(kind));
        let mut v = Vec::new();
        let families: &[bool] = if kind == "spoof" || kind == "gate" { &[false, true] } else { &[false] };
        for v6 in families {
            let (ip, set) = (if *v6 { "ip6" } else { "ip" }, set_name(project, *v6));
            let (dst, port) = if kind == "port" { ("ct original ip daddr".to_string(), "ct original proto-dst") } else { (format!("{ip} daddr"), "th dport") };
            for (l4, port) in [("meta l4proto { tcp, udp }", port), ("meta l4proto != { tcp, udp }", "0")] {
                let key = format!("{ip} saddr . {dst} . {port}");
                v.push(format!("{l4} {key} @{set} {verdict}"));
                v.push(format!("{l4} add @{set} {{ {key} }} counter name {c} {verdict}"));
            }
        }
        v.push(verdict.to_string());
        v
    }
}

/// Everything the core wants for `mode`; `base` is the project base (`10.77`), `providers` the gates' providers.
pub fn render(mode: WsNetMode, projects: &[ProjectNet], facts: &NetFacts, providers: &Providers, base: &str) -> Want {
    if mode == WsNetMode::Off { return Want::off() }
    let base_net = format!("{base}.0.0/16");
    let mut r = Render { mode, facts, refusals: BTreeSet::new(), base_net: base_net.clone() };
    let projects: Vec<&ProjectNet> = projects.iter().filter(|p| has_bridge(&p.name)).collect();
    let mut chains = Vec::new();
    let (mut forward, mut input) = (Vec::new(), vec!["iifname \"lo\" accept".to_string()]);
    for p in &projects {
        forward.push(format!("iifname \"net-{}\" goto {}", p.name, project_chain(&p.name)));
        input.push(format!("iifname \"net-{}\" goto {}", p.name, input_chain(&p.name)));
        let rules = r.project(p);
        chains.push(NftChain { name: project_chain(&p.name), hook: None, rules });
        let rules = r.input(&p.name, &p.subnet, &[p.gateway.to_string()]);
        chains.push(NftChain { name: input_chain(&p.name), hook: None, rules });
    }
    forward.push("iifname \"net-*\" goto unknown_bridge".to_string());
    input.push("iifname \"net-*\" goto unknown_input".to_string());
    let rules = r.unknown(&base_net);
    chains.push(NftChain { name: "unknown_bridge".into(), hook: None, rules });
    let hosts = r.hosts_in(&base_net);
    let rules = r.input(NOBODY, &base_net, &hosts);
    chains.push(NftChain { name: "unknown_input".into(), hook: None, rules });
    // past the dispatch of the project bridges: a source of the project base came in by another interface
    let mut elsewhere = Vec::new();
    for p in &projects { elsewhere.push(format!("ip saddr {} {}", p.subnet, r.no(&p.name, "spoof"))); }
    elsewhere.push(format!("ip saddr {base_net} {}", r.no(NOBODY, "spoof")));
    forward.extend(elsewhere.iter().cloned());
    input.extend(elsewhere);
    if facts.docker {
        let mut dispatch = Vec::new();
        if let Some(e) = &facts.egress { dispatch.push(format!("iifname \"{e}\" goto g_egress")); }
        let all4 = addrs_of(facts.gates.iter().map(|(_, _, a)| a));
        let all6 = v6_of(facts.gates6.iter().map(|(_, _, a)| a));
        let mut on_app: BTreeMap<&str, Vec<Ipv4Addr>> = BTreeMap::new();
        for (_, iface, a) in facts.gates.iter().filter(|(_, i, _)| Some(i) != facts.egress.as_ref()) { on_app.entry(iface.as_str()).or_default().push(*a); }
        for (_, iface, _) in facts.gates6.iter().filter(|(_, i, _)| Some(i) != facts.egress.as_ref()) { on_app.entry(iface.as_str()).or_default(); }
        for (iface, list) in on_app {
            // a gate is known by all its addresses: any of them on any bridge a gate is attached to goes to the gate rules;
            // the only other thing a gate may do there is reach that network's own containers with its address on it
            // (forwarded only: no output interface in a chain the input hook reaches) — another gate there excepted
            if !all4.is_empty() {
                forward.push(format!("iifname \"{iface}\" ip saddr {} ip daddr {} goto gates", anon(&all4), anon(&all4)));
                let subnets: Vec<String> = facts.bridges.iter().filter(|b| b.iface == iface).flat_map(|b| b.subnets.iter().cloned()).collect();
                if !list.is_empty() && !subnets.is_empty() {
                    forward.push(format!("iifname \"{iface}\" oifname \"{iface}\" ip saddr {} ip daddr {} accept", anon(&addrs_of(list.iter())), anon(&nets(&subnets))));
                }
                dispatch.push(format!("iifname \"{iface}\" ip saddr {} goto gates", anon(&all4)));
            }
            if !all6.is_empty() { dispatch.push(format!("iifname \"{iface}\" ip6 saddr {} goto gates", anon(&all6))); }
        }
        forward.extend(dispatch.iter().cloned());
        input.extend(dispatch);
        chains.extend(r.gates(providers));
    }
    let mut base_chains = vec![NftChain { name: "ws_forward".into(), hook: Some("forward"), rules: forward }, NftChain { name: "ws_input".into(), hook: Some("input"), rules: input }];
    base_chains.append(&mut chains);
    let mut chains = base_chains;
    for (project, kind) in r.refusals.clone() { chains.push(NftChain { name: refusal_chain(&project, kind), hook: None, rules: r.counting(&project, kind) }); }
    if mode == WsNetMode::Enforce {
        // A destination-NATed flow is answered with the ICMP error, over TCP too. For a packet that came in by a bridge
        // port the kernel sends a reset straight out of that port (`nf_send_reset`, the `br_netfilter` branch), past the
        // reverse translation: the reset would carry the address the flow was NATed to, the sender would not know it as
        // an answer to what it dialled and would wait out its timeout. The ICMP error goes the usual way out and is
        // translated back. Seen in the lab on the kernel of a live server.
        chains.push(NftChain { name: "refuse".into(), hook: None, rules: strs(&["ct status dnat reject with icmpx type admin-prohibited", "meta l4proto tcp reject with tcp reset", "reject with icmpx type admin-prohibited"]) });
    }
    // every kind and both sets for each project the rules name (a gate whose project has no chain included) and for `-`
    let mut named: BTreeSet<String> = projects.iter().map(|p| p.name.clone()).collect();
    named.insert(NOBODY.to_string());
    named.extend(r.refusals.iter().map(|(p, _)| p.clone()));
    let counters: Vec<String> = named.iter().flat_map(|p| KINDS.iter().map(move |k| counter_name(mode, p, k))).collect();
    let size = (SET_TOTAL / named.len() as u32).max(1);
    let sets: Vec<(String, bool, u32)> = named.iter().flat_map(|p| [(set_name(p, false), false, size), (set_name(p, true), true, size)]).collect();
    let mut want = Want { mode, sets, counters, chains, partial: !facts.docker, version: String::new(), providers: providers.clone() };
    want.version = version_of(&want);
    let comment = format!(" comment \"{}\"", want.version);
    if let Some(rule) = want.chains[0].rules.iter_mut().find(|r| r.ends_with("goto unknown_bridge")) { rule.push_str(&comment); }
    want
}

/// The version of a table: a hash of all of it as written (hooks, priority, policy, sets, counters, chains, rules), with the
/// mode in front; carried as the comment of the rule every table has.
fn version_of(w: &Want) -> String {
    use sha2::Digest;
    let hash: String = sha2::Sha256::digest(table_text(w).as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{VERSION_PREFIX}{}:{hash}{}", w.mode.as_str(), if w.partial { ":partial" } else { "" })
}

fn base_spec(hook: &str) -> String { format!("type filter hook {hook} priority {PRIORITY}; policy accept;") }

/// The table as one nft block: what a transaction puts, and what the owner reads (`cloudd ws-net show`).
pub fn table_text(w: &Want) -> String { table_with(w, None) }

/// The table, its counters starting from `carried` (name → packets, bytes) where given.
fn table_with(w: &Want, carried: Option<&BTreeMap<String, (u64, u64)>>) -> String {
    if w.mode == WsNetMode::Off { return t!("# mode off: there is no table inet {TABLE}\n") }
    let mut s = format!("table inet {TABLE} {{\n");
    for (name, v6, size) in &w.sets {
        let ty = if *v6 { "ipv6_addr . ipv6_addr . inet_service" } else { "ipv4_addr . ipv4_addr . inet_service" };
        s += &format!("\tset {name} {{ type {ty}; size {size}; flags dynamic,timeout; timeout 1h; }}\n");
    }
    for c in &w.counters {
        s += &match carried.and_then(|m| m.get(c)).filter(|(p, b)| *p > 0 || *b > 0) {
            Some((p, b)) => format!("\tcounter {c} {{ packets {p} bytes {b} }}\n"),
            None => format!("\tcounter {c} {{ }}\n"),
        };
    }
    for c in &w.chains {
        s += &format!("\tchain {} {{\n", c.name);
        if let Some(h) = c.hook { s += &format!("\t\t{}\n", base_spec(h)); }
        for r in &c.rules { s += &format!("\t\t{r}\n"); }
        s += "\t}\n";
    }
    s + "}\n"
}

/// The one transaction that puts `w` over what the kernel has (`have`: the table there, as read in this pass): the old
/// table deleted and the new one defined together — the kernel never holds half of either. A table of the same mode
/// hands its counts on: each counter of the new table starts from the old one's packets and bytes (the sets start
/// empty, so a triple may be counted once more); a change of mode starts them again. Under `off`: `delete table`, or
/// nothing.
pub fn transaction(w: &Want, have: Option<&Kernel>) -> String {
    let delete = if have.is_some() { format!("delete table inet {TABLE}\n") } else { String::new() };
    if w.mode == WsNetMode::Off { return delete }
    let carried = have.filter(|k| k.mode() == Some(w.mode)).map(|k| &k.values);
    delete + &table_with(w, carried)
}

/// What the kernel has of our table (`nft -j -t list table inet cloudos_wsnet`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kernel {
    pub chains: BTreeSet<String>,
    pub counters: BTreeMap<String, u64>,
    /// The same counters with their bytes: what a replacing table of the same mode starts from.
    pub values: BTreeMap<String, (u64, u64)>,
    /// The counting sets' declared sizes.
    pub set_sizes: BTreeMap<String, u64>,
    /// The version comment found in `ws_forward`.
    pub version: Option<String>,
    /// A hash of the listing without handles, counter values and set elements: what defines the table.
    pub fingerprint: String,
}

impl Kernel {
    fn mode(&self) -> Option<WsNetMode> { self.version.as_deref()?.strip_prefix(VERSION_PREFIX)?.split(':').next().and_then(WsNetMode::parse) }
    /// The store-only table: made before Docker answered.
    fn partial(&self) -> bool { self.version.as_deref().is_some_and(|v| v.ends_with(":partial")) }
}

/// The JSON of `nft -j -t list table`: chains, counters with their packets, the version, the fingerprint.
pub fn parse_kernel(json: &str) -> Result<Kernel> {
    let v: serde_json::Value = serde_json::from_str(json).context(said!("nft -j: not JSON"))?;
    let items = v.get("nftables").and_then(|x| x.as_array()).ok_or_else(|| anyhow!(said!("nft -j: no list nftables")))?;
    let mut k = Kernel::default();
    for item in items {
        if let Some(c) = item.get("chain") { if let Some(n) = c.get("name").and_then(|x| x.as_str()) { k.chains.insert(n.to_string()); } }
        if let Some(c) = item.get("counter") {
            if let Some(n) = c.get("name").and_then(|x| x.as_str()) {
                let (p, b) = (c.get("packets").and_then(|x| x.as_u64()).unwrap_or(0), c.get("bytes").and_then(|x| x.as_u64()).unwrap_or(0));
                k.counters.insert(n.to_string(), p);
                k.values.insert(n.to_string(), (p, b));
            }
        }
        if let Some(c) = item.get("set") {
            if let (Some(n), Some(size)) = (c.get("name").and_then(|x| x.as_str()), c.get("size").and_then(|x| x.as_u64())) { k.set_sizes.insert(n.to_string(), size); }
        }
        if let Some(r) = item.get("rule") {
            if r.get("chain").and_then(|x| x.as_str()) == Some("ws_forward") {
                if let Some(c) = r.get("comment").and_then(|x| x.as_str()).filter(|c| c.starts_with(VERSION_PREFIX)) { k.version = Some(c.to_string()); }
            }
        }
    }
    // only what varies between two reads of the same table: handles everywhere, the values of the counter objects (a
    // rule's counting key — `elem` of its `add` — stays in)
    fn strip(v: &serde_json::Value) -> serde_json::Value {
        match v {
            serde_json::Value::Object(m) => serde_json::Value::Object(m.iter().filter(|(k, _)| k.as_str() != "handle").map(|(k, x)| (k.clone(), strip(x))).collect()),
            serde_json::Value::Array(a) => serde_json::Value::Array(a.iter().map(strip).collect()),
            x => x.clone(),
        }
    }
    let unvalued = |item: &serde_json::Value| -> serde_json::Value {
        let mut i = strip(item);
        if let Some(c) = i.get_mut("counter").and_then(|c| c.as_object_mut()) { c.remove("packets"); c.remove("bytes"); }
        i
    };
    use sha2::Digest;
    let defining: Vec<serde_json::Value> = items.iter().filter(|i| i.get("metainfo").is_none()).map(unvalued).collect();
    k.fingerprint = sha2::Sha256::digest(serde_json::to_string(&defining)?.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    Ok(k)
}

pub type BoxFut<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What the module asks of the host: the real one, or a stand-in in the tests.
pub trait Host: Send + Sync {
    /// `nft -j -t list table inet cloudos_wsnet` (terse: no set elements); None — there is no such table.
    fn nft_list(&self) -> BoxFut<'_, Result<Option<String>>>;
    /// `nft -f -` with this input: one transaction.
    fn nft_apply(&self, input: String) -> BoxFut<'_, Result<()>>;
    /// `ip -4 route show table 52`: Tailscale's routes; empty when there is no such table.
    fn ts_routes(&self) -> BoxFut<'_, Result<String>>;
    /// The host's own IPv4 addresses.
    fn addrs(&self) -> Vec<Ipv4Addr>;
    /// A file of the host; None — not there or not readable.
    fn read(&self, path: &str) -> Option<String>;
    /// The IPv4 addresses of a name; None — no answer.
    fn lookup(&self, host: String, port: u16) -> BoxFut<'_, Option<Vec<Ipv4Addr>>>;
    /// The clocks a trial of a mode is measured by (`wstrial.rs`).
    fn now(&self) -> Now { Now::of(crate::login::now_secs(), self.read("/proc/sys/kernel/random/boot_id"), self.read("/proc/uptime")) }
}

/// The machine the core runs on. The tests of this crate never touch its firewall or routes.
pub struct RealHost;

/// The addresses of every interface (getifaddrs).
fn local_addrs() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    // SAFETY: getifaddrs gives a list that is only read here and freed once
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 { return out }
        let mut p = list;
        while !p.is_null() {
            let a = (*p).ifa_addr;
            if !a.is_null() && i32::from((*a).sa_family) == libc::AF_INET {
                let sin = &*(a as *const libc::sockaddr_in);
                out.push(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out.sort();
    out.dedup();
    out
}

impl Host for RealHost {
    fn nft_list(&self) -> BoxFut<'_, Result<Option<String>>> {
        Box::pin(async move {
            if cfg!(test) { bail!("nft is not run from tests") }
            let o = crate::setup::run("nft", &["-j", "-t", "list", "table", "inet", TABLE], Duration::from_secs(10)).await?;
            let err = String::from_utf8_lossy(&o.stderr);
            if !o.status.success() {
                if err.contains("No such file or directory") { return Ok(None) }
                bail!("nft -j -t list table inet {TABLE}: {}", err.trim())
            }
            Ok(Some(String::from_utf8_lossy(&o.stdout).into_owned()))
        })
    }

    fn nft_apply(&self, input: String) -> BoxFut<'_, Result<()>> {
        Box::pin(async move {
            if cfg!(test) { bail!("nft is not run from tests") }
            use tokio::io::AsyncWriteExt;
            let mut child = tokio::process::Command::new("nft").args(["-f", "-"])
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped())
                .kill_on_drop(true).spawn().context("nft")?;
            let mut stdin = child.stdin.take().ok_or_else(|| anyhow!(said!("nft: no stdin")))?;
            let run = async move {
                stdin.write_all(input.as_bytes()).await?;
                drop(stdin);
                child.wait_with_output().await
            };
            let o = tokio::time::timeout(Duration::from_secs(20), run).await.map_err(|_| anyhow!(said!("nft -f: did not answer in 20 s")))??;
            if !o.status.success() { bail!("nft -f: {}", String::from_utf8_lossy(&o.stderr).trim()) }
            Ok(())
        })
    }

    fn ts_routes(&self) -> BoxFut<'_, Result<String>> {
        Box::pin(async move {
            if cfg!(test) { bail!("ip is not run from tests") }
            let o = crate::setup::run("ip", &["-4", "route", "show", "table", "52"], Duration::from_secs(5)).await?;
            let err = String::from_utf8_lossy(&o.stderr);
            if !o.status.success() {
                // no Tailscale: no table 52
                if err.contains("does not exist") { return Ok(String::new()) }
                bail!("ip -4 route show table 52: {}", err.trim())
            }
            Ok(String::from_utf8_lossy(&o.stdout).into_owned())
        })
    }

    fn addrs(&self) -> Vec<Ipv4Addr> { local_addrs() }

    fn read(&self, path: &str) -> Option<String> { std::fs::read_to_string(path).ok() }

    fn lookup(&self, host: String, port: u16) -> BoxFut<'_, Option<Vec<Ipv4Addr>>> {
        Box::pin(async move {
            let r = tokio::net::lookup_host((host.as_str(), port)).await.ok()?;
            let v: Vec<Ipv4Addr> = r.filter_map(|a| match a.ip() { IpAddr::V4(v) => Some(v), IpAddr::V6(_) => None }).collect();
            (!v.is_empty()).then_some(v)
        })
    }
}

/// What one pass did.
#[derive(Debug, Default)]
pub struct Applied {
    pub changed: Vec<String>,
    /// What the kernel has after the pass, as read back; `known: false` — it could not be read.
    pub kernel: Option<Kernel>,
    pub known: bool,
    /// The version and fingerprint of what is in the kernel now, when it is the wanted table.
    pub put: Option<(String, String)>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

/// Read the table back (terse). When it is not the wanted version, or it is but no longer what was put (`kept`: version and
/// fingerprint of the last put), one transaction; then read it back again. An error only when the table cannot be read.
pub async fn apply(h: &dyn Host, want: &Want, kept: Option<&(String, String)>) -> Result<Applied> {
    let before = match h.nft_list().await.and_then(|j| j.map(|j| parse_kernel(&j)).transpose()) {
        Ok(k) => k,
        Err(e) => return Ok(Applied { known: false, error: Some(t!("the table inet {TABLE} was not read or is not understood: {e:#} — so it was not replaced")), ..Default::default() }),
    };
    let mut a = Applied { known: true, ..Default::default() };
    let current = match &before {
        None => want.mode == WsNetMode::Off,
        Some(k) if want.mode == WsNetMode::Off || k.version.as_deref() != Some(want.version.as_str()) => false,
        Some(k) => match kept {
            Some((v, f)) if *v == want.version && *f != k.fingerprint => { a.notes.push(t!("the table inet {TABLE} in the kernel was changed by hand — it was put in place anew")); false }
            _ => true,
        },
    };
    if current {
        a.put = before.as_ref().filter(|_| want.mode != WsNetMode::Off).map(|k| (want.version.clone(), k.fingerprint.clone()));
        a.kernel = before;
        return Ok(a);
    }
    match h.nft_apply(transaction(want, before.as_ref())).await {
        Ok(()) => a.changed.push(if want.mode == WsNetMode::Off { t!("the table inet {TABLE} was taken down") } else { t!("table inet {TABLE}: {}", want.version) }),
        Err(e) => a.error = Some(t!("the table inet {TABLE} is not in place: {e:#}")),
    }
    match h.nft_list().await {
        Ok(j) => {
            a.kernel = j.map(|j| parse_kernel(&j)).transpose().unwrap_or(None);
            a.put = a.kernel.as_ref().filter(|k| want.mode != WsNetMode::Off && k.version.as_deref() == Some(want.version.as_str())).map(|k| (want.version.clone(), k.fingerprint.clone()));
        }
        Err(_) => a.known = false,
    }
    Ok(a)
}

/// Our table taken away with nothing but the kernel: the roll-back step for when the core's settings or its store do not read.
pub async fn take_away(h: &dyn Host) -> Result<Vec<String>> {
    let a = apply(h, &Want::off(), None).await?;
    match a.error { Some(e) => Err(anyhow!(e)), None => Ok(a.changed) }
}

/// What the status says about the kernel when it differs from what is configured, or when it was left as it is (`left`);
/// None — it holds what it should.
fn kernel_note(mode: WsNetMode, want: Option<&Want>, known: bool, k: Option<&Kernel>, left: bool) -> Option<String> {
    if !known { return Some(t!("what the kernel has is unknown: the table inet {TABLE} was not read — so it was not replaced")) }
    let partial = |k: &Kernel| if k.partial() { t!(", without what Docker knows (of the published ports only Coder, without the gate rules)") } else { "" };
    if left {
        return Some(match k {
            Some(k) => t!("Docker did not answer — a table is left in the kernel, mode: {}{}", k.mode().map(|x| x.as_str()).unwrap_or(t!("unknown")), partial(k)),
            None => t!("Docker did not answer — there is no table inet {TABLE} in the kernel"),
        });
    }
    match (mode, k) {
        (m, Some(k)) if m != WsNetMode::Off && k.mode() == Some(m) && k.partial() && want.is_none_or(|w| w.version.as_str() == k.version.as_deref().unwrap_or_default()) => Some(t!("there is a table in the kernel, mode: {}{}", m.as_str(), partial(k))),
        (WsNetMode::Off, None) => None,
        (WsNetMode::Off, Some(k)) => Some(t!("a table is still in the kernel: {}", k.version.as_deref().unwrap_or(t!("without a version")))),
        (_, None) => Some(t!("there is no table inet {TABLE} in the kernel — there are no rules")),
        (m, Some(k)) if k.mode() != Some(m) => Some(t!("the table in the kernel has the mode: {}, the one configured: {}", k.mode().map(|x| x.as_str()).unwrap_or(t!("unknown")), m.as_str())),
        (_, Some(k)) => match want { Some(w) if k.version.as_deref() != Some(w.version.as_str()) => Some(t!("the table in the kernel is of another version ({}), {} is needed", k.version.as_deref().unwrap_or(t!("without a version")), w.version)), _ => None },
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The gates' way out: names and resolvers; Tailscale's routes

/// `https://host[:port]` (as `normalize_external_url` keeps an external provider's address) → (host, port), the port by
/// the scheme when none is given. None for an IPv6 literal: the gates go out over IPv4 only.
pub fn host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let auth = rest.split(['/', '?', '#']).next()?;
    let auth = auth.rsplit_once('@').map(|(_, h)| h).unwrap_or(auth);
    if auth.starts_with('[') { return None }
    let (host, port) = match auth.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (auth, match scheme.to_ascii_lowercase().as_str() { "https" => 443, "http" => 80, _ => return None }),
    };
    (!host.is_empty()).then(|| (host.to_ascii_lowercase(), port))
}

/// The resolvers a gate's DNS goes to through the bridge, from the host alone (never from a file a gate can write), and a
/// note when none is known. Docker's resolver answers the gate and asks the servers of Docker's own `dns` setting
/// (daemon.json), else those of the host's /etc/resolv.conf — from the gate's namespace, through the bridge. A loopback
/// one (systemd-resolved's stub `127.0.0.53`) it asks from the host's own namespace: no forwarded traffic at all, so a
/// stub alone needs no rule and no note.
pub fn gate_resolvers(resolv: Option<&str>, daemon: Option<&str>) -> (Vec<Ipv4Addr>, Option<String>) {
    let configured: Vec<Ipv4Addr> = daemon.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .and_then(|v| v.get("dns").and_then(|d| d.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()?.trim().parse().ok()).collect()))
        .unwrap_or_default();
    let named: Vec<Ipv4Addr> = resolv.map(|t| t.lines().filter_map(|l| {
        let mut w = l.split_whitespace();
        if w.next() != Some("nameserver") { return None }
        w.next()?.parse::<Ipv4Addr>().ok()
    }).collect()).unwrap_or_default();
    let mut v: Vec<Ipv4Addr> = if configured.is_empty() { named.clone() } else { configured.clone() };
    v.retain(|a| !a.is_loopback());
    v.sort();
    v.dedup();
    let stub = configured.is_empty() && !named.is_empty() && named.iter().all(Ipv4Addr::is_loopback);
    let note = (v.is_empty() && !stub).then(|| t!("DNS for the gates: resolver not found (there are no addresses in /etc/resolv.conf of the host and in the dns setting of Docker) — DNS over the network is closed to the gates").to_string());
    (v, note)
}

/// Tailscale's table (`ip -4 route show table 52`): the subnet routes to refuse — those outside the tailnet range and the
/// private ranges, which are refused anyway — and whether its default route is there (an exit node is in use).
pub fn ts_routes(text: &str) -> (Vec<String>, bool) {
    let (mut v, mut exit) = (Vec::new(), false);
    let refused: Vec<(u32, u8)> = std::iter::once(TAILNET).chain(PRIVATE).filter_map(parse_cidr).collect();
    for l in text.lines() {
        let t: Vec<&str> = l.split_whitespace().collect();
        let Some(first) = t.first() else { continue };
        if !t.windows(2).any(|w| w[0] == "dev" && w[1] == TS_IFACE) { continue }
        if *first == "default" { exit = true; continue }
        // `throw`, `unreachable` and the like carry their type first: not a prefix
        let Some((a, p)) = parse_cidr(first) else { continue };
        if p == 0 { exit = true; continue }
        let net = mask(a, p);
        if refused.iter().any(|(n, np)| *np <= p && mask(net, *np) == *n) { continue }
        v.push(format!("{}/{p}", Ipv4Addr::from(net)));
    }
    (nets(&v), exit)
}

/// The addresses to allow for a provider's name: what it resolved to now, and what it resolved to within `ADDR_KEEP`, each
/// with the time it was last in an answer (unix seconds, `SEEN_STEP` exact). A failed lookup (None) forgets nothing: the
/// gate cannot be cut off from its provider by a moment of DNS trouble. A clock that was moved back keeps an address
/// `ADDR_KEEP` from then on, not longer.
pub fn remember(cache: &mut BTreeMap<Ipv4Addr, i64>, fresh: Option<&[Ipv4Addr]>, now: i64) -> Vec<Ipv4Addr> {
    if let Some(list) = fresh.filter(|l| !l.is_empty()) {
        for t in cache.values_mut() { *t = now.min(*t); }
        for a in list {
            let t = cache.entry(*a).or_insert(now);
            if now - *t >= SEEN_STEP { *t = now; }
        }
        cache.retain(|_, t| now - *t < ADDR_KEEP);
    }
    cache.keys().copied().collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// State, the view, the passes

/// The mode, the counts and what the last pass found.
pub struct WsNetState {
    /// The mode outside a trial, and where it is set: `CLOUDD_WS_NET` or `install`. `cloudd ws-net keep` changes it.
    base: std::sync::RwLock<(WsNetMode, &'static str)>,
    /// The trial of a mode this process knows of (`wstrial.rs`), and the one it has seen to be over.
    trial: std::sync::RwLock<Option<Trial>>,
    over: std::sync::Mutex<Option<String>>,
    /// Since when the running core holds its mode (`Service::ws_net_hold`), and whether the store has that.
    held: std::sync::RwLock<Option<Held>>,
    held_stored: AtomicBool,
    /// A write of the trial's record has failed and that has been said (`Service::ws_net_trial_written`).
    unwritten: AtomicBool,
    /// The trial whose `keep` was in the store before this process read its environment: the file has it already.
    kept_before: Option<String>,
    /// The core is being stopped: the mode of before holds, trial or not.
    stopping: AtomicBool,
    /// This is the running core, not a command beside it.
    core: AtomicBool,
    /// A trial has come to be known (`trial_comes`).
    known: tokio::sync::Notify,
    /// Whether a stop would take the table of a trial back now (`guarded`); in a process that nobody stops — true.
    guard: tokio::sync::watch::Sender<bool>,
    /// Held while the table is read and changed — never across a wait for Docker or DNS.
    lock: tokio::sync::Mutex<()>,
    /// Each pass takes a number before its waits; `applied` is the number of the last one that changed the kernel: an
    /// older pass whose waits ended later does not put back what a newer one replaced.
    ticket: AtomicU64,
    applied: AtomicU64,
    /// `CLOUDD_FIREWALL=off` (read at start, with the env file): the table is taken away and stays away.
    firewall_off: AtomicBool,
    host: std::sync::RwLock<Arc<dyn Host>>,
    inner: std::sync::Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The kernel's counters of the mode in force, as of the last read.
    live: BTreeMap<(String, String), u64>,
    checked_at: Option<String>,
    error: Option<String>,
    notes: Vec<String>,
    /// What the kernel holds when it differs from what is configured.
    kernel_note: Option<String>,
    /// The providers of the last table the kernel was seen to carry: what the gates may be told of under `enforce`.
    allowed: Providers,
    /// Docker's part of the facts as the newest pass that got an answer read it, with that pass's number.
    facts: Option<(u64, NetFacts)>,
    /// The version the kernel's table carried at the last read.
    kernel_version: Option<String>,
    /// The chains of the last table the kernel was seen to carry, with its version.
    applied: Option<(String, Vec<NftChain>)>,
    /// Projects whose counts together reached the size of their set: the count is then incomplete.
    full: BTreeMap<String, u64>,
    /// The version and fingerprint of the last table put (also in kv `ws_net.kernel`).
    kept: Option<(String, String)>,
    /// Exceptions (address, port) checked against the host's addresses and Docker's networks in this process.
    checked: BTreeSet<(String, Option<u16>)>,
}

/// The mode of an installation where `CLOUDD_WS_NET` is not set: `enforce` when it started without a database (a new one —
/// the installer's own criterion for `CLOUDD_LOOPBACK_KEY`), `off` when it had one. An update must not put rules into
/// the firewall of a running installation by itself — even counting ones: the owner turns `report` on (a week of
/// counters comes first), with a roll-back at hand, and `enforce` after it.
pub fn install_default(fresh: bool) -> WsNetMode { if fresh { WsNetMode::Enforce } else { WsNetMode::Off } }

impl WsNetState {
    /// The mode in force: `env` when set; else the installation's default, decided at the first start and remembered. A trial
    /// that runs is taken up again.
    pub fn load(store: &Store, env: Option<WsNetMode>, fresh: bool) -> Self {
        let firewall_off = std::env::var("CLOUDD_FIREWALL").map(|v| v == "off").unwrap_or(false);
        let stored = store.get_kv(KV_DEFAULT).ok().flatten().and_then(|v| v.as_str().and_then(WsNetMode::parse));
        let default = stored.unwrap_or_else(|| {
            let m = install_default(fresh);
            if let Err(e) = store.put_kv(KV_DEFAULT, &serde_json::json!(m.as_str())) { tracing::warn!("workspace network: the default mode was not recorded: {e:#}"); }
            m
        });
        let (mode, set_by) = match env { Some(m) => (m, "CLOUDD_WS_NET"), None => (default, "install") };
        let stored = Trial::stored(store);
        let kept = store.get_kv(KV_KERNEL).ok().flatten().and_then(|v| Some((v.get("version")?.as_str()?.to_string(), v.get("fingerprint")?.as_str()?.to_string())));
        Self {
            base: std::sync::RwLock::new((mode, set_by)), trial: std::sync::RwLock::new(stored.clone().filter(|t| !t.kept && t.before == mode)), held: Default::default(),
            kept_before: stored.filter(|t| t.kept).map(|t| t.id), stopping: AtomicBool::new(false), over: Default::default(), core: AtomicBool::new(false), held_stored: AtomicBool::new(false), unwritten: AtomicBool::new(false), known: Default::default(), guard: tokio::sync::watch::channel(true).0, lock: Default::default(), ticket: AtomicU64::new(0), applied: AtomicU64::new(0), firewall_off: AtomicBool::new(firewall_off),
            host: std::sync::RwLock::new(Arc::new(RealHost)), inner: std::sync::Mutex::new(Inner { kept, ..Default::default() }),
        }
    }

    pub(crate) fn host(&self) -> Arc<dyn Host> { self.host.read().unwrap_or_else(|e| e.into_inner()).clone() }
    #[cfg(test)]
    pub(crate) fn set_host(&self, h: Arc<dyn Host>) { *self.host.write().unwrap_or_else(|e| e.into_inner()) = h; }
    #[cfg(test)]
    pub(crate) fn set_firewall_off(&self, off: bool) { self.firewall_off.store(off, Ordering::SeqCst); }
    /// The mode outside a trial and where it is set.
    pub fn base(&self) -> (WsNetMode, &'static str) { *self.base.read().unwrap_or_else(|e| e.into_inner()) }
    pub(crate) fn set_base(&self, mode: WsNetMode, set_by: &'static str) { *self.base.write().unwrap_or_else(|e| e.into_inner()) = (mode, set_by); }
    /// The trial this process knows of, with the seconds left of it: 0 — it is over, though nobody has put it away yet. One that
    /// was over once stays so, whatever a clock says later.
    pub fn trial(&self) -> Option<(Trial, i64)> {
        let t = self.trial.read().unwrap_or_else(|e| e.into_inner()).clone()?;
        let mut over = self.over.lock().unwrap_or_else(|e| e.into_inner());
        let left = if over.as_deref() == Some(t.id.as_str()) { 0 } else { t.left(&self.host().now()) };
        if left == 0 { *over = Some(t.id.clone()); }
        Some((t, left))
    }
    pub(crate) fn set_trial(&self, t: Option<Trial>) {
        let some = t.is_some();
        *self.trial.write().unwrap_or_else(|e| e.into_inner()) = t;
        if some { self.known.notify_one(); }
    }
    /// Until this process knows of a trial.
    pub async fn trial_comes(&self) { while self.trial().is_none() { self.known.notified().await; } }
    /// A running core can be stopped, and then takes the table of a trial back (`main.rs`, `stop_in_a_trial`) — as soon as it
    /// has taken the signals over, which it does when a trial comes. Until that is done (`guard_stands`) no such table is put:
    /// a stop would leave it for good.
    pub fn guard_comes(&self) { self.guard.send_replace(false); }
    pub fn guard_stands(&self) { self.guard.send_replace(true); }
    /// …a moment; one that does not come at all does not hold a trial up.
    async fn guarded(&self) { let _ = tokio::time::timeout(Duration::from_secs(2), self.guard.subscribe().wait_for(|on| *on)).await; }
    pub fn held(&self) -> Option<Held> { self.held.read().unwrap_or_else(|e| e.into_inner()).clone() }
    pub(crate) fn set_held(&self, h: Held) { *self.held.write().unwrap_or_else(|e| e.into_inner()) = Some(h); }
    /// Whether it was so before.
    pub(crate) fn set_unwritten(&self, yes: bool) -> bool { self.unwritten.swap(yes, Ordering::SeqCst) }
    pub(crate) fn held_stored(&self) -> bool { self.held_stored.load(Ordering::SeqCst) }
    pub(crate) fn set_held_stored(&self, yes: bool) { self.held_stored.store(yes, Ordering::SeqCst); }
    pub(crate) fn kept_before(&self) -> Option<String> { self.kept_before.clone() }
    pub(crate) fn set_stopping(&self) { self.stopping.store(true, Ordering::SeqCst); }
    pub fn set_core(&self) { self.core.store(true, Ordering::SeqCst); }
    pub(crate) fn is_core(&self) -> bool { self.core.load(Ordering::SeqCst) }
    pub(crate) fn stopping(&self) -> bool { self.stopping.load(Ordering::SeqCst) }
    /// The trial's mode while it runs: measured by the clocks now, whether or not anybody has looked since.
    fn trial_mode(&self) -> Option<WsNetMode> { if self.stopping() { None } else { self.trial().filter(|(_, left)| *left > 0).map(|(t, _)| t.mode) } }
    /// The mode set now: the trial's until its time is up, else the one outside it.
    pub fn mode(&self) -> WsNetMode { self.trial_mode().unwrap_or_else(|| self.base().0) }
    /// Where it is set: `trial`, `CLOUDD_WS_NET` or `install`.
    pub fn set_by(&self) -> &'static str { if self.trial_mode().is_some() { "trial" } else { self.base().1 } }
    pub fn firewall_off(&self) -> bool { self.firewall_off.load(Ordering::SeqCst) }
    /// The mode the kernel is to have: `off` under `CLOUDD_FIREWALL=off`.
    pub fn effective(&self) -> WsNetMode { if self.firewall_off() { WsNetMode::Off } else { self.mode() } }
    /// Whether the gate of `project` may be told of this address of a provider: under `enforce` only what the table in the
    /// kernel lets it reach; otherwise nothing is refused.
    pub(crate) fn gate_may(&self, project: &str, to: (Ipv4Addr, u16)) -> bool {
        self.effective() != WsNetMode::Enforce || self.inner().allowed.get(project).is_some_and(|v| v.contains(&to))
    }
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Docker's part of the facts from the newest pass that got an answer.
    fn facts(&self) -> Option<NetFacts> { self.inner().facts.as_ref().map(|(_, f)| f.clone()) }
    /// Keep Docker's part as pass `ticket` read it — unless a newer pass has kept its own already.
    fn keep_facts(&self, ticket: u64, f: &NetFacts) {
        let mut i = self.inner();
        if i.facts.as_ref().is_none_or(|(t, _)| *t <= ticket) { i.facts = Some((ticket, f.clone())); }
    }

    /// The counts of the mode in force by project: different (source, address, port) triples refused or that would be,
    /// each at most once an hour.
    pub fn by_project(&self) -> BTreeMap<String, NetCounts> {
        let i = self.inner();
        let mut out: BTreeMap<String, NetCounts> = BTreeMap::new();
        for ((p, k), n) in i.live.iter().filter(|(_, n)| **n > 0) {
            let c = out.entry(p.clone()).or_default();
            match k.as_str() { "tailnet" => c.tailnet += n, "private" => c.private += n, "port" => c.port += n, "gate" => c.gate += n, "spoof" => c.spoof += n, _ => {} }
        }
        for p in i.full.keys() { if let Some(c) = out.get_mut(p) { c.full = true; } }
        out
    }

    /// The same for one project, or for all (with what was counted under `-`).
    pub fn counts(&self, project: Option<&str>) -> NetCounts {
        self.by_project().into_iter().filter(|(p, _)| project.is_none_or(|x| x == p)).fold(NetCounts::default(), |a, (_, c)| NetCounts {
            tailnet: a.tailnet + c.tailnet, private: a.private + c.private, port: a.port + c.port, gate: a.gate + c.gate, spoof: a.spoof + c.spoof, full: a.full || c.full,
        })
    }

    /// What a read of the kernel says: the counters of `mode`, the version. The panel guard's probe is counted in the
    /// kernel like a project, but it is the core's own: the counts are the workspaces'.
    fn read_kernel(&self, mode: WsNetMode, k: Option<&Kernel>) {
        let mut i = self.inner();
        i.live = k.map(|k| k.counters.iter().filter_map(|(name, n)| parse_counter(name).filter(|(m, p, _)| *m == mode && p != crate::panelguard::CANARY).map(|(_, p, kind)| ((p, kind), *n))).collect()).unwrap_or_default();
        i.kernel_version = k.and_then(|k| k.version.clone());
        let mut sums: BTreeMap<String, u64> = BTreeMap::new();
        for ((p, _), n) in &i.live { *sums.entry(p.clone()).or_default() += n; }
        i.full = sums.into_iter().filter(|(p, n)| k.and_then(|k| k.set_sizes.get(&set_name(p, false))).is_some_and(|size| *n >= *size)).collect();
    }
}

impl Service {
    /// The projects as the rules see them, from the store: subnet, reachable published ports with their protocols (only
    /// Coder's until Docker has answered), exceptions — checked again against the host (one that does not stand is
    /// dropped and named in the notes); until Docker has answered only those this process has checked already.
    pub(crate) fn ws_net_projects(&self, facts: &NetFacts, notes: &mut Vec<String>) -> Result<Vec<ProjectNet>> {
        let base = &self.cfg.project_subnet_base;
        let (grants, apps, previews) = (self.store.list_grants(None)?, self.store.list_apps()?, self.store.previews()?);
        let mut list = self.store.list_projects()?;
        list.sort_by(|a, b| a.name.cmp(&b.name));
        let mut out = Vec::new();
        for st in list {
            if !has_bridge(&st.name) { notes.push(t!("project {}: the name is longer than 11 characters — there is no bridge net-{}, and no rules for it", st.name, st.name)); continue }
            let exceptions = match normalize_exceptions(st.spec.net.exceptions.clone(), base) {
                Ok(e) => e,
                Err(e) => { notes.push(t!("project {}: the exceptions were not applied — {e:#}", st.name)); vec![] }
            };
            let exceptions = exceptions.into_iter().filter(|e| {
                if !facts.docker {
                    let known = self.wsnet.inner().checked.contains(&(e.to.clone(), e.port));
                    if !known { notes.push(t!("project {}: the exception {} is not applied yet — Docker did not answer, it has not been checked since this start", st.name, e.to)); }
                    return known;
                }
                match exception_conflict(e, facts) {
                    Some(why) => { notes.push(t!("project {}: the exception {} was not applied — {why}", st.name, e.to)); false }
                    None => { self.wsnet.inner().checked.insert((e.to.clone(), e.port)); true }
                }
            }).collect();
            let ports = if facts.docker { with_protocols(&project_ports(self.cfg.coder_port, &st.name, &grants, &apps, &previews), &facts.published) } else { vec![(self.cfg.coder_port, "tcp")] };
            out.push(ProjectNet { subnet: st.subnet(base), gateway: st.gateway(base).parse().unwrap_or(Ipv4Addr::UNSPECIFIED), ports, exceptions, name: st.name });
        }
        // the panel guard's probe (`panelguard.rs`) is judged as a project that holds no grants — no published port, no
        // exception — so that it meets what a workspace meets, and its packets are not counted under `-`. Its name is no
        // stored project's; its counts are left out of the view (`read_kernel`)
        if self.cfg.panel_guard != crate::config::PanelGuard::Off {
            let (subnet, gateway, _) = crate::panelguard::canary_net(base);
            out.push(ProjectNet { name: crate::panelguard::CANARY.into(), subnet, gateway: gateway.parse().unwrap_or(Ipv4Addr::UNSPECIFIED), ports: vec![], exceptions: vec![] });
        }
        Ok(out)
    }

    /// Docker's part of the facts: its bridge networks (a bridge whose name may not go into the table is skipped with a
    /// note), the gates of the projects on them, the published ports.
    async fn ws_net_docker(&self) -> Result<NetFacts> {
        let nets = self.docker.docker.list_networks(None::<bollard::query_parameters::ListNetworksOptions>).await.context(said!("the list of networks"))?;
        let list = self.docker.docker.list_containers(Some(bollard::query_parameters::ListContainersOptions { all: false, ..Default::default() })).await.context(said!("the list of containers"))?;
        let projects: BTreeSet<String> = self.store.list_projects()?.into_iter().map(|p| p.name).collect();
        let mut f = NetFacts { docker: true, ..Default::default() };
        let mut v6_nets: Vec<String> = Vec::new();
        for n in nets {
            let name = n.name.clone().unwrap_or_default();
            let iface = crate::perimeter::bridge_names(&[(n.id.clone().unwrap_or_default(), n.driver.clone().unwrap_or_default(), n.options.as_ref().and_then(|o| o.get("com.docker.network.bridge.name").cloned()))]).into_iter().next();
            let Some(iface) = iface else { continue };
            if !iface_ok(&iface) {
                f.docker_notes.push(t!("Docker network {name:?}: the bridge name {iface:?} has characters that are not allowed — the bridge is skipped, no rules apply to the gates on it"));
                continue;
            }
            let mut subnets: Vec<String> = n.ipam.and_then(|i| i.config).unwrap_or_default().into_iter().filter_map(|c| c.subnet).filter(|s| parse_cidr(s).is_some()).collect();
            subnets.sort();
            if name == EGRESS_NET { f.egress = Some(iface.clone()); }
            f.bridges.push(DockerNet { name, iface, subnets });
        }
        f.bridges.sort_by(|a, b| a.name.cmp(&b.name));
        for c in list {
            for port in c.ports.unwrap_or_default() {
                let proto = match port.typ { Some(bollard::models::PortTypeEnum::TCP) => "tcp", Some(bollard::models::PortTypeEnum::UDP) => "udp", _ => continue };
                if let Some(p) = port.public_port { f.published.entry(p).or_default().insert(proto); }
            }
            let gate = c.labels.as_ref().and_then(|l| l.get("cloudos.kind")).is_some_and(|k| k == "gate");
            let project = c.names.unwrap_or_default().into_iter().find_map(|n| n.trim_start_matches('/').strip_prefix("gate-").map(str::to_string));
            let Some(project) = project.filter(|p| gate && projects.contains(p)) else { continue };
            for (net, ep) in c.network_settings.and_then(|s| s.networks).unwrap_or_default() {
                let Some(b) = f.bridges.iter().find(|b| b.name == net) else { continue };
                if let Some(ip) = ep.ip_address.as_deref().and_then(|a| a.parse::<Ipv4Addr>().ok()) { f.gates.push((project.clone(), b.iface.clone(), ip)); }
                if let Some(ip6) = ep.global_ipv6_address.as_deref().filter(|a| !a.is_empty()).and_then(|a| a.parse::<std::net::Ipv6Addr>().ok()) {
                    f.gates6.push((project.clone(), b.iface.clone(), ip6));
                    if !v6_nets.contains(&net) { v6_nets.push(net.clone()); }
                }
            }
        }
        f.gates.sort();
        f.gates6.sort();
        for net in v6_nets { f.docker_notes.push(t!("Docker network {net:?}: the gate has an IPv6 address on it — the gate rules apply to it, the gate has no way out over IPv6")); }
        Ok(f)
    }

    /// What the host has now. Docker is waited for `DOCKER_WAIT` at most; when it does not answer, its part from the newest
    /// pass that got an answer is used, and without one there is none (`docker: false`). Pass `ticket` keeps what it read
    /// unless a newer pass kept its own.
    async fn ws_net_facts(&self, ticket: u64, wait_docker: bool, notes: &mut Vec<String>) -> NetFacts {
        let host = self.wsnet.host();
        let mut facts = if !wait_docker { NetFacts::default() } else {
            match tokio::time::timeout(DOCKER_WAIT, self.ws_net_docker()).await {
                Ok(Ok(f)) => { self.wsnet.keep_facts(ticket, &f); f }
                failed => {
                    let why = match failed { Ok(Err(e)) => format!("{e:#}"), _ => t!("did not answer in {} s", DOCKER_WAIT.as_secs()) };
                    match self.wsnet.facts() {
                        Some(f) => { notes.push(t!("Docker: {why} — the networks, gates and ports of the last pass are used")); f }
                        None => { notes.push(format!("Docker: {why}")); NetFacts::default() }
                    }
                }
            }
        };
        notes.extend(facts.docker_notes.iter().cloned());
        facts.host_addrs = host.addrs();
        let (dns, note) = gate_resolvers(host.read("/etc/resolv.conf").as_deref(), host.read("/etc/docker/daemon.json").as_deref());
        facts.gate_dns = dns;
        if facts.docker && !facts.gates.is_empty() { notes.extend(note); }
        let (routes, exit) = match tokio::time::timeout(Duration::from_secs(5), host.ts_routes()).await {
            Ok(Ok(text)) => ts_routes(&text),
            failed => {
                let why = match failed { Ok(Err(e)) => format!("{e:#}"), _ => t!("no answer in 5 s").to_string() };
                notes.push(t!("the Tailscale routes (table 52) were not read: {why} — of the tailnet only the range {TAILNET} is closed"));
                (vec![], false)
            }
        };
        (facts.ts_routes, facts.exit_node) = (routes, exit);
        if facts.exit_node { notes.push(t!("a Tailscale exit node is in use: the internet traffic of workspaces goes through {TS_IFACE} and is allowed; the addresses of the tailnet and the Tailscale subnet routes are closed")); }
        facts
    }

    /// The providers each project's gate may reach. A provider whose address does not parse or whose name does not
    /// resolve contributes none and is named in the notes; the gate rules stay. The names are looked up all at once,
    /// `DNS_WAIT` at most (`gateaddr.rs`).
    async fn ws_net_providers(&self, projects: &[ProjectNet], notes: &mut Vec<String>) -> Providers {
        let names: BTreeSet<&str> = projects.iter().map(|p| p.name.as_str()).collect();
        let mut wanted: Vec<(String, (String, u16))> = Vec::new();
        for g in self.store.list_grants(None).unwrap_or_default().iter().filter(|g| names.contains(g.project.as_str())) {
            let Ok(Some(app)) = self.store.get_app(&g.app) else { continue };
            if app.manifest.kind != AppKind::External { continue }
            match self.external_target(&app).ok().and_then(|(url, _)| host_port(&url)) {
                Some(t) => wanted.push((g.project.clone(), t)),
                None => notes.push(t!("provider {}: the address is not understood — the gate of project {} does not let anything through to it", app.name, g.project)),
            }
        }
        let targets: BTreeSet<(String, u16)> = wanted.iter().map(|(_, t)| t.clone()).collect();
        let found = self.provider_addrs(&targets, Duration::ZERO).await;
        for (name, _) in &targets {
            let Some(a) = found.get(name) else { continue };
            if a.known.is_empty() { notes.push(t!("{name}: the provider's address is not known yet (the name did not resolve) — the gate does not let anything through to it")); }
            else if a.fresh.is_none() { notes.push(t!("{name}: the name did not resolve — the former addresses are kept: {}", a.known.keys().map(|a| a.to_string()).collect::<Vec<_>>().join(", "))); }
        }
        let mut out: Providers = BTreeMap::new();
        // read after the look-up: a gate is told only of addresses the list has by then
        let told = self.gates_told();
        for project in wanted.iter().map(|(p, _)| p).collect::<BTreeSet<_>>() {
            // whatever its gate was told and may still use, too: an address leaves its file first, this list after
            let uses: Vec<(Ipv4Addr, u16)> = told.get(project).map(|t| t.uses().collect()).unwrap_or_default();
            if !uses.is_empty() { out.insert(project.clone(), uses); }
        }
        for (project, (name, port)) in wanted {
            let Some(a) = found.get(&name).filter(|a| !a.known.is_empty()) else { continue };
            out.entry(project).or_default().extend(a.known.keys().map(|a| (*a, port)));
        }
        for v in out.values_mut() { v.sort(); v.dedup(); }
        out
    }

    /// The table for `mode`, the notes, and whether Docker's part is known.
    async fn ws_net_want_as(&self, mode: WsNetMode, ticket: u64, wait_docker: bool) -> Result<(Want, Vec<String>, bool)> {
        let mut notes = Vec::new();
        if mode == WsNetMode::Off { return Ok((Want::off(), notes, true)) }
        let facts = self.ws_net_facts(ticket, wait_docker, &mut notes).await;
        let projects = self.ws_net_projects(&facts, &mut notes)?;
        let providers = if facts.docker { self.ws_net_providers(&projects, &mut notes).await } else { BTreeMap::new() };
        Ok((render(mode, &projects, &facts, &providers, &self.cfg.project_subnet_base), notes, facts.docker))
    }

    /// What the table for `mode` is now, and what could not be done in full (`cloudd ws-net show`).
    pub async fn ws_net_want(&self, mode: WsNetMode) -> Result<(Want, Vec<String>)> { self.ws_net_want_as(mode, 0, true).await.map(|(w, n, _)| (w, n)) }

    /// One pass: the table of the mode in force in the kernel. Never part of a caller's success: what went wrong is kept
    /// for the view and logged when it changes. `CLOUDD_FIREWALL=off` takes the table away.
    pub async fn ensure_ws_net(&self) -> Result<Vec<String>> {
        self.ws_net_trial_follow();
        if self.wsnet.trial_mode().is_some() { self.wsnet.guarded().await; }
        let ticket = self.wsnet.ticket.fetch_add(1, Ordering::SeqCst) + 1;
        self.ws_net_trial_follow();
        let mode = self.wsnet.effective();
        if self.wsnet.firewall_off() { return self.ws_net_put(ticket, Some(&Want::off()), vec![t!("CLOUDD_FIREWALL=off: the table of the workspace network was taken down — its rules are gone").into()]).await }
        if mode == WsNetMode::Off { return self.ws_net_put(ticket, Some(&Want::off()), vec![]).await }
        if self.wsnet.facts().is_none() && matches!(self.wsnet.host().nft_list().await, Ok(None)) {
            // no table in the kernel (a reboot) and nothing from Docker yet: what the store alone allows, now; Docker's part
            // below, when it answers
            if let Ok((want, mut notes, _)) = self.ws_net_want_as(mode, ticket, false).await {
                notes.push(t!("Docker has not answered yet: the table in place is made of what the storage knows (without the Docker networks, of the published ports only Coder, without the gate rules)").into());
                let _ = self.ws_net_put(ticket, Some(&want), notes).await;
            }
        }
        // the waits (Docker, DNS) before the lock: a pass that waits holds back neither a newer one nor the roll-back
        let (want, mut notes, docker) = match self.ws_net_want_as(mode, ticket, true).await {
            Ok(w) => w,
            Err(e) if self.wsnet.applied.load(Ordering::SeqCst) > ticket => return Err(e),
            Err(e) => return self.ws_net_record(mode, Err(e.context(said!("the list of projects was not read — the table was not touched"))), vec![], None, false),
        };
        if !docker {
            // nothing from Docker in this process and a table of this mode that stands: it is not thinned. A table of another
            // mode never waits for facts: the store-only table of this mode goes in (under `report` it refuses nothing)
            let standing = self.wsnet.host().nft_list().await.ok().flatten().and_then(|j| parse_kernel(&j).ok());
            if standing.is_some_and(|k| k.mode() == Some(mode)) {
                notes.push(t!("Docker did not answer: the table in the kernel is left as it is").into());
                return self.ws_net_put(ticket, None, notes).await;
            }
        }
        self.ws_net_put(ticket, Some(&want), notes).await
    }

    /// Put `want` in the kernel under the lock, unless a newer pass already has; None — only read what it holds.
    async fn ws_net_put(&self, ticket: u64, want: Option<&Want>, notes: Vec<String>) -> Result<Vec<String>> {
        let _g = self.wsnet.lock.lock().await;
        if self.wsnet.applied.load(Ordering::SeqCst) > ticket { return Ok(vec![]) }
        self.wsnet.applied.store(ticket, Ordering::SeqCst);
        let host = self.wsnet.host();
        let res = match want {
            Some(w) => { let kept = self.wsnet.inner().kept.clone(); apply(&*host, w, kept.as_ref()).await }
            None => Ok(match host.nft_list().await.and_then(|j| j.map(|j| parse_kernel(&j)).transpose()) {
                Ok(k) => Applied { kernel: k, known: true, ..Default::default() },
                Err(e) => Applied { known: false, error: Some(t!("the table inet {TABLE} was not read or is not understood: {e:#}")), ..Default::default() },
            }),
        };
        self.ws_net_record(self.wsnet.effective(), res, notes, want, want.is_none())
    }

    /// Take the table away now, whatever the mode (`cloudd ws-net remove` — the roll-back step).
    pub async fn remove_ws_net(&self) -> Result<Vec<String>> {
        let ticket = self.wsnet.ticket.fetch_add(1, Ordering::SeqCst) + 1;
        self.ws_net_put(ticket, Some(&Want::off()), vec![]).await
    }

    /// Read the counters and the version in the kernel, changing nothing (`cloudd ws-net show`, the detail view).
    pub async fn ws_net_read(&self) -> Result<()> {
        let k = self.wsnet.host().nft_list().await?.map(|j| parse_kernel(&j)).transpose()?;
        self.wsnet.read_kernel(self.wsnet.effective(), k.as_ref());
        Ok(())
    }

    /// Remember what a pass did and what the kernel has now.
    /// `left` — the pass left the table as it is (nothing from Docker): the status says what the kernel holds.
    fn ws_net_record(&self, mode: WsNetMode, res: Result<Applied>, mut notes: Vec<String>, want: Option<&Want>, left: bool) -> Result<Vec<String>> {
        let (error, changed) = match res {
            Ok(a) => {
                if a.known { self.wsnet.read_kernel(mode, a.kernel.as_ref()); }
                notes.extend(a.notes.iter().cloned());
                let mut i = self.wsnet.inner();
                i.kernel_note = kernel_note(mode, want, a.known, a.kernel.as_ref(), left);
                let kv = a.kernel.as_ref().and_then(|k| k.version.clone());
                match (kv, want) {
                    (Some(v), Some(w)) if v == w.version => { i.applied = Some((v, w.chains.clone())); i.allowed = w.providers.clone(); }
                    (Some(v), _) if i.applied.as_ref().is_some_and(|(a, _)| *a == v) => {}
                    _ => i.applied = None,
                }
                if let Some(put) = a.put.filter(|p| i.kept.as_ref() != Some(p)) {
                    if let Err(e) = self.store.put_kv(KV_KERNEL, &serde_json::json!({ "version": put.0, "fingerprint": put.1 })) { tracing::warn!("workspace network: the fingerprint of the table was not recorded: {e:#}"); }
                    i.kept = Some(put);
                }
                (a.error, a.changed)
            }
            // the kernel was not asked: what the status says of it stays as it was
            Err(e) => (Some(format!("{e:#}")), vec![]),
        };
        let mut i = self.wsnet.inner();
        if error != i.error {
            match &error {
                Some(e) => {
                    tracing::warn!("workspace network ({}): {e}", mode.as_str());
                    let _ = self.store.event("perimeter", "ws-net", &t!("the table of the workspace network is not in place: {}", e.chars().take(300).collect::<String>()));
                }
                None => tracing::info!("workspace network ({}): the table is in place", mode.as_str()),
            }
        }
        if notes != i.notes && !notes.is_empty() { tracing::warn!("workspace network: {}", notes.join("; ")); }
        if !changed.is_empty() { tracing::info!("workspace network ({}): {}", mode.as_str(), changed.join("; ")); }
        notes.dedup();
        i.checked_at = Some(crate::store::now());
        i.error = error.clone();
        i.notes = notes;
        match error { Some(e) => Err(anyhow!(e)), None => Ok(changed) }
    }

    /// A pass soon, without waiting for it: after a project is created, started, stopped or deleted, a grant, a preview.
    pub fn ws_net_soon(&self) {
        let me = self.clone();
        tokio::spawn(async move { let _ = me.ensure_ws_net().await; me.gates_follow().await; });
    }

    /// At start and every `WATCH`: a pass, then the gates are told of new addresses of their providers (`gateaddr.rs`) — in
    /// this order. Under `off` (or `CLOUDD_FIREWALL=off`) the table is left alone after the first pass that went through,
    /// until the mode is another one. A trial and the commands about it have a task of their own (`wstrial.rs`): a pass that
    /// waits for Docker holds back neither the end of a trial nor `back`.
    pub fn start_ws_net_watch(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            me.ws_net_trial_start().await;
            loop { me.ws_net_trial_look().await; tokio::time::sleep(crate::wstrial::LOOK).await; }
        });
        let me = self.clone();
        tokio::spawn(async move {
            let mut gone = false;
            loop {
                let mode = me.wsnet.effective();
                if mode != WsNetMode::Off || !gone {
                    let put = me.ensure_ws_net().await;
                    gone = put.is_ok() && mode == WsNetMode::Off;
                    if mode == me.wsnet.effective() { me.ws_net_was_put(mode, put.err().map(|e| format!("{e:#}"))); }
                }
                // beside the passes: a gate that does not answer must not hold the next one back
                let gates = me.clone();
                tokio::spawn(async move { gates.gates_follow().await });
                tokio::time::sleep(WATCH).await;
            }
        });
    }

    /// For `/api/status`.
    pub fn ws_net_view(&self) -> WsNetView {
        let (counts, by_project) = (self.wsnet.counts(None), self.wsnet.by_project());
        let i = self.wsnet.inner();
        let set_by = if self.wsnet.firewall_off() { "CLOUDD_FIREWALL" } else { self.wsnet.set_by() };
        let mut notes = i.notes.clone();
        notes.extend(i.full.iter().map(|(p, n)| t!("project {p}: at least {n}: the set is full, the count is not complete")));
        WsNetView { mode: self.wsnet.effective().as_str().into(), set_by: set_by.into(), counts, by_project, checked_at: i.checked_at.clone(), error: i.error.clone(), notes, kernel: i.kernel_note.clone(), since: self.wsnet.held().and_then(|h| h.said()), trial: self.wsnet.trial_view() }
    }

    /// For a project's view; `grants` and `apps` as the caller has them.
    pub fn ws_net_project_view(&self, st: &ProjectState, grants: &[Grant], apps: &[AppState]) -> ProjectNetView {
        let previews = self.store.previews().unwrap_or_default();
        let error = self.wsnet.inner().error.clone();
        ProjectNetView {
            mode: self.wsnet.effective().as_str().into(),
            counts: self.wsnet.counts(Some(&st.name)),
            ports: project_ports(self.cfg.coder_port, &st.name, grants, apps, &previews),
            exceptions: st.spec.net.exceptions.clone(),
            error,
            trial_until: self.wsnet.trial_view().map(|t| t.until),
        }
    }

    /// `GET /api/projects/{name}/network`: the project's view, and its chain as the kernel has it — the rules of the table
    /// whose version the kernel carried at the last read; none (`applied: false`) when the kernel has no table of ours or
    /// one the core did not put.
    pub async fn ws_net_project_detail(&self, name: &str) -> Result<serde_json::Value> {
        let st = self.store.get_project(name)?.ok_or_else(|| anyhow!(said!("project {name} not found")))?;
        let (grants, apps) = (self.store.list_grants(Some(name))?, self.store.list_apps()?);
        if let Err(e) = self.ws_net_read().await { tracing::debug!("workspace network: the table was not read: {e:#}"); }
        let view = self.ws_net_project_view(&st, &grants, &apps);
        let chain = has_bridge(name).then(|| project_chain(name));
        let rules: Option<Vec<String>> = {
            let i = self.wsnet.inner();
            match (&chain, &i.applied, &i.kernel_version) {
                (Some(c), Some((v, chains)), Some(kv)) if v == kv => chains.iter().find(|x| x.name == *c).map(|x| x.rules.clone()),
                _ => None,
            }
        };
        let mut v = serde_json::to_value(&view)?;
        v["chain"] = serde_json::json!(chain);
        v["applied"] = serde_json::json!(rules.is_some());
        v["rules"] = serde_json::json!(rules.unwrap_or_default());
        Ok(v)
    }

    /// The exceptions as the owner gave them, checked (`normalize_exceptions`) and held against what the host has
    /// (`exception_conflict`): its addresses and the Docker networks of the last pass, or asked now (`DOCKER_WAIT` at
    /// most). When Docker cannot be asked, nothing is saved: "retry later". Those in `known` (kept with the project
    /// already) are not held against the host here: a Docker network made since must not stop the project's reconcile —
    /// the pass drops such an exception and says so.
    pub(crate) async fn ws_net_exceptions(&self, list: Vec<NetException>, known: &[NetException]) -> Result<Vec<NetException>> {
        let list = normalize_exceptions(list, &self.cfg.project_subnet_base)?;
        if list.iter().all(|e| known.contains(e)) { return Ok(list) }
        let mut facts = match self.wsnet.facts() {
            Some(f) => f,
            None => match tokio::time::timeout(DOCKER_WAIT, self.ws_net_docker()).await {
                Ok(Ok(f)) => f,
                _ => bail!(said!("project network: the exceptions cannot be checked against the Docker networks now (Docker did not answer) — try again later; nothing was saved")),
            },
        };
        facts.host_addrs = self.wsnet.host().addrs();
        for e in list.iter().filter(|e| !known.contains(e)) { if exception_conflict(e, &facts).is_some() { bail!(crate::i18n::Said::of(|| exception_conflict(e, &facts).unwrap_or_default())) } }
        let mut i = self.wsnet.inner();
        for e in &list { i.checked.insert((e.to.clone(), e.port)); }
        Ok(list)
    }

    /// The owner's exceptions of a project: checked, kept with the project (project.yaml and the store), the rules rebuilt.
    /// A failure to put the rules in place is in the view, not an error here.
    pub async fn project_set_network(&self, name: &str, exceptions: Vec<NetException>) -> Result<ProjectView> {
        // the owner sends the whole list: each one is held against the host, the ones kept already as well
        let list = self.ws_net_exceptions(exceptions, &[]).await?;
        let st = {
            let _g = self.lock.lock().await;
            let mut st = self.store.get_project(name)?.ok_or_else(|| anyhow!(said!("project {name} not found")))?;
            if st.spec.net.exceptions != list {
                st.spec.net = NetSpec { exceptions: list };
                self.write_project_spec(&st.spec)?;
                self.store.upsert_project(&st)?;
                let text = if st.spec.net.exceptions.is_empty() { t!("no exceptions").to_string() } else {
                    st.spec.net.exceptions.iter().map(|e| format!("{}{}", e.to, e.port.map(|p| format!(":{p}")).unwrap_or_default())).collect::<Vec<_>>().join(", ")
                };
                self.store.event("project", name, &t!("network exceptions: {text}"))?;
            }
            st
        };
        let _ = self.ensure_ws_net().await;
        self.project_view(&st).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::{AppManifest, ProjectSpec};
    use axum::response::IntoResponse;
    use std::collections::HashMap;
    use std::net::Ipv6Addr;
    use std::sync::Mutex;
    use std::time::Instant;

    // ---- the kernel's nftables, as far as our table goes ----

    /// Tokens of a rule: `{ … }` and `"…"` are one token each.
    fn toks(rule: &str) -> Vec<String> {
        let (mut out, mut cur, mut depth, mut quoted) = (Vec::new(), String::new(), 0, false);
        for ch in rule.chars() {
            match ch {
                '"' if depth == 0 => { quoted = !quoted; cur.push(ch); }
                '{' if !quoted => { depth += 1; cur.push(ch); }
                '}' if !quoted => { depth -= 1; cur.push(ch); }
                c if c.is_whitespace() && depth == 0 && !quoted => { if !cur.is_empty() { out.push(std::mem::take(&mut cur)); } }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() { out.push(cur); }
        out
    }
    fn list(tok: &str) -> Vec<String> {
        if tok.starts_with('{') { tok.trim_matches(|c| c == '{' || c == '}').split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect() } else { vec![tok.to_string()] }
    }

    /// The parts of a counting key: where to, and which port.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Dst { Ip, CtOrig }
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Port { Th, CtOrig, Zero }
    #[derive(Debug, Clone, PartialEq)]
    enum M {
        Iif(String), Oif(String), NfProto6(bool), L4 { neg: bool, protos: Vec<String> },
        Addr { v6: bool, src: bool, neg: bool, nets: Vec<String> },
        CtReply(bool), CtDnat, CtInvalid, CtOrigAddr { src: bool, neg: bool, nets: Vec<String> }, CtOrigPort(Vec<u16>), Dport(String, u16),
        Member { v6: bool, set: String, dst: Dst, port: Port }, Add { v6: bool, set: String, dst: Dst, port: Port }, Counter(String),
    }
    #[derive(Debug, Clone, PartialEq)]
    enum Verdict { Accept, Drop, Goto(String), Reject(String) }

    /// `ip saddr . ip daddr . th dport`, `ip saddr . ct original ip daddr . ct original proto-dst`, `… . 0` → (v6, dst,
    /// port, tokens used).
    fn concat(t: &[&str]) -> Option<(bool, Dst, Port, usize)> {
        let v6 = match *t.first()? { "ip" => false, "ip6" => true, _ => return None };
        if t.get(1..3)? != ["saddr", "."] { return None }
        let (dst, n) = match t.get(3..)? {
            ["ct", "original", "ip", "daddr", ".", ..] => (Dst::CtOrig, 8),
            [ip, "daddr", ".", ..] if *ip == t[0] => (Dst::Ip, 6),
            _ => return None,
        };
        match t.get(n..)? {
            ["th", "dport", ..] => Some((v6, dst, Port::Th, n + 2)),
            ["ct", "original", "proto-dst", ..] => Some((v6, dst, Port::CtOrig, n + 3)),
            ["0", ..] => Some((v6, dst, Port::Zero, n + 1)),
            _ => None,
        }
    }

    /// The rule as nft would read it — exactly the constructs the module writes; anything else fails the test.
    fn parse_rule(rule: &str) -> Result<(Vec<M>, Option<Verdict>)> {
        let t = toks(rule);
        let (mut i, mut items, mut verdict) = (0, Vec::new(), None);
        while i < t.len() {
            let at = |k: usize| t.get(i + k).map(String::as_str).unwrap_or("");
            if verdict.is_some() && at(0) != "comment" { bail!("something after the verdict in `{rule}`") }
            match at(0) {
                "iifname" | "oifname" => { let v = at(1).trim_matches('"').to_string(); items.push(if at(0) == "iifname" { M::Iif(v) } else { M::Oif(v) }); i += 2; }
                "meta" if at(1) == "nfproto" => { if !["ipv4", "ipv6"].contains(&at(2)) { bail!("nfproto {}", at(2)) } items.push(M::NfProto6(at(2) == "ipv6")); i += 3; }
                "meta" if at(1) == "l4proto" => { let neg = at(2) == "!="; let v = if neg { at(3) } else { at(2) }; items.push(M::L4 { neg, protos: list(v) }); i += if neg { 4 } else { 3 }; }
                "ip" | "ip6" if at(2) == "." => {
                    let rest: Vec<&str> = t[i..].iter().map(String::as_str).collect();
                    let (v6, dst, port, n) = concat(&rest).ok_or_else(|| anyhow!("concatenation in `{rule}`"))?;
                    let set = at(n).strip_prefix('@').ok_or_else(|| anyhow!("a set after the concatenation in `{rule}`"))?.to_string();
                    items.push(M::Member { v6, set, dst, port });
                    i += n + 1;
                }
                "ip" | "ip6" => {
                    if !["saddr", "daddr"].contains(&at(1)) { bail!("ip {} in `{rule}`", at(1)) }
                    let neg = at(2) == "!=";
                    let v = if neg { at(3) } else { at(2) };
                    items.push(M::Addr { v6: at(0) == "ip6", src: at(1) == "saddr", neg, nets: list(v) });
                    i += if neg { 4 } else { 3 };
                }
                "ct" => match (at(1), at(2)) {
                    ("direction", d) if d == "reply" || d == "original" => { items.push(M::CtReply(d == "reply")); i += 3; }
                    ("status", "dnat") => { items.push(M::CtDnat); i += 3; }
                    ("state", "invalid") => { items.push(M::CtInvalid); i += 3; }
                    ("original", "ip") if at(3) == "saddr" || at(3) == "daddr" => {
                        let neg = at(4) == "!=";
                        items.push(M::CtOrigAddr { src: at(3) == "saddr", neg, nets: list(if neg { at(5) } else { at(4) }) });
                        i += if neg { 6 } else { 5 };
                    }
                    ("original", "proto-dst") => { items.push(M::CtOrigPort(list(at(3)).iter().map(|x| x.parse().unwrap()).collect())); i += 4; }
                    _ => bail!("ct {} {} in `{rule}`", at(1), at(2)),
                },
                "tcp" | "udp" if at(1) == "dport" => { items.push(M::Dport(at(0).to_string(), at(2).parse()?)); i += 3; }
                "add" => {
                    let set = at(1).strip_prefix('@').ok_or_else(|| anyhow!("add without a set in `{rule}`"))?.to_string();
                    let key = at(2).trim_matches(|c| c == '{' || c == '}').trim().to_string();
                    let words: Vec<&str> = key.split_whitespace().collect();
                    let (v6, dst, port, n) = concat(&words).ok_or_else(|| anyhow!("the key of add in `{rule}`"))?;
                    if n != words.len() { bail!("the key of add in `{rule}`") }
                    items.push(M::Add { v6, set, dst, port });
                    i += 3;
                }
                "counter" if at(1) == "name" => { items.push(M::Counter(at(2).to_string())); i += 3; }
                "accept" => { verdict = Some(Verdict::Accept); i += 1; }
                "drop" => { verdict = Some(Verdict::Drop); i += 1; }
                "goto" => { verdict = Some(Verdict::Goto(at(1).to_string())); i += 2; }
                "reject" if at(1) == "with" && at(2) == "tcp" && at(3) == "reset" => { verdict = Some(Verdict::Reject("tcp-reset".into())); i += 4; }
                "reject" if at(1) == "with" && at(2) == "icmpx" && at(3) == "type" => { verdict = Some(Verdict::Reject(at(4).to_string())); i += 5; }
                "comment" if at(1).starts_with('"') => i += 2,
                x => bail!("the stand-in does not know `{x}` in `{rule}`"),
            }
        }
        Ok((items, verdict))
    }

    /// (source, destination, port) as a counting set keeps it.
    type Triple = (String, String, u16);
    type ChainDef = (String, Option<String>, Vec<String>);

    #[derive(Clone, Default, Debug, PartialEq)]
    struct Table {
        chains: Vec<ChainDef>,
        counters: BTreeMap<String, u64>,
        /// name → (definition, size, elements)
        sets: BTreeMap<String, (String, usize, BTreeSet<Triple>)>,
    }
    /// Names nft refuses for a chain: its keywords (`fwd` was refused on the real host).
    const KEYWORDS: [&str; 15] = ["fwd", "filter", "input", "forward", "output", "table", "chain", "counter", "set", "accept", "drop", "reject", "meta", "ip", "goto"];

    impl Table {
        fn has(&self, n: &str) -> bool { self.chains.iter().any(|c| c.0 == n) }
        fn chain_mut(&mut self, n: &str) -> Result<&mut ChainDef> { self.chains.iter_mut().find(|c| c.0 == n).ok_or_else(|| anyhow!("Error: No such file or directory: chain {n}")) }
        fn rules(&self, n: &str) -> Vec<String> { self.chains.iter().find(|c| c.0 == n).map(|c| c.2.clone()).unwrap_or_default() }
        fn declare(&mut self, name: &str, base: Option<String>) -> Result<()> {
            if KEYWORDS.contains(&name) { bail!("Error: syntax error, unexpected {name}") }
            match self.chains.iter().find(|c| c.0 == name) {
                Some(c) if base.is_some() && c.1 != base => bail!("Error: chain {name} exists with another hook"),
                Some(_) => Ok(()),
                None => { self.chains.push((name.into(), base, vec![])); Ok(()) }
            }
        }
        /// As `nft -j -t list table`: the rules in, the set elements out.
        fn json(&self) -> String {
            let mut items = vec![serde_json::json!({ "metainfo": { "version": "1.1.6", "release_name": "Commodore Bullmoose #7", "json_schema_version": 1 } }), serde_json::json!({ "table": { "family": "inet", "name": TABLE, "handle": 1 } })];
            let mut h = 2;
            for (n, base, _) in &self.chains { items.push(serde_json::json!({ "chain": { "family": "inet", "table": TABLE, "name": n, "handle": h, "spec": base } })); h += 1; }
            for (n, v) in &self.counters { items.push(serde_json::json!({ "counter": { "family": "inet", "name": n, "table": TABLE, "handle": h, "packets": v, "bytes": v * 60 } })); h += 1; }
            for (n, (spec, size, _)) in &self.sets { items.push(serde_json::json!({ "set": { "family": "inet", "name": n, "table": TABLE, "handle": h, "spec": spec, "size": size } })); h += 1; }
            for (n, _, rules) in &self.chains {
                for r in rules {
                    let t = toks(r);
                    let mut rule = serde_json::json!({ "family": "inet", "table": TABLE, "chain": n, "handle": h, "expr": [{ "raw": r }] });
                    if let Some(i) = t.iter().position(|x| x == "comment") { rule["comment"] = serde_json::json!(t[i + 1].trim_matches('"')); }
                    items.push(serde_json::json!({ "rule": rule }));
                    h += 1;
                }
            }
            serde_json::json!({ "nftables": items }).to_string()
        }
    }

    /// A packet. `o` empty — to the host itself (input hook). `orig` — the published address and port a DNAT'ed
    /// connection was made to. `v6` — an IPv6 packet with these addresses.
    #[derive(Clone, Copy, Debug)]
    struct Pkt { i: &'static str, o: &'static str, s: Ipv4Addr, d: Ipv4Addr, v6: Option<(Ipv6Addr, Ipv6Addr)>, proto: &'static str, dport: u16, reply: bool, orig: Option<(Ipv4Addr, u16)>, invalid: bool }

    #[derive(Debug, PartialEq, Clone)]
    enum V { Pass, Drop, Reject(String) }

    fn in4(net: &str, a: Ipv4Addr) -> bool { let (n, p) = parse_cidr(net).unwrap_or_else(|| panic!("not an IPv4 network: {net}")); mask(u32::from(a), p) == mask(n, p) }
    fn in6(net: &str, a: Ipv6Addr) -> bool {
        let (n, p) = net.split_once('/').map(|(n, p)| (n, p.parse::<u32>().unwrap())).unwrap_or((net, 128));
        let n = u128::from(n.parse::<Ipv6Addr>().unwrap_or_else(|_| panic!("not an IPv6 network: {net}")));
        let m = if p == 0 { 0 } else { u128::MAX << (128 - p) };
        u128::from(a) & m == n & m
    }
    fn iface(pat: &str, name: &str) -> bool { match pat.strip_suffix('*') { Some(p) => name.starts_with(p), None => pat == name } }

    enum Res { No, Go(Option<Verdict>) }

    /// One rule against one packet; counters and set elements change as the kernel's would. A full set makes `add` fail:
    /// the rule stops there, unmatched.
    fn eval(t: &mut Table, caps: &HashMap<String, usize>, rule: &str, p: &Pkt, hits: &mut Vec<String>) -> Res {
        let (items, verdict) = parse_rule(rule).unwrap();
        let key = |v6: bool, dst: Dst, port: Port| {
            let n = match port {
                Port::Th => { assert!(["tcp", "udp"].contains(&p.proto), "th dport on {} in `{rule}`", p.proto); p.dport }
                Port::CtOrig => { assert!(["tcp", "udp"].contains(&p.proto)); p.orig.map(|o| o.1).unwrap_or(p.dport) }
                Port::Zero => 0,
            };
            match (v6, p.v6) {
                (true, Some((s, d))) => (s.to_string(), d.to_string(), n),
                _ => (p.s.to_string(), if dst == Dst::CtOrig { p.orig.map(|o| o.0).unwrap_or(p.d) } else { p.d }.to_string(), n),
            }
        };
        for m in items {
            let ok = match m {
                M::Iif(v) => iface(&v, p.i),
                M::Oif(v) => iface(&v, p.o),
                M::NfProto6(v6) => v6 == p.v6.is_some(),
                M::L4 { neg, protos } => protos.iter().any(|x| x == p.proto) != neg,
                // `ip …` carries the dependency on IPv4 (and `ip6 …` on IPv6), the negated form too
                M::Addr { v6, src, neg, nets } => match (v6, p.v6) {
                    (false, None) => nets.iter().any(|n| in4(n, if src { p.s } else { p.d })) != neg,
                    (true, Some((s, d))) => nets.iter().any(|n| in6(n, if src { s } else { d })) != neg,
                    _ => false,
                },
                M::CtReply(r) => r == p.reply,
                M::CtDnat => p.orig.is_some(),
                M::CtInvalid => p.invalid,
                M::CtOrigAddr { src, neg, nets } => p.v6.is_none() && neg != {
                    let a = match (src, p.reply) { (true, false) => p.s, (true, true) => p.d, (false, true) => p.s, (false, false) => p.orig.map(|o| o.0).unwrap_or(p.d) };
                    nets.iter().any(|n| in4(n, a))
                },
                M::CtOrigPort(ports) => !p.reply && ports.contains(&p.orig.map(|o| o.1).unwrap_or(p.dport)),
                M::Dport(proto, n) => p.proto == proto && p.dport == n,
                M::Member { v6, set, dst, port } => v6 == p.v6.is_some() && t.sets[&set].2.contains(&key(v6, dst, port)),
                M::Add { v6, set, dst, port } => v6 == p.v6.is_some() && {
                    let k = key(v6, dst, port);
                    let (_, size, elems) = t.sets.get_mut(&set).unwrap();
                    let cap = caps.get(&set).copied().unwrap_or(*size);
                    if elems.contains(&k) { true } else if elems.len() >= cap { false } else { elems.insert(k); true }
                },
                M::Counter(n) => { *t.counters.get_mut(&n).unwrap() += 1; let (_, p, k) = parse_counter(&n).unwrap(); hits.push(format!("{p}:{k}")); true }
            };
            if !ok { return Res::No }
        }
        Res::Go(verdict)
    }

    fn walk(t: &mut Table, caps: &HashMap<String, usize>, chain: &str, p: &Pkt, hits: &mut Vec<String>, depth: usize) -> Option<V> {
        assert!(depth < 16, "a loop of gotos at {chain}");
        for rule in t.rules(chain) {
            match eval(t, caps, &rule, p, hits) {
                Res::No | Res::Go(None) => continue,
                Res::Go(Some(Verdict::Accept)) => return Some(V::Pass),
                Res::Go(Some(Verdict::Drop)) => return Some(V::Drop),
                Res::Go(Some(Verdict::Reject(how))) => return Some(V::Reject(how)),
                // a goto does not come back: the end of that chain is the end of the base chain (policy accept)
                Res::Go(Some(Verdict::Goto(c))) => { assert!(t.has(&c), "goto {c}: no such chain"); return walk(t, caps, &c, p, hits, depth + 1) }
            }
        }
        None
    }

    #[derive(Default)]
    pub(crate) struct Sim {
        nft: Mutex<Option<Table>>,
        /// A set held smaller than declared (to fill it quickly).
        caps: Mutex<HashMap<String, usize>>,
        log: Mutex<Vec<String>>,
        /// A transaction containing one of these is refused.
        refuse: Mutex<Vec<String>>,
        /// The listing comes back as something that is not JSON.
        garbled: Mutex<bool>,
        routes: Mutex<String>,
        addrs: Mutex<Vec<Ipv4Addr>>,
        pub(crate) files: Mutex<HashMap<String, String>>,
        /// What names resolve to; one that is not here gives no answer.
        pub(crate) names: Mutex<HashMap<String, Vec<Ipv4Addr>>>,
        /// The clocks, when a test sets them; they go on by `tick` seconds each time somebody looks.
        pub(crate) clock: Mutex<Option<Now>>,
        pub(crate) tick: Mutex<i64>,
    }

    impl Sim {
        /// A host as a live server has it: no table of ours, Tailscale's routes, the stub resolver.
        fn host() -> Self {
            Sim {
                routes: Mutex::new("100.90.2.97 dev tailscale0\n100.100.100.100 dev tailscale0\n".into()),
                addrs: Mutex::new(vec![ip("10.10.10.5"), ip("10.77.3.1"), ip("10.200.5.1"), ip("100.70.0.1"), ip("127.0.0.1")]),
                files: Mutex::new(HashMap::from([("/etc/resolv.conf".to_string(), "nameserver 127.0.0.53\noptions edns0 trust-ad\n".to_string())])),
                ..Default::default()
            }
        }
        fn table(&self) -> Option<Table> { self.nft.lock().unwrap().clone() }
        fn rules(&self, chain: &str) -> Vec<String> { self.table().map(|t| t.rules(chain)).unwrap_or_default() }
        fn counter(&self, name: &str) -> Option<u64> { self.table().and_then(|t| t.counters.get(name).copied()) }
        fn log(&self) -> Vec<String> { std::mem::take(&mut *self.log.lock().unwrap()) }
        /// The mode of the table in this kernel; None — there is none.
        pub(crate) fn mode(&self) -> Option<WsNetMode> { self.table().and_then(|t| parse_kernel(&t.json()).unwrap().mode()) }
        /// Whether the table lets the gates of the platform reach this address.
        pub(crate) fn lets(&self, addr: Ipv4Addr) -> bool { self.rules("gates").iter().any(|r| r.ends_with("accept") && r.contains(&format!("ct original ip daddr {addr} "))) }
        /// The host was started again: no table.
        pub(crate) fn reboot(&self) { *self.nft.lock().unwrap() = None; }
        /// Transactions that contain one of these are refused from now on.
        pub(crate) fn refuse(&self, what: &[&str]) { *self.refuse.lock().unwrap() = strs(what); }
        fn transactions(&self) -> Vec<String> { self.log().into_iter().filter(|l| l.starts_with("nft -f")).collect() }

        /// `nft -f -`: the whole input on a copy, kept only when every command went through.
        fn apply_now(&self, input: &str) -> Result<()> {
            self.log.lock().unwrap().push(format!("nft -f {}", input.lines().next().unwrap_or_default()));
            if let Some(x) = self.refuse.lock().unwrap().iter().find(|x| input.contains(x.as_str())) { bail!("Error: Could not process rule: Operation not supported ({x})") }
            let mut work = self.nft.lock().unwrap().clone();
            let mut lines = input.lines();
            while let Some(line) = lines.next() {
                let l = line.trim();
                if l.is_empty() { continue }
                if l == format!("delete table inet {TABLE}") { if work.take().is_none() { bail!("Error: No such file or directory: table inet {TABLE}") } continue }
                if l != format!("table inet {TABLE} {{") { bail!("the stand-in does not know `{l}`") }
                let t = work.get_or_insert_with(Table::default);
                loop {
                    let l = lines.next().ok_or_else(|| anyhow!("Error: syntax error, unexpected end of file"))?.trim().to_string();
                    if l == "}" { break }
                    let (word, rest) = l.split_once(' ').unwrap_or((l.as_str(), ""));
                    let name = rest.split_whitespace().next().unwrap_or_default().to_string();
                    let body = rest[name.len()..].trim().to_string();
                    match word {
                        "set" => {
                            if t.sets.get(&name).is_some_and(|(spec, _, _)| *spec != body) { bail!("Error: Could not process rule: File exists: set {name}") }
                            let size = body.split(';').find_map(|x| x.trim().strip_prefix("size ")).and_then(|x| x.parse().ok()).expect("a set with its size");
                            t.sets.entry(name).or_insert((body, size, BTreeSet::new()));
                        }
                        "counter" => {
                            // `{ }` or `{ packets N bytes M }`: a counter defined with the values it starts from
                            let inner: Vec<&str> = body.trim_matches(|c| c == '{' || c == '}').split_whitespace().collect();
                            let start = match inner.as_slice() { [] => 0, ["packets", p, "bytes", b] => { b.parse::<u64>().unwrap(); p.parse().unwrap() } _ => bail!("Error: syntax error in counter {name}: {body}") };
                            t.counters.entry(name).or_insert(start);
                        }
                        "chain" => {
                            assert_eq!(body, "{", "{l}");
                            let (mut base, mut rules) = (None, Vec::new());
                            loop {
                                let r = lines.next().ok_or_else(|| anyhow!("Error: syntax error, unexpected end of file"))?.trim().to_string();
                                if r == "}" { break }
                                if r.starts_with("type ") { base = Some(r) } else { parse_rule(&r).map_err(|e| anyhow!("Error: syntax error: {e}"))?; rules.push(r) }
                            }
                            t.declare(&name, base)?;
                            t.chain_mut(&name)?.2.extend(rules);
                        }
                        other => bail!("the stand-in does not know `{other}` in a table block"),
                    }
                }
            }
            // what the rules refer to must be there when the transaction ends
            if let Some(t) = &work {
                for (_, _, rules) in &t.chains {
                    for r in rules {
                        let (items, verdict) = parse_rule(r)?;
                        if let Some(Verdict::Goto(c)) = &verdict { if !t.has(c) { bail!("Error: Could not process rule: No such file or directory: chain {c}") } }
                        for m in items {
                            match m {
                                M::Counter(c) if !t.counters.contains_key(&c) => bail!("Error: No such file or directory: counter {c}"),
                                M::Member { set, .. } | M::Add { set, .. } if !t.sets.contains_key(&set) => bail!("Error: No such file or directory: set {set}"),
                                _ => {}
                            }
                        }
                    }
                }
                for base in ["forward", "input"] { assert!(t.chains.iter().filter(|c| c.1.as_deref().is_some_and(|b| b.contains(&format!("hook {base} priority {PRIORITY};")))).count() == 1, "one base chain on {base}"); }
            }
            *self.nft.lock().unwrap() = work;
            Ok(())
        }

        /// A packet through our table: its verdict and the counters it was counted on.
        fn packet(&self, p: Pkt) -> (V, Vec<String>) {
            let mut g = self.nft.lock().unwrap();
            let Some(t) = g.as_mut() else { return (V::Pass, vec![]) };
            let hook = if p.o.is_empty() { "input" } else { "forward" };
            let base = t.chains.iter().find(|c| c.1.as_deref().is_some_and(|b| b.contains(&format!("hook {hook} ")))).map(|c| c.0.clone()).expect("a base chain");
            let mut hits = vec![];
            let caps = self.caps.lock().unwrap().clone();
            let v = walk(t, &caps, &base, &p, &mut hits, 0).unwrap_or(V::Pass);
            (v, hits)
        }
    }

    impl Host for Sim {
        fn nft_list(&self) -> BoxFut<'_, Result<Option<String>>> {
            self.log.lock().unwrap().push("nft list".into());
            let r = if *self.garbled.lock().unwrap() { Some("{\"nftables\": [".to_string()) } else { self.table().map(|t| t.json()) };
            Box::pin(async move { Ok(r) })
        }
        fn nft_apply(&self, input: String) -> BoxFut<'_, Result<()>> { let r = self.apply_now(&input); Box::pin(async move { r }) }
        fn ts_routes(&self) -> BoxFut<'_, Result<String>> { let r = self.routes.lock().unwrap().clone(); Box::pin(async move { Ok(r) }) }
        fn addrs(&self) -> Vec<Ipv4Addr> { self.addrs.lock().unwrap().clone() }
        fn read(&self, path: &str) -> Option<String> { self.files.lock().unwrap().get(path).cloned() }
        fn lookup(&self, host: String, _port: u16) -> BoxFut<'_, Option<Vec<Ipv4Addr>>> { let a = self.names.lock().unwrap().get(&host).cloned(); Box::pin(async move { a }) }
        fn now(&self) -> Now {
            let (mut c, tick) = (self.clock.lock().unwrap(), *self.tick.lock().unwrap());
            let Some(n) = c.as_mut() else { return Now { wall: crate::login::now_secs(), ..Default::default() } };
            let was = n.clone();
            (n.wall, n.up) = (n.wall + tick, n.up + tick);
            was
        }
    }

    // ---- fixtures ----

    fn ip(s: &str) -> Ipv4Addr { s.parse().unwrap() }
    /// A new TCP connection from a workspace on `bridge`, routed out through `out`.
    fn conn(bridge: &'static str, to: &str, port: u16, out: &'static str) -> Pkt {
        Pkt { i: bridge, o: out, s: ip("10.77.3.17"), d: ip(to), v6: None, proto: "tcp", dport: port, reply: false, orig: None, invalid: false }
    }
    /// The same connection made to a published port of the host: DNAT'ed to the edge container behind it.
    fn published(bridge: &'static str, host: &str, port: u16) -> Pkt { Pkt { orig: Some((ip(host), port)), ..conn(bridge, "10.200.1.2", port, "br-edge") } }
    fn udp(p: Pkt) -> Pkt { Pkt { proto: "udp", ..p } }
    fn from(src: &str, p: Pkt) -> Pkt { Pkt { s: ip(src), ..p } }
    /// A packet in the answering direction of a flow opened by the address it goes to.
    fn answer(p: Pkt) -> Pkt { Pkt { reply: true, ..p } }
    fn six(s: &str, d: &str, p: Pkt) -> Pkt { Pkt { v6: Some((s.parse().unwrap(), d.parse().unwrap())), ..p } }
    /// From alpha's gate on the egress bridge, and on gitea's network.
    fn egress(to: &str, port: u16, out: &'static str) -> Pkt { from("10.200.5.2", conn("br-egress0", to, port, out)) }
    fn on_app(to: &str, port: u16, out: &'static str) -> Pkt { from("10.200.9.3", conn("br-gitea", to, port, out)) }

    fn ex(to: &str, port: Option<u16>, note: &str) -> NetException { NetException { to: to.into(), port, note: note.into() } }
    fn tcp(ports: &[u16]) -> Vec<(u16, &'static str)> { ports.iter().map(|p| (*p, "tcp")).collect() }
    fn alpha() -> ProjectNet {
        ProjectNet { name: "alpha".into(), subnet: "10.77.3.0/24".into(), gateway: ip("10.77.3.1"), ports: tcp(&[8444, 8452, 8460]), exceptions: vec![ex("100.101.102.103", Some(5432), "registry"), ex("10.10.10.20", None, "nas")] }
    }
    fn beta() -> ProjectNet {
        ProjectNet { name: "beta".into(), subnet: "10.77.4.0/24".into(), gateway: ip("10.77.4.1"), ports: tcp(&[8444, 8453]), exceptions: vec![ex("100.90.0.7", Some(22), "build box")] }
    }
    fn facts() -> NetFacts {
        let net = |name: &str, iface: &str, subnet: &str| DockerNet { name: name.into(), iface: iface.into(), subnets: vec![subnet.into()] };
        NetFacts {
            docker: true,
            bridges: vec![net(EGRESS_NET, "br-egress0", "10.200.5.0/24"), net("coder-net", "br-edge", "10.200.1.0/24"), net("gitea-net", "br-gitea", "10.200.9.0/24")],
            egress: Some("br-egress0".into()),
            gates: vec![("alpha".into(), "br-egress0".into(), ip("10.200.5.2")), ("alpha".into(), "br-gitea".into(), ip("10.200.9.3")), ("beta".into(), "br-egress0".into(), ip("10.200.5.3")), ("beta".into(), "br-gitea".into(), ip("10.200.9.4"))],
            published: [80, 443, 8444, 8445, 8452, 8453, 8460, 8461, 9120].into_iter().map(|p| (p, BTreeSet::from(["tcp"]))).collect(),
            host_addrs: vec![ip("10.10.10.5"), ip("10.77.3.1"), ip("10.77.4.1"), ip("10.200.5.1"), ip("100.70.0.1")],
            ..Default::default()
        }
    }
    /// alpha's gate may reach the model provider; beta has none.
    fn providers() -> Providers { BTreeMap::from([("alpha".to_string(), vec![(ip("100.90.2.97"), 443)])]) }
    fn want(mode: WsNetMode) -> Want { render(mode, &[alpha(), beta()], &facts(), &providers(), "10.77") }
    /// A kernel with `w` put into an empty one.
    fn kernel(w: &Want) -> Sim { let s = Sim::host(); s.apply_now(&transaction(w, None)).unwrap_or_else(|e| panic!("{e:#}\n{}", transaction(w, None))); s }
    fn judge(w: &Want, p: Pkt) -> (V, Vec<String>) { kernel(w).packet(p) }
    const RESET: &str = "tcp-reset";
    const PROHIBITED: &str = "admin-prohibited";
    fn refused(how: &str, hit: &str) -> (V, Vec<String>) { (V::Reject(how.into()), vec![hit.to_string()]) }
    fn dropped(hit: &str) -> (V, Vec<String>) { (V::Drop, vec![hit.to_string()]) }
    fn passed() -> (V, Vec<String>) { (V::Pass, vec![]) }

    // ---- the exceptions ----

    #[test]
    fn exceptions_are_checked_and_kept_in_one_form() {
        let ok = normalize_exceptions(vec![ex(" 100.101.102.103 ", Some(5432), "  registry  "), ex("10.10.10.0/24", None, ""), ex("192.168.7.9/32", Some(22), "nas"), ex("100.101.102.103", Some(5433), "")], "10.77").unwrap();
        assert_eq!(ok, vec![ex("100.101.102.103", Some(5432), "registry"), ex("10.10.10.0/24", None, ""), ex("192.168.7.9", Some(22), "nas"), ex("100.101.102.103", Some(5433), "")], "trimmed; a /32 is a bare address");
        assert_eq!(normalize_exceptions(vec![ex("172.20.0.0/16", None, "")], "10.77").unwrap()[0].to, "172.20.0.0/16", "a /16 is the widest");
        assert!(normalize_exceptions(vec![], "10.77").unwrap().is_empty());
        let bad = |list: Vec<NetException>| normalize_exceptions(list, "10.77").expect_err("it is refused");
        for (list, why) in [
            (vec![ex("0.0.0.0/0", None, "")], "wider than /16"),
            (vec![ex("10.0.0.0/8", None, "")], "wider than /16"),
            (vec![ex("10.10.0.0/15", None, "")], "wider than /16"),
            (vec![ex("10.10.10.5/24", None, "")], "has host bits set — the address of this network is 10.10.10.0/24"),
            (vec![ex("fd7a:115c:a1e0::1", None, "")], "is neither an IPv4 address"),
            (vec![ex("example.com", None, "")], "is neither an IPv4 address"),
            (vec![ex("10.1.2.3/33", None, "")], "is neither an IPv4 address"),
            (vec![ex("127.0.0.1", None, "")], "is a special address"),
            (vec![ex("0.1.2.3", None, "")], "is a special address"),
            (vec![ex("224.0.0.251", Some(5353), "")], "is a special address"),
            (vec![ex("255.255.255.255", None, "")], "is a special address"),
            (vec![ex("169.254.169.254", Some(80), "metadata")], "lies in 169.254.0.0/16 — that is the metadata of the cloud"),
            (vec![ex("169.254.0.0/16", None, "")], "169.254.0.0/16"),
            (vec![ex("10.77.4.0/24", None, "")], "in the networks of projects 10.77.0.0/16"),
            (vec![ex("10.76.0.0/16", None, ""), ex("10.77.0.9", None, "")], "in the networks of projects"),
            (vec![ex("100.101.102.103", Some(0), "")], "port 0"),
            (vec![ex("100.101.102.103", None, &"é".repeat(NOTE_MAX + 1))], "at most 200 characters"),
            (vec![ex("100.101.102.103", None, "line\nbreak")], "without control characters"),
            (vec![ex("100.101.102.103", Some(5432), "a"), ex("100.101.102.103/32", Some(5432), "b")], "is given twice"),
            ((0..=MAX_EXCEPTIONS as u8).map(|i| ex(&format!("100.101.102.{i}"), None, "")).collect(), "at most 16"),
        ] {
            let refused = bad(list); let e = format!("{refused:#}");
            assert!(e.starts_with("project network: ") && e.contains(why), "{why}: {e:?}");
            assert_eq!(crate::api::ApiError::from(refused).into_response().status(), axum::http::StatusCode::BAD_REQUEST, "{e}");
        }
        assert_eq!(normalize_exceptions(vec![ex("10.76.255.255", None, ""), ex("10.78.0.1", None, ""), ex("169.253.255.255", None, "")], "10.77").unwrap().len(), 3, "next to the project networks and link-local is fine");
        assert_eq!(normalize_exceptions((0..MAX_EXCEPTIONS as u8).map(|i| ex(&format!("100.101.102.{i}"), None, "")).collect(), "10.77").unwrap().len(), 16);
    }

    #[test]
    fn an_exception_is_held_against_the_hosts_addresses_and_the_platforms_networks() {
        let f = facts();
        let why = |to: &str| exception_conflict(&ex(to, None, ""), &f);
        for host in ["10.10.10.5", "100.70.0.1", "10.200.5.1"] {
            let w = why(host).unwrap_or_default();
            assert!(w.starts_with("project network: ") && w.contains("is an address of the host itself: an exception will not open it"), "{host}: {w}");
        }
        assert_eq!(why("10.200.9.0/24").as_deref(), Some("project network: 10.200.9.0/24 overlaps with the platform's network gitea-net (10.200.9.0/24) — an exception does not open its containers"));
        assert!(why("10.200.0.0/16").is_some_and(|w| w.contains(EGRESS_NET)), "wider than a platform network");
        for ok in ["10.10.10.0/24", "10.10.10.20", "100.90.2.97", "10.201.0.0/16"] { assert_eq!(why(ok), None, "{ok}"); }
    }

    // ---- what the table lets through ----

    #[test]
    fn a_workspace_reaches_its_own_network_its_ports_and_the_internet_and_nothing_else() {
        let k = kernel(&want(WsNetMode::Enforce));
        let a = |p: Pkt| k.packet(p);
        assert_eq!(a(conn("net-alpha", "10.77.3.250", 80, "net-alpha")), passed(), "its own network: the gate");
        assert_eq!(a(udp(conn("net-alpha", "10.77.3.18", 5353, "net-alpha"))), passed());
        assert_eq!(a(conn("net-alpha", "1.1.1.1", 443, "eth0")), passed(), "the internet");
        assert_eq!(a(udp(conn("net-alpha", "8.8.8.8", 53, "eth0"))), passed(), "a public resolver is the internet");
        assert_eq!(a(published("net-alpha", "100.70.0.1", 8444)), passed(), "Coder by the tailnet name");
        assert_eq!(a(published("net-alpha", "10.10.10.5", 8444)), passed(), "Coder by the LAN address");
        assert_eq!(a(published("net-alpha", "100.70.0.1", 8452)), passed(), "the app it holds a grant from");
        assert_eq!(a(published("net-alpha", "100.70.0.1", 8460)), passed(), "its preview");
        for port in [9120, 8453, 8461, 443, 8445, 80] { assert_eq!(a(published("net-alpha", "100.70.0.1", port)), refused(PROHIBITED, "alpha:port"), "port {port}"); }
        assert_eq!(a(udp(published("net-alpha", "100.70.0.1", 8444))), refused(PROHIBITED, "alpha:port"), "Coder is published over TCP only");
        assert_eq!(a(conn("net-alpha", "100.90.2.97", 443, "tailscale0")), refused(RESET, "alpha:tailnet"));
        for to in ["10.10.10.1", "10.200.9.4", "10.77.4.10", "172.17.0.5", "192.168.1.1", "169.254.169.254"] { assert_eq!(a(conn("net-alpha", to, 80, "eth0")), refused(RESET, "alpha:private"), "{to}"); }
        assert_eq!(a(conn("net-alpha", "100.101.102.103", 5432, "tailscale0")), passed(), "an exception, TCP");
        assert_eq!(a(udp(conn("net-alpha", "100.101.102.103", 5432, "tailscale0"))), passed(), "and UDP");
        assert_eq!(a(conn("net-alpha", "100.101.102.103", 5433, "tailscale0")), refused(RESET, "alpha:tailnet"), "only that port");
        assert_eq!(a(conn("net-alpha", "10.10.10.20", 445, "eth0")), passed());
        let b = |p: Pkt| a(from("10.77.4.17", p));
        assert_eq!(b(conn("net-beta", "100.101.102.103", 5432, "tailscale0")), refused(RESET, "beta:tailnet"), "one project's exceptions are not another's");
        assert_eq!(b(conn("net-beta", "100.90.0.7", 22, "tailscale0")), passed());
        assert_eq!(b(published("net-beta", "100.70.0.1", 8452)), refused(PROHIBITED, "beta:port"), "alpha's app is not beta's");
        assert_eq!(a(conn("net-alpha", "10.77.3.1", 22, "")), passed(), "the host itself from a workspace is the perimeter's business");
    }

    #[test]
    fn a_published_port_is_judged_before_any_exception() {
        let lan = ProjectNet { exceptions: vec![ex("10.10.10.0/24", None, "nas and printer")], ..alpha() };
        let k = kernel(&render(WsNetMode::Enforce, &[lan], &facts(), &providers(), "10.77"));
        for port in [9120, 8453, 8461, 8445, 443] { assert_eq!(k.packet(published("net-alpha", "10.10.10.5", port)), refused(PROHIBITED, "alpha:port"), "{port}"); }
        assert_eq!(k.packet(published("net-alpha", "10.10.10.5", 8452)), passed(), "its own app by the LAN address");
        assert_eq!(k.packet(conn("net-alpha", "10.10.10.20", 445, "eth0")), passed(), "the NAS");
    }

    /// The kernel sends a reset for a packet that came in by a bridge port straight out of that port, past the reverse
    /// translation — for a destination-NATed flow the sender would not know it and would wait out its timeout (the lab on
    /// the kernel of a live server). So such a flow is answered with the ICMP error, which is translated back.
    #[test]
    fn a_destination_nated_flow_is_refused_with_the_icmp_answer_over_tcp_too() {
        let w = want(WsNetMode::Enforce);
        let refuse = &w.chains.iter().find(|c| c.name == "refuse").unwrap().rules;
        assert_eq!(refuse.first().map(String::as_str), Some("ct status dnat reject with icmpx type admin-prohibited"), "before the reset: {refuse:?}");
        let k = kernel(&w);
        assert_eq!(k.packet(published("net-alpha", "100.70.0.1", 9120)), refused(PROHIBITED, "alpha:port"), "a workspace to a published port that is not its own");
        assert_eq!(k.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0")), refused(RESET, "alpha:tailnet"), "no NAT: the reset carries the address that was dialled");
        let gate_to_published = Pkt { orig: Some((ip("100.70.0.1"), 9120)), ..egress("10.200.1.2", 9120, "br-edge") };
        assert_eq!(k.packet(gate_to_published), refused(PROHIBITED, "alpha:gate"), "a gate that dials a published port of the host");
    }

    #[test]
    fn a_forged_source_or_ipv6_is_dropped_first_and_a_projects_own_ipv6_stays_on_its_bridge() {
        let k = kernel(&want(WsNetMode::Enforce));
        // another project's address, a platform container's, the internet's — dropped (an answer would go to it)
        assert_eq!(k.packet(from("10.77.4.5", conn("net-alpha", "1.1.1.1", 443, "eth0"))), dropped("alpha:spoof"));
        assert_eq!(k.packet(from("10.200.1.2", conn("net-alpha", "10.77.3.18", 80, "net-alpha"))), dropped("alpha:spoof"), "a bridged frame with a platform container's address");
        assert_eq!(k.packet(from("192.168.1.20", conn("net-alpha", "10.77.3.17", 5000, "net-alpha"))), dropped("alpha:spoof"), "the frame that would make up a flow from a LAN machine");
        // the bridge's own address is the host's, never a workspace's
        assert_eq!(k.packet(from("10.77.3.1", conn("net-alpha", "1.1.1.1", 443, "eth0"))), dropped("alpha:spoof"));
        // IPv6 between instances on the bridge is the project's own layer two; leaving the bridge it is dropped
        assert_eq!(k.packet(six("fd00::5", "fd00::6", conn("net-alpha", "1.1.1.1", 443, "net-alpha"))), passed());
        assert_eq!(k.packet(six("2001:db8::5", "2606:4700::1111", conn("net-alpha", "1.1.1.1", 443, "eth0"))), dropped("alpha:spoof"));
        assert_eq!(k.packet(udp(six("fe80::5", "ff02::2", conn("net-alpha", "1.1.1.1", 0, "eth0")))), (V::Drop, vec![]), "link-local, not counted");
        assert_eq!(k.packet(six("fd00::5", "fd00::6", conn("net-beta", "1.1.1.1", 443, "net-alpha"))), (V::Drop, vec!["beta:spoof".to_string()]), "not into another project's bridge");
        assert_eq!(k.packet(udp(from("0.0.0.0", conn("net-alpha", "255.255.255.255", 67, "net-alpha")))), passed(), "DHCP before an address");
        // an unknown bridge: nothing from outside the project base, none of the host's addresses in it
        assert_eq!(k.packet(from("10.78.0.5", conn("net-gamma", "1.1.1.1", 443, "eth0"))), dropped("-:spoof"));
        assert_eq!(k.packet(from("10.77.3.1", conn("net-gamma", "1.1.1.1", 443, "eth0"))), dropped("-:spoof"));
        assert_eq!(k.packet(from("10.77.9.5", conn("net-gamma", "100.90.2.97", 443, "tailscale0"))), refused(RESET, "-:tailnet"), "its own source: refused with an answer");
        let r = kernel(&want(WsNetMode::Report));
        assert_eq!(r.packet(from("10.77.4.5", conn("net-alpha", "1.1.1.1", 443, "eth0"))), (V::Pass, vec!["alpha:spoof".to_string()]));
    }

    #[test]
    fn a_source_of_the_project_base_coming_in_elsewhere_is_dropped() {
        let k = kernel(&want(WsNetMode::Enforce));
        // a workspace that routes through its gate onto an app network arrives there with its own address
        assert_eq!(k.packet(from("10.77.3.17", conn("br-gitea", "10.200.9.1", 9000, ""))), dropped("alpha:spoof"), "to the host's address on the app network");
        assert_eq!(k.packet(from("10.77.3.17", conn("br-gitea", "10.200.9.2", 3000, "br-gitea"))), dropped("alpha:spoof"), "to the app's containers");
        assert_eq!(k.packet(from("10.77.3.17", conn("eth0", "10.200.1.2", 443, "br-edge"))), dropped("alpha:spoof"), "from the LAN side");
        assert_eq!(k.packet(from("10.77.9.9", conn("br-egress0", "1.1.1.1", 443, "eth0"))), dropped("-:spoof"), "the project base, no project known");
        // what is not forged passes: the host to itself, a workspace to the host (the perimeter's), the edge to a workspace
        assert_eq!(k.packet(from("10.77.3.1", conn("lo", "10.77.3.1", 53, ""))), passed());
        assert_eq!(k.packet(conn("net-alpha", "10.77.3.1", 53, "")), passed());
        assert_eq!(k.packet(from("10.200.1.2", conn("br-edge", "10.77.3.17", 3000, "net-alpha"))), passed());
    }

    #[test]
    fn what_a_workspace_sends_to_the_host_carries_its_own_source() {
        let k = kernel(&want(WsNetMode::Enforce));
        assert_eq!(k.packet(conn("net-alpha", "10.77.3.1", 53, "")), passed(), "its own address: on to the perimeter");
        assert_eq!(k.packet(udp(from("0.0.0.0", conn("net-alpha", "255.255.255.255", 67, "")))), passed(), "DHCP before an address");
        assert_eq!(k.packet(from("192.168.1.20", conn("net-alpha", "10.77.3.1", 53, ""))), dropped("alpha:spoof"), "a forged source: the host would answer it");
        assert_eq!(k.packet(from("10.77.4.17", conn("net-alpha", "10.77.3.1", 53, ""))), dropped("alpha:spoof"), "another project's address");
        assert_eq!(k.packet(from("10.77.3.1", conn("net-alpha", "10.77.3.1", 53, ""))), dropped("alpha:spoof"), "the bridge's own address");
        assert_eq!(k.packet(six("2001:db8::5", "fd00::1", conn("net-alpha", "10.77.3.1", 53, ""))), dropped("alpha:spoof"), "IPv6");
        assert_eq!(k.packet(from("10.78.0.5", conn("net-gamma", "10.77.9.1", 53, ""))), dropped("-:spoof"), "an unknown bridge: nothing outside the project base");
        assert_eq!(k.packet(from("10.77.9.5", conn("net-gamma", "10.77.9.1", 53, ""))), passed());
    }

    #[test]
    fn a_packet_conntrack_calls_invalid_is_dropped_silently() {
        let invalid = |p: Pkt| Pkt { invalid: true, ..p };
        let k = kernel(&want(WsNetMode::Enforce));
        assert_eq!(k.packet(invalid(egress("100.90.2.97", 443, "tailscale0"))), (V::Drop, vec![]), "an out-of-window segment of a provider stream: no reset");
        assert_eq!(k.packet(invalid(conn("net-alpha", "1.1.1.1", 443, "eth0"))), (V::Drop, vec![]));
        assert_eq!(k.packet(invalid(conn("net-alpha", "100.90.2.97", 443, "tailscale0"))), (V::Drop, vec![]), "not counted either");
        assert_eq!(k.packet(invalid(on_app("1.1.1.1", 443, "eth0"))), (V::Drop, vec![]));
        let r = kernel(&want(WsNetMode::Report));
        assert_eq!(r.packet(invalid(conn("net-alpha", "100.90.2.97", 443, "tailscale0"))), passed(), "report: passes, uncounted");
    }

    #[test]
    fn a_bridge_the_core_does_not_know_gets_the_generic_refusals() {
        let k = kernel(&render(WsNetMode::Enforce, &[alpha()], &facts(), &BTreeMap::new(), "10.77"));
        let g = |p: Pkt| k.packet(from("10.77.9.5", p));
        assert_eq!(g(conn("net-gamma", "100.90.2.97", 443, "tailscale0")), refused(RESET, "-:tailnet"));
        assert_eq!(g(conn("net-gamma", "192.168.1.1", 80, "eth0")), refused(RESET, "-:private"));
        assert_eq!(g(published("net-gamma", "100.70.0.1", 8444)), refused(PROHIBITED, "-:port"), "no published port is its own");
        assert_eq!(g(conn("net-gamma", "1.1.1.1", 443, "eth0")), passed(), "the internet");
    }

    #[test]
    fn answers_pass_only_for_flows_a_platform_container_opened() {
        let w = want(WsNetMode::Enforce);
        assert!(w.chains.iter().find(|c| c.name == "p_alpha").unwrap().rules.contains(&"ct direction reply ct original ip saddr { 10.200.1.0/24, 10.200.5.0/24, 10.200.9.0/24 } ct original ip daddr 10.77.3.0/24 accept".to_string()), "not the bridge's own address: the host's flows never pass the forward hook");
        let k = kernel(&w);
        assert_eq!(k.packet(answer(conn("net-alpha", "10.200.1.2", 51000, "br-edge"))), passed(), "a preview through the edge");
        assert_eq!(k.packet(answer(conn("net-alpha", "192.168.1.20", 5000, "eth0"))), refused(RESET, "alpha:private"), "a flow from the LAN (a static route, a forward)");
        assert_eq!(k.packet(udp(answer(conn("net-alpha", "100.90.2.97", 53, "tailscale0")))), refused(PROHIBITED, "alpha:tailnet"), "a flow from the tailnet (a subnet route)");
        assert_eq!(k.packet(answer(conn("net-alpha", "1.1.1.1", 443, "eth0"))), passed(), "the internet is the internet");
    }

    #[test]
    fn report_counts_each_triple_once_an_hour_in_its_projects_own_set_and_never_drops() {
        let w = want(WsNetMode::Report);
        let text = transaction(&w, None);
        assert!(!text.contains("reject") && !text.contains(" drop") && !text.contains("goto refuse"), "nothing in report drops or rejects");
        assert!(text.contains("\tset s4_alpha { type ipv4_addr . ipv4_addr . inet_service; size 21845; flags dynamic,timeout; timeout 1h; }"), "the 65535 shared by alpha, beta and `-`");
        let r = kernel(&w);
        let tailnet = conn("net-alpha", "100.90.2.97", 443, "tailscale0");
        assert_eq!(r.packet(tailnet), (V::Pass, vec!["alpha:tailnet".to_string()]));
        assert_eq!(r.packet(tailnet), passed(), "the same triple again within the hour");
        let ping = Pkt { proto: "icmp", dport: 0, ..conn("net-alpha", "10.10.10.1", 0, "eth0") };
        assert_eq!(r.packet(ping), (V::Pass, vec!["alpha:private".to_string()]), "without ports: port 0");
        assert_eq!(r.packet(ping), passed());
        // `port` is keyed on what was dialled: two published ports behind one container are two triples
        let behind = |port: u16| Pkt { orig: Some((ip("100.70.0.1"), port)), dport: 80, ..conn("net-alpha", "10.200.1.2", 80, "br-edge") };
        assert_eq!(r.packet(behind(9120)), (V::Pass, vec!["alpha:port".to_string()]));
        assert_eq!(r.packet(behind(9121)), (V::Pass, vec!["alpha:port".to_string()]));
        // alpha's set full (a scan): alpha is not counted any more, nothing is dropped, beta is still counted
        r.caps.lock().unwrap().insert("s4_alpha".into(), 0);
        assert_eq!(r.packet(conn("net-alpha", "100.90.2.97", 8080, "tailscale0")), passed());
        assert_eq!(r.packet(from("10.77.4.17", conn("net-beta", "100.90.2.97", 8080, "tailscale0"))), (V::Pass, vec!["beta:tailnet".to_string()]));
        let e = kernel(&want(WsNetMode::Enforce));
        e.caps.lock().unwrap().insert("s4_alpha".into(), 0);
        assert_eq!(e.packet(conn("net-alpha", "100.90.2.97", 8080, "tailscale0")), (V::Reject(RESET.into()), vec![]), "enforce still refuses, uncounted");
    }

    #[test]
    fn the_gates_go_only_to_their_own_providers_whatever_bridge_they_leave_by() {
        let k = kernel(&want(WsNetMode::Enforce));
        let g = |p: Pkt| k.packet(p);
        assert_eq!(g(egress("100.90.2.97", 443, "tailscale0")), passed(), "alpha's gate: its provider");
        assert_eq!(g(from("10.200.5.3", egress("100.90.2.97", 443, "tailscale0"))), refused(RESET, "beta:gate"), "beta's gate: not alpha's provider");
        assert_eq!(g(egress("100.90.2.97", 80, "tailscale0")), refused(RESET, "alpha:gate"), "only its port");
        assert_eq!(g(egress("1.1.1.1", 443, "eth0")), refused(RESET, "alpha:gate"), "not the internet");
        assert_eq!(g(egress("10.200.5.3", 80, "br-egress0")), refused(RESET, "alpha:gate"), "not another gate");
        assert_eq!(g(egress("10.200.5.1", 22, "")), refused(RESET, "alpha:gate"), "not the host's own services");
        assert_eq!(g(answer(egress("10.200.5.1", 40000, ""))), passed(), "answers to what the host opened");
        // on the egress bridge only the gates' addresses there: anything else is forged and dropped
        assert_eq!(g(from("10.200.9.3", egress("1.1.1.1", 443, "eth0"))), refused(RESET, "alpha:gate"), "alpha's gate with its address of another network: judged as alpha's gate");
        assert_eq!(g(from("10.200.5.77", egress("1.1.1.1", 443, "eth0"))), dropped("-:spoof"));
        assert_eq!(g(from("100.90.2.97", egress("1.1.1.1", 443, "eth0"))), dropped("-:spoof"), "the provider's address as a source");
        assert_eq!(g(six("2001:db8::7", "2606:4700::1111", egress("1.1.1.1", 443, "eth0"))), dropped("-:spoof"), "IPv6 from the egress bridge");
        assert_eq!(g(answer(egress("100.90.2.97", 443, "tailscale0"))), refused(RESET, "alpha:gate"), "the answering direction toward the provider");
        // the same gate on an app network
        assert_eq!(g(on_app("10.200.9.2", 3000, "br-gitea")), passed(), "the app it is attached to that network for");
        assert_eq!(g(on_app("1.1.1.1", 8443, "eth0")), refused(RESET, "alpha:gate"), "the internet through the app network");
        assert_eq!(g(on_app("10.200.9.4", 8080, "br-gitea")), refused(RESET, "alpha:gate"), "beta's gate on the network they share");
        assert_eq!(g(on_app("10.200.9.1", 22, "")), refused(RESET, "alpha:gate"), "the host through the app network");
        assert_eq!(g(from("10.200.9.2", on_app("1.1.1.1", 443, "eth0"))), passed(), "the app's own containers are not the core's business");
        // a gate sending from another of its own addresses is judged all the same: to another gate, to the host, outward
        assert_eq!(g(from("10.200.5.2", on_app("10.200.9.4", 8081, "br-gitea"))), refused(RESET, "alpha:gate"), "another gate, from alpha's egress address");
        assert_eq!(g(from("10.200.5.2", on_app("10.200.9.1", 23, ""))), refused(RESET, "alpha:gate"), "the host's address on the app bridge, from its egress address");
        assert_eq!(g(from("10.200.5.2", on_app("1.1.1.1", 8444, "eth0"))), refused(RESET, "alpha:gate"), "outward through the app network, from its egress address");
        assert_eq!(g(from("10.200.5.2", on_app("10.200.9.2", 3001, "br-gitea"))), refused(RESET, "alpha:gate"), "the app's containers only with its address on that network");
        // IPv6: a gate's own addresses are judged like its IPv4 ones — no way out
        let six_gate = |to6: &str, out: &'static str| six("fd00:9::3", to6, on_app("1.1.1.1", 443, out));
        let f6 = NetFacts { gates6: vec![("alpha".into(), "br-gitea".into(), "fd00:9::3".parse().unwrap()), ("alpha".into(), "br-egress0".into(), "fd00:5::2".parse().unwrap())], ..facts() };
        let k6 = kernel(&render(WsNetMode::Enforce, &[alpha(), beta()], &f6, &providers(), "10.77"));
        assert_eq!(k6.packet(six_gate("2606:4700::1111", "eth0")), refused(RESET, "alpha:gate"), "outward over IPv6 from the app network");
        assert_eq!(k6.packet(six("fd00:5::2", "2606:4700::1111", egress("1.1.1.1", 443, "eth0"))), refused(RESET, "alpha:gate"), "outward over IPv6 from the egress bridge");
        assert_eq!(k6.packet(six("fd00:5::99", "2606:4700::1111", egress("1.1.1.1", 443, "eth0"))), dropped("-:spoof"), "an IPv6 address on the egress bridge that is no gate's");
        let local = render(WsNetMode::Enforce, &[alpha()], &facts(), &BTreeMap::from([("alpha".to_string(), vec![(ip("100.70.0.1"), 8458)])]), "10.77");
        assert_eq!(judge(&local, Pkt { orig: Some((ip("100.70.0.1"), 8458)), ..egress("10.200.9.2", 8317, "br-gitea") }), passed(), "a provider behind a published port: by where the gate dialled");
    }

    #[test]
    fn a_provider_the_core_cannot_tell_takes_no_gate_rule_away() {
        let k = kernel(&render(WsNetMode::Enforce, &[alpha(), beta()], &facts(), &BTreeMap::new(), "10.77"));
        assert_eq!(k.packet(egress("100.90.2.97", 443, "tailscale0")), refused(RESET, "alpha:gate"), "no provider known: none allowed");
        assert_eq!(k.packet(egress("1.1.1.1", 443, "eth0")), refused(RESET, "alpha:gate"));
        assert_eq!(k.packet(on_app("10.200.9.2", 3000, "br-gitea")), passed(), "the app network keeps working");
    }

    #[test]
    fn the_gates_dns_comes_from_the_host_alone() {
        assert_eq!(gate_resolvers(Some("nameserver 127.0.0.53\noptions edns0 trust-ad\n"), None), (vec![], None), "the stub: Docker asks it from the host's namespace");
        assert_eq!(gate_resolvers(Some("nameserver 127.0.0.53\n"), Some(r#"{"log-driver": "json-file"}"#)), (vec![], None));
        assert_eq!(gate_resolvers(Some("nameserver 10.10.10.1\nnameserver 127.0.0.53\nnameserver fe80::1\n"), None), (vec![ip("10.10.10.1")], None));
        assert_eq!(gate_resolvers(Some("nameserver 10.10.10.1\n"), Some(r#"{"dns": ["9.9.9.9", " 1.1.1.1 "]}"#)), (vec![ip("1.1.1.1"), ip("9.9.9.9")], None), "Docker's own dns first");
        let (v, note) = gate_resolvers(None, None);
        assert!(v.is_empty() && note.as_deref().is_some_and(|n| n.contains("resolver not found")), "{note:?}");
        let stub = kernel(&want(WsNetMode::Enforce));
        assert_eq!(stub.packet(udp(egress("10.10.10.1", 53, "eth0"))), refused(PROHIBITED, "alpha:gate"), "no port 53 anywhere");
        let named = kernel(&render(WsNetMode::Enforce, &[alpha()], &NetFacts { gate_dns: vec![ip("10.10.10.1")], ..facts() }, &providers(), "10.77"));
        assert_eq!(named.packet(udp(egress("10.10.10.1", 53, "eth0"))), passed());
        assert_eq!(named.packet(egress("10.10.10.1", 53, "eth0")), passed(), "over TCP too");
        assert_eq!(named.packet(udp(egress("9.9.9.9", 53, "eth0"))), refused(PROHIBITED, "alpha:gate"));
    }

    #[test]
    fn an_exit_node_keeps_the_internet_and_the_tailnet_stays_closed() {
        let (routes, exit) = ts_routes("100.90.2.97 dev tailscale0 \n192.168.50.0/24 dev tailscale0 \n203.0.113.0/24 dev tailscale0 \n203.0.113.128/25 dev tailscale0 \nthrow 127.0.0.0/8 \ndefault dev tailscale0 \n198.51.100.0/24 dev eth9 \n");
        assert_eq!((routes.clone(), exit), (vec!["203.0.113.0/24".to_string()], true));
        let k = kernel(&render(WsNetMode::Enforce, &[alpha()], &NetFacts { ts_routes: routes, exit_node: true, ..facts() }, &providers(), "10.77"));
        assert_eq!(k.packet(conn("net-alpha", "1.1.1.1", 443, "tailscale0")), passed(), "the internet through the exit node");
        assert_eq!(k.packet(conn("net-alpha", "203.0.113.9", 443, "tailscale0")), refused(RESET, "alpha:tailnet"), "a peer's subnet route");
        assert_eq!(k.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0")), refused(RESET, "alpha:tailnet"));
    }

    #[test]
    fn a_port_published_over_udp_is_reached_over_udp() {
        let mut pp = facts().published;
        pp.insert(8455, BTreeSet::from(["udp"]));
        pp.insert(8452, BTreeSet::from(["tcp", "udp"]));
        assert_eq!(with_protocols(&[8444, 8452, 8455, 8470], &pp), vec![(8444, "tcp"), (8452, "tcp"), (8452, "udp"), (8455, "udp"), (8470, "tcp")]);
        let k = kernel(&render(WsNetMode::Enforce, &[ProjectNet { ports: with_protocols(&[8444, 8452, 8455], &pp), ..alpha() }], &facts(), &BTreeMap::new(), "10.77"));
        assert_eq!(k.packet(udp(published("net-alpha", "100.70.0.1", 8455))), passed());
        assert_eq!(k.packet(published("net-alpha", "100.70.0.1", 8455)), refused(PROHIBITED, "alpha:port"), "only by the protocol it is published with");
    }

    // ---- the table in the kernel ----

    #[tokio::test]
    async fn one_table_replaced_whole_and_put_again_when_a_hand_changed_it() {
        let w = want(WsNetMode::Enforce);
        let first = transaction(&w, None);
        assert!(first.starts_with(&format!("table inet {TABLE} {{\n")) && !first.contains("delete"), "the first: the table and nothing else");
        assert!(first.contains("\t\ttype filter hook forward priority -5; policy accept;") && !first.contains("mark") && !first.contains("ip filter"));
        let sim = Sim::host();
        let a = apply(&sim, &w, None).await.unwrap();
        assert_eq!((a.error.clone(), sim.transactions().len()), (None, 1));
        let put = a.put.clone().expect("what was put");
        assert_eq!(put.0, w.version);
        // the same table again: read back, nothing written
        let again = apply(&sim, &w, Some(&put)).await.unwrap();
        assert!(again.changed.is_empty() && again.error.is_none() && sim.transactions().is_empty());
        // a hand changes it (a rule taken away): the next pass puts it again, whole
        sim.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0"));
        sim.nft.lock().unwrap().as_mut().unwrap().chain_mut("p_alpha").unwrap().2.retain(|r| !r.contains("100.64.0.0/10"));
        let back = apply(&sim, &w, Some(&put)).await.unwrap();
        assert!(back.notes.iter().any(|n| n.contains("was changed by hand")), "{:?}", back.notes);
        assert_eq!(sim.transactions(), vec![format!("nft -f delete table inet {TABLE}")]);
        assert!(sim.rules("p_alpha").iter().any(|r| r.contains("100.64.0.0/10")));
        // another version (alpha gets a preview): deleted and defined in one transaction; the counts go on — each counter
        // starts from what it held — and the triples seen start empty
        sim.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0"));
        sim.packet(from("10.77.4.17", conn("net-beta", "192.168.1.1", 80, "eth0")));
        let (alpha_n, beta_n) = (sim.counter("enforce_alpha_tailnet").unwrap(), sim.counter("enforce_beta_private").unwrap());
        assert_eq!((alpha_n, beta_n), (2, 1), "alpha's count went on across the put-again above: once before it, once after");
        let mut a2 = alpha();
        a2.ports.push((8461, "tcp"));
        let w2 = render(WsNetMode::Enforce, &[a2, beta()], &facts(), &providers(), "10.77");
        let held = parse_kernel(&sim.table().unwrap().json()).unwrap();
        let t2 = transaction(&w2, Some(&held));
        assert!(t2.starts_with(&format!("delete table inet {TABLE}\ntable inet {TABLE} {{\n")) && t2.contains("\tcounter enforce_alpha_tailnet { packets 2 bytes 120 }\n"), "{t2}");
        apply(&sim, &w2, Some(&put)).await.unwrap();
        assert_eq!((sim.counter("enforce_alpha_tailnet"), sim.counter("enforce_beta_private"), sim.transactions().len()), (Some(alpha_n), Some(beta_n), 1), "the counts survive a change of the rules");
        assert_eq!(sim.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0")).1, vec!["alpha:tailnet".to_string()], "the same triple may be counted once more");
        assert_eq!(sim.counter("enforce_alpha_tailnet"), Some(alpha_n + 1));
        // a change of mode starts the counts again: nothing is carried into the report table
        let report = transaction(&render(WsNetMode::Report, &[alpha(), beta()], &facts(), &providers(), "10.77"), Some(&parse_kernel(&sim.table().unwrap().json()).unwrap()));
        assert!(!report.contains("packets"), "{report}");
        // the version covers the sets' definitions too
        let mut other = w2.clone();
        other.sets[0].2 = 7;
        assert_ne!(version_of(&other), version_of(&Want { version: String::new(), ..w2.clone() }));
        // a transaction the kernel refuses leaves the table it had
        *sim.refuse.lock().unwrap() = vec!["8462".into()];
        let mut a3 = alpha();
        a3.ports.push((8462, "tcp"));
        let before = sim.table();
        let f = apply(&sim, &render(WsNetMode::Enforce, &[a3, beta()], &facts(), &providers(), "10.77"), None).await.unwrap();
        assert!(f.error.is_some() && sim.table() == before);
    }

    #[tokio::test]
    async fn a_change_of_mode_starts_the_counts_again_and_off_deletes_the_table() {
        let sim = Sim::host();
        apply(&sim, &want(WsNetMode::Report), None).await.unwrap();
        let tailnet = conn("net-alpha", "100.90.2.97", 443, "tailscale0");
        assert_eq!(sim.packet(tailnet), (V::Pass, vec!["alpha:tailnet".to_string()]));
        let e = apply(&sim, &want(WsNetMode::Enforce), None).await.unwrap();
        assert!(e.kernel.unwrap().counters.iter().all(|(c, n)| c.starts_with("enforce_") && *n == 0));
        assert_eq!(sim.packet(tailnet), refused(RESET, "alpha:tailnet"), "counted again under enforce");
        assert_eq!(apply(&sim, &Want::off(), None).await.unwrap().changed, vec![format!("the table inet {TABLE} was taken down")]);
        assert!(sim.table().is_none());
        sim.log();
        assert!(apply(&sim, &Want::off(), None).await.unwrap().changed.is_empty());
        assert_eq!(sim.log(), ["nft list"]);
    }

    // ---- the passes ----

    pub(crate) const NETWORKS: &str = r#"[
        {"Name": "cloudos-egress", "Id": "e9e9e9e9e9e9aaaabbbb", "Driver": "bridge", "Options": {}, "IPAM": {"Config": [{"Subnet": "10.200.5.0/24", "Gateway": "10.200.5.1"}]}},
        {"Name": "gitea-net", "Id": "9a9a9a9a9a9a00001111", "Driver": "bridge", "Options": {}, "IPAM": {"Config": [{"Subnet": "10.200.9.0/24"}, {"Subnet": "fd00:9::/64"}]}},
        {"Name": "bridge", "Id": "1111", "Driver": "bridge", "Options": {"com.docker.network.bridge.name": "docker0"}, "IPAM": {"Config": [{"Subnet": "172.17.0.0/16"}]}},
        {"Name": "odd", "Id": "2222", "Driver": "bridge", "Options": {"com.docker.network.bridge.name": "br\" accept;"}, "IPAM": {"Config": [{"Subnet": "172.30.0.0/16"}]}},
        {"Name": "mv-net-alpha", "Id": "7777777777777777", "Driver": "macvlan", "IPAM": {"Config": [{"Subnet": "10.77.3.0/24"}]}},
        {"Name": "host", "Id": "8888888888888888", "Driver": "host"}
    ]"#;
    /// What an older answer said: gitea's network was not there yet.
    const NETWORKS_OLD: &str = r#"[{"Name": "cloudos-egress", "Id": "e9e9e9e9e9e9aaaabbbb", "Driver": "bridge", "Options": {}, "IPAM": {"Config": [{"Subnet": "10.200.5.0/24"}]}}]"#;
    pub(crate) const CONTAINERS: &str = r#"[
        {"Id": "g1", "Names": ["/gate-alpha"], "Labels": {"cloudos.kind": "gate"}, "Ports": [],
         "NetworkSettings": {"Networks": {"mv-net-alpha": {"IPAddress": "10.77.3.250"}, "cloudos-egress": {"IPAddress": "10.200.5.2"}, "gitea-net": {"IPAddress": "10.200.9.3", "GlobalIPv6Address": "fd00:9::3"}, "odd": {"IPAddress": "172.30.0.3"}}}},
        {"Id": "g9", "Names": ["/gate-zeta"], "Labels": {"cloudos.kind": "gate"}, "NetworkSettings": {"Networks": {"cloudos-egress": {"IPAddress": "10.200.5.9"}}}},
        {"Id": "e1", "Names": ["/cloudos-edge"], "Labels": {}, "NetworkSettings": {"Networks": {"bridge": {"IPAddress": "172.17.0.2"}}},
         "Ports": [{"PrivatePort": 8444, "PublicPort": 8444, "Type": "tcp", "IP": "0.0.0.0"}, {"PrivatePort": 8452, "PublicPort": 8452, "Type": "tcp"}, {"PrivatePort": 8452, "PublicPort": 8452, "Type": "udp"},
                   {"PrivatePort": 8460, "PublicPort": 8460, "Type": "tcp"}, {"PrivatePort": 443, "PublicPort": 443, "Type": "tcp"}, {"PrivatePort": 7080, "Type": "tcp"}]}
    ]"#;

    /// A Docker with the networks and containers above; its first answer comes `stall` late (with `first` instead of the
    /// networks when given); every request is told on `asked`.
    pub(crate) async fn fake_docker(dir: &std::path::Path, stall: Option<Duration>, first: Option<&'static str>, asked: Option<tokio::sync::mpsc::UnboundedSender<()>>) {
        let l = tokio::net::UnixListener::bind(dir.join("docker.sock")).unwrap();
        let first_req = Arc::new(AtomicBool::new(true));
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let (first_req, asked) = (first_req.clone(), asked.clone());
            async move {
                if let Some(tx) = &asked { let _ = tx.send(()); }
                let is_first = first_req.swap(false, Ordering::SeqCst);
                if let Some(d) = stall.filter(|_| is_first) { tokio::time::sleep(d).await; }
                let body = |s: &str| axum::Json(serde_json::from_str::<serde_json::Value>(s).unwrap()).into_response();
                let p = uri.path().to_string();
                if p.ends_with("/networks") { return body(if is_first { first.unwrap_or(NETWORKS) } else { NETWORKS }) }
                if p.ends_with("/containers/json") { return body(CONTAINERS) }
                (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "message": "not found" }))).into_response()
            }
        });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
    }

    pub(crate) fn setup(s: &Service) -> Arc<Sim> {
        crate::tests::add_project(s, "alpha", 3);
        crate::tests::add_project(s, "beta", 4);
        let app = |yaml: &str, port: Option<u16>| { let m: AppManifest = serde_yaml_ng::from_str(yaml).unwrap(); AppState { name: m.name.clone(), manifest: m, port, komodo_stack_id: None, installed_at: String::new() } };
        s.store.upsert_app(&app("name: llm-external\ntype: external\nexternal:\n  url_env: LLM_EXTERNAL_URL\n", None)).unwrap();
        s.store.upsert_app(&app("name: gitea\n", Some(8452))).unwrap();
        s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", "https://100.90.2.97").unwrap();
        for (p, cap, a) in [("alpha", "llm", "llm-external"), ("alpha", "git", "gitea")] { s.store.put_grant(&Grant { project: p.into(), capability: cap.into(), app: a.into(), granted_at: String::new() }).unwrap(); }
        s.store.put_previews(&[Preview { project: "alpha".into(), port: 3000, edge_port: 8460, created_at: String::new() }]).unwrap();
        let sim = Arc::new(Sim::host());
        s.wsnet.set_host(sim.clone());
        sim
    }

    fn chain_of<'a>(w: &'a Want, n: &str) -> &'a [String] { &w.chains.iter().find(|c| c.name == n).unwrap_or_else(|| panic!("no chain {n}")).rules }

    #[tokio::test]
    async fn the_service_builds_the_table_from_its_projects_grants_previews_and_gates() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        *sim.routes.lock().unwrap() = "100.90.2.97 dev tailscale0\n203.0.113.0/24 dev tailscale0\ndefault dev tailscale0\n".into();
        let (w, notes) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].starts_with("Docker network \"odd\": the bridge name \"br\\\" accept;\" has characters that are not allowed — the bridge is skipped, no rules apply to the gates on it"), "{notes:?}");
        assert_eq!(notes[1], "Docker network \"gitea-net\": the gate has an IPv6 address on it — the gate rules apply to it, the gate has no way out over IPv6");
        assert!(notes[2].starts_with("a Tailscale exit node is in use"), "{notes:?}");
        assert!(chain_of(&w, "ws_input").contains(&"iifname \"br-9a9a9a9a9a9a\" ip6 saddr fd00:9::3 goto gates".to_string()), "{:?}", chain_of(&w, "ws_input"));
        assert!(chain_of(&w, "g_refuse").contains(&"ip6 saddr fd00:9::3 goto n_alpha_gate".to_string()));
        assert!(!table_text(&w).contains("accept;\""), "a bridge name with other signs never goes into the text");
        let alpha = chain_of(&w, "p_alpha");
        assert!(alpha.contains(&"ct status dnat ct direction original meta l4proto tcp ct original proto-dst { 8444, 8452, 8460 } accept".to_string()), "{alpha:?}");
        assert!(alpha.contains(&"ct status dnat ct direction original meta l4proto udp ct original proto-dst 8452 accept".to_string()), "{alpha:?}");
        assert!(alpha.contains(&"ip daddr { 100.64.0.0/10, 203.0.113.0/24 } goto n_alpha_tailnet".to_string()), "{alpha:?}");
        let gates = chain_of(&w, "gates");
        assert!(gates.contains(&"ip saddr { 10.200.5.2, 10.200.9.3 } ct direction original ct original ip daddr 100.90.2.97 meta l4proto tcp ct original proto-dst 443 accept".to_string()), "{gates:?}");
        assert!(!gates.iter().any(|r| r.contains("dport 53")), "the stub: no DNS rule");
        assert_eq!(chain_of(&w, "g_egress")[3..], ["ip6 saddr fd00:9::3 goto gates", "meta nfproto ipv6 goto n__none_spoof", "ip saddr != { 10.200.5.2, 10.200.9.3 } goto n__none_spoof", "goto gates"].map(str::to_string), "the egress bridge: a gate known by all its addresses");
        assert_eq!(s.ensure_ws_net().await.map_err(|e| format!("{e:#}")), Ok(vec![format!("table inet {TABLE}: {}", w.version)]));
        assert_eq!(sim.packet(from("10.200.9.3", conn("br-9a9a9a9a9a9a", "1.1.1.1", 443, "eth0"))), refused(RESET, "alpha:gate"));
        assert_eq!(s.ws_net_view().kernel, None, "the kernel holds what is configured");
        // a provider whose address cannot be told takes nothing away; the notes name it
        s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", "https://[fd7a:115c:a1e0::1]").unwrap();
        let (w2, notes) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert!(notes.iter().any(|n| n == "provider llm-external: the address is not understood — the gate of project alpha does not let anything through to it"), "{notes:?}");
        assert!(chain_of(&w2, "g_refuse").len() == 3 && !chain_of(&w2, "gates").iter().any(|r| r.contains("proto-dst 443")));
        // exceptions that got into the store unchecked are dropped with a note, the rest stands
        let mut beta = s.store.get_project("beta").unwrap().unwrap();
        beta.spec.net.exceptions = vec![ex("10.200.9.0/24", None, "gitea's network"), ex("10.10.10.20", None, "nas")];
        s.store.upsert_project(&beta).unwrap();
        let mut notes = vec![];
        let mut f = s.wsnet.facts().unwrap();
        f.host_addrs = sim.addrs();
        let p = s.ws_net_projects(&f, &mut notes).unwrap();
        assert_eq!(p[1].exceptions.iter().map(|e| e.to.as_str()).collect::<Vec<_>>(), vec!["10.10.10.20"]);
        assert!(notes.iter().any(|n| n.starts_with("project beta: the exception 10.200.9.0/24 was not applied — project network: 10.200.9.0/24 overlaps with the platform's network gitea-net")), "{notes:?}");
    }

    /// The panel guard's probe (`panelguard.rs`) meets what a workspace with no grants meets: from `net-_canary` with its own
    /// address, a destination-NATed connection to the panel is refused under `enforce` and passes, counted under its own
    /// name, under `report` — never under the unknown bridge. Its counts are the core's own and stay out of the view.
    #[tokio::test]
    async fn the_panel_guards_probe_is_judged_as_a_project_with_no_grants() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let mut s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        s.cfg = Arc::new(crate::config::Config { panel_guard: crate::config::PanelGuard::Report, ..(*s.cfg).clone() });
        let sim = setup(&s);
        let probe = |port: u16| from("10.77.255.250", published("net-_canary", "10.77.255.1", port));
        let (w, _) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert_eq!(chain_of(&w, "ws_forward").iter().filter(|r| r.starts_with("iifname \"net-_canary\" goto p__canary")).count(), 1);
        let k = kernel(&w);
        for port in [443, 8445, 8444] { assert_eq!(k.packet(probe(port)), refused(PROHIBITED, "_canary:port"), "{port}: no published port is its own, not even Coder's"); }
        assert_eq!(k.packet(from("10.77.255.250", conn("net-_canary", "10.77.255.1", 443, ""))), passed(), "the host itself: the perimeter's");
        assert_eq!(k.packet(from("10.77.3.17", conn("net-_canary", "1.1.1.1", 443, "eth0"))), dropped("_canary:spoof"), "another project's address");
        assert_eq!(k.counter("enforce__none_port"), Some(0), "not the unknown bridge");
        let (w, _) = s.ws_net_want(WsNetMode::Report).await.unwrap();
        let k = kernel(&w);
        assert_eq!(k.packet(probe(443)), (V::Pass, vec!["_canary:port".to_string()]));
        assert_eq!((k.counter("report__canary_port"), k.counter("report__none_port")), (Some(1), Some(0)));
        // in the kernel the core keeps (enforce on a fresh installation): counted there, not in what the API shows
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.packet(probe(443)), refused(PROHIBITED, "_canary:port"));
        assert_eq!(sim.packet(from("10.77.3.17", published("net-alpha", "100.70.0.1", 9120))), refused(PROHIBITED, "alpha:port"));
        s.ws_net_read().await.unwrap();
        let v = s.ws_net_view();
        assert_eq!(v.by_project.keys().collect::<Vec<_>>(), vec!["alpha"], "{:?}", v.by_project);
        assert_eq!((v.counts.port, s.wsnet.counts(Some(crate::panelguard::CANARY)).port), (1, 0));
        // the guard off: no such project in the table
        s.cfg = Arc::new(crate::config::Config { panel_guard: crate::config::PanelGuard::Off, ..(*s.cfg).clone() });
        let (w, _) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert!(!table_text(&w).contains("canary"));
        assert_eq!(kernel(&w).packet(probe(443)), refused(PROHIBITED, "-:port"));
    }

    #[tokio::test]
    async fn the_gates_dns_rule_comes_from_the_host_not_from_a_gates_file() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        // a gate writes what it likes into its own resolv.conf: nothing of it is read
        sim.files.lock().unwrap().insert("/var/lib/docker/containers/g1/resolv.conf".into(), "# ExtServers: [9.9.9.9]\n".into());
        let (w, _) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert!(!chain_of(&w, "gates").iter().any(|r| r.contains("dport 53")));
        sim.files.lock().unwrap().insert("/etc/resolv.conf".into(), "nameserver 10.10.10.1\n".into());
        let (w, _) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert!(chain_of(&w, "gates").contains(&"ip daddr 10.10.10.1 udp dport 53 accept".to_string()), "{:?}", chain_of(&w, "gates"));
        sim.files.lock().unwrap().insert("/etc/docker/daemon.json".into(), r#"{"dns": ["1.1.1.1"]}"#.into());
        let (w, _) = s.ws_net_want(WsNetMode::Enforce).await.unwrap();
        assert!(chain_of(&w, "gates").contains(&"ip daddr 1.1.1.1 udp dport 53 accept".to_string()));
    }

    #[tokio::test]
    async fn exceptions_are_saved_only_when_they_could_be_checked() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        let v = s.project_set_network("alpha", vec![ex(" 100.101.102.103 ", Some(5432), " registry ")]).await.unwrap();
        let net = v.net.expect("a workspace project has its network view");
        assert_eq!((net.exceptions.clone(), net.error.clone()), (vec![ex("100.101.102.103", Some(5432), "registry")], None));
        assert!(sim.rules("p_alpha").contains(&"ip daddr 100.101.102.103 tcp dport 5432 accept".to_string()));
        for (list, why) in [
            (vec![ex("10.0.0.0/8", None, "")], "wider than /16"),
            (vec![ex("10.10.10.5", Some(9120), "komodo")], "10.10.10.5 is an address of the host itself"),
            (vec![ex("10.200.9.0/24", None, "")], "overlaps with the platform's network gitea-net"),
        ] {
            let e = format!("{:#}", s.project_set_network("alpha", list).await.unwrap_err());
            assert!(e.starts_with("project network:") && e.contains(why), "{why}: {e}");
        }
        assert_eq!(s.store.get_project("alpha").unwrap().unwrap().spec.net.exceptions, net.exceptions);
        let host: ProjectSpec = serde_yaml_ng::from_str("project: gamma\nnet:\n  exceptions:\n    - to: 100.70.0.1\n").unwrap();
        assert!(format!("{:#}", s.project_apply(host).await.unwrap_err()).contains("is an address of the host itself"));
        // Docker silent and nothing from it in this process: nothing saved, try again later
        let d2 = tempfile::tempdir().unwrap();
        let s2 = crate::tests::test_service(d2.path(), d2.path().join("incus.sock"));
        setup(&s2);
        let e = format!("{:#}", s2.project_set_network("alpha", vec![ex("100.101.102.103", Some(5432), "")]).await.unwrap_err());
        assert!(e.contains("cannot be checked") && e.contains("try again later"), "{e}");
        assert!(s2.store.get_project("alpha").unwrap().unwrap().spec.net.exceptions.is_empty());
        // kept with a project already, an exception does not stop its reconcile; the pass drops one that no longer stands
        let mut alpha = s.store.get_project("alpha").unwrap().unwrap();
        alpha.spec.net.exceptions = vec![ex("10.200.9.0/24", None, "before gitea came")];
        s.store.upsert_project(&alpha).unwrap();
        assert!(!format!("{:#}", s.project_apply(alpha.spec.clone()).await.unwrap_err()).contains("project network"));
        s.ensure_ws_net().await.unwrap();
        assert!(s.ws_net_view().notes.iter().any(|n| n.starts_with("project alpha: the exception 10.200.9.0/24 was not applied")), "{:?}", s.ws_net_view().notes);
    }

    #[tokio::test]
    async fn the_detail_view_shows_the_rules_the_kernel_has() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        let none = s.ws_net_project_detail("alpha").await.unwrap();
        assert_eq!((none["applied"].clone(), none["rules"].clone()), (serde_json::json!(false), serde_json::json!([])));
        s.ensure_ws_net().await.unwrap();
        let detail = s.ws_net_project_detail("alpha").await.unwrap();
        assert_eq!((detail["chain"].clone(), detail["applied"].clone()), (serde_json::json!("p_alpha"), serde_json::json!(true)));
        assert_eq!(serde_json::from_value::<Vec<String>>(detail["rules"].clone()).unwrap(), sim.rules("p_alpha"));
        *sim.nft.lock().unwrap() = None;
        let gone = s.ws_net_project_detail("alpha").await.unwrap();
        assert_eq!((gone["applied"].clone(), gone["rules"].clone()), (serde_json::json!(false), serde_json::json!([])));
    }

    #[tokio::test]
    async fn counts_come_from_the_kernel_whoever_reads_them() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let core = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&core);
        core.ensure_ws_net().await.unwrap();
        sim.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0"));
        sim.packet(from("10.77.3.18", conn("net-alpha", "192.168.1.1", 80, "eth0")));
        let cli = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        cli.wsnet.set_host(sim.clone());
        cli.ws_net_read().await.unwrap();
        let expect = NetCounts { tailnet: 1, private: 1, ..Default::default() };
        assert_eq!(cli.wsnet.counts(Some("alpha")), expect);
        cli.ensure_ws_net().await.unwrap();
        core.ensure_ws_net().await.unwrap();
        assert_eq!((cli.wsnet.counts(Some("alpha")), core.wsnet.counts(Some("alpha"))), (expect, expect), "the same table: nobody puts it again");
    }

    #[tokio::test]
    async fn firewall_off_takes_our_table_away_and_says_so() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        s.ensure_ws_net().await.unwrap();
        s.wsnet.set_firewall_off(true);
        sim.log();
        assert_eq!(s.ensure_ws_net().await.unwrap(), vec![format!("the table inet {TABLE} was taken down")]);
        assert_eq!(sim.log(), ["nft list", &format!("nft -f delete table inet {TABLE}"), "nft list"].map(str::to_string), "our table, and nothing else");
        let v = s.ws_net_view();
        assert_eq!((v.mode.as_str(), v.set_by.as_str(), v.error, v.kernel), ("off", "CLOUDD_FIREWALL", None, None));
        assert!(v.notes.iter().any(|n| n.contains("CLOUDD_FIREWALL=off: the table of the workspace network was taken down")), "{:?}", v.notes);
    }

    #[tokio::test]
    async fn the_first_pass_puts_the_table_before_docker_answers_and_leaves_out_what_it_has_not_checked() {
        let d = tempfile::tempdir().unwrap();
        let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        fake_docker(d.path(), Some(DOCKER_WAIT / 2), None, Some(tx)).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        let mut alpha = s.store.get_project("alpha").unwrap().unwrap();
        alpha.spec.net.exceptions = vec![ex("100.101.102.103", Some(5432), "registry")];
        s.store.upsert_project(&alpha).unwrap();
        let me = s.clone();
        let pass = tokio::spawn(async move { me.ensure_ws_net().await });
        asked.recv().await.expect("the pass asked Docker");
        let t = sim.table().expect("a table before Docker answers");
        assert!(t.rules("p_alpha").contains(&"ct status dnat ct direction original meta l4proto tcp ct original proto-dst 8444 accept".to_string()), "only the Coder port");
        assert!(!t.rules("p_alpha").iter().any(|r| r.contains("100.101.102.103")), "an exception this process has not checked is not applied");
        assert!(!t.has("gates"));
        assert_eq!(sim.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0")), refused(RESET, "alpha:tailnet"), "enforced from the first moment");
        assert_eq!(sim.packet(answer(conn("net-alpha", "10.200.1.2", 51000, "br-edge"))), passed(), "an answer to a flow the edge opened, Docker's subnets not known yet");
        assert_eq!(sim.packet(answer(from("10.77.3.17", conn("net-alpha", "10.77.4.17", 51000, "net-beta")))), refused(RESET, "alpha:private"), "not to a flow opened from another project");
        pass.await.unwrap().unwrap();
        let t = sim.table().unwrap();
        assert!(t.has("gates") && t.rules("p_alpha").iter().any(|r| r.contains("100.101.102.103 tcp dport 5432")), "{:?}", t.rules("p_alpha"));
    }

    #[tokio::test]
    async fn a_restart_while_docker_is_slow_leaves_a_standing_table_as_it_is() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), Some(Duration::from_secs(3600)), None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        // the table an earlier run of the core put, gates and all, in this mode
        sim.apply_now(&transaction(&want(WsNetMode::Enforce), None)).unwrap();
        let before = sim.table();
        let changed = tokio::time::timeout(DOCKER_WAIT * 3, s.ensure_ws_net()).await.expect("bounded").unwrap();
        assert!(changed.is_empty() && sim.table() == before, "not thinned");
        let v = s.ws_net_view();
        assert!(v.notes.iter().any(|n| n == "Docker did not answer: the table in the kernel is left as it is"), "{:?}", v.notes);
        assert_eq!(v.kernel.as_deref(), Some("Docker did not answer — a table is left in the kernel, mode: enforce"), "the status says what the kernel holds");
    }

    #[tokio::test]
    async fn a_change_of_mode_toward_fewer_refusals_does_not_wait_for_docker() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), Some(Duration::from_secs(3600)), None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        sim.apply_now(&transaction(&want(WsNetMode::Enforce), None)).unwrap();
        // the owner turns `report` on and the core restarts while Docker is silent
        let mut r = s.clone();
        r.wsnet = Arc::new(WsNetState::load(&s.store, Some(WsNetMode::Report), false));
        r.wsnet.set_host(sim.clone());
        tokio::time::timeout(DOCKER_WAIT * 3, r.ensure_ws_net()).await.expect("bounded").unwrap();
        let k = parse_kernel(&sim.table().unwrap().json()).unwrap();
        assert_eq!((k.mode(), k.partial()), (Some(WsNetMode::Report), true), "the store-only table of the new mode");
        assert_eq!(sim.packet(conn("net-alpha", "100.90.2.97", 443, "tailscale0")), (V::Pass, vec!["alpha:tailnet".to_string()]), "nothing refused any more");
        assert_eq!(r.ws_net_view().kernel.as_deref(), Some("there is a table in the kernel, mode: report, without what Docker knows (of the published ports only Coder, without the gate rules)"));
        // `off`: deleted, Docker or not
        let mut o = s.clone();
        o.wsnet = Arc::new(WsNetState::load(&s.store, Some(WsNetMode::Off), false));
        o.wsnet.set_host(sim.clone());
        o.ensure_ws_net().await.unwrap();
        assert!(sim.table().is_none());
    }

    #[tokio::test]
    async fn a_full_set_is_said_and_a_listing_that_cannot_be_read_replaces_nothing() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        s.ensure_ws_net().await.unwrap();
        // alpha's counts together reach the size of its set (21845: alpha, beta and `-` share 65535)
        sim.nft.lock().unwrap().as_mut().unwrap().counters.insert("enforce_alpha_tailnet".into(), 21000);
        sim.nft.lock().unwrap().as_mut().unwrap().counters.insert("enforce_alpha_spoof".into(), 900);
        s.ws_net_read().await.unwrap();
        let v = s.ws_net_view();
        assert!(v.notes.contains(&"project alpha: at least 21900: the set is full, the count is not complete".to_string()), "{:?}", v.notes);
        assert!(v.by_project["alpha"].full && s.wsnet.counts(Some("alpha")).full && !s.wsnet.counts(Some("beta")).full);
        // a listing that does not parse: said plainly, and the table is not replaced
        *sim.garbled.lock().unwrap() = true;
        let before = sim.table();
        sim.log();
        assert!(s.ensure_ws_net().await.is_err());
        assert!(!sim.log().iter().any(|l| l.starts_with("nft -f")) && sim.table() == before);
        let v = s.ws_net_view();
        assert!(v.error.as_deref().is_some_and(|e| e.contains("was not read or is not understood") && e.contains("so it was not replaced")), "{:?}", v.error);
        assert_eq!(v.kernel.as_deref(), Some(format!("what the kernel has is unknown: the table inet {TABLE} was not read — so it was not replaced").as_str()));
    }

    #[tokio::test]
    async fn the_status_says_when_the_kernel_has_no_table() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        *sim.refuse.lock().unwrap() = vec![TABLE.to_string()];
        assert!(s.ensure_ws_net().await.is_err());
        let v = s.ws_net_view();
        assert_eq!(v.kernel.as_deref(), Some(format!("there is no table inet {TABLE} in the kernel — there are no rules").as_str()));
        assert!(v.error.as_deref().is_some_and(|e| e.contains("is not in place")));
    }

    #[tokio::test]
    async fn a_new_project_is_judged_by_its_chain_as_soon_as_its_bridge_exists() {
        let d = tempfile::tempdir().unwrap();
        fake_docker(d.path(), None, None, None).await;
        let incus = std::sync::Arc::new(std::sync::Mutex::new(crate::tests::FakeIncus::default()));
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), incus.clone()).await);
        let sim = setup(&s);
        let spec: ProjectSpec = serde_yaml_ng::from_str("project: gamma\n").unwrap();
        // the gate cannot be made with this Docker: the project stops there — its bridge is judged already
        assert!(s.project_apply(spec).await.is_err());
        assert!(incus.lock().unwrap().execs.iter().any(|(n, _)| n == "network"), "the bridge was made");
        assert!(sim.table().is_some_and(|t| t.has("p_gamma")), "{:?}", sim.table().map(|t| t.chains.iter().map(|c| c.0.clone()).collect::<Vec<_>>()));
    }

    #[tokio::test]
    async fn a_pass_waits_for_docker_a_bounded_time_and_never_holds_the_lock_meanwhile() {
        let d = tempfile::tempdir().unwrap();
        let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        fake_docker(d.path(), Some(Duration::from_secs(3600)), None, Some(tx)).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        let me = s.clone();
        let pass = tokio::spawn(async move { let t = Instant::now(); let r = me.ensure_ws_net().await; (r, t.elapsed()) });
        asked.recv().await.expect("the pass asked Docker");
        let t = Instant::now();
        tokio::time::timeout(DOCKER_WAIT * 3, s.remove_ws_net()).await.expect("the roll-back waited for the pass that waits for Docker").unwrap();
        assert!(t.elapsed() < DOCKER_WAIT / 2, "the lock was held across the wait: {:?}", t.elapsed());
        let (r, took) = tokio::time::timeout(DOCKER_WAIT * 5, pass).await.expect("the wait is bounded").unwrap();
        assert_eq!(r.map_err(|e| format!("{e:#}")), Ok(vec![]), "overtaken by the roll-back: it puts nothing back");
        assert!(took >= DOCKER_WAIT && took < DOCKER_WAIT * 2, "{took:?}");
        assert!(sim.table().is_none());
    }

    #[tokio::test]
    async fn an_older_pass_overwrites_neither_the_table_nor_the_facts() {
        let d = tempfile::tempdir().unwrap();
        let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        fake_docker(d.path(), Some(DOCKER_WAIT / 2), Some(NETWORKS_OLD), Some(tx)).await;
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let sim = setup(&s);
        let me = s.clone();
        let older = tokio::spawn(async move { me.ensure_ws_net().await });
        asked.recv().await.expect("the older pass asked Docker");
        s.ensure_ws_net().await.unwrap();
        let newer = sim.table();
        assert!(s.wsnet.facts().unwrap().bridges.iter().any(|b| b.name == "gitea-net"));
        assert_eq!(older.await.unwrap().map_err(|e| format!("{e:#}")), Ok(vec![]));
        assert_eq!(sim.table(), newer);
        assert!(s.wsnet.facts().unwrap().bridges.iter().any(|b| b.name == "gitea-net"), "the facts are the newer pass's");
    }

    // ---- names, the listing, the texts, the mode ----

    #[test]
    fn the_terse_listing_gives_counters_the_version_and_a_fingerprint_of_what_defines_the_table() {
        let json = |packets: u64, handle: u64, rule: &str| format!(r#"{{"nftables": [{{"metainfo": {{"version": "1.1.6", "json_schema_version": 1}}}},
            {{"table": {{"family": "inet", "name": "cloudos_wsnet", "handle": {handle}}}}},
            {{"chain": {{"family": "inet", "table": "cloudos_wsnet", "name": "ws_forward", "handle": 1, "type": "filter", "hook": "forward", "prio": -5, "policy": "accept"}}}},
            {{"counter": {{"family": "inet", "name": "enforce_alpha_tailnet", "table": "cloudos_wsnet", "handle": 3, "packets": {packets}, "bytes": 420}}}},
            {{"set": {{"family": "inet", "name": "s4_alpha", "table": "cloudos_wsnet", "type": ["ipv4_addr", "ipv4_addr", "inet_service"], "handle": 5, "size": 21845, "flags": ["timeout", "dynamic"], "timeout": 3600}}}},
            {{"rule": {{"family": "inet", "table": "cloudos_wsnet", "chain": "ws_forward", "handle": 7, "comment": "cloudos-wsnet:v4:enforce:0011223344556677", "expr": [{{"goto": {{"target": "{rule}"}}}}]}}}}]}}"#);
        let k = parse_kernel(&json(7, 9, "unknown_bridge")).unwrap();
        assert_eq!(k.counters, BTreeMap::from([("enforce_alpha_tailnet".to_string(), 7)]));
        assert_eq!((k.version.as_deref(), k.mode()), (Some("cloudos-wsnet:v4:enforce:0011223344556677"), Some(WsNetMode::Enforce)));
        assert_eq!(parse_kernel(&json(99, 12, "unknown_bridge")).unwrap().fingerprint, k.fingerprint, "counter values and handles are not what defines the table");
        assert_ne!(parse_kernel(&json(7, 9, "p_alpha")).unwrap().fingerprint, k.fingerprint, "a rule is");
        let key = |field: &str| format!(r#"{{"nftables": [{{"rule": {{"family": "inet", "table": "cloudos_wsnet", "chain": "n_alpha_tailnet", "handle": 7, "expr": [{{"set": {{"op": "add", "elem": {{"concat": [{{"payload": {{"protocol": "ip", "field": "saddr"}}}}, {{"payload": {{"protocol": "ip", "field": "{field}"}}}}]}}, "set": "@s4_alpha"}}}}]}}}}]}}"#);
        assert_ne!(parse_kernel(&key("daddr")).unwrap().fingerprint, parse_kernel(&key("saddr")).unwrap().fingerprint, "a hand change of a counting key is seen");
        assert!(parse_kernel("not json").is_err());
    }

    #[test]
    fn ports_names_and_addresses() {
        let app = |name: &str, kind: &str, port: Option<u16>| AppState { name: name.into(), manifest: serde_yaml_ng::from_str::<AppManifest>(&format!("name: {name}\ntype: {kind}\n")).unwrap(), port, komodo_stack_id: None, installed_at: String::new() };
        let apps = [app("gitea", "app", Some(8452)), app("llm-external", "external", Some(8499))];
        let grant = |p: &str, app: &str| Grant { project: p.into(), capability: app.into(), app: app.into(), granted_at: String::new() };
        let previews = [Preview { project: "alpha".into(), port: 3000, edge_port: 8460, created_at: String::new() }];
        assert_eq!(project_ports(8444, "alpha", &[grant("alpha", "gitea"), grant("alpha", "llm-external")], &apps, &previews), vec![8444, 8452, 8460]);
        assert!(has_bridge("abcdefghijk") && !has_bridge("abcdefghijkl"));
        for (name, ok) in [("br-9a9a9a9a9a9a", true), ("docker0", true), ("eth0.100", true), ("my_br", true), ("br\" accept;", false), ("br x", false), ("", false), ("abcdefghijklmnop", false)] { assert_eq!(iface_ok(name), ok, "{name:?}"); }
        for (mode, p, k, name) in [(WsNetMode::Report, "my-app-2", "port", "report_my_app_2_port"), (WsNetMode::Enforce, NOBODY, "spoof", "enforce__none_spoof"), (WsNetMode::Report, crate::panelguard::CANARY, "port", "report__canary_port")] {
            assert_eq!(counter_name(mode, p, k), name);
            assert_eq!(parse_counter(name), Some((mode, p.to_string(), k.to_string())));
        }
        assert_eq!((set_name("my-app", false), set_name(NOBODY, true)), ("s4_my_app".to_string(), "s6__none".to_string()));
        assert_eq!(nets(&["10.200.0.0/16", "10.200.5.0/24", "10.77.3.1", "172.17.0.0/16"]), ["10.77.3.1", "10.200.0.0/16", "172.17.0.0/16"].map(str::to_string));
        let w = want(WsNetMode::Enforce);
        assert!(w.chains.iter().all(|c| !KEYWORDS.contains(&c.name.as_str())));
        assert!(!w.chains.iter().filter(|c| c.name != "ws_forward" && !c.name.starts_with("p_")).any(|c| c.rules.iter().any(|r| r.contains("oifname"))), "no output interface where the input hook reaches");
        assert_eq!(host_port("https://llm.tail1234.ts.net"), Some(("llm.tail1234.ts.net".into(), 443)));
        assert_eq!(host_port("https://[fd7a::1]:443"), None);
        let (t0, a, b) = (1_800_000_000, ip("100.90.2.97"), ip("100.90.2.98"));
        let mut cache = BTreeMap::new();
        assert_eq!(remember(&mut cache, Some(&[a]), t0), vec![a]);
        assert_eq!(remember(&mut cache, None, t0 + 7200), vec![a], "a failed look-up forgets nothing");
        // kept an hour after it was last in an answer, and the time is not written down at every one
        assert_eq!((remember(&mut cache, Some(&[a, b]), t0 + 10), cache[&a]), (vec![a, b], t0));
        assert_eq!((remember(&mut cache, Some(&[b]), t0 + 3599), cache[&b]), (vec![a, b], t0 + 3599));
        assert_eq!(remember(&mut cache, Some(&[b]), t0 + 3600), vec![b]);
        // a clock moved back by a day: an hour from then on, not a day and an hour
        let back = t0 - 86_400;
        assert_eq!(remember(&mut cache, Some(&[a]), back), vec![a, b]);
        assert_eq!(remember(&mut cache, Some(&[a]), back + 3600), vec![a]);
        assert!(local_addrs().iter().all(|a| !a.is_unspecified()));
    }

    #[test]
    fn the_mode_is_set_or_decided_once_per_installation() {
        for (w, m) in [("enforce", Some(WsNetMode::Enforce)), (" Report ", Some(WsNetMode::Report)), ("OFF", Some(WsNetMode::Off)), ("on", None), ("", None)] { assert_eq!(WsNetMode::parse(w), m, "{w:?}"); }
        std::env::set_var("CLOUDD_WS_NET", "enforcce");
        assert_eq!(WsNetMode::from_env(), Some(WsNetMode::Report), "a typo keeps the table and the count");
        std::env::remove_var("CLOUDD_WS_NET");
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        assert_eq!((s.wsnet.mode(), s.wsnet.set_by()), (WsNetMode::Enforce, "install"));
        s.store.delete_kv(KV_DEFAULT).unwrap();
        let s3 = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        assert_eq!((s3.wsnet.mode(), s3.wsnet.set_by()), (WsNetMode::Off, "install"));
        assert_eq!((install_default(true), install_default(false)), (WsNetMode::Enforce, WsNetMode::Off));
    }

    #[test]
    fn the_texts_say_an_existing_installation_starts_off() {
        let flat = |v: &serde_json::Value| v.as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        let schema = serde_json::to_value(<WsNetView as utoipa::PartialSchema>::schema()).unwrap();
        let set_by = flat(&schema["properties"]["set_by"]["description"]);
        assert!(set_by.contains("`off` when it already had one") && !set_by.contains("`report` when"), "{set_by}");
        let counts = flat(&serde_json::to_value(<NetCounts as utoipa::PartialSchema>::schema()).unwrap()["description"]);
        assert!(counts.contains("up to the bound of the project's own set (the table's 65535 shared out evenly among the projects)"), "{counts}");
        let env = include_str!("../../bootstrap/cloudd.env.example");
        assert!(env.contains("off on one that had a database") && !env.contains("report on one that had"));
    }

    /// The transactions a stand-like host would get, for loading inside a throwaway network namespace on the real host:
    /// `CLOUDD_WSNET_DRYRUN=<dir>` writes them there.
    #[test]
    fn the_dry_run_transactions_for_the_real_host() {
        let names = ["alpha", "beta", "lantern", "northwind", "harbor", "scratch", "gamma", "delta", "omega", "sigma"];
        let (mut gates, mut projects, mut prov) = (Vec::new(), Vec::new(), Providers::new());
        for (i, n) in names.iter().enumerate() {
            let k = i as u8 + 3;
            gates.push((n.to_string(), "br-e9e9e9e9e9e9".to_string(), ip(&format!("10.200.5.{}", 10 + k))));
            gates.push((n.to_string(), "br-9a9a9a9a9a9a".to_string(), ip(&format!("10.200.9.{}", 10 + k))));
            if i % 2 == 0 { gates.push((n.to_string(), "br-5b5b5b5b5b5b".to_string(), ip(&format!("10.200.10.{}", 10 + k)))); }
            if i % 3 != 2 { prov.insert(n.to_string(), vec![(ip("100.90.2.97"), 443)]); }
            let exceptions = if i == 0 { vec![ex("192.168.1.50", Some(445), "nas")] } else { vec![] };
            projects.push(ProjectNet { name: n.to_string(), subnet: format!("10.77.{k}.0/24"), gateway: ip(&format!("10.77.{k}.1")), ports: tcp(&[8444, 8450 + i as u16, 8470 + i as u16]), exceptions });
        }
        gates.sort();
        let net = |name: &str, iface: &str, subnet: &str| DockerNet { name: name.into(), iface: iface.into(), subnets: vec![subnet.into()] };
        let f = NetFacts {
            docker: true,
            bridges: vec![net("bridge", "docker0", "172.17.0.0/16"), net(EGRESS_NET, "br-e9e9e9e9e9e9", "10.200.5.0/24"), net("coder-net", "br-c0c0c0c0c0c0", "10.200.1.0/24"), net("gitea-net", "br-9a9a9a9a9a9a", "10.200.9.0/24"), net("minio-net", "br-5b5b5b5b5b5b", "10.200.10.0/24")],
            egress: Some("br-e9e9e9e9e9e9".into()),
            gates,
            // alpha's gate has an IPv6 address on minio's network
            gates6: vec![("alpha".into(), "br-5b5b5b5b5b5b".into(), "fd00:10::d".parse().unwrap())],
            published: (8444..8480).map(|p| (p, BTreeSet::from(["tcp"]))).collect(),
            ts_routes: vec!["203.0.113.0/24".into()],
            host_addrs: vec![ip("10.10.10.5"), ip("100.70.0.1")],
            ..Default::default()
        };
        let dir = std::env::var("CLOUDD_WSNET_DRYRUN").ok();
        let write = |name: &str, text: &str| if let Some(d) = &dir { std::fs::write(std::path::Path::new(d).join(name), text).unwrap(); };
        for mode in [WsNetMode::Report, WsNetMode::Enforce] {
            let w = render(mode, &projects, &f, &prov, "10.77");
            let first = transaction(&w, None);
            let sim = Sim::host();
            sim.apply_now(&first).unwrap_or_else(|e| panic!("{e:#}"));
            assert_eq!(names.iter().filter(|n| sim.table().unwrap().has(&format!("p_{n}"))).count(), 10);
            assert_eq!(first.contains("reject with tcp reset"), mode == WsNetMode::Enforce);
            assert_eq!(sim.packet(from("10.77.7.17", conn("net-harbor", "100.90.2.97", 443, "tailscale0"))).1, vec!["harbor:tailnet".to_string()]);
            // the next pass with one project fewer: the old table deleted and the new one defined, together, its counters
            // starting from the old ones'
            let held = parse_kernel(&sim.table().unwrap().json()).unwrap();
            let next = transaction(&render(mode, &projects[1..], &f, &prov, "10.77"), Some(&held));
            assert!(next.contains(&format!("\tcounter {}_harbor_tailnet {{ packets 1 bytes 60 }}\n", mode.as_str())), "the counts are carried");
            sim.apply_now(&next).unwrap_or_else(|e| panic!("{e:#}"));
            assert!(!sim.table().unwrap().has("p_alpha"));
            assert_eq!(sim.counter(&format!("{}_harbor_tailnet", mode.as_str())), Some(1));
            write(&format!("wsnet-{}.nft", mode.as_str()), &first);
            write(&format!("wsnet-{}-update.nft", mode.as_str()), &next);
        }
        // a table of another version (the report one) replaced by the enforce one
        let sim = kernel(&render(WsNetMode::Report, &projects, &f, &prov, "10.77"));
        sim.packet(from("10.77.7.17", conn("net-harbor", "100.90.2.97", 443, "tailscale0")));
        let replace = transaction(&render(WsNetMode::Enforce, &projects, &f, &prov, "10.77"), Some(&parse_kernel(&sim.table().unwrap().json()).unwrap()));
        sim.apply_now(&replace).unwrap();
        assert!(sim.table().unwrap().counters.iter().all(|(c, n)| c.starts_with("enforce_") && *n == 0), "a change of mode starts the counts again");
        write("wsnet-replace-report-by-enforce.nft", &replace);
    }
}
