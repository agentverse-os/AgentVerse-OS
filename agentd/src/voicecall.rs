//! A conversation by voice with a chat: the engine's own voice — Claude Code's here, Codex's in `codex` — where the chat is signed in by a
//! subscription that has one, and for every other chat, the bots above all, the live voice the gate leads, in `live`. The device, its socket, the
//! states and the end of a call are common to the three (`Way`).
//!
//! Claude Code: its own voice call, made the way its VS Code extension makes one for a window of a remote computer. The sound goes between the
//! person's device and Anthropic by WebRTC; the engine here only carries the agreement about the connection, does the work that is asked aloud and
//! puts the words into the conversation. The adapter stands where the extension does, the page where its helper does.
//!
//! What a call needs of the engine's process (`launch`): a sign-in by subscription (`may`), the editor's channel — an SDK MCP
//! server named `claude-vscode` and `CLAUDE_CODE_ENTRYPOINT` of the same name —, `--replay-user-messages`, which brings the
//! words of a call into the stream, and Anthropic's feature flags, asked for behind the filter of telemetry (quietproxy.rs).
//! A conversation's usual process has none of this: it is started anew for a call (`start`) and, once the call is over and
//! the agent at rest, anew as it was (`settle`) — so an ordinary conversation runs as it always did, and a fault here can only
//! spoil a call. The engine keeps the conversation's prompt across both starts: its cache is read, not written again (probed on
//! 2.1.357).
//!
//! The protocol is Claude Code's internal one; every update of the engine is to be probed. Engine → host, notifications of the channel:
//! `experiment_gates` (nothing is heard before it), `voice_call_state {phase: calling|idle, call, status, muted, liveSinceMs, refusal, end:
//! {cause, normal}}`, `voice_call_sound {call, dial, line: {op}}` — `open`, `answer {sdp}`, `reply {mark}`, `mute`, `hush`, `alive`, `close` —,
//! `voice_call_stop_turn`. Host → engine, `voice_call {op}`: `start {call, sound: "host"}`, `sound {dial, line: {event}}` — `ready`, `offer
//! {sdp}`, `connected`, `played_out {announced}`, `lost {cause}` —, `set_muted`, `hang_up {call}`, `set_requests_while_locked {allowed,
//! onAnotherComputer}`.
use crate::session::{now_ms, Aloud, Session, Status};
use axum::extract::ws::{Message, WebSocket};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

mod codex;
mod heard;
mod live;
mod speech;
pub(crate) use heard::heard_answers;
pub(crate) use live::{source as live_source, NOTE as LIVE_NOTE};

/// What this adapter can do, in `health`: 1 — `GET /v1/sessions/{id}/call`, the socket of a conversation by voice.
pub const VOICE_CALL: u32 = 1;
/// … and with the bots and the chats that go by the gate (live.rs): 1 — `caps.voice_call: "live"`, `voice` of a start, `{do: "try"}`.
pub const VOICE_LIVE: u32 = 1;

/// The name of the channel Claude Code speaks to its editor through; under another name it answers nothing.
const CHANNEL: &str = "claude-vscode";
/// The version of the extension the channel is named as: the one its messages were read in.
const CHANNEL_VERSION: &str = "2.1.358";

/// How long a started process has to say whether calls are on for the account (`experiment_gates`), and how long a "no" is
/// not yet the last word: the first one may come before the flags do.
const GATE_WAIT: Duration = Duration::from_secs(20);
const GATE_NO: Duration = Duration::from_secs(5);
/// A device that went away — its page closed, its network gone — may come back to its call for so long.
const AWAY: Duration = if cfg!(test) { Duration::from_millis(150) } else { Duration::from_secs(60) };
/// The engine confirms the end of a call within this, or its process is stopped: a microphone nobody hears is not left on.
const HANG_UP_WAIT: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(10) };
/// After a call the process stays as it is for so long at rest — the last words still come, and a call made again needs no new
/// process —, looked at every `SETTLE_LOOK`.
const SETTLE_REST: Duration = if cfg!(test) { Duration::from_millis(60) } else { Duration::from_secs(20) };
const SETTLE_LOOK: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(2) };
/// A call that has no sound by then does not come about: the microphone is not left on for it.
const CONNECT_WAIT: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(30) };
/// How long the engine may say nothing in the middle of a turn, and with a message it took and has not answered, and still be taken to
/// work on it (`stirring`): two things asked at once are answered in one turn, and the count of the second stays.
const TURN_QUIET_MS: u64 = if cfg!(test) { 400 } else { 300_000 };
const OWED_QUIET_MS: u64 = if cfg!(test) { 200 } else { 30_000 };
/// Claude Code goes on with what it has some 20 ms after the end of a turn, or not at all, and so it writes its empty turns (`Call::behind`; seen on a live
/// server): the adapter may be slow to hear of either. A message it surely has — an empty turn has come in the place of its own — is waited for longer.
const GOES_ON: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(1) };
const EMPTY_IN: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(5) };
const HAS_IT: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(30) };
/// No call goes on for longer, whatever the limits of whoever asked: the last guard against one that was forgotten.
const CALL_MAX_MS: u64 = 3 * 3600 * 1000;
/// Frames kept for a device that is away.
const KEPT_MAX: usize = 64;
/// The longest line of a device: an offer is a few kilobytes.
const LINE_MAX: usize = 128 * 1024;

/// The conversation's side of its calls (`Session::call`).
pub(crate) struct Call {
    /// The next start of the process is for a call.
    want: bool,
    /// The running process was started for calls.
    fit: bool,
    /// The process is being changed for a call or after one: its end is no news of the conversation.
    change: bool,
    /// The running process has said its first `system/init`: the ones that come with every spoken line after it say nothing new.
    inited: bool,
    /// Somebody already waits to bring the usual process back (`settle`).
    settling: bool,
    /// The process is being changed right now: whoever looks whether the chat has one waits (`settled`).
    changing: bool,
    /// The owner is opening the chat in a terminal: its process is not changed under it (`terminal`).
    terminal: bool,
    /// The engine is in a turn, whatever the status says: one it began by itself — a task of the background has ended — is seen there
    /// only with its first whole message (`heard`).
    turn: bool,
    /// What the running process was told in the course of its life: the next one knows it too when it only takes its place.
    keep: Keep,
    carry: bool,
    /// What the running process says of calls for its account; None — nothing yet.
    gate: watch::Sender<Option<bool>>,
    /// The number of the last call: the engine tells calls apart by it.
    n: u64,
    on: Option<On>,
    /// The answers he has heard in the last of them that is over (heard.rs).
    heard: Option<heard::Run>,
    /// The sessions Codex has for the calls of this chat.
    codex: codex::Sessions,
    /// The voice a call through the gate is to have, as the service said with the last start of one; None — the model's own.
    voice: Option<String>,
    /// To whose voice the owner has agreed with that start, as the service has judged it by our greeting: the gate's — nobody else begins that one —, or the engine's own
    /// (a service of before says nothing, and knows no other).
    agreed: Option<bool>,
    /// Whose the turn that runs is — and whether a message of ours has begun it —; what came into it (`claimed`): the requests asked aloud, and how many
    /// messages of any other kind; whose the turn was that a usage limit has cut. Kept for every chat, whether it is talked with or not: a talk may begin in
    /// the middle of a turn.
    now: Turn,
    begun: bool,
    joined: Vec<String>,
    typed: usize,
    cut: Option<Turn>,
    /// What Claude Code has been given behind the turn of `now`, in its order: messages handed into a running turn, and those given to a chat that only seemed at rest — it begins turns by itself,
    /// and behind one that has heard the reports of helpers it writes an empty one for each. The turn of `now` is looked for until then, the one before it having been another's.
    behind: VecDeque<Behind>,
    looked_for: Option<Instant>,
    /// The agent has said something since the last end; how many of its tasks have ended since the last answer; how many empty turns may stand behind that one still, and when it came.
    spoke: bool,
    reports: usize,
    empties: usize,
    ended: Option<Instant>,
    /// The voices that are being tried (live.rs `try_voice`): the page's name of each, and what tells it that its sound is there.
    tries: Vec<(Value, mpsc::UnboundedSender<()>)>,
    /// The gate of a test.
    #[cfg(test)]
    pub(crate) gate_of_test: Option<live::Gate>,
    /// What the adapter has beside the chat, in a test (live.rs `here`).
    #[cfg(test)]
    pub(crate) ctx_of_test: Option<crate::bots::Ctx>,
}

/// Whose voice a call has: the engine's own, by the subscription the chat is signed in with, or the live one the gate leads.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Way { Claude, Codex, Live }

/// What a message is to a conversation by voice (`heard_of`): asked aloud (its `ask`); a word of the system, whose turn the agent speaks of by himself;
/// the going on of a turn a limit has cut. Anything else — typed, another bot's, the platform's own housekeeping — is answered on the screen.
#[derive(Default, Clone, PartialEq, Debug)]
pub(crate) enum Heard { #[default] Screen, Ask(String), Event, GoesOn }

/// Whose a turn is: with `screen` and nothing asked aloud in it, its answer is read out to nobody. One of neither is the agent's own.
#[derive(Default, Clone, PartialEq, Debug)]
struct Turn { screen: bool, asks: Vec<String> }

/// A message the engine has and has begun no turn for. `heard` — the model has read it in the turn that runs, whose answer is its own too; `uuid` — the name it was handed into a turn under
/// (session.rs `queue_now`): the engine says when it is read. Of any other nobody says it: a tool that has come back makes the next request of the turn, and it goes with that.
struct Behind { turn: Turn, heard: bool, uuid: Option<String> }

/// What lives in the engine's process alone, and a change of it for a talk must not lose: the mode it is in now — a plan the owner has
/// approved is over, though the chat's record still says "plan" — and what they allowed "this session only".
#[derive(Default, Clone, PartialEq, Debug)]
pub(crate) struct Keep { pub mode: Option<String>, pub rules: Vec<String>, pub dirs: Vec<String> }

/// A call that is being set up or goes on.
struct On {
    n: u64,
    /// The page that made it: only that one has its sound.
    device: String,
    out: Option<mpsc::UnboundedSender<Value>>,
    kept: Vec<Value>,
    /// The last `voice_call_state`, for a device that comes back.
    state: Value,
    /// When the talk began (ms): the connection is up.
    since: Option<u64>,
    /// How many times something was asked of the agent aloud; and the last of those messages, by the engine's own ids (Claude Code).
    asked: u32,
    asks: Vec<String>,
    /// The engine has been told whose word is behind spoken requests (`set_requests_while_locked`).
    told: bool,
    /// Counts the times the device went away: a wait for its return is over when it went again or came.
    away: u64,
    way: Way,
    /// What a call with a voice of OpenAI's knows besides (speech.rs) — and Codex's alone, the gate's alone.
    own: speech::Own,
    codex: codex::Own,
    live: live::Own,
    /// What it has said of the agent's answers, and what of that he has heard.
    heard: heard::Own,
}

impl Default for Call {
    fn default() -> Self { Self { want: false, fit: false, change: false, inited: false, settling: false, changing: false, terminal: false, turn: false, keep: Keep::default(), carry: false, gate: watch::channel(None).0, n: 0, on: None, heard: None, codex: codex::Sessions::default(), voice: None, agreed: None, now: Turn::default(), begun: false, joined: Vec::new(), typed: 0, cut: None, behind: VecDeque::new(), looked_for: None, spoke: false, reports: 0, empties: 0, ended: None, tries: Vec::new(), #[cfg(test)] gate_of_test: None, #[cfg(test)] ctx_of_test: None } }
}

impl On {
    fn new(n: u64, device: &str, way: Way, out: Option<mpsc::UnboundedSender<Value>>, state: Value) -> Self {
        Self { n, device: device.to_string(), out, kept: Vec::new(), state, since: None, asked: 0, asks: Vec::new(), told: false, away: 0, way, own: speech::Own::default(), codex: codex::Own::default(), live: live::Own::default(), heard: heard::Own::default() }
    }
    fn push(&mut self, v: Value) {
        if self.out.as_ref().is_some_and(|o| o.send(v.clone()).is_ok()) { return }
        self.out = None;
        if self.kept.len() == KEPT_MAX { self.kept.remove(0); }
        self.kept.push(v);
    }
    /// Message `id` was asked for aloud: counted once, however many lines it was said in.
    fn asks(&mut self, id: &str) {
        if !id.is_empty() && self.asks.iter().any(|a| a == id) { return }
        if self.asks.len() == KEPT_MAX { self.asks.remove(0); }
        self.asks.push(id.to_string());
        self.asked += 1;
    }
}

/// Why a conversation by voice does not begin: a code the page has words for, and words for whoever has none.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct No { pub code: &'static str, pub message: String }
fn no(code: &'static str, message: impl Into<String>) -> No { No { code, message: message.into() } }

/// What a process started for calls is given besides its usual words.
pub(crate) struct Launch { pub args: Vec<String>, pub env: Vec<(String, String)>, pub unset: Vec<String> }

/// The variables that keep Claude Code from asking for its feature flags: taken off a call's process, whose metrics the filter
/// throws away instead.
const FLAGS_OFF: [&str; 2] = ["DISABLE_TELEMETRY", "DO_NOT_TRACK"];

/// Whether the workspace's policy (its text) keeps the flags away from every process of Claude Code: the core writes the two
/// switches there unless the owner has turned the conversations by voice on (cloudd agentd.rs `policy_content`).
fn closed_by(policy: &str) -> bool {
    serde_json::from_str::<Value>(policy).ok().and_then(|v| v.get("env").and_then(|e| e.as_object()).map(|e| FLAGS_OFF.iter().any(|k| e.contains_key(*k)))).unwrap_or(false)
}

/// A proxy of the owner's: a call's process goes out through the filter, and not through another one.
const PROXIES: [&str; 6] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"];

/// Whether the owner has given Claude Code a proxy of theirs: in the environment of the workspace or of the account, or in the `env` of
/// the settings the engine reads — it takes those for its own over whatever it was started with.
fn own_proxy(env: &std::collections::HashMap<String, String>, cwd: &str) -> bool {
    let set = |v: &Value| PROXIES.iter().any(|k| v.get(*k).and_then(|x| x.as_str()).is_some_and(|x| !x.is_empty()));
    let home = env.get("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| Path::new(&std::env::var("HOME").unwrap_or_default()).join(".claude"));
    let project = Path::new(cwd).join(".claude");
    PROXIES.iter().any(|k| env.get(*k).is_some_and(|x| !x.is_empty()))
        || [home.join("settings.json"), project.join("settings.json"), project.join("settings.local.json")].iter()
            .any(|p| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v.get("env").map(set)).unwrap_or(false))
}

/// Whether a chat can be talked with at all — by what it is, not by what it does now —, and with whose voice. One signed in by a subscription that has a
/// voice of its own keeps that; every other one, on any engine, is talked with through the gate of its workspace, and so is a bot, whatever he works by
/// . Not a worker of a bot, a place in a room, a step of a workflow or a run of a schedule: nobody sits there.
fn may(s: &Session, policy: &Path) -> Result<Way, No> {
    let m = s.meta.lock().unwrap().clone();
    let through_gate = |code: &'static str, why: &str| if live::gate(s).is_some() { Ok(Way::Live) } else { Err(no(code, why)) };
    let server = || no("server", said!("there is no conversation by voice on the owner's server: subscriptions are not placed there"));
    let here = !(cfg!(target_env = "musl") || crate::session::on_server());
    if let Some(b) = &m.bot {
        if !b.is_chat() { return Err(no("bot", said!("you cannot talk with a worker by voice: talk with its bot"))) }
        if crate::botroom::is(&m) { return Err(no("bot", said!("there is no conversation by voice in a room"))) }
        if !here { return Err(server()) }
        return through_gate("bot", t!("a conversation with a bot goes through the gate, and this workspace has none"))
    }
    if !matches!(m.agent.as_str(), "claude" | "codex") {
        if !here || m.origin.is_some() { return Err(no("engine", said!("only chats of Claude Code and Codex have conversation by voice"))) }
        return through_gate("engine", t!("this engine has no voice of its own, and the workspace has no gate"))
    }
    if !here { return Err(server()) }
    let env = crate::codex::effective_env(&m);
    // (a chat a schedule or a workflow has begun has the voice of its subscription as it always had, and no other)
    let by_gate = |why: &'static str| if m.origin.is_none() { through_gate("route", why) } else { Err(no("route", why)) };
    let off = || std::fs::read_to_string(policy).is_ok_and(|t| closed_by(&t));
    if m.agent == "codex" {
        if !codex::by_subscription(&env) { return by_gate(t!("conversation by voice goes by a ChatGPT subscription, and this chat works through the gate or by a key")) }
        return if off() { Err(no("off", said!("conversation by voice is off in the settings"))) } else { Ok(Way::Codex) }
    }
    if ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"].iter().any(|k| env.contains_key(*k)) { return by_gate(t!("conversation by voice goes by a Claude subscription, and this chat works through the gate or by a key")) }
    if own_proxy(&env, &m.cwd) { return Err(no("proxy", said!("this chat has a proxy of its own, and conversation by voice goes through the telemetry filter — the two do not work together"))) }
    if off() { return Err(no("off", said!("conversation by voice is off in the settings"))) }
    Ok(Way::Claude)
}

/// The engine knows what was said in the chat: one that has begun its conversation anew is told of it with a written message alone (retell.rs), and
/// what is asked aloud goes to its agent past us.
fn told(s: &Session) -> Result<(), No> {
    let (owed, agent) = { let m = s.meta.lock().unwrap(); (m.engine.as_ref().is_some_and(|e| e.owed.is_some()), m.agent.clone()) };
    if owed { return Err(no("recap", said!("{} does not know this chat yet: write it a message — with that it gets a recap, and you can talk", crate::engines::title(&agent)))) }
    Ok(())
}

/// The same for the chat's page (`Session::caps`): `yes` — the engine's own voice, `live` — the gate's —, or the code of why not.
pub(crate) fn can(s: &Session) -> &'static str { match may(s, Path::new(crate::session::POLICY)) { Ok(Way::Live) => "live", Ok(_) => "yes", Err(n) => n.code } }

/// By which way the chat is talked with now; None — nobody talks.
fn way_of(s: &Session) -> Option<Way> { s.call.lock().unwrap().on.as_ref().map(|on| on.way) }
/// A notification of Codex's app-server about its voice; true — nobody else needs it.
pub(crate) fn codex_said(s: &Arc<Session>, method: &str, params: &Value) -> bool { codex::said(s, method, params) }
/// A turn of Codex's has begun by itself; is over, with its answer or its error (`last` — no other goes on); its agent waits for the
/// owner's decision or, `questions`, their answer.
/// … true: what was asked aloud, whose turn this is, has been told already.
pub(crate) fn codex_turn_began(s: &Session, turn: &str) -> bool { codex::turn_began(s, turn) }
pub(crate) fn codex_turn_over(s: &Arc<Session>, turn: &str, answer: &str, error: Option<&str>, last: bool) { codex::turn_over(s, turn, answer, error, last) }
/// Whether somebody talks with this chat of Codex, or is about to.
pub(crate) fn codex_talks(s: &Session) -> bool { way_of(s) == Some(Way::Codex) }
pub(crate) fn codex_waits(s: &Arc<Session>, questions: Option<&Value>) { codex::waits(s, questions) }
/// The owner changes what the turns of a Codex chat go by: a talk, whose voice begins turns by itself, takes it first (session.rs keeps the
/// lock of the settings from before this until the record says it too).
pub(crate) async fn settings_to(s: &Session, change: impl FnOnce(&mut crate::session::Meta)) -> anyhow::Result<()> { codex::settings_to(s, change).await }

/// The engine is at work though the chat may seem idle: in a turn it has begun by itself, or about to begin one on a message it took.
/// Both by its own word, and only while it is not silent for long: an end that never came must not hold the chat for ever.
fn stirring(s: &Session) -> bool {
    let quiet = now_ms().saturating_sub(s.heard_at().max(s.spawned_at()));
    (s.call.lock().unwrap().turn && quiet < TURN_QUIET_MS) || s.in_flight() > 0 || (s.owed() > 0 && quiet < OWED_QUIET_MS)
}
/// The agent does nothing and nothing of its is left running: its process may be changed.
fn at_rest(s: &Session) -> bool {
    s.status() == Status::Idle && s.pending.lock().unwrap().is_empty() && s.queue_len() == 0 && !stirring(s) && s.tasks_running() == 0 && !s.left_running()
}

/// Every line of the engine (`Session::on_message`), for what the chat's status does not say: where its turns begin — a request to the
/// model, its first word — and end, and the mode it is in.
pub(crate) fn heard(s: &Session, kind: &str, v: &Value) {
    if v.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) { return }
    let sub = v.get("subtype").and_then(|x| x.as_str()).unwrap_or("");
    let begins = kind == "stream_event" && v.pointer("/event/type").and_then(|x| x.as_str()) == Some("message_start") || kind == "system" && sub == "status" && v.get("status").and_then(|x| x.as_str()) == Some("requesting");
    let mode = (kind == "system" && matches!(sub, "init" | "status")).then(|| v.get("permissionMode").and_then(|x| x.as_str())).flatten();
    let ends = kind == "result" && !empty_result(v);
    let (says, comes) = (kind == "assistant", kind == "system" && sub == "init");
    let tool = kind == "user" && v.pointer("/message/content").and_then(|c| c.as_array()).is_some_and(|c| c.iter().any(|b| b["type"] == "tool_result"));
    if !begins && !ends && !says && !comes && !tool && mode.is_none() { return }
    let mut c = s.call.lock().unwrap();
    if says { c.spoke = true; }
    // (what the engine was given meanwhile the model hears with its next request, which a tool that has come back makes)
    if tool { c.behind.iter_mut().filter(|b| b.uuid.is_none()).for_each(|b| b.heard = true); }
    // a turn that begins so long after the last end is of none of the messages given before that: they were heard in that one, or had nothing to say
    if comes && c.looked_for.take().is_some_and(|t| t < Instant::now()) { (c.now, c.begun) = (Turn::default(), false); c.behind.clear(); }
    if begins { c.turn = true; }
    if ends { c.turn = false; }
    if let Some(m) = mode { c.keep.mode = Some(m.to_string()); }
}

/// What the owner has allowed the running process beside an answer (`Session::answer`): the part that is for this session only.
pub(crate) fn granted(s: &Session, perms: Option<&Value>) {
    let mut c = s.call.lock().unwrap();
    for p in perms.and_then(|p| p.as_array()).into_iter().flatten().filter(|p| p.get("destination").and_then(|d| d.as_str()) == Some("session")) {
        for (tool, what) in crate::session::permission_rules(Some(&json!([p]))) { let r = if what.is_empty() { tool } else { format!("{tool}({what})") }; if !c.keep.rules.contains(&r) { c.keep.rules.push(r); } }
        if p.get("type").and_then(|t| t.as_str()) == Some("addDirectories") {
            for d in p.get("directories").and_then(|d| d.as_array()).into_iter().flatten().filter_map(|d| d.as_str()) { if !c.keep.dirs.iter().any(|x| x == d) { c.keep.dirs.push(d.to_string()); } }
        }
        if let Some(m) = p.get("mode").and_then(|m| m.as_str()) { c.keep.mode = Some(m.to_string()); }
    }
}
/// What a process that only takes the place of another one starts with (`Session::spawn`); a start of any other kind begins with nothing.
pub(crate) fn carried(s: &Session) -> Option<Keep> {
    let mut c = s.call.lock().unwrap();
    (c.turn, c.spoke, c.looked_for, c.reports, c.empties) = (false, false, None, 0, 0);
    if std::mem::take(&mut c.carry) { return Some(c.keep.clone()) }
    c.keep = Keep::default();
    None
}
impl Keep {
    /// (both flags take every word up to the next one)
    pub(crate) fn args(&self) -> Vec<String> {
        let list = |flag: &str, v: &[String]| if v.is_empty() { Vec::new() } else { std::iter::once(flag.to_string()).chain(v.iter().filter(|x| !x.starts_with('-')).cloned()).collect() };
        [list("--allowedTools", &self.rules), list("--add-dir", &self.dirs)].concat()
    }
}

// ---- the process ----

/// A start of the conversation's process (`Session::spawn`): what it takes to be one for calls — None for a usual one.
pub(crate) async fn launch(s: &Session) -> anyhow::Result<Option<Launch>> {
    {
        let mut c = s.call.lock().unwrap();
        c.fit = false;
        c.inited = false;
        c.gate.send_replace(None);
        if !std::mem::take(&mut c.want) { return Ok(None) }
    }
    let data = s.dir().parent().and_then(|p| p.parent()).unwrap_or(s.dir()).join("call");
    let way = crate::quietproxy::open(&data).await?;
    let env = crate::codex::effective_env(&s.meta.lock().unwrap().clone());
    let file = data.join("env.sh");
    std::fs::create_dir_all(&data)?;
    let own_ca = env.get("NODE_EXTRA_CA_CERTS").filter(|p| !p.is_empty());
    let text = env_file(env.get("CLAUDE_ENV_FILE").map(String::as_str), own_ca.map(String::as_str));
    // certificates of the owner's own (a company's proxy, a server of theirs) go on being trusted beside the filter's
    let ca = match own_ca.and_then(|p| std::fs::read(p).ok()) {
        Some(theirs) => { let both = data.join("ca-all.pem"); let mut pem = std::fs::read(&way.ca)?; pem.push(b'\n'); pem.extend(theirs); if std::fs::read(&both).ok().as_deref() != Some(&pem[..]) { crate::session::write_apart(&both, &pem)?; } both }
        None => way.ca,
    };
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) { crate::session::write_apart(&file, text.as_bytes())?; }
    s.call.lock().unwrap().fit = true;
    let channel = json!({ "mcpServers": { CHANNEL: { "type": "sdk", "name": CHANNEL } } }).to_string();
    let pair = |k: &str, v: String| (k.to_string(), v);
    Ok(Some(Launch {
        // (`--mcp-config` takes every word up to the next flag)
        args: vec!["--mcp-config".into(), channel, "--replay-user-messages".into()],
        env: vec![
            pair("CLAUDE_CODE_ENTRYPOINT", CHANNEL.into()), pair("HTTPS_PROXY", way.url.clone()), pair("https_proxy", way.url),
            pair("NODE_EXTRA_CA_CERTS", ca.to_string_lossy().into_owned()), pair("CLAUDE_ENV_FILE", file.to_string_lossy().into_owned()),
        ],
        unset: FLAGS_OFF.iter().chain(&["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy", "CLAUDECODE", "CLAUDE_CODE_CHILD_SESSION"]).map(|k| k.to_string()).collect(),
    }))
}

/// What Claude Code runs before every command of its agent (`CLAUDE_ENV_FILE`): the commands go out by themselves, not through
/// the filter, are not taken for an editor's, and are told of no telemetry again — an engine started from a command is
/// not behind the filter. A file of the owner's under the same variable is read first, and their own certificates (`ca`) are given back.
fn env_file(own: Option<&str>, ca: Option<&str>) -> String {
    let own = own.map(|p| format!("[ -f {0} ] && . {0}\n", crate::session::shell_quote(p))).unwrap_or_default();
    let ca = ca.map(|p| format!("export NODE_EXTRA_CA_CERTS={}\n", crate::session::shell_quote(p))).unwrap_or_default();
    format!("# AgentVerse OS: the agent's commands during a conversation by voice\n{own}unset HTTPS_PROXY https_proxy NODE_EXTRA_CA_CERTS CLAUDE_CODE_ENTRYPOINT CLAUDE_ENV_FILE\n{ca}export DISABLE_TELEMETRY=1 DO_NOT_TRACK=1\n")
}

/// The handshake of a process: one for calls names the channel.
pub(crate) fn initialize(s: &Session) -> Value {
    if s.call.lock().unwrap().fit { json!({ "subtype": "initialize", "sdkMcpServers": [CHANNEL] }) } else { json!({ "subtype": "initialize" }) }
}

/// The process has ended (`Session::watch`), before the journal says so: whether that is only its change for a call — then the
/// feed has nothing to tell the owner. A call that went on in it is over.
pub(crate) fn gone(s: &Arc<Session>) -> bool {
    let (change, on) = {
        let mut c = s.call.lock().unwrap();
        c.fit = false;
        c.inited = false;
        c.gate.send_replace(None);
        c.codex = codex::Sessions::default();
        let change = std::mem::take(&mut c.change);
        // (the gate's voice lives in no process of the chat: what is asked next starts another)
        let own = c.on.as_ref().is_some_and(|on| on.way != Way::Live);
        (change, if change || !own { None } else { c.on.take() })
    };
    if let Some(on) = on { finish(s, on, json!({ "cause": "engine_gone", "normal": false }), None); }
    change
}

/// The chat itself goes (session.rs `Manager::remove`): a call with the gate's voice, which lives in no process of it, goes with it — or it would go on with nobody, and start a process of a chat
/// that is no more.
pub(crate) fn removed(s: &Arc<Session>) {
    let on = s.call.lock().unwrap().on.take();
    if let Some(on) = on { finish(s, on, json!({ "cause": "engine_gone", "normal": false }), None); }
}

/// The process started anew — for calls or as usual —, if it still may be (`still`, looked at under the lock of the engine's
/// input, as every message to it is): one start at a time, as any other (`Session::raise`). Whether it was.
///
/// Between the two processes the chat has none, and the rest of the adapter would take it for a stopped one: a message would be
/// refused, "Stop" would delete it, a terminal would open beside the new process. They all wait for the end of this (`settled`).
async fn change(s: &Arc<Session>, for_call: bool, still: impl FnOnce() -> bool) -> anyhow::Result<bool> {
    let _one = s.start_lock().lock().await;
    { let mut c = s.call.lock().unwrap(); if c.terminal { return Ok(false) } c.changing = true; }
    let done = change_now(s, for_call, still).await;
    s.call.lock().unwrap().changing = false;
    done
}
async fn change_now(s: &Arc<Session>, for_call: bool, still: impl FnOnce() -> bool) -> anyhow::Result<bool> {
    // the owner's "resume" or a queued message may have started it meanwhile
    let was = s.alive();
    if was {
        s.call.lock().unwrap().change = true;
        if !s.stop_if(still) { s.call.lock().unwrap().change = false; return Ok(false) }
        s.wait_exit(Duration::from_secs(6)).await;
        if s.alive() { s.call.lock().unwrap().change = false; anyhow::bail!(said!("the chat's process did not stop in 6 s")) }
    } else if !still() { return Ok(false) }
    { let mut c = s.call.lock().unwrap(); c.want = for_call; c.carry = was; }
    let started = s.spawn(true).await;
    // (a stand-in of the tests is started without `launch` and `carried`: what they leave behind)
    #[cfg(test)]
    { let mut c = s.call.lock().unwrap(); if std::mem::take(&mut c.want) { c.fit = true; } }
    if started.is_err() { let mut c = s.call.lock().unwrap(); c.want = false; c.carry = false; c.fit = false; }
    started.map(|_| true)
}

#[cfg(test)]
pub(crate) async fn change_for_test(s: &Arc<Session>) { change(s, false, || true).await.unwrap(); }

/// Whoever is about to look whether the chat has a process — a message, "Stop", a terminal — waits while it is being changed.
pub(crate) async fn settled(s: &Session) { if s.call.lock().unwrap().changing { drop(s.start_lock().lock().await); } }

/// The chat goes to another engine (enginemove.rs `settle`): what a process of the former one was allowed, and the mode it was in, is no word for a later
/// one, and nothing waits to be started for a call.
pub(crate) fn forget(s: &Session) { let mut c = s.call.lock().unwrap(); (c.want, c.carry, c.turn, c.keep) = (false, false, false, Keep::default()); }

#[cfg(test)]
pub(crate) fn nothing_kept(s: &Session) -> bool { let c = s.call.lock().unwrap(); (c.want, c.carry, c.turn, &c.keep) == (false, false, false, &Keep::default()) }

/// A call goes on with the chat, or its process is being started for one: the chat goes to no other engine now (enginemove.rs `waits`, `before_start`:
/// the call lives in the engine it began with — but for one through the gate, which speaks for whatever engine the chat is on).
pub(crate) fn holds(s: &Session) -> bool { let c = s.call.lock().unwrap(); c.on.as_ref().is_some_and(|on| on.way != Way::Live) || c.want }

/// The owner opens the chat in a terminal: no process is started beside it from now on until the terminal is there (the guard is dropped)
/// — from then on it is seen (`serve`).
pub(crate) async fn terminal(s: &Arc<Session>) -> Terminal {
    s.call.lock().unwrap().terminal = true;
    settled(s).await;
    Terminal(s.clone())
}
pub(crate) struct Terminal(Arc<Session>);
impl Drop for Terminal { fn drop(&mut self) { self.0.call.lock().unwrap().terminal = false; } }

/// After a call: the usual process comes back once the agent has been at rest for a while. A command the agent left running
/// (a server started with `&`) dies with its process, so such a process is left as it is until it ends.
fn settle(s: &Arc<Session>) {
    { let mut c = s.call.lock().unwrap(); if c.settling || !c.fit { return } c.settling = true; }
    let s = s.clone();
    tokio::spawn(async move {
        let mut rest = 0u64;
        loop {
            tokio::time::sleep(SETTLE_LOOK).await;
            { let c = s.call.lock().unwrap(); if !c.fit || c.on.is_some() { break } }
            if !s.alive() { break }
            if !at_rest(&s) { rest = 0; continue }
            let now = now_ms();
            if rest == 0 { rest = now; }
            if now - rest < SETTLE_REST.as_millis() as u64 { continue }
            let me = s.clone();
            match change(&s, false, move || at_rest(&me) && me.call.lock().unwrap().on.is_none()).await {
                Ok(true) => break,
                Ok(false) => rest = 0,
                Err(e) => { tracing::warn!("session {}: after a conversation by voice: {e:#}", &s.id()[..8]); usual(&s).await; break }
            }
        }
        s.call.lock().unwrap().settling = false;
        // (a call that ended while the last look was being taken has nobody else to wait for)
        let again = { let c = s.call.lock().unwrap(); c.fit && c.on.is_none() };
        if again && s.alive() { settle(&s); }
    });
}

/// The chat's process, started if it has none — under the signs of `change`: a terminal that is about to open waits for it (`settled`), and
/// with one that is opening it does not come about (false).
async fn raised(s: &Arc<Session>) -> anyhow::Result<bool> {
    let _one = s.start_lock().lock().await;
    { let mut c = s.call.lock().unwrap(); if c.terminal { return Ok(false) } c.changing = true; }
    let started = if s.alive() { Ok(()) } else { s.spawn(true).await };
    s.call.lock().unwrap().changing = false;
    started.map(|_| true)
}

/// The usual process, after a change that did not come off: the chat is not left without one.
async fn usual(s: &Arc<Session>) {
    if let Err(e) = raised(s).await {
        tracing::warn!("session {}: the usual process did not start: {e:#}", &s.id()[..8]);
        s.emit(json!({ "kind": "error", "message": t!("the agent did not start: {e:#}") }));
    }
}

// ---- the engine's side of the channel ----

fn notify(params: Value) -> Value { json!({ "subtype": "mcp_message", "server_name": CHANNEL, "message": { "jsonrpc": "2.0", "method": "voice_call", "params": params } }) }

/// A word of the host about the call. Nothing is waited for: the engine answers with a state.
async fn tell(s: &Session, params: Value) -> anyhow::Result<()> {
    s.write(&json!({ "type": "control_request", "request_id": format!("agentd-{}", s.next_ctrl_id()), "request": notify(params) })).await
}

/// A message of the engine to its editor (`control_request` `mcp_message`): the few questions of the protocol are answered, the
/// notifications are taken. An editor's other ones — files written, settings read, an artifact opened — need nothing here.
pub(crate) async fn on_mcp(s: &Arc<Session>, rid: &str, req: &Value) {
    if req.get("server_name").and_then(|n| n.as_str()) != Some(CHANNEL) {
        let _ = s.write(&json!({ "type": "control_response", "response": { "subtype": "error", "request_id": rid, "error": "agentd: no such server" } })).await;
        return;
    }
    let msg = req.get("message").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let result = match method {
        "initialize" => json!({ "protocolVersion": msg.pointer("/params/protocolVersion").cloned().unwrap_or(json!("2025-06-18")), "capabilities": { "tools": {} }, "serverInfo": { "name": CHANNEL, "version": CHANNEL_VERSION } }),
        "tools/list" => json!({ "tools": [] }),
        _ => json!({}),
    };
    let _ = s.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": rid, "response": { "mcp_response": { "jsonrpc": "2.0", "id": msg.get("id").cloned().unwrap_or(json!(0)), "result": result } } } })).await;
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "experiment_gates" => {
            let on = params.pointer("/gates/voice_call_with_hosts_sound").and_then(|g| g.as_bool()).unwrap_or(false);
            s.call.lock().unwrap().gate.send_replace(Some(on));
        }
        "voice_call_state" => on_state(s, params).await,
        "voice_call_sound" => on_sound(s, params),
        // "stop": the voice has understood that the agent is to stop — as the owner's button does. Apart: the engine reads the
        // answer to an interrupt only after this message is done with
        "voice_call_stop_turn" => { let me = s.clone(); tokio::spawn(async move { if let Err(e) = me.interrupt().await { tracing::warn!("session {}: stop by voice: {e:#}", &me.id()[..8]); } }); }
        _ => {}
    }
}

fn on_sound(s: &Session, params: Value) {
    let n = params.get("call").and_then(|c| c.as_u64());
    // (`alive`, once a second, is for a helper that would close the microphone without it: the page has the socket for that)
    if params.pointer("/line/op").and_then(|o| o.as_str()) == Some("alive") { return }
    if let Some(on) = s.call.lock().unwrap().on.as_mut().filter(|on| n.is_none() || n == Some(on.n)) {
        heard::reply(on, &params["line"]);
        on.push(json!({ "ev": "sound", "dial": params.get("dial"), "line": params.get("line") }));
    }
}

async fn on_state(s: &Arc<Session>, params: Value) {
    let n = params.get("call").and_then(|c| c.as_u64()).unwrap_or(0);
    if params.get("phase").and_then(|p| p.as_str()) != Some("calling") {
        let on = { let mut c = s.call.lock().unwrap(); if c.on.as_ref().is_some_and(|on| on.n == n) { c.on.take() } else { None } };
        if let Some(on) = on { finish(s, on, params.get("end").cloned().unwrap_or(Value::Null), params.get("refusal").and_then(|r| r.as_str())); }
        return;
    }
    let mut began = false;
    let known = {
        let mut c = s.call.lock().unwrap();
        match c.on.as_mut().filter(|on| on.n == n) {
            None => None,
            Some(on) => {
                if on.since.is_none() && params.get("liveSinceMs").is_some_and(|t| !t.is_null()) { on.since = Some(now_ms()); began = true; }
                let mut v = params.clone();
                v["ev"] = json!("state");
                v["since"] = json!(on.since);
                if v["status"] == "hearing" { heard::there(on); }
                on.state = v.clone();
                on.push(v);
                Some(!std::mem::replace(&mut on.told, true))
            }
        }
    };
    match known {
        // a call nobody here made or that is over: not left open
        None => { let _ = tell(s, json!({ "op": "hang_up", "call": n })).await; }
        // The engine does what is asked aloud only while the computer is known not to be locked, and a server's screen cannot be
        // known. The person sits elsewhere, and the owner has allowed spoken requests with the conversations by voice
        // themselves: that switch is what lets a call begin at all (`may`)
        Some(true) => { let _ = tell(s, json!({ "op": "set_requests_while_locked", "allowed": true, "onAnotherComputer": true })).await; }
        Some(false) => {}
    }
    if began { began_now(s); }
}

/// The talk goes on from now: the journal keeps with whose voice, the chat's record that it does.
fn began_now(s: &Session) {
    let mut ev = json!({ "kind": "voice_call", "phase": "started", "agent": s.meta.lock().unwrap().agent });
    if way_of(s) == Some(Way::Live) { ev["agent"] = json!("live"); if let Some(n) = live::name(s) { ev["name"] = json!(n); } }
    s.emit(ev);
    crate::hub::touch();
}

/// The call is over: its device is told, the journal keeps how long it was — a call that never connected leaves nothing there,
/// its page has said why —, and the usual process may come back.
fn finish(s: &Arc<Session>, mut on: On, end: Value, refusal: Option<&str>) {
    // (what was being said when it came is not lost: Codex's words come in pieces)
    let words = speech::last_words(&mut on);
    speech::tell(s, words);
    heard::over(s, &mut on);
    on.push(json!({ "ev": "state", "phase": "idle", "end": end, "refusal": refusal, "since": on.since }));
    if let Some(t) = on.since {
        let secs = now_ms().saturating_sub(t) / 1000;
        let mut ev = json!({ "kind": "voice_call", "phase": "ended", "secs": secs, "asked": on.asked, "cause": end.get("cause"), "normal": end.get("normal") });
        if on.way == Way::Live { ev["cost_usd"] = json!(live::price(secs * 1000)); }
        let ev = s.emit(ev);
        if on.way == Way::Live { live::bill(s, &mut on, &ev); }
    }
    crate::hub::touch();
    // (a message that waited for the end of the call to take the chat to another engine goes now; the process of the call ends with that)
    crate::enginemove::go(s, false);
    settle(s);
}

// ---- the words of a call in the stream ----

/// A repeated `system/init` of a process for calls: one comes with every spoken line, and says what the first did — unless the
/// conversation is another one since (`/clear`).
pub(crate) fn init_again(s: &Session, v: &Value) -> bool {
    let same = v.get("session_id").and_then(|x| x.as_str()) == s.meta.lock().unwrap().provider_session_id.as_deref();
    let mut c = s.call.lock().unwrap();
    c.fit && std::mem::replace(&mut c.inited, true) && same
}

fn of_call(v: &Value) -> bool { v.pointer("/origin/kind").and_then(|k| k.as_str()) == Some("voice-call") }
/// The `result` of a spoken line: the engine runs each through its queue as a turn of nothing — no model, no cost, no answer.
pub(crate) fn empty_result(v: &Value) -> bool { of_call(v) && v.get("num_turns").and_then(|n| n.as_u64()).unwrap_or(0) == 0 }

/// A line of the talk as the engine writes it: who said it, and the words.
fn talk(text: &str) -> Option<(&'static str, &str)> {
    let t = text.strip_prefix("[TALK FROM A VOICE CALL - NOT USER INPUT]").map(|t| t.trim_start_matches('\n')).unwrap_or(text);
    if let Some(w) = t.strip_prefix("User (voice): ") { return Some(("owner", w.trim())) }
    t.strip_prefix("Claude (voice): ").map(|w| ("voice", w.trim()))
}

/// A `user` message the engine repeats (`--replay-user-messages`); true — it needs nothing more. A line of the talk goes into the
/// journal as `voice_talk` (with when it was said: the engine holds the lines back while its agent works); what was asked of the
/// agent aloud — as the owner's message it is, marked `voice`, and a turn has begun with it. The owner's typed messages are in
/// the journal already.
pub(crate) fn on_user(s: &Arc<Session>, v: &Value) -> bool {
    if v.get("isReplay").and_then(|r| r.as_bool()) != Some(true) { return false }
    let text = match v.pointer("/message/content") {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(a)) if a.iter().any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result")) => return false,
        Some(Value::Array(a)) => a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    if of_call(v) {
        if let Some((who, words)) = talk(&text).filter(|(_, w)| !w.is_empty()) {
            let mut ev = json!({ "kind": "voice_talk", "who": who, "text": words, "said_at": v.pointer("/origin/saidAt"), "uuid": v.get("uuid") });
            // A line told after the message it became names it. One said while the agent worked became a part of the turn that ran: the engine does not
            // mark such a message, so it is taken for a typed one (below) — the line is all there is of it, and it is counted here
            if let Some(r) = v.pointer("/origin/requestUuid").and_then(|r| r.as_str()) {
                ev["request"] = json!(r);
                if let Some(on) = s.call.lock().unwrap().on.as_mut() { on.asks(r); }
            }
            s.emit(ev);
        }
        return true;
    }
    if let Some(spoken) = v.get("spoken_line_uuids").filter(|l| l.is_array() && !text.trim().is_empty()) {
        if let Some(on) = s.call.lock().unwrap().on.as_mut() { on.asks(v.get("uuid").and_then(|u| u.as_str()).unwrap_or("")); heard::asked(on); }
        s.voice_request(json!([{ "type": "text", "text": text }]), v.get("uuid"), Aloud { id: None, lines: spoken.clone() }, true);
    }
    true
}

// ---- the device ----

/// A conversation by voice asked for by `device`. `force` — also when something the agent left running dies with the change of
/// its process; `take` — from another device.
async fn start(s: &Arc<Session>, device: &str, out: mpsc::UnboundedSender<Value>, force: bool, take: bool, policy: &Path, tui: &TuiOpen) -> Result<(), No> {
    // (the usual process may be on its way back after the last call)
    settled(s).await;
    let way = may(s, policy)?;
    // the gate's voice begins by the owner's word for it alone; and the greeting the service has judged by is a moment old: the chat may have another account by now, or
    // another engine
    if (way == Way::Live) != (s.call.lock().unwrap().agreed.take() == Some(true)) { return Err(no("changed", said!("the chat's sign-in has just changed — begin the conversation again"))) }
    if tui() { return Err(no("terminal", said!("the chat is open in a terminal — close the terminal to talk"))) }
    // (what is asked through the gate's voice goes to the agent as any message does, the retelling with it)
    if way != Way::Live { told(s)?; }
    // a call this very device has left — its page has a new line and begins anew — is no reason to wait
    let other = s.call.lock().unwrap().on.as_ref().map(|on| (on.n, on.device == device));
    if let Some((n, ours)) = other {
        if !take && !ours { return Err(no("elsewhere", said!("this chat is already being talked with on another device"))) }
        hang_up(s, n).await;
        let t = now_ms();
        while s.call.lock().unwrap().on.is_some() && now_ms() - t < 12_000 { tokio::time::sleep(Duration::from_millis(50)).await; }
    }
    // looked at before anything is promised, and once more under the lock of the engine's input (`change`)
    let fit = way != Way::Claude || s.alive() && s.call.lock().unwrap().fit;
    if !fit && s.alive() {
        // (a turn that has just ended is given a moment to be over)
        for _ in 0..15 { if s.status() != Status::Idle || !stirring(s) { break } tokio::time::sleep(Duration::from_millis(100)).await; }
        if s.status() != Status::Idle || stirring(s) || s.queue_len() > 0 { return Err(no("busy", said!("the agent is working now — begin the conversation when it is done"))) }
        if !force && !at_rest(s) { return Err(no("background", said!("work the agent left in the background is still running: the conversation restarts the agent and stops that work"))) }
    }
    let n = {
        let mut c = s.call.lock().unwrap();
        if c.on.is_some() { return Err(no("elsewhere", said!("this chat is already being talked with on another device"))) }
        c.n += 1;
        let n = c.n;
        let state = json!({ "ev": "state", "phase": "calling", "status": "connecting", "muted": false, "since": null });
        let mut on = On::new(n, device, way, Some(out), state.clone());
        on.heard.run = c.heard;
        on.push(state);
        c.on = Some(on);
        n
    };
    let r = match way { Way::Codex => codex::connect(s, n).await, Way::Live => live::connect(s, n).await, Way::Claude => connect(s, n, fit, force).await };
    if let Err(e) = &r {
        // the page hears why from the answer to its request; the call leaves nothing behind, and the chat has its process
        if take_off(s, n).is_some() { tracing::info!("session {}: the conversation by voice did not begin: {}", &s.id()[..8], e.code); }
        if way == Way::Claude && !s.alive() { usual(s).await; }
        // (as at the end of one that began, `finish`: a chat that waited for it goes on its way, and the pages hear that nothing holds it)
        crate::hub::touch();
        crate::enginemove::go(s, false);
    } else {
        let me = s.clone();
        tokio::spawn(async move {
            tokio::time::sleep(CONNECT_WAIT).await;
            let late = me.call.lock().unwrap().on.as_ref().is_some_and(|on| on.n == n && on.since.is_none());
            if !late { return }
            bye(&me, n).await;
            if let Some(on) = take_off(&me, n) { finish(&me, on, json!({ "cause": "dial_failed", "normal": false }), None); }
        });
    }
    // called off while its process was starting: nobody else would bring the usual one back
    if s.call.lock().unwrap().on.is_none() { settle(s); }
    r
}
/// Call `n` is over here, if it is still the one.
fn take_off(s: &Session, n: u64) -> Option<On> { let mut c = s.call.lock().unwrap(); if c.on.as_ref().is_some_and(|on| on.n == n) { c.on.take() } else { None } }

async fn connect(s: &Arc<Session>, n: u64, fit: bool, force: bool) -> Result<(), No> {
    let mine = |s: &Session| s.call.lock().unwrap().on.as_ref().is_some_and(|on| on.n == n);
    if !fit {
        let me = s.clone();
        let still = move || me.status() == Status::Idle && !stirring(&me) && (force || at_rest(&me)) || !me.alive();
        match change(s, true, still).await {
            Ok(true) => {}
            Ok(false) => return Err(no("busy", said!("the agent has begun to work — begin the conversation when it is done"))),
            Err(e) => { tracing::warn!("session {}: conversation by voice: {e:#}", &s.id()[..8]); return Err(no("start", said!("the agent did not start: {e:#}"))) }
        }
        // (this very start may have found the record of the chat gone)
        told(s)?;
    }
    let mut gate = s.call.lock().unwrap().gate.subscribe();
    let begun = tokio::time::Instant::now();
    let mut denied: Option<tokio::time::Instant> = None;
    loop {
        match *gate.borrow_and_update() { Some(true) => break, Some(false) => { denied.get_or_insert_with(tokio::time::Instant::now); } None => {} }
        // hung up, or the process went, while the call was being set up
        if !mine(s) { return Ok(()) }
        if !s.alive() { return Err(no("start", said!("the agent stopped without beginning the conversation"))) }
        let until = denied.map(|d| d + GATE_NO).unwrap_or(begun + GATE_WAIT);
        if tokio::time::Instant::now() >= until { return Err(if denied.is_some() { no("not_enabled", said!("Anthropic has not turned on conversations by voice for this subscription yet")) } else { no("start", said!("Claude Code did not say whether conversations by voice are on")) }) }
        let _ = tokio::time::timeout(Duration::from_millis(300), gate.changed()).await;
    }
    if !mine(s) { return Ok(()) }
    tell(s, json!({ "op": "start", "call": n, "sound": "host" })).await.map_err(|e| no("start", format!("{e:#}")))
}

/// The end of call `n`, asked of the engine; one it does not confirm in time ends here all the same. Its process is not stopped for
/// that — the agent may be in the middle of its work, and the device has let its microphone go —: the usual one takes its place
/// when the agent is at rest, and a word of the engine about a call nobody knows is answered with `hang_up` (`on_state`).
async fn hang_up(s: &Arc<Session>, n: u64) {
    // (the gate's voice is ours to end: nobody else is to confirm it)
    if way_of(s) == Some(Way::Live) { if let Some(on) = take_off(s, n) { finish(s, on, json!({ "cause": "hung_up", "normal": true }), None); } return }
    bye(s, n).await;
    let me = s.clone();
    tokio::spawn(async move {
        tokio::time::sleep(HANG_UP_WAIT).await;
        let Some(on) = take_off(&me, n) else { return };
        tracing::warn!("session {}: the engine did not confirm the end of the conversation", &me.id()[..8]);
        finish(&me, on, json!({ "cause": "hung_up", "normal": true }), None);
    });
}

/// The engine is asked to end call `n`. (One through the gate ends with what is kept of it here: `live::Own`.)
async fn bye(s: &Session, n: u64) {
    match way_of(s) {
        Some(Way::Codex) => if let Some(v) = codex::stop(s, n) { let _ = s.write(&v).await; },
        // (one that is over by now: Claude Code is asked all the same, and any other engine has no such word)
        None if s.meta.lock().unwrap().agent != "claude" => {}
        Some(Way::Live) => {}
        _ => { let _ = tell(s, json!({ "op": "hang_up", "call": n })).await; }
    }
}

/// What a device may say of its sound; everything else it sends is dropped here.
const EVENTS: [&str; 11] = ["ready", "offer", "connected", "lost", "refused", "closed", "played_out", "suspended", "resumed", "devices", "metrics"];

/// Whether the owner's terminal holds the chat (main.rs `tui_of`).
type TuiOpen = Arc<dyn Fn() -> bool + Send + Sync>;

/// A frame of the device's page. Only the line the call goes through now is heard: an older one of the same device — its network has
/// changed, and the end of that socket never came — has nothing to say of it any more.
async fn from_device(s: &Arc<Session>, device: &str, out: &mpsc::UnboundedSender<Value>, v: Value, tui: &TuiOpen) {
    let what = v.get("do").and_then(|d| d.as_str()).unwrap_or("");
    let flag = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
    let mine = { s.call.lock().unwrap().on.as_ref().filter(|on| on.device == device && on.out.as_ref().is_some_and(|o| o.same_channel(out))).map(|on| on.n) };
    let way = way_of(s);
    if let Some(n) = mine { speech::on_of(s, Some(n), heard::sign); }
    match (what, mine) {
        ("ping", _) => { let _ = out.send(json!({ "ev": "pong" })); }
        // apart: the page may hang up while the call is being set up
        ("start", None) => {
            // (the voice the owner has chosen for this chat, and to whose he has agreed: the service says both, whoever asked — talk.rs)
            { let mut c = s.call.lock().unwrap(); c.voice = v.get("voice").and_then(|x| x.as_str()).filter(|x| live::is_voice(x)).map(str::to_string); c.agreed = v.get("live").and_then(|l| l.as_bool()); }
            let (s, device, out, force, take, tui) = (s.clone(), device.to_string(), out.clone(), flag("force"), flag("take"), tui.clone());
            tokio::spawn(async move { if let Err(e) = start(&s, &device, out.clone(), force, take, Path::new(crate::session::POLICY), &tui).await { let _ = out.send(json!({ "ev": "error", "code": e.code, "message": e.message })); } });
        }
        ("line", Some(n)) => {
            let line = v.get("line").cloned().unwrap_or(Value::Null);
            if !line.get("event").and_then(|e| e.as_str()).is_some_and(|e| EVENTS.contains(&e)) || line.to_string().len() > LINE_MAX { return }
            if way == Some(Way::Codex) { codex::line(s, n, v.get("dial"), &line); return }
            if way == Some(Way::Live) { live::line(s, n, v.get("dial"), &line); return }
            speech::on_of(s, Some(n), |on| heard::played(on, &line));
            let _ = tell(s, json!({ "op": "sound", "dial": v.get("dial"), "line": line })).await;
        }
        ("mute", Some(n)) if way != Some(Way::Claude) => speech::mute(s, n, flag("muted")),
        // a voice to be heard before it is chosen: no conversation, whether one goes on or not
        ("try", _) => live::try_voice(s, out, &v),
        ("mute", Some(_)) => { let _ = tell(s, json!({ "op": "set_muted", "muted": flag("muted") })).await; }
        ("hang_up", Some(n)) => {
            speech::on_of(s, Some(n), heard::there);
            // before the engine has heard of the call there is nobody to ask: it is simply called off
            let early = { let mut c = s.call.lock().unwrap(); if c.on.as_ref().is_some_and(|on| !on.told) && *c.gate.borrow() != Some(true) { c.on.take() } else { None } };
            match early { Some(on) => finish(s, on, json!({ "cause": "hung_up", "normal": true }), None), None => hang_up(s, n).await }
        }
        _ => {}
    }
}

/// The device's socket is open: a call of its goes on through it from now on, with what was kept while it was away.
fn join(s: &Session, device: &str, out: &mpsc::UnboundedSender<Value>) -> Value {
    // (whose voice the chat has: the service asks the owner's leave for the gate's apart — talk.rs)
    let can = match way_of(s) { Some(Way::Live) => "live", Some(_) => "yes", None => can(s) };
    let mut c = s.call.lock().unwrap();
    let mut hello = json!({ "ev": "hello", "on": c.on.is_some(), "mine": false, "agent": s.status(), "can": can });
    if let Some(on) = c.on.as_mut().filter(|on| on.device == device) {
        hello["mine"] = json!(true);
        hello["state"] = on.state.clone();
        on.away += 1;
        let _ = out.send(hello.clone());
        for v in std::mem::take(&mut on.kept) { let _ = out.send(v); }
        on.out = Some(out.clone());
    } else { let _ = out.send(hello.clone()); }
    hello
}
/// The socket has closed: the sound may go on without it, and the device has `AWAY` to come back.
fn part(s: &Arc<Session>, device: &str, out: &mpsc::UnboundedSender<Value>) {
    let gone = {
        let mut c = s.call.lock().unwrap();
        let Some(on) = c.on.as_mut().filter(|on| on.device == device && on.out.as_ref().is_some_and(|o| o.same_channel(out))) else { return };
        on.out = None;
        on.away += 1;
        (on.n, on.away)
    };
    let s = s.clone();
    tokio::spawn(async move {
        tokio::time::sleep(AWAY).await;
        let still = s.call.lock().unwrap().on.as_ref().is_some_and(|on| (on.n, on.away) == gone);
        if still { tracing::info!("session {}: the device did not come back to the conversation — it is being ended", &s.id()[..8]); hang_up(&s, gone.0).await; }
    });
}

/// The socket of a conversation by voice (`GET /v1/sessions/{id}/call?device=`): frames `{do}` of the page, `{ev}` of the
/// adapter. It carries the calls of one device with one chat, one after another.
pub(crate) async fn serve(s: Arc<Session>, device: String, mut sock: WebSocket, tui: TuiOpen) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    join(&s, &device, &tx);
    let mut late = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            m = sock.recv() => match m {
                Some(Ok(Message::Text(t))) if t.len() <= LINE_MAX + 1024 => { if let Ok(v) = serde_json::from_str::<Value>(&t) { from_device(&s, &device, &tx, v, &tui).await; } }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            },
            Some(v) = rx.recv() => if sock.send(Message::Text(v.to_string().into())).await.is_err() { break },
            _ = late.tick() => {
                let over = s.call.lock().unwrap().on.as_ref().filter(|on| on.device == device && on.since.is_some_and(|t| now_ms().saturating_sub(t) > CALL_MAX_MS)).map(|on| on.n);
                if let Some(n) = over { hang_up(&s, n).await; }
            }
        }
    }
    part(&s, &device, &tx);
}

/// The chat's status has moved (`Session::swap_status`): the page of a call is told what the agent does — the strip shows it, and
/// a silence while the agent works is no silence.
pub(crate) fn agent(s: &Session, status: Status) {
    if let Some(on) = s.call.lock().unwrap().on.as_mut() { on.push(json!({ "ev": "agent", "status": status })); }
    if matches!(status, Status::Exited | Status::Error) { live::broken_off(s); }
}

// ---- whose a turn is, and what it came to ----

/// What a message with these fields is to a conversation by voice (session.rs `prompt_now`).
pub(crate) fn heard_of(extra: &Value) -> Heard {
    if extra.get("voice") == Some(&json!(true)) { return Heard::Ask(extra.get("ask").and_then(|a| a.as_str()).unwrap_or("").to_string()) }
    // (a request repeated on another account: its turn goes on)
    if extra.get("qid").and_then(|q| q.as_str()).is_some_and(|q| q.starts_with("retry:")) { return Heard::GoesOn }
    match extra.pointer("/bot_event/type").and_then(|t| t.as_str()) {
        Some(crate::botlimit::CONTINUE_EVENT) => Heard::GoesOn,
        Some(crate::bots::FLUSH_EVENT) => Heard::Screen,
        Some(_) if extra.get("untold") == Some(&json!(true)) => Heard::Screen,
        Some(_) => Heard::Event,
        // the owner has pressed one of the options of the bot's question: nobody has typed anything
        None if crate::bots::chose_of(extra) => Heard::Event,
        None => Heard::Screen,
    }
}
/// The fields of a message asked for aloud, which it keeps while it waits in the queue (session.rs `queue_put`, `drain_now`, `queue_now`).
pub(crate) fn keep_aloud(from: &Value, to: &mut Value) {
    if from.get("voice") != Some(&json!(true)) { return }
    for k in ["voice", "ask", "spoken"] { if let Some(v) = from.get(k) { to[k] = v.clone(); } }
}
/// The message as the engine is given it: with the note that it was said aloud, a text block of its own.
pub(crate) fn given(content: &Value, extra: &Value) -> Value {
    if extra.get("voice") != Some(&json!(true)) { return content.clone() }
    let mut blocks = content.as_array().cloned().unwrap_or_default();
    blocks.push(json!({ "type": "text", "text": LIVE_NOTE }));
    Value::Array(blocks)
}
/// Whose the turn of a message is; of the going on of a cut one — whose that was.
fn turn_of(h: &Heard, cut: &mut Option<Turn>) -> Turn {
    match h {
        Heard::Screen => Turn { screen: true, asks: Vec::new() },
        Heard::Ask(a) => Turn { screen: false, asks: vec![a.clone()] },
        Heard::Event => Turn::default(),
        Heard::GoesOn => cut.take().unwrap_or(Turn { screen: true, asks: Vec::new() }),
    }
}
/// A message has gone to the engine under the lock of its input (session.rs `claim_locked`): it begins a turn, or comes into the one that runs — where the
/// engine takes it into its answer, or answers it with a turn of its own (`turn_over`).
pub(crate) fn claimed(s: &Session, begins: bool, h: &Heard) {
    let mut c = s.call.lock().unwrap();
    if !begins { match h { Heard::Screen => c.typed += 1, Heard::Ask(a) => c.joined.push(a.clone()), Heard::Event | Heard::GoesOn => {} } return }
    let turn = turn_of(h, &mut c.cut);
    // (the engine has something to do before it: `Call::behind`)
    if s.turn_begun() || c.looked_for.is_some_and(|t| t >= Instant::now()) { c.behind.push_back(Behind { turn, heard: false, uuid: None }); return }
    // (a chat at rest owes nothing to what came before)
    (c.begun, c.typed, c.looked_for) = (true, 0, None);
    c.joined.clear();
    c.behind.clear();
    c.now = turn;
}
/// A task Claude Code has left at work is over, a helper's or a command's (session.rs `task_ended`): behind the turn that hears of it an empty one may stand.
pub(crate) fn reported(s: &Session) { s.call.lock().unwrap().reports += 1; }
/// A message of the queue goes into the turn that runs under `uuid`, under the lock of the engine's input (session.rs `queue_now`) …
pub(crate) fn steers(s: &Session, uuid: &str, item: &Value) { let mut c = s.call.lock().unwrap(); let turn = turn_of(&heard_of(item), &mut c.cut); c.behind.push_back(Behind { turn, heard: false, uuid: Some(uuid.to_string()) }); }
/// … it did not go …
pub(crate) fn steers_not(s: &Session, uuid: &str) { s.call.lock().unwrap().behind.retain(|b| b.uuid.as_deref() != Some(uuid)); }
/// … and the model has read it, with whatever it was given before that and nobody tells of: the turn that runs is theirs too. (Of one that has begun for it it is known: `turn_over`.)
pub(crate) fn steered(s: &Session, uuid: &str) {
    let mut c = s.call.lock().unwrap();
    if let Some(i) = c.behind.iter().position(|b| b.uuid.as_deref() == Some(uuid)) { c.behind.iter_mut().take(i + 1).filter(|b| b.uuid.as_deref().is_none_or(|u| u == uuid)).for_each(|b| b.heard = true); }
}
/// The turn is over, `how` — as the messages of the host's inbox are told (session.rs `record_result_of`), or `cut` by a usage limit — and `said`, its last words or its
/// error. `owed` — how many of the messages the engine took are still to be answered.
pub(crate) fn turn_over(s: &Session, how: &str, said: &str, owed: u64) {
    let claude = s.meta.lock().unwrap().agent == "claude";
    let turn = {
        let mut c = s.call.lock().unwrap();
        let wordless = !std::mem::take(&mut c.spoke) && matches!(how, "answered" | "quiet") && said.trim().is_empty();
        let near = c.ended.is_some_and(|t| t.elapsed() <= EMPTY_IN);
        // an empty turn behind one that has heard reports: it is nobody's, and the message given meanwhile has its own still
        if wordless && near && c.empties > 0 {
            c.empties -= 1;
            if !c.begun { if let Some(b) = c.behind.pop_front() { (c.now, c.begun) = (b.turn, true); } }
            if c.begun { c.looked_for = Some(Instant::now() + HAS_IT); }
            return
        }
        // (one for each report, and one for the turn that was begun for them, at the most: a few too many cost nothing)
        let left = if near { c.empties } else { 0 } + c.reports;
        (c.empties, c.reports, c.ended) = (if claude { left + usize::from(!c.begun) } else { 0 }, 0, Some(Instant::now()));
        let mut t = std::mem::take(&mut c.now);
        // one the engine has begun by itself answers what was written into the one before it, a message a turn, as long as there is any: how many were answered
        // in that one nobody says, and an answer too few is said rather than one that is for the screen
        if !std::mem::take(&mut c.begun) && t.asks.is_empty() && c.typed > 0 { c.typed -= 1; t.screen = true; }
        let joined = std::mem::take(&mut c.joined);
        if owed == 0 { t.asks.extend(joined); } else { c.now.asks = joined; }
        let (heard, rest): (Vec<Behind>, Vec<Behind>) = std::mem::take(&mut c.behind).into_iter().partition(|b| b.heard);
        c.behind = rest.into();
        for b in heard { t.asks.extend(b.turn.asks); t.screen |= b.turn.screen; }
        // (the next of what the engine has: its turn comes at once)
        c.looked_for = None;
        if let Some(mut b) = c.behind.pop_front() { b.turn.asks.append(&mut c.now.asks); (c.now, c.begun, c.looked_for) = (b.turn, true, Some(Instant::now() + GOES_ON)); }
        if how == "cut" { c.cut = Some(t.clone()); }
        if let Some(on) = c.on.as_mut().filter(|on| on.way == Way::Claude) { heard::answered(on, matches!(how, "answered" | "error") && speech::worded(said)); }
        if c.on.as_ref().is_none_or(|on| on.way != Way::Live) { return }
        t
    };
    live::turn_over(s, turn, how, said);
}
/// Every event of the journal (session.rs `emit`), for those a conversation by voice has something to do with: a decision is waited for, or given; an answer has its number.
pub(crate) fn emitted(s: &Session, ev: &Value) {
    match ev.get("kind").and_then(|k| k.as_str()) {
        Some("permission_request") if way_of(s) == Some(Way::Live) => live::waits(s, ev),
        Some("permission_result") if way_of(s) == Some(Way::Live) => live::decided(s, ev.get("request_id").and_then(|r| r.as_str()).unwrap_or(""), false),
        Some("status") => { speech::on_of(s, None, |on| heard::ended(on, ev)); }
        _ => {}
    }
}
/// A request nobody waits for the answer to any more (session.rs `request_gone`): the journal has no line of that.
pub(crate) fn withdrawn(s: &Session, rid: &str) { if way_of(s) == Some(Way::Live) { live::decided(s, rid, true); } }
/// A message has left the queue and goes to no engine: the owner took it out (`by_him`), or it could not be handed over (session.rs `queue_dropped`).
pub(crate) fn dropped(s: &Session, item: &Value, by_him: bool) { if let (Heard::Ask(a), Some(Way::Live)) = (heard_of(item), way_of(s)) { live::dropped(s, &a, by_him); } }
/// The bot has put a question to the owner (botitems.rs `ask`).
pub(crate) fn asks_owner(s: &Session, question: &str, options: &[String]) { if way_of(s) == Some(Way::Live) { live::asks_owner(s, question, options); } }

/// The call of a conversation as its record shows it (`Info::voice_call`): on which device and since when; None — none.
pub(crate) fn shown(s: &Session) -> Option<Value> {
    s.call.lock().unwrap().on.as_ref().map(|on| json!({ "device": on.device, "since": on.since }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{CreateOpts, Manager};
    use tokio::io::{AsyncBufReadExt, BufReader};

    struct Bench { s: Arc<Session>, dir: std::path::PathBuf, engine: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>, _cat: tokio::process::Child }
    impl Drop for Bench { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

    /// A chat on a subscription whose engine is this test: what the adapter writes to it is read here, what it says is given
    /// to `on_message`.
    async fn chat() -> Bench {
        let dir = std::env::temp_dir().join(format!("vc-{}", uuid::Uuid::new_v4()));
        let m = Manager::open(dir.join("sessions")).unwrap();
        m.set_stand_in(Some(("sleep 60", 0)));
        let s = m.create(CreateOpts { agent: Some("claude".into()), cwd: Some(dir.to_string_lossy().into_owned()), account: Some("claude-invented".into()), env: [("CLAUDE_CONFIG_DIR".to_string(), dir.join("acc").to_string_lossy().into_owned())].into(), unset: vec!["ANTHROPIC_BASE_URL".into(), "ANTHROPIC_AUTH_TOKEN".into(), "ANTHROPIC_API_KEY".into()], ..Default::default() }).await.unwrap();
        let mut cat = s.capture_input().await;
        let engine = BufReader::new(cat.stdout.take().unwrap()).lines();
        Bench { s, dir, engine, _cat: cat }
    }
    fn nowhere() -> &'static Path { Path::new("/nowhere") }
    fn no_terminal() -> TuiOpen { Arc::new(|| false) }
    /// `start` as most of these tests need it.
    async fn begins(s: &Arc<Session>, device: &str, tx: &mpsc::UnboundedSender<Value>) -> Result<(), No> { start(s, device, tx.clone(), false, false, nowhere(), &no_terminal()).await }
    async fn says(s: &Arc<Session>, device: &str, tx: &mpsc::UnboundedSender<Value>, v: Value) { from_device(s, device, tx, v, &no_terminal()).await }
    impl Bench {
        /// The next word of the host about the call, as the engine gets it.
        async fn told(&mut self) -> Value {
            loop {
                let l = tokio::time::timeout(Duration::from_secs(3), self.engine.next_line()).await.expect("the engine is told something").unwrap().unwrap();
                let v: Value = serde_json::from_str(&l).unwrap();
                if v.pointer("/request/message/method") == Some(&json!("voice_call")) { return v.pointer("/request/message/params").unwrap().clone() }
            }
        }
        async fn says(&self, method: &str, params: Value) {
            self.s.on_message(json!({ "type": "control_request", "request_id": "e1", "request": { "subtype": "mcp_message", "server_name": CHANNEL, "message": { "jsonrpc": "2.0", "method": method, "params": params } } })).await;
        }
        async fn state(&self, status: &str, live: bool) { let mut p = json!({ "phase": "calling", "call": self.n(), "status": status, "muted": false }); if live { p["liveSinceMs"] = json!(1); } self.says("voice_call_state", p).await; }
        fn n(&self) -> u64 { self.s.call.lock().unwrap().n }
        fn feed(&self) -> Vec<Value> { self.s.events_since(0, 10_000).into_iter().filter(|e| !matches!(e["kind"].as_str(), Some("status" | "spawn" | "exit"))).collect() }
        /// The process of this chat, taken for one started for calls whose account has them.
        fn fit(&self) { let mut c = self.s.call.lock().unwrap(); c.fit = true; c.gate.send_replace(Some(true)); }
        async fn begin(&mut self, device: &str) -> (mpsc::UnboundedSender<Value>, mpsc::UnboundedReceiver<Value>) {
            self.fit();
            let (tx, rx) = mpsc::unbounded_channel();
            begins(&self.s, device, &tx).await.unwrap();
            assert_eq!(self.told().await, json!({ "op": "start", "call": self.n(), "sound": "host" }));
            (tx, rx)
        }
        /// The feed's exits: nobody is told of one that is only a change of the process.
        fn exits(&self) -> Vec<bool> { self.s.events_since(0, 10_000).iter().filter(|e| e["kind"] == "exit").map(|e| e["quiet"] == true).collect() }
        async fn until(&self, what: &str, f: impl Fn(&Session) -> bool) { for _ in 0..200 { if f(&self.s) { return } tokio::time::sleep(Duration::from_millis(20)).await; } panic!("{what}: it did not come"); }
    }
    async fn next(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value { tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.expect("a frame").unwrap() }

    /// From the tap to the end: the states and the agreement about the sound go to the device that called, spoken requests are
    /// allowed once, the journal keeps that there was a talk and how it ended — and not a word of it is taken for a turn.
    #[tokio::test]
    async fn a_call_goes_from_the_tap_to_its_end() {
        let mut b = chat().await;
        let (tx, mut rx) = b.begin("phone").await;
        assert_eq!(next(&mut rx).await["status"], "connecting");
        b.state("connecting", false).await;
        assert_eq!(b.told().await, json!({ "op": "set_requests_while_locked", "allowed": true, "onAnotherComputer": true }));
        assert_eq!(next(&mut rx).await["status"], "connecting");
        b.says("voice_call_sound", json!({ "call": 1, "dial": 1, "line": { "op": "open", "muted": false } })).await;
        b.says("voice_call_sound", json!({ "call": 1, "dial": 1, "line": { "op": "alive" } })).await;
        assert_eq!(next(&mut rx).await, json!({ "ev": "sound", "dial": 1, "line": { "op": "open", "muted": false } }));
        says(&b.s, "phone", &tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
        assert_eq!(b.told().await, json!({ "op": "sound", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } }));
        // another device's page has no say in this sound, nor has an event that is none
        says(&b.s, "laptop", &tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "x" } })).await;
        says(&b.s, "phone", &tx, json!({ "do": "line", "dial": 1, "line": { "event": "rm -rf", "sdp": "x" } })).await;
        b.state("listening", true).await;
        assert!(next(&mut rx).await["since"].as_u64().is_some());
        assert_eq!(b.s.info().voice_call.unwrap()["device"], "phone");
        says(&b.s, "phone", &tx, json!({ "do": "mute", "muted": true })).await;
        assert_eq!(b.told().await, json!({ "op": "set_muted", "muted": true }), "the two refused lines never reached the engine");
        says(&b.s, "phone", &tx, json!({ "do": "hang_up" })).await;
        assert_eq!(b.told().await, json!({ "op": "hang_up", "call": 1 }));
        b.says("voice_call_state", json!({ "phase": "idle", "call": 1, "end": { "cause": "hung_up", "normal": true } })).await;
        let last = next(&mut rx).await;
        assert_eq!((last["phase"].as_str(), last["end"]["cause"].as_str()), (Some("idle"), Some("hung_up")));
        let feed: Vec<Value> = b.feed().into_iter().filter(|e| e["kind"] == "voice_call").collect();
        assert_eq!(feed.iter().map(|e| e["phase"].as_str().unwrap()).collect::<Vec<_>>(), ["started", "ended"]);
        assert!(b.s.info().voice_call.is_none() && b.s.status() == Status::Idle);
    }

    /// A chat that is talked with goes to no other engine: the message for the one the owner has chosen waits for the end of the call in the queue, and
    /// takes the chat there then — by the call's end itself, not by the clock (enginemove.rs). Nor does it go when its process is started for a call.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_that_is_talked_with_goes_to_no_other_engine() {
        let mut b = chat().await;
        b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "one" }] }));
        let (tx, mut rx) = b.begin("phone").await;
        // (one that has no sound ends by itself in `CONNECT_WAIT`, and the chat goes)
        b.state("listening", true).await;
        b.s.engines_with(|e| e.next = Some(crate::enginemove::Choice { agent: "codex".into(), at: 1, ..Default::default() }));
        assert_eq!((crate::enginemove::waits(&b.s), b.s.info().engine_next.unwrap()["waits"].as_str()), (Some("call"), Some("call")));
        let said = b.s.prompt_as(json!([{ "type": "text", "text": "go on" }]), Value::Null).await.unwrap();
        crate::enginemove::go(&b.s, true);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let on = |s: &Session| s.meta.lock().unwrap().agent.clone();
        assert_eq!((said["waits_for"].as_str(), on(&b.s).as_str(), b.s.queue_len(), b.exits()), (Some("engine"), "claude", 1, vec![]));
        says(&b.s, "phone", &tx, json!({ "do": "hang_up" })).await;
        while b.told().await["op"] != "hang_up" {}
        b.says("voice_call_state", json!({ "phase": "idle", "call": 1, "end": { "cause": "hung_up", "normal": true } })).await;
        b.until("the chat goes once the call is over", |s| on(s) == "codex" && s.queue_len() == 0).await;
        assert!(b.s.info().voice_call.is_none() && b.s.events_since(0, 10_000).iter().any(crate::enginemove::is_divider));
        while rx.try_recv().is_ok() {}

        // its process is changed for a call while the message waits: the call has the chat, not the move
        let b = chat().await;
        b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "one" }] }));
        b.s.queue_push_as(json!([{ "type": "text", "text": "go on" }]), Value::Null);
        b.s.engines_with(|e| e.next = Some(crate::enginemove::Choice { agent: "codex".into(), at: 1, ..Default::default() }));
        change_now(&b.s, true, || true).await.unwrap();
        assert_eq!((on(&b.s).as_str(), b.s.queue_len(), b.s.events_since(0, 10_000).iter().any(crate::enginemove::is_divider)), ("claude", 1, false));
    }

    /// The lines of a talk as the engine sends them: an `init`, the words, the empty result (`spoken_lines_are_no_turns…`).
    fn spoken(who: &str, words: &str) -> [Value; 3] {
        let origin = json!({ "kind": "voice-call", "saidAt": "2026-12-26T13:34:39.335Z" });
        [json!({ "type": "system", "subtype": "init", "session_id": "p1", "model": "claude-sonnet-5-6", "tools": [], "permissionMode": "default" }),
            json!({ "type": "user", "message": { "role": "user", "content": format!("[TALK FROM A VOICE CALL - NOT USER INPUT]\n{who} (voice): {words}") }, "parent_tool_use_id": null, "uuid": uuid::Uuid::new_v4().to_string(), "isReplay": true, "isSynthetic": true, "origin": origin }),
            json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 0, "result": "", "total_cost_usd": 0.0, "usage": { "input_tokens": 0, "output_tokens": 0 }, "origin": origin })]
    }
    impl Bench {
        async fn hears(&self, all: impl IntoIterator<Item = Value>) { for v in all { self.s.on_message(v).await; } }
        async fn hangs_up(&mut self, tx: &mpsc::UnboundedSender<Value>) {
            says(&self.s, "phone", tx, json!({ "do": "hang_up" })).await;
            while self.told().await["op"] != "hang_up" {}
            self.says("voice_call_state", json!({ "phase": "idle", "call": 1, "end": { "cause": "hung_up", "normal": true } })).await;
        }
        fn on(&self) -> String { self.s.meta.lock().unwrap().agent.clone() }
        async fn chooses(&self, agent: &str) -> Value { crate::enginemove::choose(&self.s, serde_json::from_value(json!({ "agent": agent, "account": "", "env": {}, "unset": [] })).unwrap()).await.unwrap() }
        async fn writes(&self, t: &str) { self.s.prompt_as(json!([{ "type": "text", "text": t }]), Value::Null).await.unwrap(); }
    }

    /// A talk in which nothing was asked of the agent has begun no turn: the message for another engine that waited for the end of the call goes with
    /// it, and does not wait half an hour for the end of a turn nobody has begun.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn after_a_talk_alone_the_chat_goes_to_the_engine_chosen() {
        let mut b = chat().await;
        b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "one" }] }));
        let (tx, _rx) = b.begin("phone").await;
        b.state("listening", true).await;
        b.hears(spoken("User", "Hello").into_iter().chain(spoken("Claude", "Hello!"))).await;
        assert_eq!(b.chooses("codex").await["engine_next"]["waits"], "call");
        b.writes("go on").await;
        b.hangs_up(&tx).await;
        b.until("the chat goes", |s| s.meta.lock().unwrap().agent == "codex").await;
    }

    /// While the process of a call is still there after it, a turn Claude Code begins by itself — for a task that has ended — is seen by the change of
    /// engine as in a usual process: it is not cut.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_begun_by_itself_after_a_call_is_not_cut_by_a_change_of_engine() {
        let mut b = chat().await;
        let (tx, _rx) = b.begin("phone").await;
        b.state("listening", true).await;
        let [init, ..] = spoken("User", "");
        let done = json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": "Assembling.", "total_cost_usd": 0.02, "usage": { "input_tokens": 6, "output_tokens": 12 } });
        b.hears([init.clone(), json!({ "type": "user", "message": { "role": "user", "content": "Run the build" }, "parent_tool_use_id": null, "uuid": "req-1", "isReplay": true, "spoken_line_uuids": ["u-User"] }),
            json!({ "type": "system", "subtype": "task_started", "task_id": "t1", "task_type": "local_bash", "description": "the build", "tool_use_id": "x1" }),
            json!({ "type": "assistant", "message": { "model": "claude-sonnet-5-6", "content": [{ "type": "text", "text": "Assembling." }] }, "parent_tool_use_id": null, "uuid": "a1" }), done.clone()]).await;
        b.hangs_up(&tx).await;
        b.chooses("codex").await;
        b.writes("go on").await;
        assert_eq!(crate::enginemove::waits(&b.s), Some("tasks"));
        b.hears([json!({ "type": "system", "subtype": "task_notification", "task_id": "t1", "status": "completed", "summary": "ready" }), init, json!({ "type": "system", "subtype": "status", "status": "requesting" })]).await;
        b.s.set_ended_at(1); // (the turn has gone on for longer than one may take to begin)
        crate::enginemove::go(&b.s, false);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!((b.on().as_str(), crate::enginemove::waits(&b.s)), ("claude", Some("turn")));
        b.hears([done]).await;
        b.until("the chat goes once that turn is over", |s| s.meta.lock().unwrap().agent == "codex").await;
    }

    /// A chat with nothing but a talk in it is no empty one: another engine is told what was said. Nor is one whose first call goes on: the call is not
    /// cut by the choice.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_with_a_talk_alone_is_no_empty_chat() {
        let b = chat().await;
        b.s.meta.lock().unwrap().permission_mode = Some("acceptEdits".into());
        for (who, t) in [("owner", "What do we write the export with?"), ("voice", "In batches of a thousand lines.")] { b.s.emit(json!({ "kind": "voice_talk", "who": who, "text": t })); }
        assert_eq!(b.chooses("antigravity").await["switched"], "message");
        b.writes("Do it.").await;
        let recap = |s: &Session| s.events_since(0, 10_000).into_iter().find(|e| e["subtype"] == "recap_sent");
        b.until("the engine is told", |s| recap(s).is_some()).await;
        let told = recap(&b.s).unwrap()["data"]["text"].as_str().unwrap().to_string();
        assert!(b.on() == "antigravity" && told.contains("Owner (aloud): What do we write the export with?") && told.contains("Agent (aloud): In batches"), "{told}");

        let mut b = chat().await;
        let _line = b.begin("phone").await;
        b.state("listening", true).await;
        assert_eq!(b.chooses("codex").await["engine_next"]["waits"], "call");
        assert_eq!((b.on().as_str(), b.s.info().voice_call.is_some(), b.exits()), ("claude", true, vec![]));
    }

    /// An engine that owes nothing of the chat to anybody is talked with; one that has begun its conversation anew is told of the chat with a written
    /// message first: what is asked aloud goes past us.
    #[tokio::test]
    async fn a_chat_is_talked_with_once_its_engine_knows_it() {
        let b = chat().await;
        b.s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "one" }] }));
        b.s.owe("lost", None, None);
        b.fit();
        let (tx, _rx) = mpsc::unbounded_channel();
        assert_eq!(begins(&b.s, "phone", &tx).await.unwrap_err().code, "recap");
        b.s.engines_with(|e| e.owed = None);
        assert!(begins(&b.s, "phone", &tx).await.is_ok());
    }

    /// The stream of a call as Claude Code 2.1.357 sent it: the lines of the talk are the talk's, what was asked aloud is the
    /// owner's message that began a turn, and the empty results of the lines end no turn and cost nothing.
    #[tokio::test]
    async fn spoken_lines_are_no_turns_and_a_spoken_request_is_the_owners_message() {
        let mut b = chat().await;
        let (_tx, mut rx) = b.begin("phone").await;
        b.state("listening", true).await;
        let line = |who: &str, words: &str| json!({ "type": "user", "message": { "role": "user", "content": format!("[TALK FROM A VOICE CALL - NOT USER INPUT]\n{who} (voice): {words}") }, "parent_tool_use_id": null, "uuid": format!("u-{who}"), "isReplay": true, "isSynthetic": true, "origin": { "kind": "voice-call", "saidAt": "2026-12-26T13:34:39.335Z" } });
        let empty = json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 0, "result": "", "total_cost_usd": 0.0, "usage": { "input_tokens": 0, "output_tokens": 0 }, "origin": { "kind": "voice-call", "saidAt": "2026-12-26T13:34:39.335Z" } });
        let init = json!({ "type": "system", "subtype": "init", "session_id": "p1", "model": "claude-sonnet-5-6", "tools": [], "permissionMode": "default" });
        let (ends, loud) = (b.s.turn_ends(), b.s.info().loud_ends);
        for v in [init.clone(), line("User", "How many files?"), empty.clone(), init.clone()] { b.s.on_message(v).await; }
        assert_eq!((b.s.turn_ends(), b.s.info().loud_ends, b.s.status()), (ends, loud, Status::Idle), "a line of the talk is no turn");
        b.s.on_message(json!({ "type": "user", "message": { "role": "user", "content": "How many files?" }, "parent_tool_use_id": null, "uuid": "req-1", "isReplay": true, "spoken_line_uuids": ["u-User"] })).await;
        assert_eq!(b.s.status(), Status::Working);
        b.s.on_message(json!({ "type": "assistant", "message": { "model": "claude-sonnet-5-6", "content": [{ "type": "text", "text": "Three files." }] }, "parent_tool_use_id": null, "uuid": "a1" })).await;
        b.s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": "Three files.", "total_cost_usd": 0.02, "usage": { "input_tokens": 6, "output_tokens": 12 } })).await;
        for v in [line("Claude", "Three files."), empty] { b.s.on_message(v).await; }
        assert_eq!((b.s.status(), b.s.turn_ends(), b.s.owed()), (Status::Idle, ends + 1, 0));
        let feed: Vec<(String, String)> = b.feed().iter().filter(|e| e["kind"] != "voice_call").map(|e| (e["kind"].as_str().unwrap().into(), e["text"].as_str().or(e.pointer("/content/0/text").and_then(|t| t.as_str())).or(e["title"].as_str()).unwrap_or("").into())).collect();
        let want: Vec<(String, String)> = [("init", ""), ("voice_talk", "How many files?"), ("title", "How many files?"), ("user", "How many files?"), ("assistant", "Three files."), ("result", "Three files."), ("voice_talk", "Three files.")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(feed, want);
        let said: Vec<Value> = b.feed().into_iter().filter(|e| e["kind"] == "voice_talk" || e["kind"] == "user").collect();
        assert_eq!((said[0]["who"].as_str(), said[1]["voice"].as_bool(), said[1]["uuid"].as_str(), said[2]["who"].as_str()), (Some("owner"), Some(true), Some("req-1"), Some("voice")));
        // the message names the lines it was said in, and a line told after it — the message: the feed shows one of the two
        assert_eq!((said[1]["spoken"].clone(), said[0]["uuid"].as_str(), said[0].get("request")), (json!(["u-User"]), Some("u-User"), None));
        let asked = |b: &Bench| b.s.call.lock().unwrap().on.as_ref().unwrap().asked;
        let mut late = line("User", "How many files?");
        late["origin"]["requestUuid"] = json!("req-1");
        b.s.on_message(late.clone()).await;
        assert_eq!((b.feed().last().unwrap()["request"].as_str(), asked(&b)), (Some("req-1"), 1), "it is counted already");
        // … one said in the middle of the agent's work: the message comes back unmarked, as a typed one does, and its line alone tells of it
        b.s.on_message(json!({ "type": "user", "message": { "role": "user", "content": "And the folders." }, "parent_tool_use_id": null, "uuid": "req-2", "isReplay": true })).await;
        for _ in 0..2 { late["origin"]["requestUuid"] = json!("req-2"); b.s.on_message(late.clone()).await; }
        assert_eq!((b.feed().iter().filter(|e| e["kind"] == "user").count(), asked(&b)), (1, 2));
        // … and the page has heard when the agent worked
        let mut heard = Vec::new();
        while let Ok(v) = rx.try_recv() { if v["ev"] == "agent" { heard.push(v["status"].as_str().unwrap().to_string()); } }
        assert_eq!(heard, ["working", "idle"]);
    }

    /// What he has heard he has read (heard.rs), by Claude's own voice: the reply it has announced behind the answer was played to its end — the page counts the
    /// replies of its connection alone —, and he has spoken since, or has hung up. Not one that was cut off, nor whatever it says behind an answer to what was typed.
    #[tokio::test]
    async fn he_has_heard_what_claude_has_said() {
        let mut b = chat().await;
        let (tx, _rx) = b.begin("phone").await;
        b.state("listening", true).await;
        let heard = |b: &Bench| b.s.info().heard.map(|h| (h["first"].as_u64().unwrap(), h["n"].as_u64().unwrap()));
        let ends = |t: &str| json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": t, "total_cost_usd": 0.02 });
        let asks = |id: &str| json!({ "type": "user", "message": { "role": "user", "content": format!("Errand {id}") }, "parent_tool_use_id": null, "uuid": id, "isReplay": true, "spoken_line_uuids": [format!("u-{id}")] });
        macro_rules! announced { () => { b.says("voice_call_sound", json!({ "call": 1, "dial": 1, "line": { "op": "reply", "mark": "announced" } })).await } }
        macro_rules! played { ($n:expr) => { says(&b.s, "phone", &tx, json!({ "do": "line", "dial": 1, "line": { "event": "played_out", "announced": $n } })).await } }
        macro_rules! speaks { () => { for st in ["hearing", "listening"] { b.state(st, true).await; } } }
        b.s.on_message(asks("r-1")).await;
        announced!();
        b.s.on_message(ends("Three files.")).await;
        played!(1);
        speaks!();
        assert_eq!((b.s.info().answers.n, heard(&b)), (1, None), "that it looks is not what it has found");
        announced!();
        played!(2);
        assert_eq!(heard(&b), None);
        speaks!();
        assert_eq!(heard(&b), Some((1, 1)));
        // typed
        b.s.prompt(json!("I am typing")).await.unwrap();
        b.s.on_message(ends("The answer.")).await;
        announced!();
        played!(3);
        speaks!();
        assert_eq!((b.s.info().answers.n, heard(&b)), (2, Some((1, 1))));
        // another connection comes before it is said: what is said over that one is something else
        b.s.on_message(asks("r-3")).await;
        b.s.on_message(ends("Two folders.")).await;
        b.says("voice_call_sound", json!({ "call": 1, "dial": 1, "line": { "op": "open", "muted": false } })).await;
        announced!();
        played!(1);
        speaks!();
        assert_eq!((b.s.info().answers.n, heard(&b)), (3, Some((1, 1))));
        // the reply is cut off
        b.s.on_message(asks("r-4")).await;
        b.s.on_message(ends("One link.")).await;
        announced!();
        speaks!();
        assert_eq!((b.s.info().answers.n, heard(&b)), (4, Some((1, 1))));
        announced!();
        played!(3);
        says(&b.s, "phone", &tx, json!({ "do": "hang_up" })).await;
        assert_eq!(heard(&b), Some((4, 4)));
    }

    /// What the owner types during a call comes back from the engine too: the journal has it already.
    #[tokio::test]
    async fn a_typed_message_is_not_written_twice() {
        let mut b = chat().await;
        let _line = b.begin("phone").await;
        let before = b.feed().len();
        b.s.on_message(json!({ "type": "user", "message": { "role": "user", "content": [{ "type": "text", "text": "I am typing" }] }, "parent_tool_use_id": null, "uuid": "t1", "isReplay": true })).await;
        assert_eq!((b.feed().len(), b.s.status()), (before, Status::Idle));
        // … and the results of tools are still taken: they are repeated by nobody
        b.s.on_message(json!({ "type": "user", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "x", "content": "ok" }] }, "parent_tool_use_id": null })).await;
        assert_eq!(b.feed().last().unwrap()["kind"], "tool_result");
    }

    /// The page goes away and comes back: the call is the same, what was said to it meanwhile waits. One that stays away is
    /// hung up; another device is told the chat is taken, and may take it over.
    #[tokio::test]
    async fn a_device_may_come_back_to_its_call() {
        let mut b = chat().await;
        b.fit();
        let (tx, mut rx) = mpsc::unbounded_channel();
        begins(&b.s, "phone", &tx).await.unwrap();
        b.told().await;
        b.state("listening", true).await;
        b.told().await;
        part(&b.s, "phone", &tx);
        b.state("speaking", true).await;
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        assert_eq!(join(&b.s, "phone", &tx2)["mine"], true);
        assert_eq!((next(&mut rx2).await["state"]["status"].clone(), next(&mut rx2).await["status"].clone()), (json!("speaking"), json!("speaking")));
        tokio::time::sleep(AWAY + Duration::from_millis(80)).await;
        assert!(b.s.call.lock().unwrap().on.is_some(), "it came back in time");
        while let Ok(v) = rx.try_recv() { assert_ne!(v["phase"], "idle"); }
        // another device
        let (tx3, mut rx3) = mpsc::unbounded_channel();
        assert_eq!((join(&b.s, "laptop", &tx3)["on"].clone(), next(&mut rx3).await["mine"].clone()), (json!(true), json!(false)));
        assert_eq!(begins(&b.s, "laptop", &tx3).await.unwrap_err().code, "elsewhere");
        // the line it went away from has not closed — the network changed under it: what still comes that way is of no call
        for v in [json!({ "do": "hang_up" }), json!({ "do": "mute", "muted": true })] { says(&b.s, "phone", &tx, v).await; }
        says(&b.s, "phone", &tx2, json!({ "do": "mute", "muted": false })).await;
        assert_eq!(b.told().await, json!({ "op": "set_muted", "muted": false }), "the old line said nothing to the engine");
        // … and away for good
        part(&b.s, "phone", &tx2);
        assert_eq!(b.told().await, json!({ "op": "hang_up", "call": 1 }));
    }

    /// An end the engine does not confirm is an end all the same — for the page, for the journal, not for the agent: what it works on goes
    /// on, and its process is changed for the usual one when it is at rest.
    #[tokio::test]
    async fn an_end_the_engine_does_not_confirm_ends_all_the_same() {
        let mut b = chat().await;
        let (_tx, mut rx) = b.begin("phone").await;
        b.state("listening", true).await;
        b.s.set_status(Status::Working);
        let starts = b.s.starts();
        hang_up(&b.s, 1).await;
        let end = loop { let v = next(&mut rx).await; if v["phase"] == "idle" { break v } };
        assert_eq!((end["end"]["cause"].as_str(), b.s.info().voice_call.is_none()), (Some("hung_up"), true));
        tokio::time::sleep(SETTLE_REST * 4).await;
        assert_eq!((b.s.starts(), b.s.status(), b.exits().len()), (starts, Status::Working, 0), "the agent's turn goes on");
        b.s.set_status(Status::Idle);
        b.until("the usual process", |s| s.starts() > starts).await;
        assert_eq!(b.exits(), [true], "the owner is not told of a process that ended for the call's sake");
    }

    /// A call that has no sound in time is over by itself: the page is told, no microphone waits for ever.
    #[tokio::test]
    async fn a_call_that_does_not_come_about_ends() {
        let mut b = chat().await;
        let (_tx, mut rx) = b.begin("phone").await;
        let end = loop { let v = next(&mut rx).await; if v["phase"] == "idle" { break v } };
        assert_eq!((end["end"]["cause"].as_str(), b.told().await["op"].as_str().map(str::to_string)), (Some("dial_failed"), Some("hang_up".into())));
        assert!(b.feed().iter().all(|e| e["kind"] != "voice_call"), "there was no talk");
    }

    /// Called off while the process was being changed for it: the chat does not stay with a process for calls.
    #[tokio::test]
    async fn a_call_called_off_at_once_leaves_the_usual_process() {
        let b = chat().await;
        b.s.set_stand_in(Some(("sleep 60", 250)));
        let starts = b.s.starts();
        let (tx, _rx) = mpsc::unbounded_channel();
        let going = { let (s, tx) = (b.s.clone(), tx.clone()); tokio::spawn(async move { begins(&s, "phone", &tx).await }) };
        tokio::time::sleep(Duration::from_millis(120)).await;
        says(&b.s, "phone", &tx, json!({ "do": "hang_up" })).await;
        assert!(going.await.unwrap().is_ok());
        b.until("the usual process", |s| s.starts() == starts + 2 && !s.call.lock().unwrap().fit).await;
        assert_eq!((b.s.info().voice_call.is_none(), b.exits().iter().all(|q| *q)), (true, true));
    }

    /// While the process is being changed the chat is not a stopped one: a message waits and goes to the new process, a talk asked for
    /// begins after it, a terminal being opened gets no process beside it.
    #[tokio::test]
    async fn nobody_sees_the_chat_between_two_processes() {
        let b = chat().await;
        b.s.set_stand_in(Some(("sleep 60", 250)));
        let starts = b.s.starts();
        let going = { let s = b.s.clone(); tokio::spawn(async move { change(&s, false, || true).await }) };
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(!b.s.alive(), "in between");
        b.s.prompt(json!("and one more")).await.unwrap();
        assert!(b.s.alive() && going.await.unwrap().unwrap());
        assert_eq!(b.s.starts(), starts + 1);
        let going = { let s = b.s.clone(); tokio::spawn(async move { change(&s, true, || true).await }) };
        tokio::time::sleep(Duration::from_millis(60)).await;
        let opening = terminal(&b.s).await;
        assert!(going.await.unwrap().unwrap() && b.s.alive(), "the change before it is over");
        assert!(!change(&b.s, false, || true).await.unwrap(), "and none begins while the terminal opens");
        drop(opening);
        assert!(change(&b.s, false, || true).await.unwrap());
        let (tx, _rx) = mpsc::unbounded_channel();
        assert_eq!(start(&b.s, "phone", tx, false, false, nowhere(), &(Arc::new(|| true) as TuiOpen)).await.unwrap_err().code, "terminal");
    }

    /// The engine begins a turn by itself — a task of the background has ended —, and the status says so only with its first whole message:
    /// the process is not changed under it, neither for a talk nor after one. A debt of an answer that never comes, and a turn without
    /// an end, are believed for a while only.
    #[tokio::test]
    async fn a_turn_the_engine_began_by_itself_is_not_cut() {
        let b = chat().await;
        let ev = |t: &str| json!({ "type": "stream_event", "event": { "type": t }, "parent_tool_use_id": null });
        let done = json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": "ok", "total_cost_usd": 0.01, "usage": {} });
        for begins_with in [ev("message_start"), json!({ "type": "system", "subtype": "status", "status": "requesting" })] {
            assert!(at_rest(&b.s));
            b.s.on_message(begins_with).await;
            assert_eq!((b.s.status(), at_rest(&b.s)), (Status::Idle, false));
            let (tx, _rx) = mpsc::unbounded_channel();
            b.s.set_heard_at(now_ms() + 60_000);
            assert_eq!(begins(&b.s, "phone", &tx).await.unwrap_err().code, "busy");
            b.s.on_message(done.clone()).await;
        }
        assert!(at_rest(&b.s));
        b.s.on_message(ev("message_start")).await;
        b.until("a turn silent for long is over", at_rest).await;
        b.s.on_message(done.clone()).await;
        // two things asked aloud at once, one turn for both
        for i in 0..2 { b.s.voice_request(json!([{ "type": "text", "text": format!("errand {i}") }]), None, Aloud::default(), true); }
        b.s.on_message(done).await;
        assert_eq!((b.s.owed(), b.s.status(), at_rest(&b.s)), (1, Status::Idle, false));
        b.until("the second is not waited for", at_rest).await;
    }

    /// The process that takes the place of another one knows what that one was told: the mode it was in, what the owner allowed for this
    /// session. A start of any other kind is a new session.
    #[tokio::test]
    async fn a_change_of_the_process_keeps_what_the_owner_allowed() {
        let b = chat().await;
        b.s.on_message(json!({ "type": "system", "subtype": "status", "status": null, "permissionMode": "acceptEdits" })).await;
        granted(&b.s, Some(&json!([
            { "type": "addRules", "behavior": "allow", "destination": "session", "rules": [{ "toolName": "Bash", "ruleContent": "npm test:*" }, { "toolName": "WebFetch" }] },
            { "type": "addRules", "behavior": "allow", "destination": "localSettings", "rules": [{ "toolName": "Bash", "ruleContent": "rm:*" }] },
            { "type": "addDirectories", "destination": "session", "directories": ["/srv/data"] },
        ])));
        let keep = Keep { mode: Some("acceptEdits".into()), rules: vec!["Bash(npm test:*)".into(), "WebFetch".into()], dirs: vec!["/srv/data".into()] };
        b.s.call.lock().unwrap().carry = true;
        assert_eq!(carried(&b.s), Some(keep.clone()));
        assert_eq!(keep.args(), ["--allowedTools", "Bash(npm test:*)", "WebFetch", "--add-dir", "/srv/data"]);
        assert!(change(&b.s, true, || true).await.unwrap() && b.s.call.lock().unwrap().carry, "a change carries it over (the stand-in does not take it)");
        b.s.call.lock().unwrap().carry = false;
        assert_eq!((carried(&b.s), b.s.call.lock().unwrap().keep.clone()), (None, Keep::default()));
    }

    /// The agent's process ends in the middle of a talk — the owner stopped the chat, the engine failed: the page hears it.
    #[tokio::test]
    async fn a_call_ends_with_the_agents_process() {
        let mut b = chat().await;
        let (_tx, mut rx) = b.begin("phone").await;
        b.state("listening", true).await;
        b.s.kill_now();
        let end = loop { let v = next(&mut rx).await; if v["phase"] == "idle" { break v } };
        assert_eq!(end["end"], json!({ "cause": "engine_gone", "normal": false }));
        let exit = b.s.events_since(0, 1000).into_iter().find(|e| e["kind"] == "exit").unwrap();
        assert!(exit.get("quiet").is_none());
    }

    /// Which chats can be talked with, and when: a subscription of Claude Code, the switch of the settings on, the agent at rest.
    #[tokio::test]
    async fn who_can_be_talked_with() {
        let b = chat().await;
        let why = |s: &Session, p: &Path| may(s, p).unwrap_err().code;
        assert!(may(&b.s, Path::new("/nowhere")).is_ok());
        let policy = b.dir.join("policy.json");
        std::fs::write(&policy, r#"{"env":{"DISABLE_AUTOUPDATER":"1","DISABLE_TELEMETRY":"1"}}"#).unwrap();
        assert_eq!(why(&b.s, &policy), "off");
        std::fs::write(&policy, r#"{"env":{"DISABLE_AUTOUPDATER":"1","DISABLE_ERROR_REPORTING":"1"}}"#).unwrap();
        assert!(may(&b.s, &policy).is_ok());
        b.s.meta.lock().unwrap().env.insert("ANTHROPIC_API_KEY".into(), "k".into());
        // (the account's own key stands over the list of what is taken off)
        b.s.meta.lock().unwrap().unset.retain(|k| k != "ANTHROPIC_API_KEY");
        assert_eq!(why(&b.s, &policy), "route");
        b.s.meta.lock().unwrap().env.remove("ANTHROPIC_API_KEY");
        // at work
        b.s.set_status(Status::Working);
        let (tx, _rx) = mpsc::unbounded_channel();
        let ask = |force: bool| { let (s, tx, policy) = (b.s.clone(), tx.clone(), policy.clone()); async move { start(&s, "phone", tx, force, false, &policy, &no_terminal()).await.unwrap_err().code } };
        assert_eq!(ask(true).await, "busy");
        b.s.set_status(Status::Idle);
        b.s.on_message(json!({ "type": "system", "subtype": "task_started", "task_id": "t1", "task_type": "local_bash", "is_backgrounded": true })).await;
        b.s.set_heard_at(0);
        assert_eq!(ask(false).await, "background");
        // a proxy of the owner's, wherever Claude Code would take it from: past the filter nothing goes
        let project = b.dir.join(".claude");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("settings.local.json"), r#"{"env":{"HTTPS_PROXY":"http://proxy.invalid:8080"}}"#).unwrap();
        assert_eq!(why(&b.s, &policy), "proxy");
        std::fs::remove_file(project.join("settings.local.json")).unwrap();
        b.s.meta.lock().unwrap().env.insert("ALL_PROXY".into(), "socks5://proxy.invalid".into());
        assert_eq!(why(&b.s, &policy), "proxy");
        b.s.meta.lock().unwrap().env.remove("ALL_PROXY");
        assert!(may(&b.s, &policy).is_ok());
        b.s.meta.lock().unwrap().agent = "pi".into();
        assert_eq!(why(&b.s, &policy), "engine");
    }

    /// The process of the chat changes for a call and back, quietly: the feed has no "process ended", the second start is a
    /// usual one, and a message that came meanwhile is not lost with the process.
    #[tokio::test]
    async fn the_process_changes_for_a_call_and_back() {
        let b = chat().await;
        let starts = b.s.starts();
        assert!(change(&b.s, true, || true).await.unwrap());
        assert_eq!(b.s.starts(), starts + 1);
        // (the stand-in is no engine: what `launch` does for a real start is tried below)
        assert!(b.s.call.lock().unwrap().fit);
        assert!(!change(&b.s, false, || false).await.unwrap(), "not while something still goes on");
        assert_eq!(b.s.starts(), starts + 1);
        settle(&b.s);
        for _ in 0..100 { if b.s.starts() > starts + 1 { break } tokio::time::sleep(Duration::from_millis(30)).await; }
        assert_eq!(b.s.starts(), starts + 2);
        assert!(b.s.events_since(0, 1000).iter().filter(|e| e["kind"] == "exit").all(|e| e["quiet"] == true));
        assert!(b.s.alive());
    }

    /// What the process of a call is given: the editor's name, the filter as its way out, the flags' two switches off; what its
    /// agent runs goes out by itself and is told of no telemetry again.
    #[tokio::test]
    async fn the_process_of_a_call_goes_out_through_the_filter() {
        let b = chat().await;
        assert!(launch(&b.s).await.unwrap().is_none(), "a usual start is as it was");
        assert_eq!(initialize(&b.s), json!({ "subtype": "initialize" }));
        b.s.call.lock().unwrap().want = true;
        let l = launch(&b.s).await.unwrap().unwrap();
        let env: std::collections::HashMap<_, _> = l.env.iter().cloned().collect();
        assert_eq!(env["CLAUDE_CODE_ENTRYPOINT"], "claude-vscode");
        assert!(env["HTTPS_PROXY"].starts_with("http://127.0.0.1:") && env["https_proxy"] == env["HTTPS_PROXY"]);
        assert!(std::fs::read_to_string(&env["NODE_EXTRA_CA_CERTS"]).unwrap().contains("BEGIN CERTIFICATE"));
        for k in FLAGS_OFF { assert!(l.unset.iter().any(|u| u == k) && !env.contains_key(k)); }
        assert_eq!((l.args[0].as_str(), l.args[2].as_str()), ("--mcp-config", "--replay-user-messages"));
        assert!(serde_json::from_str::<Value>(&l.args[1]).unwrap().pointer("/mcpServers/claude-vscode/type") == Some(&json!("sdk")));
        assert_eq!(initialize(&b.s)["sdkMcpServers"], json!(["claude-vscode"]));
        // the file runs in a shell as the engine runs it
        let own = b.dir.join("mine.sh");
        std::fs::write(&own, "export MINE=1 HTTPS_PROXY=http://elsewhere\n").unwrap();
        let text = env_file(Some(&own.to_string_lossy()), Some("/etc/own.pem"));
        let out = std::process::Command::new("sh").arg("-c").arg(format!("{text}\necho \"${{HTTPS_PROXY-none}} ${{CLAUDE_CODE_ENTRYPOINT-none}} $DISABLE_TELEMETRY $DO_NOT_TRACK $MINE $NODE_EXTRA_CA_CERTS\"")).env("HTTPS_PROXY", "http://127.0.0.1:1").env("CLAUDE_CODE_ENTRYPOINT", "claude-vscode").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "none none 1 1 1 /etc/own.pem");
        assert!(launch(&b.s).await.unwrap().is_none(), "the next start is a usual one");
        // the owner's own certificates are trusted beside the filter's
        std::fs::write(b.dir.join("own.pem"), "OWN\n").unwrap();
        b.s.meta.lock().unwrap().env.insert("NODE_EXTRA_CA_CERTS".into(), b.dir.join("own.pem").to_string_lossy().into_owned());
        b.s.call.lock().unwrap().want = true;
        let l = launch(&b.s).await.unwrap().unwrap();
        let ca = std::fs::read_to_string(&l.env.iter().find(|(k, _)| k == "NODE_EXTRA_CA_CERTS").unwrap().1).unwrap();
        assert!(ca.contains("BEGIN CERTIFICATE") && ca.ends_with("OWN\n"));
    }

    #[test]
    fn the_policy_that_keeps_the_flags_away() {
        assert!(closed_by(r#"{"env":{"DO_NOT_TRACK":"1"}}"#) && closed_by(r#"{"env":{"DISABLE_TELEMETRY":"1"}}"#));
        assert!(!closed_by(r#"{"env":{"DISABLE_ERROR_REPORTING":"1"}}"#) && !closed_by("{}") && !closed_by("not json"));
        assert_eq!(talk("[TALK FROM A VOICE CALL - NOT USER INPUT]\nClaude (voice): Done: the file is created."), Some(("voice", "Done: the file is created.")));
        assert_eq!(talk("User (voice): yes"), Some(("owner", "yes")));
        assert_eq!(talk("something else"), None);
    }
}
