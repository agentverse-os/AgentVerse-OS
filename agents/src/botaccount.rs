//! The owner's new sign-in of a bot for the conversations it has open — the service's side.
//!
//! The owner changes the bot's `account` in its form (`PUT /bots/{id}`): an account's id, `gate` — the project's gate with no
//! account —, or none — the pool, the core's own choice as for an ordinary conversation (bots.rs `GATE`, `session_body`). Until
//! now that was the next conversation's alone: the service told the open ones of the bot only its mode, model and effort
//! (bots.rs `tell_chat`). Now it asks the core for each of them — its chat and the ones open next to it —
//! `POST /projects/{ws}/sessions/{id}/account/next {account | pool, agent}` (cloudd failover.rs `next_session_account`): the core
//! turns the sign-in into the environment as for a new conversation of the bot's engine and hands it to agentd without a start
//! (agentd botaccount.rs) — at once at rest, after the turn in one, after the owner's terminal; the workers the conversation
//! started on its engine in its way follow it.
//!
//! **The debt of the switch**. The edit that changes the sign-in orders it (`order`, under the bot's lock, with the record): the service keeps, by bot, in kv
//! (`KEY`), the sign-in its open conversations are to be on (`to` — the record's), which of them are not on it yet, and when it was ordered (`Order`). It is driven
//! outside the bot's lock — under a lock of the bot's switches of its own (`Switching`), one conversation at a time, within `DRIVE_MAX` for all (`drive`): "Pause",
//! "Stop everything", the owner's answer to a question, the opening and the closing of the conversations, the verdict's write and the hub's look at the stale files
//! wait for no switch. The edit's answer waits for it `ANSWER_WAIT` at most (`after_edit`): what has not come is under way (`pending`), and what came of it is the
//! bot's record's at the service later (`account_switch` of `GET /bots`, the frame `{kind: "bots"}`: `summary`). What is not done is driven by the hub's look
//! (`on_running`, every 30 s) and its subscription to a workspace that starts (`on_subscribed`) — while the workspace runs, its adapter can (`bot_account` in its
//! `/health`) and the core can; an adapter or a core of before leaves the debt to wait for its update. Who is asked is the debt's — every conversation of it not on
//! the record's sign-in —, not a difference of two records: a return to the former sign-in asks the ones that moved (the adapter says `same` to the ones that did
//! not), and the same sign-in saved again drives a debt that is left at once. A conversation leaves the debt once its record says it took the sign-in — the adapter
//! said `now`/`same`, or the record in the hub's snapshot is on it with no `account_next` (one the adapter marked to switch after its turn, its terminal, its
//! process's end: `turn`, `terminal`, `exit` take no conversation out); a mark lost meanwhile (an adapter put back, a mark gone) asks it again. No answer, the
//! core's 500 and 502–504 are tried again; a refusal by meaning (400, 409, the core's 404 with its words) takes the conversation out with its words. A conversation
//! closed since leaves it; one opened since begins on the new sign-in. The settings file and the debt are two debts: a file behind its record orders no switch.
//!
//! The host's inbox holds a message to a conversation whose switch is owed and not answered yet, `HOLD_MS` at most (`holds`): the owner's word that the new sign-in
//! was ordered for goes on it — at a wake of a stopped workspace for it too.
//!
//! **The bot's new engine** is a debt of the same kind, of the main chat alone: the open chats next to it stay on their engines. An order of its own
//! (`Order::engine`), kept next to the one of the sign-in (`engine_key`): the edit makes it (`order_engine`), the drive asks the core `POST …/sessions/{id}/engine`
//! with the bot's engine, model, effort and sign-in (cloudd enginemove.rs), and the adapter keeps the choice on the chat's record until the chat's next message
//! takes it there (agentd enginemove.rs) — the state `message`, until the chat's record says that it has gone (`frame`). It is not asked while the bot's settings
//! file is behind its record: an adapter that still reads "dispatcher" there refuses the new engine, and a refusal is not tried again. A choice the owner has taken
//! back before the chat has gone does not wait for the file: it leaves the adapter first (`take_back`, `stays`), or a message would take the chat along. What came
//! of it is the edit's answer and the bot's record at the service (`engine_switch`: `EngineSwitch`). A main chat that is, or is going, elsewhere than its bot with
//! no order that says so — the service ended between the record and the order — gets one at the hub's look (`mend`).
//!
//! The chats next to the main one keep their engines, and with them their sign-ins, their models and their efforts: the order of a sign-in an edit of the engine
//! makes leaves them `apart`, with what each has (`on`, `with`), so that the edit that brings the bot back to their engine — on another account, or on one a chat
//! of them was still owed — asks them, and tells them the model and the effort the bot names otherwise (bots.rs `tell_chat`, `runs_with`): a sign-in alone would
//! leave a chat on a model it does not serve. A chat the owner has taken to its engine himself ("this chat only") is left alone by a new engine of the bot (`own`),
//! unless it is on the bot's sign-in there; a new sign-in of the bot on that engine goes to it as to any other. The main chat that comes back without having left
//! (`settle`) is owed the bot's sign-in by the same order, unless it has it (`EngineOrder::had`); its model and its effort it is told at once, under the bot's
//! lock, as an edit tells them.
//!
//! Trust: the switch is ordered by the service alone, at the owner's edit; the core turns a sign-in into an environment for a conversation of that workspace only,
//! and for the bot's engine. What the core relays of the adapter is the workspace's word: only the words of `SWITCHED`, the plain ids of the workers, and the
//! account a record is to take (an id or none — only compared with the record) are taken.
use crate::bots::{self, Bot, Refusal};
use crate::{App, ApiError};
use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// What the adapter's `/health` says when it switches a conversation without a start (agentd botaccount.rs `BOT_ACCOUNT`).
pub const FROM: u64 = 1;
/// … and when it takes a chat to another engine in place (`engine_switch`; agentd enginemove.rs).
const ENGINE_FROM: u64 = 1;
/// The adapter's words of a choice of engine (cloudd enginemove.rs `SWITCHED`): `message` — it waits for the chat's next message; `now` —
/// nobody has spoken in the chat, it is there already; `same` — the chat is on that engine, and nothing waits.
const ENGINE_SWITCHED: [&str; 3] = ["message", "now", "same"];
/// One switch at the core: one at rest stops its process and waits for its end (agentd: up to 6 s), its workers' too; the core
/// waits for agentd a minute (cloudd failover.rs `NEXT_WAIT_SECS`).
const WAIT: Duration = Duration::from_secs(75);
/// How long the answer of the edit (`PUT /bots/{id}`) waits for its switches: what has not come by then goes on by itself — the
/// answer says it is under way (`pending`), the bot's record says what came of it.
pub const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// One drive of a bot's switches at most, all of its conversations together: what it does not reach, the next look does.
const DRIVE_MAX: Duration = Duration::from_secs(180);
/// How long the host's inbox holds a message to a conversation whose switch is owed (`holds`), ms: then it goes, and the switch
/// after its turn.
pub const HOLD_MS: i64 = 120_000;
/// An answer of the core for one switch: the record of the conversation in its list form and its workers' words.
const ANSWER_MAX: usize = 256 * 1024;
/// At most so many workers of one conversation are counted from an answer.
const WORKERS_MAX: usize = 64;
/// What came of a switch, as the adapter says it (agentd botaccount.rs `Switched::word`): `now` — the record has it, the next
/// turn goes on it; `same` — it had it already; `turn` — after the turn in flight; `terminal` — once the owner's terminal
/// closes; `exit` — when its process ends (its engine cannot bring the conversation back, it is not stopped for it).
pub const SWITCHED: [&str; 5] = ["now", "same", "turn", "terminal", "exit"];
/// The words of a switch tried again at the next look.
const AGAIN: crate::i18n::Text = text!("will be moved at the next check");
/// kv: the last order of a new sign-in of each bot for its open conversations (`Order`), by the bot.
const KEY: &str = "bots_account";

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// What came of a bot's new sign-in for its open conversations: the edit's answer (`account_switch` of `PUT /bots/{id}`), and the
/// bot's record at the service (`account_switch` of `GET /bots`) — as it is at `at`.
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct Switch {
    /// the record's words before and after: an account's id, `gate`, `` — the pool
    pub from: String,
    pub to: String,
    /// the conversations of the bot open in the workspace when it was ordered: its chat and the ones next to it
    pub conversations: usize,
    /// on the new sign-in now (or on it already): their next turn goes there
    pub switched: usize,
    /// in a turn: once it ends
    pub after_turn: usize,
    /// in the owner's terminal: once it closes
    pub after_terminal: usize,
    /// their engine cannot bring the conversation back, and the process is not stopped for it: when it ends
    pub after_exit: usize,
    /// the workers they started on their engine that go in their way, following them
    pub workers: Workers,
    /// not switched: the workspace or the core did not answer (tried again at the next look), or refused (not again)
    pub failed: usize,
    /// … each of them: which conversation, and why in a word (`Unswitched`) — none, nothing said (the shape of before)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed_chats: Vec<Unswitched>,
    /// being switched: not answered yet (the look goes on with them)
    pub pending: usize,
    /// none of the owed ones can be asked now, and why: `workspace` — it is stopped: they move once it runs; `adapter` — its
    /// agentd cannot yet, `core` — the core cannot yet: they move after its update (a new conversation begins on the new sign-in)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
    /// the owner's words of it
    pub note: String,
    /// when what came of it last changed (ms)
    pub at: i64,
}

/// A conversation not switched (`Switch::failed_chats`): its id; its title (botinbox.rs `chat_title`) — or `common`, the bot's
/// common chat; why in a word — `unreached` (the workspace, its adapter did not answer: tried again at the next look), `core` (the
/// core did not answer, or failed: tried again), `engine` (the conversation is on another engine than the bot's: not again),
/// `refused` (refused by meaning — the account gone, the conversation not there: not again); and the words of it, bounded.
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct Unswitched {
    pub chat: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub common: bool,
    pub why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The words of why a conversation was not switched (`Unswitched::why`).
pub const UNSWITCHED: [&str; 4] = ["unreached", "core", "engine", "refused"];

/// The word of a switch that did not go, by what came of it (`drive_held`): the status of the core's answer (0 — nothing came)
/// and its words.
fn unswitched(code: u16, words: &str) -> &'static str {
    match code {
        0 if crate::i18n::WORDS.after(words, "the core does not answer").is_some() => "core",
        0 | 502..=504 => "unreached",
        400 | 404 | 405 | 409 if crate::i18n::WORDS.mentions(words, "on the engine “") || crate::i18n::WORDS.mentions(words, "the chat is already on ") => "engine",
        400 | 404 | 405 | 409 => "refused",
        _ => "core",
    }
}

/// The workers that follow, by the word of each (`SWITCHED`): on the new sign-in now, after their turn, after the owner's
/// terminal, when their process ends.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct Workers { #[serde(default)] pub switched: usize, #[serde(default)] pub after_turn: usize, #[serde(default)] pub after_terminal: usize, #[serde(default)] pub after_exit: usize }
impl Workers {
    fn add(&mut self, w: &Workers) { self.switched += w.switched; self.after_turn += w.after_turn; self.after_terminal += w.after_terminal; self.after_exit += w.after_exit; }
    fn any(&self) -> bool { self.switched + self.after_turn + self.after_terminal + self.after_exit > 0 }
    /// The workers of one answer: plain ids, known words, `WORKERS_MAX` at most.
    fn of(list: &Value) -> Self {
        let mut out = Self::default();
        for w in list.as_array().into_iter().flatten().take(WORKERS_MAX) {
            let ok = w.get("id").and_then(|i| i.as_str()).is_some_and(crate::ids::plain_id);
            match w.get("switched").and_then(|x| x.as_str()).filter(|x| ok && SWITCHED.contains(x)) { Some("now" | "same") => out.switched += 1, Some("turn") => out.after_turn += 1, Some("terminal") => out.after_terminal += 1, Some(_) => out.after_exit += 1, None => {} }
        }
        out
    }
}

/// One conversation of an order, and where its switch is (`state`): `ask` — to be asked (not yet, or again: its mark was lost);
/// `now` — on the sign-in (switched, or on it already); `turn`, `terminal`, `exit` — the adapter has it marked (`SWITCHED`), and
/// its record takes it then; `message` — the adapter keeps the choice of the bot's engine for the chat's next message (`Order::engine`);
/// `again` — not answered (no answer, a 5xx): asked again at the next look; `refused` — a refusal by meaning, not again; `apart` — not asked
/// and not said (`told`): a chat next to the main one a new engine of the bot has nothing to ask of — on another engine, whose sign-in the bot's
/// is not, or on the bot's and on its sign-in, or the owner's own (`own`); what it has (`on`, `with`) stays known. Owed: all but `now`,
/// `refused` and `apart`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub(crate) struct Conv {
    pub id: String,
    pub state: String,
    /// asked in this order at least once
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// the record's word of the sign-in it was on when it was ordered, while it is known (it was not asked before: its record,
    /// or its order before) — a conversation on the sign-in ordered is not asked
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// the engine it is on, while that is known to be another than the bot's: a chat next to the main one of a bot that went to another
    /// — and of any chat `apart`; none there: not known
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// what it runs with on its engine (`Runs`), kept since the bot first went to another engine with this chat open; none — as the bot's record says
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<Runs>,
    /// the owner has taken it to its engine himself, and it is not on the bot's sign-in there
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// the bot's place in a room: it goes over as any, and is in none of the owner's numbers — he sees no such chat
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub room: bool,
    /// the account its record is to take, as the adapter said it (`account_next.account` of its answer; `` — none: the gate):
    /// its record on it with no `account_next` — it took it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub want: Option<String>,
    /// the words of a failure or a refusal
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// … and its word (`UNSWITCHED`); none in an order of before
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail: Option<String>,
    /// its workers' words in its last answer
    #[serde(default)]
    pub workers: Workers,
}
/// The engine, the model and the effort of a chat next to the main one: what the bot told it last, or, of one the owner has taken there himself, what
/// its record says.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub(crate) struct Runs { pub agent: String, pub model: String, pub effort: String }
fn owed(c: &Conv) -> bool { !matches!(c.state.as_str(), "now" | "refused" | "apart") }
fn to_ask(c: &Conv) -> bool { matches!(c.state.as_str(), "ask" | "again") }
fn marked(c: &Conv) -> bool { matches!(c.state.as_str(), "turn" | "terminal" | "exit") }

/// The owner's last new sign-in of a bot for its open conversations, and where it is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub(crate) struct Order {
    /// its number: an order made after it has a greater one — a drive of an order before it changes nothing
    pub n: i64,
    /// the record's words of the sign-in before and after (`Switch::from`, `to`)
    pub from: String,
    pub to: String,
    /// when the owner ordered it (ms)
    pub at: i64,
    /// the conversations open then that began before it, each with where its switch is
    pub conversations: Vec<Conv>,
    /// none of the owed ones can be asked now, and why (`Switch::waits`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
    /// when what came of it last changed (ms)
    #[serde(default)]
    pub changed: i64,
    /// the bot's new engine for its main chat: the order is of that alone, and `conversations` holds the main chat
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<EngineOrder>,
}
/// Whether order `o` of a sign-in has anything to say: a chat the bot's sign-in is for — or no chat is open at all, which is said too.
fn told(o: &Order) -> bool { o.conversations.is_empty() || o.conversations.iter().any(|c| c.state != "apart" && !c.room) }

/// The engine of a bot and what goes with it, in its record's words: what an edit of the engine changes — so an edit that names them all as
/// they were takes it back.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Way { pub agent: String, pub model: String, pub effort: String, pub account: String, pub mode: String, pub worker_model: String, pub worker_effort: String }
impl Way { fn of(b: &Bot) -> Self { Self { agent: b.agent.clone(), model: b.model.clone(), effort: b.effort.clone(), account: b.account.clone(), mode: b.mode.clone(), worker_model: b.worker_model.clone(), worker_effort: b.worker_effort.clone() } } }

/// A bot's new engine, in its order: what its main chat is on until it goes there — the bot's record before the edit that takes it away, which
/// is what an edit that takes it back restores —, and where it goes; `back` — the adapter's word that it is a way back to the engine the chat
/// has just left, with no retelling: the chat gets what it had there, whatever the choice names (agentd `Engines::left`); `had` — what the chat
/// really has on the engine of `from`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub(crate) struct EngineOrder { pub from: Way, pub to: Way, #[serde(skip_serializing_if = "std::ops::Not::not")] pub back: bool, #[serde(skip_serializing_if = "Option::is_none")] pub had: Option<Had> }
/// What a main chat has on an engine — the sign-in (None — not known), the model, the effort —, by the orders: what the bot names there may not
/// have come to it yet. Not known at all: None in its place.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub(crate) struct Had { pub account: Option<String>, pub model: String, pub effort: String }
impl Had { fn of(w: &Way) -> Self { Self { account: Some(w.account.clone()), model: w.model.clone(), effort: w.effort.clone() } } }

/// The key of the order of bot `id`'s new engine, next to the order of its new sign-in (`id` itself): a service of before reads the bots' own
/// ids alone.
fn engine_key(id: &str) -> String { format!("{id}{ENGINE}") }
const ENGINE: &str = ":engine";

/// The locks of the bots' switches — one drive of a bot's at a time (`drive`), apart from the bot's lock (bots.rs `Locks::of`) —,
/// and when the host's inbox first held a message for an order (`holds`).
#[derive(Default)]
pub struct Switching {
    per_bot: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    held: std::sync::Mutex<HashMap<(String, i64), i64>>,
    /// Tests: a shorter wait of the edit's answer (`ANSWER_WAIT`)
    #[cfg(test)]
    pub answer_wait: std::sync::Mutex<Option<Duration>>,
}
impl Switching {
    fn of(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> { self.per_bot.lock().unwrap_or_else(|p| p.into_inner()).entry(id.to_string()).or_default().clone() }
}
fn answer_wait(_app: &App) -> Duration {
    #[cfg(test)]
    if let Some(w) = *_app.bots.switching.answer_wait.lock().unwrap() { return w }
    ANSWER_WAIT
}

// ---- the orders, in kv ----

/// One change of the orders at a time.
static KEEP: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn orders(app: &App) -> Map<String, Value> { app.store.kv_or_default(KEY) }

/// The last order of bot `id`'s new sign-in. None — none (or one that does not read).
pub(crate) fn order_of(app: &App, id: &str) -> Option<Order> { orders(app).get(id).and_then(|v| serde_json::from_value(v.clone()).ok()) }

/// The order of bot `id` stored as `o` (None — gone); the apps hear of it (the records of the bots carry it: `summary`). The
/// caller holds `KEEP`. A store that refuses it: said in the log — the debt is not remembered, and the next edit orders anew.
fn put(app: &App, id: &str, o: Option<&Order>) {
    let mut all = orders(app);
    match o.and_then(|o| serde_json::to_value(o).ok()) { Some(v) => { all.insert(id.to_string(), v); } None => { if all.remove(id).is_none() { return } } }
    if let Err(e) = app.store.put_kv(KEY, &Value::Object(all)) { tracing::warn!("bot {id}: the owed move to the new sign-in was not saved: {e:#}"); return }
    app.hub.bots_changed();
}

/// Order `n` of bot `id` changed by `f` — if it is still the bot's (a newer one changes nothing of its own here). Whether it was.
fn change(app: &App, id: &str, n: i64, f: impl FnOnce(&mut Order)) -> bool {
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    let Some(mut o) = order_of(app, id).filter(|o| o.n == n) else { return false };
    let was = o.clone();
    f(&mut o);
    if o != was { o.changed = now_ms(); put(app, id, Some(&o)); }
    true
}

/// Order `n` under `key` taken away, if it is still there.
fn leave(app: &App, key: &str, n: i64) { let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner()); if order_of(app, key).is_some_and(|o| o.n == n) { put(app, key, None); } }

/// Bot `id` is gone (bots.rs `delete`): its orders with it.
pub(crate) fn gone(app: &App, id: &str) { let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner()); put(app, id, None); put(app, &engine_key(id), None); }

/// The conversations of bot `b` open in its workspace: its chat and the ones next to it (plain ids).
fn open_of(b: &Bot) -> Vec<String> { b.chat_session.iter().cloned().chain(b.threads.iter().map(|t| t.session.clone())).filter(|s| crate::ids::plain_id(s)).collect() }

/// The sign-in conversation `id` of bot `was` is on, in the record's words, by the order of a sign-in before this one: a conversation not in
/// it is on the record's sign-in then; one in it that was not asked, or was left apart, is where it was; one switched is on that order's; one
/// the adapter or the core answered otherwise is not known (None).
fn on_before(before: Option<&Order>, was: &Bot, id: &str) -> Option<String> {
    match before.and_then(|o| o.conversations.iter().find(|c| c.id == id).map(|c| (o, c))) {
        None => Some(was.account.clone()),
        Some((o, c)) if c.state == "now" => Some(o.to.clone()),
        Some((_, c)) if (c.state == "ask" && !c.asked) || matches!(c.state.as_str(), "refused" | "apart") => c.on.clone(),
        Some(_) => None,
    }
}

/// The edit has changed the sign-in of bot `was` to `now`, or its engine (bots.rs `edit`, under the bot's lock, with the record): the order of
/// the sign-in for the conversations open now that began before it — each on the one ordered already is not asked (`on_before`). It takes the
/// place of the order before. `but_main` — the main chat is left out: the order of its engine carries the sign-in (`order_engine`). With a new
/// engine a chat next to the main one is asked only when it is on that engine — by its record at the hub, or, with none, by the orders —, with
/// another sign-in, and not by the owner's own doing; else it is apart, with what it has.
pub(crate) fn order(app: &App, was: &Bot, now: &Bot, but_main: bool) {
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    let (before, new) = (order_of(app, &now.id), was.agent != now.agent);
    let had = |s: &str| was.chat_session.as_deref() == Some(s) || was.threads.iter().any(|t| t.session == s);
    let conversations: Vec<Conv> = open_of(now).into_iter().filter(|s| had(s) && !(but_main && now.chat_session.as_deref() == Some(s))).map(|id| {
        let c = before.as_ref().and_then(|o| o.conversations.iter().find(|c| c.id == id));
        // the engine it was on by the orders: the one kept with it, or the bot's; of one the core found elsewhere it is not known
        let kept = match c { Some(c) if c.agent.is_some() || c.state == "apart" => c.agent.clone(), _ => Some(was.agent.clone()) };
        let rec = app.hub.record_of(&now.workspace, &id).map(|r| way_on(was, &r)).filter(|r| !r.agent.is_empty());
        let agent = rec.as_ref().map(|r| r.agent.clone()).or_else(|| kept.clone());
        let as_told = || { let (model, effort) = bots::told_last(app, was, &id); Runs { agent: was.agent.clone(), model, effort } };
        let mut on = on_before(before.as_ref(), was, &id);
        let mut with = c.and_then(|c| c.with.clone()).or_else(|| (new && agent.as_ref() == Some(&was.agent)).then(as_told));
        let mut own = c.is_some_and(|c| c.own);
        // (no order takes a chat next to the main one to another engine: one that is not where they have it was taken there by the owner)
        if now.chat_session.as_deref() != Some(id.as_str()) && (own || agent != kept) {
            // a new engine of the bot leaves it alone; a new sign-in on the engine it is on is for it as for any
            let asked = !new && agent.as_ref() == Some(&now.agent);
            (on, with, own) = match rec {
                // on the sign-in its bot has had there: a chat of the bot's as any
                Some(r) if on_sign_in_of(app, was, &r) => (Some(was.account.clone()), Some(as_told()), false),
                // what it has is what its record says
                Some(r) => ((!asked).then_some(r.account), Some(Runs { agent: r.agent, model: r.model, effort: r.effort }), !asked),
                None => (on, with, !asked),
            };
        }
        let has = on.as_deref() == Some(now.account.as_str());
        // (one known to be on another engine is not asked for a new sign-in either: an order that has to wait — a workspace that does not answer —
        // may find it here by then, taken by the owner meanwhile, on a sign-in of his)
        let state = match agent.as_ref().map(|a| *a == now.agent) { _ if own && new => "apart", Some(false) => "apart", Some(true) if has => if new { "apart" } else { "now" }, _ => "ask" };
        Conv { state: state.into(), on, agent: agent.filter(|a| state == "apart" || *a != now.agent), with, own, room: now.threads.iter().any(|t| t.session == id && t.is_room()), ..Conv { id, ..Conv::default() } }
    }).collect();
    if (but_main || new) && conversations.is_empty() { put(app, &now.id, None); return }
    let at = now_ms();
    let n = before.as_ref().map_or(at, |o| at.max(o.n + 1));
    put(app, &now.id, Some(&Order { n, from: was.account.clone(), to: now.account.clone(), at, conversations, waits: None, changed: at, engine: None }));
}

/// Whether a chat that has `w` is on the sign-in of bot `b` on its engine: the one the bot names; of the pool — the account its main chat has there.
fn on_sign_in_of(app: &App, b: &Bot, w: &Way) -> bool {
    let mains = || main_of(b).and_then(|c| app.hub.record_of(&b.workspace, &c)).map(|r| way_on(b, &r));
    w.agent == b.agent && (w.account == b.account || b.account.is_empty() && mains().is_some_and(|m| m.agent == w.agent && m.account == w.account))
}

/// The model and the effort chat `chat` next to the main one of bot `b` has on the bot's engine, when order `o` of the bot's sign-in keeps them
/// (`with`): what a chat the bot has come back to is to be told is what differs from them (bots.rs `tell_chat`). None — the orders keep none, or the
/// chat is the owner's own.
pub(crate) fn runs_with(o: Option<&Order>, b: &Bot, chat: &str) -> Option<(String, String)> {
    let w = o?.conversations.iter().find(|c| c.id == chat && !c.own)?.with.as_ref().filter(|w| w.agent == b.agent)?;
    Some((w.model.clone(), w.effort.clone()))
}

/// Chat `chat` has taken the model and the effort of bot `b` (bots.rs `tell_chat`): what the orders keep of them for the bot's engine is that now.
pub(crate) fn took_model(app: &App, b: &Bot, chat: &str) {
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    for key in [b.id.clone(), engine_key(&b.id)] {
        let Some(mut o) = order_of(app, &key) else { continue };
        let was = o.clone();
        if !o.conversations.iter().any(|c| c.id == chat) { continue }
        for w in o.conversations.iter_mut().filter(|c| c.id == chat).filter_map(|c| c.with.as_mut()).filter(|w| w.agent == b.agent) { (w.model, w.effort) = (b.model.clone(), b.effort.clone()); }
        if let Some(h) = o.engine.as_mut().filter(|e| e.from.agent == b.agent).and_then(|e| e.had.as_mut()) { (h.model, h.effort) = (b.model.clone(), b.effort.clone()); }
        if o != was { put(app, &key, Some(&o)); }
    }
}

// ---- the bot's new engine for its main chat ----

/// The main chat of bot `b` (a plain id); None — none yet.
fn main_of(b: &Bot) -> Option<String> { b.chat_session.clone().filter(|s| crate::ids::plain_id(s)) }

/// What the chat of record `r` (the hub's) is on, in the words of its bot's record: the workspace's word, so only what has its shape.
fn way_on(b: &Bot, r: &Value) -> Way {
    let word = |k: &str| r.get(k).and_then(|x| x.as_str()).filter(|x| crate::ids::model_name(x)).unwrap_or("").to_string();
    let account = match r.get("account").and_then(|a| a.as_str()) { None => String::new(), Some("") => bots::GATE.into(), Some(a) if crate::ids::plain_id(a) => a.to_string(), Some(_) => String::new() };
    Way { agent: word("agent"), model: word("model"), effort: word("effort"), account, mode: b.mode.clone(), ..Way::default() }
}

/// `way_on` as it is compared with what the bot names (`settle`): what the bot leaves to the engine or to the pool stays as the chat has it, and
/// is no difference.
fn had_there(b: &Bot, r: &Value) -> Way {
    let mut w = way_on(b, r);
    for (have, named) in [(&mut w.account, &b.account), (&mut w.model, &b.model), (&mut w.effort, &b.effort)] { if named.is_empty() { have.clear(); } }
    w
}

/// The order of the engine of bot `was` for its main chat `chat` that has not come through (`before`: the bot's order of an engine).
fn open_for<'a>(was: &Bot, chat: &str, before: Option<&'a Order>) -> Option<&'a EngineOrder> {
    before.filter(|o| o.conversations.iter().any(|c| c.id == chat && c.state != "now"))?.engine.as_ref().filter(|e| e.to.agent == was.agent)
}

/// What the main chat of bot `was` is on when it is not on the bot's engine, and what it has there — by its record in the hub's snapshot, or,
/// with none, by the order that has not come through (`before`). None — it is on it, as far as is known.
fn away(app: &App, was: &Bot, chat: &str, before: Option<&Order>) -> Option<(Way, Option<Had>)> {
    let open = open_for(was, chat, before).map(|e| (e.from.clone(), e.had.clone()));
    let Some(r) = app.hub.record_of(&was.workspace, chat).filter(|r| r.get("agent").is_some_and(|a| a.is_string())) else { return open };
    let on = way_on(was, &r);
    if on.agent == was.agent { return None }
    Some(open.filter(|(w, _)| w.agent == on.agent).unwrap_or_else(|| { let had = Had::of(&on); (on, Some(had)) }))
}

/// What the main chat of bot `was` has on the bot's engine, which it is on: what the bot names, as far as the chat was told it (bots.rs `told_last`)
/// — unless an order of that engine has not come through (`before`). Of one that brings it back the rest was not given yet: it has what it had
/// then; one that found it gone there by itself says nothing.
fn has_there(app: &App, was: &Bot, chat: &str, before: Option<&Order>) -> Option<Had> {
    match open_for(was, chat, before) {
        Some(e) => e.had.clone().filter(|_| e.from.agent == was.agent),
        None => { let (model, effort) = bots::told_last(app, was, chat); Some(Had { account: on_before(order_of(app, &was.id).as_ref(), was, chat), model, effort }) }
    }
}

/// Whether an order that brings the main chat of bot `b` back to the bot's engine has not come through. What is new of the chat's sign-in, its
/// model and its effort goes to it with that order then (`settle`), and not beside it (bots.rs `edit`, `tell_chat`): it goes by what the chat
/// had when it was made.
pub(crate) fn comes_back(app: &App, b: &Bot) -> bool {
    main_of(b).is_some_and(|c| open_for(b, &c, order_of(app, &engine_key(&b.id)).as_ref()).is_some_and(|e| e.from.agent == b.agent))
}

/// The record of before of bot `b` while the edit that gave it its present engine can still be taken back, for an edit that goes back to engine
/// `to` (bots.rs `edit`): the main chat has not gone from there yet — or it has, and the adapter still offers the return (`engine_left` of its
/// record: nothing has been answered since). None — the change is over, and another engine is a new one.
pub(crate) fn way_back(app: &App, b: &Bot, to: &str) -> Option<Way> {
    let o = order_of(app, &engine_key(&b.id))?;
    let c = o.conversations.iter().find(|c| b.chat_session.as_deref() == Some(c.id.as_str()))?;
    let from = o.engine.as_ref().filter(|e| e.to.agent == b.agent && e.from.agent == to)?.from.clone();
    let open = c.state != "now" || app.hub.record_of(&b.workspace, &c.id).is_some_and(|r| r.pointer("/engine_left/agent").and_then(|a| a.as_str()) == Some(to));
    open.then_some(from)
}

/// Whether chat `chat` of bot `b` may be on another engine than the bot's, as its orders have it: the bot's engine was changed for the main chat
/// it has, or with that chat open. A bot that never changed its engine has no such order.
pub(crate) fn may_be_elsewhere(app: &App, b: &Bot, chat: &str) -> bool {
    order_of(app, &engine_key(&b.id)).is_some() || order_of(app, &b.id).is_some_and(|o| o.conversations.iter().any(|c| c.id == chat && (c.state == "apart" || c.agent.is_some())))
}

/// The order of the engine of bot `now` for its main chat `chat`, in place of the one before; the caller holds `KEEP`.
fn put_engine(app: &App, now: &Bot, chat: String, from: Way, had: Option<Had>, before: Option<&Order>) {
    let at = now_ms();
    let n = before.map_or(at, |o| at.max(o.n + 1));
    let conversations = vec![Conv { id: chat, state: "ask".into(), ..Conv::default() }];
    put(app, &engine_key(&now.id), Some(&Order { n, from: from.account.clone(), to: now.account.clone(), at, conversations, waits: None, changed: at, engine: Some(EngineOrder { from, to: Way::of(now), back: false, had }) }));
}

/// The edit of bot `was` to `now` (bots.rs `edit`, under the bot's lock, with the record) and its main chat's engine: a new engine is ordered
/// for it; so is the bot's engine again when the edit names a field of it (`named`) and the chat is not on it yet — with the model, the
/// effort and the sign-in as they are now, and after a refusal. Whether it is ordered. A chat on the bot's engine is told a new model as
/// ever (bots.rs `tell_chat`), and its sign-in is an order of its own (`order`).
pub(crate) fn order_engine(app: &App, was: &Bot, now: &Bot, named: bool) -> bool {
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    let key = engine_key(&now.id);
    let (before, new) = (order_of(app, &key), was.agent != now.agent);
    let Some(chat) = main_of(now) else { put(app, &key, None); return false };
    let away = away(app, was, &chat, before.as_ref());
    if !new && !(named && away.is_some()) { return false }
    let (from, had) = away.filter(|(w, _)| w.agent != was.agent).unwrap_or_else(|| (Way::of(was), has_there(app, was, &chat, before.as_ref())));
    put_engine(app, now, chat, from, had, before.as_ref());
    true
}

/// A main chat that is on another engine than the record of its bot says, or keeps a choice of another, and no order that says so — the service
/// ended between the record and the order, or the workspace came back from a snapshot of before the move —: ordered now (of a choice alone
/// the adapter says `same`, and drops it). One refused stays as it is, its words the owner's to read, while the chat is where it was then:
/// one that has gone since, by a choice of before, is ordered anew; so is one that was not to leave at all (`comes_back`) and has gone by the
/// choice that was being taken back. Whether it has ordered.
fn mend(app: &App, b: &Bot) -> bool {
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    // (the record as it is now: an edit may have come since the list was read, and its order is not one of the former engine)
    let Ok(b) = &bots::one(app, &b.id) else { return false };
    let Some((chat, r)) = main_of(b).and_then(|c| app.hub.record_of(&b.workspace, &c).map(|r| (c, r))) else { return false };
    let on = way_on(b, &r);
    if on.agent.is_empty() { return false }
    let next = r.pointer("/engine_next/agent").and_then(|a| a.as_str());
    let before = order_of(app, &engine_key(&b.id));
    let kept = before.as_ref().and_then(|o| Some((o.engine.as_ref().filter(|e| e.to.agent == b.agent)?, o.conversations.iter().find(|c| c.id == chat)?.state.as_str())));
    let stands = match kept { Some((e, "refused")) => next.is_none() && on.agent == e.from.agent, None | Some((_, "now")) => next.unwrap_or(&on.agent) == b.agent, Some((e, _)) => e.from.agent != b.agent || on.agent == b.agent };
    if stands { return false }
    tracing::info!("bot “{}” ({}): the main chat is on the engine {} (chosen: {}), and the bot is on {}: the chat's engine is ordered anew", b.name, b.id, on.agent, next.unwrap_or("—"), b.agent);
    let from = if on.agent == b.agent { had_there(b, &r) } else { on };
    let had = Had::of(&from);
    put_engine(app, b, chat, from, Some(had), before.as_ref());
    true
}

/// The refusal of a choice of engine made straight for chat `session` of workspace `ws` when it is the main chat of a bot (proxy.rs), or of the
/// way back from it: the engine of that chat is the bot's — its new chats and its jobs go there too —, and a choice made or taken back beside
/// the bot's record would be undone at the next look (`mend`). None — any other chat; and the owner's "don’t wait" for the choice the bot's
/// order made (`body`: the bot's own engine, `wait_tasks: false`, and nothing else — anything more is a choice): it changes nothing of it.
pub(crate) fn with_the_bot(app: &App, ws: &str, session: &str, body: &[u8]) -> Option<String> {
    let b = bots::all(app).into_iter().find(|b| b.workspace == ws && b.chat_session.as_deref() == Some(session))?;
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    if v == json!({ "agent": b.agent, "wait_tasks": false }) { return None }
    Some(t!("This is the main chat of the bot “{}”: its engine changes together with the bot's engine — nothing was changed", b.name))
}

/// What came of a bot's new engine for its main chat: the edit's answer (`engine_switch` of `PUT /bots/{id}`), and the bot's record at the
/// service (`engine_switch` of `GET /bots`) — as it is at `at`. What the choice waits for besides a message — the end of a turn, a request,
/// a background task — the chat's own record says (`engine_next.waits`, hub.rs).
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct EngineSwitch {
    /// the main chat; none — the bot has none yet
    pub chat: Option<String>,
    /// what the chat is on until it goes, and where it goes; `from` as an edit of the bot takes the change back
    pub from: Way,
    pub to: Way,
    /// `message` — it goes with the chat's next message; `now` — it is there; `pending` — being asked; `waits` — it cannot be asked now
    /// (`waits`); `again` — not answered: asked at the next look (`why`); `refused` — the chat stays where it is (`why`), not asked again;
    /// `none` — no main chat yet: it will begin on the engine
    pub state: String,
    /// `workspace` — it is stopped; `settings` — the bot's settings are not written there yet; `adapter`, `core` — cannot do it yet: after
    /// an update
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// the owner's words of it
    pub note: String,
    /// when it last changed (ms)
    pub at: i64,
}

/// What came of order `o` of an engine, with the owner's words of it.
fn engine_said(o: &Order) -> Option<EngineSwitch> {
    let (e, c) = (o.engine.as_ref()?, o.conversations.first()?);
    let state = match (c.state.as_str(), &o.waits) { (s @ ("message" | "now" | "refused"), _) => s, (_, Some(_)) => "waits", ("again", _) => "again", _ => "pending" };
    let to = bots::engine_title(&e.to.agent);
    // (the adapter's refusals end in "nothing has changed", which is true of the chat and not of the bot)
    let why = c.why.as_deref().filter(|_| matches!(state, "again" | "refused")).map(|w| crate::i18n::WORDS.before(w, " — nothing was changed").unwrap_or(w).to_string());
    let words = why.as_deref().unwrap_or(t!("the workspace did not answer"));
    let waits = o.waits.clone().filter(|_| state == "waits");
    let note = match (state, waits.as_deref()) {
        ("message", _) => t!("The main chat goes to {to} with its next message."),
        ("now", _) => t!("The main chat is on {to} already."),
        ("refused", _) => t!("The main chat stayed on {}: {words}.", bots::engine_title(&e.from.agent)),
        ("again", _) => t!("The main chat is not on {to} yet: {words} — {AGAIN}."),
        // (taken back before it went: the chat has not left, and the choice goes before the settings are written: `stays`, `take_back`)
        (_, Some("workspace")) if e.from.agent == e.to.agent => t!("The workspace is stopped: the main chat stays on {to}."),
        (_, Some("settings")) if e.from.agent == e.to.agent => t!("The bot's settings are not in the workspace yet: the main chat stays on {to}."),
        (_, Some("workspace")) => t!("The workspace is stopped: once it runs, the main chat goes to {to} with its next message."),
        (_, Some("settings")) => t!("The bot's settings are not in the workspace yet: the main chat goes to {to} after that, with its next message."),
        (_, Some("adapter")) => t!("The workspace's agent cannot change the engine of a chat yet: the main chat goes to {to} after its update — update the workspace. A new main chat begins on {to} at once."),
        (_, Some(_)) => t!("The platform's core cannot change the engine of a chat yet: the main chat goes to {to} after its update — update the platform. A new main chat begins on {to} at once."),
        _ => t!("The main chat is being moved to {to}: the workspace has not answered yet."),
    };
    Some(EngineSwitch { chat: Some(c.id.clone()), from: e.from.clone(), to: e.to.clone(), state: state.into(), waits, why, note, at: o.changed.max(o.at) })
}

/// The answer of an edit to another engine of a bot that has no main chat yet: nothing to move, the first one begins there.
pub(crate) fn no_chat_yet(was: &Bot, now: &Bot) -> EngineSwitch {
    EngineSwitch { from: Way::of(was), to: Way::of(now), state: "none".into(), note: t!("The bot has no main chat yet: it begins on {}.", bots::engine_title(&now.agent)), at: now_ms(), ..EngineSwitch::default() }
}

/// The record of bot `b` at the service (bots.rs `list`): what came of its last new engine for the main chat it has. None — none was ordered,
/// the chat was started anew since — it began on the bot's engine —, or the order is of an engine the bot has no more (`mend`).
pub(crate) fn engine_for_app(app: &App, b: &Bot) -> Option<Value> {
    let o = order_of(app, &engine_key(&b.id)).filter(|o| o.engine.as_ref().is_some_and(|e| e.to.agent == b.agent) && o.conversations.iter().any(|c| b.chat_session.as_deref() == Some(c.id.as_str())))?;
    serde_json::to_value(engine_said(&o)?).ok()
}

/// What came of order `o`, with the owner's words of it — of the chats the bot's sign-in is for: one left apart is no chat of it.
pub(crate) fn summary(o: &Order) -> Switch {
    let o = &Order { conversations: o.conversations.iter().filter(|c| c.state != "apart" && !c.room).cloned().collect(), ..o.clone() };
    let mut s = Switch { from: o.from.clone(), to: o.to.clone(), conversations: o.conversations.len(), waits: o.waits.clone(), at: o.changed.max(o.at), ..Switch::default() };
    for c in &o.conversations {
        match c.state.as_str() { "now" => s.switched += 1, "turn" => s.after_turn += 1, "terminal" => s.after_terminal += 1, "exit" => s.after_exit += 1, "again" | "refused" => s.failed += 1, _ => if o.waits.is_none() { s.pending += 1 } }
        if matches!(c.state.as_str(), "again" | "refused") {
            let why = c.fail.clone().filter(|w| UNSWITCHED.contains(&w.as_str())).unwrap_or_else(|| if c.state == "again" { "unreached".into() } else { "refused".into() });
            s.failed_chats.push(Unswitched { chat: c.id.clone(), why, error: c.why.clone(), ..Unswitched::default() });
        }
        s.workers.add(&c.workers);
    }
    let owed = o.conversations.iter().filter(|c| owed(c)).count();
    s.note = match o.waits.as_deref() {
        Some("workspace") => t!("The workspace is stopped: the bot's open chats ({owed}) move to the new sign-in as soon as it runs (if the workspace's agent is old, after its update)."),
        Some("adapter") => t!("The workspace's agent cannot move open chats yet: they ({owed}) move to the new sign-in after its update — update the workspace. A new chat begins on the new sign-in at once."),
        Some(_) => t!("The platform's core cannot move open chats yet: they ({owed}) move to the new sign-in after its update — update the platform. A new chat begins on the new sign-in at once."),
        None if s.conversations == 0 => t!("The bot has no open chats: the new sign-in goes to the next chat.").into(),
        None if o.conversations.iter().all(|c| c.state == "now" && !c.asked) => t!("The bot's open chats are on this sign-in already — there is nothing to move.").into(),
        None => {
            let mut parts = vec![t!("Moved to the new sign-in: {} of {} chats", s.switched, s.conversations)];
            if s.pending > 0 { parts.push(t!("being moved: {}", s.pending)); }
            if s.after_turn > 0 { parts.push(t!("after the current turn: {}", s.after_turn)); }
            if s.after_terminal > 0 { parts.push(t!("after the terminal is closed: {}", s.after_terminal)); }
            if s.after_exit > 0 { parts.push(t!("when their process ends: {}", s.after_exit)); }
            if s.workers.any() {
                let w = &s.workers;
                let mut ws = vec![t!("{} at once", w.switched)];
                if w.after_turn > 0 { ws.push(t!("{} after the turn", w.after_turn)); }
                if w.after_terminal > 0 { ws.push(t!("{} after the terminal is closed", w.after_terminal)); }
                if w.after_exit > 0 { ws.push(t!("{} when their process ends", w.after_exit)); }
                parts.push(t!("workers following them: {}", ws.join(", ")));
            }
            if s.failed > 0 {
                let again = o.conversations.iter().find(|c| c.state == "again");
                let why = match again { Some(c) => format!("{} — {AGAIN}", c.why.as_deref().unwrap_or(t!("the workspace did not answer"))), None => o.conversations.iter().find_map(|c| c.why.clone().filter(|_| c.state == "refused")).unwrap_or_default() };
                parts.push(t!("not moved: {}{}", s.failed, if why.is_empty() { String::new() } else { format!(" ({why})") }));
            }
            format!("{}.", parts.join("; "))
        }
    };
    s
}

/// The record of bot `id` at the service (bots.rs `list`): what came of its last new sign-in. None — none was ordered, or it is no open chat's.
pub(crate) fn for_app(app: &App, id: &str) -> Option<Value> { order_of(app, id).filter(told).and_then(|o| serde_json::to_value(named(app, id, summary(&o))).ok()) }

/// What came of a switch of bot `id`, its conversations not switched named as the bot has them now: the common chat by its word,
/// another by its title (botinbox.rs `chat_title`).
fn named(app: &App, id: &str, mut s: Switch) -> Switch {
    if s.failed_chats.is_empty() { return s }
    let Ok(b) = bots::one(app, id) else { return s };
    for f in &mut s.failed_chats { f.common = b.chat_session.as_deref() == Some(f.chat.as_str()); f.title = crate::botinbox::chat_title(app, &b, &f.chat); }
    s
}

// ---- the drive ----

/// The body of the core's switch for bot `b` (cloudd api.rs `session_account_next`): its engine, and its sign-in — the gate as
/// `account: ""`, the pool as `pool: true` (no account named: the core's choice), an account by its id.
fn body_of(b: &Bot) -> Value {
    if b.account == bots::GATE { json!({ "account": "", "agent": b.agent }) } else if b.account.is_empty() { json!({ "pool": true, "agent": b.agent }) } else { json!({ "account": b.account, "agent": b.agent }) }
}

/// The body of the core's choice of engine for the main chat of bot `b` (cloudd enginemove.rs `EngineBody`): its engine and its sign-in
/// (`body_of`), the model and the effort its record names, and the mode a new chat of the bot has (bots.rs `session_body`) — never the one the
/// former engine's start has written into the chat's record.
fn engine_body(b: &Bot) -> Value {
    let mut v = body_of(b);
    v["permission_mode"] = json!("default");
    for (k, x) in [("model", &b.model), ("effort", &b.effort)] { if !x.is_empty() { v[k] = json!(x); } }
    v
}

/// The chat bot `b` has in a room goes on with the engine the bot has now: asked before a turn of it while its record says another one — it changes with that
/// turn's message, as the main chat does with the owner's. A refusal leaves it on the one it has, and the turn goes all the same. False — nobody has answered.
pub(crate) async fn room_follows(app: &App, b: &Bot, chat: &str, health: &Value) -> bool {
    let Some(r) = app.hub.record_of(&b.workspace, chat) else { return true };
    let on = |v: Option<&Value>| v.and_then(|a| a.as_str()) == Some(b.agent.as_str());
    let next = r.get("engine_next").filter(|n| !n.is_null());
    if on(next.and_then(|n| n.get("agent"))) || next.is_none() && on(r.get("agent")) || health.get("engine_switch").and_then(|v| v.as_u64()).unwrap_or(0) < ENGINE_FROM { return true }
    let Err((code, w, _)) = ask(app, &format!("/projects/{}/sessions/{chat}/engine", b.workspace), Some(&engine_body(b)), Duration::from_secs(10)).await else { return true };
    tracing::info!("bot “{}”: the room chat stayed on its former engine: {code} {w}", b.name);
    code != 0 && !(502..=504).contains(&code)
}

/// One call of the core for a switch, within `wait`: its answer — or the status (0 — nothing came), the words of the refusal
/// in a line, and whether it was the core's JSON with an `error` (a core of before has no such route: its page, its router's
/// "not found" — no JSON). `body` — of a POST; None — a DELETE.
async fn ask(app: &App, path: &str, body: Option<&Value>, wait: Duration) -> Result<Value, (u16, String, bool)> {
    let req = app.core_request(if body.is_some() { reqwest::Method::POST } else { reqwest::Method::DELETE }, path).map_err(|e| (0, format!("{e:#}"), false))?.timeout(wait);
    let req = match body { Some(b) => req.json(b), None => req };
    let mut r = app.core_send(req).await.map_err(|e| (0, t!("the core does not answer: {e}"), false))?;
    let status = r.status();
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| (0, t!("the core does not answer: {e}"), false))? {
        if bytes.len() + chunk.len() > ANSWER_MAX { return Err((0, said!("the workspace's answer is over {} KiB — not read", ANSWER_MAX / 1024).into(), false)) }
        bytes.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if status.is_success() { return Ok(v) }
    let error = v.get("error").and_then(|e| e.as_str()).map(str::to_string);
    let json = error.is_some();
    let words = error.unwrap_or_else(|| String::from_utf8_lossy(&bytes[..bytes.len().min(1200)]).into_owned());
    Err((status.as_u16(), crate::botitems::adapters_words(&crate::botitems::line(&words, 300)).to_string(), json))
}

/// Whether the record of conversation `c` (one the adapter marked) in the hub's snapshot of workspace `ws` says it took the
/// sign-in: `Some(true)` — it is on what the adapter said it would take (`want`) with no `account_next`; `Some(false)` — no
/// `account_next`, and not on it: the mark is lost (an adapter put back, a mark gone) — asked again; None — it still waits, or the
/// snapshot does not say.
fn took(app: &App, ws: &str, c: &Conv) -> Option<bool> {
    let r = app.hub.record_of(ws, &c.id)?;
    if r.get("account_next").is_some_and(|n| !n.is_null()) { return None }
    let on = match r.get("account") { Some(Value::String(a)) => a.as_str(), Some(Value::Null) | None => "", _ => return Some(false) };
    Some(c.want.as_deref() == Some(on))
}

/// One drive of what bot `id` owes of its last orders — of its engine for the main chat (`drive_engine`), then of its sign-in for the open
/// conversations (`drive_sign_in`) —, one at a time with the other drives of the bot (`Switching`), within `DRIVE_MAX` for all. A bot that is
/// gone takes its orders with it; a list of the bots that does not read now changes nothing.
pub(crate) async fn drive(app: &App, id: &str) {
    let lock = app.bots.switching.of(id);
    let _one = lock.lock().await;
    drive_held(app, id).await;
}

async fn drive_held(app: &App, id: &str) {
    let deadline = tokio::time::Instant::now() + DRIVE_MAX;
    if order_of(app, id).is_none() && order_of(app, &engine_key(id)).is_none() { return }
    if let Err(ApiError(axum::http::StatusCode::NOT_FOUND, _)) = bots::one(app, id) { gone(app, id); return }
    drive_engine(app, id, deadline).await;
    drive_sign_in(app, id, deadline).await;
}

/// Why nothing of an order can be asked now: its workspace does not run — once it does —, or nobody answered (the words, and whose failure it
/// is: `UNSWITCHED`) — at the next look.
enum Cannot { Stopped, Silent(String, &'static str) }

/// The health of the adapter of bot `b`'s workspace, when it runs and answers.
async fn answers(app: &App, b: &Bot) -> Result<Value, Cannot> {
    match bots::workspace_runs(app, &b.workspace).await {
        Ok(true) => {}
        Ok(false) => return Err(Cannot::Stopped),
        Err(_) => return Err(Cannot::Silent(said!("the core did not answer").into(), "core")),
    }
    bots::reachable(app, &b.workspace).await.map_err(|ApiError(_, e)| Cannot::Silent(crate::botitems::line(e.now(), 300), "unreached"))
}
/// … said in order `n` under `key`.
fn cannot(app: &App, key: &str, n: i64, why: Cannot) {
    change(app, key, n, |o| match why {
        Cannot::Stopped => o.waits = Some("workspace".into()),
        Cannot::Silent(words, whose) => { o.waits = None; for c in o.conversations.iter_mut().filter(|c| to_ask(c)) { c.state = "again".into(); c.why = Some(words.clone()); c.fail = Some(whose.into()); } }
    });
}

/// Whether main chat `chat` of bot `b`, for which the adapter keeps the choice of the bot's engine, has gone there, by its record in the
/// hub's snapshot: on that engine — it has; on another with no such choice — the choice is lost, or was refused at the move: it is asked
/// again, and the refusal is said then. None — the choice still waits, or the snapshot does not say.
fn gone_there(app: &App, b: &Bot, chat: &str) -> Option<bool> {
    let r = app.hub.record_of(&b.workspace, chat)?;
    let there = |v: &Value| v.get("agent").and_then(|a| a.as_str()) == Some(b.agent.as_str());
    match r.get("engine_next").filter(|n| !n.is_null()) { Some(n) if there(n) => None, Some(_) => Some(false), None => Some(there(&r)) }
}

/// Main chat `chat` of bot `id` is on the bot's engine, and order `n` has come through — with what the chat has there (`had`; None — not known)
/// and not with what the choice named: what is new goes by the usual doors, the sign-in by the order of it (`due`), driven next, the model and
/// the effort at once. Under the bot's lock and by its record as it is then: an edit on its way tells the chat its model itself, and the older
/// word must not come after the newer; one that comes next finds the order through and the rest owed, or neither.
async fn settle(app: &App, id: &str, n: i64, chat: &str, had: Option<&Had>) {
    let lock = app.bots.of(id);
    let _one = lock.lock().await;
    let Ok(b) = bots::one(app, id) else { return };
    if !change(app, &engine_key(id), n, |o| { o.waits = None; for c in &mut o.conversations { c.state = "now".into(); } }) { return }
    due(app, &b, chat, had.and_then(|h| h.account.as_deref()));
    bots::tell_engine(app, &b, chat, had.map(|h| (h.model.as_str(), h.effort.as_str()))).await;
}

/// Main chat `chat` of bot `b`, on sign-in `on` of the bot's engine (None — not known), is owed the bot's own: it comes into the order of the
/// sign-in as any open chat — asked, tried again, and said (`account_switch`). On it already: nothing.
fn due(app: &App, b: &Bot, chat: &str, on: Option<&str>) {
    if on == Some(b.account.as_str()) { return }
    let _one = KEEP.lock().unwrap_or_else(|p| p.into_inner());
    let (at, before) = (now_ms(), order_of(app, &b.id));
    let n = before.as_ref().map_or(at, |o| at.max(o.n + 1));
    let mut o = before.filter(|o| o.to == b.account).unwrap_or_else(|| Order { n, from: on.unwrap_or_default().to_string(), to: b.account.clone(), at, ..Order::default() });
    o.conversations.retain(|c| c.id != chat);
    o.conversations.insert(0, Conv { id: chat.to_string(), state: "ask".into(), on: on.map(str::to_string), ..Conv::default() });
    o.changed = at;
    put(app, &b.id, Some(&o));
}

/// The choice of order `n` cannot be handed over yet — `what`: the adapter, or the core, is one of before —: it goes after the update. But a
/// chat that is on the bot's engine — by its record at the hub, or, with none, because it never left — has nothing to go for: no choice of
/// another engine can wait in it there, and what is new of the rest goes by the usual doors, which are there.
async fn not_yet(app: &App, b: &Bot, n: i64, chat: &str, e: &EngineOrder, what: &str) {
    let there = app.hub.record_of(&b.workspace, chat).and_then(|r| r.get("agent")?.as_str().map(|a| a == b.agent)).unwrap_or(e.from.agent == b.agent);
    if there { settle(app, &b.id, n, chat, e.had.as_ref().filter(|_| e.from.agent == b.agent)).await } else { change(app, &engine_key(&b.id), n, |o| o.waits = Some(what.into())); }
}

/// What bot `id` owes of its new engine (`Order::engine`): its main chat is asked of the core once the bot's settings are written in the
/// workspace, while that runs and its adapter and the core can. A chat the adapter keeps the choice for leaves the debt once its record says
/// it has gone (`gone_there`). An order the bot's record no longer names is left alone; a main chat started anew since takes its order away.
async fn drive_engine(app: &App, id: &str, deadline: tokio::time::Instant) {
    let key = engine_key(id);
    let (Some(o), Ok(b)) = (order_of(app, &key), bots::one(app, id)) else { return };
    let (n, Some(e)) = (o.n, o.engine.clone()) else { return };
    if e.to.agent != b.agent { return }
    let Some(c) = o.conversations.first().filter(|c| b.chat_session.as_deref() == Some(c.id.as_str())) else { leave(app, &key, n); return };
    if c.state == "message" {
        let Some(there) = gone_there(app, &b, &c.id) else { return };
        if there && e.back { return settle(app, id, n, &c.id, app.hub.record_of(&b.workspace, &c.id).map(|r| Had::of(&had_there(&b, &r))).as_ref()).await }
        change(app, &key, n, |o| for c in &mut o.conversations { c.state = if there { "now" } else { "ask" }.into(); });
        if there { return }
    } else if !to_ask(c) { return }
    // (whether the workspace runs first: stopped, its settings are behind too, and it is the start the owner has to know of. Then the settings:
    // an adapter that still reads a dispatcher there refuses the engine, and a refusal is not asked again. A choice the owner has taken back does
    // not wait for them)
    let health = match answers(app, &b).await { Ok(h) => h, Err(why) => { cannot(app, &key, n, why); return } };
    if bots::file_behind(app, &b) {
        if comes_back(app, &b) && o.waits.as_deref() != Some("settings") && !take_back(app, &b, &c.id).await { return }
        change(app, &key, n, |o| o.waits = Some("settings".into()));
        return
    }
    if health.get("engine_switch").and_then(|v| v.as_u64()).unwrap_or(0) < ENGINE_FROM { return not_yet(app, &b, n, &c.id, &e, "adapter").await }
    let left = || WAIT.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
    if !change(app, &key, n, |o| o.waits = None) || left().is_zero() { return }
    let path = format!("/projects/{}/sessions/{}/engine", b.workspace, c.id);
    let r = ask(app, &path, Some(&engine_body(&b)), left()).await;
    let word = r.as_ref().ok().and_then(|v| v.get("switched")).and_then(|w| w.as_str()).and_then(|w| ENGINE_SWITCHED.into_iter().find(|x| *x == w));
    // (a core of before: its page, its router's "not found")
    if matches!(&r, Ok(v) if !v.is_object()) || matches!(&r, Err((404 | 405, _, false))) { return not_yet(app, &b, n, &c.id, &e, "core").await }
    // a refusal changes nothing in the adapter, and it may keep the choice of an order before this one: the chat's next message would take it to
    // an engine, or on a sign-in, the bot has no more, while the owner reads that it stayed. Taken back; no word of that — both again
    let no = |r: &Result<Value, (u16, String, bool)>| matches!(r, Err((400 | 404 | 405 | 409, _, _)));
    let refused = no(&r) && { let back = ask(app, &path, None, left()).await; back.is_ok() || no(&back) };
    let still = change(app, &key, n, |o| {
        let Some(x) = o.conversations.first_mut() else { return };
        (x.asked, x.why, x.fail) = (true, None, None);
        match (&r, word) {
            (_, Some("message")) => { x.state = "message".into(); if let Some(e) = &mut o.engine { e.back = r.as_ref().is_ok_and(|v| v.get("back") == Some(&json!(true))); } }
            (_, Some("now")) => x.state = "now".into(),
            // (through with what is owed besides: `settle`)
            (_, Some(_)) => {}
            (Ok(_), None) => { x.state = "again".into(); x.why = Some(t!("the answer says nothing of the change of engine").into()); x.fail = Some("unreached".into()); }
            (Err((code, words, _)), None) => { x.state = if refused { "refused" } else { "again" }.into(); x.why = Some(words.clone()); x.fail = Some(unswitched(*code, words).into()); }
        }
    });
    if !still { return }
    // (the chat is on the engine already — it came back before it went, or a choice before this one took it there —, and what it runs with
    // there is not the choice's to set: its sign-in and its model go by the usual doors, what is new of them since the chat was on that engine)
    if word == Some("same") { settle(app, id, n, &c.id, e.had.as_ref().filter(|_| e.from.agent == b.agent)).await; }
    if let Some(s) = order_of(app, &key).filter(|o| o.n == n).and_then(|o| engine_said(&o)).filter(|s| matches!(s.state.as_str(), "again" | "refused")) { tracing::info!("bot “{}” ({}): {}", b.name, b.id, s.note); }
}

/// How long the way back from a choice (`take_back`) is waited for at the core: the settings of the bot may wait behind it (`stays`).
const BACK_WAIT: Duration = Duration::from_secs(10);

/// The choice of engine main chat `chat` of bot `b` may still keep, taken from the adapter: the bot is back on the engine the chat has not left
/// (`comes_back`), and the rest of that — its sign-in, its model — waits for the settings, while a message would take the chat along. Whether none
/// is kept there now.
async fn take_back(app: &App, b: &Bot, chat: &str) -> bool {
    match ask(app, &format!("/projects/{}/sessions/{chat}/engine", b.workspace), None, BACK_WAIT).await {
        Ok(_) | Err((400 | 404 | 405 | 409, _, _)) => true,
        Err((_, why, _)) => { tracing::info!("bot “{}” ({}): the main chat's move was not called off: {why}", b.name, b.id); false }
    }
}

/// The bot's new engine was taken back while its workspace was stopped, and the owner has read that the main chat stays where it is (`engine_said`).
/// The adapter, started again, holds the chats of its bots only until their settings are written: a message left in the queue would take this one
/// to the other engine then. So the choice is taken back right before they are (bots.rs `write_settings`), whoever writes them.
pub(crate) async fn stays(app: &App, b: &Bot) {
    if order_of(app, &engine_key(&b.id)).is_none_or(|o| o.waits.as_deref() != Some("workspace") || !o.conversations.iter().any(to_ask)) || !comes_back(app, b) { return }
    if let Some(chat) = main_of(b) { take_back(app, b, &chat).await; }
}

/// What bot `id` owes of its new sign-in: the conversations closed since leave it, the marked ones whose record took the sign-in leave the
/// debt (`took`); then, while the workspace runs and its adapter and the core can, each owed one is asked of the core (`ask`), one at a
/// time, and what came of it is kept after each. An order the bot's record no longer names (a newer edit is ordering its own) is left
/// alone. A side chat on another engine than the bot's is left apart, with nothing said: the bot's sign-in is not its.
async fn drive_sign_in(app: &App, id: &str, deadline: tokio::time::Instant) {
    let (Some(o), Ok(b)) = (order_of(app, id), bots::one(app, id)) else { return };
    let n = o.n;
    if b.account != o.to { return }
    let open = open_of(&b);
    change(app, id, n, |o| {
        o.conversations.retain(|c| open.contains(&c.id));
        for c in o.conversations.iter_mut().filter(|c| marked(c)) {
            match took(app, &b.workspace, c) { Some(true) => { c.state = "now".into(); c.want = None; } Some(false) => c.state = "ask".into(), None => {} }
        }
    });
    let Some(o) = order_of(app, id).filter(|o| o.n == n) else { return };
    if !o.conversations.iter().any(to_ask) { change(app, id, n, |o| o.waits = None); return }
    // the workspace: stopped — once it runs; the core not answering — at the next look
    let health = match answers(app, &b).await { Ok(h) => h, Err(why) => { cannot(app, id, n, why); return } };
    if health.get("bot_account").and_then(|v| v.as_u64()).unwrap_or(0) < FROM { change(app, id, n, |o| o.waits = Some("adapter".into())); return }
    // (asked from here on: an order that takes this one's place while an answer is on its way must not take the chat for where it was)
    change(app, id, n, |o| { o.waits = None; for c in o.conversations.iter_mut().filter(|c| to_ask(c)) { c.asked = true; } });
    let mut answered = false;
    for c in o.conversations.iter().filter(|c| to_ask(c)) {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() || bots::one(app, id).map(|x| x.account != o.to).unwrap_or(true) { break }
        let path = format!("/projects/{}/sessions/{}/account/next", b.workspace, c.id);
        let r = ask(app, &path, Some(&body_of(&b)), WAIT.min(left)).await;
        // (a core of before: its page, its router's "not found" — the first asked tells it, for all of them)
        let before = match &r { Ok(v) => !answered && word_of(v).is_none() && !v.is_object(), Err((404 | 405, _, false)) => !answered, Err(_) => false };
        if before { change(app, id, n, |o| o.waits = Some("core".into())); break }
        let elsewhere = matches!(&r, Err((409, e, _)) if unswitched(409, e) == "engine") && b.chat_session.as_deref() != Some(c.id.as_str());
        let still = change(app, id, n, |o| {
            let Some(x) = o.conversations.iter_mut().find(|x| x.id == c.id) else { return };
            // (on an engine the orders do not have it on: the owner's own doing, and which one it is nobody has said yet)
            if elsewhere { x.state = "apart".into(); if x.agent.is_none() { (x.own, x.on, x.with) = (true, None, None); } return }
            x.why = None;
            x.fail = None;
            // (the adapter takes it: it is on the bot's engine)
            if r.as_ref().is_ok_and(|v| word_of(v).is_some()) { x.agent = None; }
            match &r {
                Ok(v) => match word_of(v) {
                    Some("now" | "same") => { x.state = "now".into(); x.want = None; x.workers = Workers::of(v.get("workers").unwrap_or(&Value::Null)); }
                    Some(w) => { x.state = w.into(); x.want = want_of(v); x.workers = Workers::of(v.get("workers").unwrap_or(&Value::Null)); }
                    None => { x.state = "again".into(); x.why = Some(t!("the answer says nothing of the move").into()); x.fail = Some("unreached".into()); }
                },
                // no answer, the core's 5xx: tried again; a refusal by meaning (400, 409, the core's 404 with its words): not again
                Err((code, e, _)) if *code == 0 || *code >= 500 => { x.state = "again".into(); x.why = Some(e.clone()); x.fail = Some(unswitched(*code, e).into()); }
                Err((code @ (400 | 404 | 405 | 409), e, _)) => { x.state = "refused".into(); x.why = Some(e.clone()); x.fail = Some(unswitched(*code, e).into()); }
                Err((code, e, _)) => { x.state = "again".into(); x.why = Some(e.clone()); x.fail = Some(unswitched(*code, e).into()); }
            }
        });
        if !still { return }
        answered |= r.as_ref().is_ok_and(|v| word_of(v).is_some());
    }
    if let Some(o) = order_of(app, id).filter(|o| o.n == n) {
        let s = summary(&o);
        if s.failed > 0 { tracing::info!("bot “{}” ({}): the new sign-in did not reach all the chats — {}", b.name, b.id, s.note); }
    }
}

/// The word of a switch in an answer of the core (`SWITCHED`); None — none: no switch in it.
fn word_of(v: &Value) -> Option<&'static str> { v.get("switched").and_then(|w| w.as_str()).and_then(|w| SWITCHED.iter().find(|x| **x == w).copied()) }

/// The account a marked conversation's record is to take, as the adapter's answer says it (`account_next.account`: a plain id, or
/// null — the gate, ``); None — not said.
fn want_of(v: &Value) -> Option<String> {
    match v.pointer("/account_next/account")? { Value::Null => Some(String::new()), Value::String(a) if crate::ids::plain_id(a) => Some(a.clone()), _ => None }
}

/// What came of an edit for the chats the bot has open (`after_edit`): of its new sign-in, of its new engine for the main chat.
#[derive(Debug, Default)]
pub(crate) struct Said { pub account: Option<Switch>, pub engine: Option<EngineSwitch> }

/// After the edit of bot `id` (bots.rs `edit`, its lock let go): what it owes is driven — the orders the edit made, or one left owing when
/// the same is saved again —, in a task of its own: the owner leaving does not stop it. The answer waits for it `ANSWER_WAIT` at most:
/// what came of it by then. `account`, `engine` — whether the edit made the order of it; None — the edit names nothing of it, and nothing
/// is said of it; nor is of one neither ordered nor owed. (The order of a sign-in may be made on the way: `due`.)
pub(crate) async fn after_edit(app: &Arc<App>, id: &str, account: Option<bool>, engine: Option<bool>) -> Said {
    let key = engine_key(id);
    let of = |key: &str, made: Option<bool>| made.and_then(|made| order_of(app, key).filter(|o| made || o.conversations.iter().any(owed)));
    let (named_account, last) = (account.is_some(), order_of(app, id).map_or(0, |o| o.n));
    let (account, engine) = (of(id, account), of(&key, engine));
    if account.is_none() && engine.is_none() { return Said::default() }
    let (app2, id2) = (app.clone(), id.to_string());
    let task = tokio::spawn(async move { drive(&app2, &id2).await });
    let _ = tokio::time::timeout(answer_wait(app), task).await;
    let account = order_of(app, id).filter(|x| named_account && told(x) && (x.n > last || account.is_some_and(|o| o.n == x.n)));
    let engine = engine.and_then(|o| order_of(app, &key).filter(|x| x.n == o.n));
    Said { account: account.map(|o| named(app, id, summary(&o))), engine: engine.and_then(|o| engine_said(&o)) }
}

/// Whether bot `id` owes anything of its orders.
fn owes(app: &App, id: &str) -> bool { [id, &engine_key(id)].iter().any(|k| order_of(app, k).is_some_and(|o| o.conversations.iter().any(owed))) }

/// The hub's base look found these workspaces running (hub.rs, every 30 s): the debts of their bots are driven, each in the
/// background — a bot whose drive is under way is skipped. A main chat on its way elsewhere than its bot, with no order, gets one first
/// (`mend`).
pub fn on_running(app: &Arc<App>, running: &[String]) {
    for b in bots::all(app).into_iter().filter(|b| running.contains(&b.workspace)) {
        mend(app, &b);
        if owes(app, &b.id) { drive_soon(app, b.id); }
    }
}

/// What bot `id` owes, driven in the background — unless a drive of it is under way.
fn drive_soon(app: &Arc<App>, id: String) {
    let app = app.clone();
    tokio::spawn(async move {
        let lock = app.bots.switching.of(&id);
        let Ok(_one) = lock.try_lock() else { return };
        drive_held(&app, &id).await;
    });
}

/// The hub has taken in a snapshot of workspace `ws` (hub.rs `take_in`): of a main chat that has gone since the last one its order says so now, not at
/// the next look — it is on its bot's new engine and out of the debt, or has gone from the one it was to stay on (`mend`). The workspace may stop
/// before that look, and the order would have the chat where it was: the owner would read that it stays there (`engine_said`).
pub(crate) fn frame(app: &Arc<App>, ws: &str) {
    let all = orders(app);
    if !all.keys().any(|k| k.ends_with(ENGINE)) { return }
    let there = |b: &Bot| order_of(app, &engine_key(&b.id)).is_some_and(|o| o.conversations.iter().any(|c| c.state == "message" && gone_there(app, b, &c.id) == Some(true)));
    for b in bots::all(app).into_iter().filter(|b| b.workspace == ws && all.contains_key(&engine_key(&b.id))) {
        // (nothing else is mended here: a snapshot may be of a moment before the answer an order is through by)
        if there(&b) || comes_back(app, &b) && mend(app, &b) { drive_soon(app, b.id); }
    }
}

/// The hub has subscribed to the adapter of workspace `ws` (bots.rs `on_subscribed`, after the files behind their records are
/// written): the debts of its bots are driven, each in a task of its own — waited for `ANSWER_WAIT` at most, before the adapter
/// hears the settings are fresh: a conversation of a bot that starts it by itself meanwhile starts where it goes on.
pub(crate) async fn on_subscribed(app: &Arc<App>, ws: &str) {
    let tasks: Vec<_> = bots::all(app).into_iter().filter(|b| b.workspace == ws && owes(app, &b.id))
        .map(|b| { let app = app.clone(); tokio::spawn(async move { drive(&app, &b.id).await }) }).collect();
    if tasks.is_empty() { return }
    let _ = tokio::time::timeout(answer_wait(app), futures_util::future::join_all(tasks)).await;
}

/// Whether the host's inbox holds a message to conversation `chat` of bot `b` now (`now`, ms; botinbox.rs): its switch — to the bot's engine,
/// to its new sign-in — is owed and not asked or not answered yet, and its workspace's adapter and the core can — at most `HOLD_MS` from the
/// first hold of the order. The word of the hold (`engine`, `account`) and the owner's words of it; None — it goes.
pub(crate) fn holds(app: &App, b: &Bot, chat: &str, now: i64) -> Option<(&'static str, String)> {
    let held = |key: String| -> bool {
        let Some(o) = order_of(app, &key) else { return false };
        if matches!(o.waits.as_deref(), Some("adapter" | "core")) || !o.conversations.iter().any(|c| c.id == chat && to_ask(c)) { return false }
        let mut since = app.bots.switching.held.lock().unwrap_or_else(|p| p.into_inner());
        since.retain(|(k, n), _| *k != key || *n == o.n);
        now - *since.entry((key, o.n)).or_insert(now) < HOLD_MS
    };
    if held(engine_key(&b.id)) { return Some(("engine", t!("the chat's engine is still changing — the message goes on {} as soon as the workspace answers (2 minutes at most)", bots::engine_title(&b.agent)))) }
    held(b.id.clone()).then(|| ("account", t!("the chat's sign-in is still changing — the message goes on the new one as soon as it is in place (2 minutes at most)").to_string()))
}

/// `PUT /bots/{id}` (bots.rs `edit`): the record as it is saved, and — when the edit names a sign-in, a new one or the same one
/// with switches owed — what came of it for the conversations the bot has open (`account_switch`); when it names an engine or what goes with
/// it — what became of the main chat (`engine_switch`: `EngineSwitch`). An app of before reads the record and leaves the fields.
pub async fn update(state: State<Arc<App>>, path: Path<String>, patch: Json<Value>) -> Result<Json<Value>, Refusal> {
    let (Json(b), said) = bots::edit(state, path, patch).await?;
    let failed = |e: serde_json::Error| ApiError::from(anyhow::Error::from(e));
    let mut v = serde_json::to_value(&b).map_err(failed)?;
    if let Some(s) = said.account { v["account_switch"] = serde_json::to_value(s).map_err(failed)?; }
    if let Some(s) = said.engine { v["engine_switch"] = serde_json::to_value(s).map_err(failed)?; }
    Ok(Json(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Query;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    const WS: &str = "orbit-api";
    const PILOT: &str = "a1b2c3d4e5f6";
    const OWL: &str = "b1b2c3d4e5f6";
    /// The bot's chat and the conversation open next to it.
    const C1: &str = "c0000000-0000-4000-8000-0000000000c1";
    const C2: &str = "c0000000-0000-4000-8000-0000000000c2";
    const W1: &str = "5e000000-0000-4000-8000-0000000000e1";
    const OLD: &str = "claude-1a2b3c4d";
    const NEW: &str = "claude-5e6f7a8b";

    /// A core with one workspace and its adapter, as the tests tell them to be.
    #[derive(Default)]
    struct Core {
        stopped: AtomicBool,
        /// the adapter's health
        health: Mutex<Value>,
        /// what the core answers a switch of a conversation with: (status, body); none — `{id, switched: "now", workers: []}`
        answers: Mutex<HashMap<String, (u16, String)>>,
        /// how long a switch takes at the core
        slow: Mutex<Duration>,
        calls: Mutex<Vec<String>>,
        /// the bodies of the switches, by the conversation
        switched: Mutex<Vec<(String, Value)>>,
        /// the choices of an engine, and what the core answers the next ones with — then `{switched: "message"}`
        chosen: Mutex<Vec<(String, Value)>>,
        choices: Mutex<Vec<(u16, Value)>>,
        /// how long a choice of an engine takes at the core; whether the way back from one is not answered (502)
        slow_choice: Mutex<Duration>,
        keeps: AtomicBool,
        /// what the conversations were told by the usual doors: which, what, the body
        told: Mutex<Vec<(String, String, Value)>>,
        /// the workspace takes no file; its chats take no word by the usual doors (502)
        full_disk: AtomicBool,
        deaf: AtomicBool,
    }
    impl Core {
        fn answer(&self, id: &str, status: u16, body: &str) { self.answers.lock().unwrap().insert(id.to_string(), (status, body.to_string())); }
        fn switches(&self) -> Vec<(String, Value)> { std::mem::take(&mut *self.switched.lock().unwrap()) }
        fn asked(&self) -> Vec<String> { self.switches().into_iter().map(|(s, _)| s).collect() }
        fn engines(&self) -> Vec<(String, Value)> { std::mem::take(&mut *self.chosen.lock().unwrap()) }
        fn chooses(&self, code: u16, v: Value) { self.choices.lock().unwrap().push((code, v)); }
        fn told(&self) -> Vec<(String, String, Value)> { std::mem::take(&mut *self.told.lock().unwrap()) }
        /// the choices taken back since: of which conversations
        fn dropped(&self) -> Vec<String> { let mut c = self.calls.lock().unwrap(); let out = c.iter().filter_map(|x| x.strip_prefix("DELETE engine ").map(str::to_string)).collect(); c.retain(|x| !x.starts_with("DELETE engine ")); out }
    }

    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        *core.health.lock().unwrap() = json!({ "version": "0.1.0", "bot_threads": true, "bot_items": 3, "bot_inbox": 1, "bot_pause": 2, "bot_host_limit": 1, "bot_account": 1, "engine_switch": 1 });
        type S = State<Arc<Core>>;
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": if c.stopped.load(Ordering::Relaxed) { "stopped" } else { "running" } } })) }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move { Json(c.health.lock().unwrap().clone()) }))
            .route("/api/projects/{p}/fs/mkdir", axum::routing::post(|| async { Json(json!({})) }))
            .route("/api/projects/{p}/fs/file", axum::routing::put(|State(c): S, Query(q): Query<HashMap<String, String>>| async move { if c.full_disk.load(Ordering::Relaxed) { return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "no space" }))) } c.calls.lock().unwrap().push(format!("PUT fs {}", q["path"])); (StatusCode::OK, Json(json!({}))) }))
            .route("/api/projects/{p}/engines", axum::routing::get(|| async { let e = |id: &str, title: &str, modes: Value| json!({ "id": id, "title": title, "installed": true, "bot": { "modes": modes }, "worker": {} }); Json(json!({ "engines": [e("claude", "Claude Code", json!(["dispatcher", "full"])), e("codex", "Codex", json!(["full"])), e("pi", "pi", json!(["full"]))] })) }))
            .route("/api/projects/{p}/sessions/{s}/engine", axum::routing::post(|State(c): S, Path((_, s)): Path<(String, String)>, Json(b): Json<Value>| async move {
                c.calls.lock().unwrap().push(format!("POST engine {s}"));
                c.chosen.lock().unwrap().push((s, b));
                let (code, v) = { let mut next = c.choices.lock().unwrap(); if next.is_empty() { (200, json!({ "switched": "message" })) } else { next.remove(0) } };
                let slow = *c.slow_choice.lock().unwrap();
                tokio::time::sleep(slow).await;
                match v { Value::String(page) => (StatusCode::from_u16(code).unwrap(), page).into_response(), v => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response() } })
                .delete(|State(c): S, Path((_, s)): Path<(String, String)>| async move {
                c.calls.lock().unwrap().push(format!("DELETE engine {s}"));
                if c.keeps.load(Ordering::Relaxed) { (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) } else { (StatusCode::OK, Json(json!({ "dropped": true }))) } }))
            .route("/api/projects/{p}/sessions/{s}/account/next", axum::routing::post(|State(c): S, Path((_, s)): Path<(String, String)>, Json(b): Json<Value>| async move {
                c.calls.lock().unwrap().push(format!("POST next {s}"));
                c.switched.lock().unwrap().push((s.clone(), b));
                let slow = *c.slow.lock().unwrap();
                if !slow.is_zero() { tokio::time::sleep(slow).await; }
                c.calls.lock().unwrap().push(format!("next {s} done"));
                match c.answers.lock().unwrap().get(&s).cloned() {
                    Some((status, body)) => (StatusCode::from_u16(status).unwrap(), body).into_response(),
                    None => Json(json!({ "id": s, "switched": "now", "workers": [] })).into_response(),
                } }))
            .route("/api/projects/{p}/sessions/{s}/{what}", axum::routing::post(|State(c): S, Path((_, s, what)): Path<(String, String, String)>, Json(b): Json<Value>| async move { if c.deaf.load(Ordering::Relaxed) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) } c.calls.lock().unwrap().push(format!("POST {what} {s}")); c.told.lock().unwrap().push((s, what, b)); (StatusCode::OK, Json(json!({}))) }))
            .route("/api/projects/{p}/bots/{*op}", axum::routing::any(|State(c): S, Path((_, op)): Path<(String, String)>| async move { c.calls.lock().unwrap().push(format!("bots/{op}")); Json(json!({ "fresh": true, "waited": false })) }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        let thread = |s: &str| json!({ "session": s, "kind": "chat", "created_at": 1_790_000_100i64, "title": "Report" });
        app.store.put_kv("bots", &json!([
            { "id": PILOT, "workspace": WS, "name": "Pilot", "slug": "pilot", "avatar": "face:pilot:blue", "agent": "claude", "mode": "full", "account": OLD, "chat_session": C1, "threads": [thread(C2)] },
            { "id": OWL, "workspace": WS, "name": "Owl", "slug": "owl", "avatar": "face:pilot:blue", "agent": "claude", "mode": "full", "account": OLD, "threads": [] }])).unwrap();
        (app, core, dir)
    }
    async fn edit(app: &Arc<App>, id: &str, patch: Value) -> Value { update(State(app.clone()), Path(id.to_string()), Json(patch)).await.ok().unwrap().0 }
    fn behind(app: &App) -> bool { bots::settings_behind(app, &bots::one(app, PILOT).unwrap()) }
    /// What came of it, without its moment.
    fn said(v: &Value) -> Value { let mut s = v["account_switch"].clone(); if let Some(o) = s.as_object_mut() { assert!(o.remove("at").is_some_and(|a| a.as_i64().is_some_and(|a| a > 0)), "{v}"); } s }
    /// Where each conversation of the bot's order is.
    fn states(app: &App) -> Vec<(String, String)> { order_of(app, PILOT).map(|o| o.conversations.into_iter().map(|c| (c.id, c.state)).collect()).unwrap_or_default() }
    fn st(pairs: &[(&str, &str)]) -> Vec<(String, String)> { pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }
    /// The adapter's answer for a conversation it marked to switch after its turn, to `to`.
    fn marked_to(id: &str, to: &str) -> String { json!({ "id": id, "switched": "turn", "account": OLD, "account_next": { "account": to, "at": 1_790_000_200_000u64, "why": "turn" }, "workers": [] }).to_string() }
    /// The hub's subscription took in these records of the workspace.
    fn snapshot(app: &App, sessions: Value) { app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "hub": true, "sessions": sessions, "ptys": [] })]); }

    /// A new sign-in goes to every conversation the bot has open — its chat and the one next to it —, after its settings are
    /// written: each asked of the core with the bot's engine and the sign-in in the core's words (an account, the gate as `""`,
    /// the pool as no account named). The answer of the edit says what came of it, in numbers and words, the workers by their
    /// words; the adapter's word is taken only as its words and plain ids. An edit without a new sign-in asks nothing; a bot with
    /// no conversation open — the next conversation's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_sign_in_goes_to_every_conversation_the_bot_has_open() {
        let (app, core, dir) = rig().await;
        core.answer(C1, 200, &json!({ "id": C1, "switched": "now", "workers": [{ "id": W1, "switched": "now" }, { "id": "../w", "switched": "now" }, { "id": "w3", "switched": "soon" }] }).to_string());
        core.answer(C2, 200, &json!({ "id": C2, "switched": "turn", "workers": [{ "id": "w4", "switched": "turn" }, { "id": "w5", "switched": "terminal" }] }).to_string());
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account"].as_str(), v["name"].as_str()), (Some(NEW), Some("Pilot")), "the record, as before");
        assert_eq!(said(&v), json!({ "from": OLD, "to": NEW, "conversations": 2, "switched": 1, "after_turn": 1, "after_terminal": 0, "after_exit": 0, "workers": { "switched": 1, "after_turn": 1, "after_terminal": 1, "after_exit": 0 }, "failed": 0, "pending": 0,
            "note": "Moved to the new sign-in: 1 of 2 chats; after the current turn: 1; workers following them: 1 at once, 1 after the turn, 1 after the terminal is closed." }));
        assert_eq!(core.switches(), [(C1.to_string(), json!({ "account": NEW, "agent": "claude" })), (C2.to_string(), json!({ "account": NEW, "agent": "claude" }))]);
        let calls = core.calls.lock().unwrap().clone();
        let file = calls.iter().position(|c| c == "PUT fs /home/coder/.cloudos/bots/a1b2c3d4e5f6.json").unwrap();
        assert!(calls.iter().position(|c| c.starts_with("POST next")).unwrap() > file, "the settings first: {calls:?}");
        assert!(!behind(&app), "no file behind its record: the switch is a debt of its own");
        // the gate and the pool in the core's words; an edit of something else asks nothing
        core.answers.lock().unwrap().clear();
        assert_eq!(edit(&app, PILOT, json!({ "account": "gate" })).await["account_switch"]["switched"], json!(2));
        assert_eq!(core.switches(), [(C1.to_string(), json!({ "account": "", "agent": "claude" })), (C2.to_string(), json!({ "account": "", "agent": "claude" }))]);
        assert_eq!(edit(&app, PILOT, json!({ "account": "" })).await["account_switch"]["from"], json!("gate"));
        assert_eq!(core.switches(), [(C1.to_string(), json!({ "pool": true, "agent": "claude" })), (C2.to_string(), json!({ "pool": true, "agent": "claude" }))]);
        let v = edit(&app, PILOT, json!({ "role": "reviewer" })).await;
        assert!(v.get("account_switch").is_none() && core.switches().is_empty(), "{v}");
        // … and the same sign-in saved again with nothing owed: nothing asked, nothing said
        let v = edit(&app, PILOT, json!({ "account": "" })).await;
        assert!(v.get("account_switch").is_none() && core.switches().is_empty(), "{v}");
        // a bot with no conversation open: the next conversation's, nothing asked
        let v = edit(&app, OWL, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"]["conversations"].clone(), v["account_switch"]["note"].as_str()), (json!(0), Some("The bot has no open chats: the new sign-in goes to the next chat.")));
        assert!(core.switches().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace: the edit says the open conversations move once it runs, and asks nothing; when the hub subscribes to
    /// its adapter, the files behind are written and the conversations switched — before the adapter hears the settings are fresh.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_workspace_switches_its_conversations_once_it_runs() {
        let (app, core, dir) = rig().await;
        core.stopped.store(true, Ordering::Relaxed);
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!(said(&v), json!({ "from": OLD, "to": NEW, "conversations": 2, "switched": 0, "after_turn": 0, "after_terminal": 0, "after_exit": 0, "workers": { "switched": 0, "after_turn": 0, "after_terminal": 0, "after_exit": 0 }, "failed": 0, "pending": 0, "waits": "workspace",
            "note": "The workspace is stopped: the bot's open chats (2) move to the new sign-in as soon as it runs (if the workspace's agent is old, after its update)." }));
        assert!(core.switches().is_empty() && behind(&app));
        // it runs: the subscription writes what is behind, switches the conversations, then says the settings are fresh
        core.stopped.store(false, Ordering::Relaxed);
        let n = core.calls.lock().unwrap().len();
        assert!(bots::on_subscribed(&app, WS).await);
        let calls: Vec<String> = core.calls.lock().unwrap()[n..].to_vec();
        let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("{c}: {calls:?}"));
        assert!(at("PUT fs /home/coder/.cloudos/bots/a1b2c3d4e5f6.json") < at(&format!("POST next {C1}")) && at(&format!("next {C2} done")) < at("bots/fresh"), "{calls:?}");
        assert_eq!(core.switches().len(), 2);
        assert!(!behind(&app));
        assert_eq!(states(&app), st(&[(C1, "now"), (C2, "now")]), "out of the debt");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace, the owner goes back to the sign-in its conversations are on before it runs: nothing is promised and
    /// nothing asked — they were never moved.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_return_while_the_workspace_is_stopped_promises_nothing() {
        let (app, core, dir) = rig().await;
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(edit(&app, PILOT, json!({ "account": NEW })).await["account_switch"]["waits"].as_str(), Some("workspace"));
        let v = edit(&app, PILOT, json!({ "account": OLD })).await;
        assert_eq!((v["account_switch"].get("waits"), v["account_switch"]["note"].as_str()), (None, Some("The bot's open chats are on this sign-in already — there is nothing to move.")), "{v}");
        core.stopped.store(false, Ordering::Relaxed);
        assert!(bots::on_subscribed(&app, WS).await);
        assert!(core.switches().is_empty(), "nothing asked");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A 404 of the core's own — its JSON with its words (the account named is gone from the core, "account … not found") — is a
    /// refusal of that conversation in its words, not a core of before: the next conversation is asked.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_404_of_the_cores_own_is_a_refusal_of_that_conversation_alone() {
        let (app, core, dir) = rig().await;
        core.answer(C1, 404, &json!({ "error": format!("account {NEW} not found") }).to_string());
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"].get("waits"), v["account_switch"]["note"].as_str()), (None, Some("Moved to the new sign-in: 1 of 2 chats; not moved: 1 (account claude-5e6f7a8b not found).")), "{v}");
        // … which one and why, by fields
        assert_eq!(v["account_switch"]["failed_chats"], json!([{ "chat": C1, "common": true, "why": "refused", "error": "account claude-5e6f7a8b not found" }]));
        assert_eq!((core.asked(), states(&app)), (vec![C1.to_string(), C2.to_string()], st(&[(C1, "refused"), (C2, "now")])), "the conversation next to it is asked");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An adapter that cannot switch yet (no `bot_account`), a core that cannot (its answer is no switch: its page, its router's
    /// "not found"): the answer says the conversations move after its update, and the debt waits for it — the hub's look asks
    /// them once it can. A stopped workspace that starts with such an adapter keeps its debt too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adapter_or_a_core_of_before_keeps_the_debt_until_it_can() {
        let (app, core, dir) = rig().await;
        let before = json!({ "version": "0.1.0", "bot_pause": 2, "bot_host_limit": 1 });
        let can = json!({ "version": "0.1.0", "bot_pause": 2, "bot_host_limit": 1, "bot_account": 1 });
        let running: Vec<String> = vec![WS.into()];
        // an adapter of before
        *core.health.lock().unwrap() = before.clone();
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"]["waits"].as_str(), v["account_switch"]["note"].as_str()), (Some("adapter"), Some("The workspace's agent cannot move open chats yet: they (2) move to the new sign-in after its update — update the workspace. A new chat begins on the new sign-in at once.")));
        assert!(core.switches().is_empty() && !behind(&app));
        drive(&app, PILOT).await;
        assert!(core.switches().is_empty(), "it waits");
        // the adapter updated: the hub's look switches them
        *core.health.lock().unwrap() = can.clone();
        on_running(&app, &running);
        let looked = async { while order_of(&app, PILOT).unwrap().conversations.iter().any(owed) { tokio::time::sleep(Duration::from_millis(20)).await; } };
        tokio::time::timeout(Duration::from_secs(5), looked).await.expect("the look switches them");
        assert_eq!(core.asked(), [C1, C2]);
        // a core of before — a page (200), its router's "not found" (404): the first asked tells it; the debt waits for the update
        for (status, body, to) in [(200, "<!doctype html><title>AgentVerse OS</title>", OLD), (404, "not found", "gate")] {
            core.answer(C1, status, body);
            let v = edit(&app, PILOT, json!({ "account": to })).await;
            assert_eq!((v["account_switch"]["waits"].as_str(), v["account_switch"]["switched"].as_u64(), v["account_switch"]["note"].as_str()), (Some("core"), Some(0), Some("The platform's core cannot move open chats yet: they (2) move to the new sign-in after its update — update the platform. A new chat begins on the new sign-in at once.")), "{status}");
            assert_eq!(core.asked(), [C1], "asked once, for the first");
            assert!(!behind(&app));
        }
        core.answers.lock().unwrap().clear();
        drive(&app, PILOT).await;
        assert_eq!((core.asked(), states(&app)), (vec![C1.to_string(), C2.to_string()], st(&[(C1, "now"), (C2, "now")])), "the core updated: both");
        // a stopped workspace that starts with an adapter of before: the promise of the edit is kept until it can
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(edit(&app, PILOT, json!({ "account": OLD })).await["account_switch"]["waits"].as_str(), Some("workspace"));
        *core.health.lock().unwrap() = before;
        core.stopped.store(false, Ordering::Relaxed);
        bots::on_subscribed(&app, WS).await;
        assert!(core.switches().is_empty() && order_of(&app, PILOT).unwrap().waits.as_deref() == Some("adapter"), "nothing asked, the debt kept");
        *core.health.lock().unwrap() = can;
        bots::on_subscribed(&app, WS).await;
        assert_eq!((core.asked(), states(&app)), (vec![C1.to_string(), C2.to_string()], st(&[(C1, "now"), (C2, "now")])), "the agentd updated: both switched");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A conversation the workspace or the core did not answer for — no answer, 502, the core's 500 — stays in the debt, and the
    /// next look asks it, and it alone. A refusal by meaning (another engine, 409) is told and not tried again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_conversation_not_reached_is_tried_again_at_the_next_look() {
        let (app, core, dir) = rig().await;
        core.answer(C2, 502, &json!({ "error": "agentd does not answer: connection refused" }).to_string());
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"]["switched"].as_u64(), v["account_switch"]["failed"].as_u64(), v["account_switch"]["note"].as_str()), (Some(1), Some(1), Some("Moved to the new sign-in: 1 of 2 chats; not moved: 1 (agentd does not answer: connection refused — will be moved at the next check).")));
        // … which one and why, by fields: the conversation next to the chat by its title, not reached — tried again
        assert_eq!(v["account_switch"]["failed_chats"], json!([{ "chat": C2, "title": "Report", "why": "unreached", "error": "agentd does not answer: connection refused" }]));
        assert_eq!(states(&app), st(&[(C1, "now"), (C2, "again")]));
        assert!(!behind(&app), "no file behind its record");
        assert_eq!(core.asked(), [C1, C2]);
        // the next look: the one not reached, and it alone — the core fails now (500): again
        core.answer(C2, 500, &json!({ "error": "workspace orbit-api: an Incus error" }).to_string());
        drive(&app, PILOT).await;
        assert_eq!((core.asked(), states(&app)), (vec![C2.to_string()], st(&[(C1, "now"), (C2, "again")])));
        assert_eq!(for_app(&app, PILOT).unwrap()["failed_chats"], json!([{ "chat": C2, "title": "Report", "why": "core", "error": "workspace orbit-api: an Incus error" }]), "the record at the service says it");
        core.answers.lock().unwrap().clear();
        drive(&app, PILOT).await;
        assert_eq!((core.asked(), states(&app)), (vec![C2.to_string()], st(&[(C1, "now"), (C2, "now")])));
        assert_eq!(for_app(&app, PILOT).unwrap()["note"], json!("Moved to the new sign-in: 2 of 2 chats."), "the record at the service says it");
        assert!(for_app(&app, PILOT).unwrap().get("failed_chats").is_none(), "none failed: nothing said");
        drive(&app, PILOT).await;
        assert!(core.switches().is_empty(), "nothing owed: nothing asked");
        // a refusal: told, not tried again
        core.answer(C1, 409, &json!({ "error": "chat c0000000 is on the engine “codex”, not on “claude”: the sign-in was not replaced — nothing was changed" }).to_string());
        let v = edit(&app, PILOT, json!({ "account": OLD })).await;
        assert_eq!((v["account_switch"]["failed"].as_u64(), v["account_switch"]["note"].as_str()), (Some(1), Some("Moved to the new sign-in: 1 of 2 chats; not moved: 1 (chat c0000000 is on the engine “codex”, not on “claude”: the sign-in was not replaced — nothing was changed).")));
        assert_eq!((v["account_switch"]["failed_chats"][0]["chat"].as_str(), v["account_switch"]["failed_chats"][0]["common"].as_bool(), v["account_switch"]["failed_chats"][0]["why"].as_str()), (Some(C1), Some(true), Some("engine")), "another engine: its word");
        core.switches();
        drive(&app, PILOT).await;
        assert!(core.switches().is_empty() && states(&app) == st(&[(C1, "refused"), (C2, "now")]), "not again");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A conversation not reached, and the owner goes back to the former sign-in before the next look — the debt asks the ones
    /// not on it: the chat that moved a moment ago goes back, the one not reached says `same`. The look after that asks nothing
    /// more.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_return_to_the_former_sign_in_asks_the_ones_that_moved() {
        let (app, core, dir) = rig().await;
        core.answer(C2, 502, &json!({ "error": "agentd does not answer: connection refused" }).to_string());
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"]["switched"].as_u64(), v["account_switch"]["failed"].as_u64()), (Some(1), Some(1)));
        assert_eq!(core.switches().into_iter().map(|(s, b)| (s, b["account"].clone())).collect::<Vec<_>>(), [(C1.to_string(), json!(NEW)), (C2.to_string(), json!(NEW))]);
        core.answers.lock().unwrap().clear();
        core.answer(C2, 200, &json!({ "id": C2, "switched": "same", "workers": [] }).to_string());
        let v = edit(&app, PILOT, json!({ "account": OLD })).await;
        assert_eq!((v["account"].as_str(), v["account_switch"]["switched"].as_u64(), v["account_switch"]["failed"].as_u64()), (Some(OLD), Some(2), Some(0)), "{v}");
        assert_eq!(core.switches().into_iter().map(|(s, b)| (s, b["account"].clone())).collect::<Vec<_>>(), [(C1.to_string(), json!(OLD)), (C2.to_string(), json!(OLD))], "both asked: the chat goes back");
        let ws: HashSet<String> = [WS.to_string()].into_iter().collect();
        bots::refresh_stale(&app, &ws).await;
        drive(&app, PILOT).await;
        assert!(core.switches().is_empty(), "nothing more");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The core's 500 (Incus, the workspace on its way down) is tried again, and the same sign-in saved again drives the debt
    /// at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_same_sign_in_saved_again_drives_what_is_owed() {
        let (app, core, dir) = rig().await;
        core.answer(C1, 500, &json!({ "error": "workspace orbit-api is not running" }).to_string());
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"]["switched"].as_u64(), v["account_switch"]["failed"].as_u64(), v["account_switch"]["note"].as_str()), (Some(1), Some(1), Some("Moved to the new sign-in: 1 of 2 chats; not moved: 1 (workspace orbit-api is not running — will be moved at the next check).")), "{v}");
        core.switches();
        core.answers.lock().unwrap().clear();
        // the owner saves the same sign-in again: the one owed is asked at once
        let v = edit(&app, PILOT, json!({ "account": NEW, "role": "reviewer" })).await;
        assert_eq!((core.asked(), v["account_switch"]["switched"].as_u64(), v["account_switch"]["failed"].as_u64()), (vec![C1.to_string()], Some(2), Some(0)), "{v}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The debt asks what its record says: a conversation the adapter marked (after its turn) leaves it once its record in the
    /// hub's snapshot is on the sign-in with no `account_next` — asked nothing more; one whose mark is gone while its record is not
    /// on the sign-in (an adapter put back) is asked again; while the mark is there, nothing is asked. A conversation closed
    /// since leaves the debt.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_conversation_leaves_the_debt_by_its_record() {
        let (app, core, dir) = rig().await;
        core.answer(C1, 200, &marked_to(C1, NEW));
        core.answer(C2, 200, &marked_to(C2, NEW));
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!(v["account_switch"]["after_turn"].as_u64(), Some(2));
        assert_eq!((core.asked().len(), states(&app)), (2, st(&[(C1, "turn"), (C2, "turn")])));
        // marks there: nothing asked
        let mark = json!({ "account": NEW, "at": 1_790_000_200_000u64, "why": "turn" });
        snapshot(&app, json!([{ "id": C1, "account": OLD, "account_next": mark }, { "id": C2, "account": OLD, "account_next": mark }]));
        drive(&app, PILOT).await;
        assert!(core.switches().is_empty() && states(&app) == st(&[(C1, "turn"), (C2, "turn")]));
        // the chat took it after its turn; the conversation next to it lost its mark (its turn answered `turn`, and nothing took it)
        snapshot(&app, json!([{ "id": C1, "account": NEW }, { "id": C2, "account": OLD }]));
        core.answers.lock().unwrap().clear();
        drive(&app, PILOT).await;
        assert_eq!((core.asked(), states(&app)), (vec![C2.to_string()], st(&[(C1, "now"), (C2, "now")])), "the chat out of the debt by its record, the other asked again");
        // a conversation closed after the order leaves it
        core.answer(C2, 200, &marked_to(C2, OLD));
        edit(&app, PILOT, json!({ "account": OLD })).await;
        assert_eq!(states(&app), st(&[(C1, "now"), (C2, "turn")]));
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["threads"] = json!([]);
        app.store.put_kv("bots", &all).unwrap();
        drive(&app, PILOT).await;
        assert_eq!(states(&app), st(&[(C1, "now")]));
        // a bot gone takes its order with it
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all.as_array_mut().unwrap().retain(|b| b["id"] != PILOT);
        app.store.put_kv("bots", &all).unwrap();
        drive(&app, PILOT).await;
        assert!(order_of(&app, PILOT).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The switches go outside the bot's lock — "Stop everything" pressed while an edit switches its conversations
    /// (1.5 s each at the core) reaches the adapter at once, before the switches end.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stop_all_waits_for_no_switch() {
        let (app, core, dir) = rig().await;
        *core.slow.lock().unwrap() = Duration::from_millis(1500);
        let a2 = app.clone();
        let editing = tokio::spawn(async move { edit(&a2, PILOT, json!({ "account": NEW })).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let began = std::time::Instant::now();
        let r = crate::botpause::stop(State(app.clone()), Path(PILOT.to_string())).await;
        let took = began.elapsed();
        assert!(r.is_ok());
        assert!(took < Duration::from_millis(1000), "“Stop everything” waited {took:?}");
        let calls = core.calls.lock().unwrap().clone();
        let stop = calls.iter().position(|c| c.ends_with("/stop")).unwrap_or_else(|| panic!("{calls:?}"));
        assert!(!calls[..stop].iter().any(|c| c.starts_with("next ") && c.ends_with(" done")), "the stop before the switches end: {calls:?}");
        assert_eq!(editing.await.unwrap()["account_switch"]["switched"].as_u64(), Some(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The answer of an edit waits for its switches `ANSWER_WAIT` at most: what has not come is under way (`pending`, "being moved"),
    /// the drive goes on by itself, and the record of the bot at the service says what came of it (`GET /bots`, the frame `{kind:
    /// "bots"}`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_answers_within_its_wait_and_the_record_says_the_rest() {
        let (app, core, dir) = rig().await;
        // (one switch and a half fit the wait, with room for a machine that is busy with something else)
        *app.bots.switching.answer_wait.lock().unwrap() = Some(Duration::from_millis(2250));
        *core.slow.lock().unwrap() = Duration::from_millis(1500);
        let mut frames = app.hub.frames();
        let began = std::time::Instant::now();
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert!(began.elapsed() < Duration::from_millis(2950), "the answer does not wait for the switches: {:?}", began.elapsed());
        assert_eq!((v["account_switch"]["switched"].as_u64(), v["account_switch"]["pending"].as_u64(), v["account_switch"]["note"].as_str()), (Some(1), Some(1), Some("Moved to the new sign-in: 1 of 2 chats; being moved: 1.")), "{v}");
        let done = async { while order_of(&app, PILOT).unwrap().conversations.iter().any(owed) { tokio::time::sleep(Duration::from_millis(20)).await; } };
        tokio::time::timeout(Duration::from_secs(5), done).await.expect("it goes on by itself");
        let Json(list) = bots::list(State(app.clone())).await.unwrap();
        let rec = list["bots"].as_array().unwrap().iter().find(|b| b["id"] == PILOT).unwrap().clone();
        assert_eq!((rec["account_switch"]["switched"].as_u64(), rec["account_switch"]["pending"].as_u64(), rec["account_switch"]["note"].as_str()), (Some(2), Some(0), Some("Moved to the new sign-in: 2 of 2 chats.")), "{rec}");
        assert!(rec["account_switch"]["at"].as_i64().is_some_and(|a| a > 0));
        let mut heard = 0;
        while let Ok(f) = frames.try_recv() { if f["kind"] == "bots" { heard += 1; } }
        assert!(heard >= 2, "the apps hear of it as it comes: {heard}");
        assert!(list["bots"].as_array().unwrap().iter().find(|b| b["id"] == OWL).unwrap().get("account_switch").is_none(), "none ordered: none said");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The writes of the settings that are no edit of the owner's — the verdict of the core (`write_again`), the look at the
    /// stale files — order no switch: a file behind a record with another sign-in (a service of before saved it) is written, and
    /// nothing is asked of the core.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_of_the_settings_orders_no_switch() {
        let (app, core, dir) = rig().await;
        let mut was = bots::one(&app, PILOT).unwrap();
        was.account = NEW.into();
        bots::stale_mark(&app, &was);
        assert!(behind(&app));
        bots::write_again(&app, &bots::one(&app, PILOT).unwrap()).await.unwrap();
        assert!(!behind(&app) && core.switches().is_empty() && order_of(&app, PILOT).is_none(), "the verdict's write");
        bots::stale_mark(&app, &was);
        let ws: HashSet<String> = [WS.to_string()].into_iter().collect();
        bots::refresh_stale(&app, &ws).await;
        assert!(!behind(&app) && core.switches().is_empty() && order_of(&app, PILOT).is_none(), "the look at the stale files");
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---------- the bot's new engine for its main chat ----------

    /// The bot's engine order: the state of its chat, what it waits for.
    fn engine_state(app: &App) -> (String, Option<String>) { order_of(app, &engine_key(PILOT)).map(|o| (o.conversations[0].state.clone(), o.waits)).unwrap_or_default() }
    fn way(agent: &str, model: &str, account: &str) -> Value { json!({ "agent": agent, "model": model, "effort": "", "account": account, "mode": "full", "worker_model": "", "worker_effort": "" }) }
    /// A record of a chat in the hub's snapshot, with the choice of engine it keeps.
    fn on(id: &str, agent: &str, next: Option<&str>) -> Value { let mut r = json!({ "id": id, "agent": agent, "account": OLD, "status": "idle" }); if let Some(n) = next { r["engine_next"] = json!({ "agent": n, "at": 1_790_000_200_000u64 }); } r }
    /// What the hub's base look does for the bot (`on_running`), waited for.
    async fn look(app: &Arc<App>) { mend(app, &bots::one(app, PILOT).unwrap()); if owes(app, PILOT) { drive(app, PILOT).await; } }

    /// A new engine keeps the bot's chats and is asked for the main one alone — once the settings that name it are written, with the bot's
    /// model, its sign-in in the core's words and the mode of a new chat of the bot; the chat next to it is asked nothing and told nothing.
    /// The answer of the edit says what became of the main chat, and so does the bot's record; of a sign-in, which went with it, nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_engine_is_asked_for_the_main_chat_alone() {
        let (app, core, dir) = rig().await;
        let v = edit(&app, PILOT, json!({ "agent": "codex", "model": "gpt-6.2-sol", "account": "" })).await;
        assert_eq!((v["agent"].as_str(), v["chat_session"].as_str(), v["threads"][0]["session"].as_str()), (Some("codex"), Some(C1), Some(C2)), "both chats stay the bot's");
        assert_eq!(core.engines(), [(C1.to_string(), json!({ "agent": "codex", "model": "gpt-6.2-sol", "pool": true, "permission_mode": "default" }))]);
        assert!(core.switches().is_empty() && core.told().is_empty(), "nothing by the usual doors, and nothing of the chat next to it");
        let calls = core.calls.lock().unwrap().clone();
        let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("{c}: {calls:?}"));
        assert!(at("PUT fs /home/coder/.cloudos/bots/a1b2c3d4e5f6.json") < at(&format!("POST engine {C1}")), "the settings first: {calls:?}");
        let said = v["engine_switch"].clone();
        assert!(said["at"].as_i64().unwrap() > 0 && v.get("account_switch").is_none(), "{v}");
        assert_eq!((said["chat"].as_str(), said["state"].as_str(), said["note"].as_str()), (Some(C1), Some("message"), Some("The main chat goes to Codex with its next message.")));
        assert_eq!((said["from"].clone(), said["to"].clone()), (way("claude", "", OLD), way("codex", "gpt-6.2-sol", "")));
        let Json(list) = bots::list(State(app.clone())).await.unwrap();
        assert_eq!(list["bots"][0]["engine_switch"], said);
        assert!(list["bots"][0].get("account_switch").is_none());
        // the gate, a named account; and an answer that it is there at once (nobody had spoken in it)
        core.chooses(200, json!({ "switched": "now" }));
        let v = edit(&app, PILOT, json!({ "agent": "claude", "account": NEW, "effort": "high" })).await;
        assert_eq!(core.engines(), [(C1.to_string(), json!({ "agent": "claude", "effort": "high", "account": NEW, "permission_mode": "default" }))]);
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["note"].as_str()), (Some("now"), Some("The main chat is on Claude Code already.")));
        edit(&app, PILOT, json!({ "agent": "pi", "account": "gate" })).await;
        assert_eq!(core.engines()[0].1, json!({ "agent": "pi", "account": "", "permission_mode": "default" }));
        // an edit of something else asks nothing, and says nothing of it
        let v = edit(&app, PILOT, json!({ "role": "reviewer" })).await;
        assert!(v.get("engine_switch").is_none() && core.engines().is_empty(), "{v}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two edits in a row, no message between them — Claude Code, Codex, Claude Code again: the second takes the choice back, and the chats are
    /// as they were. The fields to send are what the first answer calls `from`. What is new of the model and the sign-in since the chats were on
    /// that engine goes to all of them by the usual doors.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_return_before_a_message_leaves_the_chats_as_they_were() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "model": "claude-fable-5-2", "worker_model": "claude-haiku-5-5", "worker_engines": ["claude"], "mode": "dispatcher" })).await;
        let was = bots::one(&app, PILOT).unwrap();
        core.told();
        let from = edit(&app, PILOT, json!({ "agent": "codex", "mode": "full", "account": "" })).await["engine_switch"]["from"].clone();
        assert_eq!((bots::one(&app, PILOT).unwrap().worker_model.as_str(), core.engines().len()), ("", 1));
        core.told();
        core.chooses(200, json!({ "switched": "same" }));
        let v = edit(&app, PILOT, from).await;
        assert_eq!(core.engines(), [(C1.to_string(), json!({ "agent": "claude", "model": "claude-fable-5-2", "account": OLD, "permission_mode": "default" }))]);
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["from"]["agent"].as_str()), (Some("now"), Some("claude")));
        assert_eq!(core.told().into_iter().map(|(s, what, _)| (s, what)).collect::<Vec<_>>(), [C1, C2].map(|c| (c.to_string(), "mode".to_string())), "the mode came back, no model was new");
        let now = bots::one(&app, PILOT).unwrap();
        assert_eq!(Bot { updated_at: 0, ..now }, Bot { updated_at: 0, ..was }, "the record as it was");
        // … to another model of the engine they never left: told to both, the one next to the main chat with the edit itself
        edit(&app, PILOT, json!({ "agent": "codex", "mode": "full", "account": "" })).await;
        assert!(core.switches().is_empty(), "no sign-in was new so far");
        core.told(); core.engines();
        core.chooses(200, json!({ "switched": "same" }));
        edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "account": NEW })).await;
        assert_eq!(core.told(), [C2, C1].map(|c| (c.to_string(), "model".to_string(), json!({ "model": "claude-opus-5-5", "agent": "claude" }))));
        assert_eq!(core.switches(), [C1, C2].map(|c| (c.to_string(), json!({ "account": NEW, "agent": "claude" }))), "… and so does a new sign-in: the choice carries none to an engine the chat is on — nor to the chat next to it, which never left");
        // it went before the choice was made anew (another sign-in, its message sent at that moment): all that goes with the engine is told
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        core.told(); core.engines();
        core.chooses(200, json!({ "switched": "same" }));
        edit(&app, PILOT, json!({ "account": "gate" })).await;
        assert_eq!(core.switches().first(), Some(&(C1.to_string(), json!({ "account": "", "agent": "codex" }))));
        assert_eq!(core.told(), [(C1.to_string(), "model".to_string(), json!({ "model": null, "agent": "codex" })), (C1.to_string(), "effort".to_string(), json!({ "effort": null, "agent": "codex" }))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A way back to the engine the chat has just left, before the new one took a turn (Codex that did not start), costs no retelling and gives
    /// the chat what it had there: once its record is there, what the bot names otherwise — a sign-in, a model — is told by the usual doors,
    /// once; what the bot leaves to the engine or to the pool stays as the chat has it. An ordinary move took all of it with the choice: what
    /// the chat's record says otherwise is the owner's doing in the chat, and nothing is told.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_way_back_gets_what_the_bot_names_otherwise() {
        let (app, core, dir) = rig().await;
        let with = |agent: &str, model: &str| { let mut r = on(C1, agent, None); r["model"] = json!(model); r["effort"] = json!("max"); json!([r]) };
        let back = |patch: Value| { let (app, core) = (app.clone(), core.clone()); async move {
            edit(&app, PILOT, json!({ "agent": "codex", "model": "gpt-6.2-sol", "account": "" })).await;
            snapshot(&app, json!([on(C1, "codex", None)]));
            look(&app).await;
            core.chooses(200, json!({ "switched": "message", "back": true }));
            assert_eq!(edit(&app, PILOT, patch).await["engine_switch"]["state"], "message");
            core.told(); core.switches(); core.engines();
        } };
        back(json!({ "agent": "claude", "model": "claude-opus-5-5", "account": NEW })).await;
        snapshot(&app, with("claude", "claude-fable-5-2"));
        look(&app).await;
        assert_eq!(core.switches(), [(C1.to_string(), json!({ "account": NEW, "agent": "claude" }))]);
        assert_eq!(core.told(), [(C1.to_string(), "model".to_string(), json!({ "model": "claude-opus-5-5", "agent": "claude" }))], "the effort the bot names none of stays");
        look(&app).await;
        assert!(core.switches().is_empty() && core.told().is_empty() && core.engines().is_empty() && engine_state(&app).0 == "now", "told once");
        // nothing named but the engine
        back(json!({ "agent": "claude", "account": "" })).await;
        snapshot(&app, with("claude", "claude-fable-5-2"));
        look(&app).await;
        assert!(core.switches().is_empty() && core.told().is_empty() && engine_state(&app).0 == "now", "it is as it was there");
        // an ordinary move, and another model chosen in the chat since
        edit(&app, PILOT, json!({ "agent": "codex", "model": "gpt-6.2-sol", "account": "gate" })).await;
        core.told();
        snapshot(&app, with("codex", "gpt-6.2-luna"));
        look(&app).await;
        assert!(core.switches().is_empty() && core.told().is_empty() && engine_state(&app).0 == "now");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The choice waits in the adapter until the chat's record says it has gone: while it waits nothing is asked; gone — out of the debt; the
    /// choice lost (an adapter put back) or dropped at the move — asked again, and a refusal said and not asked any more, until the owner
    /// edits what goes with the engine.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_main_chat_leaves_the_debt_by_its_record() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        core.engines();
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        look(&app).await;
        assert!(core.engines().is_empty() && engine_state(&app).0 == "message", "it waits for a message");
        snapshot(&app, json!([on(C1, "codex", None), on(C2, "claude", None)]));
        look(&app).await;
        assert!(core.engines().is_empty() && engine_state(&app).0 == "now", "its record is on the engine");
        // on its way to another: the choice is gone from the record, and the chat is where it was
        edit(&app, PILOT, json!({ "agent": "pi" })).await;
        core.engines();
        core.chooses(409, json!({ "error": "agentd: 409 — pi cannot ask for permission — the chat stays on Codex — nothing was changed" }));
        look(&app).await;
        assert_eq!((core.engines().len(), engine_state(&app).0.as_str()), (1, "refused"));
        let said = engine_for_app(&app, &bots::one(&app, PILOT).unwrap()).unwrap();
        assert_eq!((said["state"].as_str(), said["why"].as_str(), said["note"].as_str()), (Some("refused"), Some("pi cannot ask for permission — the chat stays on Codex"), Some("The main chat stayed on Codex: pi cannot ask for permission — the chat stays on Codex.")));
        look(&app).await;
        assert!(core.engines().is_empty(), "a refusal is not asked again");
        edit(&app, PILOT, json!({ "model": "agentverse-gate/kimi-k3" })).await;
        assert_eq!(core.engines(), [(C1.to_string(), json!({ "agent": "pi", "model": "agentverse-gate/kimi-k3", "pool": true, "permission_mode": "default" }))], "… until the owner changes what goes with it");
        assert!(core.told().is_empty(), "a model of pi is not told to a chat on Codex, nor to one on Claude Code");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Nothing is asked while it cannot be done, and the answer says what is waited for: a workspace stopped since the edit began, an adapter or
    /// a core of before — asked once they can; a settings file that did not go — asked once it is there, for an adapter that still reads a
    /// dispatcher in it would refuse the engine for good; no answer, a 5xx — at the next look.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_engine_waits_for_what_it_needs() {
        let (app, core, dir) = rig().await;
        let can = core.health.lock().unwrap().clone();
        core.health.lock().unwrap().as_object_mut().unwrap().remove("engine_switch");
        let v = edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["waits"].as_str()), (Some("waits"), Some("adapter")));
        assert!(v["engine_switch"]["note"].as_str().unwrap().starts_with("The workspace's agent cannot change the engine of a chat yet: the main chat goes to Codex after its update"));
        look(&app).await;
        assert!(core.engines().is_empty());
        *core.health.lock().unwrap() = can;
        look(&app).await;
        assert_eq!((core.engines().len(), engine_state(&app)), (1, ("message".to_string(), None)));
        // a core of before: its page, its router's "not found" (the same engine saved again is asked again while the chat is on its way)
        for (code, page) in [(200, "<!doctype html>"), (404, "not found")] {
            core.chooses(code, json!(page));
            assert_eq!(edit(&app, PILOT, json!({ "agent": "codex" })).await["engine_switch"]["waits"].as_str(), Some("core"), "{page}");
            assert_eq!((core.engines().len(), engine_state(&app).0.as_str()), (1, "ask"), "{page}");
        }
        // no answer: at the next look
        core.chooses(502, json!({ "error": "agentd does not answer: connection refused" }));
        let v = edit(&app, PILOT, json!({ "model": "gpt-6.2-sol" })).await;
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["note"].as_str()), (Some("again"), Some("The main chat is not on Codex yet: agentd does not answer: connection refused — will be moved at the next check.")));
        // … the workspace stopped by then: that is what is waited for, not the settings that are behind with it
        core.stopped.store(true, Ordering::Relaxed); core.engines();
        let v = edit(&app, PILOT, json!({ "effort": "low" })).await;
        assert!(behind(&app) && core.engines().is_empty());
        assert_eq!((v["engine_switch"]["waits"].as_str(), v["engine_switch"]["note"].as_str()), (Some("workspace"), Some("The workspace is stopped: once it runs, the main chat goes to Codex with its next message.")));
        core.stopped.store(false, Ordering::Relaxed);
        bots::refresh_stale(&app, &[WS.to_string()].into_iter().collect()).await;
        look(&app).await;
        assert_eq!(engine_state(&app).0, "message");
        // the settings file does not go: the edit says so, and the chat is not asked before it is there
        core.engines();
        core.full_disk.store(true, Ordering::Relaxed);
        assert_eq!(ApiError::from(update(State(app.clone()), Path(PILOT.to_string()), Json(json!({ "agent": "claude", "mode": "dispatcher" }))).await.unwrap_err()).0, StatusCode::BAD_GATEWAY);
        look(&app).await;
        assert!(core.engines().is_empty() && behind(&app));
        assert_eq!(engine_state(&app), ("ask".to_string(), Some("settings".to_string())));
        core.full_disk.store(false, Ordering::Relaxed);
        bots::refresh_stale(&app, &[WS.to_string()].into_iter().collect()).await;
        look(&app).await;
        assert_eq!((core.engines().len(), engine_state(&app).0.as_str()), (1, "message"));
        // the workspace stopped before its turn came: once it runs, before the adapter hears its settings are fresh
        core.stopped.store(true, Ordering::Relaxed);
        let v = edit(&app, PILOT, json!({ "model": "claude-opus-5-5" })).await;
        assert_eq!((v["engine_switch"]["waits"].as_str(), core.engines().len()), (Some("workspace"), 0));
        core.stopped.store(false, Ordering::Relaxed);
        core.calls.lock().unwrap().clear();
        assert!(bots::on_subscribed(&app, WS).await);
        let calls = core.calls.lock().unwrap().clone();
        let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("{c}: {calls:?}"));
        assert!(at("PUT fs /home/coder/.cloudos/bots/a1b2c3d4e5f6.json") < at(&format!("POST engine {C1}")) && at(&format!("POST engine {C1}")) < at("bots/fresh"), "{calls:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What an edit that takes the new engine back does not name comes back with it: the app sends of the record of before the fields that
    /// differ, and the effort both engines have, the workers' model no form shows, are not among them. So it is while the adapter still offers
    /// the return; once the change is over the former engine is a new one, and what the edit does not name goes. The workers of a bot of
    /// before the engines of workers are on Claude Code whatever it runs on: what they run with stays through all of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_undo_brings_back_what_it_does_not_name() {
        let (app, core, dir) = rig().await;
        let rec = || { let b = bots::one(&app, PILOT).unwrap(); (b.agent, b.model, b.effort, b.worker_model, b.worker_effort) };
        let is = |a: &str, m: &str, e: &str, wm: &str, we: &str| (a.to_string(), m.to_string(), e.to_string(), wm.to_string(), we.to_string());
        let differing = |s: &Value| Value::Object(s["from"].as_object().unwrap().iter().filter(|(k, v)| s["to"].get(k.as_str()) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect());
        let to_codex = json!({ "agent": "codex", "model": "gpt-6.2-sol", "effort": "high", "account": "" });
        edit(&app, PILOT, json!({ "model": "claude-fable-5-2", "effort": "high", "worker_model": "claude-haiku-5-5", "worker_effort": "low" })).await;
        // (its record names no engines of workers)
        let v = edit(&app, PILOT, to_codex.clone()).await;
        assert_eq!(rec(), is("codex", "gpt-6.2-sol", "high", "claude-haiku-5-5", "low"));
        core.told();
        core.chooses(200, json!({ "switched": "same" }));
        let undo = differing(&v["engine_switch"]);
        assert_eq!(undo, json!({ "agent": "claude", "model": "claude-fable-5-2", "account": OLD }));
        edit(&app, PILOT, undo).await;
        assert_eq!(rec(), is("claude", "claude-fable-5-2", "high", "claude-haiku-5-5", "low"));
        assert!(core.told().is_empty(), "nothing of the chat is changed");
        // … one that names them: they are the former engine's, and come back with it
        edit(&app, PILOT, json!({ "worker_engines": ["claude"] })).await;
        let v = edit(&app, PILOT, to_codex.clone()).await;
        assert_eq!(rec(), is("codex", "gpt-6.2-sol", "high", "", ""));
        core.chooses(200, json!({ "switched": "same" }));
        edit(&app, PILOT, differing(&v["engine_switch"])).await;
        assert_eq!(rec(), is("claude", "claude-fable-5-2", "high", "claude-haiku-5-5", "low"));
        // the chat is on Codex, and nothing has been answered there (`engine_left`); then something has
        for (left, back) in [(true, is("claude", "claude-fable-5-2", "high", "claude-haiku-5-5", "low")), (false, is("claude", "", "", "", ""))] {
            edit(&app, PILOT, to_codex.clone()).await;
            let mut r = on(C1, "codex", None); if left { r["engine_left"] = json!({ "agent": "claude", "model": null, "account": OLD }); }
            snapshot(&app, json!([r]));
            look(&app).await;
            assert_eq!(engine_state(&app).0, "now");
            edit(&app, PILOT, json!({ "agent": "claude", "account": OLD })).await;
            assert_eq!(rec(), back, "{left}");
            snapshot(&app, json!([on(C1, "claude", None)]));
            look(&app).await;
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The new engine is taken back while the workspace is stopped: its catalog cannot be read, and the engine the main chat has not left needs
    /// none — the settings wait as those of any edit. Once it runs, the choice goes before they are written, and the adapter is asked for the
    /// chat's own engine. Another engine is refused as before, and so is that one when the chat has gone from it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_engine_is_taken_back_in_a_stopped_workspace() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "model": "claude-fable-5-2", "mode": "dispatcher" })).await;
        let was = bots::one(&app, PILOT).unwrap();
        let from = edit(&app, PILOT, json!({ "agent": "codex", "mode": "full", "account": "" })).await["engine_switch"]["from"].clone();
        core.engines();
        core.stopped.store(true, Ordering::Relaxed);
        let no = |patch: Value| { let app = app.clone(); async move { ApiError::from(update(State(app), Path(PILOT.to_string()), Json(patch)).await.unwrap_err()).1 } };
        assert!(no(json!({ "agent": "pi" })).await.now().starts_with("the bot's engine is chosen from the workspace's engine catalog, and that was not read"));
        let v = edit(&app, PILOT, from).await;
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["waits"].as_str(), v["engine_switch"]["note"].as_str()), (Some("waits"), Some("workspace"), Some("The workspace is stopped: the main chat stays on Claude Code.")));
        assert_eq!(Bot { updated_at: 0, ..bots::one(&app, PILOT).unwrap() }, Bot { updated_at: 0, ..was });
        core.stopped.store(false, Ordering::Relaxed);
        core.chooses(200, json!({ "switched": "same" }));
        core.calls.lock().unwrap().clear();
        assert!(bots::on_subscribed(&app, WS).await);
        // (the adapter holds the chat until the settings are there: the choice it still keeps goes before them, or a message left in the queue
        // would take the chat to Codex, which the owner has read it will not go to)
        let calls = core.calls.lock().unwrap().clone();
        let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("{c}: {calls:?}"));
        assert!(at(&format!("DELETE engine {C1}")) < at("PUT fs /home/coder/.cloudos/bots/a1b2c3d4e5f6.json") && calls.iter().filter(|c| c.starts_with("DELETE engine")).count() == 1, "{calls:?}");
        assert_eq!((core.engines().into_iter().map(|(c, b)| (c, b["agent"].clone())).collect::<Vec<_>>(), engine_state(&app).0.as_str()), (vec![(C1.to_string(), json!("claude"))], "now"));
        // a choice that stands is not taken back for the settings: another sign-in for it, named while the workspace is stopped, is asked after them
        edit(&app, PILOT, json!({ "agent": "codex", "mode": "full", "account": "" })).await;
        core.stopped.store(true, Ordering::Relaxed);
        assert_eq!(edit(&app, PILOT, json!({ "account": "gate" })).await["engine_switch"]["note"].as_str(), Some("The workspace is stopped: once it runs, the main chat goes to Codex with its next message."));
        core.stopped.store(false, Ordering::Relaxed);
        core.engines(); core.dropped();
        assert!(bots::on_subscribed(&app, WS).await && core.dropped().is_empty());
        assert_eq!(core.engines().into_iter().map(|(_, b)| (b["agent"].clone(), b["account"].clone())).collect::<Vec<_>>(), [(json!("codex"), json!(""))]);
        // the chat goes to Codex, and the change is over: Claude Code is another engine
        edit(&app, PILOT, json!({ "agent": "codex", "mode": "full", "account": "" })).await;
        snapshot(&app, json!([on(C1, "codex", None)]));
        look(&app).await;
        core.stopped.store(true, Ordering::Relaxed);
        assert!(no(json!({ "agent": "claude" })).await.now().contains("not read"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Back to the engine the main chat never left, in a workspace whose adapter — or under a core that — cannot change one: there is nothing to
    /// wait an update for. The chat is said to be there, and what is new of its model and its sign-in goes by the usual doors at once — also
    /// with no record of it at the hub.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_way_back_waits_for_no_update() {
        for (what, seen) in [("adapter", true), ("adapter", false), ("core", true), ("core", false)] {
            let (app, core, dir) = rig().await;
            if what == "adapter" { core.health.lock().unwrap().as_object_mut().unwrap().remove("engine_switch"); } else { for _ in 0..2 { core.chooses(200, json!("<!doctype html>")); } }
            if seen { snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)])); }
            assert_eq!(edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await["engine_switch"]["waits"].as_str(), Some(what));
            assert!(core.told().is_empty() && core.switches().is_empty());
            let v = edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "account": NEW })).await;
            assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"].get("waits"), v["engine_switch"]["note"].as_str()), (Some("now"), None, Some("The main chat is on Claude Code already.")), "{what} {seen}");
            assert_eq!(core.told(), [C2, C1].map(|c| (c.to_string(), "model".to_string(), json!({ "model": "claude-opus-5-5", "agent": "claude" }))), "{what} {seen}");
            assert_eq!((core.asked(), v["account_switch"]["switched"].as_u64()), (vec![C1.to_string(), C2.to_string()], Some(2)), "{what} {seen}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A refusal changes nothing in the adapter: the choice it took from the order before — another sign-in, another engine — would take the chat
    /// along with its next message while the owner reads that it stayed. It is taken back; while that is not answered nothing is said to be
    /// refused, and both are asked again. A chat that went all the same, by a choice of before, is ordered anew at the look.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_choice_leaves_none_of_before() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "codex-1a2b3c4d" })).await;
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        assert!(core.dropped().is_empty());
        let gone = || core.chooses(404, json!({ "error": "account codex-5e6f7a8b not found" }));
        gone(); core.keeps.store(true, Ordering::Relaxed);
        let v = edit(&app, PILOT, json!({ "account": "codex-5e6f7a8b" })).await;
        assert_eq!((v["engine_switch"]["state"].as_str(), core.dropped()), (Some("again"), vec![C1.to_string()]), "the first choice may still be there");
        gone(); core.keeps.store(false, Ordering::Relaxed); core.engines();
        look(&app).await;
        assert_eq!((core.engines().len(), core.dropped(), engine_state(&app).0.as_str()), (1, vec![C1.to_string()], "refused"));
        snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
        assert_eq!(engine_for_app(&app, &bots::one(&app, PILOT).unwrap()).unwrap()["note"].as_str(), Some("The main chat stayed on Claude Code: account codex-5e6f7a8b not found."));
        look(&app).await;
        assert!(core.engines().is_empty() && core.dropped().is_empty(), "it stayed: nothing is asked");
        // it is on the engine after all, on the sign-in of the first choice: said so, and the bot's own is asked for it
        let mut went = on(C1, "codex", None); went["account"] = json!("codex-1a2b3c4d");
        snapshot(&app, json!([went, on(C2, "claude", None)]));
        core.switches();
        core.chooses(200, json!({ "switched": "same" }));
        look(&app).await;
        assert_eq!((engine_state(&app).0.as_str(), core.engines().len(), core.switches()), ("now", 1, vec![(C1.to_string(), json!({ "account": "codex-5e6f7a8b", "agent": "codex" }))]));
        // … and on a third one: ordered anew
        core.chooses(409, json!({ "error": "agentd: 409 — pi is missing from this workspace — nothing was changed" }));
        edit(&app, PILOT, json!({ "agent": "pi", "account": "" })).await;
        assert_eq!(engine_state(&app).0, "refused");
        snapshot(&app, json!([on(C1, "claude", None)]));
        core.engines();
        look(&app).await;
        assert_eq!((core.engines()[0].1["agent"].as_str(), engine_state(&app).0.as_str()), (Some("pi"), "message"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The main chat that comes back to its engine without having left it is owed the bot's new sign-in as any open chat is: one that did not
    /// come — the core silent, the account gone — is said in the answer and in the bot's record, and is asked again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_sign_in_of_a_way_back_is_tried_again_and_said() {
        let (app, core, dir) = rig().await;
        // (no chat next to it: the order of the sign-in is made on the way)
        let mut all = app.store.get_kv("bots").unwrap().unwrap(); all[0]["threads"] = json!([]); app.store.put_kv("bots", &all).unwrap();
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        core.chooses(200, json!({ "switched": "same" }));
        core.answer(C1, 502, &json!({ "error": "agentd does not answer: operation timed out" }).to_string());
        let v = edit(&app, PILOT, json!({ "agent": "claude", "account": NEW })).await;
        assert_eq!((v["engine_switch"]["state"].as_str(), v["account_switch"]["note"].as_str()), (Some("now"), Some("Moved to the new sign-in: 0 of 1 chats; not moved: 1 (agentd does not answer: operation timed out — will be moved at the next check).")), "{v}");
        assert_eq!((v["account_switch"]["from"].as_str(), v["account_switch"]["failed_chats"][0]["common"].as_bool()), (Some(OLD), Some(true)));
        core.answer(C1, 404, &json!({ "error": format!("account {NEW} not found") }).to_string());
        core.switches();
        look(&app).await;
        assert_eq!((core.switches(), for_app(&app, PILOT).unwrap()["note"].as_str()), (vec![(C1.to_string(), json!({ "account": NEW, "agent": "claude" }))], Some("Moved to the new sign-in: 0 of 1 chats; not moved: 1 (account claude-5e6f7a8b not found).")));
        look(&app).await;
        assert!(core.switches().is_empty(), "a refusal is not asked again");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot that goes to another engine and comes back on another sign-in brings it to every chat on its engine: to the main one, and to the
    /// ones next to it, which never left. What they were still owed when the bot went — a switch not answered — they are owed when it is
    /// back. What each is on is known through the trip: nobody is asked who has it already, and nothing is said of a chat on another engine.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_round_trip_brings_every_chat_its_sign_in() {
        for seen in [true, false] {
            let (app, core, dir) = rig().await;
            let hub = |c1: Value| if seen { snapshot(&app, json!([c1, on(C2, "claude", None)])) };
            // there and back, the main chat gone in between; then on another account
            edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
            assert!(core.switches().is_empty() && for_app(&app, PILOT).is_none(), "the chat next to it keeps its engine and its sign-in");
            hub(on(C1, "claude", Some("codex")));
            core.chooses(200, json!({ "switched": "same" }));
            let v = edit(&app, PILOT, json!({ "agent": "claude", "account": NEW })).await;
            assert_eq!(core.switches(), [C1, C2].map(|c| (c.to_string(), json!({ "account": NEW, "agent": "claude" }))), "{seen}");
            assert_eq!((v["account_switch"]["conversations"].as_u64(), v["account_switch"]["switched"].as_u64()), (Some(2), Some(2)));
            // a switch neither chat was reached for, and Codex tried in between: the record of before comes back whole, and both are asked
            hub(on(C1, "claude", None));
            for c in [C1, C2] { core.answer(c, 502, &json!({ "error": "agentd does not answer: connection refused" }).to_string()); }
            edit(&app, PILOT, json!({ "account": OLD })).await;
            core.answers.lock().unwrap().clear(); core.switches();
            let from = edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await["engine_switch"]["from"].clone();
            assert!(core.switches().is_empty() && from["account"] == OLD);
            core.chooses(200, json!({ "switched": "same" }));
            edit(&app, PILOT, from.clone()).await;
            assert_eq!(core.switches(), [C1, C2].map(|c| (c.to_string(), json!({ "account": OLD, "agent": "claude" }))), "{seen}");
            // … and once more, nothing owed: nobody is asked
            let back = edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await["engine_switch"]["from"].clone();
            core.chooses(200, json!({ "switched": "same" }));
            let v = edit(&app, PILOT, back).await;
            assert!(core.switches().is_empty() && v.get("account_switch").is_none(), "{seen} {v}");
            let _ = std::fs::remove_dir_all(dir);
        }
        // … nor through an edit on Codex the workspace has not heard of, stopped, its chats of no record at the hub
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        core.stopped.store(true, Ordering::Relaxed);
        edit(&app, PILOT, json!({ "account": "gate" })).await;
        assert_eq!(states(&app), st(&[(C2, "apart")]));
        edit(&app, PILOT, json!({ "agent": "claude", "account": NEW })).await;
        core.stopped.store(false, Ordering::Relaxed);
        core.chooses(200, json!({ "switched": "same" }));
        assert!(bots::on_subscribed(&app, WS).await);
        assert_eq!(core.switches(), [C1, C2].map(|c| (c.to_string(), json!({ "account": NEW, "agent": "claude" }))));
        let _ = std::fs::remove_dir_all(dir);
        // the chat next to it taken to Codex too, by the owner's own choice: it is on the bot's engine, and gets the sign-ins of the bot there —
        // one that is called as the one it had on Claude Code among them
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "account": "gate" })).await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        snapshot(&app, json!([on(C1, "codex", None), on(C2, "codex", None)]));
        look(&app).await;
        core.switches();
        let v = edit(&app, PILOT, json!({ "account": "gate" })).await;
        assert_eq!((core.asked(), v["account_switch"]["switched"].as_u64()), (vec![C1.to_string(), C2.to_string()], Some(2)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The settings file does not go — a full disk — while a new engine is taken back: the choice is taken from the adapter all the same, once, and
    /// the owner reads that the chat stays. What goes with the engine waits for the file, and an edit made meanwhile comes with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_choice_taken_back_waits_for_no_settings() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        core.engines(); core.dropped();
        core.full_disk.store(true, Ordering::Relaxed);
        let no = |patch: Value| { let app = app.clone(); async move { assert_eq!(ApiError::from(update(State(app), Path(PILOT.to_string()), Json(patch)).await.unwrap_err()).0, StatusCode::BAD_GATEWAY) } };
        no(json!({ "agent": "claude", "account": OLD })).await;
        // (the core not reached: again at the next look)
        core.keeps.store(true, Ordering::Relaxed);
        look(&app).await;
        assert_eq!((core.dropped(), engine_state(&app)), (vec![C1.to_string()], ("ask".to_string(), None)));
        core.keeps.store(false, Ordering::Relaxed);
        for _ in 0..2 { look(&app).await; }
        assert_eq!((core.dropped(), core.engines().len(), engine_state(&app)), (vec![C1.to_string()], 0, ("ask".to_string(), Some("settings".to_string()))));
        assert_eq!(engine_for_app(&app, &bots::one(&app, PILOT).unwrap()).unwrap()["note"].as_str(), Some("The bot's settings are not in the workspace yet: the main chat stays on Claude Code."));
        no(json!({ "effort": "low" })).await;
        core.told();
        core.full_disk.store(false, Ordering::Relaxed);
        core.chooses(200, json!({ "switched": "same" }));
        bots::refresh_stale(&app, &[WS.to_string()].into_iter().collect()).await;
        look(&app).await;
        assert_eq!((core.engines()[0].1["agent"].as_str(), engine_state(&app).0.as_str(), core.dropped().len()), (Some("claude"), "now", 0));
        let mut told = core.told(); told.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(told, [C1, C2].map(|c| (c.to_string(), "effort".to_string(), json!({ "effort": "low", "agent": "claude" }))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The chat next to the main one of a bot that comes back to its engine gets the model and the effort with the sign-in, as it would of the same
    /// edit with no other engine in between: a chat of the gate on a model of the gate, moved to a subscription alone, would have its turns
    /// refused. It is told what differs from what it was told last, once; nothing when nothing does; and in a stopped workspace once that runs —
    /// also what the bot names since it is back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_the_bot_comes_back_to_gets_the_model_with_the_sign_in() {
        let c2 = |core: &Core| (core.switches().into_iter().filter(|(c, _)| c == C2).map(|(_, b)| b["account"].clone()).collect::<Vec<_>>(), core.told().into_iter().filter(|(c, _, _)| c == C2).map(|(_, what, b)| (b[&what].clone(), b["agent"].clone())).collect::<Vec<_>>());
        let is = |m: &str, e: &str| [m, e].map(|x| (json!(x), json!("claude"))).to_vec();
        let (gate, codex) = (json!({ "agent": "claude", "model": "kimi-k3", "effort": "high", "account": "gate" }), json!({ "agent": "codex", "model": "gpt-6.2-sol", "effort": "low", "account": "codex-1a2b3c4d" }));
        let paid = json!({ "agent": "claude", "model": "claude-opus-5-5", "effort": "low", "account": NEW });
        for (seen, moved) in [(true, true), (true, false), (false, false)] {
            let (app, core, dir) = rig().await;
            let hub = |c1: &str| if seen { snapshot(&app, json!([on(C1, c1, None), on(C2, "claude", None)])) };
            hub("claude");
            edit(&app, PILOT, gate.clone()).await;
            assert_eq!(c2(&core), (vec![json!("")], is("kimi-k3", "high")));
            edit(&app, PILOT, codex.clone()).await;
            if moved { hub("codex"); look(&app).await; }
            assert_eq!(c2(&core), (vec![], vec![]), "it stays as it is");
            edit(&app, PILOT, paid.clone()).await;
            assert_eq!(c2(&core), (vec![json!(NEW)], is("claude-opus-5-5", "low")), "{seen} {moved}");
            // the same saved again, the looks; and a round trip that changes nothing
            hub("claude");
            edit(&app, PILOT, paid.clone()).await;
            look(&app).await;
            let back = edit(&app, PILOT, codex.clone()).await["engine_switch"]["from"].clone();
            edit(&app, PILOT, back).await;
            assert_eq!(c2(&core), (vec![], vec![]), "{seen} {moved}");
            // the sign-in it has, another model
            edit(&app, PILOT, codex.clone()).await;
            edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "effort": "max", "account": NEW })).await;
            assert_eq!(c2(&core), (vec![], vec![(json!("max"), json!("claude"))]));
            let _ = std::fs::remove_dir_all(dir);
        }
        // all of it while the workspace is stopped, and another model named after the way back
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, gate.clone()).await;
        snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
        edit(&app, PILOT, codex.clone()).await;
        c2(&core);
        core.stopped.store(true, Ordering::Relaxed);
        edit(&app, PILOT, paid.clone()).await;
        edit(&app, PILOT, json!({ "model": "claude-haiku-5-5" })).await;
        assert_eq!(c2(&core), (vec![], vec![]));
        core.stopped.store(false, Ordering::Relaxed);
        core.chooses(200, json!({ "switched": "same" }));
        assert!(bots::on_subscribed(&app, WS).await);
        assert_eq!(c2(&core), (vec![json!(NEW)], is("claude-haiku-5-5", "low")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat the owner has taken to another engine himself ("this chat only") is left alone when its bot goes there too — nothing asked, nothing
    /// told, nothing said —, and when the bot leaves that engine and comes back. A new sign-in of the bot on that engine is for it as for any, and
    /// the model goes with it; from then on it is a chat of the bot's. So is one that is on the bot's sign-in there — the one the bot names, or, of
    /// the pool, the one its main chat has —: a bot that comes back on another takes it along.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_the_owner_has_taken_there_himself_is_left_alone() {
        const X: &str = "codex-1a2b3c4d";
        const Y: &str = "codex-5e6f7a8b";
        let rec = |id: &str, agent: &str, account: &str, model: &str| { let mut r = on(id, agent, None); r["account"] = json!(account); r["model"] = json!(model); r };
        let c2 = |core: &Core| (core.switches().into_iter().filter(|(c, _)| c == C2).map(|(_, b)| b).collect::<Vec<_>>(), core.told().into_iter().filter(|(c, _, _)| c == C2).map(|(_, what, b)| b[&what].clone()).collect::<Vec<_>>());
        let codex = |account: &str| json!({ "agent": "codex", "model": "gpt-6.2-sol", "account": account });
        // on the gate, with a model of the gate
        for account in ["", X, "gate"] {
            let (app, core, dir) = rig().await;
            snapshot(&app, json!([rec(C1, "claude", OLD, ""), rec(C2, "codex", "", "kimi-k3")]));
            let v = edit(&app, PILOT, codex(account)).await;
            snapshot(&app, json!([rec(C1, "codex", X, "gpt-6.2-sol"), rec(C2, "codex", "", "kimi-k3")]));
            look(&app).await;
            assert_eq!((c2(&core), v.get("account_switch"), for_app(&app, PILOT)), ((vec![], vec![]), None, None), "the bot comes on {account:?}");
            // the bot goes, and comes back as it was; also with nothing of the chats at the hub
            for hub in [true, false] {
                let from = edit(&app, PILOT, json!({ "agent": "claude", "model": "", "account": OLD })).await["engine_switch"]["from"].clone();
                if !hub { app.hub.set_unloaded(); }
                edit(&app, PILOT, from).await;
                assert_eq!(c2(&core), (vec![], vec![]), "{account:?} {hub}");
            }
            // … on another sign-in: it follows only from the one it is on
            edit(&app, PILOT, json!({ "agent": "claude", "model": "", "account": OLD })).await;
            edit(&app, PILOT, codex(Y)).await;
            assert_eq!(c2(&core), (if account == "gate" { vec![json!({ "account": Y, "agent": "codex" })] } else { vec![] }, vec![]), "{account:?}");
            let _ = std::fs::remove_dir_all(dir);
        }
        // a new sign-in on the engine: asked and told; and it is a chat of the bot's from then on
        let (app, core, dir) = rig().await;
        snapshot(&app, json!([rec(C1, "claude", OLD, ""), rec(C2, "codex", "", "kimi-k3")]));
        edit(&app, PILOT, codex(X)).await;
        snapshot(&app, json!([rec(C1, "codex", X, "gpt-6.2-sol"), rec(C2, "codex", "", "kimi-k3")]));
        look(&app).await;
        edit(&app, PILOT, json!({ "role": "reviewer" })).await;
        assert_eq!(c2(&core), (vec![], vec![]), "an edit of something else");
        edit(&app, PILOT, json!({ "account": Y })).await;
        assert_eq!(c2(&core), (vec![json!({ "account": Y, "agent": "codex" })], vec![json!("gpt-6.2-sol")]));
        snapshot(&app, json!([rec(C1, "codex", Y, "gpt-6.2-sol"), rec(C2, "codex", Y, "gpt-6.2-sol")]));
        edit(&app, PILOT, json!({ "agent": "claude", "model": "", "account": OLD })).await;
        edit(&app, PILOT, codex(X)).await;
        assert_eq!(c2(&core), (vec![json!({ "account": X, "agent": "codex" })], vec![]));
        let _ = std::fs::remove_dir_all(dir);
        // on the account the pool has found for the main chat of a bot that names none; and on another
        for (theirs, follows) in [(X, true), (Y, false)] {
            let (app, core, dir) = rig().await;
            edit(&app, PILOT, codex("")).await;
            snapshot(&app, json!([rec(C1, "codex", X, "gpt-6.2-sol"), rec(C2, "codex", theirs, "gpt-6.2-sol")]));
            look(&app).await;
            edit(&app, PILOT, json!({ "agent": "claude", "model": "", "account": OLD })).await;
            assert_eq!(c2(&core), (vec![], vec![]));
            edit(&app, PILOT, codex("gate")).await;
            assert_eq!(c2(&core), (if follows { vec![json!({ "account": "", "agent": "codex" })] } else { vec![] }, vec![]), "{theirs}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A new sign-in of the bot is not for a chat next to the main one that is on another engine when it is ordered — also when the owner has taken it to
    /// the bot's engine himself, on a sign-in of his own, by the time a workspace that did not answer does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sign_in_that_waits_is_not_for_a_chat_that_comes_meanwhile() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "codex-1a2b3c4d" })).await;
        snapshot(&app, json!([on(C1, "codex", None), on(C2, "claude", None)]));
        look(&app).await;
        core.answer(C1, 502, &json!({ "error": "agentd does not answer: connection refused" }).to_string());
        edit(&app, PILOT, json!({ "account": "codex-5e6f7a8b" })).await;
        assert_eq!((core.asked(), states(&app)), (vec![C1.to_string()], st(&[(C1, "again"), (C2, "apart")])));
        snapshot(&app, json!([on(C1, "codex", None), on(C2, "codex", None)]));
        core.answers.lock().unwrap().clear();
        look(&app).await;
        assert_eq!((core.asked(), states(&app)), (vec![C1.to_string()], st(&[(C1, "now"), (C2, "apart")])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The core says of a chat next to the main one that it is on another engine than the bot's, and nobody has said so before: the owner has taken
    /// it there. Which engine that is comes with its record: a new engine of the bot leaves it alone there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_the_core_finds_elsewhere_is_the_owners_own() {
        for hub in [true, false] {
            let (app, core, dir) = rig().await;
            core.answer(C2, 409, &json!({ "error": "chat c0000000 is on the engine “codex”, not on “claude”: the sign-in was not replaced — nothing was changed" }).to_string());
            edit(&app, PILOT, json!({ "account": NEW })).await;
            assert_eq!(states(&app), st(&[(C1, "now"), (C2, "apart")]));
            core.answers.lock().unwrap().clear(); core.switches();
            if hub { let mut r = on(C2, "codex", None); r["account"] = json!(""); snapshot(&app, json!([on(C1, "claude", None), r])); }
            edit(&app, PILOT, json!({ "agent": "codex", "account": "codex-1a2b3c4d" })).await;
            assert!(core.switches().is_empty(), "{hub}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A model saved while the workspace takes no file has come to no chat, also when another engine is tried and taken back meanwhile: once the
    /// file goes, both chats are told it, once — and when it goes while the bot is on the other engine, at the way back. With an edit whose file
    /// goes it is told before the engine changes, and not again at the way back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_owed_over_failed_writes_comes_to_every_chat() {
        for goes in ["last", "between", "first"] {
            let (app, core, dir) = rig().await;
            snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
            let no = |patch: Value| { let app = app.clone(); async move { assert_eq!(ApiError::from(update(State(app), Path(PILOT.to_string()), Json(patch)).await.unwrap_err()).0, StatusCode::BAD_GATEWAY) } };
            core.full_disk.store(true, Ordering::Relaxed);
            no(json!({ "model": "claude-opus-5-5" })).await;
            let model = || { let mut t = core.told().into_iter().map(|(c, what, b)| (c, b[&what].clone())).collect::<Vec<_>>(); t.sort_by(|a, b| a.0.cmp(&b.0)); t };
            let both = [C1, C2].map(|c| (c.to_string(), json!("claude-opus-5-5"))).to_vec();
            let ws: HashSet<String> = [WS.to_string()].into_iter().collect();
            if goes == "first" {
                core.full_disk.store(false, Ordering::Relaxed);
                let from = edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await["engine_switch"]["from"].clone();
                assert_eq!(model(), both, "before the engine changes");
                core.chooses(200, json!({ "switched": "same" }));
                edit(&app, PILOT, from).await;
                look(&app).await;
                assert!(model().is_empty(), "they have it");
            } else {
                no(json!({ "agent": "codex", "account": "" })).await;
                let back = json!({ "agent": "claude", "model": "claude-opus-5-5", "account": OLD });
                if goes == "last" { no(back.clone()).await; }
                core.full_disk.store(false, Ordering::Relaxed);
                if goes == "between" { bots::refresh_stale(&app, &ws).await; look(&app).await; }
                assert!(model().is_empty());
                core.chooses(200, json!({ "switched": "same" }));
                if goes == "between" { edit(&app, PILOT, back).await; }
                for _ in 0..3 { bots::refresh_stale(&app, &ws).await; look(&app).await; }
                assert_eq!((model(), engine_state(&app).0.as_str()), (both, "now"), "{goes}");
            }
            assert!(core.switches().is_empty(), "no sign-in was new");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A chat the bot has come back to that did not take the new model — its workspace did not answer — is told it with the next edit, whatever that is
    /// of. A model it may have taken all the same, and the one of before named again: told, as in any bot. A chat that began with the record as it is
    /// has nothing of an edit before it to hear, there and back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_a_chat_did_not_take_is_told_again() {
        let (app, core, dir) = rig().await;
        let c2 = || core.told().into_iter().filter(|(c, _, _)| c == C2).map(|(_, what, b)| b[&what].clone()).collect::<Vec<_>>();
        edit(&app, PILOT, json!({ "model": "claude-fable-5-2" })).await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        c2();
        core.deaf.store(true, Ordering::Relaxed);
        edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "account": OLD })).await;
        core.deaf.store(false, Ordering::Relaxed);
        for told in [vec![json!("claude-opus-5-5")], vec![]] { edit(&app, PILOT, json!({ "role": "reviewer" })).await; assert_eq!(c2(), told); }
        core.deaf.store(true, Ordering::Relaxed);
        edit(&app, PILOT, json!({ "model": "claude-haiku-5-5" })).await;
        core.deaf.store(false, Ordering::Relaxed);
        edit(&app, PILOT, json!({ "model": "claude-opus-5-5" })).await;
        assert_eq!(c2(), [json!("claude-opus-5-5")]);
        let _ = std::fs::remove_dir_all(dir);
        // the file is behind since before the chat was opened
        let (app, core, dir) = rig().await;
        let was = bots::one(&app, PILOT).unwrap();
        bots::stale_mark(&app, &Bot { model: "claude-fable-5-2".into(), threads: Vec::new(), ..was });
        let from = edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await["engine_switch"]["from"].clone();
        edit(&app, PILOT, from).await;
        assert!(core.told().into_iter().all(|(c, _, _)| c == C1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the main chat has on its engine is not what the bot names there while that has not come to it. A way back the workspace did not answer,
    /// and Codex again: taken back after all, the chat is asked for the sign-in and told the model of the way back, which it never got. A
    /// request for a sign-in still on its way when Codex is chosen: whether it came is not known, and the way back asks for its own.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_way_back_knows_what_did_not_come() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        core.chooses(502, json!({ "error": "agentd does not answer: connection refused" }));
        assert_eq!(edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "account": NEW })).await["engine_switch"]["state"], "again");
        let from = edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await["engine_switch"]["from"].clone();
        assert_eq!(from, way("claude", "claude-opus-5-5", NEW));
        core.told(); core.switches();
        core.chooses(200, json!({ "switched": "same" }));
        edit(&app, PILOT, from).await;
        assert_eq!(core.switches(), [(C1.to_string(), json!({ "account": NEW, "agent": "claude" }))]);
        assert_eq!(core.told(), [(C1.to_string(), "model".to_string(), json!({ "model": "claude-opus-5-5", "agent": "claude" }))]);
        let _ = std::fs::remove_dir_all(dir);

        // … an edit of the model and the sign-in alone before the way back is answered: they go to the chat with it, and to the one next to it now
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        for _ in 0..2 { core.chooses(502, json!({ "error": "agentd does not answer: connection refused" })); }
        edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "account": OLD })).await;
        core.told();
        edit(&app, PILOT, json!({ "model": "claude-haiku-5-5", "account": NEW })).await;
        assert_eq!((core.told().into_iter().map(|(c, _, _)| c).collect::<Vec<_>>(), core.asked()), (vec![C2.to_string()], vec![C2.to_string()]));
        core.chooses(200, json!({ "switched": "same" }));
        look(&app).await;
        assert_eq!((core.told(), core.asked()), (vec![(C1.to_string(), "model".to_string(), json!({ "model": "claude-haiku-5-5", "agent": "claude" }))], vec![C1.to_string()]));
        let _ = std::fs::remove_dir_all(dir);

        let (app, core, dir) = rig().await;
        snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
        *core.slow.lock().unwrap() = Duration::from_millis(600);
        let a2 = app.clone();
        let first = tokio::spawn(async move { edit(&a2, PILOT, json!({ "account": NEW })).await });
        for _ in 0..200 { if !core.switched.lock().unwrap().is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        first.await.unwrap();
        assert_eq!(core.asked(), [C1], "the order of Codex came while it was on its way");
        core.chooses(200, json!({ "switched": "same" }));
        edit(&app, PILOT, json!({ "agent": "claude", "account": OLD })).await;
        assert_eq!(core.switches(), [C1, C2].map(|c| (c.to_string(), json!({ "account": OLD, "agent": "claude" }))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The order of an engine is through together with what it leaves owed, under the bot's lock: an edit under way when the adapter says the
    /// chat is there already finds the order as it was, and not one through whose sign-in nobody is asked for.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_order_is_through_with_what_it_leaves_owed() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        core.engines();
        core.chooses(200, json!({ "switched": "same" }));
        *core.slow_choice.lock().unwrap() = Duration::from_millis(500);
        let a2 = app.clone();
        let back = tokio::spawn(async move { edit(&a2, PILOT, json!({ "agent": "claude", "account": NEW })).await });
        for _ in 0..200 { if !core.chosen.lock().unwrap().is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        let lock = app.bots.of(PILOT);
        let edits = lock.lock().await;
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(engine_state(&app).0 != "now" && core.switches().is_empty(), "the answer has come, the rest is not written down yet");
        drop(edits);
        assert_eq!(back.await.unwrap()["engine_switch"]["state"], "now");
        assert_eq!(core.asked(), [C1, C2]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat that went to another engine between the core's look and the adapter's: the adapter's words of it are those of a chat on another
    /// engine — one next to the main one is left apart with nothing said, the main one is told as such.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_that_went_meanwhile_is_no_failure_of_the_sign_in() {
        let (app, core, dir) = rig().await;
        for c in [C1, C2] { core.answer(c, 409, &json!({ "error": "agentd: 409 — the chat is already on another engine — nothing to move" }).to_string()); }
        let v = edit(&app, PILOT, json!({ "account": NEW })).await;
        assert_eq!((v["account_switch"]["conversations"].as_u64(), v["account_switch"]["failed_chats"][0]["chat"].as_str(), v["account_switch"]["failed_chats"][0]["why"].as_str()), (Some(1), Some(C1), Some("engine")), "{v}");
        assert_eq!(states(&app), st(&[(C1, "refused"), (C2, "apart")]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The service ended between the record of a way back and its order: the bot is on Claude Code, and the adapter keeps the choice of Codex. Nothing
    /// is said of an engine the bot has no more; the look asks for the bot's own, and the adapter drops the choice. A look that read the list of
    /// the bots before an edit orders nothing of the engine of then.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_choice_that_is_not_the_bots_is_taken_back_at_the_look() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        let then = bots::one(&app, PILOT).unwrap();
        core.engines();
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["agent"] = json!("claude"); all[0]["account"] = json!(OLD);
        app.store.put_kv("bots", &all).unwrap();
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        assert!(engine_for_app(&app, &bots::one(&app, PILOT).unwrap()).is_none(), "not of the engine the bot is on");
        core.chooses(200, json!({ "switched": "same" }));
        look(&app).await;
        assert_eq!((core.engines().into_iter().map(|(_, b)| b["agent"].clone()).collect::<Vec<_>>(), engine_state(&app).0.as_str()), (vec![json!("claude")], "now"));
        assert!(core.switches().is_empty() && core.told().is_empty(), "it is there with all the bot names");
        snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
        // the look's list is of before the way back
        mend(&app, &then);
        assert_eq!((engine_state(&app).0.as_str(), order_of(&app, &engine_key(PILOT)).unwrap().engine.unwrap().to.agent.as_str()), ("now", "claude"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two edits close together, the second of the effort alone, made while the first one's request for the engine is on its way: what the chat
    /// is told last is what the bot says last.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_last_word_told_is_the_newest() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        core.told(); core.engines();
        core.chooses(200, json!({ "switched": "same" }));
        *core.slow_choice.lock().unwrap() = Duration::from_millis(900);
        let a2 = app.clone();
        let first = tokio::spawn(async move { edit(&a2, PILOT, json!({ "agent": "claude", "effort": "low", "account": OLD })).await });
        for _ in 0..200 { if !core.chosen.lock().unwrap().is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
        edit(&app, PILOT, json!({ "effort": "high" })).await;
        first.await.unwrap();
        let told: Vec<Value> = core.told().into_iter().filter(|(c, what, _)| c == C1 && what == "effort").map(|(_, _, b)| b["effort"].clone()).collect();
        assert_eq!((told.last(), bots::one(&app, PILOT).unwrap().effort.as_str()), (Some(&json!("high")), "high"), "{told:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// While the main chat is on its way, an edit of what goes with the engine asks its choice anew — the bot's new model, its new sign-in. A chat
    /// next to it on another engine than the bot's is asked nothing, and nothing is said of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_on_the_way_asks_the_choice_anew() {
        let (app, core, dir) = rig().await;
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        snapshot(&app, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        core.engines();
        let v = edit(&app, PILOT, json!({ "account": "gate" })).await;
        assert_eq!(core.engines(), [(C1.to_string(), json!({ "agent": "codex", "account": "", "permission_mode": "default" }))]);
        assert!(core.switches().is_empty(), "the main chat is not asked by the sign-in too, nor is the one on Claude Code");
        assert!(v.get("account_switch").is_none() && for_app(&app, PILOT).is_none(), "no chat on the bot's engine: nothing to say of a sign-in — {v}");
        assert_eq!(states(&app), st(&[(C2, "apart")]));
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["from"]["account"].as_str()), (Some("message"), Some(OLD)), "from — what the chat is on, not the edit before");
        // the chat has gone: the sign-in is the usual order's again, the model the usual door's
        snapshot(&app, json!([on(C1, "codex", None), on(C2, "claude", None)]));
        let v = edit(&app, PILOT, json!({ "account": "", "model": "gpt-6.2-sol" })).await;
        assert_eq!((core.engines().len(), v["engine_switch"]["state"].as_str()), (0, Some("now")), "{v}");
        assert_eq!(core.asked(), [C1]);
        assert_eq!((v["account_switch"]["conversations"].as_u64(), v["account_switch"]["switched"].as_u64(), v["account_switch"]["failed"].as_u64()), (Some(1), Some(1), Some(0)));
        assert_eq!(core.told(), [(C1.to_string(), "model".to_string(), json!({ "model": "gpt-6.2-sol", "agent": "codex" }))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The hub's snapshot says that the main chat has gone to the bot's engine: the order is through at once, not at the next look. The workspace stops
    /// right after, and the engine taken back then is no promise that the chat stays where it was: it is another engine by now, and refused as any
    /// is while the catalog cannot be read. Nor is there one for a chat that has gone after the engine was taken back. A snapshot in which the choice
    /// still waits changes nothing; one of a chat that came back has the rest told.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_main_chat_that_has_gone_is_known_at_once() {
        let (app, core, dir) = rig().await;
        let takes = |c1: Value| { snapshot(&app, json!([])); crate::hub::take_in(&app, WS, &json!({ "kind": "snapshot", "sessions": [c1, on(C2, "claude", None)], "ptys": [] }).to_string(), &mut None); };
        let through = || { let app = app.clone(); async move { for _ in 0..2000 { if engine_state(&app).0 == "now" { return true } tokio::time::sleep(Duration::from_millis(5)).await; } false } };
        takes(on(C1, "claude", None));
        let from = edit(&app, PILOT, json!({ "agent": "codex", "model": "gpt-6.2-sol", "account": "" })).await["engine_switch"]["from"].clone();
        core.engines();
        takes(on(C1, "claude", Some("codex")));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(engine_state(&app).0 == "message" && core.engines().is_empty(), "it waits for a message");
        takes(on(C1, "codex", None));
        assert!(through().await && core.engines().is_empty());
        core.stopped.store(true, Ordering::Relaxed);
        app.hub.set_projects(vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] })]);
        assert!(ApiError::from(update(State(app.clone()), Path(PILOT.to_string()), Json(from.clone())).await.unwrap_err()).1.now().contains("not read"));
        core.stopped.store(false, Ordering::Relaxed);
        // the way back whose settings do not go, and a message that takes the chat to Codex by the choice of before all the same: the order knows it
        let (app2, core2, dir2) = rig().await;
        edit(&app2, PILOT, json!({ "agent": "codex", "account": "" })).await;
        snapshot(&app2, json!([on(C1, "claude", Some("codex")), on(C2, "claude", None)]));
        core2.full_disk.store(true, Ordering::Relaxed);
        assert_eq!(ApiError::from(update(State(app2.clone()), Path(PILOT.to_string()), Json(json!({ "agent": "claude", "account": OLD }))).await.unwrap_err()).0, StatusCode::BAD_GATEWAY);
        crate::hub::take_in(&app2, WS, &json!({ "kind": "snapshot", "sessions": [on(C1, "codex", None), on(C2, "claude", None)], "ptys": [] }).to_string(), &mut None);
        core2.stopped.store(true, Ordering::Relaxed);
        app2.hub.set_projects(vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] })]);
        let v = edit(&app2, PILOT, json!({ "effort": "low" })).await;
        assert_eq!((v["engine_switch"]["from"]["agent"].as_str(), v["engine_switch"]["note"].as_str()), (Some("codex"), Some("The workspace is stopped: once it runs, the main chat goes to Claude Code with its next message.")));
        let _ = std::fs::remove_dir_all(dir2);
        // back to the engine it has just left, by a message too
        takes(on(C1, "codex", None));
        core.chooses(200, json!({ "switched": "message", "back": true }));
        edit(&app, PILOT, json!({ "agent": "claude", "model": "claude-opus-5-5", "account": OLD })).await;
        core.told();
        let mut r = on(C1, "claude", None); r["model"] = json!("claude-fable-5-2");
        takes(r);
        assert!(through().await);
        for _ in 0..2000 { if !core.told.lock().unwrap().is_empty() { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert_eq!(core.told(), [(C1.to_string(), "model".to_string(), json!({ "model": "claude-opus-5-5", "agent": "claude" }))]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The host's inbox holds a message to the main chat until the choice is asked — the owner's word the engine was ordered for goes to it —,
    /// two minutes at most; the chat next to it holds nothing, nor does an adapter that cannot.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_waits_until_the_engine_is_asked() {
        let (app, core, dir) = rig().await;
        core.chooses(502, json!({ "error": "agentd does not answer" }));
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        let (b, t) = (bots::one(&app, PILOT).unwrap(), now_ms());
        let (word, said) = holds(&app, &b, C1, t).expect("held");
        assert_eq!((word, said.as_str()), ("engine", "the chat's engine is still changing — the message goes on Codex as soon as the workspace answers (2 minutes at most)"));
        assert!(holds(&app, &b, C2, t).is_none());
        assert!(holds(&app, &b, C1, t + HOLD_MS - 1).is_some() && holds(&app, &b, C1, t + HOLD_MS).is_none());
        look(&app).await;
        assert!(engine_state(&app).0 == "message" && holds(&app, &b, C1, t).is_none(), "asked: it goes, and takes the chat along");
        core.health.lock().unwrap().as_object_mut().unwrap().remove("engine_switch");
        edit(&app, PILOT, json!({ "agent": "claude" })).await;
        assert!(holds(&app, &bots::one(&app, PILOT).unwrap(), C1, now_ms()).is_none(), "an adapter of before: nothing to wait for");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The service ended between the record and the order: the hub's look finds the main chat on another engine than its bot, and orders it —
    /// once, and not after a refusal. A chat it says nothing of, one on the bot's engine, the chats next to it are left alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_main_chat_left_behind_is_ordered_at_the_look() {
        let (app, core, dir) = rig().await;
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["agent"] = json!("codex"); all[0]["account"] = json!("");
        app.store.put_kv("bots", &all).unwrap();
        bots::write_again(&app, &bots::one(&app, PILOT).unwrap()).await.unwrap();
        look(&app).await;
        assert!(core.engines().is_empty(), "the hub knows nothing of it yet");
        core.chooses(409, json!({ "error": "agentd: 409 — Codex is missing from this workspace — nothing was changed" }));
        snapshot(&app, json!([on(C1, "claude", None), on(C2, "claude", None)]));
        on_running(&app, &["other".to_string()]);
        assert!(order_of(&app, &engine_key(PILOT)).is_none(), "its workspace does not run");
        on_running(&app, &[WS.to_string()]);
        let asked = async { while engine_state(&app).0 != "refused" { tokio::time::sleep(Duration::from_millis(20)).await; } };
        tokio::time::timeout(Duration::from_secs(5), asked).await.expect("the look asks");
        assert_eq!(core.engines(), [(C1.to_string(), json!({ "agent": "codex", "pool": true, "permission_mode": "default" }))]);
        let said = engine_for_app(&app, &bots::one(&app, PILOT).unwrap()).unwrap();
        assert_eq!((said["state"].as_str(), said["from"].clone()), (Some("refused"), way("claude", "", OLD)));
        look(&app).await;
        assert!(core.engines().is_empty(), "refused: the owner has its words");
        // … the workspace came back from a snapshot of before the move: ordered again
        change(&app, &engine_key(PILOT), order_of(&app, &engine_key(PILOT)).unwrap().n, |o| o.conversations[0].state = "now".into());
        look(&app).await;
        assert_eq!((core.engines().len(), engine_state(&app).0.as_str()), (1, "message"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot with no main chat yet: nothing to move, and the answer says where the first one begins. A main chat started anew began on the
    /// bot's engine: the order goes; a bot deleted takes both its orders along. An order of a service of before — no word of an engine — reads
    /// as it was.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_order_goes_with_the_chat_it_was_for() {
        let (app, core, dir) = rig().await;
        let v = edit(&app, OWL, json!({ "agent": "codex", "account": "" })).await;
        assert_eq!((v["engine_switch"]["state"].as_str(), v["engine_switch"]["chat"].clone(), v["engine_switch"]["note"].as_str()), (Some("none"), Value::Null, Some("The bot has no main chat yet: it begins on Codex.")));
        assert!(core.engines().is_empty() && order_of(&app, &engine_key(OWL)).is_none());
        app.store.put_kv(KEY, &json!({ PILOT: { "n": 1, "from": OLD, "to": NEW, "at": 1, "conversations": [{ "id": C1, "state": "now", "asked": true }] } })).unwrap();
        assert!(order_of(&app, PILOT).is_some_and(|o| o.engine.is_none()) && for_app(&app, PILOT).is_some());
        edit(&app, PILOT, json!({ "agent": "codex", "account": "" })).await;
        assert_eq!((core.engines().len(), for_app(&app, PILOT)), (1, None), "a sign-in of the former engine is no word of this one");
        let mut all = app.store.get_kv("bots").unwrap().unwrap();
        all[0]["chat_session"] = json!(W1);
        app.store.put_kv("bots", &all).unwrap();
        assert!(engine_for_app(&app, &bots::one(&app, PILOT).unwrap()).is_none(), "not of this chat");
        look(&app).await;
        assert!(order_of(&app, &engine_key(PILOT)).is_none() && core.engines().is_empty());
        edit(&app, PILOT, json!({ "agent": "claude", "account": OLD })).await;
        edit(&app, PILOT, json!({ "account": NEW })).await;
        assert!(order_of(&app, PILOT).is_some() && order_of(&app, &engine_key(PILOT)).is_some());
        gone(&app, PILOT);
        assert!(order_of(&app, PILOT).is_none() && order_of(&app, &engine_key(PILOT)).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The main chat's engine is the bot's to change: a choice made straight for it, or taken back, is told so; one of any other chat is not
    /// this module's. Not to wait for its tasks changes no engine: it goes, for the engine the bot is on.
    #[tokio::test]
    async fn the_main_chat_goes_with_the_bot() {
        let (app, _core, dir) = rig().await;
        let no = |ws: &str, chat: &str, body: Value| with_the_bot(&app, ws, chat, &serde_json::to_vec(&body).unwrap());
        for body in [json!({ "agent": "codex" }), json!({ "agent": "codex", "wait_tasks": false }), json!({ "agent": "claude" }), json!({ "agent": "claude", "wait_tasks": true }), Value::Null] {
            assert_eq!(no(WS, C1, body.clone()).as_deref(), Some("This is the main chat of the bot “Pilot”: its engine changes together with the bot's engine — nothing was changed"), "{body}");
        }
        assert!(with_the_bot(&app, WS, C1, b"").is_some());
        assert!(no(WS, C1, json!({ "agent": "claude", "wait_tasks": false })).is_none());
        for more in [json!({ "agent": "claude", "wait_tasks": false, "account": "" }), json!({ "agent": "claude", "wait_tasks": false, "model": "claude-haiku-5-5" })] { assert!(no(WS, C1, more.clone()).is_some(), "a choice of its own: {more}"); }
        for (ws, chat) in [(WS, C2), ("other", C1), (WS, W1)] { assert!(no(ws, chat, json!({ "agent": "codex" })).is_none(), "{ws} {chat}"); }
        let _ = std::fs::remove_dir_all(dir);
    }
}
