//! One agent step: a chat is made in a workspace and gets its task, is looked at from time to time, and its turn is judged when it is over. The runs of the
//! routines (routines.rs) go this way; the steps of the workflows are to go by the same code.
//!
//! Nothing is kept here between two calls and nobody is told anything: what a call needs comes in as arguments, what it learned goes out as a value. So the
//! caller may follow a chat in a task of its own, as the watcher of a run does, or keep it as a row it comes back to — after a restart it looks again. The
//! rows themselves, the limits of money and time, the retries, the memory, the mail and every word to the owner are the caller's.
//!
//! `body` → `open` → `give`, then `look` as often as it takes, then `judge`. Between `open` and `give` the caller has the chat's id and the chat has no task yet:
//! the moment to write the id down. An error says what did not come about in the words a run is closed with (`{:#}`); its root cause is the core's own answer.
//!
//! `judge` is for a chat that has had one task. In one that goes on a caller knows its message by its number in the journal (`give` says where it comes from): it
//! reads the journal itself, has `end_of` find the end of that message there and `verdict` say what it comes to, and stops the chat when that is due.
use crate::App;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

/// Workspace home (the cwd of runs without a "workplace"; chat.rs keeps the chat
/// directories there too).
pub const HOME: &str = "/home/coder";
/// Looks a turn that hit a limit is left alone before it is closed as failed, one every ten seconds (routines.rs `WATCH_SECS`): the core's account pool
///  may take the session over — stop it, resume it on a free account and repeat the request. That takes the core
/// from a few seconds to over a minute (its own poll, the limit lookups of the pool accounts, the stop, the resume). A
/// takeover later than this is caught when the retry comes due (routines.rs `retry`).
const FAILOVER_LOOKS: u32 = 9;

fn short(s: &str, n: usize) -> String { let t: String = s.chars().take(n).collect(); if s.chars().count() > n { t + "…" } else { t } }

// ---------- the start ----------

/// What a chat is started with.
pub struct Start<'a> {
    pub engine: &'a str,
    pub title: &'a str,
    /// the engine's own word: what the owner's choice of a mode comes to on an engine is a table of the caller's (routines.rs `permission_mode`)
    pub permission_mode: &'a str,
    /// a directory of the workspace home, as `clean_place` gives it (empty — the home itself)
    pub place: &'a str,
    pub model: Option<&'a str>,
    /// None — the core's own choice; empty — no account, the project's gate (as in the chat of a bot: bots.rs `session_body`)
    pub account: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// tool rules; they go to the engines that take them
    pub allow: &'a [String],
    pub deny: &'a [String],
}

/// The body of `POST …/sessions` for it. `origin`: agentd keeps it with the conversation, so a bot that reads the workspace's
/// conversations is told this one was started by a run, not by the owner (agentd botconv.rs); an older agentd takes no notice
/// of it.
pub fn body(app: &App, s: &Start<'_>) -> Value {
    let mut body = json!({ "agent": s.engine, "title": s.title, "permission_mode": s.permission_mode, "origin": "routine" });
    if !s.place.is_empty() { body["cwd"] = json!(format!("{HOME}/{}", s.place)); }
    if let Some(m) = s.model.filter(|m| !m.is_empty()) {
        body["model"] = json!(m);
        // context window from the price catalog (Settings → Routes): Codex gets it as model_context_window
        if let Some(c) = crate::api::settings_value(app).get("prices").and_then(|p| p.get(crate::prices::base_id(m))).and_then(|r| r.get("context")).and_then(|c| c.as_u64()) { body["context_window"] = json!(c); }
    }
    if let Some(a) = s.account { body["account"] = json!(a); }
    if let Some(e) = s.effort.filter(|e| !e.is_empty()) { body["effort"] = json!(e); }
    // tool rules: Claude takes them as flags, Antigravity as its permissions (agentd translates them, agy.rs)
    if matches!(s.engine, "claude" | "antigravity") {
        let clean = |l: &[String]| -> Vec<String> { l.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() };
        let (allow, deny) = (clean(s.allow), clean(s.deny));
        if !allow.is_empty() { body["allowed_tools"] = json!(allow); }
        if !deny.is_empty() { body["disallowed_tools"] = json!(deny); }
    }
    body
}

/// Agent workplace: a relative path inside the workspace home without "..", absolute paths and
/// "~".
pub fn clean_place(p: &str) -> Result<String> {
    let t = p.trim().trim_matches('/').trim();
    if t.is_empty() { return Ok(String::new()); }
    if t.starts_with('~') || t.split('/').any(|c| c == ".." || c.is_empty()) || t.chars().any(|c| c.is_control() || c == '\\') { bail!(said!("the place of work must be a relative path inside the workspace, for example `apps/site`")); }
    Ok(t.to_string())
}

/// The chat is made: its id.
pub async fn open(app: &App, project: &str, body: &Value) -> Result<String> {
    let created = app.core_post(&format!("/projects/{project}/sessions"), body).await.context(said!("the chat was not created"))?;
    // the id is the workspace's word: one that is not plain is used for nothing — no task, and no DELETE to clean up
    // : such a path could name another project
    crate::ids::session_id(&created)
}

/// The task goes to the chat `open` has made. What the adapter answers: the journal's event of the message, with its `seq`, or `{"queued": {"id": …}}` while
/// the engine is still starting — the event will have that id then (`qid`). A chat that got no task is stopped, not left idle in the workspace. For a new chat
/// alone: one that has a turn behind it and no process any more would be removed by that stop. A chat that a caller finds in its row after a restart, and no
/// message with it, may have lost its process as well: its task was refused and it was stopped just then. So it is looked at first (`look`). Without a process
/// it takes no message, its start has failed: the task given again is refused again, and the second stop removes the chat.
pub async fn give(app: &App, project: &str, sid: &str, text: &str) -> Result<Value> {
    match app.core_post(&format!("/projects/{project}/sessions/{sid}/prompt"), &json!({ "content": text })).await {
        Ok(v) => Ok(v),
        Err(e) => { stop(app, project, sid).await; Err(e.context(said!("the task was not sent"))) }
    }
}

/// The chat's process is stopped; the chat stays with its journal (opens in Thread, can be resumed). Only for a chat that has a process: the DELETE of one that
/// has none removes it (agentd main.rs `session_delete`).
pub async fn stop(app: &App, project: &str, sid: &str) {
    if let Err(e) = app.core_delete(&format!("/projects/{project}/sessions/{sid}")).await { tracing::debug!("stopping chat {sid}: {e:#}"); }
}

// ---------- a look ----------

/// What one look at a chat showed.
#[derive(Debug, Default)]
pub struct Look {
    /// the adapter's record of the chat, as it came
    pub info: Value,
    /// the requests that wait for an answer
    pub pending: Vec<Value>,
    pub status: String,
    pub alive: bool,
    /// all turns of the chat, in dollars: the engine's own count, or its tokens by the price table
    pub cost: f64,
    pub turns: u64,
    pub last_seq: u64,
    /// the agent has answered and is at rest, and nothing it left in the background is at work. It is said of the chat, not of a turn: a chat that is given
    /// another task is finished still until it begins it
    pub finished: bool,
    /// its last turn was cut by a restart of the workspace's adapter, and nothing has been said since: it is at rest, and its answer does not come
    pub cut: bool,
}
/// The words of a turn cut so.
pub const CUT: crate::i18n::Text = text!("the turn was cut off by a restart of the workspace's agent");

/// The chat could not be looked at. `gone` — the core says itself that there is no such chat, or no such workspace; the root cause of `why` tells which: of a
/// chat it is the adapter's word (`core 404: agentd: 404 — …`). Otherwise the core or the workspace does not answer now.
#[derive(Debug)]
pub struct Away { pub gone: bool, pub why: anyhow::Error }

/// The chat as it is now. `prices` — the price table of the settings.
pub async fn look(app: &App, project: &str, sid: &str, prices: &Value) -> Result<Look, Away> {
    let info = match app.core_get(&format!("/projects/{project}/sessions/{sid}")).await {
        Ok(v) => v,
        // "core 404: …" is the core's own answer; a 404 inside some other error text
        // (a session id, a URL) is not
        Err(e) => return Err(Away { gone: crate::i18n::en(&e).starts_with("core 404"), why: e.context(said!("the chat is unavailable")) }),
    };
    let i = info.get("info").cloned().unwrap_or(info.clone());
    let status = i.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
    let alive = i.get("alive").and_then(|a| a.as_bool()).unwrap_or(false);
    // an engine that reports no cost (Codex, pi, Antigravity) is priced by its tokens: a run budget must stop it too
    let mut cost = i.pointer("/usage/cost_usd").and_then(|c| c.as_f64()).unwrap_or(0.0);
    if cost <= 0.0 { cost = estimate_cost(prices, i.get("model").and_then(|m| m.as_str()), i.get("usage").unwrap_or(&Value::Null)); }
    // the headless process does not exit by itself after a turn (the session is "ready" and waits for the next message): a finished turn is
    // the end of the step
    let turns = i.pointer("/usage/turns").and_then(|t| t.as_u64()).unwrap_or(0);
    let answered = i.get("last_text").and_then(|t| t.as_str()).map(|t| !t.trim().is_empty()).unwrap_or(false);
    // background tasks after the answer (background Bash, Agent, Workflow) — the step is still going
    let background = i.get("background").and_then(|b| b.as_u64()).unwrap_or(0);
    let finished = alive && status == "idle" && background == 0 && (turns >= 1 || answered);
    let last_seq = i.get("last_seq").and_then(|s| s.as_u64()).unwrap_or(0);
    let pending = info.get("pending").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let cut = alive && status == "idle" && crate::hub::cut(&i);
    Ok(Look { info: i, pending, status, alive, cost, turns, last_seq, finished, cut })
}

/// Cost of a session for an engine that reports none (Codex, pi, Antigravity): tokens by the price catalogue. Without it a
/// run budget never stopped such an agent. The arithmetic is `shared`'s — the workspace adapter estimates the turns of a
/// bot by the same code (agentd bots.rs).
pub fn estimate_cost(prices: &Value, model: Option<&str>, usage: &Value) -> f64 {
    let Some(p) = model.and_then(|m| prices.get(crate::prices::base_id(m)).or_else(|| prices.get(m))) else { return 0.0 };
    let n = |k: &str| usage.get(k).and_then(|x| x.as_f64()).filter(|x| *x > 0.0).map(|x| x as u64).unwrap_or(0);
    let price = |k: &str| p.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    cloudos_shared::cost::estimate(&cloudos_shared::cost::Tokens { input: n("input"), output: n("output"), cache_read: n("cache_read"), cache_write: n("cache_create") },
        &cloudos_shared::cost::Price { input: price("input"), output: price("output"), cache_read: price("cache_read"), cache_write: price("cache_write") })
}

// ---------- the verdict ----------

/// A limit that is being waited out: the turn that hit it, by the `seq` of its result, and the looks it is still left alone for. The caller keeps it from one
/// look to the next — two numbers of a row, if it keeps rows. It is looks that are counted, not time: a caller that looks more often than the watcher of a run
/// does hands on the one it had until ten seconds have passed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held { pub seq: u64, pub left: u32 }

/// What a turn that is over comes to.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Nothing is decided yet: the turn hit a limit, and the core's account pool is given time to take the chat over.
    Wait(Held),
    /// Nor here: the chat has no process, and nobody has said that it ended — its adapter is being started anew (`may_come_back`). For a `patient` caller of `judge` alone.
    Away,
    /// `kind`: limit | provider | restart — `again`, worth another try after a pause —, error | stopped (its process went before there was an answer).
    Failed { kind: &'static str, again: bool, why: String },
    /// `denied` — what the engine declined on the way (`TurnEnd::denied`).
    Done { text: String, denied: Vec<String> },
}

/// The verdict on a turn that is over: the chat's process is gone, or the caller takes the chat for finished. The order is a rule. The journal comes first: one
/// that does not read is an error, nothing is decided at this look, and the chat is not stopped. Then a limit has its looks: a chat stopped before them would
/// die under the pool that is taking it over. Only then is the process of a chat that still has one stopped.
///
/// For a chat of one task: it goes by the last result of the chat. In one that was given another task that may still be the end of the task before — its old
/// answer would be taken for the new one, and the stop would cut the new turn off.
///
/// A turn a restart has cut (`Look::cut`) has no end to read: the result before it, if there is one, is not its own.
///
/// `patient` — the caller looks again at a chat that may only be on its way back: a turn that a restart is cutting at this moment is no run stopped before its answer
/// (true — the look before has found work left beside a turn that was over).
pub async fn judge(app: &App, project: &str, sid: &str, l: &Look, held: Option<Held>, patient: Option<bool>) -> Result<Verdict> {
    if l.cut { stop(app, project, sid).await; return Ok(Verdict::Failed { kind: "restart", again: true, why: CUT.into() }) }
    let ev = tail(app, project, sid, l.last_seq).await.context(said!("the journal of the chat is unavailable"))?;
    if patient.is_some_and(|left| may_come_back(l, &ev, left)) { return Ok(Verdict::Away) }
    let end = end_of(&ev, 0);
    let mut v = verdict(l, end.as_ref(), held);
    if matches!(v, Verdict::Wait(_)) { return Ok(v) }
    if l.alive { stop(app, project, sid).await; }
    // a result without a text: what the agent said last is the answer
    if let Verdict::Done { text, .. } = &mut v {
        if text.trim().is_empty() { *text = final_text(app, project, sid, l.last_seq).await.or_else(|| l.info.get("last_text").and_then(|t| t.as_str()).map(str::to_string)).unwrap_or_default(); }
    }
    Ok(v)
}

/// Whether the adapter may still bring back the chat that has no process now: it has gone with the process — its journal, whose tail is `ev`, ends in the middle of a turn and
/// has no word of an end — and comes to the chats of before a few at a time, two seconds after it answers again (agentd main.rs, session.rs `resume_live`). `left` — work was
/// left beside the last turn: its result is no end then. A chat whose start the engine has refused is over: `error`, and no `exit` is ever written.
fn may_come_back(l: &Look, ev: &[Value], left: bool) -> bool {
    let kind = |e: &Value| e.get("kind").and_then(|k| k.as_str()).unwrap_or("").to_string();
    if l.alive || l.status == "error" || ev.is_empty() { return false }
    // (of a long turn the tail has not even its start)
    match ev.iter().map(kind).rfind(|k| matches!(k.as_str(), "spawn" | "exit" | "result")).as_deref() { Some("exit") => false, Some("result") => left, _ => true }
}

/// The reason of a turn that broke when nobody has named one: words of our own. (What a workflow shows of a fall is somebody's words or none, flowrun.rs.)
pub const NO_WORDS: crate::i18n::Text = text!("the process ended with an error");
/// The verdict without a request: by the look and by the end of the turn as the journal has it. `judge` takes the last result of the chat; a caller that knows
/// which message is its own has the end of that one found (`end_of`) and asks here.
///
/// None — there is no result — does not mean that the turn goes on. It is judged by the rule of a run: a chat that has a process, or a counted turn, and is not in
/// the state `error` is `Done`, with an empty text (`judge` looks for the last words then). So a caller with a message of its own asks once the end of that one
/// is there, and not before: a turn cut by a restart has none, and would pass for done with nothing said. Nor does it matter here how the engine calls an end
/// that is no error (`TurnEnd::subtype`): an answer broken off at a limit of the engine's own (`max_tokens`) or `interrupted` is `Done` too. And that the owner
/// stopped the turn (`stopped` in the event, agentd session.rs `record_result_with`) is not read at all: its end is what the engine makes of it.
pub fn verdict(l: &Look, end: Option<&TurnEnd>, held: Option<Held>) -> Verdict {
    // The outcome is the turn's own `result`. A turn cut by a provider error leaves the session "idle" like any other, and a run cut so used to be
    // recorded as done, with the error text as its summary and in the memory.
    let errored = l.status == "error" || end.map(|r| r.errored).unwrap_or(false);
    // A limit: the core's account pool may take the session over (stop, resume on a free account, the request repeated). The session is not
    // stopped under it and nothing is closed for a few looks; if the session goes back to work, it is looked at on to that turn's own result.
    let limit = errored && (l.info.get("limit_hit").map(|h| !h.is_null()).unwrap_or(false) || end.and_then(|r| transient(failure_text(&r.text, r.line.as_deref()))) == Some("limit"));
    if limit {
        let seq = end.map(|r| r.seq).unwrap_or(0);
        let left = match held { Some(h) if h.seq == seq => h.left, _ => FAILOVER_LOOKS };
        if left > 0 { return Verdict::Wait(Held { seq, left: left - 1 }) }
    }
    if errored || (end.is_none() && !l.alive && l.turns == 0) {
        let said = end.map(|r| r.text.trim().to_string()).filter(|t| !t.is_empty()).or_else(|| l.info.get("last_text").and_then(|t| t.as_str()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()));
        let why = match (&said, errored) {
            (Some(t), _) => short(&t.replace('\n', " "), 300),
            (None, true) => end.map(|r| r.subtype.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| NO_WORDS.into()),
            (None, false) => t!("the chat was stopped before an answer").into(),
        };
        // what failed is on the turn's error line when the adapter wrote one: it decides, and the answer the agent had begun
        // (the result's text then) is not read for signs of a failure — "reading lines 500–560" is not a 5xx
        let line = end.and_then(|r| r.line.clone()).filter(|l| errored && !l.trim().is_empty());
        let class = if errored { transient(failure_text(&why, line.as_deref())).or(limit.then_some("limit")) } else { None };
        return Verdict::Failed { kind: class.unwrap_or(if errored { "error" } else { "stopped" }), again: class.is_some(), why: match line { Some(l) => short(&l.replace('\n', " "), 300), None => why } };
    }
    Verdict::Done { text: end.map(|r| r.text.clone()).unwrap_or_default(), denied: end.map(|r| r.denied.clone()).unwrap_or_default() }
}

/// How a turn ended, by its `result` in the session journal.
#[derive(Debug, Default)]
pub struct TurnEnd {
    pub errored: bool,
    pub subtype: String,
    /// the result's text: the answer — or, of a failed turn, what the agent had written of it
    pub text: String,
    pub seq: u64,
    /// the error line of the turn, when the adapter wrote one
    pub line: Option<String>,
    /// what the engine declined for want of a rule, as it names it (agentd agy.rs: headless Antigravity cannot ask). The
    /// turn ends well all the same
    pub denied: Vec<String>,
    /// when it ended (ms), by the journal; None — it does not say
    pub at: Option<i64>,
}

/// The tail of the session journal, where its last `result` is. A turn that ended with an error leaves the session "idle" like any other
/// turn — the outcome is read here and not from the status. A journal that could not be read is an error of its own, not
/// "no result": taken for the latter, one failed request would record an errored turn as done.
async fn tail(app: &App, project: &str, sid: &str, last_seq: u64) -> Result<Vec<Value>> {
    let since = last_seq.saturating_sub(200);
    let ev = app.core_get(&format!("/projects/{project}/sessions/{sid}/events?since={since}&limit=400")).await?;
    Ok(ev.as_array().cloned().unwrap_or_default())
}

/// The end of a turn among the events of a journal, the oldest first: the last `result` numbered above `after` — above the message whose end is looked for; 0 —
/// the last of them all. None — that end is not among them. It is the tail of the journal that is to be shown here, as `tail` reads it: a page of events
/// is cut at its end (`limit`), and one that begins at the message may stop short of the result of a long turn.
///
/// The last and not the first: when the core's account pool takes over a chat that hit a limit, the request is asked once more in the same chat (agentd
/// session.rs `queue_retry`), and the failure stands between the message and its answer. (What the owner wrote into the chat meanwhile counts likewise: the
/// answer to that is the end then, as it always was for a run.)
///
/// An adapter that had begun to answer keeps that partial answer as the result's text and reports what failed on a line of its own (`error`, agentd agy.rs
/// `agy_close_turn` and acp.rs `acp_finish_turn`): that line, the last one between the turn's start and its result, comes with it.
pub fn end_of(events: &[Value], after: u64) -> Option<TurnEnd> {
    let kind = |e: &Value| e.get("kind").and_then(|k| k.as_str()).unwrap_or("").to_string();
    let seq = |e: &Value| e.get("seq").and_then(|n| n.as_u64()).unwrap_or(0);
    let at = events.iter().rposition(|e| kind(e) == "result" && (after == 0 || seq(e) > after))?;
    let e = &events[at];
    let error_line = events[..at].iter().rev().take_while(|x| !matches!(kind(x).as_str(), "user" | "result")).find(|x| kind(x) == "error").and_then(|x| x.get("message").and_then(|m| m.as_str())).map(str::to_string);
    Some(TurnEnd {
        errored: e.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false),
        subtype: e.get("subtype").and_then(|t| t.as_str()).unwrap_or("").to_string(),
        text: e.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string(),
        seq: seq(e),
        line: error_line,
        at: e.get("ts").and_then(|t| t.as_i64()),
        denied: e.get("denied").and_then(|d| d.as_array()).map(|d| d.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
    })
}

/// Final session text: the last `result` from the journal tail (Info.last_text is cut to 200
/// characters).
async fn final_text(app: &App, project: &str, sid: &str, last_seq: u64) -> Option<String> {
    let since = last_seq.saturating_sub(60);
    let ev = app.core_get(&format!("/projects/{project}/sessions/{sid}/events?since={since}&limit=200")).await.ok()?;
    let arr = ev.as_array()?;
    arr.iter().rev().find_map(|e| if e.get("kind").and_then(|k| k.as_str()) == Some("result") { e.get("text").and_then(|t| t.as_str()).map(str::to_string) } else { None })
        .or_else(|| arr.iter().rev().find_map(|e| if e.get("kind").and_then(|k| k.as_str()) == Some("assistant") { e.get("content").and_then(|c| c.as_array()).and_then(|c| c.iter().rev().find_map(|b| b.get("text").and_then(|t| t.as_str()).map(str::to_string))) } else { None }))
}

// ---------- a failure in words ----------

/// The first HTTP error status named in a failure text ("API Error: 529 …", "(429)", "unexpected status 503 …"): three
/// digits 400–599 standing alone — not a part of a longer number, a price, a fraction, and not a port or a position
/// after a colon ("connect ETIMEDOUT 142.250.1.95:443" is a network failure, not an error 443).
pub fn http_status(text: &str) -> Option<u16> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() { i += 1; continue }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        let before = if start > 0 { b[start - 1] } else { b' ' };
        if i - start == 3 && !matches!(before, b'.' | b',' | b'$' | b':') {
            if let Ok(n) = text[start..i].parse::<u16>() { if (400..600).contains(&n) { return Some(n); } }
        }
    }
    None
}

/// What a failed turn says of its failure: its error line when the adapter wrote one — Antigravity and the ACP engines report a
/// failure on a line of its own, and the result's text is then the answer the agent had begun — else the result's text.
pub fn failure_text<'a>(text: &'a str, line: Option<&'a str>) -> &'a str { line.filter(|l| !l.trim().is_empty()).unwrap_or(text) }

/// A failure worth a retry: the provider's limit or overload, a gateway or network error — not a mistake of the task or
/// of the request. A named HTTP status decides first: 429 is a limit, 408/425/5xx are the provider's trouble, any other
/// 4xx (an unknown model, an expired sign-in, a refused request) will fail the same way in five minutes and is not
/// retried.
pub fn transient(text: &str) -> Option<&'static str> {
    if cloudos_shared::text::says_limit(text) { return Some("limit"); }
    let l = text.to_lowercase();
    if ["rate_limit", "rate limit", "usage limit", "hit your limit", "switch to another model", "cooling down", "too many requests", "quota", "resource_exhausted"].iter().any(|k| l.contains(k)) { return Some("limit"); }
    if let Some(code) = http_status(&l) {
        return match code { 429 => Some("limit"), 408 | 425 | 500..=599 => Some("provider"), _ => None };
    }
    if ["overloaded", "bad gateway", "service unavailable", "gateway timeout", "no capacity", "temporarily unavailable", "connection error", "connection reset", "connection refused", "econnreset", "econnrefused", "etimedout", "socket hang up", "network error", "fetch failed", "timed out", "upstream connect", "stream disconnected", "error sending request"].iter().any(|k| l.contains(k)) { return Some("provider"); }
    None
}

// ---------- what others wrote, in the task of a step ----------

/// What a webhook or a core event brought, as the task of its run is given it: one fenced block of data — the way the adapter
/// gives a bot the words of a workspace and of others (agentd botconv.rs `fenced`), not the owner's words: its heading says
/// what it is; control characters out, and the line and paragraph separators a reader may take for a line break, and the
/// characters no view of the text shows, which the adapter keeps out too (cloudos-shared text.rs `invisible`: a line hidden
/// there is read by the model and not seen by the owner in the run's task); cut at `max` characters, with a word of the cut;
/// the fence's marks in it broken up and every line indented — nothing in it reads as a heading of the fence or closes it. On
/// lines of its own, wherever the task names it.
pub fn fenced(head: &str, text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| (!c.is_control() || matches!(c, '\n' | '\t')) && !matches!(c, '\u{2028}' | '\u{2029}') && !cloudos_shared::text::invisible(*c)).collect();
    let n = clean.chars().count();
    let body = if n > max { format!("{}\n… (cut: {} more characters)", clean.chars().take(max).collect::<String>(), n - max) } else { clean };
    let mut out = format!("\n{head}\n");
    for l in defuse(body.trim_end()).lines() { out.push_str("  "); out.push_str(l); out.push('\n'); }
    out.push_str(">>>\n");
    out
}

/// The fence's marks broken up (agentd bots.rs `defuse`).
pub(crate) fn defuse(text: &str) -> String {
    let mut s = text.to_string();
    for (from, to) in [(">>>", ">> >"), ("<<<", "<< <")] { while s.contains(from) { s = s.replace(from, to); } }
    s
}

// The step as a run goes through it, request by request, is held by the tests of routines.rs. Here is what its calls promise a caller that keeps rows.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::tests::{app_over, app_over_a_recorder, reopen};
    use axum::http::{Method, StatusCode, Uri};
    use std::sync::{Arc, Mutex};

    /// The body says what it is told to: the mode in the engine's own word; an account left to the core is not named, the project's gate is — an empty one.
    #[tokio::test]
    async fn the_body_names_the_gate_as_an_empty_account() {
        let (app, _core, dir) = app_over_a_recorder().await;
        let start = |account| Start { engine: "codex", title: "Report · Assemble", permission_mode: "on-request", place: "", model: None, account, effort: None, allow: &[], deny: &[] };
        let bare = json!({ "agent": "codex", "title": "Report · Assemble", "permission_mode": "on-request", "origin": "routine" });
        assert_eq!(body(&app, &start(None)), bare);
        for a in ["", "codex-1a2b3c4d"] { let mut want = bare.clone(); want["account"] = json!(a); assert_eq!(body(&app, &start(Some(a))), want); }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A start hands back what a row is to keep: the chat's id while the chat has no task yet, then the adapter's answer to the task as it came — the number of
    /// the message in the journal, or the mark the message will have there.
    #[tokio::test]
    async fn a_start_hands_back_the_chat_and_the_number_of_the_message() {
        let (app, core, dir) = app_over_a_recorder().await;
        core.answer("POST /api/projects/ws/sessions", json!({ "id": "s1" }));
        let sid = open(&app, "ws", &json!({})).await.unwrap();
        assert_eq!((sid.as_str(), core.seen()), ("s1", vec!["POST /api/projects/ws/sessions".to_string()]));
        for answer in [json!({ "seq": 3, "kind": "user" }), json!({ "queued": { "id": "q1" } })] {
            core.answer("POST /api/projects/ws/sessions/s1/prompt", answer.clone());
            assert_eq!(give(&app, "ws", &sid, "Count them.").await.unwrap(), answer);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An error of each call says in the words of a run what did not come about, and its root cause is the core's own answer.
    #[tokio::test]
    async fn an_error_has_the_words_of_a_run_and_the_cores_own() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let (app, dir) = app_over(axum::Router::new().fallback(move |m: Method, u: Uri| { s.lock().unwrap().push(format!("{m} {}", u.path())); async { (StatusCode::NOT_FOUND, axum::Json(json!({ "error": "chat not found" }))) } })).await;
        let both = |e: anyhow::Error| (format!("{e:#}"), e.root_cause().to_string());
        let said = |what: &str| (format!("{what}: core 404: chat not found"), "core 404: chat not found".to_string());
        assert_eq!(both(open(&app, "ws", &json!({})).await.unwrap_err()), said("the chat was not created"));
        assert_eq!(both(give(&app, "ws", "s1", "Count them.").await.unwrap_err()), said("the task was not sent"));
        let away = look(&app, "ws", "s1", &json!({})).await.unwrap_err();
        assert!(away.gone);
        assert_eq!(both(away.why), said("the chat is unavailable"));
        assert_eq!(both(judge(&app, "ws", "s1", &Look { alive: true, turns: 1, ..Default::default() }, None, Some(false)).await.unwrap_err()), said("the journal of the chat is unavailable"));
        let at = |m: &str, tail: &str| format!("{m} /api/projects/ws/sessions{tail}");
        assert_eq!(*seen.lock().unwrap(), [at("POST", ""), at("POST", "/s1/prompt"), at("DELETE", "/s1"), at("GET", "/s1"), at("GET", "/s1/events")], "the chat without a task is stopped, the one whose journal does not read is not");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every look by a service started anew, and of the looks before it nothing but the two numbers of a row: a limit has its nine looks all the same, and the
    /// chat is stopped at the tenth, not before.
    #[tokio::test]
    async fn a_limit_is_waited_out_across_restarts_by_the_numbers_of_a_row() {
        let (app, core, dir) = app_over_a_recorder().await;
        let words = "You've hit your limit · resets 3am";
        core.answer("GET /api/projects/ws/sessions/s1", json!({ "info": { "status": "idle", "alive": true, "usage": { "turns": 1 }, "last_seq": 12 } }));
        core.answer("GET /api/projects/ws/sessions/s1/events", json!([{ "seq": 12, "kind": "result", "is_error": true, "text": words }]));
        let mut row: Option<(u64, u32)> = None;
        for left in (0..9).rev() {
            let app = reopen(&app);
            let l = look(&app, "ws", "s1", &json!({})).await.unwrap();
            assert!(l.finished);
            match judge(&app, "ws", "s1", &l, row.map(|(seq, left)| Held { seq, left }), Some(false)).await.unwrap() { Verdict::Wait(h) => row = Some((h.seq, h.left)), v => panic!("{left} looks early: {v:?}") }
            assert_eq!(row, Some((12, left)));
        }
        assert!(!core.seen().iter().any(|r| r.starts_with("DELETE")), "{:?}", core.seen());
        let l = look(&app, "ws", "s1", &json!({})).await.unwrap();
        assert_eq!(judge(&app, "ws", "s1", &l, row.map(|(seq, left)| Held { seq, left }), Some(false)).await.unwrap(), Verdict::Failed { kind: "limit", again: true, why: words.into() });
        assert_eq!(core.seen().last().map(String::as_str), Some("DELETE /api/projects/ws/sessions/s1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// When a turn is over is for the caller to say: a chat with a command left at work in the background is not `finished` (nor is one that is gone), and a
    /// caller that waits for it no longer gets the answer, and the chat is stopped. So it is with the end itself: `verdict` judges the one it is shown,
    /// whatever else the journal has.
    #[tokio::test]
    async fn the_caller_says_when_a_turn_is_over_and_which_end_is_its_own() {
        let (app, core, dir) = app_over_a_recorder().await;
        core.answer("GET /api/projects/ws/sessions/s1", json!({ "info": { "status": "idle", "alive": false, "usage": { "turns": 1 } } }));
        let l = look(&app, "ws", "s1", &json!({})).await.unwrap();
        assert!(!l.finished && !l.alive);
        core.answer("GET /api/projects/ws/sessions/s1", json!({ "info": { "status": "idle", "alive": true, "background": 1, "usage": { "turns": 1 }, "last_seq": 12 } }));
        core.answer("GET /api/projects/ws/sessions/s1/events", json!([{ "seq": 12, "kind": "result", "is_error": false, "text": "The server is running." }]));
        let l = look(&app, "ws", "s1", &json!({})).await.unwrap();
        assert!(!l.finished && l.alive);
        assert_eq!(judge(&app, "ws", "s1", &l, None, Some(false)).await.unwrap(), Verdict::Done { text: "The server is running.".into(), denied: vec![] });
        assert_eq!(core.seen().last().map(String::as_str), Some("DELETE /api/projects/ws/sessions/s1"));
        let asked = core.seen().len();
        let own = TurnEnd { errored: true, text: "API Error: 529 Overloaded".into(), seq: 7, ..Default::default() };
        assert_eq!(verdict(&l, Some(&own), None), Verdict::Failed { kind: "provider", again: true, why: "API Error: 529 Overloaded".into() });
        assert_eq!(core.seen().len(), asked, "a verdict asks for nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Asked while there is no end, a verdict is that of a run: a chat that has a process or a counted turn is done, with nothing said — a caller that waits for the
    /// end of a message of its own does not ask before it is there. Only a chat that went before any turn has failed then, and one the adapter calls broken. The
    /// engine's word for an end that is no error changes nothing: an answer broken off at a limit is done.
    #[test]
    fn a_verdict_without_an_end_is_that_of_a_run() {
        let at = |status: &str, alive, turns| Look { status: status.into(), alive, turns, ..Default::default() };
        let done = |text: &str| Verdict::Done { text: text.into(), denied: vec![] };
        for l in [at("idle", true, 0), at("idle", true, 1), at("working", true, 1), at("exited", false, 1)] { assert_eq!(verdict(&l, None, None), done(""), "{l:?}"); }
        assert_eq!(verdict(&at("exited", false, 0), None, None), Verdict::Failed { kind: "stopped", again: false, why: "the chat was stopped before an answer".into() });
        assert_eq!(verdict(&at("error", false, 1), None, None), Verdict::Failed { kind: "error", again: false, why: "the process ended with an error".into() });
        for subtype in ["success", "max_tokens", "max_turns", "interrupted"] {
            assert_eq!(verdict(&at("idle", true, 1), Some(&TurnEnd { subtype: subtype.into(), text: "The beginning of the answer".into(), seq: 7, ..Default::default() }), None), done("The beginning of the answer"), "{subtype}");
        }
    }

    /// The end of a message in a chat that goes on. The end of the task before it is not its own, though the last result of the chat is still that one, and `judge`
    /// would take it. A limit is its end until the pool has taken the chat over and the request asked once more is answered: then the answer is, and not the
    /// failure that stands between.
    #[test]
    fn the_end_of_a_message_is_the_last_result_behind_it() {
        let limit = "You've hit your limit · resets 3am";
        let journal = [json!({ "seq": 2, "kind": "user" }), json!({ "seq": 4, "kind": "result", "text": "The first answer." }),
            json!({ "seq": 6, "kind": "user" }), json!({ "seq": 7, "kind": "error", "message": limit }), json!({ "seq": 8, "kind": "result", "is_error": true, "text": "Beginning" }),
            json!({ "seq": 10, "kind": "user", "qid": "retry:6" }), json!({ "seq": 12, "kind": "result", "text": "The second answer." })];
        // what the journal had when it was read, the number of the message, its end: for the first message too it is the last there is by then
        let (first, cut, second) = (Some((4, false, "The first answer.", None)), Some((8, true, "Beginning", Some(limit))), Some((12, false, "The second answer.", None)));
        for (had, after, want) in [(0, 0, None), (3, 0, first), (3, 2, first), (3, 6, None), (5, 6, cut), (7, 6, second), (7, 2, second), (7, 12, None)] {
            let end = end_of(&journal[..had], after);
            assert_eq!(end.as_ref().map(|e| (e.seq, e.errored, e.text.as_str(), e.line.as_deref())), want, "{had} events, after {after}");
        }
        let l = Look { status: "idle".into(), alive: true, turns: 2, finished: true, ..Default::default() };
        let held = match verdict(&l, end_of(&journal[..5], 6).as_ref(), None) { Verdict::Wait(h) => h, v => panic!("{v:?}") };
        assert_eq!(held, Held { seq: 8, left: 8 });
        assert_eq!(verdict(&l, end_of(&journal, 6).as_ref(), Some(held)), Verdict::Done { text: "The second answer.".into(), denied: vec![] });
        // a result without a number is the end of a run as it always was, and nobody else's
        let bare = [json!({ "kind": "result", "text": "Done." })];
        assert_eq!((end_of(&bare, 0).map(|e| e.text), end_of(&bare, 1).is_none()), (Some("Done.".into()), true));
    }
}
