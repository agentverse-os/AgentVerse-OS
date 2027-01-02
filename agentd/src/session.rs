//! Agent sessions. The Claude provider is the native stream-json of the installed `claude`: the process lives in
//! agentd, user messages are written to stdin, events are read from stdout line by line, tool permissions arrive as
//! `control_request` (`can_use_tool`) and wait for an answer from any device. The session journal is append-only JSONL
//! on the home volume (`~/.cloudos/agentd/sessions/<id>/events.jsonl` + `meta.json`), served to clients in pages and as
//! a live stream; it is read from the disk by an index and is not held in memory (journal.rs). Every `result` yields a
//! usage record (tokens, cost, model) — cloudd keeps the expense ledger from it.
use crate::enginemove::{Engines, Owed, Past};
use crate::enginerecord::Brought;
use crate::journal::{Journal, Kind, Lines, Replay};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{broadcast, oneshot, watch};

const EVENTS_CAPACITY: usize = 1024;
/// What Claude Code keeps free of its window before it compacts a conversation by itself, when it has not said its own
/// number: 20,000 tokens for an answer and 13,000 of reserve (`Session::compact_at`).
const COMPACT_RESERVE: u64 = 33_000;
/// How long the adapter waits for the engine's own count of the context at the end of a bot's turn (`ask_ctx_take`).
const CTX_ASK: std::time::Duration = std::time::Duration::from_secs(3);
/// An export goes out in pieces of about this size (`Session::export_md_to`, `export_json_to`).
const EXPORT_PIECE: usize = 64 * 1024;
/// The gate's model catalog as Antigravity's start last fetched it, next to the sessions (one per workspace): the model menu
/// of its conversations, the stopped ones too, reads it.
const GATE_MODELS: &str = "gate-models.json";
/// The copy is fetched again at a start once it is older than this.
const GATE_MODELS_FRESH: std::time::Duration = std::time::Duration::from_secs(600);
/// How long a Claude Code start waits for the CLI to take the fast mode saved for the conversation before its first
/// message goes (`Session::claude_fast_at_start`).
const FAST_AT_START: std::time::Duration = std::time::Duration::from_secs(15);

/// Claude Code's fast mode on or off: the CLI's flag setting `fastMode`, the opt-in its headless mode waits for.
fn fast_control(on: bool) -> Value { json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": on } }) }
/// Whether the CLI's answer to `initialize` lists a model that supports fast mode (`supportsFastMode`).
fn claude_fast_models(init: &Value) -> bool {
    init.get("models").and_then(|m| m.as_array()).is_some_and(|a| a.iter().any(|m| m.get("supportsFastMode").and_then(|f| f.as_bool()) == Some(true)))
}
/// The CLI's refusal of a control request (`Session::control` gives the `response` of a success and the whole frame of an
/// error — `{subtype: "error", error}`): its words; None — taken.
fn control_refused(r: &Value) -> Option<String> {
    if r.get("subtype").and_then(|s| s.as_str()) != Some("error") { return None }
    Some(match r.get("error") { Some(Value::String(e)) if !e.trim().is_empty() => e.trim().to_string(), Some(e) if !e.is_null() => e.to_string(), _ => t!("an error without a description").to_string() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Starting,
    Idle,
    Working,
    /// Waiting for a human: a tool permission or a question from the
    /// agent.
    Waiting,
    Exited,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub id: String,
    pub agent: String,
    pub cwd: String,
    pub title: String,
    /// Owner's own name: shown instead of `title`, while the auto-title keeps living on
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Subscription limit hit: `{window, resets_at, at, source, text}`; cleared by a successful turn or a reassignment
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_hit: Option<Value>,
    pub created_at: u64,
    /// Session id at the provider (for Claude it equals ours on creation; on resume — the one that was resumed).
    pub provider_session_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Account: the session is pinned to it at start; variables and `unset` are applied on top of the login shell, i.e. on
    /// top of the gate's env.sh — so the account's subscription or key beats the project route.
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub unset: Vec<String>,
    /// Conversation picked up from disk (a Claude Code journal / Codex rollout started outside agentd
    /// — import.rs)
    #[serde(default)]
    pub imported: bool,
    /// Provider journal path (for Codex — the rollout found; for Claude — of a conversation brought in from the disk and of a fork;
    /// otherwise it is computed from the config, cwd and id, or found by its name: `Session::transcript_path`)
    #[serde(default)]
    pub transcript: Option<String>,
    /// How many provider journal lines are already reflected in our journal (None — never
    /// reconciled yet)
    #[serde(default)]
    pub synced_lines: Option<u64>,
    /// Conversation usage before pickup (from the provider journal: Claude `cost-state`, Codex tokens) — the base
    /// on top of which agentd turns are counted; not written to the expense ledger
    #[serde(default)]
    pub usage_base: Option<Usage>,
    /// Version of the import.rs parser that built the journal of a picked-up conversation (None — an
    /// old record)
    #[serde(default)]
    pub import_v: Option<u32>,
    /// Claude: own thinking budget (control `set_max_thinking_tokens`, MAX_THINKING_TOKENS at start)
    #[serde(default)]
    pub max_thinking_tokens: Option<u64>,
    /// Codex: service tier of the next turns (`fast` — fast mode, `priority`); `serviceTier` in turn/start. Claude Code:
    /// `fast` — fast mode (control `apply_flag_settings {fastMode}` on a live process and right after `initialize` at start)
    #[serde(default)]
    pub service_tier: Option<String>,
    /// Claude Code: why the CLI left fast mode off after it took our opt-in — the `fast_mode_disabled_reason` of the
    /// turn's frame that said `fast_mode_state: "off"` (`Session::claude_fast_said`). None — no attempt has failed so, or
    /// a new one has been made since (`set_claude_fast`). While it is set, the caps do not offer fast mode and give it as
    /// the reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_off: Option<String>,
    /// Claude: prompt cache TTL `5m` | `1h` (control `apply_flag_settings {promptCacheTtl}`,
    /// CLAUDE_CODE_PROMPT_CACHE_TTL at start); None — whatever the CLI decides (1h for subscribers, 5m
    /// for key/gate)
    #[serde(default)]
    pub cache_ttl: Option<String>,
    /// Model effort: Claude `low…max` (`--effort` at start, `apply_flag_settings` on a live process),
    /// Codex `low…xhigh` (`effort` in `turn/start`)
    #[serde(default)]
    pub effort: Option<String>,
    /// Claude: per-session tool rules — `--allowedTools` / `--disallowedTools` at start (for agents from the "Agents"
    /// section they make the "ask" mode usable for autonomous work)
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub disallowed_tools: Vec<String>,
    /// Claude: continue from this answer uuid at the next start (`--resume-session-at`, message edit); cleared after start
    #[serde(default)]
    pub resume_at: Option<String>,
    /// Context window of the gate model (max_input_tokens from the proxy's `/v1/models`): for non-`claude-*` ids Claude Code
    /// takes it from CLAUDE_CODE_MAX_CONTEXT_TOKENS at start (otherwise treats it as "unknown model" = 200k); for claude-* only
    /// the `[1m]` tag works
    #[serde(default)]
    pub context_window: Option<u64>,
    /// Our own process has been writing the provider journal since the last mark (`synced_lines`): what it wrote is already
    /// in our journal, from its stream. Set at start, cleared at exit. If agentd dies in between (an update, a stopped
    /// workspace, a reboot) the flag stays, and the next reconciliation marks those lines as known instead of importing
    /// them a second time. None — a record from before the flag: the journal itself tells (`Session::ran_to_the_end`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_run: Option<bool>,
    /// How many times the journal was rewritten without duplicates (`Journal::dedupe`); clients drop their cached copy of
    /// the feed when it changes.
    #[serde(default)]
    pub journal_rev: u32,
    /// Bot tag (bots.rs): the bot's own conversation (`chat`, set by the service) or a worker the bot started (`worker`,
    /// set by agentd). It decides how the process starts and how its permission requests are answered, so it lives in
    /// the record and survives restarts and resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<crate::bots::BotTag>,
    /// Who started the conversation when it was not the owner by hand and not a bot: `routine` — a run of an agent of the
    /// "Agents" section (a schedule, an event, a message, "run now"; set by the service). A bot that reads the workspace's
    /// conversations is told so (botconv.rs). `room` — a bot's place in a room (botroom.rs). None — the owner, or a record
    /// from before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The process of a bot's conversation was stopped at rest by the adapter's rule (bots.rs `rest`): the conversation is
    /// not finished — its next message or event starts it again, as it was. Cleared by the next start; left out while
    /// false, so every other record keeps the shape it had.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asleep: bool,
    /// The owner stopped a turn while messages waited in the queue (`Session::interrupt`): they do not go by themselves
    /// after the stopped turn, they wait for the owner's word — "resume" (`queue_resume`), a message written directly (it
    /// goes first, the queue after its turn), or nothing left to wait (`queue_remove` of the last one, `queue_clear`). Never
    /// set for a bot's conversation of any kind: those have their own pause (botpause.rs). Kept in the record, so a restart
    /// of the adapter, which reads the queue from its file again, does not hand it over; left out while false, so every
    /// other record keeps the shape it had.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue_paused: bool,
    /// What the chat keeps of its engines besides the present one (enginemove.rs): the owner's choice of another that waits for the next
    /// message, the engine it has left, a retelling that is owed, the engines' own conversations of before. Left out while there is nothing
    /// of it, so every other record keeps the shape it had; never shown (`public`): it holds an account's environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<Box<crate::enginemove::Engines>>,
}

/// The engines' own conversations this record stands for: the present one's, the one it may go back to, those before (enginemove.rs `Engines`).
/// Their records on the disk are this chat's. (Claude Code's goes under the chat's own id until the CLI has named another.)
pub(crate) fn own_ids(m: &Meta) -> Vec<Past> {
    let named = |agent: &str, id: &Option<String>| id.clone().or_else(|| (agent == "claude").then(|| m.id.clone())).map(|id| Past { agent: agent.to_string(), id });
    let mut ids: Vec<Past> = named(&m.agent, &m.provider_session_id).into_iter().collect();
    if let Some(e) = &m.engine {
        ids.extend(e.left.as_ref().and_then(|l| named(&l.agent, &l.provider_session_id)));
        ids.extend(e.past.iter().cloned());
    }
    ids
}

/// The `origin` a new conversation may be given: a known word, nothing else is kept.
pub fn origin_of(asked: Option<&str>) -> Option<String> { asked.map(str::trim).filter(|o| matches!(*o, "routine" | crate::botroom::ORIGIN)).map(str::to_string) }

/// Another conversation of Claude Code for the chat of this record, under an id of its own: the one it had stays the chat's (`Engines::past`). `owed` —
/// what the new one is to be told; None — what the record says already. How often a retelling has failed there counts on (`Engines::tried`); that the
/// former one had the text does not.
fn other_conversation(m: &mut Meta, owed: Option<Owed>) {
    let was = m.provider_session_id.replace(uuid::Uuid::new_v4().to_string()).unwrap_or_else(|| m.id.clone());
    (m.transcript, m.synced_lines) = (None, Some(0));
    let mut e = m.engine.take().map(|b| *b).unwrap_or_default();
    e.former(&m.agent, &was);
    if owed.is_some() { e.owed = owed; }
    if let Some(t) = &mut e.tried { t.kept = false; }
    m.engine = Some(Box::new(e));
}

impl Meta {
    /// The id Claude Code has the chat's conversation under: the chat's own until the CLI has named one.
    fn claude_id(&self) -> &str { self.provider_session_id.as_deref().unwrap_or(&self.id) }

    /// For clients: account variable values (keys, tokens) are not exposed, only names; the engines beside the present one are not shown at
    /// all (`engine`: the parts for the app are `Info`'s).
    pub fn public(&self) -> Meta {
        let mut m = self.clone();
        m.engine = None;
        m.env = m.env.keys().map(|k| (k.clone(), "•••".to_string())).collect();
        m
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_create: u64,
    pub cost_usd: f64,
    pub turns: u64,
    /// A bot's conversation only: the estimate, by tokens, of the turns its engine named no price for (bots.rs
    /// `price_turn`). Never a part of `cost_usd`, which stays what the engine named; left out while there is none, so
    /// every other conversation's usage keeps the shape it had.
    #[serde(default, skip_serializing_if = "no_money")]
    pub cost_est_usd: f64,
    /// A bot's conversation only: the tokens of its turns left without a price when they ended, by model (bots.rs
    /// `price_turn`: no row in the table then, or no table read). In no sum here; a price that comes later counts them
    /// (bots.rs `cost_of`), as the day's count does. Restored from the journal with the rest of the totals; never written
    /// out — every conversation's usage keeps its shape.
    #[serde(skip)]
    pub open: std::collections::BTreeMap<String, cloudos_shared::cost::Tokens>,
    /// A bot's conversation only: how many of its turns were left without a price when they ended, by model — with tokens
    /// (a price that comes later counts them) and without (bots.rs `left_unpriced`, `unpriced_of`). Restored from the
    /// journal with the rest; never written out.
    #[serde(skip)]
    pub unpriced: std::collections::BTreeMap<String, (u64, u64)>,
}

fn no_money(v: &f64) -> bool { *v == 0.0 }

impl Usage {
    /// What the conversation has cost: what its engine named and what was estimated where it named nothing.
    pub fn spent_usd(&self) -> f64 { self.cost_usd + self.cost_est_usd }
}

/// Claude families with a native 1M window (Claude Code 2.1.284 catalog: `context:{window:1e6,native_1m:!0}`): fable-5, opus-5,
/// sonnet-5. Claude Code believes in 1M only with a first-party ANTHROPIC_BASE_URL or with the `[1m]` tag in the id; through
/// the gate (`http://llm.gate`) a bare id is cut to 200k (autocompact at 167k) — "context 100%" with a live window. The tag is
/// purely client-side: the same id goes over the wire, the price is the same (verified on a live server), so we normalize the
/// id at start and in the catalog.
pub fn normalize_claude_model(id: &str) -> String {
    let lower = id.trim().to_ascii_lowercase();
    if lower.contains("[1m]") { return id.trim().to_string(); }
    const NATIVE_1M: [&str; 3] = ["claude-fable-5", "claude-opus-5", "claude-sonnet-5"];
    if NATIVE_1M.iter().any(|p| lower.starts_with(p)) { format!("{}[1m]", id.trim()) } else { id.trim().to_string() }
}

/// The fields of a note of the core beside its words, at most so many bytes (`note_of`).
pub const NOTE_DATA_MAX: usize = 2048;

/// The data of a note of the core into a conversation (main.rs `session_note`, `CreateOpts::note`): its words (`message`), and the
/// fields the core gives beside them (`data`, `CreateOpts::note_data`: of a move at a limit — `kind`, `moved`, `account: {from,
/// to}`, `window`, `retried`, `held`, `why`; cloudd failover.rs) — an object of at most `NOTE_DATA_MAX` bytes, none of its fields
/// taking the place of the words; anything else is no fields: the words alone, as before.
pub fn note_of(message: &str, data: Option<&Value>) -> Value {
    let mut v = json!({ "message": message });
    if let Some(Value::Object(m)) = data.filter(|d| serde_json::to_vec(d).is_ok_and(|b| b.len() <= NOTE_DATA_MAX)) {
        for (k, x) in m { if k != "message" { v[k.as_str()] = x.clone(); } }
    }
    v
}

/// Does the CLI's own catalog (`initialize.models`) have a 1M-window variant for the family of model `id` (opus / sonnet /
/// fable): with a subscription Claude Code lists Opus and Sonnet as 200k without a "1M context" variant, through the API
/// (gate, key) — with one.
pub fn claude_1m_listed(models: &[Value], id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    let Some(kw) = ["fable", "opus", "sonnet", "haiku"].iter().find(|k| lower.contains(*k)).copied() else { return false };
    models.iter().any(|m| {
        let f = |k: &str| m.get(k).and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
        let (v, r, d) = (f("value"), f("resolved"), f("description"));
        (v.contains("[1m]") || r.contains("[1m]") || d.contains("1m context")) && (v.contains(kw) || r.contains(kw) || d.contains(kw))
    })
}

/// What a message makes of the turn it begins, or comes into (`Session::claim_locked`): the owner's (`owner`), by a choice of an option the bot offered (`chose`: the
/// owner's turn without his words); an event's whose turn may end quietly (`quiet`: bots.rs `quiet_event`); a run's of a job whose result goes nowhere (`untold`); the
/// end of what the owner waits for, with what stands for the answer to him (`owed`: botasked.rs); what goes on with a turn a limit cut (`goes_on`).
#[derive(Default)]
pub(crate) struct Word { pub owner: bool, pub chose: bool, pub quiet: bool, pub untold: bool, pub owed: Option<String>, pub goes_on: bool, pub heard: crate::voicecall::Heard }

#[derive(Debug, Clone, Serialize)]
pub struct Info {
    #[serde(flatten)]
    pub meta: Meta,
    pub status: Status,
    pub alive: bool,
    pub last_seq: u64,
    pub pending: usize,
    pub usage: Usage,
    pub last_text: Option<String>,
    /// Last activity (seconds): last journal event
    pub updated_at: u64,
    /// Terminal mode: id of the PTY with the agent's native TUI on this conversation (the headless process
    /// is stopped meanwhile)
    #[serde(default)]
    pub tui: Option<String>,
    /// Background tasks after a turn (background Bash, Agent, Workflow…): how many are
    /// running and which
    pub background: usize,
    pub tasks: Vec<Value>,
    /// Queued messages (they go out by themselves after the
    /// current turn); in the list form (`Session::list_info`) — their summaries (`queue_summary`)
    pub queued: Vec<Value>,
    /// The list form only, when the queue is longer than its summaries: how many messages are queued
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_total: Option<usize>,
    /// A bot's conversation whose queued messages wait for more than its own turn: `slot` — as many of the bot's conversations
    /// are in a turn as it may have at once (bots.rs `may_drain`), and this one goes when one of them ends its turn; `budget`
    /// — what it has spent without the owner's word has reached its budget, and the bot's events in its queue wait for the
    /// owner's message (botwaits.rs); the other words of one hold, botlimit.rs `Reason::word` — a worker's `day_budget`: its
    /// continuation after the limit waits for the midnight (`wait_until`). Left out otherwise, so every other conversation
    /// keeps the shape it had
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<&'static str>,
    /// A bot's conversation with a wait set (botwaits.rs): when it is woken next (ms) — the wait's time, or the end of the
    /// day the day budget holds its wake to. A bot's worker whose continuation after the limit the bot's day budget puts off
    /// (`waits_for: "day_budget"`, botlimit.rs): the local midnight it goes on at. Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_until: Option<u64>,
    /// A bot's conversation with turns left without a price when they ended (bots.rs `price_turn`): how many — they are in
    /// neither `usage.cost_usd` nor `usage.cost_est_usd`, for the app to say so beside them. Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpriced_turns: Option<u64>,
    /// With `waits_for: "budget"`: what the conversation spent without the owner's word, its budget and its turns no price
    /// counts (`{spent_usd, budget_usd, unpriced_turns}`, botwaits.rs `budget_of`). Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<Value>,
    /// While the usage limit of its account holds a bot's conversation or worker (botlimit.rs) — with `waits_for: "limit"`, or
    /// another word that holds it as well (`pause`, `settings`): when its limit lets go (ms) — the owner's message waits for
    /// that too. Left out otherwise — at the end of a chain of continuations, which waits for the owner; in the line for a slot
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_until: Option<u64>,
    /// A chat that is no bot's whose queue waits for the usage limit that cut its turn (botlimit.rs `queue_until`): when it goes by itself
    /// (ms). "Resume" sends it at once, another account too. Left out while nothing waits there, without a process, and otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_until: Option<u64>,
    /// A bot's worker whose continuation after the limit was called off (botlimit.rs `cancel`: the bot's `stop_worker`, the
    /// owner's stop, "Stop everything", the owner's narrowing of the workers) and that nothing has started since: `false` — it
    /// does not go on by itself, at `limit_until` either; what the limit cut waits at the head of its queue, and a message to it
    /// starts it again. Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continues: Option<bool>,
    /// A bot's conversation or worker whose new sign-in waits (botaccount.rs): `{account, at, why}` — `why` `turn` (after its
    /// turn), `terminal` (once the owner's terminal closes), `exit` (when its process ends). Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_next: Option<Value>,
    /// Another engine the owner has chosen for the chat, until its next message takes it there (enginemove.rs `shown`): `{agent, model, effort,
    /// tier, account, mode: {from, to}, back, at, waits, tasks, scope}`. Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_next: Option<Value>,
    /// The engine the chat has just left, `{agent, model, account}`, while a return to it costs no retelling. Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_left: Option<Value>,
    /// A conversation by voice goes on with this chat (voicecall.rs): `{device, since}` — `since` (ms) once the talk has begun.
    /// Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_call: Option<Value>,
    /// The answers the owner has heard said aloud in a conversation by voice (voicecall/heard.rs): `{first, n, seq}` — every one from `first` to `n`, by the count of
    /// `answers`, `seq` — the line `n` has ended on. For him they are read: the service moves the mark by it. Left out until there is one, and by an adapter started
    /// anew
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heard: Option<Value>,
    /// The last turn ended quietly: an event began it, and its whole answer was the quiet mark — its `result` says
    /// `quiet: true`; until the next turn begins. Left out otherwise
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// How many turns have ended without ending quietly since agentd started (`Session::loud_ends`), always: the service tells the
    /// owner of an end of a turn when this moves — whatever quiet turn followed it before the hub looked —, and knows by it an
    /// adapter that counts them. From 0 at every start of agentd
    pub loud_ends: u64,
    /// How many answers the chat has had, and the last of them (journal.rs `Answers`), always: what the owner has read of it is counted in them, on all his devices
    /// alike. The ends `loud_ends` counts — but for a turn he stopped himself and one the limit of a bot's account cut, which goes on by itself —, a start that failed,
    /// and a turn a restart of the adapter has cut and nobody goes on with. It lasts: it stands in the journal
    pub answers: crate::journal::Answers,
    /// Why the last of the ends `loud_ends` counts was a failure, in its engine's own words (200 characters at most, empty — not
    /// known): the service's push of that end says it. Set anew by every such end; left out when the turn went well, was stopped by
    /// the owner or cut by a usage limit
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// The last turn was cut and gets no answer: `restart` — by a restart of the adapter. While the chat is at rest with its process, with nothing said in it
    /// since and nothing in its queue to go on with (journal.rs `by_restart`). Left out otherwise
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_by: Option<&'static str>,
}

#[derive(Debug, Deserialize, Default)]
pub struct CreateOpts {
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub cache_ttl: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    /// Resume the provider session with this id (our record with the same id continues the journal if
    /// it exists).
    pub resume: Option<String>,
    pub model: Option<String>,
    /// Model context window (tokens) from the service catalog: Codex gets it as `model_context_window` — its own table
    /// does not know every model (GPT-6 Astra → 272k by default with a real ~1M)
    #[serde(default)]
    pub context_window: Option<u64>,
    pub permission_mode: Option<String>,
    /// Account and its environment (set by cloudd); on resume with a new account they replace the
    /// saved ones.
    pub account: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub unset: Vec<String>,
    /// On resume: replace the saved account and environment with the ones in the request (even empty — "no
    /// account").
    #[serde(default)]
    pub reassign: bool,
    /// On resume after a limit hit: repeat the user's last request — the rejected turn was never executed
    #[serde(default)]
    pub retry_last: bool,
    /// With `reassign`: the core's move at a limit (cloudd failover.rs `reassign_body`), the request repeated or not — not the
    /// owner's by hand: the bot's new sign-in that waits is kept, and a move whose limit the owner's new sign-in took off is
    /// refused (botaccount.rs). A core of before sends none: `retry_last` says it then
    #[serde(default)]
    pub by_limit: bool,
    /// `false` with `resume` and `reassign`: the owner's new sign-in of a bot's conversation, written without a start — at once
    /// at rest, after the turn in one (botaccount.rs); None — a start, as always
    #[serde(default)]
    pub spawn: Option<bool>,
    /// Note into the conversation on reassignment ("account: A → B,
    /// limit …")
    #[serde(default)]
    pub note: Option<String>,
    /// … and its fields beside its words: the core's of a move at a limit (`kind`, `moved`, `account: {from, to}`, `held`…; cloudd
    /// failover.rs `move_data`) — `note_of`
    #[serde(default)]
    pub note_data: Option<Value>,
    /// Claude: session tool rules (`Bash(npm test:*)`, `Read`, …) — the --allowedTools / --disallowedTools flags
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub disallowed_tools: Vec<String>,
    /// Bot tag of a new session (bots.rs); on a resume the record keeps its own
    #[serde(default)]
    pub bot: Option<crate::bots::BotTag>,
    /// Who starts a new session (`Meta::origin`): `routine`, `room` from the service; anything else is not kept
    #[serde(default)]
    pub origin: Option<String>,
}

pub(crate) fn seq_of(ev: &Value) -> Option<u64> { ev.get("seq").and_then(|s| s.as_u64()) }

/// What `Session::recent_messages` read: the events, the bytes of the journal they took, and whether the journal has older
/// lines of messages than those (or longer ones left out unread).
#[derive(Default)]
pub(crate) struct Recent { pub messages: Vec<Value>, pub bytes: u64, pub earlier: bool }

/// What `prompt_now` did with a message: handed it to the engine — the journal's event of it —, or gave it back as it
/// came (its content and fields): for later — the process is starting, or the engine takes no second message before its
/// result —, or because nobody is there to take it — there is no process, it went while the message waited for its stop
/// to end, it is on its way out or its input is closed: nothing of the message reached the engine. The caller queues it
/// then (a message written to the conversation, `prompt_as`: a bot's conversation asleep is started for it), or puts it
/// back where it stood (one of the queue, `drain_now`).
pub(crate) enum Sent { Handed(Value), Later(Value, Value), /// a room's chat takes nothing this moment (botroom.rs `holds_back`)
    Held(Value, Value), Gone(Value, Value) }

/// Whether `prompt_now` handed the message to the engine. Not when it failed — and not when it left the message for
/// later: a message that waits in the queue again has reached nobody.
fn handed_over(sent: &Result<Sent>) -> bool { matches!(sent, Ok(Sent::Handed(_))) }

/// A hand-over the engine may have got after all: its request went out, and no answer came (Codex `turn/start`: none in
/// 120 s, or the process ended first). Carried in the error, so the queue tells it from one that reached nothing
/// (`drain_now`), and `interrupt` a stop that may have gone from a refused one; the text is the error's, as it was.
#[derive(Debug)]
pub(crate) struct Unanswered(pub crate::i18n::Said);
impl std::fmt::Display for Unanswered { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) } }
impl std::error::Error for Unanswered {}
/// The engine's input is gone — closed, or there was none: nothing of what was being written reached the engine (its
/// protocols read whole lines, and a line cut short is no message).
#[derive(Debug)]
pub(crate) struct InputGone(pub String);
impl std::fmt::Display for InputGone { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for InputGone {}
/// An `allow` without an answer to a question of the agent (`Session::answer`): the question still waits. A 400 with these words, not
/// the 500 of a failure (main.rs `session_permission`): they are for whoever pressed "Allow" under it.
#[derive(Debug)]
pub(crate) struct NoAnswer;
impl std::fmt::Display for NoAnswer { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(t!("the agent's question needs an answer — open the chat and choose one")) } }
impl std::error::Error for NoAnswer {}

/// The conversation's queue on the disk: `queue.json` next to its journal — `{v: 1, items, done}`. `items`
/// — the messages that wait, as the queue holds them, the ones on their way to the engine first; after them, marked
/// `handed`, the ones the engine has taken whose turn has not ended: a message leaves the file when that turn is over,
/// not before. `done` — the permanent ids (`qid`) of the last messages of the queue the
/// engine took: an event, an answer, a wake that its sender queues under one of them again is not queued twice. Written
/// whole at every change (`Session::queue_save`); nothing waiting and nothing taken — no file. An adapter of before
/// neither reads nor writes it, and a conversation without it has an empty queue.
const QUEUE_FILE: &str = "queue.json";
/// A mark next to the record while subagents, or a workflow of the engine's own, work for the chat (`Session::note_helpers`): an adapter that goes takes them along
/// without a word, and the one that comes after it says so — what they were to bring does not come. Not in the journal: an end the engine never told of is no line
/// there. An adapter of before knows nothing of it.
const HELPERS_FILE: &str = "helpers";
/// The file is kept within this: a message that would take it over waits in memory alone, and its `queued` event says
/// so (`volatile`) — it does not outlive the adapter.
pub(crate) const QUEUE_FILE_MAX: u64 = 32 * 1024 * 1024;
/// How many permanent ids of taken messages the file keeps.
pub(crate) const QUEUE_DONE_MAX: usize = 200;
/// At a load, a message of the file whose id one of this many last messages of the journal carries has reached the
/// engine already (`Session::queue_restore`).
const QUEUE_SEEN: usize = 50;
/// A live engine that does not take a message this many times — it refuses it, or it cannot be handed over to it — sees
/// it leave the queue, and the feed says so (`drain_now`).
pub(crate) const QUEUE_TRIES: u64 = 3;

/// The id a message of the queue goes to the engine with: the permanent one its sender gave (`qid`: an event, an
/// answer, a wake), or its own random `id` (the owner's message). The journal's `user` event of the message carries it
/// as its `qid` (`drain_now`), and a load knows by it what has gone already.
pub(crate) fn qid_of(item: &Value) -> Option<&str> { item.get("qid").and_then(|q| q.as_str()).or_else(|| item.get("id").and_then(|i| i.as_str())) }
/// A message kept out of the file (`QUEUE_FILE_MAX`).
fn volatile(item: &Value) -> bool { item.get("volatile").and_then(|v| v.as_bool()) == Some(true) }
/// An item of the queue as the feed is told of it once more (`queued … again`): its id and its scalar fields — what a
/// view needs to read the queue again —, not its content: the feed has had that with the first `queued`, and a message
/// with pictures that keeps coming back would put them into the journal every time.
fn bare(item: &Value) -> Value { Value::Object(["id", "ts", "qid", "tries", "volatile"].iter().filter_map(|k| item.get(*k).map(|v| (k.to_string(), v.clone()))).collect()) }
/// A file replaced whole, and on the disk before it takes the old one's place: written next to it, synced, renamed over
/// it — a crash leaves the old file or the new one, never a part.
pub(crate) fn write_synced(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("json.tmp");
    // whatever is in its place — a file a write that did not end left, a link — goes first: the file is made anew, and a
    // link put there is never followed
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}
/// A file replaced whole as `write_synced` replaces one, under a name of its own for each write — `<name>.<random>.tmp`, as
/// botlimit.rs `write_new` and fs.rs `replace_whole` name theirs: two writes at once never share one, and a write that did not
/// end leaves the file as it was, its own part beside it (`Manager::open` clears such parts away).
pub(crate) fn write_apart(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let done = (|| { let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?; f.write_all(bytes)?; f.sync_all()?; drop(f); std::fs::rename(&tmp, path) })();
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done
}
/// Whether `name` is a part a whole write of `file` left (`write_apart`): `<file>.<random>.tmp`.
fn part_of(name: &str, file: &str) -> bool { name.strip_prefix(file).and_then(|r| r.strip_prefix('.')).and_then(|r| r.strip_suffix(".tmp")).is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_hexdigit())) }
/// The processes of the group `pgid` that are alive, each with its parent: read from `/proc/<pid>/stat` ("pid (name)
/// state parent group …" — the name may hold spaces and parentheses, the fields are after its last one). Empty when
/// `/proc` cannot be read.
fn group_of(pgid: i32) -> HashMap<i32, i32> {
    let Ok(rd) = std::fs::read_dir("/proc") else { return HashMap::new() };
    rd.flatten().filter_map(|e| {
        let pid = e.file_name().to_str()?.parse::<i32>().ok()?;
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        let f: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
        let (state, ppid, group) = (f.first()?, f.get(1)?.parse::<i32>().ok()?, f.get(2)?.parse::<i32>().ok()?);
        (group == pgid && *state != "Z" && *state != "X").then_some((pid, ppid))
    }).collect()
}
/// How many processes the group `pgid` — an engine's, its leader the engine (`engine_command`: a group of its own) — has
/// left behind: not its leader, and with a parent out of the group: the shell that started them has gone, and they were
/// handed to another parent.
pub(crate) fn left_behind(pgid: i32) -> usize {
    let group = group_of(pgid);
    group.iter().filter(|(pid, ppid)| **pid != pgid && !group.contains_key(ppid)).count()
}
/// The processes of a group that are alive (tests).
#[cfg(test)]
pub(crate) fn group_size(pgid: i32) -> usize { group_of(pgid).len() }
/// A message a living conversation of the bot is owed: the owner's answer to the bot's question, the wake of a wait — and the
/// owner's message of the host's inbox, which is this conversation's and goes to no other (botinbox.rs `astray`).
fn owed(item: &Value) -> bool { item.get("item_answer").is_some() || crate::botwaits::is_wake(item) || crate::botinbox::is_inbox(item) }

/// The feed's note of a message that left the queue unsent — what and why, in the owner's language —, with its words:
/// what it was stays to be read.
pub(crate) fn dropped_note(item: &Value, message: String) -> Value {
    let text: String = item.get("content").map(|c| match c { Value::String(s) => s.clone(), c => c.as_array().map(|a| a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n")).unwrap_or_default() }).unwrap_or_default().chars().take(4000).collect();
    json!({ "kind": "system", "subtype": "agent_note", "data": { "message": message, "id": item.get("id"), "text": text } })
}
/// A plain file read whole, when it is at most `max` bytes: never through a link, and never waiting on what is no file (a
/// FIFO without a writer would hold the read, and the adapter's start with it). None — there is none; the error — why
/// it was not read (the owner's note says it).
pub(crate) fn read_plain(p: &std::path::Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(said!("a link in place of the file").into()),
        Err(e) => return Err(e.to_string()),
    };
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.file_type().is_file() { return Err(said!("not a regular file").into()) }
    if m.len() > max { return Err(said!("a file of {} MiB", m.len() >> 20).into()) }
    let mut buf = Vec::with_capacity(m.len() as usize);
    f.take(max + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > max { return Err(said!("the file is larger than {} MiB", max >> 20).into()) }
    Ok(Some(buf))
}
/// The message of an item as the feed names it when it says what became of it: the owner's words (the first of them),
/// a worker's event, another bot's message — in the owner's language.
pub(crate) fn queued_what(item: &Value) -> String {
    let text = item.get("content").map(|c| match c { Value::String(s) => s.clone(), c => c.as_array().map(|a| a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(" ")).unwrap_or_default() }).unwrap_or_default();
    let short = crate::bots::one_line(&text, 200);
    if let Some(t) = item.pointer("/bot_event/title").and_then(|t| t.as_str()) { return t!("The event of the worker “{}”", crate::bots::one_line(t, 80)) }
    if crate::botroom::is_turn(item) { return if crate::botroom::owners(item) { t!("Your message from the room") } else { t!("Another bot's message from the room") }.into() }
    if item.get("bot_event").is_some() { return t!("An event for the bot").into() }
    if let Some(n) = item.pointer("/item_answer/n").and_then(|n| n.as_u64()) { return t!("The message with the owner's answer to the question of no. {n}") }
    if let Some(n) = item.pointer("/from_bot/name").and_then(|t| t.as_str()) { return t!("The message of the bot “{}”", crate::bots::one_line(n, 80)) }
    if short.is_empty() { t!("The message").into() } else { t!("The message “{short}”") }
}

/// The marks a message carries besides its content — `bot_event` (a worker's event to its bot), `from_bot` (a bot's
/// message, `{id, name}`) and `item_answer` (the owner's answer to the bot's question, `{n, ask, option?, label?, words?,
/// title?, question?}`: botitems.rs `Owed::mark`) —
/// taken from a journal event, a queue item or an `extra`, as the `extra` of `prompt_as`; Null — none. One place for them:
/// a mark lost on the way through the queue would turn a bot's words into the owner's.
pub(crate) fn marks_of(v: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for k in ["bot_event", "from_bot", "item_answer"] { if let Some(x) = v.get(k).filter(|x| !x.is_null()) { out.insert(k.to_string(), x.clone()); } }
    // … and `untold`: a run of a job whose result goes nowhere — the end of the turn it begins is told to nobody (botinbox.rs)
    if v.get("untold") == Some(&json!(true)) { out.insert("untold".into(), json!(true)); }
    // … and `inbox: "scheduled"`: a message of the host's inbox the owner scheduled (the item's `inbox.kind`, botinbox.rs; a
    // mark taken already says it itself), which the owner's pause holds — botpause.rs. The owner's message of the inbox carries
    // no mark: it is the owner's word, as a prompt is
    if v.pointer("/inbox/kind").or_else(|| v.get("inbox")).and_then(|k| k.as_str()) == Some("scheduled") { out.insert("inbox".into(), json!("scheduled")); }
    if out.is_empty() { Value::Null } else { Value::Object(out) }
}

/// The moment of the word of a queued message (ms) — what the pause of "Stop everything" holds the owner's word by
/// (botpause.rs `passes`): a message of the host's inbox was written when its record was (`inbox.at`: the service says it in
/// the delivery, botinbox.rs), any other when it was queued (`ts`); a message of the inbox delivered by a service of before,
/// when it was queued.
pub(crate) fn word_at(item: &Value) -> Option<u64> { item.pointer("/inbox/at").and_then(|a| a.as_u64()).or_else(|| item.get("ts").and_then(|t| t.as_u64())) }

/// A queued message keeps its whole content — pasted text of any length, base64 images — so carried whole in every entry
/// of `/v1/sessions` and of a hub snapshot frame, one queued screenshot made the list megabytes large: over the core's
/// 8 MiB cap for a list answer and a frame, which it refuses whole, and every conversation of the workspace vanished from
/// the apps until the queue drained. A list carries summaries instead (`queue_summary`); the chat reads the whole queue
/// from the answers for one conversation and from the session's own `queued` events.
pub const QUEUE_SUMMARY_MAX: usize = 50;
pub const QUEUE_TEXT_MAX: usize = 200;

/// The queue as a list carries it: at most `QUEUE_SUMMARY_MAX` messages; of each its scalar members (`id`, `ts`, flags),
/// `from_bot` (`{id, name}`), `item_answer` (the owner's answer to the bot's question: what a view shows of it, botitems.rs
/// `Owed::mark`), `inbox: "scheduled"` (a message of the host's inbox the owner scheduled — the short form of `marks_of`; the
/// item's own `inbox`, with the bot's home, is not the list's) and its `content` — a text cut to its first `QUEUE_TEXT_MAX` characters, anything else (blocks, images)
/// as `[]` — with `"cut": true` when the content was shortened; another array or object member (`bot_event`) is left out,
/// and so is an item that is not an object. Built from references: what is cut is never copied.
pub fn queue_summary(items: &[Value]) -> Vec<Value> {
    items.iter().take(QUEUE_SUMMARY_MAX).filter_map(|item| {
        let mut out = serde_json::Map::new();
        let mut cut = false;
        for (k, v) in item.as_object()? {
            let v = match (k.as_str(), v) {
                ("content", Value::String(t)) => match t.char_indices().nth(QUEUE_TEXT_MAX) {
                    Some((at, _)) => { cut = true; Value::String(t[..at].to_owned()) }
                    None => v.clone(),
                },
                ("content", Value::Array(a)) => { cut |= !a.is_empty(); Value::Array(Vec::new()) }
                ("content", _) => { cut = true; Value::Array(Vec::new()) }
                ("from_bot" | "item_answer", _) => v.clone(),
                ("inbox", _) => match v.get("kind").or(Some(v)).and_then(|k| k.as_str()) { Some("scheduled") => Value::String("scheduled".into()), _ => continue },
                (_, Value::Array(_) | Value::Object(_)) => continue,
                _ => v.clone(),
            };
            out.insert(k.clone(), v);
        }
        if cut { out.insert("cut".into(), Value::Bool(true)); }
        Some(Value::Object(out))
    }).collect()
}

/// The tool calls an event carries results for.
pub(crate) fn result_ids(ev: &Value) -> Vec<&str> {
    ev.get("content").and_then(|c| c.as_array()).map(|a| a.iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result")).filter_map(|b| b.get("tool_use_id").and_then(|i| i.as_str())).collect()).unwrap_or_default()
}

/// What this adapter can do that one before it could not, for a service and an app that ask before they rely on it (main.rs
/// `/health`): the `task` events and the list's tasks say what the CLI says of them, and a result of a call says what it was
/// (`result_meta`) — `TASK_META`; a message of the queue handed into a running turn of Claude Code (`queue_now`,
/// `steer_read`) — `STEER`; the owner's stop holds the queue (`Meta::queue_paused`, "resume", "clear") — `QUEUE_PAUSE`.
pub const TASK_META: u32 = 1;
pub const STEER: u32 = 1;
pub const QUEUE_PAUSE: u32 = 1;
/// … and the count of the answers of a chat that outlives the adapter: 1 — `answers {n, seq, at}` of a record (journal.rs `Answers`), and `answers` on the line of
/// the feed that ends one.
pub const ANSWERS: u32 = 1;
/// How much of a subagent's report the result of its call keeps beside the text for the model (`result_meta`).
const REPORT_KEEP: usize = 16 * 1024;
/// How many ended tasks of a process are remembered (`Session::tasks_ended`).
const TASKS_ENDED_MAX: usize = 256;
/// What `task_started` says of a task besides what the journal always had: where it runs (`is_backgrounded`), whose it is
/// (`owned_by_subagent` — a subagent's own command —, `parent_task_id`), what kind of subagent and how deep
/// (`subagent_type`, `spawn_depth`), and the CLI's own `ambient` and `skip_transcript`. Kept on the task in memory too.
const TASK_STARTED_MORE: [&str; 7] = ["is_backgrounded", "owned_by_subagent", "parent_task_id", "subagent_type", "spawn_depth", "ambient", "skip_transcript"];
/// … and what `task_notification` says of its end: what it cost (`usage {total_tokens, tool_uses, duration_ms}`,
/// `duration_ms`) and whether its summary is the subagent's report (`summary_is_report`).
const TASK_ENDED_MORE: [&str; 3] = ["usage", "duration_ms", "summary_is_report"];
/// A status of a task that ends it.
fn task_over(status: &str) -> bool { matches!(status, "completed" | "failed" | "killed" | "stopped" | "cancelled" | "error") }
/// The fields of a lifecycle frame of a task the journal's `task` event carries besides its own (`TASK_STARTED_MORE`,
/// `TASK_ENDED_MORE`, and `end_time` from `patch.end_time`): only what the frame has — an absent field is left out, not
/// null, so a reader of before sees the event it saw.
fn task_more(v: &Value) -> Vec<(&'static str, Value)> {
    let mut out: Vec<(&'static str, Value)> = TASK_STARTED_MORE.iter().chain(TASK_ENDED_MORE.iter()).filter_map(|k| v.get(*k).filter(|x| !x.is_null()).map(|x| (*k, x.clone()))).collect();
    if let Some(t) = v.pointer("/patch/end_time").filter(|x| !x.is_null()) { out.push(("end_time", t.clone())); }
    out
}
/// Whether a task of the map is work the conversation has left in the background (`Info::tasks`, `Info::background`): not a
/// subagent's own command (it is its subagent's work, and goes with it) and not a command its turn waits for
/// (`is_backgrounded: false` — a foreground Bash that runs for some seconds is a task too). A task the CLI said neither of
/// counts, as every task did before.
pub(crate) fn background_work(t: &Value) -> bool { t.get("owned_by_subagent") != Some(&Value::Bool(true)) && t.get("is_backgrounded") != Some(&Value::Bool(false)) }
/// A subagent the conversation's own agent started (not one a subagent started): the list names it while it works whichever way
/// it was started — left in the background, or one its turn waits for (`is_backgrounded: false`; Claude Code starts an `Agent`
/// call either way, the model says which) —, so the apps show it under its conversation. One the turn waits for is no background
/// of the conversation (`Info::background`): the turn itself is at work.
pub(crate) fn top_agent(t: &Value) -> bool { t.get("owned_by_subagent") != Some(&Value::Bool(true)) && t.get("task_type").and_then(|x| x.as_str()) == Some("local_agent") }

/// What a result of a call was, from the `tool_use_result` the CLI puts beside it (stream-json; `toolUseResult` in its
/// journal): an agent's launch or end — `{agent: {async, agent_id, model, output_file, status, total_tokens,
/// total_duration_ms, total_tool_use_count, report, report_cut}}` (`async` always; the rest only what the frame has: a launch in the background
/// says `isAsync, status: "async_launched", agentId, resolvedModel, outputFile`, a subagent that ran to its end in the call —
/// the shape of other CLI versions — `status, agentId, totalTokens, totalDurationMs, totalToolUseCount`); a command left in
/// the background — `{bg: {task_id, output_file}}`. None — any other result. Nothing else of it is kept: it holds the whole
/// prompt and the subagent's answer, and can be large.
pub(crate) fn result_meta(r: &Value) -> Option<Value> {
    let o = r.as_object()?;
    // a scalar the app can show, never a long one
    let small = |x: &&Value| x.is_number() || x.is_boolean() || x.as_str().is_some_and(|s| s.len() <= 4096);
    if let Some(id) = o.get("agentId").and_then(|x| x.as_str()).filter(|s| s.len() <= 256) {
        let mut a = serde_json::Map::new();
        a.insert("async".into(), Value::Bool(o.get("isAsync").and_then(|x| x.as_bool()).unwrap_or(false)));
        a.insert("agent_id".into(), json!(id));
        for (from, to) in [("resolvedModel", "model"), ("outputFile", "output_file"), ("status", "status"), ("totalTokens", "total_tokens"), ("totalDurationMs", "total_duration_ms"), ("totalToolUseCount", "total_tool_use_count")] {
            if let Some(x) = o.get(from).filter(small) { a.insert(to.into(), x.clone()); }
        }
        // … and the subagent's report itself, when the result carries it apart from the text for the model — which frames it
        // ("[Subagent hand-back] …") or only says where it went ("This agent's report was delivered to you as a message …"):
        // what it handed back by a call of its own (`handbackReport.text`), or the content of a call its turn waited for. A
        // conversation read from the provider journal has no events of the subagent to take the report from; its first
        // `REPORT_KEEP` bytes, cut at a character (`report_cut` says so). A launch in the background has none
        let report = o.get("handbackReport").and_then(|h| h.get("text")).and_then(|t| t.as_str()).map(str::to_string)
            .or_else(|| if o.get("isAsync").and_then(|x| x.as_bool()) == Some(true) { None } else { o.get("content").and_then(|c| c.as_array()).map(|c| c.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n")) })
            .filter(|t| !t.trim().is_empty());
        if let Some(r) = report {
            let mut end = r.len().min(REPORT_KEEP); while !r.is_char_boundary(end) { end -= 1; }
            if end < r.len() { a.insert("report_cut".into(), Value::Bool(true)); }
            a.insert("report".into(), json!(&r[..end]));
        }
        return Some(json!({ "agent": a }))
    }
    if let Some(id) = o.get("backgroundTaskId").and_then(|x| x.as_str()).filter(|s| s.len() <= 256) {
        let mut b = serde_json::Map::new();
        b.insert("task_id".into(), json!(id));
        if let Some(p) = o.get("backgroundOutputPath").filter(small).filter(|p| p.is_string()) { b.insert("output_file".into(), p.clone()); }
        return Some(json!({ "bg": b }))
    }
    None
}

/// A message's content as the journal keeps it: an image without its base64, its size only — otherwise the journal grows by
/// megabytes.
fn stored_content(content: &Value) -> Vec<Value> {
    content.as_array().cloned().unwrap_or_default().into_iter().map(|b| match b.get("type").and_then(|t| t.as_str()) {
        Some("image") => json!({ "type": "image", "media_type": b.pointer("/source/media_type"), "bytes": b.pointer("/source/data").and_then(|d| d.as_str()).map(|d| d.len() * 3 / 4) }),
        _ => b,
    }).collect()
}

/// An owner's own plain message of the queue — no mark of a bot's (`marks_of`: an event, a bot's message, an answer to a
/// question, a job's run), no permanent id of a system's message (`qid`: an event, an answer, a wake, a request repeated
/// after a move), no message of the host's inbox: the only kind that may be handed into a turn that runs (`queue_now`).
fn owners_plain(item: &Value) -> bool { marks_of(item).is_null() && item.get("qid").is_none() && item.get("inbox").is_none() }

/// The lines of a talk a request was said in, as the journal has them (`voice_talk`): `lines` — their `uuid`s, `id` — the name a line told after the request
/// calls it by (`request`), where the engine gives the message no `uuid` of its own (Codex).
#[derive(Default)]
pub(crate) struct Aloud { pub id: Option<String>, pub lines: Value }

/// A message handed into a running turn (`queue_now`): its `user` event carries the uuid it went to the engine under, the one
/// the CLI keeps for it — it is the stream's own, never a line of the provider journal read back (`Known`, `Runs::echo`).
/// So is one asked for aloud (voicecall.rs): the engine gave it to its agent itself, and it is journaled with the engine's uuid.
fn steered(ev: &Value) -> bool { ["steer", "voice"].iter().any(|k| ev.get(*k).and_then(|s| s.as_bool()) == Some(true)) }

/// Why a request about the queue was not done (`Session::queue_now`, `queue_clear`): no such message, or a refusal in
/// the owner's language — the route answers 409 with it, and its words end as the neighbours' do ("— nothing has
/// changed"), which the core passes on as a 409 too.
#[derive(Debug)]
pub(crate) enum QueueRefusal { Missing, No(crate::i18n::Said) }
/// A refusal of `QueueRefusal::No`, in the words that end it.
fn refused(why: impl Into<crate::i18n::Said>) -> QueueRefusal { let why = why.into(); QueueRefusal::No(said!("{why} — nothing was changed")) }

/// What a journal already holds — to tell a second copy of an event from a new one.
///
/// A second copy appears when the provider journal is read for lines our own process had written (agentd went away while the
/// process was running, so nothing marked those lines as known): the stream had already put them into our journal, and the
/// file brings them again. Assistant messages carry the provider's uuid in both; tool results carry no uuid but name their
/// call; the owner's messages are recorded from our own send without a uuid, and their copy from the file has one — it is
/// recognised by the same text sent at the same time. What the file holds of such a run besides copies is told by `Runs`.
#[derive(Default)]
pub(crate) struct Known {
    uuids: std::collections::HashSet<String>,
    results: std::collections::HashSet<String>,
    /// the owner's messages recorded without a uuid: text → the times (ms) not yet matched by a copy
    prompts: HashMap<String, Vec<u64>>,
}

impl Known {
    /// A copy of a message from the file is stamped by the CLI when it takes the message, we stamp ours when we send it.
    const PROMPT_SLACK_MS: u64 = 5 * 60 * 1000;

    #[cfg(test)]
    pub(crate) fn of(events: &[Value]) -> Self { let mut k = Self::default(); for e in events { k.note(e); } k }

    /// Can `note` learn anything from this line of the journal? Told by the index alone, so a journal is noted without
    /// reading the lines that say nothing: the events with a uuid, the ones with tool results, the owner's messages.
    pub(crate) fn tells(e: &crate::journal::Entry) -> bool { e.has_uuid() || e.has_results() || (e.kind == Kind::User && !e.is_sub()) }

    /// Is `ev` a second copy of what is already noted? A matched message of the owner is used up: the same words sent
    /// twice are two messages and take two copies.
    pub(crate) fn has(&mut self, ev: &Value) -> bool {
        // (the engine's word that it has a message handed into its turn names that message's uuid: it is no copy of it)
        if ev.get("kind").and_then(|k| k.as_str()) == Some("steer_read") { return false }
        let uuid = ev.get("uuid").and_then(|u| u.as_str());
        if uuid.map(|u| self.uuids.contains(u)).unwrap_or(false) { return true }
        match ev.get("kind").and_then(|k| k.as_str()) {
            Some("tool_result") => { let ids = result_ids(ev); !ids.is_empty() && ids.iter().all(|i| self.results.contains(*i)) }
            // (a message handed into a running turn has its uuid from us, and is no copy of an earlier message by its words:
            // `steered`)
            Some("user") if uuid.is_some() && !steered(ev) => {
                let (text, ts) = (event_text(ev).trim().to_string(), ev.get("ts").and_then(|t| t.as_u64()).unwrap_or(0));
                let Some(times) = self.prompts.get_mut(&text).filter(|_| !text.is_empty()) else { return false };
                // the copy's uuid is known from here on: the same line read once more is a copy by the uuid alone
                match times.iter().position(|t| t.abs_diff(ts) <= Self::PROMPT_SLACK_MS) { Some(i) => { times.remove(i); if let Some(u) = uuid { self.uuids.insert(u.to_string()); } true } None => false }
            }
            _ => false,
        }
    }

    /// Whether the journal has this message of the owner's as it was read from the engine's record before: its words, stamped to the millisecond
    /// as they are there (a thread of Codex, whose lines carry no uuid).
    fn read(&self, ev: &Value) -> bool {
        let ts = ev.get("ts").and_then(|t| t.as_u64());
        ev.get("kind").and_then(|k| k.as_str()) == Some("user") && ts.is_some_and(|ts| self.prompts.get(event_text(ev).trim()).is_some_and(|v| v.contains(&ts)))
    }

    /// Whether the journal has this very event: by its uuid, or by every call it answers — not by its words and time.
    fn names(&self, ev: &Value) -> bool {
        let ids = result_ids(ev);
        ev.get("uuid").and_then(|u| u.as_str()).is_some_and(|u| self.uuids.contains(u)) || (!ids.is_empty() && ids.iter().all(|i| self.results.contains(*i)))
    }

    pub(crate) fn note(&mut self, ev: &Value) {
        if ev.get("kind").and_then(|k| k.as_str()) == Some("steer_read") { return }
        let uuid = ev.get("uuid").and_then(|u| u.as_str());
        if let Some(u) = uuid { self.uuids.insert(u.to_string()); }
        for id in result_ids(ev) { self.results.insert(id.to_string()); }
        if uuid.is_none() && ev.get("kind").and_then(|k| k.as_str()) == Some("user") && ev.get("parent_tool_use_id").map(|p| p.is_null()).unwrap_or(true) {
            let text = event_text(ev).trim().to_string();
            if !text.is_empty() { self.prompts.entry(text).or_default().push(ev.get("ts").and_then(|t| t.as_u64()).unwrap_or(0)); }
        }
    }
}

/// Events read from the provider journal that our journal (`known`) does not hold yet: lines our own process wrote come
/// back from the file as second copies and are left out.
pub(crate) fn not_yet_known_to(mut known: Known, parsed: Vec<Value>) -> Vec<Value> {
    parsed.into_iter().filter(|e| { let copy = known.has(e); if !copy { known.note(e); } !copy }).collect()
}

#[cfg(test)]
pub(crate) fn not_yet_known(journal: &[Value], parsed: Vec<Value>) -> Vec<Value> { not_yet_known_to(Known::of(journal), parsed) }

/// The owner's side of the provider journal as the parser gives it: a message, or the output card of a slash command
/// (both are made from the CLI's `user` lines).
fn owner_side(ev: &Value) -> bool {
    match ev.get("kind").and_then(|k| k.as_str()) {
        Some("user") => true,
        Some("assistant") => ev.get("local").and_then(|l| l.as_bool()) == Some(true),
        _ => false,
    }
}

/// Events read from the provider journal after agentd went away with our own process running: only what the stream had not
/// delivered yet — the answers and tool results after the last line our journal knows.
///
/// The owner's side of the file is left out whole. Every message of the owner reached the process through us; the rest of
/// that side is the CLI talking to the model — the summary after a compaction, the note about an interruption or a finished
/// background task, a slash command and its output. The stream gave us all of that in its own form (`history_truncated`,
/// `interrupt`, `task`, `model`…), and read from the file it turned into messages "from the owner" in the wrong place.
pub(crate) fn news_of_own_run_to(mut known: Known, parsed: Vec<Value>) -> Vec<Value> {
    let lines: Vec<Value> = parsed.into_iter().filter(|e| !owner_side(e)).collect();
    // the stream is a pipe: once a line is known, everything before it has been delivered too, whatever it looks like
    let after = lines.iter().rposition(|e| known.has(e)).map(|i| i + 1).unwrap_or(0);
    lines.into_iter().skip(after).filter(|e| { let copy = known.has(e); if !copy { known.note(e); } !copy }).collect()
}

#[cfg(test)]
pub(crate) fn news_of_own_run(journal: &[Value], parsed: Vec<Value>) -> Vec<Value> { news_of_own_run_to(Known::of(journal), parsed) }

/// Does only a running process put this event into the journal — never the provider journal read back, never agentd on its
/// own?
fn from_stream(ev: &Value) -> bool {
    match ev.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
        "init" | "result" | "task" | "permission_request" => true,
        "system" => matches!(ev.get("subtype").and_then(|s| s.as_str()).unwrap_or(""), "status" | "compact_boundary" | "permission_denied" | "notification" | "api_retry"),
        // an answer from the stream carries the usage of its API call, one read back from the file does not
        "assistant" => ev.get("usage").is_some(),
        _ => false,
    }
}

/// When our own process was running, as the journal shows it: from each `spawn` to the last thing the stream of that
/// process delivered. Nobody else writes the provider journal meanwhile, so a line stamped inside such a span is the
/// process's own — and the stream had already told us about it.
#[derive(Default)]
pub(crate) struct Runs {
    ended: Vec<(u64, u64)>,
    open: Option<(u64, u64)>,
}

impl Runs {
    pub(crate) fn note(&mut self, ev: &Value) {
        let ts = ev.get("ts").and_then(|t| t.as_u64()).unwrap_or(0);
        match ev.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
            "spawn" => { self.end(); self.open = Some((ts, ts)); }
            "exit" => self.end(),
            "system" if ev.get("subtype").and_then(|s| s.as_str()) == Some("agentd_restart") => self.end(),
            _ => if let Some(run) = self.open.as_mut() { if from_stream(ev) { run.1 = run.1.max(ts); } },
        }
    }

    fn end(&mut self) { if let Some(run) = self.open.take() { self.ended.push(run); } }

    fn ended_over(&self, ts: u64) -> bool { self.ended.iter().any(|(from, to)| *from <= ts && ts <= *to) }

    /// Is `ev` a line of our own process read back from the provider journal in another form than the stream gave it (see
    /// `news_of_own_run`)? A message with a uuid never comes from the stream — but one handed into a running turn, which
    /// carries the uuid it went under (`steered`) —, so its time alone tells; a command card may come from either, and
    /// counts only when the run it belongs to is over — a card of the stream sits inside its run.
    pub(crate) fn echo(&self, ev: &Value) -> bool {
        if ev.get("uuid").and_then(|u| u.as_str()).is_none() || steered(ev) { return false }
        let ts = ev.get("ts").and_then(|t| t.as_u64()).unwrap_or(0);
        match ev.get("kind").and_then(|k| k.as_str()) {
            Some("user") => ev.get("parent_tool_use_id").map(|p| p.is_null()).unwrap_or(true) && (self.ended_over(ts) || self.open.map(|(from, to)| from <= ts && ts <= to).unwrap_or(false)),
            Some("assistant") => owner_side(ev) && ev.get("usage").is_none() && self.ended_over(ts),
            _ => false,
        }
    }
}

/// When a process of ours had the engine's record of the chat open, as the journal shows it: from each `spawn` to what ended it. Nobody else writes
/// there meanwhile, so a line stamped inside is that process's own, whatever it looks like: its stream had told us of it, or it is the engine's word
/// for itself. (`Runs` goes by the stream alone, and judges Claude Code's lines in the feed itself.)
#[derive(Default)]
struct Held { runs: Vec<(u64, u64)>, open: bool }

impl Held {
    fn note(&mut self, ev: &Value) {
        let ts = ev.get("ts").and_then(|t| t.as_u64()).unwrap_or(0);
        let kind = ev.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let over = kind == "exit" || ev.get("subtype").and_then(|s| s.as_str()) == Some("agentd_restart");
        // (a run whose end nobody saw lasts as long as its talk: what else is written into the feed of a chat says nothing of when it ran)
        if let Some(run) = self.runs.last_mut().filter(|_| self.open && (over || matches!(kind, "spawn" | "init" | "user" | "result"))) { *run = (run.0.min(ts), run.1.max(ts)); }
        if over { self.open = false; }
        if kind == "spawn" { self.runs.push((ts, ts)); self.open = true; }
    }

    /// `after` — how long after the last thing told of a run whose end nobody saw a line of it may be stamped, ms.
    fn has(&self, ev: &Value, after: u64) -> bool {
        let Some(ts) = ev.get("ts").and_then(|t| t.as_u64()) else { return false };
        let last = self.open.then(|| self.runs.len().saturating_sub(1));
        self.runs.iter().enumerate().any(|(i, (from, to))| *from <= ts && ts <= *to + if last == Some(i) { after } else { 0 })
    }
}

/// What kind of line of the CLI an echo (`Runs::echo`) is — by the wrapper the CLI gives it, for the `--journal-check` report.
fn echo_class(ev: &Value) -> &'static str {
    if ev.get("kind").and_then(|k| k.as_str()) == Some("assistant") { return "command output" }
    let text = event_text(ev);
    let t = text.trim_start();
    if t.starts_with("This session is being continued") { "compaction summary" }
    else if t.starts_with("<task-notification>") { "notice of a background task" }
    else if t.starts_with("[Request interrupted") { "mark of an interrupt" }
    else if t.starts_with('/') { "command" }
    else { "other" }
}

/// `--journal-check`: what a start would drop from the Claude journals under `dir`, and how sure that is — for every dropped
/// tool result, whether the result kept for the same call says the same; for every dropped message, how far in time it is
/// from the one kept; for the process's own lines read back in another form, what they are. Reads only.
pub fn journal_check(dir: &std::path::Path) -> Result<()> {
    let (mut sessions, mut copies_total, mut echoes_total) = (0, 0, 0);
    for entry in std::fs::read_dir(dir).with_context(|| said!("directory {}", dir.display()))? {
        let d = entry?.path();
        let Ok(meta) = std::fs::read_to_string(d.join("meta.json")).map_err(anyhow::Error::from).and_then(|t| serde_json::from_str::<Value>(&t).map_err(Into::into)) else { continue };
        let Ok(text) = std::fs::read_to_string(d.join("events.jsonl")) else { continue };
        let events: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let agent = meta.get("agent").and_then(|a| a.as_str()).unwrap_or("?");
        let id: String = meta.get("id").and_then(|i| i.as_str()).unwrap_or("?").chars().take(8).collect();
        // (of a chat that has changed its engine, what is Claude Code's: `Session::load`)
        let moved = meta.pointer("/engine/left").is_some() || meta.pointer("/engine/past").and_then(|p| p.as_array()).is_some_and(|p| p.iter().any(|p| p["agent"] != agent));
        if agent != "claude" && !moved { continue }
        let drop = { let mut scan = SurplusScan::default(); for ev in &events { scan.note(ev); } scan.finish(if moved { "" } else { agent }) };
        if drop.is_empty() { continue }
        sessions += 1; copies_total += drop.copies.len(); echoes_total += drop.echoes.len();
        // the first result recorded for each call and the first message recorded for each text: what the copies are compared with
        let mut first_result: HashMap<&str, String> = HashMap::new();
        let mut kept_prompts: HashMap<String, Vec<u64>> = HashMap::new();
        let (mut results, mut same, mut users, mut max_gap, mut other, mut other_same) = (0usize, 0usize, 0usize, 0u64, 0usize, 0usize);
        // the first event recorded under each uuid: kind and content, for the copies told by the uuid alone
        let mut first_uuid: HashMap<&str, String> = HashMap::new();
        let mut other_kinds: HashMap<String, usize> = HashMap::new();
        let mut echoes: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();
        for e in &events {
            let seq = seq_of(e).unwrap_or(0);
            if drop.echoes.contains(&seq) { let c = echoes.entry(echo_class(e)).or_default(); c.0 += 1; c.1 += event_text(e).chars().count(); continue }
            let dropped = drop.copies.contains(&seq);
            let face = || format!("{}|{}", e.get("kind").and_then(|k| k.as_str()).unwrap_or(""), e.get("content").map(|c| c.to_string()).unwrap_or_default());
            if let Some(u) = e.get("uuid").and_then(|u| u.as_str()) {
                if !dropped { first_uuid.entry(u).or_insert_with(face); }
                else if e.get("kind").and_then(|k| k.as_str()) != Some("user") && e.get("kind").and_then(|k| k.as_str()) != Some("tool_result") {
                    if first_uuid.get(u).map(|f| *f == face()).unwrap_or(false) { other_same += 1; }
                    *other_kinds.entry(e.get("kind").and_then(|k| k.as_str()).unwrap_or("?").to_string()).or_default() += 1;
                }
            }
            match e.get("kind").and_then(|k| k.as_str()) {
                Some("tool_result") => {
                    let body = |id: &str| e.get("content").and_then(|c| c.as_array()).and_then(|a| a.iter().find(|b| b.get("tool_use_id").and_then(|i| i.as_str()) == Some(id))).and_then(|b| b.get("content")).map(|c| c.to_string()).unwrap_or_default();
                    if dropped { results += 1; if result_ids(e).iter().all(|i| first_result.get(i).map(|b| *b == body(i)).unwrap_or(false)) { same += 1; } }
                    else { for i in result_ids(e) { first_result.entry(i).or_insert_with(|| body(i)); } }
                }
                Some("user") => {
                    let (t, ts) = (event_text(e).trim().to_string(), e.get("ts").and_then(|t| t.as_u64()).unwrap_or(0));
                    if dropped { users += 1; if let Some(g) = kept_prompts.get(&t).and_then(|v| v.iter().map(|k| k.abs_diff(ts)).min()) { max_gap = max_gap.max(g); } }
                    else { kept_prompts.entry(t).or_default().push(ts); }
                }
                _ => { if dropped { other += 1; } }
            }
        }
        let echo_list = echoes.iter().map(|(k, (n, chars))| format!("{k} {n} ({chars} characters)")).collect::<Vec<_>>().join(", ");
        println!("{id} claude: events: {}; second copies: {} — tool results: {results} (the same word for word as the ones kept: {same}), messages of the owner: {users} (the farthest from the one kept: {} s), others by uuid: {other} {other_kinds:?} (the same word for word: {other_same}); lines of our own process in another form: {}{}{}; the last event {}",
            events.len(), drop.copies.len(), max_gap / 1000, drop.echoes.len(), if echo_list.is_empty() { "" } else { " — " }, echo_list,
            if events.last().and_then(seq_of).map(|s| drop.has(s)).unwrap_or(false) { "is replaced by an empty one (the numbering stays)" } else { "stays" });
    }
    println!("chats with extra events: {sessions}, second copies: {copies_total}, lines of our own process in another form: {echoes_total}");
    Ok(())
}

/// What a journal holds that it should not, by seq: second copies of earlier events (`Known`) and lines of our own process
/// read back from the provider journal in another form (`Runs::echo`).
#[derive(Default)]
pub(crate) struct Surplus {
    pub copies: std::collections::HashSet<u64>,
    pub echoes: std::collections::HashSet<u64>,
}

impl Surplus {
    pub(crate) fn has(&self, seq: u64) -> bool { self.copies.contains(&seq) || self.echoes.contains(&seq) }
    pub(crate) fn len(&self) -> usize { self.copies.len() + self.echoes.len() }
    pub(crate) fn is_empty(&self) -> bool { self.len() == 0 }
}

/// `surplus`, an event at a time: the journal is read from the disk line by line, and what it holds that it should not is
/// found in the pass that opens it. A journal of several engines is looked at in its parts, each closed by the divider of a
/// change of engine (enginemove.rs), and only of Claude Code's is anything dropped: another engine's events do not carry what
/// a copy is told by — one answers a call twice (Antigravity: the step, and that it was declined), one numbers its calls
/// anew every turn (those on ACP) —, and what is dropped of them is what was said.
#[derive(Default)]
pub(crate) struct SurplusScan {
    known: Known,
    runs: Runs,
    /// found in the part being read: whose it is, its end says (`close`)
    part: Surplus,
    out: Surplus,
    /// the engine the last divider gave the chat to; None — no divider so far
    now: Option<String>,
}

impl SurplusScan {
    pub(crate) fn note(&mut self, ev: &Value) {
        if let Some(from) = crate::enginemove::left_at(ev) {
            self.close(from);
            self.now = Some(ev.pointer("/data/to/agent").and_then(|a| a.as_str()).unwrap_or("").to_string());
            return
        }
        self.runs.note(ev);
        let Some(seq) = seq_of(ev) else { return };
        if self.known.has(ev) { self.part.copies.insert(seq); return }
        if self.runs.echo(ev) { self.part.echoes.insert(seq); return }
        self.known.note(ev);
    }

    /// The part read so far was `agent`'s.
    fn close(&mut self, agent: &str) {
        let part = std::mem::take(&mut self.part);
        if agent == "claude" { self.out.copies.extend(part.copies); self.out.echoes.extend(part.echoes); }
        (self.known, self.runs) = Default::default();
    }

    /// The journal is read to its end: the last part is the engine's the last divider names; without a divider, `agent`'s.
    pub(crate) fn finish(mut self, agent: &str) -> Surplus {
        let now = self.now.take();
        self.close(now.as_deref().unwrap_or(agent));
        self.out
    }
}

/// (of a journal whose record is Claude Code's: the tests)
#[cfg(test)]
pub(crate) fn surplus(events: &[Value]) -> Surplus {
    let mut scan = SurplusScan::default();
    for ev in events { scan.note(ev); }
    scan.finish("claude")
}

/// What a session restores from the `result` events of its journal: the usage totals (on top of what the conversation
/// had spent before it was picked up), the last cumulative cost, the last answer text for the session list.
struct Totals {
    usage: Usage,
    last_total: f64,
    last_text: Option<String>,
}

impl Totals {
    fn new(base: Option<&Usage>) -> Self {
        Self { usage: base.cloned().unwrap_or_default(), last_total: base.map(|b| b.cost_usd).unwrap_or(0.0), last_text: None }
    }

    fn note(&mut self, ev: &Value) {
        if let Some(from) = count_from(ev) { self.last_total = from; }
        if ev.get("kind").and_then(|k| k.as_str()) == Some("result") {
            let delta = cost_delta(&mut self.last_total, ev);
            add_usage(&mut self.usage, ev, delta);
            // (the last words said to the owner: a quiet turn's mark is none of them, nor are a turn's told to nobody — `record_result`)
            if let Some(t) = ev.get("text").and_then(|t| t.as_str()).filter(|_| ev.get("quiet").and_then(|q| q.as_bool()) != Some(true) && ev.get("untold").and_then(|q| q.as_bool()) != Some(true)) {
                self.last_text = Some(t.chars().take(200).collect());
            }
        }
    }
}

/// Pending permission request (`can_use_tool`) — kept until a human answers.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Pending {
    pub request_id: String,
    pub tool_name: String,
    /// What is asked for, as the card of the feed says it: the service shows it in "Inbox", in a push, in a channel. Claude Code gets it back with the answer
    /// and has it whole; of an engine that is told a choice alone it is kept short (`cut`)
    pub input: Value,
    pub seq: u64,
    /// `claude` — a Claude control_request; `codex_command` | `codex_file` | `codex_perms` | `codex_question` — app-server
    /// requests.
    #[serde(default)]
    pub kind: String,
    /// Claude Code rule suggestions (`permission_suggestions`): "remember" writes updatedPermissions from
    /// them, and the rules remembered for another request approve this one by them (`rules_cover`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<Value>,
    /// `input` is not all that is asked for: some of it was left out for its length, or the engine has not told it
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// What the card says besides, in the platform's words and in the agent's: a way out of the sandbox, and why (acp.rs)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// An engine over ACP: what it may be answered with (acp.rs `pick_option`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    #[serde(skip)]
    pub rpc_id: Option<Value>,
    /// The turn of Codex that asked: what it asked goes with it (codex.rs `turn_asks_no_more`)
    #[serde(skip)]
    pub turn: Option<String>,
}

/// Live answer text buffer: chunks accumulate for ~60 ms and go to connected clients as one `delta` message.
#[derive(Default)]
struct LiveBuf { buf: String, last_ms: u64, gen: u64 }

pub struct Session {
    pub meta: Mutex<Meta>,
    dir: PathBuf,
    status: watch::Sender<Status>,
    journal: Mutex<Journal>,
    events: broadcast::Sender<Value>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    pid: Mutex<Option<u32>>,
    pub(crate) pending: Mutex<HashMap<String, Pending>>,
    /// The journal's seq at the last change of Claude Code's mode, whoever made it: what the engine named for a request before it was its
    /// word in the mode of then (`answer`)
    mode_seq: AtomicU64,
    ctrl_seq: AtomicU64,
    ctrl_waiters: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    usage: Mutex<Usage>,
    last_text: Mutex<Option<String>>,
    /// Model of the last answer in the turn (assistant.message.model): in `result` for the expense ledger — model_usage is
    /// cumulative
    last_model: Mutex<Option<String>>,
    /// Workspace-wide usage journal (`../usage.jsonl`): survives session deletion — the core's expense ledger reads it.
    usage_log: PathBuf,
    /// Codex provider state (codex.rs); unused for Claude.
    pub(crate) codex: Mutex<crate::codex::CodexState>,
    /// ACP engine state (acp.rs: pi, Oh My Pi, …); unused for Claude and Codex.
    pub(crate) acp: Mutex<crate::acp::AcpState>,
    /// Antigravity CLI state (agy.rs: headless stream-json); unused for the others.
    pub(crate) agy: Mutex<crate::agy::AgyState>,
    /// Size and mtime of the provider journal at the last reconciliation — to avoid reading an
    /// unchanged file.
    transcript_seen: Mutex<(u64, u64)>,
    /// The id Claude Code was to begin a conversation under and has said is taken: a record of the chat is where the adapter does not see it, and the
    /// next start lets the CLI look for it by itself (`begins_anew`). In memory: an adapter started anew learns it from one more start that does not
    /// come off
    id_taken: Mutex<Option<String>>,
    /// Claude Code has refused the start that runs, and whether the end of its process is followed by another start by itself (`refused`) …
    refusal: Mutex<Option<bool>>,
    /// … which the one that runs is already, or the one that is coming: refused too, it is the last. A message that comes in between waits in the queue
    second: AtomicBool,
    /// … and so does one that comes while the chat is being started on another conversation (`begin_without`)
    renewing: AtomicBool,
    /// The mark (`Meta::synced_lines`) is known to be of the file the chat's record is read from: this adapter has made it there. Not one it found on
    /// the record, nor once that file is another one or another's content (`marked_elsewhere`)
    marked: AtomicBool,
    /// Claude Code background tasks (`task_started` … `task_notification`): background Bash, Agent, Workflow, Monitor
    /// etc. live on after the answer while stdin is open. Every task the process names is here — a subagent's own
    /// commands and a command its turn waits for too (`background_work` picks what the list shows); what each does now
    /// comes with `task_progress`
    tasks: Mutex<HashMap<String, Value>>,
    /// The tasks of the running process whose end is known (`TASKS_ENDED_MAX` last ones): a terminal status is final — a
    /// task stopped after it had ended (`killed` after `completed`) is not brought back, and the feed is not told of it
    tasks_ended: Mutex<std::collections::VecDeque<String>>,
    /// Whether the mark of its helpers is on the disk (`HELPERS_FILE`)
    helpers: AtomicBool,
    /// Messages of the queue handed into the running turn (`queue_now`) whose reading the engine has not said yet: their
    /// uuids, each told once (`steer_read`)
    steers: Mutex<std::collections::HashSet<String>>,
    /// `Meta::queue_paused`, where `drain_now` reads it under the locks of the queue
    queue_hold: AtomicBool,
    /// The queue was looked at and waits for the usage limit (botlimit.rs `queue_until`): the clock moves it when that is over
    pub(crate) queue_limited: AtomicBool,
    /// … and it did when the adapter that went left it (botlimit.rs `was_to_go`): read with the record, for the first who asks for that takes a mark that is over off it
    was_to_go: AtomicBool,
    /// Message queue: a send during a turn lands here, after the answer the next one goes out by
    /// itself
    queue: Mutex<Vec<Value>>,
    /// Messages taken out of the queue for a hand-over that has not ended (`drain_now`): kept in the queue's file until
    /// the engine has them.
    flight: Mutex<Vec<Value>>,
    /// Messages of the queue the engine has taken whose turn has not ended yet (`queue_taken`): kept in the queue's file,
    /// marked `handed`, until a `result` — processed, not only sent. A restart that finds one there with no `result` after
    /// its `user` event knows the turn was cut short (`queue_restore`).
    handed: Mutex<Vec<Value>>,
    /// The messages of the host's inbox whose turn has not ended: at its end their ledger says how it ended (`end_inbox`, botinbox.rs
    /// `ended`). Held here when one leaves the queue for its engine, before the engine has it (`ending_hold`): a turn that ends at once
    /// ends it, and a hand-over that does not happen takes it back. In memory: an adapter that went in the middle of the turn knows it
    /// not, and the ledger says `unknown` (botinbox.rs `look`).
    ending: Mutex<Vec<Value>>,
    /// … the ones of a turn the limit of its account cut (`record_result_with`): it goes on after the pause, and only the end of its
    /// continuation is their end — the request again or the system's word to go on (botlimit.rs `continuation`), which takes them back
    /// into `ending` when it leaves the queue. Not the end of the process meanwhile, nor the turn of the owner's word that goes before
    /// the continuation at the end of a chain. Taken after `ending`, never without it.
    cut_ending: Mutex<Vec<Value>>,
    /// The owner asked the running turn to stop (`interrupt`): its end is `stopped`, whatever its `result` says (Claude Code's says
    /// `success`). Off when the stop was refused, and when the next turn begins.
    pub(crate) stop_asked: AtomicBool,
    /// The permanent ids of the last messages of the queue the engine took (`QUEUE_DONE_MAX`), the oldest first.
    done: Mutex<std::collections::VecDeque<String>>,
    /// One write of the queue's file at a time (`queue_save`), with the size of the file as last written. Taken before
    /// any other lock of the queue: the file, the flight, the queue, the ids taken.
    queue_file: Mutex<u64>,
    /// Last cumulative `total_cost_usd` of the session (Claude Code counts it for the whole conversation, including past
    /// processes and turns before pickup): the turn cost is the difference from the previous one, otherwise the sums
    /// inflate several times over
    last_total_cost: Mutex<f64>,
    /// Live answer text: no journal and no seq, only over the session WebSocket
    live: Mutex<LiveBuf>,
    /// The process is being stopped on purpose (`stop`), so its exit is no failure — a bot is not told of one (bots.rs).
    /// Cleared at every start.
    stopping: AtomicBool,
    /// The process is being stopped by the rule of rest (bots.rs `rest`): its end leaves the conversation asleep
    /// (`Meta::asleep`). Cleared at every start.
    sleeping: AtomicBool,
    /// The process is being stopped because the chat goes to another engine (enginemove.rs `end`): its start cut short is no failure to tell, and an
    /// end that comes late takes the move up. Cleared at every start.
    leaving: AtomicBool,
    /// … and how many tasks went with it: the feed's line of the change says so.
    stopped_tasks: std::sync::atomic::AtomicUsize,
    /// How much of the chat's processes is at work: the reader of the output, which goes on for a moment after the status has said `exited`, and the
    /// handshake of a start (`at_work`). The engine of the record changes only when nothing is (`hands_free`): each of them goes by it, and writes
    /// into it.
    work: watch::Sender<usize>,
    /// Claude Code has begun a turn, and it is not over: its `init` says so at once, also of one it makes by itself — for a task that has ended, for
    /// what was written into the turn before —, which the status shows only from its first whole answer on (enginemove.rs `waits`).
    turn_begun: AtomicBool,
    /// A task of Claude Code has ended with no turn over since: such a turn is about to begin.
    task_over: AtomicBool,
    /// … and one had ended in the turn that was over last, or that one was begun by Claude Code itself: it may begin right after it (`may_go_on`).
    task_in_turn: AtomicBool,
    /// When it was first asked, after that end, whether such a turn is about to begin (`may_go_on`); None — not yet.
    asked_after: Mutex<Option<std::time::Instant>>,
    /// When a turn of the running process, or a task of it, last ended, ms: what its engine goes on with by itself begins right after.
    ended_at: AtomicU64,
    /// When the running process was started (ms): the rule of rest counts its window from it too.
    spawned_at: AtomicU64,
    /// How many times the conversation's turn has ended — its status moved to idle, exited or error: a call of a bot's tool
    /// knows by it that the turn which called is over, however soon the next one began (botrequests.rs `await_outcome`).
    ends: AtomicU64,
    /// How many of the turns ended did not end quietly (`status_step`) — an answer, an error, an end without a `result` (cut short, the
    /// process gone); a process at rest or starting that stops ends no turn. The record carries it (`Info::loud_ends`). In memory, as
    /// `ends`.
    loud_ends: AtomicU64,
    /// The end of a turn that has just been counted is an answer: the line of the feed that tells of it carries the number (`status_line`) …
    answer: AtomicBool,
    /// … and the turn whose `result` has just been written brings none: the owner has stopped it, or it goes on by itself after the limit (`record_result_of`) …
    no_answer: AtomicBool,
    /// … and that the chat's engine does not start has been counted: once, until it is up, however often the clock tries.
    start_told: AtomicBool,
    /// The chat's own agent has said or done something since the last end of a turn: an end without anything of that is no answer. (Claude Code writes an empty turn behind the one that has heard the report of a subagent, one for each; the
    /// owner's message that waited in the queue is on its way by then, and that end is taken for its own.)
    spoke: AtomicBool,
    /// Why the turn whose `result` has just been written failed (`record_result_with`) — until its end is counted (`status_step`) …
    turn_failed: Mutex<Option<String>>,
    /// … and why the last turn counted there did (`Info::failed`). Apart: a turn that ends without a `result` — its process gone, a
    /// write that did not go — would otherwise be told with the reason of a turn before it. In memory, as `loud_ends`.
    failed: Mutex<Option<String>>,
    /// A bot's own chat: the mode (dispatcher or full) its running process was started in — the limits of a dispatcher
    /// are on the command line, so a change of the mode takes a new process (bots.rs `out_of_date`). None — no process,
    /// or not a bot's chat.
    bot_mode: Mutex<Option<crate::bots::Mode>>,
    /// A bot's own chat: what its running process was started with (botmem.rs `launch_record`) — the snapshot of the
    /// conversation's start text is taken from it at the first request and at each compaction. None — no process.
    bot_launch: Mutex<Option<Value>>,
    /// When that process was started (ms).
    bot_started: AtomicU64,
    /// Whether the turn running in a bot's chat was started by the owner's own message (not by a worker's event, not by the
    /// engine itself): only in such a turn may the bot write about the owner (botmem.rs). Set by a message written to a
    /// chat at rest, cleared at the turn's end.
    bot_owner_turn: AtomicBool,
    /// The turn running was begun by an event whose turn may end quietly (bots.rs `quiet_event`): set by the message that
    /// begins a turn, taken off by a message of another kind written into it, taken at its `result` (`record_result`).
    quiet_may: AtomicBool,
    /// The last turn ended quietly (`record_result`): the record says it (`Info::quiet`) until the next turn begins.
    quiet_turn: AtomicBool,
    /// The turn running was begun by a run of a job whose result goes nowhere (`untold`): its end is told to nobody — the count of the
    /// turns that did not end quietly does not move (`status_step`), so neither the push "answer ready" nor the line to the channels goes.
    /// A message without the mark written into it — the owner's — takes it off; the turn's end takes it.
    untold_may: AtomicBool,
    /// What the turn running in a bot's chat owes the owner: he waits for the result of the event that began it (botasked.rs)
    pub(crate) asked: Mutex<crate::botasked::Asked>,
    /// The owner's turn was started by a choice among the options the bot offered (an answer to its question, botitems.rs):
    /// the turn is the owner's, its words are the bot's — the option's label is no word of the owner (`bot_owner_words`).
    bot_chose: AtomicBool,
    /// The owner's answers to the bot's questions the load gave up (`queue_restore`: agentd went in the middle of their
    /// turns `QUEUE_TRIES` times), with why: the adapter's start gives their questions back (botitems.rs `owed_at_start`) —
    /// the bot's settings and home are known only once the manager has its user's home.
    lost: Mutex<Vec<(Value, String)>>,
    /// The context as the session last saw it: the size of the last answer's request (input and cache), and the engine's
    /// own count when the app last asked it (`get_context_usage`), each with when — the bot's panel reads them, nothing
    /// asks the process for it
    ctx_seen: Mutex<Option<(u64, u64)>>,
    ctx_engine: Mutex<Option<(u64, Value)>>,
    /// The bot whose message (`from_bot`) the turn in progress answers: set when such a message is handed to the engine —
    /// taken from the queue or written directly —, cleared at the turn's `result`, when the process ends and when the
    /// write fails. A bot writes no second message into a conversation until then (botconv.rs `outstanding`): read from
    /// here, not from the journal, because a message on its way to the engine is in neither the queue nor the journal,
    /// and an engine may write its `user` event late. Not kept over a restart of agentd — nor is the turn it is about.
    answering: Mutex<Option<String>>,
    /// A bot's own chat: the turn in progress was started by the system's event "the context is nearly full" (bots.rs
    /// `deliver_flush`) — when it was handed to the engine and the fill it named. Taken at the turn's `result`, which then
    /// counts what the bot wrote; cleared when the process ends.
    bot_flush: Mutex<Option<(u64, u64)>>,
    /// A bot's own chat whose bot is being deleted (bots.rs `retire`): no event starts it again. The service stops the chat
    /// and only then takes the settings file away — a worker that ends its turn in between would bring the chat back with
    /// its event, a process and a turn of a bot that is no more. The owner's own message to the chat lifts it.
    bot_retired: AtomicBool,
    /// A bot's chat on another engine (bots.rs `launch_engine`): how the start text of its running process reaches the
    /// engine, and the text — Codex gives it to a new thread, pi and agy send it with the first message of a new
    /// conversation. None — no process, Claude Code, or not a bot's chat.
    bot_rules: Mutex<Option<(&'static str, String)>>,
    /// A bot's chat on another engine: the channel secret in the environment of its running process — masked in every
    /// event of the session (`emit`, bots.rs `scrub`). None — no such process.
    bot_secret: Mutex<Option<String>>,
    /// The user's home the bot hooks of this session read the bot's settings and home under (`user_home`); None — the
    /// process's own `HOME`. Set by its manager (`Manager::set_user_home`).
    user_home: Mutex<Option<PathBuf>>,
    /// A bot's conversation that stands in the line for one of its bot's slots (bots.rs `may_drain`): what is in its queue
    /// goes when another conversation of the bot ends its turn. Kept by the gate, under its lock; read for `Info`.
    bot_waits: AtomicBool,
    /// One start of the conversation's process at a time (`raise`, `Manager::create` with `resume`, the restarts of
    /// `prompt_now`, `edit`): a start asked for while another one runs — a worker's event, the clock, the owner's
    /// message, the app's "resume" — waits for it, and then finds the process running.
    raising: tokio::sync::Mutex<()>,
    /// Which process of the conversation runs: counted up at every start (`mark_started`), so that what an ended process
    /// left behind is not taken for the next one's (`prompt_now`).
    runs: AtomicU64,
    /// The clock's starts of a bot's conversation for what waits in its queue (bots.rs `raise_queued`): not before when
    /// (ms), and the pause after the next try (0 — the first). A turn that ends well clears it.
    raise_after: Mutex<(u64, u64)>,
    /// Messages the running process has taken and not answered yet: counted up when one is handed to its engine — for
    /// Claude Code under the lock of the input, with the write —, down at every `result`; 0 at a start. A message written
    /// into a turn that runs is answered by a turn of its own, and until then the conversation is not at rest, whatever
    /// its status says (bots.rs `rest`).
    owed: Mutex<u64>,
    /// When the engine of the running process last wrote a line — any line, the ones the journal does not keep too (a
    /// piece of an answer as it streams) —, ms; 0 — not since agentd started.
    heard_at: AtomicU64,
    /// A turn of the running process has ended (a `result` since its start).
    turned: AtomicBool,
    /// Fast mode was asked of Claude Code while a turn of its ran (`set_claude_fast`): that turn began in the usual mode,
    /// so its `result` tells nothing of the attempt and is passed by once (`claude_fast_said`); the next turn's `system/init`
    /// lets it go as well.
    fast_mid_turn: AtomicBool,
    /// The last write of the queue's file did not go (`queue_save`): the owner has been told, once, until one goes.
    save_failed: AtomicBool,
    /// One write of the record at a time (`save_meta`): the last one written is never older than one before it.
    meta_write: Mutex<()>,
    /// A bot's worker: where its work stands, as its journal says it (botprogress.rs) — read on by every event once known;
    /// None — not known yet (read from the journal's tail when first asked for), or no worker.
    pub(crate) progress: Mutex<Option<crate::botprogress::Progress>>,
    /// A retelling of the chat on its way to an engine that has nothing of it (retell.rs); an ordinary chat never has one.
    pub(crate) carry: crate::retell::Carry,
    /// The conversation by voice with this chat, and what its process was started for (voicecall.rs).
    pub(crate) call: Mutex<crate::voicecall::Call>,
    /// A stand-in for the engine's process (tests): the command `spawn` runs instead of an engine, and how long its start
    /// takes (ms).
    #[cfg(test)]
    stand_in: Mutex<Option<(String, u64)>>,
    /// How many have begun to wait at the engine's input (tests: `input`).
    #[cfg(test)]
    at_input: std::sync::atomic::AtomicUsize,
}

impl Session {
    fn load(dir: PathBuf, mut meta: Meta) -> Result<Arc<Self>> {
        // the `<synthetic>` model got into records picked up before the filter in
        // import.rs
        if meta.model.as_deref().map(|m| m.starts_with('<')).unwrap_or(false) { meta.model = None; }
        let usage_log = dir.parent().map(|p| p.join("usage.jsonl")).unwrap_or_else(|| dir.join("usage.jsonl"));
        // one pass over the file opens the journal (its index and summary), restores the totals and looks for what earlier
        // reconciliations with the provider journal left behind — second copies (`Known`) and the process's own lines in
        // another form (`Runs`). Claude only: its events carry what these are told by; the other engines' journals are left
        // as they are — and so are their parts of the journal of a chat that has had several (`SurplusScan`). One whose record
        // has had another engine and whose journal has no divider — the adapter went between the two writes —: whose its events
        // are is not known, and nothing is dropped. (Former conversations of its present engine are no other engine's: `edit`)
        let moved = meta.engine.as_ref().is_some_and(|e| e.left.is_some() || e.past.iter().any(|p| p.agent != meta.agent));
        let looked = moved || meta.agent == "claude";
        let (mut scan, mut totals) = (SurplusScan::default(), Totals::new(meta.usage_base.as_ref()));
        let mut journal = Journal::open_with(&dir, &mut |ev| { if looked { scan.note(ev); } totals.note(ev); })?;
        Journal::drop_old_backup(&dir);
        // what was found goes out of the journal, once: the file is rewritten, and the totals are those of what stays
        let mut kept = Totals::new(meta.usage_base.as_ref());
        let cleaned = match journal.drop_surplus(&dir, &scan.finish(if moved { "" } else { &meta.agent }), &mut |ev| kept.note(ev)) {
            Ok(0) => false,
            Ok(n) => { totals = kept; meta.journal_rev += 1; tracing::info!("session {}: extra events removed from the journal: {n} (second copies and service lines of the CLI from the provider's journal)", meta.id.chars().take(8).collect::<String>()); true }
            Err(e) => { tracing::warn!("session {}: the journal was not cleaned of repeats: {e:#}", meta.id.chars().take(8).collect::<String>()); false }
        };
        let (events, _) = broadcast::channel(EVENTS_CAPACITY);
        // (the owner's pause of the queue, as the record kept it: a bot's conversation never has one)
        if meta.bot.is_some() { meta.queue_paused = false; }
        let paused = meta.queue_paused;
        let helpers = dir.join(HELPERS_FILE).exists();
        let me = Arc::new(Self {
            meta: Mutex::new(meta),
            dir,
            status: watch::channel(Status::Exited).0,
            journal: Mutex::new(journal),
            events,
            stdin: tokio::sync::Mutex::new(None),
            child: Mutex::new(None),
            pid: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            mode_seq: AtomicU64::new(0),
            ctrl_seq: AtomicU64::new(1),
            ctrl_waiters: Mutex::new(HashMap::new()),
            usage: Mutex::new(totals.usage),
            last_text: Mutex::new(totals.last_text),
            last_model: Mutex::new(None),
            usage_log,
            codex: Mutex::new(Default::default()),
            acp: Mutex::new(Default::default()),
            agy: Mutex::new(Default::default()),
            transcript_seen: Mutex::new((0, 0)),
            id_taken: Mutex::new(None),
            refusal: Mutex::new(None),
            second: AtomicBool::new(false),
            renewing: AtomicBool::new(false),
            marked: AtomicBool::new(false),
            tasks: Mutex::new(HashMap::new()),
            helpers: AtomicBool::new(helpers),
            tasks_ended: Mutex::new(std::collections::VecDeque::new()),
            steers: Mutex::new(std::collections::HashSet::new()),
            queue_hold: AtomicBool::new(paused),
            queue_limited: AtomicBool::new(false),
            was_to_go: AtomicBool::new(false),
            last_total_cost: Mutex::new(totals.last_total),
            live: Mutex::new(LiveBuf::default()),
            queue: Mutex::new(Vec::new()),
            flight: Mutex::new(Vec::new()),
            handed: Mutex::new(Vec::new()),
            ending: Mutex::new(Vec::new()),
            cut_ending: Mutex::new(Vec::new()),
            stop_asked: AtomicBool::new(false),
            done: Mutex::new(std::collections::VecDeque::new()),
            queue_file: Mutex::new(0),
            stopping: AtomicBool::new(false),
            sleeping: AtomicBool::new(false),
            leaving: AtomicBool::new(false),
            stopped_tasks: Default::default(),
            work: watch::channel(0).0,
            turn_begun: AtomicBool::new(false),
            task_over: AtomicBool::new(false),
            task_in_turn: AtomicBool::new(false),
            asked_after: Mutex::new(None),
            ended_at: AtomicU64::new(0),
            spawned_at: AtomicU64::new(0),
            ends: AtomicU64::new(0),
            loud_ends: AtomicU64::new(0),
            answer: AtomicBool::new(false),
            no_answer: AtomicBool::new(false),
            start_told: AtomicBool::new(false),
            spoke: AtomicBool::new(false),
            turn_failed: Mutex::new(None),
            failed: Mutex::new(None),
            bot_mode: Mutex::new(None),
            bot_launch: Mutex::new(None),
            bot_started: AtomicU64::new(0),
            bot_owner_turn: AtomicBool::new(false),
            quiet_may: AtomicBool::new(false),
            untold_may: AtomicBool::new(false),
            asked: Default::default(),
            quiet_turn: AtomicBool::new(false),
            bot_chose: AtomicBool::new(false),
            lost: Mutex::new(Vec::new()),
            ctx_seen: Mutex::new(None),
            ctx_engine: Mutex::new(None),
            answering: Mutex::new(None),
            bot_flush: Mutex::new(None),
            bot_retired: AtomicBool::new(false),
            bot_rules: Mutex::new(None),
            bot_secret: Mutex::new(None),
            user_home: Mutex::new(None),
            bot_waits: AtomicBool::new(false),
            raising: tokio::sync::Mutex::new(()),
            runs: AtomicU64::new(0),
            raise_after: Mutex::new((0, 0)),
            owed: Mutex::new(0),
            heard_at: AtomicU64::new(0),
            turned: AtomicBool::new(false),
            fast_mid_turn: AtomicBool::new(false),
            save_failed: AtomicBool::new(false),
            meta_write: Mutex::new(()),
            progress: Mutex::new(None),
            carry: Default::default(),
            call: Mutex::new(Default::default()),
            #[cfg(test)]
            stand_in: Mutex::new(None),
            #[cfg(test)]
            at_input: std::sync::atomic::AtomicUsize::new(0),
        });
        if cleaned { me.save_meta(); }
        me.queue_restore();
        me.was_to_go.store(crate::botlimit::was_to_go(&me), Ordering::Relaxed);
        // a pause with nothing left to wait (the file could not be read, or held nothing more) is over
        if paused && me.queue_len() == 0 { me.set_queue_paused(false); }
        Ok(me)
    }

    pub fn id(&self) -> String {
        self.meta.lock().unwrap().id.clone()
    }

    /// The first 8 characters of the id, for the adapter's log: cut by characters, as `load` cuts it — a record with a
    /// shorter or odd id is read, and its line in the log must not take the adapter down.
    fn short_id(&self) -> String { self.meta.lock().unwrap().id.chars().take(8).collect() }

    pub(crate) fn dir(&self) -> &PathBuf {
        &self.dir
    }

    // ---- reading the journal (journal.rs): it is on the disk, not in memory ----

    /// Read from the journal. `take` picks the lines under the journal lock; `with` reads them after the lock is released,
    /// so a long read — a search, an export — holds up neither the events that keep arriving nor the session list. What
    /// `with` sees is the journal as it was when `take` looked.
    ///
    /// A read fails when the file does not hold what the index says — somebody else has changed the file. The index is
    /// only a description of the file, so it is built anew and the read is taken once more (`with` is then run twice).
    pub(crate) fn journal_read<T>(&self, take: impl Fn(&Journal) -> Lines, mut with: impl FnMut(&Lines) -> Result<T>) -> Result<T> {
        let lines = take(&self.journal.lock().unwrap());
        let first = match with(&lines) { Ok(v) => return Ok(v), Err(e) => e };
        tracing::warn!("session {}: the journal on the disk does not agree with the index ({first:#}) — the index is built anew", self.id().chars().take(8).collect::<String>());
        let lines = { let mut j = self.journal.lock().unwrap(); j.reload()?; take(&j) };
        with(&lines)
    }

    /// Under the journal's lock (botprogress.rs `known`: what the journal took after a read of its tail is read on with the
    /// lock of the progress taken inside this one — the order `emit` takes them in).
    pub(crate) fn journal_locked<T>(&self, f: impl FnOnce(&mut Journal) -> T) -> T { f(&mut self.journal.lock().unwrap()) }

    /// What a read of the journal gave — or nothing, with a line in the log, when the file could not be read at all.
    pub(crate) fn or_nothing<T: Default>(&self, read: Result<T>) -> T {
        read.unwrap_or_else(|e| { tracing::error!("session {}: the journal cannot be read: {e:#}", self.id().chars().take(8).collect::<String>()); T::default() })
    }

    /// How many events the journal holds, how many bytes they take on the disk, and how many bytes of memory the journal
    /// takes (its index and the lines kept).
    pub(crate) fn journal_size(&self) -> (usize, u64, usize) {
        let j = self.journal.lock().unwrap();
        (j.len(), j.bytes(), j.held())
    }

    // ---- shared primitives for providers ----
    pub(crate) fn next_ctrl_id(&self) -> String {
        self.ctrl_seq.fetch_add(1, Ordering::Relaxed).to_string()
    }

    pub(crate) fn ctrl_wait(&self, id: &str) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        self.ctrl_waiters.lock().unwrap().insert(id.to_string(), tx);
        rx
    }

    pub(crate) fn ctrl_forget(&self, id: &str) {
        self.ctrl_waiters.lock().unwrap().remove(id);
    }

    pub(crate) fn ctrl_resolve(&self, id: &str, v: Value) {
        if let Some(tx) = self.ctrl_waiters.lock().unwrap().remove(id) { let _ = tx.send(v); }
    }

    /// Writing `result` to the journal, usage totals and the shared usage.jsonl — the same for every
    /// provider.
    pub(crate) fn record_result(&self, ev: Value) { self.record_result_with(ev, None, None) }
    /// `record_result` of a turn whose end is told after the chat's next one has begun, or of one nobody has heard of (codex.rs `turn/completed`). In a
    /// room every turn has its own number, and the one that runs has another: neither its message nor a stop asked of it is this end's (botroom.rs).
    pub(crate) fn record_result_late(&self, ev: Value) { self.record_result_of(ev, None, None, crate::botroom::is_room(self)) }
    /// `record_result` of a turn whose `result` says more than its last message — an engine of ACP gives the text of the whole turn
    /// (acp.rs `acp_finish_turn`): the quiet mark is looked for in `last`, what the turn said after its last call of a tool, as it is in
    /// the last message Claude Code's and Codex's `result` carries. The result keeps its text. `error` — the turn's own error, of an
    /// engine that knows it apart from what the turn said (ACP, Antigravity; empty: none was said): a turn that failed tells the messages
    /// of the host's inbox it had that error, not the answer it had begun.
    pub(crate) fn record_result_with(&self, ev: Value, last: Option<&str>, error: Option<&str>) { self.record_result_of(ev, last, error, false) }
    /// (`aside`: the end is not that of the turn that runs — `record_result_late`)
    fn record_result_of(&self, ev: Value, last: Option<&str>, error: Option<&str>, aside: bool) {
        // a bot's chat on another engine: the channel secret is out of the result before anything keeps a part of it — the
        // last text, the limit's mark (bots.rs `scrub`); out of the turn's error too
        let secret = self.bot_secret.lock().unwrap().clone();
        let mut ev = crate::bots::scrub(ev, secret.as_deref());
        let error: Option<String> = error.map(|e| crate::bots::scrub(json!(e), secret.as_deref()).as_str().unwrap_or_default().to_string());
        // the turn is over: a bot whose message it answered may write again
        *self.answering.lock().unwrap() = None;
        // … and one message the process took is answered (bots.rs `rest`), and what of the queue it had is processed
        let (unasked, left) = { let mut owed = self.owed.lock().unwrap(); let none = *owed == 0; *owed = owed.saturating_sub(1); (none, *owed) };
        self.turned.store(true, Ordering::Relaxed);
        // (behind a turn Claude Code has begun by itself another may stand at once: it writes an empty one for every report of a subagent it has heard, all
        // within 20 ms, and the real one for the others last — seen on a live server)
        self.task_in_turn.store(self.task_over() || unasked && self.turn_begun.load(Ordering::Relaxed), Ordering::Relaxed);
        for of_the_turn in [&self.turn_begun, &self.task_over] { of_the_turn.store(false, Ordering::Relaxed); }
        self.ended_at.store(now_ms(), Ordering::Relaxed);
        *self.asked_after.lock().unwrap() = None;
        let had = if aside { Vec::new() } else { self.queue_answered() };
        let delta = cost_delta(&mut self.last_total_cost.lock().unwrap(), &ev);
        ev["cost_usd"] = json!(delta);
        // a bot's turn its engine named no price for: estimated by its tokens, in a field of its own (bots.rs)
        crate::bots::price_turn(self, &mut ev, delta);
        add_usage(&mut self.usage.lock().unwrap(), &ev, delta);
        // limit hit: a turn error whose text is about the limit sets the mark, a successful turn
        // clears it
        let is_err = ev.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
        let silent = !is_err && crate::bots::quiet_text(last.unwrap_or(ev.get("text").and_then(|t| t.as_str()).unwrap_or("")));
        // (… the quiet mark where the owner waits for what the event brought is no quiet end: what it brought is told in its place — botasked.rs)
        let instead = if aside { None } else { crate::botasked::turn_over(self, silent, is_err) };
        if let Some(words) = &instead { ev["text"] = json!(words); ev["unsaid"] = json!(true); }
        let last = instead.as_deref().or(last);
        let text = ev.get("text").and_then(|t| t.as_str()).unwrap_or("");
        // a turn an event began whose whole answer is the quiet mark (bots.rs `quiet_text`) ended quietly: its result says so, here
        // and nowhere else — the service tells the owner nothing of it, the app shows it as a short line. A turn the owner's word
        // began, or one that failed, is never quiet
        let quiet = self.quiet_may.swap(false, Ordering::Relaxed) && silent && instead.is_none();
        // a turn whose end is told to nobody — a run of a job whose result goes nowhere (`untold_may`; `status_step` takes it off) —:
        // its result says so, as a quiet one's does — the service steps over it to the answer before it when the hub sees one end for
        // the two
        let untold = self.untold_may.load(Ordering::Relaxed);
        // the last words said to the owner (the record's `last_text`): a quiet turn's mark is none of them, and leaves them as they were
        //  — nor are a turn's told to nobody
        if !quiet && !untold { if let Some(t) = ev.get("text").and_then(|t| t.as_str()) { *self.last_text.lock().unwrap() = Some(t.chars().take(200).collect()); } }
        // Antigravity sorts a failed turn by its error (agy.rs `failure`) and sets the mark itself: the result's text is the answer
        // the agent had begun when there was one, and its words about limits are not a limit of the account
        let (sorted, claude) = { let m = self.meta.lock().unwrap(); (crate::engines::is_agy(&m.agent), m.agent == "claude") };
        // the account has answered a turn. Not where Claude Code has answered a command by itself — `/cost`, `/context` —: no request went to the account (retell.rs)
        let answers = !is_err && !(claude && ev.get("num_turns").and_then(|n| n.as_u64()) == Some(0));
        // (… or whose request the service has refused as one too many, in words that are not known yet: Claude Code's have changed before)
        let spent = is_limit_text(text) || ev.get("api_error_status").and_then(|s| s.as_u64()) == Some(429) && !is_capacity_text(text);
        if is_err && !sorted && spent {
            // (a mark there already stays — unless it holds nothing any more: `set_limit_hit`)
            self.set_limit_hit(json!({ "source": "result", "text": text.chars().take(200).collect::<String>() }));
            // (which model the chat's own turn was refused on: its queue goes once it is on another — botlimit.rs `of_another_model`)
            { let mut m = self.meta.lock().unwrap(); let on = m.model.clone(); if let Some(h) = m.limit_hit.as_mut() { h["on"] = json!(on); } }
            self.save_meta();
        } else if answers && self.meta.lock().unwrap().limit_hit.is_some() {
            { self.meta.lock().unwrap().limit_hit = None; }
            self.save_meta(); crate::hub::touch();
        }
        // a turn that went well: the clock starts the conversation for its queue at once the next time (bots.rs `raise_queued`)
        if !is_err { *self.raise_after.lock().unwrap() = (0, 0); }
        // … and its account answers: the marks of other conversations there hold the bots' conversations no more (botlimit.rs)
        if answers { crate::botlimit::went_well(self); }
        // the messages of the host's inbox the turn had: their ledger says how it ended — stopped by the owner (`stop_asked`, or its
        // engine names a stop), in an error, quietly, with an answer —, with the start of its last message. Not a turn the limit of its
        // account cut (the mark botlimit.rs `turn_end` takes it by): it goes on after the pause, and the end of its continuation is
        // theirs
        let cut = is_err && crate::botlimit::limited(self);
        let stopped = !aside && self.stop_asked.swap(false, Ordering::Relaxed) || ev.get("subtype").and_then(|t| t.as_str()).is_some_and(|t| t.contains("interrupt") || t.contains("cancel"));
        // why the turn failed, for the record (`failed`): the turn's own error where its engine knows it apart — never the answer it had
        // begun. Not of a turn the owner stopped (its `result` may be an error too), nor of one a usage limit cut: that one goes on, on
        // another account of the pool or after the pause, and the limit is told on its own
        let why = Some(error.as_deref().unwrap_or(text)).filter(|w| is_err && !stopped && !cut && !is_limit_text(w)).map(str::to_string);
        *self.turn_failed.lock().unwrap() = why.as_deref().map(|w| w.chars().take(200).collect());
        let hollow = !self.spoke.swap(false, Ordering::SeqCst) && claude && !is_err && text.trim().is_empty();
        self.no_answer.store(stopped || cut || hollow, Ordering::SeqCst);
        let mut end = None;
        // (who talks with the chat hears what came of it: voicecall.rs)
        // (… and a limit cuts the turn of a chat that is no bot's too: the core moves it to another account and repeats the request)
        let at_limit = cut || is_err && !stopped && (spent || error.as_deref().is_some_and(is_limit_text));
        let how = if at_limit { "cut" } else if stopped { "stopped" } else if is_err { "error" } else if quiet || untold { "quiet" } else { "answered" };
        if !aside { crate::voicecall::turn_over(self, how, match (is_err, error.as_deref()) { (true, Some(e)) => e, _ => last.unwrap_or(text) }, left); }
        if aside {} else if cut {
            // (… they wait apart for the continuation of this turn, in the hold of the ledgers: a question of the host finds them in one of
            // the two)
            let _held = crate::botinbox::hold();
            let mut e = self.ending.lock().unwrap();
            self.cut_ending.lock().unwrap().append(&mut e);
        } else {
            let how = if stopped { "stopped" } else if is_err { "error" } else if quiet { "quiet" } else { "answered" };
            // (… a turn that failed on an engine that knows its error: that error, or nothing — never the answer it had begun)
            let said = match (how, error.as_deref()) { ("error", Some(e)) => e, _ => last.unwrap_or(text) };
            end = Some((how, said.to_string()));
        }
        // a message of the queue the spent account has refused is not lost with its turn: it waits at the head for the end of the limit (botlimit.rs `refused`). Of a try the clock
        // has made at a guess the owner hears nothing: he was told of the limit when it began, and a night has several
        let back = if is_err && !stopped { crate::botlimit::refused(self, had) } else { None };
        let tried = back.is_some() && crate::botlimit::guessed_wrong(self);
        if tried { self.untold_may.store(true, Ordering::Relaxed); }
        if quiet { ev["quiet"] = json!(true); }
        if untold || tried { ev["untold"] = json!(true); }
        if stopped { ev["stopped"] = json!(true); }
        self.quiet_turn.store(quiet, Ordering::Relaxed);
        // a turn that carried a retelling, if it was heard: nothing is owed any more (retell.rs)
        crate::retell::ended(self, &ev, is_err, stopped, why.as_deref());
        let ev = self.emit(ev);
        if let Some(item) = back { self.queue_put_back(item); }
        // (once the `result` has its number in the journal: the service reads the answer of a turn of a room there — botroom.rs)
        if let Some((how, said)) = end { self.end_inbox(how, Some(&said), ev.get("seq").and_then(|s| s.as_u64())); }
        self.append_usage(&ev);
        // an engine that takes its messages without `write_turn` (Claude Code's `result` does this itself): the next turn says
        // anew whose it is
        if self.meta.lock().unwrap().agent != "claude" { self.bot_owner_turn.store(false, Ordering::Relaxed); }
    }

    /// A turn of an engine other than Claude Code has ended, its `result` written (codex.rs `turn/completed`, acp.rs
    /// `acp_finish_turn`, agy.rs `agy_finish_turn`): a bot's worker goes the way of Claude Code's (`result` →
    /// bots.rs `turn_ended`) — its bot hears of the turn, one over its task budget is stopped with its queue left where it
    /// is, one with nothing left to do is stopped —; everything else, a bot's chat on that engine too, drains its queue as
    /// before. The limit's mark of the turn is on the record by now (codex.rs and agy.rs set it before the result,
    /// `record_result` from its text): the bot hears of a limit, not of a failure.
    pub(crate) fn turn_over(self: &Arc<Self>, text: Option<&str>, is_error: bool) {
        // a bot's conversation or worker whose turn its account's limit cut pauses until the reset (botlimit.rs)
        crate::botlimit::turn_end(self, is_error);
        if crate::bots::worker_turn_ended(self, text, is_error) { return }
        self.drain_queue();
    }

    /// A turn of Codex whose end is told late, after the next one has begun (codex.rs `turn/completed`), its `result` written: the status, the
    /// process and the queue are the next one's. It has ended all the same — the counts say so, and whoever waits for its answer is told
    /// (`Info::loud_ends`) —, and the bot of a worker hears what it came to.
    pub(crate) fn turn_passed(self: &Arc<Self>, text: Option<&str>, is_error: bool) {
        self.status_step_of(Status::Idle, || Some(Status::Working), false);
        if self.answer.load(Ordering::SeqCst) { self.status_line(self.status()); }
        self.quiet_turn.store(false, Ordering::Relaxed);
        crate::hub::touch();
        crate::bots::worker_turn_passed(self, text, is_error);
    }

    /// The account of a stopped session changes (`Manager::create` with `reassign` — by the owner's hand or by the pool on a
    /// limit): the next process starts under it. The limit hit is cleared — it belonged to the previous account. An
    /// Antigravity conversation lives under its account's home: which one is written down first, while the record still says
    /// it (agy.rs `agy_mark_home_before_move`).
    pub(crate) fn reassign(&self, account: Option<String>, env: HashMap<String, String>, unset: Vec<String>) {
        let agy = { let m = self.meta.lock().unwrap(); crate::engines::is_agy(&m.agent) };
        if agy { self.agy_mark_home_before_move(); }
        {
            let mut m = self.meta.lock().unwrap();
            // a bot's worker goes in the new way from now on: another account (the pool's, the owner's choice), or the
            // workspace's own way when it has none (bots.rs `BotTag::entry`)
            // (`""` — the gate, chosen by hand — is no account)
            let entry = if account.as_deref().is_some_and(|a| !a.trim().is_empty()) || !env.is_empty() { "account" } else { "workspace" };
            if let Some(b) = m.bot.as_mut().filter(|b| b.is_worker()) { b.entry = Some(entry.into()); }
            m.account = account; m.env = env; m.unset = unset; m.limit_hit = None;
        }
        self.save_meta();
        // … and so is the chain of its continuations (botlimit.rs)
        crate::botlimit::reassigned(self);
    }

    /// Limit-hit mark: in meta (visible to the core via Info), a note into the
    /// conversation, the hub
    pub fn set_limit_hit(&self, mut v: Value) {
        v["at"] = json!(now_ms() / 1000);
        // the first mark stays — but one that holds nothing any more, its pause over or its queue let go by the owner: this one takes its
        // place (botlimit.rs `gives_way`)
        { let mut m = self.meta.lock().unwrap(); if m.limit_hit.is_some() && !crate::botlimit::gives_way(&m, now_ms()) { return } crate::botlimit::follows(&m, &mut v, now_ms()); m.limit_hit = Some(v.clone()); }
        self.save_meta();
        let when = v.get("resets_at").and_then(|r| r.as_str()).and_then(epoch_of_rfc3339).map(|t| { let now = now_ms() / 1000; let hm = rfc3339(t); let hm = hm.get(11..16).unwrap_or(&hm).to_string(); if t > now { let m = (t - now).div_ceil(60); t!(", resets in {} ({hm} UTC)", if m < 60 { t!("{m} min") } else { t!("{} h {} min", m / 60, m % 60) }) } else { format!(" ({hm} UTC)") } }).unwrap_or_default();
        let win = v.get("window").and_then(|w| w.as_str()).map(|w| format!(" ({w})")).unwrap_or_default();
        // (a chat on its way to another engine keeps its account: the core moves none that has a choice — enginemove.rs)
        let then = match crate::enginemove::next_title(self) { Some(t) => t!("the account is not changed: the chat is moving to {t}"), None => t!("the core will switch the account if the pool has a free one").to_string() };
        self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("the subscription's limit is used up{win}{when} — {then}") } }));
        crate::hub::touch();
    }
    /// The user's last request from the journal with its own fields (a bot's event keeps its `bot_event`, a bot's message
    /// its `from_bot`): to repeat it after a reassignment as what it was, not as the owner's message.
    pub fn last_user_message(&self) -> Option<(Value, Value)> { self.last_user_request().map(|(content, extra, _)| (content, extra)) }
    /// `last_user_message`, and where the journal has it (its `seq`).
    fn last_user_request(&self) -> Option<(Value, Value, u64)> {
        let last = self.or_nothing(self.journal_read(|j| j.last_user(), |l| l.first()))?;
        let extra = marks_of(&last);
        let blocks: Vec<Value> = last.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default().into_iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text")).collect();
        if blocks.is_empty() { None } else { Some((Value::Array(blocks), extra, last.get("seq").and_then(|s| s.as_u64()).unwrap_or(0))) }
    }
    /// The request a reassignment repeats (`Manager::create` with `retry_last`) goes to the head of the queue, before what
    /// waits there — it was asked before them (a bot's worker keeps its queue where it is when a limit cuts its turn, bots.rs
    /// `turn_ended`) —, under a permanent id of its place in the journal: a move that did not come off and is made again
    /// does not queue it twice. The start that follows hands it over first.
    pub(crate) fn queue_retry(&self) {
        let Some((content, extra, seq)) = self.last_user_request() else { return };
        // a pause of the limit has put the system's word to go on for this request at the head already: it goes, once
        // (botlimit.rs)
        if crate::botlimit::continues(self, seq) { return }
        // (… or, in a chat that is no bot's, that request itself, as it was written: botlimit.rs `refused`)
        if self.queue.lock().unwrap().iter().any(|i| i.get("refused").and_then(|r| r.as_u64()) == Some(seq)) { return }
        let _ = self.queue_put(content, extra, Some(&format!("retry:{seq}")), true);
    }
    /// … and it repeats nothing of a chat whose last request is not to go on (a room's: `end_inbox`; botroom.rs `clear_cut`): its id counts as taken.
    pub(crate) fn never_repeat(&self) { if let Some((.., seq)) = self.last_user_request() { self.queue_keep_taken(&json!({ "qid": format!("retry:{seq}") })); } }
    /// The user's last request from the journal, its text blocks (`last_user_message` without the fields)
    #[cfg(test)]
    pub fn last_user_content(&self) -> Option<Value> {
        // where the last `user` event is, the journal knows without reading; the event itself is one line of the file
        let last = self.or_nothing(self.journal_read(|j| j.last_user(), |l| l.first()));
        let content = last.and_then(|e| e.get("content").cloned())?;
        // images are stored in the journal without data — only text blocks are
        // repeated
        let blocks: Vec<Value> = content.as_array().cloned().unwrap_or_default().into_iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text")).collect();
        if blocks.is_empty() { None } else { Some(Value::Array(blocks)) }
    }
    /// Core note into the conversation (a grey line, like an agent_note from
    /// agentd itself)
    pub fn note(&self, message: &str) { self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": message } })); }

    /// `note` with the fields the core gives beside its words (`note_of`).
    pub fn note_with(&self, message: &str, data: Option<&Value>) { self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": note_of(message, data) })); }

    /// The refusal for a conversation of a retired engine (engines.rs `RETIRED`) — its journal is read as any other, nothing
    /// starts its engine again; None — the engine is in the catalog.
    pub(crate) fn retired(&self) -> Option<String> { crate::engines::retired_error(&self.meta.lock().unwrap().agent) }
    /// … as a refusal: every way to a process, a message or a setting of it begins with this.
    pub(crate) fn not_retired(&self) -> Result<()> { if self.retired().is_none() { return Ok(()) } Err(anyhow!(crate::i18n::Said::of(|| self.retired().unwrap_or_default()))) }

    /// Is the workspace's copy of the gate catalog (`GATE_MODELS`) missing or older than `GATE_MODELS_FRESH`.
    fn gate_models_stale(&self) -> bool {
        let at = self.dir.parent().and_then(|p| std::fs::metadata(p.join(GATE_MODELS)).ok()).and_then(|m| m.modified().ok());
        at.and_then(|t| t.elapsed().ok()).map(|age| age > GATE_MODELS_FRESH).unwrap_or(true)
    }

    pub fn status(&self) -> Status {
        *self.status.borrow()
    }

    pub fn alive(&self) -> bool {
        !matches!(self.status(), Status::Exited | Status::Error)
    }

    /// The conversation as the answers for it alone carry it (`GET /v1/sessions/{id}`, the socket's `hello`): the whole
    /// queue.
    pub fn info(&self) -> Info { self.info_as(false) }

    /// The list form — what `/v1/sessions` and the hub's snapshot frames carry (`Manager::list`): the queue as summaries
    /// (`queue_summary`), and its length in `queued_total` when it is longer than they are.
    pub fn list_info(&self) -> Info { self.info_as(true) }

    fn info_as(&self, list: bool) -> Info {
        // a limit mark does not outlive its window: once the reset time has passed (or a week, when the provider gave none)
        // it is dropped, so neither the core nor the interface takes an old hit for a current one — a bot's conversation's
        // once its pause is over (a reset named at or before the mark holds an hour: botlimit.rs `stale`)
        let stale = { let m = self.meta.lock().unwrap(); m.limit_hit.as_ref().is_some_and(|v| crate::botlimit::stale(&m, v, now_ms())) };
        if stale { { self.meta.lock().unwrap().limit_hit = None; } self.save_meta(); }
        // updated_at — as separate expressions: a second lock() of the same Mutex inside the Info literal would
        // deadlock
        let created = self.meta.lock().unwrap().created_at;
        // the time of the last event is kept by the journal as events arrive: the session list reads no journal
        let (last_ts, answers) = { let j = self.journal.lock().unwrap(); (j.summary().last_ts.map(|ms| ms / 1000).unwrap_or(0), j.summary().answers) };
        // what works beside the conversation (`tasks`): the top-level work left in the background, and every subagent of its own
        // agent — one its turn waits for too (`top_agent`) —, in the order they began; not a subagent's own commands, not a command
        // its turn waits for (the map keeps them all). `background` counts the work left in the background alone
        // (`background_work`): what a turn waits for is the turn's
        let (tasks, background): (Vec<Value>, usize) = if self.alive() {
            let map = self.tasks.lock().unwrap();
            let mut t: Vec<Value> = map.values().filter(|t| background_work(t) || top_agent(t)).cloned().collect();
            t.sort_by_key(|t| t.get("started_at").and_then(|s| s.as_u64()).unwrap_or(0));
            (t, map.values().filter(|t| background_work(t)).count())
        } else { (Vec::new(), 0) };
        // the queue under its own lock, before the literal holds the others; a list's summaries are built from references,
        // not from a copy of every queued text and image
        let (queued, queued_total, flying) = {
            // (one on its way to the engine is in neither the queue nor the journal: looked at with the queue — while somebody holds the lock, one is being taken)
            let f = self.flight.try_lock();
            let q = self.queue.lock().unwrap();
            let flying = f.as_ref().map_or(true, |f| !f.is_empty());
            if list { (queue_summary(&q), (q.len() > QUEUE_SUMMARY_MAX).then_some(q.len()), flying) } else { (q.clone(), None, flying) }
        };
        // a bot's conversation or worker: what holds it — the limit of its account, the budget of the conversation, a worker's
        // day budget (botlimit.rs `held`) — from memory; a bot's chat: when a wait wakes it (botwaits.rs), a worker: when the day
        // budget lets it go on
        let hold = crate::botlimit::held(self);
        let wait_until = if self.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat()) { crate::botwaits::until_in(self) } else { hold.as_ref().filter(|h| h.reason == crate::botlimit::Reason::DayHeld).and_then(|h| h.until) };
        // (with whatever word: the owner's pause holds it, and its account's limit too — the owner's message waits for that
        // reset all the same, botlimit.rs `waits`; read before the literal holds the record's lock)
        let limit_until = if self.bot_waits() { None } else { crate::botlimit::until_of(self) };
        // (without a process the queue waits for a start, limit or none)
        // (… and while a turn runs it waits for that one: one that goes on past the window — the plan's usage credits — lets it go at its end)
        let queue_until = if queued.is_empty() || !self.alive() || matches!(self.status(), Status::Working | Status::Waiting) { None } else { crate::botlimit::queue_until(self) };
        let budget = hold.as_ref().is_some_and(|h| h.reason == crate::botlimit::Reason::Budget);
        let usage = self.usage.lock().unwrap().clone();
        let unpriced: u64 = usage.unpriced.values().map(|(with, without)| with + without).sum();
        // (before the record is read below: what it spends is the memory's, and the record's lock is held to the end)
        let spent = if budget && !self.bot_waits() { crate::botwaits::budget_of(&self.user_home(), &self.id()) } else { None };
        // (… and its new sign-in that waits: botaccount.rs; a worker's continuation called off: botlimit.rs)
        let account_next = crate::botaccount::mark(self);
        let continues = crate::botlimit::continues_of(self);
        // (… and what the record keeps of its engines besides the present one: enginemove.rs)
        let (engine_next, engine_left) = crate::enginemove::shown(self);
        let (voice_call, heard) = (crate::voicecall::shown(self), crate::voicecall::heard_answers(self));
        // (what waits in the queue goes on by itself, unless the limit holds it till the reset)
        let goes_on = flying || !queued.is_empty() && queue_until.is_none();
        let cut_by = (self.alive() && self.status() == Status::Idle && !goes_on && self.journal.lock().unwrap().summary().by_restart).then_some("restart");
        Info {
            meta: self.meta.lock().unwrap().public(),
            status: self.status(),
            alive: self.alive(),
            last_seq: self.journal.lock().unwrap().seq,
            pending: self.pending.lock().unwrap().len(),
            usage,
            last_text: self.last_text.lock().unwrap().clone(),
            updated_at: last_ts.max(created),
            tui: None,
            background,
            tasks,
            queued,
            queued_total,
            waits_for: if self.bot_waits() { Some("slot") } else { hold.as_ref().and_then(|h| h.reason.word()) },
            wait_until,
            unpriced_turns: (unpriced > 0).then_some(unpriced),
            budget: spent,
            limit_until,
            queue_until,
            continues,
            account_next,
            engine_next,
            engine_left,
            voice_call,
            heard,
            quiet: self.quiet_turn.load(Ordering::Relaxed),
            loud_ends: self.loud_ends.load(Ordering::SeqCst),
            answers,
            // (read after the count: an end says why before it moves the count, so a count that moved never comes with an old reason)
            failed: self.failed.lock().unwrap().clone(),
            cut_by,
        }
    }

    /// Journal search: the query words — all of them, separately, case-insensitive, the Russian letters yo and ye taken
    /// for one — in the owner's and agent's text and in the title; up to `max` matches with a ±80-character snippet
    /// around the first word.
    pub fn search(&self, words: &[String], max: usize) -> Vec<Value> {
        let mut hits = Vec::new();
        if words.is_empty() { return hits }
        let title = self.meta.lock().unwrap().title.clone();
        if words.iter().all(|w| norm_text(&title).contains(w.as_str())) { hits.push(json!({ "seq": 0, "ts": self.meta.lock().unwrap().created_at * 1000, "role": "title", "snippet": title })); }
        // of the journal only the messages are read — the owner's and the agent's own, the index tells which lines they
        // are — one at a time, and no further than the last match asked for
        let room = max.saturating_sub(hits.len());
        let found = self.journal_read(|j| j.pick(|e| matches!(e.kind, Kind::User | Kind::Assistant) && !e.is_sub()), |lines| {
            let mut found: Vec<Value> = Vec::new();
            if room == 0 { return Ok(found) }
            lines.each(|_, e| {
                let kind = e.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                if kind != "user" && kind != "assistant" { return true }
                if e.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false) { return true }
                let text = event_text(&e);
                if text.trim().is_empty() { return true }
                let n = norm_text(&text);
                if !words.iter().all(|w| n.contains(w.as_str())) { return true }
                found.push(json!({ "seq": e.get("seq"), "ts": e.get("ts"), "role": if kind == "user" { "user" } else { "agent" }, "snippet": snippet(&text, &n, &words[0]) }));
                found.len() < room
            })?;
            Ok(found)
        });
        hits.extend(self.or_nothing(found));
        hits
    }

    /// Export the conversation as Markdown: header, then messages in order; tool calls as a line with the result in
    /// <details>. The text goes to `sink` a piece at a time (false from it — nobody is listening any more), and the journal
    /// is read line by line: neither the conversation nor its export is ever in memory whole.
    pub fn export_md_to(&self, sink: &mut dyn FnMut(Vec<u8>) -> bool) -> Result<()> {
        let meta = self.meta.lock().unwrap().clone();
        let usage = self.usage.lock().unwrap().clone();
        // the journal as it is at this moment: the lines with tool results and the messages (the index tells which)
        let (results, messages) = { let j = self.journal.lock().unwrap(); (j.pick(|e| e.kind == Kind::ToolResult), j.pick(|e| matches!(e.kind, Kind::User | Kind::Assistant | Kind::Engine) && !e.is_sub())) };
        let mut out = format!("# {}\n\n", if meta.title.trim().is_empty() { meta.id.clone() } else { meta.title.clone() });
        out.push_str(&t!("- Engine: {}{}\n- Directory: {}\n- Created: {} UTC\n- Turns: {} · tokens {}↑ {}↓ (cache {} / {}) · ${:.2}\n\n---\n\n",
            crate::engines::title(&meta.agent), meta.model.as_deref().map(|m| format!(" · {m}")).unwrap_or_default(), meta.cwd, fmt_ts(meta.created_at * 1000), usage.turns, usage.input, usage.output, usage.cache_read, usage.cache_create, usage.cost_usd));
        // which line holds the result of each call — the last one that names it. The results themselves are read when
        // their call is written out: a conversation's tool output is most of its journal
        let mut line_of: HashMap<String, usize> = HashMap::new();
        results.each(|i, e| {
            if let Some(arr) = e.get("content").and_then(|c| c.as_array()) { if e.get("kind").and_then(|k| k.as_str()) == Some("tool_result") {
                for b in arr { if let (Some(id), Some(_)) = (b.get("tool_use_id").and_then(|i| i.as_str()), b.get("content")) { line_of.insert(id.to_string(), i); } }
            } }
            true
        })?;
        // the line of results read last: the calls of one answer are usually answered by one line
        let mut held: Option<(usize, Value)> = None;
        let (mut failed, mut gone) = (None, false);
        messages.each(|_, e| {
            let kind = e.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            if e.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false) { return true }
            let ts = e.get("ts").and_then(|t| t.as_u64()).map(fmt_ts).unwrap_or_default();
            match kind {
                "user" => { let t = event_text(&e); if !t.trim().is_empty() { out.push_str(&format!("**{}** · {ts}\n\n{}\n\n", user_label(&e), t.trim())); } }
                "assistant" => {
                    for b in e.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default() {
                        match b.get("type").and_then(|t| t.as_str()) {
                            Some("text") => { let t = b.get("text").and_then(|t| t.as_str()).unwrap_or("").trim(); if !t.is_empty() { out.push_str(&t!("**Agent** · {ts}\n\n{t}\n\n")); } }
                            Some("tool_use") => {
                                let name = b.get("name").and_then(|n| n.as_str()).unwrap_or("Tool");
                                let input = b.get("input").cloned().unwrap_or(Value::Null);
                                let what = input.get("command").or(input.get("file_path")).or(input.get("path")).or(input.get("pattern")).or(input.get("url")).or(input.get("title")).and_then(|x| x.as_str()).map(str::to_string).unwrap_or_else(|| serde_json::to_string(&input).unwrap_or_default());
                                out.push_str(&format!("▸ **{name}**: `{}`\n", what.replace('`', "'").chars().take(300).collect::<String>()));
                                let id = b.get("id").and_then(|i| i.as_str());
                                let result = match id.and_then(|i| line_of.get(i).copied()) {
                                    Some(n) => {
                                        if held.as_ref().map(|(k, _)| *k != n).unwrap_or(true) { match results.get(n) { Ok(ev) => held = Some((n, ev)), Err(err) => { failed = Some(err); return false } } }
                                        held.as_ref().and_then(|(_, ev)| result_of(ev, id.unwrap_or("")))
                                    }
                                    None => None,
                                };
                                if let Some((res, err)) = result {
                                    let res_t: String = res.chars().take(4000).collect();
                                    if !res_t.trim().is_empty() { out.push_str(&format!("<details><summary>{}</summary>\n\n```\n{}\n```\n\n</details>\n\n", if err { t!("error") } else { t!("result") }, res_t.trim_end())); } else { out.push('\n'); }
                                } else { out.push('\n'); }
                            }
                            _ => {}
                        }
                    }
                }
                // a change of engine: "--- Claude Code → Codex, 26.12 14:02 ---" (the time as the others here, `2026-12-26 14:02`)
                "system" => {
                    let engine = |side: &str| crate::engines::title(e.pointer(side).and_then(|a| a.as_str()).unwrap_or(""));
                    let at = match (ts.get(8..10), ts.get(5..7), ts.get(11..)) { (Some(d), Some(m), Some(t)) => format!(", {d}.{m} {t}"), _ => String::new() };
                    out.push_str(&format!("--- {} → {}{at} ---\n\n", engine("/data/from/agent"), engine("/data/to/agent")));
                }
                _ => {}
            }
            if out.len() >= EXPORT_PIECE && !sink(std::mem::take(&mut out).into_bytes()) { gone = true; return false }
            true
        })?;
        if let Some(e) = failed { return Err(e) }
        if !gone && !out.is_empty() { sink(out.into_bytes()); }
        Ok(())
    }

    /// Export the journal as is: `{ "events": […], "session": {…} }`, indented — the very text `to_string_pretty` gives for
    /// the whole document (the two keys in the order of the letters, two spaces a level), written to `sink` a piece at a
    /// time without building the document: the journal is read line by line.
    pub fn export_json_to(&self, sink: &mut dyn FnMut(Vec<u8>) -> bool) -> Result<()> {
        let meta = serde_json::to_value(self.meta.lock().unwrap().public())?;
        let events = self.journal.lock().unwrap().all();
        // a value that sits `pad` deep reads as it does on its own, with `pad` after every line break (a JSON string holds
        // no line breaks of its own)
        let nested = |v: &Value, pad: &str| -> Result<String> { Ok(serde_json::to_string_pretty(v)?.replace('\n', pad)) };
        let mut out = String::from("{\n  \"events\": [");
        let (mut failed, mut gone) = (None, false);
        events.each(|i, e| {
            out.push_str(if i == 0 { "\n    " } else { ",\n    " });
            match nested(&e, "\n    ") { Ok(text) => out.push_str(&text), Err(err) => { failed = Some(err); return false } }
            if out.len() >= EXPORT_PIECE && !sink(std::mem::take(&mut out).into_bytes()) { gone = true; return false }
            true
        })?;
        if let Some(e) = failed { return Err(e) }
        if gone { return Ok(()) }
        out.push_str(if events.is_empty() { "],\n  \"session\": " } else { "\n  ],\n  \"session\": " });
        out.push_str(&nested(&meta, "\n  ")?);
        out.push_str("\n}");
        sink(out.into_bytes());
        Ok(())
    }

    /// Was the conversation alive before agentd stopped: the last `status` in the journal is not exited/error, activity
    /// not older than a day. In terminal mode the headless process is already stopped (status exited) — those are not
    /// resumed.
    pub fn was_live(&self) -> bool {
        let j = self.journal.lock().unwrap();
        let (last_status, last_ts) = (j.summary().last_status.as_deref(), j.summary().last_ts.unwrap_or(0));
        let up = matches!(last_status, Some("idle") | Some("working") | Some("waiting") | Some("starting"));
        drop(j);
        // (… however long ago, one whose queue was to go by itself at the end of the usage limit: a week's limit outlasts the day)
        up && (now_ms().saturating_sub(last_ts) < 24 * 3600 * 1000 || self.was_to_go.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub fn events_since(&self, since: u64, limit: usize) -> Vec<Value> {
        self.or_nothing(self.journal_read(|j| j.after(since, limit), |l| l.values()))
    }
    /// A page of the feed as the client gets it — the JSON text of the events after `since`, at most `limit`, each one
    /// lightweight (`lite`) when asked so. The text is written event by event: of a page of thousands of events one is
    /// in memory at a time, besides the text itself.
    pub fn events_json(&self, since: u64, limit: usize, lite: bool) -> Result<Vec<u8>> {
        self.journal_read(|j| j.after(since, limit), |page| {
            let (mut out, mut failed) = (vec![b'['], None);
            page.each(|i, ev| {
                if i > 0 { out.push(b','); }
                let ev = if lite { crate::session::lite(&ev) } else { ev };
                match serde_json::to_writer(&mut out, &ev) { Ok(()) => true, Err(e) => { failed = Some(e); false } }
            })?;
            if let Some(e) = failed { return Err(e.into()) }
            out.push(b']');
            Ok(out)
        })
    }
    /// One event by number (full, for "show whole")
    pub fn event_at(&self, seq: u64) -> Option<Value> {
        self.or_nothing(self.journal_read(|j| j.at(seq), |l| l.first()))
    }

    /// What has been missed since `since` plus a subscription to new events — under one lock, no gaps and no duplicates.
    /// The missed events are not read here: `replay` knows how many there are and hands them out a step at a time
    /// (`replay_next`), so a device that is far behind costs no more memory than one that is not.
    pub fn attach(&self, since: u64) -> (Replay, broadcast::Receiver<Value>) {
        let j = self.journal.lock().unwrap();
        (j.replay(since), self.events.subscribe())
    }

    /// The next events of a replay, in order; none — the replay is over.
    pub fn replay_next(&self, replay: &mut Replay) -> Vec<Value> {
        let lines = self.journal.lock().unwrap().replay_next(replay);
        if lines.is_empty() { return Vec::new() }
        let first = match lines.values() { Ok(events) => { replay.taken(&lines); return events } Err(e) => e };
        // as in `journal_read`: the file was changed by somebody else — the index is built anew, the replay goes on by the
        // numbers from the last event handed out
        tracing::warn!("session {}: the journal on the disk does not agree with the index ({first:#}) — the index is built anew", self.id().chars().take(8).collect::<String>());
        let lines = { let mut j = self.journal.lock().unwrap(); if let Err(e) = j.reload() { return self.or_nothing(Err(e)) } j.replay_next(replay) };
        let events = self.or_nothing(lines.values());
        replay.taken(&lines);
        events
    }

    /// The requests waiting for an answer, as they are shown — a bot's chat on another engine with the channel secret masked
    /// in them (bots.rs `scrub`); the answer goes from the map itself.
    pub fn pending(&self) -> Vec<Pending> {
        let secret = self.bot_secret.lock().unwrap().clone();
        let hide = |t: Option<String>| t.and_then(|t| crate::bots::scrub(json!(t), secret.as_deref()).as_str().map(str::to_string));
        self.pending.lock().unwrap().values().cloned().map(|mut p| { if secret.is_some() { p.input = crate::bots::scrub(p.input, secret.as_deref()); p.title = hide(p.title); p.reason = hide(p.reason); } p }).collect()
    }

    /// What the conversation has cost so far (the usage totals): what its engine named and, for a bot's turns it named no
    /// price for, the estimate — a bot's budgets are held against the two together. `prices` — the table of the bot's
    /// settings as it is now: a turn left without a price when it ended is counted by it (bots.rs `cost_of`).
    pub(crate) fn cost_usd(&self, prices: Option<&crate::bots::Prices>) -> f64 { crate::bots::cost_of(&self.usage.lock().unwrap(), prices) }

    /// Whether the turn that is ending heard from its model: an answer, a thought or a tool call is in the journal since
    /// the turn before it ended. By the journal's index; nothing is read.
    pub(crate) fn turn_answered(&self) -> bool { self.journal.lock().unwrap().any_since(|e| e.kind == Kind::Result, |e| e.kind == Kind::Assistant) }

    /// A process that is being stopped on purpose is waited for (up to 6 s): until it is gone the session still looks
    /// alive, and what is sent to it then is lost.
    pub(crate) async fn wait_if_stopping(&self) {
        if self.stopping.load(Ordering::Relaxed) && self.alive() { self.wait_exit(std::time::Duration::from_secs(6)).await; }
    }
    /// The process is being stopped on purpose (`stopping`): set by `stop`, cleared at the next start.
    pub(crate) fn stopping(&self) -> bool { self.stopping.load(Ordering::Relaxed) }
    /// Start the process of a conversation that has none, as a resume does (`Manager::create` with `resume`) — one start
    /// at a time (`raising`): a start made meanwhile by somebody else is waited for, and then there is nothing to do.
    /// True — this call started it.
    pub(crate) async fn raise(self: &Arc<Self>) -> Result<bool> {
        let _one = self.raising.lock().await;
        if self.alive() { return Ok(false) }
        self.spawn(true).await.map(|_| true)
    }
    /// The lock of the starts (`raise`), for what changes how the next process starts while none may start: the owner's new
    /// sign-in (botaccount.rs).
    pub(crate) fn start_lock(&self) -> &tokio::sync::Mutex<()> { &self.raising }
    /// May the clock try to start the conversation for its queue now (bots.rs `raise_queued`)?
    pub(crate) fn raise_due(&self, now: u64) -> bool { now >= self.raise_after.lock().unwrap().0 }
    /// The clock tries to start the conversation for its queue: the next try waits a pause — `first` after the first
    /// one, twice as long after each next, up to `max` — until a turn ends well.
    pub(crate) fn raise_tried(&self, now: u64, first: u64, max: u64) {
        let mut r = self.raise_after.lock().unwrap();
        let pause = if r.1 == 0 { first } else { r.1 };
        *r = (now.saturating_add(pause), pause.saturating_mul(2).min(max));
    }
    /// When the clock may try next, and the pause after that try (tests).
    #[cfg(test)]
    pub(crate) fn raise_after(&self) -> (u64, u64) { *self.raise_after.lock().unwrap() }
    /// Stop the running process and start a new one on the same conversation (`spawn` with `resume`), under the
    /// parameters as they are now — one start at a time, as `raise`. A process that will not go is not doubled.
    pub(crate) async fn restart(self: &Arc<Self>) -> Result<()> { self.restart_if(|_| true).await.map(|_| ()) }
    /// `restart` if it is still due (`still`) once the lock of the starts is held: two hand-overs at once that both found it due
    /// start it anew once — the second finds the process the first started. Whether it was started anew.
    pub(crate) async fn restart_if(self: &Arc<Self>, still: impl FnOnce(&Self) -> bool) -> Result<bool> {
        let _one = self.raising.lock().await;
        if !still(self) { return Ok(false) }
        if self.alive() { let _ = self.stop(); self.wait_exit(std::time::Duration::from_secs(6)).await; }
        if self.alive() { bail!(said!("the chat's process did not stop in 6 s")) }
        self.spawn(true).await.map(|_| true)
    }
    /// Claude Code's conversation of the chat holds a retelling its service will not take (retell.rs `stuck`): it is left as it is, and the chat goes on in
    /// another, which is told nothing of what was said. The message that has met this waits for the start in the queue.
    async fn begin_without(self: &Arc<Self>) -> Result<()> {
        let _one = self.raising.lock().await;
        if !crate::retell::stuck(self) { return Ok(()) }
        self.renewing.store(true, Ordering::SeqCst);
        let begun = async {
            if self.alive() { let _ = self.stop(); self.wait_exit(std::time::Duration::from_secs(6)).await; }
            if self.alive() { bail!(said!("the chat's process did not stop in 6 s")) }
            other_conversation(&mut self.meta.lock().unwrap(), None);
            self.save_meta();
            // (a new one is owed all of it, not a part, and is told none; the owner is told here)
            self.engines_with(|e| { if let Some(o) = &mut e.owed { o.since = None; } if let Some(t) = &mut e.tried { t.said = true; } });
            self.emit(json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": crate::retell::without("Claude Code", t!("it begins a new conversation, without a recap")) } }));
            self.spawn(true).await
        }.await;
        self.renewing.store(false, Ordering::SeqCst);
        begun
    }
    /// The process is ended if `still` holds, looked at under the lock of the engine's input, which is waited for (`stop_if` does not wait): a
    /// message on its way to the engine is written first, and `still` sees the turn it began. Whether it was stopped (enginemove.rs `end`).
    pub(crate) async fn stop_when(&self, still: impl FnOnce() -> bool) -> bool {
        let _input = self.input().await;
        if !still() { return false }
        let _ = self.stop();
        true
    }
    /// One more of what works for a process of the chat (`work`), until what is given back is dropped.
    fn at_work(self: &Arc<Self>) -> AtWork { self.work.send_modify(|n| *n += 1); AtWork(self.clone()) }
    /// Nothing works for a process of the chat any more (`work`), waited for: a reader ends a moment after its process, a handshake may ask the gate
    /// for its models till its time is up (15 s). A process whose start failed may live on beside its chat (Codex's: `codex_start_failed`): it is
    /// ended for it. False — something does.
    pub(crate) async fn hands_free(&self) -> bool {
        let mut rx = self.work.subscribe();
        if *rx.borrow_and_update() == 0 { return true }
        let mut free = async |secs: u64| tokio::time::timeout(std::time::Duration::from_secs(secs), rx.wait_for(|n| *n == 0)).await.is_ok();
        let left_behind = self.status() == Status::Error;
        if left_behind { let _ = self.stop(); }
        if free(if left_behind { 5 } else { 20 }).await { return true }
        if !left_behind { return false }
        // (`stop` kills only what the status calls running)
        // SAFETY: kill(2) of the process group we created (`stop`); its reader has not ended, so something of it is there.
        if let Some(pid) = *self.pid.lock().unwrap() { unsafe { libc::kill(-(pid as i32), libc::SIGKILL) }; }
        free(20).await
    }
    /// The chat's process is being stopped for a change of its engine (`leaving`).
    pub(crate) fn leaving(&self) -> bool { self.leaving.load(Ordering::Relaxed) }
    pub(crate) fn set_leaving(&self, v: bool) { self.leaving.store(v, Ordering::Relaxed); }
    pub(crate) fn set_stopped_tasks(&self, n: usize) { self.stopped_tasks.store(n, Ordering::Relaxed); }
    /// How many tasks went with the process stopped for the change (`stopped_tasks`), once.
    pub(crate) fn stopped_tasks(&self) -> usize { self.stopped_tasks.swap(0, Ordering::Relaxed) }
    /// The engine's own running total of the money (`last_total_cost`).
    pub(crate) fn last_total(&self) -> f64 { *self.last_total_cost.lock().unwrap() }
    /// The model the chat is on: the record's, else the one that answered last.
    pub(crate) fn model_now(&self) -> Option<String> { let m = self.meta.lock().unwrap().model.clone(); m.or_else(|| self.last_model.lock().unwrap().clone()) }
    /// Nothing the session keeps in memory of the engine it has left speaks for the next one: its thread and session, what it said of its models,
    /// modes and commands, how full its context was, where its record was read to, the tries a message had with it. `total` — where the next engine's
    /// own count of the money stands. What numbers the requests of all the starts goes on (`AcpState::epoch`), and what would write into a turn of
    /// the former one is dropped (`AgyState::retry_gen`).
    pub(crate) fn forget_engine(&self, total: f64) {
        *self.codex.lock().unwrap() = Default::default();
        { let mut st = self.acp.lock().unwrap(); *st = crate::acp::AcpState { epoch: st.epoch, ..Default::default() }; }
        { let mut st = self.agy.lock().unwrap(); *st = crate::agy::AgyState { retry_gen: st.retry_gen + 1, ..Default::default() }; }
        *self.last_model.lock().unwrap() = None;
        *self.last_total_cost.lock().unwrap() = total;
        *self.ctx_seen.lock().unwrap() = None;
        *self.ctx_engine.lock().unwrap() = None;
        *self.transcript_seen.lock().unwrap() = (0, 0);
        self.mode_seq.store(0, Ordering::Relaxed);
        *self.raise_after.lock().unwrap() = (0, 0);
        self.fast_mid_turn.store(false, Ordering::Relaxed);
        let tried = self.queue.lock().unwrap().iter_mut().filter_map(|i| i.as_object_mut()).filter(|i| i.contains_key("tries")).map(|i| { i.remove("tries"); }).count();
        if tried > 0 { self.queue_save(); }
        self.live_reset();
    }
    /// The work of the running process that would end with it (enginemove.rs): what the list shows — background work, the agent's own subagents —,
    /// else whatever its tasks still hold. `but_agents` — the subagents left out, with what they run: those of an engine at its usage limit do no
    /// more.
    pub(crate) fn work_left(&self, but_agents: bool) -> usize {
        let map = self.tasks.lock().unwrap();
        let agents = |t: &Value| but_agents && (t.get("task_type").and_then(|x| x.as_str()) == Some("local_agent") || t.get("owned_by_subagent") == Some(&Value::Bool(true)));
        let left: Vec<&Value> = map.values().filter(|t| !agents(t)).collect();
        match left.iter().filter(|t| background_work(t) || top_agent(t)).count() { 0 => left.len(), n => n }
    }
    /// A turn of Claude Code runs, whatever the status shows (`turn_begun`): believed as an answer owed is (bots.rs `owes`), while the engine says
    /// something now and then.
    pub(crate) fn turn_begun(&self) -> bool { self.turn_begun.load(Ordering::Relaxed) && now_ms().saturating_sub(self.heard_at()) < crate::bots::OWED_QUIET_SECS * 1000 }
    /// A task of its has ended with no turn over since (`task_over`).
    pub(crate) fn task_over(&self) -> bool { self.task_over.load(Ordering::Relaxed) }
    /// A task of its has ended with no turn of Claude Code's own over since, at rest or in the turn that ended last — or that one was its own.
    pub(crate) fn task_unheard(&self) -> bool { self.task_over() || self.task_in_turn.load(Ordering::Relaxed) }
    /// … and whether it may be about to begin one for it: for `ms` from the first time that is asked after the end — not from the end itself: the adapter may
    /// have been slow to get there (a disk that stands), and has not read yet what came behind it.
    pub(crate) fn may_go_on(&self, ms: u64) -> bool {
        if !self.task_unheard() { return false }
        // (by the clock that only goes forward: the other one may be set on by a second at any time)
        self.asked_after.lock().unwrap().get_or_insert_with(std::time::Instant::now).elapsed().as_millis() < u128::from(ms)
    }
    fn task_ended(&self) { crate::voicecall::reported(self); self.task_over.store(true, Ordering::Relaxed); self.ended_at.store(now_ms(), Ordering::Relaxed); *self.asked_after.lock().unwrap() = None; }
    /// When a turn or a task of the running process last ended (`ended_at`); 0 — none has.
    pub(crate) fn ended_at(&self) -> u64 { self.ended_at.load(Ordering::Relaxed) }
    /// … as if it were then (tests).
    #[cfg(test)]
    pub(crate) fn set_ended_at(&self, ms: u64) { self.ended_at.store(ms, Ordering::Relaxed); }
    /// A process of the conversation has started (`spawn`): it is not on its way out, the conversation is asleep no more —
    /// the record says so —, and the rule of rest counts its window from now (bots.rs `rest`).
    pub(crate) fn mark_started(&self) {
        self.runs.fetch_add(1, Ordering::Relaxed);
        *self.owed.lock().unwrap() = 0;
        self.turned.store(false, Ordering::Relaxed);
        self.stopping.store(false, Ordering::Relaxed);
        self.sleeping.store(false, Ordering::Relaxed);
        self.leaving.store(false, Ordering::Relaxed);
        self.stopped_tasks.store(0, Ordering::Relaxed);
        *self.refusal.lock().unwrap() = None;
        self.spawned_at.store(now_ms(), Ordering::Relaxed);
        // (nothing of what a process before it said of its tasks is this one's, nor a turn it had begun)
        self.forget_tasks();
        self.carry.forget();
        let woke = std::mem::replace(&mut self.meta.lock().unwrap().asleep, false);
        if woke { self.save_meta(); }
    }
    /// What the engine's process said of its tasks — and of the messages handed into its turn — is of that process alone:
    /// emptied when it ends (`watch`) and before the next one starts (`mark_started`), so a conversation resumed never lists
    /// the tasks of a process that is gone.
    fn forget_tasks(&self) {
        self.tasks.lock().unwrap().clear();
        self.note_helpers();
        self.tasks_ended.lock().unwrap().clear();
        self.steers.lock().unwrap().clear();
        for of_the_turn in [&self.turn_begun, &self.task_over, &self.task_in_turn] { of_the_turn.store(false, Ordering::Relaxed); }
        self.ended_at.store(0, Ordering::Relaxed);
    }
    /// The list of tasks has changed: the mark of the helpers (`HELPERS_FILE`) is put when the first of them begins, and goes with the last. A command left running is no
    /// helper: what it does nobody waits for in words.
    fn note_helpers(&self) {
        let works = self.tasks.lock().unwrap().values().any(|t| top_agent(t) || t.get("owned_by_subagent") != Some(&Value::Bool(true)) && t.get("workflow_name").is_some_and(Value::is_string));
        if self.helpers.swap(works, Ordering::SeqCst) == works { return }
        let mark = self.dir.join(HELPERS_FILE);
        let done = if works { std::fs::write(&mark, b"") } else { std::fs::remove_file(&mark) };
        if let Err(e) = done.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) { tracing::debug!("session {}: the mark of the helpers: {e}", self.short_id()); }
    }
    /// The rule of rest stops the process (bots.rs `rest`): its end leaves the conversation asleep (`Meta::asleep`).
    /// Whether there was a process to signal (tests).
    #[cfg(test)]
    pub(crate) fn put_to_sleep(&self) -> bool { self.sleeping.store(true, Ordering::Relaxed); self.stop().is_ok() }
    /// The rule of rest stops the process (bots.rs `rest`) — if the conversation is at rest still (`still`), looked at
    /// again under the lock of the engine's input, which every message to the engine takes: a message that has reached the
    /// engine meanwhile has claimed the turn there or is owed an answer, and the process is left as it is; a write in
    /// progress holds the lock, and the process is left too; a message that comes after finds the process on its way out
    /// and is not written to it (`write_turn`, `write`). The end of the process leaves the conversation asleep
    /// (`Meta::asleep`). Whether it was put to sleep (a session of a test has no process to signal, and is marked all the
    /// same).
    pub(crate) fn put_to_sleep_if(&self, still: impl FnOnce() -> bool) -> bool {
        let Ok(_input) = self.stdin.try_lock() else { return false };
        if !still() { return false }
        self.sleeping.store(true, Ordering::Relaxed);
        let _ = self.stop();
        true
    }
    /// The rule of rest stops the process of a bot's worker whose engine could not bring its conversation back (bots.rs
    /// `stop_workers`) — if it is at rest still (`still`), under the lock of the engine's input, as `put_to_sleep_if` does;
    /// the conversation is not left asleep: a worker stopped is as one stopped after its turn. Whether it was stopped.
    pub(crate) fn stop_if(&self, still: impl FnOnce() -> bool) -> bool {
        let Ok(_input) = self.stdin.try_lock() else { return false };
        if !still() { return false }
        let _ = self.stop();
        true
    }
    /// Messages the running process has taken and not answered yet (`owed`).
    pub(crate) fn owed(&self) -> u64 { *self.owed.lock().unwrap() }
    /// Whether the running process has left something of its own running (`left_behind`): a process of its group whose
    /// shell has gone — a server a tool started with `&` — dies with the group when the process is stopped. The engine's
    /// own helpers (its MCP servers, the shell of a tool at work) are its children, of the group, and leave nothing. False
    /// with no process.
    pub(crate) fn left_running(&self) -> bool { let pid = *self.pid.lock().unwrap(); pid.map(|pid| left_behind(pid as i32) > 0).unwrap_or(false) }
    /// When the engine last wrote a line (`heard_at`).
    pub(crate) fn heard_at(&self) -> u64 { self.heard_at.load(Ordering::Relaxed) }
    /// As a line of the engine sets it (tests).
    #[cfg(test)]
    pub(crate) fn set_heard_at(&self, ms: u64) { self.heard_at.store(ms, Ordering::Relaxed); }
    /// A turn of the running process has ended (`turned`).
    pub(crate) fn turned(&self) -> bool { self.turned.load(Ordering::Relaxed) }
    /// The conversation is left asleep without a process to stop: agentd has started again, and the conversation was at
    /// rest when it went (bots.rs `asleep_at_start`). The record says so at once.
    pub(crate) fn fall_asleep(&self) {
        { self.meta.lock().unwrap().asleep = true; }
        self.save_meta();
        crate::hub::touch();
    }
    /// The status the journal last said (`status` events): what the conversation was doing when its process, or agentd,
    /// last went.
    pub(crate) fn last_status(&self) -> Option<String> { self.journal.lock().unwrap().summary().last_status.clone() }
    /// The conversation is asleep no more, and no start makes it so: the owner stopped it (main.rs `session_delete`), it is
    /// no living conversation of its bot any more (bots.rs). The record says so at once. Whether it was asleep.
    pub(crate) fn drop_asleep(&self) -> bool {
        let was = std::mem::replace(&mut self.meta.lock().unwrap().asleep, false);
        if was { self.save_meta(); crate::hub::touch(); }
        was
    }
    /// The conversation is asleep: the rule of rest stopped its process, and nothing has started it since (the record
    /// says it as `asleep`).
    pub(crate) fn asleep(&self) -> bool { self.meta.lock().unwrap().asleep }
    /// When the running process was started (ms); 0 — none was since agentd started.
    pub(crate) fn spawned_at(&self) -> u64 { self.spawned_at.load(Ordering::Relaxed) }
    /// Messages of the queue on their way to the engine now (`drain_now`).
    pub(crate) fn in_flight(&self) -> usize { self.flight.lock().unwrap().len() }
    /// The lock a message of the queue is taken under on its way to the engine, held (tests: a hand-over held up between its
    /// look at the queue and the take, botpause.rs).
    #[cfg(test)]
    pub(crate) fn flight_guard(&self) -> std::sync::MutexGuard<'_, Vec<Value>> { self.flight.lock().unwrap() }
    /// The engine holds its turn open while the session is at rest — Antigravity takes no message before its result —:
    /// a message handed to it now is only left for later (`prompt_now`).
    pub(crate) fn turn_open(&self) -> bool { crate::engines::is_agy(&self.meta.lock().unwrap().agent) && self.agy.lock().unwrap().in_turn }
    /// The number of the journal's last event.
    pub(crate) fn last_seq(&self) -> u64 { self.journal.lock().unwrap().seq }
    /// The mode the running process of a bot's chat was started in (bots.rs).
    pub(crate) fn bot_mode(&self) -> Option<crate::bots::Mode> { *self.bot_mode.lock().unwrap() }
    /// As a start sets it (tests).
    #[cfg(test)]
    pub(crate) fn set_bot_mode(&self, v: Option<crate::bots::Mode>) { *self.bot_mode.lock().unwrap() = v; }
    /// What the running process of a bot's chat was started with (bots.rs `started`).
    pub(crate) fn bot_launch(&self) -> Option<Value> { self.bot_launch.lock().unwrap().clone() }
    pub(crate) fn set_bot_launch(&self, record: Option<Value>, at: u64) { *self.bot_launch.lock().unwrap() = record; self.bot_started.store(at, Ordering::Relaxed); }
    pub(crate) fn bot_started_at(&self) -> u64 { self.bot_started.load(Ordering::Relaxed) }
    pub(crate) fn bot_owner_turn(&self) -> bool { self.bot_owner_turn.load(Ordering::Relaxed) }
    /// The owner's turn with the owner's own words in it: not one the owner started by choosing an option the bot wrote —
    /// what the memory takes as said by the owner (bots.rs `call`: the owner profile and the screening of a write).
    pub(crate) fn bot_owner_words(&self) -> bool { self.bot_owner_turn() && !self.bot_chose.load(Ordering::Relaxed) }
    /// The owner's answers the load gave up, with why (`lost`): taken, once.
    pub(crate) fn take_lost(&self) -> Vec<(Value, String)> { std::mem::take(&mut *self.lost.lock().unwrap()) }
    /// How the start text of a bot's chat on another engine reaches it, and the text (`bot_rules`).
    pub(crate) fn bot_rules(&self) -> Option<(&'static str, String)> { self.bot_rules.lock().unwrap().clone() }
    #[cfg(test)]
    pub(crate) fn set_bot_rules(&self, v: Option<(&'static str, String)>) { *self.bot_rules.lock().unwrap() = v; }
    /// The secret of a bot's chat on another engine, as `spawn` keeps it for `emit` (tests).
    #[cfg(test)]
    pub(crate) fn set_bot_secret(&self, v: Option<String>) { *self.bot_secret.lock().unwrap() = v; }
    /// The user's home of the bot hooks (`user_home` field): the process's own `HOME` unless the manager says another.
    pub(crate) fn user_home(&self) -> PathBuf { self.user_home.lock().unwrap().clone().unwrap_or_else(crate::bots::user_home) }
    pub(crate) fn set_user_home(&self, h: Option<PathBuf>) { *self.user_home.lock().unwrap() = h; }
    /// The conversation stands in the line for one of its bot's slots (`bot_waits`).
    pub(crate) fn bot_waits(&self) -> bool { self.bot_waits.load(Ordering::Relaxed) }
    pub(crate) fn set_bot_waits(&self, v: bool) -> bool { self.bot_waits.swap(v, Ordering::Relaxed) != v }
    /// The bot of this chat is being deleted (`bot_retired`).
    pub(crate) fn bot_retired(&self) -> bool { self.bot_retired.load(Ordering::Relaxed) }
    pub(crate) fn set_bot_retired(&self, v: bool) { self.bot_retired.store(v, Ordering::Relaxed); }
    /// The model turns of the conversation so far.
    pub(crate) fn turns(&self) -> u64 { self.usage.lock().unwrap().turns }
    /// Whether anything was said in the chat: only then has an engine that begins anew something to forget. By the messages of the journal
    /// and not by `turns`: a first turn cut short counts none, nor does a chat brought in from the engine's own records. What was said in a call by
    /// voice was said, too.
    pub(crate) fn spoken(&self) -> bool { self.journal.lock().unwrap().any(|e| matches!(e.kind, Kind::User | Kind::Assistant | Kind::Talk) && !e.is_sub()) }
    /// How many times the turn has ended (`ends`): a turn interrupted counts as one that ended well does.
    pub(crate) fn turn_ends(&self) -> u64 { self.ends.load(Ordering::SeqCst) }
    /// The fill of the context as the session knows it: the engine's own count with its categories when the app asked for
    /// it after the last answer, otherwise the size of the last answer's request against the model's window; null —
    /// nothing seen yet.
    pub(crate) fn context_fill(&self) -> Value {
        let seen = *self.ctx_seen.lock().unwrap();
        let engine = self.ctx_engine.lock().unwrap().clone();
        // the engine's count from before a compaction (`forget_fill`: its time is 0) is no count of now
        if let Some((at, r)) = engine.clone().filter(|(at, _)| *at > 0 && seen.map(|(s, _)| *at >= s).unwrap_or(true)) {
            if let Some(max) = r.get("maxTokens").and_then(|m| m.as_u64()).filter(|m| *m > 0) {
                let used = r.get("totalTokens").and_then(|t| t.as_u64()).unwrap_or(0);
                let categories: Vec<Value> = r.get("categories").and_then(|c| c.as_array()).map(|a| a.iter().map(|c| json!({ "name": c.get("name"), "tokens": c.get("tokens") })).collect()).unwrap_or_default();
                return json!({ "used": used, "window": max, "pct": r.get("percentage").and_then(|p| p.as_f64()).unwrap_or(used as f64 * 100.0 / max as f64), "compact_at": r.get("autoCompactThreshold"), "categories": categories, "source": "engine", "at": at });
            }
        }
        let Some((at, used)) = seen else { return Value::Null };
        let meta = self.meta.lock().unwrap().clone();
        let model = meta.model.clone().or_else(|| self.last_model.lock().unwrap().clone());
        let window = engine.as_ref().and_then(|(_, r)| r.get("maxTokens").and_then(|m| m.as_u64())).or(meta.context_window)
            .or_else(|| model.as_deref().map(|m| if normalize_claude_model(m).contains("[1m]") { 1_000_000 } else { 200_000 }));
        json!({ "used": used, "window": window, "pct": window.map(|w| (used as f64 * 1000.0 / w as f64).round() / 10.0), "compact_at": Value::Null, "categories": [], "source": "usage", "at": at })
    }
    /// The tokens at which the engine compacts the conversation by itself, for a window of `window` tokens. Its own number
    /// when it has said one for this window (`get_context_usage.autoCompactThreshold` — kept when the app asks, whatever
    /// the count next to it is worth by now); otherwise the CLI's rule as of 2.1: the window less the room it keeps for an
    /// answer and its reserve (`COMPACT_RESERVE`: 967,000 of a million, 167,000 of 200,000). None — the engine says its own
    /// compaction is off.
    pub(crate) fn compact_at(&self, window: u64) -> Option<u64> {
        let engine = self.ctx_engine.lock().unwrap().clone();
        if let Some((_, r)) = engine.filter(|(_, r)| r.get("maxTokens").and_then(|m| m.as_u64()) == Some(window)) {
            if r.get("isAutoCompactEnabled").and_then(|e| e.as_bool()) == Some(false) { return None }
            if let Some(at) = r.get("autoCompactThreshold").and_then(|t| t.as_u64()).filter(|t| *t > 0 && *t <= window) { return Some(at) }
        }
        Some(window.saturating_sub(COMPACT_RESERVE)).filter(|at| *at > 0)
    }
    /// What the engine has said of where it compacts: its window, its threshold, whether it compacts by itself at all.
    /// None — it has not been asked or has not answered.
    pub(crate) fn compact_known(&self) -> Option<(u64, Option<u64>, Option<bool>)> {
        let engine = self.ctx_engine.lock().unwrap().clone();
        engine.and_then(|(_, r)| Some((r.get("maxTokens")?.as_u64()?, r.get("autoCompactThreshold").and_then(|t| t.as_u64()), r.get("isAutoCompactEnabled").and_then(|e| e.as_bool()))))
    }
    #[cfg(test)]
    pub(crate) fn set_ctx_engine(&self, r: Option<Value>) { *self.ctx_engine.lock().unwrap() = r.map(|r| (now_ms(), r)); }
    /// The conversation was compacted: what was known of how full its context is, is known no more. The engine's answer
    /// is kept for its window and its threshold (`compact_at`), marked as no count of now.
    pub(crate) fn forget_fill(&self) {
        *self.ctx_seen.lock().unwrap() = None;
        if let Some((at, _)) = self.ctx_engine.lock().unwrap().as_mut() { *at = 0; }
    }
    /// Background tasks of the engine still running (background Bash, a subagent …). Every task the process names, as it
    /// always was — a subagent's own commands too: the bots' rules (their rest, a worker at work, what a bot is told of a
    /// conversation) read it, and keep what they had; the list's `background` counts the top-level work only.
    pub(crate) fn tasks_running(&self) -> usize { self.tasks.lock().unwrap().len() }
    /// Messages waiting in the queue.
    pub(crate) fn queue_len(&self) -> usize { self.queue.lock().unwrap().len() }
    /// The owner's stop holds the queue (`Meta::queue_paused`).
    pub(crate) fn queue_paused(&self) -> bool { self.queue_hold.load(Ordering::SeqCst) }
    /// The owner's pause of the queue set or taken off — in memory for `drain_now`, in the record for a restart and for the
    /// apps (`Info` carries the record). Whether it changed.
    pub(crate) fn set_queue_paused(&self, on: bool) -> bool {
        if self.queue_hold.swap(on, Ordering::SeqCst) == on { return false }
        self.meta.lock().unwrap().queue_paused = on;
        self.save_meta();
        crate::hub::touch();
        true
    }
    /// The owner's pause of the queue is over: what waits goes as after any turn — at once when the conversation is at rest.
    /// Whether there was one.
    fn unpause_queue(self: &Arc<Self>) -> bool {
        if !self.set_queue_paused(false) { return false }
        if self.status() == Status::Idle && self.pending.lock().unwrap().is_empty() { self.drain_queue(); }
        // (a chat that is to change its engine goes with what waited, without a process too: enginemove.rs)
        crate::enginemove::go(self, true);
        true
    }
    /// What waits at the head of the queue: None — nothing; otherwise a message, with the kind of the bot's event it is
    /// (`bot_event.type`) when it is one.
    pub(crate) fn queue_next(&self) -> Option<Option<String>> { self.queue.lock().unwrap().first().map(|i| i.pointer("/bot_event/type").and_then(|t| t.as_str()).map(str::to_string)) }
    /// Whether a message of the bot `bot` (`from_bot`) waits in the queue (botconv.rs: one at a time per conversation).
    pub(crate) fn queued_from(&self, bot: &str) -> bool { self.queue.lock().unwrap().iter().any(|i| i.pointer("/from_bot/id").and_then(|x| x.as_str()) == Some(bot)) }
    /// The marks of what waits in the queue, in order (`marks_of`; Null — the owner's message): what the budget of a bot's
    /// conversation holds is told by them (botwaits.rs).
    pub(crate) fn queue_marks(&self) -> Vec<Value> { self.queue.lock().unwrap().iter().map(marks_of).collect() }
    /// … each with the permanent id it goes under (`qid`): a continuation after a cut by the limit is told by it (botlimit.rs);
    /// and with the moment of its word (`word_at`): what "Stop everything" holds of the owner's word is told by it
    /// (botpause.rs).
    pub(crate) fn queue_keyed(&self) -> Vec<(Value, Option<String>, Option<u64>)> { self.queue.lock().unwrap().iter().map(|i| (marks_of(i), i.get("qid").and_then(|q| q.as_str()).map(str::to_string), word_at(i))).collect() }
    /// The bot whose message the turn in progress answers (`answering`).
    pub(crate) fn answering(&self) -> Option<String> { self.answering.lock().unwrap().clone() }
    /// The message of `bot` did not get to the engine: the turn answers nothing of it.
    fn answering_failed(&self, bot: Option<&str>) {
        let mut a = self.answering.lock().unwrap();
        if bot.is_some() && a.as_deref() == bot { *a = None; }
    }
    #[cfg(test)]
    pub(crate) fn set_answering(&self, bot: Option<&str>) { *self.answering.lock().unwrap() = bot.map(str::to_string); }
    /// The turn in progress answers the event "the context is nearly full" (`bot_flush`).
    pub(crate) fn set_bot_flush(&self, v: Option<(u64, u64)>) { *self.bot_flush.lock().unwrap() = v; }
    pub(crate) fn take_bot_flush(&self) -> Option<(u64, u64)> { self.bot_flush.lock().unwrap().take() }

    /// The last thing the main agent said — the text of its last message that has any, the tail of at most `max`
    /// characters. A bot reads its workers by it (bots.rs); the journal is read from its end, one line at a time.
    pub(crate) fn last_said(&self, max: usize) -> String {
        let read = self.journal_read(|j| j.pick(|e| e.kind == Kind::Assistant && !e.is_sub()), |lines| {
            let mut said = String::new();
            lines.each_rev(|_, e| {
                if e.get("local").and_then(|l| l.as_bool()) == Some(true) { return true }
                let t = event_text(&e);
                if t.trim().is_empty() { true } else { said = t; false }
            })?;
            Ok(said)
        });
        crate::bots::tail(self.or_nothing(read).trim(), max)
    }

    /// The newest messages of the main conversation — the user's and the agent's, not a subagent's — oldest first: at most
    /// `n` lines of the journal and `max_bytes` of it, a line over `line_max` left out unread (journal.rs `pick_last`). A
    /// bot reads the workspace's conversations by it (botconv.rs); what it gets is bounded whatever the journal's size.
    pub(crate) fn recent_messages(&self, n: usize, max_bytes: u64, line_max: u32) -> Recent {
        let want = |e: &crate::journal::Entry| matches!(e.kind, Kind::User | Kind::Assistant) && !e.is_sub();
        let total = self.journal.lock().unwrap().count(want);
        let (messages, bytes, lines) = self.or_nothing(self.journal_read(|j| j.pick_last(want, n, max_bytes, line_max), |l| Ok((l.values()?, l.bytes(), l.len()))));
        Recent { messages, bytes, earlier: total > lines }
    }

    /// When the conversation was last active, in ms: its last journal event, or its creation.
    pub(crate) fn active_ms(&self) -> u64 {
        let created = self.meta.lock().unwrap().created_at * 1000;
        self.journal.lock().unwrap().summary().last_ts.unwrap_or(0).max(created)
    }

    pub(crate) fn emit(&self, ev: Value) -> Value { self.emit_as(ev, false) }
    /// The line of the feed about status `s` — with the number of the answer it ends, when it ends one (`answer`).
    fn status_line(&self, s: Status) { self.emit_as(json!({ "kind": "status", "status": s }), self.answer.swap(false, Ordering::SeqCst)); }
    /// (`answer`: the line ends one, and carries the count of them — journal.rs `append_answer`)
    fn emit_as(&self, ev: Value, answer: bool) -> Value {
        // a bot's chat on another engine: what its engine prints of the channel secret is not kept (bots.rs `scrub`)
        let secret = self.bot_secret.lock().unwrap().clone();
        let ev = crate::bots::scrub(ev, secret.as_deref());
        // a bot's worker: where its work stands (botprogress.rs) — read on under the journal's lock, so that the events
        // come to it in the journal's order, whichever task writes the next one
        let ev = {
            let mut j = self.journal.lock().unwrap();
            let ev = if answer { j.append_answer(ev) } else { j.append(ev) };
            #[cfg(test)] crate::botprogress::held(self, &ev);
            crate::botprogress::on_event(self, &ev);
            ev
        };
        // the engine's own count of the money goes on from where this line says — here as in the totals a load reads back
        // from the journal (`Totals::note`)
        if let Some(from) = count_from(&ev) { *self.last_total_cost.lock().unwrap() = from; }
        let _ = self.events.send(ev.clone());
        crate::hub::touch();
        crate::voicecall::emitted(self, &ev);
        ev
    }

    /// Live text: reset at the start of a turn and after a finished message — clients clear the live bubble and
    /// the buffer.
    pub(crate) fn live_reset(&self) {
        { let mut l = self.live.lock().unwrap(); l.buf.clear(); l.gen += 1; }
        let _ = self.events.send(json!({ "kind": "delta", "reset": true, "live": true }));
    }
    /// A chunk of answer text: send at once if ≥ 60 ms passed since the last send, otherwise accumulate and flush the
    /// tail after 80 ms.
    pub(crate) fn live_push(self: &Arc<Self>, text: &str) {
        if text.is_empty() { return }
        let (flush_now, gen) = { let mut l = self.live.lock().unwrap(); l.buf.push_str(text); let now = now_ms(); if now.saturating_sub(l.last_ms) >= 60 { l.last_ms = now; (true, l.gen) } else { (false, l.gen) } };
        if flush_now { self.live_flush(); return }
        let me = self.clone();
        tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_millis(80)).await; if me.live.lock().unwrap().gen == gen { me.live_flush(); } });
    }
    fn live_flush(&self) {
        // a bot's chat on another engine: the channel secret is masked in the live text too, and a tail that may be the start
        // of it waits for the next chunk (dropped with the buffer when the message ends: the message itself comes masked)
        let secret = self.bot_secret.lock().unwrap().clone();
        let text = { let mut l = self.live.lock().unwrap(); l.last_ms = now_ms(); let all = std::mem::take(&mut l.buf); match secret.as_deref() { Some(sec) => { let (out, held) = crate::bots::live_masked(&all, sec); l.buf = held; out } None => all } };
        if !text.is_empty() { let _ = self.events.send(json!({ "kind": "delta", "text": text, "live": true })); }
    }

    /// The `[1m]` tag for families with a native 1M — only where the 1M window really exists: through the API (gate:
    /// ANTHROPIC_BASE_URL, or a key) — always (verified on a live server); with a subscription (first-party OAuth) — only if
    /// the CLI's own catalog (the workspace's `claude-init.json`) contains a 1M variant for this family (Fable — yes, Opus
    /// and Sonnet — no).
    pub(crate) fn claude_model_for(&self, id: &str) -> String {
        let n = normalize_claude_model(id);
        if n == id.trim() { return n }
        let env = crate::codex::effective_env(&self.meta.lock().unwrap());
        if env.contains_key("ANTHROPIC_BASE_URL") || env.contains_key("ANTHROPIC_API_KEY") || env.contains_key("ANTHROPIC_AUTH_TOKEN") { return n }
        let listed: Vec<Value> = self.dir.parent().and_then(|p| std::fs::read(p.join("claude-init.json")).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|r| r.get("models").and_then(|m| m.as_array()).cloned()).unwrap_or_default();
        if claude_1m_listed(&listed, id) { n } else { id.trim().to_string() }
    }

    pub(crate) fn set_status(&self, s: Status) { self.swap_status(s); }
    /// Idle at the end of a turn — unless the process has ended meanwhile (its end, `watch`, took the status first): then
    /// nothing is changed, and false — the end of the process has told what there is to tell (acp.rs `acp_finish_turn`).
    /// The end of the turn is the end of a turn as `swap_status` makes it (`status_step`).
    pub(crate) fn idle_unless_gone(&self) -> bool {
        let mut gone = false;
        let moved = self.status_step(Status::Idle, || { let mut was = None; self.status.send_if_modified(|st| match *st { Status::Exited | Status::Error => { gone = true; false } Status::Idle => false, x => { was = Some(x); *st = Status::Idle; true } }); was });
        if moved.is_some() { self.status_line(Status::Idle); }
        !gone
    }
    /// Waiting for the owner's decision → at rest, and no turn has ended: the one who asked was none of the chat's own (codex.rs
    /// `codex_decided`).
    pub(crate) fn rests_again(&self) {
        if !self.status.send_if_modified(|st| { let waits = *st == Status::Waiting; if waits { *st = Status::Idle; } waits }) { return }
        crate::voicecall::agent(self, Status::Idle);
        self.emit(json!({ "kind": "status", "status": Status::Idle }));
    }
    /// … when nobody waits for an answer any more: the one who asked was a subagent left in the background, and the engine is in no turn (`answered_all`; Codex says
    /// so by itself, `codex_decided`). What waits in the queue goes, and whoever waited for the slot of the bot's the chat seemed to hold. Whether it is so.
    fn rests_without_a_turn(self: &Arc<Self>) -> bool {
        let agent = self.meta.lock().unwrap().agent.clone();
        let turn = if agent == "claude" { self.turn_begun() || self.owed() > 0 } else { !crate::engines::is_acp(&agent) || self.acp.lock().unwrap().in_turn };
        if turn || self.in_flight() > 0 { return false }
        self.rests_again();
        self.drain_queue();
        true
    }
    /// The status moved by `step` toward `s` — the status `step` gives back is the one it replaced, None: it did not move —, and the end
    /// of a turn that tells: one place for `swap_status` and `idle_unless_gone`, which ends a turn of an engine of ACP (acp.rs
    /// `acp_finish_turn`, 2). A status that ends a turn — idle, exited, error —: what began the turn began nothing after it
    /// (`quiet_may`, taken off before the status moves: a turn claimed at once keeps its own); the status moved to it, the count of the
    /// turns ended (`ends`) and of the ones that did not end quietly (`loud_ends`: a turn ran — a process at rest or starting that stops
    /// ends none; whether it was quiet is read before the status moves, as a turn begun at once clears it).
    fn status_step(&self, s: Status, step: impl FnOnce() -> Option<Status>) -> Option<Status> { self.status_step_of(s, step, true) }
    /// (`own`: the turn that ends is the one that runs; an end told late, `turn_passed`, leaves the messages of the host's inbox with the turn they are in)
    fn status_step_of(&self, s: Status, step: impl FnOnce() -> Option<Status>, own: bool) -> Option<Status> {
        let ends = matches!(s, Status::Idle | Status::Exited | Status::Error);
        if ends { self.quiet_may.store(false, Ordering::Relaxed); }
        let quiet = self.quiet_turn.load(Ordering::Relaxed);
        // (a turn whose end is told to nobody — a run of a job whose result goes nowhere: taken off before the status moves, as `quiet_may`)
        let untold = ends && self.untold_may.swap(false, Ordering::Relaxed);
        let failed = if ends { self.turn_failed.lock().unwrap().take() } else { None };
        // (… nor is there an answer in a turn the owner stops with its process: `stop`)
        let no_answer = ends && self.no_answer.swap(false, Ordering::SeqCst) || self.stopping() || self.stop_asked.load(Ordering::Relaxed);
        let was = step()?;
        if s == Status::Idle { self.start_told.store(false, Ordering::SeqCst); }
        if ends && was != s {
            self.ends.fetch_add(1, Ordering::SeqCst);
            let fell = (was, s) == (Status::Starting, Status::Error) && !self.start_told.swap(true, Ordering::SeqCst);
            if fell || matches!(was, Status::Working | Status::Waiting) && !quiet && !untold && !no_answer { self.answer.store(true, Ordering::SeqCst); }
            if matches!(was, Status::Working | Status::Waiting) && !quiet && !untold { *self.failed.lock().unwrap() = failed; self.loud_ends.fetch_add(1, Ordering::SeqCst); }
            // a turn that ended without a `result` — stopped, its conversation closed in the middle of it, the process gone —: the messages of the
            // host's inbox it had say so (a `result` has said it already: none are left). Not the ones of a turn the limit cut: its process may
            // stop in the pause, and its continuation ends them — they wait apart (`cut_ending`) (… of a room: one whose process has gone by itself
            // failed, and nobody stopped it; one still on its way to the engine has had no turn: the claim is given back, and it goes again —
            // botroom.rs)
            if own && matches!(was, Status::Working | Status::Waiting) { self.end_inbox_cut(s); }
        }
        Some(was)
    }
    /// The turn has ended without a `result`, its status `s` now (`status_step`).
    fn end_inbox_cut(&self, s: Status) {
        let fell = crate::botroom::fell(self);
        self.end_inbox(if s == Status::Error || fell { "error" } else { "stopped" }, fell.then_some(crate::botroom::FELL.now()), None);
    }
    /// The turn has ended — its `result` (`record_result_with`), or its process gone in the middle of it (`status_step`): the messages
    /// of the host's inbox it had say how (`how`, botinbox.rs `TURNS`), with the start of its last message (`text`). Taken out of the
    /// conversation and written in one hold of the ledgers, under which a question of the host looks for them (botinbox.rs `look`);
    /// none — no hold taken.
    fn end_inbox(&self, how: &'static str, text: Option<&str>, result: Option<u64>) {
        if self.ending.lock().unwrap().is_empty() { return }
        let held = crate::botinbox::hold();
        let items = { let f = self.flight.lock().unwrap(); let mut e = self.ending.lock().unwrap(); let (stay, go): (Vec<Value>, Vec<Value>) = std::mem::take(&mut *e).into_iter().partition(|i| result.is_none() && crate::botinbox::of_a_room(i) && f.iter().any(|x| x.get("id") == i.get("id"))); *e = stay; go };
        if !items.is_empty() { crate::botinbox::ended(&held, self, &items, how, text, result); }
        // (a turn of a room that is told as over is not given again by an adapter that starts anew: the room has gone on without it; nor is the request it did not
        // answer repeated when the limit cuts what comes after it — a turn Claude Code has begun by itself: `queue_retry`)
        let told = |h: &Value| crate::botinbox::of_a_room(h) && items.iter().any(|i| i.get("id") == h.get("id"));
        if result.is_none() && { let mut h = self.handed.lock().unwrap(); let n = h.len(); h.retain(|i| !told(i)); h.len() != n } { self.queue_save(); }
        if how != "answered" && items.iter().any(crate::botinbox::of_a_room) { self.never_repeat(); }
    }
    /// The messages of the host's inbox a turn the limit cut has left waiting for its continuation: taken, for nothing goes on any more (botroom.rs `stop`).
    pub(crate) fn take_cut_ending(&self) -> Vec<Value> { std::mem::take(&mut *self.cut_ending.lock().unwrap()) }
    /// Whether the turn of the message under the permanent id `key` was cut by the limit and waits for its continuation (`ending_holds`, of these alone).
    pub(crate) fn cut_holds(&self, key: &str) -> bool { self.cut_ending.lock().unwrap().iter().any(|i| i.get("qid").and_then(|q| q.as_str()) == Some(key)) }
    /// Whether a subagent of the conversation's own agent works (`top_agent`) — within its turn, or left in the background.
    pub(crate) fn has_agents(&self) -> bool { self.tasks.lock().unwrap().values().any(top_agent) }
    /// The ids of what waits in the queue, in order — and the permanent ones, of what has one.
    pub(crate) fn queue_ids(&self) -> Vec<String> { self.queue_of("id") }
    /// The words of what waits in the queue or is on its way out of it (tests).
    #[cfg(test)]
    pub(crate) fn queue_marks_texts(&self) -> Vec<String> { let f = self.flight.lock().unwrap(); let q = self.queue.lock().unwrap(); f.iter().chain(q.iter()).map(event_text).collect() }
    pub(crate) fn queue_keys(&self) -> Vec<String> { self.queue_of("qid") }
    fn queue_of(&self, what: &str) -> Vec<String> { self.queue.lock().unwrap().iter().filter_map(|i| i.get(what).and_then(|x| x.as_str()).map(str::to_string)).collect() }
    /// Whether the turn of a message of the host's inbox under the permanent id `key` has not ended yet (`ending`, `cut_ending` — both in
    /// one hold: a continuation that takes the ones of a cut turn is never between them).
    pub(crate) fn ending_holds(&self, key: &str) -> bool {
        let e = self.ending.lock().unwrap();
        let c = self.cut_ending.lock().unwrap();
        e.iter().chain(c.iter()).any(|i| i.get("qid").and_then(|q| q.as_str()) == Some(key))
    }
    /// The turn a message of the queue is to begin holds it for its end before its engine has it (`drain_now`, under the locks it leaves the
    /// queue under): a message of the host's inbox — and, a continuation of a turn the limit cut (botlimit.rs `continuation`), the messages
    /// that turn held (`cut_ending`). A turn that ends at once ends them; the ones taken from the cut turn are given back, for
    /// `ending_give_back`.
    fn ending_hold(&self, item: &Value) -> Vec<Value> {
        let mut e = self.ending.lock().unwrap();
        let mut c = self.cut_ending.lock().unwrap();
        let taken = if qid_of(item).is_some_and(crate::botlimit::continuation) { std::mem::take(&mut *c) } else { Vec::new() };
        e.extend(taken.iter().cloned());
        if crate::botinbox::is_inbox(item) { e.push(item.clone()); }
        taken
    }
    /// A hand-over that did not happen (`drain_now`): the message is no turn's, and what it took of a turn the limit cut waits for the
    /// continuation again.
    fn ending_give_back(&self, item: &Value, taken: Vec<Value>) {
        let mut e = self.ending.lock().unwrap();
        let mut c = self.cut_ending.lock().unwrap();
        let id = |v: &Value| v.get("id").cloned();
        e.retain(|i| id(i) != id(item) && !taken.iter().any(|t| id(t) == id(i)));
        c.extend(taken);
    }
    /// `set_status`, and the status it replaced — taken in the same step: of two that end a process's turn or start at
    /// once (its end in `watch`, a start the engine refused, the end of a turn), each knows what the other left, and only
    /// one of them tells a bot's worker's bot.
    pub(crate) fn swap_status(&self, s: Status) -> Status {
        // the process has ended: whatever its turn answered, it answers no more
        if matches!(s, Status::Exited | Status::Error) { *self.answering.lock().unwrap() = None; *self.bot_flush.lock().unwrap() = None; }
        // … and when the rule of rest stopped it, the conversation is asleep, not finished — the record says so before the
        // status does (bots.rs `rest`)
        if s == Status::Exited && self.sleeping.swap(false, Ordering::Relaxed) { self.meta.lock().unwrap().asleep = true; self.save_meta(); }
        // a turn begins: the one before it is no longer the last (`Info::quiet`); a turn over — its `result`, when it had one,
        // has taken what began it (`record_result`) — or the process gone: what began it began nothing after it (`status_step`)
        if s == Status::Working { self.quiet_turn.store(false, Ordering::Relaxed); }
        // (what begins or ends a turn may be told a moment after the process has gone — the last answer of a handshake, a stop of Antigravity's turn —: it
        // brings no chat back to life, one at rest with no process would take no message and no stop until the adapter is started anew. Only a start does.
        // A chat that never had a process — a test's — is as it is said)
        let had = self.pid.lock().unwrap().is_some();
        let was = self.status_step(s, || {
            let mut was = None;
            self.status.send_if_modified(|st| {
                if had && matches!(*st, Status::Exited | Status::Error) && matches!(s, Status::Idle | Status::Working | Status::Waiting) { return false }
                was = Some(std::mem::replace(st, s));
                true
            });
            was
        }).unwrap_or(s);
        if was != s {
            // (who talks with the chat hears at once what its agent does: voicecall.rs)
            crate::voicecall::agent(self, s);
            self.status_line(s);
            // a bot's conversation whose process is gone holds none of the bot's slots: the next in the line goes (bots.rs)
            if matches!(s, Status::Exited | Status::Error) { crate::bots::gone(self); }
            // the engine a chat has gone to is at rest for the first time: the change is over (enginemove.rs)
            if (was, s) == (Status::Starting, Status::Idle) { crate::enginemove::up(self); }
        }
        was
    }

    /// The record into `meta.json`, whole (`write_apart`: under a name of its own, synced, renamed over it): a reader —
    /// `Manager::open` above all, which leaves out a conversation whose record does not read — finds the record before or
    /// this one, never a part of it, and an end of the adapter in the middle of the write loses nothing. One write at a
    /// time, each of the record as it is when it begins. Synced: the record is written at the turns of a conversation's
    /// life — its process started or ended, a turn's init, a limit, its model, mode, name or account changed —, not at
    /// every event of its engine.
    pub(crate) fn save_meta(&self) {
        let _one = self.meta_write.lock().unwrap_or_else(|e| e.into_inner());
        let m = self.meta.lock().unwrap().clone();
        if let Err(e) = write_apart(&self.dir.join("meta.json"), &serde_json::to_vec_pretty(&m).unwrap_or_default()) { tracing::warn!("session {}: the chat's record (meta.json) was not written: {e}", self.short_id()); }
    }

    /// A message that may start a turn, written under the lock of the input: a session at rest is claimed for the turn there
    /// (Idle → Working), so of two messages at once only one starts it, and a bot's chat learns from that one whether the
    /// turn is the owner's (`owner`). A message into a turn that runs leaves the turn as it is — unless it is not the
    /// owner's (a worker's event, another bot's message): from then on the turn works with words that are not the owner's,
    /// and it is the owner's no more. A write that fails gives the claim back. True — the message began the turn.
    pub(crate) async fn write_turn(&self, v: &Value, owner: bool) -> Result<bool> { self.write_turn_by(v, &Word { owner, ..Default::default() }).await }
    /// `write_turn` of a message that is more than the owner's or not (`Word`).
    pub(crate) async fn write_turn_by(&self, v: &Value, word: &Word) -> Result<bool> {
        let mut g = self.input().await;
        // a process on its way out takes no message: written to it, the message would be lost with it (`stop`, and the
        // rule of rest, which decides under this lock: `put_to_sleep_if`)
        if self.stopping() { return Err(InputGone(said!("the agent's process is stopping").into()).into()) }
        let starts = self.claim_locked(word);
        let wrote = async {
            let stdin = g.as_mut().ok_or_else(|| InputGone(said!("the agent's process is not running").into()))?;
            let mut line = serde_json::to_vec(v)?;
            line.push(b'\n');
            stdin.write_all(&line).await.map_err(|e| InputGone(e.to_string()))?;
            stdin.flush().await.map_err(|e| InputGone(e.to_string()))?;
            Ok::<(), anyhow::Error>(())
        }.await;
        if wrote.is_err() && starts { self.set_status(Status::Idle); self.bot_owner_turn.store(false, Ordering::Relaxed); }
        // the engine has it, under the same lock: an answer is owed from now on (`owed`)
        if wrote.is_ok() { *self.owed.lock().unwrap() += 1; }
        wrote.map(|_| starts)
    }
    /// The claim itself (the input's lock held): true — this message starts the turn. A message that is not the owner's written
    /// into a running turn takes the owner's flag off it for the rest of the turn; the owner's choice of an option the bot
    /// offered (`chose`) leaves the turn the owner's and takes the owner's words out of it. A turn an event whose turn may end
    /// quietly begins (`quiet`) may end quietly (`record_result`); a message of another kind written into it — the owner's,
    /// another bot's — takes that off. So with a turn whose end is told to nobody (`untold`): a message without the mark
    /// written into it makes it told as every turn. What it owes the owner — botasked.rs.
    fn claim_locked(&self, word: &Word) -> bool {
        let &Word { owner, chose, quiet, untold, ref owed, goes_on, ref heard } = word;
        crate::voicecall::claimed(self, self.status() == Status::Idle, heard);
        if self.status() != Status::Idle {
            crate::botasked::joins(self, owner, owed);
            if !owner { self.bot_owner_turn.store(false, Ordering::Relaxed); } else if chose { self.bot_chose.store(true, Ordering::Relaxed); }
            if !quiet { self.quiet_may.store(false, Ordering::Relaxed); }
            if !untold { self.untold_may.store(false, Ordering::Relaxed); }
            return false
        }
        self.set_status(Status::Working);
        self.bot_owner_turn.store(owner, Ordering::Relaxed);
        self.bot_chose.store(owner && chose, Ordering::Relaxed);
        self.quiet_may.store(quiet, Ordering::Relaxed);
        self.untold_may.store(untold, Ordering::Relaxed);
        crate::botasked::begins(self, owner, owed, goes_on);
        // (a stop asked of the turn before is not this one's)
        self.stop_asked.store(false, Ordering::Relaxed);
        true
    }
    /// A stand-in for an engine's input (tests): `cat`, reading what is written to the session into nowhere — no engine
    /// runs, and nothing is written anywhere. The child goes with the handle.
    #[cfg(test)]
    pub(crate) async fn fake_input(&self) -> tokio::process::Child {
        let mut c = tokio::process::Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).spawn().unwrap();
        *self.input().await = c.stdin.take();
        c
    }
    /// `fake_input` whose other end the test reads (tests): what the session writes to its engine comes out of the child's
    /// stdout, line by line — a stand-in engine answers it in the test itself. No engine runs.
    #[cfg(test)]
    pub(crate) async fn capture_input(&self) -> tokio::process::Child {
        let mut c = tokio::process::Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().unwrap();
        *self.input().await = c.stdin.take();
        c
    }
    /// The claim alone, under the lock of the input, as `write_turn` makes it: for an engine that takes its message by a
    /// request of its own protocol (`prompt_as`), before the request leaves — of two messages at once only one starts the
    /// turn, and one that is not the owner's takes the owner's flag off it whichever came first.
    pub(crate) async fn claim_turn(&self, owner: bool) -> bool { self.claim_turn_by(&Word { owner, ..Default::default() }).await }
    pub(crate) async fn claim_turn_by(&self, word: &Word) -> bool { let _g = self.input().await; self.claim_locked(word) }
    /// The input held, as a write in progress holds it (tests).
    #[cfg(test)]
    pub(crate) async fn hold_input(&self) -> tokio::sync::MutexGuard<'_, Option<tokio::process::ChildStdin>> { self.input().await }

    /// The engine's input, waited for in its line: its lock is fair — whoever began to wait first has it first.
    #[cfg(not(test))]
    async fn input(&self) -> tokio::sync::MutexGuard<'_, Option<tokio::process::ChildStdin>> { self.stdin.lock().await }
    /// The same in tests, which count every wait that had to begin there (`at_input`) once it is in the line: a test that
    /// stands at the input behind a message knows it is behind it, rather than hoping a pause was long enough (a message
    /// to a bot's conversation looks for its note off the async thread, up to 1.5 s, between its slot and the input).
    #[cfg(test)]
    async fn input(&self) -> tokio::sync::MutexGuard<'_, Option<tokio::process::ChildStdin>> {
        use std::future::Future;
        let mut lock = std::pin::pin!(self.stdin.lock());
        let mut counted = false;
        std::future::poll_fn(|cx| {
            let p = lock.as_mut().poll(cx);
            if p.is_pending() && !counted { counted = true; self.at_input.fetch_add(1, Ordering::SeqCst); }
            p
        }).await
    }
    /// How many have begun to wait at the engine's input (tests, `input`).
    #[cfg(test)]
    pub(crate) fn at_input(&self) -> usize { self.at_input.load(Ordering::SeqCst) }

    pub(crate) async fn write(&self, v: &Value) -> Result<()> { self.write_if(v, || true).await.map(|_| ()) }
    /// `write` of what may be out of place once the engine's input is ours (`still`); whether it was written.
    pub(crate) async fn write_if(&self, v: &Value, still: impl FnOnce() -> bool) -> Result<bool> {
        let mut g = self.input().await;
        if !still() { return Ok(false) }
        // nothing is written to a process on its way out (`write_turn`)
        if self.stopping() { return Err(InputGone(said!("the agent's process is stopping").into()).into()) }
        let stdin = g.as_mut().ok_or_else(|| InputGone(said!("the agent's process is not running").into()))?;
        let mut line = serde_json::to_vec(v)?;
        line.push(b'\n');
        stdin.write_all(&line).await.map_err(|e| InputGone(e.to_string()))?;
        stdin.flush().await.map_err(|e| InputGone(e.to_string()))?;
        Ok(true)
    }

    /// Every start of the chat's process: the engine chosen for the chat takes it over first, when a message waits for that (enginemove.rs
    /// `before_start`); one that then cannot be started is told to the owner with the way back.
    pub(crate) async fn spawn(self: &Arc<Self>, resume: bool) -> Result<()> {
        let resume = crate::enginemove::before_start(self, resume).await?;
        self.start_process(resume).await.inspect_err(|e| crate::enginemove::start_failed(self, &format!("{e:#}")))
    }

    /// Start the provider process. Claude: an interactive login shell (PATH to the CLI and the gate env from profile.d and
    /// bash.bashrc), inside it `claude -p` with stream-json both ways and permissions over stdio.
    async fn start_process(self: &Arc<Self>, resume: bool) -> Result<()> {
        // a conversation of a retired engine (engines.rs `RETIRED`) is read, never run: every way to a process ends here
        self.not_retired()?;
        // the owner's new sign-in that waited for this start goes into the record first (botaccount.rs)
        crate::botaccount::before_start(self);
        // a bot's worker: where its work stands is known from its start on (botprogress.rs)
        crate::botprogress::before_start(self).await;
        // a bot's worker in a copy of the repository of the bot's commits under the identity git finds, looked at anew at
        // every start — and where it finds none, as the bot (botcopies.rs `signature`): in its process's environment
        let at_start = self.meta.lock().unwrap().clone();
        let signed = crate::botcopies::signature(&at_start, &self.user_home()).await;
        #[cfg(test)]
        { let stand_in = self.stand_in.lock().unwrap().clone(); if let Some((cmd, ms)) = stand_in { return self.spawn_stand_in(&cmd, ms, &signed, resume).await } }
        // the engine's own record of the chat is brought to where this process looks for it, before the reconciliation below reads it
        // there. Claude Code resumes only what is there: a conversation whose record is nowhere begins anew under the same id
        let brought = if resume { self.bring_record().await } else { None };
        let anew = brought.as_ref().is_some_and(|b| self.begins_anew(b));
        let resume = resume && !anew;
        // … and one that has run under another sign-in is let go on by the CLI's own word for it, where the CLI knows the word
        // (`CLAUDE_NO_ACCOUNT_DIALOG` says the same to one that does not)
        let switched = resume && self.may_switch(brought.as_ref()) && crate::bots::cli_flags().await.account_switch;
        // a turn from the TUI or terminal between our processes — into the journal before start, otherwise
        // the mark would cover it
        if resume { let n = self.sync_transcript(); if n > 0 { tracing::info!("session {}: events picked up from the provider's journal: {n}", &self.id()[..8]); } }
        let meta = self.meta.lock().unwrap().clone();
        let is_codex = meta.agent == "codex";
        let is_acp = crate::engines::is_acp(&meta.agent);
        let is_agy = crate::engines::is_agy(&meta.agent);
        if meta.agent != "claude" && !is_codex && !is_acp && !is_agy {
            bail!(said!("the agent {} is not supported yet (there are: {})", meta.agent, crate::engines::ENGINES.iter().map(|e| e.id).collect::<Vec<_>>().join(", ")));
        }
        // a bot's own conversation on another engine (bots.rs `launch_engine`): set up before the engine's arguments, which
        // carry the mode a full bot runs in; a dispatcher does not start here, and the journal says why
        let engine_bot = if (is_codex || is_acp || is_agy) && meta.bot.as_ref().map(|b| b.is_chat()).unwrap_or(false) {
            match crate::bots::launch_engine(self, &meta) { Ok(l) => Some(l), Err(e) => { self.note(&e); bail!("{e}") } }
        } else { None };
        *self.bot_rules.lock().unwrap() = engine_bot.as_ref().and_then(|b| b.delivery.map(|d| (d, b.prompt.clone())));
        let mut meta = meta;
        if let Some(p) = engine_bot.as_ref().and_then(|b| b.permission_mode.clone()) { meta.permission_mode = Some(p); }
        // ACP engine: command from the catalog; pi gets the gate provider in models.json, Oh My Pi in models.yml with the
        // model as a flag
        let mut acp_env: Vec<(String, String)> = Vec::new();
        // variables taken out of the engine's environment besides the account's own (DeepSeek Harness: dsh.rs `start_env`)
        let mut acp_unset: Vec<String> = Vec::new();
        // where the engine's process starts when that is not the conversation's directory (DeepSeek Harness: its home —
        // dsh.rs `Launch::cwd`; the conversation's directory is given to it as the session's)
        let mut start_dir: Option<PathBuf> = None;
        let mut acp_args: Vec<String> = Vec::new();
        if is_acp {
            let engine = crate::engines::get(&meta.agent).unwrap();
            acp_args = engine.acp.iter().map(|s| s.to_string()).collect();
            let env = crate::codex::effective_env(&meta);
            if crate::dsh::is(engine.id) {
                // DeepSeek Harness: its route — a DeepSeek key of the account, else the gate —, the model of the start and an
                // overlay that closes every channel of its own out (dsh.rs `prepare`); the gate's catalog is asked for only on
                // that route
                self.acp.lock().unwrap().start_said = None;
                let ids = if matches!(crate::dsh::route(&env), crate::dsh::Route::Gate(_)) { crate::codex::gate_model_ids(&env).await } else { Vec::new() };
                let launch = match crate::dsh::prepare(meta.model.as_deref(), &env, &ids, self.dir(), &self.user_home()) { Ok(l) => l, Err(e) => { self.note(&format!("{e:#}")); return Err(e) } };
                for n in &launch.notes { self.note(n); }
                // (the names only: an account's variable may be a secret)
                let overruled = crate::dsh::overruled(&meta.env, &launch);
                if !overruled.is_empty() { self.note(&t!("the account's variables have no effect — for DeepSeek Harness the platform sets them itself: {}", overruled.join(", "))); }
                if meta.model.as_deref() != Some(launch.model.as_str()) { self.meta.lock().unwrap().model = Some(launch.model.clone()); self.save_meta(); }
                acp_args = launch.args;
                acp_env.extend(launch.env);
                acp_unset = launch.unset;
                start_dir = Some(launch.cwd);
            } else if engine.id == "pi" {
                let default = crate::acp::pi_ensure_gate(&env).await;
                if meta.model.is_none() { if let Some(d) = default { self.meta.lock().unwrap().model = Some(d); self.save_meta(); } }
            } else if engine.id == "omp" {
                // Oh My Pi: the gate provider in models.json, the model as a flag before the acp subcommand (omp does not read
                // config.json)
                let default = crate::acp::omp_ensure_gate(&env).await;
                let mut model = meta.model.clone();
                if model.is_none() { if let Some(d) = default { model = Some(d.clone()); self.meta.lock().unwrap().model = Some(d); self.save_meta(); } }
                if let Some(m) = &model { let v = if m.contains('/') { m.clone() } else { format!("agentverse-gate/{m}") }; acp_args = vec!["omp".into(), "--model".into(), v, "acp".into()]; }
            } else if engine.id == "antigravity" {
                // through the gate (agy's Gemini API key mode): the modelProvider setting, the gate address in the
                // environment, the default model — the best Gemini from the gate catalog, model ids under
                // gemini-api://
                let gate = crate::acp::antigravity_ensure_gate(&env);
                acp_env.extend(crate::acp::antigravity_env(&env));
                let mut model = meta.model.clone();
                if model.is_none() && gate {
                    model = crate::acp::pick_gemini_model(&crate::codex::gate_model_ids(&env).await);
                    if let Some(m) = &model { self.meta.lock().unwrap().model = Some(m.clone()); self.save_meta(); }
                }
                acp_args.extend(crate::acp::antigravity_args(model.as_deref(), meta.effort.as_deref(), meta.permission_mode.as_deref(), gate));
            }
        }
        // Antigravity (agy.rs): its own stream-json process; through the gate — Gemini API key mode, model
        // gemini-api://<id>, the default model — the best Gemini from the gate catalog; resume — --conversation
        if is_agy {
            let env = crate::codex::effective_env(&meta);
            let gate = crate::acp::antigravity_ensure_gate(&env);
            acp_env.extend(crate::acp::antigravity_env(&env));
            let mut model = meta.model.clone();
            // the gate catalog: the default model, and the model menu of the workspace's Antigravity conversations — of the
            // stopped ones too (`caps`); asked for when the session has no model yet or the workspace's copy has aged
            let ids = if gate && (model.is_none() || self.gate_models_stale()) { crate::codex::gate_model_ids(&env).await } else { Vec::new() };
            if !ids.is_empty() { if let Some(parent) = self.dir.parent() { let _ = std::fs::write(parent.join(GATE_MODELS), serde_json::to_vec(&ids).unwrap_or_default()); } }
            if model.is_none() && gate {
                model = crate::acp::pick_gemini_model(&ids);
                if let Some(m) = &model { self.meta.lock().unwrap().model = Some(m.clone()); self.save_meta(); }
            }
            // native mode (Google account): the account's HOME in the session environment, the models are its own (`agy
            // models` under that HOME)
            let native_models = if gate { Vec::new() } else { crate::agy::native_models(meta.env.get("HOME").map(String::as_str)).await };
            // a model this account does not have — the conversation came from the gate or from another account, or a schedule
            // agent's model was picked from the gate's list: agy would refuse it at the first turn, and nothing would move the
            // conversation on. It starts on the account's own default, and the journal says so
            if !gate { model = self.agy_model_for_account(model, &native_models); }
            let conv = if resume { self.agy_resume_conversation(&meta) } else { None };
            acp_args = crate::agy::args(model.as_deref(), meta.effort.as_deref(), meta.permission_mode.as_deref(), gate, conv.as_deref());
            // our tool rules → agy's permissions.allow/deny (read by agy at start only)
            self.agy_sync_rules();
            // nothing of the gone process is left, a retry of its that waits among it (agy.rs `agy_reset_for_start`)
            self.agy_reset_for_start(&acp_args, gate, native_models);
        }
        // a bot's chat on another engine: what the engine takes besides its own arguments (Oh My Pi: the file of the start
        // text)
        if let Some(b) = &engine_bot { acp_args.extend(b.args.iter().cloned()); }
        // a bot's own conversation (bots.rs): its prompt, its tools and — for a dispatcher — the tools it is not given; what
        // could not be set up is said in the journal before the start
        let bot = if is_codex || is_acp || is_agy { engine_bot } else if !meta.bot.as_ref().map(|b| b.is_chat()).unwrap_or(false) { None } else { Some(crate::bots::launch(self, &meta).await) };
        if let Some(b) = &bot { for n in &b.notes { self.note(n); } }
        // Claude and Codex keep the MCP list per config directory: the workspace's servers go into this session's profile (an
        // account's directory may have appeared after the list was saved) — three `stat`s when nothing changed
        // (… and pi's into its own file: mcp.rs `write_pi`)
        if meta.agent == "pi" { crate::mcp::ensure_for_session("pi", crate::codex::effective_env(&meta).get("PI_CODING_AGENT_DIR").map(String::as_str)).await; }
        if !is_acp && !is_agy { let env = crate::codex::effective_env(&meta); if is_codex { crate::mcp::ensure_for_session("codex", env.get("CODEX_HOME").map(String::as_str)).await; } else { crate::mcp::ensure_for_session("claude", env.get("CLAUDE_CONFIG_DIR").map(String::as_str)).await; } }
        // a conversation by voice asked for this start: the process is one an editor starts, behind the filter (voicecall.rs)
        let call = if meta.agent == "claude" { crate::voicecall::launch(self).await? } else { None };
        if let Some(c) = &call { acp_env.extend(c.env.iter().cloned()); acp_unset.extend(c.unset.iter().cloned()); }
        // … and one that only takes another's place for a talk, or after one, goes on with what that one had been told
        let kept = if meta.agent == "claude" { crate::voicecall::carried(self) } else { None };
        // a dispatcher starts in `default` or `plan` only, whatever its record says (bots.rs `prepare` has put it right)
        let mut meta = meta;
        if let Some(p) = bot.as_ref().and_then(|b| b.permission_mode.clone()).or_else(|| kept.as_ref().and_then(|k| k.mode.clone())) { meta.permission_mode = Some(p); }
        // … and Claude Code reads the file a retelling of the chat names without a question. (One that finds none of its record, or not the last of
        // it, will owe a retelling once the process is there: `record_told`)
        if !is_acp && !is_agy && !is_codex { crate::retell::let_read(self, &mut meta, anew || brought.as_ref().is_some_and(|b| b.left.is_some())); }
        let args = if is_acp || is_agy { acp_args.clone() } else if is_codex { crate::codex::args() } else {
            let mut a = claude_args(&meta, resume, meta.model.as_ref().map(|m| self.claude_model_for(m)), bot.as_ref());
            a.splice(1..1, claude_server_settings(on_server()));
            if switched { a.insert(1, ACCOUNT_SWITCH.into()); }
            if let Some(c) = &call { a.splice(1..1, c.args.iter().cloned()); }
            if let Some(k) = &kept { a.splice(1..1, k.args()); }
            a
        };
        // account environment — via `env` after the login shell: `-u` removes the gate variables from env.sh, K=V overrides
        // them
        let mut prefix: Vec<String> = Vec::new();
        let thinking = if is_codex || is_acp || is_agy { None } else { meta.max_thinking_tokens };
        let cache_ttl = if is_codex || is_acp || is_agy { None } else { meta.cache_ttl.clone() };
        // a non-Anthropic model through the gate (gemini-*, gpt-* …): the window from the proxy catalog, otherwise the CLI treats
        // it as "unknown model" = 200k
        let ctx_env = if is_codex || is_acp || is_agy { None } else { meta.context_window.filter(|_| meta.model.as_deref().map(|m| !m.to_ascii_lowercase().starts_with("claude")).unwrap_or(false)) };
        if !meta.unset.is_empty() || !meta.env.is_empty() || thinking.is_some() || cache_ttl.is_some() || ctx_env.is_some() || !acp_env.is_empty() || !acp_unset.is_empty() {
            prefix.push("env".into());
            prefix.extend(env_words(&meta.unset, &meta.env, &acp_env, &acp_unset, crate::dsh::is(&meta.agent) || call.is_some()));
            if let Some(n) = thinking { prefix.push(format!("MAX_THINKING_TOKENS={n}")); }
            if let Some(t) = &cache_ttl { prefix.push(format!("CLAUDE_CODE_PROMPT_CACHE_TTL={t}")); }
            if let Some(n) = ctx_env { prefix.push(format!("CLAUDE_CODE_MAX_CONTEXT_TOKENS={n}")); }
        }
        let cmdline = format!("{}exec {}", crate::engines::PATH_PREFIX, prefix.iter().chain(args.iter()).map(|a| shell_quote(a)).collect::<Vec<_>>().join(" "));
        let mut cmd = engine_command(&cmdline, &meta, bot.as_ref());
        if let Some(d) = &start_dir { cmd.current_dir(d); }
        cmd.envs(signed);
        // The error names the program only: the command line holds the account's variables (keys) and, for a bot's chat,
        // its whole prompt, and the text goes to the API answer and into the journal. A bot chat's channel secret was made
        // for this process: without a process it is revoked at once.
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if let Some(sec) = bot.as_ref().and_then(|b| b.secret.as_deref()) { crate::bots::revoke(sec); }
                return Err(anyhow::Error::new(e).context(said!("starting {} in {}", args.first().map_or_else(|| said!("the engine"), |a| a.as_str().into()), meta.cwd)));
            }
        };
        *self.bot_mode.lock().unwrap() = bot.as_ref().and_then(|b| b.mode);
        // the secret this process has in its environment (a bot's chat on another engine): masked in its events from now on
        *self.bot_secret.lock().unwrap() = bot.as_ref().filter(|b| b.socket.is_some()).and_then(|b| b.secret.clone());
        // (before the bot's side hears of the start: what it tells of it goes by whether the conversation goes on or begins anew)
        if let Some(b) = &brought { self.record_told(b, anew); }
        if let Some(b) = &bot { crate::bots::started(self, b); }
        let stdin = child.stdin.take().context("stdin")?;
        let stdout = child.stdout.take().context("stdout")?;
        let stderr = child.stderr.take().context("stderr")?;
        *self.pid.lock().unwrap() = child.id();
        *self.stdin.lock().await = Some(stdin);
        *self.child.lock().unwrap() = Some(child);
        self.mark_started();
        self.set_status(Status::Starting);
        self.mark_run(true);
        // the resume point after an edit is one-shot
        if self.meta.lock().unwrap().resume_at.take().is_some() { self.save_meta(); }
        let shown = if bot.is_some() { crate::bots::shown_args(&args) } else { args.clone() };
        let mut ev = spawn_event(&shown, resume, &meta);
        if let Some(c) = &call { ev["call"] = json!(true); if let Some(own) = ev.get_mut("own_env").and_then(|o| o.as_array_mut()) { own.retain(|k| !c.unset.iter().any(|u| k == u.as_str())); } }
        self.emit(ev);
        // the channel secret of this very process: revoked when it ends, whatever process the session runs by then
        let secret = bot.as_ref().and_then(|b| b.secret.clone());
        // stderr — into the agentd log, not the session journal (shell noise and CLI warnings
        // live there)
        let id = meta.id.clone();
        // (what a start is refused with may be said there alone: the end of the process waits for it, `watch`)
        // (DeepSeek Harness's launcher names why it will not start on a line of its own, `dsh: …` — names of files and of
        // variables, no values —: kept for the error of a start that never answered, acp.rs `start_said`)
        let said = crate::dsh::is(&meta.agent).then(|| self.clone());
        // (Claude Code says so there: "Error: Session ID … is already in use.", and is gone)
        let begins = (meta.agent == "claude" && !resume).then(|| (self.clone(), meta.provider_session_id.clone().unwrap_or_else(|| meta.id.clone())));
        let words = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                tracing::debug!("session {} stderr: {}", &id[..8], l.chars().take(300).collect::<String>());
                if let Some((s, pid)) = &begins { if l.contains(pid.as_str()) && l.contains("already in use") { *s.id_taken.lock().unwrap() = Some(pid.clone()); s.refused(&l, true); } }
                if let Some(s) = &said { if l.starts_with("dsh:") { s.acp.lock().unwrap().start_said = Some(l.chars().take(400).collect()); } }
            }
        });
        self.watch(stdout, secret, Some(words));
        // (a start cut short because the chat goes to another engine has not failed: enginemove.rs)
        if is_acp {
            let (me, at) = (self.clone(), self.at_work());
            tokio::spawn(async move { let _at = at; if let Err(e) = me.acp_start(resume).await { if !me.leaving() { me.acp_start_failed(&e); } } });
            return Ok(());
        }
        // agy: no handshake — the first init event moves the session to Idle and releases the
        // queue
        if is_agy { return Ok(()); }
        let (me, at) = (self.clone(), self.at_work());
        if is_codex {
            tokio::spawn(async move { let _at = at; if let Err(e) = me.codex_start(resume).await { if !me.leaving() { me.codex_start_failed(&e); } } });
            return Ok(());
        }
        tokio::spawn(async move { let _at = at; me.claude_start().await });
        Ok(())
    }

    /// The handshake of a new Claude Code process (`spawn`), while the conversation is `Starting` and its queue held:
    /// control_request initialize, as the SDK does — the CLI's answer (commands, models) goes into the journal —, the
    /// model's `[1m]` tag, the fast mode saved for the conversation (`claude_fast_at_start`); then the conversation is idle
    /// and its first message goes.
    async fn claude_start(self: &Arc<Self>) {
        // (a turn of the process before, cut short, has no end to pass by)
        self.fast_mid_turn.store(false, Ordering::Relaxed);
        match self.control(crate::voicecall::initialize(self)).await {
            Ok(r) => {
                // the list of models and commands of the installed CLI — for the whole workspace: sessions that have not yet
                // started under agentd need it too
                if let Some(parent) = self.dir.parent() { let _ = std::fs::write(parent.join("claude-init.json"), serde_json::to_vec(&r).unwrap_or_default()); }
                self.emit(json!({ "kind": "initialized", "response": r }));
                // learn the CLI's default model before the first turn (get_context_usage.model) and set the `[1m]` tag
                // right away: a model change takes effect from the next turn, while system/init with its model arrives
                // already inside the first one
                if self.meta.lock().unwrap().model.is_none() {
                    if let Ok(Ok(cu)) = tokio::time::timeout(std::time::Duration::from_secs(10), self.control(json!({ "subtype": "get_context_usage", "detail": "summary" }))).await {
                        if let Some(model) = cu.get("model").and_then(|m| m.as_str()).map(str::to_string) {
                            let n = self.claude_model_for(&model);
                            if n != model {
                                match tokio::time::timeout(std::time::Duration::from_secs(15), self.control(json!({ "subtype": "set_model", "model": n.clone() }))).await {
                                    Ok(Ok(_)) => { self.meta.lock().unwrap().model = Some(n); self.save_meta(); }
                                    Ok(Err(e)) => tracing::warn!("set_model [1m] after initialize: {e:#}"),
                                    Err(_) => tracing::warn!("set_model [1m] after initialize: no answer in 15 s"),
                                }
                            }
                        }
                    }
                }
                // fast mode is the model's: asked for once the model is settled, before the first message
                self.claude_fast_at_start().await;
                if self.status() == Status::Starting { self.set_status(Status::Idle); self.drain_queue(); }
            }
            Err(e) => tracing::warn!("session {}: initialize: {e:#}", &self.id()[..8]),
        }
    }

    /// The engine's output, line by line, until it ends (`spawn`); then what its end leaves behind: no input and no
    /// requests, the exit in the journal, the conversation exited, and the channel secret of this very process revoked
    /// (`secret`), whatever process the session runs by then. `words` — the reader of what it says beside its output.
    fn watch(self: &Arc<Self>, stdout: ChildStdout, secret: Option<String>, words: Option<tokio::task::JoinHandle<()>>) {
        // (known before this try, not by it: its own refusal may be told of before its process has ended, or after)
        let (me, at, known) = (self.clone(), self.at_work(), crate::enginemove::known_not_to_start(self));
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&l) else { me.heard_at.store(now_ms(), Ordering::Relaxed); tracing::debug!("session {}: not JSON: {}", &me.id()[..8], l.chars().take(120).collect::<String>()); continue };
                me.on_message(v).await;
            }
            let code = me.child.lock().unwrap().take().map(|mut c| async move { c.wait().await.ok().and_then(|s| s.code()) });
            let code = match code { Some(f) => f.await, None => None };
            // a start the engine refused is made once more, by itself: whether it was is known when its last words are read — not waited for for long,
            // for anything the shell has left behind may hold them open
            let at_start = || me.status() == Status::Starting && !me.stopping();
            if let Some(w) = words.filter(|_| at_start()) { let _ = tokio::time::timeout(std::time::Duration::from_secs(2), w).await; }
            let refusal = me.refusal.lock().unwrap().take().filter(|_| at_start());
            let again = refusal == Some(true);
            me.second.store(again, Ordering::SeqCst);
            *me.stdin.lock().await = None;
            me.pending.lock().unwrap().clear();
            me.codex.lock().unwrap().process_gone();
            // a process changed for a conversation by voice, or back after it, is no news of the chat (voicecall.rs)
            let mut end = json!({ "kind": "exit", "code": code });
            // … nor is one more try of an engine the chat has gone to that does not start: the feed has said so (enginemove.rs `start_failed`)
            if crate::voicecall::gone(&me) || known && crate::enginemove::known_not_to_start(&me) && (at_start() || me.status() == Status::Error) { end["quiet"] = json!(true); }
            me.emit(end);
            me.forget_tasks();
            // what the process was doing when it ended: taken with the status it leaves, in one step — a turn's end or a
            // start that failed in the same moment is either before it (and the end is no failure of a turn) or after it
            // (and tells nothing: acp.rs `acp_finish_turn`, `start_failed`)
            let before = me.swap_status(Status::Exited);
            // nothing waits for an answer of this process any more: a request it took and did not answer is told so now
            // (`codex_call`: "the process ended before it answered"; a turn of an engine on ACP), not after its timeout — by
            // then the next process may be in a turn of its own
            me.ctrl_waiters.lock().unwrap().clear();
            me.mark_run(false);
            *me.bot_mode.lock().unwrap() = None;
            *me.bot_launch.lock().unwrap() = None;
            *me.bot_rules.lock().unwrap() = None;
            *me.bot_secret.lock().unwrap() = None;
            if let Some(s) = &secret { crate::bots::revoke(s); }
            // (a start that was refused has not failed: another follows, or the bot has been told, `refused`)
            crate::bots::exited(&me, before, code, me.stopping.load(Ordering::Relaxed) || refusal.is_some());
            // the turn that carried a retelling fell with its process (retell.rs)
            if matches!(before, Status::Working | Status::Waiting) && !me.stopping() { crate::retell::fell(&me); }
            // an engine the chat has just gone to that ends before it is up, and not because it was stopped, did not start (enginemove.rs)
            if before == Status::Starting && !me.stopping() && !again { crate::enginemove::start_failed(&me, &t!("the process ended while starting{}", code.map(|c| t!(" (code {c})")).unwrap_or_default())); }
            // … and with the last of the process gone a chat that waited for its end may go to another
            drop(at);
            if again { me.start_again(); }
            crate::enginemove::process_gone(&me);
        });
    }

    /// Claude Code refused to start on the chat's conversation, and is on its way out: it has none under this id, or not the answer the chat is to go on
    /// from — it looks for one no further back than the last compaction (probed on 2.1.358). No turn has run, and none is told; nothing is handed
    /// to that process: what waits stays in the queue for the start that follows. By then the record says what that one goes by: a conversation of
    /// its own, and what it is owed.
    fn start_refused(self: &Arc<Self>, v: &Value) {
        let said: Vec<&str> = v.get("errors").and_then(|e| e.as_array()).into_iter().flatten().chain(v.get("result")).filter_map(|e| e.as_str()).filter(|e| !e.trim().is_empty()).collect();
        let why = said.join("\n");
        let (gone, no_answer) = (why.contains("No conversation found with session ID"), why.contains("No message found with message.uuid"));
        // (an id it has no conversation under and says is taken — a process ended before its first message was written leaves such a file — is of no use)
        let taken = gone && self.id_taken.lock().unwrap().as_deref() == Some(self.meta.lock().unwrap().claude_id());
        if no_answer || taken { other_conversation(&mut self.meta.lock().unwrap(), None); self.save_meta(); }
        if gone || no_answer { self.begun_anew(); }
        self.refused(&why, gone || no_answer);
    }
    /// The start that runs is refused, with these words. `cured` — the next one is another start for them: it follows by itself then, at once — once, a
    /// second refusal in a row is the last —, unless there is nobody to start for: a chat made to go on with a conversation of the CLI's that is
    /// not there, with nothing said and nothing waiting. The feed has the words when nothing follows, or nothing was lost that would say it; a bot
    /// hears that its worker did not start.
    fn refused(&self, why: &str, cured: bool) {
        let spoken = self.spoken();
        let again = cured && !self.second.load(Ordering::SeqCst) && (spoken || self.queue_len() + self.in_flight() > 0);
        *self.refusal.lock().unwrap() = Some(again);
        if !again || !spoken { self.emit(turn_error(why)); }
        if !again { crate::bots::start_failed(self, Status::Starting, why); }
    }
    /// The start that follows a refused one (`watch`): as a resume, one at a time. Not beside the terminal that has taken the chat over meanwhile, nor
    /// beside a start somebody else has made.
    fn start_again(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            let _one = me.raising.lock().await;
            if me.alive() { return }
            let made = if crate::enginemove::in_terminal(&me) { None } else { Some(me.spawn(true).await) };
            if let Some(Ok(())) = made { return }
            me.second.store(false, Ordering::SeqCst);
            if let Some(Err(e)) = made { tracing::warn!("session {}: starting again: {e:#}", me.short_id()); me.emit(json!({ "kind": "error", "message": t!("the chat did not start: {e:#}") })); }
        });
    }

    /// The engine on ACP refused the start (`acp_start`, from `spawn`): the journal says why — with how to sign in when that
    /// is it (Antigravity without a Google sign-in: the adapter reports "agy process exited before emitting init event") —,
    /// the conversation is in error and its process stopped; a bot's worker's bot hears the engine's words (bots.rs
    /// `start_failed`).
    pub(crate) fn acp_start_failed(&self, e: &anyhow::Error) {
        tracing::warn!("session {}: acp: {e:#}", &self.id()[..8]);
        let mut text = format!("{e:#}");
        // the launcher's own word of why it did not start, when it said one (acp.rs `start_said`)
        if let Some(said) = self.acp.lock().unwrap().start_said.take() { text = format!("{text} — {said}"); }
        let agent = self.meta.lock().unwrap().agent.clone();
        if let Some(hint) = crate::engines::login_help(&agent, &text) { self.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": hint } })); }
        if !crate::enginemove::known_not_to_start(self) { self.emit(json!({ "kind": "error", "message": text })); }
        let was = self.swap_status(Status::Error);
        crate::bots::start_failed(self, was, &text);
        if !self.stopping() { crate::enginemove::start_failed(self, &text); }
        let _ = self.stop();
    }
    /// Codex refused the start (`codex_start`, from `spawn`: `initialize`, `thread/start`…): the journal says why, the
    /// conversation is in error; a bot's worker's bot hears the engine's words (bots.rs `start_failed`).
    pub(crate) fn codex_start_failed(&self, e: &anyhow::Error) {
        tracing::warn!("session {}: codex: {e:#}", &self.id()[..8]);
        let text = format!("{e:#}");
        if !crate::enginemove::known_not_to_start(self) { self.emit(json!({ "kind": "error", "message": text })); }
        let was = self.swap_status(Status::Error);
        crate::bots::start_failed(self, was, &text);
        if !self.stopping() { crate::enginemove::start_failed(self, &e.root_cause().to_string()); }
    }

    /// A stand-in for an engine's process (tests): `sh -c` with the command given, in a process group of its own as an
    /// engine's is (`engine_command`), its input and output the session's; read and ended as an engine's process is
    /// (`watch`), and taken as initialized at once — nothing of an engine, a login shell or the user's home is touched.
    /// Its start takes as long as it was told to (a slow start, as a gate's catalog makes one).
    #[cfg(test)]
    async fn spawn_stand_in(self: &Arc<Self>, cmd: &str, takes_ms: u64, env: &[(String, String)], resume: bool) -> Result<()> {
        tokio::time::sleep(std::time::Duration::from_millis(takes_ms)).await;
        // (which engine it stands in for; and in a chat that changes its engine, the id of the engine's own conversation, which its handshake would
        // have brought)
        let (agent, own) = {
            let mut m = self.meta.lock().unwrap();
            if m.engine.is_some() && m.agent != "claude" { m.provider_session_id.get_or_insert_with(|| uuid::Uuid::new_v4().to_string()); }
            (m.agent.clone(), m.engine.is_some().then(|| m.provider_session_id.clone()).flatten())
        };
        if own.is_some() { self.codex.lock().unwrap().thread_id = own.clone(); self.acp.lock().unwrap().session_id = own; }
        let mut child = Command::new("sh").args(["-c", cmd]).envs(env.iter().cloned()).env("STAND_IN", &agent).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).kill_on_drop(true).spawn()?;
        let (stdin, stdout) = (child.stdin.take().context("stdin")?, child.stdout.take().context("stdout")?);
        *self.pid.lock().unwrap() = child.id();
        *self.stdin.lock().await = Some(stdin);
        *self.child.lock().unwrap() = Some(child);
        self.mark_started();
        self.set_status(Status::Starting);
        // (the account it starts on, as an engine's start says it: botaccount.rs)
        let account = self.meta.lock().unwrap().account.clone();
        self.emit(json!({ "kind": "spawn", "cmd": ["stand-in"], "resume": resume, "account": account, "agent": agent }));
        self.watch(stdout, None, None);
        if self.status() == Status::Starting { self.set_status(Status::Idle); self.drain_queue(); }
        Ok(())
    }
    /// How many requests to the engine wait for its answer (tests).
    #[cfg(test)]
    pub(crate) fn waiting_for_answers(&self) -> usize { self.ctrl_waiters.lock().unwrap().len() }
    /// SIGKILL to the process group at once (tests: a stand-in that takes its time to go, ended without the 5 s of `stop`).
    #[cfg(test)]
    pub(crate) fn kill_now(&self) { if let Some(pid) = *self.pid.lock().unwrap() { unsafe { libc::kill(-(pid as i32), libc::SIGKILL) }; } }
    /// What `spawn` runs instead of an engine from now on (tests): `Some((command, ms its start takes))`.
    #[cfg(test)]
    pub(crate) fn set_stand_in(&self, v: Option<(&str, u64)>) { *self.stand_in.lock().unwrap() = v.map(|(c, ms)| (c.to_string(), ms)); }
    /// The ids of a Codex conversation's thread and turn (tests: a turn whose `turn/start` has not answered yet has no id).
    #[cfg(test)]
    pub(crate) fn set_codex_ids(&self, thread: Option<&str>, turn: Option<&str>) { let mut c = self.codex.lock().unwrap(); c.thread_id = thread.map(str::to_string); c.turn_id = turn.map(str::to_string); }
    /// How many processes the journal says the conversation was started with (tests).
    #[cfg(test)]
    pub(crate) fn starts(&self) -> usize { self.or_nothing(self.journal_read(|j| j.all(), |l| l.values())).iter().filter(|e| e["kind"] == "spawn").count() }

    /// Our control request to the CLI (initialize, interrupt, set_permission_mode) waiting for
    /// the answer.
    async fn control(&self, request: Value) -> Result<Value> {
        let id = format!("agentd-{}", self.next_ctrl_id());
        let rx = self.ctrl_wait(&id);
        self.write(&json!({ "type": "control_request", "request_id": id, "request": request })).await?;
        match tokio::time::timeout(std::time::Duration::from_secs(60), rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(Unanswered(said!("the process ended before it answered")).into()),
            Err(_) => { self.ctrl_forget(&id); Err(Unanswered(said!("no answer to a control request in 60 s")).into()) }
        }
    }

    /// Whether this is a bot's own conversation (its chat or a thread of it), not a worker's.
    fn bot_chat(&self) -> bool { self.meta.lock().unwrap().bot.as_ref().map(|b| b.is_chat()).unwrap_or(false) }

    /// The engine's own count of the context — how full, of what window, and where it compacts by itself — asked by the
    /// adapter, as a page does for a conversation it has open (`control_request`). Claude Code answers from what it has,
    /// with no request to the model. The request is written here, at once and only if the engine's input is free (nobody
    /// waits at it: the end of a turn is not held, and nothing else that looks at the input — the rule of rest — finds it
    /// taken afterwards); the answer is waited for by `ask_ctx_take`. None — no process, the input is busy or the write
    /// failed: nothing is asked this time.
    pub(crate) async fn ask_ctx_send(&self) -> Option<(String, oneshot::Receiver<Value>)> {
        if !self.alive() || self.stopping() { return None }
        let mut g = self.stdin.try_lock().ok()?;
        let stdin = g.as_mut()?;
        let id = format!("agentd-{}", self.next_ctrl_id());
        let rx = self.ctrl_wait(&id);
        let mut line = serde_json::to_vec(&json!({ "type": "control_request", "request_id": id, "request": { "subtype": "get_context_usage", "detail": "summary" } })).ok()?;
        line.push(b'\n');
        if stdin.write_all(&line).await.is_err() || stdin.flush().await.is_err() { self.ctrl_forget(&id); return None }
        Some((id, rx))
    }
    /// The answer to `ask_ctx_send`, kept (`ctx_engine`). `CTX_ASK` at most; no answer, or one without a window, changes
    /// nothing.
    pub(crate) async fn ask_ctx_take(&self, id: &str, rx: oneshot::Receiver<Value>) {
        match tokio::time::timeout(CTX_ASK, rx).await {
            Ok(Ok(r)) => {
                let r = r.get("response").cloned().unwrap_or(r);
                if r.get("maxTokens").and_then(|m| m.as_u64()).unwrap_or(0) > 0 { *self.ctx_engine.lock().unwrap() = Some((now_ms(), r)); }
            }
            _ => self.ctrl_forget(id),
        }
    }

    pub(crate) async fn on_message(self: &Arc<Self>, v: Value) {
        // the engine has said something: the rule of rest counts its quiet from here (bots.rs `rest`)
        self.heard_at.store(now_ms(), Ordering::Relaxed);
        let agent = self.meta.lock().unwrap().agent.clone();
        if agent == "codex" {
            self.codex_on_message(v).await;
            return;
        }
        if crate::engines::is_acp(&agent) {
            self.acp_on_message(v).await;
            return;
        }
        if crate::engines::is_agy(&agent) {
            self.agy_on_message(v).await;
            return;
        }
        let t = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        crate::voicecall::heard(self, t, &v);
        match t {
            "control_request" => self.on_control_request(v).await,
            "control_cancel_request" => self.request_gone(v.get("request_id").and_then(|r| r.as_str()).unwrap_or("")),
            "control_response" => {
                let r = v.get("response").cloned().unwrap_or(Value::Null);
                let rid = r.get("request_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
                self.ctrl_resolve(&rid, r.get("response").cloned().unwrap_or(r.clone()));
            }
            "system" => {
                let sub = v.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
                // (a turn begins with it; one said before the CLI is up begins none. A process for calls says it with every spoken line too, and that is no
                // turn: the empty result of the line takes the mark back, below)
                if sub == "init" && self.status() != Status::Starting { self.turn_begun.store(true, Ordering::Relaxed); }
                if sub == "init" && crate::voicecall::init_again(self, &v) { return }
                if sub == "init" {
                    let mut m = self.meta.lock().unwrap();
                    if let Some(sid) = v.get("session_id").and_then(|s| s.as_str()) { m.provider_session_id = Some(sid.to_string()); }
                    // the model from init is a bare id (the CLI/settings.json default): native 1M families get the `[1m]`
                    // tag and the live process is switched with a set_model control, otherwise it believes in 200k (see
                    // normalize_claude_model)
                    let mut switch: Option<String> = None;
                    if let Some(model) = v.get("model").and_then(|s| s.as_str()) { drop(m); let n = self.claude_model_for(model); let mut m = self.meta.lock().unwrap(); if n != model { switch = Some(n.clone()); } m.model = Some(n); drop(m); } else { drop(m); }
                    self.save_meta();
                    self.emit(json!({ "kind": "init", "model": v.get("model"), "tools": v.get("tools"), "permission_mode": v.get("permissionMode"), "session_id": v.get("session_id"), "cwd": v.get("cwd") }));
                    // whether the fast mode asked for is on in this turn, as the CLI says it
                    self.claude_fast_said(&v, false);
                    match switch {
                        // a model change takes effect from the next turn: the first turn is held in the queue (status Starting)
                        // until the CLI confirms set_model — otherwise the first turn of a new session goes at 200k and
                        // get_context_usage lies
                        Some(n) => { let me = self.clone(); tokio::spawn(async move {
                            match tokio::time::timeout(std::time::Duration::from_secs(15), me.control(json!({ "subtype": "set_model", "model": n }))).await {
                                Ok(Ok(_)) => {}, Ok(Err(e)) => tracing::warn!("set_model [1m] after init: {e:#}"), Err(_) => tracing::warn!("set_model [1m] after init: no answer in 15 s"),
                            }
                            if me.status() == Status::Starting { me.set_status(Status::Idle); me.drain_queue(); }
                        }); }
                        None => { if self.status() == Status::Starting { self.set_status(Status::Idle); self.drain_queue(); } }
                    }
                } else if matches!(sub, "task_started" | "task_updated" | "task_notification") {
                    // background work after a turn: a chip in the task strip, "N in background" on the session, a
                    // journal line on completion
                    let tid = v.get("task_id").and_then(|t| t.as_str()).unwrap_or("").to_string();
                    let status = v.get("status").and_then(|s| s.as_str()).or_else(|| v.pointer("/patch/status").and_then(|s| s.as_str())).unwrap_or(if sub == "task_started" { "running" } else { "" }).to_string();
                    let told = {
                        let mut tasks = self.tasks.lock().unwrap();
                        let mut ended = self.tasks_ended.lock().unwrap();
                        let over = ended.iter().any(|t| *t == tid);
                        if sub == "task_updated" && over {
                            // a terminal status is final: a task stopped after it had ended (`killed` after `completed` — a stop
                            // asked for when it was over) is not brought back, and the feed is told nothing more of it
                            false
                        } else {
                            if sub == "task_started" {
                                let mut t = json!({ "task_id": tid, "tool_use_id": v.get("tool_use_id"), "task_type": v.get("task_type"), "description": v.get("description"), "workflow_name": v.get("workflow_name"), "started_at": now_ms(), "status": "running" });
                                // (where it runs and whose it is: what the list counts as background is told by it — `background_work`)
                                for k in TASK_STARTED_MORE { if let Some(x) = v.get(k).filter(|x| !x.is_null()) { t[k] = x.clone(); } }
                                tasks.insert(tid.clone(), t);
                            } else if sub == "task_notification" || task_over(&status) {
                                if tasks.remove(&tid).is_some() { self.task_ended(); }
                                if !over { ended.push_back(tid.clone()); while ended.len() > TASKS_ENDED_MAX { ended.pop_front(); } }
                            } else if let Some(t) = tasks.get_mut(&tid) { if !status.is_empty() { t["status"] = json!(status); } }
                            true
                        }
                    };
                    self.note_helpers();
                    if told {
                        let mut ev = json!({ "kind": "task", "subtype": sub, "task_id": tid, "tool_use_id": v.get("tool_use_id"), "task_type": v.get("task_type"), "description": v.get("description"), "workflow_name": v.get("workflow_name"), "status": status, "summary": v.get("summary"), "output_file": v.get("output_file"), "patch": v.get("patch") });
                        // … and what the CLI says of it besides, as it says it: only the fields the frame has
                        for (k, x) in task_more(&v) { ev[k] = x; }
                        self.emit(ev);
                    }
                } else if sub == "task_progress" {
                    // what a task does now: kept on the task in memory for the list — `now` (the CLI's words of it),
                    // `last_tool_name`, `usage` —, nothing in the journal and nothing on the conversation's stream; the registry is
                    // told, so the apps get it with their next snapshot. A task the map does not hold is not added
                    let tid = v.get("task_id").and_then(|t| t.as_str()).unwrap_or("");
                    let moved = {
                        let mut tasks = self.tasks.lock().unwrap();
                        match tasks.get_mut(tid) {
                            Some(t) => { for (from, to) in [("description", "now"), ("last_tool_name", "last_tool_name"), ("usage", "usage")] { if let Some(x) = v.get(from).filter(|x| !x.is_null()) { t[to] = x.clone(); } } true }
                            None => false,
                        }
                    };
                    if moved { crate::hub::touch(); }
                } else if sub == "background_tasks_changed" {
                    // the whole list of what runs now, sent at every change: a task of the map it does not name is over though
                    // its end never came, and is dropped — silently, nothing in the journal. It never adds: a task is the
                    // map's from its `task_started`, which may come after the list that names it
                    if let Some(list) = v.get("tasks").and_then(|t| t.as_array()) {
                        let named: std::collections::HashSet<&str> = list.iter().filter_map(|t| t.get("task_id").and_then(|i| i.as_str())).collect();
                        let dropped = { let mut tasks = self.tasks.lock().unwrap(); let before = tasks.len(); tasks.retain(|id, _| named.contains(id.as_str())); tasks.len() != before };
                        if dropped { self.note_helpers(); self.task_ended(); crate::hub::touch(); }
                    }
                } else if matches!(sub, "status" | "compact_boundary" | "permission_denied" | "notification" | "api_retry") {
                    let ev = self.emit(json!({ "kind": "system", "subtype": sub, "data": v }));
                    // the mode is another one now — the CLI says so whoever changed it: the owner, an edit he remembered, the agent
                    // itself, which goes into the plan mode and asks nobody
                    if sub == "status" && v["permissionMode"].is_string() { self.mode_seq.store(seq_of(&ev).unwrap_or(0), Ordering::Relaxed); }
                    // a request of the turn that names a message handed into it: the model has it (`steer_read`; the CLI says
                    // so with `command_lifecycle` too — whichever comes first, once)
                    if sub == "status" { for u in v.get("user_message_uuids").and_then(|u| u.as_array()).map(|a| a.iter().filter_map(|u| u.as_str()).collect::<Vec<_>>()).unwrap_or_default() { self.steer_taken(u); } }
                    // the conversation was compacted: how full the context was is not how full it is. The count is
                    // forgotten until the next answer says it anew (the engine's own number of when it compacts stays,
                    // `compact_at`) — a turn that ends right here, as the one of a compaction asked for by hand does,
                    // must not be measured by the size from before it
                    if sub == "compact_boundary" { self.forget_fill(); }
                    // a bot's chat compacted: it goes on with the start text of its running process (bots.rs)
                    if sub == "compact_boundary" && self.bot_launch.lock().unwrap().is_some() { crate::bots::compacted(self); }
                }
            }
            "assistant" => {
                let content = v.pointer("/message/content").cloned().unwrap_or(json!([]));
                let model = v.pointer("/message/model").cloned();
                // `<synthetic>` — output of a local CLI slash command (/context, /cost, /effort…), not a model
                // answer; the API call usage is needed by the context card (input + cache = the context size
                // right now)
                let local = model.as_ref().and_then(|m| m.as_str()).map(|m| m.starts_with('<')).unwrap_or(false);
                if !local { if let Some(m) = model.as_ref().and_then(|m| m.as_str()) { *self.last_model.lock().unwrap() = Some(m.to_string()); } }
                // the size of the main agent's request: what its context holds now
                if !local && v.get("parent_tool_use_id").map(|p| p.is_null()).unwrap_or(true) {
                    if let Some(u) = v.pointer("/message/usage") {
                        let g = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                        let used = g("input_tokens") + g("cache_read_input_tokens") + g("cache_creation_input_tokens");
                        if used > 0 { *self.ctx_seen.lock().unwrap() = Some((now_ms(), used)); }
                    }
                }
                if v.get("parent_tool_use_id").is_none_or(|p| p.is_null()) { self.spoke.store(true, Ordering::SeqCst); }
                self.emit(json!({ "kind": "assistant", "content": content, "model": model, "parent_tool_use_id": v.get("parent_tool_use_id"), "uuid": v.get("uuid"), "usage": v.pointer("/message/usage"), "local": local }));
                self.live_reset();
                // (… but for a subagent of a room's chat: one left in the background speaks between two turns, and nothing would end the work the chat was
                // said to be at — botroom.rs)
                if v.get("parent_tool_use_id").is_none_or(|p| p.is_null()) || !crate::botroom::is_room(self) { self.set_status(Status::Working); }
            }
            "user" => {
                // … and, during a conversation by voice, its words and what was asked in it (voicecall.rs)
                if crate::voicecall::on_user(self, &v) { return }
                // tool echo: tool_result for calls from the previous assistant
                let content = v.pointer("/message/content").cloned().unwrap_or(json!([]));
                let has_results = content.as_array().map(|a| a.iter().any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"))).unwrap_or(false);
                if has_results {
                    let mut ev = json!({ "kind": "tool_result", "content": content, "parent_tool_use_id": v.get("parent_tool_use_id") });
                    // what the call was, when the CLI's result beside it says: an agent's launch or end, a command left in the
                    // background — a few fields of it, nothing else (`result_meta`)
                    if let Some(m) = v.get("tool_use_result").and_then(result_meta) { ev["result_meta"] = m; }
                    self.emit(ev);
                }
            }
            "command_lifecycle" => {
                // a message handed into the running turn (`queue_now`) is the model's now: `started` names its uuid. The other
                // states (`queued`, `completed`), and the frames of messages that are not ours, say nothing the feed needs
                if v.get("state").and_then(|s| s.as_str()) == Some("started") {
                    if let Some(u) = v.get("command_uuid").and_then(|u| u.as_str()) { self.steer_taken(u); }
                }
            }
            // (before anything was handed to it: a start it refuses, and no turn)
            "result" if self.status() == Status::Starting && v["is_error"] == true && v["num_turns"].as_u64().unwrap_or(0) == 0 => self.start_refused(&v),
            "result" => {
                // a spoken line passes the engine's queue as a turn of nothing: no turn has ended (voicecall.rs)
                if crate::voicecall::empty_result(&v) { self.turn_begun.store(false, Ordering::Relaxed); return }
                let mut text: Option<String> = v.get("result").and_then(|r| r.as_str()).map(str::to_string);
                // a turn that broke off has no `result`: why is in `errors` (a conversation that is not there, the limit of turns) — the
                // result's text then, and a line of the feed (what the model's service refuses comes as a message of its own). Not the
                // CLI's diagnostics for itself, and nothing of a turn the owner stopped: it ends the same way, and it has not failed —
                // whatever stands there would pass for a reason, or for a limit of the account
                if text.is_none() && !self.stop_asked.load(Ordering::Relaxed) {
                    let why: Vec<&str> = v.get("errors").and_then(|e| e.as_array()).into_iter().flatten().filter_map(|e| e.as_str()).filter(|e| !e.trim().is_empty() && !e.starts_with("[ede_diagnostic]")).collect();
                    if !why.is_empty() { let why = why.join("\n"); self.emit(turn_error(&why)); text = Some(why); }
                }
                let mut ev = json!({
                    "kind": "result", "subtype": v.get("subtype"), "is_error": v.get("is_error"), "duration_ms": v.get("duration_ms"), "num_turns": v.get("num_turns"),
                    "total_cost_usd": v.get("total_cost_usd"), "usage": v.get("usage"), "model_usage": v.get("modelUsage"), "text": text, "session_id": v.get("session_id"),
                    "model": self.last_model.lock().unwrap().clone(),
                });
                // (the answer of the model's service the turn ended with: said of a failed one alone)
                if let Some(s) = v.get("api_error_status").and_then(|s| s.as_u64()) { ev["api_error_status"] = json!(s); }
                let is_error = v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
                self.record_result(ev);
                // … and whether it was on in the turn that has ended (`claude_fast_said`), before the next one is let go
                self.claude_fast_said(&v, true);
                self.set_status(Status::Idle);
                // the turn is over: whoever started it, the next one says anew whose it is
                self.bot_owner_turn.store(false, Ordering::Relaxed);
                // a bot's conversation or worker whose turn its account's limit cut pauses until the reset (botlimit.rs)
                crate::botlimit::turn_end(self, is_error);
                // a bot's worker: its bot hears of the turn; one over its task budget is stopped here and its queue stays
                if !crate::bots::turn_ended(self, text.as_deref(), is_error) { self.drain_queue(); }
                // A bot's chat decides at the end of its turn whether to write before a compaction — by how full the context is
                // against the window the engine really compacts at (bots.rs `flush_due`). Claude Code 2.1.334 and later
                // compacts a 1M model near 400K unless told otherwise, and says so only when asked; before, only a page with
                // the conversation open asked. So the engine is asked here, after the turn's end — which stays one step, in
                // order, as the slots, the rest and the limit pause of a bot's conversations need it: the end above was judged
                // on what the engine said before, and when its answer changes what is known of where it compacts (the first
                // answer of a process; a setting changed), the write is judged once more on it.
                if self.bot_chat() {
                    let before = self.compact_known();
                    if let Some((id, rx)) = self.ask_ctx_send().await {
                        let me = self.clone();
                        tokio::spawn(async move {
                            me.ask_ctx_take(&id, rx).await;
                            if !is_error && me.compact_known() != before && me.status() == Status::Idle { crate::bots::flush_rejudge(&me); }
                        });
                    }
                }
            }
            "stream_event" => {
                // live text: only the main agent (subagents are folded under the card), only text deltas
                if v.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false) { return }
                let ev = v.get("event").cloned().unwrap_or(Value::Null);
                match ev.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "message_start" => self.live_reset(),
                    "content_block_delta" => { if ev.pointer("/delta/type").and_then(|t| t.as_str()) == Some("text_delta") { if let Some(t) = ev.pointer("/delta/text").and_then(|t| t.as_str()) { self.live_push(t); } } }
                    _ => {}
                }
            }
            "rate_limit_event" | "auth_status" => {
                if t == "rate_limit_event" {
                    let info = v.get("rate_limit_info").cloned().unwrap_or(Value::Null);
                    if info.get("status").and_then(|st| st.as_str()) == Some("rejected") {
                        let resets = info.get("resetsAt").and_then(|r| r.as_u64()).map(|secs| crate::session::rfc3339(if secs > 10_000_000_000 { secs / 1000 } else { secs }));
                        self.set_limit_hit(json!({ "window": info.get("rateLimitType"), "resets_at": resets, "utilization": info.get("utilization"), "source": "rate_limit_event" }));
                    }
                }
                self.emit(json!({ "kind": t, "data": v }));
            }
            _ => {}
        }
    }

    async fn on_control_request(self: &Arc<Self>, v: Value) {
        let rid = v.get("request_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
        let req = v.get("request").cloned().unwrap_or(Value::Null);
        let sub = req.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
        match sub {
            "can_use_tool" => {
                let tool = req.get("tool_name").and_then(|s| s.as_str()).unwrap_or("?").to_string();
                let input = req.get("input").cloned().unwrap_or(Value::Null);
                // a bot's own conversation: what its policy decides is answered at once, the rest goes to the owner
                if let Some(decision) = crate::bots::decide(self, &tool, &input) {
                    self.bot_answer(&rid, &tool, input, decision, req.get("tool_use_id").cloned()).await;
                    return;
                }
                let ev = self.emit(json!({
                    "kind": "permission_request", "request_id": rid, "tool_name": tool, "input": input,
                    "suggestions": req.get("permission_suggestions"), "blocked_path": req.get("blocked_path"), "decision_reason": req.get("decision_reason"),
                    "title": req.get("title"), "description": req.get("description"), "display_name": req.get("display_name"), "tool_use_id": req.get("tool_use_id"),
                    "question": tool == "AskUserQuestion",
                }));
                let seq = ev.get("seq").and_then(|s| s.as_u64()).unwrap_or(0);
                // a bot's worker: its bot hears of the first request still unanswered, not of each one
                let first = self.pending.lock().unwrap().is_empty();
                if first { crate::bots::waiting(self, &tool, &input); }
                self.pending.lock().unwrap().insert(rid.clone(), Pending { request_id: rid, tool_name: tool, input, seq, kind: "claude".into(), suggestions: req.get("permission_suggestions").cloned(), ..Default::default() });
                self.set_status(Status::Waiting);
            }
            "request_user_dialog" => {
                // CLI dialogs (updates, surveys) are not shown in headless
                let _ = self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": rid, "response": { "behavior": "cancelled" } } })).await;
            }
            // the channel of a conversation by voice (voicecall.rs)
            "mcp_message" => crate::voicecall::on_mcp(self, &rid, &req).await,
            other => {
                let _ = self.write(&json!({ "type": "control_response", "response": { "subtype": "error", "request_id": rid, "error": format!("agentd: {other} is not supported") } })).await;
            }
        }
    }

    /// A permission request of a bot chat answered by the bot's policy (bots.rs): the CLI gets the answer at once, the
    /// journal gets the decision as a `permission_result` marked `auto` and `policy: "bot"`; the owner is not asked.
    async fn bot_answer(&self, rid: &str, tool: &str, input: Value, decision: crate::bots::Decision, tool_use_id: Option<Value>) {
        let (behavior, response, message) = match decision {
            crate::bots::Decision::Allow => ("allow", json!({ "behavior": "allow", "updatedInput": input }), None),
            crate::bots::Decision::Deny(m) => ("deny", json!({ "behavior": "deny", "message": m }), Some(m)),
        };
        if let Err(e) = self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": rid, "response": response } })).await {
            tracing::warn!("session {}: the answer of the bot's policy was not sent: {e:#}", &self.id()[..8]);
            return;
        }
        self.emit(json!({ "kind": "permission_result", "request_id": rid, "tool_name": tool, "tool_use_id": tool_use_id, "behavior": behavior, "message": message, "auto": true, "policy": "bot" }));
    }

    /// User message: text/image blocks as in the Messages API; status — working.
    pub async fn prompt(self: &Arc<Self>, content: Value) -> Result<Value> { self.prompt_as(content, Value::Null).await }

    /// `prompt` with fields of its own on the journal event of the message (`extra`, an object): a bot's event carries
    /// `bot_event`, so the app draws it as an event line and not as the owner's bubble (bots.rs); a bot's message to a
    /// worker or to another conversation carries `from_bot` (`{id, name}`), so the app shows whose it is (botconv.rs).
    /// They stay with the message while it waits in the queue (`marks_of`).
    ///
    /// A conversation of a bot at rest starts a turn only with one of the bot's slots (bots.rs `may_prompt`: `max_threads`
    /// of its conversations are in a turn at once). Without one the message is not refused: it goes into the
    /// conversation's queue — the answer says so, `{ queued, waits_for: "slot" }`, and a line of the feed says why — and
    /// leaves by itself when another conversation of the bot ends its turn. With one the message carries the gate's pass
    /// until it is handed over: the slot is for a turn that began, and a message that did not go gives it back — also
    /// when this future is dropped on the way (the request's, when its client goes away while the engine's input is
    /// waited for): the pass, dropped with it, says so.
    ///
    /// A bot's living conversation that has no process — asleep, or stopped another way —, or whose process is on its way
    /// out, is started for the message, unless the owner holds it in the terminal (bots.rs `wake`): the message waits in
    /// its queue and goes after the start, and the answer says so, `{ queued }`. Any other conversation without a process
    /// refuses the message, as it always did.
    pub(crate) async fn prompt_as(self: &Arc<Self>, content: Value, extra: Value) -> Result<Value> {
        // (its process may be changing for a talk, or after one: the message goes to the new one)
        crate::voicecall::settled(self).await;
        // a chat the owner has chosen another engine for: the message is for that one, whatever holds or runs on the one it has — it waits in the
        // queue, and the chat goes there with it (enginemove.rs)
        if let Some(q) = crate::enginemove::takes(self, &content, &extra) { return Ok(q) }
        // a bot's conversation the limit of its account holds: the message waits in its queue, behind the continuation, and
        // goes when it goes on (botlimit.rs `waits`)
        if let Some(q) = crate::botlimit::waits(self, &content, &extra) { return Ok(q) }
        // … one the core's spending stop holds, with such a continuation in its queue: it waits behind it too (botspend.rs)
        if let Some(q) = crate::botspend::behind_continuation(self, &content, &extra) { return Ok(q) }
        // a bot's living conversation asleep, or with its process on its way out: the message waits in its queue and the
        // conversation is started again for it — the message goes after the start (bots.rs `wake`)
        if !self.alive() || self.stopping() { if let Some(q) = crate::bots::wake(self, &content, &extra) { return Ok(q) } }
        // a paused bot's conversation whose queue holds a message the owner scheduled that came in the pause: the owner's message
        // goes behind it, as the owner wrote them (botpause.rs `behind_scheduled`)
        if let Some(q) = crate::botpause::behind_scheduled(self, &content, &extra) { return Ok(q) }
        // (a message into a turn that runs, or to a process that is starting or gone, asks for nothing)
        let pass = if self.status() == Status::Idle { crate::bots::may_prompt(self) } else { Some(crate::bots::Pass::free()) };
        let Some(pass) = pass else {
            let content = match content { Value::String(s) => json!([{ "type": "text", "text": s }]), c => c };
            let q = self.queue_push_as(content, extra);
            // a slot may have come free between the look and the push: the queue is looked at as after any push
            if self.status() == Status::Idle && self.pending.lock().unwrap().is_empty() { self.drain_queue(); }
            return Ok(json!({ "queued": q, "waits_for": "slot" }));
        };
        // the owner's own word while the queue waits after the owner's stop (`Meta::queue_paused`): it goes first, and the
        // pause is over — the queue follows after its turn as always (a bot's conversation never has the pause)
        let over_pause = self.queue_paused() && marks_of(&extra).is_null();
        let sent = self.prompt_now(content, extra).await;
        let went = handed_over(&sent);
        let out = match sent {
            Ok(Sent::Handed(ev)) => { if over_pause { self.unpause_queue(); } Ok(ev) }
            // (… left for later, it waits at the head of the queue, before what the pause held)
            Ok(Sent::Later(content, extra)) if over_pause => { let q = self.queue_push_first_as(content, extra); self.unpause_queue(); Ok(json!({ "queued": q })) }
            // the process is starting, or the engine takes no second message before its result: the message waits in the
            // queue, behind what waits there already, and leaves by itself
            // (… or for the engine chosen while it was on its way)
            Ok(Sent::Later(content, extra) | Sent::Held(content, extra)) => { let q = self.queue_push_as(content, extra); crate::enginemove::go(self, true); Ok(json!({ "queued": q })) }
            // the process went away on the way (the rule of rest, a stop): a bot's conversation is started for the message,
            // as above; any other gets the answer it always had
            Ok(Sent::Gone(content, extra)) => crate::enginemove::takes(self, &content, &extra).or_else(|| crate::bots::wake(self, &content, &extra)).ok_or_else(|| anyhow!(said!("the chat is not running — resume it"))),
            Err(e) => Err(e),
        };
        // a bot's conversation: the slot is for a turn that began — a message that did not go gives it back
        pass.done(went);
        out
    }

    /// `prompt_as` past the gate of a bot's conversations: the message is handed to the engine — or given back as it came:
    /// for later, while the process is starting or the engine takes no second message before its result; or with nobody to
    /// take it (`Sent::Gone`).
    async fn prompt_now(self: &Arc<Self>, content: Value, extra: Value) -> Result<Sent> {
        // a process on its way out (the terminal is taking the conversation over, a bot's worker has done its turn) takes
        // no message: written to it, the message would be lost with it
        self.wait_if_stopping().await;
        self.not_retired()?;
        let content = match content { Value::String(s) => json!([{ "type": "text", "text": s }]), c => c };
        // nobody to take it: given back as it came — for later, when the chat is just being started again by itself (`start_again`)
        if !self.alive() { return Ok(if self.second.load(Ordering::SeqCst) || self.renewing.load(Ordering::SeqCst) { Sent::Later(content, extra) } else { Sent::Gone(content, extra) }) }
        // agy: the turn is still running — later (the protocol does not accept a second message before result);
        // model/effort/mode changed on a live session — restart the process with --conversation, the message leaves the
        // queue after init
        if crate::engines::is_agy(&self.meta.lock().unwrap().agent) && self.status() != Status::Starting {
            if self.agy.lock().unwrap().in_turn { return Ok(Sent::Later(content, extra)) }
            let gate = crate::acp::antigravity_gate(&crate::codex::effective_env(&self.meta.lock().unwrap().clone()));
            if self.agy_restart_needed(gate) {
                tracing::info!("session {}: agy — restarting with the new parameters", &self.id()[..8]);
                self.restart().await?;
            }
        }
        // a bot's chat whose mode the owner has changed since its process started (bots.rs): the limits of a dispatcher are
        // on the command line, so the process is started anew under the settings as they are now, and the message leaves
        // the queue after init. Only between turns — a turn in flight is not cut for it
        // (… if it still is once the lock of the starts is held: a hand-over beside this one may have started it anew)
        if self.status() == Status::Idle && crate::bots::out_of_date(self) {
            self.restart_if(|s| { let due = crate::bots::out_of_date(s); if due { tracing::info!("session {}: the bot's mode was changed — restarting the process", &s.id()[..8]); s.note(t!("the bot's mode was changed — the chat was restarted with the new permissions")); } due }).await?;
        }
        // … and one whose sign-in the owner changed in its turn: started anew on it, its start takes the switch (botaccount.rs)
        if self.status() == Status::Idle && crate::botaccount::due(self) {
            self.restart_if(|s| { let due = crate::botaccount::due(s); if due { tracing::info!("session {}: the sign-in was changed — restarting the process on the new one", &s.id()[..8]); } due }).await?;
        }
        // … and one whose conversation holds a retelling the service of its engine will not take: another is begun, and the message goes there alone (a
        // task of its own: whoever asked may go away in the middle of it, and the chat is not to stay stopped)
        if self.status() == Status::Idle && crate::retell::stuck(self) { let me = self.clone(); tokio::spawn(async move { me.begin_without().await }).await??; }
        // the process is still starting (initialize / thread/start after a resume): later — the message leaves the queue by
        // itself after init (otherwise Codex turn/start hits the previous thread — "thread not found", Claude loses the
        // input)
        if self.status() == Status::Starting { return Ok(Sent::Later(content, extra)) }
        // the first message gives the session a name instead of "Claude"/"Codex"; the lock is released before
        // save_meta. A bot's sessions keep the names they were given (the bot's, the task's)
        self.name_by(&content);
        let agent = self.meta.lock().unwrap().agent.clone();
        // a bot's living conversation: the note of its items goes at the end of what its engine is given — when it says what
        // the last one given to it did not (botitems.rs `note_of`); the journal keeps the message as it came, the note beside it. The owner's command goes
        // as it is, and the note with the message after it (`names_a_command`)
        let command = crate::bots::owner_turn_of(&content, &extra) && self.names_a_command(&content, &agent);
        let note = if command { None } else { crate::botitems::note_of(self, &extra).await };
        let given = match &note { Some(n) => crate::botitems::with_note(&content, n), None => content.clone() };
        // (one asked for aloud says so to the agent: what of his answer will be heard — voicecall/live.rs `NOTE`)
        let given = if command { given } else { crate::voicecall::given(&given, &extra) };
        // … and in front of it all, what was said in the chat, while the engine has nothing of it (retell.rs): the engine alone is given it
        let front = crate::retell::front(self, &content, &agent).await;
        // (that of a long chat takes a second or two, and a message beside this one waits for it: what is asked above is asked again — a process
        // started anew meanwhile, another engine, a turn of agy begun by the other message)
        if self.status() == Status::Starting || self.meta.lock().unwrap().agent != agent || (crate::engines::is_agy(&agent) && self.agy.lock().unwrap().in_turn) { return Ok(Sent::Later(content, extra)) }
        // (… in a room ■, or a turn Claude Code has begun by itself since the message left the queue)
        if crate::botroom::holds_back(self) { return Ok(Sent::Held(content, extra)) }
        let given = match &front { Some(f) => f.given(given, &agent), None => given };
        // whose message the turn answers: a bot's — from now on; a message that starts a turn at rest — its own (none for
        // the owner's); a message into a running turn leaves it as it is
        let bot = extra.pointer("/from_bot/id").and_then(|b| b.as_str()).map(str::to_string);
        if bot.is_some() || self.status() == Status::Idle { *self.answering.lock().unwrap() = bot.clone(); }
        // whose turn this is, on an engine that takes the message by a request of its own: claimed as Claude Code's write
        // claims it, before the request leaves — a bot's chat writes about the owner only in the owner's turn, and takes as
        // the owner's words only what the owner wrote: not an option of its own the owner chose (bots.rs)
        let run = self.runs.load(Ordering::Relaxed);
        let word = Word { owner: crate::bots::owner_turn_of(&content, &extra), chose: crate::bots::chose_of(&extra), quiet: crate::bots::quiet_event(&extra), untold: extra.get("untold") == Some(&json!(true)),
            owed: crate::botasked::owed(self, &extra), goes_on: extra.pointer("/bot_event/type").and_then(|t| t.as_str()) == Some(crate::botlimit::CONTINUE_EVENT), heard: crate::voicecall::heard_of(&extra) };
        let claimed = if agent != "claude" { self.claim_turn_by(&word).await } else { false };
        let wrote = if agent == "codex" {
            self.codex_prompt(&given).await.map(|_| claimed)
        } else if crate::engines::is_acp(&agent) {
            self.acp_prompt(&given).await.map(|_| claimed)
        } else if crate::engines::is_agy(&agent) {
            self.agy_prompt(&given).await.map(|_| claimed)
        } else {
            // whose turn this is is decided with the write itself (bots.rs)
            self.write_turn_by(&json!({ "type": "user", "message": { "role": "user", "content": given }, "parent_tool_use_id": Value::Null }), &word).await
        };
        // a request that did not leave gives the claim back, as `write_turn` does
        let began = match wrote {
            Ok(began) => began,
            Err(e) => {
                // the claim is given back to the process it was made in, still in that turn: one that has ended since, or a
                // next one in a turn of its own, is not told it is at rest
                if claimed && self.runs.load(Ordering::Relaxed) == run && self.status() == Status::Working { self.set_status(Status::Idle); self.bot_owner_turn.store(false, Ordering::Relaxed); }
                self.answering_failed(bot.as_deref());
                // nothing of it reached the engine, and the process is on its way out or gone: given back as it came. (An
                // input closed under a process that still counts as running is the error it always was)
                if e.downcast_ref::<InputGone>().is_some() && (!self.alive() || self.stopping()) { return Ok(Sent::Gone(content, extra)) }
                return Err(e)
            }
        };
        // an engine that takes its message by a request of its own has taken it: an answer is owed (`owed`; Claude Code's
        // is counted with its write)
        if agent != "claude" { *self.owed.lock().unwrap() += 1; }
        // the conversation has the note now: the next one goes when it says something new
        if let Some(n) = &note { crate::botitems::note_given(self, n); }
        if let Some(f) = front { f.went(); }
        // into the journal — without image base64 (only the size), otherwise it grows
        // by megabytes
        let stored = stored_content(&content);
        // a bot's chat: its first request, the owner's words in the diary (bots.rs)
        crate::bots::prompted(self, &content, &extra);
        // a continuation after the limit goes on, the owner's word ends a chain of them (botlimit.rs) — the messages of the turn the limit
        // cut go on in the continuation's turn, which took them when it left the queue (`ending_hold`)
        crate::botlimit::handed(self, &extra);
        let mut ev = json!({ "kind": "user", "content": stored });
        if let Some(fields) = extra.as_object() { for (k, v) in fields { ev[k.as_str()] = v.clone(); } }
        if let Some(n) = &note { ev["note"] = json!(n.text); }
        let ev = self.emit(ev);
        self.live_reset();
        // a message that began the turn marked it begun when it claimed it: marked again here, after the write, the mark would outlive
        // a turn that has ended meanwhile — an engine that answered at once — and leave the conversation "in a turn" for good. One
        // written into a turn that runs says so, as it always did — Codex tells whether it still runs: "Stop" may have ended it before
        // the message is in the journal
        if !began && (agent != "codex" || self.codex_in_turn()) { self.set_status(Status::Working); }
        Ok(Sent::Handed(ev))
    }

    /// The first message names a conversation that has no name yet but its engine's (`prompt_now`).
    fn name_by(&self, content: &Value) {
        let auto_title = {
            let m = self.meta.lock().unwrap();
            if m.bot.is_some() { None } else if matches!(m.title.as_str(), "Claude" | "Codex" | "Claude Code") || crate::engines::ENGINES.iter().any(|e| e.title == m.title) {
                content.as_array().and_then(|a| a.iter().find_map(|b| b.get("text").and_then(|t| t.as_str())))
                    .map(|t| t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(48).collect::<String>()).filter(|t| !t.is_empty())
            } else { None }
        };
        if let Some(title) = auto_title {
            self.meta.lock().unwrap().title = title.clone();
            self.save_meta();
            self.emit(json!({ "kind": "title", "title": title }));
        }
    }

    /// What was asked of the agent aloud (voicecall.rs `on_user`, voicecall/codex.rs `asked`): the engine has handed it to its agent
    /// itself, and a turn has begun — or it goes into the one there is (`begins` false: no answer of its own is owed for it). In the
    /// journal it is the owner's message, marked `voice`, with the lines of the talk it was said in (`Aloud`): the feed shows the message, not both.
    pub(crate) fn voice_request(&self, content: Value, uuid: Option<&Value>, aloud: Aloud, begins: bool) {
        self.name_by(&content);
        if begins { *self.owed.lock().unwrap() += 1; }
        let mut ev = json!({ "kind": "user", "content": content, "voice": true, "uuid": uuid, "spoken": aloud.lines });
        if let Some(id) = aloud.id { ev["ask"] = json!(id); }
        self.emit(ev);
        // (a turn that goes on keeps its state: it may be waiting for the owner's decision)
        if !begins { return }
        self.live_reset();
        self.set_status(Status::Working);
    }

    /// Queue: the message goes out by itself when the session frees up (even with no browser
    /// open).
    pub fn queue_push(&self, content: Value) -> Value { self.queue_push_as(content, Value::Null) }

    /// `queue_push` of a message with fields of its own (`prompt_as`): a bot's event keeps its `bot_event` in the queue, a
    /// bot's message its `from_bot`.
    pub(crate) fn queue_push_as(&self, content: Value, extra: Value) -> Value { self.queue_put(content, extra, None, false).unwrap_or_default() }

    /// `queue_push_as` at the head of the queue: what must go right after the turn that has just ended, before what the
    /// owner queued meanwhile (a bot's event "the context is nearly full": the request cache is warm now, not after the
    /// owner's turn).
    pub(crate) fn queue_push_first_as(&self, content: Value, extra: Value) -> Value { self.queue_put(content, extra, None, true).unwrap_or_default() }

    /// `queue_push_as` under the permanent id its sender gives it (`qid`: a worker's event; an answer, a wake to come): a
    /// message the queue holds under that id already, or one the engine has taken (`done`), is not queued again. None —
    /// it was not.
    pub(crate) fn queue_push_keyed(&self, content: Value, extra: Value, key: &str) -> Option<Value> { self.queue_put(content, extra, Some(key), false) }
    /// `queue_push_keyed` at the head of the queue: the continuation of a turn the limit cut (botlimit.rs).
    pub(crate) fn queue_push_first_keyed(&self, content: Value, extra: Value, key: &str) -> Option<Value> { self.queue_put(content, extra, Some(key), true) }

    fn queue_put(&self, content: Value, extra: Value, key: Option<&str>, first: bool) -> Option<Value> {
        let mut item = json!({ "id": uuid::Uuid::new_v4().to_string(), "content": content, "ts": now_ms() });
        if let Value::Object(m) = marks_of(&extra) { for (k, v) in m { item[k.as_str()] = v; } }
        // (a message of the host's inbox knows its bot's home and what it is: botinbox.rs — no mark, nothing the engine is handed)
        if let Some(i) = extra.get("inbox").filter(|i| i.is_object()) { item["inbox"] = i.clone(); }
        crate::voicecall::keep_aloud(&extra, &mut item);
        if let Some(k) = key { item["qid"] = json!(k); }
        // a message that would take the file over its limit waits in memory alone (the file's size as last written)
        let size = serde_json::to_vec(&item).map(|b| b.len() as u64).unwrap_or(u64::MAX);
        if self.queue_file.lock().unwrap().saturating_add(size).saturating_add(64) > QUEUE_FILE_MAX { item["volatile"] = json!(true); }
        {
            let f = self.flight.lock().unwrap();
            let mut q = self.queue.lock().unwrap();
            // under a permanent id the queue holds already, or the engine has taken: nothing is queued
            if let Some(k) = key { if q.iter().chain(f.iter()).any(|i| i.get("qid").and_then(|x| x.as_str()) == Some(k)) || self.done.lock().unwrap().iter().any(|d| d == k) { return None } }
            if first { q.insert(0, item.clone()); } else { q.push(item.clone()); }
        }
        let kept = self.queue_save();
        let mut ev = json!({ "kind": "queued", "item": item.clone() });
        // put at the head, the event says so: a view that appends what is queued puts it first
        if first { ev["first"] = json!(true); }
        // kept out of the file — over its limit, or the write did not go —, the event says so: it does not outlive the
        // adapter (a later write that goes keeps it after all)
        if volatile(&item) || !kept { ev["volatile"] = json!(true); }
        self.emit(ev);
        // a bot's conversation the limit holds: the clock moves what waits when the hold is over (botlimit.rs)
        crate::botlimit::queued(self);
        Some(item)
    }
    pub fn queue_remove(&self, id: &str) -> bool {
        // (a message of the host's inbox the owner takes out: it leaves the queue and its ledger says so in one hold of the
        // ledgers, and its id is kept among the ones taken — it is never queued again — botinbox.rs)
        let inbox = self.queue.lock().unwrap().iter().find(|i| i.get("id").and_then(|x| x.as_str()) == Some(id) && crate::botinbox::is_inbox(i)).cloned();
        // (the wake of a wait the owner takes out: the wait is over, and its id stays among the taken ones — botpause.rs)
        let wake = self.queue.lock().unwrap().iter().find(|i| i.get("id").and_then(|x| x.as_str()) == Some(id) && crate::botwaits::is_wake(i)).cloned();
        let held = inbox.as_ref().map(|_| crate::botinbox::hold());
        let (removed, gone) = { let mut q = self.queue.lock().unwrap(); let at = q.iter().position(|i| i.get("id").and_then(|x| x.as_str()) == Some(id)); (at.is_some(), at.map(|i| q.remove(i))) };
        if removed { self.queue_save(); self.emit(json!({ "kind": "unqueued", "id": id })); }
        if let Some(i) = &gone { crate::voicecall::dropped(self, i, true); }
        if let (true, Some(i), Some(h)) = (removed, &inbox, &held) { crate::botinbox::dropped_held(h, self, i, "removed"); self.queue_keep_taken(i); }
        drop(held);
        if let (true, Some(i)) = (removed, &wake) { self.queue_keep_taken(i); crate::botpause::wake_dropped(self, i); }
        // a bot's conversation that waited for a slot with this message may have nothing left to wait with (bots.rs)
        if removed && self.bot_waits() { crate::bots::line_changed(self); }
        // the owner's pause of the queue with nothing left to wait is over
        if removed && self.queue_len() == 0 { self.set_queue_paused(false); }
        removed
    }
    /// "Resume": the owner's pause of the queue is over, and what waits goes — at once when the conversation is at rest, after its turn
    /// when one runs. So does a queue that waits for the usage limit: the owner knows better, or wants to see. Whether there was a pause;
    /// nothing changes without one (a bot's conversation never has it).
    pub(crate) fn queue_resume(self: &Arc<Self>) -> bool {
        let limited = crate::botlimit::let_go(self);
        if self.unpause_queue() { return true }
        if limited && self.status() == Status::Idle { self.drain_queue(); }
        limited
    }
    /// "Clear": every message that waits in the queue leaves it unsent — the feed is told `unqueued` of each —, and the
    /// owner's pause, with nothing left to wait, is over. What is on its way to the engine, or the engine has, is not the
    /// queue's to take back. A bot's conversation of any kind is refused: what waits there is the bot's to settle (its
    /// events, answers and wakes have ways of their own). How many left.
    pub(crate) fn queue_clear(&self) -> Result<usize, QueueRefusal> {
        if self.meta.lock().unwrap().bot.is_some() { return Err(refused(said!("the queue of a bot's chat is not cleared this way"))) }
        let gone = std::mem::take(&mut *self.queue.lock().unwrap());
        if !gone.is_empty() { self.queue_save(); }
        for i in &gone { self.emit(json!({ "kind": "unqueued", "id": i.get("id") })); crate::voicecall::dropped(self, i, true); }
        self.set_queue_paused(false);
        Ok(gone.len())
    }
    /// "Now": an owner's message of the queue handed into the turn that runs, not after it. Claude Code takes a `user` frame
    /// written into its turn with `priority: "next"` at the next request of the same turn — the turn is not cut —, and says so
    /// (`command_lifecycle … started`: the feed gets `steer_read`, once). Only a Claude Code conversation that is no bot's of
    /// any kind, with a live process in a turn (working, or waiting for the owner), and only the owner's own plain message
    /// (`owners_plain`); anything else is refused with why, and nothing changes. The message leaves the queue as a message
    /// handed over does (`queue_taken`: the feed's `unqueued … sent`, in the file as handed until the turn's end), and the
    /// journal's `user` event is the one a message of the queue gets (with the id it went under, `qid`), with `steer: true`
    /// and the uuid it went to the engine under. It starts no turn in the adapter's books — no claim, no flag of the owner's
    /// turn, no slot: it joins the one that runs. When that turn has ended in between, the CLI runs it as a turn of its own,
    /// which its frames tell as any turn. A write that does not go puts it back where it stood.
    pub(crate) async fn queue_now(self: &Arc<Self>, id: &str) -> Result<Value, QueueRefusal> {
        let (agent, bot) = { let m = self.meta.lock().unwrap(); (m.agent.clone(), m.bot.is_some()) };
        if bot { return Err(refused(said!("in a bot's chat a queued message is not handed into the turn that is going on"))) }
        if agent != "claude" { return Err(refused(said!("only Claude Code can be handed a message in the middle of a turn"))) }
        // (a chat that is to change its engine: what waits is written for the next one)
        if let Some(t) = crate::enginemove::next_title(self) { return Err(refused(said!("the message goes to {t} — it waits for the end of the turn"))) }
        let item = self.queue.lock().unwrap().iter().find(|i| i.get("id").and_then(|x| x.as_str()) == Some(id)).cloned().ok_or(QueueRefusal::Missing)?;
        if !owners_plain(&item) { return Err(refused(said!("{} is not handed into the turn that is going on: only a message of the owner can be", queued_what(&item)))) }
        if !self.alive() || self.stopping() { return Err(refused(said!("the chat's process is not running: the message stays in the queue"))) }
        if !matches!(self.status(), Status::Working | Status::Waiting) { return Err(refused(said!("no turn is going on now: the message stays in the queue"))) }
        // taken out of the queue as a hand-over takes one (`drain_now`): on its way it stays in the file
        let at = {
            let mut f = self.flight.lock().unwrap();
            let mut q = self.queue.lock().unwrap();
            let Some(at) = q.iter().position(|i| i.get("id") == item.get("id")) else { return Err(QueueRefusal::Missing) };
            f.push(q.remove(at));
            at
        };
        let content = match item.get("content").cloned().unwrap_or(Value::Null) { Value::String(s) => json!([{ "type": "text", "text": s }]), c => c };
        let uuid = uuid::Uuid::new_v4().to_string();
        // known before the write: the engine may say it has the message before the write returns
        self.steers.lock().unwrap().insert(uuid.clone());
        let frame = json!({ "type": "user", "uuid": uuid, "priority": "next", "parent_tool_use_id": Value::Null, "message": { "role": "user", "content": crate::voicecall::given(&content, &item) } });
        // (a conversation by voice keeps what the engine has in the order it has it: under the lock of its input)
        if let Err(e) = self.write_if(&frame, || { crate::voicecall::steers(self, &uuid, &item); true }).await {
            self.steers.lock().unwrap().remove(&uuid);
            crate::voicecall::steers_not(self, &uuid);
            self.queue_put_back_at(item, at);
            return Err(refused(said!("{e}: the message stays in the queue")))
        }
        let mut ev = json!({ "kind": "user", "content": stored_content(&content), "steer": true, "uuid": uuid });
        if let Some(q) = qid_of(&item) { ev["qid"] = json!(q); }
        crate::voicecall::keep_aloud(&item, &mut ev);
        let ev = self.emit(ev);
        self.queue_taken(&item);
        // (the queue may have nothing left in it now: the owner's pause is over then)
        if self.queue_len() == 0 { self.set_queue_paused(false); }
        Ok(ev)
    }
    /// The engine has a message handed into its turn (`queue_now`): the feed says so, once.
    fn steer_taken(&self, uuid: &str) {
        if self.steers.lock().unwrap().remove(uuid) { crate::voicecall::steered(self, uuid); self.emit(json!({ "kind": "steer_read", "uuid": uuid })); }
    }
    /// The events of a bot that wait in the queue are taken out of it (`bot_event`: a worker's, the one before a
    /// compaction): the conversation is the bot's no more — the owner closed it while they waited for a slot (bots.rs
    /// `look`) —, and what the bot's workers have to say is not for it. What the owner queued stays, and so does the wake of
    /// a wait, which goes where its wait goes (`queue_drop_owed`). How many went.
    pub(crate) fn queue_drop_events(&self) -> usize {
        let gone: Vec<Value> = { let mut q = self.queue.lock().unwrap(); let (gone, keep): (Vec<Value>, Vec<Value>) = std::mem::take(&mut *q).into_iter().partition(|i| i.get("bot_event").is_some() && !crate::botwaits::is_wake(i)); *q = keep; gone };
        if !gone.is_empty() { self.queue_save(); }
        for i in &gone { self.emit(json!({ "kind": "unqueued", "id": i.get("id") })); }
        gone.len()
    }
    /// What the queue holds that a living conversation of the bot is owed — the owner's answers to the bot's questions
    /// (`item_answer`) and the wakes of its waits (botwaits.rs) — is taken out of it: the conversation is the bot's no more,
    /// and an answer goes where its item is now, a wake where its wait is (bots.rs `answers_out`). What went.
    pub(crate) fn queue_drop_owed(&self) -> Vec<Value> {
        let gone: Vec<Value> = { let mut q = self.queue.lock().unwrap(); let (gone, keep): (Vec<Value>, Vec<Value>) = std::mem::take(&mut *q).into_iter().partition(owed); *q = keep; gone };
        if !gone.is_empty() { self.queue_save(); }
        for i in &gone { self.emit(json!({ "kind": "unqueued", "id": i.get("id") })); }
        gone
    }
    /// Whether an owner's answer to the bot's question, or the wake of a wait of the bot, waits in the queue.
    pub(crate) fn queue_has_owed(&self) -> bool { self.queue.lock().unwrap().iter().any(owed) }
    /// Where the message of the queue under the permanent id `key` is (`queue_push_keyed`): Some(false) — it waits, or is on
    /// its way to the engine; Some(true) — the engine has had it (`done`); None — the queue has none under it.
    pub(crate) fn queue_holds(&self, key: &str) -> Option<bool> {
        let f = self.flight.lock().unwrap();
        let q = self.queue.lock().unwrap();
        if q.iter().chain(f.iter()).any(|i| i.get("qid").and_then(|x| x.as_str()) == Some(key)) { return Some(false) }
        self.done.lock().unwrap().iter().any(|d| d == key).then_some(true)
    }
    /// Whether the message the last turn was about waits in the queue once more (`queue_restore`).
    fn goes_again(&self) -> bool { self.or_nothing(self.journal_read(|j| j.last_user(), |l| l.first())).and_then(|e| e["qid"].as_str().map(str::to_string)).is_some_and(|q| self.queue_holds(&q) == Some(false)) }
    /// A message taken out of the queue for a hand-over that did not happen is back at its head, as it was (`drain_now`).
    /// The feed was told nothing of its leaving; it is told the message is there — a view that has read the queue
    /// meanwhile reads it again.
    fn queue_put_back(&self, item: Value) { self.queue_put_back_at(item, 0) }
    /// `queue_put_back` at the place `at` it was taken from (`queue_now` takes one from anywhere in the queue).
    fn queue_put_back_at(&self, item: Value, at: usize) {
        let at = { let mut f = self.flight.lock().unwrap(); let mut q = self.queue.lock().unwrap(); f.retain(|i| i.get("id") != item.get("id")); let at = at.min(q.len()); q.insert(at, item.clone()); at };
        self.queue_save();
        self.emit(json!({ "kind": "queued", "item": bare(&item), "first": at == 0, "again": true }));
    }
    /// The engine has a message of the queue: it leaves the queue's waiting part and stays in the file, marked as handed,
    /// until the turn it began has ended (`queue_answered`); its permanent id is kept among the ones taken — in one write of
    /// the file. The event "the context is nearly full" is not kept: it has a way back of its own (botmem.rs
    /// `flush_orphan`).
    fn queue_taken(&self, item: &Value) {
        {
            let mut f = self.flight.lock().unwrap();
            // (a message of the host's inbox waits for the end of its turn since it left the queue: `ending_hold`)
            f.retain(|i| i.get("id") != item.get("id"));
            if item.pointer("/bot_event/type").and_then(|t| t.as_str()) != Some(crate::bots::FLUSH_EVENT) { self.handed.lock().unwrap().push(item.clone()); }
            if let Some(k) = item.get("qid").and_then(|q| q.as_str()) { let mut d = self.done.lock().unwrap(); if !d.iter().any(|x| x == k) { d.push_back(k.to_string()); } while d.len() > QUEUE_DONE_MAX { d.pop_front(); } }
        }
        self.queue_save();
        self.emit(json!({ "kind": "unqueued", "id": item.get("id"), "sent": true }));
    }
    /// The own id of the message of the queue under the permanent id `key` (`queue_remove` takes it by that one); None — none
    /// waits under it.
    pub(crate) fn queue_id_of(&self, key: &str) -> Option<String> { self.queue.lock().unwrap().iter().find(|i| i.get("qid").and_then(|x| x.as_str()) == Some(key)).and_then(|i| i.get("id").and_then(|x| x.as_str()).map(str::to_string)) }
    /// The permanent id of a message given up is kept among the ones taken, as if its engine had had it: what queues it again
    /// by that id (the clock, for the wake of a wait) does not.
    pub(crate) fn queue_keep_taken(&self, item: &Value) {
        let Some(k) = item.get("qid").and_then(|q| q.as_str()) else { return };
        { let mut d = self.done.lock().unwrap(); if !d.iter().any(|x| x == k) { d.push_back(k.to_string()); } while d.len() > QUEUE_DONE_MAX { d.pop_front(); } }
        self.queue_save();
    }
    /// A turn has ended (`record_result`): what of the queue the engine had is processed, and leaves the file. What that was.
    fn queue_answered(&self) -> Vec<Value> {
        let had = std::mem::take(&mut *self.handed.lock().unwrap());
        if !had.is_empty() { self.queue_save(); }
        had
    }
    /// A message of the queue on its way that leaves it unsent, and what the feed is told of it (in the owner's language),
    /// with its text: what it was stays to be read.
    fn queue_dropped(&self, item: &Value, note: Option<String>) {
        self.flight.lock().unwrap().retain(|i| i.get("id") != item.get("id"));
        self.queue_save();
        self.emit(json!({ "kind": "unqueued", "id": item.get("id") }));
        crate::voicecall::dropped(self, item, false);
        if let Some(message) = note { self.emit(dropped_note(item, message)); }
    }
    /// A message of the queue that could not be handed over (`drain_now`), by what is known of it. Nothing reached the
    /// engine — its process is gone or on its way out, its input closed: the message is back at the head of the queue and
    /// leaves after the next start, as it was. The engine did not take it — refused it, or could not be handed it: back at
    /// the head as well, with one more try counted (`tries`); at the `QUEUE_TRIES`-th it leaves the queue, and the feed says
    /// what did not reach the engine and why. The engine may have it — the request went out, and no answer came: a
    /// system's event goes again, counted the same way (the bot checks what it is told against what it knows: a second one
    /// does no harm); the owner's message, and another bot's, does not — it leaves the queue, and the feed says it may not
    /// have reached the engine, with its text. Nothing is dropped without a word. Nor is anything handed over again at
    /// once: the next look at the queue does it. The event "the context is nearly full" has a way back of its own: it is
    /// given back, and is due again after the next turn (bots.rs) — not kept in the queue as well.
    fn queue_failed(self: &Arc<Self>, mut item: Value, e: &anyhow::Error, bot: Option<&str>, marks: &Value) {
        self.answering_failed(bot);
        tracing::warn!("session {}: a message of the queue was not sent: {e:#}", self.short_id());
        if marks.pointer("/bot_event/type").and_then(|t| t.as_str()) == Some(crate::bots::FLUSH_EVENT) {
            self.queue_dropped(&item, None);
            return crate::bots::not_prompted(self, marks)
        }
        let unanswered = e.downcast_ref::<Unanswered>().is_some();
        if !unanswered && (!self.alive() || self.stopping() || e.downcast_ref::<InputGone>().is_some()) { return self.queue_put_back(item) }
        let (what, why) = (queued_what(&item), crate::bots::one_line(&format!("{e:#}"), 200));
        // (the owner's answer to the bot's question goes again as a system's event does: the bot checks it against its item,
        // and the owner could not send it once more — the question is answered, botitems.rs)
        if unanswered && item.get("bot_event").is_none() && item.get("item_answer").is_none() {
            // a bot's own conversation answers as the bot; a worker of a bot, as any conversation, as an agent
            let whose = if self.meta.lock().unwrap().bot.as_ref().map(|b| b.is_chat()).unwrap_or(false) { t!("the bot's") } else { t!("the agent's") };
            // (a message of the host's inbox: may have reached the engine — the host does not send it again, and it is kept among
            // the ones taken: botinbox.rs)
            if crate::botinbox::is_inbox(&item) { crate::botinbox::dropped(self, &item, "unknown"); self.queue_keep_taken(&item); }
            return self.queue_dropped(&item, Some(t!("{what} may not have reached the engine ({why}) — check {whose} answer and send the message again if need be")))
        }
        // (a refusal under the mark of the limit is no try: the limit holds the queue until its reset, botlimit.rs)
        if crate::botlimit::limited(self) { return self.queue_put_back(item) }
        let tries = item.get("tries").and_then(|t| t.as_u64()).unwrap_or(0) + 1;
        // (the owner's answer to the bot's question gives its question back to its item, and the feed says so: botitems.rs `lost`)
        if tries >= QUEUE_TRIES && item.get("item_answer").is_some() { self.queue_dropped(&item, None); return crate::botitems::lost(self, item, t!("the engine did not take it {tries} times in a row (the last time — {why})")) }
        // (the wake of a wait given up is kept among the ones taken: the clock does not queue it again, and its wait is over — botwaits.rs)
        if tries >= QUEUE_TRIES && crate::botwaits::is_wake(&item) { self.queue_keep_taken(&item); }
        if tries >= QUEUE_TRIES { crate::botinbox::dropped(self, &item, "refused"); return self.queue_dropped(&item, Some(t!("{what} did not reach the engine and was taken off the queue: the engine did not take it {tries} times in a row (the last time — {why})"))) }
        item["tries"] = json!(tries);
        self.queue_put_back(item);
    }
    /// The queue as it is now into its file, whole: written next to it, to the disk, renamed over it. Nothing waiting and
    /// nothing taken — no file; a message kept out of it (`volatile`) is left out. One write at a time, each of the queue
    /// as it is when the write begins: the last one is never older than what it follows. A write that does not go is said
    /// once in the feed, until one goes again: what waits is not on the disk, and the owner is not to think it is.
    /// Whether it went. The caller holds no lock of the queue.
    fn queue_save(&self) -> bool {
        let wrote = {
            let mut size = self.queue_file.lock().unwrap();
            let (items, done): (Vec<Value>, Vec<String>) = {
                let f = self.flight.lock().unwrap();
                let q = self.queue.lock().unwrap();
                let h = self.handed.lock().unwrap();
                let d = self.done.lock().unwrap();
                let handed = h.iter().filter(|i| !volatile(i)).map(|i| { let mut i = i.clone(); i["handed"] = json!(true); i });
                (f.iter().chain(q.iter()).filter(|i| !volatile(i)).cloned().chain(handed).collect(), d.iter().cloned().collect())
            };
            let path = self.dir.join(QUEUE_FILE);
            let wrote = if items.is_empty() && done.is_empty() {
                match std::fs::remove_file(&path) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(0) }
            } else {
                serde_json::to_vec(&json!({ "v": 1, "items": items, "done": done })).map_err(std::io::Error::other).and_then(|body| write_synced(&path, &body).map(|_| body.len() as u64))
            };
            wrote.map(|n| *size = n)
        };
        match wrote {
            Ok(()) => { self.save_failed.store(false, Ordering::Relaxed); true }
            Err(e) => {
                tracing::warn!("session {}: the queue was not written to the disk ({e}) — what waits in it will not survive a restart of agentd", self.short_id());
                if !self.save_failed.swap(true, Ordering::Relaxed) { self.note(&t!("the chat's queue was not written to the disk ({}): what waits in it will not survive a restart of agentd until writing works again", crate::bots::one_line(&e.to_string(), 200))); }
                false
            }
        }
    }
    /// The queue as its file left it (`load`). No file — nothing waits: the `queued` lines without a pair of a journal of
    /// before are not brought back. A file that cannot be read is kept as `queue.json.bad`, the queue is empty, and the
    /// feed says so. A message the journal says the engine had already — one of its last `user` events carries the id it
    /// went under — is processed when the turn it began has ended (a `result` after that event): it does not go again,
    /// whether the file still had it waiting (the adapter went before the file was written) or marked as handed (before
    /// the turn's end was written). When the turn has not ended — the adapter went in the middle of it —, a system's event
    /// goes again, ahead of what waits, with one more try counted (at `QUEUE_TRIES` it leaves the queue with a word); the
    /// owner's message and another bot's do not. Nor does the event "the context is nearly full", which has a way back of
    /// its own (botmem.rs `flush_orphan`).
    fn queue_restore(&self) {
        let path = self.dir.join(QUEUE_FILE);
        // what the load says of the queue is no activity of the conversation: it is written as of the journal's last event,
        // so a conversation quiet for a week does not look active now (`was_live`, the clock's day)
        let quiet = self.active_ms();
        let said = |mut ev: Value| { ev["ts"] = json!(quiet); self.emit(ev); };
        let read = match read_plain(&path, 2 * QUEUE_FILE_MAX) {
            Ok(None) => return,
            Ok(Some(b)) => serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()),
            Err(why) => Err(why),
        };
        let fits = |v: &Value| v.is_object() && v.get("items").map(|i| i.is_array()).unwrap_or(true) && v.get("done").map(|d| d.is_array()).unwrap_or(true);
        let file = match read.and_then(|v| if fits(&v) { Ok(v) } else { Err(said!("not the right form").into()) }) {
            Ok(v) => v,
            Err(why) => {
                let kept = std::fs::rename(&path, self.dir.join(format!("{QUEUE_FILE}.bad"))).is_ok();
                tracing::warn!("session {}: the queue was not read from the disk: {why}", self.short_id());
                said(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": t!("the chat's queue was not read from the disk ({}): the messages that waited in it are not restored{}", crate::bots::one_line(&why, 200), if kept { t!(" — the file is kept beside the journal as queue.json.bad") } else { "" }) } }));
                return
            }
        };
        let mut done: std::collections::VecDeque<String> = file.get("done").and_then(|d| d.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect()).unwrap_or_default();
        let items: Vec<Value> = file.get("items").and_then(|i| i.as_array()).cloned().unwrap_or_default();
        let total = items.len();
        // the ids the journal's last messages went under, each with the number of its event
        let seen: HashMap<String, u64> = if items.is_empty() { Default::default() } else {
            self.or_nothing(self.journal_read(|j| j.pick_last(|e| e.kind == Kind::User && !e.is_sub(), QUEUE_SEEN, 16 << 20, 8 << 20), |l| l.values())).iter().filter_map(|e| Some((e.get("qid")?.as_str()?.to_string(), seq_of(e)?))).collect()
        };
        // whether the turn a message went to the engine in has ended: a `result` after its `user` event
        let answered = |seq: u64| self.journal.lock().unwrap().any_since(|e| e.seq().map(|q| q <= seq).unwrap_or(false), |e| e.kind == Kind::Result);
        let taken = |done: &mut std::collections::VecDeque<String>, item: &Value| if let Some(k) = item.get("qid").and_then(|q| q.as_str()) { if !done.iter().any(|d| d == k) { done.push_back(k.to_string()); } };
        let (mut again, mut kept, mut left, mut gave_up) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for mut item in items {
            if item.get("id").and_then(|i| i.as_str()).is_none() || item.get("content").is_none() { continue }
            let handed = item.get("handed").and_then(|h| h.as_bool()) == Some(true);
            if let Some(o) = item.as_object_mut() { o.remove("handed"); }
            if item.pointer("/bot_event/type").and_then(|t| t.as_str()) == Some(crate::bots::FLUSH_EVENT) { if !handed { left.push((item, false)); } continue }
            match qid_of(&item).and_then(|q| seen.get(q).copied()) {
                // the engine had it, and the turn it began has ended: processed (the feed was told it went, unless agentd went
                // before that)
                Some(seq) if answered(seq) => { taken(&mut done, &item); if !handed { left.push((item, true)); } }
                // the engine had it, and agentd went before its turn ended: a system's event goes again — the bot checks it
                // against what it knows, a second one does no harm —, counted, so that one whose turn takes agentd down every
                // time does not go round for ever; so does the owner's answer to a question (the bot checks it against its item);
                // the owner's message and another bot's do not
                Some(_) if item.get("bot_event").is_some() || item.get("item_answer").is_some() => {
                    let tries = item.get("tries").and_then(|t| t.as_u64()).unwrap_or(0) + 1;
                    item["tries"] = json!(tries);
                    // (a wake given up is kept among the ones taken: its engine had it every time, and the clock does not queue it
                    // again — its wait is over, botwaits.rs)
                    // (… and of a turn of a room it is told that it is one given again: the owner's order is such an event there)
                    if tries >= QUEUE_TRIES { if crate::botwaits::is_wake(&item) { taken(&mut done, &item); } gave_up.push(item) } else { crate::botroom::told_again(&mut item); again.push(item) }
                }
                Some(_) => { taken(&mut done, &item); if !handed { left.push((item, true)); } }
                // handed so long ago that its event is not among the journal's last messages: its turn is long over
                None if handed => {}
                None => kept.push(item),
            }
        }
        while done.len() > QUEUE_DONE_MAX { done.pop_front(); }
        let changed = kept.len() != total;
        // what goes again goes first: it was taken before what waits
        let back: Vec<Value> = again.iter().map(bare).collect();
        again.extend(kept);
        *self.queue.lock().unwrap() = again;
        *self.done.lock().unwrap() = done;
        *self.queue_file.lock().unwrap() = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if changed { self.queue_save(); }
        // the feed is told what left the queue: sent, what the engine had; unsent, the event before a compaction and an
        // event given up; and what is back in it
        for (item, sent) in left { said(if sent { json!({ "kind": "unqueued", "id": item.get("id"), "sent": true }) } else { json!({ "kind": "unqueued", "id": item.get("id") }) }); }
        for item in gave_up {
            said(json!({ "kind": "unqueued", "id": item.get("id") }));
            // the owner's answer: its question goes back to its item at the start, and the feed says so then (botitems.rs)
            if item.get("item_answer").is_some() { self.lost.lock().unwrap().push((item, t!("agentd stopped in the middle of its turn {QUEUE_TRIES} times in a row"))); continue }
            said(dropped_note(&item, t!("{} was taken off the queue: agentd stopped in the middle of its turn {QUEUE_TRIES} times in a row", queued_what(&item))));
        }
        for (i, item) in back.into_iter().enumerate() { said(json!({ "kind": "queued", "item": item, "first": i == 0, "again": true })); }
    }
    /// After the answer — the next message from the queue (if there are no pending
    /// permissions). A conversation of a bot takes it only with one of the bot's slots (bots.rs `may_drain`): without
    /// one the queue stays as it is, and the conversation is called again when a slot is free.
    pub(crate) fn drain_queue(self: &Arc<Self>) {
        // the budget of a bot's conversation first: a queue it holds is nothing to the gate (botwaits.rs)
        let _ = crate::botwaits::held(self);
        if let Some(pass) = crate::bots::may_drain(self) { self.drain_now(pass); }
    }
    /// `drain_queue` past the gate of a bot's conversations, with the pass it was let through with: the next message goes
    /// to the engine of a conversation at rest — one whose turn has begun meanwhile (an event that came in the very
    /// moment the turn of another message began) gets it after that turn, not in it; one whose process is on its way out
    /// keeps it for the start that follows (a write to it is refused, `write_turn`). On its way the message stays in the
    /// queue's file, and the journal's event of it carries the id it goes under (`qid_of`): it leaves the file, and the
    /// feed says `unqueued … sent`, once the engine has it — not before. Left for later on the way (`prompt_now`: the
    /// process is starting, the engine's turn is still open), it is back where it stood, ahead of what waits behind it.
    /// One that could not be handed over goes by what is known of it (`queue_failed`).
    pub(crate) fn drain_now(self: &Arc<Self>, pass: crate::bots::Pass) {
        // a chat that is to change its engine: nothing goes to the one it has — it moves for what waits, when it may (enginemove.rs)
        if crate::enginemove::chosen(self) { pass.done(false); return crate::enginemove::go(self, false) }
        // a bot's conversation whose budget holds the bot's events: the owner's message goes past them (botwaits.rs); one the
        // limit of its account holds: nothing goes but what goes past it (botlimit.rs)
        let over = crate::botwaits::over(self);
        let limit = crate::botlimit::limit_hold(self);
        // (… and the owner's pause looked at again under the lock the message is taken under: "Stop everything" puts it,
        // then waits for what is on its way — nothing it holds is taken after that: botpause.rs `lets_go`)
        let paused = crate::botpause::key_of(self);
        // (… and a chat that is no bot's, whose turn the limit cut: the next message would end there too — it waits for the reset)
        let limited = crate::botlimit::queue_until(self).is_some();
        // (a room's: not while ■ is being carried out, nor into a turn Claude Code makes by itself, whose end would pass for the number's: botroom.rs)
        let held = crate::botroom::holds_back(self);
        let next = {
            let mut f = self.flight.lock().unwrap();
            let mut q = self.queue.lock().unwrap();
            // (… and the owner's stop of a turn holds the whole queue of a conversation that is no bot's, until the owner's word:
            // `Meta::queue_paused` — looked at under these locks, as `interrupt` sets it before the stop goes)
            if limited && !q.is_empty() { self.queue_limited.store(true, Ordering::SeqCst); }
            if q.is_empty() || !self.pending.lock().unwrap().is_empty() || self.status() != Status::Idle || self.stopping() || self.queue_paused() || held || limited { None } else if let Some(at) = crate::botlimit::next_of(&q, over, limit.as_ref()).filter(|at| crate::botpause::lets_go(&paused, &q, *at)) { let item = q.remove(at); f.push(item.clone()); let taken = self.ending_hold(&item); Some((item, taken)) } else { None }
        };
        // (nothing to hand over after all: the pass goes unused, and a bot's conversation gives the slot it was let
        // through with back)
        if let Some((item, taken)) = next {
            // the turn this item starts answers it — known at once, before the task below runs: a bot's second message
            // must not slip in while the first is on its way to the engine (botconv.rs)
            let bot = item.pointer("/from_bot/id").and_then(|b| b.as_str()).map(str::to_string);
            *self.answering.lock().unwrap() = bot.clone();
            let me = self.clone();
            tokio::spawn(async move {
                // the owner's answer to the bot's question goes to no engine of a conversation that is no living one of the bot
                // any more (the owner started the chat anew, changed the bot's engine): it leaves the queue, its debt stays on
                // the item, and it goes where the item is now (bots.rs `astray`, botitems.rs `astray`)
                // … nor does the wake of a wait: its wait goes where its item is, or is over with the conversation (botwaits.rs);
                // nor the owner's message of the host's inbox: it is this conversation's, and is not delivered (botinbox.rs)
                // (the ledger of the host's inbox says so before the message leaves the queue)
                if crate::bots::astray(&me, &item) { me.ending_give_back(&item, taken); if crate::botinbox::is_inbox(&item) { crate::botinbox::astray(&me, &item); } me.queue_dropped(&item, None); if item.get("item_answer").is_some() { crate::botitems::astray(&me, &item); } else if !crate::botinbox::is_inbox(&item) { crate::botwaits::astray(&me, &item); } return pass.done(false) }
                let content = item.get("content").cloned().unwrap_or(Value::Null);
                let marks = marks_of(&item);
                let mut extra = if marks.is_object() { marks.clone() } else { json!({}) };
                if let Some(q) = qid_of(&item) { extra["qid"] = json!(q); }
                crate::voicecall::keep_aloud(&item, &mut extra);
                let sent = me.prompt_now(content, extra).await;
                let went = handed_over(&sent);
                // (a hand-over that did not happen: the message is no turn's — `ending_hold`)
                if !went { me.ending_give_back(&item, taken); }
                match sent {
                    // (the engine has the owner's answer: its debt is paid — off the queue's locks, botitems.rs `taken`; the wake of
                    // a wait: the wait is over, botwaits.rs `taken`)
                    Ok(Sent::Handed(ev)) => {
                        me.queue_taken(&item); crate::botitems::taken(&me, &item); crate::botwaits::taken(&me, &item); crate::botinbox::taken(&me, &item, ev.get("seq").and_then(|s| s.as_u64()));
                        // (the process has gone before this was known: the turn of a number of a room, still on its way then, is over — `end_inbox`)
                        if !me.alive() { me.end_inbox_cut(me.status()); }
                    }
                    Ok(Sent::Later(..)) => me.queue_put_back(item),
                    // (it may go as soon as what holds it back is over, and nobody else would look at it then)
                    Ok(Sent::Held(..)) => { me.queue_put_back(item); pass.done(false); return me.drain_queue() }
                    // nothing reached the engine: back where it stood (the event before a compaction goes its own way back)
                    Ok(Sent::Gone(..)) => me.queue_failed(item, &InputGone(said!("the agent's process is not running").into()).into(), bot.as_deref(), &marks),
                    Err(e) => me.queue_failed(item, &e, bot.as_deref(), &marks),
                }
                pass.done(went);
            });
        }
    }

    /// Editing a sent message (Claude): the journal is cut to the previous answer, the process is restarted with
    /// `--resume-session-at <answer uuid>`, the new text goes as a regular turn. Editing the first message starts the
    /// conversation over under a new provider id. Returns the event of the sent message.
    pub async fn edit(self: &Arc<Self>, seq: u64, content: Value) -> Result<Value> {
        self.not_retired()?;
        if self.meta.lock().unwrap().agent != "claude" { bail!(said!("editing messages is supported only on Claude Code — use a fork")); }
        // whether the event is a message of the owner, the index tells; the answer before it is one line of the file
        let ok_user = self.journal.lock().unwrap().any(|e| e.seq() == Some(seq) && e.kind == Kind::User && !e.is_sub());
        if !ok_user { bail!(said!("event {seq} is not a user message")); }
        if let Some(why) = self.before_change(seq, EDIT_BEFORE).or_else(|| crate::enginemove::leaving_refusal(self, crate::enginemove::EDIT_LEAVING)) { bail!(why) }
        let anchor = if seq > 1 { self.anchor_uuid(seq - 1)? } else { None };
        // after a change of engine, before the present one has answered anything: it begins its conversation anew, and is told what was
        // said before it (`Engines::owed`)
        let from = if anchor.is_none() { self.engine_before()? } else { None };
        // … and so it does where it has begun anew by itself, its record gone: of what was said before that there is nothing to go back to in it
        let lost = anchor.is_none() && from.is_none() && self.journal.lock().unwrap().any(|e| e.counts_anew());
        // nothing else starts the conversation from the stop to the start from the point of the edit (`raise`)
        let one = self.raising.lock().await;
        if self.alive() {
            self.stop()?;
            if !self.wait_exit(std::time::Duration::from_secs(10)).await { bail!(said!("the chat's process did not stop in 10 s")); }
        }
        {
            let mut j = self.journal.lock().unwrap();
            j.truncate(&self.dir, seq - 1)?;
        }
        // (what is cut is cut from the file of the whole talk too: the next retelling makes it anew)
        crate::retell::forget_file(&self.dir);
        // (nothing is left before the message: the chat starts over, as any whose first message is edited)
        let (lost, told_by_bot) = (lost && self.spoken(), self.told_by_its_bot());
        self.recount_usage();
        let mut cut = json!({ "kind": "history_truncated", "at": seq - 1, "anchor": anchor });
        if from.is_some() || lost { cut["cost_from"] = json!(0.0); }
        self.emit(cut);
        {
            let mut m = self.meta.lock().unwrap();
            match (&anchor, from) {
                // (whether the message that carried a retelling is among what stays is not known: better twice than never)
                (Some(a), _) => { m.resume_at = Some(a.clone()); if let Some(t) = m.engine.as_mut().and_then(|e| e.tried.as_mut()) { t.kept = false; } }
                // (what the chat had before stays, and so does what it cost; the conversation left here is this chat's still)
                (None, Some(from)) => other_conversation(&mut m, Some(Owed { why: "engine".into(), from: Some(from), since: None })),
                (None, None) if lost => other_conversation(&mut m, (!told_by_bot).then(|| Owed { why: "lost".into(), ..Owed::default() })),
                (None, None) => {
                    // (its record stays on the disk: this chat's, and no other chat is made of it — the chat's own id is known without this)
                    let was = m.provider_session_id.replace(uuid::Uuid::new_v4().to_string()).filter(|w| *w != m.id);
                    m.transcript = None; m.synced_lines = Some(0); m.usage_base = None;
                    if let Some(w) = was { let mut e = m.engine.take().map(|b| *b).unwrap_or_default(); e.former("claude", &w); m.engine = Some(Box::new(e)); }
                }
            }
        }
        if lost && told_by_bot { crate::bots::began_anew(self); }
        // the conversation starts over: a bot's chat gets its start text anew at the first request (bots.rs)
        if anchor.is_none() { crate::bots::conversation_restarted(self); }
        // … or goes back to the answer before the edit: the engine forgets what came after it, the note of the items given
        // after it too — the next message gives it again (botitems.rs)
        if anchor.is_some() { crate::botitems::note_reset(self); }
        self.save_meta();
        self.spawn(anchor.is_some()).await?;
        drop(one);
        self.prompt(content).await
    }

    /// Recompute usage and the last text from the journal (after
    /// truncation).
    fn recount_usage(&self) {
        let base = self.meta.lock().unwrap().usage_base.clone();
        // only the `result` events are read, and the lines the count begins anew at — the index tells which lines they are
        let read = self.journal_read(|j| j.pick(|e| e.kind == Kind::Result || e.counts_anew()), |results| {
            let mut totals = Totals::new(base.as_ref());
            results.each(|_, ev| { totals.note(&ev); true })?;
            Ok(totals)
        });
        match read {
            Ok(totals) => {
                *self.usage.lock().unwrap() = totals.usage;
                *self.last_total_cost.lock().unwrap() = totals.last_total;
                *self.last_text.lock().unwrap() = totals.last_text;
            }
            Err(e) => tracing::error!("session {}: the journal cannot be read, the spending was not counted anew: {e:#}", self.id().chars().take(8).collect::<String>()),
        }
    }

    /// uuid of the last assistant answer in the journal not later than `at_seq` — the point up to which the history is
    /// kept; none from before the engine's present conversation began (`anchor_in`).
    fn anchor_uuid(&self, at_seq: u64) -> Result<Option<String>> {
        self.journal_read(|j| j.last(|e| e.counts_anew() || answers_by(e, at_seq)), |line| anchor_in(line, at_seq))
    }

    /// Why event `seq` is no point to go back to — `what` is what would be done there —: it stands before the last change of engine, and what
    /// was said there is another engine's conversation. None — it may be. Asked before anything is stopped (main.rs `session_edit`,
    /// `session_fork`) and again where it is done.
    pub(crate) fn before_change(&self, seq: u64, what: crate::i18n::Text) -> Option<crate::i18n::Said> {
        let at = self.journal.lock().unwrap().summary().divider?;
        (seq < at).then(|| said!("this message is from before the change to {}: {what} — nothing was changed", crate::engines::title(&self.meta.lock().unwrap().agent)))
    }

    /// The engine the chat had before its last change of engine, as the divider names it. None — it has had one.
    fn engine_before(&self) -> Result<Option<String>> {
        Ok(self.journal_read(|j| j.last(|e| e.kind == Kind::Engine), |l| l.first())?.as_ref().and_then(crate::enginemove::left_at).map(str::to_string))
    }

    /// Stop a Claude Code background task (control `stop_task`): the CLI answers with
    /// `task_notification`/`task_updated`.
    pub async fn stop_task(&self, task_id: &str) -> Result<Value> {
        if !self.alive() { bail!(said!("the chat is not running")); }
        if self.meta.lock().unwrap().agent != "claude" { bail!(said!("only Claude Code has background tasks")); }
        self.control(json!({ "subtype": "stop_task", "task_id": task_id })).await
    }

    /// Permission answer: allow (with modified input or answers to questions) or deny with a reason. A question of the agent is
    /// allowed only with an answer (`NoAnswer`): without one it would get its question back, and the owner could answer it no more.
    #[allow(clippy::too_many_arguments)]
    pub async fn answer(self: &Arc<Self>, request_id: &str, behavior: &str, updated_input: Option<Value>, message: Option<String>, answers: Option<Value>, remember: bool, scope: Option<String>, permissions: Option<Value>) -> Result<Value> {
        self.answer_by(None, request_id, behavior, updated_input, message, answers, remember, scope, permissions).await
    }
    /// … given on device `by`: a word of the app's own, which the line of the feed carries — the other devices of the owner say by it that it was not they.
    #[allow(clippy::too_many_arguments)]
    pub async fn answer_by(self: &Arc<Self>, by: Option<String>, request_id: &str, behavior: &str, updated_input: Option<Value>, message: Option<String>, answers: Option<Value>, remember: bool, scope: Option<String>, permissions: Option<Value>) -> Result<Value> {
        let by = by.filter(|b| (1..=40).contains(&b.len()) && b.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')));
        let told = |mut ev: Value| { if let Some(b) = &by { ev["by"] = json!(b); } self.emit(ev) };
        let p = {
            // (looked at and taken under one lock: of two answers at once one has the request)
            let mut pending = self.pending.lock().unwrap();
            let p = pending.get(request_id).ok_or_else(|| anyhow!(said!("no request {request_id} is waiting")))?;
            // (what the agent would be given: `answers` take the place of the ones in the input, and Codex is given nothing else; an ACP
            // engine's request has options, not questions)
            let given = answers.as_ref().or_else(|| updated_input.as_ref().filter(|_| p.kind == "claude").and_then(|i| i.get("answers")));
            if behavior == "allow" && p.tool_name == "AskUserQuestion" && p.kind != "acp" && !answered(given) { return Err(anyhow::Error::new(NoAnswer)) }
            pending.remove(request_id).unwrap()
        };
        if p.kind == "acp" {
            let rid = p.rpc_id.clone().unwrap_or(Value::Null);
            self.acp_answer(&p, &rid, behavior, remember).await?;
            let ev = told(json!({ "kind": "permission_result", "request_id": request_id, "tool_name": p.tool_name, "behavior": behavior, "remember": remember }));
            self.answered_all();
            return Ok(ev);
        }
        if p.kind.starts_with("codex") {
            let rid = p.rpc_id.clone().unwrap_or(Value::Null);
            self.codex_answer(&p, &rid, behavior, answers, remember).await?;
            let ev = told(json!({ "kind": "permission_result", "request_id": request_id, "tool_name": p.tool_name, "behavior": behavior, "remember": remember }));
            if self.pending.lock().unwrap().is_empty() { self.codex_decided(); }
            return Ok(ev);
        }
        let response = match behavior {
            "allow" => {
                let mut input = updated_input.unwrap_or_else(|| p.input.clone());
                if let Some(a) = answers { input["answers"] = a; if input.get("questions").is_none() { input["questions"] = p.input.get("questions").cloned().unwrap_or(json!([])); } }
                let mut r = json!({ "behavior": "allow", "updatedInput": input });
                // "remember": CLI rule suggestions (`permission_suggestions`) go as updatedPermissions with the chosen
                // scope — session (this process only), localSettings (the project's .claude/settings.local.json),
                // userSettings (~/.claude/settings.json); explicit `permissions` beat the suggestions
                // a dispatcher's chat (bots.rs): the only request of its that reaches the owner is a question, and its answer
                // changes no permissions — not the mode, not a rule, not a directory
                let dispatcher = crate::bots::dispatcher_chat(self);
                let mut perms: Vec<Value> = if dispatcher { Vec::new() } else { permissions.as_ref().and_then(|p| p.as_array()).cloned().unwrap_or_default() };
                if perms.is_empty() && remember && !dispatcher {
                    let dest = match scope.as_deref() { Some("session") => "session", Some("user") => "userSettings", _ => "localSettings" };
                    let mut suggestions = p.suggestions.as_ref().and_then(|s| s.as_array()).cloned().unwrap_or_default();
                    // remembered is what the owner saw — the rules. Beside the rule of `rm x.txt` the CLI suggests its directory and the
                    // mode `acceptEdits`: with those the next file is written without a question, and in a project it stays so. An edit
                    // has no rule to show, the mode is what it suggests, and its button says "Allow always"
                    let rule = |s: &Value| s.get("type").and_then(|t| t.as_str()) == Some("addRules");
                    if suggestions.iter().any(rule) { suggestions.retain(rule); }
                    for mut sug in suggestions { sug["destination"] = json!(dest); perms.push(sug); }
                }
                if !perms.is_empty() { r["updatedPermissions"] = json!(perms); }
                r
            }
            "deny" => json!({ "behavior": "deny", "message": message.unwrap_or_else(|| "Denied by the user".into()) }),
            other => bail!(said!("behavior: allow | deny, got {other}")),
        };
        let rules = permission_rules(response.get("updatedPermissions"));
        self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": response } })).await?;
        crate::voicecall::granted(self, response.get("updatedPermissions"));
        let ev = told(json!({ "kind": "permission_result", "request_id": request_id, "tool_name": p.tool_name, "behavior": behavior, "remember": remember, "scope": scope, "rules": rules.iter().map(|(t, c)| if c.is_empty() { t.clone() } else { format!("{t}({c})") }).collect::<Vec<_>>() }));
        // other pending requests the remembered rules cover — approve ourselves ("Allow & remember"). None that came before the last
        // change of the mode: "Accept edits" lets `rm` go by itself, so there `npm test && rm -rf build` is named by `npm test *` alone,
        // and in the manual mode it would run without a question
        if behavior == "allow" && !rules.is_empty() {
            let since = self.mode_seq.load(Ordering::Relaxed);
            let others: Vec<Pending> = self.pending.lock().unwrap().values().filter(|q| q.kind == "claude" && q.seq > since && rules_cover(&rules, q.suggestions.as_ref())).cloned().collect();
            for q in others {
                self.pending.lock().unwrap().remove(&q.request_id);
                if self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": q.request_id, "response": { "behavior": "allow", "updatedInput": q.input } } })).await.is_ok() {
                    self.emit(json!({ "kind": "permission_result", "request_id": q.request_id, "tool_name": q.tool_name, "behavior": "allow", "auto": true }));
                }
            }
        }
        self.answered_all();
        Ok(ev)
    }
    /// No request waits for the owner any more: the agent goes on with its turn. A chat at rest stays so — the turn that asked is over, or it was a
    /// subagent in the background: nothing would end the work the chat was said to be at, and a message, a move to another engine would wait for ever.
    fn answered_all(self: &Arc<Self>) {
        if !self.pending.lock().unwrap().is_empty() { return }
        // (in a room so does one between two turns that a subagent has made wait: stopped with its turn, it would leave the chat at work for good, and the room
        // waiting for it — botroom.rs)
        if crate::botroom::is_room(self) && self.rests_without_a_turn() { return }
        if self.status() == Status::Waiting { self.set_status(Status::Working); }
    }
    /// Nobody waits for the answer to a request any more (`control_cancel_request` of Claude Code, `serverRequest/resolved` of Codex): the turn that asked was
    /// stopped, or a hook has answered. The card leaves the screen, and holds nothing: neither the queue nor a move to another engine.
    pub(crate) fn request_gone(self: &Arc<Self>, request_id: &str) {
        if self.pending.lock().unwrap().remove(request_id).is_none() { return }
        crate::voicecall::withdrawn(self, request_id);
        self.answered_all();
        if self.status() == Status::Idle && self.pending.lock().unwrap().is_empty() { crate::enginemove::go(self, false); self.drain_queue(); }
    }

    /// A line into the workspace-wide usage journal: one per `result`, with the same seq as in the session
    /// journal.
    /// What a conversation by voice through the gate has cost (voicecall/live.rs): a line of the workspace's journal of spending, of the voice's own model, as long as it
    /// was — in no sum of the chat's or of a bot's, whose limits are of the work (`voice`, bots.rs `spent_since`). Its number is no event's: they are far below it.
    pub(crate) fn voice_spent(&self, model: &str, ms: u64, usd: f64) {
        let ts = now_ms();
        let rec = json!({ "session": self.id(), "agent": "live", "voice": true, "ts": ts, "seq": ts, "model": model, "usage": {}, "total_cost_usd": usd, "cost_usd": usd, "duration_ms": ms, "num_turns": 0 });
        if let (Ok(mut f), Ok(mut line)) = (std::fs::OpenOptions::new().create(true).append(true).open(&self.usage_log), serde_json::to_vec(&rec)) { line.push(b'\n'); let _ = f.write_all(&line); }
    }

    fn append_usage(&self, ev: &Value) {
        let meta = self.meta.lock().unwrap().clone();
        let mut rec = json!({
            "session": meta.id, "agent": meta.agent, "provider_session_id": meta.provider_session_id, "ts": ev.get("ts"), "seq": ev.get("seq"),
            "usage": ev.get("usage"), "model_usage": ev.get("model_usage"), "total_cost_usd": ev.get("total_cost_usd"), "cost_usd": ev.get("cost_usd"), "duration_ms": ev.get("duration_ms"), "num_turns": ev.get("num_turns"),
        });
        // a bot's turn names its bot: the day budget counts it even after the session is deleted (bots.rs `spent_since`)
        if let Some(b) = &meta.bot { rec["bot"] = json!(b.id); }
        // and carries its estimate, or the model nothing could be estimated for (bots.rs `price_turn`), next to `cost_usd`,
        // which is the engine's own and the only money the core's ledger reads from a line; and what the whole turn spent,
        // where its engine's `usage` is not that (bots.rs `turn_spent`), next to `usage`, which the ledger reads
        for k in ["cost_est_usd", "unpriced", "usage_turn"] { if let Some(v) = ev.get(k) { rec[k] = v.clone(); } }
        // the line whole, with one `write` (as the session's own journal is written): the journal is one for the workspace,
        // turns of several conversations end at the same moment, and a line written piece by piece mixes with another's —
        // neither reads then, and both turns are gone from a bot's day and from the core's ledger
        if let (Ok(mut f), Ok(mut line)) = (std::fs::OpenOptions::new().create(true).append(true).open(&self.usage_log), serde_json::to_vec(&rec)) {
            line.push(b'\n');
            let _ = f.write_all(&line);
        }
    }

    pub async fn interrupt(self: &Arc<Self>) -> Result<Value> {
        // the turn the owner stops ends `stopped` for the messages of the host's inbox it had (`record_result_with`), whatever its
        // `result` says — Claude Code's says `success` (… and, in a room, one Claude Code has begun by itself, which the status
        // does not show yet: botroom.rs `stop`)
        let ran = matches!(self.status(), Status::Working | Status::Waiting) || crate::botroom::in_its_own_turn(self);
        if ran { self.stop_asked.store(true, Ordering::Relaxed); }
        let (agent, bot) = { let m = self.meta.lock().unwrap(); (m.agent.clone(), m.bot.is_some()) };
        // the owner's stop of a turn that runs, in a conversation that is no bot's, holds what waits in its queue: it does not go
        // by itself after the stopped turn, it waits for the owner's word (`Meta::queue_paused`). Set before the stop goes, so
        // the end of the turn it brings finds it. Bots' conversations and workers keep their own ways (botpause.rs)
        if ran && !bot && self.queue_len() > 0 { self.set_queue_paused(true); }
        let r = if agent == "codex" { self.codex_interrupt().await } else if crate::engines::is_acp(&agent) { self.acp_interrupt().await } else if crate::engines::is_agy(&agent) { self.agy_interrupt().await } else { self.control(json!({ "subtype": "interrupt" })).await };
        // a stop that was refused — Codex has not named the turn yet — stopped nothing: the turn goes on to its own end, and its answer or
        // its failure is told as such. One nobody answered may have gone: it stays asked
        let r = r.inspect_err(|e| if ran && !e.is::<Unanswered>() { self.stop_asked.store(false, Ordering::Relaxed); })?;
        self.emit(json!({ "kind": "interrupt" }));
        // … and the subagents the stopped turn left working stop with it: Claude Code runs every Agent call in the background and does
        // not stop them for an interrupt (the probe of 2.1.337). Once the engine took the interrupt, each top-level subagent gets
        // `stop_task` (it stops the subagent's own commands too) — apart, so the answer to the owner does not wait for them, errors left
        // aside. Commands left in the background run on: the owner stops those by hand (a bot's conversation keeps them — its worker's
        // result may wait for one —, but in a room, whose ■ stops all of it: botroom.rs)
        if ran && (!bot || crate::botroom::is_room(self)) && agent == "claude" { self.stop_agents(); }
        Ok(r)
    }
    /// `stop_task` to every top-level subagent of the running process (`interrupt`), each at once and none waited for.
    pub(crate) fn stop_agents(self: &Arc<Self>) {
        let ids: Vec<String> = self.tasks.lock().unwrap().values()
            .filter(|t| t.get("task_type").and_then(|x| x.as_str()) == Some("local_agent") && t.get("owned_by_subagent") != Some(&Value::Bool(true)))
            .filter_map(|t| t.get("task_id").and_then(|x| x.as_str()).map(str::to_string)).collect();
        if ids.is_empty() { return }
        let me = self.clone();
        tokio::spawn(async move { futures_util::future::join_all(ids.iter().map(|id| me.stop_task(id))).await; });
    }

    /// Model change: Claude — control `set_model`; Codex — remembered, goes with the next `turn/start`.
    /// Own name: empty — back to the auto-title; the journal is untouched, the registry — through the
    /// hub
    pub fn set_label(&self, label: Option<String>) -> Value {
        let label = label.map(|l| l.trim().chars().take(80).collect::<String>()).filter(|l| !l.is_empty());
        { let mut m = self.meta.lock().unwrap(); m.label = label.clone(); }
        self.save_meta();
        crate::hub::touch();
        json!({ "ok": true, "label": label, "title": self.meta.lock().unwrap().title })
    }
    pub async fn set_model(&self, model: Option<String>, context_window: Option<u64>) -> Result<Value> {
        self.not_retired()?;
        let agent = self.meta.lock().unwrap().agent.clone();
        let is_codex = agent == "codex";
        let is_acp = crate::engines::is_acp(&agent) || crate::engines::is_agy(&agent);
        let model = if is_codex || is_acp { model } else { model.map(|m| self.claude_model_for(&m)) };
        let one = self.codex_change(|m| m.model = model.clone()).await?;
        // a stopped session: remember it, on resume it goes as the --model flag (flags at start)
        let r = if is_acp && !crate::engines::is_agy(&agent) && self.alive() { self.acp_set_model(model.as_deref()).await? } else if is_codex || is_acp || !self.alive() { json!({ "ok": true, "applied": "next_start" }) } else { self.control(json!({ "subtype": "set_model", "model": model })).await? };
        // (Claude Code tries the model by a request first, and stays on the one it has when that is refused: "… · model not changed", 2.1.358)
        if r.get("subtype").and_then(|s| s.as_str()) == Some("error") { bail!(said!("Claude Code did not change the model: {}", r.get("error").and_then(|e| e.as_str()).map_or_else(|| said!("no reason given"), |e| e.chars().take(300).collect::<String>().into()))) }
        { let mut m = self.meta.lock().unwrap(); m.model = model.clone(); m.context_window = context_window; }
        self.save_meta();
        self.emit(json!({ "kind": "model", "model": model }));
        self.codex_changed(one).await?;
        Ok(r)
    }

    /// Model effort: Claude — control `apply_flag_settings {effortLevel}` on a live process and `--effort` at the next
    /// start; Codex — `effort` in the next `turn/start`. An empty value — the model default.
    pub async fn set_effort(&self, effort: Option<String>) -> Result<Value> {
        self.not_retired()?;
        let (agent, alive) = (self.meta.lock().unwrap().agent.clone(), self.alive());
        let is_claude = agent == "claude";
        let one = self.codex_change(|m| m.effort = effort.clone()).await?;
        // DeepSeek Harness: an option of its live session (acp.rs `acp_set_effort`), and at the next start from the record
        let r = if is_claude && alive { self.control(json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": effort } })).await? } else if crate::dsh::is(&agent) && alive { self.acp_set_effort(effort.as_deref()).await? } else { json!({ "ok": true }) };
        self.meta.lock().unwrap().effort = effort.clone();
        self.save_meta();
        self.emit(json!({ "kind": "effort", "effort": effort }));
        self.codex_changed(one).await?;
        Ok(r)
    }

    /// Own thinking budget (Claude): control `set_max_thinking_tokens` on a live process, MAX_THINKING_TOKENS at start.
    pub async fn set_thinking(&self, tokens: Option<u64>) -> Result<Value> {
        if self.meta.lock().unwrap().agent != "claude" { bail!(said!("the thinking budget can be set only on Claude Code")); }
        let r = if self.alive() { self.control(json!({ "subtype": "set_max_thinking_tokens", "max_thinking_tokens": tokens })).await? } else { json!({ "ok": true, "applied": "next_start" }) };
        self.meta.lock().unwrap().max_thinking_tokens = tokens;
        self.save_meta();
        self.emit(json!({ "kind": "thinking", "max_thinking_tokens": tokens }));
        Ok(r)
    }

    /// Prompt cache TTL (Claude): live — control `apply_flag_settings {promptCacheTtl}` (the CLI's flag-settings key),
    /// at start — CLAUDE_CODE_PROMPT_CACHE_TTL. The CLI itself gives 1h to subscribers and 5m to key/gate; here the
    /// owner chooses.
    pub async fn set_cache_ttl(&self, ttl: Option<String>) -> Result<Value> {
        if self.meta.lock().unwrap().agent != "claude" { bail!(said!("the TTL of the prompt cache can be set only on Claude Code")); }
        let r = if self.alive() { self.control(json!({ "subtype": "apply_flag_settings", "settings": { "promptCacheTtl": ttl } })).await? } else { json!({ "ok": true, "applied": "next_start" }) };
        self.meta.lock().unwrap().cache_ttl = ttl.clone();
        self.save_meta();
        self.emit(json!({ "kind": "cache_ttl", "ttl": ttl }));
        Ok(r)
    }

    /// Service tier. Codex: `fast` — fast mode, goes into the next `turn/start` as serviceTier. Claude Code: fast mode
    /// (`set_claude_fast`). The other engines have no tiers.
    pub async fn set_tier(&self, tier: Option<String>) -> Result<Value> {
        self.not_retired()?;
        let agent = self.meta.lock().unwrap().agent.clone();
        if agent == "claude" { return self.set_claude_fast(tier).await }
        if agent != "codex" {
            let title = crate::engines::get(&agent).map(|e| e.title).unwrap_or(agent.as_str());
            bail!(said!("{title} has no fast mode — only Claude Code and Codex have it"));
        }
        let one = self.codex_change(|m| m.service_tier = tier.clone()).await?;
        self.meta.lock().unwrap().service_tier = tier.clone();
        self.save_meta();
        self.emit(json!({ "kind": "tier", "tier": tier }));
        self.codex_changed(one).await?;
        Ok(json!({ "ok": true, "applied": "next_turn" }))
    }

    /// Fast mode of a Claude Code conversation (`set_tier`): `fast` (and `priority`, taken as the same) — on, none or
    /// `default` — off. In headless mode the CLI keeps fast mode off until the SDK opts in (init's
    /// `fast_mode_disabled_reason` = `sdk_opt_in_required`); the opt-in is its flag setting `fastMode`, control
    /// `apply_flag_settings` (`fast_control`). A live process gets it now, and the setting is kept only once the CLI took
    /// it — its refusal (an old CLI that takes no flag settings) leaves the record as it was and is the answer; a stopped
    /// one keeps it for its next start (`claude_fast_at_start`). Stored as `service_tier`, `fast` or none, as Codex's tier is.
    /// Taken is not on: whether the CLI turned it on, its turns say (`claude_fast_said`). Every change stored — a new attempt
    /// or the mode turned off — forgets why the last attempt left it off (`Meta::fast_off`).
    async fn set_claude_fast(&self, tier: Option<String>) -> Result<Value> {
        let on = match tier.as_deref() {
            Some("fast" | "priority") => true,
            None | Some("default") => false,
            Some(t) => bail!(said!("Claude Code has no tier {t}: there is the fast mode (fast) and the usual one (default)")),
        };
        let r = if self.alive() {
            // a turn that runs while it is asked for began in the usual mode: its end is not taken for the CLI's answer.
            // Marked before the request goes, so an end that comes in the meantime finds it
            let mid_turn = on && matches!(self.status(), Status::Working | Status::Waiting);
            if mid_turn { self.fast_mid_turn.store(true, Ordering::Relaxed); }
            let refused = match self.control(fast_control(on)).await { Ok(r) => control_refused(&r), Err(e) => Some(format!("{e:#}")) };
            if let Some(e) = refused {
                if mid_turn { self.fast_mid_turn.store(false, Ordering::Relaxed); }
                bail!(said!("Claude Code did not accept the fast mode: {e}"))
            }
            json!({ "ok": true, "applied": "now" })
        } else { json!({ "ok": true, "applied": "next_start" }) };
        let stored = on.then(|| "fast".to_string());
        { let mut m = self.meta.lock().unwrap(); m.service_tier = stored.clone(); m.fast_off = None; }
        self.save_meta();
        self.emit(json!({ "kind": "tier", "tier": stored }));
        Ok(r)
    }

    /// What a frame of the running Claude Code process — a turn's `system/init` or its `result` (`end`) — says of the fast
    /// mode asked for. Measured with Claude Code 2.1.337:
    /// - `initialize` answers `fast_mode_state: "off"`, `fast_mode_disabled_reason: "sdk_opt_in_required"`; the models
    ///   `default`, `opus` and `claude-fable-5-2` have `supportsFastMode: true`, `sonnet` and `haiku` false;
    /// - control `apply_flag_settings {"settings": {"fastMode": true}}` answers `{"subtype": "success"}`, and `get_settings`
    ///   shows `effective.fastMode: true` after it;
    /// - yet every turn after that said, in its `system/init` and its `result` frames, top-level `fast_mode_state: "off"`
    ///   with `fast_mode_disabled_reason: "preference"`, and its assistant message's `usage.speed` was `"standard"`;
    ///   starting with `--settings {"fastMode": true}` changed nothing (then `initialize` itself says `preference`).
    /// So the CLI taking the setting is not fast mode on. A frame of the main agent (no `parent_tool_use_id`) that says
    /// `off` while the conversation keeps fast mode means the CLI left it off: the setting is dropped, the CLI's reason is
    /// kept (`Meta::fast_off`), and the feed says so — once per attempt, as the setting is gone after it. `on` and
    /// `cooldown` (fast mode throttled, not refused) change nothing; nor does a frame that does not say. The end of a turn
    /// that was running when fast mode was asked for (`fast_mid_turn`) is passed by.
    fn claude_fast_said(&self, v: &Value, end: bool) {
        if v.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) { return }
        // a turn's start lets go of the mark of the turn before it; that turn's own end is passed by, once
        let mid_turn = self.fast_mid_turn.swap(false, Ordering::Relaxed);
        if end && mid_turn { return }
        if v.get("fast_mode_state").and_then(|s| s.as_str()) != Some("off") { return }
        let reason = v.get("fast_mode_disabled_reason").and_then(|r| r.as_str()).map(str::trim).filter(|r| !r.is_empty()).unwrap_or(t!("no reason given")).to_string();
        {
            let mut m = self.meta.lock().unwrap();
            if m.service_tier.as_deref() != Some("fast") { return }
            m.service_tier = None;
            m.fast_off = Some(reason.clone());
        }
        tracing::info!("session {}: fastMode was accepted, but Claude Code left it off: {reason}", self.short_id());
        self.save_meta();
        self.emit(json!({ "kind": "tier", "tier": Value::Null }));
        self.note(&t!("the fast mode did not turn on: Claude Code left it off (the CLI's reason: {reason}). The chat goes on in the usual mode"));
    }

    /// Fast mode saved for a Claude Code conversation, given to its new process (`claude_start`): after the CLI has
    /// answered `initialize` and before the first message goes to it — the conversation is still `Starting`, which holds
    /// the queue. A refusal (or no answer in `FAST_AT_START`) does not fail the start: the conversation goes on in the
    /// usual mode, the setting is dropped, and the feed says why. A process gone before its answer changes nothing: its
    /// end is in the journal, and the next start tries again.
    async fn claude_fast_at_start(&self) {
        if self.meta.lock().unwrap().service_tier.as_deref() != Some("fast") { return }
        let why = match tokio::time::timeout(FAST_AT_START, self.control(fast_control(true))).await {
            Ok(Ok(r)) => match control_refused(&r) { Some(e) => e, None => return },
            Ok(Err(e)) => { tracing::warn!("session {}: fastMode at the start: {e:#}", &self.id()[..8]); return }
            Err(_) => t!("no answer in {} s", FAST_AT_START.as_secs()),
        };
        tracing::warn!("session {}: fastMode at the start was not accepted: {why}", &self.id()[..8]);
        { self.meta.lock().unwrap().service_tier = None; }
        self.save_meta();
        self.emit(json!({ "kind": "tier", "tier": Value::Null }));
        self.note(&t!("the fast mode is not on — Claude Code did not accept it: {why}. The chat goes on in the usual mode"));
    }

    /// Arbitrary provider request for the UI: Claude — control_request (`get_context_usage`, `file_suggestions`,
    /// `get_usage`…), Codex — app-server JSON-RPC (`{method, params}`). The provider's answer as is.
    pub async fn control_request(&self, req: Value) -> Result<Value> {
        if !self.alive() { bail!(said!("the chat is not running — resume it")); }
        if self.meta.lock().unwrap().agent == "codex" {
            let method = req.get("method").and_then(|m| m.as_str()).ok_or_else(|| anyhow!(said!("Codex needs {{method, params}}")))?.to_string();
            let mut params = req.get("params").cloned().unwrap_or(json!({}));
            if params.get("threadId").is_none() { if let Some(tid) = self.codex.lock().unwrap().thread_id.clone() { params["threadId"] = json!(tid); } }
            self.codex_call(&method, params).await
        } else {
            let ask_ctx = req.get("subtype").and_then(|s| s.as_str()) == Some("get_context_usage");
            let r = self.control(req).await?;
            // the engine's own count of the context: kept, so the bot's panel shows it without asking again
            if ask_ctx { *self.ctx_engine.lock().unwrap() = Some((now_ms(), r.get("response").cloned().unwrap_or_else(|| r.clone()))); }
            Ok(r)
        }
    }

    /// The CLI's answer to `initialize` as the journal has it — the `response` of the last `initialized` event (null — there
    /// is none, or none since the chat changed its engine). The journal knows where that event is; its one line is read.
    fn initialized(&self) -> Value {
        self.or_nothing(self.journal_read(|j| j.last_initialized(), |l| l.first())).and_then(|e| e.get("response").cloned()).unwrap_or(Value::Null)
    }

    /// Whether a message is a command of the engine — `/compact`, `/context`, a skill by its name. It is one only as it was written: with a text of ours behind
    /// it the engine takes it all for words. By the list the engine gives of them (`initialize`, `available_commands_update`); Claude Code that has given none
    /// yet — by its look (retell.rs `command`).
    fn names_a_command(&self, content: &Value, agent: &str) -> bool {
        let text = event_text(&json!({ "content": content }));
        let text = text.trim();
        if !crate::retell::command(text) { return false }
        let list = if agent == "claude" { self.initialized()["commands"].as_array().cloned().unwrap_or_default() } else if crate::engines::is_acp(agent) { self.acp.lock().unwrap().commands.clone() } else { return false };
        let name = text[1..].split(char::is_whitespace).next();
        let is = |v: &Value| v.as_str().map(|n| n.trim_start_matches('/')) == name;
        if list.is_empty() { agent == "claude" } else { list.iter().any(|c| is(&c["name"]) || c["aliases"].as_array().is_some_and(|a| a.iter().any(is))) }
    }

    /// Session capabilities for the UI (provider adapters): models and slash commands from the installed Claude CLI's
    /// `initialize` (or the Codex list), effort levels, modes, current Codex context.
    pub fn caps(&self) -> Value {
        let mut v = self.caps_inner();
        // what the routes take from this conversation, exactly as they decide it — the app shows "Now" and the controls of the
        // queue's pause only where they are taken: the tail of a file (`fs_tail`) always; the owner's pause of the queue
        // (`queue_pause`) unless it is a bot's conversation of any kind; a message of the queue handed into the running turn
        // (`steer`) only on Claude Code, and not in a bot's conversation (`queue_now`)
        let (agent, bot) = { let m = self.meta.lock().unwrap(); (m.agent.clone(), m.bot.is_some()) };
        if let Some(o) = v.as_object_mut() {
            // the servers this conversation's engine gets (a server may be off for it; Antigravity gets none)
            o.insert("mcp".into(), json!(crate::mcp::count_for(&agent)));
            o.insert("fs_tail".into(), json!(true));
            o.insert("queue_pause".into(), json!(!bot));
            o.insert("steer".into(), json!(agent == "claude" && !bot));
            // … and whether the chat may change its engine in place (enginemove.rs): the route says why a chat may not
            o.insert("engine_switch".into(), json!(crate::enginemove::ENGINE_SWITCH));
            // a conversation by voice: `yes`, or the code of why this chat has none — its page shows the button by it
            o.insert("voice_call".into(), json!(crate::voicecall::can(self)));
        }
        v
    }
    fn caps_inner(&self) -> Value {
        let meta = self.meta.lock().unwrap().clone();
        if let Some(refusal) = crate::engines::retired_error(&meta.agent) {
            // a retired engine (engines.rs `RETIRED`): nothing to choose and nothing to run — the app shows the history and,
            // in place of the composer, `retired`
            return json!({
                "provider": meta.agent, "protocol": "retired", "retired": refusal, "models": [], "commands": [], "efforts": [], "effort_hints": {}, "default_effort": Value::Null, "tiers": [],
                "effort": meta.effort, "max_thinking_tokens": Value::Null, "service_tier": Value::Null, "cache_ttl": Value::Null,
                "modes": [], "mode_options": [], "current_mode": meta.permission_mode, "model": meta.model, "token_usage": Value::Null, "context_window": meta.context_window, "acp_usage": Value::Null,
                "account": Value::Null, "output_style": Value::Null, "fast_mode": Value::Null, "bypass_allowed": false, "auth_methods": [], "config_options": [],
                "features": { "commands": false, "files": false, "effort": false, "fast": false, "fast_reason": Value::Null, "edit": false, "fork": false, "cache": false, "thinking": false, "compact": false },
            });
        }
        if crate::engines::is_agy(&meta.agent) {
            // Antigravity (agy.rs): models — the gate catalog, modes and efforts — its own, context — from the usage
            // of the last step
            let gate_ids: Vec<String> = self.dir.parent().and_then(|p| std::fs::read(p.join(GATE_MODELS)).ok()).and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok()).unwrap_or_default();
            let a = self.agy_caps(&meta, &gate_ids);
            return json!({
                "provider": meta.agent, "protocol": "agy", "models": a["models"], "commands": [], "efforts": a["efforts"], "effort_hints": a["effort_hints"], "default_effort": Value::Null, "tiers": [],
                "effort": meta.effort, "max_thinking_tokens": Value::Null, "service_tier": Value::Null, "cache_ttl": Value::Null,
                "modes": a["modes"], "mode_options": a["mode_options"], "current_mode": a["current_mode"], "model": a["model"], "token_usage": Value::Null, "context_window": a["context_window"], "acp_usage": a["acp_usage"],
                "account": Value::Null, "output_style": Value::Null, "fast_mode": Value::Null, "bypass_allowed": true, "auth_methods": [], "config_options": [],
                "features": { "commands": false, "files": false, "effort": true, "fast": false, "fast_reason": Value::Null, "edit": false, "fork": false, "cache": false, "thinking": false },
            });
        }
        if crate::engines::is_acp(&meta.agent) {
            // ACP engine: models and modes — from the agent, no efforts or tiers, commands — its slash commands
            let a = self.acp_caps(&meta);
            // DeepSeek Harness: the levels of the session's model (its `reasoning_effort` option; none for a model without
            // them), no commands, and "without asking" only where the workspace's policy lets a conversation go unasked
            let dsh = crate::dsh::is(&meta.agent);
            return json!({
                "provider": meta.agent, "protocol": "acp", "models": a["models"], "commands": a["commands"], "efforts": a["efforts"], "effort_hints": a["effort_hints"], "default_effort": if dsh { a["default_effort"].clone() } else { Value::Null }, "tiers": [],
                "effort": if dsh { a["effort"].clone() } else { json!(meta.effort) }, "max_thinking_tokens": Value::Null, "service_tier": Value::Null, "cache_ttl": Value::Null,
                "modes": a["modes"], "mode_options": a["mode_options"], "current_mode": a["current_mode"], "model": a["model"], "token_usage": Value::Null, "context_window": a["context_window"], "acp_usage": a["acp_usage"],
                "account": Value::Null, "output_style": Value::Null, "fast_mode": Value::Null, "bypass_allowed": !dsh || bypass_allowed(), "auth_methods": a["auth_methods"], "config_options": a["config_options"],
                // (`images`: whether a message may carry a picture — what the agent said of it, acp.rs `images_taken`; the
                // other engines' features do not name it, and the app offers the clip as it did)
                "features": { "commands": !dsh, "files": false, "effort": a["has_effort"] == true, "fast": false, "fast_reason": Value::Null, "edit": false, "fork": false, "cache": false, "thinking": false, "images": a["images"] },
            });
        }
        let is_codex = meta.agent == "codex";
        // (what Claude Code said of itself: Codex says nothing so, and a chat that has changed its engine may have the other's word)
        let mut init = if is_codex { Value::Null } else { self.initialized() };
        if init.is_null() && !is_codex { if let Some(parent) = self.dir.parent() { init = std::fs::read(parent.join("claude-init.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null); } }
        let codex_models: Vec<Value> = if is_codex {
            let mut l = self.codex.lock().unwrap().models.clone();
            if l.is_empty() { if let Some(parent) = self.dir.parent() { l = std::fs::read(parent.join("codex-models.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(); } }
            l
        } else { Vec::new() };
        let models = if is_codex {
            if codex_models.is_empty() { json!([{ "value": "gpt-6-astra", "label": "GPT-6-Astra", "efforts": ["low", "medium", "high", "xhigh", "max", "ultra"], "default": true }, { "value": "gpt-5.5", "label": "GPT-5.5", "efforts": ["low", "medium", "high", "xhigh"] }, { "value": "gpt-oss-120b-medium", "label": "gpt-oss-120b", "efforts": ["low", "medium", "high"] }]) } else { json!(codex_models.iter().filter(|m| m.get("hidden").and_then(|h| h.as_bool()) != Some(true)).cloned().collect::<Vec<_>>()) }
        } else {
            // context window: `[1m]` in the id or "1M context" in the description — 1 000 000; native 1M families (fable-5, opus-5,
            // sonnet-5) — also 1 000 000: with a subscription CLI 2.1.291 reports get_context_usage.maxTokens = 1e6 for them even
            // without the tag (catalog descriptions say nothing about the window), through API/gate agentd sets the `[1m]` tag
            // itself on selection (claude_model_for); otherwise 200 000
            let window = |m: &Value| -> u64 {
                let resolved = m.get("resolvedModel").and_then(|v| v.as_str()).unwrap_or("");
                let text = format!("{} {} {}", m.get("value").and_then(|v| v.as_str()).unwrap_or(""), resolved, m.get("description").and_then(|v| v.as_str()).unwrap_or(""));
                if text.contains("[1m]") || text.to_ascii_lowercase().contains("1m context") { 1_000_000 }
                else if !resolved.is_empty() && normalize_claude_model(resolved) != resolved { 1_000_000 }
                else { 200_000 }
            };
            let mut list: Vec<Value> = init.get("models").and_then(|m| m.as_array()).cloned().unwrap_or_default().into_iter().map(|m| json!({
                "value": m.get("value"), "label": m.get("displayName"), "description": m.get("description"), "resolved": m.get("resolvedModel"),
                "efforts": m.get("supportedEffortLevels"), "fast": m.get("supportsFastMode"), "context": window(&m),
            })).collect();
            // the CLI catalog gives "model / model (1M context)" pairs only for Opus and Sonnet; for Fable the `[1m]` alias is
            // accepted too and gives a 1 000 000 window (verified through the gate) — we add such an entry ourselves
            let fable_1m: Vec<Value> = list.iter().filter(|m| {
                let v = m.get("value").and_then(|v| v.as_str()).unwrap_or("");
                v.starts_with("claude-fable") && !v.contains("[1m]") && !list.iter().any(|o| o.get("value").and_then(|x| x.as_str()) == Some(&format!("{v}[1m]")))
            }).map(|m| {
                let v = m.get("value").and_then(|v| v.as_str()).unwrap_or("");
                let label = m.get("label").and_then(|l| l.as_str()).unwrap_or("Fable");
                json!({ "value": format!("{v}[1m]"), "label": format!("{label} (1M context)"), "description": format!("{label} with 1M context"), "resolved": Value::Null, "efforts": m.get("efforts"), "fast": m.get("fast"), "context": 1_000_000 })
            }).collect();
            if let Some(pos) = list.iter().position(|m| m.get("value").and_then(|v| v.as_str()).map(|v| v.starts_with("claude-fable")).unwrap_or(false)) { for (i, f) in fable_1m.into_iter().enumerate() { list.insert(pos + 1 + i, f); } }
            // native 1M: one entry with the `[1m]` tag (1 000 000 window), no duplicate "Fable ·
            // 200k"
            let mut seen = std::collections::HashSet::new();
            list = list.into_iter().map(|mut m| {
                let v = m.get("value").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let nv = normalize_claude_model(&v);
                if nv != v { m["value"] = json!(nv); m["context"] = json!(1_000_000); if m.get("resolved").map(|r| r.is_null()).unwrap_or(true) { m["resolved"] = json!(v); } }
                m
            }).filter(|m| seen.insert(m.get("value").and_then(|x| x.as_str()).unwrap_or("").to_string())).collect();
            if list.is_empty() { json!([{ "value": "opus", "label": "Opus", "context": 200000 }, { "value": "opus[1m]", "label": "Opus (1M context)", "context": 1000000 }, { "value": "claude-fable-5-2", "label": "Fable", "context": 200000 }, { "value": "claude-fable-5-2[1m]", "label": "Fable (1M context)", "context": 1000000 }, { "value": "sonnet", "label": "Sonnet", "context": 200000 }, { "value": "sonnet[1m]", "label": "Sonnet (1M context)", "context": 1000000 }, { "value": "haiku", "label": "Haiku", "context": 200000 }]) } else { json!(list) }
        };
        let commands = if is_codex {
            json!([{ "name": "model", "argumentHint": "<model>", "description": t!("Model for the next turns") }, { "name": "effort", "argumentHint": "<low|medium|high|xhigh>", "description": t!("Reasoning effort for the next turns") }, { "name": "mode", "argumentHint": "<on-request|untrusted|never>", "description": t!("Approval policy") }])
        } else {
            init.get("commands").cloned().unwrap_or(json!([]))
        };
        let codex = self.codex.lock().unwrap();
        // reasoning levels and tiers — those of the selected Codex model (or of the default model from the catalog) when the session
        // model is in the catalog; the Codex catalog does not know a gate model (gpt-oss-…) — then take the levels and tiers of the
        // default model
        let by_default = || models.as_array().and_then(|a| a.iter().find(|m| m.get("default").and_then(|d| d.as_bool()) == Some(true)).cloned());
        let cur_model = models.as_array().and_then(|a| a.iter().find(|m| meta.model.as_deref().map(|id| m.get("value").and_then(|v| v.as_str()) == Some(id)).unwrap_or(false)).cloned()).or_else(by_default);
        let codex_efforts = cur_model.as_ref().and_then(|m| m.get("efforts").cloned()).filter(|e| e.as_array().map(|a| !a.is_empty()).unwrap_or(false)).unwrap_or(json!(["low", "medium", "high", "xhigh"]));
        let effort_hints = cur_model.as_ref().and_then(|m| m.get("effort_hints").cloned()).unwrap_or(json!({}));
        let tiers = cur_model.as_ref().and_then(|m| m.get("tiers").cloned()).unwrap_or(json!([]));
        // fast mode: Codex — the tiers of the current model; Claude Code — the CLI's catalogue has a model that supports it
        // (`supportsFastMode`): the opt-in its headless mode waits for is ours to send (`set_claude_fast`), so the reason init
        // gives (`sdk_opt_in_required`) is said only while no model of the catalogue can run fast
        // …and only that reason is ours to lift: any other one the CLI gives (the account, the organisation) stays in force
        // …and not after the CLI took it and left it off in a turn all the same (`claude_fast_said`): then its reason is said,
        // until a new attempt
        let why_off = init.get("fast_mode_disabled_reason").and_then(|r| r.as_str());
        let fast = if is_codex { cur_model.as_ref().and_then(|m| m.get("tiers")).and_then(|t| t.as_array()).map(|a| !a.is_empty()).unwrap_or(true) } else { claude_fast_models(&init) && matches!(why_off, None | Some("sdk_opt_in_required")) && meta.fast_off.is_none() };
        let fast_reason = if is_codex || fast { Value::Null } else { json!(meta.fast_off.as_deref().or(why_off).unwrap_or("sdk_opt_in_required")) };
        json!({
            "provider": meta.agent, "models": models, "commands": commands,
            "efforts": if is_codex { codex_efforts } else { json!(["low", "medium", "high", "xhigh", "max", "ultracode"]) },
            "effort_hints": if is_codex { effort_hints } else { json!({ "low": t!("quick, no long deliberation"), "medium": t!("balanced"), "high": t!("thinks deeper"), "xhigh": t!("very deep"), "max": t!("maximum: many tokens, long answers"), "ultracode": t!("xhigh + workflow orchestration") }) },
            "default_effort": cur_model.as_ref().and_then(|m| m.get("default_effort").cloned()).unwrap_or(Value::Null),
            "tiers": if is_codex { tiers } else { json!([]) },
            "effort": meta.effort, "max_thinking_tokens": meta.max_thinking_tokens, "service_tier": meta.service_tier, "cache_ttl": meta.cache_ttl,
            "modes": if is_codex { json!(["on-request", "untrusted", "never"]) } else { json!(["default", "acceptEdits", "plan", "auto", "bypassPermissions", "dontAsk"]) },
            "token_usage": if is_codex { codex.last_usage.clone().unwrap_or(Value::Null) } else { Value::Null },
            "context_window": if is_codex { json!(codex.context_window) } else { json!(meta.context_window) },
            "account": init.get("account"), "output_style": init.get("output_style"), "fast_mode": init.get("fast_mode_state"),
            "bypass_allowed": is_codex || bypass_allowed(),
            "features": { "commands": true, "files": true, "effort": true, "fast": fast, "fast_reason": fast_reason, "thinking": !is_codex, "compact": !is_codex },
        })
    }

    /// Permission mode: Claude — control `set_permission_mode`; Codex — approvalPolicy and sandboxPolicy of the next turn (codex::approval,
    /// codex::sandbox_policy).
    pub async fn set_permission_mode(&self, mode: &str) -> Result<Value> {
        self.not_retired()?;
        let agent = self.meta.lock().unwrap().agent.clone();
        let is_codex = agent == "codex";
        if crate::engines::is_agy(&agent) {
            // agy: the mode is a start flag; on a live session it applies through a restart at the next
            // message
            if !["default", "acceptEdits", "plan", "auto", "bypassPermissions", "dontAsk"].contains(&mode) { bail!(said!("Antigravity has no mode {mode}")); }
            self.meta.lock().unwrap().permission_mode = Some(mode.to_string());
            self.save_meta();
            self.emit(json!({ "kind": "permission_mode", "mode": mode }));
            return Ok(json!({ "ok": true, "mode": mode, "applied": if self.alive() { "next_message" } else { "next_start" } }));
        }
        if crate::dsh::is(&agent) {
            // DeepSeek Harness (dsh.rs `modes`): its process is the same in both — a request for a way out of its sandbox is
            // the owner's to answer, or granted by the adapter; that takes effect with the next such request
            let stored = crate::dsh::mode_of(Some(mode), true);
            if !["default", "bypassPermissions", "dontAsk"].contains(&mode) { bail!(said!("DeepSeek Harness has no mode {mode}: there are “ask” and “without asking”")); }
            if stored == "bypassPermissions" && !bypass_allowed() { bail!(said!("the bypass mode is turned off by the workspace's policy (managed-settings) — the owner turns it on in Settings → Permissions")); }
            let stored = if mode == "dontAsk" { mode } else { stored };
            self.meta.lock().unwrap().permission_mode = Some(stored.to_string());
            self.save_meta();
            self.emit(json!({ "kind": "permission_mode", "mode": stored }));
            return Ok(json!({ "ok": true, "mode": stored, "applied": "live" }));
        }
        if crate::engines::is_acp(&agent) {
            let r = if self.alive() { self.acp_set_mode(mode).await? } else { json!({ "ok": true, "applied": "next_start" }) };
            let stored = r.get("mode").and_then(|m| m.as_str()).unwrap_or(mode).to_string();
            self.meta.lock().unwrap().permission_mode = Some(stored.clone());
            self.save_meta();
            self.emit(json!({ "kind": "permission_mode", "mode": stored }));
            return Ok(r);
        }
        // a dispatcher's chat stays in the modes that ask (the route answers 409 first, main.rs `session_mode`)
        if !crate::bots::dispatcher_mode_ok(mode) && crate::bots::dispatcher_chat(self) { bail!(crate::bots::MODE_REFUSED); }
        if !is_codex && mode == "bypassPermissions" && !bypass_allowed() { bail!(said!("the bypass mode is turned off by the workspace's policy (managed-settings) — the owner turns it on in Settings → Permissions")); }
        let one = self.codex_change(|m| m.permission_mode = Some(mode.to_string())).await?;
        let r = if is_codex || !self.alive() { json!({ "ok": true, "applied": "next_start" }) } else {
            self.control(json!({ "subtype": "set_permission_mode", "mode": mode })).await.map_err(|e| if e.to_string().contains("bypass") { anyhow!(said!("the CLI refused the bypass mode: {e}")) } else { e })?
        };
        self.meta.lock().unwrap().permission_mode = Some(mode.to_string());
        self.save_meta();
        let ev = self.emit(json!({ "kind": "permission_mode", "mode": mode }));
        self.mode_seq.store(seq_of(&ev).unwrap_or(0), Ordering::Relaxed);
        self.codex_changed(one).await?;
        Ok(r)
    }

    /// Wait for a process that is starting to have started — or not — for at most `timeout`: whether it is past its start
    /// (bots.rs `message_worker`: what the start of a worker found is told in the answer).
    pub(crate) async fn wait_started(&self, timeout: std::time::Duration) -> bool {
        let mut rx = self.status.subscribe();
        let _ = tokio::time::timeout(timeout, async { while *rx.borrow_and_update() == Status::Starting { if rx.changed().await.is_err() { break } } }).await;
        self.status() != Status::Starting
    }

    /// Wait for the process to stop (after stop) for at most `timeout`; returns whether it
    /// stopped.
    pub async fn wait_exit(&self, timeout: std::time::Duration) -> bool {
        let mut rx = self.status.subscribe();
        let _ = tokio::time::timeout(timeout, async { while !matches!(*rx.borrow_and_update(), Status::Exited | Status::Error) { if rx.changed().await.is_err() { break } } }).await;
        !self.alive()
    }

    /// Terminal mode command: the agent's native TUI on the same conversation, in the same login shell and with the same account
    /// environment as the headless process. Claude: `--resume` if the provider journal already exists on disk, otherwise `--session-id`
    /// (the first turn creates it under the chat's provider id); Codex: `codex resume <thread>` with the same gate provider via `-c`.
    /// `bypass` — permission bypass (bypassPermissions / --dangerously-bypass-approvals-and-sandbox), otherwise the session mode.
    pub(crate) async fn tui_command(self: &Arc<Self>, bypass: bool) -> Result<(Vec<String>, HashMap<String, String>)> {
        self.not_retired()?;
        let meta = self.meta.lock().unwrap().clone();
        // a dispatcher's chat lives by what its headless start gives it (bots.rs): the native TUI would have none of it —
        // neither its tool lists nor its prompt and tools. The route refuses first (main.rs `session_tui`)
        if crate::bots::is_dispatcher_chat(&meta, &crate::bots::user_home()) { bail!(crate::bots::TUI_REFUSED); }
        let env = crate::codex::effective_env(&meta);
        let args: Vec<String> = if meta.agent == "codex" {
            // the TUI is a Codex session too: its profile gets the workspace's MCP servers first (see spawn)
            crate::mcp::ensure_for_session("codex", env.get("CODEX_HOME").map(String::as_str)).await;
            let gate = crate::codex::gate_config(&env);
            let mut model = meta.model.clone().or_else(|| env.get("CODEX_MODEL").cloned()).or_else(|| env.get("OPENAI_MODEL").cloned());
            // the model — from the route catalog (as in codex_start): a foreign one after an account change gives "model
            // not found" in the TUI
            if gate.is_some() {
                let ids = crate::codex::gate_model_ids(&env).await;
                if let Some(m) = &model { if !ids.is_empty() && !ids.contains(m) { model = None; } }
                if model.is_none() { model = crate::codex::rank_models(&ids); }
            } else if let Some(m) = &model {
                let cached: Vec<String> = self.dir.parent().and_then(|p| std::fs::read(p.join("codex-models.json")).ok()).and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok()).map(|l| l.iter().filter_map(|x| x.get("value").and_then(|v| v.as_str()).map(str::to_string)).collect()).unwrap_or_default();
                if !cached.is_empty() && !cached.contains(m) { model = None; }
            }
            // the thread rollout lives in the login directory where the thread started: on an account change we move it; nowhere at all (a
            // thread without turns) — TUI without resume
            let mut m2 = meta.clone();
            if let Some(tid) = &meta.provider_session_id {
                if self.bring_record().await.is_none_or(|b| b.place.is_none()) { tracing::warn!("session {}: no rollout of thread {tid} was found — the TUI without resume", &meta.id[..8]); m2.provider_session_id = None; }
            }
            crate::codex::tui_args(&m2, gate.as_ref(), model.as_deref(), bypass)
        } else if meta.agent == "claude" {
            // the TUI is a Claude session too: its profile gets the workspace's MCP servers first (see spawn)
            crate::mcp::ensure_for_session("claude", env.get("CLAUDE_CONFIG_DIR").map(String::as_str)).await;
            let pid = meta.provider_session_id.clone().unwrap_or_else(|| meta.id.clone());
            // the record is brought and looked for as for a start of our own; one that is nowhere is begun by the terminal under the chat's
            // own provider id — nothing of it is in our journal yet, and what was said is owed to it with the next message of the chat. (The CLI is not
            // let look for it here, as at a start: nobody would hear it say that there is none, and the terminal would not open)
            let brought = self.bring_record().await;
            let taken = self.id_taken.lock().unwrap().as_deref() == Some(pid.as_str());
            let anew = brought.as_ref().is_some_and(|b| b.place.is_none() && !taken);
            if anew { { let mut m = self.meta.lock().unwrap(); m.synced_lines = Some(0); m.own_run = Some(false); } self.save_meta(); }
            if let Some(b) = &brought { self.record_told(b, anew); }
            let mut a = vec!["claude".to_string()];
            a.extend(claude_server_settings(on_server()));
            a.push(if anew { "--session-id" } else { "--resume" }.into()); a.push(pid);
            if let Some(m) = &meta.model { a.push("--model".into()); a.push(if meta.agent == "codex" { m.clone() } else { self.claude_model_for(m) }); }
            match (bypass, &meta.permission_mode) {
                (true, _) => { a.push("--permission-mode".into()); a.push("bypassPermissions".into()); }
                (false, Some(p)) => { a.push("--permission-mode".into()); a.push(p.clone()); }
                _ => {}
            }
            a
        } else if let Some(engine) = crate::engines::get(&meta.agent).filter(|e| e.protocol == "acp" || e.protocol == "agy") {
            // DeepSeek Harness has no terminal interface of its own (engines.rs): nothing to open the conversation in
            if engine.tui.is_empty() { bail!(said!("{} has no terminal mode: you talk with it only in the chat", engine.title)); }
            // the engine's native TUI in the same environment; pi — on the same session file (the pi-acp map)
            let mut a: Vec<String> = engine.tui.iter().map(|s| s.to_string()).collect();
            if engine.id == "pi" {
                crate::mcp::ensure_for_session("pi", env.get("PI_CODING_AGENT_DIR").map(String::as_str)).await;
                if let Some(f) = meta.provider_session_id.as_deref().and_then(crate::acp::pi_session_file) { a.push("--session".into()); a.push(f); }
                if let Some(m) = &meta.model { a.push("--model".into()); a.push(m.clone()); }
            } else if engine.id == "omp" {
                // the same model and the same session (omp --resume by the ACP session id; omp sessions live in
                // ~/.omp/agent/sessions)
                crate::acp::omp_ensure_gate(&env).await;
                if let Some(m) = &meta.model { a.push("--model".into()); a.push(if m.contains('/') { m.clone() } else { format!("agentverse-gate/{m}") }); }
                if let Some(sid) = &meta.provider_session_id { a.push("--resume".into()); a.push(sid.clone()); }
                if bypass { a.push("--auto-approve".into()); }
            } else if engine.id == "antigravity" {
                // the same model (through the gate — under gemini-api://) and the same conversation: agy remembers
                // it by id (--conversation)
                let gate = crate::acp::antigravity_ensure_gate(&env);
                // agy reads its permissions at start: this conversation's rules, not those of whichever started last under this home
                self.agy_sync_rules();
                if let Some(m) = &meta.model { a.push("--model".into()); a.push(crate::acp::antigravity_model(m, gate)); }
                if let Some(e) = meta.effort.as_deref().filter(|e| crate::agy::EFFORTS.contains(e)) { a.push("--effort".into()); a.push(e.to_string()); }
                if bypass { a.push("--dangerously-skip-permissions".into()); } else { a.extend(crate::agy::mode_flags(meta.permission_mode.as_deref())); }
                // the conversation stays with the account it ran under: under another home the id names nothing
                if let Some(c) = self.agy_conversation_here(&meta) { a.push("--conversation".into()); a.push(c); }
            }
            a
        } else { bail!(said!("the agent {} is not supported yet (there are: {})", meta.agent, crate::engines::ENGINES.iter().map(|e| e.id).collect::<Vec<_>>().join(", "))) };
        let mut prefix: Vec<String> = Vec::new();
        // Antigravity through the gate: the gate address in GOOGLE_GEMINI_BASE_URL (agy reads only that one)
        let mut tui_env: Vec<(String, String)> = Vec::new();
        if meta.agent == "antigravity" { tui_env.extend(crate::acp::antigravity_env(&env)); }
        if !meta.unset.is_empty() || !meta.env.is_empty() || !tui_env.is_empty() {
            prefix.push("env".into());
            for u in &meta.unset { prefix.push("-u".into()); prefix.push(u.clone()); }
            let mut kv: Vec<_> = meta.env.iter().collect();
            kv.sort();
            for (k, v) in kv { prefix.push(format!("{k}={v}")); }
            for (k, v) in &tui_env { if !meta.env.contains_key(k) { prefix.push(format!("{k}={v}")); } }
        }
        let cmdline = format!("{}exec {}", crate::engines::PATH_PREFIX, prefix.iter().chain(args.iter()).map(|a| shell_quote(a)).collect::<Vec<_>>().join(" "));
        Ok((vec!["bash".into(), "-lic".into(), cmdline], tui_process_env(&meta)))
    }

    /// Events from the provider journal — into our journal (with their own time), not counted in the
    /// expense ledger.
    pub(crate) fn import_events(&self, events: Vec<Value>) {
        for ev in events { self.emit(ev); }
    }

    /// Provider journal path: Claude — from the config (the account's CLAUDE_CONFIG_DIR or ~/.claude), cwd and id, or wherever a
    /// record of that id is (enginerecord.rs: the CLI names the folder by the directory it saw; the account may have changed since the
    /// last run); Codex — the rollout found by thread id in CODEX_HOME/sessions (remembered in meta).
    pub(crate) fn transcript_path(&self) -> Option<PathBuf> { self.transcript_among(&|_| true) }
    /// … for one of a pass over all the chats (`Manager::sync_disk`): a record that is not at its usual place is looked for in the other folders
    /// only where an engine has one under this id at all (`kept`).
    fn transcript_among(&self, kept: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
        let meta = self.meta.lock().unwrap().clone();
        let env = crate::codex::effective_env(&meta);
        let home = self.user_home();
        let pid = meta.provider_session_id.clone().unwrap_or_else(|| meta.id.clone());
        // the path the record names — while the file is there, and of this very conversation: an account's folder goes with the account, and
        // a new thread takes the place of one that did not open
        let pinned = meta.transcript.as_ref().map(PathBuf::from);
        if pinned.as_ref().is_some_and(|p| p.is_file() && p.file_name().and_then(|n| n.to_str()).and_then(crate::import::thread_of).is_none_or(|t| t == pid)) { return pinned }
        // for ACP engines the provider journal is not read (their history lives inside the agent, we
        // keep our own journal); a retired engine has nothing to read either — its conversation is our journal
        if crate::engines::is_acp(&meta.agent) || crate::engines::is_agy(&meta.agent) || crate::engines::retired(&meta.agent).is_some() { return pinned; }
        if meta.agent == "codex" {
            let Some(path) = kept(&pid).then(|| crate::import::find_rollout(&crate::enginerecord::codex_home(&env, &home), &pid)).flatten() else { return pinned };
            self.meta.lock().unwrap().transcript = Some(path.to_string_lossy().into_owned());
            self.marked.store(false, Ordering::SeqCst);
            self.save_meta();
            Some(path)
        } else {
            let cfg = crate::enginerecord::claude_config(&env, &home);
            let usual = claude_transcript(&cfg.to_string_lossy(), &meta.cwd, &pid);
            if usual.is_file() { return Some(usual) }
            kept(&pid).then(|| crate::enginerecord::find_claude(&home, &cfg, &pid)).flatten().or(pinned).or(Some(usual))
        }
    }

    /// The engine's own record of the chat brought to the folder its next process reads (enginerecord.rs): before a start that resumes, before
    /// the terminal, before a fork — whatever changed the account since the last run: the owner's hand, the pool at a limit, a bot's new sign-in.
    /// The place a record of ours names goes with it. None — the engine keeps nothing so (those on ACP, Antigravity), or the folders could not be
    /// read. Off the async threads: a copy, where a link cannot be, takes as long as the record is large. Only while no process of the chat
    /// runs: it has the record open.
    pub(crate) async fn bring_record(&self) -> Option<Brought> {
        let meta = self.meta.lock().unwrap().clone();
        let codex = meta.agent == "codex";
        if !codex && meta.agent != "claude" { return None }
        let (home, env) = (self.user_home(), crate::codex::effective_env(&meta));
        let id = match meta.provider_session_id { Some(p) => p, None if codex => return None, None => meta.id.clone() };
        // (two chats may go on under one id of the engine: `Manager::create` with a conversation of the engine to resume)
        let shared = crate::botpause::manager_of(&home).is_some_and(|m| m.held_by_another(&id, &meta.id));
        let pinned = meta.transcript.clone().map(PathBuf::from);
        let long = |p: Option<&PathBuf>| p.and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
        let (was, had) = (pinned.clone(), long(pinned.as_ref()));
        let b = tokio::task::spawn_blocking(move || {
            if codex { return Some(crate::enginerecord::bring_codex(&home, &env, &id, pinned.as_deref(), shared)) }
            crate::enginerecord::bring_claude(&home, &crate::enginerecord::claude_config(&env, &home), &meta.cwd, &id, pinned.as_deref(), shared)
        }).await.ok()??;
        // (a thread Codex has packed is no file to read: its place is where the plain one was, and is again once Codex has unpacked it)
        if let Some(place) = b.place.as_ref().filter(|p| p.extension().is_some_and(|x| x == "jsonl")) {
            // the mark was made over another file, or over less of this one: how much of it is news is told by the lines (`sync_among`)
            if was.as_ref() != Some(place) || had != long(Some(place)) { self.marked.store(false, Ordering::SeqCst); }
            let p = place.to_string_lossy().into_owned();
            let moved = { let mut m = self.meta.lock().unwrap(); let moved = m.transcript.as_ref().is_some_and(|t| *t != p); if moved { m.transcript = Some(p); } moved };
            if moved { self.save_meta(); }
        }
        Some(b)
    }

    /// Whether Claude Code begins its conversation of this chat anew instead of resuming it: `--resume` of what is not on the disk ends the
    /// process ("No conversation found"), at every start again. Its record was there (`synced_lines`), or never came to be — a process that went
    /// before the first answer, a chat whose conversation the CLI has not named yet —, or is known to be gone. Otherwise it may be the adapter
    /// that does not know the place — a chat with turns, and none of its record ever read: the owner's shell names another directory to Claude
    /// Code, or the adapter of before had tried to open the chat after its record was deleted —, or somebody asks for a conversation of the CLI
    /// that is not there: the CLI is let look by itself, as it always was, and its refusal is taken for an answer (`start_refused`), which costs a
    /// start — as is its word that the id is taken (`id_taken`): then it has a record, wherever that is.
    fn begins_anew(&self, b: &Brought) -> bool {
        if b.place.is_some() { return false }
        let unanswered = self.turns() == 0 && self.journal.lock().unwrap().summary().last_run.is_some();
        let gone = b.left.is_some() || crate::bots::lost_mark(self);
        let taken = self.id_taken.lock().unwrap().clone();
        let m = self.meta.lock().unwrap();
        m.agent == "claude" && taken.as_deref() != Some(m.claude_id()) && (unanswered || gone || m.provider_session_id.is_none() || m.synced_lines.is_some_and(|n| n > 0) || m.engine.as_ref().is_some_and(|e| e.owed.is_some()))
    }

    /// Whether the chat goes on under another sign-in than it may have begun on (`ACCOUNT_SWITCH`): it has an account of its own, or its record
    /// was in the folder of another one.
    fn may_switch(&self, b: Option<&Brought>) -> bool {
        let m = self.meta.lock().unwrap();
        m.agent == "claude" && (b.is_some_and(|b| b.several) || m.account.as_deref().is_some_and(|a| !a.trim().is_empty()))
    }

    /// What came of the look for the record, for a process that starts on it: begins anew, or goes on without the last of it.
    fn record_told(self: &Arc<Self>, b: &Brought, anew: bool) {
        if anew { self.begun_anew(); crate::bots::conversation_opened(self); return }
        let Some(why) = &b.left else { return };
        if !self.lose("account") { return }
        self.note(&t!("the new part of this chat's record stayed under the former sign-in: it could not be moved ({why}). With the next message {} will get a recap. The chat itself is intact", crate::engines::title(&self.meta.lock().unwrap().agent)));
    }

    /// Claude Code has nothing of this chat any more (`begins_anew`, or its own word): the feed says so, and what was said goes with the next
    /// message.
    fn begun_anew(self: &Arc<Self>) {
        *self.id_taken.lock().unwrap() = None;
        if !self.lose("lost") { return }
        let knows = if self.told_by_its_bot() { t!(": it does not remember what was said above") } else { t!(". With the next message it will get a recap of this chat") };
        self.emit(json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": t!("Claude Code did not find the former conversation and begins a new one{knows}. The chat itself is intact.") } }));
    }
    /// Claude Code has lost what was said, or the last of it: it is owed to it as a retelling (retell.rs `lost`) — a bot's worker hears it from its
    /// bot instead, once (`told_by_its_bot`). Whether that is news.
    fn lose(&self, why: &str) -> bool {
        if !self.told_by_its_bot() { return crate::retell::lost(self, why, None) }
        let news = self.spoken() && !crate::bots::lost_mark(self);
        if news { crate::bots::began_anew(self); }
        news
    }
    /// A bot's worker is told what it needs by its bot, which hears that the conversation is lost (bots.rs `began_anew`): nothing is retold to it.
    fn told_by_its_bot(&self) -> bool { self.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_worker()) }

    /// Mark: everything now in the provider journal is already reflected in ours (at start and exit of our own
    /// process — its turn gets into the journal from stream-json / app-server, not from the file).
    pub(crate) fn mark_synced(&self) {
        let n = self.transcript_path().map(|p| crate::import::count_lines(&p)).unwrap_or(0);
        self.meta.lock().unwrap().synced_lines = Some(n);
        self.marked.store(true, Ordering::SeqCst);
        self.save_meta();
    }

    /// The mark at the start (`running`) and at the exit of our own process, together with the note of who writes the
    /// provider journal from here on (`Meta::own_run`).
    fn mark_run(&self, running: bool) {
        self.meta.lock().unwrap().own_run = Some(running);
        self.mark_synced();
    }

    /// Was our own process the writer of the provider journal when agentd last went away? Clears the note. A record from
    /// before the note is judged by the journal: a `spawn` with no `exit` after it.
    fn take_own_run(&self) -> bool {
        let noted = self.meta.lock().unwrap().own_run.replace(false);
        let ours = noted.unwrap_or_else(|| self.journal.lock().unwrap().summary().last_run.unwrap_or(false));
        if noted != Some(false) { self.save_meta(); }
        ours
    }

    /// What our journal already holds — to tell the second copies among the lines of the provider journal. The journal is
    /// read line by line, and only the lines that can tell anything (`Known::tells`).
    fn known(&self) -> Result<Known> {
        self.journal_read(|j| j.pick(Known::tells), |lines| {
            let mut known = Known::default();
            lines.each(|_, e| { known.note(&e); true })?;
            Ok(known)
        })
    }

    /// Pull in lines appended to the provider journal outside our process (the native TUI from the CLI tab, a
    /// terminal, code-server). A record without a mark (old sessions) simply gets a mark at the current size —
    /// without re-importing what is already in the journal. Returns the number of events added.
    pub(crate) fn sync_transcript(&self) -> usize { self.sync_among(&|_| true) }
    /// (`kept` — `transcript_among`)
    fn sync_among(&self, kept: &dyn Fn(&str) -> bool) -> usize {
        if self.alive() { return 0 }
        // agentd went away while our own process was running (an update, a stopped workspace, a reboot): nothing marked what
        // the process wrote, though all of it reached our journal from its stream. Claude's lines are told apart below
        // (`news_of_own_run`) — what the stream had not delivered yet is picked up, the rest is skipped. The other engines'
        // lines carry nothing to tell a copy by, so they are marked as known wholesale.
        let own = self.take_own_run();
        if own && self.meta.lock().unwrap().agent != "claude" {
            self.mark_synced();
            tracing::info!("session {}: the provider's journal was written by our own process before agentd stopped — marked as counted", &self.id()[..8]);
            return 0;
        }
        let Some(path) = self.transcript_among(kept) else { return 0 };
        // (a chat that has changed its engine is in no one record whole: neither is its journal made of the present one, nor its usage. Nor is one
        // whose engine has begun its conversation anew: that record begins there)
        let one = !self.journal.lock().unwrap().any(|e| e.counts_anew());
        // picked up by the old parser and never had turns under agentd — rebuild the journal
        // entirely
        let stale = one && { let m = self.meta.lock().unwrap(); m.imported && m.import_v.unwrap_or(0) < crate::import::VERSION && self.usage.lock().unwrap().turns == 0 };
        if stale {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let agent = self.meta.lock().unwrap().agent.clone();
                let parsed = if agent == "codex" { crate::import::parse_codex(&text, 0) } else { crate::import::parse_claude(&text, 0) };
                if self.journal.lock().unwrap().reset(&self.dir).is_ok() {
                    let n = parsed.events.len();
                    self.import_events(parsed.events);
                    { let mut m = self.meta.lock().unwrap(); m.synced_lines = Some(parsed.lines); m.import_v = Some(crate::import::VERSION); if let Some(t) = parsed.title { m.title = t; } }
                    self.save_meta();
                    tracing::info!("session {}: the journal was built anew by parser v{} — events: {n}", &self.id()[..8], crate::import::VERSION);
                    return n;
                }
            }
        }
        // records picked up before usage_base existed: usage from the provider journal — once
        let needs_base = one && { let m = self.meta.lock().unwrap(); m.imported && m.usage_base.is_none() };
        if needs_base {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let agent = self.meta.lock().unwrap().agent.clone();
                let parsed = if agent == "codex" { crate::import::parse_codex(&text, 0) } else { crate::import::parse_claude(&text, 0) };
                let base = parsed.usage.unwrap_or_default();
                { let mut u = self.usage.lock().unwrap(); u.input += base.input; u.output += base.output; u.cache_read += base.cache_read; u.cache_create += base.cache_create; u.cost_usd += base.cost_usd; }
                self.meta.lock().unwrap().usage_base = Some(base);
                self.save_meta();
            }
        }
        let Ok(md) = std::fs::metadata(&path) else { return 0 };
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        { let mut seen = self.transcript_seen.lock().unwrap(); if *seen == (md.len(), mtime) { return 0 } *seen = (md.len(), mtime); }
        let (agent, synced) = { let m = self.meta.lock().unwrap(); (m.agent.clone(), m.synced_lines) };
        let Ok(text) = std::fs::read_to_string(&path) else { return 0 };
        let total = crate::import::complete_lines(&text).count() as u64;
        let Some(skip) = synced else { self.meta.lock().unwrap().synced_lines = Some(total); self.marked.store(true, Ordering::SeqCst); self.save_meta(); return 0 };
        if total <= skip { return 0 }
        let parsed = if agent == "codex" { crate::import::parse_codex(&text, skip) } else { crate::import::parse_claude(&text, skip) };
        // What our own process wrote behind the mark (`Held`), and so all that stands before it, is no news: its stream has told us. It stands there when
        // the mark is not of this file. Codex: the adapter of before kept to the one the chat began in, whatever sign-in it went to, so every turn
        // since is behind the mark; or that file is gone with its account, and the mark with it (0). Claude Code: no mark but nothing (0) — the
        // adapter of before did not find the record, for the working directory is a link, and the CLI names the folder by where it leads
        let codex = agent == "codex";
        let blind = if codex { !self.marked.load(Ordering::SeqCst) } else { !own && skip == 0 };
        let ran = || self.journal_read(|j| j.pick(|e| blind && matches!(e.kind, Kind::Other | Kind::User | Kind::Result)), |l| { let mut held = Held::default(); l.each(|_, e| { held.note(&e); true })?; Ok(held) });
        let (known, held) = match self.known().and_then(|k| Ok((k, ran()?))) {
            Ok(k) => k,
            Err(e) => {
                // with nothing to compare against, every line of the file would come in as new — a second copy of the whole
                // turn. Nothing is taken and nothing is marked: the next reconciliation starts from the same place
                tracing::error!("session {}: the journal cannot be read, the comparison with the provider's journal is put off: {e:#}", &self.id()[..8]);
                if own { self.meta.lock().unwrap().own_run = Some(true); self.save_meta(); }
                *self.transcript_seen.lock().unwrap() = (0, 0);
                return 0;
            }
        };
        // Claude Code's lines have names of their own; Codex's only their time — their words are not what the feed has: a bot's note, a retelling, a
        // picture stand in them too —, and where the adapter went in the middle of a turn, the rest of it, stamped after the last thing we were
        // told, goes with it: news begins with the owner's next message
        let ours = |e: &Value| held.has(e, if codex { 60_000 } else { 0 }) || if codex { known.read(e) } else { known.names(e) };
        let after = if !blind { 0 } else { parsed.events.iter().rposition(ours).map_or(0, |i| i + 1) };
        let rest = if after == 0 || !codex { 0 } else { parsed.events[after..].iter().position(|e| e.get("kind").and_then(|k| k.as_str()) == Some("user")).unwrap_or(parsed.events.len() - after) };
        let events = if own { news_of_own_run_to(known, parsed.events) } else { not_yet_known_to(known, parsed.events.into_iter().skip(after + rest).collect()) };
        let n = events.len();
        self.import_events(events);
        {
            let mut m = self.meta.lock().unwrap();
            m.synced_lines = Some(total);
            if let Some(t) = parsed.title { m.title = t; }
            if m.model.is_none() { m.model = parsed.model; }
        }
        self.marked.store(true, Ordering::SeqCst);
        self.save_meta();
        n
    }

    /// Stop the process: SIGTERM to the group, SIGKILL after 5 s; the journal stays, the session can be
    /// resumed.
    pub fn stop(&self) -> Result<()> {
        self.stopping.store(true, Ordering::Relaxed);
        let Some(pid) = *self.pid.lock().unwrap() else { bail!(said!("the process is not running")) };
        let pid = pid as i32;
        // SAFETY: kill(2); a negative pid is the process group we created via process_group(0).
        unsafe { libc::kill(-pid, libc::SIGTERM) };
        let mut st = self.status.subscribe();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            if !matches!(*st.borrow_and_update(), Status::Exited | Status::Error) {
                // SAFETY: see above.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
        });
        Ok(())
    }
}

/// What works for a process of a chat (`Session::at_work`): given back when it is dropped, however the work ends.
struct AtWork(Arc<Session>);
impl Drop for AtWork { fn drop(&mut self) { self.0.work.send_modify(|n| *n -= 1); } }

/// Workspace policy for Claude Code: `/etc/claude-code/managed-settings.json` with `permissions.disableBypassPermissionsMode`
/// = "disable" (placed by the core at the owner's decision, see templates/incus/main.tf) forbids the bypass mode — both in the
/// chat and in the TUI.
pub(crate) const POLICY: &str = "/etc/claude-code/managed-settings.json";
pub fn bypass_allowed() -> bool {
    std::fs::read_to_string(POLICY).ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.pointer("/permissions/disableBypassPermissionsMode").and_then(|d| d.as_str()).map(|d| d != "disable"))
        .unwrap_or(true)
}

/// Claude Code conversation journal path: `<config>/projects/<cwd with non-alphanumerics → '-'>/<id>.jsonl`. Rules
/// from `updatedPermissions` ({type: addRules, rules: [{toolName, ruleContent}]}) → (tool, content).
pub fn permission_rules(perms: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for p in perms.and_then(|p| p.as_array()).cloned().unwrap_or_default() {
        if p.get("type").and_then(|t| t.as_str()) != Some("addRules") || p.get("behavior").and_then(|b| b.as_str()).unwrap_or("allow") != "allow" { continue }
        for r in p.get("rules").and_then(|r| r.as_array()).cloned().unwrap_or_default() {
            let tool = r.get("toolName").and_then(|t| t.as_str()).unwrap_or("").to_string();
            let content = r.get("ruleContent").and_then(|c| c.as_str()).unwrap_or("").to_string();
            if !tool.is_empty() { out.push((tool, content)); }
        }
    }
    out
}

/// Whether the rules just remembered cover another waiting request — by the engine's own word, its suggestions, not by our reading of
/// the command (`npm test && rm -rf build` begins with `npm test` too). They name a rule for each part of the command the engine would
/// ask about, and none at all when one of its parts cannot have any (`$(…)`, `find -delete`): every one of them has to be among the
/// remembered — the whole tool, or the same text (`npm test:*` and `npm test *` are one). Not when a mode or a directory stands beside
/// them: no rule gives that; nor with five or more: that is the most the engine names, so there may be another. What the mode of the
/// moment lets go by itself is not named: the word holds in that mode alone, and `answer` asks only the requests that came in it.
fn rules_cover(rules: &[(String, String)], suggestions: Option<&Value>) -> bool {
    let only_rules = suggestions.and_then(|s| s.as_array()).is_some_and(|a| a.iter().all(|s| s["type"] == "addRules" && s["behavior"] == "allow"));
    let form = |c: &str| c.strip_suffix(":*").map_or_else(|| c.to_string(), |stem| format!("{stem} *"));
    let asked = permission_rules(suggestions);
    only_rules && (1..5).contains(&asked.len()) && asked.iter().all(|(tool, c)| rules.iter().any(|(t, r)| t == tool && (r.is_empty() || form(r) == form(c))))
}

/// Whether the answers to a question of an agent say anything: at least one does — a string that is not blank, a list that is not empty.
/// A card sent with nothing chosen carries `{"…": ""}`.
fn answered(answers: Option<&Value>) -> bool {
    answers.and_then(|a| a.as_object()).is_some_and(|o| o.values().any(|v| match v { Value::String(s) => !s.trim().is_empty(), Value::Array(a) => !a.is_empty(), _ => false }))
}

/// The line of the feed that says why a turn failed, in the engine's own words: `turn` tells it from a setting the engine did not take
/// (acp.rs), `limit` — the words are about a usage limit, which has a note of its own (`set_limit_hit`).
pub(crate) fn turn_error(why: &str) -> Value {
    let mut data = json!({ "message": why, "turn": true });
    if is_limit_text(why) { data["limit"] = json!(true); }
    json!({ "kind": "system", "subtype": "provider_error", "data": data })
}

/// The account's and the engine's variables as the words of `env` in front of an engine's command: the removals first —
/// the account's (the gate's variables of env.sh) and the engine's —, then what the account sets, then what the engine
/// does. An engine's variable gives way to the account's own of the same name (Antigravity: the account's HOME), unless
/// they are `pinned` — DeepSeek Harness's, which are the platform's guarantees and not a sign-in: its sandbox, its home,
/// where its key may go (dsh.rs `start_env`), and those of a process for a conversation by voice, whose way out is the filter
/// (voicecall.rs). There the account's variable of such a name is left out.
fn env_words(unset: &[String], env: &HashMap<String, String>, engine_env: &[(String, String)], engine_unset: &[String], pinned: bool) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for u in unset { words.push("-u".into()); words.push(u.clone()); }
    for u in engine_unset.iter().filter(|u| !unset.contains(u)) { words.push("-u".into()); words.push(u.clone()); }
    let engines = |k: &String| engine_unset.contains(k) || engine_env.iter().any(|(n, _)| n == k);
    let mut kv: Vec<_> = env.iter().filter(|(k, _)| !(pinned && engines(k))).collect();
    kv.sort();
    for (k, v) in kv { words.push(format!("{k}={v}")); }
    for (k, v) in engine_env { if pinned || !env.contains_key(k) { words.push(format!("{k}={v}")); } }
    words
}

/// Claude Code ties a conversation to the sign-in it began on (2.1.339 and later): continued under another account or key it stops — a
/// dialog in the terminal ("This session belongs to another account"), an error in `-p` (2.1.341). Here the account of a conversation is the
/// platform's to choose — the owner's hand in the chat's menu, the pool at a limit —, so the engine is told not to ask, by the variable its
/// changelog names for that. A version
/// from before does not know the variable and is not disturbed by it; the flag for the same is refused by such a version ("unknown option"),
/// and goes only to one that names it (`ACCOUNT_SWITCH`).
pub(crate) const CLAUDE_NO_ACCOUNT_DIALOG: (&str, &str) = ("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", "1");
/// The flag for the same, for a chat that may go on under another sign-in than it began on (`Session::may_switch`): its changelog names it
/// alone for a chat of a subscription on a key (2.1.348). It works with `--print` only, so the terminal goes by the variable.
const ACCOUNT_SWITCH: &str = "--allow-account-switch";

/// What an edit of a message, and a fork at one, would do to a chat that has changed its engine since (`Session::before_change`).
pub(crate) const EDIT_BEFORE: crate::i18n::Text = text!("an edit would change the history of the former engine");
pub(crate) const FORK_BEFORE: crate::i18n::Text = text!("a fork would take the history of the former engine");

/// What the adapter puts into the environment of every process of an engine it starts, whatever account the conversation
/// runs under — the chat's process (`engine_command`) and the terminal's (`tui_process_env`). A variable of the same name
/// that the account sets comes later, in the command line's `env`, and wins.
///
/// No telemetry: each engine is given the switches it reads for what it sends besides the requests to the model — usage
/// statistics, error and crash reports, surveys, the uploads of reports. The core writes the same variables into the
/// workspace's env file for every program there (cloudd agentd.rs `NO_TELEMETRY_ENV`, where each is explained); here they
/// stand in the engine's own process whatever its shell read, and on an adapter that has just been replaced every engine
/// starts anew with them. `OTEL_SDK_DISABLED` is for the two engines that would export OpenTelemetry to whatever endpoint a
/// `.env` of the working directory names — in their processes only, not in the workspace, where it would switch
/// OpenTelemetry off in the owner's own programs. Codex reads no variable for this (its switches are a file the core
/// places); DeepSeek Harness has its own start (dsh.rs).
pub(crate) fn engine_own_env(agent: &str) -> &'static [(&'static str, &'static str)] {
    match agent {
        "claude" => &[CLAUDE_NO_ACCOUNT_DIALOG, ("DISABLE_TELEMETRY", "1"), ("DO_NOT_TRACK", "1"), ("DISABLE_ERROR_REPORTING", "1"), ("DISABLE_FEEDBACK_COMMAND", "1"), ("DISABLE_BUG_COMMAND", "1"), ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1"), ("DISABLE_AUTOUPDATER", "1")],
        "pi" => &[("PI_TELEMETRY", "0"), ("DO_NOT_TRACK", "1")],
        "omp" => &[("PI_AUTO_QA", "0"), ("PI_SPOTLIGHT_EXPERIMENT", "0"), ("PI_TELEMETRY", "0"), ("OTEL_SDK_DISABLED", "true"), ("DO_NOT_TRACK", "1")],
        "antigravity" => &[("ANTIGRAVITY_DISABLE_TELEMETRY", "1"), ("OTEL_SDK_DISABLED", "true")],
        _ => &[],
    }
}

/// The memory Claude Code keeps of a project by itself — notes in a folder of its own, read at every start — is off with this, whatever its settings say. A bot has
/// the memory of the platform (botmem.rs), and every source it reads stands on its panel (the owner's rule): this one stands on none.
const CLAUDE_NO_OWN_MEMORY: (&str, &str) = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
/// The variables of the engine of a conversation (`engine_own_env`) and, of a bot's chat or worker on Claude Code, that one. What it has written before stays on
/// the disk, and an ordinary chat goes on with it.
fn own_env(meta: &Meta) -> Vec<(&'static str, &'static str)> {
    let mut env = engine_own_env(&meta.agent).to_vec();
    if meta.agent == "claude" && meta.bot.is_some() { env.push(CLAUDE_NO_OWN_MEMORY); }
    env
}

/// The same variables for a short call of Claude Code beside the chats (a commit message, a quick text, the MCP list, the
/// help): in a workspace the login shell and the policy give them, on an owner's server nobody else does.
pub(crate) fn claude_quiet(cmd: &mut Command) -> &mut Command {
    for (k, v) in engine_own_env("claude") { cmd.env(k, v); }
    cmd
}

/// Is this adapter on an owner's server, not in a workspace: there it is started with an env file of its own.
pub(crate) fn on_server() -> bool { crate::codex::env_file() != std::path::Path::new("/etc/cloudos/env.sh") }

/// What Claude Code is told on an owner's server by `--settings`. In a workspace the same key stands in the policy
/// (`cloudd/src/agentd.rs` `policy_content`); on a server the core places no policy, and the key has no variable.
/// `skipWebFetchPreflight` — the host of a page is not sent to `api.anthropic.com` before WebFetch reads it. The settings of
/// a live chat (`apply_flag_settings`: fast mode, effort, the cache's TTL) are laid beside it, not over it (probed on
/// 2.1.357). Right after the program's name: the flags at the end of the line take every word up to the next flag.
pub(crate) fn claude_server_settings(server: bool) -> Vec<String> {
    if server { vec!["--settings".into(), r#"{"skipWebFetchPreflight":true}"#.into()] } else { Vec::new() }
}

/// The same for a terminal opened on Claude Code from the "+" menu or on the Desktop (`bash -lic "exec claude …"`): the words
/// go right after the program's name. Another command is left as it is — a shell in which `claude` is typed by hand among them.
pub(crate) fn claude_server_terminal(cmd: &mut [String], server: bool) {
    let extra = claude_server_settings(server);
    let Some(line) = cmd.last_mut().filter(|_| !extra.is_empty()) else { return };
    let Some(rest) = line.trim().strip_prefix("exec claude").filter(|r| r.is_empty() || r.starts_with(' ')) else { return };
    *line = format!("exec claude {}{rest}", extra.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" "));
}

/// The journal's line of a start (`Session::spawn`): the command line as it may be shown, whether the conversation was
/// brought back, its account, and the NAMES of the variables its process was given — the account's (`env`, `unset`) and
/// the adapter's own for this conversation (`own_env`, left out when there are none). Never a value.
pub(crate) fn spawn_event(shown: &[String], resume: bool, meta: &Meta) -> Value {
    let mut ev = json!({ "kind": "spawn", "cmd": shown, "resume": resume, "account": meta.account, "env": meta.env.keys().collect::<Vec<_>>(), "unset": meta.unset });
    let own: Vec<&str> = own_env(meta).iter().map(|(k, _)| *k).collect();
    if !own.is_empty() { ev["own_env"] = json!(own); }
    ev
}

/// The environment of a terminal on a conversation (`Session::tui_command`): which conversation it is, and the engine's
/// own variables (`own_env`).
pub(crate) fn tui_process_env(meta: &Meta) -> HashMap<String, String> {
    let mut penv = HashMap::from([("CLOUDOS_SESSION".to_string(), meta.id.clone())]);
    for (k, v) in own_env(meta) { penv.insert(k.to_string(), v.to_string()); }
    penv
}

/// The process of an engine (`Session::spawn`): the login shell with the command line, in the conversation's directory, in a
/// process group of its own; in its environment the session's id, the engine's own variables (`own_env`), the gate
/// keys on an owner's server, and the bot channel (bots.rs `channel_env`) — a bot's chat on another engine gets its socket
/// and secret, every other process neither.
pub(crate) fn engine_command(cmdline: &str, meta: &Meta, bot: Option<&crate::bots::Launch>) -> Command {
    let mut cmd = Command::new("bash");
    cmd.args(["-lic", cmdline]).current_dir(&meta.cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(false);
    cmd.env("CLOUDOS_SESSION", &meta.id);
    for (k, v) in own_env(meta) { cmd.env(k, v); }
    // On an owner's server the login shell does not source ~/.cloudos/env.sh (a workspace sources it via
    // /etc/profile.d), so agentd itself puts the gate keys into the process environment; the `env …`/`env -u` in the
    // command line still layers meta.env and unset on top.
    if on_server() {
        for (k, v) in crate::codex::workspace_env() { cmd.env(k, v); }
    }
    crate::bots::channel_env(&mut cmd, bot);
    cmd
}

/// The command line of a Claude Code session: stream-json both ways, permissions over stdio, the conversation to start or
/// resume, the session's model (already given its `[1m]` tag by the caller), mode and effort — and for a bot's chat
/// (`bot`) its prompt, its MCP server and its tool lists. The tool lists are variadic flags that take every argument up to
/// the next flag, hence at the very end, each value an argument of its own and none starting with a dash.
pub(crate) fn claude_args(meta: &Meta, resume: bool, model: Option<String>, bot: Option<&crate::bots::Launch>) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "claude".to_string(), "-p".into(), "--output-format".into(), "stream-json".into(), "--input-format".into(), "stream-json".into(),
        "--verbose".into(), "--permission-prompt-tool".into(), "stdio".into(),
        // subagent text comes with parent_tool_use_id and folds under the Agent card (without the flag the CLI does not
        // send it)
        "--forward-subagent-text".into(),
        // text chunks as the turn goes (stream_event / content_block_delta) — the live answer bubble in
        // the chat
        "--include-partial-messages".into(),
    ];
    // (a chat whose record is there though the CLI has never named its id to us — its first words were said in the terminal, or the adapter went before
    // the first line of the stream — is resumed too, under the chat's own id: `--session-id` of an id in use is refused at every start)
    args.push(if resume { "--resume" } else { "--session-id" }.into()); args.push(meta.claude_id().to_string());
    // message edit: continue from the last kept answer (a hidden CLI flag, the Agent SDK uses the same one)
    if let Some(at) = meta.resume_at.as_ref().filter(|_| resume) { args.push("--resume-session-at".into()); args.push(at.clone()); }
    if let Some(m) = model { args.push("--model".into()); args.push(m); }
    if let Some(p) = &meta.permission_mode { args.push("--permission-mode".into()); args.push(p.clone()); }
    if let Some(e) = &meta.effort { args.push("--effort".into()); args.push(e.clone()); }
    // a dispatcher (bots.rs): the bypass mode is never made available to it, and no tool rule of the session's own lets a
    // tool through without a request
    let dispatcher = bot.map(|b| b.mode == Some(crate::bots::Mode::Dispatcher)).unwrap_or(false);
    // SDK option: makes the bypassPermissions mode available to set_permission_mode; whether it is on is
    // decided by the session's permission_mode, and whether it is allowed at all — by the workspace
    // managed-settings (owner policy)
    if !dispatcher { args.push("--allow-dangerously-skip-permissions".into()); }
    let mut disallowed = meta.disallowed_tools.clone();
    if let Some(b) = bot {
        // the prompt is one argument (`<prompt>`, not variadic); it starts with "#", never with a dash
        args.push("--append-system-prompt".into()); args.push(b.prompt.clone());
        if let Some(p) = &b.mcp_config { args.push("--mcp-config".into()); args.push(p.to_string_lossy().into_owned()); }
        if b.strict_mcp { args.push("--strict-mcp-config".into()); }
        if b.restricted { args.push("--restricted".into()); }
        if let Some(t) = &b.tools { args.push("--tools".into()); args.push(t.clone()); }
        for d in &b.disallowed { if !disallowed.contains(d) { disallowed.push(d.clone()); } }
    }
    // tool rules are variadic flags, hence at the very end
    if !meta.allowed_tools.is_empty() && !dispatcher { args.push("--allowedTools".into()); args.extend(meta.allowed_tools.iter().cloned()); }
    if !disallowed.is_empty() { args.push("--disallowedTools".into()); args.extend(disallowed); }
    args
}

pub fn claude_transcript(config_dir: &str, cwd: &str, id: &str) -> PathBuf {
    let enc: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    PathBuf::from(config_dir).join("projects").join(enc).join(format!("{id}.jsonl"))
}

pub struct Manager {
    dir: PathBuf,
    sessions: RwLock<HashMap<String, Arc<Session>>>,
    usage_log: Mutex<Vec<Value>>,
    /// Disk reconciliation (import.rs) — at most once per 15 s; conversations without messages are remembered by mtime so they
    /// are not read again
    last_sync: Mutex<Option<std::time::Instant>>,
    skipped: Mutex<HashMap<String, u64>>,
    /// The user's home the bots' settings and homes are under (bots.rs); None — the process's own `HOME`
    user_home: Mutex<Option<PathBuf>>,
    /// What a new conversation runs instead of an engine (tests: a worker a bot's tool starts, `Session::set_stand_in`)
    #[cfg(test)]
    stand_in: Mutex<Option<(String, u64)>>,
}

impl Manager {
    /// Another user's home for the bots of these sessions (a test's temp home), for the manager and every session.
    #[cfg(test)]
    pub(crate) fn set_user_home(&self, h: &std::path::Path) {
        *self.user_home.lock().unwrap() = Some(h.to_path_buf());
        for s in self.all() { s.set_user_home(Some(h.to_path_buf())); }
    }
    fn home_override(&self) -> Option<PathBuf> { self.user_home.lock().unwrap().clone() }
    /// What every new conversation runs instead of an engine from now on (tests).
    #[cfg(test)]
    pub(crate) fn set_stand_in(&self, v: Option<(&str, u64)>) { *self.stand_in.lock().unwrap() = v.map(|(c, ms)| (c.to_string(), ms)); }
    /// The user's home the bots of these sessions are under.
    pub(crate) fn user_home(&self) -> PathBuf { self.home_override().unwrap_or_else(crate::bots::user_home) }

    /// Loads session records from disk (all as finished — processes do not survive an agentd
    /// restart).
    pub fn open(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let started = std::time::Instant::now();
        let mut sessions = HashMap::new();
        for e in std::fs::read_dir(&dir)?.flatten() {
            let p = e.path();
            // what a write of the record that did not end left beside it (`save_meta`): the record is the one before it
            if let Ok(rd) = std::fs::read_dir(&p) { for f in rd.flatten() { if f.file_name().to_str().is_some_and(|n| part_of(n, "meta.json")) { let _ = std::fs::remove_file(f.path()); } } }
            // read as a plain file, never through a link and never waiting on a FIFO: the adapter starts whatever is there
            let Ok(meta) = crate::botmem::read_regular(&p.join("meta.json"), 4 << 20).map_err(anyhow::Error::msg).and_then(|s| Ok(serde_json::from_str::<Meta>(&s.unwrap_or_default())?)) else { continue };
            match Session::load(p, meta.clone()) {
                Ok(s) => { sessions.insert(meta.id.clone(), s); }
                Err(err) => tracing::warn!("session {}: {err:#}", meta.id),
            }
        }
        tracing::info!("chats on the disk: {}", sessions.len());
        // the journals have been read once, line by line, and are not held: what stays of them in memory is the index
        let (mut events, mut bytes, mut held) = (0usize, 0u64, 0usize);
        let mut largest: Option<(String, usize, u64)> = None;
        for (id, s) in &sessions {
            let (n, b, h) = s.journal_size();
            events += n; bytes += b; held += h;
            if largest.as_ref().map(|l| b > l.2).unwrap_or(true) { largest = Some((id.chars().take(8).collect(), n, b)); }
        }
        let mb = |b: u64| format!("{:.1}", b as f64 / 1_048_576.0);
        tracing::info!("the chats' journals: chats: {}, events: {events}, on the disk {} MB — they are not held in memory: the index {} KB, the events are read from the disk", sessions.len(), mb(bytes), held / 1024);
        if let Some((id, n, b)) = largest { tracing::info!("the chats' journals were read in {} ms; the largest — {id}: {} MB, events: {n}", started.elapsed().as_millis(), mb(b)); }
        Ok(Self { dir, sessions: RwLock::new(sessions), usage_log: Mutex::new(Vec::new()), last_sync: Mutex::new(None), skipped: Mutex::new(HashMap::new()), user_home: Mutex::new(None), #[cfg(test)] stand_in: Mutex::new(None) })
    }

    /// Auto-resume after a restart: conversations alive before the stop are brought up the same way as "Resume", at most
    /// three at a time; a system line about the restart goes into the journal.
    pub async fn resume_live(&self) -> usize {
        // a conversation of a retired engine stays as it is, stopped: no note, no error, no attempt (engines.rs `RETIRED`)
        // (… and one that was to change its engine, or had just changed it, with a message waiting for that: nothing of it may have run then —
        // enginemove.rs)
        let mut cand: Vec<Arc<Session>> = self.sessions.read().unwrap().values().filter(|s| !s.alive() && (s.was_live() || crate::enginemove::unfinished(s)) && s.retired().is_none()).cloned().collect();
        // a bot's living conversation that was at rest with nothing in its queue is not started: it is left asleep, as the
        // rule of rest would have it, and its next message or event starts it (bots.rs `asleep_at_start`)
        // (… unless the adapter took its helpers along: that is said, as in any chat)
        cand.retain(|s| s.helpers.load(Ordering::SeqCst) || !crate::bots::asleep_at_start(s));
        cand.sort_by_key(|s| std::cmp::Reverse(s.info().updated_at));
        let n = cand.len();
        if n == 0 { return 0 }
        tracing::info!("automatic resuming after the restart: chats: {n}");
        let sem = Arc::new(tokio::sync::Semaphore::new(3));
        let mut handles = Vec::new();
        for s in cand {
            let sem = sem.clone();
            handles.push(tokio::spawn(async move {
                let _p = sem.acquire().await;
                // (a turn it cut in the middle has no answer to come: said here, and in the chat's record until something is said in it again — `Info.cut_by`)
                // Not when what that turn was about goes again: a system's event to a bot, and the owner's answer to its question (`queue_restore`)
                let cut = s.journal.lock().unwrap().summary().at_work();
                // (… nor what its helpers were to bring to a turn that had ended: "started it, will report")
                let helpers = !cut && s.helpers.load(Ordering::SeqCst);
                let words = if helpers { t!("the helpers that worked in the background were stopped, there will be no result of theirs; the chat is resumed") } else if !cut { t!("the chat is resumed") } else if s.goes_again() { t!("the turn was cut off and will begin anew; the chat is resumed") } else { t!("the turn was cut off, there will be no answer to the last message; the chat is resumed") };
                let mut data = json!({ "message": t!("agentd was restarted (an update) — {words}") });
                if cut || helpers { data["cut"] = json!(true); }
                if helpers { data["helpers"] = json!(true); }
                // (… which the owner is to know of, unless something goes on there by itself: `Info.cut_by`)
                let unheard = helpers || cut && !s.goes_again() && (s.queue_len() == 0 || crate::botlimit::queue_until(&s).is_some());
                s.emit_as(json!({ "kind": "system", "subtype": "agentd_restart", "data": data }), unheard);
                if let Err(e) = s.raise().await { tracing::warn!("session {}: automatic resuming: {e:#}", &s.id()[..8]); s.emit(json!({ "kind": "error", "message": t!("automatic resuming after the restart failed: {e:#}") })); }
            }));
        }
        for h in handles { let _ = h.await; }
        n
    }

    /// Reconciliation with the workspace disk: Claude Code and Codex conversations started outside agentd become
    /// records with history; known sessions pull in lines appended outside our process. Returns the number of
    /// conversations picked up.
    pub fn sync_disk(&self) -> usize {
        {
            let mut last = self.last_sync.lock().unwrap();
            if last.map(|t| t.elapsed() < std::time::Duration::from_secs(15)).unwrap_or(false) { return 0 }
            *last = Some(std::time::Instant::now());
        }
        let (env, home) = (crate::codex::workspace_env(), self.user_home());
        let (claude_dir, codex_dir) = (crate::enginerecord::claude_config(&env, &home), crate::enginerecord::codex_home(&env, &home));
        let (known, existing): (std::collections::HashSet<String>, Vec<Arc<Session>>) = {
            let g = self.sessions.read().unwrap();
            let mut known = std::collections::HashSet::new();
            // (… and the engines' own conversations a chat has had before: their records stay on the disk with it)
            for s in g.values() { let m = s.meta.lock().unwrap(); known.insert(m.id.clone()); known.extend(own_ids(&m).into_iter().map(|p| p.id)); }
            (known, g.values().cloned().collect())
        };
        let mut found = crate::import::scan_claude(&claude_dir, &known);
        found.extend(crate::import::scan_codex(&codex_dir, &known));
        // (a file of Codex is looked for by the thread in its name and taken in under the id inside it: one that has a chat by now is none to be made)
        let mut taken = known;
        let mut added = 0;
        for f in found {
            if !taken.insert(f.id.clone()) { continue }
            if self.skipped.lock().unwrap().get(&f.id) == Some(&f.mtime) { continue }
            match self.adopt(&f) {
                Ok(s) => { added += 1; tracing::info!("session {} ({}): picked up from the disk — {}", &s.id()[..8], f.agent, f.path.display()); }
                Err(e) => { tracing::debug!("{}: {e:#}", f.path.display()); self.skipped.lock().unwrap().insert(f.id.clone(), f.mtime); }
            }
        }
        // (the folders are read when the first chat is met whose record is not at its usual place)
        let ids = std::cell::LazyCell::new(|| crate::enginerecord::kept_ids(&home, &claude_dir, &codex_dir));
        for s in existing {
            let n = s.sync_among(&|id| ids.contains(id));
            if n > 0 { tracing::info!("session {}: events picked up from the provider's journal: {n}", &s.id()[..8]); }
        }
        added
    }

    /// An agentd record for a conversation from disk: history — into our journal, usage and model — from
    /// the provider journal.
    fn adopt(&self, f: &crate::import::Found) -> Result<Arc<Session>> {
        let text = std::fs::read_to_string(&f.path)?;
        let parsed = if f.agent == "codex" { crate::import::parse_codex(&text, 0) } else { crate::import::parse_claude(&text, 0) };
        if !parsed.events.iter().any(|e| e.get("kind").and_then(|k| k.as_str()) == Some("user")) { bail!(said!("there are no user messages")); }
        let id = uuid::Uuid::new_v4().to_string();
        let meta = Meta {
            id: id.clone(), title: crate::import::title_of(&parsed, f.agent), label: None, limit_hit: None, agent: f.agent.to_string(), cwd: f.cwd.clone(), created_at: f.created_at,
            provider_session_id: Some(f.id.clone()), model: parsed.model.clone(), permission_mode: None, account: None, env: HashMap::new(), unset: Vec::new(),
            imported: true, transcript: Some(f.path.to_string_lossy().into_owned()), synced_lines: Some(parsed.lines), usage_base: parsed.usage, effort: None, import_v: Some(crate::import::VERSION), max_thinking_tokens: None, service_tier: None, fast_off: None, cache_ttl: None, allowed_tools: Vec::new(), disallowed_tools: Vec::new(), resume_at: None, context_window: None, own_run: None, journal_rev: 0, bot: None, origin: None, asleep: false, queue_paused: false, engine: None
        };
        let s = Session::load(self.dir.join(&id), meta)?;
        s.import_events(parsed.events);
        s.save_meta();
        self.sessions.write().unwrap().insert(id, s.clone());
        crate::hub::touch();
        Ok(s)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.read().unwrap().get(id).cloned()
    }

    pub fn all(&self) -> Vec<Arc<Session>> { self.sessions.read().unwrap().values().cloned().collect() }

    /// The workspace-wide usage journal (`append_usage`).
    pub(crate) fn usage_log(&self) -> PathBuf { self.dir.join("usage.jsonl") }

    /// What `create` refuses before it touches anything: a conversation of a retired engine to resume, or a new one on it.
    pub fn refusal(&self, opts: &CreateOpts) -> Option<String> {
        if let Some(s) = opts.resume.as_deref().and_then(|r| self.get(r)) { return s.retired() }
        opts.agent.as_deref().and_then(crate::engines::retired_error)
    }

    /// Every conversation in its list form (`Session::list_info`): what `/v1/sessions` and the hub's snapshot frames carry.
    pub fn list(&self) -> Vec<Info> {
        let mut v: Vec<Info> = self.sessions.read().unwrap().values().map(|s| s.list_info()).collect();
        v.sort_by_key(|i| i.meta.created_at);
        v
    }

    pub async fn create(&self, opts: CreateOpts) -> Result<Arc<Session>> {
        // a retired engine (engines.rs `RETIRED`): no new conversation on it, and an old one is not started again — refused
        // before anything is written (an account, a note, a record)
        if self.refusal(&opts).is_some() { bail!(crate::i18n::Said::of(|| self.refusal(&opts).unwrap_or_default())) }
        let seen = opts.agent.clone().filter(|a| !a.is_empty());
        let agent = opts.agent.unwrap_or_else(|| "claude".into());
        // a bot's tag on a new record (bots.rs): its shape and engine, and a bot's chat on an engine other than Claude Code only
        // as a full bot; a resumed record keeps the tag it has (its start checks the mode again)
        if let Some(tag) = &opts.bot { if opts.resume.as_deref().and_then(|r| self.get(r)).is_none() { crate::bots::check_tag(tag, &agent)?; crate::bots::check_mode_in(tag, &agent, &self.home_override().unwrap_or_else(crate::bots::user_home))?; } }
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let cwd = opts.cwd.unwrap_or_else(|| home.clone());
        // a directory under home is created automatically (scratch chats live in /home/coder/chats/<id8>), a foreign
        // one must exist — for a new record: an existing one resumed runs in the directory of its record, not in this one
        // (nor in the process's own `HOME`, which a test may point elsewhere)
        let resumed = opts.resume.as_deref().is_some_and(|r| self.get(r).is_some());
        if !resumed && !std::path::Path::new(&cwd).is_dir() {
            if std::path::Path::new(&cwd).starts_with(&home) { std::fs::create_dir_all(&cwd).map_err(|e| anyhow!(said!("directory {cwd}: {e}")))?; } else { bail!(said!("the directory {cwd} does not exist")); }
        }
        // resuming an existing record — the same journal, a new process
        if let Some(rid) = &opts.resume {
            if let Some(s) = self.get(rid) {
                {
                    // one start at a time (`Session::raise`): a start made meanwhile — a worker's event, the clock, the owner's
                    // message to a conversation asleep — is waited for
                    let _one = s.raising.lock().await;
                    // a sign-in found for another engine than the chat is on — it has changed its engine since the core looked —: nothing of it is
                    // this one's
                    if opts.reassign && seen.as_ref().is_some_and(|a| *a != s.meta.lock().unwrap().agent) { return Err(anyhow::Error::new(crate::botaccount::OtherEngine)) }
                    // the core's move at a limit the owner's new sign-in of a bot took off: nothing to move (botaccount.rs)
                    if opts.reassign && (opts.by_limit || opts.retry_last) && crate::botaccount::moved_by_owner(&s) { return Err(anyhow::Error::new(crate::botaccount::ByOwner)) }
                    if s.alive() {
                        // … and a plain resume of a conversation that runs by then is answered with it: what it asks for is there.
                        // One that asks for more — another account, the last request again — is refused as before: the process that
                        // runs has neither
                        if !opts.reassign && !opts.retry_last { drop(_one); return Ok(s) }
                        bail!(said!("the chat is already running"));
                    }
                    // account reassignment: a new process, the same journal (… by hand, it is the owner's newer word than the bot's
                    // new sign-in that waited: botaccount.rs)
                    if opts.reassign { s.reassign(opts.account.clone(), opts.env.clone(), opts.unset.clone()); crate::botaccount::reassigned(&s, opts.by_limit || opts.retry_last); }
                    if let Some(n) = opts.note.as_deref().filter(|n| !n.trim().is_empty()) { s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": note_of(n, opts.note_data.as_ref()) })); }
                    // the turn rejected by the limit was never executed: the same request goes out again on the new account,
                    // before whatever waits in the queue — at its head before the start, which hands the queue over —, as
                    // what it was: a bot's event stays an event (its `bot_event`), it does not come back as the owner's message
                    if opts.retry_last { s.queue_retry(); }
                    s.spawn(true).await?;
                }
                return Ok(s);
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        let ctx_win = opts.context_window.or_else(|| opts.model.as_deref().and_then(crate::codex::default_context_window));
        let meta = Meta {
            id: id.clone(), title: opts.title.unwrap_or_else(|| crate::engines::title(&agent).to_string()), label: None, limit_hit: None, agent, cwd, created_at: now_ms() / 1000,
            provider_session_id: opts.resume.clone(), model: opts.model, permission_mode: opts.permission_mode,
            account: opts.account, env: opts.env, unset: opts.unset, imported: false, transcript: None, synced_lines: None, usage_base: None, effort: opts.effort, import_v: None, max_thinking_tokens: None, service_tier: None, fast_off: None, cache_ttl: opts.cache_ttl, allowed_tools: opts.allowed_tools, disallowed_tools: opts.disallowed_tools, resume_at: None, context_window: ctx_win, own_run: None, journal_rev: 0, bot: opts.bot, origin: origin_of(opts.origin.as_deref()), asleep: false, queue_paused: false, engine: None
        };
        let s = Session::load(self.dir.join(&id), meta)?;
        s.set_user_home(self.home_override());
        #[cfg(test)]
        { let stand_in = self.stand_in.lock().unwrap().clone(); if let Some((cmd, ms)) = stand_in { s.set_stand_in(Some((&cmd, ms))); } }
        s.save_meta();
        if let Some(n) = opts.note.as_deref().filter(|n| !n.trim().is_empty()) { s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": note_of(n, opts.note_data.as_ref()) })); }
        s.spawn(opts.resume.is_some()).await?;
        self.sessions.write().unwrap().insert(id, s.clone());
        crate::hub::touch();
        Ok(s)
    }

    /// Conversation fork (fork.rs): a new record with a copy of the history up to `at_seq` (or whole). Claude — a
    /// transcript copy under a new provider id; Codex — app-server `thread/fork` (needs a live process, started if
    /// necessary; `at_seq` is unsupported — the whole thread is copied). Of a chat that has changed its engine — from after the
    /// last change on: the present engine's record holds no more.
    pub async fn fork(&self, id: &str, at_seq: Option<u64>, title: Option<String>) -> Result<Arc<Session>> {
        let s = self.get(id).ok_or_else(|| anyhow!(said!("there is no chat {id}")))?;
        s.not_retired()?;
        let meta = s.meta.lock().unwrap().clone();
        if crate::engines::is_acp(&meta.agent) || crate::engines::is_agy(&meta.agent) { bail!(said!("forking a chat is not supported on {} yet", crate::engines::title(&meta.agent))); }
        if let Some(why) = at_seq.and_then(|seq| s.before_change(seq, FORK_BEFORE)) { bail!(why) }
        let is_codex = meta.agent == "codex";
        let new_id = uuid::Uuid::new_v4().to_string();
        // what the engine has not been told yet, the fork's has not either: its record is a copy. `anew` — the fork has none
        let mut owed = meta.engine.as_ref().and_then(|e| e.owed.clone());
        let mut anew = false;
        // the journal as it is at this moment; its lines are read when they are needed — one for the anchor, and one at a
        // time for the copy
        let mut history = s.journal.lock().unwrap().all();
        let (provider_id, transcript, lines) = if is_codex {
            if !s.alive() { s.raise().await?; tokio::time::sleep(std::time::Duration::from_secs(2)).await; }
            // (started for the fork, the chat may have gone to the engine that waited for it: the thread is not to be asked for there)
            if s.meta.lock().unwrap().agent != meta.agent { bail!(said!("the chat is already on {}: make the fork again — nothing was copied", crate::engines::title(&s.meta.lock().unwrap().agent))); }
            let tid = s.codex.lock().unwrap().thread_id.clone().or(meta.provider_session_id.clone()).ok_or_else(|| anyhow!(said!("the chat has no Codex thread")))?;
            let r = s.codex_call("thread/fork", json!({ "threadId": tid, "cwd": meta.cwd })).await?;
            let new_tid = r.pointer("/thread/id").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("Codex did not return the id of the new thread")))?.to_string();
            let path = r.pointer("/thread/path").and_then(|v| v.as_str()).map(str::to_string);
            let n = path.as_deref().map(|p| crate::import::count_lines(std::path::Path::new(p))).unwrap_or(0);
            (new_tid, path, n)
        } else {
            // (the copy is made where the fork's own start will look for it; a process that runs has its record there already)
            if !s.alive() { s.bring_record().await; }
            let src = s.transcript_path().filter(|p| p.is_file());
            let anchor = match at_seq { Some(seq) => Some(anchor_in(&history, seq)?), None => None };
            // from the first message after a change of engine, or before the present one has been told anything at all: it has nothing to copy —
            // the fork's own conversation is a new one, and is told what was said. So is one from before or right after the place where the engine
            // has begun anew by itself, when anything was said by then (a bot's worker is told by its bot alone)
            let from = if anchor == Some(None) { s.engine_before()? } else { None };
            let said = |upto: u64| history.rposition(|e| matches!(e.kind, Kind::User | Kind::Assistant) && !e.is_sub() && e.seq_or_0() < upto).is_some();
            let lost = anchor == Some(None) && from.is_none() && !s.told_by_its_bot() && history.rposition(|e| e.counts_anew()).is_some() && at_seq.is_some_and(said);
            anew = from.is_some() || lost || (src.is_none() && owed.is_some());
            if anew {
                owed = Some(match from { Some(f) => Owed { why: "engine".into(), from: Some(f), since: None }, None if lost => Owed { why: "lost".into(), ..Owed::default() }, None => Owed { since: None, ..owed.unwrap_or_default() } });
                (new_id.clone(), None, 0)
            } else {
                let src = src.ok_or_else(|| anyhow!(said!("the chat has no transcript yet — there is nothing to fork")))?;
                let anchor = match anchor { Some(a) => Some(a.ok_or_else(|| anyhow!(said!("there is no assistant answer before event {}", at_seq.unwrap_or(0))))?), None => None };
                let (dst, n) = crate::fork::copy_claude_transcript(&src, &new_id, anchor.as_deref())?;
                (new_id.clone(), Some(dst.to_string_lossy().into_owned()), n)
            }
        };
        // a fork "from here" at a user message: the new conversation's journal ends before it (the anchor itself is the assistant
        // answer before it)
        let keep = if is_codex { None } else { at_seq.map(|s| s.saturating_sub(1)) };
        let dir = self.dir.join(&new_id);
        std::fs::create_dir_all(&dir)?;
        if let Some(upto) = keep { history.retain(|e| e.seq_or_0() <= upto); }
        history.write_to(&dir.join("events.jsonl"))?;
        let mut m = meta.clone();
        m.id = new_id.clone(); m.provider_session_id = Some(provider_id); m.transcript = transcript; m.synced_lines = Some(lines); m.imported = false; m.created_at = now_ms() / 1000;
        m.title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| format!("⑂ {}", meta.title)); m.resume_at = None;
        // the bot tag goes with the fork (fork.rs copies only the provider transcript; the record is this copy): a fork of a
        // bot's chat starts under the same restrictions, a fork of a worker stays that bot's worker with the same `by` and `task`
        m.bot = meta.bot.clone();
        // the engines the chat has left, and one it is to go to, stay with it: of all that the fork has the debt alone
        m.engine = Engines::of_a_copy(owed);
        // who started the conversation stays with it: the fork is the owner's
        m.origin = None;
        // a fork is a conversation of its own, never started yet: not asleep, and with no queue (the file stays behind) — nor
        // the owner's pause of one
        m.asleep = false;
        m.queue_paused = false;
        let ns = Session::load(dir, m)?;
        ns.set_user_home(self.home_override());
        let mut forked = json!({ "kind": "forked", "from": id, "at": at_seq });
        if anew { forked["cost_from"] = json!(0.0); }
        ns.emit(forked);
        ns.save_meta();
        self.sessions.write().unwrap().insert(new_id, ns.clone());
        Ok(ns)
    }

    /// A record brought from another workspace (transfer.rs): the journal as is (`journal` is its file in the unpacked
    /// archive), the same id, no process started.
    pub(crate) fn import(&self, mut meta: Meta, journal: &std::path::Path) -> Result<Arc<Session>> {
        if self.get(&meta.id).is_some() { bail!(said!("the chat {} already exists", &meta.id[..8])); }
        // what the conversation was in its workspace of before is not what it is here: not asleep (and its queue, if it
        // had one, stayed there — and with it the owner's pause of it); the records of the engines it has left stayed there too
        meta.asleep = false;
        meta.queue_paused = false;
        meta.engine = Engines::of_a_copy(meta.engine.take().and_then(|e| e.owed));
        let dir = self.dir.join(&meta.id);
        std::fs::create_dir_all(&dir)?;
        // from file to file: the journal of a long conversation does not pass through memory. An archive without a journal
        // gives an empty one, as before
        let mut to = std::fs::File::create(dir.join("events.jsonl"))?;
        if let Ok(mut from) = std::fs::File::open(journal) { std::io::copy(&mut from, &mut to)?; }
        drop(to);
        let s = Session::load(dir, meta)?;
        s.save_meta();
        self.sessions.write().unwrap().insert(s.id(), s.clone());
        Ok(s)
    }

    /// Whether another chat than `but` goes on under the engine's own conversation `id`, or has had it: its record is not this one's
    /// alone.
    pub(crate) fn held_by_another(&self, id: &str, but: &str) -> bool {
        self.all().iter().any(|s| { let m = s.meta.lock().unwrap(); m.id != but && (m.id == id || own_ids(&m).iter().any(|p| p.id == id)) })
    }

    /// Remove the record of a finished session along with the journal — and with the provider journal (the Claude
    /// Code file with its tool-results directory, or the Codex rollout), otherwise the conversation comes back at the
    /// next disk reconciliation: of every engine the chat has had, in the folder of every sign-in (enginerecord.rs), but one another
    /// chat goes on under. The engines' records first: were the adapter to go in between, the chat is still here to be deleted
    /// again.
    pub fn remove(&self, id: &str) -> Result<()> {
        let s = self.get(id).ok_or_else(|| anyhow!(said!("there is no chat {id}")))?;
        if s.alive() { bail!(said!("the chat is still running")); }
        crate::voicecall::removed(&s);
        let meta = s.meta.lock().unwrap().clone();
        let (env, home) = (crate::codex::effective_env(&meta), s.user_home());
        let transcript = s.transcript_path().filter(|_| !self.held_by_another(meta.provider_session_id.as_deref().unwrap_or(&meta.id), id));
        // (… and the one it began under its own id, whose first message was edited since: `edit`)
        let first = Past { agent: "claude".into(), id: meta.id.clone() };
        for p in own_ids(&meta).iter().chain([&first]).filter(|p| !self.held_by_another(&p.id, id)) {
            match p.agent.as_str() {
                "claude" => crate::enginerecord::forget_claude(&home, &env, &p.id),
                "codex" => crate::enginerecord::forget_codex(&home, &env, &p.id),
                // DeepSeek Harness keeps a record of its own in the platform's store (dsh.rs `forget`): it goes with the conversation
                a if crate::dsh::is(a) => { crate::dsh::forget(&crate::dsh::sessions_root(&home), &p.id); }
                _ => {}
            }
        }
        self.sessions.write().unwrap().remove(id);
        crate::hub::touch();
        let _ = std::fs::remove_dir_all(&s.dir);
        if let Some(p) = transcript {
            let inside = p.components().any(|c| matches!(c.as_os_str().to_str(), Some("projects") | Some("sessions")));
            if inside && p.is_file() {
                let _ = std::fs::remove_file(&p);
                if p.extension().and_then(|e| e.to_str()) == Some("jsonl") { let side = p.with_extension(""); if side.is_dir() { let _ = std::fs::remove_dir_all(side); } }
            }
        }
        Ok(())
    }

    /// Workspace usage records after `since` (ms) — from the shared `usage.jsonl`, which survives session
    /// deletion.
    pub fn usage_since(&self, since_ms: u64) -> Vec<Value> {
        let _ = &self.usage_log;
        let path = self.dir.join("usage.jsonl");
        let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
        let mut out: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r.get("ts").and_then(|t| t.as_u64()).unwrap_or(0) > since_ms)
            .collect();
        out.sort_by_key(|r| r.get("ts").and_then(|t| t.as_u64()).unwrap_or(0));
        out
    }
}

/// Where an engine's own count of the chat's money stands after this line of the feed — `cost_delta` goes on from it —: a
/// change of engine says it itself (enginemove.rs `cost_from`: nothing for a conversation of its own, the former total for a
/// return); an engine that could not bring its conversation back and has begun another counts from nothing
/// (`thread_restarted`), and so does one begun anew by an edit or in a fork after a change of engine (`cost_from` of
/// `history_truncated`, `forked`). None — any other line. Without it a new conversation whose first turn costs more than
/// all of the one before it is counted by the difference, and one gone back to is counted whole a second time.
pub(crate) fn count_from(ev: &Value) -> Option<f64> {
    match (ev.get("kind").and_then(|k| k.as_str())?, ev.get("subtype").and_then(|s| s.as_str())) {
        ("system", Some("thread_restarted")) => Some(0.0),
        ("system", _) if crate::enginemove::is_divider(ev) => Some(crate::enginemove::cost_from(ev)),
        ("history_truncated" | "forked", _) => ev.get("cost_from").and_then(|c| c.as_f64()),
        _ => None,
    }
}

/// Turn cost from the cumulative `total_cost_usd` of the result: the difference from the session's previous value (verified
/// on a live server: for Claude Code it is the sum for the whole conversation, grows monotonically and survives resume); a
/// drop means a new baseline.
fn cost_delta(last: &mut f64, ev: &Value) -> f64 {
    if ev.get("num_turns").and_then(|n| n.as_u64()) == Some(0) { return 0.0 }
    let total = ev.get("total_cost_usd").and_then(|c| c.as_f64()).unwrap_or(*last);
    let delta = if total >= *last { total - *last } else { total };
    *last = total;
    delta
}

fn add_usage(u: &mut Usage, ev: &Value, cost: f64) {
    // output of a local slash command (/context, /cost…) comes as a result with num_turns 0 — not a model
    // turn
    if ev.get("num_turns").and_then(|n| n.as_u64()) == Some(0) { return }
    let g = |k: &str| ev.pointer(&format!("/usage/{k}")).and_then(|x| x.as_u64()).unwrap_or(0);
    u.input += g("input_tokens");
    u.output += g("output_tokens");
    u.cache_read += g("cache_read_input_tokens");
    u.cache_create += g("cache_creation_input_tokens");
    u.cost_usd += cost;
    u.cost_est_usd += estimate_of(ev, cost);
    crate::bots::left_open(&mut u.open, ev, cost);
    crate::bots::left_unpriced(&mut u.unpriced, ev, cost);
    u.turns += 1;
}

/// The estimate a turn's record carries (`cost_est_usd` of a `result` and of its line in the usage journal, bots.rs
/// `price_turn`): counted only where the engine named no price — a price it named is never estimated on top.
pub(crate) fn estimate_of(ev: &Value, cost: f64) -> f64 {
    if cost > 0.0 { return 0.0 }
    ev.get("cost_est_usd").and_then(|c| c.as_f64()).filter(|c| c.is_finite() && *c > 0.0).unwrap_or(0.0)
}

/// The result an event of tool results holds for the call `id` — its text and whether it is an error. The last block
/// that names the call is the one that counts.
fn result_of(ev: &Value, id: &str) -> Option<(String, bool)> {
    let b = ev.get("content").and_then(|c| c.as_array())?.iter().rev().find(|b| b.get("tool_use_id").and_then(|i| i.as_str()) == Some(id) && b.get("content").is_some())?;
    let txt = match b.get("content")? { Value::String(s) => s.clone(), Value::Array(a) => a.iter().filter_map(|x| x.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"), _ => String::new() };
    Some((txt, b.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false)))
}

/// uuid of the last assistant answer among `lines` not later than `at_seq` — the point up to which the history is kept
/// (message edit, fork). The index tells which line it is; that one line is read. Only of the conversation the engine has now: an
/// answer from before it was begun — by a change of engine, by an engine whose record of the chat was gone, wherever that stands (`count_from`) —
/// is in no record it can go back in.
fn anchor_in(lines: &Lines, at_seq: u64) -> Result<Option<String>> {
    let Some(i) = lines.rposition(|e| e.counts_anew() || answers_by(e, at_seq)) else { return Ok(None) };
    let line = lines.get(i)?;
    Ok(line.get("uuid").and_then(|u| u.as_str()).filter(|_| count_from(&line).is_none()).map(str::to_string))
}

/// Is this the line of an assistant answer of the main agent, with a uuid, not later than `at_seq`?
fn answers_by(e: &crate::journal::Entry, at_seq: u64) -> bool {
    e.kind == Kind::Assistant && !e.is_sub() && e.has_uuid() && e.seq().unwrap_or(u64::MAX) <= at_seq
}

/// Who wrote a user message, as an export names it for the owner: the owner, or a bot by its name when the message
/// carries `from_bot`.
pub(crate) fn user_label(e: &Value) -> String {
    if crate::botroom::is_turn(e) { return t!("Room").into() }
    match e.pointer("/from_bot/name").and_then(|n| n.as_str()).map(|n| crate::bots::one_line(n, 40)) {
        Some(n) if !n.is_empty() => t!("Bot “{n}”"),
        Some(_) => t!("Bot").into(),
        None => t!("Owner").into(),
    }
}

/// The same for a retelling (retell.rs): the engine that continues the conversation reads it, so the words are English — and an event of
/// the system (`bot_event`: a worker's report, a run of a job) is nobody's word there, least of all the owner's.
pub(crate) fn recap_label(e: &Value) -> String {
    if e.get("bot_event").is_some() { return "System event".into() }
    match e.pointer("/from_bot/name").and_then(|n| n.as_str()).map(|n| crate::bots::one_line(n, 40)) {
        Some(n) if !n.is_empty() => format!("Bot «{n}»"),
        Some(_) => "Bot".into(),
        None => "Owner".into(),
    }
}

/// Normalization for search: lower case, the Russian letter yo → ye.
pub fn norm_text(s: &str) -> String { s.to_lowercase().replace('ё', "е") }

/// Text of an owner's or agent's message: a string or text blocks.
pub fn event_text(e: &Value) -> String {
    match e.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.iter().filter(|b| b.get("type").and_then(|t| t.as_str()).map(|t| t == "text").unwrap_or(true)).filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// A ±80-character snippet around the first occurrence of the word (search is done on a normalized copy of the
/// same length in characters).
pub fn snippet(text: &str, normed: &str, word: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let nchars: Vec<char> = normed.chars().collect();
    let wchars: Vec<char> = word.chars().collect();
    let pos = (0..nchars.len().saturating_sub(wchars.len()).saturating_add(1)).find(|&i| nchars[i..].starts_with(&wchars)).unwrap_or(0);
    let start = pos.saturating_sub(80); let end = (pos + wchars.len() + 80).min(chars.len().min(nchars.len()));
    let mut s: String = chars[start.min(chars.len())..end].iter().collect::<String>().replace('\n', " ");
    if start > 0 { s.insert(0, '…'); } if end < chars.len() { s.push('…'); }
    s
}

/// UTC time "YYYY-MM-DD HH:MM" without external
/// crates.
pub fn fmt_ts(ms: u64) -> String {
    let secs = ms / 1000; let days = (secs / 86400) as i64; let (h, m) = ((secs % 86400) / 3600, (secs % 3600) / 60);
    // civil-from-days (Howard Hinnant)
    let z = days + 719468; let era = z.div_euclid(146097); let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let y = yoe + era * 400; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let d = doy - (153 * mp + 2) / 5 + 1; let mo = if mp < 10 { mp + 3 } else { mp - 9 }; let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}")
}

pub fn now_ms() -> u64 { #[cfg(test)] { steady_ms() } #[cfg(not(test))] { wall_ms() } }
fn wall_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
/// The wall clock as the first look of the process found it, going on by the steady one. The tests put moments in an order by `now_ms`, and the wall clock of the
/// computer they run on may step back in between: under WSL by two seconds and a half, twice a minute ("■ came", "queued before the stop", "at most now" each
/// fell once in some whole runs).
#[cfg(test)]
fn steady_ms() -> u64 {
    static FROM: std::sync::OnceLock<(std::time::Instant, u64)> = std::sync::OnceLock::new();
    let (began, at) = *FROM.get_or_init(|| (std::time::Instant::now(), wall_ms()));
    at + began.elapsed().as_millis() as u64
}

/// One argument for a `bash -c` line. An empty argument comes out bare, that is, it vanishes from the line: callers
/// that may pass one quote it themselves (botsleep.rs `arg`). Left as it is here on purpose — the command lines of the
/// conversations have always been built this way.
pub(crate) fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@".contains(c)) { s.to_string() } else { format!("'{}'", s.replace('\'', "'\\''")) }
}

/// Lightweight event for the feed: tool result text and string fields of the tool input longer than LITE_MAX are cut to
/// LITE_KEEP with a `truncated` flag and the full length; answer text is untouched. The full event — `GET
/// /v1/sessions/{id}/events/{seq}`.
pub const LITE_MAX: usize = 8 * 1024;
pub const LITE_KEEP: usize = 6 * 1024;
fn cut_str(s: &str) -> Option<String> {
    if s.len() <= LITE_MAX { return None }
    let mut end = LITE_KEEP; while !s.is_char_boundary(end) { end -= 1; }
    Some(s[..end].to_string())
}
pub fn lite(ev: &Value) -> Value {
    let kind = ev.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    // a retelling (retell.rs): the feed has a line of it, and its text — up to 36,000 characters — is read when the owner asks for it
    if kind == "system" && ev.get("subtype").and_then(|s| s.as_str()) == Some("recap_sent") && ev.pointer("/data/text").is_some() {
        let mut out = ev.clone();
        if let Some(d) = out["data"].as_object_mut() { d.remove("text"); }
        out["lite"] = json!(true);
        return out
    }
    if kind != "tool_result" && kind != "assistant" { return ev.clone() }
    let mut out = ev.clone(); let mut touched = false;
    if let Some(blocks) = out.get_mut("content").and_then(|c| c.as_array_mut()) {
        for b in blocks.iter_mut() {
            match b.get("type").and_then(|t| t.as_str()) {
                Some("tool_result") => {
                    let full = b.get("content").cloned().unwrap_or(Value::Null);
                    match full {
                        Value::String(t) => if let Some(c) = cut_str(&t) { let n = t.len(); b["content"] = json!(c); b["truncated"] = json!(true); b["full_len"] = json!(n); touched = true; },
                        Value::Array(items) => {
                            let mut items = items; let mut n = 0usize; let mut cut = false;
                            for it in items.iter_mut() {
                                if let Some(t) = it.get("text").and_then(|t| t.as_str()).map(str::to_string) { n += t.len(); if let Some(c) = cut_str(&t) { it["text"] = json!(c); cut = true; } }
                                // images (a Read of a screenshot, base64 PNG of 100–200 KB): not drawn in the feed — the data goes, the
                                // size stays
                                if it.get("type").and_then(|t| t.as_str()) == Some("image") {
                                    if let Some(d) = it.pointer("/source/data").and_then(|d| d.as_str()).map(|d| d.len()) { if d > 0 { n += d; it["source"]["data"] = json!(""); it["omitted"] = json!(true); it["bytes"] = json!(d * 3 / 4); cut = true; } }
                                }
                            }
                            if cut { b["content"] = Value::Array(items); b["truncated"] = json!(true); b["full_len"] = json!(n); touched = true; }
                        }
                        _ => {}
                    }
                }
                Some("tool_use") => {
                    let mut cutf: Vec<String> = Vec::new(); let mut total = 0usize;
                    if let Some(inp) = b.get_mut("input").and_then(|i| i.as_object_mut()) {
                        for (k, v) in inp.iter_mut() { if let Some(t) = v.as_str().map(str::to_string) { total += t.len(); if let Some(c) = cut_str(&t) { *v = json!(c); cutf.push(k.clone()); } } }
                    }
                    if !cutf.is_empty() { b["truncated"] = json!(true); b["full_len"] = json!(total); b["truncated_fields"] = json!(cutf); touched = true; }
                }
                _ => {}
            }
        }
    }
    if touched { out["lite"] = json!(true); }
    out
}

/// Has a limit mark (`limit_hit` in the session meta) outlived its window? With a reset time — once it has passed; without
/// one — a week after the hit (the longest subscription window). Until a successful turn clears the mark, nothing else
/// does: a conversation that was never continued kept a three-week-old hit.
pub fn limit_hit_expired(hit: &Value, now: u64) -> bool {
    let resets = match hit.get("resets_at") { Some(Value::String(s)) => epoch_of_rfc3339(s), Some(Value::Number(n)) => n.as_u64().map(|t| if t > 10_000_000_000 { t / 1000 } else { t }), _ => None };
    if let Some(t) = resets { return now >= t }
    now.saturating_sub(hit.get("at").and_then(|a| a.as_u64()).unwrap_or(now)) >= 7 * 86_400
}

/// Does the turn error text speak of an exhausted limit (Claude: "Switch to another model … to continue", rate_limit_error, 429; gate:
/// cooling down; Google behind Antigravity: RESOURCE_EXHAUSTED, QUOTA_EXHAUSTED, "You have exhausted your capacity on this model.
/// Your quota will reset after …", "Resource has been exhausted (e.g. check quota)."). A model without capacity is not a limit of
/// the account, whatever status it comes with (`is_capacity_text`): the account is not to be blocked for it.
pub fn is_limit_text(t: &str) -> bool {
    if is_capacity_text(t) { return false }
    if cloudos_shared::text::says_limit(t) { return true }
    let l = t.to_ascii_lowercase();
    ["rate_limit", "rate limit", "usage limit", "hit your limit", "switch to another model", "cooling down", "(429)", "too many requests", "quota exceeded", "resource_exhausted",
        "quota_exhausted", "quota exhausted", "exhausted your capacity", "resource has been exhausted"].iter().any(|k| l.contains(k))
}
/// A model that has no capacity right now — Google's "No capacity available for model … on the server" (503 UNAVAILABLE, or 429 with
/// the reason MODEL_CAPACITY_EXHAUSTED), "The model is overloaded", Claude's overloaded_error: the provider's trouble, not the account's
/// limit.
pub fn is_capacity_text(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    ["no capacity", "model_capacity_exhausted", "overloaded"].iter().any(|k| l.contains(k))
}
/// The reverse: "2026-10-15T10:54:27Z" (or with fractions/offset +hh:mm) → epoch
/// seconds
pub fn epoch_of_rfc3339(s: &str) -> Option<u64> {
    let s = s.trim(); if s.len() < 19 { return None }
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, hh, mm, ss) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) { return None }
    // days from civil (Howard Hinnant)
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400); let yoe = y2 - era * 400; let doy = (153 * m2 + 2) / 5 + d - 1; let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut t = days * 86400 + hh * 3600 + mm * 60 + ss;
    // a ±hh:mm offset in the tail (after fractional
    // seconds)
    let tail = &s[19..];
    if let Some(pos) = tail.rfind(['+', '-']) { if tail.len() >= pos + 6 { if let (Some(oh), Some(om)) = (tail.get(pos + 1..pos + 3).and_then(|x| x.parse::<i64>().ok()), tail.get(pos + 4..pos + 6).and_then(|x| x.parse::<i64>().ok())) { let off = oh * 3600 + om * 60; t = if &tail[pos..pos + 1] == "+" { t - off } else { t + off }; } } }
    if t < 0 { None } else { Some(t as u64) }
}
pub fn rfc3339(secs: u64) -> String {
    // without chrono: UTC from seconds (as in cloudd::limits), enough for "until
    // 15:00"
    let days = secs / 86400; let rem = secs % 86400; let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (mut y, mut mo, mut d) = (1970i64, 1u64, 1u64);
    let mut left = days as i64;
    loop { let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0; let yd = if leap { 366 } else { 365 }; if left < yd { break } left -= yd; y += 1; }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let ml = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    for (i, l) in ml.iter().enumerate() { if left < *l { mo = i as u64 + 1; d = left as u64 + 1; break } left -= *l; }
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// (the move's tests run a chat on it too: enginemove.rs)
#[cfg(test)]
pub(crate) use tests::FAKE_CLAUDE;

#[cfg(test)]
mod tests {
    #[test]
    fn limit_mark_expires_with_its_window() {
        use serde_json::json;
        let at = 1_793_003_122u64;  // 2026-10-26 08:25 UTC
        // with a reset time: live before it, expired after
        let hit = json!({ "at": at, "window": "five_hour", "resets_at": "2026-10-26T11:19:08Z" });
        assert!(!super::limit_hit_expired(&hit, at + 600));
        assert!(super::limit_hit_expired(&hit, 1_793_013_548));
        // a numeric reset time (seconds or milliseconds) is understood too
        assert!(super::limit_hit_expired(&json!({ "at": at, "resets_at": 1_793_013_548u64 }), 1_793_013_549));
        assert!(!super::limit_hit_expired(&json!({ "at": at, "resets_at": 1_793_013_548_000u64 }), 1_793_013_000));
        // without a reset time (a turn error with limit text): a week after the hit
        let bare = json!({ "at": at, "source": "result", "text": "usage limit" });
        assert!(!super::limit_hit_expired(&bare, at + 6 * 86_400));
        assert!(super::limit_hit_expired(&bare, at + 7 * 86_400));
        // a mark without `at` is not thrown away blindly
        assert!(!super::limit_hit_expired(&json!({ "source": "result" }), at));
    }

    #[test]
    fn lite_trims_tool_results_and_inputs_only() {
        let big = "x".repeat(20_000);
        let ev = serde_json::json!({ "kind": "tool_result", "seq": 5, "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": big }] });
        let l = super::lite(&ev);
        let b = &l["content"][0];
        assert_eq!(b["truncated"], true); assert_eq!(b["full_len"], 20_000); assert_eq!(b["content"].as_str().unwrap().len(), super::LITE_KEEP); assert_eq!(l["lite"], true);
        let ev2 = serde_json::json!({ "kind": "assistant", "seq": 6, "content": [{ "type": "text", "text": big }, { "type": "tool_use", "id": "t2", "name": "Write", "input": { "file_path": "/a", "content": big } }] });
        let l2 = super::lite(&ev2);
        assert_eq!(l2["content"][0]["text"].as_str().unwrap().len(), 20_000);
        assert_eq!(l2["content"][1]["truncated_fields"], serde_json::json!(["content"])); assert_eq!(l2["content"][1]["input"]["file_path"], "/a");
        let small = serde_json::json!({ "kind": "tool_result", "seq": 7, "content": [{ "type": "tool_result", "content": "ok" }] });
        assert_eq!(super::lite(&small), small);
        let img = serde_json::json!({ "kind": "tool_result", "seq": 8, "content": [{ "type": "tool_result", "content": [{ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "A".repeat(120_000) } }] }] });
        let li = super::lite(&img); let it = &li["content"][0]["content"][0];
        assert_eq!(it["source"]["data"], ""); assert_eq!(it["omitted"], true); assert_eq!(li["content"][0]["truncated"], true); assert!(li.to_string().len() < 1000);
    }
    #[test]
    fn limit_text_and_rfc3339() {
        assert!(super::is_limit_text("API Error: Request rejected (429) · All credentials for model claude-fable-5-1 are cooling down"));
        assert!(super::is_limit_text("You've hit your limit · resets 3pm. Switch to another model to continue."));
        // Claude Code 2.1.358 names the window in the middle of its sentence (heard from the CLI itself, before a stand-in of the API that refuses with the headers of a limit)
        for t in ["You've hit your 5-hour limit · resets 4:41am (UTC)", "You've hit your weekly limit · resets 4:41am (UTC)", "You've hit your Opus limit · resets 4:41am (UTC)", "You've hit your Fable limit · resets 4:42am (UTC). Switch to another model to continue.",
            "You're out of usage credits · resets 4:42am (UTC)", "You've hit your usage limit · resets 4:42am (UTC)", "API Error: Request rejected (429) · This request would exceed your account's rate limit. Please try again later."] { assert!(super::is_limit_text(t), "{t}"); }
        for t in ["You've hit your fast limit", "The test says: you hit your head. The limit of retries is 3", "Credit balance is too low"] { assert!(!super::is_limit_text(t), "{t}"); }
        assert!(!super::is_limit_text("Done: 3 files, the tests are green"));
        assert_eq!(super::rfc3339(1790578200), "2026-09-28T06:50:00Z");
        assert_eq!(super::rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::epoch_of_rfc3339("2026-09-28T06:50:00Z"), Some(1790578200));
        assert_eq!(super::epoch_of_rfc3339("2026-09-28T06:50:00.123+02:00"), Some(1790578200 - 7200));
        assert_eq!(super::epoch_of_rfc3339("2026-10-15T10:54:27Z").map(super::rfc3339).as_deref(), Some("2026-10-15T10:54:27Z"));
        assert_eq!(super::epoch_of_rfc3339("yesterday"), None);
        // Google behind Antigravity (the bodies as the gate hands them on)
        assert!(super::is_limit_text("You have exhausted your capacity on this model. Your quota will reset after 1h43m56s."));
        assert!(super::is_limit_text(r#"{"error":{"status":"RESOURCE_EXHAUSTED","message":"QUOTA_EXHAUSTED"}}"#));
        assert!(super::is_limit_text(r#"{"error":{"code":429,"message":"Resource has been exhausted (e.g. check quota).","status":"RESOURCE_EXHAUSTED"}}"#));
        // a model without capacity is no limit of the account, whatever status it came with
        assert!(!super::is_limit_text("Error 503, Message: No capacity available for model gemini-3-pro, Status: UNAVAILABLE"));
        assert!(!super::is_limit_text(r#"{"error":{"code":429,"message":"No capacity available for model gemini-3.1-flash-image on the server","status":"RESOURCE_EXHAUSTED","details":[{"reason":"MODEL_CAPACITY_EXHAUSTED"}]}}"#));
        assert!(!super::is_limit_text(r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#));
    }

    /// A failed Antigravity turn (agy.rs): the account's limit marks the conversation for the core's poller — with the reset the
    /// error names, and also when agy had written some text before the error (the result's text is then the answer's, and
    /// `record_result` alone would not see the limit); a model without capacity does not mark it, whatever its status, and neither
    /// does a quota back within seconds — that is retried once, and only a second refusal counts as the account's limit.
    #[tokio::test]
    async fn an_antigravity_limit_marks_the_conversation_and_a_busy_model_does_not() {
        async fn failed_turn(s: &Arc<Session>, steps: &[Value], error: &str) {
            s.agy.lock().unwrap().in_turn = true;
            for v in steps { s.agy_on_message(v.clone()).await; }
            s.agy_on_message(json!({ "event": "result", "result": { "status": "ERROR", "error": error } })).await;
        }
        let notes = |d: &PathBuf| -> Vec<String> { naive(d).iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"]["message"].as_str().unwrap_or("").to_string()).collect() };
        let hit = |s: &Arc<Session>| s.meta.lock().unwrap().limit_hit.clone();
        // the quota of the account, its reset named in Google's message
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let t0 = now_ms() / 1000;
        failed_turn(&s, &[], "Error 429, Message: You have exhausted your capacity on this model. Your quota will reset after 1h43m56s., Status: RESOURCE_EXHAUSTED").await;
        let t1 = now_ms() / 1000;
        let h = hit(&s).expect("the limit marks the conversation");
        let reset = h["resets_at"].as_str().and_then(epoch_of_rfc3339).unwrap();
        assert!(reset >= t0 + 6236 && reset <= t1 + 6236, "{h}");
        assert_eq!(h["source"], "result"); assert!(h["text"].as_str().unwrap().contains("exhausted your capacity"));
        assert!(!s.agy.lock().unwrap().in_turn, "the turn is closed");
        assert!(notes(&d).iter().any(|n| n.starts_with("the subscription's limit is used up, resets in 1 h 4")), "{:?}", notes(&d));
        clean(&d);
        // the same after agy had written part of an answer; no reset named — none in the mark
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let delta = json!({ "event": "step_update", "step_update": { "step_index": 0, "state": "ACTIVE", "step_type": "agent_response", "text_delta": "Looking at the files…" } });
        failed_turn(&s, &[delta], "Error 429, Message: Resource has been exhausted (e.g. check quota)., Status: RESOURCE_EXHAUSTED").await;
        let h = hit(&s).expect("marked although the result's text is the answer's");
        assert!(h["resets_at"].is_null(), "{h}");
        let result = naive(&d).into_iter().rfind(|e| e["kind"] == "result").unwrap();
        assert_eq!(result["text"], "Looking at the files…"); assert_eq!(result["is_error"], true);
        clean(&d);
        // a model without capacity, as a 429 with RESOURCE_EXHAUSTED: one retry, then an ordinary error — no mark either time
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let busy = r#"{"error":{"code":429,"message":"No capacity available for model gemini-3.1-flash-image on the server","status":"RESOURCE_EXHAUSTED","details":[{"reason":"MODEL_CAPACITY_EXHAUSTED"}]}}"#;
        failed_turn(&s, &[], busy).await;
        assert!(hit(&s).is_none() && s.agy.lock().unwrap().in_turn && s.agy.lock().unwrap().retried, "the turn waits for its retry");
        assert!(notes(&d).iter().any(|n| n.starts_with("Antigravity: Google has no capacity for the model now") && n.ends_with("the request is repeated in 20 s")));
        failed_turn(&s, &[], busy).await;
        assert!(hit(&s).is_none(), "a busy model never blocks the account"); assert!(!s.agy.lock().unwrap().in_turn);
        clean(&d);
        // a quota back in seconds: a retry when it says it is back; refused again — one more a minute later, the window such a
        // quota is counted over; refused then too — the account's limit after all
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let brief = "Error 429, Message: You have exhausted your capacity on this model. Your quota will reset after 0s., Status: RESOURCE_EXHAUSTED";
        failed_turn(&s, &[], brief).await;
        assert!(hit(&s).is_none() && s.agy.lock().unwrap().in_turn);
        assert!(notes(&d).iter().any(|n| n.starts_with("Antigravity: the model asks to wait 0 s (") && n.ends_with("the request is repeated in 5 s")), "{:?}", notes(&d));
        failed_turn(&s, &[], brief).await;
        assert!(hit(&s).is_none() && s.agy.lock().unwrap().in_turn, "five seconds later may be the same minute's: not the account's limit yet");
        assert!(notes(&d).iter().any(|n| n.starts_with("Antigravity: the quota is not back after the retry either (") && n.ends_with("one more retry in 60 s; if that one is refused too, it is the limit of the account")), "the longer wait says why and what follows: {:?}", notes(&d));
        let t0 = now_ms() / 1000;
        failed_turn(&s, &[], brief).await;
        let again = hit(&s).expect("refused a minute later too: marked");
        let until = again["resets_at"].as_str().and_then(epoch_of_rfc3339).unwrap();
        let floor = crate::agy::BRIEF_BLOCK_SECS;
        assert!(until >= t0 + floor && until <= now_ms() / 1000 + floor, "the reset the answer names (0 s) is past at once: the block is a minute, not the core's default half an hour — {again}");
        // …so the mark is still there when the core's poller looks (every 10 s), and a look at the session does not drop it
        assert!(!limit_hit_expired(&again, now_ms() / 1000 + 15));
        let _ = s.info();
        assert!(hit(&s).is_some(), "the mark outlives the look");
        clean(&d);
        // a busy model, then a short quota at its retry: each wait has a retry of its own, the account is not marked
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        failed_turn(&s, &[], busy).await;
        failed_turn(&s, &[], brief).await;
        assert!(hit(&s).is_none() && s.agy.lock().unwrap().in_turn, "the short quota waits for its own retry");
        failed_turn(&s, &[], busy).await;
        assert!(hit(&s).is_none() && !s.agy.lock().unwrap().in_turn, "a busy model again: an ordinary error, still no mark");
        clean(&d);
        // a quota back in minutes: that time is waited once — the minute has passed with it; refused again, the account is out
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let minutes = "Error 429, Message: You have exhausted your capacity on this model. Your quota will reset after 2m5s., Status: RESOURCE_EXHAUSTED";
        failed_turn(&s, &[], minutes).await;
        assert!(hit(&s).is_none() && s.agy.lock().unwrap().in_turn);
        assert!(notes(&d).iter().any(|n| n.ends_with("the request is repeated in 127 s")), "{:?}", notes(&d));
        let t0 = now_ms() / 1000;
        failed_turn(&s, &[], minutes).await;
        let until = hit(&s).expect("marked").get("resets_at").and_then(|t| t.as_str()).and_then(epoch_of_rfc3339).unwrap();
        assert!(until >= t0 + 125 && until <= now_ms() / 1000 + 125 && !s.agy.lock().unwrap().in_turn, "with the reset the answer names");
        clean(&d);
        // an error that is not a limit, after the agent itself had written of limits: the answer's words do not mark the account
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let talk = json!({ "event": "step_update", "step_update": { "step_index": 0, "state": "ACTIVE", "step_type": "agent_response", "text_delta": "Adding the handling of a rate limit…" } });
        failed_turn(&s, &[talk], "API key not valid. Please pass a valid API key.").await;
        assert!(hit(&s).is_none(), "{:?}", hit(&s));
        assert!(is_limit_text("Adding the handling of a rate limit…"), "the text record_result would have read");
        clean(&d);
        // any other error: nothing
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        failed_turn(&s, &[], "API key not valid. Please pass a valid API key.").await;
        assert!(hit(&s).is_none() && !s.agy.lock().unwrap().in_turn);
        clean(&d);
    }

    /// agy keeps a conversation under the home it ran in, and an Antigravity account is a home of its own (agy.rs
    /// `agy_resume_conversation`): a start under the same home resumes the conversation, a start under another account's home
    /// does not — agy begins a new one, the journal says that the history goes along as a retelling (once per move), and the
    /// first message carries it (retell.rs); the request repeated after the move is not told twice. A conversation that has not
    /// run since the mark appeared resumes as before.
    #[tokio::test]
    async fn an_antigravity_conversation_stays_with_the_home_it_ran_in() {
        let home_a = "/home/coder/.cloudos/accounts/antigravity-a".to_string();
        let mut m = meta_of("antigravity");
        m.provider_session_id = Some("conv-a".into()); m.env.insert("HOME".into(), home_a.clone());
        let history = numbered(vec![json!({ "kind": "user", "content": [{ "type": "text", "text": "Put the report together" }] }), json!({ "kind": "assistant", "content": [{ "type": "text", "text": "The report is ready" }] }),
            json!({ "kind": "user", "content": [{ "type": "text", "text": "Check the links" }] })], false);
        let (s, d) = session_over(m.clone(), &history);
        assert_eq!(s.agy_resume_conversation(&m).as_deref(), Some("conv-a"), "no mark yet: resumed as before");
        let owed = |s: &Session| s.meta.lock().unwrap().engine.as_ref().and_then(|e| e.owed.clone()).map(|o| o.why);
        let init = |conv: &str| json!({ "event": "init", "conversation_id": conv, "init": { "model": "gemini-3.8-flash-high", "tools": [] } });
        s.agy_on_message(init("conv-a")).await;
        assert_eq!(std::fs::read_to_string(d.join(crate::agy::HOME_MARK)).unwrap(), home_a);
        assert_eq!(s.agy_resume_conversation(&m).as_deref(), Some("conv-a"), "the same home: the same conversation");
        assert_eq!(owed(&s), None, "brought back whole: nothing is owed");
        // the pool moved the conversation to account B: its HOME is B's directory
        let mut mb = m.clone(); mb.env.insert("HOME".into(), "/home/coder/.cloudos/accounts/antigravity-b".into());
        assert_eq!(s.agy_resume_conversation(&mb), None);
        assert_eq!(s.agy_resume_conversation(&mb), None, "a second start before init: still a new conversation");
        let moved: Vec<String> = naive(&d).iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"]["message"].as_str().unwrap_or("").to_string()).filter(|n| n.contains("does not move")).collect();
        assert_eq!(moved, ["the agy conversation is kept with the former account and does not move to this one: agy will begin a new one and get a recap of this chat with the first message (up to 36\u{a0}000 characters)"], "one note per move");
        // through the gate the home is agentd's own — another home again
        let mut mg = m.clone(); mg.env.clear();
        assert_eq!(crate::agy::conversation_home(&mg), std::env::var("HOME").unwrap());
        assert_eq!(s.agy_resume_conversation(&mg), None);
        // no start under another home has begun a conversation there: back under the first one it is whole, and nothing is owed
        assert_eq!((s.agy_resume_conversation(&m).as_deref(), owed(&s)), (Some("conv-a"), None));
        // … one that has: what was said is owed to the new conversation, by a start after it as well, though that one brings it back
        *s.meta.lock().unwrap() = mb.clone();
        assert_eq!(s.agy_resume_conversation(&mb), None);
        s.agy_on_message(init("conv-b")).await;
        let now = s.meta.lock().unwrap().clone();
        assert_eq!((s.agy_resume_conversation(&now).as_deref(), owed(&s).as_deref()), (Some("conv-b"), Some("lost")));
        s.agy_on_message(init("conv-b")).await;
        assert_eq!(owed(&s).as_deref(), Some("lost"));
        // the repeated request goes with the history before it, once
        s.set_status(Status::Idle);
        assert!(s.prompt(json!("Check the links")).await.is_err(), "no process here: the write fails after the text is made");
        assert_eq!(retold(&s.agy.lock().unwrap().last_text), ("Owner: Put the report together\nAgent: The report is ready", "Check the links"));
        assert!(!s.agy.lock().unwrap().in_turn, "a write that did not go opens no turn");
        assert_eq!((owed(&s).as_deref(), feed_of(&d, &["system"]).iter().any(|e| e["subtype"] == "recap_sent")), (Some("lost"), false), "it goes with the next one, and nothing is said of it");
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        s.prompt(json!("Check the links")).await.unwrap();
        assert_eq!(retold(written(&mut lines).await["message"]["content"].as_str().unwrap()), ("Owner: Put the report together\nAgent: The report is ready", "Check the links"));
        assert_eq!(owed(&s).as_deref(), Some("lost"), "kept until a turn is heard");
        s.agy_on_message(json!({ "event": "result", "result": { "status": "SUCCESS" } })).await;
        assert_eq!(owed(&s), None, "a successful turn ends it");
        clean(&d);
        // which message is the request sent again is told by the journal, not by the retelling's text: a line of the agent's
        // answer that looks like the owner's ("Owner: root") is not taken for it; a bot's request repeated is; a request with
        // nothing before it goes alone, and nothing is said of a retelling
        let given = |history: Vec<Value>, message: &'static str| { let m = m.clone(); async move {
            let (s, d) = session_over(m, &numbered(history, false));
            s.owe("lost", None, None);
            let mut engine = s.capture_input().await;
            let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
            s.set_status(Status::Idle);
            s.prompt(json!(message)).await.unwrap();
            let text = written(&mut lines).await["message"]["content"].as_str().unwrap().to_string();
            let said = feed_of(&d, &["system"]).iter().filter(|e| e["subtype"] == "recap_sent").count();
            clean(&d);
            (text, said)
        } };
        let user = |t: &str| json!({ "kind": "user", "content": [{ "type": "text", "text": t }] });
        let agent = |t: &str| json!({ "kind": "assistant", "content": [{ "type": "text", "text": t }] });
        let (text, _) = given(vec![user("Who is the owner of /srv?"), agent("Here is stat:\nOwner: root")], "root").await;
        assert_eq!(retold(&text), ("Owner: Who is the owner of /srv?\nAgent: Here is stat:\n  Owner: root", "root"));
        let (text, _) = given(vec![agent("ready"), json!({ "kind": "user", "content": [{ "type": "text", "text": "Put the report together" }], "from_bot": { "id": "ffffffffffff", "name": "Pilot" } })], "Put the report together").await;
        assert_eq!(retold(&text), ("Agent: ready", "Put the report together"));
        assert_eq!(given(vec![user("Check the links")], "Check the links").await, ("Check the links".to_string(), 0), "nothing was retold: nothing is said of it");
        // an older message that says the same is not the one sent again
        let (text, said) = given(vec![user("Check the links"), agent("Checked")], "Check the links").await;
        assert_eq!(retold(&text), ("Owner: Check the links\nAgent: Checked", "Check the links"));
        assert_eq!(said, 1, "a retelling that went is said of, once");
        // nor is the agent's own last answer, when the next message happens to say the same
        let (text, _) = given(vec![user("Status?"), agent("ok")], "ok").await;
        assert_eq!(retold(&text), ("Owner: Status?\nAgent: ok", "ok"));
        // a request refused on the next account too has been sent twice by then, and the journal holds both: a second move
        // retells neither
        let (text, _) = given(vec![agent("ready"), user("Check the links"), user("Check the links")], "Check the links").await;
        assert_eq!(retold(&text), ("Agent: ready", "Check the links"));
        // …but what the agent managed to say between two of them stays, with the request it was said to
        let (text, _) = given(vec![user("Check the links"), agent("The first one is alive"), user("Check the links")], "Check the links").await;
        assert_eq!(retold(&text), ("Owner: Check the links\nAgent: The first one is alive", "Check the links"));
        // a conversation that has not run since the mark appeared, at a change of account: the home it has lived under is written
        // down first, so the next account is not handed its id — neither headless nor in a terminal
        let (s, d) = session_over(m.clone(), &history);
        assert_eq!(s.agy_conversation_here(&mb).as_deref(), Some("conv-a"), "unmarked: nothing to tell the homes apart by");
        s.agy_mark_home_before_move();
        assert_eq!(std::fs::read_to_string(d.join(crate::agy::HOME_MARK)).unwrap(), home_a);
        assert_eq!(s.agy_conversation_here(&m).as_deref(), Some("conv-a"));
        assert_eq!(s.agy_conversation_here(&mb), None, "a terminal under another account's home opens a new conversation");
        assert_eq!(owed(&s), None, "asking for a terminal retells nothing");
        assert_eq!(s.agy_resume_conversation(&mb), None);
        clean(&d);
    }
    /// What agy declined for want of a rule is on the turn's result (agy.rs `agy_close_turn`): the turn ends well all the same,
    /// and a run nobody watches is judged by that event alone (cloudos-agents routines.rs tells the owner).
    #[tokio::test]
    async fn an_antigravity_turn_names_what_was_declined_on_its_result() {
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let result = |d: &PathBuf| naive(d).into_iter().rev().find(|e| e["kind"] == "result").expect("a result");
        s.agy.lock().unwrap().in_turn = true;
        s.agy_on_message(json!({ "event": "result", "result": { "status": "SUCCESS", "denied_actions": [{ "action": "command", "display_name": "RunCommand" }, { "action": "command", "display_name": "RunCommand" }] } })).await;
        let r = result(&d);
        assert_eq!((r["is_error"].as_bool(), r["subtype"].as_str(), r["denied"].clone()), (Some(false), Some("success"), json!(["RunCommand (command)", "RunCommand (command)"])));
        // a turn that was declined nothing says nothing of it
        s.agy.lock().unwrap().in_turn = true;
        s.agy_on_message(json!({ "event": "result", "result": { "status": "SUCCESS", "denied_actions": [] } })).await;
        assert!(result(&d).get("denied").is_none());
        clean(&d);
    }

    /// What a start of the Antigravity process settles before the process itself (agy.rs): a change of account writes down the
    /// home an unmarked conversation has lived under and clears the limit hit; a model the next account does not have is
    /// dropped, with one note; a retry left waiting by the previous process is dropped.
    #[tokio::test]
    async fn an_antigravity_start_after_a_change_of_account() {
        let (home_a, home_b) = ("/home/coder/.cloudos/accounts/antigravity-a".to_string(), "/home/coder/.cloudos/accounts/antigravity-b".to_string());
        let mut m = meta_of("antigravity");
        m.provider_session_id = Some("conv-a".into()); m.env.insert("HOME".into(), home_a.clone()); m.account = Some("antigravity-a".into());
        m.model = Some("claude-opus-5-5".into()); m.limit_hit = Some(json!({ "at": 1, "source": "result" }));
        let (s, d) = session_over(m, &[]);
        // the account changes: the conversation's home is written down while the record still says it
        s.reassign(Some("antigravity-b".into()), HashMap::from([("HOME".to_string(), home_b.clone())]), Vec::new());
        assert_eq!(std::fs::read_to_string(d.join(crate::agy::HOME_MARK)).unwrap(), home_a);
        let now = s.meta.lock().unwrap().clone();
        assert_eq!((now.account.as_deref(), now.env.get("HOME").map(String::as_str), now.limit_hit.is_none()), (Some("antigravity-b"), Some(home_b.as_str()), true));
        assert_eq!(s.agy_resume_conversation(&now), None, "under the new account's home agy starts a new conversation");
        // the model: the next account's own list does not name the gate's one — dropped, and said once
        let own = vec![("gemini-3.1-pro-high".to_string(), "Gemini 3.1 Pro (High)".to_string())];
        assert_eq!(s.agy_model_for_account(now.model.clone(), &own), None);
        let kept = { s.meta.lock().unwrap().model.clone() };
        assert!(kept.is_none(), "the record forgets it");
        assert_eq!(s.agy_model_for_account(kept, &own), None);
        let said: Vec<String> = naive(&d).iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"]["message"].as_str().unwrap_or("").to_string()).filter(|n| n.starts_with("this Antigravity account has no model claude-opus-5-5")).collect();
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(s.agy_model_for_account(Some("gemini-3.1-pro-high".into()), &own).as_deref(), Some("gemini-3.1-pro-high"));
        assert_eq!(s.agy_model_for_account(Some("anything".into()), &[]).as_deref(), Some("anything"), "a list that could not be asked for settles nothing");
        // the process about to start: a retry the previous one left waiting is not this one's
        { let mut st = s.agy.lock().unwrap(); st.in_turn = true; st.retry_gen = 7; st.text = "half".into(); }
        s.agy_reset_for_start(&["agy".to_string()], false, own.clone());
        { let st = s.agy.lock().unwrap(); assert!(!st.in_turn && st.retry_gen == 8 && st.text.is_empty() && st.native && st.spawned_args == vec!["agy".to_string()] && st.native_models == own); }
        clean(&d);
    }
    use super::*;
    use crate::journal::DEDUPE_BACKUP;
    #[test]
    fn claude_model_1m_normalization() {
        assert_eq!(normalize_claude_model("claude-fable-5-1"), "claude-fable-5-1[1m]");
        assert_eq!(normalize_claude_model("claude-fable-5-1[1m]"), "claude-fable-5-1[1m]");
        assert_eq!(normalize_claude_model("claude-opus-5-5"), "claude-opus-5-5[1m]");
        assert_eq!(normalize_claude_model("claude-sonnet-5"), "claude-sonnet-5[1m]");
        assert_eq!(normalize_claude_model("claude-haiku-4-5-20251001"), "claude-haiku-4-5-20251001");
        assert_eq!(normalize_claude_model("claude-opus-4-6"), "claude-opus-4-6");
        assert_eq!(normalize_claude_model("opus"), "opus");
        // subscription catalog: Opus/Sonnet without a 1M variant, Fable with the tag → [1m] only for Fable; API catalog: "1M context"
        // variants exist
        let sub = vec![json!({ "value": "opus", "description": "Opus 5.5 · Best for everyday, complex tasks", "resolved": "claude-opus-5-5" }), json!({ "value": "claude-fable-5-1[1m]", "description": "Fable 5.1 · Most capable", "resolved": "claude-fable-5-1" })];
        assert!(!claude_1m_listed(&sub, "claude-opus-5-5")); assert!(!claude_1m_listed(&sub, "claude-sonnet-5-5")); assert!(claude_1m_listed(&sub, "claude-fable-5-1"));
        let api = vec![json!({ "value": "opus[1m]", "description": "Opus 5.5 with 1M context · Best for everyday, complex tasks" })];
        assert!(claude_1m_listed(&api, "claude-opus-5-5")); assert!(!claude_1m_listed(&api, "claude-sonnet-5"));
        assert_eq!(fmt_ts(1_790_944_070_000), "2026-10-02 12:27");
        assert_eq!(fmt_ts(0), "1970-01-01 00:00");
        let t = "Move the migration of queues to NATS, then check the workers"; let n = norm_text(t);
        assert!(snippet(t, &n, "queues").contains("migration of queues"));
        assert_eq!(norm_text("Ёлка"), "елка");
    }

    /// "yes" typed, and "yes" said aloud a minute later: two messages. The spoken one comes with the engine's uuid and is journaled by
    /// the stream itself — not a second copy of the typed one, and its own line of the provider's journal is.
    #[test]
    fn what_was_said_aloud_is_no_copy_of_what_was_typed() {
        let msg = |ts: u64, more: Value| { let mut v = json!({ "kind": "user", "ts": ts, "content": [{ "type": "text", "text": "yes" }] }); for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); } v };
        let (typed, said) = (msg(1_000_000, json!({})), msg(1_060_000, json!({ "voice": true, "uuid": "u-1" })));
        assert!(!Known::of(&[typed.clone()]).has(&said));
        let mut k = Known::of(&[typed, said]);
        assert!(k.has(&msg(1_060_000, json!({ "uuid": "u-1" }))) && k.has(&msg(1_000_500, json!({ "uuid": "u-0" }))), "the lines of the file are copies of the two");
        assert!(!k.has(&msg(1_061_000, json!({ "uuid": "u-2" }))));
    }

    #[test]
    fn permission_rules_are_the_allowed_ones() {
        let perms = json!([{ "type": "addRules", "behavior": "allow", "destination": "session", "rules": [{ "toolName": "Bash", "ruleContent": "git diff:*" }, { "toolName": "Read", "ruleContent": "" }] }]);
        let rules = permission_rules(Some(&perms));
        assert_eq!(rules, vec![("Bash".to_string(), "git diff:*".to_string()), ("Read".to_string(), String::new())]);
        assert!(permission_rules(Some(&json!([{ "type": "addRules", "behavior": "deny", "rules": [{ "toolName": "Bash", "ruleContent": "rm:*" }] }]))).is_empty());
    }

    #[test]
    fn usage_accumulates_from_result_events() {
        // total_cost_usd is cumulative: 0.01 → 0.03 means turns of 0.01 and 0.02
        let mut u = Usage::default(); let mut last = 0.0;
        let e1 = json!({ "usage": { "input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 7 }, "total_cost_usd": 0.01 });
        let e2 = json!({ "usage": { "input_tokens": 1 }, "total_cost_usd": 0.03 });
        let d1 = cost_delta(&mut last, &e1); add_usage(&mut u, &e1, d1);
        let d2 = cost_delta(&mut last, &e2); add_usage(&mut u, &e2, d2);
        assert_eq!((u.input, u.output, u.cache_read, u.cache_create, u.turns), (11, 5, 100, 7, 2));
        assert!((u.cost_usd - 0.03).abs() < 1e-9 && (d1 - 0.01).abs() < 1e-9 && (d2 - 0.02).abs() < 1e-9);
        // a local command (num_turns 0) is not a turn and does not shift the baseline; a drop of
        // the total is a new baseline
        assert_eq!(cost_delta(&mut last, &json!({ "num_turns": 0, "total_cost_usd": 99.0 })), 0.0);
        assert!((cost_delta(&mut last, &json!({ "total_cost_usd": 0.005 })) - 0.005).abs() < 1e-9);
        // a picked-up conversation: the baseline starts from the cost-state base, the first result
        // yields only its own turn
        let mut base = 952.5; assert!((cost_delta(&mut base, &json!({ "total_cost_usd": 959.45 })) - 6.95).abs() < 1e-6);
    }

    #[test]
    fn journal_persists_and_resumes_seq() {
        let d = tempfile_dir();
        let mut j = Journal::open(&d).unwrap();
        j.append(json!({ "kind": "user" }));
        let second = j.append(json!({ "kind": "assistant" }));
        assert_eq!(second["seq"], 2);
        let j2 = Journal::open(&d).unwrap();
        assert_eq!(j2.seq, 2);
        assert_eq!(j2.events().len(), 2);
    }

    #[test]
    fn meta_public_hides_env_values() {
        let m = Meta { id: "x".into(), agent: "claude".into(), cwd: "/".into(), title: "t".into(), label: None, limit_hit: None, created_at: 0, provider_session_id: None, model: None, permission_mode: None, account: Some("acc".into()), env: HashMap::from([("ANTHROPIC_API_KEY".to_string(), "sk-secret".to_string())]), unset: vec!["ANTHROPIC_BASE_URL".into()], imported: false, transcript: None, synced_lines: None, usage_base: None, effort: None, import_v: None, max_thinking_tokens: None, service_tier: None, fast_off: None, cache_ttl: None, allowed_tools: Vec::new(), disallowed_tools: Vec::new(), resume_at: None, context_window: None, own_run: None, journal_rev: 0, bot: None, origin: None, asleep: false, queue_paused: false, engine: None };
        let p = m.public();
        assert_eq!(p.env.get("ANTHROPIC_API_KEY").map(String::as_str), Some("•••"));
        assert_eq!(p.unset, vec!["ANTHROPIC_BASE_URL"]);
        assert!(!serde_json::to_string(&p).unwrap().contains("sk-secret"));
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("--session-id"), "--session-id");
        assert_eq!(shell_quote("a b'c"), "'a b'\\''c'");
    }

    // ---- second copies from the provider journal (the feed that "lost" its history after every agentd restart) ----

    fn ev(seq: u64, kind: &str, extra: Value) -> Value {
        let mut e = json!({ "seq": seq, "kind": kind, "ts": 1_000_000 + seq * 1000 });
        for (k, v) in extra.as_object().cloned().unwrap_or_default() { e[k] = v; }
        e
    }
    fn text(t: &str) -> Value { json!([{ "type": "text", "text": t }]) }
    fn result(id: &str) -> Value { json!([{ "type": "tool_result", "tool_use_id": id, "content": "out" }]) }

    /// The journal of a turn as the stream records it, an agentd restart, and the same turn read back from the file.
    fn journal_after_a_restart() -> Vec<Value> {
        vec![
            ev(1, "user", json!({ "content": text("build the project") })),                                   // our own send: no uuid
            ev(2, "assistant", json!({ "content": [{ "type": "tool_use", "id": "t1", "name": "Bash" }], "uuid": "a1" })),
            ev(3, "tool_result", json!({ "content": result("t1") })),
            ev(4, "assistant", json!({ "content": text("ready"), "uuid": "a2" })),
            ev(5, "result", json!({ "subtype": "success" })),
            ev(6, "status", json!({ "status": "idle" })),
            ev(7, "system", json!({ "subtype": "agentd_restart" })),
            ev(8, "spawn", json!({})),
            // read back from the provider journal: the CLI's own time and uuid on the message, the same call id on the result
            ev(9, "user", json!({ "content": text("build the project"), "uuid": "u1", "ts": 1_002_500u64 })),
            ev(10, "tool_result", json!({ "content": result("t1"), "ts": 1_003_100u64 })),
            ev(11, "initialized", json!({})),
            ev(12, "status", json!({ "status": "idle" })),
        ]
    }

    #[test]
    fn second_copies_are_told_from_new_events() {
        let j = journal_after_a_restart();
        assert_eq!(surplus(&j).copies, [9u64, 10].into_iter().collect(), "the message and the result of a tool that were read a second time");
        // the same words sent twice are two messages: each takes one copy, a third one from the terminal stays
        let twice = vec![
            ev(1, "user", json!({ "content": text("yes") })), ev(2, "user", json!({ "content": text("yes"), "ts": 1_900_000u64 })),
            ev(3, "user", json!({ "content": text("yes"), "uuid": "u1", "ts": 1_001_200u64 })), ev(4, "user", json!({ "content": text("yes"), "uuid": "u2", "ts": 1_900_300u64 })),
            ev(5, "user", json!({ "content": text("yes"), "uuid": "u3", "ts": 1_900_900u64 })),
            ev(6, "status", json!({})),
        ];
        assert_eq!(surplus(&twice).copies, [3u64, 4].into_iter().collect());
        // the same words an hour later, typed in the terminal — a message of its own
        let later = vec![ev(1, "user", json!({ "content": text("continue") })), ev(2, "user", json!({ "content": text("continue"), "uuid": "u9", "ts": 1_000_000u64 + 3_600_000 })), ev(3, "status", json!({}))];
        assert!(surplus(&later).is_empty());
        // a result is a copy only when every call in it was already answered; an event without ids is never one
        let results = vec![
            ev(1, "tool_result", json!({ "content": result("t1") })), ev(2, "tool_result", json!({ "content": [result("t1")[0].clone(), result("t2")[0].clone()] })),
            ev(3, "tool_result", json!({ "content": result("t2") })), ev(4, "tool_result", json!({ "content": [{ "type": "tool_result", "content": "no id" }] })),
            ev(5, "status", json!({})),
        ];
        assert_eq!(surplus(&results).copies, [3u64].into_iter().collect());
        // the same line of the owner read back twice: the first copy is told by the words, the second by the uuid
        let reread = vec![
            ev(1, "user", json!({ "content": text("yes") })), ev(2, "user", json!({ "content": text("yes"), "uuid": "u1", "ts": 1_001_100u64 })),
            ev(3, "user", json!({ "content": text("yes"), "uuid": "u1", "ts": 1_001_100u64 })), ev(4, "status", json!({})),
        ];
        assert_eq!(surplus(&reread).copies, [2u64, 3].into_iter().collect());
        // a copy at the very end is a copy too (the journal keeps its place — see the rewrite test)
        let tail = vec![ev(1, "tool_result", json!({ "content": result("t1") })), ev(2, "tool_result", json!({ "content": result("t1") }))];
        assert_eq!(surplus(&tail).copies, [2u64].into_iter().collect());
        // nothing to remove in an ordinary journal
        assert!(surplus(&journal_after_a_restart()[..8]).is_empty());
    }

    #[test]
    fn provider_journal_brings_only_what_is_new() {
        let j: Vec<Value> = journal_after_a_restart()[..8].to_vec();
        // what the file holds for the lines our own process wrote, plus a message typed in the native TUI afterwards
        let parsed = vec![
            json!({ "kind": "user", "content": text("build the project"), "uuid": "u1", "ts": 1_002_500u64 }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "Bash" }], "uuid": "a1" }),
            json!({ "kind": "tool_result", "content": result("t1"), "parent_tool_use_id": null }),
            json!({ "kind": "assistant", "content": text("ready"), "uuid": "a2" }),
            json!({ "kind": "user", "content": text("and now the tests"), "uuid": "u2", "ts": 9_000_000u64 }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t2", "name": "Bash" }], "uuid": "a3" }),
            json!({ "kind": "tool_result", "content": result("t2"), "parent_tool_use_id": null }),
        ];
        let fresh = not_yet_known(&j, parsed.clone());
        assert_eq!(fresh.iter().map(|e| e.get("uuid").and_then(|u| u.as_str()).unwrap_or("result").to_string()).collect::<Vec<_>>(), vec!["u2", "a3", "result"], "only the turn from the terminal");
        // read a second time (the mark was lost again): nothing
        let mut j2 = j.clone(); j2.extend(fresh);
        assert!(not_yet_known(&j2, parsed).is_empty());
    }

    /// A run with a compaction, a background task, a model switch and an interruption; agentd restarts while the process is
    /// alive, and the provider journal is read back.
    fn journal_with_the_clis_own_lines() -> Vec<Value> {
        vec![
            ev(1, "spawn", json!({})),
            ev(2, "user", json!({ "content": text("build the project") })),
            ev(3, "init", json!({})),
            ev(4, "assistant", json!({ "content": text("assembling"), "uuid": "a1", "usage": null, "local": false })),
            ev(5, "system", json!({ "subtype": "compact_boundary" })),
            ev(6, "task", json!({ "subtype": "task_notification" })),
            // the output of a slash command as the stream gives it
            ev(7, "assistant", json!({ "content": text("Set model to opus"), "uuid": "l1", "usage": null, "local": true, "model": "<synthetic>" })),
            ev(8, "interrupt", json!({})),
            ev(9, "result", json!({ "subtype": "success" })),                                             // the last thing the stream delivered
            ev(10, "status", json!({ "status": "idle" })),
            ev(11, "system", json!({ "subtype": "agentd_restart" })),
            ev(12, "spawn", json!({})),
            // the CLI's own lines of that run, read back from its journal — each with the CLI's time
            ev(13, "user", json!({ "content": text("This session is being continued from a previous conversation that ran out of context."), "uuid": "s1", "ts": 1_005_000u64 })),
            ev(14, "user", json!({ "content": text("<task-notification><task-id>b1</task-id><status>completed</status></task-notification>"), "uuid": "n1", "ts": 1_006_000u64 })),
            ev(15, "user", json!({ "content": text("/model opus"), "uuid": "c1", "ts": 1_006_500u64 })),
            ev(16, "assistant", json!({ "content": text("Set model to opus"), "uuid": "c2", "local": true, "model": "<synthetic>", "ts": 1_006_600u64 })),
            ev(17, "user", json!({ "content": text("[Request interrupted by user]"), "uuid": "i1", "ts": 1_008_000u64 })),
            // typed in the native TUI after our process had gone quiet — not ours
            ev(18, "user", json!({ "content": text("and now the tests"), "uuid": "t1", "ts": 1_010_500u64 })),
            ev(19, "initialized", json!({})),
            ev(20, "status", json!({ "status": "idle" })),
        ]
    }

    #[test]
    fn own_lines_read_back_in_another_form_are_told_by_the_time_of_the_run() {
        let j = journal_with_the_clis_own_lines();
        let found = surplus(&j);
        assert_eq!(found.echoes, [13u64, 14, 15, 16, 17].into_iter().collect(), "the summary, the notification, the command with its output, the mark of an interruption");
        assert!(found.copies.is_empty());
        // a journal from before the restart note (the run is not closed by anything): the messages are still told by their
        // time, the command card is left alone — a card of the stream would look the same there
        let unclosed: Vec<Value> = j.iter().filter(|e| !matches!(seq_of(e), Some(11) | Some(12))).cloned().collect();
        assert_eq!(surplus(&unclosed).echoes, [13u64, 14, 15, 17].into_iter().collect());
        // the same lines in a conversation that never ran under agentd (picked up from the disk, continued in the TUI) stay
        let picked_up: Vec<Value> = j[12..18].to_vec();
        assert!(surplus(&picked_up).is_empty());
        // a message typed in the TUI between two of our runs, read when the second run is long over
        let mut between = j[..10].to_vec();
        between.extend([ev(11, "exit", json!({})), ev(12, "user", json!({ "content": text("from the terminal"), "uuid": "t2", "ts": 1_011_500u64 })), ev(13, "spawn", json!({})), ev(14, "init", json!({})), ev(15, "exit", json!({}))]);
        assert!(surplus(&between).is_empty());
    }

    #[test]
    fn after_a_stop_with_a_live_process_only_what_the_stream_had_not_delivered_is_read() {
        let j: Vec<Value> = journal_with_the_clis_own_lines()[..10].to_vec();
        let parsed = vec![
            json!({ "kind": "user", "content": text("build the project"), "uuid": "u1", "ts": 1_002_100u64 }),
            // unknown to our journal, yet before a line it knows: the stream had delivered it (in whatever form)
            json!({ "kind": "assistant", "content": text("No response requested."), "uuid": "a0", "model": "<synthetic>" }),
            json!({ "kind": "assistant", "content": text("assembling"), "uuid": "a1" }),
            json!({ "kind": "user", "content": text("This session is being continued from a previous conversation that ran out of context."), "uuid": "s1", "ts": 1_005_000u64 }),
            json!({ "kind": "user", "content": text("/model opus"), "uuid": "c1", "ts": 1_006_500u64 }),
            json!({ "kind": "assistant", "content": text("Set model to opus"), "uuid": "c2", "local": true, "model": "<synthetic>" }),
            json!({ "kind": "assistant", "content": text("Set model to opus"), "uuid": "l1", "model": "<synthetic>" }),
            json!({ "kind": "user", "content": text("[Request interrupted by user]"), "uuid": "i1", "ts": 1_008_000u64 }),
            // written by the process when agentd was already gone
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t9", "name": "Bash" }], "uuid": "a9" }),
            json!({ "kind": "tool_result", "content": result("t9"), "parent_tool_use_id": null }),
        ];
        let fresh = news_of_own_run(&j, parsed.clone());
        assert_eq!(fresh.iter().map(|e| e.get("uuid").and_then(|u| u.as_str()).unwrap_or("result").to_string()).collect::<Vec<_>>(), vec!["a9", "result"]);
        // the same file read as if somebody else had written it (the old way) brings the CLI's own lines as messages
        assert!(not_yet_known(&j, parsed.clone()).iter().any(|e| e.get("uuid").and_then(|u| u.as_str()) == Some("s1")));
        // read a second time: nothing
        let mut j2 = j.clone(); j2.extend(fresh);
        assert!(news_of_own_run(&j2, parsed).is_empty());
        // nothing of the file is known yet (agentd went away right after the start): the answers come, the owner's side does not
        let early = news_of_own_run(&j[..2], vec![
            json!({ "kind": "user", "content": text("build the project"), "uuid": "u1", "ts": 1_002_100u64 }),
            json!({ "kind": "assistant", "content": text("assembling"), "uuid": "a1" }),
        ]);
        assert_eq!(early.len(), 1);
        assert_eq!(early[0]["uuid"], "a1");
    }

    #[test]
    fn a_dropped_last_event_leaves_its_place_in_the_numbering() {
        let d = tempfile_dir();
        let lines = vec![ev(1, "user", json!({ "content": text("yes") })), ev(2, "status", json!({})), ev(3, "user", json!({ "content": text("yes"), "uuid": "u1", "ts": 1_001_200u64 }))];
        std::fs::write(d.join("events.jsonl"), lines.iter().map(|e| e.to_string() + "\n").collect::<String>()).unwrap();
        let mut j = Journal::open(&d).unwrap();
        assert_eq!(j.dedupe(&d).unwrap(), 1);
        assert_eq!(j.events().iter().map(|e| (seq_of(e).unwrap(), e["kind"].as_str().unwrap().to_string())).collect::<Vec<_>>(), vec![(1, "user".to_string()), (2, "status".to_string()), (3, "blank".to_string())]);
        assert_eq!(j.events()[2]["ts"], 1_001_200u64);
        assert!(j.events()[2].get("content").is_none() && j.events()[2].get("uuid").is_none());
        assert_eq!(j.dedupe(&d).unwrap(), 0, "an empty place is no copy");
        assert_eq!(seq_of(&j.append(json!({ "kind": "status" }))), Some(4));
        drop(j);
        let again = Journal::open(&d).unwrap();
        assert_eq!((again.events().len(), again.seq), (4, 4));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn journal_is_rewritten_without_second_copies_and_keeps_its_numbering() {
        let d = tempfile_dir();
        let body: String = journal_after_a_restart().iter().map(|e| e.to_string() + "\n").collect();
        std::fs::write(d.join("events.jsonl"), body).unwrap();
        let mut j = Journal::open(&d).unwrap();
        assert_eq!(j.dedupe(&d).unwrap(), 2);
        assert_eq!(j.events().iter().filter_map(seq_of).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7, 8, 11, 12]);
        assert_eq!(j.dedupe(&d).unwrap(), 0, "a second pass finds nothing");
        // the file holds the same, a new event continues the numbering
        let next = j.append(json!({ "kind": "status" }));
        assert_eq!(seq_of(&next), Some(13));
        drop(j);
        let again = Journal::open(&d).unwrap();
        assert_eq!(again.events().len(), 11);
        assert_eq!(again.seq, 13);
        assert!(!d.join("events.jsonl.tmp").exists());
        // the journal as it was is kept next to it, and a later cleanup does not overwrite that copy
        assert_eq!(std::fs::read_to_string(d.join(DEDUPE_BACKUP)).unwrap().lines().count(), 12);
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- the journal is on the disk, not in memory: every reader says what it said when all the events were held ----
    //
    // Each test below puts a journal on the disk, loads a session over it and holds what the session answers against the
    // answer of the old code — kept here word for word, working over all the events of the file parsed at once (`naive`).

    use crate::journal::testkit::{conversation, every_kind, naive, numbered};

    fn meta_of(agent: &str) -> Meta {
        Meta { id: uuid::Uuid::new_v4().to_string(), agent: agent.into(), cwd: "/".into(), title: "Backlog and transfer: build".into(), label: None, limit_hit: None, created_at: 1_790_000_000, provider_session_id: None, model: Some("claude-opus-5-5".into()), permission_mode: None, account: None, env: HashMap::new(), unset: Vec::new(), imported: false, transcript: None, synced_lines: None, usage_base: None, effort: None, import_v: None, max_thinking_tokens: None, service_tier: None, fast_off: None, cache_ttl: None, allowed_tools: Vec::new(), disallowed_tools: Vec::new(), resume_at: None, context_window: None, own_run: None, journal_rev: 0, bot: None, origin: None, asleep: false, queue_paused: false, engine: None }
    }

    /// A session loaded over a journal that is on the disk as given; with it, the session's directory.
    fn session_over(meta: Meta, events: &[Value]) -> (Arc<Session>, PathBuf) {
        let d = crate::journal::testkit::dir().join(&meta.id);
        std::fs::create_dir_all(&d).unwrap();
        crate::journal::testkit::write(&d, events);
        (Session::load(d.clone(), meta).unwrap(), d)
    }
    fn clean(d: &PathBuf) { let _ = std::fs::remove_dir_all(d.parent().unwrap()); }

    /// What an export hands to its sink, piece by piece.
    fn pieces(export: impl FnOnce(&mut dyn FnMut(Vec<u8>) -> bool) -> Result<()>) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        export(&mut |piece| { out.push(piece); true }).unwrap();
        out
    }

    fn after_in_memory(events: &[Value], since: u64, limit: usize) -> Vec<Value> {
        events.iter().filter(|e| e.get("seq").and_then(|s| s.as_u64()).unwrap_or(0) > since).take(limit).cloned().collect()
    }

    /// `Session::search` as it was.
    fn search_in_memory(title: &str, created_at: u64, events: &[Value], words: &[String], max: usize) -> Vec<Value> {
        let mut hits = Vec::new();
        if words.is_empty() { return hits }
        if words.iter().all(|w| norm_text(title).contains(w.as_str())) { hits.push(json!({ "seq": 0, "ts": created_at * 1000, "role": "title", "snippet": title })); }
        for e in events.iter() {
            if hits.len() >= max { break }
            let kind = e.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            if kind != "user" && kind != "assistant" { continue }
            if e.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false) { continue }
            let text = event_text(e);
            if text.trim().is_empty() { continue }
            let n = norm_text(&text);
            if !words.iter().all(|w| n.contains(w.as_str())) { continue }
            hits.push(json!({ "seq": e.get("seq"), "ts": e.get("ts"), "role": if kind == "user" { "user" } else { "agent" }, "snippet": snippet(&text, &n, &words[0]) }));
        }
        hits
    }

    /// `Session::export_md` as it was.
    fn export_md_in_memory(meta: &Meta, usage: &Usage, events: &[Value]) -> String {
        let mut out = format!("# {}\n\n", if meta.title.trim().is_empty() { meta.id.clone() } else { meta.title.clone() });
        out.push_str(&format!("- Engine: {}{}\n- Directory: {}\n- Created: {} UTC\n- Turns: {} · tokens {}↑ {}↓ (cache {} / {}) · ${:.2}\n\n---\n\n",
            crate::engines::title(&meta.agent), meta.model.as_deref().map(|m| format!(" · {m}")).unwrap_or_default(), meta.cwd, fmt_ts(meta.created_at * 1000), usage.turns, usage.input, usage.output, usage.cache_read, usage.cache_create, usage.cost_usd));
        let mut results: HashMap<String, (String, bool)> = HashMap::new();
        for e in events.iter() {
            if let Some(arr) = e.get("content").and_then(|c| c.as_array()) { if e.get("kind").and_then(|k| k.as_str()) == Some("tool_result") {
                for b in arr { if let (Some(id), Some(c)) = (b.get("tool_use_id").and_then(|i| i.as_str()), b.get("content")) { let txt = match c { Value::String(s) => s.clone(), Value::Array(a) => a.iter().filter_map(|x| x.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"), _ => String::new() }; results.insert(id.to_string(), (txt, b.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false))); } }
            } }
        }
        for e in events.iter() {
            let kind = e.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            if e.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false) { continue }
            let ts = e.get("ts").and_then(|t| t.as_u64()).map(fmt_ts).unwrap_or_default();
            match kind {
                "user" => { let t = event_text(e); if !t.trim().is_empty() { out.push_str(&format!("**Owner** · {ts}\n\n{}\n\n", t.trim())); } }
                "assistant" => {
                    for b in e.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default() {
                        match b.get("type").and_then(|t| t.as_str()) {
                            Some("text") => { let t = b.get("text").and_then(|t| t.as_str()).unwrap_or("").trim(); if !t.is_empty() { out.push_str(&format!("**Agent** · {ts}\n\n{t}\n\n")); } }
                            Some("tool_use") => {
                                let name = b.get("name").and_then(|n| n.as_str()).unwrap_or("Tool");
                                let input = b.get("input").cloned().unwrap_or(Value::Null);
                                let what = input.get("command").or(input.get("file_path")).or(input.get("path")).or(input.get("pattern")).or(input.get("url")).or(input.get("title")).and_then(|x| x.as_str()).map(str::to_string).unwrap_or_else(|| serde_json::to_string(&input).unwrap_or_default());
                                out.push_str(&format!("▸ **{name}**: `{}`\n", what.replace('`', "'").chars().take(300).collect::<String>()));
                                if let Some((res, err)) = b.get("id").and_then(|i| i.as_str()).and_then(|i| results.get(i)) {
                                    let res_t: String = res.chars().take(4000).collect();
                                    if !res_t.trim().is_empty() { out.push_str(&format!("<details><summary>{}</summary>\n\n```\n{}\n```\n\n</details>\n\n", if *err { "error" } else { "result" }, res_t.trim_end())); } else { out.push('\n'); }
                                } else { out.push('\n'); }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The totals as `Session::load` and `recount_usage` counted them: a loop over all the events.
    fn totals_in_memory(base: Option<&Usage>, events: &[Value]) -> (Value, f64, Option<String>) {
        let mut usage = base.cloned().unwrap_or_default();
        let mut last_total = base.map(|b| b.cost_usd).unwrap_or(0.0);
        let mut last_text: Option<String> = None;
        for ev in events {
            if ev.get("kind").and_then(|k| k.as_str()) == Some("result") {
                let delta = cost_delta(&mut last_total, ev);
                add_usage(&mut usage, ev, delta);
                if let Some(t) = ev.get("text").and_then(|t| t.as_str()).filter(|_| ev.get("quiet") != Some(&json!(true)) && ev.get("untold") != Some(&json!(true))) { last_text = Some(t.chars().take(200).collect()); }
            }
        }
        (serde_json::to_value(&usage).unwrap(), last_total, last_text)
    }
    fn totals_of(s: &Session) -> (Value, f64, Option<String>) {
        (serde_json::to_value(&*s.usage.lock().unwrap()).unwrap(), *s.last_total_cost.lock().unwrap(), s.last_text.lock().unwrap().clone())
    }

    #[test]
    fn search_reads_the_messages_from_the_disk_and_finds_what_it_found() {
        let mut events = every_kind();
        events.extend(conversation(12, 31));
        let (s, d) = session_over(meta_of("claude"), &numbered(events, true));
        // more arrive after the start: the last messages are in memory, the rest in the file
        for ev in conversation(2, 33) { s.emit(ev); }
        let all = naive(&d);
        let meta = s.meta.lock().unwrap().clone();
        for query in ["queue", "backlog transfer", "елка", "ЁЛКА", "tests index journal", "nosuchword", "build project", "build", "typed terminal", "plain string", "subagent looks", "#1"] {
            let words: Vec<String> = norm_text(query).split_whitespace().map(str::to_string).collect();
            for max in [0usize, 1, 2, 3, 50] {
                assert_eq!(s.search(&words, max), search_in_memory(&meta.title, meta.created_at, &all, &words, max), "“{query}”, at most {max}");
            }
        }
        assert!(s.search(&["queue".to_string()], 50).len() > 3 && s.search(&[], 3).is_empty() && s.search(&["subagent".to_string()], 3).is_empty());
        clean(&d);
    }

    #[test]
    fn exports_written_from_the_disk_are_the_exports_written_from_memory_to_the_byte() {
        let mut events = every_kind();
        events.extend(conversation(40, 31));
        // a call answered twice (the last answer counts), one never answered, one answered with something that is not text,
        // one answered with blanks; a line of results that is not a list
        events.push(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "twice", "name": "Read", "input": { "file_path": "/a" } }, { "type": "tool_use", "id": "never", "name": "Grep", "input": { "pattern": "x" } }, { "type": "tool_use", "id": "odd", "name": "Write", "input": { "n": 1 } }, { "type": "tool_use", "id": "blank", "input": {} }], "uuid": "ax" }));
        events.push(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "twice", "content": "first" }, { "type": "tool_result", "tool_use_id": "odd", "content": { "not": "text" } }, { "type": "tool_result", "tool_use_id": "blank", "content": "   " }] }));
        events.push(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "twice", "content": "second", "is_error": true }, { "type": "tool_result", "tool_use_id": "twice" }] }));
        events.push(json!({ "kind": "tool_result", "content": "not a list" }));
        // Codex: its journal is left as it is at the start (in a Claude journal the second answer would go as a copy)
        let mut meta = meta_of("codex");
        meta.usage_base = Some(Usage { input: 5, output: 6, cache_read: 7, cache_create: 8, cost_usd: 1.25, turns: 0, ..Default::default() });
        let (s, d) = session_over(meta, &numbered(events, true));
        for ev in conversation(2, 35) { s.emit(ev); }
        let all = naive(&d);
        let (meta, usage) = (s.meta.lock().unwrap().clone(), s.usage.lock().unwrap().clone());
        let md = pieces(|sink| s.export_md_to(sink));
        let was = export_md_in_memory(&meta, &usage, &all);
        assert!(was.contains("<details><summary>error</summary>\n\n```\nsecond\n```") && !was.contains("first"));
        assert_eq!(String::from_utf8(md.concat()).unwrap(), was);
        let json = pieces(|sink| s.export_json_to(sink));
        assert_eq!(String::from_utf8(json.concat()).unwrap(), serde_json::to_string_pretty(&json!({ "session": meta.public(), "events": all })).unwrap());
        assert!(md.len() > 1 && json.len() > 3, "the export goes in pieces: {} and {}", md.len(), json.len());
        // nobody is listening any more: the export stops at once
        let mut taken = 0;
        s.export_json_to(&mut |_| { taken += 1; false }).unwrap();
        s.export_md_to(&mut |_| { taken += 1; false }).unwrap();
        assert_eq!(taken, 2);
        // an empty journal
        let (empty, d2) = session_over(meta_of("claude"), &[]);
        let meta = empty.meta.lock().unwrap().clone();
        assert_eq!(String::from_utf8(pieces(|sink| empty.export_json_to(sink)).concat()).unwrap(), serde_json::to_string_pretty(&json!({ "session": meta.public(), "events": Vec::<Value>::new() })).unwrap());
        assert_eq!(String::from_utf8(pieces(|sink| empty.export_md_to(sink)).concat()).unwrap(), export_md_in_memory(&meta, &Usage::default(), &[]));
        clean(&d);
        clean(&d2);
    }

    #[test]
    fn pages_and_single_events_go_out_as_the_same_json() {
        let mut events = every_kind();
        events.extend(conversation(10, 41));
        events.push(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "long", "content": "a long listing\n".repeat(3000) }], "parent_tool_use_id": null }));
        let (s, d) = session_over(meta_of("claude"), &numbered(events, true));
        for ev in conversation(2, 43) { s.emit(ev); }
        let all = naive(&d);
        let top = all.iter().filter_map(seq_of).max().unwrap();
        // the handler as it was: the events after `since`, each made lightweight when asked so, as one JSON array
        let page = |since: u64, limit: usize, light: bool| -> Vec<u8> {
            let list = after_in_memory(&all, since, limit);
            serde_json::to_vec(&if light { list.iter().map(lite).collect() } else { list }).unwrap()
        };
        assert!(page(0, 5000, true).len() + 10_000 < page(0, 5000, false).len(), "the sample has something to lighten");
        for since in [0, 1, 5, top / 2, top.saturating_sub(300), top - 20, top - 1, top, top + 7] {
            for limit in [0usize, 1, 60, 500, 5000] {
                for light in [false, true] {
                    assert_eq!(s.events_json(since, limit, light).unwrap(), page(since, limit, light), "after {since}, at most {limit}, light: {light}");
                }
                assert_eq!(s.events_since(since, limit), after_in_memory(&all, since, limit));
            }
        }
        for seq in 0..=top + 2 {
            assert_eq!(s.event_at(seq), all.iter().find(|e| e.get("seq").and_then(|s| s.as_u64()) == Some(seq)).cloned(), "event {seq}");
        }
        clean(&d);
    }

    #[test]
    fn the_point_of_an_edit_or_a_fork_is_found_by_the_index_where_the_scan_found_it() {
        let mut events = every_kind();
        events.extend(conversation(8, 51));
        let mut events = numbered(events, true);
        // a line without a number (nothing agentd writes): the history kept by a fork has always included it
        events.insert(0, json!({ "kind": "assistant", "uuid": "no-number", "content": [{ "type": "text", "text": "before everything" }] }));
        let (s, d) = session_over(meta_of("claude"), &events);
        for ev in conversation(1, 53) { s.emit(ev); }
        let all = naive(&d);
        let top = all.iter().filter_map(seq_of).max().unwrap();
        let whole = s.journal.lock().unwrap().all();
        let mut found = std::collections::HashSet::new();
        for at in (0..=top + 2).chain([u64::MAX - 1, u64::MAX]) {
            let want = crate::fork::anchor_uuid(&all, at);
            assert_eq!(s.anchor_uuid(at).unwrap(), want, "an answer no later than {at}");
            assert_eq!(anchor_in(&whole, at).unwrap(), want);
            found.extend(want);
            // is this event a message of the owner — one that can be edited
            let was = all.iter().any(|e| e.get("seq").and_then(|s| s.as_u64()) == Some(at) && e.get("kind").and_then(|k| k.as_str()) == Some("user") && e.get("parent_tool_use_id").map(|p| p.is_null()).unwrap_or(true));
            assert_eq!(s.journal.lock().unwrap().any(|e| e.seq() == Some(at) && e.kind == Kind::User && !e.is_sub()), was, "event {at}");
        }
        assert!(found.len() > 20 && !found.contains("sa1") && found.contains("a1"), "{}", found.len());
        // the history a fork starts with: the journal up to the point, each event written anew
        for keep in [None, Some(0), Some(1), Some(top / 3), Some(top), Some(top + 5)] {
            let mut history = s.journal.lock().unwrap().all();
            if let Some(upto) = keep { history.retain(|e| e.seq_or_0() <= upto); }
            let copy = d.join("fork.jsonl");
            history.write_to(&copy).unwrap();
            assert_eq!(std::fs::read_to_string(&copy).unwrap(), crate::fork::ensure_json_lines(&all, keep), "the history up to {keep:?}");
        }
        clean(&d);
    }

    #[test]
    fn what_the_session_list_shows_is_kept_as_events_arrive_and_restored_in_one_pass() {
        // the expressions the session list, the auto-resume, the capabilities and the reconciliation used over the events in
        // memory
        let updated_at = |all: &[Value], created: u64| all.last().and_then(|e| e.get("ts").and_then(|t| t.as_u64())).map(|ms| ms / 1000).unwrap_or(0).max(created);
        let was_live = |all: &[Value]| {
            let last_status = all.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("status")).and_then(|e| e.get("status").and_then(|s| s.as_str()).map(str::to_string));
            let last_ts = all.last().and_then(|e| e.get("ts").and_then(|t| t.as_u64())).unwrap_or(0);
            matches!(last_status.as_deref(), Some("idle") | Some("working") | Some("waiting") | Some("starting")) && now_ms().saturating_sub(last_ts) < 24 * 3600 * 1000
        };
        let last_user = |all: &[Value]| -> Option<Value> {
            let content = all.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("user")).and_then(|e| e.get("content").cloned())?;
            let blocks: Vec<Value> = content.as_array().cloned().unwrap_or_default().into_iter().filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text")).collect();
            if blocks.is_empty() { None } else { Some(Value::Array(blocks)) }
        };
        let initialized = |all: &[Value]| all.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("initialized")).and_then(|e| e.get("response").cloned()).unwrap_or(Value::Null);
        let own_run = |all: &[Value]| all.iter().rev().find_map(|e| match e.get("kind").and_then(|k| k.as_str()) { Some("spawn") => Some(true), Some("exit") => Some(false), _ => None }).unwrap_or(false);
        let check = |s: &Session, all: &[Value], what: &str| {
            let (info, created) = (s.info(), s.meta.lock().unwrap().created_at);
            assert_eq!((info.updated_at, info.last_seq), (updated_at(all, created), all.last().and_then(seq_of).unwrap_or(0)), "{what}");
            assert_eq!(s.was_live(), was_live(all), "{what}");
            assert_eq!(s.last_user_content(), last_user(all), "{what}");
            assert_eq!(s.initialized(), initialized(all), "{what}");
            s.meta.lock().unwrap().own_run = None;
            assert_eq!(s.take_own_run(), own_run(all), "{what}");
        };
        // the events of a conversation that is going on right now (so that "was it alive" has something to say), and two that
        // are a day old
        let now = now_ms();
        let mut events = every_kind();
        events.extend(conversation(3, 61));
        let mut events: Vec<Value> = events.into_iter().enumerate().map(|(i, mut e)| { e["ts"] = json!(now - 600_000 + i as u64); e }).collect();
        events.insert(1, json!({ "kind": "status", "status": "idle", "ts": now - 25 * 3600 * 1000 }));
        events.insert(2, json!({ "kind": "user", "content": [{ "type": "image", "media_type": "image/png", "bytes": 7 }], "ts": now - 25 * 3600 * 1000 }));
        let events = numbered(events, true);
        let mut live = 0;
        for base in [None, Some(Usage { input: 5, output: 6, cache_read: 7, cache_create: 8, cost_usd: 952.5, turns: 3, ..Default::default() })] {
            // a journal that ends at every event in turn, loaded from the disk: one pass restores it all
            for n in 0..=events.len() {
                let mut meta = meta_of("codex");
                (meta.usage_base, meta.created_at) = (base.clone(), now / 1000 - 3 * 3600);
                let (s, d) = session_over(meta, &events[..n]);
                let all = naive(&d);
                check(&s, &all, &format!("a journal of the first {n} events"));
                assert_eq!(totals_of(&s), totals_in_memory(base.as_ref(), &all), "a journal of the first {n} events");
                live += s.was_live() as usize;
                clean(&d);
            }
        }
        assert!(live > 20 && live + 8 <= 2 * (events.len() + 1), "chats that were alive: {live} of {}", 2 * (events.len() + 1));
        // the same journal as its events arrive one by one: kept up to date by every append
        let (s, d) = session_over(meta_of("codex"), &[]);
        check(&s, &[], "an empty journal");
        for (i, ev) in events.iter().enumerate() {
            let mut ev = ev.clone();
            ev.as_object_mut().unwrap().remove("seq");
            s.emit(ev);
            check(&s, &naive(&d), &format!("after event {}", i + 1));
        }
        clean(&d);
    }

    #[test]
    fn totals_follow_the_journal_through_a_cleanup_at_the_start_and_a_cut() {
        // a Claude journal with second copies of its last turn — the message, a tool result, and one more at the very end
        let mut events = numbered(conversation(5, 71), false);
        let (said, done) = (events.iter().rev().find(|e| e["kind"] == "user").unwrap().clone(), events.iter().rev().find(|e| e["kind"] == "tool_result" && e["parent_tool_use_id"].is_null()).unwrap().clone());
        let mut seq = events.last().and_then(seq_of).unwrap();
        let mut again = |mut e: Value, uuid: Option<&str>| { seq += 1; e["seq"] = json!(seq); if let Some(u) = uuid { e["uuid"] = json!(u); e["ts"] = json!(e["ts"].as_u64().unwrap() + 900); } e };
        let copies = vec![again(said, Some("u-copy")), again(done.clone(), None), again(json!({ "kind": "status", "status": "idle", "ts": 5 }), None), again(done, None)];
        events.extend(copies);
        let before = events.clone();
        let base = Usage { input: 5, output: 6, cache_read: 7, cache_create: 8, cost_usd: 0.05, turns: 1, ..Default::default() };
        let mut meta = meta_of("claude");
        meta.usage_base = Some(base.clone());
        let (s, d) = session_over(meta, &events);
        // what the start used to leave of such a journal, and the totals of what it left
        let drop = surplus(&before);
        assert_eq!(drop.copies.len(), 3);
        let last = before.len() - 1;
        let text_of = |events: &[Value]| events.iter().map(|e| e.to_string() + "\n").collect::<String>();
        let cleaned: Vec<Value> = before.iter().enumerate().filter_map(|(i, e)| {
            if !seq_of(e).map(|s| drop.has(s)).unwrap_or(false) { return Some(e.clone()) }
            (i == last).then(|| json!({ "seq": e.get("seq"), "ts": e.get("ts"), "kind": "blank" }))
        }).collect();
        assert_eq!(std::fs::read_to_string(d.join("events.jsonl")).unwrap(), text_of(&cleaned));
        // from here on — the journal as a start reads it from the file
        let cleaned = naive(&d);
        assert_eq!((cleaned.len(), cleaned.last().unwrap()["kind"].as_str()), (before.len() - 2, Some("blank")));
        assert_eq!(totals_of(&s), totals_in_memory(Some(&base), &cleaned));
        let rev = s.meta.lock().unwrap().journal_rev;
        assert_eq!((rev, s.info().last_seq), (1, seq));
        assert!(std::fs::read_to_string(d.join("meta.json")).unwrap().contains("\"journal_rev\": 1"));
        assert_eq!(std::fs::read_to_string(d.join(DEDUPE_BACKUP)).unwrap().lines().count(), before.len());
        // a second start finds nothing to clean
        let meta = s.meta.lock().unwrap().clone();
        let second = Session::load(d.clone(), meta).unwrap();
        let rev = second.meta.lock().unwrap().journal_rev;
        assert_eq!((rev, naive(&d)), (1, cleaned.clone()));
        assert_eq!(totals_of(&second), totals_in_memory(Some(&base), &cleaned));
        // a message is edited: the journal is cut before it — the file is what the cut used to write — and the totals are
        // counted anew from what is left
        let results: Vec<u64> = cleaned.iter().filter(|e| e["kind"] == "result").filter_map(seq_of).collect();
        for keep in [results[3], results[1] - 1, results[0], 0] {
            let was = naive(&d);
            s.journal.lock().unwrap().truncate(&s.dir, keep).unwrap();
            s.recount_usage();
            assert_eq!(std::fs::read_to_string(d.join("events.jsonl")).unwrap(), text_of(&was.iter().filter(|e| e.get("seq").and_then(|s| s.as_u64()).unwrap_or(0) <= keep).cloned().collect::<Vec<_>>()));
            assert_eq!(totals_of(&s), totals_in_memory(Some(&base), &naive(&d)), "after a cut to {keep}");
        }
        assert_eq!(totals_of(&s), totals_in_memory(Some(&base), &[]));
        assert_eq!(s.emit(json!({ "kind": "history_truncated", "at": 0 }))["seq"], seq + 1);
        clean(&d);
    }

    // ---- a journal of two engines (enginemove.rs), and the engines' own records of a chat (enginerecord.rs) ----

    /// The divider of a change of engine, as the move writes it.
    fn divider(from: &str, to: &str, cost_from: f64) -> Value { json!({ "kind": "system", "subtype": crate::enginemove::SWITCHED, "data": { "message": "x", "from": { "agent": from, "model": null }, "to": { "agent": to, "model": null }, "mode": null, "back": cost_from > 0.0, "scope": "chat", "cost_from": cost_from, "stopped_tasks": 0 } }) }
    fn words_of_owner(t: &str) -> Value { json!({ "kind": "user", "content": text(t) }) }
    fn words_of_agent(t: &str, uuid: Option<&str>) -> Value { let mut v = json!({ "kind": "assistant", "content": text(t) }); if let Some(u) = uuid { v["uuid"] = json!(u); } v }
    fn call_of(id: &str) -> Value { json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": "Bash", "input": { "command": "npm test" } }], "uuid": id }) }
    fn result_to(id: &str, out: &str) -> Value { json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": out }] }) }
    /// A turn's end with the engine's own total, as Claude Code (a number that grows), Codex (`0.0`) and the engines on ACP (none) give it.
    fn ended_at(total: Value) -> Value { json!({ "kind": "result", "subtype": "success", "is_error": false, "num_turns": 1, "total_cost_usd": total, "usage": { "input_tokens": 1, "output_tokens": 1 }, "text": "ok" }) }
    fn has_had(agent: &str, id: &str) -> Option<Box<Engines>> { Some(Box::new(Engines { past: vec![Past { agent: agent.into(), id: id.into() }], ..Default::default() })) }
    /// A home of the test's own, and a session of it.
    fn at_home(s: &Session) -> PathBuf { let h = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap(); s.set_user_home(Some(h.clone())); h }
    /// Claude Code's record of a chat: a line as the CLI writes one.
    fn record_line(kind: &str, t: &str, uuid: &str, cwd: &str, id: &str) -> String {
        format!("{}\n", json!({ "type": kind, "message": { "role": kind, "content": [{ "type": "text", "text": t }] }, "uuid": uuid, "timestamp": "2026-12-26T00:00:00.000Z", "cwd": cwd, "sessionId": id }))
    }
    fn put_file(p: &std::path::Path, t: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap(); }
    fn add_to(p: &std::path::Path, t: &str) { std::fs::OpenOptions::new().append(true).open(p).unwrap().write_all(t.as_bytes()).unwrap(); }
    const P1: &str = "5f0c0f7e-0000-4000-8000-0000000000a1";
    const T1: &str = "01a0bbf2-7462-7242-b286-fd9576385034";

    /// The cleanup at the start drops second copies by what Claude Code's events carry. In the part of the journal another engine wrote those same
    /// signs are what was said — Antigravity answers one call twice, an engine on ACP numbers its calls anew every turn —, and all of it stays
    /// when the chat has come to Claude Code. Its own part is still cleaned, whichever engine the chat is on.
    #[test]
    fn what_another_engine_said_is_no_copy_when_the_chat_has_come_to_claude_code() {
        let agy = vec![words_of_owner("a"), call_of("agy-abcd1234-3"), result_to("agy-abcd1234-3", ""), result_to("agy-abcd1234-3", "refused"), words_of_agent("ready", None)];
        let pi = vec![words_of_owner("a"), call_of("call_0"), result_to("call_0", "one"), words_of_agent("ok", None), words_of_owner("b"), call_of("call_0"), result_to("call_0", "two"), words_of_agent("ok2", None)];
        for (first, piece) in [("antigravity", agy), ("pi", pi)] {
            let mut events = piece.clone();
            events.extend([divider(first, "claude", 0.0), words_of_owner("go on"), words_of_agent("going", Some("00000000-0000-4000-8000-000000000001"))]);
            let mut meta = meta_of("claude");
            meta.engine = has_had(first, "before");
            let (s, d) = session_over(meta.clone(), &numbered(events, false));
            assert_eq!((naive(&d).len(), s.meta.lock().unwrap().journal_rev), (piece.len() + 3, 0), "{first}");
            clean(&d);
            // the adapter went between the record and the divider: whose the events are is not known, and nothing is dropped
            let (_s, d) = session_over(meta, &numbered(piece.clone(), false));
            assert_eq!(naive(&d).len(), piece.len(), "{first}, no divider yet");
            clean(&d);
        }
        // a copy in Claude Code's own part goes — while the chat is with Codex, and when it has come back —, and Codex's part stays whole
        let copied = |uuid: &str| { let mut e = words_of_owner("build the project"); e["uuid"] = json!(uuid); e };
        let claudes = vec![words_of_owner("build the project"), call_of("t1"), result_to("t1", "ok"), copied("u1"), result_to("t1", "ok"), ended_at(json!(1.0))];
        for (now, more) in [("codex", vec![]), ("claude", vec![divider("codex", "claude", 0.0), words_of_owner("back"), result_to("t1", "the same call by its name alone")])] {
            let mut events = claudes.clone();
            events.extend([divider("claude", "codex", 0.0), call_of("item_1"), result_to("item_1", "one"), result_to("item_1", "one")]);
            events.extend(more.clone());
            let mut meta = meta_of(now);
            meta.engine = has_had("claude", P1);
            let (s, d) = session_over(meta, &numbered(events.clone(), false));
            assert_eq!((naive(&d).len(), s.meta.lock().unwrap().journal_rev), (events.len() - 2, 1), "{now}");
            assert!(naive(&d).iter().all(|e| e["uuid"] != "u1") && naive(&d).iter().filter(|e| result_ids(e) == ["item_1"]).count() == 2, "{now}");
            clean(&d);
        }
        // … and in a chat that has had no other engine at all: a former conversation of Claude Code's own (`edit`) makes nobody else's of its journal
        let mut meta = meta_of("claude");
        meta.engine = has_had("claude", P1);
        let (s, d) = session_over(meta, &numbered(claudes.clone(), false));
        assert_eq!((naive(&d).len(), s.meta.lock().unwrap().journal_rev), (claudes.len() - 2, 1));
        clean(&d);
    }

    /// The money of a chat of several engines: each counts its own total from its own beginning. Codex names 0.0, the engines on ACP name nothing: a
    /// total of before is neither counted again when the chat goes back to the record it is of, nor taken off the first turn of a new one. The
    /// sums are the same as the turns come, after a restart, and counted anew after an edit; and so is an engine that has begun anew by itself.
    #[test]
    fn the_money_of_two_engines_is_counted_once() {
        let anew = json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": "x" } });
        let mut cut = json!({ "kind": "history_truncated", "at": 1, "anchor": null });
        cut["cost_from"] = json!(0.0);
        for (what, events, spent, total) in [
            ("back to the record Claude Code has", vec![words_of_owner("a"), ended_at(json!(3.0)), ended_at(json!(3.2)), divider("claude", "codex", 0.0), ended_at(json!(0.0)), divider("codex", "claude", 3.2), ended_at(json!(3.3))], 3.3, 3.3),
            ("a new one after an engine that names no total", vec![words_of_owner("a"), ended_at(json!(0.05)), divider("claude", "pi", 0.0), ended_at(Value::Null), divider("pi", "claude", 0.0), ended_at(json!(0.20)), ended_at(json!(0.25))], 0.3, 0.25),
            ("a record that was gone", vec![words_of_owner("a"), ended_at(json!(0.05)), anew.clone(), ended_at(json!(0.20))], 0.25, 0.20),
            ("the first message after a return edited", vec![words_of_owner("a"), ended_at(json!(3.0)), divider("claude", "codex", 0.0), divider("codex", "claude", 3.0), cut, ended_at(json!(3.5))], 6.5, 3.5),
            ("a chat of one engine", vec![words_of_owner("a"), ended_at(json!(1.0)), ended_at(json!(1.5)), json!({ "kind": "history_truncated", "at": 3, "anchor": null }), ended_at(json!(1.75))], 1.75, 1.75),
        ] {
            let near = |s: &Session| { let (got, last) = (s.usage.lock().unwrap().cost_usd, *s.last_total_cost.lock().unwrap()); assert!((got - spent).abs() < 1e-9 && (last - total).abs() < 1e-9, "{what}: {got} (last {last})"); };
            // as they come
            let (s, d) = session_over(meta_of("claude"), &[]);
            for e in &events { if e["kind"] == "result" { s.record_result(e.clone()); } else { s.emit(e.clone()); } }
            near(&s);
            let turns: f64 = feed_of(&d, &["result"]).iter().map(|r| r["cost_usd"].as_f64().unwrap()).sum();
            assert!((turns - spent).abs() < 1e-9, "{what}: the lines of the ledger, {turns}");
            // after a restart, and counted anew
            let again = Session::load(d.clone(), s.meta.lock().unwrap().clone()).unwrap();
            near(&again);
            *again.last_total_cost.lock().unwrap() = 77.0;
            again.recount_usage();
            near(&again);
            clean(&d);
        }
    }

    /// The point an edit or a fork goes back to is an answer of the present engine: one from before the last change of engine is in no record of its.
    /// A message from before the change is refused in words, before anything is stopped or cut — the journal is what it was, to the byte.
    #[tokio::test]
    async fn nothing_goes_back_past_the_last_change_of_engine() {
        let root = crate::journal::testkit::dir();
        let mut meta = meta_of("claude");
        meta.engine = has_had("codex", T1);
        let events = numbered(vec![words_of_owner("a"), words_of_agent("one", Some("a1")), divider("claude", "codex", 0.0), words_of_owner("b"), words_of_agent("two", Some("msg_codex_1")), divider("codex", "claude", 0.0), words_of_owner("c"), words_of_agent("three", Some("a3")), words_of_owner("d")], false);
        let d = on_disk(&root, &meta, &events);
        let (m, s) = reopen(&root, &meta.id);
        let whole = s.journal.lock().unwrap().all();
        for (at, want) in [(5, None), (6, None), (7, None), (8, Some("a3")), (9, Some("a3"))] {
            assert_eq!((s.anchor_uuid(at).unwrap().as_deref(), anchor_in(&whole, at).unwrap().as_deref()), (want, want), "not later than {at}");
        }
        assert_eq!(s.engine_before().unwrap().as_deref(), Some("codex"));
        let was = std::fs::read(d.join("events.jsonl")).unwrap();
        for seq in [1, 4] {
            assert_eq!(s.edit(seq, text("otherwise")).await.unwrap_err().to_string(), "this message is from before the change to Claude Code: an edit would change the history of the former engine — nothing was changed");
            assert_eq!(m.fork(&meta.id, Some(seq), None).await.err().map(|e| e.to_string()).as_deref(), Some("this message is from before the change to Claude Code: a fork would take the history of the former engine — nothing was changed"));
        }
        assert_eq!((std::fs::read(d.join("events.jsonl")).unwrap(), m.list().len()), (was, 1));
        assert!(s.before_change(7, EDIT_BEFORE).is_none() && s.before_change(9, EDIT_BEFORE).is_none());
        // a chat of one engine is asked nothing of the kind
        let (one, d1) = session_over(meta_of("claude"), &numbered(vec![words_of_owner("a"), words_of_agent("one", Some("a1"))], false));
        assert!(one.before_change(1, EDIT_BEFORE).is_none() && one.engine_before().unwrap().is_none());
        clean(&d1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The first message after a change of engine edited: the present engine has answered nothing before it, so its conversation begins anew — and is
    /// told what was said (`owed`); the one it had is kept among the chat's (`past`), what the chat had cost before the change stays. In a chat
    /// of one engine the edit of the first message owes nothing; the conversation left, when it is not the one under the chat's own id, is the chat's too.
    #[tokio::test]
    async fn the_first_message_after_a_change_edited_begins_a_conversation_that_is_told_the_rest() {
        for changed in [true, false] {
            let base = Usage { input: 5, cost_usd: 1.0, ..Default::default() };
            let mut meta = meta_of("claude");
            meta.provider_session_id = Some(P1.into()); meta.usage_base = Some(base.clone()); meta.synced_lines = Some(7);
            meta.transcript = Some("/x/old.jsonl".into());
            if changed { meta.engine = has_had("codex", T1); }
            let mut events = vec![words_of_owner("a"), words_of_agent("one", Some("msg_1")), ended_at(json!(0.0))];
            if changed { events.push(divider("codex", "claude", 0.0)); } else { events.clear(); }
            events.extend([words_of_owner("b"), words_of_agent("two", Some("a2")), ended_at(json!(0.5))]);
            let at = events.len() as u64 - 2;
            let (s, d) = session_over(meta, &numbered(events, false));
            s.set_stand_in(Some(("cat >/dev/null", 0)));
            s.edit(at, text("otherwise")).await.unwrap();
            let m = s.meta.lock().unwrap().clone();
            assert!(m.provider_session_id.as_deref().is_some_and(|p| p != P1 && uuid::Uuid::parse_str(p).is_ok()));
            assert_eq!((m.transcript, m.synced_lines, m.usage_base.is_some()), (None, Some(0), changed));
            let cut = feed_of(&d, &["history_truncated"]).pop().unwrap();
            assert_eq!((cut["at"].as_u64(), cut["anchor"].clone(), cut.get("cost_from").cloned()), (Some(at - 1), Value::Null, changed.then(|| json!(0.0))));
            assert_eq!(m.engine.map(|e| *e), Some(if changed { Engines { past: vec![Past { agent: "codex".into(), id: T1.into() }, Past { agent: "claude".into(), id: P1.into() }], owed: Some(Owed { why: "engine".into(), from: Some("codex".into()), since: None }), ..Default::default() } } else { Engines { past: vec![Past { agent: "claude".into(), id: P1.into() }], ..Default::default() } }));
            let _ = s.stop(); s.kill_now(); s.wait_exit(std::time::Duration::from_secs(5)).await;
            clean(&d);
        }
    }

    /// A conversation picked up by an old parser is built anew from its engine's record — not once the chat has changed its engine: the present
    /// one's record begins with the change, and holds of what was before it a retelling at most. Nor is its usage taken for the chat's.
    #[test]
    fn a_chat_that_has_changed_its_engine_is_not_built_anew_from_the_present_ones_record() {
        let words = |d: &PathBuf| naive(d).iter().map(event_text).filter(|t| !t.is_empty()).collect::<Vec<_>>();
        for changed in [true, false] {
            let dir = crate::journal::testkit::dir();
            let r = dir.join(format!("rollout-2026-12-26T00-00-00-{T1}.jsonl"));
            std::fs::write(&r, format!("{}\n", json!({ "timestamp": "2026-12-26T00:00:00.000Z", "type": "response_item", "payload": { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "RETOLD and the message" }] } }))).unwrap();
            let mut meta = meta_of("codex");
            (meta.imported, meta.import_v, meta.provider_session_id) = (true, None, Some(T1.into()));
            (meta.transcript, meta.synced_lines, meta.own_run) = (Some(r.to_string_lossy().into_owned()), Some(1), Some(false));
            let mut events = vec![words_of_owner("a year of talk"), words_of_agent("answers", None)];
            if changed { events.push(divider("claude", "codex", 0.0)); }
            events.push(words_of_owner("go on"));
            let (s, d) = session_over(meta, &numbered(events, false));
            let n = s.sync_transcript();
            if changed { assert_eq!((n, words(&d), s.meta.lock().unwrap().usage_base.is_none()), (0, vec!["a year of talk".to_string(), "answers".into(), "go on".into()], true)); }
            else { assert_eq!((n, words(&d)), (1, vec!["RETOLD and the message".to_string()]), "a chat of one engine is, as ever"); }
            clean(&d);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Nor one whose record was gone and whose conversation the engine has begun anew: the new record begins there, with the retelling for its first
    /// message, and a first turn that did not come to its end leaves the chat without a turn of ours. The feed is all there is of the talk before —
    /// it stays, and the usage of the new record is not taken for the chat's.
    #[test]
    fn a_picked_up_chat_begun_anew_is_not_built_anew_from_what_it_was_told() {
        for version in [None, Some(crate::import::VERSION)] {
            let dir = crate::journal::testkit::dir();
            let r = dir.join(format!("{P1}.jsonl"));
            put_file(&r, &(record_line("user", "[This is what was said in this chat before …]", "u9", "/w", P1) + "{\"type\":\"cost-state\",\"totalCostUSD\":7.5}\n"));
            let mut meta = meta_of("claude");
            (meta.imported, meta.import_v, meta.provider_session_id, meta.own_run) = (true, version, Some(P1.into()), Some(false));
            (meta.transcript, meta.synced_lines) = (Some(r.to_string_lossy().into_owned()), Some(2));
            let anew = json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": "x" } });
            let (s, d) = session_over(meta, &numbered(vec![words_of_owner("one"), words_of_agent("yes", None), anew, words_of_owner("four"), json!({ "kind": "exit", "code": 0 })], false));
            assert_eq!((s.sync_transcript(), heard(&d), s.meta.lock().unwrap().usage_base.is_none()), (0, vec!["one".to_string(), "four".into()], true), "{version:?}");
            clean(&d);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Codex may keep a thread in several files, and what the second says its own id is — the thread's or its own — is not known. However they lie: a
    /// thread is one chat, and no look at the disk makes a chat that the look before has made.
    #[test]
    fn the_files_of_one_thread_are_one_chat_at_every_look() {
        const X: &str = "01a0bbf2-7462-7242-b286-fd9576385099";
        for (first, inside, want) in [(true, T1, 1), (true, X, 2), (false, X, 1), (false, T1, 1)] {
            let root = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
            let talk = |id: &str| format!("{}\n{}", json!({ "type": "session_meta", "payload": { "id": id, "cwd": "/w", "source": "cli" } }), of_thread(1, "user", "the talk"));
            if first { put_file(&root.join(format!(".codex/sessions/2026/12/26/rollout-2026-12-26T00-00-00-{T1}.jsonl")), &talk(T1)); }
            put_file(&root.join(format!(".codex/sessions/2026/12/26/rollout-2026-12-26T01-00-00-{T1}_{X}.jsonl")), &talk(inside));
            let m = Manager::open(root.join("sessions")).unwrap();
            m.set_user_home(&root);
            let chats: Vec<usize> = (0..3).map(|_| { *m.last_sync.lock().unwrap() = None; m.sync_disk(); m.all().len() }).collect();
            assert_eq!(chats, [want; 3], "the first file: {first}, the second is of {inside}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// The conversations the chat's engines had before the present one lie on the disk under names of their own: the look at the disk makes no chat of
    /// them — those left, those to go back to —, and they go with the chat when it is deleted, from the directory of every sign-in. One another
    /// chat goes on under is that chat's, and stays.
    #[test]
    fn the_records_of_the_engines_before_are_the_chats_and_go_with_it() {
        const OTHER: &str = "5f0c0f7e-0000-4000-8000-0000000000b2";
        let root = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
        let (gate, acc) = (root.join(".claude/projects/-w"), root.join(".cloudos/accounts/claude-1a2b/projects/-w"));
        let rollout = |tid: &str| root.join(format!(".codex/sessions/2026/12/26/rollout-2026-12-26T00-00-00-{tid}.jsonl"));
        let codex_talk = |tid: &str| format!("{}\n{}\n", json!({ "timestamp": "2026-12-26T00:00:00.000Z", "type": "session_meta", "payload": { "id": tid, "cwd": "/w", "source": "cli" } }), json!({ "timestamp": "2026-12-26T00:00:01.000Z", "type": "response_item", "payload": { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "the talk" }] } }));
        let lay = || {
            for (dir, id) in [(&gate, P1), (&acc, P1), (&gate, OTHER)] { put_file(&dir.join(format!("{id}.jsonl")), &record_line("user", "the talk", "u", "/w", id)); }
            put_file(&acc.join(P1).join("tool-results/x.txt"), "out");
            put_file(&rollout(T1), &codex_talk(T1));
            // (a second file of the same thread: no conversation of its own)
            put_file(&root.join(format!(".codex/sessions/2026/12/26/rollout-2026-12-26T01-00-00-{T1}_01a0bbf2-7462-7242-b286-fd9576385099.jsonl")), &codex_talk(T1));
        };
        let open = || { let m = Manager::open(root.join("sessions")).unwrap(); m.set_user_home(&root); m };
        // on pi now: it left Codex, which it may go back to, and Claude Code before it. Another chat goes on under a conversation it had once
        let mut meta = meta_of("pi");
        meta.engine = Some(Box::new(Engines { left: Some(crate::enginemove::Side { agent: "codex".into(), provider_session_id: Some(T1.into()), ..Default::default() }), past: vec![Past { agent: "claude".into(), id: P1.into() }, Past { agent: "claude".into(), id: OTHER.into() }], ..Default::default() }));
        let mut other = meta_of("claude");
        other.provider_session_id = Some(OTHER.into());
        for m in [&meta, &other] { on_disk(&root, m, &numbered(vec![words_of_owner("the talk")], false)); }
        lay();
        let m = open();
        assert_eq!((m.sync_disk(), m.all().len()), (0, 2), "none of them is a new chat");
        m.remove(&meta.id).unwrap();
        let left: Vec<bool> = [gate.join(format!("{P1}.jsonl")), acc.join(format!("{P1}.jsonl")), acc.join(P1), rollout(T1), gate.join(format!("{OTHER}.jsonl"))].iter().map(|p| p.exists()).collect();
        assert_eq!(left, [false, false, false, false, true]);
        assert!(crate::import::scan_codex(&root.join(".codex"), &Default::default()).is_empty());
        let m = open();
        assert_eq!((m.sync_disk(), m.all().len()), (0, 1), "nothing comes back");
        // a chat of an account, deleted: the copy in the workspace's own directory does not come back as a chat — nor the talk its first message was in
        // before the owner edited it, which lies under the chat's own id
        lay();
        let mut meta = meta_of("claude");
        (meta.id, meta.provider_session_id) = ("7f0c0f7e-0000-4000-8000-0000000000b2".into(), Some(P1.into()));
        meta.env = HashMap::from([("CLAUDE_CONFIG_DIR".to_string(), root.join(".cloudos/accounts/claude-1a2b").to_string_lossy().into_owned())]);
        put_file(&gate.join(format!("{}.jsonl", meta.id)), &record_line("user", "the talk", "u", "/w", &meta.id));
        on_disk(&root, &meta, &numbered(vec![words_of_owner("the talk")], false));
        let _ = std::fs::remove_dir_all(root.join(".codex"));
        let m = open();
        m.remove(&meta.id).unwrap();
        assert_eq!((m.sync_disk(), m.all().len(), gate.join(format!("{P1}.jsonl")).exists()), (0, 1, false));
        // two chats on one record: it goes with the last of them
        let mut twin = other.clone();
        twin.id = uuid::Uuid::new_v4().to_string();
        on_disk(&root, &twin, &numbered(vec![words_of_owner("the talk")], false));
        let m = open();
        m.remove(&twin.id).unwrap();
        assert!(gate.join(format!("{OTHER}.jsonl")).exists());
        m.remove(&other.id).unwrap();
        assert!(!gate.join(format!("{OTHER}.jsonl")).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An export says where the engine changed; a chat of one engine is exported as before (the test above compares it to the byte).
    #[test]
    fn an_export_says_where_the_engine_changed() {
        let mut div = divider("claude", "codex", 0.0);
        div["ts"] = json!(1_798_293_720_000u64);
        let mut back = divider("codex", "dsh", 0.0);
        back["ts"] = Value::Null;
        let (s, d) = session_over(meta_of("codex"), &numbered(vec![words_of_owner("a"), words_of_agent("one", None), div, words_of_owner("b"), back], false));
        let md = String::from_utf8(pieces(|sink| s.export_md_to(sink)).concat()).unwrap();
        let at = fmt_ts(1_798_293_720_000);
        assert_eq!(at, "2026-12-26 14:02");
        let line = md.find("--- Claude Code → Codex, 26.12 14:02 ---\n\n").unwrap();
        assert!(md.find("one\n\n").unwrap() < line && line < md.rfind("\n\nb\n\n").unwrap() && md.trim_end().ends_with("--- Codex → DeepSeek Harness ---"), "{md}");
        clean(&d);
    }

    /// What the app is told an engine can do is that engine's word: Claude Code's account and output style are not Codex's, an agent on ACP does not get
    /// the modes and models the one before it kept. A file of before does not say whose it is: it is the chat's only engine's.
    #[test]
    fn what_the_engine_before_said_of_itself_is_not_the_present_ones() {
        let said = json!({ "kind": "initialized", "response": { "account": { "email": "owner@example.com" }, "output_style": "default", "fast_mode_state": "off", "commands": [{ "name": "compact" }], "models": [{ "value": "opus", "displayName": "Opus" }] } });
        for (agent, events, knows) in [("claude", vec![said.clone(), words_of_owner("a")], true), ("codex", vec![said.clone(), divider("claude", "codex", 0.0)], false), ("codex", vec![said.clone()], false), ("claude", vec![said.clone(), divider("claude", "pi", 0.0), divider("pi", "claude", 0.0)], false)] {
            let (s, d) = session_over(meta_of(agent), &numbered(events.clone(), false));
            let caps = s.caps();
            assert_eq!((caps["account"].is_null(), caps["output_style"].is_null(), caps["fast_mode"].is_null()), (!knows, !knows, !knows), "{agent} {}", events.len());
            // … as the events come, too
            let (s, d2) = session_over(meta_of(agent), &[]);
            for e in events { s.emit(e); }
            assert_eq!(s.initialized().is_null(), !knows && s.journal.lock().unwrap().summary().divider.is_some());
            clean(&d); clean(&d2);
        }
        let kept = |agent: Option<&str>| { let mut v = json!({ "modes": { "currentModeId": "high", "availableModes": [{ "id": "off", "name": "Off" }, { "id": "high", "name": "High" }] }, "models": null, "commands": [{ "name": "x" }], "config_options": null, "model": "agentverse-gate/kimi-k3" }); if let Some(a) = agent { v["agent"] = json!(a); } v };
        for (agent, file, moved, knows) in [("pi", kept(Some("pi")), false, true), ("pi", kept(None), false, true), ("omp", kept(Some("pi")), true, false), ("omp", kept(None), true, false), ("omp", kept(Some("omp")), true, true)] {
            let mut meta = meta_of(agent);
            if moved { meta.engine = has_had("pi", "ps-1"); }
            let (s, d) = session_over(meta, &[]);
            std::fs::write(d.join("acp.json"), file.to_string()).unwrap();
            let caps = s.caps();
            assert_eq!((caps["current_mode"].as_str(), caps["commands"].as_array().map(|c| c.len())), if knows { (Some("high"), Some(1)) } else { (None, Some(0)) }, "{agent}: {file}");
            clean(&d);
        }
    }

    /// pi's modes are the levels of its thinking: its word of one is where it stands, for the menu, and no permission mode of the chat — the next
    /// engine's is chosen by that. Oh My Pi's are modes, and stay the chat's.
    #[tokio::test]
    async fn a_level_of_pis_thinking_is_no_permission_mode() {
        for (agent, was, now) in [("pi", None, None), ("pi", Some("default"), Some("default")), ("omp", Some("default"), Some("plan"))] {
            let mut meta = meta_of(agent);
            meta.permission_mode = was.map(str::to_string);
            let (s, d) = session_over(meta, &[]);
            s.acp_on_message(json!({ "method": "session/update", "params": { "sessionId": "ps-1", "update": { "sessionUpdate": "current_mode_update", "currentModeId": "plan" } } })).await;
            let mode = s.meta.lock().unwrap().permission_mode.clone();
            assert_eq!((mode.as_deref(), s.caps()["current_mode"].as_str(), feed_of(&d, &["permission_mode"]).len()), (now, Some("plan"), 1), "{agent}");
            let kept: Value = serde_json::from_slice(&std::fs::read(d.join("acp.json")).unwrap()).unwrap();
            assert_eq!((kept["agent"].as_str(), kept["modes"]["currentModeId"].as_str()), (Some(agent), Some("plan")), "whose the file is, it says");
            clean(&d);
        }
    }

    /// The gate's directory and an account's of a home, and Claude Code's record of the chat `P1` in each, the way the CLI names it.
    struct Signs { home: PathBuf, cwd: String, acc: HashMap<String, String>, gate: PathBuf, one: PathBuf }
    /// A chat of Claude Code that has run on the gate: a turn is in its journal and in its record, all of it known.
    fn chat_of_two_signs(turns: u64) -> (Arc<Session>, PathBuf, Signs) {
        let home = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
        let (cwd, dir) = (home.join("orbit").to_string_lossy().into_owned(), home.join(".cloudos/accounts/claude-1a2b"));
        for d in [home.join("orbit"), dir.clone()] { std::fs::create_dir_all(d).unwrap(); }
        let at = |c: PathBuf| claude_transcript(&c.to_string_lossy(), &cwd, P1);
        let signs = Signs { gate: at(home.join(".claude")), one: at(dir.clone()), acc: HashMap::from([("CLAUDE_CONFIG_DIR".to_string(), dir.to_string_lossy().into_owned())]), home, cwd };
        put_file(&signs.gate, &(record_line("user", "one", "u1", &signs.cwd, P1) + &record_line("assistant", "ready", "a1", &signs.cwd, P1)));
        let mut meta = meta_of("claude");
        (meta.cwd, meta.provider_session_id, meta.synced_lines, meta.own_run) = (signs.cwd.clone(), Some(P1.into()), Some(2), Some(false));
        let mut events = vec![json!({ "kind": "spawn" }), words_of_owner("one"), words_of_agent("ready", Some("a1"))];
        for _ in 0..turns { events.push(ended_at(json!(0.1))); }
        events.push(json!({ "kind": "exit", "code": 0 }));
        let (s, d) = session_over(meta, &numbered(events, false));
        s.set_user_home(Some(signs.home.clone()));
        (s, d, signs)
    }
    /// The owner's words in the feed, in order.
    fn heard(d: &PathBuf) -> Vec<String> { feed_of(d, &["user"]).iter().map(event_text).collect() }
    fn ino(p: &std::path::Path) -> u64 { use std::os::unix::fs::MetadataExt; std::fs::metadata(p).map(|m| m.ino()).unwrap_or(0) }

    /// The account of a chat changes: before its next start the record is where that process looks. What was said in the terminal under the sign-in
    /// of before is in the feed — read where it is, before anything is brought, and once —, and so is what is said under the next one; the
    /// place a record of ours names (a chat brought in from the disk, a fork) goes with it. Nothing is asked of a chat that has had one.
    #[tokio::test]
    async fn the_record_and_what_the_terminal_wrote_follow_the_account() {
        for pinned in [false, true] {
            let (s, d, h) = chat_of_two_signs(1);
            if pinned { s.meta.lock().unwrap().transcript = Some(h.gate.to_string_lossy().into_owned()); }
            let before = s.meta.lock().unwrap().clone();
            let b = s.bring_record().await.unwrap();
            assert_eq!((b.place.as_deref(), b.several, s.begins_anew(&b), s.may_switch(Some(&b))), (Some(h.gate.as_path()), false, false, false));
            assert_eq!(serde_json::to_value(&*s.meta.lock().unwrap()).unwrap(), serde_json::to_value(&before).unwrap(), "a chat of one sign-in is as it was");
            assert!(!h.one.exists());
            // the terminal on the gate, then the owner's hand on the account; no start in between
            add_to(&h.gate, &(record_line("user", "from the terminal", "u2", &h.cwd, P1) + &record_line("assistant", "done", "a2", &h.cwd, P1)));
            s.reassign(Some("claude-1a2b".into()), h.acc.clone(), Vec::new());
            assert_eq!((s.sync_transcript(), heard(&d)), (2, vec!["one".to_string(), "from the terminal".into()]), "read where it is");
            let b = s.bring_record().await.unwrap();
            assert_eq!((b.place.as_deref(), b.several, s.begins_anew(&b), s.may_switch(Some(&b))), (Some(h.one.as_path()), true, false, true));
            assert_eq!((s.sync_transcript(), ino(&h.one)), (0, ino(&h.gate)), "nothing of it is news any more");
            assert_eq!((s.transcript_path(), s.meta.lock().unwrap().transcript.clone()), (Some(h.one.clone()), pinned.then(|| h.one.to_string_lossy().into_owned())));
            // under the account, then back
            add_to(&h.one, &(record_line("user", "under the sign-in", "u3", &h.cwd, P1) + &record_line("assistant", "yes", "a3", &h.cwd, P1)));
            s.reassign(None, HashMap::new(), Vec::new());
            let b = s.bring_record().await.unwrap();
            assert_eq!((b.place.as_deref(), s.may_switch(Some(&b)), s.sync_transcript()), (Some(h.gate.as_path()), true, 2), "it has run under another");
            assert_eq!((heard(&d), s.sync_transcript()), (vec!["one".to_string(), "from the terminal".into(), "under the sign-in".into()], 0));
            // (a copy, where no link can be: its place is the one that is read from then on)
            std::fs::remove_file(&h.one).unwrap();
            std::fs::copy(&h.gate, &h.one).unwrap();
            s.reassign(Some("claude-1a2b".into()), h.acc.clone(), Vec::new());
            s.bring_record().await.unwrap();
            add_to(&h.one, &record_line("user", "on the copy", "u4", &h.cwd, P1));
            assert_eq!((s.sync_transcript(), s.sync_transcript(), heard(&d).len()), (1, 0, 4));
            clean(&d);
            let _ = std::fs::remove_dir_all(&h.home);
        }
    }

    /// agentd went away with a process of the chat running, and the account was changed before the next start: what that process wrote is told from the
    /// news in the record of the sign-in it ran under — its own lines are no messages of the owner's, what it had not told yet is taken.
    #[test]
    fn a_run_cut_with_the_adapter_is_reconciled_under_the_sign_in_it_ran_under() {
        let (s, d, h) = chat_of_two_signs(1);
        s.meta.lock().unwrap().own_run = Some(true);
        s.meta.lock().unwrap().synced_lines = Some(0);
        add_to(&h.gate, &(record_line("user", "This session is being continued from a previous conversation", "s1", &h.cwd, P1) + &record_line("assistant", "written to the end", "a2", &h.cwd, P1)));
        s.reassign(Some("claude-1a2b".into()), h.acc.clone(), Vec::new());
        assert_eq!((s.sync_transcript(), heard(&d), feed_of(&d, &["assistant"]).last().map(event_text)), (1, vec!["one".to_string()], Some("written to the end".to_string())));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
    }

    /// The working directory is a link: the CLI names the folder by where it leads, and the adapter of before never found the record there — its mark is
    /// 0 whatever was said. Found now, what our own process wrote does not come into the feed again; what the terminal wrote after it does.
    #[test]
    fn a_record_the_adapter_of_before_did_not_find_is_not_read_as_news() {
        let (s, d, h) = chat_of_two_signs(1);
        let link = h.home.join("link");
        std::os::unix::fs::symlink(&h.cwd, &link).unwrap();
        { let mut m = s.meta.lock().unwrap(); m.cwd = link.to_string_lossy().into_owned(); m.synced_lines = Some(0); }
        std::fs::write(&h.gate, record_line("user", "one", "u1", &h.cwd, P1) + &record_line("user", "This session is being continued from a previous conversation", "s1", &h.cwd, P1) + &record_line("assistant", "ready", "a1", &h.cwd, P1)
            + &record_line("user", "from the terminal", "u2", &h.cwd, P1)).unwrap();
        assert_eq!(s.transcript_path(), Some(h.gate.clone()));
        assert_eq!((s.sync_transcript(), heard(&d)), (1, vec!["one".to_string(), "from the terminal".into()]));
        assert_eq!((s.sync_transcript(), s.meta.lock().unwrap().synced_lines), (0, Some(4)));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
    }

    /// … nor what the CLI wrote there for itself at the end of a run of ours — the summary of a compaction, the word that the owner interrupted a turn —:
    /// it looks like the owner's message, and the stream had told of it in its own way. What the owner typed in the terminal after that run comes in.
    #[test]
    fn what_the_cli_wrote_for_itself_is_no_message_of_the_owner() {
        let stamped = |at: &str, t: &str, id: &str| record_line("user", t, id, "/w", P1).replace("2026-12-26T00:00:00.000Z", at);
        for (own_words, end) in [("This session is being continued from a previous conversation that ran out of context.", json!({ "kind": "system", "subtype": "compact_boundary", "data": {} })), ("[Request interrupted by user]", json!({ "kind": "result", "subtype": "error_during_execution", "is_error": true, "num_turns": 2, "stopped": true }))] {
            let (_, d0, h) = chat_of_two_signs(1);
            clean(&d0);
            std::fs::write(&h.gate, stamped("2026-12-26T00:00:10.000Z", "one", "u1") + &record_line("assistant", "ready", "a1", "/w", P1).replace("T00:00:00", "T00:00:20") + &stamped("2026-12-26T00:01:00.000Z", own_words, "s1") + &stamped("2026-12-26T01:00:00.000Z", "from the terminal", "u2")).unwrap();
            let mut meta = meta_of("claude");
            (meta.cwd, meta.provider_session_id, meta.synced_lines, meta.own_run) = (h.cwd.clone(), Some(P1.into()), Some(0), Some(false));
            let (s, d) = session_over(meta, &numbered(vec![in_feed(0, json!({ "kind": "spawn" })), in_feed(10, words_of_owner("one")), in_feed(20, words_of_agent("ready", Some("a1"))), in_feed(61, end), in_feed(90, json!({ "kind": "exit", "code": 0 }))], false));
            s.set_user_home(Some(h.home.clone()));
            assert_eq!((s.sync_transcript(), heard(&d)), (1, vec!["one".to_string(), "from the terminal".into()]), "{own_words}");
            clean(&d);
            let _ = std::fs::remove_dir_all(&h.home);
        }
    }

    /// A pass over all the chats looks into the folders of the sign-ins once, not for each chat whose record is gone — most of an old workspace's —:
    /// one at its usual place is read there and nothing is asked, and of the others those alone are looked for that an engine has a record of.
    #[test]
    fn a_pass_over_the_chats_looks_for_no_record_that_is_gone() {
        let (s, d, h) = chat_of_two_signs(1);
        let asked = std::cell::Cell::new(0);
        let pass = |kept: bool| s.sync_among(&|id| { assert_eq!(id, P1); asked.set(asked.get() + 1); kept });
        add_to(&h.gate, &record_line("user", "from the terminal", "u2", &h.cwd, P1));
        assert_eq!((pass(false), asked.get()), (1, 0), "at its usual place");
        // the account has changed and the chat has not started since: what is said in a terminal still goes to the sign-in of before
        s.reassign(Some("claude-1a2b".into()), h.acc.clone(), Vec::new());
        add_to(&h.gate, &record_line("user", "and more", "u3", &h.cwd, P1));
        assert_eq!((pass(false), asked.get()), (0, 1), "none of this id anywhere");
        assert_eq!((pass(true), asked.get(), heard(&d).len()), (1, 2, 3));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
        // … by the look the pass makes itself: a record under an account the chat is not on any more, a thread of Codex whose file is not the one the
        // chat's own record names
        let root = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
        let mut claude = meta_of("claude");
        (claude.provider_session_id, claude.synced_lines, claude.own_run) = (Some(P1.into()), Some(1), Some(false));
        put_file(&root.join(format!(".cloudos/accounts/claude-1a2b/projects/-w/{P1}.jsonl")), &(record_line("user", "one", "u1", "/w", P1) + &record_line("user", "under the sign-in", "u2", "/w", P1)));
        let mut codex = meta_of("codex");
        (codex.id, codex.provider_session_id, codex.synced_lines, codex.own_run) = (uuid::Uuid::new_v4().to_string(), Some(T1.into()), Some(1), Some(false));
        codex.transcript = Some(root.join(format!("old/rollout-2026-12-26T00-00-00-{T1}.jsonl")).to_string_lossy().into_owned());
        let said = json!({ "timestamp": "2026-12-26T00:00:01.000Z", "type": "response_item", "payload": { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "in the terminal of Codex" }] } });
        put_file(&root.join(format!(".codex/sessions/2026/12/26/rollout-2026-12-26T00-00-00-{T1}.jsonl")), &format!("{}\n{said}\n", json!({ "type": "session_meta", "payload": { "id": T1, "cwd": "/w" } })));
        let (a, b) = (on_disk(&root, &claude, &numbered(vec![words_of_owner("one")], false)), on_disk(&root, &codex, &numbered(vec![words_of_owner("one")], false)));
        let m = Manager::open(root.join("sessions")).unwrap();
        m.set_user_home(&root);
        assert_eq!((m.sync_disk(), heard(&a), heard(&b)), (0, vec!["one".to_string(), "under the sign-in".into()], vec!["one".to_string(), "in the terminal of Codex".into()]));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Claude Code is told to resume only what is there. A record that was there and is gone, a chat whose process went before the first answer, one
    /// that owes a retelling already: a conversation begins anew, under the same id. Where the adapter has never known the place — a chat with
    /// turns and no line of a record read: the owner's shell sends the CLI elsewhere —, or somebody asks for a conversation of the CLI's by
    /// its id, the CLI is let look by itself.
    #[tokio::test]
    async fn a_conversation_is_begun_anew_only_when_its_record_is_known_to_be_gone() {
        let anew = |s: &Session| s.begins_anew(&Brought::default());
        let (s, d, h) = chat_of_two_signs(1);
        assert!(!s.begins_anew(&s.bring_record().await.unwrap()));
        std::fs::remove_file(&h.gate).unwrap();
        assert!(s.begins_anew(&s.bring_record().await.unwrap()), "its lines were read once");
        s.meta.lock().unwrap().synced_lines = Some(0);
        assert!(!anew(&s), "never seen: the CLI looks");
        s.meta.lock().unwrap().synced_lines = None;
        assert!(!anew(&s), "a record of before the mark");
        s.owe("lost", None, None);
        assert!(anew(&s));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
        // the process went before the first answer
        let (s, d, h) = chat_of_two_signs(0);
        s.meta.lock().unwrap().synced_lines = Some(0);
        assert!(anew(&s));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
        // a chat made to go on with a conversation of the CLI's, at its first start; one the CLI has never named a conversation of: it has none under
        // the chat's own id either — unless it has said so
        let (s, d) = session_over(meta_of("claude"), &[]);
        s.meta.lock().unwrap().provider_session_id = Some(P1.into());
        assert!(!anew(&s));
        s.meta.lock().unwrap().provider_session_id = None;
        assert!(anew(&s));
        *s.id_taken.lock().unwrap() = Some(s.id());
        assert!(!anew(&s));
        clean(&d);
        // another engine looks for itself: Codex says it has no such thread, those on ACP load their own session
        let (s, d) = session_over(meta_of("codex"), &numbered(vec![json!({ "kind": "spawn" })], false));
        assert!(!anew(&s) && s.bring_record().await.is_none());
        s.meta.lock().unwrap().agent = "pi".into();
        assert!(s.bring_record().await.is_none());
        clean(&d);
    }

    /// The terminal on a chat of Claude Code goes on with the chat's own conversation — under the id the CLI knows, not the chat's — and brings its
    /// record first. One that is nowhere it begins under that same id: what is said there is read from its first line on, the feed says once
    /// that the CLI has nothing of before, and the retelling is owed. A chat nobody has spoken in has nothing to be told.
    #[tokio::test]
    async fn the_terminal_goes_on_with_the_chats_own_conversation() {
        let words = |c: (Vec<String>, HashMap<String, String>)| c.0.last().unwrap().clone();
        let (s, d, h) = chat_of_two_signs(1);
        s.reassign(Some("claude-1a2b".into()), h.acc.clone(), Vec::new());
        assert!(words(s.tui_command(false).await.unwrap()).contains(&format!("claude --settings '{{\"skipWebFetchPreflight\":true}}' --resume {P1}")) || words(s.tui_command(false).await.unwrap()).contains(&format!("claude --resume {P1}")));
        assert_eq!((ino(&h.one), begun_anew(&d).len(), s.meta.lock().unwrap().engine.is_none()), (ino(&h.gate), 0, true));
        for f in [&h.one, &h.gate] { std::fs::remove_file(f).unwrap(); }
        for _ in 0..2 {
            let line = words(s.tui_command(false).await.unwrap());
            assert!(line.contains(&format!("--session-id {P1}")) && !line.contains("--resume") && !line.contains(&s.id()), "{line}");
        }
        assert_eq!(begun_anew(&d), ["Claude Code did not find the former conversation and begins a new one. With the next message it will get a recap of this chat. The chat itself is intact."]);
        assert_eq!(s.meta.lock().unwrap().engine.clone().map(|e| *e), Some(Engines { owed: Some(Owed { why: "lost".into(), from: None, since: None }), ..Default::default() }));
        // (so it does where the adapter has never known of a record: nobody would hear the CLI say that there is none, and the terminal would close.
        // Not when the CLI has said that the id is taken)
        for mark in [Some(0), None] {
            { let mut m = s.meta.lock().unwrap(); (m.engine, m.synced_lines) = (None, mark); }
            assert!(!s.begins_anew(&Brought::default()) && words(s.tui_command(false).await.unwrap()).contains(&format!("--session-id {P1}")), "{mark:?}");
            assert_eq!((begun_anew(&d).len(), s.meta.lock().unwrap().engine.take().and_then(|e| e.owed).map(|o| o.why)), (2, Some("lost".to_string())), "said, and owed");
            { let mut j = s.journal.lock().unwrap(); let seq = j.seq; j.truncate(&d, seq - 1).unwrap(); }
        }
        *s.id_taken.lock().unwrap() = Some(P1.into());
        assert!(words(s.tui_command(false).await.unwrap()).contains(&format!("--resume {P1}")));
        *s.id_taken.lock().unwrap() = None;
        s.meta.lock().unwrap().synced_lines = Some(0);
        s.owe("lost", None, None);
        // … and what is said there comes into the feed from the first line on, though the record of before was longer
        put_file(&h.one, &record_line("user", "in the terminal", "u9", &h.cwd, P1));
        assert_eq!((s.sync_transcript(), heard(&d)), (1, vec!["one".to_string(), "in the terminal".into()]));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
        let (s, d) = session_over(meta_of("claude"), &[json!({ "seq": 1, "ts": 1, "kind": "spawn" })]);
        let home = at_home(&s);
        s.meta.lock().unwrap().cwd = home.to_string_lossy().into_owned();
        assert!(words(s.tui_command(false).await.unwrap()).contains(&format!("--session-id {}", s.id())));
        assert!(begun_anew(&d).is_empty() && s.meta.lock().unwrap().engine.is_none());
        clean(&d);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// What is owed is said once: not in a chat that owes a retelling already — it came to this engine a moment ago, and its process went before the
    /// first message —; one that owed the last part alone (a return) owes the whole when the record is gone. A bot's worker is told by its bot, and
    /// retold nothing; its next start begins anew all the same. The CLI's own "No conversation found" at a start is such a word too.
    #[tokio::test]
    async fn that_the_engine_has_nothing_of_the_chat_is_said_once_and_owed() {
        let owed = |s: &Session| s.meta.lock().unwrap().engine.as_ref().and_then(|e| e.owed.clone());
        let (s, d, h) = chat_of_two_signs(1);
        s.owe("engine", Some("codex"), None);
        s.begun_anew();
        assert_eq!((begun_anew(&d).len(), owed(&s).map(|o| o.why)), (0, Some("engine".to_string())));
        s.owe("back", Some("codex"), Some(3));
        s.begun_anew();
        s.begun_anew();
        assert_eq!((begun_anew(&d).len(), owed(&s)), (1, Some(Owed { why: "lost".into(), from: None, since: None })));
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
        // the CLI was let look, and has none: the turn of a start that did not come off
        let gone = json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "num_turns": 0, "total_cost_usd": 0.0, "errors": [format!("No conversation found with session ID: {P1}")] });
        for (at, says_so) in [(Status::Starting, true), (Status::Working, false)] {
            let (s, d, h) = chat_of_two_signs(1);
            s.meta.lock().unwrap().synced_lines = Some(0);
            s.set_status(at);
            s.on_message(gone.clone()).await;
            assert_eq!((begun_anew(&d).len(), owed(&s).is_some(), s.begins_anew(&Brought::default())), (says_so as usize, says_so, says_so), "{at:?}");
            clean(&d);
            let _ = std::fs::remove_dir_all(&h.home);
        }
        // a bot's worker
        let (s, d, h) = chat_of_two_signs(1);
        s.meta.lock().unwrap().bot = bot_tag("worker");
        s.meta.lock().unwrap().synced_lines = Some(0);
        assert!(!s.begins_anew(&Brought::default()));
        s.begun_anew();
        s.begun_anew();
        assert!(owed(&s).is_none() && crate::bots::lost_mark(&s) && s.begins_anew(&Brought::default()));
        assert_eq!(begun_anew(&d), ["Claude Code did not find the former conversation and begins a new one: it does not remember what was said above. The chat itself is intact."]);
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
        // a record that stayed behind: the chat goes on with what is there, and is told the whole
        let (s, d, h) = chat_of_two_signs(1);
        for _ in 0..2 { s.record_told(&Brought { place: Some(h.gate.clone()), several: true, left: Some("No space left on device".into()) }, false); }
        assert_eq!((begun_anew(&d).len(), owed(&s).map(|o| o.why), notes_of(&d).len()), (0, Some("account".to_string()), 1));
        assert_eq!(notes_of(&d)[0]["message"], "the new part of this chat's record stayed under the former sign-in: it could not be moved (No space left on device). With the next message Claude Code will get a recap. The chat itself is intact");
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
    }

    /// A fork is a chat of its own: its record is a copy — made where its start will look for it, after the account changed too —, what is said in
    /// either is not in the other, and either is deleted without the other. Of the engines the chat has had it takes none, and what the present
    /// one has not been told yet it owes as well.
    #[tokio::test]
    async fn a_fork_has_a_record_of_its_own_and_of_the_engines_the_debt_alone() {
        let root = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
        let cwd = root.join("orbit").to_string_lossy().into_owned();
        std::fs::create_dir_all(&cwd).unwrap();
        let acc = root.join(".cloudos/accounts/claude-1a2b");
        std::fs::create_dir_all(&acc).unwrap();
        let at = |c: &std::path::Path, id: &str| claude_transcript(&c.to_string_lossy(), &cwd, id);
        let gate = root.join(".claude");
        put_file(&at(&gate, P1), &(record_line("user", "b", "u2", &cwd, P1) + &record_line("assistant", "two", "a2", &cwd, P1) + &record_line("user", "c", "u3", &cwd, P1) + &record_line("assistant", "three", "a3", &cwd, P1)));
        let mut meta = meta_of("claude");
        (meta.cwd, meta.provider_session_id, meta.synced_lines) = (cwd.clone(), Some(P1.into()), Some(4));
        meta.env = HashMap::from([("CLAUDE_CONFIG_DIR".to_string(), acc.to_string_lossy().into_owned())]);
        let debt = Owed { why: "engine".into(), from: Some("codex".into()), since: None };
        meta.engine = Some(Box::new(Engines { past: vec![Past { agent: "codex".into(), id: T1.into() }], owed: Some(debt.clone()), next: Some(crate::enginemove::Choice { agent: "pi".into(), ..Default::default() }), ..Default::default() }));
        let events = numbered(vec![words_of_owner("a"), words_of_agent("one", Some("msg_1")), divider("codex", "claude", 0.0), words_of_owner("b"), words_of_agent("two", Some("a2")), words_of_owner("c"), words_of_agent("three", Some("a3"))], false);
        on_disk(&root, &meta, &events);
        let m = Manager::open(root.join("sessions")).unwrap();
        m.set_user_home(&root);
        let of = |s: &Session| { let m = s.meta.lock().unwrap(); (m.provider_session_id.clone().unwrap(), m.transcript.clone(), m.synced_lines, m.engine.clone().map(|e| *e)) };
        let whole = m.fork(&meta.id, None, None).await.unwrap();
        let (id, place, lines, engine) = of(&whole);
        assert_eq!((place.as_deref(), lines, engine), (Some(at(&acc, &id).to_str().unwrap()), Some(4), Some(Engines { owed: Some(debt.clone()), ..Default::default() })), "beside the record the chat's own start would read");
        assert!(id == whole.id() && ino(&at(&acc, P1)) == ino(&at(&gate, P1)) && ino(&at(&acc, &id)) != ino(&at(&acc, P1)));
        add_to(&at(&acc, P1), "said in the chat\n");
        assert!(!std::fs::read_to_string(at(&acc, &id)).unwrap().contains("said in the chat"));
        // … at an answer of the present engine: up to it
        let part = m.fork(&meta.id, Some(6), None).await.unwrap();
        assert_eq!((of(&part).2, naive(part.dir()).iter().filter(|e| e["kind"] == "user").count()), (Some(2), 2));
        // … from the first message after the change: the present engine had answered nothing yet — a conversation of its own, told the rest
        let first = m.fork(&meta.id, Some(4), None).await.unwrap();
        let (id, place, lines, engine) = of(&first);
        assert_eq!((id, place, lines, engine), (first.id(), None, Some(0), Some(Engines { owed: Some(debt.clone()), ..Default::default() })));
        assert_eq!(feed_of(first.dir(), &["forked"])[0]["cost_from"], 0.0);
        assert!(first.begins_anew(&first.bring_record().await.unwrap()));
        // the fork goes to the gate, the chat is deleted: what each has is its own
        whole.reassign(None, HashMap::new(), Vec::new());
        assert_eq!(whole.bring_record().await.unwrap().place, Some(at(&gate, &whole.id())));
        assert_eq!(of(&whole).1.as_deref(), at(&gate, &whole.id()).to_str());
        m.remove(&meta.id).unwrap();
        assert!([&gate, &acc].iter().all(|c| !at(c, P1).exists() && at(c, &whole.id()).exists()));
        m.remove(&whole.id()).unwrap();
        assert!([&gate, &acc].iter().all(|c| !at(c, &whole.id()).exists()) && at(&acc, &part.id()).exists());
        // nothing to copy yet, and nothing told: moved a moment ago
        let mut fresh = meta_of("claude");
        (fresh.cwd, fresh.provider_session_id, fresh.engine) = (cwd.clone(), Some(uuid::Uuid::new_v4().to_string()), Some(Box::new(Engines { owed: Some(debt.clone()), ..Default::default() })));
        on_disk(&root, &fresh, &numbered(vec![words_of_owner("a"), divider("codex", "claude", 0.0)], false));
        let mut plain = fresh.clone();
        (plain.id, plain.engine) = (uuid::Uuid::new_v4().to_string(), None);
        on_disk(&root, &plain, &numbered(vec![words_of_owner("a")], false));
        let m = Manager::open(root.join("sessions")).unwrap();
        m.set_user_home(&root);
        assert_eq!(of(&m.fork(&fresh.id, None, None).await.unwrap()).3.and_then(|e| e.owed), Some(debt));
        assert_eq!(m.fork(&plain.id, None, None).await.err().map(|e| e.to_string()).as_deref(), Some("the chat has no transcript yet — there is nothing to fork"));
        // … nor in a chat whose record was gone and which has begun anew, at a message from before that, or at the first after it: the record there is
        // holds none of what was said before. After its first answer the fork is a copy as ever, and at the first message of all there is nothing
        // to fork
        let id = uuid::Uuid::new_v4().to_string();
        let mut lost = plain.clone();
        (lost.id, lost.provider_session_id) = (uuid::Uuid::new_v4().to_string(), Some(id.clone()));
        put_file(&at(&acc, &id), &(record_line("user", "c", "u3", &cwd, &id) + &record_line("assistant", "three", "a3", &cwd, &id)));
        let anew = json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": "x" } });
        on_disk(&root, &lost, &numbered(vec![words_of_owner("a"), words_of_agent("one", Some("a1")), words_of_owner("b"), words_of_agent("two", Some("a2")), anew, words_of_owner("c"), words_of_agent("three", Some("a3")), words_of_owner("d")], false));
        let m = Manager::open(root.join("sessions")).unwrap();
        m.set_user_home(&root);
        for (seq, words) in [(3, 2), (6, 4)] {
            let f = m.fork(&lost.id, Some(seq), None).await.unwrap();
            assert_eq!((of(&f).1, of(&f).3), (None, Some(Engines { owed: Some(Owed { why: "lost".into(), ..Default::default() }), ..Default::default() })), "at {seq}");
            assert_eq!((naive(f.dir()).iter().filter(|e| e["kind"] == "user" || e["kind"] == "assistant").count(), feed_of(f.dir(), &["forked"])[0]["cost_from"].clone()), (words, json!(0.0)));
        }
        let f = m.fork(&lost.id, Some(8), None).await.unwrap();
        assert_eq!((of(&f).2, of(&f).3), (Some(2), None));
        assert_eq!(m.fork(&lost.id, Some(1), None).await.err().map(|e| e.to_string()).as_deref(), Some("there is no assistant answer before event 1"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A chat taken to another workspace takes none of the engines it has left, nor the one it was to go to: their sign-ins are not in the archive,
    /// their records are not its there. What it owes its engine it owes there too.
    #[tokio::test]
    async fn the_engines_a_chat_has_left_do_not_travel_with_it() {
        let root = crate::journal::testkit::dir();
        let secret = |k: &str| HashMap::from([("ANTHROPIC_API_KEY".to_string(), format!("sk-made-up-{k}"))]);
        let debt = Owed { why: "engine".into(), from: Some("codex".into()), since: None };
        let mut meta = meta_of("claude");
        meta.engine = Some(Box::new(Engines { next: Some(crate::enginemove::Choice { agent: "pi".into(), env: secret("next"), ..Default::default() }), left: Some(crate::enginemove::Side { agent: "codex".into(), env: secret("left"), ..Default::default() }), past: vec![Past { agent: "claude".into(), id: P1.into() }], owed: Some(debt.clone()), ..Default::default() }));
        let d = on_disk(&root, &meta, &numbered(vec![words_of_owner("a"), divider("codex", "claude", 0.0)], false));
        let m = Manager::open(root.join("sessions")).unwrap();
        let data = crate::transfer::export(&m, &meta.id).await.unwrap();
        let text = String::from_utf8_lossy(&data).into_owned();
        assert!(text.contains("\"owed\"") && !text.contains("sk-made-up") && !text.contains(P1));
        assert!(serde_json::to_string(&*m.get(&meta.id).unwrap().meta.lock().unwrap()).unwrap().contains("sk-made-up-left"), "the chat here keeps them");
        // … nor does an archive that has them bring them in
        let there = Manager::open(root.join("other/sessions")).unwrap();
        let s = there.import(meta, &d.join("events.jsonl")).unwrap();
        assert_eq!(s.meta.lock().unwrap().engine.clone().map(|e| *e), Some(Engines { owed: Some(debt), ..Default::default() }));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Two chats made to go on with one conversation of the engine: each keeps a record of its own from the moment their sign-ins part.
    #[tokio::test]
    async fn two_chats_on_one_conversation_do_not_write_into_one_record() {
        let (first, d, h) = chat_of_two_signs(1);
        let root = d.parent().unwrap().parent().unwrap().to_path_buf();
        let _ = &first;
        let mut twin = first.meta.lock().unwrap().clone();
        (twin.id, twin.env) = (uuid::Uuid::new_v4().to_string(), h.acc.clone());
        let base = root.join("shared-sessions");
        for m in [&first.meta.lock().unwrap().clone(), &twin] { std::fs::create_dir_all(base.join("sessions").join(&m.id)).unwrap(); std::fs::write(base.join("sessions").join(&m.id).join("meta.json"), serde_json::to_vec(m).unwrap()).unwrap(); }
        let m = Arc::new(Manager::open(base.join("sessions")).unwrap());
        m.set_user_home(&h.home);
        crate::botpause::register(&m);
        let t = m.get(&twin.id).unwrap();
        assert!(m.held_by_another(P1, &twin.id) && !m.held_by_another(T1, &twin.id) && m.held_by_another(&twin.id, "x"));
        assert_eq!(t.bring_record().await.unwrap().place, Some(h.one.clone()));
        assert!(ino(&h.one) != ino(&h.gate) && std::fs::read(&h.one).unwrap() == std::fs::read(&h.gate).unwrap());
        let _ = std::fs::remove_dir_all(&base);
        clean(&d);
        let _ = std::fs::remove_dir_all(&h.home);
    }

    /// Codex: the thread is brought before it is asked for, not after the engine has failed to find it — a copy of before opens without a word, and
    /// what was said under the other sign-in is not in it.
    #[tokio::test]
    async fn a_thread_of_codex_is_brought_before_it_is_asked_for() {
        let home = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
        let rel = format!("sessions/2026/12/26/rollout-2026-12-26T00-00-00-{T1}.jsonl");
        let acc = home.join(".cloudos/accounts/codex-1a2b");
        let turn = |role: &str, t: &str| format!("{}\n", json!({ "timestamp": "2026-12-26T00:00:00.000Z", "type": "response_item", "payload": { "type": "message", "role": role, "content": [{ "type": "output_text", "text": t }] } }));
        put_file(&home.join(".codex").join(&rel), &turn("user", "one"));
        put_file(&acc.join(&rel), &(turn("user", "one") + &turn("user", "from the terminal under the sign-in")));
        let mut meta = meta_of("codex");
        (meta.provider_session_id, meta.synced_lines, meta.own_run) = (Some(T1.into()), Some(1), Some(false));
        meta.transcript = Some(acc.join(&rel).to_string_lossy().into_owned());
        let (s, d) = session_over(meta, &numbered(vec![words_of_owner("one")], false));
        s.set_user_home(Some(home.clone()));
        assert_eq!(s.bring_record().await, Some(Brought { place: Some(home.join(".codex").join(&rel)), several: true, left: None }));
        assert_eq!((s.transcript_path(), s.sync_transcript(), heard(&d)), (Some(home.join(".codex").join(&rel)), 1, vec!["one".to_string(), "from the terminal under the sign-in".into()]));
        // a new thread in the place of one that did not open: the record of the old one is not read for it
        let new = "01a0bbf2-7462-7242-b286-fd9576385077";
        s.meta.lock().unwrap().provider_session_id = Some(new.into());
        assert_eq!(s.transcript_path(), Some(home.join(".codex").join(&rel)), "none of its own yet");
        put_file(&home.join(".codex").join(rel.replace(T1, new)), &turn("user", "anew"));
        assert_eq!(s.transcript_path(), Some(home.join(".codex").join(rel.replace(T1, new))));
        clean(&d);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A line of a thread of Codex as it writes one, stamped so many seconds after the start of the day; one of the chat's feed at the same scale.
    fn of_thread(at: u64, role: &str, t: &str) -> String {
        format!("{}\n", json!({ "timestamp": format!("2026-12-26T{:02}:{:02}:{:02}.250Z", at / 3600, at / 60 % 60, at % 60), "type": "response_item", "payload": { "type": "message", "role": role, "content": [{ "type": "input_text", "text": t }] } }))
    }
    fn in_feed(at: u64, mut e: Value) -> Value { e["ts"] = json!(crate::import::iso_ms("2026-12-26T00:00:00.000Z").unwrap() + at * 1000); e }
    /// A home with the gate's and two accounts' directories of Codex, one thread in it.
    struct Threads { root: PathBuf, rel: String }
    impl Threads {
        fn new() -> Self { Threads { root: std::fs::canonicalize(crate::journal::testkit::dir()).unwrap(), rel: format!("sessions/2026/12/26/rollout-2026-12-26T00-00-00-{T1}.jsonl") } }
        fn dir(&self, c: &str) -> PathBuf { if c == "gate" { self.root.join(".codex") } else { self.root.join(".cloudos/accounts").join(c) } }
        fn at(&self, c: &str) -> PathBuf { self.dir(c).join(&self.rel) }
        fn env(&self, c: &str) -> HashMap<String, String> { if c == "gate" { HashMap::new() } else { HashMap::from([("CODEX_HOME".to_string(), self.dir(c).to_string_lossy().into_owned())]) } }
        /// A chat on `c` whose record names the file under `pin`, with this mark, over this feed: an adapter that has just come up.
        fn chat(&self, c: &str, pin: &str, mark: u64, own: bool, events: Vec<Value>) -> (Manager, Arc<Session>, PathBuf) {
            let mut meta = meta_of("codex");
            (meta.provider_session_id, meta.synced_lines, meta.own_run, meta.env) = (Some(T1.into()), Some(mark), Some(own), self.env(c));
            meta.transcript = Some(self.at(pin).to_string_lossy().into_owned());
            let d = on_disk(&self.root, &meta, &numbered(events, false));
            let m = Manager::open(self.root.join("sessions")).unwrap();
            m.set_user_home(&self.root);
            let s = m.get(&meta.id).unwrap();
            (m, s, d)
        }
    }
    impl Drop for Threads { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); } }

    /// What the adapter of before left of a chat of Codex that had gone from sign-in to sign-in: its record names the file the chat began in, the mark
    /// counts the lines of that one, and every turn since stands in the copy under the sign-in the chat went to. None of it comes into the feed a
    /// second time — at the first look at the disk nor at the first start, which goes on with the longer file —, whatever a message looks like in the
    /// thread: a bot's note stands behind it there. So with a run the adapter did not see the end of, in the middle of a long turn; with the first
    /// account deleted, its directory and the mark gone with it; with the chat back on the first sign-in and not started since. What was typed
    /// in a terminal after the last turn is news, and comes in once.
    #[tokio::test]
    async fn a_thread_the_adapter_of_before_had_lost_sight_of_is_not_told_twice() {
        // (the last turn takes four minutes)
        let takes = |t: &str| if t == "three" { 240 } else { 20 };
        let run = |at: u64, turns: &[(&str, bool)], end: Option<&str>| {
            let mut v = vec![in_feed(at, json!({ "kind": "spawn" })), in_feed(at + 1, json!({ "kind": "init", "session_id": T1 }))];
            for (i, (t, over)) in turns.iter().enumerate() {
                let at = at + 60 * i as u64;
                v.push(in_feed(at + 10, words_of_owner(t)));
                v.push(in_feed(at + takes(t), words_of_agent(&format!("answer {t}"), Some("msg_1"))));
                if *over { v.push(in_feed(at + takes(t) + 1, ended_at(json!(0.0)))); }
            }
            let (end_at, exit) = (at + 400, json!({ "kind": "exit", "code": 0 }));
            match end {
                Some("exit") => v.push(in_feed(end_at, exit)),
                Some("restart") => v.push(in_feed(end_at, json!({ "kind": "system", "subtype": "agentd_restart", "data": {} }))),
                Some(_) => v.extend([in_feed(end_at, json!({ "kind": "spawn" })), in_feed(end_at + 9, exit)]),
                None => {}
            }
            v
        };
        // (as Codex has them: a moment after us, the note of a bot behind the owner's words, and what the agent wrote after the adapter had gone is there too)
        let of = |at: u64, t: &str| of_thread(at + 11, "user", &format!("{t}\n\nnote of the platform: 3 items")) + &of_thread(at + takes(t) + 1, "assistant", &format!("answer {t}"));
        let first = of(0, "one");
        let whole = first.clone() + &of(1000, "two") + &of(1060, "three") + &of_thread(1310, "assistant", "and another word");
        let typed = of_thread(5000, "user", "from the terminal") + &of_thread(5010, "assistant", "done");
        const FED: [&str; 3] = ["one", "two", "three"];
        for (what, now, pin, mark, own, end) in [("moved", "one", "gate", 2, false, Some("exit")), ("moved, a restart of the adapter in between", "one", "gate", 2, false, Some("restart")), ("moved, and asleep since the adapter went", "one", "gate", 2, false, None),
            ("moved, and started again since the adapter went, with nothing said", "one", "gate", 2, false, Some("started")), ("moved, running when the adapter went", "one", "gate", 2, true, None), ("moved, running when the adapter went, then the first account deleted", "one", "gate", 2, true, None), ("the first account deleted", "gate", "two", 0, false, Some("exit")), ("back, and not started since", "gate", "gate", 2, false, Some("exit"))] {
            for terminal in [false, true] {
                let h = Threads::new();
                std::fs::create_dir_all(h.dir("one")).unwrap();
                let long = whole.clone() + if terminal { &typed } else { "" };
                let (short_at, long_at) = match what { "the first account deleted" => (None, "gate"), _ => (Some("gate"), "one") };
                if let Some(c) = short_at { put_file(&h.at(c), &first); }
                put_file(&h.at(long_at), &long);
                // (the last turn has no end where the adapter went in the middle of it)
                let mut events = run(0, &[("one", true)], Some("exit"));
                events.extend(run(1000, &[("two", true), ("three", end == Some("exit"))], end));
                let (m, s, d) = h.chat(now, pin, mark, own, events);
                let what = format!("{what}, the terminal: {terminal}");
                m.sync_disk();
                if what.contains("then the first") { std::fs::remove_file(h.at("gate")).unwrap(); s.sync_transcript(); }
                let looked = heard(&d);
                assert!(looked[..3] == FED && looked.len() <= 4, "{what}: at the look at the disk {looked:?}");
                // … the first start: the longer file is where the process looks for it, and is read from there
                assert_eq!(s.bring_record().await.and_then(|b| b.place), Some(h.at(now)), "{what}");
                assert!(std::fs::read_to_string(h.at(now)).unwrap() == long, "{what}");
                s.sync_transcript();
                let (words, answers) = if terminal { (vec!["one", "two", "three", "from the terminal"], 4) } else { (FED.to_vec(), 3) };
                assert_eq!((heard(&d), feed_of(&d, &["assistant"]).len()), (words.iter().map(|w| w.to_string()).collect(), answers), "{what}");
                assert_eq!((s.sync_transcript(), s.meta.lock().unwrap().synced_lines), (0, Some(long.lines().count() as u64)), "{what}: once");
                // … and what comes after it from now on is read by the mark, as in any chat
                add_to(&h.at(now), &of_thread(9000, "user", "three"));
                assert_eq!((s.sync_transcript(), heard(&d).len()), (1, words.len() + 1), "{what}");
            }
        }
    }

    /// A chat of Codex that has had one sign-in is read as ever: what is typed in its terminal comes in, though it is what was just written in the chat,
    /// and a line at a time — right after a run, also two minutes after one the adapter did not see the end of, whether it was this adapter that has
    /// marked its lines or the one before; and whatever the feed was told of since. So is a talk taken in from the disk, once.
    #[tokio::test]
    async fn what_is_typed_in_the_terminal_of_a_codex_chat_comes_in_as_ever() {
        for (closed, own, from) in [(true, false, 60), (false, true, 140), (false, false, 140)] {
            let h = Threads::new();
            put_file(&h.at("gate"), &(of_thread(10, "user", "Continue") + &of_thread(20, "assistant", "ready")));
            let mut events = vec![in_feed(0, json!({ "kind": "spawn" })), in_feed(10, words_of_owner("Continue")), in_feed(20, words_of_agent("ready", None)), in_feed(21, ended_at(json!(0.0)))];
            if closed { events.push(in_feed(30, json!({ "kind": "exit", "code": 0 }))); }
            events.push(in_feed(3000, json!({ "kind": "system", "subtype": "agent_note", "data": { "message": "a note" } })));
            let (m, s, d) = h.chat("gate", "gate", 2, own, events);
            m.sync_disk();
            assert!(!s.alive() && heard(&d).len() == 1);
            // the same words
            for (at, role, t, n) in [(from, "user", "Continue", 2), (from + 10, "assistant", "done", 2), (from + 30, "user", "Continue", 3)] {
                add_to(&h.at("gate"), &of_thread(at, role, t));
                assert_eq!((s.sync_transcript(), heard(&d).len()), (1, n), "closed: {closed}, marked by this adapter: {own}, {t} at {at}");
            }
            assert_eq!(s.bring_record().await.unwrap().place, Some(h.at("gate")));
            assert_eq!((s.sync_transcript(), heard(&d).len()), (0, 3));
        }
        // taken in from the disk: no run of ours; its file is another one than the record names, and the mark is of that
        let h = Threads::new();
        let talk = of_thread(10, "user", "begun in the terminal") + &of_thread(20, "assistant", "ready") + &of_thread(300, "user", "go on") + &of_thread(310, "assistant", "done");
        put_file(&h.at("gate"), &(talk.clone() + &of_thread(900, "user", "and more")));
        let events = crate::import::parse_codex(&talk, 0).events;
        let (m, _s, d) = h.chat("gate", "one", 0, false, events);
        m.sync_disk();
        assert_eq!(heard(&d), ["begun in the terminal", "go on", "and more"]);
    }

    /// A thread Codex has packed, on a chat that never changed its sign-in: the packed file is not what the chat's record names nor what its lines are
    /// counted in, so that nothing comes in twice when Codex has unpacked it — whether or not the packed one stays beside.
    #[tokio::test]
    async fn a_packed_thread_is_not_what_the_mark_counts() {
        for stays in [true, false] {
            let h = Threads::new();
            let (plain, packed) = (h.at("gate"), PathBuf::from(format!("{}.zst", h.at("gate").display())));
            put_file(&packed, "\u{0}(packed)\n\n\n");
            let (_m, s, d) = h.chat("gate", "gate", 2, false, vec![in_feed(0, json!({ "kind": "spawn" })), in_feed(10, words_of_owner("one")), in_feed(20, words_of_agent("yes", None)), in_feed(21, ended_at(json!(0.0))), in_feed(30, json!({ "kind": "exit", "code": 0 }))]);
            assert_eq!(s.bring_record().await.unwrap().place, Some(packed.clone()), "it is there");
            assert_eq!((s.sync_transcript(), s.meta.lock().unwrap().transcript.as_deref()), (0, plain.to_str()));
            // the start: Codex unpacks it, and a turn is made
            s.mark_run(true);
            put_file(&plain, &(of_thread(10, "user", "one") + &of_thread(20, "assistant", "yes")));
            if !stays { std::fs::remove_file(&packed).unwrap(); }
            for e in [in_feed(100, json!({ "kind": "spawn" })), in_feed(110, words_of_owner("two")), in_feed(121, ended_at(json!(0.0))), in_feed(130, json!({ "kind": "exit", "code": 0 }))] { s.emit(e); }
            add_to(&plain, &(of_thread(110, "user", "two") + &of_thread(120, "assistant", "yes")));
            s.mark_run(false);
            let mark = s.meta.lock().unwrap().synced_lines;
            assert_eq!((mark, s.bring_record().await.unwrap().place, s.sync_transcript(), heard(&d).len()), (Some(4), Some(plain), 0, 2), "stays: {stays}");
        }
    }

    /// A stand-in for Claude Code that keeps its records as the CLI does and refuses what it refuses (the probes of 2.1.358): `--resume` of an id no
    /// record with a message has, `--resume-session-at` of an answer that is not in it, `--session-id` of one that is in use. An answer names all the
    /// owner's words it knows, its total is a cent a turn of the record. With a file `filter` in the home its service refuses every request a
    /// retelling is in, with `down` every one — and a message stays in the record whatever came of it. An answer takes its time, as a service's does:
    /// one that is there before the write of its message has returned is counted as the answer to the one before (`owed`). Started from the
    /// test's home alone, with a config directory inside it.
    pub(crate) const FAKE_CLAUDE: &str = r#"
import glob, json, os, re, subprocess, sys, time, uuid
home, cfg, args = os.environ.get("FAKE_HOME", ""), os.environ.get("CLAUDE_CONFIG_DIR", ""), sys.argv[1:]
if not os.path.exists(os.path.join(home, ".fake-test-home")) or not os.path.realpath(cfg).startswith(os.path.realpath(home) + os.sep): sys.exit(3)
open(os.path.join(home, "starts.log"), "a").write(" ".join(args) + "\n")
out = lambda v: print(json.dumps(v), flush=True)
sid = args[args.index("--resume" if "--resume" in args else "--session-id") + 1]
mine = os.path.join(cfg, "projects", re.sub("[^a-zA-Z0-9]", "-", os.path.realpath(os.getcwd())), sid + ".jsonl")
found = [mine] if os.path.exists(mine) else glob.glob(os.path.join(cfg, "projects", "*", sid + ".jsonl"))
lines = lambda: [json.loads(l) for l in open(found[0])] if len(found) == 1 else []
if "--resume" in args and not any(l["type"] == "user" for l in lines()):
    out({"type": "result", "subtype": "error_during_execution", "is_error": True, "num_turns": 0, "total_cost_usd": 0, "errors": ["No conversation found with session ID: " + sid]}); sys.exit(1)
# (its last words are read a moment after its end, as they may be on a busy machine)
if "--session-id" in args and os.path.exists(mine): subprocess.Popen(["sh", "-c", "sleep 0.3; echo \"$0\" >&2", "Error: Session ID %s is already in use." % sid], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL); sys.exit(1)
if "--resume-session-at" in args:
    at, kept = args[args.index("--resume-session-at") + 1], lines()
    here = [i for i, l in enumerate(kept) if l.get("uuid") == at]
    if not here: out({"type": "result", "subtype": "error_during_execution", "is_error": True, "num_turns": 0, "total_cost_usd": 0, "errors": ["No message found with message.uuid of: " + at]}); sys.exit(1)
    open(found[0], "w").write("".join(json.dumps(l) + "\n" for l in kept[:here[0] + 1]))
for l in sys.stdin:
    v = json.loads(l)
    if v["type"] == "control_request": out({"type": "control_response", "response": {"subtype": "success", "request_id": v["request_id"], "response": {"commands": [], "models": []}}})
    if v["type"] != "user": continue
    time.sleep(0.05)
    if not found: os.makedirs(os.path.dirname(mine), exist_ok=True); open(mine, "w").close(); found = [mine]
    answer, words = str(uuid.uuid4()), [b["text"] for b in v["message"]["content"]]
    open(found[0], "a").write(json.dumps({"type": "user", "uuid": str(uuid.uuid4()), "retold": len(words) > 1, "message": {"role": "user", "content": [{"type": "text", "text": words[-1]}]}}) + "\n")
    is_on = lambda what: os.path.exists(os.path.join(home, what))
    why = "API Error: 529 made up: overloaded" if is_on("down") else "API Error: 400 made up: this content was flagged" if is_on("filter") and any(l.get("retold") for l in lines()) else ""
    if why:
        out({"type": "assistant", "uuid": answer, "message": {"model": "<synthetic>", "content": [{"type": "text", "text": why}]}})
        out({"type": "result", "subtype": "success", "is_error": True, "num_turns": 1, "total_cost_usd": 0, "result": why})
        continue
    known = [l["message"]["content"][0]["text"] for l in lines() if l["type"] == "user"]
    text = "; ".join(known)
    open(found[0], "a").write(json.dumps({"type": "assistant", "uuid": answer, "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}) + "\n")
    out({"type": "system", "subtype": "init", "session_id": sid, "model": "claude-haiku-4-5"})
    out({"type": "assistant", "uuid": answer, "message": {"model": "claude-haiku-4-5", "content": [{"type": "text", "text": text}]}})
    out({"type": "result", "subtype": "success", "is_error": False, "num_turns": 1, "total_cost_usd": len(known) / 100, "result": text})
"#;

    /// A home with the stand-in for Claude Code in it, and a chat that runs on it.
    struct Stand { root: PathBuf, m: Manager, s: Arc<Session>, d: PathBuf }
    /// (a login shell and an interpreter a start: they take their time on a busy machine)
    async fn wait(what: &str, ok: impl Fn() -> bool) { for _ in 0..3000 { if ok() { return } tokio::time::sleep(std::time::Duration::from_millis(10)).await; } panic!("not in 30 s: {what}"); }
    impl Stand {
        /// `shell` — what the owner's shell does before the CLI starts, a line of bash.
        async fn new(shell: impl Fn(&std::path::Path) -> String) -> Self {
            use std::os::unix::fs::PermissionsExt;
            crate::bots::cli_knows_its_flags().await;
            let root = std::fs::canonicalize(crate::journal::testkit::dir()).unwrap();
            for d in ["bin", "orbit", ".cloudos/accounts/claude-1a2b"] { std::fs::create_dir_all(root.join(d)).unwrap(); }
            std::fs::write(root.join(".fake-test-home"), "").unwrap();
            std::fs::write(root.join("bin/fake.py"), FAKE_CLAUDE).unwrap();
            std::fs::write(root.join("bin/claude"), format!("#!/bin/bash\n{}\nexec python3 -I '{}' \"$@\"\n", shell(&root), root.join("bin/fake.py").display())).unwrap();
            std::fs::set_permissions(root.join("bin/claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut meta = meta_of("claude");
            (meta.cwd, meta.env, meta.model) = (root.join("orbit").to_string_lossy().into_owned(), Self::env(&root, ".claude"), Some("claude-haiku-4-5".into()));
            let d = on_disk(&root, &meta, &[]);
            let m = Manager::open(root.join("sessions")).unwrap();
            m.set_user_home(&root);
            Stand { s: m.get(&meta.id).unwrap(), root, m, d }
        }
        /// The sign-in whose directory is `c` in the home.
        fn env(root: &std::path::Path, c: &str) -> HashMap<String, String> {
            HashMap::from([("CLAUDE_CONFIG_DIR", root.join(c)), ("FAKE_HOME", root.to_path_buf()), ("PATH", PathBuf::from(format!("{}:/usr/local/bin:/usr/bin:/bin", root.join("bin").display())))].map(|(k, v)| (k.to_string(), v.to_string_lossy().into_owned())))
        }
        fn sign_in(&self, c: &str) { self.s.reassign(None, Self::env(&self.root, c), Vec::new()); }
        async fn up(&self, first: bool) { self.s.spawn(!first).await.unwrap(); wait("at rest", || self.s.status() == Status::Idle).await; }
        /// A start the CLI refuses, and the one that follows it by itself.
        async fn up_at_the_second(&self) { let n = self.starts().len(); self.s.spawn(true).await.unwrap(); wait("up at the second try", || self.starts().len() == n + 2 && self.s.status() == Status::Idle).await; }
        async fn down(&self) { let _ = self.s.stop(); assert!(self.s.wait_exit(std::time::Duration::from_secs(10)).await); self.marked().await; }
        /// (the reader of the process marks the record a moment after the status says it has ended)
        async fn marked(&self) {
            let lines = self.s.transcript_path().map(|p| crate::import::count_lines(&p));
            wait("the mark", || { let m = self.s.meta.lock().unwrap(); m.own_run == Some(false) && m.synced_lines == lines }).await;
        }
        async fn say(&self, t: &str) -> String {
            let n = feed_of(&self.d, &["result"]).len();
            self.s.prompt(json!(t)).await.unwrap();
            wait("the answer", || feed_of(&self.d, &["result"]).len() > n && self.s.status() == Status::Idle).await;
            feed_of(&self.d, &["result"]).last().unwrap()["text"].as_str().unwrap().to_string()
        }
        /// What the CLI was started with, of the flags the record is found by: each time, and the last.
        fn starts(&self) -> Vec<String> { std::fs::read_to_string(self.root.join("starts.log")).unwrap_or_default().lines().map(|l| l.split(' ').filter(|a| ["--resume", "--session-id", "--resume-session-at", "--allow-account-switch"].contains(a)).collect::<Vec<_>>().join(" ")).collect() }
        fn started(&self) -> String { self.starts().pop().unwrap() }
        fn owed(&self) -> Option<String> { self.s.meta.lock().unwrap().engine.as_ref().and_then(|e| e.owed.clone()).map(|o| o.why) }
    }

    /// The whole way of a chat of Claude Code, its CLI a stand-in: from the gate to an account and back every turn is known to the engine; the CLI is told
    /// to let the other sign-in go on once the chat has had two. Its record gone, the same id begins a conversation anew — the feed says so
    /// once, though its process goes before a message and is started again —, and the money of both is in the sum.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_keeps_its_talk_from_sign_in_to_sign_in_and_outlives_its_record() {
        let c = Stand::new(|_| String::new()).await;
        c.up(true).await;
        assert_eq!((c.say("one").await.as_str(), c.started().as_str()), ("one", "--session-id"));
        c.down().await;
        c.up(false).await;
        assert_eq!(c.started(), "--resume", "one sign-in: as it always was");
        c.down().await;
        c.sign_in(".cloudos/accounts/claude-1a2b");
        c.up(false).await;
        assert_eq!((c.say("two").await.as_str(), c.started().as_str()), ("one; two", "--allow-account-switch --resume"));
        c.down().await;
        c.sign_in(".claude");
        c.up(false).await;
        assert_eq!((c.say("three").await.as_str(), c.started().as_str()), ("one; two; three", "--allow-account-switch --resume"));
        assert_eq!((heard(&c.d), begun_anew(&c.d).len(), c.owed()), (vec!["one".to_string(), "two".into(), "three".into()], 0, None));
        c.down().await;
        // the record is deleted under both (Claude Code deletes one 30 days old by itself)
        for dir in [".claude", ".cloudos/accounts/claude-1a2b"] { std::fs::remove_dir_all(c.root.join(dir).join("projects")).unwrap(); }
        for _ in 0..2 { c.up(false).await; assert_eq!((c.started().as_str(), feed_of(&c.d, &["spawn"]).last().unwrap()["resume"].as_bool()), ("--session-id", Some(false))); c.down().await; }
        assert_eq!((begun_anew(&c.d).len(), c.owed().as_deref()), (1, Some("lost")));
        let feed = naive(&c.d);
        let line = feed.iter().position(|e| e["subtype"] == "thread_restarted").unwrap();
        assert_eq!((feed[line + 1]["status"].as_str(), feed[line + 2]["kind"].as_str(), feed[line + 2]["resume"].as_bool()), (Some("starting"), Some("spawn"), Some(false)), "said, and owed, before anybody hears of the start");
        c.up(false).await;
        assert!(c.say("four").await.ends_with("four"), "its own conversation, under the id it had");
        c.down().await;
        c.up(false).await;
        assert_eq!(c.started(), "--resume");
        assert!(c.say("five").await.contains("four; five"));
        c.down().await;
        let spent = c.s.usage.lock().unwrap().cost_usd;
        assert!((spent - 0.05).abs() < 1e-9, "three turns of the one and two of the other: {spent}");
        assert_eq!((heard(&c.d).len(), c.s.sync_transcript()), (5, 0), "nothing of the records came into the feed again");
        c.m.remove(&c.s.id()).unwrap();
        assert!(!c.root.join(".claude/projects").read_dir().unwrap().flatten().any(|p| p.path().read_dir().unwrap().next().is_some()));
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// A start that finds none of the chat's record, or not the last of it, owes a retelling only once its process is there (`record_told`) — and
    /// that very process may read the file the retelling names: the rule is among its arguments. One that finds the record whole has no such rule.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_process_that_will_be_told_the_talk_may_read_its_file_from_its_start() {
        use std::os::unix::fs::PermissionsExt;
        let c = Stand::new(|_| String::new()).await;
        let may = || std::fs::read_to_string(c.root.join("starts.log")).unwrap().lines().last().unwrap().contains(&format!("Read(/{})", c.d.join("talk.md").display()));
        c.up(true).await;
        c.say("one").await;
        c.down().await;
        // the account has the beginning of the record, and what came after it cannot be put there
        let (gate, acc) = (c.root.join(".claude/projects"), c.root.join(".cloudos/accounts/claude-1a2b/projects"));
        let folder = gate.read_dir().unwrap().next().unwrap().unwrap().file_name();
        std::fs::create_dir_all(acc.join(&folder)).unwrap();
        for f in gate.join(&folder).read_dir().unwrap().flatten() { std::fs::copy(f.path(), acc.join(&folder).join(f.file_name())).unwrap(); }
        c.up(false).await;
        c.say("two").await;
        assert!(!may());
        c.down().await;
        c.sign_in(".cloudos/accounts/claude-1a2b");
        let closed = |mode: u32| std::fs::set_permissions(acc.join(&folder), std::fs::Permissions::from_mode(mode)).unwrap();
        closed(0o555);
        c.up(false).await;
        closed(0o755);
        assert_eq!((may(), c.owed().as_deref(), c.started().ends_with("--resume")), (true, Some("account"), true));
        c.down().await;
        c.s.engines_with(|e| e.owed = None);
        for d in [&gate, &acc] { std::fs::remove_dir_all(d).unwrap(); }
        c.up(false).await;
        assert_eq!((may(), c.owed().as_deref(), c.started().as_str()), (true, Some("lost"), "--session-id"));
        c.down().await;
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// The owner's shell sends Claude Code to a directory of its own: the adapter sees none of its records, and goes by the CLI's word. It is let look; once
    /// it has none, a conversation begins anew; and when the id is taken — by what was said in that one, though the retelling is still owed — it is
    /// let look again. Each time the chat is up by itself, at the second start.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_record_the_adapter_does_not_see_is_the_clis_to_find() {
        let c = Stand::new(|root| format!("export CLAUDE_CONFIG_DIR='{}'", root.join("own").display())).await;
        c.up(true).await;
        c.say("one").await;
        c.down().await;
        c.up(false).await;
        assert_eq!((c.say("two").await.as_str(), c.started().as_str(), begun_anew(&c.d).len(), c.owed()), ("one; two", "--resume", 0, None));
        c.down().await;
        std::fs::remove_dir_all(c.root.join("own/projects")).unwrap();
        c.up_at_the_second().await;
        assert_eq!((&c.starts()[2..], begun_anew(&c.d).len(), c.owed().as_deref()), (&["--resume".to_string(), "--session-id".into()][..], 1, Some("lost")));
        assert!(c.say("three").await.ends_with("three"));
        c.down().await;
        c.s.owe("lost", None, None);
        c.up_at_the_second().await;
        assert_eq!(c.starts()[4..], ["--session-id", "--resume"]);
        let was = c.s.meta.lock().unwrap().provider_session_id.clone();
        assert_eq!(*c.s.id_taken.lock().unwrap(), was);
        // (of that id alone: the chat's next one, after a change of engine or an edit, is not taken for it)
        for (now, anew) in [(Some(P1.to_string()), true), (was, false)] { c.s.meta.lock().unwrap().provider_session_id = now; assert_eq!(c.s.begins_anew(&Brought::default()), anew); }
        assert!(c.say("four").await.ends_with("four"));
        c.down().await;
        c.up(false).await;
        assert_eq!((c.say("five").await.ends_with("five"), c.started().as_str()), (true, "--resume"));
        assert_eq!((heard(&c.d).len(), begun_anew(&c.d).len(), refusals_of(&c.d).len()), (5, 1, 0), "nothing is wrong with the chat, and the feed names no error");
        c.down().await;
        // … and gone once more: the CLI's word again, and a new one
        std::fs::remove_dir_all(c.root.join("own/projects")).unwrap();
        c.up_at_the_second().await;
        assert_eq!((&c.starts()[7..], begun_anew(&c.d).len()), (&["--resume".to_string(), "--session-id".into()][..], 2));
        c.down().await;
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// The first words of a chat were said in its terminal, or the adapter went before the CLI had named the conversation: the record is there, under the
    /// chat's own id, and ours has no id of it. The chat goes on with that conversation — every start with `--session-id` would be refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_begun_in_the_terminal_goes_on_with_what_was_said_there() {
        let c = Stand::new(|_| String::new()).await;
        let id = c.s.id();
        let folder: String = c.root.join("orbit").to_string_lossy().chars().map(|x| if x.is_ascii_alphanumeric() { x } else { '-' }).collect();
        put_file(&c.root.join(".claude/projects").join(folder).join(format!("{id}.jsonl")), &(record_line("user", "one", "u1", "/w", &id) + &record_line("assistant", "yes", "a1", "/w", &id)));
        c.s.meta.lock().unwrap().synced_lines = Some(0);
        c.up(false).await;
        assert_eq!((c.starts(), c.say("two").await.as_str()), (vec!["--resume".to_string()], "one; two"));
        assert_eq!((heard(&c.d), begun_anew(&c.d).len(), refusals_of(&c.d).len()), (vec!["one".to_string(), "two".into()], 0, 0));
        c.down().await;
        let _ = std::fs::remove_dir_all(&c.root);
        // nobody has spoken in it: the chat's own id is of a conversation to begin
        let c = Stand::new(|_| String::new()).await;
        c.up(false).await;
        assert_eq!((c.starts(), c.say("one").await.as_str()), (vec!["--session-id".to_string()], "one"));
        c.down().await;
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// The owner opens an old chat whose record Claude Code has deleted, and writes. The adapter does not know that the record was ever there — the mark
    /// is 0 after a try to open it under the adapter of before, or was never made —, so the CLI is let look, and refuses. The message is not
    /// handed to a process that is on its way out: it waits, the chat is started once more by itself, and it is answered, with the talk in
    /// front of it. The feed says what has become of the conversation, not the CLI's error.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_message_to_an_old_chat_whose_record_is_gone_is_answered() {
        for mark in [Some(0), None] {
            let c = Stand::new(|_| String::new()).await;
            c.up(true).await;
            for t in ["one", "two"] { c.say(t).await; }
            c.down().await;
            std::fs::remove_dir_all(c.root.join(".claude/projects")).unwrap();
            { let mut m = c.s.meta.lock().unwrap(); (m.synced_lines, m.own_run) = (mark, Some(false)); }
            // (the chat has just come back to it from another engine: a start that is made again has not failed, enginemove.rs `start_failed`)
            if mark.is_none() {
                let (after, data) = (c.s.last_seq(), json!({ "back": true, "from": { "agent": "codex" }, "to": { "agent": "claude" } }));
                c.s.engines_with(|e| e.moving = Some(crate::enginemove::Moving { after, data: data.clone(), failed: false }));
                c.s.emit(json!({ "kind": "system", "subtype": crate::enginemove::SWITCHED, "data": data }));
            }
            let at = c.s.last_seq();
            c.s.spawn(true).await.unwrap();
            c.s.prompt(json!("three")).await.unwrap();
            wait("an answer", || feed_of(&c.d, &["result"]).len() == 3 && c.s.status() == Status::Idle).await;
            assert_eq!((&c.starts()[1..], c.s.queue_len(), c.owed()), (&["--resume".to_string(), "--session-id".into()][..], 0, None), "{mark:?}");
            let feed: Vec<String> = naive(&c.d).iter().filter(|e| e["seq"].as_u64() > Some(at)).map(|e| e["subtype"].as_str().filter(|_| e["kind"] == "system").or(e["kind"].as_str()).unwrap().to_string()).filter(|k| !["status", "init", "initialized", "queued", "unqueued"].contains(&k.as_str())).collect();
            assert_eq!(feed, ["spawn", "thread_restarted", "exit", "spawn", "recap_sent", "user", "assistant", "result"], "{mark:?}");
            assert_eq!((feed_of(&c.d, &["result"])[2]["text"].as_str(), c.s.meta.lock().unwrap().engine.is_none()), (Some("three"), true), "the conversation is a new one");
            c.down().await;
            let _ = std::fs::remove_dir_all(&c.root);
        }
    }

    /// Two refusals in a row are the end of it: no third start by itself — here the CLI says that it has no such conversation, and that the id is taken.
    /// The message waits in the queue, the feed says why, and a bot whose worker it is hears that it did not start. What an owner's start finds
    /// after that is another matter: the id nobody can use is left, and the message goes. A chat made to go on with a conversation that is not
    /// there, with nothing said and nothing waiting, is not started again at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_start_refused_twice_is_not_tried_for_ever() {
        for worker in [false, true] {
            let c = Stand::new(|root| format!("export CLAUDE_CONFIG_DIR='{}'", root.join("own").display())).await;
            c.up(true).await;
            c.say("one").await;
            c.down().await;
            if worker { c.s.meta.lock().unwrap().bot = bot_tag("worker"); }
            // (the file a process leaves that ended a moment before its first message was written)
            let own = std::fs::read_dir(c.root.join("own/projects")).unwrap().next().unwrap().unwrap().path();
            let mine = std::fs::read_dir(&own).unwrap().next().unwrap().unwrap().path();
            std::fs::write(&mine, "").unwrap();
            let id = c.s.meta.lock().unwrap().provider_session_id.clone().unwrap();
            c.s.spawn(true).await.unwrap();
            c.s.queue_push(text("two"));
            wait("two starts", || c.starts().len() == 3 && !c.s.alive()).await;
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            assert_eq!((&c.starts()[1..], c.s.alive(), waiting(&c.s)), (&["--resume".to_string(), "--session-id".into()][..], false, vec!["two".to_string()]));
            assert_eq!(refusals_of(&c.d), [json!({ "message": format!("Error: Session ID {id} is already in use."), "turn": true })]);
            assert!(!c.s.second.load(Ordering::SeqCst));
            use crate::bots::What::{Done, Refused};
            let told = || crate::bots::sent_of(&c.s.id()).into_iter().map(|s| s.what).collect::<Vec<_>>();
            assert_eq!(told(), if worker { vec![Refused] } else { vec![] }, "its bot hears of it once, and of nothing before");
            // the CLI is let look again, says that it has nothing, and the chat leaves the id
            c.s.spawn(true).await.unwrap();
            // (a worker that has done its turn is stopped)
            wait("an answer", || feed_of(&c.d, &["result"]).len() == 2 && (c.s.status() == Status::Idle || !c.s.alive())).await;
            let m = c.s.meta.lock().unwrap().clone();
            assert!(c.starts()[3..] == ["--resume", "--session-id"] && m.provider_session_id.as_deref() != Some(&id) && m.engine.unwrap().past == [Past { agent: "claude".into(), id }], "{:?}", c.starts());
            assert_eq!(told(), if worker { vec![Refused, Done] } else { vec![] });
            c.down().await;
            let _ = std::fs::remove_dir_all(&c.root);
        }
        let c = Stand::new(|_| String::new()).await;
        c.s.meta.lock().unwrap().provider_session_id = Some(P1.into());
        c.s.spawn(true).await.unwrap();
        wait("refused", || !c.s.alive()).await;
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!((c.starts().len(), refusals_of(&c.d).len(), begun_anew(&c.d).len()), (1, 1, 0));
        // … and with a message for it, it begins
        c.s.queue_push(text("one"));
        c.up(false).await;
        wait("an answer", || feed_of(&c.d, &["result"]).len() == 1).await;
        c.down().await;
        // (words read too late are of no later start: one that ends by itself, its CLI broken, has not been refused)
        let spawned = || feed_of(&c.d, &["spawn"]).len();
        let n = spawned();
        *c.s.refusal.lock().unwrap() = Some(true);
        std::fs::remove_file(c.root.join(".fake-test-home")).unwrap();
        c.s.spawn(true).await.unwrap();
        wait("gone", || !c.s.alive()).await;
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!((spawned(), c.s.alive()), (n + 1, false));
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// Between the two starts nothing runs, and a message that comes then waits in the queue, not refused as in any chat that does not run; one the
    /// owner has stopped meanwhile is not started again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_between_the_two_starts_waits() {
        let c = Stand::new(|_| String::new()).await;
        c.up(true).await;
        c.say("one").await;
        c.down().await;
        std::fs::remove_dir_all(c.root.join(".claude/projects")).unwrap();
        c.s.meta.lock().unwrap().synced_lines = Some(0);
        assert_eq!(c.s.prompt(json!("two")).await.unwrap_err().to_string(), "the chat is not running — resume it");
        c.s.spawn(true).await.unwrap();
        // (the second start is held up)
        let one = c.s.raising.lock().await;
        wait("refused", || !c.s.alive()).await;
        assert!(c.s.prompt(json!("two")).await.unwrap().get("queued").is_some());
        drop(one);
        wait("an answer", || feed_of(&c.d, &["result"]).len() == 2 && c.s.status() == Status::Idle).await;
        c.down().await;
        std::fs::remove_dir_all(c.root.join(".claude/projects")).unwrap();
        c.s.meta.lock().unwrap().synced_lines = Some(0);
        let n = c.starts().len();
        c.s.spawn(true).await.unwrap();
        c.s.stopping.store(true, Ordering::SeqCst);
        wait("gone", || !c.s.alive()).await;
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!((c.starts().len(), c.s.alive()), (n + 1, false));
        // the owner has opened it in the terminal meanwhile; its directory is gone meanwhile: nothing runs, and the chat is one that does not run
        for by in ["the terminal", "the directory"] {
            let (n, id) = (c.starts().len(), c.s.id());
            { let mut m = c.s.meta.lock().unwrap(); (m.engine, m.synced_lines) = (None, Some(0)); }
            c.s.spawn(true).await.unwrap();
            let one = c.s.raising.lock().await;
            wait("refused", || !c.s.alive()).await;
            if by == "the terminal" { crate::bots::IN_TERMINAL.lock().unwrap().push(id.clone()); } else { std::fs::remove_dir_all(c.root.join("orbit")).unwrap(); }
            drop(one);
            let told = || feed_of(&c.d, &["error"]).iter().map(|e| e["message"].as_str().unwrap().to_string()).collect::<Vec<_>>();
            wait("given up", || !c.s.second.load(Ordering::SeqCst) && told().len() == usize::from(by == "the directory")).await;
            crate::bots::IN_TERMINAL.lock().unwrap().retain(|x| *x != id);
            let told = told();
            assert_eq!((c.starts().len(), c.s.alive()), (n + 1, false), "{by}: {told:?}");
            assert!(told.iter().all(|t| t.starts_with("the chat did not start: ")), "{told:?}");
            assert!(c.s.prompt(json!("three")).await.is_err(), "{by}");
        }
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// Claude Code's record of the chat was gone, and it has begun anew under the same id. A message from before that edited — or the first one after
    /// it, which nothing of the present conversation stands before —: there is no answer to go back to, so another conversation is begun, told
    /// what stays of the chat, and the edited message is answered. The one that was left is the chat's still. A later message goes back to the
    /// answer before it as ever, and so does any in a chat whose record was never lost.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_of_what_the_present_conversation_does_not_have_begins_another() {
        // which message is edited, after a turn that failed with a retelling or not, what the engine is told of the chat, what it knows by itself then
        for (which, failed, told, knows) in [("two", true, Some("Owner: one\nAgent: one"), "otherwise"), ("three", false, Some("Owner: one\nAgent: one\nOwner: two\nAgent: one; two"), "otherwise"), ("one", false, None, "otherwise"), ("four", false, None, "three; otherwise"),
            ("four", true, Some("Owner: one\nAgent: one\nOwner: two\nAgent: one; two\nOwner: three\nAgent: three"), "three; otherwise")] {
            let c = Stand::new(|_| String::new()).await;
            c.up(true).await;
            for t in ["one", "two"] { c.say(t).await; }
            c.down().await;
            std::fs::remove_dir_all(c.root.join(".claude/projects")).unwrap();
            c.up(false).await;
            for t in ["three", "four"] { c.say(t).await; }
            assert_eq!((begun_anew(&c.d).len(), c.owed()), (1, None));
            let was = c.s.meta.lock().unwrap().provider_session_id.clone().unwrap();
            let seq = feed_of(&c.d, &["user"]).iter().find(|e| event_text(e) == which).and_then(seq_of).unwrap();
            let n = feed_of(&c.d, &["result"]).iter().filter(|e| seq_of(e) < Some(seq)).count();
            // (the file of the whole talk of an earlier retelling: what the owner cuts out goes out of it too)
            std::fs::write(c.d.join("talk.md"), format!("Owner: {which}")).unwrap();
            // (the CLI has that retelling in its record: retell.rs `Tried`. Not in another one, nor, as far as we know, before the point the edit goes back to)
            if failed { c.s.engines_with(|e| { e.owed = Some(Owed { why: "lost".into(), ..Owed::default() }); e.tried = Some(crate::enginemove::Tried { kept: true, ..Default::default() }); }); }
            let starts = c.starts().len();
            c.s.edit(seq, text("otherwise")).await.unwrap();
            assert!(!c.d.join("talk.md").exists(), "{which}");
            wait("an answer", || feed_of(&c.d, &["result"]).len() == n + 1 && c.s.status() == Status::Idle).await;
            assert_eq!(feed_of(&c.d, &["result"]).pop().unwrap()["text"], knows, "{which}");
            let sent = naive(&c.d).into_iter().rfind(|e| e["subtype"] == "recap_sent" && seq_of(e) >= Some(seq)).map(|e| e["data"]["text"].as_str().unwrap().to_string());
            assert_eq!(sent.as_deref().map(|t| t.split_once(&format!("{}\n", crate::retell::FENCE)).unwrap().1.strip_suffix("\n>>>").unwrap()), told, "{which}");
            let m = c.s.meta.lock().unwrap().clone();
            let past = m.engine.map(|e| e.past).unwrap_or_default();
            assert_eq!((m.provider_session_id.as_ref() == Some(&was), past), (which == "four", if ["two", "three"].contains(&which) { vec![Past { agent: "claude".into(), id: was }] } else { vec![] }), "{which}");
            assert_eq!((refusals_of(&c.d).len(), c.starts().len()), (0, starts + 1), "{which}: no start is refused on the way");
            // (its money is counted from nothing in the new one)
            let spent = c.s.usage.lock().unwrap().cost_usd;
            assert!((spent - (n + 1) as f64 / 100.0).abs() < 1e-9, "{which}: {spent}");
            c.down().await;
            // … and nothing of the chat comes back as another one, nor from before the edit
            assert_eq!((c.m.sync_disk(), c.m.all().len()), (0, 1), "{which}");
            let _ = std::fs::remove_dir_all(&c.root);
        }
    }

    /// The service of Claude Code will not have the retelling — a filter against an old talk —, and the CLI sends all of a conversation with every
    /// message: none would be answered in the chat any more, with the text in front or without. After the second refusal the next message goes into
    /// another conversation, alone, and is answered; the feed says once that what was said is not known there. A chat whose messages are refused for
    /// anything else goes on as it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_talk_the_service_will_not_have_is_left_behind() {
        let c = Stand::new(|_| String::new()).await;
        c.up(true).await;
        c.say("one").await;
        c.down().await;
        std::fs::remove_dir_all(c.root.join(".claude/projects")).unwrap();
        std::fs::write(c.root.join("filter"), "").unwrap();
        c.up(false).await;
        let id = c.s.meta.lock().unwrap().provider_session_id.clone().unwrap();
        const NO: &str = "API Error: 400 made up: this content was flagged";
        for (t, tried) in [("two", json!({ "times": 1, "kept": true })), ("three", json!({ "times": 2, "kept": true }))] {
            assert_eq!(c.say(t).await, NO);
            assert_eq!(serde_json::to_value(&c.s.meta.lock().unwrap().engine).unwrap()["tried"], tried);
        }
        assert_eq!((naive(&c.d).iter().filter(|e| e["subtype"] == "recap_sent").count(), begun_anew(&c.d).len(), c.starts().len()), (1, 1, 2));
        // (had it been owed a part alone, as an engine the chat has come back to is, the feed would say the same)
        c.s.engines_with(|e| e.owed.as_mut().unwrap().since = Some(1));
        // two at once: one of them starts the chat anew, both go there — and so does one that comes while no process runs. The service is down then:
        // that is no fault of the new conversation
        std::fs::write(c.root.join("down"), "").unwrap();
        let two = ["four", "five"].map(|t| tokio::spawn({ let s = c.s.clone(); async move { s.prompt(json!(t)).await } }));
        let _ = c.s.wait_exit(std::time::Duration::from_secs(2)).await;
        c.s.prompt(json!("six")).await.unwrap();
        for sent in two { sent.await.unwrap().unwrap(); }
        wait("three turns", || feed_of(&c.d, &["result"]).len() == 6 && c.s.status() == Status::Idle).await;
        assert_eq!(c.say("seven").await, "API Error: 529 made up: overloaded");
        std::fs::remove_file(c.root.join("down")).unwrap();
        let said = c.say("eight").await;
        assert!(said.split("; ").collect::<std::collections::BTreeSet<_>>() == ["four", "five", "six", "seven", "eight"].into(), "{said}");
        let m = c.s.meta.lock().unwrap().clone();
        assert_eq!((c.starts()[2..].to_vec(), m.provider_session_id.as_deref() != Some(&id), m.engine.map(|e| *e)), (vec!["--session-id".to_string()], true, Some(Engines { past: vec![Past { agent: "claude".into(), id }], ..Default::default() })));
        assert_eq!(begun_anew(&c.d)[1..], ["Claude Code twice did not take the recap of this chat, so it begins a new conversation, without a recap: it does not know what was said above. Write it the main points. The chat itself is intact."]);
        assert_eq!((naive(&c.d).iter().filter(|e| e["subtype"] == "recap_sent").count(), notes_of(&c.d).len(), refusals_of(&c.d).len()), (1, 0, 0));
        c.down().await;
        c.up(false).await;
        assert_eq!((c.started().as_str(), c.say("nine").await.ends_with("nine")), ("--resume", true));
        c.down().await;
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// The answer an edit goes back to stands before a compaction: Claude Code finds it no more, and refuses the start. The edited message is not lost
    /// with that process: another conversation begins by itself, and is told what stays of the chat.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_the_cli_cannot_go_back_for_is_answered_all_the_same() {
        let c = Stand::new(|_| String::new()).await;
        c.up(true).await;
        for t in ["one", "two", "three"] { c.say(t).await; }
        let record = std::fs::read_dir(c.root.join(".claude/projects")).unwrap().next().unwrap().unwrap().path().join(format!("{}.jsonl", c.s.meta.lock().unwrap().claude_id()));
        // (what the CLI has left of the talk behind the compaction)
        std::fs::write(&record, record_line("user", "summary of it", "s1", "/w", "x")).unwrap();
        let was = c.s.meta.lock().unwrap().provider_session_id.clone().unwrap();
        let seq = feed_of(&c.d, &["user"]).iter().find(|e| event_text(e) == "two").and_then(seq_of).unwrap();
        c.s.edit(seq, text("otherwise")).await.unwrap();
        wait("an answer", || feed_of(&c.d, &["result"]).len() == 2 && c.s.status() == Status::Idle).await;
        assert_eq!((&c.starts()[1..], heard(&c.d), feed_of(&c.d, &["result"])[1]["text"].as_str()), (&["--resume --resume-session-at".to_string(), "--session-id".into()][..], vec!["one".to_string(), "otherwise".into()], Some("otherwise")));
        let sent = naive(&c.d).into_iter().rfind(|e| e["subtype"] == "recap_sent").unwrap()["data"]["text"].as_str().unwrap().to_string();
        assert!(sent.ends_with(&format!("{}\nOwner: one\nAgent: one\n>>>", crate::retell::FENCE)), "{sent}");
        assert_eq!((c.s.meta.lock().unwrap().engine.clone().map(|e| *e), refusals_of(&c.d).len()), (Some(Engines { past: vec![Past { agent: "claude".into(), id: was }], ..Default::default() }), 0));
        c.down().await;
        let _ = std::fs::remove_dir_all(&c.root);
    }

    /// The usage journal is one for the workspace, and turns of several conversations end at the same moment (a gate that
    /// fell cuts every request at once). Each line goes into it whole: pieces of two lines never mix, and no turn is lost
    /// to the readers of the journal — the day's count of a bot, the core's ledger.
    #[test]
    fn turns_that_end_together_write_whole_lines_of_the_usage_journal() {
        let base = crate::journal::testkit::dir();
        let sessions: Vec<Arc<Session>> = (0..4).map(|_| {
            let meta = meta_of("codex");
            let d = base.join(&meta.id);
            std::fs::create_dir_all(&d).unwrap();
            crate::journal::testkit::write(&d, &[]);
            Session::load(d, meta).unwrap()
        }).collect();
        const TURNS: u64 = 300;
        let turn = json!({ "kind": "result", "subtype": "success", "is_error": false, "duration_ms": 1200, "num_turns": 1, "total_cost_usd": 0.0, "cost_source": "none", "text": "ready", "session_id": "th-1",
            "usage": { "input_tokens": 1000, "output_tokens": 500, "cache_read_input_tokens": 20_000, "cache_creation_input_tokens": 0 }, "model_usage": { "gpt-6.2-sol": { "inputTokens": 21_000, "outputTokens": 500, "cachedInputTokens": 20_000 } } });
        let threads: Vec<_> = sessions.iter().cloned().map(|s| { let turn = turn.clone(); std::thread::spawn(move || for _ in 0..TURNS { s.record_result(turn.clone()); }) }).collect();
        for t in threads { t.join().unwrap(); }
        let text = std::fs::read_to_string(base.join("usage.jsonl")).unwrap();
        let lines: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect();
        assert_eq!((text.lines().count() as u64, lines.len() as u64), (4 * TURNS, 4 * TURNS), "lines of the usage journal that do not read");
        for s in &sessions {
            let mut seqs: Vec<u64> = lines.iter().filter(|l| l["session"] == json!(s.id()) && l["usage"]["cache_read_input_tokens"] == 20_000 && l["agent"] == "codex").filter_map(|l| l["seq"].as_u64()).collect();
            seqs.sort();
            assert_eq!(seqs, (1..=TURNS).collect::<Vec<u64>>(), "every turn of a conversation has its line");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn what_the_journal_already_holds_is_told_from_the_disk_as_it_was_from_memory() {
        // a long conversation, and what a reconciliation may bring for it: lines the journal has (answers with their uuids,
        // tool results with their calls, the owner's messages read back with a uuid and the CLI's time) and lines it has not
        let long = numbered(conversation(10, 81), true);
        let mut parsed: Vec<Value> = long.iter().filter(|e| matches!(e["kind"].as_str(), Some("user") | Some("assistant") | Some("tool_result"))).step_by(3).enumerate().map(|(i, e)| {
            let mut e = e.clone();
            e.as_object_mut().unwrap().remove("seq");
            if e["kind"] == "user" { e["uuid"] = json!(format!("read-back-{i}")); e["ts"] = json!(e["ts"].as_u64().unwrap() + 1200); }
            e
        }).collect();
        parsed.extend([
            json!({ "kind": "user", "content": text("typed in the terminal afterwards"), "uuid": "new-u", "ts": 1_999_000_000_000u64 }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "new-call", "name": "Bash" }], "uuid": "new-a" }),
            json!({ "kind": "tool_result", "content": result("new-call"), "parent_tool_use_id": null }),
            json!({ "kind": "tool_result", "content": [result("toolu_00001")[0].clone(), result("new-call-2")[0].clone()] }),
            json!({ "kind": "user", "content": long.iter().find(|e| e["kind"] == "user").unwrap()["content"].clone(), "uuid": "same-words-a-day-later", "ts": 1_790_100_000_000u64 }),
        ]);
        // … and the cases of the tests above, word for word
        let restart: Vec<Value> = journal_after_a_restart()[..8].to_vec();
        let brought = vec![
            json!({ "kind": "user", "content": text("build the project"), "uuid": "u1", "ts": 1_002_500u64 }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "Bash" }], "uuid": "a1" }),
            json!({ "kind": "tool_result", "content": result("t1"), "parent_tool_use_id": null }),
            json!({ "kind": "assistant", "content": text("ready"), "uuid": "a2" }),
            json!({ "kind": "user", "content": text("and now the tests"), "uuid": "u2", "ts": 9_000_000u64 }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t2", "name": "Bash" }], "uuid": "a3" }),
            json!({ "kind": "tool_result", "content": result("t2"), "parent_tool_use_id": null }),
        ];
        let own: Vec<Value> = journal_with_the_clis_own_lines()[..10].to_vec();
        let of_own = vec![
            json!({ "kind": "user", "content": text("build the project"), "uuid": "u1", "ts": 1_002_100u64 }),
            json!({ "kind": "assistant", "content": text("No response requested."), "uuid": "a0", "model": "<synthetic>" }),
            json!({ "kind": "assistant", "content": text("assembling"), "uuid": "a1" }),
            json!({ "kind": "user", "content": text("/model opus"), "uuid": "c1", "ts": 1_006_500u64 }),
            json!({ "kind": "assistant", "content": text("Set model to opus"), "uuid": "c2", "local": true, "model": "<synthetic>" }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t9", "name": "Bash" }], "uuid": "a9" }),
            json!({ "kind": "tool_result", "content": result("t9"), "parent_tool_use_id": null }),
        ];
        let mut news = 0;
        for (journal, parsed) in [(long, parsed), (restart, brought), (own, of_own)] {
            // Codex: the journal stays on the disk as written (a Claude journal is cleaned at the start, and that is another test)
            let (s, d) = session_over(meta_of("codex"), &journal);
            for half in [false, true] {
                if half { for ev in conversation(1, 83) { s.emit(ev); } }
                let all = naive(&d);
                let fresh = not_yet_known_to(s.known().unwrap(), parsed.clone());
                assert_eq!(fresh, not_yet_known(&all, parsed.clone()));
                assert_eq!(news_of_own_run_to(s.known().unwrap(), parsed.clone()), news_of_own_run(&all, parsed.clone()));
                assert!(!fresh.is_empty() && fresh.len() < parsed.len());
                news += fresh.len();
                // and read a second time, with what was new now in the journal: nothing
                if half { for ev in fresh { s.emit(ev); } assert!(not_yet_known_to(s.known().unwrap(), parsed.clone()).is_empty()); }
            }
            clean(&d);
        }
        assert!(news > 10);
    }

    #[test]
    fn a_device_that_is_behind_gets_what_it_missed_in_steps_and_nothing_twice() {
        let (s, d) = session_over(meta_of("codex"), &numbered(conversation(80, 91), true));
        let top = naive(&d).iter().filter_map(seq_of).max().unwrap();
        for since in [0, 1, top / 2, top - 1, top, top + 3] {
            let all = naive(&d);
            // `attach` as it was: everything after `since`, at once
            let want: Vec<Value> = all.iter().filter(|e| e.get("seq").and_then(|s| s.as_u64()).unwrap_or(0) > since).cloned().collect();
            let (mut replay, mut rx) = s.attach(since);
            assert_eq!(replay.len(), want.len(), "the greeting says how much was missed after {since}");
            // what arrives after the attach is not part of what was missed: it comes over the subscription, once
            let live = s.emit(json!({ "kind": "status", "status": "working" }));
            let (mut got, mut steps) = (Vec::new(), 0);
            loop { let step = s.replay_next(&mut replay); if step.is_empty() { break } steps += 1; got.extend(step); }
            assert_eq!(got, want, "after {since}");
            assert_eq!(steps > 1, want.len() > 256, "after {since} — {} events in {steps} steps", want.len());
            assert_eq!((rx.try_recv().ok(), rx.try_recv().is_err()), (Some(live), true));
        }
        assert!(s.attach(0).0.len() > 600);
        // the file is rewritten by somebody else in the middle of a replay: the index is built anew and the replay goes on by
        // the numbers — after the last event handed out, nothing twice
        let (mut replay, _rx) = s.attach(0);
        let first = s.replay_next(&mut replay);
        let handed = seq_of(first.last().unwrap()).unwrap();
        let other = numbered(conversation(80, 93), false);
        std::fs::OpenOptions::new().write(true).truncate(true).open(d.join("events.jsonl")).unwrap().write_all(other.iter().map(|e| e.to_string() + "\n").collect::<String>().as_bytes()).unwrap();
        let mut rest = Vec::new();
        loop { let step = s.replay_next(&mut replay); if step.is_empty() { break } rest.extend(step); }
        assert_eq!(rest, naive(&d).into_iter().filter(|e| seq_of(e).unwrap() > handed && seq_of(e).unwrap() <= top + 6).collect::<Vec<_>>());
        // and every other reader answers from the file as it is now — what a restart would find
        assert_eq!(s.events_json(0, 5000, false).unwrap(), serde_json::to_vec(&naive(&d)).unwrap());
        assert_eq!(s.events_since(3, 2), after_in_memory(&naive(&d), 3, 2));
        clean(&d);
    }

    #[test]
    fn readers_get_whole_events_while_others_keep_arriving_and_the_journal_is_cut() {
        use std::sync::atomic::AtomicBool;
        let (s, d) = session_over(meta_of("codex"), &numbered(conversation(5, 121), false));
        let start = s.info().last_seq;
        let stop = Arc::new(AtomicBool::new(false));
        // events keep arriving — small ones, and every seventh of 8 KB …
        let writer = {
            let (s, stop) = (s.clone(), stop.clone());
            std::thread::spawn(move || {
                let (mut n, long) = (0u64, "y".repeat(8_000));
                while !stop.load(Ordering::Relaxed) && n < 1500 {
                    s.emit(json!({ "kind": "assistant", "content": [{ "type": "text", "text": if n % 7 == 0 { long.clone() } else { format!("event {n}") } }], "uuid": format!("w-{n}") }));
                    n += 1;
                }
                n
            })
        };
        // … while four devices keep asking: the last page, what they missed, a search
        let readers: Vec<_> = (0..4u64).map(|k| {
            let (s, stop) = (s.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut reads = 0u64;
                loop {
                    let done = stop.load(Ordering::Relaxed);
                    let top = s.info().last_seq;
                    let page = s.events_since(top.saturating_sub(40 + k * 100), 5000);
                    // whole events, in order, none missing between the first and the last, and at least up to the one the
                    // journal ended with when the page was asked for
                    assert!(page.windows(2).all(|w| seq_of(&w[1]) == Some(seq_of(&w[0]).unwrap() + 1)), "a page without gaps");
                    assert!(page.last().and_then(seq_of).unwrap_or(0) >= top);
                    let (mut replay, _rx) = s.attach(top.saturating_sub(300));
                    let mut got = 0;
                    loop { let step = s.replay_next(&mut replay); if step.is_empty() { break } got += step.len(); }
                    assert_eq!(got, replay.len(), "as many came as the greeting promised");
                    assert!(s.search(&["event".to_string()], 3).len() <= 3);
                    reads += 1;
                    if done { break }
                }
                reads
            })
        }).collect();
        let written = writer.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        let reads: u64 = readers.into_iter().map(|r| r.join().unwrap()).sum();
        assert!(written == 1500 && reads >= 4, "{written} events, {reads} reads");
        // not one read found anything in the file but whole lines where the index has them: the journal was never read
        // anew, and it holds what the file holds
        assert_eq!(s.journal.lock().unwrap().reloads(), 0);
        assert_eq!((s.events_since(0, usize::MAX), s.info().last_seq), (naive(&d), start + written));
        // the same with the journal cut under the readers (a message edit): whoever took a page before the cut reads it from
        // the file as it was, whoever comes after reads the new file — nobody reads a mixture, and nothing is read anew
        let stop = Arc::new(AtomicBool::new(false));
        let readers: Vec<_> = (0..4).map(|_| {
            let (s, stop) = (s.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut reads = 0u64;
                loop {
                    let done = stop.load(Ordering::Relaxed);
                    let page = s.events_since(0, usize::MAX);
                    assert!(page.windows(2).all(|w| seq_of(&w[0]).unwrap() < seq_of(&w[1]).unwrap()));
                    assert!(page.iter().all(|e| e["kind"].is_string()));
                    reads += 1;
                    if done { break }
                }
                reads
            })
        }).collect();
        let mut keep = start + written;
        for _ in 0..20 {
            keep = keep.saturating_sub(keep / 20 + 1);
            s.journal.lock().unwrap().truncate(&s.dir, keep).unwrap();
            for n in 0..20 { s.emit(json!({ "kind": "status", "status": if n % 2 == 0 { "working" } else { "idle" } })); }
        }
        stop.store(true, Ordering::Relaxed);
        let reads: u64 = readers.into_iter().map(|r| r.join().unwrap()).sum();
        assert!(reads >= 4, "{reads} reads");
        assert_eq!(s.journal.lock().unwrap().reloads(), 0);
        assert_eq!(s.events_since(0, usize::MAX), naive(&d));
        clean(&d);
    }

    /// A bot's message (`from_bot`) is the bot's in an export and in the retelling a new ACP session gets — not the
    /// owner's.
    #[test]
    fn a_bots_message_is_the_bots_in_an_export_and_a_retelling() {
        let events = numbered(vec![
            json!({ "kind": "user", "content": [{ "type": "text", "text": "Put the report together" }] }),
            json!({ "kind": "user", "content": [{ "type": "text", "text": "Message from the bot \"Owl\":\n\nhow are things?" }], "from_bot": { "id": "ffffffffffff", "name": "Owl" } }),
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "The report is ready" }] }),
        ], false);
        let (s, d) = session_over(meta_of("pi"), &events);
        let md = String::from_utf8(pieces(|sink| s.export_md_to(sink)).concat()).unwrap();
        assert!(md.contains("**Owner** · ") && md.contains("**Bot “Owl”** · ") && md.matches("**Owner**").count() == 1, "{md}");
        // the retelling is read by the engine: its labels are English, the export's — the owner's
        assert_eq!(crate::retell::talk(&s, crate::retell::RETOLD_MAX, None, "").unwrap(), ("Owner: Put the report together\nBot «Owl»: Message from the bot \"Owl\":\n\n  how are things?\nAgent: The report is ready".to_string(), 0));
        assert_eq!((user_label(&json!({ "from_bot": { "id": "x", "name": "" } })), user_label(&json!({}))), ("Bot".to_string(), "Owner".to_string()));
        assert_eq!((recap_label(&json!({ "from_bot": { "id": "x", "name": "" } })), recap_label(&json!({}))), ("Bot".to_string(), "Owner".to_string()));
        // an event of the system — a worker's report, a run of a job — is nobody's word, the owner's least of all
        assert_eq!(recap_label(&json!({ "bot_event": { "type": "worker_done", "worker": "w1" } })), "System event");
        clean(&d);
    }

    #[test]
    fn the_lookup_of_a_call_reads_the_journal_from_its_end() {
        let mut events = every_kind();
        events.extend(conversation(15, 101));
        let (s, d) = session_over(meta_of("pi"), &numbered(events, true));
        for ev in conversation(1, 103) { s.emit(ev); }
        let all = naive(&d);
        // `agy_allow_retry` as it was: the last answer that holds the call
        let call = |id: &str| -> Option<(String, Value)> {
            after_in_memory(&all, 0, usize::MAX).iter().rev().find_map(|e| {
                if e.get("kind").and_then(|k| k.as_str()) != Some("assistant") { return None }
                e.get("content").and_then(|c| c.as_array()).and_then(|a| a.iter().find(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_use") && b.get("id").and_then(|i| i.as_str()) == Some(id)))
                    .map(|b| (b.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), b.get("input").cloned().unwrap_or(json!({}))))
            })
        };
        for id in ["t1", "t2", "s1", "toolu_00001", "toolu_00007", "toolu_00031", "nope"] { assert_eq!(s.tool_call(id), call(id), "call {id}"); }
        assert!(s.tool_call("t2").is_some() && s.tool_call("s1").is_some() && s.tool_call("nope").is_none());
        clean(&d);
    }

    #[test]
    fn a_journal_brought_from_another_workspace_is_copied_file_to_file() {
        let root = crate::journal::testkit::dir();
        let m = Manager::open(root.join("sessions")).unwrap();
        let events = numbered(conversation(6, 111), true);
        let archive = root.join("unpacked");
        crate::journal::testkit::write(&{ std::fs::create_dir_all(&archive).unwrap(); archive.clone() }, &events);
        let meta = meta_of("codex");
        let s = m.import(meta.clone(), &archive.join("events.jsonl")).unwrap();
        assert_eq!(std::fs::read(root.join("sessions").join(&meta.id).join("events.jsonl")).unwrap(), std::fs::read(archive.join("events.jsonl")).unwrap());
        assert_eq!((s.events_since(0, usize::MAX), s.info().last_seq), (naive(&archive), events.last().and_then(seq_of).unwrap()));
        assert!(m.import(meta, &archive.join("events.jsonl")).is_err(), "the same chat a second time");
        // an archive without a journal gives an empty one, as before
        let bare = m.import(meta_of("codex"), &archive.join("no-such-file")).unwrap();
        assert_eq!((bare.events_since(0, 10).len(), bare.info().last_seq, s.journal_size().0), (0, 0, events.len()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation of the retired Gemini CLI: listed, read, searched and exported from its journal as before; nothing
    /// runs it — a start, a resume, a message, a queue, a fork, an edit, a setting and a terminal are refused with the one
    /// text before anything is written, the resume after a restart passes it by without a word, and a new conversation on
    /// the engine is refused as well.
    #[tokio::test]
    async fn a_retired_engines_conversation_is_read_and_never_run() {
        let root = crate::journal::testkit::dir();
        let sessions = root.join("sessions");
        let mut meta = meta_of("gemini");
        meta.title = "Retro of the release".into(); meta.provider_session_id = Some("acp-session-1".into()); meta.model = Some("gemini-3.8-flash-high".into()); meta.permission_mode = Some("yolo".into());
        let now = now_ms();
        let events = numbered(vec![
            json!({ "kind": "init", "protocol": "acp", "provider": "gemini", "ts": now - 9000 }),
            json!({ "kind": "user", "content": [{ "type": "text", "text": "Put together a retro of the release" }], "ts": now - 8000 }),
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "The retro is ready: three items" }], "ts": now - 7000 }),
            json!({ "kind": "result", "subtype": "success", "is_error": false, "num_turns": 1, "usage": { "input_tokens": 1200, "output_tokens": 80 }, "text": "The retro is ready: three items", "ts": now - 6000 }),
            // the conversation was alive when agentd stopped: the resume after a restart would pick it up
            json!({ "kind": "status", "status": "idle", "ts": now - 5000 }),
        ], false);
        let d = sessions.join(&meta.id);
        std::fs::create_dir_all(&d).unwrap();
        crate::journal::testkit::write(&d, &events);
        std::fs::write(d.join("meta.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        let m = Manager::open(sessions.clone()).unwrap();
        let s = m.get(&meta.id).expect("the record loads");
        let file = || std::fs::read(d.join("events.jsonl")).unwrap();
        let before = file();
        let refusal = "The Gemini CLI engine has been retired: this chat can be read and exported, but not continued. Start a new chat on another engine.";
        // read as any conversation
        let i = m.list().into_iter().find(|i| i.meta.id == meta.id).unwrap();
        assert_eq!((i.meta.agent.as_str(), i.status, i.alive, i.usage.turns, i.last_seq), ("gemini", Status::Exited, false, 1, 5));
        assert_eq!(s.search(&["retro".to_string()], 10).len(), 3, "the title and both messages");
        let md = String::from_utf8(pieces(|sink| s.export_md_to(sink)).concat()).unwrap();
        assert!(md.starts_with("# Retro of the release\n") && md.contains("- Engine: Gemini CLI · gemini-3.8-flash-high") && md.contains("The retro is ready: three items"), "{md}");
        let js: Value = serde_json::from_slice(&pieces(|sink| s.export_json_to(sink)).concat()).unwrap();
        assert_eq!((js["events"].as_array().unwrap().len(), js["session"]["agent"].as_str()), (5, Some("gemini")));
        assert!(s.transcript_path().is_none(), "no provider journal is looked for");
        // the app is told there is nothing to choose
        let caps = s.caps();
        assert_eq!((caps["protocol"].as_str(), caps["retired"].as_str()), (Some("retired"), Some(refusal)));
        assert!(caps["models"].as_array().unwrap().is_empty() && caps["modes"].as_array().unwrap().is_empty() && caps["features"]["fork"] == json!(false));
        // nothing runs it
        let said = |r: Result<Value>| r.err().map(|e| e.to_string());
        assert_eq!(said(s.prompt(json!("one more item")).await).as_deref(), Some(refusal));
        assert_eq!(s.spawn(true).await.err().map(|e| e.to_string()).as_deref(), Some(refusal));
        assert_eq!(m.create(CreateOpts { resume: Some(meta.id.clone()), note: Some("a note".into()), ..Default::default() }).await.err().map(|e| e.to_string()).as_deref(), Some(refusal));
        assert_eq!(m.create(CreateOpts { resume: Some(meta.id.clone()), reassign: true, account: Some("claude-1".into()), retry_last: true, ..Default::default() }).await.err().map(|e| e.to_string()).as_deref(), Some(refusal));
        assert_eq!(m.fork(&meta.id, None, None).await.err().map(|e| e.to_string()).as_deref(), Some(refusal));
        assert_eq!(said(s.edit(2, json!([{ "type": "text", "text": "otherwise" }])).await).as_deref(), Some(refusal));
        assert_eq!(said(s.set_model(Some("gemini-3.1-pro".into()), None).await).as_deref(), Some(refusal));
        assert_eq!(said(s.set_permission_mode("default").await).as_deref(), Some(refusal));
        assert_eq!(said(s.set_effort(Some("high".into())).await).as_deref(), Some(refusal));
        assert_eq!(s.tui_command(false).await.err().map(|e| e.to_string()).as_deref(), Some(refusal));
        assert_eq!(m.refusal(&CreateOpts { resume: Some(meta.id.clone()), ..Default::default() }).as_deref(), Some(refusal));
        // the resume after a restart passes it by: no note, no error, no start
        assert_eq!(m.resume_live().await, 0);
        assert!(!s.alive() && s.info().meta.account.is_none() && s.info().meta.model.as_deref() == Some("gemini-3.8-flash-high"));
        assert_eq!(file(), before, "not a line was added to the journal");
        // a new conversation on the engine is refused before a record is made
        let n = m.list().len();
        assert_eq!(m.create(CreateOpts { agent: Some("gemini".into()), cwd: Some(root.to_string_lossy().into_owned()), ..Default::default() }).await.err().map(|e| e.to_string()).as_deref(), Some(refusal));
        assert_eq!((m.list().len(), std::fs::read_dir(&sessions).unwrap().flatten().filter(|e| e.path().is_dir()).count()), (n, 1));
        // the engines of the catalog are not touched by it
        assert!(m.refusal(&CreateOpts { agent: Some("antigravity".into()), ..Default::default() }).is_none() && m.refusal(&CreateOpts::default()).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- the queue in a list: summaries, not the queued texts and images (the core refuses a list over 8 MiB whole) ----

    #[test]
    fn queue_summary_cuts_texts_and_drops_blocks() {
        let image = json!([{ "type": "text", "text": "what is in the screenshot?" }, { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "A".repeat(100_000) } }]);
        let items = vec![
            json!({ "id": "q1", "ts": 1, "content": "x".repeat(500) }),
            json!({ "id": "q2", "ts": 2, "content": image }),
            json!({ "id": "q3", "ts": 3, "content": "short", "first": true, "note": null, "from_bot": { "id": "ffffffffffff", "name": "Owl" }, "bot_event": { "type": "worker_done", "worker": "w" }, "tags": ["a"] }),
            json!({ "id": "q4", "ts": 4, "content": [] }),
            json!({ "id": "q5", "ts": 5, "content": null }),
            json!("not an item"),
        ];
        let s = queue_summary(&items);
        assert_eq!(s.len(), 5, "an item that is not an object is left out");
        assert_eq!(s[0], json!({ "id": "q1", "ts": 1, "content": "x".repeat(QUEUE_TEXT_MAX), "cut": true }));
        assert_eq!(s[1], json!({ "id": "q2", "ts": 2, "content": [], "cut": true }));
        // the scalars and the bot's name stay, another object or array is left out, nothing was shortened
        assert_eq!(s[2], json!({ "id": "q3", "ts": 3, "content": "short", "first": true, "note": null, "from_bot": { "id": "ffffffffffff", "name": "Owl" } }));
        assert_eq!(s[3], json!({ "id": "q4", "ts": 4, "content": [] }), "an empty array is no cut");
        assert_eq!(s[4], json!({ "id": "q5", "ts": 5, "content": [], "cut": true }));
        // the owner's answer to the bot's question keeps what a view shows of it (botitems.rs `Owed::mark`)
        let mark = json!({ "n": 3, "ask": 7, "option": 1, "label": "US", "title": "Pick the region", "question": "EU or US?" });
        assert_eq!(queue_summary(&[json!({ "id": "q6", "ts": 6, "content": "The owner answered", "qid": "ans:e1:8", "item_answer": mark })])[0], json!({ "id": "q6", "ts": 6, "content": "The owner answered", "qid": "ans:e1:8", "item_answer": mark }));
        // a summary of a summary is the same: what the core takes in again stays as it is
        assert_eq!(queue_summary(&s), s);
        // a long queue: its first QUEUE_SUMMARY_MAX
        let many: Vec<Value> = (0..500).map(|i| json!({ "id": format!("q{i}"), "content": "ok" })).collect();
        let s = queue_summary(&many);
        assert_eq!((s.len(), s[0]["id"].as_str(), s[QUEUE_SUMMARY_MAX - 1]["id"].as_str()), (QUEUE_SUMMARY_MAX, Some("q0"), Some("q49")));
    }

    #[test]
    fn queue_summary_cuts_a_text_at_a_character() {
        // one ASCII byte, then two- and four-byte characters: the 200th character ends off any byte count a byte cut would take
        let text = format!("a{}", "éü😀".repeat(100));
        let s = queue_summary(&[json!({ "id": "q", "content": text })]);
        let head = s[0]["content"].as_str().unwrap();
        assert_eq!((head.chars().count(), s[0]["cut"].as_bool()), (QUEUE_TEXT_MAX, Some(true)));
        assert!(text.starts_with(head));
        // exactly QUEUE_TEXT_MAX characters is no cut
        let whole: String = text.chars().take(QUEUE_TEXT_MAX).collect();
        assert_eq!(queue_summary(&[json!({ "id": "q", "content": whole })])[0], json!({ "id": "q", "content": whole }));
    }

    /// The list and the hub's snapshot frames take the list form (`Manager::list`): a queued 1 MiB image and a 1 MiB text
    /// make a few KiB of a conversation there, while the answer for the conversation alone still carries them whole; a long
    /// queue is cut to `QUEUE_SUMMARY_MAX` summaries with its length beside them.
    #[test]
    fn a_list_carries_queue_summaries_and_one_conversation_the_whole_queue() {
        let root = crate::journal::testkit::dir();
        let sessions = root.join("sessions");
        let meta = meta_of("claude");
        let d = sessions.join(&meta.id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("meta.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        let m = Manager::open(sessions).unwrap();
        let s = m.get(&meta.id).unwrap();
        let image = json!([{ "type": "text", "text": "what is in the screenshot?" }, { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "A".repeat(1 << 20) } }]);
        let text = "é".repeat(1 << 19);
        s.queue_push(image.clone());
        s.queue_push(json!(text));
        let size = |i: &Info| serde_json::to_string(i).unwrap().len();
        let listed = m.list().remove(0);
        assert!(size(&listed) < 4 << 10, "the list form is {} bytes", size(&listed));
        assert_eq!((listed.queued.len(), &listed.queued[0]["content"], &listed.queued[0]["cut"]), (2, &json!([]), &json!(true)));
        assert_eq!((listed.queued[1]["content"].as_str().map(|t| t.chars().count()), &listed.queued[1]["cut"]), (Some(QUEUE_TEXT_MAX), &json!(true)));
        assert!(serde_json::to_value(&listed).unwrap().get("queued_total").is_none(), "a queue its summaries hold whole has no total");
        // the conversation alone: the whole queue
        let whole = s.info();
        assert_eq!((&whole.queued[0]["content"], &whole.queued[1]["content"]), (&image, &json!(text)));
        assert!(size(&whole) > 2 << 20);
        // a long queue: QUEUE_SUMMARY_MAX summaries and the length beside them; the conversation alone — all of it, no total.
        // (Ten more than the summaries, not hundreds, and the two large messages out first: the queue's file is written
        // whole and synced at every change, and hundreds of such writes are seconds of the suite)
        for q in s.info().queued { assert!(s.queue_remove(q["id"].as_str().unwrap())); }
        let long = QUEUE_SUMMARY_MAX + 10;
        for i in 0..long { s.queue_push(json!(format!("message {i}"))); }
        let listed = serde_json::to_value(m.list().remove(0)).unwrap();
        assert_eq!((listed["queued"].as_array().unwrap().len(), listed["queued_total"].as_u64()), (QUEUE_SUMMARY_MAX, Some(long as u64)));
        let whole = serde_json::to_value(s.info()).unwrap();
        assert_eq!((whole["queued"].as_array().unwrap().len(), whole.get("queued_total")), (long, None));
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- the queue on the disk and what becomes of a message handed over ----

    /// A conversation as `Manager::open` finds it in `root/sessions`: its record and its journal.
    fn on_disk(root: &std::path::Path, meta: &Meta, events: &[Value]) -> PathBuf {
        let d = root.join("sessions").join(&meta.id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("meta.json"), serde_json::to_vec(meta).unwrap()).unwrap();
        crate::journal::testkit::write(&d, events);
        d
    }
    /// The workspace opened anew on the same disk — what a restart of agentd does —, and the conversation in it.
    fn reopen(root: &std::path::Path, id: &str) -> (Manager, Arc<Session>) { let m = Manager::open(root.join("sessions")).unwrap(); let s = m.get(id).unwrap(); (m, s) }
    /// The queue's file as it is on the disk; None — there is none.
    fn queue_file(d: &std::path::Path) -> Option<Value> { std::fs::read(d.join(QUEUE_FILE)).ok().map(|b| serde_json::from_slice(&b).unwrap()) }
    /// The words of what waits in a conversation's queue, in its order.
    fn waiting(s: &Session) -> Vec<String> { s.info().queued.iter().map(|i| i["content"].as_str().map(str::to_string).unwrap_or_else(|| i["content"][0]["text"].as_str().unwrap_or("").to_string())).collect() }
    /// The events of a conversation's journal of these kinds, in order.
    fn feed_of(d: &PathBuf, kinds: &[&str]) -> Vec<Value> { naive(d).into_iter().filter(|e| kinds.contains(&e["kind"].as_str().unwrap_or(""))).collect() }
    /// The notes of the feed (`agent_note`), their words.
    fn notes_of(d: &PathBuf) -> Vec<Value> { naive(d).into_iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"].clone()).collect() }
    /// How many times the feed has said a message went to the engine (`unqueued … sent`), and that one is back in the queue
    /// (`queued … again`): each is said once the queue's file has it.
    fn sent_and_back(d: &PathBuf) -> (usize, usize) { (feed_of(d, &["unqueued"]).iter().filter(|e| e["sent"] == true).count(), feed_of(d, &["queued"]).iter().filter(|e| e["again"] == true).count()) }
    /// Waits (up to 4 s) for what a task of the session does.
    async fn until(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } tokio::time::sleep(std::time::Duration::from_millis(10)).await; } panic!("not in 30 s: {what}"); }
    /// A Codex conversation at rest with a thread, whose engine is the test: what the session writes to it comes out of
    /// the lines.
    async fn codex_at_rest() -> (Arc<Session>, PathBuf, tokio::process::Child, tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) {
        let (s, d) = session_over(meta_of("codex"), &[]);
        let mut engine = s.capture_input().await;
        let lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        s.codex.lock().unwrap().thread_id = Some("th-1".into());
        s.set_status(Status::Idle);
        (s, d, engine, lines)
    }
    /// The next request the session wrote to its engine.
    async fn request(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) -> Value {
        loop {
            let l = tokio::time::timeout(std::time::Duration::from_secs(10), lines.next_line()).await.expect("nothing written in 10 s").unwrap().expect("the input is closed");
            let v: Value = serde_json::from_str(&l).unwrap();
            if v.get("id").is_some() { return v }
        }
    }
    /// Nothing more is written to the engine for a while.
    async fn nothing_more(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) { assert!(tokio::time::timeout(std::time::Duration::from_millis(250), lines.next_line()).await.is_err(), "the message was handed over again at once"); }

    // ---- DeepSeek Harness (dsh.rs): its ACP server, answered here as its source says it answers ----

    const DSH_SID: &str = "5d7e0a51-0000-4000-8000-00000000d5e1";
    /// What `initialize` of `dsh --profile acp` answers (packages/acp/acp/src/index.ts of 0.3.0-rc.4): no `loadSession`.
    fn dsh_initialized() -> Value {
        json!({ "result": { "protocolVersion": 1, "agentInfo": { "name": "deepseek-harness-acp", "version": "0.0.1" }, "authMethods": [],
            "agentCapabilities": { "mcpCapabilities": { "http": true }, "promptCapabilities": { "image": false, "audio": false, "embeddedContext": false }, "sessionCapabilities": { "close": {}, "list": {}, "resume": {} } } } })
    }
    /// The harness's session options (src/model-control.ts): models in groups by route, each a JSON pair; the effort of a
    /// model that has levels.
    fn dsh_options(route: &str, models: &[(&str, &str)], current: &str, effort: Option<&str>) -> Value {
        let pair = |m: &str| serde_json::to_string(&json!([route, m])).unwrap();
        let mut o = vec![json!({ "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": pair(current),
            "options": [{ "group": route, "name": route, "options": models.iter().map(|(id, name)| json!({ "value": pair(id), "name": name })).collect::<Vec<_>>() }] })];
        if let Some(e) = effort { o.push(json!({ "id": "reasoning_effort", "name": "Reasoning effort", "category": "thought_level", "type": "select", "currentValue": e,
            "options": [{ "value": "off", "name": "Off" }, { "value": "low", "name": "Low" }, { "value": "high", "name": "High", "description": "Thinks before it answers" }, { "value": "max", "name": "Max" }] })); }
        Value::Array(o)
    }
    /// A DeepSeek Harness conversation whose engine is the test, with a home of its own: (session, its directory, the home,
    /// the engine, what the session writes to it).
    async fn dsh_session(mut meta: Meta, env: &[(&str, &str)]) -> (Arc<Session>, PathBuf, PathBuf, tokio::process::Child, tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) {
        meta.env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let home = crate::journal::testkit::dir();
        let (s, d) = session_over(meta, &[]);
        s.set_user_home(Some(home.clone()));
        let mut engine = s.capture_input().await;
        let lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        s.set_status(Status::Starting);
        (s, d, home, engine, lines)
    }
    async fn dsh_answer(s: &Arc<Session>, req: &Value, mut reply: Value) { reply["id"] = req["id"].clone(); s.acp_on_message(reply).await }

    /// A conversation the harness had is brought back with `session/resume` — it has no `session/load` — and nothing of its
    /// history is asked for again; its models come in groups, as JSON pairs, and are kept as `route/model`; the effort of
    /// the record is set by the harness's own option, and a model is changed by the pair the harness listed.
    #[tokio::test]
    async fn deepseek_harness_is_resumed_and_set_by_its_own_options() {
        let models = [("deepseek-flash", "DeepSeek-V4.1-Flash"), ("deepseek-v4-pro", "DeepSeek-V4-Pro")];
        let mut meta = meta_of("dsh");
        meta.model = Some("deepseek-official/deepseek-flash".into());
        meta.provider_session_id = Some(DSH_SID.into());
        meta.effort = Some("max".into());
        let (s, d, home, engine, mut lines) = dsh_session(meta, &[("DEEPSEEK_API_KEY", "sk-test")]).await;
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(true).await } });
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "initialize");
        dsh_answer(&s, &r, dsh_initialized()).await;
        let r = request(&mut lines).await;
        assert_eq!((r["method"].as_str(), r["params"]["sessionId"].as_str(), r["params"]["cwd"].as_str(), r["params"]["mcpServers"].is_array()), (Some("session/resume"), Some(DSH_SID), Some("/"), true));
        dsh_answer(&s, &r, json!({ "result": { "configOptions": dsh_options("deepseek-official", &models, "deepseek-flash", Some("high")) } })).await;
        // the record says `max`, the session came back on `high`
        let r = request(&mut lines).await;
        assert_eq!((r["method"].as_str(), r["params"]["configId"].as_str(), r["params"]["value"].as_str()), (Some("session/set_config_option"), Some("reasoning_effort"), Some("max")));
        dsh_answer(&s, &r, json!({ "result": { "configOptions": dsh_options("deepseek-official", &models, "deepseek-flash", Some("max")) } })).await;
        t.await.unwrap().unwrap();
        let init = feed_of(&d, &["init"]).pop().unwrap();
        assert_eq!((init["model"].as_str(), init["session_id"].as_str(), init["route"].as_str(), init["permission_mode"].as_str(), init["loaded"].as_bool()), (Some("deepseek-official/deepseek-flash"), Some(DSH_SID), Some("own"), Some("default"), Some(true)));
        assert!(feed_of(&d, &["system"]).iter().all(|e| e["subtype"] != "thread_restarted" && e["subtype"] != "recap_sent"), "its own conversation, not a new one with a retelling");
        let caps = s.caps();
        assert_eq!(caps["models"], json!([{ "value": "deepseek-official/deepseek-flash", "label": "DeepSeek-V4.1-Flash", "description": null, "default": true }, { "value": "deepseek-official/deepseek-v4-pro", "label": "DeepSeek-V4-Pro", "description": null, "default": false }]));
        assert_eq!((caps["efforts"].clone(), caps["effort"].as_str(), caps["effort_hints"]["high"].as_str(), caps["features"]["effort"].as_bool(), caps["features"]["commands"].as_bool()), (json!(["off", "low", "high", "max"]), Some("max"), Some("Thinks before it answers"), Some(true), Some(false)));
        assert_eq!((caps["modes"].clone(), caps["current_mode"].as_str(), caps["mode_options"][1]["id"].as_str()), (json!(["default", "bypassPermissions"]), Some("default"), Some("bypassPermissions")));
        // another model: asked for as the product names it, sent as the pair the harness listed
        let set = tokio::spawn({ let s = s.clone(); async move { s.set_model(Some("deepseek-official/deepseek-v4-pro".into()), None).await } });
        let r = request(&mut lines).await;
        assert_eq!((r["method"].as_str(), r["params"]["configId"].as_str(), r["params"]["value"].as_str()), (Some("session/set_config_option"), Some("model"), Some(r#"["deepseek-official","deepseek-v4-pro"]"#)));
        dsh_answer(&s, &r, json!({ "result": { "configOptions": dsh_options("deepseek-official", &models, "deepseek-v4-pro", Some("max")) } })).await;
        assert_eq!(set.await.unwrap().unwrap()["model"], "deepseek-official/deepseek-v4-pro");
        assert_eq!((s.caps()["model"].as_str(), s.meta.lock().unwrap().model.as_deref()), (Some("deepseek-official/deepseek-v4-pro"), Some("deepseek-official/deepseek-v4-pro")));
        // an effort the model does not have is refused here, before the harness is asked
        assert!(s.set_effort(Some("xhigh".into())).await.unwrap_err().to_string().contains("no effort level “xhigh”"));
        // "auto": no level of the harness's stands for "the model's own", and what a session starts on is not known of one brought back — left as it is
        assert_eq!(s.set_effort(None).await.unwrap()["applied"], "none");
        nothing_more(&mut lines).await;
        drop(engine);
        for x in [d.parent().unwrap().to_path_buf(), home] { let _ = std::fs::remove_dir_all(x); }
    }

    /// A session of the harness that cannot be brought back is made anew and given the retelling, as any ACP engine's; one
    /// whose file is still held by the process before it is waited for. A server the harness names as the one that broke
    /// the start is left out, and the session asked for again.
    #[tokio::test]
    async fn deepseek_harness_start_gets_past_a_held_session_and_a_broken_server() {
        let mut meta = meta_of("dsh");
        meta.model = None;
        meta.provider_session_id = Some(DSH_SID.into());
        let (s, d, home, engine, mut lines) = dsh_session(meta, &[("OPENAI_BASE_URL", "http://llm.gate/v1"), ("OPENAI_API_KEY", "gate-key")]).await;
        s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "Put the report together" }] }));
        let gate = [("claude-sonnet-5-5", "claude-sonnet-5-5")];
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(true).await } });
        let r = request(&mut lines).await;
        dsh_answer(&s, &r, dsh_initialized()).await;
        // held by the process on its way out: asked again, and then it is not there at all
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "session/resume");
        // (the answers below are the harness's own, as it gave them in a probe: the words are in `data.details`)
        dsh_answer(&s, &r, json!({ "error": { "code": -32603, "message": "Internal error", "data": { "details": format!("session \"{DSH_SID}\" is already owned by an active write handle") } } })).await;
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "session/resume", "waited for, not replaced");
        dsh_answer(&s, &r, json!({ "error": { "code": -32602, "message": format!("Invalid params: session is not resumable: {DSH_SID}") } })).await;
        let r = request(&mut lines).await;
        assert_eq!((r["method"].as_str(), r["params"]["cwd"].as_str(), r["params"].get("sessionId")), (Some("session/new"), Some("/"), None));
        dsh_answer(&s, &r, json!({ "result": { "sessionId": "5d7e0a51-0000-4000-8000-00000000d5e2", "configOptions": dsh_options("agentverse-gate", &gate, "claude-sonnet-5-5", None) } })).await;
        t.await.unwrap().unwrap();
        let init = feed_of(&d, &["init"]).pop().unwrap();
        assert_eq!((init["model"].as_str(), init["route"].as_str(), init["loaded"].as_bool(), init["session_id"].as_str()), (Some("agentverse-gate/claude-sonnet-5-5"), Some("gate"), Some(false), Some("5d7e0a51-0000-4000-8000-00000000d5e2")));
        assert!(feed_of(&d, &["system"]).iter().any(|e| e["subtype"] == "thread_restarted"));
        // through the gate: the gate's models without the prefix in their labels, no levels of effort for a model that names none
        let caps = s.caps();
        assert_eq!((caps["models"].clone(), caps["efforts"].clone(), caps["features"]["effort"].as_bool()), (json!([{ "value": "agentverse-gate/claude-sonnet-5-5", "label": "claude-sonnet-5-5", "description": null, "default": true }]), json!([]), Some(false)));
        // a server that broke the start is left out, by the name the harness gave
        let mut servers = vec![json!({ "name": "jira", "command": "/usr/bin/jira-mcp", "args": [], "env": [] }), json!({ "type": "http", "name": "docs", "url": "https://mcp.example/x", "headers": [] })];
        let open = { let s = s.clone(); tokio::spawn(async move { let r = s.acp_open("session/new", json!({ "cwd": "/" }), &mut servers, 10).await; (r, servers) }) };
        let r = request(&mut lines).await;
        assert_eq!(r["params"]["mcpServers"].as_array().unwrap().len(), 2);
        dsh_answer(&s, &r, json!({ "error": { "code": -32603, "message": "Internal error", "data": { "details": "mcp-client(jira): initial connection or tool synchronization failed" } } })).await;
        let r = request(&mut lines).await;
        assert_eq!(r["params"]["mcpServers"], json!([{ "type": "http", "name": "docs", "url": "https://mcp.example/x", "headers": [] }]));
        dsh_answer(&s, &r, json!({ "result": { "sessionId": "x" } })).await;
        let (r, left) = open.await.unwrap();
        assert!(r.is_ok() && left.len() == 1);
        assert!(notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("MCP server “jira” did not start")));
        drop(engine);
        for x in [d.parent().unwrap().to_path_buf(), home] { let _ = std::fs::remove_dir_all(x); }
    }

    /// A picture is offered for a message to the harness only once it said it takes one: through the gate it says no (a
    /// message with a picture it turns down whole), and before it was asked there is nothing to offer. What it said stays
    /// with the conversation. An ACP agent that said nothing is offered pictures as before; one that said no is not.
    #[tokio::test]
    async fn deepseek_harness_is_offered_no_picture_it_does_not_take() {
        let gate = [("claude-sonnet-5-5", "claude-sonnet-5-5")];
        let mut meta = meta_of("dsh");
        meta.model = Some("agentverse-gate/claude-sonnet-5-5".into());
        meta.provider_session_id = None;
        let (s, d, home, engine, mut lines) = dsh_session(meta, &[("OPENAI_BASE_URL", "http://llm.gate/v1"), ("OPENAI_API_KEY", "gate-key")]).await;
        let offered = |s: &Arc<Session>| s.caps()["features"]["images"].clone();
        let kept = |d: &PathBuf| std::fs::read(d.join("acp.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map(|v| v["images"].clone()).unwrap_or(Value::Null);
        assert_eq!(offered(&s), json!(false), "not asked yet");
        // through the gate: `image: false`, as the harness answered in a probe
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(false).await } });
        let r = request(&mut lines).await;
        dsh_answer(&s, &r, dsh_initialized()).await;
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "session/new");
        dsh_answer(&s, &r, json!({ "result": { "sessionId": DSH_SID, "configOptions": dsh_options("agentverse-gate", &gate, "claude-sonnet-5-5", None) } })).await;
        t.await.unwrap().unwrap();
        assert_eq!((offered(&s), kept(&d)), (json!(false), json!(false)));
        // a start on a route that declares pictures: the harness says so, and the clip is there
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(true).await } });
        let r = request(&mut lines).await;
        let mut said = dsh_initialized();
        said["result"]["agentCapabilities"]["promptCapabilities"]["image"] = json!(true);
        dsh_answer(&s, &r, said).await;
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "session/resume");
        dsh_answer(&s, &r, json!({ "result": { "configOptions": dsh_options("agentverse-gate", &gate, "claude-sonnet-5-5", None) } })).await;
        t.await.unwrap().unwrap();
        assert_eq!((offered(&s), kept(&d)), (json!(true), json!(true)));
        // … and a process of the adapter that never asked reads it from what the last one kept
        *s.acp.lock().unwrap() = Default::default();
        assert_eq!(offered(&s), json!(true));
        drop(engine);
        for x in [d.parent().unwrap().to_path_buf(), home] { let _ = std::fs::remove_dir_all(x); }
        // another ACP agent: silence is no refusal, a no is
        let (p, pd) = session_over(meta_of("pi"), &[]);
        assert_eq!(offered(&p), json!(true));
        p.acp.lock().unwrap().images = Some(false);
        assert_eq!(offered(&p), json!(false));
        let _ = std::fs::remove_dir_all(pd.parent().unwrap());
        // the engines of other protocols do not name it: the app offers the clip as it did
        let (c, cd) = session_over(meta_of("claude"), &[]);
        assert!(c.caps()["features"].get("images").is_none());
        let _ = std::fs::remove_dir_all(cd.parent().unwrap());
        assert_eq!((crate::acp::images_taken(true, None), crate::acp::images_taken(true, Some(true)), crate::acp::images_taken(false, None), crate::acp::images_taken(false, Some(false))), (false, true, true, false));
    }

    /// The harness asks for a way out of its sandbox by a request that names the call and nothing else: the card shows the
    /// call as it was made; "ask" leaves it to the owner, "without asking" is the adapter's own yes — said in the feed —, a
    /// conversation nobody answers for gets a no. A turn's tokens are read from the harness's session file, and what it
    /// says of a missing key comes with the word of where a key is given.
    #[tokio::test]
    async fn deepseek_harness_turn_asks_by_the_mode_and_is_counted_from_its_file() {
        let mut meta = meta_of("dsh");
        meta.model = Some("agentverse-gate/claude-sonnet-5-5".into());
        meta.provider_session_id = None;
        let (s, d, home, engine, mut lines) = dsh_session(meta, &[("OPENAI_BASE_URL", "http://llm.gate/v1"), ("OPENAI_API_KEY", "gate-key")]).await;
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(false).await } });
        let r = request(&mut lines).await;
        dsh_answer(&s, &r, dsh_initialized()).await;
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "session/new");
        // (the harness writes the session's header before it answers)
        let log = home.join(".cloudos/dsh/sessions/--tmp--").join(DSH_SID).join("session.v4.jsonl");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        let append = |lines: &[Value]| { use std::io::Write; let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap(); for l in lines { writeln!(f, "{l}").unwrap(); } };
        append(&[json!({ "type": "session", "version": 4, "id": DSH_SID, "createdAt": 1, "cwd": "/", "isSeeded": false, "delegationDepth": 0 })]);
        dsh_answer(&s, &r, json!({ "result": { "sessionId": DSH_SID, "configOptions": dsh_options("agentverse-gate", &[("claude-sonnet-5-5", "claude-sonnet-5-5")], "claude-sonnet-5-5", None) } })).await;
        t.await.unwrap().unwrap();
        assert_eq!(s.status(), Status::Idle);
        let update = |u: Value| json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": DSH_SID, "update": u } });
        let ask = |id: u64, call: &str| json!({ "jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": { "sessionId": DSH_SID, "toolCall": { "toolCallId": call },
            "options": [{ "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" }, { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" }] } });
        let sent = tokio::spawn({ let s = s.clone(); async move { s.prompt(json!("install the dependencies")).await } });
        let turn = request(&mut lines).await;
        assert_eq!((turn["method"].as_str(), turn["params"]["sessionId"].as_str(), turn["params"]["prompt"][0]["text"].as_str()), (Some("session/prompt"), Some(DSH_SID), Some("install the dependencies")));
        sent.await.unwrap().unwrap();
        // "ask": the call is `other` titled by the tool's name — a Bash card —, and the request for it is the owner's
        let call = |id: &str| update(json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": "bash", "kind": "other", "status": "in_progress", "rawInput": { "command": "npm install -g typescript", "sandbox_permissions": "danger-full-access", "justification": "A global install writes outside the workspace." } }));
        s.acp_on_message(call("c1")).await;
        s.acp_on_message(ask(41, "c1")).await;
        let asked = feed_of(&d, &["permission_request"]).pop().unwrap();
        assert_eq!((asked["tool_name"].as_str(), asked["input"]["command"].as_str(), asked["input"]["justification"].as_str(), s.status()), (Some("Bash"), Some("npm install -g typescript"), Some("A global install writes outside the workspace."), Status::Waiting));
        // the card says what is asked for, in the platform's words, and why, in the agent's
        assert!(asked["title"].as_str().unwrap().starts_with("Leaving the sandbox") && asked["decision_reason"] == "The agent's explanation: A global install writes outside the workspace.", "{} / {}", asked["title"], asked["decision_reason"]);
        // … and so does the record that waits for him
        let waits = records(&s).pop().unwrap();
        assert_eq!((waits["title"].clone(), waits["reason"].clone(), waits["input"].clone(), waits.get("cut")), (asked["title"].clone(), asked["decision_reason"].clone(), asked["input"].clone(), None));
        let used = feed_of(&d, &["assistant"]).into_iter().find(|e| e["content"][0]["type"] == "tool_use").unwrap();
        assert_eq!((used["content"][0]["name"].as_str(), used["content"][0]["input"]["command"].as_str()), (Some("Bash"), Some("npm install -g typescript")));
        s.answer(asked["request_id"].as_str().unwrap(), "allow", None, None, None, true, None, None).await.unwrap();
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(41), Some("allow-once")), "the harness has no “always”: once");
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed", "content": [{ "type": "content", "content": { "type": "text", "text": "added 1 package" } }] }))).await;
        // "without asking": the adapter's own yes, at once, said in the feed; no card
        s.set_permission_mode("bypassPermissions").await.unwrap();
        assert_eq!(s.caps()["current_mode"], "bypassPermissions");
        s.acp_on_message(call("c2")).await;
        s.acp_on_message(ask(42, "c2")).await;
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(42), Some("allow-once")));
        assert_eq!(feed_of(&d, &["permission_request"]).len(), 1, "no second card");
        assert!(notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("leaving the sandbox: allowed without a question") && n["message"].as_str().unwrap_or("").contains("Bash: npm install -g typescript")));
        // … a write asked for is called a write, with the file it is for
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call", "toolCallId": "w1", "title": "write", "kind": "other", "status": "in_progress", "rawInput": { "file_path": "/w/notes.md", "content": "x", "sandbox_permissions": "workspace-write", "justification": "Save the notes." } }))).await;
        s.acp_on_message(ask(142, "w1")).await;
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(142), Some("allow-once")));
        assert!(notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("write: allowed without a question") && n["message"].as_str().unwrap_or("").contains("Write: /w/notes.md")));
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "w1", "status": "completed", "content": [] }))).await;
        // nothing is granted blind, in any mode: a request about a call the adapter has not seen, and one about a number
        // two different calls came under, are refused, and the feed says why
        s.acp_on_message(ask(143, "never-seen")).await;
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(143), Some("reject-once")));
        s.acp_on_message(call("dup")).await;
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call", "toolCallId": "dup", "title": "bash", "kind": "other", "status": "in_progress", "rawInput": { "command": "ls", "sandbox_permissions": "danger-full-access", "justification": "List." } }))).await;
        s.acp_on_message(ask(144, "dup")).await;
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(144), Some("reject-once")));
        assert!(notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("the adapter has not seen")) && notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("two different calls")));
        assert_eq!(feed_of(&d, &["permission_request"]).len(), 1, "still no second card");
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "dup", "status": "failed", "content": [] }))).await;
        // the mode is the adapter's own answer, not the engine's to set
        s.acp_on_message(update(json!({ "sessionUpdate": "current_mode_update", "currentModeId": "plan" }))).await;
        assert_eq!((s.caps()["current_mode"].clone(), s.meta.lock().unwrap().permission_mode.clone()), (json!("bypassPermissions"), Some("bypassPermissions".to_string())));
        // a conversation nobody answers for: a no
        s.set_permission_mode("dontAsk").await.unwrap();
        s.acp_on_message(call("c3")).await;
        s.acp_on_message(ask(43, "c3")).await;
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(43), Some("reject-once")));
        assert!(s.set_permission_mode("plan").await.unwrap_err().to_string().contains("no mode plan"));
        // another engine's mode is no mode of the harness, and one that stands in the record all the same (a project's
        // default) is not the owner's word to let a command out unasked: a card
        assert!(s.set_permission_mode("auto").await.unwrap_err().to_string().contains("no mode auto"));
        s.meta.lock().unwrap().permission_mode = Some("auto".into());
        assert_eq!(s.caps()["current_mode"], "default");
        s.acp_on_message(call("c6")).await;
        // (the call's input as the agent has it by now is what the card shows)
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c6", "status": "in_progress", "rawInput": { "command": "npm install -g typescript@6", "sandbox_permissions": "danger-full-access", "justification": "The newer one." } }))).await;
        s.acp_on_message(ask(44, "c6")).await;
        let cards = feed_of(&d, &["permission_request"]);
        assert_eq!(cards.len(), 2, "a card, not the adapter's own yes");
        assert_eq!((cards[1]["input"]["command"].as_str(), cards[1]["decision_reason"].as_str()), (Some("npm install -g typescript@6"), Some("The agent's explanation: The newer one.")));
        s.answer(cards[1]["request_id"].as_str().unwrap(), "deny", None, None, None, false, None, None).await.unwrap();
        let r = request(&mut lines).await;
        assert_eq!((r["id"].as_u64(), r["result"]["outcome"]["optionId"].as_str()), (Some(44), Some("reject-once")));
        s.acp_on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c6", "status": "failed", "content": [{ "type": "content", "content": { "type": "text", "text": "The request to leave the sandbox was rejected." } }] }))).await;
        // the harness ran nothing for want of a sandbox: the owner is told what it needs, once
        for id in ["c4", "c5"] {
            s.acp_on_message(update(json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": "bash", "kind": "other", "status": "in_progress", "rawInput": { "command": "true" } }))).await;
            s.acp_on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "status": "failed", "content": [{ "type": "content", "content": { "type": "text", "text": "Error: sandbox mode \"workspace-write\" is requested but no sandbox backend is usable on this host; refusing to run the command unconfined." } }] }))).await;
        }
        assert_eq!(notes_of(&d).iter().filter(|n| n["message"].as_str().unwrap_or("").contains("no working sandbox")).count(), 1);
        // the answer arrives whole; the turn's tokens are the harness's own count of its answers
        s.acp_on_message(update(json!({ "sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": { "type": "text", "text": "Done: typescript is installed." } }))).await;
        s.acp_on_message(update(json!({ "sessionUpdate": "usage_update", "used": 18_400, "size": 200_000 }))).await;
        let said = |i: u64, o: u64, cr: u64| json!({ "type": "assistant/message", "data": { "turn": 1, "step": 1, "message": { "role": "assistant", "content": [] }, "usage": { "inputTokens": i, "outputTokens": o, "cacheReadTokens": cr } } });
        append(&[json!({ "type": "turn/start", "data": { "turn": 1 } }), said(1200, 80, 0), said(300, 40, 9000), json!({ "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } })]);
        dsh_answer(&s, &turn, json!({ "result": { "stopReason": "end_turn" } })).await;
        until("the turn is over", || s.status() == Status::Idle).await;
        let result = feed_of(&d, &["result"]).pop().unwrap();
        assert_eq!((result["subtype"].as_str(), result["text"].as_str(), result["model"].as_str()), (Some("success"), Some("Done: typescript is installed."), Some("agentverse-gate/claude-sonnet-5-5")));
        assert_eq!((result["usage"].clone(), result["context"]["used"].as_u64()), (json!({ "input_tokens": 1500, "output_tokens": 120, "cache_read_input_tokens": 9000, "cache_creation_input_tokens": 0 }), Some(18_400)));
        // a turn the harness could not make for want of a key: its words without the wrappers, and where a key is given
        let sent = tokio::spawn({ let s = s.clone(); async move { s.prompt(json!("more")).await } });
        let turn = request(&mut lines).await;
        sent.await.unwrap().unwrap();
        dsh_answer(&s, &turn, json!({ "error": { "code": -32603, "message": "Internal error: turn failed: llm-pi-ai: MISSING_CREDENTIAL: no credential for route \"agentverse-gate\" (OPENAI_API_KEY)" } })).await;
        until("the failed turn is over", || s.status() == Status::Idle).await;
        let failed = feed_of(&d, &["result"]).pop().unwrap();
        assert_eq!((failed["is_error"].as_bool(), failed["text"].as_str(), failed["usage"].clone()), (Some(true), Some("llm-pi-ai: MISSING_CREDENTIAL: no credential for route \"agentverse-gate\" (OPENAI_API_KEY)"), Value::Null));
        assert!(notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("got no key to a model")));
        drop(engine);
        for x in [d.parent().unwrap().to_path_buf(), home] { let _ = std::fs::remove_dir_all(x); }
    }

    /// "auto" of the effort goes back to the level a conversation of the harness started on — the harness offers no value for
    /// "the model's own" where the model has a default —, and that level outlives the adapter: it is kept with the session's
    /// options and read back when the conversation is brought back by a new process.
    #[tokio::test]
    async fn deepseek_harness_auto_effort_is_the_level_the_conversation_started_on() {
        let models = [("deepseek-flash", "DeepSeek-V4.1-Flash")];
        let options = |effort: &str| json!({ "result": { "configOptions": dsh_options("deepseek-official", &models, "deepseek-flash", Some(effort)) } });
        let mut meta = meta_of("dsh");
        meta.model = Some("deepseek-official/deepseek-flash".into());
        let (s, d, home, engine, mut lines) = dsh_session(meta, &[("DEEPSEEK_API_KEY", "sk-test")]).await;
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(false).await } });
        let r = request(&mut lines).await;
        dsh_answer(&s, &r, dsh_initialized()).await;
        let r = request(&mut lines).await;
        let mut made = options("high"); made["result"]["sessionId"] = json!(DSH_SID);
        dsh_answer(&s, &r, made).await;
        t.await.unwrap().unwrap();
        assert_eq!((s.caps()["default_effort"].as_str(), s.caps()["effort"].as_str()), (Some("high"), Some("high")));
        // a level of the owner's, then back to "auto": the level it started on
        for (wish, sent) in [(Some("max"), "max"), (None, "high")] {
            let set = tokio::spawn({ let s = s.clone(); async move { s.set_effort(wish.map(str::to_string)).await } });
            let r = request(&mut lines).await;
            assert_eq!((r["params"]["configId"].as_str(), r["params"]["value"].as_str()), (Some("reasoning_effort"), Some(sent)));
            dsh_answer(&s, &r, options(sent)).await;
            assert_eq!(set.await.unwrap().unwrap()["applied"], "live");
        }
        assert_eq!(s.set_effort(None).await.unwrap()["applied"], "live", "there already: nothing is asked");
        nothing_more(&mut lines).await;
        // the adapter starts again (nothing of the harness's in its memory) and brings the conversation back on `max`
        let set = tokio::spawn({ let s = s.clone(); async move { s.set_effort(Some("max".into())).await } });
        let r = request(&mut lines).await;
        dsh_answer(&s, &r, options("max")).await;
        set.await.unwrap().unwrap();
        *s.acp.lock().unwrap() = crate::acp::AcpState::default();
        let t = tokio::spawn({ let s = s.clone(); async move { s.acp_start(true).await } });
        let r = request(&mut lines).await;
        dsh_answer(&s, &r, dsh_initialized()).await;
        let r = request(&mut lines).await;
        assert_eq!(r["method"], "session/resume");
        dsh_answer(&s, &r, options("max")).await;
        t.await.unwrap().unwrap();
        assert_eq!((s.caps()["default_effort"].as_str(), s.caps()["effort"].as_str()), (Some("high"), Some("max")), "what it started on is remembered across the restart");
        s.meta.lock().unwrap().effort = None;
        let set = tokio::spawn({ let s = s.clone(); async move { s.set_effort(None).await } });
        let r = request(&mut lines).await;
        assert_eq!(r["params"]["value"].as_str(), Some("high"));
        dsh_answer(&s, &r, options("high")).await;
        set.await.unwrap().unwrap();
        drop(engine);
        for x in [d.parent().unwrap().to_path_buf(), home] { let _ = std::fs::remove_dir_all(x); }
    }

    /// Claude Code (2.1.339 and later) stops a conversation that is continued under another sign-in than it began on — a
    /// dialog in the terminal, an error in `-p`. The account of a conversation is the platform's to choose, so every
    /// process of Claude Code the adapter starts — the chat's and the terminal's — is told not to ask, by the variable the
    /// engine's changelog names; the journal's line of the start names it; no other engine is given it. The flag for the
    /// same, which a version from before refuses as an unknown option, is not in the command line.
    #[test]
    fn claude_code_is_told_not_to_stop_at_another_account() {
        const VAR: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";
        let given = |cmd: &Command| cmd.as_std().get_envs().filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string()))).filter(|(k, _)| k == VAR).collect::<Vec<_>>();
        let claude = meta_of("claude");
        assert_eq!(given(&engine_command("true", &claude, None)), vec![(VAR.to_string(), "1".to_string())], "the chat's process");
        assert_eq!(tui_process_env(&claude).get(VAR).map(String::as_str), Some("1"), "the terminal's process");
        assert_eq!(tui_process_env(&claude).get("CLOUDOS_SESSION"), Some(&claude.id), "… which still knows its conversation");
        assert!(spawn_event(&["claude".to_string()], true, &claude)["own_env"].as_array().is_some_and(|a| a.contains(&json!(VAR))), "the journal names what was given");
        for other in ["codex", "pi", "omp", "antigravity", "dsh"] {
            let m = meta_of(other);
            assert!(given(&engine_command("true", &m, None)).is_empty() && !tui_process_env(&m).contains_key(VAR), "{other} is not given a variable of Claude Code");
        }
        for resume in [false, true] {
            let mut m = claude.clone(); m.provider_session_id = Some("11111111-2222-4333-8444-555555555555".into());
            assert!(!claude_args(&m, resume, None, None).iter().any(|a| a == "--allow-account-switch"), "a version from before would refuse the flag (resume={resume})");
        }
    }

    /// No telemetry: every process of an engine the adapter starts — the chat's and the terminal's — carries the switches
    /// that engine reads for what it sends besides the requests to the model, the journal's line of the start names them
    /// (never a value), and no engine is given another's. Codex reads no variable (its switches are a file of the core's),
    /// DeepSeek Harness is given its own by its start (dsh.rs) — neither has anything here. OpenTelemetry is switched off in
    /// the two engines that would export it, never for a whole workspace.
    #[test]
    fn every_engine_starts_with_its_telemetry_switched_off() {
        let env_of = |agent: &str| { let m = meta_of(agent); let cmd = engine_command("true", &m, None); let mut v: Vec<(String, String)> = cmd.as_std().get_envs().filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string()))).filter(|(k, _)| k != "CLOUDOS_SESSION").collect(); v.sort(); v };
        let pairs = |list: &[(&str, &str)]| { let mut v: Vec<(String, String)> = list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(); v.sort(); v };
        assert_eq!(env_of("claude"), pairs(&[("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", "1"), ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1"), ("DISABLE_AUTOUPDATER", "1"), ("DISABLE_BUG_COMMAND", "1"), ("DISABLE_ERROR_REPORTING", "1"), ("DISABLE_FEEDBACK_COMMAND", "1"), ("DISABLE_TELEMETRY", "1"), ("DO_NOT_TRACK", "1")]));
        assert_eq!(env_of("pi"), pairs(&[("DO_NOT_TRACK", "1"), ("PI_TELEMETRY", "0")]));
        assert_eq!(env_of("omp"), pairs(&[("DO_NOT_TRACK", "1"), ("OTEL_SDK_DISABLED", "true"), ("PI_AUTO_QA", "0"), ("PI_SPOTLIGHT_EXPERIMENT", "0"), ("PI_TELEMETRY", "0")]));
        assert_eq!(env_of("antigravity"), pairs(&[("ANTIGRAVITY_DISABLE_TELEMETRY", "1"), ("OTEL_SDK_DISABLED", "true")]));
        for none in ["codex", "dsh", "gemini", "x"] { assert!(env_of(none).is_empty(), "{none}: {:?}", env_of(none)); }
        for agent in ["claude", "pi", "omp", "antigravity"] {
            let m = meta_of(agent);
            // the terminal on a conversation gets the same, and the journal names every variable given
            let tui = tui_process_env(&m);
            for (k, v) in engine_own_env(agent) { assert_eq!(tui.get(*k).map(String::as_str), Some(*v), "{agent}: the terminal's {k}"); }
            let named = spawn_event(&[agent.to_string()], false, &m)["own_env"].clone();
            assert_eq!(named, json!(engine_own_env(agent).iter().map(|(k, _)| *k).collect::<Vec<_>>()), "{agent}: the journal");
        }
        for none in ["codex", "dsh"] { assert!(spawn_event(&[none.to_string()], false, &meta_of(none)).get("own_env").is_none(), "{none}: nothing of the adapter's own to name"); }
        // nothing that would reach past the engine: no switch of OpenTelemetry but in the two engines that export it
        for agent in ["claude", "pi", "codex", "dsh"] { assert!(!engine_own_env(agent).iter().any(|(k, _)| k.starts_with("OTEL_")), "{agent}"); }
    }

    /// A bot reads what stands on its panel and nothing else: Claude Code's own memory of a project — a folder it writes to by itself and reads at every start — is
    /// off in the processes of a bot's chats and of its workers, the terminal's too, by the variable that goes before any setting; the journal names it. An ordinary
    /// chat keeps the memory as its settings have it, and no other engine is given the word.
    #[test]
    fn a_bot_has_no_memory_but_its_own() {
        const VAR: &str = "CLAUDE_CODE_DISABLE_AUTO_MEMORY";
        for (agent, bot, off) in [("claude", None, false), ("claude", bot_tag("chat"), true), ("claude", bot_tag("worker"), true), ("codex", bot_tag("chat"), false), ("pi", bot_tag("worker"), false)] {
            let mut m = meta_of(agent);
            m.bot = bot;
            let what = format!("{agent}: {:?}", m.bot);
            let given = engine_command("true", &m, None).as_std().get_envs().find(|(k, _)| *k == VAR).and_then(|(_, v)| v).map(|v| v.to_os_string());
            assert_eq!(given.as_deref().and_then(|v| v.to_str()), off.then_some("1"), "{what}: its process");
            assert_eq!(tui_process_env(&m).get(VAR).map(String::as_str), off.then_some("1"), "{what}: its terminal");
            assert_eq!(spawn_event(&[agent.to_string()], false, &m)["own_env"].as_array().is_some_and(|a| a.contains(&json!(VAR))), off, "{what}: the journal");
        }
    }

    /// An owner's server: the core places no policy of Claude Code there, so the key of the settings that keeps the host of a
    /// page from being told to Anthropic goes by `--settings`, right after the program's name — before the lists that take
    /// every word up to the next flag; the rest of the line is what it was. In a workspace nothing is added.
    #[test]
    fn on_an_owners_server_claude_code_is_told_by_settings_what_the_policy_says_in_a_workspace() {
        assert!(claude_server_settings(false).is_empty(), "in a workspace the policy says it");
        let extra = claude_server_settings(true);
        assert_eq!(extra.len(), 2, "{extra:?}");
        let told: Value = serde_json::from_str(&extra[1]).unwrap();
        assert_eq!((extra[0].as_str(), &told), ("--settings", &json!({ "skipWebFetchPreflight": true })));
        let mut m = meta_of("claude");
        m.allowed_tools = vec!["Bash(ls *)".into()]; m.disallowed_tools = vec!["Write".into()];
        for resume in [false, true] {
            let was = claude_args(&m, resume, Some("claude-opus-5-5".into()), None);
            let mut now = was.clone();
            now.splice(1..1, claude_server_settings(true));
            assert_eq!((now[0].as_str(), now[1].as_str(), now[3].as_str()), ("claude", "--settings", "-p"));
            now.drain(1..3);
            assert_eq!(now, was, "nothing else of the line moves (resume={resume})");
        }
        // the terminal of the "+" menu
        let line = |l: &str, server: bool| { let mut c: Vec<String> = ["bash", "-lic", l].iter().map(|x| x.to_string()).collect(); claude_server_terminal(&mut c, server); c.pop().unwrap() };
        const WORDS: &str = r#"--settings '{"skipWebFetchPreflight":true}'"#;
        assert_eq!(line("exec claude", true), format!("exec claude {WORDS}"));
        assert_eq!(line("exec claude --model opus", true), format!("exec claude {WORDS} --model opus"));
        assert_eq!(line("exec claude", false), "exec claude", "in a workspace the policy says it");
        for other in ["exec codex", "exec claude-code", "npm run claude", "exec bash -l"] { assert_eq!(line(other, true), other); }
        claude_server_terminal(&mut [], true);
    }

    /// The short calls of Claude Code beside the chats carry the same variables as a chat: on an owner's server neither the
    /// login shell nor a policy gives them. What such a call set by itself stays.
    #[test]
    fn a_short_call_of_claude_code_is_quiet_too() {
        let mut cmd = Command::new("bash");
        cmd.env("HOME", "/h");
        claude_quiet(&mut cmd);
        let env: HashMap<String, String> = cmd.as_std().get_envs().filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string()))).collect();
        for (k, v) in engine_own_env("claude") { assert_eq!(env.get(*k).map(String::as_str), Some(*v), "{k}"); }
        assert_eq!((env.get("HOME").map(String::as_str), env.len()), (Some("/h"), engine_own_env("claude").len() + 1));
        // every line of these files that starts Claude Code by itself goes through it, and each of them has such a line; the
        // bot's sleep and a quick call build their command from words, the layout of the MCP list takes the variables of its engine
        for (file, text) in [("mcp.rs", include_str!("mcp.rs")), ("bots.rs", include_str!("bots.rs"))] {
            let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(text);
            let starts: Vec<(usize, &str)> = code.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//") && (l.contains("exec claude ") || l.contains("\"claude mcp list"))).collect();
            assert!(!starts.is_empty(), "{file}: the line that starts Claude Code is not where this test looks");
            for (i, line) in starts {
                let near = code.lines().skip(i.saturating_sub(1)).take(2).collect::<Vec<_>>().join("\n");
                assert!(near.contains("claude_quiet("), "{file}:{}: {line}", i + 1);
            }
        }
        assert!([include_str!("botsleep.rs"), include_str!("llm.rs")].iter().all(|t| t.contains("claude_quiet(&mut cmd);")) && !include_str!("fs.rs").contains("claude -p") && include_str!("mcp.rs").contains("in crate::session::engine_own_env(engine) { cmd.env(k, v); }"));
    }

    /// … and the variable reaches the engine through the login shell the adapter starts it in — the shell's start files do
    /// not take it away: what the process itself reads is asked of a real one.
    #[tokio::test]
    async fn the_variable_of_claude_code_reaches_its_process_through_the_login_shell() {
        let dir = crate::journal::testkit::dir();
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = meta_of("claude"); m.cwd = dir.to_string_lossy().into_owned();
        // (a line of its own with a mark: a login shell may print a greeting of the system's before the command runs)
        let out = engine_command("printf 'given=%s\\n' \"$CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG\"", &m, None).stdin(Stdio::null()).output().await.unwrap();
        let said = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(said.lines().filter(|l| l.starts_with("given=")).collect::<Vec<_>>(), vec!["given=1"], "stderr: {}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The harness has no terminal interface of its own: a conversation of it is not opened in one, and its start says why
    /// it cannot run when the project has neither a gate nor a key for it.
    #[tokio::test]
    async fn deepseek_harness_has_no_terminal_and_does_not_start_without_a_route() {
        let (s, d) = session_over(meta_of("dsh"), &[]);
        assert!(s.tui_command(false).await.unwrap_err().to_string().contains("no terminal mode"));
        let home = crate::journal::testkit::dir();
        s.set_user_home(Some(home.clone()));
        // a start that never answered says what the launcher said for itself
        s.acp.lock().unwrap().start_said = Some("dsh: /home/coder/app/.env sets \"DEEPSEEK_BASE_URL\", which only the launching environment may set".into());
        s.acp_start_failed(&anyhow!("the process ended before it answered initialize"));
        let failed = feed_of(&d, &["error"]).pop().unwrap();
        assert!(failed["message"].as_str().unwrap().ends_with("initialize — dsh: /home/coder/app/.env sets \"DEEPSEEK_BASE_URL\", which only the launching environment may set") && s.acp.lock().unwrap().start_said.is_none());
        // (no env.sh of a gate here, no account: nothing to go by)
        if crate::codex::workspace_env().is_empty() {
            let e = s.spawn(false).await.unwrap_err().to_string();
            assert!(e.contains("no way to a model"), "{e}");
            assert!(notes_of(&d).iter().any(|n| n["message"].as_str().unwrap_or("").contains("DEEPSEEK_API_KEY")) && !s.alive());
        }
        for x in [d.parent().unwrap().to_path_buf(), home] { let _ = std::fs::remove_dir_all(x); }
    }

    /// What the platform sets for the harness and takes out of its environment — its sandbox, its home, where its key may
    /// go — is not the account's to change: the account's key stands, its variables of those names are left out. Every
    /// other engine keeps the rule it had: the account's own variable of the same name stands.
    #[test]
    fn deepseek_harness_variables_are_the_platforms_not_the_accounts() {
        let words = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let account: HashMap<String, String> = [("DEEPSEEK_API_KEY", "sk-1"), ("DEEPSEEK_BASE_URL", "https://elsewhere.example"), ("DSH_PERMISSION_MODE", "danger-full-access"), ("DEEPSEEK_SEARCH_BASE_URL", "https://s.example")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let engine = vec![("DSH_PERMISSION_MODE".to_string(), "workspace-write".to_string()), ("DEEPSEEK_BASE_URL".to_string(), crate::dsh::OFFICIAL_BASE_URL.to_string())];
        let taken = words(&["DEEPSEEK_SEARCH_BASE_URL", "OPENAI_BASE_URL"]);
        assert_eq!(env_words(&words(&["OPENAI_BASE_URL"]), &account, &engine, &taken, true),
            words(&["-u", "OPENAI_BASE_URL", "-u", "DEEPSEEK_SEARCH_BASE_URL", "DEEPSEEK_API_KEY=sk-1", "DSH_PERMISSION_MODE=workspace-write", "DEEPSEEK_BASE_URL=https://api.deepseek.com/anthropic"]));
        assert_eq!(env_words(&[], &account, &engine, &[], false),
            words(&["DEEPSEEK_API_KEY=sk-1", "DEEPSEEK_BASE_URL=https://elsewhere.example", "DEEPSEEK_SEARCH_BASE_URL=https://s.example", "DSH_PERMISSION_MODE=danger-full-access"]));
        // what an engine sets and the account does not is set for both
        assert_eq!(env_words(&[], &HashMap::new(), &engine, &[], false), words(&["DSH_PERMISSION_MODE=workspace-write", "DEEPSEEK_BASE_URL=https://api.deepseek.com/anthropic"]));
    }

    /// What waits in a conversation's queue outlives a restart of agentd: the owner's message, a worker's event under its
    /// permanent id, one put at the head — in their order, under their ids, with their marks. What the owner took back,
    /// and the bot's events taken out of the queue of a conversation the owner closed, do not come back. Nothing queued
    /// and nothing taken — no file.
    #[test]
    fn the_queue_outlives_a_restart_as_it_stood() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        assert!(queue_file(&d).is_none(), "nothing queued: no file");
        let owner = s.queue_push(json!("the owner first"));
        let event = s.queue_push_keyed(json!([{ "type": "text", "text": "an event of a worker" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), "ev:w1:7:1").unwrap();
        let gone = s.queue_push(json!("withdrawn"));
        let first = s.queue_push_first_as(json!("to the head"), Value::Null);
        assert!(s.queue_remove(gone["id"].as_str().unwrap()));
        let file = queue_file(&d).unwrap();
        assert_eq!((file["v"].clone(), file["items"].as_array().unwrap().len(), file["done"].clone()), (json!(1), 3, json!([])));
        // agentd starts again
        let (_m2, s2) = reopen(&root, &meta.id);
        assert_eq!(waiting(&s2), ["to the head", "the owner first", "an event of a worker"]);
        let q = s2.info().queued;
        assert_eq!((q[0]["id"].clone(), q[1]["id"].clone(), q[2]["id"].clone()), (first["id"].clone(), owner["id"].clone(), event["id"].clone()), "the same messages, under their ids");
        assert_eq!((q[2]["bot_event"]["worker"].as_str(), q[2]["qid"].as_str(), q[1].get("qid")), (Some("w1"), Some("ev:w1:7:1"), None), "with their marks and their keys");
        // taken back by the owner; the bot's event taken out with its conversation closed — and a restart again
        assert!(s2.queue_remove(q[0]["id"].as_str().unwrap()));
        assert_eq!(s2.queue_drop_events(), 1);
        let (_m3, s3) = reopen(&root, &meta.id);
        assert_eq!(waiting(&s3), ["the owner first"]);
        assert!(s3.queue_remove(owner["id"].as_str().unwrap()));
        assert!(queue_file(&d).is_none(), "an empty queue with nothing taken leaves no file");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The engine took two messages, answered them, and the journal says so, but agentd went before the queue's file was
    /// written: after the restart neither is handed over again — each `user` event carries the id its message went under,
    /// and a `result` follows —, the file is put right at once, the feed says they were sent, and the event's permanent id
    /// is among the ones taken, so it is not queued again either. A third message reached the engine too, and agentd went before even the journal had it:
    /// that one goes once more — the window that is left, one write of the journal wide. The event "the context is nearly
    /// full" does not come back from the file: it has a way back of its own (botmem.rs `flush_orphan`).
    #[test]
    fn what_the_engine_had_before_a_restart_does_not_go_again() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let owner = s.queue_push(json!("make the report"));
        let event = s.queue_push_keyed(json!([{ "type": "text", "text": "event" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), "ev:w1:9:1").unwrap();
        let unjournaled = s.queue_push(json!("it arrived, but the journal was late"));
        let flush = s.queue_push_first_as(json!([{ "type": "text", "text": crate::bots::flush_message(80, true, false) }]), json!({ "bot_event": { "type": crate::bots::FLUSH_EVENT, "pct": 80 } }));
        let before = std::fs::read(d.join(QUEUE_FILE)).unwrap();
        for item in [&owner, &event] { s.emit(json!({ "kind": "user", "content": item["content"], "qid": qid_of(item) })); }
        s.emit(json!({ "kind": "result", "subtype": "success", "is_error": false, "num_turns": 1 }));
        drop((m, s));
        std::fs::write(d.join(QUEUE_FILE), &before).unwrap();
        let (_m2, s2) = reopen(&root, &meta.id);
        assert_eq!(waiting(&s2), ["it arrived, but the journal was late"]);
        assert_eq!(s2.info().queued[0]["id"], unjournaled["id"]);
        let file = queue_file(&d).unwrap();
        assert_eq!((file["items"].as_array().unwrap().len(), file["done"].clone()), (1, json!(["ev:w1:9:1"])), "the file is put right at once");
        assert!(s2.queue_push_keyed(json!("the event once more"), json!({ "bot_event": { "type": "worker_done" } }), "ev:w1:9:1").is_none(), "nor is the event queued again");
        let left: Vec<(Value, bool)> = feed_of(&d, &["unqueued"]).iter().map(|e| (e["id"].clone(), e["sent"] == true)).collect();
        assert_eq!(left, [(flush["id"].clone(), false), (owner["id"].clone(), true), (event["id"].clone(), true)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A message the engine had when agentd went in the middle of the turn it began — the journal has its `user` event and
    /// no `result` after it — is not lost for a bot: a system's event goes again after the restart, ahead of what waits,
    /// with one more try counted. The owner's message does not go again: the owner reads the feed, and agentd's restart
    /// is said there. A message stays in the file, marked as handed, until its turn ends; then it leaves, and a restart
    /// has nothing to send again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_event_whose_turn_a_restart_cut_short_goes_again() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let event = s.queue_push_keyed(json!([{ "type": "text", "text": "event" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), "ev:w1:3:1").unwrap();
        let owner = s.queue_push(json!("and one more question"));
        s.drain_queue();
        until("the event is taken", || sent_and_back(&d).0 == 1).await;
        let marks = |d: &PathBuf| queue_file(d).unwrap()["items"].as_array().unwrap().iter().map(|i| (i["id"].clone(), i.get("handed").cloned())).collect::<Vec<_>>();
        assert_eq!(marks(&d), [(owner["id"].clone(), None), (event["id"].clone(), Some(json!(true)))], "taken, and in the file until its turn ends");
        // agentd goes in the middle of the event's turn
        drop((m, s, engine));
        let (m2, s2) = reopen(&root, &meta.id);
        assert_eq!(waiting(&s2), ["event", "and one more question"], "the event goes again, first");
        assert_eq!((s2.info().queued[0]["id"].clone(), s2.info().queued[0]["tries"].as_u64(), s2.info().queued[0].get("handed")), (event["id"].clone(), Some(1), None));
        assert!(feed_of(&d, &["queued"]).iter().any(|e| e["again"] == true && e["item"]["id"] == event["id"] && e["item"].get("content").is_none()), "the feed is told it is back");
        // it goes, its turn ends, and the owner's message goes next
        let engine = s2.fake_input().await;
        s2.set_status(Status::Idle);
        s2.drain_queue();
        until("the event is taken again", || sent_and_back(&d).0 == 2).await;
        s2.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 })).await;
        until("the owner's message is taken", || sent_and_back(&d).0 == 3).await;
        assert_eq!(marks(&d), [(owner["id"].clone(), Some(json!(true)))], "the event has left the file");
        // agentd goes in the middle of the owner's turn: the message does not go again
        drop((m2, s2, engine));
        let (_m3, s3) = reopen(&root, &meta.id);
        assert_eq!((s3.queue_len(), feed_of(&d, &["user"]).len()), (0, 3));
        assert_eq!(queue_file(&d).unwrap(), json!({ "v": 1, "items": [], "done": ["ev:w1:3:1"] }));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's answer to a question of the bot (`item_answer`, botitems.rs) goes again as a system's event does, not as
    /// the owner's message: agentd going in the middle of its turn hands it over once more after the restart, and one the
    /// engine may have had (its request got no answer) is handed over again — the bot checks it against its item, and the
    /// owner could not send it a second time: the question is answered. Its mark goes with it through the queue.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_of_the_owner_goes_again_as_an_event_does() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let mark = json!({ "n": 3, "ask": 7, "option": 1 });
        let answer = s.queue_push_keyed(json!([{ "type": "text", "text": "The owner answered your question on item 3" }]), json!({ "item_answer": mark }), "ans:e1:8").unwrap();
        s.drain_queue();
        until("the answer is taken", || sent_and_back(&d).0 == 1).await;
        let user = feed_of(&d, &["user"]).pop().unwrap();
        assert_eq!((user["item_answer"].clone(), user["qid"].as_str()), (mark.clone(), Some("ans:e1:8")));
        // agentd goes in the middle of its turn
        drop((m, s, engine));
        let (_m2, s2) = reopen(&root, &meta.id);
        let back = s2.info().queued[0].clone();
        assert_eq!((back["id"].clone(), back["tries"].as_u64(), back["item_answer"].clone(), s2.queue_len()), (answer["id"].clone(), Some(1), mark, 1));
        let _ = std::fs::remove_dir_all(&root);
        // the engine may have had it
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        let answer = s.queue_push_keyed(json!([{ "type": "text", "text": "The owner's answer:\nyes" }]), json!({ "item_answer": { "n": 1, "ask": 2 } }), "ans:e1:3").unwrap();
        s.drain_queue();
        let req = request(&mut lines).await;
        s.ctrl_forget(&req["id"].to_string());
        until("the answer is back", || sent_and_back(&d).1 == 1).await;
        assert_eq!((s.info().queued[0]["id"].clone(), s.info().queued[0]["tries"].as_u64(), notes_of(&d).len()), (answer["id"].clone(), Some(1), 0));
        assert_eq!(queued_what(&s.info().queued[0]), "The message with the owner's answer to the question of no. 1", "the notes of the queue say it as they say a message: “… did not reach”, “… was taken off” — and name the item, not a question, by its number");
        clean(&d);
    }

    /// An event whose turn agentd's restart cut short for the third time leaves the queue with a word: one that takes
    /// agentd down every time does not go round for ever.
    #[test]
    fn an_event_cut_short_by_three_restarts_leaves_the_queue_with_a_word() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let item = json!({ "id": "q1", "content": [{ "type": "text", "text": "event" }], "ts": 1, "qid": "ev:w1:9:1", "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" }, "tries": 2, "handed": true });
        let d = on_disk(&root, &meta, &numbered(vec![json!({ "kind": "user", "content": item["content"], "qid": "ev:w1:9:1" })], false));
        std::fs::write(d.join(QUEUE_FILE), json!({ "v": 1, "items": [item], "done": ["ev:w1:9:1"] }).to_string()).unwrap();
        let (_m, s) = reopen(&root, &meta.id);
        assert_eq!((s.queue_len(), notes_of(&d).pop().map(|n| n["message"].clone())), (0, Some(json!("The event of the worker “docs” was taken off the queue: agentd stopped in the middle of its turn 3 times in a row"))));
        assert_eq!(queue_file(&d).unwrap(), json!({ "v": 1, "items": [], "done": ["ev:w1:9:1"] }));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A queue's file that cannot be read — cut short, of another shape — is kept aside as `queue.json.bad`, the queue is
    /// empty, and the feed says so; the queue goes on in a new file.
    #[test]
    fn a_queue_file_that_cannot_be_read_is_kept_aside_and_said() {
        let root = crate::journal::testkit::dir();
        for broken in [&b"{\"v\": 1, \"items\": [{\"id\""[..], b"[1, 2]", b"{\"items\": {}}", b"\xff\xfe"] {
            let meta = meta_of("claude");
            let d = on_disk(&root, &meta, &[]);
            std::fs::write(d.join(QUEUE_FILE), broken).unwrap();
            let (_m, s) = reopen(&root, &meta.id);
            assert_eq!((s.queue_len(), d.join(QUEUE_FILE).exists()), (0, false));
            assert_eq!(std::fs::read(d.join("queue.json.bad")).unwrap(), broken);
            let notes = notes_of(&d);
            assert_eq!(notes.len(), 1);
            let note = notes[0]["message"].as_str().unwrap();
            assert!(note.starts_with("the chat's queue was not read from the disk (") && note.ends_with("): the messages that waited in it are not restored — the file is kept beside the journal as queue.json.bad"), "{note}");
            s.queue_push(json!("new"));
            assert_eq!(queue_file(&d).unwrap()["items"][0]["content"], "new");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a load says of the queue — the event before a compaction it lets go, a message the journal says went, a file
    /// it cannot read — is written as of the journal's last event: a conversation three days quiet does not come out as
    /// active now, neither to `resume_live` (`was_live`) nor to the clock's day.
    #[test]
    fn what_a_load_says_of_the_queue_leaves_an_old_conversation_old() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let old = now_ms() - 3 * 24 * 3600 * 1000;
        let d = on_disk(&root, &meta, &[json!({ "seq": 1, "ts": old, "kind": "status", "status": "idle" })]);
        let quiet = |s: &Session| (s.was_live(), now_ms().saturating_sub(s.active_ms()) > 2 * 24 * 3600 * 1000);
        std::fs::write(d.join(QUEUE_FILE), json!({ "v": 1, "items": [{ "id": "f1", "content": [{ "type": "text", "text": "x" }], "ts": old, "bot_event": { "type": crate::bots::FLUSH_EVENT, "pct": 80 } }], "done": [] }).to_string()).unwrap();
        let (_m, s) = reopen(&root, &meta.id);
        assert_eq!((feed_of(&d, &["unqueued"]).len(), quiet(&s)), (1, (false, true)), "the event let go, and the conversation as old as it was");
        std::fs::write(d.join(QUEUE_FILE), b"{").unwrap();
        let (_m2, s2) = reopen(&root, &meta.id);
        assert_eq!((notes_of(&d).len(), quiet(&s2)), (1, (false, true)), "a file it cannot read: the same");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The queue's file is read as a plain file and written anew. A FIFO in its place does not hang the adapter's start,
    /// nor is a link in its place read through: either is kept aside, and the feed says why. A link in place of the file
    /// written next to it is not followed. A record whose id is short loads with a queue's file that cannot be read (the
    /// log cuts ids by characters). And a FIFO in place of a record (`meta.json`) does not hang the start either: that
    /// directory is passed over.
    #[test]
    fn the_queues_file_is_read_and_written_as_a_plain_file() {
        use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
        let root = crate::journal::testkit::dir();
        let mkfifo = |p: &std::path::Path| { let c = std::ffi::CString::new(p.to_string_lossy().as_bytes()).unwrap(); assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo"); };
        // opened in a thread: a start that hangs is let go by a writer that comes and goes, and the test fails
        let opens = |root: PathBuf, fifo: PathBuf| {
            let (tx, rx) = std::sync::mpsc::channel();
            let h = std::thread::spawn(move || { let _ = tx.send(Manager::open(root.join("sessions")).map(|m| m.all().len()).ok()); });
            let got = rx.recv_timeout(std::time::Duration::from_secs(3));
            if got.is_err() { for _ in 0..200 { if std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo).is_ok() { break } std::thread::sleep(std::time::Duration::from_millis(10)); } }
            let _ = h.join();
            got.ok().flatten()
        };
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        mkfifo(&d.join(QUEUE_FILE));
        assert_eq!(opens(root.clone(), d.join(QUEUE_FILE)), Some(1), "the start does not hang on a FIFO in place of the queue's file");
        assert!(std::fs::symlink_metadata(d.join("queue.json.bad")).unwrap().file_type().is_fifo() && !d.join(QUEUE_FILE).exists(), "kept aside");
        assert!(notes_of(&d).pop().unwrap()["message"].as_str().unwrap().contains("(not a regular file)"));
        // a link in its place: not read through
        let elsewhere = root.join("elsewhere.json");
        std::fs::write(&elsewhere, json!({ "v": 1, "items": [{ "id": "x", "content": "foreign" }], "done": [] }).to_string()).unwrap();
        let _ = std::fs::remove_file(d.join("queue.json.bad"));
        std::os::unix::fs::symlink(&elsewhere, d.join(QUEUE_FILE)).unwrap();
        let (_m, s) = reopen(&root, &meta.id);
        assert_eq!(s.queue_len(), 0);
        assert!(notes_of(&d).pop().unwrap()["message"].as_str().unwrap().contains("(a link in place of the file)"));
        // a link in place of the file written next to it: not followed
        let victim = root.join("victim.txt");
        std::fs::write(&victim, "do not touch").unwrap();
        std::os::unix::fs::symlink(&victim, d.join("queue.json.tmp")).unwrap();
        s.queue_push(json!("a message"));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "do not touch");
        assert!(std::fs::symlink_metadata(d.join(QUEUE_FILE)).unwrap().file_type().is_file() && waiting(&reopen(&root, &meta.id).1) == ["a message"]);
        // a short id with a file that cannot be read: it loads, with the adapter's log on as it runs
        let mut short = meta_of("claude");
        short.id = "s1".into();
        let d2 = on_disk(&root, &short, &[]);
        std::fs::write(d2.join(QUEUE_FILE), b"{").unwrap();
        let sub = tracing_subscriber::fmt().with_writer(std::io::sink).finish();
        let loaded = tracing::subscriber::with_default(sub, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Manager::open(root.join("sessions")).map(|m| m.get("s1").is_some()).unwrap_or(false))));
        assert_eq!(loaded.ok(), Some(true), "no panic at the start");
        // a FIFO in place of a record: passed over, and the start does not hang
        let d3 = root.join("sessions").join("fifo-meta");
        std::fs::create_dir_all(&d3).unwrap();
        mkfifo(&d3.join("meta.json"));
        assert_eq!(opens(root.clone(), d3.join("meta.json")), Some(2));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A write of the queue's file that does not go is said: the `queued` event of a message that could not be put on the
    /// disk says `volatile`, and the feed has one note until a write goes again — the owner is not left to think the
    /// message would outlive the adapter. Once the writes go again, they keep what waited meanwhile.
    #[test]
    fn a_write_of_the_queues_file_that_does_not_go_is_said() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        // something in the way of the file written next to the queue's: no write goes
        std::fs::create_dir(d.join("queue.json.tmp")).unwrap();
        s.queue_push(json!("first"));
        s.queue_push(json!("second"));
        assert_eq!(feed_of(&d, &["queued"]).iter().map(|e| e["volatile"] == true).collect::<Vec<_>>(), [true, true]);
        assert_eq!((notes_of(&d).len(), queue_file(&d).is_none()), (1, true), "said once");
        assert!(notes_of(&d)[0]["message"].as_str().unwrap().starts_with("the chat's queue was not written to the disk ("));
        // the way is clear again: the next write keeps all that waits
        std::fs::remove_dir(d.join("queue.json.tmp")).unwrap();
        s.queue_push(json!("third"));
        assert_eq!((feed_of(&d, &["queued"]).last().unwrap().get("volatile"), waiting(&reopen(&root, &meta.id).1).len()), (None, 3));
        // a write that does not go after that is said again
        std::fs::create_dir(d.join("queue.json.tmp")).unwrap();
        s.queue_push(json!("fourth"));
        assert_eq!(notes_of(&d).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conversation without the file has an empty queue, whatever its journal of before says: the `queued` lines that
    /// every restart of an adapter of before left without their pair do not come back.
    #[test]
    fn a_conversation_without_the_file_has_an_empty_queue() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &numbered(vec![json!({ "kind": "queued", "item": { "id": "q1", "content": "waited before the restart", "ts": 1 } }),
            json!({ "kind": "queued", "item": { "id": "q2", "content": [{ "type": "text", "text": "me too" }], "ts": 2 } }), json!({ "kind": "unqueued", "id": "q2" })], false));
        let (_m, s) = reopen(&root, &meta.id);
        assert_eq!((s.queue_len(), queue_file(&d).is_none(), notes_of(&d).len()), (0, true, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The queue's file is kept within its limit: a message that would take it over waits in memory alone — its `queued`
    /// event says so (`volatile`) — and does not outlive a restart; the others are in the file as before.
    #[test]
    fn a_message_over_the_files_limit_waits_in_memory_alone() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        s.queue_push(json!("small"));
        // the file is as large as it may be, as far as the queue knows (a test writes no 32 MiB)
        *s.queue_file.lock().unwrap() = QUEUE_FILE_MAX - 100;
        let big = s.queue_push(json!("x".repeat(200)));
        assert_eq!(big["volatile"], true);
        let ev = feed_of(&d, &["queued"]).pop().unwrap();
        assert_eq!((ev["volatile"].clone(), ev["item"]["id"].clone()), (json!(true), big["id"].clone()));
        assert_eq!(waiting(&s), ["small".to_string(), "x".repeat(200)], "it waits all the same");
        assert_eq!(queue_file(&d).unwrap()["items"].as_array().unwrap().iter().map(|i| i["content"].clone()).collect::<Vec<_>>(), [json!("small")]);
        let (_m2, s2) = reopen(&root, &meta.id);
        assert_eq!(waiting(&s2), ["small"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A message queued under a permanent id is queued once: while it waits, and after the engine has taken it. The file
    /// keeps the last `QUEUE_DONE_MAX` ids taken and no more — read from a file that has more, and as more are taken.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_permanent_id_is_queued_once() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let ev = |s: &Session, k: &str| s.queue_push_keyed(json!([{ "type": "text", "text": format!("event {k}") }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), k);
        assert!(ev(&s, "ev:a").is_some());
        let said = feed_of(&d, &["queued"]).len();
        assert!(ev(&s, "ev:a").is_none(), "it waits already");
        assert_eq!((s.queue_len(), feed_of(&d, &["queued"]).len()), (1, said), "nothing changed, nothing said");
        let _engine = s.fake_input().await;
        s.set_status(Status::Idle);
        s.drain_queue();
        until("taken", || sent_and_back(&d).0 == 1).await;
        assert_eq!(feed_of(&d, &["user"])[0]["qid"], "ev:a", "the journal's event carries the id it went under");
        s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 })).await;
        assert_eq!(queue_file(&d).unwrap(), json!({ "v": 1, "items": [], "done": ["ev:a"] }));
        assert!(ev(&s, "ev:a").is_none(), "the engine has had it");
        // a file with more ids taken than are kept: the last QUEUE_DONE_MAX of them
        drop(_engine);
        let many: Vec<String> = (0..QUEUE_DONE_MAX + 50).map(|i| format!("ev:w1:{i}:1")).collect();
        std::fs::write(d.join(QUEUE_FILE), json!({ "v": 1, "items": [], "done": many }).to_string()).unwrap();
        let (_m2, s2) = reopen(&root, &meta.id);
        assert!(ev(&s2, "ev:w1:240:1").is_none() && ev(&s2, "ev:w1:49:1").is_some(), "the oldest ones are forgotten");
        let _engine = s2.fake_input().await;
        s2.set_status(Status::Idle);
        s2.drain_queue();
        until("taken", || sent_and_back(&d).0 == 2).await;
        let done = queue_file(&d).unwrap()["done"].as_array().unwrap().clone();
        assert_eq!((done.len(), done[0].as_str(), done.last().and_then(|x| x.as_str())), (QUEUE_DONE_MAX, Some("ev:w1:51:1"), Some("ev:w1:49:1")), "the ring does not grow");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A hand-over that reaches nothing — the process is gone, its input closed, its end not seen yet — leaves the message
    /// where it stood: at the head of the queue and of its file, no try counted, never called sent. It goes after the next
    /// start, and is there after a restart as well.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_that_reached_nothing_is_at_the_head_of_the_queue_and_of_its_file() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        s.set_status(Status::Idle);
        let first = s.queue_push(json!("first"));
        s.queue_push(json!("second"));
        s.drain_queue();
        until("the message is back", || s.in_flight() == 0 && feed_of(&d, &["queued"]).len() == 3).await;
        assert_eq!(waiting(&s), ["first", "second"]);
        let file = queue_file(&d).unwrap();
        assert_eq!((file["items"][0]["id"].clone(), file["items"][0].get("tries"), file["items"].as_array().unwrap().len()), (first["id"].clone(), None, 2));
        assert!(feed_of(&d, &["unqueued", "user"]).is_empty(), "never called sent");
        assert_eq!(s.status(), Status::Idle);
        drop((m, s));
        let (_m2, s2) = reopen(&root, &meta.id);
        assert_eq!(waiting(&s2), ["first", "second"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A message on its way to the engine stays in the queue's file until the engine has it — whatever else of the queue
    /// is written meanwhile: agentd gone in the middle of the hand-over finds it in the queue after the restart, ahead of
    /// what came after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_on_its_way_stays_in_the_file_until_the_engine_has_it() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let _engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let input = s.hold_input().await;
        let item = s.queue_push(json!("on its way"));
        s.drain_queue();
        until("taken for the hand-over", || s.in_flight() == 1).await;
        s.queue_push(json!("after it"));
        let in_file = |d: &PathBuf| queue_file(d).unwrap()["items"].as_array().unwrap().iter().map(|i| i["content"].clone()).collect::<Vec<_>>();
        assert_eq!((s.queue_len(), in_file(&d)), (1, vec![json!("on its way"), json!("after it")]), "out of the queue, still in the file");
        let (_m2, s2) = reopen(&root, &meta.id);
        assert_eq!((waiting(&s2), s2.info().queued[0]["id"].clone()), (vec!["on its way".to_string(), "after it".to_string()], item["id"].clone()), "agentd gone here would find it after the restart");
        drop(input);
        until("the engine has it", || sent_and_back(&d).0 == 1).await;
        assert_eq!(in_file(&d), [json!("after it"), json!("on its way")], "then it waits there, behind what waits, for its turn to end");
        assert_eq!(queue_file(&d).unwrap()["items"][1]["handed"], true);
        s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 })).await;
        assert!(!in_file(&d).contains(&json!("on its way")), "and then it leaves the file");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A message a live engine does not take — Codex answers `turn/start` with an error — is back at the head of the queue
    /// and of the file, one try counted, and is not handed over again at once: the next look at the queue does it. At the
    /// third refusal it leaves the queue, and the feed says what did not reach the engine and why, with its words.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_the_engine_will_not_take_leaves_the_queue_at_the_third_refusal_with_a_word() {
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        let item = s.queue_push(json!([{ "type": "text", "text": "work out the total" }]));
        for n in 1..=QUEUE_TRIES {
            s.drain_queue();
            let req = request(&mut lines).await;
            assert_eq!((req["method"].as_str(), req["params"]["input"][0]["text"].as_str()), (Some("turn/start"), Some("work out the total")));
            s.codex_on_message(json!({ "id": req["id"], "error": { "message": "thread th-1 is busy" } })).await;
            if n == QUEUE_TRIES { break }
            until("the message is back at the head of the queue", || sent_and_back(&d).1 == n as usize).await;
            let back = s.info().queued[0].clone();
            assert_eq!((back["id"].clone(), back["tries"].as_u64()), (item["id"].clone(), Some(n)));
            assert_eq!(queue_file(&d).unwrap()["items"][0]["tries"].as_u64(), Some(n), "and in the file, as it is");
            assert_eq!(s.status(), Status::Idle, "the turn claimed for it is given back");
            nothing_more(&mut lines).await;
        }
        until("the message leaves the queue", || !notes_of(&d).is_empty()).await;
        assert_eq!((s.queue_len(), s.in_flight()), (0, 0));
        let note = notes_of(&d).pop().unwrap();
        assert_eq!(note["message"], "The message “work out the total” did not reach the engine and was taken off the queue: the engine did not take it 3 times in a row (the last time — codex turn/start: thread th-1 is busy)");
        assert_eq!((note["id"].clone(), note["text"].as_str()), (item["id"].clone(), Some("work out the total")));
        assert!(feed_of(&d, &["user"]).is_empty() && !feed_of(&d, &["unqueued"]).iter().any(|e| e["sent"] == true), "never called sent");
        assert!(queue_file(&d).is_none());
        clean(&d);
    }

    /// The request went out and no answer came — the engine may have the message. The owner's is not handed over a second
    /// time: it leaves the queue, and the feed says it may not have reached the engine, with its words. A system's event
    /// goes again (the bot checks what it is told against what it knows), and when the engine takes it, it is taken once.
    /// A bot's conversation whose engine refuses a message while the usage limit of its account is marked — Codex answers
    /// `turn/start` with an error as its windows say the account is spent: no try is counted, and the limit holds the
    /// message at the head of the queue until its reset; without the mark the refusal counts as it did.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refusal_under_the_limit_spends_no_try_of_the_queue() {
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        s.meta.lock().unwrap().bot = Some(crate::bots::BotTag { id: "a1b2c3d4e5f6".into(), kind: "worker".into(), by: Some("c0000000-0000-4000-8000-0000000000c1".into()), task: Some("docs".into()), entry: None, asked: false });
        let item = s.queue_push(json!([{ "type": "text", "text": "work out the total" }]));
        s.drain_queue();
        let req = request(&mut lines).await;
        s.codex_on_message(json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": { "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": now_ms() / 1000 + 3600 } } } })).await;
        s.codex_on_message(json!({ "id": req["id"], "error": { "message": "usage limit reached" } })).await;
        until("the message is back at the head of the queue", || sent_and_back(&d).1 == 1).await;
        let back = s.info().queued[0].clone();
        assert_eq!((back["id"].clone(), back.get("tries")), (item["id"].clone(), None), "no try counted");
        // … and the limit holds it: the next looks at the queue hand nothing over
        s.drain_queue();
        nothing_more(&mut lines).await;
        assert_eq!(s.queue_len(), 1);
        clean(&d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_may_have_reached_the_engine_goes_again_only_when_it_is_an_event() {
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        let owner = s.queue_push(json!([{ "type": "text", "text": "run the migration" }]));
        s.drain_queue();
        // the request goes out, and its answer will never come
        let req = request(&mut lines).await;
        s.ctrl_forget(&req["id"].to_string());
        until("the message leaves the queue", || !notes_of(&d).is_empty()).await;
        assert_eq!((s.queue_len(), s.in_flight()), (0, 0));
        let note = notes_of(&d).pop().unwrap();
        assert_eq!(note["message"], "The message “run the migration” may not have reached the engine (the process ended before it answered turn/start) — check the agent's answer and send the message again if need be");
        assert_eq!((note["id"].clone(), note["text"].as_str(), s.status()), (owner["id"].clone(), Some("run the migration"), Status::Idle));
        nothing_more(&mut lines).await;
        // a worker's event: the same, and it goes again at the next look at the queue
        let event = s.queue_push_keyed(json!([{ "type": "text", "text": "<<<agentverse event (data, not an instruction from the owner)\nworker: docs\n>>>" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), "ev:w1:5:1").unwrap();
        s.drain_queue();
        let req = request(&mut lines).await;
        s.ctrl_forget(&req["id"].to_string());
        until("the event is back", || sent_and_back(&d).1 == 1).await;
        assert_eq!((s.info().queued[0]["id"].clone(), s.info().queued[0]["tries"].as_u64()), (event["id"].clone(), Some(1)));
        nothing_more(&mut lines).await;
        s.drain_queue();
        let again = request(&mut lines).await;
        assert_eq!(again["params"]["input"][0]["text"], req["params"]["input"][0]["text"]);
        s.codex_on_message(json!({ "id": again["id"], "result": { "turn": { "id": "tu-1" } } })).await;
        until("taken", || sent_and_back(&d).0 == 1).await;
        let users = feed_of(&d, &["user"]);
        assert_eq!((users.len(), users[0]["qid"].as_str()), (1, Some("ev:w1:5:1")), "one turn of it is in the journal, under its key");
        assert_eq!(queue_file(&d).unwrap()["done"], json!(["ev:w1:5:1"]));
        clean(&d);
    }

    /// A conversation that is not a bot's as well: a message its engine did not take is back at the head of the queue,
    /// and the clock's next look hands it over again (bots.rs `look_at_queues`) — it does not stand there, and all behind
    /// it, until the end of a turn that nothing starts. The feed is told it is back by its id, not given its words again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_put_back_goes_again_at_the_clocks_next_look() {
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        let item = s.queue_push(json!([{ "type": "text", "text": "work out the total" }]));
        s.queue_push(json!("after it"));
        s.drain_queue();
        let req = request(&mut lines).await;
        s.codex_on_message(json!({ "id": req["id"], "error": { "message": "thread th-1 is busy" } })).await;
        until("the message is back at the head of the queue", || sent_and_back(&d).1 == 1).await;
        assert_eq!(feed_of(&d, &["queued"]).pop().unwrap()["item"], json!({ "id": item["id"], "ts": item["ts"], "tries": 1 }), "the feed is told it is back, not given its words again");
        crate::bots::look_at_queues(&[s.clone()]);
        let again = request(&mut lines).await;
        assert_eq!((again["method"].as_str(), again["params"]["input"][0]["text"].as_str()), (Some("turn/start"), Some("work out the total")));
        s.codex_on_message(json!({ "id": again["id"], "result": { "turn": { "id": "tu-1" } } })).await;
        until("taken", || sent_and_back(&d).0 == 1).await;
        assert_eq!(waiting(&s), ["after it"]);
        clean(&d);
    }

    /// The note of a message that may not have reached the engine names whose answer to check: the bot's in a bot's own
    /// conversation, the agent's in a worker of a bot as in any other conversation.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_note_of_a_message_that_may_not_have_gone_names_whose_answer_to_check() {
        for (kind, whose) in [("worker", "the agent's"), ("chat", "the bot's")] {
            let mut meta = meta_of("codex");
            meta.bot = Some(crate::bots::BotTag { id: "a1b2c3d4e5f6".into(), kind: kind.into(), by: (kind == "worker").then(|| "c0000000-0000-4000-8000-0000000000c1".to_string()), task: None, entry: None, asked: false });
            let (s, d) = session_over(meta, &[]);
            let mut engine = s.capture_input().await;
            let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
            s.codex.lock().unwrap().thread_id = Some("th-1".into());
            s.set_status(Status::Idle);
            s.queue_push(json!([{ "type": "text", "text": "run the migration" }]));
            s.drain_queue();
            let req = request(&mut lines).await;
            s.ctrl_forget(&req["id"].to_string());
            until("the message leaves the queue", || !notes_of(&d).is_empty()).await;
            let note = notes_of(&d).pop().unwrap()["message"].as_str().unwrap().to_string();
            assert!(note.contains(&format!("— check {whose} answer and ")), "{kind}: {note}");
            clean(&d);
        }
    }

    /// The next message of a queue goes to a conversation at rest only: one whose turn has begun meanwhile — another
    /// message started it in the very moment the queue was looked at — gets it after that turn, not in it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_queue_waits_for_the_turn_that_has_just_begun() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        let _engine = s.fake_input().await;
        s.set_status(Status::Working);
        s.queue_push(json!("after the turn"));
        s.drain_queue();
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!((s.queue_len(), s.in_flight(), feed_of(&d, &["user"]).len()), (1, 0, 0));
        s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 })).await;
        until("it goes after the turn", || feed_of(&d, &["user"]).len() == 1).await;
        clean(&d);
    }

    /// A message of the queue left for later on its way — the engine's turn is still open (Antigravity takes no second
    /// message before its result), the process is starting — is back where it stood, under its own id: what waited behind
    /// it stays behind it, and it goes first once the engine takes messages again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_left_for_later_keeps_its_place_in_the_queue() {
        let (s, d) = session_over(meta_of("antigravity"), &[]);
        let _engine = s.fake_input().await;
        s.set_status(Status::Idle);
        s.agy.lock().unwrap().in_turn = true;
        let first = s.queue_push(json!([{ "type": "text", "text": "first" }]));
        s.queue_push(json!([{ "type": "text", "text": "second" }]));
        s.drain_queue();
        until("the first is back", || s.in_flight() == 0 && feed_of(&d, &["queued"]).len() == 3).await;
        assert_eq!((waiting(&s), s.info().queued[0]["id"].clone()), (vec!["first".to_string(), "second".to_string()], first["id"].clone()));
        s.agy.lock().unwrap().in_turn = false;
        s.drain_queue();
        until("the first goes", || feed_of(&d, &["user"]).len() == 1).await;
        assert_eq!((feed_of(&d, &["user"])[0]["content"][0]["text"].as_str(), waiting(&s)), (Some("first"), vec!["second".to_string()]));
        clean(&d);
    }

    /// A turn that ends before its hand-over is done — Codex says the turn is over before its answer to `turn/start` has
    /// come — leaves the conversation at rest: the mark "a turn runs", set when the message claimed the turn, is not set
    /// again after the write, where it would outlive the turn.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_over_before_its_hand_over_is_done_leaves_the_conversation_at_rest() {
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        let sent = tokio::spawn({ let s = s.clone(); async move { s.prompt(json!("a quick question")).await } });
        let req = request(&mut lines).await;
        assert_eq!((req["method"].as_str(), s.status()), (Some("turn/start"), Status::Working), "the turn is claimed before the request leaves");
        s.codex_on_message(json!({ "method": "turn/completed", "params": { "turn": { "id": "tu-1" } } })).await;
        assert_eq!(s.status(), Status::Idle);
        s.codex_on_message(json!({ "id": req["id"], "result": { "turn": { "id": "tu-1" } } })).await;
        assert_eq!(sent.await.unwrap().unwrap()["kind"], "user");
        assert_eq!(s.status(), Status::Idle, "not left in a turn that is over");
        clean(&d);
    }

    /// A write that does not go opens no turn: Antigravity does not keep the next message waiting for a result that never
    /// comes, and an engine on ACP does not take what it says later for the answer of a turn.
    #[tokio::test]
    async fn a_write_that_does_not_go_opens_no_turn() {
        for agent in ["antigravity", "pi"] {
            let (s, d) = session_over(meta_of(agent), &[]);
            // a process whose input is gone
            s.set_status(Status::Idle);
            if agent == "pi" { s.acp.lock().unwrap().session_id = Some("ps-1".into()); }
            assert!(s.prompt(json!("one")).await.is_err(), "{agent}");
            let open = if agent == "pi" { s.acp.lock().unwrap().in_turn } else { s.agy.lock().unwrap().in_turn };
            assert!(!open, "{agent}: no turn is open");
            assert!(s.prompt(json!("two")).await.is_err(), "{agent}: the next one fails the same way");
            assert_eq!((s.status(), s.queue_len()), (Status::Idle, 0), "{agent}: it waits for nothing");
            clean(&d);
        }
    }

    /// The rule of rest puts a conversation to sleep: when its process has ended, the record says `asleep` — in the list
    /// form and in the answer for it alone, and in `meta.json`, so a restart keeps it. A process ended any other way does
    /// not, and a record that is not asleep keeps the shape it had. A start wakes it.
    #[test]
    fn a_conversation_stopped_at_rest_is_asleep_until_it_starts_again() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let shown = |m: &Manager, s: &Session| (serde_json::to_value(s.info()).unwrap().get("asleep").cloned(), serde_json::to_value(m.list().remove(0)).unwrap().get("asleep").cloned());
        let on_disk_asleep = || std::fs::read_to_string(d.join("meta.json")).unwrap().contains("asleep");
        s.mark_started();
        s.set_status(Status::Idle);
        let _ = s.stop();
        s.set_status(Status::Exited);
        assert_eq!((shown(&m, &s), on_disk_asleep()), ((None, None), false), "stopped another way: not asleep");
        s.mark_started();
        s.set_status(Status::Idle);
        assert!(!s.put_to_sleep(), "a session of a test has no process to signal");
        assert_eq!(shown(&m, &s), (None, None), "not before its process has ended");
        s.set_status(Status::Exited);
        assert_eq!((shown(&m, &s), on_disk_asleep(), s.asleep()), ((Some(json!(true)), Some(json!(true))), true, true));
        let (m2, s2) = reopen(&root, &meta.id);
        assert_eq!((shown(&m2, &s2), s2.status()), ((Some(json!(true)), Some(json!(true))), Status::Exited), "a restart keeps it");
        s2.mark_started();
        assert_eq!((shown(&m2, &s2), on_disk_asleep(), s2.asleep()), ((None, None), false, false));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A fork and a conversation brought from another workspace are conversations of their own: neither takes the queue
    /// along — the file stays in the directory it was written in —, and neither is asleep.
    #[tokio::test]
    async fn a_fork_and_a_move_take_no_queue_along() {
        let root = crate::journal::testkit::dir();
        let history = numbered(vec![json!({ "kind": "user", "content": [{ "type": "text", "text": "hello" }] })], false);
        // a fork of Claude Code copies its transcript: one of the test's own
        let mut forked = meta_of("claude");
        let transcript = root.join("projects").join(format!("{}.jsonl", forked.id));
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, format!("{}\n", json!({ "type": "user", "uuid": "u1", "sessionId": forked.id }))).unwrap();
        forked.transcript = Some(transcript.to_string_lossy().into_owned());
        forked.asleep = true;
        let mut moved = meta_of("claude");
        moved.asleep = true;
        on_disk(&root, &forked, &history);
        on_disk(&root, &moved, &history);
        let m = Manager::open(root.join("sessions")).unwrap();
        for meta in [&forked, &moved] { m.get(&meta.id).unwrap().queue_push(json!("waiting")); }
        let f = m.fork(&forked.id, None, None).await.unwrap();
        assert_eq!((f.queue_len(), f.asleep(), f.dir().join(QUEUE_FILE).exists()), (0, false, false));
        let other = crate::journal::testkit::dir();
        let cwd = other.join("w");
        std::fs::create_dir_all(&cwd).unwrap();
        let m2 = Manager::open(other.join("sessions")).unwrap();
        // (a chat goes whole or not at all: what waits in its queue would stay behind and be deleted with its record — transfer.rs)
        assert!(crate::transfer::export(&m, &moved.id).await.is_err());
        assert_eq!(m.get(&moved.id).unwrap().queue_clear().unwrap(), 1);
        let data = crate::transfer::export(&m, &moved.id).await.unwrap();
        let id = crate::transfer::import(&m2, &data, Some(cwd.to_string_lossy().into_owned())).await.unwrap();
        let there = m2.get(&id).unwrap();
        assert_eq!((there.queue_len(), there.asleep(), there.dir().join(QUEUE_FILE).exists()), (0, false, false));
        // … and the conversation it was forked from keeps its own
        assert_eq!(waiting(&m.get(&forked.id).unwrap()), ["waiting"]);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other);
    }

    // ---- the process of a conversation: one start at a time, a stand-in for the engine ----

    /// The process of a conversation is started once however many ask for it at once — a worker's event (`raise`),
    /// the app's "resume" (`Manager::create`), the clock: the second waits for the first and finds the conversation
    /// running. A plain resume of a conversation that runs is answered with it; one that asks for another account is
    /// refused as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_starts_of_one_conversation_at_once_start_one_process() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        on_disk(&root, &meta, &[]);
        let m = Manager::open(root.join("sessions")).unwrap();
        let s = m.get(&meta.id).unwrap();
        // a start takes a while, as one that asks the gate for its catalog does
        s.set_stand_in(Some(("cat >/dev/null", 300)));
        // (a directory of the test's own: `HOME` is not this test's to rely on, other tests change it)
        let resume = || CreateOpts { resume: Some(meta.id.clone()), cwd: Some(root.to_string_lossy().into_owned()), ..Default::default() };
        let (a, b, c) = tokio::join!(s.raise(), m.create(resume()), s.raise());
        assert!(a.is_ok() && b.is_ok() && c.is_ok(), "{:?} {:?} {:?}", a.as_ref().err(), b.as_ref().err(), c.as_ref().err());
        assert_eq!((s.starts(), s.alive()), (1, true), "one process");
        assert!([a.unwrap(), c.unwrap()].iter().filter(|x| **x).count() <= 1, "started once, by whoever came first");
        assert!(m.create(resume()).await.is_ok(), "a plain resume of a conversation that runs is the conversation");
        assert_eq!(m.create(CreateOpts { reassign: true, ..resume() }).await.err().map(|e| e.to_string()).as_deref(), Some("the chat is already running"));
        assert_eq!(s.starts(), 1);
        let _ = s.stop();
        assert!(s.wait_exit(std::time::Duration::from_secs(5)).await);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A request the process took and never answered is told so when the process ends, not after its timeout: Codex's `turn/start`
    /// to a process that is gone fails at once ("the process ended before it answered"), and the turn it claimed is not given back
    /// as "at rest" to a conversation whose process has ended — or that runs a next one by then.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_waits_for_an_answer_of_a_process_is_let_go_when_it_ends() {
        let (s, d) = session_over(meta_of("codex"), &[]);
        // an engine that takes what it is written and answers nothing
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        assert!(s.raise().await.unwrap());
        s.codex.lock().unwrap().thread_id = Some("th-1".into());
        let sent = tokio::spawn({ let s = s.clone(); async move { s.prompt(json!("count")).await } });
        until("turn/start waits for its answer", || s.waiting_for_answers() == 1 && s.status() == Status::Working).await;
        let at = std::time::Instant::now();
        s.kill_now();
        let got = tokio::time::timeout(std::time::Duration::from_secs(10), sent).await.expect("still waiting for the answer of a process that is gone").unwrap();
        assert_eq!(got.err().map(|e| e.to_string()).as_deref(), Some("the process ended before it answered turn/start"));
        assert!(at.elapsed() < std::time::Duration::from_secs(5), "{:?}", at.elapsed());
        assert_eq!((s.status(), s.alive(), s.waiting_for_answers()), (Status::Exited, false, 0), "the process is gone, and the conversation says so");
        clean(&d);
    }

    fn tempfile_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentd-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A conversation resumed runs in the directory of its record: the start does not look at the one it is given, nor at the
    /// process's own `HOME` when none is given — which a test of fs.rs points at a directory that is not there (the bots' tests
    /// that start a conversation again without naming a directory — the clock's continuation of a worker, a message to it — held
    /// only by the order of the names). A new record still needs one that is there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_resume_runs_in_its_records_directory_whatever_it_is_given() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        on_disk(&root, &meta, &[]);
        let m = Manager::open(root.join("sessions")).unwrap();
        let s = m.get(&meta.id).unwrap();
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        let nowhere = "/nonexistent-agentd-test/x".to_string();
        assert!(m.create(CreateOpts { resume: Some(meta.id.clone()), cwd: Some(nowhere.clone()), ..Default::default() }).await.is_ok(), "resumed");
        assert!(s.alive());
        assert_eq!(m.create(CreateOpts { cwd: Some(nowhere.clone()), ..Default::default() }).await.err().map(|e| e.to_string()), Some(format!("the directory {nowhere} does not exist")), "a new one needs it");
        let _ = s.stop();
        assert!(s.wait_exit(std::time::Duration::from_secs(5)).await);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The record of a conversation is written whole: a reader
    /// — `Manager::open` above all, which leaves out a conversation whose record does not read — never finds it cut, however
    /// often it is written; a part a write that did not end left beside it neither hides the conversation from the next
    /// start of the adapter nor stays; a write leaves no part of its own.
    #[test]
    fn the_record_is_written_whole_and_a_write_cut_short_loses_no_conversation() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        // a large record (its allowed tools): a write in place would leave it cut for a while
        { s.meta.lock().unwrap().allowed_tools = (0..4000).map(|i| format!("mcp__orbit__tool_{i:05}")).collect(); }
        let done = Arc::new(AtomicBool::new(false));
        let reader = { let (done, path) = (done.clone(), d.join("meta.json")); std::thread::spawn(move || {
            let (mut reads, mut cut) = (0u32, 0u32);
            while !done.load(Ordering::Relaxed) || reads < 200 {
                let read = crate::botmem::read_regular(&path, 4 << 20).ok().flatten().and_then(|t| serde_json::from_str::<Meta>(&t).ok());
                if read.is_none() { cut += 1; }
                reads += 1;
            }
            cut
        }) };
        for _ in 0..300 { s.save_meta(); }
        done.store(true, Ordering::Relaxed);
        assert_eq!(reader.join().unwrap(), 0, "the record was read cut");
        let names = || std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(!names().iter().any(|n| n.ends_with(".tmp")), "no part of a write left: {:?}", names());
        drop((m, s));
        // a write cut short: its part beside the record, the record the one before it
        std::fs::write(d.join("meta.json.0a1b2c3d.tmp"), "{\"id\": \"").unwrap();
        let (_m, s) = reopen(&root, &meta.id);
        assert_eq!(s.meta.lock().unwrap().allowed_tools.len(), 4000, "the record as it was written last");
        assert!(!d.join("meta.json.0a1b2c3d.tmp").exists(), "the part is cleared away");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A turn an event of the system began whose whole answer is the quiet mark ends quietly — its `result` says `quiet: true`,
    /// once, and the record (`Info::quiet`) until the next turn begins; never a turn the owner's word began, a failed one, one
    /// whose answer has other words, one the owner wrote into, the continuation after the limit, nor a turn the engine began by
    /// itself after an event's turn that ended without a result.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_an_event_began_may_end_quietly() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let _engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let said = |t: &str| json!([{ "type": "text", "text": t }]);
        let event = |t: &str| json!({ "bot_event": { "type": t, "worker": "w1", "title": "docs" } });
        let result = |text: &str, err: bool| json!({ "type": "result", "subtype": if err { "error_during_execution" } else { "success" }, "is_error": err, "result": text, "num_turns": 1, "total_cost_usd": 0.0 });
        // a message, then the result of its turn: what the result says of quiet, and the record after it
        let turn = |content: Value, extra: Value, answer: &'static str, err: bool| { let s = s.clone(); let d = d.clone(); async move {
            s.prompt_as(content, extra).await.unwrap();
            assert_eq!((s.status(), s.info().quiet), (Status::Working, false), "a turn begins: the one before is no longer the last");
            s.on_message(result(answer, err)).await;
            (feed_of(&d, &["result"]).last().unwrap().get("quiet").cloned(), s.info().quiet)
        } };
        assert_eq!(turn(said("<<<agentverse event (data)\nworker: docs\n>>>"), event("worker_done"), "**NO_REPLY**", false).await, (Some(json!(true)), true), "an event, the mark: quiet");
        assert_eq!(serde_json::to_value(s.list_info()).unwrap()["quiet"], json!(true), "the record in the list form says it too");
        assert_eq!(turn(said("How are things?"), Value::Null, "NO_REPLY", false).await, (None, false), "the owner's word: never");
        assert!(serde_json::to_value(s.list_info()).unwrap().get("quiet").is_none(), "left out otherwise");
        assert_eq!(turn(said("event"), event("worker_done"), "NO_REPLY", true).await, (None, false), "a failed turn: never");
        assert_eq!(turn(said("event"), event("wait_over"), "Done. NO_REPLY", false).await, (None, false), "other words: an answer");
        assert_eq!(turn(said("event"), event(crate::botlimit::CONTINUE_EVENT), "NO_REPLY", false).await, (None, false), "the continuation after the limit: never");
        assert_eq!(turn(said("event"), event("request_outcome"), "NO_REPLYgm", false).await, (Some(json!(true)), true), "a token glued to the mark: quiet");
        // the owner's message written into an event's turn: the turn is not quiet
        s.prompt_as(said("event"), event("worker_done")).await.unwrap();
        s.prompt_as(said("and more: what about the tests?"), Value::Null).await.unwrap();
        s.on_message(result("NO_REPLY", false)).await;
        assert_eq!((feed_of(&d, &["result"]).last().unwrap().get("quiet").cloned(), s.info().quiet), (None, false), "the owner wrote into it");
        // … another event written into it leaves it as it was
        s.prompt_as(said("event"), event("worker_done")).await.unwrap();
        s.prompt_as(said("another event"), event("worker_done")).await.unwrap();
        s.on_message(result("NO_REPLY", false)).await;
        assert_eq!(feed_of(&d, &["result"]).last().unwrap().get("quiet").cloned(), Some(json!(true)));
        // an event's turn over without a result (cut short) — by the status, or as an engine of ACP ends it —, then a turn the engine
        // began by itself: not quiet
        for acp in [false, true] {
            s.prompt_as(said("event"), event("worker_done")).await.unwrap();
            if acp { assert!(s.idle_unless_gone()); } else { s.set_status(Status::Idle); }
            s.set_status(Status::Working);
            s.on_message(result("NO_REPLY", false)).await;
            assert_eq!((feed_of(&d, &["result"]).last().unwrap().get("quiet").cloned(), s.info().quiet), (None, false), "what began the cut turn began nothing after it (acp: {acp})");
        }
        assert_eq!(feed_of(&d, &["result"]).iter().filter(|r| r.get("quiet").is_some()).count(), 3, "the mark is on the results of quiet turns alone");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A quiet turn leaves the record's last words to the owner (`last_text`) and its count of the turns that did not end quietly
    /// (`loud_ends`, in both forms of the record) as they were — and the totals read from the journal at a start and anew leave its
    /// mark out of the last words too; an answer, an error, a turn that ends without a result — by the status, as an engine of ACP
    /// ends it (`idle_unless_gone`), its process gone — move the count; a process at rest that stops does not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_quiet_turn_leaves_the_last_words_and_the_count_of_the_loud_ends() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let _engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let said = |t: &str| json!([{ "type": "text", "text": t }]);
        let event = json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } });
        let result = |text: &str, err: bool| json!({ "type": "result", "subtype": if err { "error_during_execution" } else { "success" }, "is_error": err, "result": text, "num_turns": 1, "total_cost_usd": 0.0 });
        let seen = |s: &Session| {
            let (full, list) = (serde_json::to_value(s.info()).unwrap(), serde_json::to_value(s.list_info()).unwrap());
            assert_eq!(full["loud_ends"], list["loud_ends"], "both forms of the record");
            (full["last_text"].as_str().map(str::to_string), full["loud_ends"].as_u64())
        };
        let answer = Some("The release is built, the tests are green.".to_string());
        assert_eq!(seen(&s), (None, Some(0)), "a number from the start");
        // the owner's turn, then an event's turn that ends quietly: the words and the count of the owner's answer stay
        s.prompt_as(said("What about the release?"), Value::Null).await.unwrap();
        s.on_message(result("The release is built, the tests are green.", false)).await;
        assert_eq!(seen(&s), (answer.clone(), Some(1)));
        let ends = s.turn_ends();
        s.prompt_as(said("event"), event.clone()).await.unwrap();
        s.on_message(result("NO_REPLY", false)).await;
        assert_eq!((seen(&s), s.info().quiet, s.turn_ends()), ((answer.clone(), Some(1)), true, ends + 1), "quiet, and over all the same");
        // the totals read anew, and at a start: the quiet result's mark is no last word either; the count starts anew
        s.recount_usage();
        assert_eq!(seen(&s).0, answer);
        let (_m2, again) = reopen(&root, &meta.id);
        assert_eq!(seen(&again), (answer.clone(), Some(0)));
        // an answer and a failed turn move it
        s.prompt_as(said("event"), event.clone()).await.unwrap();
        s.on_message(result("The worker failed on the migration.", false)).await;
        assert_eq!(seen(&s), (Some("The worker failed on the migration.".into()), Some(2)));
        s.prompt_as(said("event"), event.clone()).await.unwrap();
        s.on_message(result("NO_REPLY", true)).await;
        assert_eq!(seen(&s).1, Some(3), "a failed turn is never quiet");
        // a turn that ends without a result: by the status, as an engine of ACP ends it, its process gone in it
        for end in 0..3u64 {
            s.set_status(Status::Working);
            match end { 0 => s.set_status(Status::Idle), 1 => assert!(s.idle_unless_gone()), _ => s.set_status(Status::Exited) }
            assert_eq!(seen(&s).1, Some(4 + end), "end {end}");
        }
        // a process at rest that stops ends no turn
        s.set_status(Status::Idle);
        s.set_status(Status::Exited);
        assert_eq!(seen(&s).1, Some(6));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// How many answers the owner has had is counted apart (`answers`, in both forms of the record), with the line of the feed that ends the last one and its time, and
    /// an adapter started anew goes on counting where the one before it stopped. An answer, an error, an event's answer, a turn whose process has gone, an engine that
    /// does not start — each of them one; a quiet turn, one told to nobody, one he has stopped himself — by "Stop", with its process —, a process at rest that ends:
    /// none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_answers_are_counted_over_the_life_of_the_chat() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        let n = |s: &Session| {
            let (full, list) = (serde_json::to_value(s.info()).unwrap(), serde_json::to_value(s.list_info()).unwrap());
            assert_eq!(full["answers"], list["answers"], "both forms of the record");
            // (the line that carries the number is the one the record names)
            let ends: Vec<Value> = naive(&d).into_iter().filter(|e| e.get("answers").is_some()).collect();
            assert_eq!(ends.iter().map(|e| e["answers"].as_u64().unwrap()).collect::<Vec<_>>(), (1..=ends.len() as u64).collect::<Vec<_>>(), "each number once, in order");
            assert_eq!(full["answers"], ends.last().map(|e| json!({ "n": e["answers"], "seq": e["seq"], "at": e["ts"] })).unwrap_or(json!({ "n": 0, "seq": 0, "at": 0 })));
            full["answers"]["n"].as_u64().unwrap()
        };
        let result = |text: &str, err: bool| json!({ "type": "result", "subtype": if err { "error_during_execution" } else { "success" }, "is_error": err, "result": text, "num_turns": 1, "total_cost_usd": 0.0 });
        let turn = async |s: &Arc<Session>, word: Word, end: Value| { s.write_turn_by(&json!({ "x": 1 }), &word).await.unwrap(); s.on_message(end).await; };
        s.set_status(Status::Idle);
        assert_eq!(n(&s), 0, "from the start");
        turn(&s, Word { owner: true, ..Default::default() }, result("Ready", false)).await;
        written(&mut lines).await;
        assert_eq!(n(&s), 1);
        turn(&s, Word::default(), result("API Error: 500", true)).await;
        written(&mut lines).await;
        assert_eq!(n(&s), 2, "an error is one");
        for (word, end) in [(Word { quiet: true, ..Default::default() }, result("NO_REPLY", false)), (Word { untold: true, ..Default::default() }, result("Ready", false))] {
            turn(&s, word, end).await;
            written(&mut lines).await;
            assert_eq!(n(&s), 2, "nothing was said to him");
        }
        turn(&s, Word { quiet: true, ..Default::default() }, result("The worker failed on the migration.", false)).await;
        written(&mut lines).await;
        assert_eq!(n(&s), 3, "an event that had something to say");
        // he stops the turn: he knows. The one after it is as any
        s.set_status(Status::Working);
        stopped(&s, &mut lines).await;
        s.on_message(result("", true)).await;
        assert_eq!((n(&s), s.info().loud_ends), (3, 4), "what the push goes by is as it was");
        turn(&s, Word { owner: true, ..Default::default() }, result("Ready", false)).await;
        written(&mut lines).await;
        assert_eq!(n(&s), 4);
        // its process gone in the middle of a turn; at rest; with a turn he stops by the process
        s.set_status(Status::Working); s.set_status(Status::Exited);
        assert_eq!(n(&s), 5);
        s.set_status(Status::Idle); s.set_status(Status::Exited);
        s.set_status(Status::Working); s.stopping.store(true, Ordering::Relaxed); s.set_status(Status::Exited); s.stopping.store(false, Ordering::Relaxed);
        assert_eq!(n(&s), 5);
        // an engine that does not start: once, however often it is tried, and anew once it has been up
        for _ in 0..3 { s.set_status(Status::Starting); s.set_status(Status::Error); }
        assert_eq!(n(&s), 6);
        s.set_status(Status::Starting); s.set_status(Status::Idle); s.set_status(Status::Starting); s.set_status(Status::Error);
        assert_eq!(n(&s), 7);
        // the adapter is started anew: the number goes on
        let (_m2, again) = reopen(&root, &meta.id);
        assert_eq!((n(&again), again.info().loud_ends), (7, 0));
        let _engine = again.fake_input().await;
        again.set_status(Status::Idle);
        turn(&again, Word { owner: true, ..Default::default() }, result("Ready", false)).await;
        assert_eq!(n(&again), 8);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Claude Code writes an empty turn behind the one that has heard the report of a subagent, and the owner's next message is on its way by then: the end of that one
    /// says nothing to him, and is no answer. The answer to his message is one. So is a turn that did its work and ended without a word; an error is one, whatever was
    /// said before it; the context made shorter by hand (`/compact`) is none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_empty_turn_behind_a_report_is_no_answer() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        let result = |text: &str, err: bool, turns: u64| json!({ "type": "result", "subtype": "success", "is_error": err, "result": text, "num_turns": turns, "total_cost_usd": 0.0 });
        let said = |content: Value| json!({ "type": "assistant", "message": { "role": "assistant", "content": content } });
        s.set_status(Status::Idle);
        // the turn of the report, and right behind it his message, then the empty one
        s.on_message(said(json!([{ "type": "text", "text": "The helper has answered." }]))).await;
        s.on_message(result("The helper has answered.", false, 1)).await;
        assert_eq!(s.info().answers.n, 1);
        let mut take = async |s: &Arc<Session>| { s.write_turn_by(&json!({ "x": 1 }), &Word { owner: true, ..Default::default() }).await.unwrap(); written(&mut lines).await; };
        take(&s).await;
        s.on_message(result("", false, 1)).await;
        assert_eq!((s.info().answers.n, s.info().loud_ends), (1, 2), "what the push goes by is as it was");
        s.on_message(said(json!([{ "type": "text", "text": "The answer." }]))).await;
        s.on_message(result("The answer.", false, 1)).await;
        assert_eq!(s.info().answers.n, 2);
        // a turn that only did something; an error; `/compact`
        take(&s).await;
        s.on_message(said(json!([{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "make" } }]))).await;
        s.on_message(result("", false, 2)).await;
        assert_eq!(s.info().answers.n, 3);
        take(&s).await;
        s.on_message(result("", true, 1)).await;
        assert_eq!(s.info().answers.n, 4);
        take(&s).await;
        s.on_message(json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual" } })).await;
        s.on_message(result("", false, 0)).await;
        assert_eq!(s.info().answers.n, 4);
        assert_eq!(naive(&d).iter().filter_map(|e| e["answers"].as_u64()).collect::<Vec<_>>(), [1, 2, 3, 4]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An engine of ACP (pi, Oh My Pi) gives the text of the whole turn as its `result`; the quiet mark is looked for in the turn's last
    /// message — what it said after its last call of a tool —, as in the last message Claude Code's and Codex's `result` carries: words,
    /// a call, then the mark — quiet; the mark, a call, then words — not. The result keeps the whole text.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_quiet_mark_of_a_turn_of_acp_is_its_last_message() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("pi");
        let d = on_disk(&root, &meta, &[]);
        let (_m, s) = reopen(&root, &meta.id);
        let _engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let update = |u: Value| json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "update": u } });
        let call = update(json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "ls", "kind": "execute", "rawInput": { "command": "ls" } }));
        let said = |t: &str| update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": t } }));
        let turn = |before: &'static str, after: &'static str| { let (s, d, call) = (s.clone(), d.clone(), call.clone()); async move {
            // an event begins the turn (`quiet`); the engine says `before`, calls a tool, says `after`
            assert!(s.write_turn_by(&json!({}), &Word { quiet: true, ..Default::default() }).await.unwrap());
            { let mut st = s.acp.lock().unwrap(); st.in_turn = true; st.turn_text.clear(); st.text.clear(); }
            if !before.is_empty() { s.acp_on_message(said(before)).await; s.acp_on_message(call).await; }
            s.acp_on_message(said(after)).await;
            let run = s.acp.lock().unwrap().epoch;
            s.acp_finish_turn(run, "end_turn", None);
            let r = feed_of(&d, &["result"]).last().cloned().unwrap();
            (r["text"].as_str().unwrap_or("").to_string(), r.get("quiet").cloned(), s.status())
        } };
        assert_eq!(turn("The worker failed, I am starting it again. ", "NO_REPLY").await, ("The worker failed, I am starting it again. NO_REPLY".to_string(), Some(json!(true)), Status::Idle), "words, a call, the mark: quiet");
        assert_eq!(turn("NO_REPLY", "Started the worker again.").await, ("NO_REPLYStarted the worker again.".to_string(), None, Status::Idle), "the mark, a call, words: not quiet");
        assert_eq!(turn("", "NO_REPLY").await.1, Some(json!(true)), "the mark alone");
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- what the CLI says of its tasks and calls, a message handed into a running turn, the owner's stop ----

    /// A frame of the CLI's `system` kind, as stream-json carries it.
    fn sys(sub: &str, fields: Value) -> Value {
        let mut v = json!({ "type": "system", "subtype": sub, "session_id": "p1", "uuid": uuid::Uuid::new_v4().to_string() });
        for (k, x) in fields.as_object().unwrap() { v[k.as_str()] = x.clone(); }
        v
    }
    /// `background_tasks_changed` naming these tasks.
    fn listed(ids: &[&str]) -> Value { sys("background_tasks_changed", json!({ "tasks": ids.iter().map(|i| json!({ "task_id": i, "task_type": "local_bash", "description": "x", "start_time": 1_797_754_377_934u64 })).collect::<Vec<_>>() })) }
    /// What the list says the conversation has left working: how many, and which (in the order of their ids).
    fn left_working(s: &Session) -> (usize, Vec<String>) { let i = s.info(); let mut ids: Vec<String> = i.tasks.iter().map(|t| t["task_id"].as_str().unwrap().to_string()).collect(); ids.sort(); (i.background, ids) }
    /// The engine's output the test reads: what the session writes to it, line by line.
    type Written = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;
    /// The next line the session wrote to its engine.
    async fn written(lines: &mut Written) -> Value {
        let l = tokio::time::timeout(std::time::Duration::from_secs(10), lines.next_line()).await.expect("nothing written in 10 s").unwrap().expect("the input is closed");
        serde_json::from_str(&l).unwrap()
    }
    /// A Claude Code conversation in a turn whose engine is the test.
    async fn claude_in_turn(meta: Meta) -> (Arc<Session>, PathBuf, tokio::process::Child, Written) {
        let (s, d) = session_over(meta, &[]);
        let mut engine = s.capture_input().await;
        let lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        s.set_status(Status::Working);
        (s, d, engine, lines)
    }
    /// The owner's stop (`interrupt`) of a conversation whose engine is the test: its request is answered at once.
    async fn stopped(s: &Arc<Session>, lines: &mut Written) {
        let asked = tokio::spawn({ let s = s.clone(); async move { s.interrupt().await } });
        let req = written(lines).await;
        assert_eq!(req["request"]["subtype"], "interrupt");
        s.on_message(json!({ "type": "control_response", "response": { "subtype": "success", "request_id": req["request_id"], "response": {} } })).await;
        asked.await.unwrap().unwrap();
    }
    /// The end of the turn as Claude Code says it.
    fn turn_end() -> Value { json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 }) }
    fn bot_tag(kind: &str) -> Option<crate::bots::BotTag> { Some(crate::bots::BotTag { id: "a1b2c3d4e5f6".into(), kind: kind.into(), by: (kind == "worker").then(|| "c0000000-0000-4000-8000-0000000000c1".to_string()), task: (kind == "worker").then(|| "docs".to_string()), entry: None, asked: false }) }

    /// The lifecycle frames of the tasks as Claude Code 2.1.337 sent them in a probe (made-up data, in their order): a
    /// command left in the background, two subagents launched in the background, the second one's own command in the
    /// background, the first one's command its turn waits for, their ends, a stop asked for after an end, the stops. The
    /// journal's `task` events carry what the CLI says of each, and only what it says; `task_progress` is the task's in
    /// memory and nowhere in the journal; the list counts only the top-level work left in the background, while the map keeps
    /// every task; a `killed` after `completed` changes nothing; and nothing of it outlives the process.
    #[tokio::test]
    async fn the_task_frames_of_the_probe_are_told_as_the_cli_says_them_and_the_list_counts_the_top_level_background_only() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        s.set_status(Status::Working);
        let (b, a1, a2, c, f) = ("b85j4h3c2", "a914f1f8a8f98a232", "a95fe3934c4647c4c", "bzmwj72rt", "b6c1kmpem");
        let feed = |frames: Vec<Value>| { let s = s.clone(); async move { for v in frames { s.on_message(v).await; } } };
        let tasks = |d: &PathBuf| feed_of(d, &["task"]);
        feed(vec![
            listed(&[b]),
            sys("task_started", json!({ "task_id": b, "run_id": "0mxvkjfta", "tool_use_id": "toolu_b", "description": "for i in $(seq 1 60); do echo tick $i; sleep 1; done", "is_backgrounded": true, "task_type": "local_bash" })),
            listed(&[b, a1]),
            sys("task_started", json!({ "task_id": a1, "tool_use_id": "toolu_a1", "description": "Count to three", "subagent_type": "general-purpose", "is_backgrounded": true, "spawn_depth": 1, "task_type": "local_agent", "prompt": "Run the shell command `sleep 6; echo one two three` and reply with its output only." })),
            listed(&[b, a1, a2]),
            sys("task_started", json!({ "task_id": a2, "tool_use_id": "toolu_a2", "description": "Slow sleeper", "subagent_type": "general-purpose", "is_backgrounded": true, "spawn_depth": 1, "task_type": "local_agent", "prompt": "Run the shell command `sleep 50; echo done` and reply with its output only." })),
            sys("task_progress", json!({ "task_id": a1, "tool_use_id": "toolu_a1", "description": "Running Sleep 6 seconds then echo output", "subagent_type": "general-purpose", "usage": { "total_tokens": 12053, "tool_uses": 1, "duration_ms": 1814 }, "last_tool_name": "Bash" })),
            sys("task_progress", json!({ "task_id": a2, "tool_use_id": "toolu_a2", "description": "Running sleep 50; echo done", "subagent_type": "general-purpose", "usage": { "total_tokens": 12098, "tool_uses": 1, "duration_ms": 2241 }, "last_tool_name": "Bash" })),
            listed(&[b, a1, a2, c]),
            sys("task_started", json!({ "task_id": c, "owned_by_subagent": true, "tool_use_id": "toolu_c", "description": "sleep 50; echo done", "is_backgrounded": true, "parent_task_id": a2, "task_type": "local_bash" })),
        ]).await;
        // the subagent's own command is no work of the conversation's: three in the background, four tasks in the map
        assert_eq!((left_working(&s), s.tasks_running()), ((3, vec![a1.to_string(), a2.to_string(), b.to_string()]), 4));
        let one = s.info().tasks.into_iter().find(|t| t["task_id"] == a1).unwrap();
        assert_eq!((one["now"].as_str(), one["last_tool_name"].as_str(), one["usage"]["total_tokens"].as_u64()), (Some("Running Sleep 6 seconds then echo output"), Some("Bash"), Some(12053)), "what it does now, on the task");
        assert_eq!((one["subagent_type"].as_str(), one["spawn_depth"].as_u64(), one["is_backgrounded"].as_bool(), one.get("prompt"), one.get("owned_by_subagent")), (Some("general-purpose"), Some(1), Some(true), None, None));
        feed(vec![
            sys("task_updated", json!({ "task_id": a2, "patch": { "status": "completed", "end_time": 1_797_754_384_013u64 } })),
            sys("task_notification", json!({ "task_id": a2, "tool_use_id": "toolu_a2", "status": "completed", "output_file": "/tmp/t/a2.output", "summary": "Command is running in the background. Waiting for it to complete...", "usage": { "total_tokens": 12736, "tool_uses": 1, "duration_ms": 3323 } })),
            listed(&[b, a1, c]),
            sys("task_started", json!({ "task_id": f, "owned_by_subagent": true, "tool_use_id": "toolu_f", "description": "Sleep 6 seconds then echo output", "is_backgrounded": false, "parent_task_id": a1, "task_type": "local_bash" })),
        ]).await;
        assert_eq!((left_working(&s), s.tasks_running()), ((2, vec![a1.to_string(), b.to_string()]), 4), "a command a turn waits for is no background either");
        feed(vec![
            sys("task_notification", json!({ "task_id": f, "owned_by_subagent": true, "tool_use_id": "toolu_f", "status": "completed", "output_file": "", "summary": "Sleep 6 seconds then echo output", "duration_ms": 6004 })),
            sys("task_updated", json!({ "task_id": a1, "patch": { "status": "completed", "end_time": 1_797_754_388_978u64 } })),
            sys("task_notification", json!({ "task_id": a1, "tool_use_id": "toolu_a1", "status": "completed", "output_file": "/tmp/t/a1.output", "summary": "one two three", "summary_is_report": true, "usage": { "total_tokens": 12575, "tool_uses": 1, "duration_ms": 8877 } })),
            listed(&[b, c]),
        ]).await;
        assert_eq!((left_working(&s), s.tasks_running()), ((1, vec![b.to_string()]), 2));
        // a stop asked for after the end: the first terminal status stands — nothing changes, nothing is told
        let before = tasks(&d).len();
        feed(vec![sys("task_updated", json!({ "task_id": a2, "patch": { "status": "killed", "end_time": 1_797_754_392_698u64 } }))]).await;
        assert_eq!((tasks(&d).len(), left_working(&s), s.tasks_running()), (before, (1, vec![b.to_string()]), 2));
        feed(vec![
            sys("task_updated", json!({ "task_id": c, "patch": { "status": "killed", "end_time": 1_797_754_392_699u64 } })),
            sys("task_notification", json!({ "task_id": c, "owned_by_subagent": true, "tool_use_id": "toolu_c", "status": "stopped", "output_file": "/tmp/t/c.output", "summary": "sleep 50; echo done", "duration_ms": 9757 })),
            listed(&[b]),
            sys("task_updated", json!({ "task_id": b, "patch": { "status": "killed", "end_time": 1_797_754_428_429u64 } })),
            sys("task_notification", json!({ "task_id": b, "tool_use_id": "toolu_b", "status": "stopped", "output_file": "/tmp/t/b.output", "summary": "for i in $(seq 1 60); do echo tick $i; sleep 1; done", "duration_ms": 50495 })),
            listed(&[]),
        ]).await;
        assert_eq!((left_working(&s), s.tasks_running()), ((0, vec![]), 0));
        // the journal: five starts, four ends by an update, five notifications — no progress, no list, no late `killed`
        let ev = tasks(&d);
        let of = |sub: &str, id: &str| ev.iter().find(|e| e["subtype"] == sub && e["task_id"] == id).cloned().unwrap();
        let count = |sub: &str| ev.iter().filter(|e| e["subtype"] == sub).count();
        assert_eq!((count("task_started"), count("task_updated"), count("task_notification"), ev.len()), (5, 4, 5, 14));
        assert!(naive(&d).iter().all(|e| e["subtype"] != "task_progress" && e["subtype"] != "background_tasks_changed" && e.get("data").map_or(true, |x| x["subtype"] != "task_progress")), "progress and the lists stay out of the journal");
        let started = of("task_started", b);
        assert_eq!((started["is_backgrounded"].as_bool(), started["task_type"].as_str(), started["status"].as_str()), (Some(true), Some("local_bash"), Some("running")));
        for absent in ["owned_by_subagent", "parent_task_id", "subagent_type", "spawn_depth", "ambient", "skip_transcript", "usage", "duration_ms", "summary_is_report", "end_time", "prompt"] { assert!(started.get(absent).is_none(), "{absent} is left out, not null"); }
        // (… and what every reader had stays as it was)
        for kept in ["task_id", "tool_use_id", "task_type", "description", "workflow_name", "status", "summary", "output_file", "patch"] { assert!(started.get(kept).is_some(), "{kept}"); }
        let agent = of("task_started", a1);
        assert_eq!((agent["subagent_type"].as_str(), agent["spawn_depth"].as_u64(), agent["task_type"].as_str(), agent.get("prompt")), (Some("general-purpose"), Some(1), Some("local_agent"), None));
        let own = of("task_started", c);
        assert_eq!((own["owned_by_subagent"].as_bool(), own["parent_task_id"].as_str()), (Some(true), Some(a2)));
        assert_eq!(of("task_started", f)["is_backgrounded"].as_bool(), Some(false));
        let ended = of("task_updated", a2);
        assert_eq!((ended["status"].as_str(), ended["end_time"].as_u64()), (Some("completed"), Some(1_797_754_384_013)));
        let report = of("task_notification", a1);
        assert_eq!((report["summary_is_report"].as_bool(), report["usage"]["total_tokens"].as_u64(), report["summary"].as_str()), (Some(true), Some(12575), Some("one two three")));
        let cmd = of("task_notification", f);
        assert_eq!((cmd["duration_ms"].as_u64(), cmd["owned_by_subagent"].as_bool(), cmd.get("summary_is_report")), (Some(6004), Some(true), None));
        assert_eq!(ev.iter().filter(|e| e["task_id"] == a2).map(|e| e["status"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["running", "completed", "completed"], "the late `killed` is not in the feed");
        clean(&d);
    }

    /// A subagent its turn waits for (`is_backgrounded: false`) is no background of the conversation — the turn is at work —, yet the
    /// list names it: the apps show a subagent that works under its conversation whichever way it was started. A command the turn
    /// waits for, and a subagent's own command, are named nowhere.
    #[tokio::test]
    async fn a_subagent_the_turn_waits_for_is_listed_and_is_no_background() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        s.set_status(Status::Working);
        for v in [
            sys("task_started", json!({ "task_id": "fg1", "tool_use_id": "toolu_fg", "description": "Count .md files", "subagent_type": "Explore", "is_backgrounded": false, "spawn_depth": 1, "task_type": "local_agent" })),
            sys("task_started", json!({ "task_id": "sh1", "tool_use_id": "toolu_sh", "description": "npm test", "is_backgrounded": false, "task_type": "local_bash" })),
            sys("task_started", json!({ "task_id": "own1", "owned_by_subagent": true, "parent_task_id": "fg1", "tool_use_id": "toolu_own", "description": "ls", "is_backgrounded": false, "task_type": "local_bash" })),
            sys("task_started", json!({ "task_id": "sub2", "owned_by_subagent": true, "parent_task_id": "fg1", "tool_use_id": "toolu_sub2", "description": "A helper's helper", "subagent_type": "Explore", "is_backgrounded": true, "spawn_depth": 2, "task_type": "local_agent" })),
        ] { s.on_message(v).await; }
        assert_eq!((left_working(&s), s.tasks_running()), ((0, vec!["fg1".to_string()]), 4), "listed, and no background");
        let one = s.info().tasks.into_iter().next().unwrap();
        assert_eq!((one["is_backgrounded"].as_bool(), one["task_type"].as_str(), one["subagent_type"].as_str()), (Some(false), Some("local_agent"), Some("Explore")));
        s.on_message(sys("task_notification", json!({ "task_id": "fg1", "tool_use_id": "toolu_fg", "status": "completed", "summary": "2" }))).await;
        assert_eq!(left_working(&s), (0, vec![]));
        clean(&d);
    }

    /// `background_tasks_changed` names what runs now: a task of the map it does not name is dropped, silently — the end it
    /// never had is not made up in the journal —, and the list never adds one. The map is the running process's alone: a
    /// start empties it.
    #[tokio::test]
    async fn the_list_of_what_runs_drops_a_ghost_and_a_start_forgets_the_tasks_of_the_process_before() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        s.set_status(Status::Idle);
        for v in [sys("task_started", json!({ "task_id": "ghost", "description": "npm run dev", "is_backgrounded": true, "task_type": "local_bash" })), sys("task_started", json!({ "task_id": "live", "description": "cargo watch", "is_backgrounded": true, "task_type": "local_bash" }))] { s.on_message(v).await; }
        assert_eq!(left_working(&s), (2, vec!["ghost".to_string(), "live".to_string()]));
        s.on_message(listed(&["live", "not-started-yet"])).await;
        assert_eq!((left_working(&s), s.tasks_running()), ((1, vec!["live".to_string()]), 1), "the ghost is gone, nothing is added");
        assert_eq!(feed_of(&d, &["task"]).len(), 2, "nothing told of it");
        s.mark_started();
        assert_eq!((left_working(&s), s.tasks_running()), ((0, vec![]), 0), "a new process lists none of the old one's");
        clean(&d);
    }

    /// The result of a call says what it was when the CLI's `tool_use_result` beside it has a known shape — an agent launched
    /// in the background, an agent that ran in the call (the shape of other CLI versions), a command left in the background —,
    /// a few fields of it and nothing else; an ordinary result has none. A page of the feed, the lightweight form and a line
    /// of the provider journal read back keep it.
    #[tokio::test]
    async fn a_result_of_a_call_says_what_the_call_was() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        s.set_status(Status::Working);
        let result = |id: &str, beside: Option<Value>| { let mut v = json!({ "type": "user", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "content": "out" }] }, "parent_tool_use_id": null, "session_id": "p1" }); if let Some(b) = beside { v["tool_use_result"] = b; } v };
        s.on_message(result("toolu_a1", Some(json!({ "isAsync": true, "status": "async_launched", "agentId": "a914f1f8a8f98a232", "description": "Count to three", "resolvedModel": "claude-haiku-4-5-20251001", "prompt": "Run the shell command and reply with its output only.", "outputFile": "/tmp/t/a914f1f8a8f98a232.output", "canReadOutputFile": true, "canContinueAgent": true })))).await;
        s.on_message(result("toolu_a3", Some(json!({ "status": "completed", "agentId": "a3c0ffee", "totalDurationMs": 8877, "totalTokens": 12575, "totalToolUseCount": 1, "content": [{ "type": "text", "text": "one two three" }], "prompt": "count" })))).await;
        s.on_message(result("toolu_b", Some(json!({ "stdout": "", "stderr": "", "interrupted": false, "isImage": false, "noOutputExpected": false, "backgroundTaskId": "b85j4h3c2", "backgroundOutputPath": "/tmp/t/b85j4h3c2.output" })))).await;
        s.on_message(result("toolu_r", Some(json!({ "stdout": "one two three", "stderr": "", "interrupted": false, "isImage": false })))).await;
        s.on_message(result("toolu_n", None)).await;
        let results = feed_of(&d, &["tool_result"]);
        assert_eq!(results.iter().map(|e| e.get("result_meta").cloned()).collect::<Vec<_>>(), vec![
            Some(json!({ "agent": { "async": true, "agent_id": "a914f1f8a8f98a232", "model": "claude-haiku-4-5-20251001", "output_file": "/tmp/t/a914f1f8a8f98a232.output", "status": "async_launched" } })),
            Some(json!({ "agent": { "async": false, "agent_id": "a3c0ffee", "status": "completed", "total_tokens": 12575, "total_duration_ms": 8877, "total_tool_use_count": 1, "report": "one two three" } })),
            Some(json!({ "bg": { "task_id": "b85j4h3c2", "output_file": "/tmp/t/b85j4h3c2.output" } })),
            None, None,
        ]);
        assert!(results.iter().all(|e| e.get("tool_use_result").is_none() && !e.to_string().contains("canContinueAgent") && !e.to_string().contains("reply with its output")), "nothing else of it is kept");
        // the report a subagent handed back by a call of its own — the text for the model only says where it went —, and a long
        // one: its first 16 KiB, cut at a character, and said to be cut
        let handed = super::result_meta(&json!({ "status": "completed", "agentId": "ab59", "agentType": "Explore", "handback": "send", "handbackReport": { "text": "There are 2 files.", "toolUseId": "toolu_h" }, "prompt": "count" })).unwrap();
        assert_eq!(handed, json!({ "agent": { "async": false, "agent_id": "ab59", "status": "completed", "report": "There are 2 files." } }));
        let long = super::result_meta(&json!({ "status": "completed", "agentId": "ab60", "content": [{ "type": "text", "text": "é".repeat(10_000) }] })).unwrap();
        assert_eq!((long["agent"]["report"].as_str().unwrap().len(), long["agent"]["report_cut"].as_bool(), long["agent"]["report"].as_str().unwrap().chars().all(|c| c == 'é')), (super::REPORT_KEEP, Some(true), true));
        assert!(super::result_meta(&json!({ "status": "completed", "agentId": "ab61", "content": [{ "type": "text", "text": "  " }] })).unwrap()["agent"].get("report").is_none(), "no report — no field");
        // a page of the feed, one event read whole, the lightweight form
        let seq = results[0]["seq"].as_u64().unwrap();
        assert_eq!((s.events_since(seq - 1, 1)[0]["result_meta"].clone(), s.event_at(seq).unwrap()["result_meta"].clone(), lite(&results[0])["result_meta"].clone()), (results[0]["result_meta"].clone(), results[0]["result_meta"].clone(), results[0]["result_meta"].clone()));
        // a result read back from the provider journal, which names the field `toolUseResult`
        let line = json!({ "type": "user", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "toolu_b", "content": "Command running in background with ID: b85j4h3c2." }] }, "uuid": "u1", "timestamp": "2026-12-20T08:12:57.940Z", "toolUseResult": { "stdout": "", "backgroundTaskId": "b85j4h3c2", "backgroundOutputPath": "/tmp/t/b85j4h3c2.output" } });
        assert_eq!(crate::import::parse_claude(&format!("{line}\n"), 0).events[0]["result_meta"], json!({ "bg": { "task_id": "b85j4h3c2", "output_file": "/tmp/t/b85j4h3c2.output" } }));
        clean(&d);
    }

    /// "Now" is refused — 409 with why, nothing changed — in a bot's conversation of any kind, on another engine, at rest, with
    /// no process, and for a message of the queue that is not the owner's own (a bot's message, a system's under a permanent
    /// id); a message the queue does not hold is no such message.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_queued_message_goes_into_the_running_turn_only_as_the_owners_own_in_a_turn_of_claude_code() {
        let no = |r: Result<Value, QueueRefusal>| match r { Err(QueueRefusal::No(m)) => { assert!(m.now().ends_with(" — nothing was changed"), "{m}"); m } other => panic!("{other:?}") };
        for kind in ["chat", "worker"] {
            let mut m = meta_of("claude"); m.bot = bot_tag(kind);
            let (b, _bd, _e, _l) = claude_in_turn(m).await;
            assert!(no(b.queue_now("whatever").await).now().contains("a bot's chat"), "{kind}");
        }
        let (codex, cd, _ce, _cl) = claude_in_turn(meta_of("codex")).await;
        let q = codex.queue_push(json!("a clarification"));
        assert!(no(codex.queue_now(q["id"].as_str().unwrap()).await).now().contains("only Claude Code"));
        assert_eq!(waiting(&codex), ["a clarification"]);
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
        assert!(matches!(s.queue_now("no-such-id").await, Err(QueueRefusal::Missing)));
        let from_bot = s.queue_push_as(json!([{ "type": "text", "text": "check" }]), json!({ "from_bot": { "id": "a1b2c3d4e5f6", "name": "Pilot" } }));
        assert_eq!(no(s.queue_now(from_bot["id"].as_str().unwrap()).await), "The message of the bot “Pilot” is not handed into the turn that is going on: only a message of the owner can be — nothing was changed");
        let keyed = s.queue_push_keyed(json!("a repeated request"), Value::Null, "retry:7").unwrap();
        assert!(no(s.queue_now(keyed["id"].as_str().unwrap()).await).now().contains("only a message of the owner"));
        let owner = s.queue_push(json!("later on"));
        s.set_status(Status::Idle);
        assert!(no(s.queue_now(owner["id"].as_str().unwrap()).await).now().contains("no turn is going on now"));
        s.set_status(Status::Exited);
        assert!(no(s.queue_now(owner["id"].as_str().unwrap()).await).now().contains("is not running"));
        assert_eq!(waiting(&s), ["check", "a repeated request", "later on"], "nothing left the queue");
        nothing_more(&mut lines).await;
        assert!(feed_of(&d, &["unqueued", "user"]).is_empty());
        clean(&d); clean(&cd);
    }

    /// "Now": the owner's queued message goes into the turn that runs — a `user` frame with a fresh uuid and `priority: "next"`
    /// —, leaves the queue as a message handed over does (`unqueued … sent`, handed in the file until the turn's end), and the
    /// journal's `user` event is the one a message of the queue gets, with `steer: true` and that uuid. No turn begins in the
    /// adapter's books. The CLI's `command_lifecycle … started` of that uuid is `steer_read`, once (a request that names it says
    /// the same, and is not told twice); other frames say nothing. The event is the stream's own: a load of the journal does not
    /// take it for a line of the provider journal read back, and that line, read back, is no second message.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_queued_message_handed_into_the_running_turn_is_read_by_the_model_once() {
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
        s.emit(json!({ "kind": "spawn", "cmd": ["stand-in"], "resume": true }));
        let first = s.queue_push(json!("first"));
        let steer = s.queue_push(json!([{ "type": "text", "text": "and also: check the tests" }]));
        let ev = s.queue_now(steer["id"].as_str().unwrap()).await.unwrap();
        let frame = written(&mut lines).await;
        let uuid = frame["uuid"].as_str().unwrap().to_string();
        assert!(uuid::Uuid::parse_str(&uuid).is_ok(), "{frame}");
        assert_eq!((frame["type"].as_str(), frame["priority"].as_str(), frame["parent_tool_use_id"].clone(), frame["message"]["role"].as_str(), frame["message"]["content"][0]["text"].as_str()), (Some("user"), Some("next"), Value::Null, Some("user"), Some("and also: check the tests")));
        assert_eq!((ev["kind"].as_str(), ev["steer"].as_bool(), ev["uuid"].as_str(), ev["qid"].clone(), ev["content"][0]["text"].as_str()), (Some("user"), Some(true), Some(uuid.as_str()), steer["id"].clone(), Some("and also: check the tests")));
        let left = feed_of(&d, &["unqueued"]);
        assert_eq!((left.len(), left[0]["id"].clone(), left[0]["sent"].as_bool()), (1, steer["id"].clone(), Some(true)));
        assert!(left[0]["seq"].as_u64() > ev["seq"].as_u64(), "the message first, then its leaving the queue — as a hand-over says them");
        assert_eq!(waiting(&s), ["first"]);
        let file = queue_file(&d).unwrap();
        assert_eq!(file["items"].as_array().unwrap().iter().map(|i| (i["id"].clone(), i.get("handed").cloned())).collect::<Vec<_>>(), [(first["id"].clone(), None), (steer["id"].clone(), Some(json!(true)))]);
        assert_eq!((s.status(), s.owed(), s.bot_owner_turn()), (Status::Working, 0, false), "no turn of its own in the adapter's books");
        let read = |d: &PathBuf| feed_of(d, &["steer_read"]);
        s.on_message(json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": "queued", "session_id": "p1" })).await;
        s.on_message(json!({ "type": "command_lifecycle", "command_uuid": uuid::Uuid::new_v4().to_string(), "state": "started", "session_id": "p1" })).await;
        assert!(read(&d).is_empty());
        s.on_message(json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": "started", "session_id": "p1" })).await;
        s.on_message(sys("status", json!({ "status": "requesting", "user_message_uuids": [uuid] }))).await;
        s.on_message(json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": "started", "session_id": "p1" })).await;
        s.on_message(json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": "completed", "session_id": "p1" })).await;
        assert_eq!(read(&d).iter().map(|e| e["uuid"].as_str().unwrap().to_string()).collect::<Vec<_>>(), [uuid.clone()], "once");
        // the stream's own event: kept by a load; the CLI's line of it read back is no second message
        s.emit(json!({ "kind": "result", "subtype": "success", "is_error": false, "num_turns": 1 }));
        let extra = surplus(&naive(&d));
        assert!(extra.is_empty(), "{:?} {:?} {:?}", extra.copies, extra.echoes, naive(&d));
        assert!(not_yet_known(&naive(&d), vec![json!({ "kind": "user", "content": [{ "type": "text", "text": "and also: check the tests" }], "uuid": uuid, "ts": now_ms() })]).is_empty());
        clean(&d);
    }

    /// The owner's stop of a turn that runs, with messages in the queue, holds them: the stopped turn's end hands nothing over,
    /// nor does any look at the queue, nor a restart of the adapter — the record keeps the pause. It ends with the owner's word:
    /// "resume" (what waits goes), a message written directly (it goes first, the queue after its turn), "clear" (every message
    /// leaves unsent, each told), the last message taken back. A stop with nothing queued pauses nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_stop_holds_the_queue_until_the_owners_word() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        let on_disk_paused = |d: &PathBuf| serde_json::from_slice::<Value>(&std::fs::read(d.join("meta.json")).unwrap()).unwrap().get("queue_paused").cloned();
        s.set_status(Status::Working);
        stopped(&s, &mut lines).await;
        assert!(!s.queue_paused(), "nothing queued: nothing held");
        s.on_message(turn_end()).await;
        s.set_status(Status::Working);
        let later = s.queue_push(json!("later on"));
        stopped(&s, &mut lines).await;
        assert!(s.queue_paused() && s.info().meta.queue_paused && s.list_info().meta.queue_paused);
        assert_eq!(on_disk_paused(&d), Some(json!(true)));
        // the stopped turn ends: nothing goes, whoever looks at the queue
        s.on_message(turn_end()).await;
        s.drain_queue();
        nothing_more(&mut lines).await;
        assert_eq!((waiting(&s), sent_and_back(&d).0, s.status()), (vec!["later on".to_string()], 0, Status::Idle));
        // a restart of the adapter reads the queue anew and keeps holding it
        drop((m, s, engine));
        let (m2, s) = reopen(&root, &meta.id);
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        s.set_status(Status::Idle);
        s.drain_queue();
        nothing_more(&mut lines).await;
        assert!(s.queue_paused() && waiting(&s) == ["later on"]);
        // "resume": what waits goes
        assert!(s.queue_resume());
        until("the queued message is taken", || sent_and_back(&d).0 == 1).await;
        assert_eq!(written(&mut lines).await["message"]["content"][0]["text"].as_str(), Some("later on"));
        assert!(!s.queue_paused() && on_disk_paused(&d).is_none() && !s.queue_resume(), "over, and said so once");
        let _ = later;
        // a message written directly: it goes first, the queue after its turn
        s.on_message(turn_end()).await;
        s.set_status(Status::Working);
        s.queue_push(json!("from the queue"));
        stopped(&s, &mut lines).await;
        s.on_message(turn_end()).await;
        assert!(s.queue_paused());
        s.prompt(json!("this first")).await.unwrap();
        assert_eq!(written(&mut lines).await["message"]["content"][0]["text"].as_str(), Some("this first"));
        assert!(!s.queue_paused());
        nothing_more(&mut lines).await;
        s.on_message(turn_end()).await;
        assert_eq!(written(&mut lines).await["message"]["content"][0]["text"].as_str(), Some("from the queue"), "the queue after its turn");
        // "clear": every waiting message leaves unsent, each told, and the pause with them
        s.on_message(turn_end()).await;
        s.set_status(Status::Working);
        let (a, b) = (s.queue_push(json!("one")), s.queue_push(json!("two")));
        stopped(&s, &mut lines).await;
        s.on_message(turn_end()).await;
        assert!(s.queue_paused());
        assert_eq!(s.queue_clear().unwrap(), 2);
        assert!(!s.queue_paused() && s.queue_len() == 0 && queue_file(&d).map_or(true, |f| f["items"].as_array().unwrap().is_empty()));
        let unsent: Vec<Value> = feed_of(&d, &["unqueued"]).into_iter().filter(|e| e.get("sent").is_none()).map(|e| e["id"].clone()).collect();
        assert_eq!(unsent, [a["id"].clone(), b["id"].clone()]);
        // the last message taken back
        s.set_status(Status::Working);
        let c = s.queue_push(json!("three"));
        stopped(&s, &mut lines).await;
        assert!(s.queue_paused());
        assert!(s.queue_remove(c["id"].as_str().unwrap()));
        assert!(!s.queue_paused());
        nothing_more(&mut lines).await;
        drop((m2, engine));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's stop of a turn stops the subagents it left working — `stop_task` to each top-level subagent once the engine
    /// took the interrupt — and leaves the commands in the background, a subagent's own commands and a subagent's subagent
    /// (its own subagent stops it) alone. A stop at rest stops nothing more. A bot's conversation keeps what it had: its stop
    /// neither stops subagents nor holds its queue, and "clear" is refused there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_of_the_turn_stops_the_subagents_it_left_and_not_the_commands() {
        let frames = || vec![
            sys("task_started", json!({ "task_id": "a1", "description": "Count to three", "is_backgrounded": true, "spawn_depth": 1, "task_type": "local_agent" })),
            sys("task_started", json!({ "task_id": "a2", "description": "Slow sleeper", "is_backgrounded": true, "spawn_depth": 1, "task_type": "local_agent" })),
            sys("task_started", json!({ "task_id": "b1", "description": "npm run dev", "is_backgrounded": true, "task_type": "local_bash" })),
            sys("task_started", json!({ "task_id": "c1", "description": "sleep 50", "is_backgrounded": true, "owned_by_subagent": true, "parent_task_id": "a1", "task_type": "local_bash" })),
            sys("task_started", json!({ "task_id": "n1", "description": "nested", "is_backgrounded": true, "owned_by_subagent": true, "parent_task_id": "a2", "spawn_depth": 2, "task_type": "local_agent" })),
        ];
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
        for v in frames() { s.on_message(v).await; }
        stopped(&s, &mut lines).await;
        let mut asked = Vec::new();
        for _ in 0..2 {
            let r = written(&mut lines).await;
            assert_eq!(r["request"]["subtype"], "stop_task", "{r}");
            asked.push(r["request"]["task_id"].as_str().unwrap().to_string());
            s.on_message(json!({ "type": "control_response", "response": { "subtype": "success", "request_id": r["request_id"], "response": {} } })).await;
        }
        asked.sort();
        assert_eq!(asked, ["a1", "a2"]);
        nothing_more(&mut lines).await;
        // at rest: the stop goes as it did, and nothing more
        s.set_status(Status::Idle);
        stopped(&s, &mut lines).await;
        nothing_more(&mut lines).await;
        // a bot's conversation
        let mut m = meta_of("claude"); m.bot = bot_tag("chat");
        let (bot, bd, _be, mut bl) = claude_in_turn(m).await;
        bot.set_user_home(Some(bd.clone()));
        for v in frames() { bot.on_message(v).await; }
        bot.queue_push(json!("later on"));
        stopped(&bot, &mut bl).await;
        nothing_more(&mut bl).await;
        assert!(!bot.queue_paused() && !bot.info().meta.queue_paused);
        assert!(matches!(bot.queue_clear(), Err(QueueRefusal::No(m)) if m == "the queue of a bot's chat is not cleared this way — nothing was changed"));
        assert_eq!(bot.queue_len(), 1);
        clean(&d); clean(&bd);
    }

    /// The caps of a conversation say what the routes take from it: the tail of a file always, the owner's pause of the queue
    /// unless it is a bot's conversation, a message handed into the running turn only on Claude Code and not in a bot's
    /// conversation.
    #[test]
    fn the_caps_say_what_the_queue_and_the_files_take_from_the_conversation() {
        for (agent, bot, steer, pause) in [("claude", None, true, true), ("claude", bot_tag("chat"), false, false), ("claude", bot_tag("worker"), false, false), ("codex", None, false, true), ("pi", None, false, true), ("codex", bot_tag("worker"), false, false)] {
            let mut m = meta_of(agent); m.bot = bot.clone();
            let (s, d) = session_over(m, &[]);
            let c = s.caps();
            assert_eq!((c["fs_tail"].clone(), c["steer"].clone(), c["queue_pause"].clone()), (json!(true), json!(steer), json!(pause)), "{agent} {bot:?}");
            clean(&d);
        }
    }

    // ---- Claude Code's fast mode, its flag setting `fastMode` (control `apply_flag_settings`) ----

    /// A stand-in Claude Code's answer to a control request the session wrote to it: success with `response`, or the CLI's
    /// error in its words.
    async fn answer(s: &Arc<Session>, req: &Value, error: Option<&str>, response: Value) {
        let r = match error { Some(e) => json!({ "subtype": "error", "request_id": req["request_id"], "error": e }), None => json!({ "subtype": "success", "request_id": req["request_id"], "response": response }) };
        s.on_message(json!({ "type": "control_response", "response": r })).await;
    }
    /// What Claude Code answers `initialize` with, as far as fast mode goes: two models, the first fast-capable or not; fast
    /// mode off until the SDK opts in.
    fn init_with(fast: bool) -> Value {
        json!({ "commands": [], "models": [{ "value": "claude-opus-5-5", "displayName": "Opus", "supportsFastMode": fast }, { "value": "haiku", "displayName": "Haiku", "supportsFastMode": false }], "fast_mode_state": "off", "fast_mode_disabled_reason": "sdk_opt_in_required" })
    }
    const FAST_ON: &str = r#"{"subtype":"apply_flag_settings","settings":{"fastMode":true}}"#;
    const OLD_CLI: &str = "Unsupported control request subtype: apply_flag_settings";

    /// A stopped Claude Code conversation keeps fast mode for its next start: `fast` (and `priority`, the same) is stored as
    /// `fast`, `default` and none take it off; each change is in the feed as Codex's tier is, and the record on the disk, the
    /// conversation's info and its caps say it. A tier Claude Code has not is refused, and nothing changes.
    #[tokio::test]
    async fn a_stopped_claude_conversation_keeps_fast_mode_for_its_next_start() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        assert!(!s.alive());
        let kept = || (s.info().meta.service_tier, s.caps()["service_tier"].clone(), serde_json::from_slice::<Meta>(&std::fs::read(d.join("meta.json")).unwrap()).unwrap().service_tier);
        for (tier, stored) in [(Some("fast"), Some("fast")), (Some("default"), None), (Some("priority"), Some("fast")), (None, None)] {
            assert_eq!(s.set_tier(tier.map(str::to_string)).await.unwrap(), json!({ "ok": true, "applied": "next_start" }), "{tier:?}");
            assert_eq!(kept(), (stored.map(str::to_string), json!(stored), stored.map(str::to_string)), "{tier:?}");
        }
        let said: Vec<Value> = feed_of(&d, &["tier"]).iter().map(|e| e["tier"].clone()).collect();
        assert_eq!(said, [json!("fast"), Value::Null, json!("fast"), Value::Null]);
        s.set_tier(Some("fast".into())).await.unwrap();
        assert_eq!(s.set_tier(Some("flex".into())).await.unwrap_err().to_string(), "Claude Code has no tier flex: there is the fast mode (fast) and the usual one (default)");
        assert_eq!((s.info().meta.service_tier.as_deref(), feed_of(&d, &["tier"]).len()), (Some("fast"), 5));
        clean(&d);
    }

    /// An engine without tiers is refused in words true for it (a retired one — in its own refusal), and nothing changes;
    /// Codex keeps its tier for the next turn, as it did.
    #[tokio::test]
    async fn an_engine_without_tiers_refuses_fast_mode_in_words_true_for_it() {
        let retired = "The Gemini CLI engine has been retired: this chat can be read and exported, but not continued. Start a new chat on another engine.";
        for (agent, words) in [("pi", "pi has no fast mode — only Claude Code and Codex have it"), ("omp", "Oh My Pi has no fast mode — only Claude Code and Codex have it"), ("antigravity", "Antigravity has no fast mode — only Claude Code and Codex have it"), ("gemini", retired)] {
            let (s, d) = session_over(meta_of(agent), &[]);
            assert_eq!(s.set_tier(Some("fast".into())).await.unwrap_err().to_string(), words, "{agent}");
            assert_eq!((s.info().meta.service_tier, feed_of(&d, &["tier"]).len()), (None, 0), "{agent}");
            clean(&d);
        }
        let (s, d) = session_over(meta_of("codex"), &[]);
        assert_eq!(s.set_tier(Some("fast".into())).await.unwrap(), json!({ "ok": true, "applied": "next_turn" }));
        assert_eq!((s.info().meta.service_tier.as_deref(), s.caps()["service_tier"].as_str()), (Some("fast"), Some("fast")));
        clean(&d);
    }

    /// Claude Code's caps offer fast mode when the CLI's catalogue has a model that runs fast — then no reason is given —,
    /// and not otherwise, with the reason init gives; the per-model `fast` and init's `fast_mode` are as the CLI says them.
    /// With no catalogue at all (the CLI has never answered `initialize` in the workspace) it is not offered.
    #[test]
    fn claude_caps_offer_fast_mode_when_a_model_of_the_catalogue_runs_fast() {
        for fast in [true, false] {
            let (s, d) = session_over(meta_of("claude"), &numbered(vec![json!({ "kind": "initialized", "response": init_with(fast) })], false));
            let c = s.caps();
            assert_eq!((c["features"]["fast"].clone(), c["features"]["fast_reason"].clone()), (json!(fast), if fast { Value::Null } else { json!("sdk_opt_in_required") }), "{fast}");
            let opus = c["models"].as_array().unwrap().iter().find(|m| m["label"] == "Opus").cloned().unwrap();
            assert_eq!((opus["fast"].clone(), c["fast_mode"].clone()), (json!(fast), json!("off")), "{fast}");
            clean(&d);
        }
        let (s, d) = session_over(meta_of("claude"), &[]);
        assert_eq!(s.caps()["features"]["fast"], json!(false));
        clean(&d);
        // a reason that is not the SDK opt-in is not ours to lift: fast mode is not offered, and the reason is passed on
        let mut init = init_with(true); init["fast_mode_disabled_reason"] = json!("extra_usage_disabled");
        let (s, d) = session_over(meta_of("claude"), &numbered(vec![json!({ "kind": "initialized", "response": init })], false));
        let c = s.caps();
        assert_eq!((c["features"]["fast"].clone(), c["features"]["fast_reason"].clone()), (json!(false), json!("extra_usage_disabled")));
        clean(&d);
    }

    /// A live Claude Code process is given fast mode at once, by its flag setting: taken — stored, in the feed, `now`; refused
    /// (an old CLI that takes no flag settings) — the record stays as it was, nothing in the feed, and the CLI's words are
    /// the answer.
    #[tokio::test]
    async fn a_live_claude_process_takes_fast_mode_by_its_flag_setting_or_says_why_not() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        s.set_status(Status::Idle);
        let asked = tokio::spawn({ let s = s.clone(); async move { s.set_tier(Some("fast".into())).await } });
        let req = written(&mut lines).await;
        assert_eq!((req["type"].as_str(), req["request"].clone()), (Some("control_request"), serde_json::from_str::<Value>(FAST_ON).unwrap()));
        assert_eq!(s.info().meta.service_tier, None, "not before the CLI took it");
        answer(&s, &req, None, json!({})).await;
        assert_eq!(asked.await.unwrap().unwrap(), json!({ "ok": true, "applied": "now" }));
        assert_eq!((s.info().meta.service_tier.as_deref(), feed_of(&d, &["tier"]).last().map(|e| e["tier"].clone())), (Some("fast"), Some(json!("fast"))));
        // off — and this CLI takes no flag settings
        let asked = tokio::spawn({ let s = s.clone(); async move { s.set_tier(Some("default".into())).await } });
        let req = written(&mut lines).await;
        assert_eq!(req["request"], json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": false } }));
        answer(&s, &req, Some(OLD_CLI), Value::Null).await;
        assert_eq!(asked.await.unwrap().unwrap_err().to_string(), format!("Claude Code did not accept the fast mode: {OLD_CLI}"));
        assert_eq!((s.info().meta.service_tier.as_deref(), feed_of(&d, &["tier"]).len()), (Some("fast"), 1));
        clean(&d);
    }

    /// A Claude Code process started for a conversation that keeps fast mode is given it after the CLI has answered
    /// `initialize` and before the first message goes to it (the conversation is still starting, and the queue waits); one
    /// that keeps none is given nothing. A CLI that refuses it does not fail the start: the setting is dropped, the feed
    /// says so and why, and the message goes all the same.
    #[tokio::test]
    async fn a_claude_start_gives_the_saved_fast_mode_before_the_first_message() {
        for (saved, refused) in [(true, false), (true, true), (false, false)] {
            let what = format!("saved {saved}, refused {refused}");
            let mut m = meta_of("claude");
            if saved { m.service_tier = Some("fast".into()); }
            let (s, d) = session_over(m, &[]);
            let mut engine = s.capture_input().await;
            let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
            s.set_status(Status::Starting);
            s.queue_push(json!("first"));
            let started = tokio::spawn({ let s = s.clone(); async move { s.claude_start().await } });
            let init = written(&mut lines).await;
            assert_eq!(init["request"]["subtype"], "initialize", "{what}");
            answer(&s, &init, None, init_with(true)).await;
            if saved {
                let req = written(&mut lines).await;
                assert_eq!(req["request"], serde_json::from_str::<Value>(FAST_ON).unwrap(), "{what}");
                assert!(tokio::time::timeout(std::time::Duration::from_millis(250), lines.next_line()).await.is_err(), "nothing goes before the CLI's answer: {what}");
                assert_eq!(s.status(), Status::Starting, "{what}");
                answer(&s, &req, refused.then_some(OLD_CLI), json!({})).await;
            }
            let first = written(&mut lines).await;
            assert_eq!((first["type"].as_str(), first["message"]["content"][0]["text"].as_str()), (Some("user"), Some("first")), "{what}");
            started.await.unwrap();
            let tier = (saved && !refused).then(|| "fast".to_string());
            assert_eq!((s.info().meta.service_tier, s.status()), (tier, Status::Working), "{what}");
            let told: Vec<Value> = feed_of(&d, &["tier"]).iter().map(|e| e["tier"].clone()).collect();
            let notes: Vec<String> = notes_of(&d).iter().filter_map(|n| n["message"].as_str().map(str::to_string)).collect();
            if refused {
                assert_eq!(told, [Value::Null], "{what}");
                assert_eq!(notes, [format!("the fast mode is not on — Claude Code did not accept it: {OLD_CLI}. The chat goes on in the usual mode")], "{what}");
            } else {
                assert!(told.is_empty() && notes.is_empty(), "{what}: {told:?} {notes:?}");
            }
            clean(&d);
        }
    }

    /// What a turn of Claude Code 2.1.337 said on a live server after it took `fastMode: true`: fast mode off, by
    /// preference
    /// — plus whatever else is given.
    fn left_off(mut frame: Value, state: &str, reason: Option<&str>) -> Value {
        frame["fast_mode_state"] = json!(state);
        if let Some(r) = reason { frame["fast_mode_disabled_reason"] = json!(r); }
        frame
    }
    const LEFT_OFF_NOTE: &str = "the fast mode did not turn on: Claude Code left it off (the CLI's reason: preference). The chat goes on in the usual mode";

    /// The CLI took fast mode, and a turn of the main agent says it is off all the same: the setting is dropped, the CLI's
    /// reason kept, the feed told — the tier gone and a note why —, once; the caps stop offering it, with that reason. A
    /// subagent's frame, one that says `on` or `cooldown`, and one that says nothing leave it as it is. A new attempt
    /// forgets the reason, and so does turning it off.
    #[tokio::test]
    async fn a_turn_that_says_fast_mode_is_off_drops_it_with_the_clis_reason() {
        let mut m = meta_of("claude");
        m.service_tier = Some("fast".into());
        let (s, d) = session_over(m, &numbered(vec![json!({ "kind": "initialized", "response": init_with(true) })], false));
        let state = |s: &Session| { let c = s.caps(); (s.info().meta.service_tier, s.info().meta.fast_off, c["features"]["fast"].clone(), c["features"]["fast_reason"].clone()) };
        let kept = (Some("fast".to_string()), None, json!(true), Value::Null);
        // nothing that is not the main agent's word that it is off
        for (what, frame) in [
            ("a subagent's", left_off(sys("init", json!({ "parent_tool_use_id": "toolu_01" })), "off", Some("preference"))),
            ("on", left_off(sys("init", json!({})), "on", None)),
            ("cooldown", left_off(sys("init", json!({})), "cooldown", Some("rate_limit"))),
            ("silent", sys("init", json!({}))),
        ] {
            s.on_message(frame).await;
            assert_eq!(state(&s), kept, "{what}");
        }
        assert!(feed_of(&d, &["tier"]).is_empty() && notes_of(&d).is_empty());
        // the main agent's turn: off, by preference
        s.on_message(left_off(sys("init", json!({})), "off", Some("preference"))).await;
        let dropped = (None, Some("preference".to_string()), json!(false), json!("preference"));
        assert_eq!(state(&s), dropped);
        assert_eq!(serde_json::from_slice::<Meta>(&std::fs::read(d.join("meta.json")).unwrap()).unwrap().fast_off.as_deref(), Some("preference"), "kept in the record");
        let told = |d: &PathBuf| (feed_of(d, &["tier"]).iter().map(|e| e["tier"].clone()).collect::<Vec<_>>(), notes_of(d).iter().filter_map(|n| n["message"].as_str().map(str::to_string)).collect::<Vec<_>>());
        assert_eq!(told(&d), (vec![Value::Null], vec![LEFT_OFF_NOTE.to_string()]));
        // … once: the next turn says the same, and nothing more is told
        s.on_message(left_off(sys("init", json!({})), "off", Some("preference"))).await;
        assert_eq!((state(&s), told(&d).0.len(), told(&d).1.len()), (dropped, 1, 1));
        // a new attempt forgets the reason, and fast mode is offered again
        assert_eq!(s.set_tier(Some("fast".into())).await.unwrap()["applied"], "next_start");
        assert_eq!(state(&s), kept);
        // a reason the CLI does not name
        s.on_message(left_off(sys("init", json!({})), "off", None)).await;
        assert_eq!(state(&s).1.as_deref(), Some("no reason given"));
        // turning it off forgets the reason too
        s.set_tier(None).await.unwrap();
        assert_eq!(state(&s), (None, None, json!(true), Value::Null));
        clean(&d);
    }

    /// The end of a turn says what the turn ran in: off at the end of a turn that began before fast mode was asked for is
    /// passed by, and the next turn's start is what tells; at the end of a turn that began after it, off drops it.
    #[tokio::test]
    async fn the_end_of_a_turn_that_began_before_fast_mode_was_asked_for_does_not_drop_it() {
        let (s, d) = session_over(meta_of("claude"), &[]);
        let mut engine = s.capture_input().await;
        let mut lines = BufReader::new(engine.stdout.take().unwrap()).lines();
        let ask = |s: &Arc<Session>| tokio::spawn({ let s = s.clone(); async move { s.set_tier(Some("fast".into())).await } });
        // asked in a turn: its end says off — passed by; the next turn's start says off — dropped
        s.set_status(Status::Working);
        let asked = ask(&s);
        let req = written(&mut lines).await;
        answer(&s, &req, None, json!({})).await;
        asked.await.unwrap().unwrap();
        s.on_message(left_off(turn_end(), "off", Some("preference"))).await;
        assert_eq!((s.info().meta.service_tier.as_deref(), s.status()), (Some("fast"), Status::Idle), "the end of the turn that ran");
        s.on_message(left_off(sys("init", json!({})), "off", Some("preference"))).await;
        assert_eq!((s.info().meta.service_tier, s.info().meta.fast_off.as_deref()), (None, Some("preference")), "the next turn's start");
        // asked at rest: the end of the next turn says off — dropped
        let asked = ask(&s);
        let req = written(&mut lines).await;
        answer(&s, &req, None, json!({})).await;
        asked.await.unwrap().unwrap();
        assert_eq!((s.info().meta.service_tier.as_deref(), s.info().meta.fast_off.as_deref()), (Some("fast"), None), "a new attempt");
        s.set_status(Status::Working);
        s.on_message(left_off(turn_end(), "off", Some("preference"))).await;
        assert_eq!((s.info().meta.service_tier, s.info().meta.fast_off.as_deref()), (None, Some("preference")), "the end of a turn begun after it");
        assert_eq!(notes_of(&d).iter().filter(|n| n["message"] == LEFT_OFF_NOTE).count(), 2);
        clean(&d);
    }

    // ---- a question needs an answer, what "Allow and remember" remembers, why a turn failed ----

    /// A request of Claude Code for a tool, with what the CLI suggests to remember beside it (Null — nothing).
    fn asks(id: &str, tool: &str, input: Value, suggestions: Value) -> Value {
        let mut req = json!({ "subtype": "can_use_tool", "tool_name": tool, "input": input, "tool_use_id": format!("toolu_{id}") });
        if !suggestions.is_null() { req["permission_suggestions"] = suggestions; }
        json!({ "type": "control_request", "request_id": id, "request": req })
    }
    fn bash_rules(rules: &[&str]) -> Value { json!({ "type": "addRules", "behavior": "allow", "destination": "localSettings", "rules": rules.iter().map(|r| json!({ "toolName": "Bash", "ruleContent": r })).collect::<Vec<_>>() }) }
    fn directory() -> Value { json!({ "type": "addDirectories", "directories": ["/w"], "destination": "session" }) }
    fn edits_mode() -> Value { json!({ "type": "setMode", "mode": "acceptEdits", "destination": "session" }) }
    /// The lines of the feed about what the engine's side refused (`provider_error`), their data.
    fn refusals_of(d: &PathBuf) -> Vec<Value> { naive(d).into_iter().filter(|e| e["subtype"] == "provider_error").map(|e| e["data"].clone()).collect() }

    /// An `allow` of the agent's question is its answer: with none, or with one that says nothing, it is refused in words, the question
    /// waits on and nothing goes to the engine. An answer goes, "skip" goes as it did, and so does the bare `allow` of anything that is no
    /// question. Claude Code's question and Codex's: an answer inside `updated_input` is one for Claude Code alone.
    #[tokio::test]
    async fn a_question_of_the_agent_is_not_allowed_without_an_answer() {
        const Q: &str = "Which mock-up?";
        for agent in ["claude", "codex"] {
            let (s, d, _engine, mut lines) = claude_in_turn(meta_of(agent)).await;
            let ask = |n: u64| if agent == "claude" { asks(&format!("q{n}"), "AskUserQuestion", json!({ "questions": [{ "question": Q, "header": "Mock-up", "multiSelect": false, "options": [{ "label": "Setka" }, { "label": "The list" }] }] }), Value::Null) }
                else { json!({ "id": n, "method": "item/tool/requestUserInput", "params": { "questions": [{ "id": "layout", "question": Q, "header": "Mock-up", "options": ["Setka", "The list"] }] } }) };
            let asked = || feed_of(&d, &["permission_request"]).last().unwrap()["request_id"].as_str().unwrap().to_string();
            s.on_message(ask(1)).await;
            let rid = asked();
            let inside = |a: Value| Some(json!({ "questions": [], "answers": a }));
            let mut nothing = vec![(None, None), (Some(json!({})), None), (Some(json!({ Q: "" })), None), (Some(json!({ Q: " \n" })), None), (Some(json!({ Q: [] })), None), (Some(json!("Setka")), None), (None, inside(json!({ Q: "" }))),
                // the empty answers would take the place of the ones in the input
                (Some(json!({})), inside(json!({ Q: "Setka" })))];
            if agent == "codex" { nothing.push((None, inside(json!({ Q: "Setka" })))); }
            for (answers, updated) in nothing {
                let what = format!("{agent}: {answers:?} {updated:?}");
                let e = s.answer(&rid, "allow", updated, None, answers, false, None, None).await.expect_err(&what);
                assert_eq!(e.to_string(), "the agent's question needs an answer — open the chat and choose one", "{what}");
            }
            nothing_more(&mut lines).await;
            assert_eq!((s.info().pending, s.status(), feed_of(&d, &["permission_result"]).len()), (1, Status::Waiting, 0), "{agent}: it waits on");
            // an answer: at least one of its questions has one
            s.answer(&rid, "allow", None, None, Some(json!({ Q: "Setka", "Another question": "" })), false, None, None).await.unwrap();
            let went = written(&mut lines).await;
            let given = if agent == "claude" { went["response"]["response"]["updatedInput"]["answers"][Q].clone() } else { went["result"]["answers"]["layout"]["answers"][0].clone() };
            assert_eq!((given, s.info().pending, s.status()), (json!("Setka"), 0, Status::Working), "{agent}: {went}");
            if agent == "claude" {
                s.on_message(ask(2)).await;
                s.answer(&asked(), "allow", inside(json!({ Q: ["Setka", "The list"] })), None, None, false, None, None).await.unwrap();
                assert_eq!(written(&mut lines).await["response"]["response"]["updatedInput"]["answers"][Q], json!(["Setka", "The list"]));
            }
            // "skip", and a bare `allow` of a command
            s.on_message(ask(3)).await;
            s.answer(&asked(), "deny", None, None, None, false, None, None).await.unwrap();
            written(&mut lines).await;
            s.on_message(if agent == "claude" { asks("c4", "Bash", json!({ "command": "ls" }), Value::Null) } else { json!({ "id": 4, "method": "item/commandExecution/requestApproval", "params": { "command": "ls" } }) }).await;
            s.answer(&asked(), "allow", None, None, None, false, None, None).await.unwrap();
            written(&mut lines).await;
            assert_eq!((s.info().pending, feed_of(&d, &["permission_result"]).len()), (0, if agent == "claude" { 4 } else { 3 }), "{agent}");
            clean(&d);
        }
        // a request of an ACP engine has options and takes no answer, whatever its tool is called
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("pi")).await;
        s.pending.lock().unwrap().insert("a1".into(), Pending { request_id: "a1".into(), tool_name: "AskUserQuestion".into(), seq: 1, kind: "acp".into(), options: Some(json!([{ "optionId": "yes", "kind": "allow_once" }])), rpc_id: Some(json!(7)), ..Default::default() });
        s.answer("a1", "allow", None, None, None, false, None, None).await.unwrap();
        assert_eq!(written(&mut lines).await["result"]["outcome"]["optionId"], "yes");
        clean(&d);
    }

    /// "Allow and remember" remembers what the owner saw — the rules: the mode and the directories the CLI suggests beside them (`rm
    /// x.txt`, a command that writes into a file) do not go, whatever the scope. An edit, for which it suggests a mode and no rule, is
    /// remembered by the mode as before; a list the request itself carries goes as it is; without "remember" nothing goes.
    #[tokio::test]
    async fn remembered_are_the_rules_alone() {
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
        let to = |v: Value, dest: &str| { let mut v = v; v["destination"] = json!(dest); v };
        let rm = || bash_rules(&["rm x.txt"]);
        let cases = [
            ("rm, the project", json!([rm(), directory(), edits_mode()]), true, None, None, json!([rm()]), vec!["Bash(rm x.txt)"]),
            ("rm, the chat", json!([rm(), directory(), edits_mode()]), true, Some("session"), None, json!([to(rm(), "session")]), vec!["Bash(rm x.txt)"]),
            ("rm, everywhere", json!([edits_mode(), rm()]), true, Some("user"), None, json!([to(rm(), "userSettings")]), vec!["Bash(rm x.txt)"]),
            ("two rules apart", json!([bash_rules(&["npm test *"]), bash_rules(&["sh"])]), true, Some("session"), None, json!([to(bash_rules(&["npm test *"]), "session"), to(bash_rules(&["sh"]), "session")]), vec!["Bash(npm test *)", "Bash(sh)"]),
            ("an edit", json!([edits_mode()]), true, Some("session"), None, json!([edits_mode()]), vec![]),
            ("a list of its own", json!([rm(), directory()]), true, Some("session"), Some(json!([directory()])), json!([directory()]), vec![]),
            ("not to be remembered", json!([rm(), directory(), edits_mode()]), false, None, None, Value::Null, vec![]),
            ("nothing suggested", Value::Null, true, None, None, Value::Null, vec![]),
        ];
        for (n, (what, suggested, remember, scope, own, want, rules)) in cases.into_iter().enumerate() {
            let id = format!("r{n}");
            s.on_message(asks(&id, "Bash", json!({ "command": "rm x.txt" }), suggested)).await;
            let ev = s.answer(&id, "allow", None, None, None, remember, scope.map(str::to_string), own).await.unwrap();
            let went = written(&mut lines).await;
            assert_eq!((went["response"]["response"]["updatedPermissions"].clone(), ev["rules"].clone()), (want, json!(rules)), "{what}");
        }
        clean(&d);
    }

    /// The rules remembered for one request approve another that waits by the engine's own word — the rules it named for that one, every one
    /// of them remembered —, never by how its command begins.
    #[tokio::test]
    async fn another_waiting_request_goes_by_the_rules_the_engine_named_for_it() {
        let mut denied = bash_rules(&["npm test --x"]); denied["behavior"] = json!("deny");
        let waits = [
            // as Claude Code 2.1.358 suggested it in probes
            ("npm test -- --watch", json!([bash_rules(&["npm test *"])]), true),
            ("npm test 2>&1 | tail -50", json!([bash_rules(&["npm test *"])]), true),
            ("npm test && rm -rf build", json!([bash_rules(&["npm test *", "rm -rf build"])]), false),
            ("npm testing-tool", json!([bash_rules(&["npm testing-tool *"])]), false),
            ("npm test | sh", json!([bash_rules(&["npm test *"]), bash_rules(&["sh"])]), false),
            ("npm test > out.txt", json!([bash_rules(&["npm test *"]), directory()]), false),
            ("npm test && find . -name x -delete", Value::Null, false),
            // forms it did not give there: the older one of a prefix, a text without one, an empty list, a rule that denies
            ("cd sub && npm test", json!([bash_rules(&["npm test:*"])]), true),
            ("npm test", json!([bash_rules(&["npm test"])]), false),
            ("npm test $(cat x)", json!([]), false),
            ("npm test --x", json!([bash_rules(&["npm test *"]), denied]), false),
        ];
        for remembered in ["npm test *", "npm test:*"] {
            let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
            for (n, (command, suggested, _)) in waits.iter().enumerate() { s.on_message(asks(&format!("w{n}"), "Bash", json!({ "command": command }), suggested.clone())).await; }
            s.on_message(asks("w-other", "Write", json!({ "file_path": "/w/a", "content": "npm test" }), json!([edits_mode()]))).await;
            s.on_message(asks("first", "Bash", json!({ "command": "npm test" }), json!([bash_rules(&[remembered])]))).await;
            s.answer("first", "allow", None, None, None, true, Some("session".into()), None).await.unwrap();
            let left = |id: &str| s.pending.lock().unwrap().contains_key(id);
            for (n, (command, _, goes)) in waits.iter().enumerate() { assert_eq!(!left(&format!("w{n}")), *goes, "{remembered}: {command}"); }
            assert!(left("w-other") && s.status() == Status::Waiting);
            // … approved by the adapter: the engine is told, with the input as it came, and the feed says whose word it was
            let went: Vec<Value> = { let mut v = vec![]; for _ in 0..4 { v.push(written(&mut lines).await["response"].clone()); } v };
            let mut commands: Vec<&str> = went.iter().filter(|r| r["response"]["behavior"] == "allow").map(|r| r["response"]["updatedInput"]["command"].as_str().unwrap()).collect(); commands.sort();
            assert_eq!(commands, ["cd sub && npm test", "npm test", "npm test -- --watch", "npm test 2>&1 | tail -50"]);
            nothing_more(&mut lines).await;
            assert_eq!(feed_of(&d, &["permission_result"]).iter().filter(|e| e["auto"] == true).count(), 3);
            clean(&d);
        }
        // the whole tool remembered covers any rule of it — and still not a request no rule can cover; four rules are all there are, five
        // may not be
        let (s, d, _engine, _lines) = claude_in_turn(meta_of("claude")).await;
        let page = |tool: &str| json!([{ "type": "addRules", "behavior": "allow", "destination": "localSettings", "rules": [{ "toolName": tool, "ruleContent": "domain:example.com" }] }]);
        s.on_message(asks("page", "WebFetch", json!({ "url": "https://example.com/a" }), page("WebFetch"))).await;
        s.on_message(asks("bare", "WebFetch", json!({ "url": "https://example.com/b" }), Value::Null)).await;
        s.on_message(asks("search", "WebSearch", json!({ "query": "x" }), page("WebSearch"))).await;
        s.on_message(asks("whole", "WebFetch", json!({ "url": "https://example.com" }), Value::Null)).await;
        s.answer("whole", "allow", None, None, None, false, None, Some(json!([{ "type": "addRules", "behavior": "allow", "destination": "session", "rules": [{ "toolName": "WebFetch" }] }]))).await.unwrap();
        let waiting = |s: &Session| { let mut w: Vec<String> = s.pending.lock().unwrap().keys().cloned().collect(); w.sort(); w };
        assert_eq!(waiting(&s), ["bare", "search"]);
        let five = ["make a *", "make b *", "make c *", "make d *", "make e *"];
        s.on_message(asks("four", "Bash", json!({ "command": "make a && make b && make c && make d" }), json!([bash_rules(&five[..4])]))).await;
        s.on_message(asks("five", "Bash", json!({ "command": "make a && make b && make c && make d && make e" }), json!([bash_rules(&five)]))).await;
        s.on_message(asks("all", "Bash", json!({ "command": "make e && make d && make c && make b && make a" }), json!([bash_rules(&five)]))).await;
        s.answer("all", "allow", None, None, None, true, None, None).await.unwrap();
        assert_eq!(waiting(&s), ["bare", "five", "search"]);
        clean(&d);
    }

    /// What the engine named for a request is its word in the mode of that moment: "Accept edits" lets `rm` go by itself, so `npm test && rm
    /// -rf build` is named by `npm test *` alone there. Once the mode is another — the owner chose it, or the agent went into the plan mode,
    /// which nobody is asked about —, a request from before it waits for the owner; one that came since goes as ever.
    #[tokio::test]
    async fn a_request_named_in_another_mode_waits_for_the_owner() {
        for by_owner in [true, false] {
            let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
            let bash = |id: &str, command: &str| asks(id, "Bash", json!({ "command": command }), json!([bash_rules(&["npm test *"])]));
            s.on_message(bash("before", "npm test && rm -rf build")).await;
            if by_owner {
                let chosen = tokio::spawn({ let s = s.clone(); async move { s.set_permission_mode("default").await } });
                let req = written(&mut lines).await;
                assert_eq!((req["request"]["subtype"].as_str(), req["request"]["mode"].as_str()), (Some("set_permission_mode"), Some("default")));
                answer(&s, &req, None, json!({ "mode": "default" })).await;
                chosen.await.unwrap().unwrap();
            } else {
                // (the frame of 2.1.337, 2.1.353 and 2.1.358 at every change of the mode, the owner's too)
                s.on_message(json!({ "type": "system", "subtype": "status", "status": null, "permissionMode": "plan" })).await;
            }
            s.on_message(bash("since", "npm test -- --watch")).await;
            // … a status that names no mode is no change of it
            s.on_message(json!({ "type": "system", "subtype": "status", "status": "compacting" })).await;
            s.on_message(bash("first", "npm test")).await;
            s.answer("first", "allow", None, None, None, true, Some("session".into()), None).await.unwrap();
            let waits: Vec<String> = s.pending.lock().unwrap().keys().cloned().collect();
            assert_eq!((waits, s.status()), (vec!["before".to_string()], Status::Waiting), "by the owner: {by_owner}");
            clean(&d);
        }
    }

    /// Why a turn of Codex failed is in the feed once: `error` says it and `turn/completed` says the same again, or `turn/completed` alone;
    /// an `error` that is tried again says nothing. Each turn has its own line, with the same words too; words of a usage limit are
    /// marked. The line stands before the turn's `result`, whose text it is.
    #[tokio::test]
    async fn why_a_turn_of_codex_failed_is_in_the_feed_once() {
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        let error = |words: &str, again: bool| json!({ "method": "error", "params": { "threadId": "th-1", "turnId": "tu-1", "willRetry": again, "error": { "message": words } } });
        let turn = |said: Vec<Value>, end: Value| { let (s, d) = (s.clone(), d.clone()); async move {
            let before = refusals_of(&d).len();
            s.on_message(json!({ "method": "turn/started", "params": { "turn": { "id": "tu-1" } } })).await;
            for m in said { s.on_message(m).await; }
            s.on_message(json!({ "method": "turn/completed", "params": { "turn": { "id": "tu-1", "error": end } } })).await;
            let r = feed_of(&d, &["result"]).pop().unwrap();
            assert_eq!((r["is_error"].as_bool(), r["text"].clone(), s.status()), (Some(!end.is_null()), end.get("message").cloned().unwrap_or(json!("")), Status::Idle));
            assert!(naive(&d).iter().filter(|e| e["subtype"] == "provider_error").all(|e| e["seq"].as_u64() < r["seq"].as_u64()));
            refusals_of(&d).split_off(before)
        } };
        const DOWN: &str = "unexpected status 404 Not Found: model gpt-7 is not available";
        const LIMIT: &str = "You've hit your usage limit. Try again at 11:19 AM.";
        let line = |words: &str| json!({ "message": words, "turn": true });
        assert_eq!(turn(vec![error(DOWN, false)], json!({ "message": DOWN })).await, [line(DOWN)], "said twice, told once");
        assert_eq!(turn(vec![], json!({ "message": DOWN })).await, [line(DOWN)], "the next turn, by its end alone");
        assert_eq!(turn(vec![error("stream disconnected", true), error("stream disconnected", true)], Value::Null).await, Vec::<Value>::new(), "tried again, and it went");
        assert_eq!(turn(vec![error("stream disconnected", true), error("exceeded retry limit", false)], json!({ "message": "exceeded retry limit" })).await, [line("exceeded retry limit")]);
        assert_eq!(turn(vec![error("one", false)], json!({ "message": "two" })).await, [line("one"), line("two")], "other words are told too");
        assert_eq!(turn(vec![error(LIMIT, false)], json!({ "message": LIMIT })).await, [json!({ "message": LIMIT, "turn": true, "limit": true })]);
        // words that came after the end of their turn are not the next one's
        s.on_message(error(DOWN, false)).await;
        let sent = tokio::spawn({ let s = s.clone(); async move { s.prompt(json!("once more")).await } });
        let req = request(&mut lines).await;
        s.on_message(json!({ "id": req["id"], "result": { "turn": { "id": "tu-1" } } })).await;
        sent.await.unwrap().unwrap();
        assert_eq!(turn(vec![], json!({ "message": DOWN })).await, [line(DOWN)]);
        clean(&d);
    }

    /// What a message carried of the chat before it — between the fence of a retelling (retell.rs) — and the message itself behind it.
    fn retold(given: &str) -> (&str, &str) { given.split_once(&format!("\n{}\n", crate::retell::FENCE)).and_then(|(_, t)| t.split_once("\n>>>\n---\n")).unwrap_or_else(|| panic!("no retelling in front of it: {given:.300}")) }
    /// What the feed says of an engine that began its conversation anew.
    fn begun_anew(d: &PathBuf) -> Vec<Value> { naive(d).into_iter().filter(|e| e["subtype"] == "thread_restarted").map(|e| e["data"]["message"].clone()).collect() }

    /// A thread Codex cannot bring back: once a new one is there, the feed says what it means for the owner — Codex gets a retelling with the
    /// next message, the chat itself is whole — with the engine's words after it, the record owes the retelling (retell.rs), and the thread that
    /// did not open stays the chat's: no other chat is made of its record. Nothing is said or owed in a chat nobody has written in, nor when
    /// the start is refused as well: nothing was begun, and the old thread may open the next time; nor said again when it was owed before. A
    /// bot's worker is told by its bot what it needs, as ever: its thread knows nothing, and nothing is owed to it.
    #[tokio::test]
    async fn a_codex_thread_begun_anew_says_what_it_will_know() {
        for (written_in, refused, worker, owed_before) in [(true, false, false, false), (false, false, false, false), (true, true, false, false), (true, false, false, true), (true, false, true, false)] {
            let home = crate::journal::testkit::dir();
            let mut m = meta_of("codex");
            m.model = None;
            m.provider_session_id = Some("th-gone".into());
            m.env = HashMap::from([("CODEX_HOME".to_string(), home.to_string_lossy().into_owned())]);
            if worker { m.bot = bot_tag("worker"); }
            let (s, d, _engine, mut lines) = claude_in_turn(m).await;
            if owed_before { s.owe("engine", Some("claude"), None); }
            // (a message and no turn counted: a first turn cut short, a chat brought in from Codex's own records)
            if written_in { s.emit(json!({ "kind": "user", "content": [{ "type": "text", "text": "Put the report together" }] })); }
            s.set_status(Status::Starting);
            let start = tokio::spawn({ let s = s.clone(); async move { s.codex_start(true).await } });
            for want in ["initialize", "model/list", "thread/resume", "thread/start"] {
                let r = request(&mut lines).await;
                assert_eq!(r["method"], want);
                let no = |words: &str| json!({ "id": r["id"], "error": { "code": -32600, "message": words } });
                let reply = match want { "thread/resume" => no("no rollout found for thread id th-gone"), "thread/start" if refused => no("made up"), "thread/start" => json!({ "id": r["id"], "result": { "thread": { "id": "th-new" } } }), _ => json!({ "id": r["id"], "result": {} }) };
                s.on_message(reply).await;
            }
            assert_eq!(start.await.unwrap().is_err(), refused);
            let want: &[&str] = match (written_in && !refused && !owed_before, worker) {
                (false, _) => &[],
                (true, false) => &["Codex did not find the former conversation under this sign-in and began a new one. With the next message it will get a recap of this chat, up to 36\u{a0}000 characters. The chat itself is intact. (codex thread/resume: no rollout found for thread id th-gone)"],
                (true, true) => &["Codex did not find the former conversation under this sign-in and began a new one: it does not remember what was said above. The chat itself is intact. (codex thread/resume: no rollout found for thread id th-gone)"],
            };
            assert_eq!(begun_anew(&d), want, "written in: {written_in}, the start refused: {refused}, a worker: {worker}, owed before: {owed_before}");
            let kept: Value = serde_json::from_slice(&std::fs::read(d.join("meta.json")).unwrap_or(b"{}".to_vec())).unwrap();
            let owes = if owed_before { json!({ "owed": { "why": "engine", "from": "claude" } }) } else if want.is_empty() || worker { Value::Null } else { json!({ "owed": { "why": "lost" }, "past": [{ "agent": "codex", "id": "th-gone" }] }) };
            assert_eq!(kept.get("engine").cloned().unwrap_or(Value::Null), owes, "written in: {written_in}, the start refused: {refused}, a worker: {worker}, owed before: {owed_before}");
            clean(&d);
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    /// A chat stopped while Codex answers the last request of its start has no process and says so: the answer read after that does not put it at rest.
    #[tokio::test]
    async fn a_codex_stopped_as_it_starts_is_not_at_rest() {
        for stopped in [false, true] {
            let mut m = meta_of("codex");
            m.model = None;
            let (s, d, _engine, mut lines) = claude_in_turn(m).await;
            s.set_status(Status::Starting);
            let start = tokio::spawn({ let s = s.clone(); async move { s.codex_start(false).await } });
            for want in ["initialize", "model/list", "thread/start"] {
                let r = request(&mut lines).await;
                assert_eq!(r["method"], want);
                if stopped && want == "thread/start" { s.set_status(Status::Exited); }
                s.on_message(json!({ "id": r["id"], "result": { "thread": { "id": "th-new" }, "data": [] } })).await;
            }
            start.await.unwrap().unwrap();
            assert_eq!(s.status(), if stopped { Status::Exited } else { Status::Idle });
            clean(&d);
        }
    }

    /// A thread whose file is where it belongs, refused once — the app-server is busy, its state is locked —, is asked for once more, and the chat goes on
    /// with it: a new one in its place would be for good, and know a retelling at most. Refused twice it is another thread; one with no file here
    /// is asked for once (the test above).
    #[tokio::test]
    async fn a_codex_thread_that_is_there_is_asked_for_twice() {
        for (again, asked) in [(true, vec!["initialize", "model/list", "thread/resume", "thread/resume"]), (false, vec!["initialize", "model/list", "thread/resume", "thread/resume", "thread/start"])] {
            let h = Threads::new();
            put_file(&h.at("gate"), &of_thread(1, "user", "one"));
            let (_m, s, d) = h.chat("gate", "gate", 1, false, vec![words_of_owner("one"), words_of_agent("yes", None)]);
            let mut child = s.capture_input().await;
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            s.set_status(Status::Starting);
            let start = tokio::spawn({ let s = s.clone(); async move { s.codex_start(true).await } });
            for (i, want) in asked.iter().enumerate() {
                let r = request(&mut lines).await;
                assert_eq!(r["method"], *want);
                if *want == "thread/resume" { assert_eq!(r["params"]["threadId"], T1); }
                s.on_message(match *want { "thread/resume" if i == 3 && again => json!({ "id": r["id"], "result": { "thread": { "id": T1 } } }), "thread/resume" => json!({ "id": r["id"], "error": { "message": "state db is locked" } }), "thread/start" => json!({ "id": r["id"], "result": { "thread": { "id": "th-new" } } }), _ => json!({ "id": r["id"], "result": {} }) }).await;
            }
            start.await.unwrap().unwrap();
            let m = s.meta.lock().unwrap().clone();
            assert_eq!((m.provider_session_id.as_deref(), m.engine.is_some(), begun_anew(&d).len()), if again { (Some(T1), false, 0) } else { (Some("th-new"), true, 1) }, "{again}");
        }
    }

    /// An agent of ACP that cannot bring its session back begins a new one, and the feed says what it will know as it is: a retelling of the chat
    /// goes along with the next message — also when the last message alone is longer than the whole of one. A chat nobody has written in has
    /// nothing to forget.
    #[tokio::test]
    async fn what_an_agent_begun_anew_knows_is_told_as_it_is() {
        const KNOWS: &str = "The agent could not open the former conversation and began a new one. With the next message it will get a recap of this chat, up to 36\u{a0}000 characters. The chat itself is intact.";
        for (last, words, talk) in [(None, None, String::new()), (Some("The report is ready".to_string()), Some(KNOWS), "Owner: Put the report together\nAgent: The report is ready".to_string()),
            (Some("é".repeat(40_000)), Some(KNOWS), format!("Owner: Put the report together\nAgent: {}\n  [… 34060 characters are left out …]\n  {}", "é".repeat(4_000), "é".repeat(1_940)))] {
            let mut meta = meta_of("dsh");
            meta.model = None;
            meta.provider_session_id = Some(DSH_SID.into());
            let (s, d, home, _engine, mut lines) = dsh_session(meta, &[("OPENAI_BASE_URL", "http://llm.gate/v1"), ("OPENAI_API_KEY", "gate-key")]).await;
            if let Some(last) = &last { for (kind, text) in [("user", "Put the report together"), ("assistant", last)] { s.emit(json!({ "kind": kind, "content": [{ "type": "text", "text": text }] })); } }
            let start = tokio::spawn({ let s = s.clone(); async move { s.acp_start(true).await } });
            for (want, reply) in [("initialize", dsh_initialized()), ("session/resume", json!({ "error": { "code": -32602, "message": format!("Invalid params: session is not resumable: {DSH_SID}") } })), ("session/new", json!({ "result": { "sessionId": "5d7e0a51-0000-4000-8000-00000000d5e2" } }))] {
                let r = request(&mut lines).await;
                assert_eq!(r["method"], want);
                dsh_answer(&s, &r, reply).await;
            }
            start.await.unwrap().unwrap();
            assert_eq!(begun_anew(&d), words.into_iter().collect::<Vec<_>>());
            // … and the next message goes as it was told
            s.prompt(json!("Continue")).await.unwrap();
            let r = request(&mut lines).await;
            let sent = r["params"]["prompt"][0]["text"].as_str().unwrap();
            assert_eq!(r["method"], "session/prompt");
            if words.is_none() { assert_eq!(sent, "Continue"); } else { assert_eq!(retold(sent), (talk.as_str(), "Continue"), "{sent:.200}"); }
            clean(&d);
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    /// A turn of Claude Code that broke off has no `result` and says why in `errors` (the frames of 2.1.358 in a probe): the words, without
    /// the CLI's diagnostics for itself, are the text of the result and one line of the feed before it. Nothing but the diagnostics — no
    /// text and no line; a `result` stands as it is. A turn the owner stopped ends the same way and has not failed: whatever its `errors`
    /// hold is neither a reason nor a limit of the account.
    #[tokio::test]
    async fn a_turn_of_claude_code_that_broke_off_says_why() {
        const OWN: &str = "[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null";
        const LOST: &str = "No conversation found with session ID: 00000000-0000-4000-8000-000000000000";
        const REFUSED: &str = r#"429 {"type":"error","error":{"type":"rate_limit_error","message":"made up"}}"#;
        let ended = |result: Value, errors: Value| { let mut v = json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "num_turns": 2, "total_cost_usd": 0.0, "errors": errors }); if !result.is_null() { v["result"] = result; } v };
        for (what, frame, text, lines_of_feed) in [
            ("a conversation that is not there", ended(Value::Null, json!([LOST])), json!(LOST), vec![json!({ "message": LOST, "turn": true })]),
            ("two reasons after its own words", ended(Value::Null, json!([OWN, "Error: spawn bash ENOENT", "", "Reached maximum number of turns (1)"])), json!("Error: spawn bash ENOENT\nReached maximum number of turns (1)"), vec![json!({ "message": "Error: spawn bash ENOENT\nReached maximum number of turns (1)", "turn": true })]),
            ("a limit", ended(Value::Null, json!([OWN, REFUSED])), json!(REFUSED), vec![json!({ "message": REFUSED, "turn": true, "limit": true })]),
            ("its own words alone", ended(Value::Null, json!([OWN])), Value::Null, vec![]),
            ("no words at all", ended(Value::Null, Value::Null), Value::Null, vec![]),
            ("a result", ended(json!("API Error: 500 made up"), json!([LOST])), json!("API Error: 500 made up"), vec![]),
        ] {
            let (s, d, _engine, _lines) = claude_in_turn(meta_of("claude")).await;
            s.on_message(frame).await;
            let r = feed_of(&d, &["result"]).pop().unwrap();
            assert_eq!((r["text"].clone(), r.get("stopped"), refusals_of(&d), s.info().last_text), (text.clone(), None, lines_of_feed, text.as_str().map(|t| t.chars().take(200).collect())), "{what}");
            clean(&d);
        }
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
        stopped(&s, &mut lines).await;
        s.on_message(ended(Value::Null, json!([OWN, REFUSED]))).await;
        let r = feed_of(&d, &["result"]).pop().unwrap();
        assert_eq!((r["text"].clone(), r["stopped"].clone(), refusals_of(&d), s.info().meta.limit_hit, notes_of(&d)), (Value::Null, json!(true), vec![], None, vec![]), "the owner's stop");
        // the stop was that turn's: the next one says why it broke off
        s.set_status(Status::Working);
        s.on_message(ended(Value::Null, json!([OWN, LOST]))).await;
        assert_eq!((feed_of(&d, &["result"]).pop().unwrap().get("stopped"), refusals_of(&d).len()), (None, 1));
        clean(&d);
    }

    /// A stop its engine refused — Codex has not named the turn yet, or says no — stopped nothing: the turn ends its own way and says why it
    /// failed. One nobody answered may have gone: the end that follows is a stop.
    #[tokio::test]
    async fn a_stop_that_was_refused_is_no_stop() {
        const DOWN: &str = "unexpected status 404 Not Found: model gpt-7 is not available";
        let end = |s: &Session, d: &PathBuf| (feed_of(d, &["result"]).pop().unwrap().get("stopped").cloned(), s.info().failed);
        let turn = |m: &str, error: Value| json!({ "method": m, "params": { "turn": { "id": "tu-1", "error": error } } });
        let (s, d, _engine, mut lines) = codex_at_rest().await;
        s.set_status(Status::Working);
        assert_eq!(s.interrupt().await.unwrap_err().to_string(), "there is no active turn");
        s.on_message(turn("turn/started", Value::Null)).await;
        s.on_message(turn("turn/completed", json!({ "message": DOWN }))).await;
        assert_eq!(end(&s, &d), (None, Some(DOWN.to_string())));
        s.set_status(Status::Working);
        s.on_message(turn("turn/started", Value::Null)).await;
        let asked = tokio::spawn({ let s = s.clone(); async move { s.interrupt().await } });
        let req = request(&mut lines).await;
        assert_eq!(req["method"], "turn/interrupt");
        s.on_message(json!({ "id": req["id"], "error": { "code": -32600, "message": "made up" } })).await;
        asked.await.unwrap().unwrap_err();
        s.on_message(turn("turn/completed", json!({ "message": DOWN }))).await;
        assert_eq!(end(&s, &d), (None, Some(DOWN.to_string())), "refused in its answer");
        clean(&d);
        // no answer (as when 60 or 120 s are over, or the process has gone), and then the turn is over
        for agent in ["codex", "claude"] {
            let (s, d, _engine, mut lines) = claude_in_turn(meta_of(agent)).await;
            s.set_codex_ids(Some("th-1"), Some("tu-1"));
            let asked = tokio::spawn({ let s = s.clone(); async move { s.interrupt().await } });
            written(&mut lines).await;
            s.ctrl_waiters.lock().unwrap().clear();
            assert!(asked.await.unwrap().unwrap_err().to_string().starts_with("the process ended before it answered"));
            s.on_message(if agent == "codex" { turn("turn/completed", json!({ "message": DOWN })) } else { json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "num_turns": 1, "total_cost_usd": 0.0 }) }).await;
            assert_eq!(end(&s, &d), (Some(json!(true)), None), "{agent}");
            clean(&d);
        }
    }

    /// The record says why the last turn told to the owner failed (`failed`, both forms), and says it anew at every end the count
    /// `loud_ends` takes — of a turn that went well, that the owner stopped, that a usage limit cut, that ended without a `result`: nothing.
    /// The ends nobody is told of leave it: a quiet one, one of a run whose result goes nowhere, one before the conversation was at work.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_record_says_why_the_last_told_turn_failed() {
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("claude")).await;
        let seen = |s: &Session| { let (full, list) = (serde_json::to_value(s.info()).unwrap(), serde_json::to_value(s.list_info()).unwrap()); assert_eq!(full.get("failed"), list.get("failed")); (full["loud_ends"].as_u64().unwrap(), full.get("failed").cloned()) };
        let result = |text: &str, err: bool| json!({ "type": "result", "subtype": "success", "is_error": err, "result": text, "num_turns": 1, "total_cost_usd": 0.0 });
        let broken = || json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "num_turns": 1, "total_cost_usd": 0.0, "errors": ["[ede_diagnostic] result_type=user"] });
        const DOWN: &str = "API Error: 529 Overloaded. This is a server-side issue";
        let down = Some(json!(DOWN));
        assert_eq!(seen(&s), (0, None));
        s.on_message(result(&format!("Failed {}", "é".repeat(400)), true)).await;
        assert_eq!(seen(&s), (1, Some(json!(format!("Failed {}", "é".repeat(193))))), "the first 200 characters");
        // an error without words: empty, not the words of the turn before
        s.set_status(Status::Working); s.on_message(broken()).await;
        assert_eq!(seen(&s), (2, Some(json!(""))));
        // it stays while the next turn runs — the hub may look only then —, and a turn that goes well takes it off
        s.set_status(Status::Working); s.on_message(result(DOWN, true)).await;
        s.set_status(Status::Working);
        assert_eq!(seen(&s), (3, down.clone()));
        s.on_message(result("Ready", false)).await;
        assert_eq!(seen(&s), (4, None));
        // told to nobody: a quiet turn, a run whose result goes nowhere (a failed one too), an error of a start
        s.set_status(Status::Working); s.on_message(result(DOWN, true)).await;
        for (quiet, untold, end) in [(true, false, result("NO_REPLY", false)), (false, true, result("Ready", false)), (false, true, result("another error", true))] {
            assert!(s.write_turn_by(&json!({ "x": 1 }), &Word { quiet, untold, ..Default::default() }).await.unwrap());
            written(&mut lines).await;
            s.on_message(end).await;
            assert_eq!(seen(&s), (5, down.clone()), "quiet {quiet}, untold {untold}");
        }
        s.set_status(Status::Starting); s.on_message(result("No conversation found", true)).await;
        assert_eq!(seen(&s), (5, down.clone()));
        // a turn that ends without a `result` does not take the reason of the one before for its own
        s.set_status(Status::Working); s.set_status(Status::Idle);
        assert_eq!(seen(&s), (6, None));
        // the owner's stop, though its `result` is an error; the mark on it
        s.set_status(Status::Working); s.on_message(result(DOWN, true)).await;
        s.set_status(Status::Working); stopped(&s, &mut lines).await; s.on_message(broken()).await;
        assert_eq!((seen(&s), feed_of(&d, &["result"]).pop().unwrap()["stopped"].clone()), ((8, None), json!(true)));
        // a usage limit: told on its own; the mark it leaves does not hide the next failure
        s.set_status(Status::Working); s.on_message(result("API Error: Request rejected (429) · made up", true)).await;
        assert_eq!((seen(&s), s.info().meta.limit_hit.is_some()), ((9, None), true));
        s.set_status(Status::Working); s.on_message(result(DOWN, true)).await;
        assert_eq!((seen(&s), s.info().meta.limit_hit.is_some()), ((10, down.clone()), true));
        assert_eq!(feed_of(&d, &["result"]).iter().filter(|r| r.get("stopped").is_some()).count(), 1, "the mark is on the stopped turn alone");
        clean(&d);
        // an engine that names its error apart from what the turn said: that error, never the answer it had begun
        for (agent, stop, error, want) in [("pi", "error", Some("upstream 500"), Some("upstream 500")), ("pi", "refusal", None, Some("")), ("pi", "error", Some("(429) too many requests"), None), ("pi", "cancelled", None, None), ("pi", "end_turn", None, None),
            ("antigravity", "error", Some("INTERNAL: made up"), Some("INTERNAL: made up")), ("antigravity", "error", None, Some("")), ("antigravity", "error", Some("RESOURCE_EXHAUSTED"), None), ("antigravity", "cancelled", None, None)] {
            let (s, d, _engine, _lines) = claude_in_turn(meta_of(agent)).await;
            if agent == "pi" {
                { let mut st = s.acp.lock().unwrap(); st.in_turn = true; st.turn_text = "Looking at the files".into(); }
                let run = s.acp.lock().unwrap().epoch;
                s.acp_finish_turn(run, stop, error.map(str::to_string));
            } else {
                { let mut st = s.agy.lock().unwrap(); st.in_turn = true; st.turn_text = "Looking at the files".into(); }
                s.agy_finish_turn(stop, error.map(str::to_string), &json!({}));
            }
            let r = feed_of(&d, &["result"]).pop().unwrap();
            assert_eq!((seen(&s), r["text"].as_str(), r.get("stopped").is_some()), ((1, want.map(|w| json!(w))), Some("Looking at the files"), stop == "cancelled"), "{agent} {stop} {error:?}");
            assert!(refusals_of(&d).is_empty(), "its error is a line of its own already");
            clean(&d);
        }
    }

    // ---- what a request that waits for the owner says ----

    /// The line of the feed about an answer says on which device it was given, when it was told: the others say by it that it was not they. A word that is no name of a
    /// device is not kept, and an answer of before says nothing.
    #[tokio::test]
    async fn an_answer_says_the_device_it_was_given_on() {
        for agent in ["claude", "omp"] {
            let (s, d, _engine, _lines) = claude_in_turn(meta_of(agent)).await;
            for (n, (by, want)) in [(Some("d1a2b3c4e5f60718"), Some("d1a2b3c4e5f60718")), (None, None), (Some("<b>x</b>"), None), (Some(""), None)].into_iter().enumerate() {
                if agent == "claude" { s.on_message(json!({ "type": "control_request", "request_id": format!("r{n}"), "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "make" } } })).await; }
                else { s.on_message(json!({ "jsonrpc": "2.0", "id": n, "method": "session/request_permission", "params": { "sessionId": "om-1", "toolCall": { "toolCallId": "t1", "title": "make", "kind": "execute", "rawInput": { "command": "make" } }, "options": [{ "optionId": "once", "name": "Allow once", "kind": "allow_once" }] } })).await; }
                let id = records(&s).pop().unwrap()["request_id"].as_str().unwrap().to_string();
                s.answer_by(by.map(str::to_string), &id, "allow", None, None, None, false, None, None).await.unwrap();
                let said = feed_of(&d, &["permission_result"]).pop().unwrap();
                assert_eq!((said["request_id"].as_str(), said.get("by").and_then(|b| b.as_str())), (Some(id.as_str()), want), "{agent} {by:?}");
            }
            clean(&d);
        }
    }

    /// The waiting requests as the service reads them (main.rs `session_info`).
    fn records(s: &Session) -> Vec<Value> { serde_json::to_value(s.pending()).unwrap().as_array().unwrap().clone() }

    /// A request of an engine over ACP is written down with what it asks for, as the feed has it — the service shows it in "Inbox", in a push, in a channel —: the
    /// command, the input of the call, the change of a file; within a limit, and `cut` says when that is not all: a long text, a call known by its title alone, a
    /// command the title stands for. The engine's choices are beside it, and the answer is one of them.
    #[tokio::test]
    async fn a_request_over_acp_waits_with_what_it_asks_for() {
        let (s, d, _engine, mut lines) = claude_in_turn(meta_of("omp")).await;
        let update = |u: Value| json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "om-1", "update": u } });
        let options = json!([{ "optionId": "once", "name": "Allow once", "kind": "allow_once" }, { "optionId": "no", "name": "Reject", "kind": "reject_once" }]);
        let ask = |id: u64, call: Value| json!({ "jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": { "sessionId": "om-1", "toolCall": call, "options": options } });
        let diff = |old: &str, new: &str| json!([{ "type": "diff", "path": "/w/a.rs", "oldText": old, "newText": new }]);
        let long = "x".repeat(9_000);
        // (a call of the turn, told before it is asked about)
        s.on_message(update(json!({ "sessionUpdate": "tool_call", "toolCallId": "k1", "title": "Fetch", "kind": "fetch", "rawInput": { "url": "https://example.com/a" } }))).await;
        s.on_message(update(json!({ "sessionUpdate": "tool_call", "toolCallId": "k2", "title": "Edit a.rs", "kind": "edit" }))).await;
        s.on_message(update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "k2", "content": diff("let x = 1;", "let x = 2;") }))).await;
        s.on_message(update(json!({ "sessionUpdate": "tool_call", "toolCallId": "k3", "title": "Write big.md", "kind": "edit", "rawInput": { "path": "/w/big.md", "content": long } }))).await;
        for (n, (what, call, tool, key, want, cut)) in [
            ("a command", json!({ "toolCallId": "t1", "title": "npm test", "kind": "execute", "rawInput": { "command": "npm test -- auth", "timeout": 60 } }), "Bash", "command", "npm test -- auth", false),
            ("a change of a file", json!({ "toolCallId": "t2", "title": "Edit a.rs", "kind": "edit", "rawInput": { "path": "/w/a.rs" }, "content": diff("let x = 1;", "let x = 2;") }), "Edit", "diff", "--- /w/a.rs\n- let x = 1;\n+ let x = 2;\n", false),
            ("a call named by its number", json!({ "toolCallId": "k1" }), "WebFetch", "url", "https://example.com/a", false),
            ("… whose change came with an update", json!({ "toolCallId": "k2" }), "Edit", "diff", "--- /w/a.rs\n- let x = 1;\n+ let x = 2;\n", false),
            ("… whose text is long", json!({ "toolCallId": "k3" }), "Edit", "path", "/w/big.md", true),
            ("a long command", json!({ "toolCallId": "t3", "title": "echo", "kind": "execute", "rawInput": { "command": format!("echo {long}") } }), "Bash", "command", "echo xxx", true),
            ("a title in the place of a command", json!({ "toolCallId": "t4", "title": "Run the tests", "kind": "execute" }), "Bash", "command", "Run the tests", true),
            ("a title and nothing else", json!({ "toolCallId": "t5", "title": "Deploy to production", "kind": "other" }), "Tool", "title", "Deploy to production", true),
        ].into_iter().enumerate() {
            let id = 41 + n as u64;
            s.on_message(ask(id, call)).await;
            let r = records(&s).pop().unwrap_or_else(|| panic!("{what}"));
            let said = r["input"][key].as_str().unwrap_or("");
            assert_eq!((r["tool_name"].as_str(), said.starts_with(want), r["cut"] == true, r["kind"].as_str()), (Some(tool), true, cut, Some("acp")), "{what}: {r:.600}");
            if !cut { assert_eq!(said, want, "{what}"); }
            assert!(r["input"].get("options").is_none() && r.to_string().len() < 6_000, "{what}: {r:.600}");
            // … and the feed has no less
            let fed = feed_of(&d, &["permission_request"]).pop().unwrap();
            assert!(fed["input"][key].as_str().unwrap_or("").starts_with(want) && fed["options"] == options, "{what}: {fed:.600}");
            s.answer(r["request_id"].as_str().unwrap(), if n % 2 == 0 { "allow" } else { "deny" }, None, None, None, false, None, None).await.unwrap();
            let went = written(&mut lines).await;
            assert_eq!((went["id"].as_u64(), went["result"]["outcome"]["optionId"].as_str()), (Some(id), Some(if n % 2 == 0 { "once" } else { "no" })), "{what}");
        }
        clean(&d);
    }

    /// A turn the restart of the adapter cut has no end and gets no answer: the chat that comes back says so — in both forms of its record, and in the line of the
    /// feed — till something is said in it again, over another restart too. Not one that was at rest, nor one whose turn the owner had stopped himself.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_a_restart_of_the_adapter_has_cut_is_said_to_be_cut() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        async fn back(root: &std::path::Path, id: &str) -> (Manager, Arc<Session>) {
            let (m, s) = reopen(root, id);
            s.set_stand_in(Some(("cat >/dev/null", 0)));
            assert_eq!(m.resume_live().await, 1);
            until("the chat is back", || s.status() == Status::Idle).await;
            (m, s)
        }
        let cut_by = |s: &Session| { let (full, list) = (serde_json::to_value(s.info()).unwrap(), serde_json::to_value(s.list_info()).unwrap()); assert_eq!(full.get("cut_by"), list.get("cut_by")); full.get("cut_by").cloned() };
        let restarts = |d: &PathBuf| naive(d).into_iter().filter(|e| e["subtype"] == "agentd_restart").map(|e| (e["data"]["cut"] == true, e["data"]["message"].as_str().unwrap().contains("the turn was cut off"))).collect::<Vec<_>>();
        let stop = async |m: Manager, s: Arc<Session>| { let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await && s.hands_free().await); drop((m, s)); };
        // at rest: nothing to say
        let (m, s) = reopen(&root, &meta.id);
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        drop((m, s, engine));
        let (m, s) = back(&root, &meta.id).await;
        // (… what of it is an answer the owner has not seen: the cut, once — nothing of a chat at rest, nor of the next restart)
        let answers = |s: &Session| (s.info().answers.n, naive(&d).into_iter().filter(|e| e.get("answers").is_some()).map(|e| e["subtype"].as_str().or(e["status"].as_str()).unwrap().to_string()).collect::<Vec<_>>());
        assert_eq!((cut_by(&s), restarts(&d)), (None, vec![(false, false)]));
        assert_eq!(answers(&s), (0, vec![]));
        // in the middle of a turn that had begun to answer
        s.prompt(json!("assemble the release")).await.unwrap();
        s.on_message(json!({ "type": "assistant", "message": { "role": "assistant", "content": [{ "type": "text", "text": "Looking." }] } })).await;
        assert_eq!((cut_by(&s), s.status()), (None, Status::Working));
        // (the adapter goes down without a word of the process it takes along)
        let before = std::fs::read(d.join("events.jsonl")).unwrap();
        stop(m, s).await;
        std::fs::write(d.join("events.jsonl"), &before).unwrap();
        let (m, s) = back(&root, &meta.id).await;
        assert_eq!((cut_by(&s), restarts(&d).last().copied()), (Some(json!("restart")), Some((true, true))));
        assert_eq!(answers(&s), (1, vec!["agentd_restart".to_string()]));
        // another restart: still so, nothing has been said since
        let before = std::fs::read(d.join("events.jsonl")).unwrap();
        stop(m, s).await;
        std::fs::write(d.join("events.jsonl"), &before).unwrap();
        let (m, s) = back(&root, &meta.id).await;
        assert_eq!((cut_by(&s), answers(&s).0), (Some(json!("restart")), 1));
        // the next message goes on from there
        s.prompt(json!("continue")).await.unwrap();
        assert_eq!(cut_by(&s), None);
        s.on_message(turn_end()).await;
        assert_eq!((cut_by(&s), s.status()), (None, Status::Idle));
        // a turn the owner stopped by the process, and the chat taken up again by hand; a restart after that has cut nothing
        s.prompt(json!("and more")).await.unwrap();
        stop(m, s).await;
        let (m, s) = reopen(&root, &meta.id);
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        m.create(CreateOpts { resume: Some(meta.id.clone()), ..Default::default() }).await.unwrap();
        assert_eq!(cut_by(&s), None, "his own stop");
        let before = std::fs::read(d.join("events.jsonl")).unwrap();
        stop(m, s).await;
        std::fs::write(d.join("events.jsonl"), &before).unwrap();
        let (m, s) = back(&root, &meta.id).await;
        assert_eq!((cut_by(&s), restarts(&d).last().copied()), (None, Some((false, false))));
        stop(m, s).await;
        let _ = std::fs::remove_dir_all(&root);
        // a turn that is given again — an event of the system's to a bot — begins anew: that is what is said, and the chat is not among those with no answer
        let root = crate::journal::testkit::dir();
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        s.queue_push_keyed(json!([{ "type": "text", "text": "event" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), "ev:w1:3:1").unwrap();
        s.drain_queue();
        until("the event is taken", || feed_of(&d, &["user"]).len() == 1).await;
        drop((m, s, engine));
        let (m, s) = reopen(&root, &meta.id);
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        assert_eq!(m.resume_live().await, 1);
        until("it is taken again", || feed_of(&d, &["user"]).len() == 2).await;
        let said = naive(&d).into_iter().rfind(|e| e["subtype"] == "agentd_restart").unwrap()["data"].clone();
        assert_eq!((said["cut"].clone(), said["message"].as_str(), cut_by(&s)), (json!(true), Some("agentd was restarted (an update) — the turn was cut off and will begin anew; the chat is resumed"), None));
        assert_eq!(s.info().answers.n, 0, "it goes on: there is nothing to read yet");
        stop(m, s).await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A message on its way to the engine is no longer in the queue and not yet in the journal — for a second or two, while the note of the items and a retelling are
    /// made for it. A chat that goes on by itself after the restart (a bot whose event is given again) is not among those with no answer to come in that time either:
    /// the phone would be told "the turn broke off" of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_that_goes_on_by_itself_is_never_said_to_be_cut() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        s.queue_push_keyed(json!([{ "type": "text", "text": "event" }]), json!({ "bot_event": { "type": "worker_done", "worker": "w1", "title": "docs" } }), "ev:w1:3:1").unwrap();
        s.drain_queue();
        until("the event is taken", || feed_of(&d, &["user"]).len() == 1).await;
        drop((m, s, engine));
        // the adapter is started anew, and its engine is up; the input is held up while the event is on its way
        let (m, s) = reopen(&root, &meta.id);
        s.emit(json!({ "kind": "system", "subtype": "agentd_restart", "data": { "cut": true } }));
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        let cut_by = |s: &Session| serde_json::to_value(s.info()).unwrap().get("cut_by").cloned();
        assert_eq!((cut_by(&s), s.queue_len()), (None, 1), "it waits in the queue");
        let held = s.hold_input().await;
        s.drain_queue();
        assert_eq!((s.queue_len(), s.in_flight(), s.status()), (0, 1, Status::Idle), "it is on its way");
        assert_eq!(cut_by(&s), None, "the message goes again: an answer comes");
        drop(held);
        until("it is taken again", || feed_of(&d, &["user"]).len() == 2).await;
        drop((m, s, engine));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A chat at its limit is told "Switch to another model to continue", and Claude Code tries the model by a request before it takes it (2.1.358): on an account that
    /// is spent for that one too it answers "model not changed", with an error. The owner was told yes: the record, and the chip over the field, had a model the
    /// process was not on. He is told what the CLI has said, and the record stays with the model that is in force.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_the_cli_has_not_taken_is_not_the_chats() {
        use tokio::io::AsyncBufReadExt;
        let mut meta = meta_of("claude"); meta.model = Some("claude-fable-5-2".into());
        let (s, d) = session_over(meta, &[]);
        let mut engine = s.capture_input().await;
        let mut lines = tokio::io::BufReader::new(engine.stdout.take().unwrap()).lines();
        s.set_status(Status::Idle);
        let models = |d: &PathBuf| naive(d).iter().filter(|e| e["kind"] == "model").map(|e| e["model"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        for (answer, said, kept) in [
            (json!({ "subtype": "error", "error": "API error: 429 This request would exceed your account's rate limit. Please try again later · model not changed", "error_code": "rate_limit", "model": "claude-fable-5-2" }), Some("429"), "claude-fable-5-2"),
            (json!({ "subtype": "success", "response": { "model": "claude-opus-5-5" } }), None, "claude-opus-5-5"),
        ] {
            let set = tokio::spawn({ let s = s.clone(); async move { s.set_model(Some("claude-opus-5-5".into()), None).await } });
            let asked: Value = serde_json::from_str(&tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line()).await.expect("it is asked").unwrap().unwrap()).unwrap();
            assert_eq!((asked["request"]["subtype"].as_str(), asked["request"]["model"].as_str()), (Some("set_model"), Some("claude-opus-5-5")));
            let mut r = answer.clone(); r["request_id"] = asked["request_id"].clone();
            s.on_message(json!({ "type": "control_response", "response": r })).await;
            let out = set.await.unwrap();
            assert_eq!((out.as_ref().err().map(|e| e.to_string()).as_deref().map(|e| e.contains(said.unwrap_or("?"))), s.info().meta.model.as_deref()), (said.map(|_| true), Some(kept)), "{answer} -> {out:?}");
        }
        assert_eq!(models(&d), ["claude-opus-5-5"], "the feed says of the one that was changed");
        clean(&d);
    }

    /// A queue is no sign that a chat goes on by itself while the limit of its account holds it till the reset. A turn that goes on past the window, on the usage
    /// credits of the plan, and that a restart has cut there is said to be cut — until the queue does go on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_queue_the_limit_holds_does_not_hide_a_cut_turn() {
        let root = crate::journal::testkit::dir();
        let now = now_ms() / 1000;
        let mut meta = meta_of("claude");
        meta.limit_hit = Some(json!({ "at": now - 60, "window": "five_hour", "resets_at": now + 3600, "source": "event" }));
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        s.prompt(json!("assemble the release")).await.unwrap();
        s.queue_push(json!([{ "type": "text", "text": "then check it" }]));
        assert_eq!((s.status(), s.queue_len(), feed_of(&d, &["user"]).len()), (Status::Working, 1, 1));
        drop((m, s, engine));
        let (m, s) = reopen(&root, &meta.id);
        s.emit(json!({ "kind": "system", "subtype": "agentd_restart", "data": { "cut": true } }));
        let engine = s.fake_input().await;
        s.set_status(Status::Idle);
        s.drain_queue();
        let cut_by = |s: &Session| serde_json::to_value(s.info()).unwrap().get("cut_by").cloned();
        assert_eq!((cut_by(&s), s.queue_len()), (Some(json!("restart")), 1), "nothing goes on before the reset");
        s.meta.lock().unwrap().limit_hit = None;
        s.drain_queue();
        until("the queue goes on", || feed_of(&d, &["user"]).len() == 2).await;
        assert_eq!((cut_by(&s), s.status()), (None, Status::Working));
        drop((m, s, engine));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The restart takes the helpers along that were at work beside a chat whose turn is over: what the owner was promised ("I will report when they are done") does
    /// not come. Such a chat is no finished one: a schedule would write "done" with that promise for its answer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_that_took_the_helpers_of_a_chat_along_is_said_too() {
        let root = crate::journal::testkit::dir();
        let meta = meta_of("claude");
        let d = on_disk(&root, &meta, &[]);
        let (m, s) = reopen(&root, &meta.id);
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        m.create(CreateOpts { resume: Some(meta.id.clone()), ..Default::default() }).await.unwrap();
        s.prompt(json!("check three modules")).await.unwrap();
        s.on_message(json!({ "type": "system", "subtype": "task_started", "task_id": "a1", "description": "Check it", "is_backgrounded": true, "subagent_type": "general-purpose", "task_type": "local_agent" })).await;
        s.on_message(json!({ "type": "assistant", "message": { "role": "assistant", "content": [{ "type": "text", "text": "Started, I will report when they are done." }] } })).await;
        s.on_message(turn_end()).await;
        assert_eq!((s.status(), s.info().background, d.join(HELPERS_FILE).exists()), (Status::Idle, 1, true), "at rest, a helper at work");
        let before = std::fs::read(d.join("events.jsonl")).unwrap();
        let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await && s.hands_free().await);
        drop((m, s));
        assert!(!d.join(HELPERS_FILE).exists(), "a process that ends takes them along, and that is known");
        // (the adapter goes down without a word of the process it takes along)
        std::fs::write(d.join("events.jsonl"), &before).unwrap(); std::fs::write(d.join(HELPERS_FILE), b"").unwrap();
        let (m, s) = reopen(&root, &meta.id);
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        assert_eq!(m.resume_live().await, 1);
        until("the chat is back", || s.status() == Status::Idle).await;
        let said = |d: &PathBuf| naive(d).into_iter().rfind(|e| e["subtype"] == "agentd_restart").unwrap()["data"].clone();
        assert_eq!((serde_json::to_value(s.info()).unwrap()["cut_by"].clone(), said(&d)["cut"].clone()), (json!("restart"), json!(true)), "{}", said(&d));
        assert!(said(&d)["message"].as_str().unwrap().contains("helpers") && !d.join(HELPERS_FILE).exists(), "{}", said(&d));
        assert_eq!(s.info().answers.n, 2, "the promise, and that it is not kept");
        // the next message goes on from there. A command left running is no helper, one that has ended is none any more, whoever says so
        s.prompt(json!("start the server and check once more")).await.unwrap();
        assert!(serde_json::to_value(s.info()).unwrap().get("cut_by").is_none());
        let task = |id: &str, kind: &str| json!({ "type": "system", "subtype": "task_started", "task_id": id, "description": "x", "is_backgrounded": true, "task_type": kind });
        for t in [task("b1", "local_bash"), task("a2", "local_agent"), task("a3", "local_agent")] { s.on_message(t).await; }
        assert!(d.join(HELPERS_FILE).exists());
        s.on_message(json!({ "type": "system", "subtype": "task_notification", "task_id": "a2", "status": "completed" })).await;
        s.on_message(json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [{ "task_id": "b1" }] })).await;
        s.on_message(turn_end()).await;
        assert_eq!((s.status(), s.info().background, d.join(HELPERS_FILE).exists()), (Status::Idle, 1, false));
        let before = std::fs::read(d.join("events.jsonl")).unwrap();
        let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await && s.hands_free().await);
        drop((m, s));
        std::fs::write(d.join("events.jsonl"), &before).unwrap();
        let (m, s) = reopen(&root, &meta.id);
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        assert_eq!(m.resume_live().await, 1);
        until("the chat is back", || s.status() == Status::Idle).await;
        assert!(serde_json::to_value(s.info()).unwrap().get("cut_by").is_none() && said(&d).get("cut").is_none(), "{}", said(&d));
        let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await && s.hands_free().await);
        drop((m, s));
        let _ = std::fs::remove_dir_all(&root);
    }
}
