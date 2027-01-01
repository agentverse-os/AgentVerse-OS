//! cloudos-agentd — the AgentVerse OS adapter inside a workspace. The only client is cloudd on the host: it
//! comes over the project network with a token it placed into the container itself. Terminal protocol (v1):
//! over WebSocket, binary frames are input/output bytes, text frames are JSON control (`hello`, `resize`,
//! `ping`/`pong`, `exit`).
#[macro_use]
extern crate cloudos_i18n_macros;
mod acp;
mod agy;
mod botaccount;
mod botasked;
mod botconv;
mod botcopies;
mod botinbox;
mod botitems;
mod botlimit;
mod botmem;
mod botpause;
mod botprogress;
mod botrequests;
mod botroom;
mod botscreen;
mod bots;
mod botsleep;
mod botspend;
mod botwaits;
mod browser;
mod codex;
mod dsh;
mod enginemove;
mod enginerecord;
mod engines;
mod fork;
mod fs;
mod hub;
mod i18n;
mod import;
mod journal;
mod llm;
mod mcp;
mod mcpbridge;
#[cfg(test)]
mod mcptest;
mod perms;
mod pty;
mod quietproxy;
mod retell;
mod session;
mod transfer;
mod voicecall;

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header::AUTHORIZATION, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use clap::Parser;
use pty::{PtyOpts, PtySession};
use session::{CreateOpts, Manager, Session};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

pub const PROTOCOL: u32 = 1;

#[derive(Parser)]
#[command(name = "cloudos-agentd", version, about = "AgentVerse OS: the workspace adapter — PTY daemon, agents' chats, files")]
struct Args {
    /// Address to listen on: the project network cloudd comes from
    #[arg(long, env = "AGENTD_LISTEN", default_value = "0.0.0.0:7200")]
    listen: String,
    /// File with the token placed by cloudd
    #[arg(long, env = "AGENTD_TOKEN_FILE", default_value = "/etc/cloudos/agentd.token")]
    token_file: PathBuf,
    /// Token given explicitly (for development)
    #[arg(long, env = "AGENTD_TOKEN")]
    token: Option<String>,
    /// Work without a token — only for debugging on
    /// loopback
    #[arg(long)]
    insecure: bool,
    /// Data directory (session journals); ~/.cloudos/agentd by default
    #[arg(long, env = "AGENTD_DATA")]
    data: Option<PathBuf>,
    /// Gate env file (addresses and keys of the project grants): rendered by the core — in a workspace through Incus, on an
    /// owner's server through `PUT /v1/fs/file`
    #[arg(long, env = "AGENTD_ENV_FILE", default_value = "/etc/cloudos/env.sh")]
    env_file: PathBuf,
    /// Do not serve: read the session journals under this directory and report the second copies a start would drop from
    /// them (events read back from the provider journal after agentd went away with a process running). Changes nothing.
    #[arg(long, value_name = "SESSIONS_DIR")]
    journal_check: Option<PathBuf>,
    /// Do not serve: write the manifest and the lockfile of the pinned DeepSeek Harness release into this directory (dsh.rs
    /// `write_lock`). The engine's install command runs `npm ci` over them: what is installed is what was read.
    #[arg(long = "dsh-lock", value_name = "DIR")]
    dsh_lock: Option<PathBuf>,
    /// Do not serve: be the `bot` MCP server of a bot's chat (bots.rs) — newline-delimited JSON-RPC on stdin and stdout,
    /// tool calls passed to the running agentd over its bot socket. Claude Code starts it from the chat's --mcp-config,
    /// which gives the socket and the secret in the environment (AGENTD_BOT_SOCKET, AGENTD_BOT_SECRET).
    #[arg(long)]
    bot_mcp: bool,
    /// Do not serve: be the stdio bridge of a branded MCP server (mcpbridge.rs) — an engine starts this from its MCP list;
    /// the lines go to the running agentd over its bridges' socket and on to the Agents service
    #[arg(long = "mcp-bridge", value_name = "NAME")]
    mcp_bridge: Option<String>,
    /// The bridges' socket of the running agentd (the layout writes it into the command)
    #[arg(long = "mcp-socket", value_name = "PATH")]
    mcp_socket: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Do not serve: call a tool of the bot whose conversation runs this (bots.rs `cli_main`) — `bot <tool> [--name value …
    /// | --json '<object>']`, `bot help [tool]`. The tools are those of the `bot` MCP server; the socket and the secret come
    /// in the environment of a bot's conversation on an engine other than Claude Code (AGENTD_BOT_SOCKET, AGENTD_BOT_SECRET).
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Bot {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

struct AppState {
    ptys: RwLock<HashMap<String, Arc<PtySession>>>,
    sessions: Arc<Manager>,
    token: Option<String>,
    started: Instant,
    /// Engine catalog with the detection result (engines.rs), cached for a
    /// minute
    engines_cache: std::sync::Mutex<Option<(Instant, std::time::SystemTime, engines::Found)>>,
    /// One version poll at a time: parallel requests wait for the running one instead of spawning their own `--version`
    /// (each one is a 100 MB node)
    engines_flight: tokio::sync::Mutex<()>,
    /// Agent browser (browser.rs): this workspace's headless Chromium process
    browser: browser::Browser,
    /// Branded MCP servers (mcpbridge.rs): the live bridges and the Agents service's relay
    mcp_bridges: Arc<mcpbridge::Hub>,
}

impl AppState {
    fn pty(&self, id: &str) -> Option<Arc<PtySession>> {
        self.ptys.read().unwrap().get(id).cloned()
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    // the bot's MCP server: stdout is its protocol, so the log is not even set up
    if args.bot_mcp { return bots::mcp_main().await; }
    // a bot's tools as a command: stdout is the tool's answer, so no log either; the exit code says how it went
    if let Some(Command::Bot { args: rest }) = &args.command { std::process::exit(bots::cli_main(rest).await); }
    // the bridge of a branded MCP server: stdout is its protocol too
    if let Some(name) = args.mcp_bridge.clone() { return mcpbridge::bridge_main(name, args.mcp_socket.clone()).await; }
    tracing_subscriber::fmt().event_format(i18n::English(tracing_subscriber::fmt::format())).with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    if let Some(dir) = &args.journal_check { return session::journal_check(dir); }
    if let Some(dir) = &args.dsh_lock { return dsh::write_lock(dir); }
    let token = match args.token.clone().or_else(|| std::fs::read_to_string(&args.token_file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())) {
        Some(t) => Some(t),
        None if args.insecure => {
            tracing::warn!("there is no token, --insecure: anyone who reaches {} controls the terminals", args.listen);
            None
        }
        None => anyhow::bail!("no token: put it into {} or set --token / AGENTD_TOKEN (or --insecure for debugging)", args.token_file.display()),
    };
    codex::set_env_file(args.env_file.clone());
    // the counter of the bots' items starts at the start of the process (botitems.rs `version`), and so does the counter of
    // the host's inbox (botinbox.rs), and of the bots' requests to the host (botrequests.rs)
    botitems::version();
    botinbox::version();
    botrequests::version();
    let data = args.data.clone().unwrap_or_else(|| PathBuf::from(home()).join(".cloudos/agentd"));
    i18n::start(&data);
    let sessions = Arc::new(Manager::open(data.join("sessions")).with_context(|| format!("data directory {}", data.display()))?);
    let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions, token, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
    // workspace bots (bots.rs): the workers' events to their bots, and the socket the bots' MCP servers call — open before
    // the conversations are resumed below, so a bot chat brought back gets its tools. A conversation the owner holds in
    // the terminal is never started from here
    let bot_ctx = {
        // what the bots start by themselves waits for their settings until the service has written them or said they are
        // fresh, two minutes at most: a pause put while the workspace was stopped holds from the first second (botpause.rs)
        botpause::starting(&PathBuf::from(home()), session::now_ms());
        let st = state.clone();
        let tui: bots::TuiCheck = Arc::new(move |id: &str| tui_of(&st, id).is_some());
        bots::start_events(state.sessions.clone(), tui.clone());
        let ctx = bots::Ctx { mgr: state.sessions.clone(), home: PathBuf::from(home()), tui_open: tui };
        if let Err(e) = bots::listen(data.join("bot.sock"), ctx.clone()).await { tracing::warn!("the channel of the bots is not open: {e:#} — the bots' chats are left without their tools"); }
        // a line in each bot's diary: the adapter has started (botmem.rs)
        bots::on_daemon_start(&ctx.home);
        // the owner's answers given just before the adapter went and not in a queue yet: into the queues now — the clock
        // starts the conversations they wait in (botitems.rs `owed_at_start`)
        let owed = botitems::owed_at_start(&ctx.mgr, &ctx.home);
        if owed > 0 { tracing::info!("the owner's answers that had not reached the bots' chats before the stop: {owed} — put in the queue"); }
        // the bridges of branded MCP servers: open before conversations are resumed, so their engines find it
        if let Err(e) = mcpbridge::listen(data.join("mcp-bridge.sock"), state.mcp_bridges.clone()).await { tracing::warn!("the MCP bridges are not open: {e:#} — the servers “as AgentVerse OS” are unavailable"); }
        ctx
    };
    // agent browser (browser.rs): enabled — the `browser` MCP server is in the workspace list; after a restart we start Chromium ourselves so sessions with
    // MCP do not wait
    { let st2 = state.clone(); tokio::spawn(async move { if mcp::servers().iter().any(|m| m.name == browser::MCP_NAME) { if let Err(e) = browser::start(&st2.browser).await { tracing::warn!("autostart of the agent's browser: {e:#}"); } } }); }
    // which pi is here: whether it takes MCP servers is said of a chat on it before the first one starts (mcp.rs `Pi`)
    tokio::spawn(async { tokio::time::sleep(std::time::Duration::from_secs(3)).await; mcp::look_at_pi().await; });
    // conversations alive before the stop come back by themselves; a little after start so the API already answers. Then
    // the adapter's clock (bots.rs `clock`): the bots' conversations whose queue came back from the disk and that nothing
    // brought back, and the processes of the ones at rest
    { let st = state.clone(); let tui = bot_ctx.tui_open.clone(); tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(2)).await; let n = st.sessions.resume_live().await; if n > 0 { tracing::info!("automatic resuming is done: {n}"); } bots::clock(st.sessions.clone(), tui).await; }); }
    let api = Router::new()
        .route("/v1/events", get(events_ws))
        .route("/v1/ptys", get(pty_list).post(pty_create))
        .route("/v1/ptys/{id}", get(pty_info).delete(pty_kill))
        .route("/v1/ptys/{id}/resize", axum::routing::post(pty_resize))
        .route("/v1/ptys/{id}/input", axum::routing::post(pty_input))
        .route("/v1/ptys/{id}/text", get(pty_text))
        .route("/v1/ptys/{id}/ws", get(pty_attach))
        .route("/v1/sessions", get(session_list).post(session_create))
        .route("/v1/sessions/{id}", get(session_info).delete(session_delete))
        .route("/v1/sessions/{id}/events", get(session_events))
        .route("/v1/sessions/{id}/events/{seq}", get(session_event))
        .route("/v1/sessions/{id}/download", get(session_download))
        .route("/v1/search", get(search))
        .route("/v1/mcp", get(mcp_get).post(mcp_set))
        .route("/v1/mcp/health", get(mcp_health))
        // the Agents service's end of the branded servers' bridges (mcpbridge.rs): a WebSocket it opens through the core
        .route("/v1/mcp/relay", get(mcp_relay))
        // agent browser (browser.rs): status, enable/disable, Chromium install, screencast and input
        .route("/v1/browser", get(browser_status))
        .route("/v1/browser/enable", axum::routing::post(browser_enable))
        .route("/v1/browser/disable", axum::routing::post(browser_disable))
        .route("/v1/browser/install", axum::routing::post(browser_install))
        .route("/v1/browser/ws", get(browser_ws))
        .route("/v1/sessions/{id}/ws", get(session_attach))
        .route("/v1/sessions/{id}/call", get(session_call))
        .route("/v1/sessions/{id}/prompt", axum::routing::post(session_prompt))
        .route("/v1/sessions/{id}/permission", axum::routing::post(session_permission))
        .route("/v1/sessions/{id}/interrupt", axum::routing::post(session_interrupt))
        .route("/v1/sessions/{id}/mode", axum::routing::post(session_mode))
        .route("/v1/sessions/{id}/model", axum::routing::post(session_model))
        // another engine for the chat, in place (enginemove.rs): the owner's choice, and the choice taken back
        .route("/v1/sessions/{id}/engine", axum::routing::post(session_engine).delete(session_engine_drop))
        .route("/v1/sessions/{id}/label", axum::routing::post(session_label))
        .route("/v1/sessions/{id}/allow_retry", axum::routing::post(session_allow_retry))
        .route("/v1/sessions/{id}/limit_hit", axum::routing::post(session_limit_hit))
        .route("/v1/sessions/{id}/note", axum::routing::post(session_note))
        .route("/v1/sessions/{id}/tui", axum::routing::post(session_tui).delete(session_tui_stop))
        .route("/v1/sessions/{id}/effort", axum::routing::post(session_effort))
        .route("/v1/sessions/{id}/thinking", axum::routing::post(session_thinking))
        .route("/v1/sessions/{id}/tier", axum::routing::post(session_tier))
        .route("/v1/sessions/{id}/cache", axum::routing::post(session_cache))
        .route("/v1/sessions/{id}/control", axum::routing::post(session_control))
        .route("/v1/sessions/{id}/export", get(session_export))
        .route("/v1/sessions/{id}/tasks/{task}/stop", axum::routing::post(session_task_stop))
        .route("/v1/sessions/{id}/fork", axum::routing::post(session_fork))
        .route("/v1/sessions/{id}/edit", axum::routing::post(session_edit))
        .route("/v1/sessions/{id}/queue", axum::routing::post(session_queue))
        .route("/v1/sessions/{id}/queue/{qid}", axum::routing::delete(session_unqueue))
        .route("/v1/sessions/{id}/queue/{qid}/now", axum::routing::post(session_queue_now))
        .route("/v1/sessions/{id}/queue/resume", axum::routing::post(session_queue_resume))
        .route("/v1/sessions/{id}/queue/clear", axum::routing::post(session_queue_clear))
        .route("/v1/permissions", get(perms::get).put(perms::put))
        .route("/v1/sessions/import", axum::routing::post(session_import).layer(axum::extract::DefaultBodyLimit::max(transfer::MAX_ARCHIVE + 1024)))
        .route("/v1/update", axum::routing::post(self_update).layer(axum::extract::DefaultBodyLimit::max(256 * 1024 * 1024)))
        .route("/v1/shutdown", axum::routing::post(shutdown))
        .route("/v1/fs/find", get(fs::find))
        .route("/v1/usage", get(usage_since))
        .route("/v1/fs", get(fs::list).delete(fs::remove))
        .route("/v1/fs/file", get(fs::read).put(fs::write))
        .route("/v1/fs/mkdir", axum::routing::post(fs::mkdir))
        .route("/v1/fs/rename", axum::routing::post(fs::rename))
        .route("/v1/git/status", get(fs::git_status))
        .route("/v1/git/diff", get(fs::git_diff))
        .route("/v1/git/log", get(fs::git_log))
        .route("/v1/git/branches", get(fs::git_branches))
        .route("/v1/git/worktrees", get(fs::git_worktrees))
        .route("/v1/git/init", axum::routing::post(fs::git_init))
        .route("/v1/git/remote", axum::routing::post(fs::git_remote))
        .route("/v1/git/stage", axum::routing::post(fs::git_stage))
        .route("/v1/git/unstage", axum::routing::post(fs::git_unstage))
        .route("/v1/git/discard", axum::routing::post(fs::git_discard))
        .route("/v1/git/commit", axum::routing::post(fs::git_commit))
        .route("/v1/git/checkout", axum::routing::post(fs::git_checkout))
        .route("/v1/git/fetch", axum::routing::post(fs::git_fetch))
        .route("/v1/git/pull", axum::routing::post(fs::git_pull))
        .route("/v1/git/push", axum::routing::post(fs::git_push))
        .route("/v1/git/worktrees/add", axum::routing::post(fs::git_worktree_add))
        .route("/v1/git/worktrees/remove", axum::routing::post(fs::git_worktree_remove))
        .route("/v1/git/worktrees/merge", axum::routing::post(fs::git_worktree_merge))
        .route("/v1/git/suggest", axum::routing::post(fs::git_suggest))
        .route("/v1/llm/quick", axum::routing::post(llm::quick))
        .route("/v1/engines", get(engines_list))
        .route("/v1/engines/{id}/install", axum::routing::post(engine_install))
        // a bot's memory and what it reads (botmem.rs): texts, history, diary, proposals, the panel's context
        .merge(botmem::router(bot_ctx.clone()))
        // a bot's items (botitems.rs): the list the host keeps a copy of, one item with its events, the owner's close
        .merge(botitems::router(bot_ctx.clone()))
        // the host's inbox (botinbox.rs): the owner's message delivered under the host's number, and what became of the
        // numbers
        .merge(botinbox::router(bot_ctx.clone()))
        // the owner's look at a bot's copies and at where its workers stand (botcopies.rs, botprogress.rs)
        .merge(botcopies::router(bot_ctx.clone()))
        .merge(botprogress::router(bot_ctx.clone()))
        // what the bots ask of the host, and the host's outcomes (botrequests.rs)
        .merge(botrequests::router(bot_ctx.clone()))
        // a bot's "Stop everything" and the owner's end of a wait (botpause.rs)
        .merge(botpause::router(bot_ctx))
        .layer(axum::extract::DefaultBodyLimit::max(fs::MAX_FILE + 1024))
        .layer(middleware::from_fn(i18n::speak))
        .layer(middleware::from_fn_with_state(state.clone(), auth));
    let app = Router::new().route("/health", get(health)).merge(api).with_state(state);
    let listener = tokio::net::TcpListener::bind(&args.listen).await.with_context(|| format!("bind {}", args.listen))?;
    tracing::info!("cloudos-agentd {} listens on {} (protocol {PROTOCOL})", env!("CARGO_PKG_VERSION"), args.listen);
    axum::serve(listener, app).await?;
    Ok(())
}

/// Bearer token in the header or `?token=` (a browser WebSocket sets no headers; cloudd sets the header).
async fn auth(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(expected) = st.token.as_deref() else { return next.run(req).await };
    let header = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::to_owned);
    let query = req.uri().query().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("token="))).map(str::to_owned);
    if [header, query].into_iter().flatten().any(|t| t.len() == expected.len() && t.bytes().zip(expected.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, t!("an agentd token is needed")).into_response()
    }
}

/// `/health` answers without a token (the installer waits for it, the core probes it), but the facts about the machine
///  are added only when the request carries the token: on a server the port is reachable from the whole tailnet.
async fn health(State(st): State<Arc<AppState>>, headers: axum::http::HeaderMap) -> Json<serde_json::Value> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok().and_then(|s| s.lines().next().and_then(|l| l.rsplit(':').next().map(str::to_owned)));
    let ptys = st.ptys.read().unwrap();
    let authed = match &st.token { None => true, Some(t) => headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(|v| v.trim() == t).unwrap_or(false) };
    let mut v = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL, "uptime_s": st.started.elapsed().as_secs(),
        "ptys": ptys.len(), "ptys_alive": ptys.values().filter(|p| p.exit_code().is_none()).count(),
        "sessions": st.sessions.list().len(), "sessions_alive": st.sessions.list().iter().filter(|s| s.alive).count(),
        "auth": st.token.is_some(), "build": exe_fingerprint(),
        // what this adapter can do that one before it could not, for a service that asks before it relies on it: a bot
        // with several conversations (bots.rs `Settings::threads` — an adapter without it takes every conversation but
        // the common chat for a former chat, with no tools)
        "bot_threads": bots::BOT_THREADS,
        // … and the items of a bot (botitems.rs): 1 — their store, tools and routes. A route the adapter has not said it
        // has is not called
        "bot_items": botitems::BOT_ITEMS,
        // … and the host's inbox (botinbox.rs): 1 — the owner's message delivered under the host's number, and its state
        "bot_inbox": botinbox::BOT_INBOX,
        // … and the owner's pause (botpause.rs): 1 — `paused` of the settings held, "Stop everything", the owner's end of a
        // wait; 2 — and after the start the bots' own moves wait for their settings, which the service says are fresh (`POST
        // /v1/bots/fresh`)
        "bot_pause": botpause::BOT_PAUSE,
        // … and the core's spending stop (botspend.rs): 1 — `host_limit` of the settings holds what the bots start by themselves
        "bot_host_limit": botspend::BOT_HOST_LIMIT,
        // … and the owner's new sign-in of a bot for its open conversations (botaccount.rs): 1 — `create {resume, reassign,
        // spawn: false}` writes it into the record without a start, at once at rest, after the turn in one
        "bot_account": botaccount::BOT_ACCOUNT,
        // … and the owner's light way to where the workers stand (botprogress.rs): 1 — `progress_v` in the snapshot frame and
        // `GET /v1/bots/progress`; and the owner's look at the copies (botcopies.rs): 1 — `GET /v1/bots/{id}/copies`
        "bot_progress": botprogress::BOT_PROGRESS,
        "bot_copies": botcopies::BOT_COPIES,
        // … and the bots' outbox (botrequests.rs): 1 — `requests_v` in the snapshot frame, `GET /v1/bots/requests` and `POST
        // /v1/bots/{id}/requests/{n}/outcome`
        "bot_requests": botrequests::BOT_REQUESTS,
        // … and the runs of the bots' jobs (botinbox.rs): 1 — the inbox takes a record of kind `job`, an event
        "bot_jobs": botinbox::BOT_JOBS,
        // … and the first turn of a conversation the bot opened (botinbox.rs `opened_text`): 1 — a record of kind `opened`
        "bot_opened": botinbox::BOT_OPENED,
        // … and the bots' places in rooms (botroom.rs): 1 — a conversation of `origin: "room"`, a record of kind `room`, where its answer stands
        "bot_rooms": botroom::BOT_ROOMS,
        // … and how the turn of a number of the inbox ended (botinbox.rs): 1 — `turn`, `turn_at`, `text` beside `taken`
        "bot_inbox_ends": botinbox::BOT_INBOX_ENDS,
        // … and the report with files of a bot (botrequests.rs `send_report`): 1 — the tool
        "bot_reports": botrequests::BOT_REPORTS,
        // … and the feed of subagents: 1 — the `task` events and the list's tasks say what the CLI says of them, a result of a
        // call its `result_meta`; the tail of a file (`GET /v1/fs/file?tail=`); a queued message handed into a running turn of
        // Claude Code (`POST /v1/sessions/{id}/queue/{qid}/now`, `steer_read`); the owner's stop holds the queue
        // (`queue_paused`, `POST …/queue/resume`, `POST …/queue/clear`)
        "task_meta": session::TASK_META,
        "fs_tail": fs::FS_TAIL,
        "steer": session::STEER,
        "queue_pause": session::QUEUE_PAUSE,
        // … and the count of the answers of a chat that outlives this process: 1 — `answers` of a record
        "answers": session::ANSWERS,
        // … and a chat that changes its engine in place (enginemove.rs): 1 — `POST` and `DELETE …/engine`, `engine_next` and `engine_left` of the
        // record. A chat's `caps` say it too
        "engine_switch": enginemove::ENGINE_SWITCH,
        // … and the installation's list of MCP servers (mcp.rs): 2 — a server's `off`, a save's `keep`, `unreadable` of a
        // damaged registry. The Agents service posts its list only to an adapter that says 2
        "mcp_list": mcp::MCP_LIST,
        // … and the conversations by voice (voicecall.rs): 1 — `GET /v1/sessions/{id}/call`, `voice_call` of a record
        "voice_call": voicecall::VOICE_CALL,
        // … and with the bots and the chats that go by the gate (voicecall/live.rs): 1
        "voice_live": voicecall::VOICE_LIVE,
    });
    if authed {
        v["user"] = serde_json::json!(std::env::var("USER").ok()); v["cgroup"] = serde_json::json!(cgroup);
        v["home"] = serde_json::json!(home()); v["arch"] = serde_json::json!(std::env::consts::ARCH); v["os"] = serde_json::json!(os_release());
        v["hostname"] = serde_json::json!(std::fs::read_to_string("/etc/hostname").ok().map(|h| h.trim().to_string()));
        v["env_file"] = serde_json::json!(codex::env_file().to_string_lossy()); v["exe"] = serde_json::json!(std::env::current_exe().ok().map(|p| p.to_string_lossy().to_string()));
    }
    Json(v)
}

/// Fingerprint of the running binary (FNV-1a over the file, computed once): the core compares it with the fingerprint of
/// the agentd embedded in it to tell whether a server is behind. Not a security hash.
fn exe_fingerprint() -> &'static str {
    static FP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FP.get_or_init(|| std::env::current_exe().ok().and_then(|p| std::fs::read(p).ok()).map(|b| fnv1a(&b)).unwrap_or_default())
}
pub fn fnv1a(b: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for x in b { h ^= *x as u64; h = h.wrapping_mul(0x100000001b3); }
    format!("{h:016x}")
}

/// Stop on the core's request (the server is switched off in "Servers"): the reply goes out, then the process exits with
/// code 75 — the server unit carries `RestartPreventExitStatus=75`, so systemd leaves it stopped until the owner starts it
/// again (or runs the install command anew). Terminals and live agent processes die with it; the journals stay.
async fn shutdown(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let ptys = st.ptys.read().unwrap().values().filter(|p| p.exit_code().is_none()).count();
    tracing::warn!("stopping at the core's request (the server is disconnected) — exiting with code 75; live terminals: {ptys}");
    tokio::spawn(async { tokio::time::sleep(std::time::Duration::from_millis(300)).await; std::process::exit(75); });
    Json(serde_json::json!({ "ok": true, "exit": 75, "ptys_killed": ptys }))
}

/// `PRETTY_NAME` of /etc/os-release (e.g. "Ubuntu 24.04.3 LTS").
fn os_release() -> Option<String> {
    std::fs::read_to_string("/etc/os-release").ok()?.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
}

/// Self-update: the body is the new binary; it is written next to the running one and renamed over it, then the
/// process exits after the reply — systemd (`Restart=always`) starts the new version. Terminals and live agent
/// processes die with the process, like at any agentd restart; the journals stay.
async fn self_update(State(st): State<Arc<AppState>>, body: axum::body::Bytes) -> Result<Json<serde_json::Value>, ApiError> {
    if body.len() < 1024 * 1024 || !body.starts_with(b"\x7fELF") { return Err(ApiError::BadRequest(said!("the body must be a cloudos-agentd binary (ELF)").into())); }
    let exe = std::env::current_exe().map_err(|e| ApiError::Internal(anyhow::anyhow!("current_exe: {e}")))?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, &body).map_err(|e| ApiError::Internal(anyhow::anyhow!(said!("writing {}: {e}", tmp.display()))))?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    std::fs::rename(&tmp, &exe).map_err(|e| ApiError::Internal(anyhow::anyhow!(said!("replacing {}: {e}", exe.display()))))?;
    let ptys = st.ptys.read().unwrap().values().filter(|p| p.exit_code().is_none()).count();
    tracing::warn!("agentd is updated ({} bytes) — exiting for a restart; live terminals: {ptys}", body.len());
    tokio::spawn(async { tokio::time::sleep(std::time::Duration::from_millis(300)).await; std::process::exit(0); });
    Ok(Json(serde_json::json!({ "ok": true, "bytes": body.len(), "exe": exe.to_string_lossy(), "ptys_killed": ptys })))
}

#[derive(Deserialize)]
struct CreateBody {
    /// Shell of the session card: the PTY belongs to the session and goes
    /// away with it
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    cmd: Vec<String>,
    cwd: Option<String>,
    #[serde(default = "d_cols")]
    cols: u16,
    #[serde(default = "d_rows")]
    rows: u16,
    title: Option<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    /// The engine whose TUI is being started (the "+" menu): prepare its configuration before start as
    /// before a session
    engine: Option<String>,
}
fn d_cols() -> u16 { 120 }
fn d_rows() -> u16 { 36 }

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

/// Without a command — a login shell: it reads `/etc/profile.d/cloudos-env.sh`, and the agents get the gate
/// and the account.
async fn pty_create(State(st): State<Arc<AppState>>, Json(b): Json<CreateBody>) -> Result<Json<pty::PtyInfo>, ApiError> {
    let mut cmd = if b.cmd.is_empty() { vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into()), "-l".into()] } else { b.cmd };
    let title = b.title.clone().unwrap_or_else(|| cmd.join(" "));
    let cwd = b.cwd.unwrap_or_else(home);
    let mut env = b.env;
    // TUI of an ACP engine from the "+" menu (no agentd session): the same preparation as before a session — otherwise
    // pi starts with its own model without a key (401), and Antigravity without the gate
    if let Some(engine) = b.engine.as_deref().and_then(engines::get).filter(|e| e.protocol == "acp" || e.protocol == "agy").or_else(|| engines::in_cmd(&cmd)) {
        let base = std::fs::read_to_string(codex::env_file()).map(|t| codex::parse_env_sh(&t)).unwrap_or_default();
        if engine.id == "pi" { acp::pi_ensure_gate(&base).await; mcp::ensure_for_session("pi", base.get("PI_CODING_AGENT_DIR").map(String::as_str)).await; }
        // Oh My Pi: the gate provider and the model as a flag (without it omp takes its own default google/…,
        // which we do not have)
        if engine.id == "omp" {
            if let Some(d) = acp::omp_ensure_gate(&base).await {
                if let Some(last) = cmd.last_mut() { if last.trim() == "exec omp" || last.trim() == "omp" { last.push_str(&format!(" --model {d}")); } }
            }
        }
        // Antigravity through the gate: Gemini API key mode in agy's settings.json, the gate address in the
        // environment, and the TUI from the "+" menu starts on the best gate Gemini (gemini-api://…) — agy's built-in
        // catalog sends the gate names it does not have
        // a terminal with agy starts with the workspace's rules: agy's settings under this home may still hold the rules of the
        // conversation that last ran there headless — a schedule agent's allow list among them (agy.rs `sync_workspace_rules`)
        if engine.id == "antigravity" { agy::sync_workspace_rules(&env.get("HOME").cloned().unwrap_or_else(home), &cwd); }
        if engine.id == "antigravity" && acp::antigravity_ensure_gate(&base) {
            for (k, v) in acp::antigravity_env(&base) { env.entry(k).or_insert(v); }
            if let Some(last) = cmd.last_mut() {
                if last.trim() == "exec agy" || last.trim() == "agy" {
                    if let Some(m) = acp::pick_gemini_model(&codex::gate_model_ids(&base).await) { last.push_str(&format!(" --model {}", acp::antigravity_model(&m, true))); }
                }
            }
        }
    }
    session::claude_server_terminal(&mut cmd, session::on_server());
    // Engine TUI from the "+" menu (`bash -lic "exec agy …"`): binaries from ~/.local/bin and ~/.npm-global/bin —
    // regardless of the profile
    let mut cmd = cmd;
    if cmd.len() == 3 && cmd[0] == "bash" && cmd[1] == "-lic" && cmd[2].starts_with("exec ") { cmd[2] = format!("{}{}", engines::PATH_PREFIX, cmd[2]); }
    let p = PtySession::spawn(PtyOpts { cmd, cwd, cols: b.cols.max(10), rows: b.rows.max(4), title, env, session: b.session, tui: false })?;
    st.ptys.write().unwrap().insert(p.id.clone(), p.clone()); hub::touch();
    tracing::info!("pty {} created: {:?} in {}", &p.id[..8], p.cmd, p.cwd);
    Ok(Json(p.info()))
}

/// Registry snapshot for the hub: sessions (with TUI) and terminals — the same as `/v1/sessions` and
/// `/v1/ptys` return; a session in its list form (its queue as summaries, `Session::list_info`).
fn registry_snapshot(st: &AppState) -> serde_json::Value {
    let sessions: Vec<session::Info> = st.sessions.list().into_iter().map(|i| with_tui(st, i)).collect();
    let mut ptys: Vec<pty::PtyInfo> = st.ptys.read().unwrap().values().map(|p| p.info()).collect();
    ptys.sort_by_key(|p| p.created_at);
    // engine catalog version (the install stamp, engines.rs STAMP): when it changes the client re-reads the catalog — the "+"
    // menu switches "Install…" to "Chat with …" without a reload, in any tab and on the phone `items_v` (botitems.rs
    // `version`) grows with every write of a bot's items: the service on the host reads the items again by it — they are not
    // in the frame themselves `inbox_v` (botinbox.rs `version`) grows with every change of what became of a message of the
    // host's inbox: the service asks the states by it `progress_v` (botprogress.rs `version`) grows with every event a bot's
    // worker's progress takes: the service reads where the workers stand by it, and tells the apps `requests_v`
    // (botrequests.rs `version`) grows with every request a bot writes for the host: the service reads the requests of the
    // workspace by it
    serde_json::json!({ "kind": "snapshot", "sessions": sessions, "ptys": ptys, "engines_v": engines::stamp_secs(), "items_v": botitems::version(), "inbox_v": botinbox::version(), "progress_v": botprogress::version(), "requests_v": botrequests::version() })
}

/// `GET /v1/events` — the hub WebSocket: a snapshot on connect, then a new snapshot on every registry change (250 ms debounce,
/// only if it differs), keepalive `ping` every 20 s. Disk reconciliation — as for the list, at most once per 15 s.
async fn events_ws(State(st): State<Arc<AppState>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut sock| async move {
        let mut rx = hub::subscribe();
        let st2 = st.clone(); let _ = tokio::task::spawn_blocking(move || st2.sessions.sync_disk()).await;
        let mut last = registry_snapshot(&st);
        if sock.send(Message::Text(last.to_string().into())).await.is_err() { return; }
        loop {
            let changed = tokio::select! {
                r = rx.recv() => match r { Ok(()) => true, Err(RecvError::Lagged(_)) => true, Err(RecvError::Closed) => return },
                _ = tokio::time::sleep(Duration::from_secs(20)) => false,
                m = sock.recv() => match m { Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return, _ => continue },
            };
            if !changed {
                // the engine install stamp changed without registry events (an install in a terminal) — a new snapshot
                // instead of ping
                if last.get("engines_v").and_then(|v| v.as_u64()).unwrap_or(0) != engines::stamp_secs() {
                    last = registry_snapshot(&st);
                    if sock.send(Message::Text(last.to_string().into())).await.is_err() { return; }
                    continue;
                }
                if sock.send(Message::Text("{\"kind\":\"ping\"}".into())).await.is_err() { return; }
                continue;
            }
            // debounce: a model turn yields dozens of events per second — gather them into one
            // snapshot
            tokio::time::sleep(Duration::from_millis(250)).await;
            while rx.try_recv().is_ok() {}
            let st2 = st.clone(); let _ = tokio::task::spawn_blocking(move || st2.sessions.sync_disk()).await;
            let snap = registry_snapshot(&st);
            if snap != last {
                last = snap;
                if sock.send(Message::Text(last.to_string().into())).await.is_err() { return; }
            }
        }
    })
}

async fn pty_list(State(st): State<Arc<AppState>>) -> Json<Vec<pty::PtyInfo>> {
    let mut v: Vec<_> = st.ptys.read().unwrap().values().map(|p| p.info()).collect();
    v.sort_by_key(|p| p.created_at);
    Json(v)
}

async fn pty_info(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<pty::PtyInfo>, ApiError> {
    Ok(Json(st.pty(&id).ok_or(ApiError::NotFound)?.info()))
}

#[derive(Deserialize)]
struct ResizeBody { cols: u16, rows: u16 }

async fn pty_resize(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<ResizeBody>) -> Result<Json<pty::PtyInfo>, ApiError> {
    let p = st.pty(&id).ok_or(ApiError::NotFound)?;
    p.resize(b.cols.max(10), b.rows.max(4))?;
    Ok(Json(p.info()))
}

#[derive(Deserialize)]
struct InputBody { data: String }

async fn pty_input(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<InputBody>) -> Result<StatusCode, ApiError> {
    st.pty(&id).ok_or(ApiError::NotFound)?.write(b.data.as_bytes())?;
    Ok(StatusCode::NO_CONTENT)
}

/// Kill the process; the record stays until removed by a second DELETE (then the output tail goes too).
async fn pty_kill(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let p = st.pty(&id).ok_or(ApiError::NotFound)?;
    if p.exit_code().is_none() {
        p.kill()?;
        Ok(StatusCode::ACCEPTED)
    } else {
        st.ptys.write().unwrap().remove(&id); hub::touch();
        Ok(StatusCode::NO_CONTENT)
    }
}

async fn pty_attach(State(st): State<Arc<AppState>>, Path(id): Path<String>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    let p = st.pty(&id).ok_or(ApiError::NotFound)?;
    Ok(ws.on_upgrade(move |sock| pty_ws(sock, p)))
}

#[derive(Deserialize)]
#[serde(tag = "t")]
enum Control {
    #[serde(rename = "resize")]
    Resize { cols: u16, rows: u16 },
    #[serde(rename = "ping")]
    Ping,
}

/// Terminal output tail as text without control sequences (the UI looks for the Google sign-in link in it)
async fn pty_text(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let p = st.ptys.read().unwrap().get(&id).cloned().ok_or(ApiError::NotFound)?;
    let (snapshot, _, _) = p.attach();
    Ok(Json(serde_json::json!({ "id": id, "alive": p.exit_code().is_none(), "text": pty::strip_ansi(&snapshot) })))
}

async fn pty_ws(mut sock: WebSocket, p: Arc<PtySession>) {
    p.clients.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (snapshot, mut out, mut exit) = p.attach();
    let info = p.info();
    let hello = serde_json::json!({ "t": "hello", "protocol": PROTOCOL, "id": p.id, "cols": info.cols, "rows": info.rows, "replay": snapshot.len(), "alive": info.alive });
    let _ = sock.send(Message::Text(hello.to_string().into())).await;
    if !snapshot.is_empty() {
        let _ = sock.send(Message::Binary(snapshot.into())).await;
    }
    if let Some(code) = p.exit_code() {
        let _ = sock.send(Message::Text(serde_json::json!({ "t": "exit", "code": code }).to_string().into())).await;
    } else {
        loop {
            tokio::select! {
                msg = sock.recv() => match msg {
                    Some(Ok(Message::Binary(b))) => { if p.write(&b).is_err() { break } }
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<Control>(&t) {
                        Ok(Control::Resize { cols, rows }) => { let _ = p.resize(cols.max(10), rows.max(4)); }
                        Ok(Control::Ping) => { let _ = sock.send(Message::Text(r#"{"t":"pong"}"#.into())).await; }
                        Err(_) => {}
                    },
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                },
                chunk = out.recv() => match chunk {
                    Ok(b) => { if sock.send(Message::Binary(b)).await.is_err() { break } }
                    // The client cannot keep up: what was missed is not restored, the screen catches up with
                    // the next frames.
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                },
                _ = exit.changed() => {
                    let code = *exit.borrow();  // Ref is not Send — do not hold it across an await
                    if let Some(code) = code {
                        let _ = sock.send(Message::Text(serde_json::json!({ "t": "exit", "code": code }).to_string().into())).await;
                        break;
                    }
                }
            }
        }
    }
    let _ = sock.send(Message::Close(None)).await;
    p.clients.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
}

// ---- agent sessions (session.rs) ----
/// Engine catalog with what is installed in the workspace (engines.rs); a 5-minute cache and one poll at a time: the version
/// check calls seven CLIs, and without single-flight simultaneous app opens (several tabs) launched dozens of `gemini
/// --version` at once — the workspace hit its memory limit and dragged the host into swap. The cache is invalidated by an
/// install (at its start), the engines::STAMP mark (the install command touches it at the end — a cache filled while the
/// install was running goes stale at once) and `?refresh=1`.
async fn engines_list(State(st): State<Arc<AppState>>, Query(q): Query<HashMap<String, String>>) -> Json<serde_json::Value> {
    const TTL: Duration = Duration::from_secs(300);
    let refresh = matches!(q.get("refresh").map(|s| s.as_str()), Some("1" | "true"));
    // (what was found is remembered; the words beside it are of whoever asks)
    let said = |found: &engines::Found| serde_json::json!({ "engines": engines::catalog(found) });
    let cached = |st: &AppState| st.engines_cache.lock().unwrap().as_ref().filter(|(at, sys, _)| at.elapsed() < TTL && !engines::stamp_after(*sys)).map(|(_, _, found)| said(found));
    if !refresh { if let Some(v) = cached(&st) { return Json(v); } }
    let _flight = st.engines_flight.lock().await;
    if !refresh { if let Some(v) = cached(&st) { return Json(v); } }
    let found = engines::detect().await;
    let v = said(&found);
    *st.engines_cache.lock().unwrap() = Some((Instant::now(), std::time::SystemTime::now(), found));
    hub::touch();   // the catalog was re-read — the hub sends out a snapshot with the new catalog version
    Json(v)
}

/// Engine install — in a terminal (the owner sees npm progress); after the install the catalog cache
/// is invalidated.
async fn engine_install(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<pty::PtyInfo>, ApiError> {
    let e = engines::get(&id).ok_or_else(|| ApiError::BadRequest(said!("unknown engine {id}").into()))?;
    let base = std::fs::read_to_string(codex::env_file()).map(|t| codex::parse_env_sh(&t)).unwrap_or_default();
    let gate = e.id == "antigravity" && acp::antigravity_gate(&base);
    let p = PtySession::spawn(PtyOpts { cmd: engines::install_cmd(e, gate), cwd: home(), cols: 120, rows: 30, title: t!("Installing {}", e.title), env: Default::default(), session: None, tui: false })?;
    st.ptys.write().unwrap().insert(p.id.clone(), p.clone()); hub::touch();
    *st.engines_cache.lock().unwrap() = None;
    tracing::info!("installing engine {}: pty {}", e.id, &p.id[..8]);
    Ok(Json(p.info()))
}

fn session_of(st: &AppState, id: &str) -> Result<Arc<Session>, ApiError> {
    st.sessions.get(id).ok_or(ApiError::NotFound)
}

/// A conversation of a retired engine (engines.rs `RETIRED`): a request that would run its engine or change how it runs is
/// refused with the one text, as a request that does not fit the conversation (400 — the core passes it on as it is).
fn refuse_retired(s: &Session) -> Result<(), ApiError> {
    s.not_retired().map_err(|e| ApiError::BadRequest(i18n::said(&e)))
}

/// A setting that names the engine the page shows (`agent`) is for that engine: a chat that has gone to another one since is not given the model, the
/// effort or the mode of the former (enginemove.rs). One that names none is taken as before.
fn refuse_other(s: &Session, agent: &Option<String>) -> Result<(), ApiError> {
    let on = s.meta.lock().unwrap().agent.clone();
    match agent { Some(a) if *a != on => Err(ApiError::Conflict(said!("the chat is already on {} — nothing was changed", engines::title(&on)).into())), _ => Ok(()) }
}

/// Live terminal-mode PTY of this session, if any.
fn tui_of(st: &AppState, id: &str) -> Option<String> {
    st.ptys.read().unwrap().values().find(|p| p.tui && p.session.as_deref() == Some(id) && p.exit_code().is_none()).map(|p| p.id.clone())
}

fn with_tui(st: &AppState, mut info: session::Info) -> session::Info {
    info.tui = tui_of(st, &info.meta.id);
    info
}

/// Close the session's TUI (SIGHUP to the group, wait for exit) and remove its PTY; returns
/// whether there was one.
async fn kill_tui(st: &AppState, id: &str) -> bool {
    let linked: Vec<Arc<PtySession>> = st.ptys.read().unwrap().values().filter(|p| p.tui && p.session.as_deref() == Some(id)).cloned().collect();
    let mut any = false;
    for p in linked {
        if p.exit_code().is_none() { any = true; if p.kill().is_ok() { p.wait_exit(Duration::from_secs(7)).await; } }
        st.ptys.write().unwrap().remove(&p.id); hub::touch();
    }
    any
}

/// List — with reconciliation against the workspace disk (Claude Code and Codex conversations started outside
/// agentd; at most once per 15 s).
async fn session_list(State(st): State<Arc<AppState>>) -> Json<Vec<session::Info>> {
    let st2 = st.clone();
    if let Ok(n) = tokio::task::spawn_blocking(move || st2.sessions.sync_disk()).await { if n > 0 { tracing::info!("chats picked up from the disk: {n}"); } }
    Json(st.sessions.list().into_iter().map(|i| with_tui(&st, i)).collect())
}

async fn session_create(State(st): State<Arc<AppState>>, Json(opts): Json<CreateOpts>) -> Result<Json<serde_json::Value>, ApiError> {
    // a worker's tag is agentd's own (its bot's `start_worker`): over the API only a bot's chat is made
    if opts.bot.as_ref().map(|b| !b.is_chat()).unwrap_or(false) { return Err(ApiError::BadRequest(said!("the tag of a bot's worker is set by agentd itself — through the API only a bot's chat is created (kind: chat)").into())); }
    // a retired engine: neither a new conversation nor the resume of an old one — before its terminal is touched
    if let Some(r) = st.sessions.refusal(&opts) { return Err(ApiError::BadRequest(r.into())); }
    // the owner's new sign-in of a bot's conversation, without a start (botaccount.rs): its terminal is not closed for it
    if opts.spawn == Some(false) { let st2 = st.clone(); let tui: bots::TuiCheck = Arc::new(move |id: &str| tui_of(&st2, id).is_some()); return botaccount::create_route(&st.sessions, opts, &tui).await.map(Json) }
    // (nor for a sign-in found for another engine than the chat is on: nothing of the chat is touched — session.rs `Manager::create` looks again)
    if let (true, Some(s)) = (opts.reassign, opts.resume.as_deref().and_then(|r| st.sessions.get(r))) {
        if opts.agent.as_ref().is_some_and(|a| !a.is_empty() && *a != s.meta.lock().unwrap().agent) { return Err(ApiError::Conflict(botaccount::OTHER_ENGINE.into())) }
    }
    // one live process per conversation: resuming from the chat closes the terminal-mode TUI
    if let Some(rid) = opts.resume.as_deref() { if kill_tui(&st, rid).await { tracing::info!("session {}: the TUI was closed before resuming", &rid[..rid.len().min(8)]); } }
    // (the core's move at a limit the owner's new sign-in of a bot was there before: a refusal, the core's word for nothing to move)
    let s = st.sessions.create(opts).await.map_err(|e| if e.is::<botaccount::ByOwner>() || e.is::<botaccount::OtherEngine>() { ApiError::Conflict(i18n::said(&e)) } else { ApiError::from(e) })?;
    // one meta lock: two lock() of the same Mutex in one expression hold the guards until the end of the macro and
    // deadlock
    let m = s.meta.lock().unwrap().clone();
    tracing::info!("session {} ({}) in {}", &m.id[..8], m.agent, m.cwd);
    Ok(Json(serde_json::to_value(s.info()).map_err(anyhow::Error::from)?))
}

async fn session_info(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    Ok(Json(serde_json::json!({ "info": with_tui(&st, s.info()), "pending": s.pending(), "caps": s.caps() })))
}

/// (`agent` of these bodies — the engine the page shows: `refuse_other`)
#[derive(Deserialize)]
struct EffortBody { effort: Option<String>, #[serde(default)] agent: Option<String> }

/// The word of an effort as a request gives it; none — the model's own.
fn effort_word(e: Option<String>) -> Result<Option<String>, ApiError> {
    let e = e.map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty());
    if let Some(e) = &e { if !matches!(e.as_str(), "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" | "ultracode" | "auto") { return Err(ApiError::BadRequest(said!("effort {e}: low | medium | high | xhigh | max | ultra | ultracode | auto is expected").into())); } }
    Ok(e)
}
/// … of a speed.
fn tier_word(t: Option<String>) -> Result<Option<String>, ApiError> {
    let t = t.map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty());
    if let Some(t) = &t { if !matches!(t.as_str(), "fast" | "priority" | "default") { return Err(ApiError::BadRequest(said!("tier {t}: fast | priority | default is expected").into())); } }
    Ok(t)
}

async fn session_effort(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<EffortBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let e = effort_word(b.effort)?;
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    refuse_other(&s, &b.agent)?;
    Ok(Json(s.set_effort(e).await?))
}

/// The owner's choice of another engine for the chat (enginemove.rs `choose`): `{switched, engine_next?, mode?, back?}`; why not — a 409, and nothing
/// is changed. In a task of its own, which the answer waits for: the caller leaving does not cut it half-way — a chat nobody has spoken in changes
/// here and now.
async fn session_engine(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(mut b): Json<enginemove::Ask>) -> Result<Json<serde_json::Value>, ApiError> {
    if b.agent.trim().is_empty() { return Err(ApiError::BadRequest(said!("the field agent is needed — the chat's engine").into())) }
    (b.effort, b.tier) = (effort_word(b.effort)?, tier_word(b.tier)?);
    let s = session_of(&st, &id)?;
    let said = tokio::spawn(async move { enginemove::choose(&s, b).await }).await.map_err(|e| ApiError::Internal(anyhow::anyhow!(said!("changing the engine: {e}"))))?;
    said.map(Json).map_err(|why| ApiError::Conflict(said!("{why} — nothing was changed").into()))
}
/// The choice that waits is taken back: `{dropped}` — whether there was one.
async fn session_engine_drop(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(serde_json::json!({ "dropped": enginemove::drop_choice(&session_of(&st, &id)?) })))
}

#[derive(Deserialize)]
struct ThinkingBody { tokens: Option<u64>, #[serde(default)] agent: Option<String> }
async fn session_thinking(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<ThinkingBody>) -> Result<Json<serde_json::Value>, ApiError> {
    if let Some(n) = b.tokens { if !(1024..=200_000).contains(&n) { return Err(ApiError::BadRequest(said!("thinking budget: from 1024 to 200000 tokens").into())); } }
    let s = session_of(&st, &id)?;
    refuse_other(&s, &b.agent)?;
    Ok(Json(s.set_thinking(b.tokens).await?))
}

#[derive(Deserialize)]
struct CacheBody { ttl: Option<String> }
async fn session_cache(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<CacheBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let t = b.ttl.map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty() && t != "auto");
    if let Some(t) = &t { if !matches!(t.as_str(), "5m" | "1h") { return Err(ApiError::BadRequest(said!("ttl {t}: 5m | 1h | auto is expected").into())); } }
    Ok(Json(session_of(&st, &id)?.set_cache_ttl(t).await?))
}
#[derive(Deserialize)]
struct TierBody { tier: Option<String>, #[serde(default)] agent: Option<String> }
async fn session_tier(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<TierBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let t = tier_word(b.tier)?;
    let s = session_of(&st, &id)?;
    refuse_other(&s, &b.agent)?;
    Ok(Json(s.set_tier(t).await?))
}

/// Provider request for the UI: Claude — control_request (`{subtype, …}`), Codex — app-server `{method, params}`.
async fn session_control(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(req): Json<serde_json::Value>) -> Result<Json<serde_json::Value>, ApiError> {
    if !req.is_object() { return Err(ApiError::BadRequest(said!("a request object is needed").into())); }
    let s = session_of(&st, &id)?;
    // the same limits by another door: a dispatcher's chat takes no control that changes what its process may do
    if bots::control_refused(&req) && bots::dispatcher_chat(&s) { return Err(ApiError::Conflict(bots::MODE_REFUSED.into())); }
    Ok(Json(s.control_request(req).await?))
}

#[derive(Deserialize)]
struct TuiBody { #[serde(default = "d_cols")] cols: u16, #[serde(default = "d_rows")] rows: u16, #[serde(default)] bypass: bool }

/// Terminal mode: the same conversation in the agent's native TUI in the session PTY. One live process per
/// conversation: the headless process is stopped and waited for, the previous TUI is closed; the way back
/// — a send from the chat (resume) or DELETE.
async fn session_tui(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<TuiBody>) -> Result<Json<pty::PtyInfo>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    // refused before the headless process is stopped: the native TUI of a dispatcher's chat would run without its limits
    // (bots.rs); a full bot's chat opens in the terminal as any conversation
    if bots::dispatcher_chat(&s) { return Err(ApiError::Conflict(bots::TUI_REFUSED.into())); }
    // (a talk with the chat starts no process beside the terminal: voicecall.rs)
    let _voice = voicecall::terminal(&s).await;
    // (a chat that is to change its engine does not go anywhere while its terminal opens: enginemove.rs)
    let _opening = enginemove::opening(&s);
    if s.alive() {
        s.stop()?;
        if !s.wait_exit(Duration::from_secs(10)).await { return Err(anyhow::anyhow!(said!("the chat's process did not stop in 10 s")).into()); }
    }
    // the terminal is a start too: the owner's new sign-in of a bot's conversation that waited goes into the record first
    // (botaccount.rs)
    botaccount::for_terminal(&s).await;
    // (the start of a change of engine that was under way has come off meanwhile)
    if s.alive() { s.stop()?; if !s.wait_exit(Duration::from_secs(10)).await { return Err(anyhow::anyhow!(said!("the chat's process did not stop in 10 s")).into()); } }
    kill_tui(&st, &id).await;
    let (cmd, env) = s.tui_command(b.bypass).await?;
    let m = s.meta.lock().unwrap().clone();
    let title = format!("{} · CLI · {}", engines::title(&m.agent), &m.id[..8]);
    let p = PtySession::spawn(PtyOpts { cmd, cwd: m.cwd.clone(), cols: b.cols.max(10), rows: b.rows.max(4), title, env, session: Some(id.clone()), tui: true })?;
    st.ptys.write().unwrap().insert(p.id.clone(), p.clone()); hub::touch();
    // the owner lets the terminal go: a bot's conversation with something in its queue moves then, however quiet (bots.rs)
    { let (st2, p2, id2) = (st.clone(), p.clone(), id.clone()); tokio::spawn(async move { while !p2.wait_exit(Duration::from_secs(3600)).await {} bots::terminal_released(&st2.sessions, &id2, &|x: &str| tui_of(&st2, x).is_some()); }); }
    tracing::info!("session {}: terminal mode, pty {} (bypass: {}): {}", &id[..8], &p.id[..8], b.bypass, p.cmd.last().map(String::as_str).unwrap_or(""));
    Ok(Json(p.info()))
}

#[derive(Deserialize)]
struct ForkBody { #[serde(default)] at_seq: Option<u64>, #[serde(default)] title: Option<String> }
/// Conversation fork: a new session with a copy of the history up to event
/// `at_seq` (or whole).
async fn session_fork(State(st): State<Arc<AppState>>, Path(id): Path<String>, body: Option<Json<ForkBody>>) -> Result<Json<session::Info>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    let b = body.map(|b| b.0).unwrap_or(ForkBody { at_seq: None, title: None });
    // (what was said before a change of engine is another engine's: session.rs `before_change`)
    if let Some(why) = b.at_seq.and_then(|seq| s.before_change(seq, session::FORK_BEFORE)) { return Err(ApiError::Conflict(why)) }
    let ns = st.sessions.fork(&id, b.at_seq, b.title).await?;
    tracing::info!("session {}: fork → {}{}", &id[..8], &ns.id()[..8], b.at_seq.map(|s| format!(" up to seq {s}")).unwrap_or_default());
    Ok(Json(ns.info()))
}

#[derive(Deserialize)]
struct EditBody { seq: u64, content: serde_json::Value }
/// Editing a sent message: the journal is cut, the process is restarted from the point before it, the new text goes as
/// a turn.
async fn session_edit(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<EditBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    // refused before the terminal is closed: nothing is stopped for a message that is not edited
    if let Some(why) = s.before_change(b.seq, session::EDIT_BEFORE).or_else(|| enginemove::leaving_refusal(&s, enginemove::EDIT_LEAVING)) { return Err(ApiError::Conflict(why)) }
    kill_tui(&st, &id).await;
    Ok(Json(s.edit(b.seq, b.content).await?))
}

#[derive(Deserialize)]
struct QueueBody { content: serde_json::Value }
/// Message queue: goes out by itself after the
/// current turn.
async fn session_queue(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<QueueBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    // a queued message of a retired engine's conversation would wait for a start that never comes
    refuse_retired(&s)?;
    let item = s.queue_push(b.content);
    // the session is already free — send right
    // away
    if matches!(s.status(), session::Status::Idle) && s.pending().is_empty() { s.drain_queue(); }
    // a bot's living conversation asleep is started for it, and the queue goes after the start (bots.rs `raise_for`)
    bots::raise_for(&s);
    // … and so is any chat that is to change its engine, on the new one (enginemove.rs)
    enginemove::go(&s, true);
    Ok(Json(item))
}
async fn session_unqueue(State(st): State<Arc<AppState>>, Path((id, qid)): Path<(String, String)>) -> Result<StatusCode, ApiError> {
    if session_of(&st, &id)?.queue_remove(&qid) { Ok(StatusCode::NO_CONTENT) } else { Err(ApiError::NotFound) }
}
/// "Now": an owner's queued message handed into the turn that runs (session.rs `queue_now`) — the journal's `user` event of
/// it; 404 — no such message in the queue; 409 — why not (in words, for the app to show).
async fn session_queue_now(State(st): State<Arc<AppState>>, Path((id, qid)): Path<(String, String)>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    Ok(Json(s.queue_now(&qid).await?))
}
/// "Resume": the owner's pause of the queue is over, and what waits goes (`queue_resume`).
async fn session_queue_resume(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let resumed = session_of(&st, &id)?.queue_resume();
    Ok(Json(serde_json::json!({ "ok": true, "resumed": resumed })))
}
/// "Clear": every message that waits leaves the queue unsent (`queue_clear`); 409 — a bot's conversation.
async fn session_queue_clear(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let removed = session_of(&st, &id)?.queue_clear()?;
    Ok(Json(serde_json::json!({ "ok": true, "removed": removed })))
}

/// Stop a Claude Code background task (background Bash, Agent, Workflow…): control
/// `stop_task`.
async fn session_task_stop(State(st): State<Arc<AppState>>, Path((id, task)): Path<(String, String)>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(session_of(&st, &id)?.stop_task(&task).await?))
}

/// Session archive for moving to another workspace (transfer.rs): the live process and the TUI are
/// stopped.
async fn session_export(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let s = session_of(&st, &id)?;
    kill_tui(&st, &id).await;
    if s.alive() {
        s.stop()?;
        if !s.wait_exit(Duration::from_secs(10)).await { return Err(anyhow::anyhow!(said!("the chat's process did not stop in 10 s")).into()); }
    }
    let data = transfer::export(&st.sessions, &id).await?;
    tracing::info!("session {}: exported for a move, {} bytes", &id[..8], data.len());
    Ok(([(axum::http::header::CONTENT_TYPE, "application/x-tar"), (axum::http::header::CACHE_CONTROL, "no-store")], data).into_response())
}

#[derive(Deserialize)]
struct ImportQuery { #[serde(default)] cwd: Option<String> }

/// Accept a session archive from another workspace: a record with the same id under a new cwd (home
/// by default).
async fn session_import(State(st): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<ImportQuery>, body: axum::body::Bytes) -> Result<Json<session::Info>, ApiError> {
    if body.is_empty() { return Err(ApiError::BadRequest(said!("the archive is empty").into())); }
    let id = transfer::import(&st.sessions, &body, q.cwd).await?;
    let s = session_of(&st, &id)?;
    tracing::info!("session {}: imported from another workspace into {}", &id[..8], s.meta.lock().unwrap().cwd);
    Ok(Json(s.info()))
}

/// Turn off terminal mode: the TUI is closed, the session stays finished and is resumed from the chat.
async fn session_tui_stop(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    session_of(&st, &id)?;
    if kill_tui(&st, &id).await { Ok(StatusCode::NO_CONTENT) } else { Err(ApiError::NotFound) }
}

#[derive(Deserialize)]
struct SinceQuery { #[serde(default)] since: u64, #[serde(default = "d_limit")] limit: usize, #[serde(default)] lite: Option<String> }
fn is_lite(q: &SinceQuery) -> bool { matches!(q.lite.as_deref(), Some("1") | Some("true")) }
fn d_limit() -> usize { 500 }

/// Workspace MCP servers: the list and how many of them each CLI knows.
async fn browser_status(State(st): State<Arc<AppState>>) -> Json<serde_json::Value> { Json(browser::status(&st.browser).await) }
async fn browser_enable(State(st): State<Arc<AppState>>) -> Result<Json<serde_json::Value>, ApiError> { browser::enable(&st.browser).await.map(Json).map_err(|e| ApiError::BadRequest(i18n::said(&e))) }
async fn browser_disable(State(st): State<Arc<AppState>>) -> Result<Json<serde_json::Value>, ApiError> { browser::disable(&st.browser).await.map(Json).map_err(|e| ApiError::BadRequest(i18n::said(&e))) }
/// Chromium install — a terminal, as for the engines: the user sees the install
/// progress
async fn browser_install(State(st): State<Arc<AppState>>) -> Result<Json<pty::PtyInfo>, ApiError> {
    let p = PtySession::spawn(PtyOpts { cmd: browser::install_cmd(), cwd: home(), cols: 120, rows: 30, title: t!("Installing Chromium").into(), env: Default::default(), session: None, tui: false })?;
    st.ptys.write().unwrap().insert(p.id.clone(), p.clone()); hub::touch();
    Ok(Json(p.info()))
}
#[derive(Deserialize)]
struct BrowserWsQuery { target: Option<String> }
async fn browser_ws(ws: WebSocketUpgrade, axum::extract::Query(q): axum::extract::Query<BrowserWsQuery>) -> Response {
    ws.on_upgrade(move |sock| browser::serve(sock, q.target))
}

#[derive(Deserialize)]
struct HealthQuery { #[serde(default)] refresh: Option<String> }
/// MCP server health via `claude mcp list` (30 s cache, `?refresh=1` — anew)
async fn mcp_health(axum::extract::Query(q): axum::extract::Query<HealthQuery>) -> Json<serde_json::Value> {
    let refresh = matches!(q.refresh.as_deref(), Some("1") | Some("true"));
    Json(serde_json::json!({ "servers": mcp::health(refresh).await }))
}
/// (which pi is here is asked first, once: the list says of a server whether pi takes it)
async fn mcp_get() -> Json<serde_json::Value> { mcp::look_at_pi().await; Json(mcp::answer()) }
/// `keep` — names whose entry stays as this workspace has it (mcp.rs `save`)
#[derive(Deserialize)]
struct McpBody { #[serde(default)] servers: Vec<mcp::McpServer>, bridge: Option<bool>, #[serde(default)] keep: Vec<String> }
async fn mcp_set(Json(b): Json<McpBody>) -> Result<Json<serde_json::Value>, ApiError> {
    mcp::save(b.servers, b.bridge, &b.keep).await.map(Json).map_err(|e| ApiError::BadRequest(e.into()))
}
async fn mcp_relay(State(st): State<Arc<AppState>>, ws: WebSocketUpgrade) -> Response {
    let hub = st.mcp_bridges.clone();
    ws.max_message_size(mcpbridge::MSG_MAX + 4096).on_upgrade(move |sock| mcpbridge::relay(hub, sock))
}

#[derive(Deserialize)]
struct SearchQuery { #[serde(default)] q: String, #[serde(default = "d_search_limit")] limit: usize }
fn d_search_limit() -> usize { 30 }
/// Search across workspace conversations: the query words — all of them, case-insensitive, the Russian letters yo and ye
/// taken for one; the answer
/// — conversations with matches (up to 3 per conversation), newest first.
async fn search(State(st): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<SearchQuery>) -> Json<serde_json::Value> {
    let words: Vec<String> = session::norm_text(&q.q).split_whitespace().filter(|w| w.chars().count() >= 2).map(str::to_string).collect();
    let mut out: Vec<serde_json::Value> = Vec::new();
    if !words.is_empty() {
        // the journals are read from the disk, message by message: off the async threads
        let (sessions, asked, limit): (Vec<Arc<Session>>, Vec<String>, usize) = (st.sessions.all(), words.clone(), q.limit.clamp(1, 200));
        out = tokio::task::spawn_blocking(move || {
            let mut out: Vec<serde_json::Value> = Vec::new();
            for s in sessions {
                let hits = s.search(&asked, 3);
                if hits.is_empty() { continue }
                // the list form: the queue is not read here, so it is not copied whole
                let info = s.list_info();
                out.push(serde_json::json!({ "session": info.meta.id, "title": info.meta.title, "agent": info.meta.agent, "cwd": info.meta.cwd, "created_at": info.meta.created_at, "updated_at": info.updated_at, "status": info.status, "hits": hits }));
                if out.len() >= limit { break }
            }
            out
        }).await.unwrap_or_default();
        out.sort_by(|a, b| b.get("updated_at").and_then(|u| u.as_u64()).cmp(&a.get("updated_at").and_then(|u| u.as_u64())));
    }
    Json(serde_json::json!({ "sessions": out, "words": words }))
}

#[derive(Deserialize)]
struct ExportQuery { #[serde(default)] format: String }
/// Conversation download for reading (`/export` is taken by the transfer archive): Markdown (default) or the journal JSON; the
/// file name is an ASCII slug of the title (the browser substitutes its own).
async fn session_download(State(st): State<Arc<AppState>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<ExportQuery>) -> Result<Response, ApiError> {
    let s = session_of(&st, &id)?;
    let title = s.info().meta.title;
    let slug: String = title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let base = if slug.is_empty() { format!("session-{}", &id[..id.len().min(8)]) } else { slug.chars().take(60).collect() };
    let json = q.format == "json";
    let (ctype, ext) = if json { ("application/json; charset=utf-8", "json") } else { ("text/markdown; charset=utf-8", "md") };
    // the export is written from the journal on the disk a piece at a time and goes out the same way: neither the
    // conversation nor its export is ever in memory whole. The text is the same as before, to the byte
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<axum::body::Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let mut sink = |piece: Vec<u8>| tx.blocking_send(Ok(piece.into())).is_ok();
        let written = if json { s.export_json_to(&mut sink) } else { s.export_md_to(&mut sink) };
        // a download cut short must not look like a whole one: the connection is dropped with an error
        if let Err(e) = written {
            tracing::warn!("session {}: the export of the chat was interrupted: {e:#}", &s.id()[..8]);
            let _ = tx.blocking_send(Err(std::io::Error::other(format!("{e:#}"))));
        }
    });
    let body = axum::body::Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|piece| (piece, rx)) }));
    Ok(([(axum::http::header::CONTENT_TYPE, ctype.to_string()), (axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename=\"{base}.{ext}\""))], body).into_response())
}

async fn session_events(State(st): State<Arc<AppState>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<SinceQuery>) -> Result<Response, ApiError> {
    let s = session_of(&st, &id)?;
    let (since, limit, lite) = (q.since, q.limit.min(5000), is_lite(&q));
    // a page is read from the journal on the disk — off the async threads — and written out event by event; the answer is
    // the same JSON array as before, to the byte
    let page = tokio::task::spawn_blocking(move || s.events_json(since, limit, lite)).await.map_err(|e| anyhow::anyhow!("{e}"))??;
    Ok(([(axum::http::header::CONTENT_TYPE, "application/json")], page).into_response())
}
/// Full event by number ("show whole" after a lightweight replay)
async fn session_event(State(st): State<Arc<AppState>>, Path((id, seq)): Path<(String, u64)>) -> Result<Json<serde_json::Value>, ApiError> {
    session_of(&st, &id)?.event_at(seq).map(Json).ok_or(ApiError::NotFound)
}

#[derive(Deserialize)]
struct PromptBody { content: serde_json::Value }

async fn session_prompt(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<PromptBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    Ok(Json(s.prompt(b.content).await?))
}

#[derive(Deserialize)]
struct PermissionBody { request_id: String, behavior: String, updated_input: Option<serde_json::Value>, message: Option<String>, answers: Option<serde_json::Value>, #[serde(default)] remember: bool, #[serde(default)] scope: Option<String>, #[serde(default)] permissions: Option<serde_json::Value>,
    /// the device the answer is given on (session.rs `answer_by`)
    #[serde(default)] by: Option<String> }

async fn session_permission(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<PermissionBody>) -> Result<Json<serde_json::Value>, ApiError> {
    session_of(&st, &id)?.answer_by(b.by, &b.request_id, &b.behavior, b.updated_input, b.message, b.answers, b.remember, b.scope, b.permissions).await.map(Json)
        .map_err(|e| if e.is::<session::NoAnswer>() { ApiError::BadRequest(i18n::said(&e)) } else { e.into() })
}

async fn session_interrupt(State(st): State<Arc<AppState>>, Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    // ■ in a room stops everything of that conversation that could speak by itself (botroom.rs)
    if botroom::is_room(&s) { let rest = botroom::stop(&st.sessions, &s).await; return Ok(Json(serde_json::json!({ "ok": true, "rest": rest }))) }
    Ok(Json(s.interrupt().await?))
}

#[derive(Deserialize)]
struct ModeBody { mode: String, #[serde(default)] agent: Option<String> }

#[derive(Deserialize)]
struct ModelBody { model: Option<String>, #[serde(default)] context_window: Option<u64>, #[serde(default)] agent: Option<String> }

async fn session_model(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<ModelBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    refuse_other(&s, &b.agent)?;
    Ok(Json(s.set_model(b.model.filter(|m| !m.trim().is_empty()), b.context_window).await?))
}

/// Core note into the conversation ("no free accounts in the pool" and the like): its words (`message`), and its fields beside
/// them (`data`: session.rs `note_of`)
async fn session_note(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<serde_json::Value>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    let m = b.get("message").and_then(|m| m.as_str()).map(str::trim).filter(|m| !m.is_empty()).ok_or_else(|| ApiError::BadRequest(said!("the field message is needed").into()))?;
    s.note_with(m, b.get("data"));
    Ok(Json(serde_json::json!({ "ok": true })))
}
/// Simulated limit hit (for a manual check of auto-switching): the same mark rate_limit_event sets
async fn session_limit_hit(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<serde_json::Value>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    s.set_limit_hit(serde_json::json!({ "window": b.get("window").cloned().unwrap_or(serde_json::json!("five_hour")), "resets_at": b.get("resets_at").cloned().unwrap_or(serde_json::Value::Null), "source": "manual" }));
    Ok(Json(serde_json::json!({ "ok": true, "limit_hit": s.info().meta.limit_hit })))
}
#[derive(Deserialize)]
struct AllowRetryBody { tool_use_id: String }
/// "Allow and retry" for a declined Antigravity tool: a rule into the project scope, agy restarted with it on the same
/// conversation, a short message to go on.
async fn session_allow_retry(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<AllowRetryBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    if !engines::is_agy(&s.info().meta.agent) { return Err(ApiError::BadRequest(said!("only Antigravity has “allow and retry”").into())); }
    // (its message would go to the engine the chat is leaving for: enginemove.rs)
    if let Some(why) = enginemove::leaving_refusal(&s, enginemove::ALLOW_LEAVING) { return Err(ApiError::Conflict(why)) }
    Ok(Json(s.agy_allow_retry(&b.tool_use_id).await?))
}

#[derive(Deserialize)]
struct LabelBody { label: Option<String> }
/// Own session name: `{label: ""}` brings back the auto-title
async fn session_label(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<LabelBody>) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(session_of(&st, &id)?.set_label(b.label)))
}

async fn session_mode(State(st): State<Arc<AppState>>, Path(id): Path<String>, Json(b): Json<ModeBody>) -> Result<Json<serde_json::Value>, ApiError> {
    let s = session_of(&st, &id)?;
    refuse_retired(&s)?;
    refuse_other(&s, &b.agent)?;
    if bots::dispatcher_chat(&s) {
        // a dispatcher's chat stays in the modes that ask (bots.rs)
        if !bots::dispatcher_mode_ok(&b.mode) { return Err(ApiError::Conflict(bots::MODE_REFUSED.into())); }
        // The service calls this route when the owner switches a bot to dispatcher. A terminal opened on the chat while
        // the bot was full is closed, and a process started as full is stopped when it is between turns: the next message
        // starts it with a dispatcher's limits. In the middle of a turn it goes on — the mode set below makes it ask
        // again, the policy answers the requests as a dispatcher's, and `prompt_as` restarts it before its next turn. So
        // does one at rest with messages waiting in its queue — a conversation in the line for one of the bot's slots:
        // stopped, it would leave the line, and what waits in it would wait for good (bots.rs `stop_for_mode`).
        kill_tui(&st, &id).await;
        if bots::stop_for_mode(&s) { let _ = s.stop(); s.wait_exit(Duration::from_secs(6)).await; }
    }
    Ok(Json(s.set_permission_mode(&b.mode).await?))
}

/// The first DELETE stops the process (the journal stays, the session can be resumed) — or closes the terminal-mode TUI if that is attached; the second
/// removes the record with the journal. A bot's conversation asleep (its process stopped at rest by agentd, bots.rs `rest`) is stopped by the first one too:
/// it is asleep no more, and stays — a "stop" from a view that has not heard of the sleep yet, or the core's between its look and its call, removes nothing.
/// `?stop=1` — the owner stops a chat the page shows at work: nothing is ever removed for it, though its process may have gone a moment ago — by itself, at a
/// second press, on another device.
async fn session_delete(State(st): State<Arc<AppState>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<StopQuery>) -> Result<StatusCode, ApiError> {
    let s = session_of(&st, &id)?;
    // (a chat whose process is being changed for a talk is not a stopped one: its new process is stopped, not its record deleted)
    voicecall::settled(&s).await;
    // a chat on its way to another engine has no process for a moment: the owner stops what is being started, and nothing is removed for that
    // (enginemove.rs)
    if enginemove::between(&s) { drop(s.start_lock().lock().await); if !s.alive() { return Ok(StatusCode::ACCEPTED) } }
    if s.alive() {
        // a bot's worker the owner stops in the pause of its account's usage limit goes on by itself no more (botlimit.rs)
        botlimit::cancel(&s, "owner");
        s.stop()?;
        enginemove::stopped_by_hand(&s);
        Ok(StatusCode::ACCEPTED)
    } else if kill_tui(&st, &id).await {
        Ok(StatusCode::ACCEPTED)
    } else if s.drop_asleep() {
        Ok(StatusCode::ACCEPTED)
    } else if q.stop.is_some() {
        // (… and what waits in its queue for an engine that has just failed waits for the owner's word now)
        enginemove::stopped_by_hand(&s);
        Ok(StatusCode::ACCEPTED)
    } else {
        st.sessions.remove(&id)?;
        // the shell PTYs of this session's card go away with
        // it
        let linked: Vec<Arc<PtySession>> = st.ptys.read().unwrap().values().filter(|p| p.session.as_deref() == Some(id.as_str())).cloned().collect();
        for p in linked { let _ = p.kill(); st.ptys.write().unwrap().remove(&p.id); hub::touch(); }
        Ok(StatusCode::NO_CONTENT)
    }
}

async fn usage_since(State(st): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<SinceQuery>) -> Json<Vec<serde_json::Value>> {
    Json(st.sessions.usage_since(q.since))
}

/// Session event stream: JSON text frames — first everything after `?since=`, then live ones; input — only over
/// HTTP.
async fn session_attach(State(st): State<Arc<AppState>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<SinceQuery>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    let s = session_of(&st, &id)?;
    let info = with_tui(&st, s.info());
    let lite = is_lite(&q);
    Ok(ws.on_upgrade(move |sock| session_ws(sock, s, info, q.since, lite)))
}

#[derive(Deserialize, Default)]
struct StopQuery { #[serde(default)] stop: Option<String> }
#[derive(Deserialize)]
struct CallQuery { #[serde(default)] device: String }
/// A conversation by voice with the chat (voicecall.rs): the socket of one device. A chat held in the terminal has no process
/// here to talk with.
async fn session_call(State(st): State<Arc<AppState>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<CallQuery>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    let s = session_of(&st, &id)?;
    if q.device.is_empty() || q.device.len() > 64 || !q.device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return Err(ApiError::BadRequest(said!("device is needed").into())); }
    if tui_of(&st, &id).is_some() { return Err(ApiError::Conflict(said!("the chat is open in a terminal — close the terminal to talk").into())); }
    let tui = { let (st, id) = (st.clone(), id.clone()); Arc::new(move || tui_of(&st, &id).is_some()) };
    Ok(ws.on_upgrade(move |sock| voicecall::serve(s, q.device, sock, tui)))
}

async fn session_ws(mut sock: WebSocket, s: Arc<Session>, info: session::Info, since: u64, lite: bool) {
    let (mut replay, mut rx) = s.attach(since);
    let hello = serde_json::json!({ "kind": "hello", "protocol": PROTOCOL, "info": info, "pending": s.pending(), "replay": replay.len(), "lite": lite });
    if sock.send(Message::Text(hello.to_string().into())).await.is_err() { return }
    // what the device has missed is read from the journal a step at a time: a device far behind learns how far from the
    // greeting and may hang up to take the last page instead — nothing has been read for it yet
    loop {
        let step = s.replay_next(&mut replay);
        if step.is_empty() { break }
        for ev in step {
            let ev = if lite { session::lite(&ev) } else { ev };
            if sock.send(Message::Text(ev.to_string().into())).await.is_err() { return }
        }
    }
    loop {
        tokio::select! {
            msg = sock.recv() => match msg {
                Some(Ok(Message::Text(t))) => { if t.as_str().contains("\"ping\"") { let _ = sock.send(Message::Text(r#"{"kind":"pong"}"#.into())).await; } }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            },
            ev = rx.recv() => match ev {
                Ok(v) => { let v = if lite { session::lite(&v) } else { v }; if sock.send(Message::Text(v.to_string().into())).await.is_err() { break } }
                Err(RecvError::Lagged(n)) => { let _ = sock.send(Message::Text(serde_json::json!({ "kind": "lagged", "missed": n }).to_string().into())).await; }
                Err(RecvError::Closed) => break,
            },
        }
    }
    let _ = sock.send(Message::Close(None)).await;
}

#[derive(Debug)]
enum ApiError {
    BadRequest(i18n::Said),
    /// 409: the request does not fit the state of the thing (a bot's chat in the dispatcher mode)
    Conflict(i18n::Said),
    NotFound,
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self { Self::Internal(e) }
}

impl From<session::QueueRefusal> for ApiError {
    fn from(r: session::QueueRefusal) -> Self { match r { session::QueueRefusal::Missing => Self::NotFound, session::QueueRefusal::No(m) => Self::Conflict(m) } }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::NotFound => (StatusCode::NOT_FOUND, Json(i18n::body(&said!("not found")))).into_response(),
            Self::BadRequest(m) => (StatusCode::BAD_REQUEST, Json(i18n::body(&m))).into_response(),
            Self::Conflict(m) => (StatusCode::CONFLICT, Json(i18n::body(&m))).into_response(),
            Self::Internal(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(i18n::body(&i18n::said(&e)))).into_response(),
        }
    }
}

#[cfg(test)]
mod args_tests {
    use super::*;

    /// `bot …` is taken before anything is served: every word after it is the command's own — `--help` and the tools'
    /// `--name value` included; the daemon's own flags are as they were.
    #[test]
    fn the_bot_command_line_is_the_commands_own() {
        let bot = |argv: &[&str]| -> Option<Vec<String>> { match Args::try_parse_from(argv).unwrap().command { Some(Command::Bot { args }) => Some(args), None => None } };
        assert_eq!(bot(&["cloudos-agentd", "bot"]), Some(vec![]));
        assert_eq!(bot(&["cloudos-agentd", "bot", "--help"]), Some(vec!["--help".to_string()]));
        assert_eq!(bot(&["cloudos-agentd", "bot", "--json", "{}"]), Some(vec!["--json".to_string(), "{}".to_string()]));
        assert_eq!(bot(&["cloudos-agentd", "bot", "start_worker", "--title", "t", "--task=x", "-h", "--version"]), Some(["start_worker", "--title", "t", "--task=x", "-h", "--version"].iter().map(|s| s.to_string()).collect()));
        assert!(bot(&["cloudos-agentd", "--bot-mcp"]).is_none() && Args::try_parse_from(["cloudos-agentd", "--bot-mcp"]).unwrap().bot_mcp);
        assert_eq!(Args::try_parse_from(["cloudos-agentd", "--insecure", "--listen", "127.0.0.1:7201"]).unwrap().listen, "127.0.0.1:7201");
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    /// The prompt route as agentd serves it. A client that closes the connection while the handler waits for the engine's
    /// input — the core's client gives up after 10 s, the app after 30, a tab is closed — makes the server drop the handler
    /// where it waits. A bot's conversation is not left with a slot for the message that never went: the slot is free,
    /// and what comes to the conversation's queue goes.
    #[test]
    fn a_request_to_the_prompt_route_that_is_dropped_leaves_no_slot_behind() {
        const BOT: &str = "a1b2c3d4e5f6";
        const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        std::fs::create_dir_all(sessions.join(CHAT)).unwrap();
        std::fs::write(sessions.join(CHAT).join("meta.json"), serde_json::json!({ "id": CHAT, "agent": "claude", "cwd": root, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": { "id": BOT, "kind": "chat" } }).to_string()).unwrap();
        std::fs::write(sessions.join(CHAT).join("events.jsonl"), "").unwrap();
        std::fs::create_dir_all(root.join(".cloudos/bots")).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        std::fs::write(bots::settings_path(&root, BOT), serde_json::json!({ "id": BOT, "name": "Pilot", "slug": "pilot", "home": root.join(".agentverse/bots/pilot"), "mode": "dispatcher", "chat": CHAT, "threads": [], "max_threads": 2,
            "max_workers": 2, "budget_task_usd": 1.0, "budget_day_usd": 0, "worker": { "model": null, "effort": null, "permission_mode": "auto" } }).to_string()).unwrap();
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let chat = mgr.get(CHAT).unwrap();
        let _engine = rt.block_on(chat.fake_input());
        chat.set_status(session::Status::Idle);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let app: Router = Router::new().route("/v1/sessions/{id}/prompt", axum::routing::post(session_prompt)).with_state(state);
        let addr = rt.block_on(async { let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let a = l.local_addr().unwrap(); tokio::spawn(async move { let _ = axum::serve(l, app).await; }); a });
        let held = || bots::turns_of(&root, BOT).0;
        let within = |what: &str, ok: &dyn Fn() -> bool| { for _ in 0..500 { if ok() { return } std::thread::sleep(Duration::from_millis(10)); } panic!("not in 5 s: {what}"); };
        // the engine's input is busy: the handler waits for it past the gate of the bot's conversations
        let input = rt.block_on(chat.hold_input());
        let body = serde_json::json!({ "content": "errand" }).to_string();
        let mut client = rt.block_on(async { let mut c = tokio::net::TcpStream::connect(addr).await.unwrap(); c.write_all(format!("POST /v1/sessions/{CHAT}/prompt HTTP/1.1\r\nhost: agentd\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap(); c });
        within("the request is past the gate", &|| held() == [CHAT]);
        // the client gives up: the connection is closed, and the handler dropped with it
        rt.block_on(async { let _ = client.shutdown().await; });
        drop(client);
        within("the slot of the dropped request is given back", &|| held().is_empty());
        drop(input);
        assert_eq!((chat.status(), chat.last_user_content()), (session::Status::Idle, None), "nothing was written to the engine");
        // what comes to the conversation's queue from now on goes as it always did
        chat.queue_push(serde_json::json!([{ "type": "text", "text": "an event of a worker" }]));
        rt.block_on(async { chat.drain_queue(); });
        within("the queued message starts a turn", &|| chat.status() == session::Status::Working && chat.queue_len() == 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ■ as the core passes it on: of a bot's place in a room it stops all that could speak there, and the answer says whether anything still runs; of any other chat
    /// it is the interrupt it was, answered by the engine. The health says that the adapter knows rooms.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_interrupt_in_a_room_says_whether_anything_still_runs() {
        use tower::ServiceExt;
        const ROOM: &str = "c0000000-0000-4000-8000-0000000000d7";
        const CHAT: &str = "c0000000-0000-4000-8000-0000000000d8";
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, origin) in [(ROOM, Some("room")), (CHAT, None)] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            std::fs::write(sessions.join(id).join("meta.json"), serde_json::json!({ "id": id, "agent": "claude", "cwd": root, "title": "The chat", "created_at": 1_790_000_000u64, "provider_session_id": null, "origin": origin, "bot": { "id": "a1b2c3d4e5f6", "kind": "chat" } }).to_string()).unwrap();
            std::fs::write(sessions.join(id).join("events.jsonl"), "").unwrap();
        }
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        assert_eq!(health(State(state.clone()), axum::http::HeaderMap::new()).await.0["bot_rooms"], 1);
        let app: Router = Router::new().route("/v1/sessions/{id}/interrupt", axum::routing::post(session_interrupt)).with_state(state);
        let press = |id: &str| { let (app, uri) = (app.clone(), format!("/v1/sessions/{id}/interrupt")); async move {
            let r = app.oneshot(axum::http::Request::post(uri).header("content-type", "application/json").body(axum::body::Body::from("{}")).unwrap()).await.unwrap();
            (r.status().as_u16(), serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap())
        } };
        // nothing runs; a subagent that has not ended yet
        let s = mgr.get(ROOM).unwrap();
        let _engine = s.fake_input().await;
        s.set_status(session::Status::Idle);
        assert_eq!(press(ROOM).await, (200, serde_json::json!({ "ok": true, "rest": true })));
        s.on_message(serde_json::json!({ "type": "system", "subtype": "task_started", "task_id": "a1", "task_type": "local_agent", "is_backgrounded": true })).await;
        assert_eq!(press(ROOM).await, (200, serde_json::json!({ "ok": true, "rest": false })));
        // the bot's other chat: the engine's own answer
        let chat = mgr.get(CHAT).unwrap();
        let mut engine = chat.capture_input().await;
        let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(engine.stdout.take().unwrap()));
        chat.set_status(session::Status::Working);
        let pressed = tokio::spawn(press(CHAT));
        let q: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(q["request"]["subtype"], "interrupt");
        chat.on_message(serde_json::json!({ "type": "control_response", "response": { "subtype": "success", "request_id": q["request_id"], "response": { "still_queued": [] } } })).await;
        assert_eq!(pressed.await.unwrap(), (200, serde_json::json!({ "still_queued": [] })));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A bare `allow` of the agent's question — "Allow" of a notification — is a 400 with the words for whoever pressed it, and the
    /// question waits on for its answer; any other refusal of the route stays the 500 it was.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_question_allowed_without_an_answer_is_a_400_with_words() {
        use tower::ServiceExt;
        const ID: &str = "c0000000-0000-4000-8000-0000000000e3";
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        std::fs::create_dir_all(sessions.join(ID)).unwrap();
        std::fs::write(sessions.join(ID).join("meta.json"), serde_json::json!({ "id": ID, "agent": "claude", "cwd": root, "title": "The chat", "created_at": 1_790_000_000u64, "provider_session_id": null }).to_string()).unwrap();
        std::fs::write(sessions.join(ID).join("events.jsonl"), "").unwrap();
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let s = mgr.get(ID).unwrap();
        let _engine = s.fake_input().await;
        s.set_status(session::Status::Working);
        s.on_message(serde_json::json!({ "type": "control_request", "request_id": "q1", "request": { "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": { "questions": [{ "question": "Which mock-up?", "options": [{ "label": "Setka" }] }] } } })).await;
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let app: Router = Router::new().route("/v1/sessions/{id}/permission", axum::routing::post(session_permission)).with_state(state);
        let call = |body: serde_json::Value| { let app = app.clone(); async move {
            let r = app.oneshot(axum::http::Request::builder().method("POST").uri(format!("/v1/sessions/{ID}/permission")).header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap()).await.unwrap();
            (r.status().as_u16(), serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap())
        } };
        // (the very body the service worker sends)
        let (code, v) = call(serde_json::json!({ "request_id": "q1", "behavior": "allow" })).await;
        assert_eq!((code, v["en"].is_string(), i18n::bare(v)), (400, false, serde_json::json!({ "error": "the agent's question needs an answer — open the chat and choose one" })));
        assert_eq!((s.info().pending, call(serde_json::json!({ "request_id": "no-such", "behavior": "allow" })).await.0), (1, 500));
        let (status, ev) = call(serde_json::json!({ "request_id": "q1", "behavior": "allow", "answers": { "Which mock-up?": "Setka" } })).await;
        assert_eq!((status, ev["kind"].as_str(), s.info().pending), (200, Some("permission_result"), 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What was said before a change of engine is another engine's: an edit there, and a fork, are a 409 whose words end as the neighbours' do — the
    /// core passes them on as a 409 too —, before anything is stopped or closed; after the change the edit is a question of the chat's own.
    #[tokio::test]
    async fn an_edit_or_a_fork_before_a_change_of_engine_is_a_409_with_words() {
        use tower::ServiceExt;
        const ID: &str = "c0000000-0000-4000-8000-0000000000e4";
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        std::fs::create_dir_all(sessions.join(ID)).unwrap();
        std::fs::write(sessions.join(ID).join("meta.json"), serde_json::json!({ "id": ID, "agent": "codex", "cwd": root, "title": "The chat", "created_at": 1_790_000_000u64, "provider_session_id": null }).to_string()).unwrap();
        let said = |n: u64, kind: &str| serde_json::json!({ "seq": n, "ts": n, "kind": kind, "content": [{ "type": "text", "text": "x" }] }).to_string();
        let divider = serde_json::json!({ "seq": 3, "ts": 3, "kind": "system", "subtype": enginemove::SWITCHED, "data": { "from": { "agent": "claude" }, "to": { "agent": "codex" }, "cost_from": 0.0 } }).to_string();
        std::fs::write(sessions.join(ID).join("events.jsonl"), [said(1, "user"), said(2, "assistant"), divider, said(4, "user")].join("\n") + "\n").unwrap();
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let app: Router = Router::new().route("/v1/sessions/{id}/edit", axum::routing::post(session_edit)).route("/v1/sessions/{id}/fork", axum::routing::post(session_fork)).with_state(state);
        let call = |path: &str, body: serde_json::Value| { let (app, uri) = (app.clone(), format!("/v1/sessions/{ID}/{path}")); async move {
            let r = app.oneshot(axum::http::Request::post(uri).header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap()).await.unwrap();
            let (status, b) = (r.status().as_u16(), axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap());
            (status, serde_json::from_slice::<serde_json::Value>(&b).unwrap()["error"].as_str().unwrap_or("").to_string())
        } };
        let words = |what: &str| (409, format!("this message is from before the change to Codex: {what} — nothing was changed"));
        assert_eq!(call("edit", serde_json::json!({ "seq": 1, "content": "y" })).await, words("an edit would change the history of the former engine"));
        assert_eq!(call("fork", serde_json::json!({ "at_seq": 1 })).await, words("a fork would take the history of the former engine"));
        let after = call("edit", serde_json::json!({ "seq": 4, "content": "y" })).await;
        assert!(after.0 == 500 && after.1.contains("only on Claude Code"), "{after:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The routes of a change of engine (enginemove.rs): the choice and the choice taken back, a refusal as a 409 whose words end as the core passes
    /// them on, the record in the list with what waits; what the page sets for the engine it shows is refused once the chat is on another — by its
    /// `agent`; without that field it is taken as before. The core's move to another account names the engine it found one for, and changes nothing
    /// of a chat that is on another. The health number says the routes are there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_routes_of_a_change_of_engine_answer_as_the_core_and_the_page_take_them() {
        use tower::ServiceExt;
        const ID: &str = "c0000000-0000-4000-8000-0000000000e5";
        const BOT: &str = "c0000000-0000-4000-8000-0000000000e6";
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, bot) in [(ID, serde_json::Value::Null), (BOT, serde_json::json!({ "id": "a1b2c3d4e5f6", "kind": "chat" }))] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            let mut meta = serde_json::json!({ "id": id, "agent": "claude", "cwd": root, "title": "The chat", "created_at": 1_790_000_000u64, "provider_session_id": null, "account": "claude-1a2b" });
            if !bot.is_null() { meta["bot"] = bot; }
            std::fs::write(sessions.join(id).join("meta.json"), meta.to_string()).unwrap();
            std::fs::write(sessions.join(id).join("events.jsonl"), serde_json::json!({ "seq": 1, "ts": 1, "kind": "user", "content": [{ "type": "text", "text": "Hello" }] }).to_string() + "\n").unwrap();
        }
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let app: Router = Router::new().route("/health", get(health)).route("/v1/sessions", get(session_list).post(session_create)).route("/v1/sessions/{id}", get(session_info).delete(session_delete))
            .route("/v1/sessions/{id}/engine", axum::routing::post(session_engine).delete(session_engine_drop)).route("/v1/sessions/{id}/queue", axum::routing::post(session_queue)).route("/v1/sessions/{id}/edit", axum::routing::post(session_edit))
            .route("/v1/sessions/{id}/model", axum::routing::post(session_model)).route("/v1/sessions/{id}/effort", axum::routing::post(session_effort)).route("/v1/sessions/{id}/tier", axum::routing::post(session_tier))
            .route("/v1/sessions/{id}/mode", axum::routing::post(session_mode)).route("/v1/sessions/{id}/thinking", axum::routing::post(session_thinking)).with_state(state);
        let call = |method: &str, uri: String, body: serde_json::Value| { let (app, method) = (app.clone(), method.to_string()); async move {
            let r = app.oneshot(axum::http::Request::builder().method(method.as_str()).uri(uri).header("content-type", "application/json").body(if body.is_null() { axum::body::Body::empty() } else { axum::body::Body::from(body.to_string()) }).unwrap()).await.unwrap();
            let status = r.status().as_u16();
            (status, serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap_or(serde_json::Value::Null))
        } };
        let error = |(status, body): (u16, serde_json::Value)| (status, body["error"].as_str().unwrap_or("").to_string());
        let (engine, none) = (format!("/v1/sessions/{ID}/engine"), serde_json::Value::Null);
        let health = call("GET", "/health".into(), none.clone()).await.1;
        assert_eq!(["engine_switch", "voice_call", "voice_live"].map(|k| health[k].as_u64()), [Some(1); 3]);
        assert_eq!(call("GET", format!("/v1/sessions/{ID}"), none.clone()).await.1["caps"]["engine_switch"], 1);

        assert_eq!(call("DELETE", engine.clone(), none.clone()).await, (200, serde_json::json!({ "dropped": false })));
        assert_eq!(error(call("POST", engine.clone(), serde_json::json!({ "agent": " " })).await), (400, "the field agent is needed — the chat's engine".to_string()));
        assert_eq!(error(call("POST", engine.clone(), serde_json::json!({ "agent": "codex", "effort": "turbo" })).await).0, 400);
        assert_eq!(error(call("POST", engine.clone(), serde_json::json!({ "agent": "pi" })).await), (409, "pi cannot ask for permission — the chat stays on Claude Code while it is in the mode “Manual”. Change the chat's mode and choose pi once more — nothing was changed".to_string()));
        let (status, said) = call("POST", engine.clone(), serde_json::json!({ "agent": "codex", "model": "gpt-6-sol", "effort": " High ", "account": "codex-9z9z", "env": { "CODEX_HOME": "/secret" }, "unset": [], "permission_mode": "default", "wait_tasks": true })).await;
        assert_eq!((status, &said["switched"], &said["mode"], &said["engine_next"]["effort"]), (200, &serde_json::json!("message"), &serde_json::json!({ "from": "default", "to": "untrusted" }), &serde_json::json!("high")));
        let (_, all) = call("GET", "/v1/sessions".into(), none.clone()).await;
        let mine = all.as_array().unwrap().iter().find(|s| s["id"] == ID).unwrap();
        assert!(mine["engine_next"] == said["engine_next"] && mine["engine_next"]["agent"] == "codex" && mine["engine_next"]["at"].is_u64() && !all.to_string().contains("/secret"), "{all}");
        assert_eq!(error(call("POST", format!("/v1/sessions/{ID}/edit"), serde_json::json!({ "seq": 1, "content": "y" })).await), (409, "the chat is moving to Codex: an edit would start the former engine anew — cancel the change first — nothing was changed".to_string()));

        // the settings of an engine the page shows and the chat is not on
        let settings = [("model", serde_json::json!({ "model": "gpt-6-sol" })), ("effort", serde_json::json!({ "effort": "low" })), ("tier", serde_json::json!({ "tier": "fast" })), ("mode", serde_json::json!({ "mode": "plan" })), ("thinking", serde_json::json!({ "tokens": 4096 }))];
        let was = std::fs::read(mgr.get(ID).unwrap().dir().join("meta.json")).unwrap();
        for (path, body) in &settings {
            let mut body = body.clone();
            body["agent"] = serde_json::json!("codex");
            assert_eq!(error(call("POST", format!("/v1/sessions/{ID}/{path}"), body).await), (409, "the chat is already on Claude Code — nothing was changed".to_string()), "{path}");
        }
        assert!(std::fs::read(mgr.get(ID).unwrap().dir().join("meta.json")).unwrap() == was);
        for (path, body) in &settings {
            let mut named = body.clone();
            named["agent"] = serde_json::json!("claude");
            for b in [body, &named] { assert_eq!(call("POST", format!("/v1/sessions/{ID}/{path}"), b.clone()).await.0, 200, "{path}"); }
        }

        // the core's move at a limit, for an engine the chat is not on: a start, and the word without one of a bot's chat
        for (id, more) in [(ID, serde_json::json!({ "retry_last": true, "by_limit": true })), (ID, serde_json::json!({})), (BOT, serde_json::json!({ "spawn": false }))] {
            let was = std::fs::read(mgr.get(id).unwrap().dir().join("meta.json")).unwrap();
            let mut body = serde_json::json!({ "resume": id, "reassign": true, "agent": "codex", "account": "codex-3c4d", "env": { "CODEX_HOME": "/x" } });
            for (k, v) in more.as_object().unwrap() { body[k] = v.clone(); }
            assert_eq!(error(call("POST", "/v1/sessions".into(), body).await), (409, "the chat is already on another engine — nothing to move".to_string()), "{more}");
            assert!(std::fs::read(mgr.get(id).unwrap().dir().join("meta.json")).unwrap() == was && !mgr.get(id).unwrap().alive());
        }

        // a message put into the queue takes the chat over, as one written to it does …
        let s = mgr.get(ID).unwrap();
        s.set_stand_in(Some(("exec cat >/dev/null", 0)));
        let queue = |t: &str| call("POST", format!("/v1/sessions/{ID}/queue"), serde_json::json!({ "content": t }));
        assert_eq!(queue("go on").await.0, 200);
        for _ in 0..1000 { if s.starts() == 1 && s.status() == session::Status::Working { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        let m = s.meta.lock().unwrap().clone();
        assert_eq!((s.starts(), m.agent.as_str(), m.account.as_deref()), (1, "codex", Some("codex-9z9z")));
        // … and one that waits for the end of a turn waits for the owner's word once the owner has stopped the chat
        s.set_status(session::Status::Working);
        assert_eq!(call("POST", engine.clone(), serde_json::json!({ "agent": "claude" })).await.1["engine_next"]["waits"], "turn");
        assert_eq!((queue("more").await.0, call("DELETE", format!("/v1/sessions/{ID}"), none.clone()).await.0), (200, 202));
        assert!(s.wait_exit(Duration::from_secs(10)).await);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!((s.queue_paused(), s.starts(), s.alive()), (true, 1, false));
        // … and one stopped while it has no process, its new engine being started, is stopped: a second stop removes a chat, that one does not
        s.set_stand_in(Some(("exec cat >/dev/null", 700)));
        assert!(s.queue_resume());
        for _ in 0..1000 { if s.meta.lock().unwrap().agent == "claude" { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert_eq!((s.alive(), call("DELETE", format!("/v1/sessions/{ID}"), none.clone()).await.0), (false, 202));
        assert!(s.wait_exit(Duration::from_secs(10)).await && mgr.get(ID).is_some() && s.dir().join("events.jsonl").exists() && s.starts() == 2);
        assert_eq!(call("DELETE", engine, none).await, (200, serde_json::json!({ "dropped": false })));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The routes of the queue as agentd serves them, and the health numbers that say it has them: "now" answers the
    /// journal's event of the message, 404 for a message the queue does not hold and 409 with why — words the core passes on
    /// as a 409 too; "resume" and "clear" say what they did; a bot's conversation is refused both "now" and "clear".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_routes_of_the_queue_answer_in_words_and_the_health_says_they_are_there() {
        use tower::ServiceExt;
        const BOT: &str = "a1b2c3d4e5f6";
        const OWNER: &str = "c0000000-0000-4000-8000-0000000000e1";
        const CHAT: &str = "c0000000-0000-4000-8000-0000000000e2";
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, bot) in [(OWNER, serde_json::Value::Null), (CHAT, serde_json::json!({ "id": BOT, "kind": "chat" }))] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            let mut meta = serde_json::json!({ "id": id, "agent": "claude", "cwd": root, "title": "Chat", "created_at": 1_790_000_000u64, "provider_session_id": null });
            if !bot.is_null() { meta["bot"] = bot; }
            std::fs::write(sessions.join(id).join("meta.json"), meta.to_string()).unwrap();
            std::fs::write(sessions.join(id).join("events.jsonl"), "").unwrap();
        }
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let app: Router = Router::new().route("/health", get(health))
            .route("/v1/sessions/{id}/queue/{qid}/now", axum::routing::post(session_queue_now))
            .route("/v1/sessions/{id}/queue/resume", axum::routing::post(session_queue_resume))
            .route("/v1/sessions/{id}/queue/clear", axum::routing::post(session_queue_clear))
            .with_state(state);
        let call = |method: &str, uri: String| { let (app, method) = (app.clone(), method.to_string()); async move {
            let r = app.oneshot(axum::http::Request::builder().method(method.as_str()).uri(uri).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            let status = r.status().as_u16();
            (status, serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap_or(serde_json::Value::Null))
        } };
        let (_, h) = call("GET", "/health".into()).await;
        assert_eq!((h["task_meta"].as_u64(), h["fs_tail"].as_u64(), h["steer"].as_u64(), h["queue_pause"].as_u64()), (Some(1), Some(1), Some(1), Some(1)));
        let owner = mgr.get(OWNER).unwrap();
        let _engine = owner.fake_input().await;
        owner.set_status(session::Status::Idle);
        let q = owner.queue_push(serde_json::json!("a clarification"));
        let id = q["id"].as_str().unwrap();
        assert_eq!(call("POST", format!("/v1/sessions/{OWNER}/queue/no-such/now")).await.0, 404);
        let (status, body) = call("POST", format!("/v1/sessions/{OWNER}/queue/{id}/now")).await;
        assert_eq!((status, body["error"].as_str()), (409, Some("no turn is going on now: the message stays in the queue — nothing was changed")));
        owner.set_status(session::Status::Working);
        let (status, body) = call("POST", format!("/v1/sessions/{OWNER}/queue/{id}/now")).await;
        assert_eq!((status, body["kind"].as_str(), body["steer"].as_bool(), body["qid"].as_str()), (200, Some("user"), Some(true), Some(id)));
        owner.queue_push(serde_json::json!("one"));
        owner.queue_push(serde_json::json!("two"));
        assert_eq!(call("POST", format!("/v1/sessions/{OWNER}/queue/resume")).await, (200, serde_json::json!({ "ok": true, "resumed": false })));
        assert_eq!(call("POST", format!("/v1/sessions/{OWNER}/queue/clear")).await, (200, serde_json::json!({ "ok": true, "removed": 2 })));
        let chat = mgr.get(CHAT).unwrap();
        let _bot_engine = chat.fake_input().await;
        chat.set_status(session::Status::Working);
        let (status, body) = call("POST", format!("/v1/sessions/{CHAT}/queue/clear")).await;
        assert_eq!((status, body["error"].as_str()), (409, Some("the queue of a bot's chat is not cleared this way — nothing was changed")));
        let (status, body) = call("POST", format!("/v1/sessions/{CHAT}/queue/any/now")).await;
        assert_eq!((status, body["error"].as_str()), (409, Some("in a bot's chat a queued message is not handed into the turn that is going on — nothing was changed")));
        assert_eq!(call("POST", format!("/v1/sessions/{CHAT}/queue/resume")).await, (200, serde_json::json!({ "ok": true, "resumed": false })));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A workspace of one bot whose chat is on the disk and not running; the root is the user's home of the manager.
    fn bot_workspace(bot: &str, chat: &str) -> (PathBuf, PathBuf, Arc<Manager>, Arc<AppState>) {
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        std::fs::create_dir_all(sessions.join(chat)).unwrap();
        std::fs::write(sessions.join(chat).join("meta.json"), serde_json::json!({ "id": chat, "agent": "claude", "cwd": root, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": { "id": bot, "kind": "chat" } }).to_string()).unwrap();
        std::fs::write(sessions.join(chat).join("events.jsonl"), "").unwrap();
        std::fs::create_dir_all(root.join(".cloudos/bots")).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        std::fs::write(bots::settings_path(&root, bot), serde_json::json!({ "id": bot, "name": "Pilot", "slug": "pilot", "home": root.join(".agentverse/bots/pilot"), "mode": "dispatcher", "chat": chat, "threads": [], "max_threads": 2,
            "max_workers": 2, "budget_task_usd": 1.0, "budget_day_usd": 0, "worker": { "model": null, "effort": null, "permission_mode": "auto" } }).to_string()).unwrap();
        let mgr = Arc::new(Manager::open(sessions.clone()).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        (root, sessions, mgr, state)
    }

    /// `DELETE /v1/sessions/{id}` of a bot's conversation that the rule of rest has put to sleep stops it, as it stops one
    /// that runs: the record stays, with its journal and what waits in its queue, asleep no more; the next DELETE removes
    /// it. The app sends the first without a question while its view still says the conversation runs (`stopOrRemove`),
    /// and repeats it for a removal in one action (`deleteSession`); the core sends it after a look at `alive`
    /// (failover.rs `reassign_session_account`), and resumes the conversation next — which is still there to resume.
    #[test]
    fn a_stop_that_finds_the_conversation_asleep_stops_it_and_removes_nothing() {
        const BOT: &str = "a1b2c3d4e5f6";
        const CHAT: &str = "c0000000-0000-4000-8000-0000000000d1";
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (root, sessions, mgr, state) = bot_workspace(BOT, CHAT);
        let chat = mgr.get(CHAT).unwrap();
        // a turn of the owner's, then the rule of rest: the process ends, the conversation is asleep
        let engine = rt.block_on(chat.fake_input());
        chat.mark_started();
        chat.set_status(session::Status::Idle);
        rt.block_on(chat.prompt(serde_json::json!("errand"))).unwrap();
        rt.block_on(chat.on_message(serde_json::json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ready", "num_turns": 1, "total_cost_usd": 0.0 })));
        chat.put_to_sleep();
        drop(engine);
        rt.block_on(async { chat.set_status(session::Status::Exited) });
        chat.queue_push(serde_json::json!("add this as well"));
        assert!(chat.asleep());
        // the owner's "Stop" from a view that has not heard of the sleep yet
        let code = rt.block_on(session_delete(State(state.clone()), Path(CHAT.to_string()), Default::default())).ok();
        assert_eq!((code, mgr.get(CHAT).is_some(), sessions.join(CHAT).join("events.jsonl").exists(), chat.asleep(), chat.queue_len()), (Some(StatusCode::ACCEPTED), true, true, false, 1), "stopped, nothing removed");
        assert!(!std::fs::read_to_string(sessions.join(CHAT).join("meta.json")).unwrap().contains("asleep"), "asleep no more on the disk either");
        // the next one removes it, as for any stopped conversation
        let code = rt.block_on(session_delete(State(state.clone()), Path(CHAT.to_string()), Default::default())).ok();
        assert_eq!((code, mgr.get(CHAT).is_none(), sessions.join(CHAT).exists()), (Some(StatusCode::NO_CONTENT), true, false));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A message put into the queue of a bot's conversation asleep through the queue route starts the conversation, and
    /// goes after the start: the answer — the queued item, 200 — no longer stands for a message nobody will move.
    #[test]
    fn the_queue_route_wakes_a_conversation_asleep() {
        const BOT: &str = "a1b2c3d4e5f6";
        const CHAT: &str = "c0000000-0000-4000-8000-0000000000d2";
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (root, _sessions, mgr, state) = bot_workspace(BOT, CHAT);
        let chat = mgr.get(CHAT).unwrap();
        chat.put_to_sleep();
        rt.block_on(async { chat.set_status(session::Status::Idle); chat.set_status(session::Status::Exited) });
        assert!(chat.asleep());
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        let item = rt.block_on(session_queue(State(state.clone()), Path(CHAT.to_string()), Json(QueueBody { content: serde_json::json!("add this as well") }))).unwrap().0;
        let within = |what: &str, ok: &dyn Fn() -> bool| { for _ in 0..500 { if ok() { return } std::thread::sleep(Duration::from_millis(10)); } panic!("not in 5 s: {what}"); };
        within("the message goes after the start", &|| chat.last_user_content() == Some(serde_json::json!([{ "type": "text", "text": "add this as well" }])));
        assert_eq!((item["content"].as_str(), chat.alive(), chat.asleep(), chat.starts()), (Some("add this as well"), true, false, 1));
        rt.block_on(async { let _ = chat.stop(); assert!(chat.wait_exit(Duration::from_secs(7)).await); });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner stops a bot's worker the usage limit of its account paused — the app's "Stop" of one the owner resumed in its
    /// pause: it goes on by itself no more and is at work no more; at the reset the clock does not start it, and the request
    /// the limit cut waits at the head of its queue.
    #[test]
    fn the_owners_stop_of_a_worker_in_its_pause_calls_its_continuation_off() {
        const BOT: &str = "a1b2c3d4e5f6";
        const CHAT: &str = "c0000000-0000-4000-8000-0000000000d3";
        const W: &str = "4a000000-0000-4000-8000-0000000000e1";
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, bot) in [(CHAT, serde_json::json!({ "id": BOT, "kind": "chat" })), (W, serde_json::json!({ "id": BOT, "kind": "worker", "by": CHAT, "task": "docs", "entry": "chat" }))] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            std::fs::write(sessions.join(id).join("meta.json"), serde_json::json!({ "id": id, "agent": "claude", "cwd": root, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot, "account": "claude-1a2b" }).to_string()).unwrap();
            std::fs::write(sessions.join(id).join("events.jsonl"), "").unwrap();
        }
        std::fs::create_dir_all(root.join(".cloudos/bots")).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        std::fs::write(bots::settings_path(&root, BOT), serde_json::json!({ "id": BOT, "name": "Pilot", "slug": "pilot", "home": root.join(".agentverse/bots/pilot"), "mode": "full", "chat": CHAT, "threads": [], "max_threads": 2,
            "max_workers": 2, "budget_task_usd": 0, "budget_day_usd": 0, "worker_engines": ["claude"] }).to_string()).unwrap();
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let w = mgr.get(W).unwrap();
        w.set_stand_in(Some(("cat >/dev/null", 0)));
        // (its directory named: a test of fs.rs sets the process's HOME to one that is not there)
        let resume = || { rt.block_on(mgr.create(CreateOpts { resume: Some(W.into()), cwd: Some(root.to_string_lossy().into_owned()), ..Default::default() })).unwrap(); };
        let sent = || w.info().last_seq;
        resume();
        rt.block_on(w.prompt_as(serde_json::json!([{ "type": "text", "text": "Task from the bot \"Pilot\": docs" }]), serde_json::json!({ "from_bot": { "id": BOT, "name": "Pilot" } }))).unwrap();
        let resets = session::now_ms() / 1000 + 3600;
        rt.block_on(w.on_message(serde_json::json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets } })));
        rt.block_on(w.on_message(serde_json::json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
        assert!(rt.block_on(w.wait_exit(Duration::from_secs(7))), "stopped at its limit");
        // the owner resumes it in the app meanwhile (its queue waits all the same), and stops it
        resume();
        assert_eq!(bots::working(std::slice::from_ref(&w)), 1, "at work until it goes on by itself");
        let code = rt.block_on(session_delete(State(state.clone()), Path(W.to_string()), Default::default())).ok();
        assert!(rt.block_on(w.wait_exit(Duration::from_secs(7))));
        assert_eq!((code, bots::working(std::slice::from_ref(&w)), mgr.get(W).is_some()), (Some(StatusCode::ACCEPTED), 0, true), "stopped, at work no more, nothing removed");
        // the record says it goes on by itself no more, and the bot's diary that the owner called it off (the path of the route
        // itself)
        assert_eq!(serde_json::to_value(w.info()).unwrap()["continues"], serde_json::json!(false));
        let off = || botmem::day_recs(&root.join(".agentverse/bots/pilot"), &bots::local_date(session::now_ms())).into_iter().filter(|r| r.kind.as_deref() == Some("limit_called_off")).map(|r| (r.reference, r.data["by"].clone())).collect::<Vec<_>>();
        for _ in 0..400 { if !off().is_empty() { break } std::thread::sleep(Duration::from_millis(10)); }
        assert_eq!(off(), [(Some(W.to_string()), serde_json::json!("owner"))]);
        // the reset: the clock does not start it (it awaits a start: none was tried); the request the limit cut waits first
        // (the end of the process is in its journal: its status changes a moment before it is written there)
        let ended = || std::fs::read_to_string(w.dir().join("events.jsonl")).unwrap_or_default().lines().last().is_some_and(|l| l.contains("\"status\":\"exited\""));
        for _ in 0..400 { if ended() { break } std::thread::sleep(Duration::from_millis(10)); }
        let seq = sent();
        let none: bots::TuiCheck = Arc::new(|_: &str| false);
        rt.block_on(botlimit::tick(&mgr, &none, (resets + 1) * 1000));
        assert_eq!((w.alive(), w.starts(), sent()), (false, 2, seq), "not started at the reset");
        assert!(w.info().queued[0]["qid"].as_str().is_some_and(|q| q.starts_with("retry:")), "{:?}", w.info().queued);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The core's notes carry their fields beside their words: `POST /v1/sessions/{id}/note {message, data}` and the note of a
    /// reassignment (`note_data`) — an object, bounded, never in the place of the words; anything else is the words alone, as
    /// before.
    #[test]
    fn the_cores_notes_carry_their_fields() {
        const C: &str = "c0000000-0000-4000-8000-0000000000d7";
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let root = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
        let sessions = root.join(".cloudos/agentd/sessions");
        std::fs::create_dir_all(sessions.join(C)).unwrap();
        std::fs::write(sessions.join(C).join("meta.json"), serde_json::json!({ "id": C, "agent": "claude", "cwd": root, "title": "Orbit", "created_at": 1_790_000_000u64, "provider_session_id": null, "account": "acc-1" }).to_string()).unwrap();
        std::fs::write(sessions.join(C).join("events.jsonl"), "").unwrap();
        let mgr = Arc::new(Manager::open(sessions).unwrap());
        mgr.set_user_home(&root);
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let s = mgr.get(C).unwrap();
        let notes = || std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter(|e| e["subtype"] == "agent_note").map(|e| e["data"].clone()).collect::<Vec<_>>();
        for body in [serde_json::json!({ "message": "limit is used up; the chat goes through the project gate", "data": { "kind": "limit_stay", "why": "gate", "message": "not these words" } }), serde_json::json!({ "message": "without fields", "data": "not an object" }), serde_json::json!({ "message": "too much", "data": { "big": "z".repeat(session::NOTE_DATA_MAX) } }), serde_json::json!({ "message": "as before" })] {
            assert!(rt.block_on(session_note(State(state.clone()), Path(C.to_string()), Json(body))).is_ok(), "a note");
        }
        assert_eq!(notes(), [serde_json::json!({ "message": "limit is used up; the chat goes through the project gate", "kind": "limit_stay", "why": "gate" }), serde_json::json!({ "message": "without fields" }), serde_json::json!({ "message": "too much" }), serde_json::json!({ "message": "as before" })]);
        // the note of a reassignment
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(C.into()), reassign: true, account: Some("acc-2".into()), cwd: Some(root.to_string_lossy().into_owned()), note: Some("account: acc-1 → acc-2, the limit is used up".into()), note_data: Some(serde_json::json!({ "kind": "limit_move", "moved": true, "account": { "from": "acc-1", "to": "acc-2" } })), ..Default::default() })).unwrap();
        assert_eq!(notes().last().cloned(), Some(serde_json::json!({ "message": "account: acc-1 → acc-2, the limit is used up", "kind": "limit_move", "moved": true, "account": { "from": "acc-1", "to": "acc-2" } })));
        rt.block_on(async { let _ = s.stop(); s.wait_exit(Duration::from_secs(7)).await });
        let _ = std::fs::remove_dir_all(&root);
    }
    /// "Stop" pressed while the chat's process is being changed for a conversation by voice (voicecall.rs): between the two processes the
    /// chat has none, and that is no stopped chat to delete — its new process is stopped, its record and journal stay.
    #[tokio::test]
    async fn a_chat_whose_process_is_being_changed_is_stopped_and_not_deleted() {
        let root = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4()));
        let mgr = Arc::new(Manager::open(root.join("sessions")).unwrap());
        mgr.set_stand_in(Some(("sleep 60", 0)));
        let s = mgr.create(session::CreateOpts { agent: Some("claude".into()), cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()), ..Default::default() }).await.unwrap();
        s.set_stand_in(Some(("sleep 60", 300)));
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let going = { let s = s.clone(); tokio::spawn(async move { voicecall::change_for_test(&s).await }) };
        for _ in 0..200 { if !s.alive() { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert!(!s.alive(), "between the two processes");
        assert_eq!(session_delete(State(state), Path(s.id()), Default::default()).await.unwrap(), StatusCode::ACCEPTED);
        going.await.unwrap();
        assert!(s.wait_exit(Duration::from_secs(6)).await, "the new process is stopped");
        assert!(mgr.get(&s.id()).is_some() && s.dir().join("events.jsonl").exists());
        let _ = std::fs::remove_dir_all(root);
    }
    /// "Stop" on a record that is a moment old — a second press, another device, an engine that has fallen by itself — removes nothing, however often it
    /// comes: it says that it stops (`?stop=1`). A DELETE that says nothing removes a chat nothing runs of, as ever.
    #[tokio::test]
    async fn a_stop_that_comes_late_removes_nothing() {
        let root = std::env::temp_dir().join(format!("agentd-route-{}", uuid::Uuid::new_v4()));
        let mgr = Arc::new(Manager::open(root.join("sessions")).unwrap());
        mgr.set_stand_in(Some(("sleep 60", 0)));
        let s = mgr.create(session::CreateOpts { agent: Some("claude".into()), cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()), ..Default::default() }).await.unwrap();
        let state = Arc::new(AppState { ptys: RwLock::new(HashMap::new()), sessions: mgr.clone(), token: None, started: Instant::now(), engines_cache: std::sync::Mutex::new(None), engines_flight: tokio::sync::Mutex::new(()), browser: browser::Browser::default(), mcp_bridges: mcpbridge::hub() });
        let ask = async |stop: bool| session_delete(State(state.clone()), Path(s.id()), axum::extract::Query(StopQuery { stop: stop.then(|| "1".into()) })).await.unwrap();
        assert_eq!(ask(true).await, StatusCode::ACCEPTED);
        assert!(s.wait_exit(Duration::from_secs(6)).await);
        for _ in 0..2 { assert_eq!((ask(true).await, mgr.get(&s.id()).is_some(), s.dir().join("events.jsonl").exists()), (StatusCode::ACCEPTED, true, true)); }
        assert_eq!((ask(false).await, mgr.get(&s.id()).is_some()), (StatusCode::NO_CONTENT, false));
        let _ = std::fs::remove_dir_all(root);
    }
}
