//! The owner's new sign-in of a bot for the conversations it has open: the next turn of each goes on it — not only a new
//! conversation's.
//!
//! **What was.** A conversation's process starts with the account, the environment and what it unsets of its record
//! (session.rs `spawn`), and the core turns a sign-in into those only when a conversation is made or brought up through it
//! (cloudd accounts.rs `resolve_session_account`); the bot's conversations are started again by the adapter itself — for an
//! event, a wake, the clock, the owner's message to one asleep —, from their records. So the service gave the open
//! conversations of a bot whose sign-in the owner changed only its mode, model and effort: the new account was the next
//! conversation's. The core's own move (`create {resume, reassign}`) stops the process and starts it at once, a turn in flight
//! cut.
//!
//! **The switch.** The service asks the core for each open conversation of the bot (its chat and the ones next to it), the
//! core turns the sign-in into the environment as for a new conversation of the bot's engine and hands it here as a
//! reassignment that starts nothing — `create {resume, reassign: true, spawn: false, account, env, unset, note}`
//! (`create_route`). A conversation at rest takes it at once (`switch`): with no process its record is written; a process at
//! rest is stopped first, as the rule of rest stops one (the conversation is asleep, and its next message or event starts it
//! on the new sign-in). One in a turn is marked (`account-next.json` next to its record; the record's `account_next` says so):
//! the turn is not cut — the next message handed to it starts its process anew on the new sign-in first (session.rs
//! `prompt_now`, `due`), and one with nothing more to do is stopped by the clock once at rest (`tick`). Whatever starts a
//! process of a marked conversation takes the mark first (`before_start`, in session.rs `spawn`). The owner's terminal is not
//! touched: the mark waits for it to close (`terminal_released`). A process whose engine cannot bring its conversation back
//! (an engine on ACP without `loadSession`) is not stopped for it — it would lose what was said: the mark waits for its end.
//!
//! **Workers.** A worker of the bot that the conversation started on its own engine and that goes in its way (`entry: chat`)
//! follows it, the same way, its own turn not cut (`followers`); one started while the conversation's switch waits begins on
//! the new sign-in (`signed_in`). A worker on another engine is not touched.
//!
//! **The pause of the limit**. The switch takes the mark of the limit off, as the core's move does, and ends the chain of
//! continuations — what waited in the queue for a hold to end still does (botlimit.rs `switched`): a conversation whose own
//! limit held it goes on at once on the new sign-in (`after`: as a wake moves it), a worker at the next tick of the clock;
//! once, as the continuation is one item of the queue under its permanent id. The marks of other conversations on the former
//! account hold it no more (they are of that account). The owner's pause and the core's stop hold it as before.
//!
//! **Trust**. Only the core turns a sign-in into an environment, for a conversation of this workspace, and only the service
//! asks it, at the owner's edit; nothing of the workspace orders a switch. The mark next to a record is the workspace's file,
//! as the record is: what it can do with either it could do before.
use crate::bots::{self, TuiCheck};
use crate::session::{now_ms, read_plain, write_apart, CreateOpts, Manager, Meta, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// What `/health` says of this adapter (main.rs `health`): 1 — `create {resume, reassign, spawn: false}` moves a bot's
/// conversation to a new sign-in without a start.
pub const BOT_ACCOUNT: u32 = 1;
/// The mark of a switch that waits, next to the conversation's record.
const FILE: &str = "account-next.json";
/// It is the record's account and environment, and nothing else: a few keys.
const FILE_MAX: u64 = 64 * 1024;
/// How long the switch waits for a process at rest it stops (as a restart waits for one, session.rs `restart`).
const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(6);
/// The longest note of a switch (the core's words, "sign-in: A → B…"), in characters.
const NOTE_MAX: usize = 500;
/// Why a switch waits (`Next::why`): `turn` — the conversation is in a turn (its end, the next message, the clock take it);
/// `terminal` — the owner holds it in the terminal (its closing takes it); `exit` — its engine cannot bring the conversation
/// back, and its process at rest is not stopped for it (its end takes it).
pub const WAITS: [&str; 3] = ["turn", "terminal", "exit"];
const NOTE_HEAD: &str = "<<<agentverse note (from the system, not from the owner)";

/// A new sign-in for a conversation: the account (None — none: the project's gate), the environment the core made of it and
/// what it unsets; when it was asked for (ms), why it waits, and the core's words of it for the feed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Next {
    #[serde(default)] pub account: Option<String>,
    #[serde(default)] pub env: HashMap<String, String>,
    #[serde(default)] pub unset: Vec<String>,
    #[serde(default)] pub at: u64,
    #[serde(default)] pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub note: Option<String>,
    /// The record's account when the switch was asked (`` — the gate): the core's words in `note` are of that moment. None — not
    /// known (a mark of before the word)
    #[serde(default, skip_serializing_if = "Option::is_none")] pub was: Option<String>,
    /// The engine the core made the sign-in for (a chat may change its engine in place, and what one engine reads is no sign-in of
    /// another): only a record on that engine takes it (`fits`). None — not said (a core, or a mark, of before)
    #[serde(default, skip_serializing_if = "Option::is_none")] pub agent: Option<String>,
}
impl Next {
    fn fits(&self, m: &Meta) -> bool { self.agent.as_deref().is_none_or(|a| a == m.agent) }
}

/// What came of a switch (`switch`): `Now` — the record has it (its process at rest stopped, or none); `Same` — the record had
/// it already; `Turn`, `Terminal`, `Exit` — it waits (`WAITS`); `Other` — the record is on another engine than the sign-in is for:
/// nothing is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switched { Now, Same, Turn, Terminal, Exit, Other }
impl Switched {
    pub(crate) fn word(self) -> &'static str { match self { Self::Now => "now", Self::Same => "same", Self::Turn => "turn", Self::Terminal => "terminal", Self::Exit => "exit", Self::Other => "other" } }
}

/// An account named, or none: an empty name is the gate's way, as `account: ""` of a record made through it. For what is compared and said: a
/// record keeps the empty name it is given — the gate the owner chose, which no account of the project's stands in for.
fn named(a: &Option<String>) -> Option<String> { a.clone().filter(|a| !a.trim().is_empty()) }

fn of_a_bot(s: &Session) -> bool { s.meta.lock().unwrap().bot.is_some() }
fn is_chat(s: &Session) -> bool { s.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.is_chat()) }

// ---- the mark next to the record ----

/// The marks of the switches that wait, by the directory of the conversation (None — none): read from its file once.
static NEXT: Mutex<Option<HashMap<PathBuf, Option<Next>>>> = Mutex::new(None);
/// The changes of the marks, one at a time — memory and file together: two takers never both get one (`take`).
static WRITE: Mutex<()> = Mutex::new(());

/// The mark of bot's conversation or worker `s`: from memory, else from its file — a plain file of the right shape, or none.
fn next_of(s: &Session) -> Option<Next> {
    let dir = s.dir().clone();
    if let Some(n) = NEXT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&dir)) { return n.clone() }
    let read = read_plain(&dir.join(FILE), FILE_MAX).ok().flatten().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(|v| v.get("v").and_then(|x| x.as_u64()) == Some(1)).and_then(|v| serde_json::from_value::<Next>(v).ok())
        .map(|mut n| { if !WAITS.contains(&n.why.as_str()) { n.why = "turn".into(); } n });
    // (a change meanwhile is newer than the file a moment ago)
    NEXT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(dir).or_insert(read).clone()
}

/// The mark of `s` as it is now — in memory, and on the disk (none: no file). The caller holds `WRITE`.
fn keep(s: &Session, n: Option<Next>) {
    let path = s.dir().join(FILE);
    let wrote = match &n {
        Some(n) => { let mut v = serde_json::to_value(n).unwrap_or_else(|_| json!({})); v["v"] = json!(1); write_apart(&path, v.to_string().as_bytes()) }
        None => match std::fs::remove_file(&path) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) },
    };
    if let Err(e) = wrote { tracing::warn!("session {}: {FILE} was not written: {e}", s.id().chars().take(8).collect::<String>()); }
    NEXT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(s.dir().clone(), n);
    crate::hub::touch();
}

/// The switch that waits for `s`. None — none, or not a bot's; nor one for another engine than the chat is on (`Next::fits`: the chat
/// went to it, and the adapter went before the mark did, `engine_moved`).
fn pending(s: &Session) -> Option<Next> { if of_a_bot(s) { next_of(s).filter(|n| n.fits(&s.meta.lock().unwrap())) } else { None } }

/// `s` marked to switch to `n` once it can (`n.why`), in place of a mark it had.
fn mark_as(s: &Session, mut n: Next, why: &str) { n.why = why.to_string(); let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner()); keep(s, Some(n)); }

/// The switch that waits for `s`, taken: whoever takes it applies it (`apply`) — once.
fn take(s: &Session) -> Option<Next> {
    if !of_a_bot(s) { return None }
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let n = next_of(s)?;
    keep(s, None);
    Some(n).filter(|n| n.fits(&s.meta.lock().unwrap()))
}

/// The mark as the record says it (session.rs `Info::account_next`): `{account, at, why}` — not the environment. None — none.
pub(crate) fn mark(s: &Session) -> Option<Value> { pending(s).map(|n| json!({ "account": named(&n.account), "at": n.at, "why": n.why })) }

/// Whether record `m` goes in the way of `n` already.
fn same(m: &Meta, n: &Next) -> bool { named(&m.account) == named(&n.account) && m.env == n.env && m.unset == n.unset }

// ---- the switch ----

/// What the bot is to be told at its next turn of a conversation's new sign-in (`note_line`), next to its record: the account
/// before and after (`{v: 1, from, to}`). It stays there until a message that carries it has gone (botitems.rs `note_given` →
/// `told_given`): a restart of the adapter, a note not ready in time, a hand-over that did not go lose nothing of it.
const TOLD: &str = "account-told.json";

/// The record of `s` takes `n`: its account, environment and what it unsets (an Antigravity conversation has the home it
/// lived under marked first, as at the core's move: agy.rs); the mark of the limit of the former sign-in is off and the chain
/// of continuations over — what waited for a hold to end still does (botlimit.rs `switched`); the feed says it, by its fields
/// (`account: {from, to}`), in the core's words when it gave them. A bot's conversation is told at its next turn (`note_line`).
/// A worker stays one that goes in its chat's way (its `entry`).
fn apply(s: &Arc<Session>, n: &Next) {
    let (from, agy, chat) = { let m = s.meta.lock().unwrap(); (named(&m.account), crate::engines::is_agy(&m.agent), m.bot.as_ref().is_some_and(|b| b.is_chat())) };
    if agy { s.agy_mark_home_before_move(); }
    let cut = { let mut m = s.meta.lock().unwrap(); m.account = n.account.clone(); m.env = n.env.clone(); m.unset = n.unset.clone(); m.limit_hit.take().is_some() };
    // (a limit's mark taken off: the core's move at it that comes after has nothing to move — `moved_by_owner`)
    if cut { TAKEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(s.dir().clone(), now_ms()); }
    s.save_meta();
    crate::botlimit::switched(s);
    let to = named(&n.account);
    // (on that sign-in already — a move of the core's at a limit took it there first —: nothing to say, to the feed or to the bot;
    // the core's words are of the moment the switch was asked — the record on another sign-in now, the words are its fields')
    if from != to {
        let shown = |a: &Option<String>| a.clone().unwrap_or_else(|| t!("project gate").into());
        let said = n.note.clone().filter(|t| !t.trim().is_empty()).filter(|_| n.was.as_ref().is_none_or(|w| named(&Some(w.clone())) == from));
        let message = said.unwrap_or_else(|| t!("sign-in: {} → {}", shown(&from), shown(&to)));
        s.emit(json!({ "kind": "system", "subtype": "agent_note", "data": { "message": message, "account": { "from": from, "to": to } } }));
        if chat { tell(s, from, to); }
    }
    crate::hub::touch();
}

/// After a switch of `s` written now: a conversation of the bot whose queue moves now — what its own limit held, the
/// continuation first — goes, as a wake moves it (bots.rs `kick`: through the gate of the slots; without a process it is
/// started — on the new sign-in). A worker's continuation goes at the next tick of the clock (botlimit.rs `tick`).
fn after(s: &Arc<Session>, tui_open: &TuiCheck) { if is_chat(s) { bots::kick(s, &**tui_open); } }

/// Whether the conversation of `s` is at rest with its process running, by the rule of rest (bots.rs `at_rest`) — and holds
/// no slot of its bot's gate (a message on its way: bots.rs `sleep_now`).
fn quiet(s: &Session, tui_open: &TuiCheck, now: u64) -> bool {
    if !bots::at_rest(s, tui_open, now) { return false }
    let bot = s.meta.lock().unwrap().bot.as_ref().filter(|b| b.is_chat()).map(|b| b.id.clone());
    bot.is_none_or(|b| !bots::turns_of(&s.user_home(), &b).0.contains(&s.id()))
}

/// The process of `s` at rest stopped, if it is at rest still — looked at again under the lock of the engine's input, as the
/// rule of rest does (session.rs `put_to_sleep_if`): a conversation of the bot is left asleep, a worker as one stopped after its
/// turn. Whether it was stopped.
fn stop_at_rest(s: &Session, tui_open: &TuiCheck, now: u64) -> bool { if is_chat(s) { s.put_to_sleep_if(|| quiet(s, tui_open, now)) } else { s.stop_if(|| quiet(s, tui_open, now)) } }

/// Bot's conversation or worker `s` switched to `n`, one start at a time (session.rs `start_lock`): the record has it already
/// — `Same`; the owner holds it in the terminal — marked (`Terminal`); no process — the record takes it (`Now`); a process at
/// rest is stopped and the record takes it (`Now`); in a turn — marked, its turn not cut (`Turn`); a process whose engine cannot
/// bring the conversation back is not stopped, at rest or after its turn — marked, the switch waits for its end (`Exit`). A mark
/// it had gives its place to this.
pub(crate) async fn switch(s: &Arc<Session>, mut n: Next, tui_open: &TuiCheck) -> Switched {
    let _one = s.start_lock().lock().await;
    let now = now_ms();
    // (looked at under the lock a change of the engine is made under: one that was on its way has been made by now)
    if !n.fits(&s.meta.lock().unwrap()) { return Switched::Other }
    // (what the record is on as it is asked: the core's words are of it)
    n.was = Some(named(&s.meta.lock().unwrap().account).unwrap_or_default());
    if same(&s.meta.lock().unwrap(), &n) { let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner()); if next_of(s).is_some() { keep(s, None); } return Switched::Same }
    if tui_open(&s.id()) { mark_as(s, n, "terminal"); return Switched::Terminal }
    // (a process on its way out: its end first)
    if s.alive() && s.stopping() { s.wait_exit(EXIT_WAIT).await; }
    if s.alive() && bots::resumes_whole(s) && quiet(s, tui_open, now) && stop_at_rest(s, tui_open, now) { s.wait_exit(EXIT_WAIT).await; }
    // (one whose engine cannot bring the conversation back: not after its turn either — when its process ends)
    if s.alive() { return if bots::resumes_whole(s) { mark_as(s, n, "turn"); Switched::Turn } else { mark_as(s, n, "exit"); Switched::Exit } }
    { let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner()); if next_of(s).is_some() { keep(s, None); } }
    apply(s, &n);
    Switched::Now
}

/// The workers of the bot that conversation `s` started on its own engine and that go in its way: `entry: chat`, or — a
/// worker of before the word — its record's account and environment those of the conversation's before its switch (`way`). By
/// their ids.
fn followers(mgr: &Manager, s: &Session, way: &(Option<String>, HashMap<String, String>)) -> Vec<Arc<Session>> {
    let (bot, agent, id, uh) = { let m = s.meta.lock().unwrap(); (m.bot.as_ref().map(|b| b.id.clone()), m.agent.clone(), m.id.clone(), s.user_home()) };
    let (account, env) = (&way.0, &way.1);
    let Some(bot) = bot else { return Vec::new() };
    let mut out: Vec<Arc<Session>> = bots::bot_workers(mgr, &bot).into_iter().filter(|w| w.user_home() == uh && {
        let m = w.meta.lock().unwrap();
        m.agent == agent && m.bot.as_ref().is_some_and(|t| t.by.as_deref() == Some(id.as_str()) && match t.entry.as_deref() { Some(e) => e == "chat", None => &named(&m.account) == account && &m.env == env })
    }).collect();
    out.sort_by_key(|w| w.id());
    out
}

/// The workers of the bot in the way of a conversation that is none of its open ones any more — a former chat (started anew), a
/// conversation closed —, on the engine of its common chat `s`: the bot reaches them still (bots.rs `message_worker`), and they
/// follow the common chat. None for any other conversation, nor while the bot's settings do not read.
fn strays(mgr: &Manager, s: &Session) -> Vec<Arc<Session>> {
    let (bot, agent, id, uh) = { let m = s.meta.lock().unwrap(); (m.bot.as_ref().map(|b| b.id.clone()), m.agent.clone(), m.id.clone(), s.user_home()) };
    let Some(bot) = bot else { return Vec::new() };
    let l = bots::load(&uh, &bot);
    if l.problem.is_some() || l.settings.chat.as_deref() != Some(id.as_str()) { return Vec::new() }
    bots::bot_workers(mgr, &bot).into_iter().filter(|w| w.user_home() == uh && {
        let m = w.meta.lock().unwrap();
        m.agent == agent && m.bot.as_ref().is_some_and(|t| t.entry.as_deref() == Some("chat") && t.by.as_deref().is_some_and(|by| !l.settings.live(by)))
    }).collect()
}

/// `POST /v1/sessions` with `spawn: false` (main.rs `session_create`): the core's reassignment of a bot's conversation that
/// starts nothing — `resume` its id, `reassign`, the account (none — the gate), environment and unset the core made, its note.
/// The conversation switches (`switch`), and so do its followers (`followers`); the answer is its record — in the list form, its
/// queue as summaries — with what came of it (`switched`) and of each follower (`workers: [{id, switched}]`). Refused: no
/// conversation named, or no such one; no reassignment, or one that repeats a request; not a conversation of a bot (a worker
/// follows its own). In a task of its own, which the answer waits for: the request that asked for it gone — the core's time up,
/// the service's request cut — does not leave a process at rest stopped and its record not written.
pub(crate) async fn create_route(mgr: &Arc<Manager>, opts: CreateOpts, tui_open: &TuiCheck) -> Result<Value, crate::ApiError> {
    let (mgr, tui) = (mgr.clone(), tui_open.clone());
    tokio::spawn(async move { route_now(&mgr, opts, &tui).await }).await.map_err(|e| crate::ApiError::Internal(anyhow::anyhow!(said!("moving to the new sign-in: {e}"))))?
}

async fn route_now(mgr: &Arc<Manager>, opts: CreateOpts, tui_open: &TuiCheck) -> Result<Value, crate::ApiError> {
    let Some(s) = opts.resume.as_deref().and_then(|r| mgr.get(r)) else { return Err(if opts.resume.is_none() { crate::ApiError::BadRequest(said!("moving to a new sign-in without a start is for a recorded chat: resume is needed").into()) } else { crate::ApiError::NotFound }) };
    if !opts.reassign || opts.retry_last { return Err(crate::ApiError::BadRequest(said!("moving to a new sign-in without a start is reassign without repeating the request (retry_last)").into())) }
    if !is_chat(&s) { return Err(crate::ApiError::BadRequest(said!("moving to a new sign-in without a start is for a bot's chats only: a worker follows its chat").into())) }
    let note = opts.note.as_deref().map(|t| bots::one_line(t, NOTE_MAX)).filter(|t| !t.is_empty());
    let n = Next { account: opts.account, env: opts.env, unset: opts.unset, at: now_ms(), why: String::new(), note, was: None, agent: opts.agent.filter(|a| !a.is_empty()) };
    // (the followers by the conversation's way before the switch — a worker of before the word goes by it —, taken after the
    // conversation's own switch, under the lock of the workers' starts: a worker whose start read the conversation's way before it
    // has its record by then and follows, one that reads it after takes the new one)
    let way = { let m = s.meta.lock().unwrap(); (named(&m.account), m.env.clone()) };
    let switched = switch(&s, n.clone(), tui_open).await;
    if switched == Switched::Other { return Err(crate::ApiError::Conflict(OTHER_ENGINE.into())) }
    if switched == Switched::Now { after(&s, tui_open); }
    let workers = {
        let _starts = bots::START.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
        // (… and the bot's workers of the conversations it has no more follow its common chat)
        let mut w = followers(mgr, &s, &way);
        let more: Vec<Arc<Session>> = strays(mgr, &s).into_iter().filter(|x| !w.iter().any(|y| y.id() == x.id())).collect();
        w.extend(more);
        w.sort_by_key(|x| x.id());
        w
    };
    // (side by side: each waits for its own process at rest to end, as long as the conversation's)
    let moved: Vec<Value> = futures_util::future::join_all(workers.iter().map(|w| { let n = n.clone(); async move { json!({ "id": w.id(), "switched": switch(w, n, tui_open).await.word() }) } })).await;
    // (the record in its list form: the queue as its summaries)
    let mut v = serde_json::to_value(s.list_info()).map_err(anyhow::Error::from)?;
    v["switched"] = json!(switched.word());
    v["workers"] = json!(moved);
    Ok(v)
}

/// A process of `s` is about to start (session.rs `spawn`, one start at a time): the switch that waits for it is taken first —
/// the process starts on the new sign-in. A worker in its chat's way with none of its own takes the one its chat waits for (not
/// from the chat: the chat's own start takes it): one whose record was made while its chat's switch was being ordered — between
/// the read of the chat's way and its record — begins where the chat goes on.
pub(crate) fn before_start(s: &Arc<Session>) {
    if let Some(n) = take(s) { apply(s, &n); return }
    if let Some(n) = chats_for(s) { apply(s, &n); }
}

/// The owner opens conversation `s` in the terminal (main.rs `session_tui`, its process stopped first): the terminal is a start of
/// its own — the switch that waits for it is taken first, one start at a time, and the terminal runs on the new sign-in.
pub(crate) async fn for_terminal(s: &Arc<Session>) { let _one = s.start_lock().lock().await; if !s.alive() { before_start(s); } }

/// The switch that waits for the chat of worker `s`, which goes in its way (`entry: chat`, on the chat's engine) and is not on it.
fn chats_for(s: &Session) -> Option<Next> {
    let (by, agent) = { let m = s.meta.lock().unwrap(); let t = m.bot.as_ref().filter(|b| b.is_worker() && b.entry.as_deref() == Some("chat"))?; (t.by.clone()?, m.agent.clone()) };
    let chat = crate::botpause::manager_of(&s.user_home())?.get(&by)?;
    if chat.meta.lock().unwrap().agent != agent { return None }
    let n = pending(&chat)?;
    let on = same(&s.meta.lock().unwrap(), &n);
    (!on).then_some(n)
}

/// The core has reassigned `s` with a start (session.rs `Manager::create` with `reassign`): by the owner's hand (`by_limit`
/// false: `…/account` of the core) it is the owner's newer word for this conversation — the bot's new sign-in that waited is
/// dropped; the core's move at a limit (its word `by_limit`, the request repeated or not — under the core's spending stop it is
/// not; a core of before says it by `retry_last` alone) is not — the owner's choice is the newer, and the start takes it.
pub(crate) fn reassigned(s: &Session, by_limit: bool) {
    if let Some(m) = TAKEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.remove(s.dir()); }
    if !by_limit { let _ = take(s); }
}

/// The chat of `s` has changed its engine (bots.rs `engine_moved`): a new sign-in that waited for it was the former engine's, and so was
/// one the bot was to be told of (`TOLD`) — both go. The core's move at a limit of the former engine that comes after has nothing to move,
/// as after the owner's new sign-in (`moved_by_owner`): the account it brings is that engine's.
pub(crate) fn engine_moved(s: &Session) {
    let _ = take(s);
    { let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner()); let _ = std::fs::remove_file(s.dir().join(TOLD)); }
    TAKEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(s.dir().clone(), now_ms());
}

/// The limits' marks the owner's new sign-in took off (`apply`), by the directory of the conversation: when.
static TAKEN: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

/// The core's move at a limit of `s` comes after the owner's new sign-in took its mark off (`apply`; the core stopped it before
/// the switch, or the switch came between its look and the move): nothing to move — the conversation stays where the owner put it
/// (session.rs `Manager::create` refuses, `ByOwner`). One whose record has a mark again (a limit of the new sign-in) is moved.
pub(crate) fn moved_by_owner(s: &Session) -> bool {
    s.meta.lock().unwrap().limit_hit.is_none() && TAKEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.contains_key(s.dir()))
}

/// The refusal of a reassignment for another engine than the chat is on (`Next::fits`): nothing is changed, and nothing stopped. The core
/// reads it as nothing to move (cloudd failover.rs `NOTHING_TO_MOVE`).
pub(crate) const OTHER_ENGINE: crate::i18n::Text = text!("the chat is already on another engine — nothing to move");
/// … as an error of a reassignment that starts the chat (session.rs `Manager::create`).
#[derive(Debug)]
pub(crate) struct OtherEngine;
impl std::fmt::Display for OtherEngine { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(OTHER_ENGINE.now()) } }
impl std::error::Error for OtherEngine {}

/// The refusal of a core's move at a limit the owner's new sign-in took off (`moved_by_owner`): the core reads it as nothing to
/// move (cloudd failover.rs `NOTHING_TO_MOVE`) — no notice of a switch, a short note in the conversation.
#[derive(Debug)]
pub(crate) struct ByOwner;
impl std::fmt::Display for ByOwner { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(t!("the sign-in was already changed by the owner — nothing to move")) } }
impl std::error::Error for ByOwner {}

/// Whether the running process of `s`, between turns, is to start anew on the switch that waits for it before its next message
/// (session.rs `prompt_now`): one whose engine brings the conversation back whole — the start takes the switch first —, between
/// its turns as the rule of rest has it but for its queue (bots.rs `between_turns`): not while a background task of its runs —
/// it would die with the process: the message goes to the process it has, and the clock writes the sign-in once the task is
/// over and the conversation at rest (`tick`) —, nor while it owes an answer, nor in the owner's terminal.
pub(crate) fn due(s: &Session) -> bool { pending(s).is_some() && bots::resumes_whole(s) && bots::between_turns(s, &bots::in_terminal, now_ms()) }

/// The record a new worker of chat `chat` copies its way in from (bots.rs `start_worker`, `worker_opts`, under the lock of the
/// starts, right before its record is made): the chat's own — or, while the owner's new sign-in waits for the end of the chat's
/// turn, that one: a worker started in that turn begins where the chat goes on.
pub(crate) fn signed_in(chat: &Session, mut cm: Meta) -> Meta {
    if let Some(n) = pending(chat) { cm.account = n.account; cm.env = n.env; cm.unset = n.unset; }
    cm
}

/// The owner has let the terminal of conversation `id` go (bots.rs `terminal_released`): the switch that waited for it is
/// written now, one start at a time — a start that comes first takes it itself.
pub(crate) fn terminal_released(mgr: &Manager, id: &str) {
    let Some(s) = mgr.get(id) else { return };
    if pending(&s).is_none() { return }
    tokio::spawn(async move { let _one = s.start_lock().lock().await; if !s.alive() { if let Some(n) = take(&s) { apply(&s, &n); } } });
}

/// One tick of the clock (bots.rs `tick`): a switch that waits and can go now goes — a conversation without a process (its
/// turn ended and its process with it, the terminal closed while the adapter was down), one at rest whose turn it waited for
/// (stopped as the rule of rest stops one, the switch written after its end). Not while a start is under way (it takes the
/// switch itself), nor while the owner holds the terminal.
pub(crate) async fn tick(mgr: &Arc<Manager>, tui_open: &TuiCheck, now: u64) {
    for s in mgr.all() {
        let Some(n) = pending(&s) else { continue };
        if tui_open(&s.id()) { continue }
        let Ok(one) = s.start_lock().try_lock() else { continue };
        if !s.alive() {
            if let Some(n) = take(&s) { apply(&s, &n); }
            drop(one);
            after(&s, tui_open);
            continue
        }
        if n.why != "turn" || s.stopping() || !bots::resumes_whole(&s) || !quiet(&s, tui_open, now) || !stop_at_rest(&s, tui_open, now) { continue }
        drop(one);
        let (s, tui) = (s.clone(), tui_open.clone());
        tokio::spawn(async move {
            let one = s.start_lock().lock().await;
            if s.wait_exit(EXIT_WAIT).await { if let Some(n) = take(&s) { apply(&s, &n); } }
            drop(one);
            after(&s, &tui);
        });
    }
}

/// What the bot is told of `s` once: from the sign-in it was on when it was told last — a switch not told yet keeps its `from` —
/// to `to`; nothing when it is back where it was. One file at a time with the marks (`WRITE`).
fn tell(s: &Session, from: Option<String>, to: Option<String>) {
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let path = s.dir().join(TOLD);
    let from = told_of(s).map(|(f, _)| f).unwrap_or(from);
    let wrote = if from == to { match std::fs::remove_file(&path) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) } } else { write_apart(&path, json!({ "v": 1, "from": from, "to": to }).to_string().as_bytes()) };
    if let Err(e) = wrote { tracing::warn!("session {}: {TOLD} was not written: {e}", s.id().chars().take(8).collect::<String>()); }
}

/// What the bot is to be told of `s` (`TOLD`): a plain file of its shape, or nothing.
fn told_of(s: &Session) -> Option<(Option<String>, Option<String>)> {
    let v: Value = read_plain(&s.dir().join(TOLD), FILE_MAX).ok().flatten().and_then(|b| serde_json::from_slice(&b).ok())?;
    if v.get("v").and_then(|x| x.as_u64()) != Some(1) { return None }
    // (an account's id as the records name one: a plain word — the file is the workspace's)
    let plain = |a: &&str| !a.is_empty() && a.len() <= 120 && !a.contains("..") && a.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    let way = |k: &str| v.get(k).and_then(|a| a.as_str()).filter(plain).map(str::to_string);
    Some((way("from"), way("to")))
}

/// The note of the next message handed to a conversation of the bot whose sign-in the owner changed (botitems.rs `note_of`):
/// where it goes on now — and what it says, for `told_given` once the message has gone. None — nothing to tell.
pub(crate) fn note_line(s: &Session) -> Option<(String, Value)> {
    let (from, to) = told_of(s)?;
    let way = |a: &Option<String>| a.as_ref().map(|a| format!("account {a}")).unwrap_or_else(|| "the project's gate".into());
    // (its start has looked for the engine's own record of the conversation: one that was not found, or not brought, is owed as a retelling —
    // session.rs `record_told`; and so it is, whatever the sign-in, while an engine the chat has gone to or come back to has not answered yet)
    let owed = s.meta.lock().unwrap().engine.as_ref().and_then(|e| e.owed.as_ref()).map(|o| o.why.clone());
    let kept = match owed.as_deref() {
        None => "from this turn, and nothing of it is lost",
        Some("engine") => "from this turn; you have taken this chat over from another engine, so what was said before is retold to you",
        Some("back") => "from this turn; what was said while another engine was in your place is retold to you",
        Some(_) => "from this turn; the engine's own record of it could not be brought along, so what was said before is retold to you",
    };
    Some((format!("{NOTE_HEAD}\nthe owner has moved you to another sign-in ({} → {}): this conversation goes on there {kept}; a usage limit of the former sign-in holds you no more.\n>>>", way(&from), way(&to)), json!([from, to])))
}

/// The message that carried note `told` of `s` (`note_line`) has gone to its engine (botitems.rs `note_given`): the bot is told,
/// and the file goes — unless a newer switch has written another meanwhile.
pub(crate) fn told_given(s: &Session, told: &Value) {
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    if told_of(s).is_some_and(|(f, t)| json!([f, t]) == *told) { let _ = std::fs::remove_file(s.dir().join(TOLD)); }
}

/// What this process keeps in memory of the switches of a home forgotten, as a restart of the adapter forgets it (tests).
#[cfg(test)]
pub(crate) fn forget(uh: &std::path::Path) {
    if let Some(m) = NEXT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.retain(|k, _| !k.starts_with(uh)); }
    if let Some(m) = TAKEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.retain(|k, _| !k.starts_with(uh)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botlimit::{held, Reason};
    use crate::botmem::tests::{settings, tmp};
    use crate::bots::Ctx;
    use crate::session::Status;
    use std::path::Path;

    const ID: &str = "a1b2c3d4e5f6";
    /// the bot's common chat (the settings of `botmem::tests::settings` name it) and a conversation opened next to it; workers
    /// the chat started (ids no other test uses: the signals are kept by the worker's id for the whole process) — two that go in
    /// its way, one on another engine —; the owner's own conversation
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const SECOND: &str = "c0000000-0000-4000-8000-0000000000c2";
    const W1: &str = "5e000000-0000-4000-8000-00000000a0e1";
    const W2: &str = "5e000000-0000-4000-8000-00000000a0e2";
    const W3: &str = "5e000000-0000-4000-8000-00000000a0e3";
    const OWN: &str = "5e000000-0000-4000-8000-00000000a0f1";
    /// The sign-in the conversations run on, and the one the owner moves the bot to (the core's environment of each).
    const OLD: &str = "claude-1a2b";
    const NEW: &str = "claude-9z9z";
    fn env_of(a: &str) -> HashMap<String, String> { HashMap::from([("CLAUDE_CONFIG_DIR".to_string(), format!("/home/coder/.cloudos/accounts/{a}"))]) }
    fn unset() -> Vec<String> { vec!["ANTHROPIC_BASE_URL".into(), "ANTHROPIC_AUTH_TOKEN".into()] }

    fn opened(ids: &[&str]) -> Value { ids.iter().map(|id| json!({ "session": id, "kind": "chat", "created_at": 1_790_000_100u64 })).collect() }
    fn base() -> Value { json!({ "threads": opened(&[SECOND]), "max_threads": 4, "mode": "full", "max_workers": 4, "budget_day_usd": 0, "budget_task_usd": 0, "worker_engines": ["claude", "codex"], "access": { "conversations": "all", "write": true } }) }
    /// A workspace of one bot on the disk, nothing running: its chat and a conversation next to it, its workers — `W1` and `W3`
    /// on the chat's engine in its way, `W2` on Codex in the workspace's —, and a conversation of the owner's own; each on the
    /// sign-in `OLD` (`W2` through the gate). `second` — the engine of the conversation next to the chat.
    fn workspace_with(root: &Path, second: &str) -> Arc<Manager> {
        let sessions = root.join(".cloudos/agentd/sessions");
        let cwd = root.join("orbit");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(root.join(".agentverse/bots/pilot")).unwrap();
        let chat = json!({ "id": ID, "kind": "chat" });
        let worker = |task: &str, entry: &str| json!({ "id": ID, "kind": "worker", "by": CHAT, "task": task, "entry": entry });
        let on = |a: &str| (json!(a), json!(env_of(a)), json!(unset()));
        let gate = (Value::Null, json!({}), json!([]));
        for (id, agent, (account, env, unset), bot) in [(CHAT, "claude", on(OLD), chat.clone()), (SECOND, second, on(OLD), chat), (W1, "claude", on(OLD), worker("docs", "chat")), (W2, "codex", gate, worker("tests", "workspace")), (W3, "claude", on(OLD), worker("bench", "chat")), (OWN, "claude", on(OLD), Value::Null)] {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": agent, "cwd": cwd, "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot, "account": account, "env": env, "unset": unset }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        settings(root, base());
        opened_anew(root)
    }
    fn workspace(root: &Path) -> Arc<Manager> { workspace_with(root, "claude") }
    /// The workspace opened on the disk — what a restart of agentd does: what this process keeps in memory of the switches, the
    /// pauses, the verdicts and the gate of the home is forgotten.
    fn opened_anew(root: &Path) -> Arc<Manager> {
        forget(root);
        crate::botpause::forget(root);
        crate::botspend::forget(root);
        bots::forget_turns(root, ID);
        let mgr = Arc::new(Manager::open(root.join(".cloudos/agentd/sessions")).unwrap());
        mgr.set_user_home(root);
        crate::botpause::register(&mgr);
        mgr
    }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap() }
    fn none() -> TuiCheck { Arc::new(|_: &str| false) }
    fn ctx(root: &Path, mgr: &Arc<Manager>) -> Ctx { Ctx { mgr: mgr.clone(), home: root.to_path_buf(), tui_open: none() } }
    fn eventually(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("not in 30 s: {what}"); }
    fn pause() { std::thread::sleep(std::time::Duration::from_millis(200)); }
    fn journal(s: &Session) -> Vec<Value> { std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect() }
    /// What the engine of `s` was handed, by its first words, in order.
    fn sent(s: &Session) -> Vec<String> { journal(s).into_iter().filter(|e| e["kind"] == "user").map(|e| e["content"][0]["text"].as_str().unwrap_or("").to_string()).collect() }
    fn notes(s: &Session) -> Vec<Value> { journal(s).into_iter().filter(|e| e["subtype"] == "agent_note").map(|e| e["data"].clone()).collect() }
    /// The accounts the processes of `s` were started on, in order (the start's event says it).
    fn starts_on(s: &Session) -> Vec<Value> { journal(s).into_iter().filter(|e| e["kind"] == "spawn").map(|e| e["account"].clone()).collect() }
    fn record(s: &Session) -> Value { serde_json::to_value(s.info()).unwrap() }
    fn way(s: &Session) -> (Option<String>, HashMap<String, String>, Vec<String>) { let m = s.meta.lock().unwrap(); (m.account.clone(), m.env.clone(), m.unset.clone()) }
    fn text(t: &str) -> Value { json!([{ "type": "text", "text": t }]) }
    fn file(s: &Session) -> Value { std::fs::read_to_string(s.dir().join(FILE)).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(Value::Null) }
    /// The conversation runs on a stand-in for its engine (`cat`), at rest. The resume names its directory: the process of the
    /// tests may have no home of its own (fs.rs `resolve_paths`).
    fn up(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, root: &Path, id: &str) -> Arc<Session> {
        let s = mgr.get(id).unwrap();
        s.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(id.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() })).unwrap();
        assert!(s.alive());
        s
    }
    fn down(rt: &tokio::runtime::Runtime, all: &[&Arc<Session>]) { for s in all { rt.block_on(async { let _ = s.stop(); assert!(s.wait_exit(std::time::Duration::from_secs(7)).await, "the stand-in did not go"); }); } }
    fn end_turn(rt: &tokio::runtime::Runtime, s: &Arc<Session>) { rt.block_on(s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 0.0 }))); }
    /// The limit cuts the turn of `s`, as Claude Code says it.
    fn cut(rt: &tokio::runtime::Runtime, s: &Arc<Session>) {
        let resets = now_ms() / 1000 + 2 * 3600;
        rt.block_on(s.on_message(json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets } })));
        rt.block_on(s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "Claude AI usage limit reached", "num_turns": 1, "total_cost_usd": 0.0 })));
    }
    fn worker_done(worker: &str, by: &str) -> bots::Signal { bots::Signal { worker: worker.into(), by: by.into(), title: "docs".into(), what: bots::What::Done, text: "ready".into(), key: format!("ev:{worker}:{}", uuid::Uuid::new_v4()) } }
    /// The core's reassignment that starts nothing, to sign-in `account` (None — the gate) with its environment.
    fn to(id: &str, account: Option<&str>, note: Option<&str>) -> CreateOpts {
        CreateOpts { resume: Some(id.into()), reassign: true, spawn: Some(false), account: account.map(str::to_string), env: account.map(env_of).unwrap_or_default(), unset: if account.is_some() { unset() } else { Vec::new() }, note: note.map(str::to_string), ..Default::default() }
    }
    fn route(rt: &tokio::runtime::Runtime, mgr: &Arc<Manager>, opts: CreateOpts, tui: &TuiCheck) -> Value {
        match rt.block_on(create_route(mgr, opts, tui)) { Ok(v) => v, Err(e) => { use axum::response::IntoResponse; panic!("refused: {}", e.into_response().status()) } }
    }

    /// At rest: the record of a conversation takes the new sign-in at once — a process at rest is stopped, as the rule of rest
    /// stops one (the conversation is asleep), and one without a process is not started for it —; a worker the chat started on
    /// its engine in its way follows it and stays one that goes in the chat's way, a worker on another engine and the owner's
    /// own conversation are not touched; the feed says it by its fields. The next start runs on the new sign-in, and the bot is
    /// told at its next turn, once. The same sign-in again changes nothing and stops nothing.
    #[test]
    fn at_rest_the_record_takes_the_new_sign_in_and_the_next_start_runs_on_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let answer = route(&rt, &mgr, to(CHAT, Some(NEW), Some("sign-in: Work Claude → Personal Claude")), &none());
        assert_eq!((answer["id"].as_str(), answer["switched"].as_str(), answer["workers"].clone()), (Some(CHAT), Some("now"), json!([{ "id": W1, "switched": "now" }, { "id": W3, "switched": "now" }])), "{answer}");
        assert!(answer.get("account_next").is_none() && answer["account"] == NEW, "{answer}");
        assert!(!chat.alive() && chat.asleep(), "its process at rest stopped, the conversation asleep");
        assert_eq!(way(&chat), (Some(NEW.to_string()), env_of(NEW), unset()));
        assert_eq!(notes(&chat).last().cloned(), Some(json!({ "message": "sign-in: Work Claude → Personal Claude", "account": { "from": OLD, "to": NEW } })));
        assert_eq!(file(&chat), Value::Null, "nothing waits");
        // the workers in the chat's way follow it, and go in its way still; the one on Codex and the owner's own: as they were
        for w in [W1, W3] {
            let w = mgr.get(w).unwrap();
            assert_eq!((way(&w).0, w.meta.lock().unwrap().bot.as_ref().and_then(|b| b.entry.clone())), (Some(NEW.to_string()), Some("chat".to_string())));
        }
        assert_eq!(way(&mgr.get(W2).unwrap()), (None, HashMap::new(), Vec::new()));
        assert_eq!(way(&mgr.get(OWN).unwrap()).0.as_deref(), Some(OLD));
        // a conversation without a process: the record, and no start; the feed's words of their own without the core's note
        let second = mgr.get(SECOND).unwrap();
        let answer = route(&rt, &mgr, to(SECOND, None, None), &none());
        assert_eq!((answer["switched"].as_str(), second.alive(), second.starts()), (Some("now"), false, 0));
        assert_eq!(way(&second), (None, HashMap::new(), Vec::new()), "the gate: no account, no environment");
        assert_eq!(notes(&second).last().cloned(), Some(json!({ "message": format!("sign-in: {OLD} → project gate"), "account": { "from": OLD, "to": null } })));
        // the next start runs on the new sign-in: a worker's event starts the chat asleep, and its turn carries the note, once
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W1, CHAT)));
        eventually("the event goes", || sent(&chat).len() == 1);
        assert_eq!(starts_on(&chat), [json!(OLD), json!(NEW)]);
        let user = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap();
        assert!(user["note"].as_str().is_some_and(|n| n.contains(&format!("{NOTE_HEAD}\nthe owner has moved you to another sign-in (account {OLD} → account {NEW}): this conversation goes on there from this turn, and nothing of it is lost; a usage limit of the former sign-in holds you no more.\n>>>"))), "{user}");
        end_turn(&rt, &chat);
        rt.block_on(chat.prompt_as(text("and add the charts"), Value::Null)).unwrap();
        assert!(journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap().get("note").is_none_or(|n| !n.as_str().unwrap_or("").contains("another sign-in")), "told once");
        end_turn(&rt, &chat);
        // the same sign-in again: nothing changes, nothing is stopped
        let answer = route(&rt, &mgr, to(CHAT, Some(NEW), None), &none());
        assert_eq!((answer["switched"].as_str(), chat.alive(), starts_on(&chat).len()), (Some("same"), true, 2));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The bot is told that nothing of the conversation is lost only when its engine has it all: one whose own record was not found under the new
    /// sign-in, or could not be brought there, is owed a retelling (session.rs `record_told`), and the note says so instead.
    #[test]
    fn the_note_of_a_new_sign_in_does_not_promise_what_was_lost() {
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        tell(&chat, Some(OLD.into()), Some(NEW.into()));
        let told = |s: &Session| note_line(s).unwrap().0;
        assert!(told(&chat).contains("this conversation goes on there from this turn, and nothing of it is lost; a usage limit"));
        for why in ["lost", "account"] {
            chat.owe(why, None, None);
            let t = told(&chat);
            assert!(!t.contains("nothing of it is lost") && t.contains("goes on there from this turn; the engine's own record of it could not be brought along, so what was said before is retold to you; a usage limit of the former sign-in holds you no more."), "{t}");
        }
        // … nor blames the engine's record where it has nothing to do with it: a chat that has just come to the engine, or back to it
        for (why, words) in [("engine", "you have taken this chat over from another engine, so what was said before is retold to you"), ("back", "what was said while another engine was in your place is retold to you")] {
            chat.owe(why, Some("claude"), None);
            let t = told(&chat);
            assert!(t.contains(&format!("goes on there from this turn; {words}; a usage limit of the former sign-in holds you no more.")) && !t.contains("record"), "{t}");
        }
        chat.engines_with(|e| e.owed = None);
        assert!(told(&chat).contains("nothing of it is lost"), "told, and accepted");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// In a turn the switch waits for its end: the turn is not cut, the record says what comes (`account_next`), and the file
    /// next to it keeps it. The next message the conversation is handed starts its process anew on the new sign-in first; one
    /// with nothing more to do is stopped by the clock once at rest, and its record written.
    #[test]
    fn in_a_turn_the_switch_waits_for_its_end_and_the_turn_is_not_cut() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        let second = up(&rt, &mgr, &root, SECOND);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        rt.block_on(second.prompt_as(text("check the links"), Value::Null)).unwrap();
        assert_eq!((chat.status(), second.status()), (Status::Working, Status::Working));
        for s in [&chat, &second] {
            let answer = route(&rt, &mgr, to(&s.id(), Some(NEW), None), &none());
            assert_eq!(answer["switched"].as_str(), Some("turn"));
            let r = record(s);
            assert_eq!((r["account"].as_str(), r["account_next"]["account"].as_str(), r["account_next"]["why"].as_str(), r["account_next"].get("env")), (Some(OLD), Some(NEW), Some("turn"), None), "{r}");
            assert!(r["account_next"]["at"].as_u64().is_some_and(|at| at <= now_ms()));
            assert_eq!((s.alive(), s.status(), file(s)["v"].as_u64(), file(s)["env"].clone()), (true, Status::Working, Some(1), json!(env_of(NEW))), "the turn goes on; the file keeps the environment");
        }
        // the chat: the owner's message queued meanwhile goes after the turn — to a process started anew on the new sign-in
        chat.queue_push(text("and add the charts"));
        end_turn(&rt, &chat);
        eventually("the queued message goes", || sent(&chat).len() == 2);
        assert_eq!((sent(&chat), starts_on(&chat)), (vec!["put the report together".to_string(), "and add the charts".to_string()], vec![json!(OLD), json!(NEW)]));
        assert_eq!((way(&chat).0.as_deref(), record(&chat).get("account_next"), file(&chat)), (Some(NEW), None, Value::Null));
        assert_eq!(notes(&chat).iter().filter(|n| n.get("account").is_some()).count(), 1, "said once");
        // the conversation next to it ends its turn with nothing more: the clock stops it at rest and writes the record
        end_turn(&rt, &second);
        assert_eq!(way(&second).0.as_deref(), Some(OLD), "not before the clock");
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the clock writes it", || way(&second).0.as_deref() == Some(NEW));
        assert!(!second.alive() && second.asleep() && record(&second).get("account_next").is_none());
        assert_eq!(sent(&second), ["check the links"], "nothing more was handed");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's terminal is not touched: the switch of a conversation the owner holds there waits for it to close — the
    /// record says so —, then the record takes it, and what waited in the queue goes on the new sign-in.
    #[test]
    fn the_owners_terminal_is_not_touched_and_the_switch_follows_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        let held: TuiCheck = Arc::new(|id: &str| id == CHAT);
        let answer = route(&rt, &mgr, to(CHAT, Some(NEW), None), &held);
        assert_eq!((answer["switched"].as_str(), answer["account_next"]["why"].as_str(), answer["account"].as_str()), (Some("terminal"), Some("terminal"), Some(OLD)));
        // the clock leaves it while the terminal is open
        rt.block_on(bots::tick(&mgr, &held, now_ms()));
        pause();
        assert_eq!(way(&chat).0.as_deref(), Some(OLD));
        // the terminal closes: the record takes it, nothing is started for it
        rt.block_on(async { bots::terminal_released(&mgr, CHAT, &|_: &str| false) });
        eventually("the record takes it", || way(&chat).0.as_deref() == Some(NEW));
        assert!(record(&chat).get("account_next").is_none() && starts_on(&chat).is_empty());
        // the owner's message then goes on the new sign-in
        chat.queue_push(text("what about the report?"));
        rt.block_on(async { bots::kick(&chat, &|_: &str| false) });
        eventually("the message goes", || sent(&chat).len() == 1);
        assert_eq!(starts_on(&chat), [json!(NEW)]);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The pause of the limit at a switch: the conversation the limit of its own account cut goes on at once on the new sign-in —
    /// the request it cut, once —, a conversation held by that mark of another one on the former account is held no more; the
    /// owner's pause and the core's stop hold it as before, and once they let go the continuation goes, once.
    #[test]
    fn the_pause_of_the_limit_goes_on_at_once_on_the_new_sign_in_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        cut(&rt, &chat);
        assert_eq!((held(&chat).map(|h| h.reason), chat.queue_len()), (Some(Reason::Limit), 1), "paused, the request at the head");
        // the conversation next to it on the same account is held by that mark: its event waits
        let second = mgr.get(SECOND).unwrap();
        second.set_stand_in(Some(("cat >/dev/null", 0)));
        rt.block_on(bots::deliver(&mgr, &none(), worker_done(W2, SECOND)));
        pause();
        assert!(held(&second).is_some_and(|h| h.reason == Reason::Limit) && !second.alive(), "held by another's mark");
        // moved to the new sign-in: that mark holds it no more — its event goes there
        assert_eq!(route(&rt, &mgr, to(SECOND, Some(NEW), None), &none())["switched"].as_str(), Some("now"));
        assert_eq!(held(&second), None);
        eventually("its event goes", || sent(&second).len() == 1);
        assert_eq!(starts_on(&second), [json!(NEW)]);
        // the chat: its own pause is over with the switch, and the request it cut goes on the new sign-in at once — once
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("now"));
        eventually("the request again", || sent(&chat).len() == 2);
        assert_eq!((sent(&chat), starts_on(&chat)), (vec!["put the report together".to_string(); 2], vec![json!(OLD), json!(NEW)]));
        let r = record(&chat);
        assert!(r.get("limit_hit").is_none() && r.get("waits_for").is_none() && r.get("limit_until").is_none(), "{r}");
        end_turn(&rt, &chat);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        pause();
        assert_eq!((sent(&chat).len(), chat.queue_len()), (2, 0), "once");
        assert_eq!(std::fs::read_to_string(chat.dir().join("limit-chain.json")).ok(), None, "the chain is over");
        // the owner's pause holds the continuation after a switch; lifted, it goes — once
        let written = |more: Value| { let mut v = base(); for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); } settings(&root, v); rt.block_on(async { bots::file_written(&bots::settings_path(&root, ID)) }); };
        written(json!({ "paused": { "by": "owner", "at": now_ms() } }));
        rt.block_on(chat.prompt_as(text("and the digest as well"), Value::Null)).unwrap();
        cut(&rt, &chat);
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(OLD), None), &none())["switched"].as_str(), Some("now"));
        pause();
        assert_eq!((held(&chat).map(|h| h.reason), sent(&chat).len(), way(&chat).0.as_deref()), (Some(Reason::Paused), 3, Some(OLD)), "the pause holds it");
        written(json!({}));
        eventually("lifted: the request again", || sent(&chat).len() == 4);
        assert_eq!(sent(&chat)[3], "and the digest as well");
        end_turn(&rt, &chat);
        // … and so does the core's stop
        rt.block_on(chat.prompt_as(text("and the charts"), Value::Null)).unwrap();
        cut(&rt, &chat);
        written(json!({ "host_limit": { "stop": true, "reason": "workspace", "left": 0.0, "at": now_ms() } }));
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("now"));
        pause();
        assert_eq!((held(&chat).map(|h| h.reason), sent(&chat).len()), (Some(Reason::HostLimit), 5), "the stop holds it");
        written(json!({ "host_limit": { "stop": false, "reason": "workspace", "left": 3.0, "at": now_ms() } }));
        eventually("lifted: the request again", || sent(&chat).len() == 6);
        end_turn(&rt, &chat);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        pause();
        assert_eq!((sent(&chat).len(), chat.queue_len()), (6, 0), "once each");
        down(&rt, &[&chat, &second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Workers: a worker in its turn follows the chat after it, its turn not cut; one the limit of the former account stopped
    /// goes on at the next tick on the new sign-in, the request it cut; one started while the chat's switch waits begins on
    /// the new sign-in.
    #[test]
    fn a_worker_follows_its_chat_and_goes_on_after_its_limit() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let from_bot = json!({ "from_bot": { "id": ID, "name": "Pilot" } });
        // the chat in a turn; its workers on its engine in its way, one at work, one the limit of the account stops
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        let w1 = up(&rt, &mgr, &root, W1);
        rt.block_on(w1.prompt_as(text("Task from the bot \"Pilot\": docs"), from_bot.clone())).unwrap();
        let w3 = up(&rt, &mgr, &root, W3);
        rt.block_on(w3.prompt_as(text("Task from the bot \"Pilot\": bench"), from_bot.clone())).unwrap();
        cut(&rt, &w3);
        eventually("the limit stops the worker", || !w3.alive());
        assert_eq!(chat.status(), Status::Working);
        let answer = route(&rt, &mgr, to(CHAT, Some(NEW), None), &none());
        assert_eq!((answer["switched"].as_str(), answer["workers"].clone()), (Some("turn"), json!([{ "id": W1, "switched": "turn" }, { "id": W3, "switched": "now" }])), "{answer}");
        assert_eq!((w1.status(), way(&w1).0.as_deref(), record(&w1)["account_next"]["why"].as_str()), (Status::Working, Some(OLD), Some("turn")), "its turn goes on");
        // a worker the chat starts in its turn: on the new sign-in
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let started = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" }))).unwrap();
        let fresh = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        assert_eq!((way(&fresh).0.as_deref(), starts_on(&fresh)), (Some(NEW), vec![json!(NEW)]));
        // the worker the limit stopped goes on at the next tick, on the new sign-in, with the request it cut
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the worker goes on", || sent(&w3).len() == 2);
        assert_eq!((sent(&w3)[1].as_str(), starts_on(&w3)), ("Task from the bot \"Pilot\": bench", vec![json!(OLD), json!(NEW)]));
        // the worker in its turn: it ends, the worker stops with nothing more to do, the clock writes its record
        end_turn(&rt, &w1);
        eventually("it stops after its turn", || !w1.alive());
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("its record", || way(&w1).0.as_deref() == Some(NEW));
        assert_eq!(w1.meta.lock().unwrap().bot.as_ref().and_then(|b| b.entry.clone()).as_deref(), Some("chat"));
        down(&rt, &[&chat, &w3, &fresh]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A switch that waits outlives a restart of the adapter: the file next to the record keeps it, the record says it, and the
    /// first start takes it.
    #[test]
    fn a_switch_that_waits_outlives_a_restart_of_the_adapter() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        // the adapter goes in the middle of the turn (its processes with it), and starts again
        chat.kill_now();
        assert!(rt.block_on(chat.wait_exit(std::time::Duration::from_secs(7))));
        let mgr = opened_anew(&root);
        let chat = mgr.get(CHAT).unwrap();
        assert_eq!((way(&chat).0.as_deref(), record(&chat)["account_next"]["account"].as_str()), (Some(OLD), Some(NEW)));
        let chat = up(&rt, &mgr, &root, CHAT);
        assert_eq!((way(&chat), starts_on(&chat).last().cloned(), record(&chat).get("account_next")), ((Some(NEW.to_string()), env_of(NEW), unset()), Some(json!(NEW)), None));
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The core's reassignment with a start while the bot's new sign-in waits: by the owner's hand (`…/account`) it is the newer
    /// word for the conversation — the one that waited is dropped; the core's move at a limit (`retry_last`) is not — its start takes
    /// the owner's choice, and the request it repeats goes there.
    #[test]
    fn a_reassignment_by_hand_is_the_newer_word_and_a_move_at_a_limit_is_not() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        const HAND: &str = "claude-d0d0";
        // by the owner's hand; the core's move at a limit, its request repeated; the same under the core's spending stop (no request
        // repeated); a move of a core of before (no `by_limit`: `retry_last` says it)
        for (retry_last, by_limit, want) in [(false, false, HAND), (true, true, NEW), (false, true, NEW), (true, false, NEW)] {
            let chat = up(&rt, &mgr, &root, CHAT);
            rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
            assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
            // the core stops it, then starts it again reassigned (as cloudd failover.rs `reassign_session_account`)
            down(&rt, &[&chat]);
            rt.block_on(mgr.create(CreateOpts { resume: Some(CHAT.into()), reassign: true, account: Some(HAND.into()), env: env_of(HAND), retry_last, by_limit, ..Default::default() })).unwrap();
            assert_eq!((way(&chat).0.as_deref(), starts_on(&chat).last().cloned(), record(&chat).get("account_next")), (Some(want), Some(json!(want)), None), "retry_last {retry_last}, by_limit {by_limit}");
            down(&rt, &[&chat]);
            // (back where it was for the next round)
            { let mut m = chat.meta.lock().unwrap(); m.account = Some(OLD.into()); m.env = env_of(OLD); }
            chat.save_meta();
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The route refuses what is no switch without a start, of a bot's conversation; a conversation whose engine cannot bring
    /// it back keeps its process at rest and switches at its end; the mark next to the record reads only as a plain file of its
    /// shape; the health says the adapter switches.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_route_the_engine_that_cannot_resume_and_the_mark_as_it_reads() {
        let root = tmp();
        let mgr = workspace_with(&root, "pi");
        let go = |o: CreateOpts| { let mgr = mgr.clone(); async move { use axum::response::IntoResponse; match create_route(&mgr, o, &none()).await { Ok(v) => (200, v), Err(e) => { let r = e.into_response(); let st = r.status().as_u16(); (st, serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap()).unwrap()) } } } };
        let words = |v: &Value| v["error"].as_str().unwrap_or("").to_string();
        let (st, v) = go(CreateOpts { resume: None, ..to(CHAT, Some(NEW), None) }).await;
        assert_eq!((st, words(&v)), (400, "moving to a new sign-in without a start is for a recorded chat: resume is needed".to_string()));
        assert_eq!(go(to("c0000000-0000-4000-8000-00000000dead", Some(NEW), None)).await.0, 404);
        let (st, v) = go(CreateOpts { reassign: false, ..to(CHAT, Some(NEW), None) }).await;
        assert_eq!((st, words(&v)), (400, "moving to a new sign-in without a start is reassign without repeating the request (retry_last)".to_string()));
        assert_eq!(go(CreateOpts { retry_last: true, ..to(CHAT, Some(NEW), None) }).await.0, 400);
        for id in [W1, OWN] {
            let (st, v) = go(to(id, Some(NEW), None)).await;
            assert_eq!((st, words(&v)), (400, "moving to a new sign-in without a start is for a bot's chats only: a worker follows its chat".to_string()), "{id}");
        }
        assert_eq!(way(&mgr.get(CHAT).unwrap()).0.as_deref(), Some(OLD), "nothing changed by a refusal");
        // the adapter's route: `spawn: false` is the switch, without it a resume starts the conversation as always
        let st = Arc::new(crate::AppState { ptys: Default::default(), sessions: mgr.clone(), token: None, started: std::time::Instant::now(), engines_cache: Default::default(), engines_flight: Default::default(), browser: Default::default(), mcp_bridges: crate::mcpbridge::hub() });
        let app: axum::Router = axum::Router::new().route("/v1/sessions", axum::routing::post(crate::session_create)).with_state(st.clone());
        let chat = mgr.get(CHAT).unwrap();
        chat.set_stand_in(Some(("cat >/dev/null", 0)));
        let (code, v) = crate::botmem::tests::ask(&app, "POST", "/v1/sessions", Some(json!({ "resume": CHAT, "reassign": true, "spawn": false, "account": NEW, "env": env_of(NEW), "unset": unset() }))).await;
        assert_eq!((code, v["switched"].as_str(), v["account"].as_str(), chat.alive()), (200, Some("now"), Some(NEW), false), "{v}");
        let (code, v) = crate::botmem::tests::ask(&app, "POST", "/v1/sessions", Some(json!({ "resume": CHAT, "cwd": root.join("orbit") }))).await;
        assert_eq!((code, v.get("switched"), v["id"].as_str(), chat.alive()), (200, None, Some(CHAT), true), "{v}");
        let _ = chat.stop();
        assert!(chat.wait_exit(std::time::Duration::from_secs(7)).await);
        // an engine on ACP without `loadSession`: its process at rest is not stopped — it would begin anew without what was said;
        // the switch waits for its end, and the next message goes to the process it has
        let second = mgr.get(SECOND).unwrap();
        second.set_stand_in(Some(("cat >/dev/null", 0)));
        mgr.create(CreateOpts { resume: Some(SECOND.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() }).await.unwrap();
        let (_, v) = go(to(SECOND, Some(NEW), None)).await;
        assert_eq!((v["switched"].as_str(), v["account_next"]["why"].as_str(), second.alive()), (Some("exit"), Some("exit"), true), "{v}");
        assert!(!due(&second), "no start anew before a message");
        let _ = second.stop();
        assert!(second.wait_exit(std::time::Duration::from_secs(7)).await);
        bots::tick(&mgr, &none(), now_ms()).await;
        assert_eq!((way(&second).0.as_deref(), record(&second).get("account_next")), (Some(NEW), None), "its end: the record");
        // the mark as it reads: a plain file of its shape, or none; a reason it does not know waits for a turn
        let chat = mgr.get(CHAT).unwrap();
        let path = chat.dir().join(FILE);
        for (body, want) in [("{", None), ("[1]", None), (r#"{"v":2,"account":"claude-9z9z","why":"turn"}"#, None), (r#"{"v":1,"account":"claude-9z9z","at":5,"why":"soon"}"#, Some(json!({ "account": NEW, "at": 5, "why": "turn" })))] {
            std::fs::write(&path, body).unwrap();
            forget(&root);
            assert_eq!(mark(&chat), want, "{body}");
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        forget(&root);
        assert_eq!(mark(&chat), None, "a directory in its place");
        std::fs::remove_dir(&path).unwrap();
        let elsewhere = root.join("mark.json");
        std::fs::write(&elsewhere, r#"{"v":1,"account":"claude-9z9z","at":5,"why":"turn"}"#).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        forget(&root);
        assert_eq!(mark(&chat), None, "a link in its place is not followed");
        // the health
        let st = Arc::new(crate::AppState { ptys: Default::default(), sessions: mgr.clone(), token: None, started: std::time::Instant::now(), engines_cache: Default::default(), engines_flight: Default::default(), browser: Default::default(), mcp_bridges: crate::mcpbridge::hub() });
        let axum::Json(health) = crate::health(axum::extract::State(st), axum::http::HeaderMap::new()).await;
        assert_eq!(health["bot_account"].as_u64(), Some(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker the chat starts while the start waits (a copy's checkout, the lock of the starts) and the owner's new sign-in
    /// comes meanwhile begins where the chat goes on — on the new sign-in, in its way —, the switch counts it among the chat's
    /// followers, and nothing is left to move it later.
    #[test]
    fn a_worker_started_across_the_switch_begins_where_its_chat_goes_on() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        // the lock of the starts is held — as a copy's checkout or another worker's start holds a start back
        let held = rt.block_on(crate::bots::START.get_or_init(|| tokio::sync::Mutex::new(())).lock());
        let c2 = c.clone();
        let starting = rt.spawn(async move { bots::call(&c2, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" })).await });
        std::thread::sleep(std::time::Duration::from_millis(300));
        // the owner's new sign-in meanwhile: the chat in its turn is marked; its followers are taken under the lock of the starts
        let m2 = mgr.clone();
        let routing = rt.spawn(async move { let tui = none(); create_route(&m2, to(CHAT, Some(NEW), None), &tui).await.ok().unwrap() });
        eventually("the chat is marked", || record(&chat).get("account_next").is_some());
        drop(held);
        let started = rt.block_on(starting).unwrap().unwrap();
        let answer = rt.block_on(routing).unwrap();
        let fresh = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        assert_eq!((answer["switched"].as_str(), way(&fresh).0.as_deref(), starts_on(&fresh)), (Some("turn"), Some(NEW), vec![json!(NEW)]), "it begins on the new sign-in: {answer}");
        assert!(answer["workers"].as_array().unwrap().iter().any(|w| w["id"] == json!(fresh.id()) && w["switched"] == "same"), "a follower of the switch: {answer}");
        assert_eq!(fresh.meta.lock().unwrap().bot.as_ref().and_then(|b| b.entry.clone()).as_deref(), Some("chat"));
        // the chat ends its turn and switches; the worker is where it goes on, nothing waits to move it
        end_turn(&rt, &chat);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the chat switches", || way(&chat).0.as_deref() == Some(NEW));
        assert_eq!((way(&fresh).0.as_deref(), record(&fresh).get("account_next").cloned()), (Some(NEW), None));
        down(&rt, &[&fresh]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// … and the other way: the owner goes back to the former sign-in while the start waits — the worker begins on the sign-in
    /// come back to, not on the one ordered a moment before: the chat's way is read under the lock of the starts.
    #[test]
    fn a_worker_whose_start_waited_through_a_return_begins_on_the_sign_in_come_back_to() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let held = rt.block_on(crate::bots::START.get_or_init(|| tokio::sync::Mutex::new(())).lock());
        let c2 = c.clone();
        let starting = rt.spawn(async move { bots::call(&c2, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" })).await });
        std::thread::sleep(std::time::Duration::from_millis(300));
        // back to the former sign-in: the chat's mark goes
        let m2 = mgr.clone();
        let routing = rt.spawn(async move { let tui = none(); create_route(&m2, to(CHAT, Some(OLD), None), &tui).await.ok().unwrap() });
        eventually("the chat's mark goes", || record(&chat).get("account_next").is_none());
        drop(held);
        let started = rt.block_on(starting).unwrap().unwrap();
        assert_eq!(rt.block_on(routing).unwrap()["switched"].as_str(), Some("same"));
        let fresh = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        assert_eq!((way(&fresh).0.as_deref(), starts_on(&fresh), record(&fresh).get("account_next").cloned()), (Some(OLD), vec![json!(OLD)], None), "it begins where the chat stays");
        down(&rt, &[&chat, &fresh]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker in its chat's way with no mark of its own, started while its chat's switch waits (its record made before the
    /// switch took its followers): its start takes the chat's — it begins where the chat goes on —, and leaves the chat's mark to
    /// the chat; a worker in the workspace's way does not take it.
    #[test]
    fn a_workers_start_takes_the_switch_its_chat_waits_for() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        // the chat alone is marked: its workers were not taken as its followers
        let n = Next { account: Some(NEW.into()), env: env_of(NEW), unset: unset(), at: now_ms(), ..Default::default() };
        assert_eq!(rt.block_on(switch(&chat, n, &none())), Switched::Turn);
        let w1 = up(&rt, &mgr, &root, W1);
        assert_eq!((way(&w1), starts_on(&w1)), ((Some(NEW.to_string()), env_of(NEW), unset()), vec![json!(NEW)]), "its start takes the chat's");
        assert_eq!(record(&chat)["account_next"]["account"].as_str(), Some(NEW), "the chat's mark is the chat's still");
        assert_eq!(notes(&w1).last().cloned(), Some(json!({ "message": format!("sign-in: {OLD} → {NEW}"), "account": { "from": OLD, "to": NEW } })));
        let w2 = up(&rt, &mgr, &root, W2);
        assert_eq!((way(&w2).0, starts_on(&w2)), (None, vec![Value::Null]), "one in the workspace's way does not");
        down(&rt, &[&chat, &w1, &w2]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The followers of a switch are taken after the conversation's own switch, under the lock of the workers' starts: a worker
    /// whose start read the chat's way a moment before the owner went back — its record made, its process on its way up — follows
    /// the return.
    #[test]
    fn a_return_takes_the_worker_whose_start_read_the_way_before_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        // a worker's process takes 800 ms to come up: its record is made with the chat's way, it is not among the workers yet
        mgr.set_stand_in(Some(("cat >/dev/null", 800)));
        let c2 = c.clone();
        let known: Vec<String> = mgr.all().iter().map(|s| s.id()).collect();
        let starting = rt.spawn(async move { bots::call(&c2, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" })).await });
        // (its record is there: the start has read the chat's way — the lock of the starts is the whole process's, another test may
        // hold it a while)
        let sessions = root.join(".cloudos/agentd/sessions");
        eventually("the worker's record is made", || std::fs::read_dir(&sessions).unwrap().flatten().any(|e| !known.contains(&e.file_name().to_string_lossy().into_owned())));
        let answer = route(&rt, &mgr, to(CHAT, Some(OLD), None), &none());
        let started = rt.block_on(starting).unwrap().unwrap();
        let fresh = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        assert_eq!(starts_on(&fresh), [json!(NEW)], "it read the way before the return");
        assert!(answer["workers"].as_array().unwrap().iter().any(|w| w["id"] == json!(fresh.id()) && w["switched"] == "turn"), "it follows the return: {answer}");
        assert_eq!(record(&fresh)["account_next"]["account"].as_str(), Some(OLD));
        down(&rt, &[&chat, &fresh]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A background task keeps a conversation "in a turn" for the switch — the clock does not stop it, and a message handed to
    /// it between turns goes to the process it has, the task alive; once the task is over and the conversation at rest, the
    /// clock writes the new sign-in.
    #[test]
    fn a_background_task_holds_the_switch_until_it_is_over() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("run the build in the background"), Value::Null)).unwrap();
        rt.block_on(chat.on_message(json!({ "type": "system", "subtype": "task_started", "task_id": "bg1", "task_type": "local_bash", "description": "npm run build" })));
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        end_turn(&rt, &chat);
        assert_eq!((chat.status(), chat.tasks_running()), (Status::Idle, 1));
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        pause();
        assert!(chat.alive() && chat.tasks_running() == 1 && way(&chat).0.as_deref() == Some(OLD), "the clock keeps it");
        // the owner's message goes to the process it has: the task lives on
        rt.block_on(chat.prompt_as(text("how is the build?"), Value::Null)).unwrap();
        eventually("the message goes", || sent(&chat).len() == 2);
        assert_eq!((starts_on(&chat), chat.tasks_running(), chat.alive()), (vec![json!(OLD)], 1, true), "not started anew");
        // the task is over, and so is the turn: at rest, the clock writes the new sign-in
        rt.block_on(chat.on_message(json!({ "type": "system", "subtype": "task_notification", "task_id": "bg1", "status": "completed" })));
        end_turn(&rt, &chat);
        rt.block_on(bots::tick(&mgr, &none(), now_ms()));
        eventually("the clock writes it", || way(&chat).0.as_deref() == Some(NEW));
        assert!(!chat.alive() && chat.asleep() && record(&chat).get("account_next").is_none());
        assert_eq!(starts_on(&chat), [json!(OLD)], "nothing started for it");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The core's move at a limit that comes after the owner's new sign-in took that limit off: the core stopped the conversation,
    /// or the switch came between its look and the move — nothing is moved: the conversation stays on the owner's choice, and
    /// agentd answers that it has nothing to move (409, its words: the core reads them, cloudd failover.rs). A move at a later
    /// limit of the new sign-in goes as any.
    #[test]
    fn a_move_at_a_limit_the_owner_came_before_moves_nothing() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        const POOL: &str = "claude-p001";
        let st = Arc::new(crate::AppState { ptys: Default::default(), sessions: mgr.clone(), token: None, started: std::time::Instant::now(), engines_cache: Default::default(), engines_flight: Default::default(), browser: Default::default(), mcp_bridges: crate::mcpbridge::hub() });
        let app: axum::Router = axum::Router::new().route("/v1/sessions", axum::routing::post(crate::session_create)).with_state(st);
        let move_at_limit = json!({ "resume": CHAT, "reassign": true, "account": POOL, "env": env_of(POOL), "retry_last": true, "by_limit": true, "note": "account: A → P, the limit is used up" });
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        cut(&rt, &chat);
        // the owner's new sign-in: the mark of the limit is off, the request it cut goes on the new sign-in
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("now"));
        eventually("the request again", || sent(&chat).len() == 2);
        // the core's move of that limit: it stops the conversation, and asks agentd to start it on the pool's account
        down(&rt, &[&chat]);
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", "/v1/sessions", Some(move_at_limit.clone())));
        assert_eq!((code, v["error"].as_str()), (409, Some("the sign-in was already changed by the owner — nothing to move")), "{v}");
        assert_eq!((way(&chat).0.as_deref(), starts_on(&chat), chat.alive()), (Some(NEW), vec![json!(OLD), json!(NEW)], false), "nothing moved, nothing started");
        assert!(!notes(&chat).iter().any(|n| n["message"] == "account: A → P, the limit is used up"), "no note of a move");
        // a later limit of the new sign-in: moved as any
        let chat = up(&rt, &mgr, &root, CHAT);
        cut(&rt, &chat);
        down(&rt, &[&chat]);
        let (code, v) = rt.block_on(crate::botmem::tests::ask(&app, "POST", "/v1/sessions", Some(move_at_limit)));
        assert_eq!((code, v["account"].as_str(), starts_on(&chat).last().cloned()), (200, Some(POOL), Some(json!(POOL))), "{v}");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner opens a conversation whose switch waits for its turn in the terminal: the terminal is a start of its own — its
    /// process stopped, the record takes the new sign-in first, one start at a time, and what the terminal's command line reads is
    /// the new one (main.rs `session_tui` calls `for_terminal` before `tui_command`: the terminal itself needs a PTY and an
    /// engine). Nothing waits after the terminal for it.
    #[test]
    fn the_terminal_takes_the_switch_that_waits() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        // the owner's terminal: the process goes first (session_tui), then the switch is taken
        down(&rt, &[&chat]);
        rt.block_on(for_terminal(&chat));
        assert_eq!((way(&chat), record(&chat).get("account_next"), file(&chat)), ((Some(NEW.to_string()), env_of(NEW), unset()), None, Value::Null));
        assert_eq!(notes(&chat).last().map(|n| n["account"].clone()), Some(json!({ "from": OLD, "to": NEW })));
        assert_eq!(starts_on(&chat), [json!(OLD)], "nothing started for it");
        // the terminal's command line reads the record as it is now: the environment of the new sign-in
        assert_eq!(crate::codex::effective_env(&chat.meta.lock().unwrap().clone()).get("CLAUDE_CONFIG_DIR"), env_of(NEW).get("CLAUDE_CONFIG_DIR"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the bot is to be told of its new sign-in is kept next to its record until a message that carries it has gone — a note
    /// made and not given (a hand-over that did not go, a note not ready in time) keeps it, and so does a restart of the adapter
    /// before the next turn; given, it is not told again.
    #[test]
    fn the_note_to_the_bot_waits_for_a_message_that_carries_it() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("now"));
        let chat = mgr.get(CHAT).unwrap();
        let told = |n: Option<crate::botitems::Note>| n.is_some_and(|n| n.text.contains(&format!("(account {OLD} → account {NEW})")));
        assert!(told(rt.block_on(crate::botitems::note_of(&chat, &Value::Null))));
        assert!(told(rt.block_on(crate::botitems::note_of(&chat, &Value::Null))), "made and not given: kept");
        // the adapter starts again before the next turn
        let mgr = opened_anew(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("what is new?"), Value::Null)).unwrap();
        let user = journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap();
        assert!(user["note"].as_str().is_some_and(|n| n.contains(&format!("(account {OLD} → account {NEW})"))), "told after the restart: {user}");
        end_turn(&rt, &chat);
        rt.block_on(chat.prompt_as(text("and more"), Value::Null)).unwrap();
        assert!(journal(&chat).into_iter().filter(|e| e["kind"] == "user").last().unwrap().get("note").is_none_or(|n| !n.as_str().unwrap_or("").contains("another sign-in")), "once");
        assert_eq!(starts_on(&chat), [json!(NEW)]);
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Switches the bot was not told of yet are told as one, from where it was when it was told last; back there, nothing is told
    /// .
    #[test]
    fn switches_not_told_yet_are_told_from_where_the_bot_was() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        let note = |rt: &tokio::runtime::Runtime| rt.block_on(crate::botitems::note_of(&chat, &Value::Null)).map(|n| n.text).unwrap_or_default();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("now"));
        assert_eq!(route(&rt, &mgr, to(CHAT, None, None), &none())["switched"].as_str(), Some("now"));
        assert!(note(&rt).contains(&format!("(account {OLD} → the project's gate)")), "{}", note(&rt));
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(OLD), None), &none())["switched"].as_str(), Some("now"));
        assert!(!note(&rt).contains("another sign-in"), "back where it was: nothing to tell");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The words of a switch are its record's: the core's words are of the moment it was asked — a move of the core's at a limit took
    /// the conversation elsewhere since: the feed says where from by the record, in the words of its fields; a switch to the sign-in
    /// the conversation is on already says nothing, to the feed or to the bot.
    #[test]
    fn the_words_of_a_switch_are_of_its_record() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        const POOL: &str = "claude-p001";
        let moved = |to: &str| CreateOpts { resume: Some(CHAT.into()), reassign: true, account: Some(to.into()), env: env_of(to), retry_last: true, by_limit: true, ..Default::default() };
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), Some("sign-in: Work Claude → Personal Claude")), &none())["switched"].as_str(), Some("turn"));
        // the core moves it at a limit to an account of the pool meanwhile: the start takes the owner's choice
        down(&rt, &[&chat]);
        rt.block_on(mgr.create(moved(POOL))).unwrap();
        let last = notes(&chat).into_iter().filter(|n| n.get("account").is_some()).last().unwrap();
        assert_eq!(last, json!({ "message": format!("sign-in: {POOL} → {NEW}"), "account": { "from": POOL, "to": NEW } }), "not the core's words of before");
        down(&rt, &[&chat]);
        // the owner goes back; the core's move takes it to that very account before the switch: nothing is said
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("and the charts"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(OLD), Some("sign-in: Personal Claude → Work Claude")), &none())["switched"].as_str(), Some("turn"));
        down(&rt, &[&chat]);
        let said = notes(&chat).iter().filter(|n| n.get("account").is_some()).count();
        rt.block_on(mgr.create(moved(OLD))).unwrap();
        assert_eq!((way(&chat).0.as_deref(), notes(&chat).iter().filter(|n| n.get("account").is_some()).count()), (Some(OLD), said), "no line “sign-in: B → B”");
        assert!(!chat.dir().join(TOLD).exists(), "nothing for the bot");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Two hand-overs at once between turns to a conversation whose switch waits: both find it due, it is started anew once —
    /// the second finds the process the first started on the new sign-in, and its message goes to it.
    #[test]
    fn two_hand_overs_at_once_start_it_anew_once() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        end_turn(&rt, &chat);
        assert!(due(&chat));
        // both come while the lock of the starts is held: each has found it due
        let held = rt.block_on(chat.start_lock().lock());
        let (a, b) = (chat.clone(), chat.clone());
        let one = rt.spawn(async move { a.prompt_as(text("first"), Value::Null).await });
        let two = rt.spawn(async move { b.prompt_as(text("second"), Value::Null).await });
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held);
        rt.block_on(one).unwrap().unwrap();
        rt.block_on(two).unwrap().unwrap();
        eventually("both go", || sent(&chat).len() == 3);
        assert_eq!(starts_on(&chat), [json!(OLD), json!(NEW)], "started anew once");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A process on its way out when the switch comes — the rule of rest, a stop, a worker after its turn — is waited for, and its
    /// record takes the sign-in after its end, not marked for a turn that is not there.
    #[test]
    fn a_process_on_its_way_out_is_waited_for() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        // (a stand-in that takes its time to go: SIGTERM does not stop it, the test's SIGKILL does — once its trap is set, which it
        // says by a file: a SIGTERM that came before its shell had read the trap ended it at once, and the test failed now and
        // then under load, as its neighbour below did — item 0 of step 5cde; the code did nothing wrong)
        let trapped = root.join("trapped");
        let stand_in = format!("trap '' TERM; : > '{}'; exec cat >/dev/null", trapped.display());
        chat.set_stand_in(Some((stand_in.as_str(), 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(CHAT.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() })).unwrap();
        eventually("the stand-in holds SIGTERM off", || trapped.exists());
        rt.block_on(async { let _ = chat.stop(); });
        assert!(chat.alive() && chat.stopping());
        let m2 = mgr.clone();
        let routing = rt.spawn(async move { let tui = none(); create_route(&m2, to(CHAT, Some(NEW), None), &tui).await.ok().unwrap() });
        std::thread::sleep(std::time::Duration::from_millis(300));
        chat.kill_now();
        let answer = rt.block_on(routing).unwrap();
        assert_eq!((answer["switched"].as_str(), way(&chat).0.as_deref(), record(&chat).get("account_next")), (Some("now"), Some(NEW), None), "{answer}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The same for a chat whose mode the owner changed since its process started (`out_of_date`): two hand-overs at once start
    /// it anew once.
    #[test]
    fn two_hand_overs_at_once_start_a_chat_anew_once_for_its_mode() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = up(&rt, &mgr, &root, CHAT);
        // its process started as full; the owner has made the bot a dispatcher since
        chat.set_bot_mode(Some(crate::bots::Mode::Full));
        let mut v = base();
        v["mode"] = json!("dispatcher");
        settings(&root, v);
        assert!(crate::bots::out_of_date(&chat));
        let held = rt.block_on(chat.start_lock().lock());
        let (a, b) = (chat.clone(), chat.clone());
        let one = rt.spawn(async move { a.prompt_as(text("first"), Value::Null).await });
        let two = rt.spawn(async move { b.prompt_as(text("second"), Value::Null).await });
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held);
        rt.block_on(one).unwrap().unwrap();
        rt.block_on(two).unwrap().unwrap();
        eventually("both go", || sent(&chat).len() == 2);
        assert_eq!(chat.starts(), 2, "started anew once");
        down(&rt, &[&chat]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The bot's workers in the way of a chat that is none of its open conversations any more — a former chat (started anew), a
    /// conversation closed —, on the engine of its common chat: the bot reaches them still, and they follow the common chat's
    /// switch; not a conversation's next to it.
    #[test]
    fn the_workers_of_a_former_chat_follow_the_common_chat() {
        let rt = rt();
        let root = tmp();
        workspace(&root);
        // a worker of a former chat of the bot, in its way, on the chat's engine, and one on Codex
        const W4: &str = "5e000000-0000-4000-8000-00000000a0e4";
        const W5: &str = "5e000000-0000-4000-8000-00000000a0e5";
        const FORMER: &str = "c0000000-0000-4000-8000-0000000000c9";
        let sessions = root.join(".cloudos/agentd/sessions");
        for (id, agent) in [(W4, "claude"), (W5, "codex")] {
            let d = sessions.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": agent, "cwd": root.join("orbit"), "title": "Pilot", "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": { "id": ID, "kind": "worker", "by": FORMER, "task": "old", "entry": "chat" }, "account": OLD, "env": env_of(OLD), "unset": unset() }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        let mgr = opened_anew(&root);
        // a conversation next to the chat: not its strays'
        let answer = route(&rt, &mgr, to(SECOND, Some(NEW), None), &none());
        assert!(!answer["workers"].as_array().unwrap().iter().any(|w| w["id"] == W4), "{answer}");
        // the common chat: they follow it
        let answer = route(&rt, &mgr, to(CHAT, Some(NEW), None), &none());
        assert!(answer["workers"].as_array().unwrap().iter().any(|w| w["id"] == W4 && w["switched"] == "now"), "{answer}");
        assert_eq!((way(&mgr.get(W4).unwrap()).0.as_deref(), way(&mgr.get(W5).unwrap()).0.as_deref()), (Some(NEW), Some(OLD)), "on another engine: not");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The switch goes on whatever becomes of the request that asked for it: the core leaves — its time up, the service's request
    /// cut — while a process at rest is on its way out for it; the record takes the new sign-in all the same.
    #[test]
    fn a_switch_is_done_when_its_request_is_gone() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        // (a stand-in that takes its time to go: SIGTERM does not stop it, the test's SIGKILL does — once its trap is set, which it
        // says by a file: a SIGTERM that came before its shell had read the trap ended it at once, and the switch was done before
        // the request was cut — the test failed now and then under load, the code did nothing wrong: item 0 of step 5cde)
        let trapped = root.join("trapped");
        let stand_in = format!("trap '' TERM; : > '{}'; exec cat >/dev/null", trapped.display());
        chat.set_stand_in(Some((stand_in.as_str(), 0)));
        rt.block_on(mgr.create(CreateOpts { resume: Some(CHAT.into()), cwd: Some(root.join("orbit").to_string_lossy().into_owned()), ..Default::default() })).unwrap();
        eventually("the stand-in holds SIGTERM off", || trapped.exists());
        let st = Arc::new(crate::AppState { ptys: Default::default(), sessions: mgr.clone(), token: None, started: std::time::Instant::now(), engines_cache: Default::default(), engines_flight: Default::default(), browser: Default::default(), mcp_bridges: crate::mcpbridge::hub() });
        // the request is dropped while its process at rest goes, as a server drops the handler of a client gone (not at a fixed
        // moment: a loaded machine may not have stopped the process by then)
        let asked = rt.spawn(crate::session_create(axum::extract::State(st), axum::Json(to(CHAT, Some(NEW), None))));
        eventually("its process at rest goes", || chat.stopping());
        assert!(!asked.is_finished(), "cut while its process at rest goes");
        asked.abort();
        let _ = rt.block_on(asked);
        assert!(chat.alive() && chat.stopping() && way(&chat).0.as_deref() == Some(OLD));
        chat.kill_now();
        eventually("the record takes it", || way(&chat).0.as_deref() == Some(NEW));
        assert!(!chat.alive() && chat.asleep() && record(&chat).get("account_next").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The junction with the spending stop: under the lock of the starts the core's spending stop is looked at again before the
    /// chat's way is read — a worker the chat starts across its switch while the stop comes is refused in the stop's words, and
    /// none is made; once the stop lets go, one started then begins where the chat goes on.
    #[test]
    fn a_worker_started_across_the_switch_and_the_stop_is_held_by_the_stop() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let written = |more: Value| { let mut v = base(); for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); } settings(&root, v); rt.block_on(async { bots::file_written(&bots::settings_path(&root, ID)) }); };
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, to(CHAT, Some(NEW), None), &none())["switched"].as_str(), Some("turn"));
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let known = mgr.all().len();
        let held = rt.block_on(crate::bots::START.get_or_init(|| tokio::sync::Mutex::new(())).lock());
        let c2 = c.clone();
        let starting = rt.spawn(async move { bots::call(&c2, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" })).await });
        std::thread::sleep(std::time::Duration::from_millis(300));
        // the core's stop comes while the start waits
        written(json!({ "host_limit": { "stop": true, "reason": "workspace", "at": now_ms() } }));
        drop(held);
        let no = rt.block_on(starting).unwrap().unwrap_err();
        assert!(no.contains("no new worker starts while it holds"), "{no}");
        assert_eq!(mgr.all().len(), known, "none made");
        // the stop lets go: a worker started now begins on the sign-in the chat goes on with
        written(json!({ "host_limit": { "stop": false, "reason": "workspace", "at": now_ms() } }));
        let started = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" }))).unwrap();
        let fresh = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        assert_eq!((way(&fresh).0.as_deref(), starts_on(&fresh)), (Some(NEW), vec![json!(NEW)]));
        down(&rt, &[&chat, &fresh]);
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- the chat changes its engine ----

    use crate::botmem::tests::{choose, moved_back, moved_to};

    /// A sign-in is of an engine. The one that waits for the end of the chat's turn goes when the chat goes to another engine (bots.rs
    /// `engine_moved`), and so does what the bot was to be told of one made before: neither is of the engine it is on now, nor comes back with a
    /// return. A mark the hook has not come to — the adapter went right after the record's write — is of the engine the core named, and no start
    /// on another one takes it. The core's move at the limit of the former engine, which comes after, has nothing to move.
    #[test]
    fn a_sign_in_that_waits_goes_with_the_engine_it_is_of() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let marked = |id: &str| {
            let s = up(&rt, &mgr, &root, id);
            rt.block_on(s.prompt_as(text("put the report together"), Value::Null)).unwrap();
            assert_eq!(route(&rt, &mgr, CreateOpts { agent: Some("claude".into()), ..to(id, Some(NEW), None) }, &none())["switched"].as_str(), Some("turn"));
            down(&rt, &[&s]);
            assert_eq!((file(&s)["agent"].as_str(), record(&s)["account_next"]["account"].as_str()), (Some("claude"), Some(NEW)));
            s
        };
        let chat = marked(CHAT);
        tell(&chat, Some("claude-7e7e".into()), Some(OLD.into()));
        moved_to(&chat, "codex", None);
        assert_eq!((file(&chat), record(&chat).get("account_next").cloned(), note_line(&chat).is_none()), (Value::Null, None, true));
        before_start(&chat);
        assert_eq!((way(&chat), notes(&chat).iter().filter(|n| n.get("account").is_some()).count()), ((None, HashMap::new(), Vec::new()), 0), "the start of Codex takes nothing of Claude Code's");
        // the core's move at the former engine's limit
        let e = rt.block_on(mgr.create(CreateOpts { resume: Some(CHAT.into()), reassign: true, account: Some(NEW.into()), env: env_of(NEW), retry_last: true, by_limit: true, ..Default::default() })).err().unwrap();
        assert!(e.downcast_ref::<ByOwner>().is_some() && way(&chat).0.is_none() && !chat.alive(), "{e}");
        moved_back(&chat);
        assert_eq!((way(&chat).0.as_deref(), file(&chat), note_line(&chat).is_none()), (Some(OLD), Value::Null, true), "the sign-in it had, nothing that waits");
        // the record alone, and an end of the adapter
        let second = marked(SECOND);
        { let mut m = second.meta.lock().unwrap(); m.agent = "codex".into(); m.account = None; m.env.clear(); m.unset.clear(); }
        second.save_meta();
        let mgr = opened_anew(&root);
        let second = mgr.get(SECOND).unwrap();
        assert!(record(&second).get("account_next").is_none() && file(&second)["account"] == NEW, "the file is there still, and says nothing");
        rt.block_on(tick(&mgr, &none(), now_ms()));
        before_start(&second);
        assert_eq!((way(&second), file(&second)), ((None, HashMap::new(), Vec::new()), Value::Null), "not taken, and gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The core names the engine it made a sign-in for (`agent`): one that comes when the chat has gone to another is refused in words the core
    /// reads as nothing to move, and changes nothing — not the record, not what waits, not a worker, not a process at rest. One for the engine
    /// the chat is on goes as it went, a choice of another engine waiting or not; so does one that names none, a core's of before.
    #[test]
    fn a_sign_in_for_another_engine_than_the_chats_is_refused() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let chat = mgr.get(CHAT).unwrap();
        moved_to(&chat, "codex", None);
        let kept = std::fs::read(chat.dir().join("meta.json")).unwrap();
        let of = |agent: &str, account: &str| CreateOpts { agent: Some(agent.into()), ..to(CHAT, Some(account), None) };
        match rt.block_on(create_route(&mgr, of("claude", NEW), &none())) {
            Err(crate::ApiError::Conflict(e)) => assert_eq!(e, "the chat is already on another engine — nothing to move"),
            Err(_) => panic!("another refusal"),
            Ok(v) => panic!("{v}"),
        }
        assert_eq!((std::fs::read(chat.dir().join("meta.json")).unwrap() == kept, file(&chat), way(&mgr.get(W1).unwrap()).0.as_deref()), (true, Value::Null, Some(OLD)));
        let v = route(&rt, &mgr, of("codex", "codex-3c4d"), &none());
        assert_eq!((v["switched"].as_str(), way(&chat).0.as_deref()), (Some("now"), Some("codex-3c4d")));
        assert_eq!(v["workers"], json!([]), "the workers of its former engine stay on their sign-in");
        choose(&chat, "claude");
        assert_eq!(route(&rt, &mgr, of("codex", "codex-5e6f"), &none())["switched"].as_str(), Some("now"));
        assert_eq!((way(&chat).0.as_deref(), chat.meta.lock().unwrap().engine.as_ref().and_then(|e| e.next.clone()).and_then(|n| n.account)), (Some("codex-5e6f"), Some("claude-9z9z".to_string())), "the choice has a sign-in of its own");
        assert_eq!(route(&rt, &mgr, to(CHAT, None, None), &none())["switched"].as_str(), Some("now"), "no engine named");
        // … and a process at rest is not stopped for one that is refused
        let second = up(&rt, &mgr, &root, SECOND);
        assert!(rt.block_on(create_route(&mgr, CreateOpts { agent: Some("codex".into()), ..to(SECOND, Some(NEW), None) }, &none())).is_err());
        assert_eq!((second.alive(), way(&second).0.as_deref(), file(&second)), (true, Some(OLD), Value::Null));
        down(&rt, &[&second]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The gate the owner chose by hand is an empty name, and stays one: no account of the project's stands in for it at the next start. In the
    /// record the switch writes — now, or after a turn, over a restart of the adapter —, in the followers' and in one of a worker started
    /// meanwhile. It is compared and said as the gate, no account, as ever: ordered again, it is the same way.
    #[test]
    fn the_gate_chosen_by_hand_stays_so_in_the_record() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let by_hand = |id: &str| CreateOpts { env: HashMap::new(), unset: Vec::new(), ..to(id, Some(""), None) };
        let gate = (Some(String::new()), HashMap::new(), Vec::new());
        let v = route(&rt, &mgr, by_hand(CHAT), &none());
        let chat = mgr.get(CHAT).unwrap();
        assert_eq!((v["switched"].as_str(), way(&chat), way(&mgr.get(W1).unwrap())), (Some("now"), gate.clone(), gate.clone()));
        assert_eq!(notes(&chat).last().cloned(), Some(json!({ "message": format!("sign-in: {OLD} → project gate"), "account": { "from": OLD, "to": null } })));
        assert_eq!((route(&rt, &mgr, by_hand(CHAT), &none())["switched"].as_str(), route(&rt, &mgr, to(CHAT, None, None), &none())["switched"].as_str(), way(&chat)), (Some("same"), Some("same"), gate.clone()));
        // after the turn, and a restart
        let second = up(&rt, &mgr, &root, SECOND);
        rt.block_on(second.prompt_as(text("check the links"), Value::Null)).unwrap();
        assert_eq!(route(&rt, &mgr, by_hand(SECOND), &none())["switched"].as_str(), Some("turn"));
        let m = second.meta.lock().unwrap().clone();
        assert_eq!((record(&second)["account_next"]["account"].clone(), signed_in(&second, m).account), (Value::Null, gate.0.clone()));
        down(&rt, &[&second]);
        let mgr = opened_anew(&root);
        rt.block_on(tick(&mgr, &none(), now_ms()));
        assert_eq!(way(&mgr.get(SECOND).unwrap()), gate);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A worker the bot starts in a turn the owner's choice of another engine waits for goes in the chat's way as the record has it — its engine,
    /// its sign-in, its environment —: the choice's are of an engine the worker does not run on, and one on that engine goes the workspace's way,
    /// as on any that is not the chat's.
    #[test]
    fn a_worker_started_while_a_choice_waits_goes_in_the_chats_present_way() {
        let rt = rt();
        let root = tmp();
        let mgr = workspace(&root);
        let c = ctx(&root, &mgr);
        let chat = up(&rt, &mgr, &root, CHAT);
        rt.block_on(chat.prompt_as(text("put the report together"), Value::Null)).unwrap();
        choose(&chat, "codex");
        mgr.set_stand_in(Some(("cat >/dev/null", 0)));
        let started = rt.block_on(bots::call(&c, CHAT, "start_worker", &json!({ "title": "lint", "task": "run the linters" }))).unwrap();
        let fresh = mgr.get(started["worker"].as_str().unwrap()).unwrap();
        let (agent, engines) = { let m = fresh.meta.lock().unwrap(); (m.agent.clone(), m.engine.is_none()) };
        assert_eq!((agent.as_str(), engines, way(&fresh), starts_on(&fresh)), ("claude", true, (Some(OLD.to_string()), env_of(OLD), unset()), vec![json!(OLD)]));
        let o = { let m = chat.meta.lock().unwrap().clone(); bots::worker_opts(&bots::load(&root, ID).settings, &signed_in(&chat, m), "docs", "codex", Some("auto")) };
        assert_eq!((o.account, o.env.is_empty(), o.unset.is_empty()), (None, true, true));
        down(&rt, &[&chat, &fresh]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
