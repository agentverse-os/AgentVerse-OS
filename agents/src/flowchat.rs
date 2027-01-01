//! The chat of a step, for a caller that keeps rows. steprun.rs knows how a chat is made, looked at and judged; here is what a run of a workflow
//! needs besides, because nothing of it lives in memory: the chat found again when its id was lost, brought back to go on, stopped and never removed
//! by that; a message looked for before it is given again; the end of the turn that came after a message. Every call may be made twice, none waits
//! longer than a minute, and a request that did not go says why in a type, not in words.
use crate::steprun::{self, Held, TurnEnd, Verdict};
pub use crate::steprun::Look;
use crate::App;
use crate::i18n::WORDS;
use cloudos_shared::cost::{estimate, price_keys, Price, Tokens};
use serde_json::{json, Value};
use std::collections::HashSet;

/// A request waits so long for the core (which gives the adapter ten seconds itself, and the client of the service waits fifteen minutes).
const ASK_SECS: u64 = 60;
/// Events of the journal read at once, and so many of the last ones hold the end of a turn (the page has room for those that come meanwhile).
const PAGE: usize = 1000;
const TAIL: u64 = 900;
/// So long the journal stands still, in seconds, before a good end is believed. Where the agent had something at work beside itself, or the owner has written into the turn: between that end and the turn the engine
/// begins by itself lie some 20 ms in which the record and the journal say what they say of a turn that is over for good.
pub const CALM_SECS: i64 = 2;
/// Where nobody says whether a helper is at work: Codex tells of its helpers by what they do alone.
const HELPERS_SECS: i64 = 20;

/// Why a request about a chat did not go.
#[derive(Clone, Debug, PartialEq)]
pub enum Off {
    /// nobody answered, or the core did not reach the workspace: whether it was done is not known
    Away,
    /// the core failed by itself, in its words: for every request it asks Incus where the workspace is, and Incus is busy, say. Nothing was done, and nothing is said of the chat
    Core(String),
    /// the workspace does not run
    Stopped,
    /// there is no such chat any more
    Gone,
    /// the chat has no process: it is brought back first
    Asleep,
    /// the owner's limit of spending is used up; the core's words
    Spent(String),
    /// anything else, in the words of whoever refused, without the names of our own parts
    No(String),
}

/// `<core> NNN: words`, in any language: the number and the words.
fn of_core(all: &str) -> Option<(u16, &str)> {
    all.match_indices(": ").find_map(|(i, _)| { let n = all[..i].rsplit(' ').next()?; (n.len() == 3).then(|| n.parse().ok()).flatten().map(|c| (c, &all[i + 2..])) })
}
/// The core's refusal, `core NNN: words` (main.rs `core_call`), and in it the adapter's, `agentd: NNN — words` (cloudd
/// agentd.rs). No number — nobody answered.
pub(crate) fn off(e: &anyhow::Error) -> Off {
    let all = crate::i18n::said(e);
    // (what it is, by the English words; what the owner reads — the same place in the words of their language)
    let Some((code, words)) = of_core(all.en()) else { return Off::Away };
    let theirs = words.strip_prefix("agentd: ").and_then(|t| t.split_once(" — "));
    let said = || { let w = of_core(all.now()).map_or(words, |(_, w)| w); w.strip_prefix("agentd: ").map_or(w, |t| t.split_once(" — ").filter(|_| theirs.is_some()).map_or(t, |x| x.1)).replace('\n', " ").chars().take(300).collect::<String>() };
    match (code, theirs) {
        (402, _) => Off::Spent(said()),
        (404, Some(("404", _))) => Off::Gone,
        (500, None) if WORDS.told(words, "is not running") => Off::Stopped,
        (_, Some((_, w))) if WORDS.told(w, "the chat is not running") => Off::Asleep,
        // (the workspace has answered, whatever number the core gives it: a page of the journal over the core's limit is a 502)
        _ if words.starts_with("agentd: ") => Off::No(said()),
        // the core does not know the workspace (the hub says so in its own time)
        (404, _) if words.starts_with("workspace ") || WORDS.opened(words, "project ") => Off::Away,
        (502..=504, _) => Off::Away,
        (500.., _) => Off::Core(said()),
        // (any other 404 too: an account that is gone)
        _ => Off::No(said()),
    }
}
async fn ask<T>(f: impl std::future::Future<Output = anyhow::Result<T>>) -> Result<T, Off> {
    match tokio::time::timeout(std::time::Duration::from_secs(ASK_SECS), f).await { Ok(r) => r.map_err(|e| off(&e)), Err(_) => Err(Off::Away) }
}
fn at(ws: &str, chat: &str) -> String { format!("/projects/{ws}/sessions/{chat}") }

// ---------- the chat ----------

/// Makes the chat; its id.
pub async fn open(app: &App, ws: &str, body: &Value) -> Result<String, Off> { ask(steprun::open(app, ws, body)).await }
/// Gives it a message: its number in the journal, or None while the engine is still starting — it lies in the queue then. (`steprun::give` stops a chat that
/// did not take its task: only right for a chat nobody will look at again.)
pub async fn say(app: &App, ws: &str, chat: &str, text: &str) -> Result<Option<u64>, Off> {
    ask(app.core_post(&format!("{}/prompt", at(ws, chat)), &json!({ "content": text }))).await.map(|v| v.get("seq").and_then(|s| s.as_u64()))
}
/// The chat as it is now. (An answer that breaks off on its way comes as a good one with nothing in it — cloudd agentd.rs `json_answer`, main.rs `core_call`: that is no chat without a process, nor a journal without a line.)
pub async fn look(app: &App, ws: &str, chat: &str, prices: &Value) -> Result<Look, Off> {
    ask(async { steprun::look(app, ws, chat, prices).await.map_err(|a| a.why) }).await.and_then(|l| if l.info.is_object() { Ok(l) } else { Err(Off::Away) })
}
/// The chat of this title — of one of these, the same in every language — and engine that was made for a run since `after` and that no step has (`known`): its id did not come, or came to a service that stopped. (Two workflows may have one name: a
/// chat of another engine is not this one's, whatever it is called.)
pub async fn find(app: &App, ws: &str, titles: &[String], engine: &str, after: i64, known: &HashSet<String>) -> Result<Option<String>, Off> {
    let list = ask(app.core_get(&format!("/projects/{ws}/sessions"))).await?;
    let s = |x: &Value, k: &str| x.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    Ok(list.as_array().into_iter().flatten().filter(|x| s(x, "origin") == "routine" && titles.contains(&s(x, "title")) && s(x, "agent") == engine && x.get("created_at").and_then(|c| c.as_i64()).unwrap_or(0) >= after - 5)
        .map(|x| s(x, "id")).rfind(|id| crate::ids::plain_id(id) && !known.contains(id)))
}
/// Brings a stopped chat back; one that runs is answered as it is — or refused as running, when the core gives it an account with the start (accounts.rs `resolve_account_of`): the pool or the adapter was quicker.
pub async fn resume(app: &App, ws: &str, chat: &str) -> Result<(), Off> {
    match ask(app.core_post(&format!("/projects/{ws}/sessions"), &json!({ "resume": chat, "silent": true }))).await { Err(Off::No(why)) if WORDS.mentions(&why, "is already running") => Ok(()), r => r.map(drop) }
}
/// Stops its process, and never more than that (`?stop=1`): a plain DELETE of a chat without a process removes it with its journal. A chat that is gone has
/// none; one the adapter refuses to stop is left as it is, for nothing here can do more. An error — it is not known, and is asked again. The adapter answers at
/// once and kills five seconds later what has not gone by then (agentd session.rs `stop`): so long it is waited for, and behind that there is nothing to wait for.
pub async fn halt(app: &App, ws: &str, chat: &str) -> Result<(), Off> {
    match ask(app.core_delete(&format!("{}?stop=1", at(ws, chat)))).await {
        Ok(_) => {}
        Err(Off::Gone | Off::Asleep) => return Ok(()),
        Err(Off::No(why)) => { tracing::warn!("workflow: chat {chat} was not stopped: {why}"); return Ok(()) }
        Err(why) => return Err(why),
    }
    for _ in 0..14 {
        match look(app, ws, chat, &json!({})).await { Ok(l) if l.alive => tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 2 } else { 500 })).await, Ok(_) | Err(Off::Gone) => break, Err(why) => return Err(why) }
    }
    Ok(())
}
/// Removes the chat with its journal — for the clean-up alone, after `halt`.
pub async fn remove(app: &App, ws: &str, chat: &str) -> Result<(), Off> { match ask(app.core_delete(&at(ws, chat))).await { Err(Off::Gone) => Ok(()), r => r.map(drop) } }
/// Whether the workspace does not run, by the hub's word alone, which has it from Coder. (A word that is no state says nothing of the kind: `up`.)
pub fn stands(app: &App, ws: &str) -> bool { matches!(app.hub.status_of(ws).as_deref(), None | Some("stopped" | "stopping" | "deleting" | "deleted")) }
/// Whether the workspace runs, as far as that can be known. The hub has Coder's word for it; a word that is no state — `unknown: …` while Coder is silent — or one of a
/// workspace that is coming up says nothing: the core is asked, which sees the workspace itself. One that does not answer counts as running: the request that follows
/// finds out.
pub async fn up(app: &App, ws: &str) -> bool {
    if stands(app, ws) { return false }
    app.hub.status_of(ws).as_deref() == Some("running") || ask(app.core_get(&format!("/projects/{ws}/agentd"))).await != Err(Off::Stopped)
}
/// Whether the workspace answers.
pub async fn answers(app: &App, ws: &str) -> bool { ask(app.core_get(&format!("/projects/{ws}/agentd"))).await.is_ok() }
/// The owner's limit of spending that stops new turns in this workspace now: what is spent of it, in figures that every language reads; None — none does, or the core does not say.
pub async fn spent_out(app: &App, ws: &str) -> Option<String> {
    let st = ask(app.core_get("/agents/budgets/state")).await.ok()?;
    let b = st.as_array()?.iter().find(|b| b.get("blocked") == Some(&json!(true)) && b.get("scope").and_then(|s| s.as_str()).is_some_and(|s| s == "total" || s == ws))?;
    let usd = |k: &str| b.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Some(format!("${:.2} / ${:.2}", usd("spent"), usd("per_day")))
}

/// Whether the owner has taken the chat into his terminal: it is his then, and a stop would close the terminal (agentd main.rs `session_delete`).
pub fn in_terminal(l: &Look) -> bool { l.info.get("tui").is_some_and(Value::is_string) }
fn list(l: &Look, k: &str) -> Vec<Value> { l.info.get(k).and_then(|q| q.as_array()).cloned().unwrap_or_default() }
/// Whether nothing of this chat goes on by itself, by its record: no process — or one that is idle, with nothing in its queue that the owner's "Stop" does not
/// hold, and no sub-agent and no workflow of the engine's own at work (their results come as another turn). A command left running is no work of the agent's:
/// `left`. The queue of a chat without a process moves for nobody, nor does one the adapter holds for the usage limit of its account (`queue_until`).
pub fn at_rest(l: &Look) -> bool {
    let held = l.info.get("queue_paused") == Some(&json!(true)) || l.info.get("queue_until").is_some_and(Value::is_u64);
    !l.alive || l.status == "idle" && (held || list(l, "queued").is_empty()) && !list(l, "tasks").iter().any(helper)
}
/// Until when (s) the adapter holds the message that ends with `mark` in the queue of the chat, for the usage limit of its account: it goes by itself then. The try before met that limit, and the
/// chat's engine was still coming up when the next was given to it.
pub fn held_till(l: &Look, mark: &str) -> Option<i64> {
    let until = l.info.get("queue_until").and_then(|u| u.as_i64())?.div_euclid(1000);
    (l.alive && list(l, "queued").iter().any(|q| text_of(q).trim_end().ends_with(mark))).then_some(until)
}
/// A command the agent has left running.
pub fn left(l: &Look) -> bool { l.alive && !list(l, "tasks").is_empty() }
/// Whether an agent is at work in a chat, by its record: in a turn, or through its sub-agents.
pub fn busy(info: &Value) -> bool { matches!(word(info, "status"), "starting" | "working" | "waiting") || info.get("tasks").and_then(|t| t.as_array()).is_some_and(|t| t.iter().any(helper)) }
pub(crate) fn helper(t: &Value) -> bool { t.get("task_type").and_then(|x| x.as_str()) == Some("local_agent") || t.get("workflow_name").is_some_and(Value::is_string) }

// ---------- its journal ----------

async fn events(app: &App, ws: &str, chat: &str, since: u64) -> Result<Vec<Value>, Off> { match ask(app.core_get(&format!("{}/events?since={since}&limit={PAGE}&lite=1", at(ws, chat)))).await? { Value::Array(ev) => Ok(ev), _ => Err(Off::Away) } }
/// The first thing `f` finds in the journal behind the number `since`, page by page to the end the record `l` gives it: a workspace may have another page for ever. An end too far away is no answer.
async fn first<T>(app: &App, ws: &str, chat: &str, mut since: u64, l: &Look, mut f: impl FnMut(&Value) -> Option<T>) -> Result<Option<T>, Off> {
    for _ in 0..200 {
        let page = events(app, ws, chat, since).await?;
        if let Some(x) = page.iter().find_map(&mut f) { return Ok(Some(x)) }
        match page.last().map(seq) { Some(s) if page.len() >= PAGE && s > since && s < l.last_seq => since = s, _ => return Ok(None) }
    }
    Err(Off::Away)
}
pub(crate) fn is(e: &Value, kind: &str) -> bool { e.get("kind").and_then(|k| k.as_str()) == Some(kind) }
pub(crate) fn seq(e: &Value) -> u64 { e.get("seq").and_then(|s| s.as_u64()).unwrap_or(0) }
pub(crate) fn word<'a>(e: &'a Value, k: &str) -> &'a str { e.get(k).and_then(|t| t.as_str()).unwrap_or("") }
fn text_of(e: &Value) -> String {
    match e.get("content") { Some(Value::String(s)) => s.clone(), Some(Value::Array(a)) => a.iter().filter(|b| word(b, "type") == "text").map(|b| word(b, "text")).collect::<Vec<_>>().join("\n\n"), _ => String::new() }
}

/// Whether the message `text` is in the chat already, after the number `anchor`: its number in the journal, or the last one there while it waits in the queue.
/// It is known by its last line, which names the run, the step and the try (flowtext.rs): the rest of it may read otherwise by now, when the workflow was
/// given another name. `l` — a look made just before: a message goes from the queue into the journal, never back. (The tail is read in any case: the owner may have edited an older message, and the numbers begin anew
/// where the journal was cut.)
pub async fn told(app: &App, ws: &str, chat: &str, anchor: u64, l: &Look, text: &str) -> Result<Option<u64>, Off> {
    let mark = text.lines().next_back().unwrap_or("");
    let ours = |e: &Value| text_of(e).trim_end().ends_with(mark);
    if list(l, "queued").iter().any(ours) { return Ok(Some(l.last_seq)) }
    first(app, ws, chat, anchor.min(l.last_seq.saturating_sub(TAIL)), l, |e| (is(e, "user") && ours(e)).then(|| seq(e))).await
}

/// How the last turn after a message ended.
#[derive(Debug)]
pub enum End {
    /// no turn has ended since. `cut` — the adapter was started anew meanwhile; `gone` — the last process ended by itself, and the adapter was there to write it down. A chat
    /// without a process and without that word: the adapter went away with it and has not come to this chat yet — it brings them back three at a time, and none it has not
    /// heard for a day. A start the engine has refused counts as gone. `error` — the line it wrote, if it wrote one
    Nothing { cut: bool, gone: bool, error: Option<String> },
    /// `end.text` of a turn that ended well is the agent's last message; `stopped` — by the owner, in the chat; `unfinished` — the engine broke the answer
    /// off at a limit of its own
    Turn { end: TurnEnd, stopped: bool, unfinished: bool },
}
/// What the tail of the journal says of a chat: how its last turn ended, whether the engine goes on by itself, how long the journal is to stand still before a good end is believed (`CALM_SECS`), and whether a
/// command was at work when the turn ended (of Codex alone: of the others the record says so, `left`).
#[derive(Debug)]
pub struct Read { pub end: End, pub on: On, pub calm: i64, pub left: bool, /// the turn is of the chat this one is a copy of: nothing was said here since (agentd session.rs `fork`)
    pub copied: bool, /// the last message is a bot's of this workspace, who has written it here from a chat of his own: when that was (ms; 0 — it does not say; agentd botconv.rs `message`)
    pub by_bot: Option<i64> }
/// What an engine goes on with by itself after the end of a turn: Claude Code is told in a turn of its own that a task it left at work is over. The record of the
/// chat says "at rest" until the first whole answer of that turn (agentd session.rs `turn_begun`), and the turn before it is no answer yet: "I have started them".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum On { No, /// a task is over: the turn begins within a moment, or not at all
    Soon, /// it has begun
    Now }
impl End {
    /// The verdict on the end. A turn that ended well is done, whatever became of its process since; of a failed one by the rules of the routines (steprun.rs),
    /// without the looks a limit is given there: those are the caller's.
    pub fn verdict(&self, l: &Look) -> Option<Verdict> {
        match self {
            End::Nothing { .. } => None,
            End::Turn { end, .. } if !end.errored => Some(Verdict::Done { text: end.text.clone(), denied: vec![] }),
            End::Turn { end, .. } => Some(steprun::verdict(l, Some(end), Some(Held { seq: end.seq, left: 0 }))),
        }
    }
}
/// The end of the last turn after the number `anchor`, by the tail of the journal: the result as steprun.rs reads it, and what a run does not ask for — whose word it was
/// that ended it, the last message by itself, whether the agent goes on.
pub async fn end_of(app: &App, ws: &str, chat: &str, anchor: u64, l: &Look) -> Result<Read, Off> {
    let mut r = end_in(&events(app, ws, chat, anchor.max(l.last_seq.saturating_sub(TAIL))).await?, anchor, l.alive, codex(l));
    // (Codex without a sign-in, say: the record is in `error`, and no `exit` is ever written — agentd session.rs `codex_start_failed`)
    if let End::Nothing { gone, .. } = &mut r.end { *gone |= l.status == "error"; }
    Ok(r)
}
fn codex(l: &Look) -> bool { word(&l.info, "agent") == "codex" }
fn bad(e: &Value) -> bool { e.get("is_error") == Some(&json!(true)) || e.get("stopped") == Some(&json!(true)) }
/// The journal without the commands of the CLI's own, `/cost` or `/compact`: the command, its `init`, its card and its `result` with `num_turns` 0 — no turn has ended, as the adapter counts too, and nobody has answered.
fn turns(ev: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(ev.len());
    for e in ev {
        // (one in which the agent has said something is a turn, whatever its number)
        let spoke = || out.iter().rev().take_while(|x| !matches!(word(x, "kind"), "init" | "result" | "user" | "spawn")).any(|x| is(x, "assistant") && own(x));
        if !is(e, "result") || e.get("num_turns") != Some(&json!(0)) || bad(e) || spoke() { out.push(e.clone()); continue }
        let from = out.iter().rposition(|x| is(x, "result")).map_or(0, |p| p + 1);
        let its: [fn(&Value) -> bool; 3] = [|x| is(x, "init"), |x| x.get("local") == Some(&json!(true)), |x| is(x, "user") && text_of(x).starts_with('/')];
        for f in its { if let Some(p) = out[from..].iter().rposition(f) { out.remove(from + p); } }
    }
    out
}
/// The ids in the blocks of one type of an event: of the calls it makes, of those it answers.
fn ids<'a>(e: &'a Value, kind: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> { e.get("content").and_then(|c| c.as_array()).into_iter().flatten().filter(move |b| word(b, "type") == kind).map(move |b| word(b, key)) }
/// Whose word and whose verdict the end numbered `n` is. For every report the agent has heard while it was at work the engine writes an empty turn behind the one that ended: nothing said, nothing done, nothing wrong.
/// It stands for the turn before it, but never for one before another message.
fn turn_behind(ev: &[Value], mut n: usize) -> usize {
    while word(&ev[n], "text").trim().is_empty() && !bad(&ev[n]) {
        let Some(p) = ev[..n].iter().rposition(|e| is(e, "result")) else { break };
        if ev[p + 1..n].iter().any(|e| is(e, "user") || is(e, "error") || own(e) && (is(e, "assistant") || is(e, "tool_result"))) { break }
        n = p;
    }
    n
}
fn end_in(ev: &[Value], anchor: u64, alive: bool, codex: bool) -> Read {
    let (place, ev) = (ev.iter().rfind(|e| is(e, "result")).map_or(0, seq), &turns(ev)[..]);
    let restart = |e: &Value| is(e, "system") && word(e, "subtype") == "agentd_restart";
    let edge = |e: &Value| is(e, "exit") || is(e, "spawn") || restart(e);
    let n = ev.iter().rposition(|e| is(e, "result"));
    let from = n.map_or(0, |n| n + 1);
    // (up to here the process that wrote the result went on)
    let till = ev[from..].iter().position(edge).map_or(ev.len(), |k| from + k);
    // its tasks: the sub-agents and workflows still at work, whether one of them has ended since the result, and the last end that wakes the agent (one that was stopped does not)
    let (mut open, mut reported, mut woke): (HashSet<&str>, bool, Option<usize>) = Default::default();
    for (i, e) in ev[..till].iter().enumerate() {
        if edge(e) { open.clear(); }
        if !is(e, "task") { continue }
        let (id, status) = (word(e, "task_id"), word(e, "status"));
        if word(e, "subtype") == "task_started" { if helper(e) && e.get("owned_by_subagent") != Some(&json!(true)) { open.insert(id); } continue }
        if word(e, "subtype") != "task_notification" && !matches!(status, "completed" | "failed" | "error" | "stopped" | "killed" | "cancelled") { continue }
        let was = open.remove(id);
        if i >= from && !matches!(status, "stopped" | "killed" | "cancelled") { woke = Some(i); reported |= was; }
    }
    // Codex names no task and marks nothing of a helper's: a call that has not come back is one of theirs when it was made while no turn of the agent's own ran; another one may be a command he has left running
    let (mut theirs, mut left, mut rests) = (false, false, false);
    if codex {
        let life = &ev[ev[..from].iter().rposition(edge).map_or(0, |k| k + 1)..till]; let back: HashSet<&str> = life.iter().flat_map(|e| ids(e, "tool_result", "tool_use_id")).collect();
        for e in life {
            if is(e, "result") || is(e, "user") { rests = is(e, "result"); }
            if ids(e, "tool_use", "id").any(|id| !back.contains(id)) { if rests { theirs = true } else { left = true } }
        }
    }
    let on = match woke.or(n) { Some(k) if alive && till == ev.len() => if theirs || ev[k + 1..].iter().any(|e| is(e, "init")) { On::Now } else if woke.is_some() { On::Soon } else { On::No }, _ => On::No };
    let calm = if codex { HELPERS_SECS } else if ev.iter().any(|e| is(e, "task") || is(e, "user") && !crate::flowtext::marked(&text_of(e))) { CALM_SECS } else { 0 };
    let real = n.map(|n| turn_behind(ev, n));
    let (copied, by_bot) = (ev[from..].iter().any(|e| is(e, "forked")), ev.iter().rfind(|e| is(e, "user")).filter(|e| e.get("from_bot").is_some_and(Value::is_object)).map(|e| e.get("ts").and_then(|t| t.as_i64()).unwrap_or(0)));
    if let (Some(mut end), Some(n)) = (real.and_then(|n| steprun::end_of(&ev[..=n], anchor)), real) {
        let stopped = ev[n].get("stopped") == Some(&json!(true));
        // (an answer the agent went on after is none when its process went in the middle of that)
        let more = if codex { theirs } else { reported || !open.is_empty() || ev[from..till].iter().any(|e| is(e, "init") || own(e) && (is(e, "assistant") || is(e, "tool_result"))) };
        if stopped || end.errored || !more || alive && till == ev.len() {
            // (of a failed turn the result's own text is the reason; of a good one it may be all the agent said on the way, pasted together. Codex gives the last message there, and what stands before it may be a helper's)
            if let Some(said) = last_text(&ev[..n]).filter(|_| !end.errored && !codex) { end.text = said; }
            // (its place is that of the very last one: a later try counts from behind it)
            end.seq = place;
            return Read { end: End::Turn { stopped, unfinished: end.subtype.contains("max_tokens") || end.subtype.contains("max_turns"), end }, on, calm, left, copied, by_bot }
        }
    }
    let cut = ev[from..].iter().any(restart);
    // (somebody may have brought the chat back since, the owner for a question of his own)
    let gone = ev[from..].iter().rfind(|e| if alive { is(e, "exit") } else { edge(e) }).is_some_and(|e| is(e, "exit"));
    // (… or its word that it has given a message of the queue up: that one has a text beside it)
    let words = |e: &Value| if is(e, "error") { Some(word(e, "message").to_string()) } else { let d = e.get("data").filter(|d| word(e, "subtype") == "agent_note" && d.get("text").is_some())?; Some(word(d, "message").to_string()) };
    Read { end: End::Nothing { cut, gone, error: ev.iter().rev().take_while(|e| !is(e, "user")).find_map(words) }, on, calm, left, copied, by_bot }
}
/// Not of a sub-agent, not a line of our own.
pub(crate) fn own(e: &Value) -> bool { e.get("parent_tool_use_id").is_none_or(Value::is_null) && e.get("local") != Some(&json!(true)) }
/// Whether an agent is at work in a chat: by its record, or by its journal — of a turn the engine has begun by itself the record says nothing before the first whole answer. A chat that is gone, or whose
/// journal does not read, holds nobody.
pub async fn goes_on(app: &App, ws: &str, chat: &str) -> Result<bool, Off> {
    let calm = |e: Off| if matches!(e, Off::Away | Off::Core(_) | Off::Stopped) { Err(e) } else { Ok(false) };
    let l = match look(app, ws, chat, &json!({})).await { Ok(l) => l, Err(e) => return calm(e) };
    if !l.alive || !at_rest(&l) { return Ok(l.alive) }
    match events(app, ws, chat, l.last_seq.saturating_sub(TAIL)).await { Ok(ev) => Ok(end_in(&ev, 0, true, codex(&l)).on == On::Now), Err(e) => calm(e) }
}
/// Whether the last message in the chat is one of run `n`, by its last line, and not the owner's. One he has edited is his, whatever its last line: the adapter cuts the journal before it and says so; until it comes
/// the last one there is an older one.
pub async fn last_is_ours(app: &App, ws: &str, chat: &str, n: i64) -> Result<bool, Off> {
    let l = look(app, ws, chat, &json!({})).await?;
    let ev = events(app, ws, chat, l.last_seq.saturating_sub(TAIL)).await?;
    let last = ev.iter().rfind(|e| is(e, "user")).map(text_of).unwrap_or_default();
    let edited = ev.iter().rposition(|e| is(e, CUT)).is_some_and(|k| ev[k..].iter().find(|e| is(e, "user")).is_none_or(|e| text_of(e) == last));
    Ok(!edited && last.trim_end().lines().next_back().is_some_and(|t| t.starts_with(&format!("(run {n}, step "))))
}
/// The owner has edited a message: the journal ends before it, and goes on with the new one (agentd session.rs `edit`).
const CUT: &str = "history_truncated";
/// Whether the owner has written in the chat, at any time, or what he wrote waits in its queue. Every message of a run says itself whose it is (flowtext.rs `marked`), also after its row is gone; the same one a
/// second time is his — he has sent it again —, unless the core's account pool has repeated it (`retry:` of the adapter): by their number alone the pool's would pass for his.
pub async fn written_in(app: &App, ws: &str, chat: &str, l: &Look) -> Result<bool, Off> {
    let mut ours: HashSet<String> = HashSet::new();
    let mut his = |e: &Value| { let t = text_of(e); !crate::flowtext::marked(&t) || !ours.insert(t) && !word(e, "qid").starts_with("retry:") };
    let found = first(app, ws, chat, 0, l, |e| (is(e, CUT) || is(e, "user") && his(e)).then_some(())).await?;
    Ok(found.is_some() || list(l, "queued").iter().any(his))
}
/// Who has taken the chat of a paused try on since the number `anchor`. The core's account pool repeats the last message word for word, so it ends with `mark`, the line every
/// message of a try ends with (flowtext.rs): that turn is this very try — `works`, it is still at it. A turn the owner began is his own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Taken { ByNobody, ByPool { works: bool }, ByOwner }
pub async fn taken_on(app: &App, ws: &str, chat: &str, anchor: u64, mark: &str, l: &Look) -> Result<Taken, Off> {
    let ev = events(app, ws, chat, anchor.max(l.last_seq.saturating_sub(TAIL))).await?;
    let ours = |e: &Value| text_of(e).trim_end().ends_with(mark);
    let Read { end, on, .. } = end_in(&ev, anchor, l.alive, codex(l));
    let busy = !at_rest(l) || on != On::No;
    let pool = list(l, "queued").iter().any(ours) || ev.iter().rfind(|e| is(e, "user")).is_some_and(ours);
    Ok(match (busy, pool) { (true, false) => Taken::ByOwner, (true, true) => Taken::ByPool { works: true }, (false, true) if matches!(&end, End::Turn { end, stopped: false, .. } if !end.errored) => Taken::ByPool { works: false }, _ => Taken::ByNobody })
}
/// The last message of the agent among `ev`: its text after the last call of a tool, whatever stands behind it.
pub(crate) fn last_text(ev: &[Value]) -> Option<String> {
    let mut said: Vec<String> = Vec::new();
    for e in ev.iter().rev() {
        if is(e, "result") { break }
        let own = is(e, "assistant") && own(e);
        let t = if own { text_of(e) } else { String::new() };
        let call = || e.get("content").and_then(|c| c.as_array()).is_some_and(|c| c.iter().any(|b| word(b, "type") == "tool_use"));
        if !t.trim().is_empty() { said.push(t) } else if !said.is_empty() && (is(e, "tool_result") || is(e, "user") || own && call()) { break }
    }
    said.reverse();
    (!said.is_empty()).then(|| said.join("\n\n"))
}
/// The last message of a chat at rest behind event `floor`, of whatever turn; empty — there is none. None — the agent goes on by itself.
pub async fn last_message(app: &App, ws: &str, chat: &str, l: &Look, floor: u64) -> Result<Option<String>, Off> {
    let mut ev = turns(&events(app, ws, chat, l.last_seq.saturating_sub(TAIL)).await?);
    if end_in(&ev, 0, l.alive, codex(l)).on != On::No { return Ok(None) }
    ev.retain(|e| seq(e) > floor);
    // (what stands between two ends of Codex may be a helper's)
    if codex(l) { return Ok(Some(ev.iter().rev().filter(|e| is(e, "result") && e.get("is_error") != Some(&json!(true))).map(|e| word(e, "text").to_string()).find(|t| !t.trim().is_empty()).unwrap_or_default())) }
    let mut upto = ev.len();
    loop {
        if let Some(t) = last_text(&ev[..upto]) { return Ok(Some(t)) }
        let Some(n) = ev[..upto].iter().rposition(|e| is(e, "result")) else { return Ok(Some(String::new())) };
        upto = n;
    }
}

// ---------- its price ----------

/// What a chat has cost by now: `approx` — counted from tokens by the price table, for the engine names no price; `unpriced` — some of the work is not in the sum.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost { pub usd: f64, pub approx: bool, pub unpriced: bool }
/// The row of the table with a price for the model, by its name or by the names it goes by at the gate.
fn row<'a>(prices: &'a Value, model: &str) -> Option<&'a Value> { price_keys(model).into_iter().find_map(|k| prices.get(&k).filter(|r| r.get("input").is_some_and(Value::is_number))) }
pub fn cost_of(prices: &Value, info: &Value) -> Cost {
    let named = info.pointer("/usage/cost_usd").and_then(|c| c.as_f64()).unwrap_or(0.0);
    // (Claude Code alone names a price: a chat on another engine that has one was moved, and what it has cost since cannot be told apart in the record)
    if named > 0.0 { let moved = !matches!(word(info, "agent"), "" | "claude"); return Cost { usd: named, approx: moved, unpriced: moved } }
    let n = |k: &str| info.pointer(&format!("/usage/{k}")).and_then(|x| x.as_u64()).unwrap_or(0);
    let t = Tokens { input: n("input"), output: n("output"), cache_read: n("cache_read"), cache_write: n("cache_create") };
    // (Claude Code names the price of every turn: one that a limit or the network refused at once cost nothing, and that is known)
    if !t.any() { return Cost { unpriced: n("turns") > 0 && word(info, "agent") != "claude", ..Default::default() } }
    let Some(row) = info.get("model").and_then(|m| m.as_str()).and_then(|m| row(prices, m)) else { return Cost { unpriced: true, ..Default::default() } };
    let p = |k: &str| row.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Cost { usd: estimate(&t, &Price { input: p("input"), output: p("output"), cache_read: p("cache_read"), cache_write: p("cache_write") }), approx: true, unpriced: info.get("agent").and_then(|a| a.as_str()) == Some("codex") }
}
/// Whether a limit of money can hold a step on this engine and model: Claude Code names its price itself; Oh My Pi reports nothing to count, and Codex the last request of a
/// turn alone, in every chat but a bot's (agentd bots.rs `turn_spent`); with no model named nothing is known before the turn.
pub fn priced(prices: &Value, engine: &str, model: &str) -> bool { match engine { "claude" => true, "omp" | "codex" => false, _ => model.is_empty() || row(prices, model).is_some() } }

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of the core and of the adapter, as they come through `core_call`, to the one thing each of them means for a step.
    #[test]
    fn a_refusal_is_told_by_its_number_and_whose_it_is() {
        let of = |s: &str| off(&anyhow::anyhow!("{s}").context("the chat is unavailable"));
        for (said, want) in [
            ("the core does not answer: error sending request for url (http://127.0.0.1:7100/x)", Off::Away), ("core 502: agentd does not answer: timeout", Off::Away), ("core 504: ", Off::Away), ("core 404: workspace ws not found", Off::Away), ("core 404: project ws not found", Off::Away),
            ("core 500: workspace ws has no IP yet", Off::Core("workspace ws has no IP yet".into())), ("core 500: incus GET /1.0/instances?recursion=2: client error (Connect): tcp connect error", Off::Core("incus GET /1.0/instances?recursion=2: client error (Connect): tcp connect error".into())), ("core 404: account anthropic-1 not found", Off::No("account anthropic-1 not found".into())), ("core 502: agentd: the answer is over the limit of 16 MiB", Off::No("the answer is over the limit of 16 MiB".into())),
            ("core 500: workspace ws is not running", Off::Stopped), ("core 404: agentd: 404 — chat not found", Off::Gone), ("core 500: agentd: 500 — the chat is not running — resume it", Off::Asleep),
            ("core 402: the daily limit of $5.00 in total is used up", Off::Spent("the daily limit of $5.00 in total is used up".into())), ("core 500: agentd: 500 — codex: No such\nfile", Off::No("codex: No such file".into())), ("core 400: an extra field", Off::No("an extra field".into())),
        ] { assert_eq!(of(said), want, "{said}"); }
    }

    /// The last message: after the last call of a tool, not what was said on the way, not a sub-agent's, not our own line.
    #[test]
    fn the_last_message_is_what_was_said_after_the_last_tool() {
        let say = |t: &str| json!({ "kind": "assistant", "content": [{ "type": "text", "text": t }] });
        let call = json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t", "name": "Bash" }] });
        let (back, user, result) = (json!({ "kind": "tool_result", "content": [] }), json!({ "kind": "user", "content": "x" }), json!({ "kind": "result", "text": "all" }));
        let sub = json!({ "kind": "assistant", "parent_tool_use_id": "t", "content": [{ "type": "text", "text": "helper" }] });
        let own = json!({ "kind": "assistant", "local": true, "content": [{ "type": "text", "text": "ours" }] });
        let t = |ev: &[&Value]| last_text(&ev.iter().map(|e| (*e).clone()).collect::<Vec<_>>());
        assert_eq!(t(&[&user, &say("I look."), &call, &back, &say("It is"), &say("done.")]).as_deref(), Some("It is\n\ndone."));
        assert_eq!(t(&[&user, &say("The answer."), &call, &back]).as_deref(), Some("The answer."), "a tool after it does not take it away");
        assert_eq!(t(&[&user, &say("Good."), &sub, &own]).as_deref(), Some("Good."));
        assert_eq!((t(&[&user, &call, &back]), t(&[&say("old"), &result, &user])), (None, None));
    }

    /// What the journal says of the end of a turn: an answer the agent goes on after, by itself, is none when its process goes in the middle of that; and who wrote the end of it.
    #[test]
    fn the_end_of_a_turn_is_read_from_the_journal() {
        let e = |k: &str| json!({ "kind": k }); let (result, init, spawn, exit, restart) = (json!({ "kind": "result", "seq": 9, "text": "ok" }), e("init"), e("spawn"), e("exit"), json!({ "kind": "system", "subtype": "agentd_restart" }));
        let task = |sub: &str, id: &str, status: &str, kind: &str| json!({ "kind": "task", "subtype": sub, "task_id": id, "status": status, "task_type": kind });
        let (began, command, over, killed) = (task("task_started", "h", "running", "local_agent"), task("task_started", "c", "running", "local_bash"), |id: &str| task("task_notification", id, "completed", ""), task("task_updated", "h", "killed", ""));
        let said = |ev: &[&Value], alive: bool| { let ev: Vec<Value> = ev.iter().map(|e| (*e).clone()).collect(); let Read { end, on, .. } = end_in(&ev, 0, alive, false); (match end { End::Turn { .. } => "end", End::Nothing { cut: true, .. } => "cut", End::Nothing { gone: true, .. } => "gone", _ => "nothing" }, on) };
        assert_eq!([said(&[&result], true), said(&[&result, &exit], false), said(&[&init, &result, &exit, &spawn, &init], true), said(&[&result, &restart, &spawn, &init], true)], [("end", On::No); 4], "an answer nothing followed; other engines say `init` at their start");
        assert_eq!([said(&[&began, &result, &over("h")], true).1, said(&[&command, &result, &over("c")], true).1, said(&[&result, &over("h"), &init], true).1, said(&[&result, &init], true).1, said(&[&began, &result, &killed], true).1], [On::Soon, On::Soon, On::Now, On::Now, On::No]);
        // … a report that came, a helper still at work, a turn begun, when the process went; a command that ended is no report
        assert_eq!([said(&[&began, &result, &over("h"), &exit], false).0, said(&[&began, &result, &restart], false).0, said(&[&result, &init, &exit], false).0, said(&[&command, &result, &over("c"), &exit], false).0, said(&[&began, &over("h"), &result, &exit], false).0], ["gone", "cut", "gone", "end", "end"]);
        // nobody wrote the end of it: the adapter went too, once more after a restart as well
        assert_eq!([said(&[&init], false).0, said(&[&restart, &spawn], false).0, said(&[&spawn, &exit], false).0, said(&[&exit, &spawn], false).0], ["nothing", "cut", "gone", "nothing"]);
        // … somebody has brought it back since its process ended
        assert_eq!([said(&[&init, &exit, &spawn], true).0, said(&[&init, &exit, &restart, &spawn], true).0], ["gone", "cut"]);
        let stopped = json!({ "kind": "result", "stopped": true }); assert_eq!(said(&[&began, &stopped, &exit], false).0, "end", "the owner's stop is an end");
        // an empty turn behind it, for a report the agent has heard already: the word and the verdict are those of the turn before, the place is the last one's. Never of a turn before another message, nor
        // when the last one did something and said nothing
        let of = |ev: &[&Value]| { let ev: Vec<Value> = ev.iter().map(|e| (*e).clone()).collect(); let r = end_in(&ev, 0, true, false); match r.end { End::Turn { end, stopped, .. } => (end.text, end.errored, stopped, end.seq), e => panic!("{e:?}") } };
        let (both, nil, call) = (json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Both." }] }), json!({ "kind": "result", "seq": 11, "text": "" }), json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t", "name": "Bash" }] }));
        let ended = |more: Value| { let mut r = json!({ "kind": "result", "seq": 9, "text": "all" }); for (k, v) in more.as_object().unwrap() { r[k] = v.clone(); } r };
        let at = |t: &str, bad, stopped| (t.to_string(), bad, stopped, 11);
        assert_eq!([of(&[&both, &ended(json!({})), &init, &nil]), of(&[&both, &ended(json!({})), &init, &nil, &init, &nil]), of(&[&both, &ended(json!({ "is_error": true, "text": "429" })), &init, &nil]), of(&[&both, &ended(json!({ "stopped": true })), &init, &nil])], [at("Both.", false, false), at("Both.", false, false), at("429", true, false), at("Both.", false, true)]);
        assert_eq!([of(&[&both, &ended(json!({})), &e("user"), &init, &nil]), of(&[&both, &ended(json!({})), &init, &call, &nil])], [at("", false, false), at("", false, false)]);
        // a command of the CLI's behind it or in front of it is no turn; one in which the agent has spoken is, though its number says none
        let (none, card, cost) = (json!({ "kind": "result", "seq": 11, "text": "$0.25", "num_turns": 0 }), json!({ "kind": "assistant", "local": true, "content": [{ "type": "text", "text": "$0.25" }] }), json!({ "kind": "user", "content": "/cost" }));
        assert_eq!([of(&[&both, &ended(json!({})), &cost, &init, &card, &none]), of(&[&both, &ended(json!({})), &cost, &card, &none]), of(&[&both, &ended(json!({ "is_error": true, "text": "429" })), &cost, &init, &card, &none]), of(&[&ended(json!({})), &init, &both, &none])], [at("Both.", false, false), at("Both.", false, false), at("429", true, false), at("Both.", false, false)]);
        assert_eq!([said(&[&cost, &init, &card, &none], true).0, said(&[&init, &both, &exit, &spawn, &cost, &card, &none], true).0], ["nothing", "gone"]);
        // a good end is believed at once, or a little later: a sub-agent was at work in it, the owner has written into it, it is one of Codex
        let calm = |ev: &[&Value], codex: bool| { let r = end_in(&ev.iter().map(|e| (*e).clone()).collect::<Vec<_>>(), 0, true, codex); assert_eq!(r.on, On::No); r.calm };
        let (ours, his) = (json!({ "kind": "user", "content": "x\n(run 1, step s2, try 1)" }), json!({ "kind": "user", "content": "and the docs" }));
        assert_eq!([calm(&[&ours, &both, &result], false), calm(&[&ours, &began, &over("h"), &both, &result], false), calm(&[&ours, &his, &both, &result], false), calm(&[&ours, &both, &result], true)], [0, CALM_SECS, CALM_SECS, HELPERS_SECS]);
    }

    /// A price the engine names is taken; tokens are counted by the table under any name of the model; a row of zeroes is a price, no row is none.
    #[test]
    fn what_a_chat_has_cost() {
        let prices = json!({ "kimi-k3": { "input": 1.0, "output": 2.0 }, "own": { "input": 0, "output": 0 }, "nameless": { "context": 1000 } });
        let c = |v: Value| { let c = cost_of(&prices, &v); (c.usd, c.approx, c.unpriced) };
        let used = |m: &str| json!({ "model": m, "usage": { "turns": 1, "input": 1_000_000, "output": 500_000 } });
        assert_eq!(c(json!({ "model": "claude-x", "usage": { "cost_usd": 0.31, "input": 5 } })), (0.31, false, false));
        assert_eq!(["claude", "omp"].map(|e| c(json!({ "agent": e, "usage": { "turns": 1, "cost_usd": 0.0 } }))), [(0.0, false, false), (0.0, false, true)], "a turn refused at once is free where the engine names its price");
        assert_eq!(["claude", "codex"].map(|e| c(json!({ "agent": e, "model": "kimi-k3", "usage": { "turns": 2, "cost_usd": 0.31, "input": 4_000_000, "output": 200_000 } }))), [(0.31, false, false), (0.31, true, true)], "a chat taken from Claude Code to Codex has cost more than the first of them has named");
        assert_eq!((c(used("kimi-k3")), c(used("agentverse-gate/kimi-k3")), c(used("own"))), ((2.0, true, false), (2.0, true, false), (0.0, true, false)));
        assert_eq!((c(used("nameless")), c(used("who")), c(json!({ "usage": { "turns": 2 } })), c(json!({ "usage": {} }))), ((0.0, false, true), (0.0, false, true), (0.0, false, true), (0.0, false, false)));
        assert_eq!([("claude", "x"), ("omp", "kimi-k3"), ("pi", "agentverse-gate/kimi-k3"), ("pi", "who"), ("pi", ""), ("codex", "kimi-k3")].map(|(e, m)| priced(&prices, e, m)), [true, false, true, false, true, false]);
        assert_eq!(c(json!({ "agent": "codex", "model": "kimi-k3", "usage": { "turns": 1, "input": 1_000_000, "output": 500_000 } })), (2.0, true, true), "the last request of a turn is a part of it");
    }
}
