//! `cloudd` — the Cloud OS core: the API/Desktop server and the CLI on top of one
//! service layer.

#[macro_use]
extern crate cloudos_i18n_macros;
mod accounts;
mod agentd;
mod agents_svc;
mod agents;
mod alerts;
mod api;
mod caddy;
mod coder;
mod config;
mod docker;
mod dockerview;
mod dockerview_svc;
mod edgeca;
mod enginemove;
mod exposure;
mod failover;
mod feeds;
mod files;
mod gate;
mod gateaddr;
mod gateauth;
mod hosts;
mod i18n;
mod hostaccess;
mod hostaccess_svc;
mod importer;
mod incus;
mod komodo;
mod limits;
mod llm;
mod login;
mod login_api;
mod model;
mod monitor;
mod panelguard;
mod perimeter;
mod pressure;
mod appdata;
mod backup;
mod budgets;
mod service;
mod setup;
mod signins;
mod sockwatch;
mod store;
mod updates;
mod webauthn;
mod wsnet;
mod wstrial;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod login_tests;
#[cfg(test)]
mod login_gate_tests;
#[cfg(test)]
mod webauthn_tests;

use anyhow::Result;
use clap::{Parser, Subcommand};
use comfy_table::{presets::UTF8_FULL_CONDENSED, Table};
use model::*;
use service::Service;

#[derive(Parser)]
#[command(name = "cloudd", version, about = "Cloud OS core: projects · workspaces · apps · grants")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the API and Desktop server
    /// (systemd)
    Serve {
        /// At start apply every project.yaml from the repository and reload the edge
        #[arg(long)]
        reconcile: bool,
    },
    /// Health of the core components
    Status,
    /// What is open on the host: the installer's panel, holders of the Docker socket, published ports, secrets in the
    /// environment of platform containers, the legacy Docker proxy
    Exposure,
    /// Projects
    Project {
        #[command(subcommand)]
        cmd: ProjectCmd,
    },
    /// Project workspace (via Coder)
    Workspace {
        #[command(subcommand)]
        cmd: WsCmd,
    },
    /// Apps from the Store (via the App
    /// Runtime)
    App {
        #[command(subcommand)]
        cmd: AppCmd,
    },
    /// Grant a capability to a project (a route on
    /// the gate)
    Grant { project: String, capability: String },
    /// Revoke a capability
    Revoke { project: String, capability: String },
    /// Apply every project.yaml and the edge
    /// configuration
    Reconcile,
    /// Recreate an old edge container so that it reaches the core through unix sockets (about ten seconds without
    /// HTTPS)
    EdgeMigrate,
    /// Put the perimeter rules of the host firewall in place now (the core also does it every minute), show what that
    /// established and try the control panel once from the panel guard's network
    Firewall,
    /// One TCP connect for the panel guard's probe, run inside its namespace: prints connected | refused | unreachable |
    /// timeout | error <text>
    #[command(hide = true)]
    ProbeTcp { addr: String, port: u16, timeout_ms: u64 },
    /// Make the panel guard's network and run one probe pass, without the store or Docker (the lab; refused outside a user
    /// namespace of its own)
    #[command(hide = true)]
    PanelProbe {
        /// The project base (`10.77`)
        #[arg(long)]
        base: String,
        /// A control port to try (repeat for more)
        #[arg(long = "port", required = true)]
        ports: Vec<u16>,
        /// A host name whose own IPv4 addresses are tried as well
        #[arg(long)]
        host: Option<String>,
        /// Make a plain Linux bridge for the probe's network instead of asking Incus (the lab has no Incus)
        #[arg(long)]
        plain_bridge: bool,
    },
    /// Print the perimeter's chains and jumps as `iptables` commands for an empty firewall (the lab applies them)
    #[command(hide = true)]
    FirewallRules {
        /// The "Agents" port (the other control port is 443)
        #[arg(long, default_value_t = 8445)]
        agents_port: u16,
        /// A Docker bridge to jump from (repeat for more)
        #[arg(long = "bridge")]
        bridges: Vec<String>,
    },
    /// The workspace network rules: what may leave a project's bridge and a gate's way out
    WsNet {
        #[command(subcommand)]
        cmd: Option<WsNetCmd>,
    },
    /// The control panel's login: status, a code for a new device, on / off, revoke a device, a session for scripts
    Login {
        #[command(subcommand)]
        cmd: Option<LoginCmd>,
    },
    /// The panel login's lab: the auth API over a store in `--dir`, with the RP id `localhost`, on 127.0.0.1 (a free port,
    /// printed) — for a check of the login page in a real browser
    #[command(hide = true)]
    LoginLab {
        #[arg(long)]
        dir: std::path::PathBuf,
    },
    /// Event feed
    Events,
    /// Store catalog: import from upstream
    /// catalogs
    Store {
        #[command(subcommand)]
        cmd: StoreCmd,
    },
}

#[derive(Subcommand)]
enum StoreCmd {
    /// Import catalogs into store/ (hand-written manifests with origin: manual are left
    /// alone)
    Import {
        /// Source: runtipi | coolify | umbrel | all
        #[arg(default_value = "all")]
        source: String,
        /// Only these apps (comma-separated)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Store directory (default CLOUDD_REPO_DIR/store)
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
enum ProjectCmd {
    List,
    Show { name: String },
    /// Create a project: write project.yaml and apply
    Create {
        name: String,
        #[arg(long, default_value = "incus-nesting")]
        runtime: String,
        #[arg(long, default_value_t = 2)]
        cpu: u32,
        #[arg(long, default_value_t = 4)]
        memory: u32,
        #[arg(long, default_value_t = 50)]
        home: u32,
        #[arg(long = "cap")]
        capabilities: Vec<String>,
        /// Project note: what it is and what for
        #[arg(long)]
        description: Option<String>,
    },
    /// Apply an existing projects/<name>/project.yaml
    Apply { name: String },
    Delete { name: String },
}

#[derive(Subcommand)]
enum WsNetCmd {
    /// The mode that holds, since when, and until when in a trial; the counters per project (different (source, address,
    /// port) triples tried, each at most once an hour) and the nftables table as the core writes it (`--mode` — as another
    /// mode would)
    Show {
        #[arg(long)]
        mode: Option<String>,
    },
    /// Put the table of the mode in force (nftables `inet cloudos_wsnet`) in place now (a running core also does it every 15 s)
    Apply,
    /// Delete the table now — the roll-back step. A running core in report or enforce puts it back within 15 s: end the trial
    /// (`back`), or change CLOUDD_WS_NET and restart it as well
    Remove,
    /// Try the mode that refuses: the running core takes it at once and goes back by itself when the time is up — also after
    /// a restart — unless `keep` is said before
    Enforce {
        /// For how long: 15m, 2h, 1h30m (1 minute to 24 hours)
        #[arg(long = "for", value_name = "TIME")]
        time: String,
    },
    /// Try the mode that only counts, for a time
    Report {
        /// For how long: 15m, 2h, 1h30m (1 minute to 24 hours)
        #[arg(long = "for", value_name = "TIME")]
        time: String,
    },
    /// Try it without any rules, for a time
    Off {
        /// For how long: 15m, 2h, 1h30m (1 minute to 24 hours)
        #[arg(long = "for", value_name = "TIME")]
        time: String,
    },
    /// Keep the mode that is tried now: it is written into the file of the environment (CLOUDD_WS_NET; a copy of the file
    /// stays beside it) and the trial is over
    Keep,
    /// End the trial now: the mode of before
    Back,
}

#[derive(Subcommand)]
enum LoginCmd {
    /// The mode and where it is set, passkeys, the devices, the active code
    Status,
    /// A one-time code for a new device (10 minutes, one device) and the one address to type it at. By default the device
    /// creates its own passkey with it; --without-key: a code for a device that cannot (typed only on that address)
    AddDevice {
        /// A code for a device without a passkey (the page's "Sign in with a code, without a passkey")
        #[arg(long)]
        without_key: bool,
    },
    /// Turn the login on (enforce); refused while no device is enrolled
    On,
    /// Turn the login off: the panel opens to whoever reaches it, as before the login
    Off,
    /// Disable a device: its key is deleted and its sessions end
    Revoke {
        /// The device's id or name
        target: Option<String>,
        /// Every device
        #[arg(long)]
        all: bool,
    },
    /// A session for a script: a device of kind automation whose session ends after --ttl (at most 24h); prints only the
    /// cookie value
    Session {
        #[arg(long)]
        name: String,
        /// 30m, 2h, 1h30m, 90s
        #[arg(long)]
        ttl: String,
    },
}

#[derive(Subcommand)]
enum WsCmd {
    Start { project: String },
    Stop { project: String },
}

#[derive(Subcommand)]
enum AppCmd {
    /// Store catalog and installed apps
    List,
    Install {
        name: String,
        /// Accept what the app asks from the host and is not accepted yet (printed), then install
        #[arg(long)]
        accept_host_access: bool,
    },
    /// What the app asks from the host beyond an ordinary container and what is accepted
    HostAccess {
        name: String,
        /// Accept everything it asks now (replaces what was accepted)
        #[arg(long)]
        accept_all: bool,
    },
    /// What an app that reads Docker may see through its view of the core: own | apps | all
    DockerAccess { name: String, scope: String },
    Remove {
        name: String,
        /// Together with the data in tank/apps, secrets and overrides
        #[arg(long)]
        purge: bool,
    },
    Logs {
        name: String,
        #[arg(long, default_value_t = 100)]
        tail: u32,
    },
    /// Link an app to another: the provider network, <PROVIDER>_URL and the keys from its
    /// hooks
    Link { consumer: String, provider: String },
    Unlink { consumer: String, provider: String },
    /// Shared app network (name <app>.apps): on | off
    Shared { name: String, state: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    // Logging goes to stderr: the CLI's stdout belongs to data (JSON/tables), otherwise `cloudd … | jq` breaks and kills the
    // process with SIGPIPE.
    use std::io::IsTerminal;
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .event_format(i18n::English(tracing_subscriber::fmt::format().with_ansi(std::io::stderr().is_terminal())))
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "cloudd=info,tower_http=info".into()))
        .init();
    let cli = Cli::parse();
    // a catalog import needs no runtimes and no DB — only the store
    // directory
    if let Cmd::Store { cmd: StoreCmd::Import { source, only, dir } } = &cli.cmd {
        let dir = dir.clone().unwrap_or_else(|| std::path::PathBuf::from(std::env::var("CLOUDD_REPO_DIR").unwrap_or_else(|_| "/var/lib/cloudos/repo".into())).join("store"));
        for r in importer::import(source, &dir, only).await? {
            println!("{}", t!("[{}] imported: {} · hand-written, skipped: {} · skipped: {}", r.source, r.imported.len(), r.skipped_manual.len(), r.skipped.len()));
            for (id, why) in &r.skipped {
                println!("  - {id}: {why}");
            }
        }
        return Ok(());
    }
    // the panel guard's probe: no configuration, no store — the first runs inside the probe's namespace, the second in the lab
    if let Cmd::ProbeTcp { addr, port, timeout_ms } = &cli.cmd {
        println!("{}", panelguard::probe_tcp(addr, *port, *timeout_ms).word());
        return Ok(());
    }
    if let Cmd::PanelProbe { base, ports, host, plain_bridge } = &cli.cmd {
        // the lab's entry: on a server it would make a bridge of the probe's name the core then meets
        if !panelguard::in_user_namespace() { anyhow::bail!(said!("cloudd panel-probe is for the lab only: run it under unshare -rmn")) }
        let exe = format!("/proc/{}/exe", std::process::id());
        let plan = panelguard::Plan { base, ports, edge_host: host.as_deref(), detect: &[], exe: &exe, plain_bridge: *plain_bridge };
        for l in panelguard::probe(&panelguard::RealProbeHost, &plan).await.lines() { println!("{l}"); }
        return Ok(());
    }
    // the panel login's lab: no configuration, a store of its own in --dir
    if let Cmd::LoginLab { dir } = &cli.cmd { return login_api::lab(dir).await; }
    if let Cmd::FirewallRules { agents_port, bridges } = &cli.cmd {
        for c in perimeter::firewall_commands(&[443, *agents_port], bridges) { println!("iptables {}", c.join(" ")); }
        return Ok(());
    }
    // (looked at before the settings are read: the file of the service, which names the language of its installation, is put into the environment then)
    let named = std::env::var_os("AGENTVERSE_LANG").is_some();
    let svc = match config::Config::load().and_then(Service::new) {
        Ok(svc) => svc,
        // the way back must not depend on what may be broken: without the store our table is still known by its name. (Where the
        // mode of before refuses, `back` to no table at all would be the wrong way.)
        Err(e) if matches!(&cli.cmd, Cmd::WsNet { cmd: Some(c) } if matches!(c, WsNetCmd::Remove) || matches!(c, WsNetCmd::Back) && config::WsNetMode::from_env() != Some(config::WsNetMode::Enforce)) => {
            let changed = wsnet::take_away(&wsnet::RealHost).await?;
            println!("{}", if changed.is_empty() { t!("there is no table of the workspace network").to_string() } else { changed.join("\n") });
            println!("{}", t!("nothing more was done — the core's settings or storage cannot be read: {e:#}"));
            return Ok(())
        }
        Err(e) => return Err(e),
    };

    // (a command in a terminal: AGENTVERSE_LANG, else the language the owner uses on the pages, else the terminal's)
    if !matches!(&cli.cmd, Cmd::Serve { .. }) && !named { i18n::start(&svc); }
    match cli.cmd {
        Cmd::Serve { reconcile } => serve(svc, reconcile).await,
        Cmd::Status => {
            let s = svc.status().await?;
            let mut t = table(vec![t!("component"), t!("status"), t!("details")]);
            for c in s.components {
                t.add_row(vec![c.name, c.status, c.detail.unwrap_or_default().chars().take(80).collect()]);
            }
            println!("Cloud OS cloudd {} · edge https://{} · Coder {}\n{t}", s.version, s.edge_host, s.coder_url);
            Ok(())
        }
        Cmd::Exposure => {
            let r = svc.exposure_report().await?;
            let n = exposure::counts(&r.findings);
            println!("{}", t!("checked {} · danger: {} · attention: {}", r.checked_at, n.danger, n.warn));
            if r.findings.is_empty() { println!("{}", t!("nothing open was found")); return Ok(()) }
            let mut t = table(vec![t!("level"), t!("what"), t!("where"), t!("details"), t!("what it means")]);
            t.set_content_arrangement(comfy_table::ContentArrangement::Dynamic);
            for f in r.findings {
                let level = match f.level { exposure::Level::Danger => t!("danger"), exposure::Level::Warn => t!("attention"), exposure::Level::Info => t!("for your information") };
                t.add_row(vec![level.to_string(), serde_json::to_value(f.code)?.as_str().unwrap_or_default().to_string(), f.subject, f.detail.unwrap_or_default(), f.text]);
            }
            println!("{t}");
            Ok(())
        }
        Cmd::Project { cmd } => match cmd {
            ProjectCmd::List => {
                let mut t = table(vec![t!("project"), "runtime", "workspace", t!("agent"), "gate", "grants", t!("missing")]);
                for p in svc.projects().await? {
                    t.add_row(vec![
                        p.name,
                        p.spec.workspace.runtime.as_param().into(),
                        p.workspace.as_ref().map(|w| w.status.clone()).unwrap_or("—".into()),
                        p.workspace.as_ref().and_then(|w| w.agent_status.clone()).unwrap_or("—".into()),
                        p.gate.status,
                        p.grants.iter().map(|g| format!("{}→{}", g.capability, g.app)).collect::<Vec<_>>().join(", "),
                        p.missing_capabilities.join(", "),
                    ]);
                }
                println!("{t}");
                Ok(())
            }
            ProjectCmd::Show { name } => print_json(&svc.project(&name).await?),
            ProjectCmd::Create { name, runtime, cpu, memory, home, capabilities, description } => {
                let runtime = serde_yaml_ng::from_str::<Runtime>(&runtime).map_err(|_| anyhow::anyhow!("runtime: incus | incus-nesting | incus-vm"))?;
                let spec = ProjectSpec { schema: 1, project: name, workspace: WorkspaceSpec { runtime, cpu, memory, home, image: None }, agents: vec!["claude-code".into(), "codex".into()], capabilities, description, hidden: false, net: Default::default() };
                print_json(&svc.project_apply(spec).await?)
            }
            ProjectCmd::Apply { name } => {
                let spec = svc.project_spec_from_repo(&name)?.ok_or_else(|| anyhow::anyhow!(said!("there is no projects/{name}/project.yaml")))?;
                print_json(&svc.project_apply(spec).await?)
            }
            ProjectCmd::Delete { name } => {
                svc.project_delete(&name).await?;
                println!("{}", t!("project {name} deleted"));
                Ok(())
            }
        },
        Cmd::Workspace { cmd } => match cmd {
            WsCmd::Start { project } => print_json(&svc.workspace_transition(&project, "start").await?),
            WsCmd::Stop { project } => print_json(&svc.workspace_transition(&project, "stop").await?),
        },
        Cmd::App { cmd } => match cmd {
            AppCmd::List => {
                let mut t = table(vec![t!("app"), "provides", "route", t!("installed"), t!("state"), "url", t!("granted to")]);
                for a in svc.apps().await? {
                    t.add_row(vec![
                        a.name,
                        a.manifest.provides.join(", "),
                        format!("{:?}", a.manifest.route.mode).to_lowercase(),
                        if a.installed { t!("yes").into() } else { "—".into() },
                        a.state.unwrap_or("—".into()),
                        a.url.unwrap_or("—".into()),
                        a.granted_to.join(", "),
                    ]);
                }
                println!("{t}");
                Ok(())
            }
            AppCmd::Install { name, accept_host_access } => {
                // stdout carries the JSON; what was accepted goes to stderr
                if accept_host_access { for i in svc.host_access_accept_missing(&name)? { eprintln!("{}", t!("allowed: {}", hostaccess::summary(std::slice::from_ref(&i)))); } }
                print_json(&svc.app_install(&name).await?)
            }
            AppCmd::HostAccess { name, accept_all } => {
                if accept_all { for i in svc.host_access_accept_all(&name)? { eprintln!("{}", t!("allowed: {}", hostaccess::summary(std::slice::from_ref(&i)))); } }
                let v = svc.app(&name).await?;
                let mut t = table(vec![t!("level"), t!("code"), t!("service"), t!("detail"), t!("permission")]);
                for i in &v.host_access {
                    let ok = if i.level == hostaccess::Level::Info { t!("not needed") } else if v.host_access_accepted.contains(&i.key) { t!("yes") } else { t!("NO") };
                    t.add_row(vec![format!("{:?}", i.level).to_lowercase(), i.code.clone(), i.service.clone(), i.detail.clone().unwrap_or_default(), ok.into()]);
                }
                if v.host_access.is_empty() { println!("{}", t!("{name}: asks for no host access beyond that of an ordinary container")); } else { println!("{t}"); }
                if v.host_access_legacy { println!("{}", t!("allowed by the core at the migration: the app was installed before the access check — confirm it: cloudd app host-access {name} --accept-all")); }
                if v.catalog_broken { println!("{}", t!("the catalog entry cannot be read: shown by the manifest saved at the installation; installing, redeploying and updating come after the catalog is corrected")); }
                Ok(())
            }
            AppCmd::DockerAccess { name, scope } => {
                let Some(scope) = dockerview_svc::Scope::parse(&scope) else { anyhow::bail!(said!("Docker access: own | apps | all")) };
                let v = svc.app_set_docker_access(&name, scope).await?;
                match v.docker_access {
                    Some(d) if d.mode == dockerview_svc::Mode::Read => {
                        println!("{}", t!("{name}: through the core it sees {}; the running core will apply this within 30 seconds", scope.words()));
                        println!("{}", t!("Docker address for the app: {}", d.endpoint.unwrap_or_default()));
                        if d.legacy_proxy { println!("{}", t!("the app still works through the old shared proxy: reinstall it to switch to access through the core")); }
                    }
                    Some(_) => println!("{}", t!("{name}: the setting is saved, but the app has the full Docker socket — the setting does not limit it")),
                    None => println!("{}", t!("{name}: the app does not use Docker — the setting is saved for later")),
                }
                Ok(())
            }
            AppCmd::Remove { name, purge } => {
                svc.app_remove(&name, purge).await?;
                println!("{}", t!("app {name} removed{}", if purge { t!(" completely") } else { t!(" (its data and passwords are kept)") }));
                Ok(())
            }
            AppCmd::Logs { name, tail } => {
                print!("{}", svc.app_logs(&name, tail).await?);
                Ok(())
            }
            AppCmd::Link { consumer, provider } => print_json(&svc.app_link(&consumer, &provider).await?),
            AppCmd::Unlink { consumer, provider } => print_json(&svc.app_unlink(&consumer, &provider).await?),
            AppCmd::Shared { name, state } => print_json(&svc.app_set_shared(&name, matches!(state.as_str(), "on" | "true" | "1")).await?),
        },
        Cmd::Grant { project, capability } => print_json(&svc.grant(&project, &capability, None).await?),
        Cmd::Revoke { project, capability } => print_json(&svc.revoke(&project, &capability).await?),
        Cmd::Reconcile => {
            svc.reconcile_all().await?;
            println!("{}", t!("reconcile is done"));
            Ok(())
        }
        Cmd::EdgeMigrate => {
            println!("{}", svc.edge_migrate().await?);
            Ok(())
        }
        Cmd::Firewall => {
            let r = svc.ensure_firewall().await;
            if let Ok(changed) = &r { if !changed.is_empty() { println!("{}", changed.join("\n")); } }
            if let Some((state, _)) = svc.perimeter.firewall() { println!("{}", state.text()); }
            if svc.cfg.panel_guard == config::PanelGuard::Off {
                println!("{}", t!("the panel guard is off (CLOUDD_PANEL_GUARD=off): there is no check from the network of a workspace"));
            } else {
                println!("{}", t!("panel guard ({}): the check from the network of a workspace, {}", svc.cfg.panel_guard.as_str(), panelguard::NETNS));
                let p = svc.panel_probe().await;
                for l in p.lines() { println!("{l}"); }
                if svc.cfg.panel_guard == config::PanelGuard::Enforce {
                    match svc.panel_decision_for(&p.verdict) {
                        None => println!("{}", t!("with this, the core opens the control panel (the running core checks once a minute)")),
                        Some(c) => println!("{}", t!("with this, the core keeps the control panel closed: {}.\n{}", c.reason, panelguard::advice_all(&c.causes))),
                    }
                }
            }
            r.map(|_| ())
        }
        Cmd::WsNet { cmd } => match cmd.unwrap_or(WsNetCmd::Show { mode: None }) {
            WsNetCmd::Show { mode } => {
                let mode = match mode.as_deref() { Some(m) => config::WsNetMode::parse(m).ok_or_else(|| anyhow::anyhow!("--mode: enforce | report | off"))?, None => svc.wsnet.effective() };
                for l in wstrial::show_lines(&svc.wsnet, wstrial::Held::stored(&svc.store).as_ref()) { println!("{l}"); }
                for l in svc.gates_say()? { println!("{l}"); }
                println!("{}", t!("the rules of the mode {} are shown", mode.as_str()));
                if let Err(e) = svc.ws_net_read().await { println!("{}", t!("# the counters of the rules were not read: {e:#}")); }
                println!("{}", t!("the counters of the mode {} are distinct triples (source, address, port), each at most once an hour, within the project's share of {} triples at a time; not packets; when the table is replaced the count goes on, but the sets of triples begin empty (a triple may be counted once more), and a change of the mode begins it anew; “at least N: the set is full” — the count is not complete; “-” — a bridge or an address in the egress network that the core does not know", svc.wsnet.effective().as_str(), wsnet::SET_TOTAL));
                let mut t = table(vec![t!("project"), t!("address spoofing"), "tailnet", t!("private networks"), t!("foreign ports"), t!("gate egress")]);
                let mut names: Vec<String> = svc.store.list_projects()?.into_iter().map(|p| p.name).collect();
                names.push(wsnet::NOBODY.into());
                for n in names {
                    let c = svc.wsnet.counts(Some(&n));
                    t.add_row(vec![n, c.spoof.to_string(), c.tailnet.to_string(), c.private.to_string(), c.port.to_string(), c.gate.to_string()]);
                }
                println!("{t}");
                let (want, notes) = svc.ws_net_want(mode).await?;
                for n in notes { println!("# {n}"); }
                print!("{}", wsnet::table_text(&want));
                Ok(())
            }
            WsNetCmd::Apply => {
                let changed = svc.ensure_ws_net().await?;
                println!("{}", if changed.is_empty() { t!("the table is in place (mode {})", svc.wsnet.effective().as_str()) } else { changed.join("\n") });
                Ok(())
            }
            WsNetCmd::Remove => {
                let changed = svc.remove_ws_net().await?;
                println!("{}", if changed.is_empty() { t!("there is no table of the workspace network").to_string() } else { changed.join("\n") });
                let mode = svc.wsnet.effective();
                if mode != config::WsNetMode::Off {
                    let how = if svc.wsnet.trial_view().is_some() { t!("end the trial: sudo cloudd ws-net back") } else { t!("change CLOUDD_WS_NET and restart it") };
                    println!("{}", t!("the running core, in the mode {}, will bring them back within 15 s — {how}", mode.as_str()));
                }
                Ok(())
            }
            WsNetCmd::Enforce { time } => ws_net_try(&svc, config::WsNetMode::Enforce, &time).await,
            WsNetCmd::Report { time } => ws_net_try(&svc, config::WsNetMode::Report, &time).await,
            WsNetCmd::Off { time } => ws_net_try(&svc, config::WsNetMode::Off, &time).await,
            WsNetCmd::Keep => {
                let (t, copy) = wstrial::keep(&svc).await?;
                println!("{}", t!("the mode {} is kept: written to {} (CLOUDD_WS_NET), the trial is over", t.mode.as_str(), svc.cfg.env_file.display()));
                println!("{}", t!("the file as it was: {}", copy.display()));
                Ok(())
            }
            WsNetCmd::Back => {
                let (t, follows) = wstrial::back(&svc).await?;
                println!("{}", t!("the trial of the mode {} is over: {} is in force", t.mode.as_str(), t.before.as_str()));
                if !follows { println!("{}", t!("the running core did not respond — this command put the table in place. Check: systemctl status cloudd")); }
                Ok(())
            }
        },
        Cmd::Login { cmd } => {
            let op = match cmd.unwrap_or(LoginCmd::Status) {
                LoginCmd::Status => login_api::CliOp::Status,
                LoginCmd::AddDevice { without_key } => login_api::CliOp::AddDevice { without_key },
                LoginCmd::On => login_api::CliOp::On,
                LoginCmd::Off => login_api::CliOp::Off,
                LoginCmd::Revoke { target, all } => {
                    if all == target.is_some() { anyhow::bail!(said!("give the id or the name of a device — or --all")) }
                    login_api::CliOp::Revoke { target, all }
                }
                LoginCmd::Session { name, ttl } => {
                    let ttl_secs = login_api::parse_ttl(&ttl).ok_or_else(|| anyhow::anyhow!(said!("--ttl: for example 30m, 2h, 1h30m")))?;
                    login_api::CliOp::Session { name, ttl_secs }
                }
            };
            login_api::cli(&svc, op).await
        }
        Cmd::Store { .. } | Cmd::ProbeTcp { .. } | Cmd::PanelProbe { .. } | Cmd::FirewallRules { .. } | Cmd::LoginLab { .. } => unreachable!(),
        Cmd::Events => {
            for e in svc.store.recent_events(50)?.into_iter().rev() {
                println!("{} {:8} {:16} {}", e.at, e.kind, e.subject, e.message);
            }
            Ok(())
        }
    }
}

async fn serve(svc: Service, reconcile: bool) -> Result<()> {
    i18n::start(&svc);
    // once: apps installed before the host-access gate keep what their deployed stacks have — before anything can deploy;
    // the installer not answering leaves it for the next start
    match svc.host_access_migrate().await { Ok(0) => {} Ok(n) => tracing::info!("host access: accepted by the core for installed apps: {n}"), Err(e) => tracing::warn!("host access: the migration was not done: {e:#}") }
    // this process serves the Docker views of the apps that read Docker: opened now and kept in line
    svc.start_docker_views();
    svc.start_monitor();
    svc.start_edge_watch();
    svc.start_gate_watch();
    svc.start_pressure_watch();
    svc.start_backup_scheduler();
    svc.start_update_checker();
    svc.start_agents_poller();
    svc.start_signins_watch();
    svc.start_hosts_prober();
    svc.start_perimeter_watch();
    svc.start_docker_sock_watch();
    svc.start_alerts_watch();
    let set = std::env::var("CLOUDD_WS_NET").unwrap_or_default();
    if !set.is_empty() && config::WsNetMode::parse(&set).is_none() { tracing::warn!("CLOUDD_WS_NET={set:?}: expected enforce, report or off — report is in force"); }
    tracing::info!("workspace network: {} (set by: {})", svc.wsnet.mode().as_str(), svc.wsnet.set_by());
    svc.wsnet.set_core();
    svc.wsnet.guard_comes();
    tokio::spawn(stop_in_a_trial(svc.clone()));
    svc.start_ws_net_watch();
    // the first look at the edge container: installs the "Agents" unit for it and says whether the docker bridge is needed
    { let s = svc.clone(); tokio::spawn(async move { s.perimeter_sync().await; }); }
    if reconcile {
        let s = svc.clone();
        tokio::spawn(async move {
            if let Err(e) = s.reconcile_all().await {
                tracing::error!("reconcile at the start: {e:#}");
            }
        });
    }
    let app = api::router(svc.clone());
    let set = std::env::var("CLOUDD_LOOPBACK_KEY").unwrap_or_default();
    if !set.is_empty() && config::LoopbackKey::parse(&set).is_none() { tracing::warn!("CLOUDD_LOOPBACK_KEY={set:?}: expected enforce, report or off — report is in force"); }
    tracing::info!("install key on the loopback addresses: {}", svc.cfg.loopback_key.as_str());
    let set = std::env::var("CLOUDD_PANEL_GUARD").unwrap_or_default();
    if !set.trim().is_empty() && config::PanelGuard::parse(&set).is_none() { tracing::warn!("CLOUDD_PANEL_GUARD={set:?}: expected enforce, report or off — report is in force"); }
    tracing::info!("control panel guard: {}", svc.cfg.panel_guard.as_str());
    let set = std::env::var("CLOUDD_PANEL_LOGIN").unwrap_or_default();
    if !set.trim().is_empty() && config::PanelLogin::parse(&set).is_none() { tracing::warn!("CLOUDD_PANEL_LOGIN={set:?}: expected enforce, report or off — the value is not taken into account, the mode of the storage is in force"); }
    tracing::info!("control panel sign-in: {} (set by: {})", svc.login.mode().as_str(), svc.login.set_by());
    let mut handles = Vec::new();
    for addr in &svc.cfg.listen {
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("not listening on {addr}: {e}");
                continue;
            }
        };
        tracing::info!("cloudd listens on http://{addr}");
        // the routes for the services of this host go only where nothing but this host can come from, and there every
        // request shows the install key
        let app = api::tcp_router(svc.clone(), app.clone(), listener.local_addr().ok());
        handles.push(tokio::spawn(async move { axum::serve(listener, app).await }));
    }
    if handles.is_empty() {
        anyhow::bail!(said!("could not take any address of CLOUDD_LISTEN"));
    }
    // the edge comes through a unix socket in the directory shared with its container: nothing in the docker networks
    // can reach the core this way
    match bind_unix(&svc.cfg.cloudd_sock()) {
        Ok(listener) => {
            tracing::info!("cloudd listens on the socket {}", svc.cfg.cloudd_sock().display());
            let app = app.clone();
            handles.push(tokio::spawn(async move { axum::serve(listener, app).await }));
        }
        Err(e) => tracing::warn!("not listening on the socket {}: {e:#}", svc.cfg.cloudd_sock().display()),
    }
    // …and the docker bridge only while an edge container without that directory is running
    if !svc.cfg.listen.contains(&svc.cfg.edge_bridge_listen) {
        tokio::spawn(bridge_listener(svc.perimeter.bridge.subscribe(), svc.cfg.edge_bridge_listen.clone(), api::bridge_router(&svc, app.clone())));
    }
    for h in handles {
        h.await??;
    }
    Ok(())
}

/// `cloudd ws-net <mode> --for <time>`.
async fn ws_net_try(svc: &Service, mode: config::WsNetMode, time: &str) -> Result<()> {
    let secs = login_api::parse_ttl(time).ok_or_else(|| anyhow::anyhow!(said!("--for: for example 15m, 2h, 1h30m")))?;
    let (t, held) = wstrial::begin(svc, mode, secs).await?;
    println!("{}", t!("the mode {} is in force — a trial until {} ({}), then {} comes back by itself", mode.as_str(), wstrial::at(t.until), wstrial::span(secs), t.before.as_str()));
    match held.error { Some(e) => println!("{}", t!("but the table of this mode is not in place (the core tries every 15 s): {e}")), None => println!("{}", t!("the table is in place in the kernel")) }
    println!("{}", t!("to keep it for good: sudo cloudd ws-net keep · to go back now: sudo cloudd ws-net back · to look at it: sudo cloudd ws-net show"));
    Ok(())
}

/// A stop (`systemctl stop`, a restart) in the middle of a trial of the workspace network's mode puts the mode of before in
/// place first (`wstrial.rs`). The signals are taken over only once a trial runs: without one a stop is what it always was.
async fn stop_in_a_trial(svc: Service) {
    use tokio::signal::unix::{signal, SignalKind};
    svc.wsnet.trial_comes().await;
    let signals = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()));
    // only now the table of the trial goes in
    svc.wsnet.guard_stands();
    let (Ok(mut term), Ok(mut int)) = signals else {
        tracing::warn!("workspace network: the stop signal is not caught — stopping the core in the middle of a trial will leave its table");
        return;
    };
    tokio::select! { _ = term.recv() => {} _ = int.recv() => {} }
    svc.ws_net_stop().await;
    std::process::exit(0);
}

/// A unix listener at `path`. The directory is only ever created, never removed or recreated: the edge container holds a
/// bind mount of it, and a recreated directory would leave the container with the old empty one. The socket file of the
/// previous process is replaced.
fn bind_unix(path: &std::path::Path) -> Result<tokio::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

/// The core's listener on the docker bridge for an old edge container: bound while `want` says so, closed when the
/// container is replaced by one with the socket directory.
async fn bridge_listener(mut want: tokio::sync::watch::Receiver<bool>, addr: String, app: axum::Router) {
    let mut stop: Option<tokio::sync::oneshot::Sender<()>> = None;
    loop {
        let on = *want.borrow_and_update();
        if on && stop.is_none() {
            match tokio::net::TcpListener::bind(&addr).await {
                Ok(listener) => {
                    tracing::warn!("cloudd listens on the Docker bridge http://{addr}: the edge container was made without the socket directory");
                    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                    let app = app.clone();
                    tokio::spawn(async move { let _ = axum::serve(listener, app).with_graceful_shutdown(async { let _ = rx.await; }).await; });
                    stop = Some(tx);
                }
                Err(e) => tracing::warn!("cannot listen on the Docker bridge {addr}: {e}"),
            }
        } else if !on {
            if let Some(tx) = stop.take() { let _ = tx.send(()); tracing::info!("cloudd no longer listens on the Docker bridge {addr}"); }
        }
        // a failed bind (the bridge is not up yet) is retried
        let retry = on && stop.is_none();
        tokio::select! {
            r = want.changed() => { if r.is_err() { break } }
            _ = tokio::time::sleep(std::time::Duration::from_secs(15)), if retry => {}
        }
    }
}

fn table(header: Vec<&str>) -> Table {
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED).set_header(header);
    t
}
fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}
