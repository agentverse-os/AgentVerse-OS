//! A conversation by voice with a Codex chat: Codex's own voice, the realtime session of a thread (`thread/realtime/*` of the
//! app-server, probed live on 0.170.0). The sound goes between the person's device and OpenAI by WebRTC, by the ChatGPT subscription
//! the chat is signed in with; the engine creates the call and hands to its agent what is asked aloud.
//!
//! The page talks the language of Claude Code's calls (voicecall.rs) and knows no other; here it is spoken for the
//! app-server: a connection to make (`open`), its answer (`answer`), the states. Unlike Claude Code's, a call needs nothing of
//! the process: the usual `codex app-server` makes it, so nothing is started anew, and a talk may begin while the agent works —
//! what is asked aloud then goes into the turn it is in.
//!
//! App-server → adapter: `thread/realtime/started`, `/sdp {sdp}`, `/transcript/delta {role, delta}`, `/transcript/done
//! {role, text}`, `/itemAdded {item: {type: "handoff_request", input_transcript, active_transcript}}` — a request handed to the
//! agent, next to the turn it begins, before its `turn/started` or after —, `/error {message}`, `/closed {reason}`. The starts are done
//! one after another: a start over a live session closes that one first (`closed`), then begins (`started`) or fails (`error`, and
//! nothing more); an error of a live session is followed by its `closed`; a start that fails while it is prepared leaves the live
//! session alone. Every asked end is confirmed, though there be nothing to end.
//!
//! A turn begun aloud takes the model, the effort and the permissions from the thread, not from us: they are put there before
//! the talk (`thread/settings/update`), and a change of them in the middle of it is the chat's only once the thread has it
//! (`settings_to`) — so the record of the chat never says another mode than the one the next request aloud goes by.
//!
//! What the voice says of the agent's work is ours to choose (`clientManagedHandoffs`, as Codex's own terminal does): the answer of a
//! turn asked aloud, and that a decision is waited for. Left to the engine, the voice is given what the agent says on its way too — "I
//! will look into the folder" — as something to be spoken, and answers for it: asked how many files there were, it said "none" before
//! the agent had looked (live).
use super::speech::*;
use super::{began_now, finish, no, take_off, No, On, Way};
use crate::session::{now_ms, Meta, Session, Status};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

/// A chat whose process is still starting — or was stopped — has it by then, or there is no talk.
const READY_WAIT: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(40) };
/// A request handed over begins a turn at once: one that has not by then never will (after a refusal by its safety policy the engine
/// tells of requests and begins nothing).
const TURN_MS: u64 = if cfg!(test) { 200 } else { 20_000 };
/// The end of a live session follows its error within this; else the error was of the start that was asked for over it.
const ERROR_MS: u64 = if cfg!(test) { 100 } else { 3000 };
/// The end of a talk is confirmed by then, or it is over without (the common `HANG_UP_WAIT` is of the owner's button).
const ENDING_MS: u64 = if cfg!(test) { 400 } else { 12_000 };

/// What the voice is told when the agent waits for the owner: in English, as all of Codex's own words to it; it speaks the owner's language.
const NEEDS_APPROVAL: &str = "I need your approval to continue. Please review the request in the app.";
const NEEDS_ANSWER: &str = "I need your answer to continue. Please give it in the app. The question is:";
const TURN_FAILED: &str = "The work has stopped with an error. The details are in the app:";

/// What a call of a Codex chat keeps besides the common (`On::codex`).
#[derive(Default)]
pub(super) struct Own {
    /// The end was asked for (ms); 0 — it was not.
    ending: u64,
    /// The turns asked for aloud, by their ids: their answers are to be heard. `into` — the one the last request was taken to go into, though
    /// it may prove to have begun the next one; true: that turn is aloud for it alone. What could not be said while there was no connection.
    aloud: Vec<String>,
    into: Option<(String, bool)>,
    unsaid: Option<String>,
}

/// The sessions of the thread as the app-server has them (`Call::codex`), whatever became of the calls they were asked for: each is of a
/// call and a connection of it.
#[derive(Default)]
pub(super) struct Sessions {
    /// Asked for and not begun yet, in the order of the asking.
    starts: VecDeque<(u64, u64)>,
    live: Option<(u64, u64)>,
    /// An error told while a session lived, and when: of that session, when it closes with it; else of the first start asked for.
    error: Option<(String, u64)>,
}

/// Whether the chat's Codex is signed in by a ChatGPT subscription: the voice goes by it alone, the gate and a key have none.
pub(super) fn by_subscription(env: &HashMap<String, String>) -> bool {
    crate::codex::gate_config(env).is_none()
        && std::fs::read(crate::codex::codex_home(env).join("auth.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v| v.pointer("/tokens/access_token").and_then(|t| t.as_str()).is_some_and(|t| !t.is_empty()))
}

/// Of a call that goes by Codex's own voice: a chat of a Codex that works through the gate is talked with by another one (live.rs).
fn on_of<T>(s: &Session, n: Option<u64>, f: impl FnOnce(&mut On) -> T) -> Option<T> { with(s, n, |on, _| f(on)) }
fn with<T>(s: &Session, n: Option<u64>, f: impl FnOnce(&mut On, &mut Sessions) -> T) -> Option<T> {
    let mut c = s.call.lock().unwrap();
    let c = &mut *c;
    c.on.as_mut().filter(|on| on.way == Way::Codex && n.is_none_or(|n| on.n == n)).map(|on| f(on, &mut c.codex))
}
/// The page's present connection has its session.
fn running(on: &On, all: &Sessions) -> bool { all.live == Some((on.n, on.own.dial)) }

// ---- the connection ----

/// Call `n` is made: the chat has its process, the thread the settings of the chat, and the page is asked for a connection.
/// Everything after that is told by the app-server and the page (`said`, `line`).
pub(super) async fn connect(s: &Arc<Session>, n: u64) -> Result<(), No> {
    if !s.alive() {
        match super::raised(s).await {
            Ok(true) => {}
            Ok(false) => return Err(no("terminal", said!("the chat is open in a terminal — close the terminal to talk"))),
            Err(e) => return Err(no("start", said!("the agent did not start: {e:#}"))),
        }
    }
    if !s.wait_started(READY_WAIT).await { return Err(no("start", said!("Codex did not start in time — try again"))) }
    if on_of(s, Some(n), |_| ()).is_none() { return Ok(()) }
    if !s.alive() || s.codex.lock().unwrap().thread_id.is_none() { return Err(no("start", said!("the agent stopped without beginning the conversation"))) }
    {
        let _one = s.codex_settings_lock().await;
        let m = s.meta.lock().unwrap().clone();
        s.codex_settings(&m).await.map_err(|e| {
            let why = crate::i18n::said(&e);
            if cause(&why) == "too_old" { no("old", said!("this version of Codex cannot talk yet — update Codex in the workspace")) } else { no("start", said_no(why.now())) }
        })?;
    }
    on_of(s, Some(n), open);
    Ok(())
}

/// The owner changes the model, the effort, the tier or the permissions while the chat is talked with (under the lock of the settings,
/// session.rs): the thread takes the new ones before the record says them. With no thread there — the process is starting — it is given
/// them by whoever makes the call (`connect`).
pub(super) async fn settings_to(s: &Session, change: impl FnOnce(&mut Meta)) -> anyhow::Result<()> {
    if !s.alive() || s.status() == Status::Starting || s.codex.lock().unwrap().thread_id.is_none() { return Ok(()) }
    let mut m = s.meta.lock().unwrap().clone();
    change(&mut m);
    let Err(e) = s.codex_settings(&m).await else { return Ok(()) };
    let why = said_no(&format!("{e:#}"));
    if e.downcast_ref::<crate::session::Unanswered>().is_none() { anyhow::bail!(said!("Codex did not accept the new settings, they stay as they were: {why}")) }
    // what the thread goes by is not known any more: nothing is to begin by it
    if let Some(v) = on_of(s, None, |on| on.n).and_then(|n| stop(s, n)) { let _ = s.write(&v).await; }
    anyhow::bail!(said!("Codex did not answer the change of settings, and the conversation by voice has ended: {why}"))
}

/// What the page says of the sound of connection `dial`.
pub(super) fn line(s: &Arc<Session>, n: u64, dial: Option<&Value>, l: &Value) {
    let Some(d) = dial.and_then(|d| d.as_u64()).filter(|d| on_of(s, Some(n), |on| on.own.dial == *d) == Some(true)) else { return };
    match l.get("event").and_then(|e| e.as_str()).unwrap_or("") {
        "offer" => { let (s, sdp) = (s.clone(), l.get("sdp").and_then(|x| x.as_str()).unwrap_or("").to_string()); tokio::spawn(async move { offer(&s, n, d, sdp).await }); }
        "connected" => connected(s, n),
        "lost" => { on_of(s, Some(n), |on| super::heard::lost(on, false)); again(s, n) }
        "refused" => over(s, n, "no_offer".into()),
        _ => {}
    }
}

/// The offer of the device becomes a session of the thread; its answer comes as a notification (`/sdp`).
async fn offer(s: &Arc<Session>, n: u64, dial: u64, sdp: String) {
    let thread = s.codex.lock().unwrap().thread_id.clone();
    let before = with(s, Some(n), |on, all| {
        if on.own.dial != dial { return None }
        // (from here on the app-server has heard of the call: its end is to be asked for)
        on.told = true;
        all.starts.push_back((n, dial));
        Some(remembered(on))
    }).flatten();
    let (Some(thread), Some(before)) = (thread, before) else { return };
    let mut p = json!({ "threadId": thread, "outputModality": "audio", "version": "v3", "clientManagedHandoffs": true, "transport": { "type": "webrtc", "sdp": sdp } });
    if !before.is_empty() { p["initialItems"] = json!(before); }
    if let Err(e) = s.codex_call("thread/realtime/start", p).await { failed(s, (n, dial), &crate::i18n::said(&e)); }
}

/// A session asked for did not begin: the end of the talk, unless its connection was given up already, or its call.
fn failed(s: &Arc<Session>, start: (u64, u64), why: &crate::i18n::Said) {
    s.call.lock().unwrap().codex.starts.retain(|x| *x != start);
    if on_of(s, Some(start.0), |on| on.own.dial == start.1) == Some(true) { over(s, start.0, cause(why)); }
}

fn connected(s: &Arc<Session>, n: u64) {
    let up = on_of(s, Some(n), |on| (is_up(on), on.codex.unsaid.take()));
    let Some((began, unsaid)) = up else { return };
    if let Some(t) = unsaid { speak(s, t); }
    if !began { return }
    began_now(s);
    let s = s.clone();
    tokio::spawn(async move { loop { tokio::time::sleep(LOOK).await; if !look(&s, n) { break } } });
}

/// What nobody tells: the voice has fallen silent, a phrase has no answer, a new connection does not come about, an error was of a
/// start. False — the call is over.
fn look(s: &Arc<Session>, n: u64) -> bool {
    let now = now_ms();
    let seen = with(s, Some(n), |on, all| {
        falls_silent(on, now);
        // the live session has not closed after its error: the error was of the start asked for over it — or there is nothing to wait for
        if let Some((why, _)) = all.error.take_if(|(_, at)| now.saturating_sub(*at) > ERROR_MS) { return Some(Err((all.starts.front().copied(), why))) }
        // (an end asked for and not confirmed is the end all the same)
        if on.codex.ending > 0 && now.saturating_sub(on.codex.ending) > ENDING_MS { return Some(Ok("hung_up")) }
        (on.own.up_at == 0 && now.saturating_sub(on.own.made_at) > ANEW_MS).then_some(Ok("media_lost_closed"))
    });
    match seen {
        None => return false,
        Some(None) => {}
        Some(Some(Ok(cause))) => over(s, n, cause.into()),
        Some(Some(Err((Some(start), why)))) => failed(s, start, &why.into()),
        Some(Some(Err((None, why)))) => over(s, n, cause(&why.into())),
    }
    true
}

/// The sound is lost — another network, a sleep of the device —: a new connection, which the voice is told the talk so far for. The old
/// session lives until the new one takes its place, and may finish a phrase.
fn again(s: &Arc<Session>, n: u64) {
    if let Some(c) = on_of(s, Some(n), anew).flatten() { over(s, n, c.into()); }
}

/// The end of call `n` is asked of the app-server; `closed` confirms it. Nothing is waited for: whoever asked goes on.
pub(super) fn stop(s: &Session, n: u64) -> Option<Value> {
    let thread = s.codex.lock().unwrap().thread_id.clone()?;
    on_of(s, Some(n), |on| on.codex.ending = now_ms())?;
    Some(stop_of(s, &thread))
}
fn stop_of(s: &Session, thread: &str) -> Value {
    let id = s.next_ctrl_id();
    json!({ "jsonrpc": "2.0", "id": id.parse::<u64>().map(Value::from).unwrap_or(Value::String(id)), "method": "thread/realtime/stop", "params": { "threadId": thread } })
}
/// A session begun for a call that is over: nobody has it, and it is not left open. (One asked for after it closes it by itself.)
fn stray(s: &Arc<Session>) {
    if !s.call.lock().unwrap().codex.starts.is_empty() { return }
    let Some(thread) = s.codex.lock().unwrap().thread_id.clone() else { return };
    let s = s.clone();
    tokio::spawn(async move { let _ = s.write(&stop_of(&s, &thread)).await; });
}

/// The call is over on our side, for `cause`: whatever session of it the app-server has is not left behind.
fn over(s: &Arc<Session>, n: u64, cause: String) {
    let ask = if on_of(s, Some(n), |on| on.told) == Some(true) { stop(s, n) } else { None };
    if let Some(on) = take_off(s, n) {
        // (words that are none of ours may hold anything: what is logged is the kind)
        tracing::info!("session {}: the conversation by voice with Codex broke off: {}", &s.id()[..8], if KNOWN.contains(&cause.as_str()) { cause.as_str() } else { "error" });
        finish(s, on, json!({ "cause": cause, "normal": cause == "hung_up" }), None);
    }
    if let Some(v) = ask { let s = s.clone(); tokio::spawn(async move { let _ = s.write(&v).await; }); }
}

// ---- what the app-server says ----

/// Every notification of the app-server about the voice (`codex_on_message`); true — it was one.
pub(super) fn said(s: &Arc<Session>, method: &str, p: &Value) -> bool {
    let Some(what) = method.strip_prefix("thread/realtime/") else { return false };
    let word = |k: &str| p.get(k).and_then(|x| x.as_str()).unwrap_or("");
    let who = if word("role") == "assistant" { VOICE } else { OWNER };
    match what {
        "started" => {
            let begun = { let mut c = s.call.lock().unwrap(); c.codex.error = None; c.codex.live = c.codex.starts.pop_front(); c.codex.live.map(|(n, _)| n) };
            // (what the session before was saying is all it said)
            let words = begun.and_then(|n| on_of(s, Some(n), last_words));
            // called off while it was being asked for: the end has overtaken the beginning
            match words { Some(w) => tell(s, w), None => stray(s) }
        }
        // (of a connection the page has given up — nothing: the answer of the next one comes after it)
        "sdp" => { with(s, None, |on, all| if running(on, all) { on.push(json!({ "ev": "sound", "dial": on.own.dial, "line": { "op": "answer", "sdp": word("sdp") } })); }); }
        "transcript/delta" => { on_of(s, None, |on| hears(on, who, word("delta"))); }
        "transcript/done" => {
            let line = on_of(s, None, |on| ends(on, who, word("text")));
            tell(s, line.flatten().into_iter().collect());
        }
        "itemAdded" => match p.pointer("/item/type").and_then(|t| t.as_str()) {
            Some("handoff_request") => asked(s, &p["item"]),
            Some("input_audio_buffer.speech_started") => { on_of(s, None, |on| if on.own.up_at > 0 { on.own.said[OWNER].at = now_ms(); show(on, "hearing"); }); }
            _ => {}
        },
        "error" => {
            let why = word("message").to_string();
            // nothing is live: a start has failed, the first of those asked for; else the end of the live one follows — or does not (`look`)
            let first = { let mut c = s.call.lock().unwrap(); if c.codex.live.is_some() { c.codex.error = Some((why.clone(), now_ms())); None } else { c.codex.starts.front().copied() } };
            if let Some(start) = first { failed(s, start, &why.into()); }
        }
        "closed" => {
            let (live, error) = {
                let mut c = s.call.lock().unwrap();
                let all = &mut c.codex;
                let mut error = all.error.take();
                // closed at our word, not with its error: that was of the start asked for over it
                if word("reason") == "requested" && error.take().is_some() { all.starts.pop_front(); }
                (all.live.take(), error)
            };
            let end = on_of(s, None, |on| {
                let was = live == Some((on.n, on.own.dial));
                if on.codex.ending > 0 { return Some((on.n, json!({ "cause": "hung_up", "normal": true }))) }
                // the session a new connection takes the place of — closed for it, or by itself when its sound was lost
                if !was { return None }
                let long = on.since.is_some_and(|t| now_ms().saturating_sub(t) > LONG_MS);
                let cause = match error { Some((e, _)) => cause(&e.into()), None if long => "too_long".into(), None => "media_lost_closed".into() };
                Some((on.n, json!({ "cause": cause, "normal": false })))
            }).flatten();
            if let Some((n, end)) = end { if let Some(on) = take_off(s, n) { finish(s, on, end, None); } }
        }
        _ => {}
    }
    true
}

// ---- the agent's work ----

/// The agent is handed what was asked aloud: the owner's message, marked `voice`. The turn it begins — or the one it goes into — is told
/// by the app-server as any other. The voice may hand over the same words again while the agent is at them, whole or in part, though the
/// owner has said nothing since (live): they have asked once.
fn asked(s: &Arc<Session>, item: &Value) {
    let told = request(item);
    if told.is_empty() { return }
    let turn = s.codex_turn_by_voice();
    let handed = bare(item.get("input_transcript").and_then(|t| t.as_str()).unwrap_or(&told));
    let id = uuid::Uuid::new_v4().to_string();
    let asked = on_of(s, None, |on| {
        if !turn.begins && !on.own.fresh && format!(" {} ", on.own.request).contains(&format!(" {handed} ")) { return None }
        if let Some(t) = &turn.turn {
            let mut alone = on.codex.into.as_ref().is_some_and(|(x, alone)| x == t && *alone);
            if !on.codex.aloud.contains(t) { on.codex.aloud.push(t.clone()); alone = true; }
            if !turn.begins { on.codex.into = Some((t.clone(), alone)); }
        }
        let (text, lines) = taken(on, &id, item);
        on.own.request = bare(&text);
        on.own.fresh = false;
        on.asked += 1;
        Some((text, lines))
    });
    // (the words are known; and with no talk going on there are no lines of it)
    if asked == Some(None) { return }
    let (text, lines) = asked.flatten().unwrap_or((told, Vec::new()));
    s.voice_request(json!([{ "type": "text", "text": text }]), None, crate::session::Aloud { id: Some(id), lines: json!(lines) }, turn.begins);
    // the chat is not left "at work" on a request the engine has dropped, whether the talk still goes on or not
    if let Some(mark) = turn.awaited {
        let s = s.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(TURN_MS)).await;
            if s.codex_turn_dropped(mark) && s.status() == Status::Working { s.set_status(Status::Idle); s.drain_queue(); }
        });
    }
}

/// Turn `id` has begun by itself: during a talk it is of something asked aloud. A request taken to go into the turn before it, told while
/// that one was finishing, is of this one — true: it has been told.
pub(super) fn turn_began(s: &Session, id: &str) -> bool {
    on_of(s, None, |on| {
        let told = on.codex.into.take();
        if let Some((t, true)) = &told { on.codex.aloud.retain(|x| x != t); }
        on.codex.aloud.push(id.to_string());
        told.is_some()
    }) == Some(true)
}
/// Turn `id` is over: `answer` — empty when it was stopped —, or it has failed. One asked aloud is answered aloud; with the last one what
/// was asked is forgotten.
pub(super) fn turn_over(s: &Arc<Session>, id: &str, answer: &str, error: Option<&str>, last: bool) {
    let aloud = on_of(s, None, |on| {
        if last { on.own.request.clear(); }
        on.codex.into.take_if(|(t, _)| t == id);
        let was = on.codex.aloud.len();
        on.codex.aloud.retain(|x| x != id);
        was > on.codex.aloud.len()
    });
    if aloud != Some(true) { return }
    if error.is_some() || worded(answer) { on_of(s, None, super::heard::given); }
    match error { Some(e) => speak(s, format!("{TURN_FAILED} {}", said_no(e))), None if worded(answer) => speak(s, answer.to_string()), None => {} }
}
/// The agent waits for the owner's decision, or — `questions` — for their answer: given on the screen, and asked for aloud.
pub(super) fn waits(s: &Arc<Session>, questions: Option<&Value>) {
    let Some(turn) = s.codex.lock().unwrap().turn_id.clone() else { return };
    if on_of(s, None, |on| on.codex.aloud.contains(&turn)) != Some(true) { return }
    let asks: Vec<&str> = questions.and_then(|q| q.as_array()).into_iter().flatten().filter_map(|q| q.get("question").and_then(|t| t.as_str())).collect();
    speak(s, if questions.is_some() { format!("{NEEDS_ANSWER} {}", asks.join(" ")) } else { NEEDS_APPROVAL.into() });
}
/// The voice says it — in its own words; what there is no connection for is said when it is back. The app-server cuts what is too long.
/// Not a word goes to a session that is being ended: the app-server would take that for an error of the turn that runs.
fn speak(s: &Arc<Session>, text: String) {
    let Some(thread) = s.codex.lock().unwrap().thread_id.clone() else { return };
    let up = with(s, None, |on, all| {
        let up = running(on, all) && on.own.up_at > 0;
        if !up { super::heard::dropped(on); on.codex.unsaid = Some(text.clone()); }
        up
    });
    if up != Some(true) { return }
    let id = s.next_ctrl_id();
    let v = json!({ "jsonrpc": "2.0", "id": id.parse::<u64>().map(Value::from).unwrap_or(Value::String(id)), "method": "thread/realtime/appendSpeech", "params": { "threadId": thread, "text": text } });
    let s = s.clone();
    tokio::spawn(async move { let me = s.clone(); let _ = s.write_if(&v, move || with(&me, None, |on, all| on.codex.ending == 0 && running(on, all)) == Some(true)).await; });
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
