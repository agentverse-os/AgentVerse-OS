//! The service's own views on top of the core API: workplaces (projects + sessions + terminals + today's usage), inbox
//! (everything waiting for a human), models (routes, usage by model over a period, prices, defaults, limits), settings.
use crate::{App, ApiError};
use anyhow::Result;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

type R = Result<Json<Value>, ApiError>;

/// "Inbox" asks the core for the pending requests of at most this many waiting conversations of a project in a pass (at
/// most `hub::LOOKUPS_AT_ONCE` of a project at a time, all within the budget of the pass: `hub::Pass`)
const WAITING_FETCH_MAX: usize = 50;

/// What this service knows beyond the one of before, for the app to show only what it can (`features` of the health): `thread_budget` — the budget of a bot's
/// conversations (`budget_thread_usd`, bots.rs). The record of a bot made before it has no such field, and a service of before passes an edit's unknown fields by
/// in silence (`update`), so the field itself cannot tell the app; a service of before has no `features`. `worker_engines` — the engines a bot gives work to
/// (bots.rs): the same way, a record of before has none. `bot_pause` — a bot's "Pause", "Stop everything" and the owner's end of a wait (botpause.rs): a service of
/// before has no such routes. `workspace_wake` — the host wakes a stopped workspace for the owner's word, the switch "wake on a message" of a workspace and `wake`
/// of its project (botwake.rs). `bot_account` — a new sign-in of a bot goes to the conversations it has open too, and the answer of the edit says what came of it
/// (`account_switch`, botaccount.rs). `bot_progress` — the hub's frame `bot_progress` with where a bot's workers stand, while an adapter that counts it
/// (`adapter.bot_progress` of its workspace) says it moved (botprogress.rs); `bot_copies` — `GET /bots/{id}/copies`, a bot's copies as its adapter looks at them
/// now (botcopies.rs). `bot_inbox` — the host's inbox of a bot's conversations, `GET`/`POST /bots/{id}/inbox` and "Retry", "Remove" (botinbox.rs): a service of
/// before has none, and no other word told the app of it. `bot_requests` — the host reads and decides the bots' requests (botrequests.rs): the switches of a bot's
/// record `requests_allowed`, its ledger `GET /bots/{id}/requests`, the push switch `bot_notify`. `avatar_beasts` — a bot's avatar may be one of the animals
/// ("Animals", `bt…` of bots.rs `FACES`): a service of before refuses such an avatar, so the app offers the set only when it is named. `bot_request_events`
/// — the hub's frame `bot_request` with a request's row of the ledger each time it comes in or changes what the owner sees of it (botrequests.rs `told`): the app
/// hears of a call and of the outcomes without reading the journals of the conversations; the ledger says where a call went (`via`) and the limits with what is
/// used of them (`limits`). With it a snapshot of the hub sent in place of the frames an app fell behind on is marked `lagged`, and `GET /bots/requests?since=<ms>`
/// gives back the rows of all the bots changed since then (botrequests.rs `changed`). `worker_any` — a bot's workers may run on any engine installed in its
/// workspace (bots.rs `worker_any`): a service of before passes the field by in silence, so the app shows the switch "Any installed engine" only when it is named.
/// `bot_templates` — a bot is made with its jobs and the name of its template in one request, and the service says what is left of a bot of before under a name
/// (bots.rs `create`, `left`): a service of before would pass the jobs by in silence, so the app opens "Bot templates" only when it is named. `engine_switch` — a
/// chat changes its engine in place: a bot's new engine keeps its chats, and the answer of the edit says what became of the main one (`engine_switch`,
/// botaccount.rs `EngineSwitch`); a service of before starts the main chat anew and closes the others. Whether a workspace can is its adapter's word
/// (`adapter.engine_switch`, `caps.engine_switch`). `chat_files` — a message in any chat of a workspace takes files of any kind (chatfiles.rs): with a service of
/// before the app's field takes pictures alone. `flow_rounds`, `flow_bots`, `flow_starts` — in a workflow an arrow may lead back, a bot may be a step, an event or
/// a web address may start it (flowrun.rs, flowbot.rs, flowstart.rs): a service of before refuses such a scheme, so the app offers none of it. `read_marks` — what
/// the owner has read is one for all his devices (readmarks.rs): the hub greets a page with what is new and says what changes (`read`), `GET`/`POST /read`; and the
/// devices hear that a notification of theirs is over (notesover.rs: `notes_over`, `POST /push/notes`). With a service of before the app shows no number, and a
/// room is read on each device by itself. `bot_slack` — the owner talks with his bots in an app of Slack of his own (slack.rs): with a service of before the page
/// has no word of it.
pub const FEATURES: [&str; 24] = ["thread_budget", "worker_engines", "bot_pause", "workspace_wake", "bot_account", "bot_progress", "bot_copies", "bot_inbox", "bot_requests", "bot_jobs", "avatar_beasts", "bot_request_events", "worker_any", "bot_templates", "engine_switch", "flows", "bot_rooms", "chat_files", "bot_messengers", "flow_rounds", "flow_bots", "flow_starts", "read_marks", "bot_slack"];

/// The parts of the second step of the rooms, each named once its module says that it is there: `room_edit` — bots come and go, name, instructions, "Start over",
/// the search in the feed; `room_jobs` — the schedule; `room_files` — files of any kind, both ways. What is not named the page does not show.
pub const ROOM_PARTS: [(&str, bool); 3] = [("room_edit", crate::roomedit::READY), ("room_jobs", crate::roomjobs::READY), ("room_files", crate::roomfiles::READY)];

/// What `features` says now: `bot_requests` — and `bot_jobs`, `bot_request_events` with it — only while the core passes the route of
/// the bots' requests (botrequests.rs `core_passes`).
fn features(app: &App) -> Vec<&'static str> { FEATURES.iter().copied().chain(ROOM_PARTS.iter().filter(|p| p.1).map(|p| p.0)).filter(|f| !matches!(*f, "bot_requests" | "bot_jobs" | "bot_request_events") || crate::botrequests::core_passes(app)).collect() }

/// The health route (`loopback::HEALTH`): public — the probes use it — but with the panel login on, a caller without a
/// session hears only that the service is alive; the rest names the core's version, the counters, what the app can do
/// (panelgate.rs).
pub async fn health_route(state: State<Arc<App>>, who: Option<axum::Extension<crate::panelgate::Who>>) -> Json<Value> {
    if crate::panelgate::stranger(who.as_ref().map(|w| &w.0)) { return Json(json!({ "ok": true, "login": "required" })) }
    health(state).await
}

pub async fn health(State(app): State<Arc<App>>) -> Json<Value> {
    let core = app.core_get("/status").await;
    let derived = { let (i, c) = app.hub.derived(); json!({ "inbox": !i.is_null(), "chat": !c.is_null() }) };
    // the install key on the loopback port (loopback.rs): the mode, and how many requests came there without it
    Json(json!({ "ok": true, "version": crate::VERSION, "cloudd": core.is_ok(), "cloudd_version": core.ok().and_then(|v| v.get("version").cloned()), "hub_subscriptions": app.hub.subscribed(), "hub_derived": derived, "loopback": app.loopback.status(), "features": features(&app) }))
}

/// Project with live sessions and terminals (from agentd through the core) and today's
/// usage.
pub struct Collected { pub projects: Vec<Value>, pub today: Value }

pub async fn collect(app: &App) -> Result<Collected> {
    // service projects (scratch) too: their sessions are needed by "Inbox" and Thread, while the "Workplaces" tree hides
    // them by `hidden`
    let projects = app.core_get("/projects?all=1").await?;
    // (the adapters of the workspaces the core no longer has are forgotten: botadapter.rs — only by a list it gave)
    if let Some(list) = projects.as_array() { crate::botadapter::only(app, &list.iter().filter_map(|p| p.get("name")?.as_str()).collect::<Vec<_>>()); }
    let projects = projects.as_array().cloned().unwrap_or_default();
    let usage = app.core_get("/usage?days=1").await.unwrap_or(json!({}));
    // the core's memory watch settings: the "long command" threshold per project
    let pressure = app.core_get("/system/pressure").await.unwrap_or(json!({}));
    let by_project: HashMap<String, f64> = usage.get("by_project").and_then(|b| b.as_array()).map(|a| a.iter().filter_map(|b| Some((b.get("key")?.as_str()?.to_string(), b.get("cost_usd")?.as_f64()?))).collect()).unwrap_or_default();
    let running: Vec<String> = projects.iter().filter(|p| p.pointer("/workspace/status").and_then(|s| s.as_str()) == Some("running")).filter_map(|p| p.get("name")?.as_str().map(str::to_string)).collect();
    let fetched = join_all(running.iter().map(|name| async move {
        let s = app.core_get(&format!("/projects/{name}/sessions")).await;
        let p = app.core_get(&format!("/projects/{name}/ptys")).await;
        (name.clone(), s, p)
    })).await;
    let mut live: HashMap<String, (bool, Value, Value)> = HashMap::new();
    for (name, s, p) in fetched {
        let reachable = s.is_ok();
        // the lists are the workspace's word, as in its snapshots: the same door as the hub's
        let (sessions, ptys) = match crate::hub::admit_lists(&app.hub, &name, s.ok(), p.ok(), 0) { Some(l) => (Value::Array(l.sessions), Value::Array(l.ptys)), None => (json!([]), json!([])) };
        live.insert(name, (reachable, sessions, ptys));
    }
    // engine catalog version — from hub snapshots (agentd puts it into the registry snapshot; the core REST
    // does not return it)
    let hub_v: HashMap<String, Value> = app.hub.engines_versions();
    let now = chrono::Utc::now().timestamp_millis();
    let out = projects.iter().map(|p| {
        let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
        let (reachable, sessions, ptys) = live.get(&name).cloned().unwrap_or((false, json!([]), json!([])));
        json!({
            "name": name, "description": p.pointer("/spec/description"), "status": p.pointer("/workspace/status").cloned().unwrap_or(json!("none")),
            "apps": p.pointer("/workspace/apps").cloned().unwrap_or(json!([])), "reachable": reachable, "cost_today": by_project.get(&name).copied().unwrap_or(0.0),
            "sessions": sessions, "ptys": ptys, "agents": p.get("agents").cloned(), "hidden": p.pointer("/spec/hidden").and_then(|h| h.as_bool()).unwrap_or(false),
            "engines_v": hub_v.get(&name).cloned().unwrap_or(json!(0)),
            // an owner's server: kind host, the address and the probe status for the row
            "kind": p.get("kind").cloned().unwrap_or(json!("workspace")), "addr": p.pointer("/workspace/ip").cloned().unwrap_or(Value::Null), "host_status": p.pointer("/workspace/agent_status").cloned().unwrap_or(Value::Null),
            // memory of the running workspace as the core's pressure watch sees it: used/limit, state, the last action
            "memory": p.pointer("/workspace/memory").cloned().unwrap_or(Value::Null), "long_turn_secs": crate::watch::long_secs(&pressure, &name),
            // the host's wake of it (botwake.rs): the switch "wake on a message" and a wake under way or held
            "wake": crate::botwake::public_of(app, &name, now),
            // what its adapter can, as the service saw it last — a stopped workspace's too (botadapter.rs); `progress: false` — the
            // core does not pass the route of the workers' progress: no frames of it (botprogress.rs `followed`)
            "adapter": crate::botadapter::of(app, &name), "progress": crate::botprogress::followed(app, &name),
            // what tells this workspace from one deleted and made anew under its name: a digest of the core's id of it
            // (mcpreg.rs; null — the core says none)
            "ws_gen": p.pointer("/workspace/id").and_then(|i| i.as_str()).and_then(crate::mcpreg::gen_of_id),
        })
    }).collect();
    Ok(Collected { projects: out, today: usage.get("total").cloned().unwrap_or(json!({ "cost_usd": 0.0, "turns": 0 })) })
}

pub async fn workspaces(State(app): State<Arc<App>>) -> R {
    let c = collect(&app).await?;
    Ok(Json(json!({ "projects": c.projects, "today": c.today })))
}

/// Inbox: pending decisions (with the request body from agentd), failed, finished with a
/// result.
pub async fn inbox(State(app): State<Arc<App>>) -> R {
    // on a sick server the projects may be what cannot be listed (Coder hangs, the core does not answer), and a press on a push about it would
    // lead to an error alone: then its cards go with what the hub holds, after a restart nothing. In 10 s: `core_get` waits for 20, and by
    // then the app has given up
    let c = if crate::troubles::cards(&app).is_empty() { collect(&app).await? } else {
        match tokio::time::timeout(std::time::Duration::from_secs(10), collect(&app)).await {
            Ok(Ok(c)) => c,
            _ => { let held = app.hub.snapshot(); Collected { projects: held["projects"].as_array().cloned().unwrap_or_default(), today: held["today"].clone() } }
        }
    };
    Ok(Json(inbox_from(&app, &c.projects, &c.today).await))
}

/// "Inbox" from the project list (a hub snapshot or a fresh `collect`): the bodies of pending
/// requests are at the core
pub async fn inbox_from(app: &App, projects: &[Value], today: &Value) -> Value {
    let mut waiting = Vec::new(); let mut failed = Vec::new(); let mut done = Vec::new();
    let mut pending_fetch = Vec::new();
    // the conversations the bots' records name — each bot's chat and the ones open next to it, by workspace —, read once,
    // when a conversation asleep is met: one asleep is not finished while its bot's record names it
    let mut named: Option<std::collections::HashSet<(String, String)>> = None;
    let mut named_by_a_bot = |project: &str, id: &str| named.get_or_insert_with(|| crate::bots::all(app).into_iter().flat_map(|b| b.chat_session.clone().into_iter().chain(b.threads.iter().map(|t| t.session.clone())).map(|s| (b.workspace.clone(), s)).collect::<Vec<_>>()).collect()).contains(&(project.to_string(), id.to_string()));
    for p in projects {
        let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
        for s in p.get("sessions").and_then(|s| s.as_array()).cloned().unwrap_or_default() {
            match s.get("status").and_then(|x| x.as_str()).unwrap_or("") {
                // (a bot's chat of a room: what went wrong there the room's feed says — roomrun.rs)
                "error" | "exited" if s.get("room").is_some() => {}
                "waiting" => pending_fetch.push((name.clone(), s)),
                // (a step of a workflow is in the group of its own: flowapi.rs `cards`)
                "error" | "exited" if s.get("flow").is_some() => {}
                "error" => failed.push(json!({ "project": name, "session": s })),
                // (at rest with its process, and the answer does not come: a restart of the adapter cut the turn, and nothing has been said since. A room and a
                // workflow say themselves what became of theirs)
                "idle" if crate::hub::cut(&s) && s.get("room").is_none() && s.get("flow").is_none() => failed.push(json!({ "project": name, "session": s })),
                // in terminal mode (`tui`) the conversation continues in the TUI — that is not
                // "finished"; nor is a bot's conversation whose process agentd stopped at rest (`asleep`): its next message
                // or event starts it again — while its bot's record names it; one the owner has closed, a former chat, one of
                // a bot deleted is finished, whatever its record still says
                "exited" => {
                    let asleep = s.get("asleep").and_then(|a| a.as_bool()) == Some(true) && named_by_a_bot(&name, s.get("id").and_then(|i| i.as_str()).unwrap_or(""));
                    if s.get("tui").and_then(|t| t.as_str()).is_none() && !asleep && s.get("last_text").and_then(|t| t.as_str()).map(|t| !t.is_empty()).unwrap_or(false) { done.push(json!({ "project": name, "session": s })); }
                }
                // "ready" but with background tasks — still working, does not go to "Inbox"
                _ => {}
            }
        }
    }
    // memory watch: what it did last in each workspace, and turns silent for hours
    let (dismissed, now) = (crate::watch::dismissed(&app.store), crate::watch::now_secs());
    let memory = crate::watch::memory_cards(projects, &dismissed, now);
    // what is asked of the core about the conversations — the bodies of pending requests, the commands of long turns —
    // is asked in one pass: per project a few at a time, all of it within the budget of the pass (hub.rs `Pass`)
    let pass = crate::hub::Pass::new(&app.hub);
    let (details, long) = tokio::join!(pending_of(app, &pending_fetch, &pass), crate::watch::long_cards(app, projects, &dismissed, now, &pass));
    pass.end(&app.hub);
    for ((name, s), pend) in pending_fetch.into_iter().zip(details) {
        waiting.push(json!({ "project": name, "session": s, "pending": pend.unwrap_or(json!([])) }));
    }
    let created = |v: &Value| v.pointer("/session/created_at").and_then(|c| c.as_u64()).unwrap_or(0);
    done.sort_by(|a, b| created(b).cmp(&created(a)));
    done.truncate(20);
    // the bots' questions to the owner (botitems.rs): from what the service keeps in memory of the copies — of a stopped
    // workspace's bots too
    let asks = crate::botitems::asks_of(app, projects);
    // … but for those the owner has answered and whose answer waits in the host's inbox for its workspace (botinbox.rs); and
    // what the host's inbox did not deliver, a card each until the owner removes it or sends it again
    let asks = crate::botinbox::unanswered(app, asks);
    let undelivered = crate::botinbox::undelivered(app, projects);
    // … and the troubles of the server itself: no snapshot or copy, a pool that fills up, an update that did not go (troubles.rs)
    let server = crate::troubles::cards(app);
    // … and the steps of the workflows that wait for the owner or fell (flowapi.rs)
    let flows = crate::flowapi::cards(app);
    json!({ "waiting": waiting, "failed": failed, "done": done, "memory": memory, "long": long, "asks": asks, "undelivered": undelivered, "server": server, "flows": flows, "rooms": crate::roomapi::cards(app), "today": today })
}

/// The pending requests of the waiting conversations, in their order; None — not known. They are at the core, which is
/// asked only when the conversation's pending count or last activity changed since the hub kept what it said (the
/// recompute runs on every hub delta; the cache is the hub's, by project and conversation, for a minute). How many is the
/// workspace's word: at most WAITING_FETCH_MAX conversations of a project are asked about in a pass, none of a project
/// left to the cache, none whose id is not plain.
async fn pending_of(app: &App, waiting: &[(String, Value)], pass: &crate::hub::Pass) -> Vec<Option<Value>> {
    let mut per_project: HashMap<&str, usize> = HashMap::new();
    let jobs: Vec<_> = waiting.iter().map(|(name, s)| {
        let n = per_project.entry(name.as_str()).or_insert(0);
        *n += 1;
        let id = s.get("id").and_then(|i| i.as_str()).unwrap_or("");
        let ask = *n <= WAITING_FETCH_MAX && crate::ids::plain_id(id);
        let stamp = (s.get("pending").and_then(|v| v.as_u64()).unwrap_or(0), s.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0), s.get("last_seq").and_then(|v| v.as_u64()).unwrap_or(0));
        async move {
            if let Some((st, v)) = app.hub.pending.get(name, id) { if st == stamp { return Some(v) } }
            if !ask || app.hub.is_slow(name) { return None }
            let path = format!("/projects/{name}/sessions/{id}");
            let v = pass.ask(name, app.core_get(&path)).await?.ok().and_then(|v| v.get("pending").cloned());
            if let Some(v) = &v { app.hub.pending.put(name, id, (stamp, v.clone())); }
            v
        }
    }).collect();
    join_all(jobs).await
}

#[derive(Deserialize)]
pub struct Days { #[serde(default = "d1")] pub days: u32 }
fn d1() -> u32 { 1 }

fn agent_of(model: &str) -> &'static str {
    let m = model.to_ascii_lowercase();
    if m.starts_with("claude") { "Claude" } else if m.starts_with("gpt") || m.starts_with("o1") || m.starts_with("o3") || m.contains("codex") { "Codex" } else { "—" }
}

fn default_prices() -> Value { crate::prices::default_prices() }

/// What the settings do not say, filled in.
fn with_defaults(mut s: Value) -> Value {
    if s.get("prices").map(|p| !p.is_object()).unwrap_or(true) { s["prices"] = default_prices(); }
    if s.get("defaults").map(|p| !p.is_object()).unwrap_or(true) { s["defaults"] = json!({ "claude": "", "codex": "" }); }
    if s.get("limits").map(|p| !p.is_array()).unwrap_or(true) { s["limits"] = json!([]); }
    if !s.get("mail_paused").map(|p| p.is_boolean()).unwrap_or(false) { s["mail_paused"] = json!(false); }
    // simple chat: the default route and model, search (searxng | brave | tavily | none)
    if !s.get("chat").map(|c| c.is_object()).unwrap_or(false) { s["chat"] = json!({ "route": "", "model": "", "search": { "kind": "none", "url": "", "key": "" } }); }
    s
}
/// The settings, strictly: a record that does not read — no JSON, or no object — is an error. Taken for "no settings", it would be
/// written over with the defaults by the next save, and the core would be told there are no spending limits.
pub fn settings_of(app: &App) -> Result<Value> { Ok(with_defaults(Value::Object(app.store.read_kv("settings")?.unwrap_or_default()))) }
/// Whole settings (with defaults) — for modules that need several keys. A record that does not read counts as none here, the built-in
/// price table included: without it every budget in dollars would count nothing.
pub fn settings_value(app: &App) -> Value { settings_of(app).unwrap_or_else(|_| with_defaults(json!({}))) }
/// Boolean settings flag (e.g. `mail_paused` — agent mail is paused).
pub fn settings_flag(app: &App, key: &str) -> bool { settings_of(app).ok().and_then(|s| s.get(key).and_then(|v| v.as_bool())).unwrap_or(false) }

pub async fn settings_get(State(app): State<Arc<App>>) -> R { let mut s = settings_of(&app)?; s["prices"] = crate::prices::read(s["prices"].take()); Ok(Json(s)) }
pub async fn settings_put(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Result<StatusCode, ApiError> {
    if !body.is_object() { return Err(ApiError(StatusCode::BAD_REQUEST, said!("the settings must be an object {{prices, defaults, limits}}").into())); }
    // the owner's time zone (routine schedules run on it): an IANA name the service knows, or empty to go back to the
    // server's own clock. An unknown name would leave the schedules on the server clock while the settings said otherwise
    let zone = body.get("timezone").map(|z| z.as_str().unwrap_or("").trim().to_string());
    if let Some(z) = zone.as_deref().filter(|z| !z.is_empty()) {
        if z.parse::<chrono_tz::Tz>().is_err() { return Err(ApiError(StatusCode::BAD_REQUEST, said!("unknown time zone: {z}").into())); }
    }
    // the installation's name at external services (mcpid.rs): short plain text, or empty for the product's name. A
    // service shows it next to a person's name, so nothing else gets in
    let brand = match body.get("brand") { Some(b) => Some(crate::mcpid::clean_brand(b).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.into()))?), None => None };
    // the switch "Connect to services as …": a boolean; a change is laid out into the granted workspaces
    let switch = body.get(crate::mcpconn::SETTING).map(|v| v.as_bool().ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, said!("mcp_brand must be true or false").into()))).transpose()?;
    let switched = switch.map(|on| on != crate::mcpconn::master_on(&app)).unwrap_or(false);
    let mut cur = settings_of(&app)?;
    for (k, v) in body.as_object().unwrap() { if k != "timezone" && k != "brand" { cur[k] = v.clone(); } }
    match zone.as_deref() { Some("") => { if let Some(o) = cur.as_object_mut() { o.remove("timezone"); } } Some(z) => cur["timezone"] = json!(z), None => {} }
    match brand { Some(None) => { if let Some(o) = cur.as_object_mut() { o.remove("brand"); } } Some(Some(b)) => cur["brand"] = json!(b), None => {} }
    app.store.put_kv("settings", &cur)?;
    if switched { let a = app.clone(); tokio::spawn(async move { crate::mcpconn::sync_switch(&a, None).await; }); }
    // spending limits are applied by the core: mirror on every save
    if body.get("limits").is_some() {
        mirror_budgets(&app).await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, said!("the limits are saved, but the core did not accept them: {e:#}").into()))?;
        app.hub.limits_changed(cur.get("limits").cloned().unwrap_or(json!([])));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `settings.limits` → the core's `PUT /api/agents/budgets` (on save and at service start)
pub async fn mirror_budgets(app: &App) -> anyhow::Result<()> {
    let limits = settings_of(app)?.get("limits").cloned().unwrap_or(json!([]));
    let list: Vec<Value> = limits.as_array().cloned().unwrap_or_default().into_iter().filter_map(|l| {
        let scope = l.get("scope")?.as_str()?.trim().to_string(); if scope.is_empty() { return None }
        Some(json!({ "scope": scope, "per_day": l.get("per_day").and_then(|v| v.as_f64()).unwrap_or(0.0), "action": if l.get("action").and_then(|a| a.as_str()) == Some("stop") { "stop" } else { "warn" } }))
    }).collect();
    app.core_call(reqwest::Method::PUT, "/agents/budgets", Some(&json!(list))).await.map(|_| ())
}

/// Models: routes (gate + core accounts), usage by model over a period from the expense ledger, prices, defaults,
/// limits.
pub async fn models(State(app): State<Arc<App>>, Query(q): Query<Days>) -> R {
    let days = q.days.clamp(1, 365);
    let usage = app.core_get(&format!("/usage?days={days}")).await.unwrap_or(json!({}));
    let accounts = app.core_get("/accounts").await.unwrap_or(json!({ "accounts": [], "defaults": {} }));
    let settings = settings_of(&app)?;
    let prices = crate::prices::read(settings.get("prices").cloned().unwrap_or(json!({})));
    let mut routes = vec![json!({ "id": "gate", "kind": "gate", "name": t!("project gate"), "sub": t!("llm grant · LLM proxy"), "health": "ok" })];
    for a in accounts.get("accounts").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        let kind = match a.get("kind").and_then(|k| k.as_str()).unwrap_or("") { "subscription" => t!("subscription"), "proxy" => t!("proxy"), "api_key" => t!("key"), other => other };
        routes.push(json!({ "id": a.get("id"), "kind": kind, "name": a.get("label"), "sub": a.get("imported_from").and_then(|i| i.as_str()).map(|s| t!("from workspace {s}")).unwrap_or_else(|| a.get("provider").and_then(|p| p.as_str()).unwrap_or("").to_string()), "provider": a.get("provider"), "health": "unknown" }));
    }
    let mut models: Vec<Value> = usage.get("by_model").and_then(|m| m.as_array()).cloned().unwrap_or_default().into_iter().map(|b| {
        let id = b.get("key").and_then(|k| k.as_str()).unwrap_or("").to_string();
        // (the live voice of the gate is sold by the minute: its minutes and the price of one, talk.rs)
        if id == crate::talk::LIVE_MODEL { return json!({ "id": id, "agent": "—", "turns": b.get("turns"), "input": 0, "output": 0, "cache_read": 0, "cache_create": 0, "cost_usd": b.get("cost_usd"), "price": { "note": "$0.05 / min" },
            "minutes": (b.get("cost_usd").and_then(|c| c.as_f64()).unwrap_or(0.0) / crate::talk::LIVE_MINUTE * 10.0).round() / 10.0 }) }
        json!({ "id": id, "agent": agent_of(&id), "turns": b.get("turns"), "input": b.get("input"), "output": b.get("output"), "cache_read": b.get("cache_read"), "cache_create": b.get("cache_create"), "cost_usd": b.get("cost_usd"), "price": prices.get(&id).or_else(|| prices.get(&crate::prices::base_id(&id))) })
    }).collect();
    for (id, price) in prices.as_object().map(|o| o.iter().collect::<Vec<_>>()).unwrap_or_default() {
        if !models.iter().any(|m| m.get("id").and_then(|i| i.as_str()) == Some(id.as_str())) {
            models.push(json!({ "id": id, "agent": agent_of(id), "turns": 0, "input": 0, "output": 0, "cache_read": 0, "cache_create": 0, "cost_usd": 0.0, "price": price }));
        }
    }
    Ok(Json(json!({
        "period_days": days, "total": usage.get("total").cloned().unwrap_or(json!({})), "by_day": usage.get("by_day").cloned().unwrap_or(json!([])), "by_project": usage.get("by_project").cloned().unwrap_or(json!([])),
        "routes": routes, "models": models, "defaults": settings.get("defaults"), "limits": settings.get("limits"), "project_defaults": accounts.get("defaults"), "prices_sync": settings.get("prices_sync"),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agent_by_model_name() {
        assert_eq!(agent_of("claude-fable-5-1"), "Claude");
        assert_eq!(agent_of("gpt-6-astra"), "Codex");
        assert_eq!(agent_of("gpt-oss-120b-medium"), "Codex");
        assert_eq!(agent_of("kimi-k3"), "—");
    }

    /// What the owner entered and the store cannot read is not "nothing": every route that changes such a record or shows it refuses —
    /// before anything is saved, in this list or in the other one the operation is about, and before anything is asked of the core —, in
    /// words that name the record and quote nothing of it, and the text stays byte for byte. Both ways a record may not read: no JSON, and
    /// JSON of another shape.
    #[tokio::test]
    async fn a_record_that_does_not_read_is_never_written_over() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        crate::ids::tests::give_key(&app, &dir, crate::ids::tests::TEST_KEY);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}/agents/api", l.local_addr().unwrap());
        { let r = crate::routes(app.clone()); tokio::spawn(async move { axum::serve(l, r).await.unwrap(); }); }
        let good = [("agents", json!([{ "id": "ag", "name": "Tester", "workspace": "ws", "skills": ["x"] }])), ("routines", json!([{ "id": "rt", "name": "Night", "agent": "ag", "prompt": "p", "token": "rt_hook", "trigger": { "kind": "webhook" } }])),
            ("skills", json!([{ "name": "x", "body": "b", "source": "agent:ag" }])), ("notify.channels", json!([{ "id": "ch", "kind": "webhook", "name": "hook" }])), ("notify.bindings", json!([{ "id": "nb", "channel": "ch", "scope": "all" }])),
            ("settings", json!({ "timezone": "Asia/Dubai" })), ("voice", json!({ "provider": "elevenlabs" })), ("chat.presets", json!([{ "id": "p", "name": "n", "text": "t" }])), ("mcp_identity", json!({})), ("push.vapid", serde_json::to_value(crate::push::vapid(&app.store).unwrap()).unwrap())];
        let agent = json!({ "name": "New", "workspace": "ws" });
        let routine = json!({ "name": "New", "agent": "ag", "prompt": "p", "trigger": { "kind": "manual" } });
        let hook = json!({ "kind": "webhook", "url": "http://10.0.0.5/in", "internal": true });
        let bind = json!({ "channel": "ch", "scope": "all", "content": "full" });
        let calls: Vec<(&str, Vec<(&str, &str, Value)>)> = vec![
            ("agents", vec![("GET", "/agents", json!(null)), ("POST", "/agents", agent.clone()), ("PUT", "/agents/ag", json!({ "name": "n" })), ("DELETE", "/agents/ag", json!(null)), ("POST", "/agents/ag/run", json!({ "prompt": "p" })), ("POST", "/agents/ag/mail", json!({ "text": "t" })),
                ("POST", "/routines", routine.clone()), ("PUT", "/routines/rt", json!({ "name": "n" })), ("POST", "/routines/rt/run", json!({})), ("DELETE", "/skills/x", json!(null))]),
            ("routines", vec![("GET", "/routines", json!(null)), ("POST", "/routines", routine), ("PUT", "/routines/rt", json!({ "name": "n" })), ("DELETE", "/routines/rt", json!(null)), ("POST", "/routines/rt/token", json!({})), ("POST", "/routines/rt/signing", json!({})), ("DELETE", "/routines/rt/signing", json!(null)),
                ("POST", "/routines/rt/run", json!({})), ("POST", "/hooks/rt_hook", json!({})), ("DELETE", "/agents/ag", json!(null))]),
            ("skills", vec![("GET", "/skills", json!(null)), ("POST", "/skills", json!({ "name": "y", "body": "b" })), ("PUT", "/skills/x", json!({ "body": "b2" })), ("POST", "/skills/x/accept", json!({})), ("DELETE", "/skills/x", json!(null)), ("POST", "/skills/materialize", json!({ "project": "ws", "names": ["x"] }))]),
            ("notify.channels", vec![("GET", "/notify/channels", json!(null)), ("POST", "/notify/channels", hook), ("PUT", "/notify/channels/ch", json!({ "name": "n", "url": "http://10.0.0.5/in2", "internal": true })), ("DELETE", "/notify/channels/ch", json!(null)), ("POST", "/notify/channels/ch/test", json!({})),
                ("POST", "/notify/bindings", bind.clone()), ("POST", "/notify/share", json!({ "channel": "ch", "project": "ws", "session": "s1", "seq": 1 }))]),
            ("notify.bindings", vec![("GET", "/notify/channels", json!(null)), ("GET", "/notify/bindings", json!(null)), ("POST", "/notify/bindings", bind), ("DELETE", "/notify/bindings/nb", json!(null)), ("DELETE", "/notify/channels/ch", json!(null))]),
            ("settings", vec![("GET", "/settings", json!(null)), ("PUT", "/settings", json!({ "timezone": "Europe/Berlin" })), ("GET", "/models", json!(null)), ("POST", "/prices/sync", json!({}))]),
            ("voice", vec![("PUT", "/voice", json!({ "language": "ru" }))]),
            ("chat.presets", vec![("GET", "/chat/presets", json!(null)), ("PUT", "/chat/presets", json!({ "presets": [{ "name": "n", "text": "t" }] }))]),
            ("mcp_identity", vec![("POST", "/mcp/identity", json!({ "url": "https://mcp.example.com/mcp" })), ("POST", "/mcp/identity", json!({ "url": "https://mcp.example.com/mcp", "renew": true })), ("POST", "/mcp/connection/signin", json!({ "url": "https://mcp.example.com/mcp" })), ("POST", "/mcp/connection/finish", json!({ "url": "https://mcp.example.com/mcp", "address": "x" }))]),
            ("push.vapid", vec![("GET", "/push", json!(null))]),
        ];
        let http = reqwest::Client::new();
        let texts = || good.iter().map(|(k, _)| app.store.kv_text(k)).collect::<Vec<_>>();
        for (key, calls) in &calls {
            // (a text where a list or an object should be: the words of serde quote it whole)
            for text in ["{\"was\": [{\"token\": \"sk-INVENTED", "\"sk-INVENTED\""] {
                for (k, v) in &good { app.store.put_kv(k, v).unwrap(); }
                app.store.put_text(key, text);
                let before = texts();
                for (m, path, body) in calls {
                    let mut r = http.request(m.parse().unwrap(), format!("{api}{path}"));
                    if !body.is_null() { r = r.json(body); }
                    let r = r.send().await.unwrap();
                    let (st, v) = (r.status().as_u16(), r.json::<Value>().await.unwrap_or_default());
                    let said = v["error"].as_str().unwrap_or("");
                    assert!(st == 500 && said.contains("in the storage cannot be read") && said.contains(&format!("record {key}")) && !said.contains("INVENTED"), "{key}: {m} {path}: {st} {v}");
                    assert!(texts() == before, "{key}: {m} {path} wrote");
                }
            }
        }
        assert!(rec.seen().iter().all(|h| h.starts_with("GET ")), "nothing was asked of the core but to look: {:?}", rec.seen());
        // a list that only lends names or counts to another section does not take that section down with it
        for (k, v) in &good { app.store.put_kv(k, v).unwrap(); }
        app.store.put_text("routines", "[");
        assert_eq!(crate::routines::agents_list(State(app.clone())).await.unwrap().0["agents"][0]["routines"], 0);
        app.store.put_kv("routines", &good[1].1).unwrap();
        app.store.put_text("agents", "[");
        assert_eq!(crate::routines::routines_list(State(app.clone())).await.unwrap().0["routines"][0]["agent_name"], "—");
        assert_eq!(crate::skills::list(State(app.clone())).await.unwrap().0["skills"][0]["name"], "x");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Settings that do not read: whoever only uses them has the defaults of "no settings", the built-in price table included — without it the
    /// budgets of the engines that name no price would count nothing —, and the core's limits are left alone, not replaced by none.
    #[tokio::test]
    async fn settings_that_do_not_read_are_the_defaults_for_a_reader() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        let none = settings_value(&app);
        assert!(none["prices"]["claude-fable-5-2"]["input"].is_number() && none["limits"] == json!([]));
        for text in ["{\"limits\": [", "[1]", "null"] {
            app.store.put_text("settings", text);
            assert_eq!(settings_value(&app), none, "{text}");
            assert!(settings_of(&app).is_err() && mirror_budgets(&app).await.is_err(), "{text}");
        }
        assert!(rec.seen().is_empty(), "{:?}", rec.seen());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The app shows the budget of a bot's conversations, and the engines of its workers, only to a service that knows
    /// them: the health names them — and a bot's pause.
    #[tokio::test]
    async fn the_health_names_what_the_service_knows() {
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        let Json(h) = health(State(app.clone())).await;
        let mut named = vec!["thread_budget", "worker_engines", "bot_pause", "workspace_wake", "bot_account", "bot_progress", "bot_copies", "bot_inbox", "bot_requests", "bot_jobs", "avatar_beasts", "bot_request_events", "worker_any", "bot_templates", "engine_switch", "flows", "bot_rooms", "chat_files", "bot_messengers", "flow_rounds", "flow_bots", "flow_starts", "read_marks", "bot_slack"];
        // (the parts of the rooms' settings, each by itself once it is there)
        assert_eq!(ROOM_PARTS.map(|p| p.0), ["room_edit", "room_jobs", "room_files"]);
        named.extend(ROOM_PARTS.iter().filter(|p| p.1).map(|p| p.0));
        assert_eq!(h["features"], json!(named));
        assert_eq!(h["ok"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The live voice of the gate stands among the models by its minutes, at the price of one.
    #[tokio::test]
    async fn the_voice_stands_among_the_models() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        rec.answer("GET /api/usage", json!({ "total": { "cost_usd": 1.7 }, "by_model": [{ "key": "claude-opus-5-5", "cost_usd": 1.0, "turns": 3, "input": 5 }, { "key": "gpt-live-1-codex", "cost_usd": 0.7, "turns": 2 }] }));
        let v = models(State(app.clone()), Query(Days { days: 7 })).await.unwrap_or_else(|_| panic!("the models")).0;
        let of = |id: &str| v["models"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap().clone();
        let voice = of("gpt-live-1-codex");
        assert_eq!((&voice["minutes"], &voice["cost_usd"], &voice["turns"], voice["price"]["note"].as_str()), (&json!(14.0), &json!(0.7), &json!(2), Some("$0.05 / min")));
        assert!(of("claude-opus-5-5").get("minutes").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The frame of the requests is named only with the requests: a core that does not pass their route — neither `bot_requests` nor
    /// `bot_request_events`; one that passes it again — both.
    #[tokio::test]
    async fn the_frame_of_the_requests_is_named_only_with_the_requests() {
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        let named = |h: &Value| ["bot_requests", "bot_request_events"].map(|w| h["features"].as_array().unwrap().iter().any(|f| f == w));
        assert_eq!(named(&health(State(app.clone())).await.0), [true, true]);
        crate::botrequests::core_said(&app, false);
        assert_eq!(named(&health(State(app.clone())).await.0), [false, false]);
        crate::botrequests::core_said(&app, true);
        assert_eq!(named(&health(State(app.clone())).await.0), [true, true]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The lists the core relays from a workspace pass the same door as its snapshots: entries without a plain id are
    /// dropped (the base snapshot of the hub and "Inbox" are made of them).
    #[tokio::test]
    async fn collected_lists_keep_plain_ids_only() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        rec.answer("GET /api/projects", json!([{ "name": "ws", "workspace": { "status": "running" } }]));
        rec.answer("GET /api/projects/ws/sessions", json!([{ "id": "s1" }, { "id": "../../victim?" }, { "id": "%41bc" }]));
        rec.answer("GET /api/projects/ws/ptys", json!([{ "id": "p1" }, { "id": "a/b" }]));
        let c = collect(&app).await.unwrap();
        assert_eq!((c.projects[0]["sessions"].clone(), c.projects[0]["ptys"].clone()), (json!([{ "id": "s1" }]), json!([{ "id": "p1" }])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A core that writes down the lookups of "Inbox" (`/sessions/{id}` and `/sessions/{id}/events`) and how many of a
    /// project were in flight at most; a project named `loud` is answered after 30 s, the others at once (after `delay`).
    #[derive(Default)]
    struct Lookups { hits: std::sync::Mutex<Vec<String>>, now: std::sync::Mutex<HashMap<String, (usize, usize)>> }
    impl Lookups {
        fn of(&self, p: &str) -> usize { self.hits.lock().unwrap().iter().filter(|h| h.starts_with(&format!("{p}/"))).count() }
        fn max(&self, p: &str) -> usize { self.now.lock().unwrap().get(p).map(|x| x.1).unwrap_or(0) }
        fn core(delay: u64) -> (axum::Router, Arc<Lookups>) {
            let c = Arc::new(Lookups::default());
            let (c1, c2) = (c.clone(), c.clone());
            async fn answer(c: Arc<Lookups>, p: String, id: String, delay: u64, v: Value) -> Json<Value> {
                c.hits.lock().unwrap().push(format!("{p}/{id}"));
                { let mut m = c.now.lock().unwrap(); let e = m.entry(p.clone()).or_default(); e.0 += 1; e.1 = e.1.max(e.0); }
                tokio::time::sleep(std::time::Duration::from_millis(if p == "loud" { 30_000 } else { delay })).await;
                c.now.lock().unwrap().get_mut(&p).unwrap().0 -= 1;
                Json(v)
            }
            let router = axum::Router::new()
                .route("/api/projects/{p}/sessions/{id}", axum::routing::get(move |axum::extract::Path((p, id)): axum::extract::Path<(String, String)>| { let c = c1.clone(); let v = json!({ "pending": [{ "id": format!("r-{id}"), "request_id": format!("r-{id}") }] }); answer(c, p, id, delay, v) }))
                .route("/api/projects/{p}/sessions/{id}/events", axum::routing::get(move |axum::extract::Path((p, id)): axum::extract::Path<(String, String)>| { let c = c2.clone(); let v = json!([{ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "make" } }] }]); answer(c, p, format!("{id}/events"), delay, v) }));
            (router, c)
        }
    }

    /// A chat whose turn a restart of the adapter has cut (`cut_by` of its record) stands at rest like one that has answered, and is among what failed.
    /// Not a bot's chat of a room nor a step of a workflow: those say themselves what became of it.
    #[tokio::test]
    async fn a_chat_whose_turn_a_restart_cut_is_among_what_failed() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let at = |id: &str, more: Value| { let mut s = json!({ "id": id, "status": "idle", "alive": true, "last_text": "Done." }); for (k, v) in more.as_object().unwrap() { s[k] = v.clone(); } s };
        let sessions = json!([at("s1", json!({})), at("s2", json!({ "cut_by": "restart" })), at("s3", json!({ "cut_by": "restart", "room": "rm_1" })), at("s4", json!({ "cut_by": "restart", "flow": { "flow": "f1" } })), at("s5", json!({ "status": "error" }))]);
        let inbox = inbox_from(&app, &[json!({ "name": "ws", "sessions": sessions })], &json!({})).await;
        let ids = |k: &str| inbox[k].as_array().unwrap().iter().map(|c| c["session"]["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!((ids("failed"), ids("done"), ids("waiting")), (vec!["s2".to_string(), "s5".into()], vec![], vec![]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A workspace that lists a crowd of waiting conversations: "Inbox" asks the core about 50 of them, 8 at a time, and
    /// about the other projects' ones all the same; an id that is not plain is not asked about. All are listed.
    #[tokio::test]
    async fn waiting_conversations_are_asked_about_within_bounds() {
        let (router, c) = Lookups::core(20);
        let (app, dir) = crate::ids::tests::app_over(router).await;
        let waiting = |n: usize, pre: &str| -> Vec<Value> { (0..n).map(|i| json!({ "id": format!("{pre}{i}"), "status": "waiting", "pending": 1 })).collect() };
        let mut noisy = waiting(120, "s");
        noisy.push(json!({ "id": "%41bc", "status": "waiting" }));
        let projects = vec![json!({ "name": "noisy", "sessions": noisy }), json!({ "name": "calm", "sessions": waiting(3, "c") })];
        let inbox = inbox_from(&app, &projects, &json!({})).await;
        let w = inbox["waiting"].as_array().unwrap();
        assert_eq!(w.len(), 124, "all are listed");
        let hits = c.hits.lock().unwrap().clone();
        assert_eq!((c.of("noisy"), c.of("calm")), (50, 3));
        assert!(!hits.iter().any(|h| h.ends_with("bc")), "{hits:?}");
        assert!((2..=crate::hub::LOOKUPS_AT_ONCE).contains(&c.max("noisy")), "{} at a time", c.max("noisy"));
        assert_eq!((w[0]["session"]["id"].clone(), w[0]["pending"][0]["id"].clone()), (json!("s0"), json!("r-s0")));
        assert_eq!((w[120]["session"]["id"].clone(), w[120]["pending"].clone()), (json!("%41bc"), json!([])));
        assert_eq!(w[123]["pending"][0]["id"], json!("r-c2"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One workspace lists 2000 conversations in a long silent turn and 300 waiting ones, and its adapter does not answer:
    /// "Inbox" comes all the same within the budget of a pass, with the other project's cards, commands and requests.
    /// The crowded one gets 20 long-command cards, is asked about at most 8 conversations at a time, and is then left to
    /// the cache — the next pass does not wait for it at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_crowded_slow_workspace_does_not_hold_up_inbox() {
        use std::time::{Duration, Instant};
        let (router, c) = Lookups::core(0);
        let (app, dir) = crate::ids::tests::app_over(router).await;
        *app.hub.budgets.lock().unwrap() = Some((Duration::from_millis(500), Duration::from_secs(5)));
        let now = crate::watch::now_secs();
        let mut loud: Vec<Value> = (0..2000u64).map(|i| json!({ "id": format!("w{i}"), "status": "working", "updated_at": now - 7200 - i, "last_seq": 100 })).collect();
        loud.extend((0..300).map(|i| json!({ "id": format!("q{i}"), "status": "waiting", "pending": 1 })));
        let projects = vec![json!({ "name": "loud", "long_turn_secs": 3600, "sessions": loud }),
            json!({ "name": "calm", "long_turn_secs": 3600, "sessions": [{ "id": "c1", "status": "working", "updated_at": now - 7200, "last_seq": 5 }, { "id": "c2", "status": "waiting", "pending": 1 }] })];
        let pass = || async { let t = Instant::now(); let inbox = tokio::time::timeout(Duration::from_secs(5), inbox_from(&app, &projects, &json!({}))).await.expect("Inbox within the budget"); (inbox, t.elapsed()) };
        let (inbox, took) = pass().await;
        assert!(took < Duration::from_millis(1500), "{took:?}");
        let long = inbox["long"].as_array().unwrap();
        let of = |p: &str| long.iter().filter(|x| x["project"] == p).cloned().collect::<Vec<_>>();
        assert_eq!(of("calm").iter().map(|x| x["tool"].clone()).collect::<Vec<_>>(), [json!("Bash: make")], "the calm project's card has its command");
        assert_eq!(of("loud").len(), crate::watch::LONG_PER_PROJECT);
        assert!(of("loud").iter().all(|x| x["tool"].is_null()));
        let waiting = inbox["waiting"].as_array().unwrap();
        assert_eq!(waiting.len(), 301, "all are listed");
        assert_eq!(waiting.iter().find(|x| x["project"] == "calm").unwrap()["pending"][0]["id"], json!("r-c2"));
        assert!(c.of("loud") <= crate::hub::LOOKUPS_AT_ONCE && c.max("loud") <= crate::hub::LOOKUPS_AT_ONCE, "{} asked, {} at a time", c.of("loud"), c.max("loud"));
        assert_eq!(c.of("calm"), 2);
        assert!(app.hub.is_slow("loud") && !app.hub.is_slow("calm"));
        // the next pass: the crowded project is left to the cache, the calm one comes from it
        let asked = c.of("loud");
        let (inbox, took) = pass().await;
        assert!(took < Duration::from_millis(300), "{took:?}");
        assert_eq!((c.of("loud"), c.of("calm")), (asked, 2));
        assert_eq!(inbox["long"].as_array().unwrap().iter().find(|x| x["project"] == "calm").unwrap()["tool"], json!("Bash: make"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Finished" lists the conversations that ended with an answer — not one in the owner's terminal, nor a bot's
    /// conversation whose process agentd stopped at rest (`asleep`): it has not ended, its next message starts it again.
    #[tokio::test]
    async fn a_conversation_asleep_is_not_among_the_finished() {
        let (router, _c) = Lookups::core(0);
        let (app, dir) = crate::ids::tests::app_over(router).await;
        // a bot of the workspace: its chat and one conversation open next to it; and a bot of another workspace whose chat
        // has the same id as a conversation here
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "chat_session": "asleep", "threads": [{ "session": "thread", "kind": "chat" }] },
            { "id": "b1b2c3d4e5f6", "workspace": "other", "name": "Other", "chat_session": "elsewhere" }])).unwrap();
        let s = |id: &str, extra: Value| { let mut v = json!({ "id": id, "status": "exited", "last_text": "ready", "created_at": 1 }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        let asleep = json!({ "asleep": true });
        let projects = vec![json!({ "name": "ws", "sessions": [s("done", json!({})), s("asleep", asleep.clone()), s("thread", asleep.clone()), s("closed", asleep.clone()), s("elsewhere", asleep.clone()), s("tui", json!({ "tui": "p1" })), s("quiet", json!({ "last_text": "" })), s("odd", json!({ "asleep": "yes" }))] })];
        let inbox = inbox_from(&app, &projects, &json!({})).await;
        let mut ids: Vec<Value> = inbox["done"].as_array().unwrap().iter().map(|d| d["session"]["id"].clone()).collect();
        ids.sort_by_key(|v| v.to_string());
        assert_eq!(ids, [json!("closed"), json!("done"), json!("elsewhere"), json!("odd")], "asleep and named by its bot — not finished; asleep and named by none — finished");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The command of a long turn is kept by project and conversation, not by what the workspace says of the turn: a
    /// workspace that moves `updated_at` and `last_seq` on every snapshot does not make the core be asked again.
    #[tokio::test]
    async fn the_command_of_a_long_turn_is_kept_by_conversation() {
        let (router, c) = Lookups::core(0);
        let (app, dir) = crate::ids::tests::app_over(router).await;
        let now = crate::watch::now_secs();
        for k in 0..5u64 {
            let projects = vec![json!({ "name": "ws", "long_turn_secs": 3600, "sessions": [{ "id": "s1", "status": "working", "updated_at": now - 7200 - k, "last_seq": 100 + k }] })];
            let inbox = inbox_from(&app, &projects, &json!({})).await;
            assert_eq!(inbox["long"][0]["tool"], json!("Bash: make"));
        }
        assert_eq!(c.of("ws"), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The derivation of "Inbox" as a whole has a budget of its own: whatever it waits for, the task that does them all
    /// is free again by then.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_derivation_is_over_within_its_budget() {
        use std::time::{Duration, Instant};
        let (router, _c) = Lookups::core(0);
        let (app, dir) = crate::ids::tests::app_over(router).await;
        *app.hub.budgets.lock().unwrap() = Some((Duration::from_secs(20), Duration::from_millis(300)));
        let now = crate::watch::now_secs();
        app.hub.set_projects(vec![json!({ "name": "loud", "status": "running", "long_turn_secs": 3600, "sessions": [{ "id": "w1", "status": "working", "updated_at": now - 7200 }] })]);
        let t = Instant::now();
        tokio::time::timeout(Duration::from_secs(3), crate::hub::derive_within(app.clone())).await.expect("over within its budget");
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(dir);
    }
}
