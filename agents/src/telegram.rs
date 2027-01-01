//! Telegram: how the service hears a bot of Telegram and speaks through it. What it hears becomes rows (msgrows.rs), and what is to be said comes from them: who
//! the owner's bots are, what they answer and when is not known here. Everything goes out from this server; nothing is opened to the world.
//!
//! **One listener of a token** (`listen`): the buttons under the notices (channels.rs `press`), the code of a handshake, and — where the dialogue is on — the owner's words, his edits, the stop of a draft. Telegram gives an update
//! again until a request comes with a higher `offset`: that one goes only once what the update asks for is written down, in one change of the store with the number of the update itself (`first_time`). It goes once a page, and the
//! requests behind it name none: after a week without a word Telegram takes the next number at random, and one lower than the last we knew would be passed by unread.
//!
//! **Whose word it is.** The chat the channel is bound to, a private one, and the person who bound it: both, or it is somebody else's — counted, answered by nobody, written nowhere (`Heard::ours`).
//!
//! **A message of ours nobody has answered for** — the connection broke, the service went in that moment — may have landed. Telegram has no number of ours to ask by, but it numbers the messages of a chat in order, and lets a bot
//! change its own alone: `landed` asks for a change that changes nothing.
//!
//! **Files.** What came with a message is written down by what Telegram gives it by (`sent`), and fetched when its word goes to a bot (msgfiles.rs): `fetch`. The parts of an album are messages of their own, and one word (`ALBUM_WAIT`). What a bot gives goes as Telegram shows it best (`shows`).
use crate::channels::{self, Channel};
use crate::msghear::{self, sum, Falls, Hand};
use crate::msgpost::No;
use crate::msgrows::{self as rows, Job, Piece, Sent, Word};
use crate::msgrun;
use crate::msgtext::{self as text, Part};
use crate::App;
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

// ---------- what a real bot has shown (a live probe, before the documentation) ----------

/// (the tests live fifty times as fast)
const fn ms(n: i64) -> i64 { if cfg!(test) { n / 50 } else { n } }
/// An answer as it is typed — a draft — is written again so often while nothing changes: it was seen for a minute so, on a phone and on a computer. When it changes, no oftener than that. Any message of ours in the chat, in whatever topic, takes it away: it is written again at once.
pub const DRAFT_RENEW: i64 = ms(20_000);
pub const DRAFT_EVERY: i64 = ms(2_000);
/// Left alone, it is gone after so long.
pub const DRAFT_LIVES: i64 = ms(30_000);
/// No client shows the stop a draft may have (`can_stop`), and a button within a draft cannot be pressed: once an answer has taken so long a line of its own stands over the draft, without a sound, with a button that stops it. A short answer needs none.
pub const LINE_AFTER: i64 = if cfg!(test) { 500 } else { 4_000 };
/// Refused so many times in a row, whatever was in it: this bot has no drafts, or this chat. The line of state says then what the bot does (msglive.rs), written anew so often; after an hour drafts are tried again.
pub const DRAFTS_REFUSED: u32 = 3;
pub const NOTE_EVERY: i64 = ms(5_000);
pub const DRAFTS_AGAIN: i64 = 3_600_000;
/// "typing…" is gone after five seconds.
pub const TYPING: i64 = ms(5_000);
/// The line to Telegram drops now and then for a second or two: what was not asked for goes again after so long. (Three requests of two hundred, and none of forty a moment later.)
const BLINK: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1_000 });
/// Where the stop of a draft says which one it was, in which topic, whose chat it is: no client of today sends one, one of tomorrow may. One that says none of it means the word that is at work there, when it is one alone.
const STOP_DRAFT: &str = "/draft_id";
const STOP_PLACE: &str = "/message_thread_id";
const STOP_CHAT: &str = "/chat/id";
const STOP_BY: [&str; 2] = ["/from/id", "/user/id"];
/// How Telegram says that a topic is there no more.
const NO_PLACE: [&str; 4] = ["thread not found", "TOPIC_DELETED", "TOPIC_CLOSED", "TOPIC_ID_INVALID"];
pub fn no_place(said: &str) -> bool { NO_PLACE.iter().any(|x| said.contains(x)) }
/// How it says that there is no such message; that there is one, and it is somebody else's.
const NONE_THERE: [&str; 2] = ["not found", "MESSAGE_ID_INVALID"];
const NOT_OURS: &str = "can't be edited";
/// The messages behind the last one we know that are asked for when one of ours may have landed; and no more of them in all: it has come right behind the last one of then, unless many others have written to this bot in that moment. (What he has written himself and nobody has heard of yet moves that on: `landed`.)
const AHEAD: i64 = 5;
const REACH: usize = 40;

/// What the owner's chat is laid out with: topics, made by the service alone, and the commands. Raised when that changes: the chats are laid out anew.
pub const LAID: i64 = 1;
const COMMANDS: [(&str, crate::i18n::Text); 4] = [("status", text!("what the bot is doing and what waits for you")), ("stop", text!("stop the turn and the workers")), ("new", text!("start the chat anew")), ("help", text!("help"))];
/// A name of a topic, and the colours it may have.
const NAME_MAX: usize = 128;
const BLUE: i64 = 7_322_096;
const YELLOW: i64 = 16_766_590;
const VIOLET: i64 = 13_338_331;
const GREEN: i64 = 9_367_192;
const PINK: i64 = 16_749_490;
const RED: i64 = 16_478_047;
/// The nearest of the six to the colour of a face (agents/ui bots.ts `PALETTE`, by its tone; a grey one is blue, a picture of the owner's own too).
pub fn colour(avatar: &str) -> i64 {
    match avatar.strip_prefix("face:").and_then(|a| a.split(':').nth(1)).unwrap_or("") {
        "green" | "mint" | "lime" | "pine" => GREEN,
        "amber" | "peach" | "lemon" | "ochre" | "olive" | "stone" => YELLOW,
        "pink" | "rose" | "fuchsia" | "plum" => PINK,
        "violet" | "lilac" | "ultra" => VIOLET,
        "orange" | "clay" => RED,
        _ => BLUE,
    }
}

/// A piece of a long message: Telegram's app cuts it at 4096. One of so many characters may have more to come, for so long. Any other word is held for a moment as well: what he forwards with a word of his own comes right behind that word, as messages of their own,
/// and the bot is to have both at once. (What stands so far apart by the messenger's clock was not said in one breath, whenever it comes to us.)
const PIECE_FROM: usize = 4_000;
const PIECE_WAIT: i64 = 1_500;
const BREATH: i64 = 400;
const APART: i64 = 10_000;
/// The parts of an album come one after another, and so do several files sent at once: the next one has so long to come.
const ALBUM_WAIT: i64 = 2_000;
fn piece(t: &str) -> bool { t.encode_utf16().count() >= PIECE_FROM }
/// The clock of the messenger and ours may differ by so much more than its answers say.
const SKEW_MS: i64 = 10_000;

/// A bot is given no file larger than that; a picture is shown up to so many bytes, and made smaller when a side of it is larger than that.
pub const FETCH_MAX: i64 = 20 * 1024 * 1024;
const PHOTO_MAX: i64 = 10 * 1024 * 1024;
const PHOTO_SIDE: u32 = 2_560;
pub const TOO_BIG: crate::i18n::Text = text!("over 20 MB, Telegram does not give bots that much; send it in the app");
/// … and may be on its way so long, there or back; when nothing of it has moved for so long it does not go (uploads.rs `STALLED` — on its way here): a chat takes one message at a time, and an answer may be waiting behind it.
pub const FILE_WAIT: Duration = Duration::from_secs(1_800);
pub const STANDS: Duration = Duration::from_millis(if cfg!(test) { 700 } else { 60_000 });

// ---------- a request ----------

/// (an address holds the token: no word of an error may have it)
fn lost(e: reqwest::Error) -> No { let sure = e.is_connect() || e.is_builder(); let w = channels::net(e); if sure { No::Later(None, w) } else { No::Unheard(w) } }
async fn answer(r: reqwest::Response) -> Result<Value, No> {
    let code = r.status().as_u16();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if v["ok"] == true { return Ok(v["result"].clone()) }
    let said = v["description"].as_str().unwrap_or(t!("no answer")).to_string();
    match code { 429 => Err(No::Later(Some(v.pointer("/parameters/retry_after").and_then(Value::as_u64).unwrap_or(1)), said)), 400..=499 => Err(No::Never(code, said)), _ => Err(No::Unheard(format!("{code} {said}"))) }
}
fn at(app: &App, token: &str, method: &str) -> String { format!("{}/bot{token}/{method}", app.channels.bases.lock().unwrap().telegram) }
async fn call(app: &App, token: &str, method: &str, body: &Value, wait: u64) -> Result<Value, No> {
    let go = || async { let r = app.channels.http.post(at(app, token, method)).timeout(Duration::from_secs(wait)).json(body).send().await.map_err(lost)?; if let Some(t) = date_of(&r) { app.channels.msgr.theirs(t); } gone(answer(r).await) };
    // (no connection: nothing was asked for)
    match go().await { Err(No::Later(None, _)) => { tokio::time::sleep(BLINK).await; go().await } r => r }
}
/// What time it is there, by the answer that has just come (ms): his messages have that time, and the clock of this server may be an hour off.
pub(crate) fn date_of(r: &reqwest::Response) -> Option<i64> { r.headers().get("date").and_then(|d| d.to_str().ok()).and_then(|d| chrono::DateTime::parse_from_rfc2822(d).ok()).map(|d| d.timestamp_millis()) }
fn gone(r: Result<Value, No>) -> Result<Value, No> { match r { Err(No::Never(400, w)) if no_place(&w) => Err(No::Place(w)), r => r } }
async fn token(app: &App, ch: &Channel) -> Result<String, No> { channels::secret(app, &ch.id, "token").await.map_err(|f| match f { channels::Fail::Retry(_, w) => No::Later(None, w), channels::Fail::Fatal(w) => No::Never(401, w) }) }
/// … through the bot of `ch`, in its chat, in topic `place`.
async fn there(app: &App, ch: &Channel, method: &str, place: Option<&str>, more: Value, wait: u64) -> Result<Value, No> {
    let t = token(app, ch).await?;
    let mut b = json!({ "chat_id": ch.chat_id });
    if let Some(n) = place.and_then(|p| p.parse::<i64>().ok()) { b["message_thread_id"] = json!(n); }
    if let (Some(o), Value::Object(m)) = (b.as_object_mut(), more) { o.extend(m); }
    call(app, &t, method, &b, wait).await
}

/// File `id` as it comes. Telegram says where it lies, for an hour at least: an address that is good no more is asked for once again. (The token stands in it: it is in the request, and nowhere else.)
pub async fn fetch(app: &App, ch: &Channel, id: &str) -> Result<reqwest::Response, No> {
    let t = token(app, ch).await?;
    let base = app.channels.bases.lock().unwrap().telegram.clone();
    for anew in [true, false] {
        let v = match call(app, &t, "getFile", &json!({ "file_id": id }), 30).await {
            Err(No::Never(400, w)) if w.contains("too big") => return Err(No::Never(413, TOO_BIG.into())),
            Err(No::Never(400, w)) if w.contains("temporarily") => return Err(No::Later(None, w)),
            r => r?,
        };
        if v["file_size"].as_i64().unwrap_or(0) > FETCH_MAX { return Err(No::Never(413, TOO_BIG.into())) }
        let path = v["file_path"].as_str().filter(|p| !p.is_empty() && !p.starts_with('/') && !p.contains(['?', '#', '\\']) && !p.split('/').any(|s| s == "..")).ok_or_else(|| No::Unheard(said!("Telegram did not say where the file is").into()))?;
        // (one who takes the request and says nothing is waited for as one who stops in the middle: everything he says to that bot behind it waits meanwhile)
        let r = tokio::time::timeout(STANDS, app.channels.http.get(format!("{base}/file/bot{t}/{path}")).timeout(FILE_WAIT).send()).await.map_err(|_| No::Unheard(said!("Telegram does not give the file").into()))?.map_err(lost)?;
        match r.status().as_u16() { 200 => return Ok(r), 404 | 410 if anew => {} 429 => return Err(No::Later(Some(r.headers().get("retry-after").and_then(|h| h.to_str().ok()?.parse().ok()).unwrap_or(1)), said!("Telegram asks to wait").into())), c => return Err(No::Unheard(said!("{c}, the file was not given").into())) }
    }
    Err(No::Unheard(said!("the file was not given").into()))
}
/// How a file of this kind and size, a picture with that larger side (0 — it does not say), is shown best: a picture as a photograph, and as the file it is behind that when Telegram makes it smaller; one that is too large for a photograph, and anything else, as a document.
pub fn shows(mime: &str, size: i64, side: u32) -> &'static [&'static str] { if !matches!(mime, "image/png" | "image/jpeg" | "image/webp") || size > PHOTO_MAX || side == 0 { &["document"] } else if side > PHOTO_SIDE { &["photo", "document"] } else { &["photo"] } }
/// Nothing of a file has moved for `STANDS`.
pub async fn stands(moved: &std::sync::Mutex<std::time::Instant>) { loop { let since = moved.lock().unwrap().elapsed(); if since >= STANDS { return } tokio::time::sleep(STANDS - since).await; } }
pub const BROKE: crate::i18n::Text = text!("the connection broke off while the file was being sent");
/// The file `path` in pieces, none of it whole in memory; when the last of them was taken.
pub async fn in_pieces(path: &std::path::Path) -> std::io::Result<(reqwest::Body, u64, Arc<std::sync::Mutex<std::time::Instant>>)> {
    use tokio::io::AsyncReadExt;
    let f = tokio::fs::File::open(path).await?;
    let (n, moved) = (f.metadata().await?.len(), Arc::new(std::sync::Mutex::new(std::time::Instant::now())));
    let s = futures_util::stream::unfold(Some((f, moved.clone())), |f| async move { let (mut f, moved) = f?; *moved.lock().unwrap() = std::time::Instant::now(); let mut b = vec![0u8; 64 * 1024]; match f.read(&mut b).await { Ok(0) => None, Ok(n) => { b.truncate(n); Some((Ok::<Vec<u8>, std::io::Error>(b), Some((f, moved)))) } Err(e) => Some((Err(e), None)) } });
    Ok((reqwest::Body::wrap_stream(s), n, moved))
}

// ---------- speaking ----------

fn number(v: &Value) -> Result<i64, No> { v["message_id"].as_i64().ok_or_else(|| No::Unheard(said!("Telegram did not give the number of the message").into())) }
fn keyboard(buttons: &Value) -> Option<Value> { let rows = buttons.as_array().filter(|b| !b.is_empty())?; Some(json!({ "inline_keyboard": rows.iter().map(|r| r.as_array().into_iter().flatten().map(|b| json!({ "text": b[0], "callback_data": b[1] })).collect::<Vec<_>>()).collect::<Vec<_>>() })) }
/// One message, or one file, into topic `place`; its number. `reply` — the message it is an answer to; `quiet` — his phone makes no sound for it.
pub async fn send(app: &App, ch: &Channel, place: Option<&str>, reply: Option<&str>, p: &Part, buttons: &Value, quiet: bool) -> Result<i64, No> {
    let mut b = json!({});
    if quiet { b["disable_notification"] = json!(true); }
    if let Some(n) = reply.and_then(|r| r.parse::<i64>().ok()) { b["reply_parameters"] = json!({ "message_id": n, "allow_sending_without_reply": true }); }
    if let Some(k) = keyboard(buttons) { b["reply_markup"] = k; }
    match p {
        Part::Rich(md) => { b["rich_message"] = json!({ "markdown": md }); number(&there(app, ch, "sendRichMessage", place, b, 60).await?) }
        Part::Set { html, plain } => {
            b["link_preview_options"] = json!({ "is_disabled": true });
            let (mut one, mut two) = (b.clone(), b);
            one["text"] = json!(html); one["parse_mode"] = json!("HTML"); two["text"] = json!(plain);
            match there(app, ch, "sendMessage", place, one, 60).await { Err(No::Never(400, w)) if w.contains("parse") || w.contains("too long") => number(&there(app, ch, "sendMessage", place, two, 60).await?), r => number(&r?) }
        }
        Part::File { name, text } => {
            let t = token(app, ch).await?;
            let mut f = reqwest::multipart::Form::new().text("chat_id", ch.chat_id.unwrap_or(0).to_string()).part("document", reqwest::multipart::Part::bytes(text.clone().into_bytes()).file_name(name.clone()));
            if let Some(p) = place { f = f.text("message_thread_id", p.to_string()); }
            number(&gone(answer(app.channels.http.post(at(app, &t, "sendDocument")).multipart(f).send().await.map_err(lost)?).await)?)
        }
        Part::Kept { file, name, photo, .. } => {
            let t = token(app, ch).await?;
            let (method, field) = if *photo { ("sendPhoto", "photo") } else { ("sendDocument", "document") };
            let (body, n, moved) = in_pieces(&crate::uploads::path(app, file)).await.map_err(|_| No::Never(0, said!("it is no longer on the server").into()))?;
            let mut f = reqwest::multipart::Form::new().text("chat_id", ch.chat_id.unwrap_or(0).to_string());
            if let Some(p) = place { f = f.text("message_thread_id", p.to_string()); }
            if quiet { f = f.text("disable_notification", "true"); }
            if !b["reply_parameters"].is_null() { f = f.text("reply_parameters", b["reply_parameters"].to_string()); }
            // (the file last: what it is for is read before it)
            let f = f.part(field, reqwest::multipart::Part::stream_with_length(body, n).file_name(name.clone()));
            let send = async { answer(app.channels.http.post(at(app, &t, method)).timeout(FILE_WAIT).multipart(f).send().await.map_err(lost)?).await };
            number(&gone(tokio::select! { r = send => r, _ = stands(&moved) => Err(No::Unheard(BROKE.into())) })?)
        }
    }
}
/// Message `n` is written anew, with these buttons or none. Whether it says so now: one that is gone is no matter.
pub async fn edit(app: &App, ch: &Channel, n: &str, p: &Part, buttons: &Value) -> Result<bool, No> {
    let Part::Set { html, .. } = p else { return Ok(false) };
    let mut b = json!({ "message_id": n.parse::<i64>().unwrap_or(0), "text": html, "parse_mode": "HTML", "link_preview_options": { "is_disabled": true } });
    if let Some(k) = keyboard(buttons) { b["reply_markup"] = k; }
    match there(app, ch, "editMessageText", None, b, 30).await { Ok(_) => Ok(true), Err(No::Never(400, w)) => Ok(w.contains("not modified")), Err(e) => Err(e) }
}
/// A line to whoever has just sent the code of a handshake, in the chat it came from: no channel leads there yet.
pub async fn greet(app: &App, token: &str, chat: i64, words: &str) -> Result<i64, No> { number(&call(app, token, "sendMessage", &json!({ "chat_id": chat, "text": words }), 30).await?) }
/// Message `n` is taken away. Whether it is there no more: one that is too old Telegram does not take.
pub async fn remove(app: &App, ch: &Channel, n: &str) -> Result<bool, No> { match there(app, ch, "deleteMessage", None, json!({ "message_id": n.parse::<i64>().unwrap_or(0) }), 30).await { Ok(_) => Ok(true), Err(No::Never(400, w)) => Ok(w.contains("not found")), Err(e) => Err(e) } }
/// The messages behind `floor` nobody has told us of. (Of a chat where none is known — 0 — nothing can be said: its numbers may go into the millions.)
fn behind(app: &App, ch: &Channel, floor: i64) -> Result<Vec<i64>, No> {
    if floor <= 0 { return Ok(vec![]) }
    app.store.read(|c| { let at = ch.at(); let top = rows::top(c, &at)?.top.max(floor); let mut l = Vec::new(); for n in (floor + 1..=top + AHEAD).take(4 * REACH) { if l.len() < REACH && !rows::is_known(c, &at, n)? { l.push(n); } } Ok(l) }).map_err(|e| No::Later(None, format!("{e:#}")))
}
/// The message of ours that has landed behind `floor` and that nobody has told us of; None — there is none. `buttons` — those it was to have.
pub async fn landed(app: &App, ch: &Channel, floor: i64, buttons: &Value) -> Result<Option<i64>, No> {
    let mut all = behind(app, ch, floor)?;
    let mut k = 0;
    while let Some(n) = all.get(k).copied().filter(|_| k < REACH) {
        k += 1;
        let mut b = json!({ "message_id": n });
        if let Some(k) = keyboard(buttons) { b["reply_markup"] = k; }
        match there(app, ch, "editMessageReplyMarkup", None, b, 20).await {
            Ok(_) => return Ok(Some(n)),
            Err(No::Never(400, w)) if w.contains("not modified") => return Ok(Some(n)),
            // (one of his that nobody has heard of yet — an album is ten at once, and the line had dropped —: ours may stand behind all of those)
            Err(No::Never(400, w)) if w.contains(NOT_OURS) => { let last = all.last().copied().unwrap_or(n); all.extend(last + 1..=n + AHEAD); }
            Err(No::Never(400, w)) if NONE_THERE.iter().any(|x| w.contains(x)) => {}
            // (in words nobody here knows: a message that stands there twice is better than one that is taken for another, or a chat where nothing goes any more)
            Err(No::Never(400, w)) => tracing::warn!("channel “{}”: Telegram did not say whose message {n} is: {w}", ch.name),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}
/// The topic that was made behind message `floor` and that nobody has told us of: it has the number of the message that says so, and takes the name it has.
pub async fn placed(app: &App, ch: &Channel, floor: i64, name: &str) -> Result<Option<String>, No> {
    for n in behind(app, ch, floor)? {
        let p = n.to_string();
        if app.store.read(|c| rows::places(c, "place = ?1", &[&p])).map_err(|e| No::Later(None, format!("{e:#}")))?.is_empty() { match rename_place(app, ch, &p, name).await { Ok(()) => return Ok(Some(p)), Err(No::Never(400, _) | No::Place(_)) => {} Err(e) => return Err(e) } }
    }
    Ok(None)
}
pub async fn typing(app: &App, ch: &Channel, place: Option<&str>) { let _ = there(app, ch, "sendChatAction", place, json!({ "action": "typing" }), 8).await; }
/// The draft of record `n` as it is now. Its number is to be the same all along, and no other one's that stands there.
pub async fn draft(app: &App, ch: &Channel, place: Option<&str>, n: i64, md: &str) -> Result<(), No> { there(app, ch, "sendRichMessageDraft", place, json!({ "draft_id": draft_of(n), "can_stop": true, "rich_message": { "markdown": md } }), 8).await.map(drop) }
/// (the numbers of the records are milliseconds: too long for some of Telegram's)
pub fn draft_of(n: i64) -> i64 { n.rem_euclid(2_000_000_000) + 1 }

/// The chat of `ch` is made ready for the dialogue: topics, which the service alone makes, and the commands, in this chat alone.
pub async fn lay_out(app: &App, ch: &Channel) -> Result<(), No> {
    let t = token(app, ch).await?;
    call(app, &t, "setMySettings", &json!({ "has_topics_enabled": true, "has_topic_sidebar": true, "allows_users_to_create_topics": false }), 20).await?;
    call(app, &t, "setMyCommands", &json!({ "commands": COMMANDS.map(|(c, d)| json!({ "command": c, "description": d.now() })), "scope": { "type": "chat", "chat_id": ch.chat_id } }), 20).await.map(drop)
}
pub fn topic_name(name: &str) -> String { let n: String = name.trim().chars().take(NAME_MAX).collect(); if n.is_empty() { t!("Bot").into() } else { n } }
/// A topic of this name is made: its number.
pub async fn make_place(app: &App, ch: &Channel, name: &str, colour: i64) -> Result<String, No> {
    let v = there(app, ch, "createForumTopic", None, json!({ "name": name, "icon_color": colour }), 30).await?;
    v["message_thread_id"].as_i64().map(|n| n.to_string()).ok_or_else(|| No::Unheard(said!("Telegram did not give the number of the topic").into()))
}
pub async fn rename_place(app: &App, ch: &Channel, place: &str, name: &str) -> Result<(), No> { match there(app, ch, "editForumTopic", Some(place), json!({ "name": name }), 30).await { Ok(_) => Ok(()), Err(No::Never(400, w)) if w.contains("NOT_MODIFIED") || w.contains("not modified") => Ok(()), Err(e) => Err(e) } }

// ---------- hearing ----------

/// Whether a channel is to be listened to: its buttons are accepted, or the owner talks there.
fn hears(c: &Channel) -> bool { c.kind == "telegram" && c.enabled && (c.buttons || c.talk) && c.chat_id.is_some() && !c.bot.is_empty() }
fn heard(app: &App, ear: &str) -> Vec<Channel> { channels::channels(app).into_iter().filter(|c| hears(c) && c.bot == ear).collect() }
/// The listeners are what the channels want them to be: one for each bot — two of one token throw each other out.
pub fn sync(app: &Arc<App>) {
    #[cfg(test)]
    if app.channels.msgr.by_hand.load(std::sync::atomic::Ordering::SeqCst) { return }
    let want: HashSet<String> = channels::channels(app).into_iter().filter(hears).map(|c| c.bot).collect();
    let mut g = app.channels.pollers.lock().unwrap();
    g.retain(|bot, h| { let keep = want.contains(bot) && !h.is_finished(); if !keep { h.abort(); } keep });
    for bot in want { if !g.contains_key(&bot) { let (a, b) = (app.clone(), bot.clone()); g.insert(bot, tokio::spawn(async move { listen(a, b).await })); } }
}

/// Between two requests: which page is to be confirmed by the next one; which of the bot's channels has a token that is good — an old one whose token was revoked must not silence a new one —; how often in a row we were not let hear.
#[derive(Default)]
pub struct Ear { confirm: Option<i64>, pick: usize, falls: Falls }
/// The listener of the bot `ear`, for as long as a channel wants it. It holds the bot's ear all that time, in its pauses too: nobody else asks Telegram for its updates meanwhile (channels.rs `read_backlog`).
async fn listen(app: Arc<App>, ear: String) {
    let _one = app.channels.msgr.ear(&ear).lock_owned().await;
    let mut e = Ear::default();
    while let Some(wait) = once(&app, &ear, &mut e, msgrun::now_ms(), if cfg!(test) { 0 } else { 25 }).await { tokio::time::sleep(if cfg!(test) { wait.min(Duration::from_millis(15)) } else { wait }).await; }
}
/// One request for what is new, `wait` seconds long at most, and everything it brings written down. How long the listener is to pause then; None — no channel wants it any more.
pub async fn once(app: &Arc<App>, ear: &str, e: &mut Ear, now: i64, wait: u64) -> Option<Duration> {
    let mine = heard(app, ear);
    if mine.is_empty() { return None }
    let (mut asked, from) = (0, std::time::Instant::now());
    let trouble: Option<(&str, String)> = match channels::secret(app, &mine[e.pick % mine.len()].id, "token").await {
        Err(_) => { e.pick += 1; Some(("core", String::new())) }
        Ok(token) => {
            let mut q = json!({ "timeout": wait, "allowed_updates": if mine.iter().any(|c| c.talk) { json!(["message", "edited_message", "callback_query", "stopped_message_generation"]) } else { json!(["callback_query", "message"]) } });
            if let Some(n) = e.confirm { q["offset"] = json!(n); }
            #[cfg(test)]
            let _asks = msgrun::Asks::new(&app.channels.msgr);
            match call(app, &token, "getUpdates", &q, wait + 15).await {
                Ok(v) => {
                    // (what it brings has come now, not when it was asked for: that may be half a minute ago)
                    let now = now + from.elapsed().as_millis() as i64;
                    // (the page before this one is confirmed by now)
                    e.confirm = None;
                    let mut full = None;
                    for u in v.as_array().into_iter().flatten() {
                        match hear(app, ear, &token, u, now) { Ok(()) => e.confirm = Some(u["update_id"].as_i64().unwrap_or(0) + 1), Err(why) => { tracing::warn!("{ear}: not recorded: {why:#}"); full = Some(("store", String::new())); break } }
                    }
                    full
                }
                Err(No::Never(401 | 404, _)) => { e.pick += 1; Some(("revoked", String::new())) }
                Err(No::Never(409, w)) => Some((if w.contains("webhook") { "webhook" } else { "taken" }, String::new())),
                Err(No::Never(code, w)) => Some(("telegram", format!("{code} {w}"))),
                Err(No::Later(Some(s), w)) => { asked = s; Some(("telegram", w)) }
                Err(No::Place(w)) => Some(("telegram", w)),
                Err(No::Later(None, _) | No::Unheard(_)) => Some(("network", String::new())),
            }
        }
    };
    let now = now + from.elapsed().as_millis() as i64;
    Some(match trouble {
        None => { e.falls.heard(app, ear, now); if e.confirm.is_none() && wait == 0 { Duration::from_millis(15) } else { Duration::ZERO } }
        Some((code, words)) => e.falls.fell(app, ear, code, &words, asked, now),
    })
}

/// What is to be done at once, and is no loss when it is not: the press is answered, "typing…".
enum After { Say(String, &'static str), Type(Box<Channel>, Option<String>) }
/// Update `u` is written down — what it asks for, and that it was handled —, all of it or nothing.
fn hear(app: &Arc<App>, ear: &str, token: &str, u: &Value, now: i64) -> Result<()> {
    let Some(id) = u["update_id"].as_i64() else { return Ok(()) };
    if u.get("message").is_some_and(|m| channels::handshake_hit(app, token, m)) { app.hub.notify_changed(); return Ok(()) }
    let x = Heard { ear, mine: heard(app, ear), day: crate::routines::owner_date(app, now / 1000), now, ahead: app.channels.msgr.ahead(now) };
    let after = app.store.tx(|c| {
        if !rows::first_time(c, ear, id, now)? { return Ok(vec![]) }
        if let Some(m) = u.get("message") { x.message(c, m) } else if let Some(m) = u.get("edited_message") { x.edited(c, m) } else if let Some(q) = u.get("callback_query") { x.press(c, q) } else if let Some(s) = u.get("stopped_message_generation") { x.stopped(c, s) } else { Ok(vec![]) }
    })?;
    msgrun::wake(app);
    // (a stop shows at once)
    app.channels.msgr.live.moved();
    for a in after {
        let (app, token) = (app.clone(), token.to_string());
        tokio::spawn(async move { match a {
            After::Say(id, words) => { let _ = call(&app, &token, "answerCallbackQuery", &json!({ "callback_query_id": id, "text": words }), 20).await; }
            After::Type(ch, place) => typing(&app, &ch, place.as_deref()).await,
        } });
    }
    Ok(())
}

fn int(v: &Value, at: &str) -> Option<i64> { v.pointer(at).and_then(Value::as_i64) }
/// The topic a message stands in.
fn topic(m: &Value) -> Option<String> { m["message_thread_id"].as_i64().map(|n| n.to_string()) }
/// … of a message with a file: another file in its place is an edit as well.
fn sum_of(t: &str, m: &Value) -> String { match unique(m) { Some(u) => sum(&format!("{t}\n{u}")), None => sum(t) } }
fn unique(m: &Value) -> Option<&str> { m["photo"].as_array().and_then(|l| l.last()).or_else(|| ["animation", "video", "audio", "video_note", "voice", "document"].iter().map(|k| &m[*k]).find(|v| v.is_object()))?["file_unique_id"].as_str() }
/// A text with the addresses that stand under its words, each beside them: "Read more (https://…)". Telegram tells of them apart from the text (`entities`), counted in UTF-16, and without them the bot would know of no address at all.
fn addressed(t: &str, entities: &Value) -> String {
    let mut links: Vec<(usize, usize, &str)> = entities.as_array().into_iter().flatten().filter(|e| e["type"] == "text_link").filter_map(|e| { let from = e["offset"].as_u64()? as usize; Some((from, from.checked_add(e["length"].as_u64()? as usize)?, e["url"].as_str()?)) }).collect();
    if links.is_empty() { return t.to_string() }
    links.sort_by_key(|l| l.1);
    let u: Vec<u16> = t.encode_utf16().collect();
    let (mut out, mut at) = (String::with_capacity(t.len() + 64 * links.len()), 0);
    for (from, to, url) in links {
        if to > u.len() || to < at || from >= to { continue }
        out.push_str(&String::from_utf16_lossy(&u[at..to]));
        at = to;
        if String::from_utf16_lossy(&u[from..to]).trim() != url { out.push_str(&format!(" ({url})")); }
    }
    out.push_str(&String::from_utf16_lossy(&u[at..]));
    out
}
/// Who wrote a message the owner has forwarded; None — it is not forwarded, or it is his own.
fn forwarded(m: &Value, owner: i64) -> Option<String> { whose(m.get("forward_origin")?, owner) }
fn whose(o: &Value, owner: i64) -> Option<String> {
    let o = Some(o).filter(|o| o.is_object())?;
    if int(o, "/sender_user/id") == Some(owner) { return None }
    let s = |at: &str| o.pointer(at).and_then(Value::as_str).unwrap_or("");
    let person = format!("{} {}", s("/sender_user/first_name"), s("/sender_user/last_name"));
    let named = [person.trim(), s("/sender_user_name"), s("/sender_chat/title"), s("/chat/title")].into_iter().find(|n| !n.is_empty()).map(str::to_string);
    Some(named.unwrap_or_default())
}
/// The file that came with message `n`: a photograph in the largest of its sizes; a voice message is one that is to be heard. `from` — whose it is, when he has forwarded it. (An animation comes as a document too: it is one file.)
fn sent(m: &Value, n: i64, from: Option<&String>) -> Option<Piece> {
    let of = |v: &Value, name: String, mime: &str| Some(Sent { message: n.to_string(), id: v["file_id"].as_str()?.to_string(), name: v["file_name"].as_str().map(str::trim).filter(|x| !x.is_empty()).map_or(name, str::to_string), size: v["file_size"].as_i64().unwrap_or(0), mime: v["mime_type"].as_str().unwrap_or(mime).into(), from: from.cloned(), ..Default::default() });
    if m["voice"].is_object() { return of(&m["voice"], t!("voice-{n}.ogg"), "audio/ogg").map(Piece::Voice) }
    if let Some(p) = m["photo"].as_array().and_then(|l| l.iter().max_by_key(|p| (p["width"].as_i64().unwrap_or(0) * p["height"].as_i64().unwrap_or(0), p["file_size"].as_i64().unwrap_or(0)))) { return of(p, format!("photo-{n}.jpg"), "image/jpeg").map(|f| Piece::File(Sent { photo: true, ..f })) }
    [("animation", "animation", "mp4"), ("video", "video", "mp4"), ("audio", "audio", "mp3"), ("video_note", "video-note", "mp4"), ("document", "file", "bin")].into_iter().find(|k| m[k.0].is_object()).and_then(|(k, name, end)| of(&m[k], format!("{name}-{n}.{end}"), "")).map(Piece::File)
}
/// What a message is, when it is no text and no file: what the owner is told of it (msgtext.rs `cannot`). None — one Telegram has written itself: a topic was made, a message pinned.
fn kind(m: &Value) -> Option<&'static str> {
    let has = |k: &[&str]| k.iter().any(|k| m.get(*k).is_some_and(|v| !v.is_null()));
    if has(&["sticker", "dice"]) { Some("sticker") } else if has(&["location", "venue", "contact", "poll", "story", "game", "checklist", "paid_media", "photo", "document", "video", "animation", "audio", "voice", "video_note"]) { Some("other") } else { None }
}
/// `/status`, `/status@name`: the command. Not a path (`/etc/hosts`), nor a word of an engine's own (`/compact`): that goes to the bot as any.
fn command(t: &str) -> Option<&'static str> {
    let w = t.strip_prefix('/')?.split_whitespace().next()?;
    match w.split('@').next()? { "status" => Some("status"), "stop" => Some("stop"), "new" => Some("new"), "help" | "start" => Some("help"), _ => None }
}

fn files_in(l: &[Piece]) -> usize { l.iter().filter(|p| matches!(p, Piece::File(_) | Piece::Voice(_))).count() }

/// One update, seen by the channels of the bot it came to.
struct Heard<'a> { ear: &'a str, mine: Vec<Channel>, day: String, now: i64, /// our clock goes before Telegram's by so much, ms
    ahead: i64 }
impl Heard<'_> {
    /// The channel whose owner has written, or pressed, there; None — it is somebody else's, and is counted.
    fn ours(&self, message: &Value, from: &Value) -> Option<Channel> {
        let (chat, from) = (int(message, "/chat/id"), from["id"].as_i64()?);
        self.mine.iter().find(|ch| ch.talk && ch.chat_id == chat && ch.owner_id == Some(from) && message.pointer("/chat/type").is_some_and(|t| t == "private")).cloned()
    }
    /// … of a new message: somebody else's is counted. (The owner in another chat of his, and the group a channel only tells its notices to, are no strangers.)
    fn counted(&self, c: &Connection, m: &Value) -> Result<Option<Channel>> {
        let ch = self.ours(m, &m["from"]);
        let (chat, from) = (int(m, "/chat/id"), int(m, "/from/id"));
        // (all that is written to a bot has one row of numbers, whoever writes it — but for the great groups: each has its own)
        if let (Some(n), Some("private" | "group")) = (m["message_id"].as_i64(), m.pointer("/chat/type").and_then(Value::as_str)) { for ch in self.mine.iter().filter(|ch| ch.talk) { rows::known(c, &ch.at(), n)?; } }
        if ch.is_none() && self.mine.iter().any(|ch| ch.talk) && !self.mine.iter().any(|ch| ch.owner_id == from && from.is_some() || ch.chat_id == chat) { rows::stranger(c, self.ear, &self.day)?; }
        Ok(ch)
    }
    /// What is written down is the same whoever has heard it (msghear.rs).
    fn hand<'b>(&self, c: &'b Connection, ch: &'b Channel) -> Hand<'b> { Hand { c, ch, now: self.now } }

    fn message(&self, c: &Connection, m: &Value) -> Result<Vec<After>> {
        let Some(ch) = self.counted(c, m)? else { return Ok(vec![]) };
        let (Some(n), Some(owner)) = (m["message_id"].as_i64(), ch.owner_id) else { return Ok(vec![]) };
        let place = topic(m);
        let here = match &place { Some(p) => rows::places(c, "channel = ?1 AND place = ?2", &[&ch.id, p])?.pop(), None => None };
        let bot = here.as_ref().map(|p| p.bot.clone()).unwrap_or_default();
        let key = format!("tg:{}:{n}", ch.id);
        let at = m["date"].as_i64().map_or(self.now, |d| (d * 1000 + self.ahead).min(self.now));
        // (he said it while the bot answered nobody: it is for nobody. A switch that is still to come was made by a clock that has been put right since)
        if ch.talk_at <= self.now && at < ch.talk_at - SKEW_MS { return Ok(vec![]) }
        let theirs = forwarded(m, owner);
        let mut file = sent(m, n, theirs.as_ref());
        // (the words under a picture are said with it)
        let (raw, marks) = match (m["text"].as_str(), &file) {
            (Some(t), _) => (t, &m["entities"]),
            (None, Some(_)) => (m["caption"].as_str().unwrap_or(""), &m["caption_entities"]),
            (None, None) => { if let Some(what) = kind(m) { self.hand(c, &ch).line(format!("no:{key}"), &bot, place.into(), text::cannot(what), &[])?; } return Ok(vec![]) }
        };
        let t = &addressed(raw, marks);
        if let Some(cmd) = command(raw).filter(|_| theirs.is_none() && file.is_none()) { self.hand(c, &ch).command(cmd, here.as_ref(), here.as_ref().map_or("", |p| &p.name), place.into(), &key, at)?; return Ok(vec![]) }
        // (a topic answers by itself to the message that has made it: no reply of his)
        let re = m.get("reply_to_message").filter(|r| r["message_id"].is_i64() && r["message_id"] != m["message_thread_id"] && r.get("forum_topic_created").is_none());
        let quote = re.and_then(|r| self.start_of(c, &ch, m, r).transpose()).transpose()?;
        let mut said: Vec<Piece> = quote.into_iter().map(Piece::Quote).collect();
        // he replies to a message of another chat: what he has marked of it is somebody else's text; where he has marked nothing Telegram shows none
        if let Some(x) = m.get("external_reply").filter(|x| x.is_object()) {
            match m.pointer("/quote/text").and_then(Value::as_str) {
                Some(q) => { let q = addressed(q, &m["quote"]["entities"]); said.push(match whose(&x["origin"], owner) { Some(from) => Piece::Forwarded { from, text: q }, None => Piece::Quote(q) }); }
                None => self.hand(c, &ch).line(format!("no:{key}"), &bot, place.clone().into(), text::OTHER_CHAT.now(), &[])?,
            }
        }
        let worded = !t.trim().is_empty();
        if worded || file.is_none() { said.push(match &theirs { Some(from) => Piece::Forwarded { from: from.clone(), text: t.into() }, None => Piece::Own(t.into()) }); }
        // in his own words, to a question of the bot's that stands there. (With a file it is a word as any: an answer carries none)
        if let (Some(r), None) = (re.and_then(|r| r["message_id"].as_i64()), &theirs) {
            if let Some(q) = rows::asks(c, "channel = ?1 AND message = ?2 AND state = 'open'", &[&ch.id, &r.to_string()])?.pop() {
                if let Some(Piece::Voice(f)) = &mut file { f.ask = Some(q.key.clone()); }
                if file.is_none() { self.hand(c, &ch).job(&q.bot, "answer", json!({ "key": q.key, "text": t, "rid": key, "message": n.to_string(), "place": place, "said": said, "at": at }))?; return Ok(vec![]) }
            }
        }
        let album = m["media_group_id"].as_str().filter(|_| file.is_some()).map(|g| format!("tg:{}:g{}", ch.id, g.chars().take(40).collect::<String>()));
        let until = self.now + if album.is_some() { ALBUM_WAIT } else if piece(raw) { PIECE_WAIT } else { BREATH };
        let filed = matches!(file, Some(Piece::File(_)));
        said.extend(file);
        // the next part of an album, wherever the parts before it are by now — but with a bot: then it is a word of its own
        let first = match &album { Some(k) => rows::words(c, "key = ?1", &[k])?.pop(), None => None };
        if let Some(mut w) = first.clone().filter(|w| matches!(w.state.as_str(), "open" | "asked") && w.until != rows::GOES && files_in(&w.said) < crate::msgfiles::FILES) {
            w.said.append(&mut said);
            w.heard.insert(n.to_string(), sum_of(raw, m));
            c.execute("UPDATE msgr_words SET said = ?2, heard = ?3, until = CASE WHEN state = 'open' THEN ?4 ELSE until END WHERE id = ?1", rusqlite::params![w.id, serde_json::to_string(&w.said)?, serde_json::to_string(&w.heard)?, until])?;
            return Ok(vec![])
        }
        let types = || if here.as_ref().is_some_and(|p| p.answers && !p.bot.is_empty()) { vec![After::Type(Box::new(ch.clone()), place.clone())] } else { vec![] };
        let theirs_alone = said.iter().all(|p| match p { Piece::Forwarded { .. } => true, Piece::File(f) | Piece::Voice(f) => f.from.is_some(), _ => false });
        // the next piece of a long message, somebody else's text or files behind a word of his, the next of several files sent at once — or something else: then that one is whole
        if let Some(mut w) = rows::words(c, "channel = ?1 AND state = 'open' AND until > ?2 AND place IS ?3 ORDER BY id DESC LIMIT 1", &[&ch.id, &self.now, &place])?.pop() {
            let near = (at - w.at).abs() <= APART && files_in(&w.said) + files_in(&said) <= crate::msgfiles::FILES;
            let several = filed && !worded && said.len() == 1 && matches!(w.said.last(), Some(Piece::File(_)));
            let goes_on = near && match (w.said.last_mut(), &said[..]) {
                (Some(Piece::Own(last)), [Piece::Own(_)]) if piece(last) => { w.said.append(&mut said); true }
                (Some(Piece::Forwarded { from, text }), [Piece::Forwarded { from: f, text: t }]) if from == f && piece(text) => { if text.encode_utf16().count() < 4096 { text.push('\n'); } text.push_str(t); true }
                _ if theirs_alone || several => { w.said.append(&mut said); true }
                _ => false,
            };
            w.until = if goes_on { until } else { 0 };
            if goes_on { w.heard.insert(n.to_string(), sum_of(raw, m)); }
            rows::say_more(c, &w)?;
            if goes_on { return Ok(types()) }
        }
        // (of an album whose first part is a word already, and has gone, the rest is one under a number of its own)
        let key = album.filter(|_| first.is_none()).unwrap_or(key);
        rows::say(c, &Word { channel: ch.id.clone(), key, message: n.to_string(), heard: BTreeMap::from([(n.to_string(), sum_of(raw, m))]), place: place.clone(), bot: String::new(), state: "open".into(), said, at, until, ..Default::default() })?;
        Ok(types())
    }
    /// The start of the message he replies to: what he has marked of it, or its text — of one of ours by what we have sent.
    fn start_of(&self, c: &Connection, ch: &Channel, m: &Value, r: &Value) -> Result<Option<String>> {
        let start = |t: String| Some(t.trim()).filter(|t| !t.is_empty()).map(|t| t.chars().take(text::QUOTE_MAX + 1).collect::<String>());
        let t = |v: Option<&Value>| start(v.and_then(Value::as_str)?.to_string());
        let of = |v: &Value, text: &str, entities: &str| start(addressed(v[text].as_str()?, &v[entities]));
        if let Some(q) = of(&m["quote"], "text", "entities").or_else(|| of(r, "text", "entities")).or_else(|| of(r, "caption", "caption_entities")) { return Ok(Some(q)) }
        let n = r["message_id"].as_i64().unwrap_or(0);
        // (of one of ours by what we have sent; of a file by its name; of what he has spoken by what was heard)
        let ours = rows::outs(c, "channel = ?1 AND (taken LIKE ?2 OR key = ?3) ORDER BY id DESC LIMIT 1", &[&ch.id, &format!("%\"{n}\"%"), &format!("hv:{}:{n}", ch.id)])?.pop().and_then(|o| t(["md", "text", "name"].iter().find_map(|k| o.body.get(*k))));
        Ok(ours.or_else(|| match sent(r, n, None) { Some(Piece::File(f)) => start(f.name), _ => None }))
    }

    /// He has changed a message: one that waits still is said anew, of one that has gone he is told that the bot does not see it.
    fn edited(&self, c: &Connection, m: &Value) -> Result<Vec<After>> {
        let Some(ch) = self.ours(m, &m["from"]) else { return Ok(vec![]) };
        // (what stands under a picture is changed as any words, and the picture itself may be another one)
        let file = sent(m, m["message_id"].as_i64().unwrap_or(0), None);
        let filed = file.is_some();
        let (Some(n), Some(t)) = (m["message_id"].as_i64().map(|n| n.to_string()), m["text"].as_str().or(m["caption"].as_str()).or(filed.then_some(""))) else { return Ok(vec![]) };
        let own = addressed(t, &m[if m["text"].is_string() { "entities" } else { "caption_entities" }]);
        self.hand(c, &ch).edited(&n, sum_of(t, m), &own, file, format!("edit:tg:{}:{n}", ch.id))?;
        Ok(vec![])
    }

    fn press(&self, c: &Connection, q: &Value) -> Result<Vec<After>> {
        let (data, id) = (q["data"].as_str().unwrap_or(""), q["id"].as_str().unwrap_or("").to_string());
        // "Allow / Deny" under a request of an engine: judged where it always was (channels.rs `decided`), once this is written
        let Some(mark) = data.strip_prefix("m:") else {
            let (m, at) = (&q["message"], self.mine.first().map(|ch| ch.id.clone()).unwrap_or_default());
            rows::work(c, &Job { channel: at, kind: "decide".into(), data: json!({ "id": id, "data": data, "from": { "id": q["from"]["id"] }, "message": { "message_id": m["message_id"], "chat": { "id": m["chat"]["id"] }, "text": m["text"], "entities": m["entities"] } }), at: self.now, ..Default::default() })?;
            return Ok(vec![])
        };
        let Some(ch) = self.ours(&q["message"], &q["from"]) else { return Ok(vec![]) };
        let stands = q.pointer("/message/message_id").and_then(Value::as_i64);
        let says = self.hand(c, &ch).press(mark, &stands.map(|n| n.to_string()).unwrap_or_default(), topic(&q["message"]).into(), format!("tg:{}:{mark}", ch.id))?;
        // (a mark that is over does not say whose message that is: it may be the one that is looked for)
        if let Some(n) = stands.filter(|_| says != msghear::DEAD) { rows::known(c, &ch.at(), n)?; }
        Ok(vec![After::Say(id, says)])
    }
    /// "Stop" at the draft of an answer.
    fn stopped(&self, c: &Connection, s: &Value) -> Result<Vec<After>> {
        let by = STOP_BY.iter().find_map(|at| int(s, at));
        for ch in self.mine.iter().filter(|ch| ch.talk) {
            // (only the owner's own chat has drafts; what the update says of whose it is must not say otherwise)
            if int(s, STOP_CHAT).is_some_and(|x| Some(x) != ch.chat_id) || by.is_some_and(|x| Some(x) != ch.owner_id) { continue }
            let open = rows::words(c, "channel = ?1 AND state = 'given' ORDER BY id", &[&ch.id])?;
            let at = int(s, STOP_PLACE).map(|n| n.to_string());
            let places = rows::places(c, "channel = ?1", &[&ch.id])?;
            let there = |w: &&Word| at.as_ref().is_none_or(|p| places.iter().any(|x| x.bot == w.bot && x.place.as_ref() == Some(p)));
            let w = match int(s, STOP_DRAFT) { Some(d) => open.iter().find(|w| w.inbox.is_some_and(|n| draft_of(n) == d)), None => { let l: Vec<&Word> = open.iter().filter(there).collect(); if at.is_some() || l.len() == 1 { l.first().copied() } else { None } } };
            if let Some(w) = w { self.hand(c, ch).stop(w.id, &w.bot)?; return Ok(vec![]) }
        }
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_message_is() {
        assert_eq!([colour("face:pilot:blue"), colour("face:owl:violet:circle"), colour("face:fox:orange"), colour("face:cat:coal"), colour("image:abc"), colour("")], [BLUE, VIOLET, RED, BLUE, BLUE, BLUE]);
        for (color, _) in crate::bots::COLORS.iter().zip(0..) { assert!([BLUE, YELLOW, VIOLET, GREEN, PINK, RED].contains(&colour(&format!("face:pilot:{color}")))); }
        assert_eq!(["/status", "/status@stand_bot", "/stop now", "/start K7Q2", "/new\nx"].map(command), [Some("status"), Some("status"), Some("stop"), Some("help"), Some("new")]);
        assert_eq!(["/compact", "/etc/hosts what is it?", "status", "/", "/statuses"].map(command), [None; 5]);
        assert_eq!([json!({ "photo": [] }), json!({ "voice": {} }), json!({ "sticker": {} }), json!({ "location": {} }), json!({ "forum_topic_created": {} }), json!({ "pinned_message": {} })].map(|m| kind(&m)), [Some("other"), Some("other"), Some("sticker"), Some("other"), None, None]);
        let f = |o: Value| forwarded(&json!({ "forward_origin": o }), 42);
        assert_eq!((f(json!({ "type": "user", "sender_user": { "id": 9, "first_name": "Anna", "last_name": "Kim" } })), f(json!({ "type": "hidden_user", "sender_user_name": "Somebody" })), f(json!({ "type": "channel", "chat": { "title": "News" } })), f(json!({ "type": "user", "sender_user": { "id": 42, "first_name": "Me" } })), forwarded(&json!({}), 42)),
            (Some("Anna Kim".into()), Some("Somebody".into()), Some("News".into()), None, None));
        assert!(draft_of(1_790_000_000_123) > 0 && draft_of(1_790_000_000_123) < i32::MAX as i64 && draft_of(1) != draft_of(2));
    }

    /// The file of a message: the largest of the sizes of a photograph, whatever order they stand in; a name for one that has none; an animation is told of as a document too, and is taken once.
    #[test]
    fn what_a_file_is() {
        let file = |m: Value| match sent(&m, 7, None) { Some(Piece::File(f)) => (f.id, f.name, f.size, f.mime, f.photo), x => panic!("{x:?}") };
        let photo = |sizes: &[(i64, i64, i64)]| json!({ "photo": sizes.iter().map(|(w, h, n)| json!({ "file_id": format!("p{w}"), "file_unique_id": format!("u{w}"), "width": w, "height": h, "file_size": n })).collect::<Vec<_>>() });
        assert_eq!(file(photo(&[(90, 60, 1_000), (1_280, 853, 90_000), (320, 213, 9_000)])), ("p1280".into(), "photo-7.jpg".into(), 90_000, "image/jpeg".into(), true));
        assert_eq!(file(json!({ "document": { "file_id": "d", "file_name": " report.pdf ", "file_size": 5, "mime_type": "application/pdf" } })), ("d".into(), "report.pdf".into(), 5, "application/pdf".into(), false));
        assert_eq!(file(json!({ "document": { "file_id": "d", "file_name": " " } })), ("d".into(), "file-7.bin".into(), 0, String::new(), false));
        assert_eq!(file(json!({ "animation": { "file_id": "a", "file_name": "cat.mp4", "mime_type": "video/mp4" }, "document": { "file_id": "a", "file_name": "cat.mp4" } })), ("a".into(), "cat.mp4".into(), 0, "video/mp4".into(), false));
        assert_eq!([json!({ "video": { "file_id": "v" } }), json!({ "audio": { "file_id": "v" } }), json!({ "video_note": { "file_id": "v" } })].map(|m| file(m).1), ["video-7.mp4", "audio-7.mp3", "video-note-7.mp4"]);
        let Some(Piece::Voice(v)) = sent(&json!({ "voice": { "file_id": "v", "duration": 4, "mime_type": "audio/ogg", "file_size": 9 } }), 7, Some(&"Anna".to_string())) else { panic!("a voice message") };
        assert_eq!((v.id.as_str(), v.size, v.message.as_str(), v.from.as_deref()), ("v", 9, "7", Some("Anna")));
        assert!([json!({ "text": "x" }), json!({ "photo": [] }), json!({ "voice": {} }), json!({ "sticker": { "file_id": "s" } })].iter().all(|m| sent(m, 7, None).is_none()));
        // (what Telegram does not show whole: too many bytes, too long a side, or nobody knows how long)
        assert_eq!([shows("image/png", 9_000, 2_560), shows("image/png", 9_000, 2_561), shows("image/png", PHOTO_MAX + 1, 800), shows("image/png", 9_000, 0), shows("image/gif", 9_000, 100), shows("application/pdf", 9_000, 0)], [&["photo"][..], &["photo", "document"], &["document"], &["document"], &["document"], &["document"]]);
        // another file under the same caption is an edit; the same one, told of once more under another address, is none
        let doc = |id: &str, u: &str| json!({ "document": { "file_id": id, "file_unique_id": u } });
        assert!(sum_of("x", &doc("a", "1")) == sum_of("x", &doc("b", "1")) && sum_of("x", &doc("a", "1")) != sum_of("x", &doc("a", "2")) && sum_of("x", &json!({})) == sum("x"));
    }
}
