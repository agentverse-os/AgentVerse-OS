//! cloudos-agents — the "Agents" service. A separate backend and web app: lives on its own port (7300) and the `/agents/` route
//! behind the edge, next to Desktop but not inside it. The cloudd core remains the platform (projects, workspaces, agentd,
//! accounts, the expense ledger, secrets); this service is an app on top of it: proxies the core API (`/agents/api/core/*`,
//! including the WebSockets of terminals and session journals), builds its own views (workplaces, inbox, models) and keeps its
//! own data (prices, defaults, limits) in its own SQLite.
#[macro_use]
extern crate cloudos_i18n_macros;
mod answerfiles;
mod api;
mod assist;
mod botaccount;
mod botadapter;
mod botcopies;
mod botinbox;
mod botjobs;
mod botitems;
mod botpause;
mod botprogress;
mod botrequests;
mod bots;
mod botsleep;
mod botspend;
mod botthreads;
mod botwake;
mod chanfmt;
mod channels;
mod chat;
mod chatfiles;
mod chatword;
mod csp;
mod flowapi;
mod flowchat;
#[cfg(test)]
mod flowrig;
mod flowrun;
mod flowtext;
mod flows;
mod flowstart;
mod hub;
mod i18n;
mod ids;
mod loopback;
mod mcpconn;
#[cfg(test)]
mod mcpfake;
mod mcpid;
mod mcpreg;
mod mcprelay;
mod msgapi;
mod msgfiles;
mod msgfirst;
mod msghear;
mod msglive;
mod msgpost;
#[cfg(test)]
mod msgrig;
mod msgrows;
mod msgrun;
mod msgtext;
mod notesover;
mod panelgate;
#[cfg(test)]
mod panelgate_tests;
mod prices;
mod push;
mod proxy;
mod readmarks;
mod reports;
#[cfg(test)]
mod roomrig;
mod roomapi;
mod roomedit;
mod roomfiles;
mod roomjobs;
mod roomread;
mod roomrules;
mod roomrun;
mod rooms;
mod roomtext;
mod routines;
mod scheduled;
mod search;
mod share;
mod simplechat;
mod skills;
mod slack;
mod steprun;
mod store;
mod talk;
mod telegram;
mod troubles;
mod uploads;
mod voice;
mod voice_stream;
mod watch;

use anyhow::{Context, Result};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{any, get};
use axum::Router;
use clap::Parser;
use rust_embed::RustEmbed;
use std::path::PathBuf;
use std::sync::Arc;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(name = "cloudos-agents", version, about = "AgentVerse OS: the Agents service — the backend and the web app on top of cloudd")]
struct Args {
    /// Comma-separated TCP addresses. Loopback only by default: the edge comes through the unix socket; the core adds
    /// the docker bridge address here for an edge container created without the socket directory
    #[arg(long, env = "AGENTS_LISTEN", default_value = "127.0.0.1:7300")]
    listen: String,
    /// Unix socket for the edge, in the directory shared with its container. Nothing in the docker networks can reach the
    /// service this way
    #[arg(long, env = "AGENTS_SOCKET")]
    socket: Option<PathBuf>,
    /// Core address
    #[arg(long, env = "CLOUDD_URL", default_value = "http://127.0.0.1:7100")]
    cloudd: String,
    /// Service data directory (its own SQLite)
    #[arg(long, env = "AGENTS_DATA", default_value = "/var/lib/cloudos/agents")]
    data: PathBuf,
    /// Print the content policy the page gets when opened through this Host header, and exit (csp.rs; the browser
    /// checks of the app take the real string from here)
    #[arg(long, value_name = "HOST", hide = true)]
    print_csp: Option<String>,
    /// The install key on the loopback port (loopback.rs): `enforce` | `report` (the default for now: counted and logged,
    /// not refused) | `off`
    #[arg(long, env = "AGENTS_LOOPBACK_KEY")]
    loopback_key: Option<String>,
}

pub struct App {
    pub http: reqwest::Client,
    /// The client of every request to the core (`core_request`, the proxy): it never follows a redirect — the install key
    /// a request shows must not go along with it elsewhere (reqwest keeps custom headers on a hop to another host). The
    /// time limit of `http` (`core_client`)
    pub core_http: reqwest::Client,
    pub cloudd: String,
    pub store: store::Store,
    /// Service data directory (simple chat attachments in
    /// chat-files/)
    pub data: PathBuf,
    /// Simple chat: incognito in memory, answers in progress, the route model cache
    /// (simplechat.rs)
    pub chat: simplechat::ChatState,
    /// Runs of routines: launches in flight, the webhook rate, attempted retries, the handled schedule minute
    /// (routines.rs)
    pub runs: routines::RunState,
    /// scratch is created/started in the background
    /// (chat.rs)
    pub scratch_busy: std::sync::atomic::AtomicBool,
    pub scratch_error: std::sync::Mutex<String>,
    /// Event hub: the tree snapshot and agentd subscriptions, shared by all tabs
    pub hub: hub::Hub,
    /// Streaming dictations at once
    /// (voice_stream.rs)
    pub voice_streams: Arc<tokio::sync::Semaphore>,
    /// Push notifications (push.rs): memory of transitions between hub
    /// snapshots
    pub push: push::PushState,
    /// share_target (share.rs): what was shared from the phone, until the app
    /// picks it up
    pub share: share::ShareState,
    /// Notification channels (channels.rs): the queue's rate, Telegram handshakes and buttons, the report boxes
    pub channels: channels::State,
    /// Workspace bots (bots.rs): one change of the list at a time, one workspace request per bot at a time
    pub bots: bots::Locks,
    /// The content policy of the page (csp.rs): the counter of violations the browsers report
    pub csp: csp::CspState,
    /// The MCP gateway: registrations (mcpid.rs), the installation's sign-ins and grants (mcpconn.rs), the relays of
    /// the workspaces' bridges (mcprelay.rs)
    pub mcp_id: mcpid::IdState,
    /// The install key asked for on the loopback port (loopback.rs): the mode and the counter of requests without it
    pub loopback: loopback::Guard,
    /// Conversations by voice (talk.rs): the one that goes on
    pub talk: talk::Talk,
    /// What the owner has read, on all his devices (readmarks.rs)
    pub read: readmarks::Marks,
}

/// The time limit of a request of `App::http` and `App::core_http` (a request may set its own)
const HTTP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// The client of the requests to the core (`App::core_http`): no redirects, the time limit of `App::http`.
pub fn core_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(HTTP_TIMEOUT).build()?)
}

#[derive(RustEmbed)]
#[folder = "ui/dist/"]
struct Ui;

#[tokio::main]
async fn main() -> Result<()> {
    // The log target of this binary is its crate name, `cloudos_agents` (the package is `agents`, the binary —
    // `cloudos-agents`). With the filter spelled `agents=info` nothing of the service's own reached the journal, warnings
    // included: only the HTTP layer's errors were there.
    tracing_subscriber::fmt().event_format(i18n::English(tracing_subscriber::fmt::format())).with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "cloudos_agents=info,tower_http=warn".into())).init();
    let args = Args::parse();
    if let Some(host) = &args.print_csp { println!("{}", csp::policy(csp::page_hashes(), Some(host))); return Ok(()); }
    let store = store::Store::open(&args.data).with_context(|| format!("the store in {}", args.data.display()))?;
    let http = reqwest::Client::builder().timeout(HTTP_TIMEOUT).build()?;
    let app = Arc::new(App { http, core_http: core_client()?, cloudd: args.cloudd.trim_end_matches('/').to_string(), store, data: args.data.clone(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(), hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(voice_stream::MAX_STREAMS)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() });
    app.loopback.set_mode(loopback::Mode::parse(args.loopback_key.as_deref()));
    tracing::info!("install key at the loopback address: mode {}", app.loopback.mode().name());
    if app.loopback.mode() == loopback::Mode::Enforce && channels::internal_key(&app, false).is_none() {
        tracing::warn!("the mode is enforce, and the install key was not read ({}) — the API at the loopback address answers 401 to everybody", app.channels.key_file.lock().unwrap().display());
    }
    i18n::start(&app);
    app.store.cut_short();
    csp::start(&app);
    // (before the hub: the first records it takes in are marked already)
    flowrun::serve(&app);
    roomrun::mark(&app);
    readmarks::serve(&app);
    routines::start(app.clone()); hub::start(app.clone()); channels::start(app.clone()); bots::start(app.clone()); botsleep::start(app.clone()); mcprelay::start(app.clone()); botinbox::start(app.clone()); botwake::start(app.clone()); roomrun::start(app.clone()); msgrun::start(app.clone()); notesover::start(app.clone());
    // spending limits: mirror settings.limits into the core at start (the core may come up later than the
    // service — retries)
    { let app2 = app.clone(); tokio::spawn(async move { for i in 0..10u64 { match api::mirror_budgets(&app2).await { Ok(()) => break, Err(e) => { tracing::warn!("spending limits: they were not mirrored into the core ({e:#}), trying again in {} s", 10 * (i + 1)); tokio::time::sleep(std::time::Duration::from_secs(10 * (i + 1))).await; } } } }); }
    let router = routes(app.clone());
    // the panel login (panelgate.rs): one gate for every listener — whatever a browser reaches is decided by the core
    let gate = Arc::new(panelgate::Gate::new(&args.data));
    let mut handles = Vec::new();
    for addr in args.listen.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => { tracing::warn!("not listening on {addr}: {e}"); continue; }
        };
        tracing::info!("cloudos-agents {VERSION}: {addr} → core {}", app.cloudd);
        // a loopback listener asks for the install key (loopback.rs); the unix socket below and another address do not;
        // every one of them stands behind the panel gate
        let r = match listener.local_addr() { Ok(local) => panelgate::tcp(router.clone(), &app, &gate, local), Err(_) => panelgate::tcp_unknown(router.clone(), &app, &gate) };
        handles.push(tokio::spawn(async move { axum::serve(listener, r).await }));
    }
    if handles.is_empty() { anyhow::bail!("none of the addresses {} could be taken", args.listen); }
    if let Some(path) = &args.socket {
        match bind_unix(path) {
            Ok(listener) => {
                tracing::info!("cloudos-agents {VERSION}: socket {}", path.display());
                // what comes through the socket is the edge's: the proxy shows the core the install key for it (loopback.rs)
                // — and the panel gate asks the core about each request first
                let r = panelgate::socket(router.clone(), &app, &gate);
                handles.push(tokio::spawn(async move { axum::serve(listener, r).await }));
            }
            Err(e) => tracing::warn!("not listening on the socket {}: {e:#}", path.display()),
        }
    }
    for h in handles { h.await??; }
    Ok(())
}

/// The route table of the service (a function: the tests bring it up in-process).
fn routes(app: Arc<App>) -> Router {
    Router::new()
        .route("/agents/api/health", get(api::health_route))
        .route("/agents/api/workspaces", get(api::workspaces))
        // the switch "wake on a message" of a workspace and the host's wake of it (botwake.rs)
        .route("/agents/api/workspaces/{ws}/wake", get(botwake::get_route).put(botwake::put_route))
        .route("/agents/api/hub", get(hub::ws))
        .route("/agents/api/inbox", get(api::inbox))
        .route("/agents/api/inbox/dismiss", axum::routing::post(watch::dismiss))
        // what the owner has read, one for all his devices (readmarks.rs)
        .route("/agents/api/read", get(readmarks::get).post(readmarks::post))
        .route("/agents/api/models", get(api::models))
        .route("/agents/api/settings", get(api::settings_get).put(api::settings_put))
        .route("/agents/api/prices/sync", axum::routing::post(prices::sync))
        // the MCP gateway: the registration at a server (mcpid.rs), the installation's sign-in, the grants and the owner's
        // save of a workspace list (mcpconn.rs)
        .route("/agents/api/mcp/identity", get(mcpid::list).post(mcpid::create))
        .route("/agents/api/mcp/connections", get(mcpconn::connections))
        .route("/agents/api/mcp/connection", get(mcpconn::connection))
        .route("/agents/api/mcp/connection/signin", axum::routing::post(mcpconn::sign_in_start).delete(mcpconn::sign_in_cancel))
        .route("/agents/api/mcp/connection/finish", axum::routing::post(mcpconn::sign_in_finish))
        .route("/agents/api/mcp/connection/signout", axum::routing::post(mcpconn::sign_out_route))
        .route("/agents/api/mcp/grants", get(mcpconn::grants_list))
        .route("/agents/api/mcp/workspaces/{ws}", axum::routing::put(mcpconn::save_workspace))
        // the installation's list of servers (mcpreg.rs): the list, a change, the checks, the paste parser
        .route("/agents/api/mcp/servers", get(mcpreg::list).post(mcpreg::create))
        .route("/agents/api/mcp/servers/{id}", axum::routing::put(mcpreg::update).delete(mcpreg::remove))
        .route("/agents/api/mcp/servers/{id}/check", axum::routing::post(mcpreg::check_one))
        .route("/agents/api/mcp/check", axum::routing::post(mcpreg::check_all))
        .route("/agents/api/mcp/parse", axum::routing::post(mcpreg::parse))
        .route("/agents/api/agents", get(routines::agents_list).post(routines::agents_create))
        .route("/agents/api/agents/{id}", axum::routing::put(routines::agents_update).delete(routines::agents_delete))
        .route("/agents/api/agents/{id}/run", axum::routing::post(routines::agent_run))
        .route("/agents/api/agents/{id}/mail", axum::routing::post(routines::agent_mail))
        .route("/agents/api/agents/draft", axum::routing::post(assist::draft))
        .route("/agents/api/skills", get(skills::list).post(skills::create))
        .route("/agents/api/skills/materialize", axum::routing::post(skills::materialize_api))
        .route("/agents/api/skills/{name}/accept", axum::routing::post(skills::accept))
        .route("/agents/api/skills/{name}", axum::routing::put(skills::update).delete(skills::delete))
        // workspace bots (bots.rs): records, the common chat, SOUL.md and MEMORY.md, avatar pictures (raw body up to
        // bots::AVATAR_BODY_MAX, the picture itself up to 512 KB) the rooms of the bots (roomapi.rs)
        .route("/agents/api/rooms", get(roomapi::list).post(roomapi::create))
        .route("/agents/api/rooms/{id}", get(roomapi::get).put(roomapi::save).delete(roomapi::delete))
        .route("/agents/api/rooms/{id}/messages", axum::routing::post(roomapi::message).layer(axum::extract::DefaultBodyLimit::max(botinbox::BODY_MAX)))
        .route("/agents/api/rooms/{id}/stop", axum::routing::post(roomapi::stop))
        .route("/agents/api/rooms/{id}/continue", axum::routing::post(roomapi::go_on))
        .route("/agents/api/rooms/{id}/files/{file}", get(roomapi::file))
        // (roomedit.rs, roomjobs.rs, uploads.rs)
        .route("/agents/api/rooms/{id}/anew", axum::routing::post(roomedit::anew))
        .route("/agents/api/rooms/{id}/jobs", get(roomjobs::list).post(roomjobs::create))
        .route("/agents/api/rooms/{id}/jobs/{n}", axum::routing::put(roomjobs::change).delete(roomjobs::remove))
        .route("/agents/api/rooms/{id}/jobs/{n}/run", axum::routing::post(roomjobs::run))
        .route("/agents/api/rooms/{id}/jobs/{n}/runs", get(roomjobs::runs))
        .route("/agents/api/uploads/free", axum::routing::post(uploads::free))
        .route("/agents/api/uploads/{id}", get(uploads::have).put(uploads::piece).delete(uploads::drop).layer(axum::extract::DefaultBodyLimit::max(uploads::PIECE_MAX)))
        // the files of a message in an ordinary chat (chatfiles.rs): brought by the uploads above, laid in the directory of the chat here
        .route("/agents/api/chats/{workspace}/{session}/files", axum::routing::post(chatfiles::lay))
        .route("/agents/api/bots", get(bots::list).post(bots::create))
        //  what is left of a bot of before under a name — said before a bot of that name is made
        .route("/agents/api/bots/left", get(bots::left))
        .route("/agents/api/bots/avatars", axum::routing::post(bots::avatar_upload).layer(axum::extract::DefaultBodyLimit::max(bots::AVATAR_BODY_MAX)))
        .route("/agents/api/bots/avatars/{hash}", get(bots::avatar))
        // the rows of the ledger of the bots' requests changed since a moment: what an app missed (botrequests.rs `changed`)
        .route("/agents/api/bots/requests", get(botrequests::changed))
        // (the edit's answer says what came of a new sign-in for the open conversations: botaccount.rs)
        .route("/agents/api/bots/{id}", axum::routing::put(botaccount::update).delete(bots::delete))
        .route("/agents/api/bots/{id}/chat", axum::routing::post(bots::chat))
        // the conversations the owner opens next to the common chat: open one, close one
        .route("/agents/api/bots/{id}/threads", axum::routing::post(bots::thread_open))
        .route("/agents/api/bots/{id}/threads/{session}", axum::routing::delete(bots::thread_close))
        // a bot's items (botitems.rs): the copy the service keeps of them — of a stopped workspace too —, one item with its
        // events from its workspace, the owner's close and the owner's answer to the bot's question
        .route("/agents/api/bots/{id}/items", get(botitems::list))
        .route("/agents/api/bots/{id}/items/{n}", get(botitems::one))
        .route("/agents/api/bots/{id}/items/{n}/close", axum::routing::post(botitems::close))
        .route("/agents/api/bots/{id}/items/{n}/answer", axum::routing::post(botitems::answer))
        // a bot's copies of a repository as its adapter looks at them now (botcopies.rs)
        .route("/agents/api/bots/{id}/copies", get(botcopies::list))
        // the ledger of a bot's requests to the host (botrequests.rs)
        .route("/agents/api/bots/{id}/requests", get(botrequests::list))
        // a bot's jobs (botjobs.rs): the list, the owner's job, a change, the removal, "Run now", the runs
        .route("/agents/api/bots/{id}/jobs", get(botjobs::list).post(botjobs::create))
        .route("/agents/api/bots/{id}/jobs/{job}", axum::routing::put(botjobs::update).delete(botjobs::remove))
        .route("/agents/api/bots/{id}/jobs/{job}/run", axum::routing::post(botjobs::run_now))
        .route("/agents/api/bots/{id}/jobs/{job}/runs", get(botjobs::runs))
        // the host's inbox (botinbox.rs): the owner's message to a bot's conversation — recorded first, delivered when the
        // workspace takes it —, the bot's records, "Retry" and "Remove" of what was not delivered
        .route("/agents/api/bots/{id}/inbox", get(botinbox::list).post(botinbox::send).layer(axum::extract::DefaultBodyLimit::max(botinbox::BODY_MAX)))
        .route("/agents/api/bots/{id}/inbox/{n}/{action}", axum::routing::post(botinbox::act))
        // a bot's "Pause", "Stop everything" and the owner's end of a wait (botpause.rs) the dialogue in the messengers (msgapi.rs): who
        // answers in a channel, the marks of a chat, an answer that did not go
        .route("/agents/api/notify/channels/{id}/bots/{bot}", axum::routing::put(msgapi::switch))
        .route("/agents/api/messengers/marks/{workspace}/{chat}", get(msgapi::marks))
        .route("/agents/api/messengers/words/{id}/again", axum::routing::post(msgapi::again))
        .route("/agents/api/bots/{id}/pause", axum::routing::post(botpause::pause))
        .route("/agents/api/bots/{id}/stop", axum::routing::post(botpause::stop))
        .route("/agents/api/bots/{id}/waits/{wait}/end", axum::routing::post(botpause::end_wait))
        .route("/agents/api/bots/{id}/memory", get(bots::memory_get).put(bots::memory_put))
        // a bot's memory and what it reads: agentd's routes through the core
        .route("/agents/api/bots/{id}/context", get(bots::context))
        .route("/agents/api/bots/{id}/texts/{name}", axum::routing::put(bots::text_put))
        .route("/agents/api/bots/{id}/history", get(bots::history))
        .route("/agents/api/bots/{id}/history/{ts}", get(bots::history_one))
        .route("/agents/api/bots/{id}/history/{ts}/restore", axum::routing::post(bots::history_restore))
        .route("/agents/api/bots/{id}/diary", get(bots::diary))
        .route("/agents/api/bots/{id}/proposals", get(bots::proposals).post(bots::proposal_add))
        .route("/agents/api/bots/{id}/proposals/{pid}/{action}", axum::routing::post(bots::proposal_decide))
        // the sleep: "Sort out now" and the owner's decision on a result that waits
        .route("/agents/api/bots/{id}/sleep", axum::routing::post(botsleep::sleep_now))
        .route("/agents/api/bots/{id}/sleep/{action}", axum::routing::post(botsleep::sleep_decide))
        .route("/agents/api/flows", get(flowapi::list).post(flowapi::create).layer(axum::extract::DefaultBodyLimit::max(flowapi::BODY_MAX)))
        .route("/agents/api/flows/{id}", get(flowapi::get).put(flowapi::save).delete(flowapi::delete).layer(axum::extract::DefaultBodyLimit::max(flowapi::BODY_MAX)))
        .route("/agents/api/flows/{id}/start", axum::routing::post(flowapi::start))
        .route("/agents/api/flows/{id}/hook", axum::routing::post(flowapi::hook_make))
        .route("/agents/api/flows/{id}/hook/key", axum::routing::post(flowapi::hook_key).delete(flowapi::hook_unsign))
        .route("/agents/api/flows/{id}/runs", get(flowapi::runs))
        .route("/agents/api/flows/{id}/runs/{n}", get(flowapi::run))
        .route("/agents/api/flows/{id}/runs/{n}/stop", axum::routing::post(flowapi::stop))
        .route("/agents/api/flows/{id}/runs/{n}/steps/{step}", get(flowapi::step))
        .route("/agents/api/flows/{id}/runs/{n}/steps/{step}/answer", axum::routing::post(flowapi::answer))
        .route("/agents/api/routines", get(routines::routines_list).post(routines::routines_create))
        .route("/agents/api/routines/{id}", axum::routing::put(routines::routines_update).delete(routines::routines_delete))
        .route("/agents/api/routines/{id}/run", axum::routing::post(routines::routine_run))
        .route("/agents/api/routines/{id}/token", axum::routing::post(routines::routine_token))
        .route("/agents/api/routines/{id}/signing", axum::routing::post(routines::routine_signing).delete(routines::routine_unsigning))
        .route("/agents/api/scheduled", get(scheduled::list).post(scheduled::create))
        .route("/agents/api/scheduled/{id}", axum::routing::delete(scheduled::delete))
        .route("/agents/api/runs", get(routines::runs_list))
        .route("/agents/api/runs/{id}", axum::routing::delete(routines::run_delete))
        .route("/agents/api/hooks/{token}", axum::routing::post(routines::hook_route))
        .route("/agents/api/chat", get(chat::status).post(chat::create))
        .route("/agents/api/chat/ensure", axum::routing::post(chat::ensure))
        .route("/agents/api/chat/{id}/move", axum::routing::post(chat::move_chat))
        // simple chat (simplechat.rs): routes and models, chats, the answer stream, attachments, incognito → history, to
        // advanced
        .route("/agents/api/chat/routes", get(simplechat::routes))
        .route("/agents/api/chat/presets", get(simplechat::presets_get).put(simplechat::presets_put))
        .route("/agents/api/chats", get(simplechat::list).post(simplechat::create))
        .route("/agents/api/chats/{id}", get(simplechat::get).put(simplechat::update).delete(simplechat::delete))
        .route("/agents/api/chats/{id}/messages", axum::routing::post(simplechat::send).layer(axum::extract::DefaultBodyLimit::max(simplechat::SEND_BODY_MAX)))
        .route("/agents/api/chats/{id}/stop", axum::routing::post(simplechat::stop))
        .route("/agents/api/chats/{id}/keep", axum::routing::post(simplechat::keep))
        .route("/agents/api/chats/{id}/handoff", axum::routing::post(simplechat::handoff))
        .route("/agents/api/chats/{id}/files/{file}", get(simplechat::file))
        .route("/agents/api/chats/{id}/export", get(search::chat_export))
        .route("/agents/api/search", get(search::search))
        // voice (voice.rs): dictation settings without keys exposed, key check, audio → text (body up to 25 MB)
        .route("/agents/api/voice", get(voice::get).put(voice::put))
        .route("/agents/api/voice/check", axum::routing::post(voice::check))
        .route("/agents/api/voice/voices", get(voice::voices))
        .route("/agents/api/voice/speak", axum::routing::post(voice::speak))
        .route("/agents/api/voice/transcribe", axum::routing::post(voice::transcribe).layer(axum::extract::DefaultBodyLimit::max(voice::MAX_AUDIO + 4096)))
        .route("/agents/api/voice/stream", get(voice_stream::stream))
        // conversations by voice with a chat (talk.rs): the switch and the limits; the socket of the page that talks
        .route("/agents/api/talk", get(talk::get).put(talk::put))
        .route("/agents/api/talk/{ws}/{session}", get(talk::call))
        .route("/agents/api/push", get(push::get))
        .route("/agents/api/push/subscribe", axum::routing::post(push::subscribe).delete(push::unsubscribe))
        .route("/agents/api/push/prefs", axum::routing::put(push::put_prefs))
        .route("/agents/api/push/test", axum::routing::post(push::test))
        // what of ours stands on a device, and what of it is over (notesover.rs)
        .route("/agents/api/push/notes", axum::routing::post(notesover::notes))
        // notification channels (channels.rs): channels with their secrets write-only, the Telegram handshake, bindings,
        // "send this message to a channel"
        .route("/agents/api/notify/channels", get(channels::list).post(channels::create))
        .route("/agents/api/notify/channels/{id}", axum::routing::put(channels::update).delete(channels::remove))
        .route("/agents/api/notify/channels/{id}/test", axum::routing::post(channels::test))
        .route("/agents/api/notify/channels/{id}/log", get(channels::log))
        .route("/agents/api/notify/channels/{id}/private", axum::routing::post(channels::to_private))
        .route("/agents/api/notify/telegram/begin", axum::routing::post(channels::tg_begin))
        .route("/agents/api/notify/telegram/find", axum::routing::post(channels::tg_find))
        .route("/agents/api/notify/slack/app", get(slack::made_by))
        .route("/agents/api/notify/slack/begin", axum::routing::post(slack::begin))
        .route("/agents/api/notify/slack/find", axum::routing::post(slack::find))
        .route("/agents/api/notify/slack/former", axum::routing::post(slack::former_seen))
        .route("/agents/api/notify/bindings", get(channels::bindings_list).post(channels::bind))
        .route("/agents/api/notify/bindings/{id}", axum::routing::delete(channels::unbind))
        .route("/agents/api/notify/share", axum::routing::post(channels::share))
        .route("/agents/share", axum::routing::post(share::receive).layer(axum::extract::DefaultBodyLimit::max(share::MAX_SHARE + 65536)))
        .route("/agents/api/share/{id}", get(share::take))
        .route("/agents/api/core/{*path}", any(proxy::core))
        // what the browsers report against the content policy of the page (csp.rs): reduced counters only
        .route(csp::REPORT_PATH, get(csp::list).post(csp::report).delete(csp::reset).layer(axum::extract::DefaultBodyLimit::max(csp::BODY_MAX)))
        .route("/", get(|| async { Redirect::permanent("/agents/") }))
        // The page links the root manifest (one app, two modes). On the main address that path is the Desktop's and never
        // comes here. On the separate address of "Agents" everything comes here: there the app is "Agents" alone, with the
        // manifest it always had.
        .route("/manifest.webmanifest", get(|| async { serve_ui("manifest.webmanifest") }))
        .route("/agents", get(|| async { Redirect::permanent("/agents/") }))
        .route("/agents/", get(ui_index))
        .route("/agents/{*path}", get(ui_file))
        .layer(axum::middleware::from_fn_with_state(app.clone(), i18n::heed))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(app)
}

/// A unix listener at `path`. The directory is only ever created, never removed or recreated: the edge container holds a
/// bind mount of it, and a recreated directory would leave the container with the old empty one. The socket file of the
/// previous process is replaced.
fn bind_unix(path: &std::path::Path) -> anyhow::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

async fn ui_index(State(app): AppRef, headers: HeaderMap) -> Response { ui_page(&app, &headers) }
async fn ui_file(State(app): AppRef, Path(path): Path<String>, headers: HeaderMap) -> Response {
    if path == "index.html" { return ui_page(&app, &headers); }
    if Ui::get(&path).is_some() { return serve_ui(&path); }
    // SPA: paths without an extension lead to the shell, the rest
    // — 404
    if path.rsplit('/').next().map(|n| n.contains('.')).unwrap_or(false) { return (StatusCode::NOT_FOUND, t!("no such file")).into_response(); }
    ui_page(&app, &headers)
}
/// The shell of the app, with its content policy (csp.rs) — the only answer that carries one.
fn ui_page(app: &App, headers: &HeaderMap) -> Response {
    let mut r = serve_ui("index.html");
    if r.status().is_success() { if let Some((name, value)) = csp::header_for(app, headers) { r.headers_mut().insert(name, value); } }
    r
}
fn serve_ui(path: &str) -> Response {
    match Ui::get(path) {
        Some(f) => {
            if let Some(m) = (path == "manifest.webmanifest").then(|| i18n::manifest(&f.data)).flatten() { return ([(header::CONTENT_TYPE, "application/manifest+json"), (header::CACHE_CONTROL, "no-cache")], m).into_response() }
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
            ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], f.data.into_owned()).into_response()
        }
        None => (StatusCode::NOT_FOUND, t!("no such file")).into_response(),
    }
}

/// API error: JSON with text; the core unavailable — 502, the rest — 500 (or an explicit
/// status).
pub struct ApiError(pub StatusCode, pub i18n::Said);
impl std::fmt::Debug for ApiError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{} {}", self.0.as_u16(), self.1) } }
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        let said = i18n::said(&e);
        // (by our own words: what another program has put into them may be "not found" or "invalid" too. The core has told its own by its number)
        let code = if i18n::WORDS.told(said.en(), "the core does not answer") { StatusCode::BAD_GATEWAY } else if i18n::WORDS.ours(&said, "not found") || said.en().contains("core 404: ") { StatusCode::NOT_FOUND } else if i18n::WORDS.ours(&said, "invalid") { StatusCode::BAD_REQUEST } else { StatusCode::INTERNAL_SERVER_ERROR };
        ApiError(code, said)
    }
}
impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self { ApiError(StatusCode::BAD_REQUEST, said!("invalid data: {e}").into()) }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = i18n::body(&self.1);
        // a 402 of the service is a refusal by a spending limit of the core: its word beside its words (botitems.rs `DayLimit`, which
        // names the limit too)
        if self.0 == StatusCode::PAYMENT_REQUIRED { body["code"] = serde_json::json!(botitems::SPENDING_STOP); }
        (self.0, axum::Json(body)).into_response()
    }
}

impl App {
    /// The address of `path` at the core — or a refusal before anything is sent: every way to the core goes through here,
    /// and a path built from what a workspace named may not leave the place it names (ids.rs `core_path_ok`).
    fn core_url(&self, path: &str) -> Result<String> {
        if !ids::core_path_ok(path) {
            tracing::warn!("a bad path to the core — the request was not sent: {:?}", path.chars().take(120).collect::<String>());
            anyhow::bail!(said!("a bad path to the core"));
        }
        Ok(format!("{}/api{path}", self.cloudd))
    }
    /// A request to the core at `path` (`/projects/…`, a query allowed): the path is judged first (`core_url`), and the
    /// request shows the install key (the core's loopback port answers only to it). Send it with `core_send`.
    pub(crate) fn core_request(&self, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder> {
        let url = reqwest::Url::parse(&self.core_url(path)?).context(said!("the core's address"))?;
        self.core_request_to(method, url)
    }
    /// A request to an address of the core its caller has already judged (the browser proxy has its own, stricter judge:
    /// proxy.rs `upstream`). The one place the install key is put on a request, and only for the core's own origin, on
    /// the client that follows no redirect (`core_http`): `self.http` talks to the price source, search, voice and push
    /// services, and none of them may see the key — so it is never a default header of a client.
    pub(crate) fn core_request_to(&self, method: reqwest::Method, url: reqwest::Url) -> Result<reqwest::RequestBuilder> { self.core_request_as(method, url, true) }
    /// The same, showing the key only when `keyed`: the proxy forwards a browser's request without it when the request did
    /// not show the key itself on the loopback port (loopback.rs `Came`) — the core then judges it by its own mode. Made
    /// with `core_http`, which follows no redirect.
    pub(crate) fn core_request_as(&self, method: reqwest::Method, url: reqwest::Url, keyed: bool) -> Result<reqwest::RequestBuilder> {
        if !self.at_core(&url) { anyhow::bail!(said!("not an address of the core")) }
        let r = self.core_http.request(method, url);
        // the core answers, and passes on to a workspace, in the language this is asked in
        let r = match i18n::header_now() { Some(l) => r.header(i18n::HEADER, l), None => r };
        Ok(match keyed.then(|| self.core_key(false)).flatten() { Some(k) => r.header(channels::INTERNAL_KEY_HEADER, k), None => r })
    }
    /// Send a request made by `core_request`. A 401 to a request that showed the key: the core may have been installed
    /// again with a new key — the key file is read once more and, when the key changed, the request goes once more. A
    /// redirect is not followed: the 3xx is the answer, which every caller takes for a failure (none is a success).
    pub(crate) async fn core_send(&self, req: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
        let again = req.try_clone();
        let (client, req) = req.build_split();
        let req = req?;
        let shown = req.headers().get(channels::INTERNAL_KEY_HEADER).cloned();
        let by_itself = !req.headers().contains_key(i18n::HEADER);
        let resp = client.execute(req).await?;
        if by_itself { i18n::told(self, resp.headers()); }
        if resp.status() != reqwest::StatusCode::UNAUTHORIZED { return Ok(resp) }
        let (Some(shown), Some(again)) = (shown, again) else { return Ok(resp) };
        match self.core_key(true) {
            Some(key) if key != shown => { let mut req = again.build()?; req.headers_mut().insert(channels::INTERNAL_KEY_HEADER, key); client.execute(req).await }
            _ => Ok(resp),
        }
    }
    /// A WebSocket to the core at `path`, judged and keyed as `core_request` is.
    pub(crate) async fn core_ws(&self, path: &str, config: Option<tokio_tungstenite::tungstenite::protocol::WebSocketConfig>) -> Result<CoreSocket> {
        let url = reqwest::Url::parse(&self.core_url(path)?).context(said!("the core's address"))?;
        self.core_ws_to(url, config).await
    }
    /// A WebSocket to an address of the core its caller has already judged (`http`/`ws` alike); the key and the one
    /// retry after a 401 as in `core_send`.
    pub(crate) async fn core_ws_to(&self, url: reqwest::Url, config: Option<tokio_tungstenite::tungstenite::protocol::WebSocketConfig>) -> Result<CoreSocket> { self.core_ws_as(url, config, true).await }
    /// The same, showing the key only when `keyed` (as `core_request_as`).
    pub(crate) async fn core_ws_as(&self, mut url: reqwest::Url, config: Option<tokio_tungstenite::tungstenite::protocol::WebSocketConfig>, keyed: bool) -> Result<CoreSocket> {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error};
        if !self.at_core(&url) { anyhow::bail!(said!("not an address of the core")) }
        let _ = url.set_scheme(if matches!(url.scheme(), "https" | "wss") { "wss" } else { "ws" });
        let mut key = keyed.then(|| self.core_key(false)).flatten();
        let mut retried = false;
        loop {
            let mut req = url.as_str().into_client_request()?;
            if let Some(k) = &key { req.headers_mut().insert(channels::INTERNAL_KEY_HEADER, k.clone()); }
            if let Some(l) = i18n::header_now() { req.headers_mut().insert(i18n::HEADER, l); }
            match tokio_tungstenite::connect_async_with_config(req, config, false).await {
                Ok((ws, _)) => return Ok(ws),
                Err(Error::Http(r)) if r.status() == reqwest::StatusCode::UNAUTHORIZED && key.is_some() && !retried => {
                    retried = true;
                    match self.core_key(true) { Some(k) if Some(&k) != key.as_ref() => key = Some(k), _ => anyhow::bail!(said!("core: 401 — the install key was not accepted")) }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    /// Whether `url` is at the core's own origin (a WebSocket address counts as its `http` twin).
    fn at_core(&self, url: &reqwest::Url) -> bool {
        let Ok(core) = reqwest::Url::parse(&self.cloudd) else { return false };
        let scheme = match url.scheme() { "ws" => "http", "wss" => "https", s => s };
        scheme == core.scheme() && url.host() == core.host() && url.port_or_known_default() == core.port_or_known_default() && url.username().is_empty() && url.password().is_none()
    }
    /// The install key as a header value marked sensitive (no Debug output prints it); None — the key file cannot be read
    /// (tests, development): the request goes without it, and that is told once.
    fn core_key(&self, fresh: bool) -> Option<reqwest::header::HeaderValue> {
        let key = channels::internal_key(self, fresh).and_then(|k| reqwest::header::HeaderValue::from_str(&k).ok());
        match key {
            Some(mut k) => { k.set_sensitive(true); Some(k) }
            None => {
                if !self.channels.key_missing_told.swap(true, std::sync::atomic::Ordering::Relaxed) { tracing::warn!("the install key was not read ({}) — the requests to the core go without it", self.channels.key_file.lock().unwrap().display()); }
                None
            }
        }
    }
    /// GET to the core with JSON parsing; core unavailability is a separate error (502
    /// outwards).
    pub async fn core_get(&self, path: &str) -> Result<serde_json::Value> {
        let r = self.core_send(self.core_request(reqwest::Method::GET, path)?.timeout(std::time::Duration::from_secs(20))).await.map_err(|e| anyhow::anyhow!(said!("the core does not answer: {e}")))?;
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| i18n::heard(&v)).unwrap_or_else(|| text.into());
            anyhow::bail!(said!("core {}: {}", status.as_u16(), msg));
        }
        Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
    }
    /// POST/DELETE to the core — by the same rules (JSON body, a core error —
    /// as text).
    pub async fn core_post(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value> { self.core_call(reqwest::Method::POST, path, Some(body)).await }
    pub async fn core_delete(&self, path: &str) -> Result<serde_json::Value> { self.core_call(reqwest::Method::DELETE, path, None).await }
    pub async fn core_call(&self, method: reqwest::Method, path: &str, body: Option<&serde_json::Value>) -> Result<serde_json::Value> {
        let mut req = self.core_request(method, path)?.timeout(std::time::Duration::from_secs(900));
        if let Some(b) = body { req = req.json(b); }
        let r = self.core_send(req).await.map_err(|e| anyhow::anyhow!(said!("the core does not answer: {e}")))?;
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| i18n::heard(&v)).unwrap_or_else(|| text.into());
            anyhow::bail!(said!("core {}: {}", status.as_u16(), msg));
        }
        Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
    }
}

pub type AppRef = State<Arc<App>>;
/// A WebSocket this service holds open to the core.
pub(crate) type CoreSocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
