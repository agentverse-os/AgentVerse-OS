//! Event hub: one subscriber per running workspace (the core's `/api/projects/{p}/events` → agentd's `/v1/events`), shared by all
//! tabs; the tree snapshot in memory; the base part (project list, today's usage) — from the core every 30 s (at once when the
//! memory state of a workspace changes — a cheap poll every 5 s). For clients — `GET /agents/api/hub`: a full snapshot on connect,
//! then per-project deltas and a full snapshot every 30 s. The hub counts the apps connected (`apps`, `Seat`): one open is a way a
//! bot's call reaches the owner (botrequests.rs `routed`, the frame `bot_request`). Connected means alive: the hub pings each app
//! (`Message::Ping` every `PING_EVERY` — the browser answers by itself) and lets one go that has said nothing for `CLIENT_SILENT` —
//! a laptop asleep, a phone out of the network leave their sockets with no close, and the system would keep them a quarter of an
//! hour. A snapshot sent to an app in place of the frames it fell behind on says so (`lagged: true`): the app reads back what of the
//! bots' requests it may have missed (botrequests.rs `changed`).
use crate::App;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as TMsg;

/// Period of the base snapshot and of the cheap memory poll between two of them
const BASE_SECS: u64 = 30;
const MEMORY_POLL_SECS: u64 = 5;

/// What one workspace may bring into the hub: every id, title and length in its snapshots is its own word. Conversations
/// and terminals kept from one snapshot of a project (the rest are dropped) — as many as the core passes on
pub const SESSIONS_MAX: usize = 2000;
pub const PTYS_MAX: usize = 200;
/// One entry of those lists, written out, is no larger than this — the core's own limit for an entry (it also allows at
/// most 200 values in one). A real conversation as the adapter sends it is 1.0–1.5 KiB, about 50 values (measured on a
/// live installation), a terminal far less: a bigger entry is dropped, its neighbours stay…
pub const ENTRY_MAX: usize = 16 * 1024;
/// …and the entries kept from one snapshot, together, no larger than this: a healthy list of 2000 conversations is about
/// 3 MiB and fits whole. Over it the snapshot is cut, not dropped: entries come in from the newest while they fit, the rest are
/// counted and dropped (`Dropped::cut`)
pub const LISTS_MAX: usize = 4 * 1024 * 1024;
/// A message and a frame of the core's event socket (the core passes on no bigger snapshot frame either)
const FRAME_MAX: usize = 8 * 1024 * 1024;
/// One snapshot of a workspace is taken in per this; one that comes sooner waits, a newer one takes its place…
const SNAPSHOT_EVERY: Duration = Duration::from_millis(100);
/// …and per this after one larger than `BIG_SNAPSHOT` (`Gate::taken`): every snapshot taken in is broadcast to the
/// connected apps through a channel of 256 messages (and written out once per app), and one stalled client keeps that
/// many alive — megabytes of conversations must not come in ten times a second. Small snapshots keep the 100 ms
const BIG_SNAPSHOT: usize = 256 * 1024;
const BIG_SNAPSHOT_EVERY: Duration = Duration::from_secs(1);
/// "Inbox" and the rest derived from the snapshot are computed this long after the last change, but no later than
/// `DERIVE_MAX_WAIT` after the first change not computed yet
const DERIVE_QUIET: Duration = Duration::from_millis(300);
const DERIVE_MAX_WAIT: Duration = Duration::from_secs(1);
/// A warning about one workspace's snapshots, at most this often: a stream of bad frames must not flood the journal
const WARN_EVERY: Duration = Duration::from_secs(60);
/// The hub asks each app connected for a sign of life so often: a control frame `Ping` — the browser answers `Pong` by itself
/// (RFC 6455), a page in the background too, and the page does not see it…
const PING_EVERY: Duration = Duration::from_secs(20);
/// …and lets an app go that has said nothing for so long — no `Pong`, no text; the time the hub writes to it is not counted, it does
/// not listen meanwhile —, or that does not take a frame for so long (`out`): a socket gone with no close — a laptop asleep, a phone
/// out of the network — is no app connected (`apps`; botrequests.rs `routed`: a call would go into it for nothing), and the system
/// would keep it a quarter of an hour
const CLIENT_SILENT: Duration = Duration::from_secs(60);
/// The app's own sign of the hub's life: a text frame `{"kind":"ping"}` after so long with no text frame to it — its watchdog closes a
/// socket that brings nothing for a minute (agents/ui state.svelte.ts), and a page does not see the control frames
const TEXT_PING_AFTER: Duration = Duration::from_secs(25);

/// Lookups at the core while "Inbox" is derived — the pending requests of a waiting conversation, the command of a long
/// turn — go to the workspace's adapter, which answers when it likes. A pass (`Pass`) asks at most this many of one
/// project at a time…
pub const LOOKUPS_AT_ONCE: usize = 8;
/// …and waits for all of them together at most this long; a project with a lookup still out then is left to what the
/// cache has for `SLOW_FOR`: a slow adapter costs the others one pass, not every pass
const LOOKUP_BUDGET: Duration = Duration::from_secs(15);
const SLOW_FOR: Duration = Duration::from_secs(60);
/// The whole derivation ("Inbox", the channels, the "Chat" status, push) is over by this, whatever it waits for
const DERIVE_BUDGET: Duration = Duration::from_secs(30);
/// What a lookup found is kept this long, by (project, conversation), for at most this many pairs (`Recent`)
pub const LOOKUP_TTL: Duration = Duration::from_secs(60);
const LOOKUP_CACHE_MAX: usize = 512;

pub struct Hub {
    /// Last snapshot: projects (as in `/workspaces`) and today's usage
    projects: Mutex<Vec<Value>>,
    /// A snapshot from the core was taken since the service started (an empty one too): until then `projects` says nothing
    /// (mcpreg.rs: the installation's list is not changed before it)
    loaded: std::sync::atomic::AtomicBool,
    today: Mutex<Value>,
    /// Live workspace subscriptions: name → task
    subs: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    tx: broadcast::Sender<Value>,
    /// The apps connected to the hub now (`client`, `Seat`) — counted by the hub itself, not by the receivers of `tx`: parts of the
    /// service may hear its frames too
    apps: AtomicUsize,
    /// Tests: a shorter period of the pings and silence an app is let go after (`client`)
    #[cfg(test)]
    pub alive: Mutex<Option<(Duration, Duration)>>,
    started: std::sync::atomic::AtomicBool,
    /// Derived from the snapshot: "Inbox" and the scratch "Chat" status — computed after every snapshot change
    /// with a debounce and sent to clients only on change; a new client gets them right after the snapshot
    inbox: Mutex<Value>,
    chat: Mutex<Value>,
    derive: Deriver,
    /// When a workspace's snapshots were last warned about
    warned: Mutex<HashMap<String, Instant>>,
    /// Bodies of pending requests of a waiting conversation, with what the snapshot said of it then (pending, updated_at,
    /// last_seq) — so we do not go to the core on every delta (api.rs `inbox_from`)
    pub pending: Recent<((u64, u64, u64), Value)>,
    /// The command a long silent turn is running (watch.rs `long_cards`)
    pub long_tools: Recent<Option<String>>,
    /// Projects left to the cache until then: their lookups did not end within a pass (`Pass`)
    slow: Mutex<HashMap<String, Instant>>,
    /// The chats of the steps of the workflows, (workspace, chat) → `{flow, run, step}`: the service's own mark on their records (`marked`)
    flow_chats: Mutex<HashMap<(String, String), Value>>,
    /// … and those of them in whose turn the owner speaks now, not a run (flowrun.rs `stray`)
    flow_his: Mutex<std::collections::HashSet<(String, String)>>,
    /// The chats of the bots in rooms, (workspace, chat) → room: the service's own mark on their records (`marked`)
    room_chats: Mutex<HashMap<(String, String), String>>,
    /// The keys of the fingerprints of admitted snapshots (`admit_lists`), new in every process
    fingerprints: std::collections::hash_map::RandomState,
    /// Tests: shorter budgets of a pass of lookups and of the whole derivation
    #[cfg(test)]
    pub budgets: Mutex<Option<(Duration, Duration)>>,
}

pub struct SessionBrief { pub project: String, pub id: String, pub title: String, pub status: String, pub turns: u64 }

impl Default for Hub {
    fn default() -> Self { Self { projects: Mutex::new(Vec::new()), loaded: Default::default(), today: Mutex::new(json!({ "cost_usd": 0.0, "turns": 0 })), subs: Mutex::new(HashMap::new()), tx: broadcast::channel(256).0, apps: Default::default(), started: Default::default(), inbox: Mutex::new(Value::Null), chat: Mutex::new(Value::Null), derive: Default::default(), warned: Default::default(), pending: Default::default(), long_tools: Default::default(), slow: Default::default(), flow_chats: Default::default(), flow_his: Default::default(), room_chats: Default::default(), fingerprints: Default::default(),
        #[cfg(test)] budgets: Default::default(), #[cfg(test)] alive: Default::default() } }
}

impl Hub {
    /// Engine catalog versions per project (engines_v from agentd snapshots) — for REST
    /// /workspaces
    pub fn engines_versions(&self) -> std::collections::HashMap<String, Value> {
        self.projects.lock().unwrap().iter().filter_map(|p| Some((p.get("name")?.as_str()?.to_string(), p.get("engines_v").cloned()?))).collect()
    }
    /// The engine catalog version of project `name` as the hub has it (None — none known): what a catalog the service read is
    /// current under (bots.rs `kept_catalog`)
    pub fn engines_v_of(&self, name: &str) -> Option<u64> {
        self.projects.lock().unwrap().iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)).and_then(|p| p.get("engines_v")).and_then(|v| v.as_u64())
    }

    /// Whether the last base snapshot names project `name`, running or not (botinbox.rs: a workspace the core knows no more)
    pub fn known(&self, name: &str) -> bool { self.projects.lock().unwrap().iter().any(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)) }
    /// The state of a workspace in Coder's word (`running`, `stopped`, …; `unknown: …` while Coder is silent). None — the hub does not know it
    pub fn status_of(&self, name: &str) -> Option<String> { self.projects.lock().unwrap().iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)).map(|p| p.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string()) }
    /// Whether the hub's subscription to workspace `name` has taken a snapshot of it in (`hub: true`): its adapter is up
    /// (botinbox.rs: until then one that does not answer is starting)
    pub fn listening(&self, name: &str) -> bool { self.projects.lock().unwrap().iter().any(|p| p.get("name").and_then(|n| n.as_str()) == Some(name) && p.get("hub").and_then(|h| h.as_bool()) == Some(true)) }
    /// The record of conversation `id` of workspace `name` as the hub's subscription to its adapter last took it in (`hub: true`
    /// — not a base snapshot's): the workspace's word, as checked as every record (`checked_waits`). None — none, or not
    /// subscribed (botaccount.rs: whether a switch is done)
    pub fn record_of(&self, name: &str, id: &str) -> Option<Value> {
        let projects = self.projects.lock().unwrap();
        let p = projects.iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name) && p.get("hub").and_then(|h| h.as_bool()) == Some(true))?;
        p.get("sessions")?.as_array()?.iter().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(id)).cloned()
    }
    /// The records of the chats of workspace `name` as the hub's subscription last took them in (`record_of`, all of them)
    pub fn chats_of(&self, name: &str) -> Vec<Value> {
        let projects = self.projects.lock().unwrap();
        projects.iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name) && p.get("hub").and_then(|h| h.as_bool()) == Some(true)).and_then(|p| p.get("sessions")?.as_array().cloned()).unwrap_or_default()
    }
    /// Chat `chat` of workspace `ws` is a bot's place in room `room` (roomrun.rs): the record the hub holds is marked now, the next ones as they come in
    pub fn room_chat(&self, ws: &str, chat: &str, room: &str) {
        self.room_chats.lock().unwrap().insert((ws.to_string(), chat.to_string()), room.to_string());
        let mut all = self.projects.lock().unwrap();
        let s = all.iter_mut().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(ws)).and_then(|p| p.get_mut("sessions")?.as_array_mut()?.iter_mut().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(chat)));
        if let Some(s) = s { s["room"] = json!(room); }
    }
    /// Chat `chat` is nobody's yet, and is of room `room` from now on — `gone`: it is to go. False: somebody else was first.
    pub fn room_claim(&self, ws: &str, chat: &str, room: &str) -> bool {
        if self.room_chats.lock().unwrap().entry((ws.to_string(), chat.to_string())).or_insert_with(|| room.to_string()) != room { return false }
        self.room_chat(ws, chat, room);
        true
    }
    /// The room of chat `chat`, by the service's own record; the workspaces with such chats, the chats of one (`ws`)
    pub fn room_of(&self, ws: &str, chat: &str) -> Option<String> { self.room_chats.lock().unwrap().get(&(ws.to_string(), chat.to_string())).cloned() }
    pub fn room_workspaces(&self) -> std::collections::HashSet<String> { self.room_chats.lock().unwrap().keys().map(|(w, _)| w.clone()).collect() }
    /// … and those where a chat says that it is a room's (`origin`: the workspace's word) and the service knows none like it
    pub fn room_strays(&self) -> Vec<String> {
        let projects = self.projects.lock().unwrap();
        projects.iter().filter(|p| p.get("sessions").and_then(|s| s.as_array()).is_some_and(|l| l.iter().any(|s| s["origin"] == "room" && s.get("room").is_none()))).filter_map(|p| p.get("name")?.as_str().map(str::to_string)).collect()
    }
    pub fn room_chats(&self, ws: &str) -> std::collections::HashSet<String> { self.room_chats.lock().unwrap().keys().filter(|(w, _)| w == ws).map(|(_, c)| c.clone()).collect() }
    // (a room deleted: its chats keep the mark while they are there — until they go they must say nothing and stand in no list)
    /// A room of the bots changed (roomrun.rs): its last line `n`; None — the room is gone. The apps read again what they show of it
    pub fn room_changed(&self, room: &str, n: Option<i64>) { let _ = self.tx.send(json!({ "kind": "bot_room", "room": room, "n": n })); }
    /// … and lines the apps have already are others now: the files under them were deleted (uploads.rs `free`). What comes behind the last line says nothing of that: they read the room whole
    pub fn room_anew(&self, room: &str, n: i64) { let _ = self.tx.send(json!({ "kind": "bot_room", "room": room, "n": n, "whole": true })); }
    /// Chat `chat` of workspace `ws`: a message of the owner's came into it from a messenger, or its answer went there, or did not (msgrun.rs): the apps read its marks again
    pub fn messenger_changed(&self, ws: &str, chat: &str) { if !chat.is_empty() { let _ = self.tx.send(json!({ "kind": "bot_messenger", "workspace": ws, "chat": chat })); } }
    /// What the turns in workspace `name` have cost today, by the core
    pub fn cost_of(&self, name: &str) -> Option<f64> { self.projects.lock().unwrap().iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)).and_then(|p| p.get("cost_today")?.as_f64()).filter(|x| x.is_finite() && *x >= 0.0) }
    /// The memory of workspace `name` as the last base snapshot has it (the core's watch: used, limit, state; botwake.rs)
    pub fn memory_of(&self, name: &str) -> Option<Value> { self.projects.lock().unwrap().iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)).and_then(|p| p.get("memory").cloned()).filter(|m| m.is_object()) }
    /// Workspaces that are running right now
    pub fn running(&self) -> std::collections::HashSet<String> {
        self.projects.lock().unwrap().iter().filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running")).filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect()
    }
    /// Conversations of the running workspaces, in brief (the report boxes look at who is at work)
    pub fn sessions(&self) -> Vec<SessionBrief> {
        let str_of = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        self.projects.lock().unwrap().iter().filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running")).flat_map(|p| {
            let project = str_of(p, "name");
            p.get("sessions").and_then(|s| s.as_array()).cloned().unwrap_or_default().into_iter().map(move |s| SessionBrief { project: project.clone(), id: str_of(&s, "id"), title: str_of(&s, "title"), status: str_of(&s, "status"), turns: s.pointer("/usage/turns").and_then(|t| t.as_u64()).unwrap_or(0) })
        }).collect()
    }

    /// The models the workers of bot `bot` ran on in `project`, as its last snapshot names them (the `model` of each
    /// conversation that carries the bot's worker tag), each once, at most `max`. The workspace's word: only a hint of which
    /// rows of the price table its settings file carries first (bots.rs `settings_file_with`).
    pub fn worker_models(&self, project: &str, bot: &str, max: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let projects = self.projects.lock().unwrap();
        let sessions = projects.iter().filter(|p| p.get("name").and_then(|n| n.as_str()) == Some(project)).flat_map(|p| p.get("sessions").and_then(|s| s.as_array()).cloned().unwrap_or_default());
        for s in sessions {
            if s.pointer("/bot/kind").and_then(|k| k.as_str()) != Some("worker") || s.pointer("/bot/id").and_then(|i| i.as_str()) != Some(bot) { continue }
            let Some(m) = s.get("model").and_then(|m| m.as_str()).map(str::trim).filter(|m| !m.is_empty() && m.len() <= 100 && !m.chars().any(char::is_control)) else { continue };
            if !out.iter().any(|x| x == m) && out.len() < max { out.push(m.to_string()); }
        }
        out
    }

    /// Whether a snapshot from the core was taken since the service started
    pub fn loaded(&self) -> bool { self.loaded.load(std::sync::atomic::Ordering::SeqCst) }
    /// Tests: the snapshot as if the workspaces had sent it (taken: an empty one too)
    #[cfg(test)]
    pub fn set_projects(&self, v: Vec<Value>) { *self.projects.lock().unwrap() = v; self.loaded.store(true, std::sync::atomic::Ordering::SeqCst); }
    /// Tests: as right after the start, before the first snapshot
    #[cfg(test)]
    pub fn set_unloaded(&self) { *self.projects.lock().unwrap() = Vec::new(); self.loaded.store(false, std::sync::atomic::Ordering::SeqCst); }
    /// Tests: what is derived from a snapshot is derived when the test says so (`derive_within`), and never by the task that does it a moment behind each change
    #[cfg(test)]
    pub fn derive_by_hand(&self) { self.derive.started.store(true, std::sync::atomic::Ordering::SeqCst); }
    /// Tests: the frames the apps are sent from now on
    #[cfg(test)]
    pub fn frames(&self) -> broadcast::Receiver<Value> { self.tx.subscribe() }

    pub fn snapshot(&self) -> Value { json!({ "kind": "workspaces", "projects": *self.projects.lock().unwrap(), "today": *self.today.lock().unwrap() }) }
    /// How many workspaces are subscribed right now (for "About")
    pub fn subscribed(&self) -> usize { self.subs.lock().unwrap().len() }
    /// What the owner has read, or not yet, has changed (readmarks.rs): the marks that have, by their keys
    pub fn read_changed(&self, marks: Value) { let _ = self.tx.send(json!({ "kind": "read", "marks": marks })); }
    /// The things these notifications tell of are over, or read (notesover.rs): `[[tag, number]]`; an open window closes them on its device
    pub fn notes_over(&self, over: Value) { let _ = self.tx.send(json!({ "kind": "notes_over", "over": over })); }
    /// Simple chats changed (created, renamed, a new message, deleted): clients with "Chat" open re-read the list
    pub fn chats_changed(&self) { let _ = self.tx.send(json!({ "kind": "chats" })); }
    /// The records of the bots changed (bots.rs `mutate`: a bot made, edited or deleted, a conversation of one opened or
    /// closed, its common chat made or started anew): the apps re-read the list. An app shows a bot's conversations by its
    /// record in every section — the tree of the workspaces, "Inbox" —, and on every device, not only the one the change
    /// was made on
    pub fn bots_changed(&self) { let _ = self.tx.send(json!({ "kind": "bots" })); }
    /// The service's copy of a bot's items changed (botitems.rs `keep`): the apps that show them read them again
    pub fn bot_items_changed(&self, bot: &str) { let _ = self.tx.send(json!({ "kind": "bot_items", "bot": bot })); }
    /// The records of a bot's host inbox changed (botinbox.rs): the apps read them again
    pub fn bot_inbox_changed(&self, bot: &str) { let _ = self.tx.send(json!({ "kind": "bot_inbox", "bot": bot })); }
    /// The jobs of a bot or their runs changed (botjobs.rs): a job set, changed or removed, a run launched, moved on, skipped or ended —
    /// the apps read its list and the history again. A term that waits and tries again with nothing new says nothing
    pub fn bot_jobs_changed(&self, bot: &str) { let _ = self.tx.send(json!({ "kind": "bot_jobs", "bot": bot })); }
    /// A request of bot `bot` came into the host's ledger, or what the owner sees of it changed (botrequests.rs `told`): decided — done
    /// or refused, by any word —, done (`acted_at`, what the host says back), its open of a conversation over (opened, or refused),
    /// marked `interrupted`. The frame carries the row as the app reads the ledger (`request`: botrequests.rs `Row::public`, `GET
    /// /bots/{id}/requests`). An outcome given to the workspace again, or its answer alone (`answered_at`, `answer`), says nothing; nor
    /// does a refusal the ledger keeps no row of (the ledger full for the hour)
    pub fn bot_request_changed(&self, bot: &str, request: Value) { let _ = self.tx.send(json!({ "kind": "bot_request", "bot": bot, "request": request })); }
    /// A workflow changed: its scheme or record (`run` None; `rev` 0 — it is gone), or its run `run` (flowrun.rs)
    pub fn flow_changed(&self, flow: &str, rev: i64, run: Option<i64>) { let _ = self.tx.send(json!({ "kind": "flow", "flow": flow, "rev": rev, "run": run })); }
    /// The chat of a step of a workflow: the record the hub holds is marked now, the next ones as they come in (`marked`). None — it is one no more
    pub fn flow_chat(&self, ws: &str, chat: &str, mark: Option<Value>) {
        let key = (ws.to_string(), chat.to_string());
        match &mark { Some(m) => { self.flow_chats.lock().unwrap().insert(key, m.clone()); } None => { self.flow_chats.lock().unwrap().remove(&key); } }
        let mut all = self.projects.lock().unwrap();
        let s = all.iter_mut().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(ws)).and_then(|p| p.get_mut("sessions")?.as_array_mut()?.iter_mut().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(chat)));
        if let Some(s) = s.and_then(|s| s.as_object_mut()) { match mark { Some(m) => { s.insert("flow".into(), m); } None => { s.remove("flow"); } } }
    }
    /// Whose turn runs in the chat of a step: the owner's, or that of a run
    pub fn flow_his(&self, ws: &str, chat: &str, his: bool) { let key = (ws.to_string(), chat.to_string()); let mut all = self.flow_his.lock().unwrap(); if his { all.insert(key); } else { all.remove(&key); } }
    /// Whether the end of a turn of the chat is told to nobody: the workflow speaks for its steps itself
    pub fn of_a_run(&self, ws: &str, chat: &str) -> bool { let key = (ws.to_string(), chat.to_string()); self.flow_chats.lock().unwrap().contains_key(&key) && !self.flow_his.lock().unwrap().contains(&key) }
    /// The chats of the steps of the workflows that are at work now: the workspace, the chat, the workflow, the run (flowrun.rs)
    pub fn flows_at_work(&self) -> Vec<(String, String, String, i64)> {
        let s = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let all = self.projects.lock().unwrap();
        let list = all.iter().flat_map(|p| p.get("sessions").and_then(|l| l.as_array()).into_iter().flatten().map(move |c| (p, c)));
        list.filter(|(_, c)| crate::flowchat::busy(c)).filter_map(|(p, c)| { let m = c.get("flow")?; Some((s(p, "name"), s(c, "id"), s(m, "flow"), m.get("run")?.as_i64()?)) }).collect()
    }
    /// The record of a chat with the service's own mark: one the workspace sent under this name is taken away before (`checked_waits`).
    fn marked(&self, ws: &str, e: &mut Value) { if let Some(m) = e.get("id").and_then(|i| i.as_str()).and_then(|id| self.flow_chats.lock().unwrap().get(&(ws.to_string(), id.to_string())).cloned()) { e["flow"] = m; } if let Some(r) = e.get("id").and_then(|i| i.as_str()).and_then(|id| self.room_of(ws, id)) { e["room"] = json!(r); } }
    /// Where the workers of bot `bot` stand changed (botprogress.rs): the frame carries it — checked, as the bot's context carries
    /// it (`workers_progress`), and `at`, when the adapter read it (ms)
    pub fn bot_progress_changed(&self, bot: &str, workers_progress: Value, at: Option<u64>) { let _ = self.tx.send(json!({ "kind": "bot_progress", "bot": bot, "workers_progress": workers_progress, "at": at })); }
    /// How many apps are connected to the hub now (`client`): its frames reach them alone (botprogress.rs reads nothing for none).
    pub fn clients(&self) -> usize { self.tx.receiver_count() }
    /// How many apps are connected to the hub now, by the hub's own count (`Seat`): an app open anywhere hears a bot's call by the frame
    /// `bot_request` — a way to the owner (botrequests.rs `routed`).
    pub fn apps(&self) -> usize { self.apps.load(Ordering::SeqCst) }
    /// A field of the record of project `name` changed between the base snapshots (botprogress.rs `followed`): kept in the hub's
    /// snapshot, and the apps get the snapshot anew when it is not what they had — a field that changes seldom.
    pub fn set_field(&self, name: &str, key: &str, v: Value) {
        let changed = { let mut cur = self.projects.lock().unwrap(); match cur.iter_mut().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)) { Some(p) if p.get(key).unwrap_or(&Value::Null) != &v => { p[key] = v; true } _ => false } };
        if changed { let _ = self.tx.send(self.snapshot()); }
    }
    /// What the host's wake of workspace `ws` is changed (botwake.rs): its project's `wake` in the snapshot, and the apps told
    pub fn wake_changed(&self, ws: &str, wake: Value) {
        if let Some(p) = self.projects.lock().unwrap().iter_mut().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(ws)) { p["wake"] = wake.clone(); }
        let _ = self.tx.send(json!({ "kind": "workspace_wake", "workspace": ws, "wake": wake }));
    }
    /// The host's wake of every project of the snapshot as it is now, `wake` of its name (botwake.rs `on_snapshot`): a base
    /// snapshot's projects carry the `wake` `collect` read before it asked the core, and a wake may have begun since. No frame:
    /// the snapshot itself goes to the apps next
    pub fn wakes(&self, wake: impl Fn(&str) -> Value) {
        for p in self.projects.lock().unwrap().iter_mut() {
            let Some(name) = p.get("name").and_then(|n| n.as_str()).map(str::to_string) else { continue };
            if p.is_object() { p["wake"] = wake(&name); }
        }
    }
    /// Notification channels or their bindings changed: the apps re-read them (a "once" binding goes away by itself)
    pub fn notify_changed(&self) { let _ = self.tx.send(json!({ "kind": "notify" })); }
    /// Spending limits changed: a frame with the new list — the composer bar is computed from it and the
    /// snapshot
    pub fn limits_changed(&self, limits: Value) { let _ = self.tx.send(json!({ "kind": "limits", "limits": limits })); }
    /// Derived values for "About"
    pub fn derived(&self) -> (Value, Value) { (self.inbox.lock().unwrap().clone(), self.chat.lock().unwrap().clone()) }
    /// Whether `project` is left to the cache now (its lookups did not end within a pass): it is not asked
    pub fn is_slow(&self, project: &str) -> bool { self.slow.lock().unwrap().get(project).map(|until| Instant::now() < *until).unwrap_or(false) }
    fn mark_slow(&self, project: &str) {
        let now = Instant::now();
        let mut m = self.slow.lock().unwrap();
        m.retain(|_, until| *until > now);
        m.insert(project.to_string(), now + SLOW_FOR);
    }
    fn lookup_budget(&self) -> Duration {
        #[cfg(test)]
        if let Some((b, _)) = *self.budgets.lock().unwrap() { return b }
        LOOKUP_BUDGET
    }
    #[cfg(test)]
    pub(crate) fn budgets_for_tests(&self, lookup: Duration, derive: Duration) { *self.budgets.lock().unwrap() = Some((lookup, derive)); }
    fn derive_budget(&self) -> Duration {
        #[cfg(test)]
        if let Some((_, b)) = *self.budgets.lock().unwrap() { return b }
        DERIVE_BUDGET
    }
    /// The period of the pings to an app and the silence it is let go after (`client`): `PING_EVERY`, `CLIENT_SILENT`
    fn alive_times(&self) -> (Duration, Duration) {
        #[cfg(test)]
        if let Some(t) = *self.alive.lock().unwrap() { return t }
        (PING_EVERY, CLIENT_SILENT)
    }
    /// Whether to warn about this workspace's snapshots now (at most once per `WARN_EVERY`)
    fn should_warn(&self, project: &str) -> bool {
        let mut m = self.warned.lock().unwrap();
        let now = Instant::now();
        if m.get(project).map(|t| now.duration_since(*t) < WARN_EVERY).unwrap_or(false) { return false }
        if m.len() > 256 { m.clear(); }
        m.insert(project.to_string(), now);
        true
    }
}

/// What was left out of a workspace's lists, by reason: no plain id, over the number allowed, too large written out, past
/// the budget of the whole snapshot (`LISTS_MAX`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped { pub bad: usize, pub over: usize, pub big: usize, pub cut: usize }

/// A writer into a buffer that refuses to make it longer than `cap`.
struct Capped<'a> { buf: &'a mut Vec<u8>, cap: usize }
impl std::io::Write for Capped<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.buf.len() + b.len() > self.cap { return Err(std::io::Error::other("too large")) }
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// The entries of a list a workspace sent (`sessions`, `ptys`) that may come in: objects with a plain id (it goes into
/// addresses of the core and of the app), no larger than `ENTRY_MAX` written out, at most `max` of them, while they fit
/// what is left of the snapshot's budget (`total` against `LISTS_MAX`). The list is taken from its END: the adapter
/// lists conversations oldest first, so when something has to go — over the number, or from the first entry that no
/// longer fits (`Dropped::cut`) — it is the oldest ones, never the conversations the owner has just started. The kept
/// entries stay in the order they came. Each one kept is written out once, into `fp` (the fingerprint of the snapshot)
/// and `total` (its size). An entry is copied only when it is kept and came borrowed.
fn admit_entries<'a, I>(all: I, max: usize, fp: &mut impl Hasher, total: &mut usize, d: &mut Dropped) -> Vec<Value>
where I: IntoIterator<Item = Cow<'a, Value>>, I::IntoIter: DoubleEndedIterator {
    let (mut kept, mut buf) = (Vec::new(), Vec::new());
    let mut all = all.into_iter().rev();
    while let Some(e) = all.next() {
        if !e.get("id").and_then(|i| i.as_str()).map(crate::ids::plain_id).unwrap_or(false) { d.bad += 1; continue }
        if kept.len() >= max { d.over += 1; continue }
        buf.clear();
        if serde_json::to_writer(Capped { buf: &mut buf, cap: ENTRY_MAX }, e.as_ref()).is_err() { d.big += 1; continue }
        if *total + buf.len() > LISTS_MAX { d.cut += 1 + all.count(); break }
        *total += buf.len();
        fp.write(&buf);
        kept.push(e.into_owned());
    }
    kept.reverse();
    fp.write_usize(kept.len());
    kept
}
fn entries(v: Option<Value>) -> Vec<Value> { match v { Some(Value::Array(a)) => a, _ => Vec::new() } }

/// A number the app may count with (2^53 - 1).
const SAFE_MAX: u64 = 9_007_199_254_740_991;
/// The words of a bot's worker's way in (agentd bots.rs `BotTag::entry`).
const ENTRIES: [&str; 3] = ["chat", "workspace", "account"];
/// What a bot's conversation waits for besides its own turn (agentd session.rs `Info::waits_for`): a slot of the bot, the
/// owner's word past the budget of the conversation, the reset of its account's usage limit, the owner's lifting of the bot's
/// pause, its settings after the adapter's start (the service writes them, or says they are fresh — two minutes at most), the
/// end of the core's spending stop (botspend.rs), the midnight a worker's continuation after the limit waits for past the
/// bot's day budget (its time — `wait_until`).
const WAITS_FOR: [&str; 7] = ["slot", "budget", "limit", "pause", "settings", "host_limit", "day_budget"];

/// Why a bot's new sign-in waits (agentd botaccount.rs `WAITS`): after the turn, once the owner's terminal closes, when its
/// process ends.
const NEXT_WAITS: [&str; 3] = ["turn", "terminal", "exit"];

/// `account_next` of a record (a bot's new sign-in that waits) as the hub takes it — `{account, at, why}`: an account's id
/// (a plain one) or null — the gate —, a time (ms) the app may count with, one of agentd's words —; anything else is none.
fn account_next_of(v: &Value) -> Option<Value> {
    let account = match v.get("account")? { Value::Null => Value::Null, Value::String(a) if a.len() <= 100 && crate::ids::plain_id(a) => json!(a), _ => return None };
    let at = v.get("at")?.as_u64().filter(|n| *n <= SAFE_MAX)?;
    let why = v.get("why")?.as_str().filter(|w| NEXT_WAITS.contains(w))?;
    Some(json!({ "account": account, "at": at, "why": why }))
}

/// What a choice of another engine waits for besides the chat's next message (agentd enginemove.rs): the end of a turn, the owner's answer to
/// a request, the chat's background tasks, the owner's terminal, the end of a call by voice.
const ENGINE_WAITS: [&str; 5] = ["turn", "request", "tasks", "terminal", "call"];
/// The id of an engine as the catalog has them.
fn engine_id(v: &Value) -> bool { v.as_str().is_some_and(|s| (1..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))) }
/// A word of an engine — its model, effort, tier, mode — as it goes on: nothing in place of what is no such word.
fn engine_word(v: Option<&Value>) -> Value { v.and_then(|x| x.as_str()).filter(|s| crate::ids::model_name(s)).map(|s| json!(s)).unwrap_or(Value::Null) }
/// An account of a record: an id (a plain one), `""` — the gate, null — none; None — anything else.
fn engine_account(v: Option<&Value>) -> Option<Value> { match v { None | Some(Value::Null) => Some(Value::Null), Some(Value::String(a)) if a.is_empty() || a.len() <= 100 && crate::ids::plain_id(a) => Some(json!(a)), _ => None } }

/// `engine_next` of a record (the owner's choice of another engine that waits for the chat's next message) as the hub takes it — `{agent,
/// model, effort, tier, account, mode: {from, to} | null, back, at, waits, tasks}`: the engine, the account and the moment must have their
/// shape, or there is no choice; what only says more of it — nothing in place of what has not.
fn engine_next_of(v: &Value) -> Option<Value> {
    let agent = v.get("agent").filter(|a| engine_id(a))?;
    let at = v.get("at")?.as_u64().filter(|n| *n <= SAFE_MAX)?;
    let mode = |k: &str| engine_word(v.pointer(&format!("/mode/{k}")));
    let mode = if v.get("mode").is_some_and(|m| m.is_object()) { json!({ "from": mode("from"), "to": mode("to") }) } else { Value::Null };
    Some(json!({ "agent": agent, "model": engine_word(v.get("model")), "effort": engine_word(v.get("effort")), "tier": engine_word(v.get("tier")), "account": engine_account(v.get("account"))?, "mode": mode,
        "back": v.get("back") == Some(&json!(true)), "at": at, "waits": v.get("waits").and_then(|w| w.as_str()).filter(|w| ENGINE_WAITS.contains(w)), "tasks": v.get("tasks").and_then(|n| n.as_u64()).filter(|n| *n <= SAFE_MAX).unwrap_or(0) }))
}
/// `engine_left` of a record (the engine the chat has just left, while a return to it costs no retelling) — `{agent, model, account}`,
/// by the same rules.
fn engine_left_of(v: &Value) -> Option<Value> { Some(json!({ "agent": v.get("agent").filter(|a| engine_id(a))?, "model": engine_word(v.get("model")), "account": engine_account(v.get("account"))? })) }

/// Why the last turn of a conversation broke (`failed`) — the adapter gives the first 200 characters: a text longer than this is not its.
const FAILED_MAX: usize = 1000;
fn failed_ok(v: &Value) -> bool { v.as_str().is_some_and(|s| s.chars().count() <= FAILED_MAX) }
/// Whether the last turn of a chat was cut and its answer does not come (`cut_by` of its record) — by a restart of the adapter, the one word agentd gives.
pub fn cut(record: &Value) -> bool { record.get("cut_by").and_then(|c| c.as_str()) == Some("restart") }

/// `answers` of a record: how many answers the chat has had, the line of the last one and when it came (ms) — three counts the app may count with, and nothing else.
fn answers_ok(a: &Value) -> bool { counts_ok(a, ["n", "seq", "at"]) }
/// … and which of them the owner has heard said aloud (`heard`): from the first to the last, and the line that one has ended on.
fn heard_ok(h: &Value) -> bool { counts_ok(h, ["first", "n", "seq"]) }
fn counts_ok(v: &Value, names: [&str; 3]) -> bool { v.as_object().is_some_and(|o| o.len() == 3 && names.iter().all(|k| o.get(*k).and_then(|n| n.as_u64()).is_some_and(|n| n <= SAFE_MAX))) }

/// `budget` of a record (what a conversation its budget holds has spent) as the hub takes it — `{spent_usd, budget_usd,
/// unpriced_turns}`: two sums of money from 0 to a million, a count the app may count with —; anything else is no
/// budget.
fn budget_of(b: &Value) -> Option<Value> {
    let money = |k: &str| b.get(k)?.as_f64().filter(|x| x.is_finite() && (0.0..=1e6).contains(x));
    let (spent, budget) = (money("spent_usd")?, money("budget_usd")?);
    let unpriced = b.get("unpriced_turns")?.as_u64().filter(|n| *n <= SAFE_MAX)?;
    Some(json!({ "spent_usd": spent, "budget_usd": budget, "unpriced_turns": unpriced }))
}

/// The marks of a change of engine in a record, each with the check of its shape.
type Mark = (&'static str, fn(&Value) -> Option<Value>);
const ENGINE_MARKS: [Mark; 2] = [("engine_next", engine_next_of), ("engine_left", engine_left_of)];

/// What the record of a conversation says of a bot's waits and of its turns, as the hub takes it (the workspace's word): `waits_for` — one of the words agentd
/// gives (`WAITS_FOR`), `wait_until`, `limit_until` and `queue_until` (the queue of a chat that is no bot's) — a time (ms) the app may count with; `unpriced_turns`
/// — a count the app may count with; the way in of a bot's worker (`bot.entry`) — one of agentd's words; `budget` — its numbers (`budget_of`); a new sign-in that
/// waits (`account_next`) — its three fields (`account_next_of`); another engine that waits and the one just left (`engine_next`, `engine_left`, of any chat) —
/// theirs (`engine_next_of`, `engine_left_of`); a worker's continuation after the limit called off (`continues`) — `false`, the one word agentd gives; a last turn
/// that ended quietly (`quiet`) — `true`, the one word agentd gives; the count of the turns that did not (`loud_ends`) — a count the app may count with; why its
/// last told turn broke (`failed`) — a text, empty when not known; who cut it (`cut_by`) — `restart`, the one word agentd gives; the count of its answers that
/// lasts (`answers`), and those of them he has heard (`heard`). Anything else is left out, the rest of the record as it came.
fn checked_waits(mut e: Value) -> Value {
    if let Some(o) = e.as_object_mut() {
        o.remove("flow");
        o.remove("room");
        if o.get("continues").is_some_and(|c| *c != json!(false)) { o.remove("continues"); }
        if o.get("quiet").is_some_and(|q| *q != json!(true)) { o.remove("quiet"); }
        if o.get("loud_ends").is_some_and(|n| !n.as_u64().is_some_and(|n| n <= SAFE_MAX)) { o.remove("loud_ends"); }
        if o.get("failed").is_some_and(|f| !failed_ok(f)) { o.remove("failed"); }
        if o.get("cut_by").is_some_and(|c| c != "restart") { o.remove("cut_by"); }
        if o.get("answers").is_some_and(|a| !answers_ok(a)) { o.remove("answers"); }
        if o.get("heard").is_some_and(|h| !heard_ok(h)) { o.remove("heard"); }
        if let Some(b) = o.get("budget") { match budget_of(b) { Some(x) => { o.insert("budget".into(), x); } None => { o.remove("budget"); } } }
        if let Some(n) = o.get("account_next") { match account_next_of(n) { Some(x) => { o.insert("account_next".into(), x); } None => { o.remove("account_next"); } } }
        for (k, of) in ENGINE_MARKS { if let Some(n) = o.get(k) { match of(n) { Some(x) => { o.insert(k.into(), x); } None => { o.remove(k); } } } }
        if o.get("waits_for").is_some_and(|w| !w.as_str().is_some_and(|w| WAITS_FOR.contains(&w))) { o.remove("waits_for"); }
        if o.get("wait_until").is_some_and(|w| !w.as_u64().is_some_and(|n| n <= SAFE_MAX)) { o.remove("wait_until"); }
        for k in ["limit_until", "queue_until"] { if o.get(k).is_some_and(|w| !w.as_u64().is_some_and(|n| n <= SAFE_MAX)) { o.remove(k); } }
        if o.get("unpriced_turns").is_some_and(|n| !n.as_u64().is_some_and(|n| n <= SAFE_MAX)) { o.remove("unpriced_turns"); }
        if let Some(b) = o.get_mut("bot").and_then(|b| b.as_object_mut()) { if b.get("entry").is_some_and(|x| !x.as_str().is_some_and(|x| ENTRIES.contains(&x))) { b.remove("entry"); } }
    }
    e
}
/// Whether `checked_waits` leaves an entry as it is: nothing to copy then.
fn waits_ok(e: &Value) -> bool {
    e.get("flow").is_none() && e.get("room").is_none() && e.get("waits_for").is_none_or(|w| w.as_str().is_some_and(|w| WAITS_FOR.contains(&w))) && e.get("wait_until").is_none_or(|w| w.as_u64().is_some_and(|n| n <= SAFE_MAX))
        && ["limit_until", "queue_until"].iter().all(|k| e.get(*k).is_none_or(|w| w.as_u64().is_some_and(|n| n <= SAFE_MAX)))
        && e.get("unpriced_turns").is_none_or(|n| n.as_u64().is_some_and(|n| n <= SAFE_MAX)) && e.pointer("/bot/entry").is_none_or(|x| x.as_str().is_some_and(|x| ENTRIES.contains(&x)))
        && e.get("budget").is_none_or(|b| budget_of(b).as_ref() == Some(b))
        && e.get("account_next").is_none_or(|n| account_next_of(n).as_ref() == Some(n)) && ENGINE_MARKS.iter().all(|(k, of)| e.get(*k).is_none_or(|n| of(n).as_ref() == Some(n))) && e.get("continues").is_none_or(|c| *c == json!(false))
        && e.get("quiet").is_none_or(|q| *q == json!(true)) && e.get("loud_ends").is_none_or(|n| n.as_u64().is_some_and(|n| n <= SAFE_MAX)) && e.get("failed").is_none_or(failed_ok)
        && (e.get("cut_by").is_none() || cut(e)) && e.get("answers").is_none_or(answers_ok) && e.get("heard").is_none_or(heard_ok)
}

/// One list a workspace sent, by the rules of `admit_entries` (cut where it passes `LISTS_MAX`) and with what a record
/// says of a bot's waits checked (`checked_waits`), as in the snapshots: for the lists the core relays outside the hub's
/// snapshots (chat.rs). An entry that needs no check is not copied.
pub fn admit_list(v: Option<&Value>, max: usize) -> (Value, Dropped) {
    let all = v.and_then(|v| v.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
    let (mut total, mut d) = (0, Dropped::default());
    let kept = admit_entries(all.iter().map(|e| if waits_ok(e) { Cow::Borrowed(e) } else { Cow::Owned(checked_waits(e.clone())) }), max, &mut std::collections::hash_map::DefaultHasher::new(), &mut total, &mut d);
    (Value::Array(kept), d)
}

/// A workspace's conversations and terminals as the hub takes them in, with the fingerprint of what was taken and its
/// size written out.
pub struct Lists { pub sessions: Vec<Value>, pub ptys: Vec<Value>, pub fingerprint: u64, pub bytes: usize }

/// The lists of workspace `name` (from its snapshot, `extra` its engine catalog version — it goes into the fingerprint)
/// by the rules of `admit_entries`, moved and not copied, within one budget of `LISTS_MAX`. Terminals go first: at most
/// 200 small ones, so conversations that overflow the budget cut off their own tail, not the terminals. A drop is warned
/// about, at most once a minute per workspace. Always Some: a snapshot over the budget is cut, no longer dropped whole —
/// the Option stays for the callers (api.rs `collect`).
pub fn admit_lists(hub: &Hub, name: &str, sessions: Option<Value>, ptys: Option<Value>, extra: u64) -> Option<Lists> { admit_lists_with(hub, name, sessions, ptys, &[extra]) }
/// `admit_lists` with several numbers of the snapshot in its fingerprint: a frame that differs from the one before only
/// in one of them — the engine catalog's version, the counter of the bots' items — is a new frame.
pub fn admit_lists_with(hub: &Hub, name: &str, sessions: Option<Value>, ptys: Option<Value>, extra: &[u64]) -> Option<Lists> {
    let mut fp = hub.fingerprints.build_hasher();
    let (mut total, mut d) = (0, Dropped::default());
    let ptys = admit_entries(entries(ptys).into_iter().map(Cow::Owned), PTYS_MAX, &mut fp, &mut total, &mut d);
    let mut sessions = admit_entries(entries(sessions).into_iter().map(checked_waits).map(Cow::Owned), SESSIONS_MAX, &mut fp, &mut total, &mut d);
    // (after the size of a record was judged: the mark is ours, not the workspace's; a part of the fingerprint — a mark alone is news)
    for s in sessions.iter_mut() { hub.marked(name, s); if let Some(m) = s.get("flow") { fp.write(m.to_string().as_bytes()); } if let Some(r) = s.get("room").and_then(|r| r.as_str()) { fp.write(r.as_bytes()); } }
    if d != Dropped::default() && hub.should_warn(name) {
        tracing::warn!("hub: snapshot of {name}: entries dropped for having no usable id — {}, over the limit ({SESSIONS_MAX} chats, {PTYS_MAX} terminals) — {}, larger than {} KiB — {}, not fitting into {} MiB for a snapshot — {}", d.bad, d.over, ENTRY_MAX / 1024, d.big, LISTS_MAX / 1024 / 1024, d.cut);
    }
    for x in extra { fp.write_u64(*x); }
    Some(Lists { sessions, ptys, fingerprint: fp.finish(), bytes: total })
}

/// What lookups found (`Pass`), by (project, conversation) — never by anything else a workspace says, which it could
/// change on every snapshot — for `LOOKUP_TTL`, for at most `LOOKUP_CACHE_MAX` pairs. When full, the oldest entry of the
/// project that holds the most goes: a workspace that keeps naming new conversations pushes out its own entries, not
/// those of the others.
pub struct Recent<V> { m: Mutex<HashMap<(String, String), (Instant, V)>> }
impl<V> Default for Recent<V> { fn default() -> Self { Self { m: Mutex::new(HashMap::new()) } } }
impl<V: Clone> Recent<V> {
    pub fn get(&self, project: &str, id: &str) -> Option<V> {
        let now = Instant::now();
        self.m.lock().unwrap().get(&(project.to_string(), id.to_string())).filter(|(at, _)| now.duration_since(*at) < LOOKUP_TTL).map(|(_, v)| v.clone())
    }
    pub fn put(&self, project: &str, id: &str, v: V) {
        let now = Instant::now();
        let key = (project.to_string(), id.to_string());
        let mut m = self.m.lock().unwrap();
        if !m.contains_key(&key) && m.len() >= LOOKUP_CACHE_MAX {
            m.retain(|_, (at, _)| now.duration_since(*at) < LOOKUP_TTL);
            if m.len() >= LOOKUP_CACHE_MAX {
                let mut held: HashMap<&str, usize> = HashMap::new();
                for (p, _) in m.keys() { *held.entry(p.as_str()).or_default() += 1; }
                let most = held.into_iter().max_by_key(|(_, n)| *n).map(|(p, _)| p.to_string());
                let oldest = m.iter().filter(|((p, _), _)| Some(p) == most.as_ref()).min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone());
                if let Some(k) = oldest { m.remove(&k); }
            }
        }
        m.insert(key, (now, v));
    }
    #[cfg(test)]
    fn len(&self) -> usize { self.m.lock().unwrap().len() }
}

/// One pass of lookups at the core (see `LOOKUP_BUDGET`): per project at most `LOOKUPS_AT_ONCE` at a time, every one over
/// by the deadline of the pass. The projects of the lookups that were not are noted, and left to the cache when the pass
/// ends.
pub struct Pass { deadline: Instant, lanes: Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>, late: Mutex<BTreeSet<String>> }
impl Pass {
    pub fn new(hub: &Hub) -> Self { Self { deadline: Instant::now() + hub.lookup_budget(), lanes: Default::default(), late: Default::default() } }
    /// `ask` for `project`, once one of the project's places is free — before the deadline: none starts past it; None — that
    /// and its answer did not come by the deadline (the project is noted late).
    pub async fn ask<T>(&self, project: &str, ask: impl std::future::Future<Output = T>) -> Option<T> {
        let lane = self.lanes.lock().unwrap().entry(project.to_string()).or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(LOOKUPS_AT_ONCE))).clone();
        let deadline = self.deadline;
        // (the deadline is looked at once the place is had: a lookup the deadline ends frees its place for the next one in the
        // line before that one's own end is seen — a timeout polls what it waits for first —, and that one would start past the
        // deadline, to be dropped at once, at the adapter that did not answer: a ninth lookup at a time there, and one more
        // for every place so freed)
        let answer = tokio::time::timeout_at(deadline, async move { let _place = lane.acquire_owned().await.ok()?; if Instant::now() >= deadline { return None } Some(ask.await) }).await;
        match answer { Ok(Some(v)) => Some(v), _ => { self.late.lock().unwrap().insert(project.to_string()); None } }
    }
    /// The pass is over: a project noted late is left to the cache for `SLOW_FOR` — told at most once a minute.
    pub fn end(self, hub: &Hub) {
        for p in self.late.into_inner().unwrap_or_default() {
            hub.mark_slow(&p);
            if hub.should_warn(&format!("{p}\u{0}lookups")) { tracing::warn!("hub: {p}: the core did not answer about the chats within {} s — Inbox takes them from memory for {} s more", hub.lookup_budget().as_secs(), SLOW_FOR.as_secs()); }
        }
    }
}

/// Recompute "Inbox" now (a card was dismissed) — the same debounced path as after a snapshot
pub fn refresh_derived(app: Arc<App>) { schedule_derived(app) }

/// A change of the snapshot: "Inbox" and the "Chat" status are computed again by the one task that does it (`Deriver`),
/// started on the first change.
fn schedule_derived(app: Arc<App>) {
    app.hub.derive.change();
    if !app.hub.derive.started.swap(true, Ordering::SeqCst) {
        tokio::spawn(async move {
            let a = app.clone();
            // one task for all the computations: a computation that panics must not take the next ones with it
            app.hub.derive.run(DERIVE_QUIET, DERIVE_MAX_WAIT, move || derive_within(a.clone())).await;
        });
    }
}

/// One derivation (`derive_once`), over by `DERIVE_BUDGET` whatever it waits for: the task that does them all is never
/// held longer. One that panics or runs out is told (running out at most once a minute); the next change computes again.
pub(crate) async fn derive_within(app: Arc<App>) {
    let budget = app.hub.derive_budget();
    match tokio::time::timeout(budget, futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(derive_once(app.clone())))).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => tracing::error!("hub: the count of Inbox failed — the next one comes with the next change"),
        Err(_) => { if app.hub.should_warn("\u{0}derive") { tracing::warn!("hub: the count of Inbox did not fit into {} s — cut off, the next one comes with the next change", budget.as_secs()); } }
    }
}

/// Recompute "Inbox" and the "Chat" status from the snapshot; to clients only on change
async fn derive_once(app2: Arc<App>) {
    let projects = app2.hub.projects.lock().unwrap().clone();
    let today = app2.hub.today.lock().unwrap().clone();
    let inbox = crate::api::inbox_from(&app2, &projects, &today).await;
    // notification channels: the transitions, to the channels the owner bound. It waits for nothing and stands first,
    // so that a slow push service does not delay it
    let _ = crate::channels::on_snapshot(&app2, &projects, &inbox);
    // "Inbox" and the "Chat" status go to the apps before push waits for its service: neither a slow push service nor
    // the budget of the derivation running out there holds them back
    let changed = { let mut cur = app2.hub.inbox.lock().unwrap(); if *cur != inbox { *cur = inbox.clone(); true } else { false } };
    if changed { let mut v = inbox.clone(); v["kind"] = json!("inbox"); let _ = app2.hub.tx.send(v); }
    let chat = crate::chat::status_from(&app2, &projects);
    let changed = { let mut cur = app2.hub.chat.lock().unwrap(); if *cur != chat { *cur = chat.clone(); true } else { false } };
    if changed { let mut v = chat; v["kind"] = json!("chat"); let _ = app2.hub.tx.send(v); }
    // what stands on the devices and is over by now (notesover.rs), before the new ones go: a slow push service holds up those alone
    crate::notesover::look(&app2);
    // push notifications: new pending requests and status transitions — by the snapshot difference
    crate::push::on_snapshot(&app2, &projects, &today, &inbox).await;
}

/// The changes not computed yet: the first and the last of them.
#[derive(Default)]
struct Debounce { first: Option<Instant>, last: Option<Instant> }
impl Debounce {
    fn change(&mut self, now: Instant) { if self.first.is_none() { self.first = Some(now); } self.last = Some(now); }
    /// When to compute: `quiet` after the last change, but no later than `max_wait` after the first; None — nothing changed
    fn deadline(&self, quiet: Duration, max_wait: Duration) -> Option<Instant> { Some((self.last? + quiet).min(self.first? + max_wait)) }
}

/// The values derived from the snapshot are computed by one task: a trailing debounce with a maximum wait, so that a
/// workspace sending frames without pause cannot put "Inbox", push and the channels off for everybody (it used to: every
/// frame cancelled the pending computation). A computation that runs is never cancelled — a change meanwhile is
/// computed after it.
#[derive(Default)]
pub(crate) struct Deriver { state: Mutex<Debounce>, wake: tokio::sync::Notify, started: AtomicBool }
impl Deriver {
    pub(crate) fn change(&self) { self.state.lock().unwrap().change(Instant::now()); self.wake.notify_one(); }
    /// Forever: wait for a change and its deadline, then `run` to its end.
    pub(crate) async fn run<F, Fut>(&self, quiet: Duration, max_wait: Duration, mut run: F) where F: FnMut() -> Fut, Fut: std::future::Future<Output = ()> {
        loop {
            loop {
                let deadline = self.state.lock().unwrap().deadline(quiet, max_wait);
                match deadline {
                    None => self.wake.notified().await,
                    Some(d) if Instant::now() >= d => break,
                    Some(d) => tokio::select! { _ = tokio::time::sleep_until(d) => {} _ = self.wake.notified() => {} },
                }
            }
            *self.state.lock().unwrap() = Debounce::default();
            run().await;
        }
    }
}

/// At most one snapshot of a workspace is taken in per `SNAPSHOT_EVERY`, or per `BIG_SNAPSHOT_EVERY` after one larger
/// than `BIG_SNAPSHOT` (`taken`): one that comes sooner waits, and a newer one takes the place of the one waiting — a
/// workspace that sends frames without pause costs the hub ten small snapshots a second, or one big one.
struct Gate<T> { every: Duration, last: Option<Instant>, waiting: Option<T> }
impl<T> Gate<T> {
    fn new() -> Self { Self { every: SNAPSHOT_EVERY, last: None, waiting: None } }
    /// The size of the snapshot just taken in (`take_in`): how long the next one waits after it
    fn taken(&mut self, size: usize) { self.every = if size > BIG_SNAPSHOT { BIG_SNAPSHOT_EVERY } else { SNAPSHOT_EVERY }; }
    /// A snapshot that came at `now`: the one to take in at once, or None — it waits
    fn offer(&mut self, v: T, now: Instant) -> Option<T> {
        match self.last {
            Some(t) if now < t + self.every => { self.waiting = Some(v); None }
            _ => { self.last = Some(now); self.waiting = None; Some(v) }
        }
    }
    /// When the waiting one may be taken in
    fn due(&self) -> Option<Instant> { self.waiting.as_ref().and(self.last).map(|t| t + self.every) }
    /// The waiting one, when its time has come
    fn take(&mut self, now: Instant) -> Option<T> {
        if self.due().map(|d| now >= d).unwrap_or(false) { self.last = Some(now); self.waiting.take() } else { None }
    }
}

/// Whether a frame of the event socket is a snapshot — told without building the whole frame (the frames that are not
/// snapshots are not looked at; a snapshot is parsed when it is taken in)
fn is_snapshot(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Kind<'a> { #[serde(borrow, default)] kind: Option<std::borrow::Cow<'a, str>> }
    serde_json::from_str::<Kind>(text).ok().and_then(|k| k.kind).as_deref() == Some("snapshot")
}

fn events_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(FRAME_MAX)).max_frame_size(Some(FRAME_MAX))
}
/// The core's event socket of one workspace, with the hub's limits on what comes through it
async fn connect_events(app: &App, name: &str) -> anyhow::Result<crate::CoreSocket> {
    app.core_ws(&format!("/projects/{name}/events"), Some(events_config())).await
}

/// A snapshot of workspace `name` (a frame that `is_snapshot`) into the hub (`admit_lists`): the project snapshot in
/// memory, a delta to clients, "Inbox" computed again. Unless what it brings is what the snapshot taken in before on this
/// subscription brought (`last`, its fingerprint): then nothing is kept, sent or computed for it. Its size, for the pace
/// of the next one (`Gate::taken`): the larger of the frame as it came (what parsing it costs) and of its lists as kept
/// (what goes to every app; the same entries written out again may come out longer).
pub(crate) fn take_in(app: &Arc<App>, name: &str, text: &str, last: &mut Option<u64>) -> usize {
    let Ok(mut v) = serde_json::from_str::<Value>(text) else { return text.len() };
    if v.get("kind").and_then(|k| k.as_str()) != Some("snapshot") { return text.len() }
    // agentd's stamp of its engine catalog: a number, nothing else
    let engines_v = v.get("engines_v").and_then(|e| e.as_u64()).unwrap_or(0);
    // agentd's counter of the writes of its bots' items (its botitems.rs `version`): a number — or nothing, from an
    // adapter that keeps no items. It is a part of the fingerprint: a frame that brings only a new count is taken in
    let items_v = v.get("items_v").and_then(|e| e.as_u64());
    // … and of what became of the messages of the host's inbox (its botinbox.rs `version`): the same, for the inbox
    let inbox_v = v.get("inbox_v").and_then(|e| e.as_u64());
    // … and of the events its bots' workers' progress took (its botprogress.rs `version`): not a part of the fingerprint — a
    // frame of a worker's event brings a record of it that moved —, and followed whatever the lists bring
    crate::botprogress::frame(app, name, v.get("progress_v").and_then(|e| e.as_u64()));
    // … and of the requests its bots asked of the host (its botrequests.rs `version`): the same way — the service reads
    // them (botrequests.rs)
    crate::botrequests::frame(app, name, v.get("requests_v").and_then(|e| e.as_u64()));
    let Some(l) = admit_lists_with(&app.hub, name, v.get_mut("sessions").map(Value::take), v.get_mut("ptys").map(Value::take), &[engines_v, items_v.map(|n| n.wrapping_add(1)).unwrap_or(0), inbox_v.map(|n| n.wrapping_add(1)).unwrap_or(0)]) else { return text.len() };
    let size = text.len().max(l.bytes);
    if *last == Some(l.fingerprint) { return size }
    *last = Some(l.fingerprint);
    // the items were written since the service read them: its copies of this workspace's bots are read again
    crate::botitems::frame(app, name, items_v);
    // what became of the messages of the host's inbox there changed: the service asks the states (botinbox.rs)
    crate::botinbox::frame(app, name, inbox_v);
    let (sessions, ptys) = (Value::Array(l.sessions), Value::Array(l.ptys));
    let (mut engines_moved, mut step_moved, mut room_moved, mut asked_moved) = (false, false, false, false);
    {
        let mut cur = app.hub.projects.lock().unwrap();
        if let Some(p) = cur.iter_mut().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)) {
            // the catalog's stamp moved since the hub took one in — an engine installed there; whatever the subscription went
            // through meanwhile (a reconnect leaves `hub` false, and the workspace did not stop: the base look would not see it).
            // Once: the stamp taken in is the one the next snapshot is compared with
            engines_moved = p.get("engines_v").and_then(|e| e.as_u64()).is_some_and(|was| was != engines_v);
            step_moved = steps_of(p.get("sessions")) != steps_of(Some(&sessions));
            room_moved = rooms_of(p.get("sessions")) != rooms_of(Some(&sessions));
            asked_moved = asked_in(p.get("sessions")) != asked_in(Some(&sessions));
            p["sessions"] = sessions.clone(); p["ptys"] = ptys.clone(); p["reachable"] = json!(true); p["hub"] = json!(true); p["engines_v"] = json!(engines_v);
        }
    }
    // … the settings files of its bots on any installed engine are laid again from the new catalog (bots.rs)
    if engines_moved { crate::bots::on_engines_changed(app, name); }
    // … and the run of a workflow is looked at now, when the chat of a step has come to rest, or asks for something (flowrun.rs)
    if step_moved { crate::flowrun::wake(app); }
    // … the chats of the rooms: who thinks, who waits (roomrun.rs) — when one of them has moved: a frame comes with every step of any chat of the workspace
    if room_moved { crate::roomrun::frame(app, name); }
    // … and a bot's main chat that has gone to the bot's new engine is known to have (botaccount.rs)
    crate::botaccount::frame(app, name);
    // … and a request that waits there no more goes from the devices (notesover.rs): "Inbox" are counted a moment later
    if asked_moved { crate::notesover::look(app); }
    // … and what of it the owner has not read yet (readmarks.rs): the apps have the number before they see the chat at rest
    crate::readmarks::frame(app, name, sessions.as_array().map(|a| a.as_slice()).unwrap_or(&[]));
    let _ = app.hub.tx.send(json!({ "kind": "project", "name": name, "sessions": sessions, "ptys": ptys, "reachable": true, "engines_v": engines_v }));
    schedule_derived(app.clone());
    size
}

/// The chats of the steps of the workflows among the records, with what they do now.
fn steps_of(list: Option<&Value>) -> Vec<(String, String)> {
    let s = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    list.and_then(|l| l.as_array()).into_iter().flatten().filter(|v| v.get("flow").is_some()).map(|v| (s(v, "id"), s(v, "status"))).collect()
}

/// How many requests for the owner wait in which chat among the records.
fn asked_in(list: Option<&Value>) -> Vec<(&str, u64)> {
    list.and_then(|l| l.as_array()).into_iter().flatten().filter_map(|v| Some((v.get("id")?.as_str()?, v.get("pending")?.as_u64().filter(|n| *n > 0)?))).collect()
}

/// The chats of the bots in rooms among the records, and the workers they have started.
fn rooms_of(list: Option<&Value>) -> Vec<&Value> {
    let all = || list.and_then(|l| l.as_array()).into_iter().flatten();
    let hidden: std::collections::HashSet<&str> = all().filter(|v| v.get("room").is_some()).filter_map(|v| v.get("id")?.as_str()).collect();
    if hidden.is_empty() { return vec![] }
    all().filter(|v| v.get("room").is_some() || v.pointer("/bot/by").and_then(|b| b.as_str()).is_some_and(|b| hidden.contains(b))).collect()
}

/// Start of the hub background loop (once, at service start): a base snapshot every 30 s + agentd
/// subscriptions.
pub fn start(app: Arc<App>) {
    if app.hub.started.swap(true, std::sync::atomic::Ordering::SeqCst) { return; }
    // the troubles of the server are asked for by a loop of their own: the base look below waits for Coder and Incus, and it waits longest
    // when the server is sick (troubles.rs)
    crate::troubles::start(app.clone());
    tokio::spawn(async move {
        // the base snapshot is heavy (the core asks Coder and Incus for every project) — every 30 s; in between, every 5 s,
        // one cheap question about workspace memory: a workspace that got tight or lost a process is shown at once
        let mut memory_seen = String::new();
        let mut last_base: Option<std::time::Instant> = None;
        loop {
            let memory_now = app.core_get("/system/pressure/state").await.map(|v| v.to_string()).unwrap_or_else(|_| memory_seen.clone());
            // … or at once when a workspace the host wakes is up (botwake.rs): the inbox delivers once the hub sees it running
            let wanted = crate::botwake::base_wanted(&app);
            let due = last_base.map(|t| t.elapsed() >= std::time::Duration::from_secs(BASE_SECS)).unwrap_or(true) || wanted;
            if !due && memory_now == memory_seen { tokio::time::sleep(std::time::Duration::from_secs(MEMORY_POLL_SECS)).await; continue }
            memory_seen = memory_now;
            last_base = Some(std::time::Instant::now());
            let began = chrono::Utc::now().timestamp_millis();
            match crate::api::collect(&app).await {
                Ok(c) => {
                    { *app.hub.today.lock().unwrap() = c.today.clone(); }
                    // the base project list; sessions/terminals of subscribed workspaces come from their latest
                    // snapshots
                    let mut merged = c.projects.clone();
                    {
                        let cur = app.hub.projects.lock().unwrap();
                        for p in merged.iter_mut() {
                            let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                            if let Some(old) = cur.iter().find(|o| o.get("name").and_then(|n| n.as_str()) == Some(name.as_str())) {
                                if old.get("hub").and_then(|h| h.as_bool()) == Some(true) {
                                    // a safeguard: if the fresh core list knows sessions or terminals missing from the latest
                                    // subscription snapshot (a missed frame), take the fresh one — otherwise the lag would live
                                    // until the next event
                                    let ids = |v: &Value| -> std::collections::BTreeSet<String> { v.as_array().map(|a| a.iter().filter_map(|s| s.get("id").and_then(|i| i.as_str()).map(str::to_string)).collect()).unwrap_or_default() };
                                    // (one that runs and did not answer has no list at all: that is none that is newer)
                                    let answered = p["reachable"] == true || p["status"] != "running";
                                    let stale = answered && (ids(&old["sessions"]) != ids(&p["sessions"]) || ids(&old["ptys"]) != ids(&p["ptys"]));
                                    if stale { tracing::info!("hub: the snapshot of {name} fell behind the core — refreshed by the base one"); }
                                    else { p["sessions"] = old["sessions"].clone(); p["ptys"] = old["ptys"].clone(); if answered { p["reachable"] = old["reachable"].clone(); } }
                                    p["hub"] = json!(true);
                                }
                            }
                        }
                    }
                    *app.hub.projects.lock().unwrap() = merged;
                    app.hub.loaded.store(true, std::sync::atomic::Ordering::SeqCst);
                    // what the owner has not read yet in the workspaces that answer (readmarks.rs)
                    let there = app.hub.projects.lock().unwrap().clone();
                    for p in there.iter().filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running") && p.get("reachable") == Some(&json!(true))) {
                        crate::readmarks::frame(&app, p.get("name").and_then(|n| n.as_str()).unwrap_or(""), p.get("sessions").and_then(|s| s.as_array()).map(|a| a.as_slice()).unwrap_or(&[]));
                    }
                    crate::readmarks::only(&app, &c.projects.iter().filter_map(|p| p.get("name")?.as_str()).collect());
                    // what each workspace is now: a stop of the owner's seen — dated by the core's answer, not by the start of the
                    // look (`collect` asks the core about every project for seconds) —, a wake of the host's that ended (botwake.rs)
                    crate::botwake::on_snapshot(&app, &c.projects, began, chrono::Utc::now().timestamp_millis());
                    let _ = app.hub.tx.send(app.hub.snapshot());
                    schedule_derived(app.clone());
                    // subscriptions: add newly started ones, drop stopped ones
                    let running: Vec<String> = c.projects.iter().filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running")).filter_map(|p| p.get("name")?.as_str().map(str::to_string)).collect();
                    // bots' settings files saved while their workspace was stopped: written now that it runs (bots.rs)
                    crate::bots::on_running(&app, &running);
                    // … and the core's verdict on their spending, for the turns their bots start by themselves (botspend.rs)
                    crate::botspend::on_running(&app, &running);
                    // … and the new sign-ins their bots owe their open conversations (botaccount.rs)
                    crate::botaccount::on_running(&app, &running);
                    // … and the items of the bots of a workspace that has just started are read into the service's copy
                    crate::botitems::on_running(&app, &running);
                    // … and the requests of their bots whose read did not go, or whose outcomes have not gone back (botrequests.rs)
                    crate::botrequests::on_running(&app, &running);
                    // … and the copies of the bots' jobs in their homes that are behind (botjobs.rs)
                    crate::botjobs::on_running(&app, &running);
                    let mut subs = app.hub.subs.lock().unwrap();
                    subs.retain(|name, h| { let keep = running.contains(name) && !h.is_finished(); if !keep { h.abort(); } keep });
                    for name in running {
                        if !subs.contains_key(&name) {
                            let app2 = app.clone(); let n2 = name.clone();
                            subs.insert(name, tokio::spawn(async move { subscribe_loop(app2, n2).await }));
                        }
                    }
                }
                Err(e) => tracing::warn!("hub: base snapshot: {e:#}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(MEMORY_POLL_SECS)).await;
        }
    });
}

/// Subscription to one workspace: snapshots from agentd through the core → the project snapshot in memory → a delta to clients;
/// reconnect 3 → 30 s.
async fn subscribe_loop(app: Arc<App>, name: String) {
    let mut wait = 3u64;
    loop {
        match connect_events(&app, &name).await {
            Ok(mut ws) => {
                wait = 3;
                // the adapter answers — it has just started, or the service has: the bots' settings files behind their records
                // are written now, and the adapter hears they are fresh (bots.rs `on_subscribed`)
                { let (app, name) = (app.clone(), name.clone()); tokio::spawn(async move { crate::bots::on_subscribed(&app, &name).await; }); }
                // … and what its adapter can, as the service sees it now (botadapter.rs)
                { let (app, name) = (app.clone(), name.clone()); tokio::spawn(async move { crate::botadapter::look(&app, &name).await; }); }
                let mut gate = Gate::new();
                // the fingerprint of the snapshot taken in last on this connection: a new connection takes its first one in
                let mut last = None;
                loop {
                    let due = gate.due();
                    tokio::select! {
                        m = ws.next() => {
                            // a frame over the limit is an error of the socket: the subscription is dropped and made again
                            let text = match m { Some(Ok(TMsg::Text(t))) => t, Some(Ok(TMsg::Close(_))) | Some(Err(_)) | None => break, _ => continue };
                            if !is_snapshot(&text) { continue }
                            if let Some(t) = gate.offer(text, Instant::now()) { gate.taken(take_in(&app, &name, &t, &mut last)); }
                        }
                        _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                            if let Some(t) = gate.take(Instant::now()) { gate.taken(take_in(&app, &name, &t, &mut last)); }
                        }
                    }
                }
                // the newest snapshot the workspace sent, if it was still waiting
                if let Some(t) = gate.waiting.take() { take_in(&app, &name, &t, &mut last); }
                tracing::info!("hub: the subscription to {name} broke off — reconnecting in {wait} s");
            }
            Err(e) => tracing::warn!("hub: {name}: {e:#} — trying again in {wait} s"),
        }
        {
            let mut cur = app.hub.projects.lock().unwrap();
            if let Some(p) = cur.iter_mut().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name.as_str())) { p["hub"] = json!(false); }
        }
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        wait = (wait * 2).min(30);
    }
}

/// `GET /agents/api/hub` — the client WebSocket: a full snapshot on connect, then hub events; a ping every `PING_EVERY`, and an app
/// that says nothing for `CLIENT_SILENT` is let go.
pub async fn ws(State(app): State<Arc<App>>, watch: Option<axum::Extension<crate::panelgate::SessionWatch>>, ws: WebSocketUpgrade) -> Response {
    // let in on a session (the login enforced): the app's socket ends with it (panelgate.rs); otherwise as it always was
    ws.on_upgrade(move |sock| async move { crate::panelgate::until_ended(watch.map(|w| w.0), client(app, sock)).await; })
}

/// An app connected to the hub (`client`): counted in `Hub::apps` while it is — the count goes back however the socket ends (a close, an
/// error of the socket, a send that fails, the task dropped or its panic): the seat goes with the task's frame.
struct Seat<'a>(&'a Hub);
impl<'a> Seat<'a> {
    fn take(hub: &'a Hub) -> Self { hub.apps.fetch_add(1, Ordering::SeqCst); Seat(hub) }
}
impl Drop for Seat<'_> { fn drop(&mut self) { self.0.apps.fetch_sub(1, Ordering::SeqCst); } }

/// A frame to an app (`client`), taken within `silent` — else the app is let go (false, as for a send that fails): a socket whose
/// buffers stay full is one gone with no close, and a write to it would wait for the system to give it up. While the hub writes it does
/// not listen: the time the write took is not the app's silence (`heard` moves by it) — a slow app taking a large snapshot is alive.
async fn out(sock: &mut WebSocket, m: Message, silent: Duration, heard: &mut Instant) -> bool {
    let t = Instant::now();
    let sent = tokio::time::timeout(silent, sock.send(m)).await;
    *heard += t.elapsed();
    matches!(sent, Ok(Ok(())))
}

async fn client(app: Arc<App>, mut sock: WebSocket) {
    // (the app is counted from now until it is gone, whichever way it goes: `Seat`)
    let _seat = Seat::take(&app.hub);
    // (when the app said anything last — a `Pong`, a text —, when a text frame went to it last: `CLIENT_SILENT`, `TEXT_PING_AFTER`)
    let (ping_every, silent) = app.hub.alive_times();
    let (mut heard, mut said) = (Instant::now(), Instant::now());
    let mut rx = app.hub.tx.subscribe();
    // (the progress of the workers moved while no app was connected: read once, now that one is — botprogress.rs)
    crate::botprogress::on_client(&app);
    if !out(&mut sock, Message::Text(app.hub.snapshot().to_string().into()), silent, &mut heard).await { return; }
    // spending limits — right away, like the derived values
    if let Ok(st) = crate::api::settings_of(&app) { let limits = st.get("limits").cloned().unwrap_or(json!([])); if !out(&mut sock, Message::Text(json!({ "kind": "limits", "limits": limits }).to_string().into()), silent, &mut heard).await { return; } }
    // derived values right away: the client has "Inbox" and the "Chat" status before
    // the first change
    let (inbox, chat) = app.hub.derived();
    for (mut v, kind) in [(inbox, "inbox"), (chat, "chat")] {
        if v.is_null() { continue }
        v["kind"] = json!(kind);
        if !out(&mut sock, Message::Text(v.to_string().into()), silent, &mut heard).await { return; }
    }
    // what the owner has not read yet (readmarks.rs): all of it, then what changes
    if !out(&mut sock, Message::Text(crate::readmarks::greeting(&app).to_string().into()), silent, &mut heard).await { return; }
    let mut ping = tokio::time::interval_at(Instant::now() + ping_every, ping_every);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // (in this order: what the app said is read before its silence is weighed, and neither the silence nor the ping waits behind a
        // stream of frames)
        tokio::select! {
            biased;
            // anything the app says is a sign of life; a client ping — answer with pong: after the network returns the browser checks
            // this way whether the socket is alive
            m = sock.recv() => match m {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(m)) => {
                    heard = Instant::now();
                    if let Message::Text(t) = m { if t.contains("\"ping\"") { if !out(&mut sock, Message::Text("{\"kind\":\"pong\"}".into()), silent, &mut heard).await { return; } said = Instant::now(); } }
                }
            },
            // nothing from the app for `CLIENT_SILENT`: gone with no close
            _ = tokio::time::sleep_until(heard + silent) => return,
            _ = ping.tick() => { if !out(&mut sock, Message::Ping(Default::default()), silent, &mut heard).await { return; } }
            r = rx.recv() => {
                // (fallen behind: the snapshot in place of the frames it could not take says so — the app reads back what it may have
                // missed, botrequests.rs `changed`; the greeting and the snapshot of every half a minute do not)
                let (v, lagged) = match r { Ok(v) => (v, false), Err(broadcast::error::RecvError::Lagged(_)) => { let mut s = app.hub.snapshot(); s["lagged"] = json!(true); (s, true) } Err(broadcast::error::RecvError::Closed) => return };
                if !out(&mut sock, Message::Text(v.to_string().into()), silent, &mut heard).await { return; }
                // (… and the marks of what was read among them: said whole again)
                if lagged && !out(&mut sock, Message::Text(crate::readmarks::greeting(&app).to_string().into()), silent, &mut heard).await { return; }
                said = Instant::now();
            }
            _ = tokio::time::sleep_until(said + TEXT_PING_AFTER) => { if !out(&mut sock, Message::Text("{\"kind\":\"ping\"}".into()), silent, &mut heard).await { return; } said = Instant::now(); }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a snapshot may bring in: entries with a plain id, at most so many per project; the rest is dropped before it
    /// is kept or sent to the apps.
    #[tokio::test]
    async fn snapshots_bring_in_plain_ids_within_limits() {
        let many: Vec<Value> = (0..SESSIONS_MAX + 5).map(|i| json!({ "id": format!("s{i}") })).collect();
        let (kept, d) = admit_list(Some(&json!(many)), SESSIONS_MAX);
        assert_eq!((kept.as_array().unwrap().len(), d), (SESSIONS_MAX, Dropped { over: 5, ..Default::default() }));
        let mixed = json!([{ "id": "s1" }, { "id": "../../victim?" }, { "id": "" }, { "title": "no id" }, "text", { "id": 5 }, { "id": "%41bc" }, { "id": "s2" }]);
        assert_eq!(admit_list(Some(&mixed), 10), (json!([{ "id": "s1" }, { "id": "s2" }]), Dropped { bad: 6, ..Default::default() }));
        assert_eq!(admit_list(None, 10).0, json!([]));
        assert!(is_snapshot(r#"{"kind":"snapshot","sessions":[]}"#) && !is_snapshot(r#"{"kind":"delta"}"#) && !is_snapshot("not json") && !is_snapshot("[]"));
        // a frame end to end: what is kept and what the apps get
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        let ptys: Vec<Value> = (0..PTYS_MAX + 1).map(|i| json!({ "id": format!("p{i}") })).collect();
        let frame = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "waiting" }, { "id": "../../victim?", "status": "waiting" }], "ptys": ptys, "engines_v": 3 }).to_string();
        let mut rx = app.hub.tx.subscribe();
        take_in(&app, "ws", &frame, &mut None);
        let p = app.hub.snapshot()["projects"][0].clone();
        assert_eq!((p["sessions"].clone(), p["ptys"].as_array().unwrap().len(), p["engines_v"].clone()), (json!([{ "id": "s1", "status": "waiting" }]), PTYS_MAX, json!(3)));
        let delta = rx.recv().await.unwrap();
        assert_eq!((delta["sessions"].clone(), delta["ptys"].as_array().unwrap().len()), (json!([{ "id": "s1", "status": "waiting" }]), PTYS_MAX));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The list of the conversations of the chat's workspace (chat.rs: through the core, outside the snapshots) takes what a
    /// record says of a bot's waits as the snapshots do. What a record says of a bot's turns without a price and of its
    /// worker's way in is the workspace's word too: a count the app may count with, one of agentd's words — anything else is
    /// left out, in the snapshots and in the lists the core relays; the rest of the record comes in.
    #[tokio::test]
    async fn what_a_record_says_of_its_unpriced_turns_and_its_way_in_is_checked() {
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        let w = |entry: Value| json!({ "id": "a1b2c3d4e5f6", "kind": "worker", "by": "c1", "task": "t", "entry": entry });
        let sessions = json!([{ "id": "s1", "unpriced_turns": 3, "bot": w(json!("chat")) }, { "id": "s2", "unpriced_turns": "many", "bot": w(json!("workspace")) }, { "id": "s3", "unpriced_turns": 1e300, "bot": w(json!("account")) },
            { "id": "s4", "unpriced_turns": 9_007_199_254_740_992u64, "bot": w(json!("<b>vip</b>")) }, { "id": "s5", "unpriced_turns": -1, "bot": w(json!(7)) }]);
        let want = json!([{ "id": "s1", "unpriced_turns": 3, "bot": w(json!("chat")) }, { "id": "s2", "bot": w(json!("workspace")) }, { "id": "s3", "bot": w(json!("account")) },
            { "id": "s4", "bot": { "id": "a1b2c3d4e5f6", "kind": "worker", "by": "c1", "task": "t" } }, { "id": "s5", "bot": { "id": "a1b2c3d4e5f6", "kind": "worker", "by": "c1", "task": "t" } }]);
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": sessions, "ptys": [] }).to_string(), &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], want);
        assert_eq!(admit_list(Some(&sessions), SESSIONS_MAX).0, want);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a record says a conversation its budget holds has spent comes in as numbers, or not at all.
    #[test]
    fn what_a_record_says_its_budget_holds_is_checked() {
        let ok = json!({ "spent_usd": 0.6, "budget_usd": 0.5, "unpriced_turns": 2 });
        let list = json!([{ "id": "s1", "waits_for": "budget", "budget": ok }, { "id": "s2", "waits_for": "budget", "budget": { "spent_usd": "a lot", "budget_usd": 0.5, "unpriced_turns": 0 } },
            { "id": "s3", "budget": { "spent_usd": 1e300, "budget_usd": 0.5, "unpriced_turns": 0 } }, { "id": "s4", "budget": { "spent_usd": 0.1, "budget_usd": 0.5, "unpriced_turns": -1 } }, { "id": "s5", "budget": 7 },
            { "id": "s6", "budget": { "spent_usd": 0.1, "budget_usd": 0.5, "unpriced_turns": 0, "evil": "<b>" } }]);
        assert_eq!(admit_list(Some(&list), SESSIONS_MAX).0, json!([{ "id": "s1", "waits_for": "budget", "budget": ok }, { "id": "s2", "waits_for": "budget" }, { "id": "s3" }, { "id": "s4" }, { "id": "s5" },
            { "id": "s6", "budget": { "spent_usd": 0.1, "budget_usd": 0.5, "unpriced_turns": 0 } }]));
    }

    /// What a record says of the usage limit that holds a bot's conversation: `waits_for: "limit"` comes in, `limit_until` as a
    /// time the app may count with — in a snapshot and in a list outside them; anything else is left out. The owner's pause too:
    /// `waits_for: "pause"`; and the core's spending stop: `"host_limit"`. A worker's continuation called off: `continues:
    /// false`, nothing else of it; one the day budget puts off: `waits_for: "day_budget"` with its `wait_until`.
    #[tokio::test]
    async fn what_a_record_says_of_the_limit_that_holds_it_is_checked() {
        let list = json!([{ "id": "s1", "waits_for": "limit", "limit_until": 1_797_000_000_000u64 }, { "id": "s2", "waits_for": "limit" }, { "id": "s3", "waits_for": "limited", "limit_until": "at two" },
            { "id": "s4", "limit_until": 9_007_199_254_740_992u64 }, { "id": "s5", "limit_until": -1 }, { "id": "s6", "waits_for": "pause" }, { "id": "s7", "waits_for": "paused" }, { "id": "s8", "waits_for": "settings" },
            { "id": "s9", "waits_for": "host_limit" }, { "id": "s10", "waits_for": "host" }, { "id": "s11", "waits_for": "limit", "limit_until": 1_797_000_000_000u64, "continues": false },
            { "id": "s12", "continues": true }, { "id": "s13", "continues": "no" }, { "id": "s14", "waits_for": "day_budget", "wait_until": 1_797_000_000_000u64 }, { "id": "s15", "waits_for": "day" },
            { "id": "s16", "queue_until": 1_797_000_000_000u64 }, { "id": "s17", "queue_until": "at two" }, { "id": "s18", "cut_by": "restart" }, { "id": "s19", "cut_by": "<b>you</b>" }, { "id": "s20", "cut_by": true }]);
        let want = json!([{ "id": "s1", "waits_for": "limit", "limit_until": 1_797_000_000_000u64 }, { "id": "s2", "waits_for": "limit" }, { "id": "s3" }, { "id": "s4" }, { "id": "s5" }, { "id": "s6", "waits_for": "pause" }, { "id": "s7" }, { "id": "s8", "waits_for": "settings" },
            { "id": "s9", "waits_for": "host_limit" }, { "id": "s10" }, { "id": "s11", "waits_for": "limit", "limit_until": 1_797_000_000_000u64, "continues": false },
            { "id": "s12" }, { "id": "s13" }, { "id": "s14", "waits_for": "day_budget", "wait_until": 1_797_000_000_000u64 }, { "id": "s15" }, { "id": "s16", "queue_until": 1_797_000_000_000u64 }, { "id": "s17" }, { "id": "s18", "cut_by": "restart" }, { "id": "s19" }, { "id": "s20" }]);
        assert_eq!(admit_list(Some(&list), SESSIONS_MAX), (want.clone(), Dropped::default()));
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], want);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a record says of a bot's new sign-in that waits is the workspace's word: `account_next` comes in as `{account, at,
    /// why}` — a plain account's id or null, a time the app may count with, one of agentd's words —, nothing more of it (an
    /// environment it would carry is no field of it); anything else is left out — in the snapshots and in the lists outside them.
    #[tokio::test]
    async fn what_a_record_says_of_its_new_sign_in_is_checked() {
        let list = json!([{ "id": "s1", "account_next": { "account": "claude-9z9z", "at": 1_797_000_000_000u64, "why": "turn" } }, { "id": "s2", "account_next": { "account": null, "at": 7, "why": "terminal" } },
            { "id": "s3", "account_next": { "account": "claude-9z9z", "at": 7, "why": "exit", "env": { "ANTHROPIC_API_KEY": "sk-1" } } }, { "id": "s4", "account_next": { "account": "../x", "at": 7, "why": "turn" } },
            { "id": "s5", "account_next": { "account": "claude-9z9z", "at": -1, "why": "turn" } }, { "id": "s6", "account_next": { "account": "claude-9z9z", "at": 7, "why": "soon" } }, { "id": "s7", "account_next": "claude-9z9z" }]);
        let want = json!([{ "id": "s1", "account_next": { "account": "claude-9z9z", "at": 1_797_000_000_000u64, "why": "turn" } }, { "id": "s2", "account_next": { "account": null, "at": 7, "why": "terminal" } },
            { "id": "s3", "account_next": { "account": "claude-9z9z", "at": 7, "why": "exit" } }, { "id": "s4" }, { "id": "s5" }, { "id": "s6" }, { "id": "s7" }]);
        assert_eq!(admit_list(Some(&list), SESSIONS_MAX), (want.clone(), Dropped::default()));
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], want);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a record says of a change of engine is the workspace's word: the choice that waits (`engine_next`) and the engine just left
    /// (`engine_left`) come in by their fields alone — an engine, an account and a moment of their shape, or nothing of the mark; a model, a
    /// mode, a word of the wait that is none — nothing in its place —, never the environment of a sign-in; in the snapshots and in the lists
    /// outside them.
    #[tokio::test]
    async fn what_a_record_says_of_its_engines_is_checked() {
        let whole = json!({ "agent": "codex", "model": "gpt-6.2-sol", "effort": "high", "tier": "fast", "account": "codex-1a2b", "mode": { "from": "default", "to": "untrusted" }, "back": false, "at": 1_797_000_000_000u64, "waits": "tasks", "tasks": 2 });
        let bare = json!({ "agent": "pi", "model": null, "effort": null, "tier": null, "account": null, "mode": null, "back": false, "at": 7, "waits": null, "tasks": 0 });
        let mut called = bare.clone(); called["waits"] = json!("call");
        let mut leaky = whole.clone(); leaky["env"] = json!({ "OPENAI_API_KEY": "sk-1" }); leaky["unset"] = json!(["X"]);
        let odd = json!({ "agent": "pi", "model": "m".repeat(121), "effort": ["high"], "tier": "a b", "mode": "bypass", "back": "yes", "at": 7, "waits": "for ever", "tasks": -1 });
        let left = json!({ "agent": "claude", "model": "claude-fable-5-2[1m]", "account": "" });
        let list = json!([{ "id": "s1", "engine_next": whole, "engine_left": left }, { "id": "s2", "engine_next": leaky, "engine_left": { "agent": "claude", "env": { "K": "sk-1" } } }, { "id": "s3", "engine_next": { "agent": "pi", "at": 7 } }, { "id": "s4", "engine_next": odd }, { "id": "s10", "engine_next": { "agent": "pi", "at": 7, "waits": "call" } },
            { "id": "s5", "engine_next": { "agent": "../x", "at": 7 } }, { "id": "s6", "engine_next": { "agent": "codex" } }, { "id": "s7", "engine_next": { "agent": "codex", "at": 7, "account": "../x" } }, { "id": "s8", "engine_next": "codex", "engine_left": 5 }, { "id": "s9", "engine_next": null }]);
        let want = json!([{ "id": "s1", "engine_next": whole, "engine_left": left }, { "id": "s2", "engine_next": whole, "engine_left": { "agent": "claude", "model": null, "account": null } }, { "id": "s3", "engine_next": bare }, { "id": "s4", "engine_next": bare }, { "id": "s10", "engine_next": called }, { "id": "s5" }, { "id": "s6" }, { "id": "s7" }, { "id": "s8" }, { "id": "s9" }]);
        assert_eq!(admit_list(Some(&list), SESSIONS_MAX), (want.clone(), Dropped::default()));
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], want);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Why its last told turn broke (`failed`) comes in as a text — an empty one too: not known —; anything else is left out, in the snapshots
    /// and in the lists outside them.
    #[tokio::test]
    async fn why_a_turn_broke_is_taken_as_a_text_alone() {
        let (long, longer) = ("ñ".repeat(FAILED_MAX), "ñ".repeat(FAILED_MAX + 1));
        let list = json!([{ "id": "s1", "failed": "Overloaded" }, { "id": "s2", "failed": "" }, { "id": "s3", "failed": true }, { "id": "s4", "failed": { "x": 1 } }, { "id": "s5", "failed": null }, { "id": "s6", "failed": long }, { "id": "s7", "failed": longer }, { "id": "s8" }]);
        let want = json!([{ "id": "s1", "failed": "Overloaded" }, { "id": "s2", "failed": "" }, { "id": "s3" }, { "id": "s4" }, { "id": "s5" }, { "id": "s6", "failed": long }, { "id": "s7" }, { "id": "s8" }]);
        assert_eq!(admit_list(Some(&list), SESSIONS_MAX), (want.clone(), Dropped::default()));
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], want);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record's word that its last turn ended quietly is the workspace's: `quiet` comes in as `true`, the one word agentd gives,
    /// and the count of the turns that did not (`loud_ends`) as a count the app may count with; anything else is left out — in the
    /// snapshots and in the lists outside them.
    #[tokio::test]
    async fn a_quiet_end_of_a_turn_is_taken_as_true_alone() {
        let list = json!([{ "id": "s1", "quiet": true, "loud_ends": 7 }, { "id": "s2", "quiet": false, "loud_ends": -1 }, { "id": "s3", "quiet": "yes", "loud_ends": "7" }, { "id": "s4", "quiet": 1, "loud_ends": 9_007_199_254_740_992u64 },
            { "id": "s5", "quiet": { "x": true }, "loud_ends": 1.5 }, { "id": "s6", "loud_ends": 0 }]);
        let want = json!([{ "id": "s1", "quiet": true, "loud_ends": 7 }, { "id": "s2" }, { "id": "s3" }, { "id": "s4" }, { "id": "s5" }, { "id": "s6", "loud_ends": 0 }]);
        assert_eq!(admit_list(Some(&list), SESSIONS_MAX), (want.clone(), Dropped::default()));
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], want);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_list_outside_the_snapshots_checks_what_a_record_says_of_the_waits() {
        let list = json!([{ "id": "s1", "waits_for": "budget", "wait_until": 1_797_000_000_000u64 }, { "id": "s2", "waits_for": "slot" }, { "id": "s3", "waits_for": "<b>you</b>", "wait_until": "tomorrow" },
            { "id": "s4", "waits_for": 7, "wait_until": 9_007_199_254_740_992u64 }, { "id": "s5", "wait_until": -5 }]);
        let (kept, d) = admit_list(Some(&list), SESSIONS_MAX);
        assert_eq!((kept, d), (json!([{ "id": "s1", "waits_for": "budget", "wait_until": 1_797_000_000_000u64 }, { "id": "s2", "waits_for": "slot" }, { "id": "s3" }, { "id": "s4" }, { "id": "s5" }]), Dropped::default()));
    }

    /// What the record of a conversation says of a bot's waits is the workspace's word: `waits_for` comes in as one of
    /// agentd's words, `wait_until` as a time the app may count with — anything else is left out, and the rest of the
    /// record comes in.
    #[tokio::test]
    async fn what_a_record_says_of_a_bots_waits_is_checked() {
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        let frame = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle", "waits_for": "budget", "wait_until": 1_797_000_000_000u64 }, { "id": "s2", "status": "idle", "waits_for": "slot" },
            { "id": "s3", "status": "idle", "waits_for": "<b>you</b>", "wait_until": "tomorrow" }, { "id": "s4", "status": "idle", "waits_for": 7, "wait_until": 9_007_199_254_740_992u64 }, { "id": "s5", "status": "idle", "wait_until": -5 }], "ptys": [] }).to_string();
        take_in(&app, "ws", &frame, &mut None);
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"], json!([{ "id": "s1", "status": "idle", "waits_for": "budget", "wait_until": 1_797_000_000_000u64 }, { "id": "s2", "status": "idle", "waits_for": "slot" },
            { "id": "s3", "status": "idle" }, { "id": "s4", "status": "idle" }, { "id": "s5", "status": "idle" }]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A snapshot is taken in by its structure, not only by its bytes: an entry larger than 16 KiB written out is dropped;
    /// a snapshot whose kept lists come to more than 4 MiB is cut — its newest conversations (the end of the list) come in, its
    /// terminals too; a snapshot that brings what the one before it brought is neither kept nor sent, and asks for no
    /// computation.
    #[tokio::test]
    async fn snapshots_are_limited_in_structure_and_taken_in_only_when_changed() {
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        // no derivation task: whether one was asked for is seen in the state of the debounce
        app.hub.derive.started.store(true, Ordering::SeqCst);
        let asked = || app.hub.derive.state.lock().unwrap().first.is_some();
        let forget = || *app.hub.derive.state.lock().unwrap() = Debounce::default();
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        let ids = |v: &Value| v.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let mut rx = app.hub.tx.subscribe();
        let mut last = None;
        let (fits, over) = ("x".repeat(7 * 1024), "x".repeat(ENTRY_MAX));
        let frame = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "title": fits }, { "id": "s2", "title": over }], "ptys": [{ "id": "p1", "cmd": over }], "engines_v": 1 }).to_string();
        take_in(&app, "ws", &frame, &mut last);
        let p = app.hub.snapshot()["projects"][0].clone();
        assert_eq!((ids(&p["sessions"]), ids(&p["ptys"])), (vec!["s1".to_string()], vec![]));
        assert_eq!(ids(&rx.try_recv().unwrap()["sessions"]), ["s1"]);
        assert!(asked());
        // the same again, and the same but for what is dropped anyway: nothing kept, sent or computed
        forget();
        take_in(&app, "ws", &frame, &mut last);
        let same = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "title": fits }, { "id": "../../other", "title": "new" }], "ptys": [], "engines_v": 1 }).to_string();
        take_in(&app, "ws", &same, &mut last);
        assert!(rx.try_recv().is_err() && !asked());
        // a change is taken in, the engine catalog version too
        let newer = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "title": fits }], "ptys": [], "engines_v": 2 }).to_string();
        take_in(&app, "ws", &newer, &mut last);
        assert_eq!(rx.try_recv().unwrap()["engines_v"], json!(2));
        assert!(asked());
        // lists over 4 MiB together are cut, not dropped: the newest conversations (the end of the list) come in, in order, are kept and sent; the
        // terminals go first, so the conversations' overflow does not take them away
        forget();
        let crowd: Vec<Value> = (0..700).map(|i| json!({ "id": format!("s{i}"), "title": fits })).collect();
        let terms: Vec<Value> = (1..=3).map(|i| json!({ "id": format!("p{i}"), "cmd": "x".repeat(4 * 1024) })).collect();
        take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": crowd, "ptys": terms, "engines_v": 3 }).to_string(), &mut last);
        let sent = rx.try_recv().unwrap();
        let first = ids(&sent["sessions"]);
        assert!((500..700).contains(&first.len()), "{}", first.len());
        assert_eq!(first, (700 - first.len()..700).map(|i| format!("s{i}")).collect::<Vec<_>>(), "the newest ones, in order");
        assert_eq!((ids(&sent["ptys"]), ids(&app.hub.snapshot()["projects"][0]["sessions"])), (vec!["p1".to_string(), "p2".into(), "p3".into()], first));
        assert!(asked());
        // a new subscription takes its first snapshot in, whatever came before
        take_in(&app, "ws", &newer, &mut None);
        assert!(rx.try_recv().is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A conversation as the adapter sends it through the core: about 50 values, 1.0–1.5 KiB written out.
    fn conversation(i: usize) -> Value {
        let id = format!("c7dbb11a-ada7-4835-a694-{i:012x}");
        let mut c = json!({ "id": id, "agent": "claude", "cwd": "/home/coder/projects/site", "title": format!("Chat {i}: the deploy and the tests"),
            "created_at": 1795000000 + i, "provider_session_id": id, "model": "claude-fable-5-2", "permission_mode": "acceptEdits", "account": "acc-7f3e",
            "env": { "ANTHROPIC_BASE_URL": "http://gate:8317", "CLAUDE_CODE_USE_GATE": "1" }, "unset": ["ANTHROPIC_API_KEY"], "imported": false,
            "transcript": format!("/home/coder/.claude/projects/-home-coder-projects-site/{id}.jsonl"), "synced_lines": 412, "effort": "high" });
        let rest = json!({ "status": "idle", "alive": true, "last_seq": 1234, "pending": 0, "updated_at": 1795000500 + i, "tui": null, "background": 1,
            "usage": { "turns": 17, "input": 120000, "output": 8000, "cache_read": 900000, "cache_create": 40000, "cost_usd": 4.2, "context": 64000, "context_max": 200000 },
            "last_text": "Done: the tests are green, the PR is updated, waiting for the review. Next it can be rolled out to staging and checked on a phone.",
            "git": { "branch": "feature/deploy-checks", "dirty": 3, "ahead": 1 }, "skills": ["deploy", "review"],
            "tasks": [{ "id": "t1", "kind": "bash", "title": "npm run dev", "started_at": 1795000400 }, { "id": "t2", "kind": "bash", "title": "cargo test --offline", "started_at": 1795000420 }],
            "queued": [{ "id": "1f0e2d3c-0000-4000-8000-000000000001", "content": "and also check the layout on a phone", "ts": 1795000450123u64 }] });
        c.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        c
    }

    /// A healthy big workspace is served whole: 2000 real conversations (about 3 MiB) come in and go to the apps, and
    /// of 4000 the newest 2000 (the end of the list) do. Entries that together pass 4 MiB lose their oldest, not all; an entry over
    /// 16 KiB is dropped and its neighbours stay, one of 15 KiB among them. What was taken in paces the next one by the
    /// larger of the frame and of the lists as kept.
    #[tokio::test]
    async fn a_healthy_big_workspace_comes_in_whole_and_a_crowd_is_cut_in_order() {
        let size = |v: &Value| v.to_string().len();
        let ids = |v: &Value| v.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let healthy: Vec<Value> = (0..SESSIONS_MAX).map(conversation).collect();
        assert!(healthy.iter().all(|c| (1024..=1536).contains(&size(c))), "{}", size(&healthy[0]));        assert!((5 << 19..7 << 19).contains(&size(&json!(healthy))), "about 3 MiB: {}", size(&json!(healthy)));
        assert_eq!(admit_list(Some(&json!(healthy)), SESSIONS_MAX), (json!(healthy), Dropped::default()));
        let double: Vec<Value> = (0..2 * SESSIONS_MAX).map(conversation).collect();
        assert_eq!(admit_list(Some(&json!(double)), SESSIONS_MAX), (json!(double[SESSIONS_MAX..]), Dropped { over: SESSIONS_MAX, ..Default::default() }));
        // over 4 MiB together: as many of the newest ones as fit, in order; the older ones are counted
        let fat = |i: usize| json!({ "id": format!("s{i:04}"), "title": "x".repeat(15 * 1024) });
        let crowd: Vec<Value> = (0..400).map(fat).collect();
        let fit = LISTS_MAX / size(&fat(0));
        assert!((250..300).contains(&fit), "{fit}");
        assert_eq!(admit_list(Some(&json!(crowd)), SESSIONS_MAX), (json!(crowd[400 - fit..]), Dropped { cut: 400 - fit, ..Default::default() }));
        // over 16 KiB: dropped, the neighbours stay
        let mixed = json!([{ "id": "a" }, { "id": "b", "title": "x".repeat(20 * 1024) }, { "id": "c", "title": "x".repeat(15 * 1024) }, { "id": "d" }]);
        let (kept, d) = admit_list(Some(&mixed), SESSIONS_MAX);
        assert_eq!((ids(&kept), d), (vec!["a".to_string(), "c".into(), "d".into()], Dropped { big: 1, ..Default::default() }));
        // end to end: the healthy workspace is kept and sent whole, with its terminal, and counts as big for the pace
        let (app, _rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        app.hub.derive.started.store(true, Ordering::SeqCst);
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        let mut rx = app.hub.tx.subscribe();
        let mut last = None;
        let frame = json!({ "kind": "snapshot", "sessions": healthy, "ptys": [{ "id": "p1" }], "engines_v": 1 }).to_string();
        assert!(take_in(&app, "ws", &frame, &mut last) > BIG_SNAPSHOT);
        let sent = rx.try_recv().unwrap();
        assert_eq!((sent["sessions"].clone(), ids(&sent["ptys"])), (json!(healthy), vec!["p1".to_string()]));
        assert_eq!(app.hub.snapshot()["projects"][0]["sessions"].as_array().unwrap().len(), SESSIONS_MAX);
        // a small one is small; one whose numbers come out longer when written again is as long as its lists as kept
        assert!(take_in(&app, "ws", &json!({ "kind": "snapshot", "sessions": [{ "id": "s1" }], "ptys": [] }).to_string(), &mut last) < 1024);
        let text = format!(r#"{{"kind":"snapshot","sessions":[{{"id":"n1","n":[{}]}}],"ptys":[]}}"#, vec!["1e15"; 150].join(","));
        let paced = take_in(&app, "ws", &text, &mut last);
        assert!(paced > 2 * text.len(), "{paced} of a frame of {}", text.len());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What lookups found is kept by (project, conversation) a minute, for at most 512 pairs; a project that keeps naming
    /// new conversations pushes out its own entries, not the other projects' ones.
    #[tokio::test(start_paused = true)]
    async fn lookups_are_kept_a_minute_and_bounded_per_project() {
        let r: Recent<u32> = Recent::default();
        r.put("calm", "c1", 1);
        tokio::time::advance(Duration::from_secs(59)).await;
        assert_eq!(r.get("calm", "c1"), Some(1));
        assert_eq!((r.get("calm", "c2"), r.get("other", "c1")), (None, None));
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(r.get("calm", "c1"), None, "a minute later it is asked again");
        for i in 0..10 { r.put("calm", &format!("c{i}"), i); }
        for i in 0..2000 { r.put("loud", &format!("l{i}"), i); if i % 100 == 0 { tokio::time::advance(Duration::from_millis(10)).await; } }
        assert_eq!(r.len(), LOOKUP_CACHE_MAX);
        assert!((0..10).all(|i| r.get("calm", &format!("c{i}")) == Some(i)), "the calm project's entries stay");
        assert_eq!((r.get("loud", "l1999"), r.get("loud", "l0")), (Some(1999), None), "the loud one's oldest went");
    }

    /// A pass starts no lookup past its deadline: the place a lookup the deadline ends frees is no place for the next one in
    /// the line of its project — started then, it would be dropped at once, at the adapter that did not answer (the flake of
    /// api.rs `a_crowded_slow_workspace_does_not_hold_up_inbox`, "9 asked, 9 at a time"). A project whose lookups end in
    /// time is not noted late.
    #[tokio::test]
    async fn a_pass_starts_no_lookup_past_its_deadline() {
        let hub = Hub::default();
        // (a deadline a test thread kept off the processor a moment does not miss: the slow lookups hang for good, so its length
        // takes nothing from the check)
        *hub.budgets.lock().unwrap() = Some((Duration::from_millis(400), Duration::from_secs(5)));
        let pass = Pass::new(&hub);
        let started = std::sync::atomic::AtomicUsize::new(0);
        let slow = (0..LOOKUPS_AT_ONCE + 3).map(|_| pass.ask("slow", async { started.fetch_add(1, Ordering::SeqCst); std::future::pending::<()>().await }));
        let (slow, quick) = tokio::join!(futures_util::future::join_all(slow), futures_util::future::join_all((0..LOOKUPS_AT_ONCE + 3).map(|i| pass.ask("quick", async move { i }))));
        assert!(slow.iter().all(|a| a.is_none()));
        assert_eq!(started.load(Ordering::SeqCst), LOOKUPS_AT_ONCE, "the ones in the line did not start");
        assert_eq!(quick, (0..LOOKUPS_AT_ONCE + 3).map(Some).collect::<Vec<_>>());
        pass.end(&hub);
        assert!(hub.is_slow("slow") && !hub.is_slow("quick"));
    }

    #[test]
    fn one_snapshot_per_100_ms_and_the_newest_waits() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut g = Gate::new();
        assert_eq!(g.offer(1, ms(0)), Some(1));
        assert_eq!((g.offer(2, ms(10)), g.offer(3, ms(20))), (None, None));
        assert_eq!(g.due(), Some(ms(100)));
        assert_eq!(g.take(ms(99)), None);
        assert_eq!(g.take(ms(100)), Some(3), "the newest of the ones that waited");
        assert_eq!((g.due(), g.take(ms(500))), (None, None));
        assert_eq!(g.offer(4, ms(150)), None);
        assert_eq!(g.offer(5, ms(260)), Some(5), "its time has come: at once, and the older waiting one is gone");
        assert_eq!(g.due(), None);
        // a frame every 5 ms for a second: about ten are taken in, and the last one is
        let (mut taken, mut last) = (0, 0);
        for t in (1000..2000).step_by(5) {
            if let Some(v) = g.offer(t, ms(t)) { taken += 1; last = v; }
            if let Some(v) = g.take(ms(t)) { taken += 1; last = v; }
        }
        if let Some(v) = g.take(ms(2100)) { taken += 1; last = v; }
        assert!((10..=11).contains(&taken), "{taken}");
        assert_eq!(last, 1995);
    }

    /// After a snapshot larger than 256 KiB the next one waits a second, not 100 ms (every snapshot taken in goes to
    /// every app through the hub's channel of 256 messages); after a small one, 100 ms again.
    #[test]
    fn a_big_snapshot_holds_the_next_one_a_second() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut g = Gate::new();
        assert_eq!(g.offer(1, ms(0)), Some(1));
        g.taken(300 * 1024);
        assert_eq!((g.offer(2, ms(200)), g.offer(3, ms(450))), (None, None), "within 500 ms of a big one: they wait");
        assert_eq!((g.due(), g.take(ms(999))), (Some(ms(1000)), None));
        assert_eq!(g.take(ms(1000)), Some(3), "a second after the big one, the newest");
        g.taken(10 * 1024);
        assert_eq!(g.offer(4, ms(1200)), Some(4), "200 ms after a 10 KiB one: at once");
        g.taken(BIG_SNAPSHOT);
        assert_eq!(g.offer(5, ms(1300)), Some(5), "256 KiB itself is not big");
        // a big frame every 5 ms for three seconds: one a second is taken in, and the last one is
        g.taken(300 * 1024);
        let (mut taken, mut last) = (0, 0);
        for t in (2000..5000).step_by(5) {
            for v in [g.offer(t, ms(t)), g.take(ms(t))].into_iter().flatten() { taken += 1; last = v; g.taken(300 * 1024); }
        }
        if let Some(v) = g.take(ms(6000)) { taken += 1; last = v; }
        assert!((3..=4).contains(&taken), "{taken}");
        assert_eq!(last, 4995);
    }

    /// A stream of changes (one workspace sending frames without pause) used to cancel the pending computation of
    /// "Inbox" every time, so it never came. Now: 300 ms after a lone change; under a stream, no later than a second after
    /// the first change not computed; a computation that runs is never cancelled.
    #[tokio::test(start_paused = true)]
    async fn a_stream_of_changes_does_not_put_inbox_off() {
        let d = Arc::new(Deriver::default());
        let log: Arc<Mutex<Vec<(Instant, Option<Instant>)>>> = Default::default();
        {
            let (d, log) = (d.clone(), log.clone());
            tokio::spawn(async move {
                d.run(DERIVE_QUIET, DERIVE_MAX_WAIT, move || { let log = log.clone(); async move {
                    let i = { let mut l = log.lock().unwrap(); l.push((Instant::now(), None)); l.len() - 1 };
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    log.lock().unwrap()[i].1 = Some(Instant::now());
                } }).await;
            });
        }
        let ms = |n: u64| Duration::from_millis(n);
        let t0 = Instant::now();
        d.change();
        tokio::time::sleep(ms(1000)).await;
        let first = log.lock().unwrap().clone();
        assert_eq!(first.len(), 1);
        assert!(first[0].0 - t0 >= ms(300) && first[0].0 - t0 <= ms(310), "{:?}", first[0].0 - t0);
        // a change every 50 ms for six seconds
        let s0 = Instant::now();
        for _ in 0..120 { d.change(); tokio::time::sleep(ms(50)).await; }
        let runs: Vec<(Instant, Option<Instant>)> = log.lock().unwrap()[1..].to_vec();
        assert!(runs.len() >= 4, "computed {} times under the stream", runs.len());
        assert!(runs[0].0 - s0 <= ms(1010), "{:?}", runs[0].0 - s0);
        for w in runs.windows(2) { assert!(w[1].0 - w[0].0 <= ms(1000 + 400 + 60), "{:?}", w[1].0 - w[0].0); }
        // none was cancelled: every computation that started ended, a whole 400 ms after it started
        tokio::time::sleep(ms(3000)).await;
        for (start, end) in log.lock().unwrap().iter() { let took = end.map(|e| e - *start); assert!(took.map(|t| t >= ms(400) && t <= ms(405)).unwrap_or(false), "{took:?}"); }
    }

    /// The core's event socket of a workspace carries at most 8 MiB in a frame: a bigger one breaks the subscription
    /// instead of being parsed, kept and sent to every app.
    #[tokio::test]
    async fn the_event_socket_refuses_frames_over_8_mib() {
        let router = axum::Router::new().route("/api/projects/{p}/events", axum::routing::get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|mut s| async move {
                let big = json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "title": "x".repeat(FRAME_MAX + 1) }] }).to_string();
                let _ = s.send(Message::Text(big.into())).await;
                let _ = s.send(Message::Text(json!({ "kind": "snapshot", "sessions": [] }).to_string().into())).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            })
        }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        let mut ws = connect_events(&app, "ws").await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("an answer in time");
        assert!(matches!(first, Some(Err(_))), "{:?}", first.map(|r| r.map(|m| m.len())));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The event socket is a way to the core like any other: it shows the install key, and a workspace name that
    /// would leave its place is not asked for.
    #[tokio::test]
    async fn the_event_socket_shows_the_key() {
        let (app, log, dir) = crate::ids::tests::app_over_keyed(crate::ids::tests::any_core()).await;
        drop(connect_events(&app, "ws").await.unwrap());
        assert!(connect_events(&app, "..").await.is_err());
        assert_eq!(log.paths(), ["GET /api/projects/ws/events"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub's socket for the apps (`GET /agents/api/hub`) served on a loopback port: its address.
    pub(crate) async fn served(app: &Arc<App>) -> std::net::SocketAddr {
        let router = axum::Router::new().route("/agents/api/hub", axum::routing::get(ws)).with_state(app.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap(); });
        addr
    }
    pub(crate) type AppSocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
    /// An app connected to the hub at `addr`, once the hub has greeted it with the snapshot: it is counted by then (`Seat`).
    pub(crate) async fn an_app(addr: std::net::SocketAddr) -> AppSocket {
        let (mut c, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/agents/api/hub")).await.unwrap();
        let first = c.next().await.unwrap().unwrap();
        assert!(first.to_text().unwrap().contains("\"workspaces\""), "{first:?}");
        c
    }

    /// The apps connected to the hub are counted by the hub itself: a part of the service that hears its frames is no app; two connected
    /// — two; the count goes back however an app goes — a close, or its socket cut with no close (the hub's read of it fails: an error of
    /// the socket).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_apps_connected_to_the_hub_are_counted_and_the_count_goes_back_however_they_go() {
        async fn until(what: &str, ok: impl Fn() -> bool) { for _ in 0..300 { if ok() { return } tokio::time::sleep(Duration::from_millis(10)).await; } panic!("not in 3 s: {what}"); }
        let (app, dir) = crate::ids::tests::app_over(crate::ids::tests::any_core()).await;
        let _inside = app.hub.frames();
        assert_eq!((app.hub.apps(), app.hub.clients()), (0, 1), "a part of the service hears the frames: no app");
        let addr = served(&app).await;
        let mut a = an_app(addr).await;
        let b = an_app(addr).await;
        assert_eq!(app.hub.apps(), 2);
        a.close(None).await.unwrap();
        until("a closed", || app.hub.apps() == 1).await;
        // cut: the socket reset, no close
        let tokio_tungstenite::MaybeTlsStream::Plain(tcp) = b.into_inner() else { unreachable!() };
        tcp.set_zero_linger().unwrap();
        drop(tcp);
        until("b cut", || app.hub.apps() == 0).await;
        // … and one more after them: counted from nought
        let _c = an_app(addr).await;
        assert_eq!(app.hub.apps(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An app gone with no close (a laptop asleep: its socket is not read, nothing answers): the hub pings it, hears nothing — no `Pong`, no
    /// text —, and once it has said nothing for `CLIENT_SILENT` (here shorter) lets it go: the count of the apps goes back. An app that
    /// answers the pings (its socket read: the `Pong` goes by itself, as a browser's) stays however long.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_app_that_says_nothing_is_let_go_and_one_that_answers_the_pings_stays() {
        async fn until(what: &str, ok: impl Fn() -> bool) { for _ in 0..300 { if ok() { return } tokio::time::sleep(Duration::from_millis(10)).await; } panic!("not in 3 s: {what}"); }
        let (app, dir) = crate::ids::tests::app_over(crate::ids::tests::any_core()).await;
        *app.hub.alive.lock().unwrap() = Some((Duration::from_millis(50), Duration::from_millis(400)));
        let addr = served(&app).await;
        // read all along: each ping is answered as it is read
        let mut live = an_app(addr).await;
        let pings = Arc::new(AtomicUsize::new(0));
        let p = pings.clone();
        let reader = tokio::spawn(async move { while let Some(Ok(m)) = live.next().await { if m.is_ping() { p.fetch_add(1, Ordering::SeqCst); } } });
        // read no more after the greeting: it answers nothing
        let silent = an_app(addr).await;
        assert_eq!(app.hub.apps(), 2);
        let t0 = Instant::now();
        until("the silent one let go", || app.hub.apps() == 1).await;
        assert!(t0.elapsed() >= Duration::from_millis(300), "let go after its silence, not before: {:?}", t0.elapsed());
        // the one that answers stays, five silences long, pinged all along
        tokio::time::sleep(Duration::from_millis(2000)).await;
        assert!(app.hub.apps() == 1 && pings.load(Ordering::SeqCst) >= 10, "apps {}, pings {}", app.hub.apps(), pings.load(Ordering::SeqCst));
        reader.abort();
        drop(silent);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A snapshot the hub sends an app in place of the frames it fell behind on — more came than the channel keeps (256) while the app's
    /// task did not run (`Lagged`) — says so, `lagged: true`: the app reads back what it may have missed (botrequests.rs `changed`). The
    /// greeting and the snapshot of every half a minute do not, nor a snapshot once the app is back in step. One thread: nothing of the
    /// app's task runs while the frames come.
    #[tokio::test]
    async fn a_snapshot_in_place_of_the_frames_missed_says_so() {
        async fn next(c: &mut AppSocket) -> Value { loop { match c.next().await { Some(Ok(TMsg::Text(t))) => return serde_json::from_str(&t).unwrap(), Some(Ok(_)) => continue, x => panic!("{x:?}") } } }
        async fn snapshot_next(c: &mut AppSocket) -> Value { loop { let v = next(c).await; if v["kind"] == "workspaces" { return v } } }
        let (app, dir) = crate::ids::tests::app_over(crate::ids::tests::any_core()).await;
        let addr = served(&app).await;
        let (mut c, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/agents/api/hub")).await.unwrap();
        let greeting = next(&mut c).await;
        assert!(greeting["kind"] == "workspaces" && greeting.get("lagged").is_none(), "{greeting}");
        // … and, behind it, what the owner has not read yet (readmarks.rs)
        let marks = loop { let v = next(&mut c).await; if v["kind"] == "read" { break v } };
        assert_eq!((marks["all"].clone(), marks["marks"].is_object()), (json!(true), true), "{marks}");
        // the snapshot of every half a minute
        let _ = app.hub.tx.send(app.hub.snapshot());
        let v = snapshot_next(&mut c).await;
        assert!(v.get("lagged").is_none(), "{v}");
        // three hundred frames and an end, all while the app's task waits
        for _ in 0..300 { app.hub.bots_changed(); }
        app.hub.bot_jobs_changed("end");
        let first = next(&mut c).await;
        assert_eq!((first["kind"].clone(), first["lagged"].clone()), (json!("workspaces"), json!(true)), "{first}");
        let marks = next(&mut c).await;
        assert_eq!((marks["kind"].clone(), marks["all"].clone()), (json!("read"), json!(true)), "the marks among the frames missed are said whole again: {marks}");
        let mut after = Vec::new();
        loop { let v = next(&mut c).await; if v["kind"] == "bot_jobs" { break } after.push(v); }
        assert!(after.len() == 255 && after.iter().all(|v| v["kind"] == "bots"), "{} {:?}", after.len(), after.iter().find(|v| v["kind"] != "bots"));
        // back in step: a snapshot is a snapshot again
        let _ = app.hub.tx.send(app.hub.snapshot());
        let v = snapshot_next(&mut c).await;
        assert!(v.get("lagged").is_none(), "{v}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
