//! What a bot says of its own accord: where he answers in a messenger, and the owner has not switched "Write first" off, it goes into his topic there, once, and to
//! the notices of that very chat no more. A push goes as it went.
//!
//! **Which it is.** The end of a turn nobody has asked for in words: a run of a job of his schedule, a worker who is back, a wait that is over; the late end of
//! something he had left at work when he answered in the app. (What he says to a word from the messenger, sooner or later, is msgrun.rs; what he answers in the app
//! stays there.) Besides: his "calls you", a job that was skipped or has failed, a message or an answer of the owner's that was not delivered (`calls`, `job`,
//! `undelivered`: whoever tells of these today says so here as well).
//!
//! **How it is found.** By the journal of his chats, behind the event it was looked through to (`msgr_reads`), whenever one turn more has ended there: whatever falls in between, nothing is passed over and nothing is told twice — its place in the journal is its key. When he is switched on, or his chat is another one, what was
//! said before is old. A turn that has left helpers at work is told with its last word (chatword.rs has the same rule). It is looked through no further than the first message whose matter is not over: read from the middle of a turn nobody could say whose it is.
use crate::bots::{self, Bot, Thread};
use crate::channels::{self, Channel};
use crate::chatword::{self, Stills};
use crate::flowchat;
use crate::flowrun::flowbot;
use crate::msgfiles;
use crate::msgrows::{self as rows, Out};
use crate::msgrun;
use crate::msgtext as text;
use crate::roomread::{self, Bad, Reader};
use crate::{botinbox, App};
use anyhow::Result;
use reqwest::Method;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

/// What is a matter of moments — the engine is about to take up what has come back — is looked at again after so long. (While helpers are at work, or a limit holds him: chatword.rs `READ_AGAIN_MS`.)
const AGAIN_MS: i64 = 5_000;
/// A notice waits for whose turn it was that has ended, when that is in doubt (here, and in msgrun.rs `asked_there`): the journal is read again after a moment, some times over, then every quarter of a minute, until the engine has been at rest for a while — between two turns lie some 20 ms (chatword.rs `came`) — or the
/// turn behind it has said it, however long that takes: what is guessed at before that is told twice, or nowhere.
const DOUBT: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 20 } else { CALM_MS as u64 });
const LONGER: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 20 } else { 15_000 });
const CALM_MS: i64 = flowchat::CALM_SECS * 1_000;
/// … no longer than that: then it is told, for a notice too many is better than none.
const LONGEST_MS: i64 = 3_600_000;
/// … how often it was read since when, and when it was looked at last: it is read behind that; where it stood when the engine was found at rest, since when.
pub struct Doubts<'a> { app: &'a App, k: usize, from: i64, last: i64, rest: Option<(i64, i64)> }
impl<'a> Doubts<'a> {
    pub fn new(app: &'a App) -> Doubts<'a> { let now = app.channels.msgr.now(); Doubts { app, k: 0, from: now, last: now, rest: None } }
    /// Whether journal `j` says whose the text was that was said at event `at`. None — it is to be read again, after `waits`; false — nobody can say it, and nobody waits any more. (Asked when it matters alone: `Reader::holds`.)
    pub fn over(&mut self, j: &Reader, at: i64) -> Option<bool> {
        // (a clock that stands still: no more looks than that)
        const MOST: usize = 50;
        if j.doubt().is_none_or(|n| n > at) { return Some(true) }
        self.k += 1;
        let now = self.app.channels.msgr.now();
        // (what was read says how it stood when it was asked for: an answer may take longer than the engine does)
        let asked = std::mem::replace(&mut self.last, now);
        if j.running() { self.rest = None; return (now - self.from >= LONGEST_MS).then_some(false) }
        let since = self.rest.filter(|r| r.0 == j.end).map_or(now, |r| r.1);
        self.rest = Some((j.end, since));
        (asked - since >= CALM_MS || self.k > MOST).then_some(true)
    }
    pub async fn waits(&self) {
        let pause = tokio::time::sleep(if self.k <= 5 { DOUBT } else { LONGER });
        #[cfg(test)]
        if self.k > 5 { return crate::push::aside(self.app, pause).await }
        pause.await
    }
}
/// So many times an hour one bot may speak in his topic first; then one line says where the rest is.
const AN_HOUR: i64 = 30;

/// What is kept of it in the process; nothing a restart would lose. (It stands in msgrun.rs `Messengers`.)
#[derive(Default)]
pub struct Work { /// by the channel and the chat: how many turns had ended there when its journal was read, and when it is read again whatever has ended (ms)
    read: Mutex<HashMap<String, (i64, i64)>>, still: Stills }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }

// ---------- who writes where ----------

/// The channels in whose topics bot `bot` writes first.
fn writes(app: &App, bot: &str) -> Vec<Channel> {
    let on = msgrun::talking(app);
    if on.is_empty() { return on }
    on.into_iter().filter(|ch| app.store.read(|c| Ok(rows::place(c, &ch.id, bot)?.is_some_and(|p| p.answers) && rows::first(c, &ch.id, bot)?)).unwrap_or(false)).collect()
}
/// … the bot whose chat this is, the main one or one beside it: what is told there goes to no binding of these channels.
pub fn there(app: &App, ws: &str, chat: &str) -> Vec<String> {
    if msgrun::talking(app).is_empty() { return vec![] }
    let Some(b) = bots::all(app).into_iter().find(|b| b.workspace == ws && botinbox::names_of(b, chat)) else { return vec![] };
    writes(app, &b.id).into_iter().map(|c| c.id).collect()
}
/// Whether what bot `bot` asked the owner at `at` (ms) stands in his topic there: he writes first, or it belongs to what the owner has asked him for there. Everywhere else it is told as it was before.
pub fn asks(c: &Connection, channel: &str, bot: &str, at: i64) -> Result<bool> { Ok(rows::first(c, channel, bot)? || c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND bot = ?2 AND inbox IS NOT NULL AND at <= ?3 AND (state != 'done' OR done_at >= ?3))", params![channel, bot, at], |r| r.get(0))?) }

// ---------- a line of the service's about him ----------

/// One line into every topic he writes first in, once by `key`; the channels it went to. `chat` — where it opens, when that is not his main one.
fn say(app: &App, b: &Bot, key: &str, words: &str, chat: &str) -> Vec<String> {
    let to = writes(app, &b.id);
    if to.is_empty() { return vec![] }
    let link = if chat.is_empty() || b.chat_session.as_deref() == Some(chat) { None } else { channels::open_url(app, &b.workspace, chat) };
    let done = app.store.tx(|c| { for ch in &to { rows::send(c, &Out { key: format!("{key}:{}", ch.id), channel: ch.id.clone(), bot: b.id.clone(), kind: "line".into(), body: rows::line(words, link.as_deref().map(|u| (t!("Open"), u)), &[]), at: msgrun::now_ms(), ..Default::default() })?; } Ok(()) });
    msgrun::wake(app);
    match done { Ok(()) => to.into_iter().map(|c| c.id).collect(), Err(e) => { tracing::warn!("messengers: {e:#}"); vec![] } }
}
/// His "calls you" (botrequests.rs `act`), under the number of the request.
pub fn calls(app: &App, b: &Bot, chat: &str, tag: &str, words: &str) { say(app, b, &format!("c:{tag}"), &text::calls(words), chat); }
/// A job of his was skipped, or has failed (botjobs.rs `tell_line`): what the service says of it, and what the engine said.
pub fn job(app: &App, b: &Bot, chat: &str, job: i64, words: &str, said: Option<&str>) {
    let mut c = words.chars();
    let words = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    let said = said.map(|t| crate::botitems::line(&crate::chanfmt::mask_secrets(t), 400)).filter(|t| !t.is_empty()).map(|t| format!("\n\n{t}")).unwrap_or_default();
    say(app, b, &format!("j:{job}:{}", msgrun::now_ms()), &format!("{words}{said}"), chat);
}
/// A message, or an answer, of the owner's to him was not delivered (push.rs `undelivered`): the channels it was told in.
pub fn undelivered(app: &App, b: &Bot, n: i64, chat: &str, words: &str) -> Vec<String> { say(app, b, &format!("u:{n}"), words, chat) }

// ---------- the ends of his turns ----------

/// What began a turn, by the event his chat was given.
#[derive(Debug, Clone, Default, PartialEq)]
struct Began { /// nobody's word: `true`; the owner's own, or his answer: `false` — what he says to it first is told where it was asked —; one whose end is told by somebody else, or no matter here: `None`
    owner: Option<bool>, /// the kind of an event of the system, `job`, or where the owner said it: `app`, `later`, `word`, `answer`; the name that goes with it, or what he said there
    kind: String, name: String }
/// The journal of a chat, read: the words, what began each by the event of its message, the ends that are told to nobody, when each end was (ms); whether the reading began in the middle of a turn — the first word is of a message nobody has seen here.
struct Read { j: Reader, began: HashMap<i64, Began>, untold: HashSet<i64>, ends: HashMap<i64, i64>, middle: bool }
async fn read(app: &App, ws: &str, chat: &str, since: i64, upto: Option<i64>, rec: &Value) -> Result<Read, flowchat::Off> {
    let mut r = Read { j: Reader::new(rec["agent"].as_str().unwrap_or(""), None), began: HashMap::new(), untold: HashSet::new(), ends: HashMap::new(), middle: false };
    let (mut at, mut lead) = (since.max(0), true);
    'pages: for _ in 0..chatword::PAGES {
        let Value::Array(ev) = chatword::ask(app, Method::GET, &format!("/projects/{ws}/sessions/{chat}/events?since={at}&limit={}&lite=1", chatword::PAGE), None).await? else { return Err(flowchat::Off::Away) };
        let whole = (ev.len() as i64) < chatword::PAGE;
        for e in ev {
            let n = e["seq"].as_i64().unwrap_or(at);
            if upto.is_some_and(|u| n > u) { break 'pages }
            at = at.max(n);
            match e["kind"].as_str() { Some("init" | "exit" | "spawn") => lead = false, Some("user") if flowchat::own(&e) => lead = false, Some("assistant" | "tool_result") if flowchat::own(&e) => r.middle |= std::mem::take(&mut lead), Some("result") => r.middle |= std::mem::take(&mut lead), _ => {} }
            if e["kind"] == "user" && flowchat::own(&e) { r.began.insert(n, began(app, chat, &e)); }
            if e["kind"] == "result" { r.ends.insert(n, e["ts"].as_i64().unwrap_or(0)); if e["untold"] == true { r.untold.insert(n); } }
            r.j.push(e);
        }
        if whole { break }
    }
    chatword::as_recorded(&mut r.j, Some(rec));
    Ok(r)
}
fn began(app: &App, chat: &str, e: &Value) -> Began {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let said = || { let t = match &e["content"] { Value::String(s) => s.clone(), c => c.as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n") }; text::shown(&crate::chatfiles::shown(&t).0) };
    let own = |kind: &str, name: String| Began { owner: Some(false), kind: kind.into(), name };
    if let Some(ev) = e.get("bot_event").filter(|v| v.is_object()) { return Began { owner: Some(true).filter(|_| ev["type"] != "context_near_full"), kind: s(&ev["type"]), name: ["name", "title"].iter().map(|k| s(&ev[*k])).find(|n| !n.is_empty()).unwrap_or_default() } }
    // (a word of another bot's: they have it between them)
    if e.get("from_bot").is_some_and(|v| !v.is_null()) { return Began::default() }
    let n = e["qid"].as_str().and_then(|q| q.strip_prefix("in:")?.parse::<i64>().ok());
    let answer = e.get("item_answer").filter(|v| v.is_object());
    // one from a messenger: msgrun.rs has it, to the end of what it has left at work — for a day; what comes of that later is told here
    let word = app.store.read(|c| match (n, answer) { (Some(n), _) => rows::words(c, "chat = ?1 AND inbox = ?2", &[&chat, &n]), (None, Some(a)) => rows::words(c, "chat = ?1 AND ask = ?2", &[&chat, &format!("{}:{}", a["n"], a["ask"])]), _ => Ok(vec![]) }).unwrap_or_default().pop();
    if let Some(w) = word { return if w.leaves == 2 && w.done_at.is_some_and(|t| msgrun::now_ms() - t > msgrun::LEAVES_MS) { own("word", said()) } else { Began::default() } }
    if let Some(a) = answer { return own("answer", ["words", "label"].iter().map(|k| s(&a[*k])).find(|t| !t.is_empty()).unwrap_or_default()) }
    let Some(r) = n.and_then(|n| app.store.inbox_rows("n = ?1", &[&n]).ok()?.pop()) else { return own("app", String::new()) };
    // the owner's own job, or a message he has put off: he is not there when it goes
    if let Some(run) = r.run { let j = app.store.job_runs("id = ?1", &[&run]).ok().and_then(|mut l| l.pop()).and_then(|r| app.store.jobs("id = ?1", &[&r.job]).ok()?.pop()); return Began { owner: Some(true), kind: "job".into(), name: j.map(|j| j.name).unwrap_or_default() } }
    if r.kind == "scheduled" { return Began { owner: Some(true), kind: "later".into(), name: String::new() } }
    // (a step of a workflow: that tells of itself — flowbot.rs —, and waits for what the bot has left at work)
    if r.kind == crate::botinbox::FLOW { return Began::default() }
    own("app", String::new())
}
impl Read {
    /// Which of the last messages of word `i` he has said of his own accord: what comes behind the answer to the owner's word — or to one nobody has seen —, all of one he was not asked for. `main` — in his main chat; in one beside it the ends of his jobs alone are told.
    fn own(&self, i: usize, main: bool) -> Option<(usize, Began)> {
        let w = &self.j.words[i];
        let b = match w.of { Some(n) => self.began.get(&n).cloned().unwrap_or_default(), None => Began { owner: Some(true), ..Default::default() } };
        if w.aside || !main && b.kind != "job" { return None }
        match b.owner { Some(true) if w.of.is_none() && i == 0 && self.middle => Some((1, b)), Some(true) => Some((0, b)), Some(false) => Some((1, b)), None => None }
    }
    /// What was written down of the end at event `to` is no older than this. (The numbers of a journal begin anew when the owner edits a message of before in the app: what had this number then was another end. A minute — for the clocks.)
    fn since(&self, to: i64) -> i64 { self.ends.get(&to).copied().unwrap_or(0) - 60_000 }
    /// Something was said behind event `behind` that belongs to no message read here: the engine has taken up what it was left at work with long ago.
    fn strays(&self, behind: i64) -> bool { (0..self.j.words.len()).any(|i| self.j.words[i].of.is_none() && self.says(i, 0, behind).is_some()) }
    /// … that says something, and is not told to nobody: its place among them.
    fn says(&self, i: usize, from: usize, behind: i64) -> Option<usize> { let l = &self.j.words[i].said; (from..l.len()).rev().find(|k| l[*k].0 > behind && !l[*k].1.trim().is_empty() && !crate::roomtext::quiet(&l[*k].1) && !self.untold.contains(&l[*k].0)) }
}

/// The look through the chats of the bots who write first in the channels `on`: each bot by himself, for a workspace that takes its time holds up nobody else.
pub fn work(app: &Arc<App>, on: &[Channel], now: i64) -> Vec<msgrun::Work> {
    let mut work = vec![];
    let Ok(all) = bots::listed(app) else { return work };
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    for ch in on {
        let Ok(mine) = app.store.read(|c| rows::places(c, "channel = ?1 AND answers = 1 AND bot != ''", &[&ch.id])?.into_iter().filter_map(|p| rows::first(c, &ch.id, &p.bot).map(|f| f.then_some(p.bot)).transpose()).collect::<Result<Vec<String>>>()) else { return work };
        for b in all.iter().filter(|b| mine.contains(&b.id)) {
            let chats: Vec<(String, bool)> = b.chat_session.iter().map(|c| (c.clone(), true)).chain(b.threads.iter().filter(|t: &&Thread| !t.is_room()).map(|t| (t.session.clone(), false))).collect();
            seen.extend(chats.iter().map(|(chat, _)| (ch.id.clone(), b.id.clone(), chat.clone())));
            let (app, ch, b) = (app.clone(), ch.clone(), b.clone());
            work.push(msgrun::Work { key: format!("first:{}:{}", ch.id, b.id), run: Box::pin(async move { for (chat, main) in chats { one(&app, &ch, &b, &chat, main, now).await; } }) });
        }
    }
    // (a chat nobody is to hear of any more begins anew when somebody is)
    let done = app.store.read(|c| Ok(c.prepare("SELECT channel, bot, chat FROM msgr_reads")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<(String, String, String)>>>()?)).unwrap_or_default();
    let old: Vec<_> = done.into_iter().filter(|x| !seen.contains(x)).collect();
    if !old.is_empty() { let _ = app.store.tx(|c| { for (ch, bot, chat) in &old { c.execute("DELETE FROM msgr_reads WHERE channel = ?1 AND bot = ?2 AND chat = ?3", params![ch, bot, chat])?; } Ok(()) }); }
    work
}
async fn one(app: &Arc<App>, ch: &Channel, b: &Bot, chat: &str, main: bool, now: i64) {
    let Some(rec) = app.hub.record_of(&b.workspace, chat) else { return };
    let last = rec["last_seq"].as_i64().unwrap_or(0);
    let turns = rec.pointer("/usage/turns").and_then(Value::as_i64).unwrap_or(last);
    let see = |n: i64| { let _ = app.store.tx(|c| rows::see(c, &ch.id, &b.id, chat, n)).map_err(|e| tracing::warn!("messengers: {e:#}")); };
    let Ok(was) = app.store.read(|c| rows::seen(c, &ch.id, &b.id, chat)) else { return };
    // (he has just been switched on, his chat is a new one; or its numbers began anew: the owner has edited a message of before)
    let (key, first) = (format!("{}/{chat}", ch.id), &app.channels.msgr.first);
    let Some(was) = was.filter(|n| *n <= last) else { lock(&first.read).remove(&key); return see(last) };
    if last == was || lock(&first.read).get(&key).is_some_and(|(t, at)| *t == turns && now < *at) { return }
    let since = (was - chatword::LEAD).max(last - chatword::MOST);
    let Ok(mut r) = read(app, &b.workspace, chat, since, None, &rec).await else { return };
    // (that may have been for a word from the messenger, and is told with it: msgrun.rs `behind`. Then it is read from there)
    if r.strays(was) { if let Some(n) = left(app, &b.workspace, chat).filter(|n| *n <= since) { r = match read(app, &b.workspace, chat, (n - 1 - chatword::LEAD).max(last - chatword::MOST), None, &rec).await { Ok(r) => r, Err(_) => return }; } }
    let (mut open, mut again, mut say): (i64, i64, Vec<(i64, i64, String, Began)>) = (i64::MAX, i64::MAX, vec![]);
    // (from here on what stands there may be another message's — his answer to a word of the app under the head of a job —: that is known when the engine is at rest, as chatword.rs `came` has it. Nothing of it is told before, nor passed over)
    let calm = |key: &str| { let calm = flowchat::CALM_SECS * 1000; r.ends.values().max().is_some_and(|t| *t > 0 && now - t >= calm) || now - chatword::hold(&first.still, key, &r.j, false, now) >= calm };
    let doubt = r.j.doubt().filter(|_| r.j.running() || !calm(&format!("{key}:doubt")));
    if let Some(n) = doubt { (open, again) = (n - 1, now + if r.j.running() { chatword::READ_AGAIN_MS } else { AGAIN_MS }); }
    for (i, w) in r.j.words.iter().enumerate() {
        // (its turn runs, or is to come. One that has none any more — the engine has taken the message into another — keeps nothing back)
        if w.to == 0 { if let Some(n) = w.of.filter(|_| r.j.waits(i)) { open = open.min(n - 1); } continue }
        if w.to <= was || doubt.is_some_and(|n| w.to >= n) { continue }
        let Some((from, b)) = r.own(i, main) else { continue };
        // (settled, as the answer to a word is: chatword.rs `came`)
        let (works, soon) = (r.j.works_on(i) || matches!(w.bad, Some(Bad::Error(_))) && roomread::held(&rec), r.j.soon_on(i));
        let wait = if soon { chatword::SOON_MS } else if w.helped { flowchat::CALM_SECS * 1000 } else { 0 };
        let of = format!("{key}:{}", w.of.unwrap_or(w.to));
        if works || now - chatword::hold(&first.still, &of, &r.j, false, now) < wait { (open, again) = (open.min(w.of.unwrap_or(w.said.iter().map(|s| s.0).find(|n| *n > was).unwrap_or(w.to)) - 1), again.min(now + if works { chatword::READ_AGAIN_MS } else { AGAIN_MS })); continue }
        lock(&first.still).remove(&of);
        let Some(k) = r.says(i, from, was) else { continue };
        let (to, t) = &w.said[k];
        // (where that turn began: his files are looked for from there. Of one whose message was not seen — behind the end before it)
        let began = if k > 0 { w.said[k - 1].0 + 1 } else { w.of.unwrap_or_else(|| r.j.ends.iter().copied().filter(|e| e < to).max().unwrap_or(since) + 1) };
        say.push((began, *to, t.clone(), b));
    }
    // (what he says when a worker of a workflow's step is back is the answer of the step, and the workflow has it, as among the notices)
    let mut own = vec![];
    for s in say { if !flowbot::asked_by(app, &b.workspace, chat, s.1, r.ends.get(&s.1).copied().unwrap_or(now) / 1000 - 60).await.is_ok_and(|l| !l.is_empty()) { own.push(s); } }
    let say = own;
    let seen = open.min(r.j.ends.iter().copied().max().unwrap_or(was)).max(was);
    lock(&first.read).insert(key, (turns, again));
    let named: Vec<Option<Value>> = say.iter().map(|s| msgfiles::named(&s.2)).collect();
    let done = app.store.tx(|c| {
        // (he was switched off meanwhile, or told not to write first)
        if !rows::place(c, &ch.id, &b.id)?.is_some_and(|p| p.answers) || !rows::first(c, &ch.id, &b.id)? { return Ok(()) }
        for ((from, to, t, began), names) in say.iter().zip(named) {
            let (key, since) = (key_of(&ch.id, chat, *to), r.since(*to));
            c.execute("UPDATE msgr_out SET key = key || ':' || id WHERE (key = ?1 OR key LIKE 'f:' || ?1 || ':%') AND at < ?2", params![key, since])?;
            if !rows::outs(c, "key = ?1", &[&key])?.is_empty() || told_to_a_word(c, &ch.id, chat, *to, since)? { continue }
            let hour: i64 = c.query_row("SELECT COUNT(*) FROM msgr_out WHERE channel = ?1 AND bot = ?2 AND key LIKE 's:%' AND at > ?3", params![ch.id, b.id, now - 3_600_000], |r| r.get(0))?;
            if hour >= AN_HOUR { rows::send(c, &Out { key: format!("often:{}:{}:{}", ch.id, b.id, now / 3_600_000), channel: ch.id.clone(), bot: b.id.clone(), kind: "line".into(), body: rows::line(text::TOO_OFTEN.now(), None, &[]), at: now, ..Default::default() })?; continue }
            rows::send(c, &Out { key: key.clone(), channel: ch.id.clone(), bot: b.id.clone(), kind: "answer".into(), body: json!({ "md": t, "why": text::why_first(&began.kind, &began.name) }), at: now, ..Default::default() })?;
            if let Some(l) = names { msgfiles::look_for(c, &msgfiles::Behind { channel: &ch.id, bot: &b.id, word: 0, of: &key, ws: &b.workspace, chat, from: *from, to: *to }, l, now)?; }
        }
        rows::see(c, &ch.id, &b.id, chat, seen)
    });
    if let Err(e) = done { tracing::warn!("messengers: {e:#}"); }
    msgrun::wake(app);
}
/// What he said first at event `to` of chat `chat`, in the queue of channel `ch`.
fn key_of(ch: &str, chat: &str, to: i64) -> String { format!("s:{ch}:{chat}:{to}") }
/// … whether it stands there, since `since` (ms). (msgrun.rs asks before it tells the same as the answer to a word, or as what has come of it.)
pub fn told(c: &Connection, ch: &str, chat: &str, to: i64, since: i64) -> Result<bool> { Ok(!rows::outs(c, "key = ?1 AND at >= ?2 AND state IN ('waiting', 'sent')", &[&key_of(ch, chat, to), &since])?.is_empty()) }
/// … or stands there as the answer to a word of the owner's, or as what has come of it since.
fn told_to_a_word(c: &Connection, ch: &str, chat: &str, to: i64, since: i64) -> Result<bool> { Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_out o JOIN msgr_words w ON w.id = o.word WHERE o.channel = ?1 AND w.chat = ?2 AND o.at >= ?4 AND o.kind = 'answer' AND (o.key = 'l:' || w.id || ':' || ?3 OR o.key = 'a:' || w.id AND w.ended = ?3))", params![ch, chat, to, since], |r| r.get(0))?) }
/// Where the first of the words from a messenger stands in chat `chat` that have left something at work there.
fn left(app: &App, ws: &str, chat: &str) -> Option<i64> { app.store.read(|c| Ok(c.query_row("SELECT MIN(began) FROM msgr_words WHERE workspace = ?1 AND chat = ?2 AND leaves = 1 AND began IS NOT NULL", params![ws, chat], |r| r.get(0))?)).ok().flatten() }
/// The channels in whose topic the end of the turn at event `last` of chat `chat` is told, or will be: he has said it of his own accord. It is read as `one` reads it, from where it was looked through to. (What was there when he was switched on is old there: it is told where it was. And what stands there stands there, though he was switched off a moment ago.)
pub async fn told_there(app: &App, ws: &str, chat: &str, last: i64) -> Vec<String> {
    let (Some(rec), Some(b)) = (app.hub.record_of(ws, chat), bots::all(app).into_iter().find(|b| b.workspace == ws && botinbox::names_of(b, chat))) else { return vec![] };
    let to = there(app, ws, chat);
    // (wherever he has a topic: what stands there stands there, though the whole dialogue was switched off a moment ago)
    let Ok(all) = app.store.read(|c| rows::places(c, "bot = ?1", &[&b.id])?.into_iter().map(|p| { let n = rows::seen(c, &p.channel, &b.id, chat)?; Ok((p.channel, n)) }).collect::<Result<Vec<_>>>()) else { return vec![] };
    if all.is_empty() { return vec![] }
    let since = all.iter().filter_map(|x| x.1).min().unwrap_or(last).min(last);
    let from = (since - chatword::LEAD).max(last - chatword::MOST);
    let Ok(mut r) = read(app, ws, chat, from, Some(last), &rec).await else { return vec![] };
    let Some(end) = r.j.words.iter().map(|w| w.to).filter(|to| *to > 0).max() else { return vec![] };
    // (a turn that broke is told of as any; so is one that had nothing to say)
    let Some(at) = (0..r.j.words.len()).filter(|i| r.j.words[*i].to == end && r.j.words[*i].bad.is_none()).find_map(|i| r.says(i, 0, 0).filter(|k| k + 1 == r.j.words[i].said.len()).map(|k| r.j.words[i].said[k].0)) else { return vec![] };
    // (one turn may be the answer to several: it is his own when it is that for one of them. Whose it is may be known a little later, by what the engine has done behind it: `Reader::doubt`)
    let main = b.chat_session.as_deref() == Some(chat);
    let own = |r: &Read, i: usize, k: usize| r.own(i, main).is_some_and(|(from, _)| k >= from);
    let mut doubts = Doubts::new(app);
    let own = loop {
        if let Some(is) = r.j.holds(at, |i, k| own(&r, i, k)) { break is }
        if let Some(known) = doubts.over(&r.j, at) { break known && (0..r.j.words.len()).any(|i| r.j.words[i].said.iter().position(|s| s.0 == at).is_some_and(|k| own(&r, i, k))) }
        doubts.waits().await;
        r = match read(app, ws, chat, from, None, &rec).await { Ok(r) => r, Err(_) => return vec![] };
    };
    all.into_iter().filter(|(ch, n)| app.store.read(|c| Ok(told(c, ch, chat, at, r.since(at))? || told_to_a_word(c, ch, chat, at, r.since(at))?)).unwrap_or(false) || own && to.contains(ch) && n.is_some_and(|n| n < at)).map(|x| x.0).collect()
}
