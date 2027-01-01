//! The owner talks with his bots in a messenger: what the tables have of it, read and written. No messenger is named here: Telegram (telegram.rs) and Slack
//! (slack.rs) are two listeners and two senders behind these same records. The work is msgrun.rs and msgpost.rs, the words msgtext.rs, what is shown while a bot
//! works msglive.rs, the routes msgapi.rs.
//!
//! | table | what |
//! |---|---|
//! | `msgr_chats` | the chat of a channel (`notify.channels`) whose dialogue is on: whether it is laid out — topics on, the commands set —, what does not go |
//! | `msgr_tops` | a chat as the messenger has it, by the bot and its number — two channels may share one —: the last message known there (`top`), until when the messenger has asked us to wait (`hold`), since which message one of ours is astray that nobody will look for (`lost`: a notice) |
//! | `msgr_places` | where a bot answers there: his topic, his channel. A row without a bot is "Notifications". The place stays when the bot is switched off
//! (`answers`), and goes with the bot |
//! | `msgr_words` | what the owner has said: `open` — being said, a long message comes in pieces —, `asked` — to whom, he is asked —, `given` — it is record `inbox` of the host's inbox —, `done` — its end is in `msgr_out`. The row stays as long as the chat: the app marks the message and its answer by it |
//! | `msgr_out` | what goes to the messenger, in order: an answer, a line, a question, the message of state under a word that waits (`note`). What the messenger has taken of it is written down part by part; a part that was on its way when we heard no more of it is asked for before it goes again (`flying`) |
//! | `msgr_jobs` | what a command, a press or a stop asks for and is not done yet; a message that is to be written anew there |
//! | `msgr_asks` | the questions of the bots that stand there with their buttons |
//! | `msgr_marks` | the marks behind the buttons: each good once |
//! | `msgr_known` | the last messages there we know of, ours and what was written to the bot: any other number may be one of ours we have lost sight of |
//! | `msgr_seen` | the updates handled in the last two days: one that comes twice does nothing twice |
//! | `msgr_gave` | how many files have gone with the answer to a word: the app says so as long as the chat is there |
//! | `msgr_firsts`, `msgr_reads` | whether a bot writes there first (no row — he does); how far the journal of a chat of his has been looked through for what he says of his own accord (msgfirst.rs) |
//! | `msgr_ears`, `msgr_strangers` | what does not let us hear a token, since when; how many messages of others came to it, by the day. Of their words nothing is kept |
//! | `msgr_history` | of a messenger that does not give again what nobody heard (Slack): how far a place, or a thread in it, has been read, and when he spoke there last |
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// store.rs `open` runs it.
pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS msgr_chats (channel TEXT PRIMARY KEY, ready INTEGER NOT NULL DEFAULT 0, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0, error TEXT);
CREATE TABLE IF NOT EXISTS msgr_tops (chat TEXT PRIMARY KEY, top INTEGER NOT NULL DEFAULT 0, hold INTEGER NOT NULL DEFAULT 0, lost INTEGER);
CREATE TABLE IF NOT EXISTS msgr_places (channel TEXT NOT NULL, bot TEXT NOT NULL, answers INTEGER NOT NULL DEFAULT 0, place TEXT, name TEXT NOT NULL DEFAULT '', again INTEGER NOT NULL DEFAULT 0, flying INTEGER, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0, error TEXT, at INTEGER NOT NULL, PRIMARY KEY (channel, bot));
CREATE TABLE IF NOT EXISTS msgr_words (id INTEGER PRIMARY KEY AUTOINCREMENT, channel TEXT NOT NULL, key TEXT NOT NULL UNIQUE, message TEXT NOT NULL, heard TEXT NOT NULL DEFAULT '{}', place TEXT, bot TEXT NOT NULL DEFAULT '', state TEXT NOT NULL, said TEXT NOT NULL DEFAULT '[]', at INTEGER NOT NULL, until INTEGER NOT NULL DEFAULT 0,
  workspace TEXT NOT NULL DEFAULT '', chat TEXT NOT NULL DEFAULT '', inbox INTEGER, ask TEXT, floor INTEGER NOT NULL DEFAULT 0, began INTEGER, ended INTEGER, stop_at INTEGER, told TEXT, done_at INTEGER, went TEXT NOT NULL DEFAULT '', went_at INTEGER, error TEXT, leaves INTEGER NOT NULL DEFAULT 0, later INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS msgr_words_open ON msgr_words(state) WHERE state != 'done';
CREATE INDEX IF NOT EXISTS msgr_words_leaves ON msgr_words(id) WHERE leaves = 1;
CREATE INDEX IF NOT EXISTS msgr_words_chat ON msgr_words(workspace, chat);
CREATE INDEX IF NOT EXISTS msgr_words_inbox ON msgr_words(inbox) WHERE inbox IS NOT NULL;
CREATE TABLE IF NOT EXISTS msgr_out (id INTEGER PRIMARY KEY AUTOINCREMENT, key TEXT NOT NULL UNIQUE, channel TEXT NOT NULL, bot TEXT NOT NULL DEFAULT '', place TEXT, word INTEGER NOT NULL DEFAULT 0, kind TEXT NOT NULL, body TEXT NOT NULL, reply TEXT, way TEXT NOT NULL DEFAULT '', taken TEXT NOT NULL DEFAULT '[]', flying INTEGER, unsure INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL DEFAULT 'waiting', tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0, error TEXT, at INTEGER NOT NULL, done_at INTEGER);
CREATE INDEX IF NOT EXISTS msgr_out_waiting ON msgr_out(channel, id) WHERE state = 'waiting';
CREATE INDEX IF NOT EXISTS msgr_out_word ON msgr_out(word) WHERE word != 0;
CREATE TABLE IF NOT EXISTS msgr_jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, channel TEXT NOT NULL, bot TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL, data TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS msgr_asks (channel TEXT NOT NULL, key TEXT NOT NULL, bot TEXT NOT NULL, item INTEGER NOT NULL, ask INTEGER NOT NULL, epoch TEXT, question TEXT NOT NULL, message TEXT, state TEXT NOT NULL DEFAULT 'open', at INTEGER NOT NULL, PRIMARY KEY (channel, key));
CREATE TABLE IF NOT EXISTS msgr_marks (mark TEXT PRIMARY KEY, channel TEXT NOT NULL, kind TEXT NOT NULL, of TEXT NOT NULL, data TEXT NOT NULL, until INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS msgr_marks_of ON msgr_marks(kind, of);
CREATE TABLE IF NOT EXISTS msgr_seen (ear TEXT NOT NULL, id INTEGER NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (ear, id));
CREATE INDEX IF NOT EXISTS msgr_seen_at ON msgr_seen(at);
CREATE TABLE IF NOT EXISTS msgr_known (chat TEXT NOT NULL, message INTEGER NOT NULL, PRIMARY KEY (chat, message));
CREATE TABLE IF NOT EXISTS msgr_firsts (channel TEXT NOT NULL, bot TEXT NOT NULL, first INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (channel, bot));
CREATE TABLE IF NOT EXISTS msgr_gave (word INTEGER PRIMARY KEY, n INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS msgr_reads (channel TEXT NOT NULL, bot TEXT NOT NULL, chat TEXT NOT NULL, seen INTEGER NOT NULL, PRIMARY KEY (channel, bot, chat));
CREATE TABLE IF NOT EXISTS msgr_ears (ear TEXT PRIMARY KEY, trouble TEXT NOT NULL, words TEXT NOT NULL DEFAULT '', since INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS msgr_strangers (ear TEXT NOT NULL, day TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (ear, day));
CREATE TABLE IF NOT EXISTS msgr_history (channel TEXT NOT NULL, place TEXT NOT NULL, thread TEXT NOT NULL DEFAULT '', upto INTEGER NOT NULL, said INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (channel, place, thread));";
/// What the tables of the dialogue in Telegram have besides since there is one in Slack (store.rs `open` runs each, and one that is there already is no matter):
/// the thread a word was said in, and what goes there into one; the name the place of a bot was made ready for. (And what was added to them last.)
pub const COLUMNS: [&str; 6] = ["ALTER TABLE msgr_words ADD COLUMN thread TEXT", "ALTER TABLE msgr_words ADD COLUMN later INTEGER NOT NULL DEFAULT 0", "ALTER TABLE msgr_words ADD COLUMN leaves INTEGER NOT NULL DEFAULT 0", "ALTER TABLE msgr_out ADD COLUMN unsure INTEGER NOT NULL DEFAULT 0", "ALTER TABLE msgr_out ADD COLUMN thread TEXT", "ALTER TABLE msgr_places ADD COLUMN laid TEXT NOT NULL DEFAULT ''"];

/// So long an update that was handled is remembered: Telegram keeps what we have not confirmed for a day. No longer: after a week without a word it takes the next number at random, and that may be one of before.
const SEEN_MS: i64 = 2 * 86_400_000;

/// The chat of a channel at its messenger: `ready` — what it was laid out with last (telegram.rs `LAID`), 0 — not yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chat { pub channel: String, pub ready: i64, pub tries: i64, pub next_at: i64, pub error: Option<String> }
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Top { pub top: i64, pub hold: i64, pub lost: Option<i64> }
/// `answers` — the bot is switched on there; `place` — his topic, none — to be made; `name` — the name it has; `laid` — the name it was made ready for, where that is more than a name (slack.rs `ready`): none — it is not ready yet; `again` — it was gone there and was made anew, and nothing has landed in the new one yet; `flying` — a topic was asked for when this was the last message known there, and nobody has answered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place { pub channel: String, pub bot: String, pub answers: bool, pub place: Option<String>, pub name: String, pub again: bool, pub flying: Option<i64>, pub tries: i64, pub next_at: i64, pub error: Option<String>, pub laid: String }
/// A piece of what the owner has said: his own words; `quote` — the start of the message he replies to; `forwarded` — somebody else's text he has forwarded, and whose it is; `file` — a file that came with it; `voice` — what he has spoken, words once it is recognised (msgfiles.rs).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Piece { Own(String), Quote(String), Forwarded { from: String, text: String }, File(Sent), Voice(Sent) }
/// A file as the messenger has it: the message it came in, what the messenger gives it by (`id`), its name, its size (0 — not said), its kind; `photo` — a photograph, that is seen in the message and not sent as a file; `from` — whose it is, when the owner has forwarded it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sent { pub message: String, pub id: String, pub name: String, #[serde(default)] pub size: i64, #[serde(default)] pub mime: String, #[serde(default)] pub photo: bool, #[serde(default)] pub from: Option<String>, /// the question of a bot's he has spoken in reply to (`msgr_asks`)
    #[serde(default)] pub ask: Option<String> }
/// Whether nothing is said in it: what he has shared may be on its way still (slack.rs `shares_later`).
pub fn says_nothing(said: &[Piece]) -> bool { said.iter().all(|p| matches!(p, Piece::Quote(_))) }
/// His own words in it.
pub fn own_words(said: &[Piece]) -> String { said.iter().filter_map(|p| match p { Piece::Own(t) => Some(t.trim()), _ => None }).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n") }
/// `message` — where it begins, `heard` — every message it was said in, each with a sum of its text: by it an edit is known for one; of one he has spoken — `SPOKEN`. `at` — when he said it, by the messenger (ms); `until` — it may have more to come before that; `floor` — how far the journal of the chat went when it was given: his message stands behind that; `began` — where it stands,
/// `ended` — where the `result` of its answer does; `thread` — the message whose thread it was said in: what is said to it goes there too; `ask` — it is the answer to a question of the bot's, `<item>:<question>`; `told` — the line of `msgr_out` that has said already that it is over; `went` — `sent` | `failed` of the answer. `leaves` — 1: something was at work in his chat when his answer went, and what comes of it is told here too, a day at most; 2 — nothing more will —; `later` — how far what came behind the answer was told, or passed over.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Word { pub id: i64, pub channel: String, pub key: String, pub message: String, pub heard: BTreeMap<String, String>, pub place: Option<String>, pub bot: String, pub state: String, pub said: Vec<Piece>, pub at: i64, pub until: i64, pub workspace: String, pub chat: String, pub inbox: Option<i64>, pub ask: Option<String>, pub floor: i64, pub began: Option<i64>, pub ended: Option<i64>,
    pub stop_at: Option<i64>, pub told: Option<String>, pub done_at: Option<i64>, pub went: String, pub went_at: Option<i64>, pub error: Option<String>, pub thread: Option<String>, pub leaves: i64, pub later: i64 }
/// What goes out. It goes to the place of `bot` as it is then, or — without a bot, and when he has none — to `place` itself (none — outside the topics). `kind`: `answer` {md, quote} — in parts, by the messenger's own way or the way of before (`way` `plain`) —; `line` {text, link, buttons} — one message; `note`, the same,
/// that stands under a word while it waits and is written anew there; `file` {file, name, size, as, quiet} — one that lies among the uploads of the host (msgfiles.rs), as the messenger shows it best. `thread` — the thread of `place` it goes into. `state`: `waiting` | `sent` | `failed` | `gone` — it was taken away, or never went and is not to. `taken` — the messages the messenger has taken of it, part by part; `flying` — the next part was on its way when this was written, and the last message known there then: it may have landed. `unsure` — a part of it was not found there and went once more: it may stand there twice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Out { pub id: i64, pub key: String, pub channel: String, pub bot: String, pub place: Option<String>, pub word: i64, pub kind: String, pub body: Value, pub reply: Option<String>, pub way: String, pub taken: Vec<String>, pub flying: Option<i64>, pub unsure: bool, pub state: String, pub tries: i64, pub next_at: i64, pub error: Option<String>, pub at: i64, pub done_at: Option<i64>, pub thread: Option<String> }
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Job { pub id: i64, pub channel: String, pub bot: String, pub kind: String, pub data: Value, pub tries: i64, pub next_at: i64, pub at: i64 }
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ask { pub channel: String, pub key: String, pub bot: String, pub item: i64, pub ask: i64, pub epoch: Option<String>, pub question: String, pub message: Option<String>, pub state: String, pub at: i64 }
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mark { pub channel: String, pub kind: String, pub of: String, pub data: Value }
/// How far `place` — or `thread` in it — has been read (`upto`, by the messenger's own clock), and when the owner spoke there last (`said`, ms).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Read { pub channel: String, pub place: String, pub thread: String, pub upto: i64, pub said: i64 }

fn read<T: serde::de::DeserializeOwned + Default>(s: String) -> T { serde_json::from_str(&s).unwrap_or_default() }
fn text<T: serde::Serialize>(v: &T) -> String { serde_json::to_string(v).unwrap_or_else(|_| "null".into()) }
fn all<T>(c: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql], f: impl FnMut(&Row<'_>) -> rusqlite::Result<T>) -> Result<Vec<T>> { Ok(c.prepare(sql)?.query_map(p, f)?.collect::<rusqlite::Result<Vec<_>>>()?) }

// ---- reading: `cond` — SQL over the columns of the table ----

pub fn chat(c: &Connection, channel: &str) -> Result<Chat> { Ok(all(c, "SELECT channel, ready, tries, next_at, error FROM msgr_chats WHERE channel = ?1", &[&channel], |r| Ok(Chat { channel: r.get(0)?, ready: r.get(1)?, tries: r.get(2)?, next_at: r.get(3)?, error: r.get(4)? }))?.pop().unwrap_or_else(|| Chat { channel: channel.into(), ..Default::default() })) }
pub fn top(c: &Connection, chat: &str) -> Result<Top> { Ok(c.query_row("SELECT top, hold, lost FROM msgr_tops WHERE chat = ?1", [chat], |r| Ok(Top { top: r.get(0)?, hold: r.get(1)?, lost: r.get(2)? })).optional()?.unwrap_or_default()) }
pub fn places(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Place>> { all(c, &format!("SELECT channel, bot, answers, place, name, again, flying, tries, next_at, error, laid FROM msgr_places WHERE {cond}"), p, |r| Ok(Place { channel: r.get(0)?, bot: r.get(1)?, answers: r.get(2)?, place: r.get(3)?, name: r.get(4)?, again: r.get(5)?, flying: r.get(6)?, tries: r.get(7)?, next_at: r.get(8)?, error: r.get(9)?, laid: r.get(10)? })) }
pub fn place(c: &Connection, channel: &str, bot: &str) -> Result<Option<Place>> { Ok(places(c, "channel = ?1 AND bot = ?2", &[&channel, &bot])?.pop()) }
pub fn words(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Word>> {
    all(c, &format!("SELECT id, channel, key, message, place, bot, state, said, at, until, workspace, chat, inbox, floor, began, ended, stop_at, told, done_at, went, went_at, error, heard, ask, thread, leaves, later FROM msgr_words WHERE {cond}"), p, |r| Ok(Word { id: r.get(0)?, channel: r.get(1)?, key: r.get(2)?, message: r.get(3)?, place: r.get(4)?, bot: r.get(5)?, state: r.get(6)?, said: read(r.get(7)?), at: r.get(8)?, until: r.get(9)?,
        workspace: r.get(10)?, chat: r.get(11)?, inbox: r.get(12)?, floor: r.get(13)?, began: r.get(14)?, ended: r.get(15)?, stop_at: r.get(16)?, told: r.get(17)?, done_at: r.get(18)?, went: r.get(19)?, went_at: r.get(20)?, error: r.get(21)?, heard: read(r.get(22)?), ask: r.get(23)?, thread: r.get(24)?, leaves: r.get(25)?, later: r.get(26)? }))
}
pub fn word(c: &Connection, id: i64) -> Result<Option<Word>> { Ok(words(c, "id = ?1", &[&id])?.pop()) }
pub fn outs(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Out>> {
    all(c, &format!("SELECT id, key, channel, bot, place, word, kind, body, reply, way, taken, flying, state, tries, next_at, error, at, done_at, thread, unsure FROM msgr_out WHERE {cond}"), p, |r| Ok(Out { id: r.get(0)?, key: r.get(1)?, channel: r.get(2)?, bot: r.get(3)?, place: r.get(4)?, word: r.get(5)?, kind: r.get(6)?, body: read(r.get(7)?), reply: r.get(8)?, way: r.get(9)?,
        taken: read(r.get(10)?), flying: r.get(11)?, state: r.get(12)?, tries: r.get(13)?, next_at: r.get(14)?, error: r.get(15)?, at: r.get(16)?, done_at: r.get(17)?, thread: r.get(18)?, unsure: r.get(19)? }))
}
pub fn out(c: &Connection, id: i64) -> Result<Option<Out>> { Ok(outs(c, "id = ?1", &[&id])?.pop()) }
pub fn jobs(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Job>> { all(c, &format!("SELECT id, channel, bot, kind, data, tries, next_at, at FROM msgr_jobs WHERE {cond}"), p, |r| Ok(Job { id: r.get(0)?, channel: r.get(1)?, bot: r.get(2)?, kind: r.get(3)?, data: read(r.get(4)?), tries: r.get(5)?, next_at: r.get(6)?, at: r.get(7)? })) }
pub fn asks(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Ask>> { all(c, &format!("SELECT channel, key, bot, item, ask, epoch, question, message, state, at FROM msgr_asks WHERE {cond}"), p, |r| Ok(Ask { channel: r.get(0)?, key: r.get(1)?, bot: r.get(2)?, item: r.get(3)?, ask: r.get(4)?, epoch: r.get(5)?, question: r.get(6)?, message: r.get(7)?, state: r.get(8)?, at: r.get(9)? })) }

// ---- writing, within a change of the store ----

/// Update `id` of `ear` — a token, by the name of its bot — is handled now: false — it was before.
pub fn first_time(c: &Connection, ear: &str, id: i64, now: i64) -> Result<bool> {
    c.execute("DELETE FROM msgr_seen WHERE at < ?1", [now - SEEN_MS])?;
    Ok(c.execute("INSERT OR IGNORE INTO msgr_seen (ear, id, at) VALUES (?1, ?2, ?3)", params![ear, id, now])? > 0)
}
/// Message `n` is there, in `chat` of the messenger, and we know whose it is: one of ours, of the owner's, of anybody who writes to this bot. What comes after it has a higher number.
pub fn known(c: &Connection, chat: &str, n: i64) -> Result<()> {
    c.execute("INSERT INTO msgr_tops (chat, top) VALUES (?1, ?2) ON CONFLICT (chat) DO UPDATE SET top = MAX(top, excluded.top)", params![chat, n])?;
    c.execute("INSERT OR IGNORE INTO msgr_known (chat, message) VALUES (?1, ?2)", params![chat, n])?;
    c.execute("DELETE FROM msgr_known WHERE chat = ?1 AND message NOT IN (SELECT message FROM msgr_known WHERE chat = ?1 ORDER BY message DESC LIMIT 200)", [chat])?;
    Ok(())
}
pub fn is_known(c: &Connection, chat: &str, n: i64) -> Result<bool> { Ok(c.query_row("SELECT 1 FROM msgr_known WHERE chat = ?1 AND message = ?2", params![chat, n], |_| Ok(())).optional()?.is_some()) }
/// The messenger has asked us to wait until `until` with whatever goes to that chat.
pub fn hold(c: &Connection, chat: &str, until: i64) -> Result<()> { c.execute("INSERT INTO msgr_tops (chat, hold) VALUES (?1, ?2) ON CONFLICT (chat) DO UPDATE SET hold = MAX(hold, excluded.hold)", params![chat, until])?; Ok(()) }
/// A message of ours that nobody will look for — a notice — is on its way there: until it is known what came of it, it may stand behind the last one known. It is found before anything else is looked for, or it would pass for that.
pub fn astray(c: &Connection, chat: &str) -> Result<()> { c.execute("INSERT INTO msgr_tops (chat, lost) VALUES (?1, 0) ON CONFLICT (chat) DO UPDATE SET lost = COALESCE(lost, top)", [chat])?; Ok(()) }
pub fn found(c: &Connection, chat: &str) -> Result<()> { c.execute("UPDATE msgr_tops SET lost = NULL WHERE chat = ?1", [chat])?; Ok(()) }
/// A message of somebody else has come: it is counted, and that is all.
pub fn stranger(c: &Connection, ear: &str, day: &str) -> Result<()> {
    c.execute("DELETE FROM msgr_strangers WHERE ear = ?1 AND day != ?2", params![ear, day])?;
    c.execute("INSERT INTO msgr_strangers (ear, day, n) VALUES (?1, ?2, 1) ON CONFLICT (ear, day) DO UPDATE SET n = n + 1", params![ear, day])?;
    Ok(())
}
pub fn strangers(c: &Connection, ear: &str, day: &str) -> Result<i64> { Ok(c.query_row("SELECT n FROM msgr_strangers WHERE ear = ?1 AND day = ?2", params![ear, day], |r| r.get(0)).optional()?.unwrap_or(0)) }
/// What does not let us hear `ear` — a word the page knows, and the messenger's own —, since `now`: the same trouble since it began; None — it is heard. Whether that has changed.
pub fn hears(c: &Connection, ear: &str, trouble: Option<(&str, &str)>, now: i64) -> Result<bool> {
    let Some((code, words)) = trouble else { return Ok(c.execute("DELETE FROM msgr_ears WHERE ear = ?1", [ear])? > 0) };
    let was: Option<String> = c.query_row("SELECT trouble FROM msgr_ears WHERE ear = ?1", [ear], |r| r.get(0)).optional()?;
    if was.as_deref() == Some(code) { return Ok(false) }
    c.execute("INSERT INTO msgr_ears (ear, trouble, words, since) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (ear) DO UPDATE SET trouble = excluded.trouble, words = excluded.words", params![ear, code, words, now])?;
    Ok(true)
}
pub fn trouble(c: &Connection, ear: &str) -> Result<Option<(String, String, i64)>> { Ok(c.query_row("SELECT trouble, words, since FROM msgr_ears WHERE ear = ?1", [ear], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?) }

/// What the owner has said in one breath: a new word of his, `key` — the same one is there once. Its number; None — it was there.
pub fn say(c: &Connection, w: &Word) -> Result<Option<i64>> {
    let n = c.execute("INSERT INTO msgr_words (channel, key, message, place, bot, state, said, at, until, heard, workspace, chat, inbox, ask, floor, thread) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16) ON CONFLICT (key) DO NOTHING",
        params![w.channel, w.key, w.message, w.place, w.bot, w.state, text(&w.said), w.at, w.until, text(&w.heard), w.workspace, w.chat, w.inbox, w.ask, w.floor, w.thread])?;
    Ok((n > 0).then(|| c.last_insert_rowid()))
}
/// … and more of it: `w` as it is now.
pub fn say_more(c: &Connection, w: &Word) -> Result<()> { c.execute("UPDATE msgr_words SET said = ?2, until = ?3, heard = ?4 WHERE id = ?1 AND state = 'open'", params![w.id, text(&w.said), w.until, text(&w.heard)])?; Ok(()) }
/// Message `n` of ours stands there for sure: the owner has pressed the button with `mark` under it. Where nobody has answered for that one yet, it is in doubt no more.
pub fn seen_there(c: &Connection, channel: &str, mark: &str, n: &str, now: i64) -> Result<()> {
    let Some(mut o) = outs(c, "channel = ?1 AND flying IS NOT NULL AND instr(body, ?2)", &[&channel, &format!("\"m:{mark}\"")])?.pop() else { return Ok(()) };
    (o.taken, o.flying, o.tries, o.next_at, o.error, o.state, o.done_at) = (vec![n.to_string()], None, 0, 0, None, "sent".into(), Some(now));
    c.execute("UPDATE msgr_asks SET message = ?3 WHERE channel = ?1 AND 'q:' || channel || ':' || key = ?2", params![channel, o.key, n.to_string()])?;
    keep(c, &o)
}
/// Something is to go out, once by its `key`: its number, None — it is there already.
pub fn send(c: &Connection, o: &Out) -> Result<Option<i64>> {
    let n = c.execute("INSERT INTO msgr_out (key, channel, bot, place, word, kind, body, reply, at, thread) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT (key) DO NOTHING", params![o.key, o.channel, o.bot, o.place, o.word, o.kind, o.body.to_string(), o.reply, o.at, o.thread])?;
    Ok((n > 0).then(|| c.last_insert_rowid()))
}
/// `o` as its sender has it now. (Its body is another's to change: `rewrite`.)
pub fn keep(c: &Connection, o: &Out) -> Result<()> {
    c.execute("UPDATE msgr_out SET way = ?2, taken = ?3, flying = ?4, state = ?5, tries = ?6, next_at = ?7, error = ?8, done_at = ?9, unsure = ?10 WHERE id = ?1", params![o.id, o.way, text(&o.taken), o.flying, o.state, o.tries, o.next_at, o.error, o.done_at, o.unsure])?;
    Ok(())
}
pub fn rewrite(c: &Connection, id: i64, body: &Value) -> Result<()> { c.execute("UPDATE msgr_out SET body = ?2 WHERE id = ?1", params![id, body.to_string()])?; Ok(()) }
/// What is known of job `j` now: the next try begins with that.
pub fn later(c: &Connection, j: &Job) -> Result<()> { c.execute("UPDATE msgr_jobs SET data = ?2, tries = ?3, next_at = ?4 WHERE id = ?1", params![j.id, j.data.to_string(), j.tries, j.next_at])?; Ok(()) }
pub fn work(c: &Connection, j: &Job) -> Result<i64> { c.execute("INSERT INTO msgr_jobs (channel, bot, kind, data, next_at, at) VALUES (?1,?2,?3,?4,?5,?6)", params![j.channel, j.bot, j.kind, j.data.to_string(), j.next_at, j.at])?; Ok(c.last_insert_rowid()) }
pub fn worked(c: &Connection, id: i64) -> Result<()> { c.execute("DELETE FROM msgr_jobs WHERE id = ?1", [id])?; Ok(()) }

/// A new mark behind a button, good until `until`: what it does is `kind` and `data`; all marks of one `of` are over with the first of them.
pub fn mark(c: &Connection, channel: &str, kind: &str, of: &str, data: Value, until: i64) -> Result<String> {
    let m = uuid::Uuid::new_v4().simple().to_string()[..20].to_string();
    c.execute("INSERT INTO msgr_marks (mark, channel, kind, of, data, until) VALUES (?1,?2,?3,?4,?5,?6)", params![m, channel, kind, of, data.to_string(), until])?;
    Ok(m)
}
/// The mark that was pressed in the chat of `channel`: what it does. (Whoever does it says that it is over: `unmark`.)
pub fn pressed(c: &Connection, channel: &str, mark: &str, now: i64) -> Result<Option<Mark>> {
    Ok(c.query_row("SELECT channel, kind, of, data FROM msgr_marks WHERE mark = ?1 AND channel = ?2 AND until > ?3", params![mark, channel, now], |r| Ok(Mark { channel: r.get(0)?, kind: r.get(1)?, of: r.get(2)?, data: read(r.get(3)?) })).optional()?)
}
pub fn unmark(c: &Connection, kind: &str, of: &str) -> Result<()> { c.execute("DELETE FROM msgr_marks WHERE kind = ?1 AND of = ?2", params![kind, of])?; Ok(()) }

/// Bot `bot` answers in `channel` from now on, or no more. The row of "Notifications" comes with the first of
/// them.
pub fn switch(c: &Connection, channel: &str, bot: &str, on: bool, now: i64) -> Result<bool> {
    if on { return Ok(c.execute("INSERT INTO msgr_places (channel, bot, answers, at) VALUES (?1, ?2, 1, ?3) ON CONFLICT (channel, bot) DO UPDATE SET answers = 1, again = 0, tries = 0, next_at = 0, error = NULL, laid = '' WHERE answers = 0", params![channel, bot, now])? > 0) }
    Ok(c.execute("UPDATE msgr_places SET answers = 0 WHERE channel = ?1 AND bot = ?2 AND answers = 1", params![channel, bot])? > 0)
}
/// The topic of `bot` in `channel` is there no more: it is made anew, once — until something has landed in the new one. False: it was, and that one is gone as well.
pub fn lost(c: &Connection, channel: &str, bot: &str, was: &str) -> Result<bool> {
    if c.execute("UPDATE msgr_places SET place = NULL, name = '', laid = '', again = 1, tries = 0, next_at = 0 WHERE channel = ?1 AND bot = ?2 AND place = ?3 AND again = 0", params![channel, bot, was])? > 0 { return Ok(true) }
    // (somebody has found that out a moment ago, and it is made anew by now)
    Ok(place(c, channel, bot)?.is_some_and(|p| p.place.as_deref() != Some(was)))
}

/// A bot is deleted: his places and his questions go, what he owes is told to be over by whoever finds his words open (msgrun.rs `mend`) — where they were said, which is his topic still.
pub fn bot_gone(c: &Connection, bot: &str) -> Result<()> {
    // (a question of his that has not gone goes nowhere. What was on its way is looked for by what it says)
    c.execute("UPDATE msgr_out SET state = 'gone', body = CASE WHEN flying IS NULL THEN '{}' ELSE body END, done_at = at WHERE bot = ?1 AND state = 'waiting' AND key LIKE 'q:%'", [bot])?;
    // (a thread is one of the place it was said in, and of no other)
    c.execute("UPDATE msgr_out SET thread = NULL WHERE bot = ?1 AND state = 'waiting' AND place IS NOT COALESCE((SELECT p.place FROM msgr_places p WHERE p.channel = msgr_out.channel AND p.bot = msgr_out.bot), place)", [bot])?;
    c.execute("UPDATE msgr_out SET place = COALESCE((SELECT p.place FROM msgr_places p WHERE p.channel = msgr_out.channel AND p.bot = msgr_out.bot), place), bot = '' WHERE bot = ?1 AND state = 'waiting'", [bot])?;
    c.execute("DELETE FROM msgr_places WHERE bot = ?1", [bot])?;
    for t in ["msgr_firsts", "msgr_reads"] { c.execute(&format!("DELETE FROM {t} WHERE bot = ?1"), [bot])?; }
    c.execute("DELETE FROM msgr_asks WHERE bot = ?1", [bot])?;
    c.execute("DELETE FROM msgr_marks WHERE kind = 'ask' AND of NOT IN (SELECT key FROM msgr_asks)", [])?;
    c.execute("DELETE FROM msgr_jobs WHERE bot = ?1", [bot])?;
    Ok(())
}
/// The dialogue in `channel` is off, or the channel is: what was open there is over, and nothing is told of it any more — the app has it all, and tells of it in its own ways again. A message of state goes from the chat, and an open question. The topics and the switches stay for the next time.
pub fn quiet(c: &Connection, channel: &str, now: i64) -> Result<()> {
    c.execute("DELETE FROM msgr_jobs WHERE channel = ?1 AND kind != 'remove'", [channel])?;
    // (a question that stands there goes with its buttons, which would do nothing from now on; while it is open it is asked anew the next time)
    for q in asks(c, "channel = ?1 AND state = 'open' AND message IS NOT NULL", &[&channel])? { work(c, &Job { channel: channel.into(), kind: "remove".into(), data: json!({ "message": q.message }), at: now, ..Default::default() })?; }
    c.execute("UPDATE msgr_out SET key = key || ':' || id WHERE channel = ?1 AND key LIKE 'q:%'", [channel])?;
    for t in ["msgr_marks", "msgr_asks"] { c.execute(&format!("DELETE FROM {t} WHERE channel = ?1"), [channel])?; }
    c.execute("DELETE FROM msgr_words WHERE channel = ?1 AND inbox IS NULL AND state != 'done'", [channel])?;
    c.execute("UPDATE bot_inbox SET ends = 0 WHERE n IN (SELECT inbox FROM msgr_words WHERE channel = ?1 AND state != 'done')", [channel])?;
    c.execute("UPDATE msgr_words SET state = 'done', said = '[]', done_at = COALESCE(done_at, ?2) WHERE channel = ?1 AND state != 'done'", params![channel, now])?;
    c.execute("UPDATE msgr_words SET leaves = 2 WHERE channel = ?1 AND leaves = 1", [channel])?;
    for o in outs(c, "channel = ?1 AND kind = 'note' AND state = 'sent'", &[&channel])? { if let Some(n) = o.taken.first() { work(c, &Job { channel: channel.into(), kind: "remove".into(), data: json!({ "message": n }), at: now, ..Default::default() })?; } }
    c.execute("UPDATE msgr_out SET state = 'gone', body = CASE WHEN flying IS NULL THEN '{}' ELSE body END, done_at = ?2 WHERE channel = ?1 AND (state = 'waiting' OR kind = 'note' AND state = 'sent')", params![channel, now])?;
    Ok(())
}
/// A channel is deleted: everything of it goes but the words, by which the app marks the messages of the chats.
pub fn channel_gone(c: &Connection, channel: &str, now: i64) -> Result<()> {
    quiet(c, channel, now)?;
    for t in ["msgr_chats", "msgr_places", "msgr_out", "msgr_jobs", "msgr_firsts", "msgr_reads", "msgr_history"] { c.execute(&format!("DELETE FROM {t} WHERE channel = ?1"), [channel])?; }
    Ok(())
}
/// … but where its bots have answered, when that stands there for good and `at` alone can go on in it (`Channel::at`: the app, and his private messages with it): that is kept under this name.
pub fn keeps_rooms(c: &Connection, channel: &str, at: &str) -> Result<()> {
    c.execute("DELETE FROM msgr_places WHERE channel = ?1", [at])?;
    c.execute("INSERT INTO msgr_places (channel, bot, place, name, laid, at) SELECT ?2, bot, place, name, laid, at FROM msgr_places WHERE channel = ?1 AND bot != '' AND place IS NOT NULL", params![channel, at])?;
    Ok(())
}
/// … it is connected again, as `channel`: these are its rooms.
pub fn rooms_back(c: &Connection, channel: &str, at: &str, now: i64) -> Result<Vec<String>> {
    c.execute("INSERT OR IGNORE INTO msgr_places (channel, bot, place, name, laid, at) SELECT ?1, bot, place, name, laid, ?3 FROM msgr_places WHERE channel = ?2", params![channel, at, now])?;
    let rooms = places(c, "channel = ?1", &[&at])?.into_iter().filter_map(|p| p.place).collect();
    c.execute("DELETE FROM msgr_places WHERE channel = ?1", [at])?;
    Ok(rooms)
}
/// What the app marks in chat `chat`: the owner's messages that came from a messenger, the newest `max` of them, oldest first.
pub fn marked(c: &Connection, ws: &str, chat: &str, max: i64) -> Result<Vec<Word>> { let mut l = words(c, "workspace = ?1 AND chat = ?2 AND inbox IS NOT NULL ORDER BY id DESC LIMIT ?3", &[&ws, &chat, &max])?; l.reverse(); Ok(l) }

/// `Word::until` of a word that is being given to its bot this moment: nothing more comes into it — a late part of its album, a change of its text —, though it is `open` still. (The service may fall in between: then it is given again, as it is.)
pub const GOES: i64 = -1;
/// Word `w` is given now, as it was read: whether it is that still. False — something has come into it meanwhile, or it is open no more.
pub fn goes(c: &Connection, w: &Word) -> Result<bool> {
    let same = word(c, w.id)?.is_some_and(|x| x.state == "open" && x.said == w.said);
    if same { c.execute("UPDATE msgr_words SET until = ?2 WHERE id = ?1", params![w.id, GOES])?; }
    Ok(same)
}
/// How a message he has spoken stands in `Word::heard`: this, and the sum of what is written beside it behind a colon — of one of before nothing.
pub const SPOKEN: &str = "voice";
pub fn spoken(sum: &str) -> bool { sum.starts_with(SPOKEN) }
/// Whether bot `bot` writes in `channel` first: he does until the owner says otherwise.
pub fn first(c: &Connection, channel: &str, bot: &str) -> Result<bool> { Ok(c.query_row("SELECT first FROM msgr_firsts WHERE channel = ?1 AND bot = ?2", [channel, bot], |r| r.get(0)).optional()?.unwrap_or(true)) }
pub fn set_first(c: &Connection, channel: &str, bot: &str, on: bool) -> Result<()> { c.execute("INSERT INTO msgr_firsts (channel, bot, first) VALUES (?1, ?2, ?3) ON CONFLICT (channel, bot) DO UPDATE SET first = excluded.first", params![channel, bot, on])?; Ok(()) }
/// How far the journal of chat `chat` of a bot has been looked through for what he says there of his own accord; None — it has not been.
pub fn seen(c: &Connection, channel: &str, bot: &str, chat: &str) -> Result<Option<i64>> { Ok(c.query_row("SELECT seen FROM msgr_reads WHERE channel = ?1 AND bot = ?2 AND chat = ?3", [channel, bot, chat], |r| r.get(0)).optional()?) }
pub fn see(c: &Connection, channel: &str, bot: &str, chat: &str, seen: i64) -> Result<()> { c.execute("INSERT INTO msgr_reads (channel, bot, chat, seen) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (channel, bot, chat) DO UPDATE SET seen = excluded.seen", params![channel, bot, chat, seen])?; Ok(()) }

/// Where what is said to word `w` goes besides the place of its bot: into its thread, when it was said in that place.
pub fn thread_there(c: &Connection, w: &Word) -> Result<Option<String>> { let here = place(c, &w.channel, &w.bot)?.and_then(|p| p.place); Ok(w.thread.clone().filter(|_| w.place == here)) }
/// Whether what the bot said at event `at` of the chat of `word` is told there already for another word of his, since `since` (ms): as its answer, or as what came behind that. There is where this one is answered too: the same channel, the same thread — not another messenger, nor beside a thread. (A word that has no answer — its turn went with the process — has told nothing, wherever it ends. Older ones are none of these: the numbers of a journal begin anew when the owner edits a message of before in the app.)
pub fn told_for_another(c: &Connection, word: &Word, at: i64, since: i64) -> Result<bool> {
    let l = words(c, "workspace = ?1 AND chat = ?2 AND channel = ?6 AND id != ?4 AND state = 'done' AND (ended = ?3 AND done_at >= ?5 AND EXISTS (SELECT 1 FROM msgr_out o WHERE o.key = 'a:' || msgr_words.id AND o.kind = 'answer' AND o.state IN ('waiting', 'sent')) OR EXISTS (SELECT 1 FROM msgr_out o WHERE o.key = 'l:' || msgr_words.id || ':' || ?3 AND o.at >= ?5))", &[&word.workspace, &word.chat, &at, &word.id, &since, &word.channel])?;
    let here = thread_there(c, word)?;
    for w in &l { if thread_there(c, w)? == here { return Ok(true) } }
    Ok(false)
}
// ---- what is read there, of a messenger that does not give again what nobody heard ----

pub fn reads(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Read>> { all(c, &format!("SELECT channel, place, thread, upto, said FROM msgr_history WHERE {cond}"), p, |r| Ok(Read { channel: r.get(0)?, place: r.get(1)?, thread: r.get(2)?, upto: r.get(3)?, said: r.get(4)? })) }
/// `place`, or `thread` in it, is read from `from` on, if it was not before; he has spoken there at `said` (0 — he has not).
pub fn reads_from(c: &Connection, channel: &str, place: &str, thread: &str, from: i64, said: i64) -> Result<()> {
    c.execute("INSERT INTO msgr_history (channel, place, thread, upto, said) VALUES (?1,?2,?3,?4,?5) ON CONFLICT (channel, place, thread) DO UPDATE SET said = MAX(said, excluded.said)", params![channel, place, thread, from, said])?;
    Ok(())
}
/// … it has been read up to `upto`: never back.
pub fn read_upto(c: &Connection, r: &Read, upto: i64) -> Result<()> { c.execute("UPDATE msgr_history SET upto = MAX(upto, ?4) WHERE channel = ?1 AND place = ?2 AND thread = ?3", params![r.channel, r.place, r.thread, upto])?; Ok(()) }

/// The key of the line of state under word `word`: one for each.
pub fn note_key(word: i64) -> String { format!("n:{word}") }
/// … of what came behind its answer, at event `at` of the journal: it is no answer to the word — whether that has gone, or is to go once more, is no matter of its.
pub fn late_key(word: i64, at: i64) -> String { format!("l:{word}:{at}") }
pub fn is_late(o: &Out) -> bool { o.key.starts_with("l:") }
/// How many files have gone with the answer to word `word`.
pub fn gave(c: &Connection, word: i64) -> Result<i64> { Ok(c.query_row("SELECT n FROM msgr_gave WHERE word = ?1", [word], |r| r.get(0)).optional()?.unwrap_or(0)) }
/// The body of a message of one line, plain words, with its buttons — `[[(label, data)]]` — and a link behind it.
pub fn line(words: &str, link: Option<(&str, &str)>, buttons: &[Vec<(String, String)>]) -> Value { json!({ "text": words, "link": link, "buttons": buttons }) }
