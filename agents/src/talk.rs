//! Conversations by voice with a chat: the owner's switch and limits, one conversation at a time on all devices, and the line between the page that talks and the
//! adapter of the chat's workspace (agentd voicecall.rs), through the core.
//!
//! Whose voice it is the adapter says (`can` of its greeting): the engine's own, by the subscription of the chat, or — a bot's, and every chat's that goes by the
//! gate (agentd voicecall/live.rs) — a live one of OpenAI's, whatever the chat works by. For that one the owner is asked apart, once (`live`): what is said, the
//! last messages and the short answers go to OpenAI also from a chat on Claude. The limits, the day's time and the one place are common to all.
//!
//! The sound never comes here: it goes between the device and the maker of the chat's engine — Anthropic, OpenAI. Through this line go the agreement about the
//! connection, the states and the owner's buttons — as they are, but for a start, which is judged here first. Nothing of it is logged but one line at the end of a
//! conversation: how much of the voice has come to the device and by which way it was let out there (`sounded`) — no word, name or address in it. An owner who says
//! "I do not hear it" cannot say more, and the page alone knows.
//!
//! What is kept: `talk` — the limits, `live` — the owner's word for the voice through the gate —, `voice` — the one the chats that are no bots' have there (a bot
//! has his own); `talk.day` — how many seconds were talked on the owner's day. The switch of the engines' own voices is the core's (`talk` of the policy for Claude
//! Code): it changes what the engines of all workspaces are told.
use crate::{ids, App, ApiError};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as TMsg;

/// The limits the owner agreed to: an hour a day, two minutes of silence.
const MINUTES: u64 = 60;
const SILENCE: u64 = 120;
const MINUTES_OK: std::ops::RangeInclusive<u64> = 5..=720;
const SILENCE_OK: std::ops::RangeInclusive<u64> = 30..=1800;
/// The voices of the live model by the route of the gate, the ones that were heard first (the others as Codex and OpenClaw name them for `gpt-live-1-codex`): the
/// names of OpenAI's API are others, and are refused there. None of them — the model's own, which is Cove.
pub const VOICES: [&str; 9] = ["juniper", "cove", "arbor", "breeze", "ember", "maple", "sol", "spruce", "vale"];
pub fn voice_ok(v: &str) -> bool { v.is_empty() || VOICES.contains(&v) }
/// The model of that voice, as its minutes stand in the book of spending, and what one costs, $ (agentd voicecall/live.rs).
pub const LIVE_MODEL: &str = "gpt-live-1-codex";
pub const LIVE_MINUTE: f64 = 0.05;
/// The page is told that the day's time is running out so long before.
const WARN: u64 = 60;
const TICK: Duration = if cfg!(test) { Duration::from_millis(40) } else { Duration::from_secs(1) };
/// The time talked is written down so often: a service that starts anew in the middle of a talk loses no more.
const SAVE: Duration = if cfg!(test) { Duration::from_millis(80) } else { Duration::from_secs(15) };
/// How often a conversation is looked at whose page has gone and may come back (agentd keeps it for a minute).
const LOOK: Duration = if cfg!(test) { Duration::from_millis(60) } else { Duration::from_secs(5) };
/// The spending limit of the workspace is looked at so often while a conversation goes on: what is asked aloud begins turns as a
/// message does.
const SPENT: Duration = if cfg!(test) { Duration::from_millis(80) } else { Duration::from_secs(30) };
/// A page says something every 20 s; one silent for so long has gone — its network changed under it, and the end of its socket never came.
const PAGE_SILENT: Duration = if cfg!(test) { Duration::from_millis(2500) } else { Duration::from_secs(75) };
/// The end of another conversation is waited for so long before this one begins.
const TAKE: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(12) };
/// A frame of the page: an offer of a connection is a few kilobytes.
const FRAME_MAX: usize = 256 * 1024;

#[derive(Default)]
pub struct Talk {
    on: Mutex<(u64, Option<Active>)>,
    /// One change of the day's count at a time.
    day: Mutex<()>,
}

/// The conversation that goes on, or is being set up.
#[derive(Clone)]
struct Active {
    id: u64,
    ws: String,
    session: String,
    device: String,
    /// with the voice of the gate
    live: bool,
    /// The line of the page it goes through now; None — the page has gone, the conversation is watched (`watch`).
    line: Option<mpsc::UnboundedSender<()>>,
}
impl Active { fn is(&self, ws: &str, session: &str, device: &str) -> bool { self.ws == ws && self.session == session && self.device == device } }

impl Talk {
    fn now(&self) -> Option<Active> { self.on.lock().unwrap().1.clone() }
    /// The conversation of this chat and device takes its place, or comes back to it with a new line; another one's stays.
    fn claim(&self, ws: &str, session: &str, device: &str, live: bool, line: mpsc::UnboundedSender<()>) -> Result<u64, Active> {
        let mut g = self.on.lock().unwrap();
        if let Some(a) = g.1.as_ref().filter(|a| !a.is(ws, session, device)) { return Err(a.clone()) }
        g.0 += 1;
        let id = g.0;
        g.1 = Some(Active { id, ws: ws.into(), session: session.into(), device: device.into(), live, line: Some(line) });
        Ok(id)
    }
    fn release(&self, id: u64) { let mut g = self.on.lock().unwrap(); if g.1.as_ref().is_some_and(|a| a.id == id) { g.1 = None; } }
    /// The page of conversation `id` has gone; true — it is still this one's, and is to be watched.
    fn leave(&self, id: u64) -> bool { let mut g = self.on.lock().unwrap(); match g.1.as_mut().filter(|a| a.id == id) { Some(a) => { a.line = None; true } None => false } }
    /// Conversation `id` goes through the line that has it still: another line of the same page may have taken its place.
    fn has(&self, id: u64) -> bool { self.on.lock().unwrap().1.as_ref().is_some_and(|a| a.id == id) }
    fn holds(&self, id: u64) -> bool { self.on.lock().unwrap().1.as_ref().is_some_and(|a| a.id == id && a.line.is_none()) }
}

struct Limits { minutes: u64, silence: u64, live: bool, voice: String }
fn limits(app: &App) -> Limits {
    let v = app.store.get_kv("talk").ok().flatten().unwrap_or(Value::Null);
    let n = |k: &str, ok: std::ops::RangeInclusive<u64>, d: u64| v.get(k).and_then(|x| x.as_u64()).filter(|x| ok.contains(x)).unwrap_or(d);
    Limits { minutes: n("minutes", MINUTES_OK, MINUTES), silence: n("silence", SILENCE_OK, SILENCE), live: v["live"] == true, voice: v["voice"].as_str().filter(|x| voice_ok(x)).unwrap_or("").to_string() }
}
fn today(app: &App) -> String { crate::routines::wall(crate::routines::owner_tz(app), chrono::Utc::now()).format("%Y-%m-%d").to_string() }
/// Seconds talked on the owner's day so far.
fn used(app: &App) -> u64 {
    app.store.get_kv("talk.day").ok().flatten().filter(|v| v["day"] == json!(today(app))).and_then(|v| v["secs"].as_f64()).unwrap_or(0.0) as u64
}
fn add(app: &App, t: Duration) {
    let _one = app.talk.day.lock().unwrap();
    let day = today(app);
    let was = app.store.get_kv("talk.day").ok().flatten().filter(|v| v["day"] == json!(day)).and_then(|v| v["secs"].as_f64()).unwrap_or(0.0);
    if let Err(e) = app.store.put_kv("talk.day", &json!({ "day": day, "secs": was + t.as_secs_f64() })) { tracing::warn!("conversation by voice: the time was not recorded: {e:#}"); }
}
fn left(app: &App) -> u64 { (limits(app).minutes * 60).saturating_sub(used(app)) }

async fn switched_on(app: &App) -> anyhow::Result<bool> { Ok(app.core_get("/agents/policy").await?.get("talk").and_then(|t| t.as_bool()).unwrap_or(false)) }

/// `GET /agents/api/talk`: the switch, the limits, what of the day is used, and the conversation that goes on.
async fn state(app: &App) -> anyhow::Result<Value> {
    let l = limits(app);
    Ok(json!({ "on": switched_on(app).await?, "live": l.live, "voice": l.voice, "voices": VOICES, "minutes": l.minutes, "silence": l.silence, "used": used(app), "active": app.talk.now().map(|a| json!({ "ws": a.ws, "session": a.session, "device": a.device })) }))
}
pub async fn get(State(app): State<Arc<App>>) -> Result<Json<Value>, ApiError> { Ok(Json(state(&app).await?)) }

/// `PUT /agents/api/talk` `{on?, live?, voice?, minutes?, silence?}`: what is not given stays. Switched off, the conversation that goes on by that voice ends.
pub async fn put(State(app): State<Arc<App>>, Json(b): Json<Value>) -> Result<Json<Value>, ApiError> {
    let bad = |m: crate::i18n::Said| ApiError(StatusCode::BAD_REQUEST, m);
    let o = b.as_object().ok_or_else(|| bad(said!("an object {{on?, live?, voice?, minutes?, silence?}} is needed")))?;
    let mut l = limits(&app);
    if let Some(v) = o.get("minutes") { l.minutes = v.as_u64().filter(|m| MINUTES_OK.contains(m)).ok_or_else(|| bad(said!("minutes a day: from 5 to 720")))?; }
    if let Some(v) = o.get("silence") { l.silence = v.as_u64().filter(|s| SILENCE_OK.contains(s)).ok_or_else(|| bad(said!("silence before the end: from 30 seconds to 30 minutes")))?; }
    if let Some(v) = o.get("live") { l.live = v.as_bool().ok_or_else(|| bad(said!("live must be true or false")))?; }
    if let Some(v) = o.get("voice") { l.voice = v.as_str().map(str::trim).filter(|x| voice_ok(x)).ok_or_else(|| bad(said!("the voice must be one of: {}", VOICES.join(", "))))?.to_string(); }
    let on = match o.get("on") { Some(v) => Some(v.as_bool().ok_or_else(|| bad(said!("on must be true or false")))?), None => None };
    if let Some(on) = on { app.core_call(reqwest::Method::PUT, "/agents/policy", Some(&json!({ "talk": on }))).await?; }
    app.store.put_kv("talk", &json!({ "minutes": l.minutes, "silence": l.silence, "live": l.live, "voice": l.voice }))?;
    if let Some(a) = app.talk.now().filter(|a| if a.live { !l.live } else { on == Some(false) }) { hang_up(&app, &a).await; }
    Ok(Json(state(&app).await?))
}

#[derive(Deserialize)]
pub struct CallQuery { #[serde(default)] device: String }
/// `GET /agents/api/talk/{ws}/{session}?device=`: the socket of a page that talks with the chat, or is about to.
pub async fn call(State(app): State<Arc<App>>, Path((ws, session)): Path<(String, String)>, Query(q): Query<CallQuery>, session_watch: Option<axum::Extension<crate::panelgate::SessionWatch>>, up: WebSocketUpgrade) -> Result<Response, ApiError> {
    if !ids::plain_id(&ws) || !ids::plain_id(&session) { return Err(ApiError(StatusCode::NOT_FOUND, said!("no such chat").into())) }
    if q.device.is_empty() || q.device.len() > 64 || !q.device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return Err(ApiError(StatusCode::BAD_REQUEST, said!("device is needed").into())) }
    // let in on a session (the login enforced): the line ends with it (panelgate.rs), and the conversation when no page comes back to it
    Ok(up.max_message_size(FRAME_MAX).on_upgrade(move |sock| async move { crate::panelgate::until_ended(session_watch.map(|w| w.0), line(app, sock, ws, session, q.device)).await; }))
}

fn text(v: &Value) -> Message { Message::Text(v.to_string().into()) }
fn error(code: &str, message: impl Into<String>) -> Value { json!({ "ev": "error", "code": code, "message": message.into() }) }

/// May this conversation begin, and is there a place for it: the switch, the day's time, the spending limit of the workspace, no other
/// conversation — or the other one ended first, when the owner has asked for that (`take`). Its number.
async fn begin(app: &Arc<App>, ws: &str, session: &str, device: &str, live: bool, take: bool, line: mpsc::UnboundedSender<()>) -> Result<u64, Value> {
    if live { if !limits(app).live { return Err(error("consent", t!("consent first: the sound and the last messages of the chat go to OpenAI"))) } } else { match switched_on(app).await { Ok(true) => {} Ok(false) => return Err(error("off", t!("conversation by voice is off in the settings"))), Err(e) => return Err(error("core", format!("{e:#}"))) } }
    if left(app) == 0 { let mut v = error("day_limit", t!("the day's time for conversations is used up")); v["minutes"] = json!(limits(app).minutes); return Err(v) }
    if let Some(l) = crate::botitems::day_limit(app, ws).await { return Err(error("budget", l.words)) }
    let t = Instant::now();
    loop {
        match app.talk.claim(ws, session, device, live, line.clone()) {
            Ok(id) => return Ok(id),
            Err(a) if !take || t.elapsed() > TAKE => { let mut v = error("elsewhere", t!("a conversation is already going on — in another chat or on another device")); v["ws"] = json!(a.ws); v["session"] = json!(a.session); return Err(v) }
            Err(a) => { hang_up(app, &a).await; tokio::time::sleep(TICK).await; }
        }
    }
}

/// The end of a conversation from aside — another device takes over, the switch is turned off, its page is gone and its time
/// is out: through the line of its page, or through one of our own under the same device.
async fn hang_up(app: &Arc<App>, a: &Active) {
    if a.line.as_ref().is_some_and(|l| l.send(()).is_ok()) { return }
    let path = format!("/projects/{}/sessions/{}/call?device={}", a.ws, a.session, a.device);
    let Ok(up) = app.core_ws(&path, None).await else { app.talk.release(a.id); return };
    let (mut tx, mut rx) = up.split();
    let _ = tx.send(TMsg::Text(json!({ "do": "hang_up" }).to_string().into())).await;
    let _ = tokio::time::timeout(TAKE, async {
        while let Some(Ok(m)) = rx.next().await {
            let TMsg::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
            if v["phase"] == "idle" || (v["ev"] == "hello" && v["mine"] != true) { break }
        }
    }).await;
    app.talk.release(a.id);
}

/// What of a conversation the line of its page knows.
struct Seen {
    id: Option<u64>,
    /// The talk goes on since the last time it was written down.
    saved: Option<Instant>,
    /// Nobody speaks since.
    quiet: Option<Instant>,
    working: bool,
    warned: bool,
    /// The end is asked for already.
    ending: bool,
    /// The chat is talked with through the gate, as its adapter has greeted the line.
    live: bool,
}
/// The voice the chat is to speak with there: its bot's own, or the common one of the chats that are no bots'; none — the model's.
fn voice_for(app: &App, ws: &str, session: &str) -> Option<String> { Some(match crate::bots::of_chat(app, ws, session) { Some(b) => b.voice, None => limits(app).voice }).filter(|v| voice_ok(v) && !v.is_empty()) }

/// One page's line: frames both ways, the start judged here, the time counted, and the conversation ended when the day's time or
/// the silence is out.
async fn line(app: Arc<App>, mut page: WebSocket, ws: String, session: String, device: String) {
    let up = match app.core_ws(&format!("/projects/{ws}/sessions/{session}/call?device={device}"), None).await {
        Ok(u) => u,
        Err(e) => {
            // (`for_good` — it was refused in words, and asking again changes nothing; else the core is starting, or the adapter is: a page in the
            // middle of a conversation comes back in a moment)
            let (words, for_good) = why(&e);
            let mut v = error("core", words);
            v["for_good"] = json!(for_good);
            let _ = page.send(text(&v)).await;
            let _ = page.send(Message::Close(None)).await;
            return
        }
    };
    let (mut tx, mut rx) = up.split();
    let (end_tx, mut end_rx) = mpsc::unbounded_channel::<()>();
    let mut s = Seen { id: None, saved: None, quiet: None, working: false, warned: false, ending: false, live: false };
    let mut tick = tokio::time::interval(TICK);
    let (mut heard_page, mut spent) = (Instant::now(), Instant::now());
    let hang = || TMsg::Text(json!({ "do": "hang_up" }).to_string().into());
    loop {
        tokio::select! {
            m = page.recv() => {
                heard_page = Instant::now();
                let t = match m { Some(Ok(Message::Text(t))) => t, Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break, _ => continue };
                let Ok(mut v) = serde_json::from_str::<Value>(&t) else { continue };
                if v["do"] == "sound" { tracing::info!("conversation by voice: {}", sounded(&v)); continue }
                // a voice is to be heard before it is chosen (`{do: "try", id, sdp, …}`): not before his word for it — the line goes from his device to OpenAI, by his subscription —, not over a
                // conversation, and not past the day's time or the spending limit
                if v["do"] == "try" && v.get("event").is_none() {
                    let no = if !limits(&app).live { Some(("consent", String::new())) } else if app.talk.now().is_some() { Some(("elsewhere", String::new())) } else if left(&app) == 0 { Some(("day_limit", String::new())) } else { crate::botitems::day_limit(&app, &ws).await.map(|l| ("budget", l.words)) };
                    if let Some((why, words)) = no { if page.send(text(&json!({ "ev": "try", "id": v["id"], "op": "over", "cause": why, "message": words }))).await.is_err() { break } continue }
                }
                if v["do"] == "start" {
                    match begin(&app, &ws, &session, &device, s.live, v["take"] == true, end_tx.clone()).await {
                        Ok(id) => { s.id = Some(id); s.ending = false; s.warned = false; }
                        Err(e) => { if page.send(text(&e)).await.is_err() { break } continue }
                    }
                    // whose voice it is to be is said here, not by the page; and which of the two the owner has agreed to: the chat may have another one by now
                    if let Some(o) = v.as_object_mut() { o.remove("voice"); }
                    v["live"] = json!(s.live);
                    if let Some(voice) = voice_for(&app, &ws, &session).filter(|_| s.live) { v["voice"] = json!(voice); }
                    if tx.send(TMsg::Text(v.to_string().into())).await.is_err() { break }
                    continue
                }
                if tx.send(TMsg::Text(t.as_str().into())).await.is_err() { break }
            }
            m = rx.next() => {
                let t = match m { Some(Ok(TMsg::Text(t))) => t, Some(Ok(TMsg::Close(_))) | Some(Err(_)) | None => break, _ => continue };
                if let Ok(v) = serde_json::from_str::<Value>(&t) { heard(&app, &mut s, &v, &ws, &session, &device, &end_tx); }
                if page.send(Message::Text(t.as_str().into())).await.is_err() { break }
            }
            _ = end_rx.recv() => { if tx.send(hang()).await.is_err() { break } }
            _ = tick.tick() => {
                // the page has gone without a word, or has come back through another line: this one counts and ends nothing any more
                if heard_page.elapsed() >= PAGE_SILENT || s.id.is_some_and(|id| !app.talk.has(id)) { break }
                let Some(saved) = s.saved else { continue };
                if saved.elapsed() >= SAVE { add(&app, saved.elapsed()); s.saved = Some(Instant::now()); }
                if s.ending { continue }
                if spent.elapsed() >= SPENT {
                    spent = Instant::now();
                    if let Some(l) = crate::botitems::day_limit(&app, &ws).await {
                        s.ending = true;
                        if tx.send(hang()).await.is_err() || page.send(text(&json!({ "ev": "limit", "why": "budget", "message": l.words }))).await.is_err() { break }
                        continue
                    }
                }
                let left = left(&app).saturating_sub(s.saved.map(|t| t.elapsed().as_secs()).unwrap_or(0));
                let silent = !s.working && s.quiet.is_some_and(|t| t.elapsed().as_secs() >= limits(&app).silence);
                let say = if left == 0 { json!({ "ev": "limit", "why": "day" }) } else if silent { json!({ "ev": "limit", "why": "silence" }) } else if left <= WARN && !s.warned { s.warned = true; json!({ "ev": "limit", "left": left }) } else { continue };
                if left == 0 || silent { s.ending = true; if tx.send(hang()).await.is_err() { break } }
                if page.send(text(&say)).await.is_err() { break }
            }
        }
    }
    let _ = tx.close().await;
    if let Some(t) = s.saved { add(&app, t.elapsed()); }
    // the page has gone and the conversation may go on without it: the sound does not need the page's line
    if let Some(id) = s.id { if app.talk.leave(id) { let live = s.saved.is_some(); tokio::spawn(watch(app, id, ws, session, device, live)); } }
}

/// The page's word about the sound of its conversation, for the journal of the service. Of what it sends only numbers and the words known here
/// are taken.
fn sounded(v: &Value) -> String {
    let secs = |k: &str| v[k].as_f64().filter(|x| x.is_finite() && (0.0..=86_400.0).contains(x)).map(|x| format!("{x:.0} s")).unwrap_or_else(|| "?".into());
    let word = |k: &str, known: &[&'static str]| known.iter().find(|w| v[k] == **w).copied().unwrap_or("other");
    let out = match v["out"].as_str() { Some("system") => "as in the system", Some("comms") => "communications device", Some("chosen") => "chosen by the owner", _ => "unknown" };
    let mut s = format!("the voice spoke for {}, {} of it reached the page; sound output — {out}; {} on {}", secs("spoke"), secs("came"), word("browser", &["Chrome", "Edge", "Firefox", "Safari", "Opera", "Samsung Internet", "Yandex"]), word("system", &["Windows", "Android", "macOS", "iOS", "Linux", "ChromeOS"]));
    if let Some(n) = v["anew"].as_u64().filter(|n| *n > 0) { s += &format!("; connections made anew because of silence: {}", n.min(99)); }
    if v["blocked"] == true { s += "; the browser waited for a touch to turn the sound on"; }
    s
}

/// What the adapter said, for what is kept here.
fn heard(app: &App, s: &mut Seen, v: &Value, ws: &str, session: &str, device: &str, line: &mpsc::UnboundedSender<()>) {
    // (an agent that waits for the owner's decision does nothing: a silence is a silence, and the request stays in the chat)
    let busy = |st: &Value| matches!(st.as_str(), Some("working" | "starting"));
    let mut state = v;
    match v["ev"].as_str() {
        Some("agent") => { s.working = busy(&v["status"]); if s.quiet.is_some() { s.quiet = Some(Instant::now()); } return }
        // the page is back at its conversation (or the service is, after a start of its own)
        Some("hello") => {
            s.working = busy(&v["agent"]);
            s.live = v["can"] == "live";
            if v["mine"] != true { return }
            if s.id.is_none() { s.id = app.talk.claim(ws, session, device, s.live, line.clone()).ok(); }
            state = &v["state"];
        }
        Some("error") => { if s.saved.is_none() { if let Some(id) = s.id.take() { app.talk.release(id); } } return }
        Some("state") => {}
        _ => return,
    }
    if state["phase"] == "calling" {
        if s.saved.is_none() && !state["since"].is_null() { s.saved = Some(Instant::now()); }
        s.quiet = if state["status"] == "listening" { s.quiet.or_else(|| Some(Instant::now())) } else { None };
    } else if state["phase"] == "idle" {
        if let Some(t) = s.saved.take() { add(app, t.elapsed()); }
        s.quiet = None;
        if let Some(id) = s.id.take() { app.talk.release(id); }
    }
}

/// A conversation whose page has gone: its time is counted while the adapter says it goes on, and it ends when the day's time is out.
/// Over — or taken up again by its page (`claim`), which counts it itself from then on.
async fn watch(app: Arc<App>, id: u64, ws: String, session: String, device: String, mut live: bool) {
    let mut missed = 0;
    loop {
        let t = Instant::now();
        tokio::time::sleep(LOOK).await;
        if !app.talk.holds(id) { return }
        match app.core_get(&format!("/projects/{ws}/sessions/{session}")).await {
            Ok(v) => {
                missed = 0;
                let c = v.pointer("/info/voice_call").or_else(|| v.get("voice_call")).cloned().unwrap_or(Value::Null);
                if c["device"] != json!(device) { app.talk.release(id); return }
                if live { add(&app, t.elapsed()); }
                live = live || !c["since"].is_null();
                if left(&app) == 0 { if let Some(a) = app.talk.now().filter(|a| a.id == id) { hang_up(&app, &a).await; } return }
            }
            // the workspace may have been stopped: with it went the conversation
            Err(_) => { missed += 1; if missed >= 3 { app.talk.release(id); return } }
        }
    }
}

/// Why the core did not open the line, in its own words when it has some, and whether that is its last word.
fn why(e: &anyhow::Error) -> (String, bool) {
    use tokio_tungstenite::tungstenite::Error as E;
    match e.downcast_ref::<E>() {
        Some(E::Http(r)) => {
            let body = r.body().as_ref().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            let said = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or(body);
            // an adapter of before has no such address
            if said.contains("404") || r.status().as_u16() == 404 { return (t!("the adapter of this workspace cannot hold a conversation yet — restart the workspace").into(), true) }
            (said.chars().take(300).collect(), r.status().is_client_error())
        }
        _ => (format!("{e:#}").chars().take(300).collect(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

    /// A core whose adapter is this test: every line a page opens is given out here, with what the service wrote into it.
    #[derive(Clone, Default)]
    struct Core { can: Arc<Mutex<String>>, on: Arc<Mutex<bool>>, lines: Arc<Mutex<Vec<(String, mpsc::UnboundedSender<Value>)>>>, told: Arc<Mutex<Vec<(String, Value)>>>, call: Arc<Mutex<Value>>, spent: Arc<Mutex<bool>> }
    type Page = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

    async fn bench(on: bool) -> (Arc<App>, Core, String, std::path::PathBuf) {
        let c = Core::default();
        *c.on.lock().unwrap() = on;
        let (c1, c2, c3, c4, c5) = (c.clone(), c.clone(), c.clone(), c.clone(), c.clone());
        let router = axum::Router::new()
            .route("/api/agents/policy", axum::routing::get(move || { let c = c1.clone(); async move { Json(json!({ "bypass": false, "talk": *c.on.lock().unwrap() })) } })
                .put(move |Json(b): Json<Value>| { let c = c2.clone(); async move { *c.on.lock().unwrap() = b["talk"] == true; Json(json!({ "talk": b["talk"] })) } }))
            .route("/api/agents/budgets/state", axum::routing::get(move || { let c = c5.clone(); async move { Json(json!([{ "scope": "ws", "per_day": 5.0, "spent": 5.5, "action": "stop", "blocked": *c.spent.lock().unwrap() }])) } }))
            .route("/api/projects/{p}/sessions/{id}", axum::routing::get(move || { let c = c3.clone(); async move { Json(json!({ "info": { "voice_call": *c.call.lock().unwrap() } })) } }))
            .route("/api/projects/{p}/sessions/{id}/call", axum::routing::get(move |Path((p, id)): Path<(String, String)>, Query(q): Query<CallQuery>, ws: WebSocketUpgrade| { let c = c4.clone(); async move {
                ws.on_upgrade(move |mut s| async move {
                    let name = format!("{p}/{id}/{}", q.device);
                    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
                    let _ = s.send(text(&json!({ "ev": "hello", "on": false, "can": *c.can.lock().unwrap(), "mine": c.call.lock().unwrap()["device"] == json!(q.device), "agent": "idle", "state": { "phase": "calling", "status": "speaking", "since": 5 } }))).await;
                    c.lines.lock().unwrap().push((name.clone(), tx));
                    loop { tokio::select! {
                        Some(v) = rx.recv() => { if s.send(text(&v)).await.is_err() { break } }
                        m = s.recv() => match m {
                            Some(Ok(Message::Text(t))) => { let v: Value = serde_json::from_str(&t).unwrap(); c.told.lock().unwrap().push((name.clone(), v.clone())); if v["do"] == "hang_up" { *c.call.lock().unwrap() = Value::Null; let _ = s.send(text(&json!({ "ev": "state", "phase": "idle", "end": { "cause": "hung_up", "normal": true } }))).await; } }
                            _ => break,
                        }
                    } }
                })
            } }));
        let (app, dir) = ids::tests::app_over(router).await;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let r = crate::routes(app.clone());
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        (app, c, addr, dir)
    }
    async fn page(addr: &str, session: &str, device: &str) -> Page {
        let (mut s, _) = connect_async(format!("ws://{addr}/agents/api/talk/ws/{session}?device={device}")).await.unwrap();
        assert_eq!(next(&mut s).await["ev"], "hello");
        s
    }
    async fn next(s: &mut Page) -> Value { loop { if let TMsg::Text(t) = tokio::time::timeout(Duration::from_secs(4), s.next()).await.expect("a frame").unwrap().unwrap() { return serde_json::from_str(&t).unwrap() } } }
    /// The service has let the page go.
    async fn closed(s: &mut Page) -> bool { tokio::time::timeout(Duration::from_secs(6), async { loop { match s.next().await { None | Some(Err(_)) | Some(Ok(TMsg::Close(_))) => return true, _ => {} } } }).await.unwrap_or(false) }
    async fn say(s: &mut Page, v: Value) { s.send(TMsg::Text(v.to_string().into())).await.unwrap(); }
    impl Core {
        fn from_adapter(&self, name: &str, v: Value) { let l = self.lines.lock().unwrap(); l.iter().rev().find(|(n, _)| n == name).unwrap().1.send(v).unwrap(); }
        fn told(&self, name: &str) -> Vec<String> { self.told.lock().unwrap().iter().filter(|(n, _)| n == name).map(|(_, v)| v["do"].as_str().unwrap().to_string()).collect() }
        async fn until(&self, what: impl Fn(&Self) -> bool) { for _ in 0..200 { if what(self) { return } tokio::time::sleep(Duration::from_millis(15)).await; } panic!("it did not happen: {:?}", self.told.lock().unwrap()); }
    }
    const LIVE: &str = r#"{"ev":"state","phase":"calling","status":"speaking","since":1}"#;
    fn live(status: &str) -> Value { let mut v: Value = serde_json::from_str(LIVE).unwrap(); v["status"] = json!(status); v }

    /// A start is judged here — the switch, then the place —; everything else passes both ways as it is.
    #[tokio::test]
    async fn a_start_is_judged_and_the_rest_passes() {
        let (app, core, addr, dir) = bench(false).await;
        let mut p = page(&addr, "s1", "phone").await;
        say(&mut p, json!({ "do": "start" })).await;
        assert_eq!(next(&mut p).await["code"], "off");
        assert!(core.told("ws/s1/phone").is_empty(), "the adapter has not heard of it");
        *core.on.lock().unwrap() = true;
        say(&mut p, json!({ "do": "start", "force": true })).await;
        say(&mut p, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start", "line"]).await;
        assert_eq!(core.told.lock().unwrap()[1].1["line"]["sdp"], "v=0");
        core.from_adapter("ws/s1/phone", json!({ "ev": "sound", "dial": 1, "line": { "op": "answer", "sdp": "v=1" } }));
        assert_eq!(next(&mut p).await["line"]["sdp"], "v=1");
        let st: Value = reqwest::get(format!("http://{addr}/agents/api/talk")).await.unwrap().json().await.unwrap();
        assert_eq!((st["on"].clone(), st["minutes"].clone(), st["silence"].clone(), st["active"]["session"].clone()), (json!(true), json!(60), json!(120), json!("s1")));
        // a refusal of the adapter gives the place back
        core.from_adapter("ws/s1/phone", json!({ "ev": "error", "code": "busy" }));
        assert_eq!(next(&mut p).await["code"], "busy");
        assert!(app.talk.now().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One conversation at a time: a second device hears where the first one is, and takes over when the owner says so.
    #[tokio::test]
    async fn one_conversation_at_a_time() {
        let (app, core, addr, dir) = bench(true).await;
        let mut a = page(&addr, "s1", "phone").await;
        say(&mut a, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start"]).await;
        let mut b = page(&addr, "s2", "laptop").await;
        say(&mut b, json!({ "do": "start" })).await;
        let v = next(&mut b).await;
        assert_eq!((v["code"].as_str(), v["session"].as_str()), (Some("elsewhere"), Some("s1")));
        assert!(core.told("ws/s2/laptop").is_empty());
        say(&mut b, json!({ "do": "start", "take": true })).await;
        core.until(|c| c.told("ws/s2/laptop") == ["start"]).await;
        assert_eq!((core.told("ws/s1/phone"), next(&mut a).await["phase"].clone()), (vec!["start".into(), "hang_up".into()], json!("idle")));
        assert_eq!(app.talk.now().unwrap().session, "s2");
        // switched off in the settings: the conversation ends too
        let r = reqwest::Client::new().put(format!("http://{addr}/agents/api/talk")).json(&json!({ "on": false, "minutes": 30 })).send().await.unwrap();
        assert_eq!(r.status(), 200);
        core.until(|c| c.told("ws/s2/laptop").last().map(String::as_str) == Some("hang_up")).await;
        core.until(|_| app.talk.now().is_none()).await;
        assert_eq!(limits(&app).minutes, 30);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The spending limit of the workspace: with it used up no conversation begins, and one that goes on ends — with the words of it.
    #[tokio::test]
    async fn the_spending_limit_ends_a_conversation_too() {
        let (app, core, addr, dir) = bench(true).await;
        *core.spent.lock().unwrap() = true;
        let mut p = page(&addr, "s1", "phone").await;
        say(&mut p, json!({ "do": "start" })).await;
        let v = next(&mut p).await;
        assert_eq!((v["code"].as_str(), v["message"].as_str().unwrap().contains("$5.50 of $5.00")), (Some("budget"), true));
        assert!(core.told("ws/s1/phone").is_empty() && app.talk.now().is_none());
        *core.spent.lock().unwrap() = false;
        say(&mut p, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start"]).await;
        core.from_adapter("ws/s1/phone", live("speaking"));
        assert_eq!(next(&mut p).await["phase"], "calling");
        *core.spent.lock().unwrap() = true;
        let v = next(&mut p).await;
        assert_eq!((v["ev"].as_str(), v["why"].as_str(), v["message"].as_str().is_some()), (Some("limit"), Some("budget"), true));
        core.until(|c| c.told("ws/s1/phone").last().map(String::as_str) == Some("hang_up")).await;
        core.until(|_| app.talk.now().is_none()).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The network of the phone changes: its page is back through a new line, the old one never closed. The old one is let go at once — it
    /// neither ends the conversation for its silence nor counts its time once more. A page that says nothing at all is let go too.
    #[tokio::test]
    async fn an_old_line_of_the_page_has_no_say() {
        let (app, core, addr, dir) = bench(true).await;
        let mut a = page(&addr, "s1", "phone").await;
        say(&mut a, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start"]).await;
        core.from_adapter("ws/s1/phone", live("listening"));
        assert_eq!(next(&mut a).await["phase"], "calling");
        *core.call.lock().unwrap() = json!({ "device": "phone", "since": 5 });
        let first = app.talk.now().unwrap().id;
        let mut b = page(&addr, "s1", "phone").await;
        core.until(|_| app.talk.now().is_some_and(|t| t.id != first)).await;
        assert!(closed(&mut a).await, "the old line is let go");
        assert_eq!((core.told("ws/s1/phone"), app.talk.now().unwrap().line.is_some()), (vec!["start".to_string()], true));
        for _ in 0..4 { tokio::time::sleep(Duration::from_millis(400)).await; say(&mut b, json!({ "do": "ping" })).await; }
        assert!(app.talk.now().unwrap().line.is_some(), "a page that says something stays");
        assert!(used(&app) <= 3, "the time is counted once: {}", used(&app));
        assert!(closed(&mut b).await, "one that fell silent does not");
        assert!(app.talk.now().unwrap().line.is_none(), "the conversation itself goes on without it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The agent waits for the owner's decision: nobody speaks, nothing is done — a silence like any other. While it works — none.
    #[tokio::test]
    async fn a_silence_is_counted_while_the_agent_waits_for_the_owner() {
        let (app, _core, _addr, dir) = bench(true).await;
        let (line, _rx) = mpsc::unbounded_channel();
        let mut s = Seen { id: None, saved: None, quiet: None, working: false, warned: false, ending: false, live: false };
        heard(&app, &mut s, &live("listening"), "ws", "s1", "phone", &line);
        for (status, works) in [("working", true), ("waiting", false), ("starting", true), ("idle", false)] {
            heard(&app, &mut s, &json!({ "ev": "agent", "status": status }), "ws", "s1", "phone", &line);
            assert_eq!((s.working, s.quiet.is_some()), (works, true), "{status}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The time talked is counted from the moment there is a connection, and the day's end of it ends the conversation; the next
    /// one does not begin until the owner's next day.
    #[tokio::test]
    async fn the_days_time_is_counted_and_ends_the_conversation() {
        let (app, core, addr, dir) = bench(true).await;
        app.store.put_kv("talk", &json!({ "minutes": 5, "silence": 120 })).unwrap();
        app.store.put_kv("talk.day", &json!({ "day": today(&app), "secs": 299.2 })).unwrap();
        let mut p = page(&addr, "s1", "phone").await;
        say(&mut p, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start"]).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(used(&app), 299, "not while it is being set up");
        core.from_adapter("ws/s1/phone", live("speaking"));
        assert_eq!(next(&mut p).await["phase"], "calling");
        assert_eq!(next(&mut p).await, json!({ "ev": "limit", "left": 1 }));
        assert_eq!(next(&mut p).await, json!({ "ev": "limit", "why": "day" }));
        assert_eq!(next(&mut p).await["phase"], "idle");
        assert_eq!((left(&app), app.talk.now().is_none()), (0, true));
        say(&mut p, json!({ "do": "start" })).await;
        let v = next(&mut p).await;
        assert_eq!((v["code"].as_str(), v["minutes"].as_u64()), (Some("day_limit"), Some(5)));
        app.store.put_kv("talk.day", &json!({ "day": "2026-01-01", "secs": 9999.0 })).unwrap();
        assert_eq!(left(&app), 300, "yesterday's talk is yesterday's");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Nobody speaks: the conversation ends by itself — but not while the agent works on what it was asked.
    #[tokio::test]
    async fn silence_ends_a_conversation_unless_the_agent_works() {
        let (app, core, _addr, dir) = bench(true).await;
        app.store.put_kv("talk", &json!({ "minutes": 60, "silence": 30 })).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut s = Seen { id: None, saved: None, quiet: None, working: false, warned: false, ending: false, live: false };
        let hear = |s: &mut Seen, v: Value| heard(&app, s, &v, "ws", "s1", "phone", &tx);
        hear(&mut s, live("listening"));
        let first = s.quiet.expect("it is quiet");
        hear(&mut s, live("listening"));
        assert_eq!(s.quiet, Some(first), "a state said again does not begin the silence anew");
        hear(&mut s, live("hearing"));
        assert!(s.quiet.is_none());
        hear(&mut s, live("listening"));
        hear(&mut s, json!({ "ev": "agent", "status": "working" }));
        assert!(s.working);
        let at_work = s.quiet.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        hear(&mut s, json!({ "ev": "agent", "status": "idle" }));
        assert!(!s.working && s.quiet.unwrap() > at_work, "the silence is counted from the end of the work");
        drop(core);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The page goes: the conversation keeps its place and its time is counted while the adapter says it goes on; the page comes
    /// back to it; one that is over is let go.
    #[tokio::test]
    async fn a_conversation_without_its_page_is_watched() {
        let (app, core, addr, dir) = bench(true).await;
        let mut p = page(&addr, "s1", "phone").await;
        say(&mut p, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start"]).await;
        *core.call.lock().unwrap() = json!({ "device": "phone", "since": 1 });
        core.from_adapter("ws/s1/phone", live("speaking"));
        next(&mut p).await;
        drop(p);
        core.until(|_| app.talk.now().is_some_and(|a| a.line.is_none())).await;
        let day = || app.store.get_kv("talk.day").unwrap().unwrap()["secs"].as_f64().unwrap();
        let before = day();
        tokio::time::sleep(LOOK * 4).await;
        assert!(day() > before && app.talk.now().is_some());
        // back: the line is its own again, nobody watches beside it
        let mut p = page(&addr, "s1", "phone").await;
        core.until(|_| app.talk.now().is_some_and(|a| a.line.is_some())).await;
        say(&mut p, json!({ "do": "mute", "muted": true })).await;
        core.until(|c| c.told("ws/s1/phone").last().map(String::as_str) == Some("mute")).await;
        drop(p);
        core.until(|_| app.talk.now().is_some_and(|a| a.line.is_none())).await;
        // gone from the adapter: the place is free
        *core.call.lock().unwrap() = Value::Null;
        core.until(|_| app.talk.now().is_none()).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The voice through the gate has the owner's word of its own: the switch of the engines' voices opens nothing there, nor does his word for it open them. The limits, the one
    /// place and the day's time are common; taken back, it ends the conversation that goes on by it, and no other.
    #[tokio::test]
    async fn the_gates_voice_asks_apart() {
        let (app, core, addr, dir) = bench(true).await;
        *core.can.lock().unwrap() = "live".into();
        let http = reqwest::Client::new();
        let put = |b: Value| { let (http, addr) = (http.clone(), addr.clone()); async move { let r = http.put(format!("http://{addr}/agents/api/talk")).json(&b).send().await.unwrap(); (r.status().as_u16(), r.json::<Value>().await.unwrap_or(Value::Null)) } };
        let mut p = page(&addr, "s1", "phone").await;
        say(&mut p, json!({ "do": "start" })).await;
        assert_eq!(next(&mut p).await["code"], "consent");
        assert!(core.told("ws/s1/phone").is_empty() && app.talk.now().is_none());
        let (st, v) = put(json!({ "live": true, "voice": "cove" })).await;
        assert_eq!((st, &v["live"], &v["voice"], &v["on"], v["voices"].as_array().unwrap().len()), (200, &json!(true), &json!("cove"), &json!(true), 9));
        // whose voice it is the service says: the page has none to give
        say(&mut p, json!({ "do": "start", "voice": "ember", "force": true })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start"]).await;
        assert_eq!(core.told.lock().unwrap()[0].1, json!({ "do": "start", "voice": "cove", "live": true, "force": true }));
        // the switch of the engines' voices is not its own
        *core.on.lock().unwrap() = false;
        assert_eq!(put(json!({ "on": false })).await.0, 200);
        assert_eq!(app.talk.now().map(|a| (a.session, a.live)), Some(("s1".to_string(), true)));
        // … a chat of a subscription asks for that one, and has no voice named
        *core.can.lock().unwrap() = "yes".into();
        let mut q = page(&addr, "s2", "laptop").await;
        say(&mut q, json!({ "do": "start", "take": true })).await;
        assert_eq!(next(&mut q).await["code"], "off");
        *core.on.lock().unwrap() = true;
        assert_eq!(put(json!({ "live": false })).await.1["live"], false);
        core.until(|_| app.talk.now().is_none()).await;
        assert_eq!(core.told("ws/s1/phone").last().map(String::as_str), Some("hang_up"));
        say(&mut q, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/s2/laptop") == ["start"]).await;
        assert_eq!(core.told.lock().unwrap().iter().rev().find(|(n, _)| n == "ws/s2/laptop").unwrap().1, json!({ "do": "start", "live": false }));
        assert_eq!((put(json!({ "voice": "cedar" })).await.0, put(json!({ "live": "yes" })).await.0, limits(&app).voice), (400, 400, "cove".to_string()));
        // the day's time is one for all of them
        *core.can.lock().unwrap() = "live".into();
        put(json!({ "live": true })).await;
        app.store.put_kv("talk.day", &json!({ "day": today(&app), "secs": 99_999.0 })).unwrap();
        let mut p = page(&addr, "s3", "phone").await;
        say(&mut p, json!({ "do": "start", "take": true })).await;
        assert_eq!(next(&mut p).await["code"], "day_limit");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot speaks with his own voice, in the main chat and in the ones beside it; a voice may be tried first — not over a conversation, nor past a limit.
    #[tokio::test]
    async fn a_bot_has_a_voice_of_his_own() {
        let (app, core, addr, dir) = bench(true).await;
        *core.can.lock().unwrap() = "live".into();
        app.store.put_kv("talk", &json!({ "live": true, "voice": "cove" })).unwrap();
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "slug": "pilot", "voice": "juniper", "chat_session": "b1", "threads": [{ "session": "b2" }] }, { "id": "b1b2c3d4e5f6", "workspace": "ws", "name": "Lira", "slug": "lira", "chat_session": "b3" }])).unwrap();
        assert_eq!(["b1", "b2", "b3", "s9"].map(|s| voice_for(&app, "ws", s)), [Some("juniper".to_string()), Some("juniper".into()), None, Some("cove".into())]);
        assert_eq!(voice_for(&app, "other", "b1"), Some("cove".into()), "the same id in another workspace is another chat");
        let mut p = page(&addr, "b1", "phone").await;
        say(&mut p, json!({ "do": "try", "id": 1, "voice": "sol", "say": "Hello", "sdp": "v=0" })).await;
        core.until(|c| c.told("ws/b1/phone") == ["try"]).await;
        assert!(app.talk.now().is_none(), "it is no conversation");
        core.from_adapter("ws/b1/phone", json!({ "ev": "try", "id": 1, "op": "answer", "sdp": "v=1" }));
        assert_eq!(next(&mut p).await["sdp"], "v=1");
        say(&mut p, json!({ "do": "start" })).await;
        core.until(|c| c.told("ws/b1/phone") == ["try", "start"]).await;
        assert_eq!(core.told.lock().unwrap()[1].1["voice"], "juniper");
        let mut q = page(&addr, "b3", "laptop").await;
        say(&mut q, json!({ "do": "try", "id": 2, "sdp": "v=0" })).await;
        let v = next(&mut q).await;
        assert_eq!((v["op"].as_str(), v["cause"].as_str(), v["id"].as_u64()), (Some("over"), Some("elsewhere"), Some(2)));
        assert!(core.told("ws/b3/laptop").is_empty());
        // … nor past the limit of the workspace, nor the day's time; and one a bot has not chosen is the model's own, whatever the page names
        say(&mut q, json!({ "do": "start", "take": true, "voice": "ember" })).await;
        core.until(|c| c.told("ws/b3/laptop") == ["start"]).await;
        assert_eq!(core.told.lock().unwrap().iter().rev().find(|(n, _)| n == "ws/b3/laptop").unwrap().1, json!({ "do": "start", "take": true, "live": true }));
        say(&mut q, json!({ "do": "hang_up" })).await;
        core.until(|_| app.talk.now().is_none()).await;
        assert_eq!(next(&mut q).await["phase"], "idle");
        let mut tries = Vec::new();
        for (spent, secs) in [(true, 0.0), (false, 99_999.0)] {
            *core.spent.lock().unwrap() = spent;
            app.store.put_kv("talk.day", &json!({ "day": today(&app), "secs": secs })).unwrap();
            say(&mut q, json!({ "do": "try", "id": 3, "sdp": "v=0" })).await;
            let v = next(&mut q).await;
            tries.push((v["op"].as_str().unwrap().to_string(), v["cause"].as_str().unwrap().to_string(), v["message"].as_str().unwrap().contains("$5.50")));
        }
        assert_eq!(tries, [("over".into(), "budget".into(), true), ("over".into(), "day_limit".into(), false)]);
        // … nor before the owner has agreed that anything goes there
        app.store.put_kv("talk", &json!({ "live": false })).unwrap();
        app.store.put_kv("talk.day", &json!({ "day": today(&app), "secs": 0.0 })).unwrap();
        say(&mut q, json!({ "do": "try", "id": 4, "sdp": "v=0" })).await;
        assert_eq!(next(&mut q).await["cause"], "consent");
        assert_eq!(core.told("ws/b3/laptop"), ["start", "hang_up"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the page says of its sound is for the journal here, and goes no further; of its words only the known ones are written.
    #[tokio::test]
    async fn the_word_about_the_sound_stays_here() {
        let (_app, core, addr, dir) = bench(true).await;
        let mut p = page(&addr, "s1", "phone").await;
        say(&mut p, json!({ "do": "start" })).await;
        say(&mut p, json!({ "do": "sound", "spoke": 12.4, "came": 0, "out": "comms", "browser": "Chrome", "system": "Windows" })).await;
        say(&mut p, json!({ "do": "mute", "muted": true })).await;
        core.until(|c| c.told("ws/s1/phone") == ["start", "mute"]).await;
        assert_eq!(sounded(&json!({ "spoke": 12.4, "came": 0, "out": "comms", "browser": "Chrome", "system": "Windows" })), "the voice spoke for 12 s, 0 s of it reached the page; sound output — communications device; Chrome on Windows");
        assert_eq!(sounded(&json!({ "spoke": "x\ny", "came": -1, "out": "Ivan's headphones", "browser": "me@example", "system": 5, "anew": 2, "blocked": true })), "the voice spoke for ?, ? of it reached the page; sound output — unknown; other on other; connections made anew because of silence: 2; the browser waited for a touch to turn the sound on");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Limits outside what makes sense, and addresses that are no chat's, are refused.
    #[tokio::test]
    async fn what_is_refused() {
        let (_app, _core, addr, dir) = bench(true).await;
        let c = reqwest::Client::new();
        for b in [json!({ "minutes": 1 }), json!({ "minutes": 9999 }), json!({ "silence": 5 }), json!({ "on": "yes" }), json!([1])] {
            assert_eq!(c.put(format!("http://{addr}/agents/api/talk")).json(&b).send().await.unwrap().status(), 400, "{b}");
        }
        for u in ["ws/s1", "ws/s1?device=", "ws/s1?device=a%2Fb", "ws/..?device=p", "ws/a%3Fb?device=p"] {
            assert!(connect_async(format!("ws://{addr}/agents/api/talk/{u}")).await.is_err(), "{u}");
        }
        assert_eq!(why(&anyhow::anyhow!("the core does not answer")), ("the core does not answer".to_string(), false), "it may be starting: the page asks again");
        let _ = std::fs::remove_dir_all(dir);
    }
}
