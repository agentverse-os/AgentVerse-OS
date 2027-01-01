//! Slack: how the service hears an app of Slack and speaks through it, the sister of telegram.rs. What it hears becomes rows (msgrows.rs, msghear.rs), and what is
//! to be said comes from them: who the owner's bots are, what they answer and when is not known here.
//!
//! **Nothing is opened to the world** (`once`). Socket Mode: `apps.connections.open` gives an address, the service opens a connection to it and holds it; when Slack asks for a new one it is there before the old one goes. An envelope is acknowledged once what it asks for is
//! written down, and one that comes twice does nothing twice: a message is known by its channel and its `ts`, a press and a command by their own numbers.
//!
//! **What was missed** (`missed`). Slack does not give again for certain what came while nobody listened: behind every connection, and once in ten minutes, the places where the bots answer and the private messages with him are read from where they were read
//! last, and what is new is handled as if it had come by the socket. An answer in a thread changes nothing in its channel but the message it hangs on, so some of what stands there already is looked at too (`Look`). What he says while that is being read is written
//! down at once and goes to its bot behind it, in the order it was said (`behind`).
//!
//! **Whose word it is.** His user of Slack, in his workspace, typed by himself: anybody else's is counted and written nowhere (`Heard::his`). The place of a bot is
//! a private channel the app has made; the rest — "Who is this for?", the notices — stands in the private messages with him.
//!
//! **A message of ours nobody has answered for** is looked for by the key each of ours carries (`metadata`), and where Slack does not give that back by its being one of ours that nobody knows (`landed`).
//!
//! **Files** come in his message, all of one message at once, and are fetched with the key of the bot (`fetch`) from Slack's own host for files and from no other; what he has recorded is a voice message (`files_in`). One of ours goes up by an address Slack gives (`upload`). What becomes of either is msgfiles.rs.
use crate::botitems::line as one_line;
use crate::bots::{self, Bot};
use crate::chanfmt::{self, Dialect};
use crate::channels::{self, Channel, Fail};
use crate::msghear::{note, sum, Falls, Hand, Spot, PAUSES};
use crate::msgpost::{Doubt, Made, No, Sent, To, KEY};
use crate::msgrows::{self as rows, Job, Out, Piece, Read, Word};
use crate::msgtext::{self as text, Part, Takes};
use crate::{msghear, msgpost, msgrun, telegram, App, ApiError};
use anyhow::Result;
use axum::extract::State as Of;
use axum::http::StatusCode;
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};

/// The kind of such a channel (channels.rs `KINDS`): next to `slack` and `slack_bot`, which only tell their notices.
pub const KIND: &str = "slack_app";

// ---------- what is known from the documentation alone: no workspace of Slack has shown it yet ----------
// (each with something that works behind it; a live probe is to go over this list)

/// (the tests live fifty times as fast)
const fn ms(n: i64) -> i64 { if cfg!(test) { n / 50 } else { n } }
/// The app he makes of the manifest: its name, the user it is there — in the letters Slack surely takes —, the one command.
pub const APP_NAME: crate::i18n::Text = text!("My agents");
const APP_USER: &str = "my-agents";
pub const COMMAND: &str = "/bot";
const EVENTS: [&str; 2] = ["message.im", "message.groups"];
pub const SCOPES: [&str; 9] = ["chat:write", "chat:write.customize", "groups:write", "groups:history", "im:write", "im:history", "files:write", "files:read", "commands"];
/// Where the app is made, where its rights and keys are, and what leads into the private messages with it (the form says in words where that is, too).
const APPS: &str = "https://api.slack.com/apps";
const REDIRECT: &str = "https://slack.com/app_redirect";
/// An answer in Slack's own Markdown (`markdown_text`): 12 000 characters, less what stands before it. Refused — the way of before, the whole of it in Slack's older marks. Its page on the markdown block says that it draws tables; should it not, they are set as a block of code, in columns, as the way of before has them.
pub const TAKES: Takes = Takes { chars: 11_600, blocks: usize::MAX, columns: usize::MAX, dialect: Dialect::Slack };
const DRAWS_TABLES: bool = true;
/// The text of a section, of a button, the buttons of one block, a name of a channel, the name over a message.
const SECTION: usize = 2_900;
const LABEL: usize = 75;
const BUTTONS: usize = 25;
const ROOM_NAME: usize = 80;
const USER_NAME: usize = 80;
/// The host that has his files: the key of the bot goes there with the request, and nowhere else. As much of one is taken as in the app.
const FILES_AT: &str = "files.slack.com";
const FETCH_MAX: i64 = 50 * 1024 * 1024;
pub const TOO_BIG: crate::i18n::Text = text!("over 50 MB, such a file cannot be passed to the bot");
/// In a private channel Slack tells him of a mention alone: an answer he has waited for so long begins with one, and so does whatever a bot waits for him with.
const CALLS_AFTER: i64 = 60_000;
/// … how a mention that was not taken for one looks in what Slack gives back: from then on an answer that is to call him goes in the older marks, where it is one for certain.
const NOT_A_CALL: &str = "&lt;@";
/// A line of state is written anew so often at most, and all of one workspace of Slack together so many times in so long.
const NOTE_EVERY: i64 = ms(3_000);
pub const NOTES: usize = 40;
pub const NOTES_IN: i64 = ms(60_000);
/// The connection. Slack pings every few seconds: a line that says nothing for so long is dead. `hello` comes at once. One that was replaced is heard until Slack closes it, so long at most.
const SILENT: Duration = Duration::from_millis(if cfg!(test) { 2_500 } else { 30_000 });
const HELLO: Duration = Duration::from_millis(if cfg!(test) { 2_000 } else { 15_000 });
const LEAVES: Duration = Duration::from_millis(ms(30_000) as u64);
const FRAME_MAX: usize = 8 * 1024 * 1024;
/// `hello` says how many hold the connection. More than are ours: it is asked again after so long — one that broke is counted for a while —, and then it is another program; whether it is there still is looked at so often.
const ASK_AGAIN: i64 = 60_000;
const STILL_THERE: i64 = 300_000;
/// How Slack says goodbye: a new connection is wanted, or none will be given; anything else is taken for the first.
const SWITCHED_OFF: [&str; 3] = ["link_disabled", "socket_mode_disabled", "socket_mode_not_enabled"];
/// What was missed is read so often; a little of what was read before is read again, for what has come out of order. The last so many messages of a channel are looked at besides, for a thread he may have gone on with under one of them: every time, behind a new connection, and
/// once behind a time in which nobody listened at all — that takes its time, a request every so often, when what is new has been read. Behind a connection every thread there with a word of the last day is asked for (`LATELY`, µs): what Slack has lost while the line held, under a message
/// further up than the looks in between go, nobody has missed.
const READ_EVERY: i64 = 600_000;
const OVERLAP: i64 = 120_000_000;
const LATELY: i64 = 86_400_000_000;
const FEW: usize = 30;
const LAST: usize = 100;
const FAR: usize = 1_000;
const FAR_LATER: i64 = if cfg!(test) { 0 } else { 5_000 };
const FAR_PACE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 1_300 });
/// So many threads are asked for one right after another in one round; the rest at that pace: Slack gives some fifty a minute.
const AT_ONCE: usize = 30;
const PAGE: usize = 200;
const PAGES: usize = 100;
/// Slack asks to wait in the middle of that — it may give one page a minute, and few messages in it, to an app it has not approved; to one's own, it says, some fifty —: it is waited for, so long at once and so many times, and what has been read is not read again.
const PATIENT: u64 = 120;
const TIMES: usize = 100;
/// A channel whose bot is no more is read as long as this after his last word there.
const FORMER: i64 = 30 * 86_400_000;
/// … and what he says meanwhile waits for that so long at most.
const BEHIND: i64 = 30_000;
/// A thread he has spoken in is read as long as this after his last word there.
const THREAD: i64 = 7 * 86_400_000;
/// The start of a thread that is not known here is asked for; the word waits for it so long.
const QUOTE_WAIT: i64 = 20_000;
/// What he has shared may come behind the message he has shared it with: one that says nothing waits for it so long. Later than a day behind it nothing of that kind comes.
pub const SHARE_SOON: i64 = 5_000;
const SHARE_LATE: i64 = 86_400_000;
/// An event may come behind the one that was after it: what he says is held for a moment, and goes as it was said.
const BREATH: i64 = 400;
/// The clocks may differ by so much.
const SKEW: i64 = 10_000;
/// A connection that was there for less was no good.
const BRIEF: i64 = 10_000;
/// How Slack says that a channel is there no more, for us; that a key is good no more; that it does not know itself what it has done; that nothing can be said in a thread; that a message is not there to be changed.
const NO_PLACE: [&str; 3] = ["channel_not_found", "not_in_channel", "is_archived"];
const BAD_KEY: [&str; 8] = ["invalid_auth", "not_authed", "token_revoked", "token_expired", "account_inactive", "app_uninstalled", "user_removed_from_team", "not_allowed_token_type"];
const UNSURE: [&str; 4] = ["internal_error", "fatal_error", "service_unavailable", "request_timeout"];
const NO_THREAD: [&str; 5] = ["thread_not_found", "cannot_reply_to_message", "restricted_action_thread_locked", "restricted_action_non_threadable_channel", "invalid_thread_ts"];
const SLOWER: [&str; 2] = ["ratelimited", "rate_limited"];
/// What he says has no subtype, or one of these; he has left a channel; whatever else has one Slack writes itself.
const SAID: [&str; 4] = ["", "file_share", "thread_broadcast", "me_message"];
const LEFT: [&str; 2] = ["channel_leave", "group_leave"];
/// A file comes into its channel a moment behind the word that it does: one that is not there is waited for so long before it goes once more.
const FILE_SOON: i64 = 20_000;
/// A history that is refused, for no reason known here, is asked for again so long, from the first time it was.
const ODD: i64 = 120_000;
/// … and one that went at no time we can tell so far back.
const BEFORE: i64 = 3_600_000;
/// The name of the key each message of ours carries.
const OURS: &str = "agentverse_message";

// ---------- the record ----------

/// The app of his own, as the channel has it: its workspace of Slack, what it is there — the app, its user, its number as a bot —, who he is and his private messages with it.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Home { pub team: String, pub app: String, pub user: String, pub bot: String, pub owner: String, pub dm: String }
impl Home {
    pub fn is_none(&self) -> bool { *self == Home::default() }
    pub fn known(&self) -> bool { [&self.team, &self.app, &self.owner, &self.dm].iter().all(|x| !x.is_empty()) }
}
/// How the listener of an app is called in the tables; what does not go by the bot's own key stands beside it.
pub fn ear_of(app: &str) -> String { format!("slack:{app}") }
pub fn web_of(ear: &str) -> String { format!("{ear}#web") }

/// What is kept in memory of Slack; nothing a restart would lose.
#[derive(Default)]
pub struct State {
    /// the listeners, by the app; the apps that are being connected, by the number the page has
    ears: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// the channels: whether what was missed there has been read, since when it is
    read: Mutex<HashMap<String, (bool, i64)>>,
    /// what the bot's key is refused for, by the ear and the method: none — nothing is known since the service has begun
    bad: Mutex<HashMap<String, BTreeMap<String, (&'static str, String)>>>,
    /// a mention in Markdown was shown as words
    calls_in_marks: AtomicBool,
    /// the channels whose history is refused in words nobody here knows, since when
    odd: Mutex<HashMap<String, i64>>,
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }

/// `1503435956.000247`, a message's time and its number, as a number: what is said later has a higher one.
fn micros(ts: &str) -> Option<i64> {
    let (s, u) = ts.split_once('.')?;
    ((1..=11).contains(&s.len()) && u.len() == 6 && ts.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then(|| Some(s.parse::<i64>().ok()? * 1_000_000 + u.parse::<i64>().ok()?))?
}
fn ts_of(us: i64) -> String { format!("{}.{:06}", us.max(0) / 1_000_000, us.max(0) % 1_000_000) }
/// A number Slack gives to its things: `C0123ABC`.
fn is_id(s: &str, of: &[u8]) -> bool { (3..=24).contains(&s.len()) && of.contains(&s.as_bytes()[0]) && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) }
fn is_room(s: &str) -> bool { is_id(s, b"CDG") }
fn str_at<'a>(v: &'a Value, at: &str) -> &'a str { v.pointer(at).and_then(Value::as_str).unwrap_or("") }

/// What time it is at Slack when this server has `now`, ms: its messages have that time, and the clock of this server may be an hour off.
pub fn theirs(app: &App, now: i64) -> i64 { now - ahead(app, now) }
/// So much this server goes before it; what is less than the clocks may differ by is nothing.
fn ahead(app: &App, now: i64) -> i64 { Some(app.channels.msgr.ahead(now)).filter(|a| a.abs() >= SKEW).unwrap_or(0) }
/// `open`, by the time each was said, as they go: those of one channel as Slack has numbered them, or — of Telegram — as they came; among those of others by their time.
pub fn in_order(open: &mut [Word]) {
    let of: HashSet<String> = open.iter().map(|w| w.channel.clone()).collect();
    for ch in of {
        let at: Vec<usize> = (0..open.len()).filter(|i| open[*i].channel == ch).collect();
        let mut l: Vec<Word> = at.iter().map(|i| std::mem::take(&mut open[*i])).collect();
        l.sort_by_key(|w| (parts_of(&w.message).and_then(|m| micros(m.1)).unwrap_or(0), w.id));
        for (i, w) in at.into_iter().zip(l) { open[i] = w; }
    }
}

// ---------- a request ----------

/// What stands in the way of a request, before anybody knows whose key it went by.
enum Bad { No(No), /// the key is good no more, in Slack's word
    Key(String), /// it lacks this right
    Scope(String) }
impl Bad {
    fn plain(self) -> No { match self { Bad::No(n) => n, Bad::Key(w) => No::Never(KEY, said!("Slack no longer accepts the key ({w})").into()), Bad::Scope(s) => No::Never(KEY, said!("the Slack app lacks the permission {s}").into()) } }
}
/// A form every method takes; a message has blocks, and goes as JSON.
enum Body { Form(Vec<(&'static str, String)>), Json(Value) }
const BLINK: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1_000 });

async fn answer(r: reqwest::Response) -> Result<Value, Bad> {
    let code = r.status().as_u16();
    let after = r.headers().get("retry-after").and_then(|h| h.to_str().ok()).and_then(|s| s.trim().parse::<u64>().ok());
    let rights = r.headers().get("x-oauth-scopes").and_then(|h| h.to_str().ok()).map(str::to_string);
    let mut v: Value = r.json().await.unwrap_or(Value::Null);
    if code == 200 && v["ok"] == true { if let Some(r) = rights { v["rights"] = json!(r); } return Ok(v) }
    let said = v["error"].as_str().map(|w| one_line(w, 120)).unwrap_or_default();
    if code == 429 || SLOWER.contains(&said.as_str()) { return Err(Bad::No(No::Later(Some(after.unwrap_or(10)), said!("Slack asks to wait").into()))) }
    // (nobody says whether it was done)
    if said.is_empty() || code >= 500 || UNSURE.contains(&said.as_str()) { return Err(Bad::No(No::Unheard(format!("Slack: {}", if said.is_empty() { code.to_string() } else { said })))) }
    if NO_PLACE.contains(&said.as_str()) { return Err(Bad::No(No::Place(format!("Slack: {said}")))) }
    if BAD_KEY.contains(&said.as_str()) { return Err(Bad::Key(said)) }
    if said == "missing_scope" { return Err(Bad::Scope(one_line(v["needed"].as_str().unwrap_or("?"), 120))) }
    Err(Bad::No(No::Never(0, said)))
}
/// Whether that is what Slack has refused with.
fn is_said(e: &No, any: &[&str]) -> bool { matches!(e, No::Never(0, w) if any.contains(&w.as_str())) }
/// Method `method` by `key`. The key goes in a header, and nowhere else.
async fn ask(app: &App, key: &str, method: &str, body: &Body, wait: u64) -> Result<Value, Bad> {
    let base = app.channels.bases.lock().unwrap().slack.clone();
    let go = || async {
        let r = app.channels.http.post(format!("{base}/{method}")).bearer_auth(key).timeout(Duration::from_secs(wait));
        let r = match body { Body::Form(f) => r.form(f), Body::Json(v) => r.json(v) };
        match r.send().await { Ok(r) => { if let Some(t) = telegram::date_of(&r) { app.channels.msgr.theirs(t); } answer(r).await } Err(e) => { let sure = e.is_connect() || e.is_builder(); let w = channels::net(e); Err(Bad::No(if sure { No::Later(None, w) } else { No::Unheard(w) })) } }
    };
    // (no connection: nothing was asked for)
    match go().await { Err(Bad::No(No::Later(None, _))) => { tokio::time::sleep(BLINK).await; go().await } r => r }
}
async fn key(app: &App, ch: &str, which: &str) -> Result<String, No> { channels::secret(app, ch, which).await.map_err(|f| match f { Fail::Retry(_, w) => No::Later(None, w), Fail::Fatal(w) => No::Never(KEY, w) }) }
/// … through the bot of `ch`; that its key is good no more, or lacks a right, stands on the card until something goes again.
async fn call(app: &App, ch: &Channel, method: &str, body: Body, wait: u64) -> Result<Value, No> { call_with(app, ch, method, body, wait, true).await.map_err(Bad::plain) }
async fn call_with(app: &App, ch: &Channel, method: &str, body: Body, wait: u64, tells: bool) -> Result<Value, Bad> {
    let r = ask(app, &key(app, &ch.id, "token").await.map_err(Bad::No)?, method, &body, wait).await;
    let trouble = match &r { Err(Bad::Key(_)) => Some(("revoked", "bot".to_string())), Err(Bad::Scope(s)) if tells => Some(("scope", s.clone())), Ok(_) => None, Err(_) => return r };
    let ear = web_of(&ch.ear());
    // (a right is missing until the very method that lacks it goes — of a channel, or of the private messages: those are two —; the store is asked only when it may have changed)
    let room = match &body { Body::Form(f) => f.iter().find(|x| x.0 == "channel").map_or("", |x| &x.1), Body::Json(v) => str_at(v, "/channel") };
    let method = &format!("{method} {}", room.chars().take(1).collect::<String>());
    let now = {
        let mut g = lock(&app.channels.msgr.slack.bad);
        let new = !g.contains_key(&ear);
        let l = g.entry(ear.clone()).or_default();
        let had = !l.is_empty();
        match trouble { Some(t) => { l.insert(method.into(), t); } None => { l.remove(method); l.retain(|_, t| t.0 != "revoked"); } }
        (new || had || !l.is_empty()).then(|| l.values().next().cloned())
    };
    if let Some(t) = now { note(app, &ear, t.as_ref().map(|(k, w)| (*k, w.as_str())), msgrun::now_ms()); }
    r
}

// ---------- speaking ----------

/// A message of ours: the channel it stands in and its `ts`; of a file the number of the file.
fn id_of(room: &str, ts: &str) -> String { format!("{room}/{ts}") }
fn parts_of(id: &str) -> Option<(&str, &str)> { id.split_once('/').filter(|(r, t)| is_room(r) && micros(t).is_some()) }

/// Mentions a text has in Slack's own signs call nobody: only the service calls, and him alone.
fn hushed(t: &str) -> String {
    static SIGNS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<([!@#])((?:channel|here|everyone|subteam\^|date\^|[UWCGS][A-Z0-9]{2,})[^<>]*)>").unwrap());
    SIGNS.replace_all(&chanfmt::defuse_mentions(t), "<\u{200b}$1$2>").into_owned()
}
/// Markdown as `markdown_text` takes it: a box of a list as a sign.
fn marked(md: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let mut cuts: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for (e, at) in Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
        match e {
            Event::Start(Tag::Table(_)) if !DRAWS_TABLES => { let t = chanfmt::render(Dialect::Discord, &md[at.clone()]); cuts.push((at.start..at.start + md[at.clone()].trim_end().len(), t)); }
            Event::TaskListMarker(done) => cuts.push((at, if done { "☑".into() } else { "☐".into() })),
            _ => {}
        }
    }
    let (mut out, mut from) = (String::with_capacity(md.len() + 16), 0);
    for (r, t) in cuts { if r.start < from { continue } out.push_str(&md[from..r.start]); out.push_str(&t); from = r.end; }
    out.push_str(&md[from..]);
    hushed(&out)
}
/// A long text in sections: cut where a line ends, or a word.
fn sections(t: &str) -> Vec<Value> {
    let (mut out, mut rest) = (Vec::new(), t.trim());
    while !rest.is_empty() {
        let most = rest.char_indices().nth(SECTION).map_or(rest.len(), |x| x.0);
        let cut = if most == rest.len() { most } else { let h = &rest[..most]; h.rfind('\n').or_else(|| h.rfind(' ')).filter(|i| *i > most / 2).unwrap_or(most) };
        out.push(json!({ "type": "section", "text": { "type": "mrkdwn", "text": rest[..cut].trim_end(), "verbatim": true } }));
        rest = rest[cut..].trim_start();
    }
    out
}
/// … with the buttons under it; the first of the options of a question stands out.
fn blocks(t: &str, buttons: &Value, first: bool) -> Vec<Value> {
    let all: Vec<&Value> = buttons.as_array().into_iter().flatten().flat_map(|r| r.as_array().into_iter().flatten()).collect();
    if all.is_empty() { return vec![] }
    let mut out = sections(t);
    for (k, l) in all.chunks(BUTTONS).enumerate() {
        out.push(json!({ "type": "actions", "elements": l.iter().enumerate().map(|(i, b)| {
            let label: String = one_line(b[0].as_str().unwrap_or(""), LABEL);
            let mut x = json!({ "type": "button", "action_id": format!("b{}", k * BUTTONS + i), "text": { "type": "plain_text", "text": if label.is_empty() { "…" } else { &label }, "emoji": false }, "value": b[1] });
            if first && k + i == 0 && all.len() > 1 { x["style"] = json!("primary"); }
            x
        }).collect::<Vec<_>>() }));
    }
    out
}

/// What a bot writes stands under his name, with a dot in the colour of his face: a picture would need an address that anybody can read.
fn face(app: &App, ch: &Channel, bot: &str) -> Option<(String, &'static str)> {
    if bot.is_empty() { return None }
    let (all, here) = (bots::all(app), app.store.read(|c| rows::places(c, "channel = ?1", &[&ch.id])).ok()?);
    let there: Vec<&Bot> = all.iter().filter(|b| b.id == bot || here.iter().any(|p| p.bot == b.id)).collect();
    let b = there.iter().find(|b| b.id == bot)?;
    Some((hushed(&msgpost::name_of(b, &there)).chars().take(USER_NAME).collect(), dot(&b.avatar)))
}
fn dot(avatar: &str) -> &'static str {
    match avatar.strip_prefix("face:").and_then(|a| a.split(':').nth(1)).unwrap_or("") {
        "green" | "mint" | "lime" | "pine" | "olive" => ":large_green_circle:",
        "amber" | "lemon" | "ochre" => ":large_yellow_circle:",
        "peach" | "orange" => ":large_orange_circle:",
        "clay" | "stone" => ":large_brown_circle:",
        "pink" | "rose" | "fuchsia" => ":red_circle:",
        "violet" | "lilac" | "ultra" | "plum" => ":large_purple_circle:",
        "snow" | "silver" => ":white_circle:",
        "graphite" | "coal" => ":black_circle:",
        _ => ":large_blue_circle:",
    }
}
/// Nothing can be said in that thread any more — it is locked, or the message it hangs on is gone —: then it goes beside it.
fn beside(e: &No, body: &mut Value) -> bool { is_said(e, &NO_THREAD) && body.as_object_mut().is_some_and(|o| o.remove("thread_ts").is_some()) }
/// `body` goes into `room`, into `thread` of it, as `bot`, with `key` on it: its `ts`, and what Slack has made of it.
async fn post(app: &App, ch: &Channel, room: &str, thread: Option<&str>, bot: &str, key: &str, mut body: Value) -> Result<(String, Value), No> {
    (body["channel"], body["unfurl_links"], body["unfurl_media"]) = (json!(room), json!(false), json!(false));
    if !key.is_empty() { body["metadata"] = json!({ "event_type": OURS, "event_payload": { "key": key } }); }
    if let Some(t) = thread { body["thread_ts"] = json!(t); }
    let who = face(app, ch, bot);
    if let Some((name, icon)) = &who { (body["username"], body["icon_emoji"]) = (json!(name), json!(icon)); }
    let took = |v: Value| match v["ts"].as_str().filter(|t| micros(t).is_some()) { Some(t) => Ok((t.to_string(), v.clone())), None => Err(No::Unheard(said!("Slack did not give its number of the message").into())) };
    loop {
        match call_with(app, ch, "chat.postMessage", Body::Json(body.clone()), 60, body.get("username").is_none()).await {
            Ok(v) => return took(v),
            // (without the right to another name it stands under the app's own)
            Err(Bad::Scope(s)) if body.get("username").is_some() => { tracing::warn!("channel “{}”: no permission {s}, the bot writes under the name of the app", ch.name); if let Some(o) = body.as_object_mut() { o.remove("username"); o.remove("icon_emoji"); } }
            // (it takes no key of ours: the message is known by its words then)
            Err(Bad::No(No::Never(0, w))) if body.get("metadata").is_some() && w.contains("metadata") => { tracing::warn!("channel “{}”: Slack did not take the mark of the message: {w}", ch.name); if let Some(o) = body.as_object_mut() { o.remove("metadata"); } }
            Err(Bad::No(e)) if beside(&e, &mut body) => {}
            Err(e) => return Err(e.plain()),
        }
    }
}
/// What goes up: bytes, or a file among the uploads of the host, piece by piece.
enum Up<'a> { Bytes(Vec<u8>), Kept(&'a str) }
/// … is with Slack from now on, and nobody sees it: nothing is there before it is shown (`shown`), so a request nobody has answered for is made again. The number of the file.
async fn carried(app: &App, ch: &Channel, name: &str, up: Up<'_>) -> Result<String, No> {
    let (body, len, moved) = match up {
        Up::Bytes(b) => { let n = b.len() as u64; (reqwest::Body::from(b), n, None) }
        Up::Kept(file) => { let (b, n, moved) = telegram::in_pieces(&crate::uploads::path(app, file)).await.map_err(|_| No::Never(0, said!("it is no longer on the server").into()))?; (b, n, Some(moved)) }
    };
    let v = call(app, ch, "files.getUploadURLExternal", Body::Form(vec![("filename", name.into()), ("length", len.to_string())]), 60).await.map_err(|e| match e { No::Unheard(w) => No::Later(None, w), e => e })?;
    let (url, id) = (v["upload_url"].as_str().unwrap_or(""), v["file_id"].as_str().filter(|f| is_id(f, b"F")).ok_or_else(|| No::Never(0, said!("Slack did not give the number of the file").into()))?);
    // (the address Slack gives is its own; anything else is not followed: the answer would go to somebody else)
    if !of_slack(app, url, "https") { return Err(No::Never(0, said!("Slack gave an upload address that is not its own, the file was not sent").into())) }
    let r = app.channels.http.post(url).header(reqwest::header::CONTENT_LENGTH, len).body(body);
    let r = match moved { None => r.send().await, Some(moved) => tokio::select! { r = r.timeout(telegram::FILE_WAIT).send() => r, _ = telegram::stands(&moved) => return Err(No::Later(None, telegram::BROKE.into())) } }.map_err(|e| No::Later(None, channels::net(e)))?;
    if !r.status().is_success() { return Err(No::Later(None, said!("file upload to Slack: {}", r.status().as_u16()).into())) }
    Ok(id.to_string())
}
/// File `id` stands in `room` as `name`, with the words `over` over it, or none. (Of the message it makes Slack says nothing.)
async fn shown(app: &App, ch: &Channel, room: &str, thread: Option<&str>, id: &str, name: &str, over: &str) -> Result<(), No> {
    let mut b = json!({ "files": [{ "id": id, "title": name }], "channel_id": room });
    if !over.is_empty() { b["initial_comment"] = json!(hushed(&chanfmt::text(Dialect::Slack, over))); }
    if let Some(t) = thread { b["thread_ts"] = json!(t); }
    match call(app, ch, "files.completeUploadExternal", Body::Json(b.clone()), 60).await { Err(e) if beside(&e, &mut b) => call(app, ch, "files.completeUploadExternal", Body::Json(b), 60).await, r => r }.map(drop)
}
async fn upload(app: &App, ch: &Channel, room: &str, thread: Option<&str>, name: &str, over: &str, up: Up<'_>) -> Result<String, No> { let id = carried(app, ch, name, up).await?; shown(app, ch, room, thread, &id, name, over).await.map(|()| id) }
/// File `file` among the uploads of the host goes up as `name` (msgpost.rs `carry`).
pub async fn carry(app: &App, ch: &Channel, file: &str, name: &str) -> Result<String, No> { carried(app, ch, name, Up::Kept(file)).await }
/// An address Slack has given: its own host, the scheme it is to have.
fn slacks(url: &str, scheme: &str) -> bool { reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == scheme && u.host_str().is_some_and(|h| h.to_ascii_lowercase().ends_with(".slack.com")) && u.username().is_empty() && u.password().is_none() && u.port().is_none()) }
/// … the one a file of his may lie at.
fn has_files(url: &str) -> bool { slacks(url, "https") && reqwest::Url::parse(url).is_ok_and(|u| u.host_str() == Some(FILES_AT)) }
/// (Tests: one on this machine too.)
fn here(app: &App, url: &str) -> bool { app.channels.lax.load(Relaxed) && reqwest::Url::parse(url).is_ok_and(|u| u.host_str() == Some("127.0.0.1")) }
fn of_slack(app: &App, url: &str, scheme: &str) -> bool { slacks(url, scheme) || here(app, url) }

/// File `id` as it comes. Slack says where it lies (`files.info`), and gives it for the key of the bot. The key goes to the host of the files and to no other, whatever address was named, and no redirection is followed (channels.rs `http`): a page where somebody is to sign in is no file of his.
pub async fn fetch(app: &App, ch: &Channel, id: &str) -> Result<reqwest::Response, No> {
    if !is_id(id, b"F") { return Err(No::Never(0, said!("the file has no number").into())) }
    // (of one that has just come it may not know yet; one that was deleted it gives no more)
    let v = match call(app, ch, "files.info", Body::Form(vec![("file", id.into())]), 30).await { Err(No::Never(0, w)) if w != "file_deleted" => return Err(No::Unheard(format!("Slack: {w}"))), r => r? };
    let (f, page) = (&v["file"], "text/html");
    let (size, kind) = (f["size"].as_i64().unwrap_or(0), str_at(f, "/mimetype"));
    if size > FETCH_MAX { return Err(No::Never(0, TOO_BIG.into())) }
    let url = [str_at(f, "/url_private_download"), str_at(f, "/url_private")].into_iter().find(|u| !u.is_empty()).ok_or_else(|| No::Unheard(said!("Slack did not say where the file is").into()))?;
    if !has_files(url) && !here(app, url) { return Err(No::Never(0, said!("Slack gave a file address that is not its own, the key was not sent there").into())) }
    // (one who takes the request and says nothing is waited for as one who stops in the middle)
    let asks = app.channels.http.get(url).bearer_auth(key(app, &ch.id, "token").await?).timeout(telegram::FILE_WAIT).send();
    let r = tokio::time::timeout(telegram::STANDS, asks).await.map_err(|_| No::Unheard(said!("Slack does not give the file").into()))?.map_err(|e| No::Unheard(channels::net(e)))?;
    match r.status().as_u16() {
        // (asked by a key that may not have it, it may answer with a page of its own, as if all were well. A canvas of Slack's is a page)
        200 if r.headers().get("content-type").and_then(|t| t.to_str().ok()).is_some_and(|t| t.starts_with(page)) && !kind.starts_with("application/vnd.slack") && !(kind.starts_with(page) && r.content_length().is_none_or(|n| n == size as u64)) => Err(No::Unheard(said!("Slack gave a page instead of the file").into())),
        200 => Ok(r),
        429 => Err(No::Later(Some(r.headers().get("retry-after").and_then(|h| h.to_str().ok()?.trim().parse().ok()).unwrap_or(10)), said!("Slack asks to wait").into())),
        c => Err(No::Unheard(said!("{c}, the file was not given").into())),
    }
}

/// What file `f` is, of which Slack has told the number alone: as `files_in` has it. None — it does not say so now.
pub async fn introduced(app: &App, ch: &Channel, f: &rows::Sent) -> Option<Piece> {
    if !is_id(&f.id, b"F") { return None }
    let v = call(app, ch, "files.info", Body::Form(vec![("file", f.id.clone())]), 30).await.ok()?;
    files_in(&json!([v["file"]]), &f.message, f.from.as_ref(), "").pop().filter(|p| !matches!(p, Piece::File(f) if f.name.is_empty()))
}
/// One message, or one file, to `to`.
pub async fn send(app: &App, ch: &Channel, to: &To<'_>, p: &Part, buttons: &Value) -> Result<Sent, No> {
    let room = to.place.unwrap_or(&ch.slack.dm);
    let sent = |ts: &str| Sent { id: id_of(room, ts), n: 0 };
    let me = (to.calls && room != ch.slack.dm).then(|| format!("<@{}>", ch.slack.owner));
    match p {
        // (as the way of before says it, where a mention is one for certain)
        Part::Rich(md) if me.is_none() || !app.channels.msgr.slack.calls_in_marks.load(Relaxed) => {
            let md = marked(md);
            // (a heading, a list, a table begin a line of their own)
            let inline = matches!(pulldown_cmark::Parser::new(&md).next(), Some(pulldown_cmark::Event::Start(pulldown_cmark::Tag::Paragraph)));
            let md = match &me { Some(m) => format!("{m}{}{md}", if inline { " " } else { "\n\n" }), None => md };
            let (ts, v) = post(app, ch, room, to.thread, to.bot, to.key, json!({ "markdown_text": md })).await?;
            if me.is_some() && v["message"].to_string().contains(&format!("{NOT_A_CALL}{}", ch.slack.owner)) { tracing::warn!("channel “{}”: Slack did not understand the mentions in markdown_text, the former way is used from now on", ch.name); app.channels.msgr.slack.calls_in_marks.store(true, Relaxed); }
            Ok(sent(&ts))
        }
        // (one that calls him and does not fit into a message of before goes the way it is, uncalled)
        Part::Rich(md) => { let t = chanfmt::render(Dialect::Slack, md); if t.chars().count() > text::PLAIN_CHARS { return Box::pin(send(app, ch, &To { calls: false, ..*to }, p, buttons)).await } Box::pin(send(app, ch, to, &Part::Set { html: t, plain: String::new() }, buttons)).await }
        Part::Set { html, .. } => {
            let t = match &me { Some(m) => format!("{m} {html}"), None => html.clone() };
            let mut b = json!({ "text": t });
            let l = blocks(&t, buttons, to.key.contains("/q:"));
            if !l.is_empty() { b["blocks"] = json!(l); }
            post(app, ch, room, to.thread, to.bot, to.key, b).await.map(|x| sent(&x.0))
        }
        Part::File { name, text } => upload(app, ch, room, to.thread, name, "", Up::Bytes(text.clone().into_bytes())).await.map(|f| Sent { id: id_of(room, &f), n: 0 }),
        Part::Kept { up: Some(id), name, .. } => shown(app, ch, room, to.thread, id, name, to.over).await.map(|()| Sent { id: id_of(room, id), n: 0 }),
        Part::Kept { file, name, .. } => upload(app, ch, room, to.thread, name, to.over, Up::Kept(file)).await.map(|f| Sent { id: id_of(room, &f), n: 0 }),
    }
}
/// Message `id` is written anew, with these buttons or none. Whether it says so now: one that is gone is no matter.
pub async fn edit(app: &App, ch: &Channel, id: &str, p: &Part, buttons: &Value) -> Result<bool, No> {
    let (Some((room, ts)), Part::Set { html, .. }) = (parts_of(id), p) else { return Ok(false) };
    // (what is not named stays as it was: the buttons are taken away by name)
    let body = json!({ "channel": room, "ts": ts, "text": html, "blocks": blocks(html, buttons, false) });
    match twice(app, ch, "chat.update", body, &["message_not_found", "cant_update_message", "edit_window_closed"]).await { Ok(()) => Ok(true), Err(No::Never(0, _) | No::Place(_)) => Ok(false), Err(e) => Err(e) }
}
/// Refused in words that are not final it is asked for once more.
async fn twice(app: &App, ch: &Channel, method: &str, body: Value, last: &[&str]) -> Result<(), No> {
    match call(app, ch, method, Body::Json(body.clone()), 30).await { Err(e @ No::Never(0, _)) if !is_said(&e, last) => call(app, ch, method, Body::Json(body), 30).await.map(drop), r => r.map(drop) }
}
/// Message `id` is taken away. Whether it is there no more: a workspace of Slack may forbid that.
pub async fn remove(app: &App, ch: &Channel, id: &str) -> Result<bool, No> {
    let Some((room, ts)) = parts_of(id) else { return Ok(true) };
    match twice(app, ch, "chat.delete", json!({ "channel": room, "ts": ts }), &["message_not_found"]).await {
        Ok(()) | Err(No::Place(_)) => Ok(true),
        Err(e) if is_said(&e, &["message_not_found"]) => Ok(true),
        Err(No::Never(0, w)) => { tracing::info!("channel “{}”: Slack did not let the message be removed: {w}", ch.name); Ok(false) }
        Err(e) => Err(e),
    }
}

/// Whether the end of a word calls him: he has waited for it for a while, has not stopped it himself, nor taken it back, and it is no line that says where the answer stands, which has called him already; a question of a bot's always does, his "calls you", and that a message of the owner's own was not delivered: he waits for what will not come. What else is said first calls nobody.
pub fn calls(app: &App, o: &Out, now: i64) -> bool {
    if ["q:", "c:", "u:"].iter().any(|k| o.key.starts_with(k)) { return true }
    o.word != 0 && o.kind != "note" && o.body["stopped"] != true && o.body["calls"] != false && app.store.read(|c| rows::word(c, o.word)).ok().flatten().is_some_and(|w| now - w.at >= CALLS_AFTER)
}
/// The line of state: what it waits for, or that the bot works and what he does; whose word it is, when there are more; what he types, under it.
pub fn state(body: &Value) -> Part {
    let t = |k: &str| body[k].as_str().unwrap_or("");
    let quote = if t("quote").is_empty() { String::new() } else { format!("{}\n", crate::i18n::quoted(&chanfmt::text(Dialect::Slack, &one_line(t("quote"), 160)))) };
    let html = format!("{quote}_{}_{}", chanfmt::text(Dialect::Slack, t("text")), if t("typed").is_empty() { String::new() } else { format!("\n\n{}", t("typed")) });
    Part::Set { plain: html.clone(), html }
}
/// What is typed so far, in Slack's older marks and no longer than stands there well.
pub fn so_far(md: &str) -> String {
    if md.trim().is_empty() { return String::new() }
    let t = chanfmt::render(Dialect::Slack, &text::so_far(md, SECTION - 500));
    if t.chars().count() <= SECTION - 300 { t } else { chanfmt::text(Dialect::Slack, &one_line(&text::so_far(md, (SECTION - 500) / 6), SECTION / 6)) }
}
/// How often one of `n` lines of state is written anew.
pub fn note_every(n: usize) -> i64 { NOTE_EVERY.max(n as i64 * NOTES_IN / NOTES as i64) }

/// Everything said in `room` — in `thread` of it — from `since` on, in the order it was said; of a room the last `last` messages at least. `patient` — nobody waits for it: when Slack asks to wait it goes on after that.
async fn read(app: &App, ch: &Channel, room: &str, thread: Option<&str>, since: i64, last: usize, patient: bool) -> Result<Vec<Value>, No> {
    let mut waited = 0;
    let (mut out, mut next, method): (Vec<Value>, String, &str) = (Vec::new(), String::new(), if thread.is_some() { "conversations.replies" } else { "conversations.history" });
    for k in 0..PAGES {
        if k > 0 && last > PAGE { tokio::time::sleep(FAR_PACE).await; }
        let mut f = vec![("channel", room.to_string()), ("limit", if last > 0 { last.min(PAGE) } else { PAGE }.to_string()), ("inclusive", "true".into()), ("include_all_metadata", "true".into())];
        if let Some(t) = thread { f.push(("ts", t.into())); }
        if last == 0 { f.push(("oldest", ts_of(since))); }
        if !next.is_empty() { f.push(("cursor", next.clone())); }
        let v = loop {
            match call(app, ch, method, Body::Form(f.clone()), 60).await {
                Err(No::Later(Some(s), _)) if patient && s <= PATIENT && waited < TIMES => { waited += 1; tokio::time::sleep(Duration::from_millis(if cfg!(test) { s } else { s * 1_000 })).await; }
                r => break r?,
            }
        };
        let l = v["messages"].as_array().ok_or_else(|| No::Unheard(said!("Slack gave no messages").into()))?;
        out.extend(l.iter().cloned());
        // (the newest first; without a bound of ours it is over where that would be)
        let over = last > 0 && out.len() >= last && l.iter().filter_map(|m| micros(str_at(m, "/ts"))).min().is_none_or(|t| t < since);
        next = str_at(&v, "/response_metadata/next_cursor").to_string();
        if next.is_empty() || over { out.sort_by_key(|m| micros(str_at(m, "/ts")).unwrap_or(0)); out.dedup_by(|a, b| a["ts"] == b["ts"]); return Ok(out) }
    }
    Err(No::Unheard(said!("the history of the Slack channel is too long").into()))
}
fn by_us(h: &Home, m: &Value) -> bool { [(&h.bot, "/bot_id"), (&h.app, "/app_id"), (&h.user, "/user")].iter().any(|(x, at)| !x.is_empty() && str_at(m, at) == x.as_str()) }
/// Whether it is a line of state: no other message of ours has that button.
fn stops(m: &Value) -> bool { m["blocks"].as_array().into_iter().flatten().flat_map(|b| b["elements"].as_array().into_iter().flatten()).any(|b| str_at(b, "/text/text") == text::STOP) }
/// The message of ours that has landed there though nobody has told us so: the one that carries this key. Where Slack does not give the keys back, or — a file — has none, the one of ours that nobody knows.
pub async fn landed(app: &App, ch: &Channel, to: &To<'_>, d: &Doubt<'_>) -> Result<Option<Sent>, No> {
    // (what cannot be said in its thread stands beside it: `beside`)
    if to.thread.is_some() { if let Some(n) = landed_in(app, ch, to, to.thread, d).await? { return Ok(Some(n)) } }
    landed_in(app, ch, to, None, d).await
}
async fn landed_in(app: &App, ch: &Channel, to: &To<'_>, thread: Option<&str>, d: &Doubt<'_>) -> Result<Option<Sent>, No> {
    let room = to.place.unwrap_or(&ch.slack.dm);
    // (it went before Slack had told us its time, by a clock that goes before it)
    let since = if d.floor > d.now { d.now - BEFORE } else { d.floor } * 1000 - OVERLAP;
    let odd = &app.channels.msgr.slack.odd;
    let all = match read(app, ch, room, thread, since, 0, false).await {
        Ok(l) => { lock(odd).remove(room); l }
        Err(No::Place(_)) => return Ok(None),
        Err(e) if thread.is_some() && is_said(&e, &NO_THREAD) => return Ok(None),
        // (refused in words nobody here knows it is asked once more; what may not be read, now or in a while, tells nothing: a message that stands there twice is better than a chat where nothing goes any more)
        // (… for so long since the first time: the message may have gone hours ago, before this server went down)
        Err(No::Never(0, w)) if d.now - *lock(odd).entry(room.into()).or_insert(d.now) < ODD => return Err(No::Unheard(format!("Slack: {w}"))),
        Err(no @ No::Never(..)) => { lock(odd).remove(room); tracing::warn!("channel “{}”: Slack did not say whether the message arrived: {}", ch.name, no.words()); return Ok(None) }
        Err(e) => return Err(e),
    };
    // (it has given back the key of one of ours: then it does of any)
    let keyed = all.iter().any(|m| by_us(&ch.slack, m) && m["metadata"]["event_type"] == OURS);
    let known = |id: &str| app.store.read(|c| Ok(!rows::outs(c, "channel = ?1 AND taken LIKE ?2 LIMIT 1", &[&ch.id, &format!("%\"{id}\"%")])?.is_empty())).unwrap_or(true);
    let file = match d.part { Some(Part::File { name, .. } | Part::Kept { name, .. }) => Some(name.as_str()), _ => None };
    // (one that has gone up has its number: another one of that name is not taken for it)
    let of = match d.part { Some(Part::Kept { up, .. }) => up.as_deref(), _ => None };
    let mut unknown = None;
    for m in all.iter().filter(|m| by_us(&ch.slack, m) && m["ts"] != thread.unwrap_or("") && micros(str_at(m, "/ts")).is_some_and(|t| t >= since)) {
        let ts = str_at(m, "/ts");
        if let Some(name) = file { if let Some(f) = m["files"].as_array().into_iter().flatten().find(|f| match of { Some(id) => f["id"] == id, None => f["name"] == name || f["title"] == name }).and_then(|f| f["id"].as_str()) { let id = id_of(room, f); if !known(&id) { return Ok(Some(Sent { id, n: 0 })) } } continue }
        match m.pointer("/metadata/event_payload/key").and_then(Value::as_str) {
            Some(k) if k == to.key && m["metadata"]["event_type"] == OURS => return Ok(Some(Sent { id: id_of(room, ts), n: 0 })),
            Some(_) => {}
            // (a line of state is written anew all the time, and says something else by now)
            None => if !keyed && unknown.is_none() && m["files"].is_null() && (to.quiet && stops(m) || d.part.is_some_and(|p| same_words(p, str_at(m, "/text")))) && !known(&id_of(room, ts)) { unknown = Some(Sent { id: id_of(room, ts), n: 0 }) },
        }
    }
    if file.is_some() && d.now - d.floor < FILE_SOON { return Err(No::Unheard(said!("the file is still on its way").into())) }
    Ok(unknown)
}
/// Whether a message that says `t` is this part, by its letters and figures alone: what became of the marks nobody knows. (An answer may come back as it went, or in the older marks: the address of a link stands beside its words in the one, and not always in the other.)
fn same_words(p: &Part, t: &str) -> bool {
    const ENOUGH: usize = 80;
    let bare = |t: &str| plain(t, |_| Some(String::new())).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).take(ENOUGH).collect::<String>();
    let (ours, theirs) = (match p { Part::Rich(md) => vec![bare(&chanfmt::render(Dialect::Slack, md)), bare(md)], Part::Set { html, .. } => vec![bare(html)], Part::File { .. } | Part::Kept { .. } => return false }, bare(t));
    !theirs.is_empty() && ours.iter().any(|o| !o.is_empty() && (o.starts_with(&theirs) || theirs.starts_with(o.as_str())))
}
/// The start of a thread, in plain words, with what was heard of it when he has spoken it; of a file its name; None — there is nothing to be read there.
pub async fn start_of(app: &App, ch: &Channel, room: &str, thread: &str) -> Result<Option<String>, No> {
    let v = call(app, ch, "conversations.replies", Body::Form(vec![("channel", room.into()), ("ts", thread.into()), ("limit", "1".into())]), 20).await?;
    let names = names(app);
    // (the bot has the words of a recording, and has never heard of its file: msgfiles.rs `bring`)
    let key = format!("hv:{}:{}", ch.id, id_of(room, thread));
    let heard = app.store.read(|c| rows::outs(c, "channel = ?1 AND (key = ?2 OR substr(key, 1, ?3) = ?2 || ':') ORDER BY id", &[&ch.id, &key, &(key.len() as i64 + 1)])).unwrap_or_default().into_iter().filter_map(|o| o.body["text"].as_str().map(str::to_string)).collect::<Vec<_>>();
    let t = v["messages"].as_array().into_iter().flatten().find(|m| m["ts"] == thread).map(|m| Some([plain(str_at(m, "/text"), |u| known_as(&ch.slack, u, &names, ""))].into_iter().chain(heard).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n")).filter(|t| !t.is_empty()).unwrap_or_else(|| m["files"].as_array().into_iter().flatten().map(|f| unescaped(str_at(f, "/name"))).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(", ")));
    Ok(t.map(|t| t.trim().chars().take(text::QUOTE_MAX + 1).collect::<String>()).filter(|t: &String| !t.is_empty()))
}

// ---------- the place of a bot ----------

/// What the channel of bot `b` is called: by his home (`slug`), and by his new name once he has been given one.
pub fn room_name(b: &Bot) -> String {
    let now = bots::slugify(&b.name);
    let same = now.is_empty() || b.slug == now || b.slug.strip_prefix(&now).and_then(|r| r.strip_prefix('-')).is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
    let n: String = if same { b.slug.as_str() } else { now.as_str() }.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')).take(ROOM_NAME).collect();
    if n.is_empty() { format!("bot-{}", b.id.chars().take(6).collect::<String>()) } else { n }
}
/// A name that is taken is tried with a tail: twice by its number, then by chance — they may all be taken by channels of before, which nobody sees.
fn tailed(name: &str, k: usize) -> String {
    let tail = match k { 0 => return name.to_string(), 1 | 2 => format!("-{}", k + 1), _ => format!("-{}", &uuid::Uuid::new_v4().simple().to_string()[..4]) };
    format!("{}{tail}", name.chars().take(ROOM_NAME - tail.len()).collect::<String>())
}
const TAILS: usize = 5;
/// Not ready: he is not in it yet; he has left it himself, and is asked back once there is something for him there (msgrows.rs `Place::laid`).
const MADE_FOR: char = '?';
const AWAY: &str = "-";
/// Whether he is not in the channel of a bot yet, or no more: what is said there waits.
pub fn unready(p: &rows::Place) -> bool { p.place.as_deref().is_some_and(|r| is_id(r, b"CG")) && (p.laid.is_empty() || p.laid.starts_with(MADE_FOR) || p.laid == AWAY) }
pub fn left(p: &rows::Place) -> bool { p.laid == AWAY }
/// Whether the place is to be looked after now, when it is to be called `name`.
pub fn wants(app: &App, p: &rows::Place, name: &str) -> bool {
    if p.laid == AWAY { return app.store.read(|c| rows::outs(c, "channel = ?1 AND bot = ?2 AND state = 'waiting' AND kind != 'note' LIMIT 1", &[&p.channel, &p.bot])).is_ok_and(|l| !l.is_empty()) }
    p.laid != name
}
/// A private channel of this name is made, and nobody but the app is in it yet; without a bot it is the private messages with him.
pub async fn make_place(app: &App, ch: &Channel, notices: bool, name: &str) -> Result<Made, No> {
    if notices { return Ok(Made { place: ch.slack.dm.clone(), name: name.into(), laid: name.into() }) }
    for k in 0..TAILS {
        let n = tailed(name, k);
        match call(app, ch, "conversations.create", Body::Json(json!({ "name": n, "is_private": true })), 30).await {
            Ok(v) => { let id = str_at(&v, "/channel/id"); if !is_room(id) { return Err(No::Unheard(said!("Slack did not name the channel").into())) } let has = str_at(&v, "/channel/name"); return Ok(Made { place: id.into(), name: if has.is_empty() { n } else { one_line(has, ROOM_NAME) }, laid: format!("{MADE_FOR}{name}") }) }
            Err(e) if is_said(&e, &["name_taken"]) => {}
            Err(e) if is_said(&e, &["restricted_action"]) => return Err(No::Never(0, said!("apps are not allowed to create private channels in this Slack workspace").into())),
            Err(e) => return Err(e),
        }
    }
    Err(No::Never(0, said!("all the names for the channel are taken").into()))
}
/// … it is written down in the same change as the place: what is said there is read from now on.
pub fn made(app: &App, c: &Connection, ch: &Channel, place: &str, now: i64) -> Result<()> { rows::reads_from(c, &ch.id, place, "", (if place == ch.slack.dm { ch.talk_at.min(now) } else { now } - ahead(app, now) - SKEW) * 1000, now) }
/// The channel `p` is as it should be: he is in it, and it is called `name`.
pub async fn ready(app: &App, ch: &Channel, p: &rows::Place, name: &str) -> Result<Made, No> {
    let place = p.place.clone().unwrap_or_default();
    match call(app, ch, "conversations.invite", Body::Json(json!({ "channel": place, "users": ch.slack.owner })), 30).await { Ok(_) => {} Err(e) if is_said(&e, &["already_in_channel", "cant_invite_self"]) => {} Err(No::Never(0, w)) => return Err(No::Never(0, said!("could not invite you: {w}").into())), Err(e) => return Err(e) }
    let was = p.laid.trim_start_matches(MADE_FOR);
    let ours = |t: &str| t.is_empty() || t.strip_prefix('-').is_some_and(|t| !t.is_empty() && t.len() <= 4 && t.bytes().all(|b| b.is_ascii_hexdigit()));
    if if was.is_empty() || was == AWAY { p.name.strip_prefix(name).is_some_and(ours) } else { was == name } { return Ok(Made { place, name: p.name.clone(), laid: name.into() }) }
    for k in 0..TAILS {
        let n = tailed(name, k);
        match call(app, ch, "conversations.rename", Body::Json(json!({ "channel": place, "name": n })), 30).await {
            Ok(_) => return Ok(Made { place, name: n, laid: name.into() }),
            Err(e) if is_said(&e, &["name_taken"]) => {}
            Err(e) => return Err(e),
        }
    }
    Err(No::Never(0, said!("all the names for the channel are taken").into()))
}

// ---------- the words of Slack ----------

/// What the bots are called, and what is known of anybody else: himself, and the app, which in the channel of a bot is that bot.
fn names(app: &App) -> HashMap<String, String> { bots::all(app).into_iter().map(|b| (b.id, b.name)).collect() }
fn known_as(h: &Home, user: &str, names: &HashMap<String, String>, bot: &str) -> Option<String> { if user == h.user { Some(names.get(bot).cloned().unwrap_or_else(|| APP_NAME.into())) } else if user == h.owner { Some("owner".into()) } else { None } }
fn unescaped(t: &str) -> String { t.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&") }
/// Slack's own signs become plain words: `<@U…>` a name, `<#C…|name>` a channel, `<https://…|words>` a link, `&amp;` the sign itself.
pub fn plain(t: &str, name: impl Fn(&str) -> Option<String>) -> String {
    let (mut out, mut rest) = (String::with_capacity(t.len()), t);
    while let Some(i) = rest.find('<') {
        out.push_str(&unescaped(&rest[..i]));
        // (a sign of its own always comes escaped: one that is open to the end is no sign of Slack's)
        let Some(len) = rest[i + 1..].find(['>', '<']).filter(|k| rest.as_bytes()[i + 1 + k] == b'>') else { out.push('<'); rest = &rest[i + 1..]; continue };
        let sign = &rest[i + 1..i + 1 + len];
        rest = &rest[i + len + 2..];
        let (what, label) = sign.split_once('|').map_or((sign, ""), |(w, l)| (w, l));
        let label = unescaped(label);
        match what.as_bytes().first() {
            Some(b'@') => { let who = &what[1..]; out.push('@'); out.push_str(&name(who).or(Some(label.trim_start_matches('@').to_string()).filter(|l| !l.is_empty())).unwrap_or_else(|| who.to_string())); }
            Some(b'#') => { out.push('#'); out.push_str(if label.is_empty() { &what[1..] } else { label.trim_start_matches('#') }); }
            Some(b'!') => out.push_str(&if label.is_empty() { format!("@{}", what[1..].split('^').next().unwrap_or("")) } else { label }),
            _ => {
                let url = unescaped(what);
                let bare = |s: &str| s.trim_start_matches("mailto:").trim_start_matches("tel:").trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_lowercase();
                // (an address he has typed, which Slack has made a link of: his own words)
                if label.is_empty() { out.push_str(url.trim_start_matches("mailto:")); } else if bare(&label) == bare(&url) { out.push_str(&label); } else { out.push_str(&format!("{label} ({url})")); }
            }
        }
    }
    out.push_str(&unescaped(rest));
    out
}
/// The files `l` of message `id`; `from` — whose they are, when he has shared them. What he has recorded is spoken: Slack calls it so, or writes down itself what is said in it; a clip that shows something is a file. One that lies elsewhere — a document of Google's — is its address, unless that stands in the `words` beside it. One that was deleted is none.
/// (Of a file in a channel two organisations share an event has the number alone: it has no name here, until it is asked for — `introduced`.)
fn files_in(l: &Value, id: &str, from: Option<&String>, words: &str) -> Vec<Piece> {
    l.as_array().into_iter().flatten().filter(|f| !matches!(str_at(f, "/mode"), "tombstone" | "hidden_by_limit")).filter_map(|f| {
        let (name, kind) = ([str_at(f, "/name"), str_at(f, "/title")].into_iter().map(str::trim).find(|n| !n.is_empty()).map(|n| one_line(&unescaped(n), 200)), str_at(f, "/mimetype"));
        if f["is_external"] == true || f["mode"] == "external" {
            let url = [str_at(f, "/url_private"), str_at(f, "/permalink")].into_iter().find(|u| u.starts_with("https://") || u.starts_with("http://")).filter(|u| !words.contains(*u))?;
            let t = match name { Some(n) => format!("{n} ({})", unescaped(url)), None => unescaped(url) };
            return Some(match from { Some(from) => Piece::Forwarded { from: from.clone(), text: t }, None => Piece::Own(t) })
        }
        let n = str_at(f, "/id");
        let spoken = f["subtype"] == "slack_audio" || kind.starts_with("audio/") && f["transcription"].is_object() && f["transcription"]["status"] != "none";
        let mime = match kind { k if !spoken || k.starts_with("audio/") => k, k if k.ends_with("/webm") => "audio/webm", _ => "audio/mp4" };
        let s = rows::Sent { message: id.into(), id: n.chars().take(40).collect(), name: name.unwrap_or_else(|| if f["file_access"] == "check_file_info" { String::new() } else { "file".into() }), size: f["size"].as_i64().unwrap_or(0), mime: mime.into(), from: from.cloned(), ..Default::default() };
        Some(if spoken { Piece::Voice(s) } else { Piece::File(s) })
    }).collect()
}
/// Twenty files are one message at most: those beyond, each with why it is not passed.
fn beyond(said: &mut Vec<Piece>) -> Vec<(String, String)> {
    let (mut n, mut out) = (0, vec![]);
    said.retain(|p| match p { Piece::File(f) | Piece::Voice(f) => { n += 1; if n > crate::msgfiles::FILES { out.push((f.name.clone(), text::TOO_MANY.to_string())); } n <= crate::msgfiles::FILES } _ => true });
    out
}

// ---------- hearing: what an envelope asks for ----------

/// A number of Slack's that is no `ts`, as the table of what was handled takes it.
pub(crate) fn number(s: &str) -> i64 { i64::from_str_radix(&crate::bots::content_hash(s.as_bytes())[..15], 16).unwrap_or(0) }
/// What is to be done at once, and is no loss when it is not: words only he sees, under what he has pressed.
struct Whisper { room: String, words: &'static str }

/// The channel of an app, as what comes to it is seen.
struct Heard { ear: String, ch: Channel, names: HashMap<String, String>, day: String, now: i64, /// our clock goes before Slack's by so much, ms
    ahead: i64 }
impl Heard {
    fn new(app: &App, ear: &str, now: i64) -> Option<Heard> {
        let ch = channels::channels(app).into_iter().find(|c| c.kind == KIND && c.talks() && c.ear() == ear)?;
        Some(Heard { ear: ear.into(), names: names(app), day: crate::routines::owner_date(app, now / 1000), ch, now, ahead: ahead(app, now) })
    }
    /// Since when he is heard there, by Slack's clock, in its numbers. (A switch that is still to come was made by a clock that has been put right since.)
    fn since(&self) -> i64 { if self.ch.talk_at <= self.now { (self.ch.talk_at - self.ahead - SKEW) * 1000 } else { 0 } }
    /// Whether that is him: his user, in his workspace.
    fn his(&self, user: &str, team: &str) -> bool { !user.is_empty() && user == self.ch.slack.owner && (team.is_empty() || team == self.ch.slack.team) }
    fn hand<'a>(&'a self, c: &'a Connection) -> Hand<'a> { Hand { c, ch: &self.ch, now: self.now } }
    /// The place `room` is, when it is one of ours: the row of its bot, or of the private messages; a channel of a bot who is no more has none.
    fn here(&self, c: &Connection, room: &str) -> Result<Option<Option<rows::Place>>> {
        if let Some(p) = rows::places(c, "channel = ?1 AND place = ?2", &[&self.ch.id, &room])?.pop() { return Ok(Some(Some(p))) }
        Ok((room == self.ch.slack.dm || !rows::reads(c, "channel = ?1 AND place = ?2 LIMIT 1", &[&self.ch.id, &room])?.is_empty()).then_some(None))
    }
    fn first(&self, c: &Connection, of: &str, n: i64) -> Result<bool> { rows::first_time(c, &format!("{}/{of}", self.ear), n, self.now) }
    fn plain(&self, t: &str, bot: &str) -> String { plain(t, |u| known_as(&self.ch.slack, u, &self.names, bot)) }

    /// What he has shared with message `m`, whose number is `id`: somebody else's words and files, and whose they are; or his own. (A picture Slack draws of an address he has written is none of that — but where he has written nothing.)
    fn shared(&self, m: &Value, id: &str, bot: &str) -> Vec<Piece> {
        let bare = str_at(m, "/text").trim().is_empty();
        m["attachments"].as_array().into_iter().flatten().filter(|a| a["is_share"] == true || bare && a["is_msg_unfurl"] == true).flat_map(|a| {
            let from = (str_at(a, "/author_id") != self.ch.slack.owner).then(|| self.plain([str_at(a, "/author_name"), str_at(a, "/author_subname")].into_iter().find(|n| !n.is_empty()).unwrap_or(""), bot));
            let files = files_in(&a["files"], id, from.as_ref(), str_at(a, "/text"));
            // (of a message that is nothing but a file it says besides that there is nothing to be shown)
            let t = [str_at(a, "/text"), if files.is_empty() { str_at(a, "/fallback") } else { "" }].into_iter().find(|t| !t.trim().is_empty()).map(|t| self.plain(t, bot));
            t.map(|text| match &from { Some(from) => Piece::Forwarded { from: from.clone(), text }, None => Piece::Own(text) }).into_iter().chain(files).collect::<Vec<_>>()
        }).collect()
    }
    /// … it may come behind that message, by a change that is none of his: it is said with it while that waits, or else as a word of its own — once.
    fn shares_later(&self, c: &Connection, room: &str, m: &Value, bot: &str) -> Result<()> {
        let (ts, id) = (str_at(m, "/ts"), id_of(room, str_at(m, "/ts")));
        let Some(us) = micros(ts) else { return Ok(()) };
        let (mut l, at) = (self.shared(m, &id, bot), us / 1000 + self.ahead);
        if l.is_empty() || us < self.since() || self.now - at > SHARE_LATE || !self.first(c, &format!("{room}#shared"), us)? { return Ok(()) }
        let (key, thread) = (format!("sl:{}:{room}:{ts}:shared", self.ch.id), m["thread_ts"].as_str().filter(|t| *t != ts && micros(t).is_some()).map(str::to_string));
        let spot = Spot { place: Some(room.into()), thread: thread.clone() };
        if let Some(mut w) = rows::words(c, "channel = ?1 AND message = ?2 AND state IN ('open', 'asked') ORDER BY id DESC LIMIT 1", &[&self.ch.id, &id])?.pop().filter(|w| w.until != rows::GOES) {
            // (the start of its thread may be on its way still)
            let now = rows::says_nothing(&w.said) && rows::jobs(c, "channel = ?1 AND kind = 'quote' AND json_extract(data, '$.word') = ?2", &[&self.ch.id, &w.id])?.is_empty();
            w.said.append(&mut l);
            self.fits(c, &mut w.said, &key, bot, spot)?;
            c.execute("UPDATE msgr_words SET said = ?2, until = ?3 WHERE id = ?1", params![w.id, serde_json::to_string(&w.said)?, if now { self.now + BREATH } else { w.until }])?;
            return Ok(())
        }
        self.fits(c, &mut l, &key, bot, spot)?;
        rows::say(c, &Word { channel: self.ch.id.clone(), key, message: id, place: Some(room.into()), thread, state: "open".into(), said: l, at: at.min(self.now), until: self.now + BREATH, ..Default::default() }).map(drop)
    }

    /// No more files than are one message: those beyond are named.
    fn fits(&self, c: &Connection, said: &mut Vec<Piece>, key: &str, bot: &str, at: Spot) -> Result<()> {
        let over = beyond(said);
        if over.is_empty() { return Ok(()) }
        self.hand(c).line(format!("no:{key}:more"), bot, at, &text::not_passed(&over), &[])
    }

    /// Message `m` of `room`, by the socket or out of the history: once.
    fn message(&self, c: &Connection, room: &str, m: &Value) -> Result<()> {
        let (h, ts, user, sub) = (&self.ch.slack, str_at(m, "/ts"), str_at(m, "/user"), str_at(m, "/subtype"));
        let Some(us) = micros(ts) else { return Ok(()) };
        if !is_room(room) || by_us(h, m) { return Ok(()) }
        // (what names nobody nobody has said: Slack tells so of a message that something hangs on now, and leaves out the subtype that would say it — `message_replied`)
        if user.is_empty() && m["bot_id"].is_null() { return Ok(()) }
        // (he has gone from the channel of a bot: what the bot says there he would not see)
        if LEFT.contains(&sub) && self.his(user, "") { if self.first(c, room, us)? { c.execute("UPDATE msgr_places SET laid = ?3 WHERE channel = ?1 AND place = ?2 AND bot != ''", params![self.ch.id, room, AWAY])?; } return Ok(()) }
        let said = SAID.contains(&sub);
        // (typed by himself: a program that writes in his name is not him)
        if !self.his(user, str_at(m, "/team")) || !m["bot_id"].is_null() { if (said || sub == "bot_message") && self.first(c, room, us)? { rows::stranger(c, &self.ear, &self.day)?; } return Ok(()) }
        if !said { return Ok(()) }
        // (another channel he has asked the app into is no place of ours, and he is no stranger)
        let Some(here) = self.here(c, room)? else { return Ok(()) };
        let bot = here.as_ref().map(|p| p.bot.clone()).unwrap_or_default();
        let id = id_of(room, ts);
        let own = self.plain(str_at(m, "/text"), &bot);
        // (read once more: he may have changed it, and nobody has heard that)
        if !self.first(c, room, us)? { if m["edited"].is_object() { self.hand(c).edited(&id, sum(&own), &own, None, format!("edit:sl:{}:{id}", self.ch.id))?; } return self.shares_later(c, room, m, &bot) }
        // (he said it while the bot answered nobody: it is for nobody)
        if us < self.since() { return Ok(()) }
        let at = (us / 1000 + self.ahead).min(self.now);
        let thread = m["thread_ts"].as_str().filter(|t| *t != ts && micros(t).is_some()).map(str::to_string);
        let spot = || Spot { place: Some(room.into()), thread: thread.clone() };
        let key = format!("sl:{}:{room}:{ts}", self.ch.id);
        rows::reads_from(c, &self.ch.id, room, "", us - 1, self.now)?;
        if let Some(t) = &thread { let from = rows::reads(c, "channel = ?1 AND place = ?2 AND thread = ''", &[&self.ch.id, &room])?.pop().map_or(us, |r| r.upto.min(us)); rows::reads_from(c, &self.ch.id, room, t, from, self.now)?; }
        let mut said: Vec<Piece> = Vec::new();
        if !own.trim().is_empty() { said.push(Piece::Own(own.clone())); }
        said.extend(files_in(&m["files"], &id, None, str_at(m, "/text")));
        let shared = self.shared(m, &id, &bot);
        if !shared.is_empty() { self.first(c, &format!("{room}#shared"), us)?; said.extend(shared); }
        self.fits(c, &mut said, &key, &bot, spot())?;
        // (nothing is said in it: what he has shared may come a moment behind — `shares_later` —, but not where a file was that is gone)
        let bare = said.is_empty();
        if bare && (sub == "file_share" || m["files"].as_array().is_some_and(|f| !f.is_empty())) { return self.hand(c).line(format!("no:{key}"), &bot, spot(), text::cannot(""), &[]) }
        let mut asks_start = false;
        if let Some(t) = &thread {
            let root = id_of(room, t);
            let start = rows::outs(c, "channel = ?1 AND taken LIKE ?2 ORDER BY id DESC LIMIT 1", &[&self.ch.id, &format!("%\"{root}\"%")])?.pop().and_then(|o| o.body["md"].as_str().or(o.body["text"].as_str()).map(|t| t.trim().chars().take(text::QUOTE_MAX + 1).collect::<String>())).filter(|t| !t.is_empty());
            match start { Some(s) => said.insert(0, Piece::Quote(s)), None => asks_start = true }
            // in his own words, to a question of the bot's that stands there; what he has spoken answers it once it is words (msgfiles.rs `bring`). (With a file, or with somebody else's words, it is a word as any: an answer carries none)
            if let (false, Some(q)) = (bare, rows::asks(c, "channel = ?1 AND message = ?2 AND state = 'open'", &[&self.ch.id, &root])?.pop()) {
                let words = rows::own_words(&said);
                match said.iter_mut().filter(|p| !matches!(p, Piece::Own(_) | Piece::Quote(_))).collect::<Vec<_>>()[..] {
                    [] => return self.hand(c).job(&q.bot, "answer", json!({ "key": q.key, "text": words, "rid": key, "message": id, "place": room, "thread": t, "said": said, "at": at })),
                    [Piece::Voice(ref mut f)] => f.ask = Some(q.key),
                    _ => {}
                }
            }
        }
        let until = self.now + if asks_start { QUOTE_WAIT } else if bare { SHARE_SOON } else { BREATH };
        let w = rows::say(c, &Word { channel: self.ch.id.clone(), key, message: id.clone(), heard: BTreeMap::from([(id, sum(&own))]), place: Some(room.into()), thread, state: "open".into(), said, at, until, ..Default::default() })?;
        if let (Some(w), true) = (w, asks_start) { rows::work(c, &Job { channel: self.ch.id.clone(), kind: "quote".into(), data: json!({ "word": w }), at: self.now, ..Default::default() })?; }
        Ok(())
    }
    /// He has changed a message. One nobody here has heard is heard now, as it is.
    fn edited(&self, c: &Connection, room: &str, m: &Value) -> Result<()> {
        if !self.his(str_at(m, "/user"), "") || !m["bot_id"].is_null() || micros(str_at(m, "/ts")).is_none() { return Ok(()) }
        let bot = self.here(c, room)?.flatten().map(|p| p.bot).unwrap_or_default();
        let id = id_of(room, str_at(m, "/ts"));
        let own = self.plain(str_at(m, "/text"), &bot);
        if self.hand(c).edited(&id, sum(&own), &own, None, format!("edit:sl:{}:{id}", self.ch.id))? { return self.shares_later(c, room, m, &bot) }
        self.message(c, room, m)
    }
    fn event(&self, c: &Connection, e: &Value) -> Result<()> {
        if e["type"] != "message" { return Ok(()) }
        let room = str_at(e, "/channel");
        if e["subtype"] == "message_changed" { self.edited(c, room, &e["message"]) } else { self.message(c, room, e) }
    }
    /// A button of ours was pressed; what is to be said to whoever has pressed it.
    fn press(&self, c: &Connection, p: &Value, id: &str) -> Result<Option<Whisper>> {
        let (room, ts) = ([str_at(p, "/channel/id"), str_at(p, "/container/channel_id")].into_iter().find(|x| is_room(x)).unwrap_or(""), [str_at(p, "/message/ts"), str_at(p, "/container/message_ts")].into_iter().find(|t| micros(t).is_some()).unwrap_or(""));
        if p["type"] != "block_actions" || !self.first(c, "press", number(id))? { return Ok(None) }
        if !self.his(str_at(p, "/user/id"), str_at(p, "/team/id")) { rows::stranger(c, &self.ear, &self.day)?; return Ok(None) }
        let Some(mark) = str_at(p, "/actions/0/value").strip_prefix("m:") else { return Ok(None) };
        if self.here(c, room)?.is_none() { return Ok(None) }
        let thread = p.pointer("/message/thread_ts").and_then(Value::as_str).filter(|t| *t != ts && micros(t).is_some()).map(str::to_string);
        let words = self.hand(c).press(mark, &id_of(room, ts), Spot { place: Some(room.into()), thread }, format!("sl:{}:{mark}", self.ch.id))?;
        // (the message says itself what came of the rest)
        Ok([msghear::DEAD, msghear::GOING].iter().any(|t| t.is(words)).then(|| Whisper { room: room.into(), words }))
    }
    /// `/bot status`: answered in the place it was given in, by a message; where none of ours can stand, by words only he sees.
    fn command(&self, c: &Connection, p: &Value, id: &str) -> Result<Option<&'static str>> {
        if p["command"] != COMMAND || !self.first(c, "command", number(id))? { return Ok(None) }
        if !self.his(str_at(p, "/user_id"), str_at(p, "/team_id")) { rows::stranger(c, &self.ear, &self.day)?; return Ok(None) }
        let says = text::says(KIND);
        let cmd = match str_at(p, "/text").split_whitespace().next().unwrap_or("").to_lowercase().as_str() { "status" => "status", "stop" => "stop", "new" => "new", _ => "help" };
        let room = str_at(p, "/channel_id");
        let Some(here) = self.here(c, room)? else { return Ok(Some(if cmd == "help" { says.help.now() } else { says.elsewhere.now() })) };
        let name = here.as_ref().and_then(|p| self.names.get(&p.bot)).cloned().unwrap_or_default();
        self.hand(c).command(cmd, here.as_ref(), &name, Some(room.to_string()).into(), &format!("sl:{}:cmd:{}", self.ch.id, number(id)), self.now)?;
        Ok(None)
    }
}
/// Envelope `v` is written down — what it asks for, and that it was handled —, all of it or nothing. What goes back with the acknowledgement: words only he sees.
fn envelope(app: &Arc<App>, ear: &str, v: &Value, now: i64) -> Result<Option<&'static str>> {
    let p = &v["payload"];
    // (of another app than the one that listens: nothing of ours)
    if p["api_app_id"].as_str().is_some_and(|a| ear_of(a) != ear) { return Ok(None) }
    let kind = str_at(v, "/type");
    if kind == "events_api" && greeted(app, ear, p) { return Ok(None) }
    let Some(x) = Heard::new(app, ear, now) else { return Ok(None) };
    let id = [str_at(p, "/trigger_id"), str_at(v, "/envelope_id")].into_iter().find(|t| !t.is_empty()).unwrap_or("").to_string();
    let (mut whisper, mut back) = (None, None);
    app.store.tx(|c| {
        match kind {
            "events_api" if str_at(p, "/team_id").is_empty() || p["team_id"] == x.ch.slack.team.as_str() => x.event(c, &p["event"]),
            "interactive" => { whisper = x.press(c, p, &id)?; Ok(()) }
            "slash_commands" => { back = x.command(c, p, &id)?; Ok(()) }
            _ => Ok(()),
        }
    })?;
    msgrun::wake(app);
    // (a stop shows at once)
    app.channels.msgr.live.moved();
    if let Some(w) = whisper { let (app, ch) = (app.clone(), x.ch.clone()); tokio::spawn(async move { let _ = call(&app, &ch, "chat.postEphemeral", Body::Json(json!({ "channel": w.room, "user": ch.slack.owner, "text": w.words })), 20).await; }); }
    Ok(back)
}

// ---------- the connection ----------

type Sock = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
/// A connection: when anything came by it last, since when it is there, whether Slack has greeted us.
struct Line { ws: Sock, heard: Instant, since: Instant, hello: bool }
type Going<T> = Option<Pin<Box<dyn Future<Output = T> + Send>>>;
/// Why nobody lets us hear: a word the page knows, Slack's own, and how long it asks to wait (s).
struct Trouble(&'static str, String, u64);
/// How much of what stands in a channel already is looked at besides what is new (`FEW`, `LAST`, `FAR`): of the last one, since when nobody had listened, by Slack's clock.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Look { #[default]
    Few, Last, Far(i64) }
impl Look { fn at(self) -> usize { match self { Look::Few => FEW, Look::Last => LAST, Look::Far(_) => FAR } } }
/// The channels that are done with, of one round of reading: one that breaks off goes on where it was.
type Round = Arc<Mutex<HashSet<String>>>;
/// What a listener has between two looks: the connection it hears by, the one before it, one that is being opened — not before `open_at`, and anew at `renew` —; what was missed: whether it is being read, when it is to be, how deep; whether nobody had listened before this connection.
#[derive(Default)]
pub struct Ear { line: Option<Line>, old: Option<Line>, opening: Going<Result<Sock, Trouble>>, open_at: i64, renew: i64, reading: Going<Result<i64, No>>, read_at: i64, look: Look, round: Round, gap: bool, read_falls: usize, falls: Falls, /// since when somebody else holds it too, by what `hello` has said
    others: Option<i64>, full: bool, /// since when the last connection has been there; how many in a row were soon gone
    born: i64, brief: usize }
#[cfg(test)]
impl Ear {
    /// Nothing is under way of its own, and there is a connection to hear by. (Another one may be wanted and not have come: it is asked for again at `open_at`.)
    pub fn at_rest(&self, now: i64) -> bool { self.line.as_ref().is_some_and(|l| l.hello) && self.opening.is_none() && self.reading.is_none() && self.read_at > now && (self.renew == 0 || self.renew.max(self.open_at) > now) && !self.full }
    /// What it hears cannot be written down.
    pub fn is_full(&self) -> bool { self.full }
    /// How long it waits before it tries again, s.
    pub fn pause(&self, now: i64) -> i64 { if self.line.is_none() && self.opening.is_none() { (self.open_at - now).max(0) / 1000 } else { 0 } }
}

/// The apps that are to be listened to: where the owner talks with his bots, and one that waits for his code.
fn wanted(app: &App) -> HashSet<String> {
    let mut all: HashSet<String> = channels::channels(app).into_iter().filter(|c| c.kind == KIND && c.talks()).map(|c| c.ear()).collect();
    all.extend(lock(&app.channels.msgr.slack.pending).values().filter(|p| p.waits()).map(|p| ear_of(&p.app)));
    all
}
/// The listeners are what the channels want them to be: one for each app, for an event goes to one of those who hold a connection.
pub fn sync(app: &Arc<App>) {
    #[cfg(test)]
    if app.channels.msgr.by_hand.load(std::sync::atomic::Ordering::SeqCst) { return }
    let want = wanted(app);
    let mut g = lock(&app.channels.msgr.slack.ears);
    g.retain(|ear, h| { let keep = want.contains(ear) && !h.is_finished(); if !keep { h.abort(); } keep });
    for ear in want { if !g.contains_key(&ear) { let (a, e) = (app.clone(), ear.clone()); g.insert(ear, tokio::spawn(async move { listen(a, e).await })); } }
}
/// … that of `ear` begins anew: with other keys, and without the pause it was in.
fn anew(app: &Arc<App>, ear: &str) { if let Some(h) = lock(&app.channels.msgr.slack.ears).remove(ear) { h.abort(); } sync(app); }
async fn listen(app: Arc<App>, ear: String) {
    let _one = app.channels.msgr.ear(&ear).lock_owned().await;
    let mut e = Ear::default();
    while once(&app, &ear, &mut e, msgrun::now_ms(), Duration::from_secs(5)).await {}
}

/// An address to connect to is asked for, and the connection opened.
async fn open(app: Arc<App>, ear: String) -> Result<Sock, Trouble> {
    let held = lock(&app.channels.msgr.slack.pending).values_mut().find(|p| p.waits() && ear_of(&p.app) == ear).map(|p| (p.app_token.clone(), p.address.take().filter(|a| a.1.elapsed() < Duration::from_secs(20)).map(|a| a.0)));
    let (token, fresh) = match held {
        Some(t) => t,
        None => { let Some(ch) = channels::channels(&app).into_iter().find(|c| c.kind == KIND && c.ear() == ear) else { return Err(Trouble("core", String::new(), 0)) }; match key(&app, &ch.id, "app").await { Ok(t) => (t, None), Err(No::Never(..)) => return Err(Trouble("revoked", "app".into(), 0)), Err(_) => return Err(Trouble("core", String::new(), 0)) } }
    };
    #[cfg(test)]
    let _asks = msgrun::Asks::new(&app.channels.msgr);
    let url = match fresh { Some(u) => u, None => address(&app, &token).await? };
    let config = WebSocketConfig::default().max_message_size(Some(FRAME_MAX)).max_frame_size(Some(FRAME_MAX));
    // (the address has a ticket in it: no word of an error of its own is told)
    match tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async_with_config(url, Some(config), false)).await { Ok(Ok((s, _))) => Ok(s), _ => Err(Trouble("network", String::new(), 0)) }
}
/// `apps.connections.open` by the key of the app.
async fn address(app: &App, token: &str) -> Result<String, Trouble> {
    let v = match ask(app, token, "apps.connections.open", &Body::Form(vec![]), 20).await {
        Ok(v) => v,
        Err(Bad::Key(_)) => return Err(Trouble("revoked", "app".into(), 0)),
        Err(Bad::Scope(_)) => return Err(Trouble("scope", "connections:write".into(), 0)),
        Err(Bad::No(No::Later(Some(s), _))) => return Err(Trouble("slack", "ratelimited".into(), s)),
        Err(Bad::No(No::Never(_, w))) => return Err(if SWITCHED_OFF.contains(&w.as_str()) { Trouble("off", String::new(), 0) } else { Trouble("slack", w, 0) }),
        Err(Bad::No(No::Place(w))) => return Err(Trouble("slack", w, 0)),
        Err(Bad::No(No::Later(None, _) | No::Unheard(_))) => return Err(Trouble("network", String::new(), 0)),
    };
    let url = str_at(&v, "/url").to_string();
    if of_slack(app, &url, "wss") { Ok(url) } else { Err(Trouble("slack", said!("the connection address is not Slack's own").into(), 0)) }
}

/// What a frame was, for the connection it came by.
enum Was { Nothing, Hello(i64), /// a new one is wanted; none will be given
    Leave, Off, Gone, /// it could not be written down: not acknowledged, so it comes again, or is read
    Full }
async fn frame(app: &Arc<App>, ear: &str, l: &mut Line, m: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>, now: i64) -> Was {
    l.heard = Instant::now();
    let t = match m { Some(Ok(Message::Text(t))) => t, Some(Ok(Message::Close(_)) | Err(_)) | None => return Was::Gone, Some(Ok(_)) => return Was::Nothing };
    let Ok(v) = serde_json::from_str::<Value>(&t) else { return Was::Nothing };
    match str_at(&v, "/type") {
        "hello" => { l.hello = true; return Was::Hello(v["num_connections"].as_i64().unwrap_or(1)) }
        "disconnect" => return if SWITCHED_OFF.contains(&str_at(&v, "/reason")) { Was::Off } else { Was::Leave },
        _ => {}
    }
    let Some(id) = v["envelope_id"].as_str().filter(|i| i.len() <= 200) else { return Was::Nothing };
    let mut back = json!({ "envelope_id": id });
    match envelope(app, ear, &v, now) {
        Ok(words) => if let Some(w) = words.filter(|_| v["accepts_response_payload"] == true) { back["payload"] = json!({ "response_type": "ephemeral", "text": w }); },
        Err(e) => { tracing::warn!("{ear}: not recorded: {e:#}"); return Was::Full }
    }
    match tokio::time::timeout(Duration::from_secs(5), l.ws.send(Message::Text(back.to_string().into()))).await { Ok(Ok(())) => Was::Nothing, _ => Was::Gone }
}
async fn next(l: &mut Option<Line>) -> Option<Result<Message, tokio_tungstenite::tungstenite::Error>> { match l { Some(l) => l.ws.next().await, None => std::future::pending().await } }
async fn done<T>(g: &mut Going<T>) -> T { match g { Some(g) => { let r = g.await; r } None => std::future::pending().await } }

/// For `wait` the app is listened to: whatever comes is written down and acknowledged, a new connection is opened when there is none or Slack wants one, and what was missed is read. False — no channel wants it any more.
pub async fn once(app: &Arc<App>, ear: &str, e: &mut Ear, now: i64, wait: Duration) -> bool {
    if !wanted(app).contains(ear) { return false }
    let from = Instant::now();
    let until = from + wait;
    loop {
        let now = now + from.elapsed().as_millis() as i64;
        if e.line.as_ref().is_some_and(|l| l.heard.elapsed() >= SILENT || !l.hello && l.since.elapsed() >= HELLO) { e.line = None; fell(app, ear, e, Trouble("network", String::new(), 0), now); }
        if e.old.as_ref().is_some_and(|l| l.since.elapsed() >= LEAVES) { e.old = None; }
        if e.opening.is_none() && now >= e.open_at && (e.line.is_none() || e.renew != 0 && now >= e.renew) { e.renew = 0; e.opening = Some(Box::pin(open(app.clone(), ear.to_string()))); }
        if e.reading.is_none() && now >= e.read_at && e.line.as_ref().is_some_and(|l| l.hello) { e.reading = Some(Box::pin(missed(app.clone(), ear.to_string(), e.look, e.round.clone(), now))); }
        let was = tokio::select! {
            m = next(&mut e.line) => match e.line.as_mut() { Some(l) => (true, frame(app, ear, l, m, now).await), None => continue },
            m = next(&mut e.old) => match e.old.as_mut() { Some(l) => (false, frame(app, ear, l, m, now).await), None => continue },
            r = done(&mut e.opening) => {
                e.opening = None;
                match r {
                    Ok(ws) => { let at = Instant::now(); let new = Line { ws, heard: at, since: at, hello: false }; e.renew = 0; if let Some(mut l) = e.line.replace(new) { l.since = at; e.old = Some(l); } }
                    // (the one that is there is heard meanwhile)
                    Err(t) => { if e.line.is_some() { e.renew = now; } fell(app, ear, e, t, now); }
                }
                continue
            }
            r = done(&mut e.reading) => { e.reading = None; read_out(app, ear, e, r, now); continue }
            _ = tokio::time::sleep_until(until.min(Instant::now() + Duration::from_millis(ms(1_000) as u64))) => { if Instant::now() >= until { return true } continue }
        };
        match was {
            (_, Was::Nothing) => {}
            (true, Was::Hello(n)) => greeting(app, ear, e, n, now),
            (true, Was::Leave) => { e.renew = now; e.open_at = 0; }
            (_, Was::Off) => { (e.line, e.old) = (None, None); fell(app, ear, e, Trouble("off", String::new(), 0), now); }
            (true, Was::Gone) => { e.line = None; fell(app, ear, e, Trouble("network", String::new(), 0), now); }
            (false, Was::Gone) => e.old = None,
            // (it is read again out of the history once the store writes)
            (_, Was::Full) => { e.full = true; if e.look == Look::Few { e.look = Look::Last; } e.read_at = now + 5_000; fell(app, ear, e, Trouble("store", String::new(), 0), now); }
            (false, _) => {}
        }
    }
}
fn fell(app: &App, ear: &str, e: &mut Ear, t: Trouble, now: i64) {
    let mut wait = e.falls.fell(app, ear, t.0, &t.1, t.2, now).as_millis() as i64;
    // (greeted and thrown out at once, again and again: Slack gives an address no oftener than once a minute or so)
    e.brief = if now - e.born < BRIEF { e.brief + 1 } else { 0 };
    if e.brief > 1 { wait = wait.max(1000 * PAUSES[(e.brief - 2).min(PAUSES.len() - 1)] as i64); }
    e.open_at = now + wait;
}
/// Slack has greeted us by a new connection: what was missed is read, and what he says meanwhile waits for that. `n` — how many hold one.
fn greeting(app: &App, ear: &str, e: &mut Ear, n: i64, now: i64) {
    // (of a deep look that was broken off the rest is lost with it: it begins anew from where that one did)
    (e.look, e.read_at, e.read_falls, e.reading, e.born, e.round) = (Look::Last, now, 0, None, now, Round::default());
    // (one that takes the place of another has missed nothing: nobody waits for the reading behind it)
    if e.old.is_none() { e.gap = true; mark_read(app, ear, false, now); }
    if n <= 1 + e.old.is_some() as i64 { e.others = None; if !e.full { e.falls.heard(app, ear, now); } return }
    // (one that broke a moment ago is counted still)
    let since = *e.others.get_or_insert(now);
    if now - since >= ASK_AGAIN { note(app, ear, Some(("taken", "")), since); e.renew = now + STILL_THERE; } else { if !e.full { e.falls.heard(app, ear, now); } e.renew = since + ASK_AGAIN; }
}
/// Another program takes a part of what comes: what it has taken is read sooner.
fn read_out(app: &App, ear: &str, e: &mut Ear, r: Result<i64, No>, now: i64) {
    match r {
        Ok(from) => {
            (e.read_falls, e.round) = (0, Round::default());
            (e.look, e.read_at) = if std::mem::take(&mut e.gap) { (Look::Far(from), now + FAR_LATER) } else { (Look::Few, now + if e.others.is_some() { ASK_AGAIN } else { READ_EVERY }) };
            if std::mem::take(&mut e.full) { e.falls.heard(app, ear, now); }
            mark_read(app, ear, true, now);
        }
        Err(no) => {
            tracing::warn!("{ear}: what was missed has not been read: {}", no.words());
            // (what could not be written down cannot be yet)
            if e.full { fell(app, ear, e, Trouble("store", String::new(), 0), now); }
            let after = match no { No::Later(Some(s), _) => (s as i64).clamp(1, 900) * 1000, _ => 0 };
            e.read_at = now + after.max(1000 * PAUSES[e.read_falls.min(PAUSES.len() - 1)] as i64);
            e.read_falls += 1;
        }
    }
}
fn mark_read(app: &App, ear: &str, is: bool, now: i64) { for ch in channels::channels(app).iter().filter(|c| c.kind == KIND && c.ear() == ear) { lock(&app.channels.msgr.slack.read).insert(ch.id.clone(), (is, now)); } msgrun::wake(app); }
/// Whether what was missed in `ch` is to be read yet — a service that has just begun has read nothing —: what was said is not whole, and goes to nobody for a while.
pub fn behind(app: &App, ch: &Channel, now: i64) -> bool { ch.kind == KIND && { let mut g = lock(&app.channels.msgr.slack.read); let (is, since) = *g.entry(ch.id.clone()).or_insert((false, now)); !is && now - since < BEHIND } }

/// What was said while nobody listened, or was lost on its way here: every place where a bot has his channel, the private messages, the threads he has spoken in, and any with something new under a message that is looked at besides; for a while the channels of bots who are no more. From where, at the earliest, by Slack's clock.
async fn missed(app: Arc<App>, ear: String, look: Look, round: Round, now: i64) -> Result<i64, No> {
    let store = |e: anyhow::Error| No::Later(None, format!("{e:#}"));
    let Some(x) = Heard::new(&app, &ear, now) else { return Ok(0) };
    let (reads, places) = app.store.read(|c| Ok((rows::reads(c, "channel = ?1 ORDER BY place, thread", &[&x.ch.id])?, rows::places(c, "channel = ?1 AND place IS NOT NULL", &[&x.ch.id])?))).map_err(store)?;
    let (mut bad, mut from, mut asked) = (None, (now - x.ahead) * 1000, 0);
    for r in reads.iter().filter(|r| r.thread.is_empty() && (now - r.said < FORMER || places.iter().any(|p| p.place.as_deref() == Some(&r.place)))) {
        from = from.min(r.upto);
        if lock(&round).contains(&r.place) { continue }
        match missed_in(&app, &x, r, &reads, look, &mut asked).await {
            Ok(()) => { lock(&round).insert(r.place.clone()); }
            // (deleted there, or the app was put out: another one is made, once — but for a message of ours nobody has answered for, which is looked for in this one)
            Err(No::Place(_)) => {
                let _ = app.store.tx(|c| match places.iter().find(|p| p.place.as_deref() == Some(&r.place)) {
                    Some(p) if p.answers => if rows::outs(c, "channel = ?1 AND flying IS NOT NULL LIMIT 1", &[&x.ch.id])?.is_empty() { rows::lost(c, &x.ch.id, &p.bot, &r.place).map(drop) } else { Ok(()) },
                    Some(_) => Ok(()),
                    None => { c.execute("DELETE FROM msgr_history WHERE channel = ?1 AND place = ?2", params![x.ch.id, r.place])?; Ok(()) }
                });
                msgrun::wake(&app);
            }
            Err(no @ No::Never(..)) => bad = Some(no),
            Err(no) => return Err(no),
        }
    }
    match bad { Some(no) => Err(no), None => Ok(from) }
}
/// … in one of them; `asked` — for how many threads Slack has been asked in this round.
async fn missed_in(app: &Arc<App>, x: &Heard, r: &Read, reads: &[Read], look: Look, asked: &mut usize) -> Result<(), No> {
    let store = |e: anyhow::Error| No::Later(None, format!("{e:#}"));
    let from = |upto: i64| upto.max(x.since());
    let since = from(r.upto);
    let all = read(app, &x.ch, &r.place, None, since, look.at(), true).await?;
    // (when all that is new has been read already, and an old thread is looked for: since when nobody had listened, and for a day)
    let day = (x.now - x.ahead) * 1000 - LATELY;
    let begun = match look { Look::Few => since, Look::Last => from(r.upto.min(day)), Look::Far(at) => from(at.min(r.upto).min(day)) };
    // the threads he may have said something in: those he has spoken in lately, and any with an answer that is new
    let mut threads: BTreeMap<String, i64> = reads.iter().filter(|t| t.place == r.place && !t.thread.is_empty() && x.now - t.said < THREAD).map(|t| (t.thread.clone(), t.upto)).collect();
    for m in &all {
        let (ts, last) = (str_at(m, "/ts"), micros(str_at(m, "/latest_reply")));
        if micros(ts).is_none() { continue }
        match (threads.get(ts), last) {
            (None, Some(l)) if l > begun => { threads.insert(ts.into(), begun); }
            // (nothing new there, as Slack says: that is taken on trust while the line has not broken)
            (Some(upto), Some(l)) if look == Look::Few && l <= *upto => { threads.remove(ts); }
            _ => {}
        }
    }
    let mut said: Vec<Value> = all.into_iter().filter(|m| micros(str_at(m, "/ts")).is_some_and(|t| t > since)).collect();
    let mut upto: Vec<(Read, i64)> = vec![(r.clone(), newest(&said))];
    for (t, was) in threads {
        *asked += 1;
        if *asked > AT_ONCE { tokio::time::sleep(FAR_PACE).await; }
        let l = match read(app, &x.ch, &r.place, Some(&t), from(was), 0, true).await { Ok(l) => l, Err(e) if is_said(&e, &NO_THREAD) => continue, Err(e) => return Err(e) };
        let l: Vec<Value> = l.into_iter().filter(|m| m["ts"] != t.as_str() && micros(str_at(m, "/ts")).is_some_and(|t| t > from(was))).collect();
        upto.push((Read { channel: r.channel.clone(), place: r.place.clone(), thread: t, ..Default::default() }, newest(&l)));
        said.extend(l);
    }
    said.sort_by_key(|m| micros(str_at(m, "/ts")).unwrap_or(0));
    for m in &said { app.store.tx(|c| x.message(c, &r.place, m)).map_err(store)?; }
    // (of the last two minutes something may come behind what is there already: they are read once more)
    app.store.tx(|c| { for (r, n) in &upto { if *n > 0 { rows::read_upto(c, r, (*n).min((x.now - x.ahead) * 1000 - OVERLAP))?; } } Ok(()) }).map_err(store)
}
fn newest(l: &[Value]) -> i64 { l.iter().filter_map(|m| micros(str_at(m, "/ts"))).max().unwrap_or(0) }

// ---------- the notices ----------

/// Notice `m` of channel `ch`, set in Slack's marks already (`both`), its files behind it: into the channel of the bot it is about, or into the private messages with him. One that was tried before, and may have gone, is looked for by its key first.
pub async fn notice(app: &App, ch: &Channel, m: &channels::Msg, both: &[(String, String)], done: &mut u32, saved: &(dyn Fn(u32) + Sync)) -> Result<(), Fail> {
    let to = |no: No| match no { No::Later(after, w) => Fail::Retry(after, w), No::Unheard(w) | No::Place(w) => Fail::Retry(None, w), no @ No::Never(..) => Fail::Fatal(no.words()) };
    let mut place = if m.bot.is_empty() || !ch.talks() { None } else { app.store.read(|c| rows::place(c, &ch.id, &m.bot)).ok().flatten().filter(|p| !unready(p)).and_then(|p| p.place) };
    let line = app.channels.msgr.line(&ch.at());
    let mut tried = m.tried && !m.job.is_empty();
    // (the file that has gone up, by its place: nobody waits for that — `msgpost::carry`)
    let mut up: Option<(u32, String)> = None;
    while *done < (both.len() + m.files.len()) as u32 {
        let i = *done;
        let one = line.lock().await;
        // (one of ours alone may be in doubt)
        msgpost::settle(app, ch, &ch.at(), Some(place.as_deref().unwrap_or(&ch.slack.dm)), msgrun::now_ms()).await.map_err(to)?;
        let key = format!("{}/n:{}/{i}", ch.id, m.job);
        let file = m.files.get((i as usize).wrapping_sub(both.len()));
        let part = match file { Some(f) => Part::File { name: f.name.clone(), text: String::new() }, None => Part::Set { html: both[i as usize].0.clone(), plain: String::new() } };
        let now = theirs(app, msgrun::now_ms());
        let at = To { place: place.as_deref(), bot: if place.is_some() { &m.bot } else { "" }, key: &key, calls: i == 0 && m.event == "waiting", ..Default::default() };
        // (it cannot have gone before it was in the queue: a file is known by its name alone, and a report has one of that name every hour)
        let floor = now - (msgrun::now_ms() - m.since * 1000).clamp(0, NOTICE_BACK);
        let r = if std::mem::take(&mut tried) && landed(app, ch, &at, &Doubt { floor, now, part: Some(&part) }).await.map_err(to)?.is_some() { Ok(()) } else {
            match file {
                Some(f) => match up.take().filter(|u| u.0 == i) {
                    Some((_, id)) => shown(app, ch, at.place.unwrap_or(&ch.slack.dm), None, &id, &f.name, "").await,
                    None => { drop(one); let data = channels::file_bytes(f).await?; up = Some((i, carried(app, ch, &f.name, Up::Bytes(data)).await.map_err(to)?)); continue }
                },
                None => send(app, ch, &at, &part, &Value::Null).await.map(drop),
            }
        };
        match r {
            Ok(()) => { *done += 1; saved(*done); }
            // (the channel of the bot is gone: it is made anew, once, or the notice stands among the others)
            Err(No::Place(_)) if place.is_some() => {
                let was = place.take().unwrap_or_default();
                let anew = app.store.tx(|c| rows::lost(c, &ch.id, &m.bot, &was)).unwrap_or(false);
                msgrun::wake(app);
                if anew { return Err(Fail::Retry(None, said!("the bot's channel was deleted in Slack, making it anew").into())) }
            }
            Err(no) => return Err(to(no)),
        }
    }
    Ok(())
}
/// A notice that was tried is looked for as far back as it may be tried: nobody has written down when it went, and the server may have been down since.
const NOTICE_BACK: i64 = 1000 * channels::STALE_SECS;

// ---------- an app of before ----------

const KV_FORMER: &str = "notify.slack_former";
/// So many of them are remembered.
const FORMERS: usize = 20;
/// An app of his whose card he has deleted: where its bots have answered is kept (msgrows.rs `keeps_rooms`), should it be connected again. `seen` — he knows what has become of those channels.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Former { home: Home, #[serde(default)] seen: bool }
fn formers(app: &App) -> Vec<Former> { app.store.get_kv(KV_FORMER).ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default() }
/// … how the app and his private messages with it are called in the tables (`Channel::at`).
pub fn at_of(h: &Home) -> String { format!("{}/{}", ear_of(&h.app), h.dm) }
/// The card of `c` is about to go.
pub fn parted(app: &App, c: &Channel) -> Result<()> {
    app.store.tx(|x| rows::keeps_rooms(x, &c.id, &at_of(&c.slack)))?;
    let mut all = formers(app);
    all.retain(|f| f.home.app != c.slack.app);
    all.push(Former { home: c.slack.clone(), seen: false });
    let over = all.len().saturating_sub(FORMERS);
    app.store.put_kv(KV_FORMER, &json!(all[over..]))
}
/// The channels of his bots that another app of his has made in the same workspace of Slack, and where nobody hears him any more: an app that was deleted there and made anew is another one, and enters none of them. With the name of that app's card, while it stands here with keys Slack takes no more. None — there are none, or he knows.
pub fn former(app: &App, c: &Channel) -> Option<(Vec<String>, Option<String>)> {
    let named = |x: &Connection, at: &str| -> Result<Vec<String>> { Ok(rows::places(x, "channel = ?1 AND bot != '' AND place IS NOT NULL AND name != '' ORDER BY at, bot", &[&at])?.into_iter().map(|p| p.name).collect()) };
    let (all, gone) = (channels::channels(app), formers(app));
    app.store.read(|x| {
        let (mut rooms, mut card) = (vec![], None);
        for o in all.iter().filter(|o| o.kind == KIND && o.id != c.id && o.slack.team == c.slack.team) {
            let mut dead = false;
            for e in [web_of(&o.ear()), o.ear()] { dead |= rows::trouble(x, &e)?.is_some_and(|t| t.0 == "revoked"); }
            if dead { let l = named(x, &o.id)?; if !l.is_empty() { card = Some(o.name.clone()); rooms.extend(l); } }
        }
        for f in gone.iter().filter(|f| !f.seen && f.home.team == c.slack.team && !all.iter().any(|o| o.slack.app == f.home.app)) { rooms.extend(named(x, &at_of(&f.home))?); }
        Ok((!rooms.is_empty()).then_some((rooms, card)))
    }).ok().flatten()
}
#[derive(Deserialize)]
pub struct Seen { pub channel: String }
/// `POST /agents/api/notify/slack/former {channel}`: he knows what the card of that channel says of the former ones. The card comes back.
pub async fn former_seen(Of(app): Of<Arc<App>>, Json(b): Json<Seen>) -> R {
    let c = channels::channels_strict(&app)?.into_iter().find(|c| c.id == b.channel && c.kind == KIND).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, said!("channel not found").into()))?;
    let mut all = formers(&app);
    for f in all.iter_mut().filter(|f| f.home.team == c.slack.team) { f.seen = true; }
    app.store.put_kv(KV_FORMER, &json!(all))?;
    Ok(Json(channels::public(&app, &c, &channels::bindings_strict(&app)?)))
}

// ---------- the app is connected: the manifest, the keys, the code ----------

const HANDSHAKE_MS: i64 = 15 * 60_000;
/// An app that is being connected: what it is, both keys, the code he is to send to it and who has; the address the check of its key has brought: Slack gives them one a minute or so.
struct Pending { team: String, name: String, home: Home, token: String, app: String, app_token: String, code: String, came: Option<String>, at: i64, trouble: Option<String>, address: Option<(String, Instant)> }
impl Pending { fn fresh(&self) -> bool { msgrun::now_ms() - self.at < HANDSHAKE_MS } fn waits(&self) -> bool { !self.app_token.is_empty() && self.fresh() } }

/// Tests: every form has been open so much longer.
#[cfg(test)]
pub fn waited_for_tests(app: &App, ms: i64) { for p in lock(&app.channels.msgr.slack.pending).values_mut() { p.at -= ms; } }
/// The app he makes: what it is called, what it hears and what it may do. No address anywhere: nothing of ours is open to the world.
pub fn manifest() -> Value {
    json!({
        "display_information": { "name": APP_NAME.now(), "description": t!("Talk with your AgentVerse OS bots"), "background_color": "#2b2d42" },
        "features": {
            "app_home": { "home_tab_enabled": false, "messages_tab_enabled": true, "messages_tab_read_only_enabled": false },
            "bot_user": { "display_name": APP_USER, "always_online": true },
            "slash_commands": [{ "command": COMMAND, "description": t!("See what the bot is doing, stop it, start the chat anew"), "usage_hint": "status | stop | new | help", "should_escape": false }],
        },
        "oauth_config": { "scopes": { "bot": SCOPES } },
        "settings": { "event_subscriptions": { "bot_events": EVENTS }, "interactivity": { "is_enabled": true }, "org_deploy_enabled": false, "socket_mode_enabled": true, "token_rotation_enabled": false },
    })
}
fn link() -> String { reqwest::Url::parse_with_params(APPS, &[("new_app", "1"), ("manifest_json", &manifest().to_string())]).map(|u| u.to_string().replace('+', "%20")).unwrap_or_default() }
/// The page of the app, where its keys and rights are.
pub fn page_of(app: &str) -> String { if is_id(app, b"A") { format!("{APPS}/{app}") } else { APPS.into() } }

type R = Result<Json<Value>, ApiError>;
fn bad(w: impl Into<crate::i18n::Said>) -> ApiError { ApiError(StatusCode::BAD_REQUEST, w.into()) }
/// (the page begins the form anew)
fn stale() -> ApiError { ApiError(StatusCode::GONE, said!("the connection has expired: paste the bot key again").into()) }
/// `GET /agents/api/notify/slack/app`: the link that makes the app, everything filled in.
pub async fn made_by() -> Json<Value> { Json(json!({ "link": link(), "name": APP_NAME.now() })) }

/// Whose key of a bot it is.
async fn who(app: &App, token: &str) -> Result<(Home, String, String), ApiError> {
    if !token.starts_with("xoxb-") || token.len() < 20 { return Err(bad(said!("a Slack bot key is needed: it begins with xoxb-"))) }
    let v = ask(app, token, "auth.test", &Body::Form(vec![]), 20).await.map_err(|e| bad(match e { Bad::Key(w) => said!("Slack did not accept this key ({w})"), e => said!("Slack did not answer the check: {}", e.plain().words()) }))?;
    let h = Home { team: str_at(&v, "/team_id").into(), user: str_at(&v, "/user_id").into(), bot: str_at(&v, "/bot_id").into(), ..Default::default() };
    if !is_id(&h.team, b"TE") || !is_id(&h.user, b"UW") { return Err(bad(said!("Slack did not say whose key this is"))) }
    if h.bot.is_empty() { return Err(bad(said!("this is not a bot key: take the “Bot User OAuth Token”"))) }
    // (what the key may do Slack says beside its answer; where it does not, the first refusal says it)
    let there: HashSet<&str> = str_at(&v, "/rights").split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let lacks: Vec<&str> = SCOPES.into_iter().filter(|s| !there.is_empty() && !there.contains(s)).collect();
    if !lacks.is_empty() { return Err(bad(said!("The app lacks permissions: {}. Create it with the link from the first step, or add the permissions on its page and install it again", lacks.join(", ")))) }
    Ok((h, one_line(str_at(&v, "/team"), 60), one_line(str_at(&v, "/user"), 60)))
}
/// … and which app a key of an app is of: Slack writes it into the key, and into the address it gives for it.
async fn which(app: &App, token: &str) -> Result<(String, String), ApiError> {
    if !token.starts_with("xapp-") || token.len() < 20 { return Err(bad(said!("a Slack app key is needed: it begins with xapp-"))) }
    let url = address(app, token).await.map_err(|t| bad(match (t.0, t.1.as_str()) { ("revoked", _) => said!("Slack did not accept this key").into(), ("scope", s) => said!("the key lacks the permission {s}: make a new one and add it there"), ("off", _) => said!("Socket Mode is off in the app").into(), ("network", _) => said!("Slack did not answer the check").into(),
        // (that says nothing of the key)
        (_, w) if SLOWER.contains(&w) => said!("Slack asks to wait {} s: it lets such a key be checked about once a minute. The key need not be changed, press again later", t.2.max(1)), (_, w) => said!("Slack did not accept the key: {w}") }))?;
    let named = reqwest::Url::parse(&url).ok().and_then(|u| u.query_pairs().find(|(k, _)| k == "app_id").map(|(_, v)| v.to_string()));
    [token.split('-').nth(2).map(str::to_string), named].into_iter().flatten().find(|a| is_id(a, b"A")).map(|a| (a, url)).ok_or_else(|| bad(said!("the key does not show which app it belongs to")))
}
#[derive(Deserialize)]
pub struct Begin { #[serde(default)] pub token: String, #[serde(default)] pub app_token: String, #[serde(default)] pub pending: String }
/// `POST /agents/api/notify/slack/begin`: the keys, each checked at once — `{token}` first, which begins it, then `{pending, app_token}`, which gives the code he is to send to the app in its private messages.
pub async fn begin(Of(app): Of<Arc<App>>, Json(b): Json<Begin>) -> R {
    let all = channels::channels_strict(&app)?;
    let busy = |c: &Channel| ApiError(StatusCode::CONFLICT, said!("This app is already connected: channel “{}”. Its keys are changed on the card of that channel", c.name).into());
    if b.pending.is_empty() {
        let token = b.token.trim();
        let (home, team, name) = who(&app, token).await?;
        if let Some(c) = all.iter().find(|c| c.kind == KIND && c.slack.team == home.team && c.slack.user == home.user) { return Err(busy(c)) }
        let id = channels::new_id("sl");
        lock(&app.channels.msgr.slack.pending).retain(|_, p| p.fresh());
        lock(&app.channels.msgr.slack.pending).insert(id.clone(), Pending { team: team.clone(), name, home, token: token.into(), app: String::new(), app_token: String::new(), code: String::new(), came: None, at: msgrun::now_ms(), trouble: None, address: None });
        return Ok(Json(json!({ "pending": id, "team": team })))
    }
    if !lock(&app.channels.msgr.slack.pending).get(&b.pending).is_some_and(Pending::fresh) { return Err(stale()) }
    let token = b.app_token.trim();
    let (of, address) = which(&app, token).await?;
    if let Some(c) = all.iter().find(|c| c.kind == KIND && c.slack.app == of) { return Err(busy(c)) }
    let v = {
        let mut g = lock(&app.channels.msgr.slack.pending);
        // (one app is connected once at a time: the form that was opened before is over)
        g.retain(|id, p| *id == b.pending || p.app != of);
        let p = g.get_mut(&b.pending).ok_or_else(stale)?;
        (p.app, p.app_token, p.code, p.at, p.address) = (of.clone(), token.into(), channels::new_code(), msgrun::now_ms(), Some((address, Instant::now())));
        p.home.app = of.clone();
        json!({ "pending": b.pending, "team": p.team, "code": p.code, "open": format!("{REDIRECT}?app={of}&team={}", p.home.team), "page": page_of(&of) })
    };
    anew(&app, &ear_of(&of));
    Ok(Json(v))
}
#[derive(Deserialize)]
pub struct Find { pub pending: String }
/// `POST /agents/api/notify/slack/find`: whether the code has come; what stands in its way.
pub async fn find(Of(app): Of<Arc<App>>, Json(b): Json<Find>) -> R {
    let (found, trouble, ear) = { let g = lock(&app.channels.msgr.slack.pending); let p = g.get(&b.pending).filter(|p| p.fresh()).ok_or_else(stale)?; (p.came.is_some(), p.trouble.clone(), ear_of(&p.app)) };
    let silent = app.store.read(|c| rows::trouble(c, &ear)).ok().flatten();
    Ok(Json(json!({ "found": found, "error": trouble, "silent": silent.map(|(code, words, since)| json!({ "why": code, "words": words, "since": since })) })))
}
/// A message to an app that is being connected is the code he was given, and nothing else: whoever has sent it is the owner. (Whoever sends it first: he alone sees it.)
fn greeted(app: &Arc<App>, ear: &str, p: &Value) -> bool {
    let (e, team) = (&p["event"], str_at(p, "/team_id"));
    let (user, room, ts) = (str_at(e, "/user"), str_at(e, "/channel"), str_at(e, "/ts"));
    if e["type"] != "message" || !e["bot_id"].is_null() || !str_at(e, "/subtype").is_empty() || !is_id(room, b"D") || !is_id(user, b"UW") || micros(ts).is_none() { return false }
    let said = str_at(e, "/text").trim().trim_matches(['*', '_', '`', '~']).to_uppercase();
    let mut hit = None;
    {
        let mut g = lock(&app.channels.msgr.slack.pending);
        let Some(p2) = g.values_mut().find(|p| p.waits() && ear_of(&p.app) == ear && p.came.is_none() && p.code == said) else { return false };
        // (two keys of two apps: what the one hears the other cannot answer)
        let by = str_at(p, "/authorizations/0/user_id");
        if !team.is_empty() && team != p2.home.team || !by.is_empty() && by != p2.home.user { p2.trouble = Some(t!("The keys belong to different Slack apps: take both from the page of the same one").into()); }
        else { (p2.home.owner, p2.home.dm, p2.came, p2.trouble) = (user.into(), room.into(), Some(ts.into()), None); hit = Some((p2.token.clone(), room.to_string())); }
    }
    app.hub.notify_changed();
    if let Some((token, room)) = hit { let app = app.clone(); tokio::spawn(async move { for _ in 0..3 { match ask(&app, &token, "chat.postMessage", &Body::Json(json!({ "channel": room, "text": text::ROOMS.found.now() })), 20).await { Err(Bad::No(No::Later(..))) => tokio::time::sleep(Duration::from_millis(if cfg!(test) { 15 } else { 3_000 })).await, _ => return } } }); }
    true
}
/// The channel a finished handshake makes (channels.rs `create`): what it is, its two keys, and the message that was the code — no word of his. The handshake stays until that channel is there (`made_of`): a core that does not take the keys at that moment spends none of his four steps.
pub fn finished(app: &App, pending: &str, c: &mut Channel) -> Result<([(&'static str, String); 2], String), ApiError> {
    let g = lock(&app.channels.msgr.slack.pending);
    let p = g.get(pending).filter(|p| p.fresh()).ok_or_else(stale)?;
    let Some(ts) = p.came.clone() else { return Err(bad(said!("the code has not come yet: send it to the app in Slack private messages"))) };
    if channels::channels_strict(app)?.iter().any(|x| x.kind == KIND && x.slack.app == p.app) { return Err(ApiError(StatusCode::CONFLICT, said!("This app is already connected").into())) }
    (c.slack, c.bot, c.chat_title, c.host, c.tail) = (p.home.clone(), format!("@{}", p.name), p.team.clone(), "slack.com".into(), channels::tail_of(&p.token));
    Ok(([("token", p.token.clone()), ("app", p.app_token.clone())], ts))
}
/// … it is about to be there, beside `all`: once, however often he has pressed.
pub fn made_of(app: &App, pending: &str, c: &Channel, all: &[Channel]) -> Result<(), ApiError> {
    if all.iter().any(|x| x.kind == KIND && x.slack.app == c.slack.app) { return Err(ApiError(StatusCode::CONFLICT, said!("This app is already connected").into())) }
    lock(&app.channels.msgr.slack.pending).remove(pending);
    Ok(())
}
/// … and what is written down with it: the private messages are read from the code on, which is no word of his; the channels this app has made for him before are its channels again, and what is said there from now on is read.
pub fn begins(app: &App, c: &Channel, code: &str) {
    let Some(us) = micros(code) else { return };
    lock(&app.channels.msgr.slack.read).insert(c.id.clone(), (true, msgrun::now_ms()));
    let done = app.store.tx(|x| { rows::first_time(x, &format!("{}/{}", c.ear(), c.slack.dm), us, msgrun::now_ms())?; rows::reads_from(x, &c.id, &c.slack.dm, "", us, 0)?; for room in rows::rooms_back(x, &c.id, &c.at(), msgrun::now_ms())? { made(app, x, c, &room, msgrun::now_ms())?; } Ok(()) });
    if let Err(e) = done { tracing::warn!("channel “{}”: {e:#}", c.name); }
}
/// "Replace the keys": one of them or both, of the same app in the same workspace, checked at once.
pub async fn keys(app: &App, c: &Channel, token: Option<&str>, app_token: Option<&str>) -> Result<Vec<(&'static str, String)>, ApiError> {
    let mut out = Vec::new();
    let other = || bad(said!("This key belongs to another Slack app. If you have deleted the former one, connect the new one as a separate channel and delete this one: the app will create the bots' channels anew"));
    if let Some(t) = token { let (h, ..) = who(app, t).await?; if h.team != c.slack.team || h.user != c.slack.user { return Err(other()) } out.push(("token", t.to_string())); }
    if let Some(t) = app_token { if which(app, t).await?.0 != c.slack.app { return Err(other()) } out.push(("app", t.to_string())); }
    Ok(out)
}
/// … they are in the store: whatever was wrong with the former ones is over, and the listener begins anew.
pub fn renewed(app: &Arc<App>, c: &Channel) {
    let _ = app.store.tx(|x| { for e in [c.ear(), web_of(&c.ear())] { rows::hears(x, &e, None, msgrun::now_ms())?; } Ok(x.execute("UPDATE msgr_places SET tries = 0, next_at = 0, error = NULL WHERE channel = ?1", [&c.id])?) });
    lock(&app.channels.msgr.slack.bad).remove(&web_of(&c.ear()));
    anew(app, &c.ear());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(t: &str) -> String { plain(t, |u| (u == "U0BOT0001").then(|| "Pilot".to_string())) }

    /// Slack's own signs are plain words: a name, a channel, a link with its words, an address he has typed as he typed it; what he has typed himself between angle brackets comes escaped, and is his.
    #[test]
    fn what_slack_writes_is_read_as_plain_words() {
        for (t, is) in [("What about the export?", "What about the export?"), ("a &lt; b &amp;&amp; c &gt; d", "a < b && c > d"), ("&amp;lt;", "&lt;"), ("<@U0BOT0001> hello", "@Pilot hello"), ("<@U0SOME001|anna> and <@U0SOME001>", "@anna and @U0SOME001"), ("<#C0ROOM001|pilot> <#C0ROOM001>", "#pilot #C0ROOM001"),
            ("<!here> <!subteam^S01|@devs> <!date^139^{date}|18 February>", "@here @devs 18 February"), ("see <https://ex.example/a?b=1&amp;c=2|the report>", "see the report (https://ex.example/a?b=1&c=2)"), ("<https://ex.example/a>", "https://ex.example/a"), ("<http://ex.example|ex.example>", "ex.example"),
            ("<https://ex.example/a/|https://ex.example/a>", "https://ex.example/a"), ("<mailto:a@ex.example|a@ex.example>", "a@ex.example"), ("<tel:+123|+123>", "+123"), ("```let x = &lt;T&gt;;```", "```let x = <T>;```"), ("open < and that is all", "open < and that is all"), ("< <https://a.example|a>", "< a (https://a.example)"), ("<", "<"), ("<>", ""), ("", "")] { assert_eq!(say(t), is, "{t}"); }
    }

    /// The numbers of messages, of rooms: what is not one is none, whatever it is made of.
    #[test]
    fn what_is_a_number_of_slacks() {
        assert_eq!((micros("1503435956.000247"), ts_of(1_503_435_956_000_247), ts_of(-5)), (Some(1_503_435_956_000_247), "1503435956.000247".to_string(), "0.000000".to_string()));
        for t in ["", "1", "1.2", ".000001", "1503435956.0002471", "1503435956.00024x", "-1.000000", "%.000000", "150343595600.000000", "1503435956,000247", "１.000000"] { assert_eq!(micros(t), None, "{t}"); }
        assert!(["C0ROOM001", "G012345", "D0OWNER01"].iter().all(|r| is_room(r)) && !["", "C", "c0room", "C0/ROOM", "C%", "U0OWNER01", "C0ROOM001 "].iter().any(|r| is_room(r)));
        assert!(parts_of("C0ROOM001/1503435956.000247").is_some() && ["C0ROOM001/F0FILE001", "C0ROOM001", "x/1503435956.000247"].iter().all(|m| parts_of(m).is_none()));
    }

    /// Slack's socket speaks TLS alone, and no scene has one: the client is built with it, and begins with it.
    #[tokio::test]
    async fn the_client_speaks_tls() {
        use tokio::io::AsyncReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        let said = tokio::spawn(async move { let (mut s, _) = l.accept().await.unwrap(); let mut b = [0u8; 2]; s.read_exact(&mut b).await.unwrap(); b });
        assert!(tokio_tungstenite::connect_async_with_config(format!("wss://{at}/link"), None, false).await.is_err());
        assert_eq!(said.await.unwrap(), [0x16, 0x03], "the first record of a handshake");
    }

    /// An address is followed when it is Slack's own, and by the scheme it is to have.
    #[test]
    fn which_addresses_are_slacks() {
        assert!(slacks("wss://wss-primary.slack.com/link/?ticket=x&app_id=y", "wss") && slacks("https://files.slack.com/upload/v1/ABC", "https") && slacks("https://FILES.slack.com/x", "https"));
        for u in ["ws://wss-primary.slack.com/", "http://files.slack.com/x", "wss://slack.com.evil.example/", "wss://evilslack.com/", "wss://slack.com/", "wss://wss.slack.com:444/", "wss://a@wss.slack.com/", "wss://a:b@wss.slack.com/", "wss://evil.example/?x=.slack.com", "wss://evil.example#.slack.com", "wss://evil.example\\.slack.com/", "wss://127.0.0.1/", "//wss.slack.com/", "", "x"] { assert!(!slacks(u, "wss"), "{u}"); }
    }

    /// Markdown for Slack: a table as it is, a box as a sign, code as it is; who is mentioned in it is called by nobody.
    #[test]
    fn markdown_as_slack_takes_it() {
        assert_eq!(marked("The result:\n\n| a | <@U0OTHER01> |\n|---|---|\n| 111 | 2 |\n\nand that is all"), "The result:\n\n| a | <\u{200b}@U0OTHER01> |\n|---|---|\n| 111 | 2 |\n\nand that is all");
        assert_eq!(marked("- [x] yes\n- [ ] no\n\n```\n- [x] code\n```"), "- ☑ yes\n- ☐ no\n\n```\n- [x] code\n```");
        let t = marked("<@U0OTHER01> <@U0OTHER01|me> <!channel> <!subteam^S1|x> <#C0ROOM001> @here, but <b> and a<@b> stay");
        assert!(!t.contains("<@U0") && !t.contains("<!") && !t.contains("<#") && !t.contains("@here") && t.ends_with("but <b> and a<@b> stay"), "{t}");
    }

    /// Sections of a message with buttons: none is longer than Slack takes, none is empty, nothing is lost; more buttons than a block has go into the next one, each with an action of its own.
    #[test]
    fn a_long_question_goes_in_sections() {
        let t = (0..900).map(|i| format!("word{i}")).collect::<Vec<_>>().join(if cfg!(test) { " " } else { "" });
        let s = sections(&t);
        assert!(s.len() > 1 && s.iter().all(|x| (1..=SECTION).contains(&x["text"]["text"].as_str().unwrap().chars().count())));
        assert_eq!(s.iter().map(|x| x["text"]["text"].as_str().unwrap()).collect::<Vec<_>>().join(" "), t);
        assert_eq!(sections(&"é".repeat(7_000)).len(), 3);
        assert!(sections("  \n ").is_empty() && blocks("x", &Value::Null, false).is_empty() && blocks("x", &json!([]), false).is_empty());
        let many: Vec<Vec<(String, String)>> = (0..30).map(|i| vec![("é".repeat(if i == 0 { 200 } else { 1 }), format!("m:{i}"))]).collect();
        let b = blocks("For whom?", &json!(many), false);
        let ids: HashSet<String> = b[1..].iter().flat_map(|a| a["elements"].as_array().unwrap().iter().map(|e| e["action_id"].to_string())).collect();
        assert_eq!((b.len(), ids.len(), b[1]["elements"].as_array().unwrap().len()), (3, 30, 25));
        assert!(b[1]["elements"][0]["text"]["text"].as_str().unwrap().chars().count() <= LABEL && b[1]["elements"][0].get("style").is_none());
    }

    /// The channel of a bot: by his home, and by his new name once he has one; letters Slack takes; a name that is taken with a tail, within what a name may have.
    #[test]
    fn what_a_channel_is_called() {
        let bot = |name: &str, slug: &str| room_name(&Bot { id: "a1b2c3d4e5f6".into(), name: name.into(), slug: slug.into(), ..serde_json::from_value(json!({})).unwrap() });
        assert_eq!([bot("Pilot", "pilot"), bot("Pilot", "pilot-2"), bot("Kapitan Nemo", "pilot"), bot("🤖", "bot-a1b2c3"), bot("机器人", "pilot"), bot("", "")], ["pilot", "pilot-2", "kapitan-nemo", "bot-a1b2c3", "pilot", "bot-a1b2c3"]);
        let long = "x".repeat(80);
        let all: Vec<String> = (0..TAILS).map(|k| tailed(&long, k)).collect();
        assert!(all.iter().all(|n| n.len() == 80) && all[1].ends_with("-2") && all[2].ends_with("-3") && all.iter().collect::<HashSet<_>>().len() == TAILS);
        for c in bots::COLORS { assert!(dot(&format!("face:pilot:{c}:circle")).starts_with(':')); }
        assert_eq!([dot("face:owl:violet"), dot("image:abc"), dot("")], [":large_purple_circle:", ":large_blue_circle:", ":large_blue_circle:"]);
    }

    /// The line of state, with what is typed below it: of a long text the end, whole marks, never more than a section.
    #[test]
    fn a_line_of_state_is_never_too_long() {
        let html = |b: Value| match state(&b) { Part::Set { html, .. } => html, _ => panic!() };
        assert_eq!(html(json!({ "text": "Working · 40 s · reading code" })), "_Working · 40 s · reading code_");
        assert_eq!(html(json!({ "text": "Working", "quote": "a <b>", "typed": so_far("**Found** `x<y`") })), "“a &lt;b&gt;”\n_Working_\n\n*Found* `x&lt;y`");
        for t in ["word ".repeat(5_000), "&<>".repeat(3_000), format!("```\n{}", "code & <x>\n".repeat(900)), format!("| a | b |\n|---|---|\n{}", "| 1 | a very, very long cell |\n".repeat(400))] {
            let typed = so_far(&t);
            let whole = html(json!({ "text": "Working · 40 s", "quote": "é".repeat(160), "typed": typed }));
            assert!(whole.chars().count() <= 3_000 && typed.matches("```").count() % 2 == 0, "{}", whole.chars().count());
        }
        assert_eq!(so_far("  "), "");
    }

    /// Which message is ours, where Slack gives no key back: by its letters and figures alone.
    #[test]
    fn a_message_is_known_by_its_words() {
        let rich = |t: &str| Part::Rich(t.into());
        assert!(same_words(&rich("It was **38 minutes**, now it is 3."), "<@U0OWNER01> It was *38 minutes*, now it is 3."));
        assert!(same_words(&rich(&"word ".repeat(400)), &"word ".repeat(300)));
        let md = "> Question\n\nHere are [t.csv](t.csv), [the report](https://a.example/b) and `out/c.png`";
        assert!(same_words(&rich(md), md) && same_words(&rich(md), &chanfmt::render(Dialect::Slack, md)) && !same_words(&rich(md), "> Question\n\nHere is something else"));
        assert!(same_words(&Part::Set { html: "Who is this for?".into(), plain: String::new() }, "Who is this for?"));
        assert!(!same_words(&rich("It was 38 minutes"), "A decision is needed") && !same_words(&rich("Yes"), "") && !same_words(&rich("🎉"), "A decision is needed"));
    }
}
