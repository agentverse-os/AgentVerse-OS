//! Workspace bots (a bot in the app). A bot is a named, permanent Claude Code conversation that lives inside one
//! workspace: a name, a mandatory avatar, a personality (`SOUL.md`), what it knows of the owner (`OWNER.md`) and a memory
//! (`MEMORY.md`) in its home `~/.agentverse/bots/<slug>/`, and a common chat. The texts, their history, the diary and the
//! proposals are agentd's (botmem.rs): the service only relays the owner's reads and edits of them through the core
//! (`/projects/{ws}/bots/{id}/…`) and keeps the memory options of the record, which go into the settings file. The
//! service keeps the records (kv `bots`) and lays out in the workspace, through the core's file API, the home and the
//! settings agentd reads (`~/.cloudos/bots/<id>.json`); the chat session is created through the core with the tag `bot: {
//! id, kind: "chat" }`. What the bot may do inside its conversation — the dispatcher's bans, its tools, its workers and
//! their limits — is agentd's. Pictures uploaded for avatars live in the service data directory under their content hash.
//! The chat may run on any engine of the workspace whose catalog says it carries a bot, in the modes the catalog gives
//! it, on the gate, an account that carries the engine, or the pool (`fit_engine`). A bot has several conversations: next
//! to the common chat the owner opens others (`threads` of the record, `thread_open`, `thread_close`) — each the same
//! bot, with the same tools and memory —, and at most `max_threads` of them are in a turn at once; which conversations
//! are the bot's, and that limit, agentd reads from the settings file.
use crate::routines::HOME;
use crate::{App, ApiError};
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const KEY: &str = "bots";
pub const NAME_MAX: usize = 40;
const ROLE_MAX: usize = 40;
pub const SLUG_MAX: usize = 32;
/// `SOUL.md`, in characters (agentd holds the bot's texts to the same numbers: botmem.rs).
pub const TEXT_LIMIT: usize = 8000;
/// `OWNER.md` and `MEMORY.md`.
pub const OWNER_LIMIT: usize = 2000;
pub const MEMORY_LIMIT: usize = 6000;
/// What an edit of a text may be at most, in bytes, before agentd judges it (a file of the bot's home is at most 256 KiB).
const EDIT_MAX: usize = 256 * 1024;
/// The three texts of the bot's home by their names in the routes, with their files and limits.
pub const TEXTS: [(&str, &str, usize, crate::i18n::Text); 3] = [("soul", "SOUL.md", TEXT_LIMIT, text!("the personality (SOUL.md)")), ("owner", "OWNER.md", OWNER_LIMIT, text!("“Owner” (OWNER.md)")), ("memory", "MEMORY.md", MEMORY_LIMIT, text!("the memory (MEMORY.md)"))];
/// A model, an effort or an account id: one word.
const TOKEN_MAX: usize = 100;
pub const AVATAR_MAX: usize = 512 * 1024;
/// The body limit of the upload route: above the picture limit, so that a picture a little too big is told so in words
/// and not cut off by the body reader.
pub const AVATAR_BODY_MAX: usize = 2 * AVATAR_MAX;
const AVATARS_DIR: &str = "bot-avatars";
/// An uploaded picture no bot refers to is kept this long: it may belong to a bot being created right now.
const AVATAR_KEEP: Duration = Duration::from_secs(24 * 3600);
/// The drawn characters an avatar may be (`face:<name>:<color>…`, `face_avatar`), the sets of the app's gallery (agents/ui
/// bots.ts draws them): the tiles, the celestial bodies, the pixel sprites and the soft creatures, the sea creatures, the
/// signs and the block fellows, the animals ("Animals"; `avatar_beasts` of the health tells the app the service takes
/// them). A new set is appended: the order is the app's too.
pub const FACES: [&str; 74] = [
    "pilot", "owl", "cat", "eye", "visor", "bear", "fox", "ghost",
    "saturn", "giant", "moon", "pulsar", "galaxy", "comet", "hole", "rocket", "probe",
    "pxrobot", "pxowl", "pxghost", "pxcat", "pxalien", "pxpenguin", "pxknight", "pxbat", "pxbee",
    "star", "bean", "cloud", "flame", "drop", "sprout", "shroom", "jelly", "parcel",
    "seocto", "sewhale", "sedolphin", "secrab", "seturtle", "sehorse", "seshark", "sepuffer", "semanta",
    "sgspark", "sgstar", "sgorb", "sgellipsis", "sgwave", "sgloop", "sgcrystal", "sgterm", "sgpebble",
    "bkbunny", "bkfrog", "bkchick", "bkbear", "bkdino", "bkmush", "bkscreen", "bkcactus", "bkgnome",
    "btcat", "btdog", "btfox", "btbunny", "btbear", "btpanda", "btraccoon", "btkoala", "btlion", "btfrog", "btpenguin", "btowl",
];
/// The colours of a drawn avatar, five palettes of six (agents/ui bots.ts PALETTES): bright, pastel, neon, earthy,
/// monochrome.
pub const COLORS: [&str; 30] = [
    "blue", "green", "amber", "pink", "cyan", "violet",
    "rose", "peach", "lemon", "mint", "sky", "lilac",
    "fuchsia", "orange", "lime", "aqua", "electric", "ultra",
    "clay", "ochre", "olive", "pine", "slate", "plum",
    "snow", "silver", "stone", "steel", "graphite", "coal",
];
/// What may stand behind a drawn character and what it may wear (agents/ui faces/dress.ts); `none` — nothing. The service
/// takes any of them with any character: the app offers each only where it fits and leaves out what does not when it draws.
pub const BACKDROPS: [&str; 3] = ["none", "circle", "tile"];
pub const ACCESSORIES: [&str; 9] = ["none", "glasses", "shades", "headphones", "cap", "tophat", "crown", "bow", "halo"];
/// Fields the owner may change after creation. Not the workspace (moving a bot is a clone, later) and not the slug (the
/// home directory is named by it).
const CHANGEABLE: [&str; 23] = ["name", "avatar", "voice", "role", "place", "agent", "model", "effort", "account", "mode", "max_workers", "max_threads", "budget_task_usd", "budget_day_usd", "worker_model", "worker_effort", "worker_mode", "worker_engines", "worker_any", "memory", "access", "idle_stop_secs", "budget_thread_usd"];
/// The engines a bot's workers may run on (agentd engines.rs `ENGINES`, and `WORKER_MODES` of its bots.rs): what
/// `worker_engines` may name. DeepSeek Harness too — its workers, not a bot's own chat (`engine_bot` null there).
pub const WORKER_ENGINES: [&str; 6] = ["claude", "codex", "pi", "omp", "antigravity", "dsh"];
/// `WORKER_ENGINES` in the words of a refusal.
const WORKER_ENGINES_SAID: crate::i18n::Text = text!("claude, codex, pi, omp, antigravity or dsh");
pub(crate) const STOPPED: crate::i18n::Text = text!("the workspace is stopped — start it");
const NO_AVATAR: crate::i18n::Text = text!("a bot must have an avatar");
/// Calls to the core's file API: small files, a short wait.
const FS_TIMEOUT: Duration = Duration::from_secs(20);

fn d_agent() -> String { "claude".into() }
/// The mode of a record that names none: an old record keeps the dispatcher it was created with.
fn d_mode() -> String { "dispatcher".into() }
/// The mode a NEW bot gets when its request names none: with hands; the dispatcher stays a switch where the engine
/// has it.
const NEW_MODE: &str = "full";
/// The budgets a NEW bot gets when its request names none, $ — of one worker's task, of a conversation, of the day: no limit
/// (before — 1 $, 2 $ and 5 $). Each stays a number of the owner's in the bot's settings. A RECORD that names none reads as
/// before — `d_task`, `d_day`, and no limit of a conversation —: what is saved must not widen.
const NEW_BUDGET: f64 = 0.0;
/// The fields of the three budgets (`NEW_BUDGET`).
const BUDGETS: [&str; 3] = ["budget_task_usd", "budget_thread_usd", "budget_day_usd"];
/// The refusal of a `worker_any` that is not a yes or a no.
const ANY_NOT_BOOL: crate::i18n::Text = text!("“Any installed engine” must be yes or no (true or false)");
/// The access of a NEW bot whose request does not name `write`: it may write to the other conversations of its workspace;
/// the switch stays the owner's. `Access::default()` stays without writing: it is also what a record without `access` reads
/// as, and that must not widen.
fn new_access() -> Value { json!({ "conversations": "all", "selected": [], "write": true }) }
/// `account` of a bot whose chat goes through the project's gate with no account at all (the session body's `account: ""`).
/// An empty `account` is the pool: the core's own choice, as for an ordinary conversation — the project's default account
/// (or the engine's own subscription), a blocked one swapped for a free one of the pool, moved within the pool at a limit.
/// The core names its accounts `<provider>-<hex>`, so this word is never one of them.
pub const GATE: &str = "gate";
fn d_workers() -> u32 { 2 }
/// "At a time" of a record that names none (two by default).
fn d_threads() -> u32 { 2 }
fn d_kind() -> String { "chat".into() }
/// At most this many conversations of a bot may be in a turn at once, whatever the owner asks for (agentd holds the
/// number of the settings file to the same: bots.rs `MAX_THREADS_MAX`): each is an engine's process at work.
pub const MAX_THREADS_MAX: u32 = 8;
/// At most this many conversations may be open next to the common chat. A conversation that has had a message keeps its
/// engine's process until the workspace stops (stopping the ones at rest comes with their queues on the disk), so the
/// number is held low; a closed one stays in the workspace as an ordinary conversation.
pub const THREADS_MAX: usize = 8;
/// The owner's name of a conversation, in characters (agentd titles a worker's task within the same).
pub const THREAD_TITLE_MAX: usize = 80;
/// The window of rest of a bot's conversation is at most a day (agentd bots.rs `IDLE_STOP_MAX` holds the file to the same).
pub const IDLE_STOP_MAX: i64 = 86_400;
fn d_task() -> f64 { 1.0 }
fn d_day() -> f64 { 5.0 }
fn d_worker_mode() -> String { "auto".into() }
/// A text field the app may send as `null` ("not set"): the same as empty.
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> { Ok(Option::<String>::deserialize(d)?.unwrap_or_default()) }
fn now() -> i64 { chrono::Utc::now().timestamp() }
fn bad(msg: impl Into<crate::i18n::Said>) -> ApiError { ApiError(StatusCode::BAD_REQUEST, msg.into()) }
fn not_found() -> ApiError { ApiError(StatusCode::NOT_FOUND, said!("bot not found").into()) }

/// A bot's record that breaks a rule of one of its fields (`check`, `fit_engine`, `fit_workers`): the owner's sentence, and
/// the field it is about — the record's name of it (`worker_engines`, `budget_thread_usd`, `memory.flush_pct`, …).
#[derive(Debug, Clone, PartialEq)]
pub struct Unfit { pub field: &'static str, pub text: crate::i18n::Said }
impl Unfit { fn of(field: &'static str, text: impl Into<crate::i18n::Said>) -> Self { Self { field, text: text.into() } } }
impl std::ops::Deref for Unfit { type Target = str; fn deref(&self) -> &str { self.text.now() } }
impl PartialEq<&str> for Unfit { fn eq(&self, other: &&str) -> bool { self.text.now() == *other } }
impl PartialEq<String> for Unfit { fn eq(&self, other: &String) -> bool { self.text.now() == other } }
impl PartialEq<crate::i18n::Text> for Unfit { fn eq(&self, other: &crate::i18n::Text) -> bool { self.text == *other } }
impl From<Unfit> for String { fn from(u: Unfit) -> Self { u.text.into() } }

/// A refusal of the routes of a bot's record (`create`, `update`): an `ApiError`, and for a refusal of one field of the
/// record that field's name — the body is `{error, field}`, and the form puts the words at the field by it instead of by
/// its words. Every other refusal of the routes is as it was, `{error}`.
#[derive(Debug)]
pub struct Refusal(pub ApiError, pub Option<&'static str>);
impl From<ApiError> for Refusal { fn from(e: ApiError) -> Self { Self(e, None) } }
impl From<Unfit> for Refusal { fn from(u: Unfit) -> Self { Self(bad(u.text), Some(u.field)) } }
impl From<Refusal> for ApiError { fn from(r: Refusal) -> Self { r.0 } }
impl axum::response::IntoResponse for Refusal {
    fn into_response(self) -> axum::response::Response {
        let Refusal(ApiError(code, error), field) = self;
        let mut body = crate::i18n::body(&error);
        if let Some(f) = field { body["field"] = json!(f); }
        (code, Json(body)).into_response()
    }
}
fn new_id() -> String { uuid::Uuid::new_v4().simple().to_string()[..12].to_string() }

/// The memory options of a bot: one switch each, on the bot's panel and in its settings. Agentd reads them from the
/// settings file; an old record has none and gets these defaults.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct MemoryOptions {
    /// keep the diary, for `diary_days` days
    pub diary: bool,
    pub diary_days: u32,
    /// sort the diary into the memory in the sleep: `night` | `idle`, with `sleep_model` (empty — the cheap one of the
    /// gate), applied at once (`auto`) or shown first (`ask`)
    pub sleep: bool,
    pub sleep_when: String,
    /// the night's sleep comes once a day after this hour of the owner's day (0–23)
    pub sleep_hour: u32,
    /// a sleep in a pause, when the memory is this full (%) (50–95)
    pub sleep_idle_pct: u32,
    pub sleep_model: String,
    pub sleep_apply: String,
    /// write about the owner only with the owner's consent: the bot's line waits as a proposal
    pub owner_approval: bool,
    /// the bot may propose lines for the personality
    pub propose_soul: bool,
    /// the bot may compress the memory itself in the conversation when it is full
    pub compress_in_chat: bool,
    /// tell of the sleep and of a compression in the chat; in the notification channel
    pub notify_chat: bool,
    pub notify_channel: bool,
    /// `owner` — the language the owner writes in | `en`
    pub language: String,
    /// write what matters before the engine compacts the chat: once the context is `flush_pct` full (50–90, a step of
    /// 5)
    pub flush: bool,
    pub flush_pct: u32,
    /// hold or refuse a write of the bot or the sleep that reads like an instruction or a command
    pub screen: bool,
}
impl Default for MemoryOptions {
    fn default() -> Self {
        Self { diary: true, diary_days: 90, sleep: true, sleep_when: "night".into(), sleep_hour: 3, sleep_idle_pct: 70, sleep_model: String::new(), sleep_apply: "auto".into(), owner_approval: false, propose_soul: true, compress_in_chat: true, notify_chat: true, notify_channel: false, language: "owner".into(),
            flush: true, flush_pct: 75, screen: true }
    }
}
const MEMORY_KEYS: [&str; 17] = ["diary", "diary_days", "sleep", "sleep_when", "sleep_hour", "sleep_idle_pct", "sleep_model", "sleep_apply", "owner_approval", "propose_soul", "compress_in_chat", "notify_chat", "notify_channel", "language", "flush", "flush_pct", "screen"];

/// Which conversations of its workspace the bot sees and whether it may write to them: `all` — every one, `selected` —
/// only the ticked ones (a white list: a new conversation stays hidden until the owner ticks it); `write` — it may write
/// to and stop those it did not start. Its own workers and former chats it sees whatever this says. agentd reads it from
/// the settings file at every call; an old record has none and gets these defaults.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Access {
    pub conversations: String,
    pub selected: Vec<String>,
    pub write: bool,
}
impl Default for Access {
    fn default() -> Self { Self { conversations: "all".into(), selected: Vec::new(), write: false } }
}
const ACCESS_KEYS: [&str; 3] = ["conversations", "selected", "write"];

/// The owner's switches of the bot's requests to the host (botrequests.rs): one a kind of request — `notify`, "notify the owner",
/// on by default. The settings file carries them as `requests` (`settings_body`): agentd gives the bot the tool of a kind only
/// where it is on there, and the host refuses a request of a kind that is off (`off`), whatever wrote it. A record of before has
/// none: the defaults. `jobs` — "set jobs for itself" (botjobs.rs), on by default too: off, the bot has no tool to set or change a
/// job, a request to is refused `off`, and the jobs the bot set run not; to cancel one of its own the bot may always. `threads` —
/// "open chats" (botthreads.rs), on by default too: off, the bot has no tool to open a conversation, and a request to is refused
/// `off`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct RequestsAllowed { pub notify: bool, pub jobs: bool, pub threads: bool }
impl Default for RequestsAllowed { fn default() -> Self { Self { notify: true, jobs: true, threads: true } } }
impl RequestsAllowed { pub fn kind(&self, kind: &str) -> bool { match kind { "notify" => self.notify, crate::botjobs::SET => self.jobs, crate::botjobs::CANCEL => true, crate::botthreads::OPEN => self.threads, _ => false } } }
/// The owner's switches of `RequestsAllowed`, by name.
pub const SWITCHES: [&str; 3] = ["notify", "jobs", "threads"];
/// At most this many ticked conversations (agentd takes no more either).
pub const SELECTED_MAX: usize = 500;

/// The shape of a conversation's id as agentd makes them: a uuid, lowercase hex, `8-4-4-4-12`.
pub fn valid_conversation(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { matches!(b, b'0'..=b'9' | b'a'..=b'f') })
}

/// A conversation the owner opened next to the bot's common chat: the session of the workspace it is, what it is for — `chat`, a talk
/// with the owner, is the one kind there is; a task, a channel's thread and a scheduled run are to come — and when it was opened. Its
/// title is the session's own: the workspace has it, and the owner renames it there; `title` is the one it was given when it was
/// opened, which the records of the host's inbox name it by while its workspace stands (botinbox.rs `chat_title`) — none in a record
/// of before. One the bot opened by its request (botthreads.rs) says so (`by`: `bot`; none — the owner), the conversation it was
/// opened from, the item the bot asked to move into it, the request it was opened by (`request`: `<epoch>:<number>:<asked at>`, the
/// ledger's key — a restart in the middle of the opening finds it by it), and its first turn: `first` — `pending` (on its way in the
/// host's inbox), `queued` (in the queue of the conversation), `delivered` (its engine has it), `waiting` (held — when it is tried
/// again is the service's memory: botthreads.rs `Opening`), `expired` (held for 7 days), `failed` (it may have reached the bot, or the
/// owner took it out of the queue); `first_why` — the word of why it waits, expired or failed. A record of before, and one the owner
/// opened, has none of them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Thread {
    pub session: String,
    #[serde(default = "d_kind")] pub kind: String,
    #[serde(default)] pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub item: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub first: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub first_why: Option<String>,
    /// the room this chat is the bot's in (`kind` `room`): hidden from the owner's lists, none of the places of his chats
    #[serde(default, skip_serializing_if = "Option::is_none")] pub room: Option<String>,
    /// the workflow this chat is the bot's for (`kind` `flow`: flowbot.rs): the owner sees it among the bot's chats, and it takes none of the places of those he opens
    #[serde(default, skip_serializing_if = "Option::is_none")] pub flow: Option<String>,
}
impl Thread {
    pub fn is_room(&self) -> bool { self.kind == "room" }
    /// One of those the owner, or the bot, has opened: they are counted.
    pub fn is_opened(&self) -> bool { !matches!(self.kind.as_str(), "room" | "flow") }
    /// A conversation the owner opens: none of the fields of one the bot opened.
    pub fn owners(session: String, title: Option<String>) -> Self { Self { session, kind: d_kind(), created_at: now(), title, by: None, from: None, item: None, request: None, first: None, first_why: None, room: None, flow: None } }
    /// Whether the bot opened it (botthreads.rs).
    pub fn bots(&self) -> bool { self.by.as_deref() == Some("bot") }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Bot {
    #[serde(default)] pub id: String,
    #[serde(default, deserialize_with = "text")] pub workspace: String,
    #[serde(default, deserialize_with = "text")] pub name: String,
    #[serde(default)] pub slug: String,
    /// a drawn character (`face_avatar`: `face:<face>:<color>[:<backdrop>[:<accessory>]]`) or `image:<hash>` of an uploaded picture
    #[serde(default, deserialize_with = "text")] pub avatar: String,
    /// The voice he speaks with in a conversation by voice (talk.rs `VOICES`); empty — whichever the model has of its own
    #[serde(default, deserialize_with = "text", skip_serializing_if = "String::is_empty")] pub voice: String,
    /// A free label; the app keeps the ready roles and their texts
    #[serde(default, deserialize_with = "text")] pub role: String,
    /// The template the bot was made from: its id in the app's own list, kept for the owner to see. Nothing is taken from the
    /// template afterwards — the bot is a copy of it made once. Given at the creation alone
    #[serde(default, deserialize_with = "text", skip_serializing_if = "String::is_empty")] pub template: String,
    /// A subdirectory of the workspace home the chat works in (empty — the home itself)
    #[serde(default, deserialize_with = "text")] pub place: String,
    #[serde(default = "d_agent", deserialize_with = "text")] pub agent: String,
    #[serde(default, deserialize_with = "text")] pub model: String,
    #[serde(default, deserialize_with = "text")] pub effort: String,
    #[serde(default, deserialize_with = "text")] pub account: String,
    /// dispatcher — reads the project and hands the work to workers; full — an ordinary session's rights
    #[serde(default = "d_mode", deserialize_with = "text")] pub mode: String,
    #[serde(default = "d_workers")] pub max_workers: u32,
    /// 0 — no limit. A record that names none reads as `d_task` and `d_day`; a new bot that names none gets `NEW_BUDGET`
    #[serde(default = "d_task")] pub budget_task_usd: f64,
    #[serde(default = "d_day")] pub budget_day_usd: f64,
    #[serde(default, deserialize_with = "text")] pub worker_model: String,
    #[serde(default, deserialize_with = "text")] pub worker_effort: String,
    /// ask | auto — the owner's "ask" | "on their own" for the workers: what it is on each engine is agentd's
    /// table (bots.rs `WORKER_MODES`; the catalog's `worker` of each engine says it)
    #[serde(default = "d_worker_mode", deserialize_with = "text")] pub worker_mode: String,
    /// The engines the bot gives work to (agentd bots.rs `worker_engines`): ids of `WORKER_ENGINES`, each once, the first
    /// one a worker gets when the bot names none. None — a record of before: the settings file names none, and agentd
    /// starts the workers on Claude Code as it did; a new bot that names none is given its chat's engine
    #[serde(default, skip_serializing_if = "Option::is_none")] pub worker_engines: Option<Vec<String>>,
    /// A worker on any engine installed in the workspace, as a conversation the owner opens through "+": `worker_engines` is
    /// then only the owner's order — its first id is the engine a worker gets when the bot names none —, and the list the
    /// settings file carries is the workspace's catalog as the service knows it (`workers_for_file`). False — the engines of
    /// `worker_engines` alone, as before; a record of before has none and stays so: nothing is widened for a saved record. A
    /// new bot that names neither is given it (`create`)
    #[serde(default)] pub worker_any: bool,
    #[serde(default)] pub chat_session: Option<String>,
    /// The conversations open next to the common chat (`chat_session`), in the order they were opened; a record from
    /// before them has none
    #[serde(default)] pub threads: Vec<Thread>,
    /// "At a time": how many of the bot's conversations — the common chat and `threads` — may be in a turn at once
    #[serde(default = "d_threads")] pub max_threads: u32,
    /// How many conversations have ever been opened next to the chat: the next one's number in the title it gets when
    /// the owner gives it none
    #[serde(default)] pub threads_seq: u32,
    /// The window of rest (s) after which agentd stops the process of a conversation of the bot at rest (agentd bots.rs
    /// `rest`): 0 — never, 1…86400 — the window. None — not set: agentd's own (30 minutes), and the settings file names
    /// none. Not on the screen: a switch for when an engine is found not to bring a conversation back whole
    #[serde(default, skip_serializing_if = "Option::is_none")] pub idle_stop_secs: Option<i64>,
    /// What a conversation of the bot may spend without the owner's word, $ (agentd botwaits.rs): its turns since the
    /// owner's last message to it; reached, the bot's events in its queue wait for the owner. 0 — no limit. None — a record
    /// of before: no limit, and the settings file names none; a new bot that names none is given `NEW_BUDGET` (no limit, said)
    #[serde(default, skip_serializing_if = "Option::is_none")] pub budget_thread_usd: Option<f64>,
    /// The owner's pause (botpause.rs): the bot starts no turn by itself; `paused_at` — when (ms), `paused_by`
    /// — `owner` ("Pause") | `stop_all` ("Stop everything"). Set by its routes alone, not by the form; a record of before has
    /// none — not paused
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub paused_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub paused_by: Option<String>,
    #[serde(default)] pub memory: MemoryOptions,
    #[serde(default)] pub access: Access,
    /// The owner's switches of the bot's requests to the host (`RequestsAllowed`); a record of before has none — the defaults
    #[serde(default)] pub requests_allowed: RequestsAllowed,
    #[serde(default)] pub home: String,
    #[serde(default)] pub created_at: i64,
    #[serde(default)] pub updated_at: i64,
}

/// What keeps two requests at once from undoing each other.
#[derive(Default)]
pub struct Locks {
    /// One read-modify-write of the list at a time. Held across no await: the store is synchronous, and a slow core
    /// must not hold up every other bot.
    list: std::sync::Mutex<()>,
    /// One request at a time per bot for what goes on in its workspace: two opens of the chat at once must not start two
    /// conversations, and a settings body read earlier must not be written over a newer one.
    per_bot: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// A look at the stale settings files is under way (`on_running`): the next one waits for it to end.
    refreshing: std::sync::atomic::AtomicBool,
    /// The workspaces that look writes settings files in: the host's inbox holds what goes to their bots until it is over
    /// (`settings_behind`) — the bots of the others go.
    pub(crate) refreshing_in: std::sync::Mutex<HashSet<String>>,
    /// The list of stale settings files the store refused to keep (`stale_store`): kept here until it is stored.
    stale_unsaved: std::sync::Mutex<Option<Vec<Stale>>>,
    /// The copies of the bots' items (botitems.rs): which reads are under way, what the workspaces' frames said last.
    pub items: crate::botitems::Copies,
    /// The rooms (roomrun.rs).
    pub rooms: crate::roomrun::Rooms,
    /// The host's inbox (botinbox.rs): what the workspaces' frames said last of it, the pump's wake.
    pub inbox: crate::botinbox::Inbox,
    /// The host's wakes of the stopped workspaces (botwake.rs): what the looks saw, the limits, the pass's wake.
    pub wake: crate::botwake::Wake,
    /// The core's verdicts on the spending of the workspaces (botspend.rs): what each bot's settings file carries of them, the
    /// looks.
    pub spend: crate::botspend::Spend,
    /// The bots' new sign-ins for their open conversations (botaccount.rs): one drive of a bot's switches at a time — apart from
    /// `per_bot`, which no switch holds.
    pub switching: crate::botaccount::Switching,
    /// What the service saw of the adapter of each workspace (botadapter.rs): its levels, as read last.
    pub adapters: crate::botadapter::Adapters,
    /// Where the bots' workers stand as the apps were told it last, and the reads of it (botprogress.rs).
    pub progress: crate::botprogress::Following,
    /// The reads of the bots' requests to the host, and the actions under way (botrequests.rs).
    pub requests: crate::botrequests::Requests,
    /// The jobs of the bots: the launches under way, the copies behind (botjobs.rs).
    pub jobs: crate::botjobs::Jobs,
    /// The first turns of the conversations the bots opened that are being offered (botthreads.rs).
    pub threads: crate::botthreads::Opening,
    /// The engines' catalog of each workspace as the service read it last (`catalog`) — one that can say where a worker runs
    /// (`says_workers`) —, for the settings files of the bots on any installed engine: every write but the background one lays a
    /// file from it, whatever its age (`kept_catalog`), and never asks the workspace for its catalog — a pause, the core's stop of
    /// the spending, an edit write at once; keeping it current is the background's (`expand`).
    catalogs: std::sync::Mutex<HashMap<String, KnownCatalog>>,
    /// The engines of the workers each bot's settings file carries as this service wrote it last (bot id → list; none — a file
    /// with no list): what a `worker_any` bot's file is laid with when no catalog can say (`workers_for_file`) — the ticked list
    /// of a bot whose switch has just been turned on among them —, and the rewrite of a workspace's files (`expand`) writes only
    /// a file whose list would change.
    pub(crate) workers_written: std::sync::Mutex<HashMap<String, Vec<String>>>,
    /// The running workspaces whose `worker_any` files have been laid from a catalog read since they were last seen running
    /// (`on_running`): one that is not here is looked at at the next look — its catalog may have changed while it was stopped,
    /// could not be read, or a file was laid from a catalog that is not current (`kept_catalog`).
    expanded: std::sync::Mutex<HashSet<String>>,
    /// One rewrite of the `worker_any` files of a workspace at a time (`expand`): the later one reads the later catalog and
    /// writes after the earlier one.
    expanding: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The workspaces with a rewrite waiting for the one under way (`expand_in`): at most one waits — a stamp of the catalog that
    /// flaps does not queue a read of the catalog per change; the one that waits reads it after them all.
    expand_waiting: std::sync::Mutex<HashSet<String>>,
}
impl Locks {
    pub(crate) fn of(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> { self.per_bot.lock().unwrap_or_else(|p| p.into_inner()).entry(id.to_string()).or_default().clone() }
    fn forget(&self, id: &str) { self.per_bot.lock().unwrap_or_else(|p| p.into_inner()).remove(id); }
}

/// A workspace's engines' catalog as read (`Locks::catalogs`): its list, the hub's `engines_v` of the workspace when it was
/// asked for, and when.
struct KnownCatalog { v: Option<u64>, at: std::time::Instant, list: Vec<Value> }
/// A catalog read is current this long at most, under the same `engines_v` (agentd keeps its own as long: main.rs
/// `engines_list`) — an engine installed by hand, past the "+" menu, moves no `engines_v`. A file laid from an older one is
/// laid all the same, and has the next look read the catalog again (`kept_catalog`).
const CATALOG_KEEP: Duration = Duration::from_secs(300);

// ---------- rules ----------

pub fn valid_id(s: &str) -> bool { s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
/// The name of the home directory: `[a-z0-9-]{1,32}` (agentd checks the same before it uses one).
pub fn valid_slug(s: &str) -> bool { (1..=SLUG_MAX).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') }
/// The name of a stored picture: lowercase hex.
pub fn valid_hash(s: &str) -> bool { (16..=64).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
/// A project name as the core makes them; it goes into the core's URL paths, so nothing else ever passes.
pub fn valid_workspace(s: &str) -> bool { (1..=48).contains(&s.len()) && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') }

/// Latin for a letter of a name. Russian and Ukrainian letters (the shared ones read the Russian way: a name may be in
/// either), and the marked Latin letters of Spanish, German and French names.
fn translit(c: char) -> Option<&'static str> {
    Some(match c {
        'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' | 'ё' => "e", 'ж' => "zh", 'з' => "z", 'и' => "i", 'й' => "y",
        'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r", 'с' => "s", 'т' => "t", 'у' => "u", 'ф' => "f",
        'х' => "kh", 'ц' => "ts", 'ч' => "ch", 'ш' => "sh", 'щ' => "shch", 'ъ' | 'ь' => "", 'ы' => "y", 'э' => "e", 'ю' => "yu", 'я' => "ya",
        'ґ' => "g", 'є' => "ye", 'і' => "i", 'ї' => "yi",
        // an apostrophe inside a word (Ukrainian "Mar'yana", "O'Neil") does not split it
        '\'' | '’' | 'ʼ' => "",
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => "a", 'é' | 'è' | 'ê' | 'ë' => "e", 'í' | 'ì' | 'î' | 'ï' => "i", 'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => "o",
        'ú' | 'ù' | 'û' | 'ü' => "u", 'ñ' => "n", 'ç' => "c", 'ý' | 'ÿ' => "y", 'ß' => "ss",
        _ => return None,
    })
}

/// A name in Latin for a directory: lowercase letters and digits, anything else one hyphen between words, at most
/// SLUG_MAX characters. Empty when nothing of the name can be written so.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() { out.push(c) }
        else if let Some(t) = translit(c) { out.push_str(t) }
        else if !out.is_empty() && !out.ends_with('-') { out.push('-') }
    }
    let mut s: String = out.chars().take(SLUG_MAX).collect();
    while s.ends_with('-') { s.pop(); }
    s
}

/// The slug of a new bot: from its name, `bot-<first 6 of id>` when the name gives nothing, `-2`, `-3`… after it when
/// another bot of the workspace holds it.
pub fn unique_slug(name: &str, id: &str, taken: &HashSet<&str>) -> String {
    let base = match slugify(name) { s if s.is_empty() => format!("bot-{}", &id[..id.len().min(6)]), s => s };
    if !taken.contains(base.as_str()) { return base }
    (2u32..).map(|n| {
        let tail = format!("-{n}");
        let head: String = base.chars().take(SLUG_MAX - tail.len()).collect();
        format!("{}{tail}", head.trim_end_matches('-'))
    }).find(|s| !taken.contains(s.as_str())).expect("a free number")
}

/// A drawn avatar in its one spelling, or None when it is not one of the lists:
/// `face:<face>:<color>[:<backdrop>[:<accessory>]]`, a skipped place `none`, the trailing `none`s left out — so a bare
/// character stays `face:<face>:<color>`, as every record before the backdrops and the accessories.
pub fn face_avatar(a: &str) -> Option<String> {
    let parts: Vec<&str> = a.strip_prefix("face:")?.split(':').collect();
    let listed = |i: usize, list: &[&str]| parts.get(i).is_none_or(|p| list.contains(p));
    if !(2..=4).contains(&parts.len()) || !FACES.contains(&parts[0]) || !COLORS.contains(&parts[1]) || !listed(2, &BACKDROPS) || !listed(3, &ACCESSORIES) { return None }
    let keep = parts.iter().rposition(|p| *p != "none").map_or(2, |i| (i + 1).max(2));
    Some(format!("face:{}", parts[..keep].join(":")))
}

/// A built-in face (`face_avatar`) or an uploaded picture that is there (`image:<hash>`).
pub fn avatar_ok(a: &str, pictures: &std::path::Path) -> bool {
    if a.starts_with("face:") { return face_avatar(a).is_some() }
    if let Some(h) = a.strip_prefix("image:") { return valid_hash(h) && pictures.join(h).is_file() }
    false
}

fn plain(s: &str) -> bool { !s.chars().any(char::is_control) }
fn token(what: &str, v: &str) -> Result<String, String> {
    let t = v.trim();
    if t.chars().count() > TOKEN_MAX || t.chars().any(|c| c.is_control() || c.is_whitespace()) { return Err(said!("{what} must be one word without spaces, up to {TOKEN_MAX} characters").into()) }
    // it goes onto a command line: a word the CLI would read as a flag is no name
    if t.starts_with('-') { return Err(said!("{what} cannot begin with “-”").into()) }
    Ok(t.to_string())
}
fn quote(s: &str) -> String { let t: String = s.chars().take(40).collect(); if s.chars().count() > 40 { t + "…" } else { t } }

/// A record brought to its rules: text trimmed, defaults where it is empty. A violated rule is the owner's sentence, with
/// the field it is about.
pub fn check(b: &mut Bot, pictures: &std::path::Path) -> Result<(), Unfit> {
    b.name = b.name.trim().to_string();
    if !(1..=NAME_MAX).contains(&b.name.chars().count()) { return Err(Unfit::of("name", said!("the bot's name must be 1 to {NAME_MAX} characters"))) }
    if !plain(&b.name) { return Err(Unfit::of("name", said!("the bot's name must not contain control characters"))) }
    b.avatar = b.avatar.trim().to_string();
    if !avatar_ok(&b.avatar, pictures) { return Err(Unfit::of("avatar", NO_AVATAR)) }
    if let Some(one) = face_avatar(&b.avatar) { b.avatar = one; }
    b.voice = b.voice.trim().to_string();
    if !crate::talk::voice_ok(&b.voice) { return Err(Unfit::of("voice", said!("the bot's voice must be one of: {}", crate::talk::VOICES.join(", ")))) }
    b.role = b.role.trim().to_string();
    if b.role.chars().count() > ROLE_MAX || !plain(&b.role) { return Err(Unfit::of("role", said!("the role is a caption of up to {ROLE_MAX} characters"))) }
    b.template = b.template.trim().to_string();
    if b.template.len() > 40 || !b.template.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') { return Err(Unfit::of("template", said!("the template must be its name from the app's list"))) }
    b.place = crate::routines::clean_place(&b.place).map_err(|e| Unfit::of("place", e.to_string()))?;
    b.agent = b.agent.trim().to_string();
    if b.agent.is_empty() { b.agent = d_agent(); }
    // which engine of the workspace, and in which modes, is the catalog's to say (`fit_engine`); here only its shape: it
    // goes into the body of a session and into refusals
    if b.agent.len() > 32 || !b.agent.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_') { return Err(Unfit::of("agent", said!("the bot's engine must be its name from the workspace's catalog (claude, codex, …), not “{}”", quote(&b.agent)))) }
    b.model = token(t!("the model"), &b.model).map_err(|e| Unfit::of("model", e))?;
    b.effort = token(t!("the effort"), &b.effort).map_err(|e| Unfit::of("effort", e))?;
    b.account = token(t!("the account"), &b.account).map_err(|e| Unfit::of("account", e))?;
    b.worker_model = token(t!("the workers' model"), &b.worker_model).map_err(|e| Unfit::of("worker_model", e))?;
    b.worker_effort = token(t!("the workers' effort"), &b.worker_effort).map_err(|e| Unfit::of("worker_effort", e))?;
    b.mode = b.mode.trim().to_string();
    if b.mode.is_empty() { b.mode = d_mode(); }
    if !matches!(b.mode.as_str(), "dispatcher" | "full") { return Err(Unfit::of("mode", said!("the bot's mode must be dispatcher or full, not “{}”", quote(&b.mode)))) }
    if !(1..=8).contains(&b.max_workers) { return Err(Unfit::of("max_workers", said!("workers at once: 1 to 8"))) }
    if !(1..=MAX_THREADS_MAX).contains(&b.max_threads) { return Err(Unfit::of("max_threads", said!("chats in a turn at once: 1 to {MAX_THREADS_MAX}"))) }
    if b.idle_stop_secs.is_some_and(|n| !(0..=IDLE_STOP_MAX).contains(&n)) { return Err(Unfit::of("idle_stop_secs", said!("the idle window of a chat must be 0 to {IDLE_STOP_MAX} seconds (0 — the process of an idle chat is not stopped)"))) }
    if b.budget_thread_usd.is_some_and(|v| !v.is_finite() || !(0.0..=1000.0).contains(&v)) { return Err(Unfit::of("budget_thread_usd", said!("the budget of a chat must be $0 to $1000 (0 — no limit)"))) }
    for (field, what, v) in [("budget_task_usd", t!("the budget for a task"), b.budget_task_usd), ("budget_day_usd", t!("the budget for a day"), b.budget_day_usd)] {
        if !v.is_finite() || !(0.0..=1000.0).contains(&v) { return Err(Unfit::of(field, said!("{what} must be $0 to $1000 (0 — no limit)"))) }
    }
    b.worker_mode = b.worker_mode.trim().to_string();
    if b.worker_mode.is_empty() { b.worker_mode = d_worker_mode(); }
    if !matches!(b.worker_mode.as_str(), "ask" | "auto") { return Err(Unfit::of("worker_mode", said!("the workers' mode must be ask or auto, not “{}”", quote(&b.worker_mode)))) }
    if let Some(list) = b.worker_engines.as_mut() {
        for e in list.iter_mut() { *e = e.trim().to_string(); }
        if list.is_empty() { return Err(Unfit::of("worker_engines", said!("the workers need at least one engine: {WORKER_ENGINES_SAID}"))) }
        if let Some(bad) = list.iter().find(|e| !WORKER_ENGINES.contains(&e.as_str())) { return Err(Unfit::of("worker_engines", said!("“{}” is not an engine for workers: {WORKER_ENGINES_SAID}", quote(bad)))) }
        let mut seen = HashSet::new();
        if let Some(twice) = list.iter().find(|e| !seen.insert(e.as_str())) { return Err(Unfit::of("worker_engines", said!("the workers' engine “{}” is named twice", engine_title(twice)))) }
    }
    check_memory(&mut b.memory)?;
    check_access(&mut b.access)
}

/// The memory options brought to their rules (the field of a refusal: `memory.<option>`).
pub fn check_memory(m: &mut MemoryOptions) -> Result<(), Unfit> {
    if !(1..=3650).contains(&m.diary_days) { return Err(Unfit::of("memory.diary_days", said!("the diary is kept for 1 to 3650 days"))) }
    m.sleep_when = m.sleep_when.trim().to_string();
    if !matches!(m.sleep_when.as_str(), "night" | "idle") { return Err(Unfit::of("memory.sleep_when", said!("when to sort out the diary must be night or idle, not “{}”", quote(&m.sleep_when)))) }
    if m.sleep_hour > 23 { return Err(Unfit::of("memory.sleep_hour", said!("the hour of the night sleep must be 0 to 23"))) }
    if !(50..=95).contains(&m.sleep_idle_pct) { return Err(Unfit::of("memory.sleep_idle_pct", said!("the sleep when idle: once the memory is 50–95% full"))) }
    if !(50..=90).contains(&m.flush_pct) || m.flush_pct % 5 != 0 { return Err(Unfit::of("memory.flush_pct", said!("the writing before compaction: once the context is 50–90% full, in steps of 5"))) }
    m.sleep_model = token(t!("the sleep model"), &m.sleep_model).map_err(|e| Unfit::of("memory.sleep_model", e))?;
    m.sleep_apply = m.sleep_apply.trim().to_string();
    if !matches!(m.sleep_apply.as_str(), "auto" | "ask") { return Err(Unfit::of("memory.sleep_apply", said!("the result of a sleep must be auto (at once) or ask (shown first), not “{}”", quote(&m.sleep_apply)))) }
    m.language = m.language.trim().to_string();
    if !matches!(m.language.as_str(), "owner" | "en") { return Err(Unfit::of("memory.language", said!("the language of the memory must be owner (as the owner writes) or en, not “{}”", quote(&m.language)))) }
    Ok(())
}

/// The access to the conversations brought to its rules: each ticked id once, in the order given (the field of a refusal:
/// `access.<setting>`).
pub fn check_access(a: &mut Access) -> Result<(), Unfit> {
    if !matches!(a.conversations.as_str(), "all" | "selected") { return Err(Unfit::of("access.conversations", said!("the chats the bot sees must be all (every chat) or selected (only the chosen ones), not “{}”", quote(&a.conversations)))) }
    if a.selected.len() > SELECTED_MAX { return Err(Unfit::of("access.selected", said!("chosen chats: {SELECTED_MAX} at most"))) }
    if let Some(bad) = a.selected.iter().find(|s| !valid_conversation(s)) { return Err(Unfit::of("access.selected", said!("“{}” is not a chat id", quote(bad)))) }
    let mut seen = HashSet::new();
    a.selected.retain(|s| seen.insert(s.clone()));
    Ok(())
}

// ---------- the bot's engine, its modes and its sign-in ----------

/// The engines of the workspace as its catalog lists them (agentd engines.rs `entry`: `id`, `title`, `installed`, `bot`),
/// or why they could not be read (the workspace is stopped, the core or agentd does not answer).
#[derive(Debug, Clone)]
pub enum Catalog { Read(Vec<Value>), Unread(String) }

/// What the service knows of an engine without its workspace's catalog: Claude Code carries a bot in both modes (the
/// dispatcher rests on its tool rules); any other engine only with hands (agentd bots.rs `engine_bot`).
fn known_modes(agent: &str) -> Vec<String> { if agent == "claude" { vec!["dispatcher".into(), "full".into()] } else { vec!["full".into()] } }
/// An engine's title where the catalog does not give it (agentd engines.rs `ENGINES`).
pub(crate) fn engine_title(agent: &str) -> &str {
    match agent { "claude" => "Claude Code", "codex" => "Codex", "antigravity" => "Antigravity", "pi" => "pi", "omp" => "Oh My Pi", "dsh" => "DeepSeek Harness", other => other }
}
/// The provider whose sign-ins an engine reads itself (cloudd failover.rs `provider_of_agent`); None — pi and Oh My Pi,
/// which have no accounts of their own. DeepSeek Harness reads a DeepSeek key.
fn provider_of_agent(agent: &str) -> Option<&'static str> { match agent { "claude" | "" => Some("claude"), "codex" => Some("codex"), "antigravity" => Some("antigravity"), "dsh" => Some("deepseek"), _ => None } }
/// The engines that read a sign-in of each provider; a provider not here — the gate, another proxy, a key of a router —
/// carries every engine. A DeepSeek key is DeepSeek Harness's alone.
const OWN_SIGN_INS: [(&str, &[&str]); 4] = [("claude", &["claude", "anthropic"]), ("codex", &["codex", "openai"]), ("antigravity", &["antigravity", "gemini", "google"]), ("deepseek", &["deepseek"])];
/// Whether an account of `provider` carries a conversation of `agent` — the core's own rule (cloudd failover.rs
/// `account_fits`), mirrored here so that a bot is not saved on a sign-in its engine never reads.
pub fn account_fits(agent: &str, provider: &str) -> bool {
    match OWN_SIGN_INS.iter().find(|(_, ps)| ps.contains(&provider)) { Some((engine, _)) => provider_of_agent(agent) == Some(*engine), None => true }
}
/// The provider of an account by its id: the core names every account `<provider>-<hex>` (cloudd accounts.rs
/// `account_add`). None — not an account's id.
pub fn account_provider(id: &str) -> Option<&str> {
    let (p, tail) = id.rsplit_once('-')?;
    (!p.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_hexdigit())).then_some(p)
}

/// The bot's engine, mode and account against the workspace's catalog: `b` as it would be saved, `was` the record before
/// (None — a new bot). A new engine must be one the catalog lists as installed and able to carry a bot; the mode one of
/// that engine's `bot.modes` (checked when the engine or the mode changes — a record saved before keeps its mode); a
/// named account one that carries the engine (checked when the engine or the account changes). Without the catalog (the
/// workspace stopped) the stored engine stays and is judged by what the service knows of it; a new one waits for the
/// catalog — except Claude Code for a new bot, which the service has always known. A refusal is the owner's sentence and
/// says what to change.
pub fn fit_engine(b: &Bot, was: Option<&Bot>, cat: &Catalog) -> Result<(), Unfit> {
    let new_engine = was.map(|w| w.agent != b.agent).unwrap_or(true);
    let new_mode = was.map(|w| w.mode != b.mode).unwrap_or(true);
    let new_account = was.map(|w| w.account != b.account).unwrap_or(true);
    let list: &[Value] = match cat { Catalog::Read(l) => l, Catalog::Unread(_) => &[] };
    let entry = list.iter().find(|e| e.get("id").and_then(|i| i.as_str()) == Some(b.agent.as_str()));
    let title = entry.and_then(|e| e.get("title")).and_then(|t| t.as_str()).unwrap_or_else(|| engine_title(&b.agent)).to_string();
    let modes_of = |bot: &Value| -> Vec<String> { bot.get("modes").and_then(|m| m.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    let able = || -> String {
        let names: Vec<String> = list.iter().filter(|e| e.get("bot").map(|x| x.is_object()).unwrap_or(false) && e.get("installed").and_then(|i| i.as_bool()).unwrap_or(false)).filter_map(|e| e.get("title").and_then(|t| t.as_str()).map(str::to_string)).collect();
        if names.is_empty() { "Claude Code".into() } else { names.join(", ") }
    };
    let modes: Vec<String> = match (cat, entry) {
        (Catalog::Read(_), Some(e)) => match e.get("bot") {
            Some(bot) if bot.is_object() => {
                if new_engine && e.get("installed").and_then(|i| i.as_bool()) == Some(false) { return Err(Unfit::of("agent", said!("the engine “{title}” is not installed in {} — install it in the workspace or choose another: {}", b.workspace, able()))) }
                modes_of(bot)
            }
            // an older adapter says nothing of bots: a bot runs on Claude Code only, as it did then
            None if b.agent == "claude" => known_modes("claude"),
            None if new_engine => return Err(Unfit::of("agent", said!("the agent of the workspace {} cannot run a bot on the engine “{title}” yet — update the workspace or stay with Claude Code", b.workspace))),
            _ if new_engine => return Err(Unfit::of("agent", said!("the engine “{title}” is not available for a bot — choose another: {}", able()))),
            _ => known_modes(&b.agent),
        },
        (Catalog::Read(_), None) if new_engine => return Err(Unfit::of("agent", said!("there is no engine “{}” in the workspace {} — choose one of: {}", quote(&b.agent), b.workspace, able()))),
        (Catalog::Unread(why), _) if new_engine && !(was.is_none() && b.agent == "claude") => return Err(Unfit::of("agent", said!("the bot's engine is chosen from the workspace's engine catalog, and that was not read ({why}) — start the workspace and try again"))),
        _ => known_modes(&b.agent),
    };
    if (new_engine || new_mode) && !modes.iter().any(|m| *m == b.mode) {
        // the engines that have the dispatcher: the catalog's, or Claude Code without one
        let with: Vec<String> = match cat { Catalog::Read(l) => l.iter().filter(|e| e.get("bot").map(|x| modes_of(x).iter().any(|m| m == "dispatcher")).unwrap_or(false)).filter_map(|e| e.get("title").and_then(|t| t.as_str()).map(str::to_string)).collect(), Catalog::Unread(_) => vec!["Claude Code".into()] };
        if b.mode == "dispatcher" && !with.is_empty() && modes == ["full"] {
            // the adapter's own words (agentd bots.rs `engine_reason`)
            return Err(Unfit::of("mode", said!("The “dispatcher” mode exists only in {}: on the engine “{title}” a bot works only with hands. Switch the bot to the full mode or choose {}.", with.join(", "), crate::i18n::Said::of(|| with.join(t!(" or "))))))
        }
        return Err(Unfit::of("mode", said!("the mode “{}” is not available on the engine “{title}” — choose: {}", quote(&b.mode), modes.join(t!(" or ")))))
    }
    if (new_engine || new_account) && !b.account.is_empty() && b.account != GATE {
        let Some(provider) = account_provider(&b.account) else { return Err(Unfit::of("account", said!("“{}” is not an account id: choose an account from Accounts, the project gate or the account pool", quote(&b.account)))) };
        if !account_fits(&b.agent, provider) {
            let whose = OWN_SIGN_INS.iter().find(|(_, ps)| ps.contains(&provider)).map(|(e, _)| engine_title(e)).unwrap_or(provider);
            return Err(Unfit::of("account", said!("the account “{}” is a sign-in of {whose}, the engine “{title}” does not read it: choose an account of this engine, the project gate or the account pool", quote(&b.account))))
        }
    }
    Ok(())
}

/// The engines of the bot's workers against the workspace's catalog: an engine added — every one of a new bot's — must be one
/// the catalog lists and has installed. Without the catalog (the workspace stopped) only Claude Code and the bot's own engine
/// are added: both the service knows. An adapter from before the engines of workers lists no `worker` for an engine and reads no
/// `worker_engines`: its workers run on Claude Code whatever is saved — the app tells it by the catalog, and nothing is refused
/// for it. A refusal is the owner's sentence and says what to change. A bot on any installed engine (`worker_any`) is not judged
/// here: its list is only the owner's order, and what is installed is the catalog's word when its file is written
/// (`workers_for_file`). Nor is a bot that was on any installed engine and is turned off: it could use every installed engine,
/// so its list narrows it whatever it names — nothing to refuse for a catalog unread or an engine not installed (the adapter
/// fails closed on one); its ids are still the engines of workers (`check`).
pub fn fit_workers(b: &Bot, was: Option<&Bot>, cat: &Catalog) -> Result<(), Unfit> {
    if b.worker_any || was.is_some_and(|w| w.worker_any) { return Ok(()) }
    let Some(list) = &b.worker_engines else { return Ok(()) };
    let before: &[String] = was.and_then(|w| w.worker_engines.as_deref()).unwrap_or(&[]);
    for e in list.iter().filter(|e| !before.contains(e)) {
        let title = engine_title(e);
        match cat {
            Catalog::Read(l) => {
                let Some(entry) = l.iter().find(|x| x.get("id").and_then(|i| i.as_str()) == Some(e.as_str())) else { return Err(Unfit::of("worker_engines", said!("there is no engine “{title}” in the workspace {} — workers run on the engines of its catalog", b.workspace))) };
                if entry.get("installed").and_then(|i| i.as_bool()) == Some(false) { return Err(Unfit::of("worker_engines", said!("the engine “{title}” is not installed in {} — install it in the workspace or remove it from the workers' engines", b.workspace))) }
            }
            Catalog::Unread(why) => if e != "claude" && *e != b.agent { return Err(Unfit::of("worker_engines", said!("the workers' engines are chosen from the workspace's engine catalog, and that was not read ({why}) — start the workspace and try again"))) },
        }
    }
    Ok(())
}

/// Whether an engine of the catalog is one a worker of a bot on any installed engine may run on now: it carries `worker` —
/// what a worker can be there (agentd bots.rs `engine_worker`: an object; null on an older adapter for DeepSeek Harness) —
/// and is not `installed: false`; its id has the catalog's shape.
fn worker_ready(e: &Value) -> Option<&str> {
    let carries = e.get("worker").is_some_and(|w| w.is_object() || *w == Value::Bool(true));
    let id = e.get("id").and_then(|i| i.as_str()).filter(|i| (1..=32).contains(&i.len()) && i.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_'))?;
    (carries && e.get("installed").and_then(|i| i.as_bool()) != Some(false)).then_some(id)
}

/// Whether a catalog read can say where a worker of a bot on any installed engine runs: it names at least one engine a worker
/// may run on now (`worker_ready`) — or no engine of it carries `worker` at all (an adapter from before the engines of workers,
/// which reads no list: the saved one goes, as before). One where every engine that carries `worker` reads as not installed —
/// what the adapter's detection says of all when it runs out of time — says nothing: no list is laid from it.
fn says_workers(list: &[Value]) -> bool { !list.iter().any(|e| e.get("worker").is_some()) || list.iter().any(|e| worker_ready(e).is_some()) }

/// The saved order of a bot's workers' engines: its list, or its own engine.
fn saved_order(b: &Bot) -> Vec<String> { b.worker_engines.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| vec![b.agent.clone()]) }

/// Engines a worker may run on, led by the bot's order: the order's first id if it is among them, else the bot's own engine if
/// it is, then the others in their order, each once.
fn led(b: &Bot, ready: &[&str]) -> Vec<String> {
    let first = b.worker_engines.as_ref().and_then(|l| l.first()).map(String::as_str);
    let lead = first.filter(|f| ready.contains(f)).or_else(|| Some(b.agent.as_str()).filter(|a| ready.contains(a)));
    let mut out: Vec<String> = lead.into_iter().map(str::to_string).collect();
    for id in ready { if !out.iter().any(|x| x == id) { out.push(id.to_string()); } }
    out
}

/// What a catalog says of the engines of a bot on any installed engine's workers: every engine of it a worker may run on now
/// (`worker_ready`), in its order, led by the bot's (`led`); the saved order for a catalog of an adapter from before the engines
/// of workers. None — no catalog (`engines` None), or one that cannot say (`says_workers`): the list of the file is then not laid
/// from it (`workers_for_file`) — losing the catalog never narrows a bot's workers.
pub fn workers_by_catalog(b: &Bot, engines: Option<&[Value]>) -> Option<Vec<String>> {
    let list = engines.filter(|l| says_workers(l))?;
    let ready: Vec<&str> = list.iter().filter_map(worker_ready).collect();
    Some(if ready.is_empty() { saved_order(b) } else { led(b, &ready) })
}

/// The `access` of a request: an object of its three fields only, each of its type — what it names replaces that field of
/// `base` (`selected` whole), the rest stays.
fn access_patch(base: &Value, patch: &Value) -> Result<Value, Refusal> {
    let no = |field: &'static str, t: crate::i18n::Said| Refusal(bad(t), Some(field));
    let Value::Object(p) = patch else { return Err(no("access", said!("access must be an object with the settings of the access to chats").into())) };
    if let Some(k) = p.keys().find(|k| !ACCESS_KEYS.contains(&k.as_str())) { return Err(no("access", said!("unknown setting of the access to chats: “{}”", quote(k)))) }
    if p.get("conversations").map(|v| !v.is_string()).unwrap_or(false) { return Err(no("access.conversations", said!("access.conversations must be all or selected").into())) }
    if p.get("write").map(|v| !v.is_boolean()).unwrap_or(false) { return Err(no("access.write", said!("access.write must be true or false").into())) }
    if let Some(sel) = p.get("selected") {
        let Some(a) = sel.as_array() else { return Err(no("access.selected", said!("access.selected must be a list of chat ids").into())) };
        if a.len() > SELECTED_MAX { return Err(no("access.selected", said!("chosen chats: {SELECTED_MAX} at most"))) }
        if a.iter().any(|x| !x.is_string()) { return Err(no("access.selected", said!("access.selected must be a list of chat ids (strings)").into())) }
    }
    let mut out = if base.is_object() { base.clone() } else { serde_json::to_value(Access::default()).map_err(|e| ApiError::from(anyhow::Error::from(e)))? };
    for (k, v) in p { out[k.as_str()] = v.clone(); }
    Ok(out)
}

/// The `memory` of a request: an object of known options only — what it names is laid over `base`, the rest stays.
/// The owner's switches of the bot's requests, patched: a kind of `botrequests::KINDS`, each a yes or a no (the field of a
/// refusal: `requests_allowed`, or `requests_allowed.<kind>`).
fn requests_patch(base: &Value, patch: &Value) -> Result<Value, Refusal> {
    let Value::Object(p) = patch else { return Err(Refusal(bad(said!("requests_allowed must be an object: which requests of the bot the host carries out")), Some("requests_allowed"))) };
    if let Some(k) = p.keys().find(|k| !SWITCHES.contains(&k.as_str())) { return Err(Refusal(bad(said!("unknown request of the bot: “{}”", quote(k))), Some("requests_allowed"))) }
    // (a record of before has no `jobs`: on, as the defaults)
    let mut out = serde_json::to_value(RequestsAllowed::default()).map_err(|e| ApiError::from(anyhow::Error::from(e)))?;
    if let Value::Object(b) = base { for (k, v) in b { out[k.as_str()] = v.clone(); } }
    for (k, v) in p {
        if !v.is_boolean() { return Err(Refusal(bad(match k.as_str() { "jobs" => t!("“set jobs for itself” must be yes or no (true or false)"), "threads" => t!("“open chats” must be yes or no (true or false)"), _ => t!("“notify the owner” must be yes or no (true or false)") }), Some(match k.as_str() { "jobs" => "requests_allowed.jobs", "threads" => "requests_allowed.threads", _ => "requests_allowed.notify" }))) }
        out[k.as_str()] = v.clone();
    }
    Ok(out)
}

fn memory_patch(base: &Value, patch: &Value) -> Result<Value, Refusal> {
    let Value::Object(p) = patch else { return Err(Refusal(bad(said!("memory must be an object with the memory settings")), Some("memory"))) };
    if let Some(k) = p.keys().find(|k| !MEMORY_KEYS.contains(&k.as_str())) { return Err(Refusal(bad(said!("unknown memory setting: “{}”", quote(k))), Some("memory"))) }
    let mut out = if base.is_object() { base.clone() } else { serde_json::to_value(MemoryOptions::default()).map_err(|e| ApiError::from(anyhow::Error::from(e)))? };
    for (k, v) in p { out[k.as_str()] = v.clone(); }
    Ok(out)
}

/// Whether another bot of the workspace has this name (without regard to case).
pub fn name_taken(all: &[Bot], workspace: &str, name: &str, except: &str) -> bool {
    let n = name.trim().to_lowercase();
    all.iter().any(|b| b.id != except && b.workspace == workspace && b.name.trim().to_lowercase() == n)
}

pub fn home_path(slug: &str) -> String { format!("{HOME}/.agentverse/bots/{slug}") }
/// The home of a stored bot, from its slug checked again: the record is the service's own, but a path is built from it.
fn home_of(b: &Bot) -> Result<String, ApiError> {
    if !valid_slug(&b.slug) { return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("the bot “{}” has an invalid home address: {:?}", b.name, b.slug).into())) }
    Ok(home_path(&b.slug))
}
fn settings_path(id: &str) -> Result<String, ApiError> {
    if !valid_id(id) { return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("invalid bot id: {id:?}").into())) }
    Ok(format!("{HOME}/.cloudos/bots/{id}.json"))
}

/// The settings agentd reads (`~/.cloudos/bots/<id>.json`): the limits of the bot and of its workers. Empty model or effort
/// of the workers is `null` — the same as the bot's chat. `workspace` is the project's name for the bot's prompt: inside the
/// container agentd knows only the host name (`ws-<owner>-<project>`). `chat` is the bot's chat as it is now: a conversation
/// that carries the bot's tag but is not this one (the chat before "start anew") gets no tools and no events from agentd. A
/// bot without the file is no bot for agentd at all — that is how a deleted one stops. `access` — which of the workspace's
/// conversations the bot sees and whether it may write to them: agentd checks it at every call. `threads` — the conversations
/// open next to the chat, each as much the bot as the chat is — and `max_threads` — how many of them all may be in a turn at
/// once: what the file names neither as `chat` nor in `threads` is a former chat or a closed conversation for agentd. An
/// agentd from before them reads neither and has one chat, as it had. The record's part of the file; the price table is laid
/// next to it when the file is written (`settings_file`). A bot on any installed engine with nothing known of its workspace:
/// its saved order (`settings_body_laid`, which the service writes by).
#[cfg(test)]
pub fn settings_body(b: &Bot) -> Value { settings_body_laid(b, None) }

/// `settings_body` with the engines of a bot on any installed engine's workers as laid for this file (`workers_for_file`;
/// None — its saved order), and `worker_any` that says so. An adapter from before reads no `worker_any` and the list as the
/// owner's: it works as intended. A bot that is not on any installed engine: its saved list, as before.
pub fn settings_body_laid(b: &Bot, workers: Option<&[String]>) -> Value {
    let or_null = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
    // `agent` — the engine the chat is started on: the adapter's context panel names it before the first chat exists
    let mut v = json!({ "id": b.id, "name": b.name, "slug": b.slug, "home": home_path(&b.slug), "workspace": b.workspace, "chat": b.chat_session, "threads": b.threads, "max_threads": b.max_threads, "agent": b.agent, "mode": b.mode,
        "max_workers": b.max_workers, "budget_task_usd": b.budget_task_usd, "budget_day_usd": b.budget_day_usd,
        "worker": { "model": or_null(&b.worker_model), "effort": or_null(&b.worker_effort), "permission_mode": if b.worker_mode == "ask" { "default" } else { "auto" } },
        "memory": b.memory, "access": b.access });
    // the window of rest only when the owner set one: a file without it is agentd's own window, as for an agentd that
    // does not read it
    if let Some(n) = b.idle_stop_secs { v["idle_stop_secs"] = json!(n); }
    // the budget of a conversation only when the record has one: a file without it is no limit, as for an agentd that
    // does not read it
    if let Some(usd) = b.budget_thread_usd { v["budget_thread_usd"] = json!(usd); }
    // the engines of the workers only when the record has them: a file without them is Claude Code alone, as for an agentd
    // that does not read them
    if b.worker_any { v["worker_engines"] = json!(workers.map(<[String]>::to_vec).unwrap_or_else(|| saved_order(b))); }
    else if let Some(e) = &b.worker_engines { v["worker_engines"] = json!(e); }
    v["worker_any"] = json!(b.worker_any);
    // the owner's pause only while it is there: a file without it holds nothing, as for an agentd that does not read it
    // (botpause.rs)
    if b.paused { v["paused"] = json!({ "by": b.paused_by.as_deref().unwrap_or("owner"), "at": b.paused_at.unwrap_or(0) }); }
    // which record the file is of: its `updated_at` (s) — the bot's context says it back (`now.settings_at`), so the app knows the
    // adapter has the record it shows
    v["updated_at"] = json!(b.updated_at);
    // the owner's switches of the bot's requests: a file with them says the host reads the requests — agentd gives the bot a
    // tool of a request only then, of a kind that is on
    v["requests"] = json!({ "notify": b.requests_allowed.notify, "jobs": b.requests_allowed.jobs, "threads": b.requests_allowed.threads });
    // this service tells the owner nothing of a turn that ended quietly (`quiet: true` on its `result`: push.rs,
    // channels.rs): agentd gives the bot the rule of the quiet mark only then
    v["quiet_mark"] = json!(true);
    v
}

/// agentd reads no settings file larger than this (agentd bots.rs `SETTINGS_MAX`): a bot whose file is over it is left
/// with the defaults and without its tools — so the file stays within it, whatever the price table weighs.
pub const SETTINGS_MAX: usize = 64 * 1024;

/// The price table for agentd's estimate of a bot's turns whose engine names no price (agentd bots.rs `price_turn`): the
/// rows of the service's table (`settings.prices`, $ per 1M tokens) that carry a price, four numbers a model — `[input,
/// output, cache_read, cache_write]`, a number the row does not have read as zero, as the estimate of a run reads it
/// (steprun.rs `estimate_cost`). A row without a price (the sync's "no price") is left out: agentd then names the model
/// on the bot's panel instead of counting its turns as nothing. A row of zeroes — the owner's "paid for otherwise" — is
/// a price.
pub fn prices_body(prices: &Value) -> Value {
    let num = |row: &Value, k: &str| row.get(k).and_then(|x| x.as_f64());
    Value::Object(prices.as_object().map(|rows| rows.iter().filter_map(|(id, row)| {
        if num(row, "input").is_none() && num(row, "output").is_none() { return None }
        let p = cloudos_shared::cost::Price { input: num(row, "input").unwrap_or(0.0), output: num(row, "output").unwrap_or(0.0), cache_read: num(row, "cache_read").unwrap_or(0.0), cache_write: num(row, "cache_write").unwrap_or(0.0) };
        p.valid().then(|| (id.clone(), json!([p.input, p.output, p.cache_read, p.cache_write])))
    }).collect()).unwrap_or_default())
}

/// How much of the price table a settings file carries (`settings_file`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// every row that has a price
    Whole,
    /// the rows of the bot's own models and as many of the others as fit: `rows` of the table's `of`
    Part { rows: usize, of: usize },
    /// none: the bot's own rows do not fit either
    Omitted,
}

/// The rows of the table a bot's own turns are priced by: those of the models its record names — its chat's, its
/// workers', the one it sleeps on — under every key the adapter may look such a name up by (`shared` `price_keys`).
fn own_rows(b: &Bot, rows: &Map<String, Value>) -> Vec<String> { rows_of([b.model.as_str(), b.worker_model.as_str(), b.memory.sleep_model.as_str()], rows, &[]) }

/// The rows of the table of these models, under every key the adapter may look a name up by, each once and none of `but`.
fn rows_of<'a>(models: impl IntoIterator<Item = &'a str>, rows: &Map<String, Value>, but: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for model in models {
        for k in cloudos_shared::cost::price_keys(model) { if rows.contains_key(&k) && !out.contains(&k) && !but.contains(&k) { out.push(k); } }
    }
    out
}

/// At most this many models the bot's workers ran on are looked up first in a table that does not fit (`settings_file_with`).
pub const SEEN_MODELS_MAX: usize = 16;

/// The settings file as it is written: the record's part (`settings_body`) and the price table (`prices_body`) — as
/// readable as before while that fits agentd's limit, without the white space when only that fits. A table that fits
/// neither way goes in part, and the file says so (`prices_partial`): first the rows of the bot's own models
/// (`own_rows`), then the others by name, each while it fits — a table that has outgrown the file does not switch the
/// estimate off, least of all for the models the owner gave this bot, and the same table lays the same file. Only when
/// the bot's own rows do not fit either is there no table at all (`prices_omitted`): agentd estimates nothing then. The
/// bot's panel tells the owner of both. The bytes, and how much of the table they carry.
pub fn settings_file(b: &Bot, prices: &Value) -> Result<(Vec<u8>, Table), ApiError> { settings_file_with(b, prices, &[], None, true, None) }

/// `settings_file`, with the models the bot's workers have run on (`seen`, as the workspace's snapshot names them, a worker on
/// another engine runs on that engine's own model, which no record names): in a table that does not fit, their rows come right
/// after the bot's own, before the others by name — wanted, not required (a file goes without the table only when the bot's own
/// rows do not fit). `host_limit` — the core's verdict on the spending of the bot's workspace (botspend.rs): it goes with the
/// record's part, whatever the table weighs. `requests` — the host reads the bots' requests: not while the core does not pass
/// their route (botrequests.rs `core_passes`) — the file carries no `requests` then, and the bot has no tool of a request.
/// `workers` — the engines of a bot on any installed engine's workers as laid for this file (`settings_body_laid`; None — its
/// saved order).
pub fn settings_file_with(b: &Bot, prices: &Value, seen: &[String], host_limit: Option<&Value>, requests: bool, workers: Option<&[String]>) -> Result<(Vec<u8>, Table), ApiError> {
    let dense = |v: &Value| serde_json::to_vec(v).map_err(anyhow::Error::from);
    let mut v = settings_body_laid(b, workers);
    if !requests { if let Some(o) = v.as_object_mut() { o.remove("requests"); } }
    if let Some(h) = host_limit { v["host_limit"] = h.clone(); }
    let table = prices_body(prices);
    v["prices"] = table.clone();
    let whole = serde_json::to_vec_pretty(&v).map_err(anyhow::Error::from)?;
    if whole.len() <= SETTINGS_MAX { return Ok((whole, Table::Whole)) }
    let whole = dense(&v)?;
    if whole.len() <= SETTINGS_MAX { return Ok((whole, Table::Whole)) }
    let rows = table.as_object().cloned().unwrap_or_default();
    let own = own_rows(b, &rows);
    let workers = rows_of(seen.iter().take(SEEN_MODELS_MAX).map(String::as_str), &rows, &own);
    let mut others: Vec<&String> = rows.keys().filter(|k| !own.contains(k) && !workers.contains(k)).collect();
    others.sort();
    let rest: Vec<&String> = workers.iter().chain(others).collect();
    v["prices"] = json!({});
    v["prices_partial"] = json!(true);
    // what a row adds to the file: its key, the colon, its four numbers, and a comma after the first row
    let (mut size, mut kept, mut own_in) = (dense(&v)?.len(), Map::new(), true);
    for (i, k) in own.iter().chain(rest).enumerate() {
        let weight = Value::from(k.as_str()).to_string().len() + 1 + rows[k].to_string().len() + usize::from(!kept.is_empty());
        if size + weight > SETTINGS_MAX { own_in &= i >= own.len(); continue }
        size += weight;
        kept.insert(k.clone(), rows[k].clone());
    }
    if own_in && !kept.is_empty() {
        let part = Table::Part { rows: kept.len(), of: rows.len() };
        v["prices"] = Value::Object(kept);
        let bytes = dense(&v)?;
        if bytes.len() <= SETTINGS_MAX { return Ok((bytes, part)) }
    }
    if let Some(o) = v.as_object_mut() { o.remove("prices"); o.remove("prices_partial"); }
    v["prices_omitted"] = json!(true);
    let bare = serde_json::to_vec_pretty(&v).map_err(anyhow::Error::from)?;
    Ok((if bare.len() <= SETTINGS_MAX { bare } else { dense(&v)? }, Table::Omitted))
}

/// The body of `POST /projects/{ws}/sessions` for the bot's chat. Empty model, effort, account are left out: the core
/// then takes the defaults — for the account, the pool as an ordinary conversation has it. `GATE` goes as `account: ""`,
/// "no account": the project's gate.
pub fn session_body(b: &Bot) -> Result<Value, ApiError> {
    let place = crate::routines::clean_place(&b.place).map_err(|e| bad(e.to_string()))?;
    let cwd = if place.is_empty() { HOME.to_string() } else { format!("{HOME}/{place}") };
    let mut body = json!({ "agent": b.agent, "title": b.name, "cwd": cwd, "permission_mode": "default", "bot": { "id": b.id, "kind": "chat" } });
    for (k, v) in [("model", &b.model), ("effort", &b.effort), ("account", &b.account)] { if !v.is_empty() { body[k] = json!(v); } }
    if b.account == GATE { body["account"] = json!(""); }
    Ok(body)
}

// ---------- storage ----------

fn load(app: &App) -> Result<Vec<Bot>, ApiError> {
    // a list that does not read is an error, not an empty list: saved over, it would lose every bot
    Ok(app.store.read_kv(KEY)?.unwrap_or_default())
}
/// Change the list in one step: load, change, save — under the list lock, so that two requests at once do not save over
/// each other. Nothing is saved when the change refuses. This is the one place the records are saved, so it is here
/// that the apps are told of a list saved changed (hub.rs `bots_changed`) — whatever becomes of the request after
/// that: a record that changed while the settings file could not be written has changed all the same.
fn mutate<T>(app: &App, f: impl FnOnce(&mut Vec<Bot>) -> Result<T, ApiError>) -> Result<T, ApiError> { mutate_with(app, f) }
/// `mutate`, its change refused in a kind of its own (the routes of a bot's record: `Refusal`, which names the field).
fn mutate_with<T, E: From<ApiError>>(app: &App, f: impl FnOnce(&mut Vec<Bot>) -> Result<T, E>) -> Result<T, E> {
    let _one = app.bots.list.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = load(app)?;
    let was = all.clone();
    let out = f(&mut all)?;
    app.store.put_kv(KEY, &serde_json::to_value(&all).map_err(|e| ApiError::from(anyhow::Error::from(e)))?).map_err(ApiError::from)?;
    if all != was { app.hub.bots_changed(); }
    Ok(out)
}
fn find(app: &App, id: &str) -> Result<Bot, ApiError> { load(app)?.into_iter().find(|b| b.id == id).ok_or_else(not_found) }
fn pictures(app: &App) -> std::path::PathBuf { app.data.join(AVATARS_DIR) }

// ---------- the workspace, through the core ----------

/// A failed call to the core: the core's own refusal (4xx — an account it does not know, a session it will not make)
/// goes on with its status, anything else is a gateway failure.
fn core_err(what: impl std::fmt::Display, e: anyhow::Error) -> ApiError {
    let code = crate::i18n::en(&e).strip_prefix("core ").and_then(|r| r.get(..3)).and_then(|n| n.parse::<u16>().ok()).filter(|n| (400..500).contains(n)).and_then(|n| StatusCode::from_u16(n).ok()).unwrap_or(StatusCode::BAD_GATEWAY);
    ApiError(code, crate::i18n::Said::of(|| format!("{what}: {e:#}")))
}
/// The project's view at the core; None — there is no such project.
async fn project(app: &App, ws: &str) -> Result<Option<Value>, ApiError> {
    if !valid_workspace(ws) { return Ok(None) }
    match app.core_get(&format!("/projects/{ws}")).await {
        Ok(v) => Ok(Some(v)),
        Err(e) if crate::i18n::en(&e).starts_with("core 404") => Ok(None),
        Err(e) => Err(core_err(said!("core"), e)),
    }
}
fn running(p: &Value) -> bool { p.pointer("/workspace/status").and_then(|s| s.as_str()) == Some("running") }
/// Where a bot may live: a workspace of a project. Not the service's scratch or another hidden one, and not an owner's
/// server: its home is not `/home/coder`, where the bot's files are written.
fn fit(ws: &str, p: &Value) -> Result<(), String> {
    if ws == crate::chat::SCRATCH || p.pointer("/spec/hidden").and_then(|h| h.as_bool()).unwrap_or(false) { return Err(said!("{ws} is a service workspace, bots are not created in it").into()) }
    if p.get("kind").and_then(|k| k.as_str()).unwrap_or("workspace") != "workspace" { return Err(said!("{ws} is a server of your own, and bots live only in the workspaces of projects for now").into()) }
    Ok(())
}
/// The workspace runs and its agentd answers: what it says of itself (its `/health`, as the core passes it on).
async fn ready(app: &App, ws: &str, p: &Value) -> Result<Value, ApiError> {
    if !running(p) { return Err(ApiError(StatusCode::CONFLICT, STOPPED.into())) }
    let health = app.core_get(&format!("/projects/{ws}/agentd")).await.map_err(|e| ApiError(StatusCode::CONFLICT, said!("the workspace is running, but its agentd does not answer — wait a minute ({e:#})").into()))?;
    // (an answer that broke off on its way comes as a good one with nothing in it: that is no adapter of before, which knows nothing)
    if !health.is_object() { return Err(ApiError(StatusCode::CONFLICT, said!("the workspace is running, but its agentd does not answer — wait a minute").into())) }
    // (its levels, as the service saw them last: botadapter.rs)
    crate::botadapter::seen(app, ws, &health, chrono::Utc::now().timestamp_millis());
    Ok(health)
}
pub(crate) async fn reachable(app: &App, ws: &str) -> Result<Value, ApiError> {
    let p = project(app, ws).await?.ok_or_else(|| ApiError(StatusCode::CONFLICT, said!("the workspace {ws} is gone").into()))?;
    ready(app, ws, &p).await
}
/// Whether workspace `ws` runs, as the core says (false — stopped, or no such one); Err — the core did not answer.
pub(crate) async fn workspace_runs(app: &App, ws: &str) -> Result<bool, ApiError> { Ok(project(app, ws).await?.is_some_and(|p| running(&p))) }
/// The catalog may be detected anew by agentd (each engine's `--version`, up to 25 s): longer than an ordinary call waits.
const CATALOG_WAIT: Duration = Duration::from_secs(45);
/// The engine catalog of a running workspace (`GET /projects/{ws}/engines`, agentd `/v1/engines`, as the app reads it); a
/// stopped workspace is not asked — nothing here starts one. A catalog read that can say where a worker runs (`says_workers`)
/// is kept, with the hub's `engines_v` of the workspace as it was when it was asked for (`Locks::catalogs`): the settings files
/// of the bots on any installed engine are laid from it (`kept_catalog`) — so the reading of a new bot's `create`, or of an
/// edit that names its engine, is the one its file is laid from, not a second one. One that cannot say keeps none: it would
/// narrow the bots' workers for a detection out of time.
async fn catalog(app: &App, ws: &str) -> Catalog {
    let v = app.hub.engines_v_of(ws);
    let cat = catalog_now(app, ws).await;
    if let Catalog::Read(list) = &cat { if says_workers(list) { app.bots.catalogs.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string(), KnownCatalog { v, at: std::time::Instant::now(), list: list.clone() }); } }
    cat
}
/// The catalog the service keeps of workspace `ws`, whatever its age: a write of a bot's settings file never asks the
/// workspace for its catalog — a pause, the core's stop of the spending, an edit write at once. One that is not current — read
/// under another `engines_v` of the hub, or more than `CATALOG_KEEP` ago —, or none at all, has the next look at the running
/// workspaces read it anew and lay the files again (`on_running` → `expand`), in the background.
fn kept_catalog(app: &App, ws: &str) -> Option<Vec<Value>> {
    let v = app.hub.engines_v_of(ws);
    let kept = app.bots.catalogs.lock().unwrap_or_else(|p| p.into_inner()).get(ws).map(|k| (k.list.clone(), k.v == v && k.at.elapsed() < CATALOG_KEEP));
    if !kept.as_ref().is_some_and(|(_, current)| *current) { app.bots.expanded.lock().unwrap_or_else(|p| p.into_inner()).remove(ws); }
    kept.map(|(list, _)| list)
}
/// The engines of a bot on any installed engine's workers for its settings file, never fewer than the adapter enforces now for
/// a catalog that cannot say: what the catalog given says (`workers_by_catalog`); else the list this service wrote last for the
/// bot — on any installed engine or not (`Locks::workers_written`); else the list of the settings file the workspace holds now,
/// whatever it says of `worker_any` — the service has just started, and a file written while the switch was off, or by an older
/// service, carries the ticked list: that is what the adapter enforces (`held_workers`); only when there is no such list, the
/// saved order. A list known from before is led by the bot's order as it is now (`led`): the owner's "if the bot names no
/// engine" holds where that engine is among them — one that is not comes with the background's pass, which knows whether it is
/// installed. The workspace's file is read only when neither a catalog nor a written list is at hand; a read that fails is the
/// write's failure, not "no file" (it would lay the saved order, shorter).
async fn workers_for_file(app: &App, b: &Bot, engines: Option<&[Value]>) -> Result<Vec<String>, ApiError> {
    if let Some(list) = workers_by_catalog(b, engines) { return Ok(list) }
    let written = app.bots.workers_written.lock().unwrap_or_else(|p| p.into_inner()).get(&b.id).cloned();
    let known = match written { Some(w) => Some(w), None => held_workers(app, b).await? };
    Ok(match known { Some(k) => led(b, &k.iter().map(String::as_str).collect::<Vec<_>>()), None => saved_order(b) })
}
/// The engines of the workers the settings file of bot `b` in its workspace carries now, whatever it says of `worker_any`: of
/// them only the engines of workers (`WORKER_ENGINES`, what `check` holds `worker_engines` to — an id written into the file
/// inside the workspace is not written back), each once, in the file's order. None — no file (404), one that does not parse,
/// or no such id in it. Err — the file could not be read (the core out of time, its refusal): said as the former settings file
/// not read.
async fn held_workers(app: &App, b: &Bot) -> Result<Option<Vec<String>>, ApiError> {
    let path = settings_path(&b.id)?;
    let text = match fs_read(app, &b.workspace, &path).await {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(None),
        Err(ApiError(code, e)) => return Err(ApiError(code, said!("the bot's former settings file in the workspace was not read, and without it the list of the workers' engines would come out shorter than what is in force now: {e}").into())),
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return Ok(None) };
    let mut out: Vec<String> = Vec::new();
    for e in v.get("worker_engines").and_then(|l| l.as_array()).map(Vec::as_slice).unwrap_or_default().iter().filter_map(|e| e.as_str()) {
        if WORKER_ENGINES.contains(&e) && !out.iter().any(|x| x == e) { out.push(e.to_string()); }
    }
    Ok((!out.is_empty()).then_some(out))
}
async fn catalog_now(app: &App, ws: &str) -> Catalog {
    if !matches!(project(app, ws).await, Ok(Some(p)) if running(&p)) { return Catalog::Unread(STOPPED.into()) }
    let req = match fs_req(app, reqwest::Method::GET, ws, "engines") { Ok(r) => r.timeout(CATALOG_WAIT), Err(ApiError(_, e)) => return Catalog::Unread(e.into()) };
    let r = match app.core_send(req).await { Ok(r) => r, Err(e) => return Catalog::Unread(t!("the core does not answer: {e}")) };
    if !r.status().is_success() { let ApiError(_, e) = fs_fail(t!("engine catalog"), r).await; return Catalog::Unread(e.into()) }
    match r.json::<Value>().await.ok().and_then(|v| v.get("engines").and_then(|e| e.as_array()).cloned()) { Some(list) => Catalog::Read(list), None => Catalog::Unread(t!("the engine catalog came in an unexpected form").into()) }
}

/// A request to the files of workspace `ws` at the core (`tail` — `fs`, `fs/file`, `fs/mkdir`): judged and keyed as every
/// request to the core is (main.rs `App::core_request`).
fn fs_req(app: &App, method: reqwest::Method, ws: &str, tail: &str) -> Result<reqwest::RequestBuilder, ApiError> {
    if !valid_workspace(ws) { return Err(bad(said!("invalid workspace name: {ws:?}"))) }
    app.core_request(method, &format!("/projects/{ws}/{tail}")).map_err(|e| bad(format!("{e:#}")))
}
async fn fs_fail(path: &str, r: reqwest::Response) -> ApiError {
    let status = r.status().as_u16();
    let text = r.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| crate::i18n::heard(&v)).unwrap_or_else(|| text.into());
    ApiError(StatusCode::BAD_GATEWAY, said!("{path}: core {status}: {msg}").into())
}
fn unreachable_core(e: reqwest::Error) -> ApiError { ApiError(StatusCode::BAD_GATEWAY, said!("the core does not answer: {e}").into()) }
/// A text file of the workspace; None — there is none.
async fn fs_read(app: &App, ws: &str, path: &str) -> Result<Option<String>, ApiError> {
    let r = app.core_send(fs_req(app, reqwest::Method::GET, ws, "fs/file")?.query(&[("path", path)]).timeout(FS_TIMEOUT)).await.map_err(unreachable_core)?;
    if r.status().as_u16() == 404 { return Ok(None) }
    if !r.status().is_success() { return Err(fs_fail(path, r).await) }
    let bytes = r.bytes().await.map_err(unreachable_core)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}
/// A file of the workspace, written in place — as the owner's editor and uploads write one (agentd fs.rs `write`).
async fn fs_write(app: &App, ws: &str, path: &str, body: Vec<u8>) -> Result<(), ApiError> { fs_store(app, ws, path, body, false).await }
/// A file of the service's own that agentd reads while it may be rewritten — a bot's settings, read at every call of a
/// tool —, replaced whole: agentd writes it next to the old one and renames it over (`whole=1`), so that no reader gets
/// a part of it. Asked for this file alone: by default a file of the workspace is written in place and stays the file
/// the owner's tools hold. The core passes the query on as it is (cloudd api.rs `fs_write`); an agentd of before knows
/// no such word, leaves it unread and writes in place, as it did.
async fn fs_write_whole(app: &App, ws: &str, path: &str, body: Vec<u8>) -> Result<(), ApiError> { fs_store(app, ws, path, body, true).await }
async fn fs_store(app: &App, ws: &str, path: &str, body: Vec<u8>, whole: bool) -> Result<(), ApiError> {
    let query: &[(&str, &str)] = if whole { &[("path", path), ("whole", "1")] } else { &[("path", path)] };
    let r = app.core_send(fs_req(app, reqwest::Method::PUT, ws, "fs/file")?.query(query).header("content-type", "text/plain; charset=utf-8").body(body).timeout(FS_TIMEOUT)).await.map_err(unreachable_core)?;
    if !r.status().is_success() { return Err(fs_fail(path, r).await) }
    Ok(())
}
async fn fs_mkdir(app: &App, ws: &str, path: &str) -> Result<(), ApiError> {
    let r = app.core_send(fs_req(app, reqwest::Method::POST, ws, "fs/mkdir")?.json(&json!({ "path": path })).timeout(FS_TIMEOUT)).await.map_err(unreachable_core)?;
    if !r.status().is_success() { return Err(fs_fail(path, r).await) }
    Ok(())
}
/// A file that is already gone is not an error.
async fn fs_remove(app: &App, ws: &str, path: &str) -> Result<(), ApiError> {
    let r = app.core_send(fs_req(app, reqwest::Method::DELETE, ws, "fs")?.query(&[("path", path)]).timeout(FS_TIMEOUT)).await.map_err(unreachable_core)?;
    if !r.status().is_success() && r.status().as_u16() != 404 { return Err(fs_fail(path, r).await) }
    Ok(())
}

/// A file of the service's own in bot `b`'s home (the copy of its jobs: botjobs.rs), replaced whole by the route of its settings
/// file (`fs_write_whole`): the adapter reads it while it may be rewritten.
pub(crate) async fn write_home_file(app: &App, b: &Bot, name: &str, body: Vec<u8>) -> Result<(), ApiError> {
    let home = home_of(b)?;
    fs_write_whole(app, &b.workspace, &format!("{home}/{name}"), body).await
}

/// The settings file of the bot, from its record as it is and the price table as it is (`settings_file`). The table is
/// read once: the file is laid from it, and once the file is written that table is remembered for it (`prices_note`). A bot on
/// any installed engine: its workers' engines from what the service knows of the workspace's catalog, never asking for it
/// (`kept_catalog`, `workers_for_file`) — a former file that had to be read for them and could not be is this write's failure:
/// the caller treats it as a write that did not go. An adapter that has just started lets the bot's chats go once the file is there: a choice of
/// engine taken back while it was stopped is taken from it first (botaccount.rs `stays`).
async fn write_settings(app: &App, b: &Bot) -> Result<(), ApiError> {
    crate::botaccount::stays(app, b).await;
    let workers = if b.worker_any { Some(workers_for_file(app, b, kept_catalog(app, &b.workspace).as_deref()).await?) } else { None };
    write_settings_laid(app, b, workers.as_deref()).await
}
/// `write_settings` with the engines of a bot on any installed engine's workers as laid (`expand`: from the catalog it has just
/// read; None — its saved order). What the file carries of the workers' engines is remembered once it is written — for a bot on
/// any installed engine and for one with its ticked list alone, which is what the adapter enforces until the switch is turned
/// on (`Locks::workers_written`).
async fn write_settings_laid(app: &App, b: &Bot, workers: Option<&[String]>) -> Result<(), ApiError> {
    let path = settings_path(&b.id)?;
    fs_mkdir(app, &b.workspace, &format!("{HOME}/.cloudos/bots")).await?;
    let prices = crate::api::settings_value(app).get("prices").cloned().unwrap_or(Value::Null);
    // the models its workers have run on, from the workspace's snapshot: their rows come first in a table that does not fit
    let seen = app.hub.worker_models(&b.workspace, &b.id, SEEN_MODELS_MAX);
    // … and the core's verdict on the spending of its workspace, as the service keeps it (botspend.rs)
    let host_limit = crate::botspend::for_file(app, &b.workspace);
    // … and whether the host reads the bots' requests (botrequests.rs `core_passes`)
    let requests = crate::botrequests::core_passes(app);
    let (body, table) = settings_file_with(b, &prices, &seen, host_limit.as_ref(), requests, workers)?;
    match table {
        Table::Whole => {}
        Table::Part { rows, of } => tracing::warn!("bot “{}” ({}): the price table did not fit into the settings file whole (agentd's limit — {} KiB): rows written: {rows} of {of} — the bot's own models first, the rest by name. A turn of a model whose row did not get in stays unpriced until the price table gets shorter", b.name, b.id, SETTINGS_MAX / 1024),
        Table::Omitted => tracing::warn!("bot “{}” ({}): the price table did not fit into the settings file (agentd's limit — {} KiB) and was not written to the workspace: what the bot spends on engines without a price is not estimated until the price table or the list of the ticked chats gets shorter", b.name, b.id, SETTINGS_MAX / 1024),
    }
    fs_write_whole(app, &b.workspace, &path, body).await?;
    prices_note(app, &b.id, Some(&prices_hash(&prices, requests)));
    // (… and the engines of its workers, for the next file laid with no catalog to say and for the rewrite of a workspace's files
    // of the bots on any installed engine: `workers_for_file`, `expand`)
    {
        // (a list with nothing in it is no list to lay a later file from: `check` refuses one, a store written by hand may hold it)
        let carried = if b.worker_any { Some(workers.map(<[String]>::to_vec).unwrap_or_else(|| saved_order(b))) } else { b.worker_engines.clone().filter(|l| !l.is_empty()) };
        let mut w = app.bots.workers_written.lock().unwrap_or_else(|p| p.into_inner());
        match carried { Some(c) => { w.insert(b.id.clone(), c); } None => { w.remove(&b.id); } }
    }
    // (… and what it carries of the verdict, for the verdict's looks: botspend.rs)
    crate::botspend::written(app, &b.id, host_limit);
    Ok(())
}

// ---------- settings files that are behind their records ----------

/// The bots whose settings file in the workspace is behind the record: an edit saved while the workspace was stopped (or its
/// file could not be written). agentd reads the file at every call — a narrowed access to the conversations, a lower budget must
/// not wait for the next opening of the chat. Written once the workspace runs (`on_running`). An edit marks its bot with its
/// record and takes the mark away once the file is written: one cut in between — the owner's page gone, the service restarted —
/// is made good by the next look, and nothing asks the workspace for what the file does not say yet.
const STALE_KEY: &str = "bots_stale";

/// A stale file: the bot, and its record as the workspace last got it (`was`) — the look that writes the file tells the
/// bot's chat what changed since, as a save does (`tell_chat`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Stale { pub id: String, #[serde(default)] pub was: Option<Bot> }

/// The list as it is: the one kept in memory when the store refused it (newer than the store's), otherwise the store's.
fn stale_list(app: &App) -> Vec<Stale> {
    let unsaved = app.bots.stale_unsaved.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if let Some(all) = unsaved { return all }
    app.store.kv_or_default(STALE_KEY)
}
/// The list stored; a store that refuses it does not lose a mark: the list stays in memory and is stored at the next
/// look (`refresh_stale`). The list lock is the caller's.
fn stale_store(app: &App, all: Vec<Stale>) {
    let saved = serde_json::to_value(&all).map_err(anyhow::Error::from).and_then(|v| app.store.put_kv(STALE_KEY, &v));
    let mut unsaved = app.bots.stale_unsaved.lock().unwrap_or_else(|p| p.into_inner());
    match saved { Ok(()) => *unsaved = None, Err(e) => { tracing::warn!("the list of the bots' settings that fell behind was not saved — kept in memory until the next look: {e:#}"); *unsaved = Some(all); } }
}
/// The bot's file is behind its record; `was` — the record the workspace got last (kept from the first mark).
pub(crate) fn stale_mark(app: &App, was: &Bot) {
    let _one = app.bots.list.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = stale_list(app);
    if all.iter().any(|s| s.id == was.id) { return }
    all.push(Stale { id: was.id.clone(), was: Some(was.clone()) });
    stale_store(app, all);
}
/// Whether the settings file of bot `b` in its workspace is behind its record now, or a look that writes such files in its
/// workspace is under way (`on_running`): the host's inbox delivers nothing to the bot until it is written (botinbox.rs) — a
/// pause set while the workspace was stopped is in the file before what it holds can go.
pub(crate) fn settings_behind(app: &App, b: &Bot) -> bool { app.bots.refreshing_in.lock().unwrap_or_else(|p| p.into_inner()).contains(&b.workspace) || file_behind(app, b) }
/// … of bot `b` alone, whatever a look under way writes for the others (botaccount.rs `drive_engine`).
pub(crate) fn file_behind(app: &App, b: &Bot) -> bool { stale_list(app).iter().any(|s| s.id == b.id) }
/// The model and the effort chat `chat` of bot `b` was told last, on the bot's engine (`tell_chat`: once the settings file is written): its record's —
/// or, while the file is behind, those of the record the workspace got last, when the chat was there then.
pub(crate) fn told_last(app: &App, b: &Bot, chat: &str) -> (String, String) {
    let was = stale_list(app).into_iter().find(|s| s.id == b.id).and_then(|s| s.was).filter(|w| w.agent == b.agent && (w.chat_session.as_deref() == Some(chat) || w.threads.iter().any(|t| t.session == chat)));
    let b = was.as_ref().unwrap_or(b);
    (b.model.clone(), b.effort.clone())
}
/// The bot's file is up to date: its mark goes, with the record the workspace had before (None — it was not stale).
fn stale_take(app: &App, id: &str) -> Option<Stale> {
    let _one = app.bots.list.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = stale_list(app);
    let i = all.iter().position(|s| s.id == id)?;
    let s = all.remove(i);
    stale_store(app, all);
    Some(s)
}

/// The price table each bot's settings file was last written from, by its hash (kv): bot id → hash.
const PRICES_KEY: &str = "bots_prices";

/// A price table as the files carry it (`prices_body`), by its hash: what is not a price — a row without one, the window
/// of a model, the day of a sync — changes no file.
fn prices_hash(prices: &Value, requests: bool) -> String { content_hash(format!("{}\n{}", if requests { FILE_FORM } else { FILE_FORM_UNREAD }, prices_body(prices)).as_bytes()) }
/// What a settings file carries beyond the record and the table, by the service that writes it, as a part of the hash of the table it was written from
/// (`prices_hash`): a service that writes more (`requests`, the owner's switches of the bot's requests; `threads` among them; `quiet_mark`) has every file written
/// before it behind — the hub's look writes them anew (`refresh_stale`), and the bots of before get what is new with no edit of their records.
const FILE_FORM: &str = "requests-3 quiet-1";
/// The form of a file written while the core does not pass the route of the requests (no `requests`): a change of the core's
/// word has every file behind, and the hub's look writes them anew (botrequests.rs `core_said`).
const FILE_FORM_UNREAD: &str = "requests-0 quiet-1";

fn prices_written(app: &App) -> Map<String, Value> { app.store.kv_or_default(PRICES_KEY) }

/// A bot's settings file has been written from the table with this hash (`write_settings`); None — the bot is gone. The
/// hash is remembered after the write and for that file alone: what is remembered never runs ahead of what a workspace
/// has, so a table that changed while a file was on its way is not taken for written. A store that refuses it leaves the
/// file behind the table for the next look, which writes it once more.
fn prices_note(app: &App, id: &str, hash: Option<&str>) {
    let _one = app.bots.list.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = prices_written(app);
    if all.get(id).and_then(|h| h.as_str()) == hash { return }
    match hash { Some(h) => { all.insert(id.to_string(), json!(h)); } None => { all.remove(id); } }
    if let Err(e) = app.store.put_kv(PRICES_KEY, &Value::Object(all)) { tracing::warn!("the mark about the price table in the settings of bot {id} was not saved — the next look writes its file once more: {e:#}"); }
}

/// The files carry the price table (`settings_file`), and the table changes with no bot's record changing: the owner's
/// edit, a sync with the source — or a service that wrote no prices before. The bots whose file is behind the table: it
/// was written from another one, or from none. The hub's look writes them (`refresh_stale`) — where the workspace runs,
/// and as soon as it runs where it does not; nothing is marked for it: a bot stays behind until its file is written.
fn prices_behind(app: &App) -> Vec<Bot> {
    let now = prices_hash(crate::api::settings_value(app).get("prices").unwrap_or(&Value::Null), crate::botrequests::core_passes(app));
    let written = prices_written(app);
    // a list of bots that cannot be read: nothing to write now, the next look tries again
    load(app).unwrap_or_default().into_iter().filter(|b| written.get(&b.id).and_then(|h| h.as_str()) != Some(now.as_str())).collect()
}

/// Write the settings file of every stale bot whose workspace is among `running`, each under the bot's own lock, from its
/// record as it is then, and tell its chat what changed since the record the workspace had (`tell_chat`, as a save does).
/// A list the store refused before is stored first. A bot that is gone leaves the list (its file is `clear_gone`'s); a
/// write that fails stays for the next look. Then the files that are behind the price table (`prices_behind`), under the
/// same lock: an edit of the bot under way — its record saved, its file not yet written — is waited for, and has written
/// the table itself by then. No record changed there, so no chat is told anything and no mark of a stale file is
/// touched: what an edit has to tell its chat stays the edit's. How many were written.
pub async fn refresh_stale(app: &App, running: &HashSet<String>) -> usize {
    {
        let _one = app.bots.list.lock().unwrap_or_else(|p| p.into_inner());
        let unsaved = app.bots.stale_unsaved.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(all) = unsaved { stale_store(app, all); }
    }
    let mut done = 0;
    for s in stale_list(app) {
        let Ok(all) = load(app) else { return done };
        let Some(b) = all.into_iter().find(|b| b.id == s.id) else { stale_take(app, &s.id); continue };
        if !running.contains(&b.workspace) { continue }
        let lock = app.bots.of(&s.id);
        let _one = lock.lock().await;
        let Ok(b) = find(app, &s.id) else { continue };
        // (the mark of an edit that was writing the file itself: gone with it)
        if !file_behind(app, &b) { continue }
        match write_settings(app, &b).await {
            Ok(()) => {
                done += 1;
                tracing::info!("bot “{}” ({}): the settings saved while {} was stopped are written to the workspace", b.name, b.id, b.workspace);
                if let Some(was) = stale_take(app, &b.id).and_then(|s| s.was) { tell_chat(app, &was, &b).await; }
            }
            Err(ApiError(_, e)) => tracing::info!("bot “{}” ({}): the settings were not written to {} yet: {e}", b.name, b.id, b.workspace),
        }
    }
    for b in prices_behind(app) {
        if !running.contains(&b.workspace) { continue }
        let lock = app.bots.of(&b.id);
        let _one = lock.lock().await;
        // while the lock was waited for: the bot's file was written with the table (an edit, an opening of its chat) — or
        // an edit left it stale, and then it is the stale files' to write, with what the chat is to be told
        let Some(b) = prices_behind(app).into_iter().find(|x| x.id == b.id) else { continue };
        if stale_list(app).iter().any(|s| s.id == b.id) { continue }
        match write_settings(app, &b).await {
            Ok(()) => { done += 1; tracing::info!("bot “{}” ({}): the price table has changed — the settings file in {} is written anew", b.name, b.id, b.workspace); }
            Err(ApiError(_, e)) => tracing::info!("bot “{}” ({}): the settings with the new price table were not written to {} yet: {e}", b.name, b.id, b.workspace),
        }
    }
    done
}

/// The settings file of bot `id` written now from its record as it is, under the bot's lock — taken only when it is free: busy (an
/// edit, an open, a look under way), the file is not written now and the caller tries again later. A mark of a stale file goes with it,
/// its chat told what changed since, as the hub's look does (`refresh_stale`). Whether it is written (botthreads.rs `resolve`: an open
/// cut by a restart between the record and the file has no mark that says the file is behind — the outcome goes once a file names the
/// conversation).
pub(crate) async fn write_now(app: &App, id: &str) -> bool {
    let lock = app.bots.of(id);
    let Ok(_one) = lock.try_lock() else { return false };
    let Ok(b) = find(app, id) else { return false };
    if let Err(ApiError(_, e)) = write_settings(app, &b).await { tracing::info!("bot “{}” ({}): the settings were not written to {} yet: {e}", b.name, b.id, b.workspace); return false }
    if let Some(was) = stale_take(app, &b.id).and_then(|s| s.was) { tell_chat(app, &was, &b).await; }
    true
}

/// A look at the stale files under way: the flag goes down however the look ends — a panic, a cancelled task included.
struct Looking(Arc<App>);
impl Drop for Looking { fn drop(&mut self) { self.0.bots.refreshing_in.lock().unwrap_or_else(|p| p.into_inner()).clear(); self.0.bots.refreshing.store(false, std::sync::atomic::Ordering::SeqCst); } }

/// The hub's look at the projects (hub.rs, every 30 s and whenever the memory state of a workspace changes) found these
/// running: the stale settings files among them are written, and those behind the price table (`prices_behind`) — one
/// look at a time, in the background. And a workspace seen running anew has the files of its bots on any installed engine laid
/// again from its catalog read now (`expand`): its catalog may have changed while it was stopped.
pub fn on_running(app: &Arc<App>, running: &[String]) {
    {
        let mut seen = app.bots.expanded.lock().unwrap_or_else(|p| p.into_inner());
        seen.retain(|w| running.contains(w));
        let anew: Vec<String> = running.iter().filter(|w| seen.insert((*w).clone())).cloned().collect();
        drop(seen);
        // (a stopped workspace's catalog is not kept: the one read while it ran may not be its catalog when it runs again)
        app.bots.catalogs.lock().unwrap_or_else(|p| p.into_inner()).retain(|w, _| running.contains(w));
        for ws in anew { expand_in(app, &ws); }
    }
    let behind = || prices_behind(app).iter().any(|b| running.contains(&b.workspace));
    if (stale_list(app).is_empty() && !behind()) || app.bots.refreshing.swap(true, std::sync::atomic::Ordering::SeqCst) { return }
    let (looking, running) = (Looking(app.clone()), running.iter().cloned().collect::<HashSet<String>>());
    // the workspaces it writes in: the bots there whose files are behind — their records, the price table. Not for the mark of a bot whose lock is
    // held: every edit marks its bot until it has written the file itself, and the messages to the other bots there would wait a minute for nothing
    let stale: HashSet<String> = stale_list(app).into_iter().map(|s| s.id).filter(|id| app.bots.of(id).try_lock().is_ok()).collect();
    let writes: HashSet<String> = load(app).unwrap_or_default().into_iter().filter(|b| stale.contains(&b.id)).map(|b| b.workspace).chain(prices_behind(app).into_iter().map(|b| b.workspace)).filter(|w| running.contains(w)).collect();
    *app.bots.refreshing_in.lock().unwrap_or_else(|p| p.into_inner()) = writes;
    tokio::spawn(async move {
        let n = refresh_stale(&looking.0, &running).await;
        if n > 0 { tracing::info!("bots' settings behind their records or the price table: written {n}"); }
        drop(looking);
    });
}

/// The engines' catalog of workspace `ws` has changed (hub.rs `take_in`: its `engines_v` moved — an engine installed or
/// removed there): the files of its bots on any installed engine are laid again (`expand`), and an engine installed later
/// becomes their workers' without the owner's doing. In the background: not on the path of the snapshot.
pub fn on_engines_changed(app: &Arc<App>, ws: &str) { expand_in(app, ws) }

/// `expand` in the background, where the workspace has a bot on any installed engine — unless a pass of it already waits for
/// the one under way (`Locks::expand_waiting`): that one reads the catalog after this change too. A list of bots that cannot be
/// read loses no change: the workspace is left to the next look at the running workspaces (`on_running`).
fn expand_in(app: &Arc<App>, ws: &str) {
    let Ok(all) = load(app) else { app.bots.expanded.lock().unwrap_or_else(|p| p.into_inner()).remove(ws); return };
    if !all.iter().any(|b| b.workspace == ws && b.worker_any) { return }
    if !app.bots.expand_waiting.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string()) { return }
    let (app, ws) = (app.clone(), ws.to_string());
    tokio::spawn(async move { let n = expand(&app, &ws).await; if n > 0 { tracing::info!("engine catalog of {ws}: the settings files of the bots with workers on any installed engine are written anew — {n}"); } });
}

/// The settings files of the bots of workspace `ws` on any installed engine, laid again from its catalog read now: each file
/// whose list of the workers' engines would change (`Locks::workers_written`) — or that this service has not written —, under
/// the bot's lock, from its record as it is then. One pass of a workspace at a time: the later one reads the later catalog and
/// writes after. A catalog that cannot be read, or cannot say where a worker runs (`says_workers`), writes nothing
/// — the files keep what they have — and leaves the workspace to the next look at the running workspaces (`on_running`). A
/// file behind its record is the stale files' look's to write, with what its chat is to be told (`refresh_stale`); a write
/// that fails marks the file stale, as an edit's failed write does. A list of bots that cannot be read leaves the workspace to
/// the next look too. How many were written.
async fn expand(app: &Arc<App>, ws: &str) -> usize {
    let pass = app.bots.expanding.lock().unwrap_or_else(|p| p.into_inner()).entry(ws.to_string()).or_default().clone();
    let _one = pass.lock().await;
    // (under way now: a change from here on has a pass wait for this one)
    app.bots.expand_waiting.lock().unwrap_or_else(|p| p.into_inner()).remove(ws);
    let unmark = || { app.bots.expanded.lock().unwrap_or_else(|p| p.into_inner()).remove(ws); };
    let list = match catalog(app, ws).await { Catalog::Read(list) if says_workers(&list) => list, _ => { unmark(); return 0 } };
    let Ok(all) = load(app) else { unmark(); return 0 };
    let mut done = 0;
    for id in all.into_iter().filter(|b| b.workspace == ws && b.worker_any).map(|b| b.id) {
        let lock = app.bots.of(&id);
        let _bot = lock.lock().await;
        // (gone meanwhile, or turned off — its edit wrote the file —, or behind its record)
        let Ok(b) = find(app, &id) else { continue };
        if !b.worker_any || stale_list(app).iter().any(|s| s.id == id) { continue }
        let Some(now) = workers_by_catalog(&b, Some(&list)) else { continue };
        if app.bots.workers_written.lock().unwrap_or_else(|p| p.into_inner()).get(&id) == Some(&now) { continue }
        match write_settings_laid(app, &b, Some(&now)).await {
            Ok(()) => done += 1,
            Err(ApiError(_, e)) => { stale_mark(app, &b); tracing::info!("bot “{}” ({}): the settings with the new engine catalog were not written to {ws} yet — they will be when possible: {e}", b.name, b.id); }
        }
    }
    done
}

/// The hub has subscribed to the adapter of workspace `ws` (hub.rs `subscribe_loop`: it answers — it has just started, or the
/// service has): the settings files of its bots that are behind their records are written now, not at the next base look
/// (`on_running`), and once none of them is behind, the adapter hears the settings of the workspace are fresh (`POST
/// /bots/fresh` of the core's `bots_op` → agentd `POST /v1/bots/fresh`): after its start it holds what its bots start by
/// themselves until then, two minutes at most — a pause put while the workspace was stopped holds from the first second
/// (agentd botpause.rs). An adapter that does not say it holds so (`bot_pause` below `FRESH_FROM`), or a core that does not
/// pass the route: nothing more is said. Whether the adapter heard it. And the files of its bots on any installed engine are
/// laid again from its catalog, in the background (`expand_in`): an adapter that came back — a new version of it among them —
/// may have another catalog, and its restart moves no `engines_v` (the time of a stamp file).
pub async fn on_subscribed(app: &Arc<App>, ws: &str) -> bool {
    expand_in(app, ws);
    // the core's verdict on the spending of the workspace first: one that changed while it was stopped goes with what is behind
    // (botspend.rs)
    crate::botspend::on_subscribed(app, ws).await;
    let running: HashSet<String> = [ws.to_string()].into_iter().collect();
    let n = refresh_stale(app, &running).await;
    if n > 0 { tracing::info!("settings of the bots of {ws} that were behind their records, written at the hub's subscription: {n}"); }
    // … and the new sign-ins its bots owe their open conversations, before the word: a conversation one of them starts by itself
    // then starts where it goes on (botaccount.rs; waited for a while at most)
    crate::botaccount::on_subscribed(app, ws).await;
    // (one still behind — its write did not go: the adapter waits for it, or for its time; so it does for a file that does not
    // carry the core's verdict kept: botspend.rs `behind`)
    let stale: HashSet<String> = stale_list(app).into_iter().map(|s| s.id).collect();
    if load(app).unwrap_or_default().iter().any(|b| b.workspace == ws && (stale.contains(&b.id) || crate::botspend::behind(app, b))) { return false }
    let Ok(health) = reachable(app, ws).await else { return false };
    if health.get("bot_pause").and_then(|v| v.as_u64()).unwrap_or(0) < crate::botpause::FRESH_FROM { return false }
    match crate::botitems::ask(app, reqwest::Method::POST, &format!("/projects/{ws}/bots/fresh"), Some(&json!({})), 4096).await {
        Ok(_) => true,
        Err((_, e)) => { tracing::info!("the adapter of {ws} did not hear that the bots' settings are fresh (it waits out its two minutes): {e}"); false }
    }
}

/// The bot's place in its workspace: the home with `SOUL.md` (the given personality, or an empty one where there is
/// none), `OWNER.md` and `MEMORY.md` (empty ones where there are none — a bot created again under an old name finds its
/// memory), and the settings agentd reads. Done at creation and whenever the chat is opened: a home removed by hand, or a
/// workspace back from an older snapshot, comes back whole.
async fn lay_out(app: &App, b: &Bot, soul: Option<&str>) -> Result<(), ApiError> {
    lay_home(app, b, soul).await?;
    write_settings(app, b).await
}
/// `lay_out` but the settings: the home and its texts made sure of — an open by the bot's request does it with no lock held, and the
/// settings are written under the lock from the record as it is then (botthreads.rs `open`).
pub(crate) async fn lay_home(app: &App, b: &Bot, soul: Option<&str>) -> Result<(), ApiError> {
    let ws = &b.workspace;
    let home = home_of(b)?;
    fs_mkdir(app, ws, &home).await?;
    let (soul_path, memory_path) = (format!("{home}/SOUL.md"), format!("{home}/MEMORY.md"));
    match soul {
        Some(s) => fs_write(app, ws, &soul_path, s.as_bytes().to_vec()).await?,
        None => if fs_read(app, ws, &soul_path).await?.is_none() { fs_write(app, ws, &soul_path, Vec::new()).await? },
    }
    for path in [format!("{home}/OWNER.md"), memory_path] { if fs_read(app, ws, &path).await?.is_none() { fs_write(app, ws, &path, Vec::new()).await?; } }
    Ok(())
}

/// `soul` or `memory` of a request: a text or nothing, within the limit.
fn take_text(fields: &mut Map<String, Value>, key: &str, what: &str) -> Result<Option<String>, ApiError> {
    match fields.remove(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.chars().count() > TEXT_LIMIT => Err(bad(said!("{what} must be {TEXT_LIMIT} characters at most"))),
        // control characters other than the line feed and the tab are dropped: a NUL in a file that becomes a part of the
        // chat's command line would refuse every start of the chat
        Some(Value::String(s)) => Ok(Some(s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())),
        Some(_) => Err(bad(said!("{what} must be text"))),
    }
}
fn object(v: Value) -> Result<Map<String, Value>, ApiError> {
    match v { Value::Object(m) => Ok(m), _ => Err(bad(said!("an object with the bot's fields is expected"))) }
}

// ---------- HTTP ----------

type R<T> = Result<Json<T>, ApiError>;

/// `GET /agents/api/bots`: the records, each with the core's verdict on the spending of its workspace when one is known
/// (`host_limit: {stop, reason, left?, at}`, botspend.rs `for_app` — not kept in the record), and what came of its last new
/// sign-in for its open conversations and of its last new engine for its main chat (`account_switch`, `engine_switch`, botaccount.rs —
/// not kept in the record either).
pub async fn list(State(app): State<Arc<App>>) -> R<Value> {
    let bots = load(&app)?;
    let mut out = serde_json::to_value(&bots).map_err(anyhow::Error::from)?;
    if let Some(all) = out.as_array_mut() { for (b, v) in bots.iter().zip(all.iter_mut()) {
        if let Some(h) = crate::botspend::for_app(&app, &b.workspace) { v["host_limit"] = h; }
        // … and what came of its last new sign-in for its open conversations (botaccount.rs `summary`)
        if let Some(s) = crate::botaccount::for_app(&app, &b.id) { v["account_switch"] = s; }
        // … and of its last new engine for its main chat (`EngineSwitch`)
        if let Some(s) = crate::botaccount::engine_for_app(&app, b) { v["engine_switch"] = s; }
        // … and its jobs: how many, when the next one runs (botjobs.rs)
        v["jobs"] = crate::botjobs::summary(&app, b);
    } }
    Ok(Json(json!({ "bots": out })))
}

/// `GET /agents/api/bots/left?workspace=…&name=…`: whether a bot made now under this name would find what one of before remembered — a
/// deleted bot leaves its home, and the next one of the same address takes it (`lay_home`). `{left: bool}`; the texts themselves are
/// not given. With templates the names repeat, so the form says it before the bot is made.
pub async fn left(State(app): State<Arc<App>>, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> R<Value> {
    let (ws, name) = (q.get("workspace").map(|s| s.trim()).unwrap_or(""), q.get("name").map(|s| s.trim()).unwrap_or(""));
    if slugify(name).is_empty() || name.chars().count() > NAME_MAX { return Ok(Json(json!({ "left": false }))) }
    let p = project(&app, ws).await?.ok_or_else(|| bad(said!("no such workspace: {}", quote(ws))))?;
    fit(ws, &p).map_err(bad)?;
    ready(&app, ws, &p).await?;
    let all = load(&app)?;
    let slugs: HashSet<&str> = all.iter().filter(|x| x.workspace == ws).map(|x| x.slug.as_str()).collect();
    let home = home_path(&unique_slug(name, "", &slugs));
    let mut left = false;
    for f in ["MEMORY.md", "OWNER.md"] { left = left || fs_read(&app, ws, &format!("{home}/{f}")).await?.is_some_and(|t| !t.trim().is_empty()); }
    // (… its open tasks, and its diary, which the next one's first sleep would sort into the memory: a bot made and removed in a day may
    // have left these alone)
    if !left { left = fs_read(&app, ws, &format!("{home}/items/items.json")).await?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v["items"].as_array().is_some_and(|a| !a.is_empty())); }
    if !left { left = fs_read(&app, ws, &format!("{home}/memory/diary/index.json")).await?.is_some_and(|t| t.trim().len() > 2); }
    Ok(Json(json!({ "left": left })))
}

/// `POST /agents/api/bots`: a bot from the owner's form. Beside the record's fields: `soul` — its personality; `jobs` — the jobs it is
/// made with (a template's), each as `POST /bots/{id}/jobs` takes it, at most `botjobs::NEW_JOBS`. They are checked before anything is
/// made, and saved after the bot's home is there; one that is not saved takes the bot back.
pub async fn create(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Result<(StatusCode, Json<Bot>), Refusal> {
    let mut fields = object(body)?;
    let jobs = fields.remove("jobs");
    let soul = take_text(&mut fields, "soul", t!("the personality (SOUL.md)")).map_err(|e| Refusal(e, Some("soul")))?;
    for k in ["id", "slug", "home", "chat_session", "threads", "threads_seq", "created_at", "updated_at", "paused", "paused_at", "paused_by"] { fields.remove(k); }
    if let Some(m) = fields.get("memory").cloned().filter(|m| !m.is_null()) { fields.insert("memory".into(), memory_patch(&Value::Null, &m)?); } else { fields.remove("memory"); }
    // (a new bot may write to the other conversations of its workspace unless the request says `write`)
    if let Some(a) = fields.get("access").cloned().filter(|a| !a.is_null()) { fields.insert("access".into(), access_patch(&new_access(), &a)?); } else { fields.insert("access".into(), new_access()); }
    if let Some(r) = fields.get("requests_allowed").cloned().filter(|r| !r.is_null()) { fields.insert("requests_allowed".into(), requests_patch(&Value::Null, &r)?); } else { fields.remove("requests_allowed"); }
    // a new bot's workers run on any installed engine — unless it says otherwise, or names the engines of its workers: a client
    // of before chose a list
    let names_engines = fields.get("worker_engines").is_some_and(|v| !v.is_null());
    match fields.get("worker_any") {
        None | Some(Value::Null) => { fields.insert("worker_any".into(), json!(!names_engines)); }
        Some(Value::Bool(_)) => {}
        Some(_) => return Err(Refusal(bad(ANY_NOT_BOOL), Some("worker_any"))),
    }
    // a new bot that names no mode gets hands (a record that names none stays the dispatcher it was: `d_mode`)
    if fields.get("mode").map(|m| m.is_null() || m.as_str().map(|s| s.trim().is_empty()).unwrap_or(false)).unwrap_or(true) { fields.insert("mode".into(), json!(NEW_MODE)); }
    // … and no limit of money: each of its budgets — of a worker's task, of a conversation, of the day — unless the request names
    // it (a record that names none reads as before: `d_task`, `d_day`, no limit of a conversation)
    for k in BUDGETS { if fields.get(k).map(|v| v.is_null()).unwrap_or(true) { fields.insert(k.into(), json!(NEW_BUDGET)); } }
    let mut b: Bot = serde_json::from_value(Value::Object(fields)).map_err(ApiError::from)?;
    b.workspace = b.workspace.trim().to_string();
    let workspace = |e: ApiError| Refusal(e, Some("workspace"));
    if b.workspace.is_empty() { return Err(workspace(bad(said!("the bot has no workspace")))) }
    check(&mut b, &pictures(&app))?;
    let p = project(&app, &b.workspace).await?.ok_or_else(|| workspace(bad(said!("no such workspace: {}", quote(&b.workspace)))))?;
    fit(&b.workspace, &p).map_err(|e| workspace(bad(e)))?;
    ready(&app, &b.workspace, &p).await?;
    let cat = catalog(&app, &b.workspace).await;
    fit_engine(&b, None, &cat)?;
    // the engines of its workers: its chat's, unless it names them — on any installed engine, the order's first
    if b.worker_engines.is_none() { b.worker_engines = Some(vec![b.agent.clone()]); }
    fit_workers(&b, None, &cat)?;
    let jobs = crate::botjobs::new_ones(&app, &b, jobs.as_ref()).map_err(|e| Refusal(e, Some("jobs")))?;
    // The record is taken first — the name and the slug are claimed in the same step that checks them — and the files are
    // laid out after; a workspace that refuses them takes the record back.
    let t = now();
    let b = mutate_with(&app, |all| {
        if name_taken(all, &b.workspace, &b.name, "") { return Err(Refusal(ApiError(StatusCode::CONFLICT, said!("the bot “{}” already exists in {}", b.name, b.workspace).into()), Some("name"))) }
        let mut id = new_id();
        while all.iter().any(|x| x.id == id) { id = new_id(); }
        let slugs: HashSet<&str> = all.iter().filter(|x| x.workspace == b.workspace).map(|x| x.slug.as_str()).collect();
        b.slug = unique_slug(&b.name, &id, &slugs);
        b.id = id; b.home = home_path(&b.slug); b.chat_session = None; b.created_at = t; b.updated_at = t;
        all.push(b.clone());
        Ok(b)
    })?;
    // The apps hear of the bot the moment its record is taken (`mutate`), and may ask for it at once — its chat, an
    // edit. Whatever is asked of it waits under the bot's lock until its home is laid out or the record is taken back:
    // a chat opened meanwhile would lay the home out a second time, and its settings — which name the chat — could be
    // written over by the ones written here, which name none.
    let lock = app.bots.of(&b.id);
    let _one = lock.lock().await;
    let made = match lay_out(&app, &b, soul.as_deref()).await { Ok(()) => crate::botjobs::add_new(&app, &b, &jobs), Err(e) => Err(e) };
    if let Err(e) = made {
        // (the settings file agentd reads goes too, if it is there already — at once, or when the workspace runs again)
        let file = async { fs_remove(&app, &b.workspace, &settings_path(&b.id)?).await };
        if file.await.is_err() { gone_change(&app, |all| { let g = Gone { workspace: b.workspace.clone(), id: b.id.clone() }; if !all.contains(&g) { all.push(g); } }); }
        let taken_back = mutate(&app, |all| { all.retain(|x| x.id != b.id); Ok(()) });
        app.bots.forget(&b.id);
        if let Err(ApiError(_, w)) = taken_back { tracing::error!("bot “{}” ({}) was not created, but its record was not removed: {w}", b.name, b.id); }
        return Err(e.into());
    }
    // (a home of before may hold the list of the jobs of the bot that lived in it: this one has none, and the list says so)
    if jobs.is_empty() && matches!(fs_read(&app, &b.workspace, &format!("{}/jobs.json", b.home)).await, Ok(Some(_))) { crate::botjobs::copy_later(&app, &b.id); }
    tracing::info!("bot “{}” ({}) created in {}, its home is {}", b.name, b.id, b.workspace, b.home);
    Ok((StatusCode::CREATED, Json(b)))
}

/// The edit of the owner's form, its record alone (tests): the route answers with what came of a new sign-in too
/// (`botaccount::update`).
#[cfg(test)]
pub async fn update(state: State<Arc<App>>, path: Path<String>, patch: Json<Value>) -> Result<Json<Bot>, Refusal> { edit(state, path, patch).await.map(|(b, _)| b) }

/// The fields of a bot's record its main chat's engine goes with (botaccount.rs `order_engine`): an edit that names one of them has a main
/// chat that is not on the bot's engine yet asked again.
const ENGINE_FIELDS: [&str; 5] = ["agent", "model", "effort", "account", "mode"];

/// The edit of the owner's form (`PUT /bots/{id}`, the route is `botaccount::update`): the record as it is saved, and what came of the
/// edit's sign-in and engine for the conversations the bot has open (botaccount.rs `Said`: none — the edit names none, or the one it has
/// with nothing owed). A new engine keeps the bot's chats: the main chat goes there with its next message, the ones open next to it stay on
/// theirs. The record, its settings file and the orders under the bot's lock; the switches outside it.
pub(crate) async fn edit(State(app): State<Arc<App>>, Path(id): Path<String>, Json(patch): Json<Value>) -> Result<(Json<Bot>, crate::botaccount::Said), Refusal> {
    let mut fields = object(patch)?;
    // the limit of an edit is agentd's (within it, or shorter than the text was)
    let soul = match fields.remove("soul") { None | Some(Value::Null) => None, v => Some(text_in(v.as_ref(), t!("the personality (SOUL.md)")).map_err(|e| Refusal(e, Some("soul")))?) };
    // (the edit names a sign-in: a new one is ordered for the open conversations, the same one drives what is owed of it)
    let names_account = fields.contains_key("account");
    // (… and an engine, or what goes with it: the main chat's)
    let names_engine = ENGINE_FIELDS.iter().any(|k| fields.contains_key(*k));
    let first = find(&app, &id)?;
    // the engine, the mode and the engines of the workers are judged by the workspace's catalog: read only when the edit names one
    // of them — or `worker_any` (not judged: `fit_workers`; turned on, its file is laid from this reading at once, `kept_catalog`).
    // Read before the bot's lock is taken (up to `CATALOG_WAIT`): a pause or the core's stop of the spending of this bot does not
    // wait behind it, and a bot's workspace never changes. An edit the checks below refuse for its shape alone reads none, as before
    let shape = |w: &Bot| ["workspace", "slug"].iter().zip([&w.workspace, &w.slug]).all(|(k, have)| fields.get(*k).is_none_or(|v| v.as_str().map(str::trim) == Some(have.as_str())))
        && !fields.get("worker_engines").is_some_and(|v| v.is_null()) && !fields.get("worker_any").is_some_and(|v| !v.is_boolean());
    let cat = if shape(&first) && ["agent", "mode", "worker_engines", "worker_any"].iter().any(|k| fields.contains_key(*k)) { catalog(&app, &first.workspace).await } else { Catalog::Unread(t!("not needed").into()) };
    // … and so are the engines of the chats open next to the main one, for a change to "dispatcher"
    let elsewhere = if fields.get("mode").and_then(|m| m.as_str()).map(str::trim) == Some("dispatcher") && first.mode != "dispatcher" { undispatchable(&app, &first).await } else { None };
    let lock = app.bots.of(&id);
    let one = lock.lock().await;
    let cur = find(&app, &id)?;
    // (an edit that takes the bot back to the engine its main chat has not left: botaccount.rs `way_back`)
    let back = fields.get("agent").and_then(|a| a.as_str()).and_then(|to| crate::botaccount::way_back(&app, &cur, to.trim()));
    for (k, have, why) in [("workspace", &cur.workspace, t!("the bot's workspace cannot be changed")), ("slug", &cur.slug, t!("the address of the bot's home cannot be changed, even with a new name"))] {
        if let Some(v) = fields.get(k) { if v.as_str().map(str::trim) != Some(have.as_str()) { return Err(Refusal(bad(why), Some(k))) } }
    }
    // a new personality is a file of the workspace: with the workspace stopped nothing is changed at all
    if soul.is_some() { reachable(&app, &cur.workspace).await?; }
    // the engines of the workers are a list: a record that has one keeps one (a record of before has none until it is given)
    if fields.get("worker_engines").is_some_and(|v| v.is_null()) { return Err(Refusal(bad(said!("the workers' engines must be a list: {}", WORKER_ENGINES.join(", "))), Some("worker_engines"))) }
    // "any installed engine" is a yes or a no
    if fields.get("worker_any").is_some_and(|v| !v.is_boolean()) { return Err(Refusal(bad(ANY_NOT_BOOL), Some("worker_any"))) }
    let pics = pictures(&app);
    let next = mutate_with(&app, |all| {
        let i = all.iter().position(|x| x.id == id).ok_or_else(not_found)?;
        let mut v = serde_json::to_value(&all[i]).map_err(|e| ApiError::from(anyhow::Error::from(e)))?;
        for (k, val) in &fields {
            if k == "memory" { v["memory"] = memory_patch(&v["memory"], val)?; }
            else if k == "access" { v["access"] = access_patch(&v["access"], val)?; }
            else if k == "requests_allowed" { v["requests_allowed"] = requests_patch(&v["requests_allowed"], val)?; }
            else if CHANGEABLE.contains(&k.as_str()) { v[k] = val.clone(); }
        }
        let mut next: Bot = serde_json::from_value(v).map_err(ApiError::from)?;
        check(&mut next, &pics)?;
        // the names of the former engine's models and efforts are nobody's on another: what the edit does not name anew goes — the workers'
        // too, which no form shows (a worker on the bot's new engine would be started with a model of the old one), but for a bot of before
        // the engines of workers: its workers are on Claude Code whatever it runs on. An edit that takes the engine back has them come back:
        // the app sends of the record of before what differs, and what does not — the effort both engines have — would be lost by it
        if next.agent != all[i].agent {
            let had = back.clone().unwrap_or_default();
            let of_engine = next.worker_engines.is_some() || next.worker_any;
            for (k, x, had, goes) in [("model", &mut next.model, had.model, true), ("effort", &mut next.effort, had.effort, true), ("worker_model", &mut next.worker_model, had.worker_model, of_engine), ("worker_effort", &mut next.worker_effort, had.worker_effort, of_engine)] { if goes && !fields.contains_key(k) { *x = had; } }
        }
        // (the way back needs no catalog: a workspace stopped meanwhile does not keep the owner on a choice he takes back)
        let was = match (&back, &cat) { (Some(_), Catalog::Unread(_)) => Bot { agent: next.agent.clone(), ..all[i].clone() }, _ => all[i].clone() };
        fit_engine(&next, Some(&was), &cat)?;
        // a chat open next to the main one stays on its engine, and one that is not Claude Code runs no dispatcher: its every start would be
        // refused (agentd bots.rs `check_mode_in`) with its messages in the queue. The main chat goes where the bot goes
        if let Some((sid, why)) = elsewhere.as_ref().filter(|(sid, _)| next.mode == "dispatcher" && all[i].mode != "dispatcher" && next.threads.iter().any(|t| t.session == *sid)) { tracing::debug!("bot {id}: the mode was not changed because of chat {sid}"); return Err(Unfit::of("mode", why.clone()).into()) }
        fit_workers(&next, Some(&all[i]), &cat)?;
        if name_taken(all, &next.workspace, &next.name, &next.id) { return Err(Refusal(ApiError(StatusCode::CONFLICT, said!("the bot “{}” already exists in {}", next.name, next.workspace).into()), Some("name"))) }
        if next.agent != all[i].agent { tracing::info!("bot “{}” ({}): engine {} → {}; the main chat goes there with its next message, chats open next to it on their former engines: {}", next.name, next.id, all[i].agent, next.agent, next.threads.len()); }
        next.updated_at = now();
        all[i] = next.clone();
        Ok(next)
    })?;
    // the file is behind the record from here until it is written (`STALE_KEY`): marked before anything is ordered or waited for
    stale_mark(&app, &cur);
    // a new engine is ordered for the main chat, a new sign-in for the conversations open now, with the record — they are switched outside
    // the bot's lock (botaccount.rs: the debt of the switch). The order of an engine carries the main chat's sign-in; the chats next to it
    // keep theirs under a bot that goes to another engine, and take the bot's when it comes back to theirs
    let engine_ordered = crate::botaccount::order_engine(&app, &cur, &next, names_engine);
    let ordered = next.account != cur.account || next.agent != cur.agent;
    if ordered { crate::botaccount::order(&app, &cur, &next, engine_ordered || crate::botaccount::comes_back(&app, &next)); }
    // The settings agentd reads are rewritten while the workspace runs; for a stopped one the file stays marked stale and is
    // written as soon as the hub sees the workspace run (`on_running`, ~30 s after its start), not only when the chat is
    // opened — a narrowed access must not wait for that.
    if matches!(project(&app, &next.workspace).await, Ok(Some(p)) if running(&p)) {
        if let Err(ApiError(_, e)) = write_settings(&app, &next).await { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the bot's settings are saved, but were not written to the workspace: {e}").into()).into()) }
        // the chat hears of what changed since the record the workspace had — an earlier edit saved while it was stopped too
        let was = stale_take(&app, &next.id).and_then(|s| s.was).unwrap_or_else(|| cur.clone());
        // (… and before a new engine: the chats stay on the former one, or come back to it, and a model of it is told to them no more)
        let was = if next.agent != cur.agent { tell_chat(&app, &was, &cur).await; cur.clone() } else { was };
        tell_chat(&app, &was, &next).await;
    }
    // a new personality is the owner's edit of a text: agentd writes it, with history (after the settings, which name the bot)
    if let Some(s) = &soul {
        let wrote = async { fs_mkdir(&app, &next.workspace, &home_of(&next)?).await?; agentd_bot(&app, &next, reqwest::Method::PUT, "texts/soul", Some(&json!({ "text": s, "by": "owner" }))).await }.await;
        if let Err(ApiError(_, e)) = wrote { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the bot's settings are saved, but the personality was not written: {e}").into()).into()) }
    }
    drop(one);
    // what the bot owes of its engine and its sign-in: driven outside its lock, in a task of its own; the answer waits for it a while at
    // most (botaccount.rs `after_edit`)
    let mut said = crate::botaccount::after_edit(&app, &next.id, names_account.then_some(ordered), names_engine.then_some(engine_ordered)).await;
    if next.agent != cur.agent && next.chat_session.is_none() { said.engine = Some(crate::botaccount::no_chat_yet(&cur, &next)); }
    Ok((Json(next), said))
}

/// The first chat open next to the main chat of bot `b` that runs no dispatcher — one on another engine than Claude Code, unless the owner is
/// taking it there —, and the owner's words of it: by its record in the hub's snapshot, or, with none of its workspace yet, by the core's
/// list. None — there is none, or the workspace is stopped and nothing says what they are on: the edit goes on as it did, and a chat that
/// cannot start says why itself.
async fn undispatchable(app: &App, b: &Bot) -> Option<(String, String)> {
    if b.threads.is_empty() { return None }
    let listed = if app.hub.listening(&b.workspace) || !runs(app, &b.workspace).await { Value::Null } else { app.core_get(&format!("/projects/{}/sessions", b.workspace)).await.unwrap_or_default() };
    // (a room's chat goes over to the bot's engine by itself, before its next turn: roomrun.rs)
    b.threads.iter().filter(|t| !t.is_room()).find_map(|t| {
        let r = app.hub.record_of(&b.workspace, &t.session).or_else(|| listed.as_array()?.iter().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(t.session.as_str())).cloned())?;
        let engine = |v: Option<&Value>| v.and_then(|a| a.as_str()).map(str::to_string);
        let on = engine(r.get("agent")).filter(|on| !known_modes(on).iter().any(|m| m == "dispatcher"))?;
        if engine(r.pointer("/engine_next/agent")).is_some_and(|next| known_modes(&next).iter().any(|m| m == "dispatcher")) { return None }
        let title = crate::botinbox::chat_title(app, b, &t.session).unwrap_or_else(|| t.session.chars().take(8).collect());
        Some((t.session.clone(), t!("Only Claude Code has the “dispatcher” mode, and the chat “{title}” runs on the engine {}: move it to Claude Code or close it, then change the mode.", crate::botitems::line(engine_title(&on), 40))))
    })
}

/// A change of the bot's record that is no edit of the owner's form — its pause (botpause.rs) —, the bot's lock held by the
/// caller: `f` changes the record (true — it changed), saved (the apps hear of it: `mutate`), and its settings file written
/// as an edit writes it (`update`) — now while the workspace runs, marked stale and written once it runs otherwise
/// (`on_running`); a write that does not go now is the stale mark's to make good. The record, and whether its file is
/// written now.
pub(crate) async fn save_and_write(app: &App, id: &str, f: impl FnOnce(&mut Bot) -> bool) -> Result<(Bot, bool), ApiError> {
    let cur = find(app, id)?;
    let next = mutate(app, |all| { let b = all.iter_mut().find(|x| x.id == id).ok_or_else(not_found)?; if f(b) { b.updated_at = now(); } Ok(b.clone()) })?;
    stale_mark(app, &cur);
    if matches!(project(app, &next.workspace).await, Ok(Some(p)) if running(&p)) {
        match write_settings(app, &next).await {
            Ok(()) => { if let Some(was) = stale_take(app, &next.id).and_then(|s| s.was) { tell_chat(app, &was, &next).await; } return Ok((next, true)) }
            Err(ApiError(_, e)) => tracing::warn!("bot “{}” ({}): the settings were not written to {} — they will be when possible: {e}", next.name, next.id, next.workspace),
        }
    }
    Ok((next, false))
}

/// The settings file of bot `b` written anew from its record as it is, no change of the record — for a verdict of the core on the
/// spending of its workspace (botspend.rs), the bot's lock held by the caller: nothing saved, no list of the bots rewritten for
/// none. A file that was behind its record is made good by it as by the look at the stale files (`refresh_stale`): its mark
/// goes, and its chat hears what changed since the record the workspace had. A write that does not go is the caller's to try
/// again (botspend.rs keeps what each file carries): nothing is marked.
pub(crate) async fn write_again(app: &App, b: &Bot) -> Result<(), ApiError> {
    write_settings(app, b).await?;
    if let Some(was) = stale_take(app, &b.id).and_then(|s| s.was) { tell_chat(app, &was, b).await; }
    Ok(())
}

/// What of an edit the bot's conversations have to hear of now, while they run (best effort: a conversation that is not there, or a core that
/// refuses, changes nothing in the edit itself) — the common chat and every conversation open next to it: each is the same bot. A new mode — the
/// conversation is put into the permission mode that asks: for a bot switched to dispatcher agentd closes a terminal open on it and stops a
/// process started as full, and either way the process is started anew under the new mode before its next turn (agentd `prompt_as`). That is
/// Claude Code's: on another engine a bot has hands alone, and its process is raised to them when it starts — told the asking mode, a chat in a
/// turn there would ask from its next one on, though the bot is as full as it was. A new model or effort is set on the conversation the way the
/// owner would set it — on those on the bot's engine alone: a chat may be on another, and a model of one is no model of the other. With a new
/// engine the main chat has them with its order (botaccount.rs `order_engine`) — also while one that brings it back has not come through
/// (`comes_back`) —, and the others stay as they are. But a chat whose engine the bot has come back to is told what differs from what it was told
/// there last (`runs_with`): it gets the bot's sign-in too, and that may not serve the model it has. A new account is not told here: the edit
/// orders it for them, and it is switched outside the bot's lock (botaccount.rs: the debt of the switch — a file behind its record orders none). A
/// new place is for the next conversation: one that exists keeps its directory.
async fn tell_chat(app: &App, was: &Bot, now: &Bot) {
    // a conversation begun after `was` (a new engine, started anew, opened since) began with the record as it is now:
    // nothing to tell it
    let had = |s: &str| was.chat_session.as_deref() == Some(s) || was.threads.iter().any(|t| t.session == s);
    let (mode, order) = (now.mode != was.mode, crate::botaccount::order_of(app, &now.id));
    // what a chat has on the bot's engine where that is not the bot's model and effort: as the orders keep it, or as `was` names it
    let kept = |s: &str| crate::botaccount::runs_with(order.as_ref(), now, s);
    let other = |(m, e): &(String, String)| (m, e) != (&now.model, &now.effort);
    let news = |s: &str| kept(s).filter(other).or_else(|| (now.agent == was.agent).then(|| (was.model.clone(), was.effort.clone())).filter(other));
    let told: Vec<(&str, Option<(String, String)>)> = now.chat_session.iter().map(String::as_str).chain(now.threads.iter().map(|t| t.session.as_str())).filter(|s| crate::ids::plain_id(s) && had(s)).map(|s| (s, news(s))).filter(|(_, model)| mode || model.is_some()).collect();
    if told.is_empty() { return }
    let back = crate::botaccount::comes_back(app, now);
    for (chat, model) in told {
        let on = engine_of(app, now, chat).await;
        if mode && on.as_deref().is_none_or(|on| on == "claude") { tell(app, now, chat, "mode", json!({ "mode": "default" })).await; }
        // (nobody says what it is on: by the orders it is there; else an adapter that changes engines refuses a model of another one by the word
        // that goes with it, one of before would set it, and the chat's next turn would fail)
        let there = on.map_or_else(|| kept(chat).is_some() || crate::botadapter::of(app, &now.workspace)["engine_switch"].as_u64().unwrap_or(0) >= 1, |on| on == now.agent);
        let Some((m, e)) = model.filter(|_| there && !(back && now.chat_session.as_deref() == Some(chat))) else { continue };
        if tell_engine(app, now, chat, Some((&m, &e))).await { crate::botaccount::took_model(app, now, chat); }
    }
}
/// The engine chat `chat` of bot `b` is on: by its record at the hub; with none (no snapshot of the workspace yet) the bot's — unless the bot
/// went to another with that chat open (botaccount.rs `may_be_elsewhere`): then as the core reads the record now. None — nobody says.
async fn engine_of(app: &App, b: &Bot, chat: &str) -> Option<String> {
    let agent = |v: Option<&Value>| v.and_then(|a| a.as_str()).map(str::to_string);
    if let Some(on) = app.hub.record_of(&b.workspace, chat).and_then(|r| agent(r.get("agent"))) { return Some(on) }
    if !crate::botaccount::may_be_elsewhere(app, b, chat) { return Some(b.agent.clone()) }
    agent(app.core_get(&format!("/projects/{}/sessions/{chat}", b.workspace)).await.ok()?.pointer("/info/agent"))
}
/// The model and the effort of bot `b` set on its conversation `chat` where they are not those of `was` (None — not known: both). `agent` —
/// the engine they are of: a chat that has gone to another meanwhile refuses them (agentd; one of before reads no such word). Whether the chat has
/// taken all it was told.
pub(crate) async fn tell_engine(app: &App, b: &Bot, chat: &str, was: Option<(&str, &str)>) -> bool {
    let or_null = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
    let model = was.is_some_and(|(model, _)| model == b.model) || tell(app, b, chat, "model", json!({ "model": or_null(&b.model), "agent": b.agent })).await;
    let effort = was.is_some_and(|(_, effort)| effort == b.effort) || tell(app, b, chat, "effort", json!({ "effort": or_null(&b.effort), "agent": b.agent })).await;
    model && effort
}
async fn tell(app: &App, b: &Bot, chat: &str, what: &str, body: Value) -> bool {
    app.core_post(&format!("/projects/{}/sessions/{chat}/{what}", b.workspace), &body).await.inspect_err(|e| tracing::info!("bot “{}” ({}): the edit “{what}” did not reach the chat: {e:#}", b.name, b.id)).is_ok()
}

// ---------- settings files of deleted bots that could not be removed ----------

const GONE_KEY: &str = "bots_gone";
/// Tried again this often.
const GONE_EVERY: Duration = Duration::from_secs(600);

/// The settings file of a deleted bot still lying in a workspace that was stopped (or did not answer) at the deletion.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Gone { workspace: String, id: String }

fn gone_list(app: &App) -> Vec<Gone> { app.store.kv_or_default(GONE_KEY) }
fn gone_change(app: &App, f: impl FnOnce(&mut Vec<Gone>)) {
    let _one = app.bots.list.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = gone_list(app);
    let before = all.clone();
    f(&mut all);
    if all != before { if let Ok(v) = serde_json::to_value(&all) { if let Err(e) = app.store.put_kv(GONE_KEY, &v) { tracing::warn!("the list of the bots' settings not removed yet was not saved: {e:#}"); } } }
}

/// Remove what is left of deleted bots in the workspaces that run now. For agentd a conversation with the bot's tag and
/// the settings file next to it is a living bot — it would go on starting workers — so the file must not outlive the bot
/// for longer than its workspace stays stopped. A project that is gone took the file with it.
pub async fn clear_gone(app: &App) -> usize {
    let mut cleared = 0;
    for g in gone_list(app) {
        let done = match project(app, &g.workspace).await {
            Ok(None) => true,
            Ok(Some(p)) if running(&p) => match settings_path(&g.id) { Ok(path) => fs_remove(app, &g.workspace, &path).await.is_ok(), Err(_) => true },
            _ => false,
        };
        if done { gone_change(app, |all| all.retain(|x| x != &g)); cleared += 1; }
    }
    cleared
}

/// The record and the settings file go; the home with the memory stays in the workspace, and the bot's sessions stay
/// where they are — without the file agentd gives them neither the bot's tools nor its events. A workspace that is
/// stopped keeps the file for now: it is remembered and removed once the workspace runs (`clear_gone`).
pub async fn delete(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    find(&app, &id)?;
    let lock = app.bots.of(&id);
    let _one = lock.lock().await;
    let b = mutate(&app, |all| { let i = all.iter().position(|x| x.id == id).ok_or_else(not_found)?; Ok(all.remove(i)) })?;
    stale_take(&app, &b.id);
    prices_note(&app, &b.id, None);
    app.bots.workers_written.lock().unwrap_or_else(|p| p.into_inner()).remove(&b.id);
    crate::botspend::gone(&app, &b.id);
    // … and what it owes of a new sign-in (botaccount.rs)
    crate::botaccount::gone(&app, &b.id);
    // the copy of its items goes with the record (botitems.rs)
    crate::botitems::forget(&app, &b.id);
    crate::roomrun::bot_gone(&app, &b, chrono::Utc::now().timestamp_millis());
    // … his topics in the messengers are nobody's (msgrows.rs): what he owes there is said to be over
    let _ = app.store.tx(|c| crate::msgrows::bot_gone(c, &b.id));
    crate::msgrun::wake(&app);
    crate::botinbox::forget(&app, &b.id);
    // … his chats stay, with nobody in them: what they say is read (readmarks.rs)
    crate::readmarks::bot_gone(&app, &b);
    // … and its jobs with their runs (botjobs.rs)
    crate::botjobs::forget(&app, &b.id);
    let later = || gone_change(&app, |all| { let g = Gone { workspace: b.workspace.clone(), id: b.id.clone() }; if !all.contains(&g) { all.push(g); } });
    match project(&app, &b.workspace).await {
        Ok(Some(p)) if running(&p) => {
            // its chat stops first, while agentd still knows the bot by the file (best effort: the record and the file go
            // whatever it answers)
            retire(&app, &b).await;
            if let Err(ApiError(_, e)) = async { fs_remove(&app, &b.workspace, &settings_path(&b.id)?).await }.await { later(); tracing::warn!("bot “{}” ({}) is deleted, but its settings are still in {} — they will be removed later: {e}", b.name, b.id, b.workspace); }
        }
        Ok(None) => {}
        _ => { later(); tracing::info!("bot “{}” ({}) is deleted; {} is not running — the settings file in it will be removed once it starts", b.name, b.id, b.workspace); }
    }
    app.bots.forget(&id);
    tracing::info!("bot “{}” ({}) is deleted from {}", b.name, b.id, b.workspace);
    Ok(StatusCode::NO_CONTENT)
}

/// agentd stops the process of the bot's chat (`POST /v1/bots/{id}/retire`): the conversation stays, the workers stop by
/// themselves when their turn ends. A direct call, not `agentd_bot`: that one writes a missing settings file again — of a
/// bot that is being deleted. A refusal or a silence is only logged, and waited for no longer than `RETIRE_WAIT` (agentd
/// gives a stopping process 6 s): the deletion goes on.
async fn retire(app: &App, b: &Bot) {
    if !valid_workspace(&b.workspace) || !valid_id(&b.id) { return }
    let (path, body) = (format!("/projects/{}/bots/{}/retire", b.workspace, b.id), json!({}));
    match tokio::time::timeout(RETIRE_WAIT, app.core_call(reqwest::Method::POST, &path, Some(&body))).await {
        Ok(Ok(v)) => tracing::info!("bot “{}” ({}): on deletion the chat {} {}", b.name, b.id, v.get("chat").and_then(|c| c.as_str()).unwrap_or("—"), if v.get("stopped").and_then(|s| s.as_bool()).unwrap_or(false) { "was stopped" } else { "was not working or is open in a terminal" }),
        Ok(Err(e)) => tracing::warn!("bot “{}” ({}): the chat was not stopped on deletion — {e:#}", b.name, b.id),
        Err(_) => tracing::warn!("bot “{}” ({}): the chat was not stopped on deletion — agentd did not answer within {} s", b.name, b.id, RETIRE_WAIT.as_secs()),
    }
}
const RETIRE_WAIT: Duration = Duration::from_secs(20);

#[derive(Deserialize, Default)]
pub struct ChatBody { #[serde(default)] pub fresh: bool }

/// The bot's common chat: the home and the settings are made sure of, then the stored session is given back while
/// agentd still lists it (alive or not — the app resumes a stopped one when the owner writes); otherwise, or with
/// `fresh`, a new one is created and remembered.
pub async fn chat(State(app): State<Arc<App>>, Path(id): Path<String>, body: Option<Json<ChatBody>>) -> R<Value> {
    let fresh = body.map(|b| b.0.fresh).unwrap_or(false);
    find(&app, &id)?;
    let lock = app.bots.of(&id);
    let _one = lock.lock().await;
    let b = find(&app, &id)?;
    reachable(&app, &b.workspace).await?;
    lay_out(&app, &b, None).await?;
    let ws = &b.workspace;
    if let Some(sid) = b.chat_session.as_deref().filter(|_| !fresh) {
        let list = app.core_get(&format!("/projects/{ws}/sessions")).await.map_err(|e| core_err(said!("the workspace's chats"), e))?;
        if let Some(s) = list.as_array().and_then(|a| a.iter().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(sid))) {
            return Ok(Json(json!({ "project": ws, "session": s })));
        }
    }
    let s = app.core_post(&format!("/projects/{ws}/sessions"), &session_body(&b)?).await.map_err(|e| core_err(said!("the bot's chat was not created"), e))?;
    // the id is the workspace's word: one that is not plain is neither kept nor written into the settings
    let sid = crate::ids::session_id(&s).map_err(|e| ApiError(StatusCode::BAD_GATEWAY, crate::i18n::said(&e)))?;
    mutate(&app, |all| { if let Some(x) = all.iter_mut().find(|x| x.id == id) { x.chat_session = Some(sid.clone()); } Ok(()) })?;
    // the settings name the chat: from here on the tools and the events are this conversation's, not the former chat's
    let named = Bot { chat_session: Some(sid.clone()), ..b.clone() };
    if let Err(ApiError(_, e)) = write_settings(&app, &named).await { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the bot's chat is created, but the settings were not written to the workspace — open the bot once more: {e}").into())) }
    tracing::info!("bot “{}” ({}): chat {} in {ws}", b.name, b.id, &sid[..sid.len().min(8)]);
    Ok(Json(json!({ "project": ws, "session": s })))
}

// ---------- the conversations open next to the common chat ----------

#[derive(Deserialize, Default)]
pub struct ThreadBody { #[serde(default)] pub title: Option<String> }

/// The owner's name of a new conversation: one line of at most `THREAD_TITLE_MAX` characters; None — none given.
fn thread_title(given: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(t) = given.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) else { return Ok(None) };
    if t.chars().count() > THREAD_TITLE_MAX || !plain(&t) { return Err(bad(said!("a chat's name is one line of up to {THREAD_TITLE_MAX} characters"))) }
    Ok(Some(t))
}

/// `POST /agents/api/bots/{id}/threads {title?}`: the owner opens one more conversation with the bot — the same bot as
/// in its common chat: its personality, memory, tools and limits. Under the bot's lock, like the chat: the home and the
/// settings are made sure of, a session is created through the core with the bot's tag — on the bot's engine, model and
/// sign-in, titled as the owner said or "<the bot's name> · N" —, the record takes it, and the settings name it: from
/// then on agentd gives it the bot's tools and its workers' events. The workspace must run, and its agentd must be one
/// that knows what a second conversation of a bot is (`bot_threads` of its health): an older one would take the new
/// conversation for a former chat, with no tools — so none is opened there. At most `THREADS_MAX` are open at once. The
/// answer: the project, the session as the core made it, the record's entry and the bot as it is now.
pub async fn thread_open(State(app): State<Arc<App>>, Path(id): Path<String>, body: Option<Json<ThreadBody>>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let title = thread_title(body.and_then(|b| b.0.title))?;
    find(&app, &id)?;
    let lock = app.bots.of(&id);
    let _one = lock.lock().await;
    let b = find(&app, &id)?;
    // (an open by the bot's request under way holds its place: botthreads.rs `places`)
    if b.threads.iter().filter(|t| t.is_opened()).count() + crate::botthreads::places(&app, &id) >= THREADS_MAX { return Err(ApiError(StatusCode::CONFLICT, said!("the bot already has {THREADS_MAX} chats open — no more are allowed. Close one of them: the chat stays in the workspace").into())) }
    let health = reachable(&app, &b.workspace).await?;
    if !knows_threads(&health) { return Err(ApiError(StatusCode::CONFLICT, said!("the agent of the workspace {} cannot keep several chats of a bot yet — update the workspace and try again", b.workspace).into())) }
    let o = open_locked(&app, &b, title, |t| t).await?;
    // the settings name the conversation: from here on it has the bot's tools and hears of the workers it starts. A
    // file that could not be written is written at the hub's next look (`on_running`): until then agentd takes the
    // conversation for a former chat
    if let Err(e) = o.written { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the chat is created, but the settings were not written to the workspace — the bot's tools will work in it once they are (usually within a minute): {e}").into())) }
    Ok((StatusCode::CREATED, Json(json!({ "project": b.workspace, "session": o.session, "thread": o.thread, "bot": o.bot }))))
}

/// The entry of conversation `session` of bot `id` changed by `f` — one read-modify-write of the list (`mutate`: the apps are told when
/// it changed): the entry as it is then; None — the bot has no such conversation open (closed by the owner meanwhile).
pub(crate) fn thread_change(app: &App, id: &str, session: &str, f: impl FnOnce(&mut Thread)) -> Option<Thread> {
    mutate(app, |all| Ok(all.iter_mut().find(|x| x.id == id).and_then(|x| x.threads.iter_mut().find(|t| t.session == session)).map(|t| { f(t); t.clone() }))).ok().flatten()
}

/// The chats of room `room` leave the records of its bots (roomrun.rs: the room is deleted). The bots whose settings files are behind by that (`write_soon`).
pub(crate) fn room_left(app: &App, room: &str) -> Vec<String> {
    let was: Vec<Bot> = load(app).unwrap_or_default().into_iter().filter(|b| b.threads.iter().any(|t| t.room.as_deref() == Some(room))).collect();
    if was.is_empty() || mutate(app, |all| { for b in all.iter_mut() { b.threads.retain(|t| t.room.as_deref() != Some(room)); } Ok(()) }).is_err() { return vec![] }
    for b in &was { stale_mark(app, b); }
    was.into_iter().map(|b| b.id).collect()
}
/// The chats bots have for rooms that are not among `there` leave their records: the workspace and the chat of each (roomrun.rs `mark`).
pub(crate) fn rooms_lost(app: &App, there: &HashSet<String>) -> Vec<(String, String)> {
    let lost = |t: &Thread| t.is_room() && !t.room.as_ref().is_some_and(|r| there.contains(r));
    let was: Vec<Bot> = load(app).unwrap_or_default().into_iter().filter(|b| b.threads.iter().any(lost)).collect();
    if was.is_empty() || mutate(app, |all| { for b in all.iter_mut() { b.threads.retain(|t| !lost(t)); } Ok(()) }).is_err() { return vec![] }
    for b in &was { stale_mark(app, b); }
    was.iter().flat_map(|b| b.threads.iter().filter(|t| lost(t)).map(|t| (b.workspace.clone(), t.session.clone()))).collect()
}
/// The settings files of bots `ids` that are behind are written now, in the background, where their workspace runs — while one is behind, the inbox holds every word to that bot, the owner's in his main chat too, for a minute —, and what was
/// held for it goes. One that is not written now keeps its mark: the hub's look writes it.
pub(crate) fn write_soon(app: &Arc<App>, ids: Vec<String>) {
    let (Ok(rt), false) = (tokio::runtime::Handle::try_current(), ids.is_empty()) else { return };
    let app = app.clone();
    rt.spawn(async move { for id in ids { if one(&app, &id).is_ok_and(|b| app.hub.running().contains(&b.workspace) && file_behind(&app, &b)) && write_now(&app, &id).await { crate::botinbox::written(&app, &id); } } });
}

/// Whose room a chat of a room is, named again in the bots' records (roomrun.rs `mark`; chat → room): a service from before the rooms that ran in between keeps the
/// chat and drops this word at its first change of a bot.
pub(crate) fn room_names(app: &App, rooms: &std::collections::HashMap<String, String>) {
    let lost = |t: &Thread| t.is_room() && t.room.is_none() && rooms.contains_key(&t.session);
    if !load(app).unwrap_or_default().iter().any(|b| b.threads.iter().any(lost)) { return }
    let _ = mutate(app, |all| { for t in all.iter_mut().flat_map(|b| b.threads.iter_mut()).filter(|t| lost(t)) { t.room = rooms.get(&t.session).cloned(); } Ok(()) });
}

/// The chat bot `id` had in room `room` is no more in its workspace: it leaves his record (roomrun.rs `end_turn`).
pub(crate) fn room_chat_lost(app: &App, id: &str, room: &str) {
    let Ok(was) = one(app, id) else { return };
    if mutate(app, |all| { if let Some(b) = all.iter_mut().find(|b| b.id == id) { b.threads.retain(|t| t.room.as_deref() != Some(room)); } Ok(()) }).is_ok() { stale_mark(app, &was); }
}

/// Conversation `session` bot `id` had for a workflow is no more (flowbot.rs): its record goes, and the next step opens another one. False — it had none.
pub(crate) fn flow_chat_lost(app: &App, id: &str, session: &str) -> bool {
    let Ok(was) = one(app, id) else { return false };
    let is = |t: &Thread| t.flow.is_some() && t.session == session;
    if !was.threads.iter().any(is) || mutate(app, |all| { if let Some(b) = all.iter_mut().find(|b| b.id == id) { b.threads.retain(|t| !is(t)); } Ok(()) }).is_err() { return false }
    stale_mark(app, &was);
    true
}

/// Whether the workspace's agentd knows what a second conversation of a bot is (`bot_threads` of its health).
pub(crate) fn knows_threads(health: &Value) -> bool { health.get("bot_threads").and_then(|t| t.as_bool()) == Some(true) }

/// A conversation opened (`open_locked`): the session as the core made it, the record's entry, the bot as it is now, and whether its
/// settings file was written (Err — its words: the file is written at the hub's next look, `on_running`).
pub(crate) struct Opened { pub session: Value, pub thread: Thread, pub bot: Bot, pub written: Result<(), crate::i18n::Said> }

/// The body of an open of a conversation of bot `b` next to its common chat, under the bot's lock the caller holds — the owner's route
/// (`thread_open`) and the bot's request (botthreads.rs) alike; what may be opened is the caller's to check first. The home and the
/// settings are made sure of, a session is created through the core with the bot's tag — on the bot's engine, model and sign-in,
/// titled `title` or "<the bot's name> · N" —, the record takes it (`entry` makes its entry: the owner's as it is, the bot's with what
/// it carries), and the settings name it. A file not written is marked stale (`stale_mark`) and said in `written`.
pub(crate) async fn open_locked(app: &App, b: &Bot, title: Option<String>, entry: impl FnOnce(Thread) -> Thread) -> Result<Opened, ApiError> {
    lay_out(app, b, None).await?;
    let new = open_session(app, b, title, false).await?;
    open_record(app, b, new, entry).await
}

/// The session of a new conversation of bot `b` (`open_session`): as the core made it, its id, its title and the number it takes.
pub(crate) struct NewSession { session: Value, sid: String, title: String, seq: u32 }

/// The session of a new conversation of bot `b` next to its common chat, created through the core with the bot's tag — on the bot's
/// engine, model and sign-in, titled `title` or "<the bot's name> · N". Nothing of the record changes here: an open by the bot's request
/// does it with no lock held — how long it takes is the workspace's (botthreads.rs `open`).
pub(crate) async fn open_session(app: &App, b: &Bot, title: Option<String>, room: bool) -> Result<NewSession, ApiError> {
    let ws = &b.workspace;
    // (the chat of a room takes no number of the owner's "name · N")
    let seq = if room { b.threads_seq } else { b.threads_seq.saturating_add(1) };
    let mut session = session_body(b)?;
    // (`silent` is for the core: what the chat of a room does the room tells)
    if room { session["origin"] = json!("room"); session["silent"] = json!(true); }
    // the common chat is the bot's first conversation: the ones next to it are numbered from two
    let named = title.unwrap_or_else(|| format!("{} · {}", b.name, seq.saturating_add(1)));
    session["title"] = json!(named);
    let s = app.core_post(&format!("/projects/{ws}/sessions"), &session).await.map_err(|e| core_err(said!("the bot's chat was not created"), e))?;
    // the id is the workspace's word: one that is not plain is neither kept nor written into the settings
    let sid = crate::ids::session_id(&s).map_err(|e| ApiError(StatusCode::BAD_GATEWAY, crate::i18n::said(&e)))?;
    Ok(NewSession { session: s, sid, title: named, seq })
}

/// A chat that was made for bot `b` in room `room` under the name `title` and stands in no record: the answer of the core was lost on its way, or the service went behind it, and nobody has said a word in it; or it
/// is his place there, and a service of before has dropped it out of his record. The bot takes it. None: there is none, or the workspace does not list its chats now (then another one is made, and this one goes: roomrun.rs `sweep`).
pub(crate) async fn left_session(app: &App, b: &Bot, title: &str, room: &str) -> Option<NewSession> {
    let list = app.core_get(&format!("/projects/{}/sessions", b.workspace)).await.ok()?;
    // (one that is to go is nobody's, whatever its title says: a room begun anew has let go of chats that are called as the new ones)
    let (all, going) = (listed(app).ok()?, app.store.read(|c| crate::rooms::going(c, &b.workspace)).ok()?);
    let entered = |id: &str| going.contains(id) || all.iter().any(|x| x.chat_session.as_deref() == Some(id) || x.threads.iter().any(|t| t.session == id));
    let mut found: Vec<&Value> = list.as_array()?.iter().filter(|s| s["origin"] == "room" && s["title"] == title && s.pointer("/bot/id") == Some(&json!(b.id)) && s["id"].as_str().is_some_and(|id| crate::ids::plain_id(id) && !entered(id))).collect();
    found.sort_by_key(|s| s["created_at"].as_i64().unwrap_or(0));
    let s = found.into_iter().rev().find(|s| app.hub.room_claim(&b.workspace, s["id"].as_str().unwrap_or(""), room))?;
    Some(NewSession { session: s.clone(), sid: s["id"].as_str()?.to_string(), title: title.to_string(), seq: b.threads_seq })
}

/// … that was made for bot `b` under the name of a workflow (flowbot.rs): in no record, of the last hour, and nobody has said a word in it — one the owner has closed since was spoken in, and is no more the bot's.
pub(crate) async fn left_for_flow(app: &App, b: &Bot, title: &str) -> Option<NewSession> {
    let list = app.core_get(&format!("/projects/{}/sessions", b.workspace)).await.ok()?;
    let all = listed(app).ok()?;
    let entered = |id: &str| all.iter().any(|x| x.chat_session.as_deref() == Some(id) || x.threads.iter().any(|t| t.session == id));
    let new = |s: &Value| s.pointer("/usage/turns").and_then(Value::as_u64).unwrap_or(0) == 0 && s["queued"].as_array().is_none_or(|q| q.is_empty()) && now() - s["created_at"].as_i64().unwrap_or(0) < 3600;
    let s = list.as_array()?.iter().rfind(|s| s["title"] == title && s["origin"].is_null() && s.pointer("/bot/id") == Some(&json!(b.id)) && s.pointer("/bot/kind") == Some(&json!("chat")) && new(s) && s["id"].as_str().is_some_and(|id| crate::ids::plain_id(id) && !entered(id)))?;
    Some(NewSession { session: s.clone(), sid: s["id"].as_str()?.to_string(), title: title.to_string(), seq: b.threads_seq })
}
/// The new conversation `new` entered in the record of bot `b` and named in its settings, under the bot's lock the caller holds, `b` the
/// record as it is under it: `entry` makes its entry (the owner's as it is, the bot's with what it carries). A file not written is marked
/// stale (`stale_mark`) and said in `written`.
pub(crate) async fn open_record(app: &App, b: &Bot, new: NewSession, entry: impl FnOnce(Thread) -> Thread) -> Result<Opened, ApiError> {
    let NewSession { session: s, sid, title: named, seq } = new;
    let ws = &b.workspace;
    let thread = entry(Thread::owners(sid.clone(), Some(named)));
    let next = mutate(app, |all| {
        // … and one a bot of the workspace has already — the bot's common chat, a conversation of it, another bot's — is no new
        // conversation: nothing is entered
        if all.iter().any(|x| x.workspace == b.workspace && (x.chat_session.as_deref() == Some(sid.as_str()) || x.threads.iter().any(|t| t.session == sid))) {
            return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the workspace returned the chat id {}, which the bots already have — the new chat was not opened, try again", &sid[..sid.len().min(8)]).into()))
        }
        let x = all.iter_mut().find(|x| x.id == b.id).ok_or_else(not_found)?;
        x.threads.push(thread.clone());
        // (an open by the bot's request numbers its title with no lock held: the owner's may have taken a number meanwhile)
        x.threads_seq = x.threads_seq.max(seq);
        x.updated_at = now();
        Ok(x.clone())
    })?;
    let written = match write_settings(app, &next).await { Ok(()) => Ok(()), Err(ApiError(_, e)) => { stale_mark(app, b); Err(e) } };
    tracing::info!("bot “{}” ({}): chat {} opened in {ws}{}, open in all {}", b.name, b.id, &sid[..sid.len().min(8)], if thread.bots() { " at the bot's request" } else { "" }, next.threads.len());
    Ok(Opened { session: s, thread, bot: next, written })
}

/// Why a conversation cannot be closed now, by its entry in the workspace's list: it is in a turn — working or waiting
/// for the owner's answer —, its process is starting, or messages wait in its queue. None — it is at rest.
fn thread_busy(s: &Value) -> Option<&'static str> {
    let asked = s.get("pending").and_then(|p| p.as_u64()).unwrap_or(0) > 0;
    match s.get("status").and_then(|x| x.as_str()).unwrap_or("") {
        "waiting" => return Some(t!("the bot is waiting for your answer in the chat — answer it or stop the turn, then close the chat")),
        _ if asked => return Some(t!("the bot is waiting for your answer in the chat — answer it or stop the turn, then close the chat")),
        "working" => return Some(t!("a turn is under way in the chat — wait for its end or stop it, then close the chat")),
        // a process that is starting has a message on its way, or will have one in a moment
        "starting" => return Some(t!("the chat is starting — wait until it has started, then close it")),
        _ => {}
    }
    let queued = s.get("queued").and_then(|q| q.as_array()).map(|q| !q.is_empty()).unwrap_or(false) || s.get("queued_total").and_then(|n| n.as_u64()).unwrap_or(0) > 0;
    queued.then_some(t!("messages are waiting in the chat's queue — wait until they go or remove them, then close the chat"))
}

/// A conversation is not closed while workers it started are at work: what they end with comes to the conversation
/// that started them (agentd bots.rs `deliver`) — and to nobody once that one is closed.
const THREAD_WORKERS: crate::i18n::Text = text!("the chat's workers are still at work: their result comes to it — wait for them or stop them, then close the chat");

/// Whether an entry of the workspace's list is a worker of the bot `bot` that its conversation `by` started and that is
/// at work now: starting, in a turn, waiting for the owner's answer, or with tasks of its engine still running in the
/// background (their end begins a turn). A worker that has ended its turn is stopped by agentd and is none.
fn worker_at_work(s: &Value, bot: &str, by: &str) -> bool {
    let tag = |k: &str| s.get("bot").and_then(|b| b.get(k)).and_then(|x| x.as_str());
    if tag("kind") != Some("worker") || tag("id") != Some(bot) || tag("by") != Some(by) { return false }
    let n = |k: &str| s.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    matches!(s.get("status").and_then(|x| x.as_str()), Some("starting" | "working" | "waiting")) || n("pending") > 0 || (s.get("alive").and_then(|a| a.as_bool()).unwrap_or(false) && n("background") > 0)
}

/// `DELETE /agents/api/bots/{id}/threads/{session}`: the owner closes a conversation. It leaves the record and the
/// settings file, and from then on is an ordinary conversation of the workspace — no tools of the bot, no events of its
/// workers, as a former chat is; nothing of it is deleted, and its process is left as it is. Only a conversation at rest
/// is closed: one that is in a turn — working, or waiting for the owner's answer — or has messages waiting in its queue
/// is refused, with what to do first, and so is one whose workers are still at work (`worker_at_work`). A turn is not
/// cut short by a close: it costs money and may be the answer the owner waits for, and its tools would be gone under it;
/// stopping a turn is the owner's own, separate act. The workspace must run — whether the conversation is at rest is its
/// word, and agentd has to be told at once.
///
/// A conversation the workspace no longer has is closed with nothing to ask — but "not in the list" is not "gone": the
/// core leaves an entry out of the list when it is over the list's budget, and gives an empty list when agentd's answer
/// could not be taken for one. So a conversation the list does not have is asked for by itself, and is gone only when
/// agentd says it has none such; one that is there is judged by its own record. A list that is empty though the
/// conversation is there says nothing of its workers: nothing is closed by it.
pub async fn thread_close(State(app): State<Arc<App>>, Path((id, session)): Path<(String, String)>) -> R<Value> {
    let none = || ApiError(StatusCode::NOT_FOUND, said!("the bot has no such open chat").into());
    // the id is the workspace's word, kept only when it was plain: anything else names no conversation of the record
    if !crate::ids::plain_id(&session) { return Err(none()) }
    find(&app, &id)?;
    let lock = app.bots.of(&id);
    let _one = lock.lock().await;
    let b = find(&app, &id)?;
    if !b.threads.iter().any(|t| t.session == session) { return Err(none()) }
    reachable(&app, &b.workspace).await?;
    let ws = &b.workspace;
    let list = app.core_get(&format!("/projects/{ws}/sessions")).await.map_err(|e| core_err(said!("the workspace's chats"), e))?;
    let unknown = |why: String| ApiError(StatusCode::BAD_GATEWAY, said!("could not learn whether the chat is at rest — it was not closed, try again in a minute: {why}").into());
    // (an answer that is no list at all has nothing in it either)
    let empty = Vec::new();
    let list = list.as_array().unwrap_or(&empty);
    let gone = match list.iter().find(|s| s.get("id").and_then(|i| i.as_str()) == Some(session.as_str())) {
        Some(s) => { if let Some(why) = thread_busy(s) { return Err(ApiError(StatusCode::CONFLICT, why.into())) } false }
        // not in the list: asked for by itself
        None => match app.core_get(&format!("/projects/{ws}/sessions/{session}")).await {
            // agentd has no such conversation: closed with nothing to ask — nothing can come to it any more
            Err(e) if crate::i18n::en(&e).starts_with("core 404: agentd: 404") => true,
            Err(e) => return Err(unknown(format!("{e:#}"))),
            Ok(v) => {
                let Some(s) = v.get("info").filter(|i| i.is_object()) else { return Err(unknown(said!("the chat's record came in an unexpected form").into())) };
                if list.is_empty() { return Err(unknown(said!("the workspace's list of chats came empty, though the chat is in the workspace").into())) }
                if let Some(why) = thread_busy(s) { return Err(ApiError(StatusCode::CONFLICT, why.into())) }
                false
            }
        },
    };
    if !gone && list.iter().any(|s| worker_at_work(s, &b.id, &session)) { return Err(ApiError(StatusCode::CONFLICT, THREAD_WORKERS.into())) }
    let next = mutate(&app, |all| {
        let x = all.iter_mut().find(|x| x.id == id).ok_or_else(not_found)?;
        x.threads.retain(|t| t.session != session);
        x.updated_at = now();
        Ok(x.clone())
    })?;
    if let Err(ApiError(_, e)) = write_settings(&app, &next).await {
        stale_mark(&app, &b);
        return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the chat is closed, but the settings were not written to the workspace — the bot will stop counting it as its own once they are (usually within a minute): {e}").into()))
    }
    tracing::info!("bot “{}” ({}): chat {} closed in {ws}, still open {}", b.name, b.id, &session[..session.len().min(8)], next.threads.len());
    Ok(Json(json!({ "closed": session, "bot": next })))
}

// ---------- the bot's memory and what it reads: agentd's routes through the core ----------

/// One call of the bot's routes at agentd through the core (`/projects/{ws}/bots/{id}/{tail}`): agentd's refusal keeps
/// its words and its 4xx; a workspace that is stopped is said so.
async fn agentd_bot(app: &App, b: &Bot, method: reqwest::Method, tail: &str, body: Option<&Value>) -> Result<Value, ApiError> {
    if !valid_workspace(&b.workspace) || !valid_id(&b.id) { return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("the bot “{}” has an invalid address", b.name).into())) }
    let path = format!("/projects/{}/bots/{}/{tail}", b.workspace, b.id);
    let mut tried = false;
    loop {
        match app.core_call(method.clone(), &path, body).await {
            Ok(v) => return Ok(v),
            Err(e) => {
                if matches!(project(app, &b.workspace).await, Ok(Some(p)) if !running(&p)) { return Err(ApiError(StatusCode::CONFLICT, STOPPED.into())) }
                // the settings file is the service's to keep: gone from a running workspace (removed by hand, an older
                // snapshot), it is written again and the call made once more — the bot's texts are there as they were
                if !tried && crate::i18n::WORDS.told(&crate::i18n::en(&e), "not found in this workspace") { tried = true; if write_settings(app, b).await.is_ok() { continue } }
                return Err(core_err(said!("the bot's memory"), e))
            }
        }
    }
}

/// `soul`, `owner` or `memory`: the file and the limit of a text by its name in the route.
fn text_of(name: &str) -> Result<(&'static str, usize, &'static str), ApiError> {
    TEXTS.iter().find(|(n, ..)| *n == name).map(|(_, f, l, w)| (*f, *l, w.now())).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, said!("no such text of the bot: “{}” (soul, owner or memory)", quote(name)).into()))
}
/// A text of an edit, without the control characters that would refuse a start of the chat. Its limit is agentd's to
/// judge, by the rule of the bot's tools: within the limit, or shorter than the text was (an over-long text is cut down
/// step by step); here only a size no text of the home reaches is refused.
fn text_in(v: Option<&Value>, what: &str) -> Result<String, ApiError> {
    let t = v.and_then(|t| t.as_str()).ok_or_else(|| bad(said!("{what} must be text")))?;
    if t.len() > EDIT_MAX { return Err(bad(said!("{what}: the text is too long"))) }
    Ok(t.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())
}
fn digits(s: &str) -> bool { (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) }
fn valid_day(d: &str) -> bool { d.len() == 10 && chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() }
fn valid_proposal(p: &str) -> bool { p.len() == 9 && p.starts_with('p') && p[1..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }

/// Everything the bot reads, for its panel (agentd botmem.rs `context_of`; the shape, "App"). When the next night's
/// sleep comes is the service's to say (it decides it: botsleep.rs). `?thread=<session>` — the conversation of the bot
/// the panel shows: the common chat or one open next to it, by the record; without it the common chat. What the record
/// does not name is refused here, before a word of it goes to the core.
pub async fn context(State(app): State<Arc<App>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> R<Value> {
    let b = find(&app, &id)?;
    let tail = match q.get("thread").map(|t| t.trim()).filter(|t| !t.is_empty()) {
        None => "context".to_string(),
        Some(t) if crate::ids::plain_id(t) && (b.chat_session.as_deref() == Some(t) || b.threads.iter().any(|x| x.session == t)) => format!("context?thread={t}"),
        Some(_) => return Err(ApiError(StatusCode::NOT_FOUND, said!("the bot has no such open chat").into())),
    };
    let mut v = agentd_bot(&app, &b, reqwest::Method::GET, &tail, None).await?;
    crate::botsleep::fill_next_at(&app, &b, &mut v, chrono::Utc::now());
    // what the owner has told all bots of the rooms he is in: the service gives it with his turns there (roomedit.rs)
    if let (Some(told), Some(s)) = (crate::roomedit::source(&app, &id), v.get_mut("sources").and_then(|s| s.as_array_mut())) { s.push(told); }
    // where its workers stand, as the workspace says it: checked (botprogress.rs)
    crate::botprogress::check(&mut v);
    // … and when it was put together, and which record of the bot its settings file carries (`settings_at`, the record's
    // `updated_at`): a time the app may count with, or nothing
    if let Some(n) = v.get_mut("now").and_then(|n| n.as_object_mut()) { for k in ["at", "settings_at"] { if n.get(k).is_some_and(|a| !a.is_null() && !a.as_u64().is_some_and(|x| x <= 9_007_199_254_740_991)) { n.remove(k); } } }
    Ok(Json(v))
}

// what the sleep's scheduler (botsleep.rs) works with
pub(crate) fn all(app: &App) -> Vec<Bot> { load(app).unwrap_or_default() }
/// … or that the list does not read now: that says nothing of any bot.
pub(crate) fn listed(app: &App) -> Result<Vec<Bot>, ApiError> { load(app) }
pub(crate) fn one(app: &App, id: &str) -> Result<Bot, ApiError> { find(app, id) }
/// The bot whose chat this is, the main one or one beside it.
pub(crate) fn of_chat(app: &App, ws: &str, session: &str) -> Option<Bot> { all(app).into_iter().find(|b| b.workspace == ws && (b.chat_session.as_deref() == Some(session) || b.threads.iter().any(|t| t.session == session))) }
pub(crate) async fn runs(app: &App, ws: &str) -> bool { matches!(project(app, ws).await, Ok(Some(p)) if running(&p)) }
pub(crate) async fn agentd_call(app: &App, b: &Bot, method: reqwest::Method, tail: &str, body: Option<&Value>) -> Result<Value, ApiError> { agentd_bot(app, b, method, tail, body).await }

/// The owner's edit of a text (`soul`, `owner`, `memory`): agentd writes it under the lock of the bot's tools, with history.
pub async fn text_put(State(app): State<Arc<App>>, Path((id, name)): Path<(String, String)>, Json(body): Json<Value>) -> R<Value> {
    let (_, _, what) = text_of(&name)?;
    let text = text_in(body.get("text"), what)?;
    let b = find(&app, &id)?;
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::PUT, &format!("texts/{name}"), Some(&json!({ "text": text, "by": "owner" }))).await?))
}

/// The history of the texts: `file` (soul | owner | memory), `limit`, `before` (a `ts`) — checked and passed on.
pub async fn history(State(app): State<Arc<App>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> R<Value> {
    let mut query = Vec::new();
    if let Some(f) = q.get("file").filter(|f| !f.is_empty()) { text_of(f).map_err(|_| bad(said!("file must be soul, owner or memory")))?; query.push(format!("file={f}")); }
    for k in ["limit", "before"] { if let Some(v) = q.get(k).filter(|v| !v.is_empty()) { if !digits(v) { return Err(bad(said!("{k} must be a number"))) } query.push(format!("{k}={v}")); } }
    let b = find(&app, &id)?;
    let tail = if query.is_empty() { "history".to_string() } else { format!("history?{}", query.join("&")) };
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::GET, &tail, None).await?))
}

/// One entry of the history with the text before and after it.
pub async fn history_one(State(app): State<Arc<App>>, Path((id, ts)): Path<(String, String)>) -> R<Value> {
    if !digits(&ts) { return Err(ApiError(StatusCode::NOT_FOUND, said!("history entry not found").into())) }
    let b = find(&app, &id)?;
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::GET, &format!("history/{ts}"), None).await?))
}

/// "Return this version": the text after the entry (`to: "after"`, the default) or before it.
pub async fn history_restore(State(app): State<Arc<App>>, Path((id, ts)): Path<(String, String)>, body: Option<Json<Value>>) -> R<Value> {
    if !digits(&ts) { return Err(ApiError(StatusCode::NOT_FOUND, said!("history entry not found").into())) }
    let to = body.as_ref().and_then(|b| b.0.get("to")).and_then(|t| t.as_str()).unwrap_or("after");
    if !matches!(to, "after" | "before") { return Err(bad(said!("to must be after (the version after the entry) or before (the one before it)"))) }
    let b = find(&app, &id)?;
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::POST, &format!("history/{ts}/restore"), Some(&json!({ "to": to }))).await?))
}

/// The diary: the days (no `day`), or the lines of one day.
pub async fn diary(State(app): State<Arc<App>>, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> R<Value> {
    let day = q.get("day").filter(|d| !d.is_empty());
    if let Some(d) = day { if !valid_day(d) { return Err(bad(said!("day must be a date as YYYY-MM-DD"))) } }
    let b = find(&app, &id)?;
    let tail = day.map(|d| format!("diary?day={d}")).unwrap_or_else(|| "diary".into());
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::GET, &tail, None).await?))
}

pub async fn proposals(State(app): State<Arc<App>>, Path(id): Path<String>) -> R<Value> {
    let b = find(&app, &id)?;
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::GET, "proposals", None).await?))
}

/// The owner's own proposal (for the personality or the owner profile) — kept next to the bot's ones.
pub async fn proposal_add(State(app): State<Arc<App>>, Path(id): Path<String>, Json(body): Json<Value>) -> R<Value> {
    let kind = body.get("kind").and_then(|k| k.as_str()).filter(|k| matches!(*k, "soul" | "owner")).ok_or_else(|| bad(said!("kind must be soul or owner")))?;
    let text = text_in(body.get("text"), t!("the line of the proposal"))?;
    if text.chars().count() > 500 { return Err(bad(said!("the line of the proposal must be 500 characters at most"))) }
    if text.trim().is_empty() { return Err(bad(said!("the line of the proposal is empty"))) }
    let why = body.get("why").and_then(|w| w.as_str()).unwrap_or("").chars().take(300).collect::<String>();
    let b = find(&app, &id)?;
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::POST, "proposals", Some(&json!({ "kind": kind, "text": text, "why": why, "by": "owner" }))).await?))
}

/// The owner's decision on a proposal: `accept` puts its line at the end of its text, `reject` drops it.
pub async fn proposal_decide(State(app): State<Arc<App>>, Path((id, pid, action)): Path<(String, String, String)>) -> R<Value> {
    if !valid_proposal(&pid) || !matches!(action.as_str(), "accept" | "reject") { return Err(ApiError(StatusCode::NOT_FOUND, said!("proposal not found").into())) }
    let b = find(&app, &id)?;
    Ok(Json(agentd_bot(&app, &b, reqwest::Method::POST, &format!("proposals/{pid}/{action}"), None).await?))
}

/// The texts in the older shape — `{soul, memory, limit, home}` — and the owner profile with every text's limit.
fn memory_view(b: &Bot, ctx: &Value) -> Result<Value, ApiError> {
    let text = |k: &str| ctx.get("sources").and_then(|s| s.as_array()).and_then(|a| a.iter().find(|s| s["key"] == k)).and_then(|s| s.get("text")).and_then(|t| t.as_str()).unwrap_or("").to_string();
    Ok(json!({ "soul": text("soul"), "owner": text("owner"), "memory": text("memory"), "limit": TEXT_LIMIT, "limits": { "soul": TEXT_LIMIT, "owner": OWNER_LIMIT, "memory": MEMORY_LIMIT }, "home": home_of(b)? }))
}

/// The older panel reads the texts here: through agentd's context.
pub async fn memory_get(State(app): State<Arc<App>>, Path(id): Path<String>) -> R<Value> {
    let b = find(&app, &id)?;
    let ctx = agentd_bot(&app, &b, reqwest::Method::GET, "context", None).await?;
    Ok(Json(memory_view(&b, &ctx)?))
}

/// The owner's edit of `SOUL.md`, `OWNER.md` and `MEMORY.md` in the older shape; the answer is the texts after it. Each
/// goes to agentd as an edit of its own, with history.
pub async fn memory_put(State(app): State<Arc<App>>, Path(id): Path<String>, Json(body): Json<Value>) -> R<Value> {
    let mut edits = Vec::new();
    for (name, _, _, what) in TEXTS {
        match body.get(name) { None | Some(Value::Null) => {}, v => edits.push((name, text_in(v, what.now())?)) }
    }
    let b = find(&app, &id)?;
    for (name, text) in edits { agentd_bot(&app, &b, reqwest::Method::PUT, &format!("texts/{name}"), Some(&json!({ "text": text, "by": "owner" }))).await?; }
    let ctx = agentd_bot(&app, &b, reqwest::Method::GET, "context", None).await?;
    Ok(Json(memory_view(&b, &ctx)?))
}

// ---------- avatar pictures ----------

/// What a picture is by its first bytes; anything but these three is not a picture here (SVG and HTML least of all).
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") { Some("image/png") }
    else if b.starts_with(&[0xFF, 0xD8, 0xFF]) { Some("image/jpeg") }
    else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" { Some("image/webp") }
    else { None }
}
pub fn content_hash(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// A picture for a bot's avatar: the raw body, PNG, JPEG or WebP by its first bytes, kept under its content hash.
pub async fn avatar_upload(State(app): State<Arc<App>>, body: axum::body::Bytes) -> R<Value> {
    if body.is_empty() { return Err(bad(said!("the picture is empty"))) }
    if body.len() > AVATAR_MAX { return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, said!("the picture is over {} KB", AVATAR_MAX / 1024).into())) }
    if sniff(&body).is_none() { return Err(bad(said!("the picture must be PNG, JPEG or WebP"))) }
    let hash = content_hash(&body);
    let dir = pictures(&app);
    // written aside and moved into place: a reader never sees half a picture. Written again when it is there already, so
    // its time is fresh for the sweep at start
    let tmp = dir.join(format!(".{hash}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let stored = async {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&tmp, &body).await?;
        tokio::fs::rename(&tmp, dir.join(&hash)).await
    }.await;
    if let Err(e) = stored {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, said!("the picture was not saved: {e}").into()));
    }
    Ok(Json(json!({ "avatar": format!("image:{hash}") })))
}

pub async fn avatar(State(app): State<Arc<App>>, Path(hash): Path<String>) -> Result<Response, ApiError> {
    if !valid_hash(&hash) { return Err(bad(said!("invalid picture address"))) }
    let gone = || ApiError(StatusCode::NOT_FOUND, said!("picture not found").into());
    let bytes = tokio::fs::read(pictures(&app).join(&hash)).await.map_err(|_| gone())?;
    // served only as what its first bytes say it is: a file that is not one of the three pictures is never sent
    let ct = sniff(&bytes).ok_or_else(gone)?;
    Ok(([(header::CONTENT_TYPE, ct), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CACHE_CONTROL, "private, max-age=31536000, immutable"), (header::CONTENT_SECURITY_POLICY, "default-src 'none'")], bytes).into_response())
}

/// Pictures no bot refers to and older than `keep` go, with the temp files of an upload cut short. Only what this module
/// names (a hash, its temp name) is ever touched.
pub fn sweep(dir: &std::path::Path, used: &HashSet<String>, now: SystemTime, keep: Duration) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = valid_hash(&name) || (name.starts_with('.') && name.ends_with(".tmp"));
        if !ours || used.contains(&name) { continue }
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() { continue }
        let old = md.modified().ok().and_then(|m| now.duration_since(m).ok()).map(|age| age > keep).unwrap_or(false);
        if old && std::fs::remove_file(e.path()).is_ok() { n += 1; }
    }
    n
}

/// At service start: the sweep of unused pictures, and from then on the settings files of deleted bots are cleared out of
/// the workspaces as those come up.
pub fn start(app: Arc<App>) {
    let again = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(GONE_EVERY);
        loop {
            tick.tick().await;
            let n = clear_gone(&again).await;
            if n > 0 { tracing::info!("settings of deleted bots: removed from workspaces — {n}"); }
        }
    });
    tokio::task::spawn_blocking(move || {
        // the references are read first: a list that cannot be read keeps every picture
        let used: HashSet<String> = match load(&app) {
            Ok(all) => all.iter().filter_map(|b| b.avatar.strip_prefix("image:").map(str::to_string)).collect(),
            Err(ApiError(_, e)) => { tracing::warn!("the bots' avatars are not being cleaned up: {e}"); return }
        };
        let n = sweep(&pictures(&app), &used, SystemTime::now(), AVATAR_KEEP);
        if n > 0 { tracing::info!("the bots' avatars: unused pictures removed — {n}"); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Query;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use chrono::{TimeZone, Timelike};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01";

    fn ok<T, E: Into<ApiError>>(r: Result<T, E>) -> T { match r.map_err(Into::into) { Ok(v) => v, Err(ApiError(c, m)) => panic!("{c}: {m}") } }
    fn refused<T, E: Into<ApiError>>(r: Result<T, E>) -> (StatusCode, String) { match r.map_err(Into::into) { Ok(_) => panic!("expected a refusal"), Err(ApiError(c, m)) => (c, m.into()) } }
    /// The field a refusal of a bot's record names.
    fn field_of<T>(r: Result<T, Refusal>) -> Option<&'static str> { match r { Ok(_) => panic!("expected a refusal"), Err(Refusal(_, f)) => f } }
    fn draft(v: Value) -> Bot { serde_json::from_value(v).unwrap() }
    fn nowhere() -> std::path::PathBuf { std::env::temp_dir().join("agents-bots-no-pictures") }

    #[test]
    fn record_rules() {
        let mut b = draft(json!({ "workspace": "orbit-api", "name": "  Pilot ", "avatar": "face:pilot:blue", "model": null }));
        ok(check(&mut b, &nowhere()).map_err(|u| bad(u.text)));
        assert_eq!((b.name.as_str(), b.agent.as_str(), b.mode.as_str(), b.max_workers, b.budget_task_usd, b.budget_day_usd, b.worker_mode.as_str(), b.model.as_str()), ("Pilot", "claude", "dispatcher", 2, 1.0, 5.0, "auto", ""));
        let bad_one = |v: Value| { let mut b = draft(v); check(&mut b, &nowhere()).unwrap_err() };
        let base = |extra: Value| { let mut v = json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        // the name
        assert!(bad_one(base(json!({ "name": "   " }))).contains("1 to 40"));
        assert!(bad_one(base(json!({ "name": "x".repeat(41) }))).contains("1 to 40"));
        assert!(bad_one(base(json!({ "name": "a\u{7}b" }))).contains("control characters"));
        let mut long = draft(base(json!({ "name": "é".repeat(40) }))); assert!(check(&mut long, &nowhere()).is_ok(), "40 letters, whatever their bytes");
        // the avatar is mandatory, in one of its two forms
        for a in ["", "pilot", "face:pilot", "face:dragon:blue", "face:pilot:red", "face:pilot:blue:x", "image:", "image:XYZ", "image:../../etc/passwd", "emoji:🤖",
            "face:star:blue:", "face:star:blue::crown", "face:star:blue:crown", "face:star:blue:circle:wings", "face:star:blue:circle:crown:none", "face:star:Blue", "face:star:blue:Circle", "face:star:blue:none:none:none", "face::blue"] {
            assert_eq!(bad_one(base(json!({ "avatar": a }))), NO_AVATAR, "{a}");
        }
        assert_eq!(bad_one(base(json!({ "avatar": format!("image:{}", "a".repeat(64)) }))), NO_AVATAR, "a picture that is not there");
        for f in FACES { for c in COLORS { let mut b = draft(base(json!({ "avatar": format!("face:{f}:{c}") }))); assert!(check(&mut b, &nowhere()).is_ok()); assert_eq!(b.avatar, format!("face:{f}:{c}"), "a record of before stays as it is"); } }
        // the animals are the last twelve, in the app's order; a name of their kind that is not listed is no face
        assert_eq!(FACES[62..], ["btcat", "btdog", "btfox", "btbunny", "btbear", "btpanda", "btraccoon", "btkoala", "btlion", "btfrog", "btpenguin", "btowl"]);
        for a in ["face:btdragon:blue", "face:bt:blue", "face:btcat", "face:btcat:red", "face:BTCAT:blue", "face:btowl:coal:wings"] { assert_eq!(bad_one(base(json!({ "avatar": a }))), NO_AVATAR, "{a}"); }
        let mut owl = draft(base(json!({ "avatar": "face:btowl:coal:tile:halo" }))); assert!(check(&mut owl, &nowhere()).is_ok()); assert_eq!(owl.avatar, "face:btowl:coal:tile:halo");
        // a backdrop and an accessory: any listed one with any character (the app offers what fits); one spelling is kept
        for k in BACKDROPS { for x in ACCESSORIES {
            let mut b = draft(base(json!({ "avatar": format!(" face:jelly:mint:{k}:{x} ") }))); assert!(check(&mut b, &nowhere()).is_ok(), "{k} {x}");
            let want = match (k, x) { ("none", "none") => "face:jelly:mint".to_string(), (k, "none") => format!("face:jelly:mint:{k}"), (k, x) => format!("face:jelly:mint:{k}:{x}") };
            assert_eq!(b.avatar, want);
        } }
        for (a, one) in [("face:pilot:coal:circle", "face:pilot:coal:circle"), ("face:star:lime:none:halo", "face:star:lime:none:halo"), ("face:star:lime:none", "face:star:lime"), ("face:pxbee:ultra:tile:none", "face:pxbee:ultra:tile")] {
            let mut b = draft(base(json!({ "avatar": a }))); assert!(check(&mut b, &nowhere()).is_ok(), "{a}"); assert_eq!(b.avatar, one);
        }
        assert_eq!(face_avatar("face:star:blue:tile:crown").as_deref(), Some("face:star:blue:tile:crown"));
        assert_eq!(face_avatar("image:abc"), None);
        // limits and modes
        assert!(bad_one(base(json!({ "max_workers": 0 }))).contains("1 to 8"));
        assert!(bad_one(base(json!({ "max_workers": 9 }))).contains("1 to 8"));
        assert!(bad_one(base(json!({ "budget_task_usd": -1 }))).contains("$0 to $1000"));
        assert!(bad_one(base(json!({ "budget_day_usd": 1000.5 }))).contains("$0 to $1000"));
        let mut free = draft(base(json!({ "budget_task_usd": 0, "budget_day_usd": 1000, "max_workers": 8, "mode": "full", "worker_mode": "ask" })));
        assert!(check(&mut free, &nowhere()).is_ok() && free.budget_task_usd == 0.0 && free.mode == "full");
        assert!(bad_one(base(json!({ "mode": "boss" }))).contains("dispatcher or full"));
        assert!(bad_one(base(json!({ "worker_mode": "bypass" }))).contains("ask or auto"));
        // any engine's name passes here — the catalog judges it (`fit_engine`); only its shape is the record's rule
        let mut codex = draft(base(json!({ "agent": " codex ", "mode": "full" }))); assert!(check(&mut codex, &nowhere()).is_ok() && codex.agent == "codex");
        for a in ["Codex", "co dex", "../x", "codex;rm", &"x".repeat(33)] { assert!(bad_one(base(json!({ "agent": a }))).contains("the bot's engine"), "{a}"); }
        assert!(bad_one(base(json!({ "role": "r".repeat(41) }))).contains("up to 40"));
        assert!(bad_one(base(json!({ "place": "../etc" }))).contains("a relative path"));
        assert!(bad_one(base(json!({ "place": "~/x" }))).contains("a relative path"));
        assert!(bad_one(base(json!({ "model": "claude x" }))).contains("one word"));
        let mut placed = draft(base(json!({ "place": "/apps/site/" }))); check(&mut placed, &nowhere()).unwrap(); assert_eq!(placed.place, "apps/site");
        // a number sent as text is not taken for one
        assert!(serde_json::from_value::<Bot>(base(json!({ "max_workers": "2" }))).is_err());
    }

    #[test]
    fn slugs_from_names() {
        assert_eq!(slugify("Pilot"), "pilot");
        assert_eq!(slugify("Code Reviewer #2"), "code-reviewer-2");
        assert_eq!(slugify("  --Pilot--  "), "pilot");
        assert_eq!(slugify("Пилот"), "pilot");
        assert_eq!(slugify("Ревьюер Щука"), "revyuer-shchuka");
        assert_eq!(slugify("Ёжик в тумане"), "ezhik-v-tumane");
        assert_eq!(slugify("Игорь Объедков"), "igor-obedkov");
        assert_eq!(slugify("Їжак Ґава Єва Іра"), "yizhak-gava-yeva-ira");
        assert_eq!(slugify("Мар'яна"), "maryana");
        assert_eq!(slugify("Peña Müller"), "pena-muller");
        assert_eq!(slugify("🤖 ⚙"), "");
        assert_eq!(slugify("机器人"), "");
        let long = slugify(&"Очень длинное имя бота для проверки".repeat(2));
        assert!(long.len() <= SLUG_MAX && valid_slug(&long) && !long.ends_with('-'), "{long}");
        let none = HashSet::new();
        assert_eq!(unique_slug("🤖", "a1b2c3d4e5f6", &none), "bot-a1b2c3");
        let taken: HashSet<&str> = ["pilot", "pilot-2"].into_iter().collect();
        assert_eq!(unique_slug("Пилот", "a1b2c3d4e5f6", &taken), "pilot-3");
        let full = "x".repeat(32);
        let taken: HashSet<&str> = [full.as_str()].into_iter().collect();
        let s = unique_slug(&full, "a1b2c3d4e5f6", &taken);
        assert_eq!(s, format!("{}-2", "x".repeat(30)));
        assert!(valid_slug(&s));
        for bad in ["", "Pilot", "a/b", "..", "a.b", &"x".repeat(33)] { assert!(!valid_slug(bad), "{bad}"); }
    }

    #[test]
    fn names_unique_inside_a_workspace() {
        let mk = |id: &str, ws: &str, name: &str| Bot { id: id.into(), workspace: ws.into(), name: name.into(), ..draft(json!({})) };
        let all = vec![mk("a", "orbit-api", "Pilot"), mk("b", "ledger", "Owl")];
        assert!(name_taken(&all, "orbit-api", "pilot", ""));
        assert!(name_taken(&all, "orbit-api", " PILOT ", ""));
        assert!(!name_taken(&all, "ledger", "Pilot", ""), "another workspace may have its own Pilot");
        assert!(!name_taken(&all, "orbit-api", "Pilot", "a"), "a bot keeps its own name");
        assert!(name_taken(&[mk("c", "w", "Élan")], "w", "élan", ""), "case of letters beyond ASCII too");
    }

    #[test]
    fn the_settings_file_body() {
        let b = Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "Pilot".into(), slug: "pilot".into(), ..draft(json!({})) };
        assert_eq!(settings_body(&b), json!({ "id": "a1b2c3d4e5f6", "name": "Pilot", "slug": "pilot", "home": "/home/coder/.agentverse/bots/pilot", "workspace": "orbit-api", "chat": null, "threads": [], "max_threads": 2, "agent": "claude", "mode": "dispatcher",
            "max_workers": 2, "budget_task_usd": 1.0, "budget_day_usd": 5.0, "worker": { "model": null, "effort": null, "permission_mode": "auto" },
            "memory": { "diary": true, "diary_days": 90, "sleep": true, "sleep_when": "night", "sleep_hour": 3, "sleep_idle_pct": 70, "sleep_model": "", "sleep_apply": "auto", "owner_approval": false, "propose_soul": true, "compress_in_chat": true, "notify_chat": true, "notify_channel": false, "language": "owner",
                "flush": true, "flush_pct": 75, "screen": true },
            "access": { "conversations": "all", "selected": [], "write": false }, "worker_any": false, "updated_at": 0, "requests": { "notify": true, "jobs": true, "threads": true }, "quiet_mark": true }));
        let b = Bot { mode: "full".into(), worker_model: "claude-haiku-5-5".into(), worker_effort: "low".into(), worker_mode: "ask".into(), budget_task_usd: 0.0, chat_session: Some("5e550001".into()), ..b };
        let s = settings_body(&b);
        assert_eq!(s["chat"], "5e550001", "the settings name the bot's chat as it is now");
        assert_eq!(s["worker"], json!({ "model": "claude-haiku-5-5", "effort": "low", "permission_mode": "default" }));
        assert_eq!((s["mode"].as_str(), s["budget_task_usd"].as_f64()), (Some("full"), Some(0.0)));
        assert_eq!(settings_path("a1b2c3d4e5f6").ok(), Some("/home/coder/.cloudos/bots/a1b2c3d4e5f6.json".to_string()));
        assert!(settings_path("../../x").is_err());
    }

    // ---------- the engine of a bot ----------

    fn engine(id: &str, title: &str, installed: bool, bot: Value) -> Value { json!({ "id": id, "title": title, "protocol": "acp", "installed": installed, "bot": bot }) }
    fn full_only(delivery: &str, lacks: Value) -> Value { json!({ "modes": ["full"], "delivery": delivery, "delivery_in_home": delivery, "tools": "command", "permission_mode": null, "lacks": lacks, "note": "on this engine the bot works only with hands" }) }
    /// The catalog as the adapter gives it (agentd engines.rs `entry`, bots.rs `engine_bot`); Oh My Pi is not installed
    /// here.
    fn adapter_catalog() -> Vec<Value> {
        vec![
            engine("claude", "Claude Code", true, json!({ "modes": ["dispatcher", "full"], "delivery": "system_prompt", "delivery_in_home": "system_prompt", "tools": "mcp", "permission_mode": null, "lacks": [], "note": null })),
            engine("codex", "Codex", true, full_only("instructions", json!(["dispatcher", "context_near_full"]))),
            engine("pi", "pi", true, full_only("preamble", json!(["dispatcher", "context_near_full", "rules_after_compaction"]))),
            engine("antigravity", "Antigravity", true, full_only("preamble", json!(["dispatcher", "context_near_full", "rules_after_compaction"]))),
            engine("omp", "Oh My Pi", false, full_only("system_prompt", json!(["dispatcher", "context_near_full", "acting_without_asking"]))),
        ]
    }
    const NO_DISPATCHER_CODEX: &str = "The “dispatcher” mode exists only in Claude Code: on the engine “Codex” a bot works only with hands. Switch the bot to the full mode or choose Claude Code.";

    /// A bot's engine is one the workspace's catalog lists as able to carry a bot and installed; its mode one the catalog gives
    /// that engine; its account one that carries the engine. What is not changed is not judged again; without the catalog the
    /// stored engine stays.
    #[test]
    fn the_engine_the_mode_and_the_account_fit_the_catalog() {
        let cat = Catalog::Read(adapter_catalog());
        let mk = |agent: &str, mode: &str, account: &str| Bot { workspace: "orbit-api".into(), agent: agent.into(), mode: mode.into(), account: account.into(), ..draft(json!({})) };
        let new = |b: Bot, c: &Catalog| fit_engine(&b, None, c).map_err(String::from);
        // the engines a bot runs on, in the modes they have
        for (a, m) in [("claude", "dispatcher"), ("claude", "full"), ("codex", "full"), ("pi", "full"), ("antigravity", "full")] { assert_eq!(new(mk(a, m, ""), &cat), Ok(()), "{a} {m}"); }
        assert_eq!(new(mk("codex", "dispatcher", ""), &cat), Err(NO_DISPATCHER_CODEX.to_string()), "the adapter's own words");
        assert!(new(mk("antigravity", "dispatcher", ""), &cat).unwrap_err().contains("on the engine “Antigravity” a bot works only with hands"));
        // not installed, not in the catalog, not able to carry a bot
        assert_eq!(new(mk("omp", "full", ""), &cat), Err("the engine “Oh My Pi” is not installed in orbit-api — install it in the workspace or choose another: Claude Code, Codex, pi, Antigravity".into()));
        assert!(new(mk("gemini", "full", ""), &cat).unwrap_err().starts_with("there is no engine “gemini” in the workspace orbit-api — choose one of: Claude Code, Codex"));
        let mut odd = adapter_catalog(); odd.push(engine("goose", "Goose", true, Value::Null));
        assert!(new(mk("goose", "full", ""), &Catalog::Read(odd)).unwrap_err().starts_with("the engine “Goose” is not available for a bot — choose another:"));
        // an older adapter (no `bot` at all): Claude Code as then, nothing else
        let old: Vec<Value> = adapter_catalog().into_iter().map(|mut e| { e.as_object_mut().unwrap().remove("bot"); e }).collect();
        assert_eq!(new(mk("claude", "dispatcher", ""), &Catalog::Read(old.clone())), Ok(()));
        assert!(new(mk("codex", "full", ""), &Catalog::Read(old)).unwrap_err().contains("cannot run a bot on the engine “Codex” yet"));
        // a catalog with the dispatcher on two engines: the refusal names both
        let mut two = adapter_catalog(); two[1]["bot"]["modes"] = json!(["dispatcher", "full"]);
        assert_eq!(new(mk("codex", "dispatcher", ""), &Catalog::Read(two.clone())), Ok(()));
        assert_eq!(new(mk("pi", "dispatcher", ""), &Catalog::Read(two)), Err("The “dispatcher” mode exists only in Claude Code, Codex: on the engine “pi” a bot works only with hands. Switch the bot to the full mode or choose Claude Code or Codex.".into()));
        // what was saved before is not judged again: a dispatcher stays a dispatcher, an engine left uninstalled stays
        let mut only_full = adapter_catalog(); only_full[0]["bot"]["modes"] = json!(["full"]);
        let was = mk("claude", "dispatcher", "");
        assert_eq!(fit_engine(&Bot { max_workers: 3, ..was.clone() }, Some(&was), &Catalog::Read(only_full.clone())), Ok(()));
        assert!(fit_engine(&mk("claude", "dispatcher", ""), Some(&mk("claude", "full", "")), &Catalog::Read(only_full)).unwrap_err().contains("— choose: full"));
        let on_omp = mk("omp", "full", "");
        assert_eq!(fit_engine(&Bot { max_workers: 3, ..on_omp.clone() }, Some(&on_omp), &cat), Ok(()));
        // a new engine keeps the old mode only when it has it
        assert_eq!(fit_engine(&mk("codex", "dispatcher", ""), Some(&was), &cat), Err(Unfit::of("mode", NO_DISPATCHER_CODEX)));
        assert_eq!(fit_engine(&mk("codex", "full", ""), Some(&was), &cat), Ok(()));
        // without the catalog: the stored engine stays and other fields are saved; a new one waits for the catalog
        let stopped = Catalog::Unread(STOPPED.into());
        let codex = mk("codex", "full", "");
        assert_eq!(fit_engine(&Bot { budget_day_usd: 2.0, ..codex.clone() }, Some(&codex), &stopped), Ok(()));
        assert_eq!(fit_engine(&mk("codex", "dispatcher", ""), Some(&codex), &stopped), Err(Unfit::of("mode", NO_DISPATCHER_CODEX)), "what the service knows of another engine");
        assert_eq!(fit_engine(&mk("claude", "dispatcher", ""), Some(&mk("claude", "full", "")), &stopped), Ok(()), "Claude Code has both");
        assert!(fit_engine(&mk("codex", "full", ""), Some(&was), &stopped).unwrap_err().starts_with("the bot's engine is chosen from the workspace's engine catalog, and that was not read (the workspace is stopped"));
        assert_eq!(new(mk("claude", "full", ""), &stopped), Ok(()), "Claude Code for a new bot, as the service has always known it");
        assert!(new(mk("codex", "full", ""), &stopped).is_err());
        // the account: the core's rule of which sign-in carries which engine
        for (agent, acc) in [("claude", "claude-1a2b3c4d"), ("claude", "anthropic-0f0f0f0f"), ("codex", "codex-1a2b3c4d"), ("codex", "openai-1a2b3c4d"), ("antigravity", "antigravity-1a2b3c4d"), ("antigravity", "google-1a2b3c4d"),
            ("pi", "gate-1a2b3c4d"), ("pi", "openrouter-1a2b3c4d"), ("codex", "gate-1a2b3c4d"), ("codex", GATE), ("pi", "")] {
            assert_eq!(new(mk(agent, "full", acc), &cat), Ok(()), "{agent} {acc}");
        }
        assert_eq!(new(mk("codex", "full", "claude-1a2b3c4d"), &cat), Err("the account “claude-1a2b3c4d” is a sign-in of Claude Code, the engine “Codex” does not read it: choose an account of this engine, the project gate or the account pool".into()));
        for (agent, acc) in [("claude", "codex-1a2b3c4d"), ("pi", "claude-1a2b3c4d"), ("antigravity", "openai-1a2b3c4d"), ("omp", "gemini-1a2b3c4d")] {
            let b = mk(agent, "full", acc);
            assert!(fit_engine(&b, Some(&Bot { account: String::new(), ..b.clone() }), &cat).unwrap_err().contains("does not read it"), "{agent} {acc}");
        }
        assert!(new(mk("claude", "full", "work"), &cat).unwrap_err().contains("is not an account id"));
        // an account that fits no more after a new engine; one left as it was with the engine as it was is not judged
        let signed = mk("claude", "full", "claude-1a2b3c4d");
        assert!(fit_engine(&mk("codex", "full", "claude-1a2b3c4d"), Some(&signed), &cat).unwrap_err().contains("does not read it"));
        assert_eq!(fit_engine(&Bot { name: "Owl".into(), ..signed.clone() }, Some(&signed), &cat), Ok(()));
        // cloudd failover.rs's own cases
        assert!(account_fits("antigravity", "antigravity") && account_fits("antigravity", "gate") && account_fits("claude", "openrouter"));
        assert!(account_fits("claude", "anthropic") && account_fits("codex", "openai") && account_fits("claude", "claude"));
        assert!(!account_fits("antigravity", "claude") && !account_fits("antigravity", "codex") && !account_fits("codex", "antigravity") && !account_fits("pi", "claude"));
        // a DeepSeek key carries DeepSeek Harness and no other engine: a bot of another engine is not saved on one
        assert!(account_fits("dsh", "deepseek") && account_fits("dsh", "gate") && !account_fits("claude", "deepseek") && !account_fits("pi", "deepseek") && !account_fits("dsh", "claude"));
        assert_eq!(engine_title("dsh"), "DeepSeek Harness");
        assert_eq!((account_provider("claude-1a2b3c4d"), account_provider("gate"), account_provider("x-"), account_provider("-1a2b"), account_provider("claude-zz")), (Some("claude"), None, None, None, None));
    }

    #[test]
    fn pictures_by_first_bytes_and_hash() {
        assert_eq!(sniff(PNG), Some("image/png"));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10]), Some("image/jpeg"));
        assert_eq!(sniff(b"RIFF\x24\0\0\0WEBPVP8 "), Some("image/webp"));
        for not in [&b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"[..], b"<!doctype html><script>1</script>", b"GIF89a", b"RIFF\0\0\0\0WAVE", b"\x89PNG", b"", b"\xFF\xD8"] { assert_eq!(sniff(not), None, "{:?}", String::from_utf8_lossy(not)); }
        let h = content_hash(PNG);
        assert!(h.len() == 64 && valid_hash(&h));
        for bad in ["", "abc", "ABCDEF0123456789", "../../../../etc/pass", &"a".repeat(65), "0123456789abcdeg"] { assert!(!valid_hash(bad), "{bad}"); }
        assert!(valid_hash("0123456789abcdef"));
    }

    #[test]
    fn unused_old_pictures_go_at_start() {
        let dir = std::env::temp_dir().join(format!("agents-bots-sweep-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let (used, unused) = ("a".repeat(64), "b".repeat(64));
        for n in [used.as_str(), unused.as_str(), ".x.tmp", "notes.txt"] { std::fs::write(dir.join(n), PNG).unwrap(); }
        let refs: HashSet<String> = [used.clone()].into_iter().collect();
        assert_eq!(sweep(&dir, &refs, SystemTime::now(), AVATAR_KEEP), 0, "fresh ones stay");
        assert_eq!(sweep(&dir, &refs, SystemTime::now() + 2 * AVATAR_KEEP, AVATAR_KEEP), 2);
        assert!(dir.join(&used).exists() && !dir.join(&unused).exists() && !dir.join(".x.tmp").exists() && dir.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A price table of `n` rows as a sync leaves them, and a bot with every conversation it may have ticked.
    fn table_of(n: usize) -> Value { Value::Object((0..n).map(|i| (format!("channel-{:03}/claude-model-name-{i:04}", i % 7), json!({ "input": 2.5, "output": 10.0, "cache_read": 0.25, "cache_write": 3.125, "context": 200000, "source": "openrouter", "synced_at": 1_796_000_000u64 }))).collect()) }
    fn fullest() -> Bot {
        let ticked: Vec<String> = (0..SELECTED_MAX).map(|i| format!("c0000000-0000-4000-8000-{i:012x}")).collect();
        Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "é".repeat(NAME_MAX), slug: "x".repeat(SLUG_MAX), access: Access { conversations: "selected".into(), selected: ticked, write: true }, ..draft(json!({})) }
    }

    /// The settings file carries the price table for agentd's estimate, and never weighs more than agentd reads: readable
    /// while that fits, dense when only that fits (a table that fits neither way —
    /// `a_table_that_does_not_fit_goes_in_part_the_bots_own_rows_first`).
    #[test]
    fn the_settings_file_carries_the_prices_within_the_adapters_limit() {
        let b = Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "Pilot".into(), slug: "pilot".into(), ..draft(json!({})) };
        // the rows that carry a price, four numbers a model: a number a row lacks is zero, a row of zeroes is a price, a
        // row without one (or with what no price can be) is left out
        let table = json!({ "gpt-6.2-sol": { "input": 2.0, "output": 10.0, "cache_read": 0.10, "cache_write": 2.5, "context": 1050000, "source": "openrouter" },
            "gpt-6-astra": { "input": 0.0, "output": 0.0, "note": "the subscription" }, "half": { "output": 3.0 },
            "devin/swe-2": { "note": "no price" }, "odd": { "input": -1.0, "output": 2.0 }, "text": { "input": "2" }, "list": [1, 2, 3, 4] });
        assert_eq!(prices_body(&table), json!({ "gpt-6.2-sol": [2.0, 10.0, 0.1, 2.5], "gpt-6-astra": [0.0, 0.0, 0.0, 0.0], "half": [0.0, 3.0, 0.0, 0.0] }));
        for none in [json!(null), json!([]), json!("x"), json!({})] { assert_eq!(prices_body(&none), json!({}), "{none}"); }
        let defaults = crate::prices::default_prices();
        assert_eq!(prices_body(&defaults).as_object().unwrap().len(), defaults.as_object().unwrap().len(), "every model of a fresh installation has its price");
        assert_eq!(prices_body(&defaults)["claude-fable-5-2"], json!([8.0, 40.0, 0.2, 10.0]));
        // the file: the record's part as it was and the table next to it
        let whole = |b: &Bot, t: &Value| { let mut v = settings_body(b); v["prices"] = prices_body(t); v };
        let (bytes, laid) = ok(settings_file(&b, &table));
        assert!(laid == Table::Whole && bytes.contains(&b'\n'));
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), whole(&b, &table));
        // the fullest record there can be, and tables of three sizes: none, one that fits as it is (the table of a live
        // server had 164 rows), one that fits only without the white space
        let full = fullest();
        assert!(serde_json::to_vec_pretty(&settings_body(&full)).unwrap().len() > 20_000);
        for (rows, dense) in [(0, false), (200, false), (600, true)] {
            let t = table_of(rows);
            let (bytes, laid) = ok(settings_file(&full, &t));
            assert!(bytes.len() <= SETTINGS_MAX, "{rows} rows: {} bytes", bytes.len());
            assert_eq!((laid, !bytes.contains(&b'\n')), (Table::Whole, dense), "{rows} rows: {} bytes", bytes.len());
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(v, whole(&full, &t));
            assert_eq!(v["prices"].as_object().unwrap().len(), rows);
        }
        // the limit is agentd's own number
        assert_eq!(SETTINGS_MAX, 64 * 1024);
    }

    /// A price table that has outgrown agentd's limit does not switch the estimate off. The file carries a part of it and
    /// says so: first the rows of the models the bot's record names — its chat's, its workers', the one it sleeps on, by
    /// the keys agentd looks a name up by — then the others by name, each while it fits. The same table lays the same
    /// file; one row too long for any file takes no other row with it. Only when the bot's own rows do not fit either does
    /// the file go without a table.
    #[test]
    fn a_table_that_does_not_fit_goes_in_part_the_bots_own_rows_first() {
        let row = |input: f64| json!({ "input": input, "output": 10.0, "cache_read": 0.25, "cache_write": 3.125, "source": "openrouter" });
        // 3000 rows of a sync, and four more at the very end of the order by name: three of them are this bot's
        const OTHER: &str = "zz-other/a-model-with-a-longer-name-9999";
        let mut table = table_of(3000);
        for (id, input) in [("zeta-1", 1.0), ("claude-zulu-9", 2.0), ("zz-sleep", 3.0), (OTHER, 4.0)] { table[id] = row(input); }
        let mut full = fullest();
        (full.model, full.worker_model, full.memory.sleep_model) = ("agentverse-gate/zeta-1".into(), "claude-zulu-9[1m]".into(), "zz-sleep".into());
        let (bytes, laid) = ok(settings_file(&full, &table));
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let rows = v["prices"].as_object().unwrap().clone();
        assert!(bytes.len() <= SETTINGS_MAX && !bytes.contains(&b'\n'), "{} bytes", bytes.len());
        assert_eq!(laid, Table::Part { rows: rows.len(), of: 3004 });
        assert!(rows.len() > 500 && rows.len() < 3004, "{}", rows.len());
        assert_eq!((v["prices_partial"].clone(), v.get("prices_omitted")), (json!(true), None));
        // the bot's own rows are there, by the keys the adapter finds them under: the name without its provider, without `[1m]`
        assert_eq!((rows["zeta-1"].clone(), rows["claude-zulu-9"].clone(), rows["zz-sleep"].clone()), (json!([1.0, 10.0, 0.25, 3.125]), json!([2.0, 10.0, 0.25, 3.125]), json!([3.0, 10.0, 0.25, 3.125])));
        // the others by name, each while it fits: of the rows of the sync (all of one length) the first ones, and not the
        // row of another model at the end of the order; no row left out would fit into what is left of the file
        let laid_rows = prices_body(&table);
        let by_name = by_name_all(&table);
        let sync_rows = |of: &Map<String, Value>| -> Vec<String> { of.keys().filter(|k| k.starts_with("channel-")).cloned().collect() };
        let fits_no_more = |bytes: &[u8], rows: &Map<String, Value>| by_name.iter().filter(|k| !rows.contains_key(*k)).map(|k| format!(",{}:{}", json!(k), laid_rows[k]).len()).min().map(|lightest| bytes.len() + lightest > SETTINGS_MAX).unwrap_or(false);
        let kept = sync_rows(&rows);
        assert_eq!(kept, sync_rows(laid_rows.as_object().unwrap())[..kept.len()]);
        assert!(kept.len() + 3 == rows.len() && !rows.contains_key(OTHER) && fits_no_more(&bytes, &rows), "{} rows, {} bytes", rows.len(), bytes.len());
        // the record's part is whole
        let mut record = v.clone();
        for k in ["prices", "prices_partial"] { record.as_object_mut().unwrap().remove(k); }
        assert_eq!(record, settings_body(&full));
        // the same table, the same file — whatever order its rows were written in
        let shuffled = Value::Object(table.as_object().unwrap().iter().rev().map(|(k, r)| (k.clone(), r.clone())).collect());
        assert_eq!(ok(settings_file(&full, &shuffled)).0, bytes);
        // a bot that names no model: the first rows by name, as many as fit
        let (bytes, laid) = ok(settings_file(&fullest(), &table));
        let rows = serde_json::from_slice::<Value>(&bytes).unwrap()["prices"].as_object().unwrap().clone();
        let first = sync_rows(&rows);
        assert_eq!((laid, &first[..]), (Table::Part { rows: rows.len(), of: 3004 }, &sync_rows(laid_rows.as_object().unwrap())[..first.len()]));
        assert!(first.len() >= kept.len() && bytes.len() <= SETTINGS_MAX && fits_no_more(&bytes, &rows));
        // the names a workspace once put into the table (before the core and the sync began to check them — or the owner's
        // own hand): one of 64 KB that no file can carry, or 1400 short ones. Every bot keeps the estimate of its models
        let b = Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "Pilot".into(), slug: "pilot".into(), model: "gpt-6.2-sol".into(), ..draft(json!({})) };
        let mut one = crate::prices::default_prices();
        one[format!("claude-opus-5-5{}", "-20260101".repeat(7200))] = row(4.0);
        let (bytes, laid) = ok(settings_file(&b, &one));
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!((laid, v["prices"].as_object().unwrap().len(), v["prices"]["gpt-6.2-sol"].clone(), v["prices_partial"].clone()), (Table::Part { rows: 17, of: 18 }, 17, json!([2.0, 10.0, 0.1, 2.5]), json!(true)), "the long row alone is left out: {} bytes", bytes.len());
        let mut many = crate::prices::default_prices();
        for i in 0..2000 { many[format!("claude-opus-5-5-{:08}", 20260000 + i)] = row(4.0); }
        let (bytes, laid) = ok(settings_file(&b, &many));
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(laid, Table::Part { of: 2017, .. }) && bytes.len() <= SETTINGS_MAX && v["prices"]["gpt-6.2-sol"] == json!([2.0, 10.0, 0.1, 2.5]) && v["prices"].get("gpt-6.2-astra").is_none(), "{laid:?}");
        // no table at all only when the bot's own row does not fit either: a record that fills the file by itself (no
        // record the service saves comes near it — the fullest is a third of the limit)
        let fill = |mut b: Bot, room: usize| -> Bot {
            let mut v = settings_body(&b); v["prices"] = json!({}); v["prices_partial"] = json!(true);
            b.name = "x".repeat(SETTINGS_MAX - room - serde_json::to_vec(&v).unwrap().len() + b.name.len());
            b
        };
        let of_model = |model: &str| Bot { model: model.into(), worker_model: String::new(), memory: MemoryOptions::default(), ..full.clone() };
        // the bot's own row is `"zeta-1":[1.0,10.0,0.25,3.125]`, 30 bytes: the file has room for it, or has no table
        for (room, laid_as) in [(0, Table::Omitted), (29, Table::Omitted), (30, Table::Part { rows: 1, of: 3004 })] {
            let tight = fill(of_model("agentverse-gate/zeta-1"), room);
            let (bytes, laid) = ok(settings_file(&tight, &table));
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(bytes.len() <= SETTINGS_MAX && laid == laid_as, "{room}: {laid:?}, {} bytes", bytes.len());
            if laid == Table::Omitted {
                let mut want = settings_body(&tight); want["prices_omitted"] = json!(true);
                assert_eq!(v, want, "{room}: the record's part whole, no table, and the word that there was one");
            } else {
                assert_eq!((v["prices"].clone(), v["prices_partial"].clone(), bytes.len()), (json!({ "zeta-1": [1.0, 10.0, 0.25, 3.125] }), json!(true), SETTINGS_MAX));
            }
        }
        // a row of another model that would fit (`"a":[0.0,0.0,0.0,0.0]`, 21 bytes) does not stand in for the bot's own
        // that does not (37): a table without the bot's model would say "priced" of everything but the bot
        let mut small = table.clone();
        small["a"] = json!({ "input": 0, "output": 0 });
        assert_eq!(ok(settings_file(&fill(of_model("claude-zulu-9"), 26), &small)).1, Table::Omitted);
        assert_eq!(ok(settings_file(&fill(of_model(""), 26), &small)).1, Table::Part { rows: 1, of: 3005 });
    }
    fn by_name_all(table: &Value) -> Vec<String> { let mut k: Vec<String> = table.as_object().unwrap().keys().cloned().collect(); k.sort(); k }

    // ---------- against a core that answers like the real one ----------

    #[derive(Default)]
    struct Core { stopped: AtomicBool, deaf: AtomicBool, files: Mutex<HashMap<String, String>>, dirs: Mutex<Vec<String>>, sessions: Mutex<Vec<Value>>, created: Mutex<Vec<Value>>, made: AtomicUsize,
        /// the workspace's agentd is one from before a bot had several conversations: its health does not say `bot_threads`
        old_adapter: AtomicBool,
        /// `POST /sessions/{id}/{what}` calls: (session, what, body)
        told: Mutex<Vec<(String, String, Value)>>,
        /// calls of the bot routes (agentd's, through the core): (method, op, query, body)
        bot_calls: Mutex<Vec<(String, String, Option<String>, String)>>,
        /// what agentd's `GET sleep` answers
        sleep_status: Mutex<Value>,
        /// how long agentd's `POST sleep` takes, by bot (ms)
        sleep_delay: Mutex<HashMap<String, u64>>,
        /// agentd's `POST retire` answers with an error; the calls of it: (bot, whether its settings file was there then)
        retire_fails: AtomicBool,
        retired: Mutex<Vec<(String, bool)>>,
        /// the id a hostile adapter answers a new session with
        evil_id: Mutex<Option<String>>,
        /// the engine catalog of the workspace (None — `adapter_catalog`); `catalog_down` — agentd does not answer for it;
        /// how many times it was asked
        catalog: Mutex<Option<Vec<Value>>>, catalog_down: AtomicBool, catalog_asked: AtomicUsize,
        /// a slow core: how long its answer about a project takes, and a write of a file (ms); a write that is refused;
        /// how many writes of files have come
        project_delay_ms: AtomicU64, put_delay_ms: AtomicU64, put_fails: AtomicBool, puts: AtomicUsize,
        /// the writes of files are refused from this one on, counted as `puts` counts them (0 — none is)
        put_fails_from: AtomicUsize,
        /// the files whose write asked for the file whole (`whole=1`), one entry a write
        whole: Mutex<Vec<String>>,
        /// a read of a file is answered with an error of the core (not a 404)
        get_fails: AtomicBool,
        /// sessions agentd has that the list of the workspace does not carry (an entry over the core's budget for a list)
        unlisted: Mutex<Vec<Value>>,
        /// what the list of the workspace's sessions answers instead of the sessions (the core gives an empty list when it
        /// could not take agentd's answer for one)
        list_instead: Mutex<Option<Value>>,
        /// what asking for one session answers instead of the session: the core's status and body
        one_instead: Mutex<Option<(u16, Value)>>,
        /// what agentd's context carries besides the texts and the sleep
        context_more: Mutex<Option<Value>> }
    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        type S = State<Arc<Core>>;
        type Q = Query<HashMap<String, String>>;
        let lost = || (StatusCode::NOT_FOUND, Json(json!({ "error": "agentd: 404 — not found" })));
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                tokio::time::sleep(Duration::from_millis(c.project_delay_ms.load(Ordering::Relaxed))).await;
                let status = if c.stopped.load(Ordering::Relaxed) { "stopped" } else { "running" };
                match p.as_str() {
                    "orbit-api" => (StatusCode::OK, Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": status } }))),
                    "scratch" => (StatusCode::OK, Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": true }, "workspace": { "status": "running" } }))),
                    "my-server" => (StatusCode::OK, Json(json!({ "name": p, "kind": "host", "spec": {}, "workspace": { "status": "running" } }))),
                    _ => (StatusCode::NOT_FOUND, Json(json!({ "error": format!("project {p} not found") }))),
                } }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move {
                if c.deaf.load(Ordering::Relaxed) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))) }
                // agentd's own `/health`, as the core passes it on
                let mut health = json!({ "version": "0.1.0", "protocol": 1, "sessions": 0, "auth": true });
                if !c.old_adapter.load(Ordering::Relaxed) { health["bot_threads"] = json!(true); health["engine_switch"] = json!(1); }
                (StatusCode::OK, Json(health)) }))
            .route("/api/projects/{p}/engines", axum::routing::get(|State(c): S| async move {
                c.catalog_asked.fetch_add(1, Ordering::Relaxed);
                if c.catalog_down.load(Ordering::Relaxed) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))) }
                (StatusCode::OK, Json(json!({ "engines": c.catalog.lock().unwrap().clone().unwrap_or_else(adapter_catalog) }))) }))
            .route("/api/projects/{p}/sessions/{id}", axum::routing::get(move |State(c): S, Path((_, id)): Path<(String, String)>| async move {
                if let Some((code, body)) = c.one_instead.lock().unwrap().clone() { return (StatusCode::from_u16(code).unwrap(), Json(body)).into_response() }
                let found = c.sessions.lock().unwrap().iter().chain(c.unlisted.lock().unwrap().iter()).find(|s| s["id"] == id.as_str()).cloned();
                match found { Some(s) => Json(json!({ "info": s, "pending": [], "caps": {} })).into_response(), None => lost().into_response() } }))
            .route("/api/projects/{p}/sessions", axum::routing::get(|State(c): S| async move { Json(c.list_instead.lock().unwrap().clone().unwrap_or_else(|| Value::Array(c.sessions.lock().unwrap().clone()))) })
                .post(|State(c): S, Json(b): Json<Value>| async move {
                    // a session takes a moment to start: two opens of the chat at once overlap here
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let n = c.made.fetch_add(1, Ordering::Relaxed) + 1;
                    let id = c.evil_id.lock().unwrap().clone().unwrap_or_else(|| format!("5e55{n:04}-0000-4000-8000-000000000000"));
                    let s = json!({ "id": id, "title": b["title"], "status": "starting", "alive": true, "bot": b["bot"] });
                    c.created.lock().unwrap().push(b); c.sessions.lock().unwrap().push(s.clone()); Json(s) }))
            .route("/api/projects/{p}/sessions/{id}/{what}", axum::routing::post(|State(c): S, Path((_, id, what)): Path<(String, String, String)>, Json(b): Json<Value>| async move { let chosen = what == "engine"; c.told.lock().unwrap().push((id, what, b)); Json(if chosen { json!({ "switched": "message" }) } else { json!({ "ok": true }) }) }))
            .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|State(c): S, Json(b): Json<Value>| async move { c.dirs.lock().unwrap().push(b["path"].as_str().unwrap_or("").to_string()); Json(json!({})) }))
            .route("/api/projects/{p}/fs/file", axum::routing::get(move |State(c): S, Query(q): Q| async move { if c.get_fails.load(Ordering::Relaxed) { return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the workspace's disk does not answer" }))).into_response() } match c.files.lock().unwrap().get(&q["path"]) { Some(t) => (StatusCode::OK, t.clone()).into_response(), None => lost().into_response() } })
                .put(|State(c): S, Query(q): Q, body: String| async move {
                    // the delay is that of the moment the write came: a later one may be faster and land first
                    let nth = c.puts.fetch_add(1, Ordering::Relaxed) + 1;
                    tokio::time::sleep(Duration::from_millis(c.put_delay_ms.load(Ordering::Relaxed))).await;
                    let from = c.put_fails_from.load(Ordering::Relaxed);
                    if c.put_fails.load(Ordering::Relaxed) || (from > 0 && nth >= from) { return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the workspace's disk does not answer" }))) }
                    if q.get("whole").map(String::as_str) == Some("1") { c.whole.lock().unwrap().push(q["path"].clone()); }
                    c.files.lock().unwrap().insert(q["path"].clone(), body); (StatusCode::OK, Json(json!({}))) }))
            .route("/api/projects/{p}/fs", axum::routing::delete(move |State(c): S, Query(q): Q| async move { match c.files.lock().unwrap().remove(&q["path"]) { Some(_) => StatusCode::NO_CONTENT.into_response(), None => lost().into_response() } }))
            // agentd's bot routes as the core relays them (botmem.rs): the texts from the files of the home, the rest echoed
            .route("/api/projects/{p}/bots/{*op}", axum::routing::any(|State(c): S, method: axum::http::Method, Path((_, op)): Path<(String, String)>, axum::extract::RawQuery(q): axum::extract::RawQuery, body: String| async move {
                c.bot_calls.lock().unwrap().push((method.to_string(), op.clone(), q.clone(), body.clone()));
                if c.stopped.load(Ordering::Relaxed) { return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "workspace orbit-api is not running" }))) }
                let (id, rest) = op.split_once('/').unwrap_or((op.as_str(), ""));
                if (method.as_str(), rest) == ("POST", "retire") {
                    let there = c.files.lock().unwrap().contains_key(&format!("/home/coder/.cloudos/bots/{id}.json"));
                    c.retired.lock().unwrap().push((id.to_string(), there));
                    if c.retire_fails.load(Ordering::Relaxed) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) }
                    return (StatusCode::OK, Json(json!({ "chat": null, "stopped": false, "running": false })))
                }
                let home = c.files.lock().unwrap().get(&format!("/home/coder/.cloudos/bots/{id}.json")).and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|v| v["home"].as_str().map(str::to_string));
                let Some(home) = home else { return (StatusCode::NOT_FOUND, Json(json!({ "error": "agentd: 404 — bot not found in this workspace" }))) };
                let file = |n: &str| format!("{home}/{n}");
                match (method.as_str(), rest) {
                    ("GET", "context") => { let f = c.files.lock().unwrap(); let t = |n: &str| f.get(&file(n)).cloned().unwrap_or_default(); let mut v = json!({ "sources": [{ "key": "soul", "text": t("SOUL.md") }, { "key": "owner", "text": t("OWNER.md") }, { "key": "memory", "text": t("MEMORY.md") }], "sleep": { "available": true, "next_at": null } }); for (k, x) in c.context_more.lock().unwrap().clone().and_then(|m| m.as_object().cloned()).unwrap_or_default() { v[k] = x; } (StatusCode::OK, Json(v)) }
                    ("GET", "sleep") => (StatusCode::OK, Json(c.sleep_status.lock().unwrap().clone())),
                    ("POST", "sleep") => {
                        let wait = c.sleep_delay.lock().unwrap().get(id).copied().unwrap_or(0);
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        (StatusCode::OK, Json(json!({ "result": "applied", "added": 1, "line": "sleep: +1" })))
                    }
                    ("PUT", r) if r.starts_with("texts/") => {
                        let name = &r[6..];
                        let b: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                        let (f, limit) = match name { "soul" => ("SOUL.md", 8000), "owner" => ("OWNER.md", 2000), _ => ("MEMORY.md", 6000) };
                        // agentd's rule: within the limit, or shorter than the text was
                        let (new, was) = (b["text"].as_str().unwrap_or("").to_string(), c.files.lock().unwrap().get(&file(f)).map(|t| t.chars().count()).unwrap_or(0));
                        if new.chars().count() > limit && new.chars().count() >= was { return (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("agentd: 400 must be {limit} characters at most") }))) }
                        c.files.lock().unwrap().insert(file(f), new);
                        (StatusCode::OK, Json(json!({ "file": name, "changed": true })))
                    }
                    _ => (StatusCode::OK, Json(json!({ "ok": true, "op": rest, "query": q }))),
                } }))
            .with_state(core.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap(); });
        let dir = std::env::temp_dir().join(format!("agents-bots-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        let app = Arc::new(App { http: reqwest::Client::new(), core_http: crate::core_client().unwrap(), cloudd: format!("http://{addr}"), store: crate::store::Store::open(&dir).unwrap(), data: dir.clone(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(),
            hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(1)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() });
        (app, core, dir)
    }
    async fn make(app: &Arc<App>, v: Value) -> Result<Bot, Refusal> { create(State(app.clone()), Json(v)).await.map(|(code, b)| { assert_eq!(code, StatusCode::CREATED); b.0 }) }
    fn file(core: &Core, path: &str) -> Option<String> { core.files.lock().unwrap().get(path).cloned() }
    /// What the service writes for a bot now: the record's part and the price table as the settings have it.
    fn laid(app: &App, b: &Bot) -> Value { let mut v = settings_body(b); v["prices"] = prices_body(&crate::api::settings_value(app)["prices"]); v }

    /// A bot from a template: its jobs come with it, as the request has them — switched off unless it says otherwise —, and the
    /// template's name stays in the record; a job that is not one refuses the whole request before anything is made; an edit does not
    /// change the template. A request without either is what it was.
    #[tokio::test]
    async fn a_bot_is_made_from_a_template_with_its_jobs_or_not_at_all() {
        let (app, core, dir) = rig().await;
        let job = json!({ "name": "Dependency updates", "text": "Check the packages.", "schedule": "0 9 * * 1", "enabled": false });
        let body = |name: &str, jobs: Value| json!({ "workspace": "orbit-api", "name": name, "avatar": "face:sprout:green", "role": "Dependency updates", "template": "deps", "soul": "You look after the dependencies.", "jobs": jobs });
        let b = ok(make(&app, body("Dependency updates", json!([job]))).await);
        assert_eq!((b.template.as_str(), b.slug.as_str()), ("deps", "dependency-updates"));
        let listed = crate::botjobs::list(State(app.clone()), Path(b.id.clone())).await.map_err(|e| e.1).unwrap().0;
        let j = &listed["jobs"][0];
        assert_eq!((listed["jobs"].as_array().unwrap().len(), j["text"].as_str(), j["schedule"].as_str(), j["enabled"].as_bool(), j["made_by"].as_str()), (1, Some("Check the packages."), Some("0 9 * * 1"), Some(false), Some("owner")), "{j}");
        // refused as a whole: nothing is made — no record, no home, no job
        let (records, homes) = (load(&app).unwrap().len(), core.dirs.lock().unwrap().len());
        for (what, jobs) in [("too often", json!([job, { "text": "x", "schedule": "* * * * *" }])), ("no text", json!([{ "schedule": "0 9 * * 1" }])), ("not a list", json!({ "a": 1 })), ("not a job", json!(["x"])), ("too many", json!(vec![job.clone(); crate::botjobs::NEW_JOBS + 1]))] {
            assert_eq!(refused(make(&app, body("Second", jobs)).await).0, StatusCode::BAD_REQUEST, "{what}");
        }
        assert_eq!((load(&app).unwrap().len(), core.dirs.lock().unwrap().len()), (records, homes), "nothing was made");
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Third", "avatar": "face:cat:pink", "template": "../x" })).await).0, StatusCode::BAD_REQUEST);
        // a job of a new bot names neither another job nor a conversation: what the request says of them is not taken
        let c = ok(make(&app, body("Third", json!([{ "text": "y", "schedule": "0 9 * * 1", "job": 1, "chat": "s1" }]))).await);
        let jc = crate::botjobs::list(State(app.clone()), Path(c.id.clone())).await.map_err(|e| e.1).unwrap().0;
        assert_eq!((jc["jobs"].as_array().unwrap().len(), jc["jobs"][0]["chat"].is_null()), (1, true), "{jc}");
        // the template is of the creation alone, and a bot without one has none in its record
        let edited = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "template": "review", "name": "Deps" }))).await.map(|x| x.0));
        assert_eq!((edited.template.as_str(), edited.name.as_str()), ("deps", "Deps"));
        let plain = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Plain", "avatar": "face:cat:pink" })).await);
        assert!(serde_json::to_value(&plain).unwrap().get("template").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a bot of before left under a name is said before the next one is made: its memory or its owner profile with anything in it;
    /// empty ones, no home, another address (a bot of that name is there now — the new one gets `-2`) — nothing.
    #[tokio::test]
    async fn what_is_left_under_a_name_is_said_before_the_bot_is_made() {
        let (app, core, dir) = rig().await;
        let ask = |name: &str| { let (app, name) = (app.clone(), name.to_string()); async move { left(State(app), axum::extract::Query(HashMap::from([("workspace".to_string(), "orbit-api".to_string()), ("name".to_string(), name)]))).await.map(|j| j.0["left"] == true).map_err(|e| e.0) } };
        assert_eq!(ask("Tester").await, Ok(false));
        let home = "/home/coder/.agentverse/bots/tester";
        core.files.lock().unwrap().insert(format!("{home}/MEMORY.md"), " \n".into());
        assert_eq!(ask("Tester").await, Ok(false), "an empty memory is nothing");
        core.files.lock().unwrap().insert(format!("{home}/OWNER.md"), "Likes short answers.".into());
        assert_eq!((ask("Tester").await, ask(" tester ").await, ask("Tester 2").await, ask("").await), (Ok(true), Ok(true), Ok(false), Ok(false)));
        // open tasks alone, a diary alone: left too — an empty store of tasks is not
        let put = |p: &str, t: &str| { core.files.lock().unwrap().insert(p.into(), t.into()); };
        put("/home/coder/.agentverse/bots/deps/items/items.json", r#"{"v":1,"items":[]}"#);
        assert_eq!(ask("Deps").await, Ok(false));
        put("/home/coder/.agentverse/bots/deps/items/items.json", r#"{"v":1,"items":[{"id":1}]}"#);
        put("/home/coder/.agentverse/bots/docs/memory/diary/index.json", r#"{"ts":5,"days":{"2026-12-25":{"lines":2}}}"#);
        assert_eq!((ask("Deps").await, ask("Docs").await), (Ok(true), Ok(true)));
        ok(make(&app, json!({ "workspace": "orbit-api", "name": "Tester", "avatar": "face:cat:pink" })).await);
        assert_eq!(ask("Tester").await, Ok(false), "its home is a living bot's now: a new one gets another address");
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(ask("Other").await, Err(StatusCode::CONFLICT));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn creating_lays_out_the_home_and_the_settings() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "role": "coordinator", "soul": "You are a coordinator.", "slug": "../../etc", "id": "ffffffffffff", "chat_session": "x" })).await);
        assert!(valid_id(&b.id) && b.id != "ffffffffffff", "the id is the service's own");
        assert_eq!((b.slug.as_str(), b.home.as_str(), b.chat_session.as_deref()), ("pilot", "/home/coder/.agentverse/bots/pilot", None));
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot/SOUL.md").as_deref(), Some("You are a coordinator."));
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot/MEMORY.md").as_deref(), Some(""));
        let settings: Value = serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        assert_eq!(settings, laid(&app, &b));
        assert!(core.dirs.lock().unwrap().iter().any(|d| d == "/home/coder/.cloudos/bots"));
        // a bot made again under a name whose home is there keeps the memory it had
        core.files.lock().unwrap().insert("/home/coder/.agentverse/bots/pilot-2/MEMORY.md".into(), "2026-11-01: old".into());
        let again = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilót", "avatar": "face:owl:green" })).await);
        assert_eq!(again.slug, "pilot-2");
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot-2/MEMORY.md").as_deref(), Some("2026-11-01: old"));
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot-2/SOUL.md").as_deref(), Some(""));
        // refusals
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": " PILOT ", "avatar": "face:cat:pink" })).await).0, StatusCode::CONFLICT);
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl" })).await), (StatusCode::BAD_REQUEST, NO_AVATAR.to_string()));
        for ws in ["scratch", "my-server", "nope", "../accounts", "Orbit-API", ""] {
            assert_eq!(refused(make(&app, json!({ "workspace": ws, "name": "Owl", "avatar": "face:owl:blue" })).await).0, StatusCode::BAD_REQUEST, "{ws}");
        }
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue", "soul": "é".repeat(TEXT_LIMIT + 1) })).await).0, StatusCode::BAD_REQUEST);
        core.deaf.store(true, Ordering::Relaxed);
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await).0, StatusCode::CONFLICT);
        core.deaf.store(false, Ordering::Relaxed);
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await), (StatusCode::CONFLICT, STOPPED.to_string()));
        let all = ok(list(State(app.clone())).await).0;
        assert_eq!(all["bots"].as_array().unwrap().len(), 2, "nothing of the refused ones is kept");
        // the pause is its routes' (botpause.rs): a bot is never made paused
        core.stopped.store(false, Ordering::Relaxed);
        let sloth = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Sloth", "avatar": "face:owl:blue", "paused": true, "paused_at": 1, "paused_by": "stop_all" })).await);
        assert!(!sloth.paused && sloth.paused_at.is_none() && sloth.paused_by.is_none());
        assert!(file(&core, &format!("/home/coder/.cloudos/bots/{}.json", sloth.id)).is_some_and(|t| !t.contains("paused")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The settings file is the one file the service asks agentd to replace whole (`whole=1`): agentd reads it at every
    /// call of a bot's tool, and must never get a part of it. The files of the bot's home are written in place, as any
    /// file of the workspace is: they stay the files the owner's tools hold.
    #[tokio::test]
    async fn the_settings_are_asked_for_whole_and_nothing_else_is() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "soul": "You are a coordinator." })).await);
        let settings = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        assert_eq!((core.puts.load(Ordering::Relaxed), core.whole.lock().unwrap().clone()), (4, vec![settings.clone()]), "the personality, the owner, the memory — in place; the settings — whole");
        // … at every later write of them too: an edit, the chat opened
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await);
        let _ = ok(chat(State(app.clone()), Path(b.id.clone()), None).await);
        let whole = core.whole.lock().unwrap().clone();
        assert!(whole.len() >= 3 && whole.iter().all(|p| *p == settings), "{whole:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn two_creates_at_once_make_one_bot() {
        let (app, _core, dir) = rig().await;
        let v = json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" });
        let (a, b) = tokio::join!(make(&app, v.clone()), make(&app, json!({ "workspace": "orbit-api", "name": "pilot", "avatar": "face:fox:amber" })));
        assert_eq!([a.is_ok(), b.is_ok()].iter().filter(|x| **x).count(), 1);
        let (c, d) = tokio::join!(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })), make(&app, json!({ "workspace": "orbit-api", "name": "Owl!", "avatar": "face:owl:blue" })));
        let mut slugs = vec![ok(c).slug, ok(d).slug]; slugs.sort();
        assert_eq!(slugs, ["owl", "owl-2"], "two names with one slug get two homes");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_chat_is_made_once_and_found_again() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "place": "apps/site", "model": "claude-fable-5-1", "account": "" })).await);
        let open = |fresh: bool| chat(State(app.clone()), Path(b.id.clone()), Some(Json(ChatBody { fresh })));
        let first = ok(open(false).await).0;
        assert_eq!(first["project"], "orbit-api");
        let sid = first["session"]["id"].as_str().unwrap().to_string();
        assert_eq!(core.created.lock().unwrap()[0], json!({ "agent": "claude", "title": "Pilot", "cwd": "/home/coder/apps/site", "permission_mode": "default", "model": "claude-fable-5-1", "bot": { "id": b.id, "kind": "chat" } }));
        assert_eq!(find(&app, &b.id).ok().unwrap().chat_session.as_deref(), Some(sid.as_str()));
        let named = || -> Value { serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap()["chat"].clone() };
        assert_eq!(named(), sid.as_str(), "the settings name the chat once it is made");
        // listed by agentd, alive or not: the same conversation
        core.sessions.lock().unwrap()[0]["alive"] = json!(false);
        let second = ok(open(false).await).0;
        assert_eq!((second["session"]["id"].as_str(), second["session"]["alive"].as_bool()), (Some(sid.as_str()), Some(false)));
        assert_eq!(core.made.load(Ordering::Relaxed), 1);
        // gone from agentd: a new one
        core.sessions.lock().unwrap().clear();
        let third = ok(open(false).await).0;
        assert_ne!(third["session"]["id"].as_str(), Some(sid.as_str()));
        // fresh: a new one whatever is there
        let fourth = ok(open(true).await).0;
        assert_ne!(fourth["session"]["id"], third["session"]["id"]);
        assert_eq!(find(&app, &b.id).ok().unwrap().chat_session.as_deref(), fourth["session"]["id"].as_str());
        assert_eq!(named(), fourth["session"]["id"], "a chat started anew takes the tools and the events over from the former one");
        assert_eq!(core.made.load(Ordering::Relaxed), 3);
        // opening the chat puts back a home and settings removed by hand
        core.files.lock().unwrap().clear();
        let _ = ok(open(false).await);
        assert!(file(&core, "/home/coder/.agentverse/bots/pilot/MEMORY.md").is_some() && file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).is_some());
        // two opens at once of a bot without a chat: one conversation
        let owl = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await);
        let made = core.made.load(Ordering::Relaxed);
        let (x, y) = tokio::join!(chat(State(app.clone()), Path(owl.id.clone()), None), chat(State(app.clone()), Path(owl.id.clone()), None));
        assert_eq!(ok(x).0["session"]["id"], ok(y).0["session"]["id"]);
        assert_eq!(core.made.load(Ordering::Relaxed), made + 1);
        assert_eq!(core.created.lock().unwrap().last().unwrap()["cwd"], "/home/coder", "no place — the workspace home");
        // a stopped workspace, an unknown bot
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(open(false).await), (StatusCode::CONFLICT, STOPPED.to_string()));
        assert_eq!(refused(chat(State(app.clone()), Path("000000000000".into()), None).await).0, StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The adapter answers the bot's new chat with an id that is not plain: the chat is refused in words, the id is not
    /// remembered, the settings do not name it, and no later edit of the bot sends anything to a path made of it.
    #[tokio::test]
    async fn a_chat_id_that_is_not_plain_is_not_kept() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        *core.evil_id.lock().unwrap() = Some("../../victim?".into());
        assert_eq!(refused(chat(State(app.clone()), Path(b.id.clone()), Some(Json(ChatBody { fresh: true }))).await), (StatusCode::BAD_GATEWAY, crate::ids::BAD_SESSION_ID.to_string()));
        assert_eq!(find(&app, &b.id).ok().unwrap().chat_session, None);
        let settings: Value = serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        assert_eq!(settings["chat"], Value::Null);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "model": "claude-haiku-5-5" }))).await);
        assert!(core.told.lock().unwrap().is_empty(), "nothing was told to a chat");
        // one kept from before the check: `%41bc` passes the check of paths (it is `Abc` decoded), not the check of ids
        mutate(&app, |all| { if let Some(x) = all.iter_mut().find(|x| x.id == b.id) { x.chat_session = Some("%41bc".into()); } Ok(()) }).unwrap();
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "model": "claude-fable-5-1" }))).await);
        assert!(core.told.lock().unwrap().is_empty(), "nothing was told to a chat by an old id");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A new bot that names no mode gets hands; one that names the dispatcher keeps it where the engine has it. Its engine
    /// is one of the workspace's catalog, its account one that carries the engine, and its chat is made on that engine
    /// with that sign-in: the gate as "no account", the pool as no word at all.
    #[tokio::test]
    async fn a_new_bot_has_hands_and_runs_on_an_engine_of_the_catalog() {
        let (app, core, dir) = rig().await;
        let settings = |id: &str| -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{id}.json")).unwrap()).unwrap() };
        let pilot = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        assert_eq!((pilot.mode.as_str(), settings(&pilot.id)["mode"].as_str()), ("full", Some("full")), "with hands");
        for (i, m) in [json!(null), json!(""), json!("  ")].into_iter().enumerate() { assert_eq!(ok(make(&app, json!({ "workspace": "orbit-api", "name": format!("Blank {i}"), "avatar": "face:owl:blue", "mode": m })).await).mode, "full"); }
        let owl = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue", "mode": "dispatcher" })).await);
        assert_eq!(owl.mode, "dispatcher", "Claude Code has the dispatcher: the owner's choice stays");
        // another engine of the catalog, on an account of its own; the chat goes there with it
        let fox = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Fox", "avatar": "face:fox:amber", "agent": "codex", "model": "gpt-6.2-sol", "account": "codex-1a2b3c4d" })).await);
        assert_eq!((fox.agent.as_str(), fox.mode.as_str(), fox.account.as_str()), ("codex", "full", "codex-1a2b3c4d"));
        let _ = ok(chat(State(app.clone()), Path(fox.id.clone()), None).await);
        assert_eq!(core.created.lock().unwrap().last().unwrap(), &json!({ "agent": "codex", "title": "Fox", "cwd": "/home/coder", "permission_mode": "default", "model": "gpt-6.2-sol", "account": "codex-1a2b3c4d", "bot": { "id": fox.id, "kind": "chat" } }));
        // the gate: "no account"; the pool: the core's own choice — no account named
        let gated = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Gated", "avatar": "face:owl:green", "agent": "pi", "account": "gate" })).await);
        let _ = ok(chat(State(app.clone()), Path(gated.id.clone()), None).await);
        let last = core.created.lock().unwrap().last().cloned().unwrap();
        assert_eq!((last["agent"].as_str(), last["account"].as_str()), (Some("pi"), Some("")));
        let _ = ok(chat(State(app.clone()), Path(pilot.id.clone()), None).await);
        assert!(core.created.lock().unwrap().last().unwrap().get("account").is_none(), "the pool: the core picks, as for an ordinary conversation");
        // refused: the dispatcher where the engine has none, an engine not installed or not there, a sign-in of another
        // engine — each in words, nothing kept
        let n = ok(list(State(app.clone())).await).0["bots"].as_array().unwrap().len();
        let no = |v: Value| { let app = app.clone(); async move { refused(make(&app, v).await) } };
        assert_eq!(no(json!({ "workspace": "orbit-api", "name": "Lynx", "avatar": "face:cat:pink", "agent": "codex", "mode": "dispatcher" })).await, (StatusCode::BAD_REQUEST, NO_DISPATCHER_CODEX.to_string()));
        assert!(no(json!({ "workspace": "orbit-api", "name": "Lynx", "avatar": "face:cat:pink", "agent": "omp" })).await.1.contains("not installed"));
        assert!(no(json!({ "workspace": "orbit-api", "name": "Lynx", "avatar": "face:cat:pink", "agent": "goose" })).await.1.contains("there is no engine"));
        assert!(no(json!({ "workspace": "orbit-api", "name": "Lynx", "avatar": "face:cat:pink", "agent": "codex", "account": "claude-1a2b3c4d" })).await.1.contains("does not read it"));
        // agentd does not answer for its catalog: Claude Code as always, nothing else
        core.catalog_down.store(true, Ordering::Relaxed);
        assert!(no(json!({ "workspace": "orbit-api", "name": "Lynx", "avatar": "face:cat:pink", "agent": "codex" })).await.1.contains("not read"));
        let _ = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Lynx", "avatar": "face:cat:pink" })).await);
        assert_eq!(ok(list(State(app.clone())).await).0["bots"].as_array().unwrap().len(), n + 1, "only the last one is kept");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The engine of a bot is changed like any setting, by the catalog's rules, and its chat goes on with it: the same chat, asked to go to
    /// the new engine with its next message once the settings that name the engine are written — its home, its memory and its settings stay;
    /// the models and the efforts of the former engine, the workers' too, go unless the edit names them. An edit that names neither the engine
    /// nor the mode does not ask the catalog; with the workspace stopped the stored engine stays and the rest is saved.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_engine_keeps_the_chat_and_the_memory() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "mode": "dispatcher", "soul": "The personality.", "account": "claude-1a2b3c4d", "effort": "max", "worker_model": "claude-haiku-5-5", "worker_effort": "low" })).await);
        core.files.lock().unwrap().insert("/home/coder/.agentverse/bots/pilot/MEMORY.md".into(), "2026-12-01: the export takes five minutes\n".into());
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let sid = ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str().unwrap().to_string();
        // an edit of other fields does not read the catalog
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        let _ = ok(edit(json!({ "max_workers": 3 })).await);
        assert_eq!(core.catalog_asked.load(Ordering::Relaxed), asked);
        // the dispatcher does not go to Codex, the Claude sign-in does not either; nothing changes meanwhile
        assert_eq!(refused(edit(json!({ "agent": "codex" })).await), (StatusCode::BAD_REQUEST, NO_DISPATCHER_CODEX.to_string()));
        assert!(refused(edit(json!({ "agent": "codex", "mode": "full" })).await).1.contains("“claude-1a2b3c4d” is a sign-in of Claude Code, the engine “Codex” does not read it"));
        assert_eq!(find(&app, &b.id).ok().unwrap().chat_session.as_deref(), Some(sid.as_str()));
        // Codex, with hands, through the pool: the chat stays the bot's, and is to go to Codex — with the model the edit names, no effort of
        // Claude Code, and the mode a new chat of the bot has; no model of the workers' either
        core.told.lock().unwrap().clear();
        let next = ok(edit(json!({ "agent": "codex", "mode": "full", "account": "", "model": "gpt-6.2-sol" })).await).0;
        assert_eq!((next.agent.as_str(), next.mode.as_str(), next.chat_session.as_deref()), ("codex", "full", Some(sid.as_str())));
        assert_eq!((next.model.as_str(), next.effort.as_str(), next.worker_model.as_str(), next.worker_effort.as_str()), ("gpt-6.2-sol", "", "", ""));
        assert_eq!((settings()["chat"].as_str(), settings()["agent"].as_str(), settings()["mode"].as_str(), settings()["worker"]["model"].clone()), (Some(sid.as_str()), Some("codex"), Some("full"), Value::Null));
        assert_eq!(*core.told.lock().unwrap(), vec![(sid.clone(), "mode".to_string(), json!({ "mode": "default" })), (sid.clone(), "engine".to_string(), json!({ "agent": "codex", "model": "gpt-6.2-sol", "pool": true, "permission_mode": "default" }))], "its new mode, then its engine — not the model by the usual door: it is on Claude Code yet");
        assert_eq!(ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str(), Some(sid.as_str()));
        assert_eq!(core.made.load(Ordering::Relaxed), 1, "no chat is made for it");
        assert_eq!((file(&core, "/home/coder/.agentverse/bots/pilot/SOUL.md").as_deref(), file(&core, "/home/coder/.agentverse/bots/pilot/MEMORY.md").as_deref()), (Some("The personality."), Some("2026-12-01: the export takes five minutes\n")), "the memory stays");
        assert_eq!((next.slug.as_str(), next.max_workers, next.memory.clone()), ("pilot", 3, b.memory.clone()), "the settings stay");
        // a chat started anew begins on the new engine
        let fresh = ok(chat(State(app.clone()), Path(b.id.clone()), Some(Json(ChatBody { fresh: true }))).await).0["session"]["id"].as_str().unwrap().to_string();
        assert_eq!((core.created.lock().unwrap().last().unwrap()["agent"].as_str(), settings()["chat"].as_str()), (Some("codex"), Some(fresh.as_str())));
        // the same engine named again is no new engine: the names of its models stay
        let again = ok(edit(json!({ "agent": "codex", "effort": "high" })).await).0;
        assert_eq!((again.chat_session.as_deref(), again.model.as_str(), again.effort.as_str()), (Some(fresh.as_str()), "gpt-6.2-sol", "high"));
        // the workspace stopped: the engine stays and other fields are saved; a new engine waits for the catalog
        core.stopped.store(true, Ordering::Relaxed);
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        assert_eq!(ok(edit(json!({ "budget_day_usd": 2, "agent": "codex" })).await).0.budget_day_usd, 2.0);
        assert!(refused(edit(json!({ "agent": "claude" })).await).1.contains("was not read (the workspace is stopped"));
        assert_eq!(refused(edit(json!({ "mode": "dispatcher" })).await).1, NO_DISPATCHER_CODEX);
        assert_eq!(core.catalog_asked.load(Ordering::Relaxed), asked, "a stopped workspace is not asked");
        assert_eq!(find(&app, &b.id).ok().unwrap().agent, "codex");
        // back on Claude Code, running: the dispatcher again, in the same chat
        core.stopped.store(false, Ordering::Relaxed);
        let back = ok(edit(json!({ "agent": "claude", "mode": "dispatcher" })).await).0;
        assert_eq!((back.agent.as_str(), back.mode.as_str(), back.model.as_str(), back.chat_session.as_deref()), ("claude", "dispatcher", "", Some(fresh.as_str())));
        assert_eq!(core.told.lock().unwrap().last().unwrap(), &(fresh, "engine".to_string(), json!({ "agent": "claude", "pool": true, "permission_mode": "default" })));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---------- the conversations open next to the common chat ----------

    /// What the bot's settings file says of its conversations: the chat, the ones open next to it, how many at once.
    fn named(core: &Core, id: &str) -> (Value, Vec<String>, Value) {
        let s: Value = serde_json::from_str(&file(core, &format!("/home/coder/.cloudos/bots/{id}.json")).unwrap()).unwrap();
        (s["chat"].clone(), s["threads"].as_array().unwrap().iter().map(|t| t["session"].as_str().unwrap().to_string()).collect(), s["max_threads"].clone())
    }
    /// The workspace's list says this of the conversation `sid` from now on.
    fn session_is(core: &Core, sid: &str, over: Value) { for s in core.sessions.lock().unwrap().iter_mut().filter(|s| s["id"] == sid) { for (k, v) in over.as_object().unwrap() { s[k.as_str()] = v.clone(); } } }
    fn at_rest() -> Value { json!({ "status": "idle", "pending": 0, "queued": [] }) }
    async fn open_thread(app: &Arc<App>, id: &str, title: Option<&str>) -> Result<Value, ApiError> {
        thread_open(State(app.clone()), Path(id.to_string()), title.map(|t| Json(ThreadBody { title: Some(t.to_string()) }))).await.map(|(code, v)| { assert_eq!(code, StatusCode::CREATED); v.0 })
    }
    async fn close_thread(app: &Arc<App>, id: &str, session: &str) -> Result<Value, ApiError> { thread_close(State(app.clone()), Path((id.to_string(), session.to_string()))).await.map(|v| v.0) }
    fn sid_of(v: &Value) -> String { v["session"]["id"].as_str().unwrap().to_string() }

    /// The record's rules for the conversations: how many at once within its bounds, two by default; a record from
    /// before has none open; the list itself is the service's own — neither a new bot nor an edit sets it.
    #[tokio::test]
    async fn the_record_of_a_bots_conversations() {
        let base = |extra: Value| { let mut v = json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        let before = draft(base(json!({})));
        assert_eq!((before.threads.len(), before.max_threads, before.threads_seq), (0, 2, 0));
        for n in [0, MAX_THREADS_MAX + 1, 100] { let mut b = draft(base(json!({ "max_threads": n }))); assert_eq!(check(&mut b, &nowhere()).unwrap_err(), "chats in a turn at once: 1 to 8", "{n}"); }
        for n in [1, 2, MAX_THREADS_MAX] { let mut b = draft(base(json!({ "max_threads": n }))); assert!(check(&mut b, &nowhere()).is_ok(), "{n}"); }
        assert!(serde_json::from_value::<Bot>(base(json!({ "max_threads": "2" }))).is_err(), "a number sent as text is not taken for one");
        let one: Thread = serde_json::from_value(json!({ "session": "5e550001-0000-4000-8000-000000000000" })).unwrap();
        assert_eq!((one.kind.as_str(), one.created_at), ("chat", 0), "a kind is to come with the tasks and the channels: without one it is a talk with the owner");
        // the settings file names them as they are in the record, with the limit
        let b = Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "Pilot".into(), slug: "pilot".into(), chat_session: Some("5e550001".into()), max_threads: 3,
            threads: vec![Thread { session: "5e550002".into(), kind: "chat".into(), created_at: 1_796_000_000, ..Thread::owners(String::new(), None) }, Thread { session: "5e550003".into(), kind: "task".into(), created_at: 1_796_000_100, ..Thread::owners(String::new(), None) }], ..draft(json!({})) };
        let s = settings_body(&b);
        assert_eq!((s["chat"].clone(), s["threads"].clone(), s["max_threads"].clone()), (json!("5e550001"), json!([{ "session": "5e550002", "kind": "chat", "created_at": 1_796_000_000 }, { "session": "5e550003", "kind": "task", "created_at": 1_796_000_100 }]), json!(3)));
        // a new bot and an edit: the limit is the owner's to set, the list is not
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "max_threads": 3, "threads": [{ "session": "x" }], "threads_seq": 7 })).await);
        assert_eq!((b.max_threads, b.threads.len(), b.threads_seq, named(&core, &b.id)), (3, 0, 0, (Value::Null, vec![], json!(3))));
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let next = ok(edit(json!({ "max_threads": 5, "threads": [{ "session": "5e550009-0000-4000-8000-000000000000" }], "threads_seq": 9 })).await).0;
        assert_eq!((next.max_threads, next.threads.len(), next.threads_seq, named(&core, &b.id).2), (5, 0, 0, json!(5)));
        for n in [0, 9] { assert_eq!(refused(edit(json!({ "max_threads": n })).await), (StatusCode::BAD_REQUEST, "chats in a turn at once: 1 to 8".to_string())); }
        assert_eq!(find(&app, &b.id).ok().unwrap().max_threads, 5, "a refused edit changes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The window of rest of a bot's conversations (`idle_stop_secs`, agentd bots.rs `rest`): not on the screen, set by an
    /// edit — from 0 to a day, anything else refused —, in the settings file only while it is set; a record without it
    /// keeps the shape it had, and its file leaves agentd its own window. `null` sets it back.
    #[tokio::test]
    async fn the_window_of_rest_is_set_by_an_edit_and_goes_to_the_settings_file() {
        let base = |extra: Value| { let mut v = json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        let before = draft(base(json!({})));
        assert_eq!(before.idle_stop_secs, None);
        assert!(serde_json::to_value(&before).unwrap().get("idle_stop_secs").is_none() && settings_body(&before).get("idle_stop_secs").is_none(), "a record without it keeps its shape, and so does its file");
        let refusal = "the idle window of a chat must be 0 to 86400 seconds (0 — the process of an idle chat is not stopped)";
        for n in [-1, IDLE_STOP_MAX + 1] { let mut b = draft(base(json!({ "idle_stop_secs": n }))); assert_eq!(check(&mut b, &nowhere()).unwrap_err(), refusal, "{n}"); }
        for n in [0, 1, 60, IDLE_STOP_MAX] { let mut b = draft(base(json!({ "idle_stop_secs": n }))); assert!(check(&mut b, &nowhere()).is_ok(), "{n}"); assert_eq!(settings_body(&b)["idle_stop_secs"], n); }
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let laid = || serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        assert!(laid().get("idle_stop_secs").is_none());
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        for n in [0, 60] {
            assert_eq!(ok(edit(json!({ "idle_stop_secs": n })).await).0.idle_stop_secs, Some(n));
            assert_eq!(laid()["idle_stop_secs"], n);
        }
        for wrong in [json!(-5), json!(86_401)] { assert_eq!(refused(edit(json!({ "idle_stop_secs": wrong.clone() })).await), (StatusCode::BAD_REQUEST, refusal.to_string()), "{wrong}"); }
        for wrong in [json!("60"), json!(1.5), json!(true)] { assert_eq!(refused(edit(json!({ "idle_stop_secs": wrong.clone() })).await).0, StatusCode::BAD_REQUEST, "{wrong}"); }
        assert_eq!((find(&app, &b.id).ok().unwrap().idle_stop_secs, laid()["idle_stop_secs"].clone()), (Some(60), json!(60)), "a refused edit changes nothing");
        assert_eq!(ok(edit(json!({ "idle_stop_secs": null })).await).0.idle_stop_secs, None);
        assert!(laid().get("idle_stop_secs").is_none(), "set back: agentd's own window");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The budget of a bot's conversations (`budget_thread_usd`, agentd botwaits.rs): a new bot that names none has no limit,
    /// said as 0 (before — $2); a record of before has none — no limit, and its file names none —; set by an edit, from 0 to
    /// 1000 $, anything else refused; in the settings file only while it is set. `null` takes it off.
    #[tokio::test]
    async fn the_budget_of_a_conversation_is_set_and_goes_to_the_settings_file() {
        let base = |extra: Value| { let mut v = json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        let before = draft(base(json!({})));
        assert_eq!(before.budget_thread_usd, None);
        assert!(serde_json::to_value(&before).unwrap().get("budget_thread_usd").is_none() && settings_body(&before).get("budget_thread_usd").is_none(), "a record of before keeps its shape, and so does its file");
        let refusal = "the budget of a chat must be $0 to $1000 (0 — no limit)";
        for v in [json!(-0.5), json!(1000.5)] { let mut b = draft(base(json!({ "budget_thread_usd": v.clone() }))); assert_eq!(check(&mut b, &nowhere()).unwrap_err(), refusal, "{v}"); }
        for v in [0.0, 0.25, 2.0, 1000.0] { let mut b = draft(base(json!({ "budget_thread_usd": v }))); assert!(check(&mut b, &nowhere()).is_ok(), "{v}"); assert_eq!(settings_body(&b)["budget_thread_usd"], v); }
        let (app, core, dir) = rig().await;
        // a new bot that names none: no limit, said — in its file too; one that names one keeps it
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        assert_eq!(b.budget_thread_usd, Some(0.0));
        let laid = || serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        assert_eq!(laid()["budget_thread_usd"], 0.0);
        assert_eq!(ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:green", "budget_thread_usd": 2 })).await).budget_thread_usd, Some(2.0));
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        assert_eq!(ok(edit(json!({ "budget_thread_usd": 0.5 })).await).0.budget_thread_usd, Some(0.5));
        assert_eq!(laid()["budget_thread_usd"], 0.5);
        for wrong in [json!(-1), json!(1001)] { assert_eq!(refused(edit(json!({ "budget_thread_usd": wrong.clone() })).await), (StatusCode::BAD_REQUEST, refusal.to_string()), "{wrong}"); }
        for wrong in [json!("2"), json!(true)] { assert_eq!(refused(edit(json!({ "budget_thread_usd": wrong.clone() })).await).0, StatusCode::BAD_REQUEST, "{wrong}"); }
        assert_eq!((find(&app, &b.id).ok().unwrap().budget_thread_usd, laid()["budget_thread_usd"].clone()), (Some(0.5), json!(0.5)), "a refused edit changes nothing");
        assert_eq!(ok(edit(json!({ "budget_thread_usd": null })).await).0.budget_thread_usd, None);
        assert!(laid().get("budget_thread_usd").is_none(), "taken off: no limit");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A NEW bot has no limit of money: each of its three budgets — of one worker's task, of a conversation, of the day — is 0
    /// unless its request names it (`null` names none), in the record and in the settings file the adapter holds the limits
    /// by. A budget that is named is kept, and a wrong one is refused, not taken for none. What is saved does not widen: a
    /// record that names none still reads as 1 $ a task and 5 $ a day, and an edit that names no budget changes none.
    #[tokio::test]
    async fn a_new_bot_has_no_limit_of_money_unless_it_names_one() {
        let (app, core, dir) = rig().await;
        let base = |name: &str, extra: Value| { let mut v = json!({ "workspace": "orbit-api", "name": name, "avatar": "face:owl:green" }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        let laid = |b: &Bot| serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        let three = |b: &Bot| (b.budget_task_usd, b.budget_thread_usd, b.budget_day_usd);
        let in_file = |v: &Value| (v["budget_task_usd"].as_f64(), v["budget_thread_usd"].as_f64(), v["budget_day_usd"].as_f64());
        // names none — and `null` is none
        for (name, extra) in [("Pilot", json!({})), ("Owl", json!({ "budget_task_usd": null, "budget_thread_usd": null, "budget_day_usd": null }))] {
            let b = ok(make(&app, base(name, extra)).await);
            assert_eq!(three(&b), (0.0, Some(0.0), 0.0), "{name}");
            assert_eq!(in_file(&laid(&b)), (Some(0.0), Some(0.0), Some(0.0)), "{name}");
        }
        // each one named is kept, and the others have no limit
        let mut day = None;
        for (name, field, usd) in [("Task", "budget_task_usd", 1.5), ("Thread", "budget_thread_usd", 2.0), ("Day", "budget_day_usd", 7.0)] {
            let b = ok(make(&app, base(name, json!({ field: usd }))).await);
            let want = |f: &str| if f == field { usd } else { 0.0 };
            assert_eq!(three(&b), (want("budget_task_usd"), Some(want("budget_thread_usd")), want("budget_day_usd")), "{name}");
            assert_eq!(in_file(&laid(&b)), (Some(want("budget_task_usd")), Some(want("budget_thread_usd")), Some(want("budget_day_usd"))), "{name}");
            day = Some(b);
        }
        // a wrong budget is a refusal, not "none"
        for (wrong, field) in [(json!("many"), "budget_day_usd"), (json!(true), "budget_task_usd"), (json!(-1), "budget_thread_usd"), (json!(1000.5), "budget_day_usd")] {
            assert_eq!(refused(make(&app, base("Wrong", json!({ field: wrong.clone() }))).await).0, StatusCode::BAD_REQUEST, "{field}: {wrong}");
        }
        assert!(!load(&app).unwrap().iter().any(|b| b.name == "Wrong"));
        // what is saved does not widen: a record that names none reads as before, an edit that names no budget changes none
        assert_eq!(three(&draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }))), (1.0, None, 5.0));
        let day = day.unwrap();
        let next = ok(update(State(app.clone()), Path(day.id.clone()), Json(json!({ "max_workers": 3 }))).await).0;
        assert_eq!((three(&next), in_file(&laid(&next)), next.max_workers), ((0.0, Some(0.0), 7.0), (Some(0.0), Some(0.0), Some(7.0)), 3));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The engines a bot gives work to: a list of the catalog's engines, each once — checked against the workspace's
    /// catalog where it adds one —, in the settings file only when the record has it. A record of before has none, and its
    /// file names none (agentd starts its workers on Claude Code); a new bot gets its chat's engine; an edit sets them,
    /// and cannot take the list away.
    #[tokio::test]
    async fn the_engines_of_the_workers_are_checked_and_go_to_the_settings_file() {
        let base = |extra: Value| { let mut v = json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }); for (k, x) in extra.as_object().unwrap() { v[k] = x.clone(); } v };
        let before = draft(base(json!({})));
        assert!(before.worker_engines.is_none() && serde_json::to_value(&before).unwrap().get("worker_engines").is_none() && settings_body(&before).get("worker_engines").is_none(), "a record of before keeps its shape, and so does its file");
        for (v, says) in [(json!([]), "the workers need at least one engine: claude, codex, pi, omp, antigravity or dsh"), (json!(["codex", "gemini"]), "“gemini” is not an engine for workers: claude, codex, pi, omp, antigravity or dsh"), (json!(["codex", " codex"]), "the workers' engine “Codex” is named twice")] {
            let mut b = draft(base(json!({ "worker_engines": v.clone() })));
            assert_eq!(check(&mut b, &nowhere()).unwrap_err(), says, "{v}");
        }
        assert!(serde_json::from_value::<Bot>(base(json!({ "worker_engines": "codex" }))).is_err(), "not a list");
        let mut b = draft(base(json!({ "worker_engines": [" codex", "claude"] })));
        check(&mut b, &nowhere()).unwrap();
        assert_eq!((b.worker_engines.clone(), settings_body(&b)["worker_engines"].clone()), (Some(vec!["codex".to_string(), "claude".into()]), json!(["codex", "claude"])));
        // against the catalog: an engine added must be listed and installed; one the record had is not judged again
        let cat = Catalog::Read(adapter_catalog());
        let mk = |agent: &str, engines: &[&str]| Bot { workspace: "orbit-api".into(), agent: agent.into(), worker_engines: Some(engines.iter().map(|e| e.to_string()).collect()), ..draft(json!({})) };
        assert_eq!(fit_workers(&mk("claude", &["claude", "codex", "pi", "antigravity"]), None, &cat), Ok(()));
        assert_eq!(fit_workers(&mk("claude", &["claude", "omp"]), None, &cat).unwrap_err(), "the engine “Oh My Pi” is not installed in orbit-api — install it in the workspace or remove it from the workers' engines");
        assert_eq!(fit_workers(&mk("claude", &["omp", "claude"]), Some(&mk("claude", &["claude", "omp"])), &cat), Ok(()), "what is not added is not judged again");
        let no_codex = Catalog::Read(adapter_catalog().into_iter().filter(|e| e["id"] != "codex").collect());
        assert!(fit_workers(&mk("claude", &["codex"]), None, &no_codex).unwrap_err().starts_with("there is no engine “Codex” in the workspace orbit-api"));
        // without the catalog: the bot's own engine and Claude Code, which the service knows
        let unread = Catalog::Unread("the workspace is stopped".into());
        assert_eq!(fit_workers(&mk("codex", &["codex", "claude"]), None, &unread), Ok(()));
        assert!(fit_workers(&mk("claude", &["claude", "pi"]), None, &unread).unwrap_err().contains("and that was not read (the workspace is stopped)"));
        assert_eq!(fit_workers(&Bot { worker_engines: None, ..mk("claude", &[]) }, None, &unread), Ok(()), "a record of before");
        // an adapter from before the engines of workers says nothing of them in its catalog, and nothing is refused for it
        assert!(adapter_catalog().iter().all(|e| e.get("worker").is_none()));
        // through the service (a bot whose workers run on the engines of its list alone: a new bot is on any installed
        // engine unless it says otherwise — `a_new_bot_is_open_as_at_orca`)
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "worker_any": false })).await);
        assert_eq!(b.worker_engines, Some(vec!["claude".to_string()]), "a new bot: its chat's engine");
        let laid = || serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        assert_eq!(laid()["worker_engines"], json!(["claude"]));
        let owl = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:green", "agent": "codex", "mode": "full" })).await);
        assert_eq!(owl.worker_engines, Some(vec!["codex".to_string()]));
        let named = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Lark", "avatar": "face:owl:green", "worker_engines": ["pi", "claude"] })).await);
        assert_eq!(named.worker_engines, Some(vec!["pi".to_string(), "claude".into()]));
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Wren", "avatar": "face:owl:green", "worker_engines": ["omp"] })).await).1, "the engine “Oh My Pi” is not installed in orbit-api — install it in the workspace or remove it from the workers' engines");
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        assert_eq!(ok(edit(json!({ "worker_engines": ["codex", "claude"] })).await).0.worker_engines, Some(vec!["codex".to_string(), "claude".into()]));
        assert_eq!(laid()["worker_engines"], json!(["codex", "claude"]));
        assert_eq!(refused(edit(json!({ "worker_engines": ["omp"] })).await), (StatusCode::BAD_REQUEST, "the engine “Oh My Pi” is not installed in orbit-api — install it in the workspace or remove it from the workers' engines".to_string()));
        assert_eq!(refused(edit(json!({ "worker_engines": null })).await), (StatusCode::BAD_REQUEST, "the workers' engines must be a list: claude, codex, pi, omp, antigravity, dsh".to_string()));
        assert_eq!((find(&app, &b.id).ok().unwrap().worker_engines, laid()["worker_engines"].clone()), (Some(vec!["codex".to_string(), "claude".into()]), json!(["codex", "claude"])), "a refused edit changes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A refusal of one field of a bot's record names the field: `{error, field}`, and the form puts the words at it — on an
    /// edit and on a create, whatever judged it: the record's rules, the catalog, the name taken, the options of the memory
    /// and the access. A refusal of no field (no such bot) names none and is what it was.
    #[tokio::test]
    async fn a_refusal_of_a_field_of_the_record_names_the_field() {
        use axum::response::IntoResponse;
        let (app, _core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "worker_any": false })).await);
        let _ = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await);
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        for (v, field) in [
            (json!({ "worker_engines": ["omp"] }), "worker_engines"), (json!({ "worker_engines": null }), "worker_engines"), (json!({ "worker_engines": ["gemini"] }), "worker_engines"), (json!({ "worker_any": "yes" }), "worker_any"), (json!({ "worker_any": null }), "worker_any"),
            (json!({ "budget_thread_usd": 1001 }), "budget_thread_usd"), (json!({ "budget_day_usd": -1 }), "budget_day_usd"), (json!({ "max_threads": 0 }), "max_threads"), (json!({ "max_workers": 9 }), "max_workers"), (json!({ "idle_stop_secs": -5 }), "idle_stop_secs"),
            (json!({ "memory": { "flush_pct": 61 } }), "memory.flush_pct"), (json!({ "memory": { "nightmares": true } }), "memory"), (json!({ "access": { "selected": ["../x"] } }), "access.selected"), (json!({ "access": { "write": "yes" } }), "access.write"),
            (json!({ "agent": "codex", "mode": "dispatcher" }), "mode"), (json!({ "agent": "nowhere" }), "agent"), (json!({ "account": "claude-1a2b3c4d", "agent": "codex", "mode": "full" }), "account"),
            (json!({ "name": "" }), "name"), (json!({ "name": "owl" }), "name"), (json!({ "avatar": "pilot" }), "avatar"), (json!({ "model": "a b" }), "model"), (json!({ "workspace": "elsewhere" }), "workspace"), (json!({ "soul": 5 }), "soul"),
        ] {
            assert_eq!(field_of(edit(v.clone()).await), Some(field), "{v}");
        }
        assert_eq!(refused(edit(json!({ "name": "owl" })).await).0, StatusCode::CONFLICT, "the name taken: its status as it was");
        for (v, field) in [(json!({ "workspace": "orbit-api", "name": "Wren", "avatar": "face:owl:green", "worker_engines": ["omp"] }), "worker_engines"), (json!({ "workspace": "", "name": "Wren", "avatar": "face:owl:green" }), "workspace"), (json!({ "workspace": "orbit-api", "name": "Wren" }), "avatar"), (json!({ "workspace": "orbit-api", "name": "owl", "avatar": "face:owl:green" }), "name"), (json!({ "workspace": "orbit-api", "name": "Wren", "avatar": "face:owl:green", "worker_any": 1 }), "worker_any")] {
            assert_eq!(field_of(make(&app, v.clone()).await), Some(field), "{v}");
        }
        assert_eq!(field_of(update(State(app.clone()), Path("000000000000".to_string()), Json(json!({ "max_threads": 3 }))).await), None, "no such bot: no field");
        // the body
        let body = |r: axum::response::Response| async move { (r.status(), crate::i18n::bare(serde_json::from_slice::<Value>(&axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap()).unwrap())) };
        assert_eq!(body(edit(json!({ "max_threads": 0 })).await.unwrap_err().into_response()).await, (StatusCode::BAD_REQUEST, json!({ "error": "chats in a turn at once: 1 to 8", "field": "max_threads" })));
        assert_eq!(body(Refusal::from(not_found()).into_response()).await, (StatusCode::NOT_FOUND, json!({ "error": "bot not found" })));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---------- a bot open by default; the owner's switches narrow it ----------

    /// The catalog of an adapter that knows the engines of workers (agentd engines.rs `entry`: `worker` an object, null where no
    /// worker runs — DeepSeek Harness on an older adapter): Oh My Pi is not installed, and Codex only when `codex`.
    fn worker_catalog(codex: bool) -> Vec<Value> {
        let worker = json!({ "modes": {}, "ranks": {}, "pool": true });
        let mut out: Vec<Value> = adapter_catalog().into_iter().map(|mut e| { e["worker"] = worker.clone(); e }).collect();
        out[1]["installed"] = json!(codex);
        out.push(json!({ "id": "dsh", "title": "DeepSeek Harness", "protocol": "acp", "installed": true, "bot": null, "worker": null }));
        out
    }
    /// … and of a newer adapter, where DeepSeek Harness carries a worker (and no bot); installed when `dsh`.
    fn worker_catalog_150(dsh: bool) -> Vec<Value> {
        let mut out = worker_catalog(true);
        if let Some(e) = out.iter_mut().find(|e| e["id"] == "dsh") { e["worker"] = json!({ "modes": {}, "ranks": {}, "pool": false }); e["installed"] = json!(dsh); }
        out
    }

    /// DeepSeek Harness is an engine of workers: a bot's record may name it among `worker_engines` — added, the catalog judges
    /// it as any engine —, and a bot on any installed engine has it in its file where the catalog of an adapter that runs
    /// workers there says it is installed: in the catalog's order, or first where the bot's order puts it. Not where it is not
    /// installed, nor where the adapter is an older one (`worker: null`).
    #[test]
    fn deepseek_harness_is_an_engine_of_workers() {
        let mk = |agent: &str, engines: &[&str], any: bool| Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "Pilot".into(), slug: "pilot".into(), avatar: "face:owl:green".into(), agent: agent.into(), worker_engines: Some(engines.iter().map(|e| e.to_string()).collect()), worker_any: any, ..draft(json!({})) };
        let said = |b: &Bot, c: &[Value]| workers_by_catalog(b, Some(c)).map(|l| json!(l));
        let cat = worker_catalog_150(true);
        assert_eq!(said(&mk("claude", &["claude"], true), &cat), Some(json!(["claude", "codex", "pi", "antigravity", "dsh"])));
        assert_eq!(said(&mk("claude", &["dsh"], true), &cat), Some(json!(["dsh", "claude", "codex", "pi", "antigravity"])));
        assert_eq!(said(&mk("claude", &["dsh"], true), &worker_catalog_150(false)), Some(json!(["claude", "codex", "pi", "antigravity"])), "not installed");
        assert_eq!(said(&mk("claude", &["dsh"], true), &worker_catalog(true)), Some(json!(["claude", "codex", "pi", "antigravity"])), "an adapter of before");
        // the record names it; added, the catalog judges it
        let mut b = mk("claude", &["claude", "dsh"], false);
        check(&mut b, &nowhere()).unwrap();
        assert_eq!((fit_workers(&b, None, &Catalog::Read(cat)), settings_body(&b)["worker_engines"].clone()), (Ok(()), json!(["claude", "dsh"])));
        assert_eq!(fit_workers(&b, None, &Catalog::Read(worker_catalog_150(false))).unwrap_err(), "the engine “DeepSeek Harness” is not installed in orbit-api — install it in the workspace or remove it from the workers' engines");
        assert_eq!(check(&mut mk("claude", &["dsh", "deepseek"], false), &nowhere()).unwrap_err(), "“deepseek” is not an engine for workers: claude, codex, pi, omp, antigravity or dsh");
    }
    /// What `what` says once it holds, waited for a while (the passes that lay the files again run in the background).
    async fn until(what: impl Fn() -> bool) -> bool { for _ in 0..300 { if what() { return true } tokio::time::sleep(Duration::from_millis(10)).await; } what() }
    /// A pass of the files of workspace `ws` that has asked for the catalog (`asked` — how many times it had been asked before) is over.
    async fn pass_over(app: &App, core: &Core, ws: &str, asked: usize) {
        assert!(until(|| core.catalog_asked.load(Ordering::Relaxed) > asked).await, "no pass asked for the catalog");
        let pass = || app.bots.expanding.lock().unwrap().get(ws).cloned();
        assert!(until(|| pass().is_some_and(|m| m.try_lock().is_ok())).await, "the pass did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    /// What a catalog says of the engines of a bot on any installed engine's workers: those a worker may run on, the order's first
    /// leading, else the bot's own engine, then the catalog's order — not an engine that is not installed, not one where no worker
    /// runs (DeepSeek Harness on an older adapter). A catalog of an adapter from before the engines of workers: the saved list. No
    /// catalog, or one where every engine of workers reads as not installed (the adapter's detection out of time): nothing — no list
    /// is laid from it (`workers_for_file`). A bot not on any installed engine — and a record of before — has its file as before. The
    /// list is only the order: not judged by the catalog, its ids still the engines of workers; turned off, it narrows the bot and is
    /// not judged either.
    #[test]
    fn what_the_catalog_says_of_a_bot_on_any_installed_engine() {
        let cat = worker_catalog(true);
        let mk = |agent: &str, engines: Option<&[&str]>, any: bool| Bot { id: "a1b2c3d4e5f6".into(), workspace: "orbit-api".into(), name: "Pilot".into(), slug: "pilot".into(), avatar: "face:owl:green".into(), agent: agent.into(), worker_engines: engines.map(|l| l.iter().map(|e| e.to_string()).collect()), worker_any: any, ..draft(json!({})) };
        let said = |b: &Bot, c: Option<&[Value]>| workers_by_catalog(b, c).map(|l| json!(l));
        assert_eq!(said(&mk("claude", Some(&["pi"]), true), Some(&cat)), Some(json!(["pi", "claude", "codex", "antigravity"])));
        assert_eq!(said(&mk("codex", Some(&["codex"]), true), Some(&cat)), Some(json!(["codex", "claude", "pi", "antigravity"])));
        // the order's first where no worker may run: the bot's own engine leads; where it may not either, the catalog's order
        assert_eq!(said(&mk("antigravity", Some(&["omp"]), true), Some(&cat)), Some(json!(["antigravity", "claude", "codex", "pi"])));
        assert_eq!(said(&mk("dsh", Some(&["omp"]), true), Some(&cat)), Some(json!(["claude", "codex", "pi", "antigravity"])));
        assert_eq!(said(&mk("dsh", None, true), Some(&cat)), Some(json!(["claude", "codex", "pi", "antigravity"])));
        // an engine not installed is left out
        assert_eq!(said(&mk("claude", Some(&["codex"]), true), Some(&worker_catalog(false))), Some(json!(["claude", "pi", "antigravity"])));
        // an adapter from before the engines of workers: the saved list
        assert_eq!(said(&mk("claude", Some(&["pi"]), true), Some(&adapter_catalog())), Some(json!(["pi"])));
        // no catalog, or one where every engine of workers reads as not installed: nothing to lay a list from
        let timed_out: Vec<Value> = worker_catalog(true).into_iter().map(|mut e| { e["installed"] = json!(false); e }).collect();
        assert_eq!((said(&mk("claude", Some(&["pi"]), true), None), said(&mk("claude", Some(&["pi"]), true), Some(&timed_out))), (None, None));
        assert!(!says_workers(&timed_out) && says_workers(&cat) && says_workers(&adapter_catalog()));
        // the file: the list laid for it, or — nothing known of the workspace, the bot's first file — its saved order
        let body = |b: &Bot, w: Option<&[&str]>| { let w: Option<Vec<String>> = w.map(|l| l.iter().map(|e| e.to_string()).collect()); let v = settings_body_laid(b, w.as_deref()); (v["worker_engines"].clone(), v["worker_any"].clone()) };
        assert_eq!(body(&mk("claude", Some(&["pi"]), true), Some(&["pi", "claude", "codex"])), (json!(["pi", "claude", "codex"]), json!(true)));
        assert_eq!((body(&mk("claude", Some(&["pi", "codex"]), true), None).0, body(&mk("codex", None, true), None).0), (json!(["pi", "codex"]), json!(["codex"])));
        assert_eq!(settings_body(&mk("claude", Some(&["pi"]), true))["worker_engines"], json!(["pi"]));
        // not on any installed engine: the list as saved, whatever is laid; a record of before has none
        assert_eq!(body(&mk("claude", Some(&["pi", "omp"]), false), Some(&["claude"])), (json!(["pi", "omp"]), json!(false)));
        assert!(settings_body_laid(&mk("claude", None, false), None).get("worker_engines").is_none());
        let laid = workers_by_catalog(&mk("claude", Some(&["claude"]), true), Some(&cat));
        let (bytes, _) = ok(settings_file_with(&mk("claude", Some(&["claude"]), true), &json!({}), &[], None, true, laid.as_deref()));
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!((v["worker_engines"].clone(), v["worker_any"].clone()), (json!(["claude", "codex", "pi", "antigravity"]), json!(true)));
        // the order is not judged by the catalog — read or not —, but its ids are the engines of workers
        assert_eq!(fit_workers(&mk("claude", Some(&["omp"]), true), None, &Catalog::Read(cat.clone())), Ok(()));
        assert_eq!(fit_workers(&mk("claude", Some(&["pi"]), true), None, &Catalog::Unread(STOPPED.into())), Ok(()));
        let mut odd = mk("claude", Some(&["gemini"]), true);
        assert_eq!(check(&mut odd, &nowhere()).unwrap_err().field, "worker_engines");
        // turned off, the list narrows a bot that could use every installed engine: neither an engine not installed nor a catalog
        // unread refuses it; a bot that was not on any installed engine has what it adds judged, as before
        let was_any = mk("claude", Some(&["omp"]), true);
        assert_eq!(fit_workers(&mk("claude", Some(&["omp", "codex"]), false), Some(&was_any), &Catalog::Read(worker_catalog(false))), Ok(()));
        assert_eq!(fit_workers(&mk("claude", Some(&["omp", "pi"]), false), Some(&was_any), &Catalog::Unread(STOPPED.into())), Ok(()));
        assert!(fit_workers(&mk("claude", Some(&["claude", "omp"]), false), Some(&mk("claude", Some(&["claude"]), false)), &Catalog::Read(cat.clone())).unwrap_err().contains("“Oh My Pi” is not installed"));
        assert_eq!(fit_workers(&mk("claude", Some(&["omp"]), false), Some(&mk("claude", Some(&["omp"]), false)), &Catalog::Read(cat)), Ok(()));
    }

    /// An old record reads as it was: not on any installed engine, no writing — and so does its file. Nothing is widened for it:
    /// an edit of another field keeps both.
    #[tokio::test]
    async fn a_record_of_before_keeps_what_it_has() {
        let old = json!({ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot", "slug": "pilot", "home": "/home/coder/.agentverse/bots/pilot", "avatar": "face:owl:green", "agent": "claude", "mode": "full", "worker_engines": ["claude"] });
        let b = draft(old.clone());
        assert_eq!((b.worker_any, b.access.clone()), (false, Access::default()));
        assert!(!Access::default().write, "what a record without `access` reads as does not write");
        assert_eq!(draft(serde_json::to_value(&b).unwrap()), b, "read back unchanged");
        assert_eq!(serde_json::to_value(&b).unwrap()["worker_any"], json!(false), "and every answer names it");
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        app.store.put_kv(KEY, &json!([old])).unwrap();
        let listed = ok(list(State(app.clone())).await).0;
        assert_eq!((listed["bots"][0]["worker_any"].clone(), listed["bots"][0]["access"]["write"].clone(), listed["bots"][0]["worker_engines"].clone()), (json!(false), json!(false), json!(["claude"])));
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await).0;
        assert_eq!((next.worker_any, next.access.write, next.worker_engines.clone()), (false, false, Some(vec!["claude".to_string()])));
        let s: Value = serde_json::from_str(&file(&core, "/home/coder/.cloudos/bots/a1b2c3d4e5f6.json").unwrap()).unwrap();
        assert_eq!((s["worker_any"].clone(), s["worker_engines"].clone(), s["access"]["write"].clone()), (json!(false), json!(["claude"]), json!(false)));
        // … nor does a look at the running workspaces lay it from the catalog
        let puts = core.puts.load(Ordering::Relaxed);
        on_running(&app, &["orbit-api".to_string()]);
        settled(&app).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(core.puts.load(Ordering::Relaxed), puts);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A new bot: its workers run on any engine installed in the workspace and it may write to the other conversations — unless
    /// its request says otherwise. A request that names the engines of the workers (a client of before chose a list) keeps them;
    /// one that names `worker_any` or `access.write` is taken at its word.
    #[tokio::test]
    async fn a_new_bot_is_open_as_at_orca() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let settings = |id: &str| -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{id}.json")).unwrap()).unwrap() };
        let open = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        assert_eq!((open.worker_any, open.worker_engines.clone(), open.access.clone()), (true, Some(vec!["claude".to_string()]), Access { conversations: "all".into(), selected: Vec::new(), write: true }));
        let s = settings(&open.id);
        assert_eq!((s["worker_any"].clone(), s["worker_engines"].clone(), s["access"].clone()), (json!(true), json!(["claude", "codex", "pi", "antigravity"]), json!({ "conversations": "all", "selected": [], "write": true })));
        // the engines of the workers named: their list alone; an access that does not name `write`: it writes
        let listed = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Lark", "avatar": "face:owl:green", "worker_engines": ["pi", "claude"], "access": { "conversations": "selected", "selected": [C1] } })).await);
        assert_eq!((listed.worker_any, listed.access.clone()), (false, Access { conversations: "selected".into(), selected: vec![C1.into()], write: true }));
        assert_eq!((settings(&listed.id)["worker_any"].clone(), settings(&listed.id)["worker_engines"].clone()), (json!(false), json!(["pi", "claude"])));
        // named: as named
        let shut = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Wren", "avatar": "face:owl:green", "worker_any": false, "access": { "write": false } })).await);
        assert_eq!((shut.worker_any, shut.worker_engines.clone(), shut.access.write), (false, Some(vec!["claude".to_string()]), false));
        assert_eq!((settings(&shut.id)["worker_engines"].clone(), settings(&shut.id)["access"]["write"].clone()), (json!(["claude"]), json!(false)));
        let both = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Finch", "avatar": "face:owl:green", "worker_any": true, "worker_engines": ["omp"] })).await);
        assert_eq!((both.worker_any, both.worker_engines.clone()), (true, Some(vec!["omp".to_string()])), "the order is not judged: Oh My Pi is not installed");
        assert_eq!(settings(&both.id)["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        // `null` names nothing
        let blank = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Robin", "avatar": "face:owl:green", "worker_any": null, "worker_engines": null, "access": null })).await);
        assert!(blank.worker_any && blank.access.write && blank.worker_engines == Some(vec!["claude".to_string()]));
        // not a yes or a no: refused, at the switch
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Kite", "avatar": "face:owl:green", "worker_any": "yes" })).await), (StatusCode::BAD_REQUEST, ANY_NOT_BOOL.to_string()));
        // the health names it: the app shows the switch only then
        assert!(crate::api::health(State(app.clone())).await.0["features"].as_array().unwrap().iter().any(|f| f == "worker_any"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The voice he speaks with in a conversation: one of the model's, chosen at the creation or later; none — the model's own, and a record of before.
    #[tokio::test]
    async fn a_bot_is_given_a_voice() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "voice": "juniper" })).await);
        assert_eq!(b.voice, "juniper");
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        assert_eq!(ok(edit(json!({ "voice": " cove " })).await).0.voice, "cove");
        assert_eq!(ok(edit(json!({ "name": "Pilot" })).await).0.voice, "cove", "an edit that does not name it leaves it");
        assert_eq!(refused(edit(json!({ "voice": "cedar" })).await).0, StatusCode::BAD_REQUEST);
        let none = ok(edit(json!({ "voice": "" })).await).0;
        assert_eq!((none.voice.as_str(), serde_json::to_value(&none).unwrap().get("voice")), ("", None));
        assert_eq!(ok(edit(json!({ "voice": null })).await).0.voice, "");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Any installed engine" is the owner's switch: on, the list is only the order and the file carries the workspace's
    /// engines; off, the list is the workers' engines again — a narrowing, refused neither for an engine not installed nor for a
    /// workspace stopped (the catalog unread).
    #[tokio::test]
    async fn the_owner_turns_any_installed_engine_on_and_off() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "worker_engines": ["claude"] })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        assert_eq!((b.worker_any, settings()["worker_engines"].clone()), (false, json!(["claude"])));
        let on = ok(edit(json!({ "worker_any": true, "worker_engines": ["pi"] })).await).0;
        assert_eq!((on.worker_any, on.worker_engines.clone()), (true, Some(vec!["pi".to_string()])));
        assert_eq!((settings()["worker_any"].clone(), settings()["worker_engines"].clone()), (json!(true), json!(["pi", "claude", "codex", "antigravity"])));
        // while it is on, an engine not installed may lead the order
        assert_eq!(ok(edit(json!({ "worker_engines": ["omp"] })).await).0.worker_engines, Some(vec!["omp".to_string()]));
        assert_eq!(settings()["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        // off: a narrowing — an engine not installed in the list is no refusal (the adapter fails closed on it)
        let off = ok(edit(json!({ "worker_any": false })).await).0;
        assert_eq!((off.worker_any, settings()["worker_any"].clone(), settings()["worker_engines"].clone()), (false, json!(false), json!(["omp"])));
        let on = ok(edit(json!({ "worker_any": true, "worker_engines": ["claude"] })).await).0;
        assert!(on.worker_any);
        // … nor is a workspace stopped: the edit is saved, and its file written once the workspace runs
        core.stopped.store(true, Ordering::Relaxed);
        let off = ok(edit(json!({ "worker_any": false, "worker_engines": ["codex", "pi"] })).await).0;
        assert_eq!((off.worker_any, off.worker_engines.clone(), stale_ids(&app)), (false, Some(vec!["codex".to_string(), "pi".into()]), vec![b.id.clone()]));
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!((settings()["worker_any"].clone(), settings()["worker_engines"].clone()), (json!(false), json!(["codex", "pi"])));
        // what a bot that was not on any installed engine adds is judged, as before
        assert!(refused(edit(json!({ "worker_engines": ["codex", "omp"] })).await).1.contains("“Oh My Pi” is not installed"));
        // a yes or a no, nothing else
        for v in [json!("yes"), json!(1), json!(null)] { assert_eq!(field_of(edit(json!({ "worker_any": v.clone() })).await), Some("worker_any"), "{v}"); }
        assert!(!find(&app, &b.id).unwrap().worker_any);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An engine installed in the workspace later reaches the bots on any installed engine without the owner's doing: the hub's
    /// snapshot of the workspace carries a new stamp of its catalog, and their files are laid again from the catalog read then —
    /// in the background, each file whose list changes, and no file of a bot that is not on any installed engine. A catalog that
    /// cannot be read writes nothing; a write that fails marks the file stale, as an edit's does.
    #[tokio::test]
    async fn an_engine_installed_later_reaches_the_bots_on_any_installed_engine() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(false));
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "hub": true, "engines_v": 1 })]);
        let open = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let listed = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Lark", "avatar": "face:owl:green", "worker_engines": ["claude"] })).await);
        let settings = |id: &str| -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{id}.json")).unwrap()).unwrap() };
        assert_eq!(settings(&open.id)["worker_engines"], json!(["claude", "pi", "antigravity"]));
        let snap = |v: u64| json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": v }).to_string();
        // Codex is installed: the next snapshot carries a new stamp
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let (puts, asked) = (core.puts.load(Ordering::Relaxed), core.catalog_asked.load(Ordering::Relaxed));
        crate::hub::take_in(&app, "orbit-api", &snap(2), &mut None);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(settings(&open.id)["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        assert_eq!((core.puts.load(Ordering::Relaxed), settings(&listed.id)["worker_engines"].clone()), (puts + 1, json!(["claude"])), "the bot on any installed engine alone");
        // the same stamp: nothing is read, nothing written
        let (puts, asked) = (core.puts.load(Ordering::Relaxed), core.catalog_asked.load(Ordering::Relaxed));
        crate::hub::take_in(&app, "orbit-api", &snap(2), &mut None);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!((core.puts.load(Ordering::Relaxed), core.catalog_asked.load(Ordering::Relaxed)), (puts, asked));
        // a new stamp with the catalog unread: the file keeps what it has
        core.catalog_down.store(true, Ordering::Relaxed);
        crate::hub::take_in(&app, "orbit-api", &snap(3), &mut None);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!((core.puts.load(Ordering::Relaxed), settings(&open.id)["worker_engines"].clone()), (puts, json!(["claude", "codex", "pi", "antigravity"])));
        // … and the next look at the running workspaces lays it, from the catalog read then (Codex removed meanwhile)
        core.catalog_down.store(false, Ordering::Relaxed);
        *core.catalog.lock().unwrap() = Some(worker_catalog(false));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        on_running(&app, &["orbit-api".to_string()]);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(settings(&open.id)["worker_engines"], json!(["claude", "pi", "antigravity"]));
        // a write that fails: the file is marked stale, and the look at the stale files writes it
        core.put_fails.store(true, Ordering::Relaxed);
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        crate::hub::take_in(&app, "orbit-api", &snap(4), &mut None);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(stale_ids(&app), [open.id.clone()]);
        core.put_fails.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!((settings(&open.id)["worker_engines"].clone(), stale_ids(&app)), (json!(["claude", "codex", "pi", "antigravity"]), Vec::<String>::new()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A workspace seen running anew has the files of its bots on any installed engine laid from its catalog read then, once: its
    /// catalog may have changed while it was stopped. Another look while it runs reads nothing; a catalog that cannot be read is
    /// tried again at the next look; a service that has not written a file itself (after its start) writes it.
    #[tokio::test]
    async fn a_workspace_seen_running_anew_lays_the_files_from_its_catalog_once() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let open = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", open.id)).unwrap()).unwrap() };
        let (ws, none) = (["orbit-api".to_string()], [] as [String; 0]);
        let counts = || (core.puts.load(Ordering::Relaxed), core.catalog_asked.load(Ordering::Relaxed));
        // the first look: the catalog is read, and the file — the same list — is not written again
        let (puts, asked) = counts();
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(counts(), (puts, asked + 1));
        on_running(&app, &ws);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(counts(), (puts, asked + 1), "once while it runs");
        // stopped; Codex removed meanwhile; running again: laid from the catalog read then
        on_running(&app, &none);
        *core.catalog.lock().unwrap() = Some(worker_catalog(false));
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked + 1).await;
        assert_eq!((settings()["worker_engines"].clone(), core.puts.load(Ordering::Relaxed)), (json!(["claude", "pi", "antigravity"]), puts + 1));
        // stopped again, and its catalog unread at the start: nothing written — and the next look tries again
        on_running(&app, &none);
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        core.catalog_down.store(true, Ordering::Relaxed);
        let (puts, asked) = counts();
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!((counts(), settings()["worker_engines"].clone()), ((puts, asked + 1), json!(["claude", "pi", "antigravity"])));
        core.catalog_down.store(false, Ordering::Relaxed);
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked + 1).await;
        assert_eq!(settings()["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        // a service just started has written none of the files itself: the first look writes them
        on_running(&app, &none);
        app.bots.workers_written.lock().unwrap().clear();
        let (puts, asked) = counts();
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(core.puts.load(Ordering::Relaxed), puts + 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The catalog the adapter's detection gives when it runs out of time: every engine reads as not installed.
    fn timed_out_catalog() -> Vec<Value> { worker_catalog(true).into_iter().map(|mut e| { e["installed"] = json!(false); e }).collect() }

    /// Losing the catalog never narrows a bot on any installed engine — the adapter would stop the workers of every engine its file
    /// leaves out and tell the bot the owner narrowed them. A file laid with no catalog that can say (none kept, or one where every
    /// engine reads as not installed) carries the list this service wrote last, led by the order as it is now; after a start of
    /// the service, the list of the file the workspace holds; the saved order only for a bot's first file. A pass of the
    /// background with such a catalog writes nothing and leaves the workspace to the next look.
    #[tokio::test]
    async fn losing_the_catalog_never_narrows_a_bots_workers() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let settings = |id: &str| -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{id}.json")).unwrap()).unwrap() };
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        assert_eq!(settings(&b.id)["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        // the detection runs out of time, and no catalog is kept (the workspace stopped meanwhile): an edit, a pause write the list
        // written last
        *core.catalog.lock().unwrap() = Some(timed_out_catalog());
        app.bots.catalogs.lock().unwrap().clear();
        let _ = ok(edit(json!({ "max_workers": 3 })).await);
        assert_eq!(settings(&b.id)["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        let _ = ok(save_and_write(&app, &b.id, |x| { x.paused = true; x.paused_at = Some(1); x.paused_by = Some("owner".into()); true }).await);
        assert_eq!((settings(&b.id)["worker_engines"].clone(), settings(&b.id)["paused"]["by"].clone()), (json!(["claude", "codex", "pi", "antigravity"]), json!("owner")));
        // … led by the order as it is now (the edit that names the order reads the catalog it judges by: that one says nothing either)
        let _ = ok(edit(json!({ "worker_engines": ["pi"] })).await);
        assert_eq!(settings(&b.id)["worker_engines"], json!(["pi", "claude", "codex", "antigravity"]));
        // a pass of the background reads it: nothing written, and the workspace is left to the next look
        let (puts, asked) = (core.puts.load(Ordering::Relaxed), core.catalog_asked.load(Ordering::Relaxed));
        on_running(&app, &["orbit-api".to_string()]);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert!(core.puts.load(Ordering::Relaxed) == puts && !app.bots.expanded.lock().unwrap().contains("orbit-api"));
        // the service has just started: nothing written by it, nothing kept — the file the workspace holds is what the adapter
        // enforces
        app.bots.workers_written.lock().unwrap().clear();
        let _ = ok(edit(json!({ "max_workers": 4 })).await);
        assert_eq!(settings(&b.id)["worker_engines"], json!(["pi", "claude", "codex", "antigravity"]));
        // a bot's first file with no catalog at all: its saved order, nothing else being known of it
        core.catalog_down.store(true, Ordering::Relaxed);
        let first = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Lark", "avatar": "face:owl:green" })).await);
        assert_eq!((settings(&first.id)["worker_any"].clone(), settings(&first.id)["worker_engines"].clone()), (json!(true), json!(["claude"])));
        // the catalog back: the next look lays both from it
        core.catalog_down.store(false, Ordering::Relaxed);
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        on_running(&app, &["orbit-api".to_string()]);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!((settings(&b.id)["worker_engines"].clone(), settings(&first.id)["worker_engines"].clone()), (json!(["pi", "claude", "codex", "antigravity"]), json!(["claude", "codex", "pi", "antigravity"])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A write of a bot's settings file never waits for the workspace's catalog: an edit, a pause, a write by a look lay it from
    /// the catalog the service keeps, however old — and a catalog that is not current has the next look read it anew, in the
    /// background. A new bot's file is laid from the reading its create made for the engine: one reading, not two.
    #[tokio::test]
    async fn an_urgent_write_does_not_wait_for_the_catalog() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(false));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        assert_eq!(core.catalog_asked.load(Ordering::Relaxed), 1, "the create's reading is the file's");
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let ws = ["orbit-api".to_string()];
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", 1).await;
        // the kept catalog is no longer current (old, and read under another stamp); Codex installed meanwhile
        if let Some(k) = app.bots.catalogs.lock().unwrap().get_mut("orbit-api") { k.v = Some(u64::MAX); k.at = std::time::Instant::now().checked_sub(Duration::from_secs(600)).unwrap_or(k.at); }
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await);
        let _ = ok(save_and_write(&app, &b.id, |x| { x.paused = true; x.paused_at = Some(1); x.paused_by = Some("owner".into()); true }).await);
        assert!(write_now(&app, &b.id).await);
        assert_eq!((core.catalog_asked.load(Ordering::Relaxed), settings()["worker_engines"].clone(), settings()["max_workers"].clone()), (asked, json!(["claude", "pi", "antigravity"]), json!(3)), "laid from the catalog kept");
        assert!(!app.bots.expanded.lock().unwrap().contains("orbit-api"), "the next look reads it anew");
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!((core.catalog_asked.load(Ordering::Relaxed), settings()["worker_engines"].clone()), (asked + 1, json!(["claude", "codex", "pi", "antigravity"])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub's subscription broke and came back while the workspace ran (`hub` false, the base look sees nothing stop): a stamp
    /// of the catalog that moved meanwhile is seen at the first snapshot after it — once.
    #[tokio::test]
    async fn an_engine_installed_across_a_reconnect_of_the_hub_is_seen() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(false));
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "hub": false, "engines_v": 1 })]);
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let snap = |v: u64| json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": v }).to_string();
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        crate::hub::take_in(&app, "orbit-api", &snap(2), &mut None);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(settings()["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        crate::hub::take_in(&app, "orbit-api", &snap(2), &mut None);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(core.catalog_asked.load(Ordering::Relaxed), asked, "once");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stamp of the catalog that flaps queues no read of the catalog per change: one pass under way, at most one waiting.
    #[tokio::test]
    async fn the_passes_of_a_workspace_are_coalesced() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "hub": true, "engines_v": 1 })]);
        let _ = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let snap = |v: u64| json!({ "kind": "snapshot", "sessions": [{ "id": "s1", "status": "idle" }], "ptys": [], "engines_v": v }).to_string();
        core.project_delay_ms.store(200, Ordering::Relaxed);
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        for v in 2..7 { crate::hub::take_in(&app, "orbit-api", &snap(v), &mut None); }
        // the first pass is reading the catalog now; five changes more
        tokio::time::sleep(Duration::from_millis(50)).await;
        for v in 7..12 { crate::hub::take_in(&app, "orbit-api", &snap(v), &mut None); }
        let pass = || app.bots.expanding.lock().unwrap().get("orbit-api").cloned();
        assert!(until(|| core.catalog_asked.load(Ordering::Relaxed) >= asked + 2 && app.bots.expand_waiting.lock().unwrap().is_empty() && pass().is_some_and(|m| m.try_lock().is_ok())).await);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(core.catalog_asked.load(Ordering::Relaxed), asked + 2);
        core.project_delay_ms.store(0, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Turning the switch on never lays fewer engines than the adapter enforces at that moment — it would stop the bot's workers
    /// on the others and tell it the owner narrowed them, in answer to the owner widening it. With no catalog that can say, the
    /// floor is the list this service wrote last (the ticked one, the switch off), or — after a start of the service — the list of
    /// the file the workspace holds, whatever it says of `worker_any`: of it only the engines of workers, each once, led by the
    /// order where the order's first is among them; an order's first it does not carry comes with the background's pass.
    #[tokio::test]
    async fn turning_the_switch_on_never_lays_less_than_the_adapter_enforces() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "worker_engines": ["claude", "codex"] })).await);
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let settings = || -> Value { serde_json::from_str(&file(&core, &path).unwrap()).unwrap() };
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let running: HashSet<String> = ["orbit-api".to_string()].into_iter().collect();
        assert_eq!((settings()["worker_any"].clone(), settings()["worker_engines"].clone()), (json!(false), json!(["claude", "codex"])));
        // (A) turned on while the workspace is stopped; at its start the kept catalogs go, and the stale file is written before the
        // background's pass has read the catalog — by this service, and by one that has just started
        for restarted in [false, true] {
            core.stopped.store(true, Ordering::Relaxed);
            let _ = ok(edit(json!({ "worker_any": true, "worker_engines": ["claude"] })).await);
            assert_eq!(stale_ids(&app), [b.id.clone()]);
            core.stopped.store(false, Ordering::Relaxed);
            app.bots.catalogs.lock().unwrap().clear();
            if restarted { app.bots.workers_written.lock().unwrap().clear(); }
            assert_eq!(refresh_stale(&app, &running).await, 1);
            assert_eq!((settings()["worker_any"].clone(), settings()["worker_engines"].clone()), (json!(true), json!(["claude", "codex"])), "restarted: {restarted}");
            let _ = ok(edit(json!({ "worker_any": false, "worker_engines": ["claude", "codex"] })).await);
            assert_eq!(settings()["worker_engines"], json!(["claude", "codex"]));
        }
        // (B) through the edit, the workspace running, nothing kept since the start and the edit's own reading unable to say
        *core.catalog.lock().unwrap() = Some(timed_out_catalog());
        app.bots.catalogs.lock().unwrap().clear();
        app.bots.workers_written.lock().unwrap().clear();
        let _ = ok(edit(json!({ "worker_any": true, "worker_engines": ["claude"] })).await);
        assert_eq!((settings()["worker_any"].clone(), settings()["worker_engines"].clone()), (json!(true), json!(["claude", "codex"])));
        // the workspace's file edited inside it: what is not an engine of workers — a retired engine, a made-up name, a number — is
        // not written back (DeepSeek Harness is an engine of workers), each one once, in the file's order; the order's first it
        // does not carry (pi) is not laid — the background's pass knows whether it is installed
        let _ = ok(edit(json!({ "worker_any": false, "worker_engines": ["pi"] })).await);
        core.files.lock().unwrap().insert(path.clone(), json!({ "id": b.id, "worker_any": true, "worker_engines": ["gemini", "dsh", "codex", "made-up", "claude", "codex", 7] }).to_string());
        app.bots.workers_written.lock().unwrap().clear();
        let _ = ok(edit(json!({ "worker_any": true })).await);
        assert_eq!(settings()["worker_engines"], json!(["claude", "dsh", "codex"]));
        // a file with no usable list: the saved order, as before
        core.files.lock().unwrap().insert(path.clone(), json!({ "id": b.id, "worker_engines": ["gemini"] }).to_string());
        app.bots.workers_written.lock().unwrap().clear();
        let _ = ok(edit(json!({ "max_workers": 3 })).await);
        assert_eq!(settings()["worker_engines"], json!(["pi"]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A read of the workspace's file that fails is not "no file": the write fails with it — said so —, nothing is written (the
    /// saved order would be shorter than what the adapter enforces), and the file is stale until the next look writes it.
    #[tokio::test]
    async fn a_failed_read_of_the_former_file_is_the_writes_failure() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        assert_eq!(settings()["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        // the service has just started (nothing kept, nothing written by it), and the core does not answer for the file
        app.bots.catalogs.lock().unwrap().clear();
        app.bots.workers_written.lock().unwrap().clear();
        core.get_fails.store(true, Ordering::Relaxed);
        let puts = core.puts.load(Ordering::Relaxed);
        let (code, said) = refused(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await);
        assert!(code == StatusCode::BAD_GATEWAY && said.contains("the bot's former settings file in the workspace was not read"), "{code} {said}");
        assert_eq!((core.puts.load(Ordering::Relaxed), settings()["max_workers"].clone(), stale_ids(&app)), (puts, json!(2), vec![b.id.clone()]), "nothing written, the file stale");
        assert!(!write_now(&app, &b.id).await, "nor by the write of a look");
        core.get_fails.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!((settings()["max_workers"].clone(), settings()["worker_engines"].clone(), stale_ids(&app)), (json!(3), json!(["claude", "codex", "pi", "antigravity"]), Vec::<String>::new()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An edit reads the catalog it judges by before it takes the bot's lock: a write of the same bot that takes the lock only when
    /// it is free (a look's, a pause's) goes while the catalog is on its way.
    #[tokio::test]
    async fn an_edit_does_not_hold_the_bots_lock_while_it_reads_the_catalog() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        // the workspace's answers are slow: the catalog's reading begins with one
        core.project_delay_ms.store(400, Ordering::Relaxed);
        let (app2, id) = (app.clone(), b.id.clone());
        let editing = tokio::spawn(async move { update(State(app2), Path(id), Json(json!({ "worker_engines": ["codex"] }))).await.map(|j| j.0.worker_engines) });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!editing.is_finished());
        assert!(write_now(&app, &b.id).await, "the bot's lock is free while the edit reads the catalog");
        assert_eq!(ok(editing.await.unwrap()), Some(vec!["codex".to_string()]));
        core.project_delay_ms.store(0, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub has subscribed to the workspace anew — its adapter has just started, a new version of it perhaps, with another
    /// catalog, and its restart moves no stamp: the files of its bots on any installed engine are laid again in the background.
    #[tokio::test]
    async fn an_adapter_that_came_back_gets_a_pass() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(false));
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        assert_eq!(settings()["worker_engines"], json!(["claude", "pi", "antigravity"]));
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        let _ = on_subscribed(&app, "orbit-api").await;
        pass_over(&app, &core, "orbit-api", asked).await;
        assert_eq!(settings()["worker_engines"], json!(["claude", "codex", "pi", "antigravity"]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A list of bots the store cannot read loses no change of the catalog: the workspace is left to the next look at the running
    /// workspaces — when the change is taken in, and when the pass has read the catalog.
    #[tokio::test]
    async fn a_store_that_cannot_be_read_loses_no_change_of_the_catalog() {
        let (app, core, dir) = rig().await;
        *core.catalog.lock().unwrap() = Some(worker_catalog(true));
        let _ = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let ws = ["orbit-api".to_string()];
        let marked = || app.bots.expanded.lock().unwrap().contains("orbit-api");
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", 1).await;
        assert!(marked());
        let good = app.store.get_kv(KEY).unwrap().unwrap();
        // the change taken in while the list does not read
        app.store.put_kv(KEY, &json!("not a list")).unwrap();
        on_engines_changed(&app, "orbit-api");
        assert!(!marked(), "left to the next look");
        app.store.put_kv(KEY, &good).unwrap();
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        on_running(&app, &ws);
        pass_over(&app, &core, "orbit-api", asked).await;
        assert!(marked());
        // … and the list unreadable once the pass has read the catalog
        core.project_delay_ms.store(300, Ordering::Relaxed);
        let asked = core.catalog_asked.load(Ordering::Relaxed);
        on_engines_changed(&app, "orbit-api");
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.store.put_kv(KEY, &json!("not a list")).unwrap();
        pass_over(&app, &core, "orbit-api", asked).await;
        assert!(!marked(), "left to the next look");
        app.store.put_kv(KEY, &good).unwrap();
        core.project_delay_ms.store(0, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A core that does not pass the route of the requests: while the service knows it, the bots' settings files carry no
    /// `requests` — the bot has no tool of a request — and the features do not name `bot_requests`; the hub's look writes the files
    /// anew, once. A core that passes it again: the files and the features have them again.
    #[tokio::test]
    async fn a_core_that_does_not_pass_the_requests_takes_their_tool_from_the_bots() {
        async fn named(app: &Arc<App>) -> bool { crate::api::health(State(app.clone())).await.0["features"].as_array().unwrap().iter().any(|f| f == "bot_requests") }
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let in_file = || file(&core, &path).map(|t| serde_json::from_str::<Value>(&t).unwrap().get("requests").cloned());
        let running: HashSet<String> = ["orbit-api".to_string()].into_iter().collect();
        assert_eq!((in_file(), named(&app).await), (Some(Some(json!({ "notify": true, "jobs": true, "threads": true }))), true));
        crate::botrequests::core_said(&app, false);
        assert_eq!((refresh_stale(&app, &running).await, in_file(), named(&app).await), (1, Some(None), false));
        assert_eq!(refresh_stale(&app, &running).await, 0, "written once");
        crate::botrequests::core_said(&app, true);
        assert_eq!((refresh_stale(&app, &running).await, in_file(), named(&app).await), (1, Some(Some(json!({ "notify": true, "jobs": true, "threads": true }))), true));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's switches of the bot's requests: a new bot and a record of before have "notify" on; the bot's own route of the
    /// edit turns it off, and a word that is no yes or no, or a kind the host does not know, is refused with its field; the
    /// settings file carries them (`requests`). A file written by a service of before is behind (`FILE_FORM`), and the hub's look
    /// writes it anew — with no edit of the record.
    #[tokio::test]
    async fn the_owners_switches_of_the_bots_requests() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let in_file = || file(&core, &path).map(|t| serde_json::from_str::<Value>(&t).unwrap()["requests"].clone());
        assert_eq!((b.requests_allowed.clone(), in_file()), (RequestsAllowed { notify: true, jobs: true, threads: true }, Some(json!({ "notify": true, "jobs": true, "threads": true }))));
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        for (v, field) in [(json!({ "requests_allowed": { "notify": "no" } }), "requests_allowed.notify"), (json!({ "requests_allowed": { "wake": true } }), "requests_allowed"), (json!({ "requests_allowed": true }), "requests_allowed")] {
            assert_eq!(field_of(edit(v.clone()).await), Some(field), "{v}");
        }
        assert_eq!(field_of(make(&app, json!({ "workspace": "orbit-api", "name": "Wren", "avatar": "face:owl:green", "requests_allowed": { "notify": 1 } })).await), Some("requests_allowed.notify"));
        let off = edit(json!({ "requests_allowed": { "notify": false } })).await.unwrap().0;
        assert_eq!((off.requests_allowed.notify, in_file()), (false, Some(json!({ "notify": false, "jobs": true, "threads": true }))));
        // "set jobs for itself": a switch of its own, its word checked by its field
        assert_eq!(field_of(edit(json!({ "requests_allowed": { "jobs": "yes" } })).await), Some("requests_allowed.jobs"));
        let off = edit(json!({ "requests_allowed": { "jobs": false } })).await.unwrap().0;
        assert_eq!((off.requests_allowed.clone(), in_file()), (RequestsAllowed { notify: false, jobs: false, threads: true }, Some(json!({ "notify": false, "jobs": false, "threads": true }))));
        // "open chats": a switch of its own, its word checked by its field
        assert_eq!(field_of(edit(json!({ "requests_allowed": { "threads": 0 } })).await), Some("requests_allowed.threads"));
        let off = edit(json!({ "requests_allowed": { "threads": false } })).await.unwrap().0;
        assert_eq!((off.requests_allowed.clone(), in_file()), (RequestsAllowed { notify: false, jobs: false, threads: false }, Some(json!({ "notify": false, "jobs": false, "threads": false }))));
        assert!(!off.requests_allowed.kind(crate::botthreads::OPEN) && RequestsAllowed::default().kind(crate::botthreads::OPEN));
        // a record of before: on
        let before: Bot = serde_json::from_value(json!({ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Old" })).unwrap();
        assert!(before.requests_allowed.notify && before.requests_allowed.jobs && before.requests_allowed.threads && settings_body(&before)["requests"] == json!({ "notify": true, "jobs": true, "threads": true }));
        // a file written by a service of before (the hash of its table without the form): behind, and written anew
        let table = crate::api::settings_value(&app).get("prices").cloned().unwrap_or(Value::Null);
        prices_note(&app, &b.id, Some(&content_hash(prices_body(&table).to_string().as_bytes())));
        core.files.lock().unwrap().remove(&path);
        assert!(prices_behind(&app).iter().any(|x| x.id == b.id));
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert!(prices_behind(&app).is_empty() && in_file() == Some(json!({ "notify": false, "jobs": false, "threads": false })));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The settings file says this service knows the quiet mark (`quiet_mark: true`): agentd gives the bot its rule only then. A
    /// file written by an older service (its form without the mark) is behind, and the hub's look writes it anew — with no edit
    /// of the record.
    #[tokio::test]
    async fn the_settings_file_says_the_service_knows_the_quiet_mark() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let in_file = || file(&core, &path).map(|t| serde_json::from_str::<Value>(&t).unwrap()["quiet_mark"].clone());
        assert_eq!(in_file(), Some(json!(true)));
        let table = crate::api::settings_value(&app).get("prices").cloned().unwrap_or(Value::Null);
        prices_note(&app, &b.id, Some(&content_hash(format!("requests-1\n{}", prices_body(&table)).as_bytes())));
        core.files.lock().unwrap().remove(&path);
        assert!(prices_behind(&app).iter().any(|x| x.id == b.id), "the file of part 5A is behind");
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert!(prices_behind(&app).is_empty() && in_file() == Some(json!(true)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The models a bot's workers have run on (a worker on another engine runs on that engine's own model, which no record
    /// names) come from the workspace's snapshot — of this bot's workers, each once, a bounded few —; in a table that does
    /// not fit their rows come right after the bot's own, wanted and not required. A table that fits is the same.
    #[test]
    fn a_table_that_does_not_fit_carries_the_rows_of_the_workers_models_next() {
        let hub = crate::hub::Hub::default();
        let s = |id: &str, bot: Value, model: Value| json!({ "id": id, "model": model, "bot": bot });
        let w = |bot: &str| json!({ "id": bot, "kind": "worker", "by": "c", "task": "t" });
        hub.set_projects(vec![
            json!({ "name": "orbit-api", "status": "running", "sessions": [s("1", w("a1b2c3d4e5f6"), json!("gpt-6-sol")), s("2", w("a1b2c3d4e5f6"), json!("gpt-6-sol")), s("3", w("a1b2c3d4e5f6"), json!("gemini-3")), s("4", w("ffffffffffff"), json!("kimi-k3")), s("5", json!({ "id": "a1b2c3d4e5f6", "kind": "chat" }), json!("claude-fable-5-2")), s("6", w("a1b2c3d4e5f6"), Value::Null), s("7", w("a1b2c3d4e5f6"), json!("bad\nname"))] }),
            json!({ "name": "other", "status": "running", "sessions": [s("8", w("a1b2c3d4e5f6"), json!("qwen-9"))] }),
        ]);
        assert_eq!(hub.worker_models("orbit-api", "a1b2c3d4e5f6", 16), ["gpt-6-sol", "gemini-3"]);
        assert_eq!(hub.worker_models("orbit-api", "a1b2c3d4e5f6", 1), ["gpt-6-sol"]);
        assert!(hub.worker_models("nope", "a1b2c3d4e5f6", 16).is_empty());
        let row = |input: f64| json!({ "input": input, "output": 10.0, "cache_read": 0.25, "cache_write": 3.125, "source": "openrouter" });
        let mut table = table_of(3000);
        // (the workers' rows as long as the others: none of them fits where one of the others no longer does, whatever else the file
        // carries)
        let (wa, wb) = ("zz-worker-model-name-aaaaaaaaaaaaaa", "zz-worker-model-name-bbbbbbbbbbbbbb");
        for (id, input) in [("zeta-1", 1.0), (wa, 2.0), (wb, 3.0)] { table[id] = row(input); }
        let b = Bot { model: "agentverse-gate/zeta-1".into(), worker_model: String::new(), memory: MemoryOptions::default(), ..fullest() };
        let seen = vec![format!("agentverse-gate/{wa}"), format!("{wb}[1m]"), "zeta-1".into(), "no-such-row".into()];
        let rows_of = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).unwrap()["prices"].as_object().unwrap().clone();
        let (bytes, laid) = ok(settings_file_with(&b, &table, &seen, None, true, None));
        let rows = rows_of(&bytes);
        assert!(matches!(laid, Table::Part { of: 3003, .. }) && bytes.len() <= SETTINGS_MAX, "{laid:?}");
        assert!(rows.contains_key("zeta-1") && rows.contains_key(wa) && rows.contains_key(wb), "the workers' rows after the bot's own");
        // without them the two rows are at the very end of the order by name, and do not fit
        let rows = rows_of(&ok(settings_file(&b, &table)).0);
        assert!(rows.contains_key("zeta-1") && !rows.contains_key(wa) && !rows.contains_key(wb));
        let small = crate::prices::default_prices();
        assert_eq!(ok(settings_file_with(&b, &small, &seen, None, true, None)), ok(settings_file(&b, &small)));
    }

    /// The owner opens conversations next to the bot's chat and closes them. An opened one is a session of the workspace
    /// with the bot's tag, on the bot's engine and sign-in, named in the record and in the settings file; a closed one
    /// leaves both and stays in the workspace as it is. One that is in a turn or has messages waiting is not closed.
    #[tokio::test]
    async fn a_conversation_is_opened_next_to_the_chat_and_closed() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "place": "apps/site", "model": "claude-fable-5-1" })).await);
        let id = b.id.as_str();
        let rec = || find(&app, id).ok().unwrap();
        // opened with no name: the session is made as the chat is — the same engine, place, model, tag — and numbered
        let first = ok(open_thread(&app, id, None).await);
        let s1 = sid_of(&first);
        assert_eq!(core.created.lock().unwrap().last().unwrap().clone(), json!({ "agent": "claude", "title": "Pilot · 2", "cwd": "/home/coder/apps/site", "permission_mode": "default", "model": "claude-fable-5-1", "bot": { "id": id, "kind": "chat" } }));
        assert_eq!((first["project"].as_str(), first["thread"]["session"].as_str(), first["thread"]["kind"].as_str(), first["thread"]["created_at"].as_i64().unwrap() > 0), (Some("orbit-api"), Some(s1.as_str()), Some("chat"), true));
        assert_eq!((rec().threads.iter().map(|t| t.session.clone()).collect::<Vec<_>>(), rec().threads_seq, rec().chat_session), (vec![s1.clone()], 1, None));
        assert_eq!(first["bot"], serde_json::to_value(rec()).unwrap(), "the answer carries the record as it is now");
        assert_eq!(named(&core, id), (Value::Null, vec![s1.clone()], json!(2)), "the settings name it: agentd gives it the bot's tools");
        // … with the owner's name; a name that is no one line of a title is refused before anything is made
        let s2 = sid_of(&ok(open_thread(&app, id, Some("  Export of the ledger  ")).await));
        assert_eq!(core.created.lock().unwrap().last().unwrap()["title"], "Export of the ledger");
        let made = core.made.load(Ordering::Relaxed);
        for bad_title in ["é".repeat(THREAD_TITLE_MAX + 1), "two\nlines".to_string(), "ri\u{7}ng".to_string()] { assert_eq!(refused(open_thread(&app, id, Some(&bad_title)).await), (StatusCode::BAD_REQUEST, "a chat's name is one line of up to 80 characters".to_string())); }
        assert_eq!(core.made.load(Ordering::Relaxed), made);
        let s3 = sid_of(&ok(open_thread(&app, id, Some("   ")).await));
        assert_eq!(core.created.lock().unwrap().last().unwrap()["title"], "Pilot · 4", "a number is not given twice");
        // the common chat is opened after them: it is the chat, they stay what they are
        let chat_id = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        assert_eq!(named(&core, id), (json!(chat_id), vec![s1.clone(), s2.clone(), s3.clone()], json!(2)));
        // closing: not while it is in a turn (a new session is starting), waits for the owner's answer, or has messages
        // waiting — said in words, and nothing changes
        for (state, says) in [(json!({ "status": "starting" }), "the chat is starting"), (json!({ "status": "working" }), "a turn is under way"), (json!({ "status": "waiting", "pending": 1 }), "waiting for your answer"), (json!({ "status": "idle", "pending": 1 }), "waiting for your answer"),
            (json!({ "status": "idle", "pending": 0, "queued": [{ "id": "q1", "content": "and more" }] }), "messages are waiting in the chat's queue"), (json!({ "status": "idle", "queued": [], "queued_total": 60 }), "messages are waiting in the chat's queue")] {
            session_is(&core, &s1, state.clone());
            let (code, said) = refused(close_thread(&app, id, &s1).await);
            assert!(code == StatusCode::CONFLICT && said.contains(says) && (said.ends_with("then close the chat") || said.ends_with("then close it")), "{state}: {said}");
        }
        assert_eq!((rec().threads.len(), named(&core, id).1.len()), (3, 3));
        // at rest — running or not: it leaves the record and the settings, and the workspace keeps it as it is
        let sessions = core.sessions.lock().unwrap().len();
        session_is(&core, &s1, json!({ "status": "idle", "pending": 0, "queued": [], "queued_total": null }));
        let closed = ok(close_thread(&app, id, &s1).await);
        assert_eq!((closed["closed"].as_str(), closed["bot"].clone()), (Some(s1.as_str()), serde_json::to_value(rec()).unwrap()));
        assert_eq!((rec().threads.iter().map(|t| t.session.clone()).collect::<Vec<_>>(), rec().threads_seq, rec().chat_session), (vec![s2.clone(), s3.clone()], 3, Some(chat_id.clone())));
        assert_eq!(named(&core, id), (json!(chat_id), vec![s2.clone(), s3.clone()], json!(2)), "agentd takes it for a former chat from now on");
        assert!(core.sessions.lock().unwrap().len() == sessions && core.sessions.lock().unwrap().iter().any(|s| s["id"] == s1.as_str()), "nothing of it is deleted");
        session_is(&core, &s2, json!({ "status": "exited", "alive": false }));
        let _ = ok(close_thread(&app, id, &s2).await);
        // what is not a conversation open next to the chat: one closed already, the chat itself, another bot's, a word
        // that is no id, an unknown bot
        for not_one in [s1.as_str(), chat_id.as_str(), "5e559999-0000-4000-8000-000000000000", "../../victim?", "%2e%2e"] { assert_eq!(refused(close_thread(&app, id, not_one).await), (StatusCode::NOT_FOUND, "the bot has no such open chat".to_string()), "{not_one}"); }
        assert_eq!(refused(close_thread(&app, "000000000000", &s3).await).0, StatusCode::NOT_FOUND);
        assert_eq!(refused(open_thread(&app, "000000000000", None).await).0, StatusCode::NOT_FOUND);
        // a conversation the workspace has lost is closed with nothing to ask
        core.sessions.lock().unwrap().retain(|s| s["id"] != s3.as_str());
        let _ = ok(close_thread(&app, id, &s3).await);
        assert_eq!((rec().threads.len(), named(&core, id)), (0, (json!(chat_id), vec![], json!(2))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A close drops nothing, and goes by the workspace's own word. A conversation whose workers are at work is not
    /// closed — what they end with would come to nobody; a worker that is done, another conversation's or another bot's
    /// keeps nothing. And a conversation the list of the workspace does not have is not taken for gone: it is asked for
    /// by itself — there, it is judged by its own record (with the list for its workers, unless the list is empty and so
    /// is no list at all); gone only when agentd says so; anything else closes nothing.
    #[tokio::test]
    async fn a_conversation_is_not_closed_over_its_workers_nor_for_being_out_of_the_list() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let id = b.id.as_str();
        let open = || find(&app, id).ok().unwrap().threads.iter().map(|t| t.session.clone()).collect::<Vec<_>>();
        let (s1, s2, s3) = (sid_of(&ok(open_thread(&app, id, None).await)), sid_of(&ok(open_thread(&app, id, None).await)), sid_of(&ok(open_thread(&app, id, None).await)));
        for s in [&s1, &s2, &s3] { session_is(&core, s, at_rest()); }
        let (w1, w2, w3, other) = ("70000000-0000-4000-8000-000000000001", "70000000-0000-4000-8000-000000000002", "70000000-0000-4000-8000-000000000003", "70000000-0000-4000-8000-000000000009");
        let worker = |wid: &str, bot: &str, by: &str| json!({ "id": wid, "title": "ledger", "status": "exited", "alive": false, "pending": 0, "background": 0, "bot": { "id": bot, "kind": "worker", "by": by, "task": "ledger" } });
        core.sessions.lock().unwrap().extend([worker(w1, id, &s1), worker(w2, id, &s2), worker(w3, id, &s3), worker(other, "ffffffffffff", &s1)]);
        // a worker the conversation started is at work: starting, in a turn, waiting for the owner, busy in the background
        for state in [json!({ "status": "starting", "alive": true }), json!({ "status": "working", "alive": true }), json!({ "status": "waiting", "alive": true, "pending": 1 }), json!({ "status": "idle", "alive": true, "pending": 1 }), json!({ "status": "idle", "alive": true, "background": 1 })] {
            session_is(&core, w1, json!({ "status": "exited", "alive": false, "pending": 0, "background": 0 }));
            session_is(&core, w1, state.clone());
            let (code, said) = refused(close_thread(&app, id, &s1).await);
            assert!(code == StatusCode::CONFLICT && said == THREAD_WORKERS && said.ends_with("then close the chat"), "{state}: {said}");
        }
        assert_eq!(open(), [s1.clone(), s2.clone(), s3.clone()]);
        // its worker at rest or done, another conversation's at work, another bot's that names it: nothing of these keeps it
        session_is(&core, w1, json!({ "status": "idle", "alive": true, "pending": 0, "background": 0 }));
        session_is(&core, w2, json!({ "status": "working", "alive": true }));
        session_is(&core, other, json!({ "status": "working", "alive": true }));
        let _ = ok(close_thread(&app, id, &s1).await);
        assert_eq!((refused(close_thread(&app, id, &s2).await), open()), ((StatusCode::CONFLICT, THREAD_WORKERS.to_string()), vec![s2.clone(), s3.clone()]));
        // the list of the workspace does not have the conversation, and agentd does: judged by its own record — in a turn …
        let unlist = |sid: &str| { let mut all = core.sessions.lock().unwrap(); let at = all.iter().position(|s| s["id"] == sid).unwrap(); let s = all.remove(at); core.unlisted.lock().unwrap().push(s); };
        let unlisted_is = |sid: &str, over: Value| { for s in core.unlisted.lock().unwrap().iter_mut().filter(|s| s["id"] == sid) { for (k, v) in over.as_object().unwrap() { s[k.as_str()] = v.clone(); } } };
        unlist(&s2);
        session_is(&core, w2, json!({ "status": "exited", "alive": false }));
        unlisted_is(&s2, json!({ "status": "working" }));
        let (code, said) = refused(close_thread(&app, id, &s2).await);
        assert!(code == StatusCode::CONFLICT && said.contains("a turn is under way"), "{said}");
        // … at rest with a worker of it at work: the list still says so
        unlisted_is(&s2, at_rest());
        session_is(&core, w2, json!({ "status": "working", "alive": true }));
        assert_eq!(refused(close_thread(&app, id, &s2).await), (StatusCode::CONFLICT, THREAD_WORKERS.to_string()));
        // an empty list that should have had it is no list (the core could not take agentd's answer for one): what the
        // workers do is not known, and nothing is closed; nor by a list that is none
        session_is(&core, w2, json!({ "status": "exited", "alive": false }));
        for not_a_list in [json!([]), Value::Null, json!({ "error": "agentd: the answer is not of the right shape" })] {
            *core.list_instead.lock().unwrap() = Some(not_a_list.clone());
            let (code, said) = refused(close_thread(&app, id, &s2).await);
            assert!(code == StatusCode::BAD_GATEWAY && said.starts_with("could not learn whether the chat is at rest — it was not closed"), "{not_a_list}: {code} {said}");
        }
        *core.list_instead.lock().unwrap() = None;
        // asked for by itself, and no answer that says it is gone: a silent agentd, a refusal that is not agentd's "none
        // such", an answer with no record in it
        for (code, words) in [(502, "agentd does not answer: connection refused"), (404, "project orbit-api not found"), (500, "agentd: the answer is over the limit of 16 MiB")] {
            *core.one_instead.lock().unwrap() = Some((code, json!({ "error": words })));
            let (status, said) = refused(close_thread(&app, id, &s2).await);
            assert!(status == StatusCode::BAD_GATEWAY && said.contains(words), "{code}: {status} {said}");
        }
        *core.one_instead.lock().unwrap() = Some((200, json!({ "pending": [] })));
        assert_eq!(refused(close_thread(&app, id, &s2).await).0, StatusCode::BAD_GATEWAY);
        *core.one_instead.lock().unwrap() = None;
        assert_eq!((open(), named(&core, id).1), (vec![s2.clone(), s3.clone()], vec![s2.clone(), s3.clone()]), "nothing was closed by any of that");
        // there and at rest, its worker done: closed — by its own record, the list being a list
        let _ = ok(close_thread(&app, id, &s2).await);
        // gone — agentd has no such conversation: closed with nothing to ask, whatever the list says of its workers
        core.sessions.lock().unwrap().retain(|s| s["id"] != s3.as_str());
        session_is(&core, w3, json!({ "status": "working", "alive": true }));
        let _ = ok(close_thread(&app, id, &s3).await);
        assert_eq!((open(), named(&core, id).1), (Vec::<String>::new(), Vec::<String>::new()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every change of the bots' records is told to the apps by a frame of the hub, `{"kind": "bots"}`, and an app re-reads
    /// the list wherever it is open: a bot made, edited, deleted; a conversation opened or closed — also when the record
    /// changed and the settings file could not be written —; the common chat made, or started anew. A refusal that
    /// changed no record sends none; nor does a request that only reads.
    #[tokio::test]
    async fn the_apps_are_told_of_every_change_of_the_bots_records() {
        let (app, core, dir) = rig().await;
        let mut frames = app.hub.frames();
        let mut told = move || { let mut n = 0; while let Ok(v) = frames.try_recv() { if v == json!({ "kind": "bots" }) { n += 1; } } n };
        let pilot = json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" });
        // a bot made
        let b = ok(make(&app, pilot.clone()).await);
        let id = b.id.as_str();
        assert_eq!(told(), 1);
        // … and not made: the name taken, no picture, a workspace that does not run
        assert_eq!(refused(make(&app, pilot.clone()).await).0, StatusCode::CONFLICT);
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl" })).await).0, StatusCode::BAD_REQUEST);
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await).0, StatusCode::CONFLICT);
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(told(), 0);
        // a bot whose home could not be laid out was in the list for a moment — taken, and given back: told of both
        core.put_fails.store(true, Ordering::Relaxed);
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await).0, StatusCode::BAD_GATEWAY);
        core.put_fails.store(false, Ordering::Relaxed);
        assert_eq!((told(), ok(list(State(app.clone())).await).0["bots"].as_array().unwrap().len()), (2, 1));
        // edited; an edit refused; an edit saved while its settings file could not be written; a list read
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let _ = ok(edit(json!({ "max_threads": 3 })).await);
        assert_eq!(told(), 1);
        assert_eq!(refused(edit(json!({ "max_threads": 0 })).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(update(State(app.clone()), Path("000000000000".to_string()), Json(json!({ "max_threads": 3 }))).await).0, StatusCode::NOT_FOUND);
        assert_eq!(told(), 0);
        core.put_fails.store(true, Ordering::Relaxed);
        assert_eq!(refused(edit(json!({ "max_threads": 2 })).await).0, StatusCode::BAD_GATEWAY);
        core.put_fails.store(false, Ordering::Relaxed);
        assert_eq!((told(), find(&app, id).ok().unwrap().max_threads), (1, 2), "the record has changed, whatever became of the file");
        // the common chat made; opened again — it is there, nothing changes; started anew
        let chat_id = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        assert_eq!(told(), 1);
        assert_eq!(sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0), chat_id);
        assert_eq!(told(), 0);
        assert_ne!(sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), Some(Json(ChatBody { fresh: true }))).await).0), chat_id);
        assert_eq!(told(), 1);
        // a conversation opened; not opened; opened in the record though the settings do not name it yet
        let s1 = sid_of(&ok(open_thread(&app, id, None).await));
        assert_eq!(told(), 1);
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(open_thread(&app, id, None).await).0, StatusCode::CONFLICT);
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(refused(open_thread(&app, id, Some("two\nlines")).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(told(), 0);
        core.put_fails_from.store(core.puts.load(Ordering::Relaxed) + 2, Ordering::Relaxed);
        assert_eq!(refused(open_thread(&app, id, None).await).0, StatusCode::BAD_GATEWAY);
        core.put_fails_from.store(0, Ordering::Relaxed);
        let s2 = find(&app, id).ok().unwrap().threads[1].session.clone();
        assert_eq!(told(), 1);
        // a conversation closed; not closed — in a turn, not one of the bot's; closed in the record though the settings
        // still name it
        for s in [&s1, &s2] { session_is(&core, s, at_rest()); }
        session_is(&core, &s1, json!({ "status": "working" }));
        assert_eq!(refused(close_thread(&app, id, &s1).await).0, StatusCode::CONFLICT);
        assert_eq!(refused(close_thread(&app, id, &chat_id).await).0, StatusCode::NOT_FOUND);
        assert_eq!(told(), 0);
        session_is(&core, &s1, at_rest());
        let _ = ok(close_thread(&app, id, &s1).await);
        assert_eq!(told(), 1);
        core.put_fails.store(true, Ordering::Relaxed);
        assert_eq!(refused(close_thread(&app, id, &s2).await).0, StatusCode::BAD_GATEWAY);
        core.put_fails.store(false, Ordering::Relaxed);
        assert_eq!((told(), find(&app, id).ok().unwrap().threads.len()), (1, 0));
        // what only reads tells nothing: the list, the bot's context; nor does a save that left the list as it was
        let _ = ok(list(State(app.clone())).await);
        let _ = ok(context(State(app.clone()), Path(b.id.clone()), axum::extract::Query(HashMap::new())).await);
        ok(mutate(&app, |_| Ok(())));
        assert_eq!(told(), 0);
        // deleted; and a bot that is not there
        assert_eq!(ok(delete(State(app.clone()), Path(b.id.clone())).await), StatusCode::NO_CONTENT);
        assert_eq!(told(), 1);
        assert_eq!(refused(delete(State(app.clone()), Path(b.id.clone())).await).0, StatusCode::NOT_FOUND);
        assert_eq!(told(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The apps hear of a new bot the moment its record is taken, and one of them asks for its chat at once — the app
    /// does that for a bot it finds itself on. The chat waits until the bot's home is laid out. Opened meanwhile, it would
    /// lay the home out a second time, and its settings — which name the chat — could be written over by those of the
    /// creation, which name none: to agentd the bot's own chat would be a former one, with no tools. And a bot that is
    /// not made after all has no chat made for it.
    #[tokio::test]
    async fn a_chat_asked_for_while_the_bot_is_being_made_waits_for_its_home() {
        let (app, core, dir) = rig().await;
        let mut frames = app.hub.frames();
        let made_by = |v: Value| { let app = app.clone(); tokio::spawn(async move { make(&app, v).await }) };
        // the first file of the bot's home is slow to be written; an app hears of the bot meanwhile and opens its chat
        core.put_delay_ms.store(300, Ordering::Relaxed);
        let making = made_by(json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "soul": "You are a coordinator." }));
        assert_eq!(frames.recv().await.unwrap(), json!({ "kind": "bots" }));
        let id = load(&app).ok().unwrap()[0].id.clone();
        while core.puts.load(Ordering::Relaxed) == 0 { tokio::time::sleep(Duration::from_millis(1)).await; }
        core.put_delay_ms.store(0, Ordering::Relaxed);
        let opened = ok(chat(State(app.clone()), Path(id.clone()), None).await).0;
        let b = ok(making.await.unwrap());
        let rec = find(&app, &id).ok().unwrap();
        assert_eq!((b.chat_session, rec.chat_session.clone()), (None, Some(sid_of(&opened))));
        // the settings in the workspace are the record's — they name the chat —, the personality is the one given, and
        // the home was laid out once: three texts and the settings by the creation, the settings twice by the chat
        let settings: Value = serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{id}.json")).unwrap()).unwrap();
        assert_eq!(settings, laid(&app, &rec), "the settings of the creation did not come last");
        assert_eq!((file(&core, "/home/coder/.agentverse/bots/pilot/SOUL.md").as_deref(), core.puts.load(Ordering::Relaxed)), (Some("You are a coordinator."), 6));
        // a bot whose home cannot be laid out: the chat asked for meanwhile finds no bot, and makes nothing
        while frames.try_recv().is_ok() {}
        let made = core.made.load(Ordering::Relaxed);
        core.put_delay_ms.store(300, Ordering::Relaxed);
        core.put_fails.store(true, Ordering::Relaxed);
        let making = made_by(json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" }));
        assert_eq!(frames.recv().await.unwrap(), json!({ "kind": "bots" }));
        let owl = load(&app).ok().unwrap().into_iter().find(|x| x.name == "Owl").unwrap().id;
        assert_eq!(refused(chat(State(app.clone()), Path(owl.clone()), None).await), (StatusCode::NOT_FOUND, "bot not found".to_string()));
        assert_eq!(refused(making.await.unwrap()).0, StatusCode::BAD_GATEWAY);
        core.put_fails.store(false, Ordering::Relaxed);
        assert_eq!((core.made.load(Ordering::Relaxed), file(&core, &format!("/home/coder/.cloudos/bots/{owl}.json")), load(&app).ok().unwrap().len()), (made, None, 1));
        assert!(!app.bots.per_bot.lock().unwrap().contains_key(&owl), "nothing is kept of a bot that was not made");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What keeps a conversation from being opened or closed: a workspace that does not run or whose agentd is silent — or
    /// is one from before a bot had several conversations, which would give the new one no tools; an id of the adapter's
    /// that is not plain; a settings file that cannot be written — then the record has changed, the owner is told, and the
    /// file follows at the next look.
    #[tokio::test]
    async fn a_conversation_is_not_opened_where_it_would_not_be_the_bots() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let id = b.id.as_str();
        let rec = || find(&app, id).ok().unwrap();
        let s1 = sid_of(&ok(open_thread(&app, id, None).await));
        session_is(&core, &s1, at_rest());
        let made = core.made.load(Ordering::Relaxed);
        // the workspace stopped; its agentd silent
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(open_thread(&app, id, None).await), (StatusCode::CONFLICT, STOPPED.to_string()));
        assert_eq!(refused(close_thread(&app, id, &s1).await), (StatusCode::CONFLICT, STOPPED.to_string()));
        core.stopped.store(false, Ordering::Relaxed);
        core.deaf.store(true, Ordering::Relaxed);
        assert_eq!(refused(open_thread(&app, id, None).await).0, StatusCode::CONFLICT);
        assert_eq!(refused(close_thread(&app, id, &s1).await).0, StatusCode::CONFLICT);
        core.deaf.store(false, Ordering::Relaxed);
        // an agentd that does not know of a bot's several conversations: none is opened there (one that is open may be closed)
        core.old_adapter.store(true, Ordering::Relaxed);
        let (code, said) = refused(open_thread(&app, id, None).await);
        assert!(code == StatusCode::CONFLICT && said.starts_with("the agent of the workspace orbit-api cannot keep several chats of a bot yet"), "{said}");
        core.old_adapter.store(false, Ordering::Relaxed);
        // an id that is not plain is neither kept nor named
        *core.evil_id.lock().unwrap() = Some("../../victim?".into());
        assert_eq!(refused(open_thread(&app, id, None).await), (StatusCode::BAD_GATEWAY, crate::ids::BAD_SESSION_ID.to_string()));
        *core.evil_id.lock().unwrap() = None;
        assert_eq!((core.made.load(Ordering::Relaxed), rec().threads.len(), rec().threads_seq, named(&core, id).1), (made + 1, 1, 1, vec![s1.clone()]), "only the hostile answer made a session, and nothing of it stayed");
        // the settings do not take the new conversation: the record has it, the owner is told what that means, and the
        // file is written at the hub's next look
        core.put_fails_from.store(core.puts.load(Ordering::Relaxed) + 2, Ordering::Relaxed);
        let (code, said) = refused(open_thread(&app, id, None).await);
        assert!(code == StatusCode::BAD_GATEWAY && said.starts_with("the chat is created, but the settings were not written to the workspace"), "{said}");
        let s2 = rec().threads[1].session.clone();
        assert_eq!((rec().threads.len(), named(&core, id).1, stale_ids(&app)), (2, vec![s1.clone()], vec![b.id.clone()]));
        core.put_fails_from.store(0, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!((named(&core, id).1, stale_ids(&app).len()), (vec![s1.clone(), s2.clone()], 0));
        // … and the same of a close
        core.put_fails.store(true, Ordering::Relaxed);
        let (code, said) = refused(close_thread(&app, id, &s1).await);
        assert!(code == StatusCode::BAD_GATEWAY && said.starts_with("the chat is closed, but the settings were not written to the workspace"), "{said}");
        assert_eq!((rec().threads.len(), named(&core, id).1.len(), stale_ids(&app).len()), (1, 2, 1));
        core.put_fails.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!(named(&core, id).1, vec![s2]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// No more conversations are open next to a chat than a bot may have, and two requests at once do not get past that:
    /// they go one after the other under the bot's lock, so each sees what the other did.
    #[tokio::test]
    async fn the_number_of_open_conversations_holds_under_requests_at_once() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let id = b.id.as_str();
        let rec = || find(&app, id).ok().unwrap();
        // two at once into an empty list: two conversations, both in the record and in the file, numbered apart
        let (x, y) = tokio::join!(open_thread(&app, id, None), open_thread(&app, id, None));
        let (one, two) = (sid_of(&ok(x)), sid_of(&ok(y)));
        assert_ne!(one, two);
        let mut titles: Vec<String> = core.created.lock().unwrap().iter().map(|c| c["title"].as_str().unwrap().to_string()).collect();
        titles.sort();
        assert_eq!((rec().threads.len(), rec().threads_seq, named(&core, id).1.len(), titles), (2, 2, 2, vec!["Pilot · 2".to_string(), "Pilot · 3".to_string()]));
        for _ in 2..THREADS_MAX - 1 { let _ = ok(open_thread(&app, id, None).await); }
        // one place left and two requests at once: one is opened, the other is told why not — and makes no session
        let made = core.made.load(Ordering::Relaxed);
        let (x, y) = tokio::join!(open_thread(&app, id, None), open_thread(&app, id, None));
        let (opened, not): (Vec<_>, Vec<_>) = [x, y].into_iter().partition(|r| r.is_ok());
        assert_eq!((opened.len(), not.len()), (1, 1));
        assert_eq!(refused(not.into_iter().next().unwrap()), (StatusCode::CONFLICT, "the bot already has 8 chats open — no more are allowed. Close one of them: the chat stays in the workspace".to_string()));
        assert_eq!((core.made.load(Ordering::Relaxed), rec().threads.len(), named(&core, id).1.len()), (made + 1, THREADS_MAX, THREADS_MAX));
        // the common chat is not one of them: it is opened as ever
        let _ = ok(chat(State(app.clone()), Path(b.id.clone()), None).await);
        assert_eq!(rec().threads.len(), THREADS_MAX);
        // two closes of one conversation at once: closed once
        session_is(&core, &one, at_rest());
        let (p, q) = tokio::join!(close_thread(&app, id, &one), close_thread(&app, id, &one));
        assert_eq!([p.is_ok(), q.is_ok()].iter().filter(|ok| **ok).count(), 1);
        assert_eq!(rec().threads.len(), THREADS_MAX - 1);
        // … and there is room for one more
        let _ = ok(open_thread(&app, id, None).await);
        assert_eq!((rec().threads.len(), rec().threads_seq as usize), (THREADS_MAX, THREADS_MAX + 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An edit of the bot's mode, model or effort reaches every conversation of it that runs — the chat and the ones open next to it; one
    /// opened after an edit that waited for the workspace began with the record as it is and is told nothing. A new engine leaves them all
    /// open: the chat is to go there, the ones next to it stay on theirs — and from then on a new model of the bot is told to those on its
    /// engine alone, a new mode to all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_reaches_every_conversation_of_the_bot() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let id = b.id.as_str();
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let s1 = sid_of(&ok(open_thread(&app, id, None).await));
        let c = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        let s2 = sid_of(&ok(open_thread(&app, id, None).await));
        let told = || -> Vec<(String, String)> { core.told.lock().unwrap().iter().map(|(s, what, _)| (s.clone(), what.clone())).collect() };
        let pairs = |sessions: &[&String], what: &[&str]| -> Vec<(String, String)> { sessions.iter().flat_map(|s| what.iter().map(|w| (s.to_string(), w.to_string()))).collect() };
        let _ = ok(edit(json!({ "max_workers": 3, "max_threads": 3 })).await);
        assert!(told().is_empty(), "the limits are the settings file's to carry");
        let _ = ok(edit(json!({ "mode": "dispatcher", "model": "claude-haiku-5-5", "effort": "low" })).await);
        assert_eq!(told(), pairs(&[&c, &s1, &s2], &["mode", "model", "effort"]), "the chat first, then the others as they were opened");
        assert_eq!(core.told.lock().unwrap()[4], (s1.clone(), "model".to_string(), json!({ "model": "claude-haiku-5-5", "agent": "claude" })), "with the engine it is of: a chat that has gone to another refuses it");
        // an edit saved while the workspace was stopped; a conversation opened once it runs, before the look: the look
        // tells the ones that were there, not the one that began with the record as it is
        core.told.lock().unwrap().clear();
        core.stopped.store(true, Ordering::Relaxed);
        let _ = ok(edit(json!({ "effort": "high" })).await);
        core.stopped.store(false, Ordering::Relaxed);
        let s3 = sid_of(&ok(open_thread(&app, id, None).await));
        assert_eq!(core.created.lock().unwrap().last().unwrap()["effort"], "high");
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!(told(), pairs(&[&c, &s1, &s2], &["effort"]), "{s3} is told nothing");
        // a new engine: every chat stays the bot's, in the record and in the settings; the main one alone is asked to go there, and none is
        // told a model of it
        core.told.lock().unwrap().clear();
        let next = ok(edit(json!({ "agent": "codex", "model": "gpt-6.2-sol", "mode": "full" })).await).0;
        assert_eq!((next.chat_session.as_deref(), next.threads.len(), next.threads_seq, named(&core, id)), (Some(c.as_str()), 3, 3, (json!(c), vec![s1.clone(), s2.clone(), s3.clone()], json!(3))));
        assert_eq!(told(), [pairs(&[&c, &s1, &s2, &s3], &["mode"]), pairs(&[&c], &["engine"])].concat());
        // … the next one is opened on the new engine
        let s4 = sid_of(&ok(open_thread(&app, id, None).await));
        let made = core.created.lock().unwrap().last().unwrap().clone();
        assert_eq!((made["agent"].as_str(), made["title"].as_str()), (Some("codex"), Some("Pilot · 5")));
        // … and a new model goes to the ones on the bot's engine — by their records in the hub's snapshot; one it says nothing of is asked by
        // the engine the model is of, and refuses it when it is on another —, a new mode to all
        let on = |sid: &str, agent: &str| json!({ "id": sid, "agent": agent, "status": "idle" });
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "hub": true, "sessions": [on(&c, "codex"), on(&s1, "claude"), on(&s2, "claude"), on(&s4, "codex")], "ptys": [] })]);
        core.told.lock().unwrap().clear();
        let _ = ok(edit(json!({ "model": "gpt-6.2-mini" })).await);
        assert_eq!(*core.told.lock().unwrap(), [&c, &s3, &s4].map(|s| (s.clone(), "model".to_string(), json!({ "model": "gpt-6.2-mini", "agent": "codex" }))).to_vec(), "{s1} and {s2} are on Claude Code");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub's look comes between the record of an edit and its settings file: the file of the workspace is behind from the record's save until
    /// it is written, and the new engine is not asked for by the one of before — an adapter that still reads a dispatcher there would refuse it,
    /// and a refusal is not asked again. The edit asks once its file is there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_new_engine_is_not_asked_for_by_the_file_of_before() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "mode": "dispatcher" })).await);
        let _ = ok(chat(State(app.clone()), Path(b.id.clone()), None).await);
        let mode = || serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap()["mode"].clone();
        let asked = || core.told.lock().unwrap().iter().filter(|(_, w, _)| w == "engine").count();
        core.put_delay_ms.store(700, Ordering::Relaxed);
        let (a2, id) = (app.clone(), b.id.clone());
        let edit = tokio::spawn(async move { ok(crate::botaccount::update(State(a2), Path(id), Json(json!({ "agent": "codex", "mode": "full" }))).await).0 });
        for _ in 0..200 { if find(&app, &b.id).unwrap().agent == "codex" { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        crate::botaccount::on_running(&app, &["orbit-api".to_string()]);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(!edit.is_finished() && mode() == "dispatcher" && file_behind(&app, &b), "the file is on its way");
        assert_eq!(asked(), 0, "nothing is asked by the file of before");
        assert_eq!((edit.await.unwrap()["engine_switch"]["state"].as_str(), mode(), asked(), file_behind(&app, &b)), (Some("message"), json!("full"), 1, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's page goes away in the middle of an edit, or of a pause — or the service is restarted —: its record is saved, and its file is
    /// not. The file is behind the record then, and the hub's next look writes it, and has the main chat asked for its engine.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_cut_short_is_made_good_by_the_next_look() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "mode": "dispatcher" })).await);
        let _ = ok(chat(State(app.clone()), Path(b.id.clone()), None).await);
        let settings = || serde_json::from_str::<Value>(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap();
        let ws = ["orbit-api".to_string()];
        // (what comes before the record asks the core for the project once: the cut falls into the second time, after it)
        core.project_delay_ms.store(400, Ordering::Relaxed);
        let edit = crate::botaccount::update(State(app.clone()), Path(b.id.clone()), Json(json!({ "agent": "codex", "mode": "full" })));
        assert!(tokio::time::timeout(Duration::from_millis(600), edit).await.is_err(), "cut");
        assert_eq!((find(&app, &b.id).unwrap().agent.as_str(), settings()["agent"].as_str(), file_behind(&app, &b)), ("codex", Some("claude"), true));
        core.project_delay_ms.store(0, Ordering::Relaxed);
        assert!(core.told.lock().unwrap().is_empty());
        assert_eq!(refresh_stale(&app, &ws.iter().cloned().collect()).await, 1);
        crate::botaccount::on_running(&app, &ws);
        for _ in 0..100 { if core.told.lock().unwrap().iter().any(|(_, w, _)| w == "engine") { break } tokio::time::sleep(Duration::from_millis(20)).await; }
        assert_eq!((settings()["agent"].as_str(), settings()["mode"].as_str(), core.told.lock().unwrap().iter().filter(|(_, w, _)| w == "engine").count()), (Some("codex"), Some("full"), 1));
        // a pause
        core.project_delay_ms.store(400, Ordering::Relaxed);
        let pause = save_and_write(&app, &b.id, |x| { x.paused = true; x.paused_at = Some(1); x.paused_by = Some("owner".into()); true });
        assert!(tokio::time::timeout(Duration::from_millis(200), pause).await.is_err(), "cut");
        core.project_delay_ms.store(0, Ordering::Relaxed);
        assert!(find(&app, &b.id).unwrap().paused && settings().get("paused").is_none() && file_behind(&app, &b));
        assert_eq!(refresh_stale(&app, &ws.iter().cloned().collect()).await, 1);
        assert_eq!(settings()["paused"]["by"], json!("owner"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A look that waited for an edit under way finds its file written and its mark gone: nothing is written twice.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_look_that_waited_for_an_edit_writes_nothing() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        core.put_delay_ms.store(300, Ordering::Relaxed);
        let before = core.puts.load(Ordering::Relaxed);
        let (a2, id) = (app.clone(), b.id.clone());
        let edit = tokio::spawn(async move { ok(update(State(a2), Path(id), Json(json!({ "role": "reviewer" }))).await).0 });
        for _ in 0..200 { if file_behind(&app, &b) { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 0);
        edit.await.unwrap();
        assert_eq!(core.puts.load(Ordering::Relaxed) - before, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub's look comes while an edit of one bot is writing its file — under the bot's lock, its mark put —: the messages to that bot wait for the
    /// file, those to the other bots of the workspace do not. The look finds nothing to write, and they would wait a minute for it. A file that is
    /// behind and that nobody is writing holds them while the look writes it, as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_of_one_bot_holds_up_no_other() {
        let (app, core, dir) = rig().await;
        let one = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let two = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:pilot:blue" })).await);
        let ws = ["orbit-api".to_string()];
        let quiet = || { let app = app.clone(); async move { while app.bots.refreshing.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(5)).await; } } };
        on_running(&app, &ws); quiet().await;
        let puts = core.puts.load(Ordering::Relaxed);
        let lock = app.bots.of(&two.id);
        let edit = lock.lock().await;
        stale_mark(&app, &two);
        on_running(&app, &ws);
        assert!(!settings_behind(&app, &one) && settings_behind(&app, &two));
        stale_take(&app, &two.id);
        drop(edit); quiet().await;
        assert!(!settings_behind(&app, &one) && !settings_behind(&app, &two) && core.puts.load(Ordering::Relaxed) == puts);
        core.put_delay_ms.store(500, Ordering::Relaxed);
        stale_mark(&app, &two);
        on_running(&app, &ws);
        assert!(settings_behind(&app, &one) && settings_behind(&app, &two), "the look writes it");
        quiet().await;
        assert!(!settings_behind(&app, &one) && !settings_behind(&app, &two));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A new mode is put by the asking one on Claude Code alone: a full bot on Codex has its hands from the start of its process, and its main
    /// chat, told to ask when the owner picks a dispatcher on Claude Code and takes it back in the same turn, would ask from the next turn on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_mode_is_told_to_chats_on_claude_code_alone() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "agent": "codex" })).await);
        let c = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        let edit = |v: Value| crate::botaccount::update(State(app.clone()), Path(b.id.clone()), Json(v));
        let told = || std::mem::take(&mut *core.told.lock().unwrap()).into_iter().map(|(_, w, _)| w).collect::<Vec<_>>();
        session_is(&core, &c, json!({ "agent": "codex" }));
        let hub = |agent: &str| app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "hub": true, "sessions": [{ "id": c, "agent": agent, "status": "working" }], "ptys": [] })]);
        // by the hub's record of the chat; and by the core's, the hub having none
        for seen in [true, false] {
            if seen { hub("codex") } else { app.hub.set_projects(Vec::new()) }
            told();
            let from = ok(edit(json!({ "agent": "claude", "mode": "dispatcher" })).await).0["engine_switch"]["from"].clone();
            let _ = ok(edit(from).await);
            assert_eq!((find(&app, &b.id).unwrap().mode.as_str(), told()), ("full", vec!["engine".to_string(), "engine".to_string()]), "{seen}");
        }
        // … on Claude Code by now
        hub("claude");
        let _ = ok(edit(json!({ "agent": "claude", "mode": "dispatcher" })).await);
        assert!(told().contains(&"mode".to_string()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot moved to Codex in a workspace with an adapter of before, its chats on Claude Code yet, and no snapshot of the workspace at the hub (a
    /// restart of the service): a new model of the bot is told to none of them — such an adapter would set it. Nobody says what a chat is on:
    /// an adapter of before is told nothing, one that changes engines is told, and refuses by the engine that goes with the model.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_is_told_to_no_chat_on_another_engine() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let c = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        let s = sid_of(&ok(open_thread(&app, &b.id, None).await));
        for x in [&c, &s] { session_is(&core, x, json!({ "agent": "claude" })); }
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let told = || std::mem::take(&mut *core.told.lock().unwrap()).into_iter().filter(|(_, w, _)| w == "model").map(|(x, _, _)| x).collect::<Vec<_>>();
        core.old_adapter.store(true, Ordering::Relaxed);
        let _ = ok(edit(json!({ "agent": "codex", "model": "gpt-6.2-sol" })).await);
        let _ = ok(edit(json!({ "model": "gpt-6.2-mini" })).await);
        assert!(told().is_empty(), "both are on Claude Code");
        *core.one_instead.lock().unwrap() = Some((502, json!({ "error": "agentd does not answer" })));
        let _ = ok(edit(json!({ "model": "gpt-6.2-sol" })).await);
        assert!(told().is_empty(), "nobody says, and the adapter is of before");
        core.old_adapter.store(false, Ordering::Relaxed);
        let _ = reachable(&app, "orbit-api").await;
        let _ = ok(edit(json!({ "model": "gpt-6.2-mini" })).await);
        assert_eq!(told(), [c, s], "the adapter judges");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A model saved while the workspace was stopped, and another engine chosen before the look that would have told it: the chats hear of it
    /// before they are left on the former engine — the main one, when the owner takes the engine back, is as the bot's record says.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_owed_is_told_before_a_new_engine() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "model": "claude-fable-5-2" })).await);
        let c = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        let s = sid_of(&ok(open_thread(&app, &b.id, None).await));
        for x in [&c, &s] { session_is(&core, x, json!({ "agent": "claude" })); }
        let edit = |v: Value| crate::botaccount::update(State(app.clone()), Path(b.id.clone()), Json(v));
        core.stopped.store(true, Ordering::Relaxed);
        let _ = ok(edit(json!({ "model": "claude-haiku-5-5" })).await);
        core.stopped.store(false, Ordering::Relaxed);
        core.told.lock().unwrap().clear();
        let from = ok(edit(json!({ "agent": "codex" })).await).0["engine_switch"]["from"].clone();
        let model = json!({ "model": "claude-haiku-5-5", "agent": "claude" });
        assert_eq!(core.told.lock().unwrap().iter().filter(|(_, w, _)| w == "model").cloned().collect::<Vec<_>>(), [&c, &s].map(|x| (x.clone(), "model".to_string(), model.clone())));
        let _ = ok(edit(from).await);
        assert_eq!((find(&app, &b.id).unwrap().model.as_str(), refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await), ("claude-haiku-5-5", 0));
        assert_eq!(core.told.lock().unwrap().iter().filter(|(_, w, _)| w == "model").count(), 2, "told once");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat open next to the main one may be on another engine, and only Claude Code runs a dispatcher: a change to it is refused while such
    /// a chat is open, in words that name the chat, at the field of the mode — by the hub's record of it, or by the core's list when the hub
    /// has none. One the owner is taking to Claude Code does not stand in the way; nor does the main chat, which goes where the bot goes; nor a
    /// chat closed; nor a workspace that is stopped: nothing says what its chats are on, and the edit goes on as it did.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dispatcher_has_no_chat_on_another_engine() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let c = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        let (s1, s2) = (sid_of(&ok(open_thread(&app, &b.id, None).await)), sid_of(&ok(open_thread(&app, &b.id, Some("Report for the week")).await)));
        let hub = |of: Value| app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "hub": true, "sessions": of, "ptys": [] })]);
        let words = "Only Claude Code has the “dispatcher” mode, and the chat “Report for the week” runs on the engine Codex: move it to Claude Code or close it, then change the mode.";
        // no snapshot of the hub yet: the core's list
        session_is(&core, &s2, json!({ "agent": "codex" }));
        assert_eq!(refused(edit(json!({ "mode": "dispatcher" })).await), (StatusCode::BAD_REQUEST, words.to_string()));
        hub(json!([{ "id": c, "agent": "claude" }, { "id": s1, "agent": "claude" }, { "id": s2, "agent": "codex", "title": "Pilot · 3", "label": "Report for the week" }]));
        let no = edit(json!({ "mode": "dispatcher", "max_workers": 3 })).await.unwrap_err();
        assert_eq!((no.0.1.now(), no.1), (words, Some("mode")));
        assert_eq!((find(&app, &b.id).unwrap().mode.as_str(), find(&app, &b.id).unwrap().max_workers), ("full", 2), "nothing of the edit is saved");
        // … on its way to Claude Code; the main chat on another engine
        hub(json!([{ "id": c, "agent": "codex" }, { "id": s1, "agent": "claude" }, { "id": s2, "agent": "codex", "engine_next": { "agent": "claude", "at": 1 } }]));
        assert_eq!(ok(edit(json!({ "mode": "dispatcher" })).await).0.mode, "dispatcher");
        // one that is a dispatcher already, with such a chat: other edits go
        hub(json!([{ "id": c, "agent": "claude" }, { "id": s2, "agent": "codex" }]));
        assert_eq!(ok(edit(json!({ "mode": "dispatcher", "max_workers": 4 })).await).0.max_workers, 4);
        let _ = ok(edit(json!({ "mode": "full" })).await);
        // the workspace stopped
        core.stopped.store(true, Ordering::Relaxed);
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "stopped", "sessions": [], "ptys": [] })]);
        assert_eq!(ok(edit(json!({ "mode": "dispatcher" })).await).0.mode, "dispatcher");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Where the bot's workers stand comes with its context as the workspace says it — checked on the way (botprogress.rs):
    /// a worker of no plain id is left out, a plan that is not one too; an adapter of before says nothing of it, and nothing
    /// is added.
    #[tokio::test]
    async fn the_progress_of_the_workers_comes_with_the_context_checked() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let ask = || context(State(app.clone()), Path(b.id.clone()), Query(HashMap::new()));
        assert!(ok(ask().await).0.get("workers_progress").is_none(), "an adapter of before: nothing added");
        let good = json!({ "worker": "5e550001-0000-4000-8000-000000000000", "last_line": "Rows so far: 120", "calls_turn": 1, "calls_total": 7, "calls_since": null, "turn_at": 1_795_000_000_000u64, "turn_open": true, "turn_end": null, "heard_at": 1_795_000_060_000u64,
            "plan": [{ "step": "Export the rows", "status": "in_progress" }], "plan_from": 0, "plan_done": 0, "plan_total": 1 });
        *core.context_more.lock().unwrap() = Some(json!({ "workers_progress": [good, { "worker": "../../victim", "calls_turn": 1 }, { "worker": "5e550002-0000-4000-8000-000000000000", "plan": [{ "step": "x", "status": "pwned" }], "plan_from": 0, "plan_done": 0, "plan_total": 1 }] }));
        let got = ok(ask().await).0["workers_progress"].clone();
        assert_eq!(got, json!([good, { "worker": "5e550002-0000-4000-8000-000000000000", "last_line": null, "calls_turn": 0, "calls_total": 0, "calls_since": null, "turn_at": null, "turn_open": false, "turn_end": null, "heard_at": null }]));
        // when the adapter put the context together: a time the app may count with — anything else left out, the rest of `now`
        // as it came
        *core.context_more.lock().unwrap() = Some(json!({ "now": { "at": 1_795_000_000_000u64, "paused": null } }));
        assert_eq!(ok(ask().await).0["now"], json!({ "at": 1_795_000_000_000u64, "paused": null }));
        for bad in [json!("soon"), json!(-1), json!(9_007_199_254_740_992u64), json!(1.5)] {
            *core.context_more.lock().unwrap() = Some(json!({ "now": { "at": bad, "paused": null } }));
            assert_eq!(ok(ask().await).0["now"], json!({ "paused": null }), "{bad}");
        }
        // … and which record of the bot its settings file carries: the record's `updated_at` the file was written with — the same
        // check; null (a file of before) as it came
        *core.context_more.lock().unwrap() = Some(json!({ "now": { "at": 1_795_000_000_000u64, "settings_at": 1_795_000_000u64, "paused": null } }));
        assert_eq!(ok(ask().await).0["now"]["settings_at"], json!(1_795_000_000u64));
        for (given, said) in [(json!(null), Some(Value::Null)), (json!("x"), None), (json!(-5), None), (json!(1e300), None)] {
            *core.context_more.lock().unwrap() = Some(json!({ "now": { "settings_at": given, "paused": null } }));
            assert_eq!(ok(ask().await).0["now"].get("settings_at").cloned(), said, "{given}");
        }
        // the settings file it reads carries the record's `updated_at`
        let rec = find(&app, &b.id).unwrap();
        assert_eq!(settings_body(&rec)["updated_at"], json!(rec.updated_at));
        assert!(rec.updated_at > 1_700_000_000, "{}", rec.updated_at);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The panel asks for the context of one conversation of the bot: the service passes on only what its record names —
    /// the chat or a conversation open next to it — and refuses anything else before a word of it reaches the core.
    #[tokio::test]
    async fn the_context_is_asked_for_a_conversation_of_the_record() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let id = b.id.as_str();
        let c = sid_of(&ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0);
        let s1 = sid_of(&ok(open_thread(&app, id, None).await));
        let ask = |thread: Option<&str>| context(State(app.clone()), Path(b.id.clone()), Query(thread.map(|t| ("thread".to_string(), t.to_string())).into_iter().collect()));
        let last = || { let l = core.bot_calls.lock().unwrap().last().cloned().unwrap(); (l.0, l.1, l.2) };
        let _ = ok(ask(Some(&s1)).await);
        assert_eq!(last(), ("GET".to_string(), format!("{id}/context"), Some(format!("thread={s1}"))));
        let _ = ok(ask(Some(&c)).await);
        assert_eq!(last().2, Some(format!("thread={c}")));
        for none in [None, Some(""), Some("   ")] { let _ = ok(ask(none).await); assert_eq!(last().2, None, "{none:?}: the common chat, as before"); }
        let n = core.bot_calls.lock().unwrap().len();
        for not_ours in ["5e559999-0000-4000-8000-000000000000", "../../victim?", "a&x=1", "%2e%2e"] { assert_eq!(refused(ask(Some(not_ours)).await), (StatusCode::NOT_FOUND, "the bot has no such open chat".to_string()), "{not_ours}"); }
        // a conversation the owner has closed is not the panel's to show any more
        session_is(&core, &s1, at_rest());
        let _ = ok(close_thread(&app, id, &s1).await);
        assert_eq!(refused(ask(Some(&s1)).await).0, StatusCode::NOT_FOUND);
        assert_eq!(core.bot_calls.lock().unwrap().len(), n, "what is refused here never reaches the core");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn memory_is_read_and_written_through_the_core() {
        // the older routes, answered by agentd's bot routes through the core
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "soul": "The personality." })).await);
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot/OWNER.md").as_deref(), Some(""), "the home has the owner profile from the start");
        let got = ok(memory_get(State(app.clone()), Path(b.id.clone())).await).0;
        assert_eq!(got, json!({ "soul": "The personality.", "owner": "", "memory": "", "limit": 8000, "limits": { "soul": 8000, "owner": 2000, "memory": 6000 }, "home": "/home/coder/.agentverse/bots/pilot" }));
        let put = |v: Value| memory_put(State(app.clone()), Path(b.id.clone()), Json(v));
        assert_eq!(refused(put(json!({ "memory": "é".repeat(MEMORY_LIMIT + 1) })).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(put(json!({ "owner": "é".repeat(OWNER_LIMIT + 1) })).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(put(json!({ "soul": 5 })).await).0, StatusCode::BAD_REQUEST);
        assert!(refused(put(json!({ "memory": "é".repeat(MEMORY_LIMIT + 1) })).await).1.contains("6000 characters at most"), "agentd's words come through");
        let after = ok(put(json!({ "memory": "2026-11-28: the owner likes short summaries\n", "owner": "first names\n" })).await).0;
        assert_eq!((after["soul"].as_str(), after["memory"].as_str(), after["owner"].as_str()), (Some("The personality."), Some("2026-11-28: the owner likes short summaries\n"), Some("first names\n")));
        assert_eq!(ok(put(json!({ "memory": "é".repeat(MEMORY_LIMIT) })).await).0["memory"].as_str().map(|m| m.chars().count()), Some(MEMORY_LIMIT), "the limit itself is allowed");
        // an old memory of 7500 can be cut down step by step, as the bot's tools may
        core.files.lock().unwrap().insert("/home/coder/.agentverse/bots/pilot/MEMORY.md".into(), "é".repeat(7500));
        assert_eq!(ok(put(json!({ "memory": "é".repeat(7000) })).await).0["memory"].as_str().map(|m| m.chars().count()), Some(7000));
        assert_eq!(refused(put(json!({ "memory": "é".repeat(7001) })).await).0, StatusCode::BAD_REQUEST, "not longer than it was");
        // a bot whose settings file went missing in the workspace still answers: the file is written again
        core.files.lock().unwrap().remove(&format!("/home/coder/.cloudos/bots/{}.json", b.id));
        assert_eq!(ok(memory_get(State(app.clone()), Path(b.id.clone())).await).0["soul"], "The personality.");
        assert!(file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).is_some());
        // every edit is the owner's, through agentd — not a file written past its history
        let edits: Vec<(String, String, Value)> = core.bot_calls.lock().unwrap().iter().filter(|(m, ..)| m == "PUT").map(|(m, op, _, body)| (m.clone(), op.clone(), serde_json::from_str(body).unwrap())).collect();
        assert!(edits.contains(&("PUT".to_string(), format!("{}/texts/owner", b.id), json!({ "text": "first names\n", "by": "owner" }))));
        assert!(edits.iter().any(|(_, op, body)| op == &format!("{}/texts/memory", b.id) && body["text"] == "2026-11-28: the owner likes short summaries\n"));
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(memory_get(State(app.clone()), Path(b.id.clone())).await), (StatusCode::CONFLICT, STOPPED.to_string()));
        assert_eq!(refused(put(json!({ "memory": "" })).await).0, StatusCode::CONFLICT);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn memory_options_are_checked_and_have_defaults() {
        // an old record has none: the defaults
        let old = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }));
        assert_eq!(old.memory, MemoryOptions::default());
        assert!(old.memory.diary && old.memory.diary_days == 90 && old.memory.sleep && old.memory.sleep_when == "night" && old.memory.sleep_apply == "auto" && !old.memory.owner_approval && old.memory.propose_soul && old.memory.compress_in_chat && old.memory.notify_chat && !old.memory.notify_channel && old.memory.language == "owner");
        let bad_one = |m: Value| { let mut b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "memory": m })); check(&mut b, &nowhere()).unwrap_err() };
        assert!(bad_one(json!({ "diary_days": 0 })).contains("1 to 3650"));
        assert!(bad_one(json!({ "diary_days": 4000 })).contains("1 to 3650"));
        assert!(bad_one(json!({ "sleep_when": "noon" })).contains("night or idle"));
        assert!(bad_one(json!({ "sleep_apply": "later" })).contains("auto (at once) or ask"));
        assert!(bad_one(json!({ "language": "fr" })).contains("owner (as the owner writes) or en"));
        assert!(bad_one(json!({ "sleep_model": "claude haiku" })).contains("one word"));
        assert!(bad_one(json!({ "sleep_model": "--settings=/tmp/x" })).contains("cannot begin with “-”"));
        let mut b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "model": "-p" }));
        assert!(check(&mut b, &nowhere()).unwrap_err().contains("cannot begin"));
        assert!(bad_one(json!({ "sleep_hour": 24 })).contains("0 to 23"));
        assert!(bad_one(json!({ "sleep_idle_pct": 40 })).contains("50–95"));
        assert!(bad_one(json!({ "sleep_idle_pct": 96 })).contains("50–95"));
        assert_eq!((old.memory.sleep_hour, old.memory.sleep_idle_pct), (3, 70));
        assert!(serde_json::from_value::<Bot>(json!({ "memory": { "diary": "yes" } })).is_err(), "a switch is a boolean");
        // the switches `flush` and `screen`: on, at three quarters; the mark 50–90 in steps of 5; a switch and the mark of
        // their types
        assert!(old.memory.flush && old.memory.flush_pct == 75 && old.memory.screen);
        for pct in [45, 95, 77, 0, 100] { assert!(bad_one(json!({ "flush_pct": pct })).contains("50–90% full, in steps of 5"), "{pct}"); }
        for pct in [50, 55, 75, 90] { let mut b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "memory": { "flush_pct": pct } })); assert!(check(&mut b, &nowhere()).is_ok(), "{pct}"); }
        for m in [json!({ "flush": "yes" }), json!({ "screen": 1 }), json!({ "flush_pct": "75" }), json!({ "flush_pct": 75.5 }), json!({ "flush_pct": -75 })] { assert!(serde_json::from_value::<Bot>(json!({ "memory": m })).is_err(), "{m}"); }
        // a patch names some of them; the rest stay; an unknown one is refused
        let base = serde_json::to_value(MemoryOptions::default()).unwrap();
        let merged: MemoryOptions = serde_json::from_value(ok(memory_patch(&base, &json!({ "owner_approval": true, "diary_days": 30 })))).unwrap();
        assert_eq!(merged, MemoryOptions { owner_approval: true, diary_days: 30, ..MemoryOptions::default() });
        let merged: MemoryOptions = serde_json::from_value(ok(memory_patch(&serde_json::to_value(&merged).unwrap(), &json!({ "flush_pct": 60, "screen": false })))).unwrap();
        assert_eq!(merged, MemoryOptions { owner_approval: true, diary_days: 30, flush_pct: 60, screen: false, ..MemoryOptions::default() });
        // an old record names none of them: the defaults
        let before: Bot = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "memory": { "diary": false, "language": "en" } }));
        assert_eq!(before.memory, MemoryOptions { diary: false, language: "en".into(), ..MemoryOptions::default() });
        assert!(refused(memory_patch(&base, &json!({ "dreams": true }))).1.contains("unknown memory setting"));
        assert!(refused(memory_patch(&base, &json!(true))).1.contains("an object"));
    }

    #[tokio::test]
    async fn the_memory_options_go_into_the_settings_file() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "memory": { "diary": false } })).await);
        assert_eq!(b.memory, MemoryOptions { diary: false, ..MemoryOptions::default() });
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        assert_eq!(settings()["memory"]["diary"], false);
        // "only with my consent": the switch reaches agentd's file, the other options stay
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "memory": { "owner_approval": true, "language": "en" } }))).await).0;
        assert_eq!((next.memory.owner_approval, next.memory.language.as_str(), next.memory.diary), (true, "en", false));
        assert_eq!((settings()["memory"]["owner_approval"].as_bool(), settings()["memory"]["language"].as_str(), settings()["memory"]["diary"].as_bool()), (Some(true), Some("en"), Some(false)));
        assert_eq!(refused(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "memory": { "sleep_when": "noon" } }))).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "memory": { "nightmares": true } }))).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(find(&app, &b.id).ok().unwrap().memory, next.memory, "a refused edit changes nothing");
        // the switches `flush` and `screen`, one at a time: the others stay, the file has them
        assert_eq!((settings()["memory"]["flush"].as_bool(), settings()["memory"]["flush_pct"].as_u64(), settings()["memory"]["screen"].as_bool()), (Some(true), Some(75), Some(true)));
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "memory": { "flush_pct": 60 } }))).await).0;
        assert_eq!((next.memory.flush_pct, next.memory.flush, next.memory.screen, next.memory.owner_approval, next.memory.diary), (60, true, true, true, false));
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "memory": { "flush": false, "screen": false } }))).await).0;
        assert_eq!((next.memory.flush_pct, next.memory.flush, next.memory.screen), (60, false, false));
        assert_eq!((settings()["memory"]["flush"].as_bool(), settings()["memory"]["flush_pct"].as_u64(), settings()["memory"]["screen"].as_bool(), settings()["memory"]["language"].as_str()), (Some(false), Some(60), Some(false), Some("en")));
        for bad in [json!({ "flush_pct": 62 }), json!({ "flush_pct": 95 }), json!({ "flush": "off" }), json!({ "screen": null })] {
            assert_eq!(refused(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "memory": bad.clone() }))).await).0, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(find(&app, &b.id).ok().unwrap().memory, next.memory, "a refused edit changes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    const C1: &str = "0e000000-0000-4000-8000-000000000001";
    const C2: &str = "0e000000-0000-4000-8000-000000000002";

    #[test]
    fn the_access_to_conversations_is_checked_and_has_defaults() {
        // an old record: every conversation, no writing
        let old = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }));
        assert_eq!(old.access, Access { conversations: "all".into(), selected: Vec::new(), write: false });
        let base = serde_json::to_value(Access::default()).unwrap();
        // a patch names some of the fields; `selected` is replaced whole; the rest stays
        let merged: Access = serde_json::from_value(ok(access_patch(&base, &json!({ "write": true })))).unwrap();
        assert_eq!(merged, Access { write: true, ..Access::default() });
        let ticked = ok(access_patch(&serde_json::to_value(&merged).unwrap(), &json!({ "conversations": "selected", "selected": [C1, C2] })));
        let again: Access = serde_json::from_value(ok(access_patch(&ticked, &json!({ "selected": [C2] })))).unwrap();
        assert_eq!(again, Access { conversations: "selected".into(), selected: vec![C2.into()], write: true });
        // the shape of each field is refused before anything is laid over
        for (bad_patch, words) in [(json!(true), "an object"), (json!({ "everything": true }), "unknown setting of the access"), (json!({ "write": "yes" }), "true or false"), (json!({ "write": 1 }), "true or false"),
            (json!({ "conversations": 1 }), "all or selected"), (json!({ "selected": C1 }), "a list of chat ids"), (json!({ "selected": [1] }), "strings"), (json!({ "selected": vec![C1; SELECTED_MAX + 1] }), "500 at most")] {
            assert!(refused(access_patch(&base, &bad_patch)).1.contains(words), "{bad_patch}");
        }
        // the values: a scope of the two, ids of the shape a conversation has, each once
        let bad_one = |a: Value| { let mut b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "access": a })); check(&mut b, &nowhere()).unwrap_err() };
        assert!(bad_one(json!({ "conversations": "everything" })).contains("all (every chat) or selected"));
        for id in ["0E000000-0000-4000-8000-000000000001", "0e000000-0000-4000-8000-00000000001", "../../etc/passwd", "", "0e000000_0000_4000_8000_000000000001"] { assert!(bad_one(json!({ "selected": [id] })).contains("is not a chat id"), "{id}"); }
        let many: Vec<String> = (0..=SELECTED_MAX).map(|i| format!("{i:08x}-0000-4000-8000-000000000000")).collect();
        assert!(bad_one(json!({ "selected": many })).contains("500 at most"));
        let mut b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "access": { "conversations": "selected", "selected": [C1, C2, C1] } }));
        ok(check(&mut b, &nowhere()).map_err(|u| bad(u.text)));
        assert_eq!(b.access.selected, [C1, C2]);
        let full: Vec<String> = (0..SELECTED_MAX).map(|i| format!("{i:08x}-0000-4000-8000-000000000000")).collect();
        let mut b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "access": { "selected": full } }));
        assert!(check(&mut b, &nowhere()).is_ok(), "500 is allowed");
        assert!(serde_json::from_value::<Bot>(json!({ "access": { "write": "yes" } })).is_err(), "a switch is a boolean");
    }

    #[tokio::test]
    async fn the_access_to_conversations_goes_into_the_settings_file() {
        let (app, core, dir) = rig().await;
        // (a new bot that names no `write` may write: this one says it may not — `a_new_bot_is_open_as_at_orca`)
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "access": { "conversations": "selected", "selected": [C1], "write": false } })).await);
        assert_eq!(b.access, Access { conversations: "selected".into(), selected: vec![C1.into()], write: false });
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        assert_eq!(settings()["access"], json!({ "conversations": "selected", "selected": [C1], "write": false }));
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        // one field at a time: the others stay
        let next = ok(edit(json!({ "access": { "write": true } })).await).0;
        assert_eq!(next.access, Access { conversations: "selected".into(), selected: vec![C1.into()], write: true });
        assert_eq!(settings()["access"], json!({ "conversations": "selected", "selected": [C1], "write": true }));
        let next = ok(edit(json!({ "access": { "selected": [C2, C2] } })).await).0;
        assert_eq!((next.access.selected.clone(), next.access.write), (vec![C2.to_string()], true), "the list is replaced whole, each id once");
        assert_eq!(settings()["access"]["selected"], json!([C2]));
        let next = ok(edit(json!({ "access": { "conversations": "all" } })).await).0;
        assert_eq!(settings()["access"], json!({ "conversations": "all", "selected": [C2], "write": true }), "the ticks are kept for the next time");
        // refused edits change nothing, in the record or in the file
        for bad_patch in [json!({ "access": { "conversations": "some" } }), json!({ "access": { "selected": ["x"] } }), json!({ "access": { "write": "yes" } }), json!({ "access": { "selected": vec![C1; SELECTED_MAX + 1] } }), json!({ "access": "all" })] {
            assert_eq!(refused(edit(bad_patch.clone()).await).0, StatusCode::BAD_REQUEST, "{bad_patch}");
        }
        assert_eq!(find(&app, &b.id).ok().unwrap().access, next.access);
        assert_eq!(settings()["access"], json!({ "conversations": "all", "selected": [C2], "write": true }));
        assert_eq!(refused(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue", "access": { "write": 1 } })).await).0, StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn stale_ids(app: &App) -> Vec<String> { stale_list(app).into_iter().map(|s| s.id).collect() }

    /// The hub's look has done what it could: nothing stale, no file behind the price table, no look under way.
    async fn settled(app: &Arc<App>) { for _ in 0..500 { if stale_list(app).is_empty() && prices_behind(app).is_empty() && !app.bots.refreshing.load(Ordering::SeqCst) { break } tokio::time::sleep(Duration::from_millis(10)).await; } }
    async fn look_over(app: &Arc<App>) { for _ in 0..500 { if !app.bots.refreshing.load(Ordering::SeqCst) { break } tokio::time::sleep(Duration::from_millis(10)).await; } }
    fn behind(app: &App) -> Vec<String> { prices_behind(app).into_iter().map(|b| b.id).collect() }
    fn put_price(app: &App, model: &str, output: f64) { let mut s = crate::api::settings_value(app); s["prices"][model]["output"] = json!(output); app.store.put_kv("settings", &s).unwrap(); }

    /// The price table reaches the settings files: with the file of a new bot, and again whenever the table changes — the
    /// hub's look finds the files behind it and writes them, for a stopped workspace once it runs. What is remembered of
    /// a file is the table it was written from, once it is written: a write that failed leaves the file behind. A table
    /// that does not fit agentd's limit goes in part, and the file says so.
    #[tokio::test]
    async fn the_price_table_reaches_the_settings_files() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let settings = || -> Value { serde_json::from_str(&file(&core, &path).unwrap()).unwrap() };
        let (ws, running) = (["orbit-api".to_string()], ["orbit-api".to_string()].into_iter().collect::<HashSet<String>>());
        let put_prices = |change: &dyn Fn(&mut Value)| { let mut s = crate::api::settings_value(&app); change(&mut s["prices"]); app.store.put_kv("settings", &s).unwrap(); };
        // a new bot's file carries the table as the settings have it — here the one of a fresh installation — and is level
        // with it: the look has nothing to write
        assert_eq!(settings()["prices"], prices_body(&crate::prices::default_prices()));
        assert_eq!(settings()["prices"]["claude-opus-5-5"], json!([4.0, 20.0, 0.2, 5.0]));
        assert!(settings().get("prices_omitted").is_none() && behind(&app).is_empty() && stale_list(&app).is_empty());
        let puts = core.puts.load(Ordering::Relaxed);
        on_running(&app, &ws);
        assert!(!app.bots.refreshing.load(Ordering::SeqCst) && refresh_stale(&app, &running).await == 0 && core.puts.load(Ordering::Relaxed) == puts);
        // the first look of a service that wrote no prices before — nothing is remembered of any file: every file is
        // behind the table, written, and done
        core.files.lock().unwrap().insert(path.clone(), settings_body(&b).to_string());
        app.store.put_kv(PRICES_KEY, &json!(null)).unwrap();
        assert_eq!(behind(&app), [b.id.clone()]);
        assert_eq!(refresh_stale(&app, &running).await, 1);
        assert_eq!(settings(), laid(&app, &b));
        assert!(behind(&app).is_empty() && stale_list(&app).is_empty() && refresh_stale(&app, &running).await == 0, "the same table: nothing more to write");
        // the owner changes a price and adds a model (or a sync does): the look after it writes the files
        put_prices(&|p| { p["gpt-6.2-sol"]["output"] = json!(12.0); p["kimi-k3"] = json!({ "input": 0.2, "output": 1.0 }); });
        assert_eq!(settings()["prices"]["gpt-6.2-sol"], json!([2.0, 10.0, 0.1, 2.5]), "not before the look");
        on_running(&app, &ws);
        settled(&app).await;
        assert_eq!((settings()["prices"]["gpt-6.2-sol"].clone(), settings()["prices"]["kimi-k3"].clone()), (json!([2.0, 12.0, 0.1, 2.5]), json!([0.2, 1.0, 0.0, 0.0])));
        assert_eq!(settings(), laid(&app, &b));
        assert!(core.told.lock().unwrap().is_empty() && stale_list(&app).is_empty(), "the bot's record did not change: its chat is told nothing, nothing is marked stale");
        // what is not a price changes no file: a row without one, the window of a model, the day of a sync
        put_prices(&|p| { p["devin/swe-2"] = json!({ "note": "no price" }); p["gpt-6.2-sol"]["context"] = json!(999); p["gpt-6.2-sol"]["synced_at"] = json!(1_797_000_000u64); });
        assert!(behind(&app).is_empty());
        // a stopped workspace: its file stays behind the table until it runs — the look that does not see it running has
        // nothing to do, and nothing is marked
        put_prices(&|p| { p["kimi-k3"]["output"] = json!(2.0); });
        assert_eq!(behind(&app), [b.id.clone()]);
        on_running(&app, &[]);
        assert!(!app.bots.refreshing.load(Ordering::SeqCst), "no look is started for it");
        assert_eq!(refresh_stale(&app, &HashSet::new()).await, 0);
        assert_eq!((settings()["prices"]["kimi-k3"].clone(), behind(&app), stale_ids(&app)), (json!([0.2, 1.0, 0.0, 0.0]), vec![b.id.clone()], Vec::<String>::new()));
        assert_eq!(refresh_stale(&app, &running).await, 1);
        assert_eq!((settings()["prices"]["kimi-k3"].clone(), behind(&app)), (json!([0.2, 2.0, 0.0, 0.0]), Vec::<String>::new()));
        // a write the workspace refuses is not remembered as written: the file stays behind, and the next look writes it
        put_prices(&|p| { p["kimi-k3"]["output"] = json!(2.5); });
        core.put_fails.store(true, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &running).await, 0);
        assert_eq!((settings()["prices"]["kimi-k3"].clone(), behind(&app)), (json!([0.2, 2.0, 0.0, 0.0]), vec![b.id.clone()]));
        core.put_fails.store(false, Ordering::Relaxed);
        on_running(&app, &ws);
        settled(&app).await;
        assert_eq!((settings()["prices"]["kimi-k3"].clone(), behind(&app)), (json!([0.2, 2.5, 0.0, 0.0]), Vec::<String>::new()));
        // an edit of the bot writes the table as it is then, with the record: the file is level with both
        put_prices(&|p| { p["kimi-k3"]["output"] = json!(3.0); });
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "budget_day_usd": 2 }))).await).0;
        assert_eq!((settings()["prices"]["kimi-k3"].clone(), settings()["budget_day_usd"].as_f64(), behind(&app)), (json!([0.2, 3.0, 0.0, 0.0]), Some(2.0), Vec::<String>::new()));
        // a table that does not fit what agentd reads: the file carries a part of it and says so — the bot keeps its limits
        // and its tools, and its panel tells the owner that the table is not whole
        put_prices(&|p| { *p = table_of(3000); });
        on_running(&app, &ws);
        settled(&app).await;
        let text = file(&core, &path).unwrap();
        assert!(text.len() <= SETTINGS_MAX, "{}", text.len());
        let mut laid = settings();
        let rows = laid.as_object_mut().unwrap().remove("prices").and_then(|p| p.as_object().map(|p| p.len())).unwrap_or(0);
        assert!(rows > 500 && rows < 3000 && laid.as_object_mut().unwrap().remove("prices_partial") == Some(json!(true)) && laid == settings_body(&next), "{rows}");
        assert!(behind(&app).is_empty(), "a part of the table is the table written: the look does not write the file over and over");
        // and with it whole again once it fits
        put_prices(&|p| { *p = table_of(40); });
        on_running(&app, &ws);
        settled(&app).await;
        assert_eq!((settings()["prices"].as_object().map(|p| p.len()), settings().get("prices_partial"), settings().get("prices_omitted")), (Some(40), None, None));
        // a bot that is deleted is remembered no more
        assert!(prices_written(&app).contains_key(&b.id));
        assert_eq!(delete(State(app.clone()), Path(b.id.clone())).await.ok(), Some(StatusCode::NO_CONTENT));
        assert!(prices_written(&app).is_empty() && behind(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The look at the price table leaves an edit of a bot its word to the chat. The table has changed; the owner changes
    /// the bot's model and effort — the record is saved, the core is asked whether the workspace runs — and the look comes
    /// at that moment. It marks nothing: a mark made then, with the record already saved, would pass for "the record the
    /// workspace had", and the chat would be told nothing of the edit. Running or stopped, the chat hears of the edit; and
    /// an edit that comes while the look's own file is on its way is written after it, not under it.
    #[tokio::test]
    async fn the_look_at_the_price_table_leaves_an_edit_its_word_to_the_chat() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let sid = ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str().unwrap().to_string();
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let settings = || -> Value { serde_json::from_str(&file(&core, &path).unwrap()).unwrap() };
        let ws = ["orbit-api".to_string()];
        let edit = |fields: Value| { let (app, id) = (app.clone(), b.id.clone()); tokio::spawn(async move { update(State(app), Path(id), Json(fields)).await.map(|j| j.0) }) };
        let told = |model: &str, effort: &str| vec![(sid.clone(), "model".to_string(), json!({ "model": model, "agent": "claude" })), (sid.clone(), "effort".to_string(), json!({ "effort": effort, "agent": "claude" }))];
        on_running(&app, &ws);
        settled(&app).await;
        assert!(behind(&app).is_empty() && stale_list(&app).is_empty());
        // the workspace runs. A price changes; the edit has saved its record and waits for the core (300 ms); the look
        core.told.lock().unwrap().clear();
        put_price(&app, "gpt-6.2-sol", 12.0);
        core.project_delay_ms.store(300, Ordering::Relaxed);
        let saving = edit(json!({ "model": "claude-haiku-5-5", "effort": "low" }));
        tokio::time::sleep(Duration::from_millis(100)).await;
        on_running(&app, &ws);
        let next = ok(saving.await.unwrap());
        core.project_delay_ms.store(0, Ordering::Relaxed);
        settled(&app).await;
        assert_eq!(*core.told.lock().unwrap(), told("claude-haiku-5-5", "low"), "the chat is told of the edit");
        assert_eq!((settings(), behind(&app), stale_ids(&app)), (laid(&app, &next), Vec::<String>::new(), Vec::<String>::new()));
        assert_eq!(settings()["prices"]["gpt-6.2-sol"], json!([2.0, 12.0, 0.1, 2.5]));
        // the workspace is stopped. The same: the edit's own mark of a stale file is the edit's — the look that writes the
        // file once the workspace runs tells the chat what the edit changed
        core.told.lock().unwrap().clear();
        core.stopped.store(true, Ordering::Relaxed);
        put_price(&app, "gpt-6.2-sol", 13.0);
        core.project_delay_ms.store(300, Ordering::Relaxed);
        let saving = edit(json!({ "model": "claude-sonnet-5-5", "effort": "high" }));
        tokio::time::sleep(Duration::from_millis(100)).await;
        on_running(&app, &[]);
        let next = ok(saving.await.unwrap());
        core.project_delay_ms.store(0, Ordering::Relaxed);
        look_over(&app).await;
        let marks = stale_list(&app);
        assert!(marks.len() == 1 && marks[0].was.as_ref().map(|w| (w.model.as_str(), w.effort.as_str())) == Some(("claude-haiku-5-5", "low")), "the edit's mark holds the record the workspace has: {marks:?}");
        assert!(core.told.lock().unwrap().is_empty() && next.model == "claude-sonnet-5-5", "a stopped workspace: nobody to tell yet");
        core.stopped.store(false, Ordering::Relaxed);
        on_running(&app, &ws);
        settled(&app).await;
        assert_eq!(*core.told.lock().unwrap(), told("claude-sonnet-5-5", "high"), "the chat is told of the edit made while the workspace was stopped");
        assert_eq!((settings(), settings()["prices"]["gpt-6.2-sol"].clone()), (laid(&app, &next), json!([2.0, 13.0, 0.1, 2.5])));
        // the look's own file is on its way to a slow workspace (300 ms) when an edit comes: the edit waits for the bot's
        // lock and writes after the look — its record is not written over by the one the look read
        core.told.lock().unwrap().clear();
        put_price(&app, "gpt-6.2-sol", 14.0);
        let puts = core.puts.load(Ordering::Relaxed);
        core.put_delay_ms.store(300, Ordering::Relaxed);
        on_running(&app, &ws);
        for _ in 0..200 { if core.puts.load(Ordering::Relaxed) > puts { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert_eq!(core.puts.load(Ordering::Relaxed), puts + 1, "the look's file is on its way");
        core.put_delay_ms.store(0, Ordering::Relaxed);
        let next = ok(edit(json!({ "budget_day_usd": 3, "effort": "medium" })).await.unwrap());
        settled(&app).await;
        assert_eq!((settings(), settings()["budget_day_usd"].as_f64(), settings()["prices"]["gpt-6.2-sol"].clone()), (laid(&app, &next), Some(3.0), json!([2.0, 14.0, 0.1, 2.5])));
        assert_eq!(*core.told.lock().unwrap(), vec![(sid.clone(), "effort".to_string(), json!({ "effort": "medium", "agent": "claude" }))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What is remembered of a settings file is the table it was written from, and only once it is written. The table
    /// changes while a file is on its way to a slow workspace: the file that lands carries the table before last, is not
    /// taken for level with the new one, and the next look writes it again.
    #[tokio::test]
    async fn a_table_that_changes_while_a_file_is_on_its_way_reaches_it_at_the_next_look() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let path = format!("/home/coder/.cloudos/bots/{}.json", b.id);
        let output = || -> Value { serde_json::from_str::<Value>(&file(&core, &path).unwrap()).unwrap()["prices"]["gpt-6.2-sol"][1].clone() };
        let ws = ["orbit-api".to_string()];
        on_running(&app, &ws);
        settled(&app).await;
        assert_eq!((output(), behind(&app)), (json!(10.0), Vec::<String>::new()));
        // the table changes; the look writes the file — the write takes 300 ms
        put_price(&app, "gpt-6.2-sol", 11.0);
        let puts = core.puts.load(Ordering::Relaxed);
        core.put_delay_ms.store(300, Ordering::Relaxed);
        on_running(&app, &ws);
        for _ in 0..200 { if core.puts.load(Ordering::Relaxed) > puts { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert_eq!((core.puts.load(Ordering::Relaxed), output()), (puts + 1, json!(10.0)), "the file with $11 is on its way");
        // the table changes again, and a look comes (the memory state of a workspace changed): one look at a time
        put_price(&app, "gpt-6.2-sol", 12.0);
        on_running(&app, &ws);
        core.put_delay_ms.store(0, Ordering::Relaxed);
        look_over(&app).await;
        // the file that landed is the one that was on its way, and it is not taken for written from the table as it is now
        assert_eq!((output(), behind(&app), core.puts.load(Ordering::Relaxed)), (json!(11.0), vec![b.id.clone()], puts + 1));
        // the next look writes it
        on_running(&app, &ws);
        settled(&app).await;
        assert_eq!((output(), behind(&app), stale_ids(&app)), (json!(12.0), Vec::<String>::new(), Vec::<String>::new()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An edit saved while the workspace is stopped reaches its settings file soon after the workspace runs — a narrowed
    /// access to the conversations does not wait for the next opening of the chat.
    #[tokio::test]
    async fn settings_saved_while_stopped_reach_the_workspace_once_it_runs() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "access": { "conversations": "all", "write": true } })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let running: HashSet<String> = ["orbit-api".to_string()].into_iter().collect();
        assert!(stale_list(&app).is_empty());
        // stopped: the record changes, the file cannot — it is remembered as stale, with the record the workspace had
        core.stopped.store(true, Ordering::Relaxed);
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "access": { "conversations": "selected", "selected": [C1], "write": false }, "budget_day_usd": 2 }))).await).0;
        assert_eq!((settings()["access"]["write"].as_bool(), settings()["budget_day_usd"].as_f64()), (Some(true), Some(0.0)));
        assert_eq!(stale_list(&app), [Stale { id: b.id.clone(), was: Some(b.clone()) }]);
        // a second edit keeps the record the workspace had
        let next2 = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await).0;
        assert_eq!(stale_list(&app)[0].was.as_ref(), Some(&b));
        // a look while it is still stopped writes nothing and forgets nothing
        assert_eq!(refresh_stale(&app, &HashSet::new()).await, 0);
        assert_eq!((settings()["access"]["write"].as_bool(), stale_ids(&app).len()), (Some(true), 1));
        // it runs: the look writes the record as it is — every setting, not only the access — and the file is stale no more
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &running).await, 1);
        assert_eq!(settings(), laid(&app, &next2));
        assert_eq!((settings()["access"].clone(), settings()["budget_day_usd"].as_f64(), settings()["max_workers"].as_u64()), (json!({ "conversations": "selected", "selected": [C1], "write": false }), Some(2.0), Some(3)));
        assert_ne!(next, next2);
        assert!(stale_list(&app).is_empty());
        assert_eq!(refresh_stale(&app, &running).await, 0, "nothing more to write");
        // the hub's look does it in the background, one look at a time, and lets the next one go when it ends
        core.stopped.store(true, Ordering::Relaxed);
        let next = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "access": { "write": true } }))).await).0;
        core.stopped.store(false, Ordering::Relaxed);
        on_running(&app, &["orbit-api".to_string()]);
        for _ in 0..200 { if stale_list(&app).is_empty() && !app.bots.refreshing.load(Ordering::SeqCst) { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert!(stale_list(&app).is_empty() && !app.bots.refreshing.load(Ordering::SeqCst));
        assert_eq!(settings()["access"]["write"], true);
        assert_eq!(settings(), laid(&app, &next));
        // a save in a running workspace leaves nothing stale; a stale bot that is deleted leaves the list
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await);
        assert!(stale_list(&app).is_empty());
        core.stopped.store(true, Ordering::Relaxed);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 4 }))).await);
        assert_eq!(stale_ids(&app).len(), 1);
        assert_eq!(ok(delete(State(app.clone()), Path(b.id.clone())).await), StatusCode::NO_CONTENT);
        assert!(stale_list(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The look that writes a stale file tells the bot's chat what a save would have told it — the model and the effort
    /// changed while the workspace was stopped.
    #[tokio::test]
    async fn the_look_tells_the_chat_what_a_save_would() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let sid = ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str().unwrap().to_string();
        core.stopped.store(true, Ordering::Relaxed);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "model": "claude-haiku-5-5", "effort": "low" }))).await);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "max_workers": 3 }))).await);
        assert!(core.told.lock().unwrap().is_empty(), "a stopped workspace: nobody to tell");
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!(*core.told.lock().unwrap(), vec![(sid.clone(), "model".to_string(), json!({ "model": "claude-haiku-5-5", "agent": "claude" })), (sid.clone(), "effort".to_string(), json!({ "effort": "low", "agent": "claude" }))]);
        // an edit stopped, the next one running: the chat hears of both
        core.told.lock().unwrap().clear();
        core.stopped.store(true, Ordering::Relaxed);
        // a new bot has hands: the edit while stopped switches it to the dispatcher (Claude Code has it)
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "mode": "dispatcher" }))).await);
        core.stopped.store(false, Ordering::Relaxed);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "effort": "high" }))).await);
        assert_eq!(*core.told.lock().unwrap(), vec![(sid.clone(), "mode".to_string(), json!({ "mode": "default" })), (sid, "effort".to_string(), json!({ "effort": "high", "agent": "claude" }))]);
        assert!(stale_list(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat begun after an edit saved while the workspace was stopped began with the record as it is: the look that writes
    /// the stale file tells it nothing (a Codex or Antigravity chat told "mode: default" would start asking).
    #[tokio::test]
    async fn a_chat_begun_after_the_edit_is_told_nothing() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "agent": "antigravity" })).await);
        let first = ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str().unwrap().to_string();
        core.stopped.store(true, Ordering::Relaxed);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "model": "gemini-4-hydrogen", "effort": "high" }))).await);
        core.stopped.store(false, Ordering::Relaxed);
        // the former conversation is gone: the next opening makes a new one, with the record as it is
        core.sessions.lock().unwrap().clear();
        let second = ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str().unwrap().to_string();
        assert_ne!(first, second);
        assert_eq!(core.created.lock().unwrap().last().unwrap()["model"], "gemini-4-hydrogen");
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert!(core.told.lock().unwrap().is_empty(), "{:?}", core.told.lock().unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A store that refuses the stale list does not lose a mark; the flag of a look goes down however the look ends.
    #[tokio::test]
    async fn a_mark_the_store_refused_is_kept() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let kept = || -> Vec<Stale> { app.store.get_kv(STALE_KEY).ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default() };
        app.store.exec_for_test("CREATE TRIGGER no_stale_i BEFORE INSERT ON kv WHEN NEW.key = 'bots_stale' BEGIN SELECT RAISE(ABORT, 'the store refuses'); END;
            CREATE TRIGGER no_stale_u BEFORE UPDATE ON kv WHEN NEW.key = 'bots_stale' BEGIN SELECT RAISE(ABORT, 'the store refuses'); END;").unwrap();
        core.stopped.store(true, Ordering::Relaxed);
        let _ = ok(update(State(app.clone()), Path(b.id.clone()), Json(json!({ "budget_day_usd": 2 }))).await);
        assert!(kept().is_empty(), "the store refused it");
        assert_eq!(stale_ids(&app), [b.id.clone()], "the mark is kept in memory");
        // a look stores it again (refused again: still in memory); once the store takes it, it is the store's
        assert_eq!(refresh_stale(&app, &HashSet::new()).await, 0);
        assert_eq!((kept().len(), stale_ids(&app).len()), (0, 1));
        app.store.exec_for_test("DROP TRIGGER no_stale_i; DROP TRIGGER no_stale_u;").unwrap();
        assert_eq!(refresh_stale(&app, &HashSet::new()).await, 0);
        assert_eq!(kept().iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [b.id.clone()]);
        assert!(app.bots.stale_unsaved.lock().unwrap().is_none());
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(refresh_stale(&app, &["orbit-api".to_string()].into_iter().collect()).await, 1);
        assert_eq!((settings()["budget_day_usd"].as_f64(), kept().len()), (Some(2.0), 0));
        // the flag of a look: down when the look panics
        app.bots.refreshing.store(true, Ordering::SeqCst);
        let looking = Looking(app.clone());
        let h = tokio::spawn(async move { let _l = looking; panic!("a look that breaks") });
        assert!(h.await.is_err());
        assert!(!app.bots.refreshing.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_memory_routes_go_through_the_core_to_agentd() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "soul": "The personality." })).await);
        let id = b.id.clone();
        type Qm = axum::extract::Query<HashMap<String, String>>;
        let q = |pairs: &[(&str, &str)]| -> Qm { axum::extract::Query(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()) };
        let last = || core.bot_calls.lock().unwrap().last().cloned().unwrap();
        // the context, as agentd gives it
        let c = ok(context(State(app.clone()), Path(id.clone()), Query(HashMap::new())).await).0;
        assert_eq!(c["sources"][0]["text"], "The personality.");
        assert_eq!((last().0.as_str(), last().1), ("GET", format!("{id}/context")));
        // the owner's edit of a text: within its limit, without control characters, as the owner
        let put = |name: &str, v: Value| text_put(State(app.clone()), Path((id.clone(), name.to_string())), Json(v));
        let _ = ok(put("owner", json!({ "text": "first names\0\n" })).await);
        assert_eq!((last().1, serde_json::from_str::<Value>(&last().3).unwrap()), (format!("{id}/texts/owner"), json!({ "text": "first names\n", "by": "owner" })));
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot/OWNER.md").as_deref(), Some("first names\n"));
        for (name, n, code) in [("soul", TEXT_LIMIT + 1, StatusCode::BAD_REQUEST), ("owner", OWNER_LIMIT + 1, StatusCode::BAD_REQUEST), ("memory", MEMORY_LIMIT + 1, StatusCode::BAD_REQUEST), ("user", 1, StatusCode::NOT_FOUND), ("soul", EDIT_MAX, StatusCode::BAD_REQUEST)] {
            assert_eq!(refused(put(name, json!({ "text": "é".repeat(n) })).await).0, code, "{name}");
        }
        assert_eq!(refused(put("soul", json!({ "text": 5 })).await).0, StatusCode::BAD_REQUEST);
        // the history: what the query may say is checked, the rest of it is not passed on
        let _ = ok(history(State(app.clone()), Path(id.clone()), q(&[("file", "soul"), ("limit", "5"), ("before", "1795000000000"), ("evil", "x")])).await);
        assert_eq!((last().1, last().2.as_deref()), (format!("{id}/history"), Some("file=soul&limit=5&before=1795000000000")));
        let _ = ok(history(State(app.clone()), Path(id.clone()), q(&[])).await);
        assert_eq!(last().2, None);
        for bad_q in [[("file", "diary")], [("limit", "5;rm")], [("before", "-1")]] { assert_eq!(refused(history(State(app.clone()), Path(id.clone()), q(&bad_q)).await).0, StatusCode::BAD_REQUEST, "{bad_q:?}"); }
        let _ = ok(history_one(State(app.clone()), Path((id.clone(), "1795000000123".into()))).await);
        assert_eq!(last().1, format!("{id}/history/1795000000123"));
        assert_eq!(refused(history_one(State(app.clone()), Path((id.clone(), "../x".into()))).await).0, StatusCode::NOT_FOUND);
        let _ = ok(history_restore(State(app.clone()), Path((id.clone(), "1795000000123".into())), None).await);
        assert_eq!((last().0.as_str(), last().1, serde_json::from_str::<Value>(&last().3).unwrap()), ("POST", format!("{id}/history/1795000000123/restore"), json!({ "to": "after" })));
        let _ = ok(history_restore(State(app.clone()), Path((id.clone(), "1795000000123".into())), Some(Json(json!({ "to": "before" })))).await);
        assert_eq!(serde_json::from_str::<Value>(&last().3).unwrap(), json!({ "to": "before" }));
        assert_eq!(refused(history_restore(State(app.clone()), Path((id.clone(), "1".into())), Some(Json(json!({ "to": "sideways" })))).await).0, StatusCode::BAD_REQUEST);
        // the diary
        let _ = ok(diary(State(app.clone()), Path(id.clone()), q(&[])).await);
        assert_eq!((last().1, last().2), (format!("{id}/diary"), None));
        let _ = ok(diary(State(app.clone()), Path(id.clone()), q(&[("day", "2026-11-29")])).await);
        assert_eq!(last().2.as_deref(), Some("day=2026-11-29"));
        for d in ["2026-13-01", "../../etc", "2026-11-29&x=1"] { assert_eq!(refused(diary(State(app.clone()), Path(id.clone()), q(&[("day", d)])).await).0, StatusCode::BAD_REQUEST, "{d}"); }
        // the proposals
        let _ = ok(proposals(State(app.clone()), Path(id.clone())).await);
        assert_eq!(last().1, format!("{id}/proposals"));
        let _ = ok(proposal_add(State(app.clone()), Path(id.clone()), Json(json!({ "kind": "soul", "text": "Joke now and then", "why": "he asked for it" }))).await);
        assert_eq!(serde_json::from_str::<Value>(&last().3).unwrap(), json!({ "kind": "soul", "text": "Joke now and then", "why": "he asked for it", "by": "owner" }));
        assert_eq!(refused(proposal_add(State(app.clone()), Path(id.clone()), Json(json!({ "kind": "memory", "text": "x" }))).await).0, StatusCode::BAD_REQUEST);
        let _ = ok(proposal_decide(State(app.clone()), Path((id.clone(), "p0a1b2c3d".into(), "accept".into()))).await);
        assert_eq!((last().0.as_str(), last().1), ("POST", format!("{id}/proposals/p0a1b2c3d/accept")));
        for (pid, action) in [("p0a1b2c3d", "maybe"), ("../x", "accept"), ("p0A1B2C3D", "reject")] { assert_eq!(refused(proposal_decide(State(app.clone()), Path((id.clone(), pid.into(), action.into()))).await).0, StatusCode::NOT_FOUND); }
        // the settings file gone from the workspace: written again, and the call made once more
        let n = core.bot_calls.lock().unwrap().len();
        core.files.lock().unwrap().remove(&format!("/home/coder/.cloudos/bots/{id}.json"));
        let _ = ok(context(State(app.clone()), Path(id.clone()), Query(HashMap::new())).await);
        assert!(file(&core, &format!("/home/coder/.cloudos/bots/{id}.json")).is_some());
        assert_eq!(core.bot_calls.lock().unwrap().len(), n + 2, "refused once, then answered");
        let n = n + 2;
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(refused(context(State(app.clone()), Path(id.clone()), Query(HashMap::new())).await), (StatusCode::CONFLICT, STOPPED.to_string()));
        assert_eq!(refused(context(State(app.clone()), Path("000000000000".into()), Query(HashMap::new())).await).0, StatusCode::NOT_FOUND);
        assert_eq!(core.bot_calls.lock().unwrap().len(), n + 1, "what is refused here never reaches the core");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_edit_keeps_the_slug_and_rewrites_the_settings() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue" })).await);
        let edit = |v: Value| update(State(app.clone()), Path(b.id.clone()), Json(v));
        let settings = || -> Value { serde_json::from_str(&file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).unwrap()).unwrap() };
        let next = ok(edit(json!({ "name": "Navigator", "mode": "full", "max_workers": 4, "workspace": "orbit-api", "slug": "pilot", "home": "/etc", "id": "x", "chat_session": "y" })).await).0;
        assert_eq!((next.name.as_str(), next.slug.as_str(), next.home.as_str(), next.id.as_str(), next.chat_session.as_deref()), ("Navigator", "pilot", "/home/coder/.agentverse/bots/pilot", b.id.as_str(), None));
        assert_eq!((settings()["name"].as_str(), settings()["mode"].as_str(), settings()["max_workers"].as_u64()), (Some("Navigator"), Some("full"), Some(4)));
        assert_eq!(refused(edit(json!({ "workspace": "ledger" })).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(edit(json!({ "slug": "shturman" })).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(edit(json!({ "mode": "boss" })).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(edit(json!({ "avatar": null })).await), (StatusCode::BAD_REQUEST, NO_AVATAR.to_string()));
        assert_eq!(find(&app, &b.id).ok().unwrap(), next, "a refused edit changes nothing");
        ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await);
        assert_eq!(refused(edit(json!({ "name": "owl" })).await).0, StatusCode::CONFLICT);
        let _ = ok(edit(json!({ "soul": "The new personality." })).await);
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot/SOUL.md").as_deref(), Some("The new personality."));
        // a personality with a NUL in it would refuse every start of the chat: control characters do not get into the file
        let _ = ok(edit(json!({ "soul": "Line\0one\u{7}.\n\tThe second." })).await);
        assert_eq!(file(&core, "/home/coder/.agentverse/bots/pilot/SOUL.md").as_deref(), Some("Lineone.\n\tThe second."));
        // a stopped workspace: the record changes, the settings wait for the next open of the chat; a personality waits for nothing
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(ok(edit(json!({ "budget_day_usd": 3 })).await).0.budget_day_usd, 3.0);
        assert_eq!(settings()["budget_day_usd"].as_f64(), Some(0.0));
        assert_eq!(refused(edit(json!({ "soul": "x" })).await).0, StatusCode::CONFLICT);
        core.stopped.store(false, Ordering::Relaxed);
        assert!(core.told.lock().unwrap().is_empty(), "a bot without a chat has nobody to tell of an edit");
        let sid = ok(chat(State(app.clone()), Path(b.id.clone()), None).await).0["session"]["id"].as_str().unwrap().to_string();
        assert_eq!(settings()["budget_day_usd"].as_f64(), Some(3.0));
        // the chat that runs hears of a new mode, model and effort — and of nothing else
        let _ = ok(edit(json!({ "max_workers": 3, "name": "Helmsman" })).await);
        assert!(core.told.lock().unwrap().is_empty());
        let _ = ok(edit(json!({ "mode": "dispatcher", "model": "claude-haiku-5-5", "effort": "low" })).await);
        assert_eq!(*core.told.lock().unwrap(), vec![(sid.clone(), "mode".to_string(), json!({ "mode": "default" })), (sid.clone(), "model".to_string(), json!({ "model": "claude-haiku-5-5", "agent": "claude" })), (sid.clone(), "effort".to_string(), json!({ "effort": "low", "agent": "claude" }))]);
        core.told.lock().unwrap().clear();
        let _ = ok(edit(json!({ "model": "", "effort": "low" })).await);
        assert_eq!(*core.told.lock().unwrap(), vec![(sid, "model".to_string(), json!({ "model": null, "agent": "claude" }))], "an emptied model goes as null, an unchanged effort does not go");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The chats of a bot that is deleted stay in the workspace, and are nobody's: they are read, on all devices — the main one, those beside it, one he has closed —, and nobody else's is. So is what one of them says to the end of its turn; once the
    /// owner has written there again it is a chat as any. A stopped workspace says of no chat whose it is: those his record names are read at once, the others once it runs again.
    #[tokio::test]
    async fn the_chats_of_a_deleted_bot_are_read() {
        let (app, core, dir) = rig().await;
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "sessions": [], "ptys": [] })]);
        app.hub.derive_by_hand();
        crate::readmarks::serve(&app);
        let bot = async |name: &str, chat: &str, beside: &str| { let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": name, "avatar": "face:pilot:blue" })).await); ok(mutate(&app, |all| { let x = all.iter_mut().find(|x| x.id == b.id).unwrap(); x.chat_session = Some(chat.into()); x.threads.push(serde_json::from_value(json!({ "session": beside })).unwrap()); Ok(()) })); b.id };
        let (pilot, owl) = (bot("Pilot", "main", "beside").await, bot("Owl", "owl", "owl-2").await);
        let says = |n: &dyn Fn(&str) -> i64| {
            let of = |id: &str, bot: Option<&str>| { let mut r = json!({ "id": id, "title": id, "agent": "claude", "status": "idle", "alive": true, "pending": 0, "last_seq": n(id) * 10 + 1, "loud_ends": n(id), "created_at": 1_790_000_000, "updated_at": 1_790_000_100, "answers": { "n": n(id), "seq": n(id) * 10, "at": 1_790_000_100_000i64 } }); if let Some(b) = bot { r["bot"] = json!({ "id": b, "kind": "chat" }); } r };
            let list = json!([of("main", Some(&pilot)), of("beside", Some(&pilot)), of("closed", Some(&pilot)), of("owl", Some(&owl)), of("owl-2", Some(&owl)), of("owl-old", Some(&owl)), of("own", None)]);
            crate::hub::take_in(&app, "orbit-api", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        };
        let new = || -> Vec<String> { crate::readmarks::greeting(&app)["marks"].as_object().unwrap().iter().map(|(k, v)| format!("{} {}", k.rsplit('/').next().unwrap(), v["new"])).collect() };
        says(&|_| 1);
        says(&|_| 3);
        assert_eq!(new(), ["beside 2", "closed 2", "main 2", "owl 2", "owl-2 2", "owl-old 2", "own 2"]);
        let mut frames = app.hub.frames();
        assert_eq!(ok(delete(State(app.clone()), Path(pilot.clone())).await), StatusCode::NO_CONTENT);
        assert_eq!(new(), ["owl 2", "owl-2 2", "owl-old 2", "own 2"]);
        let mut told = serde_json::Map::new();
        while let Ok(f) = frames.try_recv() { if f["kind"] == "read" { told.append(&mut f["marks"].as_object().unwrap().clone()); } }
        assert_eq!(Value::Object(told), json!({ "c:orbit-api/main": null, "c:orbit-api/beside": null, "c:orbit-api/closed": null }), "every device hears of it");
        says(&|id| if id == "closed" { 4 } else { 3 });
        assert_eq!(new(), ["owl 2", "owl-2 2", "owl-old 2", "own 2"], "it was at work as he was deleted");
        crate::readmarks::wrote(&app, "orbit-api", "closed", None);
        says(&|id| if id == "closed" { 5 } else { 3 });
        assert_eq!(new(), ["closed 1", "owl 2", "owl-2 2", "owl-old 2", "own 2"], "he has written there again");
        // the workspace is stopped
        core.stopped.store(true, Ordering::Relaxed);
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "stopped", "sessions": [], "ptys": [] })]);
        assert_eq!(ok(delete(State(app.clone()), Path(owl.clone())).await), StatusCode::NO_CONTENT);
        assert_eq!(new(), ["closed 1", "owl-old 2", "own 2"]);
        core.stopped.store(false, Ordering::Relaxed);
        app.hub.set_projects(vec![json!({ "name": "orbit-api", "status": "running", "sessions": [], "ptys": [] })]);
        says(&|id| if id == "closed" { 5 } else { 3 });
        assert_eq!(clear_gone(&app).await, 1);
        assert_eq!(new(), ["closed 1", "own 2"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn deleting_takes_the_record_and_the_settings_and_leaves_the_home() {
        let (app, core, dir) = rig().await;
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "soul": "The personality." })).await);
        assert_eq!(ok(delete(State(app.clone()), Path(b.id.clone())).await), StatusCode::NO_CONTENT);
        assert!(file(&core, &format!("/home/coder/.cloudos/bots/{}.json", b.id)).is_none());
        // its chat was stopped first, while agentd still had the settings file
        assert_eq!(*core.retired.lock().unwrap(), vec![(b.id.clone(), true)]);
        assert!(file(&core, "/home/coder/.agentverse/bots/pilot/SOUL.md").is_some() && file(&core, "/home/coder/.agentverse/bots/pilot/MEMORY.md").is_some());
        assert!(ok(list(State(app.clone())).await).0["bots"].as_array().unwrap().is_empty());
        assert_eq!(refused(delete(State(app.clone()), Path(b.id.clone())).await).0, StatusCode::NOT_FOUND);
        // agentd refuses to stop the chat: the bot is deleted all the same
        let fox = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Fox", "avatar": "face:fox:amber" })).await);
        core.retire_fails.store(true, Ordering::Relaxed);
        assert_eq!(ok(delete(State(app.clone()), Path(fox.id.clone())).await), StatusCode::NO_CONTENT);
        assert!(find(&app, &fox.id).is_err() && file(&core, &format!("/home/coder/.cloudos/bots/{}.json", fox.id)).is_none());
        assert_eq!(core.retired.lock().unwrap().last().cloned(), Some((fox.id.clone(), true)));
        core.retire_fails.store(false, Ordering::Relaxed);
        // with the workspace stopped the record still goes — and no call is made into it
        let owl = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Owl", "avatar": "face:owl:blue" })).await);
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(ok(delete(State(app.clone()), Path(owl.id.clone())).await), StatusCode::NO_CONTENT);
        assert!(find(&app, &owl.id).is_err());
        assert!(!core.retired.lock().unwrap().iter().any(|(id, _)| id == &owl.id));
        // its settings file is still in the stopped workspace — for agentd the bot would live on; it goes once the workspace runs
        let left = format!("/home/coder/.cloudos/bots/{}.json", owl.id);
        assert!(file(&core, &left).is_some());
        assert_eq!(gone_list(&app), vec![Gone { workspace: "orbit-api".into(), id: owl.id.clone() }]);
        assert_eq!(clear_gone(&app).await, 0, "a stopped workspace is not reached");
        assert!(file(&core, &left).is_some() && gone_list(&app).len() == 1);
        core.stopped.store(false, Ordering::Relaxed);
        assert_eq!(clear_gone(&app).await, 1);
        assert!(file(&core, &left).is_none() && gone_list(&app).is_empty());
        // a project that is gone took the file with it: nothing is kept for it
        gone_change(&app, |all| all.push(Gone { workspace: "nope".into(), id: "0123456789ab".into() }));
        assert_eq!(clear_gone(&app).await, 1);
        assert!(gone_list(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn avatar_pictures_up_and_down() {
        let (app, _core, dir) = rig().await;
        let up = |b: &'static [u8]| avatar_upload(State(app.clone()), axum::body::Bytes::from_static(b));
        let a = ok(up(PNG).await).0["avatar"].as_str().unwrap().to_string();
        let hash = a.strip_prefix("image:").unwrap().to_string();
        assert_eq!(hash, content_hash(PNG));
        assert_eq!(ok(up(PNG).await).0["avatar"].as_str(), Some(a.as_str()), "the same picture, the same name");
        for not in [&b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>"[..], b"<!doctype html><p>x", b""] {
            assert_eq!(refused(avatar_upload(State(app.clone()), axum::body::Bytes::copy_from_slice(not)).await).0, StatusCode::BAD_REQUEST);
        }
        let mut big = PNG.to_vec(); big.resize(AVATAR_MAX + 1, 0);
        assert_eq!(refused(avatar_upload(State(app.clone()), axum::body::Bytes::from(big)).await).0, StatusCode::PAYLOAD_TOO_LARGE);
        // a bot with the picture
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": a })).await);
        assert_eq!(b.avatar, a);
        let r = ok(avatar(State(app.clone()), Path(hash.clone())).await);
        let h = r.headers();
        assert_eq!((h["content-type"].to_str().unwrap(), h["x-content-type-options"].to_str().unwrap(), h["content-security-policy"].to_str().unwrap()), ("image/png", "nosniff", "default-src 'none'"));
        assert!(h["cache-control"].to_str().unwrap().contains("max-age=31536000"));
        assert_eq!(refused(avatar(State(app.clone()), Path("../agents.db".into())).await).0, StatusCode::BAD_REQUEST);
        assert_eq!(refused(avatar(State(app.clone()), Path("c".repeat(64))).await).0, StatusCode::NOT_FOUND);
        // a file under a picture's name that is not a picture is never served
        let planted = "d".repeat(64);
        std::fs::write(pictures(&app).join(&planted), "<html><script>alert(1)</script>").unwrap();
        assert_eq!(refused(avatar(State(app.clone()), Path(planted)).await).0, StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---------- the sleep's schedule (botsleep.rs) against the fake core ----------

    fn at(s: &str) -> chrono::DateTime<chrono::Utc> { chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc) }

    #[test]
    fn when_a_bot_sleeps() {
        use crate::botsleep::{due, next_at, Seen};
        let dubai: chrono_tz::Tz = "Asia/Dubai".parse().unwrap();
        let b = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green" }));
        let quiet = json!({ "chat_busy": false, "budget_left": true, "pending": false, "fill_pct": 10, "lines_waiting": 3 });
        let none = Seen::default();
        // the night: after 03:00 of the owner's day, once a day — 23:30 UTC is 03:30 in Dubai
        assert_eq!(due(&b, &quiet, &none, Some(dubai), at("2026-11-29T22:30:00Z")), None, "02:30 there");
        assert_eq!(due(&b, &quiet, &none, Some(dubai), at("2026-11-29T23:30:00Z")), Some("night"));
        let slept = Seen { night: "2026-11-30".into(), idle_at: 0 };
        assert_eq!(due(&b, &quiet, &slept, Some(dubai), at("2026-11-30T10:00:00Z")), None, "once a day");
        assert_eq!(due(&b, &quiet, &slept, Some(dubai), at("2026-11-30T23:30:00Z")), Some("night"), "the next day of the owner");
        assert_eq!(due(&b, &quiet, &none, None, at("2026-11-29T23:30:00Z")).is_some(), chrono::Local.from_utc_datetime(&at("2026-11-29T23:30:00Z").naive_utc()).hour() >= 3, "no zone set: the server's clock");
        // not while the chat works, the budget is used up, a result waits; not with the sleep or the diary off
        for (k, v) in [("chat_busy", json!(true)), ("budget_left", json!(false)), ("pending", json!(true))] {
            let mut st = quiet.clone(); st[k] = v;
            assert_eq!(due(&b, &st, &none, Some(dubai), at("2026-11-29T23:30:00Z")), None, "{k}");
        }
        for m in [json!({ "sleep": false }), json!({ "diary": false })] {
            let off = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "memory": m }));
            assert_eq!(due(&off, &quiet, &none, Some(dubai), at("2026-11-29T23:30:00Z")), None);
            assert_eq!(next_at(&off, &none, Some(dubai), at("2026-11-29T20:00:00Z")), None);
        }
        // a pause: the memory filled to the threshold, lines waiting, at most once in six hours
        let idle = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "memory": { "sleep_when": "idle", "sleep_idle_pct": 70 } }));
        let full = |fill: u64, waiting: u64| json!({ "chat_busy": false, "budget_left": true, "pending": false, "fill_pct": fill, "lines_waiting": waiting });
        let t = at("2026-11-30T12:00:00Z");
        assert_eq!(due(&idle, &full(69, 3), &none, Some(dubai), t), None);
        assert_eq!(due(&idle, &full(70, 0), &none, Some(dubai), t), None, "nothing to sort");
        assert_eq!(due(&idle, &full(70, 3), &none, Some(dubai), t), Some("idle"));
        assert_eq!(due(&idle, &full(90, 3), &Seen { night: String::new(), idle_at: t.timestamp() - 3600 }, Some(dubai), t), None, "an hour ago");
        assert_eq!(due(&idle, &full(90, 3), &Seen { night: String::new(), idle_at: t.timestamp() - 7 * 3600 }, Some(dubai), t), Some("idle"));
        assert_eq!(next_at(&idle, &none, Some(dubai), t), None);
        // the next night: today at 03:00 there, or tomorrow when today's has been
        assert_eq!(next_at(&b, &none, Some(dubai), at("2026-11-29T20:00:00Z")), Some(at("2026-11-29T23:00:00Z").timestamp_millis()));
        assert_eq!(next_at(&b, &slept, Some(dubai), at("2026-11-30T10:00:00Z")), Some(at("2026-11-30T23:00:00Z").timestamp_millis()));
        assert_eq!(next_at(&b, &none, Some(dubai), at("2026-11-30T10:00:00Z")), Some(at("2026-11-30T10:00:00Z").timestamp_millis()), "due already: now");
        let late = draft(json!({ "workspace": "w", "name": "Pilot", "avatar": "face:owl:green", "memory": { "sleep_hour": 23 } }));
        assert_eq!(next_at(&late, &none, Some(dubai), at("2026-11-30T10:00:00Z")), Some(at("2026-11-30T19:00:00Z").timestamp_millis()));
    }

    #[tokio::test]
    async fn the_schedule_asks_agentd_once_a_night_and_never_starts_a_workspace() {
        let (app, core, dir) = rig().await;
        app.store.put_kv("settings", &json!({ "timezone": "Asia/Dubai" })).unwrap();
        let b = ok(make(&app, json!({ "workspace": "orbit-api", "name": "Pilot", "avatar": "face:pilot:blue", "memory": { "notify_channel": true } })).await);
        let _ = ok(chat(State(app.clone()), Path(b.id.clone()), None).await);
        *core.sleep_status.lock().unwrap() = json!({ "chat_busy": false, "budget_left": true, "pending": false, "fill_pct": 20, "lines_waiting": 4 });
        let sleeps = || core.bot_calls.lock().unwrap().iter().filter(|(m, op, ..)| m == "POST" && op.ends_with("/sleep")).map(|(.., body)| serde_json::from_str::<Value>(body).unwrap()["reason"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        // before the hour: nothing; after it: one night's sleep, and not again that day
        assert!(crate::botsleep::tick(&app, at("2026-11-29T22:00:00Z")).await.is_empty());
        let done = crate::botsleep::tick(&app, at("2026-11-29T23:10:00Z")).await;
        assert_eq!((done.len(), done[0]["why"].as_str(), done[0]["result"].as_str(), done[0]["channels"].as_u64()), (1, Some("night"), Some("applied"), Some(0)), "{done:?}");
        assert!(crate::botsleep::tick(&app, at("2026-11-30T09:00:00Z")).await.is_empty());
        assert_eq!(sleeps(), ["night"]);
        // the panel learns when the next one comes. The route fills the field by the clock of the moment, so the value is
        // checked with a clock of the test's own (asked through the route it held only until the night it names came), and
        // of the route — that it fills the field at all
        let mut by_clock = json!({ "sleep": { "available": true } });
        crate::botsleep::fill_next_at(&app, &b, &mut by_clock, at("2026-11-30T09:00:00Z"));
        assert_eq!(by_clock["sleep"]["next_at"].as_i64(), Some(at("2026-11-30T23:00:00Z").timestamp_millis()));
        let c = ok(context(State(app.clone()), Path(b.id.clone()), Query(HashMap::new())).await).0;
        assert!(c["sleep"]["next_at"].as_i64().is_some(), "{}", c["sleep"]);
        // the chat at work: not now, and the night is not marked as slept
        *core.sleep_status.lock().unwrap() = json!({ "chat_busy": true, "budget_left": true, "pending": false });
        assert!(crate::botsleep::tick(&app, at("2026-11-30T23:30:00Z")).await.is_empty());
        *core.sleep_status.lock().unwrap() = json!({ "chat_busy": false, "budget_left": true, "pending": false });
        assert_eq!(crate::botsleep::tick(&app, at("2026-11-30T23:40:00Z")).await.len(), 1);
        // a stopped workspace is never started for it: agentd is not even asked
        core.stopped.store(true, Ordering::Relaxed);
        let asked = core.bot_calls.lock().unwrap().len();
        assert!(crate::botsleep::tick(&app, at("2026-12-01T23:30:00Z")).await.is_empty());
        assert_eq!(core.bot_calls.lock().unwrap().len(), asked);
        core.stopped.store(false, Ordering::Relaxed);
        // "Sort out now": whatever the schedule says
        let r = ok(crate::botsleep::sleep_now(State(app.clone()), Path(b.id.clone())).await).0;
        assert_eq!(r["result"], "applied");
        assert_eq!(sleeps(), ["night", "night", "owner"]);
        assert_eq!(refused(crate::botsleep::sleep_decide(State(app.clone()), Path((b.id.clone(), "maybe".into()))).await).0, StatusCode::NOT_FOUND);
        let _ = ok(crate::botsleep::sleep_decide(State(app.clone()), Path((b.id.clone(), "accept".into()))).await);
        assert!(core.bot_calls.lock().unwrap().iter().any(|(m, op, ..)| m == "POST" && op.ends_with("/sleep/accept")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The schedule asks a few bots at once, each within its own time: a slow workspace holds up nobody else's night.
    #[tokio::test]
    async fn one_slow_bot_does_not_hold_up_the_others() {
        let (app, core, dir) = rig().await;
        app.store.put_kv("settings", &json!({ "timezone": "Asia/Dubai" })).unwrap();
        let mut ids = Vec::new();
        for n in ["Pilot", "Owl", "Fox", "Bee"] { ids.push(ok(make(&app, json!({ "workspace": "orbit-api", "name": n, "avatar": "face:owl:blue" })).await).id); }
        *core.sleep_status.lock().unwrap() = json!({ "chat_busy": false, "budget_left": true, "pending": false });
        // three take 400 ms each, one never finishes in time
        for id in &ids[..3] { core.sleep_delay.lock().unwrap().insert(id.clone(), 400); }
        core.sleep_delay.lock().unwrap().insert(ids[3].clone(), 5000);
        let t = std::time::Instant::now();
        let done = crate::botsleep::tick_with(&app, at("2026-11-29T23:10:00Z"), Duration::from_millis(1200)).await;
        let took = t.elapsed();
        assert!(took < Duration::from_millis(2000), "side by side, and the slow one cut off: {took:?}");
        assert_eq!(done.iter().filter(|d| d["result"] == "applied").count(), 3, "{done:?}");
        assert_eq!(done.iter().filter(|d| d["timeout"] == true).count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot's line goes to the channels bound to its own chat — not to its workspace's, not to "all workspaces".
    #[test]
    fn the_sleeps_line_goes_to_the_bots_chat_only() {
        let bind = |id: &str, scope: &str, project: &str, session: &str| -> crate::channels::Binding { serde_json::from_value(json!({ "id": id, "channel": "c", "scope": scope, "project": project, "session": session })).unwrap() };
        let all = [bind("a", "session", "orbit-api", "chat-1"), bind("b", "session", "orbit-api", "chat-2"), bind("c", "workspace", "orbit-api", ""), bind("d", "all", "", ""), bind("e", "session", "ledger", "chat-1")];
        assert_eq!(crate::channels::bot_bindings(&all, "orbit-api", "chat-1").iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["a"]);
    }

    /// The files of a bot's home go to the core with the install key, like every other request to it.
    #[tokio::test]
    async fn a_bots_files_go_to_the_core_with_the_key() {
        let (app, log, dir) = crate::ids::tests::app_over_keyed(crate::ids::tests::any_core()).await;
        assert!(ok(fs_read(&app, "orbit-api", "/home/coder/SOUL.md").await).is_some());
        ok(fs_write(&app, "orbit-api", "/home/coder/SOUL.md", b"x".to_vec()).await);
        ok(fs_mkdir(&app, "orbit-api", "/home/coder/.cloudos/bots").await);
        ok(fs_remove(&app, "orbit-api", "/home/coder/old.json").await);
        assert_eq!(log.paths(), ["GET /api/projects/orbit-api/fs/file", "PUT /api/projects/orbit-api/fs/file", "POST /api/projects/orbit-api/fs/mkdir", "DELETE /api/projects/orbit-api/fs"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        let _ = std::fs::remove_dir_all(dir);
    }
}
