//! The rooms of the bots: a shared chat of the owner and two to six bots of one workspace. Here is what the tables have of them, read and written; who
//! speaks next is roomrules.rs, the texts are roomtext.rs, the work — chats, deliveries, ends, stops — is roomrun.rs, the routes roomapi.rs.
//!
//! A **line** is one row of a room's feed: a message of the owner, an answer of a bot, a note of the service in place of one. It gets its number when it is
//! ready, in the change of the store that writes it: whatever a bot said after another one was asked is always newer than what that one was given.
use crate::roomrules::{Ask, Is, Left, Request, State, Turn};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

/// store.rs `open` runs it.
pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS rooms (id TEXT PRIMARY KEY, rid TEXT NOT NULL UNIQUE, workspace TEXT NOT NULL, name TEXT NOT NULL, lead TEXT NOT NULL, everyone INTEGER NOT NULL DEFAULT 0, about TEXT NOT NULL DEFAULT '', n INTEGER NOT NULL DEFAULT 0,
  day_usd REAL NOT NULL DEFAULT 0, day TEXT NOT NULL DEFAULT '', day_cost REAL NOT NULL DEFAULT 0, day_more REAL NOT NULL DEFAULT 0, day_unpriced INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS rooms_ws ON rooms(workspace);
CREATE TABLE IF NOT EXISTS room_members (room TEXT NOT NULL, bot TEXT NOT NULL, pos INTEGER NOT NULL, chat TEXT, read INTEGER NOT NULL DEFAULT 0, seen_seq INTEGER NOT NULL DEFAULT 0, counted REAL NOT NULL DEFAULT 0, unpriced INTEGER NOT NULL DEFAULT 0, stop_at INTEGER, joined_at INTEGER NOT NULL, left_at INTEGER, kept TEXT, PRIMARY KEY (room, bot));
CREATE INDEX IF NOT EXISTS room_members_bot ON room_members(bot);
CREATE TABLE IF NOT EXISTS room_feed (room TEXT NOT NULL, n INTEGER NOT NULL, kind TEXT NOT NULL, bot TEXT NOT NULL DEFAULT '', request INTEGER NOT NULL DEFAULT 0, rid TEXT, asked TEXT NOT NULL DEFAULT '[]', text TEXT NOT NULL DEFAULT '', data TEXT NOT NULL DEFAULT '{}', at INTEGER NOT NULL, PRIMARY KEY (room, n));
CREATE UNIQUE INDEX IF NOT EXISTS room_feed_rid ON room_feed(room, rid) WHERE rid IS NOT NULL;
CREATE INDEX IF NOT EXISTS room_feed_request ON room_feed(request);
CREATE TABLE IF NOT EXISTS room_requests (id INTEGER PRIMARY KEY AUTOINCREMENT, room TEXT NOT NULL, state TEXT NOT NULL, why TEXT NOT NULL DEFAULT '', round INTEGER NOT NULL, hands INTEGER NOT NULL, most INTEGER NOT NULL, own TEXT NOT NULL, closed TEXT NOT NULL, held TEXT NOT NULL,
  cost REAL NOT NULL DEFAULT 0, unpriced INTEGER NOT NULL DEFAULT 0, told INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, done_at INTEGER);
CREATE UNIQUE INDEX IF NOT EXISTS room_requests_open ON room_requests(room) WHERE state = 'open';
CREATE INDEX IF NOT EXISTS room_requests_room ON room_requests(room, id);
CREATE TABLE IF NOT EXISTS room_turns (id INTEGER PRIMARY KEY AUTOINCREMENT, request INTEGER NOT NULL, room TEXT NOT NULL, round INTEGER NOT NULL, bot TEXT NOT NULL, caller TEXT NOT NULL, everyone INTEGER NOT NULL, closing INTEGER NOT NULL, pressed INTEGER NOT NULL DEFAULT 0, msgs TEXT NOT NULL, state TEXT NOT NULL, begun INTEGER NOT NULL DEFAULT 0, upto INTEGER, line INTEGER,
  inbox INTEGER, chat TEXT, read_was INTEGER, given_at INTEGER, moved_at INTEGER, waits_since INTEGER, waits_for TEXT, waits_until INTEGER, stop TEXT, from_seq INTEGER, to_seq INTEGER, answers TEXT NOT NULL DEFAULT '[]', at INTEGER NOT NULL, done_at INTEGER);
CREATE INDEX IF NOT EXISTS room_turns_request ON room_turns(request);
CREATE INDEX IF NOT EXISTS room_turns_inbox ON room_turns(inbox);
CREATE INDEX IF NOT EXISTS room_turns_going ON room_turns(room) WHERE state != 'done';
CREATE TABLE IF NOT EXISTS room_gone (workspace TEXT NOT NULL, chat TEXT NOT NULL, at INTEGER NOT NULL, next_at INTEGER NOT NULL DEFAULT 0, stopped INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (workspace, chat));
CREATE TABLE IF NOT EXISTS room_files (file TEXT PRIMARY KEY, room TEXT NOT NULL, n INTEGER NOT NULL DEFAULT 0, bot TEXT NOT NULL DEFAULT '', turn INTEGER NOT NULL DEFAULT 0, report TEXT NOT NULL DEFAULT '', name TEXT NOT NULL, mime TEXT NOT NULL DEFAULT '', size INTEGER NOT NULL, at INTEGER NOT NULL, laid TEXT NOT NULL DEFAULT '[]', gone INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS room_files_line ON room_files(room, n);
CREATE INDEX IF NOT EXISTS room_files_turn ON room_files(turn) WHERE turn != 0;
CREATE UNIQUE INDEX IF NOT EXISTS room_files_report ON room_files(report, name) WHERE report != '';
CREATE TABLE IF NOT EXISTS room_litter (workspace TEXT NOT NULL, path TEXT NOT NULL, PRIMARY KEY (workspace, path));";
/// What an older base does not have (store.rs `open`, behind the tables of the jobs): a statement that has run before fails, and that is passed by.
pub const COLUMNS: [&str; 16] = [
    "ALTER TABLE rooms ADD COLUMN about_at INTEGER NOT NULL DEFAULT 0", "ALTER TABLE rooms ADD COLUMN anew INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE room_members ADD COLUMN since INTEGER NOT NULL DEFAULT 0", "ALTER TABLE room_members ADD COLUMN about_at INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE room_feed ADD COLUMN hid INTEGER NOT NULL DEFAULT 0", "ALTER TABLE room_requests ADD COLUMN job INTEGER", "ALTER TABLE room_turns ADD COLUMN hush INTEGER NOT NULL DEFAULT 0", "ALTER TABLE room_turns ADD COLUMN owes TEXT NOT NULL DEFAULT '{}'",
    "ALTER TABLE room_gone ADD COLUMN room TEXT NOT NULL DEFAULT ''", "ALTER TABLE room_gone ADD COLUMN counted REAL NOT NULL DEFAULT 0", "ALTER TABLE room_gone ADD COLUMN unpriced INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE bot_jobs ADD COLUMN room TEXT NOT NULL DEFAULT ''", "ALTER TABLE bot_jobs ADD COLUMN asks TEXT NOT NULL DEFAULT 'lead'", "ALTER TABLE bot_jobs ADD COLUMN rid TEXT",
    "CREATE UNIQUE INDEX IF NOT EXISTS bot_jobs_rid ON bot_jobs(room, rid) WHERE rid IS NOT NULL", "ALTER TABLE bot_job_runs ADD COLUMN request INTEGER"];

pub const ROOMS_MAX: usize = 12;
pub const BOTS_MIN: usize = 2;
pub const BOTS_MAX: usize = 6;
pub const NAME_MAX: usize = 60;
/// Why a turn that was given is to end (`Row::stop`): the owner's ■ of this bot, or of the whole room; it makes way for the owner's word; the workspace stopped
/// under it, and the request stands; its engine does not start. The feed says "stopped by you" of the first alone: of the second one line has said it, the owner
/// did none of the others.
pub const HALT_BOT: &str = "bot";
pub const HALT_ROOM: &str = "room";
pub const HALT_WAY: &str = "way";
pub const HALT_WORKSPACE: &str = "workspace";
pub const HALT_ENGINE: &str = "engine";
/// … the owner has taken its bot out of the room: nothing he says comes into the feed
pub const HALT_OUT: &str = "out";
/// A line of a bot keeps so many characters of its answer; the whole of it stays in the chat.
pub const ANSWER_MAX: usize = 64_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Member { pub bot: String, pub chat: Option<String>, /// the last line of the feed the bot was given
    pub read: i64, pub seen_seq: u64, /// what the bot's chat here and its workers have cost, as far as the room has counted it
    pub counted: f64, /// … and how many of their turns had no price then
    pub unpriced: i64, /// ■ of the owner that the chat has not carried out yet, when (ms): the bot is given nothing before it has
    pub stop_at: Option<i64>, pub left_at: Option<i64>, /// name, handle and face of one that was deleted: his lines stay
    pub kept: Option<Value>, /// the line he came with, when the room was there already; which of the owner's instructions his chat has (`about_at` of the room; 0 — none, `LOST`, `OFF`)
    pub since: i64, pub about_at: i64, /// when he came, last (ms)
    pub joined_at: i64 }
/// `Member::about_at`: he had some, and his chat may have them no more — what holds now he is told with his next turn, that they hold no more as well; that he was told with the turn he has, and has heard it once that comes to its end.
pub const LOST: i64 = -1;
pub const OFF: i64 = -2;
impl Member {
    /// What his chat has said and nobody has read yet comes into no feed: he is out of the room, or has come back and the ■ that came back with him (`joins`) is not carried out yet — it was said while he was out.
    pub fn unheard(&self) -> bool { self.left_at.is_some() || self.stop_at == Some(self.joined_at) }
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Room { pub id: String, pub workspace: String, pub name: String, pub lead: String, pub everyone: bool, pub n: i64, pub day_usd: f64, pub day: String, pub day_cost: f64, pub day_more: f64, pub day_unpriced: bool, pub created_at: i64, pub updated_at: i64, pub members: Vec<Member>, /// the owner's instructions for every bot here, and their version; the line behind which the talk has begun anew
    pub about: String, pub about_at: i64, pub anew: i64 }
impl Room {
    /// The bots in the room now, in their order.
    pub fn bots(&self) -> Vec<String> { self.members.iter().filter(|m| m.left_at.is_none()).map(|m| m.bot.clone()).collect() }
    pub fn member(&self, bot: &str) -> Option<&Member> { self.members.iter().find(|m| m.bot == bot) }
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Line { pub n: i64, pub kind: String, pub bot: String, pub request: i64, pub rid: Option<String>, pub asked: Vec<String>, pub text: String, pub data: Value, pub at: i64 }
/// A request as the tables have it: the rules' part and the service's own.
#[derive(Debug, Clone, PartialEq)]
pub struct Req { pub id: i64, pub room: String, pub q: Request, pub cost: f64, pub unpriced: bool, /// what the owner was notified of: 0 — nothing, 1 — that it can only wait, 2 — how it ended
    pub told: u8, pub created_at: i64, pub done_at: Option<i64>, /// the schedule it is a run of, while nobody but the schedule has spoken in it
    pub job: Option<i64>, was: Vec<Turn> }
/// What the service keeps of a turn beside the rules' part.
#[derive(Debug, Clone, PartialEq)]
pub struct Row { pub id: i64, pub request: i64, pub room: String, pub bot: String, pub caller: String, pub is: Is, pub begun: bool, pub everyone: bool, pub closing: bool, pub pressed: bool, pub msgs: Vec<i64>, pub line: Option<i64>, pub inbox: Option<i64>, pub chat: Option<String>, /// how far its bot had read the feed before it was given
    pub read_was: Option<i64>, pub upto: Option<i64>, pub given_at: Option<i64>, /// when its present state began (ms)
    pub moved_at: Option<i64>, /// since when it waits, whatever the reason; for what; until when, if that is known
    pub waits_since: Option<i64>, pub waits_for: Option<String>, pub waits_until: Option<i64>, /// it is to end without its answer, and why (`HALT_…`): the adapter's word ends it
    pub stop: Option<String>, pub from_seq: Option<i64>, pub to_seq: Option<i64>, /// the asks it was given, as its answer shows them: `[{by, text}]`
    pub answers: Value, pub at: i64, pub done_at: Option<i64>, /// he was told that he may keep silent
    pub hush: bool, /// what his chat had at work from before when it was given — workers, commands left running, by their ids —, each with the turn it is of (roomjobs.rs `whose`)
    pub owes: Value }

fn list(s: &str) -> Vec<String> { serde_json::from_str(s).unwrap_or_default() }
fn nums(s: &str) -> Vec<i64> { serde_json::from_str(s).unwrap_or_default() }
fn text<T: serde::Serialize>(v: &T) -> String { serde_json::to_string(v).unwrap_or_else(|_| "[]".into()) }
pub fn is_word(i: Is) -> &'static str { match i { Is::Line => "line", Is::Sent => "sent", Is::Late => "late", Is::Done => "done" } }
fn is_of(w: &str) -> Is { match w { "line" => Is::Line, "sent" => Is::Sent, "late" => Is::Late, _ => Is::Done } }
pub fn state_word(s: State) -> &'static str { match s { State::Open => "open", State::Over => "over", State::Limit => "limit", State::Stopped => "stopped" } }
fn state_of(w: &str) -> State { match w { "open" => State::Open, "limit" => State::Limit, "stopped" => State::Stopped, _ => State::Over } }
fn why_of(w: &str) -> &'static str { use crate::roomrules::*; [ASKS, LAST, DAY, WORKSPACE, BY_OWNER].into_iter().find(|x| *x == w).unwrap_or("") }

// ---- reading ----

pub fn rooms(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Room>> {
    let mut st = c.prepare(&format!("SELECT id, workspace, name, lead, everyone, n, day_usd, day, day_cost, day_more, day_unpriced, created_at, updated_at, about, about_at, anew FROM rooms WHERE {cond}"))?;
    let mut all = st.query_map(p, |r| Ok(Room { id: r.get(0)?, workspace: r.get(1)?, name: r.get(2)?, lead: r.get(3)?, everyone: r.get(4)?, n: r.get(5)?, day_usd: r.get(6)?, day: r.get(7)?, day_cost: r.get(8)?, day_more: r.get(9)?, day_unpriced: r.get(10)?, created_at: r.get(11)?, updated_at: r.get(12)?, members: vec![], about: r.get(13)?, about_at: r.get(14)?, anew: r.get(15)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut st = c.prepare_cached("SELECT bot, chat, read, seen_seq, counted, left_at, kept, unpriced, stop_at, since, about_at, joined_at FROM room_members WHERE room = ?1 ORDER BY pos")?;
    for r in all.iter_mut() { r.members = st.query_map([&r.id], |m| Ok(Member { bot: m.get(0)?, chat: m.get(1)?, read: m.get(2)?, seen_seq: m.get::<_, i64>(3)? as u64, counted: m.get(4)?, unpriced: m.get(7)?, stop_at: m.get(8)?, left_at: m.get(5)?, kept: m.get::<_, Option<String>>(6)?.and_then(|k| serde_json::from_str(&k).ok()), since: m.get(9)?, about_at: m.get(10)?, joined_at: m.get(11)? }))?.collect::<rusqlite::Result<Vec<_>>>()?; }
    Ok(all)
}
pub fn room(c: &Connection, id: &str) -> Result<Option<Room>> { Ok(rooms(c, "id = ?1", &[&id])?.into_iter().next()) }
/// The lines `cond` picks, as the pages, the list and the bots see them: none of the hidden ones (`hid`: a quiet run folded into the one before).
pub fn lines(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Line>> { feed(c, &format!("hid = 0 AND {cond}"), p) }
/// Line `n`, a hidden one too.
pub fn line_at(c: &Connection, room: &str, n: i64) -> Result<Option<Line>> { Ok(feed(c, "room = ?1 AND n = ?2", &[&room, &n])?.pop()) }
fn feed(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Line>> {
    let mut st = c.prepare(&format!("SELECT n, kind, bot, request, rid, asked, text, data, at FROM room_feed WHERE {cond}"))?;
    let v = st.query_map(p, |r| Ok(Line { n: r.get(0)?, kind: r.get(1)?, bot: r.get(2)?, request: r.get(3)?, rid: r.get(4)?, asked: list(&r.get::<_, String>(5)?), text: r.get(6)?, data: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or(Value::Null), at: r.get(8)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
pub fn rows(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Row>> {
    let mut st = c.prepare(&format!("SELECT id, request, room, bot, caller, state, begun, everyone, closing, msgs, line, inbox, chat, read_was, upto, given_at, waits_since, waits_for, waits_until, stop, from_seq, to_seq, at, done_at, answers, pressed, moved_at, hush, owes FROM room_turns WHERE {cond}"))?;
    let v = st.query_map(p, |r| Ok(Row { id: r.get(0)?, request: r.get(1)?, room: r.get(2)?, bot: r.get(3)?, caller: r.get(4)?, is: is_of(&r.get::<_, String>(5)?), begun: r.get(6)?, everyone: r.get(7)?, closing: r.get(8)?, msgs: nums(&r.get::<_, String>(9)?), line: r.get(10)?, inbox: r.get(11)?, chat: r.get(12)?, read_was: r.get(13)?, upto: r.get(14)?, given_at: r.get(15)?,
        waits_since: r.get(16)?, waits_for: r.get(17)?, waits_until: r.get(18)?, stop: r.get(19)?, from_seq: r.get(20)?, to_seq: r.get(21)?, at: r.get(22)?, done_at: r.get(23)?, answers: serde_json::from_str(&r.get::<_, String>(24)?).unwrap_or(json!([])), pressed: r.get(25)?, moved_at: r.get(26)?, hush: r.get(27)?, owes: serde_json::from_str(&r.get::<_, String>(28)?).unwrap_or(json!({})) }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
/// The requests `cond` picks, each with its turns and with the asks its answers made: a late answer called nobody.
pub fn requests(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Req>> {
    let mut st = c.prepare(&format!("SELECT id, room, state, why, round, hands, most, own, closed, held, cost, unpriced, told, created_at, done_at, job FROM room_requests WHERE {cond}"))?;
    let mut all = st.query_map(p, |r| Ok(Req { id: r.get(0)?, room: r.get(1)?, q: Request { state: state_of(&r.get::<_, String>(2)?), why: why_of(&r.get::<_, String>(3)?), round: r.get(4)?, hands: r.get(5)?, most: r.get(6)?, own: list(&r.get::<_, String>(7)?), closed: list(&r.get::<_, String>(8)?), left: serde_json::from_str::<Vec<Left>>(&r.get::<_, String>(9)?).unwrap_or_default(), turns: vec![], asks: vec![] },
        cost: r.get(10)?, unpriced: r.get(11)?, told: r.get(12)?, created_at: r.get(13)?, done_at: r.get(14)?, job: r.get(15)?, was: vec![] }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for r in all.iter_mut() {
        r.q.turns = rows_of(c, r.id)?;
        r.was = r.q.turns.clone();
        for l in lines(c, "request = ?1 AND kind = 'answer' AND asked != '[]' AND json_extract(data, '$.late') IS NOT 1 ORDER BY n", &[&r.id])? {
            let whole = l.data.get("whole") == Some(&json!(true));
            for to in l.asked { r.q.asks.push(Ask { row: l.n, by: l.bot.clone(), to, whole }); }
        }
    }
    Ok(all)
}
fn rows_of(c: &Connection, request: i64) -> Result<Vec<Turn>> {
    Ok(c.prepare_cached("SELECT id, round, bot, caller, everyone, closing, msgs, state, begun, upto, line, pressed FROM room_turns WHERE request = ?1 ORDER BY id")?.query_map([request], |r| Ok(Turn { id: r.get(0)?, round: r.get(1)?, bot: r.get(2)?, by: r.get(3)?, everyone: r.get(4)?, closing: r.get(5)?, msgs: nums(&r.get::<_, String>(6)?), is: is_of(&r.get::<_, String>(7)?), begun: r.get(8)?, upto: r.get(9)?, row: r.get(10)?, pressed: r.get(11)? }))?.collect::<rusqlite::Result<Vec<_>>>()?)
}
/// The newest request of a room: only that one can go on.
pub fn newest(c: &Connection, room: &str) -> Result<Option<Req>> { Ok(requests(c, "room = ?1 ORDER BY id DESC LIMIT 1", &[&room])?.into_iter().next()) }

// ---- writing, within a change of the store ----

/// A new request of the room, open.
pub fn begin(c: &Connection, room: &str, now: i64) -> Result<Req> {
    c.execute("INSERT INTO room_requests (room, state, round, hands, most, own, closed, held, created_at) VALUES (?1, 'open', 1, 0, 0, '[]', '[]', '[]', ?2)", params![room, now])?;
    Ok(Req { id: c.last_insert_rowid(), room: room.into(), q: Request::default(), cost: 0.0, unpriced: false, told: 0, created_at: now, done_at: None, job: None, was: vec![] })
}
/// What the rules changed of `r`: its row, its new turns — each gets its number —, those that moved. The service's own columns of a turn stay as they are.
pub fn save(c: &Connection, r: &mut Req, now: i64) -> Result<()> {
    let done = (r.q.state != State::Open).then(|| r.done_at.unwrap_or(now));
    r.done_at = done;
    c.execute("UPDATE room_requests SET state = ?2, why = ?3, round = ?4, hands = ?5, most = ?6, own = ?7, closed = ?8, held = ?9, told = ?10, done_at = ?11, job = ?12 WHERE id = ?1", params![r.id, state_word(r.q.state), r.q.why, r.q.round, r.q.hands, r.q.most, text(&r.q.own), text(&r.q.closed), text(&r.q.left), r.told, done, r.job])?;
    for t in r.q.turns.iter_mut() {
        if t.id == 0 {
            c.execute("INSERT INTO room_turns (request, room, round, bot, caller, everyone, closing, msgs, state, begun, upto, line, at, done_at, pressed) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)", params![r.id, r.room, t.round, t.bot, t.by, t.everyone, t.closing, text(&t.msgs), is_word(t.is), t.begun, t.upto, t.row, now, (t.is == Is::Done).then_some(now), t.pressed])?;
            t.id = c.last_insert_rowid();
        } else if !r.was.contains(t) {
            c.execute("UPDATE room_turns SET caller = ?2, everyone = ?3, closing = ?4, msgs = ?5, state = ?6, begun = ?7, upto = ?8, line = ?9, done_at = CASE WHEN ?6 = 'done' THEN COALESCE(done_at, ?10) END WHERE id = ?1", params![t.id, t.by, t.everyone, t.closing, text(&t.msgs), is_word(t.is), t.begun, t.upto, t.row, now])?;
        }
    }
    r.was = r.q.turns.clone();
    Ok(())
}
/// When the newest word turn `t` answers was said (ms): the owner's message, his press, the ask that brought it.
pub fn word_at(c: &Connection, t: &Row) -> Result<i64> {
    let last = match t.msgs.last() { Some(m) => c.query_row("SELECT at FROM room_feed WHERE room = ?1 AND n = ?2", params![t.room, m], |r| r.get::<_, i64>(0)).optional()?, None => None };
    Ok(last.map_or(t.at, |l| if t.pressed { l.max(t.at) } else { l }))
}
/// The next line of the room's feed; its number.
pub fn add(c: &Connection, room: &str, l: &Line) -> Result<i64> {
    let n: i64 = c.query_row("UPDATE rooms SET n = n + 1, updated_at = ?2 WHERE id = ?1 RETURNING n", params![room, l.at], |r| r.get(0))?;
    c.execute("INSERT INTO room_feed (room, n, kind, bot, request, rid, asked, text, data, at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", params![room, n, l.kind, l.bot, l.request, l.rid, text(&l.asked), l.text, if l.data.is_object() { l.data.to_string() } else { "{}".into() }, l.at])?;
    Ok(n)
}
/// A note of the service: `code` and what goes with it; the page has the words.
pub fn note(c: &Connection, room: &str, request: i64, bot: &str, code: &str, mut data: Value, now: i64) -> Result<i64> {
    if !data.is_object() { data = json!({}); }
    data["code"] = json!(code);
    add(c, room, &Line { kind: "note".into(), bot: bot.into(), request, data, at: now, ..Default::default() })
}
/// The chats of workspace `ws` that are to be deleted: nobody's, whatever a bot's record or their title says.
pub fn going(c: &Connection, ws: &str) -> Result<std::collections::HashSet<String>> { Ok(c.prepare_cached("SELECT chat FROM room_gone WHERE workspace = ?1")?.query_map([ws], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?) }
/// The room made by request `rid`.
pub fn by_rid(c: &Connection, rid: &str) -> Result<Option<String>> { Ok(c.query_row("SELECT id FROM rooms WHERE rid = ?1", [rid], |r| r.get(0)).optional()?) }
pub fn insert(c: &Connection, r: &Room, rid: &str) -> Result<()> {
    c.execute("INSERT INTO rooms (id, rid, workspace, name, lead, everyone, day_usd, created_at, updated_at) VALUES (?1,?8,?2,?3,?4,?5,?6,?7,?7)", params![r.id, r.workspace, r.name, r.lead, r.everyone, r.day_usd, r.created_at, rid])?;
    for (i, m) in r.members.iter().enumerate() { c.execute("INSERT INTO room_members (room, bot, pos, joined_at) VALUES (?1,?2,?3,?4)", params![r.id, m.bot, i as i64, r.created_at])?; }
    Ok(())
}
/// Bot `bot` comes into room `r`, at the end of its order; `since` — the line that says so. One who was here before has his place again with all he had — his chat, what he has read, what was counted —, and a ■ of this very moment with it: his chat may be at
/// work, woken by a command he had left running, and what it has said meanwhile is read past before he is given anything (`Member::unheard`).
pub fn joins(c: &Connection, r: &Room, bot: &str, since: i64, now: i64) -> Result<()> {
    c.execute("INSERT INTO room_members (room, bot, pos, joined_at, since) SELECT ?1, ?2, COALESCE(MAX(pos), -1) + 1, ?4, ?3 FROM room_members WHERE room = ?1
        ON CONFLICT (room, bot) DO UPDATE SET left_at = NULL, kept = NULL, joined_at = excluded.joined_at, since = excluded.since, stop_at = CASE WHEN chat IS NOT NULL THEN excluded.joined_at END", params![r.id, bot, since, now])?;
    Ok(())
}
/// The turns of `bot` in the room — of everybody, with None — are over as they are, and nobody asks how they ended: their records of the inbox go. (Their chats go too: nothing of them is told.)
pub fn no_turns(c: &Connection, room: &str, bot: Option<&str>, now: i64) -> Result<()> {
    c.execute("UPDATE bot_inbox SET state = 'removed', why = 'removed', body = 'null', ends = 0, done_at = ?3, updated_at = ?3 WHERE kind = 'room' AND (ends = 1 OR state IN ('waiting', 'delivering', 'queued')) AND n IN (SELECT inbox FROM room_turns WHERE room = ?1 AND (?2 IS NULL OR bot = ?2))", params![room, bot, now])?;
    c.execute("UPDATE room_turns SET state = 'done', done_at = COALESCE(done_at, ?3) WHERE room = ?1 AND (?2 IS NULL OR bot = ?2) AND state != 'done'", params![room, bot, now])?;
    Ok(())
}
/// The chat member `m` has in room `r` is his no more, and is to be deleted: what it costs till then is the room's still, behind what is counted (roomrun.rs `count`). He begins anew, whatever he had read.
pub fn lets_go(c: &Connection, r: &Room, m: &Member, now: i64) -> Result<()> {
    if let Some(chat) = &m.chat { c.execute("INSERT INTO room_gone (workspace, chat, at, room, counted, unpriced) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING", params![r.workspace, chat, now, r.id, m.counted, m.unpriced])?; }
    c.execute("UPDATE room_members SET chat = NULL, read = 0, seen_seq = 0, counted = 0, unpriced = 0, stop_at = NULL, about_at = 0 WHERE room = ?1 AND bot = ?2", params![r.id, m.bot])?;
    Ok(())
}
/// The room and everything of it goes; the chats of its bots are left to `room_gone`, those it had let go before too: nobody counts what they cost. The files whose bytes are to be erased once this is written.
pub fn remove(c: &Connection, r: &Room, now: i64) -> Result<Vec<String>> {
    crate::roomjobs::forget_room(c, &r.id)?;
    let files = crate::roomfiles::forget_room(c, r)?;
    for m in &r.members { if let Some(chat) = &m.chat { gone(c, &r.workspace, chat, now)?; } }
    c.execute("UPDATE room_gone SET room = '' WHERE room = ?1", [&r.id])?;
    for t in ["room_members", "room_feed", "room_requests", "room_turns", "read_rooms"] { c.execute(&format!("DELETE FROM {t} WHERE room = ?1"), [&r.id])?; }
    c.execute("DELETE FROM rooms WHERE id = ?1", [&r.id])?;
    Ok(files)
}
/// A chat of a room that is no more: to be deleted in its workspace when it runs. (One of a room that goes on: `lets_go`.)
pub fn gone(c: &Connection, ws: &str, chat: &str, now: i64) -> Result<()> { c.execute("INSERT INTO room_gone (workspace, chat, at) VALUES (?1,?2,?3) ON CONFLICT DO NOTHING", params![ws, chat, now])?; Ok(()) }
