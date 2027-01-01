//! What the owner has read, on all his devices alike: the marks have one place, the store of this service. Three kinds of things are read — a chat of a workspace
//! (`c:<workspace>/<chat>`, those of the bots among them), a simple chat of the section "Chat" (`s:<chat>`), a room of the bots (`r:<room>`) — and of each the
//! pages are told one thing: how many answers in it he has not seen, and behind which line of the feed they stand. A page counts nothing itself, so the number is
//! the same everywhere.
//!
//! **A chat** is counted in answers: turns that ended with words for him, or with an error. How many it has had its adapter says (`answers {n, seq, at}` of the record): that count
//! outlives the adapter and this service, so what was said while the service was down is counted too. The ends of an adapter of before are counted as they are seen here, by the rules of
//! the push (push.rs `on_snapshot`). A step of a workflow, a worker of a bot and a bot's place in a room have no number of their own.
//! **A simple chat** is read to a message and **a room** to a line: what stands behind is counted in their tables.
//!
//! What is met for the first time — on the day of the update, a chat made in another place, one of a restored copy — is read. A mark only goes forward, whichever
//! device brings it and however late, but for "Mark as unread": that has a number (`hand`), and a mark made before it, on a device that was away, does not take it
//! off. What is deleted takes its mark along.
//!
//! The pages: the hub greets each with everything that has something new (`greeting`), then says what changed (`{kind: "read", marks: {<key>: {new, of, from, end?, hand?} | null}}`; null — nothing
//! new). Both are made under one lock, in the order of the changes: the last word a page hears of a key is the last there is.
use crate::App;
use anyhow::Result;
use axum::extract::State;
use axum::Json;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// store.rs `open` runs it.
pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS read_chats (workspace TEXT NOT NULL, chat TEXT NOT NULL, total INTEGER NOT NULL, read INTEGER NOT NULL, hand INTEGER NOT NULL DEFAULT 0, place INTEGER NOT NULL DEFAULT 0, seq INTEGER NOT NULL DEFAULT 0, at INTEGER NOT NULL DEFAULT 0,
  count INTEGER, loud INTEGER, work INTEGER NOT NULL DEFAULT 0, gone_at INTEGER, PRIMARY KEY (workspace, chat));
CREATE TABLE IF NOT EXISTS read_rooms (room TEXT PRIMARY KEY, read INTEGER NOT NULL, hand INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS read_simple (chat TEXT PRIMARY KEY, read INTEGER NOT NULL, hand INTEGER NOT NULL DEFAULT 0);";
/// … and what a table of before has not.
pub const COLUMNS: [&str; 1] = ["ALTER TABLE read_chats ADD COLUMN orphan INTEGER NOT NULL DEFAULT 0"];

/// The header of a message into a chat that could not go when it was written — there was no network, its files were on their way —: how long it has waited (ms, by the clock of the device alone: the
/// two clocks may differ). What was said in the chat meanwhile he has not seen. Without it, all there is counts as read (`passed`).
pub const WAITED: &str = "x-agents-waited";
/// Marks of one request, at most.
const MARKS_MAX: usize = 2000;
/// A chat its workspace names no more keeps its row so long (ms), and says nothing: a list may come without it once, a deleted chat does not come back.
const GONE_MS: i64 = 86_400_000;
/// A count smaller than the one before is taken for true after so long: a look may be older than the one before it, a workspace put back from a copy stays so.
const LOW: Duration = Duration::from_secs(20);
const SAFE_MAX: i64 = 9_007_199_254_740_991;

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// One chat of a workspace.
#[derive(Clone, Debug, Default)]
struct Row {
    /// how many answers there were, as far as this service knows, and how many of them he has read
    total: i64, read: i64,
    /// "Mark as unread", by its number: above zero — it holds; below — that was the last one, and it holds no more
    hand: i64,
    /// how far he has seen the feed: the number of a line of the journal
    place: i64,
    /// the line of the last answer, and when it came (ms)
    seq: i64, at: i64,
    /// the adapter's own count as it was seen last; none — it has never said one, and the ends are counted here (`ended`): the adapter is one of before
    count: Option<i64>,
    /// what such a look compares with: the count of its ends in this life of the adapter's (`loud_ends`), what the chat was doing, and whether a turn was under way
    loud: Option<i64>, status: String, work: bool,
    /// how many answers there were when it began the work it is at, or was at last
    begun: i64,
    /// a count smaller than `count`, and since when
    low: Option<(i64, Instant)>,
    gone_at: Option<i64>,
    /// a chat of a bot who is no more: 1 — it is nobody's, and whatever it says is read; 2 — the owner has written there since, or put it aside: it is as any chat. Whether that was looked at: once in a life of the service, and when a
    /// bot is deleted
    orphan: i64, looked_at: bool,
}
/// What of a row is written down: the rest is of this life of the service, and a chat of a present adapter is not written at every step of its turn.
fn kept(r: &Row) -> impl PartialEq { (r.total, r.read, r.hand, r.place, r.seq, r.at, r.count, r.count.is_none().then_some((r.loud, r.work)), r.gone_at, r.orphan) }

fn num(v: &Value, k: &str) -> i64 { v.get(k).and_then(|n| n.as_i64()).filter(|n| (0..=SAFE_MAX).contains(n)).unwrap_or(0) }
fn text<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(|x| x.as_str()).unwrap_or("") }
/// Whose number it is not: a step of a workflow, a bot's place in a room, a worker of a bot.
fn nobodys(s: &Value) -> bool { s.get("flow").is_some() || s.get("room").is_some() || s.get("origin").and_then(|o| o.as_str()) == Some("room") || s.pointer("/bot/kind").and_then(|k| k.as_str()) == Some("worker") }

impl Row {
    fn unread(&self) -> i64 { (self.total - self.read).max(i64::from(self.hand > 0)) }
    /// … as the pages have it; null — nothing new. (A place at the end of the last answer or behind it says nothing of where the news begins: he put the chat aside himself, went with its last word on the
    /// screen, or its lines are numbered anew since an edit. Then it is 0, and the page counts the answers back from the last.)
    /// `end` — the line of the last answer: a feed that does not have it yet has not shown him all.
    fn view(&self) -> Value {
        if self.gone_at.is_some() { return Value::Null }
        let mut v = view(self.unread(), self.total, if self.place >= self.seq { 0 } else { self.place }, self.hand);
        if v.is_object() { v["end"] = json!(self.seq); }
        v
    }
    /// The first look at a chat: everything in it is read — unless it was made while this service runs (`born` — since when, ms) and has answered before it was looked at: a schedule may
    /// begin one while its workspace is not listened to.
    /// (A chat that was in another workspace before is no such one: `moved`.)
    fn met(s: &Value, born: i64) -> Self {
        let mut r = Row { place: num(s, "last_seq"), ..Default::default() };
        if let Some(a) = s.get("answers") {
            let n = num(a, "n");
            (r.total, r.read, r.count, r.seq, r.at) = (n, n, Some(n), num(a, "seq"), num(a, "at"));
            // (a fork has the answers of the chat it was made of: they came before it was there. When it was made is said in seconds: of one of the second the service began in the answer tells)
            let made = num(s, "created_at") * 1000;
            if n > 0 && made.saturating_add(999) >= born && r.at >= made.max(born) { (r.read, r.place) = (n - 1, 0); }
        }
        r.looked(s)
    }
    /// The first look at a chat in the workspace it has been taken to (chat.rs `move_chat`): it came with its journal, so it is as read there as it was where it stood. (Its new adapter counts the ends of its own life anew.)
    fn moved(&self, s: &Value) -> Self { Row { loud: None, status: String::new(), work: false, low: None, ..self.clone() }.next(s) }
    /// What the next look compares with.
    fn looked(mut self, s: &Value) -> Self {
        self.loud = s.get("loud_ends").and_then(|n| n.as_i64());
        let st = text(s, "status");
        // (as the push has it: one being brought back was at work when it was seen last)
        self.work = match st { "working" | "waiting" => true, "idle" => num(s, "background") > 0, "exited" | "starting" => self.work, _ => false };
        let busy = |st: &str| matches!(st, "working" | "waiting" | "starting");
        if busy(st) && !busy(&self.status) { self.begun = self.total; }
        self.status = st.into();
        self
    }
    /// How many answers an adapter of before has brought since the last look (push.rs `on_snapshot`): by its count of the ends that were not quiet, which begins anew with it — without one by the
    /// status. And a turn its restart has cut, once.
    fn ended(&self, s: &Value) -> i64 {
        let st = text(s, "status");
        let ends = match (s.get("loud_ends").and_then(|n| n.as_i64()), self.loud) {
            (Some(n), Some(was)) => if n >= was { n - was } else { n },
            _ => i64::from(st == "idle" && self.status == "working" && s.get("quiet") != Some(&json!(true))),
        };
        ends.max(i64::from(st == "error" && !self.status.is_empty() && self.status != "error")) + i64::from(self.work && crate::hub::cut(s))
    }
    /// The chat as it is now.
    fn next(&self, s: &Value) -> Self {
        let mut r = self.clone();
        r.gone_at = None;
        let (more, seq, at) = match s.get("answers") {
            Some(a) => {
                let n = num(a, "n");
                let more = match r.count {
                    // an adapter that counts for the first time begins at nothing, and all it has is news
                    None => if num(a, "seq") > r.seq { n } else { 0 },
                    Some(c) if n < c => {
                        // (what was there at the first of such looks has been here before, what has come since is news)
                        let (low, since) = *r.low.get_or_insert((n, Instant::now()));
                        if since.elapsed() < LOW { return r.looked(s) }
                        r.total -= c - low;
                        // (its lines are numbered anew: the place he had is none)
                        (r.read, r.place, r.seq) = (r.total, 0, num(a, "seq"));
                        n - low
                    }
                    Some(c) => n - c,
                };
                (r.count, r.low) = (Some(n), None);
                (more, num(a, "seq"), num(a, "at"))
            }
            // (a look that is older than the one before it — the core's list was read a moment before the workspace spoke —: its counts are smaller, and that is no new life of the adapter)
            None if num(s, "last_seq") < r.seq => return r,
            // (one put back to an adapter of before keeps the count it had: that adapter says nothing of it, the next one goes on from there)
            None => (r.ended(s), num(s, "last_seq"), num(s, "updated_at") * 1000),
        };
        if more > 0 { (r.total, r.seq, r.at) = (r.total + more, seq, at); }
        r.looked(s)
    }
    /// Its bot is `there`, or is no more. Whether something is read by that.
    fn of_a_bot(&mut self, there: bool) { self.looked_at = true; self.orphan = if there { 0 } else { self.orphan.max(1) }; }
    fn is_nobodys(&mut self) -> bool {
        if self.orphan != 1 || self.unread() == 0 { return false }
        self.read_to(self.total, 0, self.hand);
        true
    }
    /// He has read `n` answers of it — all he was shown —, and has seen its feed to line `seq`: a page that he leaves in the middle of a turn says that alone. `hand` — the mark by hand that stood
    /// when he did.
    fn read_to(&mut self, n: i64, seq: i64, hand: i64) {
        self.place = self.place.max(seq);
        self.read = self.read.max(n.min(self.total));
        if self.hand > 0 && hand == self.hand { self.hand = -self.hand; }
        if self.read >= self.total { self.place = self.place.max(self.seq); }
    }
    /// He has heard answers said aloud in a conversation by voice (`heard` of a record, agentd voicecall/heard.rs): they are read, as if he had written behind the last of them — no further, and not when one before the first of
    /// them is not read: that one was not said to him, and would go with them. Whether that is news.
    fn hears(&mut self, s: &Value) -> bool {
        let (Some(h), Some(count), None) = (s.get("heard"), self.count, self.low) else { return false };
        // (by its count; ours has what an adapter of before has brought besides)
        let [first, n] = ["first", "n"].map(|k| self.total - count + num(h, k));
        if n <= self.read || n > self.total || first > self.read + 1 { return false }
        self.read_to(n, num(h, "seq"), self.hand);
        true
    }
}
/// `new` — how many answers he has not seen; `of` — what a page says he has read when he has seen them all; `from` — the line of the feed behind which he has seen nothing (of a chat 0 — not known);
/// `hand` — he has put it aside himself.
fn view(new: i64, of: i64, from: i64, hand: i64) -> Value {
    if new <= 0 { return Value::Null }
    let mut v = json!({ "new": new, "of": of, "from": from });
    if hand > 0 { v["hand"] = json!(hand); }
    v
}

/// The marks in the memory of the service, under one lock: the rows of the chats (read from the store once), the marks of the chats nothing is written down of, and what the pages know.
#[derive(Default)]
pub struct Marks { held: Mutex<Held>, /// when this service began to look (ms)
    born: OnceLock<i64> }
#[derive(Default)]
struct Held { chats: Option<HashMap<(String, String), Row>>, /// incognito chats: read to, by hand
    incog: HashMap<String, (i64, i64)>, told: HashMap<String, Value> }

fn load(c: &Connection) -> Result<HashMap<(String, String), Row>> {
    let mut st = c.prepare("SELECT workspace, chat, total, read, hand, place, seq, at, count, loud, work, gone_at, orphan FROM read_chats")?;
    let v = st.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), Row { total: r.get(2)?, read: r.get(3)?, hand: r.get(4)?, place: r.get(5)?, seq: r.get(6)?, at: r.get(7)?, count: r.get(8)?, loud: r.get(9)?, work: r.get(10)?, status: String::new(), begun: r.get(2)?, low: None, gone_at: r.get(11)?, orphan: r.get(12)?, looked_at: false })))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
/// (a row that could not be written is counted from what the store has after the next start: said in the log, and the pages are told all the same)
fn save(app: &App, rows: &[((String, String), Option<Row>)]) {
    if rows.is_empty() { return }
    let done = app.store.tx(|c| {
        for ((ws, chat), r) in rows {
            match r {
                Some(r) => c.prepare_cached("INSERT OR REPLACE INTO read_chats (workspace, chat, total, read, hand, place, seq, at, count, loud, work, gone_at, orphan) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)")?
                    .execute(params![ws, chat, r.total, r.read, r.hand, r.place, r.seq, r.at, r.count, r.loud, r.work, r.gone_at, r.orphan])?,
                None => c.execute("DELETE FROM read_chats WHERE workspace = ?1 AND chat = ?2", params![ws, chat])?,
            };
        }
        Ok(())
    });
    if let Err(e) = done { tracing::warn!("the “read” marks were not written: {e:#}"); }
}

impl Held {
    fn rows(&mut self, app: &App) -> &mut HashMap<(String, String), Row> { self.chats.get_or_insert_with(|| app.store.read(load).unwrap_or_else(|e| { tracing::warn!("the “read” marks cannot be read: {e:#}"); Default::default() })) }
    /// What the pages know of `key` is this now; news for them goes into `out`.
    fn say(&mut self, key: String, v: Value, out: &mut Map<String, Value>) {
        if self.told.get(&key).unwrap_or(&Value::Null) == &v { return }
        if v.is_null() { self.told.remove(&key); } else { self.told.insert(key.clone(), v.clone()); }
        out.insert(key, v);
    }
}
fn hold(app: &App) -> MutexGuard<'_, Held> { app.read.held.lock().unwrap_or_else(|p| p.into_inner()) }
/// (the lock is held: the frames go in the order of the changes)
fn tell(app: &App, _held: &MutexGuard<'_, Held>, out: Map<String, Value>) { if !out.is_empty() { app.hub.read_changed(Value::Object(out)); } }
fn key_of(ws: &str, chat: &str) -> String { format!("c:{ws}/{chat}") }

/// The chats of workspace `ws` as its adapter has just said them (hub.rs `take_in`), or as the core has read them (`start`): one that is there for the first time is read, one whose count has
/// moved has something new — unless he has heard it, or it is a chat of a bot who is no more —, one that is gone takes its mark along.
pub(crate) fn frame(app: &App, ws: &str, list: &[Value]) {
    let (mut out, mut wrote, mut read, now) = (Map::new(), vec![], false, now_ms());
    let born = app.read.born.get().copied().unwrap_or(i64::MAX);
    let mut g = hold(app);
    let mut there: HashSet<&str> = HashSet::new();
    // (none — the list of the bots does not read now: that says nothing of any)
    let mut bots: Option<Option<HashSet<String>>> = None;
    for s in list {
        let id = text(s, "id");
        if id.is_empty() || nobodys(s) { continue }
        there.insert(id);
        let key = (ws.to_string(), id.to_string());
        let was = g.rows(app).get(&key);
        let mut r = match was { Some(r) => r.next(s), None => match g.rows(app).iter().find(|((_, c), _)| c == id) { Some((_, r)) => r.moved(s), None => Row::met(s, born) } };
        if !r.looked_at {
            let bot = s.pointer("/bot/id").and_then(|b| b.as_str());
            if let Some(all) = bot.map_or(Some(true), |b| bots.get_or_insert_with(|| crate::bots::listed(app).ok().map(|l| l.into_iter().map(|b| b.id).collect())).as_ref().map(|l| l.contains(b))) { r.of_a_bot(all); }
        }
        read |= r.hears(s) | r.is_nobodys();
        let was = g.rows(app).get(&key);
        if was.is_none_or(|w| kept(w) != kept(&r)) { wrote.push((key.clone(), Some(r.clone()))); }
        let v = r.view();
        g.rows(app).insert(key, r);
        g.say(key_of(ws, id), v, &mut out);
    }
    let away: Vec<(String, String)> = g.rows(app).keys().filter(|(w, c)| w == ws && !there.contains(c.as_str())).cloned().collect();
    leave(app, &mut g, away, now, &mut wrote, &mut out);
    save(app, &wrote);
    tell(app, &g, out);
    drop(g);
    // (… and the notifications that told of it go, as in `mark`)
    if read { crate::notesover::look(app); }
}
/// Bot `b` is deleted, and the list of the bots says so: his chats stay in the workspace, and are nobody's now (`Row::orphan`). Those his record names are read at once; the others — an older one, one he has closed — are known by what their
/// workspace says of them, and one that is stopped says it when it runs again.
pub(crate) fn bot_gone(app: &App, b: &crate::bots::Bot) {
    mark(app, &b.chat_session.iter().chain(b.threads.iter().map(|t| &t.session)).map(|c| (key_of(&b.workspace, c), Did::Wrote { at: None, seq: 0 })).collect::<Vec<_>>());
    for ((ws, _), r) in hold(app).rows(app).iter_mut() { if *ws == b.workspace { r.looked_at = false; } }
    let list = app.hub.chats_of(&b.workspace);
    if !list.is_empty() { frame(app, &b.workspace, &list); }
}
/// These rows are of chats nobody names any more: they say nothing, and go once they have been away for `GONE_MS`.
fn leave(app: &App, g: &mut Held, away: Vec<(String, String)>, now: i64, wrote: &mut Vec<((String, String), Option<Row>)>, out: &mut Map<String, Value>) {
    for key in away {
        let Some(r) = g.rows(app).get_mut(&key) else { continue };
        // (a clock set back is no reason to keep one for years)
        let over = match r.gone_at { Some(t) => (now - t).abs() >= GONE_MS, None => { r.gone_at = Some(now); wrote.push((key.clone(), Some(r.clone()))); false } };
        if over { g.rows(app).remove(&key); wrote.push((key.clone(), None)); }
        g.say(key_of(&key.0, &key.1), Value::Null, out);
    }
}
/// The workspaces the core has, by a list it gave (hub.rs `start`): the chats of any other are gone with it.
pub(crate) fn only(app: &App, names: &HashSet<&str>) {
    let (mut out, mut wrote, now) = (Map::new(), vec![], now_ms());
    let mut g = hold(app);
    let away: Vec<(String, String)> = g.rows(app).keys().filter(|(w, _)| !names.contains(w.as_str())).cloned().collect();
    leave(app, &mut g, away, now, &mut wrote, &mut out);
    save(app, &wrote);
    tell(app, &g, out);
}

// ---- the rooms and the simple chats: what stands behind the mark is in their own tables ----

/// The lines of a room that are answers to the owner: what a bot has said, and why one has not — not what was said in a run whose end is told to nobody (roomjobs.rs `for_nobody`).
const ROOM_NEWS: &str = "room = ?1 AND hid = 0 AND (kind = 'answer' OR kind = 'note' AND json_extract(data, '$.code') = 'no_answer') AND NOT EXISTS (SELECT 1 FROM room_requests q JOIN bot_jobs j ON j.id = q.job WHERE q.id = room_feed.request AND j.result_to = 'none')";
/// … and of a simple chat: not the one being written (`?2`), nor one the owner has stopped himself.
const SIMPLE_NEWS: &str = "chat = ?1 AND role = 'assistant' AND id != ?2 AND COALESCE(error, '') != 'stopped'";

/// What is new in room `room`; one that is met for the first time is read to its end. None — there is no such room.
fn room_view(c: &Connection, room: &str) -> Result<Option<Value>> {
    let Some(last) = c.query_row("SELECT n FROM rooms WHERE id = ?1", [room], |r| r.get::<_, i64>(0)).optional()? else { return Ok(None) };
    c.execute("INSERT OR IGNORE INTO read_rooms (room, read) VALUES (?1, ?2)", params![room, last])?;
    let (read, hand): (i64, i64) = c.query_row("SELECT read, hand FROM read_rooms WHERE room = ?1", [room], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let new: i64 = c.query_row(&format!("SELECT COUNT(*) FROM room_feed WHERE {ROOM_NEWS} AND n > ?2"), params![room, read], |r| r.get(0))?;
    Ok(Some(view(new.max(i64::from(hand > 0)), last, read, hand)))
}
fn simple_view(c: &Connection, chat: &str, writing: &str) -> Result<Option<Value>> {
    if !c.query_row("SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1)", [chat], |r| r.get::<_, bool>(0))? { return Ok(None) }
    let last: i64 = c.query_row("SELECT COALESCE(MAX(seq), 0) FROM chat_messages WHERE chat = ?1 AND id != ?2", params![chat, writing], |r| r.get(0))?;
    c.execute("INSERT OR IGNORE INTO read_simple (chat, read) VALUES (?1, ?2)", params![chat, last])?;
    let (read, hand): (i64, i64) = c.query_row("SELECT read, hand FROM read_simple WHERE chat = ?1", [chat], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let new: i64 = c.query_row(&format!("SELECT COUNT(*) FROM chat_messages WHERE {SIMPLE_NEWS} AND seq > ?3"), params![chat, writing, read], |r| r.get(0))?;
    Ok(Some(view(new.max(i64::from(hand > 0)), last, read, hand)))
}
/// The answer that is being written in simple chat `chat`: its draft on the disk is none yet.
fn writing(app: &App, chat: &str) -> String { app.chat.busy.lock().unwrap_or_else(|e| e.into_inner()).get(chat).map(|l| l.msg.clone()).unwrap_or_default() }
/// The messages of incognito chat `chat`: (number, an answer of the model). Nothing of such a chat is written down (simplechat.rs), nor how far it is read.
fn incognito(app: &App, chat: &str) -> Option<Vec<(i64, bool)>> {
    let w = writing(app, chat);
    app.chat.incog.lock().unwrap_or_else(|e| e.into_inner()).get(chat).map(|e| e.msgs.iter().map(|m| (m.seq as i64, m.role == "assistant" && m.id != w && m.error.as_deref() != Some("stopped"))).collect())
}
fn said(what: &str, r: Result<Option<Value>>) -> Option<Value> { r.map_err(|e| tracing::warn!("the “read” marks: {what}: {e:#}")).ok().map(|v| v.unwrap_or(Value::Null)) }
/// Something has moved in room `id` (roomrun.rs `changed`) — it is gone, maybe —: whether it has something new is looked at anew.
pub(crate) fn room(app: &App, id: &str) { room_in(app, &mut hold(app), id); }
fn room_in(app: &App, g: &mut MutexGuard<'_, Held>, id: &str) {
    let Some(v) = said(id, app.store.read(|c| room_view(c, id))) else { return };
    let mut out = Map::new();
    g.say(format!("r:{id}"), v, &mut out);
    tell(app, g, out);
}
/// … in simple chat `id` (simplechat.rs).
pub(crate) fn simple(app: &App, id: &str) { simple_in(app, &mut hold(app), id); }
fn simple_in(app: &App, g: &mut MutexGuard<'_, Held>, id: &str) {
    let v = if let Some(all) = incognito(app, id) {
        let last = all.last().map(|m| m.0).unwrap_or(0);
        let (read, hand) = *g.incog.entry(id.to_string()).or_insert((last, 0));
        view((all.iter().filter(|m| m.1 && m.0 > read).count() as i64).max(i64::from(hand > 0)), last, read, hand)
    } else {
        // (an incognito chat that is kept from now on takes its mark along)
        if let Some((read, hand)) = g.incog.remove(id) { let _ = app.store.tx(|c| Ok(c.execute("INSERT OR IGNORE INTO read_simple (chat, read, hand) SELECT id, ?2, ?3 FROM chats WHERE id = ?1", params![id, read, hand])?)); }
        let w = writing(app, id);
        let Some(v) = said(id, app.store.read(|c| simple_view(c, id, &w))) else { return };
        v
    };
    let mut out = Map::new();
    g.say(format!("s:{id}"), v, &mut out);
    tell(app, g, out);
}
/// The messages of simple chat `id` from number `from` on are gone, and what is said next has their numbers again: it is news.
pub(crate) fn cut(app: &App, id: &str, from: i64) {
    let mut g = hold(app);
    if let Some(r) = g.incog.get_mut(id) { r.0 = r.0.min(from - 1); }
    let _ = app.store.tx(|c| Ok(c.execute("UPDATE read_simple SET read = MIN(read, ?2) WHERE chat = ?1", params![id, from - 1])?));
    simple_in(app, &mut g, id);
}

// ---- the owner reads ----

/// A mark of the owner's.
#[derive(Clone, Debug, PartialEq)]
enum Did {
    /// he has seen `n` of it — answers of a chat, the number of the last line of a room, of the last message of a simple chat —; of a chat, the feed to line `seq`; `hand` — with the mark by hand that
    /// stood there
    Read { n: i64, seq: i64, hand: i64 },
    /// "Mark as unread"
    Unread,
    /// he has written into it: nothing before that is news. `at` — when he wrote it, for one that could not go at once (`WAITED`): what came after that he has not seen; `seq` — the line of a chat it is
    Wrote { at: Option<i64>, seq: i64 },
}

fn mark(app: &App, marks: &[(String, Did)]) {
    let (mut out, mut wrote) = (Map::new(), vec![]);
    let mut g = hold(app);
    for (key, did) in marks {
        match key.split_once(':') {
            Some(("c", at)) => {
                let Some((ws, chat)) = at.split_once('/') else { continue };
                let id = (ws.to_string(), chat.to_string());
                let Some(r) = g.rows(app).get_mut(&id) else { continue };
                let was = kept(r);
                if r.orphan == 1 && !matches!(did, Did::Read { .. }) { r.orphan = 2; }
                match did {
                    Did::Read { n, seq, hand } => r.read_to(*n, *seq, *hand),
                    Did::Unread => r.hand = r.hand.abs() + 1,
                    Did::Wrote { at: Some(t), .. } if r.at > *t => {}
                    Did::Wrote { at, seq } => {
                        let hand = r.hand;
                        r.read_to(r.total, 0, hand);
                        // (his message is the last line there is. The line of an edit nobody knows yet: the chat is started anew for it, and it waits in the queue until then — the page finds it, Chat.svelte `newsAt`)
                        if at.is_none() && *seq > 0 { (r.place, r.seq) = (*seq, r.seq.min(*seq)); }
                    }
                }
                let changed = (was != kept(r)).then(|| r.clone());
                let v = r.view();
                if let Some(r) = changed { wrote.push((id, Some(r))); }
                g.say(key.clone(), v, &mut out);
            }
            Some(("r", id)) => { let _ = app.store.tx(|c| placed(c, "read_rooms", "room", id, did, |c, t| Ok(c.query_row(&format!("SELECT COALESCE(MAX(n), 0) FROM room_feed WHERE {ROOM_NEWS} AND at <= ?2"), params![id, t], |r| r.get(0))?))); room_in(app, &mut g, id); }
            Some(("s", id)) => {
                if let Some(all) = incognito(app, id) { let last = all.iter().rfind(|m| m.1).map(|m| m.0).unwrap_or(0); if let Some(r) = g.incog.get_mut(id) { *r = moved(*r, did, last); } }
                else { let w = writing(app, id); let _ = app.store.tx(|c| placed(c, "read_simple", "chat", id, did, |c, _| Ok(c.query_row(&format!("SELECT COALESCE(MAX(seq), 0) FROM chat_messages WHERE {SIMPLE_NEWS}"), params![id, w], |r| r.get(0))?))); }
                simple_in(app, &mut g, id);
            }
            _ => {}
        }
    }
    save(app, &wrote);
    tell(app, &g, out);
    drop(g);
    // … and the notifications that told of it go from his devices
    crate::notesover::look(app);
}
/// (read to, by hand) of a room or a simple chat, moved by `did`; `last` — its last answer, as far as `did` knows of it. What is read there is a place of the feed: by hand he goes back before the
/// last answer of it.
fn moved((read, hand): (i64, i64), did: &Did, last: i64) -> (i64, i64) {
    match did {
        Did::Read { n, hand: seen, .. } => (read.max(*n), if hand > 0 && *seen == hand { -hand } else { hand }),
        Did::Wrote { .. } => (read.max(last), if last >= read { -hand.abs() } else { hand }),
        Did::Unread => (read.min((last - 1).max(0)), hand.abs() + 1),
    }
}
/// … in its table. `last` — its last answer that came no later than at a moment (ms).
fn placed(c: &Connection, table: &str, of: &str, id: &str, did: &Did, last: impl Fn(&Connection, i64) -> Result<i64>) -> Result<()> {
    let Some(was) = c.query_row(&format!("SELECT read, hand FROM {table} WHERE {of} = ?1"), [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()? else { return Ok(()) };
    let last = last(c, match did { Did::Wrote { at: Some(t), .. } => *t, _ => i64::MAX })?;
    let (read, hand) = moved(was, did, last);
    c.execute(&format!("UPDATE {table} SET read = ?2, hand = ?3 WHERE {of} = ?1"), params![id, read, hand])?;
    Ok(())
}

/// When a message was written that has waited so long (`WAITED`).
fn written(waited: Option<i64>) -> Option<i64> { waited.filter(|w| *w > 0).map(|w| now_ms() - w) }
/// The owner has written into chat `chat` of workspace `ws`, in the app or in a messenger (`Did::Wrote`).
pub(crate) fn wrote(app: &App, ws: &str, chat: &str, waited: Option<i64>) { mark(app, &[(key_of(ws, chat), Did::Wrote { at: written(waited), seq: 0 })]); }
/// … into a simple chat, into a room.
pub(crate) fn wrote_simple(app: &App, chat: &str) { mark(app, &[(format!("s:{chat}"), Did::Wrote { at: None, seq: 0 })]); }
pub(crate) fn wrote_room(app: &App, room: &str, waited: Option<i64>) { mark(app, &[(format!("r:{room}"), Did::Wrote { at: written(waited), seq: 0 })]); }
/// A message of a page that has gone to the core (proxy.rs), what the page said with it, and the core's answer: the line of the feed it is.
pub(crate) fn passed(app: &App, path: &str, headers: &axum::http::HeaderMap, answer: &[u8]) {
    let at: Vec<&str> = path.trim_matches('/').split('/').collect();
    let ["projects", ws, "sessions", chat, "prompt" | "edit" | "queue"] = at[..] else { return };
    let waited = headers.get(WAITED).and_then(|n| n.to_str().ok()?.trim().parse::<i64>().ok());
    let line = serde_json::from_slice::<Value>(answer).ok().filter(|v| text(v, "kind") == "user").map(|v| num(&v, "seq")).unwrap_or(0);
    mark(app, &[(key_of(ws, chat), Did::Wrote { at: written(waited), seq: line })]);
}
/// Whether the owner has read all there is of chat `chat`; none — it has no number.
pub(crate) fn all_read(app: &App, ws: &str, chat: &str) -> Option<bool> { hold(app).rows(app).get(&(ws.to_string(), chat.to_string())).map(|r| r.gone_at.is_some() || r.unread() <= 0) }
/// Whether chat `chat` has had no answer since it began its last work: the owner has stopped it himself, and what the push says of that has nothing behind it to read.
pub(crate) fn no_answer(app: &App, ws: &str, chat: &str) -> bool { hold(app).rows(app).get(&(ws.to_string(), chat.to_string())).is_some_and(|r| r.total == r.begun) }
/// … of room `room`.
pub(crate) fn room_read(app: &App, room: &str) -> bool { !hold(app).told.contains_key(&format!("r:{room}")) }
/// … of every chat of workspace `ws`.
pub(crate) fn workspace_read(app: &App, ws: &str) -> bool { !hold(app).rows(app).iter().any(|((w, _), r)| w == ws && r.gone_at.is_none() && r.unread() > 0) }

/// What the pages are told of `key` now.
pub(crate) fn told(app: &App, key: &str) -> Value { hold(app).told.get(key).cloned().unwrap_or(Value::Null) }
/// Everything that has something new: what a page is greeted with.
pub(crate) fn greeting(app: &App) -> Value { json!({ "kind": "read", "all": true, "marks": hold(app).told }) }

/// At the start of the service: what there is by now has its marks — met for the first time, it is read —, and what has something new is known before the first page asks.
pub fn serve(app: &App) {
    let _ = app.read.born.set(now_ms());
    let mut g = hold(app);
    for ((ws, chat), v) in g.rows(app).iter().map(|(k, r)| (k.clone(), r.view())).collect::<Vec<_>>() { g.say(key_of(&ws, &chat), v, &mut Map::new()); }
    let ids = |sql: &str| app.store.read(|c| Ok(c.prepare(sql)?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap_or_default();
    // (a mark of what is gone: a service of before has deleted the room, the chat)
    let _ = app.store.tx(|c| Ok(c.execute_batch("DELETE FROM read_rooms WHERE room NOT IN (SELECT id FROM rooms); DELETE FROM read_simple WHERE chat NOT IN (SELECT id FROM chats);")?));
    for id in ids("SELECT id FROM rooms") { room_in(app, &mut g, &id); }
    for id in ids("SELECT id FROM chats") { simple_in(app, &mut g, &id); }
}

/// `GET /agents/api/read`: the greeting, for a page without the hub.
pub async fn get(State(app): State<Arc<App>>) -> Json<Value> { Json(greeting(&app)) }
/// `POST /agents/api/read {marks: [{key, n, seq?, hand?} | {key, unread: true}]}`: what the owner has read on one device — now, or while it had no network. The answer — what is new of these by
/// now; the other pages hear it from the hub.
pub async fn post(State(app): State<Arc<App>>, Json(b): Json<Value>) -> Json<Value> {
    let marks: Vec<(String, Did)> = b.get("marks").and_then(|m| m.as_array()).into_iter().flatten().take(MARKS_MAX).filter_map(|m| {
        let key = m.get("key").and_then(|k| k.as_str()).filter(|k| k.len() <= 300)?.to_string();
        Some((key, if m.get("unread") == Some(&json!(true)) { Did::Unread } else { Did::Read { n: num(m, "n"), seq: num(m, "seq"), hand: num(m, "hand") } }))
    }).collect();
    mark(&app, &marks);
    let g = hold(&app);
    Json(json!({ "marks": marks.into_iter().map(|(k, _)| { let v = g.told.get(&k).cloned().unwrap_or(Value::Null); (k, v) }).collect::<Map<_, _>>() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::tests::{app_over, reopen};
    use axum::Json;

    /// A chat as an adapter of now says it: `n` answers, the last one on line `seq`; `more` — whatever else its record has.
    fn chat(id: &str, st: &str, n: i64, seq: i64, more: Value) -> Value {
        let mut s = json!({ "id": id, "title": id, "agent": "claude", "status": st, "alive": true, "pending": 0, "last_seq": seq + 1, "loud_ends": 0, "created_at": 1_790_000_000, "updated_at": 1_790_000_100, "answers": { "n": n, "seq": seq, "at": 1_790_000_100_000i64 } });
        for (k, v) in more.as_object().into_iter().flatten() { s[k] = v.clone(); }
        s
    }
    /// … as one of before does: the ends of this life of its own.
    fn before(id: &str, st: &str, loud: i64, seq: i64, more: Value) -> Value { let mut s = chat(id, st, 0, seq, json!({})); s.as_object_mut().unwrap().remove("answers"); s["loud_ends"] = json!(loud); for (k, v) in more.as_object().into_iter().flatten() { s[k] = v.clone(); } s }
    async fn world() -> (Arc<App>, std::path::PathBuf) { let (app, dir) = app_over(axum::Router::new()).await; ready(&app); (app, dir) }
    fn ready(app: &Arc<App>) {
        app.store.exec_for_test("PRAGMA synchronous = OFF").unwrap();
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
        app.hub.derive_by_hand();
        serve(app);
    }
    /// The workspace says its chats: the whole way of a frame of the hub.
    fn says(app: &Arc<App>, list: Vec<Value>) { crate::hub::take_in(app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None); }
    /// (`end`, the line of the last answer, is looked at by itself: `what_is_new_begins_where_he_stopped`)
    fn plain(mut v: Value) -> Value { for x in v.as_object_mut().into_iter().flat_map(|o| o.values_mut()) { if let Some(o) = x.as_object_mut() { o.remove("end"); } } v }
    fn marks(app: &App) -> Value { plain(greeting(app)["marks"].clone()) }
    fn new(app: &App, key: &str) -> i64 { marks(app)[key]["new"].as_i64().unwrap_or(0) }
    async fn did(app: &Arc<App>, m: Value) -> Value { plain(post(State(app.clone()), Json(json!({ "marks": [m] }))).await.0["marks"].clone()) }
    const C: &str = "c:ws/c1";

    /// What the owner has read is a number that only goes forward: met for the first time everything is read, each answer since is one that is not; a mark of any
    /// device takes them off, one that comes late takes nothing back, and one from before an answer leaves that answer new. "Mark as unread" holds until it is read
    /// with that mark in sight: a mark a device has kept from before it does not take it off. He writes — it is read. The chat is gone, and so is its mark.
    #[tokio::test]
    async fn a_mark_only_goes_forward_but_by_the_owners_hand() {
        let (app, dir) = world().await;
        says(&app, vec![chat("c1", "idle", 7, 40, json!({}))]);
        assert_eq!(marks(&app), json!({}), "the day of the update");
        says(&app, vec![chat("c1", "working", 7, 40, json!({}))]);
        says(&app, vec![chat("c1", "idle", 8, 52, json!({}))]);
        assert_eq!(marks(&app), json!({ C: { "new": 1, "of": 8, "from": 41 } }), "behind the line he had seen");
        says(&app, vec![chat("c1", "idle", 10, 71, json!({}))]);
        assert_eq!((new(&app, C), marks(&app)[C]["from"].clone()), (3, json!(41)), "two at once are two");
        // the phone has seen eight of them, the computer all; the phone's word comes last
        assert_eq!(did(&app, json!({ "key": C, "n": 8, "seq": 53 })).await[C], json!({ "new": 2, "of": 10, "from": 53 }));
        assert_eq!(did(&app, json!({ "key": C, "n": 10, "seq": 72 })).await, json!({ C: null }));
        did(&app, json!({ "key": C, "n": 8, "seq": 53 })).await;
        assert_eq!(marks(&app), json!({}));
        // an answer comes while a mark is under way: it is new
        says(&app, vec![chat("c1", "idle", 11, 80, json!({}))]);
        assert_eq!(did(&app, json!({ "key": C, "n": 10, "seq": 72 })).await[C], json!({ "new": 1, "of": 11, "from": 72 }));
        // … and one of a page that says it has seen more than there is counts for what there is
        did(&app, json!({ "key": C, "n": 99 })).await;
        says(&app, vec![chat("c1", "idle", 12, 90, json!({}))]);
        assert_eq!(new(&app, C), 1);
        did(&app, json!({ "key": C, "n": 12, "seq": 91 })).await;
        // by hand: one, whatever was read; a mark from before it leaves it, the one that saw it takes it off
        assert_eq!(did(&app, json!({ "key": C, "unread": true })).await[C], json!({ "new": 1, "of": 12, "from": 0, "hand": 1 }));
        did(&app, json!({ "key": C, "n": 12, "seq": 91 })).await;
        assert_eq!(new(&app, C), 1, "an old mark");
        did(&app, json!({ "key": C, "n": 12, "seq": 91, "hand": 1 })).await;
        assert_eq!(new(&app, C), 0);
        did(&app, json!({ "key": C, "unread": true })).await;
        did(&app, json!({ "key": C, "n": 12, "hand": 1 })).await;
        assert_eq!(marks(&app)[C]["hand"], 2, "the mark by hand of another time");
        // … and an answer that comes then is counted, not added to it
        says(&app, vec![chat("c1", "idle", 13, 99, json!({}))]);
        assert_eq!(new(&app, C), 1);
        // he writes: by hand or not, it is read
        wrote(&app, "ws", "c1", None);
        assert_eq!(marks(&app), json!({}));
        // the chat is deleted, and one of its number that comes back is met anew
        says(&app, vec![chat("c1", "idle", 14, 110, json!({}))]);
        says(&app, vec![]);
        assert_eq!(marks(&app), json!({}));
        app.store.tx(|c| Ok(c.execute("UPDATE read_chats SET gone_at = gone_at - ?1", [GONE_MS + 60_000])?)).unwrap();
        let app = reopen(&app); ready(&app);
        says(&app, vec![]);
        assert_eq!(app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM read_chats", [], |r| r.get::<_, i64>(0))?)).unwrap(), 0, "its row goes a day later");
        says(&app, vec![chat("c1", "idle", 14, 110, json!({}))]);
        assert_eq!(marks(&app), json!({}));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat whose bot is no more is nobody's, from the first look that finds it so: on the day of the update, for one deleted before it; after a start of the service; one that is met only then. It stays so over a start, until he
    /// writes there or puts it aside. A list of the bots that does not read says nothing of any.
    #[tokio::test]
    async fn a_chat_whose_bot_is_no_more_is_read() {
        let (app, dir) = world().await;
        let bots = |app: &App, l: Value| app.store.put_kv("bots", &l).unwrap();
        let his = |id: &str, n: i64| chat(id, "idle", n, n * 10, json!({ "bot": { "id": "a1b2c3d4e5f6", "kind": "chat" } }));
        bots(&app, json!([{ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "slug": "pilot", "avatar": "face:pilot:blue", "chat_session": "c1", "threads": [] }]));
        for n in [1, 3] { says(&app, vec![his("c1", n), his("c2", n), chat("own", "idle", n, n * 10, json!({}))]); }
        let all = |app: &App| marks(app).as_object().unwrap().iter().map(|(k, v)| format!("{k} {}", v["new"])).collect::<Vec<_>>();
        assert_eq!(all(&app), ["c:ws/c1 2", "c:ws/c2 2", "c:ws/own 2"]);
        // (the day of the update: the table is one of before)
        app.store.exec_for_test("ALTER TABLE read_chats DROP COLUMN orphan; UPDATE kv SET value = '{broken' WHERE key = 'bots'").unwrap();
        let app = reopen(&app); ready(&app);
        says(&app, vec![his("c1", 3), his("c2", 3), chat("own", "idle", 3, 30, json!({}))]);
        assert_eq!(all(&app), ["c:ws/c1 2", "c:ws/c2 2", "c:ws/own 2"], "nobody knows whether he is there");
        bots(&app, json!([]));
        // (c4 is of a step of a workflow that goes with him, and is met without its mark for the first time)
        let new = |id: &str| { let mut c = his(id, 1); c["created_at"] = json!(now_ms() / 1000 + 5); c["answers"]["at"] = json!(now_ms() + 9000); c };
        says(&app, vec![his("c1", 4), his("c2", 3), new("c4"), chat("own", "idle", 3, 30, json!({}))]);
        assert_eq!(all(&app), ["c:ws/own 2"]);
        did(&app, json!({ "key": "c:ws/c2", "unread": true })).await;
        wrote(&app, "ws", "c1", None);
        let app = reopen(&app); ready(&app);
        let look = |n: i64| { says(&app, vec![his("c1", 4 + n), his("c2", 3), his("c4", 1 + n), chat("own", "idle", 3, 30, json!({}))]); all(&app) };
        assert_eq!(look(0), ["c:ws/c2 1", "c:ws/own 2"], "he has put it aside himself");
        assert_eq!(look(1), ["c:ws/c1 1", "c:ws/c2 1", "c:ws/own 2"], "he has written in one, and in the other not");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An answer he has heard said aloud is read, as if he had written behind it: no further than that one, and not while one before it is not read — that one nobody has said to him. The adapter goes on saying so: what he puts aside since stays so.
    #[tokio::test]
    async fn what_he_has_heard_is_read() {
        let (app, dir) = world().await;
        let aloud = |n: i64, first: i64, to: i64| vec![chat("c1", "idle", n, n * 10, json!({ "heard": { "first": first, "n": to, "seq": to * 10 } }))];
        // (an adapter of before has brought two of the five there are: the count of the present one is another than ours)
        for (loud, n) in [(1, 20), (3, 21)] { let mut c = chat("c1", "idle", 0, n, json!({ "loud_ends": loud })); c.as_object_mut().unwrap().remove("answers"); says(&app, vec![c]); }
        says(&app, vec![chat("c1", "idle", 3, 30, json!({}))]);
        assert_eq!(marks(&app), json!({ C: { "new": 5, "of": 5, "from": 21 } }));
        did(&app, json!({ "key": C, "n": 5, "seq": 30 })).await;
        says(&app, vec![chat("c1", "idle", 4, 40, json!({}))]);
        assert_eq!(new(&app, C), 1, "it is said already, and heard a moment later");
        let mut frames = app.hub.frames();
        says(&app, aloud(4, 4, 4));
        assert_eq!(marks(&app), json!({}));
        let told: Vec<Value> = std::iter::from_fn(|| frames.try_recv().ok()).filter(|f| f["kind"] == "read").map(|f| f["marks"].clone()).collect();
        assert_eq!(told, [json!({ C: null })], "every device hears of it");
        says(&app, aloud(6, 4, 5));
        assert_eq!(marks(&app), json!({ C: { "new": 1, "of": 8, "from": 50 } }), "the sixth came when he had hung up");
        says(&app, aloud(7, 7, 7));
        assert_eq!(marks(&app), json!({ C: { "new": 2, "of": 9, "from": 50 } }), "the seventh he has heard, the sixth nobody has said to him");
        did(&app, json!({ "key": C, "n": 8, "seq": 60 })).await;
        says(&app, aloud(7, 7, 7));
        assert_eq!(marks(&app), json!({}));
        did(&app, json!({ "key": C, "unread": true })).await;
        says(&app, aloud(7, 7, 7));
        assert_eq!((new(&app, C), marks(&app)[C]["hand"].clone()), (1, json!(1)), "he has put it aside since");
        did(&app, json!({ "key": C, "n": 9, "seq": 70, "hand": 1 })).await;
        // (what is no such word is left out where it comes in; more than there is — a look that is older than its own word — is not heard yet)
        for bad in [json!({ "first": 8, "n": 8 }), json!({ "first": 8, "n": 8, "seq": -1 }), json!({ "first": 8, "n": 8, "seq": 80, "x": 1 }), json!([8, 8, 80]), json!(8), json!({ "first": 8, "n": 9, "seq": 90 })] {
            says(&app, vec![chat("c1", "idle", 8, 80, json!({ "heard": bad }))]);
            assert_eq!(new(&app, C), 1, "{bad}");
        }
        // … also when the service was away as he heard it
        let app = reopen(&app); ready(&app);
        says(&app, aloud(8, 7, 8));
        assert_eq!(marks(&app), json!({}));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The place in the feed: he looks at a chat at work and goes; the answer comes, and what is new begins where he stopped. Where he stopped says nothing of what he has read.
    #[tokio::test]
    async fn what_is_new_begins_where_he_stopped() {
        let (app, dir) = world().await;
        says(&app, vec![chat("c1", "idle", 3, 40, json!({}))]);
        says(&app, vec![chat("c1", "working", 3, 40, json!({ "last_seq": 47 }))]);
        did(&app, json!({ "key": C, "n": 0, "seq": 47 })).await;
        says(&app, vec![chat("c1", "idle", 4, 60, json!({}))]);
        assert_eq!(marks(&app)[C], json!({ "new": 1, "of": 4, "from": 47 }));
        assert_eq!(greeting(&app)["marks"][C]["end"], 60, "a feed that is shorter has not shown him all");
        did(&app, json!({ "key": C, "n": 4, "seq": 61 })).await;
        // the page is quicker than the hub: he goes with the last word of an answer on the screen, not having had it there for a second
        says(&app, vec![chat("c1", "working", 4, 60, json!({ "last_seq": 65 }))]);
        did(&app, json!({ "key": C, "n": 0, "seq": 70 })).await;
        assert_eq!(marks(&app), json!({}));
        says(&app, vec![chat("c1", "idle", 5, 69, json!({}))]);
        assert_eq!(marks(&app)[C], json!({ "new": 1, "of": 5, "from": 0 }), "the whole of it is new");
        did(&app, json!({ "key": C, "n": 0, "seq": 72 })).await;
        assert_eq!(marks(&app)[C], json!({ "new": 1, "of": 5, "from": 0 }));
        says(&app, vec![chat("c1", "idle", 6, 90, json!({}))]);
        assert_eq!(marks(&app)[C], json!({ "new": 2, "of": 6, "from": 72 }));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The count is the adapter's, so what is said while the service is down is counted; an adapter started anew goes on with its number. A look that is older than the one before it changes nothing, and a
    /// workspace put back from a copy — its count stays smaller — is read, with what comes there since then new.
    #[tokio::test]
    async fn the_count_outlives_the_service_and_the_adapter() {
        let (app, dir) = world().await;
        says(&app, vec![chat("c1", "idle", 7, 40, json!({})), chat("c2", "working", 2, 9, json!({}))]);
        let app = reopen(&app); ready(&app);
        assert_eq!(marks(&app), json!({}));
        says(&app, vec![chat("c1", "idle", 9, 77, json!({})), chat("c2", "idle", 3, 20, json!({})), chat("c3", "idle", 4, 8, json!({}))]);
        assert_eq!(marks(&app), json!({ C: { "new": 2, "of": 9, "from": 41 }, "c:ws/c2": { "new": 1, "of": 3, "from": 10 } }), "a chat nobody has seen before is read");
        // it is known before the first page asks, and before the workspace answers
        let app = reopen(&app); ready(&app);
        assert_eq!(new(&app, C), 2);
        // (the adapter is started anew: its other count begins anew too)
        says(&app, vec![chat("c1", "idle", 9, 77, json!({ "loud_ends": 0 })), chat("c2", "idle", 3, 20, json!({}))]);
        assert_eq!((new(&app, C), new(&app, "c:ws/c2")), (2, 1));
        did(&app, json!({ "key": C, "n": 9, "seq": 78 })).await;
        // an older look, and the next one
        says(&app, vec![chat("c1", "idle", 8, 60, json!({}))]);
        says(&app, vec![chat("c1", "idle", 9, 77, json!({}))]);
        assert_eq!(new(&app, C), 0, "nothing came");
        // a copy of last week
        let back = |app: &Arc<App>, n: i64, seq: i64| says(app, vec![chat("c1", "idle", n, seq, json!({}))]);
        back(&app, 5, 30); back(&app, 6, 36);
        assert_eq!(new(&app, C), 0);
        hold(&app).rows(&app).get_mut(&("ws".into(), "c1".into())).unwrap().low.as_mut().unwrap().1 -= LOW;
        back(&app, 6, 36);
        assert_eq!((marks(&app)[C]["new"].clone(), marks(&app)[C]["from"].clone()), (json!(1), json!(0)), "one came since");
        let of = marks(&app)[C]["of"].clone();
        did(&app, json!({ "key": C, "n": of, "seq": 37 })).await;
        back(&app, 7, 44);
        assert_eq!(new(&app, C), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An adapter of before does not count its answers for good: the ends are counted as the push hears them — by its count of those that were not quiet, by the status where it has none —, over a restart of
    /// the service too, and a turn its own restart has cut is one, once. It is updated: what was not read stays so, and its number goes on from there. (One put back to it, and updated again, brings nothing
    /// twice.)
    #[tokio::test]
    async fn an_adapter_of_before_is_counted_as_it_is_seen() {
        let (app, dir) = world().await;
        let cut = || json!({ "cut_by": "restart" });
        says(&app, vec![before("c1", "idle", 5, 40, json!({}))]);
        says(&app, vec![before("c1", "working", 5, 44, json!({}))]);
        assert_eq!(new(&app, C), 0);
        says(&app, vec![before("c1", "idle", 6, 50, json!({}))]);
        assert_eq!(marks(&app)[C], json!({ "new": 1, "of": 1, "from": 41 }));
        // an older look, and the next one
        for f in [before("c1", "working", 5, 44, json!({})), before("c1", "idle", 6, 50, json!({}))] { says(&app, vec![f]); }
        assert_eq!(new(&app, C), 1, "nothing came");
        // two ends between two looks; a quiet one; the service away
        says(&app, vec![before("c1", "working", 8, 60, json!({}))]);
        says(&app, vec![before("c1", "idle", 8, 62, json!({ "quiet": true }))]);
        assert_eq!(new(&app, C), 3);
        let app = reopen(&app); ready(&app);
        says(&app, vec![before("c1", "working", 9, 70, json!({}))]);
        assert_eq!(new(&app, C), 4);
        // its restart cuts the turn: the count begins anew, and the word of the cut stands for days
        for (st, more) in [("exited", json!({})), ("starting", json!({})), ("idle", cut()), ("idle", cut()), ("exited", json!({})), ("starting", json!({})), ("idle", cut())] { says(&app, vec![before("c1", st, 0, 72, more)]); }
        assert_eq!(new(&app, C), 5);
        says(&app, vec![before("c1", "working", 0, 75, json!({}))]);
        says(&app, vec![before("c1", "idle", 1, 80, json!({}))]);
        did(&app, json!({ "key": C, "n": 5, "seq": 73 })).await;
        assert_eq!(marks(&app)[C], json!({ "new": 1, "of": 6, "from": 73 }));
        // the adapter is updated in the middle of a turn: all it has counted by now is news
        says(&app, vec![before("c1", "working", 1, 82, json!({}))]);
        says(&app, vec![chat("c1", "exited", 0, 0, json!({ "last_seq": 82 }))]);
        assert_eq!(new(&app, C), 1, "what he has not read stays so");
        says(&app, vec![chat("c1", "idle", 1, 83, cut())]);
        assert_eq!(marks(&app)[C], json!({ "new": 2, "of": 7, "from": 73 }));
        says(&app, vec![chat("c1", "idle", 2, 90, json!({}))]);
        assert_eq!(new(&app, C), 3);
        did(&app, json!({ "key": C, "n": 8, "seq": 91 })).await;
        // … put back to the one of before, and updated again
        for f in [before("c1", "working", 0, 92, json!({})), before("c1", "idle", 1, 95, json!({})), chat("c1", "idle", 2, 90, json!({ "last_seq": 96 }))] { says(&app, vec![f]); }
        assert_eq!(marks(&app)[C], json!({ "new": 1, "of": 9, "from": 91 }));
        says(&app, vec![chat("c1", "idle", 3, 99, json!({}))]);
        assert_eq!(new(&app, C), 2);
        // without a count at all: the status, a quiet turn told by its word, an error
        let bare = |st: &str, more: Value| { let mut s = before("c2", st, 0, 10, more); s.as_object_mut().unwrap().remove("loud_ends"); s };
        for (s, want) in [(bare("idle", json!({})), 0), (bare("working", json!({})), 0), (bare("idle", json!({})), 1), (bare("working", json!({})), 1), (bare("idle", json!({ "quiet": true })), 1), (bare("error", json!({})), 2), (bare("error", json!({})), 2)] { says(&app, vec![s.clone()]); assert_eq!(new(&app, "c:ws/c2"), want, "{s}"); }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat that is met for the first time is read — but for one begun while the service runs that has answered already: a schedule began it while its workspace was not listened to. A step of a
    /// workflow, a bot's place in a room and a worker of his have no number, whatever they say; a word of a workspace that is no count is none.
    #[tokio::test]
    async fn who_has_a_number() {
        let (app, dir) = world().await;
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "slug": "pilot", "avatar": "face:pilot:blue", "chat_session": "main", "threads": [] }])).unwrap();
        let now = now_ms() / 1000 + 60;
        let made = |id: &str, n: i64, created: i64, at: i64| chat(id, "idle", n, 9, json!({ "created_at": created, "answers": { "n": n, "seq": 9, "at": at * 1000 } }));
        says(&app, vec![made("old", 3, now - 9000, now), made("new", 1, now, now + 30), made("fork", 4, now, now - 500), chat("w1", "idle", 2, 9, json!({ "created_at": now, "bot": { "id": "a1b2c3d4e5f6", "kind": "worker" } }))]);
        assert_eq!(marks(&app), json!({ "c:ws/new": { "new": 1, "of": 1, "from": 0 } }));
        // (the workspace counts in seconds when a chat was begun: one of the very second the service began in is told by its answer)
        let (app2, dir2) = world().await;
        let born = *app2.read.born.get().unwrap();
        let at = |id: &str, created: i64, at: i64| chat(id, "idle", 2, 9, json!({ "created_at": created, "answers": { "n": 2, "seq": 9, "at": at } }));
        says(&app2, vec![at("at-once", born / 1000, born + 700), at("before", born / 1000, born - 1), at("older", born / 1000 - 2, born + 700)]);
        assert_eq!(marks(&app2), json!({ "c:ws/at-once": { "new": 1, "of": 2, "from": 0 } }));
        let _ = std::fs::remove_dir_all(dir2);
        app.hub.flow_chat("ws", "step", Some(json!({ "flow": "fl_1", "run": 1, "step": "s1" })));
        app.hub.room_chat("ws", "place", "rm_1");
        let all = |n: i64| ["step", "place", "own"].map(|id| chat(id, "idle", n, n * 10, json!({}))).into_iter().chain([chat("w1", "idle", n, n * 10, json!({ "bot": { "id": "a1b2c3d4e5f6", "kind": "worker" } })), chat("main", "idle", n, n * 10, json!({ "bot": { "id": "a1b2c3d4e5f6", "kind": "chat" } }))]).collect::<Vec<_>>();
        says(&app, all(1));
        says(&app, all(2));
        assert_eq!(marks(&app).as_object().unwrap().keys().cloned().collect::<Vec<_>>(), ["c:ws/main", "c:ws/own"]);
        assert_eq!((all_read(&app, "ws", "own"), all_read(&app, "ws", "step"), workspace_read(&app, "ws")), (Some(false), None, false));
        // (what the workspace says that is no count is left out where it comes in)
        for bad in [json!({ "n": -1, "seq": 1, "at": 1 }), json!({ "n": 3.5, "seq": 1, "at": 1 }), json!({ "n": 9_007_199_254_740_993u64, "seq": 1, "at": 1 }), json!({ "n": 3 }), json!({ "n": 3, "seq": 1, "at": 1, "x": "y" }), json!([3]), json!("3")] {
            says(&app, vec![chat("own", "idle", 0, 9, json!({ "answers": bad }))]);
            assert!(app.hub.record_of("ws", "own").unwrap().get("answers").is_none(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A chat goes to another workspace ("Move to a workspace"): it is there as read as it was here — begun while the service runs, as any chat of a day is —, and what he has not read stays so; a mark by hand, his place too. Another chat of that workspace gets nothing of it.
    #[tokio::test]
    async fn a_chat_that_is_moved_takes_its_mark_along() {
        let (app, dir) = world().await;
        app.hub.set_projects(["ws", "site"].map(|n| json!({ "name": n, "status": "running", "sessions": [], "ptys": [] })).to_vec());
        let site = |list: Vec<Value>| crate::hub::take_in(&app, "site", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        let now = now_ms() / 1000 + 60;
        let made = |id: &str, n: i64| chat(id, "idle", n, n * 10, json!({ "created_at": now, "answers": { "n": n, "seq": n * 10, "at": (now + n) * 1000 } }));
        for n in 0..=2 { says(&app, vec![made("read", n), made("two", n), made("hand", n)]); }
        did(&app, json!({ "key": "c:ws/read", "n": 2, "seq": 21 })).await;
        for k in ["n", "x"] { let _ = k; did(&app, json!({ "key": "c:ws/hand", "n": 2, "seq": 21 })).await; }
        did(&app, json!({ "key": "c:ws/hand", "unread": true })).await;
        let want = marks(&app);
        assert_eq!((want["c:ws/two"]["new"].clone(), want["c:ws/hand"]["new"].clone(), want.get("c:ws/read")), (json!(2), json!(1), None));
        // (the archive is unpacked there before the chat goes from here: cloudd api.rs `session_move`)
        site(vec![made("read", 2), made("two", 2), made("hand", 2), made("own", 0)]);
        says(&app, vec![]);
        assert_eq!(marks(&app), json!({ "c:site/two": want["c:ws/two"], "c:site/hand": want["c:ws/hand"] }));
        // … and it goes on from there
        site(vec![made("read", 3), made("two", 3), made("hand", 2), made("own", 0)]);
        assert_eq!((new(&app, "c:site/read"), new(&app, "c:site/two")), (1, 3));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A room is read to a line: what the bots have said behind it, and why one has not, is new — not the owner's own words, the notes of the service, a line folded away, nor what was said in a run
    /// whose end is told to nobody. By hand he goes back before the last answer. The room is deleted, its mark too.
    #[tokio::test]
    async fn a_room_is_read_to_a_line() {
        use crate::rooms::{self, Line, Member, Room};
        let (app, dir) = world().await;
        let r = |id: &str| Room { id: id.into(), workspace: "ws".into(), name: "Release".into(), lead: "a1b2c3d4e5f6".into(), created_at: 1, updated_at: 1, members: vec![Member { bot: "a1b2c3d4e5f6".into(), ..Default::default() }], ..Default::default() };
        let add = |app: &App, id: &str, kind: &str, data: Value, request: i64| app.store.tx(|c| rooms::add(c, id, &Line { kind: kind.into(), bot: "a1b2c3d4e5f6".into(), request, text: "x".into(), data, at: now_ms(), ..Default::default() })).unwrap();
        app.store.tx(|c| rooms::insert(c, &r("rm_1"), "rid1")).unwrap();
        for k in ["owner", "answer", "answer"] { add(&app, "rm_1", k, json!({}), 1); }
        let app = reopen(&app); ready(&app);
        assert_eq!(marks(&app), json!({}), "the day of the update");
        let mut frames = app.hub.frames();
        add(&app, "rm_1", "owner", json!({}), 2);
        crate::roomrun::changed(&app, "rm_1");
        assert_eq!(marks(&app), json!({}));
        for (k, d) in [("answer", json!({})), ("note", json!({ "code": "no_answer", "why": "error" })), ("note", json!({ "code": "waits" })), ("answer", json!({}))] { add(&app, "rm_1", k, d, 2); }
        crate::roomrun::changed(&app, "rm_1");
        assert_eq!(marks(&app), json!({ "r:rm_1": { "new": 3, "of": 8, "from": 3 } }));
        let heard: Vec<Value> = std::iter::from_fn(|| frames.try_recv().ok()).collect();
        assert_eq!(heard.iter().map(|f| f["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["bot_room", "read", "bot_room"], "a room with nothing new says nothing");
        // folded away; a job whose result goes nowhere
        app.store.tx(|c| { c.execute("UPDATE room_feed SET hid = 1 WHERE n = 6", [])?; c.execute("INSERT INTO bot_jobs (id, workspace, bot, made_by, name, text, created_at, updated_at, result_to) VALUES (1, 'ws', 'a1b2c3d4e5f6', 'bot', 'x', 'x', 0, 0, 'none')", [])?; c.execute("INSERT INTO room_requests (id, room, state, round, hands, most, own, closed, held, created_at, job) VALUES (9, 'rm_1', 'over', 1, 0, 0, '[]', '[]', '[]', 0, 1)", [])?; Ok(()) }).unwrap();
        add(&app, "rm_1", "answer", json!({}), 9);
        room(&app, "rm_1");
        assert_eq!(marks(&app)["r:rm_1"], json!({ "new": 2, "of": 9, "from": 3 }));
        did(&app, json!({ "key": "r:rm_1", "n": 5 })).await;
        assert_eq!(new(&app, "r:rm_1"), 1);
        did(&app, json!({ "key": "r:rm_1", "n": 9 })).await;
        assert_eq!(did(&app, json!({ "key": "r:rm_1", "unread": true })).await["r:rm_1"], json!({ "new": 1, "of": 9, "from": 7, "hand": 1 }), "before the last answer he was told of");
        did(&app, json!({ "key": "r:rm_1", "n": 9 })).await;
        assert_eq!(new(&app, "r:rm_1"), 1, "a mark from before it");
        did(&app, json!({ "key": "r:rm_1", "n": 9, "hand": 1 })).await;
        assert_eq!(new(&app, "r:rm_1"), 0);
        // he writes there; what came while his message waited for the network is new
        for _ in 0..2 { add(&app, "rm_1", "answer", json!({}), 2); }
        app.store.tx(|c| Ok(c.execute("UPDATE room_feed SET at = at - 60000 WHERE n < 11", [])?)).unwrap();
        wrote_room(&app, "rm_1", Some(30_000));
        assert_eq!(marks(&app)["r:rm_1"]["new"], 1);
        wrote_room(&app, "rm_1", None);
        assert_eq!(new(&app, "r:rm_1"), 0);
        add(&app, "rm_1", "answer", json!({}), 2);
        room(&app, "rm_1");
        app.store.tx(|c| { let r = rooms::room(c, "rm_1")?.unwrap(); rooms::remove(c, &r, 0) }).unwrap();
        crate::roomrun::changed(&app, "rm_1");
        assert_eq!((marks(&app), app.store.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM read_rooms", [], |r| r.get::<_, i64>(0))?)).unwrap()), (json!({}), 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The message of a page through the proxy: it reads the chat, up to that very message — behind it stands what is new next —; an edit takes the place back to where the feed was cut. One that has waited for
    /// the network reads nothing that came meanwhile, one the core has refused nothing at all.
    #[tokio::test]
    async fn a_message_of_his_reads_the_chat() {
        use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
        // the line his message gets; 0 — it is refused
        let line = Arc::new(AtomicI64::new(0));
        let l = line.clone();
        let (app, dir) = app_over(axum::Router::new().route("/api/projects/ws/sessions/{id}/{op}", axum::routing::post(move || { let n = l.load(SeqCst); async move { if n == 0 { Err(axum::http::StatusCode::CONFLICT) } else { Ok(Json(json!({ "kind": "user", "seq": n, "content": [] }))) } } }))).await;
        ready(&app);
        let go = async |op: &str, n: i64, waited: Option<&str>| {
            line.store(n, SeqCst);
            let mut r = axum::http::Request::post(format!("/agents/api/core/projects/ws/sessions/c1/{op}")).header("content-type", "application/json");
            if let Some(w) = waited { r = r.header(WAITED, w); }
            crate::proxy::core(State(app.clone()), axum::extract::Path(format!("projects/ws/sessions/c1/{op}")), r.body(axum::body::Body::from("{}")).unwrap()).await.map(|r| r.status().as_u16()).unwrap_or(0)
        };
        let at = |n: i64, seq: i64, ago: i64| vec![chat("c1", "idle", n, seq, json!({ "answers": { "n": n, "seq": seq, "at": now_ms() - ago } }))];
        says(&app, at(1, 10, 90_000));
        says(&app, at(2, 50, 60_000));
        assert_eq!((go("prompt", 0, None).await, new(&app, C)), (409, 1));
        // written two minutes ago, with no network: the answer of a minute ago he has not seen
        assert_eq!((go("prompt", 52, Some("120000")).await, new(&app, C)), (200, 1));
        assert_eq!((go("prompt", 53, Some("30000")).await, new(&app, C)), (200, 0));
        says(&app, at(3, 60, 0));
        assert_eq!(marks(&app)[C]["from"], 50);
        assert_eq!((go("prompt", 62, None).await, new(&app, C)), (200, 0));
        says(&app, at(4, 70, 0));
        assert_eq!(marks(&app)[C]["from"], 62, "behind his message");
        // an edit of an earlier message cuts the journal at it: the lines behind it are numbered anew
        assert_eq!((go("edit", 21, None).await, new(&app, C)), (200, 0));
        did(&app, json!({ "key": C, "n": 0, "seq": 25 })).await;
        says(&app, at(5, 90, 0));
        assert_eq!(marks(&app)[C]["from"], 25);
        // … and what he does not do there is no message
        assert_eq!((go("interrupt", 1, None).await, new(&app, C)), (200, 1));
        assert_eq!((go("queue", 91, None).await, new(&app, C)), (200, 0), "one that stands in line is his word all the same");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Lives by chance: chats that answer, an adapter that is started anew or updated, a service that is started anew while they go on, a room, a simple chat; three devices whose network comes and goes, each
    /// reading what it is shown, putting a chat aside by hand, writing. After every life each device shows the same number of each chat, it is the number of answers behind the last reading of it — on
    /// whichever device, the marks made without a network included —, and the service says the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lives_by_chance() {
        struct Rng(u64);
        impl Rng { fn below(&mut self, n: u64) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 % n } }
        /// a chat of the workspace: what its adapter says of it, how many answers there were in truth, how many of them he has read, whether a mark by hand stands
        #[derive(Clone, Default)]
        struct Chat { id: String, n: i64, loud: i64, seq: i64, end: i64, work: bool, cut: bool, truth: i64, read: i64, hand: bool, /// what a number of the service's meant, by its `of`
            of: HashMap<i64, i64> }
        struct Device { rx: Option<tokio::sync::broadcast::Receiver<Value>>, map: Map<String, Value>, later: Vec<Value> }
        let lives: u64 = std::env::var("LIVES").ok().and_then(|n| n.parse().ok()).unwrap_or(24);
        let mut busy = 0;
        for seed in 1..=lives {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let (mut app, dir) = world().await;
            let mut up = true;                      // the service runs
            let mut modern = r.below(4) != 0;       // the adapter counts for good
            let mut made = 3;
            let mut chats: Vec<Chat> = (0..3).map(|i| Chat { id: format!("c{i}"), n: 0, loud: r.below(4) as i64, seq: 5, ..Default::default() }).collect();
            let mut devs: Vec<Device> = (0..3).map(|_| Device { rx: None, map: Map::new(), later: vec![] }).collect();
            let mut log: Vec<String> = vec![format!("modern {modern}")];
            let list = |chats: &[Chat], modern: bool| chats.iter().map(|c| { let more = if c.cut { json!({ "cut_by": "restart", "last_seq": c.seq }) } else { json!({ "last_seq": c.seq }) }; let st = if c.work { "working" } else { "idle" }; if modern { let mut s = chat(&c.id, st, c.n, c.end, more); s["loud_ends"] = json!(c.loud); s } else { before(&c.id, st, c.loud, c.end, more) } }).collect::<Vec<_>>();
            // what the hub hears, and what the numbers it gives mean
            let hub = |app: &Arc<App>, chats: &mut Vec<Chat>, modern: bool| { says(app, list(chats, modern)); let mut g = hold(app); for c in chats.iter_mut() { let t = g.rows(app)[&("ws".to_string(), c.id.clone())].total; c.of.insert(t, c.truth); } };
            // marks of a device as they reach the service: a mark by hand it had seen is gone with them, unless that was one of another time
            async fn go(app: &Arc<App>, chats: &mut [Chat], list: Vec<Value>) {
                for m in list {
                    if let Some(c) = chats.iter_mut().find(|c| m["key"] == key_of("ws", &c.id)) { let was = hold(app).rows(app)[&("ws".to_string(), c.id.clone())].hand; if was > 0 && m["hand"].as_i64() == Some(was) { c.hand = false; } }
                    let _ = post(State(app.clone()), Json(json!({ "marks": [m] }))).await;
                }
            }
            hub(&app, &mut chats, modern);
            for step in 0..140 {
                let (i, d) = (r.below(chats.len() as u64) as usize, r.below(3) as usize);
                let what = r.below(100);
                match what {
                    // a turn begins, goes on, ends — quietly at times
                    0..=17 => { let c = &mut chats[i]; c.seq += 1 + r.below(3) as i64; c.work = true; c.cut = false; if up { hub(&app, &mut chats, modern); } }
                    18..=44 => { let c = &mut chats[i]; if c.work { c.seq += 2; c.work = r.below(3) == 0; if r.below(6) != 0 { c.end = c.seq; c.seq += 1; c.truth += 1; if modern { c.n += 1; } c.loud += 1; log.push(format!("{step} {} answers {}", c.id, c.truth)); } if up { hub(&app, &mut chats, modern); } } }
                    // the adapter is started anew, at times as a newer one: what was at work is cut. (One of before tells of that only while somebody listens)
                    45..=49 if modern || up => {
                        if up { hub(&app, &mut chats, modern); }
                        if !modern && r.below(3) == 0 { modern = true; for c in chats.iter_mut() { (c.n, c.end) = (0, 0); } log.push(format!("{step} the adapter is updated")); }
                        for c in chats.iter_mut() { c.loud = 0; if c.work { c.work = false; c.cut = true; c.seq += 1; c.truth += 1; if modern { c.n += 1; c.end = c.seq; } log.push(format!("{step} {} cut {}", c.id, c.truth)); } }
                        if up { hub(&app, &mut chats, modern); }
                    }
                    // the service goes, and comes back
                    50..=54 if up => { up = false; for x in devs.iter_mut() { x.rx = None; } log.push(format!("{step} the service goes")); }
                    50..=60 if !up => { app = reopen(&app); ready(&app); up = true; hub(&app, &mut chats, modern); log.push(format!("{step} … and is back")); }
                    // a device has the network again: its marks go, and it is greeted; or loses it
                    55..=66 => {
                        if devs[d].rx.is_some() { devs[d].rx = None; }
                        else if up { let rx = app.hub.frames(); let later = std::mem::take(&mut devs[d].later); go(&app, &mut chats, later).await; devs[d].map = greeting(&app)["marks"].as_object().unwrap().clone(); devs[d].rx = Some(rx); }
                    }
                    // he reads on a device what it shows: all of it, as far as that device knows
                    67..=88 => {
                        let key = key_of("ws", &chats[i].id);
                        let Some(v) = devs[d].map.get(&key).cloned() else { continue };
                        let c = &mut chats[i];
                        let of = v["of"].as_i64().unwrap();
                        c.read = c.read.max(c.of[&of]);
                        let mark = json!({ "key": key, "n": of, "seq": 0, "hand": v["hand"] });
                        log.push(format!("{step} device {d} reads {} to {of} ({})", c.id, c.read));
                        devs[d].map.remove(&key);
                        if devs[d].rx.is_some() { go(&app, &mut chats, vec![mark]).await; } else { devs[d].later.push(mark); }
                        busy += 1;
                    }
                    89..=91 if devs[d].rx.is_some() => { let c = &mut chats[i]; let _ = post(State(app.clone()), Json(json!({ "marks": [{ "key": key_of("ws", &c.id), "unread": true }] }))).await; c.hand = true; log.push(format!("{step} {} by hand", c.id)); }
                    92..=93 if up => { let c = &mut chats[i]; wrote(&app, "ws", &c.id, None); c.read = c.of.values().copied().max().unwrap_or(0); c.hand = false; log.push(format!("{step} he writes into {}", c.id)); }
                    // a chat is deleted, another one is made
                    94 if up => { made += 1; chats[i] = Chat { id: format!("c{made}"), seq: 1, ..Default::default() }; hub(&app, &mut chats, modern); log.push(format!("{step} c{made} is made")); }
                    // the frames come when they come
                    _ => heard(&mut devs[d]),
                }
            }
            fn heard(x: &mut Device) {
                let Some(rx) = x.rx.as_mut() else { return };
                while let Ok(f) = rx.try_recv() { if f["kind"] == "read" { for (k, v) in f["marks"].as_object().unwrap() { if v.is_null() { x.map.remove(k); } else { x.map.insert(k.clone(), v.clone()); } } } }
            }
            // everybody is there at last: the marks that waited go, a mark by hand he has seen before included
            if !up { app = reopen(&app); ready(&app); }
            hub(&app, &mut chats, modern);
            for x in devs.iter_mut() { let later = std::mem::take(&mut x.later); go(&app, &mut chats, later).await; }
            for x in devs.iter_mut() { if x.rx.is_none() { x.rx = Some(app.hub.frames()); x.map = greeting(&app)["marks"].as_object().unwrap().clone(); } heard(x); }
            let want: Map<String, Value> = chats.iter().map(|c| (key_of("ws", &c.id), (c.truth - c.read).max(i64::from(c.hand)))).filter(|x| x.1 > 0).map(|(k, n)| (k, json!(n))).collect();
            let shown = |m: &Map<String, Value>| m.iter().map(|(k, v)| (k.clone(), v["new"].clone())).collect::<Map<_, _>>();
            for (d, x) in devs.iter().enumerate() { assert_eq!(shown(&x.map), want, "seed {seed}, device {d}:\n{}", log.join("\n")); }
            assert_eq!(shown(marks(&app).as_object().unwrap()), want, "seed {seed}, the service:\n{}", log.join("\n"));
            // (and so it is after one more start, by what is written down)
            let again = reopen(&app); ready(&again);
            assert_eq!(shown(marks(&again).as_object().unwrap()), want, "seed {seed}, written down");
            let _ = std::fs::remove_dir_all(dir);
        }
        assert!(busy > lives * 5, "{busy} readings: too few to say anything");
    }
}
