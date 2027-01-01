//! The dialogue of the owner with his bots in a messenger: a word he has said there becomes a record of the host's inbox, the very way of a message out of the app
//! — the order, the tries, the wake of a stopped workspace are botinbox.rs —, and what the bot says to it, or why he does not, goes back into the topic it came
//! from — in Slack the channel, the thread. Who hears and who sends is telegram.rs and slack.rs, what goes out and in what order msgpost.rs, the tables msgrows.rs.
//!
//! **Every word has one end**: an answer, or one line that says why there is none. `word` is told by the adapter that the turn of its number has ended, and reads the answer as the rooms do (chatword.rs); `mend` finds the records nothing will come
//! of. `finish` writes the end down in one change — what goes out, the word, the record that waits for nothing any more —, and a second end of the same word changes nothing. So the service may fall at any point, and every step here may be done
//! once more.
//!
//! **What a command asks for** (`msgr_jobs`) is done by the service itself: nothing of it reaches a model, none of it wakes a workspace.
//!
//! **Files, voice, and what a bot says first** are modules of their own: a word with files or spoken goes through msgfiles.rs before it is given (`hand`), the files a bot's text names are looked for by a job made with it (`finish`, `late`), and what he says of his own accord is found by msgfirst.rs.
//!
//! **The owner is told once.** A turn asked for in a messenger is answered there: no push and no notice of its end (`asked_there`, asked by push.rs and channels.rs) — unless the answer did not go (`unsent`).
use crate::botinbox::{self, Entry, Turn};
use crate::bots::{self, Bot};
use crate::channels::{self, Channel};
use crate::chatword::{self, Asked, Back, Came, End, Stills, Which};
use crate::flowchat::Off;
use crate::msgpost::{self, No};
use crate::msgrows::{self as rows, Ask, Job, Out, Piece, Place, Word};
use crate::msgtext as text;
use crate::{msgfiles, roomread, slack, App, ApiError};
use anyhow::Result;
use axum::extract::{Path, State};
use axum::Json;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TICK: Duration = Duration::from_secs(1);
/// "Who is this for?" waits so long for a press; then the word goes to nobody.
const ASKED_MS: i64 = 86_400_000;
/// An end that does not read, though the workspace answers, is given up after so long; so is a main chat that does not open.
const UNREAD_MS: i64 = 600_000;
const OPEN_MS: i64 = 120_000;
/// A word that was said so long ago — the messenger has kept it while the service was down — is as old as it is: a workspace the owner has stopped since is not woken by it (botwake.rs `recorded`).
const OLD_MS: i64 = 60_000;
/// So many questions of one bot stand in his topic within an hour.
const ASKS_AN_HOUR: i64 = 20;
/// Whose turn has ended is asked for so long after its end.
const TOLD_MS: i64 = 600_000;
/// What has come of what he had left at work when he answered is told there for so long.
pub(crate) const LEAVES_MS: i64 = 86_400_000;
/// A job that does not go is tried again after so long, so many times.
pub(crate) const JOB_AGAIN: [i64; 5] = [1_000, 5_000, 15_000, 30_000, 60_000];
/// … then, where it must be done, as often as that, for a day.
const LONG_AGAIN: i64 = 600_000;

/// What is kept in memory of it; nothing a restart would lose.
#[derive(Default)]
pub struct Messengers {
    /// one listener of a token, one sender in a chat; when the last message went into each
    ears: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    lines: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    paced: Mutex<HashMap<String, tokio::time::Instant>>,
    /// how many of ours have gone into each
    went: Mutex<HashMap<String, u64>>,
    /// what time the messenger had when it answered last, and when that was
    theirs: Mutex<Option<(std::time::Instant, i64)>>,
    /// the words that were said and are not believed yet (chatword.rs); those whose end does not read, and since when the workspace refuses it
    still: Stills,
    unread: Mutex<HashMap<i64, Option<i64>>>,
    /// when it was looked for last where a word stands, by the word
    looked: Mutex<HashMap<i64, i64>>,
    /// the chats in which something was left at work when an answer went (`behind`)
    behind: Mutex<HashMap<String, Behind>>,
    /// since when the main chat of a bot is being opened for a word, by the word
    opening: Mutex<HashMap<i64, i64>>,
    /// the work under way (`beat`)
    busy: Mutex<HashSet<String>>,
    pub live: crate::msglive::Lives,
    /// his files on their way to the bots (msgfiles.rs); the chats looked through for what the bots say first (msgfirst.rs)
    pub files: msgfiles::Work,
    pub first: crate::msgfirst::Work,
    /// the listeners of Slack, and the apps of it that are being connected
    pub slack: slack::State,
    wake: tokio::sync::Notify,
    /// Tests: nobody listens but the test itself (telegram.rs `once`)
    #[cfg(test)]
    pub by_hand: std::sync::atomic::AtomicBool,
    /// Tests: how many ask for the updates now; two did at once
    #[cfg(test)]
    pub asking: (std::sync::atomic::AtomicUsize, std::sync::atomic::AtomicBool),
    /// Tests: the clock of a made-up world, which goes faster than the wall's (ms); 0 — it has none
    #[cfg(test)]
    pub clock: std::sync::atomic::AtomicI64,
}
/// What was at work in a chat at the last look; whether something of it is over since, and the turn for that is still to be read; how many turns had ended there when it was read, and when a try of that was made (ms).
/// `gone` — since when something of it is there no more, and no turn has come of it (ms; 0 — it is not so).
struct Behind { tasks: HashSet<String>, due: bool, turns: i64, tried: i64, gone: i64 }
/// Tests: somebody asks for the updates of a token, until this is dropped.
#[cfg(test)]
pub struct Asks<'a>(&'a Messengers);
#[cfg(test)]
impl<'a> Asks<'a> { pub fn new(m: &'a Messengers) -> Asks<'a> { use std::sync::atomic::Ordering::SeqCst; if m.asking.0.fetch_add(1, SeqCst) > 0 { m.asking.1.store(true, SeqCst); } Asks(m) } }
#[cfg(test)]
impl Drop for Asks<'_> { fn drop(&mut self) { self.0.asking.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); } }
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }
impl Messengers {
    /// Our clock, for whoever is not told the time by the one who calls.
    pub fn now(&self) -> i64 {
        #[cfg(test)]
        { let t = self.clock.load(std::sync::atomic::Ordering::SeqCst); if t > 0 { return t } }
        now_ms()
    }
    /// Whoever holds it is the one who asks the messenger for the updates of `ear`.
    pub fn ear(&self, ear: &str) -> Arc<tokio::sync::Mutex<()>> { lock(&self.ears).entry(ear.to_string()).or_default().clone() }
    /// … the one who sends into `chat`.
    pub fn line(&self, chat: &str) -> Arc<tokio::sync::Mutex<()>> { lock(&self.lines).entry(chat.to_string()).or_default().clone() }
    /// The next message into `chat` may go: `every` after the one before.
    pub async fn pace(&self, chat: &str, every: Duration) {
        let due = { let mut g = lock(&self.paced); let now = tokio::time::Instant::now(); let due = g.get(chat).map_or(now, |t| *t + every).max(now); g.insert(chat.to_string(), due); due };
        tokio::time::sleep_until(due).await;
    }
    pub fn theirs(&self, t: i64) { *lock(&self.theirs) = Some((std::time::Instant::now(), t)); }
    /// Tests: its clock has gone on to `t`; whoever has not heard of it yet has not.
    #[cfg(test)]
    pub fn goes_on(&self, t: i64) { if let Some(x) = lock(&self.theirs).as_mut() { *x = (std::time::Instant::now(), t); } }
    /// So much our clock, which says `now`, goes before the messenger's (ms); 0 — it is not known.
    pub fn ahead(&self, now: i64) -> i64 { lock(&self.theirs).map_or(0, |(at, t)| now - t - at.elapsed().as_millis() as i64) }
    /// A message of ours has come into `chat`: whatever draft stood there is gone (msglive.rs). How many have so far.
    pub fn went(&self, chat: &str) { *lock(&self.went).entry(chat.to_string()).or_default() += 1; self.live.moved(); }
    pub fn how_many(&self, chat: &str) -> u64 { lock(&self.went).get(chat).copied().unwrap_or(0) }
}
pub fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }
/// There is something new to do.
pub fn wake(app: &App) { app.channels.msgr.wake.notify_one(); }

/// The key of what is said of a word, and of the question of a bot in a channel.
fn end_of(word: i64) -> String { format!("a:{word}") }
fn question_of(channel: &str, key: &str) -> String { format!("q:{channel}:{key}") }

/// The channels the owner talks in now.
pub fn talking(app: &App) -> Vec<Channel> { channels::channels(app).into_iter().filter(Channel::talks).collect() }

/// The bots answer in the chat of `ch` from now on, and he has just come there by its link: what this is, who answers, where. It stands outside the topics, and goes once they are there.
pub fn hello(app: &App, ch: &Channel) {
    let Ok(all) = bots::listed(app) else { return };
    let former = if ch.kind == slack::KIND { slack::former(app, ch) } else { None };
    let done = app.store.tx(|c| {
        let on = rows::places(c, "channel = ?1 AND answers = 1 ORDER BY at, bot", &[&ch.id])?;
        let on: Vec<&Bot> = on.iter().filter_map(|p| all.iter().find(|b| b.id == p.bot)).collect();
        let names = on.iter().map(|b| msgpost::name_of(b, &on)).collect::<Vec<_>>();
        rows::send(c, &Out { key: format!("hello:{}:{}", ch.id, ch.talk_at), channel: ch.id.clone(), kind: "line".into(), body: rows::line(&if ch.kind == slack::KIND { format!("{}{}", text::hello_rooms(&names), former.as_ref().map(|f| text::former_rooms(&f.0)).unwrap_or_default()) } else { text::hello(&names) }, None, &[]), at: now_ms(), ..Default::default() })
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
    wake(app);
}

// ---------- a word goes to its bot ----------

/// Something is said of word `w`, and it is over: once.
pub(crate) fn close(app: &App, w: &Word, bot: &str, words: &str, now: i64) {
    let done = app.store.tx(|c| {
        if c.execute("UPDATE msgr_words SET state = 'done', said = '[]', bot = ?2, done_at = ?3 WHERE id = ?1 AND state != 'done'", params![w.id, bot, now])? == 0 { return Ok(()) }
        said(c, &Word { bot: bot.into(), ..w.clone() }, "line", rows::line(words, None, &[]), now)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
}
/// The end of word `w` is to go out: into the topic of its bot, as a reply to it when it was not the only one open there.
fn said(c: &Connection, w: &Word, kind: &str, mut body: Value, now: i64) -> Result<()> {
    let apart: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND place IS ?2 AND id != ?3 AND (id > ?3 OR state != 'done' OR done_at > ?4))", params![w.channel, w.place, w.id, w.at], |r| r.get(0))?;
    body["quote"] = json!(quote(w));
    rows::send(c, &Out { key: end_of(w.id), channel: w.channel.clone(), bot: w.bot.clone(), place: w.place.clone(), word: w.id, kind: kind.into(), body, reply: (apart && !w.message.is_empty()).then(|| w.message.clone()), thread: w.thread.clone(), at: now, ..Default::default() }).map(drop)
}
pub fn quote(w: &Word) -> String { text::said_line(&w.said, 160) }

/// The words that are whole go to their bots, in the order they were said.
pub fn hand(app: &Arc<App>, now: i64) -> Vec<Work> {
    let mut work = Vec::new();
    let Ok(mut open) = app.store.read(|c| rows::words(c, "state = 'open' ORDER BY at, id", &[])) else { return work };
    if open.is_empty() { return work }
    slack::in_order(&mut open);
    // (a list that does not read now says nothing of any bot, nor of any channel)
    let (Ok(all), Ok(there)) = (bots::listed(app), channels::channels_strict(app)) else { return work };
    let mut held: HashSet<String> = HashSet::new();
    for w in open {
        let Some(ch) = there.iter().find(|ch| ch.id == w.channel && ch.talks()) else { continue };
        // (what he said before it may not have been heard yet: it is being read)
        if slack::behind(app, ch, now) { continue }
        let Ok((places, anew)) = app.store.read(|c| Ok((rows::places(c, "channel = ?1 ORDER BY at, bot", &[&ch.id])?, rows::jobs(c, "kind IN ('new', 'stop')", &[])?))) else { return work };
        let bot = if w.bot.is_empty() { places.iter().find(|p| w.place.is_some() && p.place == w.place).map(|p| p.bot.clone()).unwrap_or_default() } else { w.bot.clone() };
        // (more of it may come yet: what was said to him behind it waits with it)
        if w.until > now { if !bot.is_empty() { held.insert(bot); } continue }
        if rows::says_nothing(&w.said) { nothing(app, &w, &bot, now); continue }
        // (what he has spoken is made words first, and is asked for then)
        let spoken = w.said.iter().any(|p| matches!(p, Piece::Voice(_)));
        if bot.is_empty() && spoken { work.extend(msgfiles::step(app, ch, &w, "", now)); continue }
        if bot.is_empty() { ask_whose(app, &w, &places, &all, now); continue }
        // (it was said in his topic: that is his, though the topic goes while its files are fetched)
        if w.bot.is_empty() && msgfiles::any(&w) { let _ = app.store.tx(|c| Ok(c.execute("UPDATE msgr_words SET bot = ?2 WHERE id = ?1 AND state = 'open'", params![w.id, bot])?)).map_err(|e| tracing::warn!("messengers: {e:#}")); }
        // (his chat is being begun anew: what is said after that is for the new one. Or a stop is on its way that may have to be tried again: it is not to stop what is said behind it)
        if held.contains(&bot) || anew.iter().any(|j| j.bot == bot) { held.insert(bot); continue }
        let Some(b) = all.iter().find(|b| b.id == bot) else { close(app, &w, &bot, &text::no_answer(&End::none("gone", "")), now); continue };
        if !places.iter().any(|p| p.bot == bot && p.answers) { close(app, &w, &bot, &text::off(&b.name), now); continue }
        if spoken { held.insert(bot.clone()); on_its_way(app, &w, &bot, &places, now); work.extend(msgfiles::step(app, ch, &w, &bot, now)); continue }
        let Some(chat) = b.chat_session.clone() else {
            held.insert(bot.clone());
            if !app.hub.running().contains(&b.workspace) { close(app, &w, &bot, text::NO_CHAT.now(), now); continue }
            work.push(open_chat(app, b, &w, now));
            continue
        };
        // (its files come first, and what is said to him behind it waits for them)
        if msgfiles::any(&w) { held.insert(bot.clone()); on_its_way(app, &w, &bot, &places, now); work.extend(msgfiles::step(app, ch, &w, &bot, now)); continue }
        // (it could not be written down now: what he said behind it does not go before it)
        if !give(app, ch, &w, b, &chat, now) { held.insert(bot); }
    }
    work
}
/// Nothing was said in message `w`, and nothing has come behind it: a line says that this cannot be passed on, and it is no word.
pub(crate) fn nothing(app: &App, w: &Word, bot: &str, now: i64) {
    let done = app.store.tx(|c| {
        if c.execute("DELETE FROM msgr_words WHERE id = ?1 AND state = 'open' AND said = ?2", params![w.id, serde_json::to_string(&w.said)?])? == 0 { return Ok(()) }
        rows::send(c, &Out { key: format!("no:{}", w.key), channel: w.channel.clone(), bot: bot.into(), place: w.place.clone(), thread: w.thread.clone(), kind: "line".into(), body: rows::line(text::cannot(""), None, &[]), at: now, ..Default::default() }).map(drop)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
}
/// The files of word `w`, or what he has spoken, are on their way for a while, and nothing of it is with the bot: the line of state says so in his topic, with the button that takes the word back. (From the moment the bot has it the line is that of msglive.rs.)
fn on_its_way(app: &App, w: &Word, bot: &str, places: &[Place], now: i64) {
    let Some(place) = places.iter().find(|p| p.bot == bot).and_then(|p| p.place.clone()).filter(|_| now - w.at >= app.channels.msgr.live.line_after()) else { return };
    let done = app.store.tx(|c| {
        if !rows::outs(c, "key = ?1", &[&rows::note_key(w.id)])?.is_empty() { return Ok(()) }
        let stop = stop_button(c, &w.channel, w.id, bot)?;
        rows::send(c, &Out { key: rows::note_key(w.id), channel: w.channel.clone(), bot: bot.into(), word: w.id, kind: "note".into(), body: rows::line(text::on_its_way(&w.said), None, &stop), reply: Some(w.message.clone()).filter(|m| !m.is_empty() && w.place.as_ref() == Some(&place)), place: Some(place), thread: w.thread.clone(), at: now, ..Default::default() }).map(drop)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
}
/// Word `w` is taken back by him before bot `bot` has it: its line says so.
fn halted(app: &App, w: &Word, bot: &str, now: i64) -> Result<()> {
    let when = crate::routines::owner_when(app, now / 1000);
    app.store.tx(|c| {
        if c.execute("UPDATE msgr_words SET state = 'done', said = '[]', bot = ?2, stop_at = COALESCE(stop_at, ?3), done_at = ?3 WHERE id = ?1 AND state = 'open'", params![w.id, bot, now])? == 0 { return Ok(()) }
        rows::unmark(c, "stop", &w.id.to_string())?;
        let mut line = rows::line(&text::stopped_at(&when), None, &[]);
        line["stopped"] = json!(true);
        said(c, &Word { bot: bot.into(), ..w.clone() }, "line", line, now)
    })
}
/// A bot nobody has opened yet has no main chat: it is opened as the app opens it, and the word goes at the next look.
fn open_chat(app: &Arc<App>, b: &Bot, w: &Word, now: i64) -> Work {
    let since = *lock(&app.channels.msgr.opening).entry(w.id).or_insert(now);
    let (app, id, w) = (app.clone(), b.id.clone(), w.clone());
    Work { key: format!("open:{id}"), run: Box::pin(async move {
        match bots::chat(State(app.clone()), Path(id.clone()), None).await {
            Ok(_) => { lock(&app.channels.msgr.opening).remove(&w.id); wake(&app); }
            Err(ApiError(_, m)) if now - since >= OPEN_MS => { lock(&app.channels.msgr.opening).remove(&w.id); close(&app, &w, &id, &t!("Not delivered: {}", plain(m.now())), now); }
            Err(ApiError(_, m)) => { tracing::info!("messengers: the main chat of bot {id} did not open: {m}"); let _ = app.store.tx(|c| Ok(c.execute("UPDATE msgr_words SET until = ?2 WHERE id = ?1 AND state = 'open'", params![w.id, now + 5_000])?)); }
        }
    }) }
}
/// Word `w` is record of the host's inbox from now on: the same word again is the same record. False — it stays as it is, and is given at the next look.
fn give(app: &Arc<App>, ch: &Channel, w: &Word, b: &Bot, chat: &str, now: i64) -> bool { given_as(app, w, b, chat, now, |at| botinbox::from_messenger(app, b, chat, &text::told(&w.said), &w.key, &ch.kind, at)) }
/// … the one `record` makes of it, as old as the word is. Whether it is one.
pub(crate) fn given_as(app: &Arc<App>, w: &Word, b: &Bot, chat: &str, now: i64, record: impl FnOnce(i64) -> Result<Entry, ApiError>) -> bool {
    let at = if now - w.at > OLD_MS { w.at } else { now };
    // (what comes to it from here on — the listener writes side by side with this — is no part of it: it would be with nobody)
    match app.store.tx(|c| rows::goes(c, w)) { Ok(true) => {} Ok(false) => return false, Err(e) => { tracing::warn!("messengers: {e:#}"); return false } }
    let floor = app.hub.record_of(&b.workspace, chat).and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    match record(at) {
        Ok(e) => {
            let done = app.store.tx(|c| Ok(c.execute("UPDATE msgr_words SET state = 'given', until = 0, bot = ?2, workspace = ?3, chat = ?4, inbox = ?5, floor = ?6 WHERE id = ?1 AND state = 'open'", params![w.id, b.id, e.workspace, e.chat, e.n, floor])?)).map_err(|e| tracing::warn!("messengers: {e:#}"));
            // (he has said `/stop` at this very moment)
            if matches!(done, Ok(0)) { botinbox::take_out(app, e.n, now); return false }
            app.hub.messenger_changed(&e.workspace, &e.chat);
            true
        }
        Err(ApiError(code, m)) if code.is_server_error() => { tracing::warn!("messengers: message {} was not recorded in the inbox: {m}", w.id); false }
        Err(ApiError(_, m)) => { close(app, w, &b.id, &t!("Not delivered: {m}"), now); false }
    }
}
/// It was said where no bot answers — outside the topics, among the notices —: he is asked to whom it is, and the press sends the same word.
fn ask_whose(app: &App, w: &Word, places: &[Place], all: &[Bot], now: i64) {
    let on: Vec<&Bot> = places.iter().filter(|p| p.answers).filter_map(|p| all.iter().find(|b| b.id == p.bot)).collect();
    if on.is_empty() { return close(app, w, "", text::NOBODY.now(), now) }
    let done = app.store.tx(|c| {
        if c.execute("UPDATE msgr_words SET state = 'asked', until = ?2 WHERE id = ?1 AND state = 'open'", params![w.id, now + ASKED_MS])? == 0 { return Ok(()) }
        let mut names = Vec::new();
        for b in &on { let name = msgpost::name_of(b, &on); names.push((name.clone(), format!("m:{}", rows::mark(c, &w.channel, "who", &w.id.to_string(), json!({ "bot": b.id, "name": name }), now + ASKED_MS)?))); }
        let rows_of = names.chunks(2).map(<[_]>::to_vec).collect::<Vec<_>>();
        let apart: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND id != ?2 AND state IN ('open', 'asked'))", params![w.channel, w.id], |r| r.get(0))?;
        rows::send(c, &Out { key: format!("who:{}", w.id), channel: w.channel.clone(), place: w.place.clone(), kind: "line".into(), body: rows::line(text::WHO.now(), None, &rows_of), reply: apart.then(|| w.message.clone()), thread: w.thread.clone(), at: now, ..Default::default() }).map(drop)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
}
/// Nobody was named for a day.
fn unnamed(app: &App, now: i64) {
    let all = channels::channels(app);
    let late = |id: &str| text::says(all.iter().find(|c| c.id == id).map_or("telegram", |c| &c.kind)).late;
    let done = app.store.tx(|c| {
        for w in rows::words(c, "state = 'asked' AND until <= ?1", &[&now])? {
            c.execute("UPDATE msgr_words SET state = 'done', said = '[]', done_at = ?2 WHERE id = ?1", params![w.id, now])?;
            rows::unmark(c, "who", &w.id.to_string())?;
            if let Some(n) = rows::outs(c, "key = ?1", &[&format!("who:{}", w.id)])?.pop().and_then(|o| o.taken.first().cloned()) { rows::work(c, &Job { channel: w.channel.clone(), kind: "edit".into(), data: json!({ "message": n, "words": late(&w.channel).now() }), at: now, ..Default::default() })?; }
        }
        Ok(())
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
}

// ---------- its end ----------

/// The words of a record that did not go, for the owner: who did not answer whom among the platform's own parts, and under which address, says nothing to him.
fn plain(w: &str) -> String { if crate::i18n::WORDS.mentions(w, "core ") || ["agentd", "http://", "incus "].iter().any(|x| w.contains(x)) { t!("the workspace does not answer").into() } else { crate::i18n::WORDS.before(w, " — the message was not delivered").unwrap_or(w).to_string() } }
/// The adapter's word of number `e.n`, whose turn its chat has (botinbox.rs `look`): how it ended is read out of the journal. One that cannot be read now is read at the next look; one that does not read for ten minutes is given by the start the
/// adapter keeps of it.
pub async fn word(app: &Arc<App>, e: &Entry, said: Option<&(String, Option<String>, Option<Turn>)>, now: i64) {
    let Ok(l) = app.store.read(|c| rows::words(c, "inbox = ?1 AND state = 'given'", &[&e.n])) else { return };
    // (nobody waits for it any more: the dialogue was switched off)
    let Some(w) = l.into_iter().next() else { let _ = app.store.inbox_exec("UPDATE bot_inbox SET ends = 0 WHERE n = ?1", &[&e.n]); return };
    let end = match said {
        // (it waits in the queue again — the adapter began anew and gives it once more —, or its turn runs)
        Some((s, ..)) if s == "queued" => return,
        Some((s, _, Some(t))) if s == "taken" && t.how == botinbox::RUNNING => return stands(app, &w, &format!("in:{}", e.n), now).await,
        // (what the adapter calls the end of his turn may be the end of one the engine had begun by itself, into which his message was written: the journal says whose it was, and that his own is to come)
        Some((s, _, Some(t))) if s == "taken" => { let said = t.said.as_deref().unwrap_or(""); match over(app, &w, &format!("in:{}", e.n), (t.how == "error").then_some(said), now).await {
            Ok(Some(end)) => end,
            // (nobody goes on for long with what was cut off with the adapter)
            Ok(None) if t.how == "unknown" && unread(app, w.id, &Off::No(String::new()), now) => End::none("unknown", ""),
            Ok(None) => { if t.how != "unknown" { lock(&app.channels.msgr.unread).remove(&w.id); } return }
            // (the chat was deleted there meanwhile)
            Err(Off::Gone) => End::none("closed", ""),
            // (it was stopped, or went with the adapter, before there was anything to read of it)
            Err(Off::No(_)) if matches!(t.how.as_str(), "stopped" | "unknown") => End::none(&t.how, ""),
            Err(why) if !unread(app, w.id, &why, now) => return,
            Err(_) => match t.how.as_str() { "answered" | "quiet" if !said.is_empty() => End { how: "answered".into(), text: said.into(), cut: true, ..Default::default() }, "error" => End::none("error", said), h @ ("stopped" | "unknown") => End::none(h, ""), _ => End::none("unknown", "") },
        } }
        Some((s, ..)) if s == "taken" => End::none("blind", ""),
        Some((_, why, _)) => End::none(why.as_deref().unwrap_or("refused"), ""),
        None => End::none("unknown", ""),
    };
    finish(app, &w, &end, now);
}
/// Where word `w`, whose turn runs, stands in the journal is written down as soon as it is there: a turn of many hours leaves thousands of events behind it, more than are read when it ends.
async fn stands(app: &App, w: &Word, key: &str, now: i64) {
    if w.began.is_some() || lock(&app.channels.msgr.looked).insert(w.id, now).is_some_and(|t| now - t < STANDS_MS) { return }
    let rec = app.hub.record_of(&w.workspace, &w.chat);
    let last = rec.as_ref().and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    // (it has come a moment ago, most likely)
    for since in [last - chatword::PAGE + 1, w.floor - chatword::LEAD] {
        let Ok(j) = chatword::journal(app, &w.workspace, &w.chat, since.max(0), None, None, rec.as_ref()).await else { return };
        if let Some(n) = j.keys.get(key) { let _ = app.store.tx(|c| Ok(c.execute("UPDATE msgr_words SET began = ?2 WHERE id = ?1 AND state = 'given'", params![w.id, n])?)); lock(&app.channels.msgr.looked).remove(&w.id); return }
    }
}
/// It is looked for no oftener than that.
const STANDS_MS: i64 = 10_000;
/// What word `w` came to, by the journal of its chat, where it stands under `key`; `said` — the adapter's words of the error its turn has ended in. None — it is not over.
async fn over(app: &App, w: &Word, key: &str, said: Option<&str>, now: i64) -> Result<Option<End>, Off> {
    let a = Asked { ws: &w.workspace, chat: &w.chat, key: &format!("w{}", w.id), which: Which::Keyed { key, began: w.began }, since: w.floor, said: said.unwrap_or(""), stopped: w.stop_at.is_some(), whole: true, open: said.is_none() };
    // (the journal says how it was: the adapter went in the middle of the turn, and no answer is to come. What the journal does not say stays unknown)
    Ok(match chatword::came(app, &app.channels.msgr.still, &a, now).await? { Came::NotYet => None, Came::Over { end, .. } => Some(if end.how == "unknown" { End { how: "cut".into(), ..end } } else { end }) })
}
/// The end of word `id` does not read, for the reason `w`. Whether it is given up: the workspace answers, and has refused it for ten minutes. (Nobody answered: that says nothing of the journal, and it is asked for as long as it takes.)
fn unread(app: &App, id: i64, w: &Off, now: i64) -> bool {
    tracing::info!("messengers: the end of the turn of message {id} was not read: {w:?}");
    let mut all = lock(&app.channels.msgr.unread);
    let since = all.entry(id).or_default();
    if !matches!(w, Off::No(_)) { *since = None; return false }
    now - *since.get_or_insert(now) >= UNREAD_MS
}
/// Word `w` is over: its answer, or the line in place of one, is to go out — in one change with the record that waits for nothing any more. Whether it was not before.
pub fn finish(app: &Arc<App>, w: &Word, end: &End, now: i64) -> bool {
    let when = crate::routines::owner_when(app, now / 1000);
    let link = if end.cut { channels::open_url(app, &w.workspace, &w.chat) } else { None };
    // (a command he has left running, a helper that is still at it: what comes of it is a part of what he was asked for)
    let leaves = end.leaves || app.hub.record_of(&w.workspace, &w.chat).is_some_and(|r| r["tasks"].as_array().is_some_and(|t| !t.is_empty()));
    let mut names = if text::answers(end) { msgfiles::named(&end.text) } else { None };
    let done = app.store.tx(|c| {
        if let Some(n) = w.inbox { c.execute("UPDATE bot_inbox SET ends = 0 WHERE n = ?1", [n])?; }
        let Some(w) = rows::word(c, w.id)?.filter(|w| w.state != "done") else { return Ok(false) };
        let answers = text::answers(end);
        // (two that were written into one turn have one answer: the second says where it stands)
        let ended = end.at.filter(|_| answers).or(end.to);
        let twin = answers && match ended { Some(at) => rows::told_for_another(c, &w, at, w.at)?, None => false };
        // (or that was written into a turn he had begun by himself: what he said then stands there already, as said first — msgfirst.rs)
        let first = answers && !twin && rows::thread_there(c, &w)?.is_none() && match ended { Some(at) => crate::msgfirst::told(c, &w.channel, &w.chat, at, w.at)?, None => false };
        c.execute("UPDATE msgr_words SET state = 'done', said = '[]', done_at = ?2, began = COALESCE(?3, began), ended = ?4, leaves = ?5 WHERE id = ?1", params![w.id, now, end.from, ended, leaves])?;
        rows::unmark(c, "stop", &w.id.to_string())?;
        if answers && !twin && !first { said(c, &w, "answer", if end.cut { json!({ "md": text::cut(&end.text, link.as_deref()), "cut": true }) } else { json!({ "md": end.text }) }, now)?; if let (Some(l), Some(to)) = (names.take(), ended) { msgfiles::look_for(c, &msgfiles::Behind { channel: &w.channel, bot: &w.bot, word: w.id, of: &end_of(w.id), ws: &w.workspace, chat: &w.chat, from: end.from.unwrap_or(w.floor), to }, l, now)?; } return Ok(true) }
        // (`/stop` has said so already; and the end of an answer to a question that brought no other word is that it was given, which stands under the question)
        if end.how == "stopped" && w.told.is_some() || w.ask.is_some() && !twin && !first && !matches!(end.how.as_str(), "stopped" | "error" | "unknown" | "cut" | "tries" | "expired" | "refused" | "closed" | "gone") { return Ok(true) }
        let stopped = end.how == "stopped";
        let mut line = rows::line(&if twin { text::WITH_ANOTHER.to_string() } else if first { text::WITH_FIRST.to_string() } else if stopped { text::stopped_at(&when) } else { text::no_answer(end) }, None, &[]);
        // (the line of state that stands there says so itself: msgpost.rs `makes_way`)
        if stopped { line["stopped"] = json!(true); }
        // (nor does he wait for a line that says where the answer stands, or that he has taken his message back himself: slack.rs `calls`)
        if twin || first || end.how == "removed" { line["calls"] = json!(false); }
        said(c, &w, "line", line, now)?;
        Ok(true)
    });
    lock(&app.channels.msgr.unread).remove(&w.id);
    lock(&app.channels.msgr.still).remove(&format!("w{}", w.id));
    match done {
        Ok(true) => { app.hub.messenger_changed(&w.workspace, &w.chat); app.channels.msgr.live.moved(); wake(app); true }
        Ok(false) => false,
        Err(e) => { tracing::warn!("messengers: the end of message {} was not recorded: {e:#}", w.id); false }
    }
}
/// The words under way whose record is closed, or is there no more: nothing will come of them. And one the adapter was not asked of — a service of before has run in between, and took its delivery for the end —: it is asked.
pub fn mend(app: &Arc<App>, now: i64) {
    let Ok(given) = app.store.read(|c| rows::words(c, "state = 'given' ORDER BY id", &[])) else { return };
    for w in given {
        let Some(n) = w.inbox else { continue };
        let Ok(e) = app.store.inbox_rows("n = ?1", &[&n]) else { return };
        let end = match e.first() {
            None => End::none("gone", ""),
            Some(e) if e.state == "failed" => End::none(match e.why.as_deref() { Some("closed") => "closed", Some("unknown") => "unknown", Some(w) => if w == "gone" { "tries" } else { w }, None => "refused" }, &plain(e.error.as_deref().unwrap_or(""))),
            // (taken out by the owner, here by "Stop" or in the app)
            Some(e) if e.state == "removed" && e.why.as_deref() != Some("renumbered") => End::none(if w.stop_at.is_some() { "stopped" } else { "removed" }, if e.tries > 0 { "maybe" } else { "" }),
            Some(e) if e.state == "delivered" && e.legacy => End::none("blind", ""),
            Some(e) if e.state == "delivered" && !e.ends && w.ask.is_none() => { let _ = app.store.inbox_exec("UPDATE bot_inbox SET ends = 1 WHERE n = ?1", &[&n]); botinbox::look_now(app, &e.workspace); continue }
            _ => continue,
        };
        finish(app, &w, &end, now);
    }
}
/// The answers to the questions of the bots, given here, are words too: the turn one of them has begun is looked for in the journal, for the adapter numbers none of them. Its chat is at rest when it is over.
pub async fn follow(app: &Arc<App>, now: i64) {
    let Ok(given) = app.store.read(|c| rows::words(c, "state = 'given' AND ask IS NOT NULL ORDER BY id", &[])) else { return };
    for w in given {
        let Some(e) = w.inbox.and_then(|n| app.store.inbox_rows("n = ?1", &[&n]).ok()?.pop()).filter(|e| e.state == "delivered") else { continue };
        let Some(r) = app.hub.record_of(&w.workspace, &w.chat) else { continue };
        let waits = r["queued"].as_array().is_some_and(|q| q.iter().any(|q| q["qid"].as_str().is_some_and(|q| q.starts_with("ans:"))));
        if waits || roomread::busy(&r) || roomread::held(&r) { lock(&app.channels.msgr.unread).remove(&w.id); if !waits { stands(app, &w, &format!("ask:{}", w.ask.as_deref().unwrap_or("")), now).await; } continue }
        match over(app, &w, &format!("ask:{}", w.ask.as_deref().unwrap_or("")), None, now).await {
            Ok(Some(end)) => { finish(app, &w, &end, now); }
            Ok(None) => { lock(&app.channels.msgr.unread).remove(&w.id); }
            // (nothing in the journal has come of it: the bot has the answer, and has said nothing to it)
            Err(why) => if unread(app, w.id, &why, now) || now - e.done_at.unwrap_or(now) > botinbox::DAY_MS { finish(app, &w, &End::none("quiet", ""), now); },
        }
    }
}

/// Whether a word that was said in a messenger, and is to have its end there, is record `n` of the inbox.
pub fn waits_for(app: &App, n: i64) -> bool { app.store.read(|c| rows::words(c, "inbox = ?1 AND state = 'given'", &[&n])).is_ok_and(|l| !l.is_empty()) }
/// Record `old` of the inbox, which had not gone, is sent once more by the owner from the app, as `new`: the word is under way again, and its answer goes where it was asked.
pub fn again(app: &App, old: i64, new: &Entry) {
    let floor = app.hub.record_of(&new.workspace, &new.chat).and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    let done = app.store.tx(|c| {
        let Some(w) = rows::words(c, "inbox = ?1", &[&old])?.pop() else { return Ok(None) };
        c.execute("UPDATE msgr_words SET state = 'given', inbox = ?2, chat = ?3, floor = MIN(?4, CASE WHEN chat = ?3 THEN floor ELSE ?4 END), began = NULL, ended = NULL, stop_at = NULL, told = NULL, done_at = NULL, went = '', went_at = NULL, error = NULL, leaves = 0, later = 0 WHERE id = ?1", params![w.id, new.n, new.chat, floor])?;
        // (what was said of its end stays there; what is said of this one is another)
        c.execute("UPDATE msgr_out SET key = key || ':' || id WHERE word = ?1 AND (key = ?2 OR key LIKE 'l:%') OR key LIKE 'f:' || ?2 || ':%'", params![w.id, end_of(w.id)])?;
        c.execute("DELETE FROM msgr_gave WHERE word = ?1", [w.id])?;
        Ok(Some(w))
    });
    if let Ok(Some(w)) = done { app.hub.messenger_changed(&w.workspace, &w.chat); }
}

/// Whether anybody has asked in a messenger, in chat `chat`, for a turn that may have ended just now: then it is worth asking whose it was.
pub fn concerns(app: &App, ws: &str, chat: &str, now: i64) -> bool { !asked_in(app, ws, chat, now).is_empty() }
fn asked_in(app: &App, ws: &str, chat: &str, now: i64) -> Vec<Word> {
    // (something he had left at work is over, and nobody has read yet what came of it: long after the answer that is still of its word. A server that runs all day is not over)
    let may = app.hub.record_of(ws, chat).is_some_and(|r| { let now = at_work(&r); lock(&app.channels.msgr.behind).get(chat).is_none_or(|s| s.due || !s.tasks.is_subset(&now)) });
    // (the last one he was answered, however long ago: a helper that was at work for somebody else's word is back, and the last end there is that answer still)
    let near = app.hub.record_of(ws, chat).and_then(|r| r["last_seq"].as_i64()).unwrap_or(0) - chatword::PAGE;
    // (one that was closed when the dialogue was switched off is told of as any)
    app.store.read(|c| rows::words(c, "workspace = ?1 AND chat = ?2 AND inbox IS NOT NULL AND (state = 'given' OR (done_at > ?3 OR ended > ?6 AND id = (SELECT id FROM msgr_words WHERE workspace = ?1 AND chat = ?2 AND ended IS NOT NULL ORDER BY done_at DESC, id DESC LIMIT 1) OR leaves = 1 AND ?5 AND done_at > ?4 OR EXISTS (SELECT 1 FROM msgr_out o WHERE o.word = msgr_words.id AND o.key LIKE 'l:%' AND o.at > ?3)) AND (told IS NOT NULL OR EXISTS (SELECT 1 FROM msgr_out o WHERE o.word = msgr_words.id AND o.kind != 'note' AND o.state != 'gone')))", &[&ws, &chat, &(now - TOLD_MS), &(now - LEAVES_MS), &may, &near])).unwrap_or_default()
}
/// What is at work in the background of a chat, by its record.
fn at_work(r: &Value) -> HashSet<String> { r["tasks"].as_array().into_iter().flatten().filter_map(|t| t["task_id"].as_str()).map(str::to_string).collect() }
/// How his word is known in the journal of its chat; where it stands there, by what was read behind event `since`: one that lies before that stands where it was seen.
fn key_of(w: &Word) -> String { w.ask.as_ref().map_or_else(|| format!("in:{}", w.inbox.unwrap_or(0)), |a| format!("ask:{a}")) }
fn stands_at(w: &Word, j: &roomread::Reader, since: i64) -> Option<i64> { j.keys.get(&key_of(w)).copied().or(w.began.filter(|b| *b <= since)) }
/// Whether the turn that ended at event `last` of chat `chat`, or before it, is told in a messenger: it was asked for there, and its answer goes there, or the line in place of one; or it has brought what comes behind that answer (`late`). (A journal that does not read says no: a notice too many is better than none.)
pub async fn asked_there(app: &App, ws: &str, chat: &str, last: i64, now: i64) -> bool {
    let mine = asked_in(app, ws, chat, now);
    let Some(since) = mine.iter().map(|w| w.began.map_or(w.floor, |b| b - 1)).min() else { return false };
    let since = (since - chatword::LEAD).max(last - chatword::MOST).max(0);
    let from = mine.iter().filter_map(|w| w.began).filter(|b| *b <= since).max();
    let rec = app.hub.record_of(ws, chat);
    for again in 0..3 {
        match chatword::journal(app, ws, chat, since, (last > 0).then_some(last), from, rec.as_ref()).await {
            Ok(mut j) => {
                fn stood<'a>(mine: &'a [Word], j: &roomread::Reader, since: i64, of: Option<i64>) -> Option<&'a Word> { of.and_then(|of| mine.iter().find(|m| stands_at(m, j, since) == Some(of))) }
                // (it is no end: a restart of the adapter has cut what ran there. Whose that was has a line in the topic, in place of the answer or behind it; a word out of the app that was cut is told of as any, however lately he was answered here)
                if rec.as_ref().is_some_and(crate::hub::cut) { return !j.cut.is_empty() && j.cut.iter().all(|i| stood(&mine, &j, since, j.words[*i].of).is_some()) }
                let Some(to) = j.words.iter().map(|w| w.to).filter(|to| *to > 0).max() else { return false };
                let spoke = j.spoke;
                // (whose that is may be known a little later, as whose a word first is: msgfirst.rs `Doubts`. Where every word it may belong to has its end there, it is told there, whichever it is)
                let mut doubts = crate::msgfirst::Doubts::new(app);
                let at = if spoke > 0 { to.min(spoke) } else { to };
                while j.doubt().is_some_and(|n| n <= at) {
                    match j.holds(at, |i, _| stood(&mine, &j, since, j.words[i].of).is_some_and(|m| m.state == "given" || m.ended.map_or(m.told.is_some(), |e| at <= e) || tells_behind(app, m, at))) { Some(true) => break, Some(false) => return false, None => {} }
                    match doubts.over(&j, at) { Some(true) => break, Some(false) => return false, None => {} }
                    doubts.waits().await;
                    j = match chatword::journal(app, ws, chat, since, None, from, rec.as_ref()).await { Ok(j) => j, Err(_) => return false };
                }
                // (one turn may be the answer to two messages: it is enough that it stands there for one of them. And an empty one may stand behind it — the engine writes one for a report it has heard —, which is the end of but one of the two)
                let l: Vec<(&roomread::Word, &Word)> = j.words.iter().filter(|w| [to, spoke].iter().any(|n| w.to == *n || w.said.iter().any(|s| s.0 == *n))).filter_map(|w| Some((w, stood(&mine, &j, since, w.of)?))).collect();
                // (one that was given up before it had a turn — taken back while a try of it was on its way — and has had one after all: nothing is said of that there)
                return l.iter().any(|(t, m)| m.state == "given" || m.ended.map_or(m.told.is_some(), |e| t.to.min(spoke) <= e)) || l.iter().any(|(t, m)| late(app, m, t, now))
            }
            Err(Off::Away | Off::Core(_)) if again < 2 => tokio::time::sleep(Duration::from_millis(if cfg!(test) { 20 } else { 1_500 })).await,
            Err(_) => return false,
        }
    }
    false
}
/// Whether what the bot has said at event `at` to word `w`, whose answer has gone, stands behind that, or is to (`late`).
fn tells_behind(app: &App, w: &Word, at: i64) -> bool {
    let talks = talking(app).iter().any(|ch| ch.id == w.channel);
    app.store.read(|c| Ok(talks && rows::place(c, &w.channel, &w.bot)?.is_some_and(|p| p.answers) || !rows::outs(c, "key = ?1", &[&rows::late_key(w.id, at)])?.is_empty())).unwrap_or(false)
}
/// What the bot says to word `w` when its answer has gone already: a command he had left running is over — "run the tests and tell me how they end" —, a helper has
/// come back after all. That is the end he was asked for, and it goes where the answer went, once by its place in the journal. Whether the last of it is told
/// there: a turn that broke, or had nothing to say, is told of as any; and so is what was said while the bot did not answer there — it does not come there one day.
fn late(app: &App, w: &Word, t: &roomread::Word, now: i64) -> bool {
    let talks = talking(app).iter().any(|ch| ch.id == w.channel);
    let says = |s: &str| !s.trim().is_empty() && !crate::roomtext::quiet(s);
    let done = app.store.tx(|c| {
        let Some(w) = rows::word(c, w.id)? else { return Ok(false) };
        let Some(ended) = w.ended else { return Ok(false) };
        let from = ended.max(w.later);
        if talks && t.to > from && rows::place(c, &w.channel, &w.bot)?.is_some_and(|p| p.answers) {
            let quote = rows::outs(c, "key = ?1", &[&end_of(w.id)])?.pop().map(|o| o.body["quote"].clone()).unwrap_or_default();
            for (at, s) in t.said.iter().filter(|(at, s)| *at > from && says(s)) { if rows::told_for_another(c, &w, *at, w.done_at.unwrap_or(0))? || crate::msgfirst::told(c, &w.channel, &w.chat, *at, w.done_at.unwrap_or(0))? { continue } let new = rows::send(c, &Out { key: rows::late_key(w.id, *at), channel: w.channel.clone(), bot: w.bot.clone(), place: w.place.clone(), word: w.id, kind: "answer".into(), body: json!({ "md": s, "quote": quote }), reply: (!w.message.is_empty()).then(|| w.message.clone()), thread: w.thread.clone(), at: now, ..Default::default() })?; if let (Some(_), Some(l)) = (new, msgfiles::named(s)) { msgfiles::look_for(c, &msgfiles::Behind { channel: &w.channel, bot: &w.bot, word: w.id, of: &rows::late_key(w.id, *at), ws: &w.workspace, chat: &w.chat, from: t.said.iter().map(|x| x.0).filter(|n| n < at).max().unwrap_or(from) + 1, to: *at }, l, now)?; } }
        }
        if t.to > from { c.execute("UPDATE msgr_words SET later = ?2 WHERE id = ?1", params![w.id, t.to])?; }
        let Some(at) = t.said.last().filter(|(_, s)| t.bad.is_none() && says(s)).map(|s| s.0) else { return Ok(false) };
        Ok(!rows::outs(c, "key = ?1", &[&rows::late_key(w.id, at)])?.is_empty() || rows::told_for_another(c, &w, at, w.done_at.unwrap_or(0))? || crate::msgfirst::told(c, &w.channel, &w.chat, at, w.done_at.unwrap_or(0))?)
    });
    wake(app);
    done.unwrap_or(false)
}
/// … it is looked for here, whoever else is told how turns end: a push may be switched off, and nobody sees a turn the engine has begun by itself and ended at once. When something that was at work in the chat is over, and one turn more has ended there, its journal is read; when nothing is at work there any more, nothing more will come.
async fn behind(app: &Arc<App>, now: i64) {
    let Ok(l) = app.store.read(|c| rows::words(c, "leaves = 1 AND state = 'done' ORDER BY id", &[])) else { return };
    let mut by: HashMap<(String, String), Vec<Word>> = HashMap::new();
    for w in l { by.entry((w.workspace.clone(), w.chat.clone())).or_default().push(w); }
    lock(&app.channels.msgr.behind).retain(|chat, _| by.keys().any(|k| k.1 == *chat));
    let over = |ids: Vec<i64>| if !ids.is_empty() { let _ = app.store.tx(|c| Ok(c.execute("UPDATE msgr_words SET leaves = 2 WHERE id IN (SELECT value FROM json_each(?1))", [json!(ids).to_string()])?)); };
    for ((ws, chat), mut mine) in by {
        over(mine.extract_if(.., |w| w.began.is_none() || w.ended.is_none() || now - w.done_at.unwrap_or(now) > LEAVES_MS).map(|w| w.id).collect());
        let Some(r) = app.hub.record_of(&ws, &chat).filter(|_| !mine.is_empty()) else { continue };
        let tasks = at_work(&r);
        let last = r["last_seq"].as_i64().unwrap_or(0);
        let turns = r.pointer("/usage/turns").and_then(Value::as_i64).unwrap_or(last);
        {
            let mut all = lock(&app.channels.msgr.behind);
            let s = all.entry(chat.clone()).or_insert(Behind { tasks: tasks.clone(), due: true, turns: -1, tried: 0, gone: 0 });
            if !s.tasks.is_subset(&tasks) { (s.due, s.gone) = (true, now); }
            s.tasks = tasks.clone();
            // (no turn comes of what went with the adapter: that stands in the journal, or in the record)
            let none = s.gone > 0 && now - s.gone >= chatword::SOON_MS;
            if !s.due || s.turns == turns && !none || now - s.tried < STANDS_MS { continue }
            s.tried = now;
        }
        let since = (mine.iter().filter_map(|w| w.began).min().unwrap_or(0) - 1 - chatword::LEAD).max(last - chatword::MOST).max(0);
        let from = mine.iter().filter_map(|w| w.began).filter(|b| *b <= since).max();
        let mut j = match chatword::journal(app, &ws, &chat, since, None, from, Some(&r)).await { Ok(j) => j, Err(Off::Gone) => { over(mine.iter().map(|w| w.id).collect()); continue } Err(_) => continue };
        chatword::as_recorded(&mut j, Some(&r));
        let (mut soon, mut no_more) = (false, vec![]);
        for w in &mine {
            let i = stands_at(w, &j, since).and_then(|n| j.words.iter().position(|t| t.of == Some(n)));
            if let Some(i) = i { late(app, w, &j.words[i], now); if j.dropped.contains(&i) || j.cut.contains(&i) && !j.running_on(i) { dropped(app, w, now); } }
            soon |= i.is_some_and(|i| j.soon_on(i) || j.running_on(i) || j.words[i].cut);
            if tasks.is_empty() && !i.is_some_and(|i| j.leaves(i) || j.running_on(i)) { no_more.push(w.id); }
        }
        over(no_more);
        if let Some(s) = lock(&app.channels.msgr.behind).get_mut(&chat) { (s.due, s.turns, s.tried, s.gone) = (soon, turns, 0, 0); }
    }
}
/// What he had left at work for word `w`, whose answer has gone, went with the adapter: nothing will come of it, and "I will tell you when it is over" is said
/// there still. One line, once.
fn dropped(app: &App, w: &Word, now: i64) {
    let done = app.store.tx(|c| {
        // (of one that has had no answer its line has said so already)
        if !rows::place(c, &w.channel, &w.bot)?.is_some_and(|p| p.answers) || rows::outs(c, "key = ?1 AND kind = 'answer'", &[&end_of(w.id)])?.is_empty() { return Ok(()) }
        rows::send(c, &Out { key: format!("l:{}:dropped", w.id), channel: w.channel.clone(), bot: w.bot.clone(), place: w.place.clone(), word: w.id, kind: "line".into(), body: rows::line(text::DROPPED.now(), None, &[]), reply: Some(w.message.clone()).filter(|m| !m.is_empty()), thread: w.thread.clone(), at: now, ..Default::default() }).map(drop)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
    wake(app);
}

// ---------- the questions of the bots ----------

/// The open questions of the main chats stand in the topics of their bots, each once; one that is answered — here, in the app — or taken back has its buttons no more, and says what was chosen.
pub fn asks(app: &Arc<App>, now: i64) {
    let on: Vec<Channel> = talking(app);
    if on.is_empty() { return }
    let Ok(all) = bots::listed(app) else { return };
    let open = botinbox::unanswered(app, crate::botitems::asks_of(app, &[]));
    let done = app.store.tx(|c| {
        for ch in &on {
            let places = rows::places(c, "channel = ?1 AND answers = 1 AND bot != ''", &[&ch.id])?;
            for a in &open {
                let (key, bot) = (a["key"].as_str().unwrap_or(""), a["bot"].as_str().unwrap_or(""));
                let Some(b) = all.iter().find(|b| b.id == bot) else { continue };
                if !places.iter().any(|p| p.bot == bot) || b.chat_session.is_none() || a["chat"].as_str() != b.chat_session.as_deref() { continue }
                if !rows::asks(c, "channel = ?1 AND key = ?2", &[&ch.id, &key])?.is_empty() { continue }
                // (one who does not write first asks there about what he was asked for there)
                if !crate::msgfirst::asks(c, &ch.id, bot, a["ask"]["at"].as_i64().unwrap_or(now))? { continue }
                // (a bot that asks and asks — whatever makes him — fills his topic no faster than that: the rest is in the app, and comes here when there is room)
                if c.query_row("SELECT COUNT(*) FROM msgr_asks WHERE channel = ?1 AND bot = ?2 AND at > ?3", params![ch.id, bot, now - 3_600_000], |r| r.get::<_, i64>(0))? >= ASKS_AN_HOUR { continue }
                let (item, ask) = (a["n"].as_i64().unwrap_or(0), a["ask"]["id"].as_i64().unwrap_or(0));
                let words = text::question(&a["ask"], text::says(&ch.kind).in_words.now());
                c.execute("INSERT INTO msgr_asks (channel, key, bot, item, ask, epoch, question, state, at) VALUES (?1,?2,?3,?4,?5,?6,?7,'open',?8)", params![ch.id, key, bot, item, ask, a["epoch"].as_str(), words, now])?;
                let mut buttons = Vec::new();
                for (k, o) in a["ask"]["options"].as_array().into_iter().flatten().enumerate() {
                    let label = crate::botitems::line(o["label"].as_str().unwrap_or(""), 60);
                    buttons.push(vec![(label.clone(), format!("m:{}", rows::mark(c, &ch.id, "ask", key, json!({ "bot": bot, "option": k, "label": label }), i64::MAX)?))]);
                }
                rows::send(c, &Out { key: question_of(&ch.id, key), channel: ch.id.clone(), bot: bot.into(), kind: "line".into(), body: rows::line(&words, None, &buttons), at: now, ..Default::default() })?;
            }
        }
        Ok(())
    });
    if let Err(e) = done { return tracing::warn!("messengers: questions: {e:#}") }
    let Ok(stand) = app.store.read(|c| rows::asks(c, "state = 'open'", &[])) else { return };
    for q in stand.into_iter().filter(|q| !open.iter().any(|a| a["key"] == q.key.as_str())) {
        // (a copy that does not read now, or an adapter that says nothing of its questions: nothing is known of this one)
        if crate::botitems::asks_still(app, &q.bot, q.item as u64, q.ask as u64) != Some(false) && !given(app, &q) { continue }
        settle(app, &q, chosen(app, &q).as_deref(), now);
    }
}
/// What the owner has answered to question `q`, by the inbox: the newest record of it that went, or is on its way.
fn answer_of(app: &App, q: &Ask) -> Option<Entry> { app.store.inbox_rows("bot = ?1 AND kind = 'answer' AND state NOT IN ('failed', 'removed') AND json_extract(preview, '$.item') = ?2 AND json_extract(preview, '$.ask') = ?3 ORDER BY n DESC LIMIT 1", &[&q.bot, &q.item, &q.ask]).ok()?.pop() }
fn given(app: &App, q: &Ask) -> bool { answer_of(app, q).is_some() }
fn chosen(app: &App, q: &Ask) -> Option<String> { answer_of(app, q)?.preview["text"].as_str().map(str::to_string) }
/// Question `q` is the owner's no more: its message there says so.
fn settle(app: &App, q: &Ask, chosen: Option<&str>, now: i64) {
    let words = format!("{}\n\n{}", q.question, match chosen { Some(t) => t!("You answered: {}", crate::botitems::line(&crate::chanfmt::mask_secrets(t), 300)), None => t!("The question was withdrawn.").into() });
    let done = app.store.tx(|c| {
        if c.execute("UPDATE msgr_asks SET state = 'done' WHERE channel = ?1 AND key = ?2 AND state = 'open'", params![q.channel, q.key])? == 0 { return Ok(()) }
        rows::unmark(c, "ask", &q.key)?;
        // (one that has not gone yet goes no more; whether one has come of which nobody has said so is looked for)
        if c.execute("UPDATE msgr_out SET state = 'gone', body = '{}', done_at = ?2 WHERE key = ?1 AND state = 'waiting'", params![question_of(&q.channel, &q.key), now])? > 0 && c.query_row("SELECT flying IS NULL FROM msgr_out WHERE key = ?1", [question_of(&q.channel, &q.key)], |r| r.get(0))? { return Ok(()) }
        rows::work(c, &Job { channel: q.channel.clone(), kind: "edit".into(), data: json!({ "of": question_of(&q.channel, &q.key), "words": words }), at: now, ..Default::default() }).map(drop)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
    wake(app);
}

// ---------- what the commands and the presses ask for ----------

/// What came of a job.
pub(crate) enum Done { /// it is over
    Yes, /// it is tried again: why
    Again(String), /// … as long as it takes: what it is about is on its way, and is settled by itself
    Wait }
/// So often.
const WAIT_MS: i64 = 5_000;
/// The jobs that are due, those of one bot one after another.
pub fn jobs(app: &Arc<App>, now: i64) -> Vec<Work> {
    let Ok(due) = app.store.read(|c| rows::jobs(c, "next_at <= ?1 ORDER BY id", &[&now])) else { return vec![] };
    let mut by: Vec<(String, Vec<Job>)> = Vec::new();
    // (the files of a bot's text take their time: nothing he is asked for waits for them)
    for j in due { let key = if j.kind == "files" { format!("give:{}:{}", j.channel, j.data["bot"].as_str().unwrap_or("")) } else { format!("job:{}:{}", j.channel, if j.bot.is_empty() { &j.kind } else { &j.bot }) }; match by.iter_mut().find(|x| x.0 == key) { Some(x) => x.1.push(j), None => by.push((key, vec![j])) } }
    by.into_iter().map(|(key, list)| { let app = app.clone(); Work { key, run: Box::pin(async move { for j in list { job(&app, j, now).await; } }) } }).collect()
}
async fn job(app: &Arc<App>, mut j: Job, now: i64) {
    let Ok(all) = channels::channels_strict(app) else { return };
    let ch = all.into_iter().find(|c| c.id == j.channel);
    let done = match (&ch, j.kind.as_str()) {
        // (its channel is gone, or talks no more: nobody waits for it)
        (None, _) => Done::Yes,
        (Some(ch), "decide") => { channels::decided(app, ch, &j.data).await; Done::Yes }
        (Some(_), "unsent") => { unsent(app, &j.data, j.at, now).await; Done::Yes }
        (Some(ch), "remove") => match msgpost::remove(app, ch, j.data["message"].as_str().unwrap_or("")).await { Ok(()) | Err(No::Never(..)) => Done::Yes, Err(no) => Done::Again(no.words()) },
        (Some(ch), _) if !ch.talks() => Done::Yes,
        (Some(ch), "edit") => edit(app, ch, &j.data, now).await,
        (Some(ch), "status") => { let words = match bots::one(app, &j.bot) { Ok(b) => status(app, &b).await, Err(_) => text::no_answer(&End::none("gone", "")) }; line(app, ch, &j, &words, now) }
        (Some(ch), "stop") => stop(app, ch, &mut j, now).await,
        (Some(_), "stop_word") => stop_word(app, j.data["word"].as_i64().unwrap_or(0), &j.bot, now).await,
        (Some(ch), "new") => anew(app, ch, &mut j).await,
        (Some(_), "answer") => answer(app, &j, now).await,
        (Some(ch), "files") => msgfiles::given(app, ch, &j, now).await,
        (Some(ch), "quote") => quoted(app, ch, &j, now).await,
        (Some(_), k) => { tracing::warn!("messengers: unknown job {k}"); Done::Yes }
    };
    // (what stands there still as if it were open is written anew as long as it takes)
    let last = j.tries as usize >= JOB_AGAIN.len() && !(j.kind == "edit" && now - j.at < botinbox::DAY_MS);
    let r = match &done {
        Done::Wait => { j.next_at = now + WAIT_MS; app.store.tx(|c| rows::later(c, &j)) }
        Done::Again(why) if !last => { tracing::info!("messengers: job {} ({}): {why}", j.id, j.kind); j.next_at = now + JOB_AGAIN.get(j.tries as usize).copied().unwrap_or(LONG_AGAIN); j.tries += 1; app.store.tx(|c| rows::later(c, &j)) }
        // (what he asked for did not come about: he is told, where he asked)
        Done::Again(why) => app.store.tx(|c| {
            rows::worked(c, j.id)?;
            // (the bot goes on, and may be stopped once more: his line of state says so again)
            if j.kind == "stop_word" { let word = j.data["word"].as_i64().unwrap_or(0); if c.execute("UPDATE msgr_words SET stop_at = NULL WHERE id = ?1 AND state = 'given'", [word])? > 0 { if let Some(mut o) = rows::outs(c, "key = ?1", &[&rows::note_key(word)])?.pop() { o.body["buttons"] = json!(stop_button(c, &j.channel, word, &j.bot)?); rows::rewrite(c, o.id, &o.body)?; } } }
            if let Some(words) = text::not_done(&j.kind, &plain(why)) { rows::send(c, &Out { key: format!("job:{}", j.id), channel: j.channel.clone(), bot: j.bot.clone(), kind: "line".into(), body: rows::line(&words, None, &[]), at: now, ..Default::default() })?; }
            Ok(())
        }),
        Done::Yes => app.store.tx(|c| rows::worked(c, j.id)),
    };
    if let Err(e) = r { tracing::warn!("messengers: {e:#}"); }
    wake(app);
}
/// The button of a line of state.
pub fn stop_button(c: &Connection, channel: &str, word: i64, bot: &str) -> Result<Vec<Vec<(String, String)>>> { Ok(vec![vec![(text::STOP.to_string(), format!("m:{}", rows::mark(c, channel, "stop", &word.to_string(), json!({ "bot": bot }), i64::MAX)?))]]) }
/// A message of ours is written anew: the one named, or the one a row of `msgr_out` has become — of which nobody may have said yet whether it has come: it is looked for.
async fn edit(app: &Arc<App>, ch: &Channel, d: &Value, now: i64) -> Done {
    let of = || app.store.read(|c| rows::outs(c, "key = ?1", &[&d["of"].as_str().unwrap_or("")])).ok().and_then(|mut l| l.pop());
    let n = match d["message"].as_str() {
        Some(n) => Some(n.to_string()),
        None => { if let Some(o) = of().filter(|o| o.flying.is_some()) { if let Err(no) = msgpost::looked(app, ch, &o, now).await { return Done::Again(no.words()) } } of().and_then(|o| o.taken.first().cloned()) }
    };
    let Some(n) = n else { return Done::Yes };
    match msgpost::edit(app, ch, &n, d["words"].as_str().unwrap_or(""), &Value::Null).await { Ok(_) | Err(No::Never(..)) => Done::Yes, Err(no) => Done::Again(no.words()) }
}
/// The one line a command is answered with, once by the key of its message.
fn line(app: &App, ch: &Channel, j: &Job, words: &str, now: i64) -> Done {
    let key = j.data["key"].as_str().unwrap_or("").to_string();
    match app.store.tx(|c| rows::send(c, &Out { key, channel: ch.id.clone(), bot: j.bot.clone(), kind: "line".into(), body: rows::line(words, None, &[]), at: now, ..Default::default() })) { Ok(_) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) }
}

fn is_worker(s: &Value, bot: &str) -> bool { s.pointer("/bot/kind") == Some(&json!("worker")) && s.pointer("/bot/id") == Some(&json!(bot)) }
/// The workers of bot `b` at work now, but for those a room has begun: it has a ■ of its own.
fn workers(app: &App, b: &Bot) -> Vec<Value> {
    app.hub.chats_of(&b.workspace).into_iter().filter(|s| is_worker(s, &b.id) && (roomread::busy(s) || s["limit_until"].is_i64() && s["continues"] != false) && !s.pointer("/bot/by").and_then(Value::as_str).is_some_and(|by| app.hub.room_of(&b.workspace, by).is_some())).collect()
}
/// `/status`: what is at work, what waits for the owner, the money of the day — by what the hub has heard, and the bot's own count of his money while his workspace runs. Nothing is woken for it.
async fn status(app: &Arc<App>, b: &Bot) -> String {
    let when = |ms: i64| crate::routines::owner_when(app, ms / 1000);
    let running = app.hub.running().contains(&b.workspace);
    let rec = b.chat_session.as_deref().and_then(|c| app.hub.record_of(&b.workspace, c));
    let open: i64 = app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM msgr_words WHERE bot = ?1 AND state = 'given'", [&b.id], |r| r.get(0))?)).unwrap_or(0);
    let asks = botinbox::unanswered(app, crate::botitems::asks_of(app, &[])).into_iter().filter(|a| a["bot"] == b.id.as_str()).map(|a| crate::chanfmt::mask_secrets(&crate::botitems::line(a["ask"]["question"].as_str().unwrap_or(""), 160))).collect::<Vec<_>>();
    // (a workspace that takes its time is not waited for long: what the hub counts of its day is told then)
    let money = if running { tokio::time::timeout(Duration::from_secs(8), bots::agentd_call(app, b, reqwest::Method::GET, "context", None)).await.ok().and_then(Result::ok).map(|v| (v["now"]["spend_day_usd"].as_f64().unwrap_or(0.0), v["now"]["budget_day_usd"].as_f64().unwrap_or(0.0))) } else { None };
    text::status(&text::Status { name: &b.name, running, paused: b.paused, rec: rec.as_ref(), workers: workers(app, b).len(), open, asks: &asks, money, place_money: app.hub.cost_of(&b.workspace) }, when)
}
/// `/stop`: the turn of the main chat, what it has left at work in the background and the workers of the bot stop; no pause is put — agentd's "Stop everything" has
/// none without one, so each is stopped by itself. What is under way is written down first: done once more after a restart, it stops that and nothing that has
/// begun since.
async fn stop(app: &Arc<App>, ch: &Channel, j: &mut Job, now: i64) -> Done {
    let Ok(b) = bots::one(app, &j.bot) else { return Done::Yes };
    let chat = b.chat_session.clone().unwrap_or_default();
    if j.data.get("back").is_none() && take_back(app, ch, &b, j, now).is_err() { return Done::Again(t!("the storage cannot be written").into()) }
    let back = j.data["back"].as_u64().unwrap_or(0) as usize;
    let nothing = if back > 0 { text::stopped(false, 0, 0, back) } else { text::NOTHING_RUNS.to_string() };
    if !app.hub.running().contains(&b.workspace) { return line(app, ch, j, &nothing, now) }
    if !app.hub.listening(&b.workspace) { return Done::Again(t!("the workspace does not answer").into()) }
    let rec = app.hub.record_of(&b.workspace, &chat);
    let turns = |r: &Value| r.pointer("/usage/turns").cloned().unwrap_or(Value::Null);
    if j.data.get("at_work").is_none() {
        let turn = rec.as_ref().filter(|r| matches!(r["status"].as_str(), Some("starting" | "working" | "waiting"))).map(turns);
        let tasks: Vec<Value> = rec.iter().flat_map(|r| r["tasks"].as_array().into_iter().flatten()).filter(|t| t["task_id"].is_string()).map(|t| t["task_id"].clone()).collect();
        let ids: Vec<Value> = workers(app, &b).iter().map(|s| s["id"].clone()).collect();
        j.data["at_work"] = json!({ "runs": turn.is_some(), "turns": turn, "tasks": tasks, "workers": ids });
        if app.store.tx(|c| rows::later(c, j)).is_err() { return Done::Again(t!("the storage cannot be written").into()) }
    }
    let w = j.data["at_work"].clone();
    let list = |k: &str| w[k].as_array().into_iter().flatten().filter_map(|x| x.as_str()).filter(|x| crate::ids::plain_id(x)).map(str::to_string).collect::<Vec<_>>();
    let (runs, tasks, ids) = (w["runs"] == true, list("tasks"), list("workers"));
    if !runs && tasks.is_empty() && ids.is_empty() { return line(app, ch, j, &nothing, now) }
    // (the words whose turn that is: the line of this command says that they are over)
    let key = j.data["key"].as_str().unwrap_or("").to_string();
    if runs || !tasks.is_empty() { let _ = app.store.tx(|c| Ok(c.execute("UPDATE msgr_words SET stop_at = COALESCE(stop_at, ?4), told = ?5 WHERE channel = ?1 AND bot = ?2 AND chat = ?3 AND state = 'given' AND (ask IS NOT NULL OR inbox IN (SELECT n FROM bot_inbox WHERE state = 'delivered'))", params![ch.id, b.id, chat, now, key])?)); }
    let at = format!("/projects/{}/sessions", b.workspace);
    let mut bad: Option<Off> = None;
    let mut heard = |r: Result<Value, Off>| if let Err(w) = r { if !matches!(w, Off::Gone | Off::Asleep) { bad = Some(w); } };
    for id in &ids { heard(chatword::ask(app, reqwest::Method::DELETE, &format!("{at}/{id}?stop=1"), None).await); }
    // (the turn of then, not one that has begun since)
    if runs && app.hub.record_of(&b.workspace, &chat).is_some_and(|r| turns(&r) == w["turns"] || w["turns"].is_null()) { heard(chatword::ask(app, reqwest::Method::POST, &format!("{at}/{chat}/interrupt"), Some(&json!({}))).await); }
    for t in &tasks { let _ = chatword::ask(app, reqwest::Method::POST, &format!("{at}/{chat}/tasks/{t}/stop"), Some(&json!({}))).await; }
    botinbox::look_now(app, &b.workspace);
    match bad { Some(w) => Done::Again(chatword::words_of(&w)), None => line(app, ch, j, &text::stopped(runs, ids.len(), tasks.len(), back), now) }
}
/// What he had said to bot `b` before command `j`, and the bot has not got yet — its files are on their way, its workspace is being woken —, goes to him no more: else he would begin with it when all is said to be stopped. How many words that is stands in the command from then on (`back`), and
/// its line tells of them; one whose record is made is taken back as by its button (`stop_word`), whatever has become of it by then.
fn take_back(app: &Arc<App>, ch: &Channel, b: &Bot, j: &mut Job, now: i64) -> Result<()> {
    let (upto, key) = (j.data["upto"].as_i64().unwrap_or(0), j.data["key"].as_str().unwrap_or("").to_string());
    let (mut n, mut made): (u32, Vec<i64>) = (0, vec![]);
    app.store.tx(|c| {
        let place = rows::place(c, &ch.id, &b.id)?.and_then(|p| p.place);
        for w in rows::words(c, "channel = ?1 AND id <= ?2 AND state IN ('open', 'given') AND ask IS NULL ORDER BY id", &[&ch.id, &upto])? {
            if w.bot != b.id && (!w.bot.is_empty() || w.place.is_none() || w.place != place) { continue }
            if w.state == "open" {
                c.execute("UPDATE msgr_words SET state = 'done', said = '[]', bot = ?2, stop_at = ?3, told = ?4, done_at = ?3 WHERE id = ?1", params![w.id, b.id, now, key])?;
                rows::unmark(c, "stop", &w.id.to_string())?;
                // (the service went between its record and this row: `rows::goes`)
                made.extend(c.prepare("SELECT n FROM bot_inbox WHERE bot = ?1 AND request_id = ?2")?.query_map(params![b.id, w.key], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
            } else if c.query_row("SELECT EXISTS (SELECT 1 FROM bot_inbox WHERE n = ?1 AND state IN ('waiting', 'delivering') AND tries = 0 AND COALESCE(why, '') != 'ask')", params![w.inbox], |r| r.get(0))? {
                c.execute("UPDATE msgr_words SET stop_at = COALESCE(stop_at, ?2), told = ?3 WHERE id = ?1", params![w.id, now, key])?;
                rows::work(c, &Job { channel: ch.id.clone(), bot: b.id.clone(), kind: "stop_word".into(), data: json!({ "word": w.id }), at: now, ..Default::default() })?;
            } else { continue }
            n += 1;
        }
        j.data["back"] = json!(n);
        rows::later(c, j)
    })?;
    for n in made { botinbox::take_out(app, n, now); }
    Ok(())
}
/// "Stop" at the answer of word `id`: what has not begun goes back, a turn that runs ends — this word's, no other —, and what it has left at work.
async fn stop_word(app: &Arc<App>, id: i64, bot: &str, now: i64) -> Done {
    let Ok(Some(w)) = app.store.read(|c| rows::word(c, id)) else { return Done::Yes };
    if w.state == "open" { return match halted(app, &w, bot, now) { Ok(()) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) } }
    if w.state != "given" { return Done::Yes }
    let Some(e) = w.inbox.and_then(|n| app.store.inbox_rows("n = ?1", &[&n]).ok()?.pop()) else { return Done::Yes };
    let out = matches!(e.state.as_str(), "waiting");
    match chatword::take_back(app, &e, &w.chat, &key_of(&w), w.began, w.floor, now).await { Back::Done | Back::Later => { if out { mend(app, now); } Done::Yes } Back::Wait => Done::Wait, Back::Again(why) => Done::Again(why) }
}
/// "Start over" was pressed: once, whatever falls in between — the chat of before is written down first, and a bot who has another one by the next try has begun it.
async fn anew(app: &Arc<App>, ch: &Channel, j: &mut Job) -> Done {
    let Ok(b) = bots::one(app, &j.bot) else { return says(app, ch, j, &text::no_answer(&End::none("gone", ""))).await };
    let has = b.chat_session.clone().unwrap_or_default();
    if j.data.get("was").is_none() { j.data["was"] = json!(has); if app.store.tx(|c| rows::later(c, j)).is_err() { return Done::Again(t!("the storage cannot be written").into()) } }
    if j.data["was"] == has.as_str() && j.data["done"] != true {
        if let Err(ApiError(_, m)) = bots::chat(State(app.clone()), Path(b.id.clone()), Some(Json(bots::ChatBody { fresh: true }))).await {
            // (no command wakes a workspace)
            if m == bots::STOPPED { return says(app, ch, j, text::says(&ch.kind).anew_stopped.now()).await }
            return if (j.tries as usize) < 2 { Done::Again(m.into()) } else { says(app, ch, j, &t!("The chat could not be started over: {}", plain(m.now()))).await }
        }
        j.data["done"] = json!(true);
        let _ = app.store.tx(|c| rows::later(c, j));
    }
    says(app, ch, j, text::BEGUN_ANEW.now()).await
}
/// The message whose button was pressed says what came of it, and has no buttons more.
async fn says(app: &App, ch: &Channel, j: &Job, words: &str) -> Done {
    let Some(n) = j.data["message"].as_str().filter(|m| !m.is_empty()) else { return Done::Yes };
    match msgpost::edit(app, ch, n, words, &Value::Null).await { Ok(_) | Err(No::Never(..)) => Done::Yes, Err(no) => Done::Again(no.words()) }
}

/// The owner's answer to a question of a bot, by a press or in words: it goes the way of the app (botitems.rs `answer`), once by its request id. What the bot says to it is the answer to a word of his. An answer in words to a question that is no more is an
/// ordinary word to that bot.
async fn answer(app: &Arc<App>, j: &Job, now: i64) -> Done {
    let d = &j.data;
    let (key, rid) = (d["key"].as_str().unwrap_or(""), d["rid"].as_str().unwrap_or(""));
    let Ok(q) = app.store.read(|c| rows::asks(c, "channel = ?1 AND key = ?2", &[&j.channel, &key])).map(|mut l| l.pop()) else { return Done::Again(t!("the storage cannot be read").into()) };
    let place = d["place"].as_str().map(str::to_string);
    let word = || Word { channel: j.channel.clone(), key: rid.into(), message: d["message"].as_str().unwrap_or("").into(), heard: if d["spoken"] == true { [(d["message"].as_str().unwrap_or("").to_string(), rows::SPOKEN.to_string())].into() } else { Default::default() }, place: place.clone(), bot: j.bot.clone(), said: serde_json::from_value(d["said"].clone()).unwrap_or_default(), at: d["at"].as_i64().unwrap_or(now), thread: d["thread"].as_str().map(str::to_string), ..Default::default() };
    // (as any word of his)
    let as_word = || match app.store.tx(|c| rows::say(c, &Word { state: "open".into(), ..word() })) { Ok(_) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) };
    let words = d["text"].as_str();
    let Some(q) = q else { return if words.is_some() { as_word() } else { Done::Yes } };
    if words.is_some_and(|t| t.chars().count() > ANSWER_MAX) || words.is_some() && j.tries as usize >= JOB_AGAIN.len() { return as_word() }
    let Ok(b) = bots::one(app, &q.bot) else { return Done::Yes };
    let mut body = json!({ "ask": q.ask, "request_id": rid });
    if let Some(e) = &q.epoch { body["epoch"] = json!(e); }
    match words { Some(t) => body["text"] = json!(t), None => body["option"] = d["option"].clone() }
    let floor = b.chat_session.as_deref().and_then(|c| app.hub.record_of(&b.workspace, c)).and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    let r = crate::botitems::answer(State(app.clone()), Path((q.bot.clone(), q.item.to_string())), Json(body)).await;
    let v = match r {
        Ok(Json(v)) => v,
        Err(botinbox::Said(code, v)) if v["inbox"].is_object() && code == axum::http::StatusCode::SERVICE_UNAVAILABLE => v,
        Err(botinbox::Said(code, v)) if code.is_server_error() => return Done::Again(v["error"].as_str().unwrap_or("").to_string()),
        Err(botinbox::Said(code, v)) => {
            let why = v["error"].as_str().unwrap_or("").to_string();
            // (his money for today is used up: the question stands, and he may press again)
            if words.is_some() && code != axum::http::StatusCode::PAYMENT_REQUIRED { return as_word() }
            return match app.store.tx(|c| rows::send(c, &Out { key: format!("no:{rid}:{}", j.id), channel: j.channel.clone(), bot: q.bot.clone(), kind: "line".into(), body: rows::line(&t!("The answer was not accepted: {}", plain(&why)), None, &[]), at: now, ..Default::default() })) { Ok(_) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) }
        }
    };
    let said = words.map(str::to_string).or_else(|| d["label"].as_str().map(str::to_string)).unwrap_or_default();
    let (ws, chat, n) = (b.workspace.clone(), b.chat_session.clone().unwrap_or_default(), v["inbox"]["n"].as_i64());
    let w = Word { state: "given".into(), workspace: ws, chat, inbox: n, ask: Some(format!("{}:{}", q.item, q.ask)), floor, said: vec![Piece::Own(said.clone())], ..word() };
    if n.is_some() { if let Err(e) = app.store.tx(|c| rows::say(c, &w)) { return Done::Again(format!("{e:#}")) } }
    settle(app, &q, Some(&said), now);
    Done::Yes
}
/// An answer to a question is at most so long (botitems.rs); a longer one goes as a word.
const ANSWER_MAX: usize = 2_000;

/// The start of the thread a word was said in is not known here: it is asked for there. The word waits for it as long as `until` says, and goes without it then.
async fn quoted(app: &App, ch: &Channel, j: &Job, now: i64) -> Done {
    let id = j.data["word"].as_i64().unwrap_or(0);
    let Ok(Some(w)) = app.store.read(|c| rows::word(c, id)) else { return Done::Yes };
    let (true, Some(place), Some(thread)) = (matches!(w.state.as_str(), "open" | "asked"), &w.place, &w.thread) else { return Done::Yes };
    let start = match slack::start_of(app, ch, place, thread).await { Ok(s) => s, Err(No::Never(..) | No::Place(_)) => None, Err(no) => return Done::Again(no.words()) };
    let done = app.store.tx(|c| {
        // (he may have changed his words meanwhile)
        let Some(mut w) = rows::word(c, id)?.filter(|w| matches!(w.state.as_str(), "open" | "asked") && w.until != rows::GOES) else { return Ok(()) };
        if let Some(s) = start { w.said.insert(0, Piece::Quote(s)); }
        // (what he has shared in it may be to come yet)
        let until = if w.state != "open" { w.until } else if rows::says_nothing(&w.said) { w.until.min(now + slack::SHARE_SOON) } else { 0 };
        c.execute("UPDATE msgr_words SET said = ?2, until = ?3 WHERE id = ?1", params![id, serde_json::to_string(&w.said)?, until])?;
        Ok(())
    });
    match done { Ok(()) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) }
}

/// The answer did not go: the owner is told of the turn as of any other — by a push, by the channels bound to that chat.
async fn unsent(app: &Arc<App>, d: &Value, at: i64, now: i64) {
    const LATE_MS: i64 = 6 * 3_600_000;
    let Ok(Some(w)) = app.store.read(|c| rows::word(c, d["word"].as_i64().unwrap_or(0))) else { return };
    // (he has pressed "Retry" meanwhile, and it went)
    if if d["late"] == true { now - at > LATE_MS } else { w.went != "failed" || now - w.done_at.unwrap_or(now) > LATE_MS } { return }
    let words = d["text"].as_str().unwrap_or("");
    crate::push::unsent(app, &w, words, d["answer"] == true).await;
    channels::unsent(app, &w, words, d["answer"] == true).await;
}

// ---------- the work ----------

/// Some of the work, and what it is about: never twice at the same time.
pub struct Work { pub key: String, pub run: Pin<Box<dyn Future<Output = ()> + Send>> }
struct UnderWay(Arc<App>, String);
impl Drop for UnderWay { fn drop(&mut self) { lock(&self.0.channels.msgr.busy).remove(&self.1); } }

/// The rows are what the channels and the bots are: a channel that talks has its row and the topic of its notices, one that does so no more is quiet, a bot who is no more has no place.
pub fn tidy(app: &App, now: i64) -> Vec<Channel> {
    let (Ok(all), Ok(bots)) = (channels::channels_strict(app), bots::listed(app)) else { return vec![] };
    let done = app.store.tx(|c| {
        for ch in all.iter().filter(|ch| ch.talks()) {
            c.execute("INSERT OR IGNORE INTO msgr_chats (channel) VALUES (?1)", [&ch.id])?;
            c.execute("INSERT OR IGNORE INTO msgr_places (channel, bot, at) VALUES (?1, '', 0)", [&ch.id])?;
        }
        let known: Vec<String> = c.prepare("SELECT channel FROM msgr_chats UNION SELECT channel FROM msgr_words WHERE state != 'done' UNION SELECT channel FROM msgr_out WHERE state = 'waiting'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in known {
            match all.iter().find(|ch| ch.id == id) {
                None => rows::channel_gone(c, &id, now)?,
                Some(ch) if !ch.talks() => if c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND state != 'done') OR EXISTS (SELECT 1 FROM msgr_out WHERE channel = ?1 AND (state = 'waiting' OR kind = 'note' AND state = 'sent')) OR EXISTS (SELECT 1 FROM msgr_asks WHERE channel = ?1) OR EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND leaves = 1)", [&id], |r| r.get(0))? { rows::quiet(c, &id, now)?; },
                Some(_) => {}
            }
        }
        let placed: Vec<String> = c.prepare("SELECT DISTINCT bot FROM msgr_places WHERE bot != ''")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in placed { if !bots.iter().any(|b| b.id == id) { rows::bot_gone(c, &id)?; } }
        // (what is said while nobody talks there is for nobody there: it is not told one day)
        c.execute("DELETE FROM msgr_reads WHERE channel NOT IN (SELECT value FROM json_each(?1))", [json!(all.iter().filter(|ch| ch.talks()).map(|ch| ch.id.as_str()).collect::<Vec<_>>()).to_string()])?;
        Ok(())
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
    all.into_iter().filter(Channel::talks).collect()
}
/// What was sent, and what nobody asks for any more, goes after a month. (The words stay: the app marks the messages of the chats by them.)
fn prune(app: &App, now: i64) {
    let _ = app.store.tx(|c| {
        c.execute("DELETE FROM msgr_out WHERE state != 'waiting' AND done_at < ?1", [now - 30 * 86_400_000])?;
        c.execute("DELETE FROM msgr_marks WHERE until < ?1", [now])?;
        c.execute("DELETE FROM msgr_asks WHERE state != 'open' AND at < ?1", [now - 30 * 86_400_000])?;
        Ok(())
    });
}
/// Everything there is to do at `now`, a part of it each.
fn all_of(app: &Arc<App>, now: i64) -> Vec<Work> {
    let on = tidy(app, now);
    let mut work = jobs(app, now);
    if on.is_empty() { return work }
    unnamed(app, now);
    work.extend(hand(app, now));
    mend(app, now);
    asks(app, now);
    { let a = app.clone(); work.push(Work { key: "follow".into(), run: Box::pin(async move { follow(&a, now).await; }) }); }
    { let a = app.clone(); work.push(Work { key: "behind".into(), run: Box::pin(async move { behind(&a, now).await; }) }); }
    work.extend(crate::msgfirst::work(app, &on, now));
    for ch in on.iter().filter(|ch| ch.kind == slack::KIND) { let (a, ch) = (app.clone(), ch.clone()); work.push(Work { key: format!("carry:{}", ch.id), run: Box::pin(async move { msgpost::carry(&a, &ch, now).await; }) }); }
    for ch in on { let a = app.clone(); work.push(Work { key: format!("post:{}", ch.id), run: Box::pin(async move { msgpost::post(&a, &ch, now).await; }) }); }
    work
}
/// … done side by side, each by itself: a messenger that does not answer holds up nobody's work with a bot.
fn beat(app: &Arc<App>, now: i64) {
    for w in all_of(app, now) {
        if !lock(&app.channels.msgr.busy).insert(w.key.clone()) { continue }
        let mine = UnderWay(app.clone(), w.key);
        tokio::spawn(async move { w.run.await; drop(mine); });
    }
}
/// … one after another (the tests).
#[cfg(test)]
pub async fn turn(app: &Arc<App>, now: i64) { for w in all_of(app, now) { w.run.await; } }
/// … side by side, as it is, until all of it is done (the tests).
#[cfg(test)]
pub async fn at_once(app: &Arc<App>, now: i64) { beat(app, now); for _ in 0..60_000 { if lock(&app.channels.msgr.busy).is_empty() { return } tokio::time::sleep(Duration::from_millis(1)).await; } }
pub fn start(app: Arc<App>) {
    tokio::spawn(async move {
        let mut n = 0u32;
        loop {
            let _ = tokio::time::timeout(TICK, app.channels.msgr.wake.notified()).await;
            let now = now_ms();
            let a = app.clone();
            // (a look that panics is not the last one)
            if let Err(e) = tokio::spawn(async move { beat(&a, now); crate::msglive::tend(&a, now); if n % 3_600 == 0 { prune(&a, now); } }).await { tracing::error!("messengers: {e}"); }
            n = n.wrapping_add(1);
            // (what wakes it comes in heaps: a page of updates, the parts of an answer)
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
}
