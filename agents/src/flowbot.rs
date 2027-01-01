//! A bot as a step of a workflow: what comes in and the task go to him as a message through the host's inbox (botinbox.rs), the way of a room and of a messenger —
//! once by the name of the try, after the owner's own words —, and what he says to it is read as theirs is (chatword.rs): his last word to that message, with the
//! turns he takes when his helpers report. He keeps his model, his character and his memory; nothing of him is started or stopped here but the turn of that
//! message.
//!
//! **What he gives away is his work still.** A bot is a dispatcher unless the owner has said otherwise: he starts a worker, ends his turn — "I will tell you what
//! comes of it" — and speaks again when that one has reported. So the step is with him as long as a worker he has given work to in its turns is at it, or a wait he
//! has set there stands; his answer is what he says last of that matter (`whole`); and a stop of the step takes its workers along.
//!
//! He answers in his main chat, or in a chat of his own for this workflow, one for all its runs (`Thread::flow`). While something keeps him from it — his pause, his money for the day, the limit of his sign-in, another turn of his — the step stands with
//! that word and goes on by itself. When he asks the owner something, the step waits for the answer, and for what the bot says to it.
//!
//! **Nothing is done twice**: the message is known by its request id, `fl:<flow>:<run>:<step>:<try>`, whoever asks for it once more; the end of the step is written in one change with the record that waits for nothing any more. A stop of the run is a debt in a row
//! (`flow_halts`), carried out as soon as the workspace takes it.
use super::*;
use crate::botinbox::{self, Entry, Turn};
use crate::bots::{self, Bot, Thread};
use crate::chatword::{self, Asked, Back, Came as Read, End as Said, Which};
use crate::roomrun::{asks, goes_on};
use crate::{roomread, ApiError};

/// An end that does not read, though the workspace answers, is given up after so long (ms); a stop that does not come through as well; one of which there is no record yet is looked for so long.
const UNREAD_MS: i64 = 600_000;
const HALT_SECS: i64 = 900;
/// … but a turn a limit has cut off goes on when that is over: a limit lasts a week at most.
const HALT_LIMIT_SECS: i64 = 8 * 86_400;
const HALT_NEW_SECS: i64 = 60;
/// Whose turn has ended is asked for so long after the end of its step (s).
const TOLD_SECS: i64 = 600;
/// A worker has ended: so long the bot is given to hear of it. Its event comes within a moment — or never, when the adapter began anew in between.
const HEARD_SECS: i64 = 90;

fn rid(h: &Held, r: &Row) -> String { name(&h.f.id, h.run.n, &r.step, r.attempt) }
fn name(flow: &str, n: i64, step: &str, attempt: i64) -> String { format!("fl:{flow}:{n}:{step}:{attempt}") }
fn of_name(rid: &str) -> Option<(String, i64, String, i64)> { let mut p = rid.strip_prefix("fl:")?.split(':'); let out = (p.next()?.to_string(), p.next()?.parse().ok()?, p.next()?.to_string(), p.next()?.parse().ok()?); p.next().is_none().then_some(out) }
fn now_ms(now: i64) -> i64 { now * 1000 }

impl Held {
    /// The bot of a step, and where he answers: of a condition, the one it puts its question to.
    pub(super) fn bot_at(&self, i: usize) -> Option<(&str, &str)> {
        let i = if matches!(self.g.steps[i].kind, Kind::Condition { .. }) { self.g.asked_by(i)? } else { i };
        match &self.g.steps[i].kind { Kind::Bot { bot, chat, .. } => Some((bot, chat)), _ => None }
    }
}

/// Whether the rights of bot `b` ask the owner before he does something: his own chat does, and so do the workers he gives the work to.
pub fn asks_first(b: &Bot) -> bool {
    let asks = |engine: &str, mode: &str| flow::right(engine, mode).is_some_and(|r| r.1 == flow::Checks::Asks);
    // (a full bot does his work himself: agentd bots.rs `full_mode` says on which engines without a question; a dispatcher reads, and gives it to workers)
    if b.mode == "full" { return asks(&b.agent, "ask") }
    let engines: Vec<&str> = match &b.worker_engines { Some(l) if !b.worker_any && !l.is_empty() => l.iter().map(String::as_str).collect(), _ => flow::RIGHTS.iter().map(|r| r.0).collect() };
    b.worker_mode == "ask" && engines.iter().all(|e| asks(e, "ask"))
}
/// The bot, when he is there and in the workspace of the workflow. Err — he is not: true; the list does not read now: false.
fn there(app: &App, id: &str, ws: &str) -> Result<Bot, bool> { match bots::one(app, id) { Ok(b) if b.workspace == ws => Ok(b), Ok(_) => Err(true), Err(ApiError(code, _)) => Err(code == axum::http::StatusCode::NOT_FOUND) } }
/// The chat he has for the step now; None — it is still to be opened.
fn chat_now(b: &Bot, place: &str, flow: &str) -> Option<String> { if place == "main" { b.chat_session.clone() } else { b.threads.iter().find(|t| t.flow.as_deref() == Some(flow)).map(|t| t.session.clone()) } }

/// What keeps the bot of step `i` from it now, in a word his own panel has: his pause, the limit of his sign-in (until when), another turn of his chat, his money for the day (figures). None — he may begin. `ask` — the workspace is asked for his money, too.
async fn kept(app: &App, h: &Held, i: usize, now: i64, ask: bool) -> Option<(&'static str, String, Option<i64>)> {
    let (id, place) = h.bot_at(i)?;
    let b = there(app, id, &h.f.workspace).ok()?;
    if b.paused { return Some(("bot_paused", String::new(), None)) }
    let chat = chat_now(&b, place, &h.f.id);
    if let Some(until) = crate::roomrun::limited(app, &b, chat.as_deref().unwrap_or(""), now_ms(now)) { return Some(("bot_limit", String::new(), Some(until / 1000))) }
    if let Some(c) = &chat {
        // (his words first: those that wait here, or in the queue of the chat, or in his terminal)
        let busy = app.hub.record_of(&h.f.workspace, c).is_some_and(|r| roomread::busy(&r) || r["queued"].as_array().is_some_and(|q| !q.is_empty()) || r["tui"].is_string());
        if busy || botinbox::owner_waits(app, &b.id, c) { return Some(("bot_busy", String::new(), None)) }
    }
    if ask && b.budget_day_usd > 0.0 {
        let now = tokio::time::timeout(std::time::Duration::from_secs(8), bots::agentd_call(app, &b, reqwest::Method::GET, "context", None)).await.ok().and_then(Result::ok);
        let spent = now.and_then(|v| v["now"]["spend_day_usd"].as_f64()).unwrap_or(0.0);
        if spent >= b.budget_day_usd { return Some(("bot_money", format!("${spent:.2} / ${:.2}", b.budget_day_usd), None)) }
    }
    None
}
/// Before the step begins: what keeps the bot from it is written down, and the step stands with it. True — it does.
pub(super) async fn held(app: &App, h: &Held, i: usize, r: &Row, now: i64) -> bool {
    let Some((why, words, until)) = kept(app, h, i, now, true).await else { return false };
    seen(app, &key(h, r), |s| s.looked = Some(now));
    to(app, h, r, now, "paused", why, &words, |t| t.next_at = until)
}
/// A step that stands before anything was given to its bot, or for another try later: whether it goes on.
pub(super) async fn waits(app: &Arc<App>, h: &Held, i: usize, r: &Row, rd: &Round) -> bool {
    let (ws, now, k) = (h.f.workspace.as_str(), rd.now, key(h, r));
    if !app.hub.known(ws) { return unknown(app, h, r, now) }
    if !flowchat::up(app, ws).await { return hold(app, h, r, now, "workspace_stopped", "") }
    if !r.why.starts_with("bot_") {
        // the next try, in his chat: what is done he sees there
        if r.next_at.is_some_and(|t| now < t) { return false }
        return step(app, h, r, now, |o, cur| { let mut t = cur.clone(); (t.state, t.next_at) = ("failed".into(), None); Ok(o.go(&cur, t, None)? && { o.add(i, "queued", |n| { (n.chat, n.anchor, n.tries) = (cur.chat.clone(), cur.anchor, cur.tries + 1); })?; true }) })
    }
    // (his money is asked for once a minute: the workspace answers that, nobody here knows it)
    let ask = r.why != "bot_money" || seen(app, &k, |s| { let due = s.looked.is_none_or(|t| now - t >= PAUSE_SECS); if due { s.looked = Some(now); } due });
    match kept(app, h, i, now, r.why == "bot_money" && ask).await {
        None if ask => to(app, h, r, now, "queued", "", "", |t| t.next_at = None),
        None => false,
        Some((why, words, until)) => (why, until) != (r.why.as_str(), r.next_at) && to(app, h, r, now, "paused", why, &words, |t| t.next_at = until),
    }
}

/// The chat for the step, opened when he has none: his main one as the app opens it; one for this workflow under the name of the workflow, as any chat of his (bots.rs `open_record`). A chat whose id was lost between the two is taken, not made once more.
async fn chat_of(app: &Arc<App>, h: &Held, b: &Bot, place: &str) -> Result<String, Off> {
    let off = |ApiError(_, w): ApiError| if w == bots::STOPPED { Off::Stopped } else { flowchat::off(&anyhow!(w)) };
    // (an open that was cut off between his record and his settings is marked by nothing, and the adapter takes the chat for his only once the settings name it: they are written once more before a step is given there)
    if let Some(c) = chat_now(b, place, &h.f.id) { return if place == "main" || bots::write_now(app, &b.id).await { Ok(c) } else { Err(Off::Away) } }
    if place == "main" { return bots::chat(axum::extract::State(app.clone()), axum::extract::Path(b.id.clone()), None).await.map_err(off).and_then(|v| v.0["session"]["id"].as_str().map(str::to_string).ok_or(Off::Away)) }
    let mutex = app.bots.of(&b.id);
    let _one = mutex.lock().await;
    let b = bots::one(app, &b.id).map_err(|_| Off::Away)?;
    if let Some(c) = chat_now(&b, place, &h.f.id) { return Ok(c) }
    bots::reachable(app, &b.workspace).await.map_err(off)?;
    bots::lay_home(app, &b, None).await.map_err(off)?;
    let title: String = h.f.name.chars().take(bots::THREAD_TITLE_MAX).collect();
    let new = match bots::left_for_flow(app, &b, &title).await { Some(s) => s, None => bots::open_session(app, &b, Some(title), false).await.map_err(off)? };
    let id = h.f.id.clone();
    let o = bots::open_record(app, &b, new, move |x| Thread { kind: "flow".into(), flow: Some(id), ..x }).await.map_err(off)?;
    // (the adapter takes it for a chat of his once his settings name it: until then nothing is given to it)
    if o.written.is_err() { return Err(Off::Away) }
    Ok(o.thread.session)
}
/// What the chat has cost so far, with the workers it has started: named or counted; whether some of it is counted, whether some of it nobody knows.
fn cost_in(app: &App, ws: &str, chat: &str) -> flowchat::Cost {
    let mut c = flowchat::Cost::default();
    for s in app.hub.chats_of(ws).iter().filter(|s| s["id"] == chat || s.pointer("/bot/kind") == Some(&json!("worker")) && s.pointer("/bot/by") == Some(&json!(chat))) {
        let x = |k: &str| s.pointer(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0);
        c.usd += x("/usage/cost_usd") + x("/usage/cost_est_usd"); c.approx |= x("/usage/cost_est_usd") > 0.0; c.unpriced |= s["unpriced_turns"].as_i64().unwrap_or(0) > 0;
    }
    c
}

/// A step that is with its bot, from wherever it stands: the message given, then looked at — what the record of the inbox and the chat say of it. How the turn ends is told by the inbox (`word`). True — it moved.
pub(super) async fn drive(app: &Arc<App>, h: &Held, i: usize, r: &Row, rd: &Round) -> bool {
    let (ws, now, k, cond) = (h.f.workspace.as_str(), rd.now, key(h, r), h.is_condition(r));
    let Some((id, place)) = h.bot_at(i) else { return false };
    let over = if cond { "waiting" } else { "failed" };
    if !app.hub.known(ws) { return unknown(app, h, r, now) }
    let b = match there(app, id, ws) { Ok(b) => b, Err(true) => return to(app, h, r, now, over, "bot_gone", "", |t| t.unpriced |= in_turn(r)), Err(false) => return false };
    let name = rid(h, r);
    let e = botinbox::of_flow(app, &b.id, &name);
    if r.stage < 2 {
        if e.is_some() { keep(app, h, r, now, |t| t.stage = 2); return false }
        if !flowchat::up(app, ws).await { return hold(app, h, r, now, "workspace_stopped", "") }
        let chat = if cond { r.chat.clone() } else { match chat_of(app, h, &b, place).await {
            Ok(c) => c,
            // (an answer that broke off on its way has a number as a refusal has: what is refused is refused again)
            Err(Off::No(_)) if seen(app, &k, |s| { s.misses.0 += 1; s.misses.0 < 3 }) => return false,
            Err(why) => return trouble(app, h, r, why, now).await,
        } };
        let (floor, base) = (app.hub.record_of(ws, &chat).and_then(|x| x["last_seq"].as_i64()).unwrap_or(0), cost_in(app, ws, &chat).usd);
        // (written before the message goes; and it goes only if the step still stands so)
        let mut r = r.clone(); (r.chat, r.anchor, r.base_usd) = (chat, floor, base);
        if !step(app, h, &r, now, |o, cur| { let mut t = cur.clone(); (t.chat, t.anchor, t.base_usd) = (r.chat.clone(), floor, base); o.go(&cur, t, None) }) { return true }
        return match botinbox::from_flow(app, &b, &r.chat, &words(app, h, i, &r), &name, chrono::Utc::now().timestamp_millis()) {
            Ok(_) => { keep(app, h, &r, now, |t| t.stage = 2); seen(app, &k, |s| *s = Seen { looked: Some(now), ..Default::default() }); false }
            Err(ApiError(code, w)) if code.is_server_error() => { tracing::warn!("workflow {}: the message to the bot was not recorded: {w}", h.f.id); false }
            Err(ApiError(_, w)) => to(app, h, &r, now, over, if cond { "unclear" } else { "not_started" }, w.now(), |_| ()),
        };
    }
    // (his records go with him, or are cleaned away long after their end)
    let Some(e) = e else { return to(app, h, r, now, over, "not_given", "", |_| ()) };
    let worked = seen(app, &k, |s| { s.worked = s.worked.max(r.worked_s) + if r.state == "working" { s.since(now) } else { 0 }; s.looked = Some(now); s.worked });
    let cost = cost_in(app, ws, &r.chat);
    let set = move |t: &mut Row| { (t.worked_s, t.cost_usd, t.approx, t.unpriced) = (worked, (cost.usd - t.base_usd).max(0.0), cost.approx, cost.unpriced); };
    if worked >= STEP_SECS && r.state == "working" { return step(app, h, r, now, |o, cur| { halt_in(o.c, &o.f, &o.run, &o.g, &cur, now)?; let mut t = cur.clone(); set(&mut t); (t.state, t.why, t.error, t.unpriced) = (over.into(), "time".into(), String::new(), true); o.go(&cur, t, None) }) }
    let is = |state: &str, why: &str, until: Option<i64>| if (r.state.as_str(), r.why.as_str(), r.next_at) == (state, why, until) { keep(app, h, r, now, set); false } else { to(app, h, r, now, state, why, "", |t| { set(t); t.next_at = until; }) };
    if !r.ask.is_empty() { return asked(app, h, i, r, &b, &e, now, is).await }
    match e.state.as_str() {
        "waiting" | "delivering" => match e.why.as_deref() {
            Some("stopped") => hold(app, h, r, now, "workspace_stopped", ""),
            Some("budget") => hold(app, h, r, now, "spending", e.error.as_deref().unwrap_or("")),
            Some("silent" | "starting" | "retry" | "ask") if seen(app, &k, |s| count(&mut s.misses, now)) >= AWAY_LOOKS => hold(app, h, r, now, "workspace_away", ""),
            _ => is("working", "", None),
        },
        "queued" | "delivered" => {
            seen(app, &k, |s| s.misses = (0, 0));
            let Some(x) = app.hub.record_of(ws, &r.chat) else {
                // (a list that came short once is no chat that is gone)
                return match flowchat::look(app, ws, &r.chat, &json!({})).await { Err(Off::Gone) => { if place != "main" { bots::flow_chat_lost(app, &b.id, &r.chat); } trouble(app, h, r, Off::Gone, now).await } _ => false }
            };
            let mine = e.state == "delivered";
            // (nobody asks how its turn ends, and nobody has read it: a service of before has run in between)
            if mine && !e.ends { let _ = app.store.inbox_exec("UPDATE bot_inbox SET ends = 1 WHERE n = ?1", &[&e.n]); botinbox::look_now(app, ws); }
            if x["pending"].as_i64().unwrap_or(0) > 0 || x["status"] == "waiting" { return if mine { is("waiting", "permission", None) } else { is("paused", "bot_busy", None) } }
            if matches!(x["status"].as_str(), Some("starting" | "working")) { return if mine { is("working", "", None) } else { is("paused", "bot_busy", None) } }
            if let Some(until) = x["limit_until"].as_i64().filter(|u| *u > now_ms(now)) { return is("paused", "bot_limit", Some(until / 1000)) }
            // (his turn is over, and a worker he has given the work to asks for leave: `whole`)
            if mine && !roomread::busy(&x) && one_asks(app, h, r) { return is("waiting", "permission", None) }
            match x["waits_for"].as_str() { Some("limit") => is("paused", "bot_limit", None), Some("pause") => is("paused", "bot_paused", None), Some("budget") => is("paused", "bot_money", None), Some("slot") => is("paused", "bot_slot", None), _ => is("working", "", None) }
        }
        // (nothing will come of it: why, the inbox says)
        _ => match e.why.as_deref() {
            Some("removed") if !cond => to(app, h, r, now, "stopped", "owner", "", set),
            // (the owner has deleted it among the chats of the workspace, and the record of the bot had it still: nothing was given there, and the step goes into a new one)
            Some("closed") if !cond && place != "main" && e.done_at.is_some() && r.tries < TRY_AFTER_MIN.len() as i64 && bots::flow_chat_lost(app, &b.id, &r.chat) => step(app, h, r, now, |o, cur| { let mut t = cur.clone(); (t.state, t.why, t.chat) = ("failed".into(), "lost".into(), String::new()); Ok(o.go(&cur, t, None)? && { o.add(i, "queued", |n| n.tries = cur.tries + 1)?; true }) }),
            Some("closed") => trouble(app, h, r, Off::Gone, now).await,
            Some("adapter") => to(app, h, r, now, over, "bot_old", "", set),
            _ => to(app, h, r, now, over, "not_given", "", set),
        },
    }
}

/// Whether a worker the bot has given the work of the step to asks the owner for leave.
fn one_asks(app: &App, h: &Held, r: &Row) -> bool { let hands = seen(app, &key(h, r), |s| s.hands.clone()); !hands.is_empty() && app.hub.chats_of(&h.f.workspace).iter().any(|w| asks(w) && hands.iter().any(|x| w["id"] == x.as_str())) }
/// The open questions of the bot in chat `chat`, asked since `since` (ms): the last one.
fn question(app: &App, bot: &str, chat: &str, since: i64) -> Option<(u64, u64)> {
    crate::botitems::asks_of(app, &[]).into_iter().filter(|a| a["bot"] == bot && a["chat"] == chat && a["ask"]["at"].as_i64().unwrap_or(0) >= since).filter_map(|a| Some((a["n"].as_u64()?, a["ask"]["id"].as_u64()?))).next_back()
}
/// The step waits for the owner's answer to a question of its bot (`Row::ask`): once he has answered, for what the bot says to that; a question that was taken back leaves what was said before it.
#[allow(clippy::too_many_arguments)]
async fn asked(app: &Arc<App>, h: &Held, i: usize, r: &Row, b: &Bot, e: &Entry, now: i64, is: impl Fn(&str, &str, Option<i64>) -> bool) -> bool {
    let Some((item, ask)) = r.ask.split_once(':').and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))) else { return false };
    let answer = app.store.inbox_rows("bot = ?1 AND kind = 'answer' AND state NOT IN ('failed', 'removed') AND json_extract(preview, '$.item') = ?2 AND json_extract(preview, '$.ask') = ?3 ORDER BY n DESC LIMIT 1", &[&b.id, &(item as i64), &(ask as i64)]).ok().and_then(|mut l| l.pop());
    match crate::botitems::asks_still(app, &b.id, item, ask) {
        // (not known now: it stands as it stood)
        None if answer.is_none() => return false,
        Some(true) if answer.is_none() => return is("waiting", "question", None),
        _ => {}
    }
    let rec = app.hub.record_of(&h.f.workspace, &r.chat);
    let Some(rec) = rec else { return false };
    if rec["pending"].as_i64().unwrap_or(0) > 0 || rec["status"] == "waiting" { return is("waiting", "permission", None) }
    let on_its_way = answer.as_ref().is_some_and(|a| a.state != "delivered") || rec["queued"].as_array().is_some_and(|q| q.iter().any(|q| q["qid"].as_str().is_some_and(|q| q.starts_with("ans:"))));
    if on_its_way || roomread::busy(&rec) || roomread::held(&rec) { unread_over(app, e.n); return is("working", "", None) }
    // (at rest: the turn of the answer is over, or — nobody has answered — nothing more will come)
    let with = if answer.is_some() { format!("ask:{item}:{ask}") } else { format!("in:{}", e.n) };
    match read(app, h, r, e, &with, None, now).await {
        Ok(Some(end)) => match whole(app, h, i, r, e, &[format!("in:{}", e.n), with], end, now).await {
            Ok(Some(end)) => { finish(app, h, i, r, e, end, answer.is_none(), now); true }
            _ => { let leave = one_asks(app, h, r); is(if leave { "waiting" } else { "working" }, if leave { "permission" } else { "" }, None) }
        },
        Ok(None) => { unread_over(app, e.n); is("working", "", None) }
        // (his answer has brought no turn, or none that reads: what he has said before it is his answer)
        Err(why) => if unread(app, e.n, &why, now) { match read(app, h, r, e, &format!("in:{}", e.n), None, now).await { Ok(Some(end)) => { finish(app, h, i, r, e, end, true, now); } _ => { finish(app, h, i, r, e, Said::none("unknown", ""), true, now); } } true } else { is("working", "", None) },
    }
}

// ---------- the end of a turn ----------

fn unread(app: &App, n: i64, w: &Off, now: i64) -> bool {
    let mut all = app.runs.flows.unread.lock().unwrap_or_else(|p| p.into_inner());
    let since = all.entry(n).or_default();
    if !matches!(w, Off::No(_)) { *since = None; return false }
    now_ms(now) - *since.get_or_insert(now_ms(now)) >= UNREAD_MS
}
fn unread_over(app: &App, n: i64) { app.runs.flows.unread.lock().unwrap_or_else(|p| p.into_inner()).remove(&n); }
/// What came of the message that stands under `with` in the journal of the chat; None — it is not over. `said` — the adapter's own words of an error.
async fn read(app: &App, h: &Held, r: &Row, e: &Entry, with: &str, said: Option<&str>, now: i64) -> Result<Option<Said>, Off> {
    let a = Asked { ws: &h.f.workspace, chat: &r.chat, key: &format!("fl{}:{with}", e.n), which: Which::Keyed { key: with, began: None }, since: r.anchor, said: said.unwrap_or(""), stopped: false, whole: true, open: said.is_none() };
    Ok(match chatword::came(app, &app.runs.flows.still, &a, now_ms(now)).await? { Read::NotYet => None, Read::Over { end, .. } => Some(end) })
}
/// The adapter's word of number `e.n`, whose turn its chat has (botinbox.rs `look`): how it ended is read out of the journal. One that does not read for ten minutes is given by the start the adapter keeps of it. (`at` — ms.)
pub async fn word(app: &Arc<App>, e: &Entry, said: Option<&(String, Option<String>, Option<Turn>)>, at: i64) {
    let now = at / 1000;
    let forget = || { let _ = app.store.inbox_exec("UPDATE bot_inbox SET ends = 0 WHERE n = ?1", &[&e.n]); };
    let Some((flow, n, step, attempt)) = e.request_id.as_deref().and_then(of_name) else { return forget() };
    // (nobody waits for it any more: the run is over, or another try has taken its place)
    let Some(h) = load(app, &flow, n) else { return forget() };
    let Some((i, r)) = h.current().into_iter().find(|(_, r)| r.step == step && r.attempt == attempt && matches!(r.state.as_str(), "working" | "waiting" | "paused")) else { return forget() };
    // (the first of a question and its answer is over: `asked` reads the rest)
    if !r.ask.is_empty() { return forget() }
    if r.stage < 2 { return }
    let with = format!("in:{}", e.n);
    let end = match said {
        Some((s, ..)) if s == "queued" => return,
        Some((s, _, Some(t))) if s == "taken" && t.how == botinbox::RUNNING => return,
        Some((s, _, Some(t))) if s == "taken" => { let said = t.said.as_deref().unwrap_or(""); match read(app, &h, &r, e, &with, (t.how == "error").then_some(said), now).await {
            Ok(Some(end)) => end,
            Ok(None) if t.how == "unknown" && unread(app, e.n, &Off::No(String::new()), now) => Said::none("unknown", ""),
            Ok(None) => { if t.how != "unknown" { unread_over(app, e.n); } return }
            Err(Off::Gone) => Said::none("closed", ""),
            Err(Off::No(_)) if matches!(t.how.as_str(), "stopped" | "unknown") => Said::none(&t.how, ""),
            Err(why) if !unread(app, e.n, &why, now) => return,
            Err(_) => match t.how.as_str() { "answered" | "quiet" if !said.is_empty() => Said { how: "answered".into(), text: said.into(), cut: true, ..Default::default() }, "error" => Said::none("error", said), w => Said::none(if w == "stopped" { w } else { "unknown" }, "") },
        } }
        // (the adapter gave it up, or knows it no more)
        _ => Said::none("refused", ""),
    };
    // (a question of his is the owner's at once, whoever works on meanwhile)
    let end = if question(app, &e.bot, &r.chat, e.created_at).is_some() { end } else { match whole(app, &h, i, &r, e, &[with], end.clone(), now).await {
        Ok(Some(end)) => end,
        Ok(None) => { unread_over(app, e.n); return }
        // (what has become of the rest does not read: what he has said to the message himself is his answer)
        Err(why) => if unread(app, e.n, &why, now) { end } else { return },
    } };
    finish(app, &h, i, &r, e, end, false, now);
}
/// The workers of the matter `m` of chat `chat`, as its journal `j` tells it — and, where the chat is the workflow's own, those nothing there tells of: an engine may show a command otherwise than it was given. `given` — since when they are looked for (ms).
fn hands_of(j: &roomread::Reader, m: &roomread::Matter, all: &[Value], chat: &str, own: bool, given: i64) -> Vec<String> {
    let known = |id: &str| m.gave.iter().any(|g| g == id) || j.words.iter().any(|w| w.gave.iter().any(|g| g == id));
    let more = crate::roomrun::workers(all, chat).filter(|w| own && w["created_at"].as_i64().unwrap_or(0) >= given.div_euclid(1000) - 5).filter_map(|w| w["id"].as_str()).filter(|id| !known(id)).map(str::to_string);
    m.gave.iter().cloned().chain(more).collect()
}
/// What came of a step in whole, once his turn for the message — or for the owner's answer to his question: `with`, their names in the journal of his chat — has ended with `end`: None — a worker he has given the work to is at it, or has just come back and he has not said yet what it has brought,
/// or a wait he has set for it stands. The last thing he has said of the matter is his answer.
#[allow(clippy::too_many_arguments)]
async fn whole(app: &App, h: &Held, i: usize, r: &Row, e: &Entry, with: &[String], end: Said, now: i64) -> Result<Option<Said>, Off> {
    if end.how != "answered" { return Ok(Some(end)) }
    let (ws, chat, k) = (h.f.workspace.as_str(), r.chat.as_str(), key(h, r));
    let (all, Some(rec)) = (app.hub.chats_of(ws), app.hub.record_of(ws, chat)) else { return Ok(None) };
    let at_it = |hands: &[String]| all.iter().any(|w| goes_on(w) && hands.iter().any(|x| w["id"] == x.as_str()));
    // (a worker is at it for hours, and nothing has been said here meanwhile: the journal is not read again and again)
    let last = rec["last_seq"].as_i64().unwrap_or(0);
    if seen(app, &k, |s| s.read_at == last && { let h = s.hands.clone(); at_it(&h) }) { return Ok(None) }
    if !crate::roomrun::workers(&all, chat).any(|_| true) && !rec["wait_until"].is_u64() { return Ok(Some(end)) }
    let mut j = chatword::journal(app, ws, chat, (r.anchor - chatword::LEAD).max(last - chatword::MOST), None, None, Some(&rec)).await?;
    chatword::as_recorded(&mut j, Some(&rec));
    let of: Vec<i64> = with.iter().filter_map(|k| j.keys.get(k).copied()).collect();
    if of.is_empty() { return Ok(Some(end)) }
    let own = h.bot_at(i).is_some_and(|b| b.1 != "main");
    let m = j.matter(&of, own);
    let hands = hands_of(&j, &m, &all, chat, own, e.created_at);
    seen(app, &k, |s| (s.hands, s.read_at) = (hands.clone(), last));
    let mine = || (0..j.words.len()).filter(|x| m.mine[*x]);
    let queued = rec["queued"].as_array().into_iter().flatten().filter_map(|q| q["qid"].as_str()).any(|q| q.strip_prefix("ev:").is_some_and(|q| hands.iter().any(|g| q.starts_with(&format!("{g}:")))));
    if at_it(&hands) || queued || m.waits && rec["wait_until"].is_u64() || mine().any(|x| j.works_on(x) || j.soon_on(x) || j.words[x].to == 0) { seen(app, &k, |s| s.home = None); return Ok(None) }
    // (it has ended, and he has not heard of it yet. One that is there no more says nothing)
    if m.out.iter().any(|w| all.iter().any(|x| x["id"] == w.as_str())) && now - seen(app, &k, |s| *s.home.get_or_insert(now)) < HEARD_SECS { return Ok(None) }
    let mut order: Vec<usize> = mine().filter(|x| j.words[*x].to > 0).collect(); order.sort_by_key(|x| j.words[*x].to);
    let Some(w) = order.last().map(|x| &j.words[*x]).filter(|w| w.to > end.to.unwrap_or(0)) else { return Ok(Some(end)) };
    // (a limit has cut him off: he goes on by himself when that is over)
    if matches!(w.bad, Some(roomread::Bad::Error(_))) && roomread::held(&rec) && rec["continues"] != false { return Ok(None) }
    if let Some(bad) = &w.bad { return Ok(Some(match bad { roomread::Bad::Stopped => Said::none("stopped", ""), roomread::Bad::Cut => Said::none("unknown", ""), roomread::Bad::Error(t) => Said::none("error", t) })) }
    let says = |t: &str| !t.trim().is_empty() && !crate::roomtext::quiet(t);
    // (a turn that adds nothing takes nothing back)
    Ok(Some(match order.iter().rev().map(|x| j.words[*x].text()).find(|t| says(t)) { Some(t) if !says(&end.text) || order.iter().any(|x| j.words[*x].text() == t && j.words[*x].to > end.to.unwrap_or(0)) => Said { text: t.into(), to: Some(w.to), ..end }, _ => end }))
}
/// What the end of his turn makes of the step — or he has asked the owner something in it, and the step waits with him. `last` — his questions count no more.
#[allow(clippy::too_many_arguments)]
fn finish(app: &App, h: &Held, i: usize, r: &Row, e: &Entry, end: Said, last: bool, now: i64) -> bool {
    let cond = h.is_condition(r);
    let since = r.ask.is_empty().then_some(e.created_at).unwrap_or_else(|| now_ms(r.since));
    let quiet = last || end.how != "answered";
    let q = if quiet { None } else { question(app, &e.bot, &r.chat, since).map(|(n, a)| format!("{n}:{a}")).filter(|q| *q != r.ask) };
    // (asked and answered between two looks: the turn for the owner's answer is still to come, and says what the step is to say. In his main chat it may be the answer to something else)
    let main = bots::one(app, &e.bot).ok().and_then(|b| b.chat_session).as_deref() == Some(r.chat.as_str());
    let told = if quiet || main || q.is_some() { None } else { answers(app, &e.bot, &r.chat).into_iter().find(|a| a.2 >= since && a.1 != r.ask).map(|a| a.1) };
    let j = judge(&end, cond, h.g.question_for(i).is_some());
    let cost = cost_in(app, &h.f.workspace, &r.chat);
    let worked = seen(app, &key(h, r), |s| s.worked).max(r.worked_s);
    let done = step(app, h, r, now, |o, cur| {
        o.c.execute("UPDATE bot_inbox SET ends = 0 WHERE n = ?1", params![e.n])?;
        let mut t = cur.clone();
        (t.worked_s, t.cost_usd, t.approx) = (worked, (cost.usd - t.base_usd).max(cur.cost_usd), cost.approx); t.unpriced |= cost.unpriced;
        t.next_at = None;
        if let Some(q) = told { (t.state, t.why, t.error, t.ask) = ("working".into(), String::new(), String::new(), q); return o.go(&cur, t, Some(&j.answer.clone().unwrap_or_default())) }
        if let Some(q) = q { (t.state, t.why, t.error, t.ask) = ("waiting".into(), "question".into(), String::new(), q); return o.go(&cur, t, Some(&j.answer.clone().unwrap_or_default())) }
        (t.state, t.why, t.error, t.exit) = (j.state.into(), j.why.into(), j.error.clone(), j.exit.into());
        if j.again { match TRY_AFTER_MIN.get(cur.tries as usize) { Some(m) => { (t.state, t.next_at) = ("paused".into(), Some(now + m * 60)); } None => t.state = "failed".into() } }
        o.go(&cur, t, j.answer.as_deref())
    });
    unread_over(app, e.n);
    app.runs.flows.still.lock().unwrap_or_else(|p| p.into_inner()).retain(|k, _| !k.starts_with(&format!("fl{}:", e.n)));
    done
}
/// `cond` — it was a condition that asked; `asked` — the last line is to answer a question.
fn judge(end: &Said, cond: bool, asked: bool) -> Judged {
    let failed = |why: &'static str, error: &str| if cond { Judged { state: "waiting", why: if why == "error" { "unclear" } else { why }, error: error.into(), ..Default::default() } } else { Judged { state: "failed", why, error: error.into(), ..Default::default() } };
    match end.how.as_str() {
        "answered" if cond => match flow::last_line(&end.text).1 { Last::Answer(e) => Judged { state: "done", exit: e.word(), ..Default::default() }, Last::Failed(w) => Judged { state: "waiting", why: "unclear", error: w, ..Default::default() }, _ => Judged { state: "waiting", why: "unclear", ..Default::default() } },
        // (he has nothing to add: that is an answer, and the next step is told so)
        "answered" if crate::roomtext::quiet(&end.text) => Judged { state: "done", why: QUIET, answer: Some(String::new()), ..Default::default() },
        "answered" => { let (body, last, exit) = answer_in(&end.text, asked); match last { Last::Failed(w) => Judged { answer: Some(body), ..failed("said", &w) }, _ if body.is_empty() && exit.is_empty() => failed("silent", ""), _ => Judged { state: "done", answer: Some(body), exit, ..Default::default() } } }
        "stopped" | "removed" => if cond { Judged { state: "waiting", why: "unclear", ..Default::default() } } else { Judged { state: "stopped", why: "owner", ..Default::default() } },
        // (a condition has no tries of its own: the owner decides, and reads why)
        "error" if cond => failed("error", &end.words),
        "error" => match steprun::transient(&end.words) { Some(k) => Judged { again: true, ..failed(if k == "limit" { "limit" } else { "network" }, &end.words) }, None => failed("error", &end.words) },
        "unknown" => Judged { again: !cond, ..failed("cut", "") },
        "closed" => failed("lost", ""),
        "empty" => failed(if cond { "error" } else { "silent" }, ""),
        _ => failed("not_given", ""),
    }
}

// ---------- a stop ----------

/// The turn a try of a bot's step may have is to be stopped: written with the change it belongs to, done by `halts`. (One that waits for the owner's answer may have it by now, and nobody has looked.)
pub(super) fn halt_in(c: &Connection, f: &Flow, run: &Run, g: &Graph, r: &Row, now: i64) -> Result<()> {
    let bot = g.at(&r.step).and_then(|i| { let i = if matches!(g.steps[i].kind, Kind::Condition { .. }) { g.asked_by(i)? } else { i }; match &g.steps[i].kind { Kind::Bot { bot, .. } => Some(bot.clone()), _ => None } });
    let Some(bot) = bot.filter(|_| r.stage > 0 && matches!(r.state.as_str(), "queued" | "working" | "waiting" | "paused")) else { return Ok(()) };
    c.execute("INSERT OR IGNORE INTO flow_halts (rid, bot, chat, floor, ask, at) VALUES (?1,?2,?3,?4,?5,?6)", params![name(&f.id, run.n, &r.step, r.attempt), bot, r.chat, r.anchor, r.ask, now])?;
    Ok(())
}
/// The owner's answers to questions of bot `bot` in chat `chat`, the newest first: their number in the inbox, item and question, when (ms).
fn answers(app: &App, bot: &str, chat: &str) -> Vec<(i64, String, i64)> {
    app.store.read(|c| { let mut st = c.prepare("SELECT n, json_extract(preview, '$.item') || ':' || json_extract(preview, '$.ask'), created_at FROM bot_inbox WHERE bot = ?1 AND chat = ?2 AND kind = 'answer' AND state NOT IN ('failed', 'removed') ORDER BY n DESC LIMIT 20")?; let v = st.query_map(params![bot, chat], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get(2)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default()
}
/// The workers bot `b` has given work of a step to — `with`, how the step's messages are named in the journal of his chat; `floor`, how far that went when it was given — are stopped, each by itself, as `/stop` of a messenger does it (msgrun.rs). Err — one of them could not be, now.
async fn stop_hands(app: &App, b: &Bot, chat: &str, with: &[String], floor: i64, given: i64) -> Result<(), String> {
    let (ws, all) = (b.workspace.as_str(), app.hub.chats_of(&b.workspace));
    // (whom it has is not known while it does not answer)
    if !app.hub.listening(ws) { return Err(chatword::words_of(&Off::Away)) }
    if !crate::roomrun::workers(&all, chat).any(goes_on) { return Ok(()) }
    let rec = app.hub.record_of(ws, chat);
    let last = rec.as_ref().and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    let j = match chatword::journal(app, ws, chat, (floor - chatword::LEAD).max(last - chatword::MOST), None, None, rec.as_ref()).await { Ok(j) => j, Err(Off::Gone) => return Ok(()), Err(w) => return Err(chatword::words_of(&w)) };
    let own = b.chat_session.as_deref() != Some(chat);
    let hands = hands_of(&j, &j.matter(&with.iter().filter_map(|k| j.keys.get(k).copied()).collect::<Vec<_>>(), own), &all, chat, own, given);
    for w in all.iter().filter(|w| goes_on(w)).filter_map(|w| w["id"].as_str()).filter(|w| hands.iter().any(|g| g == w)) {
        match chatword::ask(app, reqwest::Method::DELETE, &format!("/projects/{ws}/sessions/{w}?stop=1"), None).await { Ok(_) | Err(Off::Gone | Off::Asleep) => {} Err(w) => return Err(chatword::words_of(&w)) }
    }
    Ok(())
}
/// The stops owed to bots: each of the one turn it is about. One that does not come through in a quarter of an hour of a workspace that runs is given up: the turn has its end by then, or nobody knows of it.
pub(super) async fn halts(app: &Arc<App>, now: i64) {
    type Halt = (String, String, String, i64, String, i64);
    let owed: Vec<Halt> = app.store.read(|c| { let mut st = c.prepare("SELECT rid, bot, chat, floor, ask, at FROM flow_halts ORDER BY at")?; let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v) }).unwrap_or_default();
    for (rid, bot, chat, floor, ask, at) in owed {
        let paid = match (botinbox::of_flow(app, &bot, &rid), bots::one(app, &bot)) {
            // (the message may be on its way into the inbox this moment)
            (None, _) => now - at >= HALT_NEW_SECS,
            (_, Err(ApiError(code, _))) => code == axum::http::StatusCode::NOT_FOUND,
            (Some(e), Ok(b)) => {
                if app.hub.known(&b.workspace) && !flowchat::up(app, &b.workspace).await { continue }
                // (whoever works for it goes with it, also when his own turn is over, or waits for the owner's word. One that could not be stopped is asked again, for as long as his turn is)
                let hands = if e.state == "delivered" { stop_hands(app, &b, &chat, &[format!("in:{}", e.n), format!("ask:{ask}")], floor, e.created_at).await } else { Ok(()) };
                if let Err(why) = &hands { tracing::info!("workflow: the bot's workers were not stopped ({rid}): {why}"); }
                let gone = hands.is_ok() || now - at >= HALT_SECS;
                // (whose turn it is by now: the message's, or that of the owner's last answer to a question asked in it. In a chat of the workflow's own every one is; in his main one the owner may have answered something else since)
                let last = if ask.is_empty() { Some((e.n, format!("in:{}", e.n))) } else { answers(app, &b.id, &chat).into_iter().find(|a| a.1 == ask).map(|a| (a.0, format!("ask:{ask}"))) };
                // (nobody has answered it)
                let Some((n, with)) = last else { if !gone { continue } let _ = app.store.tx(|c| { c.execute("DELETE FROM flow_halts WHERE rid = ?1", params![rid])?; Ok(()) }); continue };
                // (it stands at a limit still: that is looked at once a minute, not at every pass for hours)
                let later = || app.runs.flows.later.lock().unwrap_or_else(|p| p.into_inner());
                if later().get(&rid).is_some_and(|t| now < *t) && app.hub.record_of(&b.workspace, &chat).as_ref().is_some_and(crate::roomread::held) { continue }
                later().remove(&rid);
                match chatword::take_back(app, &e, &chat, &with, None, floor, now_ms(now)).await {
                    Back::Done => match answers(app, &b.id, &chat).into_iter().find(|a| a.0 > n && b.chat_session.as_deref() != Some(chat.as_str())) {
                        Some((_, next, _)) => { let _ = app.store.tx(|c| { c.execute("UPDATE flow_halts SET ask = ?2 WHERE rid = ?1", params![rid, next])?; Ok(()) }); wake(app); false }
                        None => gone,
                    },
                    Back::Wait => false, Back::Later => { later().insert(rid.clone(), now + 60); now - at >= HALT_LIMIT_SECS }
                    Back::Again(why) => { tracing::info!("workflow: the bot's turn was not stopped ({rid}): {why}"); now - at >= HALT_SECS }
                }
            }
        };
        if paid && app.store.tx(|c| { c.execute("DELETE FROM flow_halts WHERE rid = ?1", params![rid])?; Ok(()) }).is_ok() { wake(app); }
    }
}

// ---------- the owner is told once ----------

/// Whether a step of a workflow may have asked for a turn of chat `chat` that has ended just now: then it is worth asking whose it was.
pub fn concerns(app: &App, ws: &str, chat: &str, now: i64) -> bool { !theirs(app, ws, chat, now - TOLD_SECS).is_empty() }
/// The tries that work in chat `chat`, or have ended there since `since`.
fn theirs(app: &App, ws: &str, chat: &str, since: i64) -> Vec<(String, i64, String, i64, i64, String)> {
    app.store.read(|c| {
        let mut st = c.prepare("SELECT s.flow, s.run, s.step, s.attempt, s.anchor, s.ask FROM flow_steps s JOIN flows f ON f.id = s.flow WHERE f.workspace = ?1 AND s.chat = ?2 AND s.stage = 2 AND (s.state IN ('working', 'waiting', 'paused') OR s.since > ?3)
            AND NOT EXISTS (SELECT 1 FROM flow_chats k WHERE k.workspace = ?1 AND k.chat = ?2)")?;
        let v = st.query_map(params![ws, chat, since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<_>>()?; Ok(v)
    }).unwrap_or_default()
}
/// Whether the turn that ended at event `last` of chat `chat`, or before it, was a step's: its workflow tells of it. (A journal that does not read says no: a notice too many is better than none. `now` — s.)
pub async fn asked_here(app: &App, ws: &str, chat: &str, last: i64, now: i64) -> bool { asked_by(app, ws, chat, last, now - TOLD_SECS).await.is_ok_and(|l| !l.is_empty()) }
/// … whose, by the tries that have ended there since `since`: the workflow, and those that stand behind its run (`flow_runs.after`). What he says when a worker of the step has come back is of the step, too. Err — the journal does not read now: nothing is known.
pub async fn asked_by(app: &App, ws: &str, chat: &str, last: i64, since: i64) -> Result<Vec<(String, String)>, Off> {
    let mine = theirs(app, ws, chat, since);
    let keys: Vec<(Vec<String>, String, i64)> = mine.iter().map(|m| { let n = app.store.inbox_rows("request_id = ?1", &[&name(&m.0, m.1, &m.2, m.3)]).ok().and_then(|mut l| l.pop()).map(|e| format!("in:{}", e.n)); (n.into_iter().chain((!m.5.is_empty()).then(|| format!("ask:{}", m.5))).collect(), m.0.clone(), m.1) }).filter(|k: &(Vec<String>, String, i64)| !k.0.is_empty()).collect();
    let Some(since) = mine.iter().map(|m| m.4).min().filter(|_| !keys.is_empty()) else { return Ok(vec![]) };
    let main = bots::listed(app).is_ok_and(|l| l.iter().any(|b| b.chat_session.as_deref() == Some(chat)));
    let since = (since - chatword::LEAD).max(last - chatword::MOST).max(0);
    let rec = app.hub.record_of(ws, chat);
    for again in 0..3 {
        match chatword::journal(app, ws, chat, since, (last > 0).then_some(last), None, rec.as_ref()).await {
            Ok(j) => {
                let Some(i) = (0..j.words.len()).filter(|i| j.words[*i].to > 0).max_by_key(|i| j.words[*i].to) else { return Ok(vec![]) };
                let theirs = |k: &[String]| j.matter(&k.iter().filter_map(|k| j.keys.get(k).copied()).collect::<Vec<_>>(), !main).mine[i];
                return Ok(keys.iter().filter(|k| theirs(&k.0)).map(|k| (k.1.clone(), app.store.read(|c| Ok(c.query_row("SELECT after FROM flow_runs WHERE flow = ?1 AND n = ?2", params![k.1, k.2], |r| r.get::<_, String>(0))?)).unwrap_or_default())).collect())
            }
            Err(Off::Away | Off::Core(_)) if again < 2 => tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 20 } else { 1_500 })).await,
            Err(why) => return Err(why),
        }
    }
    Err(Off::Away)
}
