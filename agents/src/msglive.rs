//! What the owner sees in a messenger between his word and the answer: the answer as it is typed, what the bot does and how long, or what the word waits for.
//! Nothing hangs on it: whatever is refused here, slowed down or lost, the answer goes its own way (msgpost.rs), and what is on its way when it is over is let go.
//!
//! One task for a topic with a word under way (`live`), one socket to its chat for as long: the events of the journal say whose turn runs (roomread.rs) and what tool he calls, the frames `delta` what he types. An engine that types nothing shows its finished
//! messages. What is typed is a **draft** of the messenger's. Over it, once four seconds have gone, stands a **line of state** — a message of its own (`note` of msgr_out), without a sound — with the button that stops the word: no draft of Telegram's can be stopped. It says what the word waits for, or that the bot works,
//! and is written anew when that changes; a messenger that takes no drafts has in it what he does and for how long, and Slack, which has none, what he types as well. It makes way for the end (msgpost.rs).
use crate::botinbox::Entry;
use crate::channels::Channel;
use crate::msgpost::{self, No};
use crate::msgrows::{self as rows, Out, Word};
use crate::msgrun::now_ms;
use crate::msgtext as text;
use crate::roomread::Reader;
use crate::slack;
use crate::telegram::{self, DRAFTS_AGAIN, DRAFTS_REFUSED, DRAFT_EVERY, DRAFT_LIVES, DRAFT_RENEW, LINE_AFTER, NOTE_EVERY, TYPING};
use crate::App;
use anyhow::Result;
use futures_util::{FutureExt, StreamExt};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};

/// The state is looked at so often while no frame comes.
const LOOK: Duration = Duration::from_millis(if cfg!(test) { 15 } else { 1_000 });
/// A socket that broke is opened again after so long.
const AGAIN_MS: i64 = if cfg!(test) { 30 } else { 3_000 };
const FRAME_MAX: usize = 16 * 1024 * 1024;
/// So many frames at once, then what they say is shown.
const AT_ONCE: usize = 400;

/// How a chat takes drafts: refused so often in a row; none is tried until then, and whether that is because it takes none — or has asked us to wait.
#[derive(Default, Clone, Copy)]
struct Drafts { refused: u32, until: i64, none: bool }
/// The topics with a word under way, by the channel and the bot; the chats that take no drafts: refused so often in a row, and until when none is tried.
#[derive(Default)]
pub struct Lives { all: Mutex<HashMap<String, Arc<Notify>>>, drafts: Mutex<HashMap<String, Drafts>>, /// when the lines of state were written anew in a chat of Slack
    written: Mutex<HashMap<String, VecDeque<i64>>>, /// … and until when it asks to wait with that
    slower: Mutex<HashMap<String, i64>>, /// tests: the line of state comes after so many ms
    #[cfg(test)]
    pub soon: std::sync::atomic::AtomicI64 }
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }
impl Lives {
    /// A word is over — what is on its way of it is let go, before its answer goes —, or something of ours has come into a chat: every task looks at once.
    pub fn moved(&self) { for n in lock(&self.all).values() { n.notify_one(); } }
    /// How many topics of channel `ch` have a word under way.
    fn of(&self, ch: &str) -> usize { lock(&self.all).keys().filter(|k| k.strip_prefix(ch).is_some_and(|r| r.starts_with('/'))).count() }
    /// Whether a line of state in Slack's `chat` may be written anew at `now`: all of them together so many times a minute (slack.rs `NOTES`). When it may, it is counted.
    fn may_write(&self, chat: &str, now: i64) -> bool {
        if lock(&self.slower).get(chat).is_some_and(|until| now < *until) { return false }
        let mut all = lock(&self.written);
        let l = all.entry(chat.to_string()).or_default();
        while l.front().is_some_and(|t| now - *t >= slack::NOTES_IN) { l.pop_front(); }
        if l.len() >= slack::NOTES { return false }
        l.push_back(now);
        true
    }
    /// The messenger has asked to wait so many seconds with a line that was written anew.
    pub fn slower(&self, chat: &str, s: u64) { lock(&self.slower).insert(chat.to_string(), now_ms() + 1000 * s.min(900) as i64); }
    fn takes_drafts(&self, chat: &str, now: i64) -> bool { lock(&self.drafts).get(chat).is_none_or(|d| d.until <= now) }
    /// … at all: one that has asked us to wait does.
    fn knows_drafts(&self, chat: &str, now: i64) -> bool { lock(&self.drafts).get(chat).is_none_or(|d| !d.none || d.until <= now) }
    /// What came of a draft: refused so many times in a row, none is tried for an hour; asked to wait, none meanwhile — of drafts alone: an answer waits for no draft.
    fn came(&self, chat: &str, r: &Result<(), No>, now: i64) {
        let mut all = lock(&self.drafts);
        let d = all.entry(chat.to_string()).or_default();
        match r {
            Ok(()) => *d = Drafts::default(),
            Err(No::Never(..)) => { d.refused += 1; if d.refused >= DRAFTS_REFUSED { *d = Drafts { refused: 0, until: now + DRAFTS_AGAIN, none: true }; } }
            Err(No::Later(Some(s), _)) => (d.until, d.none) = (now + 1000 * (*s).min(900) as i64, false),
            Err(_) => {}
        }
    }
    #[cfg(not(test))]
    pub fn line_after(&self) -> i64 { LINE_AFTER }
    #[cfg(test)]
    pub fn line_after(&self) -> i64 { match self.soon.load(std::sync::atomic::Ordering::SeqCst) { 0 => LINE_AFTER, n => n } }
    #[cfg(test)]
    pub fn going(&self) -> usize { lock(&self.all).len() }
    #[cfg(test)]
    pub fn forget_for_tests(&self) { lock(&self.drafts).clear(); }
}

/// Every topic with a word under way has its task.
pub fn tend(app: &Arc<App>, _now: i64) {
    let Ok(open) = app.store.read(|c| rows::words(c, "state = 'given' AND bot != '' ORDER BY id", &[])) else { return };
    for w in open {
        let key = format!("{}/{}", w.channel, w.bot);
        let n = { let mut all = lock(&app.channels.msgr.live.all); if all.contains_key(&key) { continue } let n = Arc::new(Notify::new()); all.insert(key.clone(), n.clone()); n };
        let mine = Mine(app.clone(), key);
        tokio::spawn(async move { live(&mine.0, &w.channel, &w.bot, &n).await; drop(mine); });
    }
}
struct Mine(Arc<App>, String);
impl Drop for Mine { fn drop(&mut self) { lock(&self.0.channels.msgr.live.all).remove(&self.1); } }

/// The word of the owner that bot `bot` answers now, or that is next, with its record; None — none is under way there, or nobody talks there any more.
fn current(app: &App, channel: &str, bot: &str) -> Option<(Channel, Word, Option<String>, Option<Entry>)> {
    let ch = crate::msgrun::talking(app).into_iter().find(|c| c.id == channel)?;
    let (w, place) = app.store.read(|c| Ok((rows::words(c, "channel = ?1 AND bot = ?2 AND state = 'given' ORDER BY id LIMIT 1", &[&channel, &bot])?.pop(), rows::place(c, channel, bot)?.and_then(|p| p.place)))).ok()?;
    let w = w?;
    let e = w.inbox.and_then(|n| app.store.inbox_rows("n = ?1", &[&n]).ok()?.pop());
    Some((ch, w, place, e))
}

/// So much is kept of what he types, bytes: more than a draft shows (msgtext.rs `typed`). An engine may type without end.
const TAIL: usize = 128 * 1024;
fn tail(t: &str) -> String { if t.len() <= TAIL { return t.to_string() } let mut from = t.len() - TAIL; while !t.is_char_boundary(from) { from += 1; } format!("…{}", &t[from..]) }
/// What the chat has said since the word was given, as far as it is shown.
#[derive(Default)]
struct Seen { word: i64, read: Option<Reader>, last: i64, /// what he types now — known from the beginning of a message on: joined in the middle of one, the rest of it says nothing
    typed: Option<String>, /// his last whole message of this turn; the tool he is at; since when the turn runs (ms)
    said: String, tool: Option<String>, since: Option<i64> }
impl Seen {
    /// … read from a little before it; of a long turn that has gone on for a while — the service has begun anew — from the middle of it. `key` — how the word is known, `end` — how far the journal goes.
    fn of(w: &Word, engine: &str, key: &str, end: i64) -> Seen {
        let since = (w.began.map_or(w.floor, |b| b - 1) - crate::chatword::LEAD).max(end - crate::chatword::PAGE).max(0);
        let from = w.began.filter(|b| *b <= since);
        let since = if from.is_some() { since } else { (w.floor - crate::chatword::LEAD).max(0) };
        let mut read = Reader::new(engine, from);
        if let Some(b) = from { read.keys.insert(key.into(), b); }
        Seen { word: w.id, read: Some(read), last: since, ..Default::default() }
    }
    /// One frame of the socket. False — frames were lost: it is to be opened again.
    fn take(&mut self, v: Value, key: &str) -> bool {
        match v["kind"].as_str().unwrap_or("") {
            "lagged" => return false,
            "delta" => { if v["reset"] == true { self.typed = Some(String::new()); } else if let (Some(t), Some(d)) = (self.typed.as_mut(), v["text"].as_str()) { t.push_str(d); if t.len() > 2 * TAIL { *t = tail(t); } } return true }
            _ => {}
        }
        let Some(n) = v["seq"].as_i64().filter(|n| *n > self.last) else { return true };
        self.last = n;
        let own = crate::flowchat::own(&v);
        let blocks = || v["content"].as_array().into_iter().flatten();
        match v["kind"].as_str().unwrap_or("") {
            "assistant" if own => {
                let t = blocks().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n\n");
                if !t.trim().is_empty() { self.said = tail(&t); }
                if let Some(name) = blocks().filter(|b| b["type"] == "tool_use").filter_map(|b| b["name"].as_str()).next_back() { self.tool = Some(name.to_string()); }
                self.typed = self.typed.take().map(|_| String::new());
            }
            "tool_result" if own => self.tool = None,
            // (the next turn may be this word's, and that one was somebody's else: what he was answered in the app stays there)
            "result" if own => { (self.said, self.tool) = (String::new(), None); self.typed = self.typed.take().map(|_| String::new()); }
            "user" if own && v["qid"].as_str().is_some_and(|q| q == key) => { (self.said, self.tool, self.since) = (String::new(), None, v["ts"].as_i64()); self.typed = self.typed.take().map(|_| String::new()); }
            _ => {}
        }
        if let Some(r) = self.read.as_mut() { r.push(v); }
        true
    }
    /// Whether the turn that runs is the one of the word that stands under `key`.
    fn runs(&self, key: &str) -> bool { self.read.as_ref().is_some_and(|r| r.keys.get(key).is_some_and(|of| r.words.iter().position(|w| w.of == Some(*of)).is_some_and(|i| r.running_on(i)))) }
}

/// What stands there now. `since` — when the word was seen first; the draft: what it says, when it was written, how many messages of ours had come into the chat by then (`went`); the line of state: what it says, when it was written (`line_at`).
#[derive(Default)]
struct Stands { since: i64, text: String, at: i64, went: u64, typing: i64, line: String, line_at: i64, /// the line was on its way when its record was written anew: what stands there says the former
    behind: bool, /// whose draft it is
    draft: Option<(Channel, String, i64, i64)> }
impl Stands {
    /// The word is over, and the draft may stand there still: no message of ours has come, for he has stopped it, and the line of state says so in its place. A draft goes by itself; until then it is not to say that the work goes on.
    async fn leave(&mut self, app: &App) {
        let Some((ch, place, n, word)) = self.draft.take() else { return };
        if now_ms() - self.at >= DRAFT_LIVES || app.channels.msgr.how_many(&ch.at()) != self.went || !app.store.read(|c| rows::word(c, word)).is_ok_and(|w| w.is_some_and(|w| w.state == "done" && w.stop_at.is_some() && w.told.is_none())) { return }
        let typed = self.text.split_once('\n').map_or("", |t| t.1);
        let _ = telegram::draft(app, &ch, Some(&place), n, &text::typed(typed, t!("stopped"))).await;
    }
}
/// A request of this task's own under way: what came of a draft, None — it was none.
type Going = Pin<Box<dyn Future<Output = Option<Result<(), No>>> + Send>>;

async fn live(app: &Arc<App>, channel: &str, bot: &str, moved: &Notify) {
    let (mut sock, mut opened): (Option<crate::CoreSocket>, i64) = (None, 0);
    let (mut seen, mut stands) = (Seen::default(), Stands::default());
    let mut going: Option<Going> = None;
    while let Some((ch, w, place, e)) = current(app, channel, bot) {
        let now = now_ms();
        let key = match &w.ask { Some(a) => format!("ask:{a}"), None => format!("in:{}", w.inbox.unwrap_or(0)) };
        let rec = app.hub.record_of(&w.workspace, &w.chat);
        if seen.word != w.id { drop(going.take()); stands.leave(app).await; (seen, stands, going, sock) = (Seen::of(&w, rec.as_ref().and_then(|r| r["agent"].as_str()).unwrap_or(""), &key, rec.as_ref().and_then(|r| r["last_seq"].as_i64()).unwrap_or(0)), Stands::default(), None, None); }
        // (the socket says something of this word once the adapter has it)
        let has = e.as_ref().is_some_and(|e| matches!(e.state.as_str(), "queued" | "delivered"));
        if sock.is_none() && has && now - opened >= AGAIN_MS && app.hub.listening(&w.workspace) {
            opened = now;
            // (what is typed from here on is known from the next message on)
            seen.typed = None;
            sock = open(app, &w, seen.last).await;
        }
        let at = ch.at();
        if going.is_none() { going = show(app, &ch, &w, place.as_deref(), e.as_ref(), rec.as_ref(), &seen, &key, &mut stands, now).await; }
        tokio::select! {
            f = async { match sock.as_mut() { Some(s) => s.next().await, None => std::future::pending().await } } => {
                let (mut f, mut whole) = (Some(f), true);
                for _ in 0..AT_ONCE {
                    match f.take() { Some(Some(Ok(Message::Text(t)))) => { if let Ok(v) = serde_json::from_str::<Value>(&t) { whole &= seen.take(v, &key); } } Some(None | Some(Err(_) | Ok(Message::Close(_)))) => { whole = false; break } Some(_) => {} None => break }
                    f = sock.as_mut().and_then(|s| s.next().now_or_never());
                }
                if !whole { sock = None; }
            }
            r = async { match going.as_mut() { Some(g) => g.await, None => std::future::pending().await } } => { going = None; if let Some(r) = r { app.channels.msgr.live.came(&at, &r, now_ms()); } }
            _ = tokio::time::sleep(LOOK) => {}
            // (a word is over: what is on its way is let go)
            _ = moved.notified() => if !app.store.read(|c| rows::word(c, w.id)).is_ok_and(|x| x.is_some_and(|x| x.state == "given")) { going = None; }
        }
    }
    drop(going.take());
    stands.leave(app).await;
}
async fn open(app: &App, w: &Word, since: i64) -> Option<crate::CoreSocket> {
    let config = WebSocketConfig::default().max_message_size(Some(FRAME_MAX)).max_frame_size(Some(FRAME_MAX));
    match tokio::time::timeout(Duration::from_secs(10), app.core_ws(&format!("/projects/{}/sessions/{}/ws?since={since}&lite=1", w.workspace, w.chat), Some(config))).await { Ok(Ok(s)) => Some(s), Ok(Err(e)) => { tracing::info!("messengers: the chat cannot be heard: {e:#}"); None } Err(_) => None }
}

/// What is to stand there now is sent, when it is time for that: the line of state first — it takes the draft away —, then the draft. The future of the request, when it is one of this task's own.
#[allow(clippy::too_many_arguments)]
async fn show(app: &Arc<App>, ch: &Channel, w: &Word, place: Option<&str>, e: Option<&Entry>, rec: Option<&Value>, seen: &Seen, key: &str, stands: &mut Stands, now: i64) -> Option<Going> {
    let (place, at) = (place?.to_string(), ch.at());
    if stands.since == 0 { stands.since = now; }
    let runs = seen.runs(key);
    // (his turn runs, and waits for the owner's leave in the middle of it)
    let asks = rec.is_some_and(|r| r["pending"].as_i64().unwrap_or(0) > 0 || r["status"] == "waiting");
    let waits = if runs && !asks { None } else { text::waiting(e, rec, false, |ms| crate::routines::owner_when(app, ms / 1000)) };
    let (long, works, stops) = (waits.as_ref().is_some_and(|x| x.long), waits.is_none(), w.stop_at.is_some());
    let state = match (&waits, runs) {
        (Some(x), _) => x.text.clone(),
        (None, true) => text::does(seen.tool.as_deref().unwrap_or("")).to_string(),
        // (his helpers are at work, or he has just been given it)
        (None, false) => if rec.is_some_and(crate::roomread::helpers) { t!("waiting for its helpers").into() } else { t!("thinking").into() },
    };
    let took = seen.since.filter(|_| runs && works).map(|t| format!(" · {}", text::long(now - t))).unwrap_or_default();
    // (Slack has no drafts: what he types stands in the line itself)
    let in_line = ch.kind == slack::KIND;
    let (drafts, known) = (!in_line && app.channels.msgr.live.takes_drafts(&at, now), !in_line && app.channels.msgr.live.knows_drafts(&at, now));
    let typed = if runs { seen.typed.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&seen.said) } else { "" };
    let under = if in_line && !stops { slack::so_far(typed) } else { String::new() };
    let whole = |text: &str, typed: &str| if in_line { format!("{text}\n{typed}") } else { text.to_string() };

    let line = app.store.read(|c| rows::outs(c, "key = ?1", &[&rows::note_key(w.id)])).ok()?.pop();
    // (a service of before has left it there: it says what it says)
    if let (Some(o), "") = (&line, stands.line.as_str()) { stands.line = whole(o.body["text"].as_str().unwrap_or(""), o.body["typed"].as_str().unwrap_or("")); }
    let says = if stops { text::STOPPING.to_string() } else if works && known { text::WORKS.to_string() } else if works && in_line { format!("{}{took} · {state}", text::WORKS) } else { format!("{}{took}", capital(&state)) };
    let every = if known { DRAFT_EVERY } else if in_line { slack::note_every(app.channels.msgr.live.of(&ch.id)) } else { NOTE_EVERY };
    let shown = whole(&says, &under);
    match &line {
        None => if now - stands.since >= app.channels.msgr.live.line_after() && !stops {
            (stands.line, stands.line_at) = (shown, now);
            let done = app.store.tx(|c| {
                let stop = crate::msgrun::stop_button(c, &ch.id, w.id, &w.bot)?;
                // (with another one of his open there it says whose it is)
                let apart: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND bot = ?2 AND id != ?3 AND state != 'done')", params![w.channel, w.bot, w.id], |r| r.get(0))?;
                let mut body = rows::line(&says, None, &stop);
                if in_line { body["typed"] = json!(under); if apart && w.thread.is_none() { body["quote"] = json!(crate::msgrun::quote(w)); } }
                rows::send(c, &Out { key: rows::note_key(w.id), channel: ch.id.clone(), bot: w.bot.clone(), place: Some(place.clone()), thread: w.thread.clone().filter(|_| w.place.as_deref() == Some(&place)), word: w.id, kind: "note".into(), body, reply: (apart && !w.message.is_empty() && w.place.as_deref() == Some(&place)).then(|| w.message.clone()), at: now, ..Default::default() })
            });
            if done.is_ok() { crate::msgrun::wake(app); }
        },
        Some(o) => if (stands.line != shown || stands.behind && o.state == "sent") && (stops || now - stands.line_at >= every && (!in_line || o.state != "sent" || app.channels.msgr.live.may_write(&at, now))) {
            (stands.line, stands.line_at, stands.behind) = (shown, now, o.state != "sent" && (o.flying.is_some() || stands.behind));
            let mut body = o.body.clone();
            body["text"] = json!(says);
            if in_line { body["typed"] = json!(under); }
            if stops { body["buttons"] = json!([]); }
            let _ = app.store.tx(|c| rows::rewrite(c, o.id, &body));
            // (never let go once it is on its way: one that came behind the end would write over it)
            if o.state == "sent" { let (app, ch, word) = (app.clone(), ch.clone(), w.id); let going = tokio::spawn(async move { msgpost::says(&app, &ch, word).await; }); return Some(Box::pin(async move { let _ = going.await; None })) }
        },
    }
    // (of what he waits for the line says enough, once it is there)
    let told = line.is_some_and(|o| o.state == "sent");
    if drafts && !long && !stops && (works || !told) {
        let (what, went) = (format!("{state}\n{typed}"), app.channels.msgr.how_many(&at));
        if now - stands.at < if stands.text != what { DRAFT_EVERY } else if went != stands.went { DRAFT_EVERY / 2 } else { DRAFT_RENEW } { return None }
        (stands.text, stands.at, stands.went) = (what, now, went);
        let (app, ch, md, n) = (app.clone(), ch.clone(), text::typed(typed, &format!("{state}{took}")), w.inbox.unwrap_or(w.id));
        stands.draft = Some((ch.clone(), place.clone(), n, w.id));
        return Some(Box::pin(async move { Some(telegram::draft(&app, &ch, Some(&place), n, &md).await) }))
    }
    if !in_line && !long && now - stands.typing >= TYPING { stands.typing = now; let (app, ch) = (app.clone(), ch.clone()); tokio::spawn(async move { telegram::typing(&app, &ch, Some(&place)).await; }); }
    None
}
fn capital(t: &str) -> String { let mut c = t.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }

#[cfg(test)]
mod tests {
    use super::*;

    fn seen() -> Seen { Seen::of(&Word { id: 1, floor: 10, ..Default::default() }, "claude", "in:7", 0) }

    /// Joined in the middle of a message, the rest of it is not shown for the whole; from the next one on what is typed is; a whole message takes the place of what was typed; the turn of somebody else is not this word's.
    #[test]
    fn what_is_typed_is_known_from_its_beginning() {
        let mut s = seen();
        let mut take = |v: Value| assert!(s.take(v, "in:7"));
        take(json!({ "kind": "delta", "text": "the end of a foreign one" }));
        take(json!({ "kind": "user", "seq": 11, "qid": "in:6", "content": "foreign" }));
        take(json!({ "kind": "result", "seq": 12, "text": "ready" }));
        assert!(s.typed.is_none() && !s.runs("in:7"));
        let mut take = |v: Value| assert!(s.take(v, "in:7"));
        take(json!({ "kind": "user", "seq": 13, "ts": 5_000, "qid": "in:7", "content": "What about the export?" }));
        take(json!({ "kind": "delta", "text": "the middle" }));
        assert!(s.typed.is_none() && s.runs("in:7") && s.since == Some(5_000));
        let mut take = |v: Value| assert!(s.take(v, "in:7"));
        take(json!({ "kind": "delta", "reset": true }));
        take(json!({ "kind": "delta", "text": "Found " }));
        take(json!({ "kind": "delta", "text": "the cause" }));
        assert_eq!(s.typed.as_deref(), Some("Found the cause"));
        assert!(s.take(json!({ "kind": "assistant", "seq": 14, "content": [{ "type": "text", "text": "Found the cause." }, { "type": "tool_use", "id": "t1", "name": "Read", "input": {} }] }), "in:7"));
        assert_eq!((s.typed.as_deref(), s.said.as_str(), s.tool.as_deref()), (Some(""), "Found the cause.", Some("Read")));
        assert!(s.take(json!({ "kind": "tool_result", "seq": 15, "content": [] }), "in:7") && s.tool.is_none());
        // (the same event again — the socket was opened anew — is not read twice)
        assert!(s.take(json!({ "kind": "assistant", "seq": 14, "content": [{ "type": "text", "text": "old" }] }), "in:7") && s.said == "Found the cause.");
        assert!(s.take(json!({ "kind": "result", "seq": 16, "text": "Ready" }), "in:7") && !s.runs("in:7"));
        assert!(!s.take(json!({ "kind": "lagged", "missed": 3 }), "in:7"), "what was lost is read again");
    }

    /// An engine that types without end: the end of it is kept, and shown.
    #[test]
    fn of_what_is_typed_the_end_is_kept() {
        let mut s = seen();
        s.take(json!({ "kind": "delta", "reset": true }), "in:7");
        for _ in 0..400 { s.take(json!({ "kind": "delta", "text": "word ".repeat(1_000) }), "in:7"); }
        s.take(json!({ "kind": "delta", "text": "the end" }), "in:7");
        let t = s.typed.unwrap();
        assert!(t.len() <= 2 * TAIL + 32 && t.starts_with('…') && t.ends_with("word the end"), "{}", t.len());
        let d = text::typed(&t, "thinking");
        assert!(d.ends_with("word the end\n\n*thinking*") && d.chars().count() <= text::RICH_CHARS);
    }

    /// The lines of state of one workspace of Slack are written anew forty times a minute, whoever's they are, and no more; those of another are its own. Asked to wait, none until then.
    #[test]
    fn so_many_lines_a_minute() {
        let l = Lives::default();
        assert_eq!((0..60).filter(|i| l.may_write("sl/1", *i / 10)).count(), slack::NOTES);
        assert!(l.may_write("sl/2", 6) && !l.may_write("sl/1", slack::NOTES_IN - 1) && l.may_write("sl/1", slack::NOTES_IN));
        l.slower("sl/2", 30);
        assert!(!l.may_write("sl/2", now_ms()) && l.may_write("sl/2", now_ms() + 31_000));
    }

    /// Refused three times in a row — not three times in all — no draft is tried for an hour; asked to wait, none meanwhile.
    #[test]
    fn a_messenger_without_drafts_is_asked_no_more() {
        let (l, no) = (Lives::default(), || Err(No::Never(400, "method not found".into())));
        for r in [no(), no(), Ok(()), no(), no()] { l.came("b/1", &r, 0); }
        assert!(l.takes_drafts("b/1", 0));
        l.came("b/1", &no(), 0);
        assert!(!l.takes_drafts("b/1", DRAFTS_AGAIN - 1) && l.takes_drafts("b/1", DRAFTS_AGAIN) && l.takes_drafts("b/2", 0));
        l.came("b/2", &Err(No::Later(Some(7), "Too Many Requests".into())), 1_000);
        assert!(!l.takes_drafts("b/2", 7_999) && l.takes_drafts("b/2", 8_000));
        // (one that has asked us to wait knows them: the line of state goes on saying that he works, and is not written over and over)
        assert!(l.knows_drafts("b/2", 7_999) && !l.knows_drafts("b/1", 1));
    }
}
