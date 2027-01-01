//! The files of the dialogue in a messenger (Slack), both ways, and what the owner speaks there. No messenger is named here but in the calls below `fetch`: an arm
//! of each for Telegram, one for Slack. What goes out waits in the queue of msgpost.rs as any message; which files an answer hands over is the rule of the page
//! (answerfiles.rs).
//!
//! **To the bot.** A word with files (`Piece::File`) goes no further until they are here: they are fetched into the store of uploads (uploads.rs `bring`), as they come, each under a number made of its message — a service that begins anew goes on where it was. What cannot be fetched is told in one line, and the
//! rest goes; where nothing is left that line is the end of the word (`bring`). Then the word is a record of the inbox as any, made at once whether the workspace runs or not: its text names the paths its files are to have (chatfiles.rs `with_files`), a picture the engine sees goes in the message itself. The
//! record is held there (`files`) until they lie in the directory of the chat (`ready`), for ten minutes at most of a workspace that runs; then it goes without those that do not, and both are told. What has gone once is not written anew: the adapter knows the number by its words.
//!
//! **What he speaks** (`Piece::Voice`) becomes words by the recognition of the dictation — the provider, the key, the language of the settings (voice.rs) —, and goes as words. What was heard stands under his message in one quiet line.
//!
//! **From the bot.** With every text of his that names a file a job goes into the table, in the same change (`look_for`): it asks the workspace which files are
//! meant, copies them to the host as they are at that moment — the next turn may write over them — and puts them into the queue behind the text (`given`). Nothing
//! but the text's own names is ever looked for, a link is not followed, a file with what looks like a key in it stays where it is. What does not go says so in a
//! line. And what he hands in by his tool for reports goes the same way (`report`).
//!
//! **Memory.** A file goes from place to place in pieces. Whole in memory are a picture on its way into a message, a voice message on its way to the recogniser, a file on its way into a workspace (chatfiles.rs `HANDS`): two at once in the whole service.
use crate::answerfiles::{self, Folder, There, Turn};
use crate::botinbox::{self, Entry, Said as Refusal};
use crate::bots::{self, Bot};
use crate::channels::{self, Channel, MsgFile};
use crate::chatfiles::{self, Each};
use crate::flowchat::Off;
use crate::msgpost::{No, KEY};
use crate::msgrows::{self as rows, Job, Out, Piece, Sent, Word};
use crate::msgrun::{self, Done};
use crate::msgtext as text;
use crate::roomfiles;
use crate::uploads::{self, Broke};
use crate::{chatword, slack, telegram, voice, App};
use anyhow::Result;
use base64::Engine;
use futures_util::future::{BoxFuture, FutureExt, Shared};
use reqwest::Method;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::oneshot;

/// The files of one message of his; so many go behind one text of a bot's, none larger than that.
pub const FILES: usize = 20;
const GIVES: usize = 4;
const GIVEN_MAX: i64 = 50 * 1024 * 1024;
/// A file that does not come, a voice message nobody recognises, is tried again after so long (ms); then it is given up.
const AGAIN: [i64; 4] = [1_000, 5_000, 15_000, 30_000];
/// … or once they have been on their way for so long (ms), however they come; one try of one file takes no longer: whatever he says to that bot waits behind them. (Twenty megabytes in ten minutes are thirty-five kilobytes a second.)
const COMES_MS: i64 = 600_000;
const COMES: Duration = Duration::from_millis(if cfg!(test) { 3_000 } else { COMES_MS as u64 });
/// The files of a record are laid in a workspace that runs for so long at most; of the time between two looks no more than this is theirs. A try waits for the copying itself for a moment: most of it is over by then.
const LAY_MS: i64 = 600_000;
const STEP_MS: i64 = 60_000;
const SOON: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2_000 });
/// A picture in a message: Claude refuses the whole request over one that takes five megabytes in base64, and the picture stays in the chat — every turn behind it would fall as well.
const SHOWN_MAX: i64 = 3_500_000;
/// The folders one answer may ask the workspace for, the pages of the journal of its turn.
const ASKS: usize = 40;
const PAGES: i64 = 10;
/// The head of a picture: the size of it stands there, behind what a camera has written.
const HEAD: u64 = 512 * 1024;

/// What is kept of it in the process; nothing a restart would lose. (It stands in msgrun.rs `Messengers`.)
#[derive(Default)]
pub struct Work { /// by the word: how often its files did not come, when that is tried again, since when it is tried (ms)
    tries: Mutex<HashMap<i64, (usize, i64, i64)>>, /// by the record: how long its files have been under way, when that was counted last (ms); the copying
    laying: Mutex<HashMap<i64, Laying>>, /// one voice message is recognised at a time: a slow recogniser takes one hand, not both
    ear: tokio::sync::Mutex<()> }
type Copying = Shared<oneshot::Receiver<Result<Each, String>>>;
struct Laying { had: i64, at: i64, task: Option<Copying> }
fn work(app: &App) -> &Work { &app.channels.msgr.files }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }
fn hands(app: &App) -> &tokio::sync::Semaphore { &app.channels.reports.files.chats.1 }
fn hash(of: &[&str]) -> String { bots::content_hash(of.join("\n").as_bytes())[..32].to_string() }

// ---------- the messenger ----------

/// File `f` as it comes from the messenger of `ch`; how much of one it gives, and what is said of a larger one; how it shows a file best, by its kind, its size and the larger side of a picture: a photograph, a document, both.
async fn fetch(app: &App, ch: &Channel, f: &Sent) -> Result<reqwest::Response, No> { match ch.kind.as_str() { "telegram" => telegram::fetch(app, ch, &f.id).await, slack::KIND => slack::fetch(app, ch, &f.id).await, k => Err(No::Never(0, said!("files do not come from a channel of the kind {k}").into())) } }
fn most(ch: &Channel) -> i64 { match ch.kind.as_str() { "telegram" => telegram::FETCH_MAX, _ => GIVEN_MAX } }
fn too_big(ch: &Channel) -> &'static str { match ch.kind.as_str() { "telegram" => telegram::TOO_BIG.now(), slack::KIND => slack::TOO_BIG.now(), _ => t!("too large; send it in the app") } }
/// (Slack takes everything as a file, and shows of it what it can.)
fn shows(ch: &Channel, mime: &str, size: i64, side: u32) -> &'static [&'static str] { match ch.kind.as_str() { "telegram" => telegram::shows(mime, size, side), _ => &["document"] } }
/// How much of `f` is to come, before the file itself says it: what Slack has written down of a file is not always the size of what it gives.
fn to_come(ch: &Channel, f: &Sent) -> i64 { if ch.kind == slack::KIND { 0 } else { f.size } }

// ---------- his files, his voice ----------

/// The number of file `f` among the uploads: the same one for the same message.
fn number(ch: &str, f: &Sent) -> String { hash(&[ch, &f.message, &f.id]) }
/// Whether word `w` has something that is to be seen to before it goes.
pub fn any(w: &Word) -> bool { w.said.iter().any(|p| matches!(p, Piece::File(_) | Piece::Voice(_))) }
/// … that is seen to, and the word goes to bot `bot`: the work of it. None — it waits for its next try. (What was said to him behind it waits for it: msgrun.rs `hand`.)
pub fn step(app: &Arc<App>, ch: &Channel, w: &Word, bot: &str, now: i64) -> Option<msgrun::Work> {
    if lock(&work(app).tries).get(&w.id).is_some_and(|t| t.1 > now) { return None }
    let (app, ch, w, bot) = (app.clone(), ch.clone(), w.clone(), bot.to_string());
    Some(msgrun::Work { key: format!("files:{}", w.id), run: Box::pin(async move { bring(&app, &ch, &w, &bot, now).await; msgrun::wake(&app); }) })
}
/// What has come of a file, or of what he has spoken: it is here; these are its words; it will not come, and why. An error — it may come yet: after so many seconds, when somebody has said it.
enum Got { Here, Heard(String), Lost(String) }
/// Word `w` once its files are known: of one Slack has told the number alone it says what it is called, and whether he has spoken it, when it is asked. One it says nothing of goes as it is.
async fn introduced(app: &App, ch: &Channel, w: &Word) -> Word {
    let mut known: Vec<(Sent, Piece)> = vec![];
    for p in &w.said { if let Piece::File(f) = p { if ch.kind == slack::KIND && f.name.is_empty() { if let Some(p) = slack::introduced(app, ch, f).await { known.push((f.clone(), p)); } } } }
    if known.is_empty() { return w.clone() }
    app.store.tx(|c| {
        let Some(mut x) = rows::word(c, w.id)?.filter(|x| x.state == "open") else { return Ok(w.clone()) };
        for p in &mut x.said { if let Some((_, is)) = known.iter().find(|(f, _)| matches!(p, Piece::File(x) if x == f)) { *p = is.clone(); } }
        c.execute("UPDATE msgr_words SET said = ?2 WHERE id = ?1", params![x.id, serde_json::to_string(&x.said)?])?;
        Ok(x)
    }).unwrap_or_else(|e| { tracing::warn!("messengers: {e:#}"); w.clone() })
}
type Later = (Option<u64>, String);
async fn bring(app: &Arc<App>, ch: &Channel, w: &Word, bot: &str, now: i64) {
    let w = &introduced(app, ch, w).await;
    let (tried, since) = lock(&work(app).tries).get(&w.id).map_or((0, now), |t| (t.0, t.2));
    let from = std::time::Instant::now();
    let late = || now - since + from.elapsed().as_millis() as i64 >= COMES_MS;
    let (mut got, mut again): (HashMap<String, Got>, Option<i64>) = Default::default();
    for p in &w.said {
        let (f, spoken) = match p { Piece::File(f) => (f, false), Piece::Voice(f) => (f, true), _ => continue };
        let of = number(&ch.id, f);
        match one(app, ch, f, spoken).await {
            Ok(g) => { got.insert(of, g); }
            Err((_, why)) if tried >= AGAIN.len() || late() => { tracing::warn!("channel “{}”: the file of message {} was not received: {why}", ch.name, f.message); got.insert(of, Got::Lost(if spoken { text::not_heard(&why) } else { text::NOT_FETCHED.into() })); }
            Err((wait, why)) => { tracing::info!("channel “{}”: the file of message {} is not received yet: {why}", ch.name, f.message); again = Some(AGAIN[tried].max(1000 * wait.unwrap_or(0).min(900) as i64)); break }
        }
    }
    match again { Some(ms) => { lock(&work(app).tries).insert(w.id, (tried + 1, now + ms, since)); } None => { lock(&work(app).tries).remove(&w.id); } }
    // what is known now is written down, in the word as it is by now: he may have changed the words under a picture meanwhile
    let line = |w: &Word, key: String, words: &str, under: Option<&str>| Out { key, channel: w.channel.clone(), bot: bot.into(), place: w.place.clone(), kind: "line".into(), body: { let mut b = rows::line(words, None, &[]); b["quiet"] = json!(true); b }, reply: under.map(str::to_string), thread: w.thread.clone(), at: now, ..Default::default() };
    let mut keeps: Vec<String> = vec![];
    let done = app.store.tx(|c| {
        let Some(mut x) = rows::word(c, w.id)?.filter(|x| x.state == "open") else { return Ok(None) };
        // (one message of Slack may have several of them: each has a line of its own then. Several messages in one word have one each, and whoever replies to one finds what was heard under its number: telegram.rs `start_of`)
        let spoken: Vec<String> = x.said.iter().filter_map(|p| match p { Piece::Voice(f) => Some(f.message.clone()), _ => None }).collect();
        let several = |m: &str| spoken.iter().filter(|x| *x == m).count() > 1;
        let (mut said, mut lost, mut unheard, mut heard): (Vec<Piece>, Vec<(String, String)>, Vec<String>, Vec<(String, String, String)>) = Default::default();
        // (the first of those that will not come: one line of it, whenever that is found out. One message may have several files, and another of them may be given up later: that is another line)
        let (mut of, mut under) = (String::new(), String::new());
        for p in std::mem::take(&mut x.said) {
            if let (Piece::File(f) | Piece::Voice(f), true) = (&p, of.is_empty()) { if matches!(got.get(&number(&ch.id, f)), Some(Got::Lost(_))) { (of, under) = (number(&ch.id, f), f.message.clone()); } }
            match (&p, match &p { Piece::File(f) | Piece::Voice(f) => got.get(&number(&ch.id, f)), _ => None }) {
                (Piece::File(f), Some(Got::Lost(why))) => lost.push((f.name.clone(), why.clone())),
                (Piece::Voice(_), Some(Got::Lost(why))) => unheard.push(why.clone()),
                (Piece::Voice(f), Some(Got::Heard(t))) => { heard.push((format!("hv:{}:{}{}", x.channel, f.message, if several(&f.message) { format!(":{}", f.id) } else { String::new() }), f.message.clone(), t.clone())); { let sum = x.heard.entry(f.message.clone()).or_default(); if !rows::spoken(sum) { *sum = if sum.is_empty() { rows::SPOKEN.into() } else { format!("{}:{sum}", rows::SPOKEN) }; } } said.push(match &f.from { Some(from) => Piece::Forwarded { from: from.clone(), text: t.clone() }, None => Piece::Own(t.clone()) }); }
                _ => said.push(p),
            }
        }
        let left = said.iter().any(|p| match p { Piece::Own(t) | Piece::Forwarded { text: t, .. } => !t.trim().is_empty(), Piece::File(_) | Piece::Voice(_) => true, Piece::Quote(_) => false });
        let words = (if lost.is_empty() { vec![] } else { vec![text::not_passed(&lost)] }).into_iter().chain(unheard).collect::<Vec<_>>().join(" ");
        if !left { return Ok(Some((x, words))) }
        // (he has spoken in reply to a question of the bot's: it is answered as in writing)
        let ask = w.said.iter().find_map(|p| match p { Piece::Voice(f) => f.ask.clone(), _ => None });
        let ask = match ask { Some(key) => rows::asks(c, "channel = ?1 AND key = ?2 AND state = 'open'", &[&x.channel, &key])?.pop(), None => None };
        if let (Some(q), [(key, m, t)]) = (ask, &heard[..]) {
            // (with what he has written beside it. Somebody else's words and files he has forwarded right behind it — in Slack, shared with it — are no part of the answer, which carries none: they are a word of their own, and go to the bot behind it)
            let (answer, rest): (Vec<Piece>, Vec<Piece>) = std::mem::take(&mut said).into_iter().partition(|p| matches!(p, Piece::Own(_) | Piece::Quote(_)));
            rows::work(c, &Job { channel: x.channel.clone(), bot: q.bot.clone(), kind: "answer".into(), data: json!({ "key": q.key, "text": rows::own_words(&answer), "rid": x.key, "message": m, "place": x.place, "thread": x.thread, "said": answer, "at": x.at, "spoken": true }), at: now, ..Default::default() })?;
            c.execute("DELETE FROM msgr_words WHERE id = ?1", [x.id])?;
            if !rest.is_empty() {
                keeps = rest.iter().filter_map(|p| match p { Piece::File(f) => Some(number(&ch.id, f)), _ => None }).collect();
                let first = x.heard.keys().filter(|k| *k != m).min_by_key(|k| k.parse::<i64>().unwrap_or(i64::MAX)).cloned();
                rows::say(c, &Word { key: format!("{}:{}", x.key, first.as_deref().unwrap_or("shared")), message: first.unwrap_or_else(|| m.clone()), heard: x.heard.iter().filter(|(k, _)| *k != m).map(|(k, v)| (k.clone(), v.clone())).collect(), said: rest, until: 0, ..x.clone() })?;
            }
            rows::send(c, &line(&x, key.clone(), &text::heard(t), Some(m)))?;
            if !words.is_empty() { rows::send(c, &line(&x, format!("no:files:{}:{of}", x.id), &words, Some(&under)))?; }
            return Ok(None)
        }
        x.said = said;
        c.execute("UPDATE msgr_words SET said = ?2, heard = ?3 WHERE id = ?1", params![x.id, serde_json::to_string(&x.said)?, serde_json::to_string(&x.heard)?])?;
        for (key, m, t) in &heard { rows::send(c, &line(&x, key.clone(), &text::heard(t), Some(m)))?; }
        if !words.is_empty() { rows::send(c, &line(&x, format!("no:files:{}:{of}", x.id), &words, Some(&x.message)))?; }
        Ok(Some((x, String::new())))
    });
    // (he has taken it back meanwhile: what has come of its files is nobody's — but for those of a word that is left of it)
    let (x, words) = match done { Ok(Some(x)) => x, Ok(None) => return uploads::erase(app, &w.said.iter().filter_map(|p| match p { Piece::File(f) | Piece::Voice(f) => Some(number(&ch.id, f)), _ => None }).filter(|n| !keeps.contains(n)).collect::<Vec<_>>()), Err(e) => return tracing::warn!("messengers: {e:#}") };
    for p in &w.said { if let Piece::Voice(f) = p { if !matches!(got.get(&number(&ch.id, f)), None | Some(Got::Here)) { uploads::erase(app, &[number(&ch.id, f)]); } } }
    // (nothing is left of it: the line is its end)
    if !words.is_empty() { return msgrun::close(app, &x, bot, &words, now) }
    // (a part of an album may have come meanwhile, or another picture in the place of one: that is seen to first)
    let here = x.said.iter().all(|p| match p { Piece::File(f) => got.get(&number(&ch.id, f)).is_some_and(|g| matches!(g, Got::Here)), Piece::Voice(_) => false, _ => true });
    if here && any(&x) && x.until <= now { give(app, ch, &x, bot, now).await; }
}
async fn one(app: &App, ch: &Channel, f: &Sent, spoken: bool) -> Result<Got, Later> {
    let id = number(&ch.id, f);
    let no = |why: &str| Ok(Got::Lost(if spoken { text::not_heard(why) } else { why.into() }));
    if spoken && !voice::load(app).ready() { return Ok(Got::Lost(text::NO_VOICE.into())) }
    if !uploads::state(app, &id).1 {
        if f.size > most(ch) { return no(too_big(ch)) }
        // (what is let go in the middle leaves a piece of the file behind)
        let Ok(came) = tokio::time::timeout(COMES, comes(app, ch, f, &id)).await else { uploads::erase(app, std::slice::from_ref(&id)); return Err((None, said!("the file is coming too slowly").into())) };
        match came { Ok(()) => {} Err(Miss::Lost(w)) => return no(&w), Err(Miss::Later(l)) => return Err(l) }
    }
    if spoken { hear(app, &id, f).await } else { Ok(Got::Here) }
}
/// Why a file has not come: it will not, in his words; it may yet.
enum Miss { Lost(String), Later(Later) }
/// File `f` is here from now on, whole, as `id`.
async fn comes(app: &App, ch: &Channel, f: &Sent, id: &str) -> Result<(), Miss> {
    let no = |w: &str| Err(Miss::Lost(w.into()));
    let r = match fetch(app, ch, f).await { Ok(r) => r, Err(No::Never(code, w)) => { tracing::warn!("channel “{}”: the file was not given: {w}", ch.name); return no(if w == too_big(ch) || code == KEY { &w } else { text::NOT_FETCHED.now() }) } Err(No::Later(s, w)) => return Err(Miss::Later((s, w))), Err(No::Unheard(w) | No::Place(w)) => return Err(Miss::Later((None, w))) };
    match uploads::bring(app, id, to_come(ch, f), most(ch), r).await { Ok(_) => Ok(()), Err(Broke::Big) => no(too_big(ch)), Err(Broke::Full(w)) => no(&lower(&w)), Err(Broke::Off(w)) => Err(Miss::Later((None, w))) }
}
fn lower(t: &str) -> String { let mut c = t.chars(); c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default() }
/// What is said in file `id`, by the recognition the dictation has.
async fn hear(app: &App, id: &str, f: &Sent) -> Result<Got, Later> {
    let _ear = work(app).ear.lock().await;
    let _one = hands(app).acquire().await;
    let cfg = voice::load(app);
    let bytes = tokio::fs::read(uploads::path(app, id)).await.map_err(|e| (None, e.to_string()))?;
    match voice::transcribe_with(&app.http, &cfg.provider, cfg.provider_cfg(), bytes.into(), if f.mime.starts_with("audio/") { &f.mime } else { "audio/ogg" }, &cfg.language).await {
        Ok((t, _)) if t.trim().is_empty() => Ok(Got::Lost(text::NOTHING_HEARD.into())),
        Ok((t, _)) => Ok(Got::Heard(t.trim().into())),
        // ("ElevenLabs: 401 Invalid API key" is said as it is; what may pass is tried again)
        Err(e) => { let w = format!("{e:#}"); match w.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok()) { Some(c) if (400..500).contains(&c) && !matches!(c, 408 | 429) => Ok(Got::Lost(text::not_heard(&w))), _ => { tracing::info!("the voice message was not recognised: {w}"); Err((None, said!("the recognition service does not answer").into())) } } }
    }
}

/// Word `w`, whose files are all here, is a record of the inbox from now on.
async fn give(app: &Arc<App>, ch: &Channel, w: &Word, bot: &str, now: i64) {
    // (his files have taken their time: whether he answers there still, and in which chat, is asked anew; what has changed is for the next look — msgrun.rs `hand`)
    let Ok(b) = bots::one(app, bot) else { return };
    let Some(chat) = b.chat_session.clone() else { return };
    let may = app.store.read(|c| Ok(rows::jobs(c, "bot = ?1 AND kind IN ('new', 'stop')", &[&bot])?.is_empty() && rows::place(c, &ch.id, bot)?.is_some_and(|p| p.answers))).unwrap_or(false);
    if !may { return }
    let told = text::told(&w.said);
    // (these two are shown no pictures: they have their paths)
    let sees = !matches!(b.agent.as_str(), "antigravity" | "dsh");
    let (mut blocks, mut lay, mut size): (Vec<Value>, Vec<Value>, usize) = Default::default();
    let mut seen = Vec::new();
    for p in &w.said {
        let Piece::File(f) = p else { continue };
        let id = number(&ch.id, f);
        let n = uploads::state(app, &id).0;
        // (what it is its first bytes say: a file that is none waits for no hand)
        let drawn = roomfiles::picture(&roomfiles::kind("", &uploads::head(app, &id)));
        let picture = if sees && drawn && n <= SHOWN_MAX && blocks.len() < roomfiles::PICTURES && size + (n as usize).div_ceil(3) * 4 <= roomfiles::PICTURES_MAX { picture(app, &id).await } else { None };
        // (a photograph is seen in the message, as one from the app; a picture he has sent as a file is a file as well: the bot may be to work on it)
        if picture.is_none() || !f.photo { lay.push(json!({ "file": id, "name": roomfiles::title(&f.name), "size": n })); } else { seen.push(id); }
        if let Some((mime, data)) = picture { size += data.len(); blocks.push(json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": data } })); }
    }
    // where they are to lie: known whether the workspace runs or not
    let dir = app.hub.record_of(&b.workspace, &chat).as_ref().and_then(roomfiles::works_in).or_else(|| roomfiles::works_in(&bots::session_body(&b).ok()?)).unwrap_or_else(|| crate::routines::HOME.into());
    let list = files_of(&lay);
    let (at, names) = (chatfiles::folder(&dir, &chat, &list.iter().map(|f| (f.0.clone(), f.1.clone())).collect::<Vec<_>>()), roomfiles::called(&list.iter().map(|f| f.1.clone()).collect::<Vec<_>>()));
    let words = composed(&told, &list.iter().zip(&names).map(|(f, n)| (f.1.clone(), format!("{at}/{n}"), f.2)).collect::<Vec<_>>(), &[]);
    if !words.is_empty() { blocks.push(json!({ "type": "text", "text": words })); }
    let more = if lay.is_empty() { Value::Null } else { json!({ "files": lay, "told": told }) };
    // (he may have changed the words under a picture meanwhile, or another part of the album has come: then it is for the next look — msgrows.rs `goes`)
    let went = msgrun::given_as(app, w, &b, &chat, now, |at| botinbox::from_messenger_with(app, &b, &chat, &json!(blocks), more, &w.key, &ch.kind, at));
    if went { uploads::erase(app, &seen); }
}
/// The files of a record: the number of each among the uploads, its name, its size.
fn files_of(l: &[Value]) -> Vec<(String, String, i64)> { l.iter().map(|f| (f["file"].as_str().unwrap_or("").into(), f["name"].as_str().unwrap_or("").into(), f["size"].as_i64().unwrap_or(0))).collect() }
/// A picture the engines take, and not too large for them: its kind, its bytes in base64.
async fn picture(app: &App, id: &str) -> Option<(String, String)> {
    let _one = hands(app).acquire().await;
    let b = tokio::fs::read(uploads::path(app, id)).await.ok()?;
    let mime = roomfiles::kind("", &b);
    // (one whose size does not read may be broken: an engine that refuses it refuses the chat)
    (roomfiles::picture(&mime) && (1..=roomfiles::SIDE_MAX).contains(&roomfiles::side(&b))).then(|| (mime, base64::engine::general_purpose::STANDARD.encode(b)))
}
/// The text of the message: his words, what does not lie there (its name, its size, why), and the files that do (the name, the path, the size).
fn composed(told: &str, laid: &[(String, String, i64)], not: &[(String, i64, &str)]) -> String {
    let missing = text::missing(not);
    let words = if told.trim().is_empty() && !missing.is_empty() { laid.iter().map(|f| f.0.as_str()).collect::<Vec<_>>().join(", ") } else { told.to_string() };
    chatfiles::with_files(&[words.as_str(), &missing].into_iter().filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n\n"), laid)
}

// ---------- … laid in his workspace ----------

/// Whether a record of a word with files may go: it does; not yet, and why; there is nothing of it that could go.
pub enum Ready { Goes, Held(String), Nothing(String) }
/// The files of record `e`, whose workspace runs, are laid in the directory of its chat, and its text says where they lie. (`now` — by the clock of the pump.)
pub async fn ready(app: &Arc<App>, e: &mut Entry, now: i64) -> Ready {
    let Some(list) = e.body["files"].as_array().filter(|_| e.body["via"].is_string() && e.body["laid"] != true).map(|l| files_of(l)) else { return Ready::Goes };
    let held = || Ready::Held(t!("the files are being copied to the workspace").into());
    let dir = match chatfiles::dir_of(app, &e.workspace, &e.chat).await {
        Ok(d) => d,
        // (the adapter says itself that there is no such chat)
        Err(Refusal(_, v)) if v["why"] == "gone_chat" => return Ready::Goes,
        Err(_) => return held(),
    };
    let over = { let mut all = lock(&work(app).laying); all.retain(|_, l| (now - l.at).abs() < botinbox::DAY_MS); let l = all.entry(e.n).or_insert(Laying { had: 0, at: now, task: None }); l.had += (now - l.at).clamp(0, STEP_MS); l.at = now; l.had >= LAY_MS };
    let copied = tokio::time::timeout(SOON, copying(app, e, &dir, &list)).await;
    let each = match copied {
        Ok(Ok(Ok(each))) => { if let Some(l) = lock(&work(app).laying).get_mut(&e.n) { l.task = None; } Some(each) }
        // (nobody has said what lies there, or the task fell: it is begun anew)
        Ok(_) => { if let Some(l) = lock(&work(app).laying).get_mut(&e.n) { l.task = None; } None }
        Err(_) => None,
    };
    let (mut there, mut not): (HashMap<String, (String, i64)>, Vec<(usize, usize)>) = Default::default();
    match each {
        Some(each) => {
            for (file, _, v) in &each.not {
                let why = match v["why"].as_str().unwrap_or("") { "no_space" => 0, "upload" => 3, "silent" | "stands" if !over => return held(), "silent" | "stands" => 1, _ => 2 };
                if let Some(k) = list.iter().position(|f| f.0 == *file) { not.push((k, why)); }
            }
            there = each.there;
        }
        None if !over => return held(),
        // (what is written down lies there: the others have had their time)
        None => { let laid = app.store.read(|c| chatfiles::laid_of(c, &e.workspace, &list.iter().map(|f| f.0.clone()).collect::<Vec<_>>())).unwrap_or_default(); there.extend(laid); for (k, f) in list.iter().enumerate() { if !there.contains_key(&f.0) { not.push((k, 1)); } } }
    }
    not.sort();
    let told = e.body["told"].as_str().unwrap_or("").to_string();
    let mut blocks: Vec<Value> = e.body["content"].as_array().into_iter().flatten().filter(|b| b["type"] != "text").cloned().collect();
    let for_him: Vec<(String, String)> = not.iter().map(|(k, w)| (list[*k].1.clone(), text::LAID[*w].0.to_string())).collect();
    if there.is_empty() && blocks.is_empty() && told.trim().is_empty() { lock(&work(app).laying).remove(&e.n); return Ready::Nothing(for_him.iter().map(|(n, w)| format!("{} — {w}", crate::i18n::quoted(n))).collect::<Vec<_>>().join(", ")) }
    let words = composed(&told, &list.iter().filter_map(|f| there.get(&f.0).map(|t| (f.1.clone(), t.0.clone(), t.1))).collect::<Vec<_>>(), &not.iter().map(|(k, w)| (list[*k].1.clone(), list[*k].2, text::LAID[*w].1)).collect::<Vec<_>>());
    if !words.is_empty() { blocks.push(json!({ "type": "text", "text": words })); }
    let mut body = e.body.clone();
    (body["content"], body["laid"]) = (json!(blocks), json!(true));
    // (its words are written down before it goes: whoever asks for this number again has the same)
    let wrote = app.store.tx(|c| {
        botinbox::reword(c, e, &body)?;
        // (sent once more from the app: until that try is over its word has the number of before)
        let Some(w) = rows::words(c, "inbox = ?1 OR inbox = ?2 ORDER BY inbox", &[&e.n, &e.retry_of])?.pop().filter(|_| !for_him.is_empty()) else { return Ok(()) };
        rows::send(c, &Out { key: format!("no:laid:{}", e.n), channel: w.channel.clone(), bot: w.bot.clone(), place: w.place.clone(), kind: "line".into(), body: rows::line(&text::not_passed(&for_him), None, &[]), reply: Some(w.message).filter(|m| !m.is_empty()), thread: w.thread, at: now, ..Default::default() }).map(drop)
    });
    if let Err(w) = wrote { tracing::warn!("messengers: {w:#}"); return held() }
    e.body = body;
    lock(&work(app).laying).remove(&e.n);
    msgrun::wake(app);
    Ready::Goes
}
/// The files of record `e` are being copied, by a task of its own: whoever asks meanwhile waits for the same one.
fn copying(app: &Arc<App>, e: &Entry, dir: &str, list: &[(String, String, i64)]) -> Copying {
    let mut all = lock(&work(app).laying);
    let l = all.entry(e.n).or_insert(Laying { had: 0, at: 0, task: None });
    if let Some(t) = &l.task { return t.clone() }
    let (tell, hear) = oneshot::channel();
    let task = hear.shared();
    l.task = Some(task.clone());
    let (app, ws, chat, dir, n) = (app.clone(), e.workspace.clone(), e.chat.clone(), dir.to_string(), e.n);
    let list: Vec<(String, String)> = list.iter().map(|f| (f.0.clone(), f.1.clone())).collect();
    tokio::spawn(async move {
        let r = chatfiles::each(&app, &ws, &dir, &chat, &list).await.map_err(|Refusal(_, v)| v["error"].as_str().unwrap_or("").to_string());
        let _ = tell.send(r);
        // (the record goes now, not at its next look; the try that has begun this may be under way still)
        for _ in 0..600 { if botinbox::files_ready(&app, n) { break } tokio::time::sleep(Duration::from_millis(50)).await; }
    });
    task
}

// ---------- the files of an answer ----------

/// What the text `md` of a bot's names that may be a file he hands over; None — nothing. (Read out before the change of the store it is written down in.)
pub fn named(md: &str) -> Option<Value> {
    const MOST: usize = 600;
    let (mut l, on) = answerfiles::names(md);
    l.truncate(MOST);
    l.iter().any(|n| !n.dir && answerfiles::is_result(&n.path)).then(|| json!({ "names": l, "work": on }))
}
/// Behind which row of `msgr_out` the files are to go (`of`), for which word (0 — none); in which chat its turn stands, from which event to which.
pub struct Behind<'a> { pub channel: &'a str, pub bot: &'a str, pub word: i64, pub of: &'a str, pub ws: &'a str, pub chat: &'a str, pub from: i64, pub to: i64 }
/// The files `names` of that text are looked for, once this change is written: they go into the thread it goes into. (The job is no bot's: it may take its time, and nothing he is asked for waits for it.)
pub fn look_for(c: &Connection, b: &Behind, names: Value, now: i64) -> Result<()> {
    let mut data = names;
    if let Some((t, place)) = rows::outs(c, "key = ?1", &[&b.of])?.pop().and_then(|o| Some((o.thread?, o.place))) { (data["thread"], data["place"]) = (json!(t), json!(place)); }
    for (k, v) in [("of", json!(b.of)), ("bot", json!(b.bot)), ("word", json!(b.word)), ("ws", json!(b.ws)), ("chat", json!(b.chat)), ("from", json!(b.from)), ("to", json!(b.to))] { data[k] = v; }
    rows::work(c, &Job { channel: b.channel.into(), kind: "files".into(), data, at: now, ..Default::default() }).map(drop)
}
/// A file that is on the host and goes to the messenger; what is said of the others: those in the app alone, those that do not go, each with why.
struct Kept { id: String, name: String, size: i64, how: &'static [&'static str], path: String, mtime: i64 }
#[derive(Default)]
struct Found { files: Vec<Kept>, rest: Vec<String>, no: Vec<(String, String)> }
/// The job of the files of a text: what of it goes is in the queue, in one change with the end of the job.
pub(crate) async fn given(app: &Arc<App>, ch: &Channel, j: &Job, now: i64) -> Done {
    let d = &j.data;
    let s = |k: &str| d[k].as_str().unwrap_or("");
    let last = j.tries as usize >= msgrun::JOB_AGAIN.len();
    let Ok(b) = bots::one(app, s("bot")) else { return Done::Yes };
    let link = channels::open_url(app, s("ws"), s("chat"));
    let (of, word) = (s("of"), d["word"].as_i64().unwrap_or(0));
    let row = |key: String, kind: &str, body: Value| Out { key, channel: ch.id.clone(), bot: b.id.clone(), word: if kind == "file" { word } else { 0 }, kind: kind.into(), body, place: d["place"].as_str().map(str::to_string), thread: d["thread"].as_str().map(str::to_string), at: now, ..Default::default() };
    let line = |words: String| { let mut l = rows::line(&words, link.as_deref().map(|u| (t!("Open"), u)), &[]); l["quiet"] = json!(true); l["of"] = json!(of); l };
    let f = match look(app, ch, &b, d, last).await {
        Ok(f) => f,
        Err(why) if !last => return Done::Again(why),
        Err(why) => { tracing::warn!("channel “{}”: the files of the answer were not found: {why}", ch.name); return match app.store.tx(|c| rows::send(c, &row(format!("f:{of}:no"), "line", line(text::no_files(&why))))) { Ok(_) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) } }
    };
    let done = app.store.tx(|c| {
        for (k, f) in f.files.iter().enumerate() { rows::send(c, &row(format!("f:{of}:{k}"), "file", json!({ "file": f.id, "name": f.name, "size": f.size, "as": f.how, "of": of, "path": f.path, "mtime": f.mtime, "quiet": true })))?; }
        if !f.rest.is_empty() { rows::send(c, &row(format!("f:{of}:rest"), "line", line(text::the_rest(&f.rest))))?; }
        if !f.no.is_empty() { rows::send(c, &row(format!("f:{of}:no"), "line", line(text::not_sent(&f.no))))?; }
        rows::worked(c, j.id)
    });
    match done { Ok(()) => Done::Yes, Err(e) => Done::Again(format!("{e:#}")) }
}
const SILENT: crate::i18n::Text = text!("the workspace does not answer");
async fn look(app: &Arc<App>, ch: &Channel, b: &Bot, d: &Value, last: bool) -> Result<Found, String> {
    let (ws, chat, of) = (d["ws"].as_str().unwrap_or("").to_string(), d["chat"].as_str().unwrap_or(""), d["of"].as_str().unwrap_or(""));
    if !app.hub.running().contains(&ws) { return Err(said!("the workspace is stopped").into()) }
    let names: Vec<answerfiles::Name> = serde_json::from_value(d["names"].clone()).unwrap_or_default();
    let dir = match app.hub.record_of(&ws, chat).as_ref().and_then(roomfiles::works_in) { Some(d) => d, None => chatfiles::dir_of(app, &ws, chat).await.map_err(|_| SILENT.to_string())? };
    let copies = app.hub.chats_of(&ws).iter().filter(|s| s.pointer("/bot/id") == Some(&json!(b.id))).filter_map(|s| Some((s["id"].as_str()?.to_string(), roomfiles::works_in(s)?))).collect();
    // the turn it stands in: what its calls wrote, where they ran; the files that came with his words, whether those ask for one; what the bot has said last
    let (mut turn, mut came, mut asks, mut asked, mut said) = (Turn::new(dir, copies), HashSet::<String>::new(), false, String::new(), String::new());
    let (from, to) = (d["from"].as_i64().unwrap_or(0), d["to"].as_i64().unwrap_or(0));
    let mut at = (from - 1).max(to - PAGES * chatword::PAGE).max(0);
    'pages: for _ in 0..PAGES + 1 {
        let Ok(Value::Array(ev)) = chatword::ask(app, Method::GET, &format!("/projects/{ws}/sessions/{chat}/events?since={at}&limit={}&lite=1", chatword::PAGE), None).await else { return Err(SILENT.into()) };
        let whole = (ev.len() as i64) < chatword::PAGE;
        for e in &ev { let n = e["seq"].as_i64().unwrap_or(at); if n > to { break 'pages } at = at.max(n); turn.push(e); match e["kind"].as_str() { Some("user") if e["bot_event"].is_null() => { let (words, files) = chatfiles::parts(&chatfiles::text_of(e)); asks |= text::asks_for_a_file(&words); asked.push_str(&words); asked.push('\n'); came.extend(files.into_iter().map(|f| f.path)); } Some("assistant") => { let t = chatfiles::text_of(e); if !t.trim().is_empty() { said = t; } } _ => {} } }
        if whole { break }
    }
    let trail = turn.trail();
    let folders = { let (app, ws) = (app.clone(), ws.clone()); move |dir: String| -> BoxFuture<'static, Folder> { let (app, ws) = (app.clone(), ws.clone()); Box::pin(async move { listed(&app, &ws, &dir).await }) } };
    let mut disk = answerfiles::Disk::new(crate::routines::HOME, ASKS, folders);
    let mut found = answerfiles::where_to(&names, &turn, &trail, &mut disk).await;
    // what he has already: the files that have gone to this topic, those he has sent to this chat, the newest first
    let (gone, sent) = app.store.read(|c| Ok((rows::outs(c, "kind = 'file' AND channel = ?1 AND bot = ?2 AND state = 'sent' ORDER BY id DESC LIMIT 200", &[&ch.id, &b.id])?, chatfiles::laid_for(c, &ws, chat)?))).unwrap_or_default();
    // "send it once more", "here it is: `report.pdf`"
    let wanted: Vec<bool> = names.iter().map(|n| asks || text::hands_over(&said, answerfiles::last(&n.path))).collect();
    // … by its name alone, and this turn knows nothing of it: the last one he has of that name, where it lies still
    for (i, n) in names.iter().enumerate().filter(|(i, n)| wanted[*i] && !n.dir && answerfiles::is_result(&n.path) && !n.path.starts_with(['/', '~'])) {
        if found[i].is_some() { continue }
        let of = |p: &str| n.more.iter().chain([&n.path]).any(|r| p.ends_with(&format!("/{r}")) || !r.contains('/') && p.ends_with(&format!("/{}", roomfiles::called(std::slice::from_ref(r))[0])));
        if let Some(p) = gone.iter().filter_map(|o| o.body["path"].as_str()).chain(sent.iter().map(|x| x.0.as_str())).find(|p| of(p)) { found[i] = disk.file(p).await; }
    }
    if disk.silent && !last { return Err(SILENT.into()) }
    let word = d["word"].as_i64().unwrap_or(0);
    // what of it is there already: behind another text for the same word, as it is still; or he has handed it in by his tool in this very turn
    // (… and of what he says first whatever has gone there before, as it is still: a job that runs every hour and names yesterday's report does not bring it every hour)
    let had = app.store.read(|c| rows::outs(c, "kind = 'file' AND channel = ?1 AND bot = ?2 AND (word = ?3 AND word != 0 OR ?3 = 0 AND state = 'sent' OR key LIKE 'f:rep:%' AND at >= ?4)", &[&ch.id, &b.id, &word, &(turn.from - 2_000)])).unwrap_or_default();
    let had = |f: &There, name: &str| had.iter().any(|o| o.body["size"] == f.size && if o.key.starts_with("f:rep:") { o.body["name"] == name } else { o.body["path"] == f.path.as_str() && o.body["mtime"] == f.mtime });
    // what he has already, and it is as it was: the bot only speaks of it — "in `contract.docx` the term is 30 days" —, and it does not come with every answer that
    // does. By a link it goes; so it does when it is asked for or handed over, but for what has come with the very message this answers
    let has = |f: &There| {
        let called = |how: &dyn Fn(usize) -> bool| (0..names.len()).any(|i| found[i].as_ref().is_some_and(|x| x.path == f.path) && how(i));
        if called(&|i| names[i].how == answerfiles::How::Link) || trail.made.contains(&f.path) || trail.fixed.contains(&f.path) || f.mtime * 1000 > turn.from { return false }
        came.contains(&f.path) || !called(&|i| wanted[i]) && (sent.iter().any(|(p, n)| *p == f.path && *n == f.size) || gone.iter().any(|o| o.body["path"] == f.path.as_str() && o.body["size"] == f.size && o.body["mtime"] == f.mtime))
    };
    // a messenger is somebody else's server, and what keeps data may hold anything: it goes when the bot gives it — by a link, in so many words, when he is asked for
    // that very thing —, not when he only speaks of it: "it went through, `data/app.db` is intact"
    let stays = |f: &There| answerfiles::keeps_data(&f.path) && !(0..names.len()).any(|i| found[i].as_ref().is_some_and(|x| x.path == f.path) && (names[i].how == answerfiles::How::Link || text::gives_data(&asked, &said, answerfiles::last(&names[i].path))));
    let mut out = Found::default();
    for f in answerfiles::handed(&names, &found, d["work"] == true, &turn, &trail, crate::routines::HOME) {
        let name = roomfiles::title(&f.name);
        if had(&f, &name) || has(&f) || stays(&f) { continue }
        if f.size > GIVEN_MAX || out.files.len() >= GIVES { out.rest.push(name); continue }
        if f.size == 0 { out.no.push((name, t!("it is empty").into())); continue }
        match disk.plain(&f.path).await { Some(true) => {} Some(false) => { out.no.push((name, text::A_LINK.into())); continue } None if disk.silent && !last => return Err(SILENT.into()), None => { out.no.push((name, SILENT.into())); continue } }
        // (as it is now, whatever is written over it in the next turn)
        let id = hash(&[of, &f.path, &f.mtime.to_string(), &f.size.to_string()]);
        if !uploads::state(app, &id).1 { match copied(app, &ws, &f.path, &id).await { Ok(()) => {} Err(Broke::Big) => { out.rest.push(name); continue } Err(Broke::Full(w)) => { out.no.push((name, lower(&w))); continue } Err(Broke::Off(w)) if last => { tracing::warn!("channel “{}”: the file was not read: {w}", ch.name); out.no.push((name, t!("it could not be read").into())); continue } Err(Broke::Off(w)) => return Err(w) } }
        if crate::chanfmt::secret_name(&f.name) || secret(app, &id).await { uploads::erase(app, &[id]); out.no.push((name, text::SECRET.into())); continue }
        out.files.push(kept(app, ch, id, name, f.path, f.mtime));
    }
    Ok(out)
}
/// How file `id`, which is on the host, is shown best there.
fn kept(app: &App, ch: &Channel, id: String, name: String, path: String, mtime: i64) -> Kept {
    use std::io::Read;
    let (size, mut head) = (uploads::state(app, &id).0, Vec::new());
    let _ = std::fs::File::open(uploads::path(app, &id)).and_then(|f| f.take(HEAD).read_to_end(&mut head));
    Kept { how: shows(ch, &roomfiles::kind(&name, &head), size, roomfiles::side(&head)), id, name, size, path, mtime }
}
/// What is in a folder of the workspace, by its adapter's word.
async fn listed(app: &App, ws: &str, dir: &str) -> Folder {
    match roomfiles::fs(app, Method::GET, ws, "", &[("path", dir)], None, roomfiles::LOOK).await {
        Ok(v) => { let l = v["entries"].as_array().ok_or(())?; Ok(Some(l.iter().filter_map(|e| { let name = e["name"].as_str()?; Some(There { path: format!("{}/{name}", dir.trim_end_matches('/')), name: name.into(), dir: e["kind"] == "dir", link: e["link"] != false, size: e["size"].as_i64().unwrap_or(0), mtime: e["mtime"].as_i64().unwrap_or(0) }) }).collect())) }
        // (none like it, or it is not let in)
        Err(Off::Gone | Off::No(_)) => Ok(None),
        Err(_) => Err(()),
    }
}
/// The file at `path` of workspace `ws` as it is now, on the host from now on under `id`.
async fn copied(app: &App, ws: &str, path: &str, id: &str) -> Result<(), Broke> {
    let r = app.core_request(Method::GET, &format!("/projects/{ws}/fs/file")).map_err(|e| Broke::Off(format!("{e:#}")))?.query(&[("path", path)]).timeout(Duration::from_secs(300));
    let r = app.core_send(r).await.map_err(|e| Broke::Off(e.without_url().to_string()))?;
    if !r.status().is_success() { return Err(Broke::Off(said!("core {}", r.status().as_u16()).into())) }
    uploads::bring(app, id, 0, GIVEN_MAX, r).await.map(drop)
}
/// Whether file `id` is a text that has something like a key in it: read piece by piece, the end of each with the next.
async fn secret(app: &App, id: &str) -> bool {
    let path = uploads::path(app, id);
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        const PIECE: usize = 512 * 1024;
        const OVER: usize = 8 * 1024;
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        let (mut b, mut first) = (Vec::new(), true);
        loop {
            let keep = b.len().saturating_sub(OVER);
            b.drain(..keep);
            let n = (&mut f).take(PIECE as u64).read_to_end(&mut b).unwrap_or(0);
            if std::mem::take(&mut first) && b.iter().take(8_192).any(|x| *x == 0) { return false }
            if crate::chanfmt::has_secret(&String::from_utf8_lossy(&b)) { return true }
            if n < PIECE { return false }
        }
    }).await.unwrap_or(false)
}

/// What bot `bot` has handed in by his tool for reports (reports.rs), out of his main chat `chat`: it goes to his topic, its words first, then its files — which are among the uploads from now on —, once by its name in each channel he answers in. The rows of it.
pub fn report(app: &App, ch: &Channel, bot: &str, chat: &str, name: &str, md: &str, files: &[MsgFile], now: i64) -> Result<Vec<String>, String> {
    // (one a service of before has taken says nothing of its channel in its key)
    let (of, was) = (format!("rep:{}:{chat}:{name}", ch.id), format!("rep:{chat}:{name}"));
    let there = |c: &Connection| rows::outs(c, "channel = ?1 AND (key IN (?2, ?3) OR key LIKE ?4 OR key LIKE ?5)", &[&ch.id, &of, &was, &format!("f:{of}:%"), &format!("f:{was}:%")]).map(|l| l.into_iter().map(|o| o.key).collect::<Vec<_>>());
    let had = app.store.read(there).map_err(|e| format!("{e:#}"))?;
    if !had.is_empty() { return Ok(had) }
    let ids = { let _one = uploads::hand(app); uploads::keep(app, &files.iter().map(|f| f.path.clone().into()).collect::<Vec<_>>()).map_err(|Refusal(_, v)| v["error"].as_str().unwrap_or("").to_string())? };
    let kept: Vec<Kept> = ids.iter().zip(files).map(|(id, f)| kept(app, ch, id.clone(), roomfiles::title(&f.name), String::new(), 0)).collect();
    let row = |key: String, kind: &str, body: Value| Out { key, channel: ch.id.clone(), bot: bot.into(), kind: kind.into(), body, at: now, ..Default::default() };
    let done = app.store.tx(|c| {
        if !md.trim().is_empty() { rows::send(c, &row(of.clone(), "answer", json!({ "md": md })))?; }
        for (k, f) in kept.iter().enumerate() { rows::send(c, &row(format!("f:{of}:{k}"), "file", json!({ "file": f.id, "name": f.name, "size": f.size, "as": f.how, "of": of, "quiet": k > 0 || !md.trim().is_empty() })))?; }
        there(c)
    });
    msgrun::wake(app);
    done.map_err(|e| { let _one = uploads::hand(app); uploads::unkeep(app, &ids); format!("{e:#}") })
}
/// … how it stands: gone, refused, still on its way.
pub fn report_stands(app: &App, keys: &[String]) -> (usize, usize, usize) {
    let l = app.store.read(|c| rows::outs(c, "key IN (SELECT value FROM json_each(?1))", &[&json!(keys).to_string()])).unwrap_or_default();
    l.iter().fold((0, 0, 0), |(s, f, w), o| match o.state.as_str() { "sent" => (s + 1, f, w), "waiting" => (s, f, w + 1), _ => (s, f + 1, w) })
}

// ---------- in the queue (msgpost.rs) ----------

/// What a row of kind `file` is made of, in the order it goes.
pub fn parts(o: &Out) -> Vec<text::Part> {
    let s = |k: &str| o.body[k].as_str().unwrap_or("").to_string();
    o.body["as"].as_array().into_iter().flatten().map(|a| text::Part::Kept { file: s("file"), name: s("name"), photo: a == "photo", up: o.body["up"].as_str().map(str::to_string) }).collect()
}
/// How the text stands that `o` — a file, a line about files — is to go behind: `waiting` — `o` waits as well, wherever each of them goes: the topic of a bot who is switched off may be gone —; `failed` — alone `o` would say nothing: it goes with it, when that is sent once more (msgapi.rs `again`). None — it stands behind none, or that has gone.
pub fn text_of(app: &App, o: &Out) -> Option<String> { let of = o.body["of"].as_str()?; app.store.read(|c| rows::outs(c, "key = ?1 AND state IN ('waiting', 'failed')", &[&of])).ok()?.pop().map(|a| a.state) }
/// The messenger does not take it as a picture: it goes as a document alone. False — it was one.
pub fn no_picture(o: &mut Out) -> bool { let was = o.body["as"][0] == "photo"; if was { o.body["as"] = json!(["document"]); } was }
/// It has gone, every part of it: nobody needs it here any more.
pub fn gone(app: &App, o: &Out) { if let Some(f) = o.body["file"].as_str() { uploads::erase(app, &[f.to_string()]); } }
/// … and that is known: its answer has one file more (the word it belongs to).
pub fn went(c: &Connection, o: &Out) -> Result<Option<Word>> {
    if o.word == 0 || o.body["of"].as_str().is_none_or(|of| of != format!("a:{}", o.word)) { return Ok(None) }
    c.execute("INSERT INTO msgr_gave (word, n) VALUES (?1, 1) ON CONFLICT (word) DO UPDATE SET n = n + 1", [o.word])?;
    rows::word(c, o.word)
}
/// It will not go to the messenger of `ch`: a line says so.
pub fn not_gone(c: &Connection, ch: &Channel, o: &Out, now: i64) -> Result<()> {
    let name = o.body["name"].as_str().unwrap_or("").to_string();
    rows::send(c, &Out { key: format!("no:{}", o.key), channel: o.channel.clone(), bot: o.bot.clone(), place: o.place.clone(), thread: o.thread.clone(), kind: "line".into(), body: rows::line(&text::not_sent(&[(name, o.error.as_deref().map_or_else(|| t!("{} did not accept it", text::says(&ch.kind).name), lower))]), None, &[]), at: now, ..Default::default() }).map(drop)
}
/// The message of the text file `o` belongs to, when something else has come into that topic since: it says then what it is a file of.
pub fn under(app: &App, o: &Out) -> Option<String> {
    let of = o.body["of"].as_str()?;
    app.store.read(|c| {
        let Some(a) = rows::outs(c, "key = ?1 AND state = 'sent'", &[&of])?.pop() else { return Ok(None) };
        // (the messages of a chat are numbered in their order: `over` for the others)
        let last = a.taken.last().cloned().unwrap_or_default();
        let other: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_out WHERE channel = ?1 AND bot = ?2 AND state = 'sent' AND CAST(json_extract(taken, '$[0]') AS REAL) > CAST(?3 AS REAL) AND kind != 'note' AND COALESCE(json_extract(body, '$.of'), '') != ?4) OR EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND place = (SELECT place FROM msgr_places WHERE channel = ?1 AND bot = ?2) AND CAST(message AS REAL) > CAST(?3 AS REAL))", params![o.channel, o.bot, last, of], |r| r.get(0))?;
        Ok(a.taken.first().cloned().filter(|_| other))
    }).ok().flatten()
}
/// … where a file is a reply to nothing (Slack): the words that stand over it then.
pub fn over(app: &App, o: &Out) -> Option<String> {
    let of = o.body["of"].as_str()?;
    app.store.read(|c| {
        let Some(a) = rows::outs(c, "key = ?1 AND state = 'sent'", &[&of])?.pop() else { return Ok(None) };
        // (his messages are numbered by the time they were said, `<channel>/<time>`; of ours a file is not)
        let first = a.taken.first().cloned().unwrap_or_default();
        let other: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM msgr_out WHERE channel = ?1 AND bot = ?2 AND thread IS ?3 AND state = 'sent' AND kind != 'note' AND (done_at > ?4 OR done_at = ?4 AND id > ?6) AND COALESCE(json_extract(body, '$.of'), '') != ?5) OR EXISTS (SELECT 1 FROM msgr_words WHERE channel = ?1 AND thread IS ?3 AND place = ?7 AND message > ?8)", params![o.channel, o.bot, o.thread, a.done_at, of, a.id, first.split('/').next(), first], |r| r.get(0))?;
        Ok(other.then(|| text::belongs(a.body["md"].as_str().unwrap_or(""))))
    }).ok().flatten()
}
