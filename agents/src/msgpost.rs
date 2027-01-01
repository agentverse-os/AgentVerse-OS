//! What goes out to a messenger: the topics of the bots — in Slack their channels — are kept there as the app has them, and what waits in `msgr_out` goes in its
//! order — an answer in its parts, a line, a question, the message of state. Nothing is known here of why it goes (msgrun.rs), and of the messenger no more than
//! the calls below `send` name: an arm of each for Telegram, one for Slack.
//!
//! **Once.** Before a part goes it is written down that it does, and which message was the last one known in that chat then (`flying`); what the messenger has answered is written down at once (`taken`). Whatever falls in between — the service,
//! the connection — leaves a part nobody knows the end of: it is looked for there before anything else goes (`settle`), by the number of the last one known, or — where a message can carry it — by its own key (`To::key`). So one alone may be under way in a chat, or in doubt, whoever sends it (`Messengers::line`): the notices of the channels too (channels.rs `posted`).
//!
//! **The line of state** (`note`) of a word makes way for its end: it is taken away before the answer goes, and of a word that was stopped it says so itself (`makes_way`). It holds nothing back.
//!
//! **In order.** What goes to one topic goes in the order it was written down: a part that waits for its next try holds back what stands behind it there, and
//! nothing anywhere else. What the messenger asks to wait with — "no more than so many" — waits in the whole chat. Of what waits in different topics an answer goes
//! first, a file last (`rank`): a chat takes one thing at a time, and a file may take a minute. One that waits for its next try steps aside.
use crate::chanfmt::{self, Dialect};
use crate::channels::Channel;
use crate::msgrows::{self as rows, Job, Out, Place};
use crate::msgtext::{self as text, Part};
use crate::{bots, msgfiles, msgrun, slack, telegram, App};
use anyhow::Result;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// Why something did not go.
#[derive(Debug, Clone, PartialEq)]
pub enum No { /// nothing was done, and it may pass: after so many seconds, when the messenger says it
    Later(Option<u64>, String), /// nobody has answered for it: it may have been done
    Unheard(String), /// the topic is there no more
    Place(String), /// refused
    Never(u16, String) }
impl No {
    pub fn words(&self) -> String { match self { No::Later(_, w) | No::Unheard(w) | No::Place(w) => w.clone(), No::Never(0 | KEY, w) => w.clone(), No::Never(code, w) => format!("{code} {w}") } }
}
/// … as `No::Never` has it, when the messenger gives no number: its key is good no more, or lacks a right — no other way of the same message goes either.
pub const KEY: u16 = 1;
/// A chat takes about one message a second.
const PACE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 1_000 });
/// … a channel of Slack does, and all of them together some four.
const PACE_ALL: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 250 });
const SAYS_WAIT: Duration = Duration::from_secs(5);
/// What is kept of a message once it has gone: its start, for whoever replies to it.
const START: usize = text::QUOTE_MAX + 1;
/// What did not go is tried again after so many seconds: the line to Telegram drops now and then for one or two, then as the notices are (channels.rs `RETRY_AFTER`).
pub const AGAIN_S: [i64; 5] = [1, 5, 30, 120, 600];
/// The last try nobody has answered for is looked for after so many seconds.
const LOOK_AGAIN_S: i64 = 30;
/// The longest pause between two tries of what must not be given up: a topic, the layout of the chat.
const LONGEST_MS: i64 = 3_600_000;

// ---------- the messenger ----------

/// A message that is there: what it is called for whoever changes it or takes it away, and its number in the chat, when what comes behind it has a higher one (0 — it has none).
#[derive(Debug, Clone, PartialEq)]
pub struct Sent { pub id: String, pub n: i64 }
impl From<i64> for Sent { fn from(n: i64) -> Sent { Sent { id: n.to_string(), n } } }
/// Where a message goes — a topic or a channel, a thread in it, as a reply —, and what stands beside its words: whose it is, the key of this very part of this very row, whether his phone makes no sound for it, whether it calls him; the words over a file that says itself whose it is, where a message is a reply to none (msgfiles.rs `over`).
#[derive(Debug, Clone, Copy, Default)]
pub struct To<'a> { pub place: Option<&'a str>, pub thread: Option<&'a str>, pub reply: Option<&'a str>, pub bot: &'a str, pub key: &'a str, pub quiet: bool, pub calls: bool, pub over: &'a str }
/// A part that may have landed: the last message known when it went — or, where the messages of a chat have no numbers in a row, the moment it went, ms, by the messenger's clock —, the moment it is looked for, what it says.
pub struct Doubt<'a> { pub floor: i64, pub now: i64, pub part: Option<&'a Part> }

async fn send(app: &App, ch: &Channel, to: &To<'_>, p: &Part, buttons: &Value) -> Result<Sent, No> {
    match ch.kind.as_str() { "telegram" => telegram::send(app, ch, to.place, to.reply, p, buttons, to.quiet).await.map(Sent::from), slack::KIND => slack::send(app, ch, to, p, buttons).await, k => Err(No::Never(0, said!("bots do not answer in a channel of the kind {k}").into())) }
}
async fn landed(app: &App, ch: &Channel, to: &To<'_>, d: &Doubt<'_>, buttons: &Value) -> Result<Option<Sent>, No> { match ch.kind.as_str() { "telegram" => Ok(telegram::landed(app, ch, d.floor, buttons).await?.map(Sent::from)), slack::KIND => slack::landed(app, ch, to, d).await, _ => Ok(None) } }
/// A line of state is taken away; one the messenger does not take — Telegram lets a bot delete for two days alone, a workspace of Slack may forbid it — says that it is over, and has no button.
pub async fn remove(app: &App, ch: &Channel, message: &str) -> Result<(), No> { if !match ch.kind.as_str() { "telegram" => telegram::remove(app, ch, message).await?, slack::KIND => slack::remove(app, ch, message).await?, _ => true } { edit(app, ch, message, text::OVER.now(), &Value::Null).await?; } Ok(()) }
/// Message `message` of ours is written anew: a line, with these buttons or none. Whether it says so now: one that is there no more is no matter.
pub async fn edit(app: &App, ch: &Channel, message: &str, words: &str, buttons: &Value) -> Result<bool, No> { put(app, ch, message, &set(ch, words, None), buttons).await }
async fn put(app: &App, ch: &Channel, message: &str, p: &Part, buttons: &Value) -> Result<bool, No> { match ch.kind.as_str() { "telegram" => telegram::edit(app, ch, message, p, buttons).await, slack::KIND => slack::edit(app, ch, message, p, buttons).await, _ => Ok(false) } }
/// What it takes in one message.
fn takes(ch: &Channel) -> &'static text::Takes { if ch.kind == slack::KIND { &slack::TAKES } else { &text::TELEGRAM } }
fn set(ch: &Channel, words: &str, link: Option<(&str, &str)>) -> Part {
    let one = |d: Dialect| { let t = chanfmt::text(d, words); match link { Some((label, url)) => format!("{t}\n\n{}", chanfmt::link(d, label, url)), None => t } };
    Part::Set { html: one(crate::channels::dialect(&ch.kind)), plain: one(Dialect::Plain) }
}
/// The messages `o` is made of, when it goes to `to`: always the same ones for the same way. (Whoever reads it in another place than where he asked has the question before it; so has he, where an answer that is not the only one owed cannot be a reply to its own.)
fn parts(ch: &Channel, o: &Out, to: Option<&str>) -> Vec<Part> {
    let bare = o.place.as_deref() == to && (ch.kind != slack::KIND || o.reply.is_none() || o.thread.is_some());
    let quote = if bare { "" } else { o.body["quote"].as_str().unwrap_or("") };
    // (what made him speak first stands over his words)
    if o.kind == "answer" { return text::parts_for(takes(ch), o.body["md"].as_str().unwrap_or(""), o.body["why"].as_str().unwrap_or(quote), o.way == "plain") }
    if o.kind == "file" { return msgfiles::parts(o) }
    if o.kind == "note" && ch.kind == slack::KIND { return vec![slack::state(&o.body)] }
    let words = o.body["text"].as_str().unwrap_or("");
    let words = if quote.is_empty() { words.to_string() } else { format!("{}: {words}", crate::i18n::quoted(&crate::botitems::line(quote, 160))) };
    vec![set(ch, &words, o.body["link"][0].as_str().zip(o.body["link"][1].as_str()))]
}

// ---------- one message ----------

/// What came of one look at what waits.
enum Went { /// it moved: there may be more of it
    On, /// it waits, and what stands behind it in that place
    Held, /// everything in this chat waits
    All }

/// What nobody has answered for in this chat is found there, or known not to have come, before anything else goes: one message alone may be in doubt, or the next one that is looked for would be taken for it. A part of what waits is taken, and the rest of it goes when its time comes; one of
/// what was given up has gone after all; a message of state nobody needs any more goes. A notice is known for one of ours, and that is all.
/// `room` — where the next one goes, at a messenger whose messages carry a key of ours (Slack): there none is taken for another, and one in doubt in another room, whose history may not be given for hours, keeps nobody waiting. It is looked for when its own time comes; one that is tried no more is looked for in passing, and once a minute at most.
pub async fn settle(app: &App, ch: &Channel, at: &str, room: Option<&str>, now: i64) -> Result<(), No> {
    let store = |e: anyhow::Error| No::Later(None, format!("{e:#}"));
    // (two channels may share a chat)
    let same = json!(crate::channels::channels(app).iter().filter(|c| c.at() == at).map(|c| c.id.as_str()).collect::<Vec<_>>()).to_string();
    let mut paced = false;
    loop {
        let (lost, all) = app.store.read(|c| Ok((rows::top(c, at)?.lost, rows::outs(c, "flying IS NOT NULL AND channel IN (SELECT value FROM json_each(?1)) ORDER BY flying, id", &[&same])?.into_iter().map(|o| Ok((went_to(c, &o)?, o))).collect::<anyhow::Result<Vec<_>>>()?))).map_err(store)?;
        let here = |to: &Option<String>| room.is_none_or(|r| r == room_of(ch, to));
        let (to, o) = all.into_iter().find(|(to, o)| here(to) || o.state != "waiting" && o.next_at <= now).unzip();
        let to: Option<String> = to.flatten();
        if lost.is_none() && o.is_none() { return Ok(()) }
        // (what was on its way a moment ago is there by now, or never will be)
        if !std::mem::replace(&mut paced, true) { app.channels.msgr.pace(at, PACE).await; }
        let Some(mut o) = o.filter(|o| lost.is_none_or(|n| n > o.flying.unwrap_or(0))) else {
            // (each time from the one that was found on: those we know of are kept to a number, and an old one is not)
            let mut from = lost.unwrap_or(0);
            while let Some(n) = landed(app, ch, &To::default(), &Doubt { floor: from, now, part: None }, &Value::Null).await? { app.store.tx(|c| rows::known(c, at, n.n)).map_err(store)?; from = n.n; }
            app.store.tx(|c| rows::found(c, at)).map_err(store)?;
            continue
        };
        let all = parts(ch, &o, to.as_deref());
        let n = match landed(app, ch, &To { place: to.as_deref(), thread: thread_of(&o, &to), key: &key_of(&o), bot: &o.bot, quiet: o.kind == "note", ..Default::default() }, &Doubt { floor: o.flying.unwrap_or(0), now: if ch.kind == slack::KIND { slack::theirs(app, now) } else { now }, part: all.get(o.taken.len()) }, &o.body["buttons"]).await {
            Ok(n) => n,
            Err(_) if !here(&to) => { o.next_at = now + 60_000; app.store.tx(|c| rows::keep(c, &o)).map_err(store)?; continue }
            Err(no) => return Err(no),
        };
        o.flying = None;
        match n {
            Some(n) if o.state == "gone" => {
                if o.kind == "note" { remove(app, ch, &n.id).await?; }
                // (nobody takes an answer to it any more: it has no button that would do nothing)
                else if let Some(p) = all.first().filter(|_| o.body["buttons"].as_array().is_some_and(|b| !b.is_empty())) { match put(app, ch, &n.id, p, &Value::Null).await { Ok(_) | Err(No::Never(..)) => {} Err(no) => return Err(no) } }
                o.taken.push(n.id.clone());
                app.store.tx(|c| { if n.n > 0 { rows::known(c, at, n.n)?; } rows::keep(c, &o)?; rows::rewrite(c, o.id, &json!({})) }).map_err(store)?;
            }
            Some(n) => { let last = o.taken.len() + 1 >= all.len(); if let Went::All = took(app, ch, o, to, Some(n), last, now) { return Err(No::Later(None, said!("the storage cannot be written").into())) } }
            // (it goes once more: a second copy is better than silence, should it have been missed)
            None => { o.unsure = true; app.store.tx(|c| { rows::keep(c, &o)?; if o.state == "gone" { rows::rewrite(c, o.id, &json!({}))?; } Ok(()) }).map_err(store)? }
        }
    }
}

/// Where `o` was sent to, whether he reads there now or not.
fn went_to(c: &rusqlite::Connection, o: &Out) -> anyhow::Result<Option<String>> { Ok(rows::places(c, "channel = ?1", &[&o.channel])?.into_iter().find(|p| !o.bot.is_empty() && p.bot == o.bot).and_then(|p| p.place).or_else(|| o.place.clone())) }
/// The room of Slack that is.
fn room_of<'a>(ch: &'a Channel, to: &'a Option<String>) -> &'a str { to.as_deref().unwrap_or(&ch.slack.dm) }
/// … for somebody who has to know now what became of message `o`.
pub async fn looked(app: &App, ch: &Channel, o: &Out, now: i64) -> Result<(), No> {
    let at = ch.at();
    let line = app.channels.msgr.line(&at);
    let _one = line.lock().await;
    if app.store.read(|c| rows::top(c, &at)).is_ok_and(|t| t.hold > now) { return Err(No::Later(None, said!("{} asks to wait", if ch.kind == slack::KIND { "Slack" } else { "Telegram" }).into())) }
    let to = app.store.read(|c| went_to(c, o)).map_err(|e| No::Later(None, format!("{e:#}")))?;
    settle(app, ch, &at, (ch.kind == slack::KIND).then(|| room_of(ch, &to)), now).await
}

/// The thread `o` goes into: that of the place it was said in, and of no other.
fn thread_of<'a>(o: &'a Out, to: &Option<String>) -> Option<&'a str> { o.thread.as_deref().filter(|_| o.place == *to) }
/// The key of the next part of `o`, by which it is known there for no other. (Its number is in it: a word sent once more from the app has another end under the same name.)
fn key_of(o: &Out) -> String { format!("{}/{}/{}/{}", o.channel, o.id, o.key, o.taken.len()) }
/// The next part of `o` goes to topic `to`.
async fn one(app: &Arc<App>, ch: &Channel, o: Out, to: Option<String>, now: i64) -> Went {
    let at = ch.at();
    let line = app.channels.msgr.line(&at);
    let _one = line.lock().await;
    let Ok(top) = app.store.read(|c| rows::top(c, &at)) else { return Went::All };
    if top.hold > now { return Went::All }
    let looked = settle(app, ch, &at, (ch.kind == slack::KIND).then(|| room_of(ch, &to)), now).await;
    // (what was looked for may have been this very one, just now or by a notice that had the line before: what is written down of it now counts, whatever came of the look)
    let Ok(Some(mut o)) = app.store.read(|c| rows::out(c, o.id)) else { return Went::All };
    if o.state != "waiting" { return Went::On }
    if let Err(no) = looked { return later(app, ch, o, &no, now) }
    if o.kind == "note" && !app.store.read(|c| rows::word(c, o.word)).is_ok_and(|w| w.is_some_and(|w| w.state != "done")) { o.state = "gone".into(); return kept(app, &o, Went::On) }
    // (that was the last try, and it has not come)
    if o.tries as usize > AGAIN_S.len() && !lasting(&o) { let no = No::Later(None, o.error.clone().unwrap_or_default()); return failed(app, ch, o, &no, now) }
    let (all, buttons) = (parts(ch, &o, to.as_deref()), o.body["buttons"].clone());
    let i = o.taken.len();
    let Some(part) = all.get(i) else { return took(app, ch, o, to, None, true, now) };
    match msgfiles::text_of(app, &o).as_deref() { Some("failed") => { (o.state, o.done_at) = ("failed".into(), Some(now)); return kept(app, &o, Went::On) } Some(_) => return Went::Held, None => {} }
    if i == 0 && o.kind != "note" && o.kind != "file" && o.word != 0 { match makes_way(app, ch, &o).await { Ok(Some(n)) => return took(app, ch, o, to, Some(n), true, now), Ok(None) => {}
        // (an answer waits for no line: one that is not taken away now goes when it can, `post`. But the end of a word he has stopped may stand there already, in the place of its line)
        Err(no) if o.body["stopped"] != true && !matches!(no, No::Later(Some(_), _)) => tracing::info!("channel “{}”: the line of state was not removed: {}", ch.name, no.words()),
        Err(no) => return later(app, ch, o, &no, now),
    } }
    let floor = if ch.kind == slack::KIND { slack::theirs(app, now) } else { match app.store.read(|c| rows::top(c, &at)) { Ok(t) => t.top, Err(_) => return Went::All } };
    o.flying = Some(floor);
    if app.store.tx(|c| rows::keep(c, &o)).is_err() { return Went::All }
    if ch.kind == slack::KIND { app.channels.msgr.pace(&format!("{at}/{}", to.as_deref().unwrap_or("")), PACE).await; app.channels.msgr.pace(&at, PACE_ALL).await; } else { app.channels.msgr.pace(&at, PACE).await; }
    // (an answer is a reply to its own question where that stands; in another place it has it quoted)
    let (under, over) = match o.kind == "file" && i == 0 { true if ch.kind == slack::KIND => (None, msgfiles::over(app, &o)), true => (msgfiles::under(app, &o), None), false => (None, None) };
    let reply = o.reply.as_deref().filter(|_| i == 0 && o.place == to).or(under.as_deref());
    let calls = i == 0 && ch.kind == slack::KIND && slack::calls(app, &o, now);
    let r = send(app, ch, &To { place: to.as_deref(), thread: thread_of(&o, &to), reply, bot: &o.bot, key: &key_of(&o), quiet: o.kind == "note" || o.body["quiet"] == true, calls, over: over.as_deref().unwrap_or("") }, part, &buttons).await;
    match r { Ok(n) => took(app, ch, o, to, Some(n), i + 1 >= all.len(), now), Err(no) => again(app, ch, o, to, no, now) }
}
/// The line of state of word `word` is written anew there, as its record has it now — unless it has made way for the end meanwhile.
pub async fn says(app: &App, ch: &Channel, word: i64) {
    let line = app.channels.msgr.line(&ch.at());
    let _one = line.lock().await;
    let Some(o) = app.store.read(|c| rows::outs(c, "key = ?1 AND state = 'sent'", &[&rows::note_key(word)])).ok().and_then(|mut l| l.pop()) else { return };
    // (an answer waits for no line for long)
    if let (Some(n), Some(p)) = (o.taken.first(), parts(ch, &o, o.place.as_deref()).first()) { if let Ok(Err(No::Later(Some(s), _))) = tokio::time::timeout(SAYS_WAIT, put(app, ch, n, p, &o.body["buttons"])).await { app.channels.msgr.live.slower(&ch.at(), s); } }
}
/// The line of state of the word whose end `o` is makes way for it. The number of that line, when it is the end itself: the word was stopped, and it says so in its place.
async fn makes_way(app: &App, ch: &Channel, o: &Out) -> Result<Option<Sent>, No> {
    let store = |e: anyhow::Error| No::Later(None, format!("{e:#}"));
    let Some(mut n) = app.store.read(|c| rows::outs(c, "key = ?1 AND state IN ('waiting', 'sent')", &[&rows::note_key(o.word)])).map_err(store)?.pop() else { return Ok(None) };
    let there = n.taken.first().cloned();
    n.state = "gone".into();
    let mut end = None;
    if let Some(m) = there {
        if o.body["stopped"] == true && edit(app, ch, &m, o.body["text"].as_str().unwrap_or(""), &Value::Null).await? { (end, n.taken) = (Some(Sent { n: m.parse().unwrap_or(0), id: m }), vec![]); }
        // (nor may it stay as it is where nothing that stands there may be written anew: it would say for ever that he works)
        else { remove(app, ch, &m).await?; }
    }
    app.store.tx(|c| rows::keep(c, &n)).map_err(store)?;
    Ok(end)
}
fn kept(app: &App, o: &Out, went: Went) -> Went { match app.store.tx(|c| rows::keep(c, o)) { Ok(()) => went, Err(e) => { tracing::warn!("messengers: {e:#}"); Went::All } } }
/// Part `n` of `o` is there; with the last of them (`last`) it has gone.
fn took(app: &App, ch: &Channel, mut o: Out, to: Option<String>, n: Option<Sent>, last: bool, now: i64) -> Went {
    if let Some(n) = &n { o.taken.push(n.id.clone()); }
    (o.flying, o.tries, o.next_at, o.error) = (None, 0, 0, None);
    if last { (o.state, o.done_at) = ("sent".into(), Some(now)); }
    let done = app.store.tx(|c| {
        rows::keep(c, &o)?;
        if let Some(n) = n.as_ref().filter(|n| n.n > 0) { rows::known(c, &ch.at(), n.n)?; }
        if let Some(p) = &to { c.execute("UPDATE msgr_places SET again = 0 WHERE channel = ?1 AND place = ?2 AND again = 1", params![ch.id, p])?; }
        if !last { return Ok(None) }
        // (what was said is in the chat; here the start of it is enough)
        if o.kind == "answer" { rows::rewrite(c, o.id, &json!({ "md": o.body["md"].as_str().unwrap_or("").chars().take(START).collect::<String>(), "cut": o.body["cut"], "quote": o.body["quote"] }))?; }
        c.execute("UPDATE msgr_asks SET message = ?3 WHERE channel = ?1 AND 'q:' || channel || ':' || key = ?2", params![ch.id, o.key, o.taken.first()])?;
        if o.kind == "file" { return msgfiles::went(c, &o) }
        if o.kind == "note" || o.word == 0 || rows::is_late(&o) { return Ok(None) }
        c.execute("UPDATE msgr_words SET went = 'sent', went_at = ?2, error = NULL WHERE id = ?1 AND state = 'done'", params![o.word, now])?;
        rows::word(c, o.word)
    });
    if n.is_some() { app.channels.msgr.went(&ch.at()); }
    if last && o.kind == "file" && done.is_ok() { msgfiles::gone(app, &o); }
    match done { Ok(w) => { if let Some(w) = w { app.hub.messenger_changed(&w.workspace, &w.chat); } Went::On } Err(e) => { tracing::warn!("messengers: {e:#}"); Went::All } }
}
/// It did not go.
fn again(app: &App, ch: &Channel, mut o: Out, to: Option<String>, no: No, now: i64) -> Went {
    // (he has pressed a button under it meanwhile: it is there)
    if app.store.read(|c| rows::out(c, o.id)).is_ok_and(|x| x.is_some_and(|x| x.state == "sent")) { return Went::On }
    // (when nobody has answered for it, it is looked for before it goes again)
    if !matches!(no, No::Unheard(_)) { o.flying = None; }
    match &no {
        No::Place(_) => {
            let p = to.as_deref().unwrap_or("");
            let made = app.store.tx(|c| {
                rows::keep(c, &o)?;
                let mine = rows::places(c, "channel = ?1 AND place = ?2", &[&ch.id, &p])?.pop();
                let anew = match &mine { Some(x) => rows::lost(c, &ch.id, &x.bot, p)?, None => false };
                // (it was said to a place, not to a bot — "Notifications", the topic of one who is no more —: what is to be said of it is said outside the
                // topics)
                Ok(if mine.is_some_and(|x| x.bot == o.bot && !o.bot.is_empty()) { anew } else { c.execute("UPDATE msgr_out SET place = NULL WHERE id = ?1 AND place IS NOT NULL", [o.id])? > 0 })
            });
            return match made { Ok(true) => Went::On, Ok(false) => failed(app, ch, o, &no, now), Err(_) => Went::All }
        }
        // (it does not take the answer as it is, or knows no such messages: the way of before)
        No::Never(code, _) if !matches!(*code, 401 | 403 | KEY) && o.kind == "answer" && o.way.is_empty() && o.taken.is_empty() => { tracing::info!("channel “{}”: the answer goes the old way: {}", ch.name, no.words()); o.way = "plain".into(); return kept(app, &o, Went::On) }
        // (it was up, and is there no more: nobody has said how long that is kept. It goes up anew)
        No::Never(0, w) if o.kind == "file" && o.body["up"].is_string() && w.contains("file_not_found") => { if let Some(b) = o.body.as_object_mut() { b.remove("up"); } let body = o.body.clone(); if app.store.tx(|c| rows::rewrite(c, o.id, &body)).is_err() { return Went::All } return later(app, ch, o, &No::Later(None, w.clone()), now) }
        // (nor a picture: it goes as the file it is)
        No::Never(code, _) if !matches!(*code, 401 | 403 | KEY) && o.kind == "file" && o.taken.is_empty() && msgfiles::no_picture(&mut o) => { let body = o.body.clone(); return if app.store.tx(|c| rows::rewrite(c, o.id, &body)).is_ok() { kept(app, &o, Went::On) } else { Went::All } }
        No::Never(..) => return failed(app, ch, o, &no, now),
        No::Later(..) | No::Unheard(_) => {}
    }
    later(app, ch, o, &no, now)
}
/// Whose word it is, and what a bot asks: he is asked as long as that is open, for nothing else would tell him there that he is waited for.
fn lasting(o: &Out) -> bool { ["who:", "q:"].iter().any(|k| o.key.starts_with(k)) }
/// … now: it is tried again after a while, as the notices are, and so many times. (The last one may have come, though nobody says so: it is looked for once more before it is said that it has not.)
fn later(app: &App, ch: &Channel, mut o: Out, no: &No, now: i64) -> Went {
    let (held, after) = match no { No::Later(Some(s), _) => (true, (*s).clamp(1, 900) as i64), _ => (false, 0) };
    o.tries += 1;
    let (n, most) = (o.tries as usize, AGAIN_S.len());
    if n > most && !lasting(&o) && !(n == most + 1 && o.flying.is_some()) { return failed(app, ch, o, no, now) }
    (o.next_at, o.error) = (now + 1000 * after.max(if n > most && !lasting(&o) { LOOK_AGAIN_S } else { AGAIN_S[n.min(most) - 1] }), Some(short(no)));
    let wrote = app.store.tx(|c| { rows::keep(c, &o)?; if held { rows::hold(c, &ch.at(), now + 1000 * after)?; } Ok(()) });
    if held || wrote.is_err() { Went::All } else { Went::Held }
}
fn short(no: &No) -> String { crate::botitems::line(&no.words(), 200) }
/// It will not go: the app says so under the answer, and tells of the turn in its own ways after all (msgrun.rs, job `unsent`).
fn failed(app: &App, ch: &Channel, mut o: Out, no: &No, now: i64) -> Went {
    tracing::warn!("channel “{}”: it did not go: {}", ch.name, no.words());
    (o.state, o.error, o.done_at) = (if o.kind == "note" { "gone" } else { "failed" }.into(), Some(short(no)), Some(now));
    let done = app.store.tx(|c| {
        rows::keep(c, &o)?;
        if o.kind == "file" { return msgfiles::not_gone(c, ch, &o, now).map(|_| None) }
        if o.kind == "note" || o.word == 0 { return Ok(None) }
        let Some(w) = rows::word(c, o.word)?.filter(|w| w.state == "done") else { return Ok(None) };
        // (what came behind the answer says nothing of the answer itself)
        let late = rows::is_late(&o);
        if !late { c.execute("UPDATE msgr_words SET went = 'failed', went_at = ?2, error = ?3 WHERE id = ?1", params![w.id, now, o.error])?; }
        rows::work(c, &Job { channel: ch.id.clone(), kind: "unsent".into(), data: json!({ "word": w.id, "late": late, "answer": o.kind == "answer", "text": o.body["md"].as_str().or(o.body["text"].as_str()).unwrap_or("").chars().take(1_000).collect::<String>() }), at: now, ..Default::default() })?;
        Ok(Some(w))
    });
    match done { Ok(w) => { if let Some(w) = w { app.hub.messenger_changed(&w.workspace, &w.chat); } msgrun::wake(app); Went::On } Err(e) => { tracing::warn!("messengers: {e:#}"); Went::All } }
}

// ---------- a pass ----------

/// Where `o` goes now; Err — his topic is being made, or he is not in the channel yet: it waits for that.
fn place_of(all: &[Place], o: &Out) -> Result<Option<String>, ()> {
    match all.iter().find(|p| !o.bot.is_empty() && p.bot == o.bot) { Some(p) if p.place.is_some() => if slack::unready(p) { Err(()) } else { Ok(p.place.clone()) }, Some(p) if p.answers => Err(()), _ => Ok(o.place.clone()) }
}
/// So long an answer waits for a topic the messenger does not let us make; then it has not gone.
const NO_PLACE_MS: i64 = 15 * 60_000;
/// What goes first of what waits in different topics: the ends of his words, whoever's they are; then the lines; then what the bots ask him — one that asks without end keeps nobody's answer waiting.
fn rank(o: &Out) -> u8 { if o.kind == "file" { 3 } else if o.kind != "note" && o.word != 0 { 0 } else if o.key.starts_with("q:") { 2 } else { 1 } }
/// Everything that is to go to the chat of `ch` by `now`: its topics first, then what waits, each part by itself.
pub async fn post(app: &Arc<App>, ch: &Channel, now: i64) {
    places(app, ch, now).await;
    let (mut held, mut tried): (HashSet<String>, HashSet<i64>) = Default::default();
    // (a file of Slack's that has not gone up yet keeps nobody waiting but the lines about the other files of its text: `carry`)
    let below = |o: &Out| ch.kind == slack::KIND && o.kind == "file" && !o.body["up"].is_string() && msgfiles::text_of(app, o).as_deref() != Some("failed");
    'more: loop {
        let Ok((waiting, all)) = app.store.read(|c| Ok((rows::outs(c, "channel = ?1 AND state = 'waiting' ORDER BY id", &[&ch.id])?, rows::places(c, "channel = ?1", &[&ch.id])?))) else { return };
        // the first that may go in each topic; and of those one at a time, for a chat takes no more
        let (mut first, mut next): (HashSet<String>, Option<(u8, Out, Option<String>, String, bool)>) = (held.clone(), None);
        let mut goes_up: HashSet<String> = HashSet::new();
        for o in waiting {
            let of = o.body["of"].as_str().unwrap_or("");
            if below(&o) { if o.next_at <= now { goes_up.insert(of.into()); } continue }
            if o.kind == "line" && goes_up.contains(of) { continue }
            let to = place_of(&all, &o);
            let key = match &to { Ok(p) => format!("#{}", p.as_deref().unwrap_or("")), Err(()) => o.bot.clone() };
            // (a line of state, and what he is asked, hold back nothing)
            let aside = o.kind == "note" || lasting(&o) || o.kind == "file" && o.next_at > now;
            if first.contains(&key) || tried.contains(&o.id) || aside && (to.is_err() || o.next_at > now) { continue }
            if to.is_err() && now - o.at > NO_PLACE_MS {
                let why = app.store.read(|c| Ok(all.iter().find(|p| p.bot == o.bot).and_then(|p| p.error.clone()).or(rows::chat(c, &ch.id)?.error))).ok().flatten();
                if let Some(w) = why { failed(app, ch, o, &No::Place(said!("the bot has no {}: {w}", if ch.kind == slack::KIND { said!("channel") } else { said!("topic") }).into()), now); continue 'more }
            }
            if !aside { first.insert(key.clone()); }
            if to.is_err() || o.next_at > now { continue }
            let rank = rank(&o);
            if next.as_ref().is_none_or(|n| rank < n.0) { next = Some((rank, o, to.unwrap_or(None), key, aside)); }
        }
        let Some((_, o, to, key, aside)) = next else { break };
        let (made, id) = (all.iter().filter(|p| p.place.is_some()).count(), o.id);
        match one(app, ch, o, to, now).await {
            Went::On => if app.store.read(|c| rows::places(c, "channel = ?1 AND place IS NOT NULL", &[&ch.id])).is_ok_and(|l| l.len() < made) { places(app, ch, now).await; },
            Went::Held => { if !aside { held.insert(key); } tried.insert(id); }
            Went::All => return,
        }
    }
    // the line of state of a word whose end is told elsewhere, or nowhere, goes too
    let over = app.store.read(|c| rows::outs(c, "channel = ?1 AND kind = 'note' AND state = 'sent' AND next_at <= ?2 AND word NOT IN (SELECT id FROM msgr_words WHERE state != 'done') AND NOT EXISTS (SELECT 1 FROM msgr_out o WHERE o.word = msgr_out.word AND o.state = 'waiting')", &[&ch.id, &now])).unwrap_or_default();
    for mut o in over {
        let r = match o.taken.first() { Some(n) => remove(app, ch, n).await, None => Ok(()) };
        o.tries += 1;
        // (it says that he works, and has a button: it is tried for as long as anybody may see it there)
        if r.is_ok() || now - o.at > crate::botinbox::DAY_MS { o.state = "gone".into(); } else { o.next_at = now + 1000 * AGAIN_S[(o.tries as usize - 1).min(AGAIN_S.len() - 1)]; }
        if let Went::All = kept(app, &o, Went::On) { return }
    }
}

/// The bytes of the files that wait to go to channel `ch` of Slack go up side by side with everything else: a film takes its time, and every answer of every bot would wait behind it. Nothing of that is there before it is shown, which is a request as any (`one`). One after another; what goes wrong is tried again as a message is.
pub async fn carry(app: &Arc<App>, ch: &Channel, now: i64) {
    let mut tried: HashSet<i64> = HashSet::new();
    loop {
        if app.store.read(|c| rows::top(c, &ch.at())).map_or(true, |t| t.hold > now) { return }
        let Ok(waiting) = app.store.read(|c| rows::outs(c, "channel = ?1 AND kind = 'file' AND state = 'waiting' AND flying IS NULL AND next_at <= ?2 AND json_extract(body, '$.up') IS NULL ORDER BY id", &[&ch.id, &now])) else { return };
        let Some(o) = waiting.into_iter().find(|o| !tried.contains(&o.id) && msgfiles::text_of(app, o).is_none()) else { return };
        tried.insert(o.id);
        let r = slack::carry(app, ch, o.body["file"].as_str().unwrap_or(""), o.body["name"].as_str().unwrap_or("")).await;
        // (that has taken its time: the dialogue may be off by now, or somebody has sent it once more)
        let Ok(Some(mut o)) = app.store.read(|c| rows::out(c, o.id)) else { return };
        if o.state != "waiting" || o.flying.is_some() { continue }
        match r {
            Ok(id) => { o.body["up"] = json!(id); if app.store.tx(|c| rows::rewrite(c, o.id, &o.body)).is_err() { return } }
            Err(no) => if let Went::All = again(app, ch, o, None, no, now) { return },
        }
        msgrun::wake(app);
    }
}

/// The name a bot's topic has: his own, and with his workspace when another one there is called the same.
pub fn name_of(b: &bots::Bot, all: &[&bots::Bot]) -> String {
    let same = |x: &bots::Bot| x.id != b.id && x.name.trim().to_lowercase() == b.name.trim().to_lowercase();
    telegram::topic_name(&if all.iter().any(|x| same(x)) { format!("{} · {}", b.name.trim(), b.workspace) } else { b.name.clone() })
}
pub const NOTICES: crate::i18n::Text = text!("Notifications");
fn pause(tries: i64) -> i64 { (1000 * AGAIN_S.get((tries - 1).max(0) as usize).copied().unwrap_or(i64::MAX / 2000)).min(LONGEST_MS) }
/// A place as it is now: where, what it is called there, the name it was made ready for (msgrows.rs `Place`).
#[derive(Debug, Clone, PartialEq)]
pub struct Made { pub place: String, pub name: String, pub laid: String }
/// The chat of `ch` is laid out, and its topics are there under the names the bots have. What does not go is tried again, less and less often, and the card of the channel says why.
async fn places(app: &Arc<App>, ch: &Channel, now: i64) {
    let at = ch.at();
    let Ok((chat, top)) = app.store.read(|c| Ok((rows::chat(c, &ch.id)?, rows::top(c, &at)?))) else { return };
    if top.hold > now { return }
    let hold = |no: &No| if let No::Later(Some(s), _) = no { let _ = app.store.tx(|c| rows::hold(c, &at, now + 1000 * (*s).clamp(1, 900) as i64)); };
    // (Slack's is laid out by the app of his own (slack.rs `manifest`); a channel is made there, and then he is asked into it: what has come of the first is written down before the second)
    if ch.kind == slack::KIND { topics(app, ch, &at, now).await; return topics(app, ch, &at, now).await }
    if chat.ready < telegram::LAID {
        if chat.next_at > now { return }
        let r = telegram::lay_out(app, ch).await;
        let (ready, tries) = (if r.is_ok() { telegram::LAID } else { chat.ready }, if r.is_ok() { 0 } else { chat.tries + 1 });
        let _ = app.store.tx(|c| Ok(c.execute("INSERT INTO msgr_chats (channel, ready, tries, next_at, error) VALUES (?1,?2,?3,?4,?5) ON CONFLICT (channel) DO UPDATE SET ready = excluded.ready, tries = excluded.tries, next_at = excluded.next_at, error = excluded.error", params![ch.id, ready, tries, if tries > 0 { now + pause(tries) } else { 0 }, r.as_ref().err().map(short)])?));
        app.hub.notify_changed();
        if let Err(no) = r { tracing::warn!("channel “{}”: the topics were not turned on: {}", ch.name, no.words()); return hold(&no) }
    }
    topics(app, ch, &at, now).await
}
async fn topics(app: &Arc<App>, ch: &Channel, at: &str, now: i64) {
    let slack = ch.kind == slack::KIND;
    let hold = |no: &No| if let No::Later(Some(s), _) = no { let _ = app.store.tx(|c| rows::hold(c, at, now + 1000 * (*s).clamp(1, 900) as i64)); };
    let (Ok(all), Ok(mine)) = (bots::listed(app), app.store.read(|c| rows::places(c, "channel = ?1 ORDER BY at, bot", &[&ch.id]))) else { return };
    let there: Vec<&bots::Bot> = all.iter().filter(|b| mine.iter().any(|p| p.bot == b.id)).collect();
    for p in mine.iter().filter(|p| p.next_at <= now) {
        // (the notices keep the name their place was given: a language chosen later is no reason to call it anew)
        let (name, colour) = if p.bot.is_empty() { (if NOTICES.is(&p.name) { p.name.clone() } else { NOTICES.to_string() }, telegram::colour("")) } else { let Some(b) = there.iter().find(|b| b.id == p.bot) else { continue }; let n = name_of(b, &there); (if slack { slack::room_name(b) } else { n }, telegram::colour(&b.avatar)) };
        let r = match &p.place {
            None if p.answers || p.bot.is_empty() => make(app, ch, at, p, &name, colour, now).await,
            Some(_) if slack && !p.bot.is_empty() && slack::wants(app, p, &name) => slack::ready(app, ch, p, &name).await,
            Some(place) if !slack && p.name != name => telegram::rename_place(app, ch, place, &name).await.map(|()| topic(place.clone(), &name)),
            _ => continue,
        };
        let r = match r {
            Err(No::Place(_)) => { let was = p.place.as_deref().unwrap_or(""); let _ = app.store.tx(|c| rows::lost(c, &ch.id, &p.bot, was)); msgrun::wake(app); continue }
            r => r,
        };
        let tries = if r.is_ok() { 0 } else { p.tries + 1 };
        // (nobody has answered whether it was made: the row says since when, and it is looked for first)
        let _ = app.store.tx(|c| match &r {
            Ok(m) => {
                if slack { if p.place.is_none() { slack::made(app, c, ch, &m.place, now)?; } } else if let Ok(n) = m.place.parse() { rows::known(c, at, n)?; }
                Ok(c.execute("UPDATE msgr_places SET place = ?3, name = ?4, laid = ?5, flying = NULL, tries = 0, next_at = 0, error = NULL WHERE channel = ?1 AND bot = ?2", params![ch.id, p.bot, m.place, m.name, m.laid])?)
            }
            Err(no) => Ok(c.execute("UPDATE msgr_places SET flying = CASE WHEN ?6 THEN flying ELSE NULL END, tries = ?3, next_at = ?4, error = ?5 WHERE channel = ?1 AND bot = ?2", params![ch.id, p.bot, tries, now + pause(tries), short(no), matches!(no, No::Unheard(_))])?),
        });
        app.hub.notify_changed();
        if let Err(no) = r { tracing::warn!("channel “{}”: the place “{name}”: {}", ch.name, no.words()); hold(&no); if matches!(no, No::Later(Some(_), _)) { return } }
    }
}
/// A topic of Telegram is nothing but its name.
fn topic(place: String, name: &str) -> Made { Made { place, name: name.into(), laid: String::new() } }
async fn make(app: &App, ch: &Channel, at: &str, p: &Place, name: &str, colour: i64, now: i64) -> Result<Made, No> {
    let store = |e: anyhow::Error| No::Later(None, format!("{e:#}"));
    let line = app.channels.msgr.line(at);
    let _one = line.lock().await;
    // (a channel nobody has told us of has nobody in it but the app: he sees none of it, and another one is made)
    if ch.kind == slack::KIND { app.channels.msgr.pace(at, PACE).await; return slack::make_place(app, ch, p.bot.is_empty(), name).await }
    if let Some(floor) = p.flying {
        // (nobody answers this time either: what was made then is to be looked for still)
        match telegram::placed(app, ch, floor, name).await { Ok(Some(place)) => return Ok(topic(place, name)), Ok(None) => {} Err(no) => { if let No::Later(Some(s), _) = &no { let _ = app.store.tx(|c| rows::hold(c, at, now + 1000 * (*s).clamp(1, 900) as i64)); } return Err(No::Unheard(no.words())) } }
    }
    app.store.tx(|c| { let top = rows::top(c, at)?.top; Ok(c.execute("UPDATE msgr_places SET flying = ?3 WHERE channel = ?1 AND bot = ?2", params![ch.id, p.bot, top])?) }).map_err(store)?;
    app.channels.msgr.pace(at, PACE).await;
    telegram::make_place(app, ch, name, colour).await.map(|place| topic(place, name))
}
